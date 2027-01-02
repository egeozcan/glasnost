//! Declarative mod HUD tracker, modal choice cards, radar overlay marks,
//! and `#631` shared objective row lowering (#634).
//!
//! All view models are pure projections of canonical [`World`] state computed
//! afresh outside the sidebar cache. Rendering uses only [`DrawList`] primitives
//! (CPU/GPU parity, no custom textures or shaders, <= 32 filled rects per glyph).
//!
//! // nocite: design: #634 declarative engine-owned mod HUD widgets

use std::collections::BTreeMap;

use glasnost_rules::mod_actions::{Action, Cost, ModActions};
use glasnost_sim::mod_actions::{self, Status};
use glasnost_sim::mod_hud::{
    self, ColorToken, IconToken, Objective, ObjectiveStatus, RecordKind, Scope,
};
use glasnost_sim::world::{HouseId, World};

use crate::draw::{DrawList, Prim, Rgba, colour};
use crate::font;
use crate::geom::{Point, Rect};
use crate::hud::{HudHit, RADAR};
use crate::widget::{self, Targets};

/// Maximum filled rectangles permitted for any single engine-rendered icon glyph.
// nocite: design: #634 bounded glyph geometry cap
pub const MAX_GLYPH_FILLS: usize = 32;

/// Maximum tracker rows shown per page on desktop viewports.
// nocite: design: #634 desktop tracker rows per page
const MAX_DESKTOP_ROWS: usize = 6;

/// Minimum logical map width to use the persistent desktop tracker layout.
// nocite: design: #634 desktop vs narrow tracker breakpoint
const DESKTOP_MIN_MAP_W: i32 = 460;

/// Minimum logical map height to use the persistent desktop tracker layout.
// nocite: design: #634 desktop vs narrow tracker height breakpoint
const DESKTOP_MIN_MAP_H: i32 = 240;

/// Minimum touch-friendly pill height on narrow/mobile viewports.
// nocite: design: #634 touch target minimum height
const MIN_TOUCH_PILL_H: i32 = 28;

/// Shared `#631` checklist objective row model with no Lua dependency.
///
/// Campaign mission systems can construct `ObjectiveRow` directly without
/// pulling in gameplay scripting.
// nocite: design: #634 #631 shared UI objective row model
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectiveRow {
    /// Concise printable ASCII objective text.
    pub label: String,
    /// Current completion state.
    pub status: ObjectiveStatus,
}

/// Lower a canonical simulation [`Objective`] into a UI [`ObjectiveRow`].
// nocite: design: #634 #631 pure objective lowering without Lua
pub fn lower_objective(obj: &Objective) -> ObjectiveRow {
    ObjectiveRow {
        label: obj.label.clone(),
        status: obj.status,
    }
}

/// One ordered tracker row projected from canonical `World::mod_hud` records.
// nocite: design: #634 pure HUD tracker row model
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackerRow {
    /// Checklist objective (`#631` shared type).
    Objective(ObjectiveRow),
    /// Scoreboard or ticket progress row.
    Score {
        /// Row label.
        label: String,
        /// Current score value.
        value: u32,
        /// Optional ticket cap.
        cap: Option<u32>,
        /// Optional house name label.
        house_tag: Option<String>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Custom resource counter or bar.
    Resource {
        /// Row label.
        label: String,
        /// Resource icon token.
        icon: IconToken,
        /// Current amount.
        value: u32,
        /// Optional maximum.
        cap: Option<u32>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Tick-backed countdown timer (`0` displays `Done`).
    Timer {
        /// Timer label.
        label: String,
        /// Remaining simulation ticks.
        remaining: u32,
        /// Semantic color token.
        color: ColorToken,
    },
}

/// One selectable (or read-only) option displayed inside a choice card modal.
// nocite: design: #634 choice card option view model
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceOptionView {
    /// Compact catalog index in `ModActions::actions`.
    pub action_id: u8,
    /// Stable action identifier.
    pub stable_id: String,
    /// Button display label.
    pub label: String,
    /// Optional full tooltip shown in the paged detail view.
    pub tooltip: Option<String>,
    /// Optional 12×10 monochrome bitmap icon rows.
    pub icon: Option<Vec<String>>,
    /// Formatted cost string (and viewer balance when interactive).
    pub cost_text: String,
    /// Formatted readiness/status or refusal reason.
    pub status_text: String,
    /// Whether this option may be clicked/activated right now.
    pub enabled: bool,
    /// Whether this exact `(offer_id, action_id)` order is awaiting lockstep ack.
    pub pending: bool,
}

/// One live choice card visible to the current viewer.
// nocite: design: #634 choice card view model
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceCardView {
    /// Zero-based publisher index.
    pub publisher: u8,
    /// Stable record key within the publisher namespace.
    pub key: String,
    /// Monotonic non-zero offer ID.
    pub offer_id: u64,
    /// Card title.
    pub label: String,
    /// Remaining ticks until expiry.
    pub remaining: u32,
    /// `true` for `Scope::Public`, `false` for `Scope::House(_)`.
    pub public_scope: bool,
    /// Ordered 2..=4 options resolved against `ModActions`.
    pub options: Vec<ChoiceOptionView>,
}

/// Verified mission localization table for HUD projection (`#631`).
///
/// Owned with ordered data so callers can hold or rebuild it cleanly on
/// locale change without lifetime friction.
// nocite: design: #631 pure mission HUD localization projection input
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MissionHudLookup {
    /// Zero-based publisher index of the bound mission controller (`0`).
    pub publisher: u8,
    /// Declared public mission objectives `(id, localized_label)` in authored
    /// display order (`1..=8`).
    pub objectives: Vec<(String, String)>,
    /// Map from declared transmission definition ID to localized text.
    pub transmissions: BTreeMap<String, String>,
}

/// Projected active public campaign transmission banner (`#631`).
// nocite: design: #631 campaign transmission HUD banner view model
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransmissionView {
    /// Declared transmission definition ID.
    pub id: String,
    /// Completed tick when posted (`0` from `start`, else `>= 1`).
    pub posted_tick: i32,
    /// Localized transmission text.
    pub text: String,
    /// Remaining simulation ticks before expiry.
    pub remaining_ticks: u32,
}

/// Fresh per-frame HUD model projected from canonical [`World`] state.
// nocite: design: #634 per-frame mod HUD projection model
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    /// Ordered tracker rows visible to the current viewer.
    pub rows: Vec<TrackerRow>,
    /// Ordered choice cards visible to the current viewer.
    pub choices: Vec<ChoiceCardView>,
    /// Active public campaign transmission banner, if any (`#631`).
    pub transmission: Option<TransmissionView>,
    /// `true` for Watch, spectator, replay, or post-defeat observer views.
    pub read_only: bool,
    /// In-flight `(offer_id, action_id)` awaiting lockstep acknowledgement.
    pub pending_offer: Option<(u64, u8)>,
    /// Whether the most recent choice submission was refused.
    pub refused: bool,
}

impl Model {
    /// Whether there are no tracker rows, choice cards, or transmissions to display.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.choices.is_empty() && self.transmission.is_none()
    }
}

/// Interactive controls emitted by the mod HUD tracker and choice modal.
// nocite: design: #634 explicit destination controls preventing stale clicks
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// Entire occupied tracker/pill/sheet rectangle (for bounds & click swallowing).
    Panel,
    /// Occupied non-blocking campaign transmission popup rectangle (swallows clicks).
    Comms,
    /// Collapse/expand desktop tracker or open/close compact detail sheet.
    ToggleTracker,
    /// Step to previous tracker page.
    TrackerPrev(usize),
    /// Step to next tracker page.
    TrackerNext(usize),
    /// Open the modal choice card picker.
    OpenChoices,
    /// Full-viewport dimmed backdrop behind the choice modal (swallows clicks).
    ModalBackdrop,
    /// Close the choice modal without choosing.
    ModalClose,
    /// Step to previous choice card.
    ModalPrev(usize),
    /// Step to next choice card.
    ModalNext(usize),
    /// Activate an enabled choice option.
    PickChoice {
        /// Exact monotonic offer ID.
        offer_id: u64,
        /// Exact compact action index.
        action_id: u8,
    },
    /// Open the full wrapped detail view for one choice option.
    ChoiceInfo {
        /// Exact monotonic offer ID.
        offer_id: u64,
        /// Exact compact action index.
        action_id: u8,
    },
    /// Return from the choice option detail view to the option list.
    ChoiceInfoBack,
    /// Step to previous detail text page.
    ChoiceInfoPrev(usize),
    /// Step to next detail text page.
    ChoiceInfoNext(usize),
}

/// Local presentation state owned by the session (never touches simulation).
// nocite: design: #634 client-only presentation state
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelState {
    /// Desktop persistent tracker collapsed to a compact pill (defaults `false` = open).
    pub tracker_collapsed: bool,
    /// Narrow/mobile full tracker detail sheet expanded (defaults `false` = summary button).
    pub compact_sheet_open: bool,
    /// Current zero-based tracker page.
    pub tracker_page: usize,
    /// Whether the modal choice card picker is open.
    pub choice_open: bool,
    /// Current zero-based choice card page.
    pub choice_page: usize,
    /// Optional detail inspection `(offer_id, action_id, detail_page)`.
    pub choice_info: Option<(u64, u8, usize)>,
}

/// One minimap marker or timed alert ping in full `140×108` radar coordinates.
// nocite: design: #634 radar overlay mark
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RadarMark {
    /// Pixel coordinate in full `140×108` radar space (from `Radar::marker_pixel`).
    pub at: Point,
    /// Engine icon glyph token.
    pub icon: IconToken,
    /// Semantic color token.
    pub color: ColorToken,
    /// `Some(remaining)` for timed pings (drives deterministic tick-backed pulse).
    pub ping_remaining: Option<u32>,
}

/// Mod HUD markers and pings drawn over an active radar image.
// nocite: design: #634 radar overlay projection payload
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RadarOverlay {
    /// Inner radar image clip rectangle in full `140×108` radar coordinates.
    pub clip: Rect,
    /// Visible markers and pings in canonical order.
    pub marks: Vec<RadarMark>,
}

/// Map a semantic [`ColorToken`] to a high-contrast theme RGBA colour
/// (>= 4.5 : 1 contrast against `BACKDROP`, `PANEL`, and `RAISED`).
// nocite: design: #634 accessible high-contrast color token palette
pub fn token_rgba(token: ColorToken) -> Rgba {
    match token {
        ColorToken::Accent => colour::ACCENT,
        ColorToken::Good => colour::GOOD,
        ColorToken::Warning => [244, 168, 60, 255],
        ColorToken::Danger => [250, 126, 114, 255],
        ColorToken::Neutral => colour::TEXT,
    }
}

/// Build a fresh per-frame HUD view model from canonical [`World`] state.
///
/// Filters by [`Scope`] before counting, paging, or hit-testing:
/// - Active local player (`viewer == Some(h) && !read_only`): sees `Public` and `House(h)`.
/// - Watch, spectator, replay, or post-defeat observer (`viewer.is_none() || read_only`):
///   sees ONLY `Public`, and choice cards render as read-only summaries (`enabled = false`).
// nocite: design: #634 scope-filtered pure HUD projection
pub fn build_model(
    w: &World,
    viewer: Option<HouseId>,
    read_only: bool,
    pending: Option<(u64, u8)>,
    refused: bool,
) -> Model {
    build_model_with_mission(w, viewer, read_only, pending, refused, None)
}

/// Build a fresh per-frame HUD view model from canonical [`World`] state with
/// optional verified campaign mission projection and localization (`#631`).
///
/// When `mission` is supplied and its controller publisher is still active:
/// - Declared mission objectives are emitted first in authored order,
///   synthesizing `ObjectiveStatus::Active` for missing initial keys and
///   localizing by verified `(publisher, id)`.
/// - Duplicate generic `RecordKind::Objective` rows for those reserved keys are
///   suppressed.
/// - Any live public `RecordKind::Transmission` stored under `"mission_comms"`
///   is projected into [`Model::transmission`].
// nocite: design: #631 #634 scope-filtered pure HUD projection with mission localization
pub fn build_model_with_mission(
    w: &World,
    viewer: Option<HouseId>,
    read_only: bool,
    pending: Option<(u64, u8)>,
    refused: bool,
    mission: Option<&MissionHudLookup>,
) -> Model {
    let effective_read_only = read_only || viewer.is_none();
    let visible = |scope: Scope| match scope {
        Scope::Public => true,
        Scope::House(target) => !effective_read_only && viewer == Some(target),
    };

    let defs = mod_actions::definitions(w);
    let active_viewer = (!effective_read_only).then_some(viewer).flatten();
    let effective_pending = if effective_read_only { None } else { pending };

    let mut rows = Vec::new();
    let mut choices = Vec::new();
    let mut transmission = None;

    let mission_active = mission.filter(|m| {
        w.mod_hud.as_deref().is_some_and(|hud| {
            mod_hud::publisher_bit(m.publisher).is_some_and(|bit| hud.active_mask & bit != 0)
        })
    });

    if let (Some(m), Some(hud)) = (mission_active, w.mod_hud.as_deref()) {
        for (obj_id, localized_label) in &m.objectives {
            let status = hud
                .records
                .get(&mod_hud::Key {
                    publisher: m.publisher,
                    id: obj_id.clone(),
                })
                .and_then(|rec| match (&rec.scope, &rec.kind) {
                    (Scope::Public, RecordKind::Objective(obj)) => Some(obj.status),
                    _ => None,
                })
                .unwrap_or(ObjectiveStatus::Active);
            rows.push(TrackerRow::Objective(ObjectiveRow {
                label: localized_label.clone(),
                status,
            }));
        }
    }

    for (key, record) in mod_hud::records(w) {
        if !visible(record.scope) {
            continue;
        }
        match &record.kind {
            RecordKind::Objective(obj) => {
                if let Some(m) = mission_active
                    && key.publisher == m.publisher
                    && m.objectives.iter().any(|(oid, _)| oid == &key.id)
                {
                    continue;
                }
                rows.push(TrackerRow::Objective(lower_objective(obj)));
            }
            RecordKind::Score {
                label,
                value,
                cap,
                house,
                color,
            } => {
                let house_tag = house.and_then(|h| {
                    w.houses.get(usize::from(h.0)).map(|hs| {
                        if hs.name.is_empty() {
                            format!("P{}", h.0 + 1)
                        } else {
                            hs.name.clone()
                        }
                    })
                });
                rows.push(TrackerRow::Score {
                    label: label.clone(),
                    value: *value,
                    cap: *cap,
                    house_tag,
                    color: *color,
                });
            }
            RecordKind::Resource {
                label,
                icon,
                value,
                cap,
                color,
            } => {
                rows.push(TrackerRow::Resource {
                    label: label.clone(),
                    icon: *icon,
                    value: *value,
                    cap: *cap,
                    color: *color,
                });
            }
            RecordKind::Timer {
                label,
                remaining,
                color,
            } => {
                rows.push(TrackerRow::Timer {
                    label: label.clone(),
                    remaining: *remaining,
                    color: *color,
                });
            }
            RecordKind::Choice(offer) => {
                let Some(defs) = defs else {
                    continue;
                };
                let mut options = Vec::with_capacity(offer.options.len());
                for &action_id in &offer.options {
                    let Some(action) = defs.actions.get(usize::from(action_id)) else {
                        continue;
                    };
                    let (cost_text, status_text, enabled, is_pending) = if let Some(h) =
                        active_viewer
                    {
                        let st = mod_actions::choice_status(w, h, action_id, offer.offer_id);
                        let this_pending = effective_pending == Some((offer.offer_id, action_id));
                        let any_pending = effective_pending.is_some();
                        let cost = format_cost(defs, action, Some(st.balance));
                        let status = format_choice_status(&st, this_pending, any_pending);
                        let ready = st.reason.is_none() && !any_pending;
                        (cost, status, ready, this_pending)
                    } else {
                        (
                            format_cost(defs, action, None),
                            "Read-only".to_owned(),
                            false,
                            false,
                        )
                    };
                    options.push(ChoiceOptionView {
                        action_id,
                        stable_id: action.id.clone(),
                        label: action.label.clone(),
                        tooltip: action.tooltip.clone(),
                        icon: action.icon.clone(),
                        cost_text,
                        status_text,
                        enabled,
                        pending: is_pending,
                    });
                }
                if !options.is_empty() {
                    choices.push(ChoiceCardView {
                        publisher: key.publisher,
                        key: key.id.clone(),
                        offer_id: offer.offer_id,
                        label: offer.label.clone(),
                        remaining: offer.remaining,
                        public_scope: matches!(record.scope, Scope::Public),
                        options,
                    });
                }
            }
            RecordKind::Transmission(tx) => {
                if record.scope != Scope::Public || key.id != glasnost_sim::mission::COMMS_KEY {
                    continue;
                }
                if let Some(m) = mission_active {
                    if key.publisher != m.publisher {
                        continue;
                    }
                    let text = m
                        .transmissions
                        .get(&tx.id)
                        .cloned()
                        .unwrap_or_else(|| tx.id.clone());
                    transmission = Some(TransmissionView {
                        id: tx.id.clone(),
                        posted_tick: tx.posted_tick,
                        text,
                        remaining_ticks: tx.remaining,
                    });
                } else {
                    transmission = Some(TransmissionView {
                        id: tx.id.clone(),
                        posted_tick: tx.posted_tick,
                        text: tx.id.clone(),
                        remaining_ticks: tx.remaining,
                    });
                }
            }
            RecordKind::Ring { .. }
            | RecordKind::Badge { .. }
            | RecordKind::Bar { .. }
            | RecordKind::Marker { .. }
            | RecordKind::Ping { .. } => {}
        }
    }

    Model {
        rows,
        choices,
        transmission,
        read_only: effective_read_only,
        pending_offer: effective_pending,
        refused: !effective_read_only && refused,
    }
}

fn format_cost(defs: &ModActions, action: &Action, balance: Option<u32>) -> String {
    let (amount, currency) = match &action.cost {
        None => return "Free".into(),
        Some(Cost::Credits(n)) => (*n, "credits"),
        Some(Cost::Xp(n)) => (*n, "XP"),
        Some(Cost::Resource { id, amount }) => {
            let label = defs
                .resources
                .iter()
                .find(|r| r.id == *id)
                .map_or(id.as_str(), |r| r.label.as_str());
            (*amount, label)
        }
    };
    match balance {
        Some(have) => format!("{amount} {currency} (have {have})"),
        None => format!("{amount} {currency}"),
    }
}

fn format_choice_status(status: &Status, this_pending: bool, any_pending: bool) -> String {
    let mut text = if status.owned {
        "Owned".into()
    } else if this_pending {
        "Pending".into()
    } else if any_pending {
        "Wait".into()
    } else if status.cooldown > 0 {
        format!("{} ticks", status.cooldown)
    } else {
        status.reason.unwrap_or("Ready").to_owned()
    };
    if let Some(n) = status.charges {
        text.push_str(&format!("  {n} left"));
    }
    text
}

/// The occupied campaign transmission comms popup rectangle in logical HUD
/// pixels, if any (`#631`).
pub fn comms_bounds(targets: &Targets<HudHit>) -> Option<Rect> {
    targets.rect_of(&HudHit::ModHud(Control::Comms))
}

/// The occupied tracker/pill/sheet/comms rectangle in logical HUD pixels, if any.
pub fn bounds(targets: &Targets<HudHit>) -> Option<Rect> {
    let panel = targets.rect_of(&HudHit::ModHud(Control::Panel));
    let comms = comms_bounds(targets);
    match (panel, comms) {
        (Some(a), Some(b)) => {
            let x0 = a.x.min(b.x);
            let y0 = a.y.min(b.y);
            let x1 = a.right().max(b.right());
            let y1 = a.bottom().max(b.bottom());
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn scaled_part(box_r: Rect, x: i32, y: i32, w: i32, h: i32) -> Rect {
    let s = box_r.w;
    let x0 = box_r.x + (x * s) / 10;
    let y0 = box_r.y + (y * s) / 10;
    let x1 = box_r.x + ((x + w) * s + 9) / 10;
    let y1 = box_r.y + ((y + h) * s + 9) / 10;
    Rect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)).intersect(&box_r)
}

fn draw_outlined_parts(d: &mut DrawList, clip: Rect, parts: &[Rect], ink: Rgba) {
    for part in parts {
        d.fill(part.inset(-1).intersect(&clip), colour::OUTLINE);
    }
    for part in parts {
        d.fill(part.intersect(&clip), ink);
    }
}

/// Draw a crisp, outlined geometric icon glyph inside `r`.
///
/// Strictly uses at most [`MAX_GLYPH_FILLS`] (`32`) `Prim::Fill` primitives
/// with CPU/GPU [`DrawList`] parity and zero external art dependencies.
// nocite: design: #634 capped outlined geometric icon glyphs
pub fn draw_icon(d: &mut DrawList, r: Rect, icon: IconToken, ink: Rgba) {
    let s = r.w.min(r.h);
    if s <= 0 {
        return;
    }
    let box_r = Rect::new(r.x + (r.w - s) / 2, r.y + (r.h - s) / 2, s, s);
    if s <= 4 {
        d.fill(box_r, colour::OUTLINE);
        if s >= 3 {
            d.fill(box_r.inset(1), ink);
        } else {
            d.fill(box_r, ink);
        }
        return;
    }

    match icon {
        IconToken::Star => {
            let parts = [
                scaled_part(box_r, 4, 1, 2, 8),
                scaled_part(box_r, 1, 4, 8, 2),
                scaled_part(box_r, 3, 3, 4, 4),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
        }
        IconToken::Flag => {
            let parts = [
                scaled_part(box_r, 2, 1, 1, 8),
                scaled_part(box_r, 3, 1, 6, 3),
                scaled_part(box_r, 3, 4, 4, 2),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
        }
        IconToken::Shield => {
            let parts = [
                scaled_part(box_r, 2, 1, 6, 4),
                scaled_part(box_r, 3, 5, 4, 2),
                scaled_part(box_r, 4, 7, 2, 2),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
            d.fill(scaled_part(box_r, 4, 2, 2, 3), colour::BACKDROP);
        }
        IconToken::Bolt => {
            let parts = [
                scaled_part(box_r, 4, 1, 4, 2),
                scaled_part(box_r, 2, 3, 6, 2),
                scaled_part(box_r, 4, 5, 4, 2),
                scaled_part(box_r, 3, 7, 3, 2),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
        }
        IconToken::Crate => {
            let outer = scaled_part(box_r, 1, 1, 8, 8);
            d.fill(outer.inset(-1).intersect(&box_r), colour::OUTLINE);
            d.fill(outer, ink);
            d.fill(scaled_part(box_r, 2, 2, 6, 6), colour::BACKDROP);
            d.fill(scaled_part(box_r, 2, 4, 6, 2), ink);
            d.fill(scaled_part(box_r, 4, 2, 2, 6), ink);
        }
        IconToken::Clock => {
            let parts = [
                scaled_part(box_r, 2, 1, 6, 8),
                scaled_part(box_r, 1, 2, 8, 6),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
            d.fill(scaled_part(box_r, 3, 3, 4, 4), colour::BACKDROP);
            d.fill(scaled_part(box_r, 4, 2, 1, 3), ink);
            d.fill(scaled_part(box_r, 4, 4, 3, 1), ink);
        }
        IconToken::Alert => {
            let parts = [
                scaled_part(box_r, 4, 1, 2, 2),
                scaled_part(box_r, 3, 3, 4, 2),
                scaled_part(box_r, 2, 5, 6, 2),
                scaled_part(box_r, 1, 7, 8, 2),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
            d.fill(scaled_part(box_r, 4, 3, 2, 3), colour::OUTLINE);
            d.fill(scaled_part(box_r, 4, 7, 2, 1), colour::OUTLINE);
        }
        IconToken::Dot => {
            let parts = [
                scaled_part(box_r, 3, 2, 4, 6),
                scaled_part(box_r, 2, 3, 6, 4),
            ];
            draw_outlined_parts(d, box_r, &parts, ink);
        }
    }
}

/// Draw a 12×10 monochrome action bitmap icon using horizontal run-length fills.
fn draw_action_bitmap(d: &mut DrawList, at: Point, icon: Option<&[String]>, scale: i32, ink: Rgba) {
    let Some(rows) = icon else {
        let r = Rect::new(at.x, at.y, 12 * scale, 10 * scale);
        d.frame(r.inset(scale), ink);
        d.fill(r.inset(4 * scale), ink);
        return;
    };
    for (dy, row) in rows.iter().enumerate() {
        let bytes = row.as_bytes();
        let mut x = 0;
        while x < bytes.len() {
            if bytes[x] != b'1' {
                x += 1;
                continue;
            }
            let start = x;
            while x < bytes.len() && bytes[x] == b'1' {
                x += 1;
            }
            d.fill(
                Rect::new(
                    at.x + start as i32 * scale,
                    at.y + dy as i32 * scale,
                    (x - start) as i32 * scale,
                    scale,
                ),
                ink,
            );
        }
    }
}

/// Wrap text into lines fitting `width` without losing any character, even for
/// unbroken 128-character strings on narrow screens.
fn wrap_lines(lines: &mut Vec<String>, mut text: &str, width: i32) {
    let width = width.max(font::text_width("W"));
    while !text.is_empty() {
        let mut end = 0;
        for (i, c) in text.char_indices() {
            let next = i + c.len_utf8();
            if i != 0 && font::text_width(&text[..next]) > width {
                break;
            }
            end = next;
        }
        if end == 0 {
            end = text.chars().next().map_or(0, char::len_utf8);
        }
        if end < text.len()
            && let Some(space) = text[..end].rfind(' ').filter(|&n| n > 0)
        {
            end = space;
        }
        lines.push(text[..end].to_owned());
        text = text[end..].trim_start();
    }
}

fn percent_u32(value: u32, cap: u32) -> u32 {
    if cap == 0 {
        return 0;
    }
    ((u64::from(value.min(cap)) * 100) / u64::from(cap)) as u32
}

fn bar_fill_w(bar_w: i32, value: u32, cap: u32) -> i32 {
    if bar_w <= 0 || cap == 0 {
        return 0;
    }
    ((u64::from(bar_w as u32) * u64::from(value.min(cap))) / u64::from(cap)) as i32
}

fn urgent_timer(model: &Model) -> Option<u32> {
    model
        .rows
        .iter()
        .filter_map(|r| match r {
            TrackerRow::Timer { remaining, .. } if *remaining > 0 => Some(*remaining),
            _ => None,
        })
        .min()
}

fn urgent_choice_timer(model: &Model) -> Option<u32> {
    model.choices.iter().map(|c| c.remaining).min()
}

fn draw_tracker_row(d: &mut DrawList, r: Rect, row: &TrackerRow) {
    if r.w < 40 || r.h < 14 {
        return;
    }
    d.fill(r, colour::PANEL);
    d.fill(Rect::new(r.x, r.bottom() - 1, r.w, 1), colour::RAISED);

    match row {
        TrackerRow::Objective(obj) => {
            let (tag, ink) = match obj.status {
                ObjectiveStatus::Active => ("[ ]", colour::ACCENT),
                ObjectiveStatus::Complete => ("[v]", token_rgba(ColorToken::Good)),
                ObjectiveStatus::Failed => ("[x]", token_rgba(ColorToken::Danger)),
            };
            let tag_w = font::text_width(tag) + 6;
            let tag_r = Rect::new(r.x + 2, r.y, tag_w, r.h);
            d.text_centred(tag_r, tag, ink);
            let label_r = Rect::new(
                tag_r.right() + 1,
                r.y,
                (r.right() - tag_r.right() - 4).max(0),
                r.h,
            );
            let label_ink = if obj.status == ObjectiveStatus::Failed {
                colour::DIM
            } else {
                colour::TEXT
            };
            d.text_left(label_r, &obj.label, label_ink);
        }
        TrackerRow::Score {
            label,
            value,
            cap,
            house_tag,
            color,
        } => {
            let ink = token_rgba(*color);
            let has_bar = cap.is_some() && r.h >= 20;
            let text_h = if has_bar { r.h - 6 } else { r.h };
            let val_text = match cap {
                Some(c) => format!("{value}/{c} ({}%)", percent_u32(*value, *c)),
                None => format!("{value}"),
            };
            let val_w = (font::text_width(&val_text) + 8).min(r.w / 2);
            let title = match house_tag {
                Some(tag) => format!("[{tag}] {label}"),
                None => label.clone(),
            };
            d.fill(Rect::new(r.x + 2, r.y + 3, 3, (text_h - 6).max(4)), ink);
            let left_r = Rect::new(r.x + 7, r.y, (r.w - val_w - 9).max(0), text_h);
            let right_r = Rect::new(r.right() - val_w - 2, r.y, val_w, text_h);
            d.text_left(left_r, &title, colour::TEXT);
            d.text_right_med(right_r, &val_text, ink);
            if let Some(c) = *cap
                && has_bar
            {
                let bar = Rect::new(r.x + 4, r.bottom() - 5, (r.w - 8).max(4), 3);
                d.fill(bar, colour::BACKDROP);
                d.fill(
                    Rect::new(bar.x, bar.y, bar_fill_w(bar.w, *value, c), bar.h),
                    ink,
                );
            }
        }
        TrackerRow::Resource {
            label,
            icon,
            value,
            cap,
            color,
        } => {
            let ink = token_rgba(*color);
            let has_bar = cap.is_some() && r.h >= 20;
            let text_h = if has_bar { r.h - 6 } else { r.h };
            let icon_s = (text_h - 4).clamp(8, 12);
            let icon_r = Rect::new(r.x + 3, r.y + (text_h - icon_s) / 2, icon_s, icon_s);
            draw_icon(d, icon_r, *icon, ink);
            let val_text = match cap {
                Some(c) => format!("{value}/{c}"),
                None => format!("{value}"),
            };
            let val_w = (font::text_width(&val_text) + 8).min(r.w / 2);
            let left_x = icon_r.right() + 4;
            let left_r = Rect::new(left_x, r.y, (r.right() - val_w - left_x - 3).max(0), text_h);
            let right_r = Rect::new(r.right() - val_w - 2, r.y, val_w, text_h);
            d.text_left(left_r, label, colour::TEXT);
            d.text_right_med(right_r, &val_text, ink);
            if let Some(c) = *cap
                && has_bar
            {
                let bar = Rect::new(r.x + 4, r.bottom() - 5, (r.w - 8).max(4), 3);
                d.fill(bar, colour::BACKDROP);
                d.fill(
                    Rect::new(bar.x, bar.y, bar_fill_w(bar.w, *value, c), bar.h),
                    ink,
                );
            }
        }
        TrackerRow::Timer {
            label,
            remaining,
            color,
        } => {
            let ink = if *remaining == 0 {
                token_rgba(ColorToken::Good)
            } else {
                token_rgba(*color)
            };
            let icon_s = (r.h - 6).clamp(8, 12);
            let icon_r = Rect::new(r.x + 3, r.y + (r.h - icon_s) / 2, icon_s, icon_s);
            draw_icon(d, icon_r, IconToken::Clock, ink);
            let val_text = if *remaining == 0 {
                "Done".to_owned()
            } else {
                format!("{remaining}t")
            };
            let val_w = (font::text_width(&val_text) + 8).min(r.w / 2);
            let left_x = icon_r.right() + 4;
            let left_r = Rect::new(left_x, r.y, (r.right() - val_w - left_x - 3).max(0), r.h);
            let right_r = Rect::new(r.right() - val_w - 2, r.y, val_w, r.h);
            d.text_left(left_r, label, colour::TEXT);
            d.text_right_med(right_r, &val_text, ink);
        }
    }
}

fn collect_obstacles(map: Rect, countdowns: Rect, targets: &Targets<HudHit>) -> Vec<Rect> {
    let mut out = Vec::new();
    if !countdowns.is_empty() && !countdowns.intersect(&map).is_empty() {
        out.push(countdowns);
    }
    for &(r, hit) in &targets.list {
        if matches!(
            hit,
            HudHit::Touch(_) | HudHit::Radar | HudHit::ModAction(_) | HudHit::Upgrade(_)
        ) && !r.intersect(&map).is_empty()
        {
            out.push(r);
        }
    }
    out
}

/// Vertical free range `[top, bottom]` inside `safe` for a horizontal band `[x, x + w]`.
fn vertical_band(safe: Rect, x: i32, w: i32, obstacles: &[Rect]) -> (i32, i32) {
    let band = Rect::new(x, safe.y, w, safe.h);
    let mut top = safe.y;
    let mut bottom = safe.bottom();
    for o in obstacles {
        if o.intersect(&band).is_empty() {
            continue;
        }
        if o.centre().y <= safe.centre().y {
            top = top.max(o.bottom() + 4);
        } else {
            bottom = bottom.min(o.y - 4);
        }
    }
    (top, bottom)
}

/// Find a non-overlapping rectangle of `(w, h)` inside `safe`, preferring top-right.
fn place_box(safe: Rect, obstacles: &[Rect], desired_w: i32, desired_h: i32, min_w: i32) -> Rect {
    let h = desired_h.min(safe.h).max(1);
    let w = desired_w.min(safe.w).max(1);
    let min_w = min_w.min(safe.w).max(1);

    // 1. Try top-right at desired width, then shrunk width.
    for cw in [w, min_w] {
        let rx = safe.right() - cw;
        let (top, bottom) = vertical_band(safe, rx, cw, obstacles);
        if bottom - top >= h {
            return Rect::new(rx, top, cw, h);
        }
    }
    // 2. Try directly left of any top-right obstacle (e.g. countdowns or compact radar).
    for o in obstacles {
        if o.centre().x > safe.centre().x && o.centre().y <= safe.centre().y {
            for cw in [w, min_w] {
                let lx = o.x - 4 - cw;
                if lx >= safe.x {
                    let (top, bottom) = vertical_band(safe, lx, cw, obstacles);
                    if bottom - top >= h {
                        return Rect::new(lx, top, cw, h);
                    }
                }
            }
        }
    }
    // 3. Try top-left at desired width, then shrunk width.
    for cw in [w, min_w] {
        let (top, bottom) = vertical_band(safe, safe.x, cw, obstacles);
        if bottom - top >= h {
            return Rect::new(safe.x, top, cw, h);
        }
    }
    // 4. Fallback: pick whichever of top-right / top-left leaves the most room, clamped in `safe`.
    let rx = safe.right() - min_w;
    let (rt, rb) = vertical_band(safe, rx, min_w, obstacles);
    let (lt, lb) = vertical_band(safe, safe.x, min_w, obstacles);
    let (fx, fy) = if rb - rt >= lb - lt {
        (rx, rt.min(safe.bottom() - h).max(safe.y))
    } else {
        (safe.x, lt.min(safe.bottom() - h).max(safe.y))
    };
    Rect::new(fx, fy, min_w, h).intersect(&safe)
}

fn draw_button(
    d: &mut DrawList,
    targets: &mut Targets<HudHit>,
    r: Rect,
    control: Control,
    label: &str,
    accent: bool,
    hover: Option<Point>,
) {
    if r.is_empty() {
        return;
    }
    let hot = hover.is_some_and(|p| r.contains(p));
    if accent {
        d.fill(r, if hot { colour::HOT } else { [54, 46, 26, 246] });
        d.frame(r, colour::ACCENT);
        d.fill(Rect::new(r.x, r.y, 4, 1), colour::ACCENT);
        d.fill(Rect::new(r.x, r.y, 1, 4), colour::ACCENT);
        d.text_centred_med(r, label, colour::ACCENT);
    } else {
        widget::button(d, r, label, hot, true);
    }
    targets.push(r, HudHit::ModHud(control));
}

fn choice_button_label(model: &Model, wide: bool) -> String {
    let n = model.choices.len();
    if model.refused {
        return "Choice refused".into();
    }
    if model.pending_offer.is_some() {
        return format!("Choices ({n}) ...");
    }
    match (wide, urgent_choice_timer(model)) {
        (true, Some(t)) => format!("Mod Choices ({n}) {t}t"),
        (true, None) => format!("Mod Choices ({n})"),
        (false, Some(t)) => format!("Choices ({n}) {t}t"),
        (false, None) => format!("Choices ({n})"),
    }
}

fn draw_summary_pill(
    d: &mut DrawList,
    targets: &mut Targets<HudHit>,
    pill: Rect,
    model: &Model,
    hover: Option<Point>,
) {
    if pill.is_empty() {
        return;
    }
    targets.push_hit(pill, HudHit::ModHud(Control::Panel));
    d.fill(pill, colour::BACKDROP);

    let has_rows = !model.rows.is_empty();
    let has_choices = !model.choices.is_empty();

    if has_rows && has_choices {
        let gap = 4;
        let left_w = ((pill.w - gap) / 2).max(48);
        let right_w = (pill.w - gap - left_w).max(48);
        let left_r = Rect::new(pill.x, pill.y, left_w, pill.h);
        let right_r = Rect::new(left_r.right() + gap, pill.y, right_w, pill.h);
        let row_lbl = match urgent_timer(model) {
            Some(t) if left_w >= 110 => format!("Mod ({}) {t}t", model.rows.len()),
            _ => format!("Mod ({})", model.rows.len()),
        };
        let choice_lbl = if model.refused {
            "Refused".into()
        } else {
            format!("Choices ({})", model.choices.len())
        };
        draw_button(
            d,
            targets,
            left_r,
            Control::ToggleTracker,
            &row_lbl,
            false,
            hover,
        );
        draw_button(
            d,
            targets,
            right_r,
            Control::OpenChoices,
            &choice_lbl,
            true,
            hover,
        );
    } else if has_choices {
        let lbl = choice_button_label(model, pill.w >= 170);
        draw_button(d, targets, pill, Control::OpenChoices, &lbl, true, hover);
    } else {
        let lbl = match urgent_timer(model) {
            Some(t) if pill.w >= 120 => format!("Mod ({}) {t}t", model.rows.len()),
            _ => format!("Mod ({})", model.rows.len()),
        };
        draw_button(d, targets, pill, Control::ToggleTracker, &lbl, false, hover);
    }
}

fn draw_comms_card(d: &mut DrawList, r: Rect, tx: &TransmissionView, pitch: i32) {
    if r.w < 48 || r.h < 24 {
        return;
    }
    d.fill(r, colour::BACKDROP);
    d.frame(r, colour::EDGE);
    d.fill(Rect::new(r.x, r.y, 2, r.h), colour::ACCENT);
    let head_h = if pitch <= 11 { 13 } else { 15 };
    let head = Rect::new(r.x + 2, r.y + 1, (r.w - 3).max(0), head_h);
    d.fill(head, colour::RAISED);
    let timer = format!("{}t", tx.remaining_ticks);
    let timer_w = (font::text_width(&timer) + 8).min(head.w / 2);
    d.text_left(
        Rect::new(head.x + 2, head.y, (head.w - timer_w - 4).max(20), head.h),
        "COMMS",
        colour::ACCENT,
    );
    d.text_right_med(
        Rect::new(head.right() - timer_w - 1, head.y, timer_w, head.h),
        &timer,
        colour::DIM,
    );
    let text_x = r.x + 6;
    let text_w = (r.w - 10).max(24);
    let mut lines = Vec::new();
    wrap_lines(&mut lines, &tx.text, text_w);
    let body_top = head.bottom() + 2;
    let avail_h = (r.bottom() - body_top - 2).max(0);
    let max_lines = (avail_h / pitch).max(1) as usize;
    for (i, line) in lines.iter().take(max_lines).enumerate() {
        let lr = Rect::new(text_x, body_top + i as i32 * pitch, text_w, pitch);
        if i + 1 == max_lines && lines.len() > max_lines {
            let trimmed = font::fit(&format!("{line}..."), text_w);
            d.text_left(lr, &trimmed, colour::TEXT);
        } else {
            d.text_left(lr, line, colour::TEXT);
        }
    }
}

fn draw_comms_popup(
    d: &mut DrawList,
    safe: Rect,
    obstacles: &[Rect],
    anchor: Option<Rect>,
    tx: &TransmissionView,
    narrow: bool,
    targets: &mut Targets<HudHit>,
) {
    let pitch = if narrow { 11 } else { 12 };
    let head_h = if narrow { 13 } else { 15 };
    let max_lines = if narrow { 3 } else { 6 };
    let desired_w = anchor
        .map_or(if narrow { 260 } else { 248 }, |r| r.w)
        .min(safe.w)
        .max(1);
    let min_w = if narrow { 160 } else { 188 }.min(safe.w).max(1);

    let measure_h = |w: i32| {
        let mut lines = Vec::new();
        wrap_lines(&mut lines, &tx.text, (w - 10).max(24));
        let shown = lines.len().clamp(1, max_lines) as i32;
        (head_h + 6 + shown * pitch).min(safe.h)
    };

    // Prefer stacking directly beneath the desktop tracker in the same column
    // when space allows, keeping the center of the battlefield clear.
    if let Some(tr) = anchor
        && !narrow
    {
        let h = measure_h(tr.w);
        let below = Rect::new(tr.x, tr.bottom() + 4, tr.w, h);
        if below.intersect(&safe) == below
            && obstacles.iter().all(|o| o.intersect(&below).is_empty())
        {
            targets.push_hit(below, HudHit::ModHud(Control::Comms));
            draw_comms_card(d, below, tx, pitch);
            return;
        }
    }

    let mut all_obstacles = obstacles.to_vec();
    if let Some(tr) = anchor {
        all_obstacles.push(tr);
    }
    let desired_h = measure_h(desired_w);
    let rect = place_box(safe, &all_obstacles, desired_w, desired_h, min_w);
    if rect.w < 48 || rect.h < 24 {
        return;
    }
    targets.push_hit(rect, HudHit::ModHud(Control::Comms));
    draw_comms_card(d, rect, tx, pitch);
}

/// Draw the declarative mod HUD tracker or narrow summary pill/sheet inside `map`.
///
/// Emits nothing and pushes zero hit targets when `model.is_empty()`.
/// Always registers `HudHit::ModHud(Control::Panel)` (and `Control::Comms` for
/// active transmissions) for the occupied footprint so [`bounds`],
/// [`comms_bounds`], and `upgrades::notice_area` can reserve space cleanly.
// nocite: design: #634 responsive desktop/compact mod HUD tracker layout
pub fn view_tracker(
    map: Rect,
    countdowns: Rect,
    model: &Model,
    state: PanelState,
    compact: bool,
    hover: Option<Point>,
    targets: &mut Targets<HudHit>,
) -> DrawList {
    let mut d = DrawList::new();
    if model.is_empty() || map.w < 80 || map.h < 32 {
        return d;
    }

    let narrow = compact || map.w < DESKTOP_MIN_MAP_W || map.h < DESKTOP_MIN_MAP_H;
    let obstacles = collect_obstacles(map, countdowns, targets);
    let has_tracker = !model.rows.is_empty() || !model.choices.is_empty();

    if narrow {
        let safe = map.inset(4);
        if safe.w < 64 || safe.h < MIN_TOUCH_PILL_H {
            return d;
        }
        if !state.compact_sheet_open || !has_tracker {
            let mut pill_rect = None;
            if has_tracker {
                let pill_h = 32.min(safe.h);
                let desired_w = if !model.rows.is_empty() && !model.choices.is_empty() {
                    236.min(safe.w)
                } else {
                    172.min(safe.w)
                };
                let min_w = if !model.rows.is_empty() && !model.choices.is_empty() {
                    164.min(safe.w)
                } else {
                    112.min(safe.w)
                };
                let pill = place_box(safe, &obstacles, desired_w, pill_h, min_w);
                draw_summary_pill(&mut d, targets, pill, model, hover);
                pill_rect = Some(pill);
            }
            if let Some(tx) = &model.transmission {
                draw_comms_popup(&mut d, safe, &obstacles, pill_rect, tx, true, targets);
            }
            return d;
        }

        // Narrow/mobile expanded detail sheet inside safe viewport.
        let sheet_w = safe.w.min(360);
        let sheet_h = safe.h.min(340);
        let sheet = Rect::new(
            safe.x + (safe.w - sheet_w) / 2,
            safe.y + (safe.h - sheet_h) / 2,
            sheet_w,
            sheet_h,
        );
        targets.push_hit(sheet, HudHit::ModHud(Control::Panel));
        d.fill(sheet, colour::BACKDROP);
        d.frame(sheet, colour::ACCENT);

        let head_h = if sheet.h < 160 { 22 } else { 26 };
        let foot_h = if sheet.h < 160 { 28 } else { 32 };
        let head = Rect::new(sheet.x + 2, sheet.y + 2, sheet.w - 4, head_h);
        d.fill(head, colour::RAISED);
        d.fill(
            Rect::new(head.x, head.bottom() - 1, head.w, 1),
            colour::ACCENT,
        );

        let title = if model.read_only {
            "Mod (Read-only)"
        } else {
            "Mod Tracker"
        };
        if !model.choices.is_empty() {
            let cw = (head.w / 2).clamp(84, 128);
            let choice_r = Rect::new(head.right() - cw - 2, head.y + 2, cw, (head.h - 4).max(16));
            d.text_left_med(
                Rect::new(
                    head.x + 4,
                    head.y,
                    (choice_r.x - head.x - 6).max(32),
                    head.h,
                ),
                title,
                colour::ACCENT,
            );
            draw_button(
                &mut d,
                targets,
                choice_r,
                Control::OpenChoices,
                &format!("Choices ({})", model.choices.len()),
                true,
                hover,
            );
        } else {
            d.text_left_med(
                Rect::new(head.x + 4, head.y, head.w - 8, head.h),
                title,
                colour::ACCENT,
            );
        }

        let footer = Rect::new(
            sheet.x + 4,
            sheet.bottom() - foot_h - 4,
            sheet.w - 8,
            foot_h,
        );
        let mut body_top = head.bottom() + 4;
        if let Some(tx) = &model.transmission {
            let comms_h = 44.min((footer.y - body_top - 24).max(0));
            if comms_h >= 28 {
                let cr = Rect::new(sheet.x + 4, body_top, sheet.w - 8, comms_h);
                draw_comms_card(&mut d, cr, tx, 11);
                body_top = cr.bottom() + 4;
            }
        }
        let body = Rect::new(
            sheet.x + 4,
            body_top,
            sheet.w - 8,
            (footer.y - body_top - 4).max(16),
        );

        let row_h = if body.h >= 120 { 28 } else { 22 };
        let per_page = ((body.h / row_h).clamp(1, MAX_DESKTOP_ROWS as i32)) as usize;
        let pages = model.rows.len().div_ceil(per_page).max(1);
        let page = state.tracker_page.min(pages - 1);

        if model.rows.is_empty() {
            d.text_centred(body, "No active tracker rows", colour::DIM);
        } else {
            for (i, row) in model
                .rows
                .iter()
                .skip(page * per_page)
                .take(per_page)
                .enumerate()
            {
                let rr = Rect::new(body.x, body.y + i as i32 * row_h, body.w, row_h - 2);
                draw_tracker_row(&mut d, rr, row);
            }
        }

        draw_paged_footer(
            &mut d,
            targets,
            footer,
            page,
            pages,
            "Close",
            Control::ToggleTracker,
            Control::TrackerPrev,
            Control::TrackerNext,
            hover,
        );
        return d;
    }

    // Desktop persistent compact tracker (or collapsed pill).
    let safe = map.inset(7);
    if safe.w < 160 || safe.h < 48 {
        return d;
    }

    if !has_tracker {
        if let Some(tx) = &model.transmission {
            draw_comms_popup(&mut d, safe, &obstacles, None, tx, false, targets);
        }
        return d;
    }

    // If only choices exist or user collapsed the tracker, draw a compact top-right pill.
    if state.tracker_collapsed || model.rows.is_empty() {
        let pill_h = 30.min(safe.h);
        let desired_w = if !model.rows.is_empty() && !model.choices.is_empty() {
            246.min(safe.w)
        } else {
            188.min(safe.w)
        };
        let pill = place_box(safe, &obstacles, desired_w, pill_h, 136.min(safe.w));
        draw_summary_pill(&mut d, targets, pill, model, hover);
        if let Some(tx) = &model.transmission {
            draw_comms_popup(&mut d, safe, &obstacles, Some(pill), tx, false, targets);
        }
        return d;
    }

    let desired_w = 248.min(safe.w);
    let min_w = 188.min(safe.w);
    let head_h = 22;
    let choice_h = if model.choices.is_empty() { 0 } else { 26 };
    let row_h = 26;

    // Pick horizontal slot & vertical space without overlapping existing targets or countdowns.
    let (panel_x, panel_w, top, bottom) = choose_desktop_slot(safe, &obstacles, desired_w, min_w);
    let avail_h = (bottom - top).max(0);
    if avail_h < head_h + choice_h + row_h + 8 {
        // Too crowded to expand cleanly: collapse into a non-overlapping summary pill.
        let pill = place_box(safe, &obstacles, desired_w, 30, 136.min(safe.w));
        draw_summary_pill(&mut d, targets, pill, model, hover);
        if let Some(tx) = &model.transmission {
            draw_comms_popup(&mut d, safe, &obstacles, Some(pill), tx, false, targets);
        }
        return d;
    }

    // Determine how many rows fit per page (up to MAX_DESKTOP_ROWS = 6).
    let chrome_no_foot = head_h + choice_h + 6;
    let max_rows_no_foot =
        ((avail_h - chrome_no_foot) / row_h).clamp(1, MAX_DESKTOP_ROWS as i32) as usize;
    let needs_paging = model.rows.len() > max_rows_no_foot;
    let foot_h = if needs_paging { 24 } else { 0 };
    let per_page =
        ((avail_h - chrome_no_foot - foot_h) / row_h).clamp(1, MAX_DESKTOP_ROWS as i32) as usize;
    let pages = model.rows.len().div_ceil(per_page).max(1);
    let page = state.tracker_page.min(pages - 1);
    let visible_rows = model
        .rows
        .len()
        .saturating_sub(page * per_page)
        .min(per_page)
        .max(1);

    let panel_h = (head_h + choice_h + visible_rows as i32 * row_h + foot_h + 8).min(avail_h);
    let panel = Rect::new(panel_x, top, panel_w, panel_h);
    targets.push_hit(panel, HudHit::ModHud(Control::Panel));

    d.fill(panel, colour::BACKDROP);
    d.frame(panel, colour::EDGE);
    d.fill(Rect::new(panel.x, panel.y, panel.w, 1), colour::ACCENT);

    let head = Rect::new(panel.x + 2, panel.y + 2, panel.w - 4, head_h);
    d.fill(head, colour::RAISED);
    let toggle_w = 24;
    let toggle_r = Rect::new(
        head.right() - toggle_w - 1,
        head.y + 1,
        toggle_w,
        head.h - 2,
    );
    let title = if model.read_only {
        "Mod (Read-only)"
    } else {
        "Mod"
    };
    d.text_left_med(
        Rect::new(
            head.x + 4,
            head.y,
            (toggle_r.x - head.x - 6).max(20),
            head.h,
        ),
        title,
        colour::ACCENT,
    );
    draw_button(
        &mut d,
        targets,
        toggle_r,
        Control::ToggleTracker,
        "-",
        false,
        hover,
    );

    let mut y = head.bottom() + 2;
    if !model.choices.is_empty() {
        let cr = Rect::new(panel.x + 3, y, panel.w - 6, choice_h - 2);
        let lbl = choice_button_label(model, cr.w >= 190);
        draw_button(&mut d, targets, cr, Control::OpenChoices, &lbl, true, hover);
        y += choice_h;
    }

    for (i, row) in model
        .rows
        .iter()
        .skip(page * per_page)
        .take(per_page)
        .enumerate()
    {
        let rr = Rect::new(panel.x + 3, y + i as i32 * row_h, panel.w - 6, row_h - 2);
        draw_tracker_row(&mut d, rr, row);
    }

    if pages > 1 {
        let footer = Rect::new(
            panel.x + 3,
            panel.bottom() - foot_h - 2,
            panel.w - 6,
            foot_h - 1,
        );
        let btn_w = 28;
        let prev_r = Rect::new(footer.x, footer.y, btn_w, footer.h);
        let next_r = Rect::new(footer.right() - btn_w, footer.y, btn_w, footer.h);
        let mid_r = Rect::new(
            prev_r.right() + 2,
            footer.y,
            (next_r.x - prev_r.right() - 4).max(20),
            footer.h,
        );
        draw_button(
            &mut d,
            targets,
            prev_r,
            Control::TrackerPrev((page + pages - 1) % pages),
            "<",
            false,
            hover,
        );
        d.text_centred(mid_r, &format!("{}/{pages}", page + 1), colour::DIM);
        draw_button(
            &mut d,
            targets,
            next_r,
            Control::TrackerNext((page + 1) % pages),
            ">",
            false,
            hover,
        );
    }

    if let Some(tx) = &model.transmission {
        draw_comms_popup(&mut d, safe, &obstacles, Some(panel), tx, false, targets);
    }

    d
}

fn choose_desktop_slot(
    safe: Rect,
    obstacles: &[Rect],
    desired_w: i32,
    min_w: i32,
) -> (i32, i32, i32, i32) {
    // 1. Prefer top-right below countdowns/radar if plenty of vertical space.
    let rx = safe.right() - desired_w;
    let (rt, rb) = vertical_band(safe, rx, desired_w, obstacles);
    if rb - rt >= 110 {
        return (rx, desired_w, rt, rb);
    }
    // 2. Try slightly narrower at right edge (clears wide left/center banners).
    let rx_min = safe.right() - min_w;
    let (rt2, rb2) = vertical_band(safe, rx_min, min_w, obstacles);
    if rb2 - rt2 >= 110 {
        return (rx_min, min_w, rt2, rb2);
    }
    // 3. Try left of top-right countdowns/radar while staying clear of top-left status lines.
    for o in obstacles {
        if o.centre().x > safe.centre().x && o.centre().y <= safe.centre().y {
            let lx = o.x - 4 - min_w;
            if lx >= safe.x + 140 {
                let (bt, bb) = vertical_band(safe, lx, min_w, obstacles);
                if bb - bt >= 110 {
                    return (lx, min_w, bt, bb);
                }
            }
        }
    }
    // 4. Return the better of the two right-edge bands.
    if rb2 - rt2 > rb - rt {
        (rx_min, min_w, rt2, rb2)
    } else {
        (rx, desired_w, rt, rb)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_paged_footer<FPrev, FNext>(
    d: &mut DrawList,
    targets: &mut Targets<HudHit>,
    footer: Rect,
    page: usize,
    pages: usize,
    main_title: &str,
    main_control: Control,
    prev_control: FPrev,
    next_control: FNext,
    hover: Option<Point>,
) where
    FPrev: FnOnce(usize) -> Control,
    FNext: FnOnce(usize) -> Control,
{
    if pages <= 1 {
        draw_button(d, targets, footer, main_control, main_title, false, hover);
        return;
    }
    let side = (footer.w / 4).clamp(32, 52);
    let prev_r = Rect::new(footer.x, footer.y, side, footer.h);
    let next_r = Rect::new(footer.right() - side, footer.y, side, footer.h);
    let mid_r = Rect::new(
        prev_r.right() + 4,
        footer.y,
        (next_r.x - prev_r.right() - 8).max(24),
        footer.h,
    );
    draw_button(
        d,
        targets,
        prev_r,
        prev_control((page + pages - 1) % pages),
        "<",
        false,
        hover,
    );
    draw_button(
        d,
        targets,
        mid_r,
        main_control,
        &format!("{main_title} {}/{pages}", page + 1),
        false,
        hover,
    );
    draw_button(
        d,
        targets,
        next_r,
        next_control((page + 1) % pages),
        ">",
        false,
        hover,
    );
}

/// Draw the modal choice card picker inside `viewport` (already inset by `SafeArea`).
///
/// Draws nothing and emits zero targets unless `state.choice_open && !model.choices.is_empty()`.
/// Pushes full-viewport `Control::ModalBackdrop` first so clicks outside the card or on
/// disabled/read-only rows are swallowed safely.
// nocite: design: #634 responsive accessible choice card modal
pub fn view_choice_modal(
    viewport: Rect,
    model: &Model,
    state: PanelState,
    hover: Option<Point>,
    choice_targets: &mut Targets<HudHit>,
) -> DrawList {
    let mut d = DrawList::new();
    if !state.choice_open || model.choices.is_empty() || viewport.w < 120 || viewport.h < 120 {
        return d;
    }

    choice_targets.push_hit(viewport, HudHit::ModHud(Control::ModalBackdrop));
    d.fill(viewport, [0, 0, 0, 172]);

    let pad = if viewport.w < 360 || viewport.h < 340 {
        6
    } else {
        14
    };
    let card_w = (viewport.w - 2 * pad).clamp(120, 440);
    let card_h = (viewport.h - 2 * pad).clamp(120, 420);
    let card = Rect::new(
        viewport.x + (viewport.w - card_w) / 2,
        viewport.y + (viewport.h - card_h) / 2,
        card_w,
        card_h,
    );

    d.fill(card, colour::BACKDROP);
    d.frame(card, colour::ACCENT);
    d.frame(card.inset(1), colour::EDGE);

    let cards = &model.choices;
    let card_count = cards.len();
    let card_idx = state.choice_page.min(card_count - 1);
    let card_view = &cards[card_idx];

    let compact_h = card.h < 300;
    let head_h = if compact_h { 36 } else { 46 };
    let foot_h = if compact_h { 30 } else { 36 };
    let has_banner = model.refused || model.pending_offer.is_some();
    let banner_h = if has_banner { 18 } else { 0 };

    // Header
    let head = Rect::new(card.x + 2, card.y + 2, card.w - 4, head_h);
    d.fill(head, colour::RAISED);
    d.fill(
        Rect::new(head.x, head.bottom() - 1, head.w, 1),
        colour::ACCENT,
    );

    let scope_tag = if card_view.public_scope {
        "Public"
    } else {
        "House"
    };
    let kicker = if model.read_only {
        "Mod Choice (Read-only)"
    } else if head.w >= 280 {
        if card_view.public_scope {
            "Mod Choice [Public]"
        } else {
            "Mod Choice [House]"
        }
    } else {
        "Mod Choice"
    };
    let timer_str = if head.w >= 260 {
        format!("{} ticks", card_view.remaining)
    } else {
        format!("{}t", card_view.remaining)
    };
    let timer_w = (font::text_width(&timer_str) + 12).min(head.w / 2);
    let top_h = head.h / 2;
    d.text_left(
        Rect::new(
            head.x + 4,
            head.y + 1,
            (head.w - timer_w - 6).max(32),
            top_h,
        ),
        kicker,
        colour::ACCENT,
    );
    let timer_ink = if card_view.remaining <= 150 {
        token_rgba(ColorToken::Danger)
    } else {
        colour::ACCENT
    };
    d.text_right_med(
        Rect::new(head.right() - timer_w - 2, head.y + 1, timer_w, top_h),
        &timer_str,
        timer_ink,
    );
    d.text_left_med(
        Rect::new(head.x + 4, head.y + top_h, head.w - 8, head.h - top_h),
        &card_view.label,
        colour::TEXT,
    );

    if has_banner {
        let br = Rect::new(card.x + 4, head.bottom() + 2, card.w - 8, banner_h);
        if model.refused {
            d.fill(br, [66, 26, 26, 240]);
            d.text_centred(
                br,
                "Choice refused - check requirements or try again",
                token_rgba(ColorToken::Danger),
            );
        } else {
            d.fill(br, [56, 46, 24, 240]);
            d.text_centred(
                br,
                "Choice submitted - waiting for confirmation",
                colour::ACCENT,
            );
        }
    }

    let footer = Rect::new(card.x + 6, card.bottom() - foot_h - 4, card.w - 12, foot_h);
    let body_y = head.bottom() + if has_banner { banner_h + 4 } else { 4 };
    let body = Rect::new(
        card.x + 6,
        body_y,
        card.w - 12,
        (footer.y - body_y - 4).max(24),
    );

    // Check if the user is inspecting a specific option's full wrapped description.
    let active_info = state
        .choice_info
        .filter(|&(oid, _, _)| oid == card_view.offer_id)
        .and_then(|(_, aid, detail_page)| {
            card_view
                .options
                .iter()
                .find(|o| o.action_id == aid)
                .map(|opt| (opt, detail_page))
        });

    if let Some((opt, detail_page)) = active_info {
        let mut lines = Vec::new();
        let wrap_w = (body.w - 12).max(40);
        wrap_lines(&mut lines, &opt.label, wrap_w);
        if let Some(tip) = &opt.tooltip
            && !tip.is_empty()
        {
            wrap_lines(&mut lines, tip, wrap_w);
        }
        wrap_lines(&mut lines, &format!("Cost: {}", opt.cost_text), wrap_w);
        wrap_lines(&mut lines, &format!("Status: {}", opt.status_text), wrap_w);
        wrap_lines(&mut lines, &format!("Action ID: {}", opt.stable_id), wrap_w);
        wrap_lines(
            &mut lines,
            &format!("Scope: {scope_tag}  Expires: {} ticks", card_view.remaining),
            wrap_w,
        );
        if model.read_only {
            wrap_lines(
                &mut lines,
                "Read-only summary in observer or replay view.",
                wrap_w,
            );
        }

        let step = if body.h >= 96 { 15 } else { 11 };
        let per_page = ((body.h - 4) / step).max(1) as usize;
        let info_pages = lines.len().div_ceil(per_page).max(1);
        let page = detail_page.min(info_pages - 1);

        d.fill(body, colour::PANEL);
        d.frame(body, colour::EDGE);
        for (i, line) in lines
            .iter()
            .skip(page * per_page)
            .take(per_page)
            .enumerate()
        {
            let lr = Rect::new(body.x + 4, body.y + 2 + i as i32 * step, body.w - 8, step);
            let ink = if page == 0 && i == 0 {
                colour::ACCENT
            } else {
                colour::TEXT
            };
            d.text_left(lr, line, ink);
        }

        draw_paged_footer(
            &mut d,
            choice_targets,
            footer,
            page,
            info_pages,
            "Back",
            Control::ChoiceInfoBack,
            Control::ChoiceInfoPrev,
            Control::ChoiceInfoNext,
            hover,
        );
        return d;
    }

    // Option list view (2..=4 options).
    let opt_count = card_view.options.len().max(1) as i32;
    let gap = if compact_h { 3 } else { 6 };
    let row_h = ((body.h - gap * (opt_count - 1)) / opt_count).clamp(24, 72);

    for (idx, opt) in card_view.options.iter().enumerate() {
        let ry = body.y + idx as i32 * (row_h + gap);
        let rh = row_h.min(body.bottom() - ry);
        if rh < 16 {
            break;
        }
        let row = Rect::new(body.x, ry, body.w, rh);
        let info_w = (row.w / 6).clamp(28, 38);
        let main_r = Rect::new(row.x, row.y, (row.w - info_w - 3).max(48), row.h);
        let info_r = Rect::new(main_r.right() + 3, row.y, info_w, row.h);

        let interactive = opt.enabled && !model.read_only;
        let main_hot = interactive && hover.is_some_and(|p| main_r.contains(p));
        let (bg, edge, status_ink) = if interactive {
            (
                if main_hot {
                    colour::HOT
                } else {
                    colour::RAISED
                },
                colour::ACCENT,
                token_rgba(ColorToken::Good),
            )
        } else if opt.pending {
            ([50, 44, 24, 240], colour::ACCENT, colour::ACCENT)
        } else {
            (colour::PANEL, colour::EDGE, colour::DIM)
        };

        d.fill(main_r, bg);
        d.frame(main_r, edge);
        if interactive {
            d.fill(Rect::new(main_r.x, main_r.y, 4, 1), colour::ACCENT);
            d.fill(Rect::new(main_r.x, main_r.y, 1, 4), colour::ACCENT);
            choice_targets.push(
                main_r,
                HudHit::ModHud(Control::PickChoice {
                    offer_id: card_view.offer_id,
                    action_id: opt.action_id,
                }),
            );
        }

        let icon_scale = if main_r.w >= 210 && main_r.h >= 30 {
            2
        } else {
            1
        };
        let icon_w = 12 * icon_scale;
        let icon_h = 10 * icon_scale;
        let icon_ink = if interactive || opt.pending {
            colour::ACCENT
        } else {
            colour::DIM
        };
        draw_action_bitmap(
            &mut d,
            Point::new(main_r.x + 6, main_r.centre().y - icon_h / 2),
            opt.icon.as_deref(),
            icon_scale,
            icon_ink,
        );

        let text_x = main_r.x + 10 + icon_w;
        let text_w = (main_r.right() - text_x - 4).max(20);
        let detail_line = format!("{}  |  {}", opt.status_text, opt.cost_text);
        let show_tip = main_r.h >= 48 && opt.tooltip.as_deref().is_some_and(|t| !t.is_empty());

        if show_tip {
            let h1 = main_r.h / 3;
            let h2 = main_r.h / 3;
            let h3 = main_r.h - h1 - h2;
            d.text_left_med(
                Rect::new(text_x, main_r.y + 1, text_w, h1),
                &opt.label,
                colour::TEXT,
            );
            d.text_left(
                Rect::new(text_x, main_r.y + h1, text_w, h2),
                &detail_line,
                status_ink,
            );
            if let Some(tip) = opt.tooltip.as_deref() {
                d.text_left(
                    Rect::new(text_x, main_r.y + h1 + h2, text_w, h3),
                    tip,
                    colour::DIM,
                );
            }
        } else {
            let half = main_r.h / 2;
            d.text_left_med(
                Rect::new(text_x, main_r.y + 1, text_w, half),
                &opt.label,
                colour::TEXT,
            );
            d.text_left(
                Rect::new(text_x, main_r.y + half, text_w, main_r.h - half),
                &detail_line,
                status_ink,
            );
        }

        draw_button(
            &mut d,
            choice_targets,
            info_r,
            Control::ChoiceInfo {
                offer_id: card_view.offer_id,
                action_id: opt.action_id,
            },
            "?",
            false,
            hover,
        );
    }

    draw_paged_footer(
        &mut d,
        choice_targets,
        footer,
        card_idx,
        card_count,
        "Close",
        Control::ModalClose,
        Control::ModalPrev,
        Control::ModalNext,
        hover,
    );

    d
}

/// Draw deterministic mod HUD markers and tick-backed ping halos over an active
/// radar rectangle, clipped strictly to the mapped `overlay.clip` (`image_rect`).
///
/// `mark.at` and `overlay.clip` are in full `140×108` radar coordinates (as returned
/// by `Radar::marker_pixel` and `Radar::image_rect`), mapped proportionally into
/// `radar_rect` without double-offsetting.
// nocite: design: #634 clipped deterministic radar markers and ping halos
pub fn draw_radar_overlay(d: &mut DrawList, radar_rect: Rect, overlay: &RadarOverlay) {
    if radar_rect.is_empty() || overlay.marks.is_empty() || overlay.clip.is_empty() {
        return;
    }
    let map_x = |x: i32| radar_rect.x + x * radar_rect.w / RADAR.0;
    let map_y = |y: i32| radar_rect.y + y * radar_rect.h / RADAR.1;

    let x0 = map_x(overlay.clip.x);
    let y0 = map_y(overlay.clip.y);
    let x1 = map_x(overlay.clip.right());
    let y1 = map_y(overlay.clip.bottom());
    let clip = Rect::new(x0, y0, x1 - x0, y1 - y0).intersect(&radar_rect);
    if clip.is_empty() {
        return;
    }

    let mut scratch = DrawList::new();
    for mark in &overlay.marks {
        let cx = map_x(mark.at.x);
        let cy = map_y(mark.at.y);
        if !clip.contains(Point::new(cx, cy)) {
            continue;
        }
        let ink = token_rgba(mark.color);

        if let Some(rem) = mark.ping_remaining {
            // Tick-backed deterministic expanding ring (no wall clock).
            let step = (15 - (rem % 16)) as i32;
            let radius = 4 + (step * 7) / 15;
            let side = 2 * radius + 1;
            let ring = Rect::new(cx - radius, cy - radius, side, side);
            draw_clipped_ring(d, clip, ring.inset(-1), colour::OUTLINE);
            draw_clipped_ring(d, clip, ring, ink);
        }

        scratch.prims.clear();
        let icon_r = Rect::new(cx - 3, cy - 3, 7, 7);
        draw_icon(&mut scratch, icon_r, mark.icon, ink);
        for prim in &scratch.prims {
            if let Prim::Fill { rect, rgba } = *prim {
                d.fill(rect.intersect(&clip), rgba);
            }
        }
    }
}

fn draw_clipped_ring(d: &mut DrawList, clip: Rect, r: Rect, rgba: Rgba) {
    if r.w < 2 || r.h < 2 {
        return;
    }
    d.fill(Rect::new(r.x, r.y, r.w, 1).intersect(&clip), rgba);
    d.fill(
        Rect::new(r.x, r.bottom() - 1, r.w, 1).intersect(&clip),
        rgba,
    );
    d.fill(
        Rect::new(r.x, r.y + 1, 1, (r.h - 2).max(0)).intersect(&clip),
        rgba,
    );
    d.fill(
        Rect::new(r.right() - 1, r.y + 1, 1, (r.h - 2).max(0)).intersect(&clip),
        rgba,
    );
}

#[cfg(test)]
mod tests {
    use glasnost_rules::mod_actions::{ActionKind, Effect, Resource, TargetKind};
    use glasnost_sim::econ::setup::start_game;
    use glasnost_sim::mod_hud::{ChoiceOffer, Key, Record, State};
    use glasnost_sim::testkit;

    use super::*;
    use crate::hud::{HudModel, Layout, TouchAction};

    const H0: HouseId = HouseId(0);
    const H1: HouseId = HouseId(1);

    fn make_action(id: &str, choice_only: bool, tooltip: Option<&str>) -> Action {
        Action {
            id: id.into(),
            label: format!("Action {id}"),
            tooltip: tooltip.map(str::to_owned),
            icon: None,
            hotkey: None,
            choice_only,
            kind: ActionKind::Ability,
            actors: vec![],
            requires: vec![],
            exclusive_group: None,
            cost: None,
            cooldown_ticks: 0,
            charges: None,
            target: TargetKind::None,
            relation: None,
            range: None,
            effect: Effect::Custom,
        }
    }

    fn world_with_hud(actions: Vec<Action>) -> World {
        let mut rs = testkit::ruleset();
        if !actions.is_empty() {
            rs.sim.general.mod_actions = Some(ModActions {
                xp_per_kill: None,
                actions,
                resources: vec![Resource {
                    id: "fuel".into(),
                    label: "Fuel".into(),
                    initial: 50,
                    cap: 100,
                    per_enemy_kill: 0,
                }],
            });
        }
        let mut w = testkit::game_with(&rs, 32, 7);
        start_game(&mut w);
        w.tick = w.orders_blocked_through + 1;
        w.mod_hud = Some(Box::new(State::new(0b0011, 0b0011)));
        w
    }

    fn populate_sample_hud(w: &mut World) {
        let hud = w.mod_hud.as_deref_mut().unwrap();
        hud.last_offer_id = 2;
        for i in 0..9u8 {
            hud.records.insert(
                Key {
                    publisher: 0,
                    id: format!("obj_{i:02}"),
                },
                Record {
                    scope: Scope::Public,
                    kind: RecordKind::Objective(Objective {
                        label: format!("Capture beacon {i}"),
                        status: match i % 3 {
                            0 => ObjectiveStatus::Active,
                            1 => ObjectiveStatus::Complete,
                            _ => ObjectiveStatus::Failed,
                        },
                    }),
                },
            );
        }
        hud.records.insert(
            Key {
                publisher: 0,
                id: "score_a".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Score {
                    label: "Tickets".into(),
                    value: 60,
                    cap: Some(100),
                    house: Some(H0),
                    color: ColorToken::Accent,
                },
            },
        );
        hud.records.insert(
            Key {
                publisher: 0,
                id: "res_fuel".into(),
            },
            Record {
                scope: Scope::House(H0),
                kind: RecordKind::Resource {
                    label: "Fuel".into(),
                    icon: IconToken::Crate,
                    value: 40,
                    cap: Some(100),
                    color: ColorToken::Warning,
                },
            },
        );
        hud.records.insert(
            Key {
                publisher: 0,
                id: "wave_t".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Timer {
                    label: "Wave 2".into(),
                    remaining: 450,
                    color: ColorToken::Danger,
                },
            },
        );
        hud.records.insert(
            Key {
                publisher: 0,
                id: "done_t".into(),
            },
            Record {
                scope: Scope::House(H1),
                kind: RecordKind::Timer {
                    label: "Secret H1".into(),
                    remaining: 0,
                    color: ColorToken::Good,
                },
            },
        );
        hud.records.insert(
            Key {
                publisher: 0,
                id: "choice_1_pub".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Choice(ChoiceOffer {
                    offer_id: 1,
                    label: "Select Doctrine".into(),
                    remaining: 300,
                    options: vec![0, 1],
                }),
            },
        );
        hud.records.insert(
            Key {
                publisher: 0,
                id: "choice_2_h0".into(),
            },
            Record {
                scope: Scope::House(H0),
                kind: RecordKind::Choice(ChoiceOffer {
                    offer_id: 2,
                    label: "House Perk".into(),
                    remaining: 200,
                    options: vec![0, 1],
                }),
            },
        );
    }

    // nocite: design: #634 scope filtering separates public/house and read-only views
    #[test]
    fn scope_filtering_respects_viewer_and_read_only() {
        let mut w = world_with_hud(vec![
            make_action("perk_a", true, Some("Alpha boost")),
            make_action("perk_b", true, Some("Beta boost")),
        ]);
        populate_sample_hud(&mut w);

        // Active player H0 sees public + H0 rows and both public + H0 choices enabled.
        let m_h0 = build_model(&w, Some(H0), false, None, false);
        assert!(!m_h0.read_only);
        assert_eq!(m_h0.rows.len(), 12); // 9 obj + score + res_fuel(H0) + wave_t
        assert_eq!(m_h0.choices.len(), 2);
        assert!(m_h0.choices[0].options.iter().all(|o| o.enabled));

        // Active player H1 sees public + H1 rows, NOT H0 rows or H0 choice.
        let m_h1 = build_model(&w, Some(H1), false, None, false);
        assert_eq!(m_h1.rows.len(), 12); // 9 obj + score + wave_t + done_t(H1)
        assert_eq!(m_h1.choices.len(), 1);
        assert_eq!(m_h1.choices[0].offer_id, 1);

        // Watch / read-only observer (even when following H0!) sees public-only & read-only.
        let m_watch = build_model(&w, Some(H0), true, Some((1, 0)), true);
        assert!(m_watch.read_only);
        assert_eq!(m_watch.rows.len(), 11); // public only
        assert_eq!(m_watch.choices.len(), 1);
        assert!(m_watch.choices[0].options.iter().all(|o| !o.enabled));
        assert_eq!(m_watch.pending_offer, None);
        assert!(!m_watch.refused);

        // Spectator (viewer = None) also sees public-only & read-only.
        let m_spec = build_model(&w, None, false, None, false);
        assert!(m_spec.read_only);
        assert_eq!(m_spec.rows.len(), 11);
        assert_eq!(m_spec.choices.len(), 1);
        assert!(m_spec.choices[0].options.iter().all(|o| !o.enabled));
    }

    // nocite: design: #634 empty model emits zero draws and zero targets
    #[test]
    fn empty_model_emits_no_primitives_or_targets() {
        let model = Model::default();
        let mut targets = Targets::new();
        let d = view_tracker(
            Rect::new(0, 0, 800, 600),
            Rect::default(),
            &model,
            PanelState::default(),
            false,
            None,
            &mut targets,
        );
        assert!(d.prims.is_empty());
        assert!(targets.list.is_empty());
        assert!(bounds(&targets).is_none());
    }

    // nocite: design: #634 desktop & compact tracker fit cleanly across all target resolutions
    #[test]
    fn tracker_layouts_stay_in_bounds_across_desktop_and_mobile_resolutions() {
        let mut w = world_with_hud(vec![
            make_action("perk_a", true, None),
            make_action("perk_b", true, None),
        ]);
        populate_sample_hud(&mut w);
        let model = build_model(&w, Some(H0), false, None, false);

        for (size, compact, sheet_open) in [
            ((1280, 720), false, false),
            ((800, 600), false, false),
            ((360, 640), true, false),
            ((360, 640), true, true),
            ((320, 568), true, false),
            ((320, 568), true, true),
            ((568, 320), true, false),
            ((568, 320), true, true),
        ] {
            let mut hm = HudModel::default();
            hm.compact.touch_ui = compact;
            let l = Layout::for_view(size, &hm.buttons, hm.compact);
            let map = l.overlay_map;
            let mut targets = Targets::new();
            let state = PanelState {
                compact_sheet_open: sheet_open,
                ..PanelState::default()
            };
            let d = view_tracker(
                map,
                Rect::default(),
                &model,
                state,
                compact,
                None,
                &mut targets,
            );
            assert!(
                !d.prims.is_empty(),
                "{size:?} compact={compact} sheet={sheet_open}"
            );
            let panel = bounds(&targets).expect("panel bounds present");
            assert_eq!(
                panel.intersect(&map),
                panel,
                "panel {panel:?} must fit inside {map:?} at {size:?}"
            );
            for (r, hit) in &targets.list {
                assert_eq!(
                    r.intersect(&map),
                    *r,
                    "control {hit:?} rect {r:?} offscreen at {size:?}"
                );
            }
            assert!(
                targets
                    .rect_of(&HudHit::ModHud(Control::ToggleTracker))
                    .is_some()
            );
            assert!(
                targets
                    .rect_of(&HudHit::ModHud(Control::OpenChoices))
                    .is_some()
            );
            if !compact || sheet_open {
                assert!(
                    targets
                        .rect_of(&HudHit::ModHud(Control::TrackerNext(1)))
                        .is_some()
                );
            }
        }
    }

    // nocite: design: #634 choice modal fits 320x568 and 568x320, preserves long tooltips, enforces read-only
    #[test]
    fn choice_modal_handles_narrow_screens_long_tooltips_and_read_only() {
        let long_word = "W".repeat(128);
        let mut w = world_with_hud(vec![
            make_action("perk_a", true, Some(&long_word)),
            make_action("perk_b", true, Some("Short tip")),
        ]);
        populate_sample_hud(&mut w);
        let active_model = build_model(&w, Some(H0), false, None, false);
        let ro_model = build_model(&w, Some(H0), true, None, false);

        for (vw, vh) in [(320, 568), (568, 320), (320, 200)] {
            let vp = Rect::new(0, 0, vw, vh);
            let state = PanelState {
                choice_open: true,
                ..PanelState::default()
            };

            // Interactive option list
            let mut ct = Targets::new();
            let d = view_choice_modal(vp, &active_model, state, None, &mut ct);
            assert!(!d.prims.is_empty());
            assert_eq!(
                ct.rect_of(&HudHit::ModHud(Control::ModalBackdrop)),
                Some(vp)
            );
            assert!(ct.rect_of(&HudHit::ModHud(Control::ModalClose)).is_some());
            assert!(ct.rect_of(&HudHit::ModHud(Control::ModalNext(1))).is_some());
            assert!(
                ct.rect_of(&HudHit::ModHud(Control::PickChoice {
                    offer_id: 1,
                    action_id: 0,
                }))
                .is_some()
            );
            for (r, hit) in &ct.list {
                assert_eq!(r.intersect(&vp), *r, "{hit:?} escaped {vp:?}");
            }

            // Read-only summary emits NO PickChoice targets
            let mut ro_ct = Targets::new();
            let _ = view_choice_modal(vp, &ro_model, state, None, &mut ro_ct);
            assert!(
                !ro_ct
                    .list
                    .iter()
                    .any(|(_, h)| matches!(h, HudHit::ModHud(Control::PickChoice { .. }))),
                "read-only modal must never emit PickChoice"
            );
            assert!(
                ro_ct
                    .rect_of(&HudHit::ModHud(Control::ModalClose))
                    .is_some()
            );

            // Detail view wraps 128-char word preserving every character across pages
            let mut collected = String::new();
            for page in 0..8 {
                let info_state = PanelState {
                    choice_open: true,
                    choice_info: Some((1, 0, page)),
                    ..PanelState::default()
                };
                let mut ict = Targets::new();
                let id = view_choice_modal(vp, &active_model, info_state, None, &mut ict);
                assert!(
                    ict.rect_of(&HudHit::ModHud(Control::ChoiceInfoBack))
                        .is_some()
                );
                for txt in id.texts() {
                    if txt.chars().all(|c| c == 'W') && !txt.is_empty() {
                        collected.push_str(txt);
                    }
                }
                if ict
                    .rect_of(&HudHit::ModHud(Control::ChoiceInfoNext(page + 1)))
                    .is_none()
                {
                    break;
                }
            }
            assert_eq!(collected, long_word);
        }
    }

    // nocite: design: #634 choice_only actions are excluded from ordinary action panel
    #[test]
    fn choice_only_actions_suppress_empty_mod_actions_toggle() {
        let w = world_with_hud(vec![
            make_action("only_a", true, None),
            make_action("only_b", true, None),
        ]);
        assert!(crate::mod_actions::Binding::visible(&w, H0, &[], 0).is_none());
        let mut targets = Targets::new();
        let (d, bindings) = crate::mod_actions::view(
            &w,
            H0,
            Rect::new(0, 0, 800, 600),
            Rect::default(),
            crate::mod_actions::Panel::default(),
            crate::mod_actions::View {
                selection: &[],
                pending: None,
                purchase: None,
                hover: None,
            },
            &mut targets,
        );
        assert!(d.prims.is_empty());
        assert!(bindings.is_empty());
        assert!(crate::mod_actions::bounds(&targets).is_none());
    }

    // nocite: design: #634 notice_area reserves left, right, and combined mod_actions + mod_hud bounds
    #[test]
    fn notice_area_handles_left_right_and_combined_mod_hud_bounds() {
        let map = Rect::new(0, 0, 800, 600);
        let countdowns = Rect::default();

        // Empty targets -> None
        let empty = Targets::new();
        assert!(crate::upgrades::notice_area(map, countdowns, &empty).is_none());

        // Right-anchored mod_hud trims width instead of collapsing beside
        let mut t_right = Targets::new();
        let right_panel = Rect::new(540, 10, 250, 200);
        t_right.push_hit(right_panel, HudHit::ModHud(Control::Panel));
        let area_r = crate::upgrades::notice_area(map, countdowns, &t_right).unwrap();
        assert_eq!(area_r.x, 0);
        assert_eq!(area_r.right(), right_panel.x - 4);

        // Combined bottom-left mod_actions + right-anchored mod_hud keeps beside space between them
        let mut t_both = Targets::new();
        let left_panel = Rect::new(7, 500, 180, 42);
        t_both.push_hit(
            left_panel,
            HudHit::ModAction(crate::mod_actions::Control::Panel),
        );
        t_both.push_hit(right_panel, HudHit::ModHud(Control::Panel));
        let area_b = crate::upgrades::notice_area(map, countdowns, &t_both).unwrap();
        assert_eq!(area_b.x, left_panel.right() + 4);
        assert_eq!(area_b.right(), right_panel.x - 4);

        // Bottom-left mod_hud combines with mod_actions via (min_top, max_right)
        let mut t_bl = Targets::new();
        t_bl.push_hit(
            left_panel,
            HudHit::ModAction(crate::mod_actions::Control::Panel),
        );
        let bl_hud = Rect::new(7, 420, 220, 60);
        t_bl.push_hit(bl_hud, HudHit::ModHud(Control::Panel));
        let area_bl = crate::upgrades::notice_area(map, countdowns, &t_bl).unwrap();
        assert_eq!(area_bl.x, bl_hud.right() + 4);

        // Top-left mod_hud pushes notice area below it
        let mut t_tl = Targets::new();
        let tl_hud = Rect::new(8, 8, 180, 32);
        t_tl.push_hit(tl_hud, HudHit::ModHud(Control::Panel));
        let area_tl = crate::upgrades::notice_area(map, countdowns, &t_tl).unwrap();
        assert_eq!(area_tl.y, tl_hud.bottom() + 4);
    }

    // nocite: design: #634 radar overlay clips strictly to inner image_rect and pulses deterministically
    #[test]
    fn radar_overlay_clips_strictly_and_pulses_deterministically() {
        let radar_rect = Rect::new(640, 50, RADAR.0, RADAR.1);
        let clip_rel = Rect::new(10, 8, 120, 92);
        let expected_clip = Rect::new(radar_rect.x + 10, radar_rect.y + 8, 120, 92);

        let overlay_a = RadarOverlay {
            clip: clip_rel,
            marks: vec![
                // Edge mark whose ping ring extends past clip_rel -> must be clipped
                RadarMark {
                    at: Point::new(12, 10),
                    icon: IconToken::Alert,
                    color: ColorToken::Danger,
                    ping_remaining: Some(10),
                },
                // Out-of-clip mark -> skipped
                RadarMark {
                    at: Point::new(2, 2),
                    icon: IconToken::Star,
                    color: ColorToken::Accent,
                    ping_remaining: None,
                },
            ],
        };
        let mut d1 = DrawList::new();
        draw_radar_overlay(&mut d1, radar_rect, &overlay_a);
        assert!(!d1.prims.is_empty());
        for p in &d1.prims {
            if let Prim::Fill { rect, .. } = *p {
                assert_eq!(
                    rect.intersect(&expected_clip),
                    rect,
                    "radar fill {rect:?} leaked outside {expected_clip:?}"
                );
            }
        }

        // Identical remaining ticks produce byte-identical DrawList; changed ticks change pulse ring.
        let mut d2 = DrawList::new();
        draw_radar_overlay(&mut d2, radar_rect, &overlay_a);
        assert_eq!(d1, d2);

        let mut overlay_b = overlay_a.clone();
        overlay_b.marks[0].ping_remaining = Some(4);
        let mut d3 = DrawList::new();
        draw_radar_overlay(&mut d3, radar_rect, &overlay_b);
        assert_ne!(d1, d3);
    }

    // nocite: design: #634 every icon token stays within MAX_GLYPH_FILLS and its bounding rect
    #[test]
    fn every_icon_token_respects_fill_cap_and_bounds() {
        let icons = [
            IconToken::Star,
            IconToken::Flag,
            IconToken::Shield,
            IconToken::Bolt,
            IconToken::Crate,
            IconToken::Clock,
            IconToken::Alert,
            IconToken::Dot,
        ];
        for size in [6, 10, 14] {
            let r = Rect::new(20, 30, size, size);
            for icon in icons {
                let mut d = DrawList::new();
                draw_icon(&mut d, r, icon, token_rgba(ColorToken::Accent));
                let fills = d
                    .prims
                    .iter()
                    .filter(|p| matches!(p, Prim::Fill { .. }))
                    .count();
                assert!(
                    (1..=MAX_GLYPH_FILLS).contains(&fills),
                    "{icon:?} at {size}px emitted {fills} fills"
                );
                for p in &d.prims {
                    if let Prim::Fill { rect, .. } = *p {
                        assert_eq!(rect.intersect(&r), rect, "{icon:?} escaped {r:?}");
                    }
                }
            }
        }
    }

    // nocite: design: #634 compact summary pill avoids open floating radar and touch controls
    #[test]
    fn compact_summary_pill_avoids_floating_radar() {
        let mut w = world_with_hud(vec![]);
        populate_sample_hud(&mut w);
        let model = build_model(&w, Some(H0), false, None, false);
        let map = Rect::new(0, 44, 360, 500);
        let radar = Rect::new(212, 48, RADAR.0, RADAR.1);
        let mut targets = Targets::new();
        targets.push_hit(radar, HudHit::Radar);
        targets.push_hit(
            Rect::new(8, 496, 120, 38),
            HudHit::Touch(TouchAction::Deploy),
        );
        let _ = view_tracker(
            map,
            Rect::default(),
            &model,
            PanelState::default(),
            true,
            None,
            &mut targets,
        );
        let panel = bounds(&targets).expect("summary pill bounds");
        assert!(
            panel.intersect(&radar).is_empty(),
            "pill {panel:?} overlapped radar {radar:?}"
        );
        assert!(panel.h >= MIN_TOUCH_PILL_H);
    }

    // nocite: design: #631 mission HUD projection synthesizes declared order, localizes, suppresses duplicates, projects transmission
    #[test]
    fn mission_projection_synthesizes_localizes_dedups_and_renders_comms() {
        let mut w = world_with_hud(vec![]);
        let hud = w.mod_hud.as_deref_mut().unwrap();
        // Only the second declared objective ("alpha") has been updated in World;
        // the first ("zebra") is absent and must synthesize Active first in declared order!
        hud.records.insert(
            Key {
                publisher: 0,
                id: "alpha".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Objective(Objective {
                    label: "alpha".into(),
                    status: ObjectiveStatus::Complete,
                }),
            },
        );
        // A generic non-mission objective on the same publisher stays after mission objectives.
        hud.records.insert(
            Key {
                publisher: 0,
                id: "bonus".into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Objective(Objective {
                    label: "Bonus radar".into(),
                    status: ObjectiveStatus::Active,
                }),
            },
        );
        // Active public transmission under "mission_comms".
        hud.records.insert(
            Key {
                publisher: 0,
                id: glasnost_sim::mission::COMMS_KEY.into(),
            },
            Record {
                scope: Scope::Public,
                kind: RecordKind::Transmission(glasnost_sim::mod_hud::Transmission {
                    id: "found".into(),
                    posted_tick: 12,
                    remaining: 240,
                }),
            },
        );

        let mut transmissions = BTreeMap::new();
        transmissions.insert("found".into(), "Convoy sighted near the harbor!".into());
        let lookup = MissionHudLookup {
            publisher: 0,
            objectives: vec![
                ("zebra".into(), "Secure northern dock".into()),
                ("alpha".into(), "Rescue convoy".into()),
            ],
            transmissions,
        };

        let model = build_model_with_mission(&w, Some(H0), false, None, false, Some(&lookup));
        // Declared order: zebra (synthesized Active), alpha (localized Complete), bonus (generic).
        // Duplicate generic "alpha" must be suppressed!
        assert_eq!(model.rows.len(), 3);
        assert_eq!(
            model.rows[0],
            TrackerRow::Objective(ObjectiveRow {
                label: "Secure northern dock".into(),
                status: ObjectiveStatus::Active,
            })
        );
        assert_eq!(
            model.rows[1],
            TrackerRow::Objective(ObjectiveRow {
                label: "Rescue convoy".into(),
                status: ObjectiveStatus::Complete,
            })
        );
        assert_eq!(
            model.rows[2],
            TrackerRow::Objective(ObjectiveRow {
                label: "Bonus radar".into(),
                status: ObjectiveStatus::Active,
            })
        );

        let tx = model.transmission.as_ref().expect("transmission projected");
        assert_eq!(tx.id, "found");
        assert_eq!(tx.posted_tick, 12);
        assert_eq!(tx.text, "Convoy sighted near the harbor!");
        assert_eq!(tx.remaining_ticks, 240);

        // Render on desktop and narrow mobile viewports: comms popup stays in bounds,
        // does not overlap tracker panel, and is covered by bounds(&targets) & comms_bounds(&targets).
        for (size, compact) in [
            ((1280, 720), false),
            ((800, 600), false),
            ((360, 640), true),
            ((320, 568), true),
            ((568, 320), true),
        ] {
            let mut hm = HudModel::default();
            hm.compact.touch_ui = compact;
            let l = Layout::for_view(size, &hm.buttons, hm.compact);
            let map = l.overlay_map;
            let mut targets = Targets::new();
            let d = view_tracker(
                map,
                Rect::default(),
                &model,
                PanelState::default(),
                compact,
                None,
                &mut targets,
            );
            let text = d.texts().join(" ");
            assert!(text.contains("COMMS"), "{size:?} {text}");
            assert!(text.contains("Convoy"), "{size:?} {text}");
            let panel_r = targets
                .rect_of(&HudHit::ModHud(Control::Panel))
                .expect("tracker panel");
            let comms_r = comms_bounds(&targets).expect("comms bounds");
            let total_r = bounds(&targets).expect("combined bounds");
            assert_eq!(comms_r.intersect(&map), comms_r, "{size:?} comms offscreen");
            assert!(
                panel_r.intersect(&comms_r).is_empty(),
                "{size:?} panel {panel_r:?} overlapped comms {comms_r:?}"
            );
            assert_eq!(total_r.intersect(&panel_r), panel_r, "{size:?}");
            assert_eq!(total_r.intersect(&comms_r), comms_r, "{size:?}");
            assert_eq!(
                targets.hit(comms_r.centre()),
                Some(HudHit::ModHud(Control::Comms)),
                "{size:?} comms must swallow map clicks"
            );
        }

        // Faulting the mission publisher retires both objectives and transmission.
        mod_hud::fault_publisher(&mut w, 0);
        let after_fault = build_model_with_mission(&w, Some(H0), false, None, false, Some(&lookup));
        assert!(after_fault.is_empty());
    }
}
