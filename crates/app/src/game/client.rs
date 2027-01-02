//! The game client without its window: the screens (`glasnost_ui::shell`),
//! the install, the running [`Session`], pacing, sound and input. The
//! window layer (`super::window`) feeds it events and draws what
//! [`Client::frame`] returns; tests and local snapshots drive it directly
//! and draw on the CPU ([`Client::frame_rgba`]).
//!
//! Work that reads files is asynchronous (the web reads picked files
//! lazily): the client hands out a [`Job`], the window layer runs it
//! ([`run_job`]) and gives the result back ([`Client::done`]).
//!
//! Network games (M9 N3) live in the `net` part of this module
//! (`client_net.rs`): the multiplayer screen, a room on a relay through a
//! [`super::link::Link`], the lockstep-paced game and chat.

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_audio::bank::SoundBank;
use glasnost_audio::catalog::SoundCatalog;
use glasnost_audio::events::{Audio, local_voice_set};
use glasnost_audio::mixer::View as SoundView;
use glasnost_audio::music::{Music, Phase as MusicPhase};
use glasnost_audio::output::OutputState;
use glasnost_audio::speech::SpeechCatalog;
use glasnost_audio::stand::Stand;
use glasnost_render::batch2d::CpuImage;
use glasnost_sim::rng::Rng;
use glasnost_sim::targeting::{KeyCommand, Modifiers};
use glasnost_sim::world::HouseId;
use glasnost_ui::draw::{DrawList, colour};
use glasnost_ui::end::{End, EndHit};
use glasnost_ui::geom::{Point, Rect, SafeArea, Scale};
use glasnost_ui::mapgen::GenHit;
use glasnost_ui::menu::{self, MenuHit};
use glasnost_ui::netmenu::{NetField, NetForm, NetHit};
use glasnost_ui::setup::{self as ui_setup, Lobby, SetupHit};
use glasnost_ui::shell::{Event, Screen, Shell};
use glasnost_ui::widget::{Focus, Nav, ScrollMetrics, Targets};
#[cfg(test)]
use glasnost_vfs::FileRef;
use glasnost_vfs::{PickedFile, Vfs};

use super::captions::Captions;
use super::direct::{Ice, OpenPair, Shape, Timeouts, platform_direct};
use super::display::Display;
use super::install::{self, Install};
use super::link::{BrowserConnect, Connect, DEFAULT_RELAY, platform_connect};
use super::mod_catalog::{DEFAULT_CATALOG_URL, ModCatalog};
use super::mod_fetch::{FetchError, RemoteFetcher};
#[cfg(test)]
use super::mod_package::ModPackage;
use super::mod_package::{self, ArtLayers, ModLibrary, ModSet};
use super::mod_store::{self, ModStore};
use super::mod_url::{ModLink, ValidatedUrl};
use super::paint::Painter;
use super::play::Button;
use super::report::{SaveReport, platform_save};
use super::session::{
    GroupCommand, MAP_IMAGE, MapSource, RADAR_IMAGE, Session, SessionEvent, SideKey,
};
use super::touch::{self, Carry, Gesture, Strip, Touches, WheelDelta};
use crate::mapview::live::Pacer;
use crate::settings::{AUTO_SCALE, Action, Bindings, Settings, Store};
use glasnost_ui::settings::SettingsHit;

/// Asynchronous work the client asks for. One job is in flight at a time,
/// so the size of its largest variant does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Job {
    /// Enumerate a native folder and mount its files on the loader.
    #[cfg(not(target_arch = "wasm32"))]
    Folder(std::path::PathBuf),
    /// Mount the picked install files.
    Mount(Vec<PickedFile>),
    /// Read the menus' data from the mounted install.
    Prepare(Vfs, super::RuleFiles),
    /// Match file parsing, writing or staged opening on a private mount.
    Match(Option<Vfs>, Box<MatchJob>),
    /// Validate a local import or a verified room transfer.
    Import(Import),
    /// Fetch and validate a remote static-JSON community mod catalog feed.
    FetchCatalog {
        /// Monotonic fetch identifier (used on wasm for immediate abort).
        id: u64,
        /// Validated remote catalog URL.
        url: ValidatedUrl,
        /// Platform HTTP(S) transport.
        fetcher: RemoteFetcher,
        /// Identifies this request if superseded or cancelled.
        ticket: Arc<()>,
        /// Dropped when the catalog tab closes or switches feeds.
        lifetime: std::sync::Weak<()>,
    },
    /// Fetch, SHA-256 verify, and parse a remote mod ZIP in isolation.
    FetchRemoteMod {
        /// Monotonic fetch identifier (used on wasm for immediate abort).
        id: u64,
        /// Validated remote mod request with pinned SHA-256 digest.
        request: RemoteModRequest,
        /// Platform HTTP(S) transport.
        fetcher: RemoteFetcher,
        /// Identifies this request if superseded or cancelled.
        ticket: Arc<()>,
        /// Dropped when the review modal closes or cancels.
        lifetime: std::sync::Weak<()>,
    },
    /// Rebuild setup on a private mount.
    Mod {
        /// Explicit selection.
        choice: ModChoice,
        /// Private search order with the same install files.
        vfs: Vfs,
        /// Base installation pack for target compatibility checks.
        pack: Option<glasnost_mapgen::Pack>,
        /// Enforce client-only cosmetic packages when `--lua-map` is active.
        cosmetic_only_required: bool,
        /// Identifies this request if a later job supersedes it.
        ticket: Arc<()>,
        /// A menu draft or room can close while the worker is queued.
        lifetime: Option<std::sync::Weak<()>>,
    },
    /// Generate a local preview using a cached palette or a private mount.
    Generate {
        /// Owned source and recipe.
        request: Generation,
        /// Only needed to resolve an uncached theater.
        vfs: Option<Vfs>,
    },
    /// Load a map and start its game.
    Start {
        /// The file system.
        vfs: Vfs,
        /// The same local files used to prepare the menu.
        rule_files: super::RuleFiles,
        /// Optional local renderer inputs, separate from gameplay lookup.
        package_art: ArtLayers,
        /// Resolved presentation-only cosmetic layers for this match.
        presentation: mod_package::PresentationContent,
        /// The map file.
        file: MapSource,
        /// The setup screen's choices.
        lobby: Lobby,
        /// The countries the screen offered.
        offered: Vec<String>,
        /// The game's seed.
        seed: u32,
        /// The announcement data, for loading the local voice set's files
        /// (S-0701 claim 34).
        speech: SpeechCatalog,
        /// The house played from here (a network game's slot); `None`: the
        /// first person's house.
        local: Option<HouseId>,
        /// The session's cursor palette keep (S-0111 claim 19a).
        cursor: super::session::CursorPaletteKeep,
        /// The session's palette state after its previous game, `None` for
        /// its first (S-0103 claims 2 and 3; [`Client::palettes`]).
        palettes: Option<Box<glasnost_render::palette::PaletteState>>,
        /// The player houses show our colour-blind colours (the person's
        /// setting; presentation only).
        colour_blind: bool,
        /// Palette-aware 2× pixel-art upscaling for this game's 1× sprites and
        /// terrain tiles (presentation only).
        xbrz_upscale: bool,
        /// `local` is an AI house the client watches (the performance
        /// benchmark, M8 step C4).
        watch: bool,
    },
}

/// The result of a [`Job`].
pub enum Done {
    /// The install was mounted, or why not.
    Mounted(Result<Vfs, String>),
    /// The menus' data, with the file system back.
    Prepared(Vfs, Result<Box<Install>, String>),
    /// Result for a file dialog, valid only while its ticket is current.
    Match(Box<MatchResult>),
    /// Parsed archives for the draft or current room.
    Imported(Imported),
    /// Result of fetching and parsing a remote catalog feed.
    CatalogFetched {
        /// Request identity.
        ticket: Arc<()>,
        /// Parsed catalog or fetch/validation error.
        result: Result<ModCatalog, FetchError>,
    },
    /// Result of fetching, verifying, and parsing a remote mod ZIP.
    RemoteModFetched {
        /// Request identity.
        ticket: Arc<()>,
        /// Verified remote mod package or failure reason.
        result: Result<VerifiedRemoteMod, RemoteModError>,
    },
    /// Commit the returned snapshot only together with a successful menu.
    Mod {
        /// Private search order.
        vfs: Vfs,
        /// Request identity.
        ticket: Arc<()>,
        /// The proposed selection, empty on removal.
        package: Option<Arc<ModSet>>,
        /// Menu or the reason the selection could not be applied.
        menu: Result<Box<Install>, String>,
    },
    /// A preview or its diagnostic.
    Generated(Generated),
    /// The game started, or why not, with the file system back and the
    /// local voice set's announcement files (S-0701 claim 34).
    Started(Vfs, Box<Result<Session, String>>, SoundBank),
}

async fn mount(files: Vec<PickedFile>) -> Done {
    Done::Mounted(crate::files::mount(files).await.map(|(vfs, _)| vfs))
}

/// Runs a job.
pub async fn run_job(job: Job) -> Done {
    match job {
        #[cfg(not(target_arch = "wasm32"))]
        Job::Folder(dir) => match crate::files::native_files(&dir) {
            Ok(files) => Box::pin(mount(files)).await,
            Err(e) => Done::Mounted(Err(e)),
        },
        Job::Mount(files) => Box::pin(mount(files)).await,
        Job::Match(vfs, job) => Done::Match(Box::pin(job.run(vfs)).await),
        Job::Import(request) => Done::Imported(Box::pin(request.run()).await),
        Job::FetchCatalog {
            id,
            url,
            fetcher,
            ticket,
            lifetime,
        } => Done::CatalogFetched {
            ticket,
            result: Box::pin(catalog::fetch_catalog(id, url, fetcher, lifetime)).await,
        },
        Job::FetchRemoteMod {
            id,
            request,
            fetcher,
            ticket,
            lifetime,
        } => Done::RemoteModFetched {
            ticket,
            result: Box::pin(catalog::fetch_remote_mod(id, request, fetcher, lifetime)).await,
        },
        Job::Mod {
            choice,
            vfs,
            pack,
            cosmetic_only_required,
            ticket,
            lifetime,
        } => Box::pin(choice.run(vfs, pack, cosmetic_only_required, ticket, lifetime)).await,
        Job::Prepare(mut vfs, rule_files) => {
            let r = Box::pin(install::prepare_with_rules(&mut vfs, &rule_files))
                .await
                .map(Box::new);
            Done::Prepared(vfs, r)
        }
        Job::Generate { request, vfs } => Done::Generated(Box::pin(request.run(vfs)).await),
        Job::Start {
            mut vfs,
            rule_files,
            package_art,
            presentation,
            file,
            lobby,
            offered,
            seed,
            speech,
            local,
            cursor,
            palettes,
            colour_blind,
            xbrz_upscale,
            watch,
        } => {
            let make = |rules: &glasnost_sim::rules::SimRules| {
                // spec: S-0202 claim 8 (both streams take the game's seed); the lobby's own stream
                // takes it too (S-0412 claims 6 and 7)
                ui_setup::game_setup(&lobby, rules, &offered, seed, seed).map_err(|e| e.to_string())
            };
            let art_slice = if !presentation.art.as_slice().is_empty() {
                presentation.art.as_slice()
            } else {
                package_art.as_slice()
            };
            // Keep `Session::start_with_content`'s future and its unboxed
            // `Result<Session, String>` off `run_job`'s stack frame and state
            // machine before awaiting `load_voices` (native debug stacks and
            // the 1 MiB web stack).
            let mut r = Box::pin(start_session(
                &mut vfs,
                file,
                &make,
                local,
                &cursor,
                palettes.map(|p| *p),
                colour_blind,
                xbrz_upscale,
                watch,
                lobby.layers,
                mod_package::Content {
                    rules: &rule_files,
                    art: art_slice,
                    bind_base_sounds: false,
                    presentation: Some(&presentation),
                },
            ))
            .await;
            if !lobby.mod_options.is_empty()
                && let Ok(s) = &mut *r
            {
                match s.play.game.set_mod_options(lobby.mod_options) {
                    Ok(()) => s.play.capture.refresh_start(&s.play.game),
                    Err(e) => *r = Err(e.to_string()),
                }
            }
            let voices = match &*r {
                Ok(s) => Box::pin(load_voices(&mut vfs, &speech, s)).await,
                Err(_) => SoundBank::new(),
            };
            Done::Started(vfs, r, voices)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn start_session(
    vfs: &mut Vfs,
    file: MapSource,
    make: crate::mapview::live::MakeSetup<'_>,
    local: Option<HouseId>,
    cursor: &super::session::CursorPaletteKeep,
    palettes: Option<glasnost_render::palette::PaletteState>,
    colour_blind: bool,
    xbrz_upscale: bool,
    watch: bool,
    layers: glasnost_rules::layers::Layers,
    content: mod_package::Content<'_>,
) -> Box<Result<Session, String>> {
    Box::new(
        Box::pin(Session::start_with_content(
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
        ))
        .await,
    )
}

async fn load_voices(vfs: &mut Vfs, speech: &SpeechCatalog, s: &Session) -> SoundBank {
    let mut voices = SoundBank::new();
    let set = local_voice_set(&s.play.game.world, s.play.local);
    // spec: S-0701 claim 34 (each announcement a separate file, opened through the file lookup, never from the bank)
    let files = speech.files(set).into_iter().filter_map(|name| {
        let file = vfs.resolve(&name)?;
        Some((name, file))
    });
    vfs.visit_resolved(files, |name, result| {
        if let Ok(bytes) = result {
            voices.add_file_bytes(&name, &bytes);
        }
    })
    .await;
    voices
}

/// A key the client reacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A letter or digit, lower case.
    Char(char),
    /// Escape: the options menu.
    Escape,
    /// An arrow key.
    Left,
    /// An arrow key.
    Right,
    /// An arrow key.
    Up,
    /// An arrow key.
    Down,
    /// Enter: sends a chat line, opens the game's chat; presses the focused
    /// control on a menu; places at the keyboard cell.
    Enter,
    /// Backspace in a text field; holds or cancels the focused sidebar
    /// icon.
    Backspace,
    /// Tab (with Shift: backwards): the next control.
    Tab,
    /// Space: presses the focused control.
    Space,
    /// Page Up: the previous sidebar tab.
    PageUp,
    /// Delete: deletes the selected route point (S-0213 claim 16e).
    Delete,
    /// Page Down: the next sidebar tab.
    PageDown,
}

/// The images a frame shows, by id, when they changed.
pub struct FrameImages {
    /// `(id, width, height, rgba)`.
    pub changed: Vec<(u32, u32, u32, Vec<u8>)>,
    /// Image ids removed from the scene whose GPU textures should be freed.
    pub cleared: Vec<u32>,
}

/// Remember the control the player actually saw. Scrolling, loading a
/// folder or resizing can put a different action under a held pointer.
#[derive(Clone)]
struct PressOrigin {
    at: Point,
    touch: bool,
    net: Option<NetHit>,
    menu: Option<MenuHit>,
    room: Option<SetupHit>,
    campaign: Option<glasnost_ui::campaign::CampaignHit>,
    upgrade: Option<glasnost_ui::upgrades::Action>,
    action: Option<super::session::ActionPress>,
    mod_hud: Option<super::session::ModHudPress>,
}

/// A touch belongs to the build entry under the finger when it went down.
/// Only an active entry arms a long press. Idle icons stay ordinary taps.
#[derive(Clone, Copy, Debug)]
struct CameoPress {
    id: u64,
    /// Shown tab, icon index and entry under the original contact.
    target: (usize, usize, glasnost_ui::hud::Entry),
    start: Point,
    hold_since: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyboardButton {
    Cancel,
    Done,
}

/// The drawn keyboard belongs to one field. Edits within the field leave
/// its buttons alone, even if an IME commits text while Send is held.
#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyboardBar {
    field: u8,
    scale: Scale,
    bar: Rect,
    done: Rect,
    cancel: Option<Rect>,
}

impl KeyboardBar {
    fn button(&self, p: Point) -> Option<KeyboardButton> {
        if self.cancel.is_some_and(|r| self.scale.rect(r).contains(p)) {
            return Some(KeyboardButton::Cancel);
        }
        self.scale
            .rect(self.done)
            .contains(p)
            .then_some(KeyboardButton::Done)
    }
}

/// Inertia starts when the finger lifts. Its clock only advances while
/// the fling is active, regardless of earlier idle or background updates.
#[derive(Clone, Copy, Debug)]
struct Fling {
    /// Logical UI pixels per second.
    velocity: f32,
    last_ms: i64,
}

/// Active two-finger map pan while one-finger box-select mode is armed.
#[derive(Clone, Copy, Debug)]
struct TwoFingerPan {
    a: (u64, Point),
    b: (u64, Point),
    last_mid: Point,
}

/// Inputs to the radar picture, including edits between ticks and
/// switching the watched player (design: render #523).
#[derive(Clone, Copy, PartialEq, Eq)]
struct RadarKey {
    tick: i32,
    changes: u64,
    picture: Option<u64>,
    world: u64,
    local: Option<HouseId>,
    sight: u64,
}

/// Device uploads and CPU snapshots retain their images independently.
enum RadarTarget {
    Device,
    Snapshot,
}

/// The client.
pub struct Client {
    /// The screens.
    pub shell: Shell,
    /// The install's menu data, once read. Replace through [`Done::Prepared`]
    /// so the immutable map index, swatches and previews change with it.
    pub install: Option<Install>,
    /// The session's palette state as its last started game left it,
    /// handed to the next game (S-0103 claims 2 and 3); `None` before the
    /// first game of an install.
    pub palettes: Option<Box<glasnost_render::palette::PaletteState>>,
    /// The mounted file system, while no job holds it.
    pub vfs: Option<Vfs>,
    /// The running game.
    pub session: Option<Session>,
    files: records::Files,
    rule_files: super::RuleFiles,
    /// Live snapshot. Replaced together with the menu and local map list.
    package: Option<Arc<ModSet>>,
    pub(super) startup_mod: Option<ModLibrary>,
    library: ModLibrary,
    editor: Option<packages::Editor>,
    mod_store: Option<Box<dyn ModStore>>,
    mod_store_restored: bool,
    mod_store_read_only: bool,
    web_mod_store_attached: bool,
    #[cfg(any(target_arch = "wasm32", test))]
    needs_web_mod_reload: bool,
    mod_persist_notice: Option<PersistNotice>,
    pending_restore_library: Option<ModLibrary>,
    pending_restore_warnings: Vec<String>,
    persist_on_mod_commit: bool,
    #[cfg(any(target_arch = "wasm32", test))]
    pending_web_hydrated: Option<mod_store::HydrateOutcome>,
    #[cfg(target_arch = "wasm32")]
    pending_mod_save: Option<mod_store::PendingSave>,
    pub(super) benchmark: bool,
    mod_ticket: Option<Arc<()>>,
    remote_ticket: Option<Arc<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    remote_fetcher: RemoteFetcher,
    #[cfg(target_arch = "wasm32")]
    remote_fetcher: Option<RemoteFetcher>,
    next_remote_fetch_id: u64,
    default_catalog_url: String,
    pending_mod_link: Option<Result<ModLink, String>>,
    pending_catalog_url: Option<Result<ValidatedUrl, String>>,
    pending_open_mods: bool,
    #[cfg(any(target_arch = "wasm32", test))]
    pending_browser_invite: bool,
    pending_mount_error: Option<String>,
    remote_review: Option<catalog::RemoteReview>,
    catalog: Box<catalog::CatalogState>,
    mod_picker: packages::Picker,
    /// A file may apply to the menu and conflict with a particular map.
    rules_error: Option<(usize, String)>,
    /// Explicit native strategy. Never used when joining or hosting a lobby.
    pub(crate) lua_ai: Option<glasnost_ai::lua::Program>,
    pub(crate) lua_map: Option<Result<String, String>>,
    generation: Box<generation::State>,
    /// The quads' atlas and palettes.
    pub painter: Painter,
    /// The side of the painter's atlas: the device's sprite atlas side
    /// ([`Client::fit_atlas`]).
    atlas_side: u32,
    /// The menu's status line.
    pub status: String,
    /// Sound, created at the first game start.
    pub audio: Option<Audio>,
    /// Whether the window has the focus (S-0201 claim 9).
    pub focused: bool,
    /// The update runs between frames ([`Client::update_unseen`]): its
    /// ticks' frames are put off to the next frame (design: render (#138)).
    unseen: bool,
    /// Whether the battlefield is composed here on the CPU (else the window
    /// layer draws it on the GPU).
    pub cpu_map: bool,
    /// Counts the games started (the window layer re-uploads the
    /// battlefield's scene when it changes).
    pub game_serial: u64,
    /// Whether Quit is offered (not on the web).
    pub can_quit: bool,
    /// The view's size in view pixels: the window's size divided by the
    /// display factor ([`Client::set_window`]); the window's size where
    /// the client was only given [`Client::resize`].
    pub size: (i32, i32),
    /// The window as the host gave it ([`Client::set_window`]); `None` for
    /// a client sized only through [`Client::resize`] (tests, the
    /// benchmark), which draws one view pixel per screen pixel.
    window: Option<Display>,
    /// Whether `window` was pinned explicitly via [`Client::set_display`]
    /// (offscreen benchmarks) so [`Client::refit_display`] leaves it intact
    /// and [`Client::ui_scale`] keeps 1:1 pixels under `AUTO_SCALE`.
    fixed_display: bool,
    /// The seed of the next game (the window layer sets it from the host
    /// clock; S-0202 claim 8).
    pub next_seed: u32,
    /// A job waiting to run.
    pub job: Option<Job>,
    /// Set when the person chose Quit.
    pub quit: bool,
    /// The person asked to pick an install folder.
    pub pick_install: bool,
    busy: bool,
    /// Distinguish a failed mount without a VFS from awaiting a folder.
    pub(super) mount_failed: bool,
    pacer: Pacer,
    /// The skirmish deadline for which the visible window armed a timer.
    tick_wait: Option<i64>,
    unsync: Rng,
    pointer: Option<Point>,
    press: Option<(Button, PressOrigin)>,
    held: [bool; 4],
    /// The main menu's targets of the last frame.
    pub menu_targets: Targets<MenuHit>,
    /// The setup screen's targets of the last frame.
    pub setup_targets: Targets<SetupHit>,
    /// The end screen's targets of the last frame.
    pub end_targets: Targets<EndHit>,
    /// Cleared on a new game or device to force the first upload.
    radar_key: Option<RadarKey>,
    /// The radar picture last sent to the device (design: render #137).
    pub(super) radar_sent: Vec<u8>,
    /// Alternates with `radar_sent` on a changed picture. The GPU borrows
    /// the upload directly, so both RGBA allocations stay on the client.
    radar_buf: Vec<u8>,
    /// The picture in `cpu_images`, which can be newer or older than the device's.
    cpu_radar_key: Option<RadarKey>,
    cpu_images: BTreeMap<u32, CpuImage>,
    /// The multiplayer screen's fields.
    pub netform: NetForm,
    /// How the client opens a link to a relay (`None`: no network here).
    pub connect: Option<Connect>,
    /// An alternative to the relay when the platform supports hosting.
    pub browser_connect: Option<BrowserConnect>,
    /// How the client opens a direct link to another peer of its game
    /// (M9 N7; `None`: the relay carries everything).
    pub direct: Option<OpenPair>,
    /// The direct links' ICE servers when set here (a command-line or URL
    /// option); else the settings' (none by default).
    pub ice: Ice,
    /// A bad network on the direct path (the soak, M9 N7).
    pub direct_shape: Option<Shape>,
    /// The direct links' timeouts (the defaults but in tests).
    pub direct_timeouts: Timeouts,
    /// The build this client names in a room ([`BUILD`]).
    pub build: String,
    /// How the client stores a desync report (`None`: it cannot here).
    pub save_report: Option<SaveReport>,
    /// How the client stores a pathing report (M8 A4; `None`: it cannot
    /// here).
    pub save_path_report: Option<SaveReport>,
    /// The test-only perturbation a test client makes in a network game
    /// ([`Client::set_test`]).
    perturb: Option<glasnost_net::desync::Perturb>,
    /// The multiplayer screen's targets of the last frame.
    pub net_targets: Targets<NetHit>,
    /// The person's settings (M8 step C2): presentation and input only, never
    /// read by the simulation.
    pub settings: Settings,
    /// The settings screen's targets of the last frame.
    pub settings_targets: Targets<SettingsHit>,
    /// The binding waiting for a key on the settings screen.
    pub rebinding: Option<usize>,
    /// The settings screen's last note (a refusal or a storage problem).
    pub settings_note: String,
    /// The settings screen was opened from the game's options menu.
    settings_from_game: bool,
    store: Option<Box<dyn Store>>,
    net: Option<Box<net::Net>>,
    /// Pending explicit decision to share the selected ZIP or generated map.
    share_host: Option<net::Intent>,
    /// One verified snapshot retained only for an interrupted relay game.
    rejoin_content: Option<Arc<net::Shared>>,
    /// Local seek points for the same interrupted relay match.
    rejoin_index: Option<Box<super::capture::Interrupted>>,
    /// The connection whose private map load may finish later.
    room_start: Option<std::sync::Weak<()>>,
    net_status: (String, bool),
    /// The map of a network game is loading: its start is dropped if the
    /// game's link went meanwhile (M9 N5).
    net_loading: bool,
    chat_field: Option<Rect>,
    /// The host time of the last update.
    clock: i64,
    /// The modifiers held (Shift turns Tab backwards; Ctrl with an arrow
    /// moves the keyboard cell).
    mods: Modifiers,
    /// Whether the make-group key stands in for Ctrl with a digit: on in
    /// the web build only, where the browser may take Ctrl+digit first
    /// (design, M8 A4 round 5 seams); native keeps Ctrl+digit alone.
    pub group_fallback: bool,
    /// The make-group key is held.
    group_held: bool,
    /// Letters and Space held or consumed by the focused action panel.
    /// Keep releases paired even when activation hides the control.
    action_keys: u32,
    action_consumed: u32,
    /// The keyboard focus on the main menu.
    pub menu_focus: Focus<MenuHit>,
    /// The keyboard focus on the setup and room screens.
    pub setup_focus: Focus<SetupHit>,
    options_open: bool,
    option_note: Option<net::OptionNote>,
    local_option_note_pending: bool,
    /// The keyboard focus on the multiplayer screen.
    pub net_focus: Focus<NetHit>,
    /// The keyboard focus on the settings screen.
    pub settings_focus: Focus<SettingsHit>,
    /// The keyboard focus on the end screen.
    pub end_focus: Focus<EndHit>,
    /// The screen of the last frame (a new screen starts without focus).
    last_screen: Option<std::mem::Discriminant<Screen>>,
    /// The announcements' captions (M8 step C3).
    pub captions: Captions,
    /// Captions in the last frame sent to the device.
    drawn_captions: Captions,
    /// A snapshot drew visual work still due on the device.
    snapshot_redraw_pending: bool,
    /// Host time when audio was last serviced (`update` or `background_pump`).
    last_audio_pump: Option<i64>,
    /// Clock reading of the last gameplay cycle, held between ticks while
    /// the device continues to receive samples.
    play_audio_ms: Option<i64>,
    /// Host time when `net_pump` was last run (`update` or `background_pump`).
    last_net_pump: Option<i64>,
    /// Last visible network state, including asynchronous link transitions.
    network_view: Option<Box<NetworkView>>,
    /// The touch screen's gestures (`touch`; our own addition).
    touches: Touches,
    /// Whether this client has observed touch input (enables touch action
    /// controls on tablets and touch laptops as well as compact phones).
    touch_seen: bool,
    /// Active touch contact id for one-finger touch box-select drag.
    touch_box_id: Option<u64>,
    /// Most recent position of the active box-select finger (used if a second
    /// finger arrives to seamlessly switch into two-finger pan).
    touch_box_pos: Point,
    /// Active two-finger pan while box-select mode stays armed.
    two_finger_pan: Option<TwoFingerPan>,
    /// Active touch contact id for direct touch radar drag.
    touch_radar_id: Option<u64>,
    /// Active touch on a sidebar cameo.
    cameo_press: Option<CameoPress>,
    /// Brief toast shown after a cameo long-press fires (`(label, until_ms)`).
    hold_toast: Option<(String, i64)>,
    /// One-shot haptic pulse consumed by the host window (web `navigator.vibrate`).
    haptic_pulse: bool,
    /// Device safe-area insets (notch, rounded corners, home bar) in logical UI px.
    safe_insets: SafeArea,
    /// On-screen soft keyboard bottom inset in logical UI px (from `visualViewport`).
    keyboard_inset: i32,
    /// Deferred post-layout scroll request so the active typing field is
    /// revealed using the post-keyboard viewport and scroll limits.
    pub(super) pending_typing_scroll: bool,
    /// The floating keyboard controls of the last frame.
    keyboard: Option<KeyboardBar>,
    /// Origin of the first contact, including direct radar and box drags.
    touch_start: Option<(u64, PressOrigin)>,
    /// Whether desktop keyboard controls are expanded on compact Settings.
    pub(super) settings_show_keys: bool,
    /// Vertical scroll offset (logical pixels) for compact scrollable menus.
    screen_scroll: i32,
    /// Scroll bounds of the last drawn compact scrollable screen.
    scroll_metrics: ScrollMetrics,
    /// Momentum of the current menu, picker or Watch list.
    fling: Option<Fling>,
    /// A touchpad's pixel fractions between swipe events.
    wheel_carry: Carry,
    /// A touchpad swipe's pixels toward the next icon-strip row.
    wheel_strip: Strip,
    /// The map picker's decoded previews (design: map picker (lead's
    /// request 2026-11-13)).
    previews: maps::Previews,
    /// Indexed once per successful install, alongside the preview cache.
    map_list: glasnost_ui::mappick::MapList<'static>,
    blind_rules: Option<Box<ui_setup::SetupRules>>,
    /// True during headless `mod_tool check` visits: uses only the explicit
    /// selection and omits ambient library cosmetics and loose `glasnost-art/`.
    pub(super) check_mode: bool,
    /// Presentation-layered audio staged for the loading screen before the
    /// session is created.
    pub(super) loading_audio: Option<Arc<super::mod_audio::ModAudio>>,
    /// Canonical map label & origin captured at `start_game` / `net_begin`
    /// and stamped onto `Session` on `Done::Started`.
    pub(super) pending_map_origin: Option<(String, super::session::MapOrigin)>,
    /// Scripted campaign browser, briefing, active mission, and co-op agreement state (`#631`).
    campaign: Box<campaign::State>,
    /// Image ids cleared since the last device frame, drained into `FrameImages::cleared`.
    pub(super) pending_cleared_images: Vec<u32>,
}

impl Client {
    /// A client at the main menu.
    pub fn new() -> Self {
        Self::with_rules(super::RuleFiles::default())
    }

    /// Keep a snapshot for the lifetime of the client, including restarts.
    pub fn with_rules(rule_files: super::RuleFiles) -> Self {
        Self {
            rule_files,
            package: None,
            startup_mod: None,
            library: ModLibrary::default(),
            editor: None,
            mod_store: None,
            mod_store_restored: true,
            mod_store_read_only: false,
            web_mod_store_attached: false,
            #[cfg(any(target_arch = "wasm32", test))]
            needs_web_mod_reload: false,
            mod_persist_notice: None,
            pending_restore_library: None,
            pending_restore_warnings: Vec::new(),
            persist_on_mod_commit: false,
            #[cfg(any(target_arch = "wasm32", test))]
            pending_web_hydrated: None,
            #[cfg(target_arch = "wasm32")]
            pending_mod_save: None,
            benchmark: false,
            mod_ticket: None,
            remote_ticket: None,
            #[cfg(not(target_arch = "wasm32"))]
            remote_fetcher: RemoteFetcher::default_native(),
            #[cfg(target_arch = "wasm32")]
            remote_fetcher: None,
            next_remote_fetch_id: 0,
            default_catalog_url: DEFAULT_CATALOG_URL.to_owned(),
            pending_mod_link: None,
            pending_catalog_url: None,
            pending_open_mods: false,
            #[cfg(any(target_arch = "wasm32", test))]
            pending_browser_invite: false,
            pending_mount_error: None,
            remote_review: None,
            catalog: Box::default(),
            mod_picker: Default::default(),
            rules_error: None,
            shell: Shell::new(),
            install: None,
            palettes: None,
            vfs: None,
            session: None,
            files: records::Files::default(),
            painter: Painter::new(),
            atlas_side: glasnost_render::batch2d::ATLAS_SIZE,
            status: "Pick the game's install folder to begin.".into(),
            audio: None,
            focused: true,
            unseen: false,
            cpu_map: true,
            game_serial: 0,
            can_quit: true,
            size: (1024, 768),
            window: None,
            fixed_display: false,
            next_seed: 1,
            job: None,
            quit: false,
            pick_install: false,
            busy: false,
            mount_failed: false,
            pacer: Pacer::default(),
            tick_wait: None,
            unsync: Rng::new(1),
            pointer: None,
            press: None,
            held: [false; 4],
            menu_targets: Targets::new(),
            setup_targets: Targets::new(),
            end_targets: Targets::new(),
            radar_key: None,
            radar_sent: Vec::new(),
            radar_buf: Vec::new(),
            cpu_radar_key: None,
            cpu_images: BTreeMap::new(),
            netform: NetForm {
                build: net::BUILD.into(),
                ..NetForm::new(DEFAULT_RELAY)
            },
            connect: platform_connect(),
            browser_connect: None,
            direct: platform_direct(),
            ice: Ice::default(),
            direct_shape: None,
            direct_timeouts: Timeouts::default(),
            build: net::BUILD.into(),
            save_report: platform_save(),
            save_path_report: super::capture::platform_save(),
            perturb: None,
            net_targets: Targets::new(),
            settings: Settings::default(),
            settings_targets: Targets::new(),
            rebinding: None,
            settings_note: String::new(),
            settings_from_game: false,
            store: None,
            net: None,
            share_host: None,
            rejoin_content: None,
            rejoin_index: None,
            room_start: None,
            net_status: (String::new(), false),
            net_loading: false,
            lua_ai: None,
            lua_map: None,
            generation: Default::default(),
            chat_field: None,
            clock: 0,
            mods: Modifiers::default(),
            // design: the web stand-in for Ctrl+digit (M8 A4 round 5 seams)
            group_fallback: cfg!(target_arch = "wasm32"),
            group_held: false,
            action_keys: 0,
            action_consumed: 0,
            menu_focus: Focus::new(),
            setup_focus: Focus::new(),
            options_open: false,
            option_note: None,
            local_option_note_pending: false,
            net_focus: Focus::new(),
            settings_focus: Focus::new(),
            end_focus: Focus::new(),
            last_screen: None,
            captions: Captions::new(),
            drawn_captions: Captions::new(),
            snapshot_redraw_pending: false,
            last_audio_pump: None,
            play_audio_ms: None,
            last_net_pump: None,
            network_view: None,
            touches: Touches::new(),
            touch_seen: false,
            touch_box_id: None,
            touch_box_pos: Point::new(0, 0),
            two_finger_pan: None,
            touch_radar_id: None,
            cameo_press: None,
            hold_toast: None,
            haptic_pulse: false,
            safe_insets: SafeArea::ZERO,
            keyboard_inset: 0,
            pending_typing_scroll: false,
            keyboard: None,
            touch_start: None,
            settings_show_keys: false,
            screen_scroll: 0,
            scroll_metrics: ScrollMetrics::default(),
            fling: None,
            wheel_carry: Carry::default(),
            wheel_strip: Strip::default(),
            previews: maps::Previews::default(),
            map_list: Default::default(),
            blind_rules: None,
            check_mode: false,
            loading_audio: None,
            pending_map_origin: None,
            campaign: Box::default(),
            pending_cleared_images: Vec::new(),
        }
    }

    /// Auto follows the available view on both native and web windows.
    /// Windowless snapshots and benchmarks use exact pixels by default.
    pub fn ui_scale(&self) -> Scale {
        if (self.window.is_none() || self.fixed_display) && self.settings.ui_scale == AUTO_SCALE {
            return Scale::one(self.size);
        }
        Scale::fit(i32::from(self.settings.ui_scale), self.size)
    }

    /// Whether a job is running (a job leaves `job` when it
    /// starts and reports back later).
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// The interface's size in its logical pixels.
    pub fn ui_size(&self) -> (i32, i32) {
        self.ui_scale().ui
    }

    /// Whether a text field or the chat takes the keyboard's text now (the
    /// window repeats a held Backspace only then).
    pub fn typing_text(&self) -> bool {
        self.typing()
    }

    /// A blurred window still receives some captured and delayed events.
    /// Keep processing genuine pointer positions and key releases.
    pub(super) fn game_input_blocked(&self) -> bool {
        // spec: S-0201 claims 9 and 16.
        !self.focused
            && (self.shell.screen == Screen::Game
                || self.sharing_dialog_open()
                || self.options_open
                || self.files.modal()
                || self.editor.is_some()
                || self.remote_review.is_some())
    }

    /// Text delivered by the window's keyboard event.
    pub(super) fn keyboard_text(&mut self, text: &str) {
        if !self.game_input_blocked() {
            self.typed(text);
        }
    }

    /// Sets device safe-area insets and soft keyboard bottom inset (in logical
    /// UI pixels). When the on-screen keyboard rises while a text field on a
    /// scrollable network screen is focused, schedules a post-layout scroll so
    /// the field is revealed inside the post-keyboard viewport.
    pub fn set_insets(&mut self, safe: SafeArea, keyboard_inset: i32) {
        let prev_kb = self.keyboard_inset;
        if self.insets() != (safe, keyboard_inset.max(0)) {
            self.invalidate_list_layout();
        }
        self.safe_insets = safe;
        self.keyboard_inset = keyboard_inset.max(0);
        self.check_keyboard_gesture();
        let scrollable_typing = matches!(self.shell.screen, Screen::Multiplayer | Screen::Room)
            || (self.shell.screen == Screen::Menu && self.editor.is_some());
        if !self.typing_text() || !scrollable_typing {
            self.pending_typing_scroll = false;
        } else if self.keyboard_inset > prev_kb {
            self.pending_typing_scroll = true;
        }
    }

    /// Returns the currently focused text input's `(field_tag, current_text)`
    /// for live synchronization with the mobile virtual keyboard bridge.
    pub fn active_text(&self) -> Option<(u8, String)> {
        self.active_field()
            .map(|(tag, text)| (tag, text.to_owned()))
    }

    fn active_field(&self) -> Option<(u8, &str)> {
        match self.shell.screen {
            Screen::Menu if self.mod_catalog_typing() => match self.catalog.focus? {
                catalog::CatalogFocus::Search => {
                    Some((MOD_CATALOG_SEARCH_FIELD, &self.catalog.search))
                }
                catalog::CatalogFocus::FeedUrl => {
                    Some((MOD_CATALOG_FEED_FIELD, &self.catalog.feed_input))
                }
            },
            Screen::Multiplayer => match self.netform.focus? {
                NetField::Name => Some((1, &self.netform.name)),
                NetField::Relay => Some((2, &self.netform.relay)),
                NetField::Code => Some((3, &self.netform.code)),
            },
            Screen::Setup if self.shell.picker.open && self.shell.picker.typing => {
                if self.generation.open {
                    Some((MAP_SEED_FIELD, &self.generation.seed))
                } else {
                    Some((4, &self.shell.picker.query.search))
                }
            }
            Screen::Room => self
                .net
                .as_ref()
                .filter(|n| n.typing)
                .map(|n| (5, n.input.as_str())),
            Screen::Game => self
                .net
                .as_ref()
                .filter(|n| n.typing)
                .map(|n| (6, n.input.as_str())),
            _ => None,
        }
    }

    /// Maximum character count accepted by the currently focused text input,
    /// mirrored into `#glasnost-text`'s `maxlength` attribute on the web.
    pub fn active_text_max_len(&self) -> Option<usize> {
        match self.shell.screen {
            Screen::Menu if self.mod_catalog_typing() => match self.catalog.focus? {
                catalog::CatalogFocus::Search => Some(catalog::MOD_CATALOG_SEARCH_MAX),
                catalog::CatalogFocus::FeedUrl => Some(catalog::MOD_CATALOG_FEED_MAX),
            },
            Screen::Multiplayer => match self.netform.focus? {
                NetField::Name => Some(glasnost_ui::netmenu::NAME_CHARS),
                NetField::Relay => Some(glasnost_ui::netmenu::RELAY_CHARS),
                NetField::Code => Some(glasnost_ui::netmenu::CODE_CHARS),
            },
            Screen::Setup if self.shell.picker.open && self.shell.picker.typing => {
                Some(if self.generation.open {
                    generation::SEED_LEN
                } else {
                    glasnost_ui::mappick::SEARCH_CHARS
                })
            }
            Screen::Room | Screen::Game if self.net.as_ref().is_some_and(|n| n.typing) => {
                Some(glasnost_net::lobby::CHAT_CHARS)
            }
            _ => None,
        }
    }

    /// Replaces the currently focused text input's contents with `text`
    /// (filtered and clamped by the field's own rules). Used by the live mobile
    /// IME composition bridge so typing past a field's limit, mid-word
    /// autocorrect, or cursor edits can never drift against Rust state.
    pub fn set_mobile_text(&mut self, text: &str) {
        if self.game_input_blocked() || !self.typing_text() {
            return;
        }
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        match self.shell.screen {
            Screen::Menu if self.mod_catalog_typing() => {
                self.set_catalog_mobile_text(&clean);
            }
            Screen::Multiplayer => {
                match self.netform.focus {
                    Some(NetField::Name) => self.netform.name.clear(),
                    Some(NetField::Relay) => self.netform.relay.clear(),
                    Some(NetField::Code) => self.netform.code.clear(),
                    None => return,
                }
                if !clean.is_empty() {
                    self.netform.type_text(&clean);
                }
            }
            Screen::Setup if self.shell.picker.open && self.shell.picker.typing => {
                if self.generation.open {
                    self.generation.seed_text(&clean, true);
                    return;
                }
                self.shell.picker.query.search.clear();
                if !clean.is_empty() {
                    self.shell.picker.query.type_text(&clean);
                }
                self.refilter_maps();
                self.keep_map_query();
            }
            Screen::Room | Screen::Game => {
                if let Some(n) = self.net.as_mut().filter(|n| n.typing) {
                    n.input = clean
                        .chars()
                        .take(glasnost_net::lobby::CHAT_CHARS)
                        .collect();
                }
            }
            _ => {}
        }
    }

    /// Applies an incremental mobile IME edit (`backspaces` removed from the
    /// end, then `text` appended) to the currently focused text input.
    pub fn apply_mobile_edit(&mut self, backspaces: usize, text: &str) {
        if self.game_input_blocked() || !self.typing_text() {
            return;
        }
        for _ in 0..backspaces {
            self.key(Key::Backspace, true);
            self.key(Key::Backspace, false);
        }
        if !text.is_empty() {
            self.typed(text);
        }
    }

    /// Scrolls the active compact screen so the focused typing field lies fully
    /// inside the current (post-keyboard) scroll viewport. Returns `true` if
    /// `screen_scroll` changed so the caller can re-render the frame once.
    pub(super) fn reveal_active_typing_rect(&mut self) -> bool {
        let Some(r) = self.active_typing_rect() else {
            return false;
        };
        let vp = self.scroll_metrics.viewport;
        if vp.h <= 0 || self.scroll_metrics.max_scroll() == 0 {
            return false;
        }
        let before = self.screen_scroll;
        let margin = 6.min((vp.h - r.h).max(0) / 2);
        let pad = 4.min(margin);
        if r.y < vp.y + pad {
            self.scroll_screen(r.y - vp.y - margin);
        } else if r.bottom() > vp.bottom() - pad {
            self.scroll_screen(r.bottom() - vp.bottom() + margin);
        }
        self.screen_scroll != before
    }

    /// Returns the currently stored `(safe_area, keyboard_inset)` in logical
    /// UI pixels.
    pub fn insets(&self) -> (SafeArea, i32) {
        (self.safe_insets, self.keyboard_inset)
    }

    /// Effective safe area for layout: folds the active soft-keyboard height
    /// and the 44 px touch keyboard action bar (`Done` / `Send`) into the
    /// bottom inset whenever a text input or chat box is focused on touch.
    pub fn effective_safe(&self) -> SafeArea {
        let typing_bar = if self.touch_seen && self.typing_text() {
            44
        } else {
            0
        };
        let kb = if self.typing_text() {
            self.keyboard_inset
        } else {
            0
        };
        if kb > 0 || typing_bar > 0 {
            self.safe_insets
                .with_bottom(self.safe_insets.bottom.max(kb) + typing_bar)
        } else {
            self.safe_insets
        }
    }

    fn keyboard_layout(&self) -> Option<KeyboardBar> {
        if !self.touch_seen {
            return None;
        }
        let (field, _) = self.active_field()?;
        let scale = self.ui_scale();
        let (w, h) = scale.ui;
        let safe = self.safe_insets;
        let base = safe.bottom.max(self.keyboard_inset);
        let bar = Rect::new(0, (h - base - 44).max(safe.top), w, 44);
        let done = Rect::new(
            (w - safe.right - 72 - 8).max(safe.left + 4),
            bar.y + 4,
            72,
            36,
        );
        let cancel = (self.shell.screen == Screen::Game)
            .then(|| Rect::new((done.x - 68 - 6).max(safe.left + 4), done.y, 68, done.h));
        Some(KeyboardBar {
            field,
            scale,
            bar,
            done,
            cancel,
        })
    }

    fn keyboard_button(&self, p: Point) -> Option<KeyboardButton> {
        self.keyboard.as_ref()?.button(p)
    }

    fn activate_keyboard(&mut self, button: KeyboardButton) {
        match button {
            KeyboardButton::Cancel => self.cancel_typing(),
            KeyboardButton::Done => self.dismiss_typing(),
        }
    }

    /// Retire a press covered by either layout, even on a round trip
    /// between frames. Unrelated taps (including the first touch while
    /// a field has keyboard focus) still reach their original controls.
    fn check_keyboard_gesture(&mut self) {
        if self.press.is_none() && self.touch_start.is_none() {
            return;
        }
        let next = self.keyboard_layout();
        let covered = |p| {
            self.keyboard_button(p).is_some()
                || next.as_ref().is_some_and(|k| k.button(p).is_some())
        };
        if self.keyboard != next
            && (self
                .press
                .as_ref()
                .is_some_and(|(_, origin)| covered(origin.at))
                || self
                    .touch_start
                    .as_ref()
                    .is_some_and(|(_, origin)| covered(origin.at)))
        {
            self.cancel_game_gesture();
        }
    }

    /// Takes a pending short haptic pulse for a cameo long-press or a
    /// successful touch edit in the mod manager.
    pub fn take_haptic_pulse(&mut self) -> bool {
        std::mem::take(&mut self.haptic_pulse)
    }

    /// Suggested HTML `enterkeyhint` attribute for the active mobile text input.
    pub fn enter_key_hint(&self) -> &'static str {
        match self.shell.screen {
            Screen::Menu if self.mod_catalog_typing() => match self.catalog.focus {
                Some(catalog::CatalogFocus::Search) => "search",
                Some(catalog::CatalogFocus::FeedUrl) => "go",
                None => "done",
            },
            Screen::Setup if self.generation.open => "done",
            Screen::Setup if self.shell.picker.open && self.shell.picker.typing => "search",
            Screen::Room | Screen::Game if self.net.as_ref().is_some_and(|n| n.typing) => "send",
            Screen::Multiplayer => match self.netform.focus {
                Some(NetField::Name | NetField::Relay) => "next",
                _ => "done",
            },
            _ => "done",
        }
    }

    /// Logical rect of the floating touch `Done`/`Send` button while typing.
    pub fn keyboard_done_rect(&self) -> Option<Rect> {
        self.keyboard.map(|k| k.done)
    }

    /// Logical rect of the floating touch `Cancel` button beside `Send` while
    /// typing in-game chat.
    pub fn keyboard_cancel_rect(&self) -> Option<Rect> {
        self.keyboard?.cancel
    }

    /// Discards the active in-game chat message and closes the chat input.
    fn cancel_typing(&mut self) {
        if let Some(n) = self.net.as_mut() {
            n.input.clear();
            n.typing = false;
        }
        self.pending_typing_scroll = false;
    }

    fn active_typing_rect(&self) -> Option<Rect> {
        match self.shell.screen {
            Screen::Menu if self.mod_catalog_typing() => {
                let target = match self.catalog.focus? {
                    catalog::CatalogFocus::Search => {
                        MenuHit::Manage(glasnost_ui::mods::Action::CatalogSearchField)
                    }
                    catalog::CatalogFocus::FeedUrl => {
                        MenuHit::Manage(glasnost_ui::mods::Action::CatalogFeedUrlField)
                    }
                };
                self.menu_targets
                    .stops
                    .iter()
                    .find(|s| s.main == target)
                    .map(|s| s.rect)
                    .or_else(|| self.menu_targets.rect_of(&target))
            }
            Screen::Multiplayer => self.netform.focus.and_then(|f| {
                self.net_targets
                    .stops
                    .iter()
                    .find(|s| s.main == NetHit::Field(f))
                    .map(|s| s.rect)
                    .or_else(|| self.net_targets.rect_of(&NetHit::Field(f)))
            }),
            Screen::Setup if self.generation.open && self.shell.picker.typing => self
                .setup_targets
                .rect_of(&SetupHit::Generate(GenHit::Seed)),
            Screen::Setup if self.shell.picker.open && self.shell.picker.typing => self
                .setup_targets
                .stops
                .iter()
                .find(|s| s.main == SetupHit::SearchField)
                .map(|s| s.rect)
                .or_else(|| self.setup_targets.rect_of(&SetupHit::SearchField)),
            Screen::Room if self.net.as_ref().is_some_and(|n| n.typing) => {
                // The hit target can be clipped to just the top pixels of
                // the input. Reveal the bottom of the inline chat in that
                // case, just as when the keyboard hides the whole field.
                let vp = self.scroll_metrics.viewport;
                self.chat_field
                    .filter(|r| r.bottom() < vp.bottom())
                    .or_else(|| {
                        (self.scroll_metrics.max_scroll() > 0).then(|| {
                            Rect::new(
                                vp.x,
                                vp.y + self.scroll_metrics.content_h - self.screen_scroll - 44,
                                vp.w,
                                44,
                            )
                        })
                    })
            }
            _ => None,
        }
    }

    fn dismiss_typing(&mut self) {
        match self.shell.screen {
            Screen::Game => {
                let has_text = self
                    .net
                    .as_ref()
                    .is_some_and(|n| n.typing && !n.input.trim().is_empty());
                if has_text {
                    self.key(Key::Enter, true);
                    self.key(Key::Enter, false);
                } else if let Some(n) = self.net.as_mut() {
                    n.typing = false;
                }
            }
            Screen::Room => {
                let has_text = self
                    .net
                    .as_ref()
                    .is_some_and(|n| n.typing && !n.input.trim().is_empty());
                if has_text {
                    self.key(Key::Enter, true);
                    self.key(Key::Enter, false);
                }
                if let Some(n) = self.net.as_mut() {
                    n.typing = false;
                }
            }
            Screen::Setup if self.generation.open => self.generate_press(GenHit::Preview),
            Screen::Setup if self.shell.picker.open => {
                self.shell.picker.typing = false;
            }
            Screen::Multiplayer => {
                self.netform.focus = None;
            }
            Screen::Menu if self.mod_catalog_typing() => {
                self.dismiss_catalog_typing();
            }
            _ => {}
        }
        if !self.typing_text() {
            self.pending_typing_scroll = false;
        }
    }

    /// Reads the settings from `store` and keeps every later change there.
    /// A store with nothing readable leaves the defaults.
    pub fn attach_store(&mut self, store: Box<dyn Store>) {
        if let Some(text) = store.read() {
            self.settings = Settings::from_text(&text);
        }
        self.shell.picker.query = self.settings.maps.clone();
        self.store = Some(store);
        self.apply_settings();
        if !self.settings.relay.is_empty() {
            self.netform.relay = self.settings.relay.clone();
        }
    }

    /// Puts the settings to use (sound levels, the game's scroll speed) and
    /// keeps them in the store.
    fn settings_changed(&mut self) {
        self.apply_settings();
        if let Some(store) = self.store.as_ref()
            && let Err(e) = store.write(&self.settings.to_text())
        {
            log::warn!("settings not kept: {e}");
            self.settings_note = format!("Settings could not be kept: {e}");
        }
    }

    fn apply_settings(&mut self) {
        self.refit_display();
        let st = &self.settings;
        if let Some(a) = self.audio.as_mut() {
            let m = a.mixer_mut();
            m.set_volume(Settings::mixer_level(st.sound));
            m.set_voice_volume(Settings::mixer_level(st.voices));
            m.set_music_volume(Settings::mixer_level(st.music));
        }
        let scale = self.ui_scale();
        if !self.settings.captions {
            self.captions.clear();
        }
        if let Some(s) = self.session.as_mut() {
            s.scroll_index = self.settings.scroll_index;
            s.set_presentation(self.settings.enhanced_visuals, self.settings.sprite_filter);
            s.set_requested_vfx_quality(self.settings.vfx_quality);
            s.resize(self.size, scale);
        }
    }

    /// Hands `job` to the host's runner; the client is busy until it is
    /// done.
    pub fn begin_job(&mut self, job: Job) {
        self.mod_picker = Default::default();
        self.mod_ticket = match &job {
            Job::Mod { ticket, .. } => Some(ticket.clone()),
            Job::Import(request) => Some(request.ticket.clone()),
            _ => None,
        };
        self.remote_ticket = match &job {
            Job::FetchCatalog { ticket, .. } | Job::FetchRemoteMod { ticket, .. } => {
                Some(ticket.clone())
            }
            _ => None,
        };
        if !matches!(job, Job::Generate { .. }) {
            self.generation.cancel_pending();
        }
        self.busy = true;
        self.job = Some(job);
    }

    /// Mounts picked install files.
    pub fn mount(&mut self, files: Vec<PickedFile>) {
        self.status = "Mounting the install...".into();
        self.begin_job(Job::Mount(files));
    }

    /// A shared start only borrowed the local install. Finish its loading
    /// notice even if the original connection disappeared during the job.
    fn finish_room_start(&mut self) -> Option<std::sync::Weak<()>> {
        let room = self.room_start.take()?;
        if let Some(i) = &self.install {
            self.status = packages::ready(i, self.active_mod());
        }
        Some(room)
    }

    /// An unwinding loader lost its in-flight mount. Never reuse its
    /// menu entries with another file system. A new mount can retry.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn loader_failed(&mut self) {
        if self.match_job_failed() {
            return;
        }
        let was_busy = std::mem::take(&mut self.busy);
        if self.preparing_content() || self.finish_room_start().is_some() {
            self.net_loading = false;
            return self.content_error(
                "The room loader failed. Your local selection is unchanged.".into(),
            );
        }
        if self.remote_ticket.take().is_some() {
            self.remote_job_failed();
            return;
        }
        if self.mod_ticket.take().is_some() {
            if let Some(restored) = self.pending_restore_library.take() {
                self.pending_restore_warnings.clear();
                self.persist_on_mod_commit = false;
                self.library = restored;
                self.status = "Saved mods not applied: loader failed. Open Mods to adjust.".into();
                self.preserve_pending_mount_error();
                self.surface_persist_notice_on_status();
                self.dispatch_pending_startup();
                return;
            }
            self.mod_error("Mod change failed. The previous game is still available.".into());
            return;
        }
        // The worker can also finish after the player cancelled a room
        // download. A discarded private job cannot invalidate a mount.
        if self.generation_failed() || !was_busy {
            return;
        }
        self.mount_failed = true;
        self.status = "Loading failed. Pick the install again.".into();
        if self.vfs.is_none() {
            self.replace_package(None);
            self.install = None;
            *self.generation = Default::default();
            self.map_list = Default::default();
            self.blind_rules = None;
            self.previews = maps::Previews::default();
            self.palettes = None;
            self.net_loading = false;
            self.net_leave();
            self.shell.screen = Screen::Menu;
        }
    }

    /// The result of a job.
    pub fn done(&mut self, d: Done) {
        if let Done::Match(result) = d {
            self.match_done(*result);
            return;
        }
        if let Done::Mod { ticket, .. } | Done::Imported(Imported { ticket, .. }) = &d {
            if !self
                .mod_ticket
                .as_ref()
                .is_some_and(|t| Arc::ptr_eq(t, ticket))
            {
                return;
            }
            self.mod_ticket = None;
        }
        if let Done::CatalogFetched { ticket, .. } | Done::RemoteModFetched { ticket, .. } = &d {
            if !self
                .remote_ticket
                .as_ref()
                .is_some_and(|t| Arc::ptr_eq(t, ticket))
            {
                return;
            }
            self.remote_ticket = None;
        }
        // A folder result can change the grid, even putting Quit where
        // Settings was. Drop the gesture and its targets before redrawing.
        if self.shell.screen == Screen::Menu
            && matches!(d, Done::Prepared(..) | Done::Mounted(Err(_)))
        {
            self.reset_mod_controls();
        }
        // A generation completion can be stale. Let its ticket decide
        // whether it finishes the current job.
        if !matches!(d, Done::Generated(_)) {
            self.busy = false;
            self.mount_failed = matches!(d, Done::Mounted(Err(_)));
        }
        match d {
            Done::Match(_) => unreachable!(),
            Done::Imported(done) => self.imported(done),
            Done::CatalogFetched { result, .. } => self.catalog_fetched(result),
            Done::RemoteModFetched { result, .. } => self.remote_mod_fetched(result),
            Done::Mod {
                ticket,
                package,
                menu,
                ..
            } if self.preparing_content() => {
                self.prepared_content(ticket, package, menu);
            }
            Done::Mod {
                vfs, package, menu, ..
            } => {
                if self.lua_map.is_some()
                    && (package.as_ref().is_some_and(|set| {
                        !set.packages.iter().all(|p| p.is_local_cosmetic_only())
                    }) || self
                        .editor
                        .as_ref()
                        .is_some_and(|e| !e.draft.all_local_cosmetic_only())
                        || self
                            .pending_restore_library
                            .as_ref()
                            .is_some_and(|l| !l.all_local_cosmetic_only()))
                {
                    self.vfs = Some(vfs);
                    self.pending_restore_library = None;
                    self.pending_restore_warnings.clear();
                    self.persist_on_mod_commit = false;
                    self.mod_error(packages::LUA_MAP_COSMETIC_ONLY.into());
                    self.preserve_pending_mount_error();
                    self.surface_persist_notice_on_status();
                    self.dispatch_pending_startup();
                } else {
                    match menu {
                        Ok(i) => {
                            self.reset_mod_controls();
                            self.installed(vfs, *i, package)
                        }
                        Err(e) if self.editor.is_some() => {
                            self.persist_on_mod_commit = false;
                            self.mod_error(e);
                        }
                        Err(e) if self.pending_restore_library.is_some() => {
                            let restored = self.pending_restore_library.take().unwrap();
                            self.pending_restore_warnings.clear();
                            self.persist_on_mod_commit = false;
                            self.library = restored;
                            self.status = mod_package::diagnostic(&format!(
                                "Saved mods not applied: {e} Open Mods to adjust."
                            ));
                            self.preserve_pending_mount_error();
                            self.surface_persist_notice_on_status();
                            self.dispatch_pending_startup();
                        }
                        Err(e) => {
                            self.persist_on_mod_commit = false;
                            let action = if self.active_mod().is_some() {
                                "remove"
                            } else {
                                "load"
                            };
                            self.status =
                                format!("Could not {action} mod / {}", mod_package::diagnostic(&e));
                            self.preserve_pending_mount_error();
                            self.dispatch_pending_startup();
                        }
                    }
                }
            }
            Done::Generated(reply) => self.generated(reply),
            Done::Mounted(Ok(vfs)) => {
                self.status = "Reading the rules and maps...".into();
                self.busy = true;
                let base = if self.active_mod().is_some() {
                    Default::default()
                } else {
                    self.rule_files.clone()
                };
                self.job = Some(Job::Prepare(vfs, base));
            }
            Done::Mounted(Err(e)) => {
                crate::status::publish_mount(None);
                if self.install.is_some() {
                    self.pending_mount_error = Some(e.clone());
                }
                self.status = e;
                self.dispatch_pending_startup();
            }
            Done::Prepared(vfs, Ok(i)) => {
                let had_install = self.install.is_some();
                self.pending_mount_error = None;
                self.cancel_catalog_fetch();
                self.editor = None;
                self.clear_remote_review();
                self.pending_restore_library = None;
                self.pending_restore_warnings.clear();
                self.persist_on_mod_commit = false;
                if self.mod_store.is_some() {
                    self.mod_store_restored = false;
                }
                if had_install
                    && self.web_mod_store_attached
                    && self.startup_mod.is_none()
                    && self.allows_mod_store()
                {
                    self.mod_store_restored = false;
                    #[cfg(any(target_arch = "wasm32", test))]
                    {
                        self.pending_web_hydrated = None;
                        self.needs_web_mod_reload = true;
                    }
                }
                self.installed(vfs, *i, None)
            }
            Done::Prepared(vfs, Err(e)) => {
                crate::status::publish_mount(None);
                if self.install.is_none() {
                    self.vfs = Some(vfs);
                } else {
                    self.pending_mount_error = Some(e.clone());
                }
                self.status = e;
                self.dispatch_pending_startup();
            }
            Done::Started(vfs, r, voices) => {
                let net_start = std::mem::take(&mut self.net_loading);
                let pending_origin = self.pending_map_origin.take();
                self.loading_audio = None;
                let shared = self.finish_room_start();
                if let Some(lifetime) = &shared {
                    if lifetime.upgrade().is_none() {
                        return;
                    }
                } else {
                    self.vfs = Some(vfs);
                }
                match *r {
                    // The network game's link went while its map loaded
                    // (the multiplayer screen says so): no game.
                    Ok(_) if net_start && self.net.is_none() => {}
                    Ok(mut s) => {
                        if let Some((label, origin)) = pending_origin {
                            s.selected_map_label = Some(label);
                            s.selected_map_origin = Some(origin);
                        }
                        if net_start && let Err(why) = self.prepare_room_game(&mut s) {
                            return self.content_error(why);
                        }
                        if !net_start && let Err(e) = self.install_local_scripts(&mut s) {
                            self.status = e.to_string();
                            self.shell.start_failed();
                            return;
                        }
                        self.files.active = self.match_inputs(&s);
                        self.enter_game(s, voices, shared.is_some());
                    }
                    Err(e) => {
                        let e = if shared.is_some() || self.active_mod().is_some() {
                            mod_package::diagnostic(&e)
                        } else {
                            e
                        };
                        if shared.is_none() {
                            self.status = e.clone();
                        }
                        if shared.is_none()
                            && self.rule_files.is_empty()
                            && self.active_mod().is_none()
                        {
                            log::warn!("the game did not start: {e}");
                        }
                        // design: net (#512): a network game's load stays on the multiplayer screen also when its link went while the map loaded; the setup screen may have no skirmish to show
                        if net_start || self.net.is_some() {
                            self.net_leave();
                            self.net_error(format!("The game did not start: {e}"));
                            self.shell.screen = Screen::Multiplayer;
                        } else {
                            if !self.rule_files.is_empty() || self.active_mod().is_some() {
                                self.rules_error = self.shell.setup.as_ref().map(|s| (s.map, e));
                            }
                            self.shell.start_failed();
                        }
                    }
                }
            }
        }
    }

    /// Common adoption path for a new, resumed or recorded match. The
    /// previous game remains usable until this point.
    fn enter_game(&mut self, mut s: Session, voices: SoundBank, private: bool) {
        let ordinary_sources = self
            .campaign
            .pending_ordinary_programs
            .take()
            .map(|p| p.script_sources);
        if s.play.game.gameplay_script_count() != 0
            && s.play.script_sources.is_empty()
            && let Some(set) = self.match_package().filter(|m| m.packages.len() > 1)
        {
            s.play.script_sources =
                ordinary_sources.unwrap_or_else(|| set.launch_programs_ordinary().script_sources);
        }
        // spec: S-0015 State and ordering (the string table is read once, when the program starts; each game gets the install's copy)
        let base_strings = self.install.as_ref().and_then(|i| i.strings.as_ref());
        let mod_strings = s
            .presentation_strings
            .as_deref()
            .or_else(|| self.match_package().and_then(|m| m.strings.as_ref()));
        let resolved_strings = match (base_strings, mod_strings) {
            (Some(base), Some(ov)) => Some(base.with_overrides(ov)),
            (None, Some(ov)) => Some(super::strings::StringTable::from_overrides(ov)),
            (Some(base), None) if s.strings.is_none() => Some(base.clone()),
            _ => None,
        };
        if let Some(table) = resolved_strings {
            s.set_strings(Some(table));
        }
        if !private && self.rule_files.is_empty() && self.active_mod().is_none() {
            for p in &s.problems {
                log::info!("game load: {p}");
            }
        } else if !private && let Some(i) = &self.install {
            self.status = packages::ready(i, self.active_mod());
        }
        // spec: S-0103 claim 3 (the session's palettes, as this game started them, for its next game)
        self.palettes = Some(Box::new(s.loaded.palettes.clone()));
        s.resize(self.size, self.ui_scale());
        if s.play.status_font.is_some()
            && let Some(warning) = s.loaded.biome_warning().map(str::to_owned)
        {
            s.play.say(warning);
        }
        // spec: S-0214 claim 35 (e), S-0111 claim 20.
        // Restore the pointer on the current tooltip clock.
        s.clock_ms = self.clock;
        s.mods = self.mods;
        if let Some(p) = self.pointer {
            s.pointer_moved(p);
        }
        self.captions.clear();
        // A fresh atlas per game: the icons of the last one go.
        self.painter = Painter::with_side(self.atlas_side);
        s.art_mod = s
            .presentation_art_summary
            .clone()
            .or_else(|| self.match_package().and_then(ModSet::art_provider_summary));
        s.register_art(&mut self.painter);
        // spec: S-0202 claim 8 (the unsynchronised stream takes the game's seed)
        self.unsync = Rng::new(s.play.game.replay().setup.seed);
        self.pacer.reset();
        self.tick_wait = None;
        self.play_audio_ms = None;
        self.radar_key = None;
        self.cpu_radar_key = None;
        self.game_serial += 1;
        self.session = Some(s);
        self.apply_settings();
        self.net_started();
        self.start_audio(voices);
        // design: net (#506): a rejoin whose game sent fails once the map has loaded (`net_resume`) has gone back to the multiplayer screen with the reason; the game screen is for a game that is there
        if self.session.is_some() {
            self.shell.screen = Screen::Game;
        }
    }

    fn start_audio(&mut self, mut voices: SoundBank) {
        let Some(install) = self.install.as_ref() else {
            return;
        };
        let Some(s) = self.session.as_ref() else {
            return;
        };
        let w = &s.play.game.world;
        let q = w.rules().quirks;
        let mod_audio = s.presentation_audio.clone().or_else(|| {
            self.match_package()
                .and_then(|m| m.audio.as_ref())
                .cloned()
                .map(Arc::new)
        });
        let audio = self.audio.get_or_insert_with(Audio::platform);
        audio.set_quirks(q);
        let mut sounds = install
            .sounds
            .as_ref()
            .map(|d| {
                SoundCatalog::from_ini(d, q.default_sound_priority_ignored, q.full_volume_16383)
            })
            .unwrap_or_default();
        let mut speech = install
            .speech
            .as_ref()
            .map(SpeechCatalog::from_ini)
            .unwrap_or_default();
        let mut bank = install.bank.clone();
        if let Some(ma) = mod_audio.as_ref() {
            ma.apply_sounds(&mut sounds, &mut bank, q.full_volume_16383);
            ma.apply_speech(&mut speech, &mut voices);
        }
        audio.set_catalog(sounds);
        audio.set_speech(speech);
        audio.set_bank(bank);
        audio.set_voices(voices);
        audio.set_names(
            s.loaded
                .rule_sounds
                .as_deref()
                .or_else(|| self.net.as_deref().and_then(net::Net::room_sound_names))
                .unwrap_or(&install.names)
                .clone(),
        );
        // spec: S-0703 claim 2 (the side restriction is matched against the sides as built for this game, S-0004 claim 1)
        let sides: Vec<String> = s
            .loaded
            .import
            .outcome
            .sides
            .iter()
            .map(|r| r.name.iter().map(|&b| char::from(b)).collect())
            .collect();
        audio.set_music(super::mod_audio::build_music_player(
            install.music.as_ref(),
            install
                .music
                .as_ref()
                .map(|m| super::music_share::track_source(&m.files)),
            mod_audio.as_deref(),
            &sides,
        ));
        audio.set_sides(sides);
        // spec: S-0703 claim 11 (the map theme names the first track)
        audio.set_theme(s.loaded.theme.clone());
        audio.start(w, s.play.local);
        if let Some(m) = self.audio.as_ref().and_then(|a| a.music()) {
            install::music_warnings(&self.match_rules(), m.warnings());
        }
        self.apply_settings();
    }

    /// A game starts to load (S-0703 claim 11): the music playing in the
    /// menus stops at once and the loading track, if any, starts.
    pub(super) fn loading_music(&mut self) {
        let music = self.install.as_ref().and_then(|i| i.music.as_ref());
        let mod_audio = self.loading_audio.clone().or_else(|| {
            self.match_package()
                .and_then(|m| m.audio.as_ref())
                .cloned()
                .map(Arc::new)
        });
        #[cfg(not(target_arch = "wasm32"))]
        let base_source = music.map(|m| super::native_jobs::loading_source(&m.files));
        #[cfg(target_arch = "wasm32")]
        let base_source = music.map(|m| super::music_share::track_source(&m.files));
        let Some(player) =
            super::mod_audio::build_music_player(music, base_source, mod_audio.as_deref(), &[])
        else {
            if let Some(a) = self.audio.as_mut() {
                a.stop_music();
            }
            return;
        };
        let audio = self.audio.get_or_insert_with(Audio::platform);
        audio.set_music(Some(player));
        audio.loading_music();
        self.apply_settings();
    }

    /// Returning to the main menu from a game or end screen (S-0703 claims 12
    /// and 13): drop any match-scoped (foreign room or recording) audio buffers
    /// and rebuild the menu music player against only the base install and the
    /// local active mod, then start the menu track if any.
    fn main_menu_music(&mut self) {
        if self.audio.is_none() {
            return;
        }
        let bank = self
            .install
            .as_ref()
            .map(|i| i.bank.clone())
            .unwrap_or_default();
        let music = self.install.as_ref().and_then(|i| i.music.as_ref());
        let base_source = music.map(|m| super::music_share::track_source(&m.files));
        let mod_audio = self.active_mod().and_then(|m| m.audio.as_ref());
        let player = super::mod_audio::build_music_player(music, base_source, mod_audio, &[]);
        if let Some(a) = self.audio.as_mut() {
            a.set_bank(bank);
            a.set_voices(SoundBank::default());
            match player {
                Some(player) => {
                    a.set_music(Some(player));
                    a.main_menu_music();
                }
                None => {
                    a.stop_music();
                    a.set_music(None);
                }
            }
        }
    }

    /// The music for the screen shown, off the game's own frames (S-0703
    /// claims 11 to 13): the end screen's score track and the menus' track
    /// are fed to the output, our settings screen opened from a game counts
    /// as the options menu (the music plays on, sound stands still), and
    /// music left over from a game is stopped on a screen it does not belong
    /// to.
    fn screen_music(&mut self, now_ms: i64) {
        if self.shell.screen == Screen::Settings && self.settings_from_game {
            // spec: S-0703 claim 13 and S-0701 claim 30 (our engine's own settings screen opened from a game counts as the options menu: the music plays on with music-only passes, sound stands still, and lost focus stops both; runs even without a music database so sound playback still transitions stands)
            // design: a network game's settings screen does not stand still for lost focus, as its game does not (S-0201 claim 16)
            let stand = self.desired_game_stand();
            if let (Some(stand), Some(a)) = (stand, self.audio.as_mut()) {
                a.frame_in(now_ms, stand, &mut self.unsync);
            }
            return;
        }
        let Some(a) = self.audio.as_mut() else {
            return;
        };
        if self.shell.screen == Screen::Game && self.session.is_some() {
            return;
        }
        // spec: S-0703 claims 11 to 13, #631 R6 P1.2. Off-game tracks and
        // campaign cues are timed by the output. A permanently silent output
        // can never finish either, so stop both to avoid an idle spin loop.
        if matches!(a.state(), OutputState::Silent(_)) {
            a.stop_cue();
            if let Some(phase) = a.music().map(Music::phase) {
                if self.shell.screen == Screen::Game && self.busy && phase == MusicPhase::Loading {
                    // The in-flight job owns this screen. Its completion will
                    // replace the player and drop the reader without polling.
                    return;
                }
                a.stop_music();
                if phase == MusicPhase::Loading {
                    // Drop an unpolled loading receiver and release its worker.
                    a.set_music(None);
                }
            }
            return;
        }
        let Some(phase) = a.music().map(Music::phase) else {
            // Free Pack / music-less install (#631 R6 P1.2): still pump active
            // briefing/result cues to the output.
            if a.mixer().has_cue() {
                a.menu_frame();
            }
            return;
        };
        // A browser waiting for a gesture can still play it later.
        let leftover = !matches!(self.shell.screen, Screen::Game | Screen::End(_))
            && !matches!(phase, MusicPhase::Menu | MusicPhase::Off);
        if leftover {
            a.stop_music();
            if phase == MusicPhase::Loading {
                // Drop an unpolled loading receiver and release its worker.
                a.set_music(None);
            }
            if a.mixer().has_cue() {
                a.menu_frame();
            }
            return;
        }
        a.menu_frame();
    }

    /// A user gesture happened: the browser lets sound start now.
    pub fn gesture(&mut self) {
        if let Some(a) = self.audio.as_mut() {
            a.resume();
        }
    }

    fn event(&mut self, e: Option<Event>) {
        match e {
            Some(Event::StartGame(lobby)) => self.start_game(lobby),
            Some(Event::PickInstall) => self.pick_install = true,
            Some(Event::Quit) => self.quit = true,
            None => {}
        }
    }

    /// Resolve the setup list's index identically for play and author diagnostics.
    fn map_source(&self, map: usize) -> Option<MapSource> {
        let install = self.install.as_ref()?;
        if map >= install.maps.len() {
            self.generation
                .local(map - install.maps.len())
                .map(|m| MapSource::Generated(m.bytes.clone()))
        } else {
            install
                .maps
                .get(map)
                .map(|(listing, _)| listing.file.into())
        }
    }

    /// Committed client-only cosmetic packages from `self.active_mod()` ONLY
    /// (never scanning unapplied or failed-restore rows in `self.library`).
    pub(super) fn committed_local_cosmetics(&self) -> Vec<Arc<mod_package::ModPackage>> {
        self.active_mod()
            .map(ModSet::local_cosmetics)
            .unwrap_or_default()
    }

    /// Build layered presentation-only cosmetics for a match start without
    /// mutating authoritative shared packages or failing the required match.
    pub(super) fn build_presentation_content(
        &self,
        shared: Option<&ModSet>,
        selected_biome: Option<glasnost_mapgen::BiomeSlug>,
        map_label: Option<String>,
        decline_ambiguous_biome: bool,
    ) -> mod_package::PresentationContent {
        let local_cosmetics = if self.check_mode {
            Vec::new()
        } else {
            self.committed_local_cosmetics()
        };
        let target = self.generation.pack;
        let (mut presentation, warnings) = mod_package::layer_presentation_content(
            shared,
            &local_cosmetics,
            target,
            self.settings.vfx_quality,
            self.check_mode,
        );
        for w in warnings {
            log::warn!("presentation cosmetic: {w}");
        }
        presentation.selected_biome = selected_biome;
        presentation.map_label = map_label;
        presentation.decline_ambiguous_biome = decline_ambiguous_biome;
        presentation
    }

    fn start_game(&mut self, lobby: Lobby) {
        if let Err(why) =
            super::recording::validate_options(self.active_mod(), &lobby.mod_options, None, false)
        {
            self.status = why;
            self.shell.start_failed();
            return;
        }
        let (Some(install), Some(file)) = (self.install.as_ref(), self.map_source(lobby.map))
        else {
            self.shell.start_failed();
            return;
        };
        if lobby.map == install.maps.len() + self.active_mod().map_or(0, |p| p.maps.len())
            && self
                .generation
                .selected
                .as_ref()
                .is_none_or(|p| p.options != lobby.mod_options)
        {
            self.status = "Options changed. Generate a new map.".into();
            self.shell.start_failed();
            return;
        }
        let (selected_label, selected_origin, selected_biome) = if lobby.map < install.maps.len() {
            (
                super::recording::map_label(install.maps[lobby.map].1.label.clone()),
                super::session::MapOrigin::Installed { row: lobby.map },
                None,
            )
        } else {
            let offset = lobby.map - install.maps.len();
            if let Some(m) = self.generation.local(offset) {
                let origin = if offset == self.generation.maps.len() {
                    super::session::MapOrigin::Generated
                } else {
                    super::session::MapOrigin::Packaged { index: offset }
                };
                (
                    super::recording::map_label(m.entry.label.clone()),
                    origin,
                    m.biome.clone(),
                )
            } else {
                (
                    "Skirmish".into(),
                    super::session::MapOrigin::Generated,
                    None,
                )
            }
        };
        let shared_owned = if self.check_mode {
            self.package.clone()
        } else {
            self.active_mod()
                .and_then(|m| m.compose_shared().ok().flatten())
        };
        let mut presentation = self.build_presentation_content(
            shared_owned.as_deref(),
            selected_biome,
            Some(selected_label.clone()),
            false,
        );
        if selected_origin == super::session::MapOrigin::Generated
            && let Some(selected) = &self.generation.selected
            && let Some(binding) = &selected.generator_binding
            && let Some(tilesets) = &mut presentation.tilesets
        {
            Arc::make_mut(tilesets).selected_generator = Some(binding.clone());
        }
        let offered = install.setup.countries.clone();
        let speech = install
            .speech
            .as_ref()
            .map(SpeechCatalog::from_ini)
            .unwrap_or_default();
        let cursor = install.cursor_palette.clone();
        let Some(vfs) = self.vfs.take() else {
            self.shell.start_failed();
            return;
        };
        self.clear_active_mission();
        self.campaign.pending_ordinary_programs = shared_owned
            .as_deref()
            .map(ModSet::launch_programs_ordinary);
        self.loading_audio = presentation.audio.clone();
        self.pending_map_origin = Some((selected_label, selected_origin));
        self.session = None;
        self.files = records::Files::default();
        self.rules_error = None;
        self.status = "Loading the map...".into();
        self.busy = true;
        self.job = Some(Job::Start {
            vfs,
            rule_files: self.rule_files.clone(),
            package_art: presentation.art.clone(),
            presentation,
            file,
            lobby,
            offered,
            seed: self.next_seed,
            speech,
            local: None,
            cursor,
            palettes: self.palettes.clone(),
            colour_blind: self.settings.colour_blind,
            xbrz_upscale: self.loads_xbrz(),
            watch: false,
        });
        self.loading_music();
    }

    /// Whether a game loaded now takes the xBRZ 2x art: the setting asks for
    /// it and the battlefield can be drawn above 1x, where its detail shows.
    /// At 1x it would only cost memory and drop every second pixel.
    pub(super) fn loads_xbrz(&self) -> bool {
        self.settings.sprite_filter == crate::settings::SpriteFilter::Xbrz
            && !self.cpu_map
            && self.display().factor > 1
    }

    /// The window as the host gave it, with the display factor in use; one
    /// view pixel per screen pixel for a client sized only through
    /// [`Client::resize`].
    pub fn display(&self) -> Display {
        self.window.unwrap_or_else(|| Display::one(self.size))
    }

    /// The host's window: `physical` its drawable size in device pixels,
    /// `host_scale` its scale factor (the browser's `devicePixelRatio`).
    /// The view becomes the window divided by the display factor the
    /// display-scale setting picks (`super::display`); the window layer
    /// calls it at the start, on every resize and on every change of the
    /// scale factor (design: readable text and display scale (lead's
    /// request 2026-11-10)).
    pub fn set_window(&mut self, physical: (i32, i32), host_scale: f64) {
        let d = Display::new(physical, host_scale, self.settings.display_scale);
        self.window = Some(d);
        self.fixed_display = false;
        self.resize_view(d.view());
    }

    /// Sets an exact display geometry and scale factor (used by the offscreen
    /// benchmark so explicit factors such as 4x are not capped by desktop Auto
    /// rules).
    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub(super) fn set_display(&mut self, display: Display) {
        self.window = Some(display);
        self.fixed_display = true;
        self.resize_view(display.view());
    }

    /// Sets an exact pixel size for tests, local snapshots and the benchmark.
    /// Both automatic scales stay at 1×. Use [`Client::set_window`] for
    /// the window's display and interface fitting.
    pub fn resize(&mut self, size: (i32, i32)) {
        self.window = None;
        self.fixed_display = false;
        self.resize_view(size);
    }

    /// Picks the display factor again after the setting changed.
    fn refit_display(&mut self) {
        if self.fixed_display {
            return;
        }
        if let Some(d) = self.window {
            let n = Display::new(d.physical, d.host_scale, self.settings.display_scale);
            if n != d {
                self.window = Some(n);
                self.resize_view(n.view());
            }
        }
    }

    fn uses_setup_scroll(&self) -> bool {
        self.options_open
            || self.shell.screen == Screen::Room
            || (self.shell.screen == Screen::Setup && !self.shell.picker.open)
    }

    fn invalidate_list_layout(&mut self) {
        if self.uses_setup_scroll() {
            // A resize can move a visible choice behind the footer. Keep
            // the cursor, but wait for fresh geometry before navigating.
            self.setup_targets = Default::default();
            self.chat_field = None;
        }
        if self.cameo_press.is_some()
            || self.uses_setup_scroll()
            || self.shell.screen == Screen::Menu
            || self.shell.screen == Screen::Campaigns
            || self.sharing_dialog_open()
        {
            self.cancel_game_gesture();
        }
        if self.shell.screen == Screen::Campaigns {
            self.campaign_reset_controls();
        }
        if self.shell.screen == Screen::Menu {
            self.menu_targets = Default::default();
            if let Some(editor) = &mut self.editor {
                editor.reveal = self.menu_focus.shown
                    && matches!(self.menu_focus.at, Some(MenuHit::Manage(a)) if a.in_list());
            }
        } else if self.sharing_dialog_open() {
            self.net_targets = Default::default();
        }
    }

    fn resize_view(&mut self, size: (i32, i32)) {
        if self.size != size {
            self.files.reset_controls();
        }
        let size = (size.0.max(64), size.1.max(64));
        let resized = self.size != size;
        if resized {
            self.invalidate_list_layout();
        }
        self.size = size;
        if resized && self.picker_scrolls() {
            // A rotation can change both row height and visible row count.
            self.reset_scroll();
            self.reveal_picker_selection();
        }
        self.check_keyboard_gesture();
        let scale = self.ui_scale();
        if let Some(s) = self.session.as_mut() {
            s.resize(self.size, scale);
        }
    }

    /// The modifiers held changed.
    pub fn modifiers(&mut self, m: Modifiers) {
        self.mods = m;
        if let Some(s) = self.session.as_mut() {
            s.mods = m;
        }
    }

    /// Whether the game draws its own battlefield cursor this frame, so the
    /// window hides the system pointer (S-0214 claims 21 and 22).
    pub fn draws_cursor(&self) -> bool {
        self.shell.screen == Screen::Game && self.session.as_ref().is_some_and(|s| s.draws_cursor())
    }

    /// The pointer moved to screen pixel `p`, which lies outside the window
    /// when the host reports the pointer there while a button is held
    /// (S-0214 claim 34): the game reads it as it is, and the screens
    /// outside the game read it limited to the window.
    pub fn pointer_moved(&mut self, p: Point) {
        self.pointer = Some(super::band::limited(p, self.size));
        if self.file_move(p) {
            if let Some(s) = &mut self.session {
                s.pointer_left();
            }
            return;
        }
        if let Some(s) = self.session.as_mut() {
            s.pointer_moved(p);
        }
    }

    /// The pointer left the window.
    pub fn pointer_left(&mut self) {
        self.pointer = None;
        if let Some(s) = self.session.as_mut() {
            s.pointer_left();
        }
    }

    /// The middle button went down or up (S-0111 claim 20: it only hides
    /// the name tip).
    pub fn middle_button(&mut self, p: Point) {
        if self.game_input_blocked() {
            return;
        }
        let p = super::band::limited(p, self.size);
        self.pointer = Some(p);
        if self.shell.screen == Screen::Game
            && let Some(s) = self.session.as_mut()
        {
            s.middle_button(p);
        }
    }

    /// Resets the compact screen vertical scroll state.
    pub(super) fn reset_scroll(&mut self) {
        self.screen_scroll = 0;
        self.scroll_metrics = ScrollMetrics::default();
        self.fling = None;
    }

    /// Updates compact screen scroll bounds and clamps the offset.
    pub(super) fn update_scroll_metrics(&mut self, metrics: ScrollMetrics) {
        self.scroll_metrics = metrics;
        self.screen_scroll = metrics.clamp(self.screen_scroll);
    }

    /// Scrolls the current compact menu screen by `dy` logical pixels.
    pub(super) fn scroll_screen(&mut self, dy: i32) {
        if self.scroll_metrics.max_scroll() > 0 {
            let before = self.screen_scroll;
            self.screen_scroll = self
                .scroll_metrics
                .clamp(self.screen_scroll.saturating_add(dy));
            if self.screen_scroll != before {
                // Input can arrive before the next frame. Invalidate the
                // moving targets now, keeping the focus order for Tab.
                if self.uses_setup_scroll() {
                    let saved = self.resumed_game().is_some();
                    self.chat_field = None;
                    self.setup_targets
                        .list
                        .retain(|(_, hit)| Self::pinned_setup_hit(*hit, saved));
                    // Repeated Tab events use the new logical coordinates
                    // even before the next frame rebuilds pointer targets.
                    for stop in &mut self.setup_targets.stops {
                        if !Self::pinned_setup_hit(stop.main, saved) {
                            stop.rect.y += before - self.screen_scroll;
                        }
                    }
                } else if self.remote_review.is_some() {
                    self.menu_targets.list.clear();
                } else if self.editor.is_some() {
                    self.menu_targets.list.retain(
                        |(_, hit)| !matches!(hit, MenuHit::Manage(action) if action.in_list()),
                    );
                } else if self.sharing_dialog_open() {
                    self.net_targets.list.clear();
                    // This dialog scrolls as a unit, including its actions.
                    for stop in &mut self.net_targets.stops {
                        stop.rect.y += before - self.screen_scroll;
                    }
                } else if self.shell.screen == Screen::Multiplayer {
                    self.net_targets
                        .list
                        .retain(|(_, hit)| *hit == NetHit::Back);
                }
            }
        }
    }

    fn advance_fling(&mut self, now_ms: i64) {
        let Some(mut fling) = self.fling else {
            return;
        };
        let elapsed = now_ms.saturating_sub(fling.last_ms);
        if elapsed <= 0 {
            return;
        }
        let dt = elapsed.min(64) as f32 / 1000.0;
        let step = (fling.velocity * dt).round() as i32;
        let (position, max) = if self.shell.screen == Screen::Game {
            let Some(s) = self
                .session
                .as_mut()
                .filter(|s| s.play.watching() && !s.paused && !s.choice_modal_open())
            else {
                self.fling = None;
                return;
            };
            s.scroll_watch(step);
            (s.watch_scroll, s.watch_scroll_metrics.max_scroll())
        } else if self.shell.screen == Screen::Campaigns {
            let on_list = self.pointer.is_some_and(|p| {
                let ui = self.ui_scale().to_ui(p);
                self.campaign.metrics.list.max_scroll() > 0
                    && self.campaign.metrics.list.viewport.contains(ui)
            });
            self.campaign_scroll(step);
            if on_list {
                (
                    self.campaign.ui.list_scroll,
                    self.campaign.metrics.list.max_scroll(),
                )
            } else {
                (
                    self.campaign.ui.intel_scroll,
                    self.campaign.metrics.intel.max_scroll(),
                )
            }
        } else if self.picker_scrolls() && glasnost_ui::geom::is_compact(self.ui_size()) {
            self.scroll_picker_px(step);
            (
                self.shell.picker.scroll_px,
                self.scroll_metrics.max_scroll(),
            )
        } else {
            self.scroll_screen(step);
            (self.screen_scroll, self.scroll_metrics.max_scroll())
        };
        fling.velocity *= 0.88_f32.powf(dt * 60.0);
        fling.last_ms = now_ms;
        let can_scroll = if fling.velocity > 0.0 {
            position < max
        } else {
            position > 0
        };
        self.fling = (max > 0 && can_scroll && fling.velocity.abs() >= 15.0).then_some(fling);
    }

    /// Adjusts `screen_scroll` so that a focused control rect is visible inside
    /// the compact scroll viewport.
    pub(super) fn scroll_focus_into_view(&mut self, rect: Option<Rect>) {
        if self.scroll_metrics.max_scroll() == 0 {
            return;
        }
        let Some(r) = rect else {
            return;
        };
        let vp = self.scroll_metrics.viewport;
        // A margin must not push the opposite edge out of view. If the
        // control fills the viewport, anchor its top on every activation.
        let margin = (vp.h - r.h).clamp(0, 8);
        if r.y < vp.y || r.h >= vp.h {
            self.scroll_screen(r.y - vp.y - margin);
        } else if r.bottom() > vp.bottom() {
            self.scroll_screen(r.bottom() - vp.bottom() + margin);
        }
    }

    /// A mouse-wheel event with the sign of its vertical delta (S-0411
    /// claim 18).
    pub fn wheel(&mut self, delta: i32) {
        if self.game_input_blocked() || self.file_scroll(-delta.signum() * 36) {
            return;
        }
        if self.picker_scrolls() {
            self.picker_wheel(delta);
        } else if self.shell.screen == Screen::Game
            && let Some(s) = self.session.as_mut()
        {
            if s.play.watching()
                && self
                    .pointer
                    .is_some_and(|p| s.watch_scroll_viewport_contains(p))
            {
                s.scroll_watch(-delta.signum() * 36);
                return;
            }
            if s.play.watching() && self.mods != Modifiers::default() {
                return;
            }
            s.wheel(delta);
            self.check_cameo_press();
        } else if self.shell.screen == Screen::Campaigns && delta != 0 {
            self.campaign_scroll(-delta.signum() * 36);
        } else if self.scroll_metrics.max_scroll() > 0 && delta != 0 {
            self.scroll_screen(-delta.signum() * 36);
        }
    }

    /// A host wheel event. A line delta (a browser's wheel notch included,
    /// [`WheelDelta::from_pixels`]), and any delta with touchpad scrolling
    /// off, is one [`Client::wheel`] step with the sign of its vertical
    /// delta (S-0411 claim 18); a pixel delta with the setting on is
    /// [`Client::pixel_wheel`].
    pub fn wheel_event(&mut self, d: WheelDelta) {
        match d {
            // design: touch and touchpad scrolling (lead's request 2026-11-10): only a pixel delta with the setting on swipes
            WheelDelta::Pixels(x, y) if self.settings.touchpad_scroll => self.pixel_wheel((x, y)),
            WheelDelta::Lines(y) | WheelDelta::Pixels(_, y) => {
                // Host input only: the wheel's direction (S-0411 claim 18).
                if y != 0.0 {
                    self.wheel(if y > 0.0 { 1 } else { -1 });
                }
            }
        }
    }

    /// A wheel event with a pixel delta (a touchpad swipe), `d` the
    /// content's movement in screen pixels (positive right and down), with
    /// touchpad scrolling on. Over the battlefield view it pans
    /// the view with the content; elsewhere it steps the icon strip one row
    /// per row height gathered (design: touch and touchpad scrolling
    /// (lead's request 2026-11-10)). [`Client::wheel_event`] sends it only
    /// with the setting on.
    pub fn pixel_wheel(&mut self, d: (f64, f64)) {
        if self.game_input_blocked() {
            return;
        }
        let (dx, dy) = self.wheel_carry.take(d);
        if self.file_scroll(-dy) {
            return;
        }
        if self.picker_scrolls() {
            let rows = self.wheel_strip.add(dy, self.picker_pitch());
            self.picker_rows(rows);
            return;
        }
        if self.shell.screen != Screen::Game {
            if self.shell.screen == Screen::Campaigns {
                if dy != 0 {
                    self.campaign_scroll(-dy * 100 / self.ui_scale().percent.max(1));
                }
            } else if self.scroll_metrics.max_scroll() > 0 && dy != 0 {
                self.scroll_screen(-dy * 100 / self.ui_scale().percent.max(1));
            }
            return;
        }
        let Some(s) = self.session.as_mut() else {
            return;
        };
        if s.paused || s.choice_modal_open() {
            return;
        }
        if self.pointer.is_some_and(|p| s.on_map(p)) {
            // design: touch and touchpad scrolling (lead's request 2026-11-10): the content follows the fingers, so the centre moves against the delta
            s.pan((dx.saturating_neg(), dy.saturating_neg()));
        } else if !s.play.watching() {
            let rows = self.wheel_strip.add(dy, s.strip_pitch());
            self.wheel_rows(rows);
        }
    }

    /// Steps the icon strip `rows` rows, one S-0411 claim 18 wheel step
    /// each, signed as the wheel's delta.
    fn wheel_rows(&mut self, rows: i32) {
        for _ in 0..rows.unsigned_abs() {
            self.wheel(rows.signum());
        }
    }

    /// Whether the window drops mouse events at host time `now_ms`: while a
    /// finger is down and shortly after a touch ([`touch::MOUSE_QUIET_MS`]),
    /// so a system that also makes mouse events of the touches does not
    /// click twice. Only seen touches start it; the setting does not.
    pub fn mouse_quiet(&self, now_ms: i64) -> bool {
        self.touches.mouse_quiet(now_ms)
    }

    fn clear_cameo_press(&mut self) {
        if self.cameo_press.take().is_some()
            && let Some(s) = self.session.as_mut()
        {
            s.set_hold_progress(None);
        }
    }

    /// Check at the time of a strip change too. Switching away and back
    /// before the next update must not revive the original touch.
    fn check_cameo_press(&mut self) {
        let Some(press) = self.cameo_press else {
            return;
        };
        if !self.focused
            || self.shell.screen != Screen::Game
            || self
                .session
                .as_ref()
                .and_then(|s| s.cameo_entry_at(press.start))
                != Some(press.target)
        {
            self.touches.discard_gesture();
            self.clear_cameo_press();
        }
    }

    /// A frame and a release without an intervening frame use the same
    /// target check and the same threshold. A fired or invalidated press
    /// consumes the recogniser's tap too.
    fn advance_cameo_press(&mut self, now_ms: i64, mods: Modifiers) {
        const HOLD_MS: i64 = 450;
        self.check_cameo_press();
        let Some(press) = self.cameo_press else {
            return;
        };
        let Some(since) = press.hold_since else {
            return;
        };
        let (_, idx, entry) = press.target;
        if let Some(s) = self.session.as_mut()
            && let Some((on_hold, ready, true)) = s.cameo_entry_hold_state(entry)
        {
            let elapsed = now_ms.saturating_sub(since).max(0);
            if elapsed < HOLD_MS {
                let pct = (elapsed * 100 / HOLD_MS) as u8;
                s.set_hold_progress(Some((idx, pct)));
                return;
            }
            s.pointer_moved(press.start);
            s.pointer_down(Button::Right, press.start);
            let _ = s.pointer_up(Button::Right, press.start, mods);
            s.pointer_left();
            let toast = if on_hold || ready {
                "Cancelled"
            } else {
                "On hold"
            };
            self.hold_toast = Some((toast.to_owned(), now_ms + 950));
            self.haptic_pulse = true;
        }
        self.touches.discard_gesture();
        self.clear_cameo_press();
    }

    /// A touch screen's event for contact `id` at screen pixel `p` at host
    /// time `now_ms` (design: touch and touchpad scrolling (lead's request
    /// 2026-11-10)), whatever the touchpad setting. A drag on the
    /// battlefield pans the view with the finger, one on the sidebar steps
    /// the icon strip; a tap is a left click and a two-finger tap a right
    /// click, delivered as the mouse's are, on every screen. A touch never
    /// leaves the pointer anywhere, so no edge scrolling starts from it.
    pub fn touch(&mut self, phase: touch::Phase, id: u64, p: Point, now_ms: i64, mods: Modifiers) {
        if self.game_input_blocked() {
            // spec: S-0201 claim 16. Suppress any emulated mouse events
            // without starting a contact that might never get a release.
            self.touches.keep_mouse_quiet(now_ms);
            return;
        }
        if self.file_touch(phase, id, p, now_ms) {
            return;
        }
        self.check_keyboard_gesture();
        let first = phase == touch::Phase::Start && self.touches.starts_gesture(id);
        // The host cancels one contact at a time. Spoil the gesture and
        // release just that ID. A recogniser Cancel would forget every finger.
        let contact_phase = if phase == touch::Phase::Cancel {
            self.touches.discard_gesture();
            if let Some(s) = &mut self.session {
                s.cancel_action();
            }
            touch::Phase::End
        } else {
            phase
        };
        // Direct drags and rejected slots consume the action, but the
        // recogniser still owns the physical contacts until they lift.
        let captured = |touches: &mut Touches| {
            touches.event(contact_phase, id, p, now_ms, touch::Region::Other, 1);
            touches.discard_gesture();
        };
        let mut lifted = None;
        if phase == touch::Phase::Start {
            self.gesture();
            self.touch_seen = true;
            // Any new touch immediately stops an ongoing fling inertia scroll.
            self.fling = None;
            if let Some(s) = self.session.as_mut() {
                s.set_touch_ui(true);
            }
            // A floating key covers even a live build icon or a direct
            // drag target. A second finger spoils the tap on either side.
            let on_key = self.keyboard_button(p).is_some();
            // A reused capture ID also retires its old drag before we
            // decide what the new contact owns.
            if on_key
                || self.touch_radar_id == Some(id)
                || self.touch_box_id == Some(id)
                || self
                    .two_finger_pan
                    .is_some_and(|pan| pan.a.0 == id || pan.b.0 == id)
            {
                self.cancel_game_gesture();
            } else if self
                .touch_start
                .as_ref()
                .is_some_and(|(_, origin)| self.keyboard_button(origin.at).is_some())
            {
                self.touches.discard_gesture();
            }
            if first {
                self.touch_start = Some((id, self.press_origin(p, true)));
            }
            if on_key {
                self.touches
                    .event(contact_phase, id, p, now_ms, touch::Region::Other, 1);
                if !first {
                    self.touches.discard_gesture();
                }
                return;
            }
        } else if let Some((owner, origin)) = self.touch_start.clone() {
            if id == owner && contact_phase == touch::Phase::End {
                lifted = Some(origin.clone());
                self.touch_start = None;
            }
            if let Some(button) = self.keyboard_button(origin.at) {
                if id == owner && self.keyboard_button(p) != Some(button) {
                    self.touches.discard_gesture();
                }
                let gesture =
                    self.touches
                        .event(contact_phase, id, p, now_ms, touch::Region::Other, 1);
                if let Some(Gesture::Click(Button::Left, _)) = gesture {
                    self.activate_keyboard(button);
                    self.pointer_left();
                }
                return;
            }
        }
        // Active two-finger pan while box-select remains armed.
        if let Some(mut tfp) = self.two_finger_pan {
            captured(&mut self.touches);
            match phase {
                touch::Phase::Move => {
                    if id == tfp.a.0 {
                        tfp.a.1 = p;
                    } else if id == tfp.b.0 {
                        tfp.b.1 = p;
                    } else {
                        return;
                    }
                    let mid = Point::new(
                        ((i64::from(tfp.a.1.x) + i64::from(tfp.b.1.x)) / 2) as i32,
                        ((i64::from(tfp.a.1.y) + i64::from(tfp.b.1.y)) / 2) as i32,
                    );
                    let d = (mid.x - tfp.last_mid.x, mid.y - tfp.last_mid.y);
                    tfp.last_mid = mid;
                    self.two_finger_pan = Some(tfp);
                    if d != (0, 0)
                        && let Some(s) = self.session.as_mut()
                    {
                        s.pan((d.0.saturating_neg(), d.1.saturating_neg()));
                    }
                }
                touch::Phase::End | touch::Phase::Cancel if id == tfp.a.0 || id == tfp.b.0 => {
                    self.two_finger_pan = None;
                }
                _ => {}
            }
            return;
        }
        // Active direct touch radar drag (keeps camera tracking the finger over the radar).
        if let Some(rid) = self.touch_radar_id {
            captured(&mut self.touches);
            if id == rid {
                match phase {
                    touch::Phase::Move => {
                        if let Some(s) = self.session.as_mut() {
                            s.pointer_moved(p);
                        }
                    }
                    touch::Phase::End => {
                        self.touch_radar_id = None;
                        if let Some(s) = self.session.as_mut() {
                            let e = s.pointer_up(Button::Left, p, mods);
                            s.pointer_left();
                            self.session_event(e);
                        }
                    }
                    touch::Phase::Cancel => self.cancel_game_gesture(),
                    touch::Phase::Start => {}
                }
            }
            return;
        }
        // Active one-finger touch box-select drag (a second finger switches
        // seamlessly into two-finger map pan without disarming Select mode).
        if let Some(bid) = self.touch_box_id {
            captured(&mut self.touches);
            if id != bid && phase == touch::Phase::Start {
                self.touch_box_id = None;
                if let Some(s) = self.session.as_mut() {
                    s.abandon_press();
                    s.pointer_left();
                }
                let mid = Point::new(
                    ((i64::from(self.touch_box_pos.x) + i64::from(p.x)) / 2) as i32,
                    ((i64::from(self.touch_box_pos.y) + i64::from(p.y)) / 2) as i32,
                );
                self.two_finger_pan = Some(TwoFingerPan {
                    a: (bid, self.touch_box_pos),
                    b: (id, p),
                    last_mid: mid,
                });
                return;
            }
            if id == bid {
                match phase {
                    touch::Phase::Move => {
                        self.touch_box_pos = p;
                        if let Some(s) = self.session.as_mut() {
                            s.pointer_moved(p);
                        }
                    }
                    touch::Phase::End => {
                        self.touch_box_id = None;
                        if let Some(s) = self.session.as_mut() {
                            let e = s.pointer_up(Button::Left, p, mods);
                            s.disarm_box_select();
                            s.pointer_left();
                            self.session_event(e);
                        }
                    }
                    touch::Phase::Cancel => self.cancel_game_gesture(),
                    touch::Phase::Start => {}
                }
            }
            return;
        }
        // A cameo press belongs to one contact. A repeated start after a
        // missed release, another finger or a cancellation ends it.
        if let Some(press) = self.cameo_press
            && (press.id == id || matches!(phase, touch::Phase::Start | touch::Phase::Cancel))
        {
            match phase {
                touch::Phase::Move | touch::Phase::End => {
                    let dx = i128::from(p.x) - i128::from(press.start.x);
                    let dy = i128::from(p.y) - i128::from(press.start.y);
                    let slop = i128::from(touch::SLOP);
                    if dx * dx + dy * dy > slop * slop {
                        self.clear_cameo_press();
                    } else if phase == touch::Phase::End {
                        self.advance_cameo_press(now_ms, mods);
                        self.clear_cameo_press();
                    }
                }
                touch::Phase::Start | touch::Phase::Cancel => self.clear_cameo_press(),
            }
        }
        if first
            && self.shell.screen == Screen::Game
            && let Some(s) = self.session.as_mut()
        {
            if s.choice_modal_open() && !s.paused {
                s.clear_watch_touch();
            } else if s.play.watching() {
                s.start_watch_touch(p, mods);
            } else if s.on_radar(p) && s.play.radar_aims().is_none() {
                self.touch_radar_id = Some(id);
                captured(&mut self.touches);
                s.pointer_moved(p);
                s.pointer_down(Button::Left, p);
                return;
            } else if s.box_select_armed() && s.on_map(p) {
                self.touch_box_id = Some(id);
                self.touch_box_pos = p;
                captured(&mut self.touches);
                s.pointer_moved(p);
                s.pointer_down(Button::Left, p);
                return;
            } else if let Some(target @ (_, _, entry)) = s.cameo_entry_at(p) {
                let active = s
                    .cameo_entry_hold_state(entry)
                    .is_some_and(|(_, _, active)| active);
                self.cameo_press = Some(CameoPress {
                    id,
                    target,
                    start: p,
                    hold_since: active.then_some(now_ms),
                });
            } else if s.on_cameo(p) {
                // A stale slot between a strip change and its next draw.
                self.touch_start = None;
                captured(&mut self.touches);
                return;
            }
        }
        let compact_picker = self.picker_scrolls() && glasnost_ui::geom::is_compact(self.ui_size());
        let (region, pitch) = match (&self.shell.screen, self.session.as_ref()) {
            (Screen::Game, Some(s)) if !s.paused && s.choice_modal_open() => {
                (touch::Region::Other, 1)
            }
            (Screen::Game, Some(s)) if !s.paused && s.watch_scroll_viewport_contains(p) => {
                (touch::Region::Scroll, 1)
            }
            (Screen::Game, Some(s)) if !s.paused => (
                if s.on_map(p) {
                    touch::Region::Map
                } else if s.play.watching() || !s.on_drawer(p) {
                    // No scrollable icon strip under this finger.
                    touch::Region::Other
                } else {
                    touch::Region::Bar
                },
                s.strip_pitch(),
            ),
            // Compact map picker scrolls smoothly pixel-by-pixel with fling inertia;
            // desktop keeps row-per-row dragging.
            (Screen::Setup, _) if compact_picker => (touch::Region::Scroll, 1),
            // design: map picker (lead's request 2026-11-13): a drag on the open picker scrolls its list a row per row height; a tap still clicks
            (Screen::Setup, _) if self.picker_scrolls() => {
                (touch::Region::Bar, self.picker_pitch())
            }
            (Screen::Campaigns, _)
                if (self.campaign.metrics.list.max_scroll() > 0
                    && self
                        .campaign
                        .metrics
                        .list
                        .viewport
                        .contains(self.ui_scale().to_ui(p)))
                    || (self.campaign.metrics.intel.max_scroll() > 0
                        && self
                            .campaign
                            .metrics
                            .intel
                            .viewport
                            .contains(self.ui_scale().to_ui(p))) =>
            {
                (touch::Region::Scroll, 1)
            }
            _ if self.scroll_metrics.max_scroll() > 0
                && self
                    .scroll_metrics
                    .viewport
                    .contains(self.ui_scale().to_ui(p)) =>
            {
                (touch::Region::Scroll, 1)
            }
            _ => (touch::Region::Other, 1),
        };
        let gesture = self
            .touches
            .event(contact_phase, id, p, now_ms, region, pitch);
        if let Some(vel) = self.touches.take_fling_velocity() {
            let pct = self.ui_scale().percent.max(1) as f32;
            self.fling = Some(Fling {
                velocity: vel * 100.0 / pct,
                last_ms: now_ms,
            });
        }
        match gesture {
            Some(Gesture::Pan(d)) => {
                if self.shell.screen == Screen::Game
                    && let Some(s) = self.session.as_mut()
                    && !s.choice_modal_open()
                    && (!s.play.watching() || s.watch_drag_active())
                {
                    s.pan(d);
                }
            }
            Some(Gesture::Pinch(dir, mid)) => {
                if self.shell.screen == Screen::Game
                    && let Some(s) = self.session.as_mut()
                    && !s.choice_modal_open()
                    && s.play.watching()
                {
                    let act = if dir > 0 {
                        glasnost_ui::watch::Action::ZoomIn
                    } else {
                        glasnost_ui::watch::Action::ZoomOut
                    };
                    s.watch_action(act, Some(mid));
                }
            }
            Some(Gesture::Rows(n)) if self.picker_scrolls() => self.picker_rows(n),
            Some(Gesture::Rows(n)) => {
                if self.shell.screen != Screen::Game
                    || !self.session.as_ref().is_some_and(|s| s.choice_modal_open())
                {
                    self.wheel_rows(n);
                }
            }
            Some(Gesture::Scroll(dy)) => {
                let ui_dy = dy * 100 / self.ui_scale().percent.max(1);
                if self.shell.screen == Screen::Game
                    && let Some(s) = self.session.as_mut()
                {
                    if !s.choice_modal_open() {
                        s.scroll_watch(ui_dy);
                    }
                } else if self.shell.screen == Screen::Campaigns {
                    self.campaign_scroll(ui_dy);
                } else if compact_picker {
                    self.scroll_picker_px(ui_dy);
                } else {
                    self.scroll_screen(ui_dy);
                }
            }
            Some(Gesture::Click(b, at)) => {
                // Neither a map tap nor a two-finger midpoint presses a key.
                if self.keyboard_button(at).is_some() {
                    return;
                }
                if self.shell.screen == Screen::Game
                    && let Some(s) = self.session.as_mut()
                    && s.play.watching()
                    && !(s.choice_modal_open() && !s.paused)
                    && (!s.watch_tap_matches(at, mods) || (s.paused && b != Button::Left))
                {
                    self.pointer_left();
                    return;
                }
                // The recognizer clicks the start coordinate. Purchases,
                // mod actions (including compact Cancel), and mod HUD
                // controls must still match at both endpoints before
                // synthesizing a fresh click.
                if self.shell.screen == Screen::Game
                    && let Some(s) = &mut self.session
                {
                    let before = lifted.as_ref().and_then(|origin| origin.upgrade);
                    let action = lifted.as_ref().and_then(|origin| origin.action);
                    let mod_hud = lifted.as_ref().and_then(|origin| origin.mod_hud);
                    if before != s.upgrade_at(at)
                        || before != s.upgrade_at(p)
                        || (b == Button::Left
                            && (action != s.action_press_at(at)
                                || action != s.action_press_at(p)
                                || mod_hud != s.mod_hud_press_at(at)
                                || mod_hud != s.mod_hud_press_at(p)))
                    {
                        self.pointer_left();
                        return;
                    }
                }
                // Two-step touch aiming for buildings and superweapons: never commit unseen.
                if b == Button::Left
                    && self.shell.screen == Screen::Game
                    && self.session.as_mut().is_some_and(|s| s.touch_aim_tap(at))
                {
                    self.pointer_left();
                    return;
                }
                // These menus can change while a finger is down. Check
                // the real contact and lift against their respective frames.
                if self.options_open
                    || matches!(
                        self.shell.screen,
                        Screen::Menu | Screen::Campaigns | Screen::Multiplayer | Screen::Room
                    )
                {
                    self.menu_focus.shown = false;
                    self.campaign.focus.shown = false;
                    self.net_focus.shown = false;
                    self.setup_focus.shown = false;
                    self.press = lifted.map(|origin| (b, origin));
                    self.pointer_up(b, p, mods);
                    self.pointer_left();
                    return;
                }
                self.pointer_moved(at);
                self.pointer_down(b, at);
                self.pointer_up(b, at, mods);
                // Check if compact HUD's Chat button was tapped.
                if self.shell.screen == Screen::Game
                    && self.session.as_mut().is_some_and(Session::take_open_chat)
                    && let Some(n) = self.net.as_mut()
                {
                    n.typing = true;
                }
                // No pointer stays behind at the touch point (an edge
                // there is no mouse at the edge).
                self.pointer_left();
            }
            None => {}
        }
    }

    /// The running game's view centre and selection count (the browser
    /// checks' probe, `GameOptions::probe`); `None` outside a game.
    pub fn probe(&self) -> Option<((i32, i32), usize)> {
        if self.shell.screen != Screen::Game {
            return None;
        }
        let s = self.session.as_ref()?;
        Some((s.centre(), s.play.selection.len()))
    }

    fn sharing_dialog_open(&self) -> bool {
        self.shell.screen == Screen::Multiplayer && self.sharing_stage().is_some()
    }

    fn press_origin(&mut self, at: Point, touch: bool) -> PressOrigin {
        let ui = || self.ui_scale().to_ui(at);
        let (menu, net, room, campaign) = match self.shell.screen {
            _ if self.options_open => (None, None, self.setup_targets.hit(ui()), None),
            Screen::Menu => (self.menu_targets.hit(ui()), None, None, None),
            Screen::Campaigns => (None, None, None, self.campaign.targets.hit(ui())),
            Screen::Multiplayer => (None, self.net_targets.hit(ui()), None, None),
            Screen::Room => (None, None, self.setup_targets.hit(ui()), None),
            _ => (None, None, None, None),
        };
        PressOrigin {
            at,
            touch,
            net,
            menu,
            room,
            campaign,
            upgrade: self.session.as_ref().and_then(|s| s.upgrade_at(at)),
            action: self
                .session
                .as_mut()
                .filter(|_| touch)
                .and_then(|s| s.action_press_at(at)),
            mod_hud: self
                .session
                .as_ref()
                .filter(|_| touch)
                .and_then(|s| s.mod_hud_press_at(at)),
        }
    }

    /// A button went down at screen pixel `p`, limited to the window (a
    /// press of another button while one is held may come with the pointer
    /// outside it).
    pub fn pointer_down(&mut self, b: Button, p: Point) {
        if self.game_input_blocked() {
            return;
        }
        self.gesture();
        let p = super::band::limited(p, self.size);
        self.pointer = Some(p);
        if self.file_down(b, p) {
            self.press = None;
            return;
        }
        self.press = Some((b, self.press_origin(p, false)));
        // The pointer takes over from the keyboard: the focus marks go.
        self.menu_focus.shown = false;
        self.campaign.focus.shown = false;
        self.setup_focus.shown = false;
        self.net_focus.shown = false;
        self.settings_focus.shown = false;
        self.end_focus.shown = false;
        if self.keyboard_button(p).is_some() {
            if let Some(s) = self.session.as_mut() {
                s.abandon_press();
            }
            return;
        }
        if self.shell.screen == Screen::Game
            && let Some(s) = self.session.as_mut()
        {
            s.pointer_down(b, p);
        }
    }

    /// A button went up at screen pixel `p`, which may lie outside the
    /// window as in [`Client::pointer_moved`].
    pub fn pointer_up(&mut self, b: Button, p: Point, mods: Modifiers) {
        if self.game_input_blocked() {
            return;
        }
        let at = super::band::limited(p, self.size);
        self.pointer = Some(at);
        if self.file_up(b, at) {
            return;
        }
        self.check_keyboard_gesture();
        let pressed = self.press.take();
        // The screens outside the game are laid out in the interface's
        // logical pixels.
        let q = self.ui_scale().to_ui(at);
        let from = pressed
            .as_ref()
            .and_then(|(b, start)| self.keyboard_button(start.at).map(|key| (*b, key)));
        let to = self.keyboard_button(at);
        if from.is_some() || to.is_some() {
            if let Some(s) = self.session.as_mut() {
                s.abandon_press();
            }
            if let Some((Button::Left, button)) = from
                && b == Button::Left
                && to == Some(button)
            {
                self.activate_keyboard(button);
            }
            return;
        }
        match &self.shell.screen {
            Screen::Game => {
                let Some(s) = self.session.as_mut() else {
                    return;
                };
                let was_paused = s.paused;
                let was_modal = s.choice_modal_open();
                let e = s.pointer_up(b, p, mods);
                let menu = s.paused;
                let modal = s.choice_modal_open();
                let open_chat = s.take_open_chat();
                if menu != was_paused || modal != was_modal {
                    self.held = [false; 4];
                    self.cancel_game_gesture();
                } else {
                    self.check_cameo_press();
                }
                self.session_event(e);
                // design: net (#515): the options menu or choice modal opened by a click closes the game's chat line, so that the modal's keys reach the modal
                if (menu || modal)
                    && let Some(n) = self.net.as_mut()
                {
                    n.typing = false;
                    n.input.clear();
                } else if open_chat && let Some(n) = self.net.as_mut() {
                    n.typing = true;
                }
            }
            _ if b != Button::Left
                || pressed.is_none()
                || (self.busy && self.editor.is_none() && self.remote_review.is_none()) => {}
            _ if self.options_open => {
                if let Some(hit) = self.setup_targets.hit(q)
                    && matches!(&pressed, Some((Button::Left, origin)) if origin.room == Some(hit))
                {
                    self.setup_focus.at = Some(hit);
                    self.option_press(hit);
                }
            }
            Screen::Menu => {
                if let Some(hit) = self.menu_targets.hit(q) {
                    if !matches!(&pressed, Some((Button::Left, origin)) if origin.menu == Some(hit))
                    {
                        return;
                    }
                    if !self.busy
                        && matches!(&pressed, Some((_, origin)) if origin.touch)
                        && matches!(hit, MenuHit::Manage(a) if a.in_list() || a == glasnost_ui::mods::Action::AllOff)
                    {
                        self.haptic_pulse = true;
                    }
                    self.menu_focus.at = Some(hit);
                    self.menu_press(hit);
                } else if self.mod_catalog_typing() {
                    self.catalog.focus = None;
                }
            }
            Screen::Campaigns => {
                if let Some(hit) = self.campaign.targets.hit(q) {
                    if !matches!(&pressed, Some((Button::Left, origin)) if origin.campaign.as_ref() == Some(&hit))
                    {
                        return;
                    }
                    self.campaign.focus.at = Some(hit.clone());
                    self.campaign_press(hit);
                }
            }
            Screen::Setup => {
                let hit = self.setup_targets.hit(q);
                if self.shell.picker.open {
                    // design: map picker (lead's request 2026-11-13): as on the multiplayer screen, a click off the search field ends its typing
                    self.shell.picker.typing = matches!(
                        hit,
                        Some(
                            SetupHit::SearchField
                                | SetupHit::ClearSearch
                                | SetupHit::Generate(GenHit::Seed | GenHit::ClearSeed)
                        )
                    );
                }
                if let Some(hit) = hit {
                    self.setup_focus.at = Some(hit);
                    self.setup_press(hit);
                }
            }
            Screen::Multiplayer => {
                if let Some(hit) = self.net_targets.hit(q) {
                    if !matches!(&pressed, Some((Button::Left, origin)) if origin.net == Some(hit))
                    {
                        return;
                    }
                    self.net_focus.at = Some(hit);
                    self.net_menu(hit);
                } else {
                    self.netform.focus = None;
                }
            }
            Screen::Settings => {
                if let Some(hit) = self.settings_targets.hit(q) {
                    self.settings_focus.at = Some(hit);
                    self.settings_click(hit);
                }
            }
            Screen::Room => {
                if matches!(&pressed, Some((Button::Left, origin)) if origin.room == self.setup_targets.hit(q))
                {
                    self.room_click(q);
                }
            }
            Screen::End(_) => {
                if let Some(hit) = self.end_targets.hit(q) {
                    self.end_action(hit);
                }
            }
        }
        self.check_keyboard_gesture();
    }

    /// A press belongs to the game or menu where it started. Drop both
    /// the held action and any click the recogniser could emit on release.
    fn cancel_game_gesture(&mut self) {
        self.press = None;
        self.touch_start = None;
        self.fling = None;
        self.clear_cameo_press();
        let selecting = self.touch_box_id.take().is_some();
        let radar = self.touch_radar_id.take().is_some();
        self.two_finger_pan = None;
        if !self.focused && self.touches.active() {
            // The host can omit releases after a blur. Keep only the
            // usual quiet period for emulated mouse events.
            self.touches = Touches::new();
            self.touches.keep_mouse_quiet(self.clock);
        } else {
            self.touches.discard_gesture();
        }
        if let Some(s) = self.session.as_mut() {
            s.abandon_press();
            if selecting {
                s.disarm_box_select();
            }
            if selecting || radar {
                // Only these captures put a finger in the session's mouse
                // position. A real mouse can still be resting at the edge.
                s.pointer_left();
            }
        }
    }

    /// Check for art fallbacks on return, after the last live draw.
    fn close_session(&mut self) {
        self.stop_campaign_cue();
        self.clear_match_files();
        if let Some(s) = self.session.take() {
            // Without a game font, the match-start message could not be shown.
            let mut warnings = Vec::new();
            if s.play.status_font.is_none()
                && let Some(warning) = s.loaded.biome_warning()
            {
                warnings.push(warning.to_owned());
            }
            if let Some(name) = &s.art_mod
                && let Some(warning) = s.art_warning()
            {
                warnings.push(if warning.starts_with(crate::art::DIRECTORY) {
                    format!("{name}: {warning}")
                } else {
                    warning.to_owned()
                });
            }
            if !warnings.is_empty() {
                self.status = mod_package::diagnostic(&warnings.join(" "));
            }
        }
        self.captions.clear();
    }

    /// What the client does after a gesture in the game.
    fn session_event(&mut self, e: SessionEvent) {
        if !matches!(e, SessionEvent::None) {
            // Settings can consume a held arrow's release.
            self.held = [false; 4];
            self.cancel_game_gesture();
        }
        match e {
            SessionEvent::Files => self.match_panel(),
            SessionEvent::Leave if self.annotation_warning(false) => {}
            SessionEvent::Leave => {
                self.close_session();
                if self.net.is_some() {
                    // Left on purpose: no rejoin (M9 N5).
                    self.keep_rejoin(None);
                }
                self.net_leave();
                self.clear_active_mission();
                self.shell.leave_game();
                // spec: S-0703 claim 13 (our engine: leaving through the options menu stops the track at once, with no music update or pick; the main menu starts the menu track)
                self.main_menu_music();
                self.dispatch_pending_startup();
            }
            SessionEvent::Settings => self.open_settings(true),
            SessionEvent::None => {}
        }
    }

    /// A main-menu control pressed (a click or the keyboard).
    fn menu_press(&mut self, hit: MenuHit) {
        if self.remote_review.is_some() {
            if let MenuHit::Manage(action) = hit {
                self.remote_review_action(action);
            }
            return;
        }
        if self.editor.is_some() {
            if let MenuHit::Manage(action) = hit {
                self.manage_mods(action);
            }
            return;
        }
        if matches!(hit, MenuHit::Manage(_)) {
            return;
        }
        if hit == MenuHit::Files {
            if self.idle_menu() && self.install.is_some() {
                self.match_panel();
            }
            return;
        }
        if hit == MenuHit::Mod {
            if self.offer_mod() && self.idle_menu() {
                if !self.mod_store_restored {
                    self.pending_open_mods = true;
                    self.status = "Loading saved mod library...".into();
                } else {
                    self.open_mod_manager(self.library.clone());
                }
            }
            return;
        }
        let ready = self.install.is_some();
        if hit == MenuHit::Campaigns {
            if ready && self.has_campaigns() {
                self.open_campaigns();
            }
            return;
        }
        if hit == MenuHit::Skirmish && !ready {
            return;
        }
        if hit == MenuHit::Settings {
            self.open_settings(false);
            return;
        }
        let rules = self.install.as_ref().map(|i| &i.setup);
        match rules {
            Some(r) => {
                let new_setup = self.shell.setup.is_none();
                let e = self.shell.menu(hit, r);
                if hit == MenuHit::Skirmish {
                    if new_setup {
                        self.skirmish_defaults();
                    }
                    // A kept search and filters may leave out the map chosen.
                    self.refilter_maps();
                }
                self.event(e);
            }
            None if hit == MenuHit::Install => self.pick_install = true,
            None if hit == MenuHit::Quit => self.quit = true,
            None => {}
        }
    }

    fn end_action(&mut self, hit: EndHit) {
        match hit {
            EndHit::Menu => self.end_press(),
            EndHit::Export => self.match_panel(),
            EndHit::Retry => self.campaign_end_retry(),
            EndHit::NextMission => self.campaign_end_next(),
            EndHit::ToggleCue => self.campaign_toggle_result_cue(),
        }
    }

    /// The end screen's control pressed.
    fn end_press(&mut self) {
        self.close_session();
        self.keep_rejoin(None);
        self.net_leave();
        self.clear_active_mission();
        self.shell.end_done();
        // spec: S-0703 claim 12 (leaving the end screen for the main menu stops the score track at once; the menu track, if any, starts)
        self.main_menu_music();
        self.dispatch_pending_startup();
    }

    /// A key went down or up.
    pub fn key(&mut self, k: Key, down: bool) {
        self.key_event(k, down, false);
    }

    /// A window can replay held keys as fresh presses when it regains
    /// focus. They must never select or confirm a sharing choice.
    pub(super) fn key_event(&mut self, k: Key, down: bool, synthetic: bool) {
        if down {
            if self.game_input_blocked()
                || (synthetic
                    && (self.sharing_dialog_open()
                        || self.editor.is_some()
                        || self.remote_review.is_some()))
            {
                return;
            }
            self.gesture();
        }
        // nocite: design #632. Track physical edges before chat or modal
        // dispatch so a held letter cannot become a fresh action later.
        let bit = match k {
            Key::Char(c @ 'a'..='z') => 1u32 << (c as u8 - b'a'),
            Key::Space => 1u32 << 26,
            Key::Enter => 1u32 << 27,
            _ => 0,
        };
        let fresh = !synthetic && self.action_keys & bit == 0;
        if !down {
            self.action_keys &= !bit;
            self.action_consumed &= !bit;
        } else if self.action_consumed & bit != 0 {
            return;
        } else {
            self.action_keys |= bit;
        }
        // The type-select role ends when its key comes up, wherever the
        // focus is (S-0214 claim 12: held).
        if !down
            && bound_with(&self.settings.bindings, k) == Some(Bound::TypeSelect)
            && let Some(s) = self.session.as_mut()
        {
            s.type_select_key(false);
        }
        // The route-mode key's release commits, wherever the focus is
        // (S-0213 claim 16).
        if !down
            && bound_with(&self.settings.bindings, k) == Some(Bound::RouteMode)
            && let Some(s) = self.session.as_mut()
        {
            s.route_key(false);
        }
        // The make-group key ends when it comes up, wherever the focus is.
        if !down && bound_with(&self.settings.bindings, k) == Some(Bound::MakeGroup) {
            self.group_held = false;
        }
        if self.file_key(k, down, synthetic) {
            return;
        }
        if self.options_open {
            if down && !synthetic {
                self.option_key(k);
            }
            return;
        }
        // nocite: design #634. Choice modal takes all keys before chat/gameplay
        // while open (pause, typing, options, and files modal take precedence).
        if self.shell.screen == Screen::Game
            && !self.typing()
            && !self.files.modal()
            && let Some(s) = self.session.as_mut()
            && !s.paused
            && s.choice_modal_open()
        {
            if !down {
                match k {
                    Key::Left => self.held[0] = false,
                    Key::Right => self.held[1] = false,
                    Key::Up => self.held[2] = false,
                    Key::Down => self.held[3] = false,
                    _ => {}
                }
                return;
            }
            let was_modal = true;
            let consumed = s.choice_modal_key(k, self.mods.force_select, fresh);
            if matches!(k, Key::Space | Key::Enter) && consumed {
                self.action_consumed |= bit;
            }
            if s.choice_modal_open() != was_modal {
                self.held = [false; 4];
                self.cancel_game_gesture();
                if let Some(n) = self.net.as_mut() {
                    n.typing = false;
                    n.input.clear();
                }
            }
            return;
        }
        // Enter presses the open options menu's focused control, or places
        // at the keyboard cell, before it opens a network game's chat.
        if down
            && k == Key::Enter
            && self.shell.screen == Screen::Game
            && !self.typing()
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.paused || s.aiming())
        {
            self.game_key(k, down);
            return;
        }
        // Text fields and the chat take their keys first; a letter typed
        // into one is no command.
        if down && (self.net_key(k) || self.picker_key(k) || self.mod_catalog_key(k)) {
            self.check_keyboard_gesture();
            return;
        }
        if self.shell.screen == Screen::Settings {
            if down {
                self.settings_key(k);
            }
            return;
        }
        if matches!(k, Key::Char(_) | Key::Space) && self.typing() {
            return;
        }
        if self.shell.screen == Screen::Game
            && down
            && !self.typing()
            && let Some(s) = self.session.as_mut()
        {
            if k == Key::Escape && s.cancel_action() {
                return;
            }
            if k == Key::Space
                && !s.paused
                && !s.aiming()
                && matches!(
                    s.sidebar_focus(),
                    Some(
                        glasnost_ui::hud::HudHit::ModAction(_)
                            | glasnost_ui::hud::HudHit::ModHud(_)
                    )
                )
            {
                if !fresh {
                    return;
                }
                self.action_consumed |= bit;
            }
            if self.mods == Modifiers::default()
                && !self.group_held
                && fresh
                && let Key::Char(c @ 'a'..='z') = k
                && s.action_hotkey(c)
            {
                self.action_consumed |= bit;
                return;
            }
        }
        if self.shell.screen != Screen::Game {
            if down && (!self.busy || self.editor.is_some() || self.remote_review.is_some()) {
                self.menu_key(k);
                self.check_keyboard_gesture();
            }
        } else if self.game_key(k, down) {
            return;
        }
        // spec: S-0213 claim 23 (holding Left, Right, Up or Down scrolls the view that way; releasing an arrow ends its contribution)
        let arrow = match k {
            Key::Left => Some(0),
            Key::Right => Some(1),
            Key::Up => Some(2),
            Key::Down => Some(3),
            _ => None,
        };
        if let Some(i) = arrow {
            // spec: S-0213 claim 23 and S-0201 claim 14 (a press or release during an order block is discarded: an accepted contribution stays, a new press adds none)
            let accepted = self.shell.screen != Screen::Game
                || self
                    .session
                    .as_ref()
                    .is_none_or(|s| s.arrow_event_accepted());
            if accepted {
                self.held[i] = down;
            }
            return;
        }
        if !down || self.shell.screen != Screen::Game {
            return;
        }
        let Some(s) = self.session.as_mut() else {
            return;
        };
        if k == Key::Delete {
            s.delete_key();
            return;
        }
        // A number assigned to a player command still opens its profile
        // when there is no played house. Diagnostics work in both modes.
        let binding = bound_with(&self.settings.bindings, k).filter(|b| {
            !s.play.watching()
                || !matches!(k, Key::Char('0'..='8'))
                || matches!(b, Bound::PathReport | Bound::Mark | Bound::Trace)
        });
        match binding {
            Some(Bound::Options) => {
                if !s.paused && s.open_options() {
                    self.cancel_game_gesture();
                }
            }
            Some(Bound::Command(c)) => s.key(c),
            Some(Bound::Cheer) if !s.paused => s.play.cheer(),
            Some(Bound::PathReport) => {
                s.save_path_report(self.save_path_report);
            }
            Some(Bound::Mark) => s.mark(),
            Some(Bound::Trace) => {
                s.save_trace(self.save_path_report);
            }
            Some(Bound::TypeSelect) => s.type_select_key(true),
            Some(Bound::RouteMode) => s.route_key(true),
            Some(Bound::MakeGroup) => self.group_held = self.group_fallback,
            None if s.play.watching() => {
                use glasnost_ui::watch::Action;
                let m = self.mods;
                if m.force_move
                    || m.force_fire
                    || m.attack_move_mode
                    || self.group_held
                    || (m.force_select && k != Key::Char('+'))
                {
                    return;
                }
                let action = match k {
                    Key::Char(c @ '0'..='8') => {
                        s.watch_number((c as u8 - b'0') as usize);
                        return;
                    }
                    Key::Char('-') => Action::ZoomOut,
                    Key::Char('+' | '=') => Action::ZoomIn,
                    _ => return,
                };
                s.watch_action(action, None);
            }
            None => {
                // spec: S-0213 claim 22 (the control-group defaults: the digit alone selects the group, Shift with it adds the group to the selection, Ctrl with it makes the group, Alt with it selects the group and centres the view; digits 1 to 9 for groups 1 to 9 and 0 for group 10)
                // design: a digit no other binding takes; with several modifiers Ctrl wins, then Alt, then Shift. On the web the held make-group key plays Ctrl's part (M8 A4 round 5 seams).
                if let Key::Char(c) = k
                    && let Some(g) = c.to_digit(10)
                {
                    let cmd = GroupCommand::from_modifiers(self.mods, self.group_held);
                    s.group_key(g as usize, cmd);
                }
            }
            _ => {}
        }
    }

    /// Our own keyboard play in the game (M8 step C3): the options menu's
    /// controls while it is open, else the sidebar and keyboard aiming.
    /// Returns whether the key was taken. None of these keys is one of
    /// S-0213's bindings: letters, digits and Escape keep their meaning,
    /// and an arrow still scrolls as it always does (on the open menu it
    /// also moves the focus) unless Ctrl makes it move the keyboard cell.
    fn game_key(&mut self, k: Key, down: bool) -> bool {
        let shift = self.mods.force_select;
        let ctrl = self.mods.force_fire;
        let arrow = matches!(k, Key::Left | Key::Right | Key::Up | Key::Down);
        if self.typing() || (arrow && !down) {
            // An arrow's release always reaches the scrolling.
            return false;
        }
        let Some(s) = self.session.as_mut() else {
            return false;
        };
        if s.paused {
            let nav = match k {
                Key::Tab if shift => Nav::Prev,
                Key::Tab | Key::Down => Nav::Next,
                Key::Up => Nav::Prev,
                Key::Left => Nav::Left,
                Key::Right => Nav::Right,
                Key::Enter | Key::Space => Nav::Activate,
                _ => return false,
            };
            if down {
                let e = s.pause_key(nav);
                if !s.paused {
                    self.cancel_game_gesture();
                }
                self.session_event(e);
            }
            return !arrow;
        }
        let cell = |dx: i32, dy: i32| SideKey::Cell(dx, dy);
        let side = match k {
            Key::Tab => SideKey::Step(!shift),
            Key::Space => SideKey::Press { shift },
            Key::Backspace => SideKey::Back,
            Key::PageUp => SideKey::Tab(-1),
            Key::PageDown => SideKey::Tab(1),
            Key::Enter if s.aiming() => SideKey::Place,
            Key::Left if ctrl && s.tool_aims() => cell(-1, 0),
            Key::Right if ctrl && s.tool_aims() => cell(1, 0),
            Key::Up if ctrl && s.tool_aims() => cell(0, -1),
            Key::Down if ctrl && s.tool_aims() => cell(0, 1),
            _ => return false,
        };
        if down {
            let was_modal = s.choice_modal_open();
            s.sidebar_key(side);
            let modal = s.choice_modal_open();
            if s.paused || modal != was_modal {
                self.held = [false; 4];
                self.cancel_game_gesture();
                if modal && let Some(n) = self.net.as_mut() {
                    n.typing = false;
                    n.input.clear();
                }
            } else {
                self.check_cameo_press();
            }
        }
        true
    }

    /// A key on a screen outside the game: the keyboard focus moves
    /// through its controls and presses them (our own keys, M8 step C3).
    fn menu_key(&mut self, k: Key) {
        if self.shell.screen == Screen::Campaigns {
            self.campaign_key(k);
            return;
        }
        let nav = self.nav_of(k);
        if k == Key::Escape {
            self.menu_back();
            return;
        }
        if (self.remote_review.is_some()
            || self.editor.is_some()
            || self.shell.screen == Screen::Multiplayer)
            && matches!(k, Key::PageUp | Key::PageDown)
        {
            self.fling = None;
            let step = (self.scroll_metrics.viewport.h - 18).max(1);
            self.scroll_screen(if k == Key::PageUp { -step } else { step });
            return;
        }
        let Some(nav) = nav else {
            return;
        };
        match self.shell.screen {
            Screen::Menu if self.remote_review.is_some() => self.remote_review_nav(nav),
            Screen::Menu if self.editor.is_some() => self.mod_nav(nav),
            Screen::Menu => {
                if let Some(hit) = self.menu_focus.nav(&self.menu_targets, nav) {
                    self.menu_press(hit);
                }
            }
            Screen::Setup | Screen::Room
                if self.setup_focus.shown && self.setup_targets.stops.is_empty() => {}
            Screen::Setup => {
                let hit = self.setup_focus.nav(&self.setup_targets, nav);
                self.picker_focus_moved();
                self.setup_scroll_to_focus();
                if let Some(hit) = hit
                    && (self.shell.picker.open || self.setup_targets.rect_of(&hit).is_some())
                {
                    self.setup_press(hit);
                }
            }
            Screen::Room => {
                if nav == Nav::Activate
                    && !self.setup_focus.shown
                    && let Some(n) = self.net.as_mut()
                {
                    // Enter with no control focused opens the chat line.
                    n.typing = true;
                    self.fling = None;
                    self.pending_typing_scroll = true;
                    return;
                }
                if let Some(n) = self.net.as_mut() {
                    n.typing = false;
                }
                let hit = self.setup_focus.nav(&self.setup_targets, nav);
                self.setup_scroll_to_focus();
                if let Some(hit) = hit
                    && self.setup_targets.rect_of(&hit).is_some()
                {
                    self.room_press(hit);
                }
            }
            Screen::Multiplayer => {
                // A pointer press hides the mark. The next keyboard action
                // should reveal a choice before it can activate one.
                let sharing = self.sharing_dialog_open();
                if sharing && !self.net_focus.shown {
                    self.net_focus.at = None;
                }
                let hit = self.net_focus.nav(&self.net_targets, nav);
                // A text field takes the typing while it has the focus.
                self.netform.focus = match self.net_focus.target(&self.net_targets) {
                    Some(NetHit::Field(f)) => Some(f),
                    _ => None,
                };
                // Pointer targets are clipped to the viewport. The keyboard
                // needs the full rectangle, even for an offscreen control.
                let rect = self.net_focus.rect(&self.net_targets);
                self.scroll_focus_into_view(rect);
                // A manual scroll can hide the focused label. In that case
                // reveal it first, then wait for a fresh activation.
                if let Some(hit) = hit
                    && self.net_targets.rect_of(&hit).is_some()
                {
                    self.net_menu(hit);
                }
            }
            Screen::End(_) => {
                if let Some(hit) = self.end_focus.nav(&self.end_targets, nav) {
                    self.end_action(hit);
                }
            }
            Screen::Settings | Screen::Game | Screen::Campaigns => {}
        }
    }

    /// The focus step a key takes on a screen of controls (our own keys,
    /// listed on the settings screen as `KEYBOARD_KEYS`).
    pub(super) fn nav_of(&self, k: Key) -> Option<Nav> {
        match k {
            Key::Tab if self.mods.force_select => Some(Nav::Prev),
            Key::Tab | Key::Down => Some(Nav::Next),
            Key::Up => Some(Nav::Prev),
            Key::Left => Some(Nav::Left),
            Key::Right => Some(Nav::Right),
            Key::Enter | Key::Space => Some(Nav::Activate),
            _ => None,
        }
    }

    /// Escape on a screen outside the game: back, as the screen's back
    /// control does (the main menu has none).
    fn menu_back(&mut self) {
        match self.shell.screen {
            Screen::Campaigns => self.campaign_back(),
            Screen::Setup => self.setup_press(SetupHit::Back),
            Screen::Room => self.room_press(SetupHit::Back),
            Screen::Multiplayer => self.net_menu(NetHit::Back),
            Screen::End(_) => self.end_press(),
            Screen::Menu if self.remote_review.is_some() => self.close_remote_review(),
            Screen::Menu => self.cancel_mods(),
            Screen::Settings | Screen::Game => {}
        }
    }

    /// The window lost or gained the focus (S-0201 claim 9).
    pub fn focus(&mut self, on: bool) {
        self.focused = on;
        if !on {
            self.files.blur();
        }
        // A camera control can arrive before the next update.
        if let Some(s) = self.session.as_mut() {
            s.focused = on;
        }
        if !on {
            if self.editor.is_some() || self.remote_review.is_some() {
                self.menu_focus = Focus::new();
            }
            if self.shell.screen == Screen::Campaigns {
                self.campaign.focus = Focus::new();
            }
            if self.options_open {
                self.setup_focus = Focus::new();
            }
            if self.sharing_dialog_open() {
                self.net_focus = Focus::new();
            }
            self.tick_wait = None;
            self.held = [false; 4];
            self.group_held = false;
            self.action_keys = 0;
            self.action_consumed = 0;
            // The key-up of a held type-select key may not come back: the
            // role ends without a tap (our design). A held route-mode key
            // is released, which commits (our design).
            if let Some(s) = self.session.as_mut() {
                s.type_select_cancel();
                s.cancel_action();
                s.route_key(false);
            }
            // spec: S-0201 claim 16. A network pump can run immediately.
            // Any screen can lose releases, including contacts still held
            // after a disconnect has already removed the game.
            self.cancel_game_gesture();
        }
    }

    /// Advances the game for a drawn frame at host time `now_ms`: at most
    /// one tick (S-0201 claims 2 to 4), none while paused or without focus
    /// (claims 8 and 9), with that cycle's scrolling (S-0101 claims 12 to
    /// 15); then sound and the end of the game.
    pub fn update(&mut self, now_ms: i64) {
        self.clock = now_ms;
        // spec: S-0201 claims 2 to 4, S-0701 claim 30. A timer or an
        // input redraw can deliver the awaited tick. An earlier frame
        // keeps the wait, even if rendering it passes the deadline.
        // Use the deadline for pacing and audio during ordinary latency.
        // A delay of a full period starts a new cycle at host time.
        let mut cycle_ms = now_ms;
        if let Some(deadline) = self.tick_wait.take()
            && self.sp_tick_deadline_ms() == Some(deadline)
            && let Some(s) = &self.session
        {
            if now_ms < deadline {
                self.tick_wait = Some(deadline);
            } else if now_ms - deadline < ui_setup::period_ms(s.speed) {
                self.pacer.waited(deadline - 1);
                cycle_ms = deadline;
            }
        }
        self.advance_rebuild();
        self.advance_fling(now_ms);
        self.pump_network(now_ms);
        self.tick_campaign_end(now_ms);
        self.screen_music(now_ms);
        if self.shell.screen != Screen::Game || self.session.is_none() {
            self.last_audio_pump = Some(now_ms);
        }
        // design: map picker (lead's request 2026-11-13): the chosen map's preview is decoded here, not while a frame is drawn
        self.decode_preview();
        if self.shell.screen != Screen::Game {
            self.check_cameo_press();
            return;
        }
        // Expire brief long-press confirmation toast and advance live cameo hold.
        if self
            .hold_toast
            .as_ref()
            .is_some_and(|(_, until)| now_ms >= *until)
        {
            self.hold_toast = None;
        }
        if self.session.as_mut().is_some_and(Session::take_open_chat)
            && let Some(n) = self.net.as_mut()
        {
            n.typing = true;
        }
        self.check_keyboard_gesture();
        self.advance_cameo_press(now_ms, self.mods);
        // A network game ticks only as its lockstep session says, also before
        // the session exists (a rejoin waiting for the game sent, M9 N5).
        let networked = self.net.as_ref().is_some_and(|n| n.begin.is_some());
        let orders_live = self.net_orders_live();
        let Some(s) = self.session.as_mut() else {
            return;
        };
        s.hold_toast = self.hold_toast.as_ref().map(|(t, _)| t.clone());
        if s.orders_live
            && !orders_live
            && (s.play.world().mod_actions.is_some() || s.play.world().mod_hud.is_some())
        {
            s.reset_actions();
        }
        s.orders_live = orders_live;
        s.clock_ms = now_ms;
        s.focused = self.focused;
        s.put_off_frames = self.unseen;
        // spec: S-0213 claim 25 (status lines expire at display updates, also while paused or unfocused)
        s.play.update_messages(now_ms);
        // spec: S-0213 Edge cases (Unfittable status text: an importer warning for the offending text)
        for p in s.play.status_problems.drain(..) {
            log::warn!("status text: {p}");
        }
        // spec: S-0414 claim 23 (revision 16: in a skirmish the active clock pauses while the options menu is open and while the game is frozen, and time without the input focus counts; our engine has no freeze in the client loop) and S-0201 claim 18 (in a network game it stops for neither the menu nor lost focus)
        let viewer = self.files.viewer.is_some();
        let active = networked || (!viewer && !s.paused && !self.files.modal());
        s.play.clock(now_ms, active);
        let ticked = if viewer {
            self.update_viewer(now_ms)
        } else if networked {
            // A live lockstep wait returns before step_with_save touches
            // the game. Catch-up also returns false after running ticks,
            // and before_tick can apply a desync test edit on any try.
            let revision = s.play.game.revision();
            let tick = s.play.world().tick;
            let catching_up = self.lockstep().is_some_and(|ls| ls.catching_up());
            let applied = |c: &Client| c.net.as_ref()?.evidence.as_ref()?.applied();
            let before = applied(self);
            // spec: S-0201 claims 15 and 16 (in a network game neither the options menu nor lost focus stops the ticks; the lockstep paces them, and lost focus slows no one, our engine's departure)
            let ran = self.net_tick(now_ms);
            if !ran
                && !catching_up
                && applied(self) == before
                && let Some(s) = self.session.as_mut()
                && s.play.running()
                && s.play.world().tick == tick
            {
                s.reuse_wait_deadlines(revision);
            }
            ran
        } else if !s.ticking() || !self.focused {
            // spec: S-0201 claims 8 and 9 (no cycle runs while the options menu is open or without focus)
            self.pacer.reset();
            // spec: S-0111 claim 20 (Blocked: the view moving) and S-0101 claims 13 to 15 (no scrolling while the game stands still; #84)
            s.view_still();
            false
        } else if self.pacer.due(now_ms, s.speed) {
            s.step();
            true
        } else {
            false
        };
        let Some(s) = self.session.as_mut() else {
            return;
        };
        if ticked && (s.paused || s.choice_modal_open()) {
            // design: net (#513): a network game's ticks go on behind the options menu or choice modal, but the battlefield does not scroll behind it
            s.view_still();
        } else if ticked {
            // spec: S-0101 claims 13 to 15 (scrolling is requested once per unfrozen cycle, not per drawn frame; none while the game stands still)
            s.scroll_cycle(now_ms.max(0) as u64, self.held, self.focused);
        }
        if ticked && let Some(a) = self.audio.as_mut() {
            a.tick(&s.play.game.world, &s.play.effects, &mut self.unsync);
            // spec: S-0410 claim 15, S-0201 claim 6 (radar-event zoom advances once per drawn frame, one per cycle, frozen or not, with or without radar; none in a stand-still)
            a.radar_frame(&s.play.game.world, s.radar_origin());
        }
        let cues = std::mem::take(&mut s.play.cues);
        let acks = std::mem::take(&mut s.play.acks);
        let selected = std::mem::take(&mut s.play.selected);
        let keys = std::mem::take(&mut s.play.keys);
        if let Some(a) = self.audio.as_mut() {
            let w = &s.play.game.world;
            for cue in cues {
                a.cue(cue);
            }
            for id in selected {
                a.selected(w, id, &mut self.unsync);
            }
            for (selection, click) in acks {
                a.ordered(w, &selection, &click, &mut self.unsync);
            }
            for k in keys {
                a.key(k);
            }
        }
        let v = s.view();
        let end = if viewer { None } else { s.play.end() };
        if let Some(a) = self.audio.as_mut() {
            a.set_view(SoundView {
                origin: v.origin,
                size: (v.size.0 as i32, v.size.1 as i32),
                // spec: S-0701 F2 (the position's place on screen: S-0101's projection with its height)
                project: glasnost_render::projection::project_lifted,
            });
        }
        self.poll_transmission_cue();
        self.pump_game_audio(now_ms, ticked.then_some(cycle_ms));
        if let Some(mut end) = end {
            self.held = [false; 4];
            self.cancel_game_gesture();
            self.stop_campaign_cue();
            self.finish_campaign_game(&mut end, now_ms, networked);
            self.shell.game_over(end);
            if let Some(a) = self.audio.as_mut() {
                // spec: S-0703 claim 12 and S-0701 claim 30 (our engine: the end screen opens at the end of the cycle that runs the end delay's final tick, after that cycle's audio pass; no music update after it; the score track starts)
                a.game_over_music();
            }
            if networked && !self.campaign_terminal_pending() {
                // The game is over: nothing to rejoin (M9 N5).
                // For live co-op campaigns with pending terminal agreement
                // (#631 R6 P2.2), keep the rejoin ticket until confirmed,
                // timed out, or explicitly exited.
                self.keep_rejoin(None);
            }
        }
    }

    /// [`Client::update`] for an update no frame follows (the network pump,
    /// `pump.rs`): the ticks it runs put their frames off to the next frame
    /// (design: render (#138)).
    pub fn update_unseen(&mut self, now_ms: i64) {
        self.unseen = true;
        self.update(now_ms);
        self.unseen = false;
    }

    fn pump_network(&mut self, now_ms: i64) {
        let screen = std::mem::discriminant(&self.shell.screen);
        let sharing = self.sharing_stage().is_some();
        self.net_pump(now_ms);
        if screen != std::mem::discriminant(&self.shell.screen) {
            // A disconnect can replace the game or room before layout.
            // No release belongs to the new screen, even on old targets.
            self.held = [false; 4];
            self.cancel_game_gesture();
        } else if sharing != self.sharing_stage().is_some() {
            // Offers and transfers replace the form within Multiplayer.
            // A press on either side must not carry across a redraw.
            self.reset_net_controls();
        }
        self.last_net_pump = Some(now_ms);
    }

    fn pump_game_audio(&mut self, now_ms: i64, cycle_ms: Option<i64>) {
        if let Some(stand) = self.desired_game_stand()
            && let Some(a) = self.audio.as_mut()
        {
            // spec: S-0701 claim 30, S-0703 claims 10 and 13. Between
            // fixed cycle timestamps, redraws and device feeds repeat the
            // last reading, including while lockstep waits for peers. The
            // mixer still passes on its first reading, and untimed ticks
            // use host time. Sample completion still depends on rendering.
            // Keep menu and focus transitions on the host clock so the
            // audio clocks can exclude the corresponding stand-stills.
            if stand != Stand::Play || a.stand() != Stand::Play {
                self.play_audio_ms = Some(now_ms);
            } else if cycle_ms.is_some() {
                self.play_audio_ms = cycle_ms;
            }
            if let Some(at) = self.play_audio_ms {
                a.frame_in(at, stand, &mut self.unsync);
            }
            // spec: S-0701 claim 26 (caption each started announcement)
            for name in a.take_started() {
                if self.settings.captions {
                    self.captions.push(&name, now_ms);
                }
            }
        }
        self.last_audio_pump = Some(now_ms);
        self.captions.update(now_ms);
    }

    /// Refreshes the client's and active session's host clock before an input
    /// event arrives after an idle sleep (keeps tooltip waits, status-message
    /// deadlines, type-select tap windows, and control-group double-tap
    /// windows accurate). A skirmish can pause or resume between redraws.
    pub fn sync_clock(&mut self, now_ms: i64) {
        self.clock = now_ms;
        if let Some(s) = self.session.as_mut() {
            s.clock_ms = now_ms;
            s.play.sync_status_clock(now_ms);
            if self.shell.screen == Screen::Game && !s.network && !s.play.replaying {
                s.play.sync_skirmish_clock(now_ms, s.paused);
            }
        }
    }

    fn sp_tick_deadline_ms(&self) -> Option<i64> {
        if self.shell.screen != Screen::Game {
            return None;
        }
        if self.net.as_ref().is_some_and(|n| n.begin.is_some()) {
            return None;
        }
        let s = self.session.as_ref()?;
        if let Some(viewer) = &self.files.viewer {
            if !self.focused || s.paused || self.files.modal() {
                return None;
            }
            return viewer
                .deadline(self.clock)
                .into_iter()
                .chain(self.files.pan_deadline(s, self.held, self.clock))
                .min();
        }
        if !s.ticking() || !self.focused {
            return None;
        }
        // Host time starts at zero. Measuring from there preserves the
        // absolute deadline even if the timer woke a little late.
        Some(self.pacer.remaining(0, s.speed))
    }

    /// Record a visible wait before the tick falls due. An intervening
    /// redraw request can keep that wait, but cannot create one after a
    /// slow frame. Hiding or pausing the game cancels the wait.
    pub(super) fn schedule_tick_wait(&mut self, now_ms: i64, visible: bool, pending: bool) {
        self.tick_wait = self.sp_tick_deadline_ms().filter(|&deadline| {
            visible && (self.tick_wait == Some(deadline) || (!pending && now_ms < deadline))
        });
    }

    fn desired_game_stand(&self) -> Option<Stand> {
        // spec: S-0201 claims 15 and 16. Network play continues through
        // lost focus or an open options menu. A skirmish stands still
        // for either (S-0701 claim 30 and S-0703 claim 13).
        let networked = self.net.as_ref().is_some_and(|n| n.begin.is_some());
        match &self.shell.screen {
            Screen::Game => {
                let s = self.session.as_ref()?;
                Some(if networked {
                    Stand::Play
                } else if !self.focused {
                    Stand::Unfocused
                } else if s.paused
                    || self
                        .files
                        .viewer
                        .as_ref()
                        .is_some_and(|v| !v.playing || v.seek.is_some() || self.files.modal())
                {
                    // Hold battlefield sounds while inspecting a still
                    // frame. Keep the music playing just as in Options.
                    Stand::Menu
                } else {
                    Stand::Play
                })
            }
            Screen::Settings if self.settings_from_game => Some(if self.focused || networked {
                Stand::Menu
            } else {
                Stand::Unfocused
            }),
            _ => None,
        }
    }

    fn audio_stand_dirty(&self) -> bool {
        let (Some(a), Some(want)) = (self.audio.as_ref(), self.desired_game_stand()) else {
            return false;
        };
        a.stand() != want
    }

    fn audio_needs_pump(&self) -> bool {
        let Some(a) = self.audio.as_ref() else {
            return false;
        };
        if let Some(want) = self.desired_game_stand() {
            if a.stand() != want {
                return true;
            }
            // spec: S-0703 claim 9. An empty database can stay Armed
            // forever, but no music update can start a track.
            let music = a.mixer().has_music()
                || a.music()
                    .is_some_and(|m| m.phase() != MusicPhase::Off && !m.database().is_empty());
            return match want {
                Stand::Unfocused => false,
                // spec: S-0703 claims 10 and 13, #631 R7 P1.2. Music-only passes
                // continue in the in-game options and settings screens, including
                // active music-bus campaign cues.
                Stand::Menu => music || a.mixer().has_music_cue(),
                Stand::Play => {
                    music || a.mixer().alive() > 0 || a.mixer().speaking() || a.mixer().has_cue()
                }
            };
        }
        let Some(m) = a.music() else {
            return a.mixer().has_music() || a.mixer().has_cue();
        };
        // Non-game/non-end screens need one pass of `screen_music` to stop any
        // leftover game, loading, or score music (S-0703 claims 11 to 13).
        if !matches!(self.shell.screen, Screen::Game | Screen::End(_))
            && !matches!(m.phase(), MusicPhase::Menu | MusicPhase::Off)
        {
            return true;
        }
        if self.shell.screen == Screen::Game
            && self.busy
            && m.phase() == MusicPhase::Loading
            && matches!(a.state(), OutputState::Silent(_))
        {
            return a.mixer().has_cue();
        }
        a.mixer().has_music() || a.mixer().has_cue() || m.playing().is_some()
    }

    /// Whether the client needs another GPU frame immediately without waiting
    /// for a timer or external event (pending job, active touch fling or
    /// long-press, changed captions, deferred tick frame, or fast-speed
    /// active skirmish).
    pub fn needs_redraw(&self) -> bool {
        if self.snapshot_redraw_pending
            || self.files.rebuilding()
            || self.job.is_some()
            || self.pending_typing_scroll
            || self.fling.is_some()
            || self.cameo_press.is_some_and(|p| p.hold_since.is_some())
        {
            return true;
        }
        if self.shell.screen == Screen::Game
            && let Some(s) = self.session.as_ref()
        {
            if self.captions != self.drawn_captions || s.needs_immediate_redraw() {
                return true;
            }
            // At Fastest (8 ms) or speed 1 (16 ms), keep the vsync pipeline fed
            // so ticks never miss a vblank on 60 Hz displays.
            let networked = self.net.as_ref().is_some_and(|n| n.begin.is_some());
            if !networked
                && self.files.viewer.is_none()
                && s.ticking()
                && self.focused
                && crate::mapview::live::period_ms(s.speed) <= 16
            {
                return true;
            }
        }
        false
    }

    fn next_visual_deadline_ms(&self, now_ms: i64) -> Option<i64> {
        if self.needs_redraw() {
            return Some(now_ms);
        }
        let mut best: Option<i64> = None;
        let mut push = |t: i64| {
            best = Some(match best {
                Some(b) => b.min(t),
                None => t,
            });
        };
        if self.shell.screen == Screen::Game
            && let Some(s) = self.session.as_ref()
        {
            if let Some((_, until)) = self.hold_toast {
                push(until);
            }
            if let Some(until) = self.captions.next_expiry() {
                push(until);
            }
            if let Some(until) = self.network_view.as_ref().and_then(|n| n.chat_expiry) {
                push(until);
            }
            if let Some(deadline) = self.sp_tick_deadline_ms() {
                push(deadline);
            }
            if let Some(t) = s.next_visual_deadline_ms(now_ms) {
                push(t);
            }
        }
        best
    }

    fn next_audio_deadline_ms(&self, now_ms: i64) -> Option<i64> {
        const AUDIO_PUMP_MS: i64 = 20;
        if self.audio_stand_dirty() {
            return Some(now_ms);
        }
        self.audio_needs_pump().then(|| {
            self.last_audio_pump
                .map_or(now_ms, |t| t.saturating_add(AUDIO_PUMP_MS))
        })
    }

    /// A pending network redraw uses its own link timer. Audio must still
    /// reach the device while the link waits for that frame.
    pub(super) fn next_audio_wake_ms(&self, now_ms: i64) -> Option<u64> {
        let next = self.next_audio_deadline_ms(now_ms)?;
        Some(next.saturating_sub(now_ms).max(0) as u64)
    }

    fn next_background_deadline_ms(&self, now_ms: i64) -> Option<i64> {
        let mut best = self.next_audio_deadline_ms(now_ms);
        let mut push = |t: i64| {
            best = Some(match best {
                Some(b) => b.min(t),
                None => t,
            });
        };
        if let Some(wait) = self.net_wait_ms(now_ms) {
            let net_session = self.session.as_ref().filter(|_| {
                self.shell.screen == Screen::Game
                    && self.net.as_ref().is_some_and(|n| n.begin.is_some())
            });
            if let Some(s) = net_session {
                let period = crate::mapview::live::net_period_ms(s.speed).max(1);
                let rem = self.pacer.remaining_for(now_ms, period).max(0);
                let min_poll = self.last_net_pump.map_or(now_ms, |t| t.saturating_add(4));
                let tick_due = (now_ms + rem).max(min_poll);
                let keepalive = self.last_net_pump.map_or(now_ms, |t| t.saturating_add(50));
                push(tick_due.min(keepalive));
            } else {
                let next = self
                    .last_net_pump
                    .map_or(now_ms, |t| t.saturating_add(wait as i64));
                push(next);
            }
        }
        if let Some(deadline) = self.campaign_terminal_deadline_ms() {
            push(deadline);
        }
        best
    }

    /// Whether a visual update (tick, animation, tooltip, toast, status or
    /// caption expiry) is already due at host time `now_ms`.
    pub fn redraw_due(&self, now_ms: i64) -> bool {
        self.next_visual_deadline_ms(now_ms)
            .is_some_and(|t| t <= now_ms)
    }

    /// Whether lightweight background audio or network pumping is due at host
    /// time `now_ms` without needing a GPU redraw first.
    pub fn background_due(&self, now_ms: i64) -> bool {
        self.next_background_deadline_ms(now_ms)
            .is_some_and(|t| t <= now_ms)
    }

    /// Milliseconds until the client next needs either a GPU redraw or a
    /// background audio/network pump; `None` when completely idle and silent
    /// (allowing the event loop to sleep in `ControlFlow::Wait`).
    pub fn next_wake_ms(&self, now_ms: i64) -> Option<u64> {
        let visual = self.next_visual_deadline_ms(now_ms);
        let bg = self.next_background_deadline_ms(now_ms);
        let next = match (visual, bg) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }?;
        Some(next.saturating_sub(now_ms).max(0) as u64)
    }

    /// Milliseconds until the client next needs lightweight background audio
    /// or network pumping, excluding all visual redraw deadlines; `None` when
    /// no background service is scheduled (used while the window is hidden so
    /// overdue visual deadlines cannot wake the event loop every millisecond).
    pub fn next_background_wake_ms(&self, now_ms: i64) -> Option<u64> {
        let bg = self.next_background_deadline_ms(now_ms)?;
        Some(bg.saturating_sub(now_ms).max(0) as u64)
    }

    /// Compare the link with what was shown, including an asynchronous
    /// connecting/open transition between two wakes. Retain a copy only
    /// when a displayed field changes. Music-only clients have no copy.
    fn network_changed(&mut self) -> bool {
        let Some(n) = self.net.as_ref() else {
            return self.network_view.take().is_some();
        };
        // Detailed transfer progress is private to the rejoin assembler.
        // Only a rejoin still waiting for its game needs the formatted text.
        let rejoin = if matches!(n.intent, net::Intent::Rejoin(_))
            && n.begin.is_some()
            && n.lockstep.is_none()
        {
            self.net_banner()
        } else {
            None
        };
        let sharing = self.sharing_stage();
        let campaign_agreement = self.campaign_agreement_snapshot(self.clock);
        let mut changed = self.network_view.is_none();
        let seen = self.network_view.get_or_insert_with(Default::default);
        changed |= remember(&mut seen.connecting, &n.connecting());
        changed |= remember(&mut seen.status, &self.net_status);
        changed |= remember(&mut seen.sharing, &sharing);
        changed |= remember(&mut seen.started, &n.begin.is_some());
        if self.shell.screen == Screen::Room {
            changed |= remember(&mut seen.room, &n.room);
            changed |= remember(&mut seen.note, &n.note);
        }
        changed |= remember(&mut seen.chat, &n.chat);
        changed |= remember(&mut seen.waiting, &n.waiting);
        changed |= remember(&mut seen.refused, &n.refused);
        changed |= remember(&mut seen.rejoin, &rejoin);
        let lockstep = n
            .lockstep
            .as_ref()
            .map(|ls| (ls.phase(), ls.catching_up().then(|| ls.ran())));
        changed |= remember(&mut seen.lockstep, &lockstep);
        changed |= remember(&mut seen.campaign_agreement, &campaign_agreement);
        changed
    }

    /// The inexpensive non-network inputs a background update can change.
    fn background_view(&self) -> BackgroundView {
        BackgroundView {
            screen: std::mem::discriminant(&self.shell.screen),
            busy: self.busy,
            game: self.session.as_ref().map(|s| {
                (
                    s.play.world().tick,
                    s.radar_changes(),
                    s.play.messages.len(),
                )
            }),
            campaign_agreement: self.campaign_agreement_snapshot(self.clock),
        }
    }

    /// Feed the output without polling the link or advancing lockstep.
    pub(super) fn background_audio(&mut self, now_ms: i64) {
        if self.shell.screen == Screen::Game && self.session.is_some() {
            self.pump_game_audio(now_ms, None);
        } else {
            self.screen_music(now_ms);
            self.last_audio_pump = Some(now_ms);
        }
    }

    /// Runs lightweight background audio and network work at host time
    /// `now_ms` without submitting a GPU frame. Returns `true` if visible
    /// state changed and a GPU redraw is now warranted.
    pub fn background_pump(&mut self, now_ms: i64) -> bool {
        let before = self.background_view();

        self.clock = now_ms;
        let networked_game = self.shell.screen == Screen::Game
            && self.session.is_some()
            && self.net.as_ref().is_some_and(|n| n.begin.is_some());
        if networked_game {
            self.update_unseen(now_ms);
        } else {
            if self.net.is_some() {
                self.pump_network(now_ms);
            }
            self.tick_campaign_end(now_ms);
            if self.shell.screen == Screen::Game
                && let Some(s) = self.session.as_mut()
                && (!self.focused || s.paused)
            {
                s.focused = self.focused;
                self.pacer.reset();
                self.tick_wait = None;
                s.view_still();
            }
            self.background_audio(now_ms);
        }

        self.network_changed() || self.background_view() != before || self.redraw_due(now_ms)
    }

    /// The frame's draw list, and the images that changed (the battlefield
    /// on the CPU when [`Client::cpu_map`], the radar when it moved on).
    /// The screens are laid out in the interface's logical pixels and
    /// drawn at the interface scale; in the game only the sidebar, the
    /// options menu and the notices over the battlefield are (the
    /// battlefield keeps its own pixels).
    pub fn frame(&mut self) -> (DrawList, FrameImages) {
        let (list, mut images, radar_changed) = self.prepare_frame();
        if radar_changed {
            let (w, h) = glasnost_ui::hud::RADAR;
            images
                .changed
                .push((RADAR_IMAGE, w as u32, h as u32, self.radar_sent.clone()));
        }
        (list, images)
    }

    /// Like [`Self::frame`], but the GPU can upload a changed radar
    /// directly from `radar_sent`. The last return value tells it when.
    pub(super) fn prepare_frame(&mut self) -> (DrawList, FrameImages, bool) {
        self.prepare_frame_with_limit(None)
    }

    /// Like [`Self::prepare_frame`], enforcing a device `max_tex` texture
    /// dimension limit (when `Some`) after finalizing layout and before
    /// selecting map render density and composing any CPU fallback map picture.
    pub(super) fn prepare_frame_with_limit(
        &mut self,
        max_tex: Option<u32>,
    ) -> (DrawList, FrameImages, bool) {
        // Only a device frame acknowledges the network view and overlays.
        self.network_changed();
        if let Some(seen) = self.network_view.as_mut() {
            // Same lifetime as client_net's CHAT_SHOWN_MS. Anchor to what
            // was actually drawn, even if a background pump advances the
            // host clock beyond a visible message's expiry.
            seen.chat_expiry = (self.shell.screen == Screen::Game)
                .then(|| {
                    seen.chat
                        .iter()
                        .map(|(at, _)| at + 10_000)
                        .find(|&until| until > self.clock)
                })
                .flatten();
        }
        let frame = self.prepare_frame_for(RadarTarget::Device, max_tex);
        self.snapshot_redraw_pending = false;
        if self.shell.screen == Screen::Game && self.session.is_some() {
            remember(&mut self.drawn_captions, &self.captions);
        } else {
            self.drawn_captions.clear();
        }
        frame
    }

    fn prepare_frame_for(
        &mut self,
        radar: RadarTarget,
        max_tex: Option<u32>,
    ) -> (DrawList, FrameImages, bool) {
        let scale = self.ui_scale();
        let size = scale.ui;
        let hover = self.pointer.map(|p| scale.to_ui(p));
        let mut changed = Vec::new();
        let here = std::mem::discriminant(&self.shell.screen);
        if self.last_screen != Some(here) {
            let left_campaigns =
                self.last_screen == Some(std::mem::discriminant(&Screen::Campaigns));
            // A new screen starts without keyboard focus or leftover scroll.
            self.last_screen = Some(here);
            if left_campaigns {
                self.clear_briefing_image();
                self.stop_campaign_cue();
            }
            self.menu_focus = Focus::new();
            self.campaign.focus = Focus::new();
            self.setup_focus = Focus::new();
            self.net_focus = Focus::new();
            self.settings_focus = Focus::new();
            self.end_focus = Focus::new();
            self.reset_scroll();
            self.touch_box_id = None;
            self.two_finger_pan = None;
            self.touch_radar_id = None;
            self.clear_cameo_press();
            self.hold_toast = None;
            self.pending_typing_scroll = false;
        }
        self.check_keyboard_gesture();
        self.keyboard = self.keyboard_layout();
        let safe = self.effective_safe();
        let list = match &self.shell.screen {
            _ if self.options_open => self.option_frame(hover),
            Screen::Menu if self.remote_review.is_some() => self.remote_review_frame(hover),
            Screen::Menu if self.editor.is_some() => self.mod_manager_frame(hover),
            Screen::Menu => {
                self.reset_scroll();
                let status = if self.busy {
                    format!("{} (working)", self.status)
                } else {
                    self.status.clone()
                };
                let (mut d, t) = menu::view_safe_with_campaigns(
                    size,
                    safe,
                    &status,
                    self.install.is_some(),
                    self.can_quit,
                    hover,
                    match self.active_mod() {
                        Some(m) => menu::ModMenu::Active {
                            name: m.name(),
                            summary: &m.summary,
                        },
                        None if self.offer_mod() => menu::ModMenu::Load,
                        None => menu::ModMenu::Hidden,
                    },
                    self.has_campaigns(),
                );
                self.menu_focus.mark(&mut d, &t);
                self.menu_targets = t;
                d
            }
            Screen::Campaigns => {
                let mut d = self.campaign_frame(size, safe, hover, &mut changed);
                if self.busy {
                    busy_veil(&mut d, size, &self.status);
                }
                d
            }
            Screen::Multiplayer => {
                let mut d = self.net_menu_frame(hover);
                self.net_focus.mark(&mut d, &self.net_targets);
                // design: net (#512): a network game's map still loading after its link went keeps the client at work; the screen says so, as the room's does, rather than ignore every press unseen
                if self.busy {
                    busy_veil(&mut d, size, &self.status);
                }
                d
            }
            Screen::Settings => self.settings_frame(hover),
            Screen::Room => {
                let mut d = self.room_frame(hover);
                self.setup_focus.mark(&mut d, &self.setup_targets);
                if self.busy {
                    busy_veil(&mut d, size, &self.status);
                }
                d
            }
            Screen::Setup => self.setup_frame(size, hover, &mut changed),
            Screen::Game => {
                // Menu scroll was reset on entry. A Watch list fling
                // belongs to this screen and survives drawing its frames.
                let touch_ui = self.touch_seen
                    || size.0 < glasnost_ui::geom::MIN_UI.0
                    || (size.1 < glasnost_ui::geom::MIN_UI.1 && self.display().host_scale > 1.0);
                let display_factor = self.display().factor;
                if let Some(s) = self.session.as_mut() {
                    s.set_touch_ui(touch_ui);
                    s.set_safe_area(safe);
                    match radar {
                        RadarTarget::Snapshot => {
                            // Keep watch zoom synced with layout changes without
                            // clobbering zoom.side or mutating GPU render density.
                            s.sync_watch_texture_limit(max_tex);
                        }
                        RadarTarget::Device => {
                            // CPU fallback downsamples map_rgba() to 1x; avoid
                            // rasterizing HD models at 2x..4x only to discard them.
                            let target_factor = if self.cpu_map { 1 } else { display_factor };
                            s.select_render_scale(max_tex, target_factor);
                        }
                    }
                }
                // The notices over the battlefield, in logical pixels.
                let mut overlay = DrawList::new();
                let map = self.session.as_ref().map_or_else(
                    || glasnost_ui::hud::Layout::new(size).map,
                    Session::overlay_map,
                );
                if let Some(KeyboardBar {
                    bar,
                    done: br,
                    cancel: Some(cr),
                    ..
                }) = self.keyboard
                {
                    overlay.fill(bar, [24, 27, 33, 246]);
                    overlay.fill(Rect::new(0, bar.y, size.0, 1), colour::ACCENT);
                    overlay.text_left_med(
                        Rect::new(
                            safe.left + 10,
                            bar.y,
                            (cr.x - safe.left - 16).max(40),
                            bar.h,
                        ),
                        "In-game chat",
                        colour::DIM,
                    );
                    let hot_c = hover.is_some_and(|p| cr.contains(p));
                    glasnost_ui::widget::button_quiet(&mut overlay, cr, "Cancel", hot_c, true);
                    let hot = hover.is_some_and(|p| br.contains(p));
                    glasnost_ui::widget::button_primary(&mut overlay, br, "Send", hot, true, 1);
                }
                self.draw_files(&mut overlay, size, safe, hover);
                match self.session.as_mut() {
                    Some(s) => {
                        s.tool_tips = self.settings.tool_tips;
                        // design: render (#120) the pointer is picked once in the frame
                        s.begin_frame();
                        s.update_marks();
                        s.update_cursor(&mut self.painter);
                        s.update_status_glyphs(&mut self.painter);
                        let map_img_size = if self.cpu_map {
                            let v = s.view();
                            let (cw, ch, rgba) = if let Some(limit) = max_tex {
                                super::window::fit_cpu_rgba_to_limit(
                                    v.size.0,
                                    v.size.1,
                                    s.map_rgba(),
                                    limit,
                                )
                            } else {
                                (v.size.0, v.size.1, s.map_rgba())
                            };
                            changed.push((MAP_IMAGE, cw, ch, rgba));
                            (cw as i32, ch as i32)
                        } else {
                            let v = s.view();
                            (v.size.0 as i32, v.size.1 as i32)
                        };
                        // spec: S-0410 claim 16. A group press can change
                        // the picture before the next tick, as can a direct
                        // edit to the radar, world or watched player's sight.
                        let (world, sight) = s
                            .watch_radar_revision()
                            .unwrap_or_else(|| (s.play.game.revision(), 0));
                        let key = RadarKey {
                            tick: s.play.game.world.tick,
                            changes: s.radar_changes(),
                            picture: s.radar.as_ref().map(|r| r.picture_revision()),
                            world,
                            local: s.play.local,
                            sight,
                        };
                        let mut radar_changed = false;
                        if let RadarTarget::Snapshot = radar {
                            if self.cpu_radar_key != Some(key) && s.radar.is_some() {
                                let (w, h) = glasnost_ui::hud::RADAR;
                                let image =
                                    self.cpu_images.entry(RADAR_IMAGE).or_insert_with(|| {
                                        CpuImage {
                                            w,
                                            h,
                                            rgba: Vec::new(),
                                        }
                                    });
                                if self.radar_key == Some(key) {
                                    image.rgba.clone_from(&self.radar_sent);
                                } else {
                                    s.radar_rgba_into(&mut image.rgba);
                                }
                                self.cpu_radar_key = Some(key);
                            }
                        } else if self.radar_key != Some(key) && s.radar.is_some() {
                            // A snapshot may already have composed this view. Keep
                            // the device's last upload intact for the pixel comparison.
                            if self.cpu_radar_key == Some(key)
                                && let Some(image) = self.cpu_images.get(&RADAR_IMAGE)
                            {
                                self.radar_buf.clone_from(&image.rgba);
                            } else {
                                s.radar_rgba_into(&mut self.radar_buf);
                            }
                            // design: render (#137) (an unchanged picture is not sent again)
                            if self.radar_key.is_none() || self.radar_buf != self.radar_sent {
                                std::mem::swap(&mut self.radar_sent, &mut self.radar_buf);
                                radar_changed = true;
                            }
                            self.radar_key = Some(key);
                        }
                        self.painter.set_image_hd(MAP_IMAGE, map_img_size, false);
                        self.painter
                            .set_image_size(RADAR_IMAGE, glasnost_ui::hud::RADAR);
                        // The session scales its own interface layer.
                        let list = s.draw_with_notices(overlay, |ui, space| {
                            let area = space.unwrap_or(map);
                            let strip = space.is_some() && area.h < 320;
                            let chat = if strip {
                                self.captions.draw_in_strip(ui, area)
                            } else {
                                area
                            };
                            if let Some(net) = &self.net {
                                net.overlay(ui, chat, size, self.clock, space.is_some());
                            }
                            if !strip {
                                self.captions.draw(ui, area);
                            }
                        });
                        s.end_frame();
                        self.pending_typing_scroll = false;
                        let cleared = match radar {
                            RadarTarget::Device => std::mem::take(&mut self.pending_cleared_images),
                            RadarTarget::Snapshot => Vec::new(),
                        };
                        return (list, FrameImages { changed, cleared }, radar_changed);
                    }
                    None => {
                        // Loading the map.
                        let mut d = DrawList::new();
                        busy_veil(&mut d, size, &self.status);
                        d
                    }
                }
            }
            Screen::End(end) => {
                let (mut d, t, metrics) = end.view_safe(size, safe, hover, self.screen_scroll);
                self.end_focus.mark(&mut d, &t);
                self.end_targets = t;
                self.update_scroll_metrics(metrics);
                d
            }
        };
        let mut list = list;
        if let Some(KeyboardBar { bar, done: br, .. }) = self.keyboard {
            let (hint, label): (String, &str) = match self.shell.screen {
                Screen::Menu if self.mod_catalog_typing() => match self.catalog.focus {
                    Some(catalog::CatalogFocus::Search) => ("Catalog search".to_owned(), "Done"),
                    Some(catalog::CatalogFocus::FeedUrl) => ("Catalog feed URL".to_owned(), "Done"),
                    None => ("Text input".to_owned(), "Done"),
                },
                Screen::Room => ("Room chat".to_owned(), "Send"),
                Screen::Setup if self.generation.open => ("Map seed".to_owned(), "Preview"),
                Screen::Setup if self.shell.picker.open && self.shell.picker.typing => {
                    let total = self.map_list.entries().len();
                    let (_, _, rows) = self.map_list.rows(&self.shell.picker.query);
                    (format!("{} of {} maps", rows.len(), total), "Done")
                }
                Screen::Setup => ("Map search".to_owned(), "Done"),
                Screen::Multiplayer => match self.netform.focus {
                    Some(NetField::Name) => ("Your name".to_owned(), "Done"),
                    Some(NetField::Relay) => ("Relay address".to_owned(), "Done"),
                    Some(NetField::Code) => ("Room code".to_owned(), "Done"),
                    None => ("Text input".to_owned(), "Done"),
                },
                _ => ("Text input".to_owned(), "Done"),
            };
            list.fill(bar, [24, 27, 33, 246]);
            list.fill(Rect::new(0, bar.y, size.0, 1), colour::ACCENT);
            list.text_left_med(
                Rect::new(
                    safe.left + 10,
                    bar.y,
                    (br.x - safe.left - 16).max(40),
                    bar.h,
                ),
                &hint,
                colour::DIM,
            );
            let hot = hover.is_some_and(|p| br.contains(p));
            glasnost_ui::widget::button_primary(&mut list, br, label, hot, true, 1);
        }
        self.draw_files(&mut list, size, safe, hover);
        let mut out = DrawList::new();
        out.scaled(scale, list);
        self.pending_typing_scroll = false;
        let cleared = match radar {
            RadarTarget::Device => std::mem::take(&mut self.pending_cleared_images),
            RadarTarget::Snapshot => Vec::new(),
        };
        (out, FrameImages { changed, cleared }, false)
    }

    /// A new GPU device draws the frames from now on (the first, or one
    /// rebuilt after a loss): it holds none of what was uploaded, so the
    /// palettes, the sprite atlas and the radar image are sent again with
    /// the next frame (design: render (#100)).
    pub fn new_device(&mut self) {
        self.painter.dirty = true;
        self.painter.atlas.touch();
        self.painter.touch_icon_pages();
        self.radar_key = None;
        self.previews.forget_upload();
        self.campaign.uploaded_art = None;
    }

    /// Keeps the running game's enhanced voxel images to what a renderer
    /// whose direct-colour atlas may take `atlas` bytes has room for.
    pub fn fit_poses(&mut self, atlas: u64) {
        if let Some(live) = self.session.as_mut().and_then(|s| s.loaded.live.as_mut()) {
            live.fit_poses(atlas);
        }
    }

    /// Gives the painter an atlas of `side` × `side`, the device's sprite
    /// atlas side, from now on (design: render (#103)). A painter of
    /// another side is replaced: the running game's art is registered in
    /// the new one, and its cursor frames and status glyphs come back as
    /// they are next drawn. Nothing changes when the side is the same.
    pub fn fit_atlas(&mut self, side: u32) {
        self.atlas_side = side;
        if self.painter.atlas.size() == side {
            return;
        }
        log::info!("the sprite atlas is {side} × {side} on this device");
        self.painter = Painter::with_side(side);
        if let Some(s) = self.session.as_mut() {
            s.register_art(&mut self.painter);
        }
    }

    /// The setup values as the screens show them: with the colour-blind
    /// swatches when the person asked for them.
    fn shown_setup_rules<'a>(
        &'a self,
        rules: &'a ui_setup::SetupRules,
    ) -> &'a ui_setup::SetupRules {
        if self.settings.colour_blind {
            self.blind_rules.as_deref().unwrap_or(rules)
        } else {
            rules
        }
    }

    /// The whole frame drawn on the CPU (tests and local snapshots).
    pub fn frame_rgba(&mut self) -> Vec<u8> {
        // Drawing can advance animation deadlines, settle a deferred
        // scene or reveal a field. Preserve a due device frame across
        // any number of snapshots without waking an idle window.
        self.snapshot_redraw_pending |= self.redraw_due(self.clock);
        // A setup/campaign snapshot needs its own preview/art and cannot count
        // as having uploaded that image to the device.
        if self.shell.screen == Screen::Setup {
            self.previews.forget_upload();
        }
        let saved_briefing_art = (self.shell.screen == Screen::Campaigns)
            .then(|| self.campaign.uploaded_art.take())
            .flatten();
        let (list, images, _) = self.prepare_frame_for(RadarTarget::Snapshot, None);
        if self.shell.screen == Screen::Setup {
            self.previews.forget_upload();
        }
        if self.shell.screen == Screen::Campaigns {
            self.campaign.uploaded_art = saved_briefing_art;
        }
        for (id, w, h, rgba) in images.changed {
            self.cpu_images.insert(
                id,
                CpuImage {
                    w: w as i32,
                    h: h as i32,
                    rgba,
                },
            );
        }
        let quads = self.painter.quads(&list);
        self.painter.reference(&quads, &self.cpu_images, self.size)
    }

    /// The end screen shown, if any.
    pub fn end(&self) -> Option<&End> {
        match &self.shell.screen {
            Screen::End(e) => Some(e),
            _ => None,
        }
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

fn busy_veil(d: &mut DrawList, size: (i32, i32), status: &str) {
    d.fill(Rect::new(0, 0, size.0, size.1), colour::VEIL);
    d.text_centred(
        Rect::new(0, size.1 / 2 - 8, size.0, 16),
        status,
        colour::TEXT,
    );
}

/// Compare complete values so edits to a full chat or caption list
/// stay visible without cloning unchanged data on every pump or frame.
fn remember<T: Clone + Eq>(previous: &mut T, current: &T) -> bool {
    if previous == current {
        return false;
    }
    previous.clone_from(current);
    true
}

#[derive(Default)]
struct NetworkView {
    sharing: Option<glasnost_ui::netmenu::share::Stage>,
    connecting: bool,
    status: (String, bool),
    started: bool,
    room: Option<glasnost_net::lobby::RoomView>,
    note: Option<(String, bool)>,
    chat: Vec<(i64, glasnost_ui::chat::Line)>,
    chat_expiry: Option<i64>,
    waiting: Option<String>,
    refused: Option<String>,
    rejoin: Option<String>,
    lockstep: Option<(glasnost_net::Phase, Option<u32>)>,
    campaign_agreement: Option<campaign::CampaignAgreementSnapshot>,
}

#[derive(PartialEq, Eq)]
struct BackgroundView {
    screen: std::mem::Discriminant<Screen>,
    busy: bool,
    game: Option<(i32, u64, usize)>,
    campaign_agreement: Option<campaign::CampaignAgreementSnapshot>,
}

/// What a pressed key does in a running game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    /// Opens the in-game options menu.
    Options,
    /// A key command of S-0213 table T2.
    Command(KeyCommand),
    /// The cheer command.
    Cheer,
    /// Save a pathing report (M8 A4, our own diagnostics).
    PathReport,
    /// Mark the moment for the pathing report (M8 A4).
    Mark,
    /// Trace what is drawn under the pointer (#442, our own diagnostics).
    Trace,
    /// The type-select role (S-0214 claim 12), held or pressed.
    TypeSelect,
    /// The route-mode key (S-0213 claims 16 and 22).
    RouteMode,
    /// Held with a digit, makes that control group (the web stand-in
    /// for Ctrl+digit; design, M8 A4 round 5 seams).
    MakeGroup,
}

/// The key bindings of a fresh profile (S-0213 claims 22 and 23).
pub fn bound(k: Key) -> Option<Bound> {
    bound_with(&Bindings::default(), k)
}

/// What a pressed key does under the person's bindings (the settings
/// screen's choices; [`bound`] is a fresh profile).
pub fn bound_with(b: &Bindings, k: Key) -> Option<Bound> {
    if let Key::Char(c) = k {
        return b.action(c).map(|a| match a {
            Action::Stop => Bound::Command(KeyCommand::Stop),
            Action::Scatter => Bound::Command(KeyCommand::Scatter),
            Action::Guard => Bound::Command(KeyCommand::Guard),
            Action::Deploy => Bound::Command(KeyCommand::Deploy),
            Action::Cheer => Bound::Cheer,
            Action::PathReport => Bound::PathReport,
            Action::Mark => Bound::Mark,
            Action::Trace => Bound::Trace,
            Action::TypeSelect => Bound::TypeSelect,
            Action::RouteMode => Bound::RouteMode,
            Action::MakeGroup => Bound::MakeGroup,
        });
    }
    match k {
        // spec: S-0213 claim 23 (Escape opens the in-game options menu, reserved for it; closing keys are not specified, so the menu closes through its return control)
        Key::Escape => Some(Bound::Options),
        // spec: S-0213 claim 22 (fresh-profile bindings: S stop, X scatter, G guard, D deploy, C cheer, acting on key press)
        Key::Char('s') => Some(Bound::Command(KeyCommand::Stop)),
        Key::Char('x') => Some(Bound::Command(KeyCommand::Scatter)),
        Key::Char('g') => Some(Bound::Command(KeyCommand::Guard)),
        Key::Char('d') => Some(Bound::Command(KeyCommand::Deploy)),
        Key::Char('c') => Some(Bound::Cheer),
        _ => None,
    }
}

#[path = "client_campaign.rs"]
pub(super) mod campaign;

#[path = "client_records.rs"]
mod records;
pub(super) use records::{Answer as FileAnswer, FileDialog, FileRequest};
pub use records::{MatchJob, MatchResult};

#[path = "client_net.rs"]
mod net;

#[path = "client_settings.rs"]
mod settings_screen;

/// Mobile text bridge tag distinct from search, multiplayer and chat.
pub(super) const MAP_SEED_FIELD: u8 = 7;

/// Mobile text bridge tag for the Mod Manager catalog search field.
pub(super) const MOD_CATALOG_SEARCH_FIELD: u8 = 8;

/// Mobile text bridge tag for the Mod Manager custom catalog feed URL field.
pub(super) const MOD_CATALOG_FEED_FIELD: u8 = 9;

#[path = "client_generation.rs"]
mod generation;
pub use generation::{Generated, Generation};

#[path = "client_mod_catalog.rs"]
mod catalog;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use catalog::ModSaveTracker;
pub use catalog::{
    CatalogMeta, PersistNotice, RemoteModError, RemoteModRequest, VerifiedRemoteMod,
};

#[path = "client_mod_manager.rs"]
mod manager;

#[path = "client_mods.rs"]
mod packages;
pub use packages::{Import, Imported, ModChoice};

#[cfg(not(target_arch = "wasm32"))]
#[path = "client_mod_check.rs"]
pub mod mod_check;

#[path = "client_maps.rs"]
mod maps;
pub use maps::PREVIEW_IMAGE;

pub use net::{BUILD, PairReport, test_build};

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_net_tests.rs"]
mod net_tests;

#[cfg(test)]
#[path = "client_mod_action_tests.rs"]
mod mod_action_tests;

#[cfg(test)]
#[path = "client_mod_hud_tests.rs"]
mod client_mod_hud_tests;

#[cfg(test)]
#[path = "client_upgrade_tests.rs"]
mod upgrade_tests;

#[cfg(test)]
#[path = "client_command_tests.rs"]
mod command_tests;

#[cfg(test)]
#[path = "client_access_tests.rs"]
mod access_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_generation_tests.rs"]
mod generation_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_mod_tests.rs"]
mod mod_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_mod_catalog_tests.rs"]
mod mod_catalog_tests;

#[cfg(test)]
#[path = "client_maps_tests.rs"]
mod maps_tests;

#[cfg(test)]
#[path = "client_music_tests.rs"]
mod music_tests;

#[cfg(test)]
#[path = "client_play_notes_tests.rs"]
mod play_notes_tests;

#[cfg(test)]
#[path = "client_watch_tests.rs"]
mod watch_tests;

#[cfg(test)]
#[path = "client_name_tip_tests.rs"]
mod name_tip_tests;

#[cfg(test)]
#[path = "client_pointing_tests.rs"]
mod pointing_tests;

#[cfg(test)]
#[path = "client_sidebar_tip_tests.rs"]
mod sidebar_tip_tests;

#[cfg(test)]
#[path = "client_touch_tests.rs"]
mod touch_tests;

#[cfg(test)]
#[path = "client_mobile_tests.rs"]
mod mobile_tests;

#[cfg(test)]
#[path = "client_pointer_left_tests.rs"]
mod pointer_left_tests;

#[cfg(test)]
#[path = "client_display_tests.rs"]
mod display_tests;

#[cfg(test)]
#[path = "client_render_perf_tests.rs"]
mod render_perf_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_gpu_frame_tests.rs"]
mod gpu_frame_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "client_glow_tests.rs"]
mod glow_tests;

#[cfg(test)]
#[path = "client_radar_tests.rs"]
mod radar_tests;

#[cfg(test)]
pub(super) mod idle_loop_tests {
    use super::*;
    use crate::game::captions::CAPTION_MS;
    use crate::game::play::{CLOCK_MS, MESSAGE_CLOCKS};
    use crate::game::session::cache_and_deadline_tests::{blinking_countdown, select_rally};
    use crate::game::status_font::StatusFont;
    use glasnost_audio::events::Audio;
    use glasnost_audio::mixer::{InstanceId, Mixer, Where};
    use glasnost_audio::music::{
        Load, MENU_TRACK, MemoryTracks, Music, MusicDatabase, MusicSettings, TrackSource,
    };
    use glasnost_audio::output::{NullOutput, Output, OutputState};
    use glasnost_audio::stand::Stand;
    use glasnost_fmt::pcm::Pcm;
    use std::{cell::RefCell, rc::Rc};

    struct PendingSource;
    impl TrackSource for PendingSource {
        fn open(&mut self, _k: usize) -> Load {
            Load::Pending
        }
        fn poll(&mut self) -> Load {
            Load::Pending
        }
    }

    type Samples = Rc<RefCell<Vec<i16>>>;

    #[derive(Default)]
    struct RunningOutput {
        waiting: bool,
        samples: Samples,
    }

    impl Output for RunningOutput {
        fn rate(&self) -> u32 {
            8_000
        }
        fn pump(&mut self, mixer: &mut Mixer) {
            if !self.waiting {
                let mut block = [0; 400 * 2];
                mixer.render(&mut block);
                self.samples.borrow_mut().extend_from_slice(&block);
            }
        }
        fn resume(&mut self) {
            self.waiting = false;
        }
        fn state(&self) -> OutputState {
            if self.waiting {
                OutputState::WaitingForGesture
            } else {
                OutputState::Running
            }
        }
    }

    fn menu_db(entry: &str) -> MusicDatabase {
        let mut warnings = Vec::new();
        let ini = format!("[Themes]\n1={entry}\n[{entry}]\nNormal=no\n");
        let doc = glasnost_ini::Document::parse(
            ini.as_bytes(),
            glasnost_ini::Quirks::default(),
            &mut warnings,
        );
        MusicDatabase::from_ini(&doc)
    }

    fn running_audio() -> Audio {
        Audio::new(Box::new(RunningOutput::default()))
    }

    fn recording_audio() -> (Audio, Samples) {
        let output = RunningOutput::default();
        let samples = Rc::clone(&output.samples);
        (Audio::new(Box::new(output)), samples)
    }

    pub(in crate::game) fn menu_music_audio() -> Audio {
        let db = menu_db(MENU_TRACK);
        let avail = vec![true; db.len()];
        let music = Music::new(db, avail, MusicSettings::default(), Box::new(PendingSource));
        let mut audio = running_audio();
        audio.set_music(Some(music));
        audio.main_menu_music();
        audio
    }

    fn ready_intro(audio: Audio) -> Audio {
        intro(audio, 600)
    }

    pub(in crate::game) fn recorded_intro() -> (Audio, Samples) {
        let (audio, samples) = recording_audio();
        (intro(audio, 8_000), samples)
    }

    fn intro(mut audio: Audio, frames: usize) -> Audio {
        let db = menu_db(MENU_TRACK);
        let mut tracks = MemoryTracks::new();
        tracks.insert(
            0,
            Pcm::synthetic_tone(8_000, 1, frames, 40, 8_000, 1).to_wav(),
        );
        let avail = tracks.present(db.len());
        audio.set_music(Some(Music::new(
            db,
            avail,
            MusicSettings::default(),
            Box::new(tracks),
        )));
        audio.main_menu_music();
        assert!(audio.mixer().has_music());
        audio
    }

    fn minimal_install() -> Install {
        let file = FileRef {
            archive: glasnost_vfs::ArchiveId(0),
            entry: glasnost_fmt::mix::MixEntry {
                id: 1,
                offset: 0,
                size: 0,
            },
        };
        Install {
            setup: ui_setup::SetupRules {
                money: 2000,
                money_range: (1000, 5000, 100),
                units: 3,
                units_range: (1, 9),
                bases: true,
                flags: [false, true, true, true, true],
                game_speed: 3,
                countries: vec!["Alphaland".into(), "Betaland".into()],
                country_names: Vec::new(),
                mod_ais: Vec::new(),
                colours: vec![[200, 0, 0, 255]; 8],
            },
            maps: vec![(
                glasnost_convert::find::Listing {
                    file,
                    archive: "synthetic".into(),
                    name: "synthetic".into(),
                    theater: "x".into(),
                    multiplayer: true,
                },
                ui_setup::MapEntry {
                    label: "synthetic".into(),
                    starts: 2,
                },
            )],
            map_hashes: vec!["map-synthetic".into()],
            map_info: Vec::new(),
            rules_hash: glasnost_ai::fixture::rules().hash.clone(),
            names: Default::default(),
            sounds: None,
            speech: None,
            bank: Default::default(),
            cursor_palette: Default::default(),
            strings: None,
            music: None,
            summary: "synthetic".into(),
        }
    }

    pub(super) fn test_status_font() -> StatusFont {
        let mut f = glasnost_fmt::fnt::Font::empty(2, 7, 9);
        for c in 32u16..=126 {
            let j = f.push_glyph(4, &["#########", "#", "#"]);
            f.map_unit(c, Some(j));
        }
        StatusFont::new(f).expect("capital X is mapped")
    }

    fn started_client(speed: u8) -> Client {
        let mut setup = glasnost_ai::fixture::setup(7);
        setup.houses[0].ai = false;
        started_client_with(speed, &setup)
    }

    fn started_client_with(speed: u8, setup: &glasnost_sim::world::GameSetup) -> Client {
        let mut c = Client::new();
        let rules = glasnost_ai::fixture::rules();
        let map = glasnost_ai::fixture::map();
        let cat = glasnost_ai::fixture::catalogue();
        let loaded = crate::mapview::load::Loaded::bare(map, rules, cat, setup).unwrap();
        let mut s = Session::bare(loaded, "idle-test".into(), None).unwrap();
        s.speed = speed;
        c.session = Some(s);
        c.shell.screen = Screen::Game;
        c
    }

    #[test]
    fn local_lua_file_reaches_the_match_and_reports_a_fault_only_once() {
        use glasnost_ai::lua::{self, Fault, Program};
        use glasnost_sim::world::AiSeat;

        let mut setup = glasnost_ai::fixture::setup(7);
        setup.ai = vec![
            AiSeat {
                script: lua::ID,
                ..AiSeat::DEFAULT
            },
            AiSeat::DEFAULT,
        ];
        let mut c = started_client_with(4, &setup);
        let session = c.session.take().unwrap();
        c.lua_ai = Some(Program::compile("order.stop({})").unwrap());
        c.done(Done::Started(
            Vfs::default(),
            Box::new(Ok(session)),
            SoundBank::new(),
        ));
        let play = &mut c.session.as_mut().unwrap().play;
        let initial = play.capture.snapshots().next().unwrap();
        assert_eq!(initial.ticks_run, 0);
        let from_report = glasnost_ai::game::Game::load_with_lua(
            &initial.bytes,
            glasnost_ai::fixture::rules(),
            glasnost_ai::fixture::catalogue(),
            c.lua_ai.as_ref(),
        )
        .unwrap();
        assert_eq!(from_report.state_hash(), play.game.state_hash());
        play.status_font = Some(test_status_font());
        play.status_width = 1000;
        for _ in 0..60 {
            play.step();
        }
        assert_eq!(play.game.world.tick, 60);
        assert_eq!(
            play.game.lua_faults().collect::<Vec<_>>(),
            [(HouseId(0), Fault::Request)]
        );
        assert_eq!(
            play.messages
                .iter()
                .filter(|m| m.text().starts_with("Lua AI stopped for player 1"))
                .count(),
            1
        );
    }

    thread_local! {
        static TEST_LINK_STATE: std::cell::RefCell<crate::game::link::LinkState> =
            const { std::cell::RefCell::new(crate::game::link::LinkState::Connecting) };
        static TEST_LINK_SENT: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
        static TEST_LINK_REPLY: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
    }

    pub(in crate::game) fn take_relay_packet() -> Option<glasnost_net::lobby::ToRelay> {
        use glasnost_net::lobby::wire;
        TEST_LINK_SENT
            .take()
            .map(|bytes| wire::decode(&bytes).unwrap())
    }

    struct MockLink;

    impl crate::game::link::Link for MockLink {
        fn send(&mut self, bytes: Vec<u8>) {
            TEST_LINK_SENT.set(Some(bytes));
        }

        fn recv(&mut self) -> Option<Vec<u8>> {
            TEST_LINK_REPLY.take()
        }

        fn state(&self) -> crate::game::link::LinkState {
            TEST_LINK_STATE.with(|s| s.borrow().clone())
        }

        fn close(&mut self) {}
    }

    fn connect_mock(_url: &str) -> Box<dyn crate::game::link::Link> {
        Box::new(MockLink)
    }

    // spec: S-0009 claim 24. A snapshot only receives pixels for the CPU.
    #[test]
    fn setup_snapshot_does_not_consume_a_new_devices_preview_upload() {
        let mut install = access_tests::install();
        let map = glasnost_convert::map::synth::MapText {
            ini: "[Preview]\nSize=0,0,1,1\n".into(),
            preview: Some(vec![1, 2, 3]),
            ..Default::default()
        };
        install
            .map_info
            .push(install::map_info_of(&glasnost_ini::Document::parse(
                map.text().as_bytes(),
                Default::default(),
                &mut Vec::new(),
            )));
        let mut c = Client::new();
        c.resize((800, 600));
        c.done(Done::Prepared(Vfs::default(), Ok(Box::new(install))));
        c.menu_press(MenuHit::Skirmish);
        c.update(0);
        let first = c.frame().1.changed;
        assert_eq!(first, [(maps::PREVIEW_IMAGE, 1, 1, vec![1, 2, 3, 255])]);
        c.new_device();
        let _ = c.frame_rgba();
        assert_eq!(c.cpu_images[&maps::PREVIEW_IMAGE].rgba, first[0].3);
        assert_eq!(c.frame().1.changed, first);
        assert!(c.frame().1.changed.is_empty());
    }

    // nocite: compact touch scrolling. The finger moves by 20 px in 10 ms,
    // then rests for 80 ms, short enough for the release to start a fling.
    fn release_scroll(c: &mut Client, start: Point, redraw_while_held: bool) {
        let end = Point::new(start.x, start.y - 20);
        c.touch(touch::Phase::Start, 1, start, 0, Modifiers::default());
        c.touch(touch::Phase::Move, 1, end, 10, Modifiers::default());
        c.update(10);
        let _ = c.frame();
        if redraw_while_held {
            c.update(88);
            let _ = c.frame();
        }
        c.touch(touch::Phase::End, 1, end, 90, Modifiers::default());
        assert!(c.needs_redraw());
    }

    #[test]
    fn compact_fling_counts_only_elapsed_time_since_release() {
        for redraw_while_held in [false, true] {
            let mut c = access_tests::client((360, 700), 100);
            c.open_settings(false);
            c.settings_show_keys = true;
            let _ = c.frame();
            assert!(c.scroll_metrics.max_scroll() > 200);
            let start = c.scroll_metrics.viewport.centre();
            release_scroll(&mut c, start, redraw_while_held);
            assert_eq!(c.screen_scroll, 20);
            c.update(92);
            assert_eq!(c.screen_scroll, 24);
            c.update(92);
            assert_eq!(c.screen_scroll, 24, "no time passed");
            let max = c.scroll_metrics.max_scroll();
            c.screen_scroll = max - 1;
            c.update(96);
            assert_eq!(c.screen_scroll, max);
            assert!(!c.needs_redraw(), "the edge stops the fling");
        }
    }

    #[test]
    fn watch_fling_keeps_moving_across_rendered_frames() {
        use super::access_tests::{session, session_mut};
        let mut setup = glasnost_ai::fixture::setup(7);
        setup.houses.resize(8, setup.houses[0].clone());
        for (i, h) in setup.houses.iter_mut().enumerate() {
            h.ai = true;
            h.start = Some((i % 4) as u32);
        }
        let mut c = started_client_with(4, &setup);
        c.cpu_map = false;
        c.resize((393, 852));
        session_mut(&mut c).compact.drawer_open = true;
        let _ = c.frame();
        let metrics = session(&c).watch_scroll_metrics;
        assert!(metrics.max_scroll() > 40);
        release_scroll(&mut c, metrics.viewport.centre(), false);
        let mut before = session(&c).watch_scroll;
        for now in [92, 96] {
            c.update(now);
            let _ = c.frame();
            let after = session(&c).watch_scroll;
            assert!(before < after && after < metrics.max_scroll());
            assert!(c.needs_redraw());
            before = after;
        }
        let p = metrics.viewport.centre();
        let mods = Modifiers::default();
        c.touch(touch::Phase::Start, 2, p, 97, mods);
        assert!(!c.needs_redraw(), "the next contact stops the fling");
        let end = Point::new(p.x, p.y - 20);
        c.touch(touch::Phase::Move, 2, end, 107, mods);
        c.touch(touch::Phase::End, 2, end, 110, mods);
        assert!(c.needs_redraw());
        let at_blur = session(&c).watch_scroll;
        c.focus(false);
        c.update_unseen(120);
        assert_eq!(session(&c).watch_scroll, at_blur);
        assert!(!c.needs_redraw());
        c.pointer_moved(p);
        c.wheel_event(WheelDelta::Lines(-1.0));
        assert_eq!(session(&c).watch_scroll, at_blur);
        c.focus(true);
        c.wheel_event(WheelDelta::Lines(-1.0));
        assert!(session(&c).watch_scroll > at_blur);
    }

    // spec: S-0410 claim 1. Switching from an unpowered local radar to
    // the observer overview changes the picture without a world edit.
    #[test]
    fn radar_uploads_the_new_local_view_once_without_a_tick() {
        let mut c = super::access_tests::client((800, 600), 100);
        super::access_tests::start_by_keyboard(&mut c);
        assert!(c.session.as_ref().unwrap().play.local.is_some());
        assert!(!c.prepare_frame().2);
        assert!(
            c.radar_sent
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 0, 0, 255])
        );
        let s = c.session.as_mut().unwrap();
        s.play.local = None;
        let expected = s.radar_rgba().unwrap();
        assert!(expected != c.radar_sent);
        assert!(c.prepare_frame().2);
        assert!(c.radar_sent == expected);
        assert!(!c.prepare_frame().2);
    }

    // spec: S-0410 claims 1, 10 and 16. Direct radar edits bypass the
    // session's group-press counter and can change a picture twice in one tick.
    #[test]
    fn ending_flashes_directly_uploads_the_restored_radar_once() {
        use super::access_tests::{client, own, session_mut, start_by_keyboard};
        use crate::mapview::radar::FlashTimes;
        use glasnost_sim::rules::Kind;
        let mut c = client((800, 600), 100);
        start_by_keyboard(&mut c);
        let vehicle = own(&c, Kind::Vehicle)[0];
        let s = session_mut(&mut c);
        let me = s.play.me();
        let power = &mut s.play.game.world.houses[usize::from(me.0)].econ.radar;
        power.free = true;
        power.available = true;
        s.radar.as_mut().unwrap().set_flash_times(FlashTimes {
            frame: 1,
            combat: 4,
        });
        s.step();
        let normal = s.radar_rgba().unwrap();
        let tick = s.play.world().tick;
        let changes = s.radar_changes();
        assert!(c.prepare_frame().2);
        assert!(c.radar_sent == normal);

        let s = session_mut(&mut c);
        s.radar
            .as_mut()
            .unwrap()
            .start_flashes(&[vehicle], s.play.world());
        let inverted = s.radar_rgba().unwrap();
        assert!(inverted != normal);
        assert!(c.prepare_frame().2);
        assert!(c.radar_sent == inverted);
        assert!(!c.prepare_frame().2);

        let s = session_mut(&mut c);
        s.radar.as_mut().unwrap().end_flashes();
        assert_eq!(s.play.world().tick, tick);
        assert_eq!(s.radar_changes(), changes);
        assert!(s.radar_rgba().unwrap() == normal);
        assert!(c.prepare_frame().2);
        assert!(c.radar_sent == normal);
        assert!(!c.prepare_frame().2);
    }

    // spec: S-0410 claims 1 and 6. Design #439 changes the shroud for a
    // dummy house. Only new pixels or a new device need another upload.
    #[test]
    fn player_radar_uploads_after_same_tick_removal_and_dummy_changes() {
        use super::access_tests::{client, session, session_mut, start_by_keyboard};

        let mut c = client((800, 600), 100);
        start_by_keyboard(&mut c);
        let s = session_mut(&mut c);
        let me = s.play.me();
        let house = usize::from(me.0);
        let power = &mut s.play.game.world.houses[house].econ.radar;
        power.free = true;
        power.available = true;
        s.step();
        let tick = s.play.world().tick;
        let check_upload = |c: &mut Client| {
            let s = session(c);
            assert_eq!(s.play.world().tick, tick);
            let expected = s
                .radar
                .as_ref()
                .unwrap()
                .rgba_composed(s.play.world(), Some(me));
            assert!(c.prepare_frame().2);
            assert!(c.radar_sent == expected);
            assert!(!c.prepare_frame().2);
        };
        check_upload(&mut c);
        let normal = c.radar_sent.clone();

        let radar = session_mut(&mut c).radar.take();
        assert!(!c.prepare_frame().2);
        session_mut(&mut c).radar = radar;
        assert!(!c.prepare_frame().2);
        assert!(c.radar_sent == normal);

        let s = session_mut(&mut c);
        let radar = s.radar.take();
        s.play.game.world.houses[house].econ.setup.dummy = true;
        assert!(!c.prepare_frame().2);
        session_mut(&mut c).radar = radar;
        check_upload(&mut c);
        assert!(c.radar_sent != normal);
        let s = session_mut(&mut c);
        s.play.game.world.houses[house].econ.setup.dummy = false;
        check_upload(&mut c);
        assert!(c.radar_sent == normal);

        // A device lost while the radar was absent has no retained image.
        let radar = session_mut(&mut c).radar.take();
        c.new_device();
        assert!(!c.prepare_frame().2);
        session_mut(&mut c).radar = radar;
        check_upload(&mut c);
    }

    // spec: S-0410 claim 7. A watched player's radar still shows the
    // new location when the world changes between two frames of one tick.
    #[test]
    fn watch_radar_uploads_a_same_tick_move_once() {
        use glasnost_ai::fixture;
        use glasnost_sim::{econ::shroud, rules::Kind, testkit, world::Pos};
        let mut c = super::access_tests::client((800, 600), 100);
        super::watch_tests::start_watch(&mut c);
        let s = c.session.as_mut().unwrap();
        let w = &mut s.play.game.world;
        let id = testkit::spawn(w, Kind::Vehicle, "TRUCK", 1, fixture::at(-3, 0), 0);
        shroud::area_reveal(w, HouseId(0), Pos::centre(fixture::at(0, 0), 0), 12);
        s.watch_number(1);
        assert!(s.watch_radar_revision().is_some());
        let sent = |c: &mut Client| {
            c.frame()
                .1
                .changed
                .into_iter()
                .find(|img| img.0 == RADAR_IMAGE)
                .map(|img| img.3)
        };
        c.new_device();
        let before = sent(&mut c).unwrap();
        let s = c.session.as_mut().unwrap();
        let changes = s.radar_changes();
        s.play.game.world.obj_mut(id).unwrap().pos = Pos::centre(fixture::at(3, 0), 0);
        assert_eq!(s.radar_changes(), changes);
        let expected = s.radar_rgba().unwrap();
        assert!(expected != before);
        assert!(sent(&mut c).unwrap() == expected);
        assert!(sent(&mut c).is_none());
    }

    // spec: S-0410 claims 1 and 6. The reference renderer and the device
    // can ask for the same picture in either order (design #137, #523).
    #[test]
    fn cpu_snapshots_and_device_frames_keep_independent_radar_images() {
        use super::access_tests::{client, session, session_mut};

        let mut c = client((800, 600), 100);
        super::watch_tests::start_watch(&mut c);
        c.cpu_map = true;
        let tick = session(&c).play.world().tick;
        let overview = session(&c).radar_rgba().unwrap();
        c.new_device();
        let (_, images) = c.frame();
        assert!(
            images
                .changed
                .iter()
                .any(|img| img.0 == RADAR_IMAGE && img.3 == overview)
        );
        let _ = c.frame_rgba();
        assert!(c.cpu_images[&RADAR_IMAGE].rgba == overview);
        assert!(!c.prepare_frame().2);

        // Taking a snapshot after a device loss must leave the upload due.
        c.new_device();
        let _ = c.frame_rgba();
        assert!(c.prepare_frame().2);
        assert!(!c.prepare_frame().2);

        // Only the snapshot sees the player. When the device next draws
        // the overview its pixels are unchanged, despite two viewer edits.
        let sent = c.radar_sent.as_ptr();
        let spare = c.radar_buf.as_ptr();
        session_mut(&mut c).watch_number(1);
        let player = session(&c).radar_rgba().unwrap();
        assert!(player != overview);
        let _ = c.frame_rgba();
        assert!(c.cpu_images[&RADAR_IMAGE].rgba == player);
        assert!(c.radar_sent == overview);
        session_mut(&mut c).watch_number(0);
        assert!(!c.prepare_frame().2);
        assert_eq!(c.radar_sent.as_ptr(), sent);
        assert_eq!(c.radar_buf.as_ptr(), spare);
        assert!(c.cpu_images[&RADAR_IMAGE].rgba == player);
        let _ = c.frame_rgba();
        assert!(c.cpu_images[&RADAR_IMAGE].rgba == overview);

        // The same switch left in place does need one upload.
        session_mut(&mut c).watch_number(1);
        let _ = c.frame_rgba();
        assert!(c.cpu_images[&RADAR_IMAGE].rgba == player);
        assert!(c.prepare_frame().2);
        assert_eq!(c.radar_sent.as_ptr(), spare);
        assert!(c.radar_sent == player);
        assert!(!c.prepare_frame().2);

        session_mut(&mut c).watch_number(0);
        assert!(c.prepare_frame().2);
        assert_eq!(c.radar_sent.as_ptr(), sent);
        let _ = c.frame_rgba();
        assert!(c.cpu_images[&RADAR_IMAGE].rgba == overview);
        assert!(!c.prepare_frame().2);
        assert_eq!(session(&c).play.world().tick, tick);
    }

    // design: render (#137, #523). The GPU sees a changed picture by
    // reference, including the forced upload after a device replacement.
    #[test]
    fn gpu_radar_reuses_both_pixel_buffers_across_uploads() {
        let mut c = started_client(4);
        c.cpu_map = false;
        c.update(1_000);
        let (_, images, send) = c.prepare_frame();
        assert!(send);
        assert!(images.changed.is_empty());
        let first = c.radar_sent.as_ptr();
        assert!(!c.prepare_frame().2);
        c.new_device();
        assert!(c.prepare_frame().2);
        let second = c.radar_sent.as_ptr();
        assert_ne!(first, second);
        for expected in [first, second, first] {
            c.new_device();
            assert!(c.prepare_frame().2);
            assert_eq!(expected, c.radar_sent.as_ptr());
        }
        c.new_device();
        let (_, owned) = c.frame();
        let (_, _, _, rgba) = owned
            .changed
            .iter()
            .find(|img| img.0 == RADAR_IMAGE)
            .unwrap();
        assert_eq!(rgba, &c.radar_sent);
    }

    // nocite: our own demand-driven event-loop idle gating
    #[test]
    fn static_silent_menu_sleeps_indefinitely() {
        let mut c = Client::new();
        c.update(1_000);
        let _ = c.frame();
        assert!(!c.needs_redraw());
        assert!(!c.redraw_due(1_000));
        assert!(!c.background_due(1_000));
        assert_eq!(c.next_wake_ms(1_000), None);
        assert_eq!(c.next_background_wake_ms(1_000), None);
    }

    // spec: S-0703 claim 12 (menu track INTRO)
    // nocite: our own background audio pump for off-game screens
    #[test]
    fn static_menu_with_music_pumps_without_gpu_redraws() {
        let mut c = Client::new();
        c.audio = Some(menu_music_audio());
        assert_eq!(
            c.audio.as_ref().unwrap().music().unwrap().playing(),
            Some(0)
        );
        c.update(1_000);
        let _ = c.frame();
        assert!(!c.needs_redraw());
        assert!(!c.redraw_due(1_000));
        assert_eq!(c.next_wake_ms(1_000), Some(20));
        assert!(!c.background_due(1_019));
        assert!(c.background_due(1_020));
        // Background pump services pending menu music and asks for zero GPU frames.
        assert!(!c.background_pump(1_020));
        assert_eq!(c.next_wake_ms(1_020), Some(20));
    }

    // spec: S-0703 claims 9, 11 and 12. Screen tracks depend on output
    // completion and an empty in-game database can never make a pick.
    #[test]
    fn silent_menu_and_empty_game_music_do_not_schedule_wakes() {
        let mut c = Client::new();
        c.audio = Some(ready_intro(Audio::new(Box::new(NullOutput::new(
            8_000, "test",
        )))));
        c.update(1_000);
        assert_eq!(c.audio.as_ref().unwrap().music().unwrap().playing(), None);
        assert_eq!(c.next_wake_ms(1_000), None);

        let mut c = started_client(4);
        let mut a = running_audio();
        a.set_music(Some(Music::new(
            menu_db(""),
            vec![],
            MusicSettings::default(),
            Box::new(MemoryTracks::new()),
        )));
        let s = c.session.as_ref().unwrap();
        a.start(s.play.world(), s.play.local);
        c.audio = Some(a);
        c.update(1_000);
        c.session.as_mut().unwrap().paused = true;
        c.shell.screen = Screen::Settings;
        c.settings_from_game = true;
        c.update(1_010);
        let a = c.audio.as_ref().unwrap();
        assert_eq!(a.stand(), Stand::Menu);
        assert_eq!(a.music().unwrap().phase(), MusicPhase::Armed);
        assert_eq!(c.next_wake_ms(1_010), None);
    }

    // spec: S-0703 claim 12. A browser can still play the menu track
    // after an input gesture resumes the output.
    #[test]
    fn menu_music_waits_for_a_gesture_and_plays_to_completion() {
        let mut c = Client::new();
        c.audio = Some(ready_intro(Audio::new(Box::new(RunningOutput {
            waiting: true,
            ..Default::default()
        }))));
        c.update(1_000);
        assert!(!c.background_pump(1_020));
        assert!(c.audio.as_ref().unwrap().mixer().has_music());
        c.gesture();
        for t in [1_040, 1_060, 1_080] {
            assert!(c.background_due(t));
            assert!(!c.background_pump(t));
        }
        assert_eq!(c.next_wake_ms(1_080), None);
    }

    // spec: S-0703 claim 11. The load itself will replace this player.
    // Cancelling the load drops the reader, even if its file never arrived.
    #[test]
    fn silent_loading_track_waits_for_the_map_and_releases_a_cancelled_reader() {
        let mut c = Client::new();
        let mut a = Audio::new(Box::new(NullOutput::new(8_000, "test")));
        a.set_music(Some(Music::new(
            menu_db(glasnost_audio::music::LOADING_TRACK),
            vec![true],
            MusicSettings::default(),
            Box::new(PendingSource),
        )));
        a.loading_music();
        c.audio = Some(a);
        c.shell.screen = Screen::Game;
        c.busy = true;
        c.update(1_000);
        assert_eq!(c.next_wake_ms(1_000), None);
        c.shell.screen = Screen::Setup;
        c.busy = false;
        assert!(!c.background_pump(1_020));
        assert!(c.audio.as_ref().unwrap().music().is_none());
        assert_eq!(c.next_wake_ms(1_020), None);
    }

    // spec: S-0703 claims 8, 11, 12, 13 (menu/loading/score tracks: pending, playing, finished, failed, absent, and stopping leftover game music)
    // nocite: our own background audio pump wake gating
    #[test]
    fn off_game_menu_music_pending_playing_finished_failed_and_absent() {
        // 1. Playing track via MemoryTracks + RunningOutput pumps until finished, then sleeps.
        let audio = ready_intro(running_audio());
        assert_eq!(audio.music().unwrap().playing(), Some(0));

        let mut c = Client::new();
        c.audio = Some(audio);
        c.update(1_000);
        let _ = c.frame();
        assert!(c.audio.as_ref().unwrap().mixer().has_music());
        assert_eq!(c.next_wake_ms(1_000), Some(20));
        // Second chunk finishes the 600-frame track in the mixer.
        assert!(!c.background_pump(1_020));
        assert!(!c.audio.as_ref().unwrap().mixer().has_music());
        // Next pump runs screen_update(false), transitioning Music to State::Idle.
        assert!(!c.background_pump(1_040));
        assert_eq!(c.audio.as_ref().unwrap().music().unwrap().playing(), None);
        assert_eq!(c.next_wake_ms(1_040), None);
        assert_eq!(c.next_background_wake_ms(1_040), None);

        // 2. Failed track (Load::Failed): Music::phase is Menu, playing() is None -> sleeps.
        let db_fail = menu_db(MENU_TRACK);
        let avail_fail = vec![false; db_fail.len()];
        let mut audio_fail = Audio::new(Box::new(NullOutput::new(8_000, "test")));
        audio_fail.set_music(Some(Music::new(
            db_fail,
            avail_fail,
            MusicSettings::default(),
            Box::new(MemoryTracks::new()),
        )));
        audio_fail.main_menu_music();
        assert_eq!(audio_fail.music().unwrap().phase(), MusicPhase::Menu);
        assert_eq!(audio_fail.music().unwrap().playing(), None);
        let mut cf = Client::new();
        cf.audio = Some(audio_fail);
        cf.update(2_000);
        assert_eq!(cf.next_wake_ms(2_000), None);

        // 3. Absent INTRO entry: Music::phase is Menu, playing() is None -> sleeps.
        let db_absent = menu_db("OTHER");
        let mut audio_absent = Audio::new(Box::new(NullOutput::new(8_000, "test")));
        audio_absent.set_music(Some(Music::new(
            db_absent,
            vec![true],
            MusicSettings::default(),
            Box::new(PendingSource),
        )));
        audio_absent.main_menu_music();
        assert_eq!(audio_absent.music().unwrap().phase(), MusicPhase::Menu);
        assert_eq!(audio_absent.music().unwrap().playing(), None);
        let mut ca = Client::new();
        ca.audio = Some(audio_absent);
        ca.update(3_000);
        assert_eq!(ca.next_wake_ms(3_000), None);

        // 4. Leftover non-Menu music on Menu screen runs a one-shot stop, then sleeps.
        let db_left = menu_db("LOADING");
        let mut audio_left = Audio::new(Box::new(NullOutput::new(8_000, "test")));
        audio_left.set_music(Some(Music::new(
            db_left,
            vec![false],
            MusicSettings::default(),
            Box::new(MemoryTracks::new()),
        )));
        audio_left.loading_music();
        assert_eq!(audio_left.music().unwrap().phase(), MusicPhase::Loading);
        assert_eq!(audio_left.music().unwrap().playing(), None);
        let mut cl = Client::new();
        cl.audio = Some(audio_left);
        cl.last_audio_pump = Some(4_000);
        assert_eq!(cl.next_wake_ms(4_000), Some(20));
        assert!(!cl.background_pump(4_020));
        assert!(cl.audio.as_ref().unwrap().music().is_none());
        assert_eq!(cl.next_wake_ms(4_020), None);
    }

    // spec: S-0701 claim 30 (lost focus stops sound and music), S-0703 claim 13 (settings from game counts as options menu)
    // nocite: our own idle-loop stand-transition pump
    #[test]
    fn settings_without_music_db_transitions_stand_and_sleeps_on_focus_loss() {
        let mut c = started_client(4);
        // Audio exists, but install had no music database (music() == None).
        c.audio = Some(Audio::new(Box::new(NullOutput::new(48_000, "test"))));
        assert!(c.audio.as_ref().unwrap().music().is_none());
        c.update(1_000);
        assert_eq!(c.audio.as_ref().unwrap().stand(), Stand::Play);

        c.shell.screen = Screen::Settings;
        c.settings_from_game = true;
        // Losing focus on in-game Settings without a music DB must still transition
        // audio to Stand::Unfocused rather than spinning on audio_stand_dirty().
        c.focus(false);
        assert!(c.background_due(1_010));
        let _ = c.background_pump(1_010);
        assert_eq!(c.audio.as_ref().unwrap().stand(), Stand::Unfocused);
        assert!(!c.background_due(1_010));
        assert_eq!(c.next_wake_ms(1_010), None);
        assert_eq!(c.next_background_wake_ms(1_010), None);

        // Regaining focus transitions cleanly to Stand::Menu and sleeps again.
        c.focus(true);
        assert!(c.background_due(1_020));
        let _ = c.background_pump(1_020);
        assert_eq!(c.audio.as_ref().unwrap().stand(), Stand::Menu);
        assert_eq!(c.next_wake_ms(1_020), None);
    }

    // spec: S-0201 claims 8 and 9 (options menu and lost focus stop skirmish ticks), S-0701 claim 30 (Stand::Menu and Stand::Unfocused), S-0703 claim 13 (music plays on in options menu)
    #[test]
    fn paused_and_unfocused_skirmish_gate_redraws_and_preserve_music_stand() {
        let mut c = started_client(4);
        c.audio = Some(menu_music_audio());
        c.update(1_000);
        let _ = c.frame();

        // Pause skirmish (options menu open): music plays on Stand::Menu without GPU redraws.
        c.session.as_mut().unwrap().paused = true;
        c.update(1_010);
        let _ = c.frame();
        assert_eq!(c.audio.as_ref().unwrap().stand(), Stand::Menu);
        assert!(!c.needs_redraw());
        assert!(!c.redraw_due(1_010));
        assert_eq!(c.next_wake_ms(1_010), Some(20));
        assert!(!c.background_pump(1_030));
        assert_eq!(c.audio.as_ref().unwrap().stand(), Stand::Menu);

        // Lose focus: background_pump applies Stand::Unfocused immediately, then sleeps.
        c.focus(false);
        assert!(c.background_due(1_035));
        let _ = c.background_pump(1_035);
        assert_eq!(c.audio.as_ref().unwrap().stand(), Stand::Unfocused);
        assert!(!c.needs_redraw());
        assert_eq!(c.next_wake_ms(1_035), None);

        // Silent paused skirmish sleeps in ControlFlow::Wait with zero wakeups.
        c.focus(true);
        c.audio = None;
        c.update(1_050);
        let _ = c.frame();
        assert!(!c.needs_redraw());
        assert_eq!(c.next_wake_ms(1_050), None);
    }

    // spec: S-0701 claim 26. A public edit wakes a silent, paused game
    // until the device receives the changed overlay, even across snapshots.
    #[test]
    fn direct_caption_push_and_clear_wake_an_idle_game_once() {
        let mut c = started_client(4);
        c.session.as_mut().unwrap().paused = true;
        c.update(1_000);
        let _ = c.frame();
        assert_eq!(c.next_wake_ms(1_000), None);

        c.captions.push("BETA", 1_000);
        assert_eq!(c.next_wake_ms(1_000), Some(0));
        assert!(c.background_pump(1_000));
        let _ = c.frame_rgba();
        assert!(c.redraw_due(1_000));
        assert!(c.frame().0.texts().contains(&"BETA"));
        assert!(!c.background_pump(1_000));
        assert_eq!(c.next_wake_ms(1_000), Some(CAPTION_MS as u64));
        assert_eq!(c.next_background_wake_ms(1_000), None);

        c.captions.clear();
        assert_eq!(c.next_wake_ms(1_000), Some(0));
        assert!(c.background_pump(1_000));
        assert!(!c.frame().0.texts().contains(&"BETA"));
        assert!(!c.background_pump(1_000));
        assert_eq!(c.next_wake_ms(1_000), None);
    }

    // spec: S-0701 claim 26. The oldest line is evicted at capacity,
    // but host timestamps need not be in insertion order.
    #[test]
    fn replacing_a_full_caption_list_wakes_for_the_earliest_survivor() {
        let mut c = started_client(4);
        c.session.as_mut().unwrap().paused = true;
        c.update(1_000);
        c.captions.push("ONE", 0);
        c.captions.push("TWO", 600);
        c.captions.push("THREE", 300);
        assert!(c.frame().0.texts().contains(&"ONE"));
        assert_eq!(c.next_visual_deadline_ms(1_000), Some(CAPTION_MS));

        c.captions.push("FOUR", 1_000);
        assert!(c.redraw_due(1_000));
        let (list, _) = c.frame();
        assert!(!list.texts().contains(&"ONE"));
        assert!(list.texts().contains(&"FOUR"));
        assert_eq!(c.next_visual_deadline_ms(1_000), Some(CAPTION_MS + 300));
        assert!(!c.background_pump(CAPTION_MS));
        assert!(c.background_pump(CAPTION_MS + 300));
        assert_eq!(c.captions.texts(), ["TWO", "FOUR"]);
        assert!(!c.frame().0.texts().contains(&"THREE"));
        assert_eq!(c.next_wake_ms(CAPTION_MS + 300), Some(300));
        c.update(CAPTION_MS + 1_000);
        let _ = c.frame();
        assert_eq!(c.next_wake_ms(CAPTION_MS + 1_000), None);
    }

    // spec: S-0201 claims 2 to 4. A timer and its redraw can each arrive
    // late. Small delays must not accumulate, with or without audio feeds.
    #[test]
    fn late_timer_redraws_keep_tick_phase_but_never_catch_up_after_a_stall() {
        for audio in [false, true] {
            let mut c = started_client(2);
            c.cpu_map = false;
            c.audio = audio.then(menu_music_audio);
            let period = ui_setup::period_ms(2);
            let mut now = 0;
            c.update(now);
            let _ = c.frame();
            for cycle in 1..=12 {
                let deadline = cycle * period;
                if audio {
                    now += 20;
                    assert!(c.background_due(now));
                    assert!(!c.background_pump(now));
                }
                assert_eq!(c.next_wake_ms(now), Some((deadline - now) as u64));
                assert!(!c.redraw_due(deadline - 1));
                assert!(c.redraw_due(deadline));
                c.schedule_tick_wait(now, true, false);
                c.schedule_tick_wait(deadline, true, true);
                now = deadline + 1;
                c.update(now);
                let _ = c.frame();
                assert_eq!(
                    i64::from(c.session.as_ref().unwrap().play.world().tick),
                    cycle + 1
                );
            }
            // The timer fired, but the window withheld that frame.
            c.schedule_tick_wait(now, true, false);
            c.schedule_tick_wait(13 * period, true, true);
            c.update(5_000);
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 14);
            assert_eq!(c.sp_tick_deadline_ms(), Some(5_000 + period));
            c.update(5_001);
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 14);
        }
    }

    // spec: S-0201 claims 2 to 4 (tick pacing), S-0701 claim 26 (announcement captions)
    // nocite: our own demand-driven wakeup deadlines and background-only wake API
    #[test]
    fn active_animations_deadlines_and_ticks_wake_promptly() {
        let mut c = Client::new();
        c.update(500);
        assert_eq!(c.next_wake_ms(500), None);

        // Fling velocity wakes immediately, but next_background_wake_ms ignores visual work.
        c.fling = Some(Fling {
            velocity: 120.0,
            last_ms: 500,
        });
        assert!(c.needs_redraw());
        assert_eq!(c.next_wake_ms(500), Some(0));
        assert_eq!(c.next_background_wake_ms(500), None);
        c.fling = None;

        // Pending job wakes immediately.
        c.job = Some(Job::Prepare(
            glasnost_vfs::Vfs::default(),
            Default::default(),
        ));
        assert!(c.needs_redraw());
        c.job = None;

        // Slow-speed active skirmish sleeps until next tick deadline, fast speed stays hot.
        let mut g = started_client(4); // 64 ms period
        g.update(2_000);
        let _ = g.frame();
        assert!(!g.needs_redraw());
        assert_eq!(g.next_wake_ms(2_000), Some(64));
        assert_eq!(g.next_background_wake_ms(2_000), None);
        assert!(!g.redraw_due(2_063));
        assert!(g.redraw_due(2_064));

        // Hold toast & caption deadlines wake on expiry.
        g.session.as_mut().unwrap().paused = true;
        g.update(2_070);
        g.hold_toast = Some(("On hold".into(), 3_020));
        assert_eq!(g.next_wake_ms(2_070), Some(950));
        assert_eq!(g.next_background_wake_ms(2_070), None);
        assert!(g.redraw_due(3_020));
        g.hold_toast = None;

        g.captions.push("UNIT READY", 2_070);
        assert!(g.redraw_due(2_070));
        assert!(g.frame().0.texts().contains(&"UNIT READY"));
        assert_eq!(g.next_wake_ms(2_070), Some(CAPTION_MS as u64));
        assert!(g.redraw_due(2_070 + CAPTION_MS));

        // Speed 1 (16 ms) stays hot to keep vsync fed, while background wake stays None.
        g.session.as_mut().unwrap().paused = false;
        g.session.as_mut().unwrap().speed = 1;
        assert!(g.needs_redraw());
        assert_eq!(g.next_background_wake_ms(2_070), None);
    }

    // spec: S-0213 claim 25 (status lines expire at clock count + 480 on the 16 ms clock across pauses)
    // nocite: our own idle-sleep clock synchronization before input
    #[test]
    fn paused_long_idle_status_message_does_not_expire_immediately() {
        let mut c = started_client(4);
        c.session.as_mut().unwrap().play.status_font = Some(test_status_font());
        c.session.as_mut().unwrap().paused = true;
        c.update(1_000);
        let _ = c.frame();
        assert_eq!(c.next_wake_ms(1_000), None);

        // Sleep paused for > 10 s (longer than MESSAGE_CLOCKS * CLOCK_MS = 7,680 ms),
        // then sync_clock before input creates a status message.
        let woken = 15_000;
        c.sync_clock(woken);
        c.session.as_mut().unwrap().play.say("Marked.");
        c.update(woken);
        let msgs = &c.session.as_ref().unwrap().play.messages;
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].text(), "Marked.");
        assert_eq!(msgs[0].until, woken.div_euclid(CLOCK_MS) + MESSAGE_CLOCKS);
    }

    // nocite: our own mobile keyboard inset scroll handling and demand-driven idle gating
    #[test]
    fn mobile_keyboard_insets_do_not_spin_on_setup_game_or_multiplayer() {
        // 1. Setup map search: keyboard rise never sets pending_typing_scroll; sleeps after frame and dismissal.
        let mut setup = Client::new();
        setup.done(Done::Prepared(
            Vfs::default(),
            Ok(Box::new(minimal_install())),
        ));
        setup.menu_press(MenuHit::Skirmish);
        assert_eq!(setup.shell.screen, Screen::Setup);
        setup.shell.picker.open = true;
        setup.shell.picker.typing = true;
        assert!(setup.typing_text());
        setup.set_insets(SafeArea::ZERO, 260);
        assert!(!setup.pending_typing_scroll);
        assert!(!setup.needs_redraw());
        setup.update(1_000);
        let _ = setup.frame();
        assert!(!setup.needs_redraw());
        assert_eq!(setup.next_wake_ms(1_000), None);
        setup.shell.picker.typing = false;
        setup.set_insets(SafeArea::ZERO, 0);
        assert!(!setup.needs_redraw());
        assert_eq!(setup.next_wake_ms(1_000), None);

        // 2. Game chat: keyboard rise never sets pending_typing_scroll; defensive clear on frame.
        TEST_LINK_STATE.with(|s| *s.borrow_mut() = crate::game::link::LinkState::Open);
        let mut game = started_client(4);
        game.direct = None;
        game.connect = Some(connect_mock);
        game.done(Done::Prepared(
            Vfs::default(),
            Ok(Box::new(minimal_install())),
        ));
        game.net_menu(NetHit::Host);
        game.shell.screen = Screen::Game;
        game.session.as_mut().unwrap().paused = true;
        game.net.as_mut().unwrap().typing = true;
        assert!(game.typing_text());
        game.set_insets(SafeArea::ZERO, 240);
        assert!(!game.pending_typing_scroll);
        assert!(!game.needs_redraw());
        game.update(1_000);
        let _ = game.frame();
        assert!(!game.pending_typing_scroll);
        assert!(!game.needs_redraw());
        game.net.as_mut().unwrap().typing = false;
        game.set_insets(SafeArea::ZERO, 0);
        game.net_leave();
        assert_eq!(game.next_wake_ms(1_000), None);

        // 3. Multiplayer field: keyboard rise schedules one scroll pass, frame consumes it, then sleeps.
        let mut mp = Client::new();
        mp.shell.screen = Screen::Multiplayer;
        mp.netform.focus = Some(NetField::Code);
        assert!(mp.typing_text());
        mp.set_insets(SafeArea::ZERO, 240);
        assert!(mp.pending_typing_scroll);
        assert!(mp.needs_redraw());
        mp.update(1_000);
        let _ = mp.frame();
        assert!(!mp.pending_typing_scroll);
        assert!(!mp.needs_redraw());
        assert_eq!(mp.next_wake_ms(1_000), None);
        mp.netform.focus = None;
        mp.set_insets(SafeArea::ZERO, 0);
        assert!(!mp.pending_typing_scroll);
        assert_eq!(mp.next_wake_ms(1_000), None);

        // A snapshot can scroll a field into view before the device redraw.
        mp.resize((852, 393));
        mp.touch_seen = true;
        mp.netform.focus = Some(NetField::Code);
        mp.set_insets(SafeArea::ZERO, 200);
        assert!(mp.pending_typing_scroll);
        snapshot_repaint(&mut mp, 1_100);
        let field = NetHit::Field(NetField::Code);
        let rect = mp.net_targets.rect_of(&field).unwrap();
        let vp = mp.scroll_metrics.viewport;
        assert!(rect.y >= vp.y && rect.bottom() <= vp.bottom());
        assert_eq!(mp.next_wake_ms(1_100), None);
    }

    fn hosting_client() -> Client {
        let mut c = Client::new();
        c.direct = None;
        c.connect = Some(connect_mock);
        c.done(Done::Prepared(
            Vfs::default(),
            Ok(Box::new(minimal_install())),
        ));
        c.shell.screen = Screen::Multiplayer;
        c.net_menu(NetHit::Host);
        c
    }

    // One human and one computer in a real lockstep session on the mock link.
    pub(in crate::game) fn network_game() -> Client {
        network_game_with_peer(false)
    }

    fn network_game_with_peer(human: bool) -> Client {
        use glasnost_net::lobby::{FromRelay, Room, wire};
        TEST_LINK_STATE.set(crate::game::link::LinkState::Open);
        let mut c = hosting_client();
        c.cpu_map = false;
        let create = wire::decode(&TEST_LINK_SENT.take().unwrap()).unwrap();
        let mut room = Room::create("SYNTH001".into(), 1, &create).unwrap();
        c.net.as_mut().unwrap().room = Some(room.view(1));
        let mut begin = room
            .start(1, 7, Default::default(), 0)
            .unwrap()
            .begin_for(1)
            .unwrap();
        // spec: S-0201 claim 7. Position zero gives speed index six.
        begin.setup.speed = 0;
        if human {
            begin.setup.slots[1].kind = ui_setup::SlotKind::Human;
            begin.slots[1].kind = glasnost_net::SlotKind::Human;
        }
        TEST_LINK_REPLY.set(Some(wire::encode(&FromRelay::Begin(begin))));
        c.update(0);
        super::access_tests::run_start(&mut c);
        assert!(c.net.as_ref().unwrap().lockstep.is_some());
        c
    }

    // spec: S-0201 claims 15 and 16.
    // Exchange both starts, then withhold the other human's first frame.
    fn waiting_for_peer() -> (Client, glasnost_net::Session) {
        use glasnost_net::{Config, Phase};
        let mut c = network_game_with_peer(true);
        let local = c.net.as_mut().unwrap().lockstep.as_mut().unwrap();
        let mut peer =
            glasnost_net::Session::new(Config::new(local.tick_ms()), local.info().clone(), 1, 0)
                .unwrap();
        for bytes in peer.poll(0) {
            local.receive(0, &bytes);
        }
        for bytes in local.poll(0) {
            peer.receive(0, &bytes);
        }
        assert_eq!(peer.phase(), Phase::Running);
        assert_eq!(local.phase(), Phase::Running);
        assert_eq!(local.waiting_for(), [1]);
        (c, peer)
    }

    // Taking multiple snapshots can settle shared drawing state. The device
    // still needs exactly one frame, then it can wait again.
    fn snapshot_repaint(c: &mut Client, now: i64) -> DrawList {
        c.sync_clock(now);
        assert!(c.redraw_due(now));
        for _ in 0..2 {
            let _ = c.frame_rgba();
            assert!(c.redraw_due(now), "snapshot consumed the wake at {now}");
            assert_eq!(c.next_wake_ms(now), Some(0));
        }
        let list = c.frame().0;
        assert!(!c.redraw_due(now));
        list
    }

    // design: render (#138). A deferred tick is due even when its scene
    // was composed for a CPU snapshot. An unchanged snapshot stays quiet.
    #[test]
    fn snapshots_keep_a_deferred_tick_due_but_do_not_wake_an_idle_game() {
        use super::access_tests::{session, session_mut};
        let mut c = started_client(4);
        c.resize((640, 480));
        c.update(0);
        let _ = c.frame();
        c.update_unseen(64);
        assert!(session(&c).frame_owed());
        snapshot_repaint(&mut c, 64);
        assert_eq!(c.next_wake_ms(64), Some(64));
        session_mut(&mut c).paused = true;
        c.update(65);
        let _ = c.frame();
        for now in [65, 66, 20_000] {
            c.sync_clock(now);
            let _ = c.frame_rgba();
            assert_eq!(c.next_wake_ms(now), None);
        }
    }

    // spec: S-0512 claim 18. Check an exact blink and a late one.
    #[test]
    fn snapshots_keep_the_countdown_blink_due() {
        let mut c = Client::new();
        let mut s = blinking_countdown();
        s.paused = true;
        c.session = Some(s);
        c.shell.screen = Screen::Game;
        c.resize((640, 480));
        c.sync_clock(500);
        assert!(c.frame().0.texts().contains(&"0:00"));
        c.sync_clock(999);
        let _ = c.frame_rgba();
        assert_eq!(c.next_wake_ms(999), Some(1));
        assert!(!snapshot_repaint(&mut c, 1_000).texts().contains(&"0:00"));
        assert_eq!(c.next_wake_ms(1_000), Some(1_000));
        assert!(snapshot_repaint(&mut c, 2_035).texts().contains(&"0:00"));
        assert_eq!(c.next_wake_ms(2_035), Some(965));
    }

    // spec: S-0610 claim 11, S-0201 claims 15 and 16. The normal
    // four-millisecond link poll continues through the visual deadline.
    #[test]
    fn snapshots_keep_rally_dashes_due_during_a_peer_wait() {
        let (mut c, _peer) = waiting_for_peer();
        select_rally(access_tests::session_mut(&mut c));
        c.update(20);
        let _ = c.frame();
        assert_eq!(c.next_visual_deadline_ms(20), Some(60));
        for (now, next) in [(60, 120), (155, 180)] {
            snapshot_repaint(&mut c, now);
            assert_eq!(c.next_visual_deadline_ms(now), Some(next));
            assert!(!c.background_pump(now));
            assert_eq!(c.next_wake_ms(now), Some(4));
        }
    }

    // spec: S-0214 claim 22, table C. A select cursor advances one
    // frame, including on a later wake, while lockstep awaits a peer.
    #[test]
    fn snapshots_keep_an_animated_cursor_due() {
        use super::access_tests::{own, session, session_mut};
        let (mut c, _peer) = waiting_for_peer();
        c.update(0);
        let id = own(&c, glasnost_sim::rules::Kind::Vehicle)[0];
        let s = session_mut(&mut c);
        s.play.game.world.orders_blocked_through = s.play.world().tick - 1;
        s.set_test_cursor(504, (8, 8));
        let p = s.play.world().obj(id).unwrap().pos;
        let me = s.play.me();
        glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, p, 8);
        let (x, y) = glasnost_render::projection::project_lifted(p.x, p.y, p.z);
        let (ox, oy) = s.view().origin;
        let map = s.map_rect();
        c.pointer_moved(Point::new(x - ox + map.x, y - oy + map.y));
        let _ = c.frame();
        let first = session(&c).cursor_frame().unwrap();
        assert_eq!(c.next_visual_deadline_ms(0), Some(64));
        snapshot_repaint(&mut c, 64);
        assert_eq!(session(&c).cursor_frame(), Some(first + 1));
        assert_eq!(c.next_visual_deadline_ms(64), Some(128));
        snapshot_repaint(&mut c, 145);
        assert_eq!(session(&c).cursor_frame(), Some(first + 2));
        assert_eq!(c.next_visual_deadline_ms(145), Some(208));
    }

    // spec: S-0111 claim 20 and S-0411 claims 20 and 22.
    #[test]
    fn snapshots_keep_both_tooltip_deadlines_due() {
        use super::access_tests::{session, session_mut};
        use crate::game::name_tip::{LIFETIME_MS, WAIT_MS};
        let (mut c, _peer) = waiting_for_peer();
        let s = session_mut(&mut c);
        s.play.game.world.orders_blocked_through = s.play.world().tick - 1;
        s.play.status_font = Some(test_status_font());
        let options = s.layout().options.centre();
        c.pointer_moved(options);
        let _ = c.frame();
        assert_eq!(c.next_visual_deadline_ms(0), Some(WAIT_MS));
        snapshot_repaint(&mut c, WAIT_MS);
        let expiry = WAIT_MS + LIFETIME_MS;
        assert_eq!(session(&c).name_tip_shown().unwrap().until, expiry);
        assert_eq!(c.next_visual_deadline_ms(WAIT_MS), Some(expiry));
        snapshot_repaint(&mut c, expiry + 1);
        assert!(session(&c).name_tip_shown().is_none());
        assert_eq!(c.next_visual_deadline_ms(expiry + 1), None);
    }

    // spec: S-0701 claim 26, S-0201 claims 15 and 16. Polling a stalled
    // link more often than the audio feed must not defer caption expiry.
    #[test]
    fn direct_caption_expires_once_during_a_peer_wait() {
        let (mut c, _peer) = waiting_for_peer();
        c.captions.push("BETA", 0);
        c.update(CAPTION_MS - 20);
        assert!(c.frame().0.texts().contains(&"BETA"));
        let banner = c.net_banner();
        for now in (CAPTION_MS - 16..CAPTION_MS).step_by(4) {
            assert!(c.background_due(now));
            assert!(!c.background_pump(now));
            assert_eq!(c.next_wake_ms(now), Some(4));
        }
        assert!(c.background_due(CAPTION_MS));
        assert!(c.redraw_due(CAPTION_MS));
        let repaint = c.background_pump(CAPTION_MS);
        assert_eq!(c.net_banner(), banner);
        assert_eq!(c.lockstep().unwrap().waiting_for(), [1]);
        assert!(c.captions.texts().is_empty());
        assert!(repaint, "the displayed caption expired");
        assert!(c.redraw_due(CAPTION_MS));
        assert!(!c.frame().0.texts().contains(&"BETA"));
        assert!(!c.redraw_due(CAPTION_MS));
        assert_eq!(c.next_wake_ms(CAPTION_MS), Some(4));
        assert!(!c.background_pump(CAPTION_MS + 4));
    }

    // spec: S-0201 claims 15 and 16, S-0512 claim 18, S-0610 claim 11.
    #[test]
    fn client_peer_wait_reuses_only_current_deadline_inputs() {
        use super::access_tests::{session, session_mut};
        use glasnost_net::desync::Perturb;
        let (mut c, mut peer) = waiting_for_peer();
        c.update(0);
        let _ = c.frame();
        let counts = |c: &Client| {
            let s = session(c);
            (s.countdown_builds.get(), s.intent_builds.get())
        };
        let (timers, lines) = counts(&c);
        assert!(timers > 0 && lines > 0);
        let tick = session(&c).play.world().tick;
        let stamp = session(&c).scene_stamp();
        for now in (4..=100).step_by(4) {
            assert!(c.background_due(now));
            assert!(!c.background_pump(now));
            assert_eq!(c.next_wake_ms(now), Some(4));
            assert_eq!(session(&c).play.world().tick, tick);
            assert_eq!(session(&c).scene_stamp(), stamp);
        }
        assert_eq!(counts(&c), (timers, lines));

        // A public write before a wait still invalidates both caches.
        session_mut(&mut c).play.game.world.houses[0].credits += 1;
        c.background_pump(104);
        assert_eq!(counts(&c), (timers + 1, lines + 1));
        assert!(!session_mut(&mut c).step_by(|g| {
            g.world.houses[0].credits += 1;
            false
        }));
        c.background_pump(108);
        assert_eq!(counts(&c), (timers + 2, lines + 2));

        // Even a failed lockstep try can apply a desync test edit once.
        let evidence = &mut c.net.as_mut().unwrap().evidence;
        let edit = Perturb::Credits {
            tick: 0,
            house: 0,
            by: 1,
        };
        *evidence = Some(evidence.take().unwrap().with_perturb(Some(edit)));
        let credits = session(&c).play.world().houses[0].credits;
        for now in [112, 116] {
            c.background_pump(now);
            assert_eq!(session(&c).play.world().houses[0].credits, credits + 1);
            assert_eq!(counts(&c), (timers + 3, lines + 3));
        }
        for bytes in peer.poll(120) {
            c.net
                .as_mut()
                .unwrap()
                .lockstep
                .as_mut()
                .unwrap()
                .receive(120, &bytes);
        }
        assert!(c.background_pump(120));
        let _ = c.frame();
        assert_eq!(c.lockstep().unwrap().ran(), 1);
        assert_eq!(counts(&c), (timers + 4, lines + 4));
    }

    fn network_building() -> (Client, Point) {
        use super::access_tests::{own, session, session_mut};
        use glasnost_sim::rules::Kind;
        use glasnost_ui::hud::HudHit;

        fn play_until(c: &mut Client, done: impl Fn(&Client) -> bool) {
            for _ in 0..400 {
                if done(c) {
                    return;
                }
                c.update(c.clock + ui_setup::net_period_ms(session(c).speed));
            }
            panic!("network setup did not finish");
        }

        // Move, deploy and start construction through the live lockstep.
        let mut c = network_game();
        play_until(&mut c, |c| {
            !glasnost_sim::orders::blocked(session(c).play.world())
        });
        let unit = own(&c, Kind::Vehicle)[0];
        let mut cell = session(&c).play.world().obj(unit).unwrap().pos.cell();
        let mods = Modifiers::default();
        session_mut(&mut c)
            .play
            .click_map(Button::Left, Some(unit), cell, mods);
        cell.y += 2;
        session_mut(&mut c)
            .play
            .click_map(Button::Left, None, cell, mods);
        play_until(&mut c, |c| {
            session(c).play.world().obj(unit).unwrap().pos.cell() == cell
        });
        access_tests::key(&mut c, Key::Char('d'));
        play_until(&mut c, |c| session(c).cameo_hold_state(0).is_some());
        session_mut(&mut c).play.cameo_click(0, Button::Left, false);
        play_until(&mut c, |c| {
            session(c)
                .cameo_hold_state(0)
                .is_some_and(|(_, _, active)| active)
        });
        let _ = c.frame();
        let icon = session(&c)
            .hud_targets()
            .rect_of(&HudHit::Cameo(0))
            .unwrap();
        let at = c.ui_scale().rect(icon).centre();
        (c, at)
    }

    // At 100% the compact chat controls overlap the first row of the
    // expanded sidebar, or the map and open radar of a collapsed one.
    fn chat_over_game(inset: i32, collapsed: bool) -> Client {
        let (mut c, _) = network_building();
        c.touch_seen = true;
        c.resize((852, 393));
        access_tests::session_mut(&mut c)
            .compact
            .landscape_collapsed = collapsed;
        c.set_insets(SafeArea::ZERO, inset);
        access_tests::key(&mut c, Key::Enter);
        c.keyboard_text("draft");
        assert_eq!(c.active_text(), Some((6, "draft".into())));
        TEST_LINK_SENT.set(None);
        c
    }

    fn unchanged_production(c: &mut Client, orders: usize) {
        let s = access_tests::session(c);
        assert!(s.play.outbox.as_ref().unwrap().is_empty());
        assert_eq!(s.play.game.replay().orders.len(), orders);
        assert_eq!(s.compact.hold_progress, None);
        assert_eq!(s.hold_toast, None);
        assert_eq!(c.hold_toast, None);
        assert!(!c.take_haptic_pulse());
    }

    // spec: S-0411 claims 4 and 5. Cancel must never press the active
    // production icon, whether the timer or the release sees 450 ms first.
    #[test]
    fn keyboard_cancel_owns_the_cameo_on_short_and_long_taps() {
        use super::access_tests::session;
        use touch::Phase;
        let mods = Modifiers::default();
        for (update, release) in [(0, 40), (449, 449), (449, 450), (450, 700)] {
            let mut c = chat_over_game(200, false);
            let at = c.keyboard_cancel_rect().unwrap().centre();
            assert_eq!(at, Point::new(732, 171));
            assert_eq!(session(&c).cameo_index_at(at), Some(0));
            assert!(session(&c).cameo_hold_state(0).unwrap().2);
            let orders = session(&c).play.game.replay().orders.len();
            let start = c.clock;
            c.touch(Phase::Start, 1, at, start, mods);
            c.update(start + update);
            assert_eq!(c.active_text(), Some((6, "draft".into())));
            TEST_LINK_SENT.set(None);
            c.touch(Phase::End, 1, at, start + release, mods);
            assert!(!c.typing_text(), "update={update} release={release}");
            assert!(c.net.as_ref().unwrap().input.is_empty());
            assert_eq!(TEST_LINK_SENT.take(), None);
            unchanged_production(&mut c, orders);
            // A duplicate up cannot cancel a fresh draft or click through.
            access_tests::key(&mut c, Key::Enter);
            c.keyboard_text("next");
            c.touch(Phase::End, 1, at, start + release + 1, mods);
            assert_eq!(c.active_text(), Some((6, "next".into())));
            unchanged_production(&mut c, orders);
        }
    }

    #[test]
    fn keyboard_cancel_rejects_spoilt_taps_and_accepts_a_retry_over_a_stale_icon() {
        use super::access_tests::{session, session_mut};
        use touch::Phase;
        let mut c = chat_over_game(200, false);
        let at = c.keyboard_cancel_rect().unwrap().centre();
        let off = Point::new(at.x, 199);
        assert!(session(&c).on_cameo(off));
        assert!(!c.keyboard_cancel_rect().unwrap().contains(off));
        let orders = session(&c).play.game.replay().orders.len();
        let mods = Modifiers::default();
        for spoil in ["drag", "cancel", "second", "move", "replace"] {
            let start = c.clock + 100;
            c.touch(Phase::Start, 1, at, start, mods);
            match spoil {
                "drag" => {
                    c.touch(Phase::Move, 1, off, start + 10, mods);
                    c.touch(Phase::Move, 1, at, start + 20, mods);
                }
                "cancel" => c.touch(Phase::Cancel, 1, at, start + 10, mods),
                "second" => {
                    c.touch(Phase::Start, 2, off, start + 10, mods);
                    c.touch(Phase::End, 2, off, start + 20, mods);
                }
                "move" => {
                    c.set_insets(SafeArea::ZERO, 240);
                    let _ = c.frame();
                    c.set_insets(SafeArea::ZERO, 200);
                    let _ = c.frame();
                }
                _ => {
                    c.key(Key::Escape, true);
                    c.key(Key::Enter, true);
                    c.keyboard_text("draft");
                }
            }
            // Both contacts lift within the two-finger right-click window.
            c.update(start + if spoil == "second" { 20 } else { 450 });
            c.touch(Phase::End, 1, at, c.clock + 10, mods);
            assert_eq!(c.active_text(), Some((6, "draft".into())), "{spoil}");
            unchanged_production(&mut c, orders);
        }
        session_mut(&mut c).play.scroll += 1;
        assert!(session(&c).on_cameo(at));
        assert!(session(&c).cameo_entry_at(at).is_none());
        c.touch(Phase::Start, 1, at, c.clock + 200, mods);
        c.touch(Phase::End, 1, at, c.clock + 220, mods);
        assert!(!c.typing_text());
        assert!(!c.mouse_quiet(c.clock + 220 + touch::MOUSE_QUIET_MS));
        unchanged_production(&mut c, orders);
    }

    // spec: S-0411 claims 4 and 5. Both pixels hit the same production
    // icon, but only the first hits Cancel. The move is within tap slop.
    #[test]
    fn keyboard_cancel_rejects_a_one_pixel_exit_and_return() {
        use super::access_tests::session;
        use touch::Phase;
        let mut c = chat_over_game(200, false);
        let at = Point::new(732, 188);
        let off = Point::new(732, 189);
        assert!(c.keyboard_button(at) == Some(KeyboardButton::Cancel));
        assert!(c.keyboard_button(off).is_none());
        for p in [at, off] {
            assert_eq!(session(&c).cameo_index_at(p), Some(0));
        }
        let orders = session(&c).play.game.replay().orders.len();
        let mods = Modifiers::default();
        c.touch(Phase::Start, 1, at, c.clock, mods);
        c.touch(Phase::Move, 1, off, c.clock + 10, mods);
        c.touch(Phase::Move, 1, at, c.clock + 20, mods);
        c.touch(Phase::End, 1, at, c.clock + 30, mods);
        assert_eq!(c.active_text(), Some((6, "draft".into())));
        unchanged_production(&mut c, orders);
        c.touch(Phase::Start, 2, at, c.clock + 40, mods);
        c.touch(Phase::End, 2, at, c.clock + 50, mods);
        assert!(!c.typing_text());
        assert!(c.net.as_ref().unwrap().input.is_empty());
        assert_eq!(TEST_LINK_SENT.take(), None);
        unchanged_production(&mut c, orders);
    }

    // spec: S-0411 claims 4 and 5. Opening chat over a running hold
    // retires it before the deadline, even without an intervening frame.
    #[test]
    fn keyboard_appearing_over_a_live_cameo_retires_its_timer_and_tap() {
        use super::access_tests::{key, session};
        use touch::Phase;
        let mut c = chat_over_game(200, false);
        let at = c.keyboard_cancel_rect().unwrap().centre();
        key(&mut c, Key::Escape);
        let orders = session(&c).play.game.replay().orders.len();
        let start = c.clock;
        let mods = Modifiers::default();
        c.touch(Phase::Start, 1, at, start, mods);
        c.update(start + 249);
        assert!(session(&c).compact.hold_progress.is_some());
        c.key(Key::Enter, true);
        c.keyboard_text("new");
        c.update(start + 450);
        let _ = c.frame();
        c.touch(Phase::End, 1, at, start + 451, mods);
        assert_eq!(c.active_text(), Some((6, "new".into())));
        unchanged_production(&mut c, orders);
    }

    pub(in crate::game) fn chat_over_direct_capture(radar: bool) -> Client {
        let mut c = chat_over_game(240, true);
        let s = access_tests::session_mut(&mut c);
        let me = usize::from(s.play.me().0);
        s.play.game.world.houses[me].econ.radar.free = true;
        s.play.game.world.houses[me].econ.radar.available = true;
        s.compact.radar_open = radar;
        s.compact.box_select = !radar;
        let _ = c.frame();
        c
    }

    fn send_draft_once(c: &mut Client, id: u64, now: i64) {
        use glasnost_net::lobby::{ToRelay, wire};
        use touch::Phase;
        let send = c.keyboard_done_rect().unwrap().centre();
        let mods = Modifiers::default();
        assert_eq!(c.active_text(), Some((6, "draft".into())));
        assert_eq!(TEST_LINK_SENT.take(), None);
        c.touch(Phase::Start, id, send, now, mods);
        assert_eq!(TEST_LINK_SENT.take(), None);
        c.touch(Phase::End, id, send, now + 10, mods);
        assert_eq!(
            wire::decode::<ToRelay>(&TEST_LINK_SENT.take().unwrap()).unwrap(),
            ToRelay::Chat {
                text: "draft".into()
            }
        );
        assert!(!c.typing_text());
        c.touch(Phase::End, id, send, now + 11, mods);
        assert_eq!(TEST_LINK_SENT.take(), None);
        assert!(!c.mouse_quiet(now + 11 + touch::MOUSE_QUIET_MS));
    }

    // The contact on the game and the one on Send spoil each other.
    // Releasing either one cannot let the next finger send the draft.
    fn check_interrupted_send(mut c: Client, game: Point, key_first: bool, key_up_first: bool) {
        use super::access_tests::session;
        use touch::Phase;
        let send = c.keyboard_done_rect().unwrap().centre();
        let orders = session(&c).play.game.replay().orders.len();
        let mods = Modifiers::default();
        let start = c.clock;
        let finger = |key| if key { (2, send) } else { (1, game) };
        let (first, at) = finger(key_first);
        c.touch(Phase::Start, first, at, start, mods);
        if !key_first {
            let s = session(&c);
            assert_eq!(c.touch_radar_id, s.on_radar(game).then_some(first));
            assert_eq!(
                c.touch_box_id,
                (s.box_select_armed() && s.on_map(game)).then_some(first)
            );
            // Redraw the strip after a stale start.
            let _ = c.frame();
        }
        let (second, at) = finger(!key_first);
        c.touch(Phase::Start, second, at, start + 10, mods);
        assert_eq!((c.touch_radar_id, c.touch_box_id), (None, None));
        let before = c.probe();
        let (lift, at) = finger(key_up_first);
        c.touch(Phase::End, lift, at, start + 20, mods);
        assert_eq!(take_relay_packet(), None);
        assert_eq!(c.active_text(), Some((6, "draft".into())));
        // A pointer leave, cancellation or duplicate release of a retry
        // must not lose the other finger, even across ID reuse.
        c.pointer_left();
        for (delay, id, up) in [
            (30, 3, Phase::End),
            (50, lift, Phase::Cancel),
            (70, 3, Phase::End),
        ] {
            c.touch(Phase::Start, id, send, start + delay, mods);
            c.touch(up, id, send, start + delay + 10, mods);
            c.touch(Phase::End, id, send, start + delay + 11, mods);
            assert_eq!(take_relay_packet(), None, "retry at {delay}");
            assert_eq!(c.active_text(), Some((6, "draft".into())));
            assert!(c.mouse_quiet(start + delay + 11 + touch::MOUSE_QUIET_MS));
        }
        let (held, at) = finger(!key_up_first);
        c.touch(Phase::End, held, at, start + 100, mods);
        assert!(c.mouse_quiet(start + 99 + touch::MOUSE_QUIET_MS));
        assert!(!c.mouse_quiet(start + 100 + touch::MOUSE_QUIET_MS));
        assert_eq!(c.probe(), before);
        unchanged_production(&mut c, orders);
        send_draft_once(&mut c, held, start + 110);
        unchanged_production(&mut c, orders);
    }

    // spec: S-0410 claim 11, S-0214 claim 18.
    #[test]
    fn keyboard_send_waits_for_an_interrupted_direct_drag() {
        for radar in [true, false] {
            let game = Point::new(if radar { 760 } else { 650 }, 80);
            for key_first in [false, true] {
                for key_up_first in [true, false] {
                    let c = chat_over_direct_capture(radar);
                    check_interrupted_send(c, game, key_first, key_up_first);
                }
            }
        }
    }

    // spec: S-0411 claims 2 and 18.
    #[test]
    fn keyboard_send_waits_for_a_rejected_slot_after_scrolling() {
        use super::access_tests::{session, session_mut};
        let slot = Point::new(732, 179);
        for key_first in [false, true] {
            for key_up_first in [true, false] {
                let mut c = chat_over_game(125, false);
                let play = &mut session_mut(&mut c).play;
                let me = usize::from(play.me().0);
                let icons = &mut play.game.world.houses[me].econ.tech.icons[0];
                icons.resize(3, icons[0]);
                let _ = c.frame();
                assert!(session(&c).cameo_entry_at(slot).is_some());
                c.wheel(-1);
                assert!(session(&c).on_cameo(slot));
                assert!(session(&c).cameo_entry_at(slot).is_none());
                check_interrupted_send(c, slot, key_first, key_up_first);
            }
        }
    }

    // spec: S-0201 claim 16, S-0410 claim 11, S-0214 claim 18.
    // Radar ignores the second finger and box select turns into a pan.
    // Neither may free that contact when the original finger is cancelled.
    #[test]
    fn cancelled_direct_drag_keeps_the_other_contact_until_blur_or_id_reuse() {
        use touch::Phase;
        let mods = Modifiers::default();
        for radar in [true, false] {
            for blur in [false, true] {
                let mut c = chat_over_direct_capture(radar);
                let game = Point::new(if radar { 760 } else { 650 }, 80);
                let other = Point::new(520, 80);
                let send = c.keyboard_done_rect().unwrap().centre();
                let start = c.clock;
                c.touch(Phase::Start, 1, game, start, mods);
                assert!(c.mouse_quiet(start + touch::MOUSE_QUIET_MS));
                c.touch(Phase::Start, 2, other, start + 10, mods);
                assert_eq!(c.touch_radar_id, radar.then_some(1));
                assert_eq!(c.two_finger_pan.is_some(), !radar);
                c.touch(Phase::Cancel, 1, game, start + 20, mods);
                assert!(c.touch_radar_id.is_none() && c.two_finger_pan.is_none());
                c.touch(Phase::Start, 3, send, start + 30, mods);
                c.touch(Phase::End, 3, send, start + 40, mods);
                assert!(c.mouse_quiet(start + 40 + touch::MOUSE_QUIET_MS));
                // No End for contact 2. A new Start of that ID can replace
                // it, or focus loss can free every remaining contact.
                if blur {
                    c.sync_clock(start + 50);
                    c.focus(false);
                    c.focus(true);
                    assert!(c.mouse_quiet(start + 49 + touch::MOUSE_QUIET_MS));
                    assert!(!c.mouse_quiet(start + 50 + touch::MOUSE_QUIET_MS));
                }
                send_draft_once(&mut c, if blur { 4 } else { 2 }, start + 60);
            }
        }
    }

    // spec: S-0410 claim 11, S-0214 claim 18. Even a short Send must
    // reach neither of the direct captures underneath it.
    #[test]
    fn keyboard_send_precedes_radar_and_armed_box_select() {
        use super::access_tests::session;
        use glasnost_net::lobby::{ToRelay, wire};
        use touch::Phase;
        let mods = Modifiers::default();
        for radar in [true, false] {
            let mut c = chat_over_direct_capture(radar);
            let at = c.keyboard_done_rect().unwrap().centre();
            assert_eq!(at, Point::new(808, 131));
            let s = session(&c);
            assert_eq!(s.on_radar(at), radar);
            assert_eq!(s.box_select_armed() && s.on_map(at), !radar);
            let orders = s.play.game.replay().orders.len();
            let before = c.probe();
            c.touch(Phase::Start, 1, at, c.clock, mods);
            assert_eq!((c.touch_radar_id, c.touch_box_id), (None, None));
            c.set_mobile_text("edited");
            c.touch(Phase::End, 1, at, c.clock + 30, mods);
            assert_eq!(
                wire::decode::<ToRelay>(&TEST_LINK_SENT.take().unwrap()).unwrap(),
                ToRelay::Chat {
                    text: "edited".into()
                }
            );
            assert!(!c.typing_text());
            c.touch(Phase::End, 1, at, c.clock + 31, mods);
            assert_eq!(TEST_LINK_SENT.take(), None);
            // A mouse drag between the controls neither sends nor starts
            // tracking the pointer on an open radar.
            c.sync_clock(c.clock + 31 + touch::MOUSE_QUIET_MS);
            assert!(!c.mouse_quiet(c.clock));
            access_tests::key(&mut c, Key::Enter);
            c.keyboard_text("next");
            let cancel = c.keyboard_cancel_rect().unwrap().centre();
            c.pointer_down(Button::Left, cancel);
            c.pointer_up(Button::Left, at, mods);
            c.pointer_moved(Point::new(600, 200));
            assert_eq!(c.active_text(), Some((6, "next".into())));
            assert_eq!(TEST_LINK_SENT.take(), None);
            assert_eq!(c.probe(), before);
            assert_eq!(session(&c).box_select_armed(), !radar);
            unchanged_production(&mut c, orders);
        }
    }

    // spec: S-0214 claim 18. No selection box may follow the mouse
    // after clicking Cancel on a touch-enabled display.
    #[test]
    fn keyboard_mouse_click_does_not_leave_a_drag_or_send_a_map_press() {
        use glasnost_ui::draw::Prim;
        let mut c = chat_over_game(0, true);
        let cancel = c.keyboard_cancel_rect().unwrap().centre();
        let map = Point::new(600, 200);
        assert_eq!(cancel, Point::new(732, 371));
        assert!(access_tests::session(&c).on_map(cancel));
        assert!(!c.mouse_quiet(c.clock));
        c.pointer_down(Button::Left, map);
        c.pointer_up(Button::Left, cancel, Modifiers::default());
        assert!(c.typing_text());
        c.pointer_moved(cancel);
        let band = Prim::Frame {
            rect: Rect::spanning(cancel, map),
            rgba: colour::ACCENT,
        };
        assert!(!c.frame().0.prims.contains(&band));
        access_tests::click_at(&mut c, cancel);
        assert!(!c.typing_text());
        c.pointer_moved(map);
        assert!(!c.frame().0.prims.contains(&band));
        let send = Point::new(808, 371);
        for mouse in [true, false] {
            let mods = Modifiers::default();
            if mouse {
                c.pointer_down(Button::Left, send);
            } else {
                c.touch(touch::Phase::Start, 1, send, c.clock, mods);
            }
            access_tests::key(&mut c, Key::Enter);
            c.keyboard_text("draft");
            assert_eq!(c.keyboard_done_rect().unwrap().centre(), send);
            if mouse {
                c.pointer_up(Button::Left, send, mods);
            } else {
                c.touch(touch::Phase::End, 1, send, c.clock + 40, mods);
            }
            assert_eq!(c.active_text(), Some((6, "draft".into())));
            assert_eq!(TEST_LINK_SENT.take(), None);
            access_tests::key(&mut c, Key::Escape);
        }
    }

    #[test]
    fn keyboard_done_stays_with_its_field_and_leaves_other_presses_alone() {
        use touch::Phase;
        let mut c = access_tests::client((852, 393), 100);
        c.shell.screen = Screen::Multiplayer;
        c.netform.focus = Some(NetField::Name);
        let _ = c.frame();
        let field = |c: &Client, f| c.net_targets.rect_of(&NetHit::Field(f)).unwrap().centre();
        let relay = field(&c, NetField::Relay);
        let mods = Modifiers::default();
        // The first touch makes the toolbar visible while the tap is held.
        c.touch(Phase::Start, 1, relay, 0, mods);
        c.touch(Phase::End, 1, relay, 20, mods);
        assert_eq!(c.netform.focus, Some(NetField::Relay));
        let _ = c.frame();
        let done = c.keyboard_done_rect().unwrap().centre();
        c.touch(Phase::Start, 1, done, 30, mods);
        access_tests::key(&mut c, Key::Enter);
        c.touch(Phase::End, 1, done, 40, mods);
        assert_eq!(c.netform.focus, Some(NetField::Code));
        // A layout change pending a redraw cannot swallow an unrelated click.
        c.set_insets(SafeArea::ZERO, 80);
        let name = field(&c, NetField::Name);
        access_tests::click_at(&mut c, name);
        assert_eq!(c.netform.focus, Some(NetField::Name));
        let _ = c.frame();
        let done = c.keyboard_done_rect().unwrap().centre();
        c.touch(Phase::Start, 1, done, 50, mods);
        c.touch(Phase::Start, 1, done, 60, mods);
        c.touch(Phase::End, 1, done, 70, mods);
        assert_eq!(c.netform.focus, None);
        assert!(!c.mouse_quiet(70 + touch::MOUSE_QUIET_MS));
    }

    // spec: S-0201 claim 16. Network ticks continue after focus loss, but
    // neither the hold timer nor a later release can issue another order.
    #[test]
    fn focus_loss_cancels_the_build_icon_hold_and_its_release() {
        use super::access_tests::session;
        let (mut c, at) = network_building();
        let mods = Modifiers::default();
        let start = c.clock;
        let orders = session(&c).play.game.replay().orders.len();
        c.touch(touch::Phase::Start, 1, at, start, mods);
        c.update(start + 250);
        assert!(session(&c).compact.hold_progress.is_some());
        let tick = session(&c).play.world().tick;
        c.sync_clock(start + 300);
        c.focus(false);
        assert_eq!(session(&c).compact.hold_progress, None);
        c.background_pump(start + 300);
        c.background_pump(start + 460);
        assert!(session(&c).play.world().tick > tick);
        assert_eq!(session(&c).compact.hold_progress, None);
        assert_eq!(session(&c).hold_toast, None);
        assert!(!c.take_haptic_pulse());
        assert!(c.mouse_quiet(start + 500));
        c.focus(true);
        c.touch(touch::Phase::End, 1, at, start + 510, mods);
        assert_eq!(c.hold_toast, None);
        assert!(!c.take_haptic_pulse());
        assert!(session(&c).play.outbox.as_ref().unwrap().is_empty());
        assert!(!c.mouse_quiet(start + 510 + touch::MOUSE_QUIET_MS));
        let delay = c.net.as_ref().unwrap().lockstep.as_ref().unwrap().delay();
        for _ in 0..=delay {
            c.update(c.clock + ui_setup::net_period_ms(session(&c).speed));
        }
        assert_eq!(session(&c).play.game.replay().orders.len(), orders);

        // A reused ID after a missing end also starts a fresh gesture.
        let map = session(&c).map_rect().centre();
        c.touch(touch::Phase::Start, 2, at, c.clock, mods);
        assert!(c.cameo_press.is_some());
        c.touch(touch::Phase::Start, 2, map, c.clock + 10, mods);
        assert!(c.cameo_press.is_none());
        c.touch(touch::Phase::Cancel, 2, map, c.clock + 20, mods);
    }

    // spec: S-0201 claim 16, S-0411 claims 4 and 5. Neither half of a
    // right click may cross a focus loss, even without a CursorLeft.
    #[test]
    fn focus_loss_cancels_player_presses_and_blocks_sidebar_input() {
        use super::access_tests::{key, session, session_mut};
        use glasnost_ui::hud::HudHit;
        let (mut c, at) = network_building();
        let mods = Modifiers::default();
        for refocus in [false, true] {
            c.pointer_down(Button::Right, at);
            c.focus(false);
            if refocus {
                c.focus(true);
            }
            c.pointer_up(Button::Right, at, mods);
            c.focus(true);
            assert!(session(&c).play.outbox.as_ref().unwrap().is_empty());
        }
        c.focus(false);
        c.pointer_down(Button::Right, at);
        c.focus(true);
        c.pointer_up(Button::Right, at, mods);
        assert!(session(&c).play.outbox.as_ref().unwrap().is_empty());

        key(&mut c, Key::PageDown);
        assert_eq!(session(&c).sidebar_focus(), Some(HudHit::Cameo(0)));
        assert!(session(&c).cameo_hold_state(0).unwrap().2);
        let play = &mut session_mut(&mut c).play;
        let me = usize::from(play.me().0);
        let icons = &mut play.game.world.houses[me].econ.tech.icons[0];
        icons.resize(60, icons[0]);
        c.focus(false);
        c.key(Key::Backspace, true);
        c.key(Key::Escape, true);
        c.wheel_event(WheelDelta::Lines(-1.0));
        c.pixel_wheel((0.0, -100.0));
        assert!(session(&c).play.outbox.as_ref().unwrap().is_empty());
        assert!(!session(&c).paused);
        assert_eq!(session(&c).play.scroll, 0);
        c.focus(true);
        c.key(Key::Backspace, true);
        assert_eq!(session(&c).play.outbox.as_ref().unwrap().len(), 1);
        c.wheel(-1);
        assert_eq!(session(&c).play.scroll, 1);
    }

    // spec: S-0201 claims 9, 15 and 16. The menu takes only fresh input.
    #[test]
    fn focus_loss_cancels_options_presses_and_blocks_game_chat() {
        use super::access_tests::{key, session};
        use glasnost_net::lobby::{ToRelay, wire};
        use glasnost_ui::hud::PauseHit;
        let mut c = network_game();
        key(&mut c, Key::Escape);
        let target = |c: &Client, hit| {
            c.ui_scale()
                .rect(session(c).pause_targets().rect_of(&hit).unwrap())
                .centre()
        };
        let leave = target(&c, PauseHit::Leave);
        for refocus in [false, true] {
            c.pointer_down(Button::Left, leave);
            c.focus(false);
            if refocus {
                c.focus(true);
            }
            c.pointer_up(Button::Left, leave, Modifiers::default());
            c.focus(true);
            assert_eq!(c.shell.screen, Screen::Game);
            assert!(session(&c).paused);
        }
        let resume = target(&c, PauseHit::Resume);
        access_tests::click_at(&mut c, resume);
        assert!(!session(&c).paused);
        key(&mut c, Key::Enter);
        c.keyboard_text("draft");
        TEST_LINK_SENT.set(None);
        c.focus(false);
        c.keyboard_text("late");
        c.set_mobile_text("changed");
        c.apply_mobile_edit(1, "!");
        c.key(Key::Backspace, true);
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        assert_eq!(c.active_text(), Some((6, "draft".into())));
        assert_eq!(TEST_LINK_SENT.take(), None);
        c.focus(true);
        c.keyboard_text("!");
        c.key(Key::Enter, true);
        assert_eq!(
            wire::decode::<ToRelay>(&TEST_LINK_SENT.take().unwrap()).unwrap(),
            ToRelay::Chat {
                text: "draft!".into()
            }
        );
    }

    fn direct_touch_game(radar: bool) -> (Client, Point) {
        use super::access_tests::{session, session_mut, steps};
        use glasnost_ui::hud::HudHit;
        let mut c = started_client(4);
        c.cpu_map = false;
        c.resize((393, 852));
        steps(&mut c, 400, |c| {
            !glasnost_sim::orders::blocked(session(c).play.world())
        });
        let s = session_mut(&mut c);
        let me = usize::from(s.play.me().0);
        s.play.game.world.houses[me].econ.radar.free = true;
        s.play.game.world.houses[me].econ.radar.available = true;
        s.compact.radar_open = radar;
        s.compact.box_select = !radar;
        let _ = c.frame();
        let s = session(&c);
        let start = if radar {
            s.hud_targets().rect_of(&HudHit::Radar).unwrap().centre()
        } else {
            s.map_rect().centre()
        };
        (c, start)
    }

    // spec: S-0101 claims 12 and 13, S-0201 claims 9 and 16, S-0214
    // claim 34(f). A direct touch borrows the session pointer only while
    // captured. An ordinary mouse hover must survive the same focus change.
    #[test]
    fn focus_loss_clears_the_direct_touch_pointer_but_keeps_mouse_hover() {
        use super::access_tests::{session, session_mut};
        for radar in [false, true] {
            let (mut c, start) = direct_touch_game(radar);
            let edge = Point::new(0, c.size.1 / 2);
            let mods = Modifiers::default();
            c.touch(touch::Phase::Start, 1, start, 0, mods);
            assert_eq!(c.touch_radar_id, radar.then_some(1));
            assert_eq!(c.touch_box_id, (!radar).then_some(1));
            c.touch(touch::Phase::Move, 1, edge, 20, mods);
            c.focus(false);
            c.focus(true);
            // Give even a radar drag at its left limit room to scroll.
            session_mut(&mut c).scroll((300, 0));
            let before = session(&c).centre();
            let tick = session(&c).play.world().tick;
            for now in [100, 200, 300, 400, 500] {
                if now == 300 {
                    c.touch(touch::Phase::End, 1, edge, now, mods);
                }
                c.update(now);
                assert_eq!(session(&c).centre(), before, "radar={radar} at {now}");
            }
            assert!(session(&c).play.world().tick >= tick + 4);
            assert!(!session(&c).box_select_armed());
            c.pointer_moved(edge);
            c.focus(false);
            c.focus(true);
            c.update(600);
            assert!(session(&c).centre().0 < before.0);
        }
    }

    // nocite: recovery after the host loses the end of an ordinary tap.
    // The replacement drag consumes the tap and releases its own contact.
    #[test]
    fn reused_touch_id_for_direct_drags_releases_the_mouse_and_the_next_tap() {
        use super::access_tests::session;
        use glasnost_ui::hud::HudHit;
        use touch::Phase;
        let mods = Modifiers::default();
        for radar in [true, false] {
            let (mut c, start) = direct_touch_game(radar);
            let s = session(&c);
            let options = s.hud_targets().rect_of(&HudHit::Options).unwrap().centre();
            let lost = if radar {
                s.map_rect().centre()
            } else {
                options
            };
            // A genuine second finger still belongs to the first gesture.
            c.touch(Phase::Start, 3, lost, 0, mods);
            c.touch(Phase::Start, 4, start, 1, mods);
            assert_eq!((c.touch_radar_id, c.touch_box_id), (None, None));
            c.touch(Phase::End, 4, start, 2, mods);
            assert!(c.touches.active());
            c.touch(Phase::Cancel, 3, lost, 3, mods);

            c.touch(Phase::Start, 1, lost, 5, mods);
            assert!(c.touches.active());
            c.touch(Phase::Start, 1, start, 10, mods);
            assert_eq!(c.touch_radar_id, radar.then_some(1));
            assert_eq!(c.touch_box_id, (!radar).then_some(1));
            let end = Point::new(start.x + 20, start.y + 20);
            c.touch(Phase::Move, 1, end, 20, mods);
            c.touch(Phase::End, 1, end, 30, mods);
            let resume = 30 + touch::MOUSE_QUIET_MS;
            assert!(c.mouse_quiet(resume - 1));
            assert!(!c.mouse_quiet(resume), "radar={radar}");
            assert!(!session(&c).paused);
            c.touch(Phase::Start, 2, options, resume, mods);
            c.touch(Phase::End, 2, options, resume + 10, mods);
            assert!(session(&c).paused, "a fresh tap opens Options");
        }
    }

    // spec: S-0411 claims 2 and 18. The tap on a stale slot is ignored
    // even if its ID was reused after a missed release.
    #[test]
    fn reused_touch_id_on_a_stale_slot_cannot_complete_the_old_tap() {
        use super::access_tests::{session, session_mut};
        let (mut c, icon) = compact_building();
        let mods = Modifiers::default();
        let at = session(&c).map_rect().centre();
        c.touch(touch::Phase::Start, 1, at, 0, mods);
        assert!(c.touches.active());
        session_mut(&mut c).play.scroll += 1;
        assert!(session(&c).on_cameo(icon));
        assert!(session(&c).cameo_entry_at(icon).is_none());
        c.touch(touch::Phase::Start, 1, icon, 10, mods);
        assert!(c.touches.active());
        assert!(c.touch_start.is_none());
        assert!(c.mouse_quiet(10 + touch::MOUSE_QUIET_MS));
        c.touch(touch::Phase::End, 1, at, 20, mods);
        assert!(!c.touches.active());
        assert_eq!(c.touches.last_click_duration_ms(), None);
        assert!(!c.mouse_quiet(20 + touch::MOUSE_QUIET_MS));

        // Releasing on the rejected slot itself must also do nothing,
        // even with no movement to disqualify the replacement tap.
        c.touch(touch::Phase::Start, 1, at, 30, mods);
        c.touch(touch::Phase::Start, 1, icon, 40, mods);
        c.touch(touch::Phase::End, 1, icon, 50, mods);
        assert_eq!(c.touches.last_click_duration_ms(), None);
        assert!(!c.mouse_quiet(50 + touch::MOUSE_QUIET_MS));
    }

    // At 100% in this portrait layout, the same pixel hits both the
    // active first build icon and Surrender when Options opens.
    fn compact_building() -> (Client, Point) {
        use super::access_tests::{deploy_base, session, session_mut, steps};
        let mut c = access_tests::client((1024, 768), 100);
        access_tests::start_by_keyboard(&mut c);
        deploy_base(&mut c);
        session_mut(&mut c).play.cameo_click(0, Button::Left, false);
        steps(&mut c, 5, |c| session(c).cameo_hold_state(0).unwrap().2);
        c.resize((320, 360));
        session_mut(&mut c).compact.drawer_open = true;
        let _ = c.frame();
        let at = Point::new(52, 254);
        assert_eq!(session(&c).cameo_index_at(at), Some(0));
        (c, at)
    }

    // spec: S-0201 claims 8 and 15, S-0414 claim 11. Opening Options
    // cannot turn a build action into a click on Surrender.
    fn open_options_during_build_hold(release: i64) {
        use super::access_tests::{key, session};
        use glasnost_ui::hud::PauseHit;
        let mods = Modifiers::default();
        let (mut c, at) = compact_building();
        let orders = session(&c).play.game.replay().orders.len();
        c.touch(touch::Phase::Start, 1, at, 0, mods);
        c.update(250);
        assert!(session(&c).compact.hold_progress.is_some());
        key(&mut c, Key::Escape);
        assert_eq!(
            session(&c).pause_targets().hit(at),
            Some(PauseHit::Surrender)
        );
        assert_eq!(session(&c).compact.hold_progress, None);
        assert!(!c.needs_redraw(), "the cancelled hold has no live timer");
        if release > 450 {
            c.update(450);
            assert!(session(&c).paused);
            assert_eq!(c.hold_toast, None);
            assert!(!c.take_haptic_pulse());
        }
        c.touch(touch::Phase::End, 1, at, release, mods);
        c.update(550);
        assert!(session(&c).paused);
        assert!(session(&c).leave_choices().contains(&PauseHit::Surrender));
        assert_eq!(session(&c).play.game.replay().orders.len(), orders);
        assert_eq!(session(&c).compact.hold_progress, None);
        assert_eq!(session(&c).hold_toast, None);
        assert!(!c.take_haptic_pulse());

        let resume = session(&c)
            .pause_targets()
            .rect_of(&PauseHit::Resume)
            .unwrap()
            .centre();
        c.touch(touch::Phase::Start, 2, resume, 600, mods);
        c.touch(touch::Phase::End, 2, resume, 610, mods);
        assert!(!session(&c).paused);
        let _ = c.frame();
        c.touch(touch::Phase::Start, 3, at, 700, mods);
        c.update(1149);
        assert!(!c.take_haptic_pulse());
        if release != 450 {
            c.update(1150);
            assert!(c.take_haptic_pulse());
        }
        c.touch(touch::Phase::End, 3, at, 1150, mods);
        assert_eq!(c.take_haptic_pulse(), release == 450);
        assert_eq!(c.hold_toast.as_ref().unwrap().0, "On hold");
        assert_eq!(session(&c).play.game.replay().orders.len(), orders + 1);
    }

    #[test]
    fn options_cancels_the_build_hold_before_the_timer() {
        open_options_during_build_hold(510);
    }

    #[test]
    fn options_cancels_the_build_hold_before_release() {
        open_options_during_build_hold(449);
        open_options_during_build_hold(450);
    }

    // spec: S-0411 claims 2, 4, 5 and 18. The first slot on another
    // tab or row is a different target, even before a redraw.
    #[test]
    fn a_build_hold_cannot_follow_a_tab_scroll_or_layout_change() {
        use super::access_tests::{session, session_mut};
        let mods = Modifiers::default();
        for change in ["tab", "scroll", "resize", "replace"] {
            let (mut c, at) = compact_building();
            let orders = session(&c).play.game.replay().orders.len();
            c.touch(touch::Phase::Start, 1, at, 0, mods);
            c.update(250);
            assert!(session(&c).compact.hold_progress.is_some());
            let play = &mut session_mut(&mut c).play;
            let me = usize::from(play.me().0);
            let icons = &mut play.game.world.houses[me].econ.tech.icons;
            let first = icons[0][0];
            match change {
                "tab" => {
                    icons[1].insert(0, first);
                    c.key(Key::PageDown, true);
                    assert_eq!(session(&c).play.shown_tab(), 1);
                    c.key(Key::PageUp, true);
                    assert_eq!(session(&c).play.shown_tab(), 0);
                    c.update(450);
                }
                "scroll" => {
                    icons[0].resize(60, first);
                    c.wheel(-1);
                    assert_eq!(session(&c).play.scroll, 1);
                }
                "resize" => {
                    c.resize((1024, 768));
                    let _ = c.frame();
                    c.update(450);
                }
                _ => {
                    icons[0][0].t.index ^= 1;
                    let _ = c.frame();
                }
            }
            c.touch(touch::Phase::End, 1, at, 500, mods);
            assert_eq!(
                session(&c).play.game.replay().orders.len(),
                orders,
                "{change}"
            );
            assert_eq!(session(&c).compact.hold_progress, None, "{change}");
            assert_eq!(c.hold_toast, None, "{change}");
            assert!(!c.take_haptic_pulse(), "{change}");
        }
    }

    // spec: S-0201 claim 16. The host can omit a release after focus
    // loss. Only the ordinary mouse quiet period should survive it.
    #[test]
    fn focus_loss_cancels_contacts_even_when_their_releases_are_missing() {
        let mut c = started_client(4);
        let at = Point::new(100, 100);
        let mods = Modifiers::default();
        c.touch(touch::Phase::Start, 1, at, 0, mods);
        c.sync_clock(100);
        c.focus(false);
        c.focus(true);
        let resume = 100 + touch::MOUSE_QUIET_MS;
        assert!(c.mouse_quiet(resume - 1));
        assert!(!c.mouse_quiet(resume));
        c.touch(touch::Phase::Start, 2, at, resume, mods);
        c.touch(touch::Phase::End, 1, at, resume + 5, mods);
        assert_eq!(c.touches.last_click_duration_ms(), None);
        c.touch(touch::Phase::End, 2, at, resume + 10, mods);
        assert_eq!(c.touches.last_click_duration_ms(), Some(10));
        c.focus(false);
        c.touch(touch::Phase::Start, 3, at, resume + 20, mods);
        c.focus(true);
        assert!(!c.mouse_quiet(resume + 20 + touch::MOUSE_QUIET_MS));
    }

    // A short shuffled track exposes an extra pass in the log and stream.
    fn short_shuffled_music(c: &mut Client) -> Samples {
        let (mut a, samples) = recording_audio();
        let doc = glasnost_ini::Document::parse(
            b"[Themes]\n0=FIRST\n1=SECOND\n",
            Default::default(),
            &mut Vec::new(),
        );
        let db = MusicDatabase::from_ini(&doc);
        let mut tracks = MemoryTracks::new();
        for i in 0..2 {
            tracks.insert(i, Pcm::synthetic_tone(8_000, 1, 40, 40, 8_000, 1).to_wav());
        }
        a.set_music(Some(Music::new(
            db,
            vec![true; 2],
            MusicSettings {
                shuffle: true,
                ..Default::default()
            },
            Box::new(tracks),
        )));
        let s = c.session.as_ref().unwrap();
        a.start(s.play.world(), s.play.local);
        c.audio = Some(a);
        samples
    }

    // spec: S-0201 claims 2 to 4, S-0701 claim 30, S-0703 claims 6 and 10.
    // At speed 2 a two-millisecond redraw delay crosses the mixer's strict
    // 33 ms threshold. The same armed tick must still make the same picks.
    #[test]
    fn late_tick_redraw_preserves_shuffled_music_at_equal_feed_counts() {
        let period = ui_setup::period_ms(2);
        let run = |delivery| {
            let mut c = started_client(2);
            let samples = short_shuffled_music(&mut c);
            c.update(0);
            c.schedule_tick_wait(0, true, false);
            c.background_pump(20);
            c.update(delivery);
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 2);
            assert_eq!(c.last_audio_pump, Some(delivery));
            assert_eq!(c.play_audio_ms, Some(period));
            let log = c.audio.as_mut().unwrap().music_mut().unwrap().take_log();
            assert_eq!(log.len(), 1);
            let pcm = samples.take();
            assert_eq!(pcm.len(), 3 * 400 * 2);
            (log, c.unsync, pcm)
        };
        assert_eq!(run(period), run(period + 2));
    }

    // spec: S-0201 claims 2 to 4, S-0701 claim 30, S-0703 claims 6 and 10.
    // An input redraw before a tick can finish on either side of its
    // deadline. Both paths deliver the same armed tick at the same time.
    #[test]
    fn early_input_frame_keeps_the_armed_tick_for_late_delivery() {
        let period = ui_setup::period_ms(2);
        let run = |finished| {
            let mut c = started_client(2);
            c.cpu_map = false;
            let samples = short_shuffled_music(&mut c);
            c.update(0);
            c.schedule_tick_wait(0, true, false);
            c.background_pump(20);
            c.update(30);
            let _ = c.frame();
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 1);
            c.schedule_tick_wait(finished, true, c.redraw_due(finished));
            c.update(34);
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 2);
            assert_eq!(c.sp_tick_deadline_ms(), Some(2 * period));
            assert_eq!(c.last_audio_pump, Some(34));
            assert_eq!(c.play_audio_ms, Some(period));
            assert_eq!(c.tick_wait, None);
            let log = c.audio.as_mut().unwrap().music_mut().unwrap().take_log();
            let pcm = samples.take();
            assert_eq!(log.len(), 1);
            assert_eq!(pcm.len(), 4 * 400 * 2);
            (log, c.unsync, pcm)
        };
        assert_eq!(run(period - 1), run(period));
    }

    // spec: S-0201 claims 2 to 4, 8 and 9, S-0701 claim 30.
    #[test]
    fn early_input_does_not_restore_cancelled_stale_or_unarmed_waits() {
        for stop in [
            "pause",
            "focus",
            "hide",
            "speed",
            "pending speed change",
            "unarmed",
        ] {
            let mut c = started_client(if stop == "pending speed change" { 4 } else { 2 });
            c.audio = Some(running_audio());
            c.update(0);
            c.schedule_tick_wait(0, true, stop == "unarmed");
            c.update(20);
            match stop {
                "pause" => {
                    c.session.as_mut().unwrap().paused = true;
                    c.schedule_tick_wait(21, true, true);
                    c.session.as_mut().unwrap().paused = false;
                }
                "focus" => {
                    c.focus(false);
                    c.focus(true);
                }
                "hide" => c.schedule_tick_wait(21, false, false),
                "speed" => {
                    c.session.as_mut().unwrap().speed = 4;
                    c.update(22);
                    c.session.as_mut().unwrap().speed = 2;
                }
                "pending speed change" => {
                    // The slower cycle had an armed wait. An outstanding
                    // redraw prevents arming the new, shorter cycle.
                    c.session.as_mut().unwrap().speed = 2;
                    c.schedule_tick_wait(22, true, true);
                }
                _ => {}
            }
            c.schedule_tick_wait(32, true, true);
            c.update(34);
            assert_eq!(c.play_audio_ms, Some(34), "{stop}");
            assert_eq!(c.tick_wait, None);
        }
    }

    // spec: S-0201 claims 2 to 4, S-0701 claim 30. Early redraws feed the
    // device without advancing play. Stalls and unarmed updates (including
    // benchmark frames) keep the timestamp supplied by the caller.
    #[test]
    fn gameplay_audio_uses_a_deadline_only_for_a_live_tick_wait() {
        let period = ui_setup::period_ms(2);
        for (now, arm, expected) in [
            (period - 1, true, 0),
            (2 * period, true, 2 * period),
            (period + 2, false, period + 2),
        ] {
            let mut c = started_client(2);
            c.audio = Some(running_audio());
            c.update(0);
            if arm {
                c.schedule_tick_wait(0, true, false);
            }
            c.update(now);
            assert_eq!(c.last_audio_pump, Some(now));
            assert_eq!(c.play_audio_ms, Some(expected));
        }
    }

    // spec: S-0701 claim 30, S-0703 claims 6 and 10. Compare feeds
    // between fixed tick timestamps in both skirmish and lockstep.
    #[test]
    fn intermediate_audio_feeds_do_not_add_gameplay_music_picks() {
        let run = |network, pump| {
            let mut c = if network {
                network_game()
            } else {
                started_client(6)
            };
            short_shuffled_music(&mut c);
            c.update(0);
            let after_tick = c.unsync.clone();
            if pump {
                for t in [20, 40, 60, 80] {
                    c.background_pump(t);
                }
                assert_eq!(c.unsync, after_tick);
            }
            let period = if network {
                ui_setup::net_period_ms(6)
            } else {
                ui_setup::period_ms(6)
            };
            c.update(period);
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 2);
            let log = c.audio.as_mut().unwrap().music_mut().unwrap().take_log();
            assert_eq!(log.len(), 2);
            assert_ne!(c.unsync, after_tick);
            (log, c.unsync)
        };
        for network in [false, true] {
            assert_eq!(run(network, false), run(network, true));
        }
    }

    // spec: S-0701 claims 13 and 14. Two different 300-frame samples at
    // pitch 100, both played in random order on every indefinite loop.
    pub(in crate::game) fn recorded_loop(c: &mut Client) -> (InstanceId, Samples) {
        let (mut audio, samples) = recording_audio();
        let mut entry = glasnost_audio::catalog::SoundEntry::new("Pair", &["first", "second"]);
        entry.control.all = true;
        entry.control.random = true;
        entry.control.looped = true;
        let mut catalog = SoundCatalog::new();
        catalog.insert(entry);
        audio.set_catalog(catalog);
        for (name, period) in [("first", 40), ("second", 20)] {
            let pcm = Pcm::synthetic_tone(8_000, 1, 300, period, 8_000, 1);
            assert!(audio.bank_mut().add_pcm(name, pcm));
        }
        let s = c.session.as_ref().unwrap();
        audio.start(s.play.world(), s.play.local);
        let id = audio.play_named(Some("Pair"), Where::Screen).unwrap();
        c.audio = Some(audio);
        (id, samples)
    }

    // spec: S-0701 claims 14 and 30. The second 400-frame feed crosses
    // the 600-frame body boundary. Compare against continuous frames at
    // equal sample counts. The current mixer advances loops in render(),
    // so this does not establish claim 30's output-independent completion.
    #[test]
    fn interleaved_feeds_match_continuous_frames_for_a_random_loop() {
        let run = |network, interleaved| {
            let mut c = if network {
                network_game()
            } else {
                started_client(6)
            };
            let (id, samples) = recorded_loop(&mut c);
            c.update(0);
            let mut streams = vec![c.unsync.clone()];
            for t in [20, 40, 60, 80] {
                if interleaved {
                    if network {
                        c.background_audio(t);
                    } else {
                        c.background_pump(t);
                    }
                } else {
                    c.update(t);
                }
                streams.push(c.unsync.clone());
            }
            c.update(if network {
                ui_setup::net_period_ms(6)
            } else {
                ui_setup::period_ms(6)
            });
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 2);
            let mixer = c.audio.as_ref().unwrap().mixer();
            assert!(mixer.is_playing(id));
            assert_eq!(mixer.draws(id).unwrap().0, 100);
            let pcm = samples.take();
            assert_eq!(pcm.len(), 6 * 400 * 2);
            assert!(pcm.iter().any(|&v| v != 0));
            (streams, c.unsync, pcm)
        };
        for network in [false, true] {
            assert_eq!(run(network, true), run(network, false));
        }
    }

    // spec: S-0701 claim 26. The old match's caption cannot wake the
    // loading screen while the client waits for a new copy of the map.
    #[test]
    fn disconnect_discards_caption_deadlines_before_rejoin_load() {
        use glasnost_net::lobby::{FromRelay, wire};
        let mut c = network_game();
        let begin = c.net.as_ref().unwrap().begin.clone().unwrap();
        c.captions.push("READY", 0);
        assert!(c.frame().0.texts().contains(&"READY"));
        assert_eq!(c.captions.next_expiry(), Some(CAPTION_MS));
        TEST_LINK_STATE.set(crate::game::link::LinkState::Closed("test".into()));
        assert!(c.background_pump(10));
        assert_eq!(c.shell.screen, Screen::Multiplayer);
        assert!(c.session.is_none());
        assert!(c.captions.texts().is_empty());
        assert_eq!(c.captions.next_expiry(), None);
        TEST_LINK_STATE.set(crate::game::link::LinkState::Open);
        c.net_menu(NetHit::Reconnect);
        TEST_LINK_REPLY.set(Some(wire::encode(&FromRelay::Rejoined(begin))));
        c.update(20);
        assert!(c.job.take().is_some(), "the map load is in flight");
        assert_eq!(c.shell.screen, Screen::Game);
        let now = CAPTION_MS + 1;
        c.update(now);
        let _ = c.frame();
        assert!(!c.redraw_due(now));
        assert_eq!(c.next_wake_ms(now), c.net_wait_ms(now));
    }

    fn room_with_chat() -> Client {
        use glasnost_net::lobby::{MapChoice, MemberView, Offered, RoomView};
        use glasnost_ui::chat::Line;

        TEST_LINK_STATE.with(|s| *s.borrow_mut() = crate::game::link::LinkState::Open);
        let mut c = hosting_client();
        c.shell.screen = Screen::Room;
        let net = c.net.as_mut().unwrap();
        net.room = Some(RoomView {
            seat_revision: 0,
            idle: Default::default(),
            content: None,
            code: "SYNTH".into(),
            you: 1,
            host: 1,
            build: "test".into(),
            rules_hash: "test".into(),
            offered: Offered {
                countries: 2,
                credits: (1000, 5000),
                units: (1, 9),
                default_credits: 2000,
                default_units: 3,
            },
            map: MapChoice {
                hash: "map-synthetic".into(),
                label: "synthetic".into(),
                starts: 2,
            },
            setup: ui_setup::Setup::new(&minimal_install().setup),
            members: vec![MemberView {
                id: 1,
                row: 0,
                name: "One".into(),
                ready: false,
            }],
        });
        net.chat.push((
            1000,
            Line {
                who: "One".into(),
                text: "hi".into(),
                notice: false,
            },
        ));
        c
    }

    // nocite: the relay's room and chat can change at an unchanged length
    // while no user events or simulation ticks are driving a redraw.
    #[test]
    fn background_updates_notice_room_and_chat_edits_and_chat_expiry() {
        let mut c = room_with_chat();
        c.update(1000);
        let _ = c.frame();
        let _ = c.frame_rgba();
        assert!(!c.background_pump(1050));
        c.net.as_mut().unwrap().room.as_mut().unwrap().members[0].ready = true;
        let _ = c.frame_rgba();
        assert!(c.background_pump(1100));
        let _ = c.frame();
        assert!(!c.background_pump(1150));
        c.net.as_mut().unwrap().chat[0].1.text = "ok".into();
        assert!(c.background_pump(1200));

        c.session = started_client(4).session;
        c.session.as_mut().unwrap().paused = true;
        c.shell.screen = Screen::Game;
        c.update(1250);
        let _ = c.frame();
        assert!(!c.redraw_due(10999));
        assert!(c.background_pump(11000), "a visible line expired");
        let _ = c.frame();
        assert!(!c.redraw_due(11001), "the expiry has been drawn");
    }

    // Disconnect must clear the old Multiplayer targets immediately.
    // Even after the next draw, only a fresh press may use the new ones.
    fn disconnect_during_press(mut c: Client, action: NetHit, drawn: bool, touch: bool) {
        use crate::game::link::LinkState;
        use glasnost_net::lobby::{ToRelay, wire};
        let mods = Modifiers::default();
        c.net_targets = c.netform.view(c.ui_size(), "", false, false, None).1;
        let _ = c.frame();
        let target = if drawn { action } else { NetHit::Host };
        let at = if target == NetHit::Reconnect {
            Point::new(437, 416)
        } else {
            c.net_targets.rect_of(&NetHit::Host).unwrap().centre()
        };
        if touch {
            c.touch(touch::Phase::Start, 1, at, 0, mods);
            assert!(c.touches.active());
        } else {
            c.pointer_down(Button::Left, at);
        }
        TEST_LINK_STATE.set(LinkState::Closed("test".into()));
        assert!(c.background_pump(10));
        assert_eq!(c.shell.screen, Screen::Multiplayer);
        TEST_LINK_STATE.set(LinkState::Open);
        TEST_LINK_SENT.set(None);
        if drawn {
            let _ = c.frame();
        }
        assert_eq!(c.net_targets.hit(at), drawn.then_some(target));
        if touch {
            c.touch(touch::Phase::End, 1, at, 20, mods);
        } else {
            c.pointer_up(Button::Left, at, mods);
        }
        assert!(
            TEST_LINK_SENT.take().is_none(),
            "{action:?} drawn={drawn} touch={touch}"
        );
        assert!(c.net.is_none());
        let _ = c.frame();
        let new = c.net_targets.rect_of(&action).unwrap().centre();
        if touch {
            c.touch(touch::Phase::Start, 2, new, 30, mods);
            c.touch(touch::Phase::End, 2, new, 40, mods);
        } else {
            access_tests::click_at(&mut c, new);
        }
        let sent = wire::decode(&TEST_LINK_SENT.take().unwrap()).unwrap();
        assert!(matches!(
            (action, sent),
            (NetHit::Reconnect, ToRelay::Rejoin { .. }) | (NetHit::Host, ToRelay::Create { .. })
        ));
    }

    // nocite: network menu transitions.
    #[test]
    fn disconnect_cancels_game_and_room_presses_before_the_next_layout() {
        for drawn in [true, false] {
            for touch in [false, true] {
                disconnect_during_press(network_game(), NetHit::Reconnect, drawn, touch);
                disconnect_during_press(room_with_chat(), NetHit::Host, drawn, touch);
            }
        }
    }

    // spec: S-0201 claim 16, S-0410 claim 11, S-0214 claim 18.
    // A disconnect spends the drag. Only blur permits a new tap without
    // receiving the old finger's release, even after the game is gone.
    #[test]
    fn blur_after_disconnect_frees_reconnect_for_a_new_finger() {
        use crate::game::link::LinkState;
        use glasnost_net::lobby::ToRelay;
        use touch::Phase;
        let mods = Modifiers::default();
        for radar in [true, false] {
            for release_focused in [None, Some(false), Some(true)] {
                let mut c = chat_over_direct_capture(radar);
                let game = Point::new(if radar { 760 } else { 650 }, 80);
                let start = c.clock;
                c.touch(Phase::Start, 1, game, start, mods);
                assert_eq!(c.touch_radar_id, radar.then_some(1));
                assert_eq!(c.touch_box_id, (!radar).then_some(1));

                TEST_LINK_STATE.set(LinkState::Closed("test".into()));
                assert!(c.background_pump(start + 10));
                assert_eq!(c.shell.screen, Screen::Multiplayer);
                TEST_LINK_STATE.set(LinkState::Open);
                c.set_insets(SafeArea::ZERO, 0);
                let _ = c.frame();
                c.scroll_screen(c.scroll_metrics.max_scroll());
                let _ = c.frame();
                assert!(c.session.is_none() && c.keyboard.is_none());
                let button = c.net_targets.rect_of(&NetHit::Reconnect).unwrap();
                let at = c.ui_scale().rect(button).centre();
                c.touch(Phase::Start, 3, at, start + 20, mods);
                c.touch(Phase::End, 3, at, start + 30, mods);
                assert_eq!(take_relay_packet(), None);
                let blur = start + 30 + touch::MOUSE_QUIET_MS;
                assert!(c.mouse_quiet(blur));

                let mut last_touch = blur;
                for (focused, now) in [(false, blur), (true, blur + 10)] {
                    c.sync_clock(now);
                    c.focus(focused);
                    if release_focused == Some(focused) {
                        last_touch = now + 5;
                        c.touch(Phase::End, 1, at, last_touch, mods);
                    }
                    assert_eq!(take_relay_packet(), None);
                }
                let ready = last_touch + touch::MOUSE_QUIET_MS;
                assert!(c.mouse_quiet(ready - 1));
                c.sync_clock(ready);
                assert!(!c.mouse_quiet(ready));
                c.touch(Phase::Start, 2, at, ready, mods);
                assert_eq!(take_relay_packet(), None);
                c.touch(Phase::End, 2, at, ready + 10, mods);
                assert!(matches!(take_relay_packet(), Some(ToRelay::Rejoin { .. })));
                c.touch(Phase::End, 2, at, ready + 11, mods);
                assert_eq!(take_relay_packet(), None);
            }
        }
    }

    fn menu_settings_button() -> (Client, Point) {
        let c = access_tests::client((393, 852), 100);
        let settings = c.menu_targets.rect_of(&MenuHit::Settings).unwrap();
        let at = c.ui_scale().rect(settings).centre();
        (c, at)
    }

    // nocite: a captured release may arrive on either side of refocus.
    #[test]
    fn menu_blur_drops_late_touch_and_mouse_releases() {
        use touch::Phase;
        let mods = Modifiers::default();
        for touch in [true, false] {
            for release_focused in [false, true] {
                let (mut c, at) = menu_settings_button();
                if touch {
                    c.touch(Phase::Start, 1, at, 0, mods);
                } else {
                    c.pointer_down(Button::Left, at);
                }
                c.sync_clock(100);
                c.focus(false);
                if release_focused {
                    c.focus(true);
                }
                if touch {
                    c.touch(Phase::End, 1, at, 150, mods);
                } else {
                    c.pointer_up(Button::Left, at, mods);
                }
                c.focus(true);
                assert_eq!(
                    c.shell.screen,
                    Screen::Menu,
                    "touch={touch} release_focused={release_focused}"
                );
            }
        }
    }

    // nocite: an application blur can cost the menu its touch release.
    #[test]
    fn menu_blur_without_release_allows_a_fresh_touch_or_mouse_click() {
        use touch::Phase;
        let mods = Modifiers::default();
        for touch in [true, false] {
            let (mut c, at) = menu_settings_button();
            c.touch(Phase::Start, 1, at, 0, mods);
            c.sync_clock(100);
            c.focus(false);
            c.sync_clock(200);
            c.focus(true);
            assert_eq!(c.shell.screen, Screen::Menu);
            if touch {
                c.touch(Phase::Start, 2, at, 210, mods);
                c.touch(Phase::End, 2, at, 220, mods);
            } else {
                let ready = 100 + touch::MOUSE_QUIET_MS;
                assert!(c.mouse_quiet(ready - 1));
                c.sync_clock(ready);
                assert!(!c.mouse_quiet(ready));
                access_tests::click_at(&mut c, at);
            }
            assert_eq!(c.shell.screen, Screen::Settings);
        }
    }

    // nocite: room controls must not consume delayed button releases.
    #[test]
    fn room_blur_cancels_pending_click_without_silencing_the_mouse() {
        use glasnost_net::lobby::ToRelay;
        let mut c = room_with_chat();
        let _ = c.frame();
        let back = c.setup_targets.rect_of(&SetupHit::Back).unwrap();
        let at = c.ui_scale().rect(back).centre();
        assert!(matches!(take_relay_packet(), Some(ToRelay::Create { .. })));
        c.pointer_down(Button::Left, at);
        c.focus(false);
        c.focus(true);
        c.pointer_up(Button::Left, at, Modifiers::default());
        assert_eq!(c.shell.screen, Screen::Room);
        assert_eq!(take_relay_packet(), None);
        assert!(!c.mouse_quiet(c.clock));
        access_tests::click_at(&mut c, at);
        assert_eq!(c.shell.screen, Screen::Multiplayer);
        assert_eq!(take_relay_packet(), Some(ToRelay::Leave));
    }

    // nocite: a game chat line expires on the device's displayed clock.
    #[test]
    fn snapshots_leave_chat_expiry_due_until_a_device_frame() {
        for now in [11_000, 11_250] {
            let mut c = room_with_chat();
            c.session = started_client(4).session;
            c.session.as_mut().unwrap().paused = true;
            c.shell.screen = Screen::Game;
            c.update(1_250);
            assert!(c.frame().0.texts().contains(&"One: hi"));
            c.sync_clock(10_999);
            let _ = c.frame_rgba();
            assert!(!c.redraw_due(10_999));
            assert!(!c.background_pump(10_999));
            c.sync_clock(now);
            assert!(c.redraw_due(now));
            let _ = c.frame_rgba();
            let _ = c.frame_rgba();
            assert_eq!(c.network_view.as_ref().unwrap().chat_expiry, Some(11_000));
            assert!(c.redraw_due(now));
            assert!(c.background_pump(now));
            assert!(!c.frame().0.texts().contains(&"One: hi"));
            assert!(!c.redraw_due(now));
            assert!(!c.background_pump(now + 50));
        }
    }

    // nocite: our own multiplayer relay connection status and background network pump
    #[test]
    fn connecting_to_open_link_triggers_redraw_without_room_response() {
        TEST_LINK_STATE.with(|s| *s.borrow_mut() = crate::game::link::LinkState::Connecting);
        let mut c = hosting_client();
        c.update(1_000);
        let (list_connecting, _) = c.frame();
        assert!(
            list_connecting
                .texts()
                .iter()
                .any(|t| t.contains("Connecting to the relay")),
            "expected connecting status on frame"
        );

        // Still connecting: background_pump requests no redundant redraw.
        assert!(!c.background_pump(1_050));

        // Link completes handshake without a room response yet: must request redraw.
        TEST_LINK_STATE.with(|s| *s.borrow_mut() = crate::game::link::LinkState::Open);
        let _ = c.frame_rgba();
        assert!(c.background_pump(1_100));
        let (list_waiting, _) = c.frame();
        assert!(
            list_waiting
                .texts()
                .iter()
                .any(|t| t.contains("Waiting for the relay")),
            "expected waiting status after link opens"
        );

        // Once drawn, staying open with no messages requests no redundant redraw.
        assert!(!c.background_pump(1_150));
    }
}
