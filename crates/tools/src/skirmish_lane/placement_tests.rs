//! Opt-in survey of starts and AI naval play. Map indices are local to
//! the selected install. No files are written and only counts are printed.

use super::*;
use glasnost_map::terrain::land;
use glasnost_rules::sim::MovementZone;
use glasnost_sim::{econ::placement, lift, naval, passability, world::Layer};

#[derive(Default, Debug)]
struct Counts {
    starts: usize,
    vehicles: usize,
    infantry: usize,
    games: usize,
    ticks: i64,
    yards: usize,
    ships: usize,
    lifted_ships: usize,
    lifted_ticks: usize,
}

impl Counts {
    // spec: S-0009 claims 45 and 46, S-0211 claims 10 and 14.
    fn check_start(&mut self, w: &World) {
        self.starts += 1;
        for o in w.objects.values().filter(|o| o.on_map) {
            if !matches!(o.owner, Some(HouseId(0 | 1))) {
                continue;
            }
            match o.kind {
                Kind::Vehicle => self.vehicles += 1,
                Kind::Infantry => self.infantry += 1,
                _ => continue,
            }
            let u = w.rules().unit(o.kind, o.type_index).unwrap();
            let c = o.pos.cell();
            assert!(passability::enterable_by_class(
                w.rules(),
                w,
                c,
                u.class,
                u.zone,
                false
            ));
            assert!(passability::restricted_allows(w, c, u.restricted_to, false));
        }
    }

    // spec: S-0406 claim 3, S-0504 claim 1, S-0607 claims 15, 17 and 18.
    fn play(&mut self, mut game: AiGame) {
        self.games += 1;
        let mut seen = BTreeSet::new();
        let mut lifted = BTreeSet::new();
        loop {
            let w = &game.world;
            for o in w.objects.values().filter(|o| o.on_map) {
                let c = o.pos.cell();
                if o.kind == Kind::Building
                    && w.rules().buildings[o.type_index as usize].naval
                    && seen.insert(o.id)
                {
                    self.yards += 1;
                    for cell in placement::foundation_cells(w, o.type_index, c) {
                        assert_eq!(
                            w.cells.cell(cell).unwrap().land,
                            land::WATER,
                            "dry yard at tick {}",
                            w.tick
                        );
                    }
                }
                if o.kind != Kind::Vehicle {
                    continue;
                }
                let u = &w.rules().vehicles[o.type_index as usize];
                if !naval::water_only(u) {
                    continue;
                }
                self.ships += usize::from(seen.insert(o.id));
                let surface = w.cells.cell(c).unwrap().land;
                if o.layer == Layer::Ground
                    && (surface == land::WATER
                        || (surface == land::BEACH && u.zone == MovementZone::WaterBeach))
                    && passability::enterable_by_class(w.rules(), w, c, u.class, u.zone, false)
                {
                    continue;
                }
                assert!(
                    lift::seized(w, o.id) && o.pos.z > w.surface_at(o.pos.x, o.pos.y),
                    "grounded ship at tick {}",
                    w.tick
                );
                self.lifted_ships += usize::from(lifted.insert(o.id));
                self.lifted_ticks += 1;
            }
            if w.tick >= 40_000 || game.outcome().is_some() {
                self.ticks += i64::from(w.tick);
                return;
            }
            game.step();
            game.world.effects.clear();
        }
    }
}

#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR and GLASNOST_MOVEMENT_MAPS"]
#[allow(clippy::disallowed_macros)] // Local measurement output.
fn starting_terrain_and_ai_fleets() {
    let (Some(dir), Ok(indices)) = (
        std::env::var_os(crate::local_lane::GAME_DIR_VAR),
        std::env::var("GLASNOST_MOVEMENT_MAPS"),
    ) else {
        eprintln!("no local install or map selection, skipping the placement survey");
        return;
    };
    pollster::block_on(async {
        let mut vfs = crate::local_lane::mount(Path::new(&dir)).await.unwrap();
        let listings = glasnost_convert::find::find_maps(&vfs).await;
        let mut counts = Counts::default();
        for index in indices
            .split(',')
            .map(|s| s.trim().parse::<usize>().unwrap())
        {
            let bytes = vfs.read(&listings[index].file).await.unwrap();
            let inputs =
                glasnost_convert::game::load(&mut vfs, bytes, "test".into(), Layers::PLAY_FIXES)
                    .await;
            let r = inputs.resolved.unwrap();
            let rules = Arc::new(SimRules::new(&r.ruleset, &r.sim_rules_hash));
            let tiles = Arc::new(inputs.tiles.unwrap());
            let units = r.ruleset.sim.general.economy.unit_count.unwrap_or(10);
            let sides: Vec<_> = side_countries(&rules).into_values().collect();
            let player = |seat: u32, side: usize| Player {
                name: format!("test{seat}"),
                country: sides[side].clone(),
                start: Some(seat),
                ai: true,
                values: Default::default(),
            };
            let start = |a, b, seed| {
                let players = [player(0, a), player(1, b)];
                let setup = setup::skirmish(&rules, &players, Settings::default(), units, seed);
                AiGame::new(rules.clone(), &inputs.map, "test", tiles.clone(), setup).unwrap()
            };
            assert!(sides.len() >= PLAYERS);
            for seed in 7..=14 {
                counts.check_start(&start(0, 1, seed).world);
            }
            for (a, b, seed) in [(0, 1, 7), (0, 2, 11), (2, 1, 18)] {
                if a < sides.len() && b < sides.len() {
                    counts.play(start(a, b, seed));
                }
            }
        }
        eprintln!("{counts:?}");
    });
}
