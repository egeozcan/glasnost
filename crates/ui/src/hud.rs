//! The in-game sidebar and its overlays (our own layout): radar, credits,
//! power, the mode buttons, the four tabs of S-0411 claim 1 and the build
//! icons of the shown tab.

use glasnost_sim::econ::TypeRef;
use glasnost_sim::econ::production::{self, Hold, Line, LineKind};
use glasnost_sim::econ::sidebar;
use glasnost_sim::econ::tech;
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, World};

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{self, Point, Rect, SafeArea};
use crate::modes::Mode;
use crate::widget::{self, Targets};

/// The sidebar's width in pixels (our layout).
pub const SIDEBAR_W: i32 = 168;
/// The radar's size (S-0410 Constants: 140 × 108).
pub const RADAR: (i32, i32) = (140, 108); // spec: S-0410 Constants (radar size)
/// A build icon's cell in the grid (our layout; the icon's art is drawn
/// centred in it and clipped).
pub const CAMEO: (i32, i32) = (68, 52);
/// The number of sidebar tabs (S-0411 claim 1).
pub const TABS: usize = 4; // spec: S-0411 claim 1 (four tabs)

/// What a sidebar icon stands for: a build type, or a superweapon record
/// of the house (S-0004 claim 11: a superweapon icon is an entry of a tab).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Entry {
    /// A build type.
    Type(TypeRef),
    /// A superweapon type, by its position in the type list.
    Superweapon(u32),
}

/// The tab of the superweapon icons (S-0004 claim 11: the second tab).
pub const SW_TAB: usize = 1; // spec: S-0004 claim 11 (superweapons go to the 2nd tab)

/// The house's granted superweapon records in icon order (S-0512 claim 16:
/// the sidebar shows each granted record; S-0004 claim 11 rule 1:
/// superweapons sort by recharge time in ticks, shortest first). Display
/// names compare equal, as in the simulation's own icon sort (a seam of
/// rule 6), so equal times keep the newest grant first.
pub fn superweapons(w: &World, house: HouseId) -> Vec<u32> {
    let Some(hs) = w.sw.houses.get(usize::from(house.0)) else {
        return Vec::new();
    };
    let types = &w.rules().superweapons.types;
    let newest_first = w.rules().quirks.sidebar_tie_newest_first;
    let mut v: Vec<(i32, i64, u32)> = hs
        .records
        .iter()
        .enumerate()
        .filter(|(i, r)| r.granted && *i < types.len())
        .map(|(i, r)| {
            let seq = r.seq as i64;
            // spec: S-0004 claim 11 rule 6 (equal names: the newly added item first; quirks.sidebar_tie_newest_first)
            let seq = if newest_first { -seq } else { seq };
            // spec: S-0004 claim 11 rule 1 (two superweapons sort by recharge time in ticks, shortest first)
            (types[i].charge, seq, i as u32)
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, _, i)| i).collect()
}

/// The icons of tab `tab` of `house`: on the superweapon tab its
/// superweapons first (S-0004 claim 11 rule 1: a superweapon sorts before
/// anything that is not one), then the build icons in the house's order.
pub fn entries(w: &World, house: HouseId, tab: usize) -> Vec<Entry> {
    let mut v: Vec<Entry> = if tab == SW_TAB {
        superweapons(w, house)
            .into_iter()
            .map(Entry::Superweapon)
            .collect()
    } else {
        Vec::new()
    };
    if let Some(icons) = w
        .houses
        .get(usize::from(house.0))
        .and_then(|h| h.econ.tech.icons.get(tab))
    {
        v.extend(icons.iter().map(|c| Entry::Type(c.t)));
    }
    v
}

/// One build icon as the sidebar draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameoView {
    /// What the icon stands for.
    pub entry: Entry,
    /// The type's name.
    pub name: String,
    /// Its price to the house (S-0404).
    pub price: i32,
    /// Drawn darkened (S-0411 claim 3).
    pub darkened: bool,
    /// The clock stage 1 … 55 while the line's item is of this type
    /// (S-0411 claim 8).
    pub stage: Option<i32>,
    /// The *ready* label (S-0411 claim 8).
    pub ready: bool,
    /// The *on hold* label (S-0411 claim 8).
    pub on_hold: bool,
    /// The queue count (S-0411 claim 7).
    pub queued: Option<i32>,
    /// The icon's art: sprite id, frame and size, when the player's files
    /// have it (S-0007 claims 22 and 25).
    pub art: Option<(u32, u32, i32, i32)>,
    /// A superweapon's charging progress, its clock stage 0 … 53 of 54,
    /// shown while it is not ready (S-0512 claim 16, F3).
    pub charge: Option<i32>,
    /// A drain-mode superweapon's *charging* or *active* label (S-0512
    /// claim 16).
    pub state: Option<&'static str>,
}

/// One tab button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabView {
    /// The number of icons in the tab.
    pub count: usize,
    /// The tab holds a done building or defence waiting for placement
    /// (S-0411 claim 11).
    pub waiting: bool,
    /// The tick whose sidebar update started the tab's current flash
    /// (S-0411 claim 11); kept by the client.
    pub flash_start: Option<i32>,
    /// The tab holds a ready superweapon in its flash window (S-0411
    /// claim 11, S-0512 claim 17).
    pub sw_ready: bool,
}

impl TabView {
    /// Whether the tab has a ready subject that makes it flash (S-0411
    /// claim 11).
    pub fn flashes(&self) -> bool {
        self.waiting || self.sw_ready
    }
}

/// Whether a tab whose flash started at tick `t` shows lit at tick `u`
/// (S-0411 claim 11 and Formulas). `extra` is
/// `quirks.tab_flash_initial_extra_period`.
pub fn tab_lit(t: i32, u: i32, extra: bool) -> bool {
    // spec: S-0411 Formulas (each floor division rounds down in the non-negative domain)
    let period = |x: i32| x.div_euclid(10);
    let r = t.rem_euclid(10);
    let (first_toggle, initial) = if extra {
        // spec: S-0411 claim 11 (initial lit iff ⌊t/10⌋ + 1 even; first toggle visible in tick t + 19 − r)
        (t + 19 - r, (period(t) + 1) % 2 == 0)
    } else {
        // spec: S-0411 Edge cases (quirks.tab_flash_initial_extra_period off: initial lit iff ⌊t/10⌋ even; toggle in tick t + 9 − r)
        (t + 9 - r, period(t) % 2 == 0)
    };
    if u < first_toggle {
        initial
    } else {
        // spec: S-0411 claim 11 (after the first toggle, tick u is lit iff ⌊(u + 1)/10⌋ is even)
        period(u + 1) % 2 == 0
    }
}

/// The power bar's display capacity in bands, one per pixel inside its
/// frame (S-0405 F4's *N*, a design parameter).
pub const METER_BANDS: i32 = RADAR.0 - 2; // spec: S-0405 F4 (N > 1, the chosen display capacity: our bar's inner width)

/// The power meter's part extents in whole bands (S-0405 claim 19, F4),
/// each truncated; the quantisation is our design.
pub fn power_meter(w: &World, house: HouseId) -> [i32; 3] {
    use glasnost_sim::econ::power;
    let (o, d) = power::totals(w, house);
    let b = power::meter_base(w, house);
    let (_, ext) = power::meter(b, o, d, METER_BANDS, w.rules().mode);
    ext.map(|e| e.to_i32_common())
}

/// Compact/touch HUD state (our own client design; presentation only,
/// never reaches the simulation).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompactHud {
    /// Whether the portrait bottom build drawer is currently expanded.
    pub drawer_open: bool,
    /// Whether the landscape collapsible right sidebar is collapsed to its
    /// floating top-right pill (false = sidebar visible by default).
    pub landscape_collapsed: bool,
    /// Whether the compact radar overlay is currently open.
    pub radar_open: bool,
    /// Whether one-finger box-select mode is armed on the battlefield.
    pub box_select: bool,
    /// Whether one or more objects are currently selected.
    pub has_selection: bool,
    /// Whether a placement, sell/repair/power or superweapon tool is active.
    pub tool_active: bool,
    /// Whether touch controls are shown (enabled automatically on portrait
    /// screens, HiDPI landscape phone screens, or after touch input).
    pub touch_ui: bool,
    /// Safe-area insets in logical UI pixels (notch, rounded corners, home
    /// bar); backgrounds bleed to the viewport edges while interactive
    /// controls stay inside.
    pub safe: SafeArea,
    /// Whether the secondary touch command row (Scatter + control groups 1–4)
    /// is currently expanded.
    pub more_open: bool,
    /// Whether tapping a control group pill assigns (`true`) or selects
    /// (`false`) that group.
    pub group_assign: bool,
    /// Whether the running match is a network game (surfaces the Chat button).
    pub networked: bool,
    /// Active touch long-press on cameo `index`, with progress `0..=100`
    /// toward the hold/cancel threshold.
    pub hold_progress: Option<(usize, u8)>,
    /// Bitmask of populated control groups 1..=4 (bit `g - 1` set when group
    /// `g` holds live own units) so groups stay pinned and double-tappable.
    pub populated_groups: u8,
    /// Which populated control group `1..=4` (if any) matches the current
    /// selection, highlighted on the persistent quick-recall strip.
    pub active_group: Option<u8>,
}

impl CompactHud {
    /// Whether the game HUD should use the compact mobile layout at `size`.
    /// Portrait viewports (`w < 640`) always use it; short landscape viewports
    /// (`h < 480`) use it when touch/mobile UI is active so desktop mouse
    /// windows keep the classic sidebar.
    pub fn use_compact(self, size: (i32, i32)) -> bool {
        size.0 < geom::MIN_UI.0 || (size.1 < geom::MIN_UI.1 && self.touch_ui)
    }

    /// Whether the compact build drawer (portrait) or collapsible right
    /// sidebar (landscape) is currently expanded at `size`.
    pub fn is_drawer_open(self, size: (i32, i32)) -> bool {
        if geom::is_portrait(size) {
            self.drawer_open
        } else {
            !self.landscape_collapsed
        }
    }

    /// Toggles the portrait drawer or landscape sidebar for `size`.
    pub fn toggle_drawer(&mut self, size: (i32, i32)) {
        if geom::is_portrait(size) {
            self.drawer_open = !self.drawer_open;
        } else {
            self.landscape_collapsed = !self.landscape_collapsed;
        }
    }
}

/// Touch and compact-layout HUD actions (our own client design; routed to the
/// existing command keys and HUD toggles).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchAction {
    /// Toggle the compact build drawer / collapsible sidebar.
    ToggleDrawer,
    /// Toggle the compact radar overlay.
    ToggleRadar,
    /// Arm or disarm one-finger box-select mode.
    ToggleBoxSelect,
    /// Confirm the current touch building placement or superweapon target.
    Confirm,
    /// Cancel active placement/mode or clear the selection (right-click).
    Cancel,
    /// Issue Deploy (`D`) to the selected units.
    Deploy,
    /// Issue Stop (`S`) to the selected units.
    Stop,
    /// Issue Guard (`G`) to the selected units.
    Guard,
    /// Issue Scatter (`X`) to the selected units.
    Scatter,
    /// Select all own units of the same type on screen (`T` tap).
    SelectType,
    /// Toggle the secondary touch commands row (Scatter + control groups).
    ToggleMore,
    /// Select or assign control group `1..=4` depending on `group_assign`.
    Group(u8),
    /// Toggle control-group assignment mode (`Set`).
    ToggleGroupSet,
    /// Open in-game network chat input.
    OpenChat,
    /// Open the compact Watch player sheet and scroll directly to hidden
    /// overflow players (players 5–8) rather than closing the sheet.
    WatchOverflow,
    /// Absorbs taps and drags on compact HUD chrome so they do not reach the map.
    Panel,
}

/// What the sidebar shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HudModel {
    /// The credits the display shows (S-0416).
    pub credits: i32,
    /// Power output and drain (S-0405 claim 4).
    pub power: (i32, i32),
    /// The power meter's supplied, near-shortage and further-shortage
    /// extents in pixels of the bar (S-0405 claim 19, F4).
    pub meter: [i32; 3],
    /// The four tabs.
    pub tabs: [TabView; TABS],
    /// The shown tab.
    pub shown: usize,
    /// The icons of the shown tab, in icon order.
    pub cameos: Vec<CameoView>,
    /// The first grid row shown.
    pub scroll: usize,
    /// The active mode, if any.
    pub mode: Option<Mode>,
    /// Deathmatch has no sale or repair and no buildings after the bell.
    pub deathmatch: bool,
    /// Whether the radar is available (S-0410).
    pub radar: bool,
    /// The tick number, for the tab flash (S-0411 claim 11).
    pub tick: i32,
    /// `quirks.tab_flash_initial_extra_period` (S-0411 claim 11).
    pub flash_extra: bool,
    /// The battlefield view's outline on the radar (S-0410 claim 11).
    pub view_box: Option<ViewBox>,
    /// The install's button images the client draws (S-0411 claim 19).
    pub buttons: ButtonArt,
    /// The scroll button (0 up, 1 down) whose press is in progress with the
    /// pointer over it (S-0411 claim 19).
    pub scroll_pressed: Option<usize>,
    /// Compact and touch HUD chrome state.
    pub compact: CompactHud,
    /// Touch placement / superweapon aiming status: `(item_name, valid_opt)`.
    /// `Some(true)` = valid building placement, `Some(false)` = blocked,
    /// `None` = superweapon targeting.
    pub aim_banner: Option<(String, Option<bool>)>,
    /// Brief confirmation label shown after a cameo long-press triggers
    /// (`"On hold"` or `"Cancelled"`).
    pub hold_toast: Option<String>,
}

/// One button's image as the client registered it (S-0411 claim 19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonImage {
    /// The sprite id; frame *f* of the file is the sprite's frame *f*.
    pub id: u32,
    /// The file's canvas size, which is the button's cell (our layout).
    pub size: (i32, i32),
    /// Bit *f* set when frame *f* was read and registered.
    pub frames: u32,
}

impl ButtonImage {
    /// Whether frame `f` can be drawn.
    pub fn has(&self, f: u32) -> bool {
        f < 32 && self.frames & (1 << f) != 0
    }
}

/// The install's images of the sidebar buttons (S-0411 claim 19). A
/// button without one draws our own symbol (claim 19: a file that cannot
/// be resolved).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonArt {
    /// The sell button's image.
    pub sell: Option<ButtonImage>,
    /// The repair button's image.
    pub repair: Option<ButtonImage>,
    /// Each tab's image, in claim 1's tab order.
    pub tabs: [Option<ButtonImage>; TABS],
    /// The scroll-up and scroll-down images.
    pub scroll: [Option<ButtonImage>; 2],
}

impl ButtonArt {
    /// The image of mode button `m` (none for the power button: claim 19,
    /// no install image is imported for it).
    pub fn mode(&self, m: Mode) -> Option<ButtonImage> {
        match m {
            Mode::Sell => self.sell,
            Mode::Repair => self.repair,
            // spec: S-0411 claim 19 (Power-mode button: our design, no install image is imported for it)
            Mode::Power => None,
        }
    }
}

/// A tab button's frame (S-0411 claim 19, first table: the first row that
/// matches, top to bottom). `lit` is claim 11's flash state, `shown`
/// whether the sidebar displays this tab's icons.
pub fn tab_frame(unavailable: bool, lit: bool, shown: bool) -> u32 {
    if unavailable {
        // spec: S-0411 claim 19 (a tab with no icons, unavailable: frame 2, whatever its flash state)
        2
    } else if lit && shown {
        // spec: S-0411 claim 19 (a tab lit, claim 11, and shown: frame 4)
        4
    } else if lit {
        // spec: S-0411 claim 19 (a tab lit: frame 3)
        3
    } else if shown {
        // spec: S-0411 claim 19 (a tab shown: frame 1)
        1
    } else {
        // spec: S-0411 claim 19 (a tab in any other state: frame 0)
        0
    }
}

/// A sell or repair button's frame (S-0411 claim 19, *Mode lighting*: our
/// engine shows frame 1 in every frame drawn while the mode is active,
/// however it was entered).
pub fn mode_frame(active: bool) -> u32 {
    // spec: S-0411 claim 19 (sell, repair: its mode active frame 1, any other state frame 0; Mode lighting: our engine's rows, however the mode was entered)
    u32::from(active)
}

/// A scroll button's frame (S-0411 claim 19, first table). `pressed`: its
/// press is in progress with the pointer over it.
pub fn scroll_frame(disabled: bool, pressed: bool) -> u32 {
    if disabled {
        // spec: S-0411 claim 19 (a disabled scroll button, claim 18: frame 2, even while pressed)
        2
    } else if pressed {
        // spec: S-0411 claim 19 (its press in progress, with the pointer over it: frame 1)
        1
    } else {
        // spec: S-0411 claim 19 (any other state: frame 0; a press with the pointer off it shows frame 0 in our engine, design)
        0
    }
}

/// The outline that marks the battlefield view's part of the map on the
/// radar (S-0410 claim 11), in radar map pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewBox {
    /// The radar image (S-0410 F2): the outline is clipped to it.
    pub image: Rect,
    /// The view's left, top, right and bottom edges, unclipped.
    pub edges: (i32, i32, i32, i32),
}

/// The outline's colour (our look).
// design: S-0410 claim 11 leaves the outline's look to the interface; ours is a 1-pixel white frame
pub const VIEW_BOX_INK: [u8; 4] = [255, 255, 255, 255];

/// The segments of the view outline that lie inside the radar image
/// (S-0410 claim 11), offset by `at` (the radar map's top-left on the
/// screen): an edge outside the image is left out, and the others are cut
/// at the image's border, so that a view reaching past the map's edge
/// shows only the edges that are on the map.
pub fn view_box_lines(b: ViewBox, at: Point) -> Vec<((i32, i32), (i32, i32))> {
    let (l, t, r, bt) = b.edges;
    let im = b.image;
    let (x0, y0, x1, y1) = (im.x, im.y, im.right() - 1, im.bottom() - 1);
    let mut out = Vec::new();
    let (cl, cr) = (l.max(x0), r.min(x1));
    let (ct, cb) = (t.max(y0), bt.min(y1));
    if cl > cr || ct > cb {
        return out;
    }
    let mut seg = |a: (i32, i32), c: (i32, i32)| {
        out.push(((a.0 + at.x, a.1 + at.y), (c.0 + at.x, c.1 + at.y)));
    };
    if (y0..=y1).contains(&t) {
        seg((cl, t), (cr, t));
    }
    if (y0..=y1).contains(&bt) {
        seg((cl, bt), (cr, bt));
    }
    if (x0..=x1).contains(&l) {
        seg((l, ct), (l, cb));
    }
    if (x0..=x1).contains(&r) {
        seg((r, ct), (r, cb));
    }
    out
}

/// The tab to show (S-0411 claim 2): the current one while it has icons,
/// otherwise the first tab with icons.
pub fn shown_tab(w: &World, house: HouseId, current: usize) -> usize {
    if !entries(w, house, current).is_empty() {
        return current;
    }
    // spec: S-0411 claim 2 (the shown tab without icons: switch to the first tab with icons)
    (0..TABS)
        .find(|&i| !entries(w, house, i).is_empty())
        .unwrap_or(current)
}

/// The icons of every tab of `house`, [`entries`] of each.
fn all_entries(w: &World, house: HouseId) -> [Vec<Entry>; TABS] {
    std::array::from_fn(|i| entries(w, house, i))
}

/// [`shown_tab`] from the tabs' icons `all`.
fn shown_of(all: &[Vec<Entry>; TABS], current: usize) -> usize {
    if all.get(current).is_some_and(|es| !es.is_empty()) {
        return current;
    }
    // spec: S-0411 claim 2 (the shown tab without icons: switch to the first tab with icons)
    (0..TABS).find(|&i| !all[i].is_empty()).unwrap_or(current)
}

/// The tab buttons of `house` from the tabs' icons `all`, without the
/// flash start the client keeps.
fn tab_views(w: &World, house: HouseId, all: &[Vec<Entry>; TABS]) -> [TabView; TABS] {
    use glasnost_sim::superweapons::charge;
    std::array::from_fn(|i| {
        let es = &all[i];
        TabView {
            count: es.len(),
            // spec: S-0411 claim 11 (a done building or defence waiting for placement flashes its tab; tabs 1 and 2 feed those lines, claim 1)
            waiting: i < 2
                && es.iter().any(|e| {
                    matches!(e, Entry::Type(t) if sidebar::icon_state(w, house, *t).is_some_and(|s| s.ready))
                }),
            flash_start: None,
            // spec: S-0411 claim 11 and S-0512 claim 17 (a ready superweapon inside its flash window flashes its tab)
            sw_ready: es
                .iter()
                .any(|e| matches!(e, Entry::Superweapon(k) if charge::flashing(w, house, *k))),
        }
    })
}

/// The tab buttons of `house`'s sidebar as [`model`] gives them, without
/// the rest of the model: for the client's per-tick cues and flashes.
// design: render (#121)
pub fn tabs(w: &World, house: HouseId) -> [TabView; TABS] {
    if w.houses.get(usize::from(house.0)).is_none() {
        return [TabView::default(); TABS];
    }
    tab_views(w, house, &all_entries(w, house))
}

// spec: S-0404 claim 1 (six independent production lines per house)
fn line_slot(k: LineKind) -> usize {
    match k {
        LineKind::Infantry => 0,
        LineKind::Ground => 1,
        LineKind::Naval => 2,
        LineKind::Aircraft => 3,
        LineKind::Building => 4,
        LineKind::Defence => 5,
    }
}

// spec: S-0404 Terms (naval factory for naval vehicles, non-naval for every other producible kind)
fn factory_slot(kind: Kind, naval: bool) -> Option<usize> {
    match (kind, naval) {
        (Kind::Infantry, false) => Some(0),
        (Kind::Vehicle, false) => Some(1),
        (Kind::Vehicle, true) => Some(2),
        (Kind::Aircraft, false) => Some(3),
        (Kind::Building, false) => Some(4),
        _ => None,
    }
}

/// Per-house production & factory summary computed in at most one pass
/// over `w.objects` and `w.econ.lines` so [`model`] evaluates S-0411 claim 3
/// darkening, S-0411 claim 8 icon states, and S-0411 claim 7 queue counts
/// without scanning all world objects for every cameo.
struct HouseSidebarSummary<'a> {
    w: &'a World,
    house: HouseId,
    /// First matching production line of `house` per [`LineKind`] slot
    /// (S-0404 claim 1).
    lines: [Option<&'a Line>; 6], // spec: S-0404 claim 1 (six line kinds)
    /// Union of owner country indices for switched-on active factories of
    /// `house`, bucketed by [`factory_slot`], sorted & deduped
    /// (S-0404 Terms, S-0407 claim 11).
    factory_owners: [Vec<u32>; 5], // spec: S-0404 Terms (five factory-kind/naval buckets)
    /// Owned counts for finite positive-limit types whose lines do not
    /// decide darkening, sorted by `TypeRef` (S-0407 Terms, claim 9).
    owned_counts: Vec<(TypeRef, i32)>,
    /// All types currently in production on any line of `house`
    /// (S-0407 claim 9, F2).
    in_production: Vec<TypeRef>,
}

impl<'a> HouseSidebarSummary<'a> {
    fn new(w: &'a World, house: HouseId, shown: &[Entry]) -> Self {
        let mut lines: [Option<&'a Line>; 6] = [None; 6];
        let mut in_production = Vec::new();
        for l in &w.econ.lines.lines {
            if l.house != house {
                continue;
            }
            let slot = line_slot(l.kind);
            if lines[slot].is_none() {
                lines[slot] = Some(l);
            }
            if let Some(item) = &l.item {
                in_production.push(item.t);
            }
        }

        let mut summary = Self {
            w,
            house,
            lines,
            factory_owners: Default::default(),
            owned_counts: Vec::new(),
            in_production,
        };
        // A busy building or defence line settles the entire strip.
        // A mixed strip needs only the unresolved types' factory kinds.
        let mut needed = [false; 5];
        for &e in shown {
            let Entry::Type(t) = e else { continue };
            if summary.line_darkened(t).is_some() {
                continue;
            }
            let Some(slot) = summary.item_factory_slot(t) else {
                continue;
            };
            needed[slot] = true;
            // spec: S-0407 Terms, claim 9 & F2 (owned count applies to finite L > 0; dont_score and insignificant types are never counted)
            if let Some(f) = w.rules().econ.tech.of(t)
                && f.limit > 0
                && f.limit < i32::MAX
                && !f.dont_score
                && !f.insignificant
            {
                summary.owned_counts.push((t, 0));
            }
        }
        if needed.contains(&true) {
            summary.collect_objects(needed);
        }
        summary
    }

    fn collect_objects(&mut self, needed: [bool; 5]) {
        let owned_counts = &mut self.owned_counts;
        owned_counts.sort_unstable_by_key(|&(t, _)| t);
        owned_counts.dedup_by_key(|x| x.0);

        let r = self.w.rules();
        let need_counts = !owned_counts.is_empty();
        for o in self.w.objects.values() {
            if o.owner != Some(self.house) {
                continue;
            }
            // spec: S-0407 Terms (owned count: objects of the house, on the map or not)
            if need_counts {
                let t = TypeRef {
                    kind: o.kind,
                    index: o.type_index,
                };
                if let Ok(idx) = owned_counts.binary_search_by_key(&t, |&(k, _)| k) {
                    owned_counts[idx].1 += 1;
                }
            }
            // spec: S-0411 claim 3, S-0404 Terms, S-0407 Terms (switched-on factory on the map, neither being sold nor queued to be sold)
            if o.kind == Kind::Building
                && o.on_map
                && !o.econ.building.switched_off
                && !tech::being_sold(o)
                && !tech::queued_to_be_sold(o)
                && let Some(br) = r.buildings.get(o.type_index as usize)
                && let Some(fk) = br.factory
                && let Some(slot) = factory_slot(fk.kind(), br.naval)
                && needed[slot]
                && let Some(bt) = r.econ.tech.buildings.get(o.type_index as usize)
            {
                self.factory_owners[slot].extend_from_slice(&bt.owners);
            }
        }
        for owners in &mut self.factory_owners {
            owners.sort_unstable();
            owners.dedup();
        }
    }

    fn line_of(&self, t: TypeRef) -> Option<&'a Line> {
        let k = production::line_kind(self.w, t)?;
        self.lines[line_slot(k)]
    }

    // spec: S-0404 Terms (naval factory for a naval vehicle, non-naval for every other item)
    fn item_factory_slot(&self, t: TypeRef) -> Option<usize> {
        factory_slot(
            t.kind,
            t.kind == Kind::Vehicle && production::naval(self.w, t),
        )
    }

    // spec: S-0411 claim 3. An item's own icon stays lit. A busy building
    // or defence line darkens its other icons. The remaining icons need
    // factory and build-limit checks.
    fn line_darkened(&self, t: TypeRef) -> Option<bool> {
        let line = self.line_of(t)?;
        if line.item.as_ref()?.t == t {
            Some(false)
        } else if matches!(line.kind, LineKind::Building | LineKind::Defence) {
            Some(true)
        } else {
            None
        }
    }

    /// Single-pass equivalent of [`sidebar::icon_state`] (S-0411 claim 8).
    fn icon_state(&self, t: TypeRef) -> Option<sidebar::IconState> {
        // spec: S-0411 Terms & claim 8 (state display of the icon whose line's item is of its type)
        let i = self.line_of(t)?.item.as_ref().filter(|i| i.t == t)?;
        Some(sidebar::IconState {
            // spec: S-0411 Formulas (clock stage = progress + 1)
            stage: i.progress + 1,
            // spec: S-0411 claim 8 (ready while done; on hold while held and not done)
            ready: i.done(),
            on_hold: i.hold != Hold::None && !i.done(),
        })
    }

    /// Single-pass equivalent of [`sidebar::queue_count`] (S-0411 claim 7).
    fn queue_count(&self, t: TypeRef) -> Option<i32> {
        let l = self.line_of(t)?;
        let q = l.queue.iter().filter(|&&x| x == t).count() as i32;
        // spec: S-0411 claim 7 & Formulas (shown count = q + i, shown exactly when q >= 1)
        (q >= 1).then(|| q + i32::from(l.item.as_ref().is_some_and(|i| i.t == t)))
    }

    /// Single-pass equivalent of [`sidebar::darkened`] (S-0411 claim 3).
    fn darkened(&self, t: TypeRef) -> bool {
        if let Some(darkened) = self.line_darkened(t) {
            return darkened;
        }
        let r = self.w.rules();
        let Some(f) = r.econ.tech.of(t) else {
            return true;
        };
        // spec: S-0411 claim 3, S-0404 Terms, S-0407 claim 9 & F2 (build-limit answer with production exception)
        let l = f.limit;
        let allowed = if l == i32::MAX {
            // spec: S-0407 Import mapping (BuildLimit absent: 2³¹ − 1) and F2 (O < L: allowed)
            true
        } else if l > 0 {
            // spec: S-0407 Terms (dont_score and insignificant types are never counted)
            let owned = if f.dont_score || f.insignificant {
                0
            } else {
                self.owned_counts
                    .binary_search_by_key(&t, |&(k, _)| k)
                    .map_or(0, |idx| self.owned_counts[idx].1)
            };
            if owned < l {
                true
            } else {
                let in_prod = self.in_production.contains(&t);
                // spec: S-0407 claim 9 & F2 (quirks.infantry_limit_exception_exact)
                let exact = t.kind == Kind::Infantry && r.quirks.infantry_limit_exception_exact;
                in_prod && (owned == l || !exact)
            }
        } else {
            // spec: S-0407 claim 9 & F2 (L <= 0: refused when L == i32::MIN or ever_built >= -L)
            l != i32::MIN && tech::ever_built(self.w, self.house, t) < -l
        };
        if !allowed {
            return true;
        }
        let Some(slot) = self.item_factory_slot(t) else {
            return true;
        };
        let owners = &self.factory_owners[slot];
        // spec: S-0411 claim 3, S-0404 Terms and S-0407 claim 11 (switched-on factory and item owner countries intersect)
        let switched_on =
            !owners.is_empty() && f.owners.iter().any(|c| owners.binary_search(c).is_ok());
        !switched_on
    }
}

/// Reads the sidebar of `house` from the world. `credits` is the counter's
/// shown value (S-0416); `name` and `art` give each type's name and icon.
pub fn model(
    w: &World,
    house: HouseId,
    shown: usize,
    credits: i32,
    name: &dyn Fn(TypeRef) -> String,
    art: &dyn Fn(Entry) -> Option<(u32, u32, i32, i32)>,
) -> HudModel {
    // design: render (#121) each tab's icons are read once
    let all = all_entries(w, house);
    let mut m = HudModel {
        credits,
        deathmatch: glasnost_sim::deathmatch::active(w),
        shown: shown_of(&all, shown),
        tick: w.tick,
        flash_extra: w.rules().quirks.tab_flash_initial_extra_period,
        ..HudModel::default()
    };
    let Some(h) = w.houses.get(usize::from(house.0)) else {
        return m;
    };
    m.power = (h.econ.power.output, h.econ.power.drain);
    m.meter = power_meter(w, house);
    m.radar = glasnost_sim::econ::radar::available(w, house);
    use glasnost_sim::superweapons::charge::{self, Label};
    m.tabs = tab_views(w, house, &all);
    let types = &w.rules().superweapons.types;
    let shown_entries = all.into_iter().nth(m.shown).unwrap_or_default();
    let summary = HouseSidebarSummary::new(w, house, &shown_entries);
    m.cameos = shown_entries
        .into_iter()
        .map(|e| match e {
            Entry::Type(t) => {
                let state = summary.icon_state(t);
                CameoView {
                    entry: e,
                    name: name(t),
                    price: production::price(w, house, t),
                    darkened: summary.darkened(t),
                    stage: state.map(|s| s.stage),
                    ready: state.is_some_and(|s| s.ready),
                    on_hold: state.is_some_and(|s| s.on_hold),
                    queued: summary.queue_count(t),
                    art: art(e),
                    charge: None,
                    state: None,
                }
            }
            Entry::Superweapon(k) => {
                let label = charge::label(w, house, k);
                let ty = types.get(k as usize);
                let ready = charge::get(w, house, k).is_some_and(|r| r.ready);
                let drain = ty.is_some_and(|t| t.drain);
                CameoView {
                    entry: e,
                    name: ty.map_or_else(String::new, |t| t.name.clone()),
                    price: 0,
                    darkened: false,
                    stage: None,
                    ready: label == Label::Ready,
                    on_hold: label == Label::OnHold,
                    queued: None,
                    art: art(e),
                    // spec: S-0512 claim 16 (while not ready, and always for drain-mode types, the icon shows the charging progress)
                    charge: (!ready || drain).then(|| charge::stage(w, house, k)),
                    state: match label {
                        Label::Charging => Some("CHARGING"),
                        Label::Active => Some("ACTIVE"),
                        _ => None,
                    },
                }
            }
        })
        .collect();
    m
}

/// One superweapon countdown row as the battlefield shows it (S-0512
/// claim 18).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CountdownRow {
    /// The superweapon's display name (S-0004 claim 17), as text.
    pub name: String,
    /// Its house's colour.
    pub colour: [u8; 3],
    /// The time left in game seconds, *s* of S-0512 F6.
    pub seconds: i32,
}

/// The time text of a countdown row (S-0512 claim 18): hours, minutes and
/// seconds when *s* is an hour or more, otherwise minutes and seconds.
pub fn countdown_time(s: i32) -> String {
    let s = s.max(0);
    // spec: S-0512 claim 18 (as hours, minutes and seconds when s is an hour or more, as minutes and seconds otherwise)
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Whether a countdown time at *s* = 0 shows at host time `clock_ms`
/// (S-0512 claim 18: it blinks, changing state once per second of real
/// time; shown in the even seconds, our phase).
pub fn countdown_blink_on(clock_ms: i64) -> bool {
    // spec: S-0512 claim 18 (at s = 0 the time text blinks, changing state once per second of real time)
    clock_ms.div_euclid(1000) % 2 == 0
}

/// Draws the countdown rows in the battlefield `map` (S-0512 claim 18:
/// every row, in grant order, the name in its house's colour), at host
/// time `clock_ms` for the blink.
///
/// design: S-0512 claim 18 leaves position, font and blink look to us: the
/// rows stand right-aligned at the battlefield's top-right corner, away
/// from the status lines at its top-left, one row a line on a dark band,
/// in our interface font; a blinking time is left out in its off state.
pub fn countdown_view(rows: &[CountdownRow], map: Rect, clock_ms: i64) -> DrawList {
    let mut d = DrawList::new();
    let mut y = map.y + 4;
    for r in rows {
        let time = countdown_time(r.seconds);
        let name = format!("{} ", r.name);
        let (nw, tw) = (font::text_width(&name), font::text_width(&time));
        let band = Rect::new(
            map.right() - nw - tw - 10,
            y,
            nw + tw + 6,
            font::LINE_HEIGHT + 2,
        );
        d.fill(band, [0, 0, 0, 150]);
        let [cr, cg, cb] = r.colour;
        // The outline is our look (claim 18 leaves it to us); it keeps a
        // dark house colour readable over any ground.
        // design: readable text and display scale (lead's request 2026-11-10)
        d.text_outlined(band.x + 3, y + 2, name, [cr, cg, cb, 255], band);
        // spec: S-0512 claim 18 (at s = 0 the time text blinks; its name stays in the house colour)
        if r.seconds > 0 || countdown_blink_on(clock_ms) {
            d.text_outlined(band.x + 3 + nw, y + 2, time, colour::TEXT, band);
        }
        y += font::LINE_HEIGHT + 3;
    }
    d
}

/// A target of the game screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudHit {
    /// The battlefield.
    Map,
    /// The radar (the client maps the pixel through the radar).
    Radar,
    /// A tab button.
    Tab(usize),
    /// The n-th icon of the shown tab.
    Cameo(usize),
    /// Scroll the icon grid by rows.
    Scroll(i32),
    /// A mode button.
    Mode(Mode),
    /// Lock the final-minute production choice in a Deathmatch.
    Overdrive(glasnost_sim::deathmatch::Boost),
    /// A presentation control in an all-computer game.
    Watch(crate::watch::Action),
    /// The options menu (pause).
    Options,
    /// A compact or touch interface action (our own client design).
    Touch(TouchAction),
}

/// Our cell of a mode button without an image (our layout).
const MODE_CELL: (i32, i32) = (44, 18);
/// Our cell of a tab button without an image (our layout).
const TAB_CELL: (i32, i32) = (32, 18);
/// Our cell of a scroll button without an image (our layout).
const SCROLL_CELL: (i32, i32) = (68, 18);
/// The space between the buttons of a row, and below a row (our layout).
const BUTTON_GAP: i32 = 4;
/// The narrowest power button beside the sell and repair images: our
/// symbol and a 2-pixel margin each side (our layout).
const POWER_MIN_W: i32 = SYMBOL.0 + 4;

/// Cells of `sizes` side by side from the top `y`, `BUTTON_GAP` apart,
/// as many to a line as fit in `bar` and the rest on the lines below; each
/// line centred in `bar` and each cell centred in its line's height. A
/// cell wider than the bar is narrowed to it. Returns the cells and the
/// top of the next row.
fn row(bar: Rect, y: i32, sizes: &[(i32, i32)]) -> (Vec<Rect>, i32) {
    let mut out = Vec::with_capacity(sizes.len());
    let mut y = y;
    let mut rest = sizes;
    while !rest.is_empty() {
        let mut n = 1;
        let mut total = rest[0].0.min(bar.w);
        while let Some(s) = rest.get(n)
            && total + BUTTON_GAP + s.0 <= bar.w
        {
            total += BUTTON_GAP + s.0;
            n += 1;
        }
        let (line, next) = rest.split_at(n);
        let height = line.iter().map(|s| s.1).max().unwrap_or(0);
        let mut x = bar.x + (bar.w - total) / 2;
        for &(w, h) in line {
            let w = w.min(bar.w);
            out.push(Rect::new(x, y + (height - h) / 2, w, h));
            x += w + BUTTON_GAP;
        }
        y += height + BUTTON_GAP;
        rest = next;
    }
    (out, y)
}

/// The game screen's fixed rectangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The battlefield view.
    pub map: Rect,
    /// The unobstructed battlefield rectangle for overlays (notices,
    /// countdowns, Deathmatch banner, captions). Equal to `map` on desktop;
    /// inset past the compact top/bottom HUD bars on mobile.
    pub overlay_map: Rect,
    /// The sidebar (or compact build drawer / collapsible sidebar).
    pub bar: Rect,
    /// The radar.
    pub radar: Rect,
    /// The credits line.
    pub credits: Rect,
    /// The power bar.
    pub power: Rect,
    /// The mode buttons: sell, repair, power.
    pub modes: [Rect; 3],
    /// The tab buttons.
    pub tabs: [Rect; TABS],
    /// The icon grid.
    pub grid: Rect,
    /// Scroll up and down.
    pub scroll: [Rect; 2],
    /// The options button.
    pub options: Rect,
    /// Cameo columns per row (2 on desktop and compact landscape, wider on
    /// compact portrait drawers).
    pub cols: usize,
}

impl Layout {
    /// The layout for a window of `size`, every button in our own cell.
    pub fn new(size: (i32, i32)) -> Self {
        Self::with_buttons(size, &ButtonArt::default())
    }

    /// The layout for a window of `size` with button images `art` and compact
    /// HUD state `compact`. On desktop viewports (`>= MIN_UI`) this returns
    /// the exact desktop sidebar layout.
    pub fn for_view(size: (i32, i32), art: &ButtonArt, compact: CompactHud) -> Self {
        if !compact.use_compact(size) {
            return Self::with_buttons(size, art);
        }
        let (w, h) = size;
        let safe = compact.safe.clamp_to(size);
        let full_map = Rect::new(0, 0, w, h);
        let inner_x = safe.left;
        let inner_r = (w - safe.right).max(inner_x + 1);
        let inner_w = inner_r - inner_x;

        if geom::is_portrait(size) {
            let top_content_h = 42;
            let top_bottom = (safe.top + top_content_h).min(h);
            let dock_content_h = 50;
            let dock_y = (h - safe.bottom - dock_content_h).max(top_bottom);
            let opts_w = 56;
            let radar_btn_w = 56;
            let chat_w = if compact.networked { 50 } else { 0 };
            let options = Rect::new(inner_r - 6 - opts_w, safe.top + 3, opts_w, 36);
            let right_cluster =
                opts_w + 4 + radar_btn_w + if chat_w > 0 { chat_w + 4 } else { 0 } + 14;
            let left_w = (inner_w - right_cluster - 8).max(76);
            // Stacked 2× credits over a wide power meter in the top-left slot.
            let credits = Rect::new(inner_x + 8, safe.top + 4, left_w, 18);
            let power = Rect::new(inner_x + 8, safe.top + 26, left_w.min(RADAR.0 + 24), 10);
            let radar = if compact.radar_open {
                Rect::new(
                    (inner_r - RADAR.0 - 8).max(inner_x + 4),
                    top_bottom + 6,
                    RADAR.0,
                    RADAR.1,
                )
            } else {
                Rect::new(
                    (inner_r - RADAR.0 - 8).max(inner_x + 4),
                    top_bottom + 6,
                    0,
                    0,
                )
            };
            // Bottom dock: [Select 58×42] [T0] [T1] [T2] [T3] [^/v 44×42]
            let box_w = 58;
            let toggle_w = 44;
            let tab_gap = 5;
            let tab_area_x = inner_x + 6 + box_w + 5;
            let tab_area_w = (inner_r - 6 - toggle_w - 5 - tab_area_x).max(144);
            let tab_w = ((tab_area_w - tab_gap * 3) / 4).max(36);
            let tabs = std::array::from_fn(|i| {
                Rect::new(
                    tab_area_x + i as i32 * (tab_w + tab_gap),
                    dock_y + 4,
                    tab_w,
                    42,
                )
            });
            let cols = (((inner_w - 16) + 4) / (CAMEO.0 + 4)).clamp(2, 6) as usize;
            let usable_h = h - safe.top - safe.bottom;
            let drawer_rows = if usable_h >= 520 { 2 } else { 1 };
            let grid_w = cols as i32 * CAMEO.0 + (cols as i32 - 1) * 4;
            let grid_h = drawer_rows * (CAMEO.1 + 4);
            let header_h = 44;
            let drawer_h = header_h + grid_h + 8;
            let drawer_y = (dock_y - drawer_h).max(top_bottom);
            let bar = if compact.drawer_open {
                Rect::new(0, drawer_y, w, (dock_y - drawer_y).max(0))
            } else {
                Rect::new(0, dock_y, w, (h - dock_y).max(0))
            };
            let gx = inner_x + (inner_w - grid_w) / 2;
            let gy = bar.y + header_h + 2;
            let grid = if compact.drawer_open {
                Rect::new(gx, gy, grid_w, grid_h)
            } else {
                Rect::new(gx, gy, 0, 0)
            };
            let modes = [
                Rect::new(inner_x + 8, bar.y + 4, 44, 36),
                Rect::new(inner_x + 58, bar.y + 4, 44, 36),
                Rect::new(inner_x + 108, bar.y + 4, 44, 36),
            ];
            let scroll = [
                Rect::new(inner_r - 110, bar.y + 4, 48, 36),
                Rect::new(inner_r - 56, bar.y + 4, 48, 36),
            ];
            let bottom_clear = if compact.drawer_open {
                drawer_y
            } else {
                dock_y
            };
            let overlay_map = Rect::new(
                inner_x,
                top_bottom + 2,
                inner_w,
                (bottom_clear - top_bottom - 2).max(0),
            );
            return Self {
                map: full_map,
                overlay_map,
                bar,
                radar,
                credits,
                power,
                modes,
                tabs,
                grid,
                scroll,
                options,
                cols,
            };
        }

        // Compact landscape: full-screen battlefield with a collapsible right
        // sidebar inset inside the horizontal and vertical safe areas.
        if compact.is_drawer_open(size) {
            let bar_x = (inner_r - SIDEBAR_W).max(inner_x);
            let bar = Rect::new(bar_x, 0, (w - bar_x).max(0), h);
            let bx = bar_x + 6;
            let x = bar_x + (SIDEBAR_W - RADAR.0) / 2;
            let top = safe.top + 4;
            let options = Rect::new(bx + 78, top, 78, 36);
            let credits = Rect::new(bx, options.bottom() + 2, 156, 17);
            let power = Rect::new(bx, credits.bottom() + 2, 156, 7);
            let my = power.bottom() + 4;
            let btn = 36;
            let modes = [
                Rect::new(bx, my, btn, btn),
                Rect::new(bx + btn + 4, my, btn, btn),
                Rect::new(bx + 2 * (btn + 4), my, btn, btn),
            ];
            let ty = my + btn + 4;
            let tabs = std::array::from_fn(|i| Rect::new(bx + i as i32 * (btn + 4), ty, btn, btn));
            let gy = ty + btn + 5;
            let avail_h = (h - safe.bottom - gy - 4).max(CAMEO.1 + 4);
            let rows = (avail_h / (CAMEO.1 + 4)).max(1);
            let grid = Rect::new(x, gy, RADAR.0, rows * (CAMEO.1 + 4));
            let zero = Rect::new(0, 0, 0, 0);
            let radar = if compact.radar_open {
                Rect::new(
                    (bar.x - RADAR.0 - 8).max(inner_x + 4),
                    top,
                    RADAR.0,
                    RADAR.1,
                )
            } else {
                Rect::new((bar.x - RADAR.0 - 8).max(inner_x + 4), top, 0, 0)
            };
            let overlay_map = Rect::new(
                inner_x,
                safe.top,
                (bar.x - inner_x).max(0),
                (h - safe.top - safe.bottom).max(0),
            );
            Self {
                map: full_map,
                overlay_map,
                bar,
                radar,
                credits,
                power,
                modes,
                tabs,
                grid,
                // Swipe scrolls cameos in compact landscape (no cramped Up/Down buttons).
                scroll: [zero; 2],
                options,
                cols: 2,
            }
        } else {
            // Collapsed landscape pill in top-right safe corner
            let pill_h = 44;
            let chat_extra = if compact.networked { 54 } else { 0 };
            let pill_w = (318 + chat_extra).min((inner_w - 12).max(200));
            let bar = Rect::new(inner_r - pill_w - 6, safe.top + 4, pill_w, pill_h);
            let options = Rect::new(bar.right() - 60, bar.y + 4, 56, 36);
            let left_w = (bar.w - 196 - chat_extra).max(60);
            let credits = Rect::new(bar.x + 8, bar.y + 6, left_w, 15);
            let power = Rect::new(bar.x + 8, bar.y + 26, left_w.min(100), 10);
            let radar = if compact.radar_open {
                Rect::new(
                    (inner_r - RADAR.0 - 8).max(inner_x + 4),
                    bar.bottom() + 6,
                    RADAR.0,
                    RADAR.1,
                )
            } else {
                Rect::new(
                    (inner_r - RADAR.0 - 8).max(inner_x + 4),
                    bar.bottom() + 6,
                    0,
                    0,
                )
            };
            let zero = Rect::new(0, 0, 0, 0);
            let overlay_map = Rect::new(
                inner_x,
                bar.bottom() + 4,
                inner_w,
                (h - safe.bottom - bar.bottom() - 4).max(0),
            );
            Self {
                map: full_map,
                overlay_map,
                bar,
                radar,
                credits,
                power,
                modes: [zero; 3],
                tabs: [zero; TABS],
                grid: zero,
                scroll: [zero; 2],
                options,
                cols: 2,
            }
        }
    }

    /// The layout for a window of `size` with the button images `art`.
    ///
    /// design: S-0411 claim 19 (*Layout*) leaves positions, spacing and
    /// cells to us and gives no image sizes. A button with an image takes
    /// its file's canvas as its cell, so the image is drawn whole and
    /// unscaled. Each row (sell, repair and power; the four tabs; the two
    /// scroll buttons) is centred in the sidebar with 4 pixels between its
    /// cells and is as tall as its tallest cell; a row too wide for the
    /// sidebar goes on over more lines, and a cell wider than the sidebar
    /// is narrowed to it (its image clipped). The power button keeps our
    /// width of 44, narrowed to what the row leaves (at least 16, else it
    /// takes a line of its own), and the row's height. Without images every
    /// rectangle is the one of our earlier layout.
    pub fn with_buttons(size: (i32, i32), art: &ButtonArt) -> Self {
        let (w, h) = size;
        let bar = Rect::new(w - SIDEBAR_W, 0, SIDEBAR_W, h);
        let x = bar.x + (SIDEBAR_W - RADAR.0) / 2;
        let radar = Rect::new(x, 22, RADAR.0, RADAR.1);
        let options = Rect::new(x, 2, RADAR.0, 16);
        let credits = Rect::new(x, radar.bottom() + 4, RADAR.0, 14);
        let power = Rect::new(x, credits.bottom() + 2, RADAR.0, 8);
        let cell = |a: Option<ButtonImage>, own: (i32, i32)| a.map_or(own, |a| a.size);
        let my = power.bottom() + 6;
        let (sell, repair) = (cell(art.sell, MODE_CELL), cell(art.repair, MODE_CELL));
        let mh = sell.1.max(repair.1);
        let room = bar.w - 4 - sell.0 - repair.0 - 2 * BUTTON_GAP;
        let (modes, ty) = if room >= POWER_MIN_W {
            let pw = MODE_CELL.0.min(room);
            let (r, bottom) = row(bar, my, &[sell, repair, (pw, mh)]);
            ([r[0], r[1], r[2]], bottom)
        } else {
            let (r, bottom) = row(bar, my, &[sell, repair]);
            let (p, bottom) = row(bar, bottom, &[MODE_CELL]);
            ([r[0], r[1], p[0]], bottom)
        };
        let tab_cells: Vec<(i32, i32)> = art.tabs.iter().map(|a| cell(*a, TAB_CELL)).collect();
        let (t, tb) = row(bar, ty, &tab_cells);
        let tabs = [t[0], t[1], t[2], t[3]];
        let gy = tb + 2;
        let scroll_cells = [
            cell(art.scroll[0], SCROLL_CELL),
            cell(art.scroll[1], SCROLL_CELL),
        ];
        // The scroll buttons' height, on one line or two.
        let sh = row(bar, 0, &scroll_cells).1 - BUTTON_GAP;
        let rows = ((h - gy - sh - 8) / (CAMEO.1 + 4)).max(1);
        let grid = Rect::new(x, gy, RADAR.0, rows * (CAMEO.1 + 4));
        let sy = grid.bottom() + 2;
        let (s, _) = row(bar, sy, &scroll_cells);
        let scroll = [s[0], s[1]];
        let map = Rect::new(0, 0, w - SIDEBAR_W, h);
        Self {
            map,
            overlay_map: map,
            bar,
            radar,
            credits,
            power,
            modes,
            tabs,
            grid,
            scroll,
            options,
            cols: 2,
        }
    }

    /// The number of grid rows shown.
    pub fn rows(&self) -> usize {
        (self.grid.h / Self::row_pitch()) as usize
    }

    /// The height of one grid row with its gap, logical pixels.
    pub const fn row_pitch() -> i32 {
        CAMEO.1 + 4
    }

    /// The slot (S-0411 Terms: one place of the shown strip, filled or
    /// empty) under logical pixel `p`: the n-th shown place, counted as
    /// [`Layout::cameo`] counts them.
    ///
    /// design: S-0411 claim 20 (the slots): each slot takes its icon's cell
    /// and the gaps right of and below it, so the slots tile the strip and a
    /// movement from one icon to the next never leaves them.
    pub fn slot_at(&self, p: Point) -> Option<usize> {
        if !self.grid.contains(p) {
            return None;
        }
        let cols = self.cols.max(1);
        let col = ((p.x - self.grid.x) / (CAMEO.0 + 4)).min(cols as i32 - 1);
        let row = ((p.y - self.grid.y) / (CAMEO.1 + 4)) as usize;
        // spec: S-0411 Terms (Slot: only the places that are shown count)
        (row < self.rows()).then_some(row * cols + col as usize)
    }

    /// The tip area (S-0411 Terms): the sidebar's whole width, from below
    /// the radar's frame to the sidebar's bottom edge.
    ///
    /// design: S-0411 Terms (in our layout the matching part of our sidebar):
    /// below our radar's 1-pixel frame, so it holds the credits, the power
    /// meter, the mode buttons, the tabs, the strip and its buttons.
    pub fn tip_area(&self) -> Rect {
        let top = if self.radar.is_empty() {
            self.bar.y
        } else {
            self.radar.bottom() + 1
        };
        Rect::new(
            self.bar.x,
            top,
            self.bar.w,
            (self.bar.bottom() - top).max(0),
        )
    }

    /// The cell of the n-th shown icon (after scrolling).
    pub fn cameo(&self, n: usize) -> Rect {
        let cols = self.cols.max(1);
        let col = (n % cols) as i32;
        let row = (n / cols) as i32;
        Rect::new(
            self.grid.x + col * (CAMEO.0 + 4),
            self.grid.y + row * (CAMEO.1 + 4),
            CAMEO.0,
            CAMEO.1,
        )
    }
}

/// A button symbol: 11 rows of 12 pixels, `#` drawn and `.` clear.
pub type Symbol = [&'static str; SYMBOL.1 as usize];

/// A symbol's size in pixels.
pub const SYMBOL: (i32, i32) = (12, 11);

// design: M8 A4 round 7 note 41 (the command and tab buttons show symbols of our own drawing; no spec names their install images, Q-2238)
const SELL_SYMBOL: Symbol = [
    "....####....",
    "..##....##..",
    ".#...#....#.",
    ".#..####..#.",
    "#..#.#.....#",
    "#...###....#",
    "#....#.#...#",
    ".#..####..#.",
    ".#...#....#.",
    "..##....##..",
    "....####....",
];
const REPAIR_SYMBOL: Symbol = [
    "........#..#",
    "........#..#",
    "........####",
    ".......###..",
    "......###...",
    ".....###....",
    "....###.....",
    "...###......",
    "..###.......",
    ".###........",
    ".##.........",
];
const POWER_SYMBOL: Symbol = [
    ".....#####..",
    "....#####...",
    "...#####....",
    "..#####.....",
    ".#########..",
    "....#####...",
    "...#####....",
    "..####......",
    ".###........",
    ".##.........",
    "#...........",
];
const BUILDINGS_SYMBOL: Symbol = [
    "..##........",
    "..##........",
    "..##..#...#.",
    "..##.##..##.",
    "..#####.###.",
    "############",
    "#..........#",
    "#.##.##.##.#",
    "#.##.##.##.#",
    "#..........#",
    "############",
];
const DEFENCES_SYMBOL: Symbol = [
    "............",
    "....####....",
    "...######...",
    "...#########",
    "...######...",
    "....####....",
    "....####....",
    "...######...",
    "..########..",
    ".##########.",
    ".##########.",
];
const INFANTRY_SYMBOL: Symbol = [
    ".....##.....",
    "....####....",
    ".....##.....",
    "...######...",
    "..#.####.#..",
    "..#.####.#..",
    "....####....",
    "....#..#....",
    "....#..#....",
    "....#..#....",
    "...##..##...",
];
const VEHICLES_SYMBOL: Symbol = [
    "............",
    "............",
    "....####....",
    "...#########",
    "...#####....",
    ".##########.",
    "############",
    "#..........#",
    "#.##.##.##.#",
    ".##########.",
    "............",
];
/// Dashed marquee icon for one-finger touch box-select.
const SELECT_SYMBOL: Symbol = [
    "###..##..###",
    "#..........#",
    "#..........#",
    "............",
    "#..........#",
    "#..........#",
    "............",
    "#..........#",
    "#..........#",
    "#..........#",
    "###..##..###",
];
/// Crisp upward chevron icon for expanding a mobile bottom drawer.
const CHEVRON_UP_SYMBOL: Symbol = [
    "............",
    ".....##.....",
    "....####....",
    "...######...",
    "..###..###..",
    ".###....###.",
    "###......###",
    "##........##",
    "............",
    "............",
    "............",
];
/// Crisp downward chevron icon for collapsing a mobile bottom drawer.
const CHEVRON_DOWN_SYMBOL: Symbol = [
    "............",
    "............",
    "............",
    "##........##",
    "###......###",
    ".###....###.",
    "..###..###..",
    "...######...",
    "....####....",
    ".....##.....",
    "............",
];
/// Short tab labels shown beneath the 4 build tab icons on the portrait dock.
const TAB_LABELS: [&str; TABS] = ["Bldg", "Def", "Inf", "Veh"];

/// Each tab's symbol (its tip is the client's, S-0411 claim 22).
const TAB_BUTTONS: [Symbol; TABS] = [
    BUILDINGS_SYMBOL,
    DEFENCES_SYMBOL,
    INFANTRY_SYMBOL,
    VEHICLES_SYMBOL,
];
/// Each command button's mode and symbol (its tip is the client's, S-0411
/// claim 22).
const MODE_BUTTONS: [(Mode, Symbol); 3] = [
    (Mode::Sell, SELL_SYMBOL),
    (Mode::Repair, REPAIR_SYMBOL),
    (Mode::Power, POWER_SYMBOL),
];

/// Draws `s` centred in `r`, one fill per run of drawn pixels in a row.
fn symbol(d: &mut DrawList, r: Rect, s: &Symbol, ink: crate::draw::Rgba) {
    let x0 = r.x + (r.w - SYMBOL.0) / 2;
    let y0 = r.y + (r.h - SYMBOL.1) / 2;
    for (y, row) in s.iter().enumerate() {
        let bytes = row.as_bytes();
        let mut x = 0;
        while x < bytes.len() {
            if bytes[x] != b'#' {
                x += 1;
                continue;
            }
            let start = x;
            while x < bytes.len() && bytes[x] == b'#' {
                x += 1;
            }
            d.fill(
                Rect::new(x0 + start as i32, y0 + y as i32, (x - start) as i32, 1),
                ink,
            );
        }
    }
}

/// A push button showing symbol `s` (see [`widget::button`] for `hot` and
/// `enabled`).
fn symbol_button(d: &mut DrawList, r: Rect, s: &Symbol, hot: bool, enabled: bool) {
    widget::button(d, r, "", hot, enabled);
    symbol(d, r, s, if enabled { colour::TEXT } else { colour::DIM });
}

/// Draws frame `frame` of the button image `a` in its cell `r`, when it
/// has that frame; returns whether it drew (S-0411 claim 19: otherwise the
/// button draws our own symbol). The image is drawn as it is: no hover or
/// press styling is added, since a resting pointer changes no frame and a
/// held press has no frame of its own on a tab, sell or repair button.
fn image(d: &mut DrawList, r: Rect, a: Option<ButtonImage>, frame: u32) -> bool {
    match a {
        Some(a) if a.has(frame) => {
            // design: S-0411 claim 19 (Layout: the image drawn into our own cell, its canvas centred in it)
            d.sprite(
                a.id,
                frame,
                r.x + (r.w - a.size.0) / 2,
                r.y + (r.h - a.size.1) / 2,
                r,
            );
            true
        }
        _ => false,
    }
}

/// The largest scroll position for `n` icons in `rows` rows of `cols` icons.
pub fn max_scroll_cols(n: usize, rows: usize, cols: usize) -> usize {
    let cols = cols.max(1);
    n.div_ceil(cols).saturating_sub(rows)
}

/// Whether `n` icons overflow `rows` rows of `cols` icons.
pub fn overflows_cols(n: usize, rows: usize, cols: usize) -> bool {
    n > rows * cols.max(1)
}

/// Whether a page request in direction `d` is at its requested end for `cols`
/// icons per row.
pub fn at_end_cols(d: i32, top: usize, rows: usize, n: usize, cols: usize) -> bool {
    if d < 0 {
        top == 0
    } else {
        cols.max(1) * (top + rows) >= n
    }
}

/// The largest scroll position for `n` icons in `rows` rows.
pub fn max_scroll(n: usize, rows: usize) -> usize {
    // spec: S-0411 Formulas, settled scroll end (E = max(0, ⌈N/2⌉ − R), two icons per row)
    max_scroll_cols(n, rows, 2)
}

/// Whether a tab of `n` icons has more than fit in `rows` rows, so that
/// its page buttons are enabled (S-0411 claim 18).
pub fn overflows(n: usize, rows: usize) -> bool {
    // spec: S-0411 claim 18 (both buttons enabled whenever the tab has more icons than fit, two per row)
    overflows_cols(n, rows, 2)
}

/// Whether a page request in direction `d` is at its requested end
/// (S-0411 claim 18): the top end at *T* = 0, the bottom end when
/// 2 × (*T* + *R*) ≥ *N*.
pub fn at_end(d: i32, top: usize, rows: usize, n: usize) -> bool {
    at_end_cols(d, top, rows, n, 2)
}

/// Draws the sidebar (or compact mobile HUD when `size` is below [`geom::MIN_UI`]).
/// `radar_image`: the client's image id of the radar.
pub fn view(
    m: &HudModel,
    size: (i32, i32),
    radar_image: Option<u32>,
    hover: Option<Point>,
) -> (DrawList, Targets<HudHit>) {
    if m.compact.use_compact(size) {
        return view_compact(m, size, radar_image, hover);
    }
    let l = Layout::with_buttons(size, &m.buttons);
    let mut d = DrawList::new();
    let mut t = Targets::new();
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    t.push_hit(l.map, HudHit::Map);
    d.fill(l.bar, colour::PANEL);
    d.fill(Rect::new(l.bar.x, 0, 1, l.bar.h), colour::ACCENT);
    widget::button(&mut d, l.options, "Options", hot(l.options), true);
    t.push(l.options, HudHit::Options);

    d.fill(l.radar, colour::BACKDROP);
    d.frame(
        Rect::new(l.radar.x - 1, l.radar.y - 1, l.radar.w + 2, l.radar.h + 2),
        colour::EDGE,
    );
    match radar_image {
        Some(id) if m.radar => {
            d.image(id, l.radar);
            // spec: S-0410 claim 11 (the outline that marks the battlefield view's part of the map is drawn over the radar map)
            if let Some(b) = m.view_box {
                for (a, c) in view_box_lines(b, Point::new(l.radar.x, l.radar.y)) {
                    d.line(a, c, VIEW_BOX_INK);
                }
            }
            t.push_hit(l.radar, HudHit::Radar);
        }
        _ => d.text_centred(l.radar, "No radar", colour::DIM),
    }

    d.text_centred(l.credits, &format!("$ {}", m.credits), colour::ACCENT);
    draw_power_bar(&mut d, l.power, m.power, m.meter);

    for (r, (mode, sym)) in l.modes.iter().zip(MODE_BUTTONS) {
        if !mode.available(m.deathmatch, m.tick) {
            symbol_button(&mut d, *r, &sym, false, false);
            continue;
        }
        let active = m.mode == Some(mode);
        if !image(&mut d, *r, m.buttons.mode(mode), mode_frame(active)) {
            // design: S-0411 claim 19 (a file or frame that cannot be resolved, and the power button: our own symbol)
            symbol_button(&mut d, *r, &sym, hot(*r) || active, true);
        }
        t.push(*r, HudHit::Mode(mode));
    }
    for (i, r) in l.tabs.iter().enumerate() {
        let tv = m.tabs[i];
        // spec: S-0411 claim 11 (the flash state from the tick that started it; the lit look is implementer design)
        let lit = tv.flashes()
            && tv
                .flash_start
                .is_some_and(|t| tab_lit(t, m.tick, m.flash_extra));
        let active = i == m.shown;
        let sym = TAB_BUTTONS[i];
        let frame = tab_frame(tv.count == 0, lit, active);
        if !image(&mut d, *r, m.buttons.tabs[i], frame) {
            // design: S-0411 claim 19 (a file or frame that cannot be resolved: our own symbol; claim 11's lit look is then ours)
            symbol_button(&mut d, *r, &sym, active || lit || hot(*r), tv.count > 0);
            if active {
                d.fill(Rect::new(r.x, r.bottom() - 2, r.w, 2), colour::ACCENT);
            }
        }
        if tv.count > 0 {
            t.push(*r, HudHit::Tab(i));
        }
    }

    d.fill(l.grid, colour::BACKDROP);
    let rows = l.rows();
    let first = m.scroll.min(max_scroll(m.cameos.len(), rows)) * 2;
    for (n, c) in m.cameos.iter().enumerate().skip(first).take(rows * 2) {
        let r = l.cameo(n - first);
        let pct = m
            .compact
            .hold_progress
            .and_then(|(idx, p)| (idx == n).then_some(p));
        cameo(&mut d, r, c, hot(r), pct);
        t.push(r, HudHit::Cameo(n));
    }
    // spec: S-0411 claim 18 (both page buttons disabled when all icons fit)
    let enabled = overflows(m.cameos.len(), rows);
    for (k, (r, label)) in l.scroll.iter().zip(["Up", "Down"]).enumerate() {
        let frame = scroll_frame(!enabled, m.scroll_pressed == Some(k));
        if !image(&mut d, *r, m.buttons.scroll[k], frame) {
            // design: S-0411 claim 19 (a file or frame that cannot be resolved: our own button)
            widget::button(&mut d, *r, label, enabled && hot(*r), enabled);
        }
        if enabled {
            t.push(*r, HudHit::Scroll(if k == 0 { -1 } else { 1 }));
        }
    }
    if m.compact.touch_ui {
        draw_touch_overlays(&mut d, &mut t, l.map, Rect::new(0, 0, 0, 0), m, hover);
        draw_touch_pills(
            &mut d,
            &mut t,
            l.map,
            l.map.bottom() - 48,
            m,
            true,
            false,
            hover,
        );
    }
    (d, t)
}

/// Draws the S-0405 power meter bar scaled into `r` (exact 1:1 bands when
/// `r.w - 2 == METER_BANDS`, proportionally scaled on narrower compact bars).
fn draw_power_bar(d: &mut DrawList, r: Rect, power: (i32, i32), meter: [i32; 3]) {
    if r.w < 4 || r.h < 4 {
        return;
    }
    let inner = r.w - 2;
    let scale = |v: i32| -> i32 {
        if inner == METER_BANDS {
            v
        } else {
            (i64::from(v) * i64::from(inner) / i64::from(METER_BANDS.max(1))) as i32
        }
    };
    d.fill(r, colour::BACKDROP);
    let mut x = r.x + 1;
    let max_x = r.right() - 1;
    for (ext, ink) in meter
        .iter()
        .zip([colour::GOOD, colour::ACCENT, colour::BAD])
    {
        let w = scale(*ext).min(max_x - x).max(0);
        d.fill(Rect::new(x, r.y + 1, w, r.h - 2), ink);
        x += w;
    }
    if let Some(at) = drain_mark(power, meter[0]) {
        let dx = scale(at).clamp(0, (inner - 1).max(0));
        d.fill(Rect::new(r.x + 1 + dx, r.y, 1, r.h), colour::TEXT);
    }
    d.frame(r, colour::EDGE);
}

/// Draws the Select button with a dashed marquee icon and `"Select"` label.
fn draw_select_button(d: &mut DrawList, r: Rect, armed: bool, hot: bool) {
    let active = armed || hot;
    d.fill(
        r,
        if armed {
            [78, 68, 36, 240]
        } else if hot {
            colour::HOT
        } else {
            colour::RAISED
        },
    );
    d.frame(r, if active { colour::ACCENT } else { colour::EDGE });
    if armed {
        d.frame(r.inset(1), colour::ACCENT);
    }
    let ink = if armed { colour::ACCENT } else { colour::TEXT };
    if r.h >= 38 {
        let icon_r = Rect::new(r.x, r.y + 4, r.w, 15);
        symbol(d, icon_r, &SELECT_SYMBOL, ink);
        let text_r = Rect::new(r.x, r.y + 21, r.w, r.h - 23);
        d.text_centred(text_r, "Select", ink);
    } else {
        let icon_r = Rect::new(r.x + 6, r.y, 14, r.h);
        symbol(d, icon_r, &SELECT_SYMBOL, ink);
        let text_r = Rect::new(r.x + 22, r.y, r.w - 24, r.h);
        d.text_left(text_r, "Select", ink);
    }
}

/// Draws a labelled icon button in the portrait bottom dock (symbol on top,
/// crisp short label underneath).
fn draw_dock_icon_button(
    d: &mut DrawList,
    r: Rect,
    sym: &Symbol,
    label: &str,
    active: bool,
    hot: bool,
    enabled: bool,
) {
    widget::button_scaled(d, r, "", active || hot, enabled, 1);
    let ink = if !enabled {
        colour::DIM
    } else if active {
        colour::ACCENT
    } else {
        colour::TEXT
    };
    let icon_r = Rect::new(r.x, r.y + 3, r.w, 15);
    symbol(d, icon_r, sym, ink);
    let text_r = Rect::new(r.x, r.y + 19, r.w, (r.h - 22).max(10));
    d.text_centred(text_r, label, ink);
    if active && enabled {
        d.fill(Rect::new(r.x, r.bottom() - 3, r.w, 3), colour::ACCENT);
    }
}

/// Draws touch status overlays inside `area`: armed box-select amber frame +
/// banner, active placement/superweapon/mode banner, and cameo long-press
/// confirmation toast. Keeps banners clear of `radar` when open (beside it on
/// wide landscape, cleanly below it on portrait) so the radar never occludes
/// text or Cancel buttons.
fn draw_touch_overlays(
    d: &mut DrawList,
    t: &mut Targets<HudHit>,
    area: Rect,
    radar: Rect,
    m: &HudModel,
    hover: Option<Point>,
) {
    if area.w < 120 || area.h < 60 {
        return;
    }
    let c = m.compact;
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let (banner_x, banner_w, mut top_y) = if !radar.is_empty() {
        let left_room = radar.x - area.x - 10;
        if left_room >= 240 {
            (area.x, left_room, area.y + 6)
        } else {
            (area.x, area.w, (radar.bottom() + 8).max(area.y + 6))
        }
    } else {
        (area.x, area.w, area.y + 6)
    };

    // 1. Armed box-select mode: unmistakable amber battlefield frame + banner
    if c.box_select && !c.tool_active {
        d.frame(area, colour::ACCENT);
        d.frame(area.inset(1), colour::ACCENT);
        let max_bw = (banner_w - 8).max(120);
        let bw = (banner_w - 16).clamp(120, 344).min(max_bw);
        let bh = 46;
        let bx = banner_x + (banner_w - bw) / 2;
        let br = Rect::new(bx, top_y, bw, bh);
        d.fill(br, [22, 25, 31, 242]);
        d.frame(br, colour::ACCENT);
        t.push_hit(br, HudHit::Touch(TouchAction::Panel));
        let cancel_w = 72;
        let cancel = Rect::new(br.right() - cancel_w - 4, br.y + 4, cancel_w, bh - 8);
        widget::button_quiet(d, cancel, "Cancel", hot(cancel), true);
        t.push_hit(cancel, HudHit::Touch(TouchAction::ToggleBoxSelect));
        let text_r = Rect::new(br.x + 8, br.y + 4, (cancel.x - br.x - 12).max(60), 22);
        d.text_left_med(text_r, "Drag to select units", colour::ACCENT);
        let sub_r = Rect::new(br.x + 8, br.y + 27, text_r.w, 14);
        d.text_left(sub_r, "2 fingers to pan map", colour::DIM);
        top_y = br.bottom() + 6;
    }

    // 2. Placement / superweapon / mode aiming banner
    if let Some((ref name, valid)) = m.aim_banner {
        let (headline, hint, edge, ink) = match valid {
            Some(true) => (
                format!("Place {name} - Ready"),
                "Tap map to adjust, tap Place to build",
                colour::GOOD,
                colour::GOOD,
            ),
            Some(false) => (
                format!("Place {name} - Blocked"),
                "Move closer to base or open ground",
                colour::BAD,
                colour::BAD,
            ),
            None => (
                format!("Aim {name}"),
                "Tap target on map, then tap Fire",
                colour::ACCENT,
                colour::ACCENT,
            ),
        };
        let max_bw = (banner_w - 8).max(120);
        let bw = (banner_w - 16).clamp(120, 348).min(max_bw);
        let bh = 44;
        let bx = banner_x + (banner_w - bw) / 2;
        let br = Rect::new(bx, top_y, bw, bh);
        d.fill(br, [20, 23, 29, 244]);
        d.frame(br, edge);
        t.push_hit(br, HudHit::Touch(TouchAction::Panel));
        d.text_centred_med(Rect::new(br.x + 6, br.y + 3, br.w - 12, 22), &headline, ink);
        d.text_centred(
            Rect::new(br.x + 6, br.y + 26, br.w - 12, 14),
            hint,
            colour::DIM,
        );
        top_y = br.bottom() + 6;
    } else if c.tool_active
        && let Some(mode) = m.mode
    {
        let label = match mode {
            Mode::Sell => "Sell mode - tap a structure",
            Mode::Repair => "Repair mode - tap a structure",
            Mode::Power => "Power mode - tap a structure",
        };
        let bw = (font::text_width(label) * 3 / 2 + 28).clamp(200, (banner_w - 16).max(200));
        let bh = 34;
        let bx = banner_x + (banner_w - bw) / 2;
        let br = Rect::new(bx, top_y, bw, bh);
        d.fill(br, [22, 25, 31, 242]);
        d.frame(br, colour::ACCENT);
        t.push_hit(br, HudHit::Touch(TouchAction::Panel));
        d.text_centred_med(br, label, colour::ACCENT);
        top_y = br.bottom() + 6;
    }

    // 3. Brief long-press confirmation toast ("On hold" / "Cancelled")
    if let Some(ref toast) = m.hold_toast {
        let bw = (font::text_width(toast) * 3 / 2 + 32).clamp(112, (banner_w - 16).max(112));
        let bh = 32;
        let bx = banner_x + (banner_w - bw) / 2;
        let br = Rect::new(bx, top_y, bw, bh);
        d.fill(br, [34, 30, 22, 242]);
        d.frame(br, colour::ACCENT);
        d.text_centred_med(br, toast, colour::ACCENT);
    }
}

/// Draws a floating touch action pill bar (Select, Place/Fire/Cancel, quick
/// control-group recall when groups are populated, or unit commands
/// Deploy/Stop/Guard/More/Clear + secondary Scatter & Control Groups 1–4 row).
#[allow(clippy::too_many_arguments)]
fn draw_touch_pills(
    d: &mut DrawList,
    t: &mut Targets<HudHit>,
    area: Rect,
    y: i32,
    m: &HudModel,
    include_box: bool,
    include_chat: bool,
    hover: Option<Point>,
) {
    let c = m.compact;
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let gap = 6;

    // 1. Touch placement / superweapon confirmation bar (42px primary pills)
    if let Some((_, valid)) = m.aim_banner {
        let h = 42;
        let confirm_label = match valid {
            Some(true) => "Place",
            Some(false) => "Blocked",
            None => "Fire",
        };
        let confirm_w = 108;
        let cancel_w = 92;
        let total = confirm_w + gap + cancel_w;
        let x0 = area.x + ((area.w - total) / 2).max(8);
        let confirm_r = Rect::new(x0, y - 4, confirm_w, h);
        let cancel_r = Rect::new(confirm_r.right() + gap, y - 4, cancel_w, h);
        match valid {
            Some(true) => {
                let bg = if hot(confirm_r) {
                    [44, 118, 58, 244]
                } else {
                    [32, 92, 44, 240]
                };
                d.fill(confirm_r, bg);
                d.frame(confirm_r, colour::GOOD);
                d.text_centred_scaled(confirm_r, confirm_label, colour::TEXT, 2);
            }
            Some(false) => {
                d.fill(confirm_r, [64, 28, 28, 232]);
                d.frame(confirm_r, colour::BAD);
                d.text_centred_med(confirm_r, confirm_label, colour::DIM);
            }
            None => {
                widget::button_primary(d, confirm_r, confirm_label, hot(confirm_r), true, 2);
            }
        }
        t.push_hit(confirm_r, HudHit::Touch(TouchAction::Confirm));
        widget::button_quiet(d, cancel_r, "Cancel", hot(cancel_r), true);
        t.push_hit(cancel_r, HudHit::Touch(TouchAction::Cancel));
        return;
    }

    // 2. Active mode without aim_banner (Sell / Repair / Power)
    if c.tool_active {
        let h = 42;
        let w = 100;
        let r = Rect::new(area.x + 8, y - 4, w, h);
        widget::button_primary(d, r, "Cancel", hot(r), true, 1);
        t.push_hit(r, HudHit::Touch(TouchAction::Cancel));
        return;
    }

    // 3. Persistent base row + command row + optional `More` row.
    //    When any control group 1..=4 is populated, `G1..G4` stay pinned at
    //    fixed coordinates on the base row whether units are selected or not
    //    (so a quick double-tap on `G1` centres on the squad and can never
    //    land on `Deploy` or `Stop`), while unit commands sit cleanly one row
    //    above. When no groups exist yet, commands occupy the single base row.
    let has_groups = c.populated_groups != 0;
    let base_h = if has_groups || !c.has_selection {
        42
    } else {
        38
    };
    let base_y = if base_h > 38 { y - 4 } else { y };
    let cmd_y = if has_groups {
        (base_y - 38 - 6).max(area.y + 4)
    } else {
        base_y
    };

    // Secondary `More` row sits above the command row.
    if c.has_selection && c.more_open {
        let h = 38;
        let mgap = 4;
        let my = (cmd_y - h - 6).max(area.y + 4);
        let mut x = area.x + 8;
        let mut more_items: Vec<(&str, TouchAction, bool, bool, i32)> = vec![
            ("Scatter", TouchAction::Scatter, false, false, 60),
            ("Type", TouchAction::SelectType, false, false, 46),
            (
                "Set",
                TouchAction::ToggleGroupSet,
                c.group_assign,
                false,
                40,
            ),
            (
                if c.group_assign { "+1" } else { "1" },
                TouchAction::Group(1),
                c.group_assign,
                c.populated_groups & (1 << 0) != 0,
                36,
            ),
            (
                if c.group_assign { "+2" } else { "2" },
                TouchAction::Group(2),
                c.group_assign,
                c.populated_groups & (1 << 1) != 0,
                36,
            ),
            (
                if c.group_assign { "+3" } else { "3" },
                TouchAction::Group(3),
                c.group_assign,
                c.populated_groups & (1 << 2) != 0,
                36,
            ),
            (
                if c.group_assign { "+4" } else { "4" },
                TouchAction::Group(4),
                c.group_assign,
                c.populated_groups & (1 << 3) != 0,
                36,
            ),
        ];
        if include_chat {
            more_items.push(("Chat", TouchAction::OpenChat, false, false, 48));
        }
        for (label, act, lit, filled, min_w) in more_items {
            let pw = (font::text_width_med(label) + 12).max(min_w);
            if x + pw > area.right() - 6 {
                break;
            }
            let r = Rect::new(x, my, pw, h);
            let is_hot = lit || hot(r);
            d.fill(
                r,
                if is_hot {
                    [78, 70, 44, 240]
                } else {
                    [30, 33, 39, 236]
                },
            );
            d.frame(
                r,
                if is_hot || filled {
                    colour::ACCENT
                } else {
                    colour::EDGE
                },
            );
            d.text_centred_med(r, label, if lit { colour::ACCENT } else { colour::TEXT });
            if filled {
                d.fill(
                    Rect::new(r.x + 6, r.bottom() - 4, r.w - 12, 2),
                    colour::ACCENT,
                );
            }
            t.push_hit(r, HudHit::Touch(act));
            x += pw + mgap;
        }
    }

    // Base row: [Select] (landscape/tablet) + fixed-position [G1..G4] + [Chat]
    let mut base_x = area.x + 8;
    let tight = include_box && c.has_selection && !has_groups && area.w < 420;
    let pgap = if tight { 4 } else { gap };
    if include_box {
        let sel_w = if has_groups {
            68
        } else if tight {
            54
        } else if c.has_selection {
            68
        } else {
            76
        };
        let r = Rect::new(base_x, base_y, sel_w, base_h);
        draw_select_button(d, r, c.box_select, hot(r));
        t.push_hit(r, HudHit::Touch(TouchAction::ToggleBoxSelect));
        base_x += sel_w + pgap;
    }
    if has_groups {
        for g in 1..=4u8 {
            if c.populated_groups & (1 << (g - 1)) == 0 {
                continue;
            }
            let gw = 44;
            if base_x + gw > area.right() - 6 {
                break;
            }
            let r = Rect::new(base_x, base_y, gw, base_h);
            let lbl = format!("G{g}");
            let active = c.active_group == Some(g);
            let bg = if active {
                [78, 70, 44, 244]
            } else if hot(r) {
                colour::HOT
            } else {
                [30, 33, 39, 236]
            };
            d.fill(r, bg);
            d.frame(r, colour::ACCENT);
            d.text_centred_med(r, &lbl, colour::ACCENT);
            d.fill(
                Rect::new(r.x + 6, r.bottom() - 4, r.w - 12, 2),
                colour::ACCENT,
            );
            t.push_hit(r, HudHit::Touch(TouchAction::Group(g)));
            base_x += gw + gap;
        }
    }
    if include_chat && !c.has_selection {
        let cw = 60;
        if base_x + cw <= area.right() - 6 {
            let r = Rect::new(base_x, base_y, cw, base_h);
            d.fill(
                r,
                if hot(r) {
                    colour::HOT
                } else {
                    [30, 33, 39, 236]
                },
            );
            d.frame(r, if hot(r) { colour::ACCENT } else { colour::EDGE });
            d.text_centred_med(r, "Chat", colour::TEXT);
            t.push_hit(r, HudHit::Touch(TouchAction::OpenChat));
            base_x += cw + pgap;
        }
    }
    // Primary unit command row (Deploy / Stop / Guard / More / Clear)
    if c.has_selection {
        let mut cx = if has_groups { area.x + 8 } else { base_x };
        let pills: [(&str, TouchAction, bool); 5] = [
            ("Deploy", TouchAction::Deploy, false),
            ("Stop", TouchAction::Stop, false),
            ("Guard", TouchAction::Guard, false),
            ("More", TouchAction::ToggleMore, c.more_open),
            ("Clear", TouchAction::Cancel, false),
        ];
        let pad = if tight { 10 } else { 14 };
        let min_w = if tight { 44 } else { 50 };
        for (label, act, lit) in pills {
            let pw = (font::text_width_med(label) + pad).max(min_w);
            if cx + pw > area.right() - 6 {
                break;
            }
            let r = Rect::new(cx, cmd_y, pw, 38);
            let is_hot = lit || hot(r);
            d.fill(
                r,
                if is_hot {
                    [78, 70, 44, 240]
                } else {
                    [30, 33, 39, 236]
                },
            );
            d.frame(r, if is_hot { colour::ACCENT } else { colour::EDGE });
            d.text_centred_med(r, label, if lit { colour::ACCENT } else { colour::TEXT });
            t.push_hit(r, HudHit::Touch(act));
            cx += pw + pgap;
        }
    }
}

/// Draws a thin vertical scrollbar along the right side of a cameo grid when
/// the tab holds more rows than fit.
fn draw_grid_scrollbar(
    d: &mut DrawList,
    grid: Rect,
    scroll: usize,
    rows: usize,
    total_rows: usize,
) {
    if total_rows <= rows || grid.h < 24 {
        return;
    }
    let track = Rect::new(grid.right() + 2, grid.y + 2, 4, grid.h - 4);
    d.fill(track, colour::BACKDROP);
    let thumb_h = ((track.h as usize * rows) / total_rows.max(1)).max(16) as i32;
    let max_s = total_rows.saturating_sub(rows).max(1);
    let thumb_y = track.y + ((track.h - thumb_h) * scroll.min(max_s) as i32) / max_s as i32;
    d.fill(
        Rect::new(track.x, thumb_y, track.w, thumb_h),
        colour::ACCENT,
    );
}

fn draw_radar_overlay(
    d: &mut DrawList,
    t: &mut Targets<HudHit>,
    r: Rect,
    m: &HudModel,
    radar_image: Option<u32>,
) {
    if r.is_empty() {
        return;
    }
    let frame = Rect::new(r.x - 2, r.y - 2, r.w + 4, r.h + 4);
    d.fill(frame, [18, 20, 24, 235]);
    d.frame(frame, colour::ACCENT);
    d.fill(r, colour::BACKDROP);
    match radar_image {
        Some(id) if m.radar => {
            d.image(id, r);
            if let Some(b) = m.view_box {
                for (a, c) in view_box_lines(b, Point::new(r.x, r.y)) {
                    d.line(a, c, VIEW_BOX_INK);
                }
            }
            t.push_hit(r, HudHit::Radar);
        }
        _ => {
            d.text_centred(r, "No radar", colour::DIM);
            // Swallow taps on the open radar box so they do not click the map behind it.
            t.push_hit(r, HudHit::Touch(TouchAction::ToggleRadar));
        }
    }
}

fn view_compact(
    m: &HudModel,
    size: (i32, i32),
    radar_image: Option<u32>,
    hover: Option<Point>,
) -> (DrawList, Targets<HudHit>) {
    let l = Layout::for_view(size, &m.buttons, m.compact);
    let (w, h) = size;
    let safe = m.compact.safe.clamp_to(size);
    let inner_x = safe.left;
    let inner_r = (w - safe.right).max(inner_x + 1);
    let mut d = DrawList::new();
    let mut t = Targets::new();
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    t.push_hit(l.map, HudHit::Map);

    let any_flash = m.tabs.iter().any(|tv| {
        tv.flashes()
            && tv
                .flash_start
                .is_some_and(|st| tab_lit(st, m.tick, m.flash_extra))
    });

    if geom::is_portrait(size) {
        let top_bottom = (safe.top + 42).min(h);
        // 1. Full-bleed translucent top status bar (safe-area inset controls)
        let top_bar = Rect::new(0, 0, w, top_bottom);
        d.fill(top_bar, [26, 29, 35, 240]);
        d.fill(Rect::new(0, top_bar.bottom() - 1, w, 1), colour::ACCENT);
        t.push_hit(top_bar, HudHit::Touch(TouchAction::Panel));

        let credit_str = format!("$ {}", m.credits);
        let credit_scale = if font::text_width(&credit_str) * 2 <= l.credits.w {
            2
        } else {
            1
        };
        d.text_left_scaled(l.credits, &credit_str, colour::ACCENT, credit_scale);
        draw_power_bar(&mut d, l.power, m.power, m.meter);

        let radar_btn = Rect::new(l.options.x - 60, safe.top + 3, 56, 36);
        widget::button(
            &mut d,
            radar_btn,
            "Radar",
            hot(radar_btn) || m.compact.radar_open,
            true,
        );
        t.push_hit(radar_btn, HudHit::Touch(TouchAction::ToggleRadar));

        if m.compact.networked {
            let chat_btn = Rect::new(radar_btn.x - 54, safe.top + 3, 50, 36);
            widget::button(&mut d, chat_btn, "Chat", hot(chat_btn), true);
            t.push_hit(chat_btn, HudHit::Touch(TouchAction::OpenChat));
        }

        widget::button(&mut d, l.options, "Menu", hot(l.options), true);
        t.push(l.options, HudHit::Options);

        // 2. Optional floating radar overlay, then touch status overlays (kept clear of radar)
        if m.compact.radar_open {
            draw_radar_overlay(&mut d, &mut t, l.radar, m, radar_image);
        }
        draw_touch_overlays(&mut d, &mut t, l.overlay_map, l.radar, m, hover);

        // 4. Expandable bottom build drawer
        let dock_y = (h - safe.bottom - 50).max(top_bar.bottom());
        if m.compact.drawer_open {
            d.fill(l.bar, [30, 33, 39, 246]);
            d.fill(Rect::new(l.bar.x, l.bar.y, l.bar.w, 1), colour::ACCENT);
            t.push_hit(l.bar, HudHit::Touch(TouchAction::Panel));
            for (r, (mode, sym)) in l.modes.iter().zip(MODE_BUTTONS) {
                if !mode.available(m.deathmatch, m.tick) {
                    symbol_button(&mut d, *r, &sym, false, false);
                    continue;
                }
                let active = m.mode == Some(mode);
                symbol_button(&mut d, *r, &sym, hot(*r) || active, true);
                t.push(*r, HudHit::Mode(mode));
            }
            let rows = l.rows();
            let cols = l.cols;
            let enabled = overflows_cols(m.cameos.len(), rows, cols);
            for (k, (r, label)) in l.scroll.iter().zip(["Up", "Down"]).enumerate() {
                widget::button(&mut d, *r, label, enabled && hot(*r), enabled);
                if enabled {
                    t.push(*r, HudHit::Scroll(if k == 0 { -1 } else { 1 }));
                }
            }
            d.fill(l.grid, colour::BACKDROP);
            let max_s = max_scroll_cols(m.cameos.len(), rows, cols);
            let scroll = m.scroll.min(max_s);
            let first = scroll * cols;
            for (n, c) in m.cameos.iter().enumerate().skip(first).take(rows * cols) {
                let r = l.cameo(n - first);
                let pct = m
                    .compact
                    .hold_progress
                    .and_then(|(idx, p)| (idx == n).then_some(p));
                cameo(&mut d, r, c, hot(r), pct);
                t.push(r, HudHit::Cameo(n));
            }
            let total_rows = m.cameos.len().div_ceil(cols.max(1));
            draw_grid_scrollbar(&mut d, l.grid, scroll, rows, total_rows);
        }

        // 5. Context-sensitive touch action pills right above dock/drawer
        let pills_y = if m.compact.drawer_open {
            (l.bar.y - 44).max(top_bar.bottom() + 4)
        } else {
            (dock_y - 44).max(top_bar.bottom() + 4)
        };
        draw_touch_pills(
            &mut d,
            &mut t,
            l.overlay_map,
            pills_y,
            m,
            false,
            false,
            hover,
        );

        // 6. Persistent full-bleed bottom command dock: [Select] [4 Tabs] [^/v]
        let dock = Rect::new(0, dock_y, w, (h - dock_y).max(0));
        d.fill(dock, [26, 29, 35, 246]);
        d.fill(Rect::new(0, dock.y, w, 1), colour::ACCENT);
        t.push_hit(dock, HudHit::Touch(TouchAction::Panel));
        let box_btn = Rect::new(inner_x + 6, dock_y + 4, 58, 42);
        draw_select_button(&mut d, box_btn, m.compact.box_select, hot(box_btn));
        t.push_hit(box_btn, HudHit::Touch(TouchAction::ToggleBoxSelect));

        for (i, r) in l.tabs.iter().enumerate() {
            let tv = m.tabs[i];
            let lit = tv.flashes()
                && tv
                    .flash_start
                    .is_some_and(|st| tab_lit(st, m.tick, m.flash_extra));
            let active = m.compact.drawer_open && i == m.shown;
            draw_dock_icon_button(
                &mut d,
                *r,
                &TAB_BUTTONS[i],
                TAB_LABELS[i],
                active || lit,
                hot(*r),
                tv.count > 0,
            );
            if tv.count > 0 {
                t.push(*r, HudHit::Tab(i));
            }
        }
        let toggle_btn = Rect::new(inner_r - 50, dock_y + 4, 44, 42);
        let (chev, chev_lbl) = if m.compact.drawer_open {
            (&CHEVRON_DOWN_SYMBOL, "Hide")
        } else {
            (&CHEVRON_UP_SYMBOL, "Build")
        };
        draw_dock_icon_button(
            &mut d,
            toggle_btn,
            chev,
            chev_lbl,
            !m.compact.drawer_open && any_flash,
            hot(toggle_btn),
            true,
        );
        t.push_hit(toggle_btn, HudHit::Touch(TouchAction::ToggleDrawer));
        return (d, t);
    }

    // Compact landscape: collapsible right sidebar or floating top-right HUD pill
    if m.compact.is_drawer_open(size) {
        d.fill(l.bar, [30, 33, 39, 244]);
        d.fill(Rect::new(l.bar.x, 0, 1, l.bar.h), colour::ACCENT);
        t.push_hit(l.bar, HudHit::Touch(TouchAction::Panel));

        let hide = Rect::new(l.bar.x + 6, safe.top + 4, 74, 36);
        widget::button(&mut d, hide, "Hide >", hot(hide), true);
        t.push_hit(hide, HudHit::Touch(TouchAction::ToggleDrawer));

        widget::button(&mut d, l.options, "Menu", hot(l.options), true);
        t.push(l.options, HudHit::Options);

        d.text_centred_med(l.credits, &format!("$ {}", m.credits), colour::ACCENT);
        draw_power_bar(&mut d, l.power, m.power, m.meter);

        for (r, (mode, sym)) in l.modes.iter().zip(MODE_BUTTONS) {
            if !mode.available(m.deathmatch, m.tick) {
                symbol_button(&mut d, *r, &sym, false, false);
                continue;
            }
            let active = m.mode == Some(mode);
            symbol_button(&mut d, *r, &sym, hot(*r) || active, true);
            t.push(*r, HudHit::Mode(mode));
        }
        // 36×36 Radar toggle sits beside the 3 mode buttons (consistent "Radar" label).
        let rbtn = Rect::new(l.modes[2].right() + 4, l.modes[0].y, 36, 36);
        widget::button(
            &mut d,
            rbtn,
            "Radar",
            hot(rbtn) || m.compact.radar_open,
            true,
        );
        t.push_hit(rbtn, HudHit::Touch(TouchAction::ToggleRadar));

        for (i, r) in l.tabs.iter().enumerate() {
            let tv = m.tabs[i];
            let lit = tv.flashes()
                && tv
                    .flash_start
                    .is_some_and(|st| tab_lit(st, m.tick, m.flash_extra));
            let active = i == m.shown;
            let sym = TAB_BUTTONS[i];
            draw_dock_icon_button(
                &mut d,
                *r,
                &sym,
                TAB_LABELS[i],
                active || lit,
                hot(*r),
                tv.count > 0,
            );
            if tv.count > 0 {
                t.push(*r, HudHit::Tab(i));
            }
        }
        d.fill(l.grid, colour::BACKDROP);
        let rows = l.rows();
        let max_s = max_scroll(m.cameos.len(), rows);
        let scroll = m.scroll.min(max_s);
        let first = scroll * 2;
        for (n, c) in m.cameos.iter().enumerate().skip(first).take(rows * 2) {
            let r = l.cameo(n - first);
            let pct = m
                .compact
                .hold_progress
                .and_then(|(idx, p)| (idx == n).then_some(p));
            cameo(&mut d, r, c, hot(r), pct);
            t.push(r, HudHit::Cameo(n));
        }
        let total_rows = m.cameos.len().div_ceil(2);
        draw_grid_scrollbar(&mut d, l.grid, scroll, rows, total_rows);

        if m.compact.radar_open {
            draw_radar_overlay(&mut d, &mut t, l.radar, m, radar_image);
        }
        draw_touch_overlays(&mut d, &mut t, l.overlay_map, l.radar, m, hover);
        draw_touch_pills(
            &mut d,
            &mut t,
            l.overlay_map,
            (l.overlay_map.bottom() - 44).max(l.overlay_map.y + 4),
            m,
            true,
            m.compact.networked,
            hover,
        );
    } else {
        // Collapsed top-right HUD pill (44px tall, 36px buttons, safe-area inset)
        d.fill(l.bar, [26, 29, 35, 238]);
        d.frame(l.bar, colour::ACCENT);
        t.push_hit(l.bar, HudHit::Touch(TouchAction::Panel));
        d.text_left(l.credits, &format!("$ {}", m.credits), colour::ACCENT);
        draw_power_bar(&mut d, l.power, m.power, m.meter);

        let build_btn = Rect::new(l.options.x - 60, l.bar.y + 4, 56, 36);
        widget::button(
            &mut d,
            build_btn,
            "Build",
            hot(build_btn) || any_flash,
            true,
        );
        t.push_hit(build_btn, HudHit::Touch(TouchAction::ToggleDrawer));

        let radar_btn = Rect::new(build_btn.x - 60, l.bar.y + 4, 56, 36);
        widget::button(
            &mut d,
            radar_btn,
            "Radar",
            hot(radar_btn) || m.compact.radar_open,
            true,
        );
        t.push_hit(radar_btn, HudHit::Touch(TouchAction::ToggleRadar));

        if m.compact.networked {
            let chat_btn = Rect::new(radar_btn.x - 54, l.bar.y + 4, 50, 36);
            widget::button(&mut d, chat_btn, "Chat", hot(chat_btn), true);
            t.push_hit(chat_btn, HudHit::Touch(TouchAction::OpenChat));
        }

        widget::button(&mut d, l.options, "Menu", hot(l.options), true);
        t.push(l.options, HudHit::Options);

        if m.compact.radar_open {
            draw_radar_overlay(&mut d, &mut t, l.radar, m, radar_image);
        }
        draw_touch_overlays(&mut d, &mut t, l.overlay_map, l.radar, m, hover);
        draw_touch_pills(
            &mut d,
            &mut t,
            l.overlay_map,
            (l.overlay_map.bottom() - 44).max(l.overlay_map.y + 4),
            m,
            true,
            false,
            hover,
        );
    }
    (d, t)
}

/// Where the drain mark sits inside the power bar, in bands from its inner
/// left edge, for totals `(O, D)` and the supplied extent `supplied`: at
/// ⌊supplied × D / O⌋ when 0 < D < O, none otherwise (with D ≥ O the
/// occupied extent already shows the drain, S-0405 claim 19).
// design: M8 A4 round 7 note 43 (our mark of the drain within the supplied part; the three parts' extents are F4's, unchanged)
pub fn drain_mark((o, d): (i32, i32), supplied: i32) -> Option<i32> {
    (d > 0 && d < o).then(|| (i64::from(supplied) * i64::from(d) / i64::from(o)) as i32)
}

fn cameo(d: &mut DrawList, r: Rect, c: &CameoView, hot: bool, hold_pct: Option<u8>) {
    d.fill(r, colour::RAISED);
    match c.art {
        Some((id, frame, w, h)) => d.sprite(id, frame, r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, r),
        None => {
            // Our placeholder: the type's name on a hatched card, a diagonal
            // line through every pixel whose x + y from the top left corner
            // is a multiple of 6, clipped strictly to the card (design: render (#522)).
            d.hatch(r, 6, 0, colour::PANEL);
            d.text_centred(Rect::new(r.x, r.y + 4, r.w, 12), &c.name, colour::TEXT);
            if matches!(c.entry, Entry::Type(_)) {
                d.text_centred(
                    Rect::new(r.x, r.y + 18, r.w, 12),
                    &format!("${}", c.price),
                    colour::DIM,
                );
            }
        }
    }
    if c.darkened {
        d.fill(r, colour::VEIL);
    }
    if let Some(stage) = c.stage.filter(|_| !c.ready) {
        // The clock overlay (S-0411 claim 8): our look veils the part
        // still to build, from the top, in 55 stages.
        // spec: S-0411 claim 8 (stages 1 … 55)
        let veil = r.h - r.h * stage.clamp(1, 55) / 55;
        d.fill(Rect::new(r.x, r.y, r.w, veil), [0, 0, 0, 120]);
    }
    if let Some(stage) = c.charge {
        // A superweapon's charge (S-0512 claim 16, our look): the same
        // veil over the part still to charge, in 54 stages.
        // spec: S-0512 F3 (clock stages 0 … 53 while charging, 54 when ready)
        let veil = r.h - r.h * stage.clamp(0, 54) / 54;
        d.fill(Rect::new(r.x, r.y, r.w, veil), [0, 0, 0, 120]);
    }
    // spec: S-0411 claims 7 and 8, S-0512 claim 16 (on hold while suspended; otherwise ready; drain-mode types show their state)
    let label = if c.on_hold {
        Some(("ON HOLD", colour::ACCENT))
    } else if c.ready {
        Some(("READY", colour::GOOD))
    } else {
        c.state.map(|s| (s, colour::TEXT))
    };
    // Keep the badges opposite the name: artwork carries it at the foot,
    // while our placeholder has its name and price at the top.
    let inner = r.inset(1);
    let height = 12;
    let y = if c.art.is_some() {
        inner.y
    } else {
        inner.bottom() - height
    };
    let mut label_width = 0;
    if let Some((s, background)) = label {
        label_width = font::text_width(s) + 8;
        let badge = Rect::new(inner.x, y, label_width, height);
        d.fill(badge, background);
        d.text_centred(badge, s, colour::BACKDROP);
    }
    if let Some(q) = c.queued {
        let s = q.to_string();
        let bw = font::text_width(&s) + 6;
        // A wide count gets its own row towards the middle of the card.
        let mut b = Rect::new(inner.right() - bw, y, bw, height);
        if label_width + bw > inner.w {
            b.y += if c.art.is_some() { height } else { -height };
        }
        d.fill(b, colour::BACKDROP);
        d.text(b.x + 3, b.y + 2, s, colour::TEXT, b);
    }
    // Live touch long-press feedback while holding to pause/cancel a build.
    if let Some(pct) = hold_pct.filter(|&p| p >= 20) {
        let pct = i32::from(pct.min(100));
        let fill_w = (r.w - 4) * pct / 100;
        let bar = Rect::new(r.x + 2, r.bottom() - 7, r.w - 4, 5);
        d.fill(bar, [16, 18, 22, 220]);
        d.fill(Rect::new(bar.x, bar.y, fill_w, bar.h), colour::ACCENT);
        if pct >= 30 {
            let hint = if c.on_hold || c.ready {
                "Cancel..."
            } else {
                "Hold..."
            };
            let badge = Rect::new(r.x + 2, r.y + (r.h - 15) / 2, r.w - 4, 15);
            d.fill(badge, [20, 18, 14, 218]);
            d.text_centred(badge, hint, colour::ACCENT);
        }
        d.frame(r, colour::ACCENT);
        d.frame(r.inset(1), colour::ACCENT);
        return;
    }
    d.frame(r, if hot { colour::ACCENT } else { colour::EDGE });
}

/// A pause overlay with the options menu (S-0201 claim 8: no cycle runs
/// while it is open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseHit {
    /// Close the menu.
    Resume,
    /// Speed control step (S-0201 claim 8).
    Speed(i32),
    /// Surrender and keep watching (S-0414 claim 11).
    Surrender,
    /// Surrender, then leave the game (S-0201 claim 15, a network game).
    SurrenderLeave,
    /// Open the settings screen.
    Settings,
    /// Leave to the main menu, sending no order.
    Leave,
}

impl PauseHit {
    /// The label of a leave choice.
    fn leave_label(self) -> &'static str {
        match self {
            Self::Surrender => "Surrender",
            Self::SurrenderLeave => "Surrender and leave",
            _ => "Leave game",
        }
    }
}

/// Draws the options menu over the game. `speed` is the index the speed
/// control shows, or `None` when the menu offers no speed control (S-0201
/// claim 17: once the local house is defeated in a network game). In a
/// network game (`network`) the menu stops nothing (S-0201 claim 15), so
/// its title does not say paused, and it offers no settings screen.
/// `leaves` are the leave choices offered, in order (S-0201 claims 1 and
/// 15): any of [`PauseHit::Surrender`], [`PauseHit::SurrenderLeave`] and
/// [`PauseHit::Leave`].
pub fn pause_view(
    size: (i32, i32),
    speed: Option<u8>,
    network: bool,
    leaves: &[PauseHit],
    hover: Option<Point>,
) -> (DrawList, Targets<PauseHit>) {
    pause_view_safe(size, SafeArea::ZERO, speed, network, leaves, hover)
}

/// [`pause_view`] with safe-area insets for notches and home indicators on
/// mobile viewports.
pub fn pause_view_safe(
    size: (i32, i32),
    safe: SafeArea,
    speed: Option<u8>,
    network: bool,
    leaves: &[PauseHit],
    hover: Option<Point>,
) -> (DrawList, Targets<PauseHit>) {
    let (w, h) = size;
    let mut d = DrawList::new();
    let mut t = Targets::new();
    d.fill(Rect::new(0, 0, w, h), [0, 0, 0, 140]);
    let title = if network {
        "OPTIONS"
    } else {
        "OPTIONS (PAUSED)"
    };
    let hot = |x: Rect| hover.is_some_and(|p| x.contains(p));
    let mut items = vec![(PauseHit::Resume, "Resume")];
    if !network {
        items.push((PauseHit::Settings, "Settings"));
    }
    items.extend(leaves.iter().map(|&l| (l, l.leave_label())));
    if geom::is_compact(size) {
        let inner = safe.clamp_to(size).inset_rect(Rect::new(0, 0, w, h));
        let pw = (inner.w - 20).clamp(240, 324);
        let compact_h = inner.h < 340;
        let btn_h = if compact_h { 36 } else { 42 };
        let gap = if compact_h { 6 } else { 8 };
        let speed_h = if speed.is_some() {
            if compact_h { 36 } else { 40 }
        } else {
            0
        };
        let header_h = if compact_h { 24 } else { 32 };
        let ph = (header_h
            + 12
            + if speed_h > 0 { speed_h + gap } else { 0 }
            + items.len() as i32 * (btn_h + gap)
            + 6)
        .min((inner.h - 10).max(160));
        let r = Rect::new(
            inner.x + (inner.w - pw) / 2,
            inner.y + (inner.h - ph) / 2,
            pw,
            ph,
        );
        let mut y = widget::panel_scaled(&mut d, r, Some(title), if compact_h { 1 } else { 2 }) + 8;
        if let Some(speed) = speed {
            let pos = 6 - speed.min(6);
            let (a, b) = widget::choice_touch(
                &mut d,
                Rect::new(r.x + 12, y, r.w - 24, speed_h),
                "Speed",
                &format!("{} of 7", pos + 1),
                true,
                1,
            );
            t.push_choice(a, PauseHit::Speed(-1), b, PauseHit::Speed(1));
            y += speed_h + gap;
        }
        for (hit, label) in items {
            let br = Rect::new(r.x + 12, y, r.w - 24, btn_h);
            match hit {
                PauseHit::Resume => {
                    let sc = if btn_h >= 40 && pw >= 260 { 2 } else { 1 };
                    widget::button_primary(&mut d, br, label, hot(br), true, sc);
                }
                PauseHit::Leave | PauseHit::Surrender | PauseHit::SurrenderLeave => {
                    widget::button_quiet(&mut d, br, label, hot(br), true);
                }
                _ => {
                    widget::button_scaled(&mut d, br, label, hot(br), true, 1);
                }
            }
            t.push(br, hit);
            y += btn_h + gap;
        }
        return (d, t);
    }
    let r = Rect::new((w - 240) / 2, (h - 186) / 2, 240, 186);
    widget::panel(&mut d, r, Some(title));
    if let Some(speed) = speed {
        // spec: S-0201 claim 8 (control position p sets index 6 − p)
        let pos = 6 - speed.min(6);
        let (a, b) = widget::choice(
            &mut d,
            Rect::new(r.x + 10, r.y + 26, 220, 16),
            "Speed",
            &format!("{} of 7", pos + 1),
            true,
        );
        t.push_choice(a, PauseHit::Speed(-1), b, PauseHit::Speed(1));
    }
    let mut y = r.y + 50;
    for (hit, label) in items {
        let br = Rect::new(r.x + 30, y, 180, 20);
        widget::button(&mut d, br, label, hot(br), true);
        t.push(br, hit);
        y += 26;
    }
    (d, t)
}

/// The new game-speed index after a step of the options menu's control
/// (S-0201 claim 8).
pub fn step_speed(speed: u8, d: i32) -> u8 {
    // spec: S-0201 claim 8 (index 6 − p for control position p, 0 slowest to 6 fastest)
    let pos = (6 - i32::from(speed.min(6)) + d).clamp(0, 6);
    (6 - pos) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Prim;
    use glasnost_sim::rules::Kind;

    fn cameo_view(i: u32) -> CameoView {
        CameoView {
            entry: Entry::Type(TypeRef {
                kind: Kind::Building,
                index: i,
            }),
            name: format!("T{i}"),
            price: 100,
            darkened: false,
            stage: None,
            ready: false,
            on_hold: false,
            queued: None,
            art: None,
            charge: None,
            state: None,
        }
    }

    #[test]
    fn layout_fits_the_radar_and_stacks_downwards() {
        let l = Layout::new((1024, 768));
        // spec: S-0410 Constants (radar 140 × 108)
        assert_eq!((l.radar.w, l.radar.h), (140, 108));
        assert_eq!(l.map, Rect::new(0, 0, 1024 - SIDEBAR_W, 768));
        assert!(l.credits.y >= l.radar.bottom());
        assert!(l.tabs[0].y > l.modes[0].bottom());
        assert!(l.grid.y > l.tabs[0].bottom());
        assert!(l.scroll[0].bottom() <= 768);
        assert!(l.rows() >= 1);
        for r in l.tabs.iter().chain(&l.modes) {
            assert!(l.bar.intersect(r) == *r, "{r:?} inside the bar");
        }
    }

    #[test]
    fn icons_hit_in_the_grid_with_scrolling() {
        let mut m = HudModel::default();
        m.tabs[0].count = 30;
        m.cameos = (0..30).map(cameo_view).collect();
        let size = (800, 600);
        let l = Layout::new(size);
        let (_, t) = view(&m, size, None, None);
        assert_eq!(t.hit(l.cameo(0).centre()), Some(HudHit::Cameo(0)));
        assert_eq!(t.hit(l.cameo(3).centre()), Some(HudHit::Cameo(3)));
        m.scroll = 2;
        let (_, t) = view(&m, size, None, None);
        assert_eq!(t.hit(l.cameo(0).centre()), Some(HudHit::Cameo(4)));
        m.scroll = 99;
        let (_, t) = view(&m, size, None, None);
        let last_first = max_scroll(30, l.rows()) * 2;
        assert_eq!(t.hit(l.cameo(0).centre()), Some(HudHit::Cameo(last_first)));
        assert_eq!(t.hit(Point::new(10, 10)), Some(HudHit::Map));
        assert_eq!(t.hit(l.modes[0].centre()), Some(HudHit::Mode(Mode::Sell)));
        // A tab without icons is not a target.
        assert_eq!(t.hit(l.tabs[2].centre()), None);
        assert_eq!(t.hit(l.tabs[0].centre()), Some(HudHit::Tab(0)));
    }

    #[test]
    fn tab_flash_follows_its_start_tick() {
        // spec: S-0411 claim 11 (start at t = 23, r = 3: initial lit iff ⌊t/10⌋ + 1 even, so unlit; first toggle in tick t + 19 − r = 39)
        assert!(!tab_lit(23, 23, true));
        assert!(!tab_lit(23, 38, true));
        assert!(tab_lit(23, 39, true));
        // spec: S-0411 claim 11 (later toggles 10 ticks apart: u lit iff ⌊(u + 1)/10⌋ even)
        assert!(tab_lit(23, 48, true));
        assert!(!tab_lit(23, 49, true));
        // An even ⌊t/10⌋ starts unlit for 20 − r updates.
        assert!(!tab_lit(40, 40, true));
        assert!(!tab_lit(40, 58, true));
        assert!(tab_lit(40, 59, true));
        // spec: S-0411 Edge cases (quirks.tab_flash_initial_extra_period off: initial lit iff ⌊t/10⌋ even, toggle in tick t + 9 − r)
        assert!(tab_lit(23, 23, false));
        assert!(tab_lit(23, 28, false));
        assert!(!tab_lit(23, 29, false));
        assert!(tab_lit(23, 39, false));
        // The drawn tab follows the flash state.
        let mut m = HudModel {
            flash_extra: true,
            ..HudModel::default()
        };
        m.tabs[0] = TabView {
            count: 1,
            waiting: true,
            flash_start: Some(23),
            sw_ready: false,
        };
        m.shown = 1;
        let look = |m: &HudModel| view(m, (800, 600), None, None).0;
        m.tick = 23;
        let a = look(&m);
        m.tick = 38;
        assert_eq!(look(&m), a);
        m.tick = 39;
        assert_ne!(look(&m), a);
        m.tick = 49;
        assert_eq!(look(&m), a);
    }

    #[test]
    fn options_speed_steps_through_the_seven_indices() {
        // spec: S-0201 claim 8 (index 6 − p)
        assert_eq!(step_speed(6, 1), 5);
        assert_eq!(step_speed(0, 1), 0);
        assert_eq!(step_speed(0, -1), 1);
        assert_eq!(step_speed(6, -1), 6);
        let skirmish = [PauseHit::Surrender, PauseHit::Leave];
        let (d, t) = pause_view((800, 600), Some(4), false, &skirmish, None);
        assert!(d.texts().contains(&"3 of 7"));
        assert!(d.texts().contains(&"OPTIONS (PAUSED)"));
        let r = t.rect_of(&PauseHit::Resume).unwrap();
        assert_eq!(t.hit(r.centre()), Some(PauseHit::Resume));
        assert!(t.rect_of(&PauseHit::Settings).is_some());
        let (d, t) = pause_view((800, 600), Some(4), true, &[PauseHit::Leave], None);
        assert!(t.rect_of(&PauseHit::Settings).is_none());
        assert!(
            d.texts().contains(&"OPTIONS"),
            "a network menu stops nothing"
        );
        assert!(t.rect_of(&PauseHit::Speed(1)).is_some());
    }

    // spec: S-0201 claim 17 (no speed control once the local house is defeated in a network game; the view draws none when given none)
    #[test]
    fn options_menu_without_the_speed_control() {
        for network in [false, true] {
            let (d, t) = pause_view((800, 600), None, network, &[PauseHit::Leave], None);
            assert!(!d.texts().iter().any(|x| x.ends_with("of 7")));
            assert!(t.rect_of(&PauseHit::Speed(1)).is_none());
            assert!(t.rect_of(&PauseHit::Speed(-1)).is_none());
            assert!(t.rect_of(&PauseHit::Resume).is_some());
        }
    }

    // spec: S-0201 claim 15 (a network game's two choices that send the surrender order, one leaving and one keeping the player watching; otherwise a leave only)
    #[test]
    fn options_menu_offers_the_leave_choices_it_is_given() {
        let both = [PauseHit::Surrender, PauseHit::SurrenderLeave];
        let (d, t) = pause_view((800, 600), Some(3), true, &both, None);
        assert!(d.texts().contains(&"Surrender"));
        assert!(d.texts().contains(&"Surrender and leave"));
        assert!(t.rect_of(&PauseHit::Leave).is_none());
        let (d, t) = pause_view((800, 600), None, true, &[PauseHit::Leave], None);
        assert!(d.texts().contains(&"Leave game"));
        assert!(t.rect_of(&PauseHit::Surrender).is_none());
        assert!(t.rect_of(&PauseHit::SurrenderLeave).is_none());
    }

    #[test]
    fn shown_tab_falls_back_to_the_first_with_icons() {
        use glasnost_sim::load;
        let w = load::new_game(
            glasnost_ai::fixture::rules(),
            &glasnost_ai::fixture::map(),
            glasnost_ai::fixture::catalogue(),
            &glasnost_ai::fixture::setup(1),
        )
        .unwrap();
        let h = HouseId(0);
        let icons = &w.houses[0].econ.tech.icons;
        let first = icons.iter().position(|v| !v.is_empty());
        // spec: S-0411 claim 2 (switch to the first tab with icons)
        for (cur, tab) in icons.iter().enumerate() {
            let s = shown_tab(&w, h, cur);
            if tab.is_empty() {
                assert_eq!(Some(s), first.or(Some(cur)));
            } else {
                assert_eq!(s, cur);
            }
        }
    }

    /// design: render (#121) (the model reads each tab's icons once): the
    /// shown tab, every tab button and the shown tab's icons as
    /// [`shown_tab`] and [`entries`] give them, for every current tab, one
    /// past the tabs included, and for a house the world does not have.
    #[test]
    fn render_perf_121_the_model_follows_the_entries() {
        use glasnost_sim::load;
        use glasnost_sim::superweapons::charge;
        let mut w = load::new_game(
            glasnost_ai::fixture::rules(),
            &glasnost_ai::fixture::map(),
            glasnost_ai::fixture::catalogue(),
            &glasnost_ai::fixture::setup(1),
        )
        .unwrap();
        // Icons on the first and third tabs of house 0, none on the others.
        for (tab, n) in [(0, 5), (2, 3)] {
            w.houses[0].econ.tech.icons[tab] = (0..n)
                .map(|i| glasnost_sim::econ::tech::Icon {
                    t: TypeRef {
                        kind: Kind::Vehicle,
                        index: i,
                    },
                    cost: 0,
                })
                .collect();
        }
        let w = w;
        let name = |t: TypeRef| format!("{:?}{}", t.kind, t.index);
        for h in [HouseId(0), HouseId(1), HouseId(200)] {
            for cur in 0..TABS + 2 {
                let m = model(&w, h, cur, 7, &name, &|_| None);
                assert_eq!(m.shown, shown_tab(&w, h, cur), "house {h:?}, tab {cur}");
                let real = w.houses.get(usize::from(h.0)).is_some();
                for (i, tv) in m.tabs.iter().enumerate() {
                    let es = entries(&w, h, i);
                    let want = if real {
                        TabView {
                            count: es.len(),
                            waiting: i < 2
                                && es.iter().any(|e| {
                                    matches!(e, Entry::Type(t) if sidebar::icon_state(&w, h, *t).is_some_and(|s| s.ready))
                                }),
                            flash_start: None,
                            sw_ready: es.iter().any(|e| {
                                matches!(e, Entry::Superweapon(k) if charge::flashing(&w, h, *k))
                            }),
                        }
                    } else {
                        TabView::default()
                    };
                    assert_eq!(*tv, want, "house {h:?}, tab {cur}, button {i}");
                }
                let shown: Vec<Entry> = if real {
                    entries(&w, h, m.shown)
                } else {
                    Vec::new()
                };
                let got: Vec<Entry> = m.cameos.iter().map(|c| c.entry).collect();
                assert_eq!(got, shown, "house {h:?}, tab {cur}");
                for c in &m.cameos {
                    if let Entry::Type(t) = c.entry {
                        assert_eq!(c.name, name(t));
                    }
                }
            }
        }
    }

    /// design: render (#121) ([`tabs`], the client's per-tick read): the
    /// model's tab buttons, for a house with icons, one without and one the
    /// world does not have.
    #[test]
    fn render_perf_121_the_tabs_are_the_models() {
        use glasnost_sim::load;
        let mut w = load::new_game(
            glasnost_ai::fixture::rules(),
            &glasnost_ai::fixture::map(),
            glasnost_ai::fixture::catalogue(),
            &glasnost_ai::fixture::setup(1),
        )
        .unwrap();
        w.houses[0].econ.tech.icons[2] = (0..4)
            .map(|i| glasnost_sim::econ::tech::Icon {
                t: TypeRef {
                    kind: Kind::Vehicle,
                    index: i,
                },
                cost: 0,
            })
            .collect();
        for h in [HouseId(0), HouseId(1), HouseId(200)] {
            let m = model(&w, h, 0, 0, &|_| String::new(), &|_| None);
            assert_eq!(tabs(&w, h), m.tabs, "house {h:?}");
        }
        assert_eq!(tabs(&w, HouseId(0))[2].count, 4);
    }

    #[test]
    fn view_box_lines_keep_the_edges_on_the_image_and_clip_them() {
        let image = Rect::new(10, 20, 100, 50);
        let at = Point::new(1000, 0);
        // spec: S-0410 claim 11 (the view outline is drawn over the radar map)
        let inside = ViewBox {
            image,
            edges: (20, 30, 40, 50),
        };
        let lines = view_box_lines(inside, at);
        assert_eq!(lines.len(), 4);
        assert!(lines.contains(&((1020, 30), (1040, 30))));
        assert!(lines.contains(&((1040, 30), (1040, 50))));
        // A view past the image's left and top: those edges are left out,
        // the others are cut at the image's border.
        let corner = ViewBox {
            image,
            edges: (0, 0, 40, 50),
        };
        let lines = view_box_lines(corner, at);
        assert_eq!(
            lines,
            vec![((1010, 50), (1040, 50)), ((1040, 20), (1040, 50))]
        );
        // Wholly off the image: nothing.
        let off = ViewBox {
            image,
            edges: (200, 0, 300, 10),
        };
        assert!(view_box_lines(off, at).is_empty());
        // Drawn over the radar map only while the radar shows.
        let lines = |m: &HudModel| {
            let d = view(m, (800, 600), Some(1), None).0;
            d.prims
                .iter()
                .filter(|p| matches!(p, Prim::Line { rgba, .. } if *rgba == VIEW_BOX_INK))
                .count()
        };
        let mut m = HudModel {
            view_box: Some(inside),
            ..HudModel::default()
        };
        assert_eq!(lines(&m), 0, "no radar, no outline");
        m.radar = true;
        assert_eq!(lines(&m), 4);
    }

    /// spec: S-0411 claims 20 and 21 (the icon tips are the client's, in the game font over the
    /// sidebar): the sidebar draws no tip of its own over a hovered icon
    #[test]
    fn a_hovered_icon_draws_no_tip_here() {
        let m = HudModel {
            cameos: vec![cameo_view(0), cameo_view(1)],
            ..HudModel::default()
        };
        let texts = |m: &HudModel, hover| {
            view(m, (800, 600), None, hover)
                .0
                .texts()
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let l = Layout::new((800, 600));
        let over = l.cameo(0);
        let t = texts(&m, Some(Point::new(over.x + 2, over.y + 2)));
        // Only the placeholder cards' names.
        assert_eq!(t.iter().filter(|s| *s == "T0").count(), 1);
        assert_eq!(t, texts(&m, None));
    }

    /// spec: S-0411 Terms (Slot: the shown places of the strip, filled or empty; Tip area: the
    /// sidebar's whole width from below the radar panel to the bottom edge); design: the slots
    /// tile the strip with the gaps, and our tip area starts below the radar's frame
    #[test]
    fn s0411_terms_slots_and_tip_area() {
        for size in [(800, 600), (1024, 768), (640, 480)] {
            let l = Layout::new(size);
            let n = l.rows() * 2;
            for k in 0..n {
                let r = l.cameo(k);
                assert_eq!(l.slot_at(r.centre()), Some(k));
                assert_eq!(l.slot_at(Point::new(r.x, r.y)), Some(k));
                // The gap below a cell, and between the columns, is its slot's.
                assert_eq!(l.slot_at(Point::new(r.x, r.bottom() + 1)), Some(k));
                if k % 2 == 0 {
                    assert_eq!(l.slot_at(Point::new(r.right() + 1, r.y)), Some(k));
                }
            }
            // Below the last shown row, or off the strip: no slot.
            let last = l.cameo(n - 1);
            assert_eq!(l.slot_at(Point::new(last.x, last.y + CAMEO.1 + 4)), None);
            assert_eq!(l.slot_at(Point::new(l.grid.x - 1, l.grid.y)), None);
            let a = l.tip_area();
            assert_eq!((a.x, a.w), (l.bar.x, l.bar.w));
            assert_eq!(a.y, l.radar.bottom() + 1);
            assert_eq!(a.bottom(), l.bar.bottom());
            assert!(a.contains(l.grid.centre()) && a.contains(l.power.centre()));
            assert!(!a.contains(l.radar.centre()));
        }
    }

    // design: M8 A4 round 7 note 41 (symbols of our own on the command and tab buttons; Q-2238); S-0411 claim 22 (their tips: the client's)
    #[test]
    fn command_and_tab_buttons_show_symbols() {
        for s in [
            SELL_SYMBOL,
            REPAIR_SYMBOL,
            POWER_SYMBOL,
            BUILDINGS_SYMBOL,
            DEFENCES_SYMBOL,
            INFANTRY_SYMBOL,
            VEHICLES_SYMBOL,
        ] {
            assert!(s.iter().all(|r| r.len() == SYMBOL.0 as usize));
            assert!(s.iter().all(|r| r.bytes().all(|b| b == b'#' || b == b'.')));
        }
        let mut m = HudModel::default();
        m.tabs[0].count = 1;
        let size = (800, 600);
        let l = Layout::new(size);
        let texts = |m: &HudModel, hover| {
            view(m, size, None, hover)
                .0
                .texts()
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let plain = texts(&m, None);
        for name in ["Sell", "Repair", "Power on/off", "Buildings", "Vehicles"] {
            assert!(!plain.contains(&name.to_string()), "{name} not as a label");
        }
        // Each button draws its symbol inside its rectangle, dimmed on a tab without icons.
        let (d, _) = view(&m, size, None, None);
        let inks_in = |r: Rect| {
            d.prims
                .iter()
                .filter_map(|p| match p {
                    Prim::Fill { rect, rgba } if r.intersect(rect) == *rect && rect.h == 1 => {
                        Some(*rgba)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for r in l.modes.iter().chain(&l.tabs[..1]) {
            assert!(inks_in(*r).iter().filter(|c| **c == colour::TEXT).count() >= 11);
        }
        assert!(
            inks_in(l.tabs[3])
                .iter()
                .filter(|c| **c == colour::DIM)
                .count()
                >= 11
        );
        // The hit targets are kept.
        let (_, t) = view(&m, size, None, None);
        assert_eq!(t.hit(l.modes[1].centre()), Some(HudHit::Mode(Mode::Repair)));
        assert_eq!(t.hit(l.tabs[0].centre()), Some(HudHit::Tab(0)));
        // A rest on a button draws no name here: its tip is the client's (S-0411 claim 22).
        assert_eq!(texts(&m, Some(l.modes[1].centre())), plain);
        assert_eq!(texts(&m, Some(l.tabs[3].centre())), plain);
    }

    // spec: S-0411 claim 19 (the frame tables: the first matching row, top to bottom)
    #[test]
    fn claim19_the_frame_tables() {
        // A tab: unavailable 2 whatever else; lit and shown 4; lit 3; shown 1; else 0.
        for lit in [false, true] {
            for shown in [false, true] {
                assert_eq!(tab_frame(true, lit, shown), 2);
            }
        }
        assert_eq!(tab_frame(false, true, true), 4);
        assert_eq!(tab_frame(false, true, false), 3);
        assert_eq!(tab_frame(false, false, true), 1);
        assert_eq!(tab_frame(false, false, false), 0);
        // Sell and repair: active 1, else 0.
        assert_eq!(mode_frame(true), 1);
        assert_eq!(mode_frame(false), 0);
        // Scroll: disabled 2, even while pressed; pressed with the pointer over it 1; else 0.
        assert_eq!(scroll_frame(true, true), 2);
        assert_eq!(scroll_frame(true, false), 2);
        assert_eq!(scroll_frame(false, true), 1);
        assert_eq!(scroll_frame(false, false), 0);
    }

    /// Synthetic button images: file *k* has id `900 + k`, the frames of
    /// `frames` and the canvas `size`.
    fn art(size: (i32, i32), frames: u32) -> ButtonArt {
        let image = |k: u32| {
            Some(ButtonImage {
                id: 900 + k,
                size,
                frames,
            })
        };
        ButtonArt {
            sell: image(0),
            repair: image(1),
            tabs: [image(2), image(3), image(4), image(5)],
            scroll: [image(6), image(7)],
        }
    }

    fn sprites(d: &DrawList) -> Vec<(u32, u32, i32, i32)> {
        d.prims
            .iter()
            .filter_map(|p| match p {
                Prim::Sprite {
                    id, frame, x, y, ..
                } => Some((*id, *frame, *x, *y)),
                _ => None,
            })
            .collect()
    }

    fn frame_of(d: &DrawList, id: u32) -> Option<u32> {
        sprites(d).into_iter().find(|s| s.0 == id).map(|s| s.1)
    }

    // design: S-0411 claim 19 (Layout: without images every rectangle is our earlier layout's)
    #[test]
    fn claim19_layout_without_images_is_our_earlier_layout() {
        for (w, h) in [(800, 600), (1024, 768), (640, 400)] {
            let l = Layout::with_buttons((w, h), &ButtonArt::default());
            assert_eq!(l, Layout::new((w, h)));
            let x = w - SIDEBAR_W + 14;
            let my = 22 + 108 + 4 + 14 + 2 + 8 + 6;
            for i in 0..3 {
                assert_eq!(l.modes[i as usize], Rect::new(x + i * 48, my, 44, 18));
            }
            let ty = my + 22;
            for i in 0..4 {
                assert_eq!(l.tabs[i as usize], Rect::new(x + i * 36, ty, 32, 18));
            }
            let gy = ty + 24;
            let rows = ((h - gy - 26) / (CAMEO.1 + 4)).max(1);
            assert_eq!(l.grid, Rect::new(x, gy, 140, rows * (CAMEO.1 + 4)));
            let sy = l.grid.bottom() + 2;
            assert_eq!(
                l.scroll,
                [Rect::new(x, sy, 68, 18), Rect::new(x + 72, sy, 68, 18)]
            );
        }
    }

    // design: S-0411 claim 19 (Layout: an image's canvas is its cell, each row centred in the sidebar)
    #[test]
    fn claim19_layout_with_images_takes_their_canvases() {
        let size = (800, 600);
        // (canvas, the power button on a line of its own, the tabs on more than one line)
        for (cell, power_own_row, tabs_wrap) in [
            ((30, 14), false, false),
            ((50, 30), false, true),
            ((70, 26), false, true),
            ((72, 26), true, true),
            ((200, 20), true, true),
        ] {
            let a = art(cell, 0b11111);
            let l = Layout::with_buttons(size, &a);
            let cells = [l.modes[0], l.modes[1]]
                .into_iter()
                .chain(l.tabs)
                .chain(l.scroll);
            for r in cells.clone() {
                // A canvas wider than the sidebar is narrowed to it.
                assert_eq!((r.w, r.h), (cell.0.min(SIDEBAR_W), cell.1), "{r:?}");
            }
            assert_eq!(l.tabs[3].y > l.tabs[0].y, tabs_wrap);
            let all: Vec<Rect> = cells.chain([l.modes[2]]).collect();
            for (i, r) in all.iter().enumerate() {
                assert!(l.bar.intersect(r) == *r, "{r:?} inside the bar");
                for s in &all[i + 1..] {
                    assert!(
                        r.intersect(s).w <= 0 || r.intersect(s).h <= 0,
                        "{r:?} {s:?}"
                    );
                }
            }
            // The power button keeps our symbol's room, beside them or on its own row.
            assert!(l.modes[2].w >= POWER_MIN_W);
            assert_eq!(l.modes[2].y >= l.modes[0].bottom(), power_own_row);
            // The rows stack downwards and the grid holds whole rows of icons.
            assert!(l.tabs[0].y >= l.modes[2].bottom());
            assert!(l.grid.y > l.tabs[0].bottom());
            assert_eq!(l.grid.h, l.rows() as i32 * (CAMEO.1 + 4));
            assert!(l.scroll[0].y > l.grid.bottom());
            assert!(l.scroll[1].bottom() <= size.1);
        }
    }

    // spec: S-0411 claim 19 (each button draws the frame of its state; the power button has no image)
    #[test]
    fn claim19_the_view_draws_each_buttons_frame() {
        let size = (800, 600);
        let mut m = HudModel {
            buttons: art((40, 20), 0b11111),
            flash_extra: true,
            ..HudModel::default()
        };
        // Tab 0 shown, tab 1 lit, tabs 2 and 3 without icons.
        m.tabs[0].count = 30;
        m.tabs[1] = TabView {
            count: 1,
            waiting: true,
            flash_start: Some(23),
            sw_ready: false,
        };
        m.tick = 39; // spec: S-0411 claim 11 (start 23: lit from tick 39)
        m.cameos = (0..30).map(cameo_view).collect();
        let (d, _) = view(&m, size, None, None);
        assert_eq!(frame_of(&d, 900), Some(0), "sell, no mode");
        assert_eq!(frame_of(&d, 901), Some(0), "repair, no mode");
        assert_eq!(frame_of(&d, 902), Some(1), "shown");
        assert_eq!(frame_of(&d, 903), Some(3), "lit");
        assert_eq!(frame_of(&d, 904), Some(2), "unavailable");
        assert_eq!(frame_of(&d, 905), Some(2), "unavailable");
        assert_eq!(frame_of(&d, 906), Some(0), "scroll up, enabled");
        assert_eq!(frame_of(&d, 907), Some(0), "scroll down, enabled");
        assert_eq!(sprites(&d).len(), 8, "no image for the power button");
        m.shown = 1;
        m.mode = Some(Mode::Repair);
        m.scroll_pressed = Some(1);
        let (d, _) = view(&m, size, None, None);
        assert_eq!(frame_of(&d, 900), Some(0));
        assert_eq!(frame_of(&d, 901), Some(1), "repair mode active");
        assert_eq!(
            frame_of(&d, 902),
            Some(0),
            "available, neither lit nor shown"
        );
        assert_eq!(frame_of(&d, 903), Some(4), "lit and shown");
        assert_eq!(frame_of(&d, 906), Some(0));
        assert_eq!(
            frame_of(&d, 907),
            Some(1),
            "pressed with the pointer over it"
        );
        // All icons fit: both scroll buttons disabled, frame 2 even while pressed.
        m.cameos.truncate(2);
        m.mode = Some(Mode::Sell);
        let (d, t) = view(&m, size, None, None);
        assert_eq!(frame_of(&d, 900), Some(1), "sell mode active");
        assert_eq!(frame_of(&d, 901), Some(0));
        assert_eq!(frame_of(&d, 906), Some(2));
        assert_eq!(frame_of(&d, 907), Some(2));
        // The image is centred in its cell, and the hit targets are kept.
        let l = Layout::with_buttons(size, &m.buttons);
        let s = sprites(&d).into_iter().find(|s| s.0 == 900).unwrap();
        assert_eq!((s.2, s.3), (l.modes[0].x, l.modes[0].y));
        assert_eq!(t.hit(l.modes[0].centre()), Some(HudHit::Mode(Mode::Sell)));
        assert_eq!(t.hit(l.modes[2].centre()), Some(HudHit::Mode(Mode::Power)));
        assert_eq!(t.hit(l.tabs[1].centre()), Some(HudHit::Tab(1)));
    }

    // spec: S-0411 claim 19 (a resting pointer changes no frame; a press shows only on a scroll button with the pointer over it)
    #[test]
    fn claim19_hover_changes_no_frame() {
        let size = (800, 600);
        let mut m = HudModel {
            buttons: art((40, 20), 0b11111),
            ..HudModel::default()
        };
        m.tabs[0].count = 30;
        m.cameos = (0..30).map(cameo_view).collect();
        let l = Layout::with_buttons(size, &m.buttons);
        let plain = sprites(&view(&m, size, None, None).0);
        for r in l.modes.iter().chain(&l.tabs).chain(&l.scroll) {
            let (d, _) = view(&m, size, None, Some(r.centre()));
            assert_eq!(sprites(&d), plain, "hover over {r:?}");
        }
        // The button's tip is the client's (S-0411 claim 22): hover draws no name here.
        let (d, _) = view(&m, size, None, Some(l.modes[0].centre()));
        assert_eq!(d.texts(), view(&m, size, None, None).0.texts());
    }

    // spec: S-0411 claim 19 (a file or frame that cannot be resolved: our own symbol, for that state only)
    #[test]
    fn claim19_a_missing_frame_falls_back_to_the_symbol() {
        let size = (800, 600);
        // Only frame 0 of every file.
        let mut m = HudModel {
            buttons: art((40, 20), 0b1),
            ..HudModel::default()
        };
        m.tabs[0].count = 1;
        m.tabs[1].count = 1;
        m.shown = 1;
        let l = Layout::with_buttons(size, &m.buttons);
        let ink_rows_in = |d: &DrawList, r: Rect| {
            d.prims
                .iter()
                .filter(|p| {
                    matches!(p, Prim::Fill { rect, .. } if r.intersect(rect) == *rect && rect.h == 1)
                })
                .count()
        };
        let (d, _) = view(&m, size, None, None);
        assert_eq!(frame_of(&d, 900), Some(0), "sell at rest has its frame");
        assert_eq!(frame_of(&d, 902), Some(0), "tab 0 at rest has its frame");
        assert_eq!(frame_of(&d, 903), None, "tab 1 shown: frame 1 missing");
        assert!(ink_rows_in(&d, l.tabs[1]) >= 11, "our symbol instead");
        assert_eq!(frame_of(&d, 904), None, "unavailable: frame 2 missing");
        assert_eq!(ink_rows_in(&d, l.tabs[0]), 0, "no symbol over an image");
        m.mode = Some(Mode::Sell);
        let (d, _) = view(&m, size, None, None);
        assert_eq!(frame_of(&d, 900), None, "sell active: frame 1 missing");
        assert!(ink_rows_in(&d, l.modes[0]) >= 11);
        assert_eq!(frame_of(&d, 901), Some(0), "repair unaffected");
        // No images at all: every button is ours, no sprite drawn.
        m.buttons = ButtonArt::default();
        let (d, _) = view(&m, size, None, None);
        assert!(sprites(&d).is_empty());
    }

    // spec: S-0405 claim 19 and F4 (the three parts' extents are unchanged); design: M8 A4 round 7 note 43 (a drain mark within the supplied part while 0 < D < O); S-0411 claim 22 (the totals: the power meter's tip)
    #[test]
    fn the_power_bar_marks_the_drain() {
        assert_eq!(drain_mark((100, 50), 120), Some(60));
        assert_eq!(drain_mark((300, 25), 120), Some(10));
        assert_eq!(drain_mark((100, 0), 120), None, "no drain");
        assert_eq!(drain_mark((100, 100), 120), None, "all of it used");
        assert_eq!(drain_mark((0, 25), 0), None, "short of power");
        let size = (800, 600);
        let l = Layout::new(size);
        let m = HudModel {
            power: (200, 50),
            meter: [100, 0, 0],
            ..HudModel::default()
        };
        let (d, _) = view(&m, size, None, None);
        let mark = Rect::new(l.power.x + 1 + 25, l.power.y, 1, l.power.h);
        assert!(d.prims.contains(&Prim::Fill {
            rect: mark,
            rgba: colour::TEXT
        }));
        let parts: Vec<Rect> = d
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Fill { rect, rgba } if *rgba == colour::GOOD => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(
            parts,
            [Rect::new(l.power.x + 1, l.power.y + 1, 100, l.power.h - 2)]
        );
        // The totals are the power meter's tip (S-0411 claim 22), the client's: none here.
        let hovered = view(&m, size, None, Some(l.power.centre())).0;
        assert_eq!(hovered.texts(), d.texts());
    }

    #[test]
    fn countdown_time_switches_to_hours_at_an_hour() {
        // spec: S-0512 claim 18 (hours, minutes and seconds when s is an hour or more, minutes and seconds otherwise)
        assert_eq!(countdown_time(0), "0:00");
        assert_eq!(countdown_time(59), "0:59");
        assert_eq!(countdown_time(60), "1:00");
        assert_eq!(countdown_time(3599), "59:59");
        assert_eq!(countdown_time(3600), "1:00:00");
        assert_eq!(countdown_time(3661), "1:01:01");
    }

    #[test]
    fn countdown_at_zero_blinks_once_a_real_second() {
        let map = Rect::new(0, 0, 800, 600);
        let row = |seconds| CountdownRow {
            name: "Bolt".into(),
            colour: [200, 0, 0],
            seconds,
        };
        // spec: S-0512 claim 18 (at s = 0 the time text blinks, changing state once per second of real time; the name stays)
        assert!(countdown_blink_on(0) && countdown_blink_on(999));
        assert!(!countdown_blink_on(1000) && !countdown_blink_on(1999));
        assert!(countdown_blink_on(2000));
        let on = countdown_view(&[row(0)], map, 0);
        let off = countdown_view(&[row(0)], map, 1500);
        assert!(on.texts().contains(&"0:00"));
        assert!(!off.texts().contains(&"0:00"));
        assert!(off.texts().contains(&"Bolt "));
        // A running countdown never blinks.
        assert!(
            countdown_view(&[row(5)], map, 1500)
                .texts()
                .contains(&"0:05")
        );
        // spec: S-0512 claim 18 (rows in grant order)
        let two = countdown_view(
            &[
                row(5),
                CountdownRow {
                    name: "Rain".into(),
                    ..row(7)
                },
            ],
            map,
            0,
        );
        let t = two.texts();
        let (a, b) = (
            t.iter().position(|s| *s == "Bolt ").unwrap(),
            t.iter().position(|s| *s == "Rain ").unwrap(),
        );
        assert!(a < b);
    }

    /// spec: S-0411 claims 7 and 8. Keep the state and count legible together,
    /// clear of the picture's caption or the placeholder's name and price.
    #[test]
    fn cameo_badges_leave_the_caption_clear() {
        let r = Rect::new(14, 300, CAMEO.0, CAMEO.1);
        for art in [Some((1, 0, 60, 48)), None] {
            for (ready, label, count) in [(true, "READY", 2), (false, "ON HOLD", 123)] {
                let c = CameoView {
                    art,
                    ready,
                    on_hold: !ready,
                    queued: Some(count),
                    ..cameo_view(1)
                };
                let mut d = DrawList::new();
                cameo(&mut d, r, &c, true, None);
                let badge = |s: &str| {
                    d.prims
                        .iter()
                        .find_map(|p| match p {
                            Prim::Text { text, clip, .. } if text == s => Some(*clip),
                            _ => None,
                        })
                        .unwrap()
                };
                let status = badge(label);
                let number = badge(&count.to_string());
                assert!(status.intersect(&number).is_empty());
                for b in [status, number] {
                    assert_eq!(b.intersect(&r.inset(1)), b);
                    if art.is_some() {
                        assert!(b.bottom() <= r.bottom() - 16);
                    } else {
                        assert!(b.y >= r.y + 27);
                    }
                }
            }
        }
    }

    /// design: render (#522): a cameo without art is our hatched card: its diagonal lines, one
    /// every 6 pixels of x + y from its top left corner, stay inside the cameo, so none reaches the
    /// battlefield or a neighbouring cameo; every hatched pixel inside it is still drawn.
    #[test]
    fn a_placeholder_cameos_hatching_stays_inside_it() {
        for r in [
            Rect::new(14, 300, CAMEO.0, CAMEO.1),
            Rect::new(86, 356, CAMEO.0, CAMEO.1),
            Rect::new(0, 0, 9, 20),
            Rect::new(5, 7, 20, 9),
        ] {
            let mut d = DrawList::new();
            cameo(&mut d, r, &cameo_view(1), false, None);
            let mut drawn = std::collections::BTreeSet::new();
            for p in &d.prims {
                let Prim::Hatch {
                    rect,
                    step,
                    phase,
                    rgba,
                } = *p
                else {
                    continue;
                };
                assert_eq!(rgba, colour::PANEL);
                assert!(step > 0);
                for y in rect.y..rect.bottom() {
                    for x in rect.x..rect.right() {
                        assert!(r.contains(Point::new(x, y)), "{r:?}: ({x}, {y}) outside");
                        if (x - rect.x + y - rect.y).rem_euclid(step) == phase {
                            drawn.insert((x, y));
                        }
                    }
                }
            }
            let want: std::collections::BTreeSet<(i32, i32)> = (r.y..r.bottom())
                .flat_map(|y| (r.x..r.right()).map(move |x| (x, y)))
                .filter(|&(x, y)| (x - r.x + y - r.y) % 6 == 0)
                .collect();
            assert_eq!(drawn, want, "{r:?}: the hatching inside");
        }
    }

    fn sidebar_rules() -> glasnost_rules::schema::Ruleset {
        use glasnost_rules::sim::{BuildingType, UnitType};
        use glasnost_sim::testkit;

        let mut rs = testkit::ruleset();
        rs.registries.insert(
            "buildings".into(),
            vec![
                "YARD".into(),
                "WFAC".into(),
                "NAVY".into(),
                "BARR".into(),
                "BLD1".into(),
                "BLD2".into(),
                "DEF1".into(),
                "LIMN".into(),
            ],
        );
        rs.registries.insert(
            "vehicles".into(),
            vec!["TANK".into(), "SHIP".into(), "HERO".into(), "FREE".into()],
        );
        rs.registries
            .insert("infantry".into(), vec!["INF1".into(), "INF2".into()]);
        let mk_b =
            |factory: Option<&str>, naval: bool, def: bool, owners: &[&str], limit: Option<i32>| {
                let mut b = BuildingType {
                    strength: Some(500),
                    foundation: Some([1, 1]),
                    owner: Some(owners.iter().map(|s| (*s).into()).collect()),
                    factory: factory.map(str::to_owned),
                    naval: Some(naval),
                    defense: Some(def),
                    tech_level: Some(1),
                    cost: Some(100),
                    ..Default::default()
                };
                b.econ.build_limit = limit;
                b
            };
        rs.sim.buildings.insert(
            "YARD".into(),
            mk_b(Some("building"), false, false, &["Alphaland"], None),
        );
        rs.sim.buildings.insert(
            "WFAC".into(),
            mk_b(Some("vehicle"), false, false, &["Alphaland"], None),
        );
        rs.sim.buildings.insert(
            "NAVY".into(),
            mk_b(Some("vehicle"), true, false, &["Alphaland"], None),
        );
        rs.sim.buildings.insert(
            "BARR".into(),
            mk_b(Some("infantry"), false, false, &["Alphaland"], None),
        );
        rs.sim.buildings.insert(
            "BLD1".into(),
            mk_b(None, false, false, &["Alphaland"], None),
        );
        rs.sim
            .buildings
            .insert("BLD2".into(), mk_b(None, false, false, &["Betaland"], None));
        rs.sim
            .buildings
            .insert("DEF1".into(), mk_b(None, false, true, &["Alphaland"], None));
        rs.sim.buildings.insert(
            "LIMN".into(),
            mk_b(None, false, false, &["Alphaland"], Some(-1)),
        );

        let mk_u =
            |naval: bool, owners: &[&str], limit: Option<i32>, dont_score: bool, insig: bool| {
                let mut u = UnitType {
                    strength: Some(200),
                    owner: Some(owners.iter().map(|s| (*s).into()).collect()),
                    tech_level: Some(1),
                    cost: Some(100),
                    ..Default::default()
                };
                u.combat.naval = Some(naval);
                u.combat.dont_score = Some(dont_score);
                u.combat.insignificant = Some(insig);
                u.econ.build_limit = limit;
                u
            };
        rs.sim.vehicles.insert(
            "TANK".into(),
            mk_u(false, &["Alphaland"], None, false, false),
        );
        rs.sim.vehicles.insert(
            "SHIP".into(),
            mk_u(true, &["Alphaland"], None, false, false),
        );
        rs.sim.vehicles.insert(
            "HERO".into(),
            mk_u(false, &["Alphaland"], Some(1), false, false),
        );
        rs.sim.vehicles.insert(
            "FREE".into(),
            mk_u(false, &["Alphaland"], Some(1), true, true),
        );
        rs.sim.infantry.insert(
            "INF1".into(),
            mk_u(false, &["Alphaland"], Some(1), false, false),
        );
        rs.sim.infantry.insert(
            "INF2".into(),
            mk_u(false, &["Betaland"], None, false, false),
        );
        rs
    }

    // spec: S-0411 claims 3 and 8. The busy line determines every
    // building or defence icon, even when the item is on hold.
    #[test]
    fn busy_sidebar_strip_skips_factory_owners_and_counts() {
        use glasnost_sim::testkit;

        for defence in [false, true] {
            let mut rs = sidebar_rules();
            for name in ["BLD1", "BLD2"] {
                let b = rs.sim.buildings.get_mut(name).unwrap();
                b.defense = Some(defence);
                b.owner = Some(vec!["Alphaland".into()]);
                b.econ.build_limit = Some(1);
            }
            let mut w = testkit::game_with(&rs, 24, 2);
            let h = HouseId(0);
            testkit::spawn(&mut w, Kind::Building, "YARD", 0, testkit::mid(24, 0, 0), 0);
            let [item, other] = ["BLD1", "BLD2"].map(|name| TypeRef {
                kind: Kind::Building,
                index: w.rules().index_of(Kind::Building, name).unwrap(),
            });
            assert!(!sidebar::darkened(&w, h, other));
            production::build(&mut w, h, item);
            production::hold(&mut w, h, item);
            let s = HouseSidebarSummary::new(&w, h, &[Entry::Type(item), Entry::Type(other)]);
            assert!(s.icon_state(item).unwrap().on_hold);
            assert!(!s.darkened(item));
            assert!(s.darkened(other));
            assert!(s.owned_counts.is_empty());
            assert!(s.factory_owners.iter().all(Vec::is_empty));
        }
    }

    // spec: S-0411 claims 1, 3, 7 and 8, S-0407 claims 9 and 11.
    // A ground item keeps its stage and queue while the naval icon
    // still depends on both a factory and a finite limit.
    #[test]
    fn mixed_sidebar_strip_checks_only_unresolved_types() {
        use glasnost_sim::testkit;

        let mut rs = sidebar_rules();
        rs.sim.vehicles.get_mut("TANK").unwrap().econ.build_limit = Some(3);
        rs.sim.vehicles.get_mut("SHIP").unwrap().econ.build_limit = Some(1);
        let mut w = testkit::game_with(&rs, 24, 2);
        let h = HouseId(0);
        testkit::spawn(&mut w, Kind::Building, "WFAC", 0, testkit::mid(24, 0, 0), 0);
        let [tank, ship] = ["TANK", "SHIP"].map(|name| TypeRef {
            kind: Kind::Vehicle,
            index: w.rules().index_of(Kind::Vehicle, name).unwrap(),
        });
        production::build(&mut w, h, tank);
        production::build(&mut w, h, tank);
        let check = |w: &World, count, darkened| {
            let s = HouseSidebarSummary::new(w, h, &[Entry::Type(tank), Entry::Type(ship)]);
            assert_eq!(s.icon_state(tank).unwrap().stage, 1);
            assert_eq!(s.queue_count(tank), Some(2));
            assert!(!s.darkened(tank));
            assert_eq!(s.darkened(ship), darkened);
            assert_eq!(s.owned_counts, [(ship, count)]);
            assert!(s.factory_owners[factory_slot(Kind::Vehicle, false).unwrap()].is_empty());
        };
        check(&w, 0, true);
        testkit::spawn(&mut w, Kind::Building, "NAVY", 0, testkit::mid(24, 2, 0), 0);
        check(&w, 0, false);
        testkit::spawn(&mut w, Kind::Vehicle, "SHIP", 0, testkit::mid(24, 4, 0), 0);
        check(&w, 1, true);

        // Even with a synthetic duplicate, use the same first matching
        // line as production::line_of for the item, queue and darkening.
        let mut later = production::line_of(&w, h, tank).unwrap().clone();
        later.item = None;
        w.econ.lines.lines.push(later);
        check(&w, 1, true);
    }

    // spec: S-0411 claims 3, 7 and 8 (darkening, queue counts, icon state), S-0404 Terms and
    // claim 1 (production lines and factory could-make rules), S-0407 Terms, claims 9 and 11
    // and F2 (build limits, production exception, dont_score/insignificant exclusion, owner
    // countries)
    #[test]
    fn single_pass_darkened_matches_sidebar_darkened() {
        use glasnost_sim::econ::production::{Item, Line};
        use glasnost_sim::rules::Behaviour;
        use glasnost_sim::testkit;

        let mut rs = sidebar_rules();
        // spec: S-0407 claim 9 & F2 (quirks.infantry_limit_exception_exact)
        for exact in [true, false] {
            rs.globals.quirks.infantry_limit_exception_exact = exact;
            let mut w = testkit::game_with(&rs, 24, 2);
            let h = HouseId(0);
            let yard = testkit::spawn(&mut w, Kind::Building, "YARD", 0, testkit::mid(24, 0, 0), 0);
            let wfac = testkit::spawn(&mut w, Kind::Building, "WFAC", 0, testkit::mid(24, 2, 0), 0);
            let navy = testkit::spawn(&mut w, Kind::Building, "NAVY", 0, testkit::mid(24, 4, 0), 0);
            let barr = testkit::spawn(&mut w, Kind::Building, "BARR", 0, testkit::mid(24, 6, 0), 0);
            let _hero = testkit::spawn(&mut w, Kind::Vehicle, "HERO", 0, testkit::mid(24, 0, 2), 0);
            let _free = testkit::spawn(&mut w, Kind::Vehicle, "FREE", 0, testkit::mid(24, 1, 2), 0);
            let inf_obj =
                testkit::spawn(&mut w, Kind::Infantry, "INF1", 0, testkit::mid(24, 2, 2), 0);
            let _inf_obj2 =
                testkit::spawn(&mut w, Kind::Infantry, "INF1", 0, testkit::mid(24, 3, 2), 0);

            let all_types: Vec<TypeRef> = w.rules().econ.tech.all_types();
            let entries: Vec<Entry> = all_types.iter().copied().map(Entry::Type).collect();

            let check_all = |w: &World, label: &str| {
                let s = HouseSidebarSummary::new(w, h, &entries);
                for &t in &all_types {
                    // spec: S-0411 claim 8 & Formulas (icon state: clock stage, ready, on hold)
                    let st = s.icon_state(t);
                    assert_eq!(st, sidebar::icon_state(w, h, t), "{label} icon_state {t:?}");
                    // spec: S-0411 claim 7 & Formulas (queue count = q + i when q >= 1)
                    assert_eq!(
                        s.queue_count(t),
                        sidebar::queue_count(w, h, t),
                        "{label} queue {t:?}"
                    );
                    // spec: S-0411 claim 3 (darkening matches sidebar::darkened)
                    assert_eq!(
                        s.darkened(t),
                        sidebar::darkened(w, h, t),
                        "{label} darkened {t:?}"
                    );
                }
            };

            check_all(&w, "baseline");

            // spec: S-0411 claim 3, S-0404 Terms, S-0407 Terms (switched-off, being-sold, and queued-to-be-sold factories do not satisfy darkening's switched-on factory check)
            w.obj_mut(wfac).unwrap().econ.building.switched_off = true;
            w.obj_mut(navy).unwrap().beh.current = Some(Behaviour::Selling);
            w.obj_mut(barr).unwrap().beh.queued = Some(Behaviour::Selling);
            check_all(&w, "disabled factories");

            // spec: S-0411 claims 3, 7 and 8, S-0404 claim 1, S-0407 claim 9 & F2 (busy building line darkening, queue counts, held icon state, negative build limit via ever_built, and infantry production exception)
            w.obj_mut(wfac).unwrap().econ.building.switched_off = false;
            w.obj_mut(navy).unwrap().beh.current = None;
            w.obj_mut(barr).unwrap().beh.queued = None;
            let bld1 = TypeRef {
                kind: Kind::Building,
                index: 4,
            };
            let inf1 = TypeRef {
                kind: Kind::Infantry,
                index: 0,
            };
            let limn = TypeRef {
                kind: Kind::Building,
                index: 7,
            };
            w.houses[0].econ.tech.ever_built.insert(limn, 1);
            w.econ.lines.lines.push(Line {
                house: h,
                kind: LineKind::Building,
                item: Some(Item {
                    t: bld1,
                    object: yard,
                    progress: 10,
                    owed: 0,
                    start_price: 100,
                    period: 5,
                    due: 10,
                    hold: Hold::None,
                    waiting: false,
                    remaining: 0,
                    done_tick: None,
                }),
                queue: vec![bld1],
            });
            w.econ.lines.lines.push(Line {
                house: h,
                kind: LineKind::Infantry,
                item: Some(Item {
                    t: inf1,
                    object: inf_obj,
                    progress: 20,
                    owed: 0,
                    start_price: 100,
                    period: 5,
                    due: 10,
                    hold: Hold::Player,
                    waiting: false,
                    remaining: 0,
                    done_tick: None,
                }),
                queue: vec![inf1, inf1],
            });
            check_all(&w, "active lines + negative limit");
        }
    }

    #[test]
    fn compact_portrait_and_landscape_hud_fit_full_map_and_collapsible_drawer() {
        let mut tabs = [TabView::default(); TABS];
        tabs[0].count = 12;
        tabs[2].count = 4;
        let m = HudModel {
            credits: 5000,
            radar: true,
            tabs,
            cameos: (0..12).map(cameo_view).collect(),
            compact: CompactHud {
                drawer_open: true,
                landscape_collapsed: false,
                radar_open: true,
                box_select: false,
                has_selection: true,
                tool_active: false,
                touch_ui: true,
                safe: SafeArea::ZERO,
                more_open: true,
                group_assign: false,
                networked: true,
                hold_progress: Some((0, 60)),
                populated_groups: 0b0011,
                active_group: None,
            },
            hold_toast: Some("On hold".into()),
            ..HudModel::default()
        };
        for size in [(360, 700), (393, 733), (480, 933), (667, 320), (852, 333)] {
            let l = Layout::for_view(size, &m.buttons, m.compact);
            assert_eq!(l.map, Rect::new(0, 0, size.0, size.1), "{size:?} full map");
            let (_, t) = view(&m, size, Some(1), None);
            for (r, hit) in &t.list {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                    "{size:?} {hit:?} out of bounds: {r:?}"
                );
                if !matches!(
                    hit,
                    HudHit::Map | HudHit::Radar | HudHit::Touch(TouchAction::Panel)
                ) {
                    assert!(
                        r.h >= 36,
                        "{size:?} interactive target {hit:?} too short: {r:?}"
                    );
                }
            }
            assert!(t.rect_of(&HudHit::Options).is_some());
            assert!(t.rect_of(&HudHit::Radar).is_some());
            assert!(t.rect_of(&HudHit::Cameo(0)).is_some());
            assert!(
                t.rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
                    .is_some()
            );
            assert!(t.rect_of(&HudHit::Touch(TouchAction::Deploy)).is_some());
            assert!(t.rect_of(&HudHit::Touch(TouchAction::Scatter)).is_some());
            assert!(t.rect_of(&HudHit::Touch(TouchAction::Group(1))).is_some());
            assert!(t.rect_of(&HudHit::Touch(TouchAction::Group(4))).is_some());
            assert!(
                t.rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
                    .is_some()
            );

            // Control-group quick recall stays pinned at fixed coordinates whether
            // units are selected or not (so a double-tap centres instead of hitting Deploy/Stop).
            let mut recall = m.clone();
            recall.compact.has_selection = false;
            recall.compact.more_open = false;
            recall.compact.drawer_open = false;
            recall.compact.populated_groups = (1 << 0) | (1 << 2);
            let (dr, tr) = view(&recall, size, Some(1), None);
            let g1_unselected = tr.rect_of(&HudHit::Touch(TouchAction::Group(1))).unwrap();
            let g3_unselected = tr.rect_of(&HudHit::Touch(TouchAction::Group(3))).unwrap();
            assert!(tr.rect_of(&HudHit::Touch(TouchAction::Group(2))).is_none());
            assert!(dr.texts().contains(&"G1"));
            assert!(dr.texts().contains(&"G3"));
            let mut recall_sel = recall.clone();
            recall_sel.compact.has_selection = true;
            recall_sel.compact.active_group = Some(1);
            let (_, tr_sel) = view(&recall_sel, size, Some(1), None);
            let g1_selected = tr_sel
                .rect_of(&HudHit::Touch(TouchAction::Group(1)))
                .unwrap();
            let g3_selected = tr_sel
                .rect_of(&HudHit::Touch(TouchAction::Group(3)))
                .unwrap();
            assert_eq!(
                g1_unselected, g1_selected,
                "{size:?} G1 rect must not move when selecting units"
            );
            assert_eq!(
                g3_unselected, g3_selected,
                "{size:?} G3 rect must not move when selecting units"
            );
            assert_eq!(
                tr_sel.hit(g1_unselected.centre()),
                Some(HudHit::Touch(TouchAction::Group(1))),
                "{size:?} second tap at G1 coordinates must still hit Group(1), not Deploy/Stop"
            );

            // Radar + Box-select armed banner: zero overlap; tapping Cancel hits ToggleBoxSelect (not Radar).
            let mut radar_box = m.clone();
            radar_box.compact.has_selection = false;
            radar_box.compact.drawer_open = false;
            radar_box.compact.radar_open = true;
            radar_box.compact.box_select = true;
            let (_, trb) = view(&radar_box, size, Some(1), None);
            let radar_r = trb.rect_of(&HudHit::Radar).expect("radar open");
            let banner_cancel = trb
                .list
                .iter()
                .find(|(r, h)| {
                    *h == HudHit::Touch(TouchAction::ToggleBoxSelect) && r.y < size.1 / 2
                })
                .map(|(r, _)| *r)
                .expect("box-select banner Cancel");
            assert!(
                banner_cancel.intersect(&radar_r).is_empty(),
                "{size:?} box-select Cancel {banner_cancel:?} overlaps radar {radar_r:?}"
            );
            assert_eq!(
                trb.hit(banner_cancel.centre()),
                Some(HudHit::Touch(TouchAction::ToggleBoxSelect)),
                "{size:?} tapping box-select Cancel must not hit Radar"
            );

            // Touch placement aiming + open radar: Place + Cancel pills and banner clear of radar.
            let mut aiming = m.clone();
            aiming.compact.tool_active = true;
            aiming.compact.drawer_open = false;
            aiming.compact.radar_open = true;
            aiming.aim_banner = Some(("Power Plant".into(), Some(true)));
            let (da, ta) = view(&aiming, size, Some(1), None);
            assert!(da.texts().iter().any(|s| s.contains("Power Plant")));
            assert!(ta.rect_of(&HudHit::Touch(TouchAction::Confirm)).is_some());
            assert!(ta.rect_of(&HudHit::Touch(TouchAction::Cancel)).is_some());
            assert!(ta.rect_of(&HudHit::Touch(TouchAction::Confirm)).unwrap().h >= 40);
            let aim_radar = ta.rect_of(&HudHit::Radar).expect("radar open in aiming");
            let aim_panel = ta
                .list
                .iter()
                .find(|(r, h)| *h == HudHit::Touch(TouchAction::Panel) && r.h == 44 && r.w >= 120)
                .map(|(r, _)| *r)
                .expect("aim banner panel");
            assert!(
                aim_panel.intersect(&aim_radar).is_empty(),
                "{size:?} aim banner {aim_panel:?} overlaps radar {aim_radar:?}"
            );

            // Safe area insets keep interactive targets clear of notches and home bars.
            let mut inset = m.clone();
            inset.compact.safe = if geom::is_portrait(size) {
                SafeArea {
                    top: 44,
                    right: 0,
                    bottom: 28,
                    left: 0,
                }
            } else {
                SafeArea {
                    top: 0,
                    right: 48,
                    bottom: 18,
                    left: 48,
                }
            };
            let (_, ts) = view(&inset, size, Some(1), None);
            for (r, hit) in &ts.list {
                if !matches!(hit, HudHit::Map | HudHit::Touch(TouchAction::Panel)) {
                    assert!(
                        r.x >= inset.compact.safe.left
                            && r.right() <= size.0 - inset.compact.safe.right
                            && r.y >= inset.compact.safe.top
                            && r.bottom() <= size.1 - inset.compact.safe.bottom,
                        "{size:?} safe-area violated by {hit:?}: {r:?} safe={:?}",
                        inset.compact.safe
                    );
                }
            }

            // Collapsed drawer still exposes Options, Radar toggle, Drawer toggle, and Select.
            let mut closed = m.clone();
            closed.compact.drawer_open = false;
            closed.compact.landscape_collapsed = true;
            closed.compact.radar_open = false;
            let (_, tc) = view(&closed, size, Some(1), None);
            assert!(tc.rect_of(&HudHit::Options).is_some());
            assert!(tc.rect_of(&HudHit::Cameo(0)).is_none());
            assert!(tc.rect_of(&HudHit::Radar).is_none());
            assert!(
                tc.rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
                    .is_some()
            );
            assert!(
                tc.rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
                    .is_some()
            );
            assert!(tc.rect_of(&HudHit::Touch(TouchAction::OpenChat)).is_some());

            // Compact pause menu fits all targets inside safe viewport at >= 36px.
            let (_, tp) = pause_view_safe(
                size,
                inset.compact.safe,
                Some(3),
                false,
                &[PauseHit::Surrender, PauseHit::Leave],
                None,
            );
            for (r, hit) in &tp.list {
                assert!(
                    r.x >= inset.compact.safe.left
                        && r.y >= inset.compact.safe.top
                        && r.right() <= size.0 - inset.compact.safe.right
                        && r.bottom() <= size.1 - inset.compact.safe.bottom,
                    "{size:?} pause {hit:?} {r:?}"
                );
                assert!(r.h >= 36, "{size:?} pause {hit:?} too short: {r:?}");
            }
        }
    }
}
