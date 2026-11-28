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
    assert!((0..iw).contains(&p) && (0..ih).contains(&q), "inside the image");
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

// spec: S-0410 claim 10 and F5 (an own object hurt flashes: inverted in the ticks whose remaining countdown t has trunc((t − 1) / F) odd, with F the flash frame time and the countdown set to the combat flash time; the absent values 7 and 21 of Import mapping); objects of other houses do not flash; Q-3441 (design: render: the countdown starts at a reported hit that took health and loses one in every later tick)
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
        "TRUK",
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
        let t = combat - k;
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
