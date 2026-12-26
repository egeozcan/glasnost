//! Local-only check of the installed infantry art against moving units.
//! Opt in with GLASNOST_GAME_DIR and run the ignored test. No files are
//! written. Only aggregate counts and synthetic directions are reported.

#![cfg(not(target_arch = "wasm32"))]

use std::{collections::BTreeSet, path::Path, sync::Arc};

use glasnost_ai::fixture;
use glasnost_convert::{ImportOptions, kinds::Kind as ArtKind};
use glasnost_fmt::shp::Shp;
use glasnost_rules::{layers::Layers, sim::MovementZone};
use glasnost_sim::{
    infantry::Seq,
    jump, load, occupancy,
    orders::{self, Order},
    regions::STEPS,
    rules::{Behaviour, Kind, Locomotor, SimRules, UnitRules},
    testkit, tick,
    world::{HouseId, Target},
};
use glasnost_tools::local_lane;

#[derive(Default)]
struct Survey {
    sheets: usize,
    missing: usize,
    sequences: usize,
    actions: BTreeSet<String>,
    outside: usize,
    empty: usize,
    repeated: usize,
    marches: usize,
    flights: usize,
    teleports: usize,
}

/// Check each facing, including the ones that only appear at a turn.
/// A multiframe walk must actually show more than one different image.
/// Report optional action and death art separately from walk failures.
fn check_sheet(shp: &Shp<'_>, u: &UnitRules, survey: &mut Survey) {
    // spec: S-0107 claims 2, 3 and 19. The second half holds shadows.
    let body = shp.frames.len() / 2;
    survey.sheets += 1;
    for (name, entry) in u.sequences.iter().filter(|(_, e)| e.count > 0) {
        survey.sequences += 1;
        survey.actions.insert(name.to_owned());
        let mut outside = false;
        let mut empty = false;
        let mut repeated = false;
        for facing in 0..8 {
            let first = i64::from(entry.start) + i64::from(entry.multiplier.max(0)) * facing;
            let end = first + i64::from(entry.count);
            outside |= first < 0 || end > body as i64;
            let mut images = BTreeSet::new();
            for frame in first.max(0)..end.min(body as i64) {
                let i = frame as usize;
                if shp.frames[i].is_empty() {
                    empty = true;
                } else {
                    let image = shp.decode_on_canvas(i).expect("decode body frame");
                    images.insert(image.pixels().to_vec());
                }
            }
            repeated |= entry.count > 1 && images.len() < 2;
        }
        survey.outside += usize::from(outside);
        survey.empty += usize::from(empty);
        survey.repeated += usize::from(repeated);
        if [
            Seq::Walk,
            Seq::Carry,
            Seq::Panic,
            Seq::Swim,
            Seq::Fly,
            Seq::Hover,
        ]
        .iter()
        .any(|q| name == q.key())
        {
            assert!(!outside && !empty && !repeated, "invalid {name} images");
        }
    }
}

/// Isolate motion from combat, scattering and a map's starting positions.
fn travel(rules: &Arc<SimRules>, u: &UnitRules, country: &str, (dx, dy): (i32, i32)) {
    let size = 32;
    let mut setup = testkit::setup(7);
    setup.game_speed = rules.general.lobby_game_speed;
    for h in &mut setup.houses {
        h.country = country.to_owned();
    }
    let mut map = testkit::empty_map(size);
    if matches!(u.zone, MovementZone::Water | MovementZone::WaterBeach) {
        let cells: Vec<_> = map.cells.iter().map(|(c, _)| c).collect();
        for c in cells {
            map.cells.get_mut(c).unwrap().tile = fixture::WATER_TILE;
        }
    }
    let mut w = load::new_game(rules.clone(), &map, fixture::catalogue(), &setup)
        .expect("start the synthetic arena");
    let start = testkit::mid(size, -9 * dx, -9 * dy);
    let end = testkit::mid(size, 9 * dx, 9 * dy);
    let actor = testkit::spawn(&mut w, Kind::Infantry, &u.name, 0, start, 0);
    testkit::run(&mut w, 4);
    orders::issue(
        &mut w,
        HouseId(0),
        Order::Behaviour {
            actor,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(Target::Cell(end)),
        },
    );
    let mut seen = BTreeSet::new();
    for _ in 0..2000 {
        tick::step(&mut w);
        let o = w.obj(actor).expect("the unit remains in play");
        let anim = o.infantry.as_ref().unwrap();
        let arrived = o.pos.cell() == end;
        if u.locomotor == Locomotor::Teleport {
            if arrived && o.dest.is_none() {
                return;
            }
            continue;
        }
        if u.locomotor == Locomotor::Jump {
            // spec: S-0502 claims 12, 13 and 20, S-0107 claims 7 and 10.
            // A balloon-hover unit at its destination keeps the order.
            if let Some(q @ (Seq::Fly | Seq::Hover)) = anim.seq {
                seen.insert((q, anim.stage(w.tick - 1) % u.sequences[q.key()].count));
            }
            if arrived
                && jump::phase(&w, actor) == Some(jump::Phase::Hovering)
                && anim.seq == Some(Seq::Hover)
                && anim.stage(w.tick - 1) >= u.sequences[Seq::Hover.key()].count
            {
                for q in [Seq::Fly, Seq::Hover] {
                    let frames = seen.iter().filter(|(action, _)| *action == q).count();
                    assert!(frames > 1, "no {q:?} cycle ({dx}, {dy})");
                }
                return;
            }
            continue;
        }
        let count = u.sequences[Seq::Walk.key()].count;
        assert!(count > 1, "walker has no cycle");
        // spec: S-0107 claims 4, 8 and 10, S-0208 claim 6. The first
        // target selection is allowed to be stationary.
        if o.walk.as_ref().is_some_and(|s| s.fraction) && occupancy::moving_on_tick(&w, actor) {
            assert_ne!(
                anim.seq,
                Some(Seq::Stand),
                "stand during stride ({dx}, {dy})"
            );
            if anim.seq == Some(Seq::Walk) {
                seen.insert((Seq::Walk, anim.stage(w.tick - 1) % count));
            }
        }
        if arrived && o.dest.is_none() {
            assert!(
                seen.len() == count as usize,
                "incomplete stride ({dx}, {dy})"
            );
            return;
        }
    }
    panic!("{:?} did not arrive ({dx}, {dy})", u.locomotor);
}

#[test]
#[ignore = "local lane, needs GLASNOST_GAME_DIR"]
fn infantry_walks_in_every_direction() {
    let Some(dir) = std::env::var_os(local_lane::GAME_DIR_VAR) else {
        eprintln!("no local install selected, skipping the infantry survey");
        return;
    };
    pollster::block_on(async {
        let mut vfs = local_lane::mount(Path::new(&dir))
            .await
            .expect("mount install");
        let options = ImportOptions {
            theater: Some(glasnost_vfs::theater::Theater::Temperate),
            ..Default::default()
        };
        let import = glasnost_convert::import(&mut vfs, &options).await;
        let resolved = glasnost_rules::resolve_ruleset(
            Some((import.tree, import.provenance)),
            &Layers::PLAY_FIXES.sources(),
        )
        .expect("resolve the play layer");
        let rules = Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash));
        let (country, _) = rules
            .country_names
            .iter()
            .zip(&rules.countries)
            .find(|(n, c)| !c.passive && !matches!(n.as_str(), load::NEUTRAL | load::SPECIAL))
            .expect("a playable country");
        let kind = ArtKind::Infantry;
        let registry = &import.outcome.registries[&kind];
        let mut survey = Survey::default();
        for u in &rules.infantry {
            let index = registry
                .iter()
                .position(|t| glasnost_ini::value::type_name_eq(&t.name, u.name.as_bytes()))
                .expect("registered infantry");
            let sprite = import
                .arts
                .get(&(kind, index))
                .and_then(|art| art.sprite.as_ref());
            let Some(file) = sprite.and_then(|s| vfs.resolve_bytes(s)) else {
                survey.missing += 1;
                assert!(
                    u.tech_level < 0 && !u.allowed_to_start,
                    "playable infantry lacks a sprite"
                );
                continue;
            };
            let data = vfs
                .read_resolved(&file)
                .await
                .expect("read infantry sprite");
            check_sheet(
                &Shp::parse(&data).expect("parse infantry sprite"),
                u,
                &mut survey,
            );
            for direction in STEPS {
                match u.locomotor {
                    Locomotor::Walk => survey.marches += 1,
                    Locomotor::Jump => survey.flights += 1,
                    Locomotor::Teleport => survey.teleports += 1,
                    _ => continue,
                }
                travel(&rules, u, country, direction);
            }
        }
        assert!(survey.marches > 0);
        eprintln!(
            "{} sheets, {} unavailable, {} entries across {} actions, {} outside body, {} with empty frames, {} with repeated poses, {} marches, {} flights, {} teleports",
            survey.sheets,
            survey.missing,
            survey.sequences,
            survey.actions.len(),
            survey.outside,
            survey.empty,
            survey.repeated,
            survey.marches,
            survey.flights,
            survey.teleports,
        );
    });
}
