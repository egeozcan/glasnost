//! The game client's window: winit events into [`Client`], its frames
//! through the 2D batch (`glasnost_render::batch2d`) onto the surface, and
//! its jobs run on a native worker or on the page's event loop.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use glasnost_render::batch2d::Batch2d;
use glasnost_render::gpu::{self, BackendChoice};
use glasnost_render::map_gpu::{COLOR_FORMAT, MapRenderer, targets};
use glasnost_render::wgpu;
use glasnost_sim::targeting::Modifiers;
use glasnost_ui::geom::Point;
#[cfg(target_arch = "wasm32")]
use glasnost_vfs::PickedFile;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{self, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use super::bench::{self, Bench, FrameEnd};
use super::client::{Client, Key, ModChoice};
#[cfg(target_arch = "wasm32")]
use super::client::{Done, run_job};
#[cfg(not(target_arch = "wasm32"))]
use super::native_jobs::{Finished, Loader};
use super::play::Button;
use super::pump::Pump;
use super::session::{MAP_IMAGE, RADAR_IMAGE, Session};
use super::touch;
use crate::Status;
use crate::redraw::{Drawn, Hidden, now_ms};
use glasnost_ui::shell::Screen;

/// The digit a digit key or a keypad digit key stands for.
fn digit_of(k: keyboard::PhysicalKey) -> Option<char> {
    use keyboard::KeyCode as C;
    let keyboard::PhysicalKey::Code(c) = k else {
        return None;
    };
    let n = match c {
        C::Digit0 | C::Numpad0 => 0,
        C::Digit1 | C::Numpad1 => 1,
        C::Digit2 | C::Numpad2 => 2,
        C::Digit3 | C::Numpad3 => 3,
        C::Digit4 | C::Numpad4 => 4,
        C::Digit5 | C::Numpad5 => 5,
        C::Digit6 | C::Numpad6 => 6,
        C::Digit7 | C::Numpad7 => 7,
        C::Digit8 | C::Numpad8 => 8,
        C::Digit9 | C::Numpad9 => 9,
        _ => return None,
    };
    char::from_digit(n, 10)
}

/// Options for [`run_game`].
#[derive(Clone, Debug, Default)]
pub struct GameOptions {
    /// Backend policy.
    pub backend: BackendChoice,
    /// Install folder to read at start (native).
    pub game_dir: Option<String>,
    /// Close after presenting this many frames (smoke tests).
    pub exit_after_frames: Option<u64>,
    /// The relay address the multiplayer screen starts with (`--relay`,
    /// `?relay=`); `None`: [`super::link::DEFAULT_RELAY`].
    pub relay: Option<String>,
    /// How the client opens a link to a relay, when the platform gives one
    /// (the web shell's WebSocket); `None`: the built-in native link.
    pub connect: Option<super::link::Connect>,
    /// Browser-hosted rooms and invitations, when the platform offers them.
    pub browser_rooms: Option<super::link::BrowserRooms>,
    /// How the client opens direct links to its game's peers, when the
    /// platform gives one (the web shell's RTCPeerConnection, M9 N7);
    /// `None`: the built-in one ([`super::direct::platform_direct`]).
    pub direct: Option<super::direct::OpenPairFn>,
    /// No direct links in this run (`--relay-only`, `?direct=off`): the
    /// relay carries everything.
    pub relay_only: bool,
    /// The direct links' STUN or TURN servers, space-separated URLs
    /// (`--ice`, `?ice=`); `None`: the settings' (none by default).
    pub ice: Option<String>,
    /// How the client stores a desync report, when the platform gives one
    /// (the web shell's download); `None`: the built-in native file.
    pub report: Option<super::report::SaveReport>,
    /// A test client ([`Client::set_test`]) with this perturbation, if any
    /// (the native client in a debug build with `GLASNOST_PERTURB` set).
    pub test: Option<Option<glasnost_net::desync::Perturb>>,
    /// Run the performance benchmark (`--bench`, `?bench=`, M8 step C4)
    /// instead of the menus, and close (natively) when it is done.
    pub bench: Option<super::bench::BenchOptions>,
    /// Mirror the game's view centre and selection count into the page
    /// (`?probe=1`, web only) for the browser checks of touch and touchpad
    /// scrolling: `data-glasnost-view` holds `x,y` and
    /// `data-glasnost-selected` the count, in a game. `data-glasnost-map`
    /// identifies a preview and the map loaded from it in the generator test.
    pub probe: bool,
    /// Start the skirmish setup with our own *Dummy mode* on (`--dummy`,
    /// #439).
    pub dummy: bool,
    /// Local game rules selected before the install is opened.
    pub rule_files: super::RuleFiles,
    /// Explicit local skirmish strategy for Lua seats (native only).
    pub lua_ai: Option<glasnost_ai::lua::Program>,
    /// Explicit local skirmish generator or a recoverable file error.
    pub lua_map: Option<Result<String, String>>,
    /// Desktop mod snapshot to apply once the install is ready.
    pub mod_package: Option<super::mod_package::ModLibrary>,
    /// Override for the built-in curated mod catalog feed URL.
    pub default_catalog_url: Option<String>,
    /// Startup shareable mod deep link (`?mod=&sha256=` or `--mod-url --mod-sha256`)
    /// or its validation error.
    pub startup_mod_link: Option<Result<super::mod_url::ModLink, String>>,
    /// Startup catalog feed deep link (`?catalog=` or `--catalog-url`) or its
    /// validation error.
    pub startup_catalog_url: Option<Result<super::mod_url::ValidatedUrl, String>>,
    /// Async IndexedDB persistence hooks for browser builds.
    #[cfg(target_arch = "wasm32")]
    pub web_mod_store: Option<super::mod_store::WebModStore>,
    /// Browser `fetch()` transport for remote mod catalogs and ZIP archives.
    #[cfg(target_arch = "wasm32")]
    pub web_mod_fetch: Option<super::mod_fetch::RemoteFetcher>,
}

impl GameOptions {
    /// Input and asynchronous completions can arrive after a long idle wait.
    /// Only the benchmark advances its own virtual clock (`Bench::before_frame`).
    fn sync_event_clock(&self, client: &mut Client, now: i64) {
        if self.bench.is_none() {
            client.sync_clock(now);
        }
    }

    fn focus_client(&self, client: &mut Client, on: bool, now: i64) {
        if self.bench.is_some() {
            // The benchmark owns both focus and pacing, even between frames.
            return;
        }
        client.sync_clock(now);
        client.focus(on);
        if !on {
            // spec: S-0701 claim 30 (apply Stand::Unfocused immediately,
            // even if the hidden window draws no further frames).
            let _ = client.background_pump(now);
        }
    }
}

#[path = "window_files.rs"]
mod match_files;

/// A queue callback may already be in the event loop when a game ends.
#[derive(Clone, Copy)]
pub(super) struct AtlasRetired(u64);

impl AtlasRetired {
    /// Consume this game's pending wait and report whether to request a frame.
    pub(super) fn handle(self, client: &mut Client) -> bool {
        if self.0 != client.game_serial {
            return false;
        }
        client.session.as_mut().is_some_and(|s| {
            std::mem::take(&mut s.gpu_recheck_waiting_retire)
                && s.pending_gpu_recheck
                && !s.redraw_suppressed()
        })
    }
}

/// Events delivered to the game's loop.
enum GameEvent {
    File(
        std::sync::Weak<()>,
        Result<super::client::FileAnswer, String>,
    ),
    Graphics(Box<Result<Gfx, String>>),
    /// Fired when a retired GPU atlas finishes via `queue.on_submitted_work_done`
    /// so an F05 completion-driven recheck can run once without busy-polling.
    AtlasRetired(AtlasRetired),
    #[cfg(not(target_arch = "wasm32"))]
    Done(Finished),
    #[cfg(target_arch = "wasm32")]
    Done(Box<Done>),
    #[cfg(target_arch = "wasm32")]
    Picked(Vec<PickedFile>),
    #[cfg(target_arch = "wasm32")]
    ModPicked(Arc<()>, Option<web_sys::File>),
    #[cfg(target_arch = "wasm32")]
    ModStoreLoaded(u64, super::mod_store::HydrateOutcome),
    #[cfg(target_arch = "wasm32")]
    ModSaveDone(u64, Result<(), String>),
    #[cfg(target_arch = "wasm32")]
    Mobile(u8, MobileInput),
    #[cfg(target_arch = "wasm32")]
    InsetsChanged,
}

/// Opens the game window. Native: blocks until it closes. Web: starts the
/// loop on the browser's and returns.
pub fn run_game(mut options: GameOptions) -> Result<(), winit::error::EventLoopError> {
    let event_loop = EventLoop::<GameEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let mut client = Client::with_rules(options.rule_files.clone());
    if let Some(store) = crate::settings::platform_store() {
        client.attach_store(store);
    }
    client.can_quit = !cfg!(target_arch = "wasm32");
    if let Some(r) = options.relay.as_deref().filter(|r| !r.is_empty()) {
        client.netform.relay = r.to_owned();
    }
    if let Some(c) = options.connect {
        client.connect = Some(c);
    }
    if let Some(rooms) = options.browser_rooms {
        client.browser_connect = Some(rooms.connect);
        if rooms.invited {
            client.set_pending_browser_invite(true);
        }
    }
    if let Some(d) = options.direct {
        client.direct = Some(std::rc::Rc::new(d));
    }
    if options.relay_only {
        client.direct = None;
    }
    if let Some(ice) = options.ice.as_deref() {
        client.ice = super::direct::Ice::from_urls(ice);
    }
    if let Some(r) = options.report {
        client.save_report = Some(r);
        client.save_path_report = Some(r);
    }
    if let Some(p) = options.test {
        client.set_test(p);
    }
    // design: #439 (`--dummy`: the skirmish setup starts with dummy mode on)
    client.shell.dummy = options.dummy;
    client.lua_ai = options.lua_ai.clone();
    client.lua_map = options.lua_map.clone();
    client.startup_mod = options.mod_package.take();
    if let Some(url) = options.default_catalog_url.clone() {
        client.set_default_catalog_url(url);
    }
    client.set_startup_mod_link(options.startup_mod_link.take());
    client.set_startup_catalog_url(options.startup_catalog_url.take());
    client.benchmark = options.bench.is_some();
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(fetcher) = options.web_mod_fetch {
            client.set_remote_fetcher(fetcher);
        }
        client.set_web_mod_store_attached(options.web_mod_store.is_some());
    }
    #[cfg(not(target_arch = "wasm32"))]
    if options.rule_files.is_empty()
        && options.lua_ai.is_none()
        && options.lua_map.is_none()
        && options.bench.is_none()
        && client.startup_mod.is_none()
        && let Some(store) = super::mod_store::platform_mod_store()
    {
        client.attach_mod_store(store);
    }
    if cfg!(not(target_arch = "wasm32")) && options.game_dir.is_none() {
        client.status = "Start with --game-dir DIR to read an install.".into();
    }
    let host = if cfg!(target_arch = "wasm32") {
        "web"
    } else {
        "native-window"
    };
    let bench = options.bench.clone().map(|o| Bench::new(o, host));
    if bench.is_some() {
        client.status = "Benchmark: pick the game folder.".into();
    }
    let app = GameApp {
        bench,
        options,
        client,
        #[cfg(not(target_arch = "wasm32"))]
        loader: {
            let proxy = proxy.clone();
            Loader::new(move |f| {
                let _ = proxy.send_event(GameEvent::Done(f));
            })
        },
        proxy,
        window: None,
        gfx: None,
        started: false,
        mods: ModifiersState::empty(),
        viewport: Viewport::default(),
        cursor_hidden: false,
        pump: Pump::default(),
        probed: None,
        display_probed: String::new(),
        insets_probed: String::new(),
        text_probed: String::new(),
        #[cfg(target_arch = "wasm32")]
        map_probed: String::new(),
        #[cfg(target_arch = "wasm32")]
        room_probed: String::new(),
        #[cfg(target_arch = "wasm32")]
        mods_probed: String::new(),
        #[cfg(target_arch = "wasm32")]
        mod_persist_probed: String::new(),
        #[cfg(target_arch = "wasm32")]
        files_probed: String::new(),
        hidden: Hidden::default(),
        redraw_requested: false,
        recovery: Recovery::default(),
        #[cfg(target_arch = "wasm32")]
        mobile_bridge: std::rc::Rc::new(MobileBridgeState::default()),
        #[cfg(target_arch = "wasm32")]
        web_mod_load_gen: 0,
        #[cfg(target_arch = "wasm32")]
        web_mod_save: super::client::ModSaveTracker::default(),
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut app = app;
        event_loop.run_app(&mut app)
    }
    #[cfg(target_arch = "wasm32")]
    {
        use winit::platform::web::EventLoopExtWebSys;
        event_loop.spawn_app(app);
        Ok(())
    }
}

/// A seed for the next game from the host clock (S-0202 claim 8: the game
/// starts from one seed; how a skirmish picks it is the client's).
fn host_seed() -> u32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u32)
            | 1
    }
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Date::now() as u64 as u32) | 1
    }
}

struct GameApp {
    /// The performance benchmark's run, when one was asked for.
    bench: Option<Bench>,
    options: GameOptions,
    client: Client,
    #[cfg(not(target_arch = "wasm32"))]
    loader: Loader,
    proxy: EventLoopProxy<GameEvent>,
    window: Option<Arc<Window>>,
    gfx: Option<Gfx>,
    started: bool,
    mods: ModifiersState,
    viewport: Viewport,
    /// The system pointer is hidden for the game's own cursor.
    cursor_hidden: bool,
    /// Keeps a network game going while no frames are drawn (the M9 exit
    /// run).
    pump: Pump,
    /// The probe last published ([`GameOptions::probe`]): `(view, selected, render_scale)`.
    probed: Option<((i32, i32), usize, u32)>,
    /// The display probe last published ([`publish_display`]).
    display_probed: String,
    /// The insets probe last published ([`publish_insets`]).
    insets_probed: String,
    /// The active text probe last published ([`publish_text`]).
    text_probed: String,
    #[cfg(target_arch = "wasm32")]
    map_probed: String,
    #[cfg(target_arch = "wasm32")]
    room_probed: String,
    #[cfg(target_arch = "wasm32")]
    mods_probed: String,
    #[cfg(target_arch = "wasm32")]
    mod_persist_probed: String,
    #[cfg(target_arch = "wasm32")]
    files_probed: String,
    /// Whether the window is hidden, so that it asks for no redraw (#99).
    hidden: Hidden,
    /// Whether a redraw has already been requested and has not yet started.
    redraw_requested: bool,
    /// Rebuilds of a lost device or surface (design: render (#100)).
    recovery: Recovery,
    /// Shared state for the live mobile IME composition bridge (`#glasnost-text`).
    #[cfg(target_arch = "wasm32")]
    mobile_bridge: std::rc::Rc<MobileBridgeState>,
    /// Monotonic generation for async IndexedDB mod library loads (ignores stale replies).
    #[cfg(target_arch = "wasm32")]
    web_mod_load_gen: u64,
    /// Monotonic generation tracker for async IndexedDB mod library saves (ignores stale replies).
    #[cfg(target_arch = "wasm32")]
    web_mod_save: super::client::ModSaveTracker,
}

/// Layout is sampled only on browser viewport events. Keep the CSS distances
/// unrounded so a settings change can refit the UI without another DOM read.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct WebViewport {
    css_size: (i32, i32),
    dpr: f64,
    top: f64,
    right: f64,
    bottom: f64,
    left: f64,
    keyboard: f64,
}

/// Winit reports CSS positions multiplied by the DPR at the time of input.
/// Keep the original value so repeated resizes never round-trip a projection.
#[derive(Clone, Copy, Default)]
struct PointerEvent {
    raw: (f64, f64),
    #[cfg(any(target_arch = "wasm32", test))]
    dpr: Option<f64>,
}

/// Mouse, touch, wheel and CSS distances all pass through the same window
/// and device-clamped surface before the display and UI scales apply.
#[derive(Default)]
struct Viewport {
    window_size: (u32, u32),
    #[cfg(any(target_arch = "wasm32", test))]
    web: Option<WebViewport>,
    /// A mouse button carries no position. Project the last event through
    /// the current canvas, device clamp and display factor at click time.
    mouse: PointerEvent,
    /// Keep a suppressed sample separate until a button can use it. A
    /// refit must still follow the old hover if a late touch arrived on blur.
    quiet_mouse: Option<PointerEvent>,
    /// A touch hides hover but leaves the mouse in place. CursorLeft
    /// retires the sample for hover, keeping it only for captured buttons.
    mouse_present: bool,
    /// Only a live hover follows a display change. A captured release
    /// still needs the last position after CursorLeft (S-0214 claim 34).
    hover: Option<Point>,
    /// Touch opens the mobile keyboard when a canvas text field is focused.
    #[cfg(any(target_arch = "wasm32", test))]
    touch_input: bool,
}

impl Viewport {
    /// A browser can change its pixel ratio without resizing the canvas.
    #[cfg(any(target_arch = "wasm32", test))]
    fn sync_web(&mut self, client: &mut Client, options: &GameOptions, web: WebViewport) {
        let current = client.display();
        if options.bench.is_none() && web.dpr != current.host_scale {
            client.set_window(current.physical, web.dpr);
        }
        self.web = Some(web);
        self.refit(client, options);
    }

    fn event(&self, raw: (f64, f64)) -> PointerEvent {
        PointerEvent {
            raw,
            #[cfg(any(target_arch = "wasm32", test))]
            dpr: self.web.as_ref().map(|web| web.dpr),
        }
    }

    /// The backing store can change before or after the ratio. Preserve
    /// ordinary fractional DPR input exactly when the rounded extent
    /// already matches that axis.
    fn window_point(&self, event: PointerEvent) -> (f64, f64) {
        #[cfg(any(target_arch = "wasm32", test))]
        if let (Some(web), Some(dpr)) = (&self.web, event.dpr) {
            let axis = |v: f64, css: i32, pixels: u32| {
                let span = f64::from(css) * web.dpr;
                if pixels == 0 || span <= 0.0 || dpr <= 0.0 {
                    return v;
                }
                let matches = span.round() == f64::from(pixels);
                if matches && dpr == web.dpr {
                    return v;
                }
                // Division can put an integer CSS position just below its
                // pixel. Restore it only if it reproduces the exact input.
                let pos = v / dpr;
                let whole = pos.round();
                let pos = if whole * dpr == v { whole } else { pos };
                if matches {
                    pos * web.dpr
                } else {
                    // Project CSS straight onto the retained backing. Going
                    // through the current DPR twice can lose an edge pixel.
                    project_axis(pos, css as u32, pixels)
                }
            };
            return (
                axis(event.raw.0, web.css_size.0, self.window_size.0),
                axis(event.raw.1, web.css_size.1, self.window_size.1),
            );
        }
        // Native events and input before the first web layout are physical.
        event.raw
    }

    fn surface(&self, client: &Client, event: PointerEvent) -> (f64, f64) {
        let physical = self.window_point(event);
        let (w, h) = client.display().physical;
        surface_point(physical, self.window_size, (w as u32, h as u32))
    }

    fn event_to_surface(&self, client: &Client, event: (f64, f64)) -> (f64, f64) {
        self.surface(client, self.event(event))
    }

    fn touch(&self, client: &Client, event: (f64, f64)) -> Point {
        let (x, y) = self.event_to_surface(client, event);
        client.display().point(x, y)
    }

    /// Classify a browser notch in CSS pixels before projecting swipes.
    /// Line steps bypass both the surface and display scales (S-0411 claim 18).
    fn wheel(&self, client: &Client, delta: winit::event::MouseScrollDelta) -> touch::WheelDelta {
        use winit::event::MouseScrollDelta;
        let p = match delta {
            MouseScrollDelta::LineDelta(_, y) => return touch::WheelDelta::Lines(f64::from(y)),
            MouseScrollDelta::PixelDelta(p) => (p.x, p.y),
        };
        #[cfg(any(target_arch = "wasm32", test))]
        if let Some(web) = &self.web
            && let lines @ touch::WheelDelta::Lines(_) =
                touch::WheelDelta::from_pixels(p, web.dpr, true)
        {
            return lines;
        }
        let (x, y) = self.event_to_surface(client, p);
        client.display().wheel(touch::WheelDelta::Pixels(x, y))
    }

    /// Our hosts capture the pointer while a button is held. Preserve the
    /// raw release pixel even outside the window (S-0214 claim 34 (c), (f)).
    fn position(&self, client: &Client) -> Point {
        let (x, y) = self.surface(client, self.mouse);
        client.display().pointer(x, y)
    }

    /// Only a dispatched move needs a redraw. Touch can generate mouse
    /// events of its own, including while a direct drag owns the camera.
    fn cursor_moved(
        &mut self,
        client: &mut Client,
        options: &GameOptions,
        raw: (f64, f64),
        now: i64,
    ) -> bool {
        if client.mouse_quiet(now) {
            self.quiet_mouse = Some(self.event(raw));
            self.mouse_present = true;
            return false;
        }
        // spec: S-0214 claim 34 (a) and (c). Keep the outside release pixel.
        options.sync_event_clock(client, now);
        self.moved(client, raw);
        true
    }

    fn moved(&mut self, client: &mut Client, event: (f64, f64)) {
        self.quiet_mouse = None;
        self.mouse = self.event(event);
        self.mouse_present = true;
        let p = self.track_mouse(client);
        client.pointer_moved(p);
    }

    /// A delayed event cannot switch the keyboard or erase a mouse hover
    /// on blur. Cursor movement and key releases still reach the client.
    fn record_input_source(&mut self, client: &Client, touch: bool) {
        if client.game_input_blocked() {
            return;
        }
        if touch {
            self.hover = None;
        }
        #[cfg(any(target_arch = "wasm32", test))]
        {
            self.touch_input = touch;
        }
    }

    /// A move and a press both establish a live mouse position. Only a
    /// move dispatches motion, which can steer a drag (S-0214 claim 34).
    fn track_mouse(&mut self, client: &Client) -> Point {
        let p = self.position(client);
        self.hover = (!super::band::outside(p, client.size)).then_some(p);
        p
    }

    fn left(&mut self, client: &mut Client) {
        self.mouse_present = false;
        self.hover = None;
        client.pointer_left();
    }

    fn refit(&mut self, client: &mut Client, options: &GameOptions) {
        #[cfg(any(target_arch = "wasm32", test))]
        if let Some(web) = &self.web {
            // One CSS pixel in each axis, through the same path as a touch.
            let (sx, sy) = self.event_to_surface(client, (web.dpr, web.dpr));
            let factor = client.display().factor;
            let percent = client.ui_scale().percent;
            let safe = glasnost_ui::geom::SafeArea {
                top: css_to_ui(web.top, sy, factor, percent),
                right: css_to_ui(web.right, sx, factor, percent),
                bottom: css_to_ui(web.bottom, sy, factor, percent),
                left: css_to_ui(web.left, sx, factor, percent),
            };
            let keyboard = css_to_ui(web.keyboard, sy, factor, percent);
            if client.insets() != (safe, keyboard) {
                client.set_insets(safe, keyboard);
            }
        }
        let Some(old) = self.hover else { return };
        let p = self.track_mouse(client);
        if p != old {
            // spec: S-0111 claim 20 (a new view pixel starts its wait now).
            options.sync_event_clock(client, now_ms());
            client.pointer_moved(p);
        }
    }

    /// Return whether the window needs to run its post-input work.
    fn mouse_input(
        &mut self,
        client: &mut Client,
        options: &GameOptions,
        button: MouseButton,
        state: ElementState,
        mods: Modifiers,
        now: i64,
    ) -> bool {
        if client.mouse_quiet(now) {
            return false;
        }
        let button = match button {
            MouseButton::Left => Some(Button::Left),
            MouseButton::Right => Some(Button::Right),
            MouseButton::Middle => None,
            _ => return false,
        };
        if !client.game_input_blocked()
            && let Some(event) = self.quiet_mouse.take()
        {
            self.mouse = event;
        }
        self.record_input_source(client, false);
        options.sync_event_clock(client, now);
        // Track the pre-dispatch pixel so a settings change can refit it.
        let p = if state.is_pressed() && !client.game_input_blocked() && self.mouse_present {
            self.track_mouse(client)
        } else {
            self.position(client)
        };
        match (button, state) {
            (None, _) => client.middle_button(p),
            (Some(b), ElementState::Pressed) => client.pointer_down(b, p),
            (Some(b), ElementState::Released) => {
                client.next_seed = host_seed();
                client.pointer_up(b, p, mods);
            }
        }
        // The host can still deliver a captured release after CursorLeft.
        // Retire that pointer again when the last sample was still inside
        // (S-0214 claim 34 (a), (c), (f)).
        if state == ElementState::Released && !client.game_input_blocked() && self.hover.is_none() {
            client.pointer_left();
        }
        true
    }
}

impl GameApp {
    /// Rebuilds a lost surface and device from the kept instance (design:
    /// render (#100)); the result comes back as the start's does. No frame
    /// is drawn meanwhile.
    fn rebuild(&mut self) {
        let Some(g) = self.gfx.take() else {
            return;
        };
        log::warn!("the graphics device or surface was lost; rebuilding them");
        let proxy = self.proxy.clone();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let result = pollster::block_on(g.rebuild());
            let _ = proxy.send_event(GameEvent::Graphics(Box::new(result)));
        }
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            let result = g.rebuild().await;
            let _ = proxy.send_event(GameEvent::Graphics(Box::new(result)));
        });
    }

    fn modifiers(&self) -> Modifiers {
        // spec: S-0214 claim 23 (Alt force-move, Ctrl force-fire, Shift force-select, either side; no Cmd binding)
        Modifiers {
            force_select: self.mods.shift_key(),
            force_fire: self.mods.control_key(),
            force_move: self.mods.alt_key(),
            attack_move_mode: false,
        }
    }

    /// Requests a redraw immediately if graphics are ready.
    fn request_redraw_now(&mut self) {
        if let Some(g) = &self.gfx {
            self.redraw_requested = true;
            g.window.request_redraw();
        }
    }

    /// Requests a redraw if graphics are ready and the window is not hidden
    /// (#99).
    fn request_redraw_if_shown(&mut self) {
        if self.hidden.wait_ms(now_ms()).is_none() {
            self.request_redraw_now();
        }
    }

    /// Asks a hidden window for a redraw once it is shown, resized or
    /// focused (#99).
    fn wake(&mut self) {
        if self.hidden.wake() {
            self.request_redraw_now();
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn flush_web_mod_save(&mut self) {
        if let Some(web_store) = self.options.web_mod_store
            && let Some(save) = self.client.take_pending_mod_save()
        {
            let generation = self.web_mod_save.begin();
            let proxy = self.proxy.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let result = (web_store.save)(save.state_json, save.zips, save.keep).await;
                let _ = proxy.send_event(GameEvent::ModSaveDone(generation, result));
            });
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn spawn_web_mod_load(&mut self) {
        let Some(web_store) = self.options.web_mod_store else {
            return;
        };
        self.web_mod_load_gen = self.web_mod_load_gen.wrapping_add(1);
        let generation = self.web_mod_load_gen;
        let loaded_proxy = self.proxy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let loaded = super::mod_store::hydrate_raw(
                (web_store.load)().await,
                &mut super::mod_package::Work::default(),
            )
            .await;
            let _ = loaded_proxy.send_event(GameEvent::ModStoreLoaded(generation, loaded));
        });
    }

    /// Hands the client's pending job to the runner: on the web at once,
    /// natively when `now` (after a presented frame, so the status shows).
    /// Returns `true` when native dispatch synchronously completed or failed
    /// a job and mutated visible client state without waiting for a worker
    /// event.
    fn run_jobs(&mut self, now: bool) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = now;
            self.flush_web_mod_save();
            spawn_web_job(&self.proxy, &mut self.client, self.options.probe);
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        if now {
            dispatch_native_job(&mut self.loader, &mut self.client)
        } else {
            false
        }
    }

    /// Gives the client the window's drawable size and scale factor, after
    /// the start, a resize or a change of the scale factor (a window moved
    /// to another monitor, a browser zoom). The benchmark draws at its size
    /// in physical pixels, one view pixel each, whatever the display.
    fn fit_window(&mut self, size: Option<winit::dpi::PhysicalSize<u32>>, new_scale: Option<f64>) {
        let (Some(g), Some(w)) = (&self.gfx, &self.window) else {
            return;
        };
        // #150: two window sizes may share one device-clamped surface.
        let inner = size.unwrap_or_else(|| w.inner_size());
        self.viewport.window_size = (inner.width, inner.height);
        let physical = (g.config.width as i32, g.config.height as i32);
        if self.bench.is_some() {
            self.client.resize(physical);
        } else {
            self.client
                .set_window(physical, new_scale.unwrap_or_else(|| w.scale_factor()));
        }
        #[cfg(target_arch = "wasm32")]
        self.sync_web_viewport();
        #[cfg(not(target_arch = "wasm32"))]
        self.viewport.refit(&mut self.client, &self.options);
        if let Some(b) = self.bench.as_mut() {
            b.set_size((
                self.client.size.0.max(1) as u32,
                self.client.size.1.max(1) as u32,
            ));
            b.set_factor(self.client.display().factor.max(1) as u32);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn sync_web_viewport(&mut self) {
        use winit::platform::web::WindowExtWebSys;
        let (Some(win), Some(gfx)) = (web_sys::window(), &self.gfx) else {
            return;
        };
        let css_size = gfx.window.canvas().map_or((0, 0), |canvas| {
            (canvas.client_width(), canvas.client_height())
        });
        self.viewport.sync_web(
            &mut self.client,
            &self.options,
            read_web_viewport(&win, css_size),
        );
    }

    /// Gives the client the surface's new size after the surface was
    /// configured again at another size during a frame. Returns whether the
    /// surface was refit and needs another frame.
    fn after_reconfigure(&mut self) -> bool {
        let Some(g) = self.gfx.as_mut() else {
            return false;
        };
        if !std::mem::take(&mut g.refit) {
            return false;
        }
        self.fit_window(None, None);
        true
    }

    fn file_dialog(&mut self) {
        if let Some(request) = self.client.take_file_request() {
            #[cfg(not(target_arch = "wasm32"))]
            match_files::dispatch(&self.proxy, request);
            #[cfg(target_arch = "wasm32")]
            match_files::dispatch(&self.proxy, request, self.options.report);
        }
    }

    fn after_input(&mut self) {
        self.file_dialog();
        // A settings change can refit the display without a window event.
        self.viewport.refit(&mut self.client, &self.options);
        if std::mem::take(&mut self.client.pick_install) {
            #[cfg(target_arch = "wasm32")]
            crate::viewer::web::open_folder_picker();
            #[cfg(not(target_arch = "wasm32"))]
            self.native_mount();
        }
        if let Some(ticket) = self.client.take_mod_picker() {
            #[cfg(target_arch = "wasm32")]
            {
                let proxy = self.proxy.clone();
                crate::files::open_mod_picker(move |file| {
                    let _ = proxy.send_event(GameEvent::ModPicked(ticket, file));
                });
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                let path = rfd::FileDialog::new()
                    .set_title("Load a Glasnost mod")
                    .add_filter("Mod package", &["zip"])
                    .pick_file();
                self.client.mod_picked(ticket, path.map(ModChoice::File));
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            // Input can move browser focus independently of the last field
            // we drew. Reconcile it now unless the game really lost focus.
            if !self.client.game_input_blocked() {
                sync_mobile_text(&self.mobile_bridge, &self.client, self.viewport.touch_input);
            }
            if self.client.take_haptic_pulse() {
                web_vibrate(25);
            }
        }
        let _ = self.run_jobs(false);
        self.request_redraw_if_shown();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn native_mount(&mut self) {
        let Some(dir) = self.options.game_dir.clone() else {
            self.client.status = "Start with --game-dir DIR to read an install.".into();
            return;
        };
        self.client.status = "Mounting the install...".into();
        self.client
            .begin_job(super::client::Job::Folder(dir.into()));
    }
}

impl ApplicationHandler<GameEvent> for GameApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes().with_title("Glasnost");
        // The page's style sizes the canvas on the web.
        #[cfg(not(target_arch = "wasm32"))]
        let attributes = match self.options.bench.as_ref() {
            // The benchmark draws at its size in physical pixels.
            Some(b) => {
                attributes.with_inner_size(winit::dpi::PhysicalSize::new(b.size.0, b.size.1))
            }
            None => attributes.with_inner_size(winit::dpi::LogicalSize::new(1024.0, 768.0)),
        };
        #[cfg(target_arch = "wasm32")]
        let attributes = {
            use winit::platform::web::WindowAttributesExtWebSys;
            attributes.with_append(true)
        };
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                Status::Error(format!("could not open a window: {e}")).publish();
                event_loop.exit();
                return;
            }
        };
        #[cfg(target_arch = "wasm32")]
        if let Some(b) = self.options.bench.as_ref() {
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(b.size.0, b.size.1));
        }
        self.window = Some(window.clone());
        Status::Starting.publish();
        let proxy = self.proxy.clone();
        #[cfg(target_arch = "wasm32")]
        {
            let picked = proxy.clone();
            crate::viewer::web::on_folder_picked(move |files| {
                let _ = picked.send_event(GameEvent::Picked(files));
            });
            install_mobile_text(proxy.clone(), self.mobile_bridge.clone());
            install_web_insets(proxy.clone());
            if self.options.web_mod_store.is_some() && self.web_mod_load_gen == 0 {
                self.spawn_web_mod_load();
            }
        }
        let backend = self.options.backend;
        let timing = self.options.bench.as_ref().map(|b| b.vsync);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let display: Box<dyn wgpu::wgt::WgpuHasDisplayHandle> =
                Box::new(event_loop.owned_display_handle());
            let result = pollster::block_on(Gfx::new(window, backend, Some(display), timing));
            let _ = proxy.send_event(GameEvent::Graphics(Box::new(result)));
        }
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            let result = Gfx::new(window, backend, None, timing).await;
            let _ = proxy.send_event(GameEvent::Graphics(Box::new(result)));
        });
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: GameEvent) {
        match event {
            GameEvent::File(ticket, answer) => {
                self.client.file_answer(ticket, answer);
                self.after_input();
            }
            GameEvent::Graphics(result) => match *result {
                Ok(mut gfx) => {
                    log::info!("game rendering with {}", gfx.backend);
                    // #150: a resize that came while the graphics were being
                    // made found none to resize; the window's size now holds.
                    gfx.follow_window();
                    // The battlefield is drawn on the GPU from here on.
                    self.client.cpu_map = false;
                    // design: render (#100): a new device (the first, or a rebuilt one) gets every upload again
                    self.client.new_device();
                    if let Some(b) = self.bench.as_mut() {
                        b.device = gfx.device_label.clone();
                        b.gpu_timer = gfx.timer.is_some();
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let wake_proxy = self.proxy.clone();
                        gfx.draw.set_retire_wake(Some(Arc::new(move |event| {
                            let _ = wake_proxy.send_event(GameEvent::AtlasRetired(event));
                        })));
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        thread_local! {
                            static WASM_RETIRE_PROXY: std::cell::RefCell<Option<EventLoopProxy<GameEvent>>> =
                                const { std::cell::RefCell::new(None) };
                        }
                        WASM_RETIRE_PROXY.with(|slot| {
                            *slot.borrow_mut() = Some(self.proxy.clone());
                        });
                        gfx.draw.set_retire_wake(Some(Arc::new(|event| {
                            WASM_RETIRE_PROXY.with(|slot| {
                                if let Some(proxy) = slot.borrow().as_ref() {
                                    let _ = proxy.send_event(GameEvent::AtlasRetired(event));
                                }
                            });
                        })));
                    }
                    gfx.window.request_redraw();
                    self.redraw_requested = true;
                    self.gfx = Some(gfx);
                    self.fit_window(None, None);
                    if !self.started {
                        self.started = true;
                        #[cfg(not(target_arch = "wasm32"))]
                        if self.options.game_dir.is_some() {
                            self.native_mount();
                        }
                    }
                }
                Err(e) => {
                    Status::Error(e).publish();
                    event_loop.exit();
                }
            },
            GameEvent::AtlasRetired(event) => {
                if event.handle(&mut self.client) {
                    self.request_redraw_if_shown();
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            GameEvent::Done(f) => {
                self.options.sync_event_clock(&mut self.client, now_ms());
                self.loader.finish(&mut self.client, f);
                self.file_dialog();
                self.request_redraw_if_shown();
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::Done(d) => {
                self.options.sync_event_clock(&mut self.client, now_ms());
                let changed = matches!(*d, Done::Mod { .. } | Done::Prepared(..));
                let started = matches!(*d, Done::Started(..));
                self.client.done(*d);
                self.file_dialog();
                if self.client.take_needs_web_mod_reload() {
                    self.flush_web_mod_save();
                    self.spawn_web_mod_load();
                }
                // Test-only observations. No package names or source text
                // go to the page. Compare base matches across mod changes.
                if self.options.probe
                    && let Some(body) = web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.body())
                {
                    if changed {
                        let state = if self.client.active_mod().is_some() {
                            "active"
                        } else {
                            "base"
                        };
                        let _ = body.dataset().set("glasnostMod", state);
                    }
                    if started {
                        let data = body.dataset();
                        let _ = data.set("glasnostTick16", "");
                        let _ = data.set("glasnostReplay16", "");
                        // Opt-in browser test of the same reduced residency
                        // transition as GPU preflight, on a local game only.
                        if data.get("glasnostProbeTier").as_deref() == Some("1")
                            && let Some(s) = self.client.session.as_mut()
                            && !s.network
                        {
                            s.apply_gpu_degrade_tier(crate::art::GpuDegradeTier::Tier1);
                        }
                        let start = self
                            .client
                            .session
                            .as_ref()
                            .map(|s| s.play.game.state_hash())
                            .unwrap_or_default();
                        let _ = data.set("glasnostStart", &start);
                        let rules = self
                            .client
                            .session
                            .as_ref()
                            .map_or("", |s| s.play.game.world.rules().hash.as_str());
                        let _ = data.set("glasnostRules", rules);
                    }
                }
                self.request_redraw_if_shown();
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::Picked(files) => {
                if self.client.idle_menu() {
                    self.client.mount(files);
                }
                self.request_redraw_if_shown();
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::ModPicked(ticket, file) => {
                self.client.mod_picked(ticket, file.map(ModChoice::File));
                self.request_redraw_if_shown();
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::ModStoreLoaded(generation, loaded) => {
                if generation == self.web_mod_load_gen {
                    self.client.web_mod_store_loaded(loaded);
                    self.request_redraw_if_shown();
                }
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::ModSaveDone(generation, result) => {
                if self
                    .web_mod_save
                    .finish(generation, result, &mut self.client)
                {
                    self.request_redraw_if_shown();
                }
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::Mobile(field_tag, input) => {
                if self.options.probe
                    && let MobileInput::Text(text) = &input
                    && let Some(body) = web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.body())
                {
                    let _ = body.dataset().set("glasnostIme", text);
                }
                self.options.sync_event_clock(&mut self.client, now_ms());
                if self.mobile_bridge.field_tag.get() == field_tag
                    && input.apply(&mut self.client, field_tag)
                {
                    self.after_input();
                }
            }
            #[cfg(target_arch = "wasm32")]
            GameEvent::InsetsChanged => {
                self.sync_web_viewport();
                self.request_redraw_if_shown();
            }
        }
        let _ = self.run_jobs(false);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.client.request_window_close();
                self.request_redraw_if_shown();
            }
            WindowEvent::Resized(size) => {
                if let Some(g) = &mut self.gfx {
                    g.resize(size.width, size.height);
                }
                self.fit_window(Some(size), None);
                self.wake();
                self.request_redraw_if_shown();
            }
            WindowEvent::Occluded(false) => {
                self.wake();
                self.request_redraw_if_shown();
            }
            // design: readable text and display scale (lead's request 2026-11-10): a new scale factor (another monitor, a browser zoom) picks the factor again at once; the resize that follows sets the new size
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let (Some(g), Some(w)) = (&mut self.gfx, &self.window) {
                    let size = w.inner_size();
                    g.resize(size.width, size.height);
                    self.fit_window(Some(size), Some(scale_factor));
                }
                self.request_redraw_if_shown();
            }
            WindowEvent::Focused(on) => {
                #[cfg(target_arch = "wasm32")]
                if !on && mobile_text_focused() {
                    return;
                }
                self.options.focus_client(&mut self.client, on, now_ms());
                if on {
                    self.wake();
                }
                self.request_redraw_if_shown();
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                let mods = self.modifiers();
                self.client.modifiers(mods);
                self.request_redraw_if_shown();
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.viewport.cursor_moved(
                    &mut self.client,
                    &self.options,
                    (position.x, position.y),
                    now_ms(),
                ) {
                    self.request_redraw_if_shown();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.viewport.left(&mut self.client);
                self.request_redraw_if_shown();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.options.sync_event_clock(&mut self.client, now_ms());
                let d = self.viewport.wheel(&self.client, delta);
                self.client.wheel_event(d);
                self.after_input();
            }
            // design: touch and touchpad scrolling (lead's request 2026-11-10): touches work whatever the touchpad setting
            WindowEvent::Touch(t) => {
                self.viewport.record_input_source(&self.client, true);
                let now = now_ms();
                self.options.sync_event_clock(&mut self.client, now);
                use winit::event::TouchPhase as T;
                let phase = match t.phase {
                    T::Started => touch::Phase::Start,
                    T::Moved => touch::Phase::Move,
                    T::Ended => touch::Phase::End,
                    T::Cancelled => touch::Phase::Cancel,
                };
                let p = self
                    .viewport
                    .touch(&self.client, (t.location.x, t.location.y));
                // A tap's click is a release, as the mouse's (S-0202 claim 8: the client picks the next game's seed).
                self.client.next_seed = host_seed();
                let mods = self.modifiers();
                self.client.touch(phase, t.id, p, now, mods);
                self.after_input();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let mods = self.modifiers();
                if self.viewport.mouse_input(
                    &mut self.client,
                    &self.options,
                    button,
                    state,
                    mods,
                    now_ms(),
                ) {
                    self.after_input();
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                self.viewport.record_input_source(&self.client, false);
                self.options.sync_event_clock(&mut self.client, now_ms());
                let down = event.state == ElementState::Pressed;
                // Auto-repeated key-downs are not new presses: holding an arrow
                // first pressed during an order block must not become an
                // accepted press afterwards (S-0213 claim 23).
                // A digit key is its digit whatever Shift or the layout
                // makes of it, for the control-group keys (Shift+digit).
                let digit = digit_of(event.physical_key);
                let key = match &event.logical_key {
                    _ if event.repeat && digit.is_some() => None,
                    _ if digit.is_some() => digit.map(Key::Char),
                    // Backspace repeats while held, as in any text field
                    // (and only there: in the game it holds or cancels).
                    keyboard::Key::Named(NamedKey::Backspace)
                        if !event.repeat || self.client.typing_text() =>
                    {
                        Some(Key::Backspace)
                    }
                    _ if event.repeat => None,
                    keyboard::Key::Named(NamedKey::Enter) => Some(Key::Enter),
                    keyboard::Key::Named(NamedKey::Tab) => Some(Key::Tab),
                    keyboard::Key::Named(NamedKey::Space) => Some(Key::Space),
                    keyboard::Key::Named(NamedKey::PageUp) => Some(Key::PageUp),
                    keyboard::Key::Named(NamedKey::PageDown) => Some(Key::PageDown),
                    keyboard::Key::Named(NamedKey::Delete) => Some(Key::Delete),
                    keyboard::Key::Named(NamedKey::Escape) => Some(Key::Escape),
                    keyboard::Key::Named(NamedKey::ArrowLeft) => Some(Key::Left),
                    keyboard::Key::Named(NamedKey::ArrowRight) => Some(Key::Right),
                    keyboard::Key::Named(NamedKey::ArrowUp) => Some(Key::Up),
                    keyboard::Key::Named(NamedKey::ArrowDown) => Some(Key::Down),
                    keyboard::Key::Character(s) => {
                        s.chars().next().map(|c| Key::Char(c.to_ascii_lowercase()))
                    }
                    _ => None,
                };
                if let Some(k) = key {
                    self.client.key_event(k, down, is_synthetic);
                    self.after_input();
                }
                // The text a press types, for the network screens' fields
                // and the chat.
                if down && let Some(text) = event.text.as_ref() {
                    self.client.keyboard_text(text);
                    self.request_redraw_if_shown();
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw_requested = false;
                let mut updated = None;
                let timing = match self.bench.as_mut() {
                    Some(b) if !b.finished() => {
                        b.before_frame(&mut self.client);
                        b.running().then(|| b.frame())
                    }
                    Some(_) => None,
                    None => {
                        let now = now_ms();
                        self.client.update(now);
                        updated = Some(now);
                        None
                    }
                };
                let lost = self.gfx.as_ref().is_some_and(Gfx::lost);
                match self.recovery.before_frame(lost) {
                    Lost::Draw => {}
                    Lost::Rebuild => {
                        self.rebuild();
                        return;
                    }
                    Lost::GiveUp => {
                        Status::Error(format!(
                            "the graphics device was lost and did not come back after {MAX_REBUILDS} rebuilds"
                        ))
                        .publish();
                        event_loop.exit();
                        return;
                    }
                }
                let Some(g) = &mut self.gfx else {
                    return;
                };
                let (end, drawn) = match g.render(&mut self.client, timing) {
                    Ok(r) => r,
                    Err(e) => {
                        Status::Error(e).publish();
                        event_loop.exit();
                        return;
                    }
                };
                if let Some(now) = updated {
                    self.pump.frame(now, drawn);
                }
                if drawn == Drawn::Yes {
                    self.recovery.presented();
                }
                if let Some(b) = self.bench.as_mut() {
                    if !b.finished() {
                        b.after_frame(&self.client, end, drawn == Drawn::Yes);
                    }
                    // A run that failed before its frames ends here too.
                    if b.take_report() {
                        g.finish_timer(b);
                        finish_bench(b, self.options.report);
                        if cfg!(not(target_arch = "wasm32")) {
                            event_loop.exit();
                            return;
                        }
                    }
                }
                if self.options.probe {
                    publish_probe(&self.client, &mut self.probed);
                    publish_display(&self.client, &mut self.display_probed);
                    publish_insets(&self.client, &mut self.insets_probed);
                    publish_text(&self.client, &mut self.text_probed);
                    #[cfg(target_arch = "wasm32")]
                    if self.client.generator_probe() != self.map_probed
                        && let Some(body) = web_sys::window()
                            .and_then(|w| w.document())
                            .and_then(|d| d.body())
                    {
                        self.map_probed = self.client.generator_probe().to_owned();
                        let _ = body.dataset().set("glasnostMap", &self.map_probed);
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        if drawn == Drawn::Yes {
                            publish_battlefield(&self.client, &g.draw);
                        }
                        let files = self.client.files_probe();
                        if files != self.files_probed
                            && let Some(body) = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.body())
                        {
                            let _ = body.dataset().set("glasnostFiles", &files);
                            self.files_probed = files;
                        }
                        let mods = self.client.mods_probe();
                        if mods != self.mods_probed
                            && let Some(body) = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.body())
                        {
                            let _ = body.dataset().set("glasnostMods", &mods);
                            self.mods_probed = mods;
                        }
                        let mod_persist = self.client.persist_notice_kind();
                        if mod_persist != self.mod_persist_probed
                            && let Some(body) = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.body())
                        {
                            let _ = body.dataset().set("glasnostModPersist", mod_persist);
                            self.mod_persist_probed = mod_persist.to_owned();
                        }
                        let room = self.client.room_probe();
                        if room != self.room_probed
                            && let Some(body) = web_sys::window()
                                .and_then(|w| w.document())
                                .and_then(|d| d.body())
                        {
                            let _ = body.dataset().set("glasnostRoom", &room);
                            self.room_probed = room;
                        }
                    }
                    // A second observation after the first Lua decisions.
                    #[cfg(target_arch = "wasm32")]
                    if let Some(s) = &self.client.session
                        && s.play.game.world.tick == 16
                        && let Some(body) = web_sys::window()
                            .and_then(|w| w.document())
                            .and_then(|d| d.body())
                        && body
                            .dataset()
                            .get("glasnostTick16")
                            .is_none_or(|v| v.is_empty())
                    {
                        let data = body.dataset();
                        let replay = super::mod_store::sha256_hex(&s.play.game.replay().to_bytes());
                        let _ = data.set("glasnostReplay16", &replay);
                        let _ = data.set("glasnostTick16", &s.play.game.state_hash());
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    if self.client.take_haptic_pulse() {
                        web_vibrate(25);
                    }
                    if needs_mobile_text_sync(
                        &self.client,
                        self.viewport.touch_input,
                        self.mobile_bridge.field_tag.get(),
                    ) {
                        sync_mobile_text(
                            &self.mobile_bridge,
                            &self.client,
                            self.viewport.touch_input,
                        );
                    }
                }
                let hide = self.client.draws_cursor();
                if hide != self.cursor_hidden
                    && let Some(w) = &self.window
                {
                    w.set_cursor_visible(!hide);
                    self.cursor_hidden = hide;
                }
                if publishes_presented(drawn, g.frames_presented) {
                    Status::Presented {
                        backend: g.backend.to_owned(),
                        webgpu_extras: g.webgpu_extras,
                    }
                    .publish();
                }
                if self
                    .options
                    .exit_after_frames
                    .is_some_and(|n| g.frames_presented >= n)
                    || self.client.quit
                {
                    event_loop.exit();
                    return;
                }
                let shown = self.hidden.after(drawn, now_ms());
                let refit = self.after_reconfigure();
                let sync_job = self.run_jobs(true);
                // Demand-driven redraws: bypass idle-gating for benchmark and
                // smoke-test modes, surface retry/refit, synchronous native
                // job failure/completion, or active animations; a hidden window
                // still asks for no redraw and waits (#99).
                if shown
                    && (self.bench.is_some()
                        || self.options.exit_after_frames.is_some()
                        || drawn == Drawn::Again
                        || refit
                        || sync_job
                        || self.client.needs_redraw())
                {
                    self.request_redraw_now();
                }
            }
            _ => {}
        }
        if self.client.quit {
            event_loop.exit();
        }
    }

    /// Between events: drives demand-driven redraw deadlines, network lockstep
    /// pumping (independently of outstanding redraw requests, S-0201 claims 15
    /// and 16), and lightweight background audio/network work without
    /// submitting redundant GPU frames. While the window is hidden, it wakes
    /// every `redraw::RETRY_MS` to try to draw again (#99) and ignores overdue
    /// visual deadlines. Benchmark and `exit_after_frames` runs are never
    /// idle-gated.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = now_ms();
        if self.bench.is_some() {
            if self.hidden.due(now) {
                self.request_redraw_now();
            }
            let hidden_wait = self.hidden.wait_ms(now);
            event_loop.set_control_flow(match hidden_wait {
                Some(ms) => ControlFlow::wait_duration(std::time::Duration::from_millis(ms.max(1))),
                None => ControlFlow::Wait,
            });
            return;
        }
        let state = WaitState {
            redraw_requested: self.redraw_requested,
            can_draw: self.gfx.is_some(),
            force_frames: self.options.exit_after_frames.is_some(),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let loader = &mut self.loader;
        #[cfg(target_arch = "wasm32")]
        let proxy = &self.proxy;
        let step = about_to_wait_step(
            &mut self.hidden,
            &mut self.pump,
            &mut self.client,
            state,
            now,
            |client| {
                #[cfg(target_arch = "wasm32")]
                {
                    spawn_web_job(proxy, client, self.options.probe);
                    false
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    dispatch_native_job(loader, client)
                }
            },
        );
        if step.request_redraw {
            self.request_redraw_now();
        }
        if step.exit {
            event_loop.exit();
            return;
        }
        event_loop.set_control_flow(match step.wait_ms {
            Some(ms) => ControlFlow::wait_duration(std::time::Duration::from_millis(ms)),
            None => ControlFlow::Wait,
        });
    }
}

#[cfg(target_arch = "wasm32")]
async fn next_animation_frame() {
    if let Some(window) = web_sys::window() {
        let frame = js_sys::Promise::new(&mut |resolve, reject| {
            if let Err(e) = window.request_animation_frame(&resolve) {
                let _ = reject.call1(&wasm_bindgen::JsValue::UNDEFINED, &e);
            }
        });
        let _ = wasm_bindgen_futures::JsFuture::from(frame).await;
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn_web_job(proxy: &EventLoopProxy<GameEvent>, client: &mut Client, probe: bool) {
    if let Some(mut job) = client.job.take() {
        if probe
            && let super::client::Job::Import(request) = &mut job
            && let Some(body) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.body())
        {
            // A preparation screen alone does not prove that the loader
            // yielded within a ZIP member or observed a subsequent cancel.
            request.observe_room_expansion(move |event| {
                use super::mod_package::Expansion;
                let state = match event {
                    Expansion::Yielded => "expanding",
                    Expansion::Cancelled => "cancelled",
                    Expansion::Complete => "complete",
                };
                let _ = body.dataset().set("glasnostExpansion", state);
            });
        }
        let proxy = proxy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            // A cached generator can finish without ever awaiting I/O.
            // Let the browser draw the busy state before taking the CPU.
            if matches!(
                job,
                super::client::Job::Generate { .. }
                    | super::client::Job::Mod { .. }
                    | super::client::Job::Import(_)
                    | super::client::Job::Match(..)
            ) {
                next_animation_frame().await;
                next_animation_frame().await;
            }
            let done = run_job(job).await;
            let _ = proxy.send_event(GameEvent::Done(Box::new(done)));
        });
    }
}

/// Dispatches `client.job` onto the native loader and returns `true` if
/// dispatch synchronously completed or failed (calling `client.done(...)`
/// inline and mutating visible state without producing a `GameEvent::Done`).
#[cfg(not(target_arch = "wasm32"))]
fn dispatch_native_job(loader: &mut Loader, client: &mut Client) -> bool {
    if client.job.is_none() {
        return false;
    }
    let busy_before = client.busy();
    let screen_before = std::mem::discriminant(&client.shell.screen);
    let status_before = client.status.clone();
    let (net_text_before, net_bad_before) = client.net_status();
    let net_text_before = net_text_before.to_owned();
    loader.dispatch(client);
    let (net_text_after, net_bad_after) = client.net_status();
    client.busy() != busy_before
        || std::mem::discriminant(&client.shell.screen) != screen_before
        || client.status != status_before
        || net_text_after != net_text_before
        || net_bad_after != net_bad_before
        || client.job.is_some()
}

fn min_wait(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, y) => x.or(y),
    }
}

/// Window draw-readiness snapshot passed into [`about_to_wait_step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WaitState {
    redraw_requested: bool,
    can_draw: bool,
    force_frames: bool,
}

/// Decision returned by [`about_to_wait_step`] for `GameApp::about_to_wait`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WaitStep {
    request_redraw: bool,
    exit: bool,
    wait_ms: Option<u64>,
}

/// Scheduling and pumping step for `GameApp::about_to_wait` outside benchmarks.
fn about_to_wait_step(
    hidden: &mut Hidden,
    pump: &mut Pump,
    client: &mut Client,
    state: WaitState,
    now: i64,
    mut run_jobs: impl FnMut(&mut Client) -> bool,
) -> WaitStep {
    let retry = hidden.due(now);
    let hidden_wait = hidden.wait_ms(now);
    // `--frames` keeps requesting presentations while shown. A withheld
    // presentation still needs the ordinary network pump (#499).
    let mut request_redraw = state.can_draw
        && (retry || (state.force_frames && !state.redraw_requested && hidden_wait.is_none()));
    let mut pending_redraw = state.redraw_requested || request_redraw;
    if pending_redraw && client.networked() {
        // spec: S-0201 claims 15 and 16 (network lockstep and relay servicing
        // run even when a covered window or background tab withholds
        // RedrawRequested). While frames arrive within STALE_MS,
        // `between_frames` is a no-op.
        if pump.between_frames(client, now) {
            let _ = run_jobs(client);
            if client.quit {
                return WaitStep {
                    request_redraw,
                    exit: true,
                    wait_ms: None,
                };
            }
        }
    } else if !pending_redraw && state.can_draw && hidden_wait.is_none() && client.redraw_due(now) {
        request_redraw = true;
        pending_redraw = true;
    } else if client.background_due(now) {
        let need_draw = client.background_pump(now);
        let sync_job = run_jobs(client);
        if client.quit {
            return WaitStep {
                request_redraw,
                exit: true,
                wait_ms: None,
            };
        }
        if !pending_redraw && (need_draw || sync_job) && hidden_wait.is_none() && state.can_draw {
            request_redraw = true;
            pending_redraw = true;
        }
    }

    client.schedule_tick_wait(now, state.can_draw && hidden_wait.is_none(), pending_redraw);
    let pump_wait = pump.wait_ms(client, now);
    let wait = if pending_redraw && client.networked() {
        // A newly requested redraw can coincide with a feed, and the output
        // queue can drain well before STALE_MS. Leave the link to the pump.
        let mut audio_wait = client.next_audio_wake_ms(now);
        if audio_wait == Some(0) {
            client.background_audio(now);
            audio_wait = client.next_audio_wake_ms(now);
        }
        min_wait(min_wait(pump_wait, hidden_wait), audio_wait)
    } else if pending_redraw || hidden_wait.is_some() || !state.can_draw {
        // A withheld redraw can still have music to service. Only a
        // networked client has the separate between-frames pump above.
        // design: render (#99): while hidden (or rebuilding graphics), exclude
        // visual deadlines so overdue ticks or animations cannot spin at 1 ms.
        let bg_wait = client.next_background_wake_ms(now);
        min_wait(min_wait(hidden_wait, pump_wait), bg_wait)
    } else {
        min_wait(client.next_wake_ms(now), pump_wait)
    };
    WaitStep {
        request_redraw,
        exit: false,
        wait_ms: wait.map(|ms| ms.max(1)),
    }
}

/// The battlefield drawn on the GPU (`glasnost_render::map_gpu`) into a
/// target the batch shows as its image `MAP_IMAGE`.
struct MapGpu {
    serial: u64,
    renderer: MapRenderer,
    physical_size: (u32, u32),
    targets: Option<MapTargets>,
    /// The last frame's light alpha with the covers and view it came from:
    /// the values depend on nothing else in a game, so a frame with the
    /// same covers and view keeps them (M8 step C4).
    light: Option<LightKept>,
    /// The tags given to the light alpha so far: each new [`LightKept`]
    /// takes the next (design: render (#119)).
    light_tags: u64,
    /// What the target holds: the battlefield drawn last, from what. None
    /// when the target holds no battlefield drawn by this renderer.
    drawn: Option<MapDrawn>,
    /// Whether the battlefield last recorded went with a drawn frame
    /// ([`GpuDraw::draw`]). Until it does, the encoder it was recorded into
    /// may be dropped unsubmitted (a frame with no surface texture), so the
    /// target need not hold it (design: render (#521)).
    shown: std::cell::Cell<bool>,
}

/// The battlefield's colour target and depth buffer with their views,
/// made together for one view size and kept until the size changes
/// (design: render (#130)).
struct MapTargets {
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    /// Kept with its view, which it backs.
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
}

/// What a battlefield in the map target was drawn from (design: render
/// (#112)): the drawing reads only the scene, the view, the filter and the
/// light alpha, so a frame with the same scene (its stamp,
/// [`Session::scene_stamp`]), view, filter and kept light shows the target
/// as it is.
struct MapDrawn {
    stamp: u64,
    view: glasnost_render::scene::View,
    filter: glasnost_render::scene::Filter,
    render_scale: u32,
    render_opts: glasnost_render::map_gpu::RenderOptions,
}

/// Ensures a CPU-composed RGBA map buffer fits within the device's
/// `max_texture_dimension_2d` before uploading to `Batch2d`.
pub(super) fn fit_cpu_rgba_to_limit(
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    max_tex: u32,
) -> (u32, u32, Vec<u8>) {
    if w == 0 || h == 0 {
        return (0, 0, Vec::new());
    }
    if w <= max_tex && h <= max_tex {
        return (w, h, rgba);
    }
    let limit = max_tex.max(1);
    let scale = (f64::from(limit) / f64::from(w.max(1)))
        .min(f64::from(limit) / f64::from(h.max(1)))
        .min(1.0);
    let nw = ((f64::from(w) * scale).floor() as u32).clamp(1, limit);
    let nh = ((f64::from(h) * scale).floor() as u32).clamp(1, limit);
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    for dy in 0..nh {
        let sy = (((u64::from(dy) * 2 + 1) * u64::from(h)) / (u64::from(nh) * 2))
            .min(u64::from(h - 1)) as usize;
        for dx in 0..nw {
            let sx = (((u64::from(dx) * 2 + 1) * u64::from(w)) / (u64::from(nw) * 2))
                .min(u64::from(w - 1)) as usize;
            let src = (sy * w as usize + sx) * 4;
            let dst = (dy as usize * nw as usize + dx as usize) * 4;
            if src + 4 <= rgba.len() {
                out[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
            }
        }
    }
    (nw, nh, out)
}

/// The game, if any, whose battlefield is composed on the CPU because its
/// GPU renderer failed (design: render (#101)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Fallback {
    failed: Option<u64>,
}

impl Fallback {
    /// Before a frame of game `serial`: a game other than the failed one
    /// tries the GPU again. A `cpu_map` set for any other reason stays.
    fn frame(&mut self, cpu_map: &mut bool, serial: u64) {
        if self.failed.is_some_and(|f| f != serial) {
            self.failed = None;
            *cpu_map = false;
        }
    }

    /// Game `serial`'s GPU renderer failed: that game is composed on the
    /// CPU. Its later frames do not try the GPU again, which would rebuild
    /// the renderer each frame.
    fn failed(&mut self, cpu_map: &mut bool, serial: u64) {
        self.failed = Some(serial);
        *cpu_map = true;
    }
}

/// Whether the battlefield renderer kept for game `kept` goes before a
/// frame of game `serial` (design: render (#102)): when the game it drew is
/// over (`in_game` false: the screen left the game, or there is no
/// session) or another game started.
fn renderer_goes(kept: Option<u64>, in_game: bool, serial: u64) -> bool {
    kept.is_some_and(|k| !in_game || k != serial)
}

/// Device rebuilds in a row, with no frame presented between them, before
/// the window gives up and says so (design: render (#100)).
const MAX_REBUILDS: u32 = 3; // design: render (#100)

/// What the window does before a frame (design: render (#100)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lost {
    /// Nothing is lost: draw.
    Draw,
    /// The device or the surface was lost: rebuild them from the kept
    /// instance, then draw.
    Rebuild,
    /// Rebuilt [`MAX_REBUILDS`] times in a row without a presented frame:
    /// stop and say why.
    GiveUp,
}

/// The window's rebuilds of a lost device or surface (design: render
/// (#100)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Recovery {
    /// Rebuilds since the last presented frame.
    rebuilds: u32,
}

impl Recovery {
    /// Before a frame; `lost`: whether the device or the surface was lost.
    fn before_frame(&mut self, lost: bool) -> Lost {
        if !lost {
            return Lost::Draw;
        }
        if self.rebuilds >= MAX_REBUILDS {
            return Lost::GiveUp;
        }
        self.rebuilds += 1;
        Lost::Rebuild
    }

    /// A frame was presented: the device works.
    fn presented(&mut self) {
        self.rebuilds = 0;
    }
}

/// Whether a device-lost callback's `reason` is a loss under us: not our
/// own drop or destroy of the device (design: render (#100)).
fn lost_under_us(reason: wgpu::DeviceLostReason) -> bool {
    !matches!(reason, wgpu::DeviceLostReason::Destroyed)
}

/// A silent window can be asleep indefinitely. Publish the loss before
/// waking it once, so that the requested frame sees the rebuild request.
fn report_device_loss(
    flag: &AtomicBool,
    reason: wgpu::DeviceLostReason,
    message: &str,
    redraw: impl FnOnce(),
) {
    if lost_under_us(reason) && !flag.swap(true, Ordering::Release) {
        log::warn!("the graphics device was lost ({reason:?}): {message}");
        redraw();
    }
}

/// Light-alpha values kept between frames, with what they came from.
#[derive(Default)]
struct LightKept {
    input: crate::mapview::cover::ShroudKey,
    covers: Vec<glasnost_render::shroud::Cover>,
    /// `None` if no piece or glow affects the starting value (S-0110 claim 5).
    alpha: Option<Vec<u8>>,
}

impl LightKept {
    /// Returns whether the previous frame's light still applies. A tag
    /// identifies a single set of non-default values for this renderer.
    fn update(
        &mut self,
        s: &Session,
        view: &glasnost_render::scene::View,
        tag: &mut u64,
        renderer: &mut MapRenderer,
        queue: &wgpu::Queue,
    ) -> bool {
        let state = s.shroud_state(view);
        let same_art = s.refresh_light_art(&mut self.input);
        if same_art && s.shroud_inputs_match(&mut self.input, &state) {
            return true;
        }

        let covers = s.shroud_covers();
        let glows = s.light_glows();
        let old = self.input.state;
        // The indices in the two lists have meaning only for the same
        // artwork. New pixels invalidate even the overlap of a scrolled view.
        let reusable = old.size == state.size && same_art;
        let kept = if reusable
            && old.origin == state.origin
            && self.covers == covers
            && self.input.glows == glows
        {
            true
        } else if glows.is_empty() && s.loaded.covers.is_default_alpha(&covers) {
            // spec: S-0110 claim 5. Panning over transparent or missing
            // pieces needs neither a CPU buffer nor a new GPU upload.
            let was_default = self.alpha.take().is_none();
            // A change to or from the uncovered watch view still redraws
            // the battlefield once (design: render #478).
            was_default && self.covers.is_empty() == covers.is_empty()
        } else {
            let previous = (self.covers.as_slice(), self.input.glows.as_slice());
            let next = (covers.as_slice(), glows.as_slice());
            match self.alpha.take().filter(|_| reusable) {
                Some(mut alpha) if old.origin == state.origin => {
                    let dirty = s.light_alpha_updated(&mut alpha, previous, next);
                    if !dirty.is_empty() {
                        let prev_tag = *tag;
                        *tag += 1;
                        // If the renderer has lost the old tag, the full
                        // tagged render below supplies the whole buffer.
                        renderer.set_alpha_rects(queue, state.size, &alpha, &dirty, prev_tag, *tag);
                    }
                    self.alpha = Some(alpha);
                    dirty.is_empty()
                }
                Some(alpha) => {
                    self.alpha = Some(s.light_alpha_moved(alpha, old.origin, previous, next));
                    *tag += 1;
                    false
                }
                None => {
                    self.alpha = Some(s.light_alpha_of(&covers, &glows));
                    *tag += 1;
                    false
                }
            }
        };
        s.update_shroud_inputs(&mut self.input, state, glows);
        self.covers = covers;
        kept
    }
}

/// The client's frames on a device: the 2D batch, and the battlefield on
/// the GPU unless the client composes it on the CPU. The window draws it to
/// its surface; the local lane draws it offscreen.
pub struct GpuDraw {
    batch: Batch2d,
    map: Option<MapGpu>,
    /// The game put on the CPU by a failed GPU battlefield.
    fallback: Fallback,
    /// A host clock in milliseconds, set only by the performance benchmark
    /// (M8 step C4): each [`GpuDraw::prepare`] then records its
    /// [`DrawLaps`].
    pub lap_clock: Option<fn() -> f64>,
    /// The last prepare's laps, when [`GpuDraw::lap_clock`] is set.
    pub laps: DrawLaps,
    rebuilds: usize,
    /// Frames since the last [`GpuDraw::take_stats`] that showed the
    /// battlefield drawn before without recording it (design: render
    /// (#112)).
    kept: usize,
    /// The last prepare's size in view pixels.
    size: (u32, u32),
    /// Screen pixels per view pixel and the target's size in screen
    /// pixels ([`GpuDraw::set_screen`]).
    screen: (u32, (u32, u32)),
    /// Reusable quad buffer filled in place by [`super::paint::Painter::quads_into`].
    quads: Vec<glasnost_render::batch2d::Quad>,
    /// Shared in-flight retired RGBA & indexed atlas bytes tracked across
    /// rebuilds until queued GPU work finishes.
    retired_atlas_bytes: Arc<glasnost_render::map_gpu::RetiredAtlasBytes>,
    /// Cold preflight can stall before there is a renderer or an icon page
    /// to identify the game whose retry count and callback we are keeping.
    inflight_game_serial: u64,
    /// Bounded active retry counter for transient in-flight atlas shortages.
    inflight_retry_count: u8,
    /// Optional completion-driven wake callback (EventLoopProxy or test hook)
    /// armed when retirement takes longer than `MAX_INFLIGHT_RETRIES` (F05).
    retire_wake: Option<Arc<dyn Fn(AtlasRetired) + Send + Sync>>,
    /// Deliver a queue completion in the gap between preflight and registration.
    #[cfg(test)]
    pub(super) before_retire_arm: Option<Box<dyn FnOnce() + Send + Sync>>,
    /// One flag per wait. Posting the wake or disarming it also stops native polling.
    retire_wake_armed: Option<Arc<AtomicBool>>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) retire_poll: Option<Box<dyn FnMut() + Send + Sync>>,
    /// Optional injected `(side, rgba_budget, indexed_budget)` for tests.
    #[cfg(test)]
    test_atlas_budgets: Option<(u32, u64, u64)>,
    /// Whether `Batch2d`'s `MAP_IMAGE` binding currently points to our GPU
    /// `MapTargets::color_view` (false after CPU fallback or image removal).
    map_bound_gpu: bool,
    /// The game serial whose HD UI icon pages are currently uploaded in
    /// `batch`, if any.
    icon_pages_serial: Option<u64>,
}

/// Host-clock times of one [`GpuDraw::prepare`]'s parts, in milliseconds,
/// for the performance benchmark (M8 step C4; our own tooling).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DrawLaps {
    /// The client's draw list and changed images ([`Client::frame`]).
    pub hud: f64,
    /// The battlefield's scene uploads ([`MapRenderer::sync`], or a new
    /// renderer).
    pub sync: f64,
    /// The view's light alpha after the shroud covers.
    pub light: f64,
    /// The battlefield's draw recorded ([`MapRenderer::render_lit`]).
    pub map: f64,
    /// The batch's uploads, quads and buffers.
    pub batch: f64,
}

/// The renderer's counts since the last [`GpuDraw::take_stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    /// The battlefield's.
    pub map: glasnost_render::map_gpu::MapStats,
    /// The 2D batch's.
    pub batch: glasnost_render::batch2d::BatchStats,
    /// Battlefield renderers made anew (a new game, or a full atlas), each
    /// uploading the whole scene.
    pub rebuilds: usize,
    /// Frames that kept the battlefield drawn before: nothing it is drawn
    /// from changed (design: render (#112)).
    pub kept: usize,
    /// How full the battlefield's atlas is now (no renderer: all zero).
    pub atlas: glasnost_render::map_gpu::AtlasUse,
}

/// Maximum active retry frames for transient in-flight atlas shortages before
/// switching to passive F05 completion-driven recovery when the scene fits cold.
pub(super) const MAX_INFLIGHT_RETRIES: u8 = 4;

enum PreflightOutcome {
    ProceedGpu,
    TransientCpu,
    PermanentFallback(String),
}

impl Drop for GpuDraw {
    fn drop(&mut self) {
        self.clear_retire_wake_arm();
    }
}

impl GpuDraw {
    /// A drawer for targets of `format`.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self {
            batch: Batch2d::new(device, format),
            map: None,
            fallback: Fallback::default(),
            lap_clock: None,
            laps: DrawLaps::default(),
            rebuilds: 0,
            kept: 0,
            size: (1, 1),
            screen: (1, (1, 1)),
            quads: Vec::new(),
            retired_atlas_bytes: Arc::new(glasnost_render::map_gpu::RetiredAtlasBytes::new()),
            inflight_game_serial: 0,
            inflight_retry_count: 0,
            retire_wake: None,
            #[cfg(test)]
            before_retire_arm: None,
            retire_wake_armed: None,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            retire_poll: None,
            #[cfg(test)]
            test_atlas_budgets: None,
            map_bound_gpu: false,
            icon_pages_serial: None,
        }
    }

    /// Installs or clears the completion-driven wake callback used for F05
    /// recovery when atlas retirement takes more than `MAX_INFLIGHT_RETRIES`.
    pub(super) fn set_retire_wake(&mut self, cb: Option<Arc<dyn Fn(AtlasRetired) + Send + Sync>>) {
        self.clear_retire_wake_arm();
        self.retire_wake = cb;
    }

    #[cfg(test)]
    pub(crate) fn retired_atlas_bytes(&self) -> &Arc<glasnost_render::map_gpu::RetiredAtlasBytes> {
        &self.retired_atlas_bytes
    }

    #[cfg(test)]
    pub(crate) fn set_test_atlas_budgets(&mut self, budgets: Option<(u32, u64, u64)>) {
        self.test_atlas_budgets = budgets;
    }

    fn clear_retire_wake_arm(&mut self) {
        if let Some(done) = self.retire_wake_armed.take() {
            done.store(true, Ordering::Release);
            self.retired_atlas_bytes.set_wake_callback(None);
        }
    }

    // On native, completion callbacks need a submit or poll even after the
    // GPU finishes. A paused game may have neither once winit goes to sleep.
    // Keep the worker independent of redraws and never join it on the UI thread.
    #[cfg(not(target_arch = "wasm32"))]
    fn poll_retirement(&mut self, device: &wgpu::Device, done: Arc<AtomicBool>) {
        let device = device.clone();
        let poll = move || {
            let _ = device.poll(wgpu::PollType::Poll);
        };
        #[cfg(test)]
        let mut poll = self.retire_poll.take().unwrap_or_else(|| Box::new(poll));
        std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                poll();
                if !done.load(Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
            }
        });
    }

    fn preflight_current(
        &self,
        device: &wgpu::Device,
        scene: &glasnost_render::scene::Scene,
        retired: &glasnost_render::map_gpu::RetiredAtlasBytes,
        scale: u32,
        render_opts: glasnost_render::map_gpu::RenderOptions,
        serial: u64,
    ) -> Result<(), glasnost_render::map_gpu::AtlasCapacityError> {
        if let Some(m) = self.map.as_ref().filter(|m| m.serial == serial) {
            return m
                .renderer
                .preflight_scene(device, scene, retired, scale, render_opts);
        }
        self.preflight_cold(device, scene, retired, scale)
    }

    fn preflight_cold(
        &self,
        device: &wgpu::Device,
        scene: &glasnost_render::scene::Scene,
        retired: &glasnost_render::map_gpu::RetiredAtlasBytes,
        scale: u32,
    ) -> Result<(), glasnost_render::map_gpu::AtlasCapacityError> {
        #[cfg(test)]
        if let Some((side, rgba_budget, indexed_budget)) = self.test_atlas_budgets {
            return MapRenderer::preflight_new_with_budgets(
                device,
                scene,
                retired,
                scale,
                side,
                rgba_budget,
                indexed_budget,
            );
        }
        MapRenderer::preflight_new(device, scene, retired, scale)
    }

    fn handle_transient_in_flight(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &mut Session,
        err: glasnost_render::map_gpu::AtlasCapacityError,
        serial: u64,
        epoch_before: u64,
    ) -> Option<PreflightOutcome> {
        if err.needs_live_retire {
            self.retire_map(queue);
            self.batch.remove_image(MAP_IMAGE);
        } else {
            self.map_bound_gpu = false;
            if let Some(m) = self.map.as_mut() {
                m.drawn = None;
            }
        }
        if self.inflight_retry_count < MAX_INFLIGHT_RETRIES {
            self.inflight_retry_count += 1;
            s.pending_gpu_recheck = true;
            s.gpu_recheck_waiting_retire = false;
            s.gpu_retry_redraw_pending = true;
            return Some(PreflightOutcome::TransientCpu);
        }
        // Round 16 F05: beyond MAX_INFLIGHT_RETRIES, verify cold fit with
        // retired = 0. If the scene fits cold, stop active busy-polling and
        // arm ONE completion-driven redraw via `RetiredAtlasBytes` instead of
        // degrading Tier 0.
        let zero = glasnost_render::map_gpu::RetiredAtlasBytes::new();
        let scale = s.render_scale().clamp(1, 4);
        if self.preflight_cold(device, s.scene(), &zero, scale).is_ok() {
            s.gpu_retry_redraw_pending = false;
            s.pending_gpu_recheck = true;
            // An unrelated frame while waiting must not replace the callback
            // or spawn another poller. Only AtlasRetired::handle consumes it.
            if s.gpu_recheck_waiting_retire && self.retire_wake_armed.is_some() {
                return Some(PreflightOutcome::TransientCpu);
            }
            s.gpu_recheck_waiting_retire = true;
            if let Some(wake) = self.retire_wake.clone() {
                self.clear_retire_wake_arm();
                let done = Arc::new(AtomicBool::new(false));
                let fired = Arc::clone(&done);
                let post = Arc::new(move || {
                    if !fired.swap(true, Ordering::AcqRel) {
                        wake(AtlasRetired(serial));
                    }
                });
                #[cfg(test)]
                if let Some(complete) = self.before_retire_arm.take() {
                    complete();
                }
                self.retired_atlas_bytes
                    .set_wake_callback(Some(post.clone()));
                self.retire_wake_armed = Some(Arc::clone(&done));
                // If completion raced registration, post through the same
                // one-shot as the queue. Only the event consumes the wait.
                if self.retired_atlas_bytes.completed_epoch() != epoch_before
                    || self.retired_atlas_bytes.total_bytes() == 0
                {
                    post();
                }
                #[cfg(not(target_arch = "wasm32"))]
                if !done.load(Ordering::Acquire) {
                    self.poll_retirement(device, done);
                }
            }
            return Some(PreflightOutcome::TransientCpu);
        }
        // Does not fit cold -> intrinsic overflow; allow monotonic tier degradation.
        None
    }

    fn preflight_and_degrade(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &mut Session,
        serial: u64,
    ) -> PreflightOutcome {
        let scale = s.render_scale().clamp(1, 4);
        let render_opts = s.render_options();
        let epoch_before = self.retired_atlas_bytes.completed_epoch();
        let err = match self.preflight_current(
            device,
            s.scene(),
            &self.retired_atlas_bytes,
            scale,
            render_opts,
            serial,
        ) {
            Ok(()) => {
                s.pending_gpu_recheck = false;
                s.gpu_recheck_waiting_retire = false;
                s.gpu_retry_redraw_pending = false;
                self.inflight_retry_count = 0;
                self.clear_retire_wake_arm();
                return PreflightOutcome::ProceedGpu;
            }
            Err(err) => err,
        };

        // Suppressed network preflight failure (R07): NEVER mutate gpu_tier,
        // Scene, or Live, and schedule ZERO wakeups; present this frame via
        // lossless CPU `s.map_rgba()` and recheck at the current tier on the
        // first unsuppressed frame.
        if s.redraw_suppressed() {
            self.clear_retire_wake_arm();
            s.pending_gpu_recheck = true;
            s.gpu_recheck_waiting_retire = false;
            s.gpu_retry_redraw_pending = false;
            self.map_bound_gpu = false;
            if let Some(m) = self.map.as_mut() {
                m.drawn = None;
            }
            return PreflightOutcome::TransientCpu;
        }

        if err.transient_in_flight
            && let Some(outcome) =
                self.handle_transient_in_flight(device, queue, s, err, serial, epoch_before)
        {
            return outcome;
        }

        // Intrinsic overflow while unsuppressed: advance `gpu_tier` monotonically
        // (Normal -> Tier1 -> Tier2 -> Tier3), re-running preflight after each step.
        use crate::art::GpuDegradeTier;
        let mut last_err = err;
        let mut tier = s.gpu_degrade_tier();
        while let Some(next_tier) = match tier {
            GpuDegradeTier::Normal => Some(GpuDegradeTier::Tier1),
            GpuDegradeTier::Tier1 => Some(GpuDegradeTier::Tier2),
            GpuDegradeTier::Tier2 => Some(GpuDegradeTier::Tier3),
            GpuDegradeTier::Tier3 => None,
        } {
            tier = next_tier;
            s.apply_gpu_degrade_tier(tier);
            let next_scale = s.render_scale().clamp(1, 4);
            let next_opts = s.render_options();
            let epoch_step = self.retired_atlas_bytes.completed_epoch();
            match self.preflight_current(
                device,
                s.scene(),
                &self.retired_atlas_bytes,
                next_scale,
                next_opts,
                serial,
            ) {
                Ok(()) => {
                    s.pending_gpu_recheck = false;
                    s.gpu_recheck_waiting_retire = false;
                    s.gpu_retry_redraw_pending = false;
                    self.inflight_retry_count = 0;
                    self.clear_retire_wake_arm();
                    return PreflightOutcome::ProceedGpu;
                }
                Err(step_err) if step_err.transient_in_flight => {
                    if let Some(outcome) = self
                        .handle_transient_in_flight(device, queue, s, step_err, serial, epoch_step)
                    {
                        return outcome;
                    }
                    last_err = step_err;
                }
                Err(step_err) => {
                    last_err = step_err;
                }
            }
        }

        s.pending_gpu_recheck = false;
        s.gpu_recheck_waiting_retire = false;
        s.gpu_retry_redraw_pending = false;
        self.clear_retire_wake_arm();
        PreflightOutcome::PermanentFallback(last_err.to_string())
    }

    #[cfg(test)]
    pub(crate) fn has_uploaded_icon_pages(&self) -> bool {
        self.icon_pages_serial.is_some()
    }

    fn retire_map(&mut self, queue: &wgpu::Queue) {
        if let Some(mut m) = self.map.take() {
            m.renderer.retire_to_queue(queue);
        }
        self.map_bound_gpu = false;
    }

    /// Draws each view pixel as `factor` × `factor` screen pixels on a
    /// target of `target` screen pixels, from its top left corner
    /// (`super::display`; design: readable text and display scale (lead's
    /// request 2026-11-10)). The default, factor 1, draws view pixels as
    /// they are.
    pub fn set_screen(&mut self, factor: u32, target: (u32, u32)) {
        self.screen = (factor.max(1), target);
    }

    /// The counts since the last call (draws, instances, uploads).
    pub fn take_stats(&mut self) -> DrawStats {
        DrawStats {
            map: self
                .map
                .as_mut()
                .map(|m| m.renderer.take_stats())
                .unwrap_or_default(),
            batch: self.batch.take_stats(),
            rebuilds: std::mem::take(&mut self.rebuilds),
            kept: std::mem::take(&mut self.kept),
            atlas: self
                .map
                .as_ref()
                .map(|m| m.renderer.atlas_use())
                .unwrap_or_default(),
        }
    }

    fn lap(&self) -> f64 {
        self.lap_clock.map_or(0.0, |c| c())
    }

    /// Takes the client's frame for a view of `size` view pixels: records the
    /// battlefield into `encoder` (falling back to the CPU compose for the
    /// rest of the game when that fails, from that frame on) and uploads and
    /// prepares the batch. Draw it with [`GpuDraw::draw`] after `encoder`'s
    /// work. A finished game's battlefield resources go before the next
    /// frame.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        client: &mut Client,
        size: (u32, u32),
        encoder: &mut wgpu::CommandEncoder,
    ) {
        let start = self.lap();
        // design: render (#103): the painter's atlas takes the GPU atlas's side (a no-op once it has)
        client.fit_atlas(self.batch.atlas_side());
        if let Some(m) = &self.map {
            client.fit_poses(m.renderer.rgba_budget());
        }
        let serial = client.game_serial;
        let in_game = client.shell.screen == Screen::Game && client.session.is_some();
        if !in_game || self.inflight_game_serial != serial {
            self.inflight_game_serial = serial;
            self.inflight_retry_count = 0;
            self.clear_retire_wake_arm();
        }
        let goes = renderer_goes(self.map.as_ref().map(|m| m.serial), in_game, serial);
        if goes {
            // design: render (#102): the atlas and targets of a finished game go now, not when the next game's are built
            self.retire_map(queue);
        }
        if goes || self.icon_pages_serial.is_some_and(|s| s != serial) {
            self.batch.clear_icon_pages();
            self.icon_pages_serial = None;
            if in_game {
                client.painter.touch_icon_pages();
            }
        }
        if !in_game {
            // design: render (#102): with its image, which holds the target (or the CPU picture)
            self.batch.remove_image(MAP_IMAGE);
            self.map_bound_gpu = false;
            self.batch.clear_icon_pages();
            self.icon_pages_serial = None;
        }
        // design: render (#101): a new game tries the GPU again
        self.fallback.frame(&mut client.cpu_map, serial);
        let max_tex = device.limits().max_texture_dimension_2d;
        let (list, images, radar_changed) = client.prepare_frame_with_limit(Some(max_tex));
        self.laps = DrawLaps {
            hud: self.lap() - start,
            ..DrawLaps::default()
        };
        let on_gpu = !client.cpu_map && client.shell.screen == Screen::Game;
        if !on_gpu {
            self.map_bound_gpu = false;
            if let Some(m) = self.map.as_mut() {
                // design: render (#112): the target is not drawn this frame (and the CPU picture may stand in for it), so the next frame on the GPU draws it
                m.drawn = None;
            }
        }
        let mut actual_map_scale = 1u32;
        if on_gpu && let Some(s) = client.session.as_mut() {
            let result = match self.prepare_map(device, queue, s, serial) {
                PreflightOutcome::ProceedGpu => {
                    self.render_map(device, queue, s, encoder).map(Some)
                }
                PreflightOutcome::TransientCpu => Ok(None),
                PreflightOutcome::PermanentFallback(e) => Err(e),
            };
            if let Ok(Some((phys, scale))) = result {
                self.inflight_retry_count = 0;
                client
                    .painter
                    .set_image_hd(MAP_IMAGE, (phys.0 as i32, phys.1 as i32), scale > 1);
                actual_map_scale = scale;
            } else {
                if let Err(e) = result {
                    log::warn!("this game's battlefield is drawn on the CPU: {e}");
                    self.fallback.failed(&mut client.cpu_map, serial);
                    self.retire_map(queue);
                    self.clear_retire_wake_arm();
                }
                // Both transient and permanent fallback compose this frame at
                // logical centres, including failures after a successful sync.
                s.redraw_for_cpu_coverage();
                let v = s.view();
                let (cw, ch, rgba) =
                    fit_cpu_rgba_to_limit(v.size.0, v.size.1, s.map_rgba(), max_tex);
                self.batch
                    .set_image(device, queue, MAP_IMAGE, cw, ch, &rgba);
                client
                    .painter
                    .set_image_hd(MAP_IMAGE, (cw as i32, ch as i32), false);
            }
        }
        let batched = self.lap();
        let painter = &mut client.painter;
        if painter.dirty {
            self.batch.set_palettes(device, queue, &painter.palettes);
            painter.dirty = false;
        }
        self.batch.upload_atlas(queue, &mut painter.atlas);
        if !in_game || painter.icon_pages.is_empty() {
            if self.icon_pages_serial.is_some() {
                self.batch.clear_icon_pages();
                self.icon_pages_serial = None;
            }
        } else {
            for (idx, page) in painter.icon_pages.iter_mut().enumerate() {
                self.batch.upload_icon_page(device, queue, idx as u32, page);
            }
            self.icon_pages_serial = Some(serial);
        }
        // design: #631 R7 P2.1 / R8 P2.2: release cleared GPU textures (e.g.
        // BRIEFING_IMAGE) before uploading any replacement images for this frame.
        for &id in &images.cleared {
            self.batch.remove_image(id);
        }
        for (id, w, h, rgba) in &images.changed {
            self.batch.set_image(device, queue, *id, *w, *h, rgba);
        }
        if radar_changed {
            let (w, h) = glasnost_ui::hud::RADAR;
            self.batch.set_image(
                device,
                queue,
                RADAR_IMAGE,
                w as u32,
                h as u32,
                &client.radar_sent,
            );
        }
        painter.quads_into(&list, &mut self.quads);
        self.size = size;
        self.batch.prepare_scaled(
            device,
            queue,
            size,
            self.screen.0,
            actual_map_scale,
            &self.quads,
        );
        self.laps.batch = self.lap() - batched;
    }

    /// Records the prepared frame into `pass`: the batch maps view pixels
    /// onto a viewport of the view's size times the factor, so each view
    /// pixel covers a whole square of screen pixels and the batch's texel
    /// reads (`batch2d.wgsl`, pixel centres floored in view pixels) give
    /// the nearest-neighbour enlargement of the 1x picture.
    ///
    /// A frame is drawn once the encoder its [`GpuDraw::prepare`] recorded
    /// into is submitted, or recorded into that encoder to be submitted with
    /// it: the battlefield it recorded counts as shown from then on, and a
    /// frame that is not drawn leaves it to be recorded again (design:
    /// render (#521)).
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(m) = self.map.as_ref() {
            // design: render (#521)
            m.shown.set(true);
        }
        let (f, target) = self.screen;
        if f > 1 {
            // design: readable text and display scale (lead's request 2026-11-10): whole-number factor, nearest neighbour, from the top left corner
            let w = (self.size.0 * f).min(target.0).max(1);
            let h = (self.size.1 * f).min(target.1).max(1);
            pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        }
        self.batch.draw(pass);
    }

    /// Recheck the actual sampling grid after upload, including a repack
    /// that changed residency without rewriting any scene image. An extra
    /// pose may itself change the layout. In that case do one conservative
    /// redraw that is safe for every grid and stop retrying this frame.
    fn prepare_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &mut Session,
        serial: u64,
    ) -> PreflightOutcome {
        for attempt in 0..=2 {
            let outcome = self.preflight_and_degrade(device, queue, s, serial);
            if !matches!(outcome, PreflightOutcome::ProceedGpu) {
                return outcome;
            }
            let start = self.lap();
            if let Err(e) = self.sync_map(device, queue, s, serial) {
                return PreflightOutcome::PermanentFallback(e);
            }
            self.laps.sync += self.lap() - start;
            let Some(map) = self.map.as_ref() else {
                return PreflightOutcome::PermanentFallback("no map renderer".into());
            };
            if attempt == 2
                || !s.redraw_for_atlas_coverage(
                    |id| map.renderer.rgba_coverage_scale(id),
                    attempt == 1,
                )
            {
                break;
            }
        }
        PreflightOutcome::ProceedGpu
    }

    fn sync_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &Session,
        serial: u64,
    ) -> Result<(), String> {
        let scale = s.render_scale().clamp(1, 4);
        let render_opts = s.render_options();
        let max_tex = device.limits().max_texture_dimension_2d;
        let (w, h) = s.view().size;
        let (w, h) = (w.saturating_mul(scale), h.saturating_mul(scale));
        if w > max_tex || h > max_tex {
            return Err(format!(
                "map target {w}x{h} exceeds device texture limit {max_tex}"
            ));
        }
        // Upload what the game's scene gained or rewrote (the atlas grows
        // when full), or all of it for a new game or when the atlas is at the
        // device's limit (design: render (#105)).
        let synced = match self.map.as_mut() {
            Some(m) if m.serial == serial => m
                .renderer
                .sync_for_scale_opts(device, queue, s.scene(), scale, render_opts)
                .is_ok(),
            _ => false,
        };
        if !synced {
            self.rebuilds += 1;
            // design: render (#102): the old renderer and its target go before the new one is built, so the two atlases never exist at once
            self.retire_map(queue);
            self.batch.remove_image(MAP_IMAGE);
            let mut renderer = {
                #[cfg(test)]
                {
                    if let Some((side, rgba_budget, indexed_budget)) = self.test_atlas_budgets {
                        MapRenderer::with_side_and_budgets(
                            device,
                            queue,
                            s.scene(),
                            COLOR_FORMAT,
                            side,
                            rgba_budget,
                            indexed_budget,
                            self.retired_atlas_bytes.clone(),
                            scale,
                        )
                        .map_err(|e| e.to_string())?
                    } else {
                        MapRenderer::new_scaled(
                            device,
                            queue,
                            s.scene(),
                            COLOR_FORMAT,
                            self.retired_atlas_bytes.clone(),
                            scale,
                        )
                        .map_err(|e| e.to_string())?
                    }
                }
                #[cfg(not(test))]
                {
                    MapRenderer::new_scaled(
                        device,
                        queue,
                        s.scene(),
                        COLOR_FORMAT,
                        self.retired_atlas_bytes.clone(),
                        scale,
                    )
                    .map_err(|e| e.to_string())?
                }
            };
            if render_opts.true_color {
                renderer
                    .sync_for_scale_opts(device, queue, s.scene(), scale, render_opts)
                    .map_err(|e| e.to_string())?;
            }
            self.map = Some(MapGpu {
                serial,
                renderer,
                physical_size: (0, 0),
                targets: None,
                light: None,
                light_tags: 0,
                drawn: None,
                shown: std::cell::Cell::new(false),
            });
        }
        Ok(())
    }

    /// Draws the session's battlefield into the map target.
    fn render_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &Session,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<((u32, u32), u32), String> {
        let start = self.lap();
        let v = s.view();
        let scale = s.render_scale().clamp(1, 4);
        let render_opts = s.render_options();
        let phys = (
            v.size.0.saturating_mul(scale),
            v.size.1.saturating_mul(scale),
        );
        let m = self.map.as_mut().ok_or("no map renderer")?;
        let need_targets = remake_targets(m.targets.as_ref().map(|_| m.physical_size), phys);
        if need_targets || !self.map_bound_gpu {
            if need_targets {
                // design: render (#130): the targets' views are made with them, not every frame
                // design: render (#112): a new target holds no battlefield
                m.drawn = None;
                let (color, depth) = targets(device, phys, COLOR_FORMAT);
                let color_view = color.create_view(&Default::default());
                let depth_view = depth.create_view(&Default::default());
                m.targets = Some(MapTargets {
                    color,
                    color_view,
                    _depth: depth,
                    depth_view,
                });
                m.physical_size = phys;
            }
            let t = m.targets.as_ref().ok_or("no map targets")?;
            self.batch
                .set_image_view(device, MAP_IMAGE, &t.color_view, phys);
            self.map_bound_gpu = true;
        }
        let t = m.targets.as_ref().ok_or("no map targets")?;
        let clock = self.lap_clock;
        let lap = || clock.map_or(0.0, |c| c());
        let lit = lap();
        self.laps.sync += lit - start;
        let light = m.light.get_or_insert_with(LightKept::default);
        let kept = light.update(s, &v, &mut m.light_tags, &mut m.renderer, queue);
        let alpha = light.alpha.as_deref().map(|a| (a, Some(m.light_tags)));
        let drawn = lap();
        self.laps.light = drawn - lit;
        let stamp = s.scene_stamp();
        // design: render (#112): nothing the drawing reads changed since the target was drawn, so it shows as it is
        // design: render (#521): once a drawn frame took the encoder it was recorded into
        if kept
            && m.shown.get()
            && m.drawn.as_ref().is_some_and(|d| {
                d.stamp == stamp
                    && d.view == v
                    && d.filter == *s.filter()
                    && d.render_scale == scale
                    && d.render_opts == render_opts
            })
        {
            self.kept += 1;
            self.laps.map = lap() - drawn;
            return Ok((phys, scale));
        }
        m.renderer.render_lit_scaled_opts_into(
            device,
            queue,
            encoder,
            (&t.color, &t.color_view),
            &t.depth_view,
            s.scene(),
            &v,
            s.filter(),
            &glasnost_render::compose::ComposeQuirks::default(),
            alpha,
            scale,
            render_opts,
        );
        m.drawn = Some(MapDrawn {
            stamp,
            view: v,
            filter: s.filter().clone(),
            render_scale: scale,
            render_opts,
        });
        // design: render (#521): recorded, not yet shown: a frame dropped before it is drawn leaves the next frame to record it again
        m.shown.set(false);
        self.laps.map = lap() - drawn;
        Ok((phys, scale))
    }
}

struct Gfx {
    /// GPU frame times (the benchmark, where the device has timestamps).
    timer: Option<glasnost_render::timer::GpuTimer>,
    /// The backend and adapter, for the benchmark's summary.
    device_label: String,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// The format the frame is drawn in: the surface's, or its non-sRGB
    /// form (`surface_formats`).
    view_format: wgpu::TextureFormat,
    draw: GpuDraw,
    backend: &'static str,
    webgpu_extras: bool,
    frames_presented: u64,
    /// Kept to make a new surface and device after a loss (design: render
    /// (#100)).
    instance: wgpu::Instance,
    /// The benchmark's frames, with or without vsync: how the device was
    /// asked for.
    timing: Option<bool>,
    /// Set by the device-lost callback when the device was lost under us
    /// (design: render (#100)).
    device_lost: Arc<AtomicBool>,
    /// The surface said it was lost (design: render (#100)).
    surface_lost: bool,
    /// The surface was configured again at another size: the client is
    /// given the new size (`GameApp::fit_window`).
    refit: bool,
}

impl Gfx {
    /// `timing`: the benchmark's frames, with or without vsync.
    async fn new(
        window: Arc<Window>,
        backend: BackendChoice,
        display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>,
        timing: Option<bool>,
    ) -> Result<Self, String> {
        let instance = gpu::create_instance(backend, display).await;
        Self::on(instance, window, timing, 0).await
    }

    /// A new surface and device from the kept instance after a loss, the old
    /// ones dropped first (design: render (#100)). The presented frames
    /// count on.
    async fn rebuild(self) -> Result<Self, String> {
        let Self {
            timer,
            draw,
            surface,
            queue,
            device,
            instance,
            window,
            timing,
            frames_presented,
            ..
        } = self;
        drop(timer);
        drop(draw);
        drop(surface);
        drop(queue);
        drop(device);
        Self::on(instance, window, timing, frames_presented).await
    }

    /// Whether the device or the surface was lost (design: render (#100)).
    fn lost(&self) -> bool {
        self.surface_lost || self.device_lost.load(Ordering::Acquire)
    }

    /// The surface, device and drawer for `window` from `instance`.
    async fn on(
        instance: wgpu::Instance,
        window: Arc<Window>,
        timing: Option<bool>,
        frames_presented: u64,
    ) -> Result<Self, String> {
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("could not create a drawing surface: {e}"))?;
        let adapter = gpu::request_adapter(&instance, Some(&surface))
            .await
            .map_err(|e| e.to_string())?;
        let info = adapter.get_info();
        let webgpu_extras = gpu::extras_available(&adapter);
        let (device, queue) = match timing {
            Some(_) => {
                gpu::request_device_with(&adapter, glasnost_render::timer::TIMER_FEATURES).await
            }
            None => gpu::request_device(&adapter).await,
        }
        .map_err(|e| e.to_string())?;
        // design: render (#100): a loss under us is rebuilt before the next frame; our own drop is none
        let device_lost = Arc::new(AtomicBool::new(false));
        let flag = device_lost.clone();
        let wake = Arc::downgrade(&window);
        device.set_device_lost_callback(move |reason, message| {
            report_device_loss(&flag, reason, &message, || {
                if let Some(window) = wake.upgrade() {
                    window.request_redraw();
                }
            });
        });
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the surface is not supported by this adapter")?;
        let caps = surface.get_capabilities(&adapter);
        let (format, view_format) = surface_formats(&caps.formats, config.format);
        config.format = format;
        if view_format != format {
            config.view_formats.push(view_format);
        }
        config.present_mode = match timing {
            Some(false) => wgpu::PresentMode::AutoNoVsync,
            _ => wgpu::PresentMode::AutoVsync,
        };
        let mut draw = GpuDraw::new(&device, view_format);
        let timer = timing.and_then(|_| glasnost_render::timer::GpuTimer::new(&device, &queue));
        if timing.is_some() {
            draw.lap_clock = Some(bench::now);
        }
        let device_label = format!(
            "{} on {} ({})",
            gpu::backend_label(info.backend),
            info.name,
            info.driver
        );
        let mut gfx = Self {
            timer,
            device_label,
            window,
            surface,
            device,
            queue,
            config,
            view_format,
            draw,
            backend: gpu::backend_label(info.backend),
            webgpu_extras,
            frames_presented,
            instance,
            timing,
            device_lost,
            surface_lost: false,
            refit: false,
        };
        gfx.configure(size.width, size.height);
        Ok(gfx)
    }

    fn configure(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        (self.config.width, self.config.height) = surface_size((width, height), max);
        self.surface.configure(&self.device, &self.config);
    }

    fn resize(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let next = surface_size((width, height), max);
        if next == (self.config.width, self.config.height) {
            return;
        }
        (self.config.width, self.config.height) = next;
        self.surface.configure(&self.device, &self.config);
    }

    /// Configures the surface again after a frame that asked for it.
    fn reconfigure(&mut self) {
        let max = self.device.limits().max_texture_dimension_2d;
        let inner = self.window.inner_size();
        let (w, h) = reconfigured_size(
            (self.config.width, self.config.height),
            (inner.width, inner.height),
            max,
        );
        let before = (self.config.width, self.config.height);
        self.configure(w, h);
        self.refit |= (self.config.width, self.config.height) != before;
    }

    /// Configures the surface at the window's size now if that differs
    /// from its own (#150: a resize while the graphics were being made).
    fn follow_window(&mut self) {
        let max = self.device.limits().max_texture_dimension_2d;
        let inner = self.window.inner_size();
        let size = reconfigured_size(
            (self.config.width, self.config.height),
            (inner.width, inner.height),
            max,
        );
        if size != (self.config.width, self.config.height) {
            self.resize(size.0, size.1);
        }
    }

    /// Draws the client's frame; `timing` numbers a benchmark frame, whose
    /// times come back, with what came of the try (#99).
    fn render(
        &mut self,
        client: &mut Client,
        timing: Option<u64>,
    ) -> Result<(FrameEnd, Drawn), String> {
        let mut end = FrameEnd::default();
        let clock = frame_clock(timing);
        let now = || clock.map_or(0.0, |c| c());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("game frame"),
            });
        if let Some(t) = self.timer.as_mut().filter(|_| timing.is_some()) {
            t.begin(&mut encoder);
        }
        // The picture is drawn in view pixels and shown at the display
        // factor (`super::display`).
        let factor = client.display().factor.max(1) as u32;
        let view = (client.size.0.max(1) as u32, client.size.1.max(1) as u32);
        self.draw
            .set_screen(factor, (self.config.width, self.config.height));
        self.draw
            .prepare(&self.device, &self.queue, client, view, &mut encoder);
        // design: render (#130): the surface texture is taken after the frame's CPU work, just before the final pass, so it is held as briefly as can be. A frame that gets none drops its encoder; its uploads are queued writes and go with the next submission, and the next frame records the battlefield again (design: render (#521): a frame not drawn leaves the battlefield it recorded unshown, `GpuDraw::draw`).
        let t0 = now();
        let (frame, state) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => (Some(t), SurfaceState::Success),
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => (Some(t), SurfaceState::Suboptimal),
            wgpu::CurrentSurfaceTexture::Timeout => (None, SurfaceState::Timeout),
            wgpu::CurrentSurfaceTexture::Occluded => (None, SurfaceState::Occluded),
            wgpu::CurrentSurfaceTexture::Outdated => (None, SurfaceState::Outdated),
            wgpu::CurrentSurfaceTexture::Lost => (None, SurfaceState::Lost),
            wgpu::CurrentSurfaceTexture::Validation => (None, SurfaceState::Validation),
        };
        let (step, reconfigure) = surface_step(state);
        let frame = match (step, frame) {
            (SurfaceStep::Draw, Some(t)) => t,
            (SurfaceStep::Hidden, _) => return Ok((end, Drawn::Hidden)),
            // design: render (#100): a lost surface is made anew with its device before the next frame, not reconfigured
            (SurfaceStep::Lost, _) => {
                self.surface_lost = true;
                return Ok((end, Drawn::Again));
            }
            (SurfaceStep::Invalid, _) => {
                return Err("the surface texture failed validation".into());
            }
            _ => {
                if reconfigure {
                    self.reconfigure();
                }
                return Ok((end, Drawn::Again));
            }
        };
        let t1 = now();
        end.acquire = t1 - t0;
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("game frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.draw.draw(&mut pass);
        }
        if let Some(t) = self.timer.as_mut().filter(|_| timing.is_some()) {
            t.end(&mut encoder);
        }
        let commands = encoder.finish();
        let t2 = now();
        self.queue.submit([commands]);
        if let (Some(t), Some(n)) = (self.timer.as_mut(), timing) {
            t.submitted(n);
        }
        self.window.pre_present_notify();
        self.queue.present(frame);
        self.frames_presented += 1;
        // A drawn frame that asked for it (a suboptimal surface) configures
        // the surface again once it is presented.
        if reconfigure {
            self.reconfigure();
        }
        if timing.is_some() {
            end.encode = t2 - t1;
            end.submit = now() - t2;
            end.laps = self.draw.laps;
            end.stats = self.draw.take_stats();
            if let Some(t) = self.timer.as_mut() {
                end.gpu = t.collect(&self.device);
            }
        }
        Ok((end, Drawn::Yes))
    }

    /// The benchmark's last GPU times, once the device is idle (native).
    fn finish_timer(&mut self, b: &mut Bench) {
        if let Some(t) = self.timer.as_mut() {
            #[cfg(not(target_arch = "wasm32"))]
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
            let rest = t.collect(&self.device);
            b.gpu_times(&rest);
        }
    }
}

/// The surface backend alone cannot distinguish GPU map draws from a CPU
/// map uploaded to the same batch. Report the presented binding, including
/// transient fallbacks, and the actual session map even without a generator.
#[cfg(target_arch = "wasm32")]
fn publish_battlefield(client: &Client, draw: &GpuDraw) {
    let Some(s) = client
        .session
        .as_ref()
        .filter(|_| client.shell.screen == Screen::Game)
    else {
        return;
    };
    let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    else {
        return;
    };
    let rect = s.map_rect();
    let gpu = !client.cpu_map
        && draw.map_bound_gpu
        && draw
            .map
            .as_ref()
            .is_some_and(|m| m.serial == client.game_serial && m.drawn.is_some() && m.shown.get());
    let quality = s
        .loaded
        .live
        .as_ref()
        .filter(|live| !live.vfx_quality_stale())
        .map(|_| client.settings.vfx_quality.key());
    let frame = serde_json::json!({
        "tick": s.play.game.world.tick,
        "map": s.map_id,
        "rect": [rect.x, rect.y, rect.w, rect.h],
        "gpu": gpu,
        "tier": s.gpu_degrade_tier() as u8,
        "quality": quality,
    });
    let _ = body
        .dataset()
        .set("glasnostBattlefield", &frame.to_string());
}

/// Mirrors the client's probe into the page when it changed (web only):
/// `data-glasnost-view` (`x,y`), `data-glasnost-selected`, and
/// `data-glasnost-render-scale`, all empty outside a game.
fn publish_probe(client: &Client, last: &mut Option<((i32, i32), usize, u32)>) {
    let now = client.probe().map(|(view, selected)| {
        let scale = client.session.as_ref().map_or(1, Session::render_scale);
        (view, selected, scale)
    });
    if now == *last {
        return;
    }
    *last = now;
    #[cfg(target_arch = "wasm32")]
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let data = body.dataset();
        let (view, selected, scale) = now.map_or(
            (String::new(), String::new(), String::new()),
            |((x, y), n, s)| (format!("{x},{y}"), n.to_string(), s.to_string()),
        );
        let _ = data.set("glasnostView", &view);
        let _ = data.set("glasnostSelected", &selected);
        let _ = data.set("glasnostRenderScale", &scale);
        if now.is_none() {
            let _ = data.set("glasnostBattlefield", "");
        }
    }
}

/// Converts CSS pixels (from `env(safe-area-inset-*)` or `visualViewport`)
/// into logical UI pixels. The scale is surface pixels per CSS pixel on
/// the relevant axis, normally the browser's device pixel ratio.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn css_to_ui(css: f64, surface_scale: f64, factor: i32, ui_percent: i32) -> i32 {
    if !css.is_finite() || css <= 0.0 {
        return 0;
    }
    let scale = if surface_scale.is_finite() && surface_scale > 0.0 {
        surface_scale
    } else {
        1.0
    };
    let fac = f64::from(factor.max(1));
    let pct = f64::from(ui_percent.max(1));
    ((css * scale / fac) * 100.0 / pct).round().max(0.0) as i32
}

/// Mirrors the client's safe-area and keyboard insets into the page when
/// `probe=1` (web only): `data-glasnost-insets` holds
/// `<top>,<right>,<bottom>,<left> <keyboard>`.
fn publish_insets(client: &Client, last: &mut String) {
    let (s, kb) = client.insets();
    let now = format!("{},{},{},{} {}", s.top, s.right, s.bottom, s.left, kb);
    if now == *last {
        return;
    }
    *last = now.clone();
    #[cfg(target_arch = "wasm32")]
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let _ = body.dataset().set("glasnostInsets", &now);
    }
}

/// Id of the off-screen text input bridging mobile virtual keyboards to canvas fields.
#[cfg(target_arch = "wasm32")]
const MOBILE_TEXT_ID: &str = "glasnost-text";
/// Id of the hidden probe element whose computed paddings carry CSS
/// `env(safe-area-inset-*)`.
#[cfg(target_arch = "wasm32")]
const SAFE_PROBE_ID: &str = "glasnost-safe";

#[cfg(target_arch = "wasm32")]
fn parse_css_px(s: &str) -> f64 {
    s.trim()
        .strip_suffix("px")
        .unwrap_or(s.trim())
        .parse::<f64>()
        .unwrap_or(0.0)
}

#[cfg(target_arch = "wasm32")]
fn read_web_viewport(win: &web_sys::Window, css_size: (i32, i32)) -> WebViewport {
    let mut web = WebViewport {
        css_size,
        dpr: win.device_pixel_ratio(),
        ..Default::default()
    };
    if let Some(el) = win
        .document()
        .and_then(|doc| doc.get_element_by_id(SAFE_PROBE_ID))
        && let Ok(Some(style)) = win.get_computed_style(&el)
    {
        let prop = |name: &str| {
            style
                .get_property_value(name)
                .ok()
                .map_or(0.0, |v| parse_css_px(&v))
        };
        web.top = prop("padding-top");
        web.right = prop("padding-right");
        web.bottom = prop("padding-bottom");
        web.left = prop("padding-left");
    }

    if let Ok(inner_h) = win.inner_height().map(|v| v.as_f64().unwrap_or(0.0))
        && let Ok(vv) = js_sys::Reflect::get(win, &"visualViewport".into())
        && !vv.is_null()
        && !vv.is_undefined()
    {
        let vv_h = js_sys::Reflect::get(&vv, &"height".into())
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(inner_h);
        let vv_top = js_sys::Reflect::get(&vv, &"offsetTop".into())
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let diff = (inner_h - vv_h - vv_top).max(0.0);
        // Ignore tiny address-bar chrome shifts (< 60 CSS px); treat larger
        // shrinkages as an active soft keyboard.
        if diff >= 60.0 {
            web.keyboard = diff;
        }
    }
    web
}

#[cfg(target_arch = "wasm32")]
fn install_web_insets(proxy: EventLoopProxy<GameEvent>) {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let Some(win) = web_sys::window() else {
        return;
    };
    let notify = |p: EventLoopProxy<GameEvent>| {
        Closure::<dyn FnMut()>::new(move || {
            let _ = p.send_event(GameEvent::InsetsChanged);
        })
    };
    for ev in ["resize", "orientationchange"] {
        let cb = notify(proxy.clone());
        let _ = win.add_event_listener_with_callback(ev, cb.as_ref().unchecked_ref());
        cb.forget();
    }
    if let Ok(vv) = js_sys::Reflect::get(&win, &"visualViewport".into())
        && let Ok(target) = vv.dyn_into::<web_sys::EventTarget>()
    {
        for ev in ["resize", "scroll"] {
            let cb = notify(proxy.clone());
            let _ = target.add_event_listener_with_callback(ev, cb.as_ref().unchecked_ref());
            cb.forget();
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn web_vibrate(ms: u32) {
    let Some(win) = web_sys::window() else {
        return;
    };
    let Ok(nav) = js_sys::Reflect::get(&win, &"navigator".into()) else {
        return;
    };
    let Ok(func) = js_sys::Reflect::get(&nav, &"vibrate".into()) else {
        return;
    };
    if let Some(f) = wasm_bindgen::JsCast::dyn_ref::<js_sys::Function>(&func) {
        let _ = f.call1(&nav, &wasm_bindgen::JsValue::from(ms));
    }
}

#[cfg(target_arch = "wasm32")]
fn mobile_text_input() -> Option<web_sys::HtmlInputElement> {
    use wasm_bindgen::JsCast;
    web_sys::window()?
        .document()?
        .get_element_by_id(MOBILE_TEXT_ID)?
        .dyn_into()
        .ok()
}

#[cfg(target_arch = "wasm32")]
fn mobile_text_focused() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        .is_some_and(|e| e.id() == MOBILE_TEXT_ID)
}

/// Mirrors the active text input's contents when `probe=1` (web only):
/// `data-glasnost-text` holds the live text of the focused field.
fn publish_text(client: &Client, last: &mut String) {
    let now = client.active_text().map(|(_, s)| s).unwrap_or_default();
    if now == *last {
        return;
    }
    *last = now.clone();
    #[cfg(target_arch = "wasm32")]
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let _ = body.dataset().set("glasnostText", &now);
    }
}

#[cfg(any(target_arch = "wasm32", test))]
enum MobileInput {
    Text(String),
    Key(Key),
}

#[cfg(any(target_arch = "wasm32", test))]
impl MobileInput {
    /// The shared DOM input may have advanced to another field while
    /// an edit or key was queued. Never retarget it to the new field.
    fn apply(self, client: &mut Client, field_tag: u8) -> bool {
        if !matches!(client.active_text(), Some((tag, _)) if tag == field_tag) {
            return false;
        }
        match self {
            Self::Text(text) => client.set_mobile_text(&text),
            Self::Key(key) => {
                client.key(key, true);
                client.key(key, false);
            }
        }
        true
    }
}

/// The DOM keeps its raw text during composition. Rust may filter it or
/// shorten it to the field's limit before the keyboard commits the edit.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct MobileValue {
    composing: bool,
    prev: String,
}

#[cfg(any(target_arch = "wasm32", test))]
impl MobileValue {
    fn key(&self, key: &str, is_composing: bool, empty: impl FnOnce() -> bool) -> Option<Key> {
        // Check at keydown, before compositionend can clear the live flag.
        if self.composing || is_composing {
            return None;
        }
        match key {
            "Enter" => Some(Key::Enter),
            "Escape" => Some(Key::Escape),
            "Backspace" if empty() => Some(Key::Backspace),
            _ => None,
        }
    }

    /// Whether to forward this value to the client. A final event also
    /// wakes an idle window to apply a deferred correction to the DOM.
    fn input(&mut self, value: &str, composition_end: bool) -> bool {
        if composition_end {
            self.composing = false;
        } else if self.prev == value {
            return false;
        }
        value.clone_into(&mut self.prev);
        true
    }

    /// Whether the field should be written back from the canvas. A newly
    /// focused field always gets its own text.
    fn write_back(&mut self, value: &str, new_field: bool) -> bool {
        if !new_field && (self.composing || self.prev == value) {
            return false;
        }
        self.composing = false;
        value.clone_into(&mut self.prev);
        true
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct MobileBridgeState {
    value: std::cell::RefCell<MobileValue>,
    field_tag: std::cell::Cell<u8>,
    input: std::cell::RefCell<Option<web_sys::HtmlInputElement>>,
    last_hint: std::cell::RefCell<Option<String>>,
    last_max_len: std::cell::Cell<Option<Option<usize>>>,
}

/// An idle redraw with no active or previously displayed mobile field
/// needs no DOM calls. Input always reconciles focus while the game is active.
#[cfg(any(target_arch = "wasm32", test))]
fn needs_mobile_text_sync(client: &Client, touch_input: bool, field_tag: u8) -> bool {
    // spec: S-0201 claim 16. Opening the field focuses the input, and
    // dismissing it can focus the canvas. Neither may undo a real blur.
    !client.game_input_blocked() && (field_tag != 0 || (touch_input && client.typing_text()))
}

#[cfg(target_arch = "wasm32")]
fn sync_mobile_text(bridge: &MobileBridgeState, client: &Client, touch_input: bool) {
    use wasm_bindgen::JsCast;
    let input = {
        let cached = bridge.input.borrow().clone();
        match cached.filter(|el| el.is_connected()) {
            Some(el) => el,
            None => {
                let Some(el) = mobile_text_input() else {
                    return;
                };
                *bridge.input.borrow_mut() = Some(el.clone());
                *bridge.last_hint.borrow_mut() = None;
                bridge.last_max_len.set(None);
                el
            }
        }
    };
    let focused = mobile_text_focused();
    if touch_input && let Some((tag, rust_text)) = client.active_text() {
        let hint = client.enter_key_hint();
        let max_len = client.active_text_max_len();
        if bridge.last_hint.borrow().as_deref() != Some(hint) {
            let _ = input.set_attribute("enterkeyhint", hint);
            *bridge.last_hint.borrow_mut() = Some(hint.to_owned());
        }
        if bridge.last_max_len.get() != Some(max_len) {
            if let Some(limit) = max_len {
                let _ = input.set_attribute("maxlength", &limit.to_string());
            } else {
                let _ = input.remove_attribute("maxlength");
            }
            bridge.last_max_len.set(Some(max_len));
        }
        let new_field = !focused || bridge.field_tag.get() != tag;
        if new_field {
            let mode = match tag {
                super::client::MAP_SEED_FIELD => "numeric",
                super::client::MOD_CATALOG_SEARCH_FIELD => "search",
                super::client::MOD_CATALOG_FEED_FIELD => "url",
                _ => "text",
            };
            let _ = input.set_attribute("inputmode", mode);
        }
        if bridge.value.borrow_mut().write_back(&rust_text, new_field) {
            bridge.field_tag.set(tag);
            input.set_value(&rust_text);
            let len = rust_text.encode_utf16().count() as u32;
            let _ = input.set_selection_range(len, len);
            if !focused {
                let _ = input.focus();
            }
        }
    } else {
        bridge.value.borrow_mut().composing = false;
        bridge.field_tag.set(0);
        if focused {
            let _ = input.blur();
            if let Some(canvas) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.query_selector("canvas").ok().flatten())
                .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
            {
                let _ = canvas.focus();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn install_mobile_text(proxy: EventLoopProxy<GameEvent>, bridge: std::rc::Rc<MobileBridgeState>) {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let Some(input) = mobile_text_input() else {
        return;
    };
    *bridge.input.borrow_mut() = Some(input.clone());

    let sync_value = |target: &web_sys::HtmlInputElement,
                      b: &MobileBridgeState,
                      p: &EventLoopProxy<GameEvent>,
                      composition_end: bool| {
        let cur = target.value();
        if b.value.borrow_mut().input(&cur, composition_end) {
            let _ = p.send_event(GameEvent::Mobile(b.field_tag.get(), MobileInput::Text(cur)));
        }
    };

    // Track IME composition without ever clearing `target.value` mid-word:
    // every `input` event (including `isComposing == true`) sends the complete
    // field value to Rust so Android keyboards mirror live and never drift past
    // field length limits or during autocorrect / mid-string edits.
    {
        let b = bridge.clone();
        let on_start = Closure::<dyn FnMut()>::new(move || b.value.borrow_mut().composing = true);
        let _ = input.add_event_listener_with_callback(
            "compositionstart",
            on_start.as_ref().unchecked_ref(),
        );
        on_start.forget();
    }
    {
        let b = bridge.clone();
        let target = input.clone();
        let p = proxy.clone();
        let on_end = Closure::<dyn FnMut()>::new(move || {
            sync_value(&target, &b, &p, true);
        });
        let _ = input
            .add_event_listener_with_callback("compositionend", on_end.as_ref().unchecked_ref());
        on_end.forget();
    }

    let target = input.clone();
    let p_in = proxy.clone();
    let b_in = bridge.clone();
    let on_input = Closure::<dyn FnMut(wasm_bindgen::JsValue)>::new(move |_ev| {
        sync_value(&target, &b_in, &p_in, false);
    });
    input.set_oninput(Some(on_input.as_ref().unchecked_ref()));
    on_input.forget();

    let target_k = input.clone();
    let on_key = Closure::<dyn FnMut(wasm_bindgen::JsValue)>::new(move |ev| {
        let is_composing = js_sys::Reflect::get(&ev, &"isComposing".into())
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let key = js_sys::Reflect::get(&ev, &"key".into())
            .ok()
            .and_then(|v| v.as_string())
            .and_then(|key| {
                bridge
                    .value
                    .borrow()
                    .key(&key, is_composing, || target_k.value().is_empty())
            });
        if let Some(key) = key {
            let _ = proxy.send_event(GameEvent::Mobile(
                bridge.field_tag.get(),
                MobileInput::Key(key),
            ));
        }
    });
    input.set_onkeydown(Some(on_key.as_ref().unchecked_ref()));
    on_key.forget();
}

/// Mirrors the display into the page when it changed (web only; the
/// browser check of the display scale): `data-glasnost-display` holds
/// `<physical w>x<physical h> <factor> <view w>x<view h> <host scale>`.
fn publish_display(client: &Client, last: &mut String) {
    let d = client.display();
    let now = format!(
        "{}x{} {} {}x{} {}",
        d.physical.0, d.physical.1, d.factor, client.size.0, client.size.1, d.host_scale
    );
    if now == *last {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(body) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.body())
    {
        let _ = body.dataset().set("glasnostDisplay", &now);
    }
    *last = now;
}

/// Stores the benchmark's outputs: natively files in its folder, on the web
/// downloads (`save`, the web shell's) and the page's `data-glasnost-bench`
/// (`done` or `failed`) with the summary in `data-glasnost-bench-summary`
/// and the rows in `data-glasnost-bench-csv`.
fn finish_bench(b: &Bench, save: Option<super::report::SaveReport>) {
    let summary = b.summary();
    log::info!("benchmark summary:\n{summary}");
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = save;
        match b.save() {
            Ok(paths) => {
                for p in paths {
                    log::info!("benchmark: wrote {p}");
                }
            }
            Err(e) => log::error!("benchmark: {e}"),
        }
        println!("{summary}");
    }
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(save) = save {
            for (name, bytes) in b.outputs() {
                if let Err(e) = save(&name, &bytes) {
                    log::error!("benchmark: {e}");
                }
            }
        }
        if let Some(body) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.body())
        {
            let data = body.dataset();
            let _ = data.set("glasnostBenchSummary", &summary);
            let _ = data.set("glasnostBenchCsv", &b.csv());
            let state = if b.failure().is_some() {
                "failed"
            } else {
                "done"
            };
            let _ = data.set("glasnostBench", state);
        }
    }
}

/// The state the surface gave the frame's texture in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceState {
    Success,
    Suboptimal,
    Timeout,
    Occluded,
    Outdated,
    Lost,
    Validation,
}

/// What a frame does after asking the surface for its texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceStep {
    /// Draws and presents the frame.
    Draw,
    /// Draws nothing; tries again.
    Again,
    /// Draws nothing; the window is hidden.
    Hidden,
    /// Draws nothing; the surface is made anew (design: render (#100)).
    Lost,
    /// The surface failed validation: an error.
    Invalid,
}

/// The frame's step for surface state `s`, and whether the surface is
/// configured again after it (#150): a suboptimal surface still draws, and
/// is configured again once its frame is presented.
fn surface_step(s: SurfaceState) -> (SurfaceStep, bool) {
    match s {
        SurfaceState::Success => (SurfaceStep::Draw, false),
        SurfaceState::Suboptimal => (SurfaceStep::Draw, true),
        SurfaceState::Timeout => (SurfaceStep::Again, false),
        SurfaceState::Occluded => (SurfaceStep::Hidden, false),
        SurfaceState::Outdated => (SurfaceStep::Again, true),
        SurfaceState::Lost => (SurfaceStep::Lost, false),
        SurfaceState::Validation => (SurfaceStep::Invalid, false),
    }
}

/// Whether the battlefield's targets and their views are made again for a
/// view of `size`, when they are kept for a view of `kept` (`None`: none
/// are kept): only when there are none or the size changed (#130).
fn remake_targets(kept: Option<(u32, u32)>, size: (u32, u32)) -> bool {
    kept != Some(size)
}

/// The clock a frame of the window reads for its times, if any (#130):
/// the benchmark's for a frame it times, none otherwise.
fn frame_clock(timing: Option<u64>) -> Option<fn() -> f64> {
    // design: render (#130): an untimed frame reads no clock
    timing.map(|_| bench::now as fn() -> f64)
}

/// The surface size for a window of `inner` physical pixels on a device
/// whose textures are at most `max` pixels on a side.
fn surface_size(inner: (u32, u32), max: u32) -> (u32, u32) {
    (inner.0.clamp(1, max), inner.1.clamp(1, max))
}

/// The size a surface configured at `configured` is configured again at,
/// for a window of `inner` on a device of `max` (#150): the window's size
/// now, so that a resize the window had while no surface existed (or
/// before the surface noticed) is not lost.
fn reconfigured_size(_configured: (u32, u32), inner: (u32, u32), max: u32) -> (u32, u32) {
    surface_size(inner, max)
}

/// Scale one axis only when its extent actually changes, preserving
/// subpixel offsets exactly across equal extents.
fn project_axis(v: f64, from: u32, to: u32) -> f64 {
    if from == 0 || from == to {
        v
    } else {
        v * f64::from(to) / f64::from(from)
    }
}

/// A host position `p` in the window's physical pixels, as a position on
/// a surface of `surface` pixels for a window of `window` (#150): scaled
/// on each axis where the device limit made the surface smaller than the
/// window, unchanged where they agree.
fn surface_point(p: (f64, f64), window: (u32, u32), surface: (u32, u32)) -> (f64, f64) {
    (
        project_axis(p.0, window.0, surface.0),
        project_axis(p.1, window.1, surface.1),
    )
}

/// Whether a frame that came to `drawn` with `presented` frames presented
/// so far publishes `Status::Presented` (#150): the frame that presented
/// the first, not the frames after it that drew nothing.
fn publishes_presented(drawn: Drawn, presented: u64) -> bool {
    drawn == Drawn::Yes && presented == 1
}

/// The surface's format and the format the frame is drawn in, from the
/// surface's `formats` and its default `default` (#150): the batch blends
/// in gamma space, as the CPU reference does, so a non-sRGB target keeps
/// its colours exact. A surface with only sRGB formats keeps its default
/// and is drawn through a view of its non-sRGB form, so the bytes are not
/// encoded twice.
fn surface_formats(
    formats: &[wgpu::TextureFormat],
    default: wgpu::TextureFormat,
) -> (wgpu::TextureFormat, wgpu::TextureFormat) {
    match formats.iter().copied().find(|f| !f.is_srgb()) {
        Some(linear) => (linear, linear),
        None => (default, default.remove_srgb_suffix()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::client::Done;

    /// #130. design: render (#130): a frame reads the clock only when the
    /// benchmark times it.
    #[test]
    fn a_frame_reads_the_clock_only_when_timed() {
        assert!(
            frame_clock(None).is_none(),
            "an untimed frame reads no clock"
        );
        assert!(frame_clock(Some(0)).is_some());
        assert!(frame_clock(Some(7)).is_some());
    }

    /// Design #635. Drive both fallback paths through the frame that first
    /// loses the GPU. A transient retry must release the pose on recovery.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn indexed_deploy_survives_inflight_and_permanent_cpu_frames() {
        use crate::game::session::cache_and_deadline_tests::indexed_deploy_session;
        use glasnost_render::offscreen::OFFSCREEN_FORMAT;

        let g = match gpu::shared_device() {
            Ok(g) => g,
            Err(gpu::SharedGpuError::NoAdapter(_))
                if !std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1") =>
            {
                return;
            }
            Err(e) => panic!("device opens: {e}"),
        };
        let prepare = |draw: &mut GpuDraw, client: &mut Client| {
            let mut encoder = g.device.create_command_encoder(&Default::default());
            let size = (client.size.0 as u32, client.size.1 as u32);
            draw.prepare(&g.device, &g.queue, client, size, &mut encoder);
            g.queue.submit([encoder.finish()]);
        };
        const BUDGET: u64 = 32 * 1024 * 1024;
        for permanent in [false, true] {
            let (s, body) = indexed_deploy_session(0);
            assert!(!body(&s));
            let mut client = Client::new();
            client.cpu_map = false;
            client.shell.screen = Screen::Game;
            client.session = Some(s);
            client.set_window((2048, 1536), 2.0);
            let mut draw = GpuDraw::new(&g.device, OFFSCREEN_FORMAT);
            let indexed = if permanent { 0 } else { BUDGET };
            draw.set_test_atlas_budgets(Some((1024, BUDGET, indexed)));
            let complete = draw.retired_atlas_bytes().begin_retire(0, indexed);
            prepare(&mut draw, &mut client);
            let s = client.session.as_ref().unwrap();
            assert_eq!(client.cpu_map, permanent);
            assert_eq!(s.pending_gpu_recheck, !permanent);
            assert_eq!(s.render_scale(), 2);
            assert!(body(s));
            complete();
            prepare(&mut draw, &mut client);
            let s = client.session.as_ref().unwrap();
            assert_eq!(body(s), permanent);
            assert_eq!(draw.map_bound_gpu, !permanent);
            assert!(!s.pending_gpu_recheck);
            assert_eq!(draw.inflight_retry_count, 0);
        }
    }

    /// #130. design: render (#130): the battlefield's targets and their
    /// views are kept from frame to frame and made again only for a view of
    /// another size (or when none are kept).
    #[test]
    fn a_resize_remakes_the_kept_targets_and_views() {
        assert!(remake_targets(None, (640, 480)), "none kept: made");
        assert!(!remake_targets(Some((640, 480)), (640, 480)), "kept");
        assert!(remake_targets(Some((640, 480)), (800, 480)), "wider");
        assert!(remake_targets(Some((640, 480)), (640, 360)), "lower");
    }

    /// #101. design: render (#101): a failed GPU battlefield puts only its
    /// own game on the CPU; the next game tries the GPU again.
    #[test]
    fn a_failed_gpu_frame_puts_only_its_game_on_the_cpu() {
        let mut f = Fallback::default();
        let mut cpu = false;
        f.frame(&mut cpu, 1);
        assert!(!cpu);
        f.failed(&mut cpu, 1);
        assert!(cpu);
        f.frame(&mut cpu, 1);
        assert!(cpu, "the failed game stays on the CPU");
        f.frame(&mut cpu, 2);
        assert!(!cpu, "the next game tries the GPU again");
        f.frame(&mut cpu, 2);
        assert!(!cpu);
        // A client on the CPU for another reason stays there.
        let mut f = Fallback::default();
        let mut cpu = true;
        f.frame(&mut cpu, 3);
        assert!(cpu);
    }

    /// #102. design: render (#102): the battlefield renderer goes when its
    /// game is over or another game started, before a new one is built.
    #[test]
    fn a_finished_games_renderer_goes() {
        assert!(!renderer_goes(None, true, 1));
        assert!(!renderer_goes(None, false, 1));
        assert!(!renderer_goes(Some(1), true, 1));
        assert!(renderer_goes(Some(1), false, 1), "the game is over");
        assert!(renderer_goes(Some(1), true, 2), "another game started");
    }

    /// #100. design: render (#100): a lost device or surface is rebuilt
    /// before the next frame; a presented frame clears the count; rebuilt
    /// `MAX_REBUILDS` times in a row without one, the window gives up.
    #[test]
    fn a_lost_device_is_rebuilt_until_it_keeps_failing() {
        let mut r = Recovery::default();
        assert_eq!(r.before_frame(false), Lost::Draw);
        assert_eq!(r.before_frame(true), Lost::Rebuild);
        assert_eq!(r.before_frame(false), Lost::Draw);
        r.presented();
        for _ in 0..MAX_REBUILDS {
            assert_eq!(r.before_frame(true), Lost::Rebuild);
        }
        assert_eq!(r.before_frame(true), Lost::GiveUp, "no frame between");
        assert_eq!(r.before_frame(true), Lost::GiveUp);
        r.presented();
        assert_eq!(r.before_frame(true), Lost::Rebuild, "a frame came");
    }

    /// #100. design: render (#100): our own drop or destroy of a device
    /// is not a loss; any other reason is.
    #[test]
    fn our_own_destroy_is_no_loss() {
        assert!(lost_under_us(wgpu::DeviceLostReason::Unknown));
        assert!(!lost_under_us(wgpu::DeviceLostReason::Destroyed));
    }

    /// #150: a suboptimal surface is drawn and then configured again; an
    /// outdated one is configured again before the next try; the others
    /// are not.
    #[test]
    fn a_suboptimal_or_outdated_surface_is_configured_again() {
        use SurfaceState as S;
        assert_eq!(surface_step(S::Success), (SurfaceStep::Draw, false));
        assert_eq!(surface_step(S::Suboptimal), (SurfaceStep::Draw, true));
        assert_eq!(surface_step(S::Outdated), (SurfaceStep::Again, true));
        assert_eq!(surface_step(S::Timeout), (SurfaceStep::Again, false));
        assert_eq!(surface_step(S::Occluded), (SurfaceStep::Hidden, false));
        assert_eq!(surface_step(S::Lost), (SurfaceStep::Lost, false));
        assert_eq!(surface_step(S::Validation), (SurfaceStep::Invalid, false));
    }

    /// #150: the surface is configured again at the window's size now, as
    /// the device allows, not at the size it had (a resize that came
    /// before the graphics existed is not lost).
    #[test]
    fn a_surface_is_configured_again_at_the_windows_size() {
        assert_eq!(
            reconfigured_size((800, 600), (1024, 768), 8192),
            (1024, 768)
        );
        assert_eq!(reconfigured_size((800, 600), (800, 600), 8192), (800, 600));
        assert_eq!(reconfigured_size((800, 600), (5000, 0), 4096), (4096, 1));
        assert_eq!(surface_size((5000, 3000), 4096), (4096, 3000));
    }

    /// #150: on a surface the device limit made smaller than the window, a
    /// host position is scaled to the surface; otherwise it is unchanged.
    #[test]
    fn a_pointer_on_a_clamped_surface_is_scaled_to_it() {
        assert_eq!(
            surface_point((100.5, 40.0), (1920, 1080), (1920, 1080)),
            (100.5, 40.0)
        );
        assert_eq!(
            surface_point((6000.0, 1000.0), (8000, 2000), (4096, 2000)),
            (3072.0, 1000.0)
        );
        assert_eq!(
            surface_point((7999.0, 1999.0), (8000, 8000), (4096, 4096)),
            (7999.0 * 4096.0 / 8000.0, 1999.0 * 4096.0 / 8000.0)
        );
        // A window without size leaves the position alone.
        assert_eq!(surface_point((3.0, 4.0), (0, 0), (1, 1)), (3.0, 4.0));
    }

    /// #150: `Status::Presented` is published once, for the first frame
    /// presented, not again for the frames that were not drawn after it.
    #[test]
    fn presented_is_published_once() {
        assert!(!publishes_presented(Drawn::Again, 0));
        assert!(publishes_presented(Drawn::Yes, 1));
        assert!(!publishes_presented(Drawn::Again, 1));
        assert!(!publishes_presented(Drawn::Hidden, 1));
        assert!(!publishes_presented(Drawn::Yes, 2));
    }

    /// #150: the batch draws gamma-space bytes into a non-sRGB format: the
    /// surface's own when it offers one, otherwise the non-sRGB form of its
    /// sRGB format as the view the frame is drawn through.
    #[test]
    fn the_frame_is_drawn_in_a_non_srgb_format() {
        use wgpu::TextureFormat as F;
        assert_eq!(
            surface_formats(&[F::Bgra8UnormSrgb, F::Bgra8Unorm], F::Bgra8UnormSrgb),
            (F::Bgra8Unorm, F::Bgra8Unorm)
        );
        assert_eq!(
            surface_formats(&[F::Rgba8UnormSrgb], F::Rgba8UnormSrgb),
            (F::Rgba8UnormSrgb, F::Rgba8Unorm)
        );
        assert_eq!(
            surface_formats(&[], F::Rgba8Unorm),
            (F::Rgba8Unorm, F::Rgba8Unorm)
        );
    }

    fn minimal_install() -> super::super::install::Install {
        let file = glasnost_vfs::FileRef {
            archive: glasnost_vfs::ArchiveId(0),
            entry: glasnost_fmt::mix::MixEntry {
                id: 1,
                offset: 0,
                size: 0,
            },
        };
        super::super::install::Install {
            setup: glasnost_ui::setup::SetupRules {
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
                glasnost_ui::setup::MapEntry {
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

    fn test_session(speed: u8) -> Session {
        let rules = glasnost_ai::fixture::rules();
        let map = glasnost_ai::fixture::map();
        let cat = glasnost_ai::fixture::catalogue();
        let mut setup = glasnost_ai::fixture::setup(7);
        setup.houses[0].ai = false;
        let loaded = crate::mapview::load::Loaded::bare(map, rules, cat, &setup).unwrap();
        let mut s = Session::bare(loaded, "window-test".into(), None).unwrap();
        s.speed = speed;
        s
    }

    fn started_client(speed: u8) -> Client {
        let mut c = Client::new();
        c.session = Some(test_session(speed));
        c.shell.screen = Screen::Game;
        c
    }

    fn web(dpr: f64) -> WebViewport {
        WebViewport {
            dpr,
            css_size: (1280, 800),
            ..Default::default()
        }
    }

    fn with_keyboard(dpr: f64) -> WebViewport {
        WebViewport {
            top: 44.0,
            right: 12.0,
            bottom: 28.0,
            left: 16.0,
            keyboard: 240.0,
            ..web(dpr)
        }
    }

    fn insets(client: &Client) -> [i32; 5] {
        let (s, kb) = client.insets();
        [s.top, s.right, s.bottom, s.left, kb]
    }

    /// design: readable text and display scale (lead's request 2026-11-10).
    /// A viewport notification need not come with a new backing store.
    /// spec: S-0214 claims 34 and 35, S-0111 claim 20.
    #[test]
    fn a_ratio_change_at_the_same_surface_size_refits_the_view_and_pointer() {
        let physical = (2560, 1600);
        let mut client = started_client(2);
        client.cpu_map = false;
        client.set_window(physical, 2.0);
        assert_eq!(client.size, (1280, 800));
        // #150: a device-clamped surface, with both coordinates between
        // whole 2x view pixels. There is no second CursorMoved.
        let mut pointer = Viewport {
            window_size: (5120, 3200),
            ..Default::default()
        };
        pointer.moved(&mut client, (163.0, 123.0));
        assert_eq!(pointer.position(&client), Point::new(40, 30));
        pointer.sync_web(&mut client, &GameOptions::default(), web(1.0));
        assert_eq!(client.display().physical, physical);
        assert_eq!(client.size, physical);
        let at = Point::new(81, 61);
        assert_eq!(pointer.position(&client), at);
        let s = client.session.as_mut().unwrap();
        let cell = s.under(at).0;
        assert_ne!(cell, s.under(Point::new(40, 30)).0);
        assert_eq!(s.look().cursor, Some(cell));
        // spec: S-0201 claim 14 (the game's opening order block).
        while s.play.game.world.tick <= s.play.game.world.orders_blocked_through {
            s.step();
        }
        let _ = client.frame();
        stationary_click(&mut pointer, &mut client, MouseButton::Left, 0);
        let mut clicks = client.session.as_ref().unwrap().play.capture.clicks();
        assert_eq!(clicks.next().map(|c| c.cell), Some(cell));
        assert!(clicks.next().is_none());
    }

    /// A native window with a live battlefield past the opening order
    /// block (S-0201 claim 14).
    fn native_pointer_game(scale: f64) -> (Client, Viewport) {
        let mut c = started_client(2);
        c.cpu_map = false;
        c.set_window((2560, 1600), scale);
        let s = c.session.as_mut().unwrap();
        while s.play.game.world.tick <= s.play.game.world.orders_blocked_through {
            s.step();
        }
        let _ = c.frame();
        let pointer = Viewport {
            window_size: (2560, 1600),
            ..Default::default()
        };
        (c, pointer)
    }

    fn stationary_click(pointer: &mut Viewport, c: &mut Client, button: MouseButton, now: i64) {
        let options = GameOptions::default();
        for state in [ElementState::Pressed, ElementState::Released] {
            assert!(pointer.mouse_input(c, &options, button, state, Modifiers::default(), now));
            pointer.refit(c, &options);
        }
    }

    /// spec: S-0111 claim 20, S-0214 claim 35. Middle sets the cursor
    /// without clicking. A later refit must keep it over the next click.
    #[test]
    fn a_middle_click_after_touch_restores_the_stationary_cursor_across_a_scale_change() {
        let options = GameOptions::default();
        let raw = (81.0, 61.0);
        for during_touch in [false, true] {
            let (mut c, mut pointer) = native_pointer_game(2.0);
            if !during_touch {
                assert!(pointer.cursor_moved(&mut c, &options, raw, 0));
            }
            for (phase, now) in [(touch::Phase::Start, 1), (touch::Phase::Cancel, 3)] {
                pointer.record_input_source(&c, true);
                c.touch(phase, 1, Point::new(500, 300), now, Modifiers::default());
                pointer.refit(&mut c, &options);
                if during_touch && phase == touch::Phase::Start {
                    assert!(!pointer.cursor_moved(&mut c, &options, raw, 2));
                }
                assert_eq!(pointer.hover, None);
            }
            let ready = 3 + touch::MOUSE_QUIET_MS;
            assert!(!pointer.mouse_input(
                &mut c,
                &options,
                MouseButton::Back,
                ElementState::Pressed,
                Modifiers::default(),
                ready,
            ));
            assert!(pointer.touch_input);
            assert_eq!(pointer.hover, None);
            stationary_click(&mut pointer, &mut c, MouseButton::Middle, ready);
            let old = Point::new(40, 30);
            let s = c.session.as_mut().unwrap();
            assert_eq!(s.look().cursor, Some(s.under(old).0));

            c.set_window((2560, 1600), 1.0);
            pointer.refit(&mut c, &options);
            let _ = c.frame();
            let at = Point::new(81, 61);
            assert_eq!(pointer.position(&c), at);
            let s = c.session.as_mut().unwrap();
            let cursor = s.look().cursor;
            let cell = s.under(at).0;
            assert_ne!(cell, s.under(old).0);
            stationary_click(&mut pointer, &mut c, MouseButton::Left, ready + 1);
            let mut clicks = c.session.as_ref().unwrap().play.capture.clicks();
            let clicked = clicks.next().map(|click| click.cell);
            assert_eq!(clicked, Some(cell));
            assert_eq!(cursor, clicked, "mouse moved during touch: {during_touch}");
            assert!(clicks.next().is_none());
        }
    }

    /// design: touchpad scrolling. A quiet sample promoted by a left
    /// click must still route a swipe to the map after a 1x to 2x refit.
    /// spec: S-0101 claim 8, S-0411 claim 18.
    #[test]
    fn a_stationary_click_after_touch_keeps_pixel_scrolling_over_the_map() {
        let (mut c, mut pointer) = native_pointer_game(1.0);
        let options = GameOptions::default();
        for phase in [touch::Phase::Start, touch::Phase::Cancel] {
            pointer.record_input_source(&c, true);
            c.touch(phase, 1, Point::new(500, 300), 0, Modifiers::default());
        }
        assert!(!pointer.cursor_moved(&mut c, &options, (1600.0, 800.0), 1));
        assert_eq!(pointer.hover, None);
        stationary_click(
            &mut pointer,
            &mut c,
            MouseButton::Left,
            touch::MOUSE_QUIET_MS,
        );
        c.set_window((2560, 1600), 2.0);
        pointer.refit(&mut c, &options);
        let _ = c.frame();
        let at = Point::new(800, 400);
        assert_eq!(pointer.position(&c), at);
        let s = c.session.as_mut().unwrap();
        assert!(s.on_map(at));
        assert_eq!(s.look().cursor, Some(s.under(at).0));
        let before = s.centre();
        let pitch = s.strip_pitch();
        let swipe = winit::event::MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(
            0.0,
            -2.0 * f64::from(pitch),
        ));
        c.wheel_event(pointer.wheel(&c, swipe));
        let s = c.session.as_ref().unwrap();
        assert_eq!(s.centre(), (before.0, before.1 + pitch));
        assert_eq!(s.play.capture.clicks().count(), 1);
    }

    /// A native mouse button has no coordinates. A quiet move from Send
    /// to Cancel must not steer a held radar drag or send the draft later.
    #[test]
    fn a_stationary_click_after_a_radar_drag_uses_the_quiet_move() {
        use crate::game::client::idle_loop_tests::{chat_over_direct_capture, take_relay_packet};
        use ElementState::{Pressed, Released};
        use touch::Phase;

        let mut c = chat_over_direct_capture(true);
        let options = GameOptions::default();
        let mods = Modifiers::default();
        let mut pointer = Viewport::default();
        let start = c.session.as_ref().unwrap().clock_ms;
        let raw = |p: Point| (f64::from(p.x), f64::from(p.y));
        let send = c.keyboard_done_rect().unwrap().centre();
        let cancel = c.keyboard_cancel_rect().unwrap().centre();
        assert!(pointer.cursor_moved(&mut c, &options, raw(send), start));
        assert_eq!(pointer.hover, Some(send));
        let radar = Point::new(760, 80);
        assert!(c.session.as_ref().unwrap().on_radar(radar));
        pointer.record_input_source(&c, true);
        c.touch(Phase::Start, 1, radar, start, mods);
        let camera = c.probe();
        assert!(!pointer.cursor_moved(&mut c, &options, raw(cancel), start + 600));
        assert_eq!(pointer.hover, None);
        assert_eq!(c.probe(), camera);
        let button = |pointer: &mut Viewport, c: &mut Client, state, now| {
            pointer.mouse_input(c, &options, MouseButton::Left, state, mods, now)
        };
        let up = start + 650;
        let ready = up + touch::MOUSE_QUIET_MS;
        assert!(!button(&mut pointer, &mut c, Pressed, up - 1));
        c.touch(Phase::End, 1, radar, up, mods);
        assert!(!button(&mut pointer, &mut c, Released, ready - 1));
        assert!(pointer.touch_input);
        assert_eq!(c.active_text(), Some((6, "draft".into())));
        assert_eq!(take_relay_packet(), None);

        // No further CursorMoved between the quiet move and either button.
        assert!(button(&mut pointer, &mut c, Pressed, ready));
        assert!(!pointer.touch_input);
        assert!(button(&mut pointer, &mut c, Released, ready + 1));
        assert_eq!(take_relay_packet(), None);
        assert!(!c.typing_text());
        assert_eq!(pointer.position(&c), cancel);
    }

    /// spec: S-0201 claim 16. A late touch after blur leaves a live
    /// hover. A refit follows that hover, while the first button after
    /// refocus uses the latest quiet sample with its original DPR.
    #[test]
    fn a_quiet_move_during_blur_survives_a_scale_and_clamp_change() {
        use crate::game::client::idle_loop_tests::{chat_over_direct_capture, take_relay_packet};

        let mut c = chat_over_direct_capture(true);
        let options = GameOptions::default();
        let mods = Modifiers::default();
        let mut pointer = Viewport {
            window_size: (3408, 1572),
            ..Default::default()
        };
        let layout = |css_size, dpr| WebViewport {
            css_size,
            dpr,
            keyboard: 240.0,
            ..Default::default()
        };
        pointer.sync_web(&mut c, &options, layout((1704, 786), 2.0));
        let start = c.session.as_ref().unwrap().clock_ms;
        assert!(pointer.cursor_moved(&mut c, &options, (160.0, 160.0), start));
        assert_eq!(pointer.hover, Some(Point::new(40, 40)));
        c.focus(false);
        pointer.record_input_source(&c, true);
        c.touch(touch::Phase::End, 1, Point::new(10, 10), start, mods);
        assert!(!pointer.cursor_moved(&mut c, &options, (1616.0, 262.0), start + 1));
        assert!(!pointer.cursor_moved(&mut c, &options, (1464.0, 262.0), start + 2));
        pointer.refit(&mut c, &options);
        assert_eq!(pointer.hover, Some(Point::new(40, 40)));
        assert!(!pointer.touch_input);

        pointer.window_size = (852, 393);
        pointer.sync_web(&mut c, &options, layout((852, 393), 1.0));
        assert_eq!(pointer.hover, Some(Point::new(80, 80)));
        c.focus(true);
        let _ = c.frame();
        let cancel = c.keyboard_cancel_rect().unwrap().centre();
        assert_eq!(cancel, Point::new(732, 131));
        for state in [ElementState::Pressed, ElementState::Released] {
            assert!(pointer.mouse_input(
                &mut c,
                &options,
                MouseButton::Left,
                state,
                mods,
                start + touch::MOUSE_QUIET_MS,
            ));
            pointer.refit(&mut c, &options);
        }
        assert_eq!(pointer.position(&c), cancel);
        assert!(!c.typing_text());
        assert_eq!(take_relay_packet(), None);
    }

    #[test]
    fn a_fresh_move_supersedes_the_quiet_sample_before_a_click() {
        use glasnost_ui::menu::MenuHit;

        let mut c = Client::new();
        let options = GameOptions::default();
        let mods = Modifiers::default();
        let mut pointer = Viewport::default();
        pointer.record_input_source(&c, true);
        c.touch(touch::Phase::Cancel, 1, Point::new(0, 0), 0, mods);
        assert!(!pointer.cursor_moved(&mut c, &options, (0.0, 0.0), 1));
        let _ = c.frame();
        let install = c.menu_targets.rect_of(&MenuHit::Install).unwrap();
        let at = c.ui_scale().rect(install).centre();
        let raw = (f64::from(at.x), f64::from(at.y));
        let ready = touch::MOUSE_QUIET_MS;
        assert!(pointer.cursor_moved(&mut c, &options, raw, ready));
        for state in [ElementState::Pressed, ElementState::Released] {
            assert!(pointer.mouse_input(&mut c, &options, MouseButton::Left, state, mods, ready));
        }
        assert!(c.pick_install);
    }

    /// #150: changing the clamp alone moves the menu hit under a still
    /// pointer, even at the same surface size and display factor.
    #[test]
    fn a_clamp_change_refits_the_stationary_mouse_before_the_next_click() {
        use glasnost_ui::menu::MenuHit;

        let mut client = Client::new();
        client.set_window((2560, 1600), 1.0);
        let _ = client.frame();
        let rect = client.menu_targets.rect_of(&MenuHit::Install).unwrap();
        let at = client.ui_scale().rect(rect).centre();
        let mut pointer = Viewport {
            window_size: (5120, 1600),
            ..Default::default()
        };
        pointer.moved(&mut client, (f64::from(at.x), f64::from(at.y)));
        assert_eq!(pointer.hover, Some(Point::new(at.x / 2, at.y)));
        pointer.window_size = (2560, 1600);
        pointer.refit(&mut client, &GameOptions::default());
        assert_eq!(pointer.hover, Some(at));
        stationary_click(&mut pointer, &mut client, MouseButton::Left, 0);
        assert!(client.pick_install);
    }

    /// design: browser zoom can change the input ratio and CSS dimensions
    /// independently of the device-pixel box.
    #[test]
    fn a_browser_button_position_agrees_with_the_hover_after_zoom() {
        let mut client = Client::new();
        client.set_window((2560, 1600), 2.0);
        let mut pointer = Viewport {
            window_size: (2560, 1600),
            ..Default::default()
        };
        let options = GameOptions::default();
        pointer.sync_web(&mut client, &options, web(2.0));
        // Game folder is 36 logical pixels below centre, at 150% on 2x.
        pointer.moved(&mut client, (1280.0, 908.0));
        pointer.sync_web(&mut client, &options, web(1.0));
        let _ = client.frame();
        let at = Point::new(1280, 908);
        assert_eq!(pointer.hover, Some(at));
        assert_eq!(pointer.touch(&client, (640.0, 454.0)), at);
        stationary_click(&mut pointer, &mut client, MouseButton::Left, 0);
        assert!(client.pick_install);
        pointer.sync_web(
            &mut client,
            &options,
            WebViewport {
                css_size: (2560, 1600),
                ..web(1.0)
            },
        );
        assert_eq!(pointer.position(&client), Point::new(640, 454));
        assert_eq!(pointer.hover, Some(Point::new(640, 454)));
    }

    /// design: zoom and backing-store resizes arrive in either order. The
    /// still mouse must agree with a fresh event or a touch at Game folder.
    #[test]
    fn a_stationary_browser_pointer_follows_the_backing_store_in_either_order() {
        let options = GameOptions::default();
        for (width, old, new, x, hit) in [
            (1280, 2.0, 1.0, 640.0, true),
            (1280, 1.0, 2.0, 640.0, true),
            // At width 1140 the button starts at CSS x = 480. The old
            // physical x = 528 divides back to just below that edge.
            (1140, 1.1, 1.0, 480.0, true),
            (1140, 1.1, 1.0, 528.0_f64.next_down() / 1.1, false),
        ] {
            let fit = |pointer: &mut Viewport, client: &mut Client, scale: f64, dpr: f64| {
                client.settings.ui_scale = 100; // Keep the exact button edge above.
                let w = (f64::from(width) * scale).round() as u32;
                let h = (800.0 * scale).round() as u32;
                pointer.window_size = (w, h);
                client.set_window((w as i32, h as i32), dpr);
                pointer.sync_web(
                    client,
                    &options,
                    WebViewport {
                        css_size: (width, 800),
                        ..web(dpr)
                    },
                );
            };
            let event = |dpr: f64| (x * dpr, 436.0 * dpr);
            for first in [(old, new), (new, old)] {
                let mut client = Client::new();
                let mut pointer = Viewport::default();
                fit(&mut pointer, &mut client, old, old);
                pointer.moved(&mut client, event(old));

                let mut fresh_client = Client::new();
                let mut fresh = Viewport::default();
                for (scale, dpr) in [first, (new, new)] {
                    fit(&mut pointer, &mut client, scale, dpr);
                    fit(&mut fresh, &mut fresh_client, scale, dpr);
                    fresh.moved(&mut fresh_client, event(dpr));
                    let at = pointer.touch(&client, event(dpr));
                    assert_eq!(pointer.position(&client), at);
                    assert_eq!(pointer.hover, Some(at));
                    assert_eq!(pointer.hover, fresh.hover);
                }
                assert_eq!(pointer.hover, Some(Point::new(x.floor() as i32, 436)));
                for (p, c) in [(&mut pointer, &mut client), (&mut fresh, &mut fresh_client)] {
                    let _ = c.frame();
                    stationary_click(p, c, MouseButton::Left, 0);
                    assert_eq!(c.pick_install, hit);
                }
                client.pick_install = false;
                let tap = pointer.touch(&client, event(new));
                for phase in [touch::Phase::Start, touch::Phase::End] {
                    client.touch(phase, 1, tap, 100, Modifiers::default());
                }
                assert_eq!(client.pick_install, hit);
            }
        }
    }

    /// design: Game folder still starts at x = 560 when the browser
    /// changes DPR before replacing the 1300 × 800 backing store.
    #[test]
    fn fractional_zoom_hits_the_button_edge_on_the_retained_backing() {
        let layout = |dpr| WebViewport {
            css_size: (1300, 800),
            ..web(dpr)
        };
        for (x, hit) in [(560.0, true), (560.0_f64.next_down(), false)] {
            let mut client = Client::new();
            client.settings.ui_scale = 100;
            client.set_window((1300, 800), 1.0);
            let mut pointer = Viewport {
                window_size: (1300, 800),
                web: Some(layout(1.0)),
                ..Default::default()
            };
            pointer.moved(&mut client, (x, 436.0));
            pointer.sync_web(&mut client, &GameOptions::default(), layout(1.1));
            let _ = client.frame();

            let raw = (x * 1.1, 436.0 * 1.1);
            let expected = Point::new(x.floor() as i32, 436);
            for fresh in [false, true] {
                if fresh {
                    pointer.moved(&mut client, raw);
                }
                stationary_click(&mut pointer, &mut client, MouseButton::Left, 0);
                assert_eq!(std::mem::take(&mut client.pick_install), hit);
                assert_eq!(pointer.hover, Some(expected));
            }
            let tap = pointer.touch(&client, raw);
            for phase in [touch::Phase::Start, touch::Phase::End] {
                client.touch(phase, 1, tap, 100, Modifiers::default());
            }
            assert_eq!(client.pick_install, hit);
            assert_eq!(tap, expected);
        }
    }

    /// spec: S-0214 claim 34 (c), (f). Replaying a captured release after
    /// zoom preserves both an outside pixel and a genuine subpixel offset.
    #[test]
    fn a_fractional_ratio_change_preserves_the_outside_release_pixel() {
        let mut client = Client::new();
        client.set_window((1408, 880), 1.1);
        let mut pointer = Viewport {
            window_size: (1408, 880),
            web: Some(web(1.1)),
            ..Default::default()
        };
        let raw = (-63.0 * 1.1, 528.0_f64.next_up());
        pointer.moved(&mut client, raw);
        pointer.left(&mut client);
        assert_eq!(pointer.window_point(pointer.mouse), raw);
        // The backing store can change before the ratio does. Even at
        // this intermediate size the captured release stays at x = -63.
        pointer.window_size = (1280, 800);
        client.set_window((1280, 800), 1.1);
        assert_eq!(pointer.position(&client), Point::new(-63, 480));
        assert_eq!(pointer.hover, None);
        pointer.sync_web(&mut client, &GameOptions::default(), web(1.0));
        assert_eq!(pointer.position(&client), Point::new(-63, 480));
        assert_eq!(pointer.window_point(pointer.mouse).1, 480.0_f64.next_up());
        assert_eq!(pointer.hover, None);
    }

    /// The touch keyboard bar stays above the keyboard even when zoom
    /// leaves the backing store at twice the CSS size.
    #[test]
    fn a_ratio_change_refits_the_keyboard_and_its_touch_target() {
        let options = GameOptions::default();
        let mut client = Client::new();
        client.settings.ui_scale = 100;
        client.set_window((2560, 1600), 2.0);
        let mut viewport = Viewport {
            window_size: (2560, 1600),
            ..Default::default()
        };
        viewport.sync_web(&mut client, &options, with_keyboard(2.0));
        assert_eq!(insets(&client), [44, 12, 28, 16, 240]);
        client.shell.screen = Screen::Multiplayer;
        for phase in [touch::Phase::Start, touch::Phase::Cancel] {
            client.touch(phase, 1, Point::new(0, 0), 100, Modifiers::default());
        }
        client.netform.focus = Some(glasnost_ui::netmenu::NetField::Code);
        viewport.sync_web(&mut client, &options, with_keyboard(1.0));
        assert_eq!(insets(&client), [88, 24, 56, 32, 480]);
        let _ = client.frame();
        let done = client.keyboard_done_rect().unwrap();
        assert!(done.bottom() <= (800 - 240) * 2);
        let at = done.centre();
        let event = (f64::from(at.x) / 2.0, f64::from(at.y) / 2.0);
        assert_eq!(viewport.touch(&client, event), at);
    }

    /// #150: a device clamp can affect only one axis. A browser notch
    /// stays a line step (S-0411 claim 18), and swipes keep their fractions.
    #[test]
    fn a_clamp_projects_mouse_touch_wheel_and_insets_per_axis() {
        use touch::WheelDelta::{Lines, Pixels};
        use winit::event::MouseScrollDelta::{LineDelta, PixelDelta};
        let pixels = |x, y| PixelDelta(winit::dpi::PhysicalPosition::new(x, y));
        let options = GameOptions::default();
        let mut client = Client::new();
        client.set_window((1920, 1600), 1.0);
        let mut viewport = Viewport {
            window_size: (2560, 1600),
            ..Default::default()
        };
        viewport.sync_web(&mut client, &options, with_keyboard(1.0));
        assert_eq!(client.ui_scale().percent, 200);
        assert_eq!(insets(&client), [44, 9, 28, 12, 240]);
        viewport.moved(&mut client, (16.0, 44.0));
        assert_eq!(viewport.hover, Some(Point::new(24, 88)));
        assert_eq!(viewport.touch(&client, (16.0, 44.0)), Point::new(24, 88));
        assert_eq!(
            viewport.wheel(&client, pixels(3.25, -2.125)),
            Pixels(4.875, -4.25)
        );
        assert_eq!(viewport.wheel(&client, pixels(0.0, 100.0)), Lines(100.0));
        assert_eq!(
            viewport.wheel(&client, pixels(0.0, 50.0)),
            Pixels(0.0, 100.0)
        );
        assert_eq!(viewport.wheel(&client, LineDelta(0.0, -1.0)), Lines(-1.0));
        viewport.sync_web(&mut client, &options, with_keyboard(2.0));
        assert_eq!(viewport.wheel(&client, pixels(0.0, -240.0)), Lines(-240.0));
        assert_eq!(
            viewport.wheel(&client, pixels(4.0, -2.5)),
            Pixels(1.5, -1.25)
        );
    }

    /// An ordinary CSS extent times a fractional DPR can round to the
    /// backing width. Keep the pointer on its original pixel.
    #[test]
    fn rounded_backing_dimensions_preserve_fractional_dpr_input() {
        let options = GameOptions::default();
        let mut client = Client::new();
        client.set_window((1601, 1000), 1.25);
        let mut viewport = Viewport {
            window_size: (1601, 1000),
            ..Default::default()
        };
        // The ratio may be known before layout reports a CSS box.
        viewport.sync_web(
            &mut client,
            &options,
            WebViewport {
                css_size: (0, 0),
                ..web(1.25)
            },
        );
        let at = (1600.0, 999.875);
        viewport.moved(&mut client, at);
        viewport.sync_web(
            &mut client,
            &options,
            WebViewport {
                css_size: (1281, 800),
                ..web(1.25)
            },
        );
        assert_eq!(viewport.event_to_surface(&client, at), at);
        assert_eq!(viewport.touch(&client, at), Point::new(1600, 999));
        assert_eq!(viewport.hover, Some(Point::new(1600, 999)));

        // #150: CSS size, backing, DPR and a width clamp change together.
        viewport.window_size = (2600, 1800);
        client.set_window((1950, 1800), 2.0);
        viewport.sync_web(
            &mut client,
            &options,
            WebViewport {
                css_size: (1300, 900),
                ..web(2.0)
            },
        );
        let fresh = viewport.touch(&client, (2560.0, 1599.8));
        assert_eq!(fresh, Point::new(960, 799));
        assert_eq!(viewport.hover, Some(fresh));
    }

    /// design: a manual display change from the settings screen refits
    /// the mouse without another host scale notification.
    #[test]
    fn a_settings_click_refits_the_stationary_mouse() {
        use glasnost_ui::settings::{Row, SettingsHit};

        let mut client = Client::new();
        client.settings.ui_scale = 100;
        client.set_window((2560, 1600), 2.0);
        client.shell.screen = Screen::Settings;
        let mut pointer = Viewport {
            window_size: (2560, 1600),
            ..Default::default()
        };
        let options = GameOptions::default();
        pointer.sync_web(&mut client, &options, with_keyboard(2.0));
        assert_eq!(insets(&client), [44, 12, 28, 16, 240]);
        let _ = client.frame();
        let rect = client
            .settings_targets
            .rect_of(&SettingsHit::Step(Row::Display, 1))
            .unwrap();
        let p = client.ui_scale().rect(rect).centre();
        let at = Point::new(p.x * 2 + 1, p.y * 2 + 1);
        pointer.moved(&mut client, (f64::from(at.x), f64::from(at.y)));
        assert_eq!(pointer.position(&client), p);
        stationary_click(&mut pointer, &mut client, MouseButton::Left, 0);
        assert_eq!(client.settings.display_scale, 1);
        assert_eq!(pointer.position(&client), at);
        assert_eq!(pointer.hover, Some(at));
        assert_eq!(insets(&client), [88, 24, 56, 32, 480]);

        // No viewport event, and a touch leaves no live mouse hover.
        pointer.left(&mut client);
        let _ = client.frame();
        let rect = client
            .settings_targets
            .rect_of(&SettingsHit::Step(Row::Scale, 1))
            .unwrap();
        let p = client.ui_scale().rect(rect).centre();
        for phase in [touch::Phase::Start, touch::Phase::End] {
            client.touch(phase, 1, p, 100, Modifiers::default());
            pointer.refit(&mut client, &options);
        }
        assert_eq!(client.ui_scale().percent, 125);
        assert_eq!(insets(&client), [70, 19, 45, 26, 384]);
    }

    /// spec: S-0214 claims 34 (a), (c), (f) and 35. A scale change
    /// never restores a departed pointer. A captured button still gets
    /// the outside pixel, without clamping it to the edge of the view.
    #[test]
    fn a_ratio_change_after_cursor_left_keeps_only_the_release_position() {
        let mut client = started_client(2);
        client.set_window((2560, 1600), 2.0);
        let mut pointer = Viewport::default();
        pointer.moved(&mut client, (81.0, 61.0));
        pointer.left(&mut client);
        pointer.sync_web(&mut client, &GameOptions::default(), web(1.0));
        assert_eq!(client.session.as_mut().unwrap().look().cursor, None);
        pointer.moved(&mut client, (-7.0, 61.0));
        pointer.left(&mut client);
        pointer.sync_web(&mut client, &GameOptions::default(), web(2.0));
        assert_eq!(pointer.position(&client), Point::new(-4, 30));
        assert_eq!(client.session.as_mut().unwrap().look().cursor, None);
        pointer.window_size = (2560, 1600);
        pointer.refit(&mut client, &GameOptions::default());
        assert_eq!(pointer.position(&client), Point::new(-7, 61));
        assert_eq!(pointer.hover, None);
        assert_eq!(client.session.as_mut().unwrap().look().cursor, None);
    }

    /// spec: S-0214 claim 34 (a), (c), (f). Leaving ends hover even
    /// when the host only reports the last in-window pixel on release.
    #[test]
    fn a_captured_release_after_cursor_left_does_not_restore_hover() {
        let options = GameOptions::default();
        for outside in [false, true] {
            let (mut c, mut pointer) = native_pointer_game(2.0);
            pointer.moved(&mut c, (5.0, 600.0));
            let button = |pointer: &mut Viewport, c: &mut Client, state| {
                pointer.mouse_input(
                    c,
                    &options,
                    MouseButton::Left,
                    state,
                    Modifiers::default(),
                    0,
                )
            };
            assert!(button(&mut pointer, &mut c, ElementState::Pressed));
            if outside {
                pointer.moved(&mut c, (-7.0, 600.0));
            }
            pointer.left(&mut c);
            assert!(button(&mut pointer, &mut c, ElementState::Released));
            pointer.refit(&mut c, &options);
            assert_eq!(pointer.hover, None);
            let s = c.session.as_mut().unwrap();
            assert_eq!(s.look().cursor, None);
            let inside = s.under(Point::new(2, 300)).0;
            let mut clicks = s.play.capture.clicks();
            let click = clicks.next().unwrap();
            if outside {
                assert_eq!(pointer.mouse.raw, (-7.0, 600.0));
                assert_eq!((click.cell.x, click.cell.y), (0, 0));
            } else {
                assert_eq!(click.cell, inside);
            }
            assert!(clicks.next().is_none());
        }
    }

    /// design: non-game screens follow the same hover retirement on a captured
    /// release after `CursorLeft` and the same stationary press tracking when
    /// unfocused (S-0201 claims 9 and 16; S-0214 claim 34).
    #[test]
    fn non_game_screens_retire_captured_release_and_track_unfocused_press() {
        use glasnost_ui::settings::{Row, SettingsHit};

        let options = GameOptions::default();
        let mut c = Client::new();
        c.set_window((2560, 1600), 2.0);
        c.shell.screen = Screen::Settings;
        c.focus(true);
        let mut pointer = Viewport {
            window_size: (2560, 1600),
            ..Default::default()
        };
        let baseline = c.frame().0;
        let back_rect = c.settings_targets.rect_of(&SettingsHit::Back).unwrap();
        let back_p = c.ui_scale().rect(back_rect).centre();
        let back_at = Point::new(back_p.x * 2 + 1, back_p.y * 2 + 1);
        pointer.moved(&mut c, (f64::from(back_at.x), f64::from(back_at.y)));
        assert_ne!(c.frame().0, baseline);
        assert!(pointer.mouse_input(
            &mut c,
            &options,
            MouseButton::Right,
            ElementState::Pressed,
            Modifiers::default(),
            0,
        ));
        pointer.left(&mut c);
        assert!(pointer.mouse_input(
            &mut c,
            &options,
            MouseButton::Right,
            ElementState::Released,
            Modifiers::default(),
            10,
        ));
        assert_eq!(pointer.hover, None);
        assert_eq!(c.frame().0, baseline);

        // Unfocused non-game press after touch clears hover still restores
        // hover tracking so a settings display-scale change refits the pointer.
        let rect = c
            .settings_targets
            .rect_of(&SettingsHit::Step(Row::Display, 1))
            .unwrap();
        let p = c.ui_scale().rect(rect).centre();
        let at = Point::new(p.x * 2 + 1, p.y * 2 + 1);
        c.focus(false);
        pointer.moved(&mut c, (f64::from(at.x), f64::from(at.y)));
        pointer.record_input_source(&c, true);
        assert_eq!(pointer.hover, None);
        stationary_click(&mut pointer, &mut c, MouseButton::Left, 600);
        assert_eq!(c.settings.display_scale, 1);
        assert_eq!(pointer.position(&c), at);
        assert_eq!(pointer.hover, Some(at));
    }

    /// design: the benchmark keeps its scripted 1:1 view and clock.
    #[test]
    fn a_ratio_change_does_not_move_the_benchmark_pointer() {
        let physical = (2560, 1600);
        let mut client = started_client(2);
        client.resize(physical);
        let mut pointer = Viewport::default();
        pointer.moved(&mut client, (81.0, 61.0));
        client.sync_clock(1234);
        let options = GameOptions {
            bench: Some(Default::default()),
            ..Default::default()
        };
        pointer.sync_web(&mut client, &options, web(2.0));
        assert_eq!(client.display().factor, 1);
        assert_eq!(client.size, physical);
        assert_eq!(pointer.position(&client), Point::new(81, 61));
        assert_eq!(client.session.as_ref().unwrap().clock_ms, 1234);
    }

    fn game_loaded() -> Done {
        Done::Started(
            glasnost_vfs::Vfs::default(),
            Box::new(Ok(test_session(2))),
            Default::default(),
        )
    }

    /// design: benchmark (#112). The scripted 60 Hz clock owns the frames
    /// that tick, even across a focus loss (S-0201 claims 2 to 4).
    #[test]
    fn host_events_leave_paced_benchmark_ticks_unchanged() {
        let run = |interrupt: bool| {
            let opts = bench::BenchOptions {
                map: 0,
                late: 0,
                speed: Some(2),
                ..Default::default()
            };
            let options = GameOptions {
                bench: Some(opts.clone()),
                ..Default::default()
            };
            let mut bench = Bench::new(opts, "native-window");
            let mut c = Client::new();
            c.done(Done::Prepared(
                glasnost_vfs::Vfs::default(),
                Ok(Box::new(minimal_install())),
            ));
            bench.before_frame(&mut c);
            assert!(c.job.take().is_some());
            options.sync_event_clock(&mut c, 5_000);
            c.done(game_loaded());
            assert_eq!(c.session.as_ref().unwrap().clock_ms, 0);
            bench.before_frame(&mut c); // Loading
            bench.before_frame(&mut c); // Forward
            assert!(bench.running());

            let mut frames = Vec::new();
            for frame in 0..6 {
                let before = c.session.as_ref().unwrap().play.game.world.tick;
                bench.before_frame(&mut c);
                let tick = c.session.as_ref().unwrap().play.game.world.tick;
                frames.push((tick != before, tick));
                bench.after_frame(&c, FrameEnd::default(), true);
                if interrupt && frame == 0 {
                    options.focus_client(&mut c, false, 6_000);
                    options.sync_event_clock(&mut c, 7_000);
                    c.pointer_moved(Point::new(90, 90));
                    options.focus_client(&mut c, true, 8_000);
                    assert_eq!(c.session.as_ref().unwrap().clock_ms, 0);
                }
            }
            frames
        };
        let uninterrupted = run(false);
        assert!(uninterrupted[0].0 && !uninterrupted[1].0 && uninterrupted[2].0);
        assert_eq!(run(true), uninterrupted);
    }

    /// spec: S-0414 claim 23, S-0201 claims 8, 9 and 18, S-0213 claim 23.
    /// Focus returns and Escape opens Options before the OS delivers a redraw.
    #[test]
    fn escape_before_the_first_redraw_counts_the_unfocused_interval() {
        let options = GameOptions::default();
        let mut c = started_client(4);
        c.update(1_000);
        let _ = c.frame();
        let tick = c.session.as_ref().unwrap().play.world().tick;
        options.focus_client(&mut c, false, 1_000);
        assert_eq!(c.next_wake_ms(1_000), None);

        options.focus_client(&mut c, true, 61_000);
        options.sync_event_clock(&mut c, 61_000);
        c.key(Key::Escape, true);
        c.update(61_500);
        let s = c.session.as_ref().unwrap();
        assert!(s.paused);
        assert_eq!(s.play.world().tick, tick);
        assert_eq!(s.play.clock_units, 3_750);
    }

    /// spec: S-0414 claim 23 and Formulas, S-0201 claim 18, S-0213 claim 23.
    /// The one millisecond after Resume crosses a 16 ms clock boundary.
    #[test]
    fn resume_starts_the_clock_before_the_next_redraw() {
        use glasnost_ui::hud::PauseHit;

        let options = GameOptions::default();
        for pause_again in [false, true] {
            let mut c = started_client(4);
            c.update(1_000);
            c.key(Key::Escape, true);
            c.key(Key::Escape, false);
            c.update(2_000);
            let _ = c.frame();
            let targets = c.session.as_ref().unwrap().pause_targets();
            let p = c
                .ui_scale()
                .rect(targets.rect_of(&PauseHit::Resume).unwrap())
                .centre();
            options.sync_event_clock(&mut c, 63_800);
            c.pointer_down(Button::Left, p);
            options.sync_event_clock(&mut c, 63_999);
            c.pointer_up(Button::Left, p, Modifiers::default());
            assert!(!c.session.as_ref().unwrap().paused);
            if pause_again {
                options.sync_event_clock(&mut c, 64_000);
                c.key(Key::Escape, true);
            }
            c.update(if pause_again { 65_000 } else { 64_000 });
            let s = c.session.as_ref().unwrap();
            assert_eq!(s.paused, pause_again);
            assert_eq!(s.play.clock_units, 1);
        }
    }

    /// spec: S-0201 claim 18, S-0414 claim 23. Network play counts
    /// the whole interval even with Options open and the window unfocused.
    #[test]
    fn network_clock_runs_through_options_and_focus_events() {
        let options = GameOptions::default();
        let mut c = super::super::client::idle_loop_tests::network_game();
        c.update(1_000);
        options.sync_event_clock(&mut c, 1_016);
        c.key(Key::Escape, true);
        assert!(c.session.as_ref().unwrap().paused);
        options.focus_client(&mut c, false, 1_080);
        options.focus_client(&mut c, true, 1_144);
        c.update(1_160);
        assert_eq!(c.session.as_ref().unwrap().play.clock_units, 10);
    }

    /// spec: S-0111 claim 20, S-0214 claim 35 (e), S-0201 claim 14.
    /// A long load must not spend the restored pointer's one choice while
    /// the first frame still has the opening order block.
    #[test]
    fn game_completion_starts_a_fresh_wait_for_the_stationary_pointer() {
        use crate::game::name_tip::WAIT_MS;

        let mut c = Client::new();
        let point = Point::new(200, 200);
        c.pointer_moved(point);
        let loaded = 2 * WAIT_MS;
        GameOptions::default().sync_event_clock(&mut c, loaded);
        c.done(game_loaded());
        c.update(loaded);
        let _ = c.frame();
        let s = c.session.as_ref().unwrap();
        assert!(s.map_rect().contains(point));
        assert!(s.play.game.world.tick <= s.play.game.world.orders_blocked_through);
        assert_eq!(s.next_visual_deadline_ms(loaded), Some(loaded + WAIT_MS));
    }

    /// spec: S-0201 claims 9 and 16, S-0214 claim 34. Late contacts,
    /// mouse buttons and keys cannot change the active input device.
    #[test]
    fn delayed_input_keeps_the_last_active_device_and_mouse_hover() {
        let mut c = started_client(2);
        let mut pointer = Viewport::default();
        pointer.moved(&mut c, (40.0, 60.0));
        c.focus(false);
        pointer.record_input_source(&c, true);
        assert_eq!(pointer.hover, Some(Point::new(40, 60)));
        assert!(!pointer.touch_input);
        c.focus(true);
        pointer.record_input_source(&c, true);
        assert_eq!(pointer.hover, None);
        assert!(pointer.touch_input);
        c.focus(false);
        stationary_click(&mut pointer, &mut c, MouseButton::Middle, 0);
        assert_eq!(pointer.hover, None);
        assert!(pointer.touch_input);
        c.focus(true);
        pointer.record_input_source(&c, false);
        assert!(!pointer.touch_input);
    }

    /// spec: S-0201 claim 16. A late input or redraw must not pull the
    /// browser's focus back to an open game chat after a real blur.
    #[test]
    fn a_blurred_game_chat_is_not_a_mobile_focus_target() {
        let mut c = super::super::client::idle_loop_tests::network_game();
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        c.set_mobile_text("draft");
        let draft = c.active_text().unwrap();
        assert_eq!(draft.1, "draft");
        assert!(!needs_mobile_text_sync(&c, false, 0));
        assert!(needs_mobile_text_sync(&c, true, 0));
        assert!(needs_mobile_text_sync(&c, false, draft.0));
        c.focus(false);
        assert!(!needs_mobile_text_sync(&c, true, 0));
        assert!(!needs_mobile_text_sync(&c, false, draft.0));
        c.focus(true);
        assert!(needs_mobile_text_sync(&c, true, 0));
        assert_eq!(c.active_text(), Some(draft));
    }

    /// nocite: the mobile IME owns candidate selection and editing keys.
    #[test]
    fn mobile_composition_keeps_keys_until_the_candidate_is_committed() {
        let mut field = MobileValue::default();
        for key in ["Enter", "Escape", "Backspace"] {
            assert_eq!(field.key(key, true, || true), None);
            field.composing = true;
            assert_eq!(field.key(key, false, || true), None);
            assert_eq!(field.key(key, true, || true), None);
            assert!(field.input("Jin", true));
        }
        assert_eq!(field.key("Enter", false, || false), Some(Key::Enter));
        assert_eq!(field.key("Escape", false, || false), Some(Key::Escape));
        assert_eq!(field.key("Backspace", false, || false), None);
        assert_eq!(field.key("Backspace", false, || true), Some(Key::Backspace));
    }

    /// nocite: the browser can queue a compositionend or another key
    /// before a previous Enter has moved focus in the client.
    #[test]
    fn mobile_queued_name_edits_cannot_change_relay() {
        use glasnost_ui::netmenu::NetField;
        let mut c = Client::new();
        c.shell.screen = Screen::Multiplayer;
        c.netform.focus = Some(NetField::Name);
        let (name, _) = c.active_text().unwrap();
        let relay = c.netform.relay.clone();
        assert!(MobileInput::Text("Jin".into()).apply(&mut c, name));
        assert!(MobileInput::Key(Key::Enter).apply(&mut c, name));
        assert_eq!(c.netform.focus, Some(NetField::Relay));
        assert_eq!(c.netform.name, "Jin");
        assert!(!MobileInput::Text("Jin".into()).apply(&mut c, name));
        assert!(!MobileInput::Key(Key::Escape).apply(&mut c, name));
        assert!(!MobileInput::Text("probe".into()).apply(&mut c, 0));
        assert_eq!(c.netform.relay, relay);
        assert_eq!(c.netform.focus, Some(NetField::Relay));
    }

    /// nocite: mobile text bridge. The last composing input has already
    /// reached the canvas before an unchanged compositionend arrives.
    #[test]
    fn composition_end_writes_filtered_text_back_after_an_idle_frame() {
        let mut c = Client::new();
        c.shell.screen = Screen::Multiplayer;
        c.netform.focus = Some(glasnost_ui::netmenu::NetField::Name);
        let mut field = MobileValue {
            composing: true,
            ..Default::default()
        };
        let mut dom = String::from("AB\tCD");
        let (tag, _) = c.active_text().unwrap();
        assert!(field.input(&dom, false));
        assert!(MobileInput::Text(dom.clone()).apply(&mut c, tag));
        let _ = c.frame();
        let (_, text) = c.active_text().unwrap();
        assert_eq!(text, "ABCD");
        assert!(!field.write_back(&text, false));
        assert!(!field.input(&dom, false));
        assert!(field.input(&dom, true));
        assert!(MobileInput::Text(dom.clone()).apply(&mut c, tag));
        let (_, text) = c.active_text().unwrap();
        if field.write_back(&text, false) {
            dom.clone_from(&text);
        }
        assert_eq!(dom, "ABCD");
        assert_eq!(text, dom);
        assert!(!field.input(&dom, false));
    }

    /// spec: S-0201 claims 2 to 4. A timer wake followed by a slightly
    /// late redraw preserves the next slow skirmish tick's phase.
    #[test]
    fn a_timer_redraw_keeps_the_next_tick_on_schedule() {
        let mut c = started_client(2);
        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        let state = WaitState {
            redraw_requested: false,
            can_draw: true,
            force_frames: false,
        };
        let period = crate::mapview::live::period_ms(2);
        c.update(0);
        let _ = c.frame();
        for (now, at) in [(0, period), (period + 1, 2 * period)] {
            let wait = about_to_wait_step(&mut hidden, &mut pump, &mut c, state, now, |_| false);
            assert!(!wait.request_redraw);
            assert_eq!(wait.wait_ms, Some((at - now) as u64));
            let step = about_to_wait_step(&mut hidden, &mut pump, &mut c, state, at, |_| false);
            assert!(step.request_redraw);
            c.update(at + 1);
            let _ = c.frame();
            assert_eq!(c.next_wake_ms(at + 1), Some((period - 1) as u64));
        }
    }

    /// spec: S-0201 claims 2 to 4. A slow render already used up the
    /// period before the first opportunity to wait. No tick is owed at 64.
    #[test]
    fn a_slow_first_render_does_not_count_as_a_timer_wait() {
        let mut c = started_client(2);
        c.update(0);
        let _ = c.frame();
        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        let state = WaitState {
            redraw_requested: false,
            can_draw: true,
            force_frames: false,
        };
        let step = about_to_wait_step(&mut hidden, &mut pump, &mut c, state, 60, |_| false);
        assert!(step.request_redraw);
        c.update(61);
        let _ = c.frame();
        assert_eq!(c.session.as_ref().unwrap().play.world().tick, 2);
        let wait = about_to_wait_step(&mut hidden, &mut pump, &mut c, state, 64, |_| false);
        assert!(!wait.request_redraw);
        assert_eq!(wait.wait_ms, Some(93 - 64));
    }

    /// spec: S-0201 claims 2 to 4, 8 and 9. A mouse move requests a
    /// frame just before the deadline. The original wait survives until
    /// delivery unless the game has stopped or the window has hidden.
    #[test]
    fn a_pending_input_redraw_preserves_only_a_live_tick_wait() {
        for stop in ["none", "paused", "unfocused", "hidden"] {
            let mut c = started_client(2);
            c.update(0);
            let _ = c.frame();
            let mut hidden = Hidden::default();
            let mut pump = Pump::default();
            let mut state = WaitState {
                redraw_requested: false,
                can_draw: true,
                force_frames: false,
            };
            let wait = about_to_wait_step(&mut hidden, &mut pump, &mut c, state, 0, |_| false);
            assert_eq!(wait.wait_ms, Some(32));
            c.sync_clock(31);
            c.pointer_moved(Point::new(200, 200));
            state.redraw_requested = true;
            match stop {
                "paused" => c.session.as_mut().unwrap().paused = true,
                "unfocused" => c.focus(false),
                "hidden" => assert!(!hidden.after(Drawn::Hidden, 31)),
                _ => {}
            }
            for now in [31, 32] {
                let step =
                    about_to_wait_step(&mut hidden, &mut pump, &mut c, state, now, |_| false);
                assert!(!step.request_redraw);
            }
            c.session.as_mut().unwrap().paused = false;
            c.focus(true);
            hidden.wake();
            c.update(33);
            let _ = c.frame();
            assert_eq!(c.session.as_ref().unwrap().play.world().tick, 2);
            assert_eq!(
                c.next_wake_ms(33),
                Some(if stop == "none" { 31 } else { 32 }),
                "{stop}"
            );
        }
    }

    /// nocite: window scheduling. Count the redraw requests that the
    /// previous continuous loop would have issued at each presentation.
    #[test]
    fn idle_presentations_do_not_request_more_frames() {
        let mut menu = Client::new();
        let mut paused = started_client(4);
        paused.session.as_mut().unwrap().paused = true;
        let mut unfocused = started_client(4);
        unfocused.focused = false;
        for (label, client) in [
            ("menu", &mut menu),
            ("paused", &mut paused),
            ("unfocused", &mut unfocused),
        ] {
            let mut hidden = Hidden::default();
            let mut pump = Pump::default();
            let state = WaitState {
                redraw_requested: false,
                can_draw: true,
                force_frames: false,
            };
            client.update(1000);
            let _ = client.frame();
            pump.frame(1000, Drawn::Yes);
            let mut requests = 0;
            for i in 1..=120 {
                let now = 1000 + i * 1000 / 60;
                let step =
                    about_to_wait_step(&mut hidden, &mut pump, client, state, now, |_| false);
                requests += usize::from(step.request_redraw);
                assert_eq!(step.wait_ms, None, "{label}");
            }
            assert_eq!(requests, 0, "{label}");
        }
    }

    // design: render (#100). A silent, shown menu has no timer which
    // could notice asynchronous device loss on its own.
    #[test]
    fn idle_device_loss_wakes_recovery_once() {
        use wgpu::DeviceLostReason::{Destroyed, Unknown};
        let mut menu = Client::new();
        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        let mut recovery = Recovery::default();
        let mut present = |now| {
            menu.update(now);
            let _ = menu.frame();
            pump.frame(now, Drawn::Yes);
            let state = WaitState {
                redraw_requested: false,
                can_draw: true,
                force_frames: false,
            };
            let step = about_to_wait_step(&mut hidden, &mut pump, &mut menu, state, now, |_| false);
            assert!(!step.request_redraw);
            assert_eq!(step.wait_ms, None);
        };
        present(0);
        let lost = AtomicBool::new(false);
        let mut requests = 0;
        for reason in [Unknown, Unknown] {
            report_device_loss(&lost, reason, "", || {
                assert!(lost.load(Ordering::Acquire));
                requests += 1;
            });
        }
        assert_eq!(requests, 1);
        assert_eq!(
            recovery.before_frame(lost.load(Ordering::Acquire)),
            Lost::Rebuild
        );
        let replacement = AtomicBool::new(false);
        assert_eq!(
            recovery.before_frame(replacement.load(Ordering::Acquire)),
            Lost::Draw
        );
        present(1);
        recovery.presented();
        assert_eq!(recovery, Recovery::default());
        report_device_loss(&replacement, Destroyed, "", || panic!("intentional drop"));
        assert!(!replacement.load(Ordering::Acquire));
    }

    /// spec: S-0701 claim 30 and S-0703 claim 12 (music keeps running
    /// without drawing, even when the OS withholds a requested redraw).
    #[test]
    fn an_outstanding_redraw_does_not_suspend_menu_music() {
        let mut client = Client::new();
        client.audio = Some(super::super::client::idle_loop_tests::menu_music_audio());
        client.update(1000);
        let _ = client.frame();
        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        let state = WaitState {
            redraw_requested: true,
            can_draw: true,
            force_frames: false,
        };
        for now in [1000, 1020, 1040] {
            let step =
                about_to_wait_step(&mut hidden, &mut pump, &mut client, state, now, |_| false);
            assert!(!step.request_redraw);
            assert_eq!(step.wait_ms, Some(20));
            assert!(!client.background_due(now));
        }
    }

    thread_local! {
        static PUMP_RECV_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    struct CountingLink;

    impl super::super::link::Link for CountingLink {
        fn send(&mut self, _bytes: Vec<u8>) {}

        fn recv(&mut self) -> Option<Vec<u8>> {
            PUMP_RECV_CALLS.with(|n| n.set(n.get() + 1));
            None
        }

        fn state(&self) -> super::super::link::LinkState {
            super::super::link::LinkState::Open
        }

        fn close(&mut self) {}
    }

    fn connect_counting(_url: &str) -> Box<dyn super::super::link::Link> {
        Box::new(CountingLink)
    }

    /// spec: S-0201 claims 15 and 16 (network lockstep and relay servicing
    /// continue even when a covered Wayland window or background browser tab
    /// withholds a requested `RedrawRequested`).
    /// nocite: our own network pump and event-loop scheduling.
    #[test]
    fn withheld_redraw_still_pumps_network_and_never_sleeps_forever() {
        check_withheld_redraw(false);
        check_withheld_redraw(true);
    }

    fn counting_client() -> Client {
        PUMP_RECV_CALLS.with(|n| n.set(0));
        let mut client = Client::new();
        client.direct = None;
        client.connect = Some(connect_counting);
        client.done(super::super::client::Done::Prepared(
            glasnost_vfs::Vfs::default(),
            Ok(Box::new(minimal_install())),
        ));
        client.shell.screen = Screen::Multiplayer;
        let _ = client.frame();
        let host = client
            .net_targets
            .rect_of(&glasnost_ui::netmenu::NetHit::Host)
            .expect("host button");
        let p = host.centre();
        client.pointer_down(Button::Left, p);
        client.pointer_up(Button::Left, p, Modifiers::default());
        assert!(client.networked());
        client
    }

    /// spec: S-0201 claims 15 and 16, S-0703 claim 12. A redraw that first
    /// becomes due at the audio deadline must not postpone that feed.
    #[test]
    fn a_new_redraw_and_an_audio_feed_can_share_a_wake() {
        let mut client = counting_client();
        let (audio, samples) = super::super::client::idle_loop_tests::recorded_intro();
        client.audio = Some(audio);
        client.update(0);
        let _ = client.frame();
        let mut pump = Pump::default();
        pump.frame(0, Drawn::Yes);
        client.pending_typing_scroll = true;
        let state = WaitState {
            redraw_requested: false,
            can_draw: true,
            force_frames: false,
        };
        let step = about_to_wait_step(
            &mut Hidden::default(),
            &mut pump,
            &mut client,
            state,
            20,
            |_| false,
        );
        assert!(step.request_redraw);
        assert_eq!(step.wait_ms, Some(20));
        assert_eq!(samples.borrow().len(), 2 * 400 * 2);
    }

    /// spec: S-0201 claims 15 to 17, S-0701 claim 30, S-0703 claim 12.
    /// A withheld network redraw feeds the output on its own schedule,
    /// including when a slow lockstep tick is farther away than the feed.
    #[test]
    fn withheld_network_redraw_feeds_audio_before_and_after_the_stale_frame() {
        use super::super::{client::idle_loop_tests, pump::STALE_MS};

        for force_frames in [false, true] {
            for game in [false, true] {
                let mut client = if game {
                    idle_loop_tests::network_game()
                } else {
                    counting_client()
                };
                let samples = if game {
                    idle_loop_tests::recorded_loop(&mut client).1
                } else {
                    let (audio, samples) = idle_loop_tests::recorded_intro();
                    client.audio = Some(audio);
                    samples
                };
                client.update(0);
                let _ = client.frame();
                assert!(client.networked());
                assert!(samples.borrow().iter().any(|&v| v != 0));
                PUMP_RECV_CALLS.with(|n| n.set(0));
                let mut hidden = Hidden::default();
                let mut pump = Pump::default();
                pump.frame(0, Drawn::Yes);
                let mut state = WaitState {
                    redraw_requested: !force_frames,
                    can_draw: true,
                    force_frames,
                };
                for now in (0..=STALE_MS + 40).step_by(20) {
                    let step =
                        about_to_wait_step(&mut hidden, &mut pump, &mut client, state, now, |_| {
                            false
                        });
                    assert_eq!(step.request_redraw, force_frames && now == 0);
                    state.redraw_requested = true;
                    assert_eq!(step.wait_ms, Some(20));
                    // Exactly one 400-frame stereo block per feed, including
                    // the feed already made by update_unseen at STALE_MS.
                    assert_eq!(samples.borrow().len(), (now as usize / 20 + 1) * 400 * 2);
                    if let Some(s) = &client.session {
                        assert_eq!(s.play.world().tick, if now < STALE_MS { 1 } else { 2 });
                    } else {
                        assert_eq!(PUMP_RECV_CALLS.with(|n| n.get()) > 0, now >= STALE_MS);
                    }
                }
            }
        }
    }

    fn check_withheld_redraw(force_frames: bool) {
        let mut client = counting_client();

        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        pump.frame(0, Drawn::Yes);
        let state = WaitState {
            redraw_requested: true,
            can_draw: true,
            force_frames,
        };
        let idle = WaitState {
            redraw_requested: false,
            ..state
        };
        if force_frames {
            let first = about_to_wait_step(&mut hidden, &mut pump, &mut client, idle, 0, |_| false);
            assert!(first.request_redraw);
            assert_eq!(first.wait_ms, Some(super::super::pump::STALE_MS as u64));
        }
        let mut jobs = 0usize;

        // While frames are still fresh (< STALE_MS), do not duplicate updates,
        // but still schedule a wake at STALE_MS instead of ControlFlow::Wait.
        let s1 = about_to_wait_step(&mut hidden, &mut pump, &mut client, state, 50, |_| {
            jobs += 1;
            false
        });
        assert_eq!(PUMP_RECV_CALLS.with(|n| n.get()), 0);
        assert_eq!(jobs, 0);
        assert_eq!(s1.wait_ms, Some((super::super::pump::STALE_MS - 50) as u64));
        assert!(!s1.exit);

        let s2 = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut client,
            state,
            super::super::pump::STALE_MS - 1,
            |_| {
                jobs += 1;
                false
            },
        );
        assert_eq!(PUMP_RECV_CALLS.with(|n| n.get()), 0);
        assert_eq!(s2.wait_ms, Some(1));

        // RedrawRequested withheld past STALE_MS: pump runs update_unseen and
        // dispatches jobs, and keeps returning a bounded wait duration.
        let s3 = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut client,
            state,
            super::super::pump::STALE_MS,
            |_| {
                jobs += 1;
                false
            },
        );
        assert_eq!(PUMP_RECV_CALLS.with(|n| n.get()), 1);
        assert_eq!(jobs, 1);
        assert!(s3.wait_ms.is_some());
        assert!(!s3.exit);

        let s4 = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut client,
            state,
            super::super::pump::STALE_MS + 50,
            |_| {
                jobs += 1;
                false
            },
        );
        assert_eq!(PUMP_RECV_CALLS.with(|n| n.get()), 2);
        assert_eq!(jobs, 2);
        assert!(s4.wait_ms.is_some());

        // A hidden probe is due only at RETRY_MS (#99). It must keep the
        // link alive even under --frames, without counting as drawn (#499).
        let hidden_at = super::super::pump::STALE_MS + 100;
        pump.frame(hidden_at, Drawn::Hidden);
        assert!(!hidden.after(Drawn::Hidden, hidden_at));
        let waiting =
            about_to_wait_step(&mut hidden, &mut pump, &mut client, idle, hidden_at, |_| {
                false
            });
        assert!(!waiting.request_redraw);
        assert!(waiting.wait_ms.unwrap() <= crate::redraw::RETRY_MS as u64);
        let before = PUMP_RECV_CALLS.with(|n| n.get());
        let retry = hidden_at + crate::redraw::RETRY_MS;
        let probe = about_to_wait_step(&mut hidden, &mut pump, &mut client, idle, retry, |_| false);
        assert!(probe.request_redraw);
        assert!(probe.wait_ms.unwrap() <= crate::redraw::RETRY_MS as u64);
        assert!(PUMP_RECV_CALLS.with(|n| n.get()) > before);

        // Quit requested during withheld pumping exits the loop.
        client.quit = true;
        let s5 = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut client,
            state,
            retry + 50,
            |_| false,
        );
        assert!(s5.exit);
    }

    /// design: render (#99): while hidden, the window waits `RETRY_MS` between
    /// probes and never consults visual deadlines (which may be overdue or 0 ms
    /// on an active game); showing the window restores normal visual wakeups.
    #[test]
    fn hidden_window_excludes_visual_deadlines_and_obeys_retry_ms() {
        // Active fast-speed skirmish (needs_redraw() == true -> next_wake_ms == Some(0)).
        let mut client = started_client(1);
        client.update(1_000);
        let _ = client.frame();
        assert!(client.needs_redraw());
        assert_eq!(client.next_wake_ms(1_000), Some(0));
        assert_eq!(client.next_background_wake_ms(1_000), None);

        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        assert!(!hidden.after(Drawn::Hidden, 1_000));
        let idle = WaitState {
            redraw_requested: false,
            can_draw: true,
            force_frames: false,
        };

        let s1 = about_to_wait_step(&mut hidden, &mut pump, &mut client, idle, 1_000, |_| false);
        assert!(!s1.request_redraw);
        assert_eq!(s1.wait_ms, Some(crate::redraw::RETRY_MS as u64));

        // Even with an overdue visual deadline at 1_040 ms, wait obeys RETRY_MS (60 ms left, not 1 ms).
        let s2 = about_to_wait_step(&mut hidden, &mut pump, &mut client, idle, 1_040, |_| false);
        assert!(!s2.request_redraw);
        assert_eq!(s2.wait_ms, Some((crate::redraw::RETRY_MS - 40) as u64));

        // Also check slow-speed skirmish with an overdue tick deadline while hidden.
        let mut slow = started_client(4); // 64 ms period
        slow.update(1_000);
        let _ = slow.frame();
        assert_eq!(slow.next_wake_ms(1_090), Some(0));
        assert_eq!(slow.next_background_wake_ms(1_090), None);
        let s3 = about_to_wait_step(&mut hidden, &mut pump, &mut slow, idle, 1_090, |_| false);
        assert!(!s3.request_redraw);
        assert_eq!(s3.wait_ms, Some((crate::redraw::RETRY_MS - 90) as u64));

        // Once RETRY_MS elapses, a single probe redraw is requested and the retry timer resets.
        let s4 = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut slow,
            idle,
            1_000 + crate::redraw::RETRY_MS,
            |_| false,
        );
        assert!(s4.request_redraw);
        assert_eq!(s4.wait_ms, Some(crate::redraw::RETRY_MS as u64));

        // Once shown again, full visual wakeups resume immediately.
        assert!(hidden.wake());
        let s5 = about_to_wait_step(&mut hidden, &mut pump, &mut slow, idle, 1_110, |_| false);
        assert!(s5.request_redraw);
        assert_eq!(s5.wait_ms, None);
    }

    /// nocite: our own native loader dispatch; synchronous `work(job)` failure
    /// clears `busy` and updates `status` inline without posting a worker
    /// event, so the window must request a redraw to dismiss the working veil.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn synchronous_native_job_failure_requests_redraw() {
        struct LocalOnlySource;
        impl glasnost_vfs::ByteSource for LocalOnlySource {
            fn len(&self) -> u64 {
                0
            }

            fn read_at(&self, _offset: u64, _len: usize) -> glasnost_vfs::ReadFuture<'_> {
                Box::pin(std::future::ready(Ok(Vec::new())))
            }
        }

        let mut loader = Loader::new(|_| {});
        let mut client = Client::new();
        assert!(!dispatch_native_job(&mut loader, &mut client));

        client.mount(vec![glasnost_vfs::PickedFile {
            path: "local.mix".into(),
            source: std::rc::Rc::new(LocalOnlySource),
        }]);
        assert!(client.busy());
        assert!(client.job.is_some());

        // Dispatch fails synchronously inside Loader::dispatch -> must report mutation.
        assert!(dispatch_native_job(&mut loader, &mut client));
        assert!(!client.busy());
        assert!(client.job.is_none());
        assert!(client.status.contains("cannot be read on the loader"));

        // Inside about_to_wait_step, a synchronous job completion during
        // background_pump triggers a redraw when shown, and suppresses it when hidden.
        let mut hidden = Hidden::default();
        let mut pump = Pump::default();
        let mut net_client = Client::new();
        net_client.direct = None;
        net_client.connect = Some(connect_counting);
        net_client.done(super::super::client::Done::Prepared(
            glasnost_vfs::Vfs::default(),
            Ok(Box::new(minimal_install())),
        ));
        net_client.shell.screen = Screen::Multiplayer;
        let _ = net_client.frame();
        let host = net_client
            .net_targets
            .rect_of(&glasnost_ui::netmenu::NetHit::Host)
            .expect("host button");
        net_client.pointer_down(Button::Left, host.centre());
        net_client.pointer_up(Button::Left, host.centre(), Modifiers::default());
        net_client.update(1_000);
        let _ = net_client.frame();
        let state = WaitState {
            redraw_requested: false,
            can_draw: true,
            force_frames: false,
        };
        let step = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut net_client,
            state,
            1_100,
            |_| true,
        );
        assert!(step.request_redraw);

        assert!(!hidden.after(Drawn::Hidden, 1_100));
        let hidden_step = about_to_wait_step(
            &mut hidden,
            &mut pump,
            &mut net_client,
            state,
            1_150,
            |_| true,
        );
        assert!(!hidden_step.request_redraw);
    }
}
