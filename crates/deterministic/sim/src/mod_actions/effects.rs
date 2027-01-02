//! Native effects for mod actions (#632). Target visibility, relation, range
//! and payment belong to the common order checks. Only the authoritative
//! path may ask these questions about occupancy and planted bombs.

use glasnost_map::CellXY;
use glasnost_rules::mod_actions::Effect;

use super::ModTarget;
use crate::combat::{damage, data::WeaponId};
use crate::econ::TypeRef;
use crate::gameplay::{self, Action, Change, TargetRef};
use crate::world::{HouseId, ObjectId, World};
use crate::{bomb, objects, occupancy};

enum Execution {
    Gameplay(Action),
    Reinforce(TypeRef, CellXY),
    HandledByCore,
}

fn repair(w: &World, id: ObjectId, amount: i32) -> Option<Action> {
    let target = TargetRef::Live(id);
    // nocite: design #632. The gameplay primitives allow a full-health
    // repair. A paid ability must restore at least one hit point.
    if let Some(o) = gameplay::live_building(w, id) {
        (amount > 0 && o.health < damage::strength(w, id))
            .then_some(Action::BuildingRepair { target, amount })
    } else {
        let change = Change::Repair(amount);
        (change.valid(w, id) && w.obj(id)?.health < damage::strength(w, id))
            .then_some(Action::UnitChange { target, change })
    }
}

fn trigger(w: &World, h: HouseId, weapon: WeaponId, target: ModTarget) -> Option<Action> {
    let has_target = matches!(target, ModTarget::Unit(_));
    if !gameplay::trigger_weapon_supported(w, weapon, has_target) {
        return None;
    }
    let combat = &w.rules().combat;
    if combat.warhead_of(weapon)?.bomb_disarm {
        // spec: S-0519 claims 3 and 7. Disarm bypasses area damage.
        if !matches!(target, ModTarget::Unit(id) if bomb::carries(w, id)) {
            return None;
        }
    } else if combat.weapon(weapon).damage == 0 || w.map_flags.inert {
        // spec: S-0303 claim 2. A missing warhead, zero damage or an inert
        // map prevents a detonation. An actual detonation can still miss.
        return None;
    }
    let owner = Some(h);
    match target {
        ModTarget::Cell(cell) if w.cells.usable(cell) => Some(Action::TriggerWeaponCell {
            weapon,
            cell,
            owner,
        }),
        ModTarget::Unit(id) => {
            gameplay::live_unit(w, id).or_else(|| gameplay::live_building(w, id))?;
            Some(Action::TriggerWeaponTarget {
                weapon,
                target: TargetRef::Live(id),
                owner,
            })
        }
        _ => None,
    }
}

fn can_reinforce(w: &World, h: HouseId, ty: TypeRef, cell: CellXY) -> bool {
    // spec: S-0611 F5, S-0506 claim 1, S-0402 claim 19. Include off-map
    // descendants. The catalog checks strength, locomotor and set size.
    let count = objects::creation_set_size(w, ty.kind, ty.index);
    let reserved = w.gameplay_object_cap.unwrap_or(0);
    w.has_id_headroom(count, reserved)
        && w.objects
            .len()
            .saturating_add(count)
            .saturating_add(reserved)
            <= gameplay::MAX_WORLD_OBJECTS
        && occupancy::clear_reinforcement(w, h, ty, cell)
}

/// Resolve to owned arguments so no catalog borrow crosses a world mutation.
fn prepare(
    w: &World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> Option<Execution> {
    let catalog = w.rules().action_catalog()?;
    let i = usize::from(action_id);
    let resolved = catalog.resolved.get(i)?;
    match &catalog.defs.actions.get(i)?.effect {
        Effect::Heal { amount } => {
            let id = match target {
                ModTarget::SelfActor => source?,
                ModTarget::Unit(id) => id,
                _ => return None,
            };
            repair(w, id, *amount).map(Execution::Gameplay)
        }
        Effect::Reveal { radius } => {
            let ModTarget::Cell(cell) = target else {
                return None;
            };
            // spec: S-0409 claim 17. The catalog restricts the radius to
            // the supported sight shapes, including the largest one.
            (gameplay::valid_house(w, h) && w.cells.usable(cell)).then_some(Execution::Gameplay(
                Action::RevealArea {
                    house: h,
                    cell,
                    radius: i32::from(*radius),
                },
            ))
        }
        Effect::Weapon { .. } => trigger(w, h, resolved.weapon?, target).map(Execution::Gameplay),
        Effect::Spawn { .. } => {
            let ModTarget::Cell(cell) = target else {
                return None;
            };
            let ty = resolved.spawn?;
            can_reinforce(w, h, ty, cell).then_some(Execution::Reinforce(ty, cell))
        }
        Effect::Speed { .. }
        | Effect::Firepower { .. }
        | Effect::Discount { .. }
        | Effect::Grant { .. }
        | Effect::Custom => Some(Execution::HandledByCore),
    }
}

pub(super) fn valid(
    w: &World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> bool {
    prepare(w, h, action_id, source, target).is_some()
}

/// Called once, after all application checks. Admission must ignore the
/// previous step's usage. The reservation checks and debits this step's
/// shared allowance atomically, before payment or any creation draw.
pub(super) fn reserve(w: &mut World, action_id: u8) -> bool {
    let Some(resolved) = w
        .rules()
        .action_catalog()
        .and_then(|c| c.resolved.get(usize::from(action_id)))
    else {
        return false;
    };
    let Some(ty) = resolved.spawn else {
        return true;
    };
    w.reserve_scripted_creation(objects::creation_set_size(w, ty.kind, ty.index))
}

pub(super) fn execute(
    w: &mut World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) {
    // Only the step counter, payment, usage and event journal have changed
    // since validation. None of those affects the arguments prepared here.
    match prepare(w, h, action_id, source, target).expect("validated mod action") {
        Execution::Gameplay(action) => action.apply(w, &mut gameplay::ApplyCtx::default()),
        Execution::Reinforce(ty, cell) => {
            // spec: S-0202 claim 10, S-0216 claims 1–5. Empty ground
            // guarantees placement for every standing-position draw.
            // nocite: design #632 uses facing zero. The full creation set
            // was already reserved, so do not debit gameplay_can_create.
            let id = objects::create(w, ty.kind, ty.index, Some(h));
            assert!(objects::place_in_play(w, id, cell, 0));
        }
        Execution::HandledByCore => {}
    }
}

#[cfg(test)]
mod tests;
