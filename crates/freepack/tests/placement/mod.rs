//! Check the finished sprites against their models and the positions the
//! imported rules use in a match.

use super::{files, imported, support};
use glasnost_fmt::{hva::Hva, shp::Shp, vxl::Vxl};
use glasnost_render::{
    projection::{height_lift, project, project_lifted},
    voxel::{self, VoxelModel, VoxelQuirks},
};
use glasnost_sim::{
    combat::{
        position::{fire_point, pixel_to_leptons},
        shotanim,
    },
    mind,
    rules::{SimRules, UnitRules},
    testkit,
    turning::Turning,
    walk,
    world::World,
};
use glasnost_vfs::theater::Theater;
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

fn game() -> World {
    static RULES: OnceLock<Arc<SimRules>> = OnceLock::new();
    let rules = RULES.get_or_init(|| {
        let game = imported(Theater::Temperate);
        let r = glasnost_rules::resolve_ruleset(Some((game.tree, game.provenance)), &[]).unwrap();
        Arc::new(SimRules::new(&r.ruleset, &r.sim_rules_hash))
    });
    support::arena(rules.clone())
}

fn sprite(name: &str) -> Shp<'static> {
    Shp::parse(&files()[&format!("{}.shp", name.to_lowercase())]).unwrap()
}

fn model(name: &str, quirks: &VoxelQuirks) -> Option<VoxelModel> {
    let name = name.to_lowercase();
    let vxl = Vxl::parse(files().get(&format!("{name}.vxl"))?).unwrap();
    let hva = Hva::parse(&files()[&format!("{name}.hva")]).unwrap();
    Some(VoxelModel::new(&vxl, Some(&hva), quirks))
}

/// Nontransparent pixels relative to the centre, after decoding the trimmed frame.
fn pixels(sprite: &Shp, frame: usize) -> Vec<(i32, i32)> {
    let image = sprite.decode_on_canvas(frame).unwrap();
    let (w, h) = (image.width() as i32, image.height() as i32);
    image
        .pixels()
        .iter()
        .enumerate()
        .filter(|(_, c)| **c != 0)
        .map(|(i, _)| (i as i32 % w - w / 2, i as i32 / w - h / 2))
        .collect()
}

fn touches(pixels: &[(i32, i32)], (x, y): (i32, i32), radius: i32) -> bool {
    pixels
        .iter()
        .any(|&(u, v)| (x - u).abs() <= radius && (y - v).abs() <= radius)
}

// spec: S-0107 claims 2-3 (facing, sequence frames), S-0601 claims 17-18
// The same block can be used by more than one sequence. The death
// blocks (including the free-fall tumble) don't carry a control ring.
fn active_frames(unit: &UnitRules, facing: i32) -> BTreeSet<usize> {
    let mut frames = BTreeSet::new();
    for (key, seq) in &unit.sequences {
        if key.starts_with("die_") || key == "tumble" {
            continue;
        }
        let start = seq.start + seq.multiplier * (7 - facing);
        frames.extend((start..start + seq.count).map(|i| i as usize));
    }
    frames
}

/// The writer trims each frame around its opaque pixels. Leave a
/// margin for raised weapons, shadows and the peaks of explosions.
// spec: S-0107 (body and shadow frames), S-0109 (effect sprites)
#[test]
fn infantry_and_effects_fit_their_canvases() {
    let world = game();
    let figures = world.rules().infantry.iter().map(|u| u.name.clone());
    let effects = glasnost_freepack::rules::animations().map(|(name, _)| name);
    for name in figures.chain(effects) {
        let art = sprite(&name);
        // Lightning enters from above the frame.
        let bolt = matches!(name.as_str(), "BOLT1" | "BOLT2");
        for (i, f) in art.frames.iter().enumerate().filter(|(_, f)| !f.is_empty()) {
            assert!(
                f.x > 0
                    && (f.y > 0 || bolt)
                    && f.x + f.width < art.width
                    && f.y + f.height < art.height,
                "{name} frame {i} reaches the edge"
            );
        }
    }
}

// spec: S-0520 claim 11 (animation height), S-0101 F2 (height lift)
#[test]
fn crate_light_spreads_across_the_ground() {
    let floor = height_lift(200);
    for &(name, _) in glasnost_freepack::rules::ANIMATIONS {
        if name.starts_with("PW") {
            let first = pixels(&sprite(name), 0);
            assert!(
                touches(&first, (-5, floor), 1) && touches(&first, (5, floor), 1),
                "{name}"
            );
        }
    }
}

// spec: S-0522 claim 18 (attached parachute), S-0107 (parachute pose)
#[test]
fn parachutes_clear_the_gear_and_reach_the_harness() {
    let world = game();
    let chute = sprite("PARACH");
    for i in 0..chute.frames.len() {
        let frame = chute.decode_on_canvas(i).unwrap();
        // Fabric fills more than half the canopy's span. Below the
        // fabric there are only the eight thin suspension lines.
        let hem = frame
            .pixels()
            .chunks_exact(chute.width as usize)
            .rposition(|row| row.iter().filter(|&&c| c != 0).count() >= 20)
            .unwrap() as i32
            - i32::from(chute.height) / 2;
        let lines = pixels(&chute, i);
        let bottom = lines.iter().map(|&(_, y)| y).max().unwrap();
        for unit in &world.rules().infantry {
            let body = pixels(
                &sprite(&unit.name),
                unit.sequences["parachute"].start as usize,
            );
            assert!(
                body.iter().all(|&(_, y)| y > hem),
                "{} hits canopy {i}",
                unit.name
            );
            for side in [-1, 1] {
                assert!(
                    lines.iter().any(|&(x, y)| {
                        x * side > 0 && y >= bottom - 1 && y < -14 && touches(&body, (x, y), 1)
                    }),
                    "{} misses cord on side {side} frame {i}",
                    unit.name
                );
            }
        }
    }
}

/// The same stream must reach the Gleaner's brushes, the Hauler's teeth
/// and the Grazer's nozzle, with chips still visible outside each body.
// spec: S-0402 claim 5a, F8 (reverse rows, anchor 30 leptons ahead),
// S-0208 F3 (same step as F8), S-0101 F1–2 (projection), S-0105 claim 3 (body heading)
#[test]
fn ore_reaches_each_intake_in_every_facing() {
    let ore = sprite("OREGATH");
    assert_eq!(ore.frames.len(), 8 * 15);
    let quirks = VoxelQuirks::default();
    let world = game();
    let rules = world.rules();
    // Distance ahead and height at the intake, in the scaled models.
    for (name, reach, height) in [
        ("meglean", 211, 20),
        ("kihaul", 212, 26),
        ("vcgraze", 221, 19),
    ] {
        let model = model(name, &quirks).unwrap();
        for q in 0..8 {
            let facing = (8192 * q) as u16;
            let ahead =
                |d| walk::step_point(0, 0, facing, d, rules.quirks.table_direction, rules.mode);
            let (x, y) = ahead(30);
            let (dx, dy) = project(x, y);
            let (x, y) = ahead(reach);
            let (u, v) = project_lifted(x, y, height);
            let pose = voxel::vehicle_parts(facing, 0, 0, voxel::ELEVATION_LEVEL, &quirks);
            let hull = voxel::draw_model(&model, 0, &pose.body, None, false, &quirks).unwrap();
            for frame in 15 * (7 - q)..15 * (8 - q) {
                let chips = pixels(&ore, frame);
                assert!(
                    touches(&chips, (u - dx, v - dy), 3),
                    "{name} misses at frame {frame}"
                );
                let visible = chips.iter().any(|&(x, y)| {
                    hull.at_screen((x + dx).into(), (y + dy).into())
                        .unwrap_or(0)
                        == 0
                });
                assert!(visible, "{name} hides all ore at frame {frame}");
            }
        }
    }
}

/// A stance change cannot be interrupted. A shot due while it is playing
/// still uses the same muzzle. The two projections can round a pixel apart.
// spec: S-0107 claims 2, 3, 6, 8, 11 (facing, completion and shot stage), S-0313 claims 1-3
#[test]
fn infantry_fire_from_their_weapons_in_both_stances() {
    let mut world = game();
    let at = testkit::mid(support::SIZE, 0, 0);
    for unit in &world.rules_arc().infantry {
        let name = &unit.name;
        if unit.combat.slots.iter().all(Option::is_none) {
            continue;
        }
        let art = sprite(name);
        let id = testkit::spawn(&mut world, unit.kind, name, 0, at, 0);
        let p = world.obj(id).unwrap().pos;
        let [up, prone, ..] = unit.raw.fire_frames.unwrap();
        for q in 0..8 {
            for (key, stage) in [
                ("fire_standing", up),
                ("fire_prone", prone),
                ("go_prone", prone),
                ("get_up", up),
            ] {
                let seq = &unit.sequences[key];
                assert!(stage < seq.count, "{name} finishes {key} before the shot");
                let frame = seq.start + seq.multiplier * (7 - q) + stage;
                let image = pixels(&art, frame as usize);
                for (slot, weapon) in unit.combat.slots.iter().enumerate() {
                    let Some(weapon) = weapon else { continue };
                    // Four 32-step bearings share a body. The first can
                    // choose either of two directional flashes.
                    // spec: S-0107 F2, S-0313 F2, S-0301 F7
                    for turn in [-5120, -4096, -2048, 0, 2048] {
                        let facing = (q * 8192 + turn) as u16;
                        world.obj_mut(id).unwrap().body = Turning::at(facing);
                        let a = fire_point(&world, id, slot, 0);
                        let (x, y) = project_lifted(a.x - p.x, a.y - p.y, a.z - p.z);
                        if turn == 0 {
                            assert!(
                                touches(&image, (x, y), 1),
                                "{name} frame {frame} slot {slot} at ({x}, {y})"
                            );
                        }
                        let effect = shotanim::choose(&world, id, *weapon).unwrap();
                        let flash = pixels(&sprite(&effect), 0);
                        assert!(
                            flash
                                .iter()
                                .any(|&(u, v)| touches(&image, (x + u, y + v), 1)),
                            "{name} frame {frame} facing {facing} detached {effect}"
                        );
                    }
                }
            }
        }
    }
}

// spec: S-0313 claim 6, F3 (one muzzle point per occupant)
#[test]
fn each_occupant_fires_from_the_building() {
    let world = game();
    for b in &world.rules().buildings {
        let n = b.building.max_occupants;
        if n <= 0 {
            continue;
        }
        let points = &b.building.garrison_muzzles;
        assert_eq!(
            points.iter().collect::<BTreeSet<_>>().len(),
            n as usize,
            "{}",
            b.name
        );
        let body = pixels(&sprite(&b.name), 0);
        let occupied = pixels(&sprite(&b.name), 2);
        for &[u, v] in points {
            let (dx, dy) = pixel_to_leptons(&world, u, v);
            let (x, y) = project(dx, dy);
            assert!(
                body.contains(&(x, y)),
                "{} fires into space at ({x}, {y})",
                b.name
            );
            assert!(
                occupied.contains(&(x, y)),
                "{} occupied frame fires into space at ({x}, {y})",
                b.name
            );
        }
    }
}

// spec: S-0601 claim 17, F5 (link origins)
#[test]
fn control_links_follow_the_cantors_torso() {
    let mut world = game();
    let at = testkit::mid(support::SIZE, 0, 0);
    let id = testkit::spawn(
        &mut world,
        glasnost_sim::rules::Kind::Infantry,
        "VCCANTOR",
        0,
        at,
        0,
    );
    let cantor = world.obj(id).unwrap();
    let p = cantor.pos;
    let art = sprite("VCCANTOR");
    let rules = world.rules_arc();
    let unit = &rules.infantry[cantor.type_index as usize];
    for q in 0..8 {
        world.obj_mut(id).unwrap().body = Turning::at((q * 8192) as u16);
        let sources: [_; mind::ANCHORS] = std::array::from_fn(|i| {
            let a = mind::anchor(&world, id, i);
            project_lifted(a.x - p.x, a.y - p.y, a.z - p.z)
        });
        for frame in active_frames(unit, q) {
            let body = pixels(&art, frame);
            for source in sources {
                assert!(
                    source.1 < -12 && touches(&body, source, 1),
                    "frame {frame} facing {q} at {source:?}"
                );
            }
        }
    }
}

// spec: S-0601 claim 18 (mobile control rings), S-0101 F2 (height lift),
// S-0105 claims 3, 4, 6, 8, 42 (independent turret facing and bank)
#[test]
fn control_rings_clear_helmets_and_equipment() {
    let world = game();
    let r = world.rules();
    let ring = sprite("PSYLINK");
    let bottom = (0..ring.frames.len())
        .flat_map(|f| pixels(&ring, f))
        .map(|(_, y)| y)
        .max()
        .unwrap();
    for unit in &r.infantry {
        let art = sprite(&unit.name);
        let y = bottom - height_lift(unit.combat.ring_height);
        for frame in (0..8).flat_map(|q| active_frames(unit, q)) {
            assert!(
                i32::from(art.frames[frame].y) - i32::from(art.height) / 2 > y,
                "{} frame {frame}",
                unit.name
            );
        }
    }
    let quirks = VoxelQuirks::default();
    let ini = std::str::from_utf8(&files()["rulesmd.ini"]).unwrap();
    for unit in r.vehicles.iter().chain(&r.aircraft) {
        let name = &unit.name;
        let y = bottom - height_lift(unit.combat.ring_height);
        let body = model(name, &quirks).unwrap();
        let turret = model(&format!("{name}TUR"), &quirks);
        let barrel = model(&format!("{name}BARL"), &quirks);
        let check = |part, at, f| {
            let hull = voxel::draw_model(part, 0, &at, None, false, &quirks).unwrap();
            assert!(
                hull.opaque()
                    .into_iter()
                    .all(|([_, v], _)| v > i64::from(y)),
                "{name} facing {f}"
            );
        };
        for q in 0..8 {
            let f = (8192 * q) as u16;
            let pivot = unit.combat.turret_offset;
            let pose = |hull| voxel::vehicle_parts(hull, f, pivot, voxel::ELEVATION_LEVEL, &quirks);
            check(&body, pose(f).body, f);
            // Hold the pivot as far up the screen as possible and turn
            // the turret independently, including over the rear deck.
            let rotated = pose(if pivot < 0 { 24576 } else { 57344 });
            if let Some(turret) = &turret {
                check(turret, rotated.turret, f);
            }
            if let Some(barrel) = &barrel {
                check(barrel, rotated.barrel, f);
            }
        }
        if unit.kind == glasnost_sim::rules::Kind::Aircraft {
            for turn in [-1, 1] {
                let attitude = support::flight(ini, name, turn);
                for step in 0..32 {
                    let f = (2048 * step) as u16;
                    check(
                        &body,
                        voxel::flying_body_pose(f, &attitude, &quirks).body,
                        f,
                    );
                }
            }
        }
    }
}
