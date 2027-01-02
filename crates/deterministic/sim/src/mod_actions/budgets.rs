//! Persistent secondary effects in matches with mod actions (#632).
//! These limits apply from setup, even if a gameplay script never runs.
//! Reject excess state instead of pruning it and changing the saved hash.

use crate::combat::projectile::MAX_SCRIPTED_PROJECTILES;
use crate::econ::shroud;
use crate::superweapons::storm;
use crate::world::World;
use crate::{anims, disc, gas, radiation};

pub(crate) fn validate(w: &World) -> Result<(), String> {
    // spec: S-0525 claim 6. Residue can outlive a field, so the cell map
    // is bounded by the grid, independently of the live decay budget.
    if w.radiation.cells.len() > w.cells.grid.len() || !radiation::fields_fit(w, 0) {
        return Err("action radiation budget exceeded".into());
    }
    if !shroud::valid_running_gaps(w) {
        return Err("invalid or oversized action gap fields".into());
    }
    // These are independent ceilings. Only the animation families counted
    // by live_animation_count share their allowance.
    if w.projectiles.len() > MAX_SCRIPTED_PROJECTILES
        || w.pieces.len() > MAX_SCRIPTED_PROJECTILES
        || w.gas.anims.len() > MAX_SCRIPTED_PROJECTILES
        || anims::live_animation_count(w) > MAX_SCRIPTED_PROJECTILES
        || w.discs.len() > disc::MAX_SCRIPTED_DISCS
        || w.sw.clouds.len() > storm::MAX_SCRIPTED_CLOUDS
    {
        return Err("action secondary effect limit exceeded".into());
    }
    if w.gas.systems.len() > gas::MAX_SCRIPTED_PARTICLE_SYSTEMS
        || w.gas
            .systems
            .values()
            .try_fold(gas::MAX_SCRIPTED_PARTICLES, |remaining, system| {
                remaining.checked_sub(system.particles.len())
            })
            .is_none()
    {
        return Err("action particle budget exceeded".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use glasnost_rules::sim::Decimal;

    use super::*;
    use crate::rules::Kind;
    use crate::world::{HouseId, ObjectId, Pos, Target};
    use crate::{mod_actions, save, testkit, upgrades};

    const SIZE: i32 = 16; // nocite: synthetic map dimensions

    // nocite: design #632. Two players and one native action, no scripts.
    fn game(actions: bool, keeps: bool) -> World {
        let mut r = testkit::combat_ruleset();
        r.globals.quirks.gap_end_keeps_cover = keeps;
        r.sim.weapons.get_mut("Gun").unwrap().rad_level = Some(2);
        r.sim.weapons.get_mut("Rifle").unwrap().rad_level = Some(1);
        r.sim.warheads.get_mut("HE").unwrap().cell_spread = Some(Decimal("64".into()));
        r.registries.insert("particles".into(), vec!["Dust".into()]);
        r.registries
            .insert("particle_systems".into(), vec!["Puff".into()]);
        if actions {
            let defs = glasnost_rules::jsonc::parse(
                r#"{"actions":[{"id":"scan","label":"Scan","kind":"ability",
                    "target":"cell","effect":{"reveal":{"radius":1}}}]}"#,
            )
            .unwrap();
            r.sim.general.mod_actions = Some(glasnost_rules::de::from_node(&defs).unwrap());
        }
        let mut w = testkit::game_with(&r, SIZE, 7);
        w.econ.end.active = true;
        upgrades::start(&mut w);
        mod_actions::start(&mut w);
        assert_eq!(w.mod_actions.is_some(), actions);
        assert!(w.gameplay_ext.is_none());
        w
    }

    fn reload(w: &World) -> Result<World, save::SaveError> {
        save::load(&save::save(w), w.rules_arc(), testkit::catalogue())
    }

    fn round_trip(w: &World) {
        let copy = reload(w).unwrap();
        assert_eq!(save::state_hash(w), save::state_hash(&copy));
    }

    fn rejected(w: &World, reason: &str) {
        assert!(matches!(reload(w), Err(save::SaveError::Format(s)) if s.contains(reason)));
    }

    // spec: S-0525 claims 2, 5. Overlapping squares count separately,
    // clipped to the map. A field with no cells still costs a timer slot.
    #[test]
    fn radiation_restore_counts_overlaps_and_empty_fields() {
        let mut w = game(true, true);
        let wide = w.rules().combat.weapon_index["Gun"];
        let point = w.rules().combat.weapon_index["Rifle"];
        let cells: Vec<_> = w.cells.grid.iter().map(|(c, _)| c).collect();
        let full = radiation::MAX_SCRIPTED_RAD_CELLS / cells.len();
        let rest = radiation::MAX_SCRIPTED_RAD_CELLS % cells.len();
        for (i, &cell) in cells[..full + rest].iter().enumerate() {
            radiation::detonation(&mut w, if i < full { wide } else { point }, cell);
        }
        assert_eq!(w.radiation.fields.len(), full + rest);
        round_trip(&w);
        let mut extra = w.radiation.fields[0].clone();
        extra.centre = cells[full + rest];
        extra.spread = -1;
        w.radiation.fields.push(extra);
        rejected(&w, "radiation");
        for scripted in [false, true] {
            let mut legacy = game(false, true);
            if scripted {
                legacy.activate_object_cap();
            }
            legacy.radiation = w.radiation.clone();
            round_trip(&legacy);
        }
    }

    // spec: S-0409 claims 11, 14. Shared off-map indices can repeat.
    fn gap(w: &mut World, dx: i32, count: usize) -> ObjectId {
        let id = testkit::spawn(w, Kind::Building, "TOWER", 0, testkit::mid(SIZE, dx, 0), 0);
        let cells = vec![w.cells.grid.len() as u32; count];
        let explored_at_start = if w.rules().quirks.gap_end_keeps_cover {
            Vec::new()
        } else {
            vec![(HouseId(1), cells.clone())]
        };
        w.obj_mut(id).unwrap().econ.sight.gap = Some(shroud::Gap {
            owner: Some(HouseId(0)),
            houses: vec![HouseId(1)],
            cells,
            explored_at_start,
        });
        id
    }

    fn gap_mut(w: &mut World, id: ObjectId) -> &mut shroud::Gap {
        w.obj_mut(id).unwrap().econ.sight.gap.as_mut().unwrap()
    }

    // nocite: design #632. Reserve future snapshots for both players,
    // even when a gap is currently hostile to only one.
    #[test]
    fn gap_restore_shares_the_house_adjusted_limit_across_fields() {
        for keeps in [false, true] {
            let mut w = game(true, keeps);
            let limit = shroud::MAX_SCRIPTED_GAP_CELLS / if keeps { 1 } else { 3 };
            gap(&mut w, -2, limit / 2);
            let id = gap(&mut w, 2, limit - limit / 2);
            round_trip(&w);
            gap_mut(&mut w, id).cells.push(0);
            rejected(&w, "gap");
        }
        let mut legacy = game(false, false);
        gap(&mut legacy, 0, shroud::MAX_SCRIPTED_GAP_CELLS);
        round_trip(&legacy);
    }

    // nocite: design #632. A mixed save must validate the stored snapshots
    // too, even though its v2 activation cleanup has already run.
    #[test]
    fn gap_restore_checks_exploration_snapshot_reservations() {
        let mut w = game(true, false);
        let id = gap(&mut w, 0, 1);
        w.activate_object_cap();
        round_trip(&w);
        gap_mut(&mut w, id).explored_at_start[0].1.push(0);
        rejected(&w, "gap");
        let snapshots = &mut gap_mut(&mut w, id).explored_at_start;
        snapshots[0].1.pop();
        snapshots.push((HouseId(1), vec![]));
        rejected(&w, "gap");
    }

    // nocite: design #632. The cached count isn't serialized. Restore has
    // to count particles across systems, even when each one fits alone.
    #[test]
    fn restore_checks_particle_systems_and_total_particles() {
        let mut w = game(true, true);
        let pos = Pos::centre(testkit::mid(SIZE, 0, 0), 0);
        let systems: Vec<_> = (0..gas::MAX_SCRIPTED_PARTICLE_SYSTEMS)
            .map(|_| crate::particles::create(&mut w, 0, pos, None).unwrap())
            .collect();
        for i in 0..gas::MAX_SCRIPTED_PARTICLES {
            gas::add_particle(&mut w, systems[i % systems.len()], 0, pos, pos).unwrap();
        }
        round_trip(&w);
        let particles = &mut w.gas.systems.get_mut(&systems[0]).unwrap().particles;
        particles.push(particles[0].clone());
        rejected(&w, "particle");
        w.gas.systems.get_mut(&systems[0]).unwrap().particles.pop();
        let mut extra = w.gas.systems[&systems[0]].clone();
        extra.particles.clear();
        let id = w.try_new_id().unwrap();
        w.gas.systems.insert(id, extra);
        rejected(&w, "particle");
    }

    // nocite: design #632. Independent live limits allow both lists to be
    // full at once, but no additional entry in either.
    #[test]
    fn restore_checks_independent_disc_and_cloud_limits() {
        let mut w = game(true, true);
        let cell = testkit::mid(SIZE, 0, 0);
        let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, cell, 0);
        let weapon = w.rules().combat.weapon_index["Gun"];
        assert!(disc::shot(&mut w, firer, weapon, Target::Cell(cell), 1));
        w.discs.resize(disc::MAX_SCRIPTED_DISCS, w.discs[0].clone());
        let cloud = crate::superweapons::Cloud {
            cell,
            anim: "cloud".into(),
            pos: Pos::centre(cell, 0),
            created: w.tick,
            delay: 1,
            pending: true,
            late: false,
        };
        w.sw.clouds = vec![cloud.clone(); storm::MAX_SCRIPTED_CLOUDS];
        round_trip(&w);
        w.sw.clouds.push(cloud);
        rejected(&w, "secondary");
        w.sw.clouds.pop();
        w.discs.push(w.discs[0].clone());
        rejected(&w, "secondary");
    }
}
