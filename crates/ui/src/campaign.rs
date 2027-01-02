//! Scripted campaign browser and mission briefing screen (`#631`).
//!
//! Pure data-driven view models and [`DrawList`] layout with zero I/O and no
//! simulation coupling. Supports desktop (`1280×720`, `800×600`, `640×480`)
//! and compact/mobile (`360×640`, `320×568`, `568×320`) viewports, clipped
//! scroll targets, keyboard navigation, safe insets, optional briefing art
//! via [`BRIEFING_IMAGE`], audio cue controls, locale switching, and explicit
//! reset confirmation.
//!
//! // nocite: design #631 campaign browser and mission briefing UI

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{self, Point, Rect, SafeArea};
use crate::widget::{self, ScrollMetrics, Targets};

/// Shared `Painter` image slot for optional campaign mission briefing art (`#631`).
///
/// Sits alongside `MAP_IMAGE = 1`, `RADAR_IMAGE = 2`, and `PREVIEW_IMAGE = 3`.
// nocite: design #631 shared painter image slot for briefing art
pub const BRIEFING_IMAGE: u32 = 4;

/// Mode badge displayed for a campaign mission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissionModeBadge {
    /// Single-player mission.
    Solo,
    /// Cooperative multiplayer mission.
    Coop,
}

/// Unlock and completion state for one mission in the campaign browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MissionLockState {
    /// Available to start (prerequisites satisfied, not yet completed).
    Unlocked,
    /// Previously completed locally (still available to replay).
    Completed,
    /// Locked with an accessible human-readable reason (e.g. missing prerequisite).
    Locked(String),
}

impl MissionLockState {
    /// Whether this mission can be launched (unlocked or completed).
    pub fn is_playable(&self) -> bool {
        !matches!(self, Self::Locked(_))
    }
}

/// Presentation state of the briefing audio cue button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CueButtonState {
    /// No briefing cue declared or audio unavailable.
    #[default]
    None,
    /// Cue is available and currently stopped.
    Stopped,
    /// Cue is currently playing.
    Playing,
}

/// Who is viewing the briefing and which launch/readiness action is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BriefingRole {
    /// Local solo campaign launch.
    Solo,
    /// Host preparing a co-op campaign room.
    CoopHost,
    /// Guest reviewing a verified room mission briefing before readying up.
    CoopGuest {
        /// Whether this guest is currently marked Ready.
        ready: bool,
        /// Whether toggling Ready is currently permitted.
        can_ready: bool,
    },
}

/// Summary row for one mission inside a [`CampaignSummary`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionSummary {
    /// Stable mission identifier.
    pub id: String,
    /// Localized mission display title.
    pub title: String,
    /// Solo or co-op mode badge.
    pub mode: MissionModeBadge,
    /// Number of human players required (`1` for solo, `2..=8` for co-op).
    pub players_required: usize,
    /// Unlock / completion state.
    pub lock: MissionLockState,
}

/// Summary entry for one loaded campaign package in the campaign browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignSummary {
    /// Effective package ID of the owning campaign ZIP.
    pub owner_id: String,
    /// Declared package version string.
    pub owner_version: String,
    /// Localized campaign title.
    pub title: String,
    /// Optional dependencies / consent notice for this campaign.
    pub dependencies_notice: Option<String>,
    /// Number of locally completed missions in this campaign.
    pub completed_count: usize,
    /// Total number of declared missions in this campaign.
    pub total_missions: usize,
    /// Ordered list of missions declared by this campaign.
    pub missions: Vec<MissionSummary>,
}

/// Detailed briefing view model for the currently selected or invited mission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BriefingView {
    /// Localized campaign title.
    pub campaign_title: String,
    /// Effective package ID of the owning campaign ZIP.
    pub owner_id: String,
    /// Declared package version string.
    pub owner_version: String,
    /// Optional dependencies / consent notice.
    pub dependencies_notice: Option<String>,
    /// Available locale tags declared by this campaign (e.g. `["en", "es"]`).
    pub locales: Vec<String>,
    /// Currently selected locale tag.
    pub selected_locale: String,
    /// Stable mission identifier.
    pub mission_id: String,
    /// Localized mission title.
    pub mission_title: String,
    /// Solo or co-op mode badge.
    pub mode: MissionModeBadge,
    /// Number of human players required.
    pub players_required: usize,
    /// Current lock/completion state.
    pub lock: MissionLockState,
    /// Localized scrollable mission intel text.
    pub intel: String,
    /// Localized public objectives in declared display order.
    pub objectives: Vec<String>,
    /// Optional briefing art `(image_id, (width, height))` (normally [`BRIEFING_IMAGE`]).
    pub art: Option<(u32, (i32, i32))>,
    /// Optional briefing audio cue button state.
    pub cue: CueButtonState,
    /// Whether this campaign/mod set exposes `#629` mod options.
    pub has_options: bool,
    /// Viewer role driving the primary footer actions.
    pub role: BriefingRole,
    /// Optional status/error banner `(message, is_error)`.
    pub status: Option<(String, bool)>,
}

/// Complete data-driven model rendered by the campaign browser and briefing screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CampaignModel {
    /// Applied campaign packages in active load order.
    pub campaigns: Vec<CampaignSummary>,
    /// Currently selected (or guest-invited) mission briefing.
    pub briefing: Option<BriefingView>,
    /// When `true` (e.g. co-op guest lobby briefing), hides the browser sidebar
    /// and displays only the verified mission briefing.
    pub guest_only: bool,
}

/// Interactive controls emitted by the campaign browser and briefing screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CampaignHit {
    /// Return to the main menu (or previous screen).
    Back,
    /// Select a campaign by index in [`CampaignModel::campaigns`].
    SelectCampaign(usize),
    /// Select a mission by index in the selected campaign's `missions`.
    SelectMission(usize),
    /// Switch the local display locale for this campaign.
    SelectLocale(String),
    /// Open the `#629` mod options editor prior to starting/hosting.
    OpenOptions,
    /// Request local progress reset for the selected campaign (opens confirmation).
    ResetProgress,
    /// Start playing the briefing audio cue.
    PlayCue,
    /// Stop playing the briefing audio cue.
    StopCue,
    /// Scroll the briefing/intel viewport by a signed page step (`-1` up, `+1` down).
    ScrollIntel(i32),
    /// Launch the selected solo mission.
    StartSolo,
    /// Open the co-op host flow for the selected mission.
    HostCoop,
    /// Toggle guest readiness on the verified room briefing.
    GuestReady,
    /// Leave the co-op room from the guest briefing.
    GuestBack,
    /// Confirm resetting local campaign progress.
    ConfirmReset,
    /// Cancel resetting local campaign progress.
    CancelReset,
}

/// Local UI presentation state owned by the client for the campaign screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CampaignState {
    /// Currently selected campaign index.
    pub selected_campaign: usize,
    /// Currently selected mission index within the selected campaign.
    pub selected_mission: usize,
    /// Vertical scroll offset for the mission list pane (split layout).
    pub list_scroll: i32,
    /// Vertical scroll offset for the briefing/intel pane (or compact body).
    pub intel_scroll: i32,
    /// Whether the reset-progress confirmation dialog is currently open.
    pub confirm_reset: bool,
}

/// Scroll bounds returned by [`view`] / [`view_into`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CampaignMetrics {
    /// Scroll metrics of the mission list pane when laid out in two columns.
    pub list: ScrollMetrics,
    /// Scroll metrics of the briefing/intel pane (or single compact scroll body).
    pub intel: ScrollMetrics,
}

/// Render the campaign browser and briefing screen, returning a fresh
/// [`DrawList`], [`Targets`], and [`CampaignMetrics`].
pub fn view(
    size: (i32, i32),
    safe: SafeArea,
    hover: Option<Point>,
    state: &CampaignState,
    model: &CampaignModel,
) -> (DrawList, Targets<CampaignHit>, CampaignMetrics) {
    let mut draw = DrawList::new();
    let mut targets = Targets::new();
    let metrics = view_into(
        Rect::new(0, 0, size.0, size.1),
        safe,
        hover,
        state,
        model,
        &mut draw,
        &mut targets,
    );
    (draw, targets, metrics)
}

/// Render the campaign browser and briefing screen directly into `draw` and
/// `targets` within `screen_rect`, respecting `safe_insets`.
#[allow(clippy::too_many_arguments)]
pub fn view_into(
    screen_rect: Rect,
    safe_insets: SafeArea,
    hover: Option<Point>,
    state: &CampaignState,
    model: &CampaignModel,
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
) -> CampaignMetrics {
    let size = (screen_rect.w, screen_rect.h);
    let safe = safe_insets.clamp_to(size);
    draw.fill(screen_rect, colour::BACKDROP);
    let area = safe.inset_rect(screen_rect);
    if area.w < 120 || area.h < 96 {
        return CampaignMetrics::default();
    }

    let compact = geom::is_compact(size);
    let split = !model.guest_only && area.w >= 480;

    // Outer container panel: full-bleed on compact, centered framed panel on desktop.
    let panel = if compact {
        screen_rect
    } else {
        let pw = (area.w - 24).clamp(560.min(area.w), 960);
        let ph = (area.h - 24).clamp(400.min(area.h), 640);
        Rect::new(
            area.x + (area.w - pw) / 2,
            area.y + (area.h - ph) / 2,
            pw,
            ph,
        )
    };

    let title = if model.guest_only {
        "MISSION BRIEFING"
    } else {
        "CAMPAIGNS"
    };
    let short = area.h < 360;
    let header_bottom = if compact {
        widget::panel_safe(draw, panel, safe, Some(title), if short { 1 } else { 2 })
    } else {
        widget::panel_scaled(draw, panel, Some(title), 1)
    };

    let content_rect = if compact {
        Rect::new(
            area.x + 6,
            header_bottom + 4,
            (area.w - 12).max(100),
            (area.bottom() - header_bottom - 6).max(40),
        )
    } else {
        Rect::new(
            panel.x + 12,
            header_bottom + 6,
            (panel.w - 24).max(100),
            (panel.bottom() - header_bottom - 12).max(40),
        )
    };

    let footer_h = if compact {
        if short { 42 } else { 48 }
    } else {
        36
    };
    let footer_rect = Rect::new(
        content_rect.x,
        content_rect.bottom() - footer_h,
        content_rect.w,
        footer_h,
    );
    let body_rect = Rect::new(
        content_rect.x,
        content_rect.y,
        content_rect.w,
        (footer_rect.y - content_rect.y - 6).max(32),
    );

    // When the reset confirmation modal is open, render underlying content as
    // visual context only (no underlying targets pushed so focus & pointer
    // clicks cannot activate obscured controls!).
    let mut dummy_targets = Targets::new();
    let active_targets: &mut Targets<CampaignHit> = if state.confirm_reset {
        &mut dummy_targets
    } else {
        targets
    };
    let active_hover = if state.confirm_reset { None } else { hover };

    let metrics = if split {
        draw_split_body(
            draw,
            active_targets,
            body_rect,
            state,
            model,
            active_hover,
            compact,
        )
    } else {
        draw_single_body(
            draw,
            active_targets,
            body_rect,
            state,
            model,
            active_hover,
            compact,
        )
    };

    draw_footer(
        draw,
        active_targets,
        footer_rect,
        model,
        active_hover,
        compact,
    );

    if state.confirm_reset {
        draw_reset_modal(draw, targets, screen_rect, area, hover, compact);
    }

    metrics
}

fn mode_badge_text(mode: MissionModeBadge, players_required: usize) -> String {
    match mode {
        MissionModeBadge::Solo => "SOLO".into(),
        MissionModeBadge::Coop => format!("CO-OP {players_required}P"),
    }
}

fn fit_art_rect(bounds: Rect, art_size: (i32, i32)) -> Rect {
    let (aw, ah) = (art_size.0.max(1), art_size.1.max(1));
    if bounds.w <= 0 || bounds.h <= 0 {
        return Rect::default();
    }
    let scale_w = i64::from(bounds.w) * i64::from(ah);
    let scale_h = i64::from(bounds.h) * i64::from(aw);
    let (rw, rh) = if scale_w <= scale_h {
        let w = bounds.w;
        let h =
            ((i64::from(w) * i64::from(ah)) / i64::from(aw)).clamp(1, i64::from(bounds.h)) as i32;
        (w, h)
    } else {
        let h = bounds.h;
        let w =
            ((i64::from(h) * i64::from(aw)) / i64::from(ah)).clamp(1, i64::from(bounds.w)) as i32;
        (w, h)
    };
    Rect::new(
        bounds.x + (bounds.w - rw) / 2,
        bounds.y + (bounds.h - rh) / 2,
        rw,
        rh,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_split_body(
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
    body: Rect,
    state: &CampaignState,
    model: &CampaignModel,
    hover: Option<Point>,
    compact: bool,
) -> CampaignMetrics {
    let gap = if compact { 6 } else { 10 };
    let left_w = ((body.w * 35) / 100).clamp(170, 290);
    let right_w = (body.w - left_w - gap).max(160);
    let left_r = Rect::new(body.x, body.y, left_w, body.h);
    let right_r = Rect::new(left_r.right() + gap, body.y, right_w, body.h);

    let list_metrics = draw_browser_pane(draw, targets, left_r, state, model, hover, compact);
    let intel_metrics = draw_briefing_pane(draw, targets, right_r, state, model, hover, compact);
    CampaignMetrics {
        list: list_metrics,
        intel: intel_metrics,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_browser_pane(
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
    area: Rect,
    state: &CampaignState,
    model: &CampaignModel,
    hover: Option<Point>,
    compact: bool,
) -> ScrollMetrics {
    draw.fill(area, colour::PANEL);
    draw.frame(area, colour::EDGE);
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));

    if model.campaigns.is_empty() {
        draw.text_centred(area, "No campaigns loaded", colour::DIM);
        return ScrollMetrics {
            viewport: area,
            content_h: 0,
        };
    }

    let pad = 6;
    let bar_w = 5;
    let inner_w = (area.w - 2 * pad - bar_w - 2).max(80);
    let vp = Rect::new(
        area.x + pad,
        area.y + pad,
        inner_w,
        (area.h - 2 * pad).max(20),
    );
    let sel_camp = state.selected_campaign.min(model.campaigns.len() - 1);
    let camp = &model.campaigns[sel_camp];

    let camp_btn_h = if compact { 30 } else { 24 };
    let mission_base_h = if compact { 44 } else { 38 };

    // Measure total content height.
    let mut content_h = 0;
    if model.campaigns.len() > 1 {
        content_h += 14 + model.campaigns.len() as i32 * (camp_btn_h + 4) + 4;
    }
    let meta_line = format!(
        "{} v{}  ({}/{})",
        camp.owner_id, camp.owner_version, camp.completed_count, camp.total_missions
    );
    let meta_lines = font::wrap(&meta_line, inner_w - 4);
    content_h += 16 + meta_lines.len() as i32 * 12 + 4;
    let dep_lines = camp
        .dependencies_notice
        .as_deref()
        .map(|s| font::wrap(s, inner_w - 4))
        .unwrap_or_default();
    if !dep_lines.is_empty() {
        content_h += dep_lines.len() as i32 * 12 + 4;
    }
    content_h += 16; // MISSIONS heading
    for m in &camp.missions {
        let lock_extra = match &m.lock {
            MissionLockState::Locked(reason) => font::wrap(reason, inner_w - 12).len() as i32 * 11,
            _ => 0,
        };
        content_h += mission_base_h + lock_extra + 5;
    }

    let metrics = ScrollMetrics {
        viewport: vp,
        content_h,
    };
    let scroll = metrics.clamp(state.list_scroll);
    let mut body = DrawList::new();
    let mut y = vp.y - scroll;

    if model.campaigns.len() > 1 {
        body.text_left(Rect::new(vp.x, y, inner_w, 13), "CAMPAIGNS", colour::ACCENT);
        y += 14;
        for (idx, c) in model.campaigns.iter().enumerate() {
            let r = Rect::new(vp.x, y, inner_w, camp_btn_h);
            let is_sel = idx == sel_camp;
            let lbl = format!("{} ({}/{})", c.title, c.completed_count, c.total_missions);
            if is_sel {
                widget::button_primary(&mut body, r, &lbl, hot(r) && hot(vp), true, 1);
            } else {
                widget::button(&mut body, r, &lbl, hot(r) && hot(vp), true);
            }
            targets.push_scrolled(r, vp, CampaignHit::SelectCampaign(idx));
            y += camp_btn_h + 4;
        }
        y += 4;
    }

    body.text_left_med(Rect::new(vp.x, y, inner_w, 16), &camp.title, colour::ACCENT);
    y += 16;
    for line in &meta_lines {
        body.text_left(Rect::new(vp.x, y, inner_w, 12), line, colour::DIM);
        y += 12;
    }
    y += 4;
    if !dep_lines.is_empty() {
        for line in &dep_lines {
            body.text_left(Rect::new(vp.x, y, inner_w, 12), line, colour::ACCENT);
            y += 12;
        }
        y += 4;
    }

    body.text_left(Rect::new(vp.x, y, inner_w, 14), "MISSIONS", colour::ACCENT);
    y += 16;

    let sel_mission = state
        .selected_mission
        .min(camp.missions.len().saturating_sub(1));
    for (idx, m) in camp.missions.iter().enumerate() {
        let lock_lines = match &m.lock {
            MissionLockState::Locked(reason) => font::wrap(reason, inner_w - 12),
            _ => Vec::new(),
        };
        let row_h = mission_base_h + lock_lines.len() as i32 * 11;
        let r = Rect::new(vp.x, y, inner_w, row_h);
        let is_sel = idx == sel_mission;
        let is_hot = hot(r) && hot(vp);
        body.fill(
            r,
            if is_hot {
                colour::HOT
            } else if is_sel {
                colour::RAISED
            } else {
                colour::BACKDROP
            },
        );
        body.frame(r, if is_sel { colour::ACCENT } else { colour::EDGE });
        if is_sel {
            body.fill(Rect::new(r.x, r.y, 3, r.h), colour::ACCENT);
        }

        let title_ink = if m.lock.is_playable() {
            colour::TEXT
        } else {
            colour::DIM
        };
        let title_line = format!("{}. {}", idx + 1, m.title);
        body.text_left_med(
            Rect::new(r.x + 6, r.y + 3, (r.w - 10).max(20), 17),
            &title_line,
            title_ink,
        );

        let badge = mode_badge_text(m.mode, m.players_required);
        let (status_lbl, status_ink) = match &m.lock {
            MissionLockState::Unlocked => ("Available", colour::ACCENT),
            MissionLockState::Completed => ("Completed", colour::GOOD),
            MissionLockState::Locked(_) => ("Locked", colour::BAD),
        };
        let sub_y = r.y + 21;
        let badge_w = (font::text_width(&badge) + 8).min(r.w / 2);
        body.text_left(Rect::new(r.x + 6, sub_y, badge_w, 13), &badge, colour::DIM);
        body.text_right_med(
            Rect::new(r.x + 6 + badge_w, sub_y, (r.w - badge_w - 10).max(20), 14),
            status_lbl,
            status_ink,
        );
        for (li, line) in lock_lines.iter().enumerate() {
            body.text_left(
                Rect::new(r.x + 6, r.y + 36 + li as i32 * 11, (r.w - 10).max(20), 11),
                line,
                colour::BAD,
            );
        }
        targets.push_scrolled(r, vp, CampaignHit::SelectMission(idx));
        y += row_h + 5;
    }

    draw.clipped(vp, body);
    widget::scroll_fades(draw, metrics, scroll);
    widget::scrollbar_metrics(
        draw,
        Rect::new(vp.right() + 2, vp.y, bar_w, vp.h),
        metrics,
        scroll,
    );
    metrics
}

#[allow(clippy::too_many_arguments)]
fn draw_briefing_pane(
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
    area: Rect,
    state: &CampaignState,
    model: &CampaignModel,
    hover: Option<Point>,
    compact: bool,
) -> ScrollMetrics {
    draw.fill(area, colour::PANEL);
    draw.frame(area, colour::EDGE);
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));

    let Some(b) = &model.briefing else {
        draw.text_centred(area, "Select a mission to view its briefing", colour::DIM);
        return ScrollMetrics {
            viewport: area,
            content_h: 0,
        };
    };

    let pad = if compact { 6 } else { 10 };
    let x = area.x + pad;
    let w = (area.w - 2 * pad).max(100);
    let mut y = area.y + pad;

    // Header: mission title + badge + players required.
    draw.text_left_med(Rect::new(x, y, w, 20), &b.mission_title, colour::ACCENT);
    y += 21;
    let sub = format!(
        "{}  /  {}  /  {} v{}",
        b.campaign_title,
        mode_badge_text(b.mode, b.players_required),
        b.owner_id,
        b.owner_version
    );
    draw.text_left(Rect::new(x, y, w, 13), &sub, colour::DIM);
    y += 16;

    // Controls strip: locales + cue + options + reset (non-guest).
    let btn_h = if compact { 26 } else { 22 };
    let mut cx = x;
    if b.locales.len() > 1 {
        for loc in &b.locales {
            let bw = (font::text_width(loc) + 14).clamp(32, 72);
            if cx + bw > x + w {
                cx = x;
                y += btn_h + 4;
            }
            let r = Rect::new(cx, y, bw, btn_h);
            let active = loc == &b.selected_locale;
            if active {
                widget::button_primary(draw, r, loc, hot(r), true, 1);
            } else {
                widget::button(draw, r, loc, hot(r), true);
            }
            targets.push(r, CampaignHit::SelectLocale(loc.clone()));
            cx += bw + 4;
        }
    }
    match b.cue {
        CueButtonState::None => {}
        CueButtonState::Stopped => {
            let bw = 78;
            if cx + bw > x + w {
                cx = x;
                y += btn_h + 4;
            }
            let r = Rect::new(cx, y, bw, btn_h);
            widget::button(draw, r, "Play audio", hot(r), true);
            targets.push(r, CampaignHit::PlayCue);
            cx += bw + 4;
        }
        CueButtonState::Playing => {
            let bw = 78;
            if cx + bw > x + w {
                cx = x;
                y += btn_h + 4;
            }
            let r = Rect::new(cx, y, bw, btn_h);
            widget::button_primary(draw, r, "Stop audio", hot(r), true, 1);
            targets.push(r, CampaignHit::StopCue);
            cx += bw + 4;
        }
    }
    if b.has_options {
        let bw = 82;
        if cx + bw > x + w {
            cx = x;
            y += btn_h + 4;
        }
        let r = Rect::new(cx, y, bw, btn_h);
        widget::button(draw, r, "Options", hot(r), true);
        targets.push(r, CampaignHit::OpenOptions);
        cx += bw + 4;
    }
    if !model.guest_only {
        let bw = 64;
        if cx + bw > x + w {
            cx = x;
            y += btn_h + 4;
        }
        let r = Rect::new(cx, y, bw, btn_h);
        widget::button_quiet(draw, r, "Reset", hot(r), true);
        targets.push(r, CampaignHit::ResetProgress);
        cx += bw + 4;
    }
    if cx > x {
        y += btn_h + 6;
    }

    if let Some((msg, bad)) = &b.status {
        let slines = font::wrap(msg, w - 8);
        let sh = slines.len() as i32 * 12 + 6;
        let sr = Rect::new(x, y, w, sh);
        draw.fill(sr, colour::RAISED);
        let ink = if *bad { colour::BAD } else { colour::ACCENT };
        draw.frame(sr, ink);
        for (i, line) in slines.iter().enumerate() {
            draw.text_left(
                Rect::new(sr.x + 4, sr.y + 3 + i as i32 * 12, sr.w - 8, 12),
                line,
                ink,
            );
        }
        y = sr.bottom() + 6;
    }

    if let MissionLockState::Locked(reason) = &b.lock {
        let rlines = font::wrap(&format!("Locked: {reason}"), w - 8);
        let rh = rlines.len() as i32 * 12 + 6;
        let rr = Rect::new(x, y, w, rh);
        draw.fill(rr, colour::RAISED);
        draw.frame(rr, colour::BAD);
        for (i, line) in rlines.iter().enumerate() {
            draw.text_left(
                Rect::new(rr.x + 4, rr.y + 3 + i as i32 * 12, rr.w - 8, 12),
                line,
                colour::BAD,
            );
        }
        y = rr.bottom() + 6;
    }

    // Scrollable intel + art + objectives viewport.
    let bar_w = 5;
    let vp_w = (w - bar_w - 4).max(80);
    let vp_h = (area.bottom() - pad - y).max(28);
    let vp = Rect::new(x, y, vp_w, vp_h);

    let text_w = vp.w - 8;
    let art_box_h = if b.art.is_some() {
        (vp.h / 2).clamp(56, 150)
    } else {
        0
    };
    let dep_lines = if model.guest_only {
        b.dependencies_notice
            .as_deref()
            .map(|s| font::wrap(s, text_w))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let intel_lines = font::wrap(&b.intel, text_w);
    let obj_wrapped: Vec<Vec<String>> = b
        .objectives
        .iter()
        .map(|o| font::wrap(o, text_w - 18))
        .collect();

    let mut content_h = 4;
    if !dep_lines.is_empty() {
        content_h += dep_lines.len() as i32 * 12 + 6;
    }
    if art_box_h > 0 {
        content_h += art_box_h + 8;
    }
    content_h += 14 + intel_lines.len() as i32 * 13 + 8;
    if !obj_wrapped.is_empty() {
        content_h += 15;
        for lines in &obj_wrapped {
            content_h += lines.len().max(1) as i32 * 13 + 4;
        }
    }

    let metrics = ScrollMetrics {
        viewport: vp,
        content_h,
    };

    // If intel overflows, place compact Up/Dn paging controls at the top-right
    // of the briefing area (without overlapping the viewport!).
    let body_vp = if metrics.overflows() && vp.h >= 54 {
        let strip_h = 20;
        Rect::new(vp.x, vp.y + strip_h + 3, vp.w, (vp.h - strip_h - 3).max(24))
    } else {
        vp
    };
    let body_metrics = ScrollMetrics {
        viewport: body_vp,
        content_h,
    };
    let scroll = body_metrics.clamp(state.intel_scroll);

    if body_vp != vp {
        let strip_h = 20;
        let up_r = Rect::new(vp.right() - 66, vp.y, 31, strip_h);
        let dn_r = Rect::new(vp.right() - 32, vp.y, 31, strip_h);
        let can_up = scroll > 0;
        let can_dn = scroll < body_metrics.max_scroll();
        draw.text_left(
            Rect::new(vp.x, vp.y, (up_r.x - vp.x - 4).max(20), strip_h),
            "BRIEFING",
            colour::ACCENT,
        );
        widget::button(draw, up_r, "Up", hot(up_r), can_up);
        if can_up {
            targets.push(up_r, CampaignHit::ScrollIntel(-1));
        }
        widget::button(draw, dn_r, "Dn", hot(dn_r), can_dn);
        if can_dn {
            targets.push(dn_r, CampaignHit::ScrollIntel(1));
        }
    }

    let mut body = DrawList::new();
    let mut by = body_vp.y + 4 - scroll;

    if !dep_lines.is_empty() {
        for line in &dep_lines {
            body.text_left(
                Rect::new(body_vp.x + 2, by, text_w, 12),
                line,
                colour::ACCENT,
            );
            by += 12;
        }
        by += 6;
    }

    if let Some((img_id, img_size)) = b.art {
        let art_frame = Rect::new(body_vp.x + 2, by, text_w, art_box_h);
        body.fill(art_frame, colour::BACKDROP);
        body.frame(art_frame, colour::EDGE);
        let dst = fit_art_rect(art_frame.inset(2), img_size);
        body.image(img_id, dst);
        by = art_frame.bottom() + 8;
    }

    body.text_left(
        Rect::new(body_vp.x + 2, by, text_w, 13),
        "INTEL",
        colour::ACCENT,
    );
    by += 14;
    for line in &intel_lines {
        body.text_left(Rect::new(body_vp.x + 2, by, text_w, 13), line, colour::TEXT);
        by += 13;
    }
    by += 8;

    if !obj_wrapped.is_empty() {
        body.text_left(
            Rect::new(body_vp.x + 2, by, text_w, 13),
            "OBJECTIVES",
            colour::ACCENT,
        );
        by += 15;
        for lines in &obj_wrapped {
            let rh = lines.len().max(1) as i32 * 13 + 2;
            let row_r = Rect::new(body_vp.x + 2, by, text_w, rh);
            body.fill(row_r, colour::RAISED);
            body.text_left(
                Rect::new(row_r.x + 4, row_r.y + 1, 14, 13),
                "-",
                colour::ACCENT,
            );
            for (i, line) in lines.iter().enumerate() {
                body.text_left(
                    Rect::new(
                        row_r.x + 18,
                        row_r.y + 1 + i as i32 * 13,
                        (row_r.w - 22).max(20),
                        13,
                    ),
                    line,
                    colour::TEXT,
                );
            }
            by += rh + 2;
        }
    }

    draw.clipped(body_vp, body);
    widget::scroll_fades(draw, body_metrics, scroll);
    widget::scrollbar_metrics(
        draw,
        Rect::new(body_vp.right() + 2, body_vp.y, bar_w, body_vp.h),
        body_metrics,
        scroll,
    );
    body_metrics
}

#[allow(clippy::too_many_arguments)]
fn draw_single_body(
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
    body_rect: Rect,
    state: &CampaignState,
    model: &CampaignModel,
    hover: Option<Point>,
    compact: bool,
) -> CampaignMetrics {
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let bar_w = 5;
    let vp_w = (body_rect.w - bar_w - 4).max(80);
    let mut vp = Rect::new(body_rect.x, body_rect.y, vp_w, body_rect.h);

    if model.campaigns.is_empty() && model.briefing.is_none() {
        draw.text_centred(body_rect, "No campaigns loaded", colour::DIM);
        return CampaignMetrics::default();
    }

    let inner_w = vp.w - 4;
    let btn_h = if compact { 34 } else { 26 };
    let mission_base_h = if compact { 44 } else { 38 };
    let ctrl_h = if compact { 32 } else { 24 };

    let controls_strip_height = |b: &BriefingView| -> i32 {
        let mut cx = 0;
        let mut rows = 0;
        let mut place = |bw: i32| {
            if rows == 0 {
                rows = 1;
            } else if cx > 0 && cx + bw > inner_w {
                cx = 0;
                rows += 1;
            }
            cx += bw + 4;
        };
        if b.locales.len() > 1 {
            for loc in &b.locales {
                let bw = (font::text_width(loc) + 16).clamp(38, 72);
                place(bw);
            }
        }
        if !matches!(b.cue, CueButtonState::None) {
            place(86);
        }
        if b.has_options {
            place(82);
        }
        if !model.guest_only {
            place(68);
        }
        if rows == 0 {
            0
        } else {
            (rows - 1) * (ctrl_h + 4) + ctrl_h + 6
        }
    };

    // Measure exact total content height (including wrapped controls strip and
    // viewport-dependent art height) before clamping scroll so compact screens
    // with up to 8 locales never truncate scroll reach.
    let measure_height = |vp_h: i32| -> i32 {
        let mut h = 0;
        if !model.guest_only && !model.campaigns.is_empty() {
            let sel_camp = state.selected_campaign.min(model.campaigns.len() - 1);
            let camp = &model.campaigns[sel_camp];
            if model.campaigns.len() > 1 {
                h += 14 + model.campaigns.len() as i32 * (btn_h + 4) + 4;
            }
            h += 18 + 14;
            if let Some(dep) = &camp.dependencies_notice {
                h += font::wrap(dep, inner_w).len() as i32 * 12 + 4;
            }
            h += 16;
            for m in &camp.missions {
                let lock_extra = match &m.lock {
                    MissionLockState::Locked(reason) => {
                        font::wrap(reason, inner_w - 12).len() as i32 * 11
                    }
                    _ => 0,
                };
                h += mission_base_h + lock_extra + 5;
            }
            h += 8;
        }
        if let Some(b) = &model.briefing {
            h += 21 + 16;
            h += controls_strip_height(b);
            if let Some((msg, _)) = &b.status {
                h += font::wrap(msg, inner_w - 8).len() as i32 * 12 + 12;
            }
            if let MissionLockState::Locked(reason) = &b.lock {
                let locked = format!("Locked: {reason}");
                h += font::wrap(&locked, inner_w - 8).len() as i32 * 12 + 12;
            }
            if b.art.is_some() {
                let art_h = 112.min((vp_h / 2).max(56));
                h += art_h + 8;
            }
            h += 14 + font::wrap(&b.intel, inner_w - 4).len() as i32 * 13 + 8;
            if !b.objectives.is_empty() {
                h += 15;
                for o in &b.objectives {
                    h += font::wrap(o, inner_w - 22).len().max(1) as i32 * 13 + 4;
                }
            }
        }
        (h + 8).max(0)
    };

    let prelim = ScrollMetrics {
        viewport: vp,
        content_h: measure_height(vp.h),
    };
    let strip_h = 24;
    let show_strip = prelim.overflows() && vp.h >= 60;
    let strip_y = vp.y;
    if show_strip {
        vp = Rect::new(vp.x, vp.y + strip_h + 4, vp.w, (vp.h - strip_h - 4).max(24));
    }
    let body_prelim = ScrollMetrics {
        viewport: vp,
        content_h: measure_height(vp.h),
    };
    let scroll = body_prelim.clamp(state.intel_scroll);
    if show_strip {
        let up_r = Rect::new(vp.right() - 72, strip_y, 34, strip_h);
        let dn_r = Rect::new(vp.right() - 35, strip_y, 34, strip_h);
        let can_up = scroll > 0;
        let can_dn = scroll < body_prelim.max_scroll();
        draw.text_left(
            Rect::new(vp.x, strip_y, (up_r.x - vp.x - 4).max(20), strip_h),
            if model.guest_only {
                "BRIEFING"
            } else {
                "CAMPAIGN & BRIEFING"
            },
            colour::ACCENT,
        );
        widget::button(draw, up_r, "Up", hot(up_r), can_up);
        if can_up {
            targets.push(up_r, CampaignHit::ScrollIntel(-1));
        }
        widget::button(draw, dn_r, "Dn", hot(dn_r), can_dn);
        if can_dn {
            targets.push(dn_r, CampaignHit::ScrollIntel(1));
        }
    }
    let mut body = DrawList::new();
    let mut y = vp.y + 4 - scroll;
    let start_y = y;

    if !model.guest_only && !model.campaigns.is_empty() {
        let sel_camp = state.selected_campaign.min(model.campaigns.len() - 1);
        let camp = &model.campaigns[sel_camp];
        if model.campaigns.len() > 1 {
            body.text_left(Rect::new(vp.x, y, inner_w, 13), "CAMPAIGNS", colour::ACCENT);
            y += 14;
            for (idx, c) in model.campaigns.iter().enumerate() {
                let r = Rect::new(vp.x, y, inner_w, btn_h);
                let lbl = format!("{} ({}/{})", c.title, c.completed_count, c.total_missions);
                if idx == sel_camp {
                    widget::button_primary(&mut body, r, &lbl, hot(r) && hot(vp), true, 1);
                } else {
                    widget::button(&mut body, r, &lbl, hot(r) && hot(vp), true);
                }
                targets.push_scrolled(r, vp, CampaignHit::SelectCampaign(idx));
                y += btn_h + 4;
            }
            y += 4;
        }
        body.text_left_med(Rect::new(vp.x, y, inner_w, 18), &camp.title, colour::ACCENT);
        y += 18;
        let meta = format!(
            "{} v{}  ({}/{})",
            camp.owner_id, camp.owner_version, camp.completed_count, camp.total_missions
        );
        body.text_left(Rect::new(vp.x, y, inner_w, 13), &meta, colour::DIM);
        y += 14;
        if let Some(dep) = &camp.dependencies_notice {
            for line in font::wrap(dep, inner_w) {
                body.text_left(Rect::new(vp.x, y, inner_w, 12), &line, colour::ACCENT);
                y += 12;
            }
            y += 4;
        }
        body.text_left(Rect::new(vp.x, y, inner_w, 14), "MISSIONS", colour::ACCENT);
        y += 16;
        let sel_mission = state
            .selected_mission
            .min(camp.missions.len().saturating_sub(1));
        for (idx, m) in camp.missions.iter().enumerate() {
            let lock_lines = match &m.lock {
                MissionLockState::Locked(reason) => font::wrap(reason, inner_w - 12),
                _ => Vec::new(),
            };
            let row_h = mission_base_h + lock_lines.len() as i32 * 11;
            let r = Rect::new(vp.x, y, inner_w, row_h);
            let is_sel = idx == sel_mission;
            body.fill(
                r,
                if hot(r) && hot(vp) {
                    colour::HOT
                } else if is_sel {
                    colour::RAISED
                } else {
                    colour::PANEL
                },
            );
            body.frame(r, if is_sel { colour::ACCENT } else { colour::EDGE });
            let title_ink = if m.lock.is_playable() {
                colour::TEXT
            } else {
                colour::DIM
            };
            body.text_left_med(
                Rect::new(r.x + 6, r.y + 3, (r.w - 10).max(20), 17),
                &format!("{}. {}", idx + 1, m.title),
                title_ink,
            );
            let badge = mode_badge_text(m.mode, m.players_required);
            let (status_lbl, status_ink) = match &m.lock {
                MissionLockState::Unlocked => ("Available", colour::ACCENT),
                MissionLockState::Completed => ("Completed", colour::GOOD),
                MissionLockState::Locked(_) => ("Locked", colour::BAD),
            };
            let bw = (font::text_width(&badge) + 8).min(r.w / 2);
            body.text_left(Rect::new(r.x + 6, r.y + 21, bw, 13), &badge, colour::DIM);
            body.text_right_med(
                Rect::new(r.x + 6 + bw, r.y + 21, (r.w - bw - 10).max(20), 14),
                status_lbl,
                status_ink,
            );
            for (li, line) in lock_lines.iter().enumerate() {
                body.text_left(
                    Rect::new(r.x + 6, r.y + 36 + li as i32 * 11, (r.w - 10).max(20), 11),
                    line,
                    colour::BAD,
                );
            }
            targets.push_scrolled(r, vp, CampaignHit::SelectMission(idx));
            y += row_h + 5;
        }
        body.fill(Rect::new(vp.x, y + 2, inner_w, 1), colour::EDGE);
        y += 8;
    }

    if let Some(b) = &model.briefing {
        body.text_left_med(
            Rect::new(vp.x, y, inner_w, 20),
            &b.mission_title,
            colour::ACCENT,
        );
        y += 21;
        let sub = format!(
            "{}  /  {}",
            b.campaign_title,
            mode_badge_text(b.mode, b.players_required)
        );
        body.text_left(Rect::new(vp.x, y, inner_w, 13), &sub, colour::DIM);
        y += 16;

        let mut cx = vp.x;
        if b.locales.len() > 1 {
            for loc in &b.locales {
                let bw = (font::text_width(loc) + 16).clamp(38, 72);
                if cx > vp.x && cx + bw > vp.x + inner_w {
                    cx = vp.x;
                    y += ctrl_h + 4;
                }
                let r = Rect::new(cx, y, bw, ctrl_h);
                if loc == &b.selected_locale {
                    widget::button_primary(&mut body, r, loc, hot(r) && hot(vp), true, 1);
                } else {
                    widget::button(&mut body, r, loc, hot(r) && hot(vp), true);
                }
                targets.push_scrolled(r, vp, CampaignHit::SelectLocale(loc.clone()));
                cx += bw + 4;
            }
        }
        match b.cue {
            CueButtonState::None => {}
            CueButtonState::Stopped => {
                let bw = 86;
                if cx > vp.x && cx + bw > vp.x + inner_w {
                    cx = vp.x;
                    y += ctrl_h + 4;
                }
                let r = Rect::new(cx, y, bw, ctrl_h);
                widget::button(&mut body, r, "Play audio", hot(r) && hot(vp), true);
                targets.push_scrolled(r, vp, CampaignHit::PlayCue);
                cx += bw + 4;
            }
            CueButtonState::Playing => {
                let bw = 86;
                if cx > vp.x && cx + bw > vp.x + inner_w {
                    cx = vp.x;
                    y += ctrl_h + 4;
                }
                let r = Rect::new(cx, y, bw, ctrl_h);
                widget::button_primary(&mut body, r, "Stop audio", hot(r) && hot(vp), true, 1);
                targets.push_scrolled(r, vp, CampaignHit::StopCue);
                cx += bw + 4;
            }
        }
        if b.has_options {
            let bw = 82;
            if cx > vp.x && cx + bw > vp.x + inner_w {
                cx = vp.x;
                y += ctrl_h + 4;
            }
            let r = Rect::new(cx, y, bw, ctrl_h);
            widget::button(&mut body, r, "Options", hot(r) && hot(vp), true);
            targets.push_scrolled(r, vp, CampaignHit::OpenOptions);
            cx += bw + 4;
        }
        if !model.guest_only {
            let bw = 68;
            if cx > vp.x && cx + bw > vp.x + inner_w {
                cx = vp.x;
                y += ctrl_h + 4;
            }
            let r = Rect::new(cx, y, bw, ctrl_h);
            widget::button_quiet(&mut body, r, "Reset", hot(r) && hot(vp), true);
            targets.push_scrolled(r, vp, CampaignHit::ResetProgress);
            cx += bw + 4;
        }
        if cx > vp.x {
            y += ctrl_h + 6;
        }

        if let Some((msg, bad)) = &b.status {
            let slines = font::wrap(msg, inner_w - 8);
            let sh = slines.len() as i32 * 12 + 6;
            let sr = Rect::new(vp.x, y, inner_w, sh);
            body.fill(sr, colour::RAISED);
            let ink = if *bad { colour::BAD } else { colour::ACCENT };
            body.frame(sr, ink);
            for (i, line) in slines.iter().enumerate() {
                body.text_left(
                    Rect::new(sr.x + 4, sr.y + 3 + i as i32 * 12, sr.w - 8, 12),
                    line,
                    ink,
                );
            }
            y = sr.bottom() + 6;
        }

        if let MissionLockState::Locked(reason) = &b.lock {
            let rlines = font::wrap(&format!("Locked: {reason}"), inner_w - 8);
            let rh = rlines.len() as i32 * 12 + 6;
            let rr = Rect::new(vp.x, y, inner_w, rh);
            body.fill(rr, colour::RAISED);
            body.frame(rr, colour::BAD);
            for (i, line) in rlines.iter().enumerate() {
                body.text_left(
                    Rect::new(rr.x + 4, rr.y + 3 + i as i32 * 12, rr.w - 8, 12),
                    line,
                    colour::BAD,
                );
            }
            y = rr.bottom() + 6;
        }

        if let Some((img_id, img_size)) = b.art {
            let art_h = 112.min((vp.h / 2).max(56));
            let art_frame = Rect::new(vp.x, y, inner_w, art_h);
            body.fill(art_frame, colour::BACKDROP);
            body.frame(art_frame, colour::EDGE);
            body.image(img_id, fit_art_rect(art_frame.inset(2), img_size));
            y = art_frame.bottom() + 8;
        }

        body.text_left(Rect::new(vp.x, y, inner_w, 13), "INTEL", colour::ACCENT);
        y += 14;
        for line in font::wrap(&b.intel, inner_w - 4) {
            body.text_left(Rect::new(vp.x, y, inner_w, 13), &line, colour::TEXT);
            y += 13;
        }
        y += 8;

        if !b.objectives.is_empty() {
            body.text_left(
                Rect::new(vp.x, y, inner_w, 13),
                "OBJECTIVES",
                colour::ACCENT,
            );
            y += 15;
            for o in &b.objectives {
                let olines = font::wrap(o, inner_w - 22);
                let rh = olines.len().max(1) as i32 * 13 + 2;
                let row_r = Rect::new(vp.x, y, inner_w, rh);
                body.fill(row_r, colour::RAISED);
                body.text_left(
                    Rect::new(row_r.x + 4, row_r.y + 1, 14, 13),
                    "-",
                    colour::ACCENT,
                );
                for (i, line) in olines.iter().enumerate() {
                    body.text_left(
                        Rect::new(
                            row_r.x + 18,
                            row_r.y + 1 + i as i32 * 13,
                            (row_r.w - 22).max(20),
                            13,
                        ),
                        line,
                        colour::TEXT,
                    );
                }
                y += rh + 2;
            }
        }
    }

    let content_h = (y - start_y + 8).max(0);
    let metrics = ScrollMetrics {
        viewport: vp,
        content_h,
    };
    draw.clipped(vp, body);
    widget::scroll_fades(draw, metrics, scroll);
    widget::scrollbar_metrics(
        draw,
        Rect::new(vp.right() + 2, vp.y, bar_w, vp.h),
        metrics,
        scroll,
    );
    CampaignMetrics {
        list: ScrollMetrics::default(),
        intel: metrics,
    }
}

fn draw_footer(
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
    footer: Rect,
    model: &CampaignModel,
    hover: Option<Point>,
    compact: bool,
) {
    draw.fill(Rect::new(footer.x, footer.y, footer.w, 1), colour::EDGE);
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let btn_y = footer.y + 5;
    let btn_h = (footer.h - 8).clamp(24, 42);

    let (back_hit, back_lbl, primary) = match &model.briefing {
        Some(b) => match b.role {
            BriefingRole::Solo => {
                let lbl = if matches!(b.lock, MissionLockState::Completed) {
                    "Replay mission"
                } else {
                    "Start mission"
                };
                (
                    CampaignHit::Back,
                    "Back",
                    Some((CampaignHit::StartSolo, lbl, b.lock.is_playable())),
                )
            }
            BriefingRole::CoopHost => (
                CampaignHit::Back,
                "Back",
                Some((CampaignHit::HostCoop, "Host co-op", b.lock.is_playable())),
            ),
            BriefingRole::CoopGuest { ready, can_ready } => {
                let lbl = if ready { "Not ready" } else { "Ready" };
                (
                    CampaignHit::GuestBack,
                    "Leave",
                    Some((CampaignHit::GuestReady, lbl, can_ready)),
                )
            }
        },
        None => (CampaignHit::Back, "Back", None),
    };

    if let Some((prim_hit, prim_lbl, prim_enabled)) = primary {
        let gap = 8;
        let back_w = if compact {
            ((footer.w - gap) * 2 / 5).clamp(72, 160)
        } else {
            120.min((footer.w - gap) / 3)
        };
        let prim_w = if compact {
            (footer.w - gap - back_w).max(80)
        } else {
            180.min((footer.w - gap - back_w).max(80))
        };
        let back_r = Rect::new(footer.x, btn_y, back_w, btn_h);
        let prim_r = Rect::new(footer.right() - prim_w, btn_y, prim_w, btn_h);
        widget::button_quiet(draw, back_r, back_lbl, hot(back_r), true);
        targets.push(back_r, back_hit);
        widget::button_primary(draw, prim_r, prim_lbl, hot(prim_r), prim_enabled, 1);
        if prim_enabled {
            targets.push(prim_r, prim_hit);
        }
    } else {
        let back_w = if compact { footer.w } else { 140.min(footer.w) };
        let back_r = Rect::new(footer.x, btn_y, back_w, btn_h);
        widget::button_quiet(draw, back_r, back_lbl, hot(back_r), true);
        targets.push(back_r, back_hit);
    }
}

fn draw_reset_modal(
    draw: &mut DrawList,
    targets: &mut Targets<CampaignHit>,
    screen_rect: Rect,
    area: Rect,
    hover: Option<Point>,
    compact: bool,
) {
    draw.fill(screen_rect, [0, 0, 0, 176]);
    let mw = (area.w - 24).clamp(220.min(area.w), 380);
    let mh = if compact { 146 } else { 132 };
    let modal = Rect::new(
        area.x + (area.w - mw) / 2,
        area.y + (area.h - mh) / 2,
        mw,
        mh,
    );
    let top = widget::panel_scaled(draw, modal, Some("RESET PROGRESS"), 1);
    let text_w = (modal.w - 20).max(80);
    let lines = font::wrap(
        "Clear local completion progress for this campaign? This cannot be undone.",
        text_w,
    );
    for (i, line) in lines.iter().enumerate() {
        draw.text_left(
            Rect::new(modal.x + 10, top + 8 + i as i32 * 13, text_w, 13),
            line,
            colour::TEXT,
        );
    }
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let btn_h = if compact { 36 } else { 26 };
    let gap = 8;
    let bw = ((modal.w - 20 - gap) / 2).max(60);
    let by = modal.bottom() - btn_h - 10;
    let cancel_r = Rect::new(modal.x + 10, by, bw, btn_h);
    let confirm_r = Rect::new(cancel_r.right() + gap, by, bw, btn_h);
    widget::button_quiet(draw, cancel_r, "Cancel", hot(cancel_r), true);
    targets.push(cancel_r, CampaignHit::CancelReset);
    widget::button_primary(draw, confirm_r, "Confirm reset", hot(confirm_r), true, 1);
    targets.push(confirm_r, CampaignHit::ConfirmReset);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Prim;
    use crate::widget::{Focus, Nav};

    fn sample_model(role: BriefingRole, lock: MissionLockState, guest_only: bool) -> CampaignModel {
        let campaigns = vec![
            CampaignSummary {
                owner_id: "dawn-campaign".into(),
                owner_version: "1.0.0".into(),
                title: "Operation Dawn".into(),
                dependencies_notice: Some("Requires shared mod: dawn-rules".into()),
                completed_count: 1,
                total_missions: 2,
                missions: vec![
                    MissionSummary {
                        id: "harbor".into(),
                        title: "Harbor Landing".into(),
                        mode: MissionModeBadge::Solo,
                        players_required: 1,
                        lock: MissionLockState::Completed,
                    },
                    MissionSummary {
                        id: "citadel".into(),
                        title: "Citadel Siege".into(),
                        mode: MissionModeBadge::Coop,
                        players_required: 2,
                        lock: lock.clone(),
                    },
                ],
            },
            CampaignSummary {
                owner_id: "frost-ops".into(),
                owner_version: "0.9.1".into(),
                title: "Frost Line".into(),
                dependencies_notice: None,
                completed_count: 0,
                total_missions: 1,
                missions: vec![MissionSummary {
                    id: "outpost".into(),
                    title: "Northern Outpost".into(),
                    mode: MissionModeBadge::Solo,
                    players_required: 1,
                    lock: MissionLockState::Unlocked,
                }],
            },
        ];
        let briefing = Some(BriefingView {
            campaign_title: "Operation Dawn".into(),
            owner_id: "dawn-campaign".into(),
            owner_version: "1.0.0".into(),
            dependencies_notice: Some("Requires shared mod: dawn-rules".into()),
            locales: vec!["en".into(), "es".into()],
            selected_locale: "en".into(),
            mission_id: "citadel".into(),
            mission_title: "Citadel Siege".into(),
            mode: MissionModeBadge::Coop,
            players_required: 2,
            lock,
            intel: "Recon confirms heavy coastal fortifications guarding the northern dock. Advance carefully and neutralize all radar towers before dawn. ".repeat(6),
            objectives: vec![
                "Destroy the coastal radar array".into(),
                "Keep the command vehicle alive".into(),
            ],
            art: Some((BRIEFING_IMAGE, (640, 360))),
            cue: CueButtonState::Stopped,
            has_options: true,
            role,
            status: None,
        });
        CampaignModel {
            campaigns,
            briefing,
            guest_only,
        }
    }

    fn has_briefing_image(list: &DrawList) -> bool {
        list.prims.iter().any(|p| match p {
            Prim::Image { id, .. } => *id == BRIEFING_IMAGE,
            Prim::Clip { list, .. } | Prim::Layer { list, .. } => has_briefing_image(list),
            _ => false,
        })
    }

    #[test]
    fn browser_and_briefing_render_cleanly_on_all_five_target_viewports() {
        let model = sample_model(BriefingRole::CoopHost, MissionLockState::Unlocked, false);
        let state = CampaignState {
            selected_campaign: 0,
            selected_mission: 1,
            list_scroll: 0,
            intel_scroll: 0,
            confirm_reset: false,
        };
        for size in [(1280, 720), (800, 600), (360, 640), (320, 568), (568, 320)] {
            let (d, t, metrics) = view(size, SafeArea::ZERO, None, &state, &model);
            let texts = d.texts().join(" ");
            assert!(texts.contains("Operation Dawn"), "{size:?}");
            assert!(texts.contains("Citadel Siege"), "{size:?}");
            assert!(texts.contains("CO-OP 2P"), "{size:?}");
            assert!(t.rect_of(&CampaignHit::Back).is_some(), "{size:?}");
            assert!(t.rect_of(&CampaignHit::HostCoop).is_some(), "{size:?}");
            assert!(
                t.stops
                    .iter()
                    .any(|s| s.main == CampaignHit::SelectLocale("es".into())),
                "{size:?} locale focus stop missing"
            );
            assert!(
                t.stops.iter().any(|s| s.main == CampaignHit::OpenOptions),
                "{size:?} options focus stop missing"
            );
            assert!(
                t.stops.iter().any(|s| s.main == CampaignHit::PlayCue),
                "{size:?} cue focus stop missing"
            );
            assert!(
                t.stops.iter().any(|s| s.main == CampaignHit::ResetProgress),
                "{size:?} reset focus stop missing"
            );
            assert!(has_briefing_image(&d), "{size:?} briefing art missing");

            // No overlapping pointer targets and all stay inside screen bounds.
            for (i, (r, hit)) in t.list.iter().enumerate() {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                    "{size:?} {hit:?} offscreen {r:?}"
                );
                assert_eq!(t.hit(r.centre()), Some(hit.clone()), "{size:?} {hit:?}");
                for (other, other_hit) in &t.list[i + 1..] {
                    assert!(
                        r.intersect(other).is_empty(),
                        "{size:?} {hit:?} {r:?} overlaps {other_hit:?} {other:?}"
                    );
                }
            }
            // Sticky footer Back and HostCoop never overlap the scrollable intel viewport.
            let back = t.rect_of(&CampaignHit::Back).unwrap();
            let host = t.rect_of(&CampaignHit::HostCoop).unwrap();
            assert!(
                back.intersect(&metrics.intel.viewport).is_empty(),
                "{size:?} Back overlaps intel viewport"
            );
            assert!(
                host.intersect(&metrics.intel.viewport).is_empty(),
                "{size:?} Host overlaps intel viewport"
            );
        }
    }

    #[test]
    fn locked_mission_disables_launch_and_shows_reason() {
        let model = sample_model(
            BriefingRole::Solo,
            MissionLockState::Locked("Complete Harbor Landing first.".into()),
            false,
        );
        let state = CampaignState::default();
        let (d, t, _) = view((800, 600), SafeArea::ZERO, None, &state, &model);
        let text = d.texts().join(" ");
        assert!(text.contains("Complete Harbor Landing first."));
        assert!(t.rect_of(&CampaignHit::StartSolo).is_none());
        assert!(t.rect_of(&CampaignHit::Back).is_some());
    }

    #[test]
    fn guest_briefing_and_reset_confirm_trap_targets_cleanly() {
        let guest_model = sample_model(
            BriefingRole::CoopGuest {
                ready: false,
                can_ready: true,
            },
            MissionLockState::Unlocked,
            true,
        );
        let state = CampaignState::default();
        let (_, gt, _) = view((360, 640), SafeArea::ZERO, None, &state, &guest_model);
        assert!(gt.rect_of(&CampaignHit::GuestBack).is_some());
        assert!(gt.rect_of(&CampaignHit::GuestReady).is_some());
        assert!(gt.rect_of(&CampaignHit::ResetProgress).is_none());
        assert!(gt.rect_of(&CampaignHit::SelectMission(0)).is_none());

        // Reset confirmation modal exposes ONLY CancelReset and ConfirmReset.
        let host_model = sample_model(BriefingRole::Solo, MissionLockState::Unlocked, false);
        let confirm_state = CampaignState {
            confirm_reset: true,
            ..CampaignState::default()
        };
        let (_, ct, _) = view(
            (800, 600),
            SafeArea::ZERO,
            None,
            &confirm_state,
            &host_model,
        );
        assert_eq!(ct.list.len(), 2);
        assert!(ct.rect_of(&CampaignHit::CancelReset).is_some());
        assert!(ct.rect_of(&CampaignHit::ConfirmReset).is_some());
        let mut focus = Focus::new();
        assert_eq!(focus.nav(&ct, Nav::Next), None);
        assert_eq!(
            focus.nav(&ct, Nav::Activate),
            Some(CampaignHit::CancelReset)
        );
        assert_eq!(focus.nav(&ct, Nav::Next), None);
        assert_eq!(
            focus.nav(&ct, Nav::Activate),
            Some(CampaignHit::ConfirmReset)
        );
    }

    #[test]
    fn compact_single_body_with_eight_locales_reaches_bottom_objective_without_truncation() {
        let mut model = sample_model(BriefingRole::CoopHost, MissionLockState::Unlocked, false);
        let b = model.briefing.as_mut().unwrap();
        b.locales = vec![
            "en".into(),
            "es-419".into(),
            "fr-CA".into(),
            "de-DE".into(),
            "pt-BR".into(),
            "ja-JP".into(),
            "ko-KR".into(),
            "zh-CN".into(),
        ];
        b.objectives
            .push("Final extraction marker at the southern dock".into());
        for size in [(320, 568), (568, 320)] {
            let initial = CampaignState::default();
            let (_, _, metrics) = view(size, SafeArea::ZERO, None, &initial, &model);
            assert!(metrics.intel.overflows(), "{size:?} should overflow");
            let max_scroll = metrics.intel.max_scroll();
            let scrolled = CampaignState {
                intel_scroll: max_scroll,
                ..CampaignState::default()
            };
            let (_, targets, metrics2) = view(size, SafeArea::ZERO, None, &scrolled, &model);
            assert_eq!(metrics2.intel.content_h, metrics.intel.content_h);
            assert!(
                targets.rect_of(&CampaignHit::ScrollIntel(1)).is_none(),
                "{size:?} Dn button should be disabled at exact max_scroll"
            );
            assert!(
                targets.rect_of(&CampaignHit::ScrollIntel(-1)).is_some(),
                "{size:?} Up button should be enabled at exact max_scroll"
            );
        }
    }
}
