//! Translate a completed batch through the player's input rules. Nothing
//! here calls Lua or reports which clicks succeeded back to the program.

use glasnost_map::CellXY;
use glasnost_sim::econ::sidebar::{Click, ClickOutcome};
use glasnost_sim::econ::{TypeRef, placement, shroud, sidebar};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::targeting::{self, ClickOn, Modifiers};
use glasnost_sim::world::{HouseId, ObjectId, Target, World};

use super::observation::Handles;
use super::vm::Intent;

const PREVIEWS: usize = 512; // nocite: design: own AI, total placement previews per decision

pub(super) fn translate(
    w: &World,
    h: HouseId,
    handles: &Handles,
    ore: &[CellXY],
    intents: &[Intent],
) -> Vec<Order> {
    let mut batch = Batch {
        w,
        h,
        handles,
        ore,
        previews: PREVIEWS,
    };
    intents.iter().filter_map(|&i| batch.order(i)).collect()
}

struct Batch<'a> {
    w: &'a World,
    h: HouseId,
    handles: &'a Handles,
    ore: &'a [CellXY],
    previews: usize,
}

impl Batch<'_> {
    fn actor(&self, index: usize) -> Option<ObjectId> {
        let id = self.handles.own[index];
        // spec: S-0213 claim 15. Also enforce ownership in network games.
        (self.w.obj(id)?.owner == Some(self.h)
            && targeting::selectable_by(self.w, id, Some(self.h))
            && !glasnost_sim::psychic::berserk(self.w, id))
        .then_some(id)
    }

    fn order(&mut self, intent: Intent) -> Option<Order> {
        let (w, h) = (self.w, self.h);
        match intent {
            Intent::Key(a, key) => targeting::key_command(w, h, &[self.actor(a)?], key)
                .into_iter()
                .next(),
            Intent::Move(a, cell, am) => {
                if !w.cells.usable(cell) {
                    return None;
                }
                let actor = self.actor(a)?;
                let mods = Modifiers {
                    attack_move_mode: am,
                    ..Modifiers::default()
                };
                // spec: S-0214 claim 11. The player's movement click also
                // resolves blocked or unreachable terrain to a nearby cell.
                targeting::click(w, h, &[actor], ClickOn::Cell(cell), mods)
                    .orders
                    .into_iter()
                    .find(|o| {
                        matches!(
                            o,
                            Order::Behaviour {
                                behaviour: Behaviour::Move,
                                dest: Some(Target::Cell(_)),
                                ..
                            }
                        )
                    })
            }
            Intent::Attack(a, i) => {
                let target = self.handles.contacts[i];
                let owner = w.obj(target)?.owner;
                if w.allied(Some(h), owner)
                    || w.dummy_spares(Some(h), owner)
                    // spec: S-0214 claim 35 (d). Apply the player's cursor
                    // exclusions before submitting an object click.
                    || !targeting::findable(w, target, Some(h))
                {
                    return None;
                }
                targeting::click(
                    w,
                    h,
                    &[self.actor(a)?],
                    ClickOn::Object(target),
                    Modifiers::default(),
                )
                .orders
                .into_iter()
                .find(|o| {
                    matches!(o, Order::Behaviour {
                        behaviour: Behaviour::Attack, target: Some(Target::Object(t)), ..
                    } if *t == target)
                })
            }
            Intent::Harvest(a, i) => {
                let c = self.ore[i];
                targeting::click(
                    w,
                    h,
                    &[self.actor(a)?],
                    ClickOn::Cell(c),
                    Modifiers::default(),
                )
                .orders
                .into_iter()
                .find(|o| {
                    matches!(o, Order::Behaviour {
                        behaviour: Behaviour::Harvest, dest: Some(Target::Cell(d)), ..
                    } if *d == c)
                })
            }
            Intent::Build(i) | Intent::Hold(i) | Intent::Cancel(i) => {
                let button = if matches!(intent, Intent::Build(_)) {
                    Click::Left
                } else {
                    Click::Right
                };
                let ClickOutcome::Order(o) =
                    sidebar::click(w, h, self.handles.icons[i], button, false)
                else {
                    return None;
                };
                match (intent, &o) {
                    (Intent::Build(_), Order::Build { .. } | Order::Place { cell: None, .. })
                    | (Intent::Hold(_), Order::Hold { .. })
                    | (Intent::Cancel(_), Order::Cancel { .. }) => Some(o),
                    _ => None,
                }
            }
            Intent::Place(i, _) | Intent::PlaceNear(i, _) => {
                let t = self.handles.icons[i];
                if t.kind != Kind::Building
                    || self.previews == 0
                    || sidebar::click(w, h, t, Click::Left, false) != ClickOutcome::PlacementMode
                {
                    return None;
                }
                match intent {
                    Intent::Place(_, cursor) => self.preview(t, cursor),
                    Intent::PlaceNear(_, a) => {
                        let base = w.obj(self.actor(a)?)?;
                        if base.kind != Kind::Building {
                            return None;
                        }
                        let at = base.pos.cell();
                        cursors(at)
                            .take(self.previews)
                            .find_map(|c| self.preview(t, c))
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    fn preview(&mut self, t: TypeRef, cursor: CellXY) -> Option<Order> {
        self.previews -= 1;
        let (w, h) = (self.w, self.h);
        // Reject untrusted coordinates before doing any cursor arithmetic.
        if !w.cells.usable(cursor) || !shroud::explored(w, h, cursor) {
            return None;
        }
        let cell = placement::click_cell(w, t.index, cursor);
        let p = placement::place_type(w, t.index);
        // spec: S-0406 claims 4–7, 12. Match the player's green preview.
        // Also require explored ground for tiles exempted by place_legal.
        // The entire rectangle counts, including the 3x3 cutout.
        let explored = (0..p.size.1).all(|dy| {
            (0..p.size.0).all(|dx| {
                let c = CellXY::new(cell.x + dx, cell.y + dy);
                w.cells.footprint().is_legal(c) && shroud::explored(w, h, c)
            })
        });
        if !explored
            || !placement::place_legal(w, h, t, cell)
            || (p.upgrade_of.is_none()
                && !placement::cell_test_with(w, t.index, &p, cell, &placement::Test::order(h)))
        {
            return None;
        }
        Some(Order::Place {
            what: t,
            cell: Some(cell),
        })
    }
}

// nocite: design: own AI, fixed square rings. Prefer leaving factory exits clear.
pub(super) fn cursors(at: CellXY) -> impl Iterator<Item = CellXY> {
    (4_i32..=11).chain(0..4).flat_map(move |r| {
        (-r..=r).flat_map(move |dy| {
            (-r..=r)
                .filter(move |dx| dx.abs().max(dy.abs()) == r)
                .map(move |dx| CellXY::new(at.x + dx, at.y + dy))
        })
    })
}
