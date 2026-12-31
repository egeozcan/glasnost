//! Optional, presentation-only mod art triggered by unit/building destruction
//! or named animations.

use std::collections::{BTreeMap, VecDeque};

use glasnost_render::compose::{DepthTest, Paint};
use glasnost_render::scene::{Group, Item, Scene};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, Pos, World};

use super::combat::flat;
use super::watch::Sight;
use crate::art::{Frames, Sheet};
use crate::game::mod_package::ModEffects;

/// Optional mod effect sheets per match. Instances carry their own sheet index,
/// clock and world position, sharing scene images per `(sheet.id, cell)`.
pub(super) struct VehicleEffects {
    sheets: Vec<Sheet>,
    vehicle_destroyed: Option<usize>,
    destroyed_by_type: BTreeMap<String, usize>,
    anims: BTreeMap<String, usize>,
    frames: Frames,
    network: bool,
    playing: VecDeque<(usize, Pos, i64)>,
    first_line: usize,
}

// design: mod art. Advance by the paced duration of each tick,
// never by redraw count, so pausing or moving the camera can't age a burst.
const FRAME_MS: i64 = 48;
/// Upper bound on concurrently playing mod VFX instances so busy battles stay bounded.
const MAX_PLAYING: usize = 512;

impl VehicleEffects {
    pub(super) fn new(mut sheet: Sheet, network: bool) -> Self {
        sheet.set_id(0);
        Self {
            sheets: vec![sheet],
            vehicle_destroyed: Some(0),
            destroyed_by_type: BTreeMap::new(),
            anims: BTreeMap::new(),
            frames: Default::default(),
            network,
            playing: VecDeque::new(),
            first_line: 0,
        }
    }

    pub(super) fn from_mod_effects(effects: ModEffects, network: bool) -> Self {
        let mut sheets = Vec::new();
        let mut push_sheet = |mut sheet: Sheet| {
            let idx = sheets.len();
            sheet.set_id(idx);
            sheets.push(sheet);
            idx
        };
        let vehicle_destroyed = effects.vehicle_destroyed.map(&mut push_sheet);
        let destroyed_by_type = effects
            .destroyed_by_type
            .into_iter()
            .map(|(k, s)| (k, push_sheet(s)))
            .collect();
        let anims = effects
            .anims
            .into_iter()
            .map(|(k, s)| (k, push_sheet(s)))
            .collect();
        Self {
            sheets,
            vehicle_destroyed,
            destroyed_by_type,
            anims,
            frames: Default::default(),
            network,
            playing: VecDeque::new(),
            first_line: 0,
        }
    }

    pub(super) fn is_hd(&self) -> bool {
        self.sheets.iter().any(Sheet::is_hd)
    }

    pub(super) fn clear(&mut self) {
        self.playing.clear();
    }

    fn push_playing(&mut self, sheet_idx: usize, pos: Pos, start_age: i64) {
        if self.playing.len() >= MAX_PLAYING {
            self.playing.pop_front();
        }
        self.playing.push_back((sheet_idx, pos, start_age));
    }

    fn visible(w: &World, viewer: Option<HouseId>, sight: Option<&Sight>, pos: Pos) -> bool {
        use glasnost_sim::econ::shroud;
        // Check the source, not the corners of a potentially large sprite.
        // spec: S-0409, S-0110 claim 8. Watch can also require active sight.
        viewer.is_none_or(|h| {
            shroud::explored(w, h, pos.cell()) && !shroud::point_shrouded(w, h, pos)
        }) && sight.is_none_or(|s| s.active_cell(w, pos.cell()))
    }

    fn type_name(w: &World, kind: Kind, index: u32) -> Option<&str> {
        match kind {
            Kind::Building => w
                .rules()
                .buildings
                .get(index as usize)
                .map(|b| b.name.as_str()),
            _ => w.rules().unit(kind, index).map(|u| u.name.as_str()),
        }
    }

    pub(super) fn tick(&mut self, w: &World, viewer: Option<HouseId>, sight: Option<&Sight>) {
        use glasnost_sim::combat::effects::Effect;
        use glasnost_ui::setup::{net_period_ms, period_ms};

        let period = if self.network {
            net_period_ms
        } else {
            period_ms
        };
        // spec: S-0201 claims 2, 5 and 17 (paced duration).
        let elapsed = period(w.game_speed);
        self.playing.retain_mut(|(idx, _, age)| {
            *age += elapsed;
            *age < 0 || self.sheets[*idx].cell((*age / FRAME_MS) as usize).is_some()
        });
        for event in &w.effects {
            match event {
                Effect::Killed {
                    live_kind: Some(kind),
                    type_index,
                    pos,
                    hidden_from,
                    ..
                } => {
                    if !viewer.is_none_or(|h| !hidden_from.contains(&h))
                        || !Self::visible(w, viewer, sight, *pos)
                    {
                        continue;
                    }
                    let specific = (!self.destroyed_by_type.is_empty())
                        .then(|| {
                            let ti = (*type_index)?;
                            let name = Self::type_name(w, *kind, ti)?;
                            self.destroyed_by_type
                                .get(&name.to_ascii_uppercase())
                                .copied()
                        })
                        .flatten();
                    let sheet_idx = specific.or_else(|| {
                        (*kind == Kind::Vehicle)
                            .then_some(self.vehicle_destroyed)
                            .flatten()
                    });
                    if let Some(idx) = sheet_idx {
                        self.push_playing(idx, *pos, 0);
                    }
                }
                Effect::Anim {
                    name, pos, delay, ..
                }
                | Effect::ShotAnim {
                    name, pos, delay, ..
                } => {
                    if !self.anims.is_empty()
                        && let Some(&idx) = self.anims.get(&name.to_ascii_uppercase())
                        && Self::visible(w, viewer, sight, *pos)
                    {
                        let start_age =
                            -(i64::from(delay.unwrap_or(0).max(0)).saturating_mul(elapsed));
                        self.push_playing(idx, *pos, start_age);
                    }
                }
                _ => {}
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
        for &(idx, pos, age) in &self.playing {
            if age < 0 || !Self::visible(w, viewer, sight, pos) {
                continue;
            }
            let sheet = &self.sheets[idx];
            // spec: S-0101 F1, F2. Use the actual hit point, height included.
            let (x, y) = glasnost_render::projection::project_lifted(pos.x, pos.y, pos.z);
            let image = self.frames.get(scene, sheet, (age / FRAME_MS) as u32);
            // RGBA pixels supply literal colours. Row paint still needs a
            // valid index, even on a map with no palette assets.
            if scene.rows.is_empty() {
                scene.add_row([0; 256]);
            }
            scene.items.push(Item {
                image,
                x: x + sheet.offset.0 - sheet.logical_size.0 / 2,
                y: y + sheet.offset.1 - sheet.logical_size.1 / 2,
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
        assert_eq!(effect.playing, [(0, point, 0)]);
        let mut scene = Scene::default();
        effect.draw(&mut scene, &w, Some(viewer), Some(&fog));
        assert!(scene.items.is_empty());
        effect.clear();
        effect.tick(&w, None, None);
        assert_eq!(effect.playing.len(), 2);
    }

    #[test]
    fn per_unit_type_destroyed_and_named_anim_hooks_render_distinct_sheets() {
        use glasnost_sim::combat::effects::Effect;

        let decode = |rgba: [u8; 4], scale: u8| {
            let png = crate::art::tests::png(4 * u32::from(scale), 2 * u32::from(scale), rgba);
            crate::art::EffectGrid::new("fx.png".into(), 2, 1, [0, 0], scale)
                .decode(&png)
                .unwrap()
        };
        let mut mod_fx = ModEffects {
            vehicle_destroyed: Some(decode([255, 0, 0, 255], 1)),
            destroyed_by_type: BTreeMap::from([
                ("CART".to_owned(), decode([0, 255, 0, 255], 1)),
                ("WALKER".to_owned(), decode([0, 0, 255, 255], 2)),
            ]),
            anims: BTreeMap::from([("ART-EXP1".to_owned(), decode([255, 255, 0, 255], 1))]),
        };
        mod_fx.assign_ids();
        let mut fx = VehicleEffects::from_mod_effects(mod_fx, false);
        assert!(fx.is_hd());

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(40, -2, 0), 0);
        let walker = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            1,
            testkit::mid(40, 2, 0),
            0,
        );
        let anim_cell = testkit::mid(40, 0, 3);
        let shot_cell = testkit::mid(40, 0, -3);
        let anim_pos = Pos::new(anim_cell.x * 256 + 128, anim_cell.y * 256 + 128, 0);
        let shot_pos = Pos::new(shot_cell.x * 256 + 128, shot_cell.y * 256 + 128, 0);

        // Destroy both units (object is gone from World after damage::apply!).
        damage::apply(&mut w, cart, HIT);
        damage::apply(&mut w, walker, HIT);
        assert!(w.obj(cart).is_none() && w.obj(walker).is_none());

        // Emit case-insensitive named Anim and ShotAnim events.
        w.effects.push(Effect::Anim {
            name: "art-exp1".into(),
            pos: anim_pos,
            delay: None,
            reverse: false,
            z_adjust: None,
            id: None,
        });
        w.effects.push(Effect::ShotAnim {
            name: "Art-Exp1".into(),
            pos: shot_pos,
            delay: None,
            attached: None,
            z_adjust: None,
            id: None,
        });
        // Non-matching anim name must not trigger.
        w.effects.push(Effect::Anim {
            name: "UNMATCHED".into(),
            pos: anim_pos,
            delay: None,
            reverse: false,
            z_adjust: None,
            id: None,
        });

        fx.tick(&w, None, None);
        // 1 CART destroyed + 1 WALKER destroyed + 1 Anim + 1 ShotAnim = 4 active bursts.
        assert_eq!(fx.playing.len(), 4);

        let mut scene = Scene::default();
        fx.draw(&mut scene, &w, None, None);
        assert_eq!(scene.items.len(), 4);

        // Distinct sheets must have distinct scene images and distinct RGB colors
        // (proving unique Sheet.id prevents Frames cache collisions!).
        let pixel_of = |img: u32| scene.rgb_indices(img).unwrap()[0];
        let cart_img = scene.items[0].image;
        let walker_img = scene.items[1].image;
        let anim_img = scene.items[2].image;
        let shot_img = scene.items[3].image;
        assert_eq!(pixel_of(cart_img), [0, 255, 0, 0]);
        assert_eq!(pixel_of(walker_img), [0, 0, 255, 0]);
        assert_eq!(scene.image_scale(walker_img), 2);
        assert_eq!(pixel_of(anim_img), [255, 255, 0, 0]);
        assert_eq!(anim_img, shot_img, "same anim sheet shares frame image");
        assert_ne!(cart_img, walker_img);
        assert_ne!(cart_img, anim_img);
    }

    #[test]
    fn delayed_anim_waits_before_drawing_and_active_instances_are_capped() {
        use glasnost_sim::combat::effects::Effect;

        let png = crate::art::tests::png(4, 2, [255, 128, 0, 255]);
        let sheet = crate::art::EffectGrid::new("fx.png".into(), 2, 1, [0, 0], 1)
            .decode(&png)
            .unwrap();
        let mut mod_fx = ModEffects {
            vehicle_destroyed: None,
            destroyed_by_type: BTreeMap::new(),
            anims: BTreeMap::from([("BOOM".to_owned(), sheet)]),
        };
        mod_fx.assign_ids();
        let mut fx = VehicleEffects::from_mod_effects(mod_fx, false);

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3; // 48 ms per tick == FRAME_MS
        let cell = testkit::mid(40, 0, 0);
        let pos = Pos::new(cell.x * 256 + 128, cell.y * 256 + 128, 0);

        // Delayed anim (delay = 2 ticks) must not draw on tick 0 or tick 1,
        // then draw frame 0 on tick 2, frame 1 on tick 3, and expire on tick 4.
        w.effects.push(Effect::Anim {
            name: "BOOM".into(),
            pos,
            delay: Some(2),
            reverse: false,
            z_adjust: None,
            id: None,
        });
        let mut scene = Scene::default();
        fx.tick(&w, None, None);
        w.effects.clear();
        assert_eq!(fx.playing.len(), 1);
        fx.draw(&mut scene, &w, None, None);
        assert!(scene.items.is_empty(), "tick 0: still delayed");

        fx.tick(&w, None, None);
        scene.items.clear();
        fx.draw(&mut scene, &w, None, None);
        assert!(scene.items.is_empty(), "tick 1: still delayed");

        fx.tick(&w, None, None);
        scene.items.clear();
        fx.draw(&mut scene, &w, None, None);
        assert_eq!(scene.items.len(), 1, "tick 2: plays frame 0");
        let frame0 = scene.items[0].image;

        fx.tick(&w, None, None);
        scene.items.clear();
        fx.draw(&mut scene, &w, None, None);
        assert_eq!(scene.items.len(), 1, "tick 3: plays frame 1");
        assert_ne!(scene.items[0].image, frame0);

        fx.tick(&w, None, None);
        assert!(fx.playing.is_empty(), "tick 4: finished after 2 frames");

        // Flooding beyond MAX_PLAYING caps active instances and drops oldest entries.
        for i in 0..(MAX_PLAYING + 50) {
            w.effects.push(Effect::Anim {
                name: "BOOM".into(),
                pos: Pos::new(pos.x + i as i32, pos.y, 0),
                delay: None,
                reverse: false,
                z_adjust: None,
                id: None,
            });
        }
        fx.tick(&w, None, None);
        w.effects.clear();
        assert_eq!(fx.playing.len(), MAX_PLAYING);
        assert_eq!(fx.playing.front().unwrap().1.x, pos.x + 50);
        assert_eq!(
            fx.playing.back().unwrap().1.x,
            pos.x + (MAX_PLAYING + 49) as i32
        );
    }
}
