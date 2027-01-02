//! Change content on an idle menu. The currently playable install, VFS and
//! local maps stay together until all the replacement's menu data is ready.

use std::sync::{Arc, Weak};

use crate::game::recording::SavedRoom;
use bytes::Bytes;
use glasnost_net::lobby::content::Offer;

use super::{
    Client, Done, Install, Job, Screen, Vfs, catalog::PersistNotice, install, mod_package,
    mod_store,
};
use glasnost_ui::mods::Tab;
use glasnost_ui::widget::Focus;
use mod_package::{ModLibrary, ModPackage, ModSet, Work};

/// Dialog lifetime is separate from the asynchronous loader's ticket.
/// A selection made on one menu must not apply after changing folders.
/// The optional row to replace expires on every edit to the draft.
#[derive(Default)]
pub(super) enum Picker {
    #[default]
    Closed,
    Requested(Option<usize>),
    Open(Arc<()>, Option<usize>),
}

/// A player action. The pre-read variant is for desktop startup.
pub enum ModChoice {
    /// A native file chosen in the open dialog.
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
    /// An unpacked native mod directory to pack in memory and load or reload.
    #[cfg(not(target_arch = "wasm32"))]
    Dir(std::path::PathBuf),
    /// A browser file chosen on this device.
    #[cfg(target_arch = "wasm32")]
    File(web_sys::File),
    /// An embedded mod, subject to the same checks as a picked ZIP.
    Bundled(&'static [u8]),
    /// A checked ZIP snapshot.
    Loaded(Arc<ModPackage>),
    /// Prepared, ordered inputs from the manager or the room.
    Apply(Arc<ModSet>),
    /// Restore the unmodified installation.
    Remove,
}

/// A single library edit and a room transfer both parse every archive
/// before attempting to resolve the rules against an installation.
pub struct Import {
    pub(super) ticket: Arc<()>,
    source: Source,
}

pub(super) const LUA_MAP_COSMETIC_ONLY: &str = "Custom --lua-map only allows client-only cosmetic mods (no gameplay rules, AI, maps or scripts).";

enum Source {
    Local {
        draft: ModLibrary,
        committed: ModLibrary,
        replace: Option<usize>,
        choice: ModChoice,
        cosmetic_only: bool,
        lifetime: Weak<()>,
    },
    Room(Box<Offer>, Bytes, Work),
}

pub(super) struct FilesRead {
    pub library: ModLibrary,
    pub layout: Option<Arc<install::LocalMap>>,
    pub saved: Option<Arc<SavedRoom>>,
}
pub(super) type ReadResult = Result<FilesRead, String>;

/// A validated draft or a complete private room selection.
pub struct Imported {
    pub(super) ticket: Arc<()>,
    result: ReadResult,
    replaced: Option<usize>,
}

impl Import {
    pub(super) fn room(offer: Offer, bytes: Vec<u8>, lifetime: Weak<()>, ticket: Arc<()>) -> Self {
        Self {
            ticket,
            source: Source::Room(
                Box::new(offer),
                bytes.into(),
                Work::until_cancelled(lifetime),
            ),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(in crate::game) fn observe_room_expansion(
        &mut self,
        notify: impl Fn(mod_package::Expansion) + 'static,
    ) {
        if let Source::Room(_, _, work) = &mut self.source {
            work.on_expand = Some(Box::new(notify));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::game) fn failed(self, reason: String) -> Imported {
        Imported {
            ticket: self.ticket,
            result: Err(reason),
            replaced: None,
        }
    }

    pub(super) async fn run(self) -> Imported {
        let mut replaced = None;
        let result = match self.source {
            Source::Local {
                mut draft,
                committed,
                replace,
                choice,
                cosmetic_only,
                lifetime,
            } => {
                let mut work = Work::until_cancelled(lifetime);
                // Remove only from this job's private snapshot, before
                // charging the new archive against slot and byte budgets.
                // The live draft survives a failed read or cancellation.
                let old = replace.map(|i| (i, draft.entries.remove(i).enabled));
                Box::pin(choice.add_to(&mut draft, &mut work))
                    .await
                    .and_then(|()| {
                        if let Some((i, enabled)) = old {
                            draft.entries[i..].rotate_right(1);
                            draft.entries[i].enabled = enabled;
                            replaced = Some(i);
                        }
                        if cosmetic_only && !draft.all_local_cosmetic_only() {
                            return Err(LUA_MAP_COSMETIC_ONLY.into());
                        }
                        draft.reuse(&committed);
                        Ok(FilesRead {
                            library: draft,
                            layout: None,
                            saved: None,
                        })
                    })
            }
            Source::Room(offer, bytes, work) => Box::pin(Self::receive(*offer, bytes, work)).await,
        };
        Imported {
            ticket: self.ticket,
            result,
            replaced,
        }
    }

    async fn receive(offer: Offer, bytes: Bytes, mut work: Work) -> ReadResult {
        work.check()?;
        if !offer.valid() || offer.size() as usize != bytes.len() {
            return Err("The received files do not match the room offer.".into());
        }
        let mut library = ModLibrary::default();
        let mut at = 0;
        // The verifier already checked the metadata, length and each digest.
        // Slices share one allocation across preparation, serving and rejoin.
        for (i, info) in offer.mods.iter().enumerate() {
            if i != 0 {
                work.pause().await?;
            }
            let end = at + info.zip.len as usize;
            Box::pin(library.import(bytes.slice(at..end), Some(info), &mut work))
                .await
                .map_err(|why| format!("ZIP {} / {} / {why}", i + 1, info.name))?;
            at = end;
        }
        let layout = if let Some(layout) = offer.layout {
            work.pause().await?;
            let start = at;
            at += layout.len as usize;
            let map = mod_package::shared_layout(bytes[start..at].to_vec())
                .map_err(|why| format!("Generated map: {why}"))?;
            Some(Arc::new(map))
        } else {
            None
        };
        work.check()?;
        let saved = if offer.resume.is_some() {
            work.pause().await?;
            Some(Box::pin(SavedRoom::receive(bytes.slice(at..), &offer, &mut work)).await?)
        } else {
            None
        };
        Ok(FilesRead {
            library,
            layout,
            saved,
        })
    }
}

impl ModChoice {
    async fn add_to(self, library: &mut ModLibrary, work: &mut Work) -> Result<(), String> {
        work.check()?;
        let limit = library.remaining()?;
        let bytes = match self {
            Self::Bundled(bytes) => Bytes::from_static(bytes),
            Self::Loaded(m) => return library.add(m),
            Self::Apply(_) | Self::Remove => return Err("Choose a mod ZIP.".into()),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) => ModPackage::read_file(&path, limit, mod_package::LOCAL_MAX_BYTES)?,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Dir(dir) => {
                let (bytes, _) = mod_package::pack::pack_bytes(&dir)?;
                ModPackage::check_file_size(
                    bytes.len() as u64,
                    limit,
                    mod_package::LOCAL_MAX_BYTES,
                )?;
                library.import(bytes, None, work).await?;
                if let Some(entry) = library.entries.last_mut() {
                    entry.source_dir = Some(dir);
                }
                return Ok(());
            }
            #[cfg(target_arch = "wasm32")]
            Self::File(file) => {
                let size = file.size();
                if size > mod_package::MAX_BYTES as f64 {
                    return Err("Choose a ZIP no larger than 64 MiB".into());
                }
                if size > limit as f64 {
                    return Err(format!(
                        "Use at most {} MiB of ZIPs. Remove an unused mod.",
                        mod_package::LOCAL_MAX_BYTES / (1024 * 1024)
                    ));
                }
                let data = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                    .await
                    .map_err(|_| "Cannot read the selected mod ZIP")?;
                work.check()?;
                let bytes = Bytes::from(js_sys::Uint8Array::new(&data).to_vec());
                ModPackage::check_file_size(
                    bytes.len() as u64,
                    limit,
                    mod_package::LOCAL_MAX_BYTES,
                )?;
                bytes
            }
        };
        library.import(bytes, None, work).await
    }

    async fn read(self, work: &mut Work) -> Result<Option<Arc<ModSet>>, String> {
        work.check()?;
        match self {
            Self::Remove => Ok(None),
            Self::Apply(set) => Ok(Some(set)),
            choice => {
                let mut library = ModLibrary::default();
                choice.add_to(&mut library, work).await?;
                library.resolve()
            }
        }
    }

    pub(super) async fn run(
        self,
        mut vfs: Vfs,
        pack: Option<glasnost_mapgen::Pack>,
        cosmetic_only_required: bool,
        ticket: Arc<()>,
        lifetime: Option<Weak<()>>,
    ) -> Done {
        let mut work = lifetime.map(Work::until_cancelled).unwrap_or_default();
        let package = match Box::pin(self.read(&mut work)).await {
            Ok(m) => m,
            Err(e) => {
                return Done::Mod {
                    vfs,
                    ticket,
                    package: None,
                    menu: Err(e),
                };
            }
        };
        if cosmetic_only_required
            && package
                .as_ref()
                .is_some_and(|p| !p.packages.iter().all(|pkg| pkg.is_local_cosmetic_only()))
        {
            return Done::Mod {
                vfs,
                ticket,
                package: None,
                menu: Err(LUA_MAP_COSMETIC_ONLY.into()),
            };
        }
        if let Some(p) = &package
            && let Some(pack) = pack
            && let Err(why) = p.check_target(pack)
        {
            return Done::Mod {
                vfs,
                ticket,
                package,
                menu: Err(why),
            };
        }
        // A previous game may have left a theater or a side mounted.
        let options = *vfs.game_options();
        vfs.mount_startup(options).await;
        let rules = package
            .as_ref()
            .map(|p| p.rules.clone())
            .unwrap_or_default();
        // design: #631 R7 P1.1: Apply-time listener check admits ordinary scripts
        // or any campaign `mission: true` controller; per-launch validation still
        // enforces exact resolved `LaunchPrograms` via `Game::validate_action_scripts`.
        let subscribed = package
            .as_ref()
            .is_some_and(|p| p.has_any_action_listener());
        let menu = match work.check() {
            Ok(()) => Box::pin(install::prepare_with_listener(
                &mut vfs,
                &rules,
                Some(subscribed),
            ))
            .await
            .map(Box::new),
            Err(why) => Err(why),
        };
        Done::Mod {
            vfs,
            ticket,
            package,
            menu,
        }
    }
}

pub(super) fn ready(install: &Install, package: Option<&ModSet>) -> String {
    let Some(m) = package else {
        return format!("Install ready: {}.", install.summary);
    };
    let mut hint = if m.scripts.is_empty() {
        String::from("Ready for Skirmish or a shared room.")
    } else if m.duplicate_scripts {
        // Desktop startup can apply valid ZIPs without showing the manager.
        String::from(
            "Duplicate Gameplay Lua. Check Mods. Scripts run in shared rooms and regular Skirmish.",
        )
    } else {
        String::from(
            "Gameplay Lua runs automatically in shared rooms and in Skirmish with Deathmatch off.",
        )
    };
    if m.ai.is_some() && !m.ais.is_empty() {
        hint.push_str(" Choose Lua or a mod AI opponent.");
    } else if m.ai.is_some() {
        hint.push_str(" Choose Lua for the mod opponent.");
    } else if !m.ais.is_empty() {
        hint.push_str(" Choose a mod AI in Skirmish Setup.");
    }
    if !m.maps.is_empty() {
        hint.push_str(" Extra maps start with Mod.");
    }
    if !m.generators.is_empty() {
        hint.push_str(" Find designs in Choose map > Generate map.");
    }
    hint
}

/// Only a successful Apply can replace the mounted set and library.
/// A failed import affects neither the draft nor the mounted selection.
pub(super) struct Editor {
    lifetime: Arc<()>,
    pub(super) draft: ModLibrary,
    pub(super) preview: Result<Option<Arc<ModSet>>, String>,
    pub(super) error: Option<String>,
    pub(super) reveal: bool,
    pub(super) tab: Tab,
}

impl Editor {
    pub(super) fn new(
        draft: ModLibrary,
        pack: Option<glasnost_mapgen::Pack>,
        cosmetic_only: bool,
    ) -> Self {
        let preview = if cosmetic_only && !draft.all_local_cosmetic_only() {
            Err(LUA_MAP_COSMETIC_ONLY.into())
        } else {
            draft.resolve_for(pack)
        };
        Self {
            lifetime: Arc::new(()),
            preview,
            draft,
            error: None,
            reveal: false,
            tab: Tab::Installed,
        }
    }
}

impl Client {
    /// Attach a persistent mod store (desktop file store or test memory store).
    /// Persisted mods are hydrated once an install is mounted unless CLI `--mod`
    /// overrides startup.
    pub fn attach_mod_store(&mut self, store: Box<dyn mod_store::ModStore>) {
        self.mod_store = Some(store);
        self.mod_store_restored = false;
    }

    /// Receive asynchronously hydrated browser mod library data from IndexedDB.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(in crate::game) fn web_mod_store_loaded(&mut self, outcome: mod_store::HydrateOutcome) {
        if self.mod_store_restored {
            return;
        }
        if self.install.is_none() || !self.idle_menu() {
            self.pending_web_hydrated = Some(outcome);
            return;
        }
        self.settle_web_hydration(outcome);
        self.dispatch_pending_startup();
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) fn settle_web_hydration(&mut self, outcome: mod_store::HydrateOutcome) {
        self.mod_store_restored = true;
        match outcome {
            mod_store::HydrateOutcome::Empty => {
                self.mod_store_read_only = false;
                if matches!(self.mod_persist_notice, Some(PersistNotice::ReadOnly(_))) {
                    self.mod_persist_notice = None;
                }
                if self.status == "Loading saved mod library..."
                    && let Some(i) = &self.install
                {
                    self.status = ready(i, self.active_mod());
                }
                self.preserve_pending_mount_error();
                self.surface_persist_notice_on_status();
            }
            mod_store::HydrateOutcome::Failed(why) => {
                self.mod_store_read_only = true;
                self.mod_persist_notice = Some(PersistNotice::ReadOnly(format!(
                    "Saved mods could not be read ({why}). Changes apply for this session only."
                )));
                if self.status == "Loading saved mod library..."
                    && let Some(i) = &self.install
                {
                    self.status = ready(i, self.active_mod());
                }
                self.preserve_pending_mount_error();
                self.surface_persist_notice_on_status();
            }
            mod_store::HydrateOutcome::Loaded(hydrated) => {
                if hydrated.had_io_error {
                    self.mod_store_read_only = true;
                    self.mod_persist_notice = Some(PersistNotice::ReadOnly(
                        "Some saved mods could not be read; changes are kept for this session only so saved archives are not overwritten."
                            .into(),
                    ));
                } else {
                    self.mod_store_read_only = false;
                    if matches!(self.mod_persist_notice, Some(PersistNotice::ReadOnly(_))) {
                        self.mod_persist_notice = None;
                    }
                }
                if self.startup_mod.is_none()
                    && self.offer_mod()
                    && self.library.entries.is_empty()
                    && self.library.profiles.is_empty()
                {
                    self.apply_restored_library(hydrated);
                }
                if self.pending_restore_library.is_none() {
                    if self.status == "Loading saved mod library..."
                        && let Some(i) = &self.install
                    {
                        self.status = ready(i, self.active_mod());
                    }
                    self.preserve_pending_mount_error();
                    self.surface_persist_notice_on_status();
                }
            }
        }
    }

    /// Re-arm web mod store hydration after mounting a different install folder.
    /// Returns `true` when the web shell should re-load IndexedDB state.
    /// Retains `mod_store_read_only` until the replacement load succeeds cleanly.
    #[cfg(test)]
    pub(in crate::game) fn reset_web_mod_store_for_remount(&mut self) -> bool {
        if !self.offer_mod() || self.startup_mod.is_some() {
            return false;
        }
        self.mod_store_restored = false;
        self.pending_web_hydrated = None;
        true
    }

    /// Take the latest queued browser IndexedDB persistence payload, if any.
    #[cfg(target_arch = "wasm32")]
    pub(in crate::game) fn take_pending_mod_save(&mut self) -> Option<mod_store::PendingSave> {
        self.pending_mod_save.take()
    }

    pub(super) fn persist_library(&mut self) {
        if !self.mod_store_restored || self.mod_store_read_only {
            if self.mod_persist_notice.is_none() {
                self.mod_persist_notice = Some(PersistNotice::NoStore(
                    "Session-only: changes are not saved to local storage.".into(),
                ));
            }
            return;
        }
        if !self.has_persistent_mod_store() {
            if self.mod_persist_notice.is_none() {
                self.mod_persist_notice = Some(PersistNotice::NoStore(
                    "Session-only: changes are not saved to local storage.".into(),
                ));
            }
            return;
        }
        let state = mod_store::PersistedState::from_library(&self.library);
        let zips = mod_store::collect_library_zips(&self.library);
        if let Some(store) = self.mod_store.as_ref() {
            match store.save(&state, &zips) {
                Ok(()) => self.mod_persist_succeeded(),
                Err(e) => {
                    log::warn!("mod library not persisted: {e}");
                    self.mod_persist_failed(e);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if self.web_mod_store_attached {
            match state.to_json() {
                Ok(state_json) => {
                    let keep = state.referenced_digests().into_iter().collect();
                    self.pending_mod_save = Some(mod_store::PendingSave {
                        state_json,
                        zips,
                        keep,
                    });
                }
                Err(e) => {
                    log::warn!("mod library not serialized: {e}");
                    self.mod_persist_failed(e);
                }
            }
        }
    }

    pub(super) fn apply_restored_library(&mut self, hydrated: mod_store::Hydrated) {
        if hydrated.had_io_error {
            self.mod_store_read_only = true;
            self.mod_persist_notice = Some(PersistNotice::ReadOnly(
                "Some saved mods could not be read; changes are kept for this session only so saved archives are not overwritten."
                    .into(),
            ));
        } else {
            self.mod_store_read_only = false;
            if matches!(self.mod_persist_notice, Some(PersistNotice::ReadOnly(_))) {
                self.mod_persist_notice = None;
            }
        }
        if hydrated.library.entries.is_empty() && hydrated.library.profiles.is_empty() {
            if !hydrated.warnings.is_empty() {
                self.status = mod_package::diagnostic(&format!(
                    "Saved mods could not be loaded: {}",
                    hydrated.warnings.join(" ")
                ));
            }
            self.preserve_pending_mount_error();
            self.surface_persist_notice_on_status();
            return;
        }
        if self.lua_map.is_some() && !hydrated.library.all_local_cosmetic_only() {
            self.status = mod_package::diagnostic(LUA_MAP_COSMETIC_ONLY);
            return;
        }
        let pack = self.active_pack();
        match hydrated.library.resolve_for(pack) {
            Ok(Some(set)) => {
                self.pending_restore_library = Some(hydrated.library);
                self.pending_restore_warnings = hydrated.warnings;
                self.persist_on_mod_commit = false;
                self.apply_selection(ModChoice::Apply(set));
            }
            Ok(None) => {
                self.library = hydrated.library;
                if !hydrated.warnings.is_empty() {
                    self.status = mod_package::diagnostic(&format!(
                        "{} ({})",
                        self.status,
                        hydrated.warnings.join(" ")
                    ));
                }
                self.preserve_pending_mount_error();
                self.surface_persist_notice_on_status();
            }
            Err(why) => {
                self.library = hydrated.library;
                let suffix = if hydrated.warnings.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", hydrated.warnings.join(" "))
                };
                self.status = mod_package::diagnostic(&format!(
                    "Saved mods not applied: {why} Open Mods to adjust.{suffix}"
                ));
                self.preserve_pending_mount_error();
                self.surface_persist_notice_on_status();
            }
        }
    }

    pub(super) fn imported(&mut self, done: Imported) {
        if self.preparing_content() {
            return self.imported_room(done.ticket, done.result);
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        match done.result {
            Ok(FilesRead { mut library, .. }) => {
                if self.lua_map.is_some() && !library.all_local_cosmetic_only() {
                    self.mod_error(LUA_MAP_COSMETIC_ONLY.into());
                    return;
                }
                let row = done.replaced.unwrap_or(library.entries.len() - 1);
                library.active_profile = None;
                editor.draft = library;
                self.edited_mods(Some(row));
            }
            Err(why) => self.mod_error(why),
        }
    }

    // Called only for a local start, before the first tick. Refresh the
    // report's opening checkpoint once, with all selected inputs bound.
    pub(super) fn install_local_scripts(
        &self,
        session: &mut super::Session,
    ) -> Result<(), glasnost_sim::save::SaveError> {
        Self::bind_local_scripts(session, self.active_mod(), self.lua_ai.as_ref())
    }

    pub(super) fn bind_local_scripts(
        session: &mut super::Session,
        package: Option<&ModSet>,
        loose: Option<&glasnost_ai::lua::Program>,
    ) -> Result<(), glasnost_sim::save::SaveError> {
        let game = &mut session.play.game;
        if game.replay().setup.sandbox || glasnost_sim::deathmatch::active(&game.world) {
            return Ok(());
        }
        let default_ai = package.and_then(|m| m.ai.as_ref()).or(loose).filter(|_| {
            game.seats()
                .iter()
                .any(|s| s.choice().script == glasnost_ai::lua::ID)
        });
        let has_named_seat = game
            .seats()
            .iter()
            .any(|s| glasnost_ai::scripts::mod_ai_index(s.choice().script).is_some());
        let named = if has_named_seat {
            package.map(ModSet::ai_programs).unwrap_or_default()
        } else {
            Vec::new()
        };
        if default_ai.is_some() || has_named_seat {
            game.set_lua_programs(default_ai, &named)?;
        }
        if let Some(m) = package.filter(|m| !m.scripts.is_empty()) {
            game.set_gameplay_scripts(&m.scripts)?;
        }
        game.validate_action_scripts()?;
        if default_ai.is_some() || has_named_seat || game.gameplay_script_count() != 0 {
            session.play.capture.refresh_start(game);
        }
        Ok(())
    }

    /// The base installation pack of the currently mounted install, if any.
    pub(super) fn active_pack(&self) -> Option<glasnost_mapgen::Pack> {
        self.install.as_ref().map(|_| self.generation.pack)
    }

    /// The current local selection, including while a removal is in flight.
    pub fn active_mod(&self) -> Option<&ModSet> {
        self.package.as_deref()
    }

    pub(super) fn allows_mod_store(&self) -> bool {
        !self.benchmark
            && (self.lua_map.is_none()
                || self
                    .active_mod()
                    .is_some_and(|m| m.packages.iter().all(|p| p.is_local_cosmetic_only()))
                || (!self.library.entries.is_empty() && self.library.all_local_cosmetic_only()))
            && self.lua_ai.is_none()
            && (self.rule_files.is_empty() || self.active_mod().is_some())
    }

    pub(super) fn offer_mod(&self) -> bool {
        self.install.is_some() && self.vfs.is_some() && self.allows_mod_store()
    }

    pub(in crate::game) fn idle_menu(&self) -> bool {
        self.shell.screen == Screen::Menu
            && self.editor.is_none()
            && self.remote_review.is_none()
            && !self.files.modal()
            && self.net.is_none()
            && self.session.is_none()
            && !self.busy
            && self.job.is_none()
    }

    pub(in crate::game) fn take_mod_picker(&mut self) -> Option<Arc<()>> {
        let Picker::Requested(replace) = self.mod_picker else {
            return None;
        };
        let ticket = Arc::new(());
        self.mod_picker = Picker::Open(ticket.clone(), replace);
        Some(ticket)
    }

    pub(in crate::game) fn mod_picked(&mut self, ticket: Arc<()>, choice: Option<ModChoice>) {
        if let Picker::Open(ref t, replace) = self.mod_picker
            && Arc::ptr_eq(t, &ticket)
        {
            self.mod_picker = Picker::Closed;
            if let Some(choice) = choice {
                self.import_mod(choice, replace);
            }
        }
    }

    pub(super) fn import_mod(&mut self, choice: ModChoice, replace: Option<usize>) {
        if let Some(editor) = &self.editor
            && !self.busy
        {
            self.mod_picker = Picker::Closed;
            self.begin_job(Job::Import(Import {
                ticket: Arc::new(()),
                source: Source::Local {
                    draft: editor.draft.clone(),
                    committed: self.library.clone(),
                    replace,
                    choice,
                    cosmetic_only: self.lua_map.is_some(),
                    lifetime: Arc::downgrade(&editor.lifetime),
                },
            }));
        }
    }

    /// Accept a local selection only from the same idle menu where it
    /// makes sense. A late dialog can never replace a running game.
    pub fn select_mod(&mut self, choice: ModChoice) {
        if !self.idle_menu()
            || !self.offer_mod()
            || matches!(choice, ModChoice::Remove) != self.active_mod().is_some()
        {
            return;
        }
        self.mod_store_restored = true;
        #[cfg(any(target_arch = "wasm32", test))]
        {
            self.pending_web_hydrated = None;
        }
        self.persist_on_mod_commit = true;
        self.apply_selection(choice);
    }

    pub(super) fn apply_selection(&mut self, choice: ModChoice) {
        let Some(vfs) = self.vfs.clone() else { return };
        if self.editor.is_none() {
            self.status = if matches!(choice, ModChoice::Remove) {
                "Restoring the base game..."
            } else {
                "Reading the mod package..."
            }
            .into();
        }
        self.begin_job(Job::Mod {
            choice,
            vfs,
            pack: self.active_pack(),
            cosmetic_only_required: self.lua_map.is_some(),
            ticket: Arc::new(()),
            lifetime: self.editor.as_ref().map(|e| Arc::downgrade(&e.lifetime)),
        });
    }

    /// Also used when the native worker loses the mounted game. The next
    /// setup must never inherit the old mod's seats, credits or map search.
    pub(super) fn replace_package(&mut self, package: Option<Arc<ModSet>>) {
        self.library = self
            .editor
            .take()
            .map(|e| e.draft)
            .or_else(|| self.pending_restore_library.take())
            .unwrap_or_else(|| ModLibrary::from_active(package.as_deref()));
        if self.package.is_none() && package.is_none() {
            return; // Keep standalone overrides and ordinary remounts intact.
        }
        self.rule_files = package
            .as_ref()
            .map(|p| p.rules.clone())
            .unwrap_or_default();
        self.close_options();
        self.package = package;
        self.shell.setup = None;
        // Deathmatch supplies its own credits and opponents. Leave the
        // independent --dummy choice alone.
        self.shell.deathmatch = false;
        self.shell.picker = Default::default();
        self.shell.picker.query = self.settings.maps.clone();
        self.setup_focus = Focus::new();
        self.audio = None;
        self.captions.clear();
    }

    pub(super) fn installed(&mut self, vfs: Vfs, mut i: Install, package: Option<Arc<ModSet>>) {
        crate::status::publish_mount(Some(vfs.archives().len()));
        self.vfs = Some(vfs);
        self.rules_error = None;
        self.status = ready(&i, package.as_deref());
        let restore_warnings = std::mem::take(&mut self.pending_restore_warnings);
        let is_base_mount =
            package.is_none() && self.editor.is_none() && self.pending_restore_library.is_none();
        self.replace_package(package);
        if !restore_warnings.is_empty() {
            self.status = mod_package::diagnostic(&format!(
                "{} ({})",
                self.status,
                restore_warnings.join(" ")
            ));
        }
        if std::mem::take(&mut self.persist_on_mod_commit) {
            self.persist_library();
        }
        self.reset_generator(&i);
        crate::game::strings::apply_country_names(
            &mut i.setup,
            self.package.as_deref().and_then(|p| p.strings.as_ref()),
        );
        i.setup.mod_ais = self
            .package
            .as_deref()
            .map(ModSet::ai_names)
            .unwrap_or_default();
        let mut blind = i.setup.clone();
        blind.colours = install::colour_blind_swatches();
        self.blind_rules = Some(Box::new(blind));
        self.install = Some(i);
        if self.shell.screen == Screen::Setup {
            self.refilter_maps();
        }
        self.previews = Default::default();
        self.palettes = None;
        if let Some(library) = self.startup_mod.take() {
            self.mod_store_restored = true;
            #[cfg(any(target_arch = "wasm32", test))]
            {
                self.pending_web_hydrated = None;
            }
            if self.lua_map.is_some() && !library.all_local_cosmetic_only() {
                self.status = mod_package::diagnostic(LUA_MAP_COSMETIC_ONLY);
            } else {
                self.open_mod_manager(library);
                self.apply_mods_internal(false);
            }
        } else if is_base_mount && self.offer_mod() && !self.mod_store_restored {
            #[cfg(any(target_arch = "wasm32", test))]
            if let Some(outcome) = self.pending_web_hydrated.take() {
                self.settle_web_hydration(outcome);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if !self.mod_store_restored
                && let Some(store) = self.mod_store.as_deref()
            {
                self.mod_store_restored = true;
                match mod_store::hydrate_from_store(store) {
                    mod_store::HydrateOutcome::Empty => {
                        self.mod_store_read_only = false;
                        if matches!(self.mod_persist_notice, Some(PersistNotice::ReadOnly(_))) {
                            self.mod_persist_notice = None;
                        }
                    }
                    mod_store::HydrateOutcome::Loaded(hydrated) => {
                        self.apply_restored_library(hydrated);
                    }
                    mod_store::HydrateOutcome::Failed(why) => {
                        self.mod_store_read_only = true;
                        self.mod_persist_notice = Some(PersistNotice::ReadOnly(format!(
                            "Saved mods could not be read ({why}). Changes apply for this session only."
                        )));
                    }
                }
            }
        }
        self.preserve_pending_mount_error();
        self.surface_persist_notice_on_status();
        self.dispatch_pending_startup();
    }

    pub(super) fn skirmish_defaults(&mut self) {
        let (Some(m), Some(i), Some(s)) = (&self.package, &self.install, &mut self.shell.setup)
        else {
            return;
        };
        s.mod_options = self.settings.mod_options.resolve(m);
        if m.ai.is_some() {
            s.slots[1].ai.script = glasnost_ai::lua::ID;
        } else if !m.ais.is_empty() {
            s.slots[1].ai.script = glasnost_ai::scripts::MOD_ID_BASE;
        }
        if !m.maps.is_empty() {
            let at = i.maps.len();
            s.choose_map(at, self.map_list.entries());
            let query = &mut self.shell.picker.query;
            if !self.map_list.rows(query).2.contains(&at) {
                *query = glasnost_ui::mappick::MapQuery {
                    sort: query.sort,
                    ..Default::default()
                };
            }
        }
    }
}
