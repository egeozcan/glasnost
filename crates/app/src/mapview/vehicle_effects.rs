//! Optional, presentation-only mod art at the point of vehicle destruction.

use glasnost_render::compose::{DepthTest, Paint};
use glasnost_render::scene::{Group, Item, Scene};
use glasnost_sim::world::{HouseId, Pos, World};

use super::combat::flat;
use super::watch::Sight;
use crate::art::{Frames, Sheet};

/// One optional mod sheet per match. Instances carry their own clock and
/// world position, but share the same scene image for a given frame.
pub(super) struct VehicleEffects {
    sheet: Sheet,
    frames: Frames,
    network: bool,
    playing: Vec<(Pos, i64)>,
    first_line: usize,
}

// design: mod art. Advance by the paced duration of each tick,
// never by redraw count, so pausing or moving the camera can't age a burst.
const FRAME_MS: i64 = 48;

impl VehicleEffects {
    pub(super) fn new(sheet: Sheet, network: bool) -> Self {
        Self {
            sheet,
            frames: Default::default(),
            network,
            playing: Vec::new(),
            first_line: 0,
        }
    }

    pub(super) fn is_hd(&self) -> bool {
        self.sheet.is_hd()
    }

    pub(super) fn clear(&mut self) {
        self.playing.clear();
    }

    fn visible(w: &World, viewer: Option<HouseId>, sight: Option<&Sight>, pos: Pos) -> bool {
        use glasnost_sim::econ::shroud;
        // Check the source, not the corners of a potentially large sprite.
        // spec: S-0409, S-0110 claim 8. Watch can also require active sight.
        viewer.is_none_or(|h| {
            shroud::explored(w, h, pos.cell()) && !shroud::point_shrouded(w, h, pos)
        }) && sight.is_none_or(|s| s.active_cell(w, pos.cell()))
    }

    pub(super) fn tick(&mut self, w: &World, viewer: Option<HouseId>, sight: Option<&Sight>) {
        use glasnost_sim::combat::effects::Effect;
        use glasnost_sim::rules::Kind;
        use glasnost_ui::setup::{net_period_ms, period_ms};

        let period = if self.network {
            net_period_ms
        } else {
            period_ms
        };
        // spec: S-0201 claims 2, 5 and 17 (paced duration).
        let elapsed = period(w.game_speed);
        self.playing.retain_mut(|(_, age)| {
            *age += elapsed;
            self.sheet.cell((*age / FRAME_MS) as usize).is_some()
        });
        for event in &w.effects {
            if let Effect::Killed {
                live_kind: Some(Kind::Vehicle),
                pos,
                hidden_from,
                ..
            } = event
                && viewer.is_none_or(|h| !hidden_from.contains(&h))
                && Self::visible(w, viewer, sight, *pos)
            {
                self.playing.push((*pos, 0));
            }
        }
    }

    // Keep beams above the normal status extras (S-0102 claim 2), but
    // under the lettering. The status pass can change size between ticks.
    // Earlier spot groups are waves interleaved with the object layers.
    pub(super) fn after_lines(&mut self, scene: &Scene) {
        self.first_line = scene.spots.partition_point(|g| g.at != usize::MAX);
    }

    pub(super) fn draw(
        &mut self,
        scene: &mut Scene,
        w: &World,
        viewer: Option<HouseId>,
        sight: Option<&Sight>,
    ) {
        if self.playing.is_empty() {
            return;
        }
        for line in scene.spots.iter_mut().skip(self.first_line) {
            line.at = scene.items.len();
        }
        for &(pos, age) in &self.playing {
            if !Self::visible(w, viewer, sight, pos) {
                continue;
            }
            // spec: S-0101 F1, F2. Use the actual hit point, height included.
            let (x, y) = glasnost_render::projection::project_lifted(pos.x, pos.y, pos.z);
            let image = self.frames.get(scene, &self.sheet, (age / FRAME_MS) as u32);
            // RGBA pixels supply literal colours. Row paint still needs a
            // valid index, even on a map with no palette assets.
            if scene.rows.is_empty() {
                scene.add_row([0; 256]);
            }
            scene.items.push(Item {
                image,
                x: x + self.sheet.offset.0 - self.sheet.logical_size.0 / 2,
                y: y + self.sheet.offset.1 - self.sheet.logical_size.1 / 2,
                test: DepthTest::Ignore,
                depth: flat(),
                paint: Paint::Row(0),
                group: Group::Effects,
                provisional: false,
                object: None,
                stack: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_sim::{cloak::CloakState, combat::damage, econ::shroud, rules::Kind, testkit};

    fn effects() -> VehicleEffects {
        let grid: crate::art::EffectGrid =
            serde_json::from_str(r#"{"file":"boom.png","columns":5,"rows":4,"offset":[0,-14]}"#)
                .unwrap();
        let sheet = grid
            .decode(include_bytes!("../../examples/comic_boom/content/boom.png"))
            .unwrap();
        VehicleEffects::new(sheet, false)
    }

    const HIT: damage::Hit = damage::Hit {
        amount: 100_000,
        warhead: None,
        distance: 0,
        attacker: None,
        house: None,
        ignore_defences: true,
        no_escape: true,
    };

    // spec: S-0302, S-0312. The victim is gone by the time the view draws.
    #[test]
    fn simultaneous_losses_share_frames_and_redraws_do_not_advance_the_clock() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let mut effect = effects();
        let mut scene = Scene::default();
        let a = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(40, -3, 0), 0);
        let b = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 3, 0), 0);
        let c = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            1,
            testkit::mid(40, 0, 4),
            0,
        );
        damage::apply(&mut w, a, damage::Hit { amount: 1, ..HIT });
        damage::apply(&mut w, c, HIT);
        effect.tick(&w, None, None);
        assert!(effect.playing.is_empty());
        w.effects.clear();
        for id in [a, b] {
            damage::apply(&mut w, id, HIT);
            assert!(w.obj(id).is_none());
        }
        let mut seen = std::collections::BTreeSet::new();
        for frame in 0..20 {
            effect.tick(&w, None, None);
            w.effects.clear();
            for _ in 0..2 {
                scene.items.clear();
                effect.draw(&mut scene, &w, None, None);
                assert_eq!(scene.items.len(), 2);
                assert_ne!(scene.items[0].x, scene.items[1].x);
                assert!(scene.items.iter().all(|i| i.image == scene.items[0].image
                    && !i.provisional
                    && i.object.is_none()));
                seen.insert(scene.items[0].image);
                assert_eq!(seen.len(), frame + 1);
            }
        }
        effect.tick(&w, None, None);
        assert!(effect.playing.is_empty());
    }

    // spec: S-0409, S-0110, S-0516. A hidden loss must not start a
    // burst that becomes visible when the player explores the cell later.
    #[test]
    fn shroud_cloak_and_restricted_watch_hide_vehicle_losses() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let viewer = HouseId(0);
        let mut effect = effects();
        let a = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 0, 0), 0);
        let b = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 2, 0), 0);
        let point = w.obj(a).unwrap().pos;
        w.obj_mut(b).unwrap().cloak.state = CloakState::Cloaked;
        damage::apply(&mut w, a, HIT);
        damage::apply(&mut w, b, HIT);
        effect.tick(&w, Some(viewer), None);
        assert!(effect.playing.is_empty());
        shroud::crate_reveal(&mut w, viewer);
        let fog = Sight::new(&w, viewer, true);
        effect.tick(&w, Some(viewer), Some(&fog));
        assert!(effect.playing.is_empty());
        effect.tick(&w, Some(viewer), None);
        assert_eq!(effect.playing, [(point, 0)]);
        let mut scene = Scene::default();
        effect.draw(&mut scene, &w, Some(viewer), Some(&fog));
        assert!(scene.items.is_empty());
        effect.clear();
        effect.tick(&w, None, None);
        assert_eq!(effect.playing.len(), 2);
    }
}
