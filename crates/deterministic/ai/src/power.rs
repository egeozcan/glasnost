//! Power management of the own AI (PLAN §4.7, economy layer): what the
//! house's power bar shows a person, read without the blackouts, and the
//! power plant a person builds before a building that would leave the
//! house short.
//!
//! The M7b AI round 2 lane found three AI houses that judged their power by
//! the house total of S-0405 claim 4 alone:
//!
//! - a force-shield launch blacks out the launching house (S-0513 claim 30,
//!   S-0405 claim 6), and one drained power plant cuts the whole house's
//!   output to 0 (S-0405 claim 5); in both the total output reads 0
//!   whatever plants stand, and the house ordered a power plant every think
//!   (one Allied house stood with 47 plants built and no factory);
//! - a superweapon building or a defence was started with the power bar
//!   just full, so its drain left the house short until the next plant was
//!   built (the giving building and the house's other superweapons stood
//!   suspended, S-0512 claims 4 and 6, for 20 % to 99 % of their grant).
//!
//! A person reads the cause of a blackout off the bar and the base, does not
//! answer it with power plants, and builds a plant before a building whose
//! drain the plants cannot carry.

use glasnost_sim::econ::{TypeRef, power, production};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, ObjectId, World};

/// The output the house's buildings give without a blackout: the sum of
/// each counted building's output with its health as it is (S-0405 claims 1
/// and 3, F1), adjusted by the gameplay script. A timed or drain blackout
/// sets the house total to 0 (claim 5) but does not affect this projection.
pub fn plant_output(w: &World, house: HouseId) -> i32 {
    PlantPower::scan(w, house).output()
}

/// Power available before placing queued buildings, ignoring blackouts.
/// With script offsets, keep both signed totals until the last building is
/// included. A zero on the meter does not tell us how much offset remains.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PlantPower {
    output: i32,
    // Without offsets the AI uses the house's last measured drain as usual.
    drain: i32,
    offsets: Option<(i32, i32)>,
}

impl PlantPower {
    pub(crate) fn new(w: &World, house: HouseId) -> Self {
        Self {
            offsets: w
                .gameplay_ext
                .as_ref()
                .and_then(|ext| ext.power_offsets.get(&house).copied()),
            ..Self::default()
        }
    }

    pub(crate) fn count(&mut self, w: &World, building: &glasnost_sim::world::Object) {
        if self.offsets.is_some() {
            // spec: S-0405 claim 3 (upgrades count through the host building)
            if w.rules()
                .econ
                .power
                .buildings
                .get(building.type_index as usize)
                .is_some_and(|b| b.upgrade)
            {
                return;
            }
            // spec: S-0405 claim 7 and S-0205 claim 1 (wrap each building sum)
            self.drain = self
                .drain
                .wrapping_add(power::building_drain(w, building.id));
            self.output = self
                .output
                .wrapping_add(power::building_output(w, building.id));
        } else {
            let added = power::building_output(w, building.id);
            self.output = self.output.saturating_add(added);
        }
    }

    fn scan(w: &World, house: HouseId) -> Self {
        let mut plants = Self::new(w, house);
        for o in w.objects.values() {
            // spec: S-0405 claim 3 (the counted buildings: every building of the house on the map)
            if o.kind == Kind::Building && o.owner == Some(house) && o.on_map {
                plants.count(w, o);
            }
        }
        plants
    }

    pub(crate) fn output(self) -> i32 {
        self.offsets.map_or(self.output, |offsets| {
            power::with_offsets(self.output, self.drain, offsets).0
        })
    }
}

/// The base drain of building type `t` (S-0405 claim 2, F2, without
/// upgrades); 0 for a unit.
pub fn type_drain(w: &World, t: TypeRef) -> i32 {
    if t.kind != Kind::Building {
        return 0;
    }
    w.rules()
        .econ
        .power
        .buildings
        .get(t.index as usize)
        .map_or(0, |b| b.drain)
}

/// The base output of building type `t` (S-0405 claim 1, F1, at full
/// health); 0 for a unit.
pub fn type_output(w: &World, t: TypeRef) -> i32 {
    if t.kind != Kind::Building {
        return 0;
    }
    w.rules()
        .econ
        .power
        .buildings
        .get(t.index as usize)
        .map_or(0, |b| b.output)
}

/// Projected drain less the additional output the buildings on the lines
/// will actually supply. Clamp only the public reading.
pub fn coming_drain(w: &World, house: HouseId) -> i32 {
    let mut plants = PlantPower::new(w, house);
    if plants.offsets.is_some() {
        plants = PlantPower::scan(w, house);
    }
    projected_drain(w, house, plants, None).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Project each side of the power meter separately. Only the increase in
/// usable output reduces the demand on the existing plants.
fn projected_drain(
    w: &World,
    house: HouseId,
    plants: PlantPower,
    candidate: Option<TypeRef>,
) -> i64 {
    let mut extra_output = 0i64;
    let mut extra_drain = 0i64;
    for t in w
        .econ
        .lines
        .lines
        .iter()
        .filter(|l| l.house == house)
        .filter_map(|l| l.item.as_ref())
        .filter(|i| i.t.kind == Kind::Building)
        .map(|i| i.t)
        .chain(candidate)
    {
        extra_output += i64::from(type_output(w, t));
        extra_drain += i64::from(type_drain(w, t));
    }
    if let Some(offsets) = plants.offsets {
        // spec: S-0405 claim 7 and S-0205 claim 1. Include future buildings
        // in each wrapping sum before applying the meter's offsets.
        let (output, drain) = power::with_offsets(
            plants.output.wrapping_add(extra_output as i32),
            plants.drain.wrapping_add(extra_drain as i32),
            offsets,
        );
        let gain = i64::from(output) - i64::from(plants.output());
        return i64::from(drain) - gain;
    }
    let current = w.houses[usize::from(house.0)].econ.power.drain;
    let projected = i64::from(current) + extra_drain - extra_output;
    if w.object_cap_active() {
        projected
    } else {
        // spec: S-0205 claim 1 (legacy sums wrap to their low word)
        i64::from(projected as i32)
    }
}

/// Whether the plants' output is at most the drain to come.
pub fn short(w: &World, house: HouseId) -> bool {
    short_with(w, house, PlantPower::scan(w, house))
}

/// [`short`] with the house's precomputed plant totals.
pub(crate) fn short_with(w: &World, house: HouseId, plants: PlantPower) -> bool {
    i64::from(plants.output()) <= projected_drain(w, house, plants, None)
}

/// Whether building `t` now would leave the house short of power.
pub fn short_after(w: &World, house: HouseId, t: TypeRef) -> bool {
    short_after_lazy(w, house, || PlantPower::scan(w, house), t)
}

/// [`short_after`] with the house's precomputed plant totals.
pub(crate) fn short_after_with(w: &World, house: HouseId, plants: PlantPower, t: TypeRef) -> bool {
    short_after_lazy(w, house, || plants, t)
}

fn short_after_lazy(
    w: &World,
    house: HouseId,
    plants: impl FnOnce() -> PlantPower,
    t: TypeRef,
) -> bool {
    // Only positive net drain needs a plant scan.
    if type_drain(w, t) <= type_output(w, t) {
        return false;
    }
    let plants = plants();
    i64::from(plants.output()) <= projected_drain(w, house, plants, Some(t))
}

/// Power before a building (M7b AI round 2): for every build order for a
/// building of the house's own choosing whose drain would leave the house
/// short of power ([`short_after`]), the house builds `plant`, the power
/// plant the plan would build, first, as a person does. A building on the
/// plant's own line (the two cannot run together) is replaced by the
/// plant; one on another line (a defence) keeps its order, and the plant is
/// ordered beside it once. Two orders for the plant become one. An order
/// for `before_power` keeps its place: a house that lost its refinery
/// rebuilds it first, short of power or not (M8 step B8, the brain's
/// `Script::refinery_lost`). Returns how many orders it changed or added.
pub fn plant_first(
    w: &World,
    house: HouseId,
    plant: Option<TypeRef>,
    before_power: Option<TypeRef>,
    out: &mut Vec<Order>,
) -> usize {
    let Some(plant) = plant else { return 0 };
    let mut plants = None;
    plant_first_lazy(
        w,
        house,
        || *plants.get_or_insert_with(|| PlantPower::scan(w, house)),
        plant,
        before_power,
        out,
    )
}

/// [`plant_first`] with the house's precomputed plant totals.
pub(crate) fn plant_first_with(
    w: &World,
    house: HouseId,
    plants: PlantPower,
    plant: TypeRef,
    before_power: Option<TypeRef>,
    out: &mut Vec<Order>,
) -> usize {
    plant_first_lazy(w, house, || plants, plant, before_power, out)
}

fn plant_first_lazy(
    w: &World,
    house: HouseId,
    mut plants: impl FnMut() -> PlantPower,
    plant: TypeRef,
    before_power: Option<TypeRef>,
    out: &mut Vec<Order>,
) -> usize {
    // A build order for a type already on a line resumes or queues it; its
    // drain is already in `coming_drain`.
    let on_line = |t: TypeRef| {
        w.econ
            .lines
            .lines
            .iter()
            .any(|l| l.house == house && l.item.as_ref().is_some_and(|i| i.t == t))
    };
    let plant_line = production::line_kind(w, plant);
    let mut planted = on_line(plant) || out.contains(&Order::Build { what: plant });
    let mut n = 0;
    let mut beside = false;
    for o in out.iter_mut() {
        if let Order::Build { what } = o
            && what.kind == Kind::Building
            && *what != plant
            && Some(*what) != before_power
            && !on_line(*what)
            && short_after_lazy(w, house, &mut plants, *what)
        {
            if production::line_kind(w, *what) == plant_line {
                *what = plant;
                n += 1;
                planted = true;
            } else if !planted {
                beside = true;
                planted = true;
            }
        }
    }
    if beside {
        out.push(Order::Build { what: plant });
        n += 1;
    }
    // One plant at a time on its line.
    let mut first = true;
    out.retain(|o| {
        if *o != (Order::Build { what: plant }) {
            return true;
        }
        std::mem::replace(&mut first, false)
    });
    n
}

/// The house's buildings that cause a drain blackout (S-0405 claim 5: a
/// counted building with output above 0 that is being drained), each with
/// its drainer (S-0608 claim 4).
pub fn drained_plants(w: &World, house: HouseId) -> Vec<(ObjectId, ObjectId)> {
    w.drain
        .links
        .iter()
        .filter(|&(&b, _)| {
            w.obj(b)
                .is_some_and(|o| o.owner == Some(house) && o.on_map && o.kind == Kind::Building)
                && power::building_output(w, b) > 0
        })
        .map(|(&b, &d)| (b, d))
        .collect()
}
