//! Validate both decoded rules and catalogues constructed directly in Rust.
//! All diagnostics identify a field or array index without echoing user text.

use std::collections::{BTreeMap, BTreeSet};

use super::{Action, ActionKind, Actor, ActorKind, Cost, Effect, ModActions, Relation, TargetKind};
use crate::{schema::Ruleset, sim::Locomotor, validate::Problem};

// nocite: design: #632 prices and balance limits
const LIMIT: u32 = 1_000_000_000;

fn invalid(field: &str, message: &str) -> Problem {
    Problem {
        path: format!("sim.general.mod_actions.{field}"),
        message: message.to_owned(),
    }
}

// nocite: design: #632 stable identifiers for scripts and rules
fn valid_id(id: &str) -> bool {
    id.len() <= 32
        && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

fn printable(s: &str, limit: usize) -> bool {
    s.len() <= limit && s.bytes().all(|b| (b' '..=b'~').contains(&b))
}

// nocite: design: #632 panel label bounds
fn label(s: &str) -> bool {
    !s.is_empty() && printable(s, 32)
}

impl ActorKind {
    fn registry(self) -> &'static str {
        match self {
            Self::Vehicle => "vehicles",
            Self::Infantry => "infantry",
            Self::Aircraft => "aircraft",
            Self::Building => "buildings",
        }
    }
}

type Check = Result<(), &'static str>;

/// Index only the four usable registries once, even when many actions
/// reference the same large list. All names use exact registry spelling.
struct Context<'a> {
    rules: &'a Ruleset,
    registered: BTreeSet<(ActorKind, &'a str)>,
    caps: BTreeMap<&'a str, u32>,
    xp: Option<u16>,
}

impl Context<'_> {
    fn registered(&self, actor: &Actor) -> bool {
        !actor.type_name.is_empty()
            && self
                .registered
                .contains(&(actor.kind, actor.type_name.as_str()))
    }

    fn types(&self, types: &[Actor]) -> Check {
        let mut seen = BTreeSet::new();
        for ty in types {
            if !self.registered(ty) {
                return Err("unregistered type in the specified kind");
            }
            if !seen.insert(ty) {
                return Err("duplicate type in list");
            }
        }
        Ok(())
    }

    fn cost(&self, cost: &Cost) -> Check {
        let amount = match cost {
            Cost::Xp(_) if self.xp.is_none() => return Err("XP cost needs xp_per_kill"),
            Cost::Xp(n) | Cost::Credits(n) => *n,
            Cost::Resource { id, amount } => {
                let cap = self.caps.get(id.as_str()).ok_or("unknown cost resource")?;
                if amount > cap {
                    return Err("cost exceeds resource cap");
                }
                *amount
            }
        };
        if !(1..=LIMIT).contains(&amount) {
            return Err("cost must be 1 to 1000000000");
        }
        Ok(())
    }

    // nocite: design: #632 button presentation, scope and targeting
    fn action(&self, a: &Action) -> Check {
        if !label(&a.label) || a.tooltip.as_ref().is_some_and(|s| !printable(s, 128)) {
            return Err("expected printable ASCII label (1 to 32) and tooltip (up to 128)");
        }
        if let Some(icon) = &a.icon
            && (icon.len() != 10
                || icon
                    .iter()
                    .any(|row| row.len() != 12 || !row.bytes().all(|b| matches!(b, b'0' | b'1'))))
        {
            return Err("icon must have 10 rows of 12 binary digits");
        }
        if a.actors.len() > 16 || a.requires.len() > 8 {
            return Err("expected at most 16 actors and 8 prerequisites");
        }
        self.types(&a.actors)?;
        let global = a.actors.is_empty();
        // nocite: design: #634 choice-only actions are global, untargeted, and hotkey-free
        if a.choice_only && (!global || a.target != TargetKind::None || a.hotkey.is_some()) {
            return Err("choice_only actions must be global, untargeted, and have no hotkey");
        }
        if a.kind == ActionKind::Doctrine {
            if !global
                || a.target != TargetKind::None
                || a.charges.is_some()
                || a.cooldown_ticks != 0
            {
                return Err("doctrines are global and untargeted, without charges or cooldown");
            }
            if a.exclusive_group.as_deref().is_some_and(|id| !valid_id(id)) {
                return Err("invalid exclusive_group ID");
            }
        } else if a.exclusive_group.is_some() {
            return Err("only doctrines can have an exclusive_group");
        }
        if a.cooldown_ticks > 1_000_000 || a.charges == Some(0) {
            return Err("expected cooldown_ticks up to 1000000 and charges from 1 to 255");
        }
        if a.target == TargetKind::SelfActor && global {
            return Err("self requires an actor");
        }
        if a.relation.is_some() != (a.target == TargetKind::Unit) {
            return Err("relation is required only for unit targets");
        }
        let needs_range = !global && matches!(a.target, TargetKind::Cell | TargetKind::Unit);
        if a.range.is_some() != needs_range || a.range.is_some_and(|v| v > 512) {
            return Err("range from 0 to 512 is required only for actor cell or unit targets");
        }
        if let Some(cost) = &a.cost {
            self.cost(cost)?;
        }
        self.effect(a)
    }

    // nocite: design: #632 native effects and modifier limits
    fn effect(&self, a: &Action) -> Check {
        use TargetKind::{Cell, SelfActor, Unit};
        match &a.effect {
            Effect::Custom => {}
            Effect::Grant { id, amount } => {
                if a.target != TargetKind::None
                    || !self.caps.contains_key(id.as_str())
                    || !(1..=LIMIT).contains(amount)
                {
                    return Err(
                        "grant needs no target, a known resource and amount 1 to 1000000000",
                    );
                }
            }
            Effect::Heal { amount } => {
                if *amount <= 0
                    || !(a.target == SelfActor
                        || matches!(a.relation, Some(Relation::Own | Relation::Ally)))
                {
                    return Err("heal needs a positive amount and self or an own or allied unit");
                }
            }
            Effect::Reveal { radius } => {
                // spec: S-0409 claim 6 (supported sight shapes)
                if a.target != Cell || !(1..=10).contains(radius) {
                    return Err("reveal needs a cell and radius from 1 to 10");
                }
            }
            Effect::Weapon { name } => {
                if name.is_empty()
                    || !self.rules.sim.weapons.contains_key(name)
                    || !(a.target == Cell
                        || (a.target == Unit && a.relation == Some(Relation::Enemy)))
                {
                    return Err("weapon needs a registered sim weapon and a cell or enemy unit");
                }
            }
            Effect::Spawn { unit } => {
                if a.target != Cell
                    || !self.registered(unit)
                    || !matches!(unit.kind, ActorKind::Infantry | ActorKind::Vehicle)
                {
                    return Err("spawn needs a cell and registered infantry or vehicle type");
                }
            }
            Effect::Speed { types, percent }
            | Effect::Firepower { types, percent }
            | Effect::Discount { types, percent, .. } => {
                if a.kind != ActionKind::Doctrine || !(1..=50).contains(percent) {
                    return Err("a passive modifier requires a doctrine and 1 to 50 percent");
                }
                let whole_kind = matches!(a.effect, Effect::Discount { kind: Some(_), .. });
                if types.len() > 64 || types.is_empty() != whole_kind {
                    return Err("expected 1 to 64 types or, for a discount, only a kind");
                }
                self.types(types)?;
                if matches!(a.effect, Effect::Speed { .. })
                    && types.iter().any(|ty| {
                        ty.kind != ActorKind::Vehicle
                            || !matches!(
                                self.rules
                                    .sim
                                    .vehicles
                                    .get(&ty.type_name)
                                    .and_then(|u| u.locomotor),
                                Some(Locomotor::Drive | Locomotor::Hover)
                            )
                    })
                {
                    return Err("speed requires drive or hover vehicles");
                }
            }
        }
        Ok(())
    }
}

impl ModActions {
    /// Check bounds, references, prerequisite closure and compatibility.
    /// The simulation checks resolved locomotion, production and combat data
    /// when building its indexed rules.
    // nocite: design: #632 limit graph work before looking at any references
    pub fn validate(&self, rules: &Ruleset) -> Result<(), Problem> {
        if !(1..=64).contains(&self.actions.len()) {
            return Err(invalid("actions", "expected 1 to 64 actions"));
        }
        if self.resources.len() > 8 {
            return Err(invalid("resources", "expected at most 8 resources"));
        }
        let legacy = rules.sim.general.upgrades.as_ref().map(|u| u.xp_per_kill);
        let xp = self.xp_per_kill.or(legacy);
        if xp.is_some_and(|n| !(1..=999).contains(&n)) || (legacy.is_some() && xp != legacy) {
            return Err(invalid(
                "xp_per_kill",
                "expected 1 to 999, matching any legacy upgrades",
            ));
        }
        let mut caps = BTreeMap::new();
        for (i, r) in self.resources.iter().enumerate() {
            if !valid_id(&r.id) || !label(&r.label) || caps.insert(r.id.as_str(), r.cap).is_some() {
                return Err(invalid(
                    &format!("resources.{i}"),
                    "invalid or duplicate resource ID or invalid label",
                ));
            }
            if !(1..=LIMIT).contains(&r.cap) || r.initial > r.cap || r.per_enemy_kill > LIMIT {
                return Err(invalid(
                    &format!("resources.{i}"),
                    "expected cap 1 to 1000000000, initial up to cap and reward up to 1000000000",
                ));
            }
        }
        let mut registered = BTreeSet::new();
        for kind in [
            ActorKind::Vehicle,
            ActorKind::Infantry,
            ActorKind::Aircraft,
            ActorKind::Building,
        ] {
            if let Some(list) = rules.registries.get(kind.registry()) {
                registered.extend(list.iter().map(|name| (kind, name.as_str())));
            }
        }
        let cx = Context {
            rules,
            registered,
            caps,
            xp,
        };
        let mut ids = BTreeMap::new();
        let mut keys = BTreeSet::new();
        for (i, a) in self.actions.iter().enumerate() {
            let path = format!("actions.{i}");
            if !valid_id(&a.id) || ids.insert(a.id.as_str(), i).is_some() {
                return Err(invalid(&path, "invalid or duplicate action ID"));
            }
            if let Some(key) = &a.hotkey
                && (key.len() != 1 || !key.as_bytes()[0].is_ascii_lowercase() || !keys.insert(key))
            {
                return Err(invalid(&path, "expected a unique lowercase hotkey"));
            }
            cx.action(a).map_err(|why| invalid(&path, why))?;
        }
        self.validate_graph(&ids)
    }

    // nocite: design: #632 transitive closure over at most 64 compact IDs.
    // A diamond may share a parent. Count each ancestor once, including
    // the node itself when checking for incompatible exclusive groups.
    fn validate_graph(&self, ids: &BTreeMap<&str, usize>) -> Result<(), Problem> {
        let mut ancestors = vec![0u64; self.actions.len()];
        for (i, a) in self.actions.iter().enumerate() {
            let path = format!("actions.{i}.requires");
            for id in &a.requires {
                let Some(&j) = ids.get(id.as_str()) else {
                    return Err(invalid(&path, "unknown prerequisite"));
                };
                if self.actions[j].kind != ActionKind::Doctrine || ancestors[i] & (1 << j) != 0 {
                    return Err(invalid(&path, "expected distinct doctrine IDs"));
                }
                ancestors[i] |= 1 << j;
            }
        }
        for k in 0..ancestors.len() {
            let transitive = ancestors[k];
            for mask in &mut ancestors {
                if *mask & (1 << k) != 0 {
                    *mask |= transitive;
                }
            }
        }
        for (i, mask) in ancestors.into_iter().enumerate() {
            let path = format!("actions.{i}.requires");
            if mask & (1 << i) != 0 {
                return Err(invalid(&path, "cyclic prerequisites"));
            }
            let mut groups = BTreeSet::new();
            for (j, a) in self.actions.iter().enumerate() {
                if (i == j || mask & (1 << j) != 0)
                    && let Some(group) = &a.exclusive_group
                    && !groups.insert(group)
                {
                    return Err(invalid(&path, "incompatible exclusive doctrines"));
                }
            }
        }
        Ok(())
    }
}
