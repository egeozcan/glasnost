//! A game on a loaded map, as the client shows it: the [`Play`] model, the
//! map's scene and the live drawing state (`mapview::live`), the camera,
//! the radar, the sidebar icons' art, and the pointer's gestures on the
//! battlefield and the sidebar. Drawing produces a [`DrawList`] over the
//! battlefield image; the battlefield itself is composed on the CPU here
//! ([`Session::map_rgba`]) or on the GPU by the client from the same scene.
//!
//! The loader's world moves into `play.game`. The live drawing state
//! borrows it by swapping it in for each call that
//! reads it ([`Session::with_live`]).

use std::cell::RefCell;
use std::collections::BTreeMap;

use glasnost_rules::layers::Layers;

use glasnost_ai::game::Game;
use glasnost_convert::kinds::Kind;
use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::shp::Shp;
use glasnost_map::CellXY;
use glasnost_render::compose::{ComposeQuirks, DEPTH_REFERENCE};
use glasnost_render::projection::{
    ProjectionQuirks, TERRAIN_LIFT, cell_top, cursor_cell, limit_centre, local_area_rect,
    project_lifted, view_origin,
};
use glasnost_render::scene::{Filter, Group, Scene, View};
use glasnost_render::shroud::ShroudQuirks;
use glasnost_sim::econ::{TypeRef, victory};
use glasnost_sim::rules::Kind as SimKind;
use glasnost_sim::targeting::{self, ClickOn, KeyCommand, Modifiers};
use glasnost_sim::world::{GameSetup, HouseId, HouseRole, ObjectId};
use glasnost_ui::draw::{DrawList, colour};
use glasnost_ui::geom::{Point, Rect, Scale};
use glasnost_ui::hud::{self, HudHit, Layout, PauseHit};
use glasnost_ui::modes::{self, Mode};
use glasnost_ui::upgrades::{Action as UpgradeAction, Panel as UpgradePanel};
use glasnost_ui::watch;
use glasnost_ui::widget::{Focus, Nav, Targets};
use glasnost_vfs::{FileRef, Vfs};

use super::band;
use super::cursor::{self, Offer};
use super::name_tip;
use super::paint::Painter;
use super::play::{Button, GROUPS, Play, Reach, Tool};
use super::pointing;
use super::scroll::{self, EdgeScroll};
use super::sidebar_art::{self, SidebarArt};
use super::sidebar_tip::{self, Control, Looked};
use super::status_font;
use super::strings;
use crate::mapview::build::{self, GameMode, Inputs, LocalChoice, Options};
use crate::mapview::combat::CURSOR_PALETTE;
use crate::mapview::cover;
use crate::mapview::glow::Placed;
use crate::mapview::live::{self, Live};
use crate::mapview::load::{self, Loaded};
use crate::mapview::radar::Radar;
use glasnost_sim::econ::minimap::Arrivals;
use glasnost_sim::tick::ticks_run;

mod activity;
mod camera;
mod commands;
mod mod_actions;
pub(super) use mod_actions::ActionPress;
mod mod_hud;
pub(super) use mod_hud::ModHudPress;
mod observer;

/// Image id of the battlefield in the client's draw lists.
pub const MAP_IMAGE: u32 = 1;
/// Image id of the radar map.
pub const RADAR_IMAGE: u32 = 2;
/// Sprite id of the battlefield cursor image's frames.
// nocite: our own sprite id, below the icons'
const CURSOR_SPRITE: u32 = 900;
/// First sprite id of the sidebar icons.
const ICON_SPRITES: u32 = 1000;
/// First sprite id of the alternate sidebar icons (S-0007 claim 25).
// nocite: our own sprite id, above the main icons'
const ALT_ICON_SPRITES: u32 = 6000;
/// Separate range for optional base-pack HD direct-colour cameos (`glasnost-hd.mix`).
const HD_BASE_ICONS: u32 = 500_000;
/// Separate range for optional direct-colour main cameos.
const PACK_ICONS: u32 = 1_000_000;
/// The 64-bit FNV-1a hash of a map file: the map's name in replays, so
/// that no map is named by its title (our own identifier). It lives in
/// `glasnost-net` since M9 N4, where the desync tool finds a report's map
/// by it too.
pub use glasnost_net::start::content_hash;

/// A unique presentation stamp for a scene (#112) or a cached input.
/// These stay on the client and are never part of game state.
pub(super) fn next_stamp() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The ticks of a rejoined game's history replayed in each tick of the
/// game, so that the replay gains on it (design: render (#482)).
const SHADOW_TICKS_PER_STEP: i32 = 4; // design: render (#482)

/// The history of a game put in place of one of the same setup (a rejoin),
/// replayed beside it from the replaced game on, with the radar's arrivals
/// observed after each of its ticks (design: render (#482)): the radar
/// observes only the world it is shown, and its arrivals (S-0410 claim 8)
/// are not part of the game's state.
struct Shadow {
    /// The replaced game, carried on by the orders of the game's replay.
    game: Game,
    /// The radar's arrivals, observed after each of its ticks.
    arrivals: Arrivals,
    /// The house the radar shows.
    house: HouseId,
    /// The index in the game's replay of the next order to give it.
    next: usize,
}

/// How a [`Shadow`] stands to the game after [`Shadow::follow`].
enum Followed {
    /// Still behind.
    Behind,
    /// At the game's tick with the game's state.
    Met,
    /// Not the game's history.
    Astray,
}

impl Shadow {
    /// The shadow of `game` from `old`, the game it replaced, with the
    /// arrivals the radar observed in `old`: when `game`'s replay carries on
    /// `old`'s (the same rules and setup, `old`'s orders first) and `game`
    /// is not behind it.
    fn new(old: Game, game: &Game, arrivals: Arrivals, house: HouseId) -> Option<Self> {
        let (was, is) = (old.replay(), game.replay());
        let carried_on = was.rules_hash == is.rules_hash
            && was.setup == is.setup
            && is.orders.starts_with(&was.orders);
        let behind = ticks_run(&old.world) <= ticks_run(&game.world);
        let next = was.orders.len();
        (carried_on && behind).then_some(Self {
            game: old,
            arrivals,
            house,
            next,
        })
    }

    /// Runs up to [`SHADOW_TICKS_PER_STEP`] ticks toward `game`, giving
    /// each the orders `game`'s replay recorded for it, as
    /// [`Game::run_replay`] does, and observing the arrivals after it.
    fn follow(&mut self, game: &Game, r: &Radar) -> Followed {
        let goal = ticks_run(&game.world);
        let orders = &game.replay().orders;
        for _ in 0..SHADOW_TICKS_PER_STEP {
            let at = ticks_run(&self.game.world);
            if at >= goal {
                break;
            }
            let tick = self.game.world.tick;
            while let Some((t, h, o)) = orders.get(self.next) {
                if *t > tick {
                    break;
                }
                if *t < tick || !self.game.issue(*h, o.clone()) {
                    return Followed::Astray;
                }
                self.next += 1;
            }
            self.game.step();
            // The game's effects are taken after every tick (`Play::step_by`).
            self.game.world.effects.clear();
            if ticks_run(&self.game.world) != at + 1 {
                return Followed::Astray;
            }
            r.observe_into(&mut self.arrivals, &self.game.world, self.house);
        }
        match ticks_run(&self.game.world) {
            t if t < goal => Followed::Behind,
            t if t == goal && self.game.state_hash() == game.state_hash() => Followed::Met,
            _ => Followed::Astray,
        }
    }
}

/// Inputs supplied at load time. Mutable access through [`Session`]
/// invalidates cached names, countdowns and control-group digits, and
/// schedules a check for replacement of the live drawing.
pub struct SessionResources {
    /// The map, its scene inputs and the live drawing state.
    pub loaded: Loaded,
    /// The install's string table (S-0004 claim 17, S-0015), if available.
    pub strings: Option<strings::StringTable>,
    /// Each house's display colour by house index (the radar colours,
    /// S-0410 claim 8), for the psychic sensor's intent-line end squares.
    pub(crate) house_colours: Vec<[u8; 3]>,
}

impl std::ops::Deref for Session {
    type Target = SessionResources;

    fn deref(&self) -> &Self::Target {
        &self.resources
    }
}

impl std::ops::DerefMut for Session {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.name_cache.get_mut().rules = None;
        *self.countdown_cache.get_mut() = None;
        // Live::set_group_digits can change the digits without changing the bodies.
        self.last_digits_key = None;
        // Retain the stamp from before the first edit. Another borrow
        // before the next pick must not hide a replacement.
        self.observer
            .live_before_edit
            .get_or_insert_with(|| self.resources.loaded.live.as_ref().map(Live::body_stamp));
        &mut self.resources
    }
}

/// A game on a loaded map. Borrow its [`SessionResources`] through the
/// session or take ownership with [`Session::into_resources`].
pub struct Session {
    resources: Box<SessionResources>,
    /// The scene (the live objects redrawn into it after every tick),
    /// read through [`Session::scene`] and changed only through
    /// [`Session::scene_mut`] and [`Session::with_live`].
    scene: Scene,
    /// A stamp no other scene state of any session had, renewed whenever
    /// the scene may change ([`Session::scene_stamp`]).
    scene_stamp: u64,
    /// The game and the local player's interface state.
    pub play: Play,
    /// The radar map (S-0410).
    pub radar: Option<Radar>,
    /// The ticks run when the radar has observed every tick of the game,
    /// `None` once a game moved on without it ([`Session::catch_up`]) and
    /// left arrivals the radar never saw (design: render (#482)).
    radar_seen: Option<i32>,
    /// The changes to the radar picture made without a tick: a select group
    /// press's flashes and a game put in place ([`Session::radar_changes`],
    /// design: render (#523)).
    radar_changes: u64,
    /// The replay of a rejoined game's history beside it, for the radar's
    /// arrivals (design: render (#482)).
    shadow: Option<Box<Shadow>>,
    /// The map's content hash.
    pub map_id: String,
    /// Canonical label of the map selected at match start.
    pub(crate) selected_map_label: Option<String>,
    /// Origin of the map selected at match start (Installed / Packaged / Generated).
    pub(crate) selected_map_origin: Option<MapOrigin>,
    /// Which ZIP supplied this game's graphics. The room can already have
    /// closed when the menu reports a fallback from the last live frame.
    pub(super) art_mod: Option<String>,
    /// Resolved presentation-only string overrides layered for this session.
    pub(crate) presentation_strings: Option<std::sync::Arc<strings::ModStrings>>,
    /// Resolved presentation-only audio overrides layered for this session.
    pub(crate) presentation_audio: Option<std::sync::Arc<super::mod_audio::ModAudio>>,
    /// Resolved presentation-only art provider summary layered for this session.
    pub(crate) presentation_art_summary: Option<String>,
    /// Winning custom biome resolution trace for `mod_tool check` coverage tracking.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) resolved_biome_trace: Option<super::mod_tileset::ResolvedBiomeTrace>,
    /// A network tick or world refresh ran while redraws were suppressed and
    /// needs a full redraw on the first unsuppressed frame.
    pub(crate) suppressed_redraw_pending: bool,
    /// GPU atlas preflight failed while suppressed (or is waiting on retired
    /// allocations to drain) and must be rechecked at the current tier.
    pub(crate) pending_gpu_recheck: bool,
    /// True while `pending_gpu_recheck` is passively waiting for an F05
    /// completion-driven wake callback (no active per-frame polling).
    pub(crate) gpu_recheck_waiting_retire: bool,
    /// True during bounded in-flight retry frames (1..=4) while `!redraw_suppressed()`.
    pub(crate) gpu_retry_redraw_pending: bool,
    /// Monotonic GPU degradation tier active for this session (`Normal..=Tier3`).
    pub(crate) gpu_degrade_tier: crate::art::GpuDegradeTier,
    /// Whether active custom tilesets, props, VFX, or animated models supply HD (> 1x) art.
    pub(crate) has_hd_custom_art: bool,
    /// The paced game-speed index (S-0201 claims 7, 8 and 17): in a
    /// single-player game the index the options menu last set, from the
    /// next cycle on; in a network game the index in force, which follows
    /// the game's after every tick (a speed order carried out).
    pub speed: u8,
    /// The options menu's speed control while the menu is open (S-0201
    /// claims 8 and 17), once the person has set it (until then it shows
    /// the index in force); it is sent as a speed order when the menu
    /// closes, if it differs.
    menu_speed: Option<u8>,
    /// The person resigned through the options menu: in a network game
    /// the menu then stays refused until the local house is defeated
    /// (S-0201 claim 15); in a skirmish it no longer offers the surrender.
    resigned: bool,
    /// A network game's "surrender and leave" was chosen: the client
    /// leaves once the lockstep has carried out the local surrender order
    /// (S-0201 claim 15).
    pub leave_after_surrender: bool,
    /// The options menu is open (S-0201 claim 8: in a single-player game no
    /// cycle runs; claim 15: in a network game ticks go on).
    pub paused: bool,
    /// The window has the input focus (S-0201 claims 9 and 16); the client
    /// sets it every update.
    pub focused: bool,
    /// The ticks run now are seen by no frame of their own (a rejoining
    /// peer's catch-up, the network pump's update): their drawn frames are
    /// put off to the next frame or pick (design: render (#138)).
    pub put_off_frames: bool,
    /// A tick's drawn frame was put off and not drawn since (design:
    /// render (#138)).
    frame_owed: bool,
    /// A network game: the lockstep session paces the ticks and the
    /// person's orders, a speed change among them, go through it
    /// (`Play::outbox`; S-0201 claims 15 to 17).
    pub network: bool,
    /// A network game's lockstep carries the person's orders now: it runs,
    /// and this peer is not catching up after a rejoin (design: net
    /// (#509)). The client sets it every update; true outside a network
    /// game.
    pub orders_live: bool,
    /// The scroll-speed index of the person's settings (S-0101: 0 fastest to 6 slowest).
    pub scroll_index: i32,
    /// The window size.
    pub screen: (i32, i32),
    /// Whether the client has set the starting window size.
    sized: bool,
    centre: (i32, i32),
    zoom: camera::Zoom,
    observer: observer::Observer,
    filter: Filter,
    /// Decoded icon frames by type and superweapon (S-0007 claims 22, 25
    /// and 31).
    icons: BTreeMap<hud::Entry, IndexedImage>,
    /// Optional HD RGBA cameos from `glasnost-hd.mix` (underneath `glasnost-art`).
    hd_base_icons: BTreeMap<hud::Entry, (std::sync::Arc<image::RgbaImage>, u8)>,
    /// Sprite ids and actual registered dimensions of the main icons.
    icon_ids: BTreeMap<hud::Entry, (u32, i32, i32)>,
    /// Decoded alternate icon frames by type (S-0007 claim 25).
    alt_icons: BTreeMap<TypeRef, IndexedImage>,
    /// Sprite ids of the registered alternate icons.
    alt_icon_ids: BTreeMap<TypeRef, u32>,
    /// The icon palette's RGBA (S-0103 claim 13).
    icon_palette: Option<Box<[u8; 1024]>>,
    /// The install's sidebar button images and palette, read at the game's
    /// start (S-0411 claim 19); `None` without the palette.
    sidebar_art: Option<Box<SidebarArt>>,
    /// Configured skirmish and network command bars, in that order.
    command_lists: [Option<std::sync::Arc<[hud::Command]>>; 2],
    /// The button images the sidebar draws and lays out (S-0411 claim 19).
    buttons: hud::ButtonArt,
    pointer: Option<Point>,
    /// The pointer picks of the frame being drawn, from
    /// [`Session::begin_frame`] to [`Session::end_frame`]: each point's cell
    /// and object (with the view centre and battlefield area they were made
    /// for), made once and handed to the marks, the cursor, the tip and the
    /// drawing. Empty outside a frame, where every pick is made afresh.
    // design: render (#120)
    picks: Vec<(Pick, Picked)>,
    picking_frame: bool,
    /// Candidate geometry can outlive a frame. A body redraw drops it,
    /// while a status-only redraw keeps it (design: perf #555).
    pick_candidates: Option<PickCandidates>,
    /// Point lookups and candidate builds (tests).
    #[cfg(test)]
    pub(super) pick_work: (usize, usize),
    /// The hover: the cell and object the last drawn frame found under the
    /// pointer for the cursor and the hover mark (S-0214 claim 35 (e)), kept
    /// while it is not looked up again; `None` while the pointer is off the
    /// battlefield view.
    hover: Option<Picked>,
    /// The object with the hover mark (S-0214 Terms, *hover mark*): given
    /// by a hover lookup that finds it, cleared in every tick (claim 35 (e)).
    hover_mark: Option<ObjectId>,
    /// The cursor image a held battlefield press keeps (S-0214 r101 claim
    /// 35 (e)): for a left press the image its own resolution at its pixel
    /// gave, for a right press the image the last lookup before it gave;
    /// `None` within for the system pointer. Read only while
    /// [`Session::held_press`] holds the press.
    press_image: Option<Option<cursor::Choice>>,
    /// The cursor image the last hover lookup gave (S-0214 r101 claim 35
    /// (e)), what a right battlefield press keeps before its scroll drag;
    /// `None` before any lookup, and `None` within for the system pointer.
    lookup_image: Option<Option<cursor::Choice>>,
    /// The tips' rest and the tip that shows: the name tip (S-0111 claims
    /// 20 to 26) or a sidebar tip (S-0411 claims 20 to 22).
    name_tip: name_tip::NameTip,
    /// The tip of the build icon the keyboard focus is on, while it is
    /// shown and no pointer tip shows (our design, after the focus tooltip
    /// of our earlier sidebar).
    focus_tip: Option<name_tip::Shown>,
    /// The player's tooltip option (S-0111 claim 20), as the client's
    /// settings give it.
    pub tool_tips: bool,
    /// The view's centre at the last name-tip update, to tell a moving view
    /// (S-0111 claim 20).
    tip_centre: (i32, i32),
    /// Whether the last scroll cycle moved the view: the view is moving in
    /// the drawn frames up to the next cycle too (S-0111 claim 20, #84).
    scroll_moved: bool,
    /// The name tip glyphs' painter rows, one per tip colour
    /// ([`name_tip::register`]).
    tip_rows: [Option<u32>; 2],
    /// Edge momentum and its retained direction (S-0101 F9).
    edge: EdgeScroll,
    /// Whether the last scroll cycle allowed edge scrolling (focus, no
    /// order block: S-0201 claim 14).
    edge_live: bool,
    press: Option<(Point, Button)>,
    /// A radar drag is held (design: #438): a left press inside the radar
    /// image with no radar-aimed superweapon armed.
    radar_drag: bool,
    /// Whether a left or right button pressed over the battlefield view is
    /// still held (blocks the name tip, S-0111 claim 20).
    view_button_held: bool,
    /// The armed band-box drag (S-0214 claim 18).
    drag: Option<band::Drag>,
    /// The right-button press in the battlefield and its scroll-drag
    /// classification (S-0214 claims 26 to 28, F8).
    right: Option<band::RightDrag>,
    /// The refused one-pixel directions (up, right, down, left) of the last
    /// permitted right-drag update, for its cursor (S-0101 claim 17); none
    /// when the last scroll cycle made no drag update.
    drag_refused: Option<[bool; 4]>,
    /// The imported cursor image (S-0214 claim 22), when the install has it.
    cursor_art: Option<Box<CursorArt>>,
    /// The cursor palette's painter row, once registered.
    cursor_row: Option<u32>,
    /// The status glyphs' painter row (index 1 the foreground), once
    /// registered.
    status_row: Option<u32>,
    /// The cursor's animation (S-0214 claim 22).
    animator: cursor::Animator,
    /// The cursor frame drawn this frame and its hot spot.
    cursor_shown: Option<(u16, (i32, i32))>,
    /// Active multi-frame cursor animation tracking `(last_frame, step_clock)`
    /// for scheduling the next 64 ms advance without spinning idle frames.
    cursor_anim: Option<(u16, i64)>,
    /// Rows change with the world and with the install's names and colours.
    /// Both drawing and the timer read the same grant-ordered rows.
    countdown_cache: RefCell<Option<CountdownCache>>,
    #[cfg(test)]
    pub(super) countdown_builds: std::cell::Cell<usize>,
    /// Real-time second (`clock_ms.div_euclid(1000)`) of the last drawn frame
    /// that rendered a blinking `s == 0` superweapon countdown (S-0512 claim 18).
    last_countdown_sec: Option<i64>,
    /// Real-time dash step (`clock_ms.div_euclid(DASH_MS)`) of the last drawn
    /// frame that rendered animated rally or psychic-intent dashes (S-0610 claim 11).
    last_dash_step: Option<i64>,
    /// Tooltip wait deadline (`moved_at + WAIT_MS`) mirrored from `pointer_at`
    /// for demand-driven wakeups (cross-checked against `name_tip.due`).
    tip_wait_until: Option<i64>,
    /// Monotonic revision bumped whenever `register_art` re-registers icons.
    art_rev: u64,
    /// Active battlefield render density (`1..=4`), chosen after layout and
    /// watch zoom are finalized for the frame.
    render_scale: u32,
    /// Presentation-only enhanced visuals (HD smooth-lit/AO voxels, 24-bit
    /// colour lighting & blending, HiDPI beams/effects).
    enhanced_visuals: bool,
    /// Presentation-only 2D sprite/tile scaling filter.
    sprite_filter: crate::settings::SpriteFilter,
    /// Pre-resolved per-type raw names, UTF-16/UTF-8 display names, and import
    /// flags for O(1) lookup across HUD, watch, countdowns, and tips.
    name_cache: RefCell<NameCache>,
    /// Cached simulation-derived `HudModel` reused across frames between ticks.
    hud_cache: RefCell<Option<HudModelCache>>,
    /// Cached psychic sensor `intent_lines` between ticks (live dash `phase`
    /// is always evaluated per frame).
    intent_cache: RefCell<Option<IntentCache>>,
    #[cfg(test)]
    pub(super) intent_builds: std::cell::Cell<usize>,
    /// Key of the last `group_digits` map handed to `Live::set_group_digits`.
    last_digits_key: Option<GroupDigitsKey>,
    /// Whether this frame hides the cursor, the system pointer included
    /// (an order block, S-0214 claim 35 (e)).
    cursor_hidden: bool,
    /// The modifiers held, for the hovered action.
    pub mods: Modifiers,
    /// The type-select role's key (S-0214 claim 12).
    type_select: TypeSelect,
    /// Route mode's key and point selection (S-0213 claims 16 and 16e).
    route: RouteMode,
    /// The last control group selected and when, for the double press
    /// that goes to it.
    last_group: Option<(usize, i64)>,
    /// The interface's real-time clock, milliseconds (S-0214 claim 22: not
    /// simulation ticks).
    pub clock_ms: i64,
    /// The last drawn sidebar's targets, in the interface's logical pixels.
    targets: Targets<HudHit>,
    pause_targets: Targets<PauseHit>,
    /// The interface scale the sidebar, the options menu and the client's
    /// notices are drawn at (M8 step C3); the battlefield keeps its pixels.
    ui: Scale,
    /// The keyboard focus on the sidebar.
    hud_focus: Focus<HudHit>,
    /// View-local only. Progress itself lives in the simulation.
    pub(super) upgrade_panel: UpgradePanel,
    upgrade_press: Option<UpgradeAction>,
    actions: mod_actions::Actions,
    mod_hud: mod_hud::ModHud,
    /// Verified campaign mission localization table for HUD projection (`#631`).
    /// Purely presentation-only; updated cleanly on in-game locale changes.
    mission_hud: Option<glasnost_ui::mod_hud::MissionHudLookup>,
    /// The keyboard focus on the options menu.
    pause_focus: Focus<PauseHit>,
    /// The keyboard's placement or aiming cell, while the keyboard aims.
    aim: Option<CellXY>,
    /// Compact and touch HUD chrome state (our own design; presentation only).
    pub compact: hud::CompactHud,
    /// Vertical scroll offset (logical px) for the compact Watch player list.
    pub watch_scroll: i32,
    /// Scroll bounds reported by the compact Watch player list.
    pub watch_scroll_metrics: glasnost_ui::widget::ScrollMetrics,
    /// Brief touch confirmation label shown after a cameo long-press triggers.
    pub hold_toast: Option<String>,
    /// Set by compact HUD's Chat button; consumed by [`super::client::Client`].
    open_chat_requested: bool,
    /// Problems met while loading (shown in the log).
    pub problems: Vec<String>,
    /// A host clock in milliseconds, set only by the performance benchmark
    /// (M8 step C4): each step then records its [`StepLaps`].
    pub lap_clock: Option<fn() -> f64>,
    /// The last step's laps, when [`Session::lap_clock`] is set.
    pub laps: StepLaps,
}

/// Camera, actual battlefield area (including sidebar scaling) and
/// live body drawing and local player. A session can replace or remove
/// the live drawing (#555).
type PickView = ((i32, i32), Rect, Option<u64>, Option<HouseId>);

/// One lookup in a drawn frame (#120). Even between ticks, the current
/// world and observer's sight must agree before a hit can be reused.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Pick {
    pixel: Point,
    view: PickView,
    world_rev: u64,
    sight_rev: u64,
}

/// What a pointer pick found: the cell and the object under the point.
type Picked = (CellXY, Option<ObjectId>);

/// The world inputs to candidate admission and projection (S-0214 claims
/// 24 and 25, S-0517 claim 12). The public world can change between frames
/// without a tick or a redraw. Compare these in object order, including
/// offscreen objects that could have moved into view.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PickBody {
    id: ObjectId,
    pos: glasnost_sim::world::Pos,
    kind: SimKind,
    ty: u32,
    on_map: bool,
    form: glasnost_sim::econ::inplace::Form,
}

fn pick_bodies(w: &glasnost_sim::world::World) -> impl Iterator<Item = PickBody> {
    // spec: S-0214 claim 24 (terrain objects are never screen candidates)
    w.objects
        .values()
        .filter(|o| o.kind != SimKind::Terrain)
        .map(|o| PickBody {
            id: o.id,
            pos: o.pos,
            kind: o.kind,
            ty: o.type_index,
            on_map: o.on_map,
            form: o.econ.deploy.form,
        })
}

struct PickCandidates {
    last: Pick,
    hit: Picked,
    tick: i32,
    rules: std::sync::Arc<glasnost_sim::rules::SimRules>,
    bodies: Vec<PickBody>,
    points: Vec<(ObjectId, Point)>,
}

/// Pre-resolved entry for one rules type: raw ID, import index, `UIName` label,
/// resolved UTF-16 and UTF-8 display names, and tooltip-related import flags.
struct CachedType {
    raw: String,
    import_idx: Option<usize>,
    display_u16: Vec<u16>,
    display_utf8: String,
    invisible: bool,
    invisible_in_game: bool,
    has_turret_tooltips: bool,
    use_own_name: bool,
}

#[derive(Default)]
struct NameCache {
    rules: Option<std::sync::Arc<glasnost_sim::rules::SimRules>>,
    strings_rev: u64,
    buildings: Vec<CachedType>,
    infantry: Vec<CachedType>,
    vehicles: Vec<CachedType>,
    aircraft: Vec<CachedType>,
    terrain: Vec<CachedType>,
    superweapons: Vec<CachedType>,
    /// Projected targeting radii by superweapon, from the same layered
    /// import as the labels. These never enter the simulation (S-0513).
    aim_rings: Vec<Vec<(i32, i32)>>,
    tiberiums: Vec<CachedType>,
    overlays: Vec<CachedType>,
}

impl NameCache {
    fn kind_index(
        import: &glasnost_convert::Import,
        kind: Kind,
    ) -> std::collections::HashMap<Vec<u8>, usize> {
        let mut map = std::collections::HashMap::new();
        if let Some(recs) = import.outcome.registries.get(&kind) {
            map.reserve(recs.len());
            for (i, rec) in recs.iter().enumerate() {
                // spec: S-0003 claim 14 (ASCII case folding of A to Z only; first match wins, matching build::find_type)
                map.entry(rec.name.to_ascii_lowercase()).or_insert(i);
            }
        }
        map
    }

    fn build_entry(
        import: &glasnost_convert::Import,
        kind: Kind,
        index: &std::collections::HashMap<Vec<u8>, usize>,
        raw: String,
        strings: Option<&strings::StringTable>,
    ) -> CachedType {
        let mut key = live::name_bytes(&raw);
        key.make_ascii_lowercase();
        let import_idx = index.get(&key).copied();
        let (ui_label, invisible, invisible_in_game, has_turret_tooltips, use_own_name) =
            match import_idx {
                Some(i) => {
                    // spec: S-0004 claim 17 and S-0111 Import mapping (UIName: the display-name label, as layered)
                    let ui_label = strings::label(build::rule(import, kind, i, b"UIName"));
                    let flag = |k: &[u8]| build::rule_bool(import, kind, i, k, false);
                    // spec: S-0111 claim 21 and Import mapping (nothing for a type with the invisible flag: Invisible, absent no; a building type whose InvisibleInGame is yes also gets it)
                    let invisible = flag(b"Invisible");
                    let invisible_in_game = kind == Kind::Buildings && flag(b"InvisibleInGame");
                    // spec: S-0111 Import mapping (HasTurretTooltips: the turret-tip flag, absent no) and claim 22 (any other turret-tip vehicle: claim 23)
                    let has_turret_tooltips = kind == Kind::Vehicles && flag(b"HasTurretTooltips");
                    // spec: S-0111 Import mapping (UseOwnName: the own-name flag, absent no)
                    let use_own_name = kind == Kind::Infantry && flag(b"UseOwnName");
                    (
                        ui_label,
                        invisible,
                        invisible_in_game,
                        has_turret_tooltips,
                        use_own_name,
                    )
                }
                // spec: S-0004 claim 17 (a type that never had a label has an empty display name)
                None => (None, false, false, false, false),
            };
        let display_u16 = match strings.and_then(|t| t.find_unit(kind, &raw)) {
            Some(text) => text.to_vec(),
            None => strings::resolve(strings, ui_label, &raw),
        };
        let display_utf8 = String::from_utf16_lossy(&display_u16);
        CachedType {
            raw,
            import_idx,
            display_u16,
            display_utf8,
            invisible,
            invisible_in_game,
            has_turret_tooltips,
            use_own_name,
        }
    }

    fn build_list<'a>(
        import: &glasnost_convert::Import,
        kind: Kind,
        names: impl Iterator<Item = &'a str>,
        strings: Option<&strings::StringTable>,
    ) -> Vec<CachedType> {
        let index = Self::kind_index(import, kind);
        names
            .map(|name| Self::build_entry(import, kind, &index, name.to_owned(), strings))
            .collect()
    }

    fn ensure(
        &mut self,
        rules: &std::sync::Arc<glasnost_sim::rules::SimRules>,
        import: &glasnost_convert::Import,
        strings: Option<&strings::StringTable>,
    ) {
        let rules_match = self
            .rules
            .as_ref()
            .is_some_and(|r| std::sync::Arc::ptr_eq(r, rules));
        if !rules_match {
            self.rules = Some(rules.clone());
            self.strings_rev = self.strings_rev.wrapping_add(1);
            self.buildings = Self::build_list(
                import,
                Kind::Buildings,
                rules.buildings.iter().map(|b| b.name.as_str()),
                strings,
            );
            self.infantry = Self::build_list(
                import,
                Kind::Infantry,
                rules.infantry.iter().map(|u| u.name.as_str()),
                strings,
            );
            self.vehicles = Self::build_list(
                import,
                Kind::Vehicles,
                rules.vehicles.iter().map(|u| u.name.as_str()),
                strings,
            );
            self.aircraft = Self::build_list(
                import,
                Kind::Aircraft,
                rules.aircraft.iter().map(|u| u.name.as_str()),
                strings,
            );
            self.terrain = Self::build_list(
                import,
                Kind::TerrainObjects,
                rules.terrain.iter().map(|t| t.name.as_str()),
                strings,
            );
            self.superweapons = Self::build_list(
                import,
                Kind::Superweapons,
                rules.superweapons.types.iter().map(|t| t.name.as_str()),
                strings,
            );
            self.aim_rings = self
                .superweapons
                .iter()
                .map(|t| {
                    t.import_idx
                        .map_or_else(Vec::new, |i| superweapon_rings(import, i, &rules.quirks))
                })
                .collect();
            self.tiberiums = Self::build_list(
                import,
                Kind::Tiberiums,
                rules
                    .econ
                    .resource
                    .tiberiums
                    .iter()
                    .map(|t| t.name.as_str()),
                strings,
            );
            self.overlays = Self::build_list(
                import,
                Kind::Overlays,
                rules.overlays.iter().map(|o| o.name.as_str()),
                strings,
            );
        }
    }

    fn sim_entry(&self, kind: SimKind, index: u32) -> Option<&CachedType> {
        let list = match kind {
            SimKind::Building => &self.buildings,
            SimKind::Infantry => &self.infantry,
            SimKind::Vehicle => &self.vehicles,
            SimKind::Aircraft => &self.aircraft,
            SimKind::Terrain => &self.terrain,
        };
        list.get(index as usize)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct HudCacheKey {
    tick: i32,
    world_rev: u64,
    art_rev: u64,
    strings_rev: u64,
    local: Option<HouseId>,
    tab: usize,
    scroll: usize,
    credits: i32,
    flash: [Option<i32>; hud::TABS],
    tool: Tool,
}

struct HudModelCache {
    key: HudCacheKey,
    model: hud::HudModel,
}

struct CountdownCache {
    world_rev: u64,
    rows: Vec<hud::CountdownRow>,
    blinks: bool,
}

struct IntentCache {
    viewer: Option<HouseId>,
    world_rev: u64,
    lines: Vec<glasnost_sim::psychic::IntentLine>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GroupDigitsKey {
    live_stamp: u64,
    local: Option<HouseId>,
    groups_rev: u64,
    world_rev: u64,
}

/// Host-clock times of one step's parts, in milliseconds, for the
/// performance benchmark (M8 step C4; our own tooling, never game state).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StepLaps {
    /// The game's tick (the AI's thinking and the simulation).
    pub tick: f64,
    /// The interface model after the tick ([`Play::step_by`] less the tick).
    pub play: f64,
    /// The live objects redrawn into the scene.
    pub scene: f64,
    /// The radar's observation.
    pub radar: f64,
    /// The parts of [`StepLaps::scene`] (#145).
    pub parts: crate::mapview::live::SceneLaps,
}

/// Our own keys for the sidebar and keyboard aiming (M8 step C3; the
/// client maps keys to them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideKey {
    /// The next or previous sidebar control (`true` forward).
    Step(bool),
    /// Press the focused control as a left click (`shift`: with the
    /// force-select modifier), or place or fire at the keyboard cell while
    /// it aims.
    Press {
        /// Shift was held.
        shift: bool,
    },
    /// The focused control as a right click (hold or cancel production),
    /// or end keyboard aiming as a battlefield right click does.
    Back,
    /// The next (+1) or previous (-1) sidebar tab with icons.
    Tab(i32),
    /// Move the keyboard cell one cell in a screen direction (−1, 0 or +1
    /// in x and y), while placing or aiming.
    Cell(i32, i32),
    /// Place or fire at the keyboard cell, while it aims.
    Place,
}

/// What the client must do after a gesture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// The player wants the save or replay panel.
    Files,
    /// Nothing else.
    None,
    /// Leave the game for the main menu.
    Leave,
    /// Open the settings screen (the game stays paused behind it).
    Settings,
}

/// Where the match's selected map came from (used for recording & biome resolution).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MapOrigin {
    Installed {
        row: usize,
    },
    Packaged {
        index: usize,
    },
    /// Packaged mission map resolved directly from its owning campaign ZIP
    /// (`ModSet::packages[owner_index].maps[map_index]`) without consulting
    /// merged `ModSet::maps` or installed maps (`#631`).
    MissionPackaged {
        owner_index: usize,
        map_index: usize,
    },
    Generated,
}

/// Verified deterministic campaign mission launch inputs for
/// [`Session::start_mission_with_content`] (`#631`).
pub(crate) struct MissionLaunch<'a> {
    pub opening: &'a glasnost_sim::mission::MissionOpening,
    pub key: glasnost_sim::mission::MissionKey,
    pub meta: &'a glasnost_sim::mission::MissionRuntimeMeta,
    pub programs: &'a crate::game::mod_package::LaunchPrograms,
    pub mod_options: glasnost_sim::mod_options::ModOptions,
    pub default_ai: Option<&'a glasnost_ai::lua::Program>,
    pub named_ais: &'a [glasnost_ai::lua::Program],
    pub hud_lookup: Option<glasnost_ui::mod_hud::MissionHudLookup>,
}
/// The exact map selected at setup, including a room's verified layouts.
pub enum MapSource {
    /// A file in the install's map list.
    Installed(FileRef),
    /// A finished, validated generated or packaged map, including its preview.
    Generated(Vec<u8>),
}

impl From<FileRef> for MapSource {
    fn from(file: FileRef) -> Self {
        Self::Installed(file)
    }
}

impl MapSource {
    pub(super) async fn read(self, vfs: &Vfs) -> Result<Vec<u8>, String> {
        match self {
            Self::Installed(file) => vfs
                .read(&file)
                .await
                .map_err(|e| format!("the map could not be read: {e}")),
            Self::Generated(bytes) => Ok(bytes),
        }
    }
}

impl Session {
    /// Loads the selected map and starts the game
    /// `make` sets up from the map's rules, played from house `local` (a
    /// network game's slot), else from the first person's house, else, when
    /// the setup has no person's house, watched from no house (a watch
    /// game, [`Play::watching`]). `cursor`
    /// is the session's cursor palette keep (S-0111 claim 19a);
    /// `colour_blind` draws the player houses in our colour-blind colours
    /// (presentation only, M8 step C3). With `watch`, `local` may be an AI
    /// house, watched rather than played (the performance benchmark, M8
    /// step C4). The rules are resolved with our own patch layers `layers`
    /// (M8 step C7), which the game's pathing reports record. `palettes` is
    /// the session's palette state after its previous game, `None` for its
    /// first (S-0103 claims 2 and 3).
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        vfs: &mut Vfs,
        file: MapSource,
        make: live::MakeSetup<'_>,
        local: Option<HouseId>,
        cursor: &CursorPaletteKeep,
        palettes: Option<glasnost_render::palette::PaletteState>,
        colour_blind: bool,
        watch: bool,
        layers: Layers,
    ) -> Result<Self, String> {
        Self::start_with_rules(
            vfs,
            file,
            make,
            local,
            cursor,
            palettes,
            colour_blind,
            watch,
            layers,
            &Default::default(),
        )
        .await
    }

    /// Start a session with the same local selection used for setup.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_with_rules(
        vfs: &mut Vfs,
        file: MapSource,
        make: live::MakeSetup<'_>,
        local: Option<HouseId>,
        cursor: &CursorPaletteKeep,
        palettes: Option<glasnost_render::palette::PaletteState>,
        colour_blind: bool,
        watch: bool,
        layers: Layers,
        rule_files: &super::RuleFiles,
    ) -> Result<Self, String> {
        Self::start_with_content(
            vfs,
            file,
            make,
            local,
            cursor,
            palettes,
            colour_blind,
            false,
            watch,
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
    pub(crate) async fn start_with_content(
        vfs: &mut Vfs,
        file: MapSource,
        make: live::MakeSetup<'_>,
        local: Option<HouseId>,
        cursor: &CursorPaletteKeep,
        palettes: Option<glasnost_render::palette::PaletteState>,
        colour_blind: bool,
        xbrz_upscale: bool,
        watch: bool,
        layers: Layers,
        content: crate::game::mod_package::Content<'_>,
    ) -> Result<Self, String> {
        Self::start_with_content_inner(
            vfs,
            file,
            make,
            local,
            cursor,
            palettes,
            colour_blind,
            xbrz_upscale,
            watch,
            layers,
            content,
            None,
        )
        .await
    }

    /// Start a deterministic scripted campaign mission session (`#631`).
    ///
    /// Loads the mission world via [`load::load_mission_with_content`], binds
    /// the sole mission controller and verified options/AIs via
    /// [`Game::from_mission_start`], attaches [`Play::script_sources`] and
    /// [`glasnost_ui::mod_hud::MissionHudLookup`], and refreshes capture after
    /// the full mission opening is in place.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_mission_with_content(
        vfs: &mut Vfs,
        file: MapSource,
        make: live::MakeSetup<'_>,
        local: Option<HouseId>,
        cursor: &CursorPaletteKeep,
        palettes: Option<glasnost_render::palette::PaletteState>,
        colour_blind: bool,
        xbrz_upscale: bool,
        watch: bool,
        layers: Layers,
        content: crate::game::mod_package::Content<'_>,
        mission: MissionLaunch<'_>,
    ) -> Result<Self, String> {
        let resolved = mission
            .programs
            .mission
            .as_ref()
            .ok_or_else(|| "mission launch requires mission-bound LaunchPrograms".to_owned())?;
        if resolved.key != mission.key || mission.meta.key != mission.key {
            return Err("mission launch key disagrees with runtime metadata or programs".into());
        }
        let [controller] = mission.programs.scripts.as_slice() else {
            return Err("mission launch requires exactly one mission-bound controller".into());
        };
        if controller.mission_meta() != Some(mission.meta) {
            return Err("mission controller metadata disagrees with launch metadata".into());
        }
        Self::start_with_content_inner(
            vfs,
            file,
            make,
            local,
            cursor,
            palettes,
            colour_blind,
            xbrz_upscale,
            watch,
            layers,
            content,
            Some((&mission, controller)),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_with_content_inner(
        vfs: &mut Vfs,
        file: MapSource,
        make: live::MakeSetup<'_>,
        local: Option<HouseId>,
        cursor: &CursorPaletteKeep,
        palettes: Option<glasnost_render::palette::PaletteState>,
        colour_blind: bool,
        xbrz_upscale: bool,
        watch: bool,
        layers: Layers,
        content: crate::game::mod_package::Content<'_>,
        mission: Option<(&MissionLaunch<'_>, &glasnost_ai::gameplay::Program)>,
    ) -> Result<Self, String> {
        let presentation_strings = content.presentation.and_then(|p| p.strings.clone());
        let presentation_audio = content.presentation.and_then(|p| p.audio.clone());
        let presentation_art_summary = content.presentation.and_then(|p| p.art_summary.clone());
        let presentation_map_label = content.presentation.and_then(|p| p.map_label.clone());
        let bytes = file.read(vfs).await?;
        let map_id = content_hash(&bytes);
        let options = Options {
            skirmish: true,
            game: GameMode::Skirmish,
            colour_blind,
            xbrz_upscale,
            local: Some(LocalChoice {
                house: local,
                watch,
            }),
            ..Options::default()
        };
        let mut loaded = Box::new(match mission {
            Some((launch, controller)) => {
                Box::pin(load::load_mission_with_content(
                    vfs,
                    bytes,
                    map_id.clone(),
                    &options,
                    true,
                    glasnost_render::voxel::VoxelCanvas::new(),
                    palettes,
                    make,
                    layers,
                    content,
                    launch.opening,
                    controller.override_victory(),
                ))
                .await
            }
            None => {
                Box::pin(load::load_with_content(
                    vfs,
                    bytes,
                    map_id.clone(),
                    &options,
                    true,
                    glasnost_render::voxel::VoxelCanvas::new(),
                    palettes,
                    Some(make),
                    layers,
                    content,
                ))
                .await
            }
        });
        // spec: S-0111 claim 19a (one cursor palette for the cursor images, the wrench and the bomb icon: the session's kept copy with quirks.art_cache_never_invalidated on, this game's read with it off)
        let palette = cursor.for_game(vfs).await;
        loaded.assets.set(CURSOR_PALETTE, palette.clone());
        if let Some(l) = loaded.live.as_mut() {
            l.note_cursor_palette(&loaded.assets);
        }
        let (icons, alt_icons) = read_icons(vfs, &loaded).await;
        let hd_base_icons = read_hd_base_icons(vfs, &loaded).await;
        let cursor_art = read_cursor(vfs, palette.as_deref()).await.map(Box::new);
        let status_font = status_font::read(vfs).await;
        let mut s = Self::assemble_inner(
            *loaded,
            map_id,
            (icons, alt_icons, cursor_art),
            status_font,
            local,
            watch,
            mission,
        )?;
        s.presentation_strings = presentation_strings;
        s.presentation_audio = presentation_audio;
        s.presentation_art_summary = presentation_art_summary;
        if s.selected_map_label.is_none() {
            s.selected_map_label = presentation_map_label;
        }
        s.hd_base_icons = hd_base_icons;
        s.play.capture.layers = layers;
        if let Some((launch, _)) = mission {
            s.play.script_sources = launch.programs.script_sources.clone();
            s.mission_hud = launch.hud_lookup.clone();
            s.play.capture.refresh_start(&s.play.game);
        }
        // spec: S-0411 claim 19 (the button images resolved with the local player's side group mounted, S-0005 claims 13 and 13a)
        if let Some(side) = s.local_side(watch) {
            let theater = glasnost_convert::map::to_vfs_theater(s.loaded.map.theater);
            sidebar_art::mount_side(vfs, theater, side).await;
        }
        s.command_lists = sidebar_art::command_lists(vfs).await;
        s.set_sidebar_art(sidebar_art::read(vfs).await);
        Ok(s)
    }

    /// Replace or clear the verified campaign mission HUD localization table
    /// (for example when changing campaign language in-game). Presentation-only:
    /// never mutates simulation state or hashes (`#631`).
    pub fn set_mission_hud_lookup(
        &mut self,
        lookup: Option<glasnost_ui::mod_hud::MissionHudLookup>,
    ) {
        if self.mission_hud != lookup {
            self.mission_hud = lookup;
            self.mod_hud.changed();
        }
    }

    /// Current verified campaign mission HUD localization table, if any (`#631`).
    pub fn mission_hud_lookup(&self) -> Option<&glasnost_ui::mod_hud::MissionHudLookup> {
        self.mission_hud.as_ref()
    }

    /// The side index whose group the game mounts for the local player
    /// (S-0005 claim 13a): that of the local house's country, or, for a
    /// watched game, of the country of registration index 0 (an observing
    /// local player). `None` for a country with no side.
    fn local_side(&self, watch: bool) -> Option<u32> {
        let w = &self.play.game.world;
        let country = match self.play.local {
            // spec: S-0005 claim 13a (the country the local player plays)
            Some(h) if !watch => usize::try_from(w.houses.get(usize::from(h.0))?.country).ok()?,
            // spec: S-0005 claim 13a (an observing local player counts as playing the country of registration index 0)
            // design: watch mode (lead request 2026-11-02, an extra not in the original): the watcher of a watch game is mounted as an observer is
            _ => 0,
        };
        let side = w
            .rules()
            .econ
            .tech
            .country_side
            .get(country)
            .copied()
            .flatten()?;
        u32::try_from(side).ok()
    }

    /// Takes the game's sidebar button images (S-0411 claim 19); every
    /// frame counts as drawable until the painter registers them.
    pub fn set_sidebar_art(&mut self, art: Option<SidebarArt>) {
        self.buttons = art
            .as_ref()
            .map(|a| sidebar_art::button_art(a, |_, _| true))
            .unwrap_or_default();
        self.sidebar_art = art.map(Box::new);
    }

    /// A game on `loaded`, a map loaded without art (the synthetic
    /// scenarios of tests: nothing is drawn, everything else runs), played
    /// from house `local`, else from the first person's house, else watched
    /// from no house.
    pub fn bare(loaded: Loaded, map_id: String, local: Option<HouseId>) -> Result<Self, String> {
        Self::assemble(
            loaded,
            map_id,
            (BTreeMap::new(), BTreeMap::new(), None),
            Err("no game font in a bare game".into()),
            local,
            false,
        )
    }

    /// The game of a loaded map with its art.
    fn assemble(
        loaded: Loaded,
        map_id: String,
        art: Art,
        status_font: Result<status_font::StatusFont, String>,
        local: Option<HouseId>,
        watch: bool,
    ) -> Result<Self, String> {
        Self::assemble_inner(loaded, map_id, art, status_font, local, watch, None)
    }

    fn assemble_inner(
        mut loaded: Loaded,
        map_id: String,
        art: Art,
        status_font: Result<status_font::StatusFont, String>,
        local: Option<HouseId>,
        watch: bool,
        mission: Option<(&MissionLaunch<'_>, &glasnost_ai::gameplay::Program)>,
    ) -> Result<Self, String> {
        let (icons, alt_icons, cursor_art) = art;
        // spec: S-0103 claim 13 (the dedicated icon palette file, claim 1's conversion)
        let icon_file = loaded
            .assets
            .get(glasnost_render::palette::ICON_PALETTE_FILE)
            .and_then(|b| glasnost_fmt::pal::Palette6::parse(b).ok());
        let icon_missing = icon_file.is_none();
        let icon_palette = Some(Box::new(icon_rgba(
            &glasnost_render::palette::icon_palette_565(
                icon_file.as_ref(),
                &glasnost_render::palette::PaletteQuirks::default(),
            ),
        )));
        let scene = std::mem::take(&mut loaded.built.scene);
        let mut problems = std::mem::take(&mut loaded.problems);
        let Some(live) = loaded.live.as_mut() else {
            return Err(problems
                .pop()
                .unwrap_or_else(|| "the game did not start".into()));
        };
        if icon_missing {
            // spec: S-0103 claim 13 (our engine's departure: black icons and an importer warning naming the file)
            problems.push(
                "CAMEO.PAL: the sidebar icon palette cannot be read; icons are drawn black (S-0103 claim 13)"
                    .into(),
            );
        }
        live.clear_scripts();
        // The game view draws art only: no debug markers for what has none.
        live.set_debug_markers(false);
        let setup: GameSetup = live.setup.clone();
        if live.world.catalogue.is_none() {
            return Err("the game has no tile catalogue".into());
        }
        // design: perf (#557): the loader has already run the setup and
        // all its draws (S-0009, S-0202). Hand that start to the AI once.
        let empty = placeholder(&live.world);
        let world = std::mem::replace(&mut live.world, empty);
        let game = match mission {
            Some((launch, controller)) => Game::from_mission_start(
                world,
                &loaded.map,
                &map_id,
                setup.clone(),
                launch.key.clone(),
                launch.mod_options.clone(),
                launch.default_ai,
                launch.named_ais,
                controller,
            )
            .map_err(|e| e.to_string())?,
            None => Game::from_start(world, &loaded.map, &map_id, setup.clone()),
        };
        // The same choice the loader made for the walls' colour (#94).
        let local = live::local_of(
            &setup,
            LocalChoice {
                house: local,
                watch,
            },
        )?;
        if let Some(l) = loaded.live.as_mut() {
            // spec: S-0516 claims 28 and 29 (the battlefield drawn through the local player's eyes)
            // design: watch mode (lead request 2026-11-02, an extra not in the original): with no viewer every object is drawn as its own house sees it, with no shroud
            l.set_viewer(local);
        }
        if local.is_none() {
            loaded.covers.for_watch();
        }
        let house_colours = loaded.house_radar_colours(&game.world);
        if let Some(l) = loaded.live.as_mut() {
            // spec: S-0111 claim 17 (the digit and its border in the owner's house display RGB of S-0103 claim 15, at display precision)
            l.set_house_colours(house_colours.clone());
        }
        let resolved_biome_trace = loaded.resolved_biome_trace.clone();
        let has_hd_custom_art = loaded.has_hd_custom_art;
        if !loaded.custom_radar_colours.is_empty() {
            for (&(x, y), &rgb) in &loaded.custom_radar_colours {
                loaded.tile_colours.insert(CellXY::new(x, y), rgb);
            }
        }
        let mut radar = Radar::new_with(
            &game.world,
            loaded.map.theater,
            &loaded.tile_colours,
            &loaded.overlay_sprites(),
            house_colours.clone(),
            loaded.neutral_radar_colour(),
        );
        if let Some(r) = radar.as_mut() {
            // spec: S-0410 claim 10 and Import mapping (the rules' flash times)
            r.set_flash_times(loaded.flash_times);
        }
        let speed = game.world.game_speed;
        // design: watch mode (lead request 2026-11-02, an extra not in the original): the view starts over the first player house's objects
        let looked_at = local.or_else(|| {
            let first = setup
                .houses
                .iter()
                .position(|h| h.role == HouseRole::Player);
            first.map(|i| HouseId(i as u8))
        });
        let start = game
            .world
            .objects
            .values()
            .find(|o| o.owner.is_some() && o.owner == looked_at && o.on_map)
            .map(|o| project_lifted(o.pos.x, o.pos.y, o.pos.z));
        // design: render (#482): a radar made for a game that has run no tick has seen all of its history
        let radar_seen = (glasnost_sim::tick::ticks_run(&game.world) == 0).then_some(0);
        let mut s = Self {
            // spec: S-0015 (install::prepare reads the table once, the client attaches it at start)
            resources: Box::new(SessionResources {
                loaded,
                strings: None,
                house_colours,
            }),
            scene,
            scene_stamp: next_stamp(),
            play: Play::new(game, local),
            radar,
            radar_seen,
            radar_changes: 0,
            shadow: None,
            map_id,
            selected_map_label: None,
            selected_map_origin: None,
            art_mod: None,
            presentation_strings: None,
            presentation_audio: None,
            presentation_art_summary: None,
            resolved_biome_trace,
            suppressed_redraw_pending: false,
            pending_gpu_recheck: false,
            gpu_recheck_waiting_retire: false,
            gpu_retry_redraw_pending: false,
            gpu_degrade_tier: crate::art::GpuDegradeTier::Normal,
            has_hd_custom_art,
            speed,
            menu_speed: None,
            resigned: false,
            leave_after_surrender: false,
            paused: false,
            focused: true,
            put_off_frames: false,
            frame_owed: false,
            network: false,
            orders_live: true,
            scroll_index: scroll::DEFAULT_SCROLL_INDEX,
            screen: (1024, 768),
            sized: false,
            centre: (0, 0),
            zoom: camera::Zoom::default(),
            observer: observer::Observer::new(local),
            filter: Filter {
                groups: Group::ALL.to_vec(),
                provisional: true,
            },
            icons,
            hd_base_icons: BTreeMap::new(),
            icon_ids: BTreeMap::new(),
            alt_icons,
            alt_icon_ids: BTreeMap::new(),
            icon_palette,
            sidebar_art: None,
            command_lists: [None, None],
            buttons: hud::ButtonArt::default(),
            pointer: None,
            picks: Vec::new(),
            picking_frame: false,
            pick_candidates: None,
            #[cfg(test)]
            pick_work: (0, 0),
            hover: None,
            hover_mark: None,
            press_image: None,
            lookup_image: None,
            name_tip: name_tip::NameTip::default(),
            focus_tip: None,
            // spec: S-0111 claim 20 and Import mapping (the tooltip option is on unless the player's settings turn it off)
            tool_tips: true,
            tip_centre: (0, 0),
            scroll_moved: false,
            tip_rows: [None; 2],
            edge: EdgeScroll::default(),
            edge_live: true,
            press: None,
            radar_drag: false,
            view_button_held: false,
            drag: None,
            right: None,
            drag_refused: None,
            cursor_art,
            cursor_row: None,
            status_row: None,
            animator: cursor::Animator::default(),
            cursor_shown: None,
            cursor_anim: None,
            countdown_cache: RefCell::new(None),
            #[cfg(test)]
            countdown_builds: std::cell::Cell::new(0),
            last_countdown_sec: None,
            last_dash_step: None,
            tip_wait_until: None,
            art_rev: 0,
            render_scale: 1,
            enhanced_visuals: false,
            sprite_filter: crate::settings::SpriteFilter::Crisp,
            name_cache: RefCell::new(NameCache::default()),
            hud_cache: RefCell::new(None),
            intent_cache: RefCell::new(None),
            #[cfg(test)]
            intent_builds: std::cell::Cell::new(0),
            last_digits_key: None,
            cursor_hidden: false,
            mods: Modifiers::default(),
            type_select: TypeSelect::default(),
            route: RouteMode::default(),
            last_group: None,
            clock_ms: 0,
            targets: Targets::new(),
            pause_targets: Targets::new(),
            ui: Scale::one((1024, 768)),
            hud_focus: Focus::new(),
            upgrade_panel: UpgradePanel::default(),
            upgrade_press: None,
            actions: Default::default(),
            mod_hud: Default::default(),
            mission_hud: None,
            pause_focus: Focus::new(),
            aim: None,
            compact: hud::CompactHud::default(),
            watch_scroll: 0,
            watch_scroll_metrics: glasnost_ui::widget::ScrollMetrics::default(),
            hold_toast: None,
            open_chat_requested: false,
            problems: Vec::new(),
            lap_clock: None,
            laps: StepLaps::default(),
        };
        problems.append(&mut s.loaded.problems);
        if let Some(l) = s.loaded.live.as_mut() {
            // spec: S-0111 claim 17 and Import mapping (the group number uses the game font of S-0213 claim 25; without a usable font no number is drawn, S-0014 claim 6)
            let digits = status_font
                .as_ref()
                .ok()
                .and_then(|f| crate::mapview::combat::GroupFont::new(f.font()));
            l.set_group_font(digits);
        }
        match status_font {
            Ok(f) => s.play.status_font = Some(f),
            // spec: S-0213 Import mapping, S-0014 claim 6 (a missing or rejected font: our engine reports a missing-asset diagnostic naming the file and reason and omits the text)
            Err(e) => problems.push(e),
        }
        s.problems = problems;
        s.set_centre(start.unwrap_or((0, 0)));
        // spec: S-0213 claim 25 (the status width budget after game start)
        let view_w = s.map_rect().w;
        s.play.status_view(view_w, false);
        s.play.say("Game started.");
        Ok(s)
    }

    /// Consumes the session, so e.g. `session.into_resources().loaded`
    /// moves out the loaded map as held by the session. The canonical
    /// world and scene belong to the game and session and are dropped.
    pub fn into_resources(self) -> SessionResources {
        *self.resources
    }

    /// The scene the battlefield is drawn from.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The scene, to change it.
    pub fn scene_mut(&mut self) -> &mut Scene {
        self.forget_picks();
        self.scene_stamp = next_stamp();
        &mut self.scene
    }

    /// The scene's stamp: equal between two reads only when the scene was
    /// not handed out to be changed in between, by this session or any
    /// other (design: render (#112): a frame whose stamp, view, filter and
    /// light are the last drawn frame's keeps that battlefield).
    pub fn scene_stamp(&self) -> u64 {
        self.scene_stamp
    }

    /// Calls `f` with the live drawing state holding the canonical world.
    /// The frame's pointer picks are made again after it, since `f` may
    /// change the scene.
    pub fn with_live<R>(
        &mut self,
        f: impl FnOnce(&mut Live, &Inputs, &mut Scene) -> R,
    ) -> Option<R> {
        self.sync_watch_sight();
        // The callback can swap Live itself, carrying a different viewer
        // and Fog even when it leaves the canonical world in place.
        self.observer.live_before_edit = Some(self.loaded.live.as_ref().map(Live::body_stamp));
        self.play.game.invalidate();
        self.forget_picks();
        self.with_live_kept(f)
    }

    /// Internal drawing can change bodies and picks, but leaves the
    /// simulation inputs to the observer's sight cache alone.
    fn with_live_redraw<R>(
        &mut self,
        f: impl FnOnce(&mut Live, &Inputs, &mut Scene) -> R,
    ) -> Option<R> {
        // Check for a changed viewer or a replacement before the redraw
        // itself changes the body stamp, including on ticks and catch-up.
        self.refresh_viewer();
        // design: render (#120)
        self.forget_picks();
        self.with_live_kept(f)
    }

    /// Whether battlefield body redraws and queued presentation setting installs
    /// are currently suppressed (network game while options menu is open or
    /// window lacks focus: S-0201 claims 15 & 16).
    pub(crate) fn redraw_suppressed(&self) -> bool {
        self.network && (self.paused || !self.focused)
    }

    /// Queue a requested VFX quality setting for installation on the next
    /// unsuppressed full redraw (always recorded, even while suppressed).
    pub(crate) fn set_requested_vfx_quality(&mut self, quality: crate::settings::VfxQuality) {
        if let Some(live) = self.resources.loaded.live.as_mut() {
            live.set_requested_vfx_quality(quality);
        }
    }

    /// Current monotonic GPU degradation tier active for this session.
    pub(crate) fn gpu_degrade_tier(&self) -> crate::art::GpuDegradeTier {
        self.gpu_degrade_tier
    }

    /// CPU composition always samples logical centres. Keep the requested
    /// render scale intact so a transient fallback can recover at full density.
    pub(crate) fn redraw_for_cpu_coverage(&mut self) -> bool {
        self.redraw_for_coverage(1, |_| Some(1), false)
    }

    /// Recheck the synchronized GPU atlas. Only RGBA residency can change
    /// again when adding a pose, so indexed coverage always uses the target.
    pub(crate) fn redraw_for_atlas_coverage(
        &mut self,
        resident: impl Fn(u32) -> Option<u8>,
        conservative: bool,
    ) -> bool {
        self.redraw_for_coverage(self.render_scale.clamp(1, 4) as u8, resident, conservative)
    }

    fn redraw_for_coverage(
        &mut self,
        indexed_scale: u8,
        resident: impl Fn(u32) -> Option<u8>,
        conservative: bool,
    ) -> bool {
        if self.redraw_suppressed() {
            return false;
        }
        let indexed_changed = self
            .scene
            .indexed_coverage_scale
            .is_some_and(|used| used != indexed_scale);
        let rgba_changed = self
            .scene
            .coverage_scales
            .iter()
            .any(|(&id, &used)| (!conservative || used.is_some()) && used != resident(id));
        if !indexed_changed && !rgba_changed {
            return false;
        }
        self.with_live_redraw(|live, inputs, scene| {
            // The new pass may reach a previously unnecessary indexed shadow.
            scene.indexed_coverage_scale = Some(indexed_scale);
            for (&id, scale) in &mut scene.coverage_scales {
                *scale = if conservative { None } else { resident(id) };
            }
            live.redraw(inputs, scene);
        })
        .is_some()
    }

    /// Monotonically apply a lower GPU degradation tier across `Live`,
    /// `Painter`, VFX/status caches, and retained map art (caller must ensure
    /// `!self.redraw_suppressed()`).
    pub(crate) fn apply_gpu_degrade_tier(&mut self, tier: crate::art::GpuDegradeTier) {
        if self.redraw_suppressed() || tier <= self.gpu_degrade_tier {
            return;
        }
        self.gpu_degrade_tier = tier;
        self.with_live_redraw(|live, inputs, scene| {
            live.apply_gpu_degrade_tier(inputs, scene, tier);
            live.redraw(inputs, scene);
        });
    }

    /// Winning biome resolution trace recorded at load time, if any.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn resolved_biome_trace(&self) -> Option<&super::mod_tileset::ResolvedBiomeTrace> {
        self.resolved_biome_trace.as_ref()
    }

    /// [`Session::with_live`] for work that leaves the bodies and the
    /// picking inputs alone. The scene stamp still advances (#112).
    fn with_live_kept<R>(
        &mut self,
        f: impl FnOnce(&mut Live, &Inputs, &mut Scene) -> R,
    ) -> Option<R> {
        // spec: S-0201 claims 15 and 16. A resize can expose any part
        // of a network frame while a new body drawing is suppressed.
        let install_queued = !self.redraw_suppressed();
        self.resources.loaded.live.as_mut()?.keep_all_objects = self.network;
        let view = self.view();
        let scene = &mut self.scene;
        let stamp = &mut self.scene_stamp;
        let route = self.route.held;
        Self::live_parts(
            &mut self.resources.loaded,
            &mut self.play,
            view,
            |live, inputs| {
                *stamp = next_stamp();
                // spec: S-0519 claim 27 (no strike line while the local player is in route mode, S-0213 claim 16)
                live.route_mode = route;
                // Central universal gate for Issue #635 queued setting installs
                // (VfxQuality, etc.) covering focus-loss `route_key(false)`,
                // `#138` owed-frame flushes, `refresh_world`, and `close_options`.
                live.set_install_queued_settings(install_queued);
                live.consume_policy_reset();
                f(live, inputs, scene)
            },
        )
    }

    /// [`Session::with_live`] for work that leaves the scene as it is.
    fn live_only<R>(&mut self, f: impl FnOnce(&mut Live, &Inputs) -> R) -> Option<R> {
        let view = self.view();
        Self::live_parts(&mut self.resources.loaded, &mut self.play, view, f)
    }

    /// Calls `f` with the live drawing state of `loaded` holding `world`,
    /// for the battlefield view `view`.
    fn live_world<R>(
        loaded: &mut Loaded,
        world: &mut glasnost_sim::world::World,
        view: View,
        f: impl FnOnce(&mut Live, &Inputs) -> R,
    ) -> Option<R> {
        let (inputs, live) = loaded.split();
        let live = live?;
        // spec: S-0316 claim 5 (the bolts' view test is on the battlefield view as drawn)
        live.battlefield = Some((view.origin, view.size));
        std::mem::swap(&mut live.world, world);
        let r = f(live, &inputs);
        std::mem::swap(&mut live.world, world);
        Some(r)
    }

    /// Calls `f` with the live drawing state of `loaded` holding `play`'s
    /// world, for the battlefield view `view`.
    fn live_parts<R>(
        loaded: &mut Loaded,
        play: &mut Play,
        view: View,
        f: impl FnOnce(&mut Live, &Inputs) -> R,
    ) -> Option<R> {
        Self::live_world(loaded, play.game.drawing_world(), view, f)
    }

    /// Hands the click's move-target markers to the live drawing state
    /// (S-0214 claim 30) and redraws, so they show at once, paused or not.
    fn show_markers(&mut self) {
        let markers = std::mem::take(&mut self.play.markers);
        if markers.is_empty() {
            return;
        }
        self.with_live_redraw(|live, inputs, scene| {
            for at in markers {
                live.move_marker(at);
            }
            live.redraw(inputs, scene);
        });
    }

    /// Puts `game` in place of the game (a rejoining peer's game as a live
    /// peer sent it, M9 N5) and brings the drawing and the radar up to it.
    pub fn replace_game(&mut self, game: Game) {
        self.reset_actions();
        let old = self.play.game.replace(game);
        self.suppress_transmission_backfill();
        // The radar saw every tick of the game replaced.
        let whole = self.radar_seen == Some(glasnost_sim::tick::ticks_run(&old.world));
        let arrivals = self.radar.as_ref().map(|r| r.arrivals().clone());
        // design: net (#509): an order given to the game replaced never reaches the lockstep, so no surrender of it is pending
        self.resigned = false;
        self.leave_after_surrender = false;
        // design: net (#510): a game put in place that has ended is over here too, its end screen and its fixed scores with it; no peer, its game over, sends another tick to bring them
        self.play.follow_outcome();
        if self.network {
            // spec: S-0201 claim 17, Our engine (a network game is paced at the index in force in the game)
            self.speed = self.play.game.world.game_speed;
        }
        let was = old.replay();
        let now = self.play.game.replay();
        let same_history = was.ticks <= now.ticks
            && was.map == now.map
            && was.rules_hash == now.rules_hash
            && was.setup == now.setup
            && now.orders.starts_with(&was.orders);
        self.play.capture.restart(&self.play.game, same_history);
        self.refresh_world();
        // design: render (#482): when the game put in place carries on the history of the one it replaces (a rejoin into a fresh game of the same setup), that history is replayed beside it, so that the radar's arrivals become the ones a peer that saw every tick keeps
        self.shadow = match (arrivals, self.play.local) {
            (Some(arrivals), Some(house)) if whole => {
                Shadow::new(old, &self.play.game, arrivals, house).map(Box::new)
            }
            _ => None,
        };
        self.follow_shadow();
    }

    /// Moves the replayed history on toward the game; once it meets the
    /// game, the radar takes its arrivals (design: render (#482)).
    fn follow_shadow(&mut self) {
        let (Some(shadow), Some(r)) = (self.shadow.as_mut(), self.radar.as_mut()) else {
            return;
        };
        match shadow.follow(&self.play.game, r) {
            Followed::Behind => {}
            Followed::Met => {
                if let Some(s) = self.shadow.take() {
                    r.adopt_arrivals(s.arrivals);
                }
                self.radar_seen = Some(ticks_run(&self.play.game.world));
            }
            Followed::Astray => self.shadow = None,
        }
    }

    /// Brings the drawing and the radar up to a game that moved on without
    /// them (a game put in place, or ticks the performance benchmark ran
    /// directly, M8 step C4).
    pub fn catch_up(&mut self) {
        // The pathing report's ring starts again from the game as it is,
        // with the game's layers (M8 step C7).
        self.suppress_transmission_backfill();
        self.play.capture.restart(&self.play.game, true);
        self.refresh_world();
    }

    pub(super) fn restore_match(
        &mut self,
        game: Game,
        index: super::capture::Index,
        view: &super::recording::View,
        speed: u8,
    ) {
        self.reset_actions();
        self.play.game.replace(game);
        self.suppress_transmission_backfill();
        self.play.capture.index = index;
        self.play.capture.restart(&self.play.game, true);
        self.speed = speed;
        self.play.clock_units = view.clock_units;
        let w = &self.play.game.world;
        self.play.selection = view
            .selection
            .iter()
            .copied()
            .map(ObjectId)
            .filter(|&id| targeting::selectable_by(w, id, self.play.eye(id)))
            .collect();
        for &(id, group, by) in &view.groups {
            if usize::from(group) < GROUPS
                && usize::from(by.0) < w.houses.len()
                && w.obj(ObjectId(id)).is_some()
            {
                self.play
                    .groups
                    .insert(ObjectId(id), super::play::GroupMark { group, by });
            }
        }
        self.play.messages.clear();
        self.play.restore_interface();
        self.refresh_sight();
        self.refresh_world();
    }

    /// Enter read-only Watch even if this recording has human players.
    /// No local army and no outgoing lockstep queue belong to this client.
    pub(super) fn watch_replay(&mut self) {
        self.reset_actions();
        self.suppress_transmission_backfill();
        self.play.local = None;
        self.play.replaying = true;
        self.play.outbox = None;
        self.network = false;
        self.orders_live = false;
        self.resources.loaded.covers.for_watch();
        self.play.messages.clear();
        self.refresh_sight();
        self.refresh_world();
    }

    /// Seeking reconstructs the world, not a second radar replay or a
    /// path-report snapshot at every drag. Retain the selected perspective.
    pub(super) fn show_replay_frame(&mut self, game: Game) {
        debug_assert!(self.play.replaying);
        self.clear_inspection();
        self.reset_mod_hud();
        self.play.game.replace(game);
        self.suppress_transmission_backfill();
        self.play.failed = None;
        self.play.effects.clear();
        self.play.cues.clear();
        self.play.messages.clear();
        self.play.follow_outcome();
        self.observer.activity = Default::default();
        self.frame_owed = false;
        self.refresh_sight();
        self.refresh_world();
    }

    fn refresh_world(&mut self) {
        if self.redraw_suppressed() {
            self.with_live_redraw(|live, _inputs, _scene| {
                live.resume();
            });
            self.suppressed_redraw_pending = true;
        } else {
            self.suppressed_redraw_pending = false;
            self.with_live_redraw(|live, inputs, scene| {
                live.resume();
                live.redraw(inputs, scene);
            });
        }
        let house = self.play.local;
        if let Some(r) = self.radar.as_mut() {
            r.observe(&self.play.game.world, house);
            // design: render (#475): the radar saw none of the ticks that brought the game here, so it knows none of their hits and no flash goes on
            r.end_flashes();
        }
        // design: render (#482): the radar's arrivals miss the ticks the game ran without it
        self.radar_seen = None;
        self.shadow = None;
        // design: render (#523): a game put in place at the tick shown changes the picture without a tick
        self.radar_changes += 1;
    }

    /// Runs one tick and redraws the live objects.
    pub fn step(&mut self) {
        if self.play.watching() && !self.network {
            let mut activity = std::mem::take(&mut self.observer.activity);
            let stepped = self.step_by(|g| {
                g.step_observing(|w| activity.observe(w));
                true
            });
            self.observer.activity = activity;
            if stepped {
                self.track_order(false);
            }
            return;
        }
        self.step_by(|g| {
            g.step();
            true
        });
    }

    /// Runs `tick` on the game, which steps it at most once and says
    /// whether it did (a network game's lockstep session), and when it did,
    /// the interface follows and the live objects are redrawn.
    pub fn step_by(&mut self, tick: impl FnOnce(&mut Game) -> bool) -> bool {
        // spec: S-0201 claim 15 (in a network game the opener's machine draws no new frame of the battlefield while the options menu is open; the ticks go on) and claim 16 (nor while its window lacks the focus)
        let draw = !(self.network && (self.paused || !self.focused));
        if !draw {
            // design: render (#138): a frame put off is drawn before a tick that draws none, as it would have been after its own tick
            self.draw_owed_frame();
        }
        self.play.capture.speed = self.speed;
        let clock = self.lap_clock;
        let lap = || clock.map_or(0.0, |c| c());
        let start = lap();
        let mut tick_ms = 0.0;
        let was_blocked = self.order_block_hides_controls();
        let ran = self.play.step_by(|g| {
            let t = lap();
            let r = tick(g);
            tick_ms = lap() - t;
            r
        });
        if !ran {
            return false;
        }
        // Local submission already passed admission. Lockstep waits for the
        // matching frame, which can arrive several steps after submission.
        if !self.network {
            self.resolve_action(true);
        }
        // spec: S-0214 r96 claim 35 (e) (the hover mark is cleared in every tick, and only a later lookup that finds the object gives it again)
        self.hover_mark = None;
        if !was_blocked && self.order_block_hides_controls() {
            self.abandon_at_block();
        }
        if self.network {
            // spec: S-0201 claim 17, Our engine (a network game is paced at the index in force from the cycle after a speed order is carried out)
            self.speed = self.play.game.world.game_speed;
        }
        self.route_after_tick();
        self.sync_actions();
        self.sync_mod_hud();
        let played = lap();
        let effects = self.play.effects.clone();
        let put_off = self.put_off_frames;
        let parts = self.with_live_redraw(|live, inputs, scene| {
            live.world.effects = effects;
            live.lap_clock = clock;
            live.after_tick();
            if draw && put_off {
                // design: render (#138) (a tick no frame sees puts its frame off)
                live.put_off_frame(inputs, scene);
            } else if draw {
                live.redraw(inputs, scene);
            }
            (live.laps, live.owes_frame())
        });
        let (parts, owed) = parts.map_or((None, false), |(l, o)| (Some(l), o));
        self.frame_owed = owed;
        if !draw {
            self.suppressed_redraw_pending = true;
        }
        let drawn = lap();
        let house = self.play.local;
        if let Some(r) = self.radar.as_mut() {
            r.observe(&self.play.game.world, house);
            // spec: S-0410 claim 16 (the countdowns that the tick's reported hits start)
            r.count_flashes(&self.play.effects, &self.play.game.world);
        }
        let ticks = glasnost_sim::tick::ticks_run(&self.play.game.world);
        // design: render (#482): the history stays whole when the radar saw this tick and every one before it (a finished game's step runs none)
        self.radar_seen = self
            .radar_seen
            .filter(|&t| t + 1 == ticks || t == ticks)
            .map(|_| ticks);
        self.follow_shadow();
        if clock.is_some() {
            self.laps = StepLaps {
                tick: tick_ms,
                play: played - start - tick_ms,
                scene: drawn - played,
                radar: lap() - drawn,
                parts: parts.unwrap_or_default(),
            };
        }
        true
    }

    /// Draws the frame a tick put off, if one waits (design: render
    /// (#138)): before a frame is drawn, a pick is made from the scene or a
    /// tick draws no frame. Redrawing advances the scene stamp and
    /// clears the frame's picks.
    pub fn draw_owed_frame(&mut self) {
        self.sync_watch_sight();
        if !std::mem::take(&mut self.frame_owed) {
            return;
        }
        if self.live_only(|live, _| live.owes_frame()) == Some(true) {
            self.with_live_redraw(|live, inputs, scene| live.redraw(inputs, scene));
        }
    }

    /// Whether a tick's frame was put off and waits for
    /// [`Session::draw_owed_frame`].
    pub(crate) fn frame_owed(&self) -> bool {
        self.frame_owed
    }

    /// What the person looks at now, for a pathing report (M8 A4): the
    /// selection, the view and the cells under its corners, the cell
    /// under the pointer and the game speed. The ring adds the clicks.
    pub fn look(&mut self) -> super::capture::Look {
        let v = self.view();
        let m = self.map_rect();
        let mut corners = [None; 4];
        if !m.is_empty() {
            let points = [
                Point::new(m.x, m.y),
                Point::new(m.right() - 1, m.y),
                Point::new(m.x, m.bottom() - 1),
                Point::new(m.right() - 1, m.bottom() - 1),
            ];
            for (c, p) in corners.iter_mut().zip(points) {
                *c = Some(self.under(p).0);
            }
        }
        let cursor = self
            .pointer
            .filter(|p| m.contains(*p))
            .map(|p| self.under(p).0);
        super::capture::Look {
            local: self.play.local.map(|h| h.0),
            selection: self.play.selection.iter().map(|o| o.0).collect(),
            view: super::capture::ViewRect {
                origin: v.origin,
                size: v.size,
                corners,
            },
            cursor,
            clicks: Vec::new(),
            speed: self.speed,
        }
    }

    /// Makes the pathing report of now (M8 A4) and stores it with `save`;
    /// returns the status text shown.
    pub fn save_path_report(&mut self, save: Option<super::report::SaveReport>) -> String {
        let look = self.look();
        let (text, _) = super::capture::save_report(&mut self.play, self.network, look, save);
        log::info!("{text}");
        self.play.say(text.clone());
        text
    }

    /// The trace under the screen point `p` (#442, see
    /// `Live::trace_report`); empty without a live game.
    pub fn trace_under(&mut self, p: Point) -> Vec<String> {
        // design: render (#138)
        self.draw_owed_frame();
        let cell = self.under(p).0;
        let world = self.world_point(p);
        let top = self.view().origin.1;
        let statics = self.loaded.built.objects.clone();
        let at = crate::mapview::live::TraceAt {
            screen: (p.x, p.y),
            world,
            top,
            cell,
        };
        self.with_live_kept(|live, _, scene| live.trace_report(scene, &statics, at))
            .unwrap_or_default()
    }

    /// Traces what is drawn under the pointer (#442, our own diagnostics):
    /// writes the trace to the log and stores it with `save` as
    /// `trace-<tick>.txt`; returns the status text shown. Nothing reaches
    /// the game.
    pub fn save_trace(&mut self, save: Option<super::report::SaveReport>) -> String {
        let at = self.pointer.filter(|p| self.map_rect().contains(*p));
        let text = match at {
            None => "Trace under pointer: the pointer is not over the battlefield.".to_owned(),
            Some(p) => {
                let lines = self.trace_under(p);
                for l in &lines {
                    log::info!("{l}");
                }
                let mut body = lines.join("\n");
                body.push('\n');
                let name = format!("trace-{}.txt", self.play.game.world.tick);
                match save.map(|s| s(&name, body.as_bytes())) {
                    None => "This client cannot save a trace; it is in the log.".to_owned(),
                    Some(Ok(place)) => format!("Trace under pointer saved to {place}."),
                    Some(Err(why)) => format!("The trace was not saved: {why}; it is in the log."),
                }
            }
        };
        log::info!("{text}");
        self.play.say(text.clone());
        text
    }

    /// Marks the present tick for the pathing report (M8 A4).
    pub fn mark(&mut self) {
        let tick = self.play.game.world.tick;
        self.play.capture.mark(tick);
        self.play
            .say(format!("Marked tick {tick} for the pathing report."));
    }

    /// The radar map's top-left pixel on the screen (S-0410 F9's origin
    /// before the image's own offset).
    pub fn radar_origin(&self) -> (i32, i32) {
        // The radar is drawn in the interface's logical pixels, so its
        // origin is given in them too (equal to the screen's at 100 %).
        let r = self.layout().radar;
        (r.x, r.y)
    }

    /// Attaches the install's string table (S-0015) and eagerly populates the
    /// pre-resolved display-name cache.
    pub fn set_strings(&mut self, strings: Option<strings::StringTable>) {
        self.strings = strings;
        self.ensure_name_cache();
    }

    fn ensure_name_cache(&self) -> u64 {
        let mut cache = self.name_cache.borrow_mut();
        let rules = self
            .play
            .game
            .world
            .rules
            .as_ref()
            .expect("world has rules");
        cache.ensure(rules, &self.loaded.import, self.strings.as_ref());
        cache.strings_rev
    }

    /// Looks up a watch display name assuming [`Self::ensure_name_cache`] has
    /// already been called for the current operation.
    pub(super) fn cached_watch_name_ready(&self, t: TypeRef) -> String {
        let cache = self.name_cache.borrow();
        let Some(e) = cache.sim_entry(t.kind, t.index) else {
            return String::new();
        };
        if e.display_utf8.is_empty() {
            e.raw.clone()
        } else {
            e.display_utf8.clone()
        }
    }

    fn format_countdown_rows(
        &self,
        rows: Vec<glasnost_sim::superweapons::charge::Row>,
    ) -> Vec<hud::CountdownRow> {
        let cache = self.name_cache.borrow();
        // spec: S-0512 claim 18 (every granted record with the countdown flag of a house that is not passive, seen by every player whatever the house and the alliances, in grant order)
        rows.into_iter()
            .map(|r| hud::CountdownRow {
                // spec: S-0512 claim 18 and Import mapping (the row's display name: the type's UIName label as the string table resolves it), S-0004 claim 17 (a type with no label: an empty name)
                name: cache
                    .superweapons
                    .get(r.sw as usize)
                    .map_or_else(String::new, |e| e.display_utf8.clone()),
                // spec: S-0512 claim 18 (the name in its house's colour)
                colour: self
                    .house_colours
                    .get(usize::from(r.house.0))
                    .copied()
                    .unwrap_or([255, 255, 255]),
                seconds: r.seconds,
            })
            .collect()
    }

    /// The superweapon countdown rows every player sees (S-0512 claim 18),
    /// in grant order, with each house's colour.
    pub fn countdown_rows(&self) -> Vec<hud::CountdownRow> {
        self.countdowns().rows.clone()
    }

    /// An unchanged lockstep poll took a mutable game reference. Keep
    /// only deadline inputs that were current just before that borrow.
    /// A direct edit before the poll must still force a fresh lookup.
    pub(super) fn reuse_wait_deadlines(&mut self, before: u64) {
        let revision = self.play.game.revision();
        if let Some(c) = self.countdown_cache.get_mut()
            && c.world_rev == before
        {
            c.world_rev = revision;
        }
        if let Some(c) = self.intent_cache.get_mut()
            && c.world_rev == before
            && c.viewer == self.play.local
        {
            c.world_rev = revision;
        }
    }

    fn countdowns(&self) -> std::cell::Ref<'_, CountdownCache> {
        let world_rev = self.play.game.revision();
        let mut slot = self.countdown_cache.borrow_mut();
        if slot.as_ref().is_none_or(|c| c.world_rev != world_rev) {
            #[cfg(test)]
            self.countdown_builds.set(self.countdown_builds.get() + 1);
            let raw = glasnost_sim::superweapons::charge::countdown_rows(self.play.world());
            let blinks = raw.iter().any(|r| r.seconds <= 0);
            let rows = if raw.is_empty() {
                Vec::new()
            } else {
                self.ensure_name_cache();
                self.format_countdown_rows(raw)
            };
            *slot = Some(CountdownCache {
                world_rev,
                rows,
                blinks,
            });
        }
        drop(slot);
        std::cell::Ref::map(self.countdown_cache.borrow(), |c| {
            c.as_ref().expect("countdown rows populated")
        })
    }

    /// The battlefield view's outline on the radar map (S-0410 claim 11),
    /// in radar map pixels; none without a radar map.
    pub fn radar_view_box(&self) -> Option<hud::ViewBox> {
        let r = self.radar.as_ref()?;
        let v = self.view();
        let (x, y, w, h) = r.image_rect();
        Some(hud::ViewBox {
            image: Rect::new(x, y, w, h),
            edges: r.view_outline(v.origin, (v.size.0 as i32, v.size.1 as i32)),
        })
    }

    /// The sidebar's layout in the interface's logical pixels.
    pub fn layout(&self) -> Layout {
        if self.play.watching() {
            if self.compact.use_compact(self.ui.ui) {
                let (map, overlay_map, radar, bar) =
                    watch::compact_layout(self.ui.ui, self.compact);
                let zero = Rect::new(0, 0, 0, 0);
                Layout {
                    map,
                    overlay_map,
                    bar,
                    radar,
                    credits: zero,
                    power: zero,
                    modes: [zero; 2],
                    command_bar: zero,
                    slot: hud::Slot::default(),
                    tabs: [zero; hud::TABS],
                    grid: zero,
                    scroll: [zero; 2],
                    options: zero,
                    cols: 2,
                }
            } else {
                Layout::observer(self.ui.ui)
            }
        } else {
            Layout::for_view(self.ui.ui, &self.buttons, self.compact)
        }
    }

    /// The unobstructed battlefield rectangle for logical overlays (notices,
    /// captions, countdowns, Deathmatch banner).
    pub fn overlay_map(&self) -> Rect {
        self.layout().overlay_map
    }

    /// The scroll button (0 up, 1 down) whose press is in progress with
    /// the pointer over it (S-0411 claim 19, frame 1): a press that started
    /// on it with the pointer on it now, so exactly when a release would
    /// act (claim 18).
    pub(crate) fn scroll_pressed(&self) -> Option<usize> {
        let (start, _) = self.press?;
        let p = self.pointer?;
        match self.hud_at(start) {
            // spec: S-0411 claim 19 (a scroll button's press in progress, with the pointer over it) and claim 18 (a page button acts on release over the button after a press there)
            Some(HudHit::Scroll(d)) if self.hud_at(p) == Some(HudHit::Scroll(d)) => {
                Some(usize::from(d > 0))
            }
            _ => None,
        }
    }

    /// The interface scale.
    pub fn ui_scale(&self) -> Scale {
        self.ui
    }

    /// The battlefield's rectangle on the screen: the screen left of the
    /// scaled sidebar and above the command bar, at the battlefield's own pixel scale.
    pub fn map_rect(&self) -> Rect {
        self.ui
            .rect(self.layout().map)
            .intersect(&Rect::new(0, 0, self.screen.0, self.screen.1))
    }

    /// Active battlefield render density (`1..=4`) selected for the current frame.
    pub fn render_scale(&self) -> u32 {
        self.render_scale
    }

    /// Updates presentation-only visual enhancement settings on this session.
    pub fn set_presentation(
        &mut self,
        enhanced_visuals: bool,
        sprite_filter: crate::settings::SpriteFilter,
    ) {
        self.enhanced_visuals = enhanced_visuals;
        self.sprite_filter = sprite_filter;
        if let Some(live) = self.resources.loaded.live.as_mut() {
            live.set_requested_enhanced(enhanced_visuals);
        }
    }

    /// GPU presentation options derived from the session's visual settings.
    pub fn render_options(&self) -> glasnost_render::map_gpu::RenderOptions {
        glasnost_render::map_gpu::RenderOptions {
            true_color: self.enhanced_visuals,
            sharp_filter: self.sprite_filter == crate::settings::SpriteFilter::Sharp,
            hidpi_spots: self.enhanced_visuals,
        }
    }

    /// Attaches a decoded HD vehicle-destroyed effect PNG at `scale` (`1..=4`)
    /// so external HiDPI integration tests can exercise the HD GPU path.
    #[doc(hidden)]
    pub fn attach_hd_vehicle_effect_png(&mut self, png: &[u8], scale: u8) -> Result<(), String> {
        let grid: crate::art::EffectGrid = serde_json::from_str(&format!(
            r#"{{"file":"fx.png","columns":1,"rows":1,"scale":{scale}}}"#
        ))
        .map_err(|e| e.to_string())?;
        let sheet = grid.decode(png).map_err(|e| e.to_string())?;
        let live = self
            .resources
            .loaded
            .live
            .as_mut()
            .ok_or_else(|| "session has no live battlefield".to_owned())?;
        live.set_vehicle_effect(sheet);
        Ok(())
    }

    /// Whether any loaded pack, mod asset, or active presentation enhancement
    /// benefits from higher-resolution (> 1x) battlefield rendering.
    pub(crate) fn has_hd_map_art(&self) -> bool {
        self.enhanced_visuals
            || self.sprite_filter == crate::settings::SpriteFilter::Sharp
            // The images this game was loaded with, not the setting: a
            // switch to or from xBRZ applies from the next game on, and 2x
            // images drawn at 1x lose every second pixel.
            || self.resources.loaded.options.xbrz_upscale
            || self.resources.loaded.assets.modern.has_hd_map_art()
            || self.resources.loaded.assets.hd.has_hd_map_art()
            || self.has_hd_custom_art
            || self
                .resources
                .loaded
                .live
                .as_ref()
                .is_some_and(Live::has_hd_vehicle_effect)
    }

    /// Finalizes watch zoom against `max_tex` (if known) and selects the
    /// integer battlefield render density (`1..=4`) for the finalized frame
    /// layout.
    ///
    /// Must run after touch/safe-area/HUD layout is finalized and before
    /// `begin_frame()` / `update_marks()`.
    pub(crate) fn select_render_scale(&mut self, max_tex: Option<u32>, display_factor: i32) -> u32 {
        #[cfg(target_arch = "wasm32")]
        const TARGET_BYTE_BUDGET: u64 = 96 * 1024 * 1024;
        #[cfg(not(target_arch = "wasm32"))]
        const TARGET_BYTE_BUDGET: u64 = 256 * 1024 * 1024;

        self.sync_watch_texture_limit(max_tex);
        let limit = max_tex.unwrap_or_else(|| self.zoom.side().max(1) as u32);
        let s = if !self.has_hd_map_art() || display_factor <= 1 {
            1
        } else {
            let v = self.view();
            let px = u64::from(v.size.0).saturating_mul(u64::from(v.size.1));
            let top = display_factor.clamp(1, super::display::MAX_COMPACT_FACTOR) as u32;
            let mut chosen = 1u32;
            for cand in (1..=top).rev() {
                let fits_tex = v.size.0.checked_mul(cand).is_some_and(|w| w <= limit)
                    && v.size.1.checked_mul(cand).is_some_and(|h| h <= limit);
                if !fits_tex {
                    continue;
                }
                if cand == 1 {
                    chosen = 1;
                    break;
                }
                let bytes = px
                    .saturating_mul(u64::from(cand))
                    .saturating_mul(u64::from(cand))
                    .saturating_mul(12)
                    .saturating_add(px);
                if bytes <= TARGET_BYTE_BUDGET {
                    chosen = cand;
                    break;
                }
            }
            chosen
        };
        self.render_scale = s;
        if let Some(live) = self.resources.loaded.live.as_mut() {
            live.set_requested_density(s);
        }
        s
    }

    /// Sets the window size and the interface scale. The client's first
    /// call, as the game starts, sets the starting size; a later change of
    /// the battlefield's size (a new window size, or a scale that widens or
    /// narrows the sidebar) is an in-game change of the battlefield view's
    /// dimensions (S-0213 claim 25).
    pub fn resize(&mut self, size: (i32, i32), scale: Scale) {
        let first = !self.sized;
        self.sized = true;
        let before = self.map_rect();
        let resized = size != self.screen;
        self.ui = scale;
        self.screen = size;
        if resized || self.map_rect() != before {
            // A held control must not turn into a map click on reflow.
            self.abandon_press();
            self.actions.changed();
            self.mod_hud.changed();
            self.fit_watch_zoom();
            let c = self.centre;
            self.set_centre(c);
            let view_w = self.map_rect().w;
            // spec: S-0213 claim 25 (W − 22 after game start; after an in-game change of the view's dimensions W − 16 and the lines cleared)
            self.play.status_view(view_w, !first);
        }
    }

    fn view_size(&self) -> (i32, i32) {
        self.zoom.size(self.map_rect())
    }

    /// Sets the view centre, limited by S-0101 F5. The depth reference
    /// does not change (S-0102 F1: one C for the whole game).
    pub fn set_centre(&mut self, requested: (i32, i32)) {
        self.zoom.carry = (0, 0);
        let f = self.loaded.map.footprint;
        let size = self.view_size();
        // spec: S-0101 claim 8 (every request is limited by F5; the stored centre is the limited one)
        self.centre = limit_centre(requested, size, f.width, f.local);
    }

    /// The view centre (limited by S-0101 F5).
    pub fn centre(&self) -> (i32, i32) {
        self.centre
    }

    /// Scrolls the view by `d` pixels.
    pub fn scroll(&mut self, d: (i32, i32)) {
        if d != (0, 0) {
            self.release_camera();
            let mut carry = self.zoom.carry;
            let d = self.map_grid().pan(d, &mut carry);
            // design: render (#153) (a request beyond the 32-bit range is the nearest one; F5 limits it as any other)
            let c = (
                self.centre.0.saturating_add(d.0),
                self.centre.1.saturating_add(d.1),
            );
            self.set_centre(c);
            // Discard any fraction pushing into a blocked edge, keeping
            // motion along the other axis independent of that limit.
            if self.centre.0 == c.0 {
                self.zoom.carry.0 = carry.0;
            }
            if self.centre.1 == c.1 {
                self.zoom.carry.1 = carry.1;
            }
        }
    }

    /// Unobstructed battlefield rectangle in screen pixels for touch aiming
    /// (excludes top bar, landscape sidebar, portrait dock/drawer, aiming
    /// banner, open portrait radar, and bottom Place/Cancel pill row).
    pub(crate) fn aim_safe_screen(&self) -> Rect {
        let m = self.map_rect();
        if !self.compact.use_compact(self.ui.ui) {
            return m.inset(24);
        }
        let l = self.layout();
        let mut vis_ui = l.overlay_map;
        let portrait = glasnost_ui::geom::is_portrait(self.ui.ui);
        if !portrait && self.compact.radar_open && !l.radar.is_empty() {
            let left_w = l.radar.x - vis_ui.x - 8;
            if left_w >= 160 {
                vis_ui.w = left_w;
            }
        }
        let top_clear = if self.compact.radar_open && portrait && !l.radar.is_empty() {
            (l.radar.bottom() + 8 + 50 - vis_ui.y).max(54)
        } else {
            54
        };
        let bot_clear = 54;
        let safe_ui = Rect::new(
            vis_ui.x + 12,
            vis_ui.y + top_clear,
            (vis_ui.w - 24).max(24),
            (vis_ui.h - top_clear - bot_clear).max(24),
        );
        self.ui.rect(safe_ui).intersect(&m)
    }

    /// The map cell at the centre of the unobstructed touch aiming region;
    /// for building placement, prefers the nearest valid buildable cell inside
    /// that region so the preview opens ready instead of blocked on top of the
    /// base.
    fn aim_safe_centre_cell(&mut self) -> CellXY {
        let r = self.aim_safe_screen();
        let centre = if r.is_empty() {
            self.centre_cell()
        } else {
            self.under(r.centre()).0
        };
        if matches!(self.play.tool, Tool::Place(_))
            && !self.play.preview(centre).is_some_and(|(_, ok)| ok)
            && !r.is_empty()
        {
            let v = self.view();
            let grid = self.map_grid();
            let mut best: Option<(i32, CellXY)> = None;
            for dy in -8..=8 {
                for dx in -8..=8 {
                    let cand = CellXY::new(centre.x + dx, centre.y + dy);
                    if !self.play.preview(cand).is_some_and(|(_, ok)| ok) {
                        continue;
                    }
                    let level = self
                        .play
                        .game
                        .world
                        .cells
                        .cell(cand)
                        .map_or(0, |x| i32::from(x.level));
                    let (tx, ty) = cell_top(cand.x, cand.y);
                    let (sx, sy) =
                        grid.screen(tx - v.origin.0, ty + 15 - TERRAIN_LIFT * level - v.origin.1);
                    if !r.contains(Point::new(sx, sy)) {
                        continue;
                    }
                    let dist = dx * dx + dy * dy;
                    if best.is_none_or(|(d, _)| dist < d) {
                        best = Some((dist, cand));
                    }
                }
            }
            if let Some((_, cand)) = best {
                return cand;
            }
        }
        centre
    }

    /// A touch drag's or touchpad swipe's pan of the view centre by `d`
    /// pixels (design: touch and touchpad scrolling (lead's request
    /// 2026-11-10)): limited by F5 as every request is, and held to edge
    /// scrolling's conditions, so none while the game stands still (the
    /// options menu, no focus), nor during an order block. Returns whether
    /// it was allowed.
    pub fn pan(&mut self, d: (i32, i32)) -> bool {
        let w = &self.play.game.world;
        // spec: S-0201 claim 14 (edge scrolling is suppressed during an order block): our pan follows the edge's rule
        let allowed = if self.choice_modal_open() {
            false
        } else if self.play.replaying {
            // Viewer navigation is independent of simulated orders, even
            // when paused on the opening or the frozen final frame.
            self.focused && !self.paused
        } else {
            self.ticking() && scroll::edge_enabled(self.focused, w.tick, w.orders_blocked_through)
        };
        if allowed {
            // spec: S-0101 claim 8 (every request is limited by F5)
            self.scroll(d);
            // If a touch placement/aim target panned under the top bar, banner,
            // sidebar, or Place bar, pull it back to the unobstructed centre so
            // the player never loses sight of the preview.
            if self.compact.touch_ui
                && self.aiming()
                && let Some(cell) = self.aim
            {
                let v = self.view();
                let safe = self.aim_safe_screen();
                let grid = self.map_grid();
                let level = self
                    .play
                    .game
                    .world
                    .cells
                    .cell(cell)
                    .map_or(0, |x| i32::from(x.level));
                let (tx, ty) = cell_top(cell.x, cell.y);
                let (sx, sy) =
                    grid.screen(tx - v.origin.0, ty + 15 - TERRAIN_LIFT * level - v.origin.1);
                if !safe.contains(Point::new(sx, sy)) {
                    self.aim = Some(self.aim_safe_centre_cell());
                }
            }
        }
        allowed
    }

    /// The icon strip's row height in screen pixels at the interface's
    /// scale, for touch and touchpad scrolling (design: touch and touchpad
    /// scrolling (lead's request 2026-11-10)).
    pub fn strip_pitch(&self) -> i32 {
        (self.layout().row_pitch() * self.ui.percent / 100).max(1)
    }

    /// Whether screen pixel `p` lies on the unobstructed battlefield view.
    pub fn on_map(&self, p: Point) -> bool {
        !self.choice_modal_open()
            && self.map_rect().contains(p)
            && (self.targets.list.is_empty() || self.hud_at(p) == Some(HudHit::Map))
    }

    /// Whether screen pixel `p` lies on the active radar map.
    pub fn on_radar(&self, p: Point) -> bool {
        !self.paused && !self.choice_modal_open() && self.hud_at(p) == Some(HudHit::Radar)
    }

    /// Whether screen pixel `p` lies on a build icon (cameo).
    pub fn on_cameo(&self, p: Point) -> bool {
        self.cameo_index_at(p).is_some()
    }

    /// The cameo index under screen pixel `p`, if any.
    pub fn cameo_index_at(&self, p: Point) -> Option<usize> {
        if self.paused || self.choice_modal_open() {
            return None;
        }
        match self.hud_at(p) {
            Some(HudHit::Cameo(n)) => Some(n),
            _ => None,
        }
    }

    /// A touch must still hit the entry drawn under the finger. A tab,
    /// scroll, resize or production change can precede the next HUD draw.
    pub(super) fn cameo_entry_at(&self, p: Point) -> Option<(usize, usize, hud::Entry)> {
        let idx = self.cameo_index_at(p)?;
        let local = self.play.local?;
        let slot = self.hud_cache.borrow();
        let drawn = slot.as_ref()?;
        if drawn.key.local != Some(local)
            || drawn.key.tab != self.play.tab
            || drawn.key.scroll != self.play.scroll
            || (self.compact.use_compact(self.ui.ui) && !self.compact.is_drawer_open(self.ui.ui))
        {
            return None;
        }
        let entry = drawn.model.cameos.get(idx)?.entry;
        let count = if drawn.key.world_rev == self.play.game.revision() {
            drawn.model.cameos.len()
        } else {
            // spec: S-0411 claim 2. A newly empty tab can switch the shown strip.
            let tab = self.play.shown_tab();
            let current = hud::entries(self.play.world(), local, tab);
            if tab != drawn.model.shown || current.get(idx) != Some(&entry) {
                return None;
            }
            current.len()
        };
        let layout = self.layout();
        let rows = layout.rows();
        let first = self
            .play
            .scroll
            .min(hud::max_scroll_cols(count, rows, layout.cols))
            * layout.cols;
        let n = idx.checked_sub(first)?;
        (n < rows * layout.cols && layout.cameo(n).contains(self.ui.to_ui(p))).then_some((
            drawn.model.shown,
            idx,
            entry,
        ))
    }

    /// Returns `(on_hold, ready, active)` for cameo `idx` on the shown tab,
    /// used to distinguish `"On hold"` vs `"Cancelled"` after a touch long-press.
    pub fn cameo_hold_state(&self, idx: usize) -> Option<(bool, bool, bool)> {
        let local = self.play.local?;
        let w = &self.play.game.world;
        let entry = hud::entries(w, local, self.play.shown_tab())
            .into_iter()
            .nth(idx)?;
        self.cameo_entry_hold_state(entry)
    }

    /// The production state of an entry already resolved by `cameo_entry_at`.
    pub(super) fn cameo_entry_hold_state(&self, entry: hud::Entry) -> Option<(bool, bool, bool)> {
        let local = self.play.local?;
        let w = &self.play.game.world;
        match entry {
            hud::Entry::Type(t) => {
                let st = glasnost_sim::econ::sidebar::icon_state(w, local, t);
                let queued = glasnost_sim::econ::sidebar::queue_count(w, local, t).unwrap_or(0);
                Some((
                    st.is_some_and(|s| s.on_hold),
                    st.is_some_and(|s| s.ready),
                    st.is_some() || queued > 0,
                ))
            }
            hud::Entry::Superweapon(_) => None,
        }
    }

    /// Whether screen pixel `p` lies on the scrollable build icon drawer or
    /// sidebar strip.
    pub fn on_drawer(&self, p: Point) -> bool {
        if self.compact.use_compact(self.ui.ui) {
            self.compact.is_drawer_open(self.ui.ui) && self.layout().bar.contains(self.ui.to_ui(p))
        } else {
            self.layout().bar.contains(self.ui.to_ui(p))
        }
    }

    /// Whether one-finger touch box-select mode is armed.
    pub fn box_select_armed(&self) -> bool {
        !self.paused
            && !self.play.watching()
            && self.compact.box_select
            && self.play.tool == Tool::Select
    }

    /// Disarms one-finger touch box-select mode after a box gesture ends.
    pub fn disarm_box_select(&mut self) {
        self.compact.box_select = false;
    }

    /// Sets whether touch action controls are shown in the HUD.
    pub fn set_touch_ui(&mut self, on: bool) {
        self.compact.touch_ui = on;
    }

    /// Updates the safe-area insets applied to compact mobile HUD chrome.
    pub fn set_safe_area(&mut self, safe: glasnost_ui::geom::SafeArea) {
        if self.compact.safe != safe {
            self.actions.changed();
            self.mod_hud.changed();
        }
        self.compact.safe = safe;
    }

    /// Sets live touch long-press progress `(cameo_idx, percent 0..=100)`.
    pub fn set_hold_progress(&mut self, progress: Option<(usize, u8)>) {
        self.compact.hold_progress = progress;
    }

    /// Takes a pending request from the compact HUD's Chat button.
    pub fn take_open_chat(&mut self) -> bool {
        std::mem::take(&mut self.open_chat_requested)
    }

    /// Whether screen pixel `p` lies inside the scrollable compact Watch player
    /// list viewport (when the list overflows).
    pub fn watch_scroll_viewport_contains(&self, p: Point) -> bool {
        !self.paused
            && !self.choice_modal_open()
            && self.play.watching()
            && self.watch_scroll_metrics.max_scroll() > 0
            && self
                .watch_scroll_metrics
                .viewport
                .contains(self.ui.to_ui(p))
    }

    /// Scrolls the compact Watch player list by `dy` logical pixels.
    pub fn scroll_watch(&mut self, dy: i32) {
        if self.watch_scroll_metrics.max_scroll() > 0 {
            self.watch_scroll = self
                .watch_scroll_metrics
                .clamp(self.watch_scroll.saturating_add(dy));
        }
    }

    /// Handles a touch tap on the battlefield while placing a building or
    /// aiming a superweapon: tapping the map always repositions the visible
    /// preview footprint / aim marker (allowing precise 1-cell adjustments),
    /// while the explicit `Place` / `Fire` pill commits it.
    pub fn touch_aim_tap(&mut self, p: Point) -> bool {
        if self.choice_modal_open()
            || !self.compact.touch_ui
            || !self.tool_aims()
            || !self.on_map(p)
        {
            return false;
        }
        let (cell, _) = self.under(p);
        match self.play.tool {
            Tool::Place(_) | Tool::Superweapon { .. } => {
                self.aim = Some(cell);
                true
            }
            _ => false,
        }
    }

    /// A cell aimed with the keyboard or touch has no mouse pointer.
    /// If the weapon needs an object, pick at the visible aim mark for
    /// both the preview and confirmation (S-0513 claim 1, force shield).
    fn aim_object(&mut self, cell: CellXY) -> Option<ObjectId> {
        let Tool::Superweapon { sw, .. } = self.play.tool else {
            return None;
        };
        if !self.play.selection.is_empty() || self.play.sw_offered(sw, ClickOn::Cell(cell)) {
            return None;
        }
        let (x, y) = self.aim_centre(cell);
        let (ox, oy) = self.view().origin;
        let (sx, sy) = self.map_grid().screen(x - ox, y - oy);
        let p = Point::new(sx, sy);
        if !self.map_rect().contains(p) {
            return None;
        }
        self.under(p).1
    }

    /// Commits the keyboard or touch building placement or superweapon target.
    fn confirm_aim(&mut self) {
        if !self.tool_aims() {
            return;
        }
        let cell = self.aim.unwrap_or_else(|| self.centre_cell());
        let object = self.aim_object(cell);
        self.play
            .click_map(Button::Left, object, cell, Modifiers::default());
        self.show_markers();
        if !self.tool_aims() {
            self.aim = None;
        }
    }

    /// Computes the active touch aiming banner `(item_name, valid_opt)`.
    fn aim_banner_info(&self, ensured_names: &mut Option<u64>) -> Option<(String, Option<bool>)> {
        if !self.compact.touch_ui || !self.tool_aims() {
            return None;
        }
        let cell = self.aim?;
        ensured_names.get_or_insert_with(|| self.ensure_name_cache());
        let cache = self.name_cache.borrow();
        match self.play.tool {
            Tool::Place(ty) => {
                let label = cache
                    .sim_entry(ty.kind, ty.index)
                    .map_or_else(String::new, |e| {
                        if e.display_utf8.is_empty() {
                            e.raw.clone()
                        } else {
                            e.display_utf8.clone()
                        }
                    });
                let valid = self.play.preview(cell).map(|(_, ok)| ok).unwrap_or(false);
                Some((label, Some(valid)))
            }
            Tool::Superweapon { sw, .. } => {
                let label = cache.superweapons.get(sw as usize).map_or_else(
                    || "Superweapon".to_owned(),
                    |e| {
                        if e.display_utf8.is_empty() {
                            e.raw.clone()
                        } else {
                            e.display_utf8.clone()
                        }
                    },
                );
                Some((label, None))
            }
            _ => None,
        }
    }

    /// A replay can stay on a blocked tick indefinitely. Only live play
    /// should hide the pointer or refuse camera and inspection gestures.
    /// The simulation still checks all recorded orders at their own tick.
    fn order_block_hides_controls(&self) -> bool {
        !self.play.replaying && glasnost_sim::orders::blocked(&self.play.game.world)
    }

    /// Whether a view-arrow press or release made now is accepted (S-0213
    /// claim 23, S-0201 claim 14): not while orders are blocked, under
    /// `quirks.blocked_arrow_events`.
    pub fn arrow_event_accepted(&self) -> bool {
        let w = &self.play.game.world;
        scroll::arrow_event_accepted(
            self.order_block_hides_controls(),
            w.rules().quirks.blocked_arrow_events,
        )
    }

    /// A replay can wait indefinitely between ticks. Keep the camera
    /// active during a held drag and while edge momentum winds down.
    pub(super) fn replay_pan_requested(&self, held: [bool; 4]) -> bool {
        held.contains(&true)
            || (self.right.is_some_and(|r| r.scrolling) && self.pointer.is_some())
            || self
                .edge
                .shown_direction(self.edge_pointer(true), self.screen, self.scroll_index)
                .is_some()
    }

    /// One unfrozen cycle's scrolling (S-0101 claims 12 to 14): the edge
    /// request of F9 plus the held arrows' (left, right, up, down), added
    /// before F5 limits the centre. `edge` is false while edge scrolling is
    /// suppressed (no focus, or an order block: S-0201 claim 14).
    pub fn scroll_cycle(&mut self, now_ms: u64, held: [bool; 4], edge: bool) {
        let w = &self.play.game.world;
        // spec: S-0201 claim 14 (edge scrolling is suppressed during an order block; held arrows continue)
        let edge = if self.play.replaying {
            edge
        } else {
            scroll::edge_enabled(edge, w.tick, w.orders_blocked_through)
        };
        self.edge_live = edge;
        let blocked = self.scroll_blocked();
        // spec: S-0101 claims 16 and 17 (each unfrozen cycle of an active right drag samples the pointer once; order blocks suppress drag updates as they do edge updates)
        let dragging = self.right.filter(|r| r.scrolling && edge).zip(self.pointer);
        self.drag_refused = dragging.map(|_| {
            // spec: S-0101 claim 17 (before the update's displacement, a one-pixel request in each screen direction is tried under claim 8)
            cursor::DRAG_TRIALS.map(&blocked)
        });
        let d = dragging.map_or((0, 0), |(r, p)| {
            let m = self.map_rect();
            // spec: S-0101 F10 (anchor and pointer in view pixels; the full client size; method 0, the default of the scrolling-method preference, which keeps the pointer displaced)
            scroll::drag_request(
                (r.press.x - m.x, r.press.y - m.y),
                (p.x - m.x, p.y - m.y),
                self.screen,
                self.scroll_index,
                scroll::DragMethod::Hold,
            )
            .displacement
        });
        let pointer = self.edge_pointer(edge);
        let e = self.edge.cycle(
            pointer,
            self.screen,
            self.scroll_index,
            self.loaded.scroll_multiplier,
            now_ms,
            blocked,
        );
        let a = scroll::arrows(held);
        let before = self.centre;
        // spec: S-0101 claims 14 and 16 (mouse and arrow requests add before the next view position, subject to F5)
        self.scroll((
            e.0.saturating_add(d.0).saturating_add(a.0),
            e.1.saturating_add(d.1).saturating_add(a.1),
        ));
        // spec: S-0111 claim 20 (Blocked: while the battlefield view is moving, as during a scroll) and S-0101 claims 13 to 15 (the view moves once per unfrozen cycle): a cycle that moved it keeps it moving until the next cycle (#84)
        self.scroll_moved = self.centre != before;
    }

    /// The game stands still (no cycle runs: S-0201 claims 8 and 9), so the
    /// view no longer moves (S-0111 claim 20, #84).
    pub fn view_still(&mut self) {
        self.scroll_moved = false;
    }

    /// The pointer as edge scrolling sees it, for its request and for its
    /// cursor alike (#86): none while edge scrolling is suppressed (`live`
    /// false) or a mouse button is held.
    fn edge_pointer(&self, live: bool) -> Option<(i32, i32)> {
        // spec: S-0101 claim 12 (edge scrolling only without a mouse button held)
        self.pointer
            .filter(|&p| live && self.press.is_none() && self.observer.parked != Some(p))
            .map(|p| (p.x, p.y))
    }

    /// Whether F5 blocks a one-pixel scroll in a screen direction from the
    /// current centre (S-0101 F9; S-0213 claim 24's trial).
    fn scroll_blocked(&self) -> impl Fn((i32, i32)) -> bool + use<> {
        let f = self.loaded.map.footprint;
        let size = self.view_size();
        let centre = self.centre;
        // spec: S-0101 F9 (a one-pixel request in the direction blocked by F5)
        // spec: S-0213 claim 24 (blocked when a one-pixel trial cannot move the view under S-0101's limits)
        move |d: (i32, i32)| {
            let to = (centre.0.saturating_add(d.0), centre.1.saturating_add(d.1));
            limit_centre(to, size, f.width, f.local) == centre
        }
    }

    /// The map view.
    pub fn view(&self) -> View {
        let size = self.view_size();
        View {
            origin: view_origin(self.centre, size),
            size: (size.0 as u32, size.1 as u32),
            // spec: S-0102 F1 (C = 32768 throughout the game, whatever the view)
            reference: DEPTH_REFERENCE,
        }
    }

    /// The scene filter.
    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// The light-glow images of the glow-casting buildings in play whose
    /// rectangle meets the view, in the order their buildings entered play
    /// (S-0110 claims 6 and 11); in a watch game too.
    pub fn light_glows(&self) -> Vec<Placed> {
        self.visible_glows(&self.view()).collect()
    }

    /// Intersect the actual glow rectangle first (S-0110 claim 11). Only
    /// buildings whose glow can contribute need the watch visibility test.
    fn visible_glows<'a>(&'a self, view: &'a View) -> impl Iterator<Item = Placed> + 'a {
        self.loaded
            .live
            .iter()
            .flat_map(move |l| l.light_glows().meeting_iter(view))
            .filter(|p| {
                self.observer
                    .sight
                    .as_ref()
                    .is_none_or(|s| s.visible(&self.play.game.world, p.object))
            })
    }

    /// `placed` (some of [`Session::light_glows`]) as the light-alpha pass
    /// takes them.
    fn glows_of(&self, placed: &[Placed]) -> Vec<glasnost_render::shroud::Glow<'_>> {
        self.loaded
            .live
            .as_ref()
            .map_or_else(Vec::new, |l| l.glows(placed))
    }

    /// The light-alpha values of the view after the local player's shroud
    /// covers (S-0110; a watch profile can choose its own) and then the light-glow
    /// images.
    pub fn light_alpha(&self) -> Vec<u8> {
        self.light_alpha_of(&self.shroud_covers(), &self.light_glows())
    }

    /// The local player's shroud covers of the view (S-0110), from which
    /// [`Session::light_alpha_of`] gives the light-alpha values.
    pub fn shroud_covers(&self) -> Vec<glasnost_render::shroud::Cover> {
        if let Some(s) = &self.observer.sight {
            return cover::watch_covers(&self.play.game.world, s, &self.view());
        }
        let Some(house) = self.play.local else {
            // design: watch mode. The comparison and All have no cover.
            return Vec::new();
        };
        cover::covers(
            &self.play.game.world,
            house,
            &self.view(),
            &ShroudQuirks::default(),
        )
    }

    /// The light-alpha values of the view after `covers` (the
    /// [`Session::shroud_covers`] of this frame) and then `glows` (its
    /// [`Session::light_glows`]): [`Session::light_alpha`] in parts, so
    /// that a caller can keep the values while both stay the same.
    pub fn light_alpha_of(
        &self,
        covers: &[glasnost_render::shroud::Cover],
        glows: &[Placed],
    ) -> Vec<u8> {
        cover::alpha_of(
            cover::Light {
                covers,
                glows: &self.glows_of(glows),
            },
            &self.view(),
            &self.loaded.covers,
            &ShroudQuirks::default(),
        )
    }

    /// Updates `kept` (the light-alpha values of a stationary view matching
    /// `kept_light`) in place for `light` and returns the dirty view-relative
    /// rectangles `[x, y, width, height]` that were recomputed.
    pub fn light_alpha_updated(
        &self,
        kept: &mut [u8],
        kept_light: (&[glasnost_render::shroud::Cover], &[Placed]),
        light: (&[glasnost_render::shroud::Cover], &[Placed]),
    ) -> Vec<[u32; 4]> {
        cover::alpha_updated(
            kept,
            cover::Light {
                covers: kept_light.0,
                glows: &self.glows_of(kept_light.1),
            },
            cover::Light {
                covers: light.0,
                glows: &self.glows_of(light.1),
            },
            &self.view(),
            &self.loaded.covers,
            &ShroudQuirks::default(),
        )
    }

    /// spec: S-0409 claim 14 and S-0110 claims 7 and 9. Legal cells
    /// depend on both map dimensions. Height does not move the default
    /// cover grid. Dummy houses and those without marks see every cell.
    pub(crate) fn shroud_state(&self, view: &View) -> cover::ShroudState {
        let w = &self.play.game.world;
        let house = self
            .observer
            .sight
            .as_ref()
            .map(|s| s.house)
            .or(self.play.local);
        let grid = w.cells.grid.footprint();
        cover::ShroudState {
            origin: view.origin,
            size: view.size,
            house,
            grid_size: (grid.width, grid.height),
            offmap_shared: w.rules().quirks.offmap_cells_shared,
            has_shroud: self.shroud_marks(house).is_some(),
        }
    }

    fn shroud_marks(&self, house: Option<HouseId>) -> Option<&[u8]> {
        let w = &self.play.game.world;
        let h = house.filter(|&h| !w.dummy_house(Some(h)))?;
        Some(&w.econ.shroud.houses.get(usize::from(h.0))?.as_ref()?.marks)
    }

    /// Refresh the artwork once, including on a pan. The same indices may
    /// name different images after a reload. Equal replacements can reuse
    /// the light, and sharing their handles makes the next check cheap.
    pub(crate) fn refresh_light_art(&self, key: &mut cover::ShroudKey) -> bool {
        let same_covers = key.cover_art.refresh(&self.loaded.covers);
        let current = self.loaded.live.as_ref().map(|l| l.light_glows().art());
        match (key.glow_art.as_ref(), current) {
            (None, None) => same_covers,
            (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b) => same_covers,
            (old, new) => {
                let same = same_covers && old == new;
                key.glow_art = new.cloned();
                same
            }
        }
    }

    /// A refresh can allocate an identical packed bitmap on a new tick.
    /// Compare its contents once and keep the new handle on a hit.
    pub(crate) fn shroud_inputs_match(
        &self,
        key: &mut cover::ShroudKey,
        state: &cover::ShroudState,
    ) -> bool {
        if key.state != *state {
            return false;
        }
        let active = self.observer.sight.as_ref().and_then(|s| s.active_arc());
        match (&mut key.sight_active, active) {
            (None, None) => {}
            (Some(a), Some(b)) if std::sync::Arc::ptr_eq(a, b) => {}
            (Some(a), Some(b)) if a.as_ref() == b.as_ref() => a.clone_from(b),
            _ => return false,
        }
        key.marks == self.shroud_marks(state.house).unwrap_or_default()
            && self
                .visible_glows(&self.view())
                .eq(key.glows.iter().copied())
    }

    /// Keep the already filtered glows and reuse the storage for the marks.
    pub(crate) fn update_shroud_inputs(
        &self,
        key: &mut cover::ShroudKey,
        state: cover::ShroudState,
        glows: Vec<Placed>,
    ) {
        key.state = state;
        key.sight_active = self
            .observer
            .sight
            .as_ref()
            .and_then(|s| s.active_arc().cloned());
        key.marks.clear();
        key.marks
            .extend_from_slice(self.shroud_marks(state.house).unwrap_or_default());
        key.glows = glows;
    }

    /// [`Session::light_alpha_of`], given `kept`, the values of a view of
    /// this view's size at world pixel `kept_origin` after `kept_covers`
    /// and `kept_glows` (design: render (#118), [`cover::alpha_moved`]).
    pub fn light_alpha_moved(
        &self,
        kept: Vec<u8>,
        kept_origin: (i32, i32),
        kept_light: (&[glasnost_render::shroud::Cover], &[Placed]),
        light: (&[glasnost_render::shroud::Cover], &[Placed]),
    ) -> Vec<u8> {
        cover::alpha_moved(
            kept,
            kept_origin,
            cover::Light {
                covers: kept_light.0,
                glows: &self.glows_of(kept_light.1),
            },
            cover::Light {
                covers: light.0,
                glows: &self.glows_of(light.1),
            },
            &self.view(),
            &self.loaded.covers,
            &ShroudQuirks::default(),
        )
    }

    /// The battlefield composed on the CPU, RGBA.
    pub fn map_rgba(&self) -> Vec<u8> {
        let covers = self.shroud_covers();
        let glows = self.light_glows();
        // spec: S-0110 claim 5 (127 before any cover or glow acts).
        let alpha = (!glows.is_empty() || !self.loaded.covers.is_default_alpha(&covers))
            .then(|| self.light_alpha_of(&covers, &glows));
        self.scene
            .compose_lit(&self.view(), &self.filter, &ComposeQuirks::default(), alpha)
            .to_rgba()
    }

    /// How many times the radar picture changed without a tick: a select
    /// group press started flashes (S-0410 claim 16) or a game was put in
    /// place. Together with the tick and `Session::watch_radar_revision`,
    /// it says when the picture may differ (design: render (#523)).
    pub fn radar_changes(&self) -> u64 {
        self.radar_changes
    }

    /// A watch picture also reflects same-tick world and perspective edits.
    pub(super) fn watch_radar_revision(&self) -> Option<(u64, u64)> {
        self.play
            .watching()
            .then(|| (self.play.game.revision(), self.watch_sight().0))
    }

    /// The radar image (S-0410), RGBA of `hud::RADAR`.
    pub fn radar_rgba(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        self.radar_rgba_into(&mut out).then_some(out)
    }

    /// Writes [`Session::radar_rgba`] into `out`, reusing its allocation;
    /// returns `false` when no radar is available.
    pub(crate) fn radar_rgba_into(&self, out: &mut Vec<u8>) -> bool {
        let Some(r) = self.radar.as_ref() else {
            return false;
        };
        let w = &self.play.game.world;
        if let (rev, Some(s)) = self.watch_sight() {
            r.watch_rgba_into(w, &s, Some((self.play.game.revision(), rev)), out);
        } else {
            r.rgba_into(w, self.play.local, out);
        }
        true
    }

    fn watch_selected_key(
        &self,
        strings_rev: u64,
        sight: Option<&crate::mapview::watch::Sight>,
    ) -> Option<observer::SelectedKey> {
        let w = &self.play.game.world;
        let &id = self.play.selection.first()?;
        let visible = sight.is_none_or(|s| s.inspect(w, id));
        let o = w.obj(id)?;
        Some(observer::SelectedKey {
            id,
            visible,
            health: o.health,
            strength: glasnost_sim::combat::damage::strength(w, id),
            owner: o.owner,
            kind: o.kind,
            type_index: o.type_index,
            strings_rev,
        })
    }

    fn build_watch_selected(&self, key: Option<observer::SelectedKey>) -> Vec<String> {
        let Some(k) = key.filter(|k| k.visible) else {
            return Vec::new();
        };
        let w = &self.play.game.world;
        let owner = k
            .owner
            .and_then(|h| w.houses.get(usize::from(h.0)))
            .map_or_else(|| "No owner".to_string(), |h| h.name.clone());
        vec![
            self.watch_name(TypeRef {
                kind: k.kind,
                index: k.type_index,
            }),
            owner,
            format!("Health {} / {}", k.health, k.strength),
        ]
    }

    fn refresh_watch_cache_ensured(&self, strings_rev: u64) {
        let w = &self.play.game.world;
        let marker = self.watch_marker();
        let (sight_rev, sight) = self.watch_sight();
        let key = observer::WatchCacheKey {
            tick: w.tick,
            ticks_run: ticks_run(w),
            house: self.active_watch_house(),
            vision: self.observer.vision,
            sight_rev,
            world_rev: self.play.game.revision(),
            strings_rev,
            radar_present: self.radar.is_some(),
            marker,
        };
        // A genuine overview can inspect objects. When a profile has
        // just expired its selection belongs to the old perspective.
        let selected_key = if key.house == self.observer.house {
            self.watch_selected_key(strings_rev, sight.as_ref())
        } else {
            None
        };
        let zoom = self.zoom_panel();
        let view_box = self.radar_view_box();
        let radar_overlays = self.build_mod_hud_radar_overlay_with(sight.as_ref());

        let mut slot = self.observer.watch_cache.borrow_mut();
        if let Some(cache) = slot.as_mut()
            && cache.key == key
        {
            cache.model.zoom = zoom;
            cache.model.view_box = view_box;
            cache.model.radar_overlays = radar_overlays;
            if let Some(profile) = cache.model.profile.as_mut() {
                profile.following = self.observer.following;
                profile.page = self.observer.page;
            }
            if cache.selected_key != selected_key {
                cache.model.selected = self.build_watch_selected(selected_key);
                cache.selected_key = selected_key;
            }
            return;
        }
        drop(slot);

        let colours = &self.house_colours;
        let (mut houses, units) = watch::roster(
            w,
            key.house,
            |h| colours.get(usize::from(h.0)).copied().unwrap_or([255; 3]),
            |h| self.observer.activity.current(h).map(|c| c.label),
        );
        if let Some(strings) = self.strings.as_ref() {
            for row in &mut houses {
                if let Some(display) = strings.find_country(&row.country) {
                    row.country = display.to_owned();
                }
            }
        }
        let model = watch::WatchModel {
            zoom,
            // spec: S-0201 F1 (900 ticks per game minute, at any speed)
            seconds: if self.play.replaying {
                (i64::from(key.ticks_run)
                    * super::recording::period_ms(&self.play.game.replay().setup)
                    / 1000) as i32
            } else {
                key.ticks_run / glasnost_sim::deathmatch::SECOND
            },
            profile: key.house.map(|h| self.watch_profile(h, units, marker)),
            houses,
            view_box,
            radar_overlays,
            selected: self.build_watch_selected(selected_key),
        };
        *self.observer.watch_cache.borrow_mut() = Some(observer::WatchCache {
            key,
            selected_key,
            model,
        });
    }

    fn with_watch_model_ensured<R>(
        &self,
        strings_rev: u64,
        f: impl FnOnce(&watch::WatchModel) -> R,
    ) -> R {
        self.refresh_watch_cache_ensured(strings_rev);
        let slot = self.observer.watch_cache.borrow();
        f(&slot.as_ref().expect("watch cache populated").model)
    }

    fn with_watch_model<R>(&self, f: impl FnOnce(&watch::WatchModel) -> R) -> R {
        let strings_rev = self.ensure_name_cache();
        self.with_watch_model_ensured(strings_rev, f)
    }

    /// The watch panel's model of a watch game ([`watch::view`]): each
    /// player house's row, the radar's view outline and what the selected
    /// object is.
    ///
    /// design: watch mode (lead request 2026-11-02, an extra not in the
    /// original): the selected object's lines are its type's name, its
    /// owner's name and its health against its strength.
    pub fn watch_model(&self) -> watch::WatchModel {
        self.with_watch_model(Clone::clone)
    }

    /// The icon frame read for type `t` (palette indices), for checks.
    pub fn icon(&self, t: TypeRef) -> Option<&IndexedImage> {
        self.icons.get(&hud::Entry::Type(t))
    }

    /// The icon frame read for superweapon type `sw`, for checks.
    pub fn sw_icon(&self, sw: u32) -> Option<&IndexedImage> {
        self.icons.get(&hud::Entry::Superweapon(sw))
    }

    /// Registers the icon frames with the painter, a fresh one: at the
    /// game's start, or when the painter is replaced for the device's atlas
    /// side ([`super::client::Client::fit_atlas`]). The palette rows kept for the
    /// cursor, the status lines and the name tips are the old painter's, so
    /// they go too
    /// (design: render (#103)).
    pub fn register_art(&mut self, painter: &mut Painter) {
        self.art_rev = self.art_rev.wrapping_add(1);
        self.cursor_row = None;
        self.status_row = None;
        self.tip_rows = [None; 2];
        self.icon_ids.clear();
        self.alt_icon_ids.clear();
        if let Some(art) = &self.sidebar_art {
            // spec: S-0411 claim 19 (every one of these images drawn with the dedicated sidebar palette)
            let row = painter.add_palette(art.palette);
            let mut ok = std::collections::BTreeSet::new();
            for (k, f) in art.files.iter().enumerate() {
                let Some(f) = f else { continue };
                for (i, img) in f.frames.iter().enumerate() {
                    if let Some(img) = img {
                        let id = sidebar_art::BUTTON_SPRITES + k as u32;
                        if painter.add_sprite(id, i as u32, img, row) {
                            ok.insert((k, i));
                        }
                    }
                }
            }
            self.buttons = sidebar_art::button_art(art, |k, i| ok.contains(&(k, i)));
        }
        if let Some(pal) = self.icon_palette.as_deref() {
            let row = painter.add_palette(*pal);
            for (next, (t, img)) in (ICON_SPRITES..).zip(&self.icons) {
                if painter.add_sprite(next, 0, img, row) {
                    self.icon_ids
                        .insert(*t, (next, img.width() as i32, img.height() as i32));
                }
            }
            for (next, (t, img)) in (ALT_ICON_SPRITES..).zip(&self.alt_icons) {
                if painter.add_sprite(next, 0, img, row) {
                    self.alt_icon_ids.insert(*t, next);
                }
            }
        }
        // Optional main cameos have their own storage. Keep the existing
        // alternate-icon choice and the original on registration failure.
        // A registered sidebar frame can have smaller cards than the pack's
        // standard canvas. Fit once here so changing window size never
        // crops the image or requires registering it again.
        let card = self.buttons.desktop_slot().card;
        // Optional HD cameos from `glasnost-hd.mix` sit underneath `glasnost-art`
        // so mods and user art packs always take precedence.
        for (id, (entry, (hd_src, scale))) in (HD_BASE_ICONS..).zip(&self.hd_base_icons) {
            let (log_w, log_h) = self
                .icon_ids
                .get(entry)
                .map(|&(_, w, h)| (w, h))
                .unwrap_or((card.0.min(60), card.1.min(48)));
            let s = i32::from(*scale).clamp(2, super::display::MAX_COMPACT_FACTOR);
            let max_cap = super::display::MAX_COMPACT_FACTOR;
            let hd_bounds = (
                (log_w * s).min(glasnost_ui::hud::CAMEO.0 * max_cap),
                (log_h * s).min(glasnost_ui::hud::CAMEO.1 * max_cap),
            );
            let hd_fitted = (hd_src.width() as i32 > hd_bounds.0
                || hd_src.height() as i32 > hd_bounds.1)
                .then(|| crate::art::fit_icon(hd_src, hd_bounds));
            let hd_img = hd_fitted.as_ref().unwrap_or(hd_src);
            if painter.add_hd_rgba_icon(id, (log_w, log_h), hd_img) {
                self.icon_ids.insert(*entry, (id, log_w, log_h));
            }
        }
        for (id, (ty, img)) in (PACK_ICONS..).zip(&self.resources.loaded.assets.modern.icons) {
            let fitted = (img.width() as i32 > card.0 || img.height() as i32 > card.1)
                .then(|| crate::art::fit_icon(img, card));
            let base = fitted.as_ref().unwrap_or(img);
            let log_w = base.width() as i32;
            let log_h = base.height() as i32;
            let registered = if let Some((hd_src, scale)) =
                self.resources.loaded.assets.modern.hd_icons.get(ty)
            {
                let s = i32::from(*scale).clamp(2, super::display::MAX_COMPACT_FACTOR);
                let max_cap = super::display::MAX_COMPACT_FACTOR;
                let hd_bounds = (
                    (log_w * s).min(glasnost_ui::hud::CAMEO.0 * max_cap),
                    (log_h * s).min(glasnost_ui::hud::CAMEO.1 * max_cap),
                );
                let hd_fitted = (hd_src.width() as i32 > hd_bounds.0
                    || hd_src.height() as i32 > hd_bounds.1)
                    .then(|| crate::art::fit_icon(hd_src, hd_bounds));
                let hd_img = hd_fitted.as_ref().unwrap_or(hd_src);
                painter.add_hd_rgba_icon(id, (log_w, log_h), hd_img)
                    || painter.add_rgba_icon(id, base)
            } else {
                painter.add_rgba_icon(id, base)
            };
            if registered {
                self.icon_ids
                    .insert(hud::Entry::Type(*ty), (id, log_w, log_h));
            } else {
                let warning =
                    format!("glasnost-art icon for {ty:?} did not fit, keeping existing art");
                log::warn!("{warning}");
                if let Some(live) = &mut self.resources.loaded.live {
                    live.notes.insert(warning);
                }
            }
        }
    }

    /// The checker reads the complete loader results once before leaving.
    /// Live draw and registration failures are separate from loader fallbacks.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn art_diagnostics(&self) -> impl Iterator<Item = crate::art::ArtDiagnostic> {
        let failures = self
            .loaded
            .live
            .iter()
            .flat_map(|live| &live.notes)
            .filter(|note| crate::art::is_warning(note))
            .map(|note| crate::art::ArtDiagnostic {
                severity: crate::art::ArtSeverity::Error,
                provider: None,
                entry: None,
                message: note.clone(),
            });
        self.loaded
            .assets
            .modern
            .diagnostics
            .iter()
            .cloned()
            .chain(failures)
    }

    /// Art can fall back at import, during icon registration or on a live
    /// draw. Keep the menu message independent of the number of frames.
    pub(super) fn art_warning(&self) -> Option<&str> {
        let mut selected: Option<&str> = None;
        let mut selected_layer: Option<&str> = None;
        for w in self
            .loaded
            .map_warnings
            .iter()
            .chain(self.loaded.live.iter().flat_map(|live| &live.notes))
        {
            if !crate::art::is_warning(w) {
                continue;
            }
            if w.starts_with(crate::art::DIRECTORY) {
                return Some(w.as_str());
            }
            let layer = w.split_once(": ").map(|(prefix, _)| prefix);
            if selected.is_none() || selected_layer != layer {
                selected = Some(w.as_str());
                selected_layer = layer;
            }
        }
        selected
    }

    fn world_point(&self, p: Point) -> (i32, i32) {
        let v = self.view();
        let q = self.map_grid().at(p);
        (v.origin.0 + q.x, v.origin.1 + q.y)
    }

    /// Starts a drawn frame's pointer picks: from here to
    /// [`Session::end_frame`] each point is picked once ([`Session::under`]).
    // design: render (#120)
    pub fn begin_frame(&mut self) {
        self.sync_actions();
        self.sync_mod_hud();
        // design: render (#138) (the frame shows the ticks whose frames were put off)
        self.draw_owed_frame();
        self.picks.clear();
        self.picking_frame = true;
    }

    /// Ends the drawn frame's pointer picks: from here on every pick is
    /// made afresh.
    // design: render (#120)
    pub fn end_frame(&mut self) {
        self.picks.clear();
        self.picking_frame = false;
    }

    /// Drops the frame's pointer picks made so far, for a scene that may
    /// have changed.
    fn forget_picks(&mut self) {
        self.picks.clear();
        self.pick_candidates = None;
    }

    /// The cell and the selectable object under a screen point of the
    /// battlefield: within a drawn frame, the frame's pick of the point
    /// (design: render (#120)).
    pub fn under(&mut self, p: Point) -> (CellXY, Option<ObjectId>) {
        // design: render (#138) (a pick reads the scene a redraw after every tick would have left)
        self.draw_owed_frame();
        let view = (
            self.centre,
            self.map_rect(),
            self.loaded.live.as_ref().map(Live::body_stamp),
            // spec: S-0214 claim 20 (only a player has the 500-object cap)
            self.play.local,
        );
        let key = Pick {
            pixel: p,
            view,
            world_rev: self.play.game.revision(),
            sight_rev: self.observer.sight_rev,
        };
        if let Some(&(_, hit)) = self.picks.iter().find(|(k, _)| *k == key) {
            return hit;
        }
        let hit = self.pick(key);
        if self.picking_frame {
            self.picks.push((key, hit));
        }
        hit
    }

    /// The hover of this drawn frame: the cell and object under the pointer
    /// for the cursor and the hover mark (S-0214 claim 35 (e)), looked up
    /// again unless [`Session::hover_held`] keeps the last one; `None` with
    /// the pointer off the battlefield view.
    fn frame_hover(&mut self) -> Option<Picked> {
        let Some(p) = self.pointer.filter(|&p| {
            self.map_rect().contains(p)
                && self.upgrade_at(p).is_none()
                && self.action_control(p).is_none()
        }) else {
            // spec: S-0214 claim 35 (e) (the cursor's object is found while the pointer is over the battlefield view)
            self.hover = None;
            return None;
        };
        // spec: S-0214 r96 claim 35 (e) (while a battlefield press of either button is held, and during an order block, the hover is not looked up again: the last lookup is kept, or none)
        if self.hover_held() {
            return self.hover;
        }
        // spec: S-0214 claim 35 (e) (otherwise found again once for every drawn frame, whether the pointer has moved or not)
        let h = self.under(p);
        self.hover = Some(h);
        Some(h)
    }

    /// Whether the hover is not looked up again now (S-0214 claim 35 (e)):
    /// a battlefield press is held, an order block is in force, or the game
    /// stands still.
    fn hover_held(&self) -> bool {
        // spec: S-0214 r96 claim 35 (e) (while a battlefield press, Terms, of either button is held the hover is not looked up again)
        let press = self.held_press().is_some();
        // spec: S-0214 r96 claim 35 (e) (during an order block, S-0201 Terms, the game makes no hover lookup in its drawn frames)
        let block = self.order_block_hides_controls();
        // spec: S-0201 Terms (*stand-still*: no drawn frame of the game; in a single-player game while the options menu is open, claim 8, or the window lacks the focus, claim 9) and claims 15 and 16 (in a network game no new battlefield frame while the menu is open or the window lacks the focus), so no frame's lookup
        let still = self.paused || !self.focused;
        press || block || still
    }

    /// The held battlefield press (S-0214 Terms, *battlefield press*):
    /// [`Session::battlefield_press`] unless the route mode took or refused
    /// the left press at the press (a refusal for kind has already ended
    /// the press).
    fn held_press(&self) -> Option<(Point, Button)> {
        // spec: S-0214 r101 Terms and claim 35 (e) (*battlefield press*: a left press that the route mode takes or refuses at the press, S-0213 claims 16b and 16d, is not one and does not stop the lookup)
        self.battlefield_press().filter(|_| {
            !self
                .route
                .pressed
                .as_ref()
                .is_some_and(|p| *p != glasnost_sim::routes::Press::Ordinary)
        })
    }

    /// Look up the hit for this frame, including an unmoved pointer.
    fn pick(&mut self, key: Pick) -> Picked {
        #[cfg(test)]
        {
            self.pick_work.0 += 1;
        }
        // spec: S-0214 claim 35 (e). The frame's lookup may answer
        // immediately only if *all* its inputs still agree. This includes
        // direct occupancy, shroud, height and cloak edits (#555).
        if self.picking_frame
            && let Some(cache) = &self.pick_candidates
            && cache.last == key
        {
            return cache.hit;
        }
        let p = key.pixel;
        let (qx, qy) = self.world_point(p);
        // spec: S-0101 F8 (the probe reads each cell's height level): the world's cells, whose levels change in play (a collapsed pier), not the map file's (#83)
        let cells = &self.play.game.world.cells.grid;
        let q = ProjectionQuirks::default();
        // spec: S-0101 claim 10 (the highest level is read only with quirks.cursor_probe_depth_180 off)
        let max_level = if q.cursor_probe_depth_180 {
            0
        } else {
            cells
                .iter()
                .map(|(_, c)| i32::from(c.level))
                .max()
                .unwrap_or(0)
        };
        let cell = cursor_cell(
            qx,
            qy,
            |x, y| {
                cells
                    .get(CellXY::new(x, y))
                    .map_or(0, |c| i32::from(c.level))
            },
            max_level,
            &q,
        );
        let cell = CellXY::new(cell.0, cell.1);
        // spec: S-0214 claim 35 (the clicked object is found among the screen candidates of the frame on screen, each tested at one point; our engine does not use the pixel drawn at the pointer or S-0102's depth rules) and F7 (points relative to the battlefield view's top-left corner)
        let pointer = self.map_grid().at(p);
        // design: perf (#555). Without watch sight, a same-tick edit
        // preserving geometry needs only fresh hit and occupancy tests.
        // Watch sight filters bodies before projection, so revealing a
        // unit can add a point even when no object moved.
        let w = &self.play.game.world;
        if self.picking_frame
            && let Some(kept) = self.pick_candidates.as_ref()
            && kept.last.view == key.view
            && kept.last.sight_rev == key.sight_rev
            && kept.tick == w.tick
            && std::ptr::eq(kept.rules.as_ref(), w.rules())
            && (kept.last.world_rev == key.world_rev
                || (self.observer.sight.is_none()
                    && kept.bodies.iter().copied().eq(pick_bodies(w))))
        {
            let hit = (cell, self.clicked_object(pointer, cell, &kept.points));
            let kept = self.pick_candidates.as_mut().expect("checked above");
            kept.last = key;
            kept.hit = hit;
            return hit;
        }
        #[cfg(test)]
        {
            self.pick_work.1 += 1;
        }
        let points = self.screen_candidates();
        let hit = (cell, self.clicked_object(pointer, cell, &points));
        if self.picking_frame {
            self.pick_candidates = Some(PickCandidates {
                last: key,
                hit,
                tick: w.tick,
                rules: w.rules_arc(),
                bodies: pick_bodies(w).collect(),
                points,
            });
        }
        hit
    }

    /// The clicked object at `pointer` (relative to the battlefield view's
    /// top-left corner) over `cell`, the cell under the cursor, among
    /// `candidates` in candidate order (S-0214 claim 35 (a) to (d)).
    fn clicked_object(
        &self,
        pointer: Point,
        cell: CellXY,
        candidates: &[(ObjectId, Point)],
    ) -> Option<ObjectId> {
        let w = &self.play.game.world;
        let sight = self.observer.sight.as_ref();
        let viewer = self.play.local.or_else(|| sight.map(|s| s.house));
        // spec: S-0214 claim 35 (d) (before any candidate is tested: a pointer not over the map, or a shrouded cell under the cursor, gives no clicked object)
        if w.cells.cell(cell).is_none()
            || viewer.is_some_and(|h| !glasnost_sim::econ::shroud::explored(w, h, cell))
            || sight.is_some_and(|s| !s.clear(w, cell))
        {
            return None;
        }
        // design: watch mode (lead request 2026-11-02, an extra not in the original): each object as its own house sees it, so its owner views it
        let owns =
            |id: ObjectId| viewer.is_none_or(|h| w.obj(id).is_some_and(|o| o.owner == Some(h)));
        // spec: S-0214 claim 35 (b) (passed over: a candidate that has left play, and a fully cloaked one the viewer neither owns nor senses, S-0516 claim 26)
        let skipped = |id: ObjectId| match w.obj(id) {
            None => true,
            Some(o) => {
                !o.on_map
                    || sight.is_some_and(|s| !s.inspect(w, id))
                    || (o.cloak.state == glasnost_sim::cloak::CloakState::Cloaked
                        && !owns(id)
                        && !glasnost_sim::cloak::senses(w, viewer, id))
            }
        };
        // spec: S-0214 claim 35 (a) (the candidate with the smallest d below the reach, the first in candidate order on a tie) and (c) (else the first occupant of the cell under the cursor on its ground, not a bridge deck: S-0209 claim 13's listing puts the one that entered last first and the buildings after every other occupant; no occupant, no object)
        let found = pointing::nearest(candidates, pointer, skipped).or_else(|| {
            w.cells
                .list(cell, glasnost_sim::world::Layer::Ground)
                .iter()
                .copied()
                .find(|&id| sight.is_none_or(|s| s.inspect(w, id)))
        })?;
        // spec: S-0214 claim 35 (d) (after (a) or (c) has chosen an object the viewer does not own: none when it cannot be found, and no other is tried; none of this for the viewer's own objects)
        (owns(found) || pointing::findable(w, found, viewer)).then_some(found)
    }

    /// Debug diagnostic: every drawn item covering the screen point `p`
    /// (see `Live::trace_point`); empty without a live game.
    pub fn trace_at(&mut self, p: Point) -> Vec<String> {
        // design: render (#138)
        self.draw_owed_frame();
        let (qx, qy) = self.world_point(p);
        let top = self.view().origin.1;
        let statics = self.loaded.built.objects.clone();
        self.with_live(|live, _, scene| live.trace_point(scene, &statics, qx, qy, top))
            .unwrap_or_default()
    }

    /// The pointer moved to screen pixel `raw`, which lies outside the
    /// window when the host reports the pointer there.
    pub fn pointer_moved(&mut self, raw: Point) {
        // spec: S-0214 claim 34 (a) (while a press is held the gesture samples the limited pointer; inside the window it is the pointer itself)
        let p = band::limited(raw, self.screen);
        self.pointer_at(p);
        // design: #438 (S-0410 claim 11 leaves radar camera input to the interface): each move while a radar drag is held centres the view on the cell under the pointer, the pointer held to the radar image's edge
        if self.radar_drag
            && !self.paused
            && let Some(cell) = self.radar_cell(p, true)
        {
            self.centre_on_cell(cell);
        }
        let mode = self.play.game.world.rules().mode;
        let m = self.map_rect();
        if let Some(d) = self.drag.as_mut() {
            d.motion_in(p, mode, m);
        }
        if let Some(r) = self.right.as_mut() {
            r.motion(p);
        }
    }

    /// The pointer is at `p`: a change of place is a movement, which hides
    /// a tip and starts its wait again (S-0111 claim 20), or over the
    /// build-icon slots shows the slot's tip at once (S-0411 claim 20).
    fn pointer_at(&mut self, p: Point) {
        if self.pointer != Some(p) {
            self.observer.parked = None;
            // spec: S-0111 claim 20 (every pointer movement, of any distance, hides a showing tip and starts the wait again; the one exception over the build-icon slots) and S-0411 claim 20 (Over the slots, no wait)
            let on_slot = self.slot_at(p).is_some();
            self.name_tip.moved(self.clock_ms, on_slot);
            self.tip_wait_until = Some(self.clock_ms + name_tip::WAIT_MS);
        }
        self.pointer = Some(p);
    }

    /// What screen pixel `p` lies on for the tips: the battlefield view, a
    /// place of the sidebar (S-0411 claims 20 to 22) or neither.
    fn tip_place(&self, p: Point) -> TipPlace {
        if self.choice_modal_open()
            || self.upgrade_at(p).is_some()
            || self.action_control(p).is_some()
            || self.mod_hud_control(p).is_some()
        {
            return TipPlace::Off;
        }
        if self.map_rect().contains(p) {
            return TipPlace::View;
        }
        if self.play.watching() {
            // design: watch mode (lead request 2026-11-02, an extra not in the original): the watch panel in the sidebar's place shows no sidebar tip
            return TipPlace::Off;
        }
        match sidebar_tip::place_at(&self.layout(), self.ui.to_ui(p)) {
            Some(place) => TipPlace::Bar(place),
            None => TipPlace::Off,
        }
    }

    /// The shown slot of the strip under screen pixel `p`, filled or empty
    /// (S-0411 Terms).
    fn slot_at(&self, p: Point) -> Option<usize> {
        match self.tip_place(p) {
            TipPlace::Bar(sidebar_tip::Place::Slot(k)) => Some(k),
            _ => None,
        }
    }

    /// The cell the radar map names under screen pixel `p` (S-0410 F3):
    /// none outside the radar image, or with `held` the pixel held to the
    /// image's edge (design: #438); none without a radar map.
    fn radar_cell(&self, p: Point, held: bool) -> Option<CellXY> {
        let l = self.layout();
        let r = self.radar.as_ref()?;
        // The radar's pixel, in the logical pixels it is drawn in.
        let u = self.ui.to_ui(p);
        let (mut x, mut y) = (u.x - l.radar.x, u.y - l.radar.y);
        if held {
            let (left, top, w, h) = r.image_rect();
            if w <= 0 || h <= 0 {
                return None;
            }
            x = x.clamp(left, left + w - 1);
            y = y.clamp(top, top + h - 1);
        }
        r.cell_at(&self.play.game.world, x, y)
    }

    /// Centres the battlefield view on `cell`, as camera input on the
    /// radar map does (S-0410 claim 11, the view jump of S-0102).
    fn centre_on_cell(&mut self, cell: CellXY) {
        self.release_camera();
        let (x, y) = glasnost_render::projection::cell_centre(cell.x, cell.y);
        self.set_centre(project_lifted(x, y, 0));
    }

    /// The pointer left the window. Our hosts keep reporting the pointer and
    /// the release outside the window (the window layer's
    /// `super::window`), so a held battlefield press of S-0214 claims 18,
    /// 26 and 27 stays held, sampling the pointer where it was last
    /// limited. Every other press ends here, as before.
    pub fn pointer_left(&mut self) {
        // spec: S-0214 claim 34 (a) and (f) (with a host that keeps reporting the pointer and the release, the press stays held: leaving the window is not an event of its own)
        if self.held_press().is_some() {
            return;
        }
        self.pointer = None;
        self.press = None;
        // design: #438 (a radar drag ends with the press)
        self.radar_drag = false;
        self.drag = None;
        self.right = None;
        self.view_button_held = false;
        // spec: S-0111 claim 20 (r40: the pointer leaving the window is not an event of its own; the last movement restarts the wait as usual, and a wait that ends with the pointer outside the window shows nothing and uses up the rest's choice)
    }

    /// The held press of S-0214 claims 18, 26 and 27: a left or right
    /// press on the battlefield view, outside the pause menu, with its
    /// press pixel and button. A press that begins during an order block is
    /// never one: [`Session::pointer_down`] refuses it (r104 claim 35 (e)).
    fn battlefield_press(&self) -> Option<(Point, Button)> {
        self.press.filter(|&(start, b)| {
            !self.paused
                && matches!(b, Button::Left | Button::Right)
                && self.hud_at(start) == Some(HudHit::Map)
        })
    }

    /// Losing focus or switching between the game and Options ends every
    /// held press. A release must never activate the replacing control.
    pub fn abandon_press(&mut self) {
        // design: #438 (the focus going ends a radar drag, and its later release does nothing)
        self.radar_drag = false;
        // spec: S-0214 claim 34 (f) (with either host, the window losing the input focus while a press is held abandons it, as in (e); the next press starts afresh)
        self.press = None;
        self.upgrade_press = None;
        self.actions.press = None;
        self.mod_hud.press = None;
        self.observer.pressed = None;
        self.observer.touched = None;
        self.drag = None;
        self.right = None;
        self.view_button_held = false;
        self.route.pressed = None;
        self.press_image = None;
        self.compact.hold_progress = None;
    }

    /// An order block began in the last tick (S-0201 Terms): a held
    /// battlefield press is abandoned as in S-0214 claim 34 (e), so an
    /// active band box disappears, a scroll drag stops, and the later
    /// release gives nothing. A button still down when the block ends holds
    /// no press, so the hover is looked up again from the block's end.
    fn abandon_at_block(&mut self) {
        // spec: S-0214 r101 claim 35 (e) (when the block begins, a battlefield press that is held is abandoned as in claim 34 (e): an active band box disappears, a scroll drag stops, no box, click, right click or order results, and the later release gives none) and Terms (*battlefield press*: held until an order block begins)
        // spec: S-0214 r104 claim 35 (e) and Terms (a press that begins while a block is in force is no battlefield press, so none is held here: `pointer_down` refuses it)
        if self.held_press().is_some() {
            self.press = None;
            self.drag = None;
            self.right = None;
            self.press_image = None;
            self.route.pressed = None;
            // Seam: S-0111 claim 20 as it stands ends the tip's button block at the release, so `view_button_held` stays; S-0214 r101 *Changes for other specs* proposes that the block end here too.
        }
    }

    /// The middle button went down or up: it does nothing in the game but
    /// hide the name tip and stop its wait (S-0111 claim 20).
    pub fn middle_button(&mut self, p: Point) {
        self.pointer_at(p);
        // spec: S-0111 claim 20 (pressing or releasing the middle mouse button hides the tip and stops the wait)
        self.name_tip.button();
    }

    /// A mouse-wheel event, anywhere over the game (S-0411 claim 18).
    pub fn wheel(&mut self, delta: i32) {
        if self.paused || self.choice_modal_open() {
            return;
        }
        if self.mod_hud_wheel(delta) {
            return;
        }
        if self.play.watching() {
            if delta != 0
                && let Some(p) = self.pointer.filter(|p| self.on_map(*p))
            {
                let action = if delta > 0 {
                    watch::Action::ZoomIn
                } else {
                    watch::Action::ZoomOut
                };
                self.watch_action(action, Some(p));
            }
            return;
        }
        if self.action_wheel(delta) {
            return;
        }
        let l = self.layout();
        self.play.wheel_icons_cols(delta, l.rows(), l.cols);
    }

    /// The sidebar target under a screen pixel.
    fn hud_at(&self, p: Point) -> Option<HudHit> {
        self.targets.hit(self.ui.to_ui(p))
    }

    /// The action visible on this frame, including an inert panel area.
    pub(super) fn upgrade_at(&self, p: Point) -> Option<UpgradeAction> {
        if self.paused || self.play.game.world.upgrades.is_none() {
            return None;
        }
        match self.hud_at(p) {
            Some(HudHit::Upgrade(action)) => Some(action),
            _ => None,
        }
    }

    /// A button went down.
    pub fn pointer_down(&mut self, b: Button, p: Point) {
        // design: watch mode. A radar drag can move the camera on the
        // press itself, before the release checks the original target.
        if !self.focused && self.play.watching() {
            return;
        }
        self.pointer_at(p);
        // spec: S-0111 claim 20 (pressing the left or right mouse button hides the tip and stops the wait)
        self.name_tip.button();
        self.press = Some((p, b));
        if !self.paused && self.choice_modal_open() {
            self.mod_hud.press = self.mod_hud_press_at(p);
            self.mod_hud.choice_focus.shown = false;
            self.hud_focus.shown = false;
            self.pause_focus.shown = false;
            self.upgrade_press = None;
            self.actions.press = None;
            self.actions.focused = false;
            self.observer.pressed = None;
            self.radar_drag = false;
            self.view_button_held = false;
            self.drag = None;
            self.right = None;
            self.route.pressed = None;
            self.press_image = None;
            return;
        }
        self.upgrade_press = self.upgrade_at(p);
        self.actions.press = self.action_press_at(p);
        self.actions.focused = self.action_control(p).is_some();
        self.mod_hud.press = self.mod_hud_press_at(p);
        let hit = self.hud_at(p);
        if self.play.watching() {
            self.observer.pressed = self.watch_press_target(p, self.mods);
        }
        // The pointer takes over from the keyboard.
        self.hud_focus.shown = false;
        self.pause_focus.shown = false;
        // design: #438 (S-0410 claim 11 leaves radar camera input to the interface): a left press inside the radar image starts a radar drag and centres the view on its cell at once; with a radar-aimed superweapon armed (claim 12's offers) the press waits for its release, a click
        self.radar_drag = false;
        if b == Button::Left
            && !self.paused
            && hit == Some(HudHit::Radar)
            && self.play.radar_aims().is_none()
            && let Some(cell) = self.radar_cell(p, false)
        {
            self.radar_drag = true;
            self.centre_on_cell(cell);
        }
        let on_map = hit == Some(HudHit::Map);
        // spec: S-0111 claim 20 (Blocked: a left or right button pressed over the battlefield view is held; a held middle button does not block; r49: in the route mode a held right button blocks as outside it)
        self.view_button_held = on_map && matches!(b, Button::Left | Button::Right);
        if on_map {
            self.aim = None;
        }
        // spec: S-0214 r104 claim 35 (e) (a left or right press that begins on the battlefield view while an order block is in force is refused with the rest of the block's input: it is not a battlefield press, Terms, even once the block has ended, so it holds no hover, starts no band box or scroll drag, and its release gives no box, click, right click or order)
        // spec: S-0214 r104 claim 35 (e) (such a press does not block the name tip as a held battlefield press does; during the block the block itself blocks it, S-0111 claim 20)
        if on_map
            && !self.paused
            && matches!(b, Button::Left | Button::Right)
            && self.order_block_hides_controls()
        {
            self.press = None;
            self.view_button_held = false;
            self.drag = None;
            self.right = None;
            self.route.pressed = None;
            self.press_image = None;
            return;
        }
        if on_map && b == Button::Left && !self.paused {
            self.release_camera();
        }
        // spec: S-0214 claim 18 (a left-button press in the battlefield can start a selection drag when sell, repair, power, building-placement and superweapon targeting modes are off)
        self.drag = (b == Button::Left
            && !self.paused
            && self.play.tool == Tool::Select
            && on_map
            && self.actions.panel.aiming.is_none())
        .then(|| band::Drag::armed(p));
        // spec: S-0214 claim 27 (an accepted right-button press in the battlefield anchors a possible scroll drag at that pixel)
        self.right =
            (b == Button::Right && !self.paused && on_map).then(|| band::RightDrag::armed(p));
        self.route.pressed = None;
        // spec: S-0213 claim 16d, When the tests are made (revision 84, Q-2193: only left-button presses are tested; a right press or right click is never tested for kind, whatever is selected, and acts as claim 16h gives) and claim 16h (a right click while the key is held acts as outside route mode)
        if self.route.held && b == Button::Left && !self.paused && on_map && !self.route_press(p) {
            // spec: S-0111 r49 claim 20 (Blocked, Q-2736 answered: in the route mode a held left button does not block the tip when its press was refused at the press, for kind, S-0213 claim 16d, or by the point-click test, S-0213 claim 16b, or took a point, a join or a loop close, S-0213 claim 16b, or with no object selected took an own point that the click selects, S-0213 claims 16b and 16e; a press that is an ordinary click blocks it, and every block ends at the release)
            self.view_button_held = false;
        }
        self.press_image = match self.held_press() {
            // spec: S-0214 r101 claim 35 (e) (while a left battlefield press is held, the cursor shows the image that the press's own resolution at its pixel, claim 26, gave it)
            Some((start, Button::Left)) => Some(self.choice_at(start)),
            // spec: S-0214 r101 claim 35 (e) (before its scroll drag a right press chooses no image of its own: the cursor keeps the image that the last lookup before the press gave)
            // design: render (S-0214 r101 claim 35 (e)) with no lookup made yet in the game, the press pixel's image
            Some((start, _)) => Some(match self.lookup_image {
                Some(image) => image,
                None => self.choice_at(start),
            }),
            None => None,
        };
    }

    /// The cursor image of this frame's hover (S-0214 claims 21 and 35
    /// (e)): `None` for the system pointer, also with the pointer off the
    /// battlefield view.
    fn hover_choice(&mut self) -> Option<cursor::Choice> {
        let (cell, object) = self.frame_hover()?;
        self.offer_choice(cell, object)
    }

    /// The cursor image of the resolution at screen pixel `p` (S-0214
    /// claims 21, 26 and 35): `None` for the system pointer.
    fn choice_at(&mut self, p: Point) -> Option<cursor::Choice> {
        let (cell, object) = self.under(p);
        self.offer_choice(cell, object)
    }

    /// The cursor image table C gives the offer for `object` over `cell`
    /// (S-0214 claim 21): `None` for the system pointer.
    fn offer_choice(&mut self, cell: CellXY, object: Option<ObjectId>) -> Option<cursor::Choice> {
        let (offer, shrouded) = self.offer_on(cell, object)?;
        let retain = self
            .play
            .game
            .world
            .rules()
            .quirks
            .damaging_entry_cursor_retained;
        Some(cursor::table_c(offer, shrouded, retain))
    }

    /// A route-mode left press on the battlefield (S-0213 claims 16b, 16d
    /// and 16h): claim 16d's kind test first, then what the press does with
    /// the points whose click areas hold the cursor. Returns whether the
    /// press is an ordinary click (S-0111 claim 20 then holds the name tip
    /// back while the button is held).
    fn route_press(&mut self, p: Point) -> bool {
        let Some(local) = self.play.local else {
            // design: watch mode (lead request 2026-11-02, an extra not in the original): no route is laid where no house is played, and the press is an ordinary click
            return true;
        };
        let under = self.points_under(p);
        let w = &self.play.game.world;
        let sel = self.play.selection.clone();
        if let Some(m) = glasnost_sim::routes::press_kind_refusal(w, local, &sel, &under) {
            // spec: S-0213 claim 16d, When the tests are made (the kind test is made when the button is pressed, whatever the click would do; a refused press ends the click: the selection is kept, and no order, point or band box follows)
            self.press = None;
            self.drag = None;
            self.route_refused(m);
            return false;
        }
        let press = glasnost_sim::routes::press(w, local, &sel, &under);
        let ordinary = press == glasnost_sim::routes::Press::Ordinary;
        if !ordinary {
            // spec: S-0213 claim 16h (a press that takes a point does that and nothing else) and claim 16b (a press refused with the invalid-point message gives no order)
            self.drag = None;
        }
        self.route.pressed = Some(press);
        ordinary
    }

    /// The route points of any house whose click areas hold screen pixel
    /// `p` (S-0213 claim 16b, *Click areas*), in point order.
    fn points_under(&self, p: Point) -> Vec<u32> {
        let (qx, qy) = self.world_point(p);
        let w = &self.play.game.world;
        w.routes
            .points
            .iter()
            .filter(|(_, pt)| {
                let (sx, sy) = place_screen(w, pt);
                glasnost_sim::routes::in_click_area(qx - sx, qy - sy)
            })
            .map(|(&n, _)| n)
            .collect()
    }

    /// The window pixel at the screen position of route point `n`'s place
    /// (S-0213 claim 16b, *Click areas*).
    pub fn route_point_screen(&self, n: u32) -> Option<Point> {
        let w = &self.play.game.world;
        let (sx, sy) = place_screen(w, w.routes.points.get(&n)?);
        let v = self.view();
        let m = self.map_rect();
        Some(Point::new(sx - v.origin.0 + m.x, sy - v.origin.1 + m.y))
    }

    /// The point a route-mode press at the pointer would take, for its
    /// highlight (S-0213 claim 16b).
    fn route_hover(&self) -> Option<u32> {
        let p = self.pointer.filter(|&p| self.map_rect().contains(p))?;
        let local = self.play.local?;
        let under = self.points_under(p);
        glasnost_sim::routes::highlighted(
            &self.play.game.world,
            local,
            &self.play.selection,
            &under,
        )
    }

    /// A button went up at screen pixel `raw`: a click or the end of a
    /// drag. `raw` lies outside the window when the host reports the
    /// release there (S-0214 claim 34).
    pub fn pointer_up(&mut self, b: Button, raw: Point, mods: Modifiers) -> SessionEvent {
        let outside = band::outside(raw, self.screen);
        // spec: S-0214 claim 34 (a) (the release outside the window ends the press as a release inside would; every rule but the release click's pixel reads the limited pointer)
        let p = band::limited(raw, self.screen);
        self.pointer_at(p);
        if outside {
            // The pointer is no longer over the window.
            self.pointer = None;
        }
        // spec: S-0111 claim 20 (releasing the left or right mouse button hides the tip and stops the wait)
        self.name_tip.button();
        self.view_button_held = false;
        let drag = self.drag.take();
        let right = self.right.take();
        // design: #438 (any release ends a radar drag)
        let radar_drag = std::mem::take(&mut self.radar_drag);
        let Some((start, pb)) = self.press.take() else {
            return SessionEvent::None;
        };
        if pb != b {
            return SessionEvent::None;
        }
        if !self.paused
            && self.release_mod_hud(start, p, b, outside, right.is_some_and(|r| r.scrolling))
        {
            self.route.pressed = None;
            return SessionEvent::None;
        }
        if self.play.watching() {
            // Options acts on the release position. Gameplay dispatches
            // from the press position, including drags off the map.
            let at = if self.paused { p } else { start };
            let Some(target) = self.observer.pressed.take() else {
                return SessionEvent::None;
            };
            if self.watch_press_target(at, mods) != Some(target) {
                return SessionEvent::None;
            }
        }
        if self.paused {
            return match self.pause_targets.hit(self.ui.to_ui(p)) {
                Some(hit) => self.pause_hit(hit),
                None => SessionEvent::None,
            };
        }
        if self.release_action(start, p, b, outside, right.is_some_and(|r| r.scrolling)) {
            self.route.pressed = None;
            return SessionEvent::None;
        }
        let hit = self.hud_at(start);
        // A held pointer must not buy a newly affordable offer or click
        // through a panel which appeared or disappeared under it.
        let original = self.upgrade_press.take();
        if original.is_some()
            || matches!(hit, Some(HudHit::Upgrade(_)))
            || self.upgrade_at(p).is_some()
        {
            if let Some(action) = original
                && !outside
                && hit == Some(HudHit::Upgrade(action))
                && self.upgrade_at(p) == original
            {
                self.hud_hit(HudHit::Upgrade(action), b, mods);
            }
            self.route.pressed = None;
            return SessionEvent::None;
        }
        let dragged = drag.is_some_and(|d| d.active) && b == Button::Left;
        let scrolled = right.is_some_and(|r| r.scrolling) && b == Button::Right;
        let pressed = self.route.pressed.take();
        // Keep clicks on the strip (including its blank span) out of
        // battlefield targeting, even at the boundary between the two.
        let over_bar = !outside && self.layout().command_bar.contains(self.ui.to_ui(p));
        if hit == Some(HudHit::Map) && !dragged && over_bar {
            return SessionEvent::None;
        }
        let click_mods = self.play.click_modifiers(mods);
        if let Some(press) = pressed
            && self.route.held
            && b == Button::Left
            && !dragged
            && hit == Some(HudHit::Map)
            && self.route_release(press, p, click_mods)
        {
            // spec: S-0214 claim 5. This click bypasses Play::click_map.
            self.play.attack_move_armed = false;
            self.route_selection_changed();
            return SessionEvent::None;
        }
        // spec: S-0213 claim 16h (a right click made while the key is held and no object is selected clears the point selection, only when its release is less than 4 screen pixels from its press on each axis)
        let short = (p.x - start.x).abs() < ROUTE_RIGHT_CLICK_BOUND
            && (p.y - start.y).abs() < ROUTE_RIGHT_CLICK_BOUND;
        if b == Button::Right
            && !scrolled
            && self.route.held
            && self.play.selection.is_empty()
            && short
            && hit == Some(HudHit::Map)
        {
            self.route.point = None;
        }
        match hit {
            // spec: S-0214 claim 27 (a scroll drag's release neither clears the selection, nor cancels a targeting mode, nor gives an order)
            // spec: S-0411 claim 10 (a classified right drag and release keep placement mode and the ready item: no cancellation, no refund)
            Some(HudHit::Map) if scrolled => {}
            Some(HudHit::Map) if dragged && self.play.tool == Tool::Select => {
                let end = match drag {
                    // spec: S-0214 claim 34 (b) (released outside the window, the box is applied with the rectangle from the press pixel to the endpoint as last updated before the release)
                    Some(d) if outside => d.end,
                    _ => band::limit(p, self.map_rect()),
                };
                let inside = self.box_candidates(start, end);
                let click = if self.type_select.held {
                    // spec: S-0214 claims 29 and 32 (a held drag expands the types of every in-box candidate, of any house and kind, in first in-box encounter order, each type in the pool's order, matching objects outside the box included; it reads the reach the last tap left and does not change it) and S-0701 claim 17 (silent)
                    let pool = self.type_pool(self.type_select.reach == Reach::Map);
                    self.play.type_drag(&inside, &pool, mods.force_select)
                } else {
                    self.play.select_box(&inside, mods.force_select)
                };
                // spec: S-0214 claim 19 (an unmodified box without a live candidate continues as the ordinary release click at the final pixel)
                if click && !over_bar {
                    // spec: S-0214 claim 34 (b) (outside the window, that click resolves as claim 34 (c) gives)
                    let at = if outside {
                        self.release_outside(b, raw)
                    } else {
                        Some(self.under(end))
                    };
                    if let Some((cell, object)) = at {
                        self.play.click_map(b, object, cell, mods);
                        self.show_markers();
                    }
                }
            }
            Some(HudHit::Map) if !dragged => {
                let at = if outside {
                    self.release_outside(b, raw)
                } else {
                    Some(self.under(p))
                };
                let Some((cell, object)) = at else {
                    self.route_selection_changed();
                    return SessionEvent::None;
                };
                match self.type_select_click(b, object, cell, click_mods) {
                    Some((t, held)) => {
                        // spec: S-0214 claim 5 (this click was handled here)
                        self.play.attack_move_armed = false;
                        // spec: S-0214 claims 12 and 32 (with the role held, select and toggle select act on the clicked object's type as a whole within the reach the last tap left; silent, and the reach is not changed)
                        let pool = self.type_pool(self.type_select.reach == Reach::Map);
                        match held {
                            HeldClick::Select => {
                                // spec: S-0214 claim 32 (select clears the selection, then adds every own object of exactly the clicked object's type that can be selected within the reach; the clicked object joins only if it is own)
                                self.play.clear_selection();
                                self.play.expand_types(&[t], &pool, false);
                            }
                            HeldClick::Add => {
                                // spec: S-0214 claim 32 (toggle select on an unselected object makes the same additions and keeps the selection)
                                self.play.expand_types(&[t], &pool, false);
                            }
                            HeldClick::Remove => {
                                // spec: S-0214 claim 32 (toggle select on a selected object removes every selected own object of that type within the reach; with reach screen, selected ones off the screen stay)
                                self.play.expand_types(&[t], &pool, true);
                            }
                        }
                    }
                    None => self.play.click_map(b, object, cell, mods),
                }
                self.show_markers();
            }
            // design: #438 (the release ends a radar drag and gives no click of its own)
            Some(HudHit::Radar) if radar_drag => {}
            Some(HudHit::Radar) if b == Button::Left => {
                if let Some(cell) = self.radar_cell(p, false)
                    && !self.play.click_radar(cell)
                {
                    self.centre_on_cell(cell);
                }
            }
            // spec: S-0411 claim 18 (a page button acts on release over the button after a press there)
            Some(HudHit::Scroll(d)) if self.hud_at(p) == Some(HudHit::Scroll(d)) => {
                self.hud_hit(HudHit::Scroll(d), b, mods);
            }
            Some(hit @ HudHit::Watch(_))
                if !outside && mods == Modifiers::default() && self.hud_at(p) == Some(hit) =>
            {
                self.hud_hit(hit, b, mods)
            }
            Some(hit @ (HudHit::Overdrive(_) | HudHit::Touch(_)))
                if self.hud_at(p) == Some(hit) =>
            {
                self.hud_hit(hit, b, mods)
            }
            Some(hit @ HudHit::Command(_)) if !outside && self.hud_at(p) == Some(hit) => {
                self.hud_hit(hit, b, mods)
            }
            Some(hit @ (HudHit::Tab(_) | HudHit::Cameo(_) | HudHit::Mode(_) | HudHit::Options)) => {
                self.hud_hit(hit, b, mods)
            }
            _ => {}
        }
        self.route_selection_changed();
        SessionEvent::None
    }

    /// The cell and object a battlefield click of button `b` released at
    /// screen pixel `raw` outside the window acts on, `None` for no click
    /// (S-0214 claim 34 (c) and (d)).
    fn release_outside(&mut self, b: Button, raw: Point) -> Option<(CellXY, Option<ObjectId>)> {
        if b == Button::Right {
            // spec: S-0214 claim 34 (d) (a right release outside the window without a scroll drag is the right click of claims 26 and 28, whatever the release pixel)
            return Some((self.under(raw).0, None));
        }
        let origin_cell = self
            .play
            .game
            .world
            .rules()
            .quirks
            .offview_release_origin_cell;
        // spec: S-0214 claim 34 (c) (released outside the window, the click resolves at the release pixel, not at the limited pointer, with no object under it)
        match band::release_outside(raw, self.map_rect(), origin_cell) {
            band::OffView::Projected => Some((self.under(raw).0, None)),
            band::OffView::OriginCell => Some((CellXY::new(0, 0), None)),
            band::OffView::Nothing => None,
        }
    }

    /// Any selection of an object clears the point selection (S-0213
    /// claims 16e and 16h).
    fn route_selection_changed(&mut self) {
        // spec: S-0213 claim 16e, The delete key (any selection of an object, by any means, clears the point selection) and claim 16h (while any object is selected, no point is selected)
        if !self.play.selection.is_empty() {
            self.route.point = None;
        }
    }

    /// The clicked object of a left click whose action is *select* or
    /// *toggle select* while the type-select role is held, and what the
    /// held click does (S-0214 claims 12 and 32).
    fn type_select_click(
        &self,
        b: Button,
        object: Option<ObjectId>,
        cell: CellXY,
        mods: Modifiers,
    ) -> Option<(ObjectId, HeldClick)> {
        if b != Button::Left || !self.type_select.held || self.play.tool != Tool::Select {
            return None;
        }
        let on = self.play.target(object, cell);
        let ClickOn::Object(t) = on else {
            return None;
        };
        // design: watch mode (lead request 2026-11-02, an extra not in the original): the type-select role selects nothing more where no house is played
        let local = self.play.local?;
        let w = &self.play.game.world;
        let sel = &self.play.selection;
        // spec: S-0214 claim 12 (toggle select acts only when the first selected object is the acting house's own, and otherwise acts as select)
        let first_own = sel
            .first()
            .is_some_and(|&f| w.obj(f).is_some_and(|o| o.owner == Some(local)));
        match targeting::cursor(w, local, sel, on, mods) {
            targeting::Action::Select => Some((t, HeldClick::Select)),
            targeting::Action::ToggleSelect if !first_own => Some((t, HeldClick::Select)),
            targeting::Action::ToggleSelect if sel.contains(&t) => Some((t, HeldClick::Remove)),
            targeting::Action::ToggleSelect => Some((t, HeldClick::Add)),
            _ => None,
        }
    }

    fn buy_upgrade(&mut self, effect: glasnost_sim::upgrades::Effect) {
        let Some(h) = self.play.local else { return };
        if self.upgrade_panel.in_flight.is_some()
            || !glasnost_sim::upgrades::can_buy(self.play.world(), h, effect)
        {
            return;
        }
        let given = self
            .play
            .issue(vec![glasnost_sim::orders::Order::BuyUpgrade(effect)]);
        if given != 0 && self.play.outbox.is_some() {
            self.upgrade_panel.in_flight = Some(effect);
        }
    }

    /// A sidebar control pressed with button `b` (a click, or the
    /// keyboard's press of the focused control).
    fn hud_hit(&mut self, hit: HudHit, b: Button, mods: Modifiers) {
        let shift = mods.force_select;
        if self.play.watching() && hit != HudHit::Options {
            if b == Button::Left && !shift && self.mods == Modifiers::default() {
                match hit {
                    HudHit::ModHud(control) => self.mod_hud_hit(control),
                    HudHit::Watch(action) => self.watch_action(action, None),
                    HudHit::Touch(hud::TouchAction::ToggleDrawer) => {
                        self.compact.toggle_drawer(self.ui.ui);
                    }
                    HudHit::Touch(hud::TouchAction::WatchOverflow) => {
                        // Return to the player overview if a single profile was open,
                        // open the sheet, and scroll directly to hidden players 5–8.
                        self.watch_action(watch::Action::Overview, None);
                        self.compact.drawer_open = true;
                        self.watch_scroll = 4 * (48 + 6);
                    }
                    HudHit::Touch(hud::TouchAction::ToggleRadar) => {
                        self.compact.radar_open = !self.compact.radar_open;
                    }
                    _ => {}
                }
            }
            return;
        }
        if !matches!(hit, HudHit::ModAction(_))
            && self.cancel_action()
            && hit == HudHit::Touch(hud::TouchAction::Cancel)
        {
            return;
        }
        match hit {
            HudHit::ModHud(control) => {
                if b == Button::Left {
                    self.mod_hud_hit(control);
                }
            }
            HudHit::ModAction(control) => {
                if b == Button::Left {
                    self.action_hit(control);
                }
            }
            HudHit::Command(cmd) => self.command(cmd, b, mods),
            HudHit::Upgrade(action) => {
                let Some(h) = self.play.local else { return };
                let w = &self.play.game.world;
                if b != Button::Left
                    || !self.orders_live
                    || self.paused
                    || self.resigned
                    || self.play.replaying
                    || !glasnost_sim::upgrades::active_for(w, h)
                {
                    return;
                }
                match action {
                    UpgradeAction::Toggle => {
                        self.upgrade_panel.open = !self.upgrade_panel.open;
                        if self.upgrade_panel.open {
                            self.mod_hud.panel.compact_sheet_open = false;
                            self.mod_hud.changed();
                        }
                    }
                    UpgradeAction::Buy(effect) if self.upgrade_panel.open => {
                        self.buy_upgrade(effect)
                    }
                    _ => {}
                }
            }
            HudHit::Overdrive(boost) => {
                if b == Button::Left {
                    self.play
                        .issue(vec![glasnost_sim::orders::Order::Overdrive(boost)]);
                }
            }
            HudHit::Tab(i) => {
                if self.compact.use_compact(self.ui.ui)
                    && glasnost_ui::geom::is_portrait(self.ui.ui)
                    && !self.play.watching()
                {
                    if self.compact.drawer_open && self.play.shown_tab() == i {
                        self.compact.drawer_open = false;
                    } else {
                        self.compact.drawer_open = true;
                        self.play.tab_click(i);
                    }
                } else {
                    self.play.tab_click(i);
                }
            }
            HudHit::Cameo(n) => {
                let before = self.play.tool;
                self.play.cameo_click(n, b, shift);
                if self.compact.use_compact(self.ui.ui) && self.play.tool != Tool::Select {
                    if glasnost_ui::geom::is_portrait(self.ui.ui) {
                        self.compact.drawer_open = false;
                    }
                    self.compact.box_select = false;
                }
                if self.compact.touch_ui && self.tool_aims() && self.play.tool != before {
                    self.aim = Some(self.aim_safe_centre_cell());
                }
            }
            HudHit::Scroll(d) => {
                let l = self.layout();
                self.play.scroll_icons_cols(d, l.rows(), l.cols);
            }
            HudHit::Mode(m) => {
                self.play.mode_click(m);
                if self.compact.use_compact(self.ui.ui) && self.play.tool != Tool::Select {
                    if glasnost_ui::geom::is_portrait(self.ui.ui) {
                        self.compact.drawer_open = false;
                    }
                    self.compact.box_select = false;
                }
            }
            HudHit::Options => {
                self.open_options();
            }
            HudHit::Touch(act) if b == Button::Left => match act {
                hud::TouchAction::Panel => {}
                hud::TouchAction::ToggleDrawer => {
                    self.compact.toggle_drawer(self.ui.ui);
                }
                hud::TouchAction::ToggleRadar => {
                    self.compact.radar_open = !self.compact.radar_open;
                }
                hud::TouchAction::ToggleBoxSelect => {
                    self.compact.box_select = !self.compact.box_select;
                }
                hud::TouchAction::Confirm => {
                    self.confirm_aim();
                }
                hud::TouchAction::Cancel => {
                    self.compact.box_select = false;
                    self.compact.more_open = false;
                    self.compact.group_assign = false;
                    self.aim = None;
                    if self.play.tool != Tool::Select {
                        self.play.tool = Tool::Select;
                    } else {
                        self.play.clear_selection();
                    }
                }
                hud::TouchAction::Deploy => self.key(KeyCommand::Deploy),
                hud::TouchAction::Stop => self.key(KeyCommand::Stop),
                hud::TouchAction::Guard => self.key(KeyCommand::Guard),
                hud::TouchAction::Scatter => self.key(KeyCommand::Scatter),
                hud::TouchAction::SelectType => self.type_select_tap(),
                hud::TouchAction::ToggleMore => {
                    self.compact.more_open = !self.compact.more_open;
                    if !self.compact.more_open {
                        self.compact.group_assign = false;
                    }
                }
                hud::TouchAction::ToggleGroupSet => {
                    self.compact.group_assign = !self.compact.group_assign;
                }
                hud::TouchAction::Group(g) => {
                    let cmd = if self.compact.group_assign {
                        self.compact.group_assign = false;
                        GroupCommand::Make
                    } else {
                        GroupCommand::Select
                    };
                    self.group_key(usize::from(g), cmd);
                }
                hud::TouchAction::OpenChat => {
                    self.open_chat_requested = true;
                }
                hud::TouchAction::WatchOverflow => {}
            },
            HudHit::Touch(_) | HudHit::Map | HudHit::Radar | HudHit::Watch(_) => {}
        }
    }

    /// An options-menu control pressed (a click or the keyboard).
    fn pause_hit(&mut self, hit: PauseHit) -> SessionEvent {
        match hit {
            PauseHit::Files => SessionEvent::Files,
            PauseHit::Resume => {
                self.close_options();
                SessionEvent::None
            }
            // spec: S-0201 claim 17 (no speed control once the local house is defeated, in a network game)
            PauseHit::Speed(_) if !self.speed_offered() => SessionEvent::None,
            PauseHit::Speed(d) => {
                // spec: S-0201 claims 8 and 17 (the options menu's speed control; the change is sent when the menu closes)
                self.menu_speed = Some(hud::step_speed(self.menu_speed(), d));
                SessionEvent::None
            }
            hit @ (PauseHit::Surrender | PauseHit::SurrenderLeave)
                if !self.leave_choices().contains(&hit) =>
            {
                SessionEvent::None
            }
            PauseHit::Surrender => {
                // spec: S-0201 claim 15 (in a network game, after resigning through the menu it does not open again until the house is defeated; the choice that keeps the player watching)
                self.resigned = true;
                self.close_options();
                self.play.surrender();
                SessionEvent::None
            }
            PauseHit::SurrenderLeave => {
                // spec: S-0201 claim 15 (the choice that sends the surrender order and then leaves the game)
                // design: the client leaves once the lockstep has carried its own surrender order out, so that every peer applies the surrender at once rather than at the drop's grace period
                self.resigned = true;
                self.leave_after_surrender = true;
                self.close_options();
                self.play.surrender();
                SessionEvent::None
            }
            PauseHit::Settings if !self.network => SessionEvent::Settings,
            PauseHit::Settings => SessionEvent::None,
            PauseHit::Leave => SessionEvent::Leave,
        }
    }

    /// A keyboard step on the open options menu (our own keys, M8 step
    /// C3).
    pub fn pause_key(&mut self, n: Nav) -> SessionEvent {
        match self.pause_focus.nav(&self.pause_targets, n) {
            Some(hit) => self.pause_hit(hit),
            None => SessionEvent::None,
        }
    }

    /// Whether the keyboard cell aims a placement or a superweapon now.
    pub fn aiming(&self) -> bool {
        self.aim.is_some() && matches!(self.play.tool, Tool::Place(_) | Tool::Superweapon { .. })
    }

    /// Whether the tool places a building or aims a superweapon, so that
    /// the keyboard cell can aim it.
    pub fn tool_aims(&self) -> bool {
        !self.paused && matches!(self.play.tool, Tool::Place(_) | Tool::Superweapon { .. })
    }

    /// The cell under the battlefield's centre.
    fn centre_cell(&mut self) -> CellXY {
        let c = self.map_rect().centre();
        self.under(c).0
    }

    /// Our own keyboard play of the sidebar and keyboard aiming (M8 step
    /// C3). Every press goes through the same paths as the pointer's
    /// clicks, so orders reach the replay alike.
    pub fn sidebar_key(&mut self, k: SideKey) {
        if self.paused || self.choice_modal_open() {
            return;
        }
        self.actions.focused = false;
        if !self.aiming() {
            self.aim = None;
        }
        match k {
            SideKey::Step(forward) => self.sidebar_step(forward),
            SideKey::Press { .. } | SideKey::Place if self.aiming() => {
                self.confirm_aim();
            }
            SideKey::Place => {}
            SideKey::Press { shift } => {
                if let Some(hit) = self.hud_focus.nav(&self.targets, Nav::Activate) {
                    let before = self.play.tool;
                    self.hud_hit(
                        hit,
                        Button::Left,
                        Modifiers {
                            force_select: shift,
                            ..self.mods
                        },
                    );
                    // A placement or an aim started from the keyboard aims
                    // with the keyboard cell.
                    let aims = matches!(self.play.tool, Tool::Place(_) | Tool::Superweapon { .. });
                    if aims && self.play.tool != before {
                        self.aim = Some(self.centre_cell());
                    }
                }
            }
            SideKey::Back if self.aiming() => {
                let cell = self.aim.take().expect("aiming");
                self.play
                    .click_map(Button::Right, None, cell, Modifiers::default());
            }
            SideKey::Back => {
                if let Some(hit @ HudHit::Cameo(_)) = self.hud_focus.target(&self.targets) {
                    self.hud_hit(hit, Button::Right, Modifiers::default());
                }
            }
            SideKey::Tab(d) => self.sidebar_tab(d),
            SideKey::Cell(dx, dy) => {
                if !matches!(self.play.tool, Tool::Place(_) | Tool::Superweapon { .. }) {
                    return;
                }
                let c = match self.aim {
                    Some(c) => c,
                    None => self.centre_cell(),
                };
                let to = aim_step(c, dx, dy);
                self.aim = Some(to);
                self.keep_in_view(to);
            }
        }
    }

    /// Moves the sidebar focus; past the last or first shown icon the grid
    /// moves one row, silently, as the wheel does (S-0411 claim 18).
    fn sidebar_step(&mut self, forward: bool) {
        if let Some(HudHit::Cameo(n)) = self.hud_focus.target(&self.targets)
            && let Some(local) = self.play.local
        {
            let w = &self.play.game.world;
            let count = hud::entries(w, local, self.play.shown_tab()).len();
            let next = if forward { n + 1 } else { n.wrapping_sub(1) };
            if next < count && self.targets.rect_of(&HudHit::Cameo(next)).is_none() {
                let l = self.layout();
                self.play
                    .wheel_icons_cols(if forward { -1 } else { 1 }, l.rows(), l.cols);
                self.hud_focus.at = Some(HudHit::Cameo(next));
                self.hud_focus.shown = true;
                return;
            }
        }
        let n = if forward { Nav::Next } else { Nav::Prev };
        self.hud_focus.nav(&self.targets, n);
    }

    /// Shows the next or previous tab that has icons and focuses its first
    /// icon.
    fn sidebar_tab(&mut self, d: i32) {
        // design: watch mode (lead request 2026-11-02, an extra not in the original): the watch panel has no tabs
        let Some(local) = self.play.local else {
            return;
        };
        let w = &self.play.game.world;
        let shown = self.play.shown_tab() as i32;
        let tabs = hud::TABS as i32;
        let found = (1..=tabs)
            .map(|k| (shown + d.signum() * k).rem_euclid(tabs) as usize)
            .find(|&i| !hud::entries(w, local, i).is_empty());
        if let Some(i) = found {
            self.play.tab_click(i);
            self.hud_focus.at = Some(HudHit::Cameo(0));
            self.hud_focus.shown = true;
        }
    }

    /// The aim mark's centre in world pixels.
    fn aim_centre(&self, cell: CellXY) -> (i32, i32) {
        let w = self.play.world();
        if matches!(self.play.tool, Tool::Superweapon { .. }) {
            // design: Q-3493. Target the cell's surface or bridge deck
            // like the move marker, even over a large building.
            let pos = targeting::move_marker_at(w, cell);
            return project_lifted(pos.x, pos.y, pos.z);
        }
        let level = w.cells.cell(cell).map_or(0, |x| i32::from(x.level));
        let (tx, ty) = cell_top(cell.x, cell.y);
        // spec: S-0101 F1 (the cell's centre is 15 pixels below its top corner)
        (tx, ty + 15 - TERRAIN_LIFT * level)
    }

    /// Centres the view on `cell` when its centre is not well inside the
    /// battlefield.
    fn keep_in_view(&mut self, cell: CellXY) {
        let m = self.map_rect();
        let v = self.view();
        let (wx, wy) = self.aim_centre(cell);
        let p = Point::new(wx - v.origin.0 + m.x, wy - v.origin.1 + m.y);
        // nocite: our own keyboard aiming (the cell stays a cell's width inside the view)
        if !m.inset(60).contains(p) {
            self.set_centre((wx, wy));
        }
    }

    /// Whether the sidebar's keyboard focus mark is on `hit` (tests).
    pub fn sidebar_focus(&self) -> Option<HudHit> {
        self.hud_focus.target(&self.targets)
    }

    /// The sidebar's targets of the last frame, in logical pixels (tests).
    pub fn hud_targets(&self) -> &Targets<HudHit> {
        &self.targets
    }

    /// The options menu's targets of the last frame, in logical pixels
    /// (tests).
    pub fn pause_targets(&self) -> &Targets<PauseHit> {
        &self.pause_targets
    }

    /// The options menu's keyboard focus (tests).
    pub fn pause_focus(&self) -> Option<PauseHit> {
        self.pause_focus.target(&self.pause_targets)
    }

    /// The keyboard cell, while it aims (tests and the drawing).
    pub fn aim_cell(&self) -> Option<CellXY> {
        self.aim.filter(|_| self.aiming())
    }

    /// The live box candidates whose box point is inside the box from
    /// `press` to `end` (S-0214 claim 19, Terms *box point*), out of the
    /// frame's admitted screen candidates (claims 20, 24 and 25, F7): the
    /// in-play buildings on the map whose type is not invisible in the game
    /// and whose point is in the view, in creation order, then the drawn
    /// mobile objects whose point is within 32 pixels of it, in drawing
    /// order, cut at 500. Owner and eligibility play no part here. Points
    /// are the position projected with height lift, aircraft at their
    /// lifted origin.
    fn box_candidates(&mut self, press: Point, end: Point) -> Vec<ObjectId> {
        if self.play.watching() {
            // An observer inspects just the object at release.
            return Vec::new();
        }
        let m = self.map_rect();
        let (press, end) = (
            Point::new(press.x - m.x, press.y - m.y),
            Point::new(end.x - m.x, end.y - m.y),
        );
        self.screen_candidates()
            .into_iter()
            .filter(|&(_, q)| band::inside(press, end, q))
            .map(|(id, _)| id)
            .collect()
    }

    /// The screen candidates of S-0214 claims 24 and 25, admitted by claim
    /// 20, in candidate order, each with its box point relative to the
    /// battlefield view's top-left corner.
    fn screen_candidates(&self) -> Vec<(ObjectId, Point)> {
        let w = &self.play.game.world;
        let v = self.view();
        let m = self.map_grid().raster;
        // spec: S-0214 Terms (box point: the drawing origin, the position projected with world-height lift; S-0101 F1) and F7 (relative to the battlefield view's top-left corner)
        let point = |o: &glasnost_sim::world::Object| {
            let (qx, qy) = project_lifted(o.pos.x, o.pos.y, o.pos.z);
            Point::new(qx - v.origin.0, qy - v.origin.1)
        };
        let invisible = |o: &glasnost_sim::world::Object| {
            w.rules()
                .buildings
                .get(o.type_index as usize)
                .is_some_and(|b| b.raw.invisible_in_game.unwrap_or(false))
        };
        // spec: S-0214 claim 24 (an in-play building on the map whose type is not invisible in the game, its point in the unexpanded view; not filtered by owner, eligibility, shroud or health; terrain objects are no candidates) and claim 25 (earlier-created buildings first)
        let buildings = w
            .objects
            .values()
            .filter(|o| o.kind == SimKind::Building && o.on_map && !invisible(o))
            .map(|o| (o.id, point(o)))
            .filter(|&(_, q)| band::building_point_in(q, m.w, m.h));
        // spec: S-0214 claim 24 (a mobile object taking part in the frame's body drawing, its point within F7's expanded view) and claim 25 (in the current drawing order)
        let mobile = self
            .loaded
            .live
            .as_ref()
            .into_iter()
            .flat_map(|live| live.drawn_mobile_objects(w))
            .map(|o| (o.id, point(o)))
            .filter(|&(_, q)| band::mobile_point_in(q, m.w, m.h));
        if self.play.watching() {
            // design: watch mode. Inspect even a crowded, zoomed-out field.
            buildings.chain(mobile).collect()
        } else {
            // spec: S-0214 claims 20 and 25 (500 screen candidates, buildings before mobile objects, places consumed whether eligible or not)
            band::admit(buildings, mobile)
        }
    }

    /// The objects a type selection draws from (S-0214 claims 12 and
    /// 29): the screen candidates in candidate order, or with `map` every
    /// object in creation order.
    fn type_pool(&mut self, map: bool) -> Vec<ObjectId> {
        if map {
            // spec: S-0214 claim 29 (the whole-map expansion follows creation order among surviving objects)
            self.play.game.world.objects.keys().copied().collect()
        } else {
            // spec: S-0214 claim 12 (every object of the type that is on the screen) and claim 29 (in the candidate order of claim 25)
            self.screen_candidates()
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        }
    }

    /// The type-select role's key went down or up (S-0214 claim 32).
    /// A release at most [`TYPE_SELECT_TAP_MS`] after the press is a tap;
    /// a key repeat while held is no new press.
    pub fn type_select_key(&mut self, down: bool) {
        let now = self.clock_ms;
        if down {
            // spec: S-0214 claim 32 (the press time is that of the first press: a key's automatic repeat while it is held does not restart it)
            if self.type_select.held || self.paused {
                return;
            }
            self.type_select.held = true;
            self.type_select.pressed = now;
            return;
        }
        if !self.type_select.held {
            return;
        }
        self.type_select.held = false;
        // spec: S-0214 claim 32 and Constants (a tap: release time minus press time, whole milliseconds, at most 500; a longer hold does nothing at its release; after the acting player's defeat a tap does nothing)
        if (0..=TYPE_SELECT_TAP_MS).contains(&(now - self.type_select.pressed)) {
            self.type_select_tap();
        }
    }

    /// The bar and touch controls also tap, without releasing a held key.
    fn type_select_tap(&mut self) {
        // design: watch mode (lead request 2026-11-02, an extra not in the original): no acting player, so a tap does nothing
        let Some(local) = self.play.local else {
            return;
        };
        if self.paused || victory::defeated(&self.play.game.world, local) {
            return;
        }
        // spec: S-0214 claim 32 (a tap keeps the reach only when nothing was added to the selection and it was not cleared since the last tap; otherwise it first sets it to screen)
        if self.play.sel_reset {
            self.type_select.reach = Reach::Screen;
        }
        let screen: Vec<ObjectId> = if self.type_select.reach == Reach::Screen {
            self.screen_candidates()
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        } else {
            Vec::new()
        };
        self.type_select.reach = self.play.type_tap(&screen, self.type_select.reach);
        self.route_selection_changed();
    }

    /// The type-select role's key is let go without a release, as when
    /// the window loses the focus: no tap (our design; the release may
    /// never come).
    pub fn type_select_cancel(&mut self) {
        self.type_select.held = false;
    }

    /// Whether the type-select role is held (S-0214 claim 32).
    pub fn type_select_held(&self) -> bool {
        self.type_select.held
    }

    /// The type-select reach as the last tap left it (S-0214 claim 32).
    pub fn type_select_reach(&self) -> Reach {
        self.type_select.reach
    }

    /// A control-group key press (S-0214 claim 33) for group `g`.
    pub fn group_key(&mut self, g: usize, cmd: GroupCommand) {
        // spec: S-0214 claim 33 (while the options menu is open the group keys do nothing)
        if self.paused || g >= GROUPS {
            return;
        }
        // design: watch mode (lead request 2026-11-02, an extra not in the original): no house's groups, so the group keys do nothing
        let Some(local) = self.play.local else {
            return;
        };
        let now = self.clock_ms;
        let centre = match cmd {
            GroupCommand::Make => {
                // spec: S-0214 claim 33 (make group ends no mode and neither starts nor restarts the 800 ms)
                self.play.make_group(g);
                None
            }
            GroupCommand::Add => {
                self.play.add_group(g);
                None
            }
            GroupCommand::Centre => self.play.centre_group(g),
            GroupCommand::Select => {
                let members = self.play.group(g);
                let w = &self.play.game.world;
                let mut own: Vec<ObjectId> = self
                    .play
                    .selection
                    .iter()
                    .copied()
                    .filter(|&id| w.obj(id).is_some_and(|o| o.owner == Some(local)))
                    .collect();
                own.sort();
                // spec: S-0214 claim 33 (a repeat: the last select-group press that was not a repeat was for group N, came less than 800 ms before, and the selection's own objects are exactly the members)
                let repeat = self
                    .last_group
                    .is_some_and(|(h, t)| h == g && (0..GROUP_REPEAT_MS).contains(&(now - t)))
                    && own == members;
                if repeat {
                    // spec: S-0214 claim 33 (a repeat leaves the selection as it is, centres the view as centre group does and does not restart the 800 ms)
                    self.play.selection_centre()
                } else {
                    self.last_group = Some((g, now));
                    if let Some(r) = self.radar.as_mut() {
                        // spec: S-0410 claim 16 (a select group press that is not a repeat starts the countdown of every member the local player owns on the map, selectable or not)
                        r.start_flashes(&members, &self.play.game.world);
                        // spec: S-0410 claim 16 (a frame drawn before the next tick has t = C); design: render (#523): the picture changed without a tick
                        self.radar_changes += 1;
                    }
                    self.play.select_group(g);
                    None
                }
            }
        };
        // spec: S-0214 claim 33 and F9 (the view is centred on the group centre point; when the selection is empty the view stays)
        if let Some((x, y, z)) = centre {
            self.set_centre(project_lifted(x, y, z));
        }
        self.route_selection_changed();
    }

    /// A key command (S-0213 table T2).
    pub fn key(&mut self, cmd: KeyCommand) {
        if self.paused {
            return;
        }
        if self.route.held {
            // spec: S-0213 table T2 (while route mode is held, guard, stop, scatter and deploy issue no orders and add no route point; each is refused with its own message and a sound)
            let m = match cmd {
                KeyCommand::Guard => "MSG:PlanningModeNoGuardArea",
                KeyCommand::Stop => "MSG:PlanningModeNoStop",
                KeyCommand::Scatter => "MSG:PlanningModeNoScatter",
                KeyCommand::Deploy => "MSG:PlanningModeNoDeploy",
            };
            self.route_refused(m);
            return;
        }
        self.play.key(cmd);
    }

    /// The route-mode key went down or up (S-0213 claims 16 and 22):
    /// held, clicks build routes; released, the routes are committed.
    pub fn route_key(&mut self, down: bool) {
        if self.play.watching() {
            // design: watch mode (lead request 2026-11-02, an extra not in the original): no house is played, so route mode is never entered
            return;
        }
        if down {
            // spec: S-0213 claim 16h, End of route mode (after the local player's house is defeated, route mode cannot be entered again)
            if !self.paused && !self.route.ended && !self.route.held {
                self.cancel_action();
                self.route.held = true;
                self.play.route_held = true;
                // spec: S-0519 claim 27 (no strike line in a frame drawn in route mode): the next frame is drawn without it, with no tick between (#481)
                self.with_live_redraw(|live, inputs, scene| live.redraw(inputs, scene));
            }
            return;
        }
        if !self.route.held {
            return;
        }
        self.route.held = false;
        self.play.route_held = false;
        // spec: S-0519 claim 27 (a strike line in every drawn frame outside route mode): the next frame shows it, with no tick between (#481)
        self.with_live_redraw(|live, inputs, scene| live.redraw(inputs, scene));
        self.route.pressed = None;
        // spec: S-0213 claim 16e, The delete key (releasing the key clears the point selection)
        self.route.point = None;
        // spec: S-0213 claim 16a (releasing the key sends one commit order for the local player's house)
        self.play
            .issue(vec![glasnost_sim::orders::Order::RouteCommit]);
    }

    /// Route mode after a tick (S-0213 claims 16e and 16h): the local
    /// house's defeat ends it for good, with the commit, and a point delete
    /// of the local house selects the point after the deleted one.
    fn route_after_tick(&mut self) {
        // design: watch mode (lead request 2026-11-02, an extra not in the original): route mode is never entered, and no house's route notes are shown
        let Some(local) = self.play.local else {
            return;
        };
        let w = &self.play.game.world;
        if !self.route.ended && victory::defeated(w, local) {
            // spec: S-0213 claim 16h, End of route mode (route mode ends, with the commit, when the local player's house is defeated, after which it cannot be entered again)
            self.route.ended = true;
            self.route_key(false);
        }
        let mut shown: Vec<&'static str> = Vec::new();
        for e in &self.play.effects {
            let glasnost_sim::combat::effects::Effect::Route { house, note } = e else {
                continue;
            };
            if *house != local {
                continue;
            }
            let label = match note {
                // spec: S-0213 claim 16b (for the local player's own orders a refused point add shows its case's message; an added terminating, continual or 16th point shows that case's message as information)
                glasnost_sim::routes::RouteNote::Refused(m)
                | glasnost_sim::routes::RouteNote::Added { info: Some(m) } => *m,
                // spec: S-0213 claim 16c and Import mapping (closing a loop shows the loop-made information message)
                glasnost_sim::routes::RouteNote::Looped => "MSG:PlanningModeLoopHelp",
                _ => continue,
            };
            // design: one message per label and tick; the orders of one click each give the note
            if !shown.contains(&label) {
                shown.push(label);
            }
        }
        for label in shown {
            self.play.notice(label);
        }
        let w = &self.play.game.world;
        let quirk = w.rules().quirks.delete_selects_after_release;
        let next = self.play.effects.iter().rev().find_map(|e| match e {
            glasnost_sim::combat::effects::Effect::Route {
                house,
                note: glasnost_sim::routes::RouteNote::Selected(n),
            } if *house == local => Some(*n),
            _ => None,
        });
        // spec: S-0213 claim 16e, The delete key (when a point-delete order of the local player's house is applied, the point after the deleted one becomes the selected point; a point delete applied after the key's release selects it too) and Edge cases (quirks.delete_selects_after_release off: one applied while the key is not held selects no point)
        if let Some(n) = next
            && self.play.selection.is_empty()
            && !self.route.ended
            && (self.route.held || quirk)
        {
            self.route.point = Some(n);
        }
    }

    /// Whether the route-mode key is held (S-0213 claim 16).
    pub fn route_held(&self) -> bool {
        self.route.held
    }

    /// The selected route point (S-0213 claim 16e).
    pub fn route_point(&self) -> Option<u32> {
        self.route.point
    }

    /// The delete key (S-0213 claim 16e): a point-delete order for the
    /// selected route point.
    pub fn delete_key(&mut self) {
        if self.paused {
            return;
        }
        if let Some(point) = self.route.point.take() {
            // spec: S-0213 claim 16e, The delete key (the delete key sends a point-delete order for the selected point whenever a point is selected, whether or not the route-mode key is held)
            self.play
                .issue(vec![glasnost_sim::orders::Order::RouteDelete { point }]);
        }
    }

    /// A route-mode refusal (S-0213 claim 16): its message and the
    /// game-wide refusal sound, one shared cue per tick.
    fn route_refused(&mut self, label: &str) {
        let tick = self.play.game.world.tick;
        // spec: S-0213 claim 16 and S-0701 claim 24 (refusal notices before the next tick completes share one message-and-sound cue; a completed tick permits a new one)
        if self.route.cue_tick == Some(tick) {
            return;
        }
        self.route.cue_tick = Some(tick);
        self.play.notice(label);
        self.play.cues.push(glasnost_audio::events::UiCue::StripEnd);
    }

    /// The release of a route-mode left press on the battlefield (S-0213
    /// claims 16b to 16e and 16h). Returns whether route mode handled it;
    /// otherwise it is the release as outside route mode: an ordinary
    /// click that selects, toggles the selection or does nothing, or a
    /// tool's click.
    fn route_release(
        &mut self,
        press: glasnost_sim::routes::Press,
        p: Point,
        mods: Modifiers,
    ) -> bool {
        use glasnost_sim::routes::{Press, RouteClick};
        // design: watch mode (lead request 2026-11-02, an extra not in the original): route mode is never entered, so the release is an ordinary one
        let Some(local) = self.play.local else {
            return false;
        };
        match press {
            Press::Take(n) if self.play.selection.is_empty() => {
                if self.play.game.world.routes.points.contains_key(&n) {
                    self.route.point = Some(n);
                    // spec: S-0213 claim 16e (with no object selected, a press that takes a point selects it and shows an information message)
                    self.play.notice("MSG:PlanningModeDeleteHelp");
                }
                true
            }
            Press::Take(n) => {
                let w = &self.play.game.world;
                let sel = self.play.selection.clone();
                // spec: S-0213 claims 16b and 16d (a press that takes a point sends its join and loop-close orders, which meet no test of claim 16d)
                let orders = glasnost_sim::routes::press_orders(w, local, &sel, n);
                self.play.issue(orders);
                true
            }
            Press::Refused => {
                // spec: S-0213 claim 16b, Click areas (the point-click test refuses the point: the press is refused with the invalid-point message)
                self.route_refused("MSG:PlanningModeInvalidNodeX");
                true
            }
            // spec: S-0213 claim 16h (a tool's click that passes the press rules does what the tool does outside route mode, at once; the release-time tests of claim 16d are not made for it)
            Press::Ordinary if self.play.tool != Tool::Select => false,
            Press::Ordinary => {
                let (cell, object) = self.under(p);
                let on = self.play.target(object, cell);
                let w = &self.play.game.world;
                let sel = self.play.selection.clone();
                match glasnost_sim::routes::click(w, local, &sel, on, mods) {
                    RouteClick::Orders(o) => {
                        self.play.issue_route_click(o, on, mods);
                        self.show_markers();
                        true
                    }
                    RouteClick::Refused(m) => {
                        self.route_refused(m);
                        true
                    }
                    RouteClick::Ignored => true,
                    // spec: S-0213 claim 16h (clicks that select act as outside route mode)
                    RouteClick::Ordinary => false,
                }
            }
        }
    }

    /// The options menu key opens the menu (S-0213 claim 23; S-0201
    /// claim 8: in a single-player game no cycle runs while it is open;
    /// claim 15: in a network game ticks go on). Returns whether the menu
    /// is open.
    pub fn open_options(&mut self) -> bool {
        if self.paused {
            return true;
        }
        if !self.menu_allowed() {
            return false;
        }
        self.abandon_press();
        // spec: S-0213 claim 16h, End of route mode (in our engine route mode ends, with the commit, when the options menu is opened while it is on)
        self.route_key(false);
        self.upgrade_panel.open = false;
        self.actions.panel = Default::default();
        self.actions.changed();
        self.close_choice_modal();
        self.mod_hud.panel.compact_sheet_open = false;
        self.mod_hud.changed();
        self.paused = true;
        // spec: S-0111 claim 20 (Options menu: opening it hides a tip that shows and stops the wait)
        self.name_tip.off();
        self.menu_speed = None;
        true
    }

    /// The index the open options menu's speed control shows (S-0201
    /// claims 8 and 17): the index in force until the person sets it.
    pub fn menu_speed(&self) -> u8 {
        // design: net (#513): a control the person has not touched follows the index in force, which another player's change may move while the menu is open
        self.menu_speed.unwrap_or_else(|| self.speed_in_force())
    }

    /// Closes the options menu; a speed control set to an index other than
    /// the one in force sends the speed change (S-0201 claims 8 and 17).
    pub(super) fn close_options(&mut self) {
        self.abandon_press();
        self.paused = false;
        // spec: S-0111 claim 20 (Options menu: when it closes nothing shows until the pointer moves and rests again; a tip hidden by the menu does not come back)
        self.name_tip.off();
        if self.network {
            if !self.redraw_suppressed() {
                self.suppressed_redraw_pending = false;
                // spec: S-0201 claim 15 (closing the menu brings back drawing: the battlefield as the ticks left it, nothing to catch up)
                self.with_live_redraw(|live, inputs, scene| live.redraw(inputs, scene));
            } else {
                self.suppressed_redraw_pending = true;
            }
        }
        // design: net (#513): S-0201 claim 17 sends a change made by setting the control; a control the person never set sends nothing, so it cannot undo another player's change carried out while the menu was open
        let Some(want) = self.menu_speed.take() else {
            return;
        };
        // spec: S-0201 claim 17 (setting the index already in force sends nothing; no control once the house is defeated)
        if !self.speed_offered() || want == self.speed_in_force() {
            return;
        }
        // spec: S-0201 claim 17 (the change is sent when the menu closes, as an order of the player with the delay of the player's other orders, and carried out in one tick on every machine) and claim 8 (in a skirmish, through our order path: the index changes when the order is carried out, at the end of the next tick)
        self.play.change_speed(want);
        if !self.network {
            // spec: S-0201 claim 8 (in a single-player game the new paced period holds from the next cycle)
            self.speed = want;
        }
    }

    /// Whether the options menu may open now (S-0201 claim 15).
    pub fn menu_allowed(&self) -> bool {
        if self.play.replaying {
            return true;
        }
        let w = &self.play.game.world;
        // spec: S-0201 claim 15 (in a skirmish and a network game alike the menu does not open from the end of the game on, S-0414 claim 6, and stays refused through the end delay, S-0414 claim 8)
        if victory::ended(w) {
            return false;
        }
        // spec: S-0201 claim 15 (in a network game, after resigning through the menu it does not open again until the player's house is defeated, S-0414 claims 5 and 11; a defeated player watching a network game can open it)
        // design: in a skirmish the menu opens again after our surrender (S-0201 claim 15 states the refusal for a network game only, the skirmish menu's abort being no resignation, S-0703 claim 13), so that the person watching on can still leave or change the speed
        !self.network || !self.resigned || self.play.local.is_some_and(|h| victory::defeated(w, h))
    }

    /// Whether the options menu offers the speed control (S-0201 claim 17):
    /// in a network game as long as the local house is not defeated; in a
    /// skirmish always, by our engine's rule also while the person watches
    /// on after the defeat.
    pub fn speed_offered(&self) -> bool {
        if self.play.replaying {
            return false;
        }
        // spec: S-0201 claim 17 (in a network game the control is offered as long as the player's own house has not been defeated; in a skirmish watched on after the human player's defeat our engine shows it, and a change takes effect as in claim 8, by the project lead's ruling of 2026-10-24)
        // design: watch mode (lead request 2026-11-02, an extra not in the original): a watch game is a skirmish, so the control is offered
        !self.network
            || self
                .play
                .local
                .is_some_and(|h| !victory::defeated(&self.play.game.world, h))
    }

    /// The options menu's leave choices, in order (S-0201 claims 1 and 15).
    pub fn leave_choices(&self) -> Vec<PauseHit> {
        let w = &self.play.game.world;
        let Some(local) = self.play.local else {
            // design: watch mode (lead request 2026-11-02, an extra not in the original): no house to surrender, so the menu offers the leave only, which ends the game at once as a skirmish's does (S-0703 claim 13)
            return vec![PauseHit::Leave];
        };
        let undefeated = !victory::defeated(w, local);
        if self.network && !self.orders_live {
            // design: net (#509): the lockstep carries no order now (its handshake, a refused start, a rejoin waiting for the game or catching up), so a surrender order would wait for a tick that may never come; the menu offers the leave that sends no order, as S-0201 claim 15's menu does when it offers no surrender, and the house that leaves surrenders by our drop rule (docs/m9-plan.md)
            return vec![PauseHit::Leave];
        }
        if self.network {
            // spec: S-0201 claim 15 (while at least two houses of human participants are undefeated, the player's own among them, and the player is not an observer: two choices that send the surrender order, one then leaving the game, one keeping the player watching; otherwise a leave only, sending no surrender order; our engine has no observers, S-0009 claim 28)
            let person = |h: usize| {
                w.houses
                    .get(h)
                    .is_some_and(|x| x.econ.setup.person_played && !x.econ.setup.observer)
            };
            let standing = (0..w.houses.len())
                .filter(|&h| person(h) && !victory::defeated(w, HouseId(h as u8)))
                .count();
            if person(usize::from(local.0)) && undefeated && standing >= 2 {
                return vec![PauseHit::Surrender, PauseHit::SurrenderLeave];
            }
            return vec![PauseHit::Leave];
        }
        // spec: S-0201 claim 1 and S-0703 claim 13 (a skirmish's options menu offers one way to leave, which ends the game at once and sends no order)
        // design: our engine's skirmish menu also offers S-0414 claim 11's surrender (the order is legal at any time in our engine, and a person who surrendered keeps watching; S-0703 claim 13 allows it "where our engine's interface offers one"), while the local house is undefeated and has not surrendered through the menu
        if undefeated && !self.resigned {
            vec![PauseHit::Surrender, PauseHit::Leave]
        } else {
            vec![PauseHit::Leave]
        }
    }

    /// The index the menu's control starts from and is compared with: the
    /// game's in a network game (the changer's own index changes only when
    /// the speed order is carried out, S-0201 claim 17), the paced one in a
    /// single-player game (the last one set, claim 8).
    fn speed_in_force(&self) -> u8 {
        if self.network {
            self.play.game.world.game_speed
        } else {
            self.speed
        }
    }

    /// Whether ticks may run now.
    pub fn ticking(&self) -> bool {
        !self.paused && self.play.running()
    }

    /// What the pointer offers at `p` for table C, and whether the target
    /// is shrouded; `None` keeps the system pointer. A fresh lookup at `p`
    /// (tests); the cursor uses the frame's hover ([`Session::offer_on`]).
    #[cfg(test)]
    pub(crate) fn offer(&mut self, p: Point) -> Option<(Offer, bool)> {
        let (cell, object) = self.under(p);
        self.offer_on(cell, object)
    }

    /// [`Session::offer`] for `object` (none for no object) over `cell`,
    /// the cell under the cursor.
    fn offer_on(&mut self, cell: CellXY, object: Option<ObjectId>) -> Option<(Offer, bool)> {
        if let Some(offer) = self.action_offer(cell, object) {
            return Some((offer, false));
        }
        let on = self.play.target(object, cell);
        let w = &self.play.game.world;
        let Some(local) = self.play.local else {
            // design: watch mode (lead request 2026-11-02, an extra not in the original): no order is offered; over an object a click would select, the cursor offers select, elsewhere the ordinary arrow; nothing is shrouded
            let action = match on {
                ClickOn::Object(_) => targeting::Action::Select,
                ClickOn::Cell(_) => targeting::Action::Nothing,
            };
            let offer = Offer::Action {
                action,
                in_range: false,
                shroud_moves: false,
            };
            return Some((offer, false));
        };
        let tc = match on {
            ClickOn::Object(id) => w.obj(id).map_or(cell, |o| o.pos.cell()),
            ClickOn::Cell(c) => c,
        };
        // spec: S-0214 claim 21 (table C's shrouded column, for a shrouded target) and S-0409 Terms (shrouded: not explored by the house)
        let shrouded = !glasnost_sim::econ::shroud::explored(w, local, tc);
        let tool = match self.play.tool {
            // spec: S-0513 claim 1 (while units are selected, the cursor offers their actions, not the superweapon's)
            Tool::Superweapon { .. } if !self.play.selection.is_empty() => Tool::Select,
            t => t,
        };
        let offer = match tool {
            // Keep the system pointer for placement (S-0406) and beacons (Q-3491).
            Tool::Place(_) | Tool::Beacon => return None,
            Tool::Superweapon { sw, .. } => {
                if !self.play.sw_offered(sw, on) {
                    // spec: S-0513 claim 1 (over anything else the cursor shows the no-force-shield action) and S-0214 table CS (no-force-shield)
                    Offer::Aim(cursor::Aim::NoForceShield)
                } else {
                    // spec: S-0214 claim 31 (table CS keys the battlefield image by the type's aim action, S-0512 claim 23, not by its effect kind)
                    let word = w
                        .rules()
                        .superweapons
                        .types
                        .get(sw as usize)
                        .and_then(|t| t.action.as_deref());
                    // An aim action outside table CS has no image there: the
                    // system pointer stays.
                    Offer::Aim(word.and_then(cursor::Aim::of_word)?)
                }
            }
            Tool::Mode(m) => {
                // spec: S-0214 claims 13 and 21 (the sidebar modes' offers and their images in table C)
                let ok = modes::order(w, local, m, on).is_some();
                match (m, ok) {
                    (Mode::Sell, true) => Offer::Sell,
                    (Mode::Sell, false) => Offer::NoSell,
                    (Mode::Repair, true) => Offer::RepairSwitch,
                    (Mode::Repair, false) => Offer::NoRepair,
                    (Mode::Power, _) => Offer::Power,
                }
            }
            Tool::Select => {
                let sel = &self.play.selection;
                let mods = self.play.click_modifiers(self.mods);
                if glasnost_sim::deathmatch::preparing(w) && !sel.is_empty() {
                    let orders = targeting::click(w, local, sel, on, mods).orders;
                    if !orders.is_empty()
                        && orders
                            .iter()
                            .all(|o| !glasnost_sim::deathmatch::allows(w, local, o))
                    {
                        return Some((
                            Offer::Action {
                                action: targeting::Action::NoMove,
                                in_range: false,
                                shroud_moves: false,
                            },
                            false,
                        ));
                    }
                }
                if targeting::cursor_shows_arrow(w, sel, on) {
                    // spec: S-0214 claim 21 and Edge cases (quirks.berserk_action_cursor off: a berserk infantry or vehicle representative shows the arrow; the action and the click are unchanged)
                    Offer::BerserkArrow
                } else if targeting::shows_attack_move(w, local, sel, on, mods) {
                    Offer::AttackMove
                } else {
                    let action = targeting::cursor(w, local, sel, on, mods);
                    // spec: S-0214 table VD row VD1, table I rows v2 and I22 (route mode held: no-deploy); S-0213 claim 16b (revision 87: not a building's deploy)
                    let action = if self.route.held {
                        targeting::in_route_mode(w, sel, on, action)
                    } else {
                        action
                    };
                    Offer::Action {
                        action,
                        in_range: targeting::attack_cursor_in_range(w, sel, on),
                        shroud_moves: targeting::first_may_move_into_shroud(w, sel),
                    }
                }
            }
        };
        Some((offer, shrouded))
    }

    /// Registers the game-font glyphs the status lines and the tips draw
    /// with the painter ([`status_font::register`],
    /// [`name_tip::register`]).
    pub fn update_status_glyphs(&mut self, painter: &mut Painter) {
        if let Some(font) = self.play.status_font.as_ref() {
            status_font::register(painter, font, &self.play.messages, &mut self.status_row);
            for s in self.name_tip.shown.iter().chain(&self.focus_tip) {
                name_tip::register(painter, font, s, &mut self.tip_rows);
            }
        }
    }

    /// Chooses the battlefield cursor for this frame (S-0214 claims 21 and
    /// 22) and registers its frames with the painter. Without the cursor
    /// image, outside the battlefield, with the options menu open or while
    /// placing a building, the system pointer shows.
    pub fn update_cursor(&mut self, painter: &mut Painter) {
        self.cursor_shown = None;
        self.cursor_hidden = false;
        if !self.paused && self.order_block_hides_controls() {
            // spec: S-0214 r101 claim 35 (e) (during an order block the game hides the cursor, S-0111 claim 20) and S-0201 Terms (*order block*: the game hides the mouse pointer)
            // spec: S-0214 r101 claim 35 (e) (the cursor becomes the ordinary arrow and is then hidden, and it stays the arrow while hidden: an animated image after the block is a change of kind from the arrow, claim 22, and a kept image is the arrow)
            self.animator
                .frame(cursor::Choice::Show(cursor::Frames::ARROW), self.clock_ms);
            self.cursor_anim = None;
            self.cursor_hidden = true;
            return;
        }
        if self.cursor_art.is_none() || self.paused {
            // spec: S-0214 claim 22 (the system pointer replaces the cursor: the next image is a change of kind; #85)
            self.animator.other(None);
            self.cursor_anim = None;
            return;
        }
        let Some(art) = self.cursor_art.as_ref() else {
            return;
        };
        let size = art.size;
        // spec: S-0214 r101 claim 35 (e) (a lookup is made in this frame: the pointer is over the battlefield view, outside a hold; its image is what a right press made before the next lookup keeps)
        let looked_up =
            !self.hover_held() && self.pointer.is_some_and(|p| self.map_rect().contains(p));
        // spec: S-0101 claim 17 (each permitted active drag update shows the static drag-scroll image, not an edge-scroll image)
        let drag = self
            .drag_refused
            .filter(|_| self.right.is_some_and(|r| r.scrolling))
            .map(|r| cursor::drag(r, size.0, size.1));
        // spec: S-0213 claim 24 (during edge scrolling the cursor shows the requested screen direction; the whole outer edge, sidebar included, selects it)
        // spec: S-0101 claim 12 (no edge scrolling, so no edge-scroll cursor, while a mouse button is held; #86)
        let edge = drag.or_else(|| {
            self.edge
                .shown_direction(
                    self.edge_pointer(self.edge_live),
                    self.screen,
                    self.scroll_index,
                )
                .filter(|_| self.edge_live)
                .and_then(|d| cursor::edge(d, self.scroll_blocked()(d), size.0, size.1))
        });
        let (frames, frame, hot) = if let Some((frames, hot)) = edge {
            // spec: S-0214 claim 22 (the edge-scroll and drag images are kinds of their own: an action image after them starts at its first frame, and a kept image is the one shown; #85)
            self.animator.other(Some((frames, hot)));
            if looked_up {
                // design: render (S-0214 r101 claim 35 (e)) a lookup is made in every drawn frame, so the lookup of a frame that shows an edge-scroll image is the last lookup a later right press keeps the image of; r101 does not say whether such a frame's lookup counts
                self.lookup_image = Some(self.hover_choice());
            }
            (frames, frames.first, hot)
        } else {
            let choice = if let Some((_, b)) = self.held_press()
                && let Some(image) = self.press_image
            {
                // spec: S-0214 r101 claim 35 (e) (when claim 18's band box starts the cursor becomes the ordinary arrow until the release, with the route-mode key held too, where an ordinary press, S-0213 claim 16b, starts one)
                let band = b == Button::Left && self.drag.as_ref().is_some_and(|d| d.active);
                if band {
                    Some(cursor::Choice::Show(cursor::Frames::ARROW))
                } else {
                    // spec: S-0214 r101 claim 35 (e) (the press's image, wherever the pointer goes and whatever happens to the object under it; its frames still advance as claim 22 gives)
                    image
                }
            } else {
                // spec: S-0214 claim 35 (e) (the cursor shows the frame's hover)
                let choice = self.hover_choice();
                if looked_up {
                    self.lookup_image = Some(choice);
                }
                choice
            };
            let Some(choice) = choice else {
                // spec: S-0214 claim 22 (the system pointer replaces the cursor; #85)
                self.animator.other(None);
                self.cursor_anim = None;
                return;
            };
            let (frames, frame) = self.animator.frame(choice, self.clock_ms);
            (frames, frame, self.animator.hot(frames, size.0, size.1))
        };
        if frames.first < frames.last {
            let clk = self.clock_ms.div_euclid(16);
            self.cursor_anim = match self.cursor_anim {
                Some((prev_f, prev_clk)) if prev_f == frame => Some((frame, prev_clk)),
                _ => Some((frame, clk)),
            };
        } else {
            self.cursor_anim = None;
        }
        let Some(art) = self.cursor_art.as_ref() else {
            return;
        };
        let row = *self
            .cursor_row
            .get_or_insert_with(|| painter.add_palette(art.palette));
        for f in frames.first..=frames.last {
            // design: render (#103): a frame the full atlas did not take is not decoded again
            if !painter.tried_sprite(CURSOR_SPRITE, u32::from(f))
                && let Some(img) = art.frame(f)
            {
                painter.add_sprite(CURSOR_SPRITE, u32::from(f), &img, row);
            }
        }
        if painter.has_sprite(CURSOR_SPRITE, u32::from(frame)) {
            self.cursor_shown = Some((frame, hot));
        }
    }

    /// Whether this frame draws its own battlefield cursor, so the system
    /// pointer is hidden.
    pub fn draws_cursor(&self) -> bool {
        // spec: S-0214 r96 claim 35 (e) (an order block hides the cursor, the system pointer included: S-0201 Terms, *order block*)
        self.cursor_shown.is_some() || self.cursor_hidden
    }

    /// The selection and hover marks of the live drawing (S-0111 claim 3),
    /// updated before a frame is drawn.
    pub fn update_marks(&mut self) {
        // spec: S-0201 claims 15 and 16. A network tick can advance the
        // world without drawing it. Leave an out-of-date view pending too.
        // spec: S-0214 claim 35 (e). A body redraw renews the pick inputs,
        // so finish it before the frame's hover and cursor lookups.
        let view = self.view();
        if !self.redraw_suppressed()
            && (self.suppressed_redraw_pending
                || self.resources.loaded.live.as_mut().is_some_and(|live| {
                    // Checking the bounds needs no world swap or scene mutation.
                    live.battlefield = Some((view.origin, view.size));
                    live.objects_view_stale()
                        || live.density_stale()
                        || live.vfx_quality_stale()
                        || live.has_pending_redraw()
                }))
        {
            self.suppressed_redraw_pending = false;
            self.with_live_redraw(|live, inputs, scene| live.redraw(inputs, scene));
        }
        // spec: S-0214 r96 claim 35 (e) (a lookup is made while the pointer is over the battlefield view, outside a hold)
        let looked_up =
            !self.hover_held() && self.pointer.is_some_and(|p| self.map_rect().contains(p));
        // spec: S-0214 claim 35 (e) and S-0111 Terms (*hovered* and the pointer object are found as for clicks: the frame's hover)
        let found = self
            .frame_hover()
            .and_then(|h| h.1)
            // spec: S-0516 r36 claim 26 (a fully cloaked object the viewer neither owns nor senses, or a building at fade level 15 it neither owns nor senses, cannot be hovered; #66)
            .filter(|&id| {
                glasnost_sim::cloak::view::clickable(&self.play.game.world, id, self.play.eye(id))
            });
        if looked_up {
            // spec: S-0214 r101 claim 35 (e) and Terms (*hover mark*: a lookup gives the mark to the object it finds and takes it from every other object, and a lookup that finds no object leaves no object with it; a drawn frame that makes no lookup changes no mark, so the object found last keeps it until the next tick clears it)
            self.hover_mark = found;
        }
        let hovered = self.hover_mark;
        self.update_name_tip();
        let digits_key = self.loaded.live.as_ref().map(|live| GroupDigitsKey {
            live_stamp: live.body_stamp(),
            local: self.play.local,
            groups_rev: self.play.groups.revision(),
            world_rev: self.play.game.revision(),
        });
        let update_digits = digits_key.is_some() && self.last_digits_key != digits_key;
        let digits = update_digits.then(|| self.play.group_digits());
        let view = self.view();
        let selection = &self.play.selection;
        let stale = Self::live_world(
            &mut self.resources.loaded,
            self.play.game.drawing_world(),
            view,
            |live, _| {
                let marks = live.set_marks(selection, hovered);
                // Making or changing a group changes no mark, but its digits.
                let groups = digits.is_some_and(|d| live.set_group_digits(d));
                // spec: S-0111 claim 1 (status extras are culled against the battlefield view as drawn)
                // design: render (#78) a view moved between ticks (a scroll, a radar click, a jump to a group) redraws the status extras in the frame it shows, not at the next tick
                marks || groups || live.status_view_stale()
            },
        );
        if update_digits {
            self.last_digits_key = digits_key;
        }
        // design: render (#112): only a redraw hands the scene out, so a frame with no new marks keeps the battlefield
        // spec: S-0214 claim 35. Status extras change no candidate or hit.
        if stale == Some(true) {
            self.with_live_kept(|live, inputs, scene| live.redraw_status(inputs, scene));
        }
    }

    /// One frame of the tips (S-0111 claims 20 and 26, S-0411 claims 20 and
    /// 22): the option, the blocks of the pointer's place, a movement over
    /// the slots shown at once, and the rest's one choice when the wait ends.
    fn update_name_tip(&mut self) {
        // A view moved since the last frame (a radar click, a jump) or by
        // the last scroll cycle, which runs once per cycle, not per frame
        // (#84).
        let moving = self.centre != self.tip_centre || self.scroll_moved;
        self.tip_centre = self.centre;
        self.focus_tip = None;
        // spec: S-0111 claim 20 (Options menu: opening the in-game options menu hides a tip and stops the wait; while it is open no wait runs and no tip shows; when it closes nothing shows until the pointer moves and rests again) and claim 20 (the tooltip option off); S-0411 claim 20 (with the option off no sidebar tip ever shows; the options menu as for the name tip)
        if !self.tool_tips || self.paused {
            self.name_tip.off();
            return;
        }
        // spec: S-0111 claim 20 (Blocked: a hidden cursor or locked input; an order block locks the input and hides the cursor, S-0201 claims 11 and 14): the ticks up to the world's last blocked tick
        let order_block = self.order_block_hides_controls();
        let place = self.pointer.map_or(TipPlace::Off, |p| self.tip_place(p));
        let blocked = match place {
            // spec: S-0411 claim 20 (Buttons and blocks: of S-0111 claim 20's blocks only the hidden mouse cursor applies to sidebar tips, so an order block blocks them; a moving battlefield view blocks none, and a held button does not stop a movement over the slots) and claim 22 (the controls: claim 20's blocks here, the hidden cursor and the options menu)
            TipPlace::Bar(_) => order_block,
            // spec: S-0111 claim 20 (Blocked: while the battlefield view is moving, as during a scroll): our test is a view centre changed since the last frame or by the last scroll cycle
            // spec: S-0111 claim 20 (Blocked: a left or right button pressed over the view and held)
            _ => moving || self.view_button_held || order_block,
        };
        let on_slot = matches!(place, TipPlace::Bar(sidebar_tip::Place::Slot(_)));
        let now = self.clock_ms;
        let mut tip = std::mem::take(&mut self.name_tip);
        tip.update(now, on_slot, blocked, |_| self.choose_tip(place, now));
        self.name_tip = tip;
        if self.name_tip.shown.is_none() && !order_block {
            self.focus_tip = self.choose_focus_tip(now);
        }
    }

    /// The tip for the pointer's place `place` at real time `now`: the name
    /// tip over the battlefield view (S-0111 claims 21 to 25), a sidebar tip
    /// over the sidebar (S-0411 claims 20 to 22); `None` elsewhere or for
    /// an empty text. Used for the rest's choice, for a movement over the
    /// slots, and again in every drawn frame while the tip shows (S-0111
    /// claim 26, S-0411 claim 20).
    fn choose_tip(&mut self, place: TipPlace, now: i64) -> Option<name_tip::Shown> {
        let p = self.pointer?;
        match place {
            TipPlace::View => self.choose_name_tip(p, now),
            TipPlace::Bar(sidebar_tip::Place::Slot(k)) => self.icon_tip(k, now),
            TipPlace::Bar(sidebar_tip::Place::Control(c)) => self.control_tip(c, p, now),
            // spec: S-0411 claim 22 (no other part of the sidebar shows a tip) and S-0111 claim 20 (outside the game's window nothing shows)
            TipPlace::Bar(sidebar_tip::Place::Nothing) | TipPlace::Off => None,
        }
    }

    /// The name tip for the pointer at `p` on the battlefield view at real
    /// time `now` (S-0111 claims 21 to 25): `None` when the text is empty.
    fn choose_name_tip(&mut self, p: Point, now: i64) -> Option<name_tip::Shown> {
        let m = self.map_rect();
        // spec: S-0111 claim 20 (Where the pointer rests: over the battlefield view; over the sidebar, the radar included, no name tip, the sidebar's own tips being S-0411's; outside the window nothing; the status message lines drawn on the view are not a place of their own)
        if !m.contains(p) || self.hud_at(p) != Some(HudHit::Map) {
            return None;
        }
        let (cell, id) = self.under(p);
        let text = self.name_tip_text(cell, id);
        let ink = self.tip_ink();
        // design: S-0213 Import mapping (without the game font no text is drawn: no tip shows)
        let font = self.play.status_font.as_ref()?;
        let pitch = i32::try_from(font.line_pitch()).unwrap_or(i32::MAX);
        let width = |c: u16| font.width(c);
        name_tip::tip(&text, (p.x, p.y), m, (&width, pitch), ink, now)
    }

    /// The tip colour (S-0111 claim 25, S-0411 claim 21).
    fn tip_ink(&self) -> [u8; 3] {
        // spec: S-0111 claim 25 (the tip colour by the local player's side index, S-0005 claim 13a); design: with no side index, the other colour
        self.local_side(self.play.watching())
            .map_or(name_tip::INK_OTHER, name_tip::ink)
    }

    /// The sidebar's screen rectangle and its tip area (S-0411 Terms), in
    /// screen pixels.
    fn sidebar_screen(&self) -> (Rect, Rect) {
        let m = self.map_rect();
        let bar = Rect::new(m.right(), 0, self.screen.0 - m.right(), self.screen.1);
        // design: S-0411 claim 21 (the tip area in screen pixels: our logical tip area at the interface scale, inside the sidebar)
        let area = self.ui.rect(self.layout().tip_area()).intersect(&bar);
        (bar, area)
    }

    /// A sidebar tip of `text` at real time `now`, its box placed by `at`
    /// from its size and the tip area (S-0411 claim 21): laid out and drawn
    /// as the name tip, wrapped at the tip area's width less 8, cut at the
    /// sidebar.
    fn sidebar_tip(
        &self,
        text: &[u16],
        now: i64,
        at: impl FnOnce((i32, i32), Rect) -> (i32, i32),
    ) -> Option<name_tip::Shown> {
        let (bar, area) = self.sidebar_screen();
        // design: S-0213 Import mapping (without the game font no text is drawn: no tip shows)
        let font = self.play.status_font.as_ref()?;
        let pitch = i32::try_from(font.line_pitch()).unwrap_or(i32::MAX);
        let width = |c: u16| font.width(c);
        let wrap = sidebar_tip::wrap_width(area);
        // spec: S-0411 claim 21 (laid out, sized and drawn as S-0111 claims 24 and 25 give, in the tip colour; drawn over the sidebar and cut at its edges)
        name_tip::make(
            text,
            wrap,
            (&width, pitch),
            self.tip_ink(),
            now,
            bar,
            |size| at(size, area),
        )
    }

    /// The local house's icons of the shown tab in the shown slots: the
    /// first shown icon's position and the tab's icons (S-0411 claim 18:
    /// the scroll position held within the settled end).
    fn shown_icons(&self) -> Option<(usize, Vec<hud::Entry>)> {
        let local = self.play.local?;
        let w = &self.play.game.world;
        let es = hud::entries(w, local, self.play.shown_tab());
        let l = self.layout();
        let first = self
            .play
            .scroll
            .min(hud::max_scroll_cols(es.len(), l.rows(), l.cols))
            * l.cols;
        Some((first, es))
    }

    /// The tip of the icon in shown slot `k` at real time `now` (S-0411
    /// claims 20 and 21): `None` for an empty slot.
    fn icon_tip(&self, k: usize, now: i64) -> Option<name_tip::Shown> {
        let (first, es) = self.shown_icons()?;
        // spec: S-0411 claim 20 (Text: an empty slot has no text, and no tip shows there)
        let e = *es.get(first + k)?;
        let text = self.icon_text(e)?;
        let slot = self.ui.rect(self.layout().cameo(k));
        // spec: S-0411 claim 21 (an icon's tip is placed by its slot, not by the pointer)
        self.sidebar_tip(&text, now, |size, area| {
            sidebar_tip::slot_place(slot, size, area)
        })
    }

    /// The text of icon `e`'s tip (S-0411 claim 20): the same in every
    /// state of the icon.
    fn icon_text(&self, e: hud::Entry) -> Option<Vec<u16>> {
        let local = self.play.local?;
        let w = &self.play.game.world;
        self.ensure_name_cache();
        let cache = self.name_cache.borrow();
        match e {
            hud::Entry::Type(t) => {
                live::import_kind(t.kind)?;
                let name = cache
                    .sim_entry(t.kind, t.index)
                    .map_or(&[][..], |entry| entry.display_u16.as_slice());
                // spec: S-0411 claim 20 (the type's price for the local player's house: S-0404 claim 2's P, in its form in parts for a building whose cost pays for units that come with it; Every state the same: the whole price)
                let price = glasnost_sim::econ::production::price(w, local, t);
                let entry = self.entry(sidebar_tip::MONEY_FORMAT, sidebar_tip::MONEY_STAND_IN);
                Some(sidebar_tip::icon_text(entry, name, price))
            }
            hud::Entry::Superweapon(i) => {
                let sw = cache.superweapons.get(i as usize)?;
                // spec: S-0411 claim 20 (Text: for a superweapon icon the superweapon type's display name alone, with no price and with its spaces kept)
                Some(sw.display_u16.clone())
            }
        }
    }

    /// The tip of control `c` for the pointer at `p` at real time `now`
    /// (S-0411 claim 22).
    fn control_tip(&self, c: Control, p: Point, now: i64) -> Option<name_tip::Shown> {
        let local = self.play.local?;
        let w = &self.play.game.world;
        let disabled = || self.fixed_label(sidebar_tip::DISABLED);
        // spec: S-0411 claim 22 (the table: each control's text; the spaces kept)
        let text = match c {
            // spec: S-0411 claim 22 (a tab button: its tab's label; while its tab has no icons, claim 19 frame 2, the disabled line)
            Control::Tab(i) => sidebar_tip::with_disabled(
                self.fixed_label(sidebar_tip::TAB_LABELS[i]),
                hud::entries(w, local, i).is_empty(),
                &disabled(),
            ),
            Control::Scroll(k) => {
                let (_, es) = self.shown_icons()?;
                let l = self.layout();
                // spec: S-0411 claim 22 (the scroll labels; while both buttons are disabled because all of the tab's icons fit, claim 18, the disabled line)
                sidebar_tip::with_disabled(
                    self.fixed_label(sidebar_tip::SCROLL_LABELS[k]),
                    !hud::overflows_cols(es.len(), l.rows(), l.cols),
                    &disabled(),
                )
            }
            Control::Repair => self.fixed_label(sidebar_tip::REPAIR_MODE),
            Control::Sell => self.fixed_label(sidebar_tip::SELL_MODE),
            Control::PowerMeter => {
                // spec: S-0411 claim 22 (the power meter: the house output O and drain D, S-0405 Terms)
                let totals = glasnost_sim::econ::power::totals(w, local);
                let entry = self.entry(sidebar_tip::POWER_DRAIN, sidebar_tip::POWER_STAND_IN);
                sidebar_tip::power_text(entry, totals)
            }
            Control::Options => self.fixed_label(sidebar_tip::OPTIONS),
        };
        // spec: S-0411 claim 22 (placed as S-0111 claim 24 places the name tip, by the pointer, with the tip area in place of the battlefield view)
        self.sidebar_tip(&text, now, |size, area| {
            name_tip::place((p.x, p.y), size, (area.right(), area.bottom()))
        })
    }

    /// The tip of the icon the keyboard focus is on, at real time `now`.
    ///
    /// design: our keyboard focus on the strip keeps the icon tip our
    /// earlier sidebar showed for it: while the focus is shown on a shown
    /// icon and no pointer tip shows, that icon's sidebar tip, placed by its
    /// slot, without the pointer's timing.
    fn choose_focus_tip(&self, now: i64) -> Option<name_tip::Shown> {
        let n = match self.hud_focus.at {
            Some(HudHit::Cameo(n)) if self.hud_focus.shown && !self.play.watching() => n,
            _ => return None,
        };
        let (first, _) = self.shown_icons()?;
        let l = self.layout();
        let k = n.checked_sub(first).filter(|&k| k < l.rows() * l.cols)?;
        self.icon_tip(k, now)
    }

    /// The text of string-table entry `label` that has insertion points
    /// (S-0411 Import mapping): its text, the placeholder when it is
    /// missing, our `stand_in` without a table.
    fn entry(&self, label: &str, stand_in: &str) -> Looked {
        match self.strings.as_ref() {
            Some(t) => match t.find(label.as_bytes()) {
                strings::Found::Text(text) => Looked::Text(text),
                // spec: S-0411 Import mapping (a missing money-format or power entry shows S-0004 claim 17's placeholder alone)
                strings::Found::Missing if t.has_base() => {
                    Looked::Missing(strings::placeholder(label.as_bytes()))
                }
                // design: S-0015 claim 1 (without a base table, show our stand-in even when mod overrides exist)
                strings::Found::Missing => Looked::Text(stand_in.encode_utf16().collect()),
            },
            // design: S-0015 claim 1 (only a game built without an install has no table: our stand-in)
            None => Looked::Text(stand_in.encode_utf16().collect()),
        }
    }

    /// The tip that shows, if any (the name tip or a sidebar tip): its
    /// lines and its box, for checks.
    pub fn name_tip_shown(&self) -> Option<&name_tip::Shown> {
        self.name_tip.shown.as_ref()
    }

    /// The keyboard focus's icon tip that shows, if any, for checks.
    pub fn focus_tip_shown(&self) -> Option<&name_tip::Shown> {
        self.focus_tip.as_ref()
    }

    /// The name tip's text for pointer cell `cell` and pointer object `id`
    /// (S-0111 claims 21 to 23), in text units; empty for no tip.
    pub fn name_tip_text(&self, cell: CellXY, id: Option<ObjectId>) -> Vec<u16> {
        let w = &self.play.game.world;
        let (_, sight) = self.watch_sight();
        let sight = sight.as_ref();
        let local = self.play.local.or_else(|| sight.map(|s| s.house));
        if let Some(h) = local
            && !glasnost_sim::econ::shroud::explored(w, h, cell)
        {
            // spec: S-0111 claim 21 (the shroud label when the pointer cell is not explored by the local player's house, whatever the cell holds)
            return self.fixed_label(SHROUD_LABEL);
        }
        if sight.is_some_and(|s| !s.clear(w, cell) || id.is_some_and(|id| !s.inspect(w, id))) {
            return Vec::new();
        }
        // spec: S-0111 claim 21 (nothing when there is no pointer object)
        let Some(o) = id.and_then(|id| w.obj(id)) else {
            return Vec::new();
        };
        self.ensure_name_cache();
        let cache = self.name_cache.borrow();
        let Some(_kind) = live::import_kind(o.kind).filter(|_| o.kind != SimKind::Terrain) else {
            // spec: S-0111 claim 21 (any other pointer object, such as a terrain object: the display name of the resource kind of the pointer cell's resource overlay, S-0401; nothing without one)
            return glasnost_sim::econ::resource::resource_at(w, cell)
                .and_then(|(t, _)| cache.tiberiums.get(t))
                .map(|e| e.display_u16.clone())
                .unwrap_or_default();
        };
        let own = local.is_some() && o.owner == local;
        if !own {
            // spec: S-0111 claim 21 (another house's object: nothing when fully cloaked and not sensed by the local player's house, S-0516 Terms, also when its owner is allied)
            if glasnost_sim::cloak::fully_cloaked(w, o.id)
                && !glasnost_sim::cloak::senses(w, local, o.id)
            {
                return Vec::new();
            }
            // spec: S-0111 claim 21 and Import mapping (nothing for a type with the invisible flag: Invisible, absent no; a building type whose InvisibleInGame is yes also gets it)
            if cache.sim_entry(o.kind, o.type_index).is_some_and(|e| {
                e.invisible || (o.kind == SimKind::Building && e.invisible_in_game)
            }) {
                return Vec::new();
            }
        }
        self.name_by_kind(&cache, o, own, local)
    }

    /// The name of claim 22 of S-0111 for object `o`, `own` when the local
    /// player owns it. Assumes `cache` has already been validated for this query.
    fn name_by_kind(
        &self,
        cache: &NameCache,
        o: &glasnost_sim::world::Object,
        own: bool,
        local: Option<HouseId>,
    ) -> Vec<u16> {
        let w = &self.play.game.world;
        let own_name = || {
            cache
                .sim_entry(o.kind, o.type_index)
                .map(|e| e.display_u16.clone())
                .unwrap_or_default()
        };
        match o.kind {
            // spec: S-0111 claim 22 (a building or an aircraft: its type's display name; a disguise does not change it)
            SimKind::Building | SimKind::Aircraft | SimKind::Terrain => own_name(),
            SimKind::Infantry => {
                // spec: S-0111 claim 22 (the technician label only for a unit with the technician mark): our engine sets no mark yet, which releases set it being open (S-0111 Open questions)
                // spec: S-0111 claim 22 (the disguise's display name when the unit is disguised and its owner does not ally the local player's house; not S-0516 claim 35's test)
                let allies = own || w.allied(o.owner, local);
                match o.cloak.disguise {
                    Some(d) if !allies => self.disguise_name(cache, d.what),
                    _ => own_name(),
                }
            }
            SimKind::Vehicle => {
                // spec: S-0111 claim 22 (a vehicle that appears disguised to the local player's house, S-0516 claim 35, with a disguise: nothing for a disguise without a house, else the disguise's display name)
                if let Some(d) = o.cloak.disguise
                    && glasnost_sim::cloak::disguise::appears_disguised(w, o.id, local)
                {
                    return if d.house.is_none() {
                        Vec::new()
                    } else {
                        self.disguise_name(cache, d.what)
                    };
                }
                let turret_idx = cache
                    .sim_entry(SimKind::Vehicle, o.type_index)
                    .filter(|e| e.has_turret_tooltips)
                    .and_then(|e| e.import_idx);
                // spec: S-0111 Import mapping (HasTurretTooltips: the turret-tip flag, absent no) and claim 22 (any other turret-tip vehicle: claim 23)
                match turret_idx {
                    Some(i) => self.turret_tip_text(cache, o, i, own_name()),
                    // spec: S-0111 claim 22 (any other vehicle: its type's display name)
                    None => own_name(),
                }
            }
        }
    }

    /// The text of a turret-tip vehicle `o` of import type `idx` whose own
    /// type's display name is `name` (S-0111 claim 23).
    fn turret_tip_text(
        &self,
        cache: &NameCache,
        o: &glasnost_sim::world::Object,
        idx: usize,
        name: Vec<u16>,
    ) -> Vec<u16> {
        let w = &self.play.game.world;
        let import = &self.loaded.import;
        // spec: S-0111 claim 23 (P is the passenger at position 1 of the passenger order, S-0507 claim 3)
        let p = o.transport.passengers.first().and_then(|&p| w.obj(p));
        let modifier = match p.filter(|p| p.kind == SimKind::Infantry) {
            // spec: S-0111 claim 23 (with no passenger, or a P that is not infantry, label A)
            None => self.fixed_label(TIP_LABEL_A),
            Some(p) => {
                // spec: S-0111 Import mapping (UseOwnName: the own-name flag, absent no)
                let (u, p_display) = cache
                    .sim_entry(SimKind::Infantry, p.type_index)
                    .map_or((false, Vec::new()), |e| {
                        (e.use_own_name, e.display_u16.clone())
                    });
                // spec: S-0111 claim 23 (the selected turret index t, S-0105 claim 43, and for a rotating-barrel type by the gunner rules)
                let shown = (w.tick - 1).max(0);
                let t = build::tip_turret_index(w, o.id, shown, import.turret_tables.get(&idx));
                // spec: S-0111 claim 23 (the modifier table: 0 label A; 1 P's name if u, else label B; 2 label C; 3 P's name; any other value, none included, P's name if u, else label A)
                match t {
                    Some(0) => self.fixed_label(TIP_LABEL_A),
                    Some(1) if u => p_display,
                    Some(1) => self.fixed_label(TIP_LABEL_B),
                    Some(2) => self.fixed_label(TIP_LABEL_C),
                    Some(3) => p_display,
                    _ if u => p_display,
                    _ => self.fixed_label(TIP_LABEL_A),
                }
            }
        };
        // spec: S-0111 claim 23 (the modifier, one space, and the vehicle's own type's display name, never its disguise's; an empty modifier or name still leaves the space)
        let mut text = modifier;
        text.push(u16::from(b' '));
        text.extend(name);
        text
    }

    /// The display name of a disguise's type (S-0111 claim 22: that of the
    /// type it copies, which can be a terrain object's or an overlay's).
    fn disguise_name(
        &self,
        cache: &NameCache,
        what: Option<glasnost_sim::cloak::disguise::DisguiseAs>,
    ) -> Vec<u16> {
        use glasnost_sim::cloak::disguise::DisguiseAs;
        let entry = match what {
            Some(DisguiseAs::Infantry(i)) => cache.sim_entry(SimKind::Infantry, i),
            Some(DisguiseAs::Vehicle(i)) => cache.sim_entry(SimKind::Vehicle, i),
            Some(DisguiseAs::Terrain(i)) => cache.sim_entry(SimKind::Terrain, i),
            Some(DisguiseAs::Overlay(i)) => cache.overlays.get(usize::from(i)),
            // spec: S-0004 claim 17 (no type, so no label: empty text)
            None => None,
        };
        entry.map(|e| e.display_u16.clone()).unwrap_or_default()
    }

    /// spec: S-0610 claims 10 and 11. Recheck the viewer and the revision
    /// on every use. Any game write (including a same-tick edit) invalidates
    /// sensor eligibility and endpoints. Dash phase stays on the host clock.
    fn cached_intent_lines(&self) -> std::cell::Ref<'_, [glasnost_sim::psychic::IntentLine]> {
        let viewer = self.play.local;
        let world_rev = self.play.game.revision();
        if self
            .intent_cache
            .borrow()
            .as_ref()
            .is_none_or(|c| c.world_rev != world_rev || c.viewer != viewer)
        {
            #[cfg(test)]
            self.intent_builds.set(self.intent_builds.get() + 1);
            let lines = viewer.map_or_else(Vec::new, |h| {
                glasnost_sim::psychic::intent_lines(self.play.world(), h)
            });
            *self.intent_cache.borrow_mut() = Some(IntentCache {
                viewer,
                world_rev,
                lines,
            });
        }
        std::cell::Ref::map(self.intent_cache.borrow(), |c| {
            c.as_ref().expect("intent cache populated").lines.as_slice()
        })
    }

    fn hud_cache_key(&self, strings_rev: u64) -> HudCacheKey {
        HudCacheKey {
            tick: self.play.world().tick,
            world_rev: self.play.game.revision(),
            art_rev: self.art_rev,
            strings_rev,
            local: self.play.local,
            tab: self.play.tab,
            scroll: self.play.scroll,
            credits: self.play.credits.shown,
            flash: self.play.flash_starts(),
            tool: self.play.tool,
        }
    }

    /// Whether any animated dashed lines (rally points or psychic intent lines)
    /// are currently drawn on the battlefield.
    pub(crate) fn has_active_dashes(&self) -> bool {
        if !self.cached_intent_lines().is_empty() {
            return true;
        }
        let w = &self.play.game.world;
        self.play.selection.iter().any(|&id| {
            let Some(o) = w.obj(id) else { return false };
            if self.observer.sight.as_ref().is_some_and(|s| {
                o.owner != Some(s.house) || o.guard_spot.is_some_and(|t| !s.target(w, t))
            }) {
                return false;
            }
            if o.owner != self.play.eye(id) || !targeting::holds_rally_point(w, id) {
                return false;
            }
            match o.guard_spot {
                Some(glasnost_sim::world::Target::Cell(_)) => true,
                Some(glasnost_sim::world::Target::Object(t)) => w.obj(t).is_some(),
                None => false,
            }
        })
    }

    /// Whether the session requires an immediate redraw (e.g. a deferred tick
    /// frame waiting to be drawn, or unsuppressed pending presentation work).
    pub(crate) fn needs_immediate_redraw(&self) -> bool {
        let unsuppressed = !self.redraw_suppressed();
        let pending_presentation = unsuppressed
            && (self.suppressed_redraw_pending
                || (self.pending_gpu_recheck && !self.gpu_recheck_waiting_retire)
                || self.gpu_retry_redraw_pending
                || self.resources.loaded.live.as_ref().is_some_and(|live| {
                    live.vfx_quality_stale()
                        || live.has_pending_redraw()
                        || live.objects_view_stale()
                        || live.density_stale()
                }));
        self.frame_owed()
            || (!self.play.messages.is_empty() && !self.play.clock_started)
            || pending_presentation
    }

    /// Earliest real-time deadline (host ms) at which a purely visual element
    /// in the session changes without a new tick or input: animated cursor,
    /// dashed rally/intent lines, `s == 0` superweapon countdown blink,
    /// tooltip wait/expiry, or status message expiry.
    pub(crate) fn next_visual_deadline_ms(&self, now_ms: i64) -> Option<i64> {
        let mut best: Option<i64> = None;
        let mut push = |t: i64| {
            best = Some(match best {
                Some(b) => b.min(t),
                None => t,
            });
        };
        // spec: S-0213 claim 25 (status lines expire at display updates, even while paused or unfocused)
        if !self.play.messages.is_empty() {
            if !self.play.clock_started {
                push(now_ms);
            } else if let Some(min_until) = self.play.messages.iter().map(|m| m.until).min() {
                push((min_until + 1) * super::play::CLOCK_MS);
            }
        }
        // spec: S-0512 claim 18 (countdown at s = 0 blinks once per real second)
        if self.countdowns().blinks {
            push(
                self.last_countdown_sec
                    .map_or(now_ms, |sec| (sec + 1).saturating_mul(1000)),
            );
        }
        let stand_still = !self.network && (self.paused || !self.focused);
        if !stand_still {
            // spec: S-0214 claim 22 (animated cursor advances every 4 * 16 = 64 ms)
            if let Some((_, step_clk)) = self.cursor_anim {
                push((step_clk + 4) * 16);
            }
            // spec: S-0610 claim 11 (dashed intent/rally lines advance every DASH_MS)
            if self.has_active_dashes() {
                push(
                    self.last_dash_step
                        .map_or(now_ms, |step| (step + 1).saturating_mul(DASH_MS)),
                );
            }
            // spec: S-0111 claim 20, S-0411 claim 20 (tooltip wait and lifetime)
            if self.tool_tips && !self.paused {
                if let Some(shown) = self.name_tip.shown.as_ref() {
                    push(shown.until);
                } else if let Some(until) = self.tip_wait_until
                    && self.name_tip.due(until)
                {
                    push(until);
                }
            }
        }
        best
    }

    /// The text of a fixed string-table entry `label` (S-0004 claim 17);
    /// without a string table read, the label stands in.
    fn fixed_label(&self, label: &str) -> Vec<u16> {
        strings::resolve(self.strings.as_ref(), Some(label.as_bytes()), label)
    }

    /// The interface over the battlefield image: the image, the
    /// placement preview, our selection markers, the box, messages, the
    /// sidebar, the options menu and the client's `overlay` (notices in the
    /// interface's logical pixels, drawn with the sidebar at its scale).
    pub fn draw(&mut self, overlay: DrawList) -> DrawList {
        self.draw_with_notices(overlay, |_, _| {})
    }

    /// Place notices using this frame's HUD, including a panel that just
    /// opened, resized or moved to accommodate touch controls.
    pub(super) fn draw_with_notices(
        &mut self,
        overlay: DrawList,
        notices: impl FnOnce(&mut DrawList, Option<Rect>),
    ) -> DrawList {
        if !self.picking_frame {
            self.sync_actions();
            self.sync_mod_hud();
        }
        let size = self.screen;
        let m = self.map_rect();
        let mut d = DrawList::new();
        d.image(MAP_IMAGE, m);
        let view = self.view();
        let grid = self.map_grid();
        let f = self.loaded.map.footprint;
        // spec: S-0101 claim 8 (black bands over the battlefield image, taking precedence over S-0110's cover and light; overlays, the cursor, messages and the sidebar drawn after may appear over them)
        for r in outside_local_area(grid.raster, view.origin, local_area_rect(f.width, f.local)) {
            d.fill(grid.crop(r), [0, 0, 0, 255]);
        }
        self.draw_mod_hud_world(&mut d, m, view.origin, grid);
        let world_to_screen = |x: i32, y: i32| grid.screen(x - view.origin.0, y - view.origin.1);
        // Ensure touch placement / superweapon aiming always has a visible
        // target cell before drawing the preview footprint.
        if self.compact.touch_ui && self.tool_aims() && self.aim.is_none() {
            self.aim = Some(self.aim_safe_centre_cell());
        }
        if self.play.selection.is_empty() {
            self.compact.more_open = false;
            self.compact.group_assign = false;
        }
        // Use the same cell and object that a click or keyboard/touch
        // confirmation would send to Play::click_map.
        let aim = self.aim_cell();
        let at = match aim {
            Some(c) => Some((c, self.aim_object(c))),
            None => self
                .pointer
                .filter(|&p| m.contains(p))
                .map(|p| self.under(p)),
        };
        // spec: S-0513 claim 1 (the selection takes precedence and force
        // shield needs an allied building), S-0214 claim 35 (e) (order block).
        if let Tool::Superweapon { sw, .. } = self.play.tool
            && let Some((cell, object)) = at
            && self.play.local.is_some()
            && self.play.selection.is_empty()
            && !self.paused
            && !glasnost_sim::orders::blocked(self.play.world())
            && self.play.sw_offered(sw, self.play.target(object, cell))
        {
            self.ensure_name_cache();
            if let Some(rings) = self.name_cache.borrow().aim_rings.get(sw as usize) {
                let (x, y) = self.aim_centre(cell);
                let centre = world_to_screen(x, y);
                for &(a, b) in rings {
                    ellipse(&mut d, centre, (a + 1, b + 1), SUPERWEAPON_EDGE, m);
                    ellipse(&mut d, centre, (a, b), SUPERWEAPON_INK, m);
                }
            }
        }
        if let Some(c) = aim {
            // Our own mark of the keyboard/touch aim cell (M8 step C3).
            let (x, y) = self.aim_centre(c);
            let (sx, cy) = world_to_screen(x, y);
            // spec: S-0101 F1 (the top corner is 15 pixels above the centre)
            diamond(&mut d, sx, cy - 15, AIM_INK, m);
            if matches!(self.play.tool, Tool::Superweapon { .. }) {
                let ink = colour::ACCENT;
                if m.contains(Point::new(sx, cy)) {
                    d.line((sx - 18, cy), (sx + 18, cy), ink);
                    d.line((sx, cy - 12), (sx, cy + 12), ink);
                    d.frame(Rect::new(sx - 12, cy - 8, 24, 16).intersect(&m), ink);
                }
            }
        }
        if self.route.held
            && let Some(local) = self.play.local
        {
            // spec: S-0213 claim 16g (route points and the routes through them are drawn only while the viewer holds the route-mode key, for the viewer's own house and allied houses; each point with a marker, each holder's route as lines from the holder through its points); design: their look is ours (not studied)
            let hover = self.route_hover();
            let w = &self.play.game.world;
            let at_cell = |c: CellXY| {
                let level = w.cells.cell(c).map_or(0, |x| i32::from(x.level));
                let (qx, qy) = project_lifted(256 * c.x + 128, 256 * c.y + 128, 0);
                world_to_screen(qx, qy - TERRAIN_LIFT * level)
            };
            for (id, cells) in glasnost_sim::routes::drawn(w, local) {
                let Some(o) = w.obj(id) else { continue };
                let (qx, qy) = project_lifted(o.pos.x, o.pos.y, o.pos.z);
                let mut prev = world_to_screen(qx, qy);
                for c in cells {
                    let next = at_cell(c);
                    if m.contains(Point::new(prev.0, prev.1))
                        && m.contains(Point::new(next.0, next.1))
                    {
                        d.line(prev, next, ROUTE_INK);
                    }
                    prev = next;
                }
            }
            for (&n, p) in &w.routes.points {
                if p.house != local && !w.allied(Some(local), Some(p.house)) {
                    continue;
                }
                let c = glasnost_sim::routes::point_cell(w, p);
                let (tx, ty) = cell_top(c.x, c.y);
                let level = w.cells.cell(c).map_or(0, |x| i32::from(x.level));
                let (sx, sy) = world_to_screen(tx, ty - TERRAIN_LIFT * level);
                let ink = if self.route.point == Some(n) {
                    ROUTE_SELECTED_INK
                } else if hover == Some(n) {
                    // spec: S-0213 claim 16b, Click areas (the candidate is highlighted only when a press would take it)
                    ROUTE_HOVER_INK
                } else {
                    ROUTE_POINT_INK
                };
                diamond(&mut d, sx, sy, ink, m);
            }
        }
        // Placement preview (S-0411 claim 10, S-0406).
        if let Some((cell, _)) = at
            && let Some((cells, ok)) = self.play.preview(cell)
        {
            let fill = if ok {
                [60, 220, 80, 110]
            } else {
                [230, 50, 40, 110]
            };
            for &c in &cells {
                let level = self
                    .play
                    .game
                    .world
                    .cells
                    .cell(c)
                    .map_or(0, |x| i32::from(x.level));
                let (tx, ty) = cell_top(c.x, c.y);
                let (sx, sy) = world_to_screen(tx, ty - TERRAIN_LIFT * level);
                diamond(&mut d, sx, sy, fill, m);
            }
            // design: our placement range indicator (M8 A4 round 5 note
            // 34): the ground circle of the type's weapon range around the
            // foundation's centre, projected by S-0101 F1 to an ellipse, at
            // the height of the foundation's first cell.
            if let (Some(range), Some(&first)) = (self.play.placement_range(), cells.first()) {
                let (x0, x1) = cells
                    .iter()
                    .fold((i32::MAX, i32::MIN), |(a, b), c| (a.min(c.x), b.max(c.x)));
                let (y0, y1) = cells
                    .iter()
                    .fold((i32::MAX, i32::MIN), |(a, b), c| (a.min(c.y), b.max(c.y)));
                // spec: S-0307 claim 1 (256 leptons per cell)
                let (lx, ly) = ((x0 + x1 + 1) * 128, (y0 + y1 + 1) * 128);
                let level = self
                    .play
                    .game
                    .world
                    .cells
                    .cell(first)
                    .map_or(0, |x| i32::from(x.level));
                let (qx, qy) = project_lifted(lx, ly, 0);
                let (cx, cy) = world_to_screen(qx, qy - TERRAIN_LIFT * level);
                let (a, b) = range_axes(range);
                ellipse(&mut d, (cx, cy), (a, b), RANGE_INK, m);
            }
        }
        self.draw_order(&mut d);
        // At half scale or smaller even a drawn S-0111 bracket can lose
        // its single-pixel strokes to sampling. Keep the inspector visible.
        let w = &self.play.game.world;
        let plain: Vec<ObjectId> = {
            let ids = self.play.selection.clone();
            let assets = &self.loaded.assets;
            // The canonical world, not the live drawing's copy outside `with_live` (#67).
            match self.loaded.live.as_ref() {
                Some(_) if grid.raster.w < 2 * m.w => ids
                    .into_iter()
                    .filter(|&id| !crate::mapview::live::bracket_drawn(w, assets, id))
                    .collect(),
                _ => ids,
            }
        };
        for id in plain {
            let Some(o) = w.obj(id) else { continue };
            let p = w.reference_point(id);
            let (qx, qy) = project_lifted(p.x, p.y, p.z);
            let (cx, cy) = world_to_screen(qx, qy - 8);
            let (hw, hh) = match o.kind {
                SimKind::Infantry => (8, 14),
                SimKind::Building => {
                    let (fw, fh) = o.foundation;
                    (15 * (fw + fh), 8 * (fw + fh) + 20)
                }
                _ => (16, 14),
            };
            let (hw, hh) = grid.screen(hw, hh);
            brackets(&mut d, cx, cy, hw.max(8), hh.max(8));
        }
        // spec: S-0213 claim 20 (a factory's guard spot is its rally point); design: M8 A4 round 7 note 42 (no spec says what shows it: while one of our factories, cloning buildings or repair depots is selected, a dashed line from it to its rally point and a diamond on the point's cell)
        let mut drew_dashes = false;
        let rally_phase = self.clock_ms.div_euclid(DASH_MS).rem_euclid(2 * DASH) as i32;
        for &id in &self.play.selection {
            let Some(o) = w.obj(id) else { continue };
            if self.observer.sight.as_ref().is_some_and(|s| {
                o.owner != Some(s.house) || o.guard_spot.is_some_and(|t| !s.target(w, t))
            }) {
                continue;
            }
            // design: watch mode (lead request 2026-11-02, an extra not in the original): a selected object's rally point shows as its own house would see it
            if o.owner != self.play.eye(id) || !targeting::holds_rally_point(w, id) {
                continue;
            }
            let (cell, to) = match o.guard_spot {
                Some(glasnost_sim::world::Target::Cell(c)) => (c, None),
                Some(glasnost_sim::world::Target::Object(t)) => match w.obj(t) {
                    Some(t) => (t.pos.cell(), Some(t.pos)),
                    None => continue,
                },
                None => continue,
            };
            drew_dashes = true;
            let level = w.cells.cell(cell).map_or(0, |x| i32::from(x.level));
            let (tx, ty) = cell_top(cell.x, cell.y);
            let (sx, sy) = world_to_screen(tx, ty - TERRAIN_LIFT * level);
            let (_, lift) = grid.screen(0, 15);
            cell_diamond(&mut d, sx, sy, lift, RALLY_POINT_INK, m);
            let end = match to {
                Some(p) => {
                    let (qx, qy) = project_lifted(p.x, p.y, p.z);
                    world_to_screen(qx, qy)
                }
                // The diamond's centre: 15 pixels below its top corner (S-0101 F1).
                None => (sx, sy + lift),
            };
            let p = w.reference_point(id);
            let (qx, qy) = project_lifted(p.x, p.y, p.z);
            dashed(
                &mut d,
                world_to_screen(qx, qy),
                end,
                rally_phase,
                RALLY_INK,
                m,
            );
        }
        // spec: S-0610 claims 10 and 11 (the hostile-intent lines the local player's psychic sensors show: from the unit's firing point to its target's aim point or to its destination, a 3 × 3 square in the unit owner's house colour at both ends, the dashes moving with real time)
        let phase = self.clock_ms.div_euclid(DASH_MS).rem_euclid(2 * DASH) as i32;
        // design: watch mode (lead request 2026-11-02, an extra not in the original): no house's psychic sensors are the viewer's, so no intent line is shown
        {
            let intents = self.cached_intent_lines();
            if !intents.is_empty() {
                drew_dashes = true;
            }
            for l in intents.iter() {
                let screen = |p: glasnost_sim::world::Pos| {
                    let (qx, qy) = project_lifted(p.x, p.y, p.z);
                    world_to_screen(qx, qy)
                };
                let (a, b) = (screen(l.from), screen(l.to));
                let [r, g, bl] = l
                    .owner
                    .and_then(|h| self.house_colours.get(usize::from(h.0)))
                    .copied()
                    .unwrap_or([255, 255, 255]);
                dashed(&mut d, a, b, phase, INTENT_INK, m);
                for (x, y) in [a, b] {
                    let sq = Rect::new(x - 1, y - 1, 3, 3).intersect(&m);
                    if !sq.is_empty() {
                        d.fill(sq, [r, g, bl, 255]);
                    }
                }
            }
        }
        // spec: S-0601 claim 17 (a link line from each controller to each victim in the controller house's colour, from the alternate anchor k mod 5 to the victim raised by its link height; drawn when the controller, a transport carrying it or the victim is selected, or the victim's timer runs; selecting only the carrying transport shows it too, the drawing bug fixed)
        let selected = |id: ObjectId| self.play.selection.contains(&id);
        for l in glasnost_sim::mind::link_lines(w) {
            let carrier = glasnost_sim::transport::riding(w, l.controller);
            if self.observer.sight.as_ref().is_some_and(|s| {
                !s.visible(w, carrier.unwrap_or(l.controller))
                    || !s.visible(w, l.victim)
                    || !s.clear(w, l.from.cell())
                    || !s.clear(w, l.to.cell())
            }) {
                continue;
            }
            if !(l.timer
                || selected(l.controller)
                || selected(l.victim)
                || carrier.is_some_and(selected))
            {
                continue;
            }
            // Our own: no line into or out of cells the local player has not
            // explored (in a watch game, where nothing is shrouded, every line).
            let seen = |p: glasnost_sim::world::Pos| {
                self.play
                    .local
                    .is_none_or(|h| glasnost_sim::econ::shroud::explored(w, h, p.cell()))
            };
            if !(seen(l.from) && seen(l.to)) {
                continue;
            }
            let screen = |p: glasnost_sim::world::Pos| {
                let (qx, qy) = project_lifted(p.x, p.y, p.z);
                world_to_screen(qx, qy)
            };
            let [r, g, bl] = l
                .house
                .and_then(|h| self.house_colours.get(usize::from(h.0)))
                .copied()
                .unwrap_or([255, 255, 255]);
            let (a, b) = (screen(l.from), screen(l.to));
            if m.contains(Point::new(a.0, a.1)) && m.contains(Point::new(b.0, b.1)) {
                d.line(a, b, [r, g, bl, 255]);
            }
        }
        // spec: S-0102 claim 2 (a beacon over the field and the objects).
        if let Some(cell) = self.play.beacon {
            let level = w.cells.cell(cell).map_or(0, |c| i32::from(c.level));
            let (x, y) = cell_top(cell.x, cell.y);
            // spec: S-0101 F1 (the cell centre is 15 pixels below its top)
            let (x, y) = world_to_screen(x, y + 15 - TERRAIN_LIFT * level);
            commands::draw_beacon(&mut d, Point::new(x, y), m);
        }
        // The control rings (S-0601 claim 18) are the live view's animations (`Live::follow_rings`), drawn with the battlefield.
        if let Some(drag) = self.drag
            && drag.active
        {
            // spec: S-0214 claim 18 and claim 34 (b) (the box from the press pixel to its moving endpoint as last updated)
            d.frame(Rect::spanning(drag.press, drag.end), colour::ACCENT);
        }
        self.last_dash_step = drew_dashes.then(|| self.clock_ms.div_euclid(DASH_MS));
        // The interface over the battlefield, in logical pixels at the
        // interface scale.
        let mut ui = DrawList::new();
        let lm = self.layout().overlay_map;
        if let Some(f) = &self.play.failed {
            ui.fill(Rect::new(lm.x, lm.bottom() - 16, lm.w, 16), [0, 0, 0, 200]);
            // design: readable text and display scale (lead's request 2026-11-10)
            ui.text_outlined(lm.x + 4, lm.bottom() - 13, f.clone(), colour::BAD, lm);
        }
        let (blinks, countdowns) = {
            let timers = self.countdowns();
            let (list, bands) = hud::countdown_overlay(&timers.rows, lm, self.clock_ms);
            ui.extend(list);
            (timers.blinks, bands)
        };
        self.last_countdown_sec = blinks.then(|| self.clock_ms.div_euclid(1000));
        let mut ensured_names: Option<u64> = None;
        let local = self.play.local;
        let world = &self.play.game.world;
        let pointer = self.pointer;
        let hover = pointer.map(|p| self.ui.to_ui(p));
        let radar = self.radar.is_some().then_some(RADAR_IMAGE);
        let (hud_list, mut targets) = if self.play.watching() {
            // design: watch mode (lead request 2026-11-02, an extra not in the original): the watch panel in the sidebar's place (or compact mobile watch overlay on phones)
            let strings_rev = *ensured_names.get_or_insert_with(|| self.ensure_name_cache());
            if self.compact.use_compact(self.ui.ui) {
                let (hl, ht, wm) = self.with_watch_model_ensured(strings_rev, |model| {
                    watch::view_compact(
                        model,
                        self.ui.ui,
                        radar,
                        hover,
                        self.compact,
                        self.watch_scroll,
                    )
                });
                self.watch_scroll_metrics = wm;
                self.watch_scroll = wm.clamp(self.watch_scroll);
                (hl, ht)
            } else {
                self.watch_scroll_metrics = glasnost_ui::widget::ScrollMetrics::default();
                self.with_watch_model_ensured(strings_rev, |model| {
                    watch::view(model, self.ui.ui, radar, hover)
                })
            }
        } else {
            self.watch_scroll_metrics = glasnost_ui::widget::ScrollMetrics::default();
            let (populated_groups, active_group) = self.play.quick_groups();
            let commands = self.command_bar();
            let strings_rev = *ensured_names.get_or_insert_with(|| self.ensure_name_cache());
            let hud_key = self.hud_cache_key(strings_rev);
            let buttons = self.buttons;
            let scroll_pressed = self.scroll_pressed();
            let view_box = self.radar_view_box();
            let aim_banner = self.aim_banner_info(&mut ensured_names);
            let hold_toast = self.hold_toast.clone();
            let compact = hud::CompactHud {
                has_selection: !self.play.selection.is_empty(),
                tool_active: self.play.tool != Tool::Select || self.actions.panel.aiming.is_some(),
                box_select: self.compact.box_select && self.play.tool == Tool::Select,
                networked: self.network,
                populated_groups,
                active_group,
                ..self.compact
            };
            let mut slot = self.hud_cache.borrow_mut();
            let need_rebuild = slot.as_ref().is_none_or(|c| c.key != hud_key);
            if need_rebuild {
                let cache = self.name_cache.borrow();
                let display_or_raw = |e: &CachedType| {
                    if e.display_utf8.is_empty() {
                        e.raw.clone()
                    } else {
                        e.display_utf8.clone()
                    }
                };
                let name = |t: TypeRef| {
                    cache
                        .sim_entry(t.kind, t.index)
                        .map(display_or_raw)
                        .unwrap_or_default()
                };
                let ids = &self.icon_ids;
                let (alt_ids, alt_icons) = (&self.alt_icon_ids, &self.alt_icons);
                let art = |t: hud::Entry| {
                    // spec: S-0007 claim 25 (the alternate icon exactly when the type has one, is trainable and the local house has infiltrated the matching factory; chosen each time the sidebar shows the icon)
                    if let hud::Entry::Type(ty) = t
                        && local.is_some_and(|h| {
                            glasnost_sim::structures::spy::alternate_icon(world, h, ty)
                        })
                        && let (Some(&id), Some(img)) = (alt_ids.get(&ty), alt_icons.get(&ty))
                    {
                        return Some((id, 0, img.width() as i32, img.height() as i32));
                    }
                    let &(id, w, h) = ids.get(&t)?;
                    Some((id, 0, w, h))
                };
                let mut model = self.play.hud_model(&name, &art);
                for c in &mut model.cameos {
                    if let hud::Entry::Superweapon(k) = c.entry
                        && let Some(e) = cache.superweapons.get(k as usize)
                    {
                        c.name = display_or_raw(e);
                    }
                }
                *slot = Some(HudModelCache {
                    key: hud_key,
                    model,
                });
            }
            let model = &mut slot.as_mut().expect("hud cache populated").model;
            model.buttons = buttons;
            model.scroll_pressed = scroll_pressed;
            model.view_box = view_box;
            model.aim_banner = aim_banner;
            model.hold_toast = hold_toast;
            model.compact = compact;
            model.commands = commands;
            // spec: S-0410 claim 11 (a beacon over the radar map).
            model.beacon = self.play.beacon.and_then(|cell| {
                let pos = glasnost_sim::world::Pos::centre(cell, 0);
                let (x, y) = self.radar.as_ref()?.marker_pixel(pos)?;
                Some(Point::new(x, y))
            });
            model.radar_overlays =
                self.build_mod_hud_radar_overlay_with(self.observer.sight.as_ref());
            hud::view(model, self.ui.ui, radar, hover)
        };
        ui.extend(hud_list);
        if glasnost_sim::deathmatch::active(world) {
            ui.extend(glasnost_ui::deathmatch::view(
                world,
                local,
                lm,
                hover,
                &mut targets,
            ));
        }
        if let Some(h) = local
            && self.orders_live
            && !self.paused
            && !self.resigned
            && !self.play.replaying
            && (world.mod_actions.is_some() || world.upgrades.is_some())
        {
            if world.mod_actions.is_some() {
                let safe = self.compact.safe.clamp_to(self.ui.ui).inset_rect(Rect::new(
                    0,
                    0,
                    self.ui.ui.0,
                    self.ui.ui.1,
                ));
                let (panel, bindings) = glasnost_ui::mod_actions::view(
                    world,
                    h,
                    lm.intersect(&safe),
                    countdowns,
                    self.actions.panel,
                    glasnost_ui::mod_actions::View {
                        selection: &self.play.selection,
                        pending: self.actions.pending(),
                        purchase: self.upgrade_panel.in_flight,
                        hover,
                    },
                    &mut targets,
                );
                self.actions.drawn(bindings);
                ui.extend(panel);
            } else {
                ui.extend(glasnost_ui::upgrades::view(
                    world,
                    h,
                    lm,
                    countdowns,
                    self.upgrade_panel,
                    hover,
                    &mut targets,
                ));
            }
        }
        let mod_hud_model = if world.mod_hud.is_some() && !self.paused {
            let model = self.build_mod_hud_model();
            let safe = self.compact.safe.clamp_to(self.ui.ui).inset_rect(Rect::new(
                0,
                0,
                self.ui.ui.0,
                self.ui.ui.1,
            ));
            let compact = self.compact.use_compact(self.ui.ui);
            let tracker_hover = (!self.choice_modal_open()).then_some(hover).flatten();
            ui.extend(glasnost_ui::mod_hud::view_tracker(
                lm.intersect(&safe),
                countdowns,
                &model,
                self.mod_hud.panel,
                compact,
                tracker_hover,
                &mut targets,
            ));
            self.mod_hud.mark_drawn();
            Some(model)
        } else {
            self.mod_hud.choice_targets = Targets::new();
            None
        };
        let choice_modal_drawn = !self.paused
            && self.mod_hud.panel.choice_open
            && mod_hud_model
                .as_ref()
                .is_some_and(|m| !m.choices.is_empty());
        self.targets = targets;
        if let Some(font) = &self.play.status_font {
            // The status lines keep the battlefield's pixels: S-0213 claim
            // 25 fixes their width budget and places in screen pixels. On
            // compact layouts keep them below the top status bar.
            let mut status_m = if self.compact.use_compact(self.ui.ui) {
                self.ui.rect(lm).intersect(&m)
            } else {
                m
            };
            let orig_h = status_m.h;
            let mut messages = self.play.messages.as_slice();
            // The newest lines should stay visible while the upgrade,
            // mod action, or overlapping mod HUD panel is open. Retain the
            // full log and its expiry times.
            if !messages.is_empty() {
                if let Some(control) =
                    glasnost_ui::mod_actions::bounds(&self.targets).or_else(|| {
                        self.targets
                            .rect_of(&HudHit::Upgrade(UpgradeAction::Panel))
                            .or_else(|| {
                                self.targets
                                    .rect_of(&HudHit::Upgrade(UpgradeAction::Toggle))
                            })
                    })
                {
                    let sr = self.ui.rect(control);
                    if sr.x < status_m.right() && sr.right() > status_m.x {
                        status_m.h = status_m.h.min((sr.y - status_m.y).max(0));
                    }
                }
                if let Some(hud_r) = glasnost_ui::mod_hud::bounds(&self.targets) {
                    let sr = self.ui.rect(hud_r);
                    if sr.x < status_m.right() && sr.right() > status_m.x {
                        if sr.x > status_m.centre().x {
                            // Right-anchored tracker trims width instead of
                            // collapsing left-aligned status lines.
                            if sr.y < status_m.bottom() && sr.bottom() > status_m.y {
                                status_m.w = status_m.w.min((sr.x - 4 - status_m.x).max(0));
                            }
                        } else if sr.y > status_m.y + status_font::LINE_STEP {
                            status_m.h = status_m.h.min((sr.y - status_m.y).max(0));
                        } else if sr.bottom() < status_m.bottom() {
                            let next_y = (sr.bottom() + 4).min(status_m.bottom());
                            status_m.h = (status_m.bottom() - next_y).max(0);
                            status_m.y = next_y;
                        }
                    }
                }
                if status_m.h < orig_h {
                    let rows = font.painted_rows().min(status_m.h as u64) as i32;
                    let fit = 1 + (status_m.h - rows) / status_font::LINE_STEP;
                    messages = &messages[messages.len().saturating_sub(fit as usize)..];
                }
            }
            status_font::draw(&mut d, font, messages, status_m);
        }
        if self.paused {
            let speed = self.speed_offered().then(|| self.menu_speed());
            let leaves = self.leave_choices();
            let (p, t) = hud::pause_view_safe(
                self.ui.ui,
                self.compact.safe,
                speed,
                self.network,
                &leaves,
                hover,
            );
            ui.extend(p);
            self.pause_targets = t;
            self.pause_focus.mark(&mut ui, &self.pause_targets);
        } else if !choice_modal_drawn {
            self.hud_focus.mark(&mut ui, &self.targets);
        }
        let space =
            if world.upgrades.is_some() || world.mod_actions.is_some() || world.mod_hud.is_some() {
                glasnost_ui::upgrades::notice_area(lm, countdowns, &self.targets)
            } else {
                None
            };
        notices(&mut ui, space);
        if choice_modal_drawn && let Some(ref model) = mod_hud_model {
            let vp = self.compact.safe.clamp_to(self.ui.ui).inset_rect(Rect::new(
                0,
                0,
                self.ui.ui.0,
                self.ui.ui.1,
            ));
            let mut ct = Targets::new();
            ui.extend(glasnost_ui::mod_hud::view_choice_modal(
                vp,
                model,
                self.mod_hud.panel,
                hover,
                &mut ct,
            ));
            self.mod_hud.choice_targets = ct;
            self.mod_hud
                .choice_focus
                .mark(&mut ui, &self.mod_hud.choice_targets);
        } else {
            self.mod_hud.choice_targets = Targets::new();
        }
        ui.extend(overlay);
        d.scaled(self.ui, ui);
        // spec: S-0111 claim 25 (the name tip on top of everything else on the battlefield view, never over the sidebar: kept inside the view) and claim 20 (Options menu: no tip shows while the menu is open); S-0411 claim 21 (a sidebar tip drawn over the sidebar, on top of everything drawn there, cut at the sidebar's edges)
        if let (Some(font), false) = (
            self.play.status_font.as_ref(),
            self.paused || choice_modal_drawn,
        ) {
            for s in self.name_tip.shown.iter().chain(&self.focus_tip) {
                name_tip::draw(&mut d, font, s);
            }
        }
        if let (Some((frame, (hx, hy))), Some(p)) = (self.cursor_shown, pointer) {
            // spec: S-0214 claim 22 (the hot spot coincides with the pointer's input pixel)
            let all = Rect::new(0, 0, size.0, size.1);
            d.sprite(CURSOR_SPRITE, u32::from(frame), p.x - hx, p.y - hy, all);
        }
        d
    }
}

/// The keyboard cell's step in a screen direction (`dx`, `dy`: one of
/// them −1 or +1): to the neighbouring cell half a diamond that way. S-0101
/// F1 puts cell (x, y)'s top corner at (30(x − y), 15(x + y)), so a step in
/// x moves (+30, +15) and a step in y (−30, +15); a screen direction
/// alternates between the two diagonal neighbours on its side, by the
/// parity of x + y, so that the steps reach every cell and each undoes the
/// opposite one.
fn aim_step(c: CellXY, dx: i32, dy: i32) -> CellXY {
    // spec: S-0101 F1 (a cell's top corner projects to (30(x − y), 15(x + y)))
    let even = (c.x + c.y).rem_euclid(2) == 0;
    let (x, y) = match (dx.signum(), dy.signum(), even) {
        // Right: down-right from an even cell, up-right from an odd one.
        (1, _, true) => (1, 0),
        (1, _, false) => (0, -1),
        // Left: down-left from an even cell, up-left from an odd one.
        (-1, _, true) => (0, 1),
        (-1, _, false) => (-1, 0),
        // Down: down-left from an even cell, down-right from an odd one.
        (0, 1, true) => (0, 1),
        (0, 1, false) => (1, 0),
        // Up: up-left from an even cell, up-right from an odd one.
        (0, -1, true) => (-1, 0),
        (0, -1, false) => (0, -1),
        _ => (0, 0),
    };
    CellXY::new(c.x + x, c.y + y)
}

/// A filled cell diamond with its top corner at (x, y): 60 × 30 pixels
/// (S-0101 F1), drawn as one-pixel rows, clipped to `clip`.
fn diamond(d: &mut DrawList, x: i32, y: i32, rgba: [u8; 4], clip: Rect) {
    cell_diamond(d, x, y, 15, rgba, clip);
}

fn cell_diamond(d: &mut DrawList, x: i32, y: i32, lift: i32, rgba: [u8; 4], clip: Rect) {
    // spec: S-0101 F1 (a cell's diamond: 60 × 30 pixels below its top corner)
    for row in 0..2 * lift {
        let half = if row < lift {
            2 * row + 2
        } else {
            2 * (2 * lift - row)
        };
        let r = Rect::new(x - half, y + row, 2 * half, 1).intersect(&clip);
        if !r.is_empty() {
            d.fill(r, rgba);
        }
    }
}

/// The intent line's dash and gap length, pixels (our own look; S-0610
/// claim 11 leaves the pattern open).
// nocite: our own presentation of S-0610 claim 11's dash pattern
const DASH: i64 = 4;
/// Real milliseconds per pixel of dash movement (our own look).
// nocite: our own presentation of S-0610 claim 11's real-time dash animation
const DASH_MS: i64 = 60;
/// The intent line's ink (our own; S-0610 open question on the line colour).
// nocite: our own line colour, S-0610 leaves its animation unspecified
const INTENT_INK: [u8; 4] = [230, 60, 60, 255];

/// The keyboard cell's mark (our own; the interface's focus colour, veiled).
// nocite: our own client setting (keyboard aiming)
const AIM_INK: [u8; 4] = [96, 208, 255, 90];
/// The type-select tap limit: the longest hold that is a tap, whole
/// milliseconds.
pub const TYPE_SELECT_TAP_MS: i64 = 500; // spec: S-0214 Constants (type-select tap limit: 500 milliseconds; a release at most 500 after the press is a tap)
/// The name tip's shroud label: a fixed string-table entry identifier.
const SHROUD_LABEL: &str = "TXT_SHADOW"; // spec: S-0111 Import mapping (string table TXT_SHADOW: the shroud label of claim 21, a fixed entry identifier)
/// Label A of a turret-tip vehicle's modifier.
const TIP_LABEL_A: &str = "Tip:Rocket"; // spec: S-0111 Import mapping (string table Tip:Rocket: label A of claim 23)
/// Label B of a turret-tip vehicle's modifier.
const TIP_LABEL_B: &str = "Tip:MachineGun"; // spec: S-0111 Import mapping (string table Tip:MachineGun: label B of claim 23)
/// Label C of a turret-tip vehicle's modifier.
const TIP_LABEL_C: &str = "Tip:Repair"; // spec: S-0111 Import mapping (string table Tip:Repair: label C of claim 23)

/// The group repeat interval: a *select group* press less than this after
/// the last one that selected the group can be a repeat, milliseconds.
pub const GROUP_REPEAT_MS: i64 = 800; // spec: S-0214 Constants (group repeat interval: 800 milliseconds of real time, less than counts)

/// Where the pointer is for the tips: the battlefield view (S-0111's name
/// tip), a place of the sidebar (S-0411 claims 20 to 22), or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipPlace {
    /// The battlefield view.
    View,
    /// A place of the sidebar.
    Bar(sidebar_tip::Place),
    /// Outside the window's game screen, or the watch panel: no tip.
    Off,
}

/// The type-select role's key (S-0214 claim 32): whether it is held, the
/// time of the press that holds it, and the reach the last tap left.
#[derive(Clone, Copy, Debug, Default)]
struct TypeSelect {
    held: bool,
    pressed: i64,
    reach: Reach,
}

/// Route mode's interface state (S-0213 claims 16, 16e and 16g): whether
/// its key is held, the selected route point, the tick of the last
/// refusal cue, what the left press of the click under way does with the
/// points under it, and whether the local house's defeat has ended route
/// mode for good.
#[derive(Clone, Copy, Debug, Default)]
struct RouteMode {
    held: bool,
    point: Option<u32>,
    cue_tick: Option<i32>,
    pressed: Option<glasnost_sim::routes::Press>,
    ended: bool,
}

/// What a click with the type-select role held does (S-0214 claim 32).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeldClick {
    /// *Select*: the type replaces the selection.
    Select,
    /// *Toggle select* on an unselected object: the type joins.
    Add,
    /// *Toggle select* on a selected object: the type leaves.
    Remove,
}

/// A control-group command (S-0214 claim 33; its default keys, S-0213
/// claim 22).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupCommand {
    /// The digit alone: select the group.
    Select,
    /// Shift and the digit: add the group to the selection.
    Add,
    /// Ctrl and the digit: make the group from the selection.
    Make,
    /// Alt and the digit: select the group and centre the view on it.
    Centre,
}

/// Route lines' ink (our own look; S-0213 claim 16g leaves it open).
// nocite: our own look of route lines, not studied (S-0213 claim 16g)
const ROUTE_INK: [u8; 4] = [120, 230, 120, 230];
/// A route point marker's ink (our own look).
// nocite: our own look of route point markers, not studied (S-0213 claim 16g)
const ROUTE_POINT_INK: [u8; 4] = [120, 230, 120, 110];
/// The line from a selected factory to its rally point (our own look).
// nocite: our own presentation of a rally point (M8 A4 round 7 note 42; no spec draws it)
const RALLY_INK: [u8; 4] = [255, 230, 80, 255];
/// The rally point's cell (our own look).
// nocite: our own presentation of a rally point (M8 A4 round 7 note 42; no spec draws it)
pub(crate) const RALLY_POINT_INK: [u8; 4] = [255, 230, 80, 90];
/// The selected route point's ink (our own look).
// nocite: our own look of the selected route point, not studied (S-0213 claim 16g)
const ROUTE_SELECTED_INK: [u8; 4] = [255, 255, 140, 160];
/// The highlighted route point's ink: the one a press would take (our own
/// look).
// nocite: our own look of the highlighted route point, not studied (S-0213 claim 16g)
const ROUTE_HOVER_INK: [u8; 4] = [255, 255, 255, 200];

/// A right click while the route-mode key is held and nothing is selected
/// clears the point selection only when its release is less than this many
/// screen pixels from its press on each axis (S-0213 claim 16h).
const ROUTE_RIGHT_CLICK_BOUND: i32 = 4; // spec: S-0213 claim 16h (the point selection is cleared only by a right click whose release is less than 4 screen pixels from its press on each axis; a bound of its own, apart from the drag bound)

/// The placement range indicator's ink (our own).
// nocite: our own colour for the placement range indicator
const RANGE_INK: [u8; 4] = [255, 230, 80, 200];

// nocite: our own violet targeting outline and its dark edge (Q-3493)
pub(super) const SUPERWEAPON_INK: [u8; 4] = [151, 92, 255, 245];
const SUPERWEAPON_EDGE: [u8; 4] = [38, 12, 72, 210];

/// The selected type's cursor circles, independent of the radius of
/// any effect. Resolve them once with the other display fields.
fn superweapon_rings(
    import: &glasnost_convert::Import,
    i: usize,
    quirks: &glasnost_rules::quirks::Quirks,
) -> Vec<(i32, i32)> {
    use glasnost_ini::value::{Decimal, DecimalField, decimal_converted};
    // spec: S-0513 Import mapping (Range in cells, single precision, absent
    // zero), S-0003 claims 6 to 8 (decimals and percentages).
    let kind = Kind::Superweapons;
    let raw = build::rule(import, kind, i, b"Range").unwrap_or_default();
    let Decimal::Value { value, .. } = decimal_converted(
        raw,
        DecimalField::Single,
        quirks.chop_rounding,
        quirks.decimal_conversion_rounding,
    ) else {
        return Vec::new();
    };
    let range = f32::from_bits(value.bits as u32);
    if !range.is_finite() || range <= 0.0 {
        return Vec::new();
    }
    // spec: S-0513 Import mapping (LineMultiplier subdivisions per cell,
    // absent or non-positive gives a single circle).
    let per_cell = build::rule_int(import, kind, i, b"LineMultiplier", 0).max(0) as f32;
    // design: Q-3493. Include the exact outer radius even for a partial
    // interval. Bound the work for extreme custom rules.
    const LIMIT: usize = 64;
    let steps = range * per_cell;
    let count = (steps.ceil() as usize).clamp(1, LIMIT);
    let mut rings = Vec::with_capacity(count);
    for n in 1..=count {
        let cells = if n == count {
            range
        } else if steps > LIMIT as f32 {
            range * (n as f32 / count as f32)
        } else {
            n as f32 / per_cell
        };
        // spec: S-0307 claim 1 (256 leptons per cell), S-0101 F1.
        let axes = range_axes((cells * 256.0) as i32);
        if axes.1 > 0 && rings.last() != Some(&axes) {
            rings.push(axes);
        }
    }
    rings
}

/// The half-axes in pixels of the screen ellipse of a ground circle of
/// `range` leptons. S-0101 F1 puts a ground point (X, Y) at
/// (30(X − Y) / 256, 15(X + Y) / 256), so a circle of radius R becomes an
/// ellipse with half-axes 30·√2·R / 256 and 15·√2·R / 256.
fn range_axes(range: i32) -> (i32, i32) {
    let r = u128::from(range.max(0).unsigned_abs());
    // spec: S-0101 F1 (30 and 15 pixels per 256 leptons along the projected axes)
    let half = |k: u128| (glasnost_num::geom::isqrt(2 * (k * r) * (k * r)) / 256) as i32;
    (half(30), half(15))
}

/// An ellipse outline centred at `c` with half-axes `ab`, as short lines;
/// lines outside `clip` are left out.
fn ellipse(d: &mut DrawList, c: (i32, i32), ab: (i32, i32), rgba: [u8; 4], clip: Rect) {
    let (a, b) = ab;
    if a <= 0 || b <= 0 {
        return;
    }
    // design: sample a quadrant by angle so even the steep ends are
    // round, then reflect it. Always include all four extreme pixels.
    let steps = a.min(32);
    let mut prev = (a, 0);
    for i in 1..=steps {
        let angle = std::f64::consts::FRAC_PI_2 * f64::from(i) / f64::from(steps);
        let (sin, cos) = angle.sin_cos();
        let next = (
            (f64::from(a) * cos).round() as i32,
            (f64::from(b) * sin).round() as i32,
        );
        for (dx, dy) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
            let p = (c.0 + dx * prev.0, c.1 + dy * prev.1);
            let q = (c.0 + dx * next.0, c.1 + dy * next.1);
            if clip.contains(Point::new(p.0, p.1)) && clip.contains(Point::new(q.0, q.1)) {
                d.line(p, q, rgba);
            }
        }
        prev = next;
    }
}

/// A dashed line from `a` to `b`: dashes of [`DASH`] pixels with gaps of the
/// same length, shifted along the line by `phase` pixels; dashes outside
/// `clip` are left out.
fn dashed(d: &mut DrawList, a: (i32, i32), b: (i32, i32), phase: i32, rgba: [u8; 4], clip: Rect) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.abs().max(dy.abs());
    if len == 0 {
        return;
    }
    let at = |t: i32| (a.0 + dx * t / len, a.1 + dy * t / len);
    let step = 2 * DASH as i32;
    let mut t = phase - step;
    while t < len {
        let (s, e) = (t.max(0), (t + DASH as i32).min(len));
        if s < e {
            let (p, q) = (at(s), at(e));
            let inside = |(x, y): (i32, i32)| clip.contains(Point::new(x, y));
            if inside(p) && inside(q) {
                d.line(p, q, rgba);
            }
        }
        t += step;
    }
}

/// Our corner brackets around a point (presentation only, no spec).
fn brackets(d: &mut DrawList, cx: i32, cy: i32, hw: i32, hh: i32) {
    let ink = [255, 230, 80, 255];
    let arm = hw.min(hh) / 2;
    for (sx, sy) in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let (x, y) = (cx + sx * hw, cy + sy * hh);
        d.line((x, y), (x - sx * arm, y), ink);
        d.line((x, y), (x, y - sy * arm), ink);
    }
}

/// The sidebar icons, the alternate icons and the cursor art of a game.
type Art = (
    BTreeMap<hud::Entry, IndexedImage>,
    BTreeMap<TypeRef, IndexedImage>,
    Option<Box<CursorArt>>,
);

/// The imported cursor image and palette (S-0214 claim 22, Import
/// mapping).
struct CursorArt {
    bytes: Vec<u8>,
    /// The full canvas, pixels.
    size: (i32, i32),
    palette: [u8; 1024],
}

impl CursorArt {
    /// Frame `f` decoded on the full canvas.
    fn frame(&self, f: u16) -> Option<IndexedImage> {
        Shp::parse(&self.bytes)
            .ok()?
            .decode_on_canvas(usize::from(f))
            .ok()
    }
}

#[cfg(test)]
impl Session {
    /// Gives the session a synthetic cursor image of `frames` frames of
    /// `w` × `h` pixels, each filled with colour 1 (tests only).
    pub(crate) fn set_test_cursor(&mut self, frames: u16, (w, h): (u16, u16)) {
        use glasnost_fmt::shp::{ShpWriter, WriteFrame};
        let image = IndexedImage::new(u32::from(w), u32::from(h), vec![1; usize::from(w * h)])
            .expect("a synthetic cursor frame");
        let bytes = ShpWriter {
            width: w,
            height: h,
            frames: (0..frames)
                .map(|_| WriteFrame {
                    x: 0,
                    y: 0,
                    image: image.clone(),
                    compression: 1,
                })
                .collect(),
        }
        .write();
        self.cursor_art = Some(Box::new(CursorArt {
            bytes,
            size: (i32::from(w), i32::from(h)),
            palette: [0; 1024],
        }));
    }

    /// The battlefield cursor frame drawn this frame, if any (tests only).
    pub(crate) fn cursor_frame(&self) -> Option<u16> {
        self.cursor_shown.map(|(f, _)| f)
    }
}

/// The cursor palette's file as the session keeps it (S-0111 claim 19a,
/// S-0005 claim 22): one copy, shared by the cursor images (S-0214), the
/// wrench and the bomb icon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CursorPaletteKeep {
    /// `quirks.art_cache_never_invalidated` on: the copy read once when the
    /// install was mounted, before any game (`None`: not found then), used
    /// by every game of the session.
    Session(Option<Vec<u8>>),
    /// The switch off: resolved and read afresh at the start of each game.
    #[default]
    EachGame,
}

impl CursorPaletteKeep {
    /// The keep at program start, under the mounted install's switch.
    pub async fn at_program_start(vfs: &Vfs) -> Self {
        if vfs.game_options().quirks.art_cache_never_invalidated {
            // spec: S-0111 claim 19a, S-0005 claim 22 (switch on: read once when the program starts, before any game)
            Self::Session(read_file(vfs, CURSOR_PALETTE).await)
        } else {
            // spec: S-0111 claim 19a (switch off: nothing kept; each game reads it afresh)
            Self::EachGame
        }
    }

    /// The cursor palette file a game starting on `vfs` uses.
    pub async fn for_game(&self, vfs: &Vfs) -> Option<Vec<u8>> {
        match self {
            // spec: S-0111 claim 19a (switch on: the program-start copy, across games, a replaced file not followed)
            Self::Session(kept) => kept.clone(),
            // spec: S-0111 claim 19a, S-0005 claim 22 (switch off: resolved and read afresh at the start of each game)
            Self::EachGame => read_file(vfs, CURSOR_PALETTE).await,
        }
    }
}

/// A file resolved by S-0005 and read; `None` when it is not found or
/// cannot be read.
async fn read_file(vfs: &Vfs, name: &[u8]) -> Option<Vec<u8>> {
    let r = vfs.resolve_bytes(name)?;
    vfs.read_resolved(&r).await.ok()
}

/// Reads the cursor image; with the game's cursor palette file `palette`,
/// the cursor art. `None` when either is missing (no replacement is
/// specified, so the system pointer stays).
async fn read_cursor(vfs: &Vfs, palette: Option<&[u8]>) -> Option<CursorArt> {
    // spec: S-0214 Import mapping (cursor image MOUSE.SHA, resolved by S-0005, a sprite image; cursor palette MOUSEPAL.PAL, S-0103)
    let bytes = read_file(vfs, b"MOUSE.SHA").await?;
    let shp = Shp::parse(&bytes).ok()?;
    let size = (i32::from(shp.width), i32::from(shp.height));
    // spec: S-0111 claim 19a (the same cursor palette, through S-0103 claim 1's load rule)
    let pal = crate::mapview::combat::cursor_palette(
        palette?,
        &glasnost_render::palette::PaletteQuirks::default(),
    )?;
    Some(CursorArt {
        bytes,
        size,
        palette: pal.to_rgba8(),
    })
}

/// Reads and decodes frame 0 of every buildable type's sidebar icon
/// (S-0007 claims 22 and 25: the main icon; the alternate one needs
/// infiltration, which no skirmish of M5b has).
/// The icon palette's 5-6-5 pixels as the painter's RGBA (S-0103 claim 13:
/// what a packed pixel shows; entry 0 is transparent through the sprite).
fn icon_rgba(p: &[u16; 256]) -> [u8; 1024] {
    let mut out = [0u8; 1024];
    for (dst, &c) in out.as_chunks_mut::<4>().0.iter_mut().zip(p.iter()) {
        let (r, g, b) = glasnost_render::compose::expand565(c);
        *dst = [r, g, b, 255];
    }
    out
}

/// The first frame of an icon file on its canvas, when it decodes to a
/// non-empty image.
async fn icon_frame(vfs: &Vfs, file: &str) -> Option<IndexedImage> {
    let r = vfs.resolve(file)?;
    let bytes = vfs.read_resolved(&r).await.ok()?;
    // frame 0 on its canvas (interim, Q-0275)
    Shp::parse(&bytes)
        .ok()
        .and_then(|s| s.decode_on_canvas(0).ok())
        .filter(|i| i.width() > 0 && i.height() > 0)
}

async fn read_icons(
    vfs: &Vfs,
    loaded: &Loaded,
) -> (
    BTreeMap<hud::Entry, IndexedImage>,
    BTreeMap<TypeRef, IndexedImage>,
) {
    let mut out = BTreeMap::new();
    let mut alt = BTreeMap::new();
    let Some(rules) = loaded.rules.as_deref() else {
        return (out, alt);
    };
    for kind in [
        SimKind::Building,
        SimKind::Vehicle,
        SimKind::Infantry,
        SimKind::Aircraft,
    ] {
        let count = match kind {
            SimKind::Building => rules.buildings.len(),
            SimKind::Vehicle => rules.vehicles.len(),
            SimKind::Infantry => rules.infantry.len(),
            _ => rules.aircraft.len(),
        } as u32;
        for index in 0..count {
            let name = live::type_name(rules, kind, index);
            let Some(ik) = live::import_kind(kind) else {
                continue;
            };
            let Some(i) = build::find_type(&loaded.import, ik, &live::name_bytes(&name)) else {
                continue;
            };
            // spec: S-0007 claim 25 (the alternate icon: the file the art lookup resolved, frame 0 on its canvas, no placeholder)
            if let Some(file) = loaded
                .import
                .arts
                .get(&(ik, i))
                .and_then(|a| a.alt_icon.as_ref())
                && let Ok(text) = std::str::from_utf8(file)
                && let Some(img) = icon_frame(vfs, text).await
            {
                alt.insert(TypeRef { kind, index }, img);
            }
            let Some(file) = loaded
                .import
                .arts
                .get(&(ik, i))
                .and_then(|a| a.icon.as_ref())
            else {
                continue;
            };
            let Ok(text) = std::str::from_utf8(file) else {
                continue;
            };
            let Some(r) = vfs.resolve(text) else { continue };
            let Ok(bytes) = vfs.read_resolved(&r).await else {
                continue;
            };
            // spec: S-0007 claim 22 (the main icon file); frame 0 on its canvas (interim, Q-0275)
            if let Some(img) = Shp::parse(&bytes)
                .ok()
                .and_then(|s| s.decode_on_canvas(0).ok())
                .filter(|i| i.width() > 0 && i.height() > 0)
            {
                out.insert(hud::Entry::Type(TypeRef { kind, index }), img);
            }
        }
    }
    for (i, t) in rules.superweapons.types.iter().enumerate() {
        // spec: S-0007 claim 31 (the sidebar icon name, the type name by default, ‖ .shp; no theater handling or generic fallback)
        let name = t
            .sidebar_image
            .as_deref()
            .or_else(|| {
                loaded
                    .import
                    .superweapon_alias_icon(i)
                    .and_then(|b| std::str::from_utf8(b).ok())
            })
            .unwrap_or(&t.name);
        // spec: S-0007 claim 31 (cut to 24 bytes)
        let cut = &name.as_bytes()[..name.len().min(24)];
        let file = format!("{}.shp", String::from_utf8_lossy(cut));
        // spec: S-0007 claim 31 (an unresolved file uses the placeholder XXICON.SHP, as for the main icon)
        let img = match icon_frame(vfs, &file).await {
            Some(img) => Some(img),
            None => icon_frame(vfs, "XXICON.SHP").await,
        };
        if let Some(img) = img {
            out.insert(hud::Entry::Superweapon(i as u32), img);
        }
    }
    (out, alt)
}

/// Reads optional true-colour HD cameos from `glasnost-hd.mix` for all
/// buildable types and superweapons.
async fn read_hd_base_icons(
    vfs: &Vfs,
    loaded: &Loaded,
) -> BTreeMap<hud::Entry, (std::sync::Arc<image::RgbaImage>, u8)> {
    let Some(rules) = loaded.rules.as_deref() else {
        return BTreeMap::new();
    };
    let mut requests: Vec<(hud::Entry, String)> = Vec::new();
    for kind in [
        SimKind::Building,
        SimKind::Vehicle,
        SimKind::Infantry,
        SimKind::Aircraft,
    ] {
        let count = match kind {
            SimKind::Building => rules.buildings.len(),
            SimKind::Vehicle => rules.vehicles.len(),
            SimKind::Infantry => rules.infantry.len(),
            _ => rules.aircraft.len(),
        } as u32;
        for index in 0..count {
            let name = live::type_name(rules, kind, index);
            let Some(ik) = live::import_kind(kind) else {
                continue;
            };
            let Some(i) = build::find_type(&loaded.import, ik, &live::name_bytes(&name)) else {
                continue;
            };
            let Some(file) = loaded
                .import
                .arts
                .get(&(ik, i))
                .and_then(|a| a.icon.as_ref())
            else {
                continue;
            };
            if let Ok(text) = std::str::from_utf8(file) {
                requests.push((hud::Entry::Type(TypeRef { kind, index }), text.to_owned()));
            }
        }
    }
    for (i, t) in rules.superweapons.types.iter().enumerate() {
        let name = t
            .sidebar_image
            .as_deref()
            .or_else(|| {
                loaded
                    .import
                    .superweapon_alias_icon(i)
                    .and_then(|b| std::str::from_utf8(b).ok())
            })
            .unwrap_or(&t.name);
        let cut = &name.as_bytes()[..name.len().min(24)];
        let file = format!("{}.shp", String::from_utf8_lossy(cut));
        requests.push((hud::Entry::Superweapon(i as u32), file));
    }
    let (scale, loaded_icons) = crate::hd::load_icons(vfs, requests).await;
    if scale <= 1 {
        return BTreeMap::new();
    }
    loaded_icons
        .into_iter()
        .map(|(entry, img)| (entry, (img, scale)))
        .collect()
}

/// The drawing uses the game's world only inside [`Session::with_live`].
/// Leave it the same small placeholder between swaps (#149), without
/// constructing or cloning a second populated world (#557).
fn placeholder(w: &glasnost_sim::world::World) -> glasnost_sim::world::World {
    glasnost_sim::world::World {
        tick: w.tick,
        rng: w.rng.clone(),
        map_rng: w.map_rng.clone(),
        game_speed: w.game_speed,
        next_id: w.next_id,
        orders_blocked_through: w.orders_blocked_through,
        acquisitions: w.acquisitions,
        theater: w.theater,
        map_flags: w.map_flags,
        pathfinder: w.pathfinder,
        rules: w.rules.clone(),
        catalogue: w.catalogue.clone(),
        census: None,
        after_turn_pass: false,
        trace: Default::default(),
        gameplay_events: None,
        upgrades: None,
        mod_actions: None,
        mod_hud: None,
        failed_mod_actions: Vec::new(),
        gameplay_ext: None,
        v2_id_reserve: false,
        gameplay_object_cap: None,
        scripted_secondary_ops: 0,
        scripted_creations: 0,
        houses: Default::default(),
        objects: Default::default(),
        update: Default::default(),
        cells: glasnost_sim::cells::Cells::new(glasnost_map::CellGrid::new(
            glasnost_map::Footprint::new(0, 0, [0; 4]),
        )),
        projectiles: Default::default(),
        scaled_spawn_delay: Default::default(),
        flying: Default::default(),
        spawned: Default::default(),
        effects: Default::default(),
        notes: Default::default(),
        econ: Default::default(),
        cloak: Default::default(),
        sw: Default::default(),
        temporal: Default::default(),
        mind: Default::default(),
        crates: Default::default(),
        strike: Default::default(),
        radiation: Default::default(),
        gas: Default::default(),
        waves: Default::default(),
        pieces: Default::default(),
        discs: Default::default(),
        walkers: Default::default(),
        mutation: Default::default(),
        drain: Default::default(),
        routes: Default::default(),
        domination: Default::default(),
        depot_anims: Default::default(),
        anims: Default::default(),
        lighting: Default::default(),
        triggers: Default::default(),
        start_marks: Default::default(),
        jump_slots: Default::default(),
        threat: Default::default(),
        leftovers: Default::default(),
        regions: Default::default(),
        scratch: Default::default(),
        locomotion_under_way: Default::default(),
        death_chain: Default::default(),
    }
}

/// spec: S-0009, S-0202, S-0412. The same setup, seeds, initial seats
/// and replay as a fresh game, including after both AIs start thinking.
#[cfg(test)]
#[test]
fn assembly_moves_the_loaders_world_and_keeps_the_same_game() {
    use glasnost_ai::fixture;
    let setup = fixture::setup(7);
    let loaded = Loaded::bare(
        fixture::map(),
        fixture::rules(),
        fixture::catalogue(),
        &setup,
    )
    .unwrap();
    let live = loaded.live.as_ref().unwrap();
    let houses = live.world.houses.as_ptr();
    let mut reference = Game::new(
        live.rules.clone(),
        &loaded.map,
        "synthetic",
        live.world.catalogue_arc(),
        setup,
    )
    .unwrap();
    let mut session = Session::bare(loaded, "synthetic".into(), None).unwrap();
    let game = &mut session.play.game;
    assert_eq!(game.world.houses.as_ptr(), houses);
    assert_eq!(game.save(), reference.save());
    for _ in 0..32 {
        game.step();
        reference.step();
    }
    assert_eq!(game.state_hash(), reference.state_hash());
    assert_eq!(game.save(), reference.save());
}

/// The parts of the battlefield rectangle `m`, showing world pixels from
/// `origin`, that S-0101 claim 8 makes black: on each oversized axis, the
/// pixels beyond that axis's interval of the local area's world-pixel
/// rectangle `local` (x, y, width, height). The bands of both axes form a
/// union, so the corners are covered when both are oversized.
fn outside_local_area(m: Rect, origin: (i32, i32), local: (i32, i32, i32, i32)) -> Vec<Rect> {
    let (lx, ly, lw, lh) = local;
    let mut out = Vec::new();
    // spec: S-0101 F5 (an axis is oversized when M < m: 60·V_w < W horizontally, 30·V_h + 135 < H vertically) and claim 8 (non-oversized axes gain no clipping)
    if lw < m.w {
        // spec: S-0101 claim 8, F5 (left inclusive, right exclusive)
        let x0 = (lx - origin.0 + m.x).clamp(m.x, m.right());
        let x1 = (lx + lw - origin.0 + m.x).clamp(m.x, m.right());
        out.push(Rect::new(m.x, m.y, x0 - m.x, m.h));
        out.push(Rect::new(x1, m.y, m.right() - x1, m.h));
    }
    if lh < m.h {
        // spec: S-0101 claim 8, F5 (top inclusive, bottom exclusive; the rectangle is not shifted to the oversized centre)
        let y0 = (ly - origin.1 + m.y).clamp(m.y, m.bottom());
        let y1 = (ly + lh - origin.1 + m.y).clamp(m.y, m.bottom());
        out.push(Rect::new(m.x, m.y, m.w, y0 - m.y));
        out.push(Rect::new(m.x, y1, m.w, m.bottom() - y1));
    }
    out.retain(|r| r.w > 0 && r.h > 0);
    out
}

#[cfg(test)]
mod local_area_tests {
    use super::*;

    // spec: S-0101 F5 (a limited view that is not oversized lies inside the local area: nothing is masked) and claim 8 (an oversized view centred on it: the margins on both sides are black)
    #[test]
    fn only_an_oversized_view_has_margins() {
        let m = Rect::new(0, 0, 640, 400);
        let local = (-780, 495, 1560, 795);
        assert!(outside_local_area(m, (-780, 495), local).is_empty());
        assert!(outside_local_area(m, (140, 890), local).is_empty());
        let wide = Rect::new(0, 0, 2000, 400);
        let margins = outside_local_area(wide, (-1000, 600), local);
        assert_eq!(
            margins,
            vec![Rect::new(0, 0, 220, 400), Rect::new(1780, 0, 220, 400)]
        );
    }

    // spec: S-0101 claim 8 (left and top inclusive, right and bottom exclusive: the first pixel outside each interval is black, the last inside is not)
    #[test]
    fn the_band_boundaries_follow_the_rectangle() {
        let local = (-780, 495, 1560, 795);
        let wide = Rect::new(10, 20, 2000, 400);
        let bands = outside_local_area(wide, (-1000, 600), local);
        let black = |x: i32, y: i32| bands.iter().any(|r| r.contains(Point { x, y }));
        // world column c is at screen x = c + 1000 + 10
        let screen = |c: i32| c + 1010;
        assert!(black(screen(-781), 100));
        assert!(!black(screen(-780), 100));
        assert!(!black(screen(-780 + 1560 - 1), 100));
        assert!(black(screen(-780 + 1560), 100));
    }

    // spec: S-0101 claim 8 (with both axes oversized the black region is the union of the horizontal and vertical bands, corners included; non-oversized axes gain no clipping)
    #[test]
    fn both_axes_give_the_union_and_one_axis_clips_only_itself() {
        let local = (-780, 495, 1560, 795);
        let big = Rect::new(0, 0, 2000, 1000);
        let bands = outside_local_area(big, (-1000, 400), local);
        let black = |x: i32, y: i32| bands.iter().any(|r| r.contains(Point { x, y }));
        // world (x, y) is at screen (x + 1000, y − 400)
        assert!(black(0, 0), "top-left corner");
        assert!(black(1999, 999), "bottom-right corner");
        assert!(black(1000 - 780, 495 - 400 - 1), "just above the rectangle");
        assert!(
            !black(1000 - 780, 495 - 400),
            "the rectangle's top-left pixel"
        );
        assert!(black(1000, 495 + 795 - 400), "just below the rectangle");
        // Wide but not tall: a view hanging past the rectangle's top is not clipped vertically.
        let wide = Rect::new(0, 0, 2000, 400);
        let bands = outside_local_area(wide, (-1000, 400), local);
        assert!(bands.iter().all(|r| r.h == 400), "{bands:?}");
    }
}

#[cfg(test)]
mod cursor_palette_tests {
    use std::rc::Rc;

    use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
    use glasnost_vfs::{GameOptions, GameQuirks, MemSource, PickedFile};

    use super::*;

    /// A mounted install whose main archive holds `palette` as the cursor
    /// palette (or none), searched under `quirks`. The bytes are invented.
    fn install(palette: Option<&[u8]>, quirks: GameQuirks) -> Vfs {
        let mut files = vec![(id_hash("filler.ini"), b"[Filler]\n".to_vec())];
        if let Some(p) = palette {
            files.push((id_hash("mousepal.pal"), p.to_vec()));
        }
        let main = MixWriter {
            layout: WriteLayout::Plain,
            files,
        }
        .write();
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![PickedFile {
            path: "ra2md.mix".into(),
            source: Rc::new(MemSource(main)),
        }]));
        pollster::block_on(vfs.mount_startup(GameOptions {
            quirks,
            ..GameOptions::default()
        }));
        vfs
    }

    fn off() -> GameQuirks {
        GameQuirks {
            art_cache_never_invalidated: false,
            ..GameQuirks::default()
        }
    }

    /// spec: S-0111 claim 19a and scenario OV14 palette part c with its engine fixture (switch on:
    /// read once when the program starts, before any game, so a palette replaced between games is
    /// not followed; switch off: resolved and read afresh at the start of each game, so the second
    /// game takes the replacement), S-0005 claim 22
    #[test]
    fn cursor_palette_lifetime_follows_the_switch() {
        let first = vec![1u8; 768];
        let second = vec![2u8; 768];
        // Switch on (the default): both games take the program-start copy.
        let start = install(Some(&first), GameQuirks::default());
        let keep = pollster::block_on(CursorPaletteKeep::at_program_start(&start));
        assert_eq!(keep, CursorPaletteKeep::Session(Some(first.clone())));
        assert_eq!(
            pollster::block_on(keep.for_game(&start)),
            Some(first.clone())
        );
        let replaced = install(Some(&second), GameQuirks::default());
        assert_eq!(
            pollster::block_on(keep.for_game(&replaced)),
            Some(first.clone())
        );
        // Switch off: nothing kept; each game reads the file present at its start.
        let start = install(Some(&first), off());
        let keep = pollster::block_on(CursorPaletteKeep::at_program_start(&start));
        assert_eq!(keep, CursorPaletteKeep::EachGame);
        assert_eq!(pollster::block_on(keep.for_game(&start)), Some(first));
        let replaced = install(Some(&second), off());
        assert_eq!(pollster::block_on(keep.for_game(&replaced)), Some(second));
    }

    /// spec: S-0111 claim 19a and scenario OV14 palette part d (switch on: the read happens at
    /// start-up, so a palette that appears after it does not reach the games; with none found
    /// then, no game has one: the missing-file case), S-0111 Import mapping (MOUSEPAL.PAL,
    /// resolved by S-0005)
    #[test]
    fn cursor_palette_is_read_at_program_start() {
        let start = install(None, GameQuirks::default());
        let keep = pollster::block_on(CursorPaletteKeep::at_program_start(&start));
        assert_eq!(keep, CursorPaletteKeep::Session(None));
        let later = install(Some(&[7u8; 768]), GameQuirks::default());
        assert_eq!(pollster::block_on(keep.for_game(&later)), None);
        // With the switch off the later game finds it.
        let later = install(Some(&[7u8; 768]), off());
        assert_eq!(
            pollster::block_on(CursorPaletteKeep::EachGame.for_game(&later)),
            Some(vec![7u8; 768])
        );
    }
}

#[cfg(test)]
mod aim_tests {
    use super::*;

    /// A ground circle of one cell's radius projects to an ellipse of
    /// 30·√2 by 15·√2 pixels, and the drawn outline passes through its
    /// four extreme points. spec: S-0101 F1 (30 and 15 pixels per 256 leptons)
    #[test]
    fn the_range_ellipse_follows_the_projection() {
        assert_eq!(range_axes(256), (42, 21));
        assert_eq!(range_axes(2560), (424, 212));
        assert_eq!(range_axes(0), (0, 0));
        let mut d = DrawList::new();
        let clip = Rect::new(0, 0, 1000, 1000);
        ellipse(&mut d, (500, 500), (42, 21), RANGE_INK, clip);
        let ends: Vec<(i32, i32)> = d
            .prims
            .iter()
            .filter_map(|p| match p {
                glasnost_ui::draw::Prim::Line { from, to, .. } => Some([*from, *to]),
                _ => None,
            })
            .flatten()
            .collect();
        for p in [(458, 500), (542, 500), (500, 479), (500, 521)] {
            assert!(ends.contains(&p), "{p:?}");
        }
        assert!(
            ends.iter()
                .all(|&(x, y)| (458..=542).contains(&x) && (479..=521).contains(&y))
        );
    }

    /// The keyboard cell's steps go the screen's way, reach every cell and
    /// undo each other. spec: S-0101 F1 (a cell's top corner projects to (30(x − y), 15(x + y)))
    #[test]
    fn keyboard_cell_steps_follow_the_screen_and_reach_every_cell() {
        let top = |c: CellXY| cell_top(c.x, c.y);
        let dirs = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        for x in 0..4 {
            for y in 0..4 {
                let c = CellXY::new(x, y);
                let (sx, sy) = top(c);
                for (dx, dy) in dirs {
                    let to = aim_step(c, dx, dy);
                    let (tx, ty) = top(to);
                    // Half a diamond the arrow's way.
                    if dx != 0 {
                        assert_eq!(tx - sx, 30 * dx, "{c:?} {dx}");
                        assert_eq!((ty - sy).abs(), 15);
                    } else {
                        assert_eq!(ty - sy, 15 * dy, "{c:?} {dy}");
                        assert_eq!((tx - sx).abs(), 30);
                    }
                    assert_eq!(aim_step(to, -dx, -dy), c, "the opposite step undoes it");
                }
            }
        }
        // Two steps right or down move a whole diamond straight that way.
        let c = CellXY::new(5, 2);
        let r = aim_step(aim_step(c, 1, 0), 1, 0);
        assert_eq!(top(r), (top(c).0 + 60, top(c).1));
        let d = aim_step(aim_step(c, 0, 1), 0, 1);
        assert_eq!(top(d), (top(c).0, top(c).1 + 30));
        // Every neighbouring cell is at most three steps away, from a cell
        // of either parity.
        for c in [CellXY::new(5, 2), CellXY::new(5, 3)] {
            let mut reached = std::collections::BTreeSet::from([(c.x, c.y)]);
            for _ in 0..3 {
                let now: Vec<_> = reached.iter().copied().collect();
                for (x, y) in now {
                    for (dx, dy) in dirs {
                        let n = aim_step(CellXY::new(x, y), dx, dy);
                        reached.insert((n.x, n.y));
                    }
                }
            }
            for (dx, dy) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
            ] {
                assert!(reached.contains(&(c.x + dx, c.y + dy)), "{c:?} {dx} {dy}");
            }
        }
    }

    #[test]
    #[ignore = "perf probe for perf/ui-app-loop"]
    fn perf_probe_ui_app_loop() {
        use glasnost_ai::fixture;
        use glasnost_sim::econ::TypeRef;
        use glasnost_sim::econ::shroud;
        use glasnost_sim::econ::tech::Icon;
        use glasnost_sim::rules::Kind as SKind;
        use glasnost_sim::testkit;
        use glasnost_ui::watch::Action;
        use glasnost_ui::watch::Vision;
        use std::hint::black_box;
        use std::time::Instant;

        // 1. hud::model with 30 cameos and ~600 objects
        let rules = fixture::rules();
        let map = fixture::map();
        let cat = fixture::catalogue();
        let mut setup = fixture::setup(7);
        setup.houses[0].ai = false;
        let loaded = Loaded::bare(map.clone(), rules.clone(), cat.clone(), &setup).unwrap();
        let mut s = Session::bare(loaded, "probe".into(), None).unwrap();
        {
            let w = &mut s.play.game.world;
            for i in 0..300 {
                let c = fixture::at((i % 20) - 10, (i / 20) - 7);
                testkit::spawn(w, SKind::Vehicle, "GUNNER", (i % 2) as u8, c, 0);
            }
            for i in 0..300 {
                let c = fixture::at((i % 20) - 10, (i / 20) - 7);
                let tid = glasnost_sim::objects::create(w, SKind::Terrain, 0, None);
                if let Some(o) = w.obj_mut(tid) {
                    o.pos = glasnost_sim::world::Pos::centre(c, 0);
                    o.on_map = true;
                }
            }
            // Populate 30 cameos on tab 3 (units) + tab 0 (buildings)
            let b_count = w.rules().buildings.len() as u32;
            let v_count = w.rules().vehicles.len() as u32;
            let icons = &mut w.houses[0].econ.tech.icons[0];
            icons.clear();
            for i in 0..30u32 {
                let t = if i % 2 == 0 {
                    TypeRef {
                        kind: SKind::Building,
                        index: i % b_count.max(1),
                    }
                } else {
                    TypeRef {
                        kind: SKind::Vehicle,
                        index: i % v_count.max(1),
                    }
                };
                icons.push(Icon { t, cost: 500 });
            }
        }
        let rules_arc = s.play.game.world.rules_arc();
        let name_fn = |t: TypeRef| live::type_name(&rules_arc, t.kind, t.index);
        let art_fn = |_: hud::Entry| None;
        let n = 200;
        let t0 = Instant::now();
        for _ in 0..n {
            black_box(s.play.hud_model(&name_fn, &art_fn));
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("PERF hud_model_30cameos_600objs: {us:.1} us/call");

        // Warm the actual session's HUD cache and leave its inputs alone.
        black_box(s.draw(DrawList::new()));
        let hud_key = s.hud_cache_key(s.ensure_name_cache());
        let t0 = Instant::now();
        for _ in 0..n {
            black_box(s.draw(DrawList::new()));
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        assert!(s.hud_cache.borrow().as_ref().unwrap().key == hud_key);
        println!("WARM session_draw_unchanged_30cameos_600objs: {us:.1} us/call");

        // 2. group_digits with 40 grouped units across 4 groups
        {
            let own_ids: Vec<ObjectId> = s
                .play
                .game
                .world
                .objects
                .values()
                .filter(|o| o.owner == Some(HouseId(0)) && o.on_map && o.kind == SKind::Vehicle)
                .take(40)
                .map(|o| o.id)
                .collect();
            for g in 1..=4 {
                s.play.selection = own_ids[(g - 1) * 10..g * 10].to_vec();
                s.play.make_group(g);
            }
        }
        let n = 1000;
        let t0 = Instant::now();
        for _ in 0..n {
            black_box(s.play.group_digits());
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("PERF play_group_digits_40units: {us:.1} us/call");

        // 3. Session::pick stationary non-tick with 300 terrain + 300 vehicles
        let p = s.map_rect().centre();
        s.begin_frame();
        let _ = s.under(p);
        s.end_frame();
        let n = 200;
        let t0 = Instant::now();
        for _ in 0..n {
            s.begin_frame();
            black_box(s.under(p));
            s.end_frame();
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("PERF session_pick_stationary_600objs: {us:.1} us/call");

        // 4. Watch mode: watch_model & Radar::watch_rgba (Player + Fog)
        setup.houses[0].ai = true;
        let loaded_w = Loaded::bare(map, rules, cat, &setup).unwrap();
        let mut sw = Session::bare(loaded_w, "probe-watch".into(), None).unwrap();
        {
            let w = &mut sw.play.game.world;
            for i in 0..300 {
                let c = fixture::at((i % 20) - 10, (i / 20) - 7);
                testkit::spawn(w, SKind::Vehicle, "GUNNER", (i % 2) as u8, c, 0);
            }
            shroud::area_reveal(
                w,
                HouseId(0),
                glasnost_sim::world::Pos::centre(fixture::at(0, 0), 0),
                20,
            );
        }
        sw.step();
        sw.watch_number(1);
        let n = 200;
        let t0 = Instant::now();
        for _ in 0..n {
            black_box(sw.watch_model());
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("PERF watch_model_300objs: {us:.1} us/call");

        let n = 50;
        let t0 = Instant::now();
        for _ in 0..n {
            black_box(sw.radar_rgba());
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("PERF radar_watch_rgba_player_300objs: {us:.1} us/call");

        sw.watch_action(Action::Vision(Vision::Fog), None);
        let t0 = Instant::now();
        for _ in 0..n {
            black_box(sw.radar_rgba());
        }
        let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
        println!("PERF radar_watch_rgba_fog_300objs: {us:.1} us/call");

        // spec: S-0410 claims 7 and 8. Move a shown vehicle between
        // distinct pixels every sample, keeping the image allocation.
        let unit = sw
            .play
            .world()
            .objects
            .values()
            .find(|o| o.owner == Some(HouseId(0)) && o.on_map && o.kind == SKind::Vehicle)
            .unwrap()
            .id;
        let positions = [-4, 4].map(|x| glasnost_sim::world::Pos::centre(fixture::at(x, 10), 0));
        let mut rgba = Vec::new();
        for (vision, label) in [(Vision::Player, "player"), (Vision::Fog, "fog")] {
            sw.watch_action(Action::Vision(vision), None);
            assert_eq!(
                sw.observer.sight.as_ref().unwrap().fog(),
                vision == Vision::Fog
            );
            sw.play.game.world.obj_mut(unit).unwrap().pos = positions[0];
            let first = sw.radar_rgba().unwrap();
            sw.play.game.world.obj_mut(unit).unwrap().pos = positions[1];
            assert!(sw.radar_rgba_into(&mut rgba));
            assert!(rgba != first, "{label} radar must show the move");
            let capacity = rgba.capacity();
            let t0 = Instant::now();
            for i in 0..n {
                sw.play.game.world.obj_mut(unit).unwrap().pos = positions[i % 2];
                black_box(sw.radar_rgba_into(&mut rgba));
                black_box(&rgba);
            }
            let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            assert_eq!(rgba.len(), first.len());
            assert_eq!(rgba.capacity(), capacity);
            println!("WARM radar_rgba_into_{label}_moving_300objs: {us:.1} us/call");
        }
    }
}

/// The screen position of a route point's place, in battlefield pixels
/// (S-0213 claim 16b, *Click areas*): an object's projected position, or
/// a cell's centre lifted by its level.
fn place_screen(
    w: &glasnost_sim::world::World,
    p: &glasnost_sim::routes::RoutePoint,
) -> (i32, i32) {
    if let glasnost_sim::world::Target::Object(id) = p.place
        && let Some(o) = w.obj(id)
    {
        return project_lifted(o.pos.x, o.pos.y, o.pos.z);
    }
    let c = glasnost_sim::routes::point_cell(w, p);
    let level = w.cells.cell(c).map_or(0, |x| i32::from(x.level));
    let (x, y) = glasnost_render::projection::cell_centre(c.x, c.y);
    let (qx, qy) = project_lifted(x, y, 0);
    (qx, qy - TERRAIN_LIFT * level)
}

#[cfg(test)]
pub(super) mod cache_and_deadline_tests {
    use std::sync::Arc;

    use glasnost_ai::fixture;
    use glasnost_convert::inputs::{InputFile, Inputs};
    use glasnost_convert::{ImportOptions, convert};
    use glasnost_sim::econ::production::{Hold, Item, Line, LineKind};
    use glasnost_sim::econ::tech::Icon;
    use glasnost_sim::rules::{Behaviour, Kind as SKind, SimRules};
    use glasnost_sim::testkit;
    use glasnost_sim::world::Target;

    use super::*;
    use crate::game::play::GroupMark;

    pub(in crate::game) fn make_import(ini: &str) -> glasnost_convert::Import {
        let base = InputFile {
            name: "rules.ini".into(),
            origin: "test".into(),
            bytes: ini.as_bytes().to_vec(),
        };
        convert(
            &Inputs {
                base: Some(base),
                ..Default::default()
            },
            &ImportOptions::default(),
        )
    }

    fn bare_session(rules: Arc<SimRules>, watch: bool) -> Session {
        let mut setup = fixture::setup(7);
        setup.houses[0].ai = watch;
        let loaded =
            Loaded::bare(fixture::map(), rules, fixture::catalogue(), &setup).expect("bare load");
        Session::bare(loaded, "test".into(), None).expect("bare session")
    }

    // spec: S-0005 claim 16a. The game selects its own list once the
    // network driver attaches. Press feedback follows the actual target.
    #[test]
    fn command_bar_uses_the_match_list_and_tracks_an_unreleased_press() {
        use hud::Command;
        let mut s = bare_session(fixture::rules(), false);
        s.command_lists = [
            Some(Arc::from([Command::Plan])),
            Some(Arc::from([Command::Beacon])),
        ];
        let _ = s.draw(DrawList::new());
        let plan = HudHit::Command(Command::Plan);
        let beacon = HudHit::Command(Command::Beacon);
        let p = s.ui.rect(s.targets.rect_of(&plan).unwrap()).centre();
        assert_eq!(s.targets.rect_of(&beacon), None);
        s.pointer_down(Button::Left, p);
        assert_eq!(s.command_bar().pressed, Some(Command::Plan));
        s.pointer_moved(s.map_rect().centre());
        assert_eq!(s.command_bar().pressed, None);
        s.pointer_moved(p);
        assert_eq!(s.command_bar().pressed, Some(Command::Plan));
        s.abandon_press();
        assert_eq!(s.command_bar().pressed, None);
        s.network = true;
        let _ = s.draw(DrawList::new());
        assert_eq!(s.hud_at(p), Some(beacon));
        assert_eq!(s.targets.rect_of(&plan), None);
    }

    /// Optional art registers without a legacy cameo, across painter
    /// recreation. Preserve the alternate-icon path (S-0007 claim 25).
    #[test]
    fn modern_icon_registration_uses_its_own_dimensions() {
        let mut s = bare_session(fixture::rules(), false);
        let ty = TypeRef {
            kind: SKind::Vehicle,
            index: 0,
        };
        s.icons.clear();
        s.alt_icons
            .insert(ty, IndexedImage::new(4, 4, vec![2; 16]).unwrap());
        s.loaded.assets.modern.icons.insert(
            ty,
            Arc::new(image::RgbaImage::from_pixel(
                37,
                19,
                image::Rgba([6, 90, 120, 255]),
            )),
        );
        for _ in 0..2 {
            let mut painter = Painter::with_side(256);
            s.register_art(&mut painter);
            assert_eq!(s.icon_ids[&hud::Entry::Type(ty)], (PACK_ICONS, 37, 19));
            assert!(painter.has_sprite(PACK_ICONS, 0));
            assert!(painter.has_sprite(s.alt_icon_ids[&ty], 0));
        }
        // A failed allocation must not leave the previous painter's id.
        s.icons.insert(
            hud::Entry::Type(ty),
            IndexedImage::new(2, 3, vec![3; 6]).unwrap(),
        );
        let mut painter = Painter::with_side(256);
        painter.palettes.resize(2016, [0; 1024]);
        s.register_art(&mut painter);
        assert_eq!(s.icon_ids[&hud::Entry::Type(ty)], (ICON_SPRITES, 2, 3));
    }

    // design: a custom art pack can accompany a side with a framed grid.
    // Fit its whole image without cropping, even when the frame changes.
    #[test]
    fn modern_icons_fit_the_registered_sidebar_frame() {
        let mut s = bare_session(fixture::rules(), false);
        let ty = TypeRef {
            kind: SKind::Vehicle,
            index: 0,
        };
        s.loaded.assets.modern.icons.insert(
            ty,
            Arc::new(image::RgbaImage::from_pixel(
                68,
                52,
                image::Rgba([6, 90, 120, 255]),
            )),
        );
        for (frames, size) in [(1, (62, 47)), (0, (68, 52))] {
            s.buttons.shell[1] = Some(hud::ButtonImage {
                id: 21,
                size: (hud::SIDEBAR_W, 50),
                frames,
            });
            let mut painter = Painter::with_side(256);
            s.register_art(&mut painter);
            let (id, w, h) = s.icon_ids[&hud::Entry::Type(ty)];
            assert_eq!(id, PACK_ICONS);
            assert_eq!((w, h), size);
            let r = s.layout().cameo(0);
            assert!(w <= r.w && h <= r.h);
        }
    }

    /// spec: S-0004 claim 17. Ordinary frames and ticks use the same
    /// resolved names until a real change to the string table.
    #[test]
    fn name_cache_survives_ticks_marks_and_hud_draws() {
        let table = |name: &str| {
            strings::StringTable::new(vec![(
                b"Name:Gunner".to_vec(),
                name.encode_utf16().collect(),
            )])
        };
        for watch in [false, true] {
            let mut s = bare_session(fixture::rules(), watch);
            s.loaded.import =
                make_import("[VehicleTypes]\n0=GUNNER\n[GUNNER]\nUIName=Name:Gunner\n");
            let index = s
                .play
                .world()
                .rules()
                .index_of(SKind::Vehicle, "GUNNER")
                .unwrap();
            s.set_strings(Some(table("Tank")));
            let check = |s: &Session, name: &str| {
                let cache = s.name_cache.borrow();
                let entry = cache.sim_entry(SKind::Vehicle, index).unwrap();
                assert!(Arc::ptr_eq(
                    cache.rules.as_ref().unwrap(),
                    &s.play.world().rules_arc()
                ));
                assert_eq!(entry.display_utf8, name);
                (cache.strings_rev, entry.display_utf8.as_ptr())
            };
            let original = check(&s, "Tank");
            for _ in 0..3 {
                let tick = s.play.world().tick;
                s.step();
                assert_ne!(s.play.world().tick, tick);
                for _ in 0..2 {
                    let rev = s.play.game.revision();
                    s.begin_frame();
                    s.update_marks();
                    s.draw(DrawList::new());
                    s.end_frame();
                    assert_eq!(s.play.game.revision(), rev);
                    assert_eq!(check(&s, "Tank"), original);
                }
            }
            s.strings = Some(table("Renamed Tank"));
            assert_ne!(s.ensure_name_cache(), original.0);
            check(&s, "Renamed Tank");
        }
    }

    /// spec: S-0004 claim 17, S-0111 claims 21 and 22, S-0512 claim 18 (replacing the import
    /// metadata or string table while keeping the same SimRules updates cached display names,
    /// countdown labels, and tooltip visibility flags).
    #[test]
    fn name_cache_invalidates_on_import_and_string_changes() {
        let mut rs = fixture::ruleset();
        for t in rs.sim.superweapons.values_mut() {
            t.show_timer = Some(true);
        }
        let rules = Arc::new(SimRules::new(&rs, "synthetic-name-cache"));
        let mut s = bare_session(rules, false);
        let me = s.play.me();
        let at = fixture::at(0, 0);
        glasnost_sim::econ::shroud::area_reveal(
            &mut s.play.game.world,
            me,
            glasnost_sim::world::Pos::centre(at, 0),
            6,
        );
        let enemy = testkit::spawn(&mut s.play.game.world, SKind::Vehicle, "GUNNER", 1, at, 0);
        glasnost_sim::superweapons::charge::permanent_grant(&mut s.play.game.world, me, 0);

        // Warm NameCache against the empty bare import.
        assert_eq!(s.countdown_rows()[0].name, "");
        assert!(s.name_tip_text(at, Some(enemy)).is_empty());

        // Replace `loaded.import` while keeping the identical SimRules Arc.
        s.loaded.import = make_import(
            "[SuperWeaponTypes]\n0=MEGATON\n[VehicleTypes]\n0=GUNNER\n\
             [MEGATON]\nUIName=Name:Strike\n\
             [GUNNER]\nUIName=Name:Gunner\nInvisible=yes\n",
        );
        s.strings = Some(strings::StringTable::new(vec![
            (
                b"Name:Strike".to_vec(),
                "First Strike".encode_utf16().collect(),
            ),
            (
                b"Name:Gunner".to_vec(),
                "Enemy Tank".encode_utf16().collect(),
            ),
        ]));
        assert_eq!(s.countdown_rows()[0].name, "First Strike");
        assert!(
            s.name_tip_text(at, Some(enemy)).is_empty(),
            "Invisible=yes hides enemy vehicle tip"
        );

        // Direct string mutation with identical labels and different text.
        s.strings = Some(strings::StringTable::new(vec![
            (
                b"Name:Strike".to_vec(),
                "Second Strike".encode_utf16().collect(),
            ),
            (
                b"Name:Gunner".to_vec(),
                "Renamed Tank".encode_utf16().collect(),
            ),
        ]));
        assert_eq!(s.countdown_rows()[0].name, "Second Strike");

        // Replace `loaded.import` again with the same type counts: clear UIName on MEGATON
        // and remove Invisible=yes on GUNNER.
        s.loaded.import = make_import(
            "[SuperWeaponTypes]\n0=MEGATON\n[VehicleTypes]\n0=GUNNER\n\
             [MEGATON]\n\
             [GUNNER]\nUIName=Name:Gunner\n",
        );
        assert_eq!(s.countdown_rows()[0].name, "");
        assert_eq!(
            s.name_tip_text(at, Some(enemy)),
            "Renamed Tank".encode_utf16().collect::<Vec<u16>>()
        );

        // Large string table (> 64 entries) updated through `set_strings`.
        let mut big: Vec<(Vec<u8>, Vec<u16>)> = (0..80)
            .map(|i| {
                (
                    format!("N:EXTRA_{i}").into_bytes(),
                    format!("Extra {i}").encode_utf16().collect(),
                )
            })
            .collect();
        big.push((
            b"Name:Gunner".to_vec(),
            "Big Table Tank".encode_utf16().collect(),
        ));
        s.set_strings(Some(strings::StringTable::new(big.clone())));
        assert_eq!(
            s.name_tip_text(at, Some(enemy)),
            "Big Table Tank".encode_utf16().collect::<Vec<u16>>()
        );
        // A direct table replacement with only the final text changed must
        // invalidate the same cache, independent of the allocator or table size.
        big.last_mut().unwrap().1 = "Updated".encode_utf16().collect();
        s.strings = Some(strings::StringTable::new(big));
        assert_eq!(
            s.name_tip_text(at, Some(enemy)),
            "Updated".encode_utf16().collect::<Vec<u16>>()
        );
    }

    #[test]
    fn mod_string_overrides_apply_to_units_superweapons_and_labels() {
        let mut rs = fixture::ruleset();
        for t in rs.sim.superweapons.values_mut() {
            t.show_timer = Some(true);
        }
        let rules = Arc::new(SimRules::new(&rs, "synthetic-mod-strings"));
        let mut s = bare_session(rules, false);
        let me = s.play.me();
        let at = fixture::at(0, 0);
        glasnost_sim::econ::shroud::area_reveal(
            &mut s.play.game.world,
            me,
            glasnost_sim::world::Pos::centre(at, 0),
            6,
        );
        // Empty import simulates a newly added JSONC type (import_idx == None).
        let unit = testkit::spawn(&mut s.play.game.world, SKind::Vehicle, "GUNNER", 1, at, 0);
        glasnost_sim::superweapons::charge::permanent_grant(&mut s.play.game.world, me, 0);

        let base = strings::StringTable::new(vec![(
            b"TXT_SHADOW".to_vec(),
            "Shroud".encode_utf16().collect(),
        )]);
        let ov = strings::ModStrings::parse(
            serde_json::json!({
                "schema": 1,
                "labels": {"TXT_SHADOW": "Uncharted"},
                "units": {
                    "vehicle:GUNNER": "Relay Rover",
                    "building:GUNNER": "Relay Depot",
                    "superweapon:MEGATON": "Orbital Pulse"
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();

        s.set_strings(Some(base.with_overrides(&ov)));
        assert_eq!(
            s.name_tip_text(at, Some(unit)),
            "Relay Rover".encode_utf16().collect::<Vec<u16>>()
        );
        assert_eq!(s.countdown_rows()[0].name, "Orbital Pulse");
        assert_eq!(
            s.strings.as_ref().unwrap().find(b"TXT_SHADOW"),
            strings::Found::Text("Uncharted".encode_utf16().collect())
        );

        // Removing overrides (turning mods off) restores the untouched base table.
        s.set_strings(Some(base));
        assert_eq!(s.countdown_rows()[0].name, "");
        assert_eq!(
            s.strings.as_ref().unwrap().find(b"TXT_SHADOW"),
            strings::Found::Text("Shroud".encode_utf16().collect())
        );

        // Override-only table (no base .csf) falls back to stand_in in Session::entry.
        s.set_strings(Some(strings::StringTable::from_overrides(&ov)));
        assert_eq!(
            s.entry("TXT_SHADOW", "StandIn"),
            Looked::Text("Uncharted".encode_utf16().collect())
        );
        assert_eq!(
            s.entry("UNMAPPED_ENTRY", "StandIn"),
            Looked::Text("StandIn".encode_utf16().collect())
        );
    }

    #[test]
    fn watch_model_uses_mod_country_display_names() {
        let mut s = bare_session(fixture::rules(), true);
        let raw_country = s.play.game.world.rules().country_names
            [s.play.game.world.houses[0].country as usize]
            .clone();
        let ov = strings::ModStrings::parse(
            serde_json::json!({
                "schema": 1,
                "countries": {
                    raw_country.clone(): "Display Realm"
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        s.set_strings(Some(strings::StringTable::from_overrides(&ov)));
        assert_eq!(s.watch_model().houses[0].country, "Display Realm");

        s.set_strings(None);
        assert_eq!(s.watch_model().houses[0].country, raw_country);
    }

    #[test]
    fn cameo_names_use_mod_strings_and_track_strings_rev() {
        let rs = fixture::ruleset();
        let sw_name = rs.sim.superweapons.keys().next().unwrap().clone();
        let rules = Arc::new(SimRules::new(&rs, "synthetic-cameo-strings"));
        let mut s = bare_session(rules, false);
        let me = s.play.me();
        let gunner = TypeRef {
            kind: SKind::Vehicle,
            index: s
                .play
                .game
                .world
                .rules()
                .index_of(SKind::Vehicle, "GUNNER")
                .unwrap(),
        };
        let icons = &mut s.play.game.world.houses[usize::from(me.0)].econ.tech.icons[0];
        icons.clear();
        icons.push(Icon {
            t: gunner,
            cost: 700,
        });
        glasnost_sim::superweapons::charge::permanent_grant(&mut s.play.game.world, me, 0);

        let ov = strings::ModStrings::parse(
            serde_json::json!({
                "schema": 1,
                "units": {
                    "vehicle:GUNNER": "Mod Rover",
                    format!("superweapon:{sw_name}"): "Mod Strike"
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        s.set_strings(Some(strings::StringTable::from_overrides(&ov)));

        // Vehicle cameo on tab 0.
        s.play.tab = 0;
        let _ = s.draw(DrawList::new());
        let unit_cameo_mod = s
            .hud_cache
            .borrow()
            .as_ref()
            .expect("hud cache")
            .model
            .cameos
            .iter()
            .find(|c| matches!(c.entry, hud::Entry::Type(t) if t == gunner))
            .map(|c| c.name.clone());
        assert_eq!(unit_cameo_mod.as_deref(), Some("Mod Rover"));

        // Superweapon cameo on tab 1.
        s.play.tab = 1;
        let _ = s.draw(DrawList::new());
        let sw_cameo_mod = s
            .hud_cache
            .borrow()
            .as_ref()
            .expect("hud cache")
            .model
            .cameos
            .iter()
            .find(|c| matches!(c.entry, hud::Entry::Superweapon(0)))
            .map(|c| c.name.clone());
        assert_eq!(sw_cameo_mod.as_deref(), Some("Mod Strike"));

        // Clearing overrides on the same tick invalidates HudCacheKey via strings_rev.
        s.set_strings(None);
        let _ = s.draw(DrawList::new());
        let sw_cameo_raw = s
            .hud_cache
            .borrow()
            .as_ref()
            .expect("hud cache")
            .model
            .cameos
            .iter()
            .find(|c| matches!(c.entry, hud::Entry::Superweapon(0)))
            .map(|c| c.name.clone());
        assert_eq!(sw_cameo_raw.as_deref(), Some(sw_name.as_str()));

        s.play.tab = 0;
        let _ = s.draw(DrawList::new());
        let unit_cameo_raw = s
            .hud_cache
            .borrow()
            .as_ref()
            .expect("hud cache")
            .model
            .cameos
            .iter()
            .find(|c| matches!(c.entry, hud::Entry::Type(t) if t == gunner))
            .map(|c| c.name.clone());
        assert_eq!(unit_cameo_raw.as_deref(), Some("GUNNER"));
    }

    // spec: S-0512 claim 18. Shared with the client's snapshot tests.
    pub(in crate::game) fn blinking_countdown() -> Session {
        let mut rs = fixture::ruleset();
        for t in rs.sim.superweapons.values_mut() {
            t.show_timer = Some(true);
        }
        let rules = Arc::new(SimRules::new(&rs, "synthetic-countdown-deadline"));
        let mut s = bare_session(rules, false);
        s.play.messages.clear();
        let me = s.play.me();
        glasnost_sim::superweapons::charge::permanent_grant(&mut s.play.game.world, me, 0);
        let rec = &mut s.play.game.world.sw.houses[usize::from(me.0)].records[0];
        rec.ready = true;
        rec.running = false;
        rec.remain = 0;
        s
    }

    /// spec: S-0512 claim 18 (countdown time at s = 0 blinks once per real second; the
    /// visual deadline is anchored to the last drawn second so exact-boundary and late
    /// wakeups become due without an intervening simulation tick).
    #[test]
    fn countdown_blink_deadline_anchored_to_last_draw() {
        let mut s = blinking_countdown();

        // Before drawing the blinking row, a redraw is due immediately.
        assert_eq!(s.next_visual_deadline_ms(500), Some(500));

        // Draw at t = 500 ms (second 0): next blink deadline is 1000 ms.
        s.clock_ms = 500;
        let _ = s.draw(DrawList::new());
        assert_eq!(s.next_visual_deadline_ms(999), Some(1000));
        // Exact boundary and late wakeup are both due without any simulation tick.
        assert_eq!(s.next_visual_deadline_ms(1000), Some(1000));
        assert_eq!(s.next_visual_deadline_ms(1250), Some(1000));

        // Drawing at t = 1000 ms (second 1) advances the anchor to 2000 ms.
        s.clock_ms = 1000;
        let _ = s.draw(DrawList::new());
        assert_eq!(s.next_visual_deadline_ms(1000), Some(2000));
    }

    // spec: S-0610 claim 11. Shared with the client's peer wait.
    pub(in crate::game) fn select_rally(s: &mut Session) {
        let me = s.play.me();
        let at = fixture::at(0, 0);
        let rally_cell = fixture::at(3, 0);
        let factory = testkit::spawn(
            &mut s.play.game.world,
            SKind::Building,
            "FOUNDRY",
            me.0,
            at,
            0,
        );
        s.play.game.world.obj_mut(factory).unwrap().guard_spot = Some(Target::Cell(rally_cell));
        s.play.selection = vec![factory];
    }

    /// spec: S-0610 claim 11 (animated dashed lines advance every DASH_MS; the deadline is
    /// anchored to the last drawn step so exact-boundary and late wakeups become due without
    /// an intervening simulation tick).
    #[test]
    fn dash_deadline_anchored_to_last_draw() {
        let mut s = bare_session(fixture::rules(), false);
        s.play.messages.clear();
        select_rally(&mut s);
        assert!(s.has_active_dashes());

        // Before drawing the dashed line, a redraw is due immediately.
        assert_eq!(s.next_visual_deadline_ms(20), Some(20));

        // Draw at t = 20 ms (step 0): next dash deadline is DASH_MS (60 ms).
        s.clock_ms = 20;
        let _ = s.draw(DrawList::new());
        assert_eq!(s.next_visual_deadline_ms(DASH_MS - 1), Some(DASH_MS));
        // Exact boundary and late wakeup are both due without any simulation tick.
        assert_eq!(s.next_visual_deadline_ms(DASH_MS), Some(DASH_MS));
        assert_eq!(s.next_visual_deadline_ms(DASH_MS + 35), Some(DASH_MS));

        // Drawing at t = DASH_MS (step 1) advances the anchor to 2 * DASH_MS.
        s.clock_ms = DASH_MS;
        let _ = s.draw(DrawList::new());
        assert_eq!(s.next_visual_deadline_ms(DASH_MS), Some(2 * DASH_MS));
    }

    // spec: S-0410 claims 1 and 11. A powered player's HUD needs a radar
    // image to draw or accept radar clicks, even with a warm HUD model.
    #[test]
    fn player_hud_tracks_same_tick_radar_removal_and_restoration() {
        use glasnost_ui::draw::Prim;

        for size in [(800, 600), (390, 844)] {
            let mut s = bare_session(fixture::rules(), false);
            s.compact.radar_open = true;
            s.resize(size, Scale::one(size));
            let me = s.play.me();
            s.play.game.world.houses[usize::from(me.0)]
                .econ
                .radar
                .available = true;
            let rect = s.layout().radar;
            let tick = s.play.world().tick;
            let check = |s: &mut Session, present: bool| {
                let list = s.draw(DrawList::new());
                let image = list.prims.iter().find_map(|p| match p {
                    Prim::Image {
                        id: RADAR_IMAGE,
                        rect,
                    } => Some(*rect),
                    _ => None,
                });
                assert_eq!(image, present.then_some(rect));
                assert_eq!(s.hud_targets().rect_of(&HudHit::Radar), image);
                assert_eq!(s.on_radar(rect.centre()), present);
                assert!(!s.on_map(rect.centre()));
                assert_eq!(s.play.world().tick, tick);
            };
            check(&mut s, true);
            let radar = s.radar.take();
            check(&mut s, false);
            s.radar = radar;
            check(&mut s, true);
        }
    }

    /// spec: S-0411 claims 3 and 7 (same-tick changes to queued types at equal queue length,
    /// factory power switch / sale state, `ever_built` counts on existing keys, and object
    /// ownership must invalidate the cached `HudModel`).
    #[test]
    fn hud_cache_tracks_same_tick_queue_factory_ever_built_and_owner_changes() {
        let mut rs = fixture::ruleset();
        rs.sim.vehicles.get_mut("GUNNER").unwrap().econ.build_limit = Some(-1);
        let rules = Arc::new(SimRules::new(&rs, "synthetic-hud-cache"));
        let mut s = bare_session(rules, false);
        let me = s.play.me();
        let factory = testkit::spawn(
            &mut s.play.game.world,
            SKind::Building,
            "FOUNDRY",
            me.0,
            fixture::at(0, 0),
            0,
        );
        let gunner = TypeRef {
            kind: SKind::Vehicle,
            index: s
                .play
                .game
                .world
                .rules()
                .index_of(SKind::Vehicle, "GUNNER")
                .unwrap(),
        };
        let miner = TypeRef {
            kind: SKind::Vehicle,
            index: s
                .play
                .game
                .world
                .rules()
                .index_of(SKind::Vehicle, "MINER")
                .unwrap(),
        };
        s.play.tab = 0;
        let line_idx = {
            let icons = &mut s.play.game.world.houses[usize::from(me.0)].econ.tech.icons[0];
            icons.clear();
            icons.push(Icon {
                t: gunner,
                cost: 700,
            });
            icons.push(Icon {
                t: miner,
                cost: 1000,
            });
            s.play.game.world.houses[usize::from(me.0)]
                .econ
                .tech
                .ever_built
                .insert(gunner, 0);
            let idx = s.play.game.world.econ.lines.lines.len();
            s.play.game.world.econ.lines.lines.push(Line {
                house: me,
                kind: LineKind::Ground,
                item: None,
                queue: vec![gunner],
            });
            idx
        };

        let check_matches_fresh = |s: &mut Session, label: &str| {
            let _ = s.draw(DrawList::new());
            let rules_arc = s.play.game.world.rules_arc();
            let name = |t: TypeRef| live::type_name(&rules_arc, t.kind, t.index);
            let art = |_: hud::Entry| None;
            let fresh = s.play.hud_model(&name, &art);
            let cache = s.hud_cache.borrow();
            let cached = &cache.as_ref().expect("hud cache").model;
            assert_eq!(cached.cameos, fresh.cameos, "{label}: cameos");
            assert_eq!(cached.tabs, fresh.tabs, "{label}: tabs");
            assert_eq!(cached.meter, fresh.meter, "{label}: meter");
            fresh
        };

        let m0 = check_matches_fresh(&mut s, "initial");
        assert_eq!(m0.cameos[0].queued, Some(1));
        assert_eq!(m0.cameos[1].queued, None);
        assert!(!m0.cameos[0].darkened);

        // 1. Replace queued type at identical queue length on the same tick.
        s.play.game.world.econ.lines.lines[line_idx].queue[0] = miner;
        let m1 = check_matches_fresh(&mut s, "same-length queue replacement");
        assert_eq!(m1.cameos[0].queued, None);
        assert_eq!(m1.cameos[1].queued, Some(1));

        // 2. Toggle `switched_off` on the factory on the same tick.
        s.play
            .game
            .world
            .obj_mut(factory)
            .unwrap()
            .econ
            .building
            .switched_off = true;
        let m2 = check_matches_fresh(&mut s, "factory switched_off");
        assert!(m2.cameos[0].darkened);
        assert!(m2.cameos[1].darkened);
        s.play
            .game
            .world
            .obj_mut(factory)
            .unwrap()
            .econ
            .building
            .switched_off = false;
        let m2b = check_matches_fresh(&mut s, "factory switched back on");
        assert!(!m2b.cameos[0].darkened);

        // 3. Mutate existing `ever_built` count (same map length) on the same tick.
        *s.play.game.world.houses[usize::from(me.0)]
            .econ
            .tech
            .ever_built
            .get_mut(&gunner)
            .unwrap() = 1;
        let m3 = check_matches_fresh(&mut s, "ever_built count changed");
        assert!(m3.cameos[0].darkened, "negative build limit hit");
        assert!(!m3.cameos[1].darkened);

        // 4. Transfer ownership of the factory on the same tick (same objects.len()).
        s.play.game.world.obj_mut(factory).unwrap().owner = Some(HouseId(1));
        let m4 = check_matches_fresh(&mut s, "factory ownership transferred");
        assert!(m4.cameos[1].darkened, "no remaining switched-on factory");

        // 5. Restore ownership, then mark the factory as being sold / queued to be sold.
        s.play.game.world.obj_mut(factory).unwrap().owner = Some(me);
        let m4b = check_matches_fresh(&mut s, "factory ownership restored");
        assert!(!m4b.cameos[1].darkened);
        s.play.game.world.obj_mut(factory).unwrap().beh.current = Some(Behaviour::Selling);
        let m5 = check_matches_fresh(&mut s, "factory being_sold");
        assert!(m5.cameos[1].darkened);
        s.play.game.world.obj_mut(factory).unwrap().beh.current = Some(Behaviour::Guard);
        let m5b = check_matches_fresh(&mut s, "factory no longer being_sold");
        assert!(!m5b.cameos[1].darkened);
        s.play.game.world.obj_mut(factory).unwrap().beh.queued = Some(Behaviour::Selling);
        let m6 = check_matches_fresh(&mut s, "factory queued_to_be_sold");
        assert!(m6.cameos[1].darkened);
    }

    fn test_sprite(loaded: &mut Loaded, kind: Kind, name: &[u8]) {
        use glasnost_convert::art::TypeArt;
        use glasnost_fmt::shp::{ShpWriter, WriteFrame};

        let index = build::find_type(&loaded.import, kind, name).unwrap();
        loaded.import.arts.insert(
            (kind, index),
            TypeArt {
                image: b"TEST".to_vec(),
                sprite: Some(b"test.shp".to_vec()),
                ..Default::default()
            },
        );
        let sprite = ShpWriter {
            width: 2,
            height: 2,
            frames: (0..4)
                .map(|_| WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(2, 2, vec![1; 4]).unwrap(),
                    compression: 1,
                })
                .collect(),
        }
        .write();
        loaded.assets.insert(b"test.shp", sprite);
    }

    /// Design #635. A resumed deploy and an ordinary, shadowless playback
    /// at the same point. Only one texel of each aligned 2× frame has ink.
    pub(in crate::game) fn indexed_deploy_session(
        texel: usize,
    ) -> (Session, impl Fn(&Session) -> bool) {
        use crate::art::{ClipBinding, Model};
        use glasnost_fmt::shp::{ShpWriter, WriteFrame};
        use glasnost_sim::anims::{Spawn, spawn};
        use glasnost_sim::econ::inplace::Form;
        use glasnost_sim::rules::AnimRules;

        let mut rules = (*testkit::rules()).clone();
        rules.vehicles[0].deploying_anim = Some("FOLDX".into());
        rules.animations.push(AnimRules {
            name: "FOLDX".into(),
            frames: Some(4),
            shadow: false,
            ..Default::default()
        });
        let mut loaded = Loaded::bare(
            testkit::empty_map(32),
            Arc::new(rules),
            testkit::catalogue(),
            &testkit::setup(5),
        )
        .unwrap();
        loaded.import =
            make_import("[VehicleTypes]\n0=CART\n[CART]\n[Animations]\n0=FOLDX\n[FOLDX]\n");
        test_sprite(&mut loaded, Kind::Animations, b"FOLDX");
        let mut pixels = vec![0; 16];
        pixels[texel] = 21;
        let hd = ShpWriter {
            width: 4,
            height: 4,
            frames: (0..4)
                .map(|_| WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(4, 4, pixels.clone()).unwrap(),
                    compression: 1,
                })
                .collect(),
        }
        .write();
        loaded.assets.hd = crate::hd::HdAssets::of_sprites([(b"TEST.SHP".to_vec(), hd)].into());
        let mut model = Model::test_triangle(1);
        model.animations.deploy = Some(ClipBinding::Missing);
        loaded
            .assets
            .modern
            .models
            .insert((Kind::Vehicles, 0), model);
        let mut old = loaded.live.take().unwrap();
        let id = testkit::spawn(
            &mut old.world,
            SKind::Vehicle,
            "CART",
            0,
            testkit::mid(32, 0, 0),
            0,
        );
        let pos = old.world.obj(id).unwrap().pos;
        old.world.obj_mut(id).unwrap().econ.deploy.form = Form::Deploying { since: 0 };
        spawn(&mut old.world, "FOLDX", Some(pos), Spawn::default())
            .id
            .unwrap();
        let (inputs, _) = loaded.split();
        let (mut built, painter) = build::build_parts(&inputs, true);
        loaded.live = Some(Live::new(
            &inputs,
            &mut built,
            painter,
            (old.world, old.rules, old.setup, old.substituted),
        ));
        loaded.built = built;
        let mut s = Session::bare(loaded, "test".into(), None).unwrap();
        s.paused = true;
        assert_eq!(s.select_render_scale(Some(4096), 2), 2);
        s.watch_replay();
        let body = move |s: &Session| {
            s.scene.items.iter().any(|i| {
                i.object == Some(live::sim_code(id))
                    && i.group == Group::Vehicles
                    && s.scene.is_rgba(i.image)
            })
        };
        (s, body)
    }

    /// spec: S-0109, S-0517. CPU centres see (1,1) but miss (0,0).
    #[test]
    fn indexed_deploy_follows_cpu_and_gpu_grids_once_per_switch() {
        for texel in [0, 5] {
            let (mut s, body) = indexed_deploy_session(texel);
            let hash = glasnost_sim::save::state_hash(&s.play.game.world);
            assert!(!body(&s));
            assert_eq!(s.scene.indexed_coverage_scale, Some(2));
            assert!(s.scene.coverage_scales.is_empty());
            s.network = true;
            assert!(
                !s.redraw_for_cpu_coverage(),
                "paused network scene is frozen"
            );
            s.network = false;
            assert!(s.redraw_for_cpu_coverage());
            assert_eq!(body(&s), texel == 0);
            assert_eq!(s.render_scale(), 2);
            assert!(!s.redraw_for_cpu_coverage());
            assert!(s.redraw_for_atlas_coverage(|_| None, false));
            assert!(!body(&s));
            assert!(!s.redraw_for_atlas_coverage(|_| None, false));
            assert_eq!(glasnost_sim::save::state_hash(&s.play.game.world), hash);
            // Later permanent CPU frames install a 1× requested density.
            assert_eq!(s.select_render_scale(Some(4096), 1), 1);
            s.update_marks();
            assert_eq!(body(&s), texel == 0);
            assert_eq!(s.scene.indexed_coverage_scale, None);
            assert!(!s.redraw_for_cpu_coverage());
        }
    }

    #[test]
    fn atlas_coverage_rechecks_only_changed_dependencies_on_permitted_redraws() {
        let mut s = bare_session(fixture::rules(), false);
        let id = s
            .scene
            .add_rgba_scaled(2, 2, 2, vec![255; 16], None)
            .unwrap();
        s.scene.coverage_scales.insert(id, Some(2));
        let stamp = s.scene_stamp();
        assert!(!s.redraw_for_atlas_coverage(|_| Some(2), false));
        s.paused = true;
        s.network = true;
        assert!(!s.redraw_for_atlas_coverage(|_| Some(1), false));
        assert_eq!(s.scene_stamp(), stamp);
        s.network = false;
        assert!(s.redraw_for_atlas_coverage(|_| Some(1), false));
        assert_ne!(s.scene_stamp(), stamp);
        // The new object pass has no competitor. It must drop the old
        // dependency even though this image is still in the scene.
        assert!(s.scene.coverage_scales.is_empty());
        assert!(!s.redraw_for_atlas_coverage(|_| Some(2), false));
        assert_eq!(s.gpu_degrade_tier(), crate::art::GpuDegradeTier::Normal);
    }

    #[test]
    fn paused_gpu_tiers_publish_complete_resident_frames_before_preflight() {
        use crate::art::GpuDegradeTier::{Normal, Tier1, Tier2, Tier3};
        use crate::game::mod_tileset::TerrainRole;
        use crate::mapview::live::presentation_tests::{assert_resident, biome};

        // An independent cold scene uses only the art available at that tier.
        let make = |tier| {
            let setup = fixture::setup(7);
            let mut loaded = Loaded::bare(
                fixture::map(),
                fixture::rules(),
                fixture::catalogue(),
                &setup,
            )
            .unwrap();
            loaded.import = make_import("[VehicleTypes]\n0=GUNNER\n[GUNNER]\n");
            test_sprite(&mut loaded, Kind::Vehicles, b"GUNNER");
            let mut old = loaded.live.take().unwrap();
            let id = testkit::spawn(
                &mut old.world,
                SKind::Vehicle,
                "GUNNER",
                0,
                fixture::at(0, 0),
                0,
            );
            let pos = old.world.obj(id).unwrap().pos;
            let scale = if tier == Normal { 2 } else { 1 };
            let mut bio = biome(scale);
            let color = [101, 145, 93];
            bio.ambiance
                .minimap_colors
                .insert(TerrainRole::Clear, color);
            if tier == Tier3 {
                bio.terrain.layers.clear();
            } else {
                let s = u32::from(scale);
                bio.terrain
                    .layers
                    .get_mut(&TerrainRole::Clear)
                    .unwrap()
                    .image = Arc::new(image::RgbaImage::from_pixel(
                    60 * s,
                    30 * s,
                    image::Rgba([color[0], color[1], color[2], 255]),
                ));
            }
            let (inputs, _) = loaded.split();
            let (mut built, painter) = build::build_parts_with_biome(
                &inputs,
                true,
                glasnost_render::voxel::VoxelCanvas::new(),
                Arc::new(glasnost_ini::Document::empty(Default::default())),
                Some(Arc::new(bio)),
            );
            loaded.live = Some(Live::new(
                &inputs,
                &mut built,
                painter,
                (old.world, old.rules, old.setup, old.substituted),
            ));
            loaded.built = built;
            let mut session = Session::bare(loaded, "test".into(), None).unwrap();
            session.set_centre(project_lifted(pos.x, pos.y, pos.z));
            session.paused = true;
            session.with_live_redraw(Live::redraw).unwrap();
            (session, id)
        };
        let (mut session, id) = make(Normal);
        assert!(
            session
                .scene()
                .items
                .iter()
                .any(|i| i.group == Group::Tiles && session.scene().image_scale(i.image) == 2)
        );
        session.network = true;
        session.apply_gpu_degrade_tier(Tier1);
        assert_eq!(session.gpu_degrade_tier(), Normal);
        session.network = false;
        for tier in [Tier1, Tier2, Tier3] {
            let (cold, _) = make(tier);
            let pixels = cold.map_rgba();
            assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[1] > 0));
            let rev = session.scene().cell_pass_rev;
            session.apply_gpu_degrade_tier(tier);
            assert_eq!(session.gpu_degrade_tier(), tier);
            assert_ne!(session.scene().cell_pass_rev, rev);
            for pass in 0..3 {
                if pass != 0 {
                    session.with_live_redraw(Live::redraw).unwrap();
                }
                let scene = session.scene();
                assert_resident(scene);
                assert_eq!(scene.cell_pass_len, cold.scene().cell_pass_len);
                assert_eq!(scene.items.len(), cold.scene().items.len());
                assert!(
                    scene.items[..scene.cell_pass_len]
                        .iter()
                        .any(|i| i.group == Group::Tiles)
                );
                assert!(scene.items[scene.cell_pass_len..].iter().any(|i| i.group == Group::Vehicles && i.object == Some(live::sim_code(id))));
                assert!(
                    session.map_rgba() == pixels,
                    "CPU fallback differs at {tier:?}, pass {pass}"
                );
            }
        }
    }

    /// spec: S-0513 claims 33 and 34. A redraw is still the launching
    /// viewer's frame. Only switching viewers should remove its marker.
    #[test]
    fn public_live_redraw_keeps_the_local_source_marker() {
        use glasnost_sim::{combat::effects::Effect, superweapons::SwEvent, world::Pos};

        let mut rules = fixture::rules();
        Arc::make_mut(&mut rules).superweapons.chrono_placement = Some("MARKER".into());
        let mut setup = fixture::setup(7);
        setup.houses[0].ai = false;
        let mut loaded = Loaded::bare(fixture::map(), rules, fixture::catalogue(), &setup).unwrap();
        loaded.import = make_import("[Animations]\n0=MARKER\n[MARKER]\n");
        test_sprite(&mut loaded, Kind::Animations, b"MARKER");
        // Live registers the animation table at construction.
        let old = loaded.live.take().unwrap();
        let (inputs, _) = loaded.split();
        let (mut built, painter) = build::build_parts(&inputs, true);
        loaded.live = Some(Live::new(
            &inputs,
            &mut built,
            painter,
            (old.world, old.rules, old.setup, old.substituted),
        ));
        loaded.built = built;
        let mut s = Session::bare(loaded, "test".into(), None).unwrap();
        let house = Some(s.play.me());
        let pos = Pos::centre(fixture::at(0, 0), 0);
        s.set_centre(project_lifted(pos.x, pos.y, pos.z));
        let marker = |s: &Session| {
            s.loaded
                .live
                .as_ref()
                .unwrap()
                .playing_anims()
                .iter()
                .any(|(name, _)| name == "MARKER")
        };
        for returning in [false, true] {
            if returning {
                s.watch_number(2);
                assert!(s.observer.sight.is_some());
                s.play.local = house;
            }
            assert!(s.step_by(|game| {
                game.step();
                game.world.effects.push(Effect::Superweapon {
                    event: SwEvent::SourceMarker,
                    house,
                    sw: None,
                    pos: Some(pos),
                });
                true
            }));
            assert!(s.observer.sight.is_none());
            assert!(
                marker(&s),
                "local viewer, returning from Watch = {returning}"
            );
            s.with_live(|live, inputs, scene| live.redraw(inputs, scene))
                .unwrap();
            s.begin_frame();
            assert!(marker(&s), "same viewer after a public redraw");
            s.end_frame();
            s.play.local = None;
            s.begin_frame();
            assert!(!marker(&s), "another viewer has no local source marker");
            s.end_frame();
        }
    }

    /// spec: S-0516 claims 28 and 29. An unsensed cloaked enemy is
    /// hidden locally and drawn as its owner sees it in the overview.
    #[test]
    fn watch_overview_switches_the_live_viewer_without_a_profile() {
        use glasnost_sim::cloak::CloakState;

        let tick = |s: &mut Session, unit| {
            assert!(s.step_by(|game| {
                game.step();
                game.world.obj_mut(unit).unwrap().cloak.state = CloakState::Cloaked;
                true
            }));
        };
        let setup = |watch| {
            let mut s = bare_session(fixture::rules(), watch);
            s.loaded.import = make_import("[VehicleTypes]\n0=GUNNER\n[GUNNER]\n");
            test_sprite(&mut s.loaded, Kind::Vehicles, b"GUNNER");
            let unit = testkit::spawn(
                &mut s.play.game.world,
                SKind::Vehicle,
                "GUNNER",
                1,
                fixture::at(0, 0),
                0,
            );
            let pos = s.play.world().obj(unit).unwrap().pos;
            s.set_centre(project_lifted(pos.x, pos.y, pos.z));
            tick(&mut s, unit);
            s.begin_frame();
            s.end_frame();
            (s, unit)
        };
        let drawn = |s: &Session, unit| {
            s.scene()
                .items
                .iter()
                .find(|i| i.group == Group::Vehicles && i.object == Some(live::sim_code(unit)))
                .map(|i| (i.x, i.y, i.paint))
        };
        let (mut local, id) = setup(false);
        let (mut overview, enemy) = setup(true);
        let hidden = drawn(&local, id);
        let visible = drawn(&overview, enemy);
        assert!(hidden.is_none() && visible.is_some());
        // A setter by itself leaves the body stamp alone. Neither public
        // route may leave the wrong viewer installed for the next tick.
        for (s, unit, wrong, expected) in [
            (&mut local, id, None, hidden),
            (&mut overview, enemy, Some(HouseId(0)), visible),
        ] {
            for callback in [true, false] {
                if callback {
                    s.with_live(|live, _, _| live.set_viewer(wrong)).unwrap();
                } else {
                    s.loaded.live.as_mut().unwrap().set_viewer(wrong);
                }
                tick(s, unit);
                assert_eq!(drawn(s, unit), expected, "callback = {callback}");
            }
        }
        for gate in ["frame", "tick", "catch up"] {
            for (house, expected) in [(None, visible), (Some(HouseId(0)), hidden)] {
                local.play.local = house;
                match gate {
                    "frame" => {
                        local.begin_frame();
                        local.end_frame();
                    }
                    "tick" => tick(&mut local, id),
                    _ => local.catch_up(),
                }
                assert_eq!(drawn(&local, id), expected, "{gate}, viewer {house:?}");
                let stamp = local.scene_stamp();
                local.begin_frame();
                local.end_frame();
                assert_eq!(local.scene_stamp(), stamp, "already installed at {gate}");
            }
        }
    }

    /// spec: S-0214 claims 24 and 35, S-0516 claims 26 and 28.
    /// A watched mobile hidden from body drawing has no candidate point.
    #[test]
    fn watch_pick_admits_a_unit_revealed_without_a_tick() {
        use glasnost_sim::cloak::CloakState;
        use glasnost_sim::world::{Layer, Pos};

        let mut s = bare_session(fixture::rules(), true);
        s.loaded.import = make_import("[VehicleTypes]\n0=GUNNER\n[GUNNER]\n");
        let at = fixture::at(0, 0);
        let w = &mut s.play.game.world;
        let unit = testkit::spawn(w, SKind::Vehicle, "GUNNER", 1, at, 0);
        // spec: S-0409 claim 17. Exploration without lasting sight.
        glasnost_sim::econ::shroud::area_reveal(w, HouseId(0), Pos::centre(at, 0), 10);
        s.step();
        s.watch_number(1);

        // spec: S-0101 F1 and F2. Lift the point over empty ground so
        // claim 35 (c)'s occupancy fallback cannot find the unit.
        let o = s.play.game.world.obj_mut(unit).unwrap();
        o.pos.z = 1000;
        o.cloak.state = CloakState::Cloaked;
        let (x, y) = project_lifted(o.pos.x, o.pos.y, o.pos.z);
        s.set_centre((x, y));
        let origin = s.view().origin;
        let (px, py) = s.map_grid().screen(x - origin.0, y - origin.1);
        let p = Point::new(px, py);
        s.begin_frame();
        let (cell, hidden) = s.under(p);
        assert_eq!(hidden, None);
        assert!(s.play.world().cells.list(cell, Layer::Ground).is_empty());
        s.play.game.world.obj_mut(unit).unwrap().cloak.state = CloakState::Uncloaked;
        let revealed = s.under(p);
        s.end_frame();
        let fresh = s.under(p);
        assert_eq!(fresh, (cell, Some(unit)));
        assert_eq!(revealed, fresh);

        // Refresh only sight, without the redraw of a profile change.
        s.observer.vision = watch::Vision::Fog;
        s.refresh_sight();
        s.begin_frame();
        assert_eq!(s.under(p), (cell, None));
        s.observer.vision = watch::Vision::Player;
        s.refresh_sight();
        assert_eq!(s.under(p), fresh);

        // A replacement Live can still be filtering bodies through its
        // own Fog even when the recipient's Player sight hasn't changed.
        let rev = s.observer.sight_rev;
        s.loaded.live = fog_target().0.into_resources().loaded.live;
        assert_eq!(s.under(p), fresh);
        assert_eq!(s.observer.sight_rev, rev);
        s.end_frame();
    }

    // spec: S-0409 claim 17. The enemy is explored without active coverage.
    fn fog_target() -> (Session, ObjectId, Point) {
        use glasnost_sim::{econ::shroud, world::Pos};

        let mut s = bare_session(fixture::rules(), true);
        s.loaded.import = make_import("[VehicleTypes]\n0=GUNNER\n[GUNNER]\nUIName=Name:Gunner\n");
        s.strings = Some(strings::StringTable::new(vec![(
            b"Name:Gunner".to_vec(),
            "Tank".encode_utf16().collect(),
        )]));
        let at = fixture::at(0, 0);
        let w = &mut s.play.game.world;
        let unit = testkit::spawn(w, SKind::Vehicle, "GUNNER", 1, at, 0);
        shroud::area_reveal(w, HouseId(0), Pos::centre(at, 0), 10);
        s.step();
        s.watch_number(1);
        s.watch_action(watch::Action::Vision(watch::Vision::Fog), None);
        let pos = s.play.world().obj(unit).unwrap().pos;
        s.set_centre(project_lifted(pos.x, pos.y, pos.z));
        let p = s.map_rect().centre();
        (s, unit, p)
    }

    // spec: S-0409 claim 17, S-0214 claims 24 and 35. A replacement
    // drawing cannot bring along another session's Fog.
    #[test]
    fn watch_restores_unfiltered_picks_after_a_public_live_swap() {
        use glasnost_sim::world::Layer;
        for mode in ["all", "overview", "local"] {
            let (mut s, unit, _) = fog_target();
            let o = s.play.game.world.obj_mut(unit).unwrap();
            o.pos.z = 1000;
            let (x, y) = project_lifted(o.pos.x, o.pos.y, o.pos.z);
            if mode == "all" {
                s.watch_action(watch::Action::Vision(watch::Vision::All), None);
            } else {
                s.watch_number(0);
                if mode == "local" {
                    s.play.local = Some(HouseId(0));
                }
            }
            s.set_centre((x, y));
            let origin = s.view().origin;
            let (px, py) = s.map_grid().screen(x - origin.0, y - origin.1);
            let p = Point::new(px, py);
            let has_point = |s: &Session| s.screen_candidates().iter().any(|&(id, _)| id == unit);
            s.loaded.live = fog_target().0.into_resources().loaded.live;
            s.begin_frame();
            let expected = s.under(p);
            assert!(has_point(&s));
            assert!(
                s.play
                    .world()
                    .cells
                    .list(expected.0, Layer::Ground)
                    .is_empty()
            );
            assert_eq!(expected.1, Some(unit), "{mode}");

            let mut donor = fog_target().0.into_resources().loaded.live.unwrap();
            s.with_live(|live, _, _| {
                std::mem::swap(&mut live.world, &mut donor.world);
                *live = donor;
            })
            .unwrap();
            assert_eq!(s.under(p), expected, "{mode}");
            assert!(has_point(&s), "{mode}");
            let stamp = s.scene_stamp();
            s.end_frame();
            s.begin_frame();
            assert_eq!(s.under(p), expected);
            assert_eq!(s.scene_stamp(), stamp);
            s.end_frame();
        }
    }

    // spec: S-0414 claims 7 and 11. All has no sight bitmap, but the
    // subject and its held gestures still expire with the player.
    #[test]
    fn watch_all_drops_a_same_tick_defeated_or_removed_profile() {
        for removed in [false, true] {
            let (mut s, unit, _) = fog_target();
            s.watch_action(watch::Action::Vision(watch::Vision::All), None);
            s.play.selection = vec![unit];
            s.begin_frame();
            s.draw(DrawList::new());
            let p = s
                .hud_targets()
                .rect_of(&HudHit::Watch(watch::Action::Follow))
                .unwrap()
                .centre();
            s.pointer_down(Button::Left, p);
            s.start_watch_touch(p, Modifiers::default());
            assert!(s.observer.pressed.is_some() && s.observer.touched.is_some());
            s.end_frame();
            let tick = s.play.world().tick;
            let house = &mut s.play.game.world.houses[0];
            if removed {
                house.removed = true;
            } else {
                house.econ.result.defeated = true;
            }
            s.begin_frame();
            s.draw(DrawList::new());
            assert_eq!(s.play.world().tick, tick);
            assert!(s.watch_model().profile.is_none());
            assert!(s.play.selection.is_empty() && !s.observer.following);
            assert!(s.press.is_none() && s.observer.pressed.is_none());
            assert!(s.observer.touched.is_none());
            assert!(!s.watch_tap_matches(p, Modifiers::default()));
            s.pointer_up(Button::Left, p, Modifiers::default());
            assert!(s.watch_model().profile.is_none());
            s.end_frame();
        }
    }

    // spec: S-0414 claims 5 and 7, S-0409 claim 2, S-0410 claim 7.
    // Reads before the next frame already see the overview. The frame
    // then clears the old inspection and held controls.
    #[test]
    fn watch_expired_subject_is_absent_before_and_after_a_frame() {
        use glasnost_sim::orders::Order;
        use watch::Vision;

        for vision in [Vision::All, Vision::Player, Vision::Fog] {
            for change in ["defeated", "removed", "missing"] {
                let mut s = bare_session(fixture::rules(), true);
                let w = &mut s.play.game.world;
                let at = fixture::at(0, 0);
                let unit = testkit::spawn(w, SKind::Vehicle, "GUNNER", 1, at, 0);
                w.houses[1].pending.push(Order::GuardSpot {
                    actor: unit,
                    spot: Target::Cell(at),
                });
                s.observer.activity.observe(w);
                s.watch_number(2);
                s.watch_action(watch::Action::Vision(vision), None);
                s.play.selection = vec![unit];
                let model = s.watch_model();
                assert!(model.profile.unwrap().marker.is_some());
                assert!(!model.selected.is_empty());
                assert_eq!(s.watch_sight().1.is_some(), vision != Vision::All);
                let _ = s.radar_rgba().unwrap();
                match change {
                    "defeated" => s.play.game.world.houses[1].econ.result.defeated = true,
                    "removed" => s.play.game.world.houses[1].removed = true,
                    _ => {
                        let mut setup = fixture::setup(7);
                        setup.houses.truncate(1);
                        let loaded = Loaded::bare(
                            fixture::map(),
                            fixture::rules(),
                            fixture::catalogue(),
                            &setup,
                        )
                        .unwrap();
                        let game = Session::bare(loaded, "short".into(), None)
                            .unwrap()
                            .play
                            .game;
                        assert_eq!(game.world.houses.len(), 1);
                        assert!(
                            game.world
                                .objects
                                .values()
                                .any(|o| o.owner == Some(HouseId(0)))
                        );
                        s.play.game = game;
                    }
                }
                let check = |s: &Session| {
                    let model = s.watch_model();
                    assert!(model.profile.is_none(), "{vision:?} {change}");
                    assert!(model.selected.is_empty());
                    assert!(s.watch_marker().is_none());
                    assert!(s.watch_sight().1.is_none());
                    let expected = s.radar.as_ref().unwrap().rgba(s.play.world(), None);
                    assert!(s.radar_rgba().unwrap() == expected);
                };
                check(&s);
                assert_eq!(s.play.selection, [unit]);
                s.begin_frame();
                check(&s);
                assert!(s.play.selection.is_empty() && !s.observer.following);
                s.end_frame();
            }
        }
    }

    // design: known setup and string-table edits keep the same Live.
    #[test]
    fn setting_strings_keeps_the_local_scene_and_pick_candidates() {
        let mut s = bare_session(fixture::rules(), false);
        let p = s.map_rect().centre();
        let stamp = s.scene_stamp();
        s.begin_frame();
        s.under(p);
        s.end_frame();
        assert_eq!(s.scene_stamp(), stamp);
        let projections = s.pick_work.1;
        s.set_strings(Some(strings::StringTable::new(Vec::new())));
        s.begin_frame();
        s.under(p);
        s.end_frame();
        assert_eq!(s.scene_stamp(), stamp);
        assert_eq!(s.pick_work.1, projections);

        // A subsequent internal redraw consumes the pending resource check
        // before it changes the body stamp. It cannot replace Live.
        s.strings = None;
        let rev = s.play.game.revision();
        s.route_key(true);
        let redrawn = s.scene_stamp();
        assert_ne!(redrawn, stamp);
        s.begin_frame();
        assert_eq!(s.scene_stamp(), redrawn);
        assert_eq!(s.play.game.revision(), rev);
        s.end_frame();
    }

    // spec: S-0409 claims 2 and 17, S-0214 claims 24 and 35. Check the
    // body list directly too, since the ground occupant can win a pick.
    #[test]
    fn watch_reinstalls_sight_after_resource_replacement() {
        let (mut s, unit, p) = fog_target();
        let fog_rev = s.observer.sight_rev;
        let has_point = |s: &Session| s.screen_candidates().iter().any(|&(id, _)| id == unit);
        assert!(!has_point(&s));
        let stamp = s.scene_stamp();
        s.strings = None;
        s.begin_frame();
        assert_eq!(s.scene_stamp(), stamp);
        s.end_frame();

        s.play.local = Some(HouseId(0));
        assert_eq!(s.under(p).1, Some(unit));
        assert!(has_point(&s));
        *s = fog_target().0.into_resources();
        s.strings = None;
        s.begin_frame();
        assert!(has_point(&s));
        s.play.local = None;
        assert_eq!(s.under(p).1, None);
        assert!(!has_point(&s));
        assert_eq!(s.observer.sight_rev, fog_rev);
        s.end_frame();

        s.watch_action(watch::Action::Vision(watch::Vision::All), None);
        assert!(has_point(&s));
        s.loaded.live = None;
        s.begin_frame();
        assert!(!has_point(&s));
        s.under(p);
        let work = s.pick_work;
        s.under(p);
        assert_eq!(s.pick_work, work);
        s.end_frame();

        s.loaded.live = fog_target().0.into_resources().loaded.live;
        s.begin_frame();
        assert!(has_point(&s));
        assert_eq!(s.under(p).1, Some(unit));
        let stamp = s.scene_stamp();
        let projections = s.pick_work.1;
        s.end_frame();
        s.begin_frame();
        assert_eq!(s.under(p).1, Some(unit));
        assert_eq!(s.scene_stamp(), stamp);
        assert_eq!(s.pick_work.1, projections);
        s.end_frame();
    }

    // spec: S-0409 claims 15, 17 and 19, S-0410 claim 7, S-0214 claims 24 and 35.
    #[test]
    fn watch_fog_shares_same_tick_satellite_changes_with_live_picks() {
        use crate::mapview::watch::Sight;

        let (mut s, unit, p) = fog_target();
        let reference = bare_session(fixture::rules(), true).radar.unwrap();
        let mut previous = s.radar_rgba().unwrap();
        s.begin_frame();
        assert_eq!(s.under(p).1, None);
        for on in [true, false, true] {
            let installed = s.observer.sight_rev;
            s.play.selection = vec![unit];
            s.play.game.world.econ.shroud.houses[0]
                .as_mut()
                .unwrap()
                .spy_sat = on;
            let w = s.play.world();
            let sight = Sight::new(w, HouseId(0), true);
            assert_eq!(sight.inspect(w, unit), on);
            let actual = s.radar_rgba().unwrap();
            assert!(actual != previous);
            assert!(actual == reference.watch_rgba(w, &sight));
            previous = actual;
            let (world_rev, rev) = s.watch_radar_revision().unwrap();
            assert_ne!(installed, rev);
            assert_eq!(!s.watch_model().selected.is_empty(), on);
            assert_eq!(
                !s.name_tip_text(fixture::at(0, 0), Some(unit)).is_empty(),
                on
            );
            // Immutable readers have a fresh bitmap while Live still has
            // the old one. A pick must adopt it even within a warm frame.
            assert_eq!(s.observer.sight_rev, installed);
            assert_eq!(s.under(p).1, on.then_some(unit));
            assert_eq!(s.observer.sight_rev, rev);
            assert_eq!(s.screen_candidates().iter().any(|&(id, _)| id == unit), on);
            assert_eq!(!s.play.selection.is_empty(), on);
            let stamp = s.scene_stamp();
            let projections = s.pick_work.1;
            s.end_frame();
            s.begin_frame();
            assert_eq!(s.under(p).1, on.then_some(unit));
            assert_eq!(s.watch_radar_revision(), Some((world_rev, rev)));
            assert_eq!(s.scene_stamp(), stamp);
            assert_eq!(s.pick_work.1, projections);
        }
        s.end_frame();
    }

    // spec: S-0409 claims 2 and 8. The only active sight is shared by
    // another house in a game restored at the same tick.
    #[test]
    fn watch_fog_follows_replacement_and_removal_of_applied_sight() {
        use glasnost_sim::econ::shroud;

        let (mut s, unit, p) = fog_target();
        let (cell, hit) = s.under(p);
        assert_eq!(hit, None);
        let w = s.play.world();
        let mut replacement = Game::load(
            &s.play.game.save(),
            w.rules_arc(),
            w.catalogue.clone().unwrap(),
        )
        .unwrap();
        let index = w.cells.idx(cell).unwrap();
        replacement.world.obj_mut(unit).unwrap().econ.sight.sight = Some(shroud::Applied {
            owner: Some(HouseId(1)),
            houses: vec![HouseId(1), HouseId(0)],
            cells: vec![index as u32],
        });
        s.replace_game(replacement);
        assert!(
            s.observer
                .sight
                .as_ref()
                .unwrap()
                .inspect(s.play.world(), unit)
        );
        assert_eq!(s.under(p).1, Some(unit));
        s.play.selection = vec![unit];
        assert!(!s.watch_model().selected.is_empty());
        s.with_live(|live, _, _| live.world.obj_mut(unit).unwrap().econ.sight.sight = None);
        assert!(s.watch_model().selected.is_empty());
        s.begin_frame();
        assert!(s.play.selection.is_empty());
        assert_eq!(s.under(p).1, None);
        s.end_frame();
    }

    // spec: S-0410 claims 1 and 7, S-0111 claim 21, S-0214 claim 35.
    // A local player's view takes precedence over an observer profile.
    #[test]
    fn local_radar_takes_precedence_over_a_watch_profile() {
        let (mut s, unit, p) = fog_target();
        let (cell, hit) = s.under(p);
        assert_eq!(hit, None);
        let watch = s.radar_rgba().unwrap();
        for house in [HouseId(1), HouseId(0)] {
            s.play.local = Some(house);
            let expected = s
                .radar
                .as_ref()
                .unwrap()
                .rgba_composed(s.play.world(), Some(house));
            assert!(s.radar_rgba().unwrap() == expected);
            assert!(expected != watch);
            assert!(!s.name_tip_text(cell, Some(unit)).is_empty());
            assert_eq!(s.under(p).1, Some(unit));
        }
        s.play.local = None;
        assert!(s.radar_rgba().unwrap() == watch);
        assert!(s.name_tip_text(cell, Some(unit)).is_empty());
        assert_eq!(s.under(p).1, None);
    }

    /// spec: S-0404, S-0414, S-0416 (same-tick mutations to object owner, health, house
    /// credits, defeat state, and production progress/hold/queue must invalidate `WatchModel`).
    #[test]
    fn watch_cache_tracks_same_tick_sim_mutations() {
        let mut s = bare_session(fixture::rules(), true);
        let u1 = testkit::spawn(
            &mut s.play.game.world,
            SKind::Vehicle,
            "GUNNER",
            0,
            fixture::at(0, 0),
            0,
        );
        let u2 = testkit::spawn(
            &mut s.play.game.world,
            SKind::Vehicle,
            "MINER",
            0,
            fixture::at(1, 0),
            0,
        );
        let gunner = TypeRef {
            kind: SKind::Vehicle,
            index: s
                .play
                .game
                .world
                .rules()
                .index_of(SKind::Vehicle, "GUNNER")
                .unwrap(),
        };
        let miner = TypeRef {
            kind: SKind::Vehicle,
            index: s
                .play
                .game
                .world
                .rules()
                .index_of(SKind::Vehicle, "MINER")
                .unwrap(),
        };
        let line_idx = s.play.game.world.econ.lines.lines.len();
        s.play.game.world.econ.lines.lines.push(Line {
            house: HouseId(0),
            kind: LineKind::Ground,
            item: Some(Item {
                t: gunner,
                object: u1,
                progress: 10,
                owed: 0,
                start_price: 700,
                period: 1,
                due: 1,
                hold: Hold::None,
                waiting: false,
                remaining: 0,
                done_tick: None,
            }),
            queue: vec![gunner],
        });
        s.watch_number(1);

        let check_matches_fresh = |s: &Session, label: &str| {
            let cached = s.watch_model();
            let w = &s.play.game.world;
            let colours = &s.house_colours;
            let (fresh_houses, _) = watch::roster(
                w,
                s.observer.house,
                |h| colours.get(usize::from(h.0)).copied().unwrap_or([255; 3]),
                |h| s.observer.activity.current(h).map(|c| c.label),
            );
            let fresh_lines =
                watch::production_lines(w, HouseId(0), |t| s.cached_watch_name_ready(t));
            assert_eq!(cached.houses, fresh_houses, "{label}: houses");
            assert_eq!(
                cached.profile.as_ref().unwrap().lines,
                fresh_lines,
                "{label}: lines"
            );
            cached
        };

        let w0 = check_matches_fresh(&s, "initial");
        let v0 = w0.houses[0].forces.vehicles;

        // 1. Transfer object owner without advancing tick.
        s.play.game.world.obj_mut(u1).unwrap().owner = Some(HouseId(1));
        let w1 = check_matches_fresh(&s, "owner changed");
        assert_eq!(w1.houses[0].forces.vehicles, v0 - 1);

        // 2. Kill another object (`health = 0`) without advancing tick.
        s.play.game.world.obj_mut(u2).unwrap().health = 0;
        let w2 = check_matches_fresh(&s, "health zeroed");
        assert_eq!(w2.houses[0].forces.vehicles, v0 - 2);

        // 3. Mutate house credits without advancing tick.
        let before_credits = w2.houses[0].credits;
        s.play.game.world.houses[0].credits = before_credits + 777;
        let w3 = check_matches_fresh(&s, "credits changed");
        assert_eq!(w3.houses[0].credits, before_credits + 777);

        // 4. Mark another house defeated without advancing tick.
        s.play.game.world.houses[1].econ.result.defeated = true;
        let w4 = check_matches_fresh(&s, "defeated changed");
        assert!(w4.houses[1].defeated);

        // 5. Mutate production item progress and hold without advancing tick.
        {
            let item = s.play.game.world.econ.lines.lines[line_idx]
                .item
                .as_mut()
                .unwrap();
            item.progress = 27;
            item.hold = Hold::Player;
        }
        let w5 = check_matches_fresh(&s, "production progress & hold changed");
        let l5 = &w5.profile.as_ref().unwrap().lines[0];
        assert_eq!(l5.percent, 50);
        assert_eq!(l5.status, Some("Held"));

        // 6. Replace queued item type (same length) with `item = None` on the same tick.
        {
            let line = &mut s.play.game.world.econ.lines.lines[line_idx];
            line.item = None;
            line.queue[0] = miner;
        }
        let w6 = check_matches_fresh(&s, "queued type replaced");
        assert_eq!(w6.profile.as_ref().unwrap().lines[0].name, "MINER");
    }

    /// spec: S-0610 claims 9, 10 and 11 (psychic sensor eligibility and enemy unit
    /// targets/destinations are tested afresh when drawing, so same-tick changes never
    /// expose obsolete intelligence).
    #[test]
    fn intent_cache_tracks_same_tick_target_dest_and_sensor_changes() {
        let mut rs = fixture::ruleset();
        rs.sim
            .buildings
            .get_mut("POWERPLANT")
            .unwrap()
            .econ
            .psychic_detection_radius = Some(10);
        let rules = Arc::new(SimRules::new(&rs, "synthetic-psychic-cache"));
        let mut s = bare_session(rules, false);
        let me = s.play.me();
        let c0 = fixture::at(0, 0);
        let c1 = fixture::at(2, 0);
        let sensor = testkit::spawn(
            &mut s.play.game.world,
            SKind::Building,
            "POWERPLANT",
            me.0,
            c0,
            0,
        );
        let enemy = testkit::spawn(
            &mut s.play.game.world,
            SKind::Vehicle,
            "GUNNER",
            1,
            fixture::at(4, 0),
            0,
        );

        let assert_matches = |s: &Session, label: &str| {
            let expected = glasnost_sim::psychic::intent_lines(&s.play.game.world, me);
            let actual = s.cached_intent_lines().to_vec();
            assert_eq!(actual, expected, "{label}");
            actual
        };

        assert!(assert_matches(&s, "no intent initially").is_empty());

        // Set in-range cell destination on the same tick.
        s.play.game.world.obj_mut(enemy).unwrap().dest = Some(Target::Cell(c0));
        let l1 = assert_matches(&s, "dest c0");
        assert_eq!(l1.len(), 1);
        assert!(!l1[0].to_target);

        // Change destination to another in-range cell on the same tick.
        s.play.game.world.obj_mut(enemy).unwrap().dest = Some(Target::Cell(c1));
        let l2 = assert_matches(&s, "dest moved to c1");
        assert_eq!(l2.len(), 1);
        assert_ne!(l2[0].to, l1[0].to);

        // Assign an attack target on the same tick (takes precedence over dest).
        s.play.game.world.obj_mut(enemy).unwrap().target = Some(Target::Object(sensor));
        let l3 = assert_matches(&s, "target assigned");
        assert_eq!(l3.len(), 1);
        assert!(l3[0].to_target);

        // Switch off the psychic sensor on the same tick: lines vanish immediately.
        s.play
            .game
            .world
            .obj_mut(sensor)
            .unwrap()
            .econ
            .building
            .switched_off = true;
        assert!(assert_matches(&s, "sensor switched_off").is_empty());

        // Switch back on, then take the sensor off the map on the same tick.
        s.play
            .game
            .world
            .obj_mut(sensor)
            .unwrap()
            .econ
            .building
            .switched_off = false;
        assert_eq!(assert_matches(&s, "sensor restored").len(), 1);
        s.play.game.world.obj_mut(sensor).unwrap().on_map = false;
        assert!(assert_matches(&s, "sensor off map").is_empty());
    }

    // Exercise Tracked from outside the play module, using the owned field types.
    #[test]
    fn tracked_fields_support_replacement_borrowed_iteration_and_ownership() {
        let mut play = bare_session(fixture::rules(), false).play;
        let mut replacement: Game = bare_session(fixture::rules(), false).play.game.into_inner();
        let original_tick = play.world().tick;
        replacement.world.tick = original_tick + 1;
        let game_rev = play.game.revision();
        let old: Game = play.game.replace(replacement);
        assert_ne!(play.game.revision(), game_rev);
        assert_eq!(old.world.tick, original_tick);
        let game: Game = play.game.into_inner();
        assert_eq!(game.world.tick, original_tick + 1);

        let mark = GroupMark {
            group: 1,
            by: HouseId(0),
        };
        let id = ObjectId(1);
        let empty = play.groups.replace(BTreeMap::from([(id, mark)]));
        assert!(empty.is_empty());
        let groups_rev = play.groups.revision();
        let mut seen = Vec::new();
        for (&key, &value) in &play.groups {
            seen.push((key, value));
        }
        assert_eq!(seen, [(id, mark)]);
        assert_eq!(play.groups.revision(), groups_rev);
        for (_, value) in &mut play.groups {
            value.group = 2;
        }
        assert_ne!(play.groups.revision(), groups_rev);
        let groups: BTreeMap<ObjectId, GroupMark> = play.groups.into_inner();
        assert_eq!(groups[&id].group, 2);
    }

    /// spec: S-0111 claim 17 (control-group digits must update when `loaded.live` is
    /// edited or replaced, when `play.groups` is edited directly at equal length, and when
    /// a member's `on_map` or ownership changes on the same tick).
    #[test]
    fn group_digits_cache_tracks_live_replacement_direct_edits_and_same_tick_changes() {
        let mut s = bare_session(fixture::rules(), false);
        let me = s.play.me();
        let u1 = testkit::spawn(
            &mut s.play.game.world,
            SKind::Vehicle,
            "GUNNER",
            me.0,
            fixture::at(0, 0),
            0,
        );
        let u2 = testkit::spawn(
            &mut s.play.game.world,
            SKind::Vehicle,
            "GUNNER",
            me.0,
            fixture::at(2, 0),
            0,
        );
        let assert_live_digits =
            |s: &mut Session, expected: BTreeMap<ObjectId, u8>, label: &str| {
                s.update_marks();
                assert!(s.last_digits_key.is_some(), "{label}: expected warm cache");
                // Check the installed digits without invalidating the key for the next edit.
                assert!(
                    !s.resources
                        .loaded
                        .live
                        .as_mut()
                        .expect("live drawing")
                        .set_group_digits(expected),
                    "{label}: live drawing did not receive expected group digits"
                );
            };

        s.play.selection = vec![u1];
        s.play.make_group(1);
        assert_live_digits(&mut s, BTreeMap::from([(u1, 1)]), "initial group 1");

        // The live body stamp and both play revisions stay the same.
        let warm = s.last_digits_key;
        assert!(
            s.loaded
                .live
                .as_mut()
                .unwrap()
                .set_group_digits(BTreeMap::new())
        );
        assert!(s.last_digits_key.is_none());
        assert_live_digits(&mut s, BTreeMap::from([(u1, 1)]), "after direct live edit");
        assert_eq!(s.last_digits_key, warm);

        // Replace `loaded.live` inline with a fresh Live (same field address, new body_stamp).
        let other = bare_session(fixture::rules(), false);
        s.loaded.live = other.into_resources().loaded.live;
        assert_live_digits(
            &mut s,
            BTreeMap::from([(u1, 1)]),
            "after inline loaded.live replacement",
        );

        // Direct equal-length edit without going through make_group.
        s.play.groups.clear();
        s.play.groups.insert(u2, GroupMark { group: 2, by: me });
        assert_live_digits(
            &mut s,
            BTreeMap::from([(u2, 2)]),
            "after direct equal-length groups edit",
        );

        // Same-tick `on_map` change clears the digit.
        s.play.game.world.obj_mut(u2).unwrap().on_map = false;
        assert_live_digits(&mut s, BTreeMap::new(), "after on_map = false");

        // Restore `on_map`, then transfer ownership on the same tick.
        s.play.game.world.obj_mut(u2).unwrap().on_map = true;
        assert_live_digits(&mut s, BTreeMap::from([(u2, 2)]), "after on_map restored");
        s.play.game.world.obj_mut(u2).unwrap().owner = Some(HouseId(1));
        assert_live_digits(&mut s, BTreeMap::new(), "after ownership transfer");
    }
}
