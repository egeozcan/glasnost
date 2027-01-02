//! The multiplayer screen (our own layout). Browser rooms need only a
//! name. Relay rooms also have an address and a room code. The client
//! (`glasnost-app`) owns the connections and reports their status.

pub mod share;

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{self, Point, Rect, SafeArea};
use crate::widget::{self, ScrollMetrics, Targets};

/// A text field of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetField {
    /// The name the room shows.
    Name,
    /// The relay's address.
    Relay,
    /// The code of the room to join.
    Code,
}

/// A target of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetHit {
    /// Pick a multiplayer save to host in a fresh room.
    OpenSave,
    /// Focus a field.
    Field(NetField),
    /// Create a room on the relay.
    Host,
    /// Join the room of the code.
    Join,
    /// Run the room on this page and invite guests over WebRTC.
    HostBrowser,
    /// Enter another browser's room using an invitation.
    JoinBrowser,
    /// Rejoin the network game this client was in (M9 N5).
    Reconnect,
    /// Edit local match options before sharing the active packages.
    ModOptions,
    /// Host with the selected ZIP and optionally the last accepted map.
    Share {
        /// Include the generated layout.
        layout: bool,
    },
    /// Use the original local-rules-only room.
    Private,
    /// Accept the displayed offer for this room only.
    Accept,
    /// Back to the main menu or cancel a sharing decision.
    Back,
}

/// The longest name typed, in characters (the relay keeps 24).
// nocite: our own netcode (the relay's name limit)
pub const NAME_CHARS: usize = 24;
/// The longest relay address typed, in characters.
// nocite: our own layout
pub const RELAY_CHARS: usize = 200;
/// The longest room code typed, in characters (8 letters and some dashes).
// nocite: our own netcode (an 8-letter code with separators)
pub const CODE_CHARS: usize = 12;

/// The screen's fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetForm {
    /// A specific saved match has been chosen. Only hosting applies.
    pub host_saved: bool,
    /// The platform can host and join browser rooms.
    pub browser_rooms: bool,
    /// The person's name.
    pub name: String,
    /// The relay's address.
    pub relay: String,
    /// The room code typed.
    pub code: String,
    /// The field typing goes to.
    pub focus: Option<NetField>,
    /// The room code of a network game this client can rejoin, shown with
    /// a **Reconnect** button (M9 N5).
    pub rejoin: Option<String>,
    /// The client's build id, shown at the foot of the screen so players
    /// can compare builds (M9 N8b); empty shows nothing.
    pub build: String,
}

impl NetForm {
    /// The fields at their start: a plain name, `relay`, no code.
    pub fn new(relay: &str) -> Self {
        Self {
            browser_rooms: false,
            host_saved: false,
            name: "Player".into(),
            relay: relay.into(),
            code: String::new(),
            focus: None,
            rejoin: None,
            build: String::new(),
        }
    }

    fn field(&mut self, f: NetField) -> (&mut String, usize) {
        match f {
            NetField::Name => (&mut self.name, NAME_CHARS),
            NetField::Relay => (&mut self.relay, RELAY_CHARS),
            NetField::Code => (&mut self.code, CODE_CHARS),
        }
    }

    /// Typed text goes into the focused field: printable characters only,
    /// up to the field's length.
    pub fn type_text(&mut self, text: &str) {
        let Some(f) = self.focus else {
            return;
        };
        let (s, max) = self.field(f);
        for c in text.chars().filter(|c| !c.is_control()) {
            if s.chars().count() < max {
                s.push(c);
            }
        }
    }

    /// Backspace in the focused field.
    pub fn backspace(&mut self) {
        if let Some(f) = self.focus {
            self.field(f).0.pop();
        }
    }

    /// The browser path needs only a name. Keep the two actions together
    /// above the separate relay address and room code.
    fn browser_row(
        &self,
        d: &mut DrawList,
        t: &mut Targets<NetHit>,
        area: Rect,
        viewport: Rect,
        hover: Option<Point>,
        busy: bool,
    ) {
        let enabled = !busy && !self.name.trim().is_empty();
        let width = if self.host_saved {
            area.w
        } else {
            (area.w - 10) / 2
        };
        d.text_left(
            Rect::new(area.x, area.y, area.w, 14),
            "Direct play with WebRTC",
            colour::ACCENT,
        );
        for (x, label, hit) in [
            (area.x, "Host in browser", NetHit::HostBrowser),
            (area.x + width + 10, "Join by invite", NetHit::JoinBrowser),
        ] {
            if self.host_saved && hit == NetHit::JoinBrowser {
                continue;
            }
            let r = Rect::new(x, area.y + 18, width, area.h - 36);
            let hot = hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
            let scale = if r.h >= 44 && width >= 2 * font::text_width("Host in browser") + 12 {
                2
            } else {
                1
            };
            widget::button_primary(d, r, label, hot, enabled, scale);
            if enabled {
                t.push_scrolled(r, viewport, hit);
            }
        }
        d.fill(
            Rect::new(area.x, area.bottom() - 9, area.w, 1),
            colour::EDGE,
        );
    }

    /// Draws the screen and lays out its targets. `status` is a line about
    /// the connection (`bad` for a refusal or a failure); while `busy`
    /// (connecting), the buttons wait.
    pub fn view(
        &self,
        size: (i32, i32),
        status: &str,
        bad: bool,
        busy: bool,
        hover: Option<Point>,
    ) -> (DrawList, Targets<NetHit>) {
        let (d, t, _) = self.view_scrolled(size, status, bad, busy, hover, 0);
        (d, t)
    }

    /// Draws the screen with vertical `scroll` (used on compact viewports),
    /// returning scroll bounds alongside the draw list and targets.
    pub fn view_scrolled(
        &self,
        size: (i32, i32),
        status: &str,
        bad: bool,
        busy: bool,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<NetHit>, ScrollMetrics) {
        self.view_safe(size, SafeArea::ZERO, status, bad, busy, hover, scroll)
    }

    /// Draws the screen with vertical `scroll` and device `safe` insets (also
    /// accounting for any active on-screen keyboard bottom inset).
    #[allow(clippy::too_many_arguments)]
    pub fn view_safe(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        status: &str,
        bad: bool,
        busy: bool,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<NetHit>, ScrollMetrics) {
        self.view_mobile(size, safe, status, bad, busy, hover, scroll, false)
    }

    /// [`Self::view_safe`] with `hide_footer` to reclaim vertical space on
    /// compact screens while the touch keyboard toolbar (`Done`) is active.
    #[allow(clippy::too_many_arguments)]
    pub fn view_mobile(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        status: &str,
        bad: bool,
        busy: bool,
        hover: Option<Point>,
        scroll: i32,
        hide_footer: bool,
    ) -> (DrawList, Targets<NetHit>, ScrollMetrics) {
        // A shared rules error includes both the layer and the cause.
        // Four lines fit below the buttons without moving any targets.
        // nocite: our own layout (a row more for the reconnect button).
        let lines = font::lines_small(status, 440);
        let browser_h = if self.browser_rooms { 60 } else { 0 };
        let tall = if self.rejoin.is_some() { 274 } else { 244 }
            + browser_h
            + lines.len().saturating_sub(4) as i32 * 13;
        if geom::is_compact(size) || tall > size.1 {
            return self.view_compact(
                size,
                safe.clamp_to(size),
                status,
                bad,
                busy,
                hover,
                scroll,
                hide_footer,
            );
        }
        let mut d = DrawList::new();
        let mut t = Targets::new();
        let (w, h) = size;
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Rect::new(
            (w - 460).max(0) / 2,
            (h - tall).max(0) / 2,
            460.min(w),
            tall.min(h),
        );
        widget::panel(&mut d, outer, Some(self.title()));
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
        let x0 = outer.x + 10;
        let mut y = outer.y + 28;
        for (f, label, value) in [
            (NetField::Name, "Your name", &self.name),
            (NetField::Relay, "Relay address", &self.relay),
            (NetField::Code, "Room code", &self.code),
        ] {
            if self.host_saved && f == NetField::Code {
                continue;
            }
            let r = Rect::new(x0, y, 440, 18);
            let b = widget::text_field(&mut d, r, label, value, self.focus == Some(f), hot(r));
            t.push(b, NetHit::Field(f));
            y += 26;
            if f == NetField::Name && self.browser_rooms {
                self.browser_row(
                    &mut d,
                    &mut t,
                    Rect::new(x0, y, 440, browser_h),
                    outer,
                    hover,
                    busy,
                );
                y += browser_h;
            }
        }
        d.text_left(Rect::new(x0, y, 440, 12), self.relay_hint(), colour::DIM);
        y += 22;
        let named = !self.name.trim().is_empty() && !self.relay.trim().is_empty();
        let host = Rect::new(x0, y, 140, 22);
        let join = Rect::new(x0 + 150, y, 140, 22);
        let back = Rect::new(outer.right() - 110, y, 100, 22);
        let can_host = named && !busy;
        let can_join = !self.host_saved && can_host && !self.code.trim().is_empty();
        let (host_label, join_label) = self.relay_labels();
        widget::button(&mut d, host, host_label, hot(host), can_host);
        if !self.host_saved {
            widget::button(&mut d, join, join_label, hot(join), can_join);
        }
        widget::button(&mut d, back, "Back", hot(back), true);
        if can_host {
            t.push(host, NetHit::Host);
        }
        if can_join {
            t.push(join, NetHit::Join);
        }
        t.push(back, NetHit::Back);
        if !self.host_saved {
            let r = Rect::new(x0 + 300, y + 30, 140, 22);
            widget::button(&mut d, r, "Host from save", hot(r), !busy);
            if !busy {
                t.push(r, NetHit::OpenSave);
            }
        }
        if let Some(code) = &self.rejoin {
            y += 30;
            let r = Rect::new(x0, y, 290, 22);
            // design: net (#516): Reconnect goes to the relay kept with the game, not the field's
            let can = !busy;
            widget::button(&mut d, r, &format!("Reconnect to game {code}"), hot(r), can);
            if can {
                t.push(r, NetHit::Reconnect);
            }
        }
        let status_ink = if bad { colour::BAD } else { colour::TEXT };
        let top = outer.bottom() - 13 * (lines.len() as i32 + 1);
        for (i, line) in lines.into_iter().enumerate() {
            d.text_left(
                Rect::new(x0, top + i as i32 * 13, 440, 13),
                line,
                status_ink,
            );
        }
        if !self.build.is_empty() {
            d.text_left(
                Rect::new(x0, outer.bottom() - 13, 440, 12),
                &format!("Build {}", self.build),
                colour::DIM,
            );
        }
        (d, t, ScrollMetrics::default())
    }

    fn title(&self) -> &'static str {
        if self.host_saved {
            "HOST SAVED GAME"
        } else {
            "MULTIPLAYER"
        }
    }

    fn relay_hint(&self) -> &'static str {
        if self.host_saved {
            return "Create a new room and invite players to claim their seats.";
        }
        if self.browser_rooms {
            "Use this code field only for rooms on a relay."
        } else {
            "Host a room and give its code to the others, or type a code and join."
        }
    }

    fn relay_labels(&self) -> (&'static str, &'static str) {
        if self.browser_rooms {
            ("Host on relay", "Join on relay")
        } else {
            ("Host a room", "Join")
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn view_compact(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        status: &str,
        bad: bool,
        busy: bool,
        hover: Option<Point>,
        scroll: i32,
        hide_footer: bool,
    ) -> (DrawList, Targets<NetHit>, ScrollMetrics) {
        let (w, h) = size;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Rect::new(0, 0, w, h);
        let header_bottom = widget::panel_safe(&mut d, outer, safe, Some(self.title()), 2);
        let footer_h = if hide_footer {
            safe.bottom
        } else {
            54 + safe.bottom
        };
        let vp_x = 1 + safe.left;
        let vp_w = (w - 2 - safe.left - safe.right).max(120);
        let viewport = Rect::new(
            vp_x,
            header_bottom,
            vp_w,
            (h - header_bottom - footer_h).max(40),
        );
        let bar_w = 6;
        let pad = 12;
        let inner_w = (viewport.w - pad * 2 - bar_w).max(120);
        let x0 = viewport.x + pad;
        let hot_in = |r: Rect| hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));

        let hint_lines = font::wrap(self.relay_hint(), inner_w);
        let status_lines = font::lines_small(status, inner_w);
        let status_h = if status_lines.is_empty() {
            0
        } else {
            status_lines.len() as i32 * 13 + 8
        };
        let field_h = 58;
        let field_gap = 10;
        let btn_h = 44;
        let browser_h = if self.browser_rooms { btn_h + 36 } else { 0 };
        let mut content_h = 10
            + if self.host_saved { 2 } else { 3 } * (field_h + field_gap)
            + (hint_lines.len() as i32) * 13
            + 12
            + btn_h
            + 12
            + browser_h;
        if !self.host_saved {
            content_h += btn_h + 10;
        }
        if self.rejoin.is_some() {
            content_h += btn_h + 10;
        }
        content_h += status_h;
        if !self.build.is_empty() {
            content_h += 18;
        }
        let metrics = ScrollMetrics {
            viewport,
            content_h,
        };
        let scroll = metrics.clamp(scroll);

        let mut body = DrawList::new();
        // An unsuccessful join returns here at scroll offset zero. Put the
        // diagnostic before the fields so its first line is already visible.
        let start = viewport.y + 10 - scroll;
        let mut y = start + if bad { status_h } else { 0 };
        for (f, label, value) in [
            (NetField::Name, "Your name", &self.name),
            (NetField::Relay, "Relay address", &self.relay),
            (NetField::Code, "Room code", &self.code),
        ] {
            if self.host_saved && f == NetField::Code {
                continue;
            }
            let r = Rect::new(x0, y, inner_w, field_h);
            let b = widget::text_field_stacked(
                &mut body,
                r,
                label,
                value,
                self.focus == Some(f),
                hot_in(r),
                1,
            );
            t.push_scrolled(b, viewport, NetHit::Field(f));
            y += field_h + field_gap;
            if f == NetField::Name && self.browser_rooms {
                self.browser_row(
                    &mut body,
                    &mut t,
                    Rect::new(x0, y, inner_w, browser_h),
                    viewport,
                    hover,
                    busy,
                );
                y += browser_h;
            }
        }
        for line in &hint_lines {
            body.text_left(Rect::new(x0, y, inner_w, 12), line, colour::DIM);
            y += 13;
        }
        y += 8;
        let named = !self.name.trim().is_empty() && !self.relay.trim().is_empty();
        let can_host = named && !busy;
        let can_join = !self.host_saved && can_host && !self.code.trim().is_empty();
        let half = (inner_w - 10) / 2;
        let host = Rect::new(x0, y, if self.host_saved { inner_w } else { half }, btn_h);
        let join = Rect::new(x0 + half + 10, y, inner_w - half - 10, btn_h);
        let (host_label, join_label) = self.relay_labels();
        let host_scale = if half >= 2 * font::text_width("Host in browser") + 12
            || (!self.browser_rooms && half >= 140)
        {
            2
        } else {
            1
        };
        widget::button_primary(
            &mut body,
            host,
            host_label,
            hot_in(host),
            can_host,
            host_scale,
        );
        if !self.host_saved {
            widget::button_scaled(
                &mut body,
                join,
                join_label,
                hot_in(join),
                can_join,
                host_scale,
            );
        }
        if can_host {
            t.push_scrolled(host, viewport, NetHit::Host);
        }
        if can_join {
            t.push_scrolled(join, viewport, NetHit::Join);
        }
        y += btn_h + 10;
        if !self.host_saved {
            let r = Rect::new(x0, y, inner_w, btn_h);
            widget::button_scaled(&mut body, r, "Host from save", hot_in(r), !busy, 1);
            if !busy {
                t.push_scrolled(r, viewport, NetHit::OpenSave);
            }
            y += btn_h + 10;
        }
        if let Some(code) = &self.rejoin {
            let r = Rect::new(x0, y, inner_w, btn_h);
            let can = !busy;
            widget::button_primary(
                &mut body,
                r,
                &format!("Reconnect to game {code}"),
                hot_in(r),
                can,
                1,
            );
            if can {
                t.push_scrolled(r, viewport, NetHit::Reconnect);
            }
            y += btn_h + 10;
        }
        let status_ink = if bad { colour::BAD } else { colour::TEXT };
        let status_y = if bad { start } else { y };
        for (i, line) in status_lines.into_iter().enumerate() {
            body.text_left(
                Rect::new(x0, status_y + i as i32 * 13, inner_w, 12),
                line,
                status_ink,
            );
        }
        if !bad {
            y += status_h;
        }
        if !self.build.is_empty() {
            body.text_left(
                Rect::new(x0, y, inner_w, 14),
                &format!("Build {}", self.build),
                colour::DIM,
            );
        }
        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        widget::scrollbar(
            &mut d,
            Rect::new(
                viewport.right() - bar_w,
                viewport.y + 2,
                bar_w,
                (viewport.h - 4).max(0),
            ),
            scroll,
            viewport.h,
            content_h,
        );

        if !hide_footer {
            let footer = Rect::new(
                1,
                viewport.bottom(),
                (w - 2).max(0),
                (h - viewport.bottom() - 1).max(0),
            );
            d.fill(footer, colour::PANEL);
            d.fill(Rect::new(footer.x, footer.y, footer.w, 1), colour::EDGE);
            let back = Rect::new(x0, footer.y + 6, inner_w + bar_w, 42);
            widget::button_quiet(&mut d, back, "Back", hot(back), true);
            t.push(back, NetHit::Back);
        }

        (d, t, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_rooms_only_need_a_name_and_a_browser_transport() {
        let mut f = NetForm::new("");
        for size in [(800, 600), (360, 700)] {
            let (_, t) = f.view(size, "", false, false, None);
            assert!(t.rect_of(&NetHit::HostBrowser).is_none());
            f.browser_rooms = true;
            let (_, t) = f.view(size, "", false, false, None);
            for hit in [NetHit::HostBrowser, NetHit::JoinBrowser] {
                let button = t.rect_of(&hit).unwrap();
                assert_eq!(t.hit(button.centre()), Some(hit));
                assert!(button.x >= 0 && button.right() <= size.0);
                assert!(t.rect_of(&NetHit::Host).is_none());
                assert!(
                    f.view(size, "", false, true, None)
                        .1
                        .rect_of(&hit)
                        .is_none()
                );
                f.name.clear();
                assert!(
                    f.view(size, "", false, false, None)
                        .1
                        .rect_of(&hit)
                        .is_none()
                );
                f.name = "Player".into();
            }
            f.browser_rooms = false;
        }
    }

    #[test]
    fn fields_take_typing_and_buttons_need_their_values() {
        let mut f = NetForm::new("ws://127.0.0.1:8787/");
        let (_, t) = f.view((800, 600), "", false, false, None);
        assert!(t.rect_of(&NetHit::Host).is_some());
        assert!(t.rect_of(&NetHit::Join).is_none(), "no code yet");
        f.focus = Some(NetField::Code);
        f.type_text("ab2c-d3ef\u{8}");
        assert_eq!(f.code, "ab2c-d3ef");
        f.backspace();
        assert_eq!(f.code, "ab2c-d3e");
        f.type_text("FGHIJK");
        assert_eq!(f.code.chars().count(), CODE_CHARS);
        let (_, t) = f.view((800, 600), "", false, false, None);
        let j = t.rect_of(&NetHit::Join).expect("join with a code");
        assert_eq!(t.hit(j.centre()), Some(NetHit::Join));
        let name = t.rect_of(&NetHit::Field(NetField::Name)).unwrap();
        assert_eq!(t.hit(name.centre()), Some(NetHit::Field(NetField::Name)));
        // Busy: no button but Back.
        let (_, t) = f.view((800, 600), "Connecting", false, true, None);
        assert!(t.rect_of(&NetHit::Host).is_none());
        assert!(t.rect_of(&NetHit::Back).is_some());
    }

    #[test]
    fn the_build_is_shown_at_the_foot() {
        let mut f = NetForm::new("ws://127.0.0.1:8787/");
        let (d, _) = f.view((800, 600), "", false, false, None);
        assert!(!d.texts().iter().any(|s| s.starts_with("Build ")));
        f.build = "glasnost 0.0.0 (abc123def)".into();
        let (d, _) = f.view((800, 600), "", false, false, None);
        assert!(
            d.texts()
                .iter()
                .any(|s| s.contains("Build glasnost 0.0.0 (abc123def)"))
        );
    }

    #[test]
    fn a_game_to_rejoin_shows_a_reconnect_button() {
        let mut f = NetForm::new("ws://127.0.0.1:8787/");
        let (_, t) = f.view((800, 600), "", false, false, None);
        assert!(t.rect_of(&NetHit::Reconnect).is_none());
        f.rejoin = Some("ABCD2345".into());
        let (d, t) = f.view((800, 600), "", false, false, None);
        let r = t.rect_of(&NetHit::Reconnect).expect("a reconnect button");
        assert_eq!(t.hit(r.centre()), Some(NetHit::Reconnect));
        assert!(
            d.texts()
                .iter()
                .any(|s| s.contains("Reconnect to game ABCD2345"))
        );
        let (_, t) = f.view((800, 600), "", false, true, None);
        assert!(t.rect_of(&NetHit::Reconnect).is_none(), "not while busy");
    }

    /// #516: Reconnect goes to the relay the game was played on, kept with
    /// the game, so an empty relay field does not take the button away.
    #[test]
    fn reconnect_needs_no_relay_in_the_field() {
        let mut f = NetForm::new("");
        f.rejoin = Some("ABCD2345".into());
        let (_, t) = f.view((800, 600), "", false, false, None);
        assert!(t.rect_of(&NetHit::Reconnect).is_some());
    }

    #[test]
    fn compact_multiplayer_keeps_all_fields_and_buttons_in_bounds() {
        let mut f = NetForm::new("wss://relay.example/");
        f.code = "ABCD2345".into();
        f.rejoin = Some("EFGH6789".into());
        for size in [(360, 700), (393, 733), (852, 333)] {
            let (_, t, m) = f.view_scrolled(size, "Connected", false, false, None, 0);
            for (r, _) in &t.list {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                    "{size:?} {r:?}"
                );
            }
            assert!(t.rect_of(&NetHit::Back).is_some());
            assert!(t.rect_of(&NetHit::Field(NetField::Name)).is_some());
            if m.max_scroll() > 0 {
                let (_, t2, _) =
                    f.view_scrolled(size, "Connected", false, false, None, m.max_scroll());
                assert!(t2.rect_of(&NetHit::Reconnect).is_some());
            } else {
                assert!(t.rect_of(&NetHit::Reconnect).is_some());
            }
        }
    }
}
