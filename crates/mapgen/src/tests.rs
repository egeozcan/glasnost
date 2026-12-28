use super::*;
use crate::field::{Field, Material};
use glasnost_map::CellXY;
use glasnost_sim::econ::resource::TOP_STAGE;

fn recipe() -> Recipe {
    Recipe {
        pack: Pack::Yuri,
        seed: 0,
        players: 2,
        size: 80,
        theater: Theater::Temperate,
    }
}

fn palette(theater: Theater) -> Palette {
    Palette {
        theater,
        clear: 3,
        water: 15,
        rough: 33,
        sand: 62,
        green: 95,
        pave: 96,
        ore: vec![37, 39, 40],
        gems: vec![11, 13],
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
        ("map.require_version(2)", "unsupported API"),
        ("map.require_version(1) map.require_version(1)", "only once"),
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
