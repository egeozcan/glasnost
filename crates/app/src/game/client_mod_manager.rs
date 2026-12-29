//! Draft edits are cheap changes to a list of shared immutable archives.
//! The live installation participates only in Apply, via a separate job.

use glasnost_net::lobby::content::MAX_MODS;
use glasnost_ui::mods::{Action, Item, Manager};

use super::{
    Client, DrawList, Focus, MenuHit, ModChoice, ModLibrary, Nav, Point, mod_package, packages,
};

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
        self.editor = Some(packages::Editor::new(draft));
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
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.preview = editor.draft.resolve();
        editor.error = None;
        let next = match (at, editor.draft.entries.len()) {
            (_, 0) => Action::Add,
            (Some(i), count) => Action::Toggle(i.min(count - 1)),
            (None, MAX_MODS) => Action::Toggle(0),
            (None, _) => Action::Add,
        };
        // Keep the keyboard on the same mod after a move. A new combination
        // error takes priority over scrolling to the last row.
        self.menu_focus.at = Some(MenuHit::Manage(next));
        editor.reveal = next.in_list() && editor.preview.is_ok();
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
        let rows = &mut editor.draft.entries;
        let at = match action {
            Action::Add if rows.len() < MAX_MODS => {
                self.mod_picker = packages::Picker::Requested;
                return;
            }
            Action::AllOff => {
                for entry in rows {
                    entry.enabled = false;
                }
                None
            }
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
        if matches!(self.menu_focus.at, Some(MenuHit::Manage(a)) if a.in_list()) {
            self.scroll_focus_into_view(self.menu_focus.rect(&self.menu_targets));
        }
        if let Some(hit) = hit
            && self.menu_targets.rect_of(&hit).is_some()
        {
            self.menu_press(hit);
        }
    }

    fn draw_mods(
        &self,
        hover: Option<Point>,
    ) -> (
        DrawList,
        glasnost_ui::widget::Targets<MenuHit>,
        glasnost_ui::widget::ScrollMetrics,
    ) {
        let editor = self.editor.as_ref().unwrap();
        let items = editor
            .draft
            .entries
            .iter()
            .map(|e| Item {
                name: e.package.name(),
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
        Manager {
            items,
            capacity: MAX_MODS,
            pending: !editor.draft.same_list(&self.library),
            reset: !editor.draft.same_active(&self.library),
            preview,
            error: editor.error.as_deref(),
            busy: self.busy,
        }
        .view(
            self.ui_size(),
            self.effective_safe(),
            hover,
            self.screen_scroll,
        )
    }

    pub(super) fn mod_manager_frame(&mut self, hover: Option<Point>) -> DrawList {
        let (mut draw, mut targets, metrics) = self.draw_mods(hover);
        self.update_scroll_metrics(metrics);
        if let Some(editor) = &mut self.editor
            && std::mem::take(&mut editor.reveal)
        {
            let before = self.screen_scroll;
            let rect = self.menu_focus.at.and_then(|hit| {
                targets
                    .stops
                    .iter()
                    .find(|stop| stop.main == hit)
                    .map(|stop| stop.rect)
            });
            self.scroll_focus_into_view(rect);
            if before != self.screen_scroll {
                (draw, targets, _) = self.draw_mods(hover);
            }
        }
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
