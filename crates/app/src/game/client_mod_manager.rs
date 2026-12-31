//! Draft edits are cheap changes to a list of shared immutable archives.
//! The live installation participates only in Apply, via a separate job.

use glasnost_net::lobby::content::MAX_MODS;
use glasnost_ui::mods::{Action, Item, Manager};

use super::{
    Client, DrawList, Focus, MenuHit, ModChoice, ModLibrary, Nav, Point, mod_package, packages,
};

const COMIC_BOOM: &[u8] = include_bytes!("../../../../site/mods/Comic-Boom.zip");

// The offer itself costs no ZIP slot. Once selected, the regular row owns
// the toggle, load order and removal. Removing it brings back this offer.
fn bundled(draft: &ModLibrary) -> Option<(&'static str, &'static str)> {
    let name = "Comic Boom";
    (!draft
        .entries
        .iter()
        .any(|e| e.package.name().eq_ignore_ascii_case(name)))
    .then_some((name, "Adds a BOOM! when a vehicle is destroyed."))
}

impl Client {
    pub(super) fn reset_mod_controls(&mut self) {
        self.cancel_game_gesture();
        self.menu_targets = Default::default();
        self.menu_focus = Focus::new();
        self.mod_picker = Default::default();
        self.reset_scroll();
    }

    pub(super) fn open_mod_manager(&mut self, draft: ModLibrary) {
        self.reset_mod_controls();
        let pack = self.active_pack();
        self.editor = Some(packages::Editor::new(draft, pack));
    }

    pub(super) fn cancel_mods(&mut self) {
        if self.editor.take().is_none() {
            return;
        }
        // A running import or apply owns a private snapshot. Invalidate its
        // reply even if the player immediately opens a second manager.
        if self.mod_ticket.take().is_some() {
            self.job = None;
            self.busy = false;
        }
        self.reset_mod_controls();
    }

    pub(super) fn mod_error(&mut self, message: String) {
        self.reset_mod_controls();
        if let Some(editor) = &mut self.editor {
            editor.error = Some(mod_package::diagnostic(&message));
        } else {
            self.status = message;
        }
    }

    pub(super) fn apply_mods(&mut self) {
        let Some(editor) = &self.editor else { return };
        let Ok(resolved) = &editor.preview else {
            return;
        };
        if editor.draft.same_active(&self.library) {
            self.library = self.editor.take().unwrap().draft;
            self.reset_mod_controls();
            return;
        }
        let choice = resolved
            .as_ref()
            .map_or(ModChoice::Remove, |p| ModChoice::Apply(p.clone()));
        self.reset_mod_controls();
        self.apply_selection(choice);
    }

    pub(super) fn edited_mods(&mut self, at: Option<usize>) {
        self.cancel_game_gesture();
        self.menu_targets = Default::default();
        self.mod_picker = Default::default();
        let pack = self.active_pack();
        let Some(editor) = &mut self.editor else {
            return;
        };
        let was_valid = editor.preview.is_ok();
        editor.preview = editor.draft.resolve_for(pack);
        editor.error = None;
        let next = match (at, editor.draft.entries.len()) {
            (_, 0) => Action::Add,
            (Some(i), count) => Action::Toggle(i.min(count - 1)),
            (None, MAX_MODS) => Action::Toggle(0),
            (None, _) => Action::Add,
        };
        // Show a new combination error once. Further edits to an invalid
        // draft keep the current row on screen while the player repairs it.
        self.menu_focus.at = Some(MenuHit::Manage(next));
        editor.reveal = next.in_list() && (!was_valid || editor.preview.is_ok());
        if !editor.reveal {
            self.screen_scroll = 0;
        }
    }

    pub(super) fn manage_mods(&mut self, action: Action) {
        if action == Action::Cancel {
            return self.cancel_mods();
        }
        if self.busy {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        if action == Action::AddBundled {
            if editor.draft.entries.len() < MAX_MODS && bundled(&editor.draft).is_some() {
                return self.import_mod(ModChoice::Bundled(COMIC_BOOM), None);
            }
            return;
        }
        let rows = &mut editor.draft.entries;
        let at = match action {
            Action::Add if rows.len() < MAX_MODS => {
                self.mod_picker = packages::Picker::Requested(None);
                return;
            }
            Action::Replace(i) if i < rows.len() => {
                self.mod_picker = packages::Picker::Requested(Some(i));
                return;
            }
            Action::AllOff => {
                for entry in rows {
                    entry.enabled = false;
                }
                None
            }
            Action::Sort => match editor.draft.sort_by_dependencies() {
                Ok(true) => Some(0),
                Ok(false) => return,
                Err(why) => {
                    self.mod_error(why);
                    return;
                }
            },
            Action::Toggle(i) if i < rows.len() => {
                rows[i].enabled = !rows[i].enabled;
                Some(i)
            }
            Action::Up(i) if i > 0 && i < rows.len() => {
                rows.swap(i, i - 1);
                Some(i - 1)
            }
            Action::Down(i) if i < rows.len().saturating_sub(1) => {
                rows.swap(i, i + 1);
                Some(i + 1)
            }
            Action::Remove(i) if i < rows.len() => {
                rows.remove(i);
                Some(i)
            }
            Action::Apply => return self.apply_mods(),
            _ => return,
        };
        self.edited_mods(at);
    }

    pub(super) fn mod_nav(&mut self, nav: Nav) {
        self.fling = None;
        if !self.menu_focus.shown {
            self.menu_focus.at = None;
        }
        let hit = self.menu_focus.nav(&self.menu_targets, nav);
        if let Some(editor) = &mut self.editor {
            editor.reveal = matches!(self.menu_focus.at, Some(MenuHit::Manage(a)) if a.in_list());
        }
        if let Some(hit) = hit
            && self.menu_targets.rect_of(&hit).is_some()
        {
            self.menu_press(hit);
        }
    }

    pub(super) fn mod_manager_frame(&mut self, hover: Option<Point>) -> DrawList {
        let size = self.ui_size();
        let safe = self.effective_safe();
        let editor = self.editor.as_mut().expect("open manager");
        let reveal = match (std::mem::take(&mut editor.reveal), self.menu_focus.at) {
            (true, Some(MenuHit::Manage(action))) => Some(action),
            _ => None,
        };
        let items = editor
            .draft
            .entries
            .iter()
            .map(|e| Item {
                name: e.package.name(),
                version: e.package.version(),
                author: e.package.author(),
                description: e.package.description(),
                target: (!e.package.target_game().is_any())
                    .then(|| e.package.target_game().label()),
                contents: e.package.contents(),
                bytes: e.package.archive.len() as u32,
                enabled: e.enabled,
            })
            .collect();
        let preview = match &editor.preview {
            Ok(Some(p)) => Ok(&p.overrides[..]),
            Ok(None) => Ok(&[][..]),
            Err(why) => Err(why.as_str()),
        };
        let can_sort = editor.draft.can_sort_by_dependencies();
        let (mut draw, targets, metrics, scroll) = Manager {
            items,
            bundled: bundled(&editor.draft),
            capacity: MAX_MODS,
            pending: !editor.draft.same_list(&self.library),
            reset: !editor.draft.same_active(&self.library),
            preview,
            error: editor.error.as_deref(),
            busy: self.busy,
            can_sort,
        }
        .view(size, safe, hover, self.screen_scroll, reveal);
        self.screen_scroll = scroll;
        self.update_scroll_metrics(metrics);
        if matches!(self.menu_focus.at, Some(MenuHit::Manage(a)) if a.in_list()) {
            let mut mark = DrawList::new();
            self.menu_focus.mark(&mut mark, &targets);
            draw.clipped(metrics.viewport, mark);
        } else {
            self.menu_focus.mark(&mut draw, &targets);
        }
        self.menu_targets = targets;
        draw
    }

    /// Opt-in browser test observation. No paths, labels or order.
    #[cfg(target_arch = "wasm32")]
    pub(in crate::game) fn mods_probe(&self) -> String {
        let active = self.library.active().count();
        let Some(editor) = &self.editor else {
            return format!("closed/{active}");
        };
        let state = if self.busy {
            "busy"
        } else if let Some(why) = &editor.error {
            if why.contains(": Lua line ") {
                "rejected-lua"
            } else {
                "rejected"
            }
        } else if editor.preview.is_err() {
            "invalid"
        } else {
            "draft"
        };
        format!(
            "{state}/{active}/{}/{}",
            editor.draft.entries.len(),
            editor.draft.active().count()
        )
    }
}
