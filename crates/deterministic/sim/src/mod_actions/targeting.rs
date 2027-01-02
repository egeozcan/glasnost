//! Shared visible source and target checks. No cell occupant or hidden
//! movement reservation is inspected here.

use glasnost_map::CellXY;
use glasnost_rules::mod_actions::{Effect, Relation, TargetKind};

use super::{ModTarget, definitions};
use crate::econ::{placement, power, shroud};
use crate::rules::{Behaviour, Kind};
use crate::world::{HouseId, Object, ObjectId, World};
use crate::{cloak, gameplay, targeting};

fn live(w: &World, id: ObjectId) -> Option<&Object> {
    gameplay::live_unit(w, id).or_else(|| gameplay::live_building(w, id))
}

pub(super) fn ready(w: &World, h: HouseId, id: ObjectId) -> bool {
    let Some(o) = live(w, id) else { return false };
    // spec: S-0214 Terms, S-0405 claims 8 and 20, S-0406 claim 17.
    w.cells.usable(o.pos.cell())
        && targeting::selectable_by(w, id, Some(h))
        && match o.kind {
            Kind::Vehicle => !power::unit_disabled(w, id),
            Kind::Building => {
                power::in_operation(w, id)
                    && !placement::in_construction_state(o)
                    && !matches!(
                        o.beh.queued,
                        Some(Behaviour::Selling | Behaviour::Construction)
                    )
            }
            _ => true,
        }
}

enum View {
    Preview,
    Authoritative,
}

fn object_cell(
    w: &World,
    h: HouseId,
    id: ObjectId,
    relation: Option<Relation>,
    view: View,
) -> Option<CellXY> {
    let object = live(w, id)?;
    let cell = object.pos.cell();
    // spec: S-0409 claims 3, 11 and 18 (explored and seen can differ),
    // spec: S-0214 Terms, S-0516 claims 26, 35 and 36 (viewer-dependent).
    if !w.cells.usable(cell)
        || !shroud::explored(w, h, cell)
        || !targeting::selectable_by(w, id, Some(h))
        || !targeting::findable(w, id, Some(h))
    {
        return None;
    }
    // spec: S-0516 claims 35 and 37. The issuer knows its own units.
    // For others a shown disguise without a house has no affiliation.
    let owner = match view {
        View::Preview if object.owner != Some(h) => {
            match cloak::view::shown_disguise(w, id, Some(h)) {
                Some((disguise, _)) => disguise.house,
                None => object.owner,
            }
        }
        View::Authoritative if cloak::appears_disguised(w, id, Some(h)) => return None,
        _ => object.owner,
    }?;
    // spec: S-0214 Terms (alliances as viewed by the issuer). All house
    // checks use the same affiliation, including idle and dummy protection.
    if !gameplay::valid_player_house(w, owner)
        || w.houses.get(usize::from(owner.0))?.idle_test_house
        || w.dummy_spares(Some(h), Some(owner))
    {
        return None;
    }
    match relation? {
        Relation::Own => owner == h,
        Relation::Ally => owner != h && w.allied(Some(h), Some(owner)),
        Relation::Enemy => owner != h && !w.allied(Some(h), Some(owner)),
    }
    .then_some(cell)
}

pub(super) fn valid(
    w: &World,
    h: HouseId,
    id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> bool {
    check(w, h, id, source, target, View::Authoritative)
}

pub(super) fn preview(
    w: &World,
    h: HouseId,
    id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> bool {
    check(w, h, id, source, target, View::Preview)
}

fn check(
    w: &World,
    h: HouseId,
    id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
    view: View,
) -> bool {
    let Some(action) = definitions(w).and_then(|d| d.actions.get(usize::from(id))) else {
        return false;
    };
    if action.choice_only != matches!(target, ModTarget::Choice { .. }) {
        return false;
    }
    let cell = match (action.target, target) {
        (TargetKind::None, ModTarget::Choice { .. }) => return source.is_none(),
        (TargetKind::None, ModTarget::None) => return true,
        (TargetKind::SelfActor, ModTarget::SelfActor) => return source.is_some(),
        (TargetKind::Cell, ModTarget::Cell(cell)) => {
            if !w.cells.usable(cell)
                || (!matches!(action.effect, Effect::Reveal { .. })
                    && !shroud::explored(w, h, cell))
            {
                return false;
            }
            cell
        }
        (TargetKind::Unit, ModTarget::Unit(id)) => {
            let Some(cell) = object_cell(w, h, id, action.relation, view) else {
                return false;
            };
            cell
        }
        _ => return false,
    };
    // nocite: design #632: squared cell distance, including the boundary.
    // Building positions are the top-left cells. Both anchors are usable.
    let Some(source) = source else { return true };
    let (Some(o), Some(range)) = (w.obj(source), action.range) else {
        return false;
    };
    let p = o.pos.cell();
    let dx = i64::from(p.x) - i64::from(cell.x);
    let dy = i64::from(p.y) - i64::from(cell.y);
    dx * dx + dy * dy <= i64::from(range) * i64::from(range)
}
