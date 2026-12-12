//! Deathmatch, our own local skirmish rules (docs/game/deathmatch.md).
//! All deadlines are simulation boundaries. The last build tick runs through
//! its orders, then demolition and elimination happen before the next input.

use glasnost_map::CellXY;
use serde::{Deserialize, Serialize};

use crate::combat::effects::Effect;
use crate::econ::{TypeRef, deploy, production, radar, tech, victory};
use crate::orders::Order;
use crate::rules::{Behaviour, FactoryKind, Kind, Locomotor};
use crate::world::{GameSetup, HouseId, HouseRole, Object, Target, World};

/// Ticks in one game second.
// spec: S-0414 Formulas (900 ticks per game minute)
pub const SECOND: i32 = 15;
/// The same fixed purse for each player.
// nocite: original Deathmatch economy
pub const BUDGET: i32 = 8_000;
/// Maximum distance for a staging order.
// nocite: original Deathmatch home zone
pub const RADIUS: i32 = 10;
/// The first combat tick.
// nocite: original Deathmatch build time
pub const BELL: i32 = 240 * SECOND;
/// The start of the final production sprint.
// nocite: original Deathmatch last minute
pub const LAST_CALL: i32 = BELL - 60 * SECOND;
/// The first overtime pulse.
// nocite: original Deathmatch combat window
pub const OVERTIME: i32 = BELL + 300 * SECOND;
/// Interval between overtime pulses.
// nocite: original Deathmatch overtime
pub const PULSE: i32 = 10 * SECOND;

/// Skirmish rules. The first two postcard tags keep the original
/// all-base-units flag's bytes, including in standard saves and replays.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// Standard skirmish.
    #[default]
    Standard,
    /// The reserved mode of S-0412 claim 13.
    AllBaseUnits,
    /// Our own mode, one record per house once the game starts.
    Deathmatch(Vec<Commander>),
}

/// A player's public army count at last call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Army {
    /// Infantry in play.
    pub infantry: usize,
    /// Vehicles in play.
    pub vehicles: usize,
}

impl Army {
    /// Total fielded force.
    pub fn total(self) -> usize {
        self.infantry + self.vehicles
    }
}

/// The private, once-only production choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Boost {
    /// Barracks.
    Infantry,
    /// Land factory.
    Vehicles,
}

impl Boost {
    /// The production category affected.
    pub fn kind(self) -> Kind {
        match self {
            Self::Infantry => Kind::Infantry,
            Self::Vehicles => Kind::Vehicle,
        }
    }
}

/// Saved with the world, including the snapshot from the start of last call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commander {
    /// Original start, independent of subsequent building placement.
    pub home: Option<CellXY>,
    /// Public at last call. Frozen until the bell.
    pub snapshot: Army,
    /// Only visible to the player who committed.
    pub boost: Option<Boost>,
}

/// Apply our fixed local rules after lobby choices have been resolved.
pub fn configure(g: &mut GameSetup) {
    g.bases = true;
    g.unit_count = 0;
    g.dummy = false;
    g.ai.clear();
    g.alliances.clear();
    let s = &mut g.skirmish;
    s.mode = Mode::Deathmatch(Vec::new());
    s.credits = Some(BUDGET);
    s.crates = Some(false);
    s.build_off_ally = Some(false);
    s.redeploy = Some(false);
    s.short_game = Some(false);
    s.superweapons = Some(false);
    for h in &mut s.houses {
        h.team = None;
        h.handicap = None;
    }
}

pub(crate) fn start(w: &mut World) {
    let Mode::Deathmatch(seats) = &mut w.econ.settings.mode else {
        return;
    };
    *seats = w
        .houses
        .iter_mut()
        .map(|h| {
            if h.role == HouseRole::Player {
                h.credits = BUDGET;
            }
            Commander {
                home: h.base.start,
                ..Default::default()
            }
        })
        .collect();
}

/// Whether the game uses Deathmatch rules.
pub fn active(w: &World) -> bool {
    matches!(w.econ.settings.mode, Mode::Deathmatch(_))
}

/// Whether the truce still holds.
pub fn preparing(w: &World) -> bool {
    w.tick < BELL && active(w)
}

/// Saved state for a house in Deathmatch.
pub fn commander(w: &World, h: HouseId) -> Option<&Commander> {
    let Mode::Deathmatch(seats) = &w.econ.settings.mode else {
        return None;
    };
    seats.get(usize::from(h.0))
}

fn player(w: &World, h: HouseId) -> bool {
    w.houses.get(usize::from(h.0)).is_some_and(|x| {
        x.role == HouseRole::Player
            && !x.removed
            && !x.econ.setup.observer
            && !x.econ.result.defeated
    })
}

/// The roster for both sides. A factory must not introduce free harvesters.
pub fn in_roster(w: &World, t: TypeRef) -> bool {
    let r = w.rules();
    match t.kind {
        Kind::Building => r.buildings.get(t.index as usize).is_some_and(|b| {
            !b.naval
                && b.raw.econ.refinery != Some(true)
                && production::free_unit(w, t.index).is_none()
                && (matches!(
                    b.factory,
                    Some(FactoryKind::Infantry | FactoryKind::Vehicle)
                ) || (b.factory.is_none() && b.raw.econ.power.unwrap_or(0) > 0))
        }),
        Kind::Vehicle | Kind::Infantry => r.unit(t.kind, t.index).is_some_and(|u| {
            matches!(
                u.locomotor,
                Locomotor::Drive | Locomotor::Walk | Locomotor::Teleport | Locomotor::Hover
            ) && u.armed()
                && !u.harvester
                && !u.engineer
                && !u.vehicle_thief
                && u.raw.agent != Some(true)
                && !production::naval(w, t)
                && deploy::deploys_into(w, t.kind, t.index).is_none()
                && !(t.kind == Kind::Vehicle && r.base_units.contains(&t.index))
        }),
        _ => false,
    }
}

/// An on-map fighter the AI can command or target.
pub fn fighter(w: &World, o: &Object) -> bool {
    o.on_map && surviving(w, o)
}

fn surviving(w: &World, o: &Object) -> bool {
    // spec: S-0507 and S-0614 claims 1, 3 and 21 (riders, carriers and hosts).
    // An unplaced production item or a stranded parasite is not in play.
    let in_play = o.on_map
        || o.transport.riding.is_some()
        || o.parasite.as_ref().is_some_and(|p| {
            p.host.is_some() || p.carrier.is_some_and(|id| w.projectiles.contains_key(&id))
        });
    in_play
        && o.health > 0
        && matches!(o.kind, Kind::Vehicle | Kind::Infantry)
        && o.owner.is_some_and(|h| player(w, h))
        && in_roster(
            w,
            TypeRef {
                kind: o.kind,
                index: o.type_index,
            },
        )
}

/// Count the fielded forces in house order, with an empty entry for non-players.
pub fn armies(w: &World) -> Vec<Army> {
    let mut counts = vec![Army::default(); w.houses.len()];
    for o in w.objects.values().filter(|o| surviving(w, o)) {
        let a = &mut counts[usize::from(o.owner.unwrap().0)];
        if o.kind == Kind::Infantry {
            a.infantry += 1;
        } else {
            a.vehicles += 1;
        }
    }
    counts
}

/// The destination must be near home and short of the halfway line.
pub fn staging_cell(w: &World, h: HouseId, at: CellXY) -> bool {
    let Some(home) = commander(w, h).and_then(|c| c.home) else {
        return false;
    };
    let distance = |p: CellXY| home.x.abs_diff(p.x).max(home.y.abs_diff(p.y));
    let d = distance(at);
    // nocite: Deathmatch staging radius and half the nearest start distance
    d <= RADIUS as u32
        && w.houses.iter().enumerate().all(|(i, _)| {
            let other = HouseId(i as u8);
            other == h
                || !player(w, other)
                || commander(w, other)
                    .and_then(|c| c.home)
                    .is_none_or(|p| d + d < distance(p))
        })
}

// Both the foundation and the staging area are axis-aligned. Checking
// opposite corners covers the whole site, including a deploying builder.
pub(crate) fn staging_site(w: &World, h: HouseId, at: CellXY, size: (i32, i32)) -> bool {
    preparing(w)
        && staging_cell(w, h, at)
        && staging_cell(w, h, CellXY::new(at.x + size.0 - 1, at.y + size.1 - 1))
}

/// The mode's order filter, shared by simulation input and cursor previews.
pub fn allows(w: &World, h: HouseId, order: &Order) -> bool {
    if !active(w) {
        return !matches!(order, Order::Overdrive(_));
    }
    if matches!(order, Order::GameSpeed { .. }) {
        return true;
    }
    if !player(w, h) {
        return false;
    }
    match order {
        Order::Alliance { .. }
        | Order::Sell { .. }
        | Order::SellWall { .. }
        | Order::FireSuperweapon { .. } => false,
        Order::Surrender | Order::Stop { .. } | Order::Cheer => true,
        Order::Overdrive(_) => {
            (LAST_CALL..BELL).contains(&w.tick)
                && commander(w, h).is_some_and(|s| s.boost.is_none())
                && !w.houses[usize::from(h.0)]
                    .pending
                    .iter()
                    .any(|o| matches!(o, Order::Overdrive(_)))
        }
        Order::Build { what } => preparing(w) && tech::offered(w, h, *what) && in_roster(w, *what),
        Order::Place { what, .. } => preparing(w) && in_roster(w, *what),
        Order::Hold { .. }
        | Order::Cancel { .. }
        | Order::CancelAll { .. }
        | Order::Primary { .. }
        | Order::PowerOn { .. }
        | Order::PowerOff { .. } => preparing(w),
        Order::Deploy { actor } if preparing(w) => w.obj(*actor).is_some_and(|o| {
            o.kind == Kind::Vehicle && w.rules().base_units.contains(&o.type_index)
        }),
        Order::Behaviour {
            behaviour: Behaviour::Move,
            target: None,
            dest: Some(Target::Cell(c)),
            attack_move: false,
            ..
        } if preparing(w) => staging_cell(w, h, *c),
        _ => !preparing(w),
    }
}

pub(crate) fn overdrive(w: &mut World, h: HouseId, boost: Boost) {
    if let Mode::Deathmatch(seats) = &mut w.econ.settings.mode
        && let Some(s) = seats.get_mut(usize::from(h.0))
    {
        s.boost.get_or_insert(boost);
    }
}

/// Steps paid and progressed at each cadence, including on an existing item.
pub fn steps(w: &World, h: HouseId, kind: Kind) -> i32 {
    let boosted = commander(w, h)
        .and_then(|c| c.boost)
        .is_some_and(|b| b.kind() == kind);
    1 + i32::from(boosted)
}

// Drop queues before factories so a factory-loss event cannot restart
// an item, refund it or release a done unit into the final army.
fn drop_production(w: &mut World, house: Option<HouseId>) {
    let mut items = Vec::new();
    w.econ.lines.lines.retain(|line| {
        if house.is_some_and(|h| h != line.house) {
            return true;
        }
        if let Some(item) = &line.item {
            items.push(item.object);
        }
        false
    });
    for id in items {
        production::delete_item_object(w, id);
    }
}

fn demolish(w: &mut World) {
    drop_production(w, None);
    // Units released on the very last tick are already fielded. End their
    // factory contacts without inflicting building-death damage.
    let leaving: Vec<_> = w
        .objects
        .values()
        .filter(|o| o.econ.exit.is_some())
        .map(|o| o.id)
        .collect();
    for id in leaving {
        crate::econ::release::report(w, id);
    }
    let ids: Vec<_> = w
        .objects
        .values()
        .filter(|o| {
            o.kind == Kind::Building
                || o.kind == Kind::Vehicle && w.rules().base_units.contains(&o.type_index)
        })
        .map(|o| o.id)
        .collect();
    for id in ids {
        if let Some(o) = w.obj(id)
            && o.on_map
            && o.kind == Kind::Building
            && let Some(name) = w.rules().buildings[o.type_index as usize]
                .combat
                .explosion
                .first()
        {
            w.effects.push(Effect::Anim {
                name: name.clone(),
                pos: w.reference_point(id),
                delay: None,
                reverse: false,
                z_adjust: None,
                id: None,
            });
        }
        crate::objects::remove(w, id);
    }
    for i in 0..w.houses.len() {
        let h = HouseId(i as u8);
        if player(w, h) {
            w.houses[i].credits = 0;
            radar::on_defeat(w, h);
        }
    }
}

/// Apply a single simultaneous pulse. Decide all losses before releasing
/// any occupants or control links. No retaliatory hits or death chains.
fn pulse(w: &mut World, tick: i32) {
    // nocite: Deathmatch overtime grows by one twentieth of maximum health per pulse
    let level = (1 + (tick - OVERTIME) / PULSE).min(20);
    let hits: Vec<_> = w
        .objects
        .values()
        .filter(|o| surviving(w, o))
        .filter_map(|o| {
            let max = w.rules().unit(o.kind, o.type_index)?.strength;
            // nocite: Deathmatch overtime, round up each twentieth
            let hit = (i64::from(max) * i64::from(level) + 19) / 20;
            Some((o.id, o.health.saturating_sub(hit.max(1) as i32)))
        })
        .collect();
    for (id, hp) in hits {
        if hp <= 0 {
            crate::objects::remove(w, id);
        } else if let Some(o) = w.obj_mut(id) {
            o.health = hp;
        }
    }
}

fn eliminate(w: &mut World, h: HouseId) {
    let r = &mut w.houses[usize::from(h.0)].econ.result;
    r.doomed = false;
    r.defeated = true;
    radar::on_defeat(w, h);
    drop_production(w, Some(h));
    let gone: Vec<_> = w
        .objects
        .values()
        .filter(|o| o.owner == Some(h))
        .map(|o| o.id)
        .collect();
    for id in gone {
        crate::objects::remove(w, id);
    }
}

pub(crate) fn end_tick(w: &mut World) {
    if !active(w) || victory::ended(w) {
        return;
    }
    let next = w.tick + 1;
    if next == LAST_CALL {
        let counts = armies(w);
        if let Mode::Deathmatch(seats) = &mut w.econ.settings.mode {
            for (s, a) in seats.iter_mut().zip(counts) {
                s.snapshot = a;
            }
        }
    }
    if next == BELL {
        demolish(w);
    }
    if next >= OVERTIME && (next - OVERTIME) % PULSE == 0 {
        pulse(w, next);
    }
    if next < BELL && !w.houses.iter().any(|p| p.econ.result.doomed) {
        return;
    }
    // Removing a host or a transport can kill another player's last
    // fighter. Settle surrenders first, then count after the removals.
    for i in 0..w.houses.len() {
        let h = HouseId(i as u8);
        if w.houses[i].econ.result.doomed && player(w, h) {
            eliminate(w, h);
        }
    }
    if next >= BELL {
        for (i, army) in armies(w).into_iter().enumerate() {
            let h = HouseId(i as u8);
            if army.total() == 0 && player(w, h) {
                eliminate(w, h);
            }
        }
    }
    let remaining = (0..w.houses.len())
        .filter(|&i| player(w, HouseId(i as u8)))
        .count();
    if remaining <= 1 {
        victory::end(w);
        w.econ.end.over = Some(w.tick);
        w.econ.end.committed = true;
    }
}
