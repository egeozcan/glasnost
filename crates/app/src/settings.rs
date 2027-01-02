//! The client's settings (M8 step C2) and where they are kept.
//!
//! Settings are local to this machine. Mod preferences seed editable setup
//! choices for new games only. A running game uses its frozen match inputs.
//! Settings are kept as a small versioned text file (`key=value` lines) in
//! the platform's configuration folder natively and in the browser's
//! `localStorage` on the web. A missing or unreadable store gives defaults;
//! a field a file lacks (an older file) or holds wrongly takes its default.

use std::path::PathBuf;

pub use glasnost_ui::geom::{AUTO_SCALE, SCALES};
use glasnost_ui::mappick::MapQuery;

pub mod campaign;
mod options;
pub use campaign::{
    CampaignProgress, FinalReportRecord, MissionInterruption, ProgressKey, ProgressRow,
};
pub(crate) use options::OptionPreferences;

/// Version 2 distinguishes a deliberate 100% interface from the default
/// written to every version 1 file, even for an unrelated settings change.
// nocite: our own client setting (storage format)
pub const VERSION: u32 = 2;

/// The key `localStorage` keeps the text under on the web.
// nocite: our own client setting (storage name)
pub const WEB_KEY: &str = "glasnost.settings";

/// A bindable command key (S-0213 table T2 without route mode), or the
/// key that plays S-0214's type-select role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Stop.
    Stop,
    /// Scatter.
    Scatter,
    /// Guard.
    Guard,
    /// Deploy.
    Deploy,
    /// Cheer.
    Cheer,
    /// Route mode, held (S-0213 claims 16 and 22).
    RouteMode,
    /// The type-select role (S-0214 Terms and claim 12): held during a
    /// selecting click, or pressed.
    TypeSelect,
    /// Save a pathing report (M8 A4, our own diagnostics).
    PathReport,
    /// Mark the moment in the pathing report's window (M8 A4).
    Mark,
    /// Trace what is drawn under the pointer to the log and a file (#442,
    /// our own diagnostics). Unbound in a fresh profile.
    Trace,
    /// Held with a digit, makes that control group: the web build's
    /// stand-in for Ctrl+digit, which browsers may keep for themselves
    /// (M8 A4 round 5 seams, design).
    MakeGroup,
}

/// Every bindable action, in the order the screen lists them.
pub const ACTIONS: [Action; 11] = [
    Action::Stop,
    Action::Scatter,
    Action::Guard,
    Action::Deploy,
    Action::Cheer,
    Action::RouteMode,
    Action::TypeSelect,
    Action::PathReport,
    Action::Mark,
    Action::Trace,
    Action::MakeGroup,
];

/// The key of an action that has none (#442: the trace key may be left
/// unbound): no key press gives it.
// nocite: our own diagnostics (an unbound key)
pub const UNBOUND: char = '\0';

impl Action {
    /// The name shown and stored.
    pub fn name(self) -> &'static str {
        match self {
            Action::Stop => "stop",
            Action::Scatter => "scatter",
            Action::Guard => "guard",
            Action::Deploy => "deploy",
            Action::Cheer => "cheer",
            Action::RouteMode => "route",
            Action::TypeSelect => "typeselect",
            Action::PathReport => "report",
            Action::Mark => "mark",
            Action::Trace => "trace",
            Action::MakeGroup => "group",
        }
    }

    /// Whether the action may have no key ([`UNBOUND`]).
    pub fn may_be_unbound(self) -> bool {
        // design: #442 (the trace key is unbound by default and may be unbound again)
        self == Action::Trace
    }

    fn index(self) -> usize {
        ACTIONS.iter().position(|a| *a == self).unwrap_or(0)
    }
}

/// The keys of the fixed bindings, for the screen to list: the options menu
/// key and the view-scroll arrows.
// spec: S-0213 claim 23 (Escape is reserved for the options menu; the arrow keys scroll the view)
pub const FIXED_KEYS: [(&str, &str); 2] = [
    ("Options menu", "Escape"),
    ("Scroll the view", "Arrow keys"),
];

/// Our own keyboard-only keys (M8 step C3) and control-group keys (M8 A4
/// round 5), for the screen to list. None but the group digits is a
/// letter or a digit, and a digit bound to a command key keeps the
/// command (the group keys give way); none is Escape or a plain arrow in
/// running play (S-0213 claims 22 and 23 keep their meaning there).
// nocite: our own client setting (keyboard-only play of the menus and the sidebar; control groups)
pub const KEYBOARD_KEYS: [(&str, &str); 14] = [
    ("Next, previous control", "Tab, Shift+Tab"),
    ("Move in menus", "Up, Down"),
    ("Change a value", "Left, Right"),
    ("Press (menus)", "Enter, Space"),
    ("Back (menus)", "Escape"),
    ("Press (sidebar)", "Space"),
    ("Hold, cancel (sidebar)", "Backspace"),
    ("Sidebar tab", "Page Up, Page Down"),
    ("Placement cell; place", "Ctrl+arrows; Enter"),
    ("Make a control group", "Ctrl+0 to 9; web: group key+digit"),
    ("Add a group to the selection", "Shift+0 to Shift+9"),
    ("Select a group; again soon: centre", "0 to 9"),
    ("Select a group and centre", "Alt+0 to Alt+9"),
    ("Delete the route point", "Delete"),
];

/// The key bindings of the command keys. Keys are lower-case letters or
/// digits, and no two actions share one; an action that may be unbound
/// can have [`UNBOUND`] instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bindings([char; 11]);

/// Why a key could not be bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindError {
    /// The key is not a letter or a digit.
    NotBindable,
    /// Another action has the key.
    Taken(Action),
}

impl Default for Bindings {
    fn default() -> Self {
        // spec: S-0213 claim 22 (fresh-profile bindings: S stop, X scatter, G guard, D deploy, C cheer, Z route mode)
        // nocite: our own client setting (T plays S-0214's type-select role, whose key is the player's binding; P saves a pathing report and M marks, M8 A4: no command key of S-0213 claim 22)
        // design: N held with a digit makes a group on the web (M8 A4 round 5 seams; no command key of S-0213 claim 22)
        // design: #442 (the trace key is unbound in a fresh profile)
        Self(['s', 'x', 'g', 'd', 'c', 'z', 't', 'p', 'm', UNBOUND, 'n'])
    }
}

impl Bindings {
    /// The key of an action ([`UNBOUND`] for none).
    pub fn key(&self, a: Action) -> char {
        self.0[a.index()]
    }

    /// The action a key is bound to.
    pub fn action(&self, c: char) -> Option<Action> {
        if c == UNBOUND {
            return None;
        }
        ACTIONS.iter().copied().find(|a| self.key(*a) == c)
    }

    /// Leaves `a` without a key, for an action that may have none.
    pub fn unbind(&mut self, a: Action) -> Result<(), BindError> {
        if !a.may_be_unbound() {
            return Err(BindError::NotBindable);
        }
        self.0[a.index()] = UNBOUND;
        Ok(())
    }

    /// The key's text on the settings screen: upper case, or "none".
    pub fn key_text(&self, a: Action) -> String {
        match self.key(a) {
            UNBOUND => "none".to_owned(),
            c => c.to_ascii_uppercase().to_string(),
        }
    }

    /// Binds `c` to `a`. A key another action has is refused, not swapped.
    pub fn rebind(&mut self, a: Action, c: char) -> Result<(), BindError> {
        let c = c.to_ascii_lowercase();
        if !c.is_ascii_alphanumeric() {
            return Err(BindError::NotBindable);
        }
        match self.action(c) {
            Some(other) if other != a => Err(BindError::Taken(other)),
            _ => {
                self.0[a.index()] = c;
                Ok(())
            }
        }
    }
}

/// The scroll-speed index range: 0 fastest to 6 slowest.
// spec: S-0101 Terms (scroll index r, 0 fastest to 6 slowest) and Import mapping (ordinary control range 0 … 6)
pub const SCROLL_RANGE: (i32, i32) = (0, 6);

/// The longest relay address kept, in characters.
// nocite: our own client setting (matches the multiplayer screen's field)
const RELAY_CHARS: usize = 200;

/// 2D sprite and terrain tile scaling filter (presentation-only).
// nocite: our own client visual presentation setting
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpriteFilter {
    /// Exact nearest-neighbour integer pixels (classic default).
    #[default]
    Crisp,
    /// GPU sharp-bilinear subpixel edge smoothing when upscaled (`render_scale > 1`).
    Sharp,
    /// Palette-aware 2× pixel-art upscaling (`upscale_2x_indexed`) of 1× sprites and tiles, in a
    /// game started while the display factor is above 1.
    Xbrz,
}

impl SpriteFilter {
    /// All choices in settings step order.
    pub const ALL: [Self; 3] = [Self::Crisp, Self::Sharp, Self::Xbrz];

    /// Display label on the settings screen.
    pub fn label(self) -> &'static str {
        match self {
            Self::Crisp => "Crisp",
            Self::Sharp => "Sharp",
            Self::Xbrz => "xBRZ 2x",
        }
    }

    /// Serialized key value.
    pub fn key(self) -> &'static str {
        match self {
            Self::Crisp => "crisp",
            Self::Sharp => "sharp",
            Self::Xbrz => "xbrz",
        }
    }

    /// Parses a persisted key value.
    pub fn from_key(s: &str) -> Option<Self> {
        match s.trim() {
            "crisp" => Some(Self::Crisp),
            "sharp" => Some(Self::Sharp),
            "xbrz" => Some(Self::Xbrz),
            _ => None,
        }
    }
}

/// Presentation-only VFX particle, beam and decal quality tier.
// nocite: our own client visual presentation setting
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfxQuality {
    /// Full particle, beam, decal and sprite draw budgets (default on desktop).
    High,
    /// Balanced budgets (default on WebAssembly).
    Medium,
    /// Reduced budgets for lower-power devices.
    Low,
}

#[allow(clippy::derivable_impls)] // platform-specific default: High on desktop, Medium on wasm32
impl Default for VfxQuality {
    fn default() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self::Medium
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::High
        }
    }
}

impl VfxQuality {
    /// All choices in settings step order.
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];

    /// Display label on the settings screen.
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    /// Serialized key value.
    pub fn key(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Parses a persisted key value.
    pub fn from_key(s: &str) -> Option<Self> {
        match s.trim() {
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

/// The settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Sound-effects volume, 0 … 100 percent.
    pub sound: u8,
    /// Announcement volume, 0 … 100 percent.
    pub voices: u8,
    /// Music volume, 0 … 100 percent (scales the music, S-0703; our own setting).
    pub music: u8,
    /// Scroll-speed index, [`SCROLL_RANGE`].
    pub scroll_index: i32,
    /// Interface size, [`AUTO_SCALE`] or a fixed percentage from [`SCALES`]
    /// (lowered where the view is too small by [`glasnost_ui::geom::Scale::fit`]).
    /// It enlarges the sidebar and the menus only; the display scale
    /// enlarges the whole picture.
    pub ui_scale: u16,
    /// Display scale: screen pixels per view pixel for the whole game
    /// picture, one of `game::display::CHOICES` (0 Auto, from the
    /// display's scale factor; 1, 2 or 3 fixed).
    pub display_scale: u8,
    /// Presentation-only enhanced visuals: native 2×–4× smooth-lit + 3D AO
    /// voxels, true 24-bit colour lighting/blending, and HiDPI beams/effects.
    pub enhanced_visuals: bool,
    /// Presentation-only 2D sprite and terrain filter (`Crisp`, `Sharp`, or `xBRZ 2x`).
    pub sprite_filter: SpriteFilter,
    /// Presentation-only VFX particle, beam and decal quality tier (`High`, `Medium`, or `Low`).
    pub vfx_quality: VfxQuality,
    /// Whether announcements are shown as captions.
    pub captions: bool,
    /// Whether house colours use our colour-blind palette (from the next
    /// game on).
    pub colour_blind: bool,
    /// The player's tooltip option: whether name tips show over the
    /// battlefield (S-0111 claims 20 and 26).
    pub tool_tips: bool,
    /// The command keys.
    pub bindings: Bindings,
    /// The relay address last used on the multiplayer screen ("" none).
    pub relay: String,
    /// The network game this client can rejoin, while one runs (M9 N5).
    pub rejoin: Option<Rejoin>,
    /// Whether network games try direct links between the peers (M9 N7);
    /// off: the relay carries everything.
    pub direct: bool,
    /// The direct links' STUN or TURN servers, space-separated URLs (M9
    /// N7); none by default.
    pub ice: String,
    /// Touchpad scrolling (our own addition, `game::touch`): a touchpad's
    /// pixel swipes pan the view or step the icon strip. Off, a wheel event
    /// of any kind steps the strip one row, as before. A touch screen's
    /// drags and taps work either way.
    pub touchpad_scroll: bool,
    /// The skirmish map picker's search, filters and sort (design: map
    /// picker (lead's request 2026-11-13)), kept as `maps.<key>=` lines; a
    /// file without them has none.
    pub maps: MapQuery,
    /// User-added custom remote mod catalog feed URLs (validated HTTPS or
    /// localhost HTTP, capped at `MAX_CUSTOM_FEEDS`), kept as `catalog.feed=` lines.
    pub catalog_feeds: Vec<String>,
    /// Last selected remote mod catalog feed URL (`""` uses the built-in curated feed),
    /// kept as `catalog.active=`.
    pub catalog_active: String,
    /// Choices for locally configured games, scoped to exact mod archives.
    pub(crate) mod_options: OptionPreferences,
    /// Local campaign completion and locale preferences, scoped to exact
    /// campaign archives (`campaign.progress=`).
    pub(crate) campaign_progress: CampaignProgress,
    /// Detached co-op mission interruption evidence persisted beside `rejoin=`
    /// for cold reconnect reconciliation (`rejoin.mission=`).
    pub(crate) rejoin_mission: Option<Box<MissionInterruption>>,
}

/// A network game a client can rejoin after its link or its process went
/// (M9 N5): the relay, the room, the slot and the slot's ticket. Not a
/// choice of the person's, but kept beside the relay address so that a
/// restarted client can offer **Reconnect**; the ticket only opens that
/// slot of that room's running game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejoin {
    /// Exact room content accepted by this player. No downloaded data is saved.
    pub content: Option<glasnost_net::lobby::content::ContentId>,
    /// Frozen match options binding (#629), only for a shared-content game.
    pub options_digest: Option<[u8; 32]>,
    /// The relay's address.
    pub relay: String,
    /// The room code.
    pub code: String,
    /// The slot.
    pub slot: u8,
    /// The slot's ticket.
    pub ticket: [u8; 16],
}

impl Rejoin {
    /// Keep both legacy ticket forms byte-for-byte. Never save a bound
    /// ticket without the content identity needed to verify it.
    fn to_text(&self) -> Option<String> {
        let mut hex: String = self.ticket.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(id) = self.content {
            hex.push(':');
            hex.push_str(&glasnost_net::sim::hex(&id));
            if let Some(digest) = self.options_digest {
                hex.push_str(":options=");
                hex.push_str(&glasnost_net::sim::hex(&digest));
            }
        } else if self.options_digest.is_some() {
            return None;
        }
        let relay: String = self.relay.chars().filter(|c| !c.is_control()).collect();
        Some(format!("{} {} {hex} {relay}", self.code, self.slot))
    }

    /// From kept text; `None` if any part is wrong.
    fn from_text(v: &str) -> Option<Self> {
        let mut it = v.trim().splitn(4, ' ');
        let code = it.next()?;
        let slot = it.next()?.parse().ok()?;
        let field = it.next()?;
        let (hex, content, options_digest) = match field.split_once(':') {
            Some((ticket, rest)) => {
                let (id, options) = match rest.split_once(":options=") {
                    Some((id, digest)) => (id, Some(glasnost_net::sim::hash_from_hex(digest)?)),
                    None => (rest, None),
                };
                (ticket, Some(glasnost_net::sim::hash_from_hex(id)?), options)
            }
            None => (field, None, None),
        };
        let relay: String = it.next()?.chars().take(RELAY_CHARS).collect();
        if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric()) || hex.len() != 32 {
            return None;
        }
        let mut ticket = [0u8; 16];
        for (i, b) in ticket.iter_mut().enumerate() {
            *b = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some(Self {
            content,
            options_digest,
            relay,
            code: code.to_owned(),
            slot,
            ticket,
        })
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // spec: S-0701 F3 (the player's sound volume option starts at full volume)
            sound: 100,
            // spec: S-0701 claim 35 (the voice option is at full)
            voices: 100,
            // nocite: our own client setting (music volume default)
            music: glasnost_audio::music::DEFAULT_VOLUME_PERCENT,
            // spec: S-0101 Import mapping (a missing saved scroll setting gives 3)
            scroll_index: 3,
            ui_scale: AUTO_SCALE,
            // design: readable text and display scale (lead's request 2026-11-10): Auto by default
            display_scale: crate::game::display::AUTO,
            // nocite: our own client setting (enhanced visuals off by default for canonical parity)
            enhanced_visuals: false,
            // nocite: our own client setting (crisp integer pixels by default)
            sprite_filter: SpriteFilter::Crisp,
            // nocite: our own client setting (VFX quality tier: High on desktop, Medium on wasm32)
            vfx_quality: VfxQuality::default(),
            // nocite: our own client setting (captions shown by default)
            captions: true,
            // nocite: our own client setting (the colour-blind palette is off by default)
            colour_blind: false,
            // spec: S-0111 Import mapping (settings file [Options] ToolTips: the tooltip option, yes when the settings give none) and claim 20 (on unless the player's settings turn it off)
            tool_tips: true,
            bindings: Bindings::default(),
            relay: String::new(),
            rejoin: None,
            // nocite: our own netcode (direct links on, the relay keeps every frame)
            direct: true,
            // nocite: our own netcode (no STUN or TURN server: nothing contacted by default)
            ice: String::new(),
            // design: touch and touchpad scrolling (lead's request 2026-11-10): on by default
            touchpad_scroll: true,
            // design: map picker (lead's request 2026-11-13): no search or filter, the install's order
            maps: MapQuery::default(),
            // nocite: our own client setting (remote mod catalog feeds)
            catalog_feeds: Vec::new(),
            catalog_active: String::new(),
            mod_options: OptionPreferences::default(),
            campaign_progress: CampaignProgress::default(),
            rejoin_mission: None,
        }
    }
}

impl Settings {
    /// The mixer option for a volume percentage, 0 … 16384.
    // nocite: our own client setting (percent to the mixer's range, S-0701 F3's o is 0 … 16384)
    pub fn mixer_level(percent: u8) -> i32 {
        i32::from(percent.min(100)) * 16384 / 100
    }

    /// The text kept for these settings.
    pub fn to_text(&self) -> String {
        let mut s = format!("version={VERSION}\n");
        s += &format!(
            "sound={}\nvoices={}\nmusic={}\n",
            self.sound, self.voices, self.music
        );
        s += &format!("scroll={}\n", self.scroll_index);
        if self.ui_scale == AUTO_SCALE {
            s += "scale=auto\n";
        } else {
            s += &format!("scale={}\n", self.ui_scale);
        }
        // design: readable text and display scale (lead's request 2026-11-10): `display=auto`, `1`, `2` or `3`; a file without it reads as Auto
        s += &format!("display={}\n", self.display_label());
        if self.enhanced_visuals {
            s += "enhanced_visuals=1\n";
        }
        if self.sprite_filter != SpriteFilter::Crisp {
            s += &format!("sprite_filter={}\n", self.sprite_filter.key());
        }
        if self.vfx_quality != VfxQuality::default() {
            s += &format!("vfx_quality={}\n", self.vfx_quality.key());
        }
        s += &format!(
            "captions={}\ncolour_blind={}\n",
            u8::from(self.captions),
            u8::from(self.colour_blind)
        );
        s += &format!("tool_tips={}\n", u8::from(self.tool_tips));
        for a in ACTIONS {
            // design: #442 (an unbound key is written empty)
            let k = Some(self.bindings.key(a)).filter(|&c| c != UNBOUND);
            s += &format!(
                "key.{}={}\n",
                a.name(),
                k.map(String::from).unwrap_or_default()
            );
        }
        let relay: String = self.relay.chars().filter(|c| !c.is_control()).collect();
        s += &format!("relay={relay}\n");
        if let Some(ticket) = self.rejoin.as_ref().and_then(Rejoin::to_text) {
            s += &format!("rejoin={ticket}\n");
        }
        if let Some(mission) = &self.rejoin_mission {
            mission.write_to(&mut s);
        }
        if !self.direct {
            s += "direct=0\n";
        }
        let ice: String = self.ice.chars().filter(|c| !c.is_control()).collect();
        if !ice.is_empty() {
            s += &format!("ice={ice}\n");
        }
        if !self.touchpad_scroll {
            s += "touchpad=0\n";
        }
        // design: map picker (lead's request 2026-11-13): written only when something is set
        if !self.maps.is_default() {
            for (k, v) in self.maps.kept() {
                s += &format!("maps.{k}={v}\n");
            }
        }
        let mut written_feeds = Vec::new();
        for feed in &self.catalog_feeds {
            if written_feeds.len() >= crate::game::mod_catalog::MAX_CUSTOM_FEEDS {
                break;
            }
            if let Ok(valid) = crate::game::mod_url::ValidatedUrl::parse(feed.trim()) {
                let canonical = valid.as_str().to_owned();
                if !written_feeds.contains(&canonical) {
                    s += &format!("catalog.feed={canonical}\n");
                    written_feeds.push(canonical);
                }
            }
        }
        if !self.catalog_active.is_empty()
            && let Ok(valid) = crate::game::mod_url::ValidatedUrl::parse(self.catalog_active.trim())
        {
            s += &format!("catalog.active={}\n", valid.as_str());
        }
        self.mod_options.write_to(&mut s);
        self.campaign_progress.write_to(&mut s);
        s
    }

    /// Settings from kept text: a field that is missing or wrong takes its
    /// default; keys that clash fall back to the default bindings together.
    pub fn from_text(text: &str) -> Self {
        let mut s = Self::default();
        let mut version = None;
        let mut keys = Bindings::default();
        let mut taken: Vec<(Action, char)> = Vec::new();
        let mut preferences = options::Reader::default();
        let mut campaign_progress = campaign::Reader::default();
        let mut interruption = campaign::InterruptionReader::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let num = || v.trim().parse::<i64>().ok();
            let flag = || match v.trim() {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            };
            match k.trim() {
                "version" => version = num(),
                "sound" => s.sound = num().map_or(s.sound, |n| n.clamp(0, 100) as u8),
                "voices" => s.voices = num().map_or(s.voices, |n| n.clamp(0, 100) as u8),
                "music" => s.music = num().map_or(s.music, |n| n.clamp(0, 100) as u8),
                "scroll" => {
                    s.scroll_index = num().map_or(s.scroll_index, |n| {
                        n.clamp(i64::from(SCROLL_RANGE.0), i64::from(SCROLL_RANGE.1)) as i32
                    });
                }
                "scale" => {
                    let scale = match v.trim() {
                        "auto" => Some(AUTO_SCALE),
                        n => n
                            .parse::<u16>()
                            .ok()
                            .filter(|n| *n != AUTO_SCALE && SCALES.contains(n)),
                    };
                    s.ui_scale = scale.unwrap_or(s.ui_scale);
                }
                "display" => {
                    let d = match v.trim() {
                        "auto" => Some(crate::game::display::AUTO),
                        n => n
                            .parse::<u8>()
                            .ok()
                            .filter(|n| *n != 0 && crate::game::display::CHOICES.contains(n)),
                    };
                    s.display_scale = d.unwrap_or(s.display_scale);
                }
                "enhanced_visuals" => s.enhanced_visuals = flag().unwrap_or(s.enhanced_visuals),
                "sprite_filter" => {
                    s.sprite_filter = SpriteFilter::from_key(v).unwrap_or(s.sprite_filter);
                }
                "vfx_quality" => {
                    s.vfx_quality = VfxQuality::from_key(v).unwrap_or(s.vfx_quality);
                }
                "captions" => s.captions = flag().unwrap_or(s.captions),
                "colour_blind" => s.colour_blind = flag().unwrap_or(s.colour_blind),
                "tool_tips" => s.tool_tips = flag().unwrap_or(s.tool_tips),
                "relay" => {
                    s.relay = v
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(RELAY_CHARS)
                        .collect();
                }
                "rejoin" => s.rejoin = Rejoin::from_text(v),
                "rejoin.mission" => interruption.read(line.len(), v),
                "mod.options" => preferences.read(line.len(), v),
                "campaign.progress" => campaign_progress.read(line.len(), v),
                "direct" => s.direct = flag().unwrap_or(s.direct),
                // design: touch and touchpad scrolling (lead's request 2026-11-10): `touch` is the setting's first name, read as `touchpad`
                "touchpad" | "touch" => s.touchpad_scroll = flag().unwrap_or(s.touchpad_scroll),
                "ice" => {
                    s.ice = v
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(RELAY_CHARS)
                        .collect::<String>()
                        .trim()
                        .to_owned();
                }
                "catalog.feed" => {
                    if s.catalog_feeds.len() < crate::game::mod_catalog::MAX_CUSTOM_FEEDS
                        && let Ok(valid) = crate::game::mod_url::ValidatedUrl::parse(v.trim())
                    {
                        let canonical = valid.as_str().to_owned();
                        if !s.catalog_feeds.contains(&canonical) {
                            s.catalog_feeds.push(canonical);
                        }
                    }
                }
                "catalog.active" => {
                    if let Ok(valid) = crate::game::mod_url::ValidatedUrl::parse(v.trim()) {
                        s.catalog_active = valid.as_str().to_owned();
                    }
                }
                other => {
                    if let Some(name) = other.strip_prefix("maps.") {
                        s.maps.keep(name, v);
                    } else if let Some(name) = other.strip_prefix("key.")
                        && let Some(a) = ACTIONS.iter().copied().find(|a| a.name() == name)
                        && let Some(c) = v.trim().chars().next()
                    {
                        taken.push((a, c.to_ascii_lowercase()));
                    }
                }
            }
        }
        s.mod_options = preferences.finish();
        s.campaign_progress = campaign_progress.finish();
        s.rejoin_mission = interruption.finish().map(Box::new);
        if version == Some(1) && s.ui_scale == 100 {
            s.ui_scale = AUTO_SCALE;
        }
        for &(a, c) in &taken {
            keys.0[a.index()] = c;
        }
        // A type-select or pathing-report key the file leaves out (a file
        // written before M8 A4) keeps its default unless the file gives
        // that key to another action; it then takes the first letter or
        // digit free. The command keys of S-0213 table T2 are left as they
        // were. The make-group key (M8 A4 round 5 seams) and the route-mode
        // key (a file written before intake 50, which had none) do the same.
        for a in [
            Action::RouteMode,
            Action::TypeSelect,
            Action::PathReport,
            Action::Mark,
            Action::MakeGroup,
        ] {
            if taken.iter().any(|(t, _)| *t == a) {
                continue;
            }
            let clashes =
                |k: char, keys: &Bindings| ACTIONS.iter().any(|b| *b != a && keys.key(*b) == k);
            if clashes(keys.key(a), &keys)
                && let Some(free) = ('a'..='z').chain('0'..='9').find(|k| !clashes(*k, &keys))
            {
                keys.0[a.index()] = free;
            }
        }
        // A key that is not a letter or digit, or that two actions share,
        // spoils the whole set; the defaults stand then. An action that may
        // be unbound may have no key (#442).
        let distinct = ACTIONS.iter().all(|a| {
            keys.key(*a).is_ascii_alphanumeric() || (a.may_be_unbound() && keys.key(*a) == UNBOUND)
        }) && ACTIONS.iter().enumerate().all(|(i, a)| {
            ACTIONS[i + 1..]
                .iter()
                .all(|b| keys.key(*a) == UNBOUND || keys.key(*a) != keys.key(*b))
        });
        if distinct {
            s.bindings = keys;
        }
        s
    }

    /// The scroll rows' text: 1 (slowest) … 7 (fastest).
    pub fn scroll_label(&self) -> String {
        format!("{} of 7", 7 - self.scroll_index)
    }

    /// Steps the scroll speed: `d` > 0 faster.
    pub fn step_scroll(&mut self, d: i32) {
        self.scroll_index = (self.scroll_index - d).clamp(SCROLL_RANGE.0, SCROLL_RANGE.1);
    }

    /// The display scale as kept: `auto`, `1`, `2` or `3`.
    pub fn display_label(&self) -> String {
        if self.display_scale == crate::game::display::AUTO {
            "auto".into()
        } else {
            self.display_scale.to_string()
        }
    }

    /// Steps the display scale through `game::display::CHOICES` (Auto,
    /// 1x, 2x, 3x), stopping at either end.
    pub fn step_display(&mut self, d: i32) {
        let c = crate::game::display::CHOICES;
        let at = c.iter().position(|x| *x == self.display_scale).unwrap_or(0) as i32;
        self.display_scale = c[(at + d).clamp(0, c.len() as i32 - 1) as usize];
    }

    /// Steps the interface size to the next or previous offered one.
    pub fn step_scale(&mut self, d: i32) {
        let at = SCALES.iter().position(|x| *x == self.ui_scale).unwrap_or(0) as i32;
        self.ui_scale = SCALES[(at + d).clamp(0, SCALES.len() as i32 - 1) as usize];
    }

    /// Steps the 2D sprite filter through [`SpriteFilter::ALL`].
    pub fn step_sprite_filter(&mut self, d: i32) {
        let all = SpriteFilter::ALL;
        let at = all
            .iter()
            .position(|x| *x == self.sprite_filter)
            .unwrap_or(0) as i32;
        self.sprite_filter = all[(at + d).clamp(0, all.len() as i32 - 1) as usize];
    }

    /// Steps the VFX quality tier through [`VfxQuality::ALL`].
    pub fn step_vfx_quality(&mut self, d: i32) {
        let all = VfxQuality::ALL;
        let at = all.iter().position(|x| *x == self.vfx_quality).unwrap_or(0) as i32;
        self.vfx_quality = all[(at + d).clamp(0, all.len() as i32 - 1) as usize];
    }
}

/// Steps a volume by ten percent.
// nocite: our own client setting (volume step)
pub fn step_volume(v: u8, d: i32) -> u8 {
    (i32::from(v) + 10 * d).clamp(0, 100) as u8
}

/// Where the settings are kept.
pub trait Store {
    /// The kept text, if any can be read.
    fn read(&self) -> Option<String>;
    /// Keeps the text.
    fn write(&self, text: &str) -> Result<(), String>;
}

/// A string key-value storage that may refuse (the browser's `localStorage`).
pub trait KeyValue {
    /// The value of a key.
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    /// Sets a key.
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
}

/// The settings in a [`KeyValue`] storage. A storage that refuses reads as
/// empty (defaults) and reports its refusals on writes.
pub struct KvStore<K: KeyValue>(pub K);

impl<K: KeyValue> Store for KvStore<K> {
    fn read(&self) -> Option<String> {
        self.0.get(WEB_KEY).ok().flatten()
    }

    fn write(&self, text: &str) -> Result<(), String> {
        self.0.set(WEB_KEY, text)
    }
}

/// The settings file in a folder.
pub struct FileStore(pub PathBuf);

impl Store for FileStore {
    fn read(&self) -> Option<String> {
        std::fs::read_to_string(&self.0).ok()
    }

    fn write(&self, text: &str) -> Result<(), String> {
        if let Some(dir) = self.0.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        // Written beside the file and renamed over it, so a crash leaves
        // the old file whole.
        let tmp = self.0.with_extension("tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.0).map_err(|e| e.to_string())
    }
}

/// The host systems whose configuration folders differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Host {
    /// Linux and the other Unix systems.
    Unix,
    /// macOS.
    Mac,
    /// Windows.
    Windows,
}

/// The settings file's path under the platform's configuration folder, from
/// an environment lookup. `None` when no absolute folder can be named.
// nocite: our own client setting (the platform's conventional configuration folders)
pub fn config_path(host: Host, env: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let abs = |v: Option<String>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    let base = match host {
        Host::Windows => abs(env("APPDATA")),
        Host::Mac => abs(env("HOME")).map(|h| h.join("Library").join("Application Support")),
        Host::Unix => {
            abs(env("XDG_CONFIG_HOME")).or_else(|| abs(env("HOME")).map(|h| h.join(".config")))
        }
    }?;
    Some(base.join("glasnost").join("settings.txt"))
}

/// The platform's configuration folder (`<config>/glasnost`), or `None` when
/// no absolute folder can be named.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn config_dir() -> Option<PathBuf> {
    let host = if cfg!(windows) {
        Host::Windows
    } else if cfg!(target_os = "macos") {
        Host::Mac
    } else {
        Host::Unix
    };
    config_path(host, |k| std::env::var(k).ok())?
        .parent()
        .map(PathBuf::from)
}

/// The store of this platform: the settings file natively, `localStorage`
/// on the web; `None` when there is nowhere to keep them.
pub fn platform_store() -> Option<Box<dyn Store>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = config_dir()?.join("settings.txt");
        Some(Box::new(FileStore(path)))
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::local_storage().map(|s| Box::new(KvStore(s)) as Box<dyn Store>)
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::KeyValue;

    /// The page's `localStorage`.
    pub struct Local(web_sys::Storage);

    /// `localStorage`, if the browser gives it (it may throw when blocked).
    pub fn local_storage() -> Option<Local> {
        web_sys::window()?.local_storage().ok().flatten().map(Local)
    }

    impl KeyValue for Local {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            self.0.get_item(key).map_err(|e| format!("{e:?}"))
        }

        fn set(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.set_item(key, value).map_err(|e| format!("{e:?}"))
        }
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
