//! Optional graphics on the same invented rules and map as the legacy tests.
//! No external game data or file access.

use std::{io::Cursor, rc::Rc, sync::Arc};

use glasnost_convert::{
    Import,
    kinds::Kind,
    map::{DecodeContext, decode},
};
use glasnost_ini::{Document, Quirks};
use glasnost_render::{
    compose::{DepthTest, Paint, Profile},
    palette::{PaletteQuirks, PaletteState},
    projection::project_lifted,
    scene::{Group, ItemDepth, Scene},
};
use glasnost_sim::rules::{Kind as SimKind, SimRules};
use glasnost_vfs::{MemSource, PickedFile, Vfs};
use image::{DynamicImage, ImageFormat, RgbaImage};
use pollster::block_on;
use serde_json::{Value, json};

use super::build::{
    Assets, Attitude, InfantryFrame, Inputs, Mobile, Options, ShadowAnchor, build, build_parts,
};
use super::tests::{RULES, context, context_with, scene_map_text};
use crate::art::tests::rgba_pixels as pixels;

const PLACED_CAR: &[u8] = b"[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,10,10\n\
    LocalSize=0,0,10,10\n[Units]\n0=Neutral,CARX,256,6,9,64\n";

fn picture(format: ImageFormat) -> Vec<u8> {
    let image = RgbaImage::from_fn(6, 4, |x, y| {
        image::Rgba(match (x / 3, y / 2) {
            (0, 0) => [20, 40, 80, 0],
            (0, 1) => [30, 60, 90, 120],
            (1, 0) => [255, 0, 255, 255],
            _ => [25, 125, 225, 255],
        })
    });
    let image = if format == ImageFormat::Jpeg {
        DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(image).to_rgb8())
    } else {
        DynamicImage::ImageRgba8(image)
    };
    let mut buffer = Cursor::new(Vec::new());
    image.write_to(&mut buffer, format).unwrap();
    buffer.into_inner()
}

fn install(
    import: &Import,
    assets: &mut Assets,
    manifest: Value,
    extra: &[(&str, &[u8])],
) -> Vec<String> {
    let mut vfs = Vfs::default();
    let mut files = vec![
        ("pack.json", manifest.to_string().into_bytes()),
        ("paint.PNG", picture(ImageFormat::Png)),
        ("paint.WebP", picture(ImageFormat::WebP)),
        ("paint.jpg", picture(ImageFormat::Jpeg)),
        ("paint.jpeg", picture(ImageFormat::Jpeg)),
    ];
    files.extend(extra.iter().map(|(name, data)| (*name, data.to_vec())));
    block_on(
        vfs.mount_install(
            files
                .into_iter()
                .map(|(name, data)| PickedFile {
                    path: format!("GLASNOST-ART/{name}"),
                    source: Rc::new(MemSource(data)),
                })
                .collect(),
        ),
    );
    let mut r = glasnost_rules::schema::Ruleset::default();
    for (group, name) in [
        ("buildings", "HUTX"),
        ("vehicles", "CARX"),
        ("aircraft", "JETX"),
        ("infantry", "MANX"),
    ] {
        // DUAL deliberately shares its ID across type lists.
        r.registries
            .insert(group.into(), vec![name.into(), "DUAL".into()]);
    }
    let rules = SimRules::new(&r, "test");
    let mut warnings = Vec::new();
    assets.modern = block_on(crate::art::load(
        &vfs,
        &[],
        import,
        assets,
        Some(&rules),
        &mut warnings,
    ));
    warnings
}

fn unit(kind: Kind) -> Mobile {
    Mobile {
        kind,
        idx: 0,
        owner: Arc::from(b"Neutral".as_slice()),
        pos: (6 * 256 + 128, 9 * 256 + 128, 0),
        body: 16384,
        turret: 0,
        elevation: 0,
        anim: 0,
        infantry: None,
        object: 45,
        harvesting: None,
        shadow: None,
        alternative: false,
        attitude: Attitude::None,
        disabled: false,
        above: 0,
        protection: None,
        generic_shadow: None,
        berserk: None,
        turret_index: None,
        walk: Default::default(),
        deck: false,
        allow_custom_model: true,
        anim_pose: None,
    }
}

fn on_map(rules: &str, entries: Value, extra: &[(&str, &[u8])], check: impl FnOnce(&Inputs<'_>)) {
    let (import, catalogue, mut assets) = context_with(rules);
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":entries}),
        extra,
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let doc = Document::parse(&scene_map_text(), Quirks::default(), &mut Vec::new());
    let map = decode(
        &doc,
        &DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    )
    .map;
    check(&Inputs {
        map: &map,
        import: &import,
        catalogue: &catalogue,
        palettes: &PaletteState::at_program_start(None, None, PaletteQuirks::default()),
        assets: &assets,
        options: &Options::default(),
        rules: None,
        cells: None,
    });
}

/// spec: S-0107, S-0102. The colour frame follows the existing animation,
/// the shadow still reads its original frame and ignores the new sheet.
#[test]
fn sheets_follow_the_animation_and_use_only_their_own_range() {
    for ext in ["png", "webp", "jpg", "jpeg"] {
        on_map(
            RULES,
            json!([{"sprite":"MANX.shp","file":format!("paint.{ext}"),
            "columns":2,"rows":2,"first":3,"offset":[2,-7],"team_color":[255,0,255]}]),
            &[],
            |inputs| {
                let (built, mut painter) = build_parts(inputs, true);
                let mut scene = built.scene;
                let m = unit(Kind::Infantry);
                let (x, y) = project_lifted(m.pos.0, m.pos.1, 0);
                let mut draw = |frame, scene: &mut Scene| {
                    let mut m = unit(Kind::Infantry);
                    m.infantry = Some(InfantryFrame {
                        start: frame,
                        count: 1,
                        multiplier: 0,
                        stage: 0,
                    });
                    painter.mobiles(inputs, scene, &[m]).0.remove(0).items
                };
                for frame in 2..8 {
                    let items = draw(frame, &mut scene);
                    let body = items.iter().find(|i| i.group == Group::Infantry).unwrap();
                    let shadow = items.iter().find(|i| i.paint == Paint::Shadow).unwrap();
                    assert!(!scene.is_rgba(shadow.image));
                    assert_eq!(
                        scene.images[shadow.image as usize].pixels()[0],
                        frame as u8 + 21
                    );
                    if !(3..7).contains(&frame) {
                        assert!(!scene.is_rgba(body.image));
                        assert_eq!(
                            scene.images[body.image as usize].pixels()[0],
                            frame as u8 + 1
                        );
                        continue;
                    }
                    assert_eq!((body.x, body.y), (x + 1, y - 8));
                    let rgba = pixels(&scene, body.image);
                    assert_eq!(rgba.len(), 3 * 2);
                    if matches!(ext, "jpg" | "jpeg") {
                        assert!(rgba.iter().all(|p| p[3] == 255));
                    } else {
                        assert_eq!(rgba[0][3], [0, 255, 120, 255][frame as usize - 3]);
                        let colours = scene.rgb_indices(body.image).unwrap();
                        assert_eq!(colours[0][3], [0, 23, 0, 0][frame as usize - 3]);
                        if frame == 6 {
                            assert_eq!(rgba[0], [25, 125, 225, 255]);
                        }
                    }
                }
                let n = scene.images.len();
                for frame in 2..8 {
                    draw(frame, &mut scene);
                }
                assert_eq!(scene.images.len(), n);
            },
        );
    }
}

/// spec: S-0107 claim 19, S-0102 F6. Cache pressure must leave a body
/// at the admitted frame's own position, with the original shadow.
#[test]
fn required_sprite_steps_down_then_uses_stock_placement_and_culling() {
    let (import, catalogue, mut assets) = context();
    let mut png = Cursor::new(Vec::new());
    RgbaImage::from_pixel(16, 16, image::Rgba([70, 50, 20, 255]))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":2,"entries":[{"sprite":"MANX.shp","file":"grid.png",
            "columns":2,"rows":2,"scale":4,"offset":[8,0]}]}),
        &[("grid.png", png.get_ref())],
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    let inputs = Inputs {
        map: &glasnost_sim::testkit::empty_map(12),
        import: &import,
        catalogue: &catalogue,
        palettes: &PaletteState::at_program_start(None, None, PaletteQuirks::default()),
        assets: &assets,
        options: &Options::default(),
        rules: None,
        cells: None,
    };
    let (mut built, mut painter) = build_parts(&inputs, true);
    // Exactly enough for three 2-by-2 cells at 4x, 2x and 1x.
    let cap = 5 * 4 * (16 + 4 + 1);
    painter.frames_for_test().set_cpu_cap(cap);
    let mut m = unit(Kind::Infantry);
    let (x, y) = project_lifted(m.pos.0, m.pos.1, 0);
    let mut draw = |frame, view, scene: &mut Scene| {
        m.infantry = Some(InfantryFrame {
            start: frame,
            count: 1,
            multiplier: 0,
            stage: 0,
        });
        painter
            .mobiles_in_view(&inputs, scene, std::iter::once((&m, view)))
            .0
            .remove(0)
            .items
    };
    let scene = &mut built.scene;
    let view = |at: i32| Some([at.into(), y.into(), (at + 1).into(), (y + 1).into()]);
    // A cold, affordable offscreen cell must leave the entire budget for 0..3.
    let culled = draw(3, view(x), scene);
    assert_eq!(culled.len(), 1);
    assert_eq!(culled[0].paint, Paint::Shadow);
    for _ in 0..2 {
        for (frame, density) in [4, 2, 1, 0].into_iter().enumerate() {
            let items = draw(frame as i32, None, scene);
            let body = items.iter().find(|i| i.group == Group::Infantry).unwrap();
            let shadow = items.iter().find(|i| i.paint == Paint::Shadow).unwrap();
            assert!(!scene.is_rgba(shadow.image));
            assert_eq!(
                scene.images[shadow.image as usize].pixels()[0],
                frame as u8 + 21
            );
            let alpha = scene.images[body.image as usize].pixels()[0];
            if density == 0 {
                assert!(!scene.is_rgba(body.image));
                assert_eq!((body.x, body.y, alpha), (x - 1, y - 1, 4));
            } else {
                assert!(scene.is_rgba(body.image));
                assert_eq!(scene.image_scale(body.image), density);
                assert_eq!((body.x, body.y, alpha), (x + 7, y - 1, 255));
            }
        }
    }
    // Even the cheapest resident replacement still hides the original.
    for frame in 0..3 {
        let items = draw(frame, view(x), scene);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].paint, Paint::Shadow);
    }
    // The full cache forces frame 3 back to the independently visible SHP.
    let items = draw(3, view(x), scene);
    let body = items.iter().find(|i| i.group == Group::Infantry).unwrap();
    assert!(!scene.is_rgba(body.image));
    assert_eq!((body.x, body.y), (x - 1, y - 1));
    assert_eq!(scene.images[body.image as usize].pixels()[0], 4);
    assert!(items.iter().any(|i| i.paint == Paint::Shadow));
    // Here the sheet would be visible, but the stock rectangle is outside.
    assert!(draw(3, view(x + 8), scene).is_empty());
    assert_eq!(painter.frames_for_test().cpu_bytes(), cap);
    assert_eq!(painter.frames_for_test().len(), 3);
}

/// spec: S-0517 claim 4, S-0109 claims 26, 28 and 29. Resume an unlinked
/// playback with a fresh painter so each case controls the sheet cache and SHP.
fn with_shadowless_deploy(
    configure: impl FnOnce(&mut Assets),
    warm_cell: Option<u32>,
    check: impl FnOnce(&mut super::live::Live, &Inputs<'_>, &mut Scene, u32, (i32, i32)),
) {
    use glasnost_sim::econ::inplace::Form;
    super::live_tests::with_deployers(
        1,
        false,
        |_, _| {},
        |seed, inputs, _, ids| {
            let mut assets = inputs.assets.clone();
            configure(&mut assets);
            let inputs = Inputs {
                assets: &assets,
                ..*inputs
            };
            let (mut built, mut painter) = build_parts(&inputs, true);
            if let Some(cell) = warm_cell {
                let frames = painter.frames_for_test();
                let sheet = &assets.modern.sprites[b"FOLDX.SHP".as_slice()];
                frames.set_cpu_cap(2 * 2 * 5);
                frames
                    .try_get_sprite(&mut built.scene, sheet, cell, 1)
                    .unwrap();
                assert_eq!(frames.cpu_bytes(), 2 * 2 * 5);
            }
            let mut live = super::live::Live::new(
                &inputs,
                &mut built,
                painter,
                (
                    seed.world.clone(),
                    seed.rules.clone(),
                    seed.setup.clone(),
                    Vec::new(),
                ),
            );
            let id = ids[0];
            let pos = live.world.obj(id).unwrap().pos;
            live.world.obj_mut(id).unwrap().econ.deploy.form = Form::Deploying { since: 0 };
            glasnost_sim::combat::effects::anim(&mut live.world, "FOLDX", pos);
            live.resume();
            let hash = glasnost_sim::save::state_hash(&live.world);
            check(
                &mut live,
                &inputs,
                &mut built.scene,
                super::live::sim_code(id),
                project_lifted(pos.x, pos.y, pos.z),
            );
            assert_eq!(glasnost_sim::save::state_hash(&live.world), hash);
        },
    );
}

fn custom_vehicle_drawn(scene: &Scene, code: u32) -> bool {
    scene
        .items
        .iter()
        .any(|i| i.object == Some(code) && i.group == Group::Vehicles && scene.is_rgba(i.image))
}

/// spec: S-0102 F6, S-0109 claims 10 and 26. Only the stock colour pixel
/// is in view. A resident replacement displaces it even when the cache is full.
#[test]
fn resumed_deploy_uses_the_drawable_sprite_at_its_own_offset() {
    for warm_cell in [0, 1] {
        with_shadowless_deploy(
            |assets| {
                let pixels = RgbaImage::from_pixel(8, 2, image::Rgba([1, 2, 3, 255]));
                let sheet = crate::art::EffectGrid::new("fold.png".into(), 4, 1, [80, 0], 1)
                    .with_decoded(Arc::new(pixels), 1)
                    .unwrap();
                assets.modern.sprites.insert(b"FOLDX.SHP".to_vec(), sheet);
            },
            Some(warm_cell),
            |live, inputs, scene, code, (x, y)| {
                // FOLDX has YDrawOffset=100. Keep the vehicle in view too.
                live.battlefield = Some(((x - 32, y - 32), (64, 144)));
                live.keep_all_objects = true;
                live.redraw(inputs, scene);
                assert_eq!(live.deploy_work.emission_checks, 1);
                assert_eq!(live.counts.anims_drawn, 1);
                let effect = scene
                    .items
                    .iter()
                    .find(|i| i.group == Group::Effects)
                    .unwrap();
                let resident = warm_cell == 0;
                assert_eq!(scene.is_rgba(effect.image), resident);
                assert_eq!(
                    (effect.x, effect.y),
                    (x - 1 + if resident { 80 } else { 0 }, y + 99)
                );
                assert_ne!(scene.images[effect.image as usize].pixels()[0], 0);
                assert_eq!(custom_vehicle_drawn(scene, code), resident);
            },
        );
    }
}

/// spec: S-0109 claims 10 and 26. A 320×240 clip exceeds one redraw's
/// scan budget. Each one-pixel pan starts a new query at indexed 1×.
#[test]
fn resumed_deploy_keeps_the_pose_while_indexed_coverage_is_pending() {
    use glasnost_fmt::{
        image::IndexedImage,
        shp::{ShpWriter, WriteFrame},
    };
    for last_opaque in [false, true] {
        with_shadowless_deploy(
            |assets| {
                let mut pixels = vec![0; 512 * 512];
                // The last sample after panning three pixels, including the
                // animation's 100-pixel vertical draw shift.
                pixels[(256 + 120 - 100 - 1) * 512 + (256 + 160 + 3 - 1)] = u8::from(last_opaque);
                let shp = ShpWriter {
                    width: 512,
                    height: 512,
                    frames: (0..4)
                        .map(|_| WriteFrame {
                            x: 0,
                            y: 0,
                            image: IndexedImage::new(512, 512, pixels.clone()).unwrap(),
                            compression: 1,
                        })
                        .collect(),
                };
                assets.insert(b"foldx.shp", shp.write());
            },
            None,
            |live, inputs, scene, code, (x, y)| {
                assert!(!inputs.options.xbrz_upscale);
                for dx in 0..=3 {
                    live.battlefield = Some(((x - 160 + dx, y - 120), (320, 240)));
                    live.redraw(inputs, scene);
                    assert_eq!(live.deploy_work.emission_checks, 1);
                    let effect = scene
                        .items
                        .iter()
                        .find(|i| i.group == Group::Effects)
                        .unwrap();
                    assert!(!scene.is_rgba(effect.image));
                    assert_eq!(scene.image_scale(effect.image), 1);
                    assert!(live.has_pending_redraw());
                    assert!(custom_vehicle_drawn(scene, code));
                }
                // A stable clip finishes on the next pass and reuses the result.
                for _ in 0..2 {
                    live.redraw(inputs, scene);
                    assert!(!live.has_pending_redraw());
                    assert_eq!(custom_vehicle_drawn(scene, code), !last_opaque);
                }
            },
        );
    }
}

/// spec: S-0007 claim 13, S-0102 claim 23, S-0402 claim 5a. Theater sprite
/// names and terrain tiles share extensions. The harvesting image has a
/// fixed name. Only map colour frames are eligible in either case.
#[test]
fn theater_sprite_uses_its_resolved_name_and_only_replaces_colour() {
    let (mut import, catalogue, mut assets) = context();
    let tree = import.arts.get_mut(&(Kind::TerrainObjects, 0)).unwrap();
    tree.sprite = Some(b"treex.tem".to_vec());
    let shp = assets.get(b"treex.shp").unwrap().to_vec();
    assets.insert(b"treex.tem", shp.clone());
    for name in [b"unrelated.tem".as_slice(), b"FOG.SHP", b"OREGATH.SHP"] {
        assets.insert(name, shp.clone());
    }
    let tile = assets.get(b"clr01.tem").unwrap().to_vec();
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":[
            {"sprite":"CLR01.tem","file":"paint.png"},
            {"sprite":"unrelated.tem","file":"paint.png"},
            {"sprite":"FOG.SHP","file":"paint.png"},
            {"sprite":"OREGATH.SHP","file":"paint.png"},
            {"sprite":"TREEX.TEM","file":"paint.webp"}
        ]}),
        &[],
    );
    assert_eq!(warnings.len(), 3);
    assert!(warnings.iter().any(|w| w.contains("FOG.SHP")));
    assert!(
        assets
            .modern
            .sprites
            .contains_key(super::harvesting::SPRITE_FILE)
    );
    assert!(
        warnings
            .iter()
            .all(|w| w.contains("not a resolved colour sprite"))
    );
    assert_eq!(assets.get(b"clr01.tem").unwrap(), tile);
    let doc = Document::parse(
        b"[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,10,10\n\
          LocalSize=0,0,10,10\n[Terrain]\n9006=TREEX\n",
        Quirks::default(),
        &mut Vec::new(),
    );
    let map = decode(&doc, &DecodeContext::default()).map;
    let palettes = PaletteState::at_program_start(None, None, PaletteQuirks::default());
    let built = build(
        &map,
        &import,
        &catalogue,
        &palettes,
        &assets,
        &Options::default(),
    );
    let items = built
        .scene
        .items
        .iter()
        .filter(|item| {
            item.object
                .is_some_and(|o| built.objects[o as usize].kind == "terrain object")
        })
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 2);
    let body = items.iter().find(|i| i.paint != Paint::Shadow).unwrap();
    let shadow = items.iter().find(|i| i.paint == Paint::Shadow).unwrap();
    assert_eq!(pixels(&built.scene, body.image).len(), 24);
    assert!(!built.scene.is_rgba(shadow.image));
    assert_eq!(built.scene.images[shadow.image as usize].pixels(), &[2; 4]);
}

/// spec: S-0007 and S-0411. Type indices are those in the resolved
/// registry. The fit applies to every supported format.
#[test]
fn icons_cover_every_type_and_format() {
    let (import, _, mut assets) = context();
    let entries = json!([
        {"icon":"carx","file":"PAINT.PNG"},{"icon":"HUTX","file":"paint.webp"},
        {"icon":"jetx","file":"paint.jpg"},{"icon":"MANX","file":"paint.jpeg"}
    ]);
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":entries}),
        &[],
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(assets.modern.icons.len(), 4);
    for (ty, icon) in &assets.modern.icons {
        assert_eq!(icon.dimensions(), (68, 45));
        let alpha = icon.get_pixel(0, 0)[3];
        assert_eq!(
            alpha,
            if matches!(ty.kind, SimKind::Vehicle | SimKind::Building) {
                0
            } else {
                255
            }
        );
    }
}

#[test]
fn package_models_sheets_and_icons_use_only_the_packaged_resources() {
    let (import, _, assets) = context_with(&format!("{RULES}\n[AircraftTypes]\n1=JETX\n"));
    let manifest = json!({"version":1,"entries":[
        {"sprite":"MANX.shp","file":"PAINT.PNG","first":3},
        {"icon":"carx","file":"paint.png"},
        {"model":"CARX","file":"body.obj"},
        {"model":"JETX","file":"plane.obj"}
    ]});
    let bundle = crate::art::Bundle::new(
        [
            ("pack.json".into(), manifest.to_string().into_bytes()),
            ("paint.png".into(), picture(ImageFormat::Png)),
            ("body.obj".into(), WEDGE.to_vec()),
            (
                "plane.obj".into(),
                [b"mtllib local.mtl\n".as_slice(), WEDGE].concat(),
            ),
        ]
        .into_iter(),
    )
    .unwrap();
    let vfs = crate::art::tests::picked(vec![("local.mtl", b"newmtl gold\nKd 1 1 0".to_vec())]);
    let mut r = glasnost_rules::schema::Ruleset::default();
    r.registries.insert("vehicles".into(), vec!["CARX".into()]);
    let mut warnings = Vec::new();
    let layers = [("Pack".to_owned(), Arc::new(bundle))];
    let pack = block_on(crate::art::load(
        &vfs,
        &layers,
        &import,
        &assets,
        Some(&SimRules::new(&r, "test")),
        &mut warnings,
    ));
    assert_eq!(pack.icons.len(), 1);
    assert!(pack.sprites.contains_key(b"MANX.SHP".as_slice()));
    assert!(pack.models.contains_key(&(Kind::Vehicles, 0)));
    assert!(!pack.models.contains_key(&(Kind::Aircraft, 0)));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("missing from the mod"), "{warnings:?}");
}

/// Resolved terrain, smudge and overlay art can be absent from the map's
/// working set. Don't let it crowd real errors out of the diagnostics.
#[test]
fn inactive_resolved_sprites_leave_room_for_actionable_warnings() {
    let (mut import, _, mut assets) = context();
    let mut entries = Vec::new();
    for i in 1..=25 {
        let name = format!("TREE{i}.tem");
        import.arts.insert(
            (Kind::TerrainObjects, i),
            super::tests::art_of("TREE", &name),
        );
        entries.push(json!({"sprite":name,"file":"paint.png"}));
    }
    entries.push(json!({"sprite":"unknown.shp","file":"paint.png"}));
    entries.push(json!({"sprite":"treex.shp","file":"missing.png"}));
    entries.push(json!({"sprite":"manx.shp","file":"paint.webp"}));
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":entries}),
        &[],
    );
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("unknown.shp"));
    assert!(warnings[1].contains("missing.png"));
    assert_eq!(assets.modern.sprites.len(), 1);
    assert!(assets.modern.sprites.contains_key(b"MANX.SHP".as_slice()));
}

#[test]
fn only_bad_entries_are_skipped_with_bounded_diagnostics() {
    let (import, _, mut assets) = context();
    let entries = json!([
        {"sprite":"manx.shp","file":"paint.png","columns":0},
        {"sprite":"manx.shp","file":"paint.png","columns":4},
        {"sprite":"manx.shp","file":"paint.png","first":40},
        {"sprite":"manx.shp","file":"paint.png","rows":"two"},
        {"sprite":"manx.shp","file":"paint.png","rows":2,"offset":[0,9999]},
        {"sprite":"manx.shp","file":"paint.png","model":"CARX"},
        {"sprite":"manx.shp","file":"../folder/secret.png"},
        {"sprite":"manx.shp","file":"large.png"},
        {"sprite":"manx.shp","file":"paint.webp"},
        {"sprite":"MANX.shp","file":"paint.jpg"},
        {"model":"CARX","file":"broken.glb"},
        {"model":"CARX","file":"missing.obj"},
        {"model":"CARX","file":"bad.obj","size":129},
        {"model":"CARX","file":"bad.obj"},
        {"icon":"CARX","file":"paint.png"},
        {"icon":"CARX","file":"paint.jpg"}
    ]);
    let mut large = Cursor::new(Vec::new());
    RgbaImage::new(513, 1)
        .write_to(&mut large, ImageFormat::Png)
        .unwrap();
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":entries}),
        &[
            ("large.png", large.get_ref()),
            ("broken.glb", b"glTF"),
            ("bad.obj", b"v NaN 0 0"),
        ],
    );
    assert_eq!(warnings.len(), 14, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|s| s.contains("entry") && !s.contains("secret"))
    );
    assert!(warnings.iter().any(|s| s.contains("duplicate")));
    assert!(warnings.iter().any(|s| s.contains("512")));
    assert_eq!(assets.modern.sprites.len(), 1);
    assert_eq!(assets.modern.icons.len(), 1);
    assert!(assets.modern.models.is_empty());
    assert_eq!(
        assets.modern.icons.values().next().unwrap().get_pixel(0, 0)[3],
        0
    );
    // A bad model has left the legacy vehicle fully usable.
    let (_, catalogue, _) = context();
    let doc = Document::parse(PLACED_CAR, Quirks::default(), &mut Vec::new());
    let map = decode(&doc, &DecodeContext::default()).map;
    let palettes = PaletteState::at_program_start(None, None, PaletteQuirks::default());
    let built = build(
        &map,
        &import,
        &catalogue,
        &palettes,
        &assets,
        &Options::default(),
    );
    let car = built
        .scene
        .items
        .iter()
        .find(|i| i.group == Group::Vehicles)
        .unwrap();
    assert_eq!(built.scene.images[car.image as usize].pixels()[0], 7);
    for (version, n) in [(2, 1), (1, 257), (1, 256)] {
        let warnings = install(
            &import,
            &mut assets,
            json!({"version":version,"entries":vec![json!({});n]}),
            &[],
        );
        assert!(assets.modern.sprites.is_empty());
        assert_eq!(warnings.len(), if n == 256 { 25 } else { 1 });
    }
}

const WEDGE: &[u8] =
    b"v -1 0 -1\nv 1 0 -1\nv 0 0 2\nv -1 1 -1\nf 1 2 3\nf 1 3 4\nf 2 3 4\nf 1 2 4\n";

/// spec: S-0007 A22(e). An identifier can occur in more than one type
/// list. Optional artwork can target each independently.
#[test]
fn shared_type_names_require_a_kind_and_resolve_independently() {
    let (import, _, mut assets) = context_with("[VehicleTypes]\n1=DUAL\n[AircraftTypes]\n1=DUAL\n");
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":[
            {"model":"DUAL","file":"one.obj"},
            {"icon":"dual","file":"paint.png"},
            {"model":"dual","kind":"aircraft","file":"one.obj","size":43},
            {"model":"DUAL","kind":"VEHICLE","file":"one.obj","size":79},
            {"icon":"dual","kind":"aircraft","file":"paint.jpg"},
            {"icon":"DUAL","kind":"vehicle","file":"paint.webp"},
            {"model":"dual","kind":"building","file":"one.obj"},
            {"icon":"CARX","kind":"aircraft","file":"paint.webp"}
        ]}),
        &[("one.obj", WEDGE)],
    );
    assert_eq!(warnings.len(), 4, "{warnings:?}");
    assert!(
        warnings[..2]
            .iter()
            .all(|w| w.contains("ambiguous") && w.contains("kind"))
    );
    let models = &assets.modern.models;
    assert_eq!(models.len(), 2);
    assert_eq!(models[&(Kind::Aircraft, 0)].size, 43);
    assert_eq!(models[&(Kind::Vehicles, 0)].size, 79);
    let icons = &assets.modern.icons;
    assert_eq!(icons.len(), 2);
    for (kind, alpha) in [(SimKind::Vehicle, 0), (SimKind::Aircraft, 255)] {
        let ty = glasnost_sim::econ::TypeRef { kind, index: 1 };
        assert_eq!(icons[&ty].get_pixel(0, 0)[3], alpha);
    }
}

#[test]
fn model_reservations_cover_all_headings_and_charge_each_mapping() {
    let mut types = String::new();
    let mut entries = Vec::new();
    // Fifteen full-sized entries leave space for a small one. Reusing the
    // mesh must not bypass the per-entry reservation of cached poses.
    for i in 1..=17 {
        types.push_str(&format!("{i}=UNIT{i}\n"));
        let size = if i == 17 { 32 } else { 128 };
        entries.push(json!({"model":format!("UNIT{i}"),"file":"wedge.obj","size":size}));
    }
    let (import, _, mut assets) = context_with(&format!("[VehicleTypes]\n{types}"));
    let warnings = install(
        &import,
        &mut assets,
        json!({"version":1,"entries":entries}),
        &[("wedge.obj", WEDGE)],
    );
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("UNIT16") && warnings[0].contains("model pixel limit"));
    let models = &assets.modern.models;
    assert_eq!(models.len(), 16);
    assert_eq!(models[&(Kind::Vehicles, 0)].size, 128);
    assert_eq!(models[&(Kind::Vehicles, 16)].size, 32);
}

/// spec: S-0105 claims 1, 3, 40 and S-0102 claim 18. Compare actual
/// pixels as well as scene ids so a cached but unrotated image cannot pass.
#[test]
fn vehicle_and_flying_aircraft_keep_separate_poses_and_ground_shadows() {
    on_map(
        &format!("{RULES}\n[AircraftTypes]\n1=JETX\n"),
        json!([
            {"model":"CARX","file":"wedge.obj","size":49},
            {"model":"JETX","file":"WEDGE.OBJ","size":80,"yaw":90},
        ]),
        &[("wedge.obj", WEDGE)],
        |inputs| {
            let (built, mut painter) = build_parts(inputs, true);
            let mut scene = built.scene;
            let mut draw = |air, body, turret, z, scene: &mut Scene| {
                let mut m = unit(if air { Kind::Aircraft } else { Kind::Vehicles });
                m.body = body;
                m.turret = turret;
                if air {
                    m.pos.2 = z;
                    m.above = z;
                    m.shadow = Some(ShadowAnchor {
                        ground: 0,
                        deck: false,
                    });
                    m.attitude = Attitude::Flying {
                        height: z,
                        speed: 0,
                        turn: 0,
                        crashing: false,
                        tumble: (0, 0),
                    };
                }
                let (entries, _) = painter.mobiles(inputs, scene, &[m]);
                let items = &entries[0].items;
                assert_eq!(items.len(), 2, "one shadow and one complete body");
                assert_eq!(items[0].paint, Paint::Shadow);
                assert_eq!(items[1].object, Some(45));
                assert_eq!(items[1].test, DepthTest::Reader);
                assert!(matches!(
                    items[1].depth,
                    ItemDepth::Profile {
                        profile: Profile::Upright,
                        ..
                    }
                ));
                assert_eq!(
                    items[1].group,
                    if air {
                        Group::Aircraft
                    } else {
                        Group::Vehicles
                    }
                );
                (items[1].image, items[1].y, items[0].image, items[0].y)
            };
            let car = draw(false, 0, 0, 0, &mut scene);
            assert_eq!(draw(false, 16, 16384, 0, &mut scene), car);
            let turned = draw(false, 16384, 0, 0, &mut scene);
            assert_ne!(pixels(&scene, car.0), pixels(&scene, turned.0));
            let plane = draw(true, 0, 0, 800, &mut scene);
            assert_ne!(plane.0, car.0);
            assert!(pixels(&scene, plane.0).len() > pixels(&scene, car.0).len());
            assert_eq!(draw(true, 16384, 0, 800, &mut scene), plane);
            let bank = draw(true, 0, 16384, 800, &mut scene);
            assert_ne!(pixels(&scene, bank.0), pixels(&scene, plane.0));
            let count = scene.images.len();
            let high = draw(true, 0, 0, 1600, &mut scene);
            assert!(high.1 < plane.1);
            assert_eq!((high.2, high.3), (plane.2, plane.3));
            assert_eq!(scene.images.len(), count);
        },
    );
}

#[test]
fn invisible_models_fall_back_to_the_whole_legacy_vehicle() {
    let obj = b"mtllib zero.mtl\nusemtl glass\nv 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
    on_map(
        RULES,
        json!([{"model":"CARX","file":"zero.obj"}]),
        &[("zero.obj", obj), ("zero.mtl", b"newmtl glass\nd 0\n")],
        |inputs| {
            let (built, mut painter) = build_parts(inputs, true);
            let mut scene = built.scene;
            let mut last = None;
            for frame in 0..3 {
                let (entries, notes) = painter.mobiles(inputs, &mut scene, &[unit(Kind::Vehicles)]);
                assert_eq!(
                    notes.iter().any(|n| n.contains("could not draw facing")),
                    frame == 0
                );
                let items = &entries[0].items;
                assert_eq!(items.len(), 2);
                assert!(!scene.is_rgba(items[0].image));
                assert_eq!(items[1].paint, Paint::Shadow);
                let ids = (items[0].image, items[1].image, scene.images.len());
                if let Some(prev) = last {
                    assert_eq!(ids, prev);
                }
                last = Some(ids);
            }
        },
    );
}

/// An invisible model can have a fallback well outside its own bounds.
/// A successful model still takes priority even when only the fallback
/// would be in view.
#[test]
fn offscreen_model_respects_the_visible_fallback_on_first_and_later_draws() {
    let invisible = b"mtllib zero.mtl\nusemtl glass\nv 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
    for (model, expected) in [(invisible.as_slice(), 1), (WEDGE, 0)] {
        on_map(
            RULES,
            json!([
                {"model":"CARX","file":"one.obj","size":32},
                {"sprite":"CARX.SHP","file":"paint.png","offset":[512,0]}
            ]),
            &[("one.obj", model), ("zero.mtl", b"newmtl glass\nd 0\n")],
            |inputs| {
                let (built, mut painter) = build_parts(inputs, true);
                let mut scene = built.scene;
                let units = [unit(Kind::Vehicles)];
                let (x, y, z) = units[0].pos;
                let (px, py) = project_lifted(x, y, z);
                let (x, y) = (i64::from(px), i64::from(py));
                painter.object_view = Some([x + 66, y - 100, x + 600, y + 100]);
                for _ in 0..2 {
                    let (entries, _) = painter.mobiles(inputs, &mut scene, &units);
                    let items = &entries[0].items;
                    assert_eq!(items.len(), expected);
                    if let Some(body) = items.first() {
                        assert_eq!((body.x, body.y), (px + 512 - 3, py - 2));
                        assert!(scene.is_rgba(body.image));
                    }
                }
            },
        );
    }
}

/// A placed unit and a live one share the same rendering rules. The
/// replacement must respect a nearer map writer (S-0102 claims 9 and 10).
#[test]
fn placed_model_is_occluded_and_picked_by_its_actual_visible_pixels() {
    use glasnost_fmt::image::IndexedImage;
    use glasnost_render::{
        compose::{ComposeQuirks, DEPTH_REFERENCE},
        scene::{Filter, View},
    };
    on_map(
        RULES,
        json!([{"model":"carx","file":"one.obj"}]),
        &[("one.obj", WEDGE)],
        |inputs| {
            let doc = Document::parse(PLACED_CAR, Quirks::default(), &mut Vec::new());
            let map = decode(&doc, &DecodeContext::default()).map;
            let mut scene = build(
                &map,
                inputs.import,
                inputs.catalogue,
                inputs.palettes,
                inputs.assets,
                inputs.options,
            )
            .scene;
            let body = *scene
                .items
                .iter()
                .find(|i| i.group == Group::Vehicles)
                .unwrap();
            assert!(scene.is_rgba(body.image));
            let mask = &scene.images[body.image as usize];
            let (w, h) = (mask.width(), mask.height());
            let opaque = mask.pixels().iter().position(|&i| i != 0).unwrap();
            let clear = mask.pixels().iter().position(|&i| i == 0).unwrap();
            let view = View {
                origin: (body.x, body.y),
                size: (w, h),
                reference: DEPTH_REFERENCE,
            };
            let pick = |scene: &Scene, p: usize| {
                scene.object_at(
                    body.x + (p % w as usize) as i32,
                    body.y + (p / w as usize) as i32,
                    &view,
                    &Filter::default(),
                    &ComposeQuirks::default(),
                )
            };
            let mut wall = body;
            wall.object = Some(9999);
            wall.test = DepthTest::Writer;
            wall.paint = Paint::Row(scene.add_row([123; 256]));
            wall.image =
                scene.add_image(IndexedImage::new(w, h, vec![1; (w * h) as usize]).unwrap());
            let ItemDepth::Profile { bias, .. } = body.depth else {
                panic!("expected a profile")
            };
            for nearer in [false, true] {
                wall.depth = ItemDepth::Profile {
                    profile: Profile::Upright,
                    bias: bias + if nearer { -10 } else { 10 },
                    companion: None,
                };
                scene.items = vec![wall, body];
                assert_eq!(
                    pick(&scene, opaque),
                    if nearer { wall.object } else { body.object }
                );
                assert_eq!(pick(&scene, clear), wall.object);
                let frame = scene.compose(&view, &Filter::default(), &ComposeQuirks::default());
                assert_eq!(frame.color[opaque] == 123, nearer);
            }
        },
    );
}

/// spec: S-0102 claim 22, S-0105 claim 12. A single semi-transparent
/// replacement must not be accumulated once for each turret part.
#[test]
fn sprite_turret_preserves_colour_without_double_blending() {
    for repeat in [true, false] {
        let mut entry = json!({"sprite":"carx.shp","file":"paint.png"});
        if !repeat {
            entry["first"] = json!(6);
        }
        on_map(
            &format!("{RULES}\n[CARX]\nTurret=yes\n"),
            json!([entry]),
            &[],
            |inputs| {
                let (built, mut painter) = build_parts(inputs, true);
                let mut scene = built.scene;
                let (entries, _) = painter.mobiles(inputs, &mut scene, &[unit(Kind::Vehicles)]);
                let items = &entries[0].items;
                assert_eq!(items[0].paint, Paint::Shadow);
                assert!(!scene.is_rgba(items[0].image));
                // A single upright rectangle means one depth anchor and
                // one cloak blend, even when the turret is still indexed.
                assert_eq!(items.len(), 2);
                let body = items[1];
                let source = image::load_from_memory(&picture(ImageFormat::Png))
                    .unwrap()
                    .to_rgba8();
                let mask = &scene.images[body.image as usize];
                assert_eq!((mask.width(), mask.height()), (6, 4));
                let rgba = pixels(&scene, body.image);
                let colours = scene.rgb_indices(body.image).unwrap();
                for (x, y, p) in source.enumerate_pixels() {
                    if !repeat && (2..4).contains(&x) && (1..3).contains(&y) {
                        assert_eq!(mask.get(x, y), Some(255)); // opaque turret
                        assert_eq!(colours[(y * 6 + x) as usize][3], 21);
                    } else if p[3] == 0 {
                        assert_eq!(mask.get(x, y), Some(0));
                        assert_eq!(rgba[(y * 6 + x) as usize][3], 0);
                    } else {
                        assert_eq!(rgba[(y * 6 + x) as usize], p.0);
                    }
                }
                let mut cloaked = items.clone();
                super::live::cloak_items(
                    glasnost_sim::cloak::view::Look::Translucent50,
                    false,
                    None,
                    &mut cloaked,
                );
                assert_eq!(cloaked.len(), 1);
                assert!(matches!(cloaked[0].paint, Paint::Translucent(..)));
                assert_eq!(cloaked[0].image, body.image);
                let count = scene.images.len();
                for _ in 0..8 {
                    painter.end_redraw(&mut scene);
                }
                assert_eq!(scene.images[body.image as usize].width() == 0, !repeat);
                let (again, _) = painter.mobiles(inputs, &mut scene, &[unit(Kind::Vehicles)]);
                assert_eq!(again[0].items[1].image, body.image);
                assert_eq!(scene.images.len(), count);
                assert_eq!(scene.images[body.image as usize].width(), 6);
            },
        );
    }
}

/// spec: S-0102 F6, S-0105 claim 12. Test the composite's drawing rectangle.
#[test]
fn offscreen_turrets_do_not_exhaust_the_visible_composite_budget() {
    let mut buffer = Cursor::new(Vec::new());
    RgbaImage::from_pixel(512, 512, image::Rgba([1, 2, 3, 200]))
        .write_to(&mut buffer, ImageFormat::Png)
        .unwrap();
    on_map(
        &format!("{RULES}\n[CARX]\nTurret=yes\n"),
        json!([{"sprite":"CARX.SHP","file":"large.png","first":6}]),
        &[("large.png", buffer.get_ref())],
        |inputs| {
            // Enough distinct original turret frames to fill the cache
            // with sixteen 512 × 512 bodies before the one in view.
            let mut assets = inputs.assets.clone();
            assets.insert(b"carx.shp", super::tests::shp((10, 10), 64, (2, 2), (4, 4)));
            let inputs = Inputs {
                assets: &assets,
                ..*inputs
            };
            let (built, mut painter) = build_parts(&inputs, true);
            let mut scene = built.scene;
            let units: Vec<_> = (0..=16)
                .map(|i| {
                    let mut m = unit(Kind::Vehicles);
                    m.turret = i * 2048;
                    if i < 16 {
                        m.pos.0 += 6 * 256;
                        m.pos.1 -= 6 * 256;
                    }
                    m
                })
                .collect();
            let p = units[16].pos;
            let (x, y) = project_lifted(p.0, p.1, p.2);
            let (x, y) = (i64::from(x), i64::from(y));
            painter.object_view = Some([x - 8, y - 8, x + 8, y + 8]);
            let (entries, _) = painter.mobiles(&inputs, &mut scene, &units);
            assert!(entries[16].items.iter().any(|i| scene.is_rgba(i.image)));
            assert!(entries[..16].iter().all(|e| e.items.is_empty()));
            // The very last column is visible even with the anchor,
            // original turret and shadow entirely outside the view.
            for dx in [255, 256] {
                painter.object_view = Some([x + dx, y, x + dx + 1, y + 1]);
                let (entries, _) = painter.mobiles(&inputs, &mut scene, &units[16..]);
                assert_eq!(entries[0].items.len(), usize::from(dx == 255));
            }
        },
    );
}

/// An offscreen model can have a much wider, visible mixed fallback.
/// Probe whether the model draws before allocating a composite that
/// would never be shown.
#[test]
fn a_valid_model_never_caches_its_speculative_turret_fallback() {
    let hidden = b"mtllib zero.mtl\nusemtl glass\nv 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
    for (model, expected) in [(WEDGE, 0), (hidden.as_slice(), 1)] {
        on_map(
            &format!("{RULES}\n[CARX]\nTurret=yes\n"),
            json!([
                {"model":"CARX","file":"one.obj","size":8},
                {"sprite":"carx.shp","file":"paint.png","first":6,"offset":[40,0]},
            ]),
            &[("one.obj", model), ("zero.mtl", b"newmtl glass\nd 0\n")],
            |inputs| {
                let (built, mut painter) = build_parts(inputs, true);
                let mut scene = built.scene;
                let units = [unit(Kind::Vehicles)];
                let (x, y, z) = units[0].pos;
                let (x, y) = project_lifted(x, y, z);
                let (x, y) = (i64::from(x), i64::from(y));
                painter.object_view = Some([x + 39, y - 1, x + 41, y + 1]);
                for _ in 0..2 {
                    let (entries, _) = painter.mobiles(inputs, &mut scene, &units);
                    assert_eq!(entries[0].items.len(), expected);
                    // The model is at most 10 pixels wide and the sheet
                    // cell is 6. Only a combined image spans the gap.
                    let mixed = scene
                        .images
                        .iter()
                        .enumerate()
                        .filter(|(id, img)| scene.is_rgba(*id as u32) && img.width() > 40)
                        .count();
                    assert_eq!(mixed, expected);
                }
            },
        );
    }
}

#[test]
fn oversized_turret_composition_falls_back_to_the_complete_original() {
    on_map(
        &format!("{RULES}\n[CARX]\nTurret=yes\n"),
        json!([{"sprite":"CARX.SHP","file":"paint.png","first":6,"offset":[512,0]}]),
        &[],
        |inputs| {
            let (built, mut painter) = build_parts(inputs, true);
            let mut scene = built.scene;
            let (entries, _) = painter.mobiles(inputs, &mut scene, &[unit(Kind::Vehicles)]);
            let items = &entries[0].items;
            assert_eq!(items.len(), 2);
            let body = items[1];
            assert!(!scene.is_rgba(body.image));
            assert_eq!(scene.images[body.image as usize].pixels(), &[21; 4]);

            // Only the left edge of the original body is inside the
            // viewport. Neither the displaced replacement nor the
            // original turret overlaps it, but their union is too wide.
            use glasnost_fmt::{
                image::IndexedImage,
                shp::{ShpWriter, WriteFrame},
            };
            let frames = (0..32)
                .map(|i| {
                    let side = if i == 6 { 8 } else { 2 };
                    let at = (10 - side) as u16 / 2;
                    WriteFrame {
                        x: at,
                        y: at,
                        image: IndexedImage::new(side, side, vec![i + 1; (side * side) as usize])
                            .unwrap(),
                        compression: 1,
                    }
                })
                .collect();
            let mut assets = inputs.assets.clone();
            assets.insert(
                b"carx.shp",
                ShpWriter {
                    width: 10,
                    height: 10,
                    frames,
                }
                .write(),
            );
            let inputs = Inputs {
                assets: &assets,
                ..*inputs
            };
            let (built, mut painter) = build_parts(&inputs, true);
            let mut scene = built.scene;
            let units = [unit(Kind::Vehicles)];
            let (x, y, z) = units[0].pos;
            let (x, y) = project_lifted(x, y, z);
            let (x, y) = (i64::from(x), i64::from(y));
            painter.object_view = Some([x - 4, y - 1, x - 2, y + 1]);
            let (entries, _) = painter.mobiles(&inputs, &mut scene, &units);
            assert_eq!(entries[0].items.len(), 1);
            let image = entries[0].items[0].image;
            assert!(!scene.is_rgba(image));
            assert_eq!(scene.images[image as usize].width(), 8);
            assert_eq!(scene.images[image as usize].get(0, 0), Some(7));
        },
    );
}

#[test]
fn layered_art_packs_merge_per_target_clear_stale_hd_icons_and_isolate_namespaces() {
    let (import, catalogue, mut assets) =
        context_with(&format!("{RULES}\n[AircraftTypes]\n1=JETX\n"));
    let mut r = glasnost_rules::schema::Ruleset::default();
    for (group, name) in [
        ("buildings", "HUTX"),
        ("vehicles", "CARX"),
        ("aircraft", "JETX"),
        ("infantry", "MANX"),
    ] {
        r.registries.insert(group.into(), vec![name.into()]);
    }
    let rules = SimRules::new(&r, "test");

    let solid_png = |w, h, rgba: [u8; 4]| {
        let mut out = Cursor::new(Vec::new());
        RgbaImage::from_pixel(w, h, image::Rgba(rgba))
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    };
    let obj_red = b"v -1 0 -1\nv 1 0 -1\nv 0 1 1\nf 1 2 3\n";
    let obj_tall = b"v -1 0 -2\nv 1 0 -2\nv 0 2 2\nf 1 2 3\n";

    // Layer A (v2): provides HD icon for HUTX, 1x icon for CARX, sprite MANX.SHP,
    // model CARX, and a shared-name file `shared.png` (red).
    let manifest_a = json!({"version": 2, "entries": [
        {"icon": "HUTX", "file": "shared.png", "scale": 2},
        {"icon": "CARX", "file": "shared.png"},
        {"sprite": "MANX.SHP", "file": "sheet.png", "columns": 1, "rows": 1},
        {"model": "CARX", "file": "hull.obj", "size": 24}
    ]});
    let bundle_a = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_a.to_string().into_bytes()),
                ("shared.png".into(), solid_png(8, 8, [255, 0, 0, 255])),
                ("sheet.png".into(), solid_png(4, 4, [200, 10, 10, 255])),
                ("hull.obj".into(), obj_red.to_vec()),
                ("only_in_a.png".into(), solid_png(4, 4, [1, 2, 3, 255])),
            ]
            .into_iter(),
        )
        .unwrap(),
    );

    // Layer B (v1): overrides HUTX icon with 1x (must clear stale HD icon from A!),
    // adds JETX model, overrides TREEX.SHP sprite (coexisting with MANX.SHP from A),
    // uses the same filename `shared.png` (green) and `hull.obj` (different geometry)
    // to prove per-ZIP isolation, plus one invalid entry referencing `only_in_a.png`
    // which must fail with Layer B's mod-name prefix.
    let manifest_b = json!({"version": 1, "entries": [
        {"icon": "HUTX", "file": "shared.png"},
        {"sprite": "TREEX.SHP", "file": "sheet.png", "columns": 1, "rows": 1},
        {"model": "JETX", "file": "hull.obj", "size": 32},
        {"icon": "MANX", "file": "shared.png"}
    ]});
    let bundle_b = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_b.to_string().into_bytes()),
                ("shared.png".into(), solid_png(4, 4, [0, 255, 0, 255])),
                ("sheet.png".into(), solid_png(4, 4, [10, 200, 10, 255])),
                ("hull.obj".into(), obj_tall.to_vec()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );

    // Also test cross-layer warning prefix with a third layer referencing a bad target.
    let manifest_c = json!({"version": 1, "entries": [
        {"model": "NO_SUCH_UNIT", "file": "hull.obj"}
    ]});
    let bundle_c = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_c.to_string().into_bytes()),
                ("hull.obj".into(), obj_red.to_vec()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );

    let vfs = Vfs::default();
    let layers = [
        ("LayerA".to_owned(), bundle_a),
        ("LayerB".to_owned(), bundle_b),
        ("LayerC".to_owned(), bundle_c),
    ];
    let mut warnings = Vec::new();
    let pack = block_on(crate::art::load(
        &vfs,
        &layers,
        &import,
        &assets,
        Some(&rules),
        &mut warnings,
    ));

    // Warning from LayerC is prefixed with its mod name.
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("LayerC: glasnost-art entry 1"),
        "{warnings:?}"
    );

    // Distinct targets coexist across layers.
    let hut_ty = glasnost_sim::econ::TypeRef {
        kind: SimKind::Building,
        index: 0,
    };
    let car_ty = glasnost_sim::econ::TypeRef {
        kind: SimKind::Vehicle,
        index: 0,
    };
    let man_ty = glasnost_sim::econ::TypeRef {
        kind: SimKind::Infantry,
        index: 0,
    };
    assert_eq!(pack.icons.len(), 3);
    // CARX icon comes from Layer A (red); HUTX & MANX icons come from Layer B (green).
    assert_eq!(pack.icons[&car_ty].get_pixel(0, 0).0, [255, 0, 0, 255]);
    assert_eq!(pack.icons[&hut_ty].get_pixel(0, 0).0, [0, 255, 0, 255]);
    assert_eq!(pack.icons[&man_ty].get_pixel(0, 0).0, [0, 255, 0, 255]);
    // Layer B's 1x icon for HUTX cleared Layer A's stale HD cameo!
    assert!(
        !pack.hd_icons.contains_key(&hut_ty),
        "1x override must clear earlier layer's HD icon"
    );

    // Distinct sprites from both layers coexist and have unique Sheet IDs (no Frames collision!).
    let manx_sheet = &pack.sprites[b"MANX.SHP".as_slice()];
    let treex_sheet = &pack.sprites[b"TREEX.SHP".as_slice()];
    assert_ne!(manx_sheet.id, treex_sheet.id);
    let mut frames = crate::art::Frames::default();
    let mut scene = Scene::default();
    let manx_img = frames.get(&mut scene, manx_sheet, 0);
    let treex_img = frames.get(&mut scene, treex_sheet, 0);
    assert_ne!(manx_img, treex_img);
    assert_eq!(pixels(&scene, manx_img)[0], [200, 10, 10, 255]);
    assert_eq!(pixels(&scene, treex_img)[0], [10, 200, 10, 255]);

    // Distinct models from both layers coexist with unique Model IDs (no Poses collision!).
    let car_model = &pack.models[&(Kind::Vehicles, 0)];
    let jet_model = &pack.models[&(Kind::Aircraft, 0)];
    assert_eq!(car_model.size, 24);
    assert_eq!(jet_model.size, 32);
    let mut poses = crate::art::Poses::default();
    let car_pose = poses.get(&mut scene, car_model, 0).unwrap();
    let jet_pose = poses.get(&mut scene, jet_model, 0).unwrap();
    assert_ne!(car_pose.body.0, jet_pose.body.0);

    // Verify rendering with the merged pack works cleanly on the map.
    assets.modern = pack;
    let doc = Document::parse(&scene_map_text(), Quirks::default(), &mut Vec::new());
    let map = decode(
        &doc,
        &DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    )
    .map;
    let inputs = Inputs {
        map: &map,
        import: &import,
        catalogue: &catalogue,
        palettes: &PaletteState::at_program_start(None, None, PaletteQuirks::default()),
        assets: &assets,
        options: &Options::default(),
        rules: Some(&rules),
        cells: None,
    };
    let (built, mut painter) = build_parts(&inputs, true);
    let mut live_scene = built.scene;
    let (entries, _) = painter.mobiles(&inputs, &mut live_scene, &[unit(Kind::Vehicles)]);
    assert!(!entries[0].items.is_empty());
}

#[test]
fn articulated_model_loads_turret_and_barrel_and_updates_pixels_with_aim() {
    let body_obj = b"v -1 0 -1\nv 1 0 -1\nv 0 0.5 1.2\nf 1 2 3\n";
    let turret_obj = b"v -0.4 0 -0.2\nv 0.4 0 -0.2\nv 0 0.4 0.8\nf 1 2 3\n";
    let barrel_obj = b"v -0.1 0 0\nv 0.1 0 0\nv 0 0.15 1.4\nf 1 2 3\n";
    on_map(
        RULES,
        json!([{
            "model": "CARX",
            "file": "body.obj",
            "turret_file": "turret.obj",
            "barrel_file": "barrel.obj",
            "turret_offset": [0.0, 0.5, 0.0],
            "barrel_offset": [0.0, 0.2, 0.4],
            "size": 36
        }]),
        &[
            ("body.obj", body_obj),
            ("turret.obj", turret_obj),
            ("barrel.obj", barrel_obj),
        ],
        |inputs| {
            let (built, mut painter) = build_parts(inputs, true);
            let mut scene = built.scene;
            let mut draw = |turret, elevation| {
                let mut m = unit(Kind::Vehicles);
                m.turret = turret;
                m.elevation = elevation;
                let items = painter.mobiles(inputs, &mut scene, &[m]).0.remove(0).items;
                let body_item = items.iter().find(|i| i.group == Group::Vehicles).unwrap();
                (
                    body_item.image,
                    scene.images[body_item.image as usize].width(),
                    scene.images[body_item.image as usize].height(),
                    pixels(&scene, body_item.image),
                )
            };
            let a = draw(0, 16384);
            let b = draw(16384, 16384);
            let c = draw(16384, 4096);
            assert_ne!(a.3, b.3, "turret heading must alter rendered pixels");
            assert_ne!(b.3, c.3, "barrel elevation must alter rendered pixels");
        },
    );
}

#[test]
fn layered_art_packs_share_decoded_pixel_and_triangle_budgets() {
    let mut types = String::from("[VehicleTypes]\n");
    for i in 1..=5 {
        types.push_str(&format!("{i}=UNIT{i}\n"));
    }
    let (import, _, assets) = context_with(&types);

    // Helper: build a valid GLB with `tri_count` triangles reusing 3 vertices.
    let glb_with_triangles = |tri_count: usize, tex_uri: Option<&str>| -> Vec<u8> {
        let mut data = Vec::new();
        for p in [[-1.0f32, 0.0, -1.0], [1.0, 0.0, -1.0], [0.0, 1.0, 1.0]] {
            for c in p {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
        let pos_len = data.len();
        let uv_offset = data.len();
        for uv in [[0.0f32, 0.0], [1.0, 0.0], [0.5, 1.0]] {
            for c in uv {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
        let uv_len = data.len() - uv_offset;
        let idx_offset = data.len();
        for _ in 0..tri_count {
            for idx in [0u32, 1, 2] {
                data.extend_from_slice(&idx.to_le_bytes());
            }
        }
        let idx_len = data.len() - idx_offset;
        let mut doc = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": data.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": pos_len},
                {"buffer": 0, "byteOffset": uv_offset, "byteLength": uv_len},
                {"buffer": 0, "byteOffset": idx_offset, "byteLength": idx_len}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2"},
                {"bufferView": 2, "componentType": 5125, "count": tri_count * 3, "type": "SCALAR"}
            ],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2}]}],
            "nodes": [{"mesh": 0}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        });
        if let Some(uri) = tex_uri {
            doc["images"] = json!([{"uri": uri}]);
            doc["textures"] = json!([{"source": 0}]);
            doc["materials"] = json!([{
                "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}
            }]);
            doc["meshes"][0]["primitives"][0]["material"] = json!(0);
        }
        crate::art::tests::glb(doc, data)
    };

    // 1. Shared triangle cap (131_072) across two layered art packs:
    // LayerA consumes all 4 * 32_768 = 131_072 triangles; LayerB's 1-triangle model must fail.
    let big_glb = glb_with_triangles(32_768, None);
    let manifest_tri_a = json!({"version": 1, "entries": [
        {"model": "UNIT1", "file": "m1.glb", "size": 16},
        {"model": "UNIT2", "file": "m2.glb", "size": 16},
        {"model": "UNIT3", "file": "m3.glb", "size": 16},
        {"model": "UNIT4", "file": "m4.glb", "size": 16}
    ]});
    let bundle_tri_a = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_tri_a.to_string().into_bytes()),
                ("m1.glb".into(), big_glb.clone()),
                ("m2.glb".into(), big_glb.clone()),
                ("m3.glb".into(), big_glb.clone()),
                ("m4.glb".into(), big_glb),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let manifest_tri_b = json!({"version": 1, "entries": [
        {"model": "UNIT5", "file": "one.obj", "size": 16}
    ]});
    let bundle_tri_b = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_tri_b.to_string().into_bytes()),
                ("one.obj".into(), WEDGE.to_vec()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let mut warnings = Vec::new();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("TriA".to_owned(), bundle_tri_a),
            ("TriB".to_owned(), bundle_tri_b),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.models.len(), 4, "warnings: {warnings:?}");
    assert!(!pack.models.contains_key(&(Kind::Vehicles, 4)));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("TriB:") && warnings[0].contains("triangle limit"),
        "{warnings:?}"
    );

    // 2. Shared v1 decoded pixel cap (16M) across two layered art packs:
    // LayerA decodes 4 * (2048x2048 = 4M) = 16M pixels; LayerB's 2x2 texture must fail.
    let tex_4m = crate::art::tests::png(2048, 2048, [120, 140, 160, 255]);
    let tex_tiny = crate::art::tests::png(2, 2, [200, 100, 50, 255]);
    let manifest_px1_a = json!({"version": 1, "entries": [
        {"model": "UNIT1", "file": "m1.glb", "size": 16},
        {"model": "UNIT2", "file": "m2.glb", "size": 16},
        {"model": "UNIT3", "file": "m3.glb", "size": 16},
        {"model": "UNIT4", "file": "m4.glb", "size": 16}
    ]});
    let bundle_px1_a = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_px1_a.to_string().into_bytes()),
                ("m1.glb".into(), glb_with_triangles(1, Some("t1.png"))),
                ("m2.glb".into(), glb_with_triangles(1, Some("t2.png"))),
                ("m3.glb".into(), glb_with_triangles(1, Some("t3.png"))),
                ("m4.glb".into(), glb_with_triangles(1, Some("t4.png"))),
                ("t1.png".into(), tex_4m.clone()),
                ("t2.png".into(), tex_4m.clone()),
                ("t3.png".into(), tex_4m.clone()),
                ("t4.png".into(), tex_4m),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let manifest_px1_b = json!({"version": 1, "entries": [
        {"model": "UNIT5", "file": "m5.glb", "size": 16}
    ]});
    let bundle_px1_b = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_px1_b.to_string().into_bytes()),
                ("m5.glb".into(), glb_with_triangles(1, Some("t5.png"))),
                ("t5.png".into(), tex_tiny.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    warnings.clear();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("PxA".to_owned(), bundle_px1_a),
            ("PxB".to_owned(), bundle_px1_b),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.models.len(), 4, "warnings: {warnings:?}");
    assert!(!pack.models.contains_key(&(Kind::Vehicles, 4)));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("PxB:") && warnings[0].contains("pack pixel limit"),
        "{warnings:?}"
    );

    // 3. Shared v2 decoded pixel cap (64M, upgraded at most once across v2 layers):
    // LayerA (v2) decodes 4 * (4096x4096 = 16M) = 64M pixels; LayerB (v2) must NOT get another +48M.
    let tex_16m = crate::art::tests::png(4096, 4096, [80, 90, 100, 255]);
    let manifest_px2_a = json!({"version": 2, "entries": [
        {"model": "UNIT1", "file": "m1.glb", "size": 16},
        {"model": "UNIT2", "file": "m2.glb", "size": 16},
        {"model": "UNIT3", "file": "m3.glb", "size": 16},
        {"model": "UNIT4", "file": "m4.glb", "size": 16}
    ]});
    let bundle_px2_a = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_px2_a.to_string().into_bytes()),
                ("m1.glb".into(), glb_with_triangles(1, Some("t1.png"))),
                ("m2.glb".into(), glb_with_triangles(1, Some("t2.png"))),
                ("m3.glb".into(), glb_with_triangles(1, Some("t3.png"))),
                ("m4.glb".into(), glb_with_triangles(1, Some("t4.png"))),
                ("t1.png".into(), tex_16m.clone()),
                ("t2.png".into(), tex_16m.clone()),
                ("t3.png".into(), tex_16m.clone()),
                ("t4.png".into(), tex_16m),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let manifest_px2_b = json!({"version": 2, "entries": [
        {"model": "UNIT5", "file": "m5.glb", "size": 16}
    ]});
    let bundle_px2_b = Arc::new(
        crate::art::Bundle::new(
            [
                ("pack.json".into(), manifest_px2_b.to_string().into_bytes()),
                ("m5.glb".into(), glb_with_triangles(1, Some("t5.png"))),
                ("t5.png".into(), tex_tiny),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    warnings.clear();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("V2A".to_owned(), bundle_px2_a),
            ("V2B".to_owned(), bundle_px2_b),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.models.len(), 4, "warnings: {warnings:?}");
    assert!(!pack.models.contains_key(&(Kind::Vehicles, 4)));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("V2B:") && warnings[0].contains("pack pixel limit"),
        "{warnings:?}"
    );
}

#[test]
fn offscreen_articulated_model_probes_articulated_pose_before_sprite_turret_fallback() {
    let body_obj = b"v -1 0 -1\nv 1 0 -1\nv 0 0.5 1.2\nf 1 2 3\n";
    let turret_obj = b"v -0.4 0 -0.2\nv 0.4 0 -0.2\nv 0 0.4 0.8\nf 1 2 3\n";
    let barrel_obj = b"v -0.1 0 0\nv 0.1 0 0\nv 0 0.15 1.4\nf 1 2 3\n";
    on_map(
        &format!("{RULES}\n[CARX]\nTurret=yes\n"),
        json!([
            {
                "model": "CARX",
                "file": "body.obj",
                "turret_file": "turret.obj",
                "barrel_file": "barrel.obj",
                "size": 8
            },
            {"sprite": "carx.shp", "file": "paint.png", "first": 6, "offset": [40, 0]}
        ]),
        &[
            ("body.obj", body_obj),
            ("turret.obj", turret_obj),
            ("barrel.obj", barrel_obj),
        ],
        |inputs| {
            let (built, mut painter) = build_parts(inputs, true);
            let mut scene = built.scene;
            let mut m = unit(Kind::Vehicles);
            m.turret = 16384;
            m.elevation = 4096;
            let (x, y, z) = m.pos;
            let (x, y) = project_lifted(x, y, z);
            let (x, y) = (i64::from(x), i64::from(y));
            // Viewport covers only the displaced sprite fallback, not the model.
            painter.object_view = Some([x + 39, y - 1, x + 41, y + 1]);
            let (entries, _) = painter.mobiles(inputs, &mut scene, &[m.clone()]);
            assert!(entries[0].items.is_empty());
            let images_after_probe = scene.images.len();
            // No wide mixed sprite composite was allocated.
            assert!(
                scene
                    .images
                    .iter()
                    .enumerate()
                    .all(|(id, img)| !scene.is_rgba(id as u32) || img.width() <= 40)
            );
            // Moving the unit on-screen reuses the exact articulated pose already probed
            // for (heading, turret=16384, elevation=4096) without rasterizing a new image.
            painter.object_view = Some([x - 100, y - 100, x + 100, y + 100]);
            let (visible, _) = painter.mobiles(inputs, &mut scene, &[m]);
            assert!(!visible[0].items.is_empty());
            assert_eq!(scene.images.len(), images_after_probe);
        },
    );
}

#[test]
fn layered_runtime_model_fallback_warning_uses_layer_name_and_local_entry_number() {
    let (import, catalogue, mut assets) =
        context_with(&format!("{RULES}\n[AircraftTypes]\n1=JETX\n"));
    let invisible = b"mtllib zero.mtl\nusemtl glass\nv 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
    let bundle_a = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"model": "CARX", "file": "wedge.obj"},
                        {"model": "JETX", "file": "wedge.obj"}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("wedge.obj".into(), WEDGE.to_vec()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let bundle_b = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"model": "CARX", "file": "zero.obj"}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("zero.obj".into(), invisible.to_vec()),
                ("zero.mtl".into(), b"newmtl glass\nd 0\n".to_vec()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let mut warnings = Vec::new();
    assets.modern = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("LayerA".to_owned(), bundle_a),
            ("LayerB".to_owned(), bundle_b),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert!(warnings.is_empty(), "{warnings:?}");

    let doc = Document::parse(&scene_map_text(), Quirks::default(), &mut Vec::new());
    let map = decode(
        &doc,
        &DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    )
    .map;
    let inputs = Inputs {
        map: &map,
        import: &import,
        catalogue: &catalogue,
        palettes: &PaletteState::at_program_start(None, None, PaletteQuirks::default()),
        assets: &assets,
        options: &Options::default(),
        rules: None,
        cells: None,
    };
    let (built, mut painter) = build_parts(&inputs, true);
    let mut scene = built.scene;
    let (_, notes) = painter.mobiles(&inputs, &mut scene, &[unit(Kind::Vehicles)]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    let note = notes.iter().next().unwrap();
    assert!(
        note.starts_with("LayerB: glasnost-art entry 1 could not draw facing"),
        "{notes:?}"
    );
    assert!(crate::art::is_warning(note));
}

#[test]
fn layered_runtime_composite_fallback_warning_uses_layer_name_and_local_entry_number() {
    let (import, catalogue, mut assets) = context_with(&format!(
        "{RULES}\n[CARX]\nTurret=yes\n[AircraftTypes]\n1=JETX\n"
    ));
    let bundle_a = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"sprite": "MANX.SHP", "file": "paint.png"},
                        {"sprite": "TREEX.SHP", "file": "paint.png"}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("paint.png".into(), picture(ImageFormat::Png)),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let bundle_b = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"sprite": "CARX.SHP", "file": "paint.png", "first": 6, "offset": [512, 0]}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("paint.png".into(), picture(ImageFormat::Png)),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let mut warnings = Vec::new();
    assets.modern = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("LayerA".to_owned(), bundle_a),
            ("LayerB".to_owned(), bundle_b),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert!(warnings.is_empty(), "{warnings:?}");

    let doc = Document::parse(&scene_map_text(), Quirks::default(), &mut Vec::new());
    let map = decode(
        &doc,
        &DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    )
    .map;
    let inputs = Inputs {
        map: &map,
        import: &import,
        catalogue: &catalogue,
        palettes: &PaletteState::at_program_start(None, None, PaletteQuirks::default()),
        assets: &assets,
        options: &Options::default(),
        rules: None,
        cells: None,
    };
    let (built, mut painter) = build_parts(&inputs, true);
    let mut scene = built.scene;
    let (_, notes) = painter.mobiles(&inputs, &mut scene, &[unit(Kind::Vehicles)]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    let note = notes.iter().next().unwrap();
    assert!(
        note.starts_with("LayerB: glasnost-art entry 1 could not combine turret sprites"),
        "{notes:?}"
    );
    assert!(crate::art::is_warning(note));
}

#[test]
fn layered_v1_after_v2_enforces_v1_caps_while_v1_then_v2_upgrades_cleanly() {
    let mut types = String::from("[VehicleTypes]\n");
    for i in 1..=8 {
        types.push_str(&format!("{i}=UNIT{i}\n"));
    }
    let (mut import, _, mut assets) = context_with(&types);
    let shp16 = super::tests::shp((10, 10), 16, (2, 2), (4, 4));
    for i in 1..=9 {
        let name = format!("SPR{i}.SHP");
        import.arts.insert(
            (Kind::TerrainObjects, 100 + i),
            super::tests::art_of(&format!("SPR{i}"), &name),
        );
        assets.insert(name.as_bytes(), shp16.clone());
    }

    let glb_with_tex = |tex_uri: &str| -> Vec<u8> {
        let mut data = Vec::new();
        for p in [[-1.0f32, 0.0, -1.0], [1.0, 0.0, -1.0], [0.0, 1.0, 1.0]] {
            for c in p {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
        let pos_len = data.len();
        let uv_offset = data.len();
        for uv in [[0.0f32, 0.0], [1.0, 0.0], [0.5, 1.0]] {
            for c in uv {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
        let uv_len = data.len() - uv_offset;
        let idx_offset = data.len();
        for idx in [0u32, 1, 2] {
            data.extend_from_slice(&idx.to_le_bytes());
        }
        let idx_len = data.len() - idx_offset;
        let doc = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": data.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": pos_len},
                {"buffer": 0, "byteOffset": uv_offset, "byteLength": uv_len},
                {"buffer": 0, "byteOffset": idx_offset, "byteLength": idx_len}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2"},
                {"bufferView": 2, "componentType": 5125, "count": 3, "type": "SCALAR"}
            ],
            "images": [{"uri": tex_uri}],
            "textures": [{"source": 0}],
            "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0}]}],
            "nodes": [{"mesh": 0}],
            "scenes": [{"nodes": [0]}],
            "scene": 0
        });
        crate::art::tests::glb(doc, data)
    };

    let tex_tiny = crate::art::tests::png(2, 2, [200, 100, 50, 255]);
    let tex_4m = crate::art::tests::png(2048, 2048, [120, 140, 160, 255]);
    let tex_16m = crate::art::tests::png(4096, 4096, [80, 90, 100, 255]);

    // 1. [v2, v1] decode cap: v2 spends 4 px (upgrades shared total to 64M - 4),
    // but the following v1 layer is still capped at 16M decode pixels (4 * 4M succeeds, +4px fails).
    let v2_small_decode = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 2, "entries": [
                        {"model": "UNIT1", "file": "m1.glb", "size": 16}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("m1.glb".into(), glb_with_tex("tiny.png")),
                ("tiny.png".into(), tex_tiny.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let v1_decode_16m_plus = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"model": "UNIT2", "file": "m2.glb", "size": 16},
                        {"model": "UNIT3", "file": "m3.glb", "size": 16},
                        {"model": "UNIT4", "file": "m4.glb", "size": 16},
                        {"model": "UNIT5", "file": "m5.glb", "size": 16},
                        {"model": "UNIT6", "file": "m6.glb", "size": 16}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("m2.glb".into(), glb_with_tex("t2.png")),
                ("m3.glb".into(), glb_with_tex("t3.png")),
                ("m4.glb".into(), glb_with_tex("t4.png")),
                ("m5.glb".into(), glb_with_tex("t5.png")),
                ("m6.glb".into(), glb_with_tex("t6.png")),
                ("t2.png".into(), tex_4m.clone()),
                ("t3.png".into(), tex_4m.clone()),
                ("t4.png".into(), tex_4m.clone()),
                ("t5.png".into(), tex_4m.clone()),
                ("t6.png".into(), tex_tiny.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let mut warnings = Vec::new();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("V2First".to_owned(), v2_small_decode),
            ("V1Second".to_owned(), v1_decode_16m_plus),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.models.len(), 5, "warnings: {warnings:?}");
    assert!(!pack.models.contains_key(&(Kind::Vehicles, 5)));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("V1Second:") && warnings[0].contains("pack pixel limit"),
        "{warnings:?}"
    );

    // 2. [v2, v1] sheet cap: v2 spends 4 sheet px (upgrades shared total to 32M - 4),
    // but the following v1 layer is still capped at 4M sheet pixels (1 * 4M succeeds, +4px fails).
    let v2_small_sheet = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 2, "entries": [
                        {"sprite": "SPR1.SHP", "file": "tiny.png"}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("tiny.png".into(), tex_tiny.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let v1_sheet_4m_plus = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"sprite": "SPR2.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR3.SHP", "file": "tiny.png"}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("s4m.png".into(), tex_4m.clone()),
                ("tiny.png".into(), tex_tiny.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    warnings.clear();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("V2First".to_owned(), v2_small_sheet),
            ("V1Second".to_owned(), v1_sheet_4m_plus),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.sprites.len(), 2, "warnings: {warnings:?}");
    assert!(!pack.sprites.contains_key(b"SPR3.SHP".as_slice()));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("V1Second:") && warnings[0].contains("sheet pixel limit"),
        "{warnings:?}"
    );

    // 3. [v1, v2] decode upgrade: v1 spends 4M decode pixels, then v2 upgrades cleanly
    // to 64M - 4M = 60M (3 * 16M + 3 * 4M = 60M succeeds; +4px fails).
    let v1_decode_4m = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"model": "UNIT1", "file": "m1.glb", "size": 16}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("m1.glb".into(), glb_with_tex("t1.png")),
                ("t1.png".into(), tex_4m.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let v2_decode_60m_plus = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 2, "entries": [
                        {"model": "UNIT2", "file": "m2.glb", "size": 16},
                        {"model": "UNIT3", "file": "m3.glb", "size": 16},
                        {"model": "UNIT4", "file": "m4.glb", "size": 16},
                        {"model": "UNIT5", "file": "m5.glb", "size": 16},
                        {"model": "UNIT6", "file": "m6.glb", "size": 16},
                        {"model": "UNIT7", "file": "m7.glb", "size": 16},
                        {"model": "UNIT8", "file": "m8.glb", "size": 16}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("m2.glb".into(), glb_with_tex("big1.png")),
                ("m3.glb".into(), glb_with_tex("big2.png")),
                ("m4.glb".into(), glb_with_tex("big3.png")),
                ("m5.glb".into(), glb_with_tex("med1.png")),
                ("m6.glb".into(), glb_with_tex("med2.png")),
                ("m7.glb".into(), glb_with_tex("med3.png")),
                ("m8.glb".into(), glb_with_tex("tiny.png")),
                ("big1.png".into(), tex_16m.clone()),
                ("big2.png".into(), tex_16m.clone()),
                ("big3.png".into(), tex_16m),
                ("med1.png".into(), tex_4m.clone()),
                ("med2.png".into(), tex_4m.clone()),
                ("med3.png".into(), tex_4m.clone()),
                ("tiny.png".into(), tex_tiny.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    warnings.clear();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("V1First".to_owned(), v1_decode_4m),
            ("V2Second".to_owned(), v2_decode_60m_plus),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.models.len(), 7, "warnings: {warnings:?}");
    assert!(!pack.models.contains_key(&(Kind::Vehicles, 7)));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("V2Second:") && warnings[0].contains("pack pixel limit"),
        "{warnings:?}"
    );

    // 4. [v1, v2] sheet upgrade: v1 spends 4M sheet pixels, then v2 upgrades cleanly
    // to 32M - 4M = 28M (7 * 4M = 28M succeeds; 8th sprite +4px fails with sheet pixel limit).
    let v1_sheet_4m = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 1, "entries": [
                        {"sprite": "SPR1.SHP", "file": "s4m.png", "columns": 4, "rows": 4}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("s4m.png".into(), tex_4m.clone()),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    let v2_sheet_28m_plus = Arc::new(
        crate::art::Bundle::new(
            [
                (
                    "pack.json".into(),
                    json!({"version": 2, "entries": [
                        {"sprite": "SPR2.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR3.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR4.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR5.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR6.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR7.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR8.SHP", "file": "s4m.png", "columns": 4, "rows": 4},
                        {"sprite": "SPR9.SHP", "file": "tiny.png"}
                    ]})
                    .to_string()
                    .into_bytes(),
                ),
                ("s4m.png".into(), tex_4m),
                ("tiny.png".into(), tex_tiny),
            ]
            .into_iter(),
        )
        .unwrap(),
    );
    warnings.clear();
    let pack = block_on(crate::art::load(
        &Vfs::default(),
        &[
            ("V1First".to_owned(), v1_sheet_4m),
            ("V2Second".to_owned(), v2_sheet_28m_plus),
        ],
        &import,
        &assets,
        None,
        &mut warnings,
    ));
    assert_eq!(pack.sprites.len(), 8, "warnings: {warnings:?}");
    assert!(!pack.sprites.contains_key(b"SPR9.SHP".as_slice()));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("V2Second:") && warnings[0].contains("sheet pixel limit"),
        "{warnings:?}"
    );
}
