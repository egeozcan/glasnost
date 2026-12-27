//! design: watch mode. One read-only viewpoint shared by the scene,
//! inspector and radar. Ordinary play and the all-player view use none.

use std::sync::Arc;

use glasnost_map::CellXY;
use glasnost_sim::cloak::view;
use glasnost_sim::econ::shroud;
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, Object, ObjectId, Target, World};

#[derive(Clone, Debug)]
pub(crate) struct Sight {
    pub house: HouseId,
    // None for the ordinary skirmish view (exploration is enough).
    // The session and live drawing share a single bitpacked bitmap.
    active: Option<Arc<[u64]>>,
}

impl Sight {
    pub fn new(w: &World, house: HouseId, fog: bool) -> Self {
        // spec: S-0409 claims 2, 8, 15, 19. A skirmish has no simulation
        // fog. Its 'seen' and whole-map-revealed flags can outlast sight.
        // Our overlay uses only the sight actually held by objects (all
        // houses sharing it included), plus a live satellite.
        let active = fog.then(|| {
            let n = w.cells.grid.len();
            let words = n.div_ceil(64);
            let all = shroud::spy_satellite_active(w, house) || w.dummy_house(Some(house));
            let mut bits = vec![if all { u64::MAX } else { 0 }; words];
            if all
                && (n & 63) != 0
                && let Some(last) = bits.last_mut()
            {
                *last = (1u64 << (n & 63)) - 1;
            }
            if !all {
                for sight in w
                    .objects
                    .values()
                    .filter_map(|o| o.econ.sight.sight.as_ref())
                    .filter(|s| s.houses.contains(&house))
                {
                    for &index in &sight.cells {
                        let idx = index as usize;
                        if idx < n {
                            bits[idx >> 6] |= 1u64 << (idx & 63);
                        }
                    }
                }
            }
            Arc::<[u64]>::from(bits)
        });
        Self { house, active }
    }

    pub fn fog(&self) -> bool {
        self.active.is_some()
    }

    /// Shared handle to the bitpacked active-sight bitmap, for pointer-equality
    /// caching across stationary frames.
    pub fn active_arc(&self) -> Option<&Arc<[u64]>> {
        self.active.as_ref()
    }

    pub fn explored(&self, w: &World, c: CellXY) -> bool {
        shroud::explored(w, self.house, c)
    }

    /// Whether `c` is currently under live sight (ignoring exploration).
    /// Always `true` when fog is off.
    pub fn active_cell(&self, w: &World, c: CellXY) -> bool {
        self.active.as_ref().is_none_or(|bits| {
            w.cells.idx(c).is_some_and(|i| {
                bits.get(i >> 6)
                    .is_some_and(|&word| (word >> (i & 63)) & 1 != 0)
            })
        })
    }

    pub fn clear(&self, w: &World, c: CellXY) -> bool {
        self.explored(w, c) && self.active_cell(w, c)
    }

    /// Like `glasnost_ai::in_view`, with active sight required under fog.
    /// Walk a building's foundation once without allocating a cell list
    /// for exploration and then another for live sight.
    fn known(&self, w: &World, o: &Object) -> bool {
        if !o.on_map {
            return false;
        }
        if o.owner
            .is_some_and(|h| h == self.house || w.houses[usize::from(self.house.0)].allied_with(h))
        {
            return true;
        }
        // spec: S-0516 Terms and claim 28 (hidden unless sensed)
        self.any_cell_clear(w, o) && !glasnost_sim::cloak::hidden_from(w, o.id, Some(self.house))
    }

    fn any_cell_clear(&self, w: &World, o: &Object) -> bool {
        let c = o.pos.cell();
        // The AI also checks the position itself for a zero-size foundation.
        if self.clear(w, c) {
            return true;
        }
        if o.kind != Kind::Building {
            return false;
        }
        let Some(b) = w.rules().buildings.get(o.type_index as usize) else {
            return false;
        };
        // spec: S-0406 claim 2 (the 8-cell foundation omits (2, 1))
        let (width, height) = b.foundation;
        let refinery = b.raw.foundation_refinery.unwrap_or(false);
        (0..height).any(|dy| {
            (0..width).any(|dx| {
                (dx, dy) != (0, 0)
                    && !(refinery && (dx, dy) == (2, 1))
                    && self.clear(w, CellXY::new(c.x + dx, c.y + dy))
            })
        })
    }

    pub fn body(&self, w: &World, o: &Object) -> bool {
        // spec: S-0516 claims 28, 29 and 37. The renderer lacks disguise
        // substitution. Omit a disguised enemy's real art and identity.
        self.known(w, o)
            && view::look(w, o.id, Some(self.house)) != view::Look::Hidden
            && (o.owner == Some(self.house)
                || view::shown_disguise(w, o.id, Some(self.house)).is_none())
    }

    pub fn visible(&self, w: &World, id: ObjectId) -> bool {
        w.obj(id).is_some_and(|o| self.body(w, o))
    }

    pub fn inspect(&self, w: &World, id: ObjectId) -> bool {
        self.visible(w, id) && view::clickable(w, id, Some(self.house))
    }

    pub fn target(&self, w: &World, t: Target) -> bool {
        match t {
            Target::Object(id) => self.visible(w, id),
            Target::Cell(c) => self.clear(w, c),
        }
    }

    pub fn radar(&self, w: &World, o: &Object) -> bool {
        // spec: S-0516 claim 27 (radar detection also applies to allies)
        self.known(w, o) && view::on_radar(w, o.id, Some(self.house))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_sim::cloak::{
        CloakState,
        disguise::{Disguise, DisguiseAs},
    };
    use glasnost_sim::testkit;
    use glasnost_sim::world::Pos;

    // spec: S-0409 claims 2, 8, 15, 17 and 19. Seen stays set after a
    // reveal. The watch layer follows applied sight, including its allies.
    #[test]
    fn current_sight_is_distinct_from_exploration_and_respects_shared_sight() {
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
        let h = HouseId(0);
        let c = testkit::mid(40, 0, 0);
        let at = Pos::centre(c, 0);
        shroud::area_reveal(&mut w, h, at, 4);
        assert!(shroud::seen(&w, h, c));
        assert!(Sight::new(&w, h, false).clear(&w, c));
        assert!(!Sight::new(&w, h, true).clear(&w, c));
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, c, 0);
        let i = w.cells.idx(c).unwrap();
        w.obj_mut(id).unwrap().econ.sight.sight = Some(shroud::Applied {
            owner: Some(HouseId(1)),
            houses: vec![HouseId(1), h],
            cells: vec![i as u32],
        });
        let sight = Sight::new(&w, h, true);
        assert!(sight.clear(&w, c));
        assert!(sight.visible(&w, id));
        w.obj_mut(id).unwrap().econ.sight.sight = None;
        let sight = Sight::new(&w, h, true);
        assert!(!sight.visible(&w, id));
        assert!(!sight.inspect(&w, id));
        assert!(!sight.radar(&w, w.obj(id).unwrap()));
        assert!(sight.explored(&w, c));
    }

    // spec: S-0409 claims 11 and 15. A live satellite covers explored
    // cells even when a gap clears the whole-map mark.
    #[test]
    fn satellite_and_explored_start_have_different_fog() {
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
        let h = HouseId(0);
        let c = testkit::mid(40, 0, 0);
        let gap = testkit::mid(40, 15, 0);
        shroud::area_reveal(&mut w, h, Pos::centre(c, 0), 4);
        w.econ.shroud.houses[0].as_mut().unwrap().revealed = true;
        assert!(!Sight::new(&w, h, true).clear(&w, c));
        let state = w.econ.shroud.houses[0].as_mut().unwrap();
        state.revealed = false;
        state.spy_sat = true;
        let sight = Sight::new(&w, h, true);
        assert!(sight.clear(&w, c));
        assert!(!sight.clear(&w, gap));
    }

    // spec: S-0516 claims 26 to 29 and 35 to 38. Do not expose the real
    // body, owner or inspection data of a disguised or hidden unit.
    #[test]
    fn cloak_and_disguise_do_not_give_away_the_real_unit() {
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
        let h = HouseId(0);
        let c = testkit::mid(40, 0, 0);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, c, 0);
        shroud::area_reveal(&mut w, h, Pos::centre(c, 0), 4);
        let s = Sight::new(&w, h, false);
        assert!(s.inspect(&w, id));
        w.obj_mut(id).unwrap().cloak.state = CloakState::Cloaked;
        assert!(!s.inspect(&w, id));
        assert!(!s.radar(&w, w.obj(id).unwrap()));
        let o = w.obj_mut(id).unwrap();
        o.cloak.state = CloakState::Uncloaked;
        o.cloak.disguise = Some(Disguise {
            what: Some(DisguiseAs::Vehicle(0)),
            house: Some(h),
            since: 0,
        });
        assert!(!s.inspect(&w, id));
        assert!(!s.visible(&w, id));
        assert_eq!(view::radar_house(&w, id, Some(h)), Some(h));
        // A disguise as a third party still changes the displayed body,
        // even when the AI knows this isn't one of its own soldiers.
        w.obj_mut(id)
            .unwrap()
            .cloak
            .disguise
            .as_mut()
            .unwrap()
            .house = Some(HouseId(2));
        assert!(!s.inspect(&w, id));
        assert!(!s.visible(&w, id));
        assert_eq!(view::radar_house(&w, id, Some(h)), Some(HouseId(2)));
    }

    // spec: S-0406 claim 2, S-0409 claims 2 and 19, S-0516 claim 28.
    // Compare the allocation-free walk with the original AI and placement
    // queries for every offset, including the missing refinery cell.
    #[test]
    fn building_sight_matches_the_placement_footprint() {
        use glasnost_sim::econ::placement;
        let house = HouseId(0);
        let origin = testkit::mid(24, 0, 0);
        for (size, refinery) in [([3, 3], false), ([3, 3], true), ([0, 0], false)] {
            let mut rules = testkit::combat_ruleset();
            let b = rules.sim.buildings.get_mut("TOWER").unwrap();
            b.foundation = Some(size);
            b.foundation_refinery = Some(refinery);
            let mut w = testkit::game_with(&rules, 24, 3);
            let id = testkit::spawn(&mut w, Kind::Building, "TOWER", 1, origin, 0);
            let ty = w.obj(id).unwrap().type_index;
            let cells = placement::foundation_cells(&w, ty, origin);
            shroud::area_reveal(&mut w, house, Pos::centre(origin, 0), 5);
            for dy in 0..3 {
                for dx in 0..3 {
                    let at = CellXY::new(origin.x + dx, origin.y + dy);
                    let i = w.cells.idx(at).unwrap();
                    w.obj_mut(id).unwrap().econ.sight.sight = Some(shroud::Applied {
                        owner: Some(house),
                        houses: vec![house],
                        cells: vec![i as u32],
                    });
                    let sight = Sight::new(&w, house, true);
                    let expected = glasnost_ai::in_view(&w, house, id)
                        && (sight.clear(&w, origin) || cells.iter().any(|&c| sight.clear(&w, c)));
                    assert_eq!(
                        sight.visible(&w, id),
                        expected,
                        "{size:?} {refinery} {at:?}"
                    );
                }
            }
        }
    }

    // spec: S-0409 claims 2 and 15. Shared sight crosses a packed
    // word boundary. Satellite and dummy sight fill only the grid bits.
    #[test]
    fn bitpacked_active_tracks_word_boundaries_and_satellite() {
        let mut w = testkit::game_with(&testkit::ruleset(), 41, 3);
        let h = HouseId(0);
        let c0 = CellXY::new(29, 41);
        let c1 = CellXY::new(30, 41);
        let c2 = CellXY::new(31, 41);
        let i0 = w.cells.idx(c0).unwrap();
        let i1 = w.cells.idx(c1).unwrap();
        assert_eq!(i0 % 64, 63);
        assert_eq!(i1, i0 + 1);
        assert_eq!(i1 % 64, 0);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, c0, 0);
        w.obj_mut(id).unwrap().econ.sight.sight = Some(shroud::Applied {
            owner: Some(HouseId(1)),
            houses: vec![h],
            cells: vec![i0 as u32, i1 as u32],
        });
        let sight = Sight::new(&w, h, true);
        assert!(sight.active_cell(&w, c0));
        assert!(sight.active_cell(&w, c1));
        assert!(!sight.active_cell(&w, c2));
        let bits = sight.active_arc().unwrap();
        assert_eq!(bits[i0 / 64], 1 << 63);
        assert_eq!(bits[i1 / 64], 1);
        let n = w.cells.grid.len();
        assert_eq!(bits.len(), n.div_ceil(64));
        assert_ne!(n % 64, 0);
        for satellite in [true, false] {
            w.econ.shroud.houses[0].as_mut().unwrap().spy_sat = satellite;
            w.houses[0].econ.setup.dummy = !satellite;
            let sight = Sight::new(&w, h, true);
            assert!(sight.active_cell(&w, c2));
            let (last, rest) = sight.active_arc().unwrap().split_last().unwrap();
            assert_eq!(rest.len(), n / 64);
            assert!(rest.iter().all(|&word| word == u64::MAX));
            assert_eq!(*last, (1 << (n % 64)) - 1);
        }
    }
}
