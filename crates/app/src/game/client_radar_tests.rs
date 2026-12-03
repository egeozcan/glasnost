//! The live radar map of a game through the windowless client on synthetic
//! data (invented rules and map, `glasnost_ai::fixture`): what the radar
//! shows of the game's own history (S-0410 claims 8 and 10).

use super::access_tests::{client, own, session_mut, start_by_keyboard};
use super::*;
use glasnost_map::CellXY;
use glasnost_sim::combat::damage::{self, Hit};
use glasnost_sim::econ::minimap;
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, ObjectId};

/// The bits per channel of the radar's display (S-0410 Terms: 5, 6, 5).
const BITS: [u32; 3] = [5, 6, 5]; // spec: S-0410 Terms (5 bits red, 6 green, 5 blue)

/// The house's radar is on for the rest of the game (S-0410 claim 1).
fn radar_on(s: &mut Session, h: HouseId) {
    let r = &mut s.play.game.world.houses[usize::from(h.0)].econ.radar;
    r.free = true;
    r.available = true;
}

/// The RGBA index of the radar map pixel object `id` stands at (S-0410
/// F4; inside the radar image an own object's clamped pixel is its own).
fn pixel_of(s: &Session, id: ObjectId) -> usize {
    let w = s.play.world();
    let g = minimap::grid(w).expect("usable cells");
    let img = minimap::image(&g);
    let o = w.obj(id).expect("the object");
    let (p, q) = minimap::object_pixel(&g, &img, o.pos.x, o.pos.y, false);
    let (left, top, iw, ih) = s.radar.as_ref().expect("a radar").image_rect();
    assert!(
        (0..iw).contains(&p) && (0..ih).contains(&q),
        "inside the image"
    );
    (((top + q) * crate::mapview::radar::SIZE.0 + left + p) * 4) as usize
}

fn rgb_at(s: &Session, at: usize) -> [u8; 3] {
    let px = s.radar_rgba().expect("a radar picture");
    [px[at], px[at + 1], px[at + 2]]
}

/// The radar colour `c` inverted at the display's bits (S-0410 Terms
/// *radar colour*: each channel value c of k bits becomes 2^k − 1 − c).
fn inverted(c: [u8; 3]) -> [u8; 3] {
    std::array::from_fn(|i| {
        let k = BITS[i];
        let v = u32::from(c[i]) >> (8 - k);
        (((1 << k) - 1 - v) << (8 - k)) as u8
    })
}

/// A hit of `amount` with the synthetic rules' first warhead on `id`.
fn hurt(s: &mut Session, id: ObjectId, amount: i32) {
    let w = &mut s.play.game.world;
    assert!(!w.rules().combat.warheads.is_empty(), "a warhead");
    let before = w.obj(id).expect("alive").health;
    damage::apply(
        w,
        id,
        Hit {
            amount,
            warhead: Some(0),
            distance: 0,
            attacker: None,
            house: None,
            ignore_defences: false,
            no_escape: false,
        },
    );
    let after = w.obj(id).expect("still alive").health;
    assert!(after < before, "the hit took health");
}

// spec: S-0410 claim 10 and F5 (an own object hurt flashes: inverted in the ticks whose remaining countdown t has trunc((t − 1) / F) odd, with F the flash frame time; the absent values 7 and 21 of Import mapping); objects of other houses do not flash; claim 16 (a hit reported unchanged or worse starts the countdown, which loses one per tick from C − 1 in the first frame after the hit's tick)
#[test]
fn a_hurt_own_unit_flashes_on_the_radar_and_an_enemy_does_not() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let mcv = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    let me = s.play.me();
    let enemy_house = (0..s.play.world().houses.len())
        .map(|i| HouseId(i as u8))
        .find(|&h| h != me)
        .expect("another house");
    let at = s.play.world().obj(mcv).unwrap().pos.cell();
    let enemy = glasnost_sim::testkit::spawn(
        &mut s.play.game.world,
        Kind::Vehicle,
        // Unarmed, so no shot of its own hurts the unit again.
        "TRUCK",
        enemy_house.0,
        CellXY::new(at.x + 4, at.y - 4),
        0,
    );
    radar_on(s, me);
    s.step();
    s.step();
    let own_at = pixel_of(s, mcv);
    let enemy_at = pixel_of(s, enemy);
    assert_ne!(own_at, enemy_at, "the two stand at different pixels");
    let own_normal = rgb_at(s, own_at);
    let enemy_normal = rgb_at(s, enemy_at);
    assert_ne!(own_normal, [0, 0, 0], "the own unit shows");
    assert_ne!(enemy_normal, [0, 0, 0], "the enemy shows");
    hurt(s, mcv, 10);
    hurt(s, enemy, 10);
    // spec: S-0410 Import mapping (FlashFrameTime absent: 7; RadarCombatFlashTime absent: 21)
    let (f, combat) = (7, 21);
    let mut flashed = 0;
    for k in 0..combat + 3 {
        s.step();
        // spec: S-0410 claim 16 (a hit in the tick numbered n: t = C − (m − n) in a frame drawn at tick number m, so C − 1 in the first frame after it)
        let t = combat - 1 - k;
        let want = if t >= 1 && minimap::flash_inverted(t, f) {
            flashed += 1;
            inverted(own_normal)
        } else {
            own_normal
        };
        assert_eq!(rgb_at(s, own_at), want, "own unit, countdown {t}");
        assert_eq!(rgb_at(s, enemy_at), enemy_normal, "enemy, countdown {t}");
    }
    assert!(flashed > 0, "some ticks invert");
}

/// Short test flash times: the flash frame time 1, so the countdown
/// inverts at every even remaining time, and the combat flash time 4.
const TEST_FLASH: crate::mapview::radar::FlashTimes = crate::mapview::radar::FlashTimes {
    frame: 1,
    combat: 4,
};

/// A started client game with the local player's base unit and a second
/// own vehicle at another radar pixel, the radar on and the short test
/// flash times; gives the two objects and their pixels' normal colours.
fn two_own_units(c: &mut Client) -> ([ObjectId; 2], [usize; 2], [[u8; 3]; 2]) {
    start_by_keyboard(c);
    let mcv = own(c, Kind::Vehicle)[0];
    let s = session_mut(c);
    let me = s.play.me();
    let at = s.play.world().obj(mcv).unwrap().pos.cell();
    let truck = glasnost_sim::testkit::spawn(
        &mut s.play.game.world,
        Kind::Vehicle,
        "TRUCK",
        me.0,
        CellXY::new(at.x + 4, at.y - 4),
        0,
    );
    radar_on(s, me);
    s.radar
        .as_mut()
        .expect("a radar")
        .set_flash_times(TEST_FLASH);
    s.step();
    s.step();
    let ids = [mcv, truck];
    let at = ids.map(|id| pixel_of(s, id));
    assert_ne!(at[0], at[1], "the two stand at different pixels");
    let normal = at.map(|p| rgb_at(s, p));
    assert!(normal.iter().all(|&n| n != [0, 0, 0]), "both show");
    (ids, at, normal)
}

/// The colour of a pixel whose object's countdown has `t` left (S-0410
/// claim 10, with [`TEST_FLASH`]'s flash frame time).
fn flash_colour(normal: [u8; 3], t: i32) -> [u8; 3] {
    if t >= 1 && minimap::flash_inverted(t, TEST_FLASH.frame) {
        inverted(normal)
    } else {
        normal
    }
}

// spec: S-0410 claim 16 (the hit's reported result decides, not the change of health: a hit reported post-mortem starts nothing, even one that took health, and a cyborg's crippling hit reported now red starts the countdown, even when it leaves more health than before; a hit reported unaffected starts nothing), S-0302 claims 12, 15 and 16
#[test]
fn the_reported_result_decides_whether_a_hit_starts_the_flash() {
    use glasnost_sim::combat::damage::HitResult;
    use glasnost_sim::combat::effects::Effect;
    let mut c = client((800, 600), 100);
    let ([a, b], at, normal) = two_own_units(&mut c);
    let s = session_mut(&mut c);
    let me = s.play.me();
    let hit = |w: &glasnost_sim::world::World, id: ObjectId, result, health| {
        let o = w.obj(id).expect("the object");
        Effect::Hit {
            id,
            of: glasnost_sim::econ::TypeRef {
                kind: o.kind,
                index: o.type_index,
            },
            owner: Some(me),
            pos: o.pos,
            result,
            attacker: None,
            warhead: Some(0),
            health,
        }
    };
    // The results as the simulation reports them, on synthetic healths.
    let w = &s.play.game.world;
    let effects = [
        hit(w, a, HitResult::PostMortem, (100, 1)),
        hit(w, a, HitResult::Unaffected, (50, 60)),
        hit(w, b, HitResult::NowRed, (10, 25)),
    ];
    s.play.game.world.effects.extend(effects);
    // The hits are reported with the next tick, whose tick number they land in.
    for k in 1..=TEST_FLASH.combat + 1 {
        s.step();
        let t = TEST_FLASH.combat - k;
        assert_eq!(rgb_at(s, at[0]), normal[0], "post-mortem, frame {k}");
        assert_eq!(
            rgb_at(s, at[1]),
            flash_colour(normal[1], t),
            "now red, countdown {t}"
        );
    }
}

// spec: S-0410 claim 16 (a select group press that is not a repeat starts the countdown of every member the local player owns on the map, with t = C in the frames before the next tick; a repeat, make group, add group and centre group start nothing; a running countdown is not restarted by them), S-0214 claim 33 (the repeat)
#[test]
fn a_select_group_press_starts_the_flash_of_its_members() {
    use crate::game::session::GroupCommand;
    let mut c = client((800, 600), 100);
    let ([a, _], at, normal) = two_own_units(&mut c);
    let s = session_mut(&mut c);
    s.play.selection = vec![a];
    s.group_key(1, GroupCommand::Make);
    s.play.selection.clear();
    assert_eq!(rgb_at(s, at[0]), normal[0], "make group starts nothing");
    s.clock_ms += 5000;
    s.group_key(1, GroupCommand::Select);
    assert_eq!(s.play.selection, vec![a], "the group is selected");
    let c4 = TEST_FLASH.combat;
    assert_eq!(
        rgb_at(s, at[0]),
        flash_colour(normal[0], c4),
        "t = C at once"
    );
    assert_eq!(rgb_at(s, at[1]), normal[1], "not a member");
    s.step();
    assert_eq!(rgb_at(s, at[0]), flash_colour(normal[0], c4 - 1));
    // A repeat (within 800 ms, the selection the group's), then the other
    // commands: none starts the countdown again.
    s.group_key(1, GroupCommand::Select);
    s.group_key(1, GroupCommand::Add);
    s.group_key(1, GroupCommand::Make);
    s.group_key(1, GroupCommand::Centre);
    assert_eq!(
        rgb_at(s, at[0]),
        flash_colour(normal[0], c4 - 1),
        "not restarted"
    );
    for k in 2..=c4 + 1 {
        s.step();
        assert_eq!(
            rgb_at(s, at[0]),
            flash_colour(normal[0], c4 - k),
            "frame {k}"
        );
        assert_eq!(rgb_at(s, at[1]), normal[1], "not a member, frame {k}");
    }
}

/// The radar picture a client frame sends, if it sends one.
fn sent_radar(c: &mut Client) -> Option<Vec<u8>> {
    let (_, images) = c.frame();
    images
        .changed
        .into_iter()
        .find(|(id, ..)| *id == RADAR_IMAGE)
        .map(|(.., rgba)| rgba)
}

/// The colour at RGBA index `at` of a radar picture.
fn rgb_of(px: &[u8], at: usize) -> [u8; 3] {
    [px[at], px[at + 1], px[at + 2]]
}

// spec: S-0410 claim 16 (a select group press is handled between ticks, so a frame drawn before the next tick has t = C), claim 10 (each drawn frame shows its countdown's colour); design: render (#523): the client's frame sends the radar picture a press changed without a tick
#[test]
fn a_select_group_press_shows_on_the_radar_before_the_next_tick() {
    use crate::game::session::GroupCommand;
    let mut c = client((800, 600), 100);
    let ([a, _], at, normal) = two_own_units(&mut c);
    let s = session_mut(&mut c);
    s.play.selection = vec![a];
    s.group_key(1, GroupCommand::Make);
    s.play.selection.clear();
    s.clock_ms += 5000;
    let first = sent_radar(&mut c).expect("the first frame sends the radar");
    assert_eq!(rgb_of(&first, at[0]), normal[0], "no flash yet");
    assert_eq!(sent_radar(&mut c), None, "an unchanged picture is not sent");
    let tick = session_mut(&mut c).play.game.world.tick;
    session_mut(&mut c).group_key(1, GroupCommand::Select);
    assert_eq!(
        session_mut(&mut c).play.game.world.tick,
        tick,
        "no tick ran"
    );
    let c4 = TEST_FLASH.combat;
    let want = flash_colour(normal[0], c4);
    assert_ne!(want, normal[0], "t = C inverts with the test flash times");
    let sent = sent_radar(&mut c).expect("the press's frame sends the radar");
    assert_eq!(
        rgb_of(&sent, at[0]),
        want,
        "t = C in the frame after the press"
    );
    assert_eq!(sent_radar(&mut c), None, "and is not sent again");
}

// design: render (#523): a game put in place at the tick the radar was last sent at (a rejoin, M9 N5) ends the flashes (design: render (#475)), and the client's next frame sends the picture of the game put in place
#[test]
fn a_game_put_in_place_at_the_same_tick_shows_on_the_radar() {
    let mut c = client((800, 600), 100);
    let ([a, _], at, normal) = two_own_units(&mut c);
    hurt(session_mut(&mut c), a, 10);
    // spec: S-0410 claim 16 (C − 1 in the first frame after the hit's tick, C − 2 in the next)
    let t = (1..TEST_FLASH.combat)
        .map(|k| {
            session_mut(&mut c).step();
            TEST_FLASH.combat - k
        })
        .find(|&t| flash_colour(normal[0], t) != normal[0])
        .expect("a tick that inverts");
    let shown = sent_radar(&mut c).expect("the frame sends the radar");
    assert_eq!(rgb_of(&shown, at[0]), inverted(normal[0]), "countdown {t}");
    let s = session_mut(&mut c);
    let tick = s.play.game.world.tick;
    let saved = s.play.game.save();
    let w = s.play.world();
    let game = glasnost_ai::game::Game::load(
        &saved,
        w.rules_arc(),
        w.catalogue.clone().expect("a catalogue"),
    )
    .expect("the game loads");
    s.replace_game(game);
    assert_eq!(s.play.game.world.tick, tick, "the same tick");
    let sent = sent_radar(&mut c).expect("the frame after sends the radar");
    assert_eq!(rgb_of(&sent, at[0]), normal[0], "no flash goes on");
}

/// A move order of `actor` to `to`, as its owner gives it.
fn move_order(actor: ObjectId, to: CellXY) -> glasnost_sim::orders::Order {
    use glasnost_sim::orders::Order;
    use glasnost_sim::rules::Behaviour;
    use glasnost_sim::world::Target;
    Order::Behaviour {
        actor,
        behaviour: Behaviour::Move,
        attack_move: false,
        target: None,
        dest: Some(Target::Cell(to)),
    }
}

/// Two empty cells near `around` whose objects stand at one radar pixel
/// (S-0410 F4), not the pixel of `around`.
fn shared_pixel(s: &Session, around: CellXY) -> (CellXY, CellXY) {
    use glasnost_sim::world::{Layer, Pos};
    let w = s.play.world();
    let g = minimap::grid(w).expect("usable cells");
    let img = minimap::image(&g);
    let px = |c: CellXY| {
        let p = Pos::centre(c, 0);
        minimap::object_pixel(&g, &img, p.x, p.y, false)
    };
    let near: Vec<CellXY> = (-4..=4)
        .flat_map(|dy| (-4..=4).map(move |dx| CellXY::new(around.x + dx, around.y + dy)))
        .filter(|&c| {
            w.cells.usable(c) && w.cells.list(c, Layer::Ground).is_empty() && px(c) != px(around)
        })
        .collect();
    for (i, &a) in near.iter().enumerate() {
        if let Some(&b) = near[i + 1..].iter().find(|&&b| px(b) == px(a)) {
            return (a, b);
        }
    }
    panic!("no two cells near {around:?} share a radar pixel");
}

/// Steps until `id` stands within `near` cells of `to` (at most 300 ticks).
fn walk(s: &mut Session, id: ObjectId, to: CellXY, near: i32) {
    let owner = s
        .play
        .world()
        .obj(id)
        .and_then(|o| o.owner)
        .expect("an owner");
    assert!(
        s.play.game.issue(owner, move_order(id, to)),
        "the move is taken"
    );
    let there = |c: CellXY| (c.x - to.x).abs() <= near && (c.y - to.y).abs() <= near;
    for _ in 0..300 {
        if s.play.world().obj(id).is_some_and(|o| there(o.pos.cell())) {
            return;
        }
        s.step();
    }
    let o = s.play.world().obj(id);
    panic!(
        "{id:?} did not reach {to:?}: at {:?}, doing {:?}",
        o.map(|o| o.pos.cell()),
        o.map(|o| o.beh.current)
    );
}

/// The side of the rejoin test's map: large enough that neighbouring cells
/// share radar pixels.
const REJOIN_SIZE: i32 = 100;

/// A session of a skirmish of three player houses with no brain on a flat
/// clear map of side [`REJOIN_SIZE`], played from house 0, each house in a
/// radar colour of its own.
fn rejoin_session() -> Session {
    use glasnost_sim::econ::setup::{self, Player, Settings};
    use glasnost_sim::testkit;
    let rules = glasnost_ai::fixture::rules();
    let mut map = testkit::empty_map(REJOIN_SIZE);
    for (k, dx, dy) in [(0u16, -30, 0), (1, 30, 0), (2, 0, 30)] {
        let c = testkit::mid(REJOIN_SIZE, dx, dy);
        map.waypoints.insert(k, (c.x as i16, c.y as i16));
    }
    let player = |name: &str, start: u32| Player {
        name: name.into(),
        country: "Alphaland".into(),
        start: Some(start),
        ai: false,
        values: Default::default(),
    };
    let players = [player("One", 0), player("Two", 1), player("Three", 2)];
    let gs = setup::skirmish(&rules, &players, Settings::default(), 0, 7);
    let loaded =
        crate::mapview::load::Loaded::bare(map, rules, glasnost_ai::fixture::catalogue(), &gs)
            .expect("loads");
    let mut s = Session::bare(loaded, "map-rejoin".into(), Some(HouseId(0))).expect("a session");
    let n = s.play.world().houses.len();
    let colours = (0..n)
        .map(|i| {
            [
                40 + 60 * (i % 4) as u8,
                200 - 50 * (i % 4) as u8,
                30 + 40 * (i / 4) as u8,
            ]
        })
        .collect();
    s.radar
        .as_mut()
        .expect("a radar")
        .set_house_colours(colours);
    radar_on(&mut s, HouseId(0));
    s
}

/// The radar pictures of a game observed tick by tick and of the same game
/// put in place of a fresh one (a rejoin), after both have gone on for
/// `after` ticks. Trucks of houses 1 and 2 stand at one radar pixel (house
/// 1's created first when `first_leaves`, else house 2's), and in the
/// history the fresh game never saw the first created leaves it and comes
/// back. The third value says whether that history changed the pixel the
/// continuous game shows.
fn continuous_and_rejoined(first_leaves: bool, after: i32) -> (Vec<u8>, Vec<u8>, bool) {
    let mut a = rejoin_session();
    let mut b = rejoin_session();
    let mut placed = Vec::new();
    for s in [&mut a, &mut b] {
        let me = s.play.me();
        let mcv = s
            .play
            .world()
            .objects
            .values()
            .find(|o| o.owner == Some(me) && o.kind == Kind::Vehicle)
            .expect("a base unit")
            .id;
        let at = s.play.world().obj(mcv).unwrap().pos.cell();
        let (p, q) = shared_pixel(s, at);
        let order = if first_leaves { [1u8, 2] } else { [2, 1] };
        let w = &mut s.play.game.world;
        let ids: Vec<ObjectId> = [(order[0], p), (order[1], q)]
            .into_iter()
            .map(|(h, c)| glasnost_sim::testkit::spawn(w, Kind::Vehicle, "TRUCK", h, c, 0))
            .collect();
        placed.push((ids, p, CellXY::new(at.x - 6, at.y + 6)));
    }
    assert_eq!(placed[0], placed[1], "the same trucks in both games");
    assert_eq!(
        a.play.game.state_hash(),
        b.play.game.state_hash(),
        "the two games start alike"
    );
    let (ids, home, away) = placed[0].clone();
    // Orders are taken from the fifth tick on, as the simulation's tests open them.
    for _ in 0..5 {
        a.step();
    }
    let shared = pixel_of(&a, ids[0]);
    assert_eq!(shared, pixel_of(&a, ids[1]), "one pixel");
    let before = rgb_at(&a, shared);
    walk(&mut a, ids[0], away, 1);
    walk(&mut a, ids[0], home, 0);
    assert_eq!(shared, pixel_of(&a, ids[0]), "back at the pixel");
    assert_eq!(shared, pixel_of(&a, ids[1]), "the other stayed");
    let moved = before != rgb_at(&a, shared);
    let saved = a.play.game.save();
    let w = b.play.world();
    let game = glasnost_ai::game::Game::load(
        &saved,
        w.rules_arc(),
        w.catalogue.clone().expect("a catalogue"),
    )
    .expect("the game loads");
    b.replace_game(game);
    for _ in 0..after {
        a.step();
        b.step();
    }
    assert_eq!(
        a.play.game.state_hash(),
        b.play.game.state_hash(),
        "the same game in both"
    );
    let shown = |s: &Session| s.radar_rgba().expect("a radar picture");
    (shown(&a), shown(&b), moved)
}

// spec: S-0410 claim 8 (objects of other houses: the earliest arrival at a pixel shows); design: render (#482): a game put in place of a fresh one of the same setup shows, once its history is replayed, the radar a peer that saw every tick shows
#[test]
fn a_rejoined_game_shows_the_radar_of_a_continuous_one() {
    let mut changed = false;
    for first_leaves in [true, false] {
        let (continuous, rejoined, moved) = continuous_and_rejoined(first_leaves, 200);
        changed |= moved;
        let differ = continuous
            .chunks(4)
            .zip(rejoined.chunks(4))
            .filter(|(x, y)| x != y)
            .count();
        assert_eq!(
            differ, 0,
            "pixels that differ, house 1 first: {first_leaves}"
        );
    }
    assert!(
        changed,
        "in one of the two orders the history changes the shown colour"
    );
}
