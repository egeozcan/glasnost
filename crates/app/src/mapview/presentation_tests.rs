//! Synthetic live-scene regressions for presentation changes between ticks.
use super::super::{
    build,
    live_tests::with_deployers,
    mod_vfx_play::{ModVfxPlayer, VfxTierCaps},
    model_anim, tests, watch,
};
use super::*;
use crate::art::GpuDegradeTier;
use crate::game::mod_package::ProviderId;
use crate::game::mod_tileset::{Biome, PropSpec, TerrainLayer, TerrainMode, TerrainRole};
use crate::game::mod_vfx::{
    BlendMode, CompiledHook, CompiledTagRule, DecalEndMode, DecalFrameSelect, DecalId, DecalSpec,
    HookAnchor, HookEvent, ModVfx, StatusId, StatusOverlaySpec, StatusStyleSpec, TagPredicate,
    VfxSpriteSheet,
};
use crate::settings::VfxQuality;
use glasnost_fmt::image::{IndexedImage, Rgb8};
use glasnost_ini::Document;
use glasnost_render::compose::{DepthTest, Paint, Shade};
use glasnost_render::palette::{PaletteQuirks, PaletteState};
use glasnost_render::scene::{Filter, Group, View};
use glasnost_sim::econ::shroud;
use glasnost_sim::testkit;
use glasnost_sim::world::{Pos, Target};
use image::{Rgba, RgbaImage};

const SIDE: i32 = 24;

fn cell(x: i32, y: i32) -> CellXY {
    testkit::mid(SIDE, x, y)
}

fn with_scene(
    map: &glasnost_map::Map,
    world: World,
    biome: Option<Biome>,
    edit: impl FnOnce(&mut glasnost_convert::Import, &mut build::Assets),
    check: impl FnOnce(&mut Live, &Inputs<'_>, &mut Scene),
) {
    with_scene_art(map, world, biome, "", edit, check);
}

fn with_scene_art(
    map: &glasnost_map::Map,
    world: World,
    biome: Option<Biome>,
    art: &str,
    edit: impl FnOnce(&mut glasnost_convert::Import, &mut build::Assets),
    check: impl FnOnce(&mut Live, &Inputs<'_>, &mut Scene),
) {
    let rules_text = tests::RULES
        .replace("CARX", "CART")
        .replace("HUTX", "TOWER")
        .replace(
            "1=MINEX",
            "1=MINEX\n2=ONLYX\n[TREEX]\nIsAnimated=yes\n[ONLYX]\nIsAnimated=yes",
        )
        + "\n[AircraftTypes]\n1=JET\n[CART]\nFireAngle=20\n";
    let (mut import, catalogue, mut assets) = tests::context_with(&rules_text);
    edit(&mut import, &mut assets);
    let mut palettes = PaletteState::at_program_start(None, None, PaletteQuirks::default());
    palettes.tile.colors[7] = Rgb8::new(101, 101, 101);
    let rules = world.rules_arc();
    let inputs = Inputs {
        map,
        import: &import,
        catalogue: &catalogue,
        palettes: &palettes,
        assets: &assets,
        options: &Options::default(),
        cells: Some(&map.cells),
        rules: Some(&rules),
    };
    let (mut built, painter) = build::build_parts_with_biome(
        &inputs,
        true,
        voxel::VoxelCanvas::new(),
        Arc::new(Document::parse(
            art.as_bytes(),
            Default::default(),
            &mut Vec::new(),
        )),
        biome.map(Arc::new),
    );
    let mut live = Live::new(
        &inputs,
        &mut built,
        painter,
        (world, rules.clone(), testkit::setup(3), Vec::new()),
    );
    check(&mut live, &inputs, &mut built.scene);
}

fn sheet() -> VfxSpriteSheet {
    VfxSpriteSheet {
        file: "mark.png".into(),
        image: Arc::new(RgbaImage::from_pixel(4, 4, Rgba([200, 80, 90, 255]))),
        sheet_id: 0,
        columns: 1,
        rows: 1,
        scale: 1,
        physical_size: (4, 4),
        logical_size: (4, 4),
        offset: [0; 2],
    }
}

fn install_overlay(live: &mut Live) {
    install_overlay_sheet(live, sheet());
}

fn install_overlay_sheet(live: &mut Live, sheet: VfxSpriteSheet) {
    let mut vfx = ModVfx::default();
    vfx.statuses.push(StatusStyleSpec {
        priority: 1,
        tint: None,
        translucency: None,
        overlay: Some(StatusOverlaySpec { sheet, fps: 1.0 }),
    });
    vfx.tag_rules.push(CompiledTagRule {
        status: StatusId(0),
        when: TagPredicate {
            unit_types: vec!["CART".into(), "TOWER".into()],
            state: None,
            health_below_pct: None,
            speed_below_pct: None,
            speed_above_pct: None,
            firepower_above_pct: None,
            armour_above_pct: None,
        },
    });
    live.mod_vfx = ModVfxPlayer::new(Some(Arc::new(vfx)), VfxQuality::Low, Some(&live.rules));
    live.set_requested_vfx_quality(VfxQuality::Low);
}

fn overlays(live: &Live, scene: &Scene) -> Vec<(u32, u32)> {
    scene.items[live.effects_end..]
        .iter()
        .filter(|item| item.group == Group::Effects && scene.is_rgba(item.image))
        .map(|item| (item.object.unwrap(), item.image))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn install_sprite_package(live: &mut Live, size: (u32, u32), grid: (u32, u32), marks: &[Pos]) {
    use crate::game::mod_package::{ModPackage, layer_presentation_content};
    use serde_json::json;
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    let sheet = json!({"file":"marks.png","columns":grid.0,"rows":grid.1,"scale":1});
    let mut decal = sheet.clone();
    decal["lifetime_ms"] = json!(0);
    decal["offset"] = json!([7, -3]);
    let vfx = json!({
        "schema": 1,
        "decals": {"mark": decal},
        "particles": {"spark": {"count": 1, "lifetime_ms": [500, 500], "sprite": sheet}},
        "statuses": {"marked": {"overlay": sheet}},
        "tag_rules": [{"tag":"marked","when":{"unit_types":["CART"]}}],
        "hooks": [
            {"on":"anim","target":"STAMP","decals":["mark"]},
            {"on":"anim","target":"BURST","particles":["spark"]}
        ]
    });
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        (
            "mod.json",
            br#"{"schema":1,"name":"Marks","client_only":true,"vfx":"vfx.json"}"#.to_vec(),
        ),
        ("vfx.json", vfx.to_string().into_bytes()),
        (
            "marks.png",
            crate::art::tests::png(size.0, size.1, [190, 80, 20, 255]),
        ),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&data).unwrap();
    }
    let package = ModPackage::parse(&zip.finish().unwrap().into_inner()).unwrap();
    let (content, warnings) = layer_presentation_content(
        None,
        &[Arc::new(package)],
        glasnost_mapgen::Pack::Free,
        VfxQuality::Low,
        false,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    live.mod_vfx = ModVfxPlayer::new(content.vfx, VfxQuality::Low, Some(&live.rules));
    live.set_requested_vfx_quality(VfxQuality::Low);
    let anim = |name: &str, pos| Effect::Anim {
        name: name.into(),
        pos,
        delay: None,
        reverse: false,
        z_adjust: None,
        id: None,
    };
    let mut effects: Vec<_> = marks.iter().map(|&p| anim("STAMP", p)).collect();
    effects.push(anim("BURST", *marks.last().unwrap()));
    live.mod_vfx.take_effects(
        &live.world,
        &effects,
        &model_anim::TickEffectIndex::build(&effects),
        &vec![model_anim::DeployAnimSource::Unrelated; effects.len()],
        50.0,
        live.view_mode,
        None,
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn assert_sprite_consumers(live: &Live, scene: &Scene, side: u32) {
    assert_eq!(live.decal_splice_len, 1);
    let particles: Vec<_> = scene.items[live.objects_end..live.effects_end]
        .iter()
        .filter(|item| item.group == Group::Effects && scene.is_rgba(item.image))
        .collect();
    assert_eq!(particles.len(), 1);
    let status = overlays(live, scene);
    assert_eq!(status.len(), 1);
    for image in [
        scene.items[live.decal_splice_at].image,
        particles[0].image,
        status[0].1,
    ] {
        assert_eq!(scene.logical_size(image), (side, side));
        assert_eq!(
            crate::art::tests::rgba_pixels(scene, image)[0],
            [190, 80, 20, 255]
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn large_scale_one_package_draws_decal_particle_and_overlay() {
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let at = cell(0, 0);
    testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, at, 0);
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, inputs, scene| {
            install_sprite_package(live, (1536, 1024), (6, 4), &[Pos::centre(at, 0)]);
            live.redraw(inputs, scene);
            assert_sprite_consumers(live, scene, 256);
        },
    );
}

/// spec: S-0101 F1. The two viewports do not overlap even with scroll padding.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn low_offscreen_decals_leave_budget_and_rebuild_the_splice_on_paused_pan() {
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let near = Pos::centre(cell(14, -4), 0);
    let far = Pos::centre(cell(-14, 4), 0);
    testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, near.cell(), 0);
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, inputs, scene| {
            let cap = VfxTierCaps::of(VfxQuality::Low).sprite_draws;
            assert_eq!(cap, 24);
            let mut marks = vec![far; cap];
            marks.push(near);
            let base_len = scene.cell_pass_len;
            install_sprite_package(live, (4, 4), (1, 1), &marks);
            let pan = |live: &mut Live, scene: &mut Scene, pos: Pos| {
                let (x, y) = project_lifted(pos.x, pos.y, pos.z);
                let revision = scene.cell_pass_rev;
                live.battlefield = Some(((x - 32, y - 32), (64, 64)));
                assert!(live.objects_view_stale() || live.drawn_view.is_none());
                live.redraw(inputs, scene);
                assert_ne!(scene.cell_pass_rev, revision);
                assert_eq!(scene.cell_pass_len, base_len + live.decal_splice_len);
                let start = live.decal_splice_at;
                assert!(
                    scene.items[start..start + live.decal_splice_len]
                        .iter()
                        .all(|i| (i.x, i.y) == (x + 5, y - 5))
                );
            };
            pan(live, scene, near);
            assert_sprite_consumers(live, scene, 4);
            pan(live, scene, far);
            assert_eq!(live.decal_splice_len, cap);
            pan(live, scene, near);
            assert_sprite_consumers(live, scene, 4);
        },
    );
}

#[test]
fn watch_switch_and_seek_replace_the_committed_decal_prefix() {
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let firer = testkit::spawn(&mut world, SimKind::Vehicle, "CART", 1, cell(-8, 0), 0);
    let house = HouseId(0);
    let point = Pos::centre(cell(0, 0), 0);
    shroud::area_reveal(&mut world, house, point, 4);
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, inputs, scene| {
            let mut vfx = ModVfx::default();
            let name = live.rules.combat.weapons[0].name.to_ascii_uppercase();
            vfx.decals.push(DecalSpec {
                id: "mark".into(),
                sheet: sheet(),
                frame_select: DecalFrameSelect::Random,
                fps: 1.0,
                end_mode: DecalEndMode::Hold,
                lifetime_ms: 0,
                fade_ms: 0,
                blend: BlendMode::Alpha,
                provider: ProviderId::Loose,
            });
            vfx.hooks.push(CompiledHook {
                on: HookEvent::Weapon,
                target: Some(name.clone()),
                particles: vec![],
                beams: vec![],
                decals: vec![DecalId(0)],
                anchor: HookAnchor::Target,
                apply_status: None,
                health_below_pct: 50,
                delay_ms: 0,
                provider: ProviderId::Loose,
            });
            vfx.hook_index.insert((HookEvent::Weapon, Some(name)), 0);
            live.mod_vfx =
                ModVfxPlayer::new(Some(Arc::new(vfx)), VfxQuality::High, Some(&live.rules));
            let base_len = scene.cell_pass_len;
            assert!(base_len > 0);
            let spawn = |live: &mut Live, scene: &mut Scene| {
                let effects = [Effect::Shot {
                    firer,
                    weapon: 0,
                    from: live.world.obj(firer).unwrap().pos,
                    report: 0,
                    gattling: false,
                    target: Target::Cell(point.cell()),
                }];
                live.mod_vfx.take_effects(
                    &live.world,
                    &effects,
                    &model_anim::TickEffectIndex::build(&effects),
                    &[model_anim::DeployAnimSource::Unrelated],
                    50.0,
                    live.view_mode,
                    None,
                );
                live.redraw(inputs, scene);
                assert_eq!(scene.cell_pass_len, base_len + 1);
                scene.items[live.decal_splice_at].image
            };
            let check = |live: &Live, scene: &Scene, previous, image| {
                assert_ne!(scene.cell_pass_rev, previous);
                assert_eq!(live.cell_pass_len, base_len);
                assert_eq!(scene.cell_pass_len, base_len);
                assert_eq!(live.decal_splice_len, 0);
                assert!(
                    !scene.items[..scene.cell_pass_len]
                        .iter()
                        .any(|item| item.image == image)
                );
            };
            let image = spawn(live, scene);
            let rev = scene.cell_pass_rev;
            let sight = watch::Sight::new(&live.world, house, false);
            assert!(sight.clear(&live.world, point.cell()));
            assert!(!sight.visible(&live.world, firer));
            live.set_watch_sight(Some(sight));
            live.redraw(inputs, scene);
            check(live, scene, rev, image);
            live.set_watch_sight(None);
            live.redraw(inputs, scene);
            live.world.tick += 1;
            let image = spawn(live, scene);
            let rev = scene.cell_pass_rev;
            live.world.tick -= 1;
            live.resume();
            live.redraw(inputs, scene);
            check(live, scene, rev, image);

            // A bad splice count alone must never keep the renderer's cached prefix.
            let rev = scene.cell_pass_rev;
            live.decal_splice_len = 1;
            live.redraw(inputs, scene);
            check(live, scene, rev, image);
        },
    );
}

/// spec: S-0108 claims 2, 3, 7 and 9. The negative idle index still
/// admits shadow frame 1. Damage advances the body to frame 0.
#[test]
fn building_status_requires_a_body_on_full_and_status_redraws() {
    for bib_only in [false, true] {
        let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        let id = testkit::spawn(&mut world, SimKind::Building, "TOWER", 0, cell(0, 0), 0);
        let art = tests::ART.replace("AnimIdle=1,1,0", "AnimIdle=-1,1,0");
        with_scene_art(
            &testkit::empty_map(SIDE),
            world,
            None,
            &art,
            |_, assets| {
                if bib_only {
                    assets.set(b"hutx.shp", None);
                }
            },
            |live, inputs, scene| {
                install_overlay(live);
                let check = |live: &mut Live, scene: &mut Scene, expected: &[Group]| {
                    live.redraw(inputs, scene);
                    let groups: Vec<_> = scene.items[..live.objects_end]
                        .iter()
                        .filter(|item| item.object == Some(sim_code(id)))
                        .map(|item| item.group)
                        .collect();
                    assert_eq!(groups, expected);
                    let body = expected.contains(&Group::Buildings);
                    assert_eq!(live.drawn_body_ids.contains(&id), body);
                    assert_eq!(overlays(live, scene).len(), usize::from(body));
                    live.redraw_status(inputs, scene);
                    assert_eq!(overlays(live, scene).len(), usize::from(body));
                };
                if !bib_only {
                    check(live, scene, &[Group::Shadows]);
                }
                live.world.obj_mut(id).unwrap().health = 128;
                if bib_only {
                    check(live, scene, &[Group::Bibs]);
                } else {
                    check(
                        live,
                        scene,
                        &[Group::Buildings, Group::Shadows, Group::Bibs],
                    );
                }
            },
        );
    }
}

/// spec: S-0102 claims 21 and 22, S-0301 claim 24. A displaced body
/// misses the padded view while its shadow or a target line still intersects it.
#[test]
fn mobile_shadow_or_target_line_cannot_admit_a_status_overlay() {
    use glasnost_fmt::shp::{ShpWriter, WriteFrame};
    for line in [false, true] {
        let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        let id = testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, cell(0, 0), 0);
        world.obj_mut(id).unwrap().target = Some(Target::Cell(cell(2, 0)));
        with_scene(
            &testkit::empty_map(SIDE),
            world,
            None,
            |_, assets| {
                let frame = |x| WriteFrame {
                    x,
                    y: 0,
                    image: IndexedImage::new(2, 2, vec![1; 4]).unwrap(),
                    compression: 1,
                };
                assets.insert(
                    b"carx.shp",
                    ShpWriter {
                        width: 1024,
                        height: 2,
                        frames: vec![frame(0), frame(if line { 0 } else { 512 })],
                    }
                    .write(),
                );
                assets.insert(combat::OVERLAY_PALETTE, vec![1; 768]);
            },
            |live, inputs, scene| {
                install_overlay(live);
                if line {
                    live.target_lines
                        .insert(id, (live.shown_tick(), Some(HouseId(0))));
                }
                let pos = live.world.reference_point(id);
                let (x, y) = project_lifted(pos.x, pos.y, pos.z);
                live.battlefield = Some(((x - 16, y - 16), (32, 32)));
                live.redraw(inputs, scene);
                let visible_group = if line { Group::Effects } else { Group::Shadows };
                let objects = &scene.items[scene.cell_pass_len..live.objects_end];
                assert!(objects.iter().any(|i| i.group == visible_group
                    && live.meets_drawn_view(scene, std::slice::from_ref(i))));
                assert!(!live.drawn_body_ids.contains(&id));
                assert!(overlays(live, scene).is_empty());
                live.redraw_status(inputs, scene);
                assert!(overlays(live, scene).is_empty());
                live.battlefield = None;
                live.redraw(inputs, scene);
                assert_eq!(overlays(live, scene).len(), 1);
            },
        );
    }
}

/// spec: S-0102 claims 21 and 22, S-0104 claim 6. The shadow has ink
/// even when the admitted body is blank. A transparent replacement must
/// still take precedence over the nonempty indexed body.
#[test]
fn mobile_status_requires_body_coverage_on_full_and_status_redraws() {
    use glasnost_fmt::shp::{ShpWriter, WriteFrame};
    for (replacement, covered) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        let id = testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, cell(0, 0), 0);
        with_scene(
            &testkit::empty_map(SIDE),
            world,
            None,
            |_, assets| {
                let frame = |pixels| WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(2, 2, pixels).unwrap(),
                    compression: 1,
                };
                let body = if replacement {
                    let mut pixels = RgbaImage::from_pixel(2, 2, Rgba([11, 22, 33, 0]));
                    if covered {
                        pixels.put_pixel(1, 1, Rgba([11, 22, 33, 128]));
                    }
                    let sheet = crate::art::EffectGrid::new("car.png".into(), 1, 1, [0; 2], 1)
                        .with_decoded(Arc::new(pixels), 1)
                        .unwrap();
                    assets.modern.sprites.insert(b"CARX.SHP".to_vec(), sheet);
                    vec![1; 4]
                } else {
                    vec![0, 0, 0, u8::from(covered)]
                };
                assets.insert(
                    b"carx.shp",
                    ShpWriter {
                        width: 2,
                        height: 2,
                        frames: vec![frame(body), frame(vec![1; 4])],
                    }
                    .write(),
                );
            },
            |live, inputs, scene| {
                install_overlay(live);
                let pos = live.world.reference_point(id);
                let (x, y) = project_lifted(pos.x, pos.y, pos.z);
                live.battlefield = Some(((x - 16, y - 16), (32, 32)));
                live.redraw(inputs, scene);
                let objects = &scene.items[scene.cell_pass_len..live.objects_end];
                let body = objects.iter().find(|i| i.group == Group::Vehicles).unwrap();
                assert_eq!(scene.is_rgba(body.image), replacement);
                assert!(objects.iter().any(|i| i.group == Group::Shadows));
                assert_eq!(live.drawn_body_ids.contains(&id), covered);
                assert_eq!(overlays(live, scene).len(), usize::from(covered));
                live.redraw_status(inputs, scene);
                assert_eq!(overlays(live, scene).len(), usize::from(covered));
            },
        );
    }
}

/// spec: S-0111 claims 1 and 18, S-0516 claims 28 and 37.
#[test]
fn overlay_only_rookie_and_building_ignore_selection_and_hover() {
    use glasnost_sim::cloak::disguise::{Disguise, DisguiseAs};
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let unit = testkit::spawn(&mut world, SimKind::Vehicle, "CART", 1, cell(-2, 0), 0);
    let building = testkit::spawn(&mut world, SimKind::Building, "TOWER", 0, cell(2, 0), 0);
    shroud::area_reveal(&mut world, HouseId(0), Pos::centre(cell(0, 0), 0), 6);
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, inputs, scene| {
            install_overlay(live);
            live.set_local_viewer(HouseId(0));
            live.redraw(inputs, scene);
            let expected = vec![sim_code(unit), sim_code(building)];
            for (marks, hover) in [
                (vec![], None),
                (vec![unit], Some(building)),
                (vec![building], Some(unit)),
                (vec![], None),
            ] {
                live.set_marks(&marks, hover);
                live.redraw_status(inputs, scene);
                assert_eq!(
                    overlays(live, scene)
                        .iter()
                        .map(|p| p.0)
                        .collect::<Vec<_>>(),
                    expected
                );
            }
            // spec: S-0110 claim 5, S-0111 claim 2. Like pips, custom badges
            // keep their colors across the shroud edge of an eligible body.
            let badge_image = overlays(live, scene)[0].1;
            let badge = scene.items[live.effects_end..]
                .iter()
                .find(|i| i.image == badge_image)
                .unwrap();
            let frame = scene.compose_lit(
                &View {
                    origin: (badge.x, badge.y),
                    size: (2, 1),
                    reference: 0,
                },
                &Filter::default(),
                &Default::default(),
                Some(vec![0, 127]),
            );
            let color = glasnost_render::compose::pack565(Rgb8::new(200, 80, 90));
            assert_eq!(frame.color, [color, color]);
            live.world.obj_mut(unit).unwrap().cloak.disguise = Some(Disguise {
                what: Some(DisguiseAs::Vehicle(0)),
                house: Some(HouseId(0)),
                since: 0,
            });
            live.redraw(inputs, scene);
            assert_eq!(overlays(live, scene).len(), 1);
            assert_eq!(overlays(live, scene)[0].0, sim_code(building));
            live.world.obj_mut(unit).unwrap().cloak.disguise = None;
            live.world.obj_mut(unit).unwrap().cloak.state =
                glasnost_sim::cloak::CloakState::Cloaked;
            live.redraw(inputs, scene);
            assert!(!live.drawn_body_ids.contains(&unit));
            assert_eq!(overlays(live, scene).len(), 1);
            live.redraw_status(inputs, scene);
            assert_eq!(overlays(live, scene)[0].0, sim_code(building));
            assert_eq!(overlays(live, scene).len(), 1);
            live.battlefield = Some(((3000, 3000), (64, 64)));
            live.redraw(inputs, scene);
            assert!(overlays(live, scene).is_empty());
        },
    );
}

#[test]
fn paused_status_redraws_share_one_fresh_low_quality_allowance_per_pass() {
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let cap = VfxTierCaps::of(VfxQuality::Low).sprite_draws;
    let ids: Vec<_> = (0..cap + 3)
        .map(|i| {
            testkit::spawn(
                &mut world,
                SimKind::Vehicle,
                "CART",
                0,
                cell((i % 6) as i32 - 3, (i / 6) as i32 - 2),
                0,
            )
        })
        .collect();
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, inputs, scene| {
            install_overlay(live);
            live.set_marks(&ids, None);
            live.redraw(inputs, scene);
            let expected = overlays(live, scene);
            assert_eq!(expected.len(), cap);
            for _ in 0..=cap {
                live.redraw_status(inputs, scene);
                assert_eq!(overlays(live, scene), expected);
            }
            live.redraw(inputs, scene);
            assert_eq!(overlays(live, scene), expected);
        },
    );
}

/// spec: S-0101 F1, S-0111 claims 1 and 17. All bodies qualify, but only
/// the last overlay intersects the padded battlefield before the pan.
#[test]
fn offset_overlays_leave_low_budget_for_visible_body_on_full_and_status_redraws() {
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let cap = VfxTierCaps::of(VfxQuality::Low).sprite_draws;
    assert_eq!(cap, 24);
    for i in 0..24 {
        let y = 2 + i / 3;
        let at = cell(y - 13 + i % 3, y); // screen x = 20, 50 or 80
        testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, at, 0);
    }
    let last = testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, cell(12, -1), 0);
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, inputs, scene| {
            install_overlay_sheet(
                live,
                VfxSpriteSheet {
                    image: Arc::new(RgbaImage::from_pixel(16, 16, Rgba([255; 4]))),
                    physical_size: (16, 16),
                    logical_size: (16, 16),
                    offset: [-512, 0],
                    ..sheet()
                },
            );
            let view = Some(((-410, 200), (1024, 1024)));
            let check = |live: &Live, scene: &Scene| {
                let drawn = overlays(live, scene);
                assert_eq!(drawn.len(), 1);
                assert_eq!(drawn[0].0, sim_code(last));
                let item = scene.items[live.effects_end..]
                    .iter()
                    .find(|i| i.image == drawn[0].1)
                    .unwrap();
                assert_eq!(item.x + 410 + 8, 288);
            };
            live.battlefield = view;
            live.redraw(inputs, scene);
            assert_eq!(live.drawn_body_ids.len(), cap + 1);
            check(live, scene);
            // Pan within the cached object pass. The first 24 overlays now
            // intersect the scroll margin and exhaust the allowance.
            live.battlefield = Some(((-610, 200), (1024, 1024)));
            assert!(!live.objects_view_stale());
            live.redraw_status(inputs, scene);
            let drawn = overlays(live, scene);
            assert_eq!(drawn.len(), cap);
            assert!(drawn.iter().all(|&(id, _)| id != sim_code(last)));
            live.battlefield = view;
            live.redraw_status(inputs, scene);
            check(live, scene);
        },
    );
}

/// spec: S-0102 claim 34, S-0110 claim 5. The same styled flag is packed for GPU draws.
#[test]
fn overlay_only_style_gates_protection_mask_at_zero_light() {
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let id = testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, cell(0, 0), 0);
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        |_, _| {},
        |live, _, _| {
            let mut scene = Scene::default();
            let image = scene.add_image(IndexedImage::new(2, 1, vec![1, 1]).unwrap());
            scene.add_row([0; 256]);
            let item = Item {
                image,
                x: 0,
                y: 0,
                test: DepthTest::Ignore,
                depth: combat::flat(),
                paint: Paint::Lit(Shade::new(0, 1, 1000).with_mask(0xf800)),
                group: Group::Vehicles,
                provisional: false,
                object: Some(sim_code(id)),
                stack: None,
            };
            let view = View {
                origin: (0, 0),
                size: (2, 1),
                reference: 0,
            };
            for styled in [false, true] {
                if styled {
                    install_overlay(live);
                }
                scene.items = vec![item];
                live.apply_cloak_and_style(id, &mut scene.items);
                let Paint::Lit(shade) = scene.items[0].paint else {
                    panic!("expected lit body")
                };
                assert_eq!(shade.styled, styled);
                assert_eq!(shade.mask, 0xf800);
                let frame = scene.compose_lit(
                    &view,
                    &Filter::default(),
                    &Default::default(),
                    Some(vec![0, 127]),
                );
                assert_eq!(frame.color, [if styled { 0 } else { 0xf800 }, 0xf800]);
            }
        },
    );
}

/// spec: S-0201 claims 16 and 17. An unfocused network client runs ticks
/// without either draw path. Compare first production with already known types.
#[test]
fn first_vehicle_and_building_keep_idle_and_attack_across_skipped_draws() {
    use crate::art::{ClipBinding, Model, ResolvedClip};

    let edit = |_: &mut glasnost_convert::Import, assets: &mut build::Assets| {
        let clip = |clip_idx, looping| {
            ClipBinding::Resolved(ResolvedClip {
                clip_idx,
                duration_sec: 0.8,
                duration_ms: 800.0,
                steps: 16,
                speed: 1.0,
                scale_with_speed: false,
                reference_speed: 1.0,
                looping,
            })
        };
        for (kind, id) in [(Kind::Vehicles, 1), (Kind::Buildings, 2)] {
            let mut model = Model::test_triangle(id);
            model.animations.idle = Some(clip(0, true));
            model.animations.attack = Some(clip(1, false));
            assets.modern.models.insert((kind, 0), model);
        }
    };
    let viewer = HouseId(0);
    let cases = [
        (SimKind::Vehicle, "CART", -2),
        (SimKind::Building, "TOWER", 2),
    ];
    for prebound in [true, false] {
        let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        if prebound {
            // Unplaced objects populate the initial type table without drawing.
            for (kind, name, _) in cases {
                let index = world.rules().index_of(kind, name).unwrap();
                glasnost_sim::objects::create(&mut world, kind, index, Some(viewer));
            }
        }
        shroud::area_reveal(&mut world, viewer, Pos::centre(cell(0, 0), 0), 6);
        with_scene(
            &testkit::empty_map(SIDE),
            world,
            None,
            edit,
            |live, inputs, scene| {
                live.setup.skirmish.network = true;
                live.world.game_speed = 3; // spec: S-0201 claim 17 (50 ms per tick)
                live.set_local_viewer(viewer);
                live.consume_policy_reset();
                // One idle and one firing instance of each newly produced type.
                let firers = cases.map(|(kind, name, x)| {
                    testkit::spawn(&mut live.world, kind, name, 0, cell(x, -2), 0);
                    testkit::spawn(&mut live.world, kind, name, 0, cell(x, 2), 0)
                });
                let shot_tick = 3u8;
                for elapsed in 0..=shot_tick + 2 {
                    if elapsed == shot_tick {
                        for firer in firers {
                            let from = live.world.obj(firer).unwrap().pos;
                            live.world.effects.push(Effect::Shot {
                                firer,
                                from,
                                weapon: 0,
                                report: 0,
                                gattling: false,
                                target: Target::Cell(cell(0, 0)),
                            });
                        }
                    }
                    live.world.tick += 1;
                    live.after_tick();
                    // Regain focus before the next tick, then advance without firing.
                    if elapsed <= shot_tick {
                        continue;
                    }
                    live.redraw(inputs, scene);
                    let idle = elapsed;
                    let attack = elapsed - shot_tick;
                    let mut poses: Vec<_> = live
                        .last_anim_sig
                        .iter()
                        .map(|k| (k.model_id, k.clip_idx, k.frame_step))
                        .collect();
                    poses.sort_unstable();
                    assert_eq!(
                        poses,
                        [(1, 0, idle), (1, 1, attack), (2, 0, idle), (2, 1, attack)],
                        "prebound={prebound}"
                    );
                }
            },
        );
    }
}

#[test]
fn bounded_admission_tracks_visible_poses_and_skips_hidden_ghosts() {
    use crate::art::{ClipBinding, Model, ResolvedClip};
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    let far = cell(-14, 4);
    let near = cell(14, -4);
    for (pos, heading) in [(far, 8192), (cell(-12, 4), 16384), (near, 32768)] {
        testkit::spawn(&mut world, SimKind::Vehicle, "CART", 0, pos, heading);
    }
    testkit::spawn(&mut world, SimKind::Building, "TOWER", 0, cell(0, 0), 0);
    let edit = |_: &mut glasnost_convert::Import, assets: &mut build::Assets| {
        let mut model = Model::test_triangle(1);
        let clip = |clip_idx| {
            ClipBinding::Resolved(ResolvedClip {
                clip_idx,
                duration_sec: 0.4,
                duration_ms: 400.0,
                steps: 8,
                speed: 1.0,
                scale_with_speed: false,
                reference_speed: 1.0,
                looping: true,
            })
        };
        model.animations.idle = Some(clip(0));
        model.animations.death = Some(clip(1));
        model.animations.r#move = Some(clip(2));
        assets.modern.models.insert((Kind::Vehicles, 0), model);
        let mut tower = Model::test_triangle(2);
        tower.animations.idle = Some(clip(3));
        assets.modern.models.insert((Kind::Buildings, 0), tower);
    };
    with_scene(
        &testkit::empty_map(SIDE),
        world,
        None,
        edit,
        |live, inputs, scene| {
            let pan = |c| {
                let p = Pos::centre(c, 0);
                let (x, y) = project_lifted(p.x, p.y, p.z);
                Some(((x - 32, y - 32), (64, 64)))
            };
            live.set_local_viewer(HouseId(0));
            live.consume_policy_reset();
            live.battlefield = pan(near);
            let ghost_pos = Pos::centre(cell(12, -3), 0);
            let effects = [Effect::Killed {
                id: ObjectId(999),
                pos: ghost_pos,
                live_kind: Some(SimKind::Vehicle),
                type_index: Some(0),
                hidden_from: Vec::new(),
            }];
            // Capture at an authorized instant. The kill point is now shrouded.
            live.model_anim.capture_tick_events(
                &live.world,
                &effects,
                &model_anim::TickEffectIndex::build(&effects),
                model_anim::ViewMode::Overview,
                None,
            );
            live.painter.poses_for_test().clear_animated(scene);
            live.painter.poses_for_test().limit_animated_for_test(1, 1);
            let movers: Vec<_> = live.mobile_order().take(2).collect();
            assert_eq!(movers.len(), 2);
            for tick in 1..=3 {
                live.world.tick = tick + 1;
                for &id in &movers {
                    live.world.obj_mut(id).unwrap().pos.x += 8;
                }
                live.model_anim.advance_tick(
                    &live.world,
                    50.0,
                    tick,
                    live.view_mode,
                    None,
                    &live.types,
                    &live.models,
                    &live.mobile_meta,
                );
                live.redraw(inputs, scene);
                assert_eq!(live.model_anim.death_ghosts().len(), 1);
                assert_eq!(live.last_anim_sig.len(), 1);
                let key = live.last_anim_sig[0];
                assert_eq!((key.clip_idx, key.frame_step), (0, tick as u8));
                assert_eq!(live.painter.poses_for_test().animated_density(key), Some(1));
                assert!(!live.has_pending_redraw());
            }
            let stable = live.anim_view_gen;
            live.redraw(inputs, scene);
            assert_eq!(live.anim_view_gen, stable);
            live.battlefield = pan(far);
            live.redraw(inputs, scene);
            assert_ne!(live.anim_view_gen, stable);
            assert_eq!(live.last_anim_sig.len(), 2);
            assert!(live.last_anim_sig.iter().all(|key| key.clip_idx == 2));
            let slots = &live.painter.poses_for_test().admitted_frame().slots;
            assert_eq!(slots.len(), 1);
            assert_eq!(slots[0].0, live.last_anim_sig[0]);
            live.battlefield = pan(cell(0, 0));
            live.redraw(inputs, scene);
            assert_eq!(live.last_anim_sig.len(), 1);
            let tower = live.last_anim_sig[0];
            assert_eq!(tower.clip_idx, 3);
            assert_eq!(
                live.painter.poses_for_test().animated_density(tower),
                Some(1)
            );
            live.keep_all_objects = true;
            live.redraw(inputs, scene);
            assert_eq!(live.last_anim_sig.len(), 4);
        },
    );
}

/// spec: S-0105 claims 3 and 6, S-0206 F1. Exercise both sources of
/// last_seen, then compare the admitted keys and the actual scene images.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn death_ghosts_keep_live_barrel_flight_and_building_orientation() {
    use crate::art::{AnimatedKey, Bundle, ClipBinding, ResolvedClip};
    use glasnost_rules::sim::{Locomotor, MovementZone, UnitType};
    use glasnost_sim::turning::Turning;
    use serde_json::json;

    let mut rules = testkit::combat_ruleset();
    rules
        .registries
        .insert("aircraft".into(), vec!["JET".into()]);
    rules.sim.aircraft.insert(
        "JET".into(),
        UnitType {
            strength: Some(100),
            speed: Some(10),
            locomotor: Some(Locomotor::Fly),
            movement_zone: Some(MovementZone::Fly),
            ..Default::default()
        },
    );
    let cases = [
        (SimKind::Vehicle, Kind::Vehicles, "vehicle", "CART"),
        (SimKind::Aircraft, Kind::Aircraft, "aircraft", "JET"),
        (SimKind::Building, Kind::Buildings, "building", "TOWER"),
    ];
    let edit = |import: &mut glasnost_convert::Import, assets: &mut build::Assets| {
        // Load actual articulated parts, then attach synthetic clips just as
        // in the bounded admission fixture. Both keys must include barrel bins.
        let entries = cases.map(|(_, _, kind, name)| {
            json!({
                "model": name, "kind": kind, "file": "body.obj", "size": 32,
                "turret_file": "part.obj", "barrel_file": "part.obj"
            })
        });
        let bundle = Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version":2,"entries":entries})
                        .to_string()
                        .into_bytes(),
                ),
                (
                    "body.obj".into(),
                    b"v -1 0 -1\nv 1 0 -1\nv 0 0.5 1\nf 1 2 3\n".to_vec(),
                ),
                (
                    "part.obj".into(),
                    b"v -0.1 0 0\nv 0.1 0 0\nv 0 0.2 1\nf 1 2 3\n".to_vec(),
                ),
            ]
            .into_iter(),
        )
        .unwrap();
        let mut warnings = Vec::new();
        assets.modern = pollster::block_on(crate::art::load(
            &glasnost_vfs::Vfs::default(),
            &[("aim".into(), Arc::new(bundle))],
            import,
            assets,
            None,
            &mut warnings,
        ));
        assert!(warnings.is_empty(), "{warnings:?}");
        let clip = |clip_idx| {
            ClipBinding::Resolved(ResolvedClip {
                clip_idx,
                duration_ms: 400.0,
                duration_sec: 0.4,
                steps: 8,
                speed: 1.0,
                looping: false,
                scale_with_speed: false,
                reference_speed: 1.0,
            })
        };
        for model in assets.modern.models.values_mut() {
            assert!(model.is_articulated());
            model.animations.idle = Some(clip(0));
            model.animations.death = Some(clip(1));
        }
    };
    for advance in [false, true] {
        let mut world = testkit::game_with(&rules, SIDE, 3);
        let mut ids = Vec::new();
        for (i, (kind, _, _, name)) in cases.iter().enumerate() {
            let id = testkit::spawn(&mut world, *kind, name, 0, cell(i as i32 * 4 - 4, 0), 8192);
            let o = world.obj_mut(id).unwrap();
            o.body = Turning::at(8192);
            o.turret = Turning::at(24576);
            o.placed_tick = 0;
            ids.push(id);
        }
        world.tick = 6;
        with_scene(
            &testkit::empty_map(SIDE),
            world,
            None,
            edit,
            |live, inputs, scene| {
                let turret = if advance { 32768 } else { 24576 };
                if advance {
                    live.world.tick += 1;
                    for &id in &ids {
                        live.world.obj_mut(id).unwrap().turret = Turning::at(turret);
                    }
                    live.model_anim.advance_tick(
                        &live.world,
                        50.0,
                        live.shown_tick(),
                        live.view_mode,
                        None,
                        &live.types,
                        &live.models,
                        &live.mobile_meta,
                    );
                    live.redraw(inputs, scene);
                }
                assert_eq!(live.last_anim_sig.len(), 3);
                let mut effects = Vec::new();
                let mut expected = Vec::new();
                for (&id, (kind, art, _, _)) in ids.iter().zip(cases) {
                    let o = live.world.obj(id).unwrap();
                    let model = &live.models[&(art, 0)];
                    let (heading, elevation) = match kind {
                        SimKind::Building => (0, voxel::ELEVATION_LEVEL),
                        SimKind::Aircraft => (
                            turret,
                            voxel::barrel_elevation_after(
                                voxel::DEFAULT_FIRE_ANGLE,
                                live.world.tick as u32,
                            ),
                        ),
                        _ => (
                            8192,
                            voxel::barrel_elevation_after(20, live.world.tick as u32),
                        ),
                    };
                    let death = AnimatedKey::new(model, 1, 0, 8, heading, turret, elevation);
                    let key = *live
                        .last_anim_sig
                        .iter()
                        .find(|k| k.model_id == death.model_id)
                        .unwrap();
                    assert_eq!(
                        key,
                        AnimatedKey {
                            clip_idx: 0,
                            frame_step: key.frame_step,
                            ..death
                        }
                    );
                    if kind == SimKind::Vehicle {
                        assert_ne!(key.elev_step, 0);
                    }
                    if kind == SimKind::Building {
                        assert_eq!(key.elev_step, 0);
                    }
                    let poses = live.painter.poses_for_test();
                    assert_eq!(poses.animated_density(key), Some(1));
                    let body = poses.lookup_animated(scene, model, key).unwrap().body.0;
                    assert!(scene.items.iter().any(|item| item.image == body));
                    expected.push((art, death, elevation));
                    effects.push(Effect::Killed {
                        id,
                        pos: o.pos,
                        live_kind: Some(kind),
                        type_index: Some(o.type_index),
                        hidden_from: Vec::new(),
                    });
                }
                // These are completed removals, including the aircraft (no retained crash wreck).
                live.world.tick += 1;
                for &id in &ids {
                    let o = live.world.obj_mut(id).unwrap();
                    o.on_map = false;
                    o.combat.killed = true;
                }
                live.model_anim.capture_tick_events(
                    &live.world,
                    &effects,
                    &model_anim::TickEffectIndex::build(&effects),
                    live.view_mode,
                    None,
                );
                live.redraw(inputs, scene);
                assert_eq!(live.last_anim_sig.len(), 3);
                for (art, key, elevation) in expected {
                    let ghost = live
                        .model_anim
                        .death_ghosts()
                        .iter()
                        .find(|g| g.art_kind == art)
                        .unwrap();
                    assert_eq!(ghost.snapshot.elevation, elevation);
                    if art == Kind::Buildings {
                        assert_eq!(ghost.snapshot.elevation, 16384);
                    }
                    assert!(live.last_anim_sig.contains(&key));
                    let poses = live.painter.poses_for_test();
                    assert_eq!(poses.animated_density(key), Some(1));
                    let body = poses
                        .lookup_animated(scene, &live.models[&(art, 0)], key)
                        .unwrap()
                        .body
                        .0;
                    assert!(
                        scene.items[live.objects_end..live.effects_end]
                            .iter()
                            .any(|item| item.group == Group::Effects && item.image == body)
                    );
                }
            },
        );
    }
}

pub(crate) fn biome(scale: u8) -> Biome {
    let mut biome = Biome {
        id: glasnost_mapgen::BiomeSlug::parse("test-biome").unwrap(),
        name: "Test".into(),
        base_theater: None,
        auto_apply_theaters: Vec::new(),
        terrain: Default::default(),
        props: Default::default(),
        ambiance: Default::default(),
        provider: ProviderId::Loose,
    };
    let s = u32::from(scale);
    let stripes = |w: u32, h: u32| {
        Arc::new(RgbaImage::from_fn(w * s, h * s, |x, _| {
            let v = if x % 2 == 0 { 101 } else { 145 };
            Rgba([v, v, v, 255])
        }))
    };
    biome.terrain.layers.insert(
        TerrainRole::Clear,
        TerrainLayer {
            image: stripes(60, 30),
            mode: TerrainMode::Sheet {
                columns: 1,
                rows: 1,
            },
            scale,
            emissive: 0.0,
            shore_blend: 0.0,
            face_shade: 1.0,
        },
    );
    biome.props.default_prop = Some(PropSpec {
        image: stripes(4, 4),
        columns: 1,
        rows: 1,
        physical_size: (4 * s, 4 * s),
        logical_size: (4, 4),
        offset: [0; 2],
        shadow: false,
        scale,
    });
    biome
}

pub(crate) fn assert_resident(scene: &Scene) {
    for item in &scene.items {
        assert!(
            !scene.images[item.image as usize].pixels().is_empty(),
            "{item:?}"
        );
        if let glasnost_render::scene::ItemDepth::Tile {
            depth: Some(id), ..
        } = item.depth
        {
            assert!(!scene.images[id as usize].pixels().is_empty(), "{item:?}");
        }
    }
}

/// spec: S-0102 claims 5, 6, 10 and 23. The building enters between
/// two terrain objects. A third, custom-only entry has no Tier 3 art.
#[test]
fn tier_three_preserves_ground_order_picking_and_individual_prop_removal() {
    let mut rules = testkit::combat_ruleset();
    let names = ["TREEX", "MINEX", "ONLYX"];
    rules
        .registries
        .insert("terrain_objects".into(), names.map(String::from).to_vec());
    for name in names {
        rules.sim.terrain_objects.insert(
            name.into(),
            glasnost_rules::sim::TerrainObjectType {
                strength: Some(20),
                is_animated: Some(name != "MINEX"),
                ..Default::default()
            },
        );
    }
    let mut world = testkit::game_with(&rules, SIDE, 3);
    let mut map = testkit::empty_map(SIDE);
    let props = [(-6, "TREEX"), (-3, "ONLYX"), (5, "TREEX"), (8, "MINEX")];
    let ids = props.map(|(dx, name)| {
        let cell = cell(dx, 0);
        map.objects
            .terrain
            .push(glasnost_map::objects::TerrainObject {
                cell,
                type_name: name.as_bytes().to_vec(),
            });
        testkit::spawn(&mut world, SimKind::Terrain, name, 0, cell, 0)
    });
    with_scene(
        &map,
        world,
        Some(biome(2)),
        |_, _| {},
        |live, inputs, scene| {
            // Insert an intervening static building like a frozen building slot.
            let mut building = live.static_ground[0].items[0];
            building.image = scene.add_image(IndexedImage::new(2, 2, vec![1; 4]).unwrap());
            building.group = Group::Buildings;
            building.object = Some(4);
            let point = Pos::centre(cell(0, 0), 0);
            (building.x, building.y) = project_lifted(point.x, point.y, point.z);
            let key = i64::from(point.x) + i64::from(point.y);
            live.ground
                .enter(Entrant::Static(live.static_ground.len()), key);
            live.static_ground.push(GroundEntry {
                key,
                items: vec![building],
                object: building.object,
            });
            let keys = |live: &Live| {
                live.static_ground
                    .iter()
                    .map(|g| (g.key, g.object))
                    .collect::<Vec<_>>()
            };
            let before = keys(live);
            let order = |scene: &Scene| {
                scene
                    .items
                    .iter()
                    .filter(|i| matches!(i.group, Group::TerrainObjects | Group::Buildings))
                    .filter_map(|i| i.object)
                    .collect::<Vec<_>>()
            };
            let picks = |live: &Live, scene: &Scene| {
                let filter = Filter {
                    groups: vec![Group::TerrainObjects],
                    provisional: true,
                };
                for i in scene
                    .items
                    .iter()
                    .filter(|i| i.group == Group::TerrainObjects)
                {
                    let view = View {
                        origin: (i.x, i.y),
                        size: (1, 1),
                        reference: glasnost_render::compose::DEPTH_REFERENCE,
                    };
                    let code = scene
                        .object_at(i.x, i.y, &view, &filter, &Default::default())
                        .unwrap();
                    assert_eq!(Some(code), i.object);
                    assert_eq!(live.object_of_code(code), Some(ids[code as usize]));
                }
            };
            live.redraw(inputs, scene);
            assert_eq!(order(scene), [3, 0, 1, 4, 2]);
            picks(live, scene);
            live.apply_gpu_degrade_tier(inputs, scene, GpuDegradeTier::Tier3);
            live.redraw(inputs, scene);
            assert_eq!(keys(live), before);
            assert_eq!(order(scene), [3, 0, 4, 2]);
            assert!(live.static_ground[1].items.is_empty());
            assert_resident(scene);
            picks(live, scene);
            let mut expected = order(scene);
            for code in [1, 2, 3, 0] {
                live.world.obj_mut(ids[code]).unwrap().on_map = false;
                live.redraw(inputs, scene);
                expected.retain(|&c| c != code as u32);
                assert_eq!(order(scene), expected);
                picks(live, scene);
            }
        },
    );
}

/// spec: S-0102 claims 10 and 23. Both a static and an animated prop
/// have no usable stock art. The HD set fills the entire injected cap.
#[test]
fn tier_one_retries_custom_only_props_and_terrain_at_the_cpu_cap() {
    // Exercise each admission path independently as well as a shared budget.
    for (tiles, props) in [(false, true), (true, false), (true, true)] {
        check_tier_one_at_cap(tiles, props);
    }
}

fn check_tier_one_at_cap(tiles: bool, props: bool) {
    let mut map = testkit::empty_map(SIDE);
    if props {
        for (x, name) in [(-2, "ONLYX"), (2, "MINEX")] {
            map.objects
                .terrain
                .push(glasnost_map::objects::TerrainObject {
                    cell: cell(x, 0),
                    type_name: name.as_bytes().to_vec(),
                });
        }
    }
    let snapshot = |scene: &Scene, scale| {
        assert_resident(scene);
        scene
            .items
            .iter()
            .filter(|item| {
                item.group == Group::TerrainObjects || (tiles && item.group == Group::Tiles)
            })
            .map(|i| {
                assert!(scene.is_rgba(i.image));
                assert_eq!(scene.image_scale(i.image), scale);
                (i.group, i.object, i.x, i.y, scene.logical_size(i.image))
            })
            .collect::<Vec<_>>()
    };
    let mut cold = Vec::new();
    let mut cold_bytes = 0;
    for scale in [1, 4] {
        let world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        let mut bio = biome(scale);
        if !tiles {
            bio.terrain.layers.clear();
        }
        with_scene(
            &map,
            world,
            Some(bio),
            |_, assets| assets.set(b"minex.shp", None),
            |live, inputs, scene| {
                live.redraw(inputs, scene);
                let before = snapshot(scene, scale);
                if scale == 1 {
                    cold = before;
                    cold_bytes = live.painter.tileset_cache_for_test().cpu_bytes();
                    assert_eq!(cold.iter().any(|i| i.0 == Group::Tiles), tiles);
                    if props {
                        assert_eq!(cold.iter().filter_map(|i| i.1).collect::<Vec<_>>(), [1, 0]);
                    }
                    return;
                }
                assert_eq!(before, cold);
                let cap = live.painter.tileset_cache_for_test().cap_at_residency();
                assert!(cold_bytes < cap);
                for tier in [GpuDegradeTier::Tier1, GpuDegradeTier::Tier2] {
                    live.apply_gpu_degrade_tier(inputs, scene, tier);
                    assert!(scene.items.is_empty());
                    live.redraw(inputs, scene);
                    assert_eq!(snapshot(scene, 1), cold);
                    let cache = live.painter.tileset_cache_for_test();
                    assert_eq!(cache.cpu_bytes(), cold_bytes);
                    assert_eq!(cache.peak_bytes(), cap);
                }
            },
        );
    }
}

#[test]
fn retained_tile_cliff_and_prop_keep_source_density_until_tier_one() {
    for scale in [2, 4] {
        let mut map = testkit::empty_map(SIDE);
        map.cells.get_mut(cell(0, 0)).unwrap().level = 1;
        map.objects
            .terrain
            .push(glasnost_map::objects::TerrainObject {
                cell: cell(3, 0),
                type_name: b"TREEX".to_vec(),
            });
        let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        world.cells.grid.get_mut(cell(0, 0)).unwrap().level = 1;
        with_scene(
            &map,
            world,
            Some(biome(scale)),
            |_, _| {},
            |live, inputs, scene| {
                let inspect = |scene: &Scene, density: u8| {
                    assert_resident(scene);
                    [
                        (Group::Tiles, (60, 30)),
                        (Group::Tiles, (60, 45)),
                        (Group::TerrainObjects, (4, 4)),
                    ]
                    .map(|(group, size)| {
                        let item = scene
                            .items
                            .iter()
                            .find(|i| i.group == group && scene.logical_size(i.image) == size)
                            .unwrap();
                        assert_eq!(scene.image_scale(item.image), density);
                        assert_eq!(
                            scene.images[item.image as usize].width(),
                            size.0 * u32::from(density)
                        );
                        if density > 1 {
                            let pixels = scene.rgb_indices(item.image).unwrap();
                            assert!(pixels.windows(2).any(|p| p[0][0] == 101 && p[1][0] == 145));
                        }
                        (item.x, item.y, item.object)
                    })
                };
                live.redraw(inputs, scene);
                let placement = inspect(scene, scale);
                let old: BTreeSet<_> = scene
                    .items
                    .iter()
                    .map(|i| i.image)
                    .filter(|&id| scene.image_scale(id) > 1)
                    .collect();
                for zoom in [2, 4, 1] {
                    live.set_requested_density(zoom);
                    live.redraw(inputs, scene);
                    assert_eq!(inspect(scene, scale), placement);
                }
                live.apply_gpu_degrade_tier(inputs, scene, GpuDegradeTier::Tier1);
                live.redraw(inputs, scene);
                assert_eq!(inspect(scene, 1), placement);
                for id in old {
                    assert!(scene.images[id as usize].pixels().is_empty());
                    assert!(scene.images[id as usize + 1].pixels().is_empty());
                }
                assert!(scene.items.iter().all(|i| scene.image_scale(i.image) == 1));
            },
        );
    }
}

/// spec: S-0104 claims 9, 13 and 15, S-0112 claim 3, S-0102 claims 23 and 30.
/// Swap the retained passes as well as the prop lookup path in the graded case.
fn check_retained_prop_lighting(graded: bool) {
    use glasnost_render::light::brightness_rho;
    use glasnost_render::projection::cell_top;
    use glasnost_sim::lighting::{Choice, start};

    let mut map = testkit::empty_map(SIDE);
    map.lighting.normal = glasnost_map::LightingSet {
        ambient: 100,
        tint: [75, 45, 65],
        ground: 0,
        level: 0,
    };
    map.lighting.ion = glasnost_map::LightingSet {
        tint: [35, 65, 125],
        ..map.lighting.normal
    };
    let tree = cell(-2, 0);
    let mine = cell(2, 0);
    for (cell, name) in [(tree, "TREEX"), (mine, "MINEX")] {
        map.objects
            .terrain
            .push(glasnost_map::objects::TerrainObject {
                cell,
                type_name: name.as_bytes().to_vec(),
            });
    }
    let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
    world.lighting = start(&map.lighting);
    // spec: S-0104 claim 12. Only the mine is within the tower's radius.
    let tower =
        graded.then(|| testkit::spawn(&mut world, SimKind::Building, "TOWER", 0, cell(3, 0), 0));
    let mut bio = biome(2);
    let color = Rgba([101, 101, 101, 255]);
    bio.terrain
        .layers
        .get_mut(&TerrainRole::Clear)
        .unwrap()
        .image = Arc::new(RgbaImage::from_pixel(120, 60, color));
    let prop = bio.props.default_prop.as_mut().unwrap();
    prop.image = Arc::new(RgbaImage::from_pixel(8, 8, color));
    prop.shadow = true;
    if graded {
        bio.props.by_id.insert("MINEX".into(), prop.clone());
        bio.ambiance.ambient_tint = [0.5, 1.0, 1.5];
        bio.ambiance.ambient_level = 0.75;
    }
    with_scene(
        &map,
        world,
        Some(bio),
        |import, _| {
            if graded {
                let rules = tests::RULES
                    .replace("HUTX", "TOWER")
                    .replace("[MINEX]", "[MINEX]\nIsAnimated=yes")
                    + "\n[TOWER]\nLightVisibility=700\nLightIntensity=0.5\nLightRedTint=0.2\nLightGreenTint=0.1\nLightBlueTint=0.0\n";
                *import = tests::context_with(&rules).0;
            }
        },
        |live, inputs, scene| {
            let check = |live: &Live, scene: &Scene, scale| {
                let body = |code, animated| {
                    let pass = if animated {
                        &live.static_ground[0].items
                    } else {
                        &live.cell_pass
                    };
                    let item = pass
                        .iter()
                        .find(|i| i.object == Some(code) && i.group == Group::TerrainObjects)
                        .unwrap();
                    assert!(scene.is_rgba(item.image));
                    assert_eq!(scene.image_scale(item.image), scale);
                    assert!(scene.items.contains(item));
                    assert!(
                        pass.iter()
                            .any(|i| i.object == Some(code) && i.paint == Paint::Shadow)
                    );
                    let Paint::Lit(shade) = item.paint else {
                        panic!("unlit prop")
                    };
                    shade
                };
                let plain = body(0, !graded);
                let ore = body(1, graded);
                let (x, y) = cell_top(tree.x, tree.y);
                let tile = live
                    .cell_pass
                    .iter()
                    .find(|i| i.group == Group::Tiles && i.x == x - 30 && i.y == y)
                    .unwrap();
                assert_eq!(tile.paint, Paint::Lit(plain));
                let light = live.cell_light(mine).unwrap();
                assert_ne!(light.scaled_ground, light.unscaled_ground);
                let level = if graded { 0.75 } else { 1.0 };
                let unscaled = (light.unscaled_ground as f32 * level).round() as i32;
                assert_eq!(ore.rho, brightness_rho(unscaled) as u16);
                assert_eq!(ore.tint.rgb, if graded { [64, 128, 192] } else { [128; 3] });
                assert_eq!(ore.tint.mode, plain.tint.mode);
                assert_ne!(ore.base, plain.base);
                (plain, ore)
            };
            live.redraw(inputs, scene);
            let initial = check(live, scene, 2);
            // Change only the map tint and hence the scaled-ground factor.
            live.world.lighting.choice = Choice::Ion;
            live.redraw(inputs, scene);
            let relit = check(live, scene, 2);
            assert_ne!(initial.0.tint, relit.0.tint);
            assert_ne!(initial.0.rho, relit.0.rho);
            assert_eq!(initial.1, relit.1);
            live.apply_gpu_degrade_tier(inputs, scene, GpuDegradeTier::Tier1);
            live.redraw(inputs, scene);
            assert_eq!(check(live, scene, 1), relit);
            // Both registrations must still follow a brightness-only change.
            live.world.lighting.current = 60;
            live.redraw(inputs, scene);
            let dimmed = check(live, scene, 1);
            assert_ne!(dimmed.0.rho, relit.0.rho);
            assert_ne!(dimmed.1.rho, relit.1.rho);
            if let Some(tower) = tower {
                // spec: S-0405 claim 9. Switching off the tower dims only the mine.
                live.world
                    .obj_mut(tower)
                    .unwrap()
                    .econ
                    .building
                    .switched_off = true;
                live.redraw(inputs, scene);
                let dark = check(live, scene, 1);
                assert_eq!(dark.0, dimmed.0);
                assert!(dark.1.rho < dimmed.1.rho);
                assert_eq!(dark.1.tint, dimmed.1.tint);
            }
        },
    );
}

/// spec: S-0104 claim 13, S-0112 claim 3.
#[test]
fn custom_tree_and_static_ore_spawner_follow_live_light_across_tier_one() {
    check_retained_prop_lighting(false);
}

/// spec: S-0104 claims 12 and 13, S-0112 claim 3, S-0405 claim 9.
#[test]
fn graded_static_tree_and_animated_ore_spawner_keep_biome_light_across_tier_one() {
    check_retained_prop_lighting(true);
}

/// spec: S-0104 claims 6, 8, 13 and 15. The synthetic channels deliberately
/// avoid 565 boundaries where fixed-point and true-color rounding can differ.
#[test]
fn indexed_and_rgba_tiles_agree_on_ambient_tint_through_relight_and_tier_three() {
    use glasnost_render::compose::{DEPTH_REFERENCE, pack565};
    use glasnost_render::projection::cell_top;
    let mut map = testkit::empty_map(SIDE);
    map.lighting.normal.ground = 0;
    map.lighting.normal.level = 0;
    map.cells.get_mut(cell(0, 0)).unwrap().land = land::WATER;
    for custom in [false, true] {
        let mut world = testkit::game_with(&testkit::combat_ruleset(), SIDE, 3);
        world.lighting = glasnost_sim::lighting::start(&map.lighting);
        world.cells.grid.get_mut(cell(0, 0)).unwrap().land = land::WATER;
        let bio = custom.then(|| {
            let mut bio = biome(1);
            bio.ambiance.ambient_tint = [0.5, 1.0, 1.5];
            bio.terrain
                .layers
                .get_mut(&TerrainRole::Clear)
                .unwrap()
                .image = Arc::new(RgbaImage::from_pixel(60, 30, Rgba([101, 101, 101, 255])));
            bio
        });
        with_scene(
            &map,
            world,
            bio,
            |_, _| {},
            |live, inputs, scene| {
                let check = |scene: &Scene, gain: i64, rgba: bool, source: i64| {
                    let tint = if custom { [500, 1000, 1500] } else { [1000; 3] };
                    let [r, g, b] = tint.map(|t: i64| {
                        let m = 8192 * t / 125 - 1;
                        (source * (gain * m / 16 * 16) / 65536).min(255) as u8
                    });
                    let expected = pack565(Rgb8::new(r, g, b));
                    for dx in [0, 1] {
                        let c = cell(dx, 0);
                        let (x, y) = cell_top(c.x, c.y);
                        let item = scene
                            .items
                            .iter()
                            .find(|i| i.group == Group::Tiles && i.x == x - 30 && i.y == y)
                            .unwrap();
                        assert_eq!(scene.is_rgba(item.image), rgba && dx == 1);
                        if let Paint::LitDiamond(shade) = item.paint
                            && custom
                        {
                            assert_eq!(shade.tint.rgb, [128; 3]);
                        }
                        let view = View {
                            origin: (x, y + 15),
                            size: (1, 1),
                            reference: DEPTH_REFERENCE,
                        };
                        let frame = scene.compose(&view, &Filter::default(), &Default::default());
                        assert_eq!(
                            frame.color[0], expected,
                            "dx={dx}, gain={gain}, custom={custom}, rgba={rgba}"
                        );
                    }
                };
                live.redraw(inputs, scene);
                check(scene, 1, custom, 101);
                live.world.lighting.current = 200;
                live.redraw(inputs, scene);
                check(scene, 2, custom, 101);
                live.apply_gpu_degrade_tier(inputs, scene, GpuDegradeTier::Tier3);
                live.redraw(inputs, scene);
                check(scene, 2, false, 101);
                let mut changed = inputs.palettes.clone();
                changed.tile.colors[7] = Rgb8::new(73, 73, 73);
                live.redraw(
                    &Inputs {
                        palettes: &changed,
                        ..*inputs
                    },
                    scene,
                );
                check(scene, 2, false, 73);
            },
        );
    }
}

/// spec: S-0517 claims 4, 6, 7 and 12, S-0109 claims 3, 5 and 15.
/// The form clock finishes at T+3 while the stock player still holds frame zero.
#[test]
fn linked_deploy_completion_holds_only_the_declared_pose_until_follow_up() {
    use crate::art::{ClipBinding, ResolvedClip};
    use glasnost_sim::econ::inplace::{self, Form};
    use model_anim::{AnimPoseDraw, DeployProvenance, PlaybackHandle};

    let clip = ResolvedClip {
        clip_idx: 0,
        duration_sec: 1.0,
        duration_ms: 1000.0,
        looping: false,
        speed: 1.0,
        scale_with_speed: false,
        reference_speed: 1.0,
        steps: 4,
    };
    for binding in [
        Some(ClipBinding::Resolved(clip)),
        Some(ClipBinding::Missing),
        None,
    ] {
        with_deployers(
            1,
            false,
            |rules, model| {
                let a = rules.animations.last_mut().unwrap();
                a.end = Some(3);
                a.random_delay = (10, 10);
                model.animations.deploy = binding;
            },
            |live, inputs, scene, ids| {
                let id = ids[0];
                let start = live.world.tick;
                for elapsed in 0..=3 {
                    inplace::process(&mut live.world, id);
                    let sid = *live.world.anims.anims.keys().next().unwrap();
                    glasnost_sim::anims::turn(&mut live.world, sid);
                    live.world.tick += 1;
                    live.after_tick();
                    assert_eq!(live.world.anims.anims[&sid].player.delay(), 10);
                    if elapsed < 3 {
                        assert_eq!(
                            inplace::form(&live.world, id),
                            Form::Deploying { since: start }
                        );
                        assert_eq!(
                            live.active_deploy_links[&id].provenance,
                            DeployProvenance::Linked(PlaybackHandle::Sim(sid))
                        );
                        live.put_off_frame(inputs, scene);
                    }
                }
                assert_eq!(inplace::form(&live.world, id), Form::Deployed);
                let sid = live.anims[0].sim.unwrap();
                let handle = PlaybackHandle::Sim(sid);
                assert_eq!(
                    live.completed_suppressed_playbacks.contains_key(&handle),
                    binding.is_some()
                );
                live.redraw(inputs, scene);
                assert_eq!(live.counts.anims_drawn, usize::from(binding.is_none()));
                assert!(live.drawn_body_ids.contains(&id));
                let model = &live.models[&(Kind::Vehicles, 0)];
                let pose = live.model_anim.evaluate_object(
                    &live.world,
                    live.world.obj(id).unwrap(),
                    model,
                    live.shown_tick(),
                );
                assert_eq!(
                    pose,
                    binding.map(|b| match b {
                        ClipBinding::Resolved(c) => AnimPoseDraw::from_clip(c, 3),
                        ClipBinding::Missing => AnimPoseDraw::PinnedRest,
                    })
                );

                // A different name on the same live handle releases suppression.
                live.anim_table.insert(
                    b"NEXTX".to_vec(),
                    live.anim_table[b"FOLDX".as_slice()].clone(),
                );
                live.world.anims.anims.get_mut(&sid).unwrap().player.name = b"NEXTX".to_vec();
                live.world.tick += 1;
                live.after_tick();
                live.redraw(inputs, scene);
                assert!(!live.completed_suppressed_playbacks.contains_key(&handle));
                assert_eq!(live.counts.anims_drawn, 1);
            },
        );
    }
}

/// spec: S-0516 claim 37, S-0517 claims 6–7. Recheck a surviving type at
/// completion, and finalize its old handle before linking a reversal.
#[test]
fn deploy_completion_rechecks_authorization_before_reversal() {
    use glasnost_sim::cloak::disguise::{Disguise, DisguiseAs};
    use glasnost_sim::econ::inplace::{self, Form};
    use model_anim::{DeployProvenance, PlaybackHandle};
    for denied in [true, false] {
        with_deployers(
            1,
            false,
            |_, _| {},
            |live, inputs, scene, ids| {
                let id = ids[0];
                let pos = live.world.obj(id).unwrap().pos;
                let viewer = HouseId(1);
                shroud::area_reveal(&mut live.world, viewer, pos, 4);
                live.set_local_viewer(viewer);
                live.consume_policy_reset();
                inplace::process(&mut live.world, id);
                live.world.tick += 1;
                live.after_tick();
                let old = live.anims[0].playback_handle();
                assert!(live.qualified_custom_suppression[&id]);

                if denied {
                    let o = live.world.obj_mut(id).unwrap();
                    o.cloak.disguise = Some(Disguise {
                        what: Some(DisguiseAs::Vehicle(0)),
                        house: Some(viewer),
                        since: 0,
                    });
                    o.econ.deploy.form = Form::Deployed;
                } else {
                    live.world.obj_mut(id).unwrap().econ.deploy.form = Form::Deployed;
                    inplace::process(&mut live.world, id);
                }
                live.world.tick += 1;
                live.after_tick();
                live.redraw(inputs, scene);
                assert_eq!(
                    live.completed_suppressed_playbacks.contains_key(&old),
                    !denied
                );
                assert_eq!(live.counts.anims_drawn, usize::from(denied));
                if !denied {
                    let DeployProvenance::Linked(PlaybackHandle::Sim(next)) =
                        live.active_deploy_links[&id].provenance
                    else {
                        panic!("reversal should own its own player");
                    };
                    assert_ne!(PlaybackHandle::Sim(next), old);
                    assert!(live.active_deploy_links[&id].expected_reverse);
                }
            },
        );
    }
}

/// Design #635. spec: S-0517 claims 4 and 6, S-0503 claim 19.
/// The travel envelope expands independently on each axis and stops at seven cells.
#[test]
fn resumed_deploy_competition_caps_axis_drift_and_keeps_distant_sprites() {
    use glasnost_sim::econ::inplace::Form;
    use glasnost_sim::rules::Locomotor;
    for (speed, locomotor) in [
        (0, Locomotor::Drive),
        (32, Locomotor::None),
        (32, Locomotor::Drive),
    ] {
        let mobile = speed > 0 && locomotor != Locomotor::None;
        with_deployers(
            1,
            false,
            |rules, _| {
                rules.vehicles[0].speed = speed;
                rules.vehicles[0].locomotor = locomotor;
            },
            |live, inputs, scene, ids| {
                let id = ids[0];
                let pos = live.world.obj(id).unwrap().pos;
                let sid = glasnost_sim::anims::spawn(
                    &mut live.world,
                    "FOLDX",
                    Some(pos),
                    Default::default(),
                )
                .id
                .unwrap();
                for (elapsed, dx, dy, competes) in [
                    (0, 256, -256, true),
                    (0, 257, 0, false),
                    (1, -288, 288, mobile),
                    (1, 0, -289, false),
                    (80, 257, 0, mobile),
                    (80, 1792, -1792, mobile),
                    (80, 0, 1793, false),
                    (80, 2560, 0, false),
                ] {
                    let since = live.shown_tick() - elapsed;
                    live.world.obj_mut(id).unwrap().econ.deploy.form = Form::Deploying { since };
                    live.world.anims.anims.get_mut(&sid).unwrap().pos =
                        Some(Pos::new(pos.x + dx, pos.y + dy, pos.z));
                    live.resume();
                    live.redraw(inputs, scene);
                    assert_eq!(live.counts.anims_drawn, 1);
                    assert_eq!(live.deploy_work.emission_checks, usize::from(competes));
                    assert_eq!(
                        live.drawn_body_ids.contains(&id),
                        !competes,
                        "{speed} {elapsed} {dx} {dy}"
                    );
                }
            },
        );
    }
}

/// spec: S-0109 claim 8, S-0517 claims 4 and 6. A retained player's actual
/// direction must match the request OR the type flag.
#[test]
fn unproven_deploy_competition_matches_effective_direction() {
    use glasnost_sim::econ::inplace::Form;
    use model_anim::DeployProvenance;
    for (reverse_type, undeploy, reverse_request) in [
        (false, false, true),
        (false, true, false),
        (true, false, false),
        (false, true, true),
    ] {
        with_deployers(
            1,
            false,
            |rules, _| {
                rules.animations.last_mut().unwrap().reverse = reverse_type;
            },
            |live, inputs, scene, ids| {
                let id = ids[0];
                let pos = live.world.obj(id).unwrap().pos;
                glasnost_sim::combat::effects::anim_reversible(
                    &mut live.world,
                    "FOLDX",
                    pos,
                    reverse_request,
                );
                live.resume();
                let since = live.world.tick;
                live.world.obj_mut(id).unwrap().econ.deploy.form = if undeploy {
                    Form::Undeploying { since }
                } else {
                    Form::Deploying { since }
                };
                live.world.tick += 1;
                live.after_tick();
                for provenance in [DeployProvenance::FreshUnmatched, DeployProvenance::Resumed] {
                    if provenance == DeployProvenance::Resumed {
                        live.resume();
                    }
                    let link = &live.active_deploy_links[&id];
                    assert_eq!(link.provenance, provenance);
                    assert_eq!(link.expected_reverse, undeploy || reverse_type);
                    live.redraw(inputs, scene);
                    let reverse_player = reverse_request || reverse_type;
                    assert_eq!(live.anims[0].player.play.reverse, reverse_player);
                    let competes = reverse_player == (undeploy || reverse_type);
                    assert_eq!(live.counts.anims_drawn, 1);
                    assert_eq!(live.deploy_work.emission_checks, usize::from(competes));
                    assert_eq!(live.drawn_body_ids.contains(&id), !competes);
                }
            },
        );
    }
}

/// spec: S-0101 claim 6, S-0109 claims 10 and 26. The retained scene includes
/// both locations throughout these pans, even when only the shadow is in view.
#[test]
fn paused_deploy_competition_tracks_view_inside_scroll_margin() {
    use glasnost_sim::econ::inplace::Form;
    for shadow in [false, true] {
        with_deployers(
            1,
            shadow,
            |_, _| {},
            |live, inputs, scene, ids| {
                let id = ids[0];
                let pos = live.world.obj(id).unwrap().pos;
                let (x, y) = project_lifted(pos.x, pos.y, pos.z);
                live.world.obj_mut(id).unwrap().econ.deploy.form = Form::Deploying { since: 0 };
                glasnost_sim::combat::effects::anim(&mut live.world, "FOLDX", pos);
                live.resume();
                let hash = glasnost_sim::save::state_hash(&live.world);
                for retain in [false, true] {
                    live.keep_all_objects = retain;
                    live.battlefield = None;
                    live.redraw(inputs, scene);
                    for (offset, competes) in [(0, shadow), (50, false), (100, true), (0, shadow)] {
                        live.battlefield = Some(((x - 10, y + offset - 10), (20, 20)));
                        assert!(live.objects_view_stale());
                        live.redraw(inputs, scene);
                        assert!(!live.objects_view_stale());
                        assert_eq!(live.drawn_body_ids.contains(&id), !competes);
                        assert_eq!(live.counts.anims_drawn, 1, "retain the unproven sprite");
                    }
                }
                assert_eq!(glasnost_sim::save::state_hash(&live.world), hash);
            },
        );
    }
}

/// spec: S-0611 claims 8–9, S-0109 claim 22, S-0409 claims 2 and 8.
/// A forward maker competes independently of direction, only while the
/// current viewer sees it and its source is still unowned and unattached.
#[test]
fn resumed_deploy_maker_requires_visible_unowned_live_source() {
    use glasnost_sim::econ::inplace::Form;
    with_deployers(
        1,
        false,
        |rules, _| {
            rules.animations.last_mut().unwrap().make_infantry = 0;
            rules.econ.shroud.lobby_shroud = true;
        },
        |live, inputs, scene, ids| {
            let id = ids[0];
            let pos = live.world.obj(id).unwrap().pos;
            live.world.obj_mut(id).unwrap().econ.deploy.form = Form::Deploying { since: 0 };
            glasnost_sim::combat::effects::anim(&mut live.world, "FOLDX", pos);
            live.resume();
            let mid = live.anims[0].maker.unwrap();
            live.anims[0].player.play.reverse = true;
            let check = |live: &mut Live, scene: &mut Scene, competes: bool| {
                live.redraw(inputs, scene);
                assert_eq!(live.deploy_work.emission_checks, usize::from(competes));
                assert_eq!(live.drawn_body_ids.contains(&id), !competes);
            };
            check(live, scene, true);
            let house = HouseId(0);
            live.set_local_viewer(house);
            check(live, scene, false);
            shroud::area_reveal(&mut live.world, house, pos, 4);
            check(live, scene, true);
            live.set_watch_sight(Some(watch::Sight::new(&live.world, house, true)));
            check(live, scene, false);
            live.set_watch_sight(None);
            live.anims[0].owner = Some(id);
            check(live, scene, false);
            live.anims[0].owner = None;
            live.world.mutation.makers.get_mut(&mid).unwrap().conversion = true;
            check(live, scene, false);
            let maker = live.world.mutation.makers.get_mut(&mid).unwrap();
            maker.conversion = false;
            maker.owner = Some(house);
            check(live, scene, false);
            live.world.mutation.makers.remove(&mid);
            check(live, scene, false);
        },
    );
}

/// spec: S-0109 claim 22, S-0513 claim 11. An ordinary-looking sprite
/// cannot compete on behalf of a missing, attached or foreign source.
#[test]
fn resumed_deploy_ordinary_source_must_still_be_eligible() {
    use glasnost_sim::anims::{Role, WarningMarker};
    super::super::live_tests::with_resumed_deployers(1, |live, _, _, ids| {
        let a = &live.anims[0];
        let sid = a.sim.unwrap();
        assert!(a.eligible_deploy_playback(&live.world));
        let sim = live.world.anims.anims.get_mut(&sid).unwrap();
        sim.role = Role::Parachute;
        assert!(!a.eligible_deploy_playback(&live.world));
        let sim = live.world.anims.anims.get_mut(&sid).unwrap();
        sim.role = Role::Ordinary;
        sim.owner = Some((ids[0], a.pos));
        assert!(!a.eligible_deploy_playback(&live.world));
        let sim = live.world.anims.anims.get_mut(&sid).unwrap();
        sim.owner = None;
        sim.warning = Some(WarningMarker {
            missile: ids[0],
            house: None,
        });
        assert!(!a.eligible_deploy_playback(&live.world));
        live.world.anims.anims.remove(&sid);
        assert!(!a.eligible_deploy_playback(&live.world));
    });
}
