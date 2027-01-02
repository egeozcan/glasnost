//! Mod-defined doctrines and abilities for standard skirmishes (#632).
//! Orders carry a compact index in the pinned catalog. All costs, targets,
//! timers and effects are interpreted by the simulation.

pub(crate) mod budgets;
pub(crate) mod catalog;
mod effects;
mod state;
mod targeting;

use glasnost_map::CellXY;
use glasnost_rules::mod_actions::{ActionKind, Cost, Effect, ModActions, TargetKind};
use serde::{Deserialize, Serialize};

use crate::deathmatch::Mode;
use crate::econ::{TypeRef, production};
use crate::orders::{self, Order};
use crate::world::{HouseId, ObjectId, World};
use crate::{gameplay, upgrades};

pub use state::Progress;
use state::{Account, Usage};

// nocite: design #632: also the maximum number of action events per step.
const PENDING: usize = 16;

/// A mod action's target, independent of the object invoking the action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModTarget {
    /// Untargeted.
    None,
    /// The invoking object itself.
    SelfActor,
    /// A map cell.
    Cell(CellXY),
    /// A mobile unit or building.
    Unit(ObjectId),
    /// A scripted HUD choice card identified by its monotonic offer ID (#634).
    Choice {
        /// Unique non-zero offer ID from `mod_hud`.
        offer_id: u64,
    },
}

/// Current information for a mod action button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// Why the button is unavailable, or none when ready for a target.
    pub reason: Option<&'static str>,
    /// Ticks left before another use.
    pub cooldown: u32,
    /// Lifetime uses remaining, or none if unlimited.
    pub charges: Option<u8>,
    /// The house has bought this doctrine.
    pub owned: bool,
    /// Spendable balance in the action's currency, zero for free actions.
    pub balance: u32,
}

fn enabled(w: &World) -> bool {
    w.econ.end.active
        && w.econ.settings.mode == Mode::Standard
        && w.rules().action_catalog().is_some()
}

pub(crate) fn start(w: &mut World) {
    w.mod_actions = enabled(w).then(|| {
        Box::new(Progress::new(
            &w.rules().action_catalog().unwrap().defs,
            w.houses.len(),
        ))
    });
}

/// Release an object's usage slots on permanent removal. Moving off-map
/// or changing owner never calls this hook. Later orders in the same tick
/// can use the freed capacity.
pub(crate) fn removed(w: &mut World, id: ObjectId) {
    let Some(progress) = &mut w.mod_actions else {
        return;
    };
    let uses = &mut progress.sources;
    while let Some((&key, _)) = uses.range((id, 0)..=(id, u8::MAX)).next() {
        uses.remove(&key);
    }
}

/// Retire expired timers and stale bindings after the tick and after
/// gameplay scripts have finished changing the world.
pub fn maintain(w: &mut World) {
    if w.mod_actions.is_some() {
        state::maintain(w);
        upgrades::maintain_carry(w);
    }
}

/// The definitions for this match in canonical order.
pub fn definitions(w: &World) -> Option<&ModActions> {
    w.mod_actions.as_ref()?;
    w.rules().mod_action_definitions()
}

/// Resolve a stable action ID within the current match.
pub fn lookup(w: &World, id: &str) -> Option<u8> {
    definitions(w)?
        .actions
        .iter()
        .position(|a| a.id == id)
        .map(|i| i as u8)
}

fn account(w: &World, h: HouseId) -> Option<&Account> {
    w.mod_actions.as_ref()?.houses.get(usize::from(h.0))
}

/// Current custom currency balance.
pub fn resource(w: &World, h: HouseId, id: &str) -> Option<u32> {
    let i = definitions(w)?.resources.iter().position(|r| r.id == id)?;
    account(w, h)?.resources.get(i).copied()
}

/// Whether the issuer can currently use the action panel.
pub fn active_for(w: &World, h: HouseId) -> bool {
    // spec: S-0414 claims 5, 6, 11 and S-0213 claim 1.
    w.mod_actions.is_some()
        && upgrades::contending(w, h)
        && !w.is_defeated_locked(h)
        && !orders::blocked(w)
}

/// Whether the button belongs to this house or its selected object.
/// Affordability, power, cooldown and prerequisites do not hide buttons.
pub fn matches_source(w: &World, h: HouseId, action_id: u8, source: Option<ObjectId>) -> bool {
    if account(w, h).is_none() {
        return false;
    }
    let Some(binding) = w
        .rules()
        .action_catalog()
        .and_then(|c| c.resolved.get(usize::from(action_id)))
    else {
        return false;
    };
    match source {
        None => binding.actors.is_empty(),
        Some(id) => w.obj(id).is_some_and(|o| {
            o.owner == Some(h) && binding.actors.contains(&crate::econ::tech::type_of(o))
        }),
    }
}

/// Construct an order for the normal local, replay or network input path.
pub fn order(action_id: u8, source: Option<ObjectId>, target: ModTarget) -> Order {
    Order::ModAction {
        action_id,
        source,
        target,
    }
}

#[derive(Clone, Copy)]
enum Payment {
    Free,
    Credits(i32),
    Xp(u32),
    Resource(usize, u32),
}

/// All indices and balances are resolved before the first mutation. No
/// reference to the catalog is needed while executing the action.
struct Commit {
    payment: Payment,
    grant: Option<(usize, u32)>,
    usage: Option<Usage>,
    doctrine: bool,
    custom: bool,
    choice_offer: Option<u64>,
}

fn assess(w: &World, h: HouseId, id: u8, source: Option<ObjectId>) -> Option<(Status, Commit)> {
    let defs = definitions(w)?;
    let action = defs.actions.get(usize::from(id))?;
    let house = account(w, h)?;
    if !matches_source(w, h, id, source) {
        return None;
    }
    let usage = w.mod_actions.as_ref()?.usage(h, id, source);
    let cooldown = usage.remaining(w.tick, action);
    let charges = action.charges.map(|n| n.saturating_sub(usage.spent));
    let owned = house.owns(id);
    let currency = |name: &str| defs.resources.iter().position(|r| r.id == name);
    let (payment, price, balance) = match &action.cost {
        None => (Payment::Free, 0, 0),
        // spec: S-0404 claim 4 (spendable credits).
        Some(Cost::Credits(n)) => (
            Payment::Credits(i32::try_from(*n).ok()?),
            *n,
            production::available_credits(w, h).max(0) as u32,
        ),
        Some(Cost::Xp(n)) => (Payment::Xp(*n), *n, upgrades::account(w, h)?.xp),
        Some(Cost::Resource { id, amount }) => {
            let i = currency(id)?;
            (Payment::Resource(i, *amount), *amount, house.resources[i])
        }
    };
    // nocite: design #632: a grant must increase the post-payment balance.
    let mut full = false;
    let grant = if let Effect::Grant { id, amount } = &action.effect {
        let i = currency(id)?;
        let after = match payment {
            Payment::Resource(j, cost) if j == i => house.resources[i].saturating_sub(cost),
            _ => house.resources[i],
        };
        let next = after.saturating_add(*amount).min(defs.resources[i].cap);
        full = next == after;
        Some((i, next))
    } else {
        None
    };
    let reason = if !active_for(w, h) {
        Some("Inactive")
    } else if source.is_some_and(|o| !targeting::ready(w, h, o)) {
        Some("Source inactive")
    } else if owned {
        Some("Owned")
    } else if house.conflicts(defs, action) {
        Some("Exclusive branch")
    } else if !house.requirements_met(w, action) {
        Some("Requires doctrine")
    } else if charges == Some(0) {
        Some("No charges")
    } else if cooldown > 0 {
        Some("Cooldown")
    } else if balance < price {
        Some("Insufficient funds")
    } else if full {
        Some("Resource full")
    } else if action.target == TargetKind::SelfActor
        && matches!(action.effect, Effect::Heal { .. })
        && !effects::valid(w, h, id, source, ModTarget::SelfActor)
    {
        // nocite: design #632. For a live source the self-repair check
        // depends only on the issuer's own visible health.
        Some("Full health")
    } else {
        None
    };
    let status = Status {
        reason,
        cooldown,
        charges,
        owned,
        balance,
    };
    let usage = (action.cooldown_ticks > 0 || charges.is_some()).then_some(Usage {
        spent: usage.spent.saturating_add(u8::from(charges.is_some())),
        last: (action.cooldown_ticks > 0).then_some(w.tick as u32),
    });
    Some((
        status,
        Commit {
            payment,
            grant,
            usage,
            doctrine: action.kind == ActionKind::Doctrine,
            custom: matches!(action.effect, Effect::Custom),
            choice_offer: None,
        },
    ))
}

// nocite: design: #634 unavailable button status sentinel
const UNAVAILABLE: Status = Status {
    reason: Some("Unavailable"),
    cooldown: 0,
    charges: None,
    owned: false,
    balance: 0,
};

/// Shared pure gate verifying that `(h, action_id, offer_id)` names a live,
/// eligible, active, subscribed HUD choice card option (#634).
fn choice_offer_valid(w: &World, h: HouseId, action_id: u8, offer_id: u64) -> bool {
    if offer_id == 0 || crate::tick::ticks_run(w) <= 0 {
        return false;
    }
    let Some(action) = definitions(w).and_then(|d| d.actions.get(usize::from(action_id))) else {
        return false;
    };
    if !action.choice_only {
        return false;
    }
    let Some(hud) = w.mod_hud.as_deref() else {
        return false;
    };
    if offer_id > hud.last_offer_id {
        return false;
    }
    let Some((key, scope, offer)) = crate::mod_hud::find_choice(w, offer_id) else {
        return false;
    };
    let Some(bit) = crate::mod_hud::publisher_bit(key.publisher) else {
        return false;
    };
    if (hud.active_mask & hud.subscriber_mask & bit) == 0 {
        return false;
    }
    if offer.remaining == 0 || !offer.options.contains(&action_id) {
        return false;
    }
    if !crate::mod_hud::choice_eligible(w, scope) {
        return false;
    }
    match scope {
        crate::mod_hud::Scope::Public => true,
        crate::mod_hud::Scope::House(target_house) => target_house == h,
    }
}

/// Read the button state without probing placement or anyone else's orders.
/// Choice-only actions are never ready through the ordinary action panel.
pub fn status(w: &World, h: HouseId, action_id: u8, source: Option<ObjectId>) -> Status {
    if definitions(w)
        .and_then(|d| d.actions.get(usize::from(action_id)))
        .is_none_or(|a| a.choice_only)
    {
        return UNAVAILABLE;
    }
    let Some((mut status, _)) = assess(w, h, action_id, source) else {
        return UNAVAILABLE;
    };
    if status.reason.is_none() && !queue_available(w, h) {
        status.reason = Some("Pending");
    }
    status
}

/// Read the readiness state of one option on a live choice card (#634).
pub fn choice_status(w: &World, h: HouseId, action_id: u8, offer_id: u64) -> Status {
    if !choice_offer_valid(w, h, action_id, offer_id) {
        return UNAVAILABLE;
    }
    let Some((mut status, _)) = assess(w, h, action_id, None) else {
        return UNAVAILABLE;
    };
    if status.reason.is_none() && !queue_available(w, h) {
        status.reason = Some("Pending");
    }
    status
}

/// A plausible visible pick using the affiliation shown to the issuer.
/// Exact occupancy, claims, world limits and target effect checks stay private.
pub fn preview(
    w: &World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> bool {
    if let ModTarget::Choice { offer_id } = target {
        return source.is_none() && choice_status(w, h, action_id, offer_id).reason.is_none();
    }
    status(w, h, action_id, source).reason.is_none()
        && targeting::preview(w, h, action_id, source, target)
}

fn queue_available(w: &World, h: HouseId) -> bool {
    let Some(house) = w.houses.get(usize::from(h.0)) else {
        return false;
    };
    // spec: S-0213 claim 2. The single action limit also applies with the quirk off.
    (!w.rules().quirks.pending_order_limit || house.pending.len() < orders::PENDING_LIMIT)
        && !house
            .pending
            .iter()
            .any(|o| matches!(o, Order::ModAction { .. }))
}

fn authorize(
    w: &World,
    h: HouseId,
    id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> Option<Commit> {
    let action = definitions(w)?.actions.get(usize::from(id))?;
    let choice_offer = match target {
        ModTarget::Choice { offer_id } => {
            if source.is_some() || !choice_offer_valid(w, h, id, offer_id) {
                return None;
            }
            Some(offer_id)
        }
        _ => {
            if action.choice_only {
                return None;
            }
            None
        }
    };
    let (status, mut commit) = assess(w, h, id, source)?;
    commit.choice_offer = choice_offer;
    if status.reason.is_some() || !targeting::valid(w, h, id, source, target) {
        return None;
    }
    if let Some(o) = source
        && commit.usage.is_some()
    {
        let uses = &w.mod_actions.as_ref()?.sources;
        if uses.len() >= state::SOURCES && !uses.contains_key(&(o, id)) {
            return None;
        }
    }
    let effect_target = if choice_offer.is_some() {
        ModTarget::None
    } else {
        target
    };
    effects::valid(w, h, id, source, effect_target).then_some(commit)
}

pub(crate) fn admit(
    w: &World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> bool {
    w.mod_actions.is_some()
        && queue_available(w, h)
        && w.houses
            .iter()
            .filter(|house| {
                house
                    .pending
                    .iter()
                    .any(|o| matches!(o, Order::ModAction { .. }))
            })
            .take(PENDING)
            .count()
            < PENDING
        && authorize(w, h, action_id, source, target).is_some()
}

// spec: S-0203 claim 7 and S-0213 claim 3 (non-behaviour orders).
pub(crate) fn apply(
    w: &mut World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
) -> bool {
    let Some(commit) = authorize(w, h, action_id, source, target) else {
        return false;
    };
    if ((commit.custom || commit.choice_offer.is_some()) && !gameplay::wants_mod_action(w))
        || !effects::reserve(w, action_id)
    {
        return false;
    }
    // nocite: design #632, #634: after reservation, the debit, choice consumption,
    // use and event are irrevocable. Effects may destroy or capture the source.
    let i = usize::from(h.0);
    match commit.payment {
        Payment::Free => {}
        Payment::Credits(n) => production::pay(w, h, n),
        Payment::Xp(n) => upgrades::spend(w, h, n),
        Payment::Resource(j, n) => w.mod_actions.as_mut().unwrap().houses[i].resources[j] -= n,
    }
    let progress = w.mod_actions.as_mut().unwrap();
    let house = &mut progress.houses[i];
    if commit.doctrine {
        house.owned |= 1 << action_id;
    }
    if let Some(usage) = commit.usage {
        if let Some(o) = source {
            progress.sources.insert((o, action_id), usage);
        } else {
            house.globals.insert(action_id, usage);
        }
    }
    let choice_ev = commit.choice_offer.map(|offer_id| {
        crate::mod_hud::consume_choice(w, offer_id).expect("authorized choice offer exists")
    });
    gameplay::mod_action(w, h, action_id, source, target, choice_ev);
    let effect_target = if commit.choice_offer.is_some() {
        ModTarget::None
    } else {
        target
    };
    if let Some((j, next)) = commit.grant {
        w.mod_actions.as_mut().unwrap().houses[i].resources[j] = next;
    } else {
        effects::execute(w, h, action_id, source, effect_target);
    }
    true
}

pub(crate) fn validate(w: &World) -> Result<(), String> {
    if enabled(w) != w.mod_actions.is_some() {
        return Err("mod actions do not match rules or game mode".into());
    }
    if let Some(progress) = &w.mod_actions {
        budgets::validate(w)?;
        progress.validate(w, w.rules().action_catalog().unwrap())?;
    }
    let mut total = 0;
    for (i, house) in w.houses.iter().enumerate() {
        let mut pending = false;
        for o in &house.pending {
            if let Order::ModAction {
                action_id,
                source,
                target,
            } = *o
            {
                total += 1;
                if pending
                    || total > PENDING
                    || (w.rules().quirks.pending_order_limit
                        && house.pending.len() > orders::PENDING_LIMIT)
                    || authorize(w, HouseId(i as u8), action_id, source, target).is_none()
                {
                    return Err("invalid pending mod action".into());
                }
                pending = true;
            }
        }
    }
    Ok(())
}

// spec: S-0414 claim 22 (the same deduplicated hostile mobile kills as XP).
pub(crate) fn destroyed(w: &mut World, h: HouseId) {
    let Some(progress) = &mut w.mod_actions else {
        return;
    };
    let defs = &w.rules.as_deref().unwrap().action_catalog().unwrap().defs;
    let house = &mut progress.houses[usize::from(h.0)];
    for (balance, r) in house.resources.iter_mut().zip(&defs.resources) {
        *balance = balance.saturating_add(r.per_enemy_kill).min(r.cap);
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Modifier {
    Speed,
    Firepower,
    Discount,
}

// nocite: design #632: additive percentages including legacy offers, at most half.
pub(crate) fn percent(
    w: &World,
    h: HouseId,
    t: TypeRef,
    which: Modifier,
    legacy: Option<u8>,
) -> Option<u8> {
    let Some(house) = account(w, h) else {
        return legacy;
    };
    let catalog = w.rules().action_catalog()?;
    let mut total = legacy.unwrap_or_default();
    let mut mask = house.owned;
    while mask != 0 {
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        let action = catalog.defs.actions.get(i)?;
        let percent = match (which, &action.effect) {
            (Modifier::Speed, Effect::Speed { percent, .. })
            | (Modifier::Firepower, Effect::Firepower { percent, .. })
            | (Modifier::Discount, Effect::Discount { percent, .. }) => *percent,
            _ => continue,
        };
        let binding = &catalog.resolved[i];
        if binding.kind == Some(t.kind) || binding.types.contains(&t) {
            total = total.saturating_add(percent).min(50);
        }
    }
    (total > 0).then_some(total)
}
