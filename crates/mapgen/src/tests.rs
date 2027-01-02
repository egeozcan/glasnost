use super::*;
use crate::field::{Field, Material};
use glasnost_map::CellXY;
use glasnost_sim::econ::resource::TOP_STAGE;
use glasnost_sim::mod_options::{Entry, Value};

fn recipe() -> Recipe {
    Recipe {
        pack: Pack::Yuri,
        seed: 0,
        players: 2,
        size: 80,
        theater: Theater::Temperate,
    }
}

fn match_options() -> ModOptions {
    ModOptions::new(vec![
        Entry {
            mod_id: "companion".into(),
            key: "surface".into(),
            value: Value::Enum("sand".into()),
        },
        Entry {
            mod_id: "mode".into(),
            key: "offset".into(),
            value: Value::Int(-3),
        },
        Entry {
            mod_id: "mode".into(),
            key: "paint".into(),
            value: Value::Bool(true),
        },
    ])
    .unwrap()
}

#[test]
fn match_options_drive_reproducible_maps_in_both_apis() {
    let r = recipe();
    let p = palette(r.theater);
    for version in [VERSION, MAX_VERSION] {
        let source = format!(
            r#"
            map.require_version({version})
            local o = map.options
            if o ~= map.options or o.paint ~= true or o.offset >= 0 or o.surface ~= "sand"
                or o.missing ~= nil or o.companion ~= nil or map.version ~= {version}
                or rawset or getmetatable or setmetatable or debug
                or guard_options_field or reject_option_write then missing() end
            map.scratch = o.surface
            map.log(o.offset)
            map.log(map.rand(1, 1000))
            map.start(-20, 0)
            map.start(20, 0)
            if o.paint then map.cell(o.offset, 0, map.scratch) end
            "#
        );
        let mut options = match_options();
        let first = generate_with_options(r, &source, &p, &options).unwrap();
        assert_eq!(
            first,
            generate_with_options(r, &source, &p, &options).unwrap()
        );
        assert_eq!(first.1[0], "-3");
        options.set("mode", "offset", Value::Int(-6)).unwrap();
        let changed = generate_with_options(r, &source, &p, &options).unwrap();
        assert!(first.0 != changed.0);
        assert_eq!(changed.1[0], "-6");
        assert_eq!(first.1[1], changed.1[1]);
    }
}

#[test]
fn map_option_writes_discard_a_complete_drawing() {
    let r = recipe();
    let p = palette(r.theater);
    let options = match_options();
    for version in [VERSION, MAX_VERSION] {
        for action in [
            "o.surface = 'rough'",
            "o.paint = nil",
            "o.extra = false",
            "map.options = {}",
            "local m = map; m['opt' .. 'ions'] = nil",
        ] {
            let source = format!(
                "map.require_version({version})
                 map.start(-20, 0)
                 map.start(20, 0)
                 local o = map.options
                 {action}"
            );
            let err = generate_with_options(r, &source, &p, &options).unwrap_err();
            assert!(err.contains("options are read-only"), "{action}: {err}");
        }
    }
}

#[test]
fn empty_options_preserve_map_bytes_and_leave_map_options_available_to_scripts() {
    let r = recipe();
    let p = palette(r.theater);
    let plain =
        "map.require_version(1) map.start(-20, 0) map.start(20, 0) map.log(map.rand(1, 1000))";
    let legacy = format!(
        "if map.options ~= nil then missing() end
         map.options = {{ custom = true }}
         if not map.options.custom then missing() end
         {plain}"
    );
    let expected = generate_with_logs(r, plain, &p).unwrap();
    assert_eq!(
        generate_with_options(r, &legacy, &p, &ModOptions::default()).unwrap(),
        expected
    );
    assert_eq!(
        generate_with_options(r, plain, &p, &match_options()).unwrap(),
        expected
    );
}

fn palette(theater: Theater) -> Palette {
    let mut ramps = [None; 16];
    for (i, slot) in ramps.iter_mut().enumerate() {
        *slot = Some(100 + i as i32);
    }
    Palette {
        theater,
        clear: 3,
        water: 15,
        rough: 33,
        sand: 62,
        green: 95,
        pave: 96,
        ramps,
        ore: vec![37, 39, 40],
        gems: vec![11, 13],
        trees: vec!["TREE01".into(), "TREE02".into()],
        neutral_house: Some("Neutral".into()),
        oil_derrick: Some("SYN_OIL".into()),
        tech_buildings: vec![
            ("oil".into(), "SYN_OIL".into()),
            ("hospital".into(), "SYN_HOSP".into()),
            ("airport".into(), "SYN_AIR".into()),
            ("bunker".into(), "SYN_BUNK".into()),
            ("tech".into(), "SYN_TECH".into()),
        ],
        structure_foundations: std::collections::BTreeMap::from([
            ("oil".into(), (2, 2)),
            ("hospital".into(), (3, 3)),
            ("airport".into(), (3, 3)),
            ("bunker".into(), (2, 2)),
            ("tech".into(), (2, 2)),
        ]),
    }
}

fn points(radius: i32) -> impl Iterator<Item = CellXY> {
    (-radius..=radius).flat_map(move |x| {
        let w = radius - x.abs();
        (-w..=w).map(move |y| CellXY::new(x, y))
    })
}

fn check_routes(field: &Field) {
    // All starts join through corridors wide enough for a 3x3 formation.
    let safe = field.reachable(|p| {
        (-1..=1).all(|dx| {
            (-1..=1).all(|dy| field.get(CellXY::new(p.x + dx, p.y + dy)) != Material::Water)
        })
    });
    let gems = points(field.recipe.radius())
        .filter(|&p| matches!(field.get(p), Material::Gems(_)) && safe[field.index(p).unwrap()])
        .count();
    assert!(
        gems >= 9,
        "only {gems} accessible gems on {:?}",
        field.recipe
    );
    for &p in &field.starts {
        assert!(safe[field.index(p).unwrap()], "narrow route near {p:?}");
        let mut ore = 0;
        for v in points(24) {
            let q = CellXY::new(p.x + v.x, p.y + v.y);
            if field.get(q) == Material::Ore(TOP_STAGE) && safe[field.index(q).unwrap()] {
                ore += 1;
            }
        }
        assert!(ore >= 49, "only {ore} reachable ore cells near {p:?}");
    }
}

fn check_symmetry(field: &Field, name: &str) {
    let transform = |p: CellXY| match name {
        "Switchyard" => CellXY::new(p.y, p.x),
        "Tidal Loom" if field.recipe.players == 2 => CellXY::new(-p.x, -p.y),
        "Tidal Loom" => CellXY::new(-p.y, p.x),
        _ => CellXY::new(p.y, p.x),
    };
    let mut broken = 0;
    for p in points(field.recipe.radius()) {
        if field.get(p) != field.get(transform(p)) {
            broken += 1;
        }
    }
    if matches!(name, "Switchyard" | "Tidal Loom") {
        if broken > 0 {
            for p in points(field.recipe.radius())
                .filter(|&p| field.get(p) != field.get(transform(p)))
                .take(12)
            {
                eprintln!("{p:?} {:?} vs {:?}", field.get(p), field.get(transform(p)));
            }
        }
        assert_eq!(broken, 0, "{name} {:?}", field.recipe);
        for &p in &field.starts {
            assert!(field.starts.contains(&transform(p)));
        }
    } else {
        assert!(broken > 500, "{name} looks too symmetric");
    }
}

#[test]
fn bundled_landscapes() {
    check_landscapes(32);
}

#[test]
fn chaotic_maps_retain_rich_deposits_after_the_last_clearing() {
    // All veins isolated by water. Nearly all island deposits paved over.
    for (pack, design, seed, players) in [
        (Pack::Free, WILD_BLOOM, 3_919_082_390, 2),
        (Pack::Yuri, SHATTER_SEA, 3_219_465_069, 8),
    ] {
        let r = Recipe {
            pack,
            seed,
            players,
            ..recipe()
        };
        check_routes(&lua::draw(r, design.source).unwrap());
    }
}

#[test]
#[ignore = "extended seed sweep, run with --release"]
fn extended_landscapes() {
    check_landscapes(1024);
}

fn check_landscapes(samples: u32) {
    for pack in [Pack::Free, Pack::Yuri] {
        for g in &generators(pack)[..2] {
            for size in SIZES {
                for players in STARTS {
                    let mut previous: Vec<bool> = Vec::new();
                    for i in 0..samples {
                        let seed = if i == samples - 1 {
                            u32::MAX
                        } else {
                            // Spread short sweeps over the whole seed space.
                            // The odd RNG step keeps these streams far apart.
                            i.reverse_bits()
                        };
                        let recipe = Recipe {
                            pack,
                            size,
                            seed,
                            players,
                            ..recipe()
                        };
                        let field = lua::draw(recipe, g.source)
                            .unwrap_or_else(|e| panic!("{} {recipe:?}: {e}", g.name));
                        check_symmetry(&field, g.name);
                        check_routes(&field);
                        let coast: Vec<_> = points(recipe.radius())
                            .map(|p| field.get(p) == Material::Water)
                            .collect();
                        assert!(
                            coast.iter().filter(|v| **v).count() > 100,
                            "{} {recipe:?}",
                            g.name
                        );
                        if !previous.is_empty() {
                            assert!(
                                coast
                                    .iter()
                                    .zip(previous)
                                    .filter(|(a, b)| **a != *b)
                                    .count()
                                    > 30,
                                "coastline barely changed for {} {recipe:?}",
                                g.name
                            );
                        }
                        previous = coast;
                    }
                }
            }
        }
    }
}

#[test]
fn guide_is_runnable_for_every_player_count() {
    let source = include_str!("../../../docs/dev/lua-mapgen.md")
        .split_once("```lua")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    for players in 2..=8 {
        for size in SIZES {
            lua::draw(
                Recipe {
                    size,
                    players,
                    ..recipe()
                },
                source,
            )
            .unwrap();
        }
    }
}

#[test]
fn brush_edges_priority_and_iteration() {
    let r = Recipe {
        size: 104,
        seed: u32::MAX,
        ..recipe()
    };
    let field = lua::draw(
        r,
        r#"
        map.require_version(1)
        local count = 0
        for x,y in map.cells() do
            if map.inside(x,y) then count = count + 1 end
            map.cell(x,y,"rough")
        end
        local r = map.radius
        if count ~= 1+2*r*(r+1) or map.inside(1,r) then return end
        map.rect(7, 3, -7, -3, "sand")
        map.disc(0, 0, 5, "green")
        map.line(0, 0, 10, 10, 0, "pave")
        map.line(0, 8, 8, 8, 1, "water")
        map.cell(3, 3, "ore", 0)
        map.cell(0, 0, "gems")
        map.disc(0,r,4,"sand")
        map.rect(-r,-r,0,-r,"pave")
        local a,b = map.mirror(21,-7)
        local c,d = map.turn(a,b,-1)
        if c ~= 21 or d ~= 7 or map.seed ~= 4294967295 then return end
        map.base(-50,0,-32,0)
        map.base(50,0,32,0)
    "#,
    )
    .unwrap();
    let at = |x, y| field.get(CellXY::new(x, y));
    use Material::*;
    assert_eq!(at(3, 3), Ore(0));
    assert_eq!(at(0, 0), Gems(TOP_STAGE));
    assert_eq!(at(-3, 4), Green);
    assert_eq!(at(-4, 4), Rough);
    assert_eq!(at(4, 4), Pave);
    assert_eq!(at(4, 3), Green);
    assert_eq!(at(6, 3), Sand);
    assert_eq!(at(-1, 8), Water);
    assert_eq!(at(-1, 9), Rough);
    assert_eq!(at(0, -r.radius()), Pave);
    assert_eq!(at(1, r.radius() - 1), Sand);
    assert_eq!(at(1, r.radius()), Water);
}

#[test]
fn random_stream_is_local_and_noise_is_order_independent() {
    let source = r#"
        map.require_version(1)
        local v = map.noise(-19,13,7)
        local x = map.rand(-200,200)
        local y = map.rand(0,65535)
        if v ~= map.noise(-19,13,7) or map.rand(-7,-7) ~= -7 then return end
        if v ~= NOISE or x ~= FIRST or y ~= SECOND then return end
        if io or os or load or math or debug or require or game or order or _drawing then return end
        map.start(-20,0)
        map.start(20,0)
    "#;
    let mix = |mut x: u32| {
        x = (x ^ (x >> 16)).wrapping_mul(2146121005);
        x = (x ^ (x >> 15)).wrapping_mul(2221713035);
        x ^ (x >> 16)
    };
    for seed in [0, 1, 77, u32::MAX] {
        let v = mix((i64::from(seed) - 19 * 73856093 + 13 * 19349663 + 7 * 83492791) as u32) >> 16;
        let mut state = seed;
        let mut next = |lo: i64, size: i64| {
            state = state.wrapping_add(2654435769);
            lo + ((i64::from(mix(state) >> 1) * size) >> 31)
        };
        let code = source
            .replace("NOISE", &v.to_string())
            .replace("FIRST", &next(-200, 401).to_string())
            .replace("SECOND", &next(0, 65536).to_string());
        lua::draw(Recipe { seed, ..recipe() }, &code).unwrap();
    }
}

#[test]
fn invalid_inputs_are_atomic() {
    let r = recipe();
    for (code, why) in [
        ("map.start(-20,0)", "require_version"),
        ("map.require_version(0)", "unsupported API"),
        ("map.require_version(3)", "unsupported API"),
        ("map.require_version(1) map.require_version(1)", "only once"),
        (
            "map.require_version(1) map.elevate(999,999,5,1)",
            "elevate requires map.require_version(2)",
        ),
        (
            "map.require_version(1) map.elevate_rect(999,999,2,2,1)",
            "elevate_rect requires map.require_version(2)",
        ),
        (
            "map.require_version(1) map.tree('x','y',1)",
            "tree requires map.require_version(2)",
        ),
        (
            "map.require_version(1) map.structure(999,999,'oil')",
            "structure requires map.require_version(2)",
        ),
        ("local n = 1 / 2", "integer"),
        ("map.require_version(1)\nunknown()", "line 2"),
        ("map.require_version(1) map.rand(0,-1)", "interval"),
        (
            "map.require_version(1) map.radius = 500 map.start(500,0)",
            "coordinates",
        ),
        ("map.require_version(1) map.cell(68,1,'ore')", "outside"),
        ("map.require_version(1) map.cell(0,0,'mud')", "unknown"),
        ("map.require_version(1) map.cell(0,0,'ore',12)", "stage"),
        ("map.require_version(1) map.cell(0,0,'green',0)", "stage"),
        ("map.require_version(1) map.cell(0,0,{})", "material"),
        ("map.require_version(1) map.disc(0,0,-1,'sand')", "radius"),
        (
            "map.require_version(1) map.line(0,0,1,1,4294967298,'sand')",
            "range",
        ),
        (
            "map.require_version(1) map.start(-2147483648,0)",
            "coordinates",
        ),
        ("map.require_version(1) map.start('1',0)", "integer"),
        ("map.require_version(1) map.start(66,0)", "edge"),
        (
            "map.require_version(1) map.start(0,0) map.start(0,0)",
            "apart",
        ),
        ("map.require_version(1) map.start(0,0)", "Expected 2"),
        (
            "map.require_version(1) map.start(0,0) map.start(25,0) map.start(-25,0)",
            "too many",
        ),
        (
            "map.require_version(1) map.start(-20,0) map.start(20,0) map.cell(25,5,'water')",
            "clear area",
        ),
        (
            "map.require_version(1) map.start(-20,0) map.start(20,0) map.line(0,-68,0,68,0,'water')",
            "Connect",
        ),
    ] {
        let why_bad = lua::draw(r, code).err().expect("bad input accepted");
        assert!(why_bad.contains(why), "{code} gave {why_bad}");
    }
    for bad in [
        Recipe {
            size: i32::MAX,
            ..r
        },
        Recipe { players: 1, ..r },
        Recipe {
            theater: Theater::Lunar,
            ..r
        },
    ] {
        assert!(generate(bad, "", &palette(r.theater)).is_err());
    }
    assert!(generate(r, "", &palette(Theater::Snow)).is_err());
    lua::draw(r, SWITCHYARD.source).unwrap();
}

#[test]
fn quotas_control_script_and_host_work() {
    for (text, why) in [
        ("while true do end", "instruction limit"),
        ("local a={} while true do a[#a+1]={} end", "memory"),
        (
            "map.require_version(1) for i in range(1,32768) do map.cell(1,1,'clear') end",
            "32768",
        ),
        (
            "map.require_version(1) for i in range(1,200) do map.rect(-68,-68,68,68,'pave') end",
            "drawing limit",
        ),
    ] {
        let failure = lua::draw(recipe(), text)
            .err()
            .expect("expected quota failure");
        assert!(failure.contains(why), "{failure}");
        lua::draw(recipe(), SHATTER_SEA.source).unwrap();
    }
}

#[test]
fn usable_water_rim_is_even_to_the_last_staggered_half_row() {
    // spec: S-0009 claim 4. Check the actual height-aware limits, even
    // for the water outside the area the script can paint.
    use glasnost_convert::map::decode;
    use glasnost_ini::Document;
    for size in SIZES {
        let r = Recipe { size, ..recipe() };
        let palette = palette(r.theater);
        let bytes = generate(r, TIDAL_LOOM.source, &palette).unwrap();
        let doc = Document::parse(&bytes, Default::default(), &mut Vec::new());
        let map = decode(&doc, &Default::default()).map;
        for c in map.footprint.visiting_order(false) {
            let cell = map.cells.get(c).unwrap();
            let radius = (c.x - size).abs() + (c.y - size).abs();
            let usable = map.footprint.is_usable(c, i32::from(cell.level), false);
            let rim = r.radius() + 3;
            let last_row = c.x + c.y == 2 * size + rim + 1 && (c.x - c.y).abs() <= rim;
            assert_eq!(usable, radius <= rim || last_row, "{c:?} in {size}");
            assert_eq!(cell.level, 0);
            if radius > r.radius() {
                assert_eq!(cell.tile, palette.water);
            }
        }
    }
}

#[test]
fn map_bytes_round_trip_markers_materials_and_stages() {
    use glasnost_convert::map::{decode, list_facts};
    use glasnost_ini::Document;
    for (pack, theater) in [
        (Pack::Free, Theater::Snow),
        (Pack::Yuri, Theater::Temperate),
    ] {
        let mut palette = palette(theater);
        if pack == Pack::Free {
            std::mem::swap(&mut palette.water, &mut palette.clear);
            std::mem::swap(&mut palette.ore, &mut palette.gems);
        }
        for g in &generators(pack)[..2] {
            let r = Recipe {
                pack,
                theater,
                seed: 891123,
                players: 8,
                ..recipe()
            };
            let field = lua::draw(r, g.source).unwrap();
            let bytes = generate(r, g.source, &palette).unwrap();
            assert!(generate(r, g.source, &palette).unwrap() == bytes);
            let doc = Document::parse(&bytes, Default::default(), &mut Vec::new());
            let facts = list_facts(&doc, Default::default());
            let decoded = decode(&doc, &Default::default());
            let map = decoded.map;
            assert_eq!(facts.theater, theater);
            assert_eq!(facts.size, (r.size, r.size));
            assert_eq!(facts.header, map.header);
            assert_eq!(facts.header.count, i32::from(r.players));
            let preview = facts.preview.unwrap().decode();
            assert!(map.preview.as_ref() == Some(&preview));
            assert_eq!(preview.width, 2 * preview.height);
            for (i, p) in field.starts.iter().enumerate() {
                let x = r.size + p.x;
                let y = r.size + p.y;
                assert_eq!(map.waypoints[&(i as u16)], (x as i16, y as i16));
                let [u, v] = facts.header.pairs[i].unwrap().map(Option::unwrap);
                assert_eq!((u, v), (r.size + p.x - p.y, r.size + p.x + p.y));
                assert_eq!(facts.header.extent, (2 * r.size, 2 * r.size));
                assert!(map.footprint.is_usable(CellXY::new(x, y), 0, false));
            }
            let mut wet = 0;
            for c in map.footprint.visiting_order(false) {
                let p = CellXY::new(c.x - r.size, c.y - r.size);
                let m = field.get(p);
                let q = map.cells.get(c).unwrap();
                assert!(q.stream);
                assert_eq!(q.tile, palette.tile(m));
                if field.index(p).is_some() {
                    assert!(map.footprint.is_usable(c, 0, false));
                }
                match m {
                    Material::Ore(d) | Material::Gems(d) => {
                        let run = if matches!(m, Material::Ore(_)) {
                            &palette.ore
                        } else {
                            &palette.gems
                        };
                        assert!(run.contains(&q.overlay));
                        assert_eq!(d, q.overlay_data);
                    }
                    _ => assert_eq!(q.overlay, glasnost_map::NO_OVERLAY),
                }
                wet += u32::from(m == Material::Water);
            }
            // Same water classification seen by Lua opponents.
            let (_, _, pixels) = preview.picker_pixels();
            let blue = pixels
                .filter(|rgb| {
                    let [r, g, b] = rgb.map(i32::from);
                    b - r >= 24 && b - g >= 10 && g >= r
                })
                .count() as u32;
            assert!(
                (blue * 100 / (preview.width * preview.height))
                    .abs_diff(wet * 100 / map.footprint.legal_count() as u32)
                    <= 2
            );
        }
    }
}

#[test]
fn the_script_sees_the_promised_recipe_and_cannot_change_host_limits() {
    let source = r#"
        map.require_version(1)
        if map.version ~= 1 or map.pack ~= "free" or map.theater ~= "snow" then return end
        if map.size ~= 104 or map.radius ~= 92 or map.players ~= 7 or map.seed ~= 314159 then return end
        map.players, map.seed, map.radius = 1, 0, 1000000
        if map.inside(93,0) then return end
        for _,p in ipairs(map.ring(56)) do
            map.start(p.x,p.y)
        end
    "#;
    let r = Recipe {
        pack: Pack::Free,
        players: 7,
        theater: Theater::Snow,
        size: 104,
        seed: 314159,
    };
    let field = lua::draw(r, source).unwrap();
    assert_eq!(field.recipe, r);
    assert_eq!(field.starts.len(), 7);

    let yr = source.replace("free", "yr").replace("snow", "temperate");
    let r = Recipe {
        pack: Pack::Yuri,
        theater: Theater::Temperate,
        ..r
    };
    assert_eq!(lua::draw(r, &yr).unwrap().recipe, r);
}

#[test]
fn v1_bundled_outputs_omit_v2_sections_and_stay_flat() {
    use glasnost_convert::map::decode;
    use glasnost_ini::Document;
    let p = palette(Theater::Temperate);
    for g in generators(Pack::Yuri) {
        let r = Recipe {
            seed: 42,
            ..recipe()
        };
        let bytes = generate(r, g.source, &p).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(!text.contains("[Terrain]"), "{} emitted [Terrain]", g.name);
        assert!(
            !text.contains("[Structures]"),
            "{} emitted [Structures]",
            g.name
        );
        let doc = Document::parse(&bytes, Default::default(), &mut Vec::new());
        let map = decode(&doc, &Default::default()).map;
        assert!(map.objects.terrain.is_empty());
        assert!(map.objects.structures.is_empty());
        assert!(map.cells.iter().all(|(_, c)| c.level == 0));
    }
}

#[test]
fn v2_elevation_trees_structures_and_capability_queries_round_trip() {
    use glasnost_convert::map::decode;
    use glasnost_ini::Document;

    let r = Recipe {
        seed: 77,
        ..recipe()
    };
    let p = palette(r.theater);
    let source = r#"
        map.require_version(2)
        if map.version ~= 2 or map.max_version ~= 2 then return end
        if not map.has_trees() or not map.has_structure("oil") or not map.has_structure("bunker") then
            return
        end
        -- Stepped two-tier plateau in the centre, reachable from both starts via ramps.
        map.elevate_rect(-22, -22, 22, 22, 1)
        map.elevate(0, 0, 14, 2)
        -- Start 1 on low ground, start 2 on tier 1 plateau (flat 11x11 clearing).
        map.start(-35, 0)
        map.start(15, 0)
        -- Flatten start 2's 11x11 clearing to level 1 (avoid overlapping tier 2 disc).
        map.elevate_rect(9, -6, 21, 6, 1)
        -- Trees with default, explicit, and wrapped variants.
        map.tree(-18, -18)
        map.tree(-16, -18, 2)
        map.tree(-14, -18, 3)
        -- Neutral structures on flat dry ground outside start clearings.
        map.structure(-2, -2, "oil")
        map.structure(-30, -20, "hospital")
        map.structure(24, -20, "airport")
        map.structure(-30, 20, "bunker")
        map.structure(24, 20, "tech")
    "#;
    let bytes = generate(r, source, &p).unwrap();
    let doc = Document::parse(&bytes, Default::default(), &mut Vec::new());
    let decoded = decode(&doc, &Default::default());
    let map = decoded.map;

    // Elevation and auto-assigned ramp tiles.
    let at = |x: i32, y: i32| map.cells.get(CellXY::new(r.size + x, r.size + y)).unwrap();
    assert_eq!(at(-35, 0).level, 0);
    assert_eq!(at(15, 0).level, 1);
    assert_eq!(at(0, 0).level, 2);
    // West edge immediately outside the level-1 rect gets ramp shape 1 (tile 100).
    assert_eq!(at(-23, 0).level, 0);
    assert_eq!(at(-23, 0).tile, p.ramp(1).unwrap());
    // Start 2's 11x11 clearing is flat at level 1 with clear tile (no ramp).
    for dy in -5..=5 {
        for dx in -5..=5 {
            let c = at(15 + dx, dy);
            assert_eq!(c.level, 1);
            assert_eq!(c.tile, p.clear);
        }
    }

    // Trees with variant wrapping (1 -> TREE01, 2 -> TREE02, 3 -> TREE01).
    assert_eq!(map.objects.terrain.len(), 3);
    let tree_at = |x: i32, y: i32| {
        map.objects
            .terrain
            .iter()
            .find(|t| t.cell == CellXY::new(r.size + x, r.size + y))
            .map(|t| std::str::from_utf8(&t.type_name).unwrap())
    };
    assert_eq!(tree_at(-18, -18), Some("TREE01"));
    assert_eq!(tree_at(-16, -18), Some("TREE02"));
    assert_eq!(tree_at(-14, -18), Some("TREE01"));

    // Structures owned by Neutral with None tag.
    assert_eq!(map.objects.structures.len(), 5);
    let names: Vec<&str> = map
        .objects
        .structures
        .iter()
        .map(|s| std::str::from_utf8(&s.placed.type_name).unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["SYN_OIL", "SYN_HOSP", "SYN_AIR", "SYN_BUNK", "SYN_TECH"]
    );
    for (i, s) in map.objects.structures.iter().enumerate() {
        assert_eq!(s.placed.owner, b"Neutral");
        assert_eq!(s.placed.health, 256);
        assert_eq!(
            map.objects.structure_fields[i].tag.as_deref(),
            Some(b"None".as_slice())
        );
    }
}

#[test]
fn v2_validation_enforces_elevation_ramps_trees_and_structure_invariants() {
    let r = recipe();
    let p = palette(r.theater);
    for (code, why) in [
        // Elevation out of bounds.
        (
            "map.require_version(2) map.elevate(0,0,5,9) map.start(-20,0) map.start(20,0)",
            "elevation must be 0 to 8",
        ),
        (
            "map.require_version(2) map.elevate_rect(-5,-5,5,5,-1) map.start(-20,0) map.start(20,0)",
            "elevation must be 0 to 8",
        ),
        // Uneven start clearing.
        (
            "map.require_version(2) map.elevate_rect(-22,-2,2,2,1) map.start(-20,0) map.start(20,0)",
            "flat 11 x 11",
        ),
        // Sheer level-2 cliff separating starts with no level-1 step -> disconnected.
        (
            "map.require_version(2) map.elevate_rect(-40,-20,-10,20,2) map.start(-25,0) map.start(25,0)",
            "Connect",
        ),
        // Tree errors.
        (
            "map.require_version(2) map.tree(0,0,0) map.start(-20,0) map.start(20,0)",
            "at least 1",
        ),
        (
            "map.require_version(2) map.cell(0,0,'water') map.tree(0,0,1) map.start(-20,0) map.start(20,0)",
            "dry land",
        ),
        (
            "map.require_version(2) map.cell(0,0,'ore') map.tree(0,0,1) map.start(-20,0) map.start(20,0)",
            "ore or gems",
        ),
        (
            "map.require_version(2) map.tree(-20,0,1) map.start(-20,0) map.start(20,0)",
            "start clearing",
        ),
        // Structure errors.
        (
            "map.require_version(2) map.structure(0,0,'unknown') map.start(-20,0) map.start(20,0)",
            "unknown structure role",
        ),
        (
            "map.require_version(2) map.cell(1,1,'water') map.structure(0,0,'oil') map.start(-20,0) map.start(20,0)",
            "needs dry ground without ore or gems",
        ),
        (
            "map.require_version(2) map.cell(1,0,'gems') map.structure(0,0,'oil') map.start(-20,0) map.start(20,0)",
            "needs dry ground without ore or gems",
        ),
        (
            "map.require_version(2) map.elevate_rect(1,-5,5,5,1) map.structure(0,0,'oil') map.start(-20,0) map.start(20,0)",
            "flat ground",
        ),
        (
            "map.require_version(2) map.structure(-16,0,'oil') map.start(-20,0) map.start(20,0)",
            "start clearing",
        ),
        (
            "map.require_version(2) map.structure(0,0,'oil') map.structure(1,1,'oil') map.start(-20,0) map.start(20,0)",
            "overlap",
        ),
        (
            "map.require_version(2) map.structure(0,0,'oil') map.tree(1,1,1) map.start(-20,0) map.start(20,0)",
            "overlap",
        ),
        (
            "map.require_version(2) map.structure(68,0,'oil') map.start(-20,0) map.start(20,0)",
            "outside usable area",
        ),
    ] {
        let err = generate(r, code, &p).expect_err(code);
        assert!(err.contains(why), "{code} -> {err}");
    }
}

#[test]
fn v2_gracefully_skips_missing_trees_and_structures_on_minimal_palette() {
    use glasnost_convert::map::decode;
    use glasnost_ini::Document;
    let r = recipe();
    let mut minimal = palette(r.theater);
    minimal.trees.clear();
    minimal.neutral_house = None;
    minimal.oil_derrick = None;
    minimal.tech_buildings.clear();
    minimal.structure_foundations.clear();

    let source = r#"
        map.require_version(2)
        if map.has_trees() or map.has_structure("oil") then return end
        map.tree(0, 0, 1)
        map.structure(4, 4, "oil")
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    let bytes = generate(r, source, &minimal).unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(!text.contains("[Terrain]"));
    assert!(!text.contains("[Structures]"));
    let doc = Document::parse(&bytes, Default::default(), &mut Vec::new());
    let map = decode(&doc, &Default::default()).map;
    assert!(map.objects.terrain.is_empty());
    assert!(map.objects.structures.is_empty());
}

#[test]
fn northern_edge_sloped_cell_is_not_passable_in_validate() {
    use crate::field::Brush;
    let r = recipe();
    let mut field = Field::new(r, 0xffff);
    field.api_version = 2;
    let s1 = CellXY::new(-20, -20);
    let s2 = CellXY::new(20, -20);
    field.start(s1).unwrap();
    field.start(s2).unwrap();

    // Flood the map with water, then carve two level-4 clearings joined only
    // by a 1-cell-wide corridor passing through northern-edge cell `choke`.
    let rad = r.radius();
    field
        .paint(
            CellXY::new(-rad, -rad),
            Brush::Rect(CellXY::new(rad, rad)),
            Material::Water,
        )
        .unwrap();
    field
        .elevate(
            CellXY::new(-rad, -rad),
            Brush::Rect(CellXY::new(rad, rad)),
            4,
        )
        .unwrap();
    let clear_rect = |f: &mut Field, x0: i32, y0: i32, x1: i32, y1: i32| {
        f.paint(
            CellXY::new(x0, y0),
            Brush::Rect(CellXY::new(x1, y1)),
            Material::Clear,
        )
        .unwrap();
    };
    // 11x11 clearings around both starts.
    clear_rect(&mut field, -25, -25, -15, -15);
    clear_rect(&mut field, 15, -25, 25, -15);
    // Corridor from s1 (-20,-20) west to x=-30, north to (-30,-36).
    clear_rect(&mut field, -30, -20, -25, -20);
    clear_rect(&mut field, -30, -36, -30, -20);
    // Corridor from s2 (20,-20) north to y=-37, west to (-29,-37).
    clear_rect(&mut field, 20, -37, 20, -25);
    clear_rect(&mut field, -29, -37, 20, -37);
    // Sole bridge cell on the x + y = -67 diagonal (s = 93 at level 4).
    let choke = CellXY::new(-30, -37);
    clear_rect(&mut field, choke.x, choke.y, choke.x, choke.y);
    // While flat, the bridge is usable and connects both starts.
    let fp = field.footprint();
    assert_eq!(field.ramp_shape(choke), 0);
    assert!(fp.is_usable(field.map_cell(choke), 4, false));
    assert!(field.validate().is_ok());

    // Place a level-5 dry cell directly north of `choke` so `choke` becomes sloped
    // (shape 4). Now is_usable_with(..., 4) is still true, but slope-aware
    // is_usable(..., 4, true) is false.
    let north = CellXY::new(choke.x, choke.y - 1);
    clear_rect(&mut field, north.x, north.y, north.x, north.y);
    field.elevate(north, Brush::Rect(north), 5).unwrap();
    assert_ne!(field.ramp_shape(choke), 0);
    assert!(fp.is_usable_with(field.map_cell(choke), 4));
    assert!(!fp.is_usable(field.map_cell(choke), 4, true));
    let err = field.validate().unwrap_err();
    assert!(err.contains("Connect"), "unexpected error: {err}");
}

#[test]
fn elevated_starts_fail_connectivity_without_ramps() {
    let r = recipe();
    let mut no_ramps = palette(r.theater);
    no_ramps.ramps = [None; 16];
    let source = r#"
        map.require_version(2)
        -- Split the map with a level-1 plateau: only 1-level step, needs ramps to cross.
        map.elevate_rect(0, -68, 68, 68, 1)
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    let err = generate(r, source, &no_ramps).unwrap_err();
    assert!(err.contains("Connect"), "unexpected error: {err}");
    // With ramps available, the same map connects cleanly.
    assert!(generate(r, source, &palette(r.theater)).is_ok());
}

#[test]
fn tree_and_structure_block_sole_choke_point() {
    let r = recipe();
    let p = palette(r.theater);
    let corridor = r#"
        map.require_version(2)
        map.rect(-68, -68, 68, 68, "water")
        map.rect(-26, -6, -14, 6, "clear")
        map.rect(14, -6, 26, 6, "clear")
        map.rect(-14, 0, 14, 0, "clear")
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    assert!(generate(r, corridor, &p).is_ok());

    let blocked_by_tree = format!("{corridor}\nmap.tree(0, 0, 1)\n");
    let err = generate(r, &blocked_by_tree, &p).unwrap_err();
    assert!(err.contains("Connect"), "tree choke error: {err}");

    // Widen the corridor by one row south (y = 0..=1) so a 2x2 oil derrick fits
    // on dry ground and spans both rows to block the entire choke.
    let two_wide = r#"
        map.require_version(2)
        map.rect(-68, -68, 68, 68, "water")
        map.rect(-26, -6, -14, 6, "clear")
        map.rect(14, -6, 26, 6, "clear")
        map.rect(-14, 0, 14, 1, "clear")
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    assert!(generate(r, two_wide, &p).is_ok());
    let blocked_by_structure = format!("{two_wide}\nmap.structure(0, 0, \"oil\")\n");
    let err = generate(r, &blocked_by_structure, &p).unwrap_err();
    assert!(err.contains("Connect"), "structure choke error: {err}");
}

#[test]
fn map_log_is_bounded_sanitized_and_never_changes_map_bytes_or_op_budget() {
    let r = recipe();
    let p = palette(r.theater);
    let silent = r#"
        map.require_version(1)
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    let loud = r#"
        map.log("before\x1b[31m\nversion")
        map.require_version(1)
        map.log(123)
        map.log(true)
        map.log(false)
        map.log(nil)
        local long = "abcdefghij"
        for i in range(1, 5) do long = long .. long end
        map.log(long)
        for i in range(1, 50) do
            map.log("extra-" .. i)
        end
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    let silent_bytes = generate(r, silent, &p).unwrap();
    let (loud_bytes, logs) = generate_with_logs(r, loud, &p).unwrap();
    assert_eq!(
        silent_bytes, loud_bytes,
        "map.log must never alter output bytes"
    );
    assert_eq!(logs.len(), 32);
    assert_eq!(logs[0], "before[31mversion");
    assert_eq!(logs[1], "123");
    assert_eq!(logs[2], "true");
    assert_eq!(logs[3], "false");
    assert_eq!(logs[4], "nil");
    assert_eq!(logs[5].len(), 160);
    assert!(
        logs.iter()
            .all(|l| l.bytes().all(|b| (0x20..=0x7E).contains(&b)))
    );
}

fn linked_generator(entry: &str, module: &str) -> glasnost_lua::Linked {
    use glasnost_lua::{LinkPlan, Module, Unit};
    use std::collections::BTreeMap;

    LinkPlan::new(
        &Unit::parse(entry).unwrap(),
        &[Module {
            name: "atlas:layout",
            unit: &Unit::parse(module).unwrap(),
            bindings: &BTreeMap::new(),
        }],
        &BTreeMap::from([("layout".into(), 0)]),
    )
    .unwrap()
    .compile(b"=generator")
    .unwrap()
}

#[test]
fn linked_generator_draws_and_logs_once_per_fresh_sample() {
    let r = recipe();
    let p = palette(r.theater);
    let linked = linked_generator(
        "map.log('entry') map.require_version(2)
         local place = require('layout')
         if place ~= require('layout') then missing() end
         place(20)",
        "map.log('module') map.start(-20, 0)
         return function(x) map.start(x, 0) end",
    );
    let expected = generate(
        r,
        "map.require_version(2) map.start(-20, 0) map.start(20, 0)",
        &p,
    )
    .unwrap();
    for _ in 0..2 {
        let GeneratedMap { bytes, logs, .. } =
            generate_linked_with_metadata(r, &linked, &p).unwrap();
        assert_eq!(logs, ["entry", "module"]);
        assert_eq!(bytes, expected);
    }
    assert!(generate_linked_with_metadata(r, &linked, &palette(Theater::Snow)).is_err());
    assert!(generate_linked_with_metadata(Recipe { players: 1, ..r }, &linked, &p).is_err());
}

#[test]
fn linked_generator_shares_drawing_and_vm_quotas_and_maps_faults() {
    let r = recipe();
    let p = palette(r.theater);
    let work = "local i = 0 while i < 1100000 do i = i + 1 end";
    let paint = "for i in range(1, 16384) do map.cell(1, 1, 'clear') end";
    for (before, module, after, why) in [
        (
            "",
            "map.start(0, 0)",
            "map.require_version(1)",
            "begin with",
        ),
        (
            "map.require_version(1)",
            "map.elevate(0, 0, 1, 1)",
            "",
            "require_version(2)",
        ),
        (
            "map.require_version(1)",
            "map.biome('island')",
            "",
            "not allowed in packaged mod generators",
        ),
        ("map.require_version(1)", paint, paint, "32768"),
        (work, work, "", "instruction limit"),
        (
            "",
            "local t = {} while true do t[#t+1] = {} end",
            "",
            "memory",
        ),
        ("", "\r\nlocal x = 1\rmissing(x)", "", "atlas:layout line 3"),
        ("", "return 1", "missing()", "entry line 3"),
    ] {
        let linked = linked_generator(&format!("{before}\nrequire('layout')\n{after}"), module);
        let err = generate_linked_with_metadata(r, &linked, &p).unwrap_err();
        assert!(err.contains(why), "{err}, expected {why}");
    }
}

#[test]
fn preview_roles_preserve_unclassified_pixels_and_partial_coverage() {
    // spec: S-0009 claim 24. Sidecar sampling follows the encoded RGB rows.
    let r = recipe();
    let source = r#"
        map.require_version(1)
        map.rect(-3, -3, 3, 3, "ore")
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    let generated = generate_with_metadata(r, source, &palette(r.theater), true).unwrap();
    let doc = glasnost_ini::Document::parse(&generated.bytes, Default::default(), &mut Vec::new());
    let preview = glasnost_convert::map::list_facts(&doc, Default::default())
        .preview
        .unwrap()
        .decode();
    let mut rgb = preview.rgb.clone();
    generated.preview_roles.remap(&mut rgb, |_| None);
    assert!(rgb == preview.rgb);
    generated.preview_roles.remap(&mut rgb, |role| {
        (role == PreviewRole::Clear).then_some([12, 24, 36])
    });
    let n = r.size as usize;
    let at = |x: usize| (n + x) * preview.width as usize + 2 * (n + x);
    let before = preview.rgb.as_chunks::<3>().0;
    let after = rgb.as_chunks::<3>().0;
    let ore = before[at(0)];
    assert_eq!(after[at(0)], ore);
    assert_eq!(after[at(10)], [12, 24, 36]);
    assert_eq!(
        after[at(3)],
        [0, 1, 2].map(|i| ((3 * u16::from(ore[i]) + [12, 24, 36][i]) / 4) as u8)
    );
    assert_eq!(before[0], after[0]);
}

#[test]
fn biome_slug_validation_and_map_biome_provenance() {
    assert_eq!(BiomeSlug::parse("volcanic").unwrap().as_str(), "volcanic");
    assert_eq!(
        BiomeSlug::parse("0_ash-ridge.v2").unwrap().as_str(),
        "0_ash-ridge.v2"
    );
    assert!(BiomeSlug::parse(&"a".repeat(48)).is_ok());
    for bad in [
        "",
        "Volcanic",
        "-leading",
        ".dot",
        "_under",
        "has space",
        "bad/slash",
        &"a".repeat(49),
    ] {
        assert!(BiomeSlug::parse(bad).is_err(), "expected invalid: {bad}");
    }

    let r = recipe();
    let p = palette(r.theater);
    let plain = r#"
        map.require_version(1)
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    let with_biome = r#"
        map.require_version(1)
        map.biome("first-biome")
        map.start(-20, 0)
        map.biome("second_biome.2")
        map.start(20, 0)
    "#;
    let base = generate_with_metadata(r, plain, &p, true).unwrap();
    assert_eq!(base.biome, None);

    // Standalone script: last map.biome call wins and output .map bytes are bit-for-bit identical.
    let styled = generate_with_metadata(r, with_biome, &p, true).unwrap();
    assert_eq!(styled.bytes, base.bytes);
    assert_eq!(
        styled.biome.as_ref().map(BiomeSlug::as_str),
        Some("second_biome.2")
    );

    // Packaged mod generator: map.biome() is rejected with guidance toward generator_bindings.
    let err = generate_with_metadata(r, with_biome, &p, false).unwrap_err();
    assert!(err.contains("generator_bindings"), "{err}");

    // Invalid slug and non-string argument fail cleanly.
    let bad_slug = r#"
        map.require_version(1)
        map.biome("Bad Slug!")
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    assert!(generate_with_metadata(r, bad_slug, &p, true).is_err());

    let bad_arg = r#"
        map.require_version(1)
        map.biome(42)
        map.start(-20, 0)
        map.start(20, 0)
    "#;
    assert!(generate_with_metadata(r, bad_arg, &p, true).is_err());
}
