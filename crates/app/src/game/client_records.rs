//! File dialogs and replay controls share one input layer. On return from
//! native or browser I/O only the requesting dialog can use the result.
//! A prepared game replaces the previous session only after verification.

#[path = "client_records/controls.rs"]
mod controls;
#[path = "client_records/jobs.rs"]
mod jobs;
#[path = "client_records/panel.rs"]
mod panel;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_records/tests.rs"]
pub(super) mod tests;

use std::sync::{Arc, Weak};

use bytes::Bytes;
use glasnost_net::lobby::{MapChoice, content::OptionSource};
use glasnost_ui::{
    geom::Point,
    records::Hit,
    shell::Screen,
    widget::{Focus, ScrollMetrics, Targets},
};

use super::{Client, Job, Session};
use crate::game::{
    mod_package,
    recording::{Dependencies, Inputs, Kind, MatchFile, Origin, Playback, Roster, View, map_label},
    session::{MapOrigin, SessionEvent},
};
pub(in crate::game::client) use jobs::{Finished, MissionStartJob, MissionStarted};
pub use jobs::{MatchJob, MatchResult};
use jobs::{Open, Staged, Task};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::game::client) enum OpenAs {
    Load,
    Watch,
    Host,
}

/// Whether a decoded `MatchFile` carries an explicit human map label or only
/// the content-hash fingerprint sentinel (`map.label == map.hash`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::game) enum LabelProvenance {
    Explicit(String),
    FingerprintOnly,
}

#[derive(Clone)]
struct Review {
    file: Arc<MatchFile>,
    legacy_map: Option<glasnost_vfs::FileRef>,
    label_provenance: LabelProvenance,
    /// Human-readable display title resolved strictly in UI view state for
    /// `FingerprintOnly` files; NEVER written back into `file.core.map` or exports.
    display_map_label: Option<String>,
    deps: Dependencies,
}

impl Review {
    /// Display-only map choice for UI panels. For `FingerprintOnly` inputs,
    /// resolves a readable title from a locally selected extra mod or the
    /// mounted install without mutating `file.core.map` or serialized exports.
    fn map(&self) -> MapChoice {
        let map = &self.file.core.map;
        if self.label_provenance == LabelProvenance::FingerprintOnly {
            if let Some(local) = self
                .deps
                .extra
                .iter()
                .flat_map(|m| m.package.maps.iter())
                .find(|m| m.hash == map.hash)
            {
                return MapChoice {
                    hash: map.hash.clone(),
                    label: map_label(local.entry.label.clone()),
                    starts: local.entry.starts,
                };
            }
            if let Some(display) = &self.display_map_label {
                return MapChoice {
                    hash: map.hash.clone(),
                    label: display.clone(),
                    starts: map.starts,
                };
            }
        }
        map.clone()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Files,
    Review,
    Changes,
    Position,
    Replace(OpenAs),
    SavedFirst(OpenAs),
    Recovery,
    Help,
    Leave,
    Quit,
}

pub(in crate::game) enum FileDialog {
    Open,
    Zip,
    Write { name: String, data: Vec<u8> },
}

pub(in crate::game) struct FileRequest {
    pub ticket: Weak<()>,
    pub dialog: FileDialog,
}

pub(in crate::game) enum Answer {
    /// A path has been chosen. Keep the ticket live through the transfer.
    Chosen,
    Cancelled,
    Read(Bytes),
    Written,
}

#[derive(Clone, Copy)]
enum Pick {
    Match,
    Zip(bool),
    Write(Kind, i32),
}

pub(super) struct Hosted {
    pub shared: Arc<super::net::Shared>,
    pub rules: Arc<super::net::Rules>,
}

#[derive(Default)]
pub(super) struct Files {
    pub(super) active: Option<Inputs>,
    pub(super) viewer: Option<Box<Playback>>,
    pub(super) host: Option<Box<Hosted>>,
    page: Option<Page>,
    review: Option<Review>,
    staged: Option<Box<Staged>>,
    include: bool,
    pub(super) note: String,
    pub(super) error: bool,
    pub(super) ticket: Option<Arc<()>>,
    pick: Option<Pick>,
    chosen: bool,
    pub(super) request: Option<FileRequest>,
    pub(super) writing: Option<(Kind, i32)>,
    targets: Targets<Hit>,
    focus: Focus<Hit>,
    return_to: Option<(Focus<Hit>, i32)>,
    metrics: ScrollMetrics,
    scroll: i32,
    expanded: bool,
    preview: Option<i32>,
    pressed: Option<(Hit, Point)>,
    finger: Option<u64>,
    last_pan: Option<i64>,
}

impl Files {
    pub(super) fn pan_deadline(&self, s: &Session, held: [bool; 4], now: i64) -> Option<i64> {
        s.replay_pan_requested(held)
            .then(|| self.last_pan.map_or(now, |at| at + 16))
    }

    pub(super) fn modal(&self) -> bool {
        self.page.is_some()
    }

    fn set(&mut self, page: Option<Page>) {
        // A new export, backup or bookmark prompt needs its own consent
        // to disclose whole archives. Retrying in the same prompt keeps it.
        if matches!(
            page,
            Some(Page::Files | Page::Replace(_) | Page::Leave | Page::Quit)
        ) {
            self.include = false;
        }
        self.page = page;
        self.return_to = None;
        self.note.clear();
        self.error = false;
        self.reset_controls();
    }

    pub(super) fn reset_controls(&mut self) {
        self.pressed = None;
        self.finger = None;
        self.preview = None;
        self.targets = Targets::default();
        self.focus = Focus::default();
        self.scroll = 0;
        self.metrics = ScrollMetrics::default();
    }

    fn note(&mut self, message: impl Into<String>) {
        self.note = message.into();
        self.error = false;
        self.scroll = 0;
    }

    fn fail(&mut self, message: impl Into<String>) {
        if self.return_to.is_some() {
            self.restore_controls();
        }
        self.note(mod_package::diagnostic(&message.into()));
        self.error = true;
        self.staged = None;
        self.writing = None;
    }

    pub(super) fn rebuilding(&self) -> bool {
        self.staged.as_ref().is_some_and(|s| s.rebuild.is_some())
    }

    pub(super) fn blur(&mut self) {
        self.reset_controls();
        if let Some(v) = &mut self.viewer {
            v.pause();
        }
    }

    fn waiting(&self) -> bool {
        self.ticket.is_some() || self.staged.as_ref().is_some_and(|s| s.rebuild.is_some())
    }

    fn suspend_controls(&mut self) {
        // The waiting screen has its own Cancel button. A picker can also
        // take window focus, so keep the previous keyboard position aside.
        // A rebuild can continue directly into preparing a room.
        if self.return_to.is_none() {
            self.return_to = Some((std::mem::take(&mut self.focus), self.scroll));
        }
        self.reset_controls();
    }

    fn begin(&mut self) -> Weak<()> {
        self.suspend_controls();
        self.ticket = Some(Arc::new(()));
        Arc::downgrade(self.ticket.as_ref().unwrap())
    }

    fn owns(&self, ticket: &Weak<()>) -> bool {
        self.ticket
            .as_ref()
            .is_some_and(|t| ticket.ptr_eq(&Arc::downgrade(t)))
    }

    fn consume(&mut self, ticket: &Weak<()>) -> bool {
        if !self.owns(ticket) {
            return false;
        }
        self.ticket = None;
        self.restore_controls();
        true
    }

    fn restore_controls(&mut self) {
        self.reset_controls();
        if let Some((focus, scroll)) = self.return_to.take() {
            self.focus = focus;
            self.scroll = scroll;
        }
    }

    fn cancelled(&mut self, message: &str) {
        // Cancellation needs no further action. Errors still scroll to
        // the diagnostic at the top, with the original action focused.
        self.note = message.into();
        self.error = false;
    }

    fn dialog(&mut self, kind: Pick, dialog: FileDialog) {
        self.pick = Some(kind);
        self.chosen = false;
        let ticket = self.begin();
        self.request = Some(FileRequest { ticket, dialog });
    }
}

impl Client {
    /// Resolve the exact inputs of a just-started game once. A network
    /// disconnect or later library edit must not change subsequent exports.
    pub(super) fn match_inputs(&self, s: &Session) -> Option<Inputs> {
        let hash = &s.map_id;
        let begin = self.net.as_ref().and_then(|n| n.begin.as_ref());
        let (package, room_layout) = self.room_files();
        let resumed = self.resumed_game();
        if let Some(b) = begin {
            if b.setup.mod_options != s.play.game.replay().mod_options {
                return None;
            }
            if let Some(saved) = resumed
                && (saved.map != b.map
                    || saved.setup.option_layout_selected != b.setup.option_layout_selected
                    || saved.setup.mod_options != b.setup.mod_options)
            {
                return None;
            }
            if !b.setup.mod_options.is_empty() {
                let generated = s.selected_map_origin == Some(MapOrigin::Generated);
                if generated != b.setup.option_layout_selected
                    || (resumed.is_some() && room_layout.is_some() != generated)
                    || (generated
                        && room_layout.is_none_or(|m| {
                            b.map.hash != m.hash
                                || b.map.starts != m.entry.starts
                                || b.map.label != "Generated map"
                        }))
                {
                    return None;
                }
            }
        }
        // An identical hash on an installed or packaged map is not consent
        // to attach the generated layout, even when the room offered both.
        let layout = match s.selected_map_origin {
            Some(MapOrigin::Generated) if begin.is_some() => room_layout,
            Some(MapOrigin::Generated) => self.generation.selected.as_ref().map(|p| &p.map),
            _ => None,
        }
        .filter(|m| m.hash == *hash)
        .cloned();
        let entry = match s.selected_map_origin {
            Some(MapOrigin::MissionPackaged {
                owner_index,
                map_index,
            }) => package
                .as_ref()
                .and_then(|p| p.packages.get(owner_index))
                .and_then(|pkg| pkg.maps.get(map_index))
                .map(|m| &m.entry),
            _ => layout
                .as_ref()
                .map(|m| &m.entry)
                .or_else(|| {
                    package
                        .as_ref()?
                        .maps
                        .iter()
                        .find(|m| m.hash == *hash)
                        .map(|p| &p.entry)
                })
                .or_else(|| {
                    let i = self.install.as_ref()?;
                    let row = i.map_hashes.iter().position(|h| h == hash)?;
                    Some(&i.maps[row].1)
                }),
        };
        let mut map = begin.map(|b| b.map.clone()).unwrap_or_else(|| MapChoice {
            hash: hash.clone(),
            label: s
                .selected_map_label
                .clone()
                .or_else(|| entry.map(|e| e.label.clone()))
                .unwrap_or_else(|| "Skirmish".into()),
            starts: entry.map_or(0, |e| e.starts),
        });
        map.label = map_label(map.label);
        let roster = begin.map(|b| Roster {
            setup: b.setup.clone(),
            names: b.names.clone(),
            option_source: resumed.map_or_else(
                || {
                    if !b.setup.mod_options.is_empty() {
                        Some(OptionSource::Shared)
                    } else if package.as_ref().is_some_and(|p| !p.options().is_empty()) {
                        Some(OptionSource::LocalRulesOnly)
                    } else {
                        None
                    }
                },
                |s| s.option_source,
            ),
            shared_scripts: resumed.map_or_else(
                || b.content.is_some() && self.room_has_programs(),
                |s| s.shared_scripts,
            ),
        });
        Some(Inputs {
            map,
            layout,
            roster,
            loose_rules: package.is_none() && !self.match_rules().is_empty(),
            loose_ai: begin.is_none()
                && self.lua_ai.is_some()
                && package.as_ref().is_none_or(|p| p.ai.is_none())
                && s.play
                    .game
                    .seats()
                    .iter()
                    .any(|seat| seat.choice().script == glasnost_ai::lua::ID),
            package,
            origin: Origin::Exact,
        })
    }

    pub(super) fn match_panel(&mut self) {
        if self.busy || self.benchmark {
            return;
        }
        if self.files.active.is_none() {
            self.files.active = self.session.as_ref().and_then(|s| self.match_inputs(s));
        }
        self.cancel_game_gesture();
        self.held = [false; 4];
        self.netform.focus = None;
        self.files.review = None;
        self.files.set(Some(Page::Files));
        if let Some(player) = self.files.viewer.as_mut() {
            player.pause();
        }
    }

    pub(in crate::game) fn request_window_close(&mut self) {
        if !self.annotation_warning(true) {
            self.quit = true;
        }
    }

    pub(super) fn annotation_warning(&mut self, quit: bool) -> bool {
        let Some(viewer) = self.files.viewer.as_mut().filter(|v| v.dirty) else {
            return false;
        };
        viewer.pause();
        // Keep the current export or an existing quit confirmation intact
        // when the window manager sends another close request.
        if self.files.waiting() || self.files.page == Some(Page::Quit) {
            return true;
        }
        self.cancel_game_gesture();
        self.held = [false; 4];
        self.files
            .set(Some(if quit { Page::Quit } else { Page::Leave }));
        true
    }

    /// A relay disconnect can close the session while an export is
    /// being encoded. Release only this file job, never a later job.
    pub(super) fn clear_match_files(&mut self) {
        if self.files.ticket.is_some() && self.files.pick.is_none() {
            self.busy = false;
            if matches!(self.job, Some(Job::Match(..))) {
                self.job = None;
            }
        }
        self.files = Files::default();
    }

    fn back_from_files(&mut self) {
        let files = &mut self.files;
        if files.waiting() {
            if files.ticket.take().is_some() && files.pick.is_none() {
                self.busy = false;
                if matches!(self.job, Some(Job::Match(..))) {
                    self.job = None;
                }
            }
            files.staged = None;
            files.pick = None;
            files.request = None;
            files.writing = None;
            files.restore_controls();
            files.cancelled("Cancelled. The current game is unchanged.");
            return;
        }
        files.staged = None;
        let next = match files.page {
            Some(
                Page::Replace(_)
                | Page::SavedFirst(_)
                | Page::Recovery
                | Page::Changes
                | Page::Position,
            ) => Some(Page::Review),
            Some(Page::Review) => {
                files.review = None;
                Some(Page::Files)
            }
            _ => None,
        };
        files.set(next);
        self.cancel_game_gesture();
        if next.is_none() && self.shell.screen == Screen::Menu {
            self.dispatch_pending_startup();
        }
    }

    pub(in crate::game) fn take_file_request(&mut self) -> Option<FileRequest> {
        self.files.request.take()
    }

    pub(in crate::game) fn file_answer(
        &mut self,
        ticket: Weak<()>,
        answer: Result<Answer, String>,
    ) {
        if matches!(answer, Ok(Answer::Chosen)) {
            if self.files.pick.is_some() && self.files.owns(&ticket) {
                self.files.chosen = true;
            }
            return;
        }
        if !self.files.consume(&ticket) {
            return;
        }
        let pick = self.files.pick.take();
        match (pick, answer) {
            (_, Err(why)) => self.files.fail(why),
            (_, Ok(Answer::Cancelled)) => self.files.cancelled("Cancelled."),
            (Some(Pick::Match), Ok(Answer::Read(bytes))) => self.file_job(Task::Read(bytes)),
            (Some(Pick::Zip(extra)), Ok(Answer::Read(bytes))) => {
                self.file_job(Task::Locate(bytes, extra))
            }
            (Some(Pick::Write(kind, tick)), Ok(Answer::Written)) => {
                let label = if kind == Kind::Save { "Save" } else { "Replay" };
                if kind == Kind::Replay
                    && let Some(viewer) = &mut self.files.viewer
                {
                    viewer.dirty = false;
                }
                if let Some(Page::Replace(mode)) = self.files.page {
                    self.files.set(Some(Page::SavedFirst(mode)));
                }
                let verb = if cfg!(target_arch = "wasm32") {
                    "download requested"
                } else {
                    "written"
                };
                self.files.note(format!("{label} {verb} at tick {tick}."));
            }
            _ => self.files.fail("The file action changed. Try again."),
        }
    }

    fn file_job(&mut self, task: Task) {
        let mount = matches!(&task, Task::Open(_) | Task::Read(_))
            .then(|| self.vfs.clone())
            .flatten();
        let ticket = self.files.begin();
        self.begin_job(Job::Match(mount, Box::new(MatchJob { ticket, task })));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn match_job_failed(&mut self) -> bool {
        if let Some(ticket) = self.campaign.pending_mission_ticket.take() {
            let net_start = std::mem::take(&mut self.campaign.pending_mission_net);
            self.campaign.pending_mission_ticket = Some(ticket);
            self.campaign_mission_start_failed(
                ticket,
                net_start,
                "The mission loader failed.".into(),
            );
            return true;
        }
        if self.files.ticket.is_none() || self.files.pick.is_some() {
            return false;
        }
        self.files.ticket = None;
        self.busy = false;
        self.files
            .fail("The file could not be opened. The current game is unchanged.");
        true
    }

    /// Cancel any pending or in-flight save write immediately when a co-op
    /// campaign veto latches (`#631` R2 P2.3).
    pub(in crate::game::client) fn cancel_pending_disputed_save(&mut self) {
        if !matches!(self.files.writing, Some((Kind::Save, _))) {
            return;
        }
        self.files.writing = None;
        if self.files.ticket.take().is_some() && self.files.pick.is_none() {
            self.busy = false;
            if matches!(self.job, Some(Job::Match(..))) {
                self.job = None;
            }
        }
        self.files.pick = None;
        self.files.request = None;
        self.files
            .fail("Save cancelled: this co-op campaign run is disputed and cannot be saved.");
    }

    pub(super) fn match_done(&mut self, done: MatchResult) {
        match done.result {
            Ok(Finished::MissionStarted(started)) => {
                if done.ticket.upgrade().is_some() {
                    self.campaign_mission_started(*started);
                }
            }
            Ok(Finished::MissionStartFailed(ticket, net_start, why)) => {
                if done.ticket.upgrade().is_some() {
                    self.campaign_mission_start_failed(ticket, net_start, why);
                }
            }
            other => {
                if !self.files.consume(&done.ticket) {
                    return;
                }
                self.busy = false;
                match other {
                    Err(why) => self.files.fail(why),
                    Ok(Finished::Read(file, legacy_map)) => {
                        let (label_provenance, display_map_label) = if legacy_map.is_some()
                            || file.core.map.label != file.core.map.hash
                        {
                            (
                                LabelProvenance::Explicit(map_label(file.core.map.label.clone())),
                                None,
                            )
                        } else {
                            // FingerprintOnly: preserve `file.core.map.label == file.core.map.hash`
                            // verbatim in `file.core.map`, `inputs.map`, `viewer.file`, and exports;
                            // resolve any human-readable title strictly in UI view state.
                            let display = self.install.as_ref().and_then(|i| {
                                let row =
                                    i.map_hashes.iter().position(|h| *h == file.core.map.hash)?;
                                Some(map_label(i.maps[row].1.label.clone()))
                            });
                            (LabelProvenance::FingerprintOnly, display)
                        };
                        let active = self
                            .files
                            .active
                            .as_ref()
                            .and_then(|i| i.package.as_deref())
                            .or_else(|| self.active_mod());
                        let deps = Dependencies::new(&file, &self.library, active);
                        self.files.review = Some(Review {
                            file,
                            deps,
                            legacy_map,
                            label_provenance,
                            display_map_label,
                        });
                        self.files.set(Some(Page::Review));
                    }
                    Ok(Finished::Located(package, extra)) => {
                        let Some(review) = self.files.review.as_mut() else {
                            return;
                        };
                        match review.deps.accept(&review.file, package, extra) {
                            Ok(()) => self
                                .files
                                .note("ZIP checked. Review the list before continuing."),
                            Err(why) => self.files.fail(why),
                        }
                    }
                    Ok(Finished::SkipIncluded(i, why)) => {
                        let Some(review) = self.files.review.as_mut() else {
                            return;
                        };
                        review.deps.skip_included(&review.file, &self.library, i);
                        let name = &review.file.core.mods[i].name;
                        let message = format!(
                            "Skipped {name}. Locate a compatible ZIP or try without it. {why}"
                        );
                        self.files.fail(message);
                    }
                    Ok(Finished::Encoded(name, data)) => {
                        if let Some((kind, tick)) = self.files.writing.take() {
                            // design: #631 R2 P2.3: re-enforce disputed save veto on async completion.
                            if kind == Kind::Save && self.is_mission_disputed() {
                                self.files.fail(
                                    "Save cancelled: this co-op campaign run is disputed and cannot be saved.",
                                );
                                return;
                            }
                            self.files
                                .dialog(Pick::Write(kind, tick), FileDialog::Write { name, data });
                        }
                    }
                    Ok(Finished::Hosted(host)) => {
                        self.held = [false; 4];
                        self.cancel_game_gesture();
                        self.files = Files {
                            host: Some(host),
                            ..Files::default()
                        };
                        self.net_status = (String::new(), false);
                        self.shell.screen = Screen::Multiplayer;
                        self.reset_net_controls();
                    }
                    Ok(Finished::Opened(staged)) => {
                        let ready = staged.rebuild.is_none();
                        self.files.staged = Some(staged);
                        if ready {
                            self.confirm_match();
                        } else {
                            self.files.suspend_controls();
                        }
                    }
                    Ok(Finished::MissionStarted(_) | Finished::MissionStartFailed(..)) => {
                        unreachable!()
                    }
                }
            }
        }
    }

    pub(super) fn write_match(&mut self, kind: Kind) {
        // design: #631 R2 P2.3: reject resumable co-op campaign saves on any disputed/unconfirmed run.
        if kind == Kind::Save && self.is_mission_disputed() {
            self.files.fail(
                "This co-op campaign run is disputed or unconfirmed and cannot be saved. Export a diagnostic replay instead.",
            );
            return;
        }
        let Some(s) = &self.session else { return };
        let Some(inputs) = &self.files.active else {
            return;
        };
        if inputs
            .layout
            .as_ref()
            .is_some_and(|m| m.bytes.len() > glasnost_net::lobby::content::MAX_LAYOUT as usize)
        {
            self.files
                .fail("The generated map exceeds the portable layout limit.");
            return;
        }
        if s.network && !self.net_orders_live() && self.shell.screen == Screen::Game {
            self.files
                .fail("Wait for the connection to catch up before saving.");
            return;
        }
        let file = if let Some(viewer) = &self.files.viewer {
            if kind != Kind::Replay {
                return;
            }
            if viewer.file.core.raw_source && viewer.file.core.requires_campaign() {
                self.files.fail(
                    "Raw campaign replays lack original framing metadata and cannot be re-exported.",
                );
                return;
            }
            let mut file = viewer.file.clone();
            file.core.kind = Kind::Replay;
            file.core.view = View::clock_only(file.core.view.clock_units);
            file.core.mods = inputs.mods();
            file.core.loose_ai = inputs.loose_ai;
            file.core.loose_rules = inputs.loose_rules;
            file.zips = inputs.zips();
            file
        } else {
            if kind == Kind::Save && s.play.game.outcome().is_some() {
                return;
            }
            let view = if kind == Kind::Save && !s.network {
                View {
                    centre: Some(s.centre()),
                    selection: s.play.selection.iter().map(|id| id.0).collect(),
                    groups: s
                        .play
                        .groups
                        .iter()
                        .map(|(id, m)| (id.0, m.group, m.by))
                        .collect(),
                    ..View::clock_only(s.play.clock_units)
                }
            } else {
                View::clock_only(s.play.clock_units)
            };
            if kind == Kind::Replay && self.is_mission_disputed() {
                match MatchFile::capture_disputed_replay(
                    &s.play.game,
                    &s.play.capture,
                    inputs,
                    view,
                    s.speed,
                ) {
                    Ok(f) => f,
                    Err(why) => {
                        self.files.fail(why);
                        return;
                    }
                }
            } else {
                MatchFile::capture(&s.play.game, &s.play.capture, inputs, kind, view, s.speed)
            }
        };
        self.files.writing = Some((kind, file.core.journal.ticks));
        self.file_job(Task::Encode(Box::new(file), self.files.include));
    }

    fn open_match(&mut self, mode: OpenAs) {
        let Some(review) = self.files.review.clone() else {
            return;
        };
        let Some(i) = self.install.as_ref() else {
            return;
        };
        if self.net.is_some() || self.session.as_ref().is_some_and(|s| s.network) {
            return;
        }
        if self.session.is_some() && self.files.page == Some(Page::Review) {
            self.files.set(Some(Page::Replace(mode)));
            return;
        }
        if mode == OpenAs::Host && self.session.is_some() {
            self.files.fail("Leave this game before hosting a room.");
            return;
        }
        let trial = !review.deps.exact();
        let open = Open::new(self, i, review, mode, trial);
        // Only a confirmed opening returns to the repair controls on
        // failure. A failed Save first write stays on the retry prompt.
        if self.files.page != Some(Page::Review) {
            self.files.set(Some(Page::Review));
        }
        self.file_job(Task::Open(Box::new(open)));
    }

    /// Keep a cancellable rebuild on the staged session. The active
    /// session is untouched even if the simulation can no longer agree.
    pub(super) fn advance_rebuild(&mut self) {
        let Some(staged) = self.files.staged.as_mut() else {
            return;
        };
        let Some(seek) = staged.rebuild.as_mut() else {
            return;
        };
        let Some(review) = self.files.review.as_ref() else {
            return;
        };
        let core = &review.file.core;
        let result = crate::mapview::live::guarded(|| seek.advance(&core.journal)).and_then(|r| r);
        match result {
            Ok(false) => return,
            Err(e) => {
                self.files.fail(e);
                return;
            }
            Ok(true) => {}
        }
        let seek = staged.rebuild.take().expect("rebuilding");
        let verified = core.verify(&seek.game);
        // design: #631 R6 P1.1: positive loadability check keeps Origin::Disputed read-only.
        if !verified.is_loadable()
            || seek.game.outcome().is_some()
            || verified != Origin::Exact && staged.opening == OpenAs::Host
        {
            let writer = core.writer.clone();
            self.files.fail(format!("This build cannot verify a continuation. Watch the recording or retry with {writer}."));
            return;
        }
        staged.inputs.origin = verified;
        staged
            .session
            .restore_match(seek.game, seek.index, &core.view, core.speed);
        self.confirm_match();
    }

    fn confirm_match(&mut self) {
        if self
            .files
            .staged
            .as_ref()
            .is_some_and(|s| s.opening == OpenAs::Load && s.inputs.origin == Origin::Recovered)
        {
            self.files.set(Some(Page::Recovery));
        } else {
            self.adopt_match();
        }
    }

    fn adopt_match(&mut self) {
        let Some(staged) = self.files.staged.take() else {
            return;
        };
        if staged.opening == OpenAs::Host {
            // Capture and encode a fresh network copy on the loader, even
            // when an incremental rebuild just supplied the verified game.
            self.file_job(Task::Host(staged));
            return;
        }
        let Staged {
            mut session,
            inputs,
            voices,
            opening,
            mission_plan,
            ..
        } = *staged;
        self.held = [false; 4];
        self.cancel_game_gesture();
        let mut file =
            Arc::unwrap_or_clone(self.files.review.take().expect("file under review").file);
        let centre = file.core.view.centre;
        let viewer = if opening == OpenAs::Watch {
            file.core.map = inputs.map.clone();
            file.core.layers = session.play.capture.layers;
            match Playback::start(file, &mut session) {
                Ok(viewer) => Some(Box::new(viewer)),
                Err(why) => {
                    self.files.set(Some(Page::Files));
                    self.files.fail(why);
                    return;
                }
            }
        } else {
            None
        };
        self.files = Files {
            active: Some(inputs),
            viewer,
            ..Files::default()
        };
        if let Some(plan) = mission_plan {
            let (launch_ticket, _) = self.campaign.alloc_ticket();
            let base_orders_len = session.play.game.replay().orders.len();
            self.campaign.active = Some(super::campaign::ActiveMission {
                plan,
                launch_ticket,
                credited: false,
                agreement: super::campaign::MissionAgreement::Solo,
                disputed_reason: None,
                interruption: None,
                base_ticks: 0,
                base_orders_len,
                match_digest: None,
                instance: None,
                start_info_digest: None,
                slot: None,
                interruption_gen: 0,
                report_sent: false,
                abort_sent: false,
                early_decision: None,
                result_cue: None,
            });
        } else {
            self.clear_active_mission();
        }
        self.enter_game(*session, voices, true);
        if let Some(s) = self.session.as_mut()
            && opening == OpenAs::Load
        {
            if let Some(centre) = centre {
                s.set_centre(centre);
            }
            s.paused = true;
        }
    }

    fn file_action(&mut self, hit: Hit) {
        if hit == Hit::Back {
            self.back_from_files();
            return;
        }
        if self.files.waiting() {
            return;
        }
        match hit {
            Hit::Open => self.files.dialog(Pick::Match, FileDialog::Open),
            Hit::Add | Hit::Locate => self
                .files
                .dialog(Pick::Zip(hit == Hit::Add), FileDialog::Zip),
            Hit::Enabled => {
                if let Some(r) = self.files.review.as_mut()
                    && let Some(mounted) = self.package.as_ref()
                {
                    let shared: Vec<_> = mounted
                        .packages
                        .iter()
                        .filter(|p| p.is_shared_eligible())
                        .cloned()
                        .collect();
                    if r.file.core.raw_source && r.file.core.requires_campaign() {
                        match r.deps.reset_raw_candidates(&r.file, shared) {
                            Ok(()) => {
                                self.files.reset_controls();
                                self.files
                                    .note("Review the enabled campaign mods before continuing.");
                            }
                            Err(why) => self.files.fail(why),
                        }
                    } else if r.file.core.mods.is_empty() && r.deps.extra.is_empty() {
                        if shared.is_empty() {
                            self.files.note(
                                "Enabled mods are client-only visuals and already apply locally.",
                            );
                        } else {
                            r.deps.extra.extend(shared.into_iter().map(Into::into));
                            self.files.reset_controls();
                            self.files
                                .note("Review the enabled mods before continuing.");
                        }
                    }
                }
            }
            Hit::Changes => self.files.set(Some(Page::Changes)),
            Hit::Position => self.files.set(Some(Page::Position)),
            Hit::Place(slot) => {
                if let Some(review) = self.files.review.as_mut() {
                    review.deps.place(slot);
                    self.files.set(Some(Page::Review));
                    self.files.note("Check the mod order before continuing.");
                }
            }
            Hit::ToggleChanged(i) => {
                if let Some(review) = self.files.review.as_mut() {
                    if let Err(why) = review.deps.toggle(&review.file, i) {
                        self.files.fail(why);
                        return;
                    }
                    // The button stays in its slot. Preserve the player's
                    // keyboard position while working through the list.
                    self.files.note.clear();
                    self.files.error = false;
                }
            }
            Hit::RetryIncluded => {
                if let Some(review) = self.files.review.as_mut() {
                    if let Err(why) = review.deps.retry_included(&review.file) {
                        self.files.fail(why);
                        return;
                    }
                    self.files.set(Some(Page::Review));
                    self.files
                        .note("Review the included ZIPs before continuing.");
                }
            }
            Hit::ForgetSkipped => {
                if let Some(review) = self.files.review.as_mut() {
                    review.deps.forget_skipped(&self.library);
                    self.files.set(Some(Page::Review));
                    self.files
                        .note("Skipped picks removed. Other choices are unchanged.");
                }
            }
            Hit::Undo => {
                if let Some(r) = self.files.review.as_mut() {
                    if r.file.core.raw_source && r.file.core.requires_campaign() {
                        r.deps.remove_last_raw_candidate();
                    } else {
                        r.deps.extra.pop();
                    }
                }
                self.files.reset_controls();
                self.files.note.clear();
                self.files.error = false;
            }
            Hit::Page(direction) => {
                self.file_scroll(direction * (self.files.metrics.viewport.h - 10).max(1));
            }
            Hit::Include => {
                self.files.include = !self.files.include;
                self.files.note.clear();
            }
            Hit::Save | Hit::SaveFirst => self.write_match(Kind::Save),
            Hit::Export if self.files.page.is_some() => self.write_match(Kind::Replay),
            Hit::Export => self.match_panel(),
            Hit::Load => self.open_match(OpenAs::Load),
            Hit::Watch => self.open_match(OpenAs::Watch),
            Hit::Host => self.open_match(OpenAs::Host),
            Hit::Continue => match self.files.page {
                Some(Page::Replace(mode) | Page::SavedFirst(mode)) => self.open_match(mode),
                Some(Page::Recovery) => self.adopt_match(),
                _ => {}
            },
            Hit::Leave if self.files.page == Some(Page::Quit) => self.quit = true,
            Hit::Leave => {
                if self.files.page == Some(Page::Leave)
                    && let Some(viewer) = self.files.viewer.as_mut()
                {
                    viewer.dirty = false;
                }
                self.session_event(SessionEvent::Leave);
            }
            _ => self.replay_action(hit),
        }
    }
}

/// Like the room and mod probes, only for the opt-in browser harness.
/// Expose rendered button coordinates and progress, never file contents.
#[cfg(target_arch = "wasm32")]
impl Client {
    pub(in crate::game) fn files_probe(&self) -> String {
        use wasm_bindgen::JsCast;
        let memory = wasm_bindgen::memory().unchecked_into::<js_sys::WebAssembly::Memory>();
        let wasm_bytes = memory
            .buffer()
            .unchecked_into::<js_sys::ArrayBuffer>()
            .byte_length();
        let f = &self.files;
        let s = self.session.as_ref();
        let viewer = f.viewer.as_deref();
        let state = match f.page {
            Some(_) if f.waiting() => "busy",
            Some(_) if f.error => "error",
            Some(Page::Files) => "files",
            Some(Page::Review) => "review",
            Some(Page::Changes) => "changes",
            Some(Page::Position) => "position",
            Some(Page::Replace(_)) => "replace",
            Some(Page::SavedFirst(_)) => "saved",
            Some(Page::Help) => "help",
            Some(Page::Leave | Page::Quit) => "leave",
            Some(Page::Recovery) => "recover",
            None if s.is_some_and(|s| s.paused) => "options",
            None if viewer.is_some_and(|v| v.seek.is_some()) => "seeking",
            None if viewer.is_some_and(|v| v.playing) => "playing",
            None if viewer.is_some() => "paused",
            None if s.is_some() => "game",
            _ => "closed",
        };
        let buttons = f
            .targets
            .list
            .iter()
            .map(|(r, h)| {
                let r = self.ui_scale().rect(*r);
                (format!("{h:?}"), [r.x + r.w / 2, r.y + r.h / 2])
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let mod_options = if self.shell.screen == Screen::Room && !self.options_open {
            self.setup_targets
                .rect_of(&super::SetupHit::ModOptions)
                .map(|r| {
                    let r = self.ui_scale().rect(r);
                    [r.x + r.w / 2, r.y + r.h / 2]
                })
        } else {
            None
        };
        serde_json::json!({
            "state": state,
            "modOptions":mod_options,
            "wasmBytes": wasm_bytes,
            "tick": s.map(|s|s.play.game.replay().ticks),
            "end": viewer.map(|v|v.end()),
            "rate": viewer.map(|v|v.rate),
            "verified": viewer.is_some_and(Playback::verified),
            "marks": viewer.map(|v|v.file.core.bookmarks.len()),
            "include": f.include,
            "mods": f.active.as_ref().and_then(|i|i.package.as_ref()).map_or(0, |p| p.packages.len()),
            "buttons": buttons,
        }).to_string()
    }
}
