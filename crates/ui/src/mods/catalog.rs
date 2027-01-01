//! Browsable, searchable remote mod catalog tab rendered inside the Mod
//! Manager panel geometry.

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{Point, Rect, SafeArea};
use crate::menu::MenuHit;
use crate::mods::{Action, BUTTON, GAP, LINE, Tab, file_size};
use crate::widget::{self, ScrollMetrics, Targets};

/// Local library installation status of one catalog entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogInstallStatus {
    /// Not currently present in the local mod library.
    Available,
    /// Identical verified SHA-256 is already installed and disabled.
    InstalledDisabled,
    /// Identical verified SHA-256 is already installed and enabled.
    InstalledActive,
    /// A local mod with the same name or ID exists with a different SHA-256.
    UpdateAvailable,
}

/// One remote catalog mod card displayed in [`CatalogView`].
pub struct CatalogItem<'a> {
    /// Display name advertised by the catalog feed.
    pub name: &'a str,
    /// Version string advertised by the catalog feed.
    pub version: &'a str,
    /// Author name advertised by the catalog feed.
    pub author: &'a str,
    /// Short single-line or wrapped summary from the catalog feed.
    pub summary: &'a str,
    /// Lowercase filter tags from the catalog feed.
    pub tags: &'a [String],
    /// Declared target pack label from the catalog feed.
    pub target: &'a str,
    /// Optional pre-download pack advisory (e.g. `"Catalog targets Free Pack"`),
    /// rendered in accent colour without making claims about an unverified
    /// manifest.
    pub target_advisory: Option<&'a str>,
    /// Declared archive byte size.
    pub bytes: u32,
    /// Current local install status for this entry.
    pub status: CatalogInstallStatus,
}

/// Loading state of the currently selected catalog feed.
pub enum CatalogFeedState<'a> {
    /// Feed has not been requested yet.
    Idle,
    /// Feed JSON is currently downloading.
    Loading,
    /// Filtered entries ready for browsing.
    Ready(Vec<CatalogItem<'a>>),
    /// Feed download or validation failed with an actionable error message.
    Error(&'a str),
}

/// Browsable, searchable remote mod catalog view rendered inside the Mod
/// Manager outer panel.
pub struct CatalogView<'a> {
    /// Human-readable name of the active catalog feed.
    pub feed_name: &'a str,
    /// Validated URL of the active catalog feed.
    pub feed_url: &'a str,
    /// Zero-based index of the active feed.
    pub feed_index: usize,
    /// Total number of configured feeds (built-in plus custom).
    pub feed_count: usize,
    /// Whether the active feed is a custom feed that can be removed.
    pub can_remove_feed: bool,
    /// Whether the inline custom-feed URL form is expanded.
    pub adding_feed: bool,
    /// Current text in the custom-feed URL field.
    pub feed_input: &'a str,
    /// Whether the custom-feed URL field holds text-input focus.
    pub feed_input_focused: bool,
    /// Inline validation error for the custom-feed URL field, if any.
    pub feed_input_error: Option<&'a str>,
    /// Current catalog search query string.
    pub search: &'a str,
    /// Whether the catalog search field holds text-input focus.
    pub search_focused: bool,
    /// Whether catalog entries are filtered to the active pack.
    pub compatible_only: bool,
    /// Total unfiltered entry count in the loaded feed.
    pub total_count: usize,
    /// Current feed loading state and filtered items.
    pub state: CatalogFeedState<'a>,
    /// Number of mods currently in the local library.
    pub installed_count: usize,
    /// Maximum local mod library capacity.
    pub capacity: usize,
    /// Optional non-fatal persistence or session-only notice (rendered in
    /// accent colour, never prefixed with `"Change failed"`).
    pub notice: Option<&'a str>,
    /// Whether an active background job disables mutating actions.
    pub busy: bool,
    /// Whether to omit the bottom footer bar (e.g. while a mobile soft keyboard
    /// is visible) so the scrolling viewport keeps room for the active text field.
    pub hide_footer: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardLayout {
    Inline,
    Below,
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonTone {
    Standard,
    Primary,
    Quiet,
}

struct CatalogControls {
    targets: Targets<MenuHit>,
    hover: Option<Point>,
    viewport: Rect,
    busy: bool,
}

impl CatalogControls {
    fn sticky_button(
        &mut self,
        draw: &mut DrawList,
        rect: Rect,
        action: Action,
        label: &str,
        enabled: bool,
        tone: ButtonTone,
    ) {
        self.sticky_button_inner(draw, rect, action, label, enabled, tone, true);
    }

    fn sticky_hit_button(
        &mut self,
        draw: &mut DrawList,
        rect: Rect,
        action: Action,
        label: &str,
        enabled: bool,
        tone: ButtonTone,
    ) {
        self.sticky_button_inner(draw, rect, action, label, enabled, tone, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn sticky_button_inner(
        &mut self,
        draw: &mut DrawList,
        rect: Rect,
        action: Action,
        label: &str,
        enabled: bool,
        tone: ButtonTone,
        add_focus: bool,
    ) {
        let hit = MenuHit::Manage(action);
        let enabled = enabled
            && (!self.busy || matches!(action, Action::Cancel | Action::Tab(Tab::Installed)));
        if enabled {
            if add_focus {
                self.targets.push_focus(rect, hit);
            }
            self.targets.push_hit(rect, hit);
        }
        let hot = enabled && self.hover.is_some_and(|p| rect.contains(p));
        Self::draw_button(draw, rect, label, hot, enabled, tone);
    }

    fn scroll_button(
        &mut self,
        draw: &mut DrawList,
        rect: Rect,
        action: Action,
        label: &str,
        enabled: bool,
        tone: ButtonTone,
    ) {
        let hit = MenuHit::Manage(action);
        let enabled = enabled && (!self.busy || action == Action::Cancel);
        let label_area = rect.inset(10);
        let visible = label_area.intersect(&self.viewport) == label_area;
        if enabled {
            self.targets.push_focus(rect, hit);
            if visible {
                self.targets.push_hit_clipped(rect, self.viewport, hit);
            }
        }
        let hot = enabled
            && visible
            && self
                .hover
                .is_some_and(|p| self.viewport.contains(p) && rect.contains(p));
        Self::draw_button(draw, rect, label, hot, enabled && visible, tone);
    }

    fn scroll_field(
        &mut self,
        draw: &mut DrawList,
        rect: Rect,
        action: Action,
        value: &str,
        placeholder: &str,
        focused: bool,
    ) {
        let hit = MenuHit::Manage(action);
        let enabled = !self.busy;
        let label_area = rect.inset(10);
        let visible = label_area.intersect(&self.viewport) == label_area;
        if enabled {
            self.targets.push_focus(rect, hit);
            if visible {
                self.targets.push_hit_clipped(rect, self.viewport, hit);
            }
        }
        let hot = enabled
            && visible
            && self
                .hover
                .is_some_and(|p| self.viewport.contains(p) && rect.contains(p));
        widget::search_field_scaled(draw, rect, value, placeholder, focused && enabled, hot, 1);
    }

    fn draw_button(
        draw: &mut DrawList,
        rect: Rect,
        label: &str,
        hot: bool,
        enabled: bool,
        tone: ButtonTone,
    ) {
        match tone {
            ButtonTone::Primary => {
                let scale = if font::text_width(label) * 2 + 16 <= rect.w {
                    2
                } else {
                    1
                };
                widget::button_primary(draw, rect, label, hot, enabled, scale);
            }
            ButtonTone::Quiet => widget::button_quiet(draw, rect, label, hot, enabled),
            ButtonTone::Standard => widget::button(draw, rect, label, hot, enabled),
        }
    }
}

struct EntryCard {
    title: String,
    summary: String,
    meta: String,
    advisory: Option<String>,
    status: CatalogInstallStatus,
    y: i32,
    height: i32,
    btn_y_off: i32,
}

impl EntryCard {
    fn new(item: &CatalogItem<'_>, y: i32, text_w: i32, layout: CardLayout) -> Self {
        let ver = if item.version.starts_with(['v', 'V']) {
            item.version.to_owned()
        } else {
            format!("v{}", item.version)
        };
        let badge = match item.status {
            CatalogInstallStatus::Available => "",
            CatalogInstallStatus::InstalledDisabled => "   /   Installed",
            CatalogInstallStatus::InstalledActive => "   /   Active",
            CatalogInstallStatus::UpdateAvailable => "   /   Update",
        };
        let title = format!("{}  {ver}{badge}", item.name);
        let summary = item.summary.to_owned();
        let mut parts = vec![
            format!("by {}", item.author),
            item.target.to_owned(),
            file_size(item.bytes),
        ];
        if !item.tags.is_empty() {
            parts.push(item.tags.join(", "));
        }
        let meta = parts.join("   /   ");
        let advisory = item.target_advisory.map(str::to_owned);
        let text_lines = font::lines_med(&title, text_w).len()
            + font::lines_med(&summary, text_w).len()
            + font::lines_med(&meta, text_w).len()
            + advisory
                .as_deref()
                .map_or(0, |a| font::lines_med(a, text_w).len());
        let text_h = text_lines as i32 * LINE;
        let (height, btn_y_off) = if layout == CardLayout::Inline {
            let h = 2 * GAP + text_h.max(BUTTON);
            (h, (h - BUTTON) / 2)
        } else {
            let btn_off = GAP + text_h + GAP;
            (btn_off + BUTTON + GAP, btn_off)
        };
        Self {
            title,
            summary,
            meta,
            advisory,
            status: item.status,
            y,
            height,
            btn_y_off,
        }
    }
}

fn reveal_span(top: i32, h: i32, viewport_h: i32, scroll: i32, metrics: ScrollMetrics) -> i32 {
    let margin = GAP.min((viewport_h - h).max(0) / 2);
    if top < scroll {
        metrics.clamp(top - margin)
    } else if top + h > scroll + viewport_h {
        metrics.clamp(top + h + margin - viewport_h)
    } else {
        scroll
    }
}

impl CatalogView<'_> {
    /// Renders the catalog browser inside the same outer panel geometry as
    /// [`super::Manager::view`].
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

        let title_width = font::text_width("MOD MANAGER") * scale + 16;
        let status_width = (w - title_width - 6).max(1);
        let (status, status_ink) = match &self.state {
            CatalogFeedState::Loading => ("Loading...".to_owned(), colour::ACCENT),
            CatalogFeedState::Error(_) => ("Catalog error".to_owned(), colour::BAD),
            CatalogFeedState::Idle => ("Catalog".to_owned(), colour::TEXT),
            CatalogFeedState::Ready(items) => {
                let full = format!("Catalog   /   {}/{} mods", items.len(), self.total_count);
                let text = if font::text_width_med(&full) <= status_width {
                    full
                } else {
                    format!("{}/{} mods", items.len(), self.total_count)
                };
                (text, colour::TEXT)
            }
        };
        d.text_right_med(
            Rect::new(
                panel.x + title_width,
                panel.y + 1,
                status_width,
                (top - panel.y - 2).max(1),
            ),
            &status,
            status_ink,
        );

        let margin = if w >= 420 { 16 } else { 9 };
        let x = panel.x + margin;
        let inner = (w - 2 * margin).max(1);
        let layout = if inner >= 602 {
            CardLayout::Inline
        } else if inner >= 360 {
            CardLayout::Below
        } else {
            CardLayout::Split
        };
        let footer = panel.bottom() - BUTTON - GAP;
        let bottom = if self.hide_footer {
            panel.bottom() - 1
        } else {
            footer - GAP
        };
        let toolbar = BUTTON + 2 * GAP;
        let compact = bottom - top - toolbar < 2 * BUTTON;
        let start = if compact { top } else { top + toolbar };
        let viewport = Rect::new(panel.x + 1, start, (w - 2).max(1), (bottom - start).max(1));

        let mut c = CatalogControls {
            targets: Targets::new(),
            hover,
            viewport,
            busy: self.busy,
        };

        // Top toolbar when there is enough vertical room.
        let is_error = matches!(self.state, CatalogFeedState::Error(_));
        if !compact {
            let y_bar = top + GAP;
            let (inst_r, cat_r, ref_r) = if inner >= 480 {
                let tab_w = 140;
                (
                    Rect::new(x, y_bar, tab_w, BUTTON),
                    Rect::new(x + tab_w + GAP, y_bar, tab_w, BUTTON),
                    Rect::new(x + inner - tab_w, y_bar, tab_w, BUTTON),
                )
            } else {
                let third = ((inner - 2 * GAP) / 3).max(1);
                let last = (inner - 2 * (third + GAP)).max(1);
                (
                    Rect::new(x, y_bar, third, BUTTON),
                    Rect::new(x + third + GAP, y_bar, third, BUTTON),
                    Rect::new(x + 2 * (third + GAP), y_bar, last, BUTTON),
                )
            };
            c.sticky_button(
                &mut d,
                inst_r,
                Action::Tab(Tab::Installed),
                "Installed",
                true,
                ButtonTone::Quiet,
            );
            // Active tab indicator (non-interactive since Catalog is active).
            d.fill(cat_r, colour::HOT);
            d.frame(cat_r, colour::ACCENT);
            d.text_centred_med(cat_r, "Catalog", colour::ACCENT);
            d.fill(
                Rect::new(cat_r.x + 5, cat_r.bottom() - 4, (cat_r.w - 10).max(1), 2),
                colour::ACCENT,
            );
            if is_error {
                // On error, body Retry owns the keyboard focus stop while
                // toolbar Refresh remains directly clickable.
                c.sticky_hit_button(
                    &mut d,
                    ref_r,
                    Action::CatalogRefresh,
                    "Refresh",
                    true,
                    ButtonTone::Standard,
                );
            } else {
                let can_refresh = !matches!(self.state, CatalogFeedState::Loading);
                c.sticky_button(
                    &mut d,
                    ref_r,
                    Action::CatalogRefresh,
                    "Refresh",
                    can_refresh,
                    ButtonTone::Standard,
                );
            }
        }

        // Precompute scrollable body layout so ScrollMetrics and reveal match
        // drawn geometry exactly.
        let mut y_rel = GAP;
        let notice_lines: Vec<&str> = self
            .notice
            .map(|n| font::lines_med(n, (inner - 6).max(1)))
            .unwrap_or_default();
        if !notice_lines.is_empty() {
            y_rel += notice_lines.len() as i32 * LINE + GAP;
        }

        // Feed bar card.
        let feed_y = y_rel;
        let show_compact_refresh = compact && !is_error;
        let feed_actions_w = if layout == CardLayout::Inline {
            270
        } else {
            (inner - 10).max(1)
        };
        let feed_text_w = if layout == CardLayout::Inline && !show_compact_refresh {
            (inner - feed_actions_w - 22).max(1)
        } else {
            (inner - 16).max(1)
        };
        let feed_header = if self.feed_count > 1 {
            format!("FEED  ({}/{})", self.feed_index + 1, self.feed_count)
        } else {
            "FEED".to_owned()
        };
        let feed_name_lines = font::lines_med(self.feed_name, feed_text_w);
        let feed_url_lines = font::lines_med(self.feed_url, feed_text_w);
        let feed_text_h = LINE * (1 + feed_name_lines.len() + feed_url_lines.len()) as i32;
        let (feed_h, feed_btn_y_off, compact_refresh_y_off) =
            if layout == CardLayout::Inline && !show_compact_refresh {
                let fh = 2 * GAP + feed_text_h.max(BUTTON);
                (fh, (fh - BUTTON) / 2, 0)
            } else {
                let btn_off = GAP + feed_text_h + GAP;
                if show_compact_refresh {
                    let ref_off = btn_off + BUTTON + GAP;
                    (ref_off + BUTTON + GAP, btn_off, ref_off)
                } else {
                    (btn_off + BUTTON + GAP, btn_off, 0)
                }
            };
        y_rel += feed_h + GAP;

        // Optional inline Add Feed form.
        let add_form_y = y_rel;
        let add_err_lines: Vec<&str> = if self.adding_feed {
            self.feed_input_error
                .map(|e| font::lines_med(e, (inner - 16).max(1)))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let add_input_y_off = GAP + LINE + GAP;
        let add_err_h = if add_err_lines.is_empty() {
            0
        } else {
            add_err_lines.len() as i32 * LINE + GAP
        };
        let add_btns_y_off = add_input_y_off + BUTTON + GAP + add_err_h;
        let add_form_h = if self.adding_feed {
            add_btns_y_off + BUTTON + GAP
        } else {
            0
        };
        if self.adding_feed {
            y_rel += add_form_h + GAP;
        }

        // Search and compatibility filter bar.
        let search_y = y_rel;
        let (search_field_y, search_btns_y, search_h) = if layout == CardLayout::Inline {
            (search_y, search_y, BUTTON)
        } else {
            (search_y, search_y + BUTTON + GAP, 2 * BUTTON + GAP)
        };
        y_rel += search_h + GAP;

        // Feed body (idle / loading / error / cards).
        let body_y = y_rel;
        let card_btn_w = if layout == CardLayout::Inline {
            136
        } else {
            (inner - 12).max(1)
        };
        let card_text_w = if layout == CardLayout::Inline {
            (inner - card_btn_w - 24).max(1)
        } else {
            (inner - 16).max(1)
        };
        let mut retry_y = None;
        let mut cards = Vec::new();
        let mut state_msg_lines: Vec<(&str, [u8; 4])> = Vec::new();
        match &self.state {
            CatalogFeedState::Idle => {
                for line in font::lines_med(
                    "Select Refresh to load the mod catalog.",
                    (inner - 6).max(1),
                ) {
                    state_msg_lines.push((line, colour::DIM));
                }
                y_rel += state_msg_lines.len() as i32 * LINE + GAP;
            }
            CatalogFeedState::Loading => {
                for line in font::lines_med("Loading catalog feed...", (inner - 6).max(1)) {
                    state_msg_lines.push((line, colour::ACCENT));
                }
                y_rel += state_msg_lines.len() as i32 * LINE + GAP;
            }
            CatalogFeedState::Error(msg) => {
                for line in font::lines_med("Could not load catalog feed.", (inner - 6).max(1)) {
                    state_msg_lines.push((line, colour::BAD));
                }
                for line in font::lines_med(msg, (inner - 6).max(1)) {
                    state_msg_lines.push((line, colour::TEXT));
                }
                let ry = body_y + state_msg_lines.len() as i32 * LINE + GAP;
                retry_y = Some(ry);
                y_rel = ry + BUTTON + GAP;
            }
            CatalogFeedState::Ready(items) => {
                if items.is_empty() {
                    let msg = if !self.search.is_empty() || self.compatible_only {
                        "No catalog mods match the current filter."
                    } else {
                        "This catalog feed lists no mods."
                    };
                    for line in font::lines_med(msg, (inner - 6).max(1)) {
                        state_msg_lines.push((line, colour::DIM));
                    }
                    y_rel += state_msg_lines.len() as i32 * LINE + GAP;
                } else {
                    for item in items {
                        let card = EntryCard::new(item, y_rel, card_text_w, layout);
                        y_rel += card.height + GAP;
                        cards.push(card);
                    }
                }
            }
        }

        let metrics = ScrollMetrics {
            viewport,
            content_h: y_rel.max(1),
        };
        let mut scroll = metrics.clamp(scroll);
        if let Some(action) = reveal {
            match action {
                Action::CatalogNextFeed | Action::CatalogRemoveFeed => {
                    let (top_r, h_r) = if feed_h <= viewport.h {
                        (feed_y, feed_h)
                    } else {
                        (feed_y + feed_btn_y_off, BUTTON)
                    };
                    scroll = reveal_span(top_r, h_r, viewport.h, scroll, metrics);
                }
                Action::CatalogToggleAddFeed => {
                    if self.adding_feed {
                        let (top_r, h_r) = if add_form_h <= viewport.h {
                            (add_form_y, add_form_h)
                        } else {
                            (add_form_y + add_btns_y_off, BUTTON)
                        };
                        scroll = reveal_span(top_r, h_r, viewport.h, scroll, metrics);
                    } else {
                        let (top_r, h_r) = if feed_h <= viewport.h {
                            (feed_y, feed_h)
                        } else {
                            (feed_y + feed_btn_y_off, BUTTON)
                        };
                        scroll = reveal_span(top_r, h_r, viewport.h, scroll, metrics);
                    }
                }
                Action::CatalogFeedUrlField => {
                    if self.adding_feed {
                        scroll = reveal_span(
                            add_form_y + add_input_y_off,
                            BUTTON,
                            viewport.h,
                            scroll,
                            metrics,
                        );
                    }
                }
                Action::CatalogAddFeed => {
                    if self.adding_feed {
                        scroll = reveal_span(
                            add_form_y + add_btns_y_off,
                            BUTTON,
                            viewport.h,
                            scroll,
                            metrics,
                        );
                    }
                }
                Action::CatalogSearchField => {
                    scroll = reveal_span(search_field_y, BUTTON, viewport.h, scroll, metrics);
                }
                Action::CatalogClearSearch | Action::CatalogCompatibleOnly => {
                    scroll = reveal_span(search_btns_y, BUTTON, viewport.h, scroll, metrics);
                }
                Action::CatalogRetry => {
                    if let Some(ry) = retry_y {
                        scroll = reveal_span(ry, BUTTON, viewport.h, scroll, metrics);
                    } else if show_compact_refresh {
                        scroll = reveal_span(
                            feed_y + compact_refresh_y_off,
                            BUTTON,
                            viewport.h,
                            scroll,
                            metrics,
                        );
                    }
                }
                Action::CatalogDownload(i) => {
                    if let Some(card) = cards.get(i) {
                        let (top_r, h_r) = if card.height <= viewport.h {
                            (card.y, card.height)
                        } else {
                            (card.y + card.btn_y_off, BUTTON)
                        };
                        scroll = reveal_span(top_r, h_r, viewport.h, scroll, metrics);
                    }
                }
                _ => {}
            }
        }

        // Render scrollable body.
        let mut body = DrawList::new();
        let mut y = start - scroll + GAP;
        for line in &notice_lines {
            body.text_left_med(
                Rect::new(x, y, (inner - 6).max(1), LINE),
                line,
                colour::ACCENT,
            );
            y += LINE;
        }
        if !notice_lines.is_empty() {
            y += GAP;
        }

        // Feed bar card.
        body.fill(Rect::new(x, y, inner, feed_h), colour::BACKDROP);
        body.fill(Rect::new(x, y, 3, feed_h), colour::ACCENT);
        let mut line_y = y + GAP;
        body.text_left_med(
            Rect::new(x + 6, line_y, feed_text_w, LINE),
            &feed_header,
            colour::ACCENT,
        );
        line_y += LINE;
        for line in &feed_name_lines {
            body.text_left_med(
                Rect::new(x + 6, line_y, feed_text_w, LINE),
                line,
                colour::TEXT,
            );
            line_y += LINE;
        }
        for line in &feed_url_lines {
            body.text_left_med(
                Rect::new(x + 6, line_y, feed_text_w, LINE),
                line,
                colour::DIM,
            );
            line_y += LINE;
        }
        let feed_btns_x = if layout == CardLayout::Inline && !show_compact_refresh {
            x + inner - feed_actions_w - 5
        } else {
            x + 5
        };
        let feed_btns_span = if layout == CardLayout::Inline && !show_compact_refresh {
            feed_actions_w
        } else {
            (inner - 10).max(1)
        };
        let third = ((feed_btns_span - 2 * GAP) / 3).max(1);
        let feed_widths = [third, third, (feed_btns_span - 2 * (third + GAP)).max(1)];
        let mut fx = feed_btns_x;
        let fy = y + feed_btn_y_off;
        for ((action, label, enabled, tone), bw) in [
            (
                Action::CatalogNextFeed,
                "Switch",
                self.feed_count > 1,
                ButtonTone::Standard,
            ),
            (
                Action::CatalogToggleAddFeed,
                if feed_widths[1] >= font::text_width_med("Add feed") + 10 {
                    "Add feed"
                } else {
                    "Add"
                },
                !self.adding_feed,
                ButtonTone::Standard,
            ),
            (
                Action::CatalogRemoveFeed,
                "Remove",
                self.can_remove_feed,
                ButtonTone::Quiet,
            ),
        ]
        .into_iter()
        .zip(feed_widths)
        {
            c.scroll_button(
                &mut body,
                Rect::new(fx, fy, bw, BUTTON),
                action,
                label,
                enabled,
                tone,
            );
            fx += bw + GAP;
        }
        if show_compact_refresh {
            let can_refresh = !matches!(self.state, CatalogFeedState::Loading);
            c.scroll_button(
                &mut body,
                Rect::new(
                    x + 5,
                    y + compact_refresh_y_off,
                    (inner - 10).max(1),
                    BUTTON,
                ),
                Action::CatalogRetry,
                "Refresh feed",
                can_refresh,
                ButtonTone::Standard,
            );
        }
        y += feed_h + GAP;

        // Add feed inline form.
        if self.adding_feed {
            body.fill(Rect::new(x, y, inner, add_form_h), colour::BACKDROP);
            body.fill(Rect::new(x, y, 3, add_form_h), colour::ACCENT);
            body.text_left_med(
                Rect::new(x + 6, y + GAP, (inner - 12).max(1), LINE),
                "CUSTOM FEED URL (HTTPS)",
                colour::ACCENT,
            );
            let input_r = Rect::new(x + 6, y + add_input_y_off, (inner - 12).max(1), BUTTON);
            c.scroll_field(
                &mut body,
                input_r,
                Action::CatalogFeedUrlField,
                self.feed_input,
                "https://example.com/catalog.json",
                self.feed_input_focused,
            );
            let mut ey = y + add_input_y_off + BUTTON + GAP;
            for line in &add_err_lines {
                body.text_left_med(
                    Rect::new(x + 6, ey, (inner - 12).max(1), LINE),
                    line,
                    colour::BAD,
                );
                ey += LINE;
            }
            let half_form = ((inner - 12 - GAP) / 2).max(1);
            let load_r = Rect::new(x + 6, y + add_btns_y_off, half_form, BUTTON);
            let cancel_r = Rect::new(
                x + 6 + half_form + GAP,
                y + add_btns_y_off,
                (inner - 12 - half_form - GAP).max(1),
                BUTTON,
            );
            c.scroll_button(
                &mut body,
                load_r,
                Action::CatalogAddFeed,
                "Load feed",
                !self.feed_input.trim().is_empty(),
                ButtonTone::Primary,
            );
            c.scroll_button(
                &mut body,
                cancel_r,
                Action::CatalogToggleAddFeed,
                "Cancel",
                true,
                ButtonTone::Quiet,
            );
            y += add_form_h + GAP;
        }

        // Search and compatibility filter bar.
        let compat_label = if self.compatible_only {
            "Compatible"
        } else {
            "All packs"
        };
        let (search_r, clear_r, compat_r) = if layout == CardLayout::Inline {
            let clear_w = 96;
            let compat_w = 144;
            let field_w = (inner - clear_w - compat_w - 2 * GAP).max(1);
            (
                Rect::new(x, y, field_w, BUTTON),
                Rect::new(x + field_w + GAP, y, clear_w, BUTTON),
                Rect::new(x + field_w + GAP + clear_w + GAP, y, compat_w, BUTTON),
            )
        } else {
            let half_w = ((inner - GAP) / 2).max(1);
            let row2_y = y + BUTTON + GAP;
            (
                Rect::new(x, y, inner, BUTTON),
                Rect::new(x, row2_y, half_w, BUTTON),
                Rect::new(
                    x + half_w + GAP,
                    row2_y,
                    (inner - half_w - GAP).max(1),
                    BUTTON,
                ),
            )
        };
        c.scroll_field(
            &mut body,
            search_r,
            Action::CatalogSearchField,
            self.search,
            "Search name, author, tag...",
            self.search_focused,
        );
        c.scroll_button(
            &mut body,
            clear_r,
            Action::CatalogClearSearch,
            "Clear",
            !self.search.is_empty(),
            ButtonTone::Quiet,
        );
        c.scroll_button(
            &mut body,
            compat_r,
            Action::CatalogCompatibleOnly,
            compat_label,
            true,
            ButtonTone::Standard,
        );
        let compat_ink = if self.compatible_only {
            colour::GOOD
        } else {
            colour::DIM
        };
        body.fill(
            Rect::new(
                compat_r.x + 5,
                compat_r.y + BUTTON - 5,
                (compat_r.w - 10).max(1),
                2,
            ),
            compat_ink,
        );
        y += search_h + GAP;

        // Feed state message or cards.
        if !state_msg_lines.is_empty() {
            for (line, ink) in &state_msg_lines {
                body.text_left_med(Rect::new(x, y, (inner - 6).max(1), LINE), line, *ink);
                y += LINE;
            }
            if retry_y.is_some() {
                y += GAP;
                c.scroll_button(
                    &mut body,
                    Rect::new(x, y, inner.min(200), BUTTON),
                    Action::CatalogRetry,
                    "Retry",
                    true,
                    ButtonTone::Primary,
                );
            }
        } else {
            for (i, card) in cards.into_iter().enumerate() {
                let stripe = match card.status {
                    CatalogInstallStatus::InstalledActive => colour::GOOD,
                    CatalogInstallStatus::InstalledDisabled
                    | CatalogInstallStatus::UpdateAvailable => colour::ACCENT,
                    CatalogInstallStatus::Available => colour::DIM,
                };
                body.fill(Rect::new(x, y, inner, card.height), colour::BACKDROP);
                body.fill(Rect::new(x, y, 3, card.height), stripe);
                let mut cy = y + GAP;
                for line in font::lines_med(&card.title, card_text_w) {
                    body.text_left_med(Rect::new(x + 6, cy, card_text_w, LINE), line, colour::TEXT);
                    cy += LINE;
                }
                for line in font::lines_med(&card.summary, card_text_w) {
                    body.text_left_med(Rect::new(x + 6, cy, card_text_w, LINE), line, colour::DIM);
                    cy += LINE;
                }
                for line in font::lines_med(&card.meta, card_text_w) {
                    body.text_left_med(Rect::new(x + 6, cy, card_text_w, LINE), line, colour::DIM);
                    cy += LINE;
                }
                if let Some(advisory) = &card.advisory {
                    for line in font::lines_med(advisory, card_text_w) {
                        body.text_left_med(
                            Rect::new(x + 6, cy, card_text_w, LINE),
                            line,
                            colour::ACCENT,
                        );
                        cy += LINE;
                    }
                }
                let btn_r = if layout == CardLayout::Inline {
                    Rect::new(
                        x + inner - card_btn_w - 5,
                        y + card.btn_y_off,
                        card_btn_w,
                        BUTTON,
                    )
                } else {
                    Rect::new(x + 6, y + card.btn_y_off, card_btn_w, BUTTON)
                };
                let (btn_label, btn_enabled, btn_tone) = match card.status {
                    CatalogInstallStatus::Available => ("Download", true, ButtonTone::Primary),
                    CatalogInstallStatus::UpdateAvailable => ("Update", true, ButtonTone::Primary),
                    CatalogInstallStatus::InstalledDisabled
                    | CatalogInstallStatus::InstalledActive => {
                        ("Installed", false, ButtonTone::Standard)
                    }
                };
                c.scroll_button(
                    &mut body,
                    btn_r,
                    Action::CatalogDownload(i),
                    btn_label,
                    btn_enabled,
                    btn_tone,
                );
                y += card.height + GAP;
            }
        }

        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        if metrics.overflows() {
            widget::scrollbar(
                &mut d,
                Rect::new(viewport.right() - 7, start + 2, 6, (viewport.h - 4).max(1)),
                scroll,
                viewport.h,
                metrics.content_h,
            );
        }

        // Footer: [Installed] and [Close] unless hidden for mobile soft keyboard.
        if !self.hide_footer {
            let foot_w = ((inner - GAP) / 2).clamp(1, 186);
            let foot_inst = Rect::new(x, footer, foot_w, BUTTON);
            let foot_close = Rect::new(x + inner - foot_w, footer, foot_w, BUTTON);
            if compact {
                c.sticky_button(
                    &mut d,
                    foot_inst,
                    Action::Tab(Tab::Installed),
                    "Installed",
                    true,
                    ButtonTone::Quiet,
                );
            } else {
                c.sticky_hit_button(
                    &mut d,
                    foot_inst,
                    Action::Tab(Tab::Installed),
                    "Installed",
                    true,
                    ButtonTone::Quiet,
                );
            }
            c.sticky_button(
                &mut d,
                foot_close,
                Action::Cancel,
                "Close",
                true,
                ButtonTone::Quiet,
            );
        }

        (d, c.targets, metrics, scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inset() -> SafeArea {
        SafeArea {
            left: 12,
            right: 12,
            top: 21,
            bottom: 32,
        }
    }

    fn sample_items<'a>(tags: &'a [String]) -> Vec<CatalogItem<'a>> {
        vec![
            CatalogItem {
                name: "Field Command",
                version: "1.0.0",
                author: "Glasnost Project",
                summary: "Rebalances opening eco and armor speed.",
                tags,
                target: "Free Pack",
                target_advisory: Some("Catalog targets Free Pack"),
                bytes: 24_576,
                status: CatalogInstallStatus::Available,
            },
            CatalogItem {
                name: "Frost and Ember",
                version: "1.1.0",
                author: "Glasnost Project",
                summary: "Adds winter and volcanic skirmish visuals.",
                tags,
                target: "Free Pack",
                target_advisory: None,
                bytes: 40_960,
                status: CatalogInstallStatus::UpdateAvailable,
            },
            CatalogItem {
                name: "Comic Boom",
                version: "1.0.0",
                author: "Glasnost Project",
                summary: "Adds a BOOM! effect when vehicles explode.",
                tags,
                target: "Any",
                target_advisory: None,
                bytes: 12_288,
                status: CatalogInstallStatus::InstalledActive,
            },
        ]
    }

    fn view_with<'a>(state: CatalogFeedState<'a>) -> CatalogView<'a> {
        CatalogView {
            feed_name: "Official Free Pack Mods",
            feed_url: "https://egeozcan.github.io/glasnost/mods/catalog.json",
            feed_index: 0,
            feed_count: 2,
            can_remove_feed: false,
            adding_feed: false,
            feed_input: "",
            feed_input_focused: false,
            feed_input_error: None,
            search: "",
            search_focused: false,
            compatible_only: true,
            total_count: 10,
            state,
            installed_count: 1,
            capacity: 32,
            notice: None,
            busy: false,
            hide_footer: false,
        }
    }

    #[test]
    fn catalog_ready_loading_and_error_states_render_across_desktop_phone_and_compact() {
        let tags = vec!["balance".to_owned(), "skirmish".to_owned()];
        for size in [(960, 600), (320, 480), (264, 195)] {
            // Ready state with cards, notice, and pre-download advisory.
            let mut v = view_with(CatalogFeedState::Ready(sample_items(&tags)));
            v.notice = Some("Session-only: changes are not saved to local storage.");
            let (draw, targets, metrics, _) =
                v.view(size, inset(), None, 0, Some(Action::CatalogDownload(0)));
            let text = draw.texts().concat();
            assert!(text.contains("MOD MANAGER"), "{size:?} {text}");
            assert!(text.contains("Official Free Pack Mods"), "{size:?} {text}");
            assert!(text.contains("Field Command  v1.0.0"), "{size:?} {text}");
            assert!(
                text.contains("Catalog targets Free Pack"),
                "{size:?} {text}"
            );
            assert!(!text.contains("manifest allows any"), "{size:?} {text}");
            assert!(
                text.contains("Session-only: changes are not saved to local storage."),
                "{size:?} {text}"
            );
            assert!(!text.contains("Change failed"), "{size:?} {text}");
            let dl0 = targets
                .rect_of(&MenuHit::Manage(Action::CatalogDownload(0)))
                .unwrap();
            assert_eq!(dl0.h, BUTTON);
            assert_eq!(dl0.intersect(&metrics.viewport), dl0);
            assert!(
                targets
                    .rect_of(&MenuHit::Manage(Action::CatalogDownload(2)))
                    .is_none(),
                "InstalledActive entry should stay disabled"
            );

            // Every focus stop must be unique so Tab never loops.
            let mut seen = Vec::new();
            for stop in &targets.stops {
                assert!(
                    !seen.contains(&stop.main),
                    "duplicate stop {:?} at {size:?}",
                    stop.main
                );
                seen.push(stop.main);
            }

            // Loading state.
            let loading = view_with(CatalogFeedState::Loading);
            let (draw_l, _, _, _) = loading.view(size, inset(), None, 0, None);
            assert!(draw_l.texts().concat().contains("Loading catalog feed..."));

            // Error state with reachable Retry.
            let err = view_with(CatalogFeedState::Error(
                "Could not reach feed (check CORS headers or HTTPS).",
            ));
            let (draw_e, targets_e, metrics_e, _) =
                err.view(size, inset(), None, 0, Some(Action::CatalogRetry));
            let err_text = draw_e.texts().concat();
            assert!(
                err_text.contains("Could not load catalog feed."),
                "{err_text}"
            );
            assert!(err_text.contains("Retry"), "{err_text}");
            let retry = targets_e
                .rect_of(&MenuHit::Manage(Action::CatalogRetry))
                .unwrap();
            assert_eq!(retry.h, BUTTON);
            assert_eq!(retry.intersect(&metrics_e.viewport), retry);
            assert_eq!(
                targets_e.hit(retry.centre()),
                Some(MenuHit::Manage(Action::CatalogRetry))
            );
        }
    }

    #[test]
    fn busy_catalog_keeps_installed_tab_and_cancel_enabled_and_hide_footer_reclaims_landscape_height()
     {
        // Busy loading state keeps Installed tab and Close enabled across desktop and compact layouts.
        for size in [(960, 600), (264, 195)] {
            let mut v = view_with(CatalogFeedState::Loading);
            v.busy = true;
            let (_, targets, _, _) = v.view(size, inset(), None, 0, None);
            assert!(
                targets
                    .rect_of(&MenuHit::Manage(Action::Tab(Tab::Installed)))
                    .is_some(),
                "Installed tab must remain enabled while busy at {size:?}"
            );
            assert!(
                targets.rect_of(&MenuHit::Manage(Action::Cancel)).is_some(),
                "Cancel must remain enabled while busy at {size:?}"
            );
            assert!(
                targets
                    .rect_of(&MenuHit::Manage(Action::CatalogRefresh))
                    .is_none(),
                "CatalogRefresh must stay disabled while busy at {size:?}"
            );
        }

        // Constrained landscape viewport with soft keyboard inset + hide_footer keeps >= BUTTON viewport height.
        let mut v = view_with(CatalogFeedState::Ready(Vec::new()));
        v.adding_feed = true;
        v.hide_footer = true;
        let kb_safe = SafeArea {
            left: 0,
            right: 0,
            top: 0,
            bottom: 264,
        };
        for field in [Action::CatalogSearchField, Action::CatalogFeedUrlField] {
            let (_, targets, metrics, _) = v.view((640, 360), kb_safe, None, 0, Some(field));
            assert!(
                metrics.viewport.h >= BUTTON,
                "viewport {:?} too short for {field:?}",
                metrics.viewport
            );
            let rect = targets
                .rect_of(&MenuHit::Manage(field))
                .unwrap_or_else(|| panic!("missing {field:?} under landscape keyboard"));
            assert_eq!(rect.intersect(&metrics.viewport), rect);
            assert!(
                targets.rect_of(&MenuHit::Manage(Action::Cancel)).is_none(),
                "footer must be hidden while hide_footer is true"
            );
        }
    }

    #[test]
    fn add_feed_form_and_search_controls_reveal_cleanly() {
        let mut v = view_with(CatalogFeedState::Ready(Vec::new()));
        v.adding_feed = true;
        v.feed_input = "https://mods.example.org/catalog.json";
        v.feed_input_focused = true;
        v.feed_input_error = Some("Feed URL must use HTTPS.");
        v.search = "frost";
        v.search_focused = false;
        v.can_remove_feed = true;

        for size in [(960, 600), (320, 480), (264, 195)] {
            for action in [
                Action::CatalogNextFeed,
                Action::CatalogRemoveFeed,
                Action::CatalogFeedUrlField,
                Action::CatalogAddFeed,
                Action::CatalogToggleAddFeed,
                Action::CatalogSearchField,
                Action::CatalogClearSearch,
                Action::CatalogCompatibleOnly,
            ] {
                let (draw, targets, metrics, _) = v.view(size, inset(), None, 0, Some(action));
                let text = draw.texts().concat();
                assert!(text.contains("Feed URL must use HTTPS."), "{size:?} {text}");
                assert!(
                    text.contains("No catalog mods match the current filter."),
                    "{size:?} {text}"
                );
                let rect = targets
                    .rect_of(&MenuHit::Manage(action))
                    .unwrap_or_else(|| panic!("missing {action:?} at {size:?}"));
                assert_eq!(rect.h, BUTTON);
                assert!(rect.w >= BUTTON, "{size:?} {action:?} {rect:?}");
                assert_eq!(rect.intersect(&metrics.viewport), rect);
                assert_eq!(targets.hit(rect.centre()), Some(MenuHit::Manage(action)));
            }
        }
    }
}
