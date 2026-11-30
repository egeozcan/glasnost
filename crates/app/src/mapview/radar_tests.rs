//! The radar's kept pixel cells give the simulation's pixels (S-0410 claims
//! 6 to 10; M8 step C4 part 3) on synthetic data: the simulation's
//! synthetic ruleset with an invented sight tower and gap generator. A
//! radar kept over a game follows its changes as a radar made afresh does
//! (render perf batch RP11, #137).

use std::collections::BTreeMap;

use glasnost_map::{CellXY, Theater};
use glasnost_rules::schema::Ruleset;
use glasnost_rules::sim::BuildingType;
use glasnost_sim::econ::minimap::{self, Arrivals, Bits, Rgb, View};
use glasnost_sim::econ::shroud;
use glasnost_sim::rules::Kind;
use glasnost_sim::testkit;
use glasnost_sim::world::{HouseId, ObjectId, World};

use super::radar::Radar;

const SIZE: i32 = 40;

/// TOWER (sight 4) and GAP (gap generator, radius 3), both 1 × 1.
fn rules(shift: bool) -> Ruleset {
    let mut r = testkit::ruleset();
    r.registries.insert(
        "buildings".into(),
        ["TOWER", "GAP"].iter().map(|s| s.to_string()).collect(),
    );
    let b = |sight: i32| {
        let mut b = BuildingType {
            strength: Some(500),
            foundation: Some([1, 1]),
            ..Default::default()
        };
        b.econ.sight = Some(sight);
        b
    };
    r.sim.buildings.insert("TOWER".into(), b(4));
    let mut gap = b(0);
    gap.gap_generator = Some(true);
    gap.econ.gap_radius_in_cells = Some(3);
    r.sim.buildings.insert("GAP".into(), gap);
    r.globals.quirks.radar_pixel_cell_shift = shift;
    r
}

fn spawn(w: &mut World, kind: Kind, name: &str, h: u8, dx: i32, dy: i32) -> ObjectId {
    testkit::spawn(w, kind, name, h, testkit::mid(SIZE, dx, dy), 0)
}

/// Both composes for every house and both `quirks.shroud_on_flat_grid`
/// settings, with a flash on every object so the inversion is reached.
fn assert_same(w: &World, label: &str) {
    let g = minimap::grid(w).expect("usable cells");
    let img = minimap::image(&g);
    let cells = minimap::pixel_cells(&g, &img, w.rules().quirks.radar_pixel_cell_shift);
    let terrain: Vec<_> = (0..img.width * img.height)
        .map(|i| [(i % 251) as u8, (i % 113) as u8 + 40, (i % 61) as u8 + 90])
        .collect();
    for h in 0..2u8 {
        let house = HouseId(h);
        let mut arr = Arrivals::default();
        arr.observe(w, house, &g, &img);
        let colour = |x: HouseId| [40 + 70 * x.0, 200 - 50 * x.0, 30];
        let flash = |id: ObjectId| (id.0 % 9) as i32;
        for on_flat_grid in [true, false] {
            let view = View {
                house,
                house_colour: &colour,
                neutral: [250, 250, 250],
                flash: &flash,
                flash_frame_time: 2,
                bits: Bits([5, 6, 5]),
                on_flat_grid,
            };
            let sim = minimap::compose(w, &view, &arr, &g, &img, &terrain);
            let kept = minimap::compose_kept(w, &view, &arr, &g, &img, &terrain, &cells);
            assert_eq!(sim, kept, "{label}, house {h}, flat grid {on_flat_grid}");
            assert!(
                sim.contains(&[0, 0, 0]),
                "{label}: some shrouded pixels are black"
            );
        }
    }
}

// spec: S-0410 claims 6, 7, 8 and 10 (the kept cells and the listed-pixel winner give the same radar colours as the simulation's compose: objects, flashes, shroud and terrain, with and without gap fields, quirks.radar_pixel_cell_shift on and off)
#[test]
fn radar_compose_matches_the_sim() {
    for shift in [true, false] {
        let mut w = testkit::game_with(&rules(shift), SIZE, 3);
        spawn(&mut w, Kind::Building, "TOWER", 0, 0, 0);
        spawn(&mut w, Kind::Building, "TOWER", 1, 9, 2);
        spawn(&mut w, Kind::Vehicle, "CART", 0, 1, 1);
        spawn(&mut w, Kind::Vehicle, "CART", 1, 2, 0);
        spawn(&mut w, Kind::Vehicle, "CART", 1, 8, 3);
        testkit::run(&mut w, 3);
        assert!(!w.objects.values().any(|o| o.econ.sight.gap.is_some()));
        assert_same(&w, &format!("no gap field, shift {shift}"));
        // A field of house 1 next to house 0's tower (hostile to 0,
        // friendly to 1) and one of house 0 by house 1's tower.
        spawn(&mut w, Kind::Building, "GAP", 1, 3, 0);
        spawn(&mut w, Kind::Building, "GAP", 0, 8, 1);
        testkit::run(&mut w, 3);
        assert!(w.objects.values().any(|o| {
            o.econ
                .sight
                .gap
                .as_ref()
                .is_some_and(|g| !g.cells.is_empty())
        }));
        // The gap branch is reached: a field's own cell lies in a friendly field.
        let at = testkit::mid(SIZE, 3, 0);
        assert!(minimap::cell_in_friendly_gap(&w, HouseId(1), at));
        assert!(minimap::cell_in_friendly_gap(
            &w,
            HouseId(0),
            testkit::mid(SIZE, 8, 1)
        ));
        assert_same(&w, &format!("gap fields, shift {shift}"));
    }
}

/// Each cell's own tile colour, unlike its neighbours'.
fn tiles(w: &World) -> BTreeMap<CellXY, Rgb> {
    w.cells
        .grid
        .iter()
        .map(|(c, _)| {
            let (x, y) = (c.x.rem_euclid(256), c.y.rem_euclid(256));
            let colour = [
                (x * 37 % 256) as u8,
                (y * 53 % 256) as u8,
                ((x + y) * 11 % 256) as u8,
            ];
            (c, colour)
        })
        .collect()
}

fn radar_of(w: &World) -> Radar {
    let colours = vec![[200, 40, 40], [40, 200, 40], [40, 40, 200], [200, 200, 40]];
    Radar::new(w, Theater::Temperate, &tiles(w), colours, [250, 250, 250]).expect("usable cells")
}

/// The picture a radar made afresh for the world shows `h`.
fn fresh(w: &World, h: HouseId) -> Vec<u8> {
    let mut r = radar_of(w);
    r.observe(w, Some(h));
    r.rgba(w, Some(h))
}

/// Every house has radar (S-0410 claim 1), so that its picture is drawn.
fn with_radar(w: &mut World) {
    for h in &mut w.houses {
        h.econ.radar.available = true;
    }
}

/// Radars kept over the whole game: one for each house, and one asked for
/// both houses in turn.
struct KeptRadars {
    by_house: [Radar; 2],
    both: Radar,
}

/// Asks every kept radar for its picture and checks it against a radar made
/// afresh; gives the pictures of houses 0 and 1.
fn follows(w: &mut World, kept: &mut KeptRadars, label: &str) -> [Vec<u8>; 2] {
    with_radar(w);
    let w = &*w;
    assert_eq!(
        radar_of(w).image_rect(),
        kept.both.image_rect(),
        "{label}: the radar image stays"
    );
    [0u8, 1].map(|h| {
        let house = HouseId(h);
        let want = fresh(w, house);
        let r = &mut kept.by_house[usize::from(h)];
        r.observe(w, Some(house));
        assert_eq!(r.rgba(w, Some(house)), want, "{label}, house {h}");
        kept.both.observe(w, Some(house));
        assert_eq!(
            kept.both.rgba(w, Some(house)),
            want,
            "{label}, house {h}, the radar asked for both houses"
        );
        want
    })
}

// spec: S-0410 claims 6, 7 and 8 (render perf batch RP11, #137: a kept radar shows what a radar made afresh shows after one cell's shroud changes either way, after one object changes its house, after a friendly gap field starts and turns hostile, and after one cell's height changes which cell its point test reads, quirks.radar_pixel_cell_shift on and off)
#[test]
fn a_kept_radar_follows_shroud_houses_gaps_and_heights() {
    for shift in [true, false] {
        let mut w = testkit::game_with(&rules(shift), SIZE, 3);
        spawn(&mut w, Kind::Building, "TOWER", 0, 0, 0);
        spawn(&mut w, Kind::Building, "TOWER", 1, 9, 2);
        let cart = spawn(&mut w, Kind::Vehicle, "CART", 0, -3, 0);
        spawn(&mut w, Kind::Vehicle, "CART", 1, 0, 3);
        testkit::run(&mut w, 3);
        with_radar(&mut w);
        let mut kept = KeptRadars {
            by_house: [radar_of(&w), radar_of(&w)],
            both: radar_of(&w),
        };
        let start = follows(&mut w, &mut kept, &format!("start, shift {shift}"));
        assert!(
            follows(&mut w, &mut kept, &format!("again, shift {shift}")) == start,
            "nothing changed, nothing moves"
        );

        // One cell's shroud: an explored cell is covered again.
        let me = HouseId(0);
        let covered = testkit::mid(SIZE, 2, -2);
        assert!(shroud::explored(&w, me, covered));
        let i = w.cells.idx(covered).expect("a legal cell");
        let marks = &mut w.econ.shroud.houses[0].as_mut().expect("a player").marks;
        let explored_marks = marks[w.cells.idx(testkit::mid(SIZE, 0, 1)).unwrap()];
        marks[i] = 0;
        assert!(!shroud::explored(&w, me, covered));
        let once = follows(&mut w, &mut kept, &format!("a cell covered, shift {shift}"));
        assert!(once[0] != start[0], "the covered cell shows black");

        // One cell's shroud: a far cell is explored.
        let far = testkit::mid(SIZE, -12, 12);
        assert!(!shroud::explored(&w, me, far));
        let j = w.cells.idx(far).expect("a legal cell");
        w.econ.shroud.houses[0].as_mut().unwrap().marks[j] = explored_marks;
        assert!(shroud::explored(&w, me, far));
        let twice = follows(
            &mut w,
            &mut kept,
            &format!("a cell explored, shift {shift}"),
        );
        assert!(twice[0] != once[0], "the explored cell shows its terrain");

        // One cell's houses: house 0's cart goes over to house 1.
        w.obj_mut(cart).expect("the cart").owner = Some(HouseId(1));
        let owner = follows(
            &mut w,
            &mut kept,
            &format!("an owner changed, shift {shift}"),
        );
        assert!(owner[0] != twice[0], "the cart shows house 1's colour");

        // A friendly gap field starts, then turns hostile.
        let gap = spawn(&mut w, Kind::Building, "GAP", 0, 2, 2);
        testkit::run(&mut w, 3);
        let field = testkit::mid(SIZE, 2, 1);
        assert!(minimap::cell_in_friendly_gap(&w, me, field));
        let started = follows(&mut w, &mut kept, &format!("a gap field, shift {shift}"));
        let o = w.obj_mut(gap).expect("the generator");
        o.econ.sight.gap.as_mut().expect("a running field").owner = Some(HouseId(1));
        assert!(!minimap::cell_in_friendly_gap(&w, me, field));
        let hostile = follows(
            &mut w,
            &mut kept,
            &format!("a hostile field, shift {shift}"),
        );
        assert!(
            hostile[0] != started[0],
            "the field's cells are no longer halved"
        );

        // One cell's height: raised two levels, its point test reads the
        // cell up the slope of the grid, whose shroud differs.
        let raised = (-7..=7)
            .flat_map(|dx| (-7..=7).map(move |dy| testkit::mid(SIZE, dx, dy)))
            .find(|&c| {
                let before = minimap::cell_shrouded(&w, me, c);
                let Some(cell) = w.cells.grid.get_mut(c) else {
                    return false;
                };
                cell.level += 2;
                if w.cells.usable(c) && minimap::cell_shrouded(&w, me, c) != before {
                    return true;
                }
                w.cells.grid.get_mut(c).unwrap().level -= 2;
                false
            });
        assert!(raised.is_some(), "a cell whose height changes its shroud");
        let height = follows(&mut w, &mut kept, &format!("a cell raised, shift {shift}"));
        assert!(height[0] != hostile[0], "the raised cell's pixel follows");
    }
}

/// Each kept radar's picture is the one the simulation's composition gives.
fn same_as_sim(w: &mut World, radars: &mut [Radar; 2], label: &str) {
    with_radar(w);
    let w = &*w;
    for (h, r) in radars.iter_mut().enumerate() {
        let house = HouseId(h as u8);
        r.observe(w, Some(house));
        assert_eq!(
            r.rgba(w, Some(house)),
            r.rgba_composed(w, Some(house)),
            "{label}, house {h}"
        );
    }
}

/// The first candidate cell of the radar's point test for cell `c`
/// (S-0410 claim 6, S-0110 claim 8).
fn first_candidate(w: &World, c: CellXY) -> CellXY {
    let p = glasnost_sim::world::Pos::centre(c, 0);
    let p = glasnost_sim::world::Pos::new(p.x, p.y, w.surface_at(p.x, p.y));
    shroud::point_candidates_on(p, w.rules().quirks.shroud_negative_odd_pair, true).0
}

// spec: S-0410 claims 6, 7 and 8 (render perf batch RP11, #137: the kept layers give the simulation's composition tick after tick, with towers, carts and gap fields friendly and hostile, and after odd, even and negative levels, quirks.radar_pixel_cell_shift on and off)
#[test]
fn a_kept_radar_shows_the_sims_composition() {
    for shift in [true, false] {
        let mut w = testkit::game_with(&rules(shift), SIZE, 3);
        spawn(&mut w, Kind::Building, "TOWER", 0, 0, 0);
        spawn(&mut w, Kind::Building, "TOWER", 1, 9, 2);
        spawn(&mut w, Kind::Vehicle, "CART", 0, 1, 1);
        spawn(&mut w, Kind::Vehicle, "CART", 1, 2, 0);
        spawn(&mut w, Kind::Vehicle, "CART", 1, 8, 3);
        let mut radars = [radar_of(&w), radar_of(&w)];
        for t in 0..3 {
            testkit::run(&mut w, 1);
            same_as_sim(&mut w, &mut radars, &format!("tick {t}, shift {shift}"));
        }
        spawn(&mut w, Kind::Building, "GAP", 1, 3, 0);
        spawn(&mut w, Kind::Building, "GAP", 0, 8, 1);
        for t in 0..3 {
            testkit::run(&mut w, 1);
            same_as_sim(&mut w, &mut radars, &format!("gap tick {t}, shift {shift}"));
        }
        for (dx, level) in [(-1, 1), (0, 3), (1, -1), (2, -3), (3, 2)] {
            if let Some(cell) = w.cells.grid.get_mut(testkit::mid(SIZE, dx, -1)) {
                cell.level = level;
            }
        }
        same_as_sim(&mut w, &mut radars, &format!("levels, shift {shift}"));
        // A raised cell whose point test reads the cell up the grid.
        let up = testkit::mid(SIZE, 4, -1);
        w.cells.grid.get_mut(up).unwrap().level = 4;
        assert!(
            first_candidate(&w, up) != up,
            "the raised cell reads another"
        );
        same_as_sim(&mut w, &mut radars, &format!("raised, shift {shift}"));
        testkit::run(&mut w, 2);
        same_as_sim(&mut w, &mut radars, &format!("after, shift {shift}"));
    }
}

// spec: S-0410 claims 6 and 7, S-0009 claim 4 and S-0524 claim 8 (render batch R13, RP11 seam: the map's local area changed in play between two pictures; a kept radar's picture is the simulation's composition with the smaller area and again with the first, quirks.radar_pixel_cell_shift on and off)
#[test]
fn a_kept_radar_follows_a_changed_local_area() {
    for shift in [true, false] {
        let mut w = testkit::game_with(&rules(shift), SIZE, 3);
        spawn(&mut w, Kind::Building, "TOWER", 0, 0, 0);
        spawn(&mut w, Kind::Building, "TOWER", 1, 9, 2);
        spawn(&mut w, Kind::Vehicle, "CART", 1, 2, 0);
        testkit::run(&mut w, 3);
        let mut radars = [radar_of(&w), radar_of(&w)];
        same_as_sim(&mut w, &mut radars, &format!("start, shift {shift}"));
        let me = Some(HouseId(0));
        let whole = radars[0].rgba(&w, me);
        let local = w.cells.grid.footprint().local;
        let small = [local[0] + 4, local[1] + 4, local[2] - 8, local[3] - 8];
        w.cells.grid.set_local(small);
        assert_eq!(w.cells.grid.footprint().local, small);
        same_as_sim(&mut w, &mut radars, &format!("smaller, shift {shift}"));
        assert!(
            radars[0].rgba(&w, me) != whole,
            "the cells left out of the area change their pixels"
        );
        w.cells.grid.set_local(local);
        same_as_sim(&mut w, &mut radars, &format!("back, shift {shift}"));
        assert!(radars[0].rgba(&w, me) == whole, "the first picture again");
    }
}

// spec: S-0410 claim 6, S-0110 claim 8 and Edge cases (quirks.shroud_point_cell_wrap), S-0409 claim 14 (quirks.offmap_cells_shared), S-0009 claim 4 (render batch R13, RP11 seam: a local area reaching above the map's top row, Ly < 0, which S-0009 does not rule out, makes raised cells at the top usable whose point test's candidate lies outside 0 … 511; a kept radar's picture is the simulation's composition as the shared state of the cells that are not legal changes, the wrap switch on and off)
#[test]
fn a_kept_radar_follows_a_point_test_outside_the_cell_range() {
    for wrap in [true, false] {
        let mut r = rules(true);
        r.globals.quirks.shroud_point_cell_wrap = wrap;
        r.globals.quirks.offmap_cells_shared = true;
        let mut w = testkit::game_with(&r, SIZE, 3);
        let tower = spawn(&mut w, Kind::Building, "TOWER", 0, 0, 0);
        testkit::run(&mut w, 3);
        let local = w.cells.grid.footprint().local;
        w.cells
            .grid
            .set_local([local[0], local[1] - 10, local[2], local[3]]);
        // The legal cells of the first columns, raised 8 levels: u = 8, so the
        // point test's candidate is (x − 4, y − 4), left of column 0.
        let edge: Vec<CellXY> = w
            .cells
            .grid
            .iter()
            .map(|(c, _)| c)
            .filter(|c| c.x <= 3)
            .collect();
        for &c in &edge {
            w.cells.grid.get_mut(c).expect("a legal cell").level = 8;
        }
        let outside = edge
            .iter()
            .filter(|&&c| {
                let k = first_candidate(&w, c);
                w.cells.usable(c) && !((0..=511).contains(&k.x) && (0..=511).contains(&k.y))
            })
            .count();
        assert!(
            outside > 0,
            "a usable cell whose candidate lies outside 0 … 511"
        );
        let mut radars = [radar_of(&w), radar_of(&w)];
        same_as_sim(&mut w, &mut radars, &format!("start, wrap {wrap}"));
        let me = Some(HouseId(0));
        let before = radars[0].rgba(&w, me);
        // House 0's shared state of the cells that are not legal: explored.
        let at = w.obj(tower).expect("the tower").pos.cell();
        let shared = w.cells.grid.len();
        let (explored, first) = {
            let marks = &w.econ.shroud.houses[0].as_ref().expect("a player").marks;
            (marks[w.cells.idx(at).expect("a legal cell")], marks[shared])
        };
        assert!(!shroud::explored(&w, HouseId(0), CellXY::new(509, 0)));
        w.econ.shroud.houses[0].as_mut().unwrap().marks[shared] = explored;
        assert!(shroud::explored(&w, HouseId(0), CellXY::new(509, 0)));
        same_as_sim(
            &mut w,
            &mut radars,
            &format!("shared explored, wrap {wrap}"),
        );
        if wrap {
            assert!(
                radars[0].rgba(&w, me) != before,
                "the wrapped candidates read the shared state"
            );
        }
        w.econ.shroud.houses[0].as_mut().unwrap().marks[shared] = first;
        same_as_sim(&mut w, &mut radars, &format!("shared covered, wrap {wrap}"));
        assert!(radars[0].rgba(&w, me) == before, "the first picture again");
    }
}

/// The overlay list positions the terrain test uses: a resource, another
/// overlay, and the position that counts as no overlay (S-0410 T1).
const ORE: u8 = 0;
const ROCK: u8 = 1;
const AT_239: u8 = 239;

/// [`rules`] with a terrain object type TREE and 241 overlay types, ORE
/// (position 0) the only resource; none has a sprite (no art is loaded).
fn terrain_rules() -> Ruleset {
    use glasnost_rules::sim::{OverlayType, TerrainObjectType};
    let mut r = rules(false);
    r.registries
        .insert("terrain_objects".into(), vec!["TREE".into()]);
    r.sim
        .terrain_objects
        .insert("TREE".into(), TerrainObjectType::default());
    let names: Vec<String> = (0..241).map(|i| format!("OV{i}")).collect();
    for (i, name) in names.iter().enumerate() {
        r.sim.overlays.insert(
            name.clone(),
            OverlayType {
                has_art: Some(true),
                tiberium: Some(i == usize::from(ORE)),
                ..Default::default()
            },
        );
    }
    r.registries.insert("overlays".into(), names);
    r
}

// spec: S-0410 claim 9 (a terrain object's cell the pale yellow (200, 200, 160); a resource without a sprite the grey-yellow (170, 170, 130); another overlay without a loaded sprite (0, 0, 0); an overlay at list position 239 counts as absent, so its cell takes the tile colour; every other cell the tile colour of F7), claim 5 and F6 (the point colours scaled into the terrain picture), T1 (quirks.overlay_list_position_rules on)
#[test]
fn the_radar_terrain_colours_trees_resources_and_overlays() {
    use glasnost_map::objects::TerrainObject;
    use glasnost_sim::econ::minimap::PointSource;
    let r = terrain_rules();
    assert!(r.globals.quirks.overlay_list_position_rules);
    let mut map = testkit::empty_map(SIZE);
    let tree = testkit::mid(SIZE, 0, 0);
    let overlaid = [
        (testkit::mid(SIZE, 3, 0), ORE),
        (testkit::mid(SIZE, 0, 3), ROCK),
        (testkit::mid(SIZE, 3, 3), AT_239),
    ];
    map.objects.terrain.push(TerrainObject {
        cell: tree,
        type_name: b"TREE".to_vec(),
    });
    for (c, o) in overlaid {
        let cell = map.cells.get_mut(c).expect("a map cell");
        cell.overlay = o;
        cell.overlay_data = 0;
    }
    let rules = std::sync::Arc::new(glasnost_sim::rules::SimRules::new(&r, "radar-terrain"));
    let w = glasnost_sim::load::new_game(rules, &map, testkit::catalogue(), &testkit::setup(3))
        .expect("the synthetic game loads");
    assert!(
        w.objects
            .values()
            .any(|o| o.kind == Kind::Terrain && o.pos.cell() == tree),
        "the tree stands"
    );
    for (c, o) in overlaid {
        assert_eq!(w.cells.cell(c).unwrap().overlay, o, "the overlay at {c:?}");
        assert!(w.cells.usable(c));
    }
    let tiles = tiles(&w);
    let radar = radar_of(&w);
    let g = minimap::grid(&w).expect("usable cells");
    let img = minimap::image(&g);
    let picture = |source: &dyn Fn(CellXY) -> PointSource| {
        // spec: S-0410 Terms (a point no usable cell covers is (0, 0, 0))
        let mut points = vec![[0u8; 3]; (g.w * g.n) as usize];
        for (c, _) in w.cells.grid.iter() {
            if !w.cells.usable(c) {
                continue;
            }
            let colour = minimap::point_colour(source(c));
            for (u, v) in minimap::cell_points(g.a, g.b, g.lw, c) {
                if (0..g.w).contains(&u) && (0..g.n).contains(&v) {
                    points[(v * g.w + u) as usize] = colour;
                }
            }
        }
        minimap::terrain_picture(&g, &img, &points)
    };
    let tile = |c: CellXY| PointSource::Tile {
        colour: tiles.get(&c).copied(),
        snow: false,
    };
    let want = picture(&|c| {
        if c == tree {
            PointSource::TerrainObject
        } else if c == overlaid[0].0 {
            PointSource::ResourceWithoutSprite
        } else if c == overlaid[1].0 {
            PointSource::Overlay([0, 0, 0])
        } else {
            tile(c)
        }
    });
    assert_ne!(want, picture(&tile), "the cases change the picture");
    assert_eq!(radar.terrain_colours(), want.as_slice());
    // spec: S-0410 claim 17 (an image frame the sprite file does not have gives (0, 0, 0)); claim 9 (the tree still takes its own colour; position 239 still counts as absent)
    let sprites = [ORE, ROCK, AT_239]
        .into_iter()
        .map(|p| (p, Vec::new()))
        .collect();
    let with = Radar::new_with(
        &w,
        Theater::Temperate,
        &tiles,
        &sprites,
        vec![[200, 40, 40]],
        [250, 250, 250],
    )
    .expect("usable cells");
    let want = picture(&|c| {
        if c == tree {
            PointSource::TerrainObject
        } else if c == overlaid[0].0 || c == overlaid[1].0 {
            PointSource::Overlay([0, 0, 0])
        } else {
            tile(c)
        }
    });
    assert_eq!(with.terrain_colours(), want.as_slice(), "with sprites");
}

/// The invented frame radar colours of the test sprite's four image
/// frames; the last has no pixel data.
const STORED: [Rgb; 4] = [[200, 40, 8], [8, 200, 40], [40, 8, 200], [90, 120, 150]];

/// A sprite file of four image frames, the last with no pixel data, whose
/// entries store [`STORED`] in bytes 12 to 14 and `byte15` in byte 15
/// (S-0410 claim 17).
fn stored_colour_sprite(byte15: u8) -> Vec<u8> {
    sprite_storing(&STORED, byte15)
}

/// A sprite file of four image frames, the last with no pixel data, whose
/// entries store `colours` in bytes 12 to 14 and `byte15` in byte 15
/// (S-0410 claim 17).
fn sprite_storing(colours: &[Rgb; 4], byte15: u8) -> Vec<u8> {
    use glasnost_fmt::image::IndexedImage;
    use glasnost_fmt::shp::{FRAME_HEADER_LEN, HEADER_LEN, ShpWriter, WriteFrame};
    let frame = |w: u32, h: u32| WriteFrame {
        x: 0,
        y: 0,
        image: IndexedImage::new(w, h, vec![5; (w * h) as usize]).expect("an image"),
        compression: 1,
    };
    let mut bytes = ShpWriter {
        width: 4,
        height: 4,
        frames: vec![frame(4, 4), frame(4, 4), frame(4, 4), frame(0, 0)],
    }
    .write();
    for (k, c) in colours.iter().enumerate() {
        let at = HEADER_LEN + FRAME_HEADER_LEN * k + 12;
        bytes[at..at + 4].copy_from_slice(&[c[0], c[1], c[2], byte15]);
    }
    bytes
}

// spec: S-0410 claim 17 (bytes 12, 13 and 14 of an image frame's 24-byte entry, from byte 8 + 24k, hold its frame radar colour as red, green, blue; byte 15 has no effect; no palette lookup; an image frame with no pixel data gives its entry's colour; an image frame the file does not have gives (0, 0, 0)), claim 9 (a resource at the cell's own image frame as stored; another overlay at T1's image frame and channel order; each of a high bridge's four marked cells: image frame 0 of the sprite at list position 24, r30), T1 (positions 74 to 99: image frame 1; 127 to 138: green and blue exchanged)
#[test]
fn the_radar_terrain_takes_the_stored_frame_radar_colours() {
    use glasnost_sim::econ::minimap::PointSource;
    let r = terrain_rules();
    assert!(r.globals.quirks.overlay_list_position_rules);
    let mut map = testkit::empty_map(SIZE);
    let at = |dx: i32, dy: i32| testkit::mid(SIZE, dx, dy);
    // (cell, list position, the cell's image frame, the point colour)
    let cases: [(CellXY, u8, u8, Rgb); 7] = [
        (at(-9, -3), ROCK, 2, STORED[2]),
        (at(-6, -3), ORE, 1, STORED[1]),
        (at(-3, -3), 130, 0, [200, 8, 40]),
        (at(0, -3), 80, 3, STORED[1]),
        (at(3, -3), ROCK, 3, STORED[3]),
        (at(6, -3), ROCK, 9, [0, 0, 0]),
        (at(0, 6), 24, 5, STORED[0]),
    ];
    for (c, o, f, _) in cases {
        let cell = map.cells.get_mut(c).expect("a map cell");
        cell.overlay = o;
        cell.overlay_data = f;
    }
    let rules = std::sync::Arc::new(glasnost_sim::rules::SimRules::new(&r, "radar-stored"));
    let w = glasnost_sim::load::new_game(rules, &map, testkit::catalogue(), &testkit::setup(3))
        .expect("the synthetic game loads");
    for (c, o, _, _) in cases {
        assert_eq!(w.cells.cell(c).unwrap().overlay, o, "the overlay at {c:?}");
        assert!(w.cells.usable(c));
    }
    let bridge = at(0, 6);
    assert!(
        w.cells.is_bridge(bridge),
        "the high bridge's own cell is a deck cell"
    );
    let tiles = tiles(&w);
    let g = minimap::grid(&w).expect("usable cells");
    let img = minimap::image(&g);
    let mut want: BTreeMap<CellXY, Rgb> = cases.iter().map(|&(c, _, _, rgb)| (c, rgb)).collect();
    // spec: S-0410 claim 9 r30 (the bridge's three other marked cells, S-0211 claim 15, take the bridge colour too)
    want.extend([at(0, 7), at(0, 5), at(0, 4)].map(|c| (c, STORED[0])));
    let picture = {
        // spec: S-0410 Terms (a point no usable cell covers is (0, 0, 0))
        let mut points = vec![[0u8; 3]; (g.w * g.n) as usize];
        for (c, _) in w.cells.grid.iter() {
            if !w.cells.usable(c) {
                continue;
            }
            let colour = match want.get(&c) {
                Some(&rgb) => rgb,
                None => minimap::point_colour(PointSource::Tile {
                    colour: tiles.get(&c).copied(),
                    snow: false,
                }),
            };
            for (u, v) in minimap::cell_points(g.a, g.b, g.lw, c) {
                if (0..g.w).contains(&u) && (0..g.n).contains(&v) {
                    points[(v * g.w + u) as usize] = colour;
                }
            }
        }
        minimap::terrain_picture(&g, &img, &points)
    };
    for byte15 in [0, 255] {
        let file = stored_colour_sprite(byte15);
        let frames = glasnost_fmt::shp::Shp::parse(&file)
            .expect("the test sprite reads")
            .frames;
        let sprites = [ORE, ROCK, 24, 80, 130]
            .into_iter()
            .map(|p| (p, frames.clone()))
            .collect();
        let radar = Radar::new_with(
            &w,
            Theater::Temperate,
            &tiles,
            &sprites,
            vec![[200, 40, 40]],
            [250, 250, 250],
        )
        .expect("usable cells");
        assert_eq!(
            radar.terrain_colours(),
            picture.as_slice(),
            "byte 15 = {byte15}"
        );
    }
}

/// The invented frame radar colours of a second test sprite, for the overlay
/// types whose own sprite the bridge row must not read.
const OTHER: [Rgb; 4] = [[11, 22, 33], [44, 55, 66], [77, 88, 99], [1, 2, 3]];

// spec: S-0410 claim 9 r30 (the bridge row: every cell an intact high bridge marks takes image frame 0 of the sprite of the overlay type at list position 24, as stored with no channel exchange, whichever high-bridge overlay marked it, whatever overlay it holds, and when several mark it; without that sprite (0, 0, 0); a cell no intact high bridge marks, a low-bridge cell or a cell of a destroyed high bridge, proceeds to the rows below), S-0211 claim 15 (an overlay at 24 or 237 marks (x, y + 1) to (x, y − 2), one at 25 or 238 (x + 1, y) to (x − 2, y); part d: a destroyed high bridge's cells stop being high-bridge cells), claim 17 and T1 (the overlay rows), S-0511 Import mapping and S-0202 Formulas (low-bridge pieces from bases 74 and 205)
#[test]
fn every_cell_a_high_bridge_marks_takes_the_bridge_colour() {
    let r = terrain_rules();
    assert!(r.globals.quirks.overlay_list_position_rules);
    let mut map = testkit::empty_map(SIZE);
    let at = |dx: i32, dy: i32| testkit::mid(SIZE, dx, dy);
    // (cell, list position, the cell's image frame)
    let placed: [(CellXY, u8, u8); 12] = [
        // A high bridge at 24 with a rock and a green-blue-exchange overlay in two of its marked cells.
        (at(0, 0), 24, 5),
        (at(0, 1), ROCK, 2),
        (at(0, -1), 130, 1),
        // A high bridge at 25 with a resource in a marked cell.
        (at(-8, 6), 25, 0),
        (at(-9, 6), ORE, 1),
        // High bridges at 238 and 237 that both mark (7, 6).
        (at(8, 6), 238, 3),
        (at(7, 8), 237, 2),
        // A high bridge at 24 that is destroyed before the radar is made, a rock in a marked cell.
        (at(-8, -8), 24, 2),
        (at(-8, -7), ROCK, 1),
        // Low-bridge pieces, which no high bridge marks.
        (at(10, -6), 74, 0),
        (at(11, -6), 205, 0),
        // A rock beside the first bridge, unmarked.
        (at(1, 0), ROCK, 2),
    ];
    for (c, o, f) in placed {
        let cell = map.cells.get_mut(c).expect("a map cell");
        cell.overlay = o;
        cell.overlay_data = f;
    }
    let rules = std::sync::Arc::new(glasnost_sim::rules::SimRules::new(&r, "radar-bridges"));
    let mut w = glasnost_sim::load::new_game(rules, &map, testkit::catalogue(), &testkit::setup(3))
        .expect("the synthetic game loads");
    for (c, o, _) in placed {
        assert_eq!(w.cells.cell(c).unwrap().overlay, o, "the overlay at {c:?}");
    }
    let marked: Vec<CellXY> = [
        (0, 1),
        (0, 0),
        (0, -1),
        (0, -2),
        (-7, 6),
        (-8, 6),
        (-9, 6),
        (-10, 6),
        (9, 6),
        (8, 6),
        (7, 6),
        (6, 6),
        (7, 9),
        (7, 8),
        (7, 7),
    ]
    .into_iter()
    .map(|(dx, dy)| at(dx, dy))
    .collect();
    let destroyed: Vec<CellXY> = [(-8, -7), (-8, -8), (-8, -9), (-8, -10)]
        .into_iter()
        .map(|(dx, dy)| at(dx, dy))
        .collect();
    // spec: S-0211 claim 15 (d) (a destroyed high bridge's cells stop being high-bridge cells)
    w.cells.unmark_high_bridge(&destroyed);
    for &c in &marked {
        assert!(w.cells.is_bridge(c), "{c:?} is a high-bridge cell");
        assert!(w.cells.usable(c));
    }
    for c in destroyed
        .iter()
        .copied()
        .chain([at(10, -6), at(11, -6), at(1, 0)])
    {
        assert!(!w.cells.is_bridge(c), "{c:?} is no high-bridge cell");
        assert!(w.cells.usable(c));
    }
    let tiles = tiles(&w);
    let g = minimap::grid(&w).expect("usable cells");
    let img = minimap::image(&g);
    let picture = |want: &BTreeMap<CellXY, Rgb>| {
        use glasnost_sim::econ::minimap::PointSource;
        // spec: S-0410 Terms (a point no usable cell covers is (0, 0, 0))
        let mut points = vec![[0u8; 3]; (g.w * g.n) as usize];
        for (c, _) in w.cells.grid.iter() {
            if !w.cells.usable(c) {
                continue;
            }
            let colour = match want.get(&c) {
                Some(&rgb) => rgb,
                None => minimap::point_colour(PointSource::Tile {
                    colour: tiles.get(&c).copied(),
                    snow: false,
                }),
            };
            for (u, v) in minimap::cell_points(g.a, g.b, g.lw, c) {
                if (0..g.w).contains(&u) && (0..g.n).contains(&v) {
                    points[(v * g.w + u) as usize] = colour;
                }
            }
        }
        minimap::terrain_picture(&g, &img, &points)
    };
    // The rows below the bridge row: the destroyed bridge's own cell takes
    // its overlay's sprite at its own image frame, the rocks theirs, the
    // low-bridge pieces T1's image frame 1.
    let below = [
        (at(-8, -8), STORED[2]),
        (at(-8, -7), STORED[1]),
        (at(10, -6), OTHER[1]),
        (at(11, -6), OTHER[1]),
        (at(1, 0), STORED[2]),
    ];
    let file = |colours: &[Rgb; 4]| {
        glasnost_fmt::shp::Shp::parse(&sprite_storing(colours, 0))
            .expect("the test sprite reads")
            .frames
    };
    let (stored, other) = (file(&STORED), file(&OTHER));
    let mut sprites: super::radar::OverlaySprites = [ORE, ROCK, 24]
        .into_iter()
        .map(|p| (p, stored.clone()))
        .chain([25, 130, 237, 238, 74, 205].map(|p| (p, other.clone())))
        .collect();
    let radar = |sprites: &super::radar::OverlaySprites| {
        Radar::new_with(
            &w,
            Theater::Temperate,
            &tiles,
            sprites,
            vec![[200, 40, 40]],
            [250, 250, 250],
        )
        .expect("usable cells")
    };
    let mut want: BTreeMap<CellXY, Rgb> = below.into_iter().collect();
    want.extend(marked.iter().map(|&c| (c, STORED[0])));
    assert_eq!(
        radar(&sprites).terrain_colours(),
        picture(&want).as_slice(),
        "with the sprite at list position 24"
    );
    // spec: S-0410 claim 9 (the overlay type at list position 24 without a loaded sprite: (0, 0, 0) on every marked cell)
    sprites.remove(&24);
    let below = [
        (at(-8, -8), [0, 0, 0]),
        (at(-8, -7), STORED[1]),
        (at(10, -6), OTHER[1]),
        (at(11, -6), OTHER[1]),
        (at(1, 0), STORED[2]),
    ];
    let mut want: BTreeMap<CellXY, Rgb> = below.into_iter().collect();
    want.extend(marked.iter().map(|&c| (c, [0, 0, 0])));
    assert_eq!(
        radar(&sprites).terrain_colours(),
        picture(&want).as_slice(),
        "without the sprite at list position 24"
    );
}

// spec: S-0410 Import mapping (FlashFrameTime and RadarCombatFlashTime; absent: 7 and 21)
#[test]
fn the_flash_times_come_from_the_rules_or_their_absent_values() {
    use super::radar::FlashTimes;
    use glasnost_rules::sim_econ::EconGeneral;
    let absent = FlashTimes::of(&EconGeneral::default());
    assert_eq!(
        absent,
        FlashTimes {
            frame: 7,
            combat: 21
        }
    );
    assert_eq!(FlashTimes::default(), absent);
    let set = EconGeneral {
        flash_frame_time: Some(3),
        radar_combat_flash_time: Some(40),
        ..Default::default()
    };
    assert_eq!(
        FlashTimes::of(&set),
        FlashTimes {
            frame: 3,
            combat: 40
        }
    );
    let one = EconGeneral {
        radar_combat_flash_time: Some(9),
        ..Default::default()
    };
    assert_eq!(
        FlashTimes::of(&one),
        FlashTimes {
            frame: 7,
            combat: 9
        }
    );
}

/// A reported hit on object `id` with `result` and the healths `health`.
fn hit_effect(
    id: u32,
    result: glasnost_sim::combat::damage::HitResult,
    health: (i32, i32),
) -> glasnost_sim::combat::effects::Effect {
    glasnost_sim::combat::effects::Effect::Hit {
        id: ObjectId(id),
        of: glasnost_sim::econ::TypeRef {
            kind: Kind::Vehicle,
            index: 0,
        },
        owner: None,
        pos: Default::default(),
        result,
        attacker: None,
        warhead: None,
        health,
    }
}

// spec: S-0410 claim 16 (hits reported unchanged, now yellow, now red or now dead start the countdown and unaffected or post-mortem ones do not, whatever the change of health; a hit in the tick numbered n gives t = C − (m − n) at tick number m, C − 1 in the first frame after it; a start while it runs restarts it; it has ended at t ≤ 0; a press between ticks gives t = C before the next tick; the countdown stands still while the tick number does), S-0201 claim 1 (the final tick leaves the tick number at itself)
#[test]
fn a_flash_runs_down_from_the_tick_it_starts_in() {
    use super::radar::FlashTimes;
    use glasnost_sim::combat::damage::HitResult::*;
    let mut w = testkit::game_with(&rules(false), SIZE, 3);
    let mut r = radar_of(&w);
    r.set_flash_times(FlashTimes {
        frame: 2,
        combat: 3,
    });
    // A tick numbered 10 has run: the frames after it show tick number 11.
    w.tick = 11;
    let results = [
        Unchanged, NowYellow, NowRed, NowDead, Unaffected, PostMortem,
    ];
    let effects: Vec<_> = results
        .iter()
        .enumerate()
        .map(|(i, &res)| hit_effect(i as u32 + 1, res, (100, 1)))
        .chain([hit_effect(7, NowRed, (10, 25))])
        .collect();
    r.count_flashes(&effects, &w);
    for id in [1, 2, 3, 4, 7] {
        assert_eq!(r.flash_of(ObjectId(id), &w), 2, "object {id}: C − 1");
    }
    assert_eq!(r.flash_of(ObjectId(5), &w), 0, "unaffected");
    assert_eq!(r.flash_of(ObjectId(6), &w), 0, "post-mortem");
    w.tick = 12;
    r.count_flashes(&[], &w);
    assert_eq!(r.flash_of(ObjectId(1), &w), 1);
    w.tick = 13;
    r.count_flashes(&[hit_effect(1, Unchanged, (90, 80))], &w);
    assert_eq!(r.flash_of(ObjectId(1), &w), 2, "a new hit starts it again");
    assert_eq!(r.flash_of(ObjectId(2), &w), 0, "ended at t = 0");
    // A press between ticks: t = C until the next tick.
    r.start_flashes(&[ObjectId(9)], &w);
    assert_eq!(r.flash_of(ObjectId(9), &w), 3);
    // The final tick runs but leaves the tick number at itself: its hit
    // shows t = C in the frames after it.
    w.econ.end.finished = true;
    r.count_flashes(&[hit_effect(8, NowYellow, (100, 90))], &w);
    assert_eq!(r.flash_of(ObjectId(8), &w), 3);
    w.tick = 14;
    w.econ.end.finished = false;
    r.count_flashes(&[], &w);
    assert_eq!(r.flash_of(ObjectId(1), &w), 1);
    r.end_flashes();
    assert_eq!(r.flash_of(ObjectId(1), &w), 0, "ended");
}

// spec: S-0410 claim 16 (with a combat flash time C ≤ 0 no start makes the countdown run, so nothing flashes)
#[test]
fn no_flash_runs_with_a_combat_flash_time_of_0_or_less() {
    use super::radar::FlashTimes;
    use glasnost_sim::combat::damage::HitResult;
    let mut w = testkit::game_with(&rules(false), SIZE, 3);
    w.tick = 5;
    for combat in [0, -5] {
        let mut r = radar_of(&w);
        r.set_flash_times(FlashTimes { frame: 2, combat });
        r.count_flashes(&[hit_effect(1, HitResult::NowRed, (100, 10))], &w);
        r.start_flashes(&[ObjectId(2)], &w);
        assert_eq!(r.flash_of(ObjectId(1), &w), 0, "C = {combat}: a hit");
        assert_eq!(r.flash_of(ObjectId(2), &w), 0, "C = {combat}: a press");
    }
}
