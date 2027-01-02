//! Short, actionable file summaries. Details scroll independently of
//! the action buttons, even on a phone in landscape.

use glasnost_net::lobby::content::{MAX_LAYOUT, ModInfo};
use glasnost_ui::{
    draw::{DrawList, colour},
    geom::{Point, SafeArea},
    records::{self, Hit, Panel, Transport},
    shell::Screen,
};

use super::{Client, Page, Pick, Review, Roster};
use crate::game::recording::{Kind, Origin, Source};

fn size(bytes: u32) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", f64::from(bytes) / (1024.0 * 1024.0))
    } else {
        format!("{} KiB", bytes.div_ceil(1024))
    }
}

// Disclose the match policy once, alongside the first relevant ZIP. A
// replacement can be the only row with an AI or gameplay entry point.
struct ModRows {
    script_notice: Option<&'static str>,
}

impl ModRows {
    fn new(setup: &glasnost_sim::world::GameSetup, roster: Option<&Roster>) -> Self {
        let notice = if setup.sandbox
            || matches!(
                setup.skirmish.mode,
                glasnost_sim::deathmatch::Mode::Deathmatch(_)
            )
            || (setup.skirmish.network && roster.is_none_or(|r| !r.shared_scripts))
        {
            "Package AI and gameplay scripts stay off in this match."
        } else {
            "AI and gameplay scripts can run Lua modules from other selected ZIPs, even those with no entry points."
        };
        Self {
            script_notice: Some(notice),
        }
    }

    fn for_review(review: &Review) -> Self {
        let core = &review.file.core;
        Self::new(&core.journal.setup, core.roster.as_ref())
    }

    fn describe(&mut self, p: &mut Panel, row: usize, m: &ModInfo, source: &str, exact: bool) {
        let code = u32::from_be_bytes(m.zip.digest[..4].try_into().unwrap());
        let mut line = format!(
            "{}. {}   /   {}   /   {}   #{code:08x}",
            row + 1,
            m.name,
            source,
            size(m.zip.len)
        );
        if m.scripts.ai {
            line.push_str("   Lua AI");
        }
        if m.scripts.gameplay > 0 {
            line.push_str(&format!("   Gameplay Lua ({})", m.scripts.gameplay));
        }
        let match_scripts = m.scripts.ai || m.scripts.gameplay > 0;
        if m.scripts.generators {
            line.push_str("   Lua map generator (not run)");
        } else if !match_scripts {
            line.push_str("   No Lua entry points");
        }
        p.note(line, if exact { colour::TEXT } else { colour::ACCENT });
        if match_scripts && let Some(notice) = self.script_notice.take() {
            p.note(notice, colour::ACCENT);
        }
    }
}

fn loose(p: &mut Panel, rules: bool, lua: bool) {
    if rules {
        p.note(
            "Needs the same local --rules files. These stay private.",
            colour::ACCENT,
        );
    }
    if lua {
        p.note(
            "Needs the original --lua-ai. Its source stays private.",
            colour::ACCENT,
        );
    }
}

impl Client {
    fn file_summary(&self) -> Panel {
        let f = &self.files;
        if f.waiting() {
            let mut p = Panel::new("MATCH FILE");
            if let Some(rebuild) = f.staged.as_ref().and_then(|s| s.rebuild.as_ref()) {
                p.line(format!(
                    "Rebuilding from orders    /    Tick {} of {}",
                    rebuild.game.replay().ticks,
                    rebuild.target
                ));
                p.line("The original game stays open until verification finishes.");
            } else {
                p.line(match f.pick {
                    Some(_) if !f.chosen => "Waiting for the file dialog...",
                    Some(Pick::Write(..)) => "Writing the match file to disk...",
                    Some(_) => "Reading the selected file...",
                    None if f.writing.is_some() => "Preparing the match file...",
                    None => "Checking the match and its files...",
                });
            }
            p.button(Hit::Back, "Cancel");
            return p;
        }
        let mut p = match f.page.unwrap_or(Page::Files) {
            Page::Files if self.session.is_none() => {
                let mut p = Panel::new("SAVES & REPLAYS");
                p.line("Open a saved game or replay");
                p.line("Choose a .gsave, .greplay or compatible .replay file. The game checks the map, mods and version before opening.");
                p.note(
                    "During a match, open Options to save or export a replay.",
                    colour::DIM,
                );
                p.button(Hit::Open, "Open file");
                p
            }
            Page::Files | Page::Leave | Page::Quit => {
                let replay = f.viewer.is_some();
                let quit = f.page == Some(Page::Quit);
                let leave = quit || f.page == Some(Page::Leave);
                let unsaved = leave && f.viewer.as_ref().is_some_and(|v| v.dirty);
                let finished = matches!(self.shell.screen, Screen::End(_));
                let mut p = Panel::new(if unsaved {
                    "UNSAVED BOOKMARKS"
                } else if replay || finished {
                    "EXPORT REPLAY"
                } else {
                    "SAVE & REPLAY"
                });
                if let (Some(s), Some(i)) = (self.session.as_ref(), f.active.as_ref()) {
                    let tick = f
                        .viewer
                        .as_ref()
                        .map_or_else(|| s.play.game.replay().ticks, |v| v.end());
                    let mode = if s.network {
                        "Multiplayer"
                    } else if replay {
                        "Replay"
                    } else if s.play.watching() {
                        "Watch"
                    } else {
                        "Skirmish"
                    };
                    p.line(format!(
                        "{}    /    {mode}    /    Tick {tick}",
                        i.map.label
                    ));
                    if unsaved {
                        p.note(
                            "Export the annotated replay to keep your bookmarks before leaving.",
                            colour::ACCENT,
                        );
                    } else if leave {
                        p.line("Check the exported replay before leaving.");
                    } else if s.network && !finished {
                        p.note("Play continues. Only orders already received by the simulation are saved.",colour::ACCENT);
                    } else if replay {
                        p.line("Export the entire replay, including your bookmarks.");
                    } else if finished {
                        p.line("Keep the full match through the final result.");
                    } else {
                        p.line("Save to continue later, or export the match so far to watch it.");
                    }
                    let disputed = self.is_mission_disputed();
                    let raw_campaign_viewer = f
                        .viewer
                        .as_ref()
                        .is_some_and(|v| v.file.core.raw_source && v.file.core.requires_campaign());
                    if !replay && !finished {
                        if disputed {
                            p.note(
                                "Saving is disabled for a disputed or unconfirmed co-op campaign run. Export a diagnostic replay instead.",
                                colour::BAD,
                            );
                        } else {
                            p.button(Hit::Save, "Save game");
                        }
                    }
                    if raw_campaign_viewer {
                        p.note(
                            "Raw campaign mission replays are read-only and cannot be re-exported.",
                            colour::ACCENT,
                        );
                    } else {
                        p.button(
                            Hit::Export,
                            if disputed && !replay {
                                "Export diagnostic replay"
                            } else {
                                "Export replay"
                            },
                        );
                    }
                    if leave {
                        p.button(
                            Hit::Leave,
                            match (quit, unsaved) {
                                (true, true) => "Discard & quit",
                                (true, false) => "Quit game",
                                (false, true) => "Discard & exit",
                                (false, false) => "Exit replay",
                            },
                        );
                    }
                    if !s.network && !replay && !finished {
                        p.button(Hit::Open, "Load file");
                    }
                    let mods = i.mods();
                    if !mods.is_empty() {
                        p.include = Some(f.include);
                        let bytes = mods.iter().map(|m| m.zip.len).sum::<u32>();
                        p.note(
                            format!(
                                "{} active mod{}   /   {}",
                                mods.len(),
                                if mods.len() == 1 { "" } else { "s" },
                                size(bytes)
                            ),
                            colour::GOOD,
                        );
                        let mut rows = ModRows::new(&s.play.game.replay().setup, i.roster.as_ref());
                        for (row, m) in mods.iter().enumerate() {
                            rows.describe(
                                &mut p,
                                row,
                                m,
                                if f.include { "Included" } else { "Reference" },
                                true,
                            );
                        }
                        if f.include {
                            p.note("Includes complete ZIPs, including scripts and unused files. Share only with permission.",colour::ACCENT);
                        } else {
                            p.line("References only. You will need these ZIPs to reopen the file after leaving.");
                        }
                    } else {
                        p.note("No active mod ZIPs.", colour::DIM);
                    }
                    if let Some(layout) = &i.layout {
                        if layout.bytes.len() > MAX_LAYOUT as usize {
                            p.note(
                                "This generated map exceeds the portable layout limit.",
                                colour::BAD,
                            );
                        } else {
                            p.line("The finished generated map is included.");
                        }
                    }
                    loose(&mut p, i.loose_rules, i.loose_ai);
                    match f.viewer.as_ref().map_or(i.origin, |v| v.file.core.origin) {
                        Origin::Recovered => {
                            p.note("Recovered copy. Local play only.", colour::ACCENT)
                        }
                        Origin::Unverified => p.note(
                            "Unverified replay. Exporting keeps this warning.",
                            colour::ACCENT,
                        ),
                        Origin::Disputed => p.note(
                            "Disputed co-op campaign replay. Diagnostic read-only copy.",
                            colour::BAD,
                        ),
                        Origin::Exact => {}
                    }
                }
                p
            }
            Page::Position => {
                let review = f.review.as_ref().expect("file under review");
                let mut rows = ModRows::for_review(review);
                let mut p = Panel::new("MOD ORDER");
                if let Some(last) = review.deps.extra.last() {
                    p.line(format!("Where should {} load?", last.package.name()));
                    p.line("Choose the ZIP it replaces. Later mods can override earlier ones.");
                    for (i, original) in review.file.core.mods.iter().enumerate() {
                        if review.deps.can_place(i) {
                            let here = last.slot == Some(i);
                            let name = if here {
                                "Replaced here"
                            } else if matches!(review.deps.rows[i], Source::Missing)
                                && review.file.zips[i].is_none()
                            {
                                "Missing"
                            } else {
                                "Skipped"
                            };
                            rows.describe(&mut p, i, original, name, here);
                            if !here {
                                p.button(Hit::Place(Some(i)), format!("Use for ZIP {}", i + 1));
                            }
                        }
                    }
                    if last.slot.is_some() {
                        p.button(Hit::Place(None), "Move to end");
                    }
                }
                p
            }
            Page::Changes => {
                let review = f.review.as_ref().expect("file under review");
                let mut rows = ModRows::for_review(review);
                let mut p = Panel::new("CHANGED ZIPS");
                p.line("Choose replacements for this match");
                p.line(
                    "Skip a version if its mod is no longer needed. Back returns to the full list.",
                );
                for (i, source) in review.deps.rows.iter().enumerate() {
                    if let Some((package, selected)) = source.alternative() {
                        rows.describe(
                            &mut p,
                            i,
                            &package.info(),
                            if selected { "Selected" } else { "Skipped" },
                            selected,
                        );
                        let action = if selected { "Skip" } else { "Use" };
                        p.button(Hit::ToggleChanged(i), format!("{action} ZIP {}", i + 1));
                    }
                }
                p
            }
            Page::Review => {
                let review = f.review.as_ref().expect("file under review");
                let mut rows = ModRows::for_review(review);
                let file = &review.file;
                let c = &file.core;
                let net = c.journal.setup.skirmish.network;
                let save = c.kind == Kind::Save;
                let mut p = Panel::new(if save { "OPEN SAVE" } else { "OPEN REPLAY" });
                let elapsed = if save && c.view.clock_units > 0 {
                    format!("Played {}", records::played(c.view.clock_units))
                } else {
                    format!(
                        "Replay time {}",
                        records::elapsed(c.journal.ticks, c.period_ms())
                    )
                };
                let mode = if net {
                    "Multiplayer"
                } else if !matches!(
                    c.journal.setup.skirmish.mode,
                    glasnost_sim::deathmatch::Mode::Standard
                ) {
                    "Deathmatch"
                } else if crate::game::play::local_house(&c.journal.setup).is_none() {
                    "Watch"
                } else {
                    "Skirmish"
                };
                p.line(format!(
                    "{}   /   {mode}   /   {elapsed}   /   Tick {}",
                    review.map().label,
                    c.journal.ticks
                ));
                let people = c
                    .roster
                    .as_ref()
                    .map(|r| r.names.join(", "))
                    .unwrap_or_else(|| {
                        c.journal
                            .setup
                            .houses
                            .iter()
                            .filter(|h| h.role == glasnost_sim::world::HouseRole::Player)
                            .map(|h| {
                                if h.ai {
                                    format!("{} (AI)", h.name)
                                } else {
                                    h.name.clone()
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    });
                p.line(people);
                p.note(
                    format!(
                        "{}   /   {}",
                        if !c.current_layout() {
                            "Journal playback"
                        } else if c.writer == crate::game::capture::build_id() {
                            "Current build"
                        } else {
                            "Different build, checking compatibility"
                        },
                        c.writer
                    ),
                    colour::DIM,
                );
                for warning in &file.warnings {
                    p.note(warning, colour::ACCENT);
                }
                match c.origin {
                    Origin::Exact => {}
                    Origin::Recovered => p.note(
                        "Recovered local copy. Multiplayer unavailable.",
                        colour::ACCENT,
                    ),
                    Origin::Unverified => p.note(
                        "Unverified recording. Check the map before playback. Viewing only.",
                        colour::ACCENT,
                    ),
                    Origin::Disputed => p.note(
                        "Disputed co-op campaign replay. Read-only diagnostic copy; cannot load or host.",
                        colour::BAD,
                    ),
                }
                let raw_campaign = c.raw_source && c.requires_campaign();
                let trial = !review.deps.exact();
                let mut missing = false;
                if raw_campaign {
                    if let Some(key) = c.journal.mission.as_ref() {
                        p.note(
                            format!(
                                "Raw campaign replay   /   {} v{}   /   mission {}",
                                key.owner_id, key.owner_version, key.mission_id
                            ),
                            colour::ACCENT,
                        );
                    }
                    for (i, pkg) in review.deps.raw_candidates.iter().enumerate() {
                        rows.describe(&mut p, i, &pkg.info(), "Staged", true);
                    }
                    match review.deps.raw_mission_status() {
                        Some(Ok(())) => p.note(
                            "Staged campaign ZIPs match the recorded mission digest.",
                            colour::GOOD,
                        ),
                        Some(Err(why)) => p.note(why, colour::ACCENT),
                        None => {}
                    }
                    if review.deps.raw_candidates.is_empty()
                        && self
                            .package
                            .as_ref()
                            .is_some_and(|p| p.packages.iter().any(|m| m.is_shared_eligible()))
                    {
                        p.button(Hit::Enabled, "Use enabled mods");
                    }
                    p.button(Hit::Add, "Add mod ZIP");
                    if !review.deps.raw_candidates.is_empty() {
                        p.button(Hit::Undo, "Remove last ZIP");
                    }
                    if review.deps.exact() {
                        p.button(Hit::Watch, "Watch replay");
                    }
                    return {
                        if !f.note.is_empty() {
                            p.lines.insert(
                                0,
                                (
                                    f.note.clone(),
                                    if f.error { colour::BAD } else { colour::GOOD },
                                ),
                            );
                        }
                        p.button(Hit::Back, "Back");
                        p
                    };
                }
                for (i, (m, source)) in c.mods.iter().zip(&review.deps.rows).enumerate() {
                    let name = match source {
                        Source::Included => "Included",
                        Source::Library(_) => "Local",
                        Source::InUse(_) => "In use",
                        Source::Located(_) => "Located",
                        Source::Missing if file.zips[i].is_some() => "Skipped",
                        Source::Missing => "Missing",
                        Source::Changed { selected: true, .. } => "Changed",
                        Source::Changed {
                            selected: false, ..
                        } => "Skipped",
                    };
                    rows.describe(&mut p, i, m, name, source.exact());
                    if let Some((replacement, selected)) = source.alternative() {
                        let choice = if selected {
                            "Using instead"
                        } else {
                            "Not selected"
                        };
                        rows.describe(&mut p, i, &replacement.info(), choice, false);
                    }
                    if let Some(package) = review.deps.at(i) {
                        rows.describe(&mut p, i, &package.info(), "Using instead", false);
                    }
                    missing |= !source.exact();
                }
                for (i, m) in review
                    .deps
                    .extra
                    .iter()
                    .filter(|p| p.slot.is_none())
                    .enumerate()
                {
                    rows.describe(&mut p, c.mods.len() + i, &m.package.info(), "Added", false);
                }
                if missing {
                    let advice = if c.journal.mod_options.is_empty() {
                        "Locate each original ZIP, or try the available mods. The map, rules and scripts must still match."
                    } else {
                        "Locate each original ZIP, or try the available mods. The map, rules, mod options and scripts must still match."
                    };
                    p.note(advice, colour::ACCENT);
                    p.button(Hit::Locate, "Locate ZIP");
                    if (0..c.mods.len()).any(|i| review.deps.retryable(file, i)) {
                        p.button(Hit::RetryIncluded, "Retry included");
                    }
                    let mut changes = review.deps.rows.iter().enumerate().filter_map(|(i, row)| {
                        row.alternative().map(|(_, selected)| (i, selected))
                    });
                    if let Some((i, selected)) = changes.next() {
                        if changes.next().is_some() {
                            p.button(Hit::Changes, "Choose versions");
                        } else {
                            p.button(
                                Hit::ToggleChanged(i),
                                if selected {
                                    "Skip changed ZIP"
                                } else {
                                    "Use changed ZIP"
                                },
                            );
                        }
                    }
                }
                if !c.mods.is_empty() || !review.deps.extra.is_empty() {
                    p.line("Continuing loads the selected ZIPs in order for this match only. Choose only ZIPs you trust.");
                } else if c.formats.is_none()
                    || c.loose_ai
                    || c.loose_rules
                    || !c.journal.mod_options.is_empty()
                    || f.error
                {
                    p.line("No mod list. If the original game used mods, add them in order.");
                    if self
                        .package
                        .as_ref()
                        .is_some_and(|p| !p.packages.is_empty())
                    {
                        p.button(Hit::Enabled, "Use enabled mods");
                    }
                } else {
                    p.note("No mod ZIPs required.", colour::GOOD);
                }
                loose(&mut p, c.loose_rules, c.loose_ai);
                if c.legacy_lua() && !c.loose_ai {
                    p.note("Lua strategy. For a custom opponent, supply its mod or start with the original --lua-ai.", colour::ACCENT);
                }
                // design: #631 R6 P1.1: positive loadability check enforces read-only Origin::Disputed.
                let campaign_ready = !c.requires_campaign() || !trial;
                if save && !net && c.origin.is_loadable() && campaign_ready {
                    p.button(Hit::Load, if trial { "Try load" } else { "Load game" });
                }
                if save && net && c.roster.is_some() && c.origin == Origin::Exact && campaign_ready
                {
                    if self.session.is_none() {
                        p.button(Hit::Host, if trial { "Try host" } else { "Host from save" });
                    } else {
                        p.note(
                            "To host this multiplayer save, reopen it from the main menu.",
                            colour::ACCENT,
                        );
                    }
                }
                if campaign_ready {
                    p.button(
                        Hit::Watch,
                        if trial { "Try replay" } else { "Watch replay" },
                    );
                }
                if !c.requires_campaign() {
                    p.button(Hit::Add, "Add mod ZIP");
                }
                if review.deps.has_skipped_picks() {
                    p.line("Forget skipped frees space used by ZIPs you picked and then skipped. Your library stays unchanged.");
                    p.button(Hit::ForgetSkipped, "Forget skipped");
                }
                if !review.deps.extra.is_empty() {
                    if (0..c.mods.len()).any(|i| review.deps.can_place(i)) {
                        p.button(Hit::Position, "Place added ZIP");
                    }
                    p.button(Hit::Undo, "Undo add");
                }
                p
            }
            Page::Replace(_) | Page::SavedFirst(_) => {
                let mut p = Panel::new("REPLACE CURRENT GAME?");
                p.line("Loading will close this game. Unsaved progress will be lost.");
                if matches!(f.page, Some(Page::SavedFirst(_))) {
                    p.note("Check the saved file before continuing.", colour::ACCENT);
                } else {
                    if let Some(m) = f.active.as_ref().and_then(|i| i.package.as_ref()) {
                        p.include = Some(f.include);
                        p.line(format!("Save first can include all {} current mod ZIPs, including scripts and unused files.",m.packages.len()));
                    }
                    p.button(Hit::SaveFirst, "Save first");
                }
                p.button(Hit::Continue, "Continue");
                p
            }
            Page::Recovery => {
                let mut p = Panel::new("RECOVERED COPY");
                p.line("Armies, production and economy matched when this game was recovered.");
                p.note("Some details, including hidden AI memory, could differ. You can continue locally. Multiplayer is disabled for this copy.",colour::ACCENT);
                p.button(Hit::Continue, "Continue locally");
                p
            }
            Page::Help => {
                let mut p = Panel::new("REPLAY CONTROLS");
                p.line("Drag or tap the timeline to jump. Use More for bookmarks and export.");
                p.line("Space   Play / pause       J / L   Back / forward 10 seconds");
                p.line("A / D   Step one tick        S / F   Slower / faster");
                p.line("Page Up / Down   Start / end     B   Add or remove bookmark");
                p.line("N / M   Previous / next mark      H   Help      Esc   Options");
                p.line("1-8   Inspect a player     0   Overview     Arrows   Pan");
                p.line("Right-drag or move to the edge to pan. Zoom with the wheel.");
                p.line("Use the sidebar for vision, fog and follow.");
                p.note("Time follows the opening game speed. Playback speed never changes recorded orders.",colour::DIM);
                p
            }
        };
        if !f.note.is_empty() {
            p.lines.insert(
                0,
                (
                    f.note.clone(),
                    if f.error { colour::BAD } else { colour::GOOD },
                ),
            );
        }
        p.button(Hit::Back, "Back");
        p
    }

    pub(in crate::game::client) fn draw_files(
        &mut self,
        d: &mut DrawList,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
    ) {
        let f = &self.files;
        let (mut draw, t) = if f.modal() {
            let (draw, t, metrics) = self.file_summary().view(size, safe, hover, f.scroll);
            self.files.metrics = metrics;
            self.files.scroll = metrics.clamp(self.files.scroll);
            (draw, t)
        } else if let (Some(v), Some(s)) = (&f.viewer, &self.session)
            && self.shell.screen == Screen::Game
            && !s.paused
            && !s.choice_modal_open()
        {
            Transport {
                tick: s.play.game.replay().ticks,
                end: v.end(),
                period: v.file.core.period_ms(),
                rate: v.rate,
                playing: v.playing,
                expanded: f.expanded,
                preview: f.preview,
                seeking: v.seek.as_ref().map(|q| q.progress()),
                bookmarks: &v.file.core.bookmarks,
                verification: v.verification(),
                message: &v.message,
            }
            .view(
                s.overlay_map(),
                self.touch_seen || glasnost_ui::geom::is_compact(size),
                hover,
            )
        } else {
            self.files.targets = Default::default();
            return;
        };
        self.files.focus.mark(&mut draw, &t);
        self.files.targets = t;
        d.extend(draw);
    }
}
