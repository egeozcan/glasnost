//! Loading a map for viewing: the game inputs (`convert::game`: the map
//! decoded per S-0009, the rules import with the map as the map layer per
//! S-0006, the resolved ruleset and the theater's tile catalogues per
//! S-0010), the palettes (S-0103) and every file the scene needs; then the
//! sandbox game of the simulation and the scene.

use glasnost_convert::Import;
use glasnost_convert::game::{GameInputs, LoadOptions, LoadedGame};
use glasnost_convert::map::to_vfs_theater;
use glasnost_convert::theater::Catalogue;
use glasnost_fmt::pal::{PAL_LEN, Palette6};
use glasnost_rules::layers::Layers;
use std::sync::Arc;

use glasnost_map::Map;
use glasnost_sim::rules::SimRules;

use glasnost_render::palette::{ANIM_PALETTE_FILE, PaletteQuirks, PaletteState};
use glasnost_render::voxel::VoxelCanvas;
use glasnost_vfs::Vfs;
use glasnost_vfs::theater::Theater;

use super::build::{self, Assets, Built, Inputs, Options};
use super::cover::{self, CoverSprites};
use super::live::{self, Live};

/// A loaded map.
pub struct Loaded {
    /// The decoded map.
    pub map: Map,
    /// Importer warnings about the map file.
    pub map_warnings: Vec<String>,
    /// Index of the selected biome fallback, for the match-start message.
    biome_warning: Option<usize>,
    /// The rules import with the map layer.
    pub import: Import,
    /// The theater's tile catalogue.
    pub catalogue: Catalogue,
    /// The palettes in force.
    pub palettes: PaletteState,
    /// Files read for the scene.
    pub assets: Assets,
    /// The options the scene was built with.
    pub options: Options,
    /// The scene.
    pub built: Built,
    /// Minimap (width, height, RGBA).
    pub minimap: (u32, u32, Vec<u8>),
    /// Each cell's (left, right) tile radar colours after loading, when the
    /// game started (for its radar map).
    pub tile_colours: std::collections::BTreeMap<glasnost_map::CellXY, [u8; 3]>,
    /// Problems that kept parts of the map from being drawn, or the game
    /// from starting.
    pub problems: Vec<String>,
    /// The live sandbox game, when it started.
    pub live: Option<Live>,
    /// The typed rules, when the ruleset resolved.
    pub rules: Option<Arc<SimRules>>,
    /// Custom games bind voices to the final registration order, including
    /// any types introduced by the map before a player's additions.
    pub(crate) rule_sounds: Option<Box<glasnost_audio::names::SoundNames>>,
    /// The edge-scroll multiplier μ (S-0101 F9 and Import mapping:
    /// `[AudioVisual] ScrollMultiplier`, 1.0 when absent), presentation only.
    pub scroll_multiplier: glasnost_num::F64,
    /// The radar's flash times (S-0410 claim 10 and Import mapping), at
    /// their absent values when the ruleset did not resolve.
    pub flash_times: super::radar::FlashTimes,
    /// The cells after loading, when the game was set up.
    pub cells: Option<glasnost_map::CellGrid>,
    /// The shroud and fog sprites of a skirmish game (S-0110 claim 3).
    pub covers: CoverSprites,
    /// The map's stored `[Basic]` `Theme` value, which names its map theme
    /// (S-0703 claim 11 and Import mapping); presentation only.
    pub theme: Option<Vec<u8>>,
    /// Provenance trace of the active Pillar 4 biome resolved for this map, if any.
    pub(crate) resolved_biome_trace: Option<crate::game::mod_tileset::ResolvedBiomeTrace>,
    /// Per-cell custom biome minimap/radar RGB overrides (already merged into `tile_colours`).
    pub custom_radar_colours: std::collections::BTreeMap<(i32, i32), [u8; 3]>,
    /// Whether any custom presentation layer loaded HD (`scale > 1`) map art.
    pub has_hd_custom_art: bool,
    /// The voxel buffer the scene's fresh voxel draws left, when no live
    /// game holds it (S-0105 claim 34, S2).
    canvas: VoxelCanvas,
}

impl Loaded {
    pub(crate) fn biome_warning(&self) -> Option<&str> {
        self.map_warnings
            .get(self.biome_warning?)
            .map(String::as_str)
    }

    /// The voxel buffer and depth-buffered mode as this map's drawing left
    /// them, for the next map loaded in the program: S-0105 claim 34 and
    /// S2 keep both across games.
    pub fn voxel_canvas(&self) -> VoxelCanvas {
        match &self.live {
            Some(live) => live.voxel_canvas().clone(),
            None => self.canvas.clone(),
        }
    }

    /// The scene inputs and the live game, borrowed apart.
    pub fn split(&mut self) -> (Inputs<'_>, Option<&mut Live>) {
        (
            Inputs {
                map: &self.map,
                import: &self.import,
                catalogue: &self.catalogue,
                palettes: &self.palettes,
                assets: &self.assets,
                options: &self.options,
                rules: self.rules.as_deref(),
                cells: self.cells.as_ref(),
            },
            self.live.as_mut(),
        )
    }

    /// Each house's radar colour by house index: its house display RGB
    /// for the radar's 5-6-5 display (S-0410 claim 8, S-0103 claim 15).
    pub fn house_radar_colours(&self, w: &glasnost_sim::world::World) -> Vec<[u8; 3]> {
        w.houses
            .iter()
            .map(|h| {
                build::owner_radar_colour(
                    &self.import,
                    &self.options,
                    h.name.as_bytes(),
                    super::radar::DISPLAY_BITS.0,
                )
            })
            .collect()
    }

    /// The neutral radar fallback colour for the radar's 5-6-5 display
    /// (S-0410 claim 8, S-0516 claim 38).
    pub fn neutral_radar_colour(&self) -> [u8; 3] {
        build::neutral_radar_colour(&self.import, super::radar::DISPLAY_BITS.0)
    }

    /// The image frame entries of each overlay type with a loaded sprite,
    /// by list position: art that names a sprite whose file loaded and
    /// reads as a shape file (S-0410 claim 9's "an overlay type without a
    /// loaded sprite"; claim 17 reads the frame radar colours from them).
    pub fn overlay_sprites(&self) -> super::radar::OverlaySprites {
        use glasnost_convert::kinds::Kind;
        self.import
            .arts
            .iter()
            .filter(|((k, _), _)| *k == Kind::Overlays)
            .filter_map(|((_, i), a)| {
                let bytes = self.assets.get(a.sprite.as_ref()?)?;
                let shp = glasnost_fmt::shp::Shp::parse(bytes).ok()?;
                Some((u8::try_from(*i).ok()?, shp.frames))
            })
            .collect()
    }

    /// Runs one tick of the live game and redraws its objects into
    /// [`Built::scene`] (headless use; the viewer keeps its scene apart).
    pub fn tick(&mut self) {
        let mut scene = std::mem::take(&mut self.built.scene);
        let (inputs, live) = self.split();
        if let Some(live) = live {
            live.step();
            live.redraw(&inputs, &mut scene);
        }
        self.built.scene = scene;
    }
}

impl Loaded {
    /// A map loaded without an install: the decoded `map` with its game
    /// started from `setup` on `rules` and `tiles`, no art, no palettes and
    /// no files (the synthetic games of the client's tests; nothing is
    /// drawn, the rest runs as in a loaded game).
    pub fn bare(
        map: Map,
        rules: Arc<SimRules>,
        tiles: Arc<glasnost_map::terrain::TileCatalogue>,
        setup: &glasnost_sim::world::GameSetup,
    ) -> Result<Loaded, String> {
        let world = live::guarded(|| {
            glasnost_sim::load::new_game(rules.clone(), &map, tiles, setup)
                .map_err(|e| e.to_string())
        })
        .map_err(|p| format!("the simulation failed while setting up the game: {p}"))??;
        let import = glasnost_convert::convert(
            &glasnost_convert::inputs::Inputs::default(),
            &glasnost_convert::ImportOptions::default(),
        );
        let catalogue = Catalogue::default();
        let palettes = PaletteState::at_program_start(None, None, PaletteQuirks::default());
        let assets = Assets::default();
        let options = Options {
            game: build::GameMode::Skirmish,
            ..Options::default()
        };
        let cells = Some(world.cells.grid.clone());
        let inputs = Inputs {
            map: &map,
            import: &import,
            catalogue: &catalogue,
            palettes: &palettes,
            assets: &assets,
            options: &options,
            rules: Some(&rules),
            cells: cells.as_ref(),
        };
        let (mut built, painter) = build::build_parts_with(&inputs, true, VoxelCanvas::new());
        let live = Live::new(
            &inputs,
            &mut built,
            painter,
            (world, rules.clone(), setup.clone(), Vec::new()),
        );
        let tile_colours = build::tile_radar_colours(&built.shown_tiles, &assets);
        let minimap = build::minimap(&map, &tile_colours);
        Ok(Loaded {
            map,
            map_warnings: Vec::new(),
            biome_warning: None,
            import,
            catalogue,
            palettes,
            assets,
            options,
            built,
            minimap,
            tile_colours,
            problems: Vec::new(),
            live: Some(live),
            rules: Some(rules),
            rule_sounds: None,
            // spec: S-0101 Import mapping (ScrollMultiplier absent: 1.0)
            scroll_multiplier: glasnost_num::F64::from_i64(1, glasnost_num::Rounding::TowardZero),
            // spec: S-0410 Import mapping (bare rules: FlashFrameTime and RadarCombatFlashTime absent)
            flash_times: super::radar::FlashTimes::default(),
            cells,
            covers: CoverSprites::default(),
            theme: None,
            resolved_biome_trace: None,
            custom_radar_colours: std::collections::BTreeMap::new(),
            has_hd_custom_art: false,
            canvas: VoxelCanvas::new(),
        })
    }
}

/// Loads `bytes` (a map file found at `origin`) from the install mounted in
/// `vfs`, whose search order is built. With `play`, the sandbox game starts
/// too; when it does, the scene shows every owner's objects (the sandbox
/// places them all), whatever `options.skirmish` says. `canvas` is the
/// voxel buffer earlier games of the program left ([`Loaded::voxel_canvas`];
/// [`VoxelCanvas::new`] at program start), which S-0105 claim 34 and S2 keep
/// across games.
pub async fn load(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    options: &Options,
    play: bool,
    canvas: VoxelCanvas,
) -> Loaded {
    load_with(
        vfs,
        bytes,
        origin,
        options,
        play,
        canvas,
        None,
        None,
        Layers::REFERENCE,
    )
    .await
}

/// Reject invalid lengths before requesting any palette bytes.
async fn read_palettes(vfs: &Vfs, names: [&str; 3]) -> [Option<Palette6>; 3] {
    let mut palettes = [const { None }; 3];
    let files = palettes.iter_mut().zip(names).filter_map(|(slot, name)| {
        let file = vfs.resolve(name)?;
        // spec: S-0103 Constants (palette file size)
        (file.len() == PAL_LEN as u64).then_some((slot, file))
    });
    vfs.visit_resolved(files, |slot, result| {
        if let Ok(bytes) = result {
            *slot = Palette6::parse(&bytes).ok();
        }
    })
    .await;
    palettes
}

/// The palettes of a game in `theater` (S-0103 claims 2 and 3), read from
/// the install mounted in `vfs`. `kept` is the session's palette state as
/// its previous game left it ([`Loaded::palettes`]), `None` for the
/// session's first game, whose state is made as at program start.
pub async fn game_palettes(
    vfs: &Vfs,
    theater: Theater,
    kept: Option<PaletteState>,
) -> PaletteState {
    let mut palettes = match kept {
        // spec: S-0103 claim 3 (one palette state for the session: a later game continues from the previous game's)
        Some(p) => p,
        None => {
            // spec: S-0103 State and ordering (program start: the snow unit palette and the anim palette)
            // spec: S-0112 claim 2 (the start-up resource table: the temperate theater palette, read at program start);
            // S-0103 Terms and claim 8 (ore and gem overlays use it; later theater loads leave it)
            let snow_unit = Theater::Snow.unit_palette();
            let temp_theater = Theater::Temperate.theater_palette();
            let [snow, anim, resource] =
                read_palettes(vfs, [&snow_unit, ANIM_PALETTE_FILE, &temp_theater]).await;
            let mut p = PaletteState::at_program_start(
                snow.as_ref(),
                anim.as_ref(),
                PaletteQuirks::default(),
            );
            p.set_startup_resource(resource.as_ref());
            p
        }
    };
    // spec: S-0103 claim 3 (same theater as the previous game of the session: no palette file is read)
    if palettes.loaded_theater() == Some(theater) {
        return palettes;
    }
    let names = [
        theater.unit_palette(),
        theater.tile_palette(),
        theater.theater_palette(),
    ];
    let files = read_palettes(vfs, names.each_ref().map(String::as_str)).await;
    // spec: S-0103 claim 3 (a game in a new theater loads its palettes)
    palettes.start_game(theater, |n| {
        let i = names.iter().position(|name| name == n)?;
        files[i].clone()
    });
    palettes
}

/// The lobby colour slot of the local house that `choice` picks in
/// `setup` (S-0112 claim 1 row 4: the walls take the local player's house
/// colour; S-0103 claim 10: a house's colour is its lobby slot's), `None`
/// without a local house or without a slot.
pub(super) fn local_slot(
    setup: &glasnost_sim::world::GameSetup,
    choice: build::LocalChoice,
) -> Option<u8> {
    let h = live::local_of(setup, choice).ok()??;
    setup.skirmish.houses.get(usize::from(h.0))?.colour
}

/// [`load`] with the game's setup made by `make` from the map's typed
/// rules (the game client's skirmish); `options.game` should then be
/// [`build::GameMode::Skirmish`] so the skirmish files are read. The rules
/// are resolved with our own patch layers `layers` (M8 step C7). `kept` is
/// the session's palette state ([`game_palettes`]).
#[allow(clippy::too_many_arguments)]
pub async fn load_with(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    options: &Options,
    play: bool,
    canvas: VoxelCanvas,
    kept: Option<PaletteState>,
    make: Option<live::MakeSetup<'_>>,
    layers: Layers,
) -> Loaded {
    load_with_rules(
        vfs,
        bytes,
        origin,
        options,
        play,
        canvas,
        kept,
        make,
        layers,
        &Default::default(),
    )
    .await
}

/// Load a map using a player-selected rules stack after the usual layers.
#[allow(clippy::too_many_arguments)]
pub async fn load_with_rules(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    options: &Options,
    play: bool,
    canvas: VoxelCanvas,
    kept: Option<PaletteState>,
    make: Option<live::MakeSetup<'_>>,
    layers: Layers,
    rule_files: &crate::game::RuleFiles,
) -> Loaded {
    load_with_content(
        vfs,
        bytes,
        origin,
        options,
        play,
        canvas,
        kept,
        make,
        layers,
        crate::game::mod_package::Content {
            rules: rule_files,
            art: &[],
            bind_base_sounds: false,
            presentation: None,
        },
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn load_with_content(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    options: &Options,
    play: bool,
    canvas: VoxelCanvas,
    kept: Option<PaletteState>,
    make: Option<live::MakeSetup<'_>>,
    layers: Layers,
    content: crate::game::mod_package::Content<'_>,
) -> Loaded {
    load_with_content_inner(
        vfs, bytes, origin, options, play, canvas, kept, make, layers, content, None,
    )
    .await
}

/// Like [`load_with_content`], starting a deterministic campaign mission via
/// [`live::start_mission_with`] before cell/scene snapshots and art loading (`#631`).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn load_mission_with_content(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    options: &Options,
    play: bool,
    canvas: VoxelCanvas,
    kept: Option<PaletteState>,
    make: live::MakeSetup<'_>,
    layers: Layers,
    content: crate::game::mod_package::Content<'_>,
    opening: &glasnost_sim::mission::MissionOpening,
    override_victory: bool,
) -> Loaded {
    load_with_content_inner(
        vfs,
        bytes,
        origin,
        options,
        play,
        canvas,
        kept,
        Some(make),
        layers,
        content,
        Some((opening, override_victory)),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn load_with_content_inner(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    options: &Options,
    play: bool,
    canvas: VoxelCanvas,
    kept: Option<PaletteState>,
    make: Option<live::MakeSetup<'_>>,
    layers: Layers,
    content: crate::game::mod_package::Content<'_>,
    mission: Option<(&glasnost_sim::mission::MissionOpening, bool)>,
) -> Loaded {
    let rule_files = content.rules;
    let map_id = origin.clone();
    let diagnostics = make.is_none();
    let LoadedGame {
        inputs:
            GameInputs {
                map,
                mut map_warnings,
                mut import,
                resolved,
                catalogue,
                tiles,
                mut problems,
            },
        map_doc: map_ini,
        mut retained_tiles,
    } = glasnost_convert::game::load_with_rules(
        vfs,
        bytes,
        origin,
        layers,
        if diagnostics {
            LoadOptions {
                diagnostics: true,
                retain_tile_files: true,
            }
        } else {
            LoadOptions::for_play()
        },
        rule_files,
    )
    .await;
    // spec: S-0703 Import mapping ([Basic] Theme, the map theme; the music player cuts and matches it); S-0009 Import mapping ([Basic] Theme: read and kept as map data, absent: no map theme)
    let theme = map_ini.value(b"Basic", b"Theme").map(<[u8]>::to_vec);
    let theater: Theater = to_vfs_theater(map.theater);
    let palettes = game_palettes(vfs, theater, kept).await;
    let mut started = if play {
        match (&resolved, tiles) {
            (Err(e), _) => Err(format!("the rules did not resolve: {e}")),
            (Ok(_), None) => Err(format!(
                "cannot load the {} tile catalogue",
                theater.identifier()
            )),
            (Ok(r), Some(t)) => match (mission, make) {
                (Some((opening, override_victory)), Some(make_fn)) => {
                    live::start_mission_with(&map, r, t, make_fn, opening, override_victory)
                }
                (Some(_), None) => Err("mission opening requires an explicit setup".into()),
                (None, _) => live::start_with(&map, r, t, options.game, make),
            },
        }
    } else {
        Err("the game was not started".into())
    };
    // The cells after loading (S-0010 claim 12), which the tiles are drawn from.
    let cells = started.as_ref().ok().map(|(w, ..)| w.cells.grid.clone());
    let mut assets = Assets::default();
    let exists = |n: &[u8]| vfs.resolve_bytes(n).is_some();
    let art = import.art_document();
    let mut wanted = build::wanted_files_with_art(
        &map,
        cells.as_ref().unwrap_or(&map.cells),
        &import,
        &catalogue,
        &exists,
        &art,
    );
    if started.is_ok() {
        // The animations a game creates in play (S-0109).
        wanted.extend(build::anim_files(&import));
    }
    // spec: S-0103 claim 17 (each named palette file for the current theater is read with the game's palettes)
    wanted.extend(build::named_palette_files_with_art(&import, theater, &art));
    let skirmish = started.is_ok() && options.game == build::GameMode::Skirmish;
    if skirmish {
        wanted.extend(build::game_files_with_art(&import, &art));
        wanted.insert(cover::SHROUD_FILE.to_vec());
        wanted.insert(cover::FOG_FILE.to_vec());
    }
    let mut names = Vec::new();
    let mut files = Vec::new();
    for name in &wanted {
        let Ok(text) = std::str::from_utf8(name) else {
            continue;
        };
        if let Some(b) = retained_tiles.remove(name) {
            assets.insert(name, b);
            continue;
        }
        if let Some(r) = vfs.resolve(text) {
            names.push(name.clone());
            files.push(r);
        }
    }
    drop(retained_tiles);
    // All these bytes are kept in Assets. Move each read result directly
    // into the scene, without cloning resolved paths or asset data.
    for (name, result) in names.into_iter().zip(vfs.read_resolved_batch(&files).await) {
        if let Ok(bytes) = result {
            assets.insert(&name, bytes);
        }
    }
    assets.hd = crate::hd::load_map_assets(vfs, &wanted).await;
    let rules = resolved
        .as_ref()
        .ok()
        .map(|r| Arc::new(SimRules::new(&r.ruleset, &r.sim_rules_hash)));
    // spec: S-0101 Import mapping (ScrollMultiplier: a double; absent: 1.0)
    let scroll_multiplier = resolved
        .as_ref()
        .ok()
        .and_then(|r| r.ruleset.sim.general.scroll_multiplier.as_ref())
        .map_or(
            glasnost_num::F64::from_i64(1, glasnost_num::Rounding::TowardZero),
            |d| d.value(glasnost_num::Rounding::TowardZero),
        );
    // spec: S-0410 Import mapping (FlashFrameTime and RadarCombatFlashTime, each at its absent value when missing)
    let flash_times = resolved.as_ref().ok().map_or_else(Default::default, |r| {
        super::radar::FlashTimes::of(&r.ruleset.sim.general.economy)
    });
    // In `LoadOptions::for_play()`, `import.tree` was moved into `resolved.tree`
    // without cloning. Restore it before `Live::new` reads building keys such as
    // `ChargedAnimTime` (S-0108 claim 18).
    let mut rule_sounds = None;
    if !diagnostics && let Ok(mut r) = resolved {
        // spec: S-0701. A custom type's pack audio belongs to its index
        // in this game. Attach raw names only after constructing SimRules.
        if rule_files.is_empty() && content.bind_base_sounds && started.is_ok() {
            // A loaded game can be using the original rules while the
            // menu has a mod with an unrelated or empty sound table.
            rule_sounds = Some(Box::new(glasnost_audio::SoundNames::from_ruleset(
                &r.ruleset,
            )));
        } else if !rule_files.is_empty() && started.is_ok() {
            match rule_files.attach_sound_names(&import, &mut r.ruleset) {
                Ok(()) => {
                    use glasnost_audio::names::SoundNames;
                    use glasnost_convert::kinds::Kind;
                    let sounds = SoundNames::from_ruleset_with_animation_art(&r.ruleset, |i| {
                        import.art_name(Kind::Animations, i)
                    });
                    rule_sounds = Some(Box::new(sounds));
                }
                Err(e) => started = Err(e),
            }
        }
        import.tree = r.tree;
    }
    let mut options = options.clone();
    if started.is_ok() && options.game == build::GameMode::Sandbox {
        // The sandbox game places every owner's objects (S-0009 claim 27 in
        // the viewer's sandbox, glasnost_sim::load::sandbox_setup).
        options.skirmish = false;
    }
    if make.is_some()
        && options.slots.is_empty()
        && let Ok((_, _, setup, _)) = &started
    {
        // spec: S-0103 claim 10, S-0412 claim 7 (each player house's colour slot as the lobby resolved it)
        // Keyed by the name's bytes as the drawing passes owners (`h.name.as_bytes()`), not
        // by the importer's type-name form (`live::name_bytes`), which differs for a name with
        // characters in U+F780 … U+F7FF and would draw that house in the fallback grey.
        options.slots = setup
            .houses
            .iter()
            .zip(&setup.skirmish.houses)
            .filter_map(|(h, v)| Some((h.name.as_bytes().to_vec(), v.colour?)))
            .collect();
    }
    if make.is_some()
        && let Some(choice) = options.local
        && let Ok((_, _, setup, _)) = &started
        && let Some(slot) = local_slot(setup, choice)
    {
        // design: render (#94): the walls' placeholder human house carries the local house's slot
        options.human_slot = slot;
    }
    if make.is_none() && !options.skirmish && options.slots.is_empty() {
        // spec: S-0103 claim 14 (outside a skirmish the map's own owners show their imported colours)
        let owners = build::map_owner_colours(&map, &import, &map_ini);
        options.map_colours = owners.colours;
        options.unresolved_owners = owners.unresolved;
        map_warnings.extend(owners.warnings);
    }
    let art_bundles: &[(String, Arc<crate::art::Bundle>)] = if !content.art.is_empty() {
        content.art
    } else if let Some(pres) = content.presentation {
        pres.art.as_slice()
    } else {
        &[]
    };
    let check_mode = content.presentation.is_some_and(|p| p.check_mode);
    assets.modern = if check_mode && art_bundles.is_empty() {
        crate::art::Pack::default()
    } else {
        crate::art::load(
            vfs,
            art_bundles,
            &import,
            &assets,
            rules.as_deref(),
            &mut map_warnings,
        )
        .await
    };
    // Resolve active Pillar 4 biome + provenance trace BEFORE building the scene.
    let mut biome_warning = None;
    let (active_biome, resolved_biome_trace) = if let Some(pres) = content.presentation
        && (pres.tilesets.is_some() || pres.selected_biome.is_some())
    {
        // Standalone Lua can request a biome even with no cosmetic packs.
        let empty = Default::default();
        let tilesets = pres.tilesets.as_deref().unwrap_or(&empty);
        let (resolved, warn) = tilesets.resolve_biome(
            pres.selected_biome.as_ref(),
            pres.map_label.as_deref(),
            &map_id,
            theater.identifier(),
            pres.decline_ambiguous_biome,
            None,
        );
        if let Some(w) = warn {
            biome_warning = Some(map_warnings.len());
            map_warnings.push(w);
        }
        match resolved {
            Some((bio, mut trace)) => {
                // Generation already chose between exact and aliased keys. Retain
                // that declaration independently of the final definition's provider.
                if let Some(binding) = &tilesets.selected_generator
                    && pres.selected_biome.as_ref() == Some(&binding.biome_id)
                {
                    trace.declaring_provider = Some(binding.declaring_provider);
                    trace.binding_kind_and_key = (
                        crate::game::mod_tileset::BiomeBindingKind::GeneratorBinding,
                        binding.key.clone(),
                    );
                }
                (Some(bio), Some(trace))
            }
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let initial_viewer = options.local.and_then(|choice| {
        started
            .as_ref()
            .ok()
            .and_then(|(_, _, setup, _)| live::local_of(setup, choice).ok().flatten())
    });
    let inputs = Inputs {
        map: &map,
        import: &import,
        catalogue: &catalogue,
        palettes: &palettes,
        assets: &assets,
        options: &options,
        rules: rules.as_deref(),
        cells: cells.as_ref(),
    };
    let (mut built, painter) =
        build::build_parts_with_biome(&inputs, started.is_ok(), canvas, art, active_biome.clone());
    let mut canvas = VoxelCanvas::new();
    let live = match started {
        Ok(s) => Some(Live::new_with_presentation(
            &inputs,
            &mut built,
            painter,
            s,
            content.presentation,
            initial_viewer,
        )),
        Err(e) => {
            if play {
                problems.push(
                    if options.game == build::GameMode::Sandbox && rule_files.is_empty() {
                        format!("the sandbox game did not start: {e}")
                    } else {
                        e
                    },
                );
            }
            canvas = painter.canvas().clone();
            None
        }
    };
    let covers = if skirmish {
        let (c, warnings) = CoverSprites::load(&assets);
        problems.extend(warnings);
        c
    } else {
        CoverSprites::default()
    };
    let mut tile_colours = build::tile_radar_colours(&built.shown_tiles, &assets);
    let mut custom_radar_colours = std::collections::BTreeMap::new();
    for (&cell, &rgb) in &built.custom_radar_colours {
        tile_colours.insert(cell, rgb);
        custom_radar_colours.insert((cell.x, cell.y), rgb);
    }
    let minimap = build::minimap(&map, &tile_colours);
    let has_hd_custom_art = assets.modern.has_hd_map_art()
        || active_biome.as_ref().is_some_and(|b| b.has_hd_art())
        || content
            .presentation
            .and_then(|p| p.vfx.as_ref())
            .is_some_and(|v| v.has_hd_art())
        || content.presentation.is_some_and(|p| {
            p.legacy_effects
                .vehicle_destroyed
                .as_ref()
                .is_some_and(crate::art::Sheet::is_hd)
                || p.legacy_effects
                    .destroyed_by_type
                    .values()
                    .any(crate::art::Sheet::is_hd)
                || p.legacy_effects
                    .anims
                    .values()
                    .any(crate::art::Sheet::is_hd)
        });
    Loaded {
        map,
        map_warnings,
        biome_warning,
        import,
        catalogue,
        palettes,
        assets,
        options,
        built,
        minimap,
        tile_colours,
        problems,
        live,
        rules,
        rule_sounds,
        scroll_multiplier,
        flash_times,
        cells,
        canvas,
        covers,
        theme,
        resolved_biome_trace,
        custom_radar_colours,
        has_hd_custom_art,
    }
}

#[cfg(test)]
mod session_palette_tests {
    use std::cell::RefCell;
    use std::io;
    use std::ops::Range;
    use std::rc::Rc;

    use glasnost_fmt::image::Palette;
    use glasnost_fmt::mix::{ENTRY_LEN, MixWriter, WriteLayout, id_hash};
    use glasnost_vfs::source::{ByteSource, ReadFuture};
    use glasnost_vfs::{GameOptions, MemSource, PickedFile};

    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum Read {
        Loaded(Range<u64>),
        Failed(Range<u64>),
    }

    #[derive(Default)]
    struct TestSource {
        inner: MemSource,
        reads: RefCell<Vec<Read>>,
        refuse: RefCell<Option<Range<u64>>>,
    }

    fn source(bytes: Vec<u8>) -> Rc<TestSource> {
        Rc::new(TestSource {
            inner: MemSource(bytes),
            ..Default::default()
        })
    }

    impl ByteSource for TestSource {
        fn len(&self) -> u64 {
            self.inner.len()
        }

        fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
            Box::pin(async move {
                let range = offset..offset + len as u64;
                let result = if self.refuse.borrow().as_ref() == Some(&range) {
                    Err(io::Error::other("refused shared window"))
                } else {
                    self.inner.read_at(offset, len).await
                };
                self.reads.borrow_mut().push(if result.is_ok() {
                    Read::Loaded(range)
                } else {
                    Read::Failed(range)
                });
                result
            })
        }
    }

    /// A mounted install whose main archive holds each named palette file,
    /// every component of it `value`. The bytes are invented.
    fn install(files: &[(String, u8)]) -> Vfs {
        let mut entries = vec![(id_hash("filler.ini"), b"[Filler]\n".to_vec())];
        for (name, value) in files {
            entries.push((id_hash(name), vec![*value; 768]));
        }
        let main = MixWriter {
            layout: WriteLayout::Plain,
            files: entries,
        }
        .write();
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![PickedFile {
            path: "ra2md.mix".into(),
            source: Rc::new(MemSource(main)),
        }]));
        pollster::block_on(vfs.mount_startup(GameOptions::default()));
        vfs
    }

    fn theater_files(t: Theater, value: u8) -> Vec<(String, u8)> {
        vec![
            (t.unit_palette(), value),
            (t.tile_palette(), value),
            (t.theater_palette(), value),
        ]
    }

    /// spec: S-0103 Constants, claims 2 and 3. Bad lengths at startup and
    /// in a new theater act like missing palettes without reading their bodies.
    #[test]
    fn wrong_size_palettes_are_skipped_before_reading() {
        let short = source(vec![1; PAL_LEN - 1]);
        let long = source(vec![2; PAL_LEN + 1]);
        let theater = Theater::Urban;
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![
            PickedFile {
                path: ANIM_PALETTE_FILE.into(),
                source: short.clone(),
            },
            PickedFile {
                path: theater.tile_palette(),
                source: long.clone(),
            },
        ]));
        pollster::block_on(vfs.mount_startup(GameOptions {
            mod_layer: true,
            ..Default::default()
        }));
        let palettes = pollster::block_on(game_palettes(&vfs, theater, None));
        assert!(short.reads.borrow().is_empty());
        assert!(long.reads.borrow().is_empty());
        assert_eq!(
            palettes,
            pollster::block_on(game_palettes(&Vfs::default(), theater, None))
        );
    }

    /// The session's second game in the same theater reads no palette
    /// file, and one in another theater keeps the tile palette in force
    /// when its own is missing (#152).
    /// spec: S-0103 claim 3 (the palettes are reloaded only when a game starts in a different theater
    /// from the previous game of the session; the first game of a session always loads them) and
    /// claim 2 (a missing tile palette file: the one in force stays)
    #[test]
    fn claims_2_3_the_session_keeps_its_palettes_across_games() {
        let t = Theater::Temperate;
        let first = install(&theater_files(t, 10));
        let game1 = pollster::block_on(game_palettes(&first, t, None));
        assert_ne!(game1.tile, Palette::default(), "the first game loads");
        // Same theater, other files: not read.
        let second = install(&theater_files(t, 20));
        let fresh = pollster::block_on(game_palettes(&second, t, None));
        assert_ne!(fresh, game1, "the files differ");
        let game2 = pollster::block_on(game_palettes(&second, t, Some(game1.clone())));
        assert_eq!(
            game2, game1,
            "same theater as the previous game: no palette file is read"
        );
        // Another theater without its tile palette file: the one in force stays.
        let s = Theater::Snow;
        let snow = install(&[(s.unit_palette(), 30), (s.theater_palette(), 30)]);
        let game3 = pollster::block_on(game_palettes(&snow, s, Some(game2)));
        assert_eq!(
            game3.tile, game1.tile,
            "a missing tile palette keeps the one in force"
        );
        assert_ne!(
            game3.unit, game1.unit,
            "a new theater loads its unit palette"
        );
    }

    // Seventeen overlapping 256 KiB WAVs exceed one 4 MiB group even
    // though the MIX holds just one body of invalid audio.
    const BAD_VOICES: usize = 17;

    fn overlapping_voices() -> Rc<TestSource> {
        const SIZE: usize = 256 * 1024;
        let mut writer = MixWriter {
            layout: WriteLayout::Plain,
            files: (0..BAD_VOICES)
                .map(|i| (id_hash(&format!("bad{i}.wav")), Vec::new()))
                .collect(),
        };
        writer.files.last_mut().unwrap().1.resize(SIZE, 0);
        let mut bytes = writer.write();
        // All offsets are zero. Give all entries the last file's length.
        let index = &mut bytes[10..10 + BAD_VOICES * ENTRY_LEN];
        for entry in index.as_chunks_mut::<ENTRY_LEN>().0 {
            entry[8..].copy_from_slice(&(SIZE as u32).to_le_bytes());
        }
        source(bytes)
    }

    /// spec: S-0108 claim 18 (`ChargedAnimTime` survives live play load without
    /// diagnostics), S-0005 claim 1 (loose/archive precedence), S-0010 claim 3
    /// (retained multi-cell tiles match VFS bytes), S-0701 claim 34 (speech
    /// voice batch ordering and missing-file isolation).
    #[test]
    fn load_with_preserves_charged_anim_time_assets_explain_and_voices() {
        use glasnost_convert::map::synth::{MapText, Record, record_bytes};
        use glasnost_fmt::image::IndexedImage;
        use glasnost_fmt::shp::{ShpWriter, WriteFrame};
        use glasnost_fmt::tmp::{TmpTile, TmpWriter, WriteTile};

        let make_tmp = |w: u32, h: u32, terrain: u8| {
            let hdr = TmpTile {
                offset: 0,
                x: 0,
                y: 0,
                extra_offset: 0,
                depth_offset: 0,
                extra_depth_offset: 0,
                extra_x: 0,
                extra_y: 0,
                extra_width: 0,
                extra_height: 0,
                flags: 0,
                height: 0,
                terrain_type: terrain,
                ramp_type: 0,
                radar_left: [10, 20, 30],
                radar_right: [40, 50, 60],
            };
            TmpWriter {
                cells_x: w,
                cells_y: h,
                tile_width: 16,
                tile_height: 8,
                tiles: (0..(w * h))
                    .map(|_| {
                        Some(WriteTile {
                            header: hdr,
                            diamond: vec![terrain + 1; 64],
                            depth: None,
                            extra: None,
                        })
                    })
                    .collect(),
            }
            .write()
        };
        let shp_bytes = ShpWriter {
            width: 4,
            height: 4,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::new(4, 4, vec![5; 16]).unwrap(),
                compression: 1,
            }],
        }
        .write();
        let rules = b"[Countries]\n0=Red\n1=Blue\n[Red]\nSide=Left\nMultiplay=yes\n\
            [Blue]\nSide=Right\nMultiplay=yes\n\
            [Sides]\nLeft=Red\nRight=Blue\n\
            [Colors]\nGold=40,255,255\nRed=0,255,255\n\
            [BuildingTypes]\n0=Silo\n\
            [Silo]\nImage=SILO\nFoundation=2x2\nStrength=100\nTechLevel=1\nOwner=Red,Blue\nChargedAnimTime=0.1\n";
        let art = b"[SILO]\nFoundation=2x2\n";
        let theater_ini = b"[General]\nClearTile=0\n\
            [TileSet0000]\nTilesInSet=3\nFileName=tile\n";
        let map_text = MapText {
            ini: "[Basic]\nName=TestMap\nTheme=MainTheme\nNewINIFormat=4\nMultiplayerOnly=1\n\
                  [Map]\nTheater=TEMPERATE\nSize=0,0,10,10\nLocalSize=0,0,10,10\n\
                  [Waypoints]\n0=10006\n1=12008\n\
                  [Structures]\n0=Red,Silo,256,6,10,0\n"
                .into(),
            terrain: Some(record_bytes(&[
                Record {
                    x: 7,
                    y: 9,
                    tile: 1,
                    sub_tile: 0,
                    level: 0,
                    ice: 0,
                },
                Record {
                    x: 6,
                    y: 10,
                    tile: 0,
                    sub_tile: 0,
                    level: 0,
                    ice: 0,
                },
                Record {
                    x: 10,
                    y: 10,
                    tile: 2,
                    sub_tile: 0,
                    level: 0,
                    ice: 0,
                },
            ])),
            ..Default::default()
        }
        .text()
        .into_bytes();

        let voice_a = glasnost_fmt::pcm::Pcm {
            sample_rate: 22_050,
            channels: 1,
            samples: vec![1000, -1000, 1000, -1000],
        };
        let voice_c = glasnost_fmt::pcm::Pcm {
            sample_rate: 22_050,
            channels: 1,
            samples: vec![2000, 2000, -2000, -2000],
        };
        let eva_ini = b"[DialogList]\n0=LineA\n1=LineMissing\n2=LineC\n\
            [LineA]\nAllied=ev_a\nRussian=ev_a\nYuri=ev_a\n\
            [LineMissing]\nAllied=missing\nRussian=missing\nYuri=missing\n\
            [LineC]\nAllied=ev_c\nRussian=ev_c\nYuri=ev_c\n";

        let lang_mix = MixWriter {
            layout: WriteLayout::Plain,
            files: vec![(
                id_hash("ra2md.csf"),
                glasnost_fmt::csf::Csf {
                    version: 3,
                    language: 0,
                    unused: 0,
                    labels: vec![glasnost_fmt::csf::CsfLabel {
                        name: b"SYN:TEST".to_vec(),
                        strings: vec![glasnost_fmt::csf::CsfString {
                            units: "Test".encode_utf16().collect(),
                            extra: None,
                        }],
                    }],
                }
                .write(),
            )],
        }
        .write();

        let multi_tile = make_tmp(2, 1, 7);
        let clear_tile = make_tmp(1, 1, 2);
        let other_tile = make_tmp(1, 1, 3);
        let loose_silo = shp_bytes.clone();
        let archive_silo = vec![0xEE; 12];
        let main = MixWriter {
            layout: WriteLayout::Plain,
            files: vec![
                (id_hash("rulesmd.ini"), rules.to_vec()),
                (id_hash("artmd.ini"), art.to_vec()),
                (id_hash("soundmd.ini"), b"[SoundList]\n0=S\n".to_vec()),
                (id_hash("evamd.ini"), eva_ini.to_vec()),
                (id_hash("thememd.ini"), b"[Themes]\n0=T\n".to_vec()),
                (id_hash("temperatmd.ini"), theater_ini.to_vec()),
                (id_hash("tile01.tem"), clear_tile.clone()),
                (id_hash("tile03.tem"), other_tile.clone()),
                (id_hash("tile02.tem"), multi_tile.clone()),
                (id_hash("silo.shp"), archive_silo),
                (id_hash("ev_a.wav"), voice_a.to_wav()),
                (id_hash("ev_c.wav"), voice_c.to_wav()),
                (id_hash("map01.yrm"), map_text.clone()),
            ],
        }
        .write();

        let invalid = overlapping_voices();
        let mount = || {
            let src = source(main.clone());
            let mut vfs = Vfs::default();
            pollster::block_on(vfs.mount_install(vec![
                PickedFile {
                    path: "langmd.mix".into(),
                    source: Rc::new(MemSource(lang_mix.clone())),
                },
                PickedFile {
                    path: "ra2md.mix".into(),
                    source: src.clone(),
                },
                PickedFile {
                    path: "ra2.mix".into(),
                    source: invalid.clone(),
                },
                // Loose file overrides archive copy when mod_layer is on.
                PickedFile {
                    path: "SILO.SHP".into(),
                    source: Rc::new(MemSource(loose_silo.clone())),
                },
            ]));
            pollster::block_on(vfs.mount_startup(GameOptions {
                mod_layer: true,
                ..Default::default()
            }));
            (vfs, src)
        };

        // 1. Live play load (`make: Some(...)`, diagnostics off): preserves
        // `ChargedAnimTime`, theme, loose precedence, and retained multi-cell tile.
        let (mut vfs_live, src_live) = mount();
        src_live.reads.borrow_mut().clear();
        let parsed_map = glasnost_convert::map::decode(
            &glasnost_ini::Document::parse(
                &map_text,
                glasnost_ini::Quirks::default(),
                &mut Vec::new(),
            ),
            &Default::default(),
        )
        .map;
        let make = |r: &SimRules| Ok(glasnost_sim::load::sandbox_setup(&parsed_map, r, 1).0);
        let opts = Options {
            skirmish: true,
            game: build::GameMode::Skirmish,
            ..Options::default()
        };
        let live_loaded = pollster::block_on(load_with(
            &mut vfs_live,
            map_text.clone(),
            "synthetic".into(),
            &opts,
            true,
            VoxelCanvas::new(),
            None,
            Some(&make),
            Layers::REFERENCE,
        ));
        // spec: S-0009 Import mapping, S-0703 claim 11 and Import mapping ([Basic] Theme)
        assert_eq!(live_loaded.theme.as_deref(), Some(&b"MainTheme"[..]));
        // `ChargedAnimTime=0.1` is still readable from `loaded.import.tree`
        // (regression check for R1-1 / S-0108 claim 18).
        let tc = live::charged_anim_time(
            &live_loaded.import,
            "Silo",
            glasnost_num::Rounding::TowardZero,
        );
        assert!(tc.is_some(), "live load must preserve ChargedAnimTime");
        assert_eq!(
            live_loaded.assets.get(b"SILO.SHP"),
            Some(loose_silo.as_slice()),
            "loose file wins over archive copy under mod_layer"
        );
        assert_eq!(
            live_loaded.assets.get(b"TILE01.TEM"),
            Some(clear_tile.as_slice())
        );
        assert_eq!(
            live_loaded.assets.get(b"TILE03.TEM"),
            Some(other_tile.as_slice())
        );
        assert_eq!(
            live_loaded.assets.get(b"TILE02.TEM"),
            Some(multi_tile.as_slice()),
            "retained multi-cell tile matches VFS bytes"
        );

        // 2. Viewer load (`make: None`, diagnostics on) with shared-window
        // refusal fallback: preserves `rules explain` provenance AND matches
        // every loaded asset byte-for-byte.
        let (mut vfs_view, src_view) = mount();
        // The catalogue needs only the one-cell tiles' headers but reads
        // TILE02 in full. Refuse just the scene's adjacent one-cell pair.
        let tile_range = |name| {
            let loc = vfs_view
                .locate_resolved(&vfs_view.resolve(name).unwrap())
                .unwrap();
            loc.offset..loc.offset + loc.len
        };
        let tile01 = tile_range("TILE01.TEM");
        let tile03 = tile_range("TILE03.TEM");
        let tile02 = tile_range("TILE02.TEM");
        assert_eq!(tile01.end, tile03.start);
        let scene_window = tile01.start..tile03.end;
        src_view.reads.borrow_mut().clear();
        *src_view.refuse.borrow_mut() = Some(scene_window.clone());
        let view_loaded = pollster::block_on(load(
            &mut vfs_view,
            map_text,
            "synthetic".into(),
            &Options::default(),
            true,
            VoxelCanvas::new(),
        ));
        let reads = src_view.reads.take();
        let fallback = [
            Read::Failed(scene_window),
            Read::Loaded(tile01),
            Read::Loaded(tile03),
        ];
        assert!(
            reads
                .windows(fallback.len())
                .any(|window| window == fallback),
            "expected the failed scene window and both individual retries in {reads:?}"
        );
        // Both loads use the same MIX layout. Count wider reads too, so a
        // second full copy in a successful shared window cannot go unnoticed.
        for (mode, reads) in [("live", src_live.reads.take()), ("viewer", reads)] {
            let full_reads = reads.iter().filter(|read| {
                matches!(read, Read::Loaded(range)
                    if range.start <= tile02.start && range.end >= tile02.end)
            });
            assert_eq!(
                full_reads.count(),
                1,
                "{mode} must reuse TILE02.TEM from the catalogue: {reads:?}"
            );
        }
        let path = glasnost_rules::explain::find_path(
            &view_loaded.import.tree,
            "Silo.ini.ChargedAnimTime",
        )
        .expect("path exists in viewer tree");
        let explained = glasnost_rules::explain::explain(
            &view_loaded.import.tree,
            &view_loaded.import.provenance,
            &path,
        );
        assert!(
            explained.contains("base rules | rulesmd.ini (ra2md.mix) line 24 | set \"0.1\""),
            "{explained}"
        );
        assert!(!explained.contains("(no recorded history)"), "{explained}");
        assert_eq!(
            live::charged_anim_time(
                &view_loaded.import,
                "Silo",
                glasnost_num::Rounding::TowardZero
            ),
            tc
        );
        for name in [
            b"SILO.SHP".as_slice(),
            b"TILE01.TEM",
            b"TILE02.TEM",
            b"TILE03.TEM",
        ] {
            let text = std::str::from_utf8(name).unwrap();
            let direct =
                pollster::block_on(vfs_view.read_resolved(&vfs_view.resolve(text).unwrap()))
                    .unwrap();
            assert_eq!(view_loaded.assets.get(name), Some(direct.as_slice()));
            assert_eq!(live_loaded.assets.get(name), Some(direct.as_slice()));
        }

        // 3. `install::prepare` + `Job::Start` end-to-end (S-0701 claim 34):
        // verifies speech voice batch loading ordering and missing-file isolation.
        let (mut vfs_start, _) = mount();
        let prepared = pollster::block_on(crate::game::install::prepare(&mut vfs_start))
            .expect("install prepare succeeds");
        assert_eq!(prepared.maps.len(), 1);
        let mut speech = glasnost_audio::speech::SpeechCatalog::from_ini(
            prepared.speech.as_ref().expect("evamd.ini loaded"),
        );
        for i in 0..BAD_VOICES {
            speech.insert(glasnost_audio::speech::Line {
                name: format!("BadLine{i}"),
                samples: std::array::from_fn(|_| format!("bad{i}")),
                ..Default::default()
            });
        }
        let map_entries: Vec<_> = prepared.maps.iter().map(|(_, e)| e.clone()).collect();
        let lobby = glasnost_ui::setup::Setup::new(&prepared.setup)
            .lobby(&prepared.setup, &map_entries)
            .expect("setup produces a valid lobby");
        let offered = prepared.setup.countries.clone();
        let file = prepared.maps[0].0.file;
        invalid.reads.borrow_mut().clear();
        let done = pollster::block_on(crate::game::client::run_job(
            crate::game::client::Job::Start {
                package_art: crate::art::ArtLayers::default(),
                presentation: Default::default(),
                vfs: vfs_start,
                rule_files: Default::default(),
                file: file.into(),
                lobby,
                offered,
                seed: 7,
                speech,
                local: None,
                cursor: Default::default(),
                palettes: None,
                colour_blind: false,
                xbrz_upscale: false,
                watch: false,
            },
        ));
        let crate::game::client::Done::Started(_, session_res, mut voices) = done else {
            panic!("expected Done::Started");
        };
        assert!(
            session_res.is_ok(),
            "Job::Start failed: {:?}",
            session_res.err()
        );
        assert!(voices.contains("ev_a.wav"));
        assert!(!voices.contains("missing.wav"));
        assert!(voices.contains("ev_c.wav"));
        assert_eq!(voices.len(), 2);
        assert_eq!(
            invalid.reads.borrow().len(),
            2,
            "one shared read per voice group"
        );
        let clip_a = voices.clip("ev_a.wav").expect("ev_a decoded");
        let clip_c = voices.clip("ev_c.wav").expect("ev_c decoded");
        assert_eq!(clip_a.samples, voice_a.samples);
        assert_eq!(clip_c.samples, voice_c.samples);
    }
}
