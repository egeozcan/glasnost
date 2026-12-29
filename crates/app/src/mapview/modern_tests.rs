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
        None,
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
    let pack = block_on(crate::art::load(
        &vfs,
        Some(&bundle),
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
