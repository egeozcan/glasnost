//! Explicit consent for sharing or accepting content, in the same keyboard,
//! pointer and touch target system as the multiplayer form.
use super::{DrawList, NetHit, Point, SafeArea, ScrollMetrics, Targets, colour};
use crate::consent::{Button, Panel, Style};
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
    /// The enabled packages declare match options.
    pub has_options: bool,
    /// A verified game from disk, including the public player names and orders.
    pub saved: Option<SavedGame>,
    /// Optional bound co-op campaign mission summary (disables private hosting).
    pub mission_summary: Option<String>,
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
            Stage::Host if self.saved.is_some() || self.mission_summary.is_some() => {
                actions.push((
                    NetHit::Share {
                        layout: self.layout > 0,
                    },
                    "Share and host",
                ));
            }
            Stage::Host => {
                if self.has_options {
                    actions.push((NetHit::ModOptions, "Mod options"));
                }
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
        let actions: Vec<_> = self
            .actions()
            .into_iter()
            .enumerate()
            .map(|(i, (hit, label))| Button {
                style: if i == 0 && hit != NetHit::Back {
                    Style::Primary
                } else if hit == NetHit::Back {
                    Style::Quiet
                } else {
                    Style::Secondary
                },
                hit,
                label,
                enabled: true,
            })
            .collect();
        let (heading, copy) = match self.stage {
            Stage::Host if self.saved.is_some() => (
                "HOST A SAVED GAME",
                "Guests receive all players' names, orders, the saved state and each listed ZIP in full. Share only files you can distribute. This opens a new room.",
            ),
            Stage::Offer if self.saved.is_some() => (
                "JOIN A SAVED GAME",
                "Only accept files from a host you trust. Your game checks the save and uses these files for this room only. It can send them to others in the room.",
            ),
            Stage::Host if self.mission_summary.is_some() => (
                "HOST A CO-OP MISSION",
                "Guests receive every listed ZIP in full, including campaign scripts, maps, art and audio. Share only files you can distribute. Private hosting is not available for co-op missions.",
            ),
            Stage::Offer if self.mission_summary.is_some() => (
                "JOIN A CO-OP MISSION",
                "Only accept files from a host you trust. Your game checks the campaign archive and shows the verified briefing before you ready up, and uses these files for this room only.",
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
        let progress = match self.stage {
            Stage::Receiving(percent) => Some(percent.min(100)),
            Stage::Preparing => Some(100),
            Stage::Host | Stage::Offer => None,
        };
        let mut details = Vec::new();
        let mut total = self.layout;
        let mut next = 1;
        if progress.is_none() {
            if let Some(mission) = &self.mission_summary {
                details.push((mission.clone(), colour::TEXT));
                details.push((
                    "Campaign mission script runs for this bound mission only.".into(),
                    colour::ACCENT,
                ));
            }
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
                    "No Lua entry points".into()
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
            } else if self
                .mods
                .iter()
                .any(|m| m.ai || m.gameplay != 0 || m.generators)
            {
                details.push((
                    "Listed scripts can use Lua modules from shared ZIPs.".into(),
                    colour::TEXT,
                ));
            }
            if self.mods.len() > 1
                || self.layout != 0 && !self.mods.is_empty()
                || self.saved.is_some()
            {
                details.push((format!("Total  {}", file_size(total)), colour::TEXT));
            }
            if next > 1 && self.saved.as_ref().is_none_or(|s| s.scripts) {
                details.push(("Gameplay Lua affects all sides.".to_owned(), colour::ACCENT));
                if self.mission_summary.is_none() {
                    details.push((
                        "Declared gameplay scripts may include campaign-only code (exact breakdown shown once verified)."
                            .to_owned(),
                        colour::TEXT,
                    ));
                }
            }
            if self.stage == Stage::Host
                && self.has_options
                && self.saved.is_none()
                && self.mission_summary.is_none()
            {
                details.push((
                    "Hosting without sharing turns off mod options and mod scripts.".into(),
                    colour::ACCENT,
                ));
            }
        }
        let panel = Panel {
            heading,
            details,
            copy,
            progress,
            actions,
        };
        panel.view(size, safe, hover, scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fresh_host_can_edit_before_sharing() {
        let mut dialog = Dialog {
            has_options: true,
            saved: None,
            mission_summary: None,
            mods: vec![ShareMod {
                name: "Dunes".into(),
                zip: 512,
                gameplay: 0,
                ai: false,
                generators: false,
            }],
            layout: 100,
            stage: Stage::Host,
        };
        let safe = SafeArea {
            top: 16,
            bottom: 20,
            left: 8,
            right: 8,
        };
        for size in [(1024, 720), (320, 280)] {
            let (draw, targets, metrics) = dialog.view(size, safe, None, 0);
            assert!(
                draw.texts()
                    .concat()
                    .contains("turns off mod options and mod scripts")
            );
            let mut focus = crate::widget::Focus::new();
            assert!(focus.set(&targets, &NetHit::ModOptions));
            let scroll = focus.rect(&targets).unwrap().y - metrics.viewport.y;
            let (_, visible, _) = dialog.view(size, safe, None, scroll);
            let rect = visible.rect_of(&NetHit::ModOptions).unwrap();
            assert_eq!(rect.h, 44);
            assert_eq!(visible.hit(rect.centre()), Some(NetHit::ModOptions));
        }
        for stage in [Stage::Offer, Stage::Preparing, Stage::Receiving(10)] {
            dialog.stage = stage;
            assert!(
                dialog
                    .actions()
                    .iter()
                    .all(|(h, _)| *h != NetHit::ModOptions)
            );
        }
        dialog.stage = Stage::Host;
        dialog.has_options = false;
        assert!(
            dialog
                .actions()
                .iter()
                .all(|(h, _)| *h != NetHit::ModOptions)
        );
        dialog.has_options = true;
        dialog.saved = Some(SavedGame {
            map: "Dunes".into(),
            tick: 20,
            bytes: 42,
            local_rules: false,
            scripts: false,
        });
        assert!(
            dialog
                .actions()
                .iter()
                .all(|(h, _)| *h != NetHit::ModOptions)
        );
    }

    #[test]
    fn version_suffixes_survive_the_switch_to_double_size() {
        for name in [
            "Signal Reach Multiplayer Pack v2",
            "Signal Reach Multiplayer Pack v3",
        ] {
            let dialog = Dialog {
                has_options: false,
                saved: None,
                mission_summary: None,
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
            has_options: false,
            saved: None,
            mission_summary: None,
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

    #[test]
    fn coop_mission_host_omits_private_and_discloses_mission_and_generic_scripts() {
        let host = Dialog {
            has_options: false,
            saved: None,
            mission_summary: Some(
                "Co-op mission: Northern Front - Twin Bridges (2P, map: Bridges)".into(),
            ),
            mods: vec![ShareMod {
                name: "Northern Front".into(),
                zip: 2048,
                gameplay: 1,
                ai: false,
                generators: false,
            }],
            layout: 0,
            stage: Stage::Host,
        };
        let (draw, targets, _) = host.view((640, 680), SafeArea::default(), None, 0);
        let text = draw.texts().concat();
        assert!(text.contains("HOST A CO-OP MISSION"), "{text}");
        assert!(
            text.contains("Co-op mission: Northern Front - Twin Bridges (2P, map: Bridges)"),
            "{text}"
        );
        assert!(targets.rect_of(&NetHit::Share { layout: false }).is_some());
        assert!(targets.rect_of(&NetHit::Back).is_some());
        assert!(
            targets.rect_of(&NetHit::Private).is_none(),
            "co-op mission host dialog must omit dead Host without sharing button"
        );

        let generic = Dialog {
            has_options: false,
            saved: None,
            mission_summary: None,
            mods: vec![ShareMod {
                name: "Mixed Pack".into(),
                zip: 2048,
                gameplay: 2,
                ai: false,
                generators: false,
            }],
            layout: 0,
            stage: Stage::Offer,
        };
        let (gdraw, ..) = generic.view((640, 680), SafeArea::default(), None, 0);
        let gtext = gdraw.texts().concat();
        assert!(
            gtext.contains("Declared gameplay scripts may include campaign-only code"),
            "{gtext}"
        );
    }
}
