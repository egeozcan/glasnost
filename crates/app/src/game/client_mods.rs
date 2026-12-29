//! Change content on an idle menu. The currently playable install, VFS and
//! local maps stay together until all the replacement's menu data is ready.

use std::sync::Arc;

use super::{Client, Done, Install, Job, Screen, Vfs, install, mod_package::ModPackage};
use glasnost_ui::widget::Focus;

/// Dialog lifetime is separate from the asynchronous loader's ticket.
/// A selection made on one menu must not apply after changing folders.
#[derive(Default)]
pub(super) enum Picker {
    #[default]
    Closed,
    Requested,
    Open(Arc<()>),
}

/// A player action. The pre-read variant is for desktop startup.
pub enum ModChoice {
    /// A native file chosen in the open dialog.
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
    /// A browser file chosen on this device.
    #[cfg(target_arch = "wasm32")]
    File(web_sys::File),
    /// A checked ZIP snapshot.
    Loaded(Arc<ModPackage>),
    /// In-memory package accepted from a room. Validate on the usual loader.
    Archive(Vec<u8>),
    /// Restore the unmodified installation.
    Remove,
}

impl ModChoice {
    async fn read(self) -> Result<Option<Arc<ModPackage>>, String> {
        match self {
            Self::Remove => Ok(None),
            Self::Archive(bytes) => ModPackage::parse(&bytes).map(Arc::new).map(Some),
            Self::Loaded(m) => Ok(Some(m)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) => ModPackage::read(&path).map(Arc::new).map(Some),
            #[cfg(target_arch = "wasm32")]
            Self::File(file) => {
                if file.size() > super::mod_package::MAX_BYTES as f64 {
                    return Err("Choose a ZIP no larger than 64 MiB".into());
                }
                let data = wasm_bindgen_futures::JsFuture::from(file.array_buffer())
                    .await
                    .map_err(|_| "Cannot read the selected mod ZIP")?;
                let bytes = js_sys::Uint8Array::new(&data).to_vec();
                ModPackage::parse(&bytes).map(Arc::new).map(Some)
            }
        }
    }

    pub(super) async fn run(self, mut vfs: Vfs, ticket: Arc<()>) -> Done {
        let package = match self.read().await {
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
        // A previous game may have left a theater or a side mounted.
        let options = *vfs.game_options();
        vfs.mount_startup(options).await;
        let rules = package
            .as_ref()
            .map(|p| p.rules.clone())
            .unwrap_or_default();
        let menu = install::prepare_with_rules(&mut vfs, &rules)
            .await
            .map(Box::new);
        Done::Mod {
            vfs,
            ticket,
            package,
            menu,
        }
    }
}

pub(super) fn ready(install: &Install, package: Option<&ModPackage>) -> String {
    let Some(m) = package else {
        return format!("Install ready: {}.", install.summary);
    };
    let mut hint = if m.scripts.is_empty() {
        String::from("Ready for Skirmish or a shared room.")
    } else {
        String::from(
            "Gameplay Lua runs automatically in shared rooms and in Skirmish with Deathmatch off.",
        )
    };
    if m.ai.is_some() {
        hint.push_str(" Choose Lua for the mod opponent.");
    }
    if !m.maps.is_empty() {
        hint.push_str(" Extra maps start with Mod.");
    }
    if !m.generators.is_empty() {
        hint.push_str(" Find designs in Choose map > Generate map.");
    }
    hint
}

impl Client {
    // Called only for a local start, before the first tick. Refresh the
    // report's opening checkpoint once, with all selected inputs bound.
    pub(super) fn install_local_scripts(
        &self,
        session: &mut super::Session,
    ) -> Result<(), glasnost_sim::save::SaveError> {
        let game = &mut session.play.game;
        if game.replay().setup.sandbox || glasnost_sim::deathmatch::active(&game.world) {
            return Ok(());
        }
        let package = self.active_mod();
        let ai = package
            .and_then(|m| m.ai.as_ref())
            .or(self.lua_ai.as_ref())
            .filter(|_| {
                game.seats()
                    .iter()
                    .any(|s| s.choice().script == glasnost_ai::lua::ID)
            });
        if let Some(program) = ai {
            game.set_lua_program(program)?;
        }
        if let Some(m) = package.filter(|m| !m.scripts.is_empty()) {
            game.set_gameplay_scripts(&m.scripts)?;
        }
        if ai.is_some() || game.gameplay_script_count() != 0 {
            session.play.capture.refresh_start(game);
        }
        Ok(())
    }

    /// The current local selection, including while a removal is in flight.
    pub fn active_mod(&self) -> Option<&ModPackage> {
        self.package.as_deref()
    }

    pub(super) fn offer_mod(&self) -> bool {
        self.install.is_some()
            && self.vfs.is_some()
            && !self.benchmark
            && self.lua_map.is_none()
            && self.lua_ai.is_none()
            && (self.rule_files.is_empty() || self.active_mod().is_some())
    }

    pub(in crate::game) fn idle_menu(&self) -> bool {
        self.shell.screen == Screen::Menu
            && self.net.is_none()
            && self.session.is_none()
            && !self.busy
            && self.job.is_none()
    }

    pub(in crate::game) fn take_mod_picker(&mut self) -> Option<Arc<()>> {
        if !matches!(self.mod_picker, Picker::Requested) {
            return None;
        }
        let ticket = Arc::new(());
        self.mod_picker = Picker::Open(ticket.clone());
        Some(ticket)
    }

    pub(in crate::game) fn mod_picked(&mut self, ticket: Arc<()>, choice: Option<ModChoice>) {
        if matches!(&self.mod_picker, Picker::Open(t) if Arc::ptr_eq(t, &ticket)) {
            self.mod_picker = Picker::Closed;
            if let Some(choice) = choice {
                self.select_mod(choice);
            }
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
        let Some(vfs) = self.vfs.clone() else { return };
        self.status = if matches!(choice, ModChoice::Remove) {
            "Restoring the base game..."
        } else {
            "Reading the mod package..."
        }
        .into();
        self.begin_job(Job::Mod {
            choice,
            vfs,
            ticket: Arc::new(()),
        });
    }

    /// Also used when the native worker loses the mounted game. The next
    /// setup must never inherit the old mod's seats, credits or map search.
    pub(super) fn replace_package(&mut self, package: Option<Arc<ModPackage>>) {
        if self.package.is_none() && package.is_none() {
            return; // Keep standalone overrides and ordinary remounts intact.
        }
        self.rule_files = package
            .as_ref()
            .map(|p| p.rules.clone())
            .unwrap_or_default();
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

    pub(super) fn installed(&mut self, vfs: Vfs, i: Install, package: Option<Arc<ModPackage>>) {
        crate::status::publish_mount(Some(vfs.archives().len()));
        self.vfs = Some(vfs);
        self.rules_error = None;
        self.status = ready(&i, package.as_deref());
        self.replace_package(package);
        self.reset_generator(&i);
        let mut blind = i.setup.clone();
        blind.colours = install::colour_blind_swatches();
        self.blind_rules = Some(blind);
        self.install = Some(i);
        if self.shell.screen == Screen::Setup {
            self.refilter_maps();
        }
        self.previews = Default::default();
        self.palettes = None;
        if let Some(m) = self.startup_mod.take() {
            self.select_mod(ModChoice::Loaded(m));
        }
    }

    pub(super) fn skirmish_defaults(&mut self) {
        let (Some(m), Some(i), Some(s)) = (&self.package, &self.install, &mut self.shell.setup)
        else {
            return;
        };
        if m.ai.is_some() {
            s.slots[1].ai.script = glasnost_ai::lua::ID;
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
