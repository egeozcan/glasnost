//! Draft edits are cheap changes to a list of shared immutable archives.
//! The live installation participates only in Apply, via a separate job.

use glasnost_net::lobby::content::MAX_MODS;
use glasnost_ui::mods::{Action, Item, Manager, Tab};

use super::{
    Client, DrawList, Focus, MenuHit, ModChoice, ModLibrary, Nav, Point,
    catalog::CatalogFocus,
    mod_package::{self, LOCAL_MAX_MODS, MAX_PROFILES},
    packages,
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
        let cosmetic_only = self.lua_map.is_some();
        self.editor = Some(packages::Editor::new(draft, pack, cosmetic_only));
    }

    pub(super) fn cancel_mods(&mut self) {
        if self.editor.take().is_none() {
            return;
        }
        self.cancel_catalog_fetch();
        self.catalog.focus = None;
        self.catalog.adding_feed = false;
        self.catalog.feed_input_error = None;
        // A running import or apply owns a private snapshot. Invalidate its
        // reply even if the player immediately opens a second manager.
        if self.mod_ticket.take().is_some() {
            self.job = None;
            self.busy = false;
        }
        self.persist_on_mod_commit = false;
        self.reset_mod_controls();
        self.surface_persist_notice_on_status();
        self.dispatch_pending_startup();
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
        self.apply_mods_internal(true);
    }

    pub(super) fn apply_mods_internal(&mut self, persist: bool) {
        let Some(editor) = &self.editor else { return };
        if self.lua_map.is_some() && !editor.draft.all_local_cosmetic_only() {
            self.mod_error(packages::LUA_MAP_COSMETIC_ONLY.into());
            return;
        }
        let Ok(resolved) = &editor.preview else {
            return;
        };
        if self.lua_map.is_some()
            && resolved
                .as_ref()
                .is_some_and(|set| !set.packages.iter().all(|p| p.is_local_cosmetic_only()))
        {
            self.mod_error(packages::LUA_MAP_COSMETIC_ONLY.into());
            return;
        }
        if editor.draft.matches_set(self.package.as_deref()) {
            self.library = self.editor.take().unwrap().draft;
            self.cancel_catalog_fetch();
            self.catalog.focus = None;
            self.reset_mod_controls();
            if persist {
                self.persist_library();
            }
            self.surface_persist_notice_on_status();
            self.dispatch_pending_startup();
            return;
        }
        let choice = resolved
            .as_ref()
            .map_or(ModChoice::Remove, |p| ModChoice::Apply(p.clone()));
        self.persist_on_mod_commit = persist;
        self.reset_mod_controls();
        self.apply_selection(choice);
    }

    pub(super) fn edited_mods(&mut self, at: Option<usize>) {
        let count = self.editor.as_ref().map_or(0, |e| e.draft.entries.len());
        let next = match (at, count) {
            (_, 0) => Action::Add,
            (Some(i), count) => Action::Toggle(i.min(count - 1)),
            (None, LOCAL_MAX_MODS) => Action::Toggle(0),
            (None, _) => Action::Add,
        };
        self.edited_mods_at(next);
    }

    fn edited_mods_at(&mut self, next: Action) {
        self.cancel_game_gesture();
        self.menu_targets = Default::default();
        self.mod_picker = Default::default();
        let pack = self.active_pack();
        let cosmetic_only = self.lua_map.is_some();
        let Some(editor) = &mut self.editor else {
            return;
        };
        let was_valid = editor.preview.is_ok();
        editor.preview = if cosmetic_only && !editor.draft.all_local_cosmetic_only() {
            Err(packages::LUA_MAP_COSMETIC_ONLY.into())
        } else {
            editor.draft.resolve_for(pack)
        };
        editor.error = None;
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
            if action == Action::Tab(Tab::Installed)
                && self.editor.as_ref().is_some_and(|e| e.tab == Tab::Catalog)
            {
                self.switch_to_installed_tab();
            }
            return;
        }
        if matches!(
            action,
            Action::Tab(_)
                | Action::OpenCatalog
                | Action::CatalogSearchField
                | Action::CatalogClearSearch
                | Action::CatalogCompatibleOnly
                | Action::CatalogRefresh
                | Action::CatalogRetry
                | Action::CatalogNextFeed
                | Action::CatalogToggleAddFeed
                | Action::CatalogFeedUrlField
                | Action::CatalogAddFeed
                | Action::CatalogRemoveFeed
                | Action::CatalogDownload(_)
        ) {
            return self.catalog_action(action);
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        if action == Action::AddBundled {
            if editor.draft.entries.len() < LOCAL_MAX_MODS && bundled(&editor.draft).is_some() {
                return self.import_mod(ModChoice::Bundled(COMIC_BOOM), None);
            }
            return;
        }
        match action {
            Action::SaveProfile => {
                if editor.draft.entries.is_empty() {
                    return;
                }
                match editor.draft.save_profile(None) {
                    Ok(_) => {
                        let focus = if editor.draft.profiles().len() >= MAX_PROFILES {
                            if editor.draft.active_profile_index().is_some() {
                                Action::DeleteProfile
                            } else {
                                Action::NextProfile
                            }
                        } else {
                            Action::SaveProfile
                        };
                        return self.edited_mods_at(focus);
                    }
                    Err(why) => return self.mod_error(why),
                }
            }
            Action::NextProfile => {
                let Some(idx) = editor.draft.next_profile_index() else {
                    return;
                };
                match editor.draft.apply_profile(idx) {
                    Ok(_) => return self.edited_mods_at(Action::NextProfile),
                    Err(why) => return self.mod_error(why),
                }
            }
            Action::DeleteProfile => {
                let Some(idx) = editor.draft.active_profile_index() else {
                    return;
                };
                match editor.draft.delete_profile(idx) {
                    Ok(_) => {
                        let focus = if editor.draft.profiles().is_empty() {
                            if editor.draft.entries.is_empty() {
                                Action::Add
                            } else {
                                Action::SaveProfile
                            }
                        } else {
                            Action::NextProfile
                        };
                        return self.edited_mods_at(focus);
                    }
                    Err(why) => return self.mod_error(why),
                }
            }
            _ => {}
        }
        let rows = &mut editor.draft.entries;
        let at = match action {
            Action::Add if rows.len() < LOCAL_MAX_MODS => {
                self.mod_picker = packages::Picker::Requested(None);
                return;
            }
            Action::Replace(i) if i < rows.len() => {
                self.mod_picker = packages::Picker::Requested(Some(i));
                return;
            }
            Action::Reload(i) if i < rows.len() => {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(dir) = rows[i].source_dir.clone() {
                    return self.import_mod(ModChoice::Dir(dir), Some(i));
                }
                return;
            }
            Action::AllOff => {
                for entry in rows {
                    entry.enabled = false;
                }
                editor.draft.active_profile = None;
                None
            }
            Action::Sort => match editor.draft.sort_by_dependencies() {
                Ok(true) => {
                    editor.draft.active_profile = None;
                    Some(0)
                }
                Ok(false) => return,
                Err(why) => {
                    self.mod_error(why);
                    return;
                }
            },
            Action::Toggle(i) if i < rows.len() => {
                rows[i].enabled = !rows[i].enabled;
                editor.draft.active_profile = None;
                Some(i)
            }
            Action::Up(i) if i > 0 && i < rows.len() => {
                rows.swap(i, i - 1);
                editor.draft.active_profile = None;
                Some(i - 1)
            }
            Action::Down(i) if i < rows.len().saturating_sub(1) => {
                rows.swap(i, i + 1);
                editor.draft.active_profile = None;
                Some(i + 1)
            }
            Action::Remove(i) if i < rows.len() => {
                rows.remove(i);
                editor.draft.active_profile = None;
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
            if editor.tab == Tab::Catalog {
                self.catalog.focus = match self.menu_focus.at {
                    Some(MenuHit::Manage(Action::CatalogSearchField)) => Some(CatalogFocus::Search),
                    Some(MenuHit::Manage(Action::CatalogFeedUrlField)) => {
                        Some(CatalogFocus::FeedUrl)
                    }
                    _ => None,
                };
            }
        }
        if let Some(hit) = hit
            && self.menu_targets.rect_of(&hit).is_some()
        {
            self.menu_press(hit);
        }
    }

    pub(super) fn mod_manager_frame(&mut self, hover: Option<Point>) -> DrawList {
        if self.editor.as_ref().is_some_and(|e| e.tab == Tab::Catalog) {
            return self.catalog_frame(hover);
        }
        let size = self.ui_size();
        let safe = self.effective_safe();
        let notice = self
            .mod_persist_notice
            .as_ref()
            .map(|n| n.message().to_owned());
        let editor = self.editor.as_mut().expect("open manager");
        let reveal = match (std::mem::take(&mut editor.reveal), self.menu_focus.at) {
            (true, Some(MenuHit::Manage(action))) => Some(action),
            _ => None,
        };
        let items = editor
            .draft
            .entries
            .iter()
            .map(|e| {
                #[cfg(not(target_arch = "wasm32"))]
                let reloadable = e.source_dir.is_some();
                #[cfg(target_arch = "wasm32")]
                let reloadable = false;
                Item {
                    name: e.package.name(),
                    version: e.package.version(),
                    author: e.package.author(),
                    description: e.package.description(),
                    target: (!e.package.target_game().is_any())
                        .then(|| e.package.target_game().label()),
                    libraries: e.package.library_details(),
                    contents: e.package.contents(),
                    bytes: e.package.archive.len() as u32,
                    enabled: e.enabled,
                    reloadable,
                }
            })
            .collect();
        let profiles: Vec<&str> = editor
            .draft
            .profiles()
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        let active_profile = editor.draft.active_profile_index();
        let preview = match &editor.preview {
            Ok(Some(p)) => Ok(&p.overrides[..]),
            Ok(None) => Ok(&[][..]),
            Err(why) => Err(why.as_str()),
        };
        let can_sort = editor.draft.can_sort_by_dependencies();
        let matches_live = editor.draft.matches_set(self.package.as_deref());
        let (mut draw, targets, metrics, scroll) = Manager {
            items,
            bundled: bundled(&editor.draft),
            capacity: LOCAL_MAX_MODS,
            max_active: MAX_MODS,
            profiles,
            active_profile,
            profile_capacity: MAX_PROFILES,
            pending: !editor.draft.same_list(&self.library) || !matches_live,
            reset: !matches_live,
            preview,
            error: editor.error.as_deref(),
            notice: notice.as_deref(),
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
    #[cfg(any(target_arch = "wasm32", test))]
    pub(in crate::game) fn mods_probe(&self) -> String {
        use super::catalog::{CatalogLoadState, RemoteReview};
        if let Some(review) = &self.remote_review {
            return match review {
                RemoteReview::Downloading { .. } => "review:downloading".into(),
                RemoteReview::Review(_) => "review:ready".into(),
                RemoteReview::Error { .. } => "review:error".into(),
            };
        }
        let active = self.package.as_ref().map_or(0, |set| set.packages.len());
        let Some(editor) = &self.editor else {
            return format!("closed/{active}");
        };
        if editor.tab == Tab::Catalog {
            return match &self.catalog.load {
                CatalogLoadState::Idle | CatalogLoadState::Loading => "catalog:loading".into(),
                CatalogLoadState::Ready(_) => "catalog:ready".into(),
                CatalogLoadState::Error(_) => "catalog:error".into(),
            };
        }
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
