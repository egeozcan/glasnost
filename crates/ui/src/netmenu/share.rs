//! Explicit consent for sharing or accepting content, in the same keyboard,
//! pointer and touch target system as the multiplayer form.
use super::{
    DrawList, NetHit, Point, Rect, SafeArea, ScrollMetrics, Targets, colour, font, widget,
};
use crate::mods::{file_size, script_range};

/// Only the actions for the current stage are available.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Host decision.
    Host,
    /// Guest decision.
    Offer,
    /// Percentage received on this connection.
    Receiving(u8),
    /// ZIP validation and room preparation.
    Preparing,
}

/// A manifest and the Lua capabilities a guest should expect.
pub struct ShareMod {
    /// Complete display name, in the host's load order.
    pub name: String,
    /// Size of this ZIP in bytes.
    pub zip: u32,
    /// Number of gameplay programs.
    pub gameplay: u8,
    /// Includes an opponent.
    pub ai: bool,
    /// Includes map generator programs.
    pub generators: bool,
}

/// Public data about a multiplayer game being shared.
pub struct SavedGame {
    /// Display name of the recorded map.
    pub map: String,
    /// Last completed simulation tick.
    pub tick: u32,
    /// Size of the save without mods or generated map.
    pub bytes: u32,
    /// The original game depended on matching local overrides.
    pub local_rules: bool,
    /// Run the shared scripts as in the original match.
    pub scripts: bool,
}

/// Everything disclosed before a transfer. ZIP and generated layout sizes are
/// separate because a host may choose to leave out the last generated layout.
pub struct Dialog {
    /// A verified game from disk, including the public player names and orders.
    pub saved: Option<SavedGame>,
    /// Only the enabled packages.
    pub mods: Vec<ShareMod>,
    /// Optional accepted map size in bytes.
    pub layout: u32,
    /// Current step.
    pub stage: Stage,
}

impl Dialog {
    fn actions(&self) -> Vec<(NetHit, &'static str)> {
        let mut actions = Vec::new();
        match self.stage {
            Stage::Host if self.saved.is_some() => {
                actions.push((
                    NetHit::Share {
                        layout: self.layout > 0,
                    },
                    "Share and host",
                ));
            }
            Stage::Host => {
                if !self.mods.is_empty() {
                    actions.push((
                        NetHit::Share { layout: false },
                        if self.mods.len() > 1 {
                            if self.layout > 0 {
                                "Share ZIPs only"
                            } else {
                                "Share mods and host"
                            }
                        } else if self.layout > 0 {
                            "Share ZIP only"
                        } else {
                            "Share mod and host"
                        },
                    ));
                }
                if self.layout > 0 {
                    actions.push((
                        NetHit::Share { layout: true },
                        if self.mods.len() > 1 {
                            "Share ZIPs and map"
                        } else if !self.mods.is_empty() {
                            "Share ZIP and map"
                        } else {
                            "Share map and host"
                        },
                    ));
                }
                actions.push((NetHit::Private, "Host without sharing"));
            }
            Stage::Offer => actions.push((NetHit::Accept, "Download and join")),
            _ => {}
        }
        actions.push((
            NetHit::Back,
            if self.stage == Stage::Offer {
                "Decline"
            } else {
                "Cancel"
            },
        ));
        actions
    }

    /// Show only the current decision. A short viewport scrolls the complete
    /// panel so a long name or the extra host choice cannot hide a button.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<NetHit>, ScrollMetrics) {
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, size.0, size.1), colour::BACKDROP);
        let width = (size.0 - safe.left - safe.right).clamp(1, 484);
        let inner = (width - 36).max(1);
        let actions = self.actions();
        let (heading, copy) = match self.stage {
            Stage::Host if self.saved.is_some() => (
                "HOST A SAVED GAME",
                "Guests receive all players' names, orders, the saved state and each listed ZIP in full. Share only files you can distribute. This opens a new room.",
            ),
            Stage::Offer if self.saved.is_some() => (
                "JOIN A SAVED GAME",
                "Only accept files from a host you trust. Your game checks the save and uses these files for this room only. It can send them to others in the room.",
            ),
            Stage::Host if !self.mods.is_empty() => (
                "HOST A MODDED ROOM",
                "Share only files you can distribute. Guests receive every listed ZIP in full, including extra files. Without sharing, everyone needs matching local rules and only installed maps are available.",
            ),
            Stage::Host => (
                "SHARE A MAP",
                "Share the last layout you accepted in Skirmish. The generator stays on this device. Without sharing, the room uses installed maps.",
            ),
            Stage::Offer => (
                "JOIN A SHARED ROOM",
                "Only accept files from a host you trust. Your game uses them for this room and can send them to other players here. Your local selection stays unchanged.",
            ),
            Stage::Receiving(_) => (
                "DOWNLOADING",
                "Getting the room files. You can cancel without changing your local selection.",
            ),
            Stage::Preparing => (
                "PREPARING ROOM",
                "Checking the shared files against your game.",
            ),
        };
        let lines = font::lines_med(copy, inner);
        let progress = matches!(self.stage, Stage::Receiving(_) | Stage::Preparing);
        let mut details = Vec::new();
        let mut total = self.layout;
        let mut next = 1;
        if !progress {
            if let Some(s) = &self.saved {
                details.push((format!("{}   /   Tick {}", s.map, s.tick), colour::TEXT));
                details.push((format!("Save   {}", file_size(s.bytes)), colour::ACCENT));
                total += s.bytes;
                if s.local_rules {
                    details.push((
                        "Also needs matching local --rules files.".into(),
                        colour::ACCENT,
                    ));
                }
                if !s.scripts && self.mods.iter().any(|m| m.ai || m.gameplay != 0) {
                    details.push((
                        "Package AI and gameplay scripts stay off in this match.".into(),
                        colour::ACCENT,
                    ));
                }
            }
            for (i, m) in self.mods.iter().enumerate() {
                let name = if self.mods.len() > 1 {
                    format!("{}. {}", i + 1, m.name)
                } else {
                    m.name.clone()
                };
                details.push((name, colour::TEXT));
                let mut uses = Vec::new();
                if m.gameplay != 0 {
                    uses.push(script_range(next, usize::from(m.gameplay)));
                    next += usize::from(m.gameplay);
                }
                if m.ai {
                    uses.push("AI".to_owned());
                }
                if m.generators {
                    uses.push("map designs".to_owned());
                }
                let scripts = if uses.is_empty() {
                    "No Lua scripts".into()
                } else {
                    format!("Lua / {}", uses.join(", "))
                };
                details.push((
                    format!("ZIP  {}   /   {scripts}", file_size(m.zip)),
                    colour::ACCENT,
                ));
                total += m.zip;
            }
            if self.layout != 0 {
                details.push((
                    format!("Generated map  {}", file_size(self.layout)),
                    colour::TEXT,
                ));
            }
            if self.mods.is_empty() {
                details.push(("No Lua scripts".into(), colour::ACCENT));
            }
            if self.mods.len() > 1
                || self.layout != 0 && !self.mods.is_empty()
                || self.saved.is_some()
            {
                details.push((format!("Total  {}", file_size(total)), colour::TEXT));
            }
            if next > 1 && self.saved.as_ref().is_none_or(|s| s.scripts) {
                details.push(("Gameplay Lua affects all sides.".to_owned(), colour::ACCENT));
            }
        }
        let details_lines: Vec<_> = details
            .iter()
            .flat_map(|(text, ink)| {
                font::lines_med(text, inner)
                    .into_iter()
                    .map(move |line| (line, *ink))
            })
            .collect();
        let height = 40
            + 18 * (details_lines.len() + lines.len()) as i32
            + if progress { 40 } else { 0 }
            + 50 * actions.len() as i32;
        let area_h = (size.1 - safe.top - safe.bottom).max(1);
        let h = (height + 36).min(area_h);
        let outer = Rect::new(
            safe.left + (size.0 - safe.left - safe.right - width) / 2,
            safe.top + (area_h - h) / 2,
            width,
            h,
        );
        let scale = DrawList::left_text_scale(width - 2, heading);
        let top = widget::panel_scaled(&mut d, outer, Some(heading), scale);
        let viewport = Rect::new(
            outer.x + 1,
            top,
            width - 2,
            (outer.bottom() - top - 1).max(1),
        );
        let metrics = ScrollMetrics {
            viewport,
            content_h: height,
        };
        let scroll = metrics.clamp(scroll);
        let x = outer.x + 16;
        let mut y = top + 10 - scroll;
        let mut body = DrawList::new();
        for (line, ink) in details_lines {
            body.text_left_med(Rect::new(x, y, inner, 18), line, ink);
            y += 18;
        }
        y += 8;
        body.fill(Rect::new(x, y, inner, 1), colour::EDGE);
        y += 9;
        for line in lines {
            body.text_left_med(Rect::new(x, y, inner, 18), line, colour::TEXT);
            y += 18;
        }
        if progress {
            let percent = match self.stage {
                Stage::Receiving(percent) => i32::from(percent.min(100)),
                _ => 100,
            };
            body.text_right_med(
                Rect::new(x, y, inner, 18),
                &format!("{percent}%"),
                colour::TEXT,
            );
            body.fill(Rect::new(x, y + 21, inner, 6), colour::RAISED);
            body.fill(
                Rect::new(x, y + 21, inner * percent / 100, 6),
                colour::ACCENT,
            );
            y += 40;
        }
        y += 10;
        for (i, (hit, label)) in actions.into_iter().enumerate() {
            let r = Rect::new(x, y, inner, 44);
            // Keep the focus stop so Tab can reveal the action. An exposed
            // strip at either edge must not accept a click without its label.
            let label_area = r.inset(10);
            let enabled = label_area.intersect(&viewport) == label_area;
            t.push_focus(r, hit);
            if enabled {
                t.push_hit_clipped(r, viewport, hit);
            }
            let hot = enabled && hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
            let scale = if font::text_width(label) * 2 + 16 <= inner {
                2
            } else {
                1
            };
            if i == 0 && hit != NetHit::Back {
                widget::button_primary(&mut body, r, label, hot, enabled, scale);
            } else if hit == NetHit::Back {
                widget::button_quiet(&mut body, r, label, hot, enabled);
            } else {
                widget::button_scaled(&mut body, r, label, hot, enabled, scale);
            }
            y += 50;
        }
        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        if metrics.overflows() {
            widget::scrollbar(
                &mut d,
                Rect::new(viewport.right() - 7, top + 2, 6, viewport.h - 4),
                scroll,
                viewport.h,
                height,
            );
        }
        (d, t, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_suffixes_survive_the_switch_to_double_size() {
        for name in [
            "Signal Reach Multiplayer Pack v2",
            "Signal Reach Multiplayer Pack v3",
        ] {
            let dialog = Dialog {
                saved: None,
                mods: vec![ShareMod {
                    name: name.into(),
                    zip: 1024,
                    gameplay: 0,
                    ai: true,
                    generators: false,
                }],
                layout: 0,
                stage: Stage::Offer,
            };
            for width in 320..=390 {
                let (draw, _, _) = dialog.view((width, 640), SafeArea::default(), None, 0);
                assert!(draw.texts().contains(&name), "{name} at width {width}");
            }
        }
    }

    #[test]
    fn only_the_current_actions_are_tappable_inside_the_safe_area() {
        let safe = SafeArea {
            top: 21,
            right: 12,
            bottom: 32,
            left: 12,
        };
        let mut d = Dialog {
            saved: None,
            mods: vec![ShareMod {
                name: "W".repeat(32),
                zip: 64 * 1024 * 1024,
                gameplay: 2,
                ai: true,
                generators: true,
            }],
            layout: 4 * 1024 * 1024,
            stage: Stage::Host,
        };
        let zip = NetHit::Share { layout: false };
        let both = NetHit::Share { layout: true };
        let actions = [zip, both, NetHit::Private, NetHit::Accept, NetHit::Back];
        for (stage, expected) in [
            (Stage::Host, vec![zip, both, NetHit::Private, NetHit::Back]),
            (Stage::Offer, vec![NetHit::Accept, NetHit::Back]),
            (Stage::Receiving(50), vec![NetHit::Back]),
            (Stage::Preparing, vec![NetHit::Back]),
        ] {
            d.stage = stage;
            let (_, targets, metrics) = d.view((320, 680), safe, None, 0);
            assert!(!metrics.overflows());
            for hit in actions {
                let rect = targets.rect_of(&hit);
                assert_eq!(rect.is_some(), expected.contains(&hit));
                if let Some(r) = rect {
                    assert!(r.x >= safe.left && r.right() <= 320 - safe.right);
                    assert!(r.y >= safe.top && r.bottom() <= 680 - safe.bottom);
                    assert_eq!(r.h, 44);
                    assert_eq!(targets.hit(r.centre()), Some(hit));
                }
            }
        }
        d.stage = Stage::Host;
        d.mods.clear();
        let (_, targets, _) = d.view((320, 680), safe, None, 0);
        assert!(targets.rect_of(&zip).is_none());
        assert!(targets.rect_of(&both).is_some());
        assert_eq!(file_size(42), "42 B");
        assert_eq!(file_size(1536), "1.5 KiB");
        assert_eq!(file_size(64 * 1024 * 1024), "64.0 MiB");
    }
}
