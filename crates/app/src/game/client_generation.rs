//! Local skirmish generation. Keep the draft and the map already in use
//! separate from one another and from the installed/network catalogue.

use std::sync::Arc;

use glasnost_ini::Document;
use glasnost_mapgen::{
    BiomeSlug, Pack, Palette, Recipe, SIZES, STARTS, THEATERS, generate_linked_with_options,
    generate_with_metadata_and_options, generators,
};
use glasnost_net::lobby::content::FileInfo;
use glasnost_sim::mod_options::ModOptions;
use glasnost_ui::mapgen::{GenHit, GeneratorView};
use glasnost_ui::mappick::{MapList, MapQuery, Shown};
use glasnost_ui::setup::{MapEntry, SetupHit};
use glasnost_ui::shell::Screen;
use glasnost_ui::widget::Focus;
use glasnost_vfs::Vfs;

use super::install::{Install, LocalMap, map_info_of, theater_label};
use super::{Client, Job, Key, mod_package::Design};

pub(super) const SEED_LEN: usize = 10;

enum Script<'a> {
    Bundled(&'static str),
    Mod(&'a Arc<Design>),
    Custom,
}

/// An owned snapshot for the loader. No shared Lua state or match RNG.
pub struct Generation {
    ticket: Arc<()>,
    recipe: Recipe,
    options: ModOptions,
    design: Arc<Design>,
    theater_idx: usize,
    palette: Option<Palette>,
    allow_biome_call: bool,
}

/// Result of a preview, with the small resolved palette even on Lua failure.
pub struct Generated {
    ticket: Arc<()>,
    theater_idx: usize,
    palette: Option<Palette>,
    result: Result<Preview, String>,
}

/// Keep sharing eligibility with the immutable bytes it describes. A local
/// generator preview can still be played if it exceeds the room limits.
pub(super) struct Preview {
    pub(super) options: ModOptions,
    pub(super) map: Arc<LocalMap>,
    /// Projection metadata stays with this local draft or accepted preview.
    /// Only the map itself is eligible for sharing.
    pub(super) roles: glasnost_mapgen::PreviewRoles,
    pub(super) sharing: Result<FileInfo, String>,
    /// Original automatic biome choice from standalone Lua `map.biome(...)`
    /// or `tilesets.json` `generator_bindings`, kept separate from the UI's
    /// manual override so toggling back to `"Auto"` restores it on the same
    /// `.map` bytes.
    pub(super) auto_biome: Option<BiomeSlug>,
    /// Auto's declaration while editing, retained on acceptance only if it won.
    pub(super) generator_binding: Option<crate::game::mod_tileset::GeneratorBinding>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) logs: Vec<String>,
}

impl Generation {
    pub(crate) fn failed(self, reason: String) -> Generated {
        Generated {
            ticket: self.ticket,
            theater_idx: self.theater_idx,
            palette: self.palette,
            result: Err(reason),
        }
    }

    pub(super) async fn run(mut self, vfs: Option<Vfs>) -> Generated {
        if let Some(mut mount) = vfs {
            match Palette::load(&mut mount, self.recipe.theater).await {
                Ok(p) => self.palette = Some(p),
                Err(why) => return self.failed(why),
            }
        }
        let Some(palette) = &self.palette else {
            return self.failed("Load a game folder first".into());
        };
        let result = match &self.design.linked {
            Some(linked) => {
                generate_linked_with_options(self.recipe, linked, palette, &self.options)
            }
            None => generate_with_metadata_and_options(
                self.recipe,
                &self.design.source,
                palette,
                self.allow_biome_call,
                &self.options,
            ),
        }
        .map(|generated| {
            let bytes = generated.bytes;
            let logs = generated.logs;
            let auto_biome = generated.biome;
            for line in &logs {
                log::info!("[mod-mapgen] {}: {line}", self.design.name);
            }
            let (info, starts, sharing) = match super::mod_package::check_layout(&bytes) {
                Ok((info, starts)) => (info, starts, Ok(FileInfo::of(&bytes))),
                Err(why) => {
                    let doc = Document::parse(&bytes, Default::default(), &mut Vec::new());
                    (map_info_of(&doc), u32::from(self.recipe.players), Err(why))
                }
            };
            let map = Arc::new(LocalMap {
                hash: glasnost_net::start::content_hash(&bytes),
                info,
                entry: MapEntry {
                    label: format!("{} #{}", self.design.name, self.recipe.seed),
                    starts,
                },
                bytes,
                biome: auto_biome.clone(),
            });
            Preview {
                options: self.options,
                map,
                roles: generated.preview_roles,
                sharing,
                auto_biome,
                generator_binding: None,
                #[cfg(not(target_arch = "wasm32"))]
                logs,
            }
        });
        Generated {
            ticket: self.ticket,
            theater_idx: self.theater_idx,
            palette: self.palette,
            result,
        }
    }
}

pub(super) struct State {
    pub(super) maps: Arc<[Arc<LocalMap>]>,
    designs: Arc<[Arc<Design>]>,
    pub(super) open: bool,
    picker_size: (i32, i32),
    pub(super) pack: Pack,
    design: usize,
    players: u8,
    size: usize,
    theater: usize,
    /// `0` = `"Auto"` (no manual override); `1..=biomes.len()` = manual biome override.
    pub(super) biome: usize,
    /// Monotonic counter bumped on every draft completion or `GenHit::Biome` change.
    pub(super) draft_seq: u64,
    pub(super) seed: String,
    palettes: [Option<Palette>; THEATERS.len()],
    pending: Option<Arc<()>>,
    pub(super) error: Option<String>,
    pub(super) draft: Option<Preview>,
    pub(super) selected: Option<Preview>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            maps: Default::default(),
            designs: Default::default(),
            open: false,
            picker_size: (0, 0),
            pack: Pack::Yuri,
            design: 0,
            players: 4,
            size: 0,
            theater: 0,
            biome: 0,
            draft_seq: 0,
            seed: "42".into(),
            palettes: Default::default(),
            pending: None,
            error: None,
            draft: None,
            selected: None,
        }
    }
}

impl State {
    /// The headless checker knows which design to preview before opening
    /// the generator. Opening it immediately schedules a preview.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn select_mod_design(&mut self, index: usize) -> Result<(), &'static str> {
        if self.open || index >= self.designs.len() {
            return Err("Cannot select the requested mod design");
        }
        self.design = generators(self.pack).len() + index;
        Ok(())
    }

    /// Local indices start just after the installed catalogue. One extra
    /// slot at the end always holds the last accepted generated layout.
    pub(super) fn local(&self, offset: usize) -> Option<&LocalMap> {
        if offset == self.maps.len() {
            self.selected.as_ref().map(|p| p.map.as_ref())
        } else {
            self.maps.get(offset).map(Arc::as_ref)
        }
    }

    fn script(&self) -> (&str, &str, Script<'_>) {
        let builtins = generators(self.pack);
        if let Some(i) = self.design.checked_sub(builtins.len())
            && let Some(g) = self.designs.get(i)
        {
            return (
                &g.name,
                "From your mod. Choose 2 to 8 starts.",
                Script::Mod(g),
            );
        }
        match builtins.get(self.design) {
            Some(g) => (g.name, g.description, Script::Bundled(g.source)),
            None => (
                "Custom",
                "Your desktop Lua file. Restart the game to load edits.",
                Script::Custom,
            ),
        }
    }

    pub(super) fn view<'a>(
        &'a self,
        shown: Shown<'a>,
        biome: Option<&'a str>,
        typing: bool,
        touch: bool,
    ) -> GeneratorView<'a> {
        let (name, description, _) = self.script();
        GeneratorView {
            pack: match self.pack {
                Pack::Yuri => "Yuri's Revenge",
                Pack::Free => "Free Pack",
            },
            name,
            description,
            starts: self.players,
            size: SIZES[self.size],
            theater: theater_label(THEATERS[self.theater]),
            biome,
            seed: &self.seed,
            typing,
            keyboard: touch && typing,
            ready: self.draft.is_some(),
            error: self.error.as_deref(),
            shown,
        }
    }

    fn invalidate(&mut self) {
        self.draft = None;
        self.error = None;
    }

    pub(super) fn cancel_pending(&mut self) {
        self.pending = None;
    }

    pub(super) fn seed_text(&mut self, text: &str, replace: bool) {
        if self.pending.is_some() {
            return;
        }
        let mut next = if replace {
            String::new()
        } else {
            self.seed.clone()
        };
        next.extend(
            text.chars()
                .filter(char::is_ascii_digit)
                .take(SEED_LEN - next.len()),
        );
        if next != self.seed {
            self.seed = next;
            self.invalidate();
        }
    }

    fn request(
        &mut self,
        options: ModOptions,
        custom: Option<&Result<String, String>>,
    ) -> Result<Generation, String> {
        self.invalidate();
        let seed = self
            .seed
            .parse::<u32>()
            .map_err(|_| "Enter a seed from 0 to 4294967295")?;
        let (name, _, script) = self.script();
        let allow_biome_call = !matches!(script, Script::Mod(_));
        let plain = |source| {
            Arc::new(Design {
                name: name.to_owned(),
                source,
                linked: None,
            })
        };
        let design = match script {
            Script::Mod(design) => Arc::clone(design),
            Script::Bundled(s) => plain(s.to_owned()),
            Script::Custom => plain(custom.ok_or("Choose a Lua file with --lua-map")?.clone()?),
        };
        let ticket = Arc::new(());
        self.pending = Some(ticket.clone());
        let theater_idx = self.theater;
        let recipe = Recipe {
            seed,
            pack: self.pack,
            players: self.players,
            size: SIZES[self.size],
            theater: THEATERS[theater_idx],
        };
        Ok(Generation {
            options,
            ticket,
            recipe,
            theater_idx,
            design,
            palette: self.palettes[theater_idx].clone(),
            allow_biome_call,
        })
    }
}

fn step(index: usize, delta: i32, len: usize) -> usize {
    (index as i32 + delta).rem_euclid(len as i32) as usize
}

fn local_maps(install: &Install, g: &State) -> MapList<'static> {
    let mut entries: Vec<_> = install.maps.iter().map(|(_, m)| m.clone()).collect();
    let mut facts: Vec<_> = install.map_info.iter().map(|m| m.facts.clone()).collect();
    for m in g
        .maps
        .iter()
        .map(Arc::as_ref)
        .chain(g.selected.iter().map(|p| p.map.as_ref()))
    {
        facts.resize(entries.len(), Default::default());
        entries.push(m.entry.clone());
        facts.push(m.info.facts.clone());
    }
    MapList::new(entries, facts)
}

impl Client {
    /// Browser test probe. The play identifier comes from the actual session.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn generator_probe(&self) -> &str {
        let g = &self.generation;
        match self.shell.screen {
            Screen::Setup if g.open => {
                if g.pending.is_some() {
                    "generating"
                } else if g.error.is_some() {
                    "error"
                } else if let Some(m) = &g.draft {
                    &m.map.hash
                } else {
                    "edited"
                }
            }
            Screen::Setup if self.shell.picker.open => "picker",
            Screen::Setup => "setup",
            Screen::Game if g.selected.is_some() || self.active_mod().is_some() => {
                self.session.as_ref().map_or("loading", |s| &s.map_id)
            }
            _ => "",
        }
    }

    pub(super) fn reset_generator(&mut self, install: &Install) {
        if self.generation.open {
            self.leave_generator();
        }
        let was_generated = self.generation.selected.is_some()
            && self
                .install
                .as_ref()
                .zip(self.shell.setup.as_ref())
                .is_some_and(|(previous, setup)| {
                    setup.map == previous.maps.len() + self.generation.maps.len()
                });
        // A rules replacement can rename countries. The script's pack
        // and tile palette still belong to the unmodified installation.
        let package = self.active_mod();
        let pack = if package.is_some() {
            self.generation.pack
        } else {
            Pack::from_countries(&install.setup.countries)
        };
        let custom = self.lua_map.is_some() || package.is_some_and(|p| !p.generators.is_empty());
        *self.generation = State {
            maps: package.map(|m| m.maps.clone()).unwrap_or_default(),
            designs: package.map(|m| m.generators.clone()).unwrap_or_default(),
            pack,
            design: if custom { generators(pack).len() } else { 0 },
            ..Default::default()
        };
        self.map_list = local_maps(install, &self.generation);
        if let Some(s) = &mut self.shell.setup
            && (was_generated || s.map >= install.maps.len())
        {
            s.map = 0;
            s.choose_map(0, self.map_list.entries());
        }
    }

    /// A preview is an immutable result of its inputs, including mod choices.
    pub(super) fn invalidate_option_maps(&mut self) -> bool {
        self.generation.invalidate();
        self.generation.cancel_pending();
        self.previews.forget(super::maps::DRAFT);
        if self.generation.selected.take().is_none() {
            return false;
        }
        if let Some(i) = &self.install {
            let at = i.maps.len() + self.generation.maps.len();
            self.previews.forget(at);
            self.map_list = local_maps(i, &self.generation);
            // Choose the filtered replacement directly. Visiting a smaller
            // map first would discard seats and starts the replacement fits.
            self.refilter_maps();
            if let Some(s) = &mut self.shell.setup
                && s.map == at
            {
                // No rows match the filter. Keep a valid underlying index.
                s.choose_map(0, self.map_list.entries());
            }
            if self
                .rules_error
                .as_ref()
                .is_some_and(|(index, _)| *index == at)
            {
                self.rules_error = None;
            }
        }
        true
    }

    fn preview_map(&mut self) {
        self.shell.picker.typing = false;
        if self.setup_focus.shown {
            // The preview scrolls to the top. Keep keyboard focus on a
            // visible action, one Tab away from accepting a valid draft.
            self.setup_focus.at = Some(SetupHit::Generate(GenHit::Preview));
        }
        self.reset_scroll();
        let options = self
            .shell
            .setup
            .as_ref()
            .map(|s| s.mod_options.clone())
            .unwrap_or_default();
        match self.generation.request(options, self.lua_map.as_ref()) {
            Ok(request) => {
                // Use a private search order for a cold look-up. The live
                // mount remains usable even on failure or cancellation.
                let vfs = if request.palette.is_none() {
                    self.vfs.clone()
                } else {
                    None
                };
                self.begin_job(Job::Generate { request, vfs });
            }
            Err(why) => self.generation.error = Some(why),
        }
    }

    /// Composed custom tilesets from the committed active mod set, if any.
    pub(super) fn active_tilesets(&self) -> Option<Arc<crate::game::mod_tileset::ModTilesets>> {
        self.active_mod().and_then(|m| m.tilesets().cloned())
    }

    /// Manual biome override selected in the generator UI (`None` for `"Auto"`).
    pub(super) fn manual_biome(&self) -> Option<BiomeSlug> {
        let idx = self.generation.biome.checked_sub(1)?;
        self.active_tilesets()?.order.get(idx).map(|b| b.id.clone())
    }

    /// Display label for the generator UI's Biome row (`None` when no biomes are loaded).
    pub(super) fn generation_biome_label(&self) -> Option<String> {
        let tilesets = self.active_tilesets()?;
        if tilesets.order.is_empty() {
            return None;
        }
        if self.generation.biome == 0 {
            return Some("Auto".into());
        }
        Some(
            tilesets
                .order
                .get(self.generation.biome - 1)
                .map_or_else(|| "Auto".into(), |b| b.name.clone()),
        )
    }

    /// The browser can deliver an old result after a folder change. Such
    /// a completion must not even clear the newer job's busy state.
    pub(super) fn generated(&mut self, done: Generated) {
        if !self
            .generation
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, &done.ticket))
        {
            return;
        }
        self.busy = false;
        self.generation.pending = None;
        if let Some(slot) = self.generation.palettes.get_mut(done.theater_idx) {
            *slot = done.palette;
        }
        let design_name = self.generation.script().0.to_owned();
        let tilesets = self.active_tilesets();
        let manual = self.manual_biome();
        self.previews.forget(super::maps::DRAFT);
        match done.result {
            Ok(mut m) => {
                if m.auto_biome.is_none()
                    && let Some(ts) = tilesets.as_ref()
                    && let Some(binding) = ts.generator_binding(&design_name)
                {
                    m.auto_biome = Some(binding.biome_id.clone());
                    m.generator_binding = Some(binding);
                }
                let effective = manual.or_else(|| m.auto_biome.clone());
                if let Some(map) = Arc::get_mut(&mut m.map) {
                    map.biome = effective;
                } else {
                    let old = m.map.as_ref();
                    m.map = Arc::new(LocalMap {
                        hash: old.hash.clone(),
                        bytes: old.bytes.clone(),
                        info: old.info.clone(),
                        entry: old.entry.clone(),
                        biome: effective,
                    });
                }
                self.generation.draft_seq = self.generation.draft_seq.wrapping_add(1);
                self.generation.draft = Some(m);
            }
            Err(why) => self.generation.error = Some(why),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn generation_failed(&mut self) -> bool {
        if self.generation.pending.take().is_none() {
            return false;
        }
        self.generation.error = Some("The map generator stopped. Try another design.".into());
        true
    }

    fn use_generated(&mut self) {
        let Some(install) = &self.install else { return };
        let Some(setup) = &mut self.shell.setup else {
            return;
        };
        let Some(mut m) = self.generation.draft.take() else {
            return;
        };
        if m.options != setup.mod_options {
            self.generation.error = Some("Options changed. Generate a new preview.".into());
            return;
        }
        // A manual selection wins even if its slug equals the automatic one.
        if self.generation.biome != 0 {
            m.generator_binding = None;
        }
        let index = install.maps.len() + self.generation.maps.len();
        // Every generated map shares this slot. A previous map's rules
        // error doesn't apply to the newly accepted bytes.
        if self
            .rules_error
            .as_ref()
            .is_some_and(|(at, _)| *at == index)
        {
            self.rules_error = None;
        }
        self.generation.selected = Some(m);
        self.map_list = local_maps(install, &self.generation);
        self.previews.forget(index);
        self.previews.forget(super::maps::DRAFT);
        setup.choose_map(index, self.map_list.entries());
        let query = &mut self.shell.picker.query;
        if !self.map_list.rows(query).2.contains(&index) {
            *query = MapQuery {
                sort: query.sort,
                ..Default::default()
            };
        }
        self.shell.picker.open = false;
        self.refilter_maps();
        self.keep_map_query();
        self.leave_generator();
    }

    fn leave_generator(&mut self) {
        self.generation.open = false;
        self.generation.invalidate();
        self.shell.picker.typing = false;
        self.reset_scroll();
        // The covered picker missed resize events. Restore its selection
        // in a new layout, but preserve manual scrolling at the same size.
        if self.size != self.generation.picker_size {
            self.reveal_picker_selection();
        }
        self.setup_focus = Focus::new();
    }

    pub(super) fn generate_press(&mut self, hit: GenHit) {
        if self.busy || self.shell.screen != Screen::Setup || !self.shell.picker.open {
            return;
        }
        let g = &mut self.generation;
        if !g.open {
            if hit == GenHit::Open {
                g.open = true;
                g.picker_size = self.size;
                self.setup_focus = Focus::new();
                self.preview_map();
            }
            return;
        }
        let presets = generators(g.pack).len();
        match hit {
            GenHit::Open => return,
            GenHit::Back => return self.leave_generator(),
            GenHit::Use => return self.use_generated(),
            GenHit::Seed => {
                self.shell.picker.typing = true;
                return;
            }
            GenHit::ClearSeed => {
                self.shell.picker.typing = true;
                g.seed_text("", true);
                return;
            }
            GenHit::Reroll => {
                // A full-period step on u32, independent of all game RNGs.
                g.seed = g
                    .seed
                    .parse::<u32>()
                    .unwrap_or_default()
                    .wrapping_mul(1664525)
                    .wrapping_add(1013904223)
                    .to_string();
                return self.preview_map();
            }
            GenHit::Preview => return self.preview_map(),
            GenHit::Design(delta) => {
                g.design = step(
                    g.design,
                    delta,
                    presets + usize::from(self.lua_map.is_some()) + g.designs.len(),
                );
                if g.design < presets && !STARTS.contains(&g.players) {
                    g.players = 4;
                }
            }
            GenHit::Starts(delta) => {
                g.players = if g.design >= presets {
                    2 + step(usize::from(g.players - 2), delta, 7) as u8
                } else {
                    let i = STARTS
                        .iter()
                        .position(|&n| n == g.players)
                        .unwrap_or_default();
                    STARTS[step(i, delta, STARTS.len())]
                }
            }
            GenHit::Size(delta) => g.size = step(g.size, delta, SIZES.len()),
            GenHit::Theater(delta) => g.theater = step(g.theater, delta, THEATERS.len()),
            GenHit::Biome(delta) => {
                let count = self.active_tilesets().map_or(0, |t| t.order.len());
                if count == 0 {
                    return;
                }
                self.generation.biome = step(self.generation.biome, delta, count + 1);
                let manual = self.manual_biome();
                if let Some(draft) = self.generation.draft.as_mut() {
                    let effective = manual.or_else(|| draft.auto_biome.clone());
                    if let Some(map) = Arc::get_mut(&mut draft.map) {
                        map.biome = effective;
                    } else {
                        let old = draft.map.as_ref();
                        draft.map = Arc::new(LocalMap {
                            hash: old.hash.clone(),
                            bytes: old.bytes.clone(),
                            info: old.info.clone(),
                            entry: old.entry.clone(),
                            biome: effective,
                        });
                    }
                    self.generation.draft_seq = self.generation.draft_seq.wrapping_add(1);
                    self.previews.forget(super::maps::DRAFT);
                }
                return;
            }
        }
        g.invalidate();
    }

    pub(super) fn generator_key(&mut self, k: Key) -> bool {
        match k {
            Key::Backspace if self.shell.picker.typing => {
                if self.generation.seed.pop().is_some() {
                    self.generation.invalidate();
                }
            }
            Key::Escape => self.generate_press(GenHit::Back),
            Key::Enter if self.shell.picker.typing || !self.setup_focus.shown => {
                self.generate_press(GenHit::Preview)
            }
            _ => return false,
        }
        true
    }
}
