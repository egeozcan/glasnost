//! design: watch mode. One read-only viewpoint shared by the scene,
//! inspector and radar. Ordinary play and the all-player view use none.

use std::sync::Arc;

use glasnost_map::CellXY;
use glasnost_sim::cloak::view;
use glasnost_sim::econ::{placement, shroud};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, Object, ObjectId, Target, World};

#[derive(Clone, Debug)]
pub(crate) struct Sight {
    pub house: HouseId,
    // None for the ordinary skirmish view (exploration is enough).
    // The session and live drawing share a single bitmap.
    active: Option<Arc<[bool]>>,
}

impl Sight {
    pub fn new(w: &World, house: HouseId, fog: bool) -> Self {
        // spec: S-0409 claims 2, 8, 15, 19. A skirmish has no simulation
        // fog. Its 'seen' and whole-map-revealed flags can outlast sight.
        // Our overlay uses only the sight actually held by objects (all
        // houses sharing it included), plus a live satellite.
        let active = fog.then(|| {
            let all = shroud::spy_satellite_active(w, house) || w.dummy_house(Some(house));
            let mut cells = vec![all; w.cells.grid.len()];
            if !all {
                for sight in w
                    .objects
                    .values()
                    .filter_map(|o| o.econ.sight.sight.as_ref())
                    .filter(|s| s.houses.contains(&house))
                {
                    for &index in &sight.cells {
                        if let Some(bit) = cells.get_mut(index as usize) {
                            *bit = true;
                        }
                    }
                }
            }
            Arc::from(cells)
        });
        Self { house, active }
    }

    pub fn fog(&self) -> bool {
        self.active.is_some()
    }

    pub fn explored(&self, w: &World, c: CellXY) -> bool {
        shroud::explored(w, self.house, c)
    }

    pub fn clear(&self, w: &World, c: CellXY) -> bool {
        self.explored(w, c)
            && self.active.as_ref().is_none_or(|a| {
                w.cells
                    .idx(c)
                    .and_then(|i| a.get(i))
                    .copied()
                    .unwrap_or(false)
            })
    }

    /// Keep a player's friendly forces and use the AI's own exploration,
    /// footprint and detection checks. Under live fog an enemy also needs
    /// active coverage of at least one of its cells.
    fn known(&self, w: &World, o: &Object) -> bool {
        if !glasnost_ai::in_view(w, self.house, o.id) {
            return false;
        }
        if !self.fog()
            || o.owner.is_some_and(|h| {
                h == self.house || w.houses[usize::from(self.house.0)].allied_with(h)
            })
        {
            return true;
        }
        let c = o.pos.cell();
        // spec: S-0406 claim 2 (building foundations)
        self.clear(w, c)
            || (o.kind == Kind::Building
                && placement::foundation_cells(w, o.type_index, c)
                    .into_iter()
                    .any(|at| self.clear(w, at)))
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
}
