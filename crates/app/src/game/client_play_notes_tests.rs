//! The M8 A4 round 5 play notes through the windowless client on synthetic
//! data (invented rules and map, `glasnost_ai::fixture`): the radar's view
//! outline, the superweapon countdowns, the superweapon aiming cursor, the
//! type-select key and the control groups, the icon tooltips and the
//! placement range. The specs cited are the ones each fix implements; the
//! rest is our own design, named so where it is tested.

use std::sync::Arc;

use super::access_tests::{
    client, key, own, session, session_mut, start_by_keyboard, start_by_keyboard_with,
};
use super::*;
use glasnost_ai::fixture;
use glasnost_map::CellXY;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::world::ObjectId;
use glasnost_ui::hud;

/// The fixture's rules with its superweapon showing a countdown.
fn countdown_rules() -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    for t in r.sim.superweapons.values_mut() {
        t.show_timer = Some(true);
    }
    Arc::new(SimRules::new(&r, "synthetic-skirmish"))
}

/// The radar outline moves with the view, and its middle names a cell
/// close to the one under the battlefield's centre (note 22).
#[test]
fn the_radar_outline_follows_the_view() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let s = session_mut(&mut c);
    let first = s.radar_view_box().expect("a radar map");
    let (l, t, r, b) = first.edges;
    assert!(l < r && t < b, "{first:?}");
    let check = |s: &mut Session| {
        let bx = s.radar_view_box().unwrap();
        let (l, t, r, b) = bx.edges;
        let mid = (
            (l + r).div_euclid(2) - bx.image.x,
            (t + b).div_euclid(2) - bx.image.y,
        );
        let radar = s.radar.as_ref().unwrap();
        let named = radar.cell_at(s.play.world(), mid.0 + bx.image.x, mid.1 + bx.image.y);
        let under = s.under(s.map_rect().centre()).0;
        let n = named.expect("the outline's middle is on the radar image");
        // design: the outline reads height level 0; the synthetic map is
        // flat, so the middle is within a cell or two of the view's
        assert!(
            (n.x - under.x).abs() <= 2 && (n.y - under.y).abs() <= 2,
            "{n:?} against {under:?}"
        );
        bx
    };
    // spec: S-0410 claim 11 (the outline marks the battlefield view's part of the map)
    let at_start = check(s);
    let centre = s.centre();
    s.set_centre((centre.0 + 400, centre.1 + 200));
    let moved = check(s);
    assert_ne!(s.centre(), centre, "the view moved");
    assert_ne!(
        at_start.edges, moved.edges,
        "the outline moves with the view"
    );
}

/// Every granted superweapon with the countdown flag shows a row with its
/// house's colour and the time left (note 25).
#[test]
fn granted_countdowns_show_on_the_battlefield() {
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, countdown_rules());
    let s = session_mut(&mut c);
    // The type has a label and no string table is read, so its name stands
    // in for the display name (S-0004 claim 17, as the name tip has it).
    s.loaded.import = superweapon_import("[MEGATON]\nUIName=Name:Strike\n");
    assert!(s.countdown_rows().is_empty(), "nothing granted yet");
    let local = s.play.me();
    glasnost_sim::superweapons::charge::permanent_grant(&mut s.play.game.world, local, 0);
    let rows = s.countdown_rows();
    // spec: S-0512 claim 18 (each granted record with the countdown flag has a row, the name in its house's colour)
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].name, "MEGATON");
    assert_eq!(rows[0].colour, s.house_colours[usize::from(local.0)]);
    let time = hud::countdown_time(rows[0].seconds);
    let (list, _) = c.frame();
    assert!(list.texts().contains(&"MEGATON "), "{:?}", list.texts());
    assert!(rows[0].seconds > 0, "{rows:?}");
    assert!(list.texts().contains(&time.as_str()));
}

/// An import of an invented rules text: the fixture's superweapon `MEGATON`
/// registered, with the sections `sections`.
fn superweapon_import(sections: &str) -> glasnost_convert::Import {
    let base = glasnost_convert::inputs::InputFile {
        name: "rules.ini".into(),
        origin: "test".into(),
        bytes: format!("[SuperWeaponTypes]\n0=MEGATON\n{sections}").into_bytes(),
    };
    glasnost_convert::convert(
        &glasnost_convert::inputs::Inputs {
            base: Some(base),
            ..Default::default()
        },
        &glasnost_convert::ImportOptions::default(),
    )
}

/// spec: S-0512 claim 18 and Import mapping (a countdown row shows the
/// superweapon's display name: its UIName label resolved through the
/// string table) and S-0004 claim 17 (the label's text as the table holds
/// it; a type that never had a label has an empty display name). The label
/// and its text are invented, the text not ASCII.
#[test]
fn countdown_rows_show_the_display_name() {
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, countdown_rules());
    let text = "Sonnenstrahl \u{e4}\u{f6} \u{2622}";
    let s = session_mut(&mut c);
    s.loaded.import = superweapon_import("[MEGATON]\nUIName=Name:Strike\n");
    s.strings = Some(crate::game::strings::StringTable::new(vec![(
        b"Name:Strike".to_vec(),
        text.encode_utf16().collect(),
    )]));
    let local = s.play.me();
    glasnost_sim::superweapons::charge::permanent_grant(&mut s.play.game.world, local, 0);
    let rows = s.countdown_rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].name, text);
    let (list, _) = c.frame();
    let shown = format!("{text} ");
    assert!(list.texts().contains(&shown.as_str()), "{:?}", list.texts());
    // A type with no label: an empty name, the table read or not.
    let s = session_mut(&mut c);
    s.loaded.import = superweapon_import("[MEGATON]\n");
    assert_eq!(s.countdown_rows()[0].name, "");
    s.strings = None;
    assert_eq!(s.countdown_rows()[0].name, "");
}

/// A started game past its opening order block (S-0201 claim 14) with the
/// local house's radar on and drawn (S-0410 claim 1, set here rather than
/// built), and the screen pixel of radar map pixel (x, y) at scale 100.
#[allow(clippy::type_complexity)]
fn radar_game() -> (Client, impl Fn(i32, i32) -> Point, (i32, i32, i32, i32)) {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    let s = session_mut(&mut c);
    let local = usize::from(s.play.me().0);
    s.play.game.world.houses[local].econ.radar.available = true;
    let _ = c.frame();
    let s = session(&c);
    assert!(
        s.hud_targets().rect_of(&hud::HudHit::Radar).is_some(),
        "the radar is offered"
    );
    let image = s.radar.as_ref().expect("a radar map").image_rect();
    let l = s.layout();
    (
        c,
        move |x, y| Point::new(l.radar.x + x, l.radar.y + y),
        image,
    )
}

/// Whether the battlefield view is centred on the cell radar map pixel
/// (x, y) names, as a radar click centres it.
fn centred_on(s: &mut Session, x: i32, y: i32) -> bool {
    let cell = s
        .radar
        .as_ref()
        .unwrap()
        .cell_at(s.play.world(), x, y)
        .expect("on the radar image");
    let now = s.centre();
    let (wx, wy) = glasnost_render::projection::cell_centre(cell.x, cell.y);
    s.set_centre(glasnost_render::projection::project_lifted(wx, wy, 0));
    s.centre() == now
}

/// The local house's superweapon fire orders so far, from the replay.
fn fire_orders(c: &Client) -> usize {
    let s = session(c);
    s.play
        .game
        .replay()
        .orders
        .iter()
        .filter(|(_, h, o)| {
            *h == s.play.me() && matches!(o, glasnost_sim::orders::Order::FireSuperweapon { .. })
        })
        .count()
}

/// design: #438 (S-0410 claim 11 leaves radar camera input to the
/// interface): a left press inside the radar image centres the view on its
/// cell at once, each pointer move while it is held centres it on the cell
/// under the pointer, held to the image's edge when the pointer leaves the
/// image, and the release ends the drag with no click of its own.
#[test]
fn a_radar_drag_pans_the_view() {
    let (mut c, at, (ix, iy, iw, ih)) = radar_game();
    let orders = session(&c).play.game.replay().orders.len();
    let (a, b) = ((ix + iw / 4, iy + ih / 4), (ix + 3 * iw / 4, iy + ih / 2));
    c.pointer_down(Button::Left, at(a.0, a.1));
    assert!(
        centred_on(session_mut(&mut c), a.0, a.1),
        "the press centres"
    );
    let first = session(&c).centre();
    c.pointer_moved(at(b.0, b.1));
    assert!(
        centred_on(session_mut(&mut c), b.0, b.1),
        "each move centres"
    );
    assert_ne!(session(&c).centre(), first, "the view moved with the drag");
    // Past the image's left edge: held to that edge.
    let off = at(ix - 30, iy + ih / 2);
    c.pointer_moved(off);
    assert!(
        centred_on(session_mut(&mut c), ix, iy + ih / 2),
        "held to the edge"
    );
    let last = session(&c).centre();
    c.pointer_up(Button::Left, off, Modifiers::default());
    assert_eq!(session(&c).centre(), last, "the release gives no click");
    assert_eq!(
        session(&c).play.game.replay().orders.len(),
        orders,
        "no order"
    );
    // A move with no button held does not pan.
    c.pointer_moved(at(a.0, a.1));
    assert_eq!(session(&c).centre(), last);
}

/// design: #438 (S-0410 claim 11; claim 12's superweapon offers): with a
/// radar-aimed superweapon armed, a press and a drag on the radar neither
/// pan nor fire, and the release fires once at its cell, as a click does.
#[test]
fn a_radar_drag_with_an_aimed_superweapon_fires_once_at_the_release() {
    let (mut c, at, (ix, iy, iw, ih)) = radar_game();
    let s = session_mut(&mut c);
    s.play.selection.clear();
    s.play.tool = super::super::play::Tool::Superweapon {
        sw: 0,
        from_source: false,
    };
    assert_eq!(s.play.radar_aims(), Some(0));
    let centre = s.centre();
    let (a, b) = ((ix + iw / 4, iy + ih / 4), (ix + 3 * iw / 4, iy + ih / 2));
    c.pointer_down(Button::Left, at(a.0, a.1));
    c.pointer_moved(at(b.0, b.1));
    assert_eq!(session(&c).centre(), centre, "no pan");
    assert_eq!(fire_orders(&c), 0, "nothing fired before the release");
    c.pointer_up(Button::Left, at(b.0, b.1), Modifiers::default());
    assert_eq!(fire_orders(&c), 1, "the release fires once");
    assert_eq!(session(&c).centre(), centre, "no pan");
}

/// The fixture's rules with its superweapon's kind and aim action word.
fn aim_rules(kind: &str, action: &str) -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    let t = r.sim.superweapons.get_mut("MEGATON").unwrap();
    t.kind = Some(kind.into());
    t.action = Some(action.into());
    Arc::new(SimRules::new(&r, "synthetic-skirmish"))
}

/// A started game on `rules`, its superweapon armed with nothing selected,
/// and the battlefield's centre pixel.
fn armed(rules: Arc<SimRules>) -> (Client, Point) {
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, rules);
    let s = session_mut(&mut c);
    // spec: S-0201 claim 14 (the cursor is hidden during the opening order block).
    for _ in 0..5 {
        s.step();
    }
    s.play.selection.clear();
    s.play.tool = super::super::play::Tool::Superweapon {
        sw: 0,
        from_source: false,
    };
    let p = s.map_rect().centre();
    (c, p)
}

/// The battlefield cursor offers the armed superweapon's table CS image
/// with no selection, the units' action with one, and the refusal image
/// for a force shield away from an own building (note 27).
#[test]
fn an_armed_superweapon_offers_its_aim_image() {
    use super::super::cursor::{Aim, Offer};
    let (mut c, p) = armed(aim_rules("MultiMissile", "Nuke"));
    let s = session_mut(&mut c);
    // spec: S-0214 claim 31 and table CS (the image by aim action: nuclear strike)
    assert_eq!(s.offer(p).map(|o| o.0), Some(Offer::Aim(Aim::Nuke)));
    // spec: S-0513 claim 1 (while units are selected, the cursor offers their actions)
    let local = s.play.me();
    s.play.selection = s
        .play
        .world()
        .objects
        .values()
        .filter(|o| o.owner == Some(local) && o.on_map)
        .map(|o| o.id)
        .take(1)
        .collect();
    assert!(!s.play.selection.is_empty());
    assert!(matches!(s.offer(p), Some((Offer::Action { .. }, _))));
    // An aim action outside table CS keeps the system pointer.
    let (mut c, p) = armed(aim_rules("MultiMissile", "Attack"));
    assert_eq!(session_mut(&mut c).offer(p), None);
    // spec: S-0513 claim 1 and S-0214 table CS (a force shield away from an own or allied building shows no-force-shield)
    let (mut c, p) = armed(aim_rules("ForceShield", "ForceShield"));
    let s = session_mut(&mut c);
    let (cell, object) = s.under(p);
    let on = s.play.target(object, cell);
    let want = if s.play.sw_offered(0, on) {
        Aim::ForceShield
    } else {
        Aim::NoForceShield
    };
    assert_eq!(s.offer(p).map(|o| o.0), Some(Offer::Aim(want)));
}

/// The field's targeting outlines, excluding the cursor sprite and any
/// other interface lines. Every segment must stay in the battlefield.
fn ring_ends(s: &mut Session) -> Vec<(i32, i32)> {
    use crate::game::session::SUPERWEAPON_INK;
    use glasnost_ui::draw::Prim;
    let map = s.map_rect();
    let ends: Vec<_> = s
        .draw(DrawList::new())
        .prims
        .into_iter()
        .filter_map(|prim| match prim {
            Prim::Line {
                from,
                to,
                rgba: SUPERWEAPON_INK,
            } => Some([from, to]),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(ends.iter().all(|&(x, y)| map.contains(Point::new(x, y))));
    ends
}

/// Horizontal radii at a flat cell's projected centre (S-0101 F1).
fn ring_radii(s: &mut Session, cell: CellXY) -> Vec<i32> {
    let (x, y) = glasnost_render::projection::cell_top(cell.x, cell.y);
    let origin = s.view().origin;
    let m = s.map_rect();
    let centre = (m.x + x - origin.0, m.y + y + 15 - origin.1);
    let mut radii: Vec<_> = ring_ends(s)
        .into_iter()
        .filter(|&(x, y)| y == centre.1 && x > centre.0)
        .map(|(x, _)| x - centre.0)
        .collect();
    radii.sort_unstable();
    radii.dedup();
    radii
}

// spec: S-0513 claim 1 and Import mapping (Range, LineMultiplier),
// S-0512 claims 16 and 25, S-0101 F1. The circles follow the armed
// weapon even on a synthetic install with no cursor images.
#[test]
fn superweapon_cursor_rings_follow_the_armed_weapon() {
    use glasnost_sim::orders::Order;
    for (kind, action) in [
        ("PsychicDominator", "PsychicDominator"),
        ("MultiMissile", "Nuke"),
    ] {
        let mut c = client((800, 600), 100);
        start_by_keyboard_with(&mut c, aim_rules(kind, action));
        let mcv = own(&c, Kind::Vehicle)[0];
        let s = session_mut(&mut c);
        s.loaded.import = superweapon_import("[MEGATON]\nRange=2.5\nLineMultiplier=2\n");
        for _ in 0..5 {
            s.step();
        }
        let local = s.play.me();
        glasnost_sim::superweapons::charge::one_time_grant(&mut s.play.game.world, local, 0);
        let map = s.map_rect();
        let p = map.centre();
        s.pointer_moved(p);
        s.play.tab_click(hud::SW_TAB);
        assert!(ring_ends(s).is_empty());
        s.play.cameo_click(0, Button::Left, false);
        assert!(s.tool_aims());
        let hash = s.play.game.state_hash();
        let first = s.under(p).0;
        // A half cell projects to 15√2 pixels along the major axis.
        let radii = [21, 42, 63, 84, 106];
        assert_eq!(ring_radii(s, first), radii, "{kind}");
        let other = Point::new(p.x + 117, p.y + 51);
        s.pointer_moved(other);
        let (cell, object) = s.under(other);
        assert_ne!(cell, first);
        assert_eq!(ring_radii(s, cell), radii);
        s.play.selection.push(mcv);
        assert!(ring_ends(s).is_empty());
        s.play.selection.clear();
        s.pointer_moved(Point::new(map.x + 4, p.y));
        assert!(!ring_ends(s).is_empty(), "clipped at the map edge");
        s.pointer_moved(Point::new(map.right() + 4, p.y));
        assert!(ring_ends(s).is_empty(), "over the sidebar");
        s.pointer_moved(other);
        assert_eq!(s.play.game.state_hash(), hash);
        s.play
            .click_map(Button::Right, object, cell, Modifiers::default());
        assert!(ring_ends(s).is_empty());
        assert!(s.play.game.replay().orders.is_empty());
        s.play.cameo_click(0, Button::Left, false);
        assert_eq!(ring_radii(s, cell), radii);
        s.play
            .click_map(Button::Left, object, cell, Modifiers::default());
        assert!(ring_ends(s).is_empty());
        assert_eq!(
            s.play.game.replay().orders.last().unwrap().2,
            Order::FireSuperweapon { sw: 0, cell }
        );
    }
}

// spec: S-0513 Import mapping, S-0003 claims 6 to 8. Replacing the
// layered import also replaces the cached presentation fields.
#[test]
fn superweapon_cursor_rings_use_the_range_and_default_to_one_outline() {
    let (mut c, p) = armed(aim_rules("LightningStorm", "LightningStorm"));
    let s = session_mut(&mut c);
    s.pointer_moved(p);
    let at = s.under(p).0;
    for (fields, radii) in [
        ("Range=1.5", vec![63]),
        ("Range=150%\nLineMultiplier=-2", vec![63]),
        ("Range=1.5\nLineMultiplier=1", vec![42, 63]),
        ("Range=0", vec![]),
        ("Range=-1", vec![]),
        ("LineMultiplier=3", vec![]),
    ] {
        s.loaded.import = superweapon_import(&format!("[MEGATON]\n{fields}\n"));
        assert_eq!(ring_radii(s, at), radii, "{fields}");
    }
}

// spec: S-0513 claim 1. A refused force shield keeps its refusal cursor
// without an area preview.
#[test]
fn superweapon_cursor_rings_require_an_offered_target() {
    let (mut c, p) = armed(aim_rules("ForceShield", "ForceShield"));
    let s = session_mut(&mut c);
    s.loaded.import = superweapon_import("[MEGATON]\nRange=1\n");
    s.pointer_moved(p);
    let (cell, obj) = s.under(p);
    assert!(!s.play.sw_offered(0, s.play.target(obj, cell)));
    assert!(ring_ends(s).is_empty());
    let me = s.play.me();
    let at = s.under(p).0;
    let yard =
        glasnost_sim::testkit::spawn(&mut s.play.game.world, Kind::Building, "YARD", me.0, at, 0);
    let pos = s.play.world().obj(yard).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, pos, 6);
    let (x, y) = glasnost_render::projection::project_lifted(pos.x, pos.y, pos.z);
    let v = s.view().origin;
    let m = s.map_rect();
    let p = Point::new(m.x + x - v.0, m.y + y - v.1);
    s.pointer_moved(p);
    let (cell, obj) = s.under(p);
    assert_eq!(obj, Some(yard));
    assert_eq!(ring_radii(s, cell), [42]);
    // The touch and keyboard aim cell must find the same building for
    // the preview and the fire order, even after the pointer has left.
    s.set_touch_ui(true);
    assert!(s.touch_aim_tap(p));
    s.pointer_left();
    assert_eq!(s.aim_cell(), Some(cell));
    assert_eq!(ring_radii(s, cell), [42]);
    s.sidebar_key(SideKey::Place);
    assert!(ring_ends(s).is_empty());
    assert_eq!(
        s.play.game.replay().orders.last().unwrap().2,
        glasnost_sim::orders::Order::FireSuperweapon { sw: 0, cell }
    );
}

/// Two GUNNER of the local house beside its base unit and one far off the
/// screen, then a tick and a frame.
pub(super) fn three_gunrs(c: &mut Client) -> [ObjectId; 3] {
    let base = *own(c, Kind::Vehicle).first().expect("a base unit");
    let s = session_mut(c);
    let local = s.play.me();
    let w = &mut s.play.game.world;
    let at = w.obj(base).unwrap().pos.cell();
    let far = if at.x < fixture::SIZE { 30 } else { -30 };
    let t = w
        .rules()
        .index_of(Kind::Vehicle, "GUNNER")
        .expect("fixture type");
    let ids = [(2, 3), (3, 3), (far, 0)].map(|(dx, dy)| {
        let id = glasnost_sim::objects::create(w, Kind::Vehicle, t, Some(local));
        let cell = CellXY::new(at.x + dx, at.y + dy);
        let z = w.surface_at(256 * cell.x + 128, 256 * cell.y + 128);
        glasnost_sim::objects::place(w, id, glasnost_sim::world::Pos::centre(cell, z), 0);
        id
    });
    session_mut(c).step();
    let _ = c.frame();
    ids
}

fn sorted(mut v: Vec<ObjectId>) -> Vec<ObjectId> {
    v.sort();
    v
}

/// A tap of the type-select key is a release at most 500 ms after the
/// press; a key repeat does not restart the press (S-0214 claim 32). The
/// bare session imports no art, so it draws no mobile object and its screen
/// holds no candidate: the tap's reach becomes the map at once and it adds
/// the type wherever it is.
#[test]
fn the_type_select_key_taps_on_a_release_within_500_ms() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let [a, b, far] = three_gunrs(&mut c);
    session_mut(&mut c).play.selection = vec![a];
    let hold = |c: &mut Client, down: i64, up: i64| {
        session_mut(c).clock_ms = down;
        c.key(Key::Char('t'), true);
        session_mut(c).clock_ms = up;
        c.key(Key::Char('t'), false);
        sorted(session(c).play.selection.clone())
    };
    // spec: S-0214 claim 32 and Constants (a release 501 ms after the press is no tap and does nothing)
    assert_eq!(hold(&mut c, 1000, 1501), vec![a]);
    // spec: S-0214 claim 32 (the key's automatic repeat while held does not restart the press time)
    session_mut(&mut c).clock_ms = 3000;
    c.key(Key::Char('t'), true);
    session_mut(&mut c).clock_ms = 3400;
    c.key(Key::Char('t'), true);
    session_mut(&mut c).clock_ms = 3600;
    c.key(Key::Char('t'), false);
    assert_eq!(sorted(session(&c).play.selection.clone()), vec![a]);
    // spec: S-0214 claim 32 and Constants (500 ms, inclusive, is a tap; with no screen candidate the reach becomes map)
    let wide = hold(&mut c, 5000, 5500);
    assert!([a, b, far].iter().all(|id| wide.contains(id)), "{wide:?}");
    assert_eq!(
        session(&c).type_select_reach(),
        crate::game::play::Reach::Map
    );
    // Every own GUNNER, the fixture's own ones too, and nothing else.
    let w = session(&c).play.world();
    let ty = w.obj(a).unwrap().type_index;
    let gunrs: Vec<ObjectId> = own(&c, Kind::Vehicle)
        .into_iter()
        .filter(|&id| w.obj(id).unwrap().type_index == ty)
        .collect();
    assert_eq!(wide, sorted(gunrs));
    assert!(!session(&c).type_select_held(), "released");
    // spec: S-0214 claim 32 (a clearing since the last tap sets the reach to screen before the next one)
    session_mut(&mut c).play.clear_selection();
    session_mut(&mut c).paused = true;
    hold(&mut c, 7000, 7100);
    assert_eq!(
        session(&c).type_select_reach(),
        crate::game::play::Reach::Map,
        "paused: no tap"
    );
    session_mut(&mut c).paused = false;
}

/// The type-select key is held from its press to its release, and losing
/// the window's focus lets go of it, since its release may not come back;
/// a key that is not the binding does not hold it (note 31).
#[test]
fn the_type_select_key_is_held_until_released_or_the_focus_goes() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    // spec: S-0214 Terms (the type-select role's key is the player's binding; ours defaults to T)
    c.key(Key::Char('t'), true);
    assert!(session(&c).type_select_held());
    c.key(Key::Char('y'), false);
    assert!(session(&c).type_select_held(), "another key's release");
    c.key(Key::Char('t'), false);
    assert!(!session(&c).type_select_held());
    c.key(Key::Char('t'), true);
    c.focus(false);
    assert!(!session(&c).type_select_held());
    c.focus(true);
    // Rebound to K, T is no longer the role's key.
    let k = Action::TypeSelect;
    c.settings.bindings.rebind(k, 'k').expect("K is free");
    c.key(Key::Char('t'), true);
    assert!(!session(&c).type_select_held());
    c.key(Key::Char('t'), false);
    c.key(Key::Char('k'), true);
    assert!(session(&c).type_select_held());
    c.key(Key::Char('k'), false);
    assert!(!session(&c).type_select_held());
}

fn with(c: &mut Client, mods: Modifiers, d: char) {
    c.modifiers(mods);
    key(c, Key::Char(d));
    c.modifiers(Modifiers::default());
}

const CTRL: Modifiers = Modifiers {
    force_fire: true,
    force_move: false,
    force_select: false,
    attack_move_mode: false,
};
const SHIFT: Modifiers = Modifiers {
    force_fire: false,
    force_move: false,
    force_select: true,
    attack_move_mode: false,
};
const ALT: Modifiers = Modifiers {
    force_fire: false,
    force_move: true,
    force_select: false,
    attack_move_mode: false,
};

/// The control-group keys (S-0213 claim 22, S-0214 claim 33): Ctrl+digit
/// makes a group, Shift+digit adds the group to the selection, Alt+digit
/// centres on it, and the digit selects it; a second press less than 800 ms
/// after the last select that was not a repeat centres the view.
#[test]
fn control_group_keys_make_add_select_and_centre() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let [a, b, far] = three_gunrs(&mut c);
    session_mut(&mut c).play.selection = vec![a, b];
    with(&mut c, CTRL, '3');
    assert_eq!(session(&c).play.group(3), vec![a, b]);
    // spec: S-0213 claim 22 and S-0214 claim 33 (Shift with the digit adds the group to the selection)
    session_mut(&mut c).play.selection = vec![far];
    with(&mut c, SHIFT, '3');
    assert_eq!(
        sorted(session(&c).play.selection.clone()),
        sorted(vec![a, b, far])
    );
    assert_eq!(session(&c).play.group(3), vec![a, b], "the group stays");
    // The digit alone selects the group, the view stays.
    session_mut(&mut c).play.selection = vec![far];
    let away = (session(&c).centre().0 + 300, session(&c).centre().1);
    session_mut(&mut c).set_centre(away);
    let start = session(&c).centre();
    session_mut(&mut c).clock_ms = 5000;
    with(&mut c, Modifiers::default(), '3');
    assert_eq!(sorted(session(&c).play.selection.clone()), vec![a, b]);
    assert_eq!(session(&c).centre(), start, "one press only selects");
    // spec: S-0214 claim 33 and Constants (a repeat less than 800 ms later centres the view)
    session_mut(&mut c).clock_ms = 5799;
    with(&mut c, Modifiers::default(), '3');
    let centred = session(&c).centre();
    assert_ne!(centred, start, "the repeat goes to it");
    // spec: S-0214 claim 33 (a repeat does not restart the 800 ms: 801 ms after the select is a new select, which does not move the view)
    session_mut(&mut c).set_centre(away);
    session_mut(&mut c).clock_ms = 5801;
    with(&mut c, Modifiers::default(), '3');
    assert_eq!(session(&c).centre(), start, "no repeat");
    // spec: S-0214 Constants (800 ms exactly is no repeat)
    session_mut(&mut c).clock_ms = 6601;
    with(&mut c, Modifiers::default(), '3');
    assert_eq!(session(&c).centre(), start, "800 ms is too late");
    // spec: S-0214 claim 33 (a repeat needs the selection's own objects to be exactly the members)
    session_mut(&mut c).play.selection = vec![a];
    session_mut(&mut c).clock_ms = 6700;
    with(&mut c, Modifiers::default(), '3');
    assert_eq!(session(&c).centre(), start, "a select, not a repeat");
    assert_eq!(sorted(session(&c).play.selection.clone()), vec![a, b]);
    // spec: S-0213 claim 22 and S-0214 claim 33 (Alt with the digit: the selection becomes the group's and the view is centred on it)
    session_mut(&mut c).play.selection = vec![far];
    with(&mut c, ALT, '3');
    assert_eq!(sorted(session(&c).play.selection.clone()), vec![a, b]);
    assert_eq!(session(&c).centre(), centred, "centred as by the repeat");
    // spec: S-0214 claim 33 (selecting a group with no member leaves the selection empty)
    session_mut(&mut c).clock_ms = 9000;
    with(&mut c, Modifiers::default(), '4');
    assert!(session(&c).play.selection.is_empty());
    // spec: S-0214 claim 33 (while the options menu is open the group keys do nothing)
    session_mut(&mut c).play.selection = vec![far];
    session_mut(&mut c).paused = true;
    session_mut(&mut c).group_key(3, crate::game::session::GroupCommand::Select);
    assert_eq!(session(&c).play.selection, vec![far]);
    session_mut(&mut c).paused = false;
}

/// Route mode through the client (S-0213 claims 16, 16a and table T2):
/// the bound key held, a battlefield click gives the selection's
/// behaviour order as a route point; T2's commands are refused with their
/// message and no order; the key's release, or the focus going, sends one
/// commit.
#[test]
fn route_mode_adds_points_and_commits_on_release() {
    use glasnost_sim::orders::Order;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let [a, _, _] = three_gunrs(&mut c);
    // Past the opening order block (S-0201 claim 14).
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    let orders = |c: &Client| -> Vec<Order> {
        let s = session(c);
        s.play
            .game
            .replay()
            .orders
            .iter()
            .filter(|(_, h, _)| *h == s.play.me())
            .map(|(_, _, o)| o.clone())
            .collect()
    };
    let before = orders(&c).len();
    assert_eq!(c.settings.bindings.key(Action::RouteMode), 'z');
    session_mut(&mut c).play.selection = vec![a];
    c.key(Key::Char('z'), true);
    assert!(session(&c).route_held());
    // spec: S-0213 table T2 (guard in route mode: no order, refused with its message and the refusal sound; the bare session loads no font, so the message line is not kept)
    session_mut(&mut c).play.cues.clear();
    c.key(Key::Char('g'), true);
    c.key(Key::Char('g'), false);
    assert_eq!(
        session(&c).play.cues,
        vec![glasnost_audio::events::UiCue::StripEnd]
    );
    assert_eq!(orders(&c).len(), before, "no order");
    // spec: S-0213 claim 16a (a click gives the behaviour order as a route point)
    let at = session(&c).map_rect().centre();
    super::access_tests::click_at(&mut c, at);
    let new = orders(&c)[before..].to_vec();
    assert!(
        matches!(new.as_slice(), [Order::RoutePoint { actor, .. }] if *actor == a),
        "{new:?}"
    );
    // spec: S-0213 claim 16a (the release sends one commit)
    c.key(Key::Char('z'), false);
    assert!(!session(&c).route_held());
    assert!(matches!(orders(&c).last(), Some(Order::RouteCommit)));
    let n = orders(&c).len();
    c.key(Key::Char('z'), false);
    assert_eq!(orders(&c).len(), n, "a second release sends nothing");
    // design: the focus going lets go of the key, which commits
    c.key(Key::Char('z'), true);
    c.focus(false);
    c.focus(true);
    assert!(!session(&c).route_held());
    assert_eq!(orders(&c).len(), n + 1);
    assert!(matches!(orders(&c).last(), Some(Order::RouteCommit)));
}

/// #481: the route-mode key going down hides an active strike line, and going up shows it again,
/// in the frame drawn next, with no tick between.
/// spec: S-0519 claim 27 (a strike line in every drawn frame except while the local player is in
/// route mode, S-0213 claim 16)
#[test]
fn the_route_key_hides_and_shows_the_strike_line_at_once() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let [a, _, _] = three_gunrs(&mut c);
    let s = session_mut(&mut c);
    let local = s.play.me();
    let w = &mut s.play.game.world;
    let t = w
        .rules()
        .index_of(Kind::Building, "POWERPLANT")
        .expect("fixture type");
    let hut = glasnost_sim::objects::create(w, Kind::Building, t, Some(local));
    let at = w.obj(a).unwrap().pos.cell();
    let cell = CellXY::new(at.x - 4, at.y - 4);
    let z = w.surface_at(256 * cell.x + 128, 256 * cell.y + 128);
    glasnost_sim::objects::place(w, hut, glasnost_sim::world::Pos::centre(cell, z), 0);
    // A strike under way at the building (S-0519 claim 17), watching the designator's own target.
    let o = w.obj(a).unwrap();
    let (watched, watched_epoch) = (o.target, o.combat.target_epoch);
    w.strike.strikes.insert(
        a,
        glasnost_sim::strike::Strike {
            target: Some(hut),
            watched,
            watched_epoch,
            ..Default::default()
        },
    );
    // The tick's drawn frame takes the line (its draws are taken once per tick, S-0316 claim 5).
    s.step();
    s.draw_owed_frame();
    assert!(
        s.play.world().strike.strikes.contains_key(&a),
        "set-up: the strike holds"
    );
    let shown = s.scene().spots.len();
    assert!(shown > 0, "the strike line is drawn");
    let tick = s.play.world().tick;
    s.route_key(true);
    assert!(s.route_held());
    assert!(
        s.scene().spots.len() < shown,
        "route mode entered: the line is gone from the next frame"
    );
    s.route_key(false);
    assert_eq!(s.play.world().tick, tick, "no tick between");
    assert_eq!(
        s.scene().spots.len(),
        shown,
        "route mode left: the line is back in the next frame"
    );
}

/// Route-mode refusals share one cue per tick (S-0213 claim 16, S-0701
/// claim 24): a second refusal before the next tick completes adds no cue;
/// after a completed tick a new one does.
#[test]
fn route_mode_refusals_share_one_cue_per_tick() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let [a, _, _] = three_gunrs(&mut c);
    while glasnost_sim::orders::blocked(session(&c).play.world()) {
        session_mut(&mut c).step();
    }
    session_mut(&mut c).play.selection = vec![a];
    c.key(Key::Char('z'), true);
    session_mut(&mut c).play.cues.clear();
    let refuse = |c: &mut Client| {
        c.key(Key::Char('g'), true);
        c.key(Key::Char('g'), false);
    };
    // spec: S-0701 claim 24 (refusal notices before the next tick completes share one cue)
    refuse(&mut c);
    refuse(&mut c);
    assert_eq!(
        session(&c).play.cues,
        vec![glasnost_audio::events::UiCue::StripEnd]
    );
    // spec: S-0701 claim 24 (a completed tick permits a new one)
    session_mut(&mut c).step();
    session_mut(&mut c).play.cues.clear();
    refuse(&mut c);
    assert_eq!(
        session(&c).play.cues,
        vec![glasnost_audio::events::UiCue::StripEnd]
    );
}

/// The web stand-in for Ctrl+digit (M8 A4 round 5 seams, our design):
/// with the fallback on, the held make-group key (N by default, rebindable)
/// and a digit make that group; its release, or the focus going, ends it.
/// With the fallback off (the native build) the key does nothing and a
/// digit only selects; Ctrl+digit makes the group either way.
#[test]
fn the_make_group_key_stands_in_for_ctrl_on_the_web() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let [a, b, far] = three_gunrs(&mut c);
    assert_eq!(c.settings.bindings.key(Action::MakeGroup), 'n');
    // Off, as natively: N held and 5 make no group.
    c.group_fallback = false;
    session_mut(&mut c).play.selection = vec![a, b];
    c.key(Key::Char('n'), true);
    key(&mut c, Key::Char('5'));
    c.key(Key::Char('n'), false);
    assert!(session(&c).play.group(5).is_empty());
    // On: N held and 5 make group 5 of the selection.
    c.group_fallback = true;
    session_mut(&mut c).play.selection = vec![a, b];
    c.key(Key::Char('n'), true);
    key(&mut c, Key::Char('5'));
    assert_eq!(session(&c).play.group(5), vec![a, b]);
    // Released, 5 selects the group again.
    c.key(Key::Char('n'), false);
    session_mut(&mut c).play.selection = vec![far];
    key(&mut c, Key::Char('5'));
    assert_eq!(
        sorted(session(&c).play.selection.clone()),
        sorted(vec![a, b])
    );
    // The focus going lets go of it.
    c.key(Key::Char('n'), true);
    c.focus(false);
    c.focus(true);
    session_mut(&mut c).play.selection = vec![far];
    key(&mut c, Key::Char('5'));
    assert_eq!(
        sorted(session(&c).play.selection.clone()),
        sorted(vec![a, b])
    );
    // Rebound to J, N no longer holds it.
    c.settings
        .bindings
        .rebind(Action::MakeGroup, 'j')
        .expect("J is free");
    session_mut(&mut c).play.selection = vec![far];
    c.key(Key::Char('n'), true);
    key(&mut c, Key::Char('6'));
    c.key(Key::Char('n'), false);
    assert!(session(&c).play.group(6).is_empty());
    session_mut(&mut c).play.selection = vec![far];
    c.key(Key::Char('j'), true);
    key(&mut c, Key::Char('6'));
    c.key(Key::Char('j'), false);
    assert_eq!(session(&c).play.group(6), vec![far]);
}

/// The fixture's rules with `quirks.delete_selects_after_release` set.
fn route_rules(delete_selects: bool) -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    r.globals.quirks.delete_selects_after_release = delete_selects;
    Arc::new(SimRules::new(&r, "synthetic-skirmish"))
}

/// A started client past the opening order block with two GUNNER, the first
/// routed through three cells beside it (point adds applied in one tick).
pub(super) fn routed(c: &mut Client) -> ([ObjectId; 3], [u32; 3]) {
    use glasnost_sim::orders::Order;
    let ids = three_gunrs(c);
    while glasnost_sim::orders::blocked(session(c).play.world()) {
        session_mut(c).step();
    }
    let at = session(c).play.world().obj(ids[0]).unwrap().pos.cell();
    let cells = [(0, -3), (3, -3), (3, 0)].map(|(dx, dy)| CellXY::new(at.x + dx, at.y + dy));
    let adds = cells
        .iter()
        .map(|&cell| Order::RoutePoint {
            actor: ids[0],
            behaviour: glasnost_sim::rules::Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(glasnost_sim::world::Target::Cell(cell)),
            // spec: S-0213 claim 16b (revision 84: a move's place is the clicked cell's)
            place: Some(glasnost_sim::world::Target::Cell(cell)),
        })
        .collect();
    session_mut(c).play.issue(adds);
    session_mut(c).step();
    let pts: Vec<u32> = session(c)
        .play
        .world()
        .routes
        .points
        .keys()
        .copied()
        .collect();
    assert_eq!(pts.len(), 3);
    (ids, [pts[0], pts[1], pts[2]])
}

fn offset(p: Point, dx: i32, dy: i32) -> Point {
    Point::new(p.x + dx, p.y + dy)
}

/// The local house's orders so far, from the replay.
fn route_orders(c: &Client) -> Vec<glasnost_sim::orders::Order> {
    let s = session(c);
    s.play
        .game
        .replay()
        .orders
        .iter()
        .filter(|(_, h, _)| *h == s.play.me())
        .map(|(_, _, o)| o.clone())
        .collect()
}

/// Route-mode presses on points through the client (S-0213 claims 16b,
/// 16e and 16h): with nothing selected a press inside a point's click
/// area selects it, one just outside does not; the delete key deletes it
/// and the next point becomes the selected one; any selection of an
/// object, and the key's release, clear the point selection; with a
/// selection a press on a point sends the press's joins.
#[test]
fn route_mode_presses_select_join_and_delete_points() {
    use glasnost_sim::orders::Order;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let ([a, b, _], [p1, p2, p3]) = routed(&mut c);
    session_mut(&mut c).play.selection = vec![b];
    session_mut(&mut c).group_key(5, crate::game::session::GroupCommand::Make);
    session_mut(&mut c).play.selection.clear();
    c.key(Key::Char('z'), true);
    let at2 = session(&c).route_point_screen(p2).expect("on screen");
    // spec: S-0213 claim 16b, Click areas (8 pixels right of the place's screen position is outside the click area)
    super::access_tests::click_at(&mut c, offset(at2, 8, 0));
    assert_eq!(session(&c).route_point(), None);
    // spec: S-0213 claim 16e (with nothing selected, a press in the click area selects the point)
    super::access_tests::click_at(&mut c, offset(at2, 7, 7));
    assert_eq!(session(&c).route_point(), Some(p2));
    // spec: S-0213 claim 16e, The delete key (the delete key sends a point-delete order; when it is applied the next point of the longest holder's route becomes the selected point)
    c.key(Key::Delete, true);
    c.key(Key::Delete, false);
    assert!(matches!(route_orders(&c).last(), Some(Order::RouteDelete { point }) if *point == p2));
    session_mut(&mut c).step();
    assert!(!session(&c).play.world().routes.points.contains_key(&p2));
    assert_eq!(session(&c).route_point(), Some(p3));
    // spec: S-0213 claim 16h (any selection of an object clears the point selection)
    let base = session(&c).route_point_screen(p1).unwrap();
    super::access_tests::click_at(&mut c, offset(base, -8, -8));
    assert_eq!(session(&c).route_point(), Some(p1));
    session_mut(&mut c).clock_ms += 5000;
    session_mut(&mut c).group_key(5, crate::game::session::GroupCommand::Select);
    assert_eq!(session(&c).play.selection, vec![b]);
    assert_eq!(session(&c).route_point(), None);
    // spec: S-0213 claim 16b, Who gets a press's orders (B, with no route record, presses P1's marker: a join named by the place)
    let n = route_orders(&c).len();
    let place = session(&c).play.world().routes.points[&p1].place;
    super::access_tests::click_at(&mut c, base);
    assert_eq!(
        route_orders(&c)[n..].to_vec(),
        vec![Order::RouteJoin {
            actor: b,
            point: p1,
            place
        }]
    );
    session_mut(&mut c).step();
    assert_eq!(
        session(&c).play.world().routes.routes[&b].steps.len(),
        2,
        "P1 and P3"
    );
    // spec: S-0213 claim 16e, The delete key (releasing the key clears the point selection)
    session_mut(&mut c).play.selection.clear();
    super::access_tests::click_at(&mut c, base);
    assert_eq!(session(&c).route_point(), Some(p1));
    c.key(Key::Char('z'), false);
    assert_eq!(session(&c).route_point(), None);
    let _ = a;
}

/// A point delete applied after the key's release (S-0213 claim 16e and
/// Edge cases, `quirks.delete_selects_after_release`): on, it selects the
/// next point, which the delete key then deletes with route mode off; off,
/// it selects none.
#[test]
fn a_point_delete_after_the_release_selects_the_next_point_both_ways() {
    use glasnost_sim::orders::Order;
    for selects in [true, false] {
        let mut c = client((800, 600), 100);
        start_by_keyboard_with(&mut c, route_rules(selects));
        let (_, [_, p2, p3]) = routed(&mut c);
        session_mut(&mut c).play.selection.clear();
        c.key(Key::Char('z'), true);
        let at2 = session(&c).route_point_screen(p2).unwrap();
        super::access_tests::click_at(&mut c, at2);
        assert_eq!(session(&c).route_point(), Some(p2));
        c.key(Key::Delete, true);
        c.key(Key::Delete, false);
        // The release comes before the tick that applies the delete.
        c.key(Key::Char('z'), false);
        assert_eq!(session(&c).route_point(), None);
        session_mut(&mut c).step();
        let want = selects.then_some(p3);
        assert_eq!(session(&c).route_point(), want, "selects {selects}");
        if selects {
            // spec: S-0213 claim 16e, The delete key (the delete key sends the order whenever a point is selected, whether or not the route-mode key is held)
            c.key(Key::Delete, true);
            c.key(Key::Delete, false);
            assert!(
                matches!(route_orders(&c).last(), Some(Order::RouteDelete { point }) if *point == p3)
            );
        }
    }
}

/// The kind test at a route-mode press (S-0213 claim 16d, *When the tests
/// are made*): with a building selected, a press on bare ground is refused
/// with its message and sound, the selection is kept and no order or band
/// box follows; a press inside a point's click area is not tested for
/// kind.
#[test]
fn route_mode_tests_kind_at_the_press() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let (_, [p1, _, _]) = routed(&mut c);
    let s = session_mut(&mut c);
    let local = s.play.me();
    let w = &mut s.play.game.world;
    let t = w
        .rules()
        .index_of(Kind::Building, "POWERPLANT")
        .expect("fixture type");
    let hut = glasnost_sim::objects::create(w, Kind::Building, t, Some(local));
    let cell = CellXY::new(4, 4);
    let z = w.surface_at(256 * cell.x + 128, 256 * cell.y + 128);
    glasnost_sim::objects::place(w, hut, glasnost_sim::world::Pos::centre(cell, z), 0);
    session_mut(&mut c).play.selection = vec![hut];
    c.key(Key::Char('z'), true);
    let n = route_orders(&c).len();
    session_mut(&mut c).play.cues.clear();
    let ground = offset(session(&c).route_point_screen(p1).unwrap(), 40, 40);
    super::access_tests::click_at(&mut c, ground);
    assert_eq!(
        session(&c).play.cues,
        vec![glasnost_audio::events::UiCue::StripEnd]
    );
    assert_eq!(session(&c).play.selection, vec![hut], "kept");
    assert_eq!(route_orders(&c).len(), n, "no order");
    // spec: S-0213 claim 16d (a press inside a click area is not tested for kind: the building joins the point)
    session_mut(&mut c).step();
    session_mut(&mut c).play.cues.clear();
    let at1 = session(&c).route_point_screen(p1).unwrap();
    super::access_tests::click_at(&mut c, at1);
    assert!(session(&c).play.cues.is_empty());
    assert!(matches!(
        route_orders(&c)[n..],
        [glasnost_sim::orders::Order::RouteJoin { actor, .. }] if actor == hut
    ));
}

/// Right clicks in route mode (S-0213 claim 16h): one whose release is
/// less than 4 pixels from its press on each axis, made with nothing
/// selected, clears the point selection; one of 4 pixels keeps it; route
/// mode stays on. The options menu and the defeat end route mode with the
/// commit (claim 16h, End of route mode).
#[test]
fn route_mode_right_clicks_and_its_end() {
    use glasnost_sim::orders::Order;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let (_, [p1, _, _]) = routed(&mut c);
    session_mut(&mut c).play.selection.clear();
    c.key(Key::Char('z'), true);
    let at1 = session(&c).route_point_screen(p1).unwrap();
    super::access_tests::click_at(&mut c, at1);
    assert_eq!(session(&c).route_point(), Some(p1));
    let ground = offset(at1, 40, 40);
    c.pointer_down(Button::Right, ground);
    c.pointer_up(Button::Right, offset(ground, 4, 0), Modifiers::default());
    assert_eq!(session(&c).route_point(), Some(p1), "4 pixels: kept");
    c.pointer_down(Button::Right, ground);
    c.pointer_up(Button::Right, offset(ground, 3, 3), Modifiers::default());
    assert_eq!(session(&c).route_point(), None, "3 pixels: cleared");
    assert!(
        session(&c).route_held(),
        "a right click never ends route mode"
    );
    // The options menu ends route mode with the commit.
    let n = route_orders(&c).len();
    assert!(session_mut(&mut c).open_options());
    assert!(!session(&c).route_held());
    assert_eq!(route_orders(&c).len(), n + 1);
    assert!(matches!(route_orders(&c).last(), Some(Order::RouteCommit)));
}

/// The local house's defeat ends route mode with the commit, and it
/// cannot be entered again (S-0213 claim 16h, End of route mode).
#[test]
fn route_mode_ends_at_the_defeat() {
    use glasnost_sim::orders::Order;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    routed(&mut c);
    c.key(Key::Char('z'), true);
    assert!(session(&c).route_held());
    session_mut(&mut c).play.surrender();
    for _ in 0..4 {
        session_mut(&mut c).step();
    }
    let local = session(&c).play.me();
    assert!(glasnost_sim::econ::victory::defeated(
        session(&c).play.world(),
        local
    ));
    assert!(!session(&c).route_held());
    assert!(matches!(route_orders(&c).last(), Some(Order::RouteCommit)));
    c.key(Key::Char('z'), false);
    c.key(Key::Char('z'), true);
    assert!(!session(&c).route_held(), "not entered again");
}

/// Selecting a route holder while the key is held also selects the other
/// holders of its route's last point, one round only (S-0213 claim 16h);
/// without the key it selects as usual. Scenario O8 part y (2).
#[test]
fn selecting_a_holder_in_route_mode_selects_its_last_points_holders() {
    use glasnost_sim::orders::Order;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let ([a, b, far], [_, p2, _]) = routed(&mut c);
    let place = session(&c).play.world().routes.points[&p2].place;
    // B joins P2: its route is P2 and P3, so it holds A's last point.
    session_mut(&mut c).play.issue(vec![Order::RouteJoin {
        actor: b,
        point: p2,
        place,
    }]);
    session_mut(&mut c).step();
    session_mut(&mut c).play.selection = vec![a];
    session_mut(&mut c).group_key(6, crate::game::session::GroupCommand::Make);
    session_mut(&mut c).play.selection = vec![far];
    session_mut(&mut c).group_key(6, crate::game::session::GroupCommand::Select);
    assert_eq!(session(&c).play.selection, vec![a], "without the key");
    session_mut(&mut c).play.selection.clear();
    session_mut(&mut c).clock_ms += 5000;
    c.key(Key::Char('z'), true);
    session_mut(&mut c).group_key(6, crate::game::session::GroupCommand::Select);
    let mut got = session(&c).play.selection.clone();
    got.sort();
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(got, want, "with the key");
}

/// The fills of `rgba` in a drawing, its layers included.
fn fills_of(d: &glasnost_ui::draw::DrawList, rgba: [u8; 4]) -> usize {
    use glasnost_ui::draw::Prim;
    d.prims
        .iter()
        .map(|p| match p {
            Prim::Fill { rgba: c, .. } if *c == rgba => 1,
            Prim::Layer { list, .. } => fills_of(list, rgba),
            _ => 0,
        })
        .sum()
}

/// Round 7 note 42: a selected factory of ours shows its rally point; an
/// unselected one does not.
// spec: S-0213 claim 20 (a factory's guard spot is its rally point); design: M8 A4 round 7 note 42 (a dashed line from the building and a diamond on the point's cell while it is selected)
#[test]
fn a_selected_factory_shows_its_rally_point() {
    use crate::game::session::RALLY_POINT_INK;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let s = session_mut(&mut c);
    let local = s.play.me();
    let at = s.under(s.map_rect().centre()).0;
    let w = &mut s.play.game.world;
    let f = glasnost_sim::testkit::spawn(w, Kind::Building, "FOUNDRY", local.0, at, 0);
    let spot = CellXY::new(at.x - 3, at.y + 3);
    w.obj_mut(f).unwrap().guard_spot = Some(glasnost_sim::world::Target::Cell(spot));
    let (list, _) = c.frame();
    assert_eq!(fills_of(&list, RALLY_POINT_INK), 0, "not selected");
    session_mut(&mut c).play.selection = vec![f];
    let (list, _) = c.frame();
    // The diamond: one fill per row of the cell's 30 rows (S-0101 F1).
    assert_eq!(fills_of(&list, RALLY_POINT_INK), 30);
    // No rally point set: nothing.
    let s = session_mut(&mut c);
    s.play.game.world.obj_mut(f).unwrap().guard_spot = None;
    let (list, _) = c.frame();
    assert_eq!(fills_of(&list, RALLY_POINT_INK), 0, "no rally point");
}

/// A scroll button shows its press frame exactly while a press that
/// started on it goes on with the pointer over it: when a release would
/// page (S-0411 claim 18).
// spec: S-0411 claim 19 (scroll: its press in progress, with the pointer over it, frame 1; any other state frame 0; a resting pointer changes no frame) and claim 18 (a page button acts on release over the button after a press there)
#[test]
fn a_scroll_buttons_press_frame_follows_the_press_over_it() {
    let mut c = client((800, 300), 100);
    start_by_keyboard(&mut c);
    super::access_tests::deploy_base(&mut c);
    let s = session(&c);
    let l = s.layout();
    let n = hud::entries(s.play.world(), s.play.me(), s.play.shown_tab()).len();
    assert!(
        hud::overflows(n, l.rows()),
        "{n} icons in {} rows",
        l.rows()
    );
    let (up, down) = (l.scroll[0].centre(), l.scroll[1].centre());
    let off = l.grid.centre();
    c.pointer_moved(down);
    assert_eq!(session(&c).scroll_pressed(), None, "hover only");
    c.pointer_down(Button::Left, down);
    assert_eq!(session(&c).scroll_pressed(), Some(1));
    c.pointer_moved(off);
    assert_eq!(session(&c).scroll_pressed(), None, "the pointer off it");
    c.pointer_moved(up);
    assert_eq!(session(&c).scroll_pressed(), None, "over the other button");
    c.pointer_moved(down);
    assert_eq!(session(&c).scroll_pressed(), Some(1), "back over it");
    let top = session(&c).play.scroll;
    c.pointer_up(Button::Left, down, Modifiers::default());
    assert_eq!(session(&c).scroll_pressed(), None, "released");
    assert_eq!(session(&c).play.scroll, top + 1, "the release paged");
    c.pointer_down(Button::Left, up);
    assert_eq!(session(&c).scroll_pressed(), Some(0));
    c.pointer_up(Button::Left, off, Modifiers::default());
    assert_eq!(session(&c).scroll_pressed(), None);
    assert_eq!(
        session(&c).play.scroll,
        top + 1,
        "released off it: no paging"
    );
}

/// #67: a unit made during the game gets S-0111's bracket only, not our fallback corner
/// marks as well: whether the bracket draws it is asked of the game's world, not of the drawing
/// state's copy of its start. spec: S-0111 claims 2 and 3 (a selected unit shows the bracket
/// image when the bracket sprite and the overlay palette are there)
#[test]
fn a_unit_made_in_play_gets_one_selection_mark() {
    use crate::mapview::combat::{BRACKET_SPRITE, OVERLAY_PALETTE};
    use glasnost_ui::draw::{DrawList, Prim};
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let mcv = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    // Only their presence is asked; their bytes are placeholders.
    s.loaded.assets.insert(OVERLAY_PALETTE, vec![0; 768]);
    s.loaded.assets.insert(BRACKET_SPRITE, vec![0; 8]);
    let me = s.play.me();
    let at = s.play.world().obj(mcv).unwrap().pos.cell();
    let made = glasnost_sim::testkit::spawn(
        &mut s.play.game.world,
        Kind::Vehicle,
        "GUNNER",
        me.0,
        CellXY::new(at.x + 2, at.y + 2),
        0,
    );
    s.play.selection = vec![mcv, made];
    let d = s.draw(DrawList::new());
    let marks = d
        .prims
        .iter()
        .filter(|p| matches!(p, Prim::Line { rgba, .. } if *rgba == [255, 230, 80, 255]))
        .count();
    assert_eq!(marks, 0, "no fallback corner marks");
}

/// #81: a game put in place of the session's (a rejoin's game as a live peer sent it) times
/// each vehicle's barrel turn from the placement tick the game keeps, though the drawing never
/// saw the vehicle placed. spec: S-0105 claim 6 (When the turn starts; First appearance: a
/// drawn frame shows ε = n − t₀). design: render (#81) (joining a game in progress is outside
/// the spec; the joined game's placement ticks are read as a loaded game's are)
#[test]
fn a_joined_games_vehicle_turns_from_its_placement() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let mcv = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    let me = s.play.me();
    let at = s.play.world().obj(mcv).unwrap().pos.cell();
    // The peer's game runs 10 ticks, places a vehicle and runs that tick;
    // the drawing here sees none of it.
    for _ in 0..10 {
        s.play.game.step();
    }
    let made = glasnost_sim::testkit::spawn(
        &mut s.play.game.world,
        Kind::Vehicle,
        "GUNNER",
        me.0,
        CellXY::new(at.x + 2, at.y + 2),
        0,
    );
    s.play.game.step();
    let bytes = s.play.game.save();
    let w = &s.play.game.world;
    let catalogue = w.catalogue.clone().expect("a catalogue");
    let game = glasnost_ai::game::Game::load(&bytes, w.rules_arc(), catalogue).expect("loads");
    s.replace_game(game);
    let (turned, on_map) = s
        .with_live(|live, _, _| {
            let on_map = live.world.obj(made).is_some_and(|o| o.on_map);
            (live.ticks_since_placed(made), on_map)
        })
        .expect("a live drawing");
    assert!(on_map, "the vehicle is on the map");
    assert_eq!(turned, 1, "first drawn at ε = 1 after the join");
}

/// #78: a view that moves between ticks (a radar click, a jump to a group, a scroll) culls the
/// status extras against itself before the next tick, not against the view the last tick drew.
/// spec: S-0111 claim 1 (status extras are drawn only while the status anchor lies within the
/// battlefield view widened by the margins), claim 3 (a selected unit's health bar)
#[test]
fn status_extras_follow_a_view_moved_between_ticks() {
    use crate::mapview::combat::{BRACKET_SPRITE, OVERLAY_PALETTE, PIP_SPRITE};
    use crate::mapview::live::sim_code;
    use glasnost_fmt::image::IndexedImage;
    use glasnost_fmt::shp::{ShpWriter, WriteFrame};
    use glasnost_render::scene::Group;
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let unit = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    let sprite = |frames: usize, (w, h): (u32, u32)| {
        ShpWriter {
            width: w as u16,
            height: h as u16,
            frames: (0..frames)
                .map(|_| WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(w, h, vec![1; (w * h) as usize]).unwrap(),
                    compression: 1,
                })
                .collect(),
        }
        .write()
    };
    s.loaded.assets.insert(PIP_SPRITE, sprite(21, (4, 4)));
    s.loaded.assets.insert(BRACKET_SPRITE, sprite(2, (36, 10)));
    s.loaded.assets.insert(OVERLAY_PALETTE, vec![0; 768]);
    s.play.selection = vec![unit];
    let marks = |s: &Session| {
        s.scene()
            .items
            .iter()
            .filter(|i| i.group == Group::Status && i.object == Some(sim_code(unit)))
            .count()
    };
    let home = s.centre();
    s.update_marks();
    let shown = marks(s);
    assert!(shown > 0, "the selected unit's extras in view");
    // A redraw (as a tick's) with the view at the far corner of the map culls them.
    s.set_centre((-100_000, -100_000));
    assert_ne!(s.centre(), home, "the view moved");
    s.with_live(|live, inputs, scene| live.redraw_status(inputs, scene));
    assert_eq!(marks(s), 0, "far away: culled");
    // Back between ticks: the frame's marks update brings them back at once.
    s.set_centre(home);
    s.update_marks();
    assert_eq!(marks(s), shown, "back in view before the next tick");
}
