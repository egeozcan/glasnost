//! Local ZIP library. Only the list scrolls. A draft can be abandoned, even
//! when a combination is invalid or the last attempt to apply it failed.

pub mod catalog;
pub mod review;

use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{Point, Rect, SafeArea};
use crate::menu::MenuHit;
use crate::widget::{self, ScrollMetrics, Targets};

/// Active top-level tab inside the Mod Manager panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab {
    /// Local mod library and load-order editor.
    #[default]
    Installed,
    /// Browsable remote community mod catalog.
    Catalog,
}

/// An edit to one draft, catalog control, or remote-mod consent action.
/// Row indices are in display order, including disabled mods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Switch between the Installed and Catalog tabs.
    Tab(Tab),
    /// Open the Catalog tab from the compact scrollable body.
    OpenCatalog,
    /// Choose a file on this device.
    Add,
    /// Add and enable the bundled ZIP offered below the load order.
    AddBundled,
    /// Keep all the ZIPs, use the base game.
    AllOff,
    /// Reorder enabled mods to satisfy declared dependencies.
    Sort,
    /// Enable or disable a row.
    Toggle(usize),
    /// Load this row earlier.
    Up(usize),
    /// Load this row later.
    Down(usize),
    /// Pick a new ZIP for this row, keeping its position and on/off state.
    Replace(usize),
    /// Re-pack and reload an unpacked mod folder in place, keeping its position and on/off state.
    Reload(usize),
    /// Forget the in-memory copy.
    Remove(usize),
    /// Save the current mod order and enabled states as a named profile.
    SaveProfile,
    /// Switch to the next saved load-order profile.
    NextProfile,
    /// Delete the currently active load-order profile.
    DeleteProfile,
    /// Commit the current list.
    Apply,
    /// Abandon changes or close the Mod Manager.
    Cancel,
    /// Focus the catalog search input field.
    CatalogSearchField,
    /// Clear the active catalog search query.
    CatalogClearSearch,
    /// Toggle filtering catalog entries to the active base-game pack.
    CatalogCompatibleOnly,
    /// Reload the active catalog feed from the sticky toolbar.
    CatalogRefresh,
    /// Reload or retry the active catalog feed from the scrollable body.
    CatalogRetry,
    /// Switch to the next configured catalog feed.
    CatalogNextFeed,
    /// Show or hide the custom catalog feed URL form.
    CatalogToggleAddFeed,
    /// Focus the custom catalog feed URL input field.
    CatalogFeedUrlField,
    /// Validate and load the entered custom catalog feed URL.
    CatalogAddFeed,
    /// Remove the currently selected custom catalog feed.
    CatalogRemoveFeed,
    /// Download and inspect the catalog entry at the given display index.
    CatalogDownload(usize),
    /// Accept and install/apply (or stage enabled) the verified remote mod.
    ReviewInstall,
    /// Add (or stage) the verified remote mod disabled.
    ReviewAddDisabled,
    /// Retry a failed remote mod download.
    ReviewRetry,
    /// Cancel, decline, or close the remote mod review modal.
    ReviewClose,
}

impl Action {
    /// Whether this action scrolls with the active scrollable body.
    pub fn in_list(self) -> bool {
        self.row().is_some()
            || matches!(
                self,
                Self::AddBundled
                    | Self::Sort
                    | Self::SaveProfile
                    | Self::NextProfile
                    | Self::DeleteProfile
                    | Self::OpenCatalog
                    | Self::CatalogSearchField
                    | Self::CatalogClearSearch
                    | Self::CatalogCompatibleOnly
                    | Self::CatalogRetry
                    | Self::CatalogNextFeed
                    | Self::CatalogToggleAddFeed
                    | Self::CatalogFeedUrlField
                    | Self::CatalogAddFeed
                    | Self::CatalogRemoveFeed
                    | Self::CatalogDownload(_)
                    | Self::ReviewInstall
                    | Self::ReviewAddDisabled
                    | Self::ReviewRetry
                    | Self::ReviewClose
            )
    }

    fn is_profile(self) -> bool {
        matches!(
            self,
            Self::SaveProfile | Self::NextProfile | Self::DeleteProfile
        )
    }

    fn row(self) -> Option<usize> {
        match self {
            Self::Toggle(i)
            | Self::Up(i)
            | Self::Down(i)
            | Self::Replace(i)
            | Self::Reload(i)
            | Self::Remove(i) => Some(i),
            _ => None,
        }
    }
}

/// The same content labels appear on the menu and in the load order.
#[derive(Clone, Copy, Default)]
pub struct Contents {
    /// Configurable match options.
    pub options: bool,
    /// One or more rule changes.
    pub rules: bool,
    /// Number of gameplay programs (ordinary + campaign mission scripts).
    pub gameplay: usize,
    /// Number of ordinary (non-mission) gameplay scripts.
    pub ordinary_scripts: usize,
    /// Number of campaign mission controller scripts (`mission: true`).
    pub campaign_scripts: usize,
    /// Total campaign missions declared in this archive or active set.
    pub campaign_missions: usize,
    /// Number of solo campaign missions.
    pub campaign_solo: usize,
    /// Number of co-op campaign missions.
    pub campaign_coop: usize,
    /// A Lua opponent.
    pub ai: bool,
    /// Playable layouts.
    pub maps: bool,
    /// Map generators.
    pub generators: bool,
    /// An art pack.
    pub art: bool,
    /// Art declares one or more model animation bindings.
    pub animated_models: bool,
    /// Custom visual effects or unit status styles.
    pub vfx: bool,
    /// Custom terrain or biomes.
    pub tilesets: bool,
    /// Custom strings, display names or tooltip overrides.
    pub strings: bool,
    /// Custom sound effects, voices, announcements or music.
    pub audio: bool,
}

impl Contents {
    /// Update the menu badge with one more enabled row.
    pub fn include(&mut self, row: Self) {
        self.options |= row.options;
        self.rules |= row.rules;
        self.gameplay += row.gameplay;
        self.ordinary_scripts += row.ordinary_scripts;
        self.campaign_scripts += row.campaign_scripts;
        self.campaign_missions += row.campaign_missions;
        self.campaign_solo += row.campaign_solo;
        self.campaign_coop += row.campaign_coop;
        self.ai |= row.ai;
        self.maps |= row.maps;
        self.generators |= row.generators;
        self.art |= row.art;
        self.animated_models |= row.animated_models;
        self.vfx |= row.vfx;
        self.tilesets |= row.tilesets;
        self.strings |= row.strings;
        self.audio |= row.audio;
    }

    /// Only enabled rows get global gameplay script numbers.
    pub fn summary(self, first: Option<usize>) -> String {
        let campaign = if self.campaign_missions > 0 {
            let mut modes = Vec::new();
            if self.campaign_solo > 0 {
                modes.push(format!("{} solo", self.campaign_solo));
            }
            if self.campaign_coop > 0 {
                modes.push(format!("{} co-op", self.campaign_coop));
            }
            let unit = if self.campaign_missions == 1 {
                "mission"
            } else {
                "missions"
            };
            if modes.is_empty() {
                Some(format!("Campaign ({} {unit})", self.campaign_missions))
            } else {
                Some(format!(
                    "Campaign ({} {unit}: {})",
                    self.campaign_missions,
                    modes.join(", ")
                ))
            }
        } else {
            None
        };
        let gameplay = if self.gameplay > 0 {
            let base = first
                .map(|n| script_range(n, self.gameplay))
                .unwrap_or_else(|| "Gameplay Lua".to_owned());
            if self.campaign_scripts > 0 {
                if self.ordinary_scripts > 0 {
                    Some(format!(
                        "{base} ({} ordinary, {} campaign)",
                        self.ordinary_scripts, self.campaign_scripts
                    ))
                } else {
                    Some(format!("{base} ({} campaign)", self.campaign_scripts))
                }
            } else {
                Some(base)
            }
        } else {
            None
        };
        [
            ("Rules", self.rules),
            ("Options", self.options),
            (campaign.as_deref().unwrap_or(""), campaign.is_some()),
            (gameplay.as_deref().unwrap_or(""), gameplay.is_some()),
            ("Lua AI", self.ai),
            ("Maps", self.maps),
            ("Generators", self.generators),
            ("Art", self.art),
            ("Animated models", self.animated_models),
            ("VFX", self.vfx),
            ("Tilesets", self.tilesets),
            ("Strings", self.strings),
            ("Audio", self.audio),
        ]
        .into_iter()
        .filter_map(|(label, has)| has.then_some(label))
        .collect::<Vec<_>>()
        .join(" / ")
    }
}

/// One local archive. Its script numbers depend on the enabled rows above it.
pub struct Item<'a> {
    /// Full manifest label.
    pub name: &'a str,
    /// Optional version string from the manifest.
    pub version: Option<&'a str>,
    /// Optional author name from the manifest.
    pub author: Option<&'a str>,
    /// Optional short single-line summary from the manifest.
    pub description: Option<&'a str>,
    /// Verified module, import, export and dependency declarations.
    pub libraries: Vec<String>,
    /// Optional base-game target label (omitted when compatible with any base game).
    pub target: Option<&'a str>,
    /// Original byte length.
    pub bytes: u32,
    /// Content types present in the archive.
    pub contents: Contents,
    /// Whether it participates in play and sharing.
    pub enabled: bool,
    /// Whether this row came from a local unpacked folder and can be reloaded in place.
    pub reloadable: bool,
}

/// The view of an uncommitted local selection.
pub struct Manager<'a> {
    /// Top to bottom, including disabled ZIPs.
    pub items: Vec<Item<'a>>,
    /// Name and description of an optional built-in ZIP outside the library.
    pub bundled: Option<(&'a str, &'a str)>,
    /// Maximum number of ZIPs retained.
    pub capacity: usize,
    /// Maximum number of mods enabled simultaneously for play and sharing.
    pub max_active: usize,
    /// Names of saved load-order profiles.
    pub profiles: Vec<&'a str>,
    /// Index of the currently active profile in `profiles`, if any.
    pub active_profile: Option<usize>,
    /// Maximum number of saved profiles allowed.
    pub profile_capacity: usize,
    /// Does Apply change the list?
    pub pending: bool,
    /// Does Apply change the game?
    pub reset: bool,
    /// Load order notices, or an active limit blocking Apply.
    pub preview: Result<&'a [String], &'a str>,
    /// Last import or preparation problem. The player can edit or retry.
    pub error: Option<&'a str>,
    /// Optional non-fatal persistence or session-only notice (rendered in
    /// accent colour without a failure prefix).
    pub notice: Option<&'a str>,
    /// A ZIP is being read or an install is being prepared.
    pub busy: bool,
    /// Whether auto-sorting enabled mods by declared dependencies would fix load order.
    pub can_sort: bool,
}

pub(crate) fn file_size(bytes: u32) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", f64::from(bytes) / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", f64::from(bytes) / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn script_range(first: usize, count: usize) -> String {
    if count == 1 {
        format!("Gameplay #{first}")
    } else {
        format!("Gameplay #{first}-{}", first + count - 1)
    }
}

struct Controls {
    targets: Targets<MenuHit>,
    hover: Option<Point>,
    viewport: Rect,
    busy: bool,
}

impl Controls {
    fn button(
        &mut self,
        draw: &mut DrawList,
        rect: Rect,
        action: Action,
        label: &str,
        enabled: bool,
    ) {
        let hit = MenuHit::Manage(action);
        let clip = if action.in_list() {
            self.viewport
        } else {
            rect
        };
        let enabled = enabled && (!self.busy || action == Action::Cancel);
        let label_area = rect.inset(10);
        let visible = label_area.intersect(&clip) == label_area;
        if enabled {
            self.targets.push_focus(rect, hit);
            if visible {
                self.targets.push_hit_clipped(rect, clip, hit);
            }
        }
        let hot = visible
            && self
                .hover
                .is_some_and(|p| clip.contains(p) && rect.contains(p));
        match action {
            Action::Apply | Action::Add => {
                let scale = if font::text_width(label) * 2 + 16 <= rect.w {
                    2
                } else {
                    1
                };
                widget::button_primary(draw, rect, label, hot, enabled && visible, scale);
            }
            Action::Cancel | Action::Remove(_) | Action::AllOff | Action::DeleteProfile => {
                widget::button_quiet(draw, rect, label, hot, enabled && visible)
            }
            _ => widget::button(draw, rect, label, hot, enabled && visible),
        }
    }
}

pub(crate) const LINE: i32 = 18;
pub(crate) const BUTTON: i32 = 44;
pub(crate) const GAP: i32 = 6;
const RESET: &str = "Changing active mods resets setup and the generated map.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Inline,
    Below,
    Split,
}

impl Layout {
    /// Reserve more width for the two long labels. On especially narrow
    /// phones, move them to their own line to keep every tap target usable.
    fn widths(self, width: i32) -> [i32; 5] {
        if self == Self::Split {
            let first = (width - 2 * GAP) / 3;
            let second = (width - GAP) / 2;
            return [
                first,
                first,
                width - 2 * (first + GAP),
                second,
                width - second - GAP,
            ];
        }
        let short = ((width - 4 * GAP - 48) / 5).max(BUTTON);
        let rest = width - 4 * GAP - 3 * short;
        let replace = (rest + 8) / 2;
        [short, short, short, replace, rest - replace]
    }
}

struct Row {
    name: String,
    summary: Option<String>,
    description: String,
    height: i32,
}

impl Row {
    fn new(
        name: String,
        summary: Option<String>,
        description: String,
        text_width: i32,
        layout: Layout,
    ) -> Self {
        let text_h = LINE
            * (font::lines_med(&name, text_width).len()
                + summary
                    .as_deref()
                    .map_or(0, |s| font::lines_med(s, text_width).len())
                + font::lines_med(&description, text_width).len()) as i32;
        let height = 2 * GAP
            + match layout {
                Layout::Inline => text_h.max(BUTTON),
                Layout::Below => text_h + GAP + BUTTON,
                Layout::Split => text_h + 2 * (GAP + BUTTON),
            };
        Self {
            name,
            summary,
            description,
            height,
        }
    }

    fn button_y(&self, layout: Layout, action: Action) -> i32 {
        match layout {
            Layout::Inline => (self.height - BUTTON) / 2,
            Layout::Split
                if !matches!(
                    action,
                    Action::Replace(_) | Action::Reload(_) | Action::Remove(_) | Action::AddBundled
                ) =>
            {
                self.height - 2 * (GAP + BUTTON)
            }
            _ => self.height - GAP - BUTTON,
        }
    }

    // Reveal the name and controls together. In a short landscape window
    // the row itself may not fit, so give the controls priority.
    fn reveal(&self, y: i32, layout: Layout, action: Action, viewport: i32, offset: i32) -> i32 {
        let (top, h) = if self.height <= viewport {
            (y, self.height)
        } else {
            (y + self.button_y(layout, action), BUTTON)
        };
        let margin = GAP.min((viewport - h).max(0) / 2);
        if top < offset {
            top - margin
        } else if top + h > offset + viewport {
            top + h + margin - viewport
        } else {
            offset
        }
    }
}

impl Manager<'_> {
    fn intro(&self, inline_reset: bool) -> Vec<(&str, Rgba)> {
        let count = self.items.len();
        let mut intro = Vec::<(&str, Rgba)>::new();
        if let Some(message) = self.error {
            intro.push(("Change failed. Your game is unchanged.", colour::BAD));
            intro.push((message, colour::TEXT));
        }
        if let Some(notice) = self.notice {
            intro.push((notice, colour::ACCENT));
        }
        if let Err(message) = self.preview {
            intro.push(("Cannot apply this combination", colour::BAD));
            intro.push((message, colour::TEXT));
        }
        if count == 0 {
            intro.push(("CHOOSE MODS", colour::ACCENT));
            intro.push((
                "Enable a built-in mod or add a ZIP, then choose Apply.",
                colour::TEXT,
            ));
            intro.push((
                "Your mod library and profiles are saved when you apply.",
                colour::DIM,
            ));
        } else {
            intro.push(("LOAD ORDER", colour::ACCENT));
            intro.push((
                "Mods load from top to bottom. Later rule changes win.",
                colour::TEXT,
            ));
            if self
                .items
                .iter()
                .any(|m| m.enabled && m.contents.gameplay > 0)
            {
                intro.push(("Gameplay Lua affects all sides.", colour::ACCENT));
            }
            if self
                .items
                .iter()
                .any(|m| m.enabled && m.contents.campaign_scripts > 0)
            {
                intro.push((
                    "Campaign scripts run only during their bound campaign missions.",
                    colour::ACCENT,
                ));
            }
            if count == self.capacity {
                intro.push(("List full. Remove a mod to add another.", colour::ACCENT));
            }
        }
        if inline_reset {
            intro.push((RESET, colour::ACCENT));
        }
        if let Ok(changes) = self.preview
            && !changes.is_empty()
        {
            intro.push(("LOAD ORDER NOTICES", colour::ACCENT));
            intro.extend(
                changes
                    .iter()
                    .map(|message| (message.as_str(), colour::TEXT)),
            );
        }
        intro
    }

    fn rows(&self, text_width: i32, layout: Layout) -> Vec<Row> {
        let mut next = 1;
        let mut rows: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let name = match m.version {
                    Some(v) if v.starts_with(['v', 'V']) => format!("{}. {}  {v}", i + 1, m.name),
                    Some(v) => format!("{}. {}  v{v}", i + 1, m.name),
                    None => format!("{}. {}", i + 1, m.name),
                };
                let summary = m.description.map(str::to_owned);
                let kinds = m.contents.summary(m.enabled.then_some(next));
                let mut meta = Vec::with_capacity(4);
                if let Some(author) = m.author {
                    meta.push(format!("by {author}"));
                }
                if let Some(target) = m.target {
                    meta.push(target.to_owned());
                }
                meta.push(file_size(m.bytes));
                if !kinds.is_empty() {
                    meta.push(kinds);
                }
                meta.extend(m.libraries.iter().cloned());
                let description = meta.join("   /   ");
                if m.enabled {
                    next += m.contents.gameplay;
                }
                Row::new(name, summary, description, text_width, layout)
            })
            .collect();
        if let Some((name, description)) = self.bundled {
            rows.push(Row::new(
                format!("{name}   /   Built in   /   Off"),
                None,
                description.into(),
                text_width,
                if layout == Layout::Split {
                    Layout::Below
                } else {
                    layout
                },
            ));
        }
        rows
    }

    /// Draw a draft with persistent file and commit controls. The middle
    /// pane has a single column on phones and inline actions on desktop.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
        reveal: Option<Action>,
    ) -> (DrawList, Targets<MenuHit>, ScrollMetrics, i32) {
        let mut d = DrawList::new();
        d.fill(Rect::new(0, 0, size.0, size.1), colour::BACKDROP);
        let available = Rect::new(
            safe.left,
            safe.top,
            (size.0 - safe.left - safe.right).max(1),
            (size.1 - safe.top - safe.bottom).max(1),
        );
        let w = available.w.min(824);
        let h = available.h.min(718);
        let panel = Rect::new(
            available.x + (available.w - w) / 2,
            available.y + (available.h - h) / 2,
            w,
            h,
        );
        let scale = if w >= 420 && h >= 300 { 2 } else { 1 };
        let top = widget::panel_scaled(&mut d, panel, Some("MOD MANAGER"), scale);
        let count = self.items.len();
        let state = if self.busy {
            "Working..."
        } else if self.preview.is_err() {
            "Cannot apply"
        } else if self.pending {
            "Pending"
        } else if count == 0 {
            "Base game"
        } else {
            "Applied"
        };
        // A newly added or moved row may scroll load order notices
        // above the viewport. Keep a reminder in the title bar.
        let title_width = font::text_width("MOD MANAGER") * scale + 16;
        let status_width = w - title_width - 6;
        let mut status = format!("{count}/{}   {state}", self.capacity);
        let mut ink = colour::TEXT;
        if let Ok(changes) = self.preview
            && !changes.is_empty()
        {
            let suffix = if changes.len() == 1 {
                "notice"
            } else {
                "notices"
            };
            let full = format!("{status}   /   {} {suffix}", changes.len());
            status = if font::text_width_med(&full) <= status_width {
                full
            } else {
                format!("{state}   /   {} {suffix}", changes.len())
            };
            ink = colour::ACCENT;
        }
        d.text_right_med(
            Rect::new(
                panel.x + title_width,
                panel.y + 1,
                status_width,
                top - panel.y - 2,
            ),
            &status,
            ink,
        );

        let margin = if w >= 420 { 16 } else { 9 };
        let x = panel.x + margin;
        let inner = (w - 2 * margin).max(1);
        let layout = if inner >= 602 {
            Layout::Inline
        } else if inner - 10 >= 5 * BUTTON + 4 * GAP + 24 {
            Layout::Below
        } else {
            Layout::Split
        };
        let actions_width = if layout == Layout::Inline {
            356
        } else {
            inner - 10
        };
        let widths = layout.widths(actions_width);
        let text_width = if layout == Layout::Inline {
            inner - actions_width - 30
        } else {
            inner - 20
        };
        let footer = panel.bottom() - BUTTON - GAP;
        let warnings = if self.reset && h >= 360 {
            font::lines_med(RESET, inner)
        } else {
            Vec::new()
        };
        let bottom = footer - GAP - warnings.len() as i32 * LINE;
        // On short screens share one toolbar so that even a landscape
        // phone with large insets can reveal a full row of touch targets.
        let toolbar = BUTTON + 2 * GAP;
        let compact = bottom - top - toolbar < 2 * BUTTON;
        let start = if compact { top } else { top + toolbar };
        let viewport = Rect::new(panel.x + 1, start, w - 2, (bottom - start).max(1));
        let mut c = Controls {
            targets: Targets::new(),
            hover,
            viewport,
            busy: self.busy,
        };

        let half = ((inner - GAP) / 2).min(186);
        let pair = |x, y, span: i32| {
            let width = ((span - GAP) / 2).min(half);
            [
                Rect::new(x, y, width, BUTTON),
                Rect::new(x + span - width, y, width, BUTTON),
            ]
        };
        let ([add, off], [cancel, apply], catalog_rect) = if compact {
            let span = (inner - GAP) / 2;
            (
                pair(x, footer, span),
                pair(x + inner - span, footer, span),
                None,
            )
        } else if layout == Layout::Inline {
            let mid_x = x + half + GAP;
            let mid_w = (inner - 2 * half - 2 * GAP).max(1);
            let cat_w = 120.min((mid_w - GAP) / 2).max(BUTTON.min(mid_w));
            let cat_r = Rect::new(mid_x + mid_w - cat_w, top + GAP, cat_w, BUTTON);
            (
                pair(x, top + GAP, inner),
                pair(x, footer, inner),
                Some(cat_r),
            )
        } else {
            let third = ((inner - 2 * GAP) / 3).max(1);
            let last = (inner - 2 * (third + GAP)).max(1);
            let add_r = Rect::new(x, top + GAP, third, BUTTON);
            let cat_r = Rect::new(x + third + GAP, top + GAP, third, BUTTON);
            let off_r = Rect::new(x + 2 * (third + GAP), top + GAP, last, BUTTON);
            ([add_r, off_r], pair(x, footer, inner), Some(cat_r))
        };
        let active = self.items.iter().filter(|m| m.enabled).count();
        c.button(&mut d, add, Action::Add, "Add ZIP", count < self.capacity);
        let off_label = if !compact && off.w >= font::text_width_med("Turn all off") + 12 {
            "Turn all off"
        } else {
            "All off"
        };
        c.button(&mut d, off, Action::AllOff, off_label, active > 0);
        if layout == Layout::Inline && !compact {
            let max_active = self.max_active.max(1);
            let ink = if active > max_active {
                colour::BAD
            } else {
                colour::TEXT
            };
            let text_x = x + half + GAP;
            let text_w =
                catalog_rect.map_or(inner - 2 * half, |cat_r| (cat_r.x - text_x - GAP).max(1));
            d.text_centred_med(
                Rect::new(text_x, top + GAP, text_w, BUTTON),
                &format!("{active}/{max_active} enabled"),
                ink,
            );
        }

        let lines: Vec<_> = self
            .intro(self.reset && warnings.is_empty())
            .into_iter()
            .flat_map(|(text, ink)| {
                font::lines_med(text, inner - 6)
                    .into_iter()
                    .map(move |line| (line, ink))
            })
            .collect();
        let intro_text_h = lines.len() as i32 * LINE;
        let sort_y = GAP + intro_text_h + GAP;
        let intro_h = if self.can_sort {
            sort_y + BUTTON + 2 * GAP
        } else {
            intro_text_h + GAP * 3
        };
        let rows = self.rows(text_width, layout);
        let rows_h: i32 = rows.iter().map(|r| r.height + GAP).sum();
        let show_profiles = !self.items.is_empty() || !self.profiles.is_empty();
        let profile_label =
            if let Some(i) = self.active_profile.filter(|&i| i < self.profiles.len()) {
                if self.profiles.len() > 1 {
                    format!(
                        "Profile: {}  ({}/{})",
                        self.profiles[i],
                        i + 1,
                        self.profiles.len()
                    )
                } else {
                    format!("Profile: {}", self.profiles[i])
                }
            } else if !self.profiles.is_empty() {
                format!("Profile: Custom  ({} saved)", self.profiles.len())
            } else {
                "Profile: Custom".to_owned()
            };
        let profile_text_lines = font::lines_med(&profile_label, text_width);
        let profile_text_h = LINE * (1 + profile_text_lines.len() as i32);
        let profile_h = 2 * GAP
            + if layout == Layout::Inline {
                profile_text_h.max(BUTTON)
            } else {
                profile_text_h + GAP + BUTTON
            };
        let profile_btn_y = if layout == Layout::Inline {
            (profile_h - BUTTON) / 2
        } else {
            profile_h - GAP - BUTTON
        };
        let profile_y = intro_h + rows_h;
        let profiles_total_h = if show_profiles { profile_h + GAP } else { 0 };
        let open_catalog_y = profile_y + profiles_total_h;
        let open_catalog_h = if compact { BUTTON + GAP } else { 0 };
        let metrics = ScrollMetrics {
            viewport,
            content_h: intro_h + rows_h + profiles_total_h + open_catalog_h,
        };
        let mut scroll = metrics.clamp(scroll);
        if let Some(action) = reveal.filter(|a| a.in_list()) {
            if action == Action::Sort {
                if self.can_sort {
                    let margin = GAP.min((viewport.h - BUTTON).max(0) / 2);
                    if sort_y < scroll {
                        scroll = metrics.clamp(sort_y - margin);
                    } else if sort_y + BUTTON > scroll + viewport.h {
                        scroll = metrics.clamp(sort_y + BUTTON + margin - viewport.h);
                    }
                }
            } else if action == Action::OpenCatalog {
                if compact {
                    let margin = GAP.min((viewport.h - BUTTON).max(0) / 2);
                    if open_catalog_y < scroll {
                        scroll = metrics.clamp(open_catalog_y - margin);
                    } else if open_catalog_y + BUTTON > scroll + viewport.h {
                        scroll = metrics.clamp(open_catalog_y + BUTTON + margin - viewport.h);
                    }
                }
            } else if action.is_profile() {
                if show_profiles {
                    let (p_top, p_h) = if profile_h <= viewport.h {
                        (profile_y, profile_h)
                    } else {
                        (profile_y + profile_btn_y, BUTTON)
                    };
                    let margin = GAP.min((viewport.h - p_h).max(0) / 2);
                    if p_top < scroll {
                        scroll = metrics.clamp(p_top - margin);
                    } else if p_top + p_h > scroll + viewport.h {
                        scroll = metrics.clamp(p_top + p_h + margin - viewport.h);
                    }
                }
            } else if let Some(i) = action
                .row()
                .or_else(|| (action == Action::AddBundled).then_some(count))
                && let Some(row) = rows.get(i)
            {
                let y = intro_h + rows[..i].iter().map(|r| r.height + GAP).sum::<i32>();
                scroll = metrics.clamp(row.reveal(y, layout, action, viewport.h, scroll));
            }
        }
        let mut body = DrawList::new();
        let mut y = start - scroll + GAP;
        for (line, ink) in lines {
            body.text_left_med(Rect::new(x, y, inner - 6, LINE), line, ink);
            y += LINE;
        }
        if self.can_sort {
            y += GAP;
            let sort_label = if inner >= font::text_width_med("Auto-sort load order") + 24 {
                "Auto-sort load order"
            } else {
                "Auto-sort"
            };
            let sort_w = inner.min(220);
            c.button(
                &mut body,
                Rect::new(x, y, sort_w, BUTTON),
                Action::Sort,
                sort_label,
                true,
            );
            y += BUTTON + 2 * GAP;
        } else {
            y += 2 * GAP;
        }
        for (i, row) in rows.into_iter().enumerate() {
            let height = row.height;
            let on = self.items.get(i).is_some_and(|item| item.enabled);
            let ink = if on { colour::GOOD } else { colour::DIM };
            body.fill(Rect::new(x, y, inner, height), colour::BACKDROP);
            body.fill(Rect::new(x, y, 3, height), ink);
            let mut line_y = y + GAP;
            for line in font::lines_med(&row.name, text_width) {
                body.text_left_med(
                    Rect::new(x + 6, line_y, text_width, LINE),
                    line,
                    colour::TEXT,
                );
                line_y += LINE;
            }
            if let Some(summary) = &row.summary {
                for line in font::lines_med(summary, text_width) {
                    body.text_left_med(
                        Rect::new(x + 6, line_y, text_width, LINE),
                        line,
                        colour::DIM,
                    );
                    line_y += LINE;
                }
            }
            for line in font::lines_med(&row.description, text_width) {
                body.text_left_med(
                    Rect::new(x + 6, line_y, text_width, LINE),
                    line,
                    colour::DIM,
                );
                line_y += LINE;
            }
            let left = x + inner - actions_width - 5;
            if i == count {
                let width = if layout == Layout::Inline {
                    130
                } else {
                    actions_width
                };
                let ay = y + row.button_y(layout, Action::AddBundled);
                c.button(
                    &mut body,
                    Rect::new(x + inner - width - 5, ay, width, BUTTON),
                    Action::AddBundled,
                    "Enable",
                    count < self.capacity,
                );
                y += height + GAP;
                break;
            }
            let mut ax = left;
            let reloadable = self.items.get(i).is_some_and(|item| item.reloadable);
            let (slot4_action, slot4_label) = if reloadable {
                (Action::Reload(i), "Reload")
            } else {
                let replace = if widths[3] >= font::text_width_med("Replace ZIP") + 4 {
                    "Replace ZIP"
                } else {
                    "Replace"
                };
                (Action::Replace(i), replace)
            };
            let buttons = [
                (Action::Toggle(i), if on { "On" } else { "Off" }, true),
                (Action::Up(i), "Up", i > 0),
                (Action::Down(i), "Down", i + 1 < count),
                (slot4_action, slot4_label, true),
                (Action::Remove(i), "Remove", true),
            ];
            for ((action, label, enabled), bw) in buttons.into_iter().zip(widths) {
                if layout == Layout::Split
                    && matches!(action, Action::Replace(_) | Action::Reload(_))
                {
                    ax = left;
                }
                let ay = y + row.button_y(layout, action);
                c.button(
                    &mut body,
                    Rect::new(ax, ay, bw, BUTTON),
                    action,
                    label,
                    enabled,
                );
                if matches!(action, Action::Toggle(_)) {
                    body.fill(Rect::new(ax + 5, ay + BUTTON - 5, bw - 10, 2), ink);
                }
                ax += bw + GAP;
            }
            y += height + GAP;
        }
        if show_profiles {
            body.fill(Rect::new(x, y, inner, profile_h), colour::BACKDROP);
            body.fill(
                Rect::new(x, y, 3, profile_h),
                if self.active_profile.is_some() {
                    colour::ACCENT
                } else {
                    colour::DIM
                },
            );
            let mut line_y = y + GAP;
            body.text_left_med(
                Rect::new(x + 6, line_y, text_width, LINE),
                "PROFILES",
                colour::ACCENT,
            );
            line_y += LINE;
            for line in profile_text_lines {
                body.text_left_med(
                    Rect::new(x + 6, line_y, text_width, LINE),
                    line,
                    colour::TEXT,
                );
                line_y += LINE;
            }
            let left = x + inner - actions_width - 5;
            let third = ((actions_width - 2 * GAP) / 3).max(1);
            let p_widths = [third, third, (actions_width - 2 * (third + GAP)).max(1)];
            let can_switch = !self.profiles.is_empty();
            let can_save =
                !self.items.is_empty() && self.profiles.len() < self.profile_capacity.max(1);
            let can_delete = self.active_profile.is_some_and(|i| i < self.profiles.len());
            let mut ax = left;
            let ay = y + profile_btn_y;
            for ((action, label, enabled), bw) in [
                (Action::NextProfile, "Switch", can_switch),
                (Action::SaveProfile, "Save", can_save),
                (Action::DeleteProfile, "Delete", can_delete),
            ]
            .into_iter()
            .zip(p_widths)
            {
                c.button(
                    &mut body,
                    Rect::new(ax, ay, bw, BUTTON),
                    action,
                    label,
                    enabled,
                );
                ax += bw + GAP;
            }
            y += profile_h + GAP;
        }
        if compact {
            let cat_label = if inner >= font::text_width_med("Browse catalog") + 24 {
                "Browse catalog"
            } else {
                "Catalog"
            };
            c.button(
                &mut body,
                Rect::new(x, y, inner, BUTTON),
                Action::OpenCatalog,
                cat_label,
                true,
            );
        }
        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        if metrics.overflows() {
            widget::scrollbar(
                &mut d,
                Rect::new(viewport.right() - 7, start + 2, 6, viewport.h - 4),
                scroll,
                viewport.h,
                metrics.content_h,
            );
        }
        for (i, text) in warnings.iter().enumerate() {
            d.text_left_med(
                Rect::new(x, bottom + i as i32 * LINE, inner, LINE),
                text,
                colour::ACCENT,
            );
        }
        if let Some(cat_r) = catalog_rect {
            c.button(&mut d, cat_r, Action::Tab(Tab::Catalog), "Catalog", true);
        }
        c.button(&mut d, cancel, Action::Cancel, "Cancel", true);
        c.button(&mut d, apply, Action::Apply, "Apply", self.preview.is_ok());
        (d, c.targets, metrics, scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netmenu::{
        NetHit,
        share::{Dialog, ShareMod, Stage},
    };

    fn inset() -> SafeArea {
        SafeArea {
            left: 12,
            right: 12,
            top: 21,
            bottom: 32,
        }
    }

    fn manager(names: &[String]) -> Manager<'_> {
        Manager {
            bundled: Some(("Comic Boom", "Adds a BOOM! when a vehicle is destroyed.")),
            items: names
                .iter()
                .enumerate()
                .map(|(i, name)| Item {
                    name,
                    version: None,
                    author: None,
                    description: None,
                    target: None,
                    libraries: vec![],
                    contents: Contents {
                        options: false,
                        rules: true,
                        gameplay: 1,
                        ai: true,
                        maps: true,
                        generators: true,
                        art: true,
                        strings: true,
                        audio: true,
                        ..Contents::default()
                    },
                    bytes: 42,
                    enabled: i % 2 == 0,
                    reloadable: false,
                })
                .collect(),
            capacity: 8,
            max_active: 8,
            profiles: Vec::new(),
            active_profile: None,
            profile_capacity: 16,
            pending: true,
            reset: true,
            preview: Ok(&[]),
            error: None,
            notice: None,
            busy: false,
            can_sort: false,
        }
    }

    #[test]
    fn full_names_ranges_and_diagnostics_survive_on_an_inset_phone() {
        let names = (1..=8)
            .map(|i| format!("{}  V{i}", "W".repeat(28)))
            .collect::<Vec<_>>();
        let mut m = manager(&names);
        let reason = format!("unknown ID {}  v2. Remove an unused mod.", "X".repeat(140));
        m.error = Some(&reason);
        let share = Dialog {
            has_options: false,
            saved: None,
            mission_summary: None,
            mods: m
                .items
                .iter()
                .filter(|m| m.enabled)
                .map(|m| ShareMod {
                    name: m.name.into(),
                    zip: m.bytes,
                    gameplay: 1,
                    ai: true,
                    generators: true,
                })
                .collect(),
            layout: 100,
            stage: Stage::Offer,
        };
        let size = (320, 480);
        let (draw, _, metrics, _) = m.view(size, inset(), None, 0, None);
        let (dialog, _, scroll) = share.view(size, inset(), None, 0);
        let rows = draw.texts().concat();
        let offer = dialog.texts().concat();
        assert!(rows.contains(&reason), "{rows}");
        assert!(metrics.overflows() && scroll.overflows());
        for (i, name) in names.iter().enumerate() {
            assert!(rows.contains(name), "{rows}");
            assert_eq!(offer.contains(name), i % 2 == 0, "{offer}");
        }
        for i in 1..=4 {
            let number = format!("Gameplay #{i}");
            assert!(
                rows.contains(&number) && offer.contains(&number),
                "{rows} {offer}"
            );
        }
        assert!(offer.contains("Total  268 B") && offer.contains("Generated map  100 B"));
        let (_, targets, _) = share.view(size, inset(), None, scroll.max_scroll());
        for hit in [NetHit::Accept, NetHit::Back] {
            let r = targets.rect_of(&hit).unwrap();
            assert_eq!(r.h, BUTTON);
            assert_eq!(r.intersect(&scroll.viewport), r);
        }
    }

    #[test]
    fn wrapped_versions_differ_visibly_by_a_single_space_in_both_lists() {
        use crate::draw::Prim;
        // Check the position of the V glyph. Comparing the concatenated
        // strings alone would also accept invisible trailing spaces.
        fn suffix(draw: &DrawList) -> Option<(i32, i32)> {
            draw.prims.iter().find_map(|p| match p {
                Prim::TextMed { text, x, y, .. } => text.strip_suffix("V2").map(|before| {
                    let offset: i32 = before.chars().map(font::advance_med).sum();
                    (x + offset, *y)
                }),
                Prim::Clip { list, .. } | Prim::Layer { list, .. } => suffix(list),
                _ => None,
            })
        }
        let positions = |spaces| {
            let names = [
                format!("{}{}V2", "W".repeat(28), " ".repeat(spaces)),
                "Next".into(),
            ];
            let manager = manager(&names);
            let consent = Dialog {
                has_options: false,
                saved: None,
                mission_summary: None,
                mods: names
                    .iter()
                    .map(|name| ShareMod {
                        name: name.clone(),
                        zip: 88,
                        ai: true,
                        generators: false,
                        gameplay: 0,
                    })
                    .collect(),
                layout: 0,
                stage: Stage::Offer,
            };
            let (draw, ..) = manager.view((320, 480), inset(), None, 0, None);
            let (dialog, ..) = consent.view((320, 480), inset(), None, 0);
            (suffix(&draw).unwrap(), suffix(&dialog).unwrap())
        };
        let (one, offered_one) = positions(1);
        let (two, offered_two) = positions(2);
        assert_ne!(one, two);
        assert_ne!(offered_one, offered_two);
    }

    #[test]
    fn bundled_mod_is_reachable_on_short_screens_and_respects_the_zip_limit() {
        let names = vec!["One".into(), "Two".into(), "Three".into()];
        let mut m = manager(&names);
        let action = Action::AddBundled;
        for size in [(264, 195), (320, 480), (960, 600)] {
            let (_, targets, metrics, _) = m.view(size, inset(), None, 0, Some(action));
            let r = targets.rect_of(&MenuHit::Manage(action)).unwrap();
            assert_eq!(r.h, BUTTON);
            assert!(r.y >= metrics.viewport.y && r.bottom() <= metrics.viewport.bottom());
        }
        m.capacity = names.len();
        let (_, targets, ..) = m.view((960, 600), inset(), None, 0, Some(action));
        assert!(targets.rect_of(&MenuHit::Manage(action)).is_none());
    }

    #[test]
    fn revealing_a_row_includes_its_label_or_prioritises_the_controls_if_too_short() {
        let names = vec!["One".into(), "Two".into(), "Three".into(), "Four".into()];
        let m = manager(&names);
        for size in [(320, 480), (320, 240)] {
            for i in [3, 0] {
                let action = Action::Toggle(i);
                let initial = if i == 0 { i32::MAX } else { 0 };
                let (_, targets, metrics, _) = m.view(size, inset(), None, initial, Some(action));
                let button = targets.rect_of(&MenuHit::Manage(action)).unwrap();
                assert_eq!(button.h, BUTTON);
                let row = &m.rows(258, Layout::Below)[i];
                if metrics.viewport.h >= row.height {
                    let top = button.y - row.button_y(Layout::Below, action);
                    assert!(
                        top >= metrics.viewport.y && top + row.height <= metrics.viewport.bottom()
                    );
                }
            }
        }
    }

    #[test]
    fn a_scrolled_manager_keeps_the_notice_count_and_disabled_scripts_get_no_number() {
        let names = vec!["Early".into(), "Disabled".into(), "Later".into()];
        let mut m = manager(&names);
        let changes = ["Later replaces the Lua opponent.".to_string()];
        m.preview = Ok(&changes);
        for size in [(320, 320), (960, 600)] {
            let (draw, _, _, _) = m.view(size, inset(), None, i32::MAX, None);
            let copy = draw.texts().concat();
            assert!(copy.contains("1 notice"), "{copy}");
            assert!(copy.contains(&changes[0]), "{copy}");
            assert!(
                copy.contains("Gameplay #2") && !copy.contains("Gameplay #3"),
                "{copy}"
            );
            assert!(copy.contains("Gameplay Lua / Lua AI"), "{copy}");
        }
    }

    #[test]
    fn replace_stays_visible_and_reachable_at_capacity_even_on_a_split_row() {
        let names = (1..=8)
            .map(|i| format!("{} {i}", "W".repeat(30)))
            .collect::<Vec<_>>();
        let mut m = manager(&names);
        for size in [
            (264, 195),
            (319, 240),
            (320, 480),
            (360, 480),
            (720, 400),
            (960, 600),
        ] {
            let (draw, initial, metrics, _) = m.view(size, inset(), None, 0, None);
            assert!(initial.rect_of(&MenuHit::Manage(Action::Add)).is_none());
            assert_eq!(
                draw.texts()
                    .iter()
                    .filter(|s| matches!(**s, "Replace" | "Replace ZIP"))
                    .count(),
                names.len()
            );
            for stop in &initial.stops {
                let MenuHit::Manage(action) = stop.main else {
                    panic!()
                };
                if !action.in_list() {
                    continue;
                }
                let (_, targets, _, _) = m.view(size, inset(), None, 0, Some(action));
                let rect = targets.rect_of(&stop.main).unwrap();
                assert_eq!(rect.h, BUTTON);
                assert!(rect.w >= BUTTON);
                assert_eq!(rect.intersect(&metrics.viewport), rect);
                assert_eq!(targets.hit(rect.centre()), Some(stop.main));
                assert!(
                    targets
                        .list
                        .iter()
                        .all(|(other, hit)| *hit == stop.main || other.intersect(&rect).is_empty())
                );
            }
        }
        m.busy = true;
        let (_, targets, ..) = m.view((960, 600), inset(), None, 0, None);
        assert_eq!(targets.stops.len(), 1);
        assert_eq!(targets.stops[0].main, MenuHit::Manage(Action::Cancel));
    }

    #[test]
    fn controls_stay_clear_of_sticky_bars_and_invisible_labels_never_accept_clicks() {
        let names = vec!["One".into(), "Two".into(), "Three".into()];
        let m = manager(&names);
        for size in [
            (264, 195),
            (320, 195),
            (320, 240),
            (320, 480),
            (480, 208),
            (480, 250),
            (720, 210),
            (720, 400),
            (960, 600),
        ] {
            let (_, initial, metrics, _) = m.view(size, inset(), None, 0, None);
            assert!(metrics.viewport.h >= BUTTON);
            let safe = Rect::new(12, 21, size.0 - 24, size.1 - 53);
            assert!(initial.rect_of(&MenuHit::Manage(Action::Up(0))).is_none());
            assert!(initial.rect_of(&MenuHit::Manage(Action::Down(2))).is_none());
            for scroll in (0..=metrics.max_scroll())
                .step_by(5)
                .chain([metrics.max_scroll()])
            {
                let (_, targets, _, _) = m.view(size, inset(), None, scroll, None);
                for stop in &targets.stops {
                    let MenuHit::Manage(action) = stop.main else {
                        panic!()
                    };
                    let r = targets.rect_of(&stop.main);
                    let label = stop.rect.inset(10);
                    if action.in_list() {
                        assert_eq!(r.is_some(), label.intersect(&metrics.viewport) == label);
                    } else {
                        assert_eq!(r, initial.rect_of(&stop.main));
                        assert!(!metrics.viewport.contains(r.unwrap().centre()));
                    }
                    if let Some(r) = r {
                        assert_eq!(r.intersect(&safe), r);
                        assert_eq!(targets.hit(r.centre()), Some(stop.main));
                        assert!(r.w >= BUTTON && stop.rect.h >= BUTTON);
                    }
                }
            }
        }
    }

    #[test]
    fn metadata_and_auto_sort_render_cleanly_on_phone_and_desktop() {
        let mut m = Manager {
            bundled: None,
            items: vec![
                Item {
                    name: "Alpha Overhaul",
                    version: Some("1.2.0"),
                    author: Some("Jane Doe"),
                    description: Some("Rebalances naval units and opening credits."),
                    target: Some("Free Pack"),
                    libraries: vec![],
                    contents: Contents {
                        rules: true,
                        ..Contents::default()
                    },
                    bytes: 2048,
                    enabled: true,
                    reloadable: false,
                },
                Item {
                    name: "Legacy Patch",
                    version: None,
                    author: None,
                    description: None,
                    target: None,
                    libraries: vec![],
                    contents: Contents {
                        ai: true,
                        ..Contents::default()
                    },
                    bytes: 512,
                    enabled: true,
                    reloadable: false,
                },
            ],
            capacity: 8,
            max_active: 8,
            profiles: Vec::new(),
            active_profile: None,
            profile_capacity: 16,
            pending: true,
            reset: true,
            preview: Err("Alpha Overhaul must load after 'legacy-patch'."),
            error: None,
            notice: None,
            busy: false,
            can_sort: true,
        };
        for size in [(264, 195), (320, 480), (960, 600)] {
            for initial_scroll in [0, i32::MAX] {
                let (draw, targets, metrics, _) =
                    m.view(size, inset(), None, initial_scroll, Some(Action::Sort));
                let text = draw.texts().concat();
                assert!(text.contains("Alpha Overhaul  v1.2.0"), "{text}");
                assert!(text.contains("by Jane Doe"), "{text}");
                assert!(text.contains("Free Pack"), "{text}");
                assert!(
                    text.contains("Rebalances naval units and opening credits."),
                    "{text}"
                );
                assert!(text.contains("Legacy Patch"), "{text}");
                assert!(targets.rect_of(&MenuHit::Manage(Action::Apply)).is_none());
                let sort = targets.rect_of(&MenuHit::Manage(Action::Sort)).unwrap();
                assert_eq!(sort.h, BUTTON);
                assert_eq!(sort.intersect(&metrics.viewport), sort);
                assert_eq!(
                    targets.hit(sort.centre()),
                    Some(MenuHit::Manage(Action::Sort))
                );
            }
        }
        // Very narrow viewport (inner < BUTTON) must not overflow or panic.
        let (_, _, narrow_metrics, _) =
            m.view((60, 240), SafeArea::default(), None, 0, Some(Action::Sort));
        assert!(narrow_metrics.viewport.w > 0);
        // When `can_sort` is false, revealing `Action::Sort` must not fall through
        // to the bundled mod row at `rows[count]`.
        m.can_sort = false;
        m.bundled = Some(("Comic Boom", "Adds a BOOM! when a vehicle is destroyed."));
        let (_, targets, _, scroll) = m.view((264, 195), inset(), None, 0, Some(Action::Sort));
        assert_eq!(scroll, 0);
        assert!(targets.rect_of(&MenuHit::Manage(Action::Sort)).is_none());
    }

    #[test]
    fn profile_bar_renders_and_remains_reachable_across_desktop_phone_and_short_landscape() {
        let names = vec!["Alpha".into(), "Beta".into(), "Gamma".into()];
        let mut m = manager(&names);
        m.capacity = 32;
        m.max_active = 8;
        m.profiles = vec!["Skirmish", "Heavy"];
        m.active_profile = Some(0);
        m.profile_capacity = 16;

        for size in [(960, 600), (320, 480), (264, 195)] {
            for action in [
                Action::NextProfile,
                Action::SaveProfile,
                Action::DeleteProfile,
            ] {
                let (draw, targets, metrics, _) = m.view(size, inset(), None, 0, Some(action));
                let text = draw.texts().concat();
                assert!(text.contains("PROFILES"), "{size:?} {text}");
                assert!(text.contains("Profile: Skirmish  (1/2)"), "{size:?} {text}");
                let rect = targets
                    .rect_of(&MenuHit::Manage(action))
                    .unwrap_or_else(|| panic!("missing {action:?} at {size:?}"));
                assert_eq!(rect.h, BUTTON, "{size:?} {action:?}");
                assert!(rect.w >= BUTTON, "{size:?} {action:?} {rect:?}");
                assert_eq!(
                    rect.intersect(&metrics.viewport),
                    rect,
                    "{size:?} {action:?} outside viewport"
                );
                assert_eq!(
                    targets.hit(rect.centre()),
                    Some(MenuHit::Manage(action)),
                    "{size:?} {action:?}"
                );
            }
        }

        // With no active profile, Delete is disabled while Switch and Save stay enabled.
        m.active_profile = None;
        let (draw, targets, ..) = m.view((960, 600), inset(), None, 0, Some(Action::SaveProfile));
        assert!(draw.texts().concat().contains("Profile: Custom  (2 saved)"));
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::NextProfile))
                .is_some()
        );
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::SaveProfile))
                .is_some()
        );
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::DeleteProfile))
                .is_none()
        );

        // With empty list and no profiles, the profile bar is hidden cleanly.
        let mut empty = manager(&[]);
        empty.profiles.clear();
        let (draw, targets, ..) =
            empty.view((960, 600), inset(), None, 0, Some(Action::SaveProfile));
        assert!(!draw.texts().concat().contains("PROFILES"));
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::SaveProfile))
                .is_none()
        );
    }

    #[test]
    fn reloadable_rows_render_reload_action_across_desktop_phone_and_split_layouts() {
        let names = vec!["FromDir".into(), "FromZip".into()];
        let mut m = manager(&names);
        m.items[0].reloadable = true;
        m.items[1].reloadable = false;
        for size in [(960, 600), (360, 480), (264, 195)] {
            let (draw, targets, metrics, _) =
                m.view(size, inset(), None, 0, Some(Action::Reload(0)));
            let text = draw.texts().concat();
            assert!(text.contains("Reload"), "{size:?} {text}");
            let r = targets
                .rect_of(&MenuHit::Manage(Action::Reload(0)))
                .unwrap_or_else(|| panic!("missing Reload(0) at {size:?}"));
            assert_eq!(r.h, BUTTON);
            assert!(r.w >= BUTTON);
            assert_eq!(r.intersect(&metrics.viewport), r);
            assert_eq!(
                targets.hit(r.centre()),
                Some(MenuHit::Manage(Action::Reload(0)))
            );
            assert!(
                targets
                    .rect_of(&MenuHit::Manage(Action::Replace(0)))
                    .is_none()
            );
            assert!(
                targets
                    .rect_of(&MenuHit::Manage(Action::Reload(1)))
                    .is_none()
            );
        }
    }

    #[test]
    fn compact_open_catalog_reveals_explicitly_without_overlap_or_bundled_fallthrough() {
        let names = vec!["Alpha".into(), "Beta".into(), "Gamma".into()];
        let mut m = manager(&names);
        m.profiles = vec!["Skirmish"];
        m.active_profile = Some(0);

        let (draw, targets, metrics, scroll) =
            m.view((264, 195), inset(), None, 0, Some(Action::OpenCatalog));
        assert!(scroll > 0);
        let text = draw.texts().concat();
        assert!(text.contains("Browse catalog"), "{text}");
        let cat = targets
            .rect_of(&MenuHit::Manage(Action::OpenCatalog))
            .unwrap();
        assert_eq!(cat.h, BUTTON);
        assert!(cat.w >= BUTTON);
        assert_eq!(cat.intersect(&metrics.viewport), cat);
        assert_eq!(
            targets.hit(cat.centre()),
            Some(MenuHit::Manage(Action::OpenCatalog))
        );
        assert!(targets.list.iter().all(|(other, hit)| {
            *hit == MenuHit::Manage(Action::OpenCatalog) || other.intersect(&cat).is_empty()
        }));
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::Tab(Tab::Catalog)))
                .is_none()
        );

        // On non-compact desktop, OpenCatalog is not shown and revealing it
        // must not fall through to the bundled mod row.
        let (_, desktop_targets, desktop_metrics, desktop_scroll) =
            m.view((960, 600), inset(), None, 0, Some(Action::OpenCatalog));
        assert_eq!(desktop_scroll, 0);
        assert!(
            desktop_targets
                .rect_of(&MenuHit::Manage(Action::OpenCatalog))
                .is_none()
        );
        let tab_cat = desktop_targets
            .rect_of(&MenuHit::Manage(Action::Tab(Tab::Catalog)))
            .unwrap();
        assert_eq!(tab_cat.h, BUTTON);
        assert!(tab_cat.w >= BUTTON);
        assert!(!desktop_metrics.viewport.contains(tab_cat.centre()));
    }

    #[test]
    fn installed_tab_preserves_focus_order_and_desktop_toolbar_geometry() {
        let names = vec!["Alpha".into(), "Beta".into()];
        let m = manager(&names);
        for (size, safe) in [
            ((960, 600), SafeArea::ZERO),
            ((960, 600), inset()),
            ((320, 480), inset()),
            ((480, 208), inset()),
            ((360, 165), SafeArea::ZERO),
            ((264, 195), inset()),
        ] {
            let (_, targets, _, _) = m.view(size, safe, None, 0, None);
            assert_eq!(
                &targets.stops[..3]
                    .iter()
                    .map(|s| s.main)
                    .collect::<Vec<_>>(),
                &[
                    MenuHit::Manage(Action::Add),
                    MenuHit::Manage(Action::AllOff),
                    MenuHit::Manage(Action::Toggle(0)),
                ],
                "focus order broken at {size:?}"
            );
        }

        // Desktop 960x600 keeps Add ZIP, Apply and non-overlapping Catalog tab.
        let (_, targets, _, _) = m.view((960, 600), SafeArea::ZERO, None, 0, None);
        let add = targets.rect_of(&MenuHit::Manage(Action::Add)).unwrap();
        let off = targets.rect_of(&MenuHit::Manage(Action::AllOff)).unwrap();
        let cat = targets
            .rect_of(&MenuHit::Manage(Action::Tab(Tab::Catalog)))
            .unwrap();
        let apply = targets.rect_of(&MenuHit::Manage(Action::Apply)).unwrap();
        assert!(add.contains(Point::new(175, 60)), "add={add:?}");
        assert!(apply.contains(Point::new(780, 570)), "apply={apply:?}");
        assert!(cat.intersect(&add).is_empty());
        assert!(cat.intersect(&off).is_empty());
        assert!(cat.w >= BUTTON && cat.h == BUTTON);
    }

    #[test]
    fn manager_notice_renders_without_change_failed_prefix() {
        let names = vec!["Alpha".into()];
        let mut m = manager(&names);
        m.notice = Some("Session-only: changes are not saved to local storage.");
        for size in [(960, 600), (320, 480)] {
            let (draw, _, _, _) = m.view(size, inset(), None, 0, None);
            let text = draw.texts().concat();
            assert!(
                text.contains("Session-only: changes are not saved to local storage."),
                "{size:?} {text}"
            );
            assert!(!text.contains("Change failed"), "{size:?} {text}");
        }
    }

    #[test]
    fn campaign_contents_disclose_missions_and_script_breakdown() {
        let mut total = Contents::default();
        let row = Contents {
            rules: true,
            gameplay: 2,
            ordinary_scripts: 1,
            campaign_scripts: 1,
            campaign_missions: 2,
            campaign_solo: 1,
            campaign_coop: 1,
            maps: true,
            ..Contents::default()
        };
        total.include(row);
        assert_eq!(
            total.summary(Some(1)),
            "Rules / Campaign (2 missions: 1 solo, 1 co-op) / Gameplay #1-2 (1 ordinary, 1 campaign) / Maps"
        );
        let m = Manager {
            bundled: None,
            items: vec![Item {
                name: "Northern Front",
                version: Some("1.0"),
                author: None,
                description: None,
                target: None,
                libraries: vec![],
                contents: row,
                bytes: 4096,
                enabled: true,
                reloadable: false,
            }],
            capacity: 8,
            max_active: 8,
            profiles: Vec::new(),
            active_profile: None,
            profile_capacity: 16,
            pending: false,
            reset: false,
            preview: Ok(&[]),
            error: None,
            notice: None,
            busy: false,
            can_sort: false,
        };
        let (draw, ..) = m.view((960, 600), inset(), None, 0, None);
        let text = draw.texts().concat();
        assert!(
            text.contains("Campaign (2 missions: 1 solo, 1 co-op)"),
            "{text}"
        );
        assert!(
            text.contains("Gameplay #1-2 (1 ordinary, 1 campaign)"),
            "{text}"
        );
        assert!(
            text.contains("Campaign scripts run only during their bound campaign missions."),
            "{text}"
        );
    }
}
