//! Saved, authoritative state of mod actions (#632). All keys are compact
//! indices into the pinned rules or deterministic object IDs.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use glasnost_rules::mod_actions::{Action, ActionKind, ModActions};
use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use super::{catalog::Catalog, lookup};
use crate::econ::tech;
use crate::world::{HouseId, ObjectId, World};

// nocite: design #632: bounds of the action schema and HouseId.
const HOUSES: usize = 256;
// nocite: design #632: at most one action per ownership bit.
const ACTIONS: usize = u64::BITS as usize;
// nocite: design #632: maximum currencies per house.
const RESOURCES: usize = 8;
// nocite: design #632: a world-wide bound, independent of the number of houses.
pub(super) const SOURCES: usize = 4096;

/// Action progress for a standard skirmish. A captured object retains
/// its charges and cooldowns. Only doctrines and global uses follow a house.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    #[serde(deserialize_with = "bounded_vec::<_, _, HOUSES>")]
    pub(super) houses: Vec<Account>,
    #[serde(deserialize_with = "ordered_map::<_, _, SOURCES>")]
    pub(super) sources: BTreeMap<(ObjectId, u8), Usage>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Account {
    pub owned: u64,
    #[serde(deserialize_with = "bounded_vec::<_, _, RESOURCES>")]
    pub resources: Vec<u32>,
    #[serde(deserialize_with = "ordered_map::<_, _, ACTIONS>")]
    pub globals: BTreeMap<u8, Usage>,
}

impl Account {
    pub fn owns(&self, id: u8) -> bool {
        usize::from(id) < ACTIONS && self.owned & (1 << id) != 0
    }

    pub fn requirements_met(&self, w: &World, action: &Action) -> bool {
        action
            .requires
            .iter()
            .all(|id| lookup(w, id).is_some_and(|i| self.owns(i)))
    }

    pub fn conflicts(&self, defs: &ModActions, action: &Action) -> bool {
        action.exclusive_group.is_some()
            && defs.actions.iter().enumerate().any(|(i, other)| {
                self.owns(i as u8)
                    && other.id != action.id
                    && other.exclusive_group == action.exclusive_group
            })
    }
}

/// No entry for an unlimited ability outside its cooldown. Charges
/// persist after expiry, but old timestamps never survive a tick wrap.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub(super) struct Usage {
    pub spent: u8,
    pub last: Option<u32>,
}

impl Usage {
    // nocite: design #632: elapsed ticks use the simulation clock modulo 2^32.
    pub fn remaining(self, tick: i32, action: &Action) -> u32 {
        self.last.map_or(0, |t| {
            action
                .cooldown_ticks
                .saturating_sub((tick as u32).wrapping_sub(t))
        })
    }

    fn keep(&mut self, tick: i32, action: &Action) -> bool {
        if self.remaining(tick, action) == 0 {
            self.last = None;
        }
        self.spent != 0 || self.last.is_some()
    }

    fn valid(self, tick: i32, action: &Action) -> bool {
        action.kind == ActionKind::Ability
            && match action.charges {
                Some(limit) => (1..=limit).contains(&self.spent),
                None => self.spent == 0 && self.last.is_some(),
            }
            && (self.last.is_none() || self.remaining(tick, action) > 0)
    }
}

impl Progress {
    pub(super) fn new(defs: &ModActions, count: usize) -> Self {
        let house = Account {
            resources: defs.resources.iter().map(|r| r.initial).collect(),
            ..Account::default()
        };
        Self {
            houses: vec![house; count],
            ..Self::default()
        }
    }

    pub(super) fn usage(&self, h: HouseId, id: u8, source: Option<ObjectId>) -> Usage {
        match source {
            Some(o) => self.sources.get(&(o, id)),
            None => self.houses[usize::from(h.0)].globals.get(&id),
        }
        .copied()
        .unwrap_or_default()
    }

    pub(super) fn validate(&self, w: &World, catalog: &Catalog) -> Result<(), String> {
        let defs = &catalog.defs;
        if self.houses.len() != w.houses.len()
            || self.houses.len() > HOUSES
            || self.sources.len() > SOURCES
        {
            return Err("invalid mod action state size".into());
        }
        for house in &self.houses {
            if house.resources.len() != defs.resources.len()
                || house
                    .resources
                    .iter()
                    .zip(&defs.resources)
                    .any(|(&n, r)| n > r.cap)
            {
                return Err("invalid mod resource balance".into());
            }
            if house
                .owned
                .checked_shr(defs.actions.len() as u32)
                .unwrap_or(0)
                != 0
                || defs.actions.iter().enumerate().any(|(i, a)| {
                    house.owns(i as u8)
                        && (a.kind != ActionKind::Doctrine
                            || !house.requirements_met(w, a)
                            || house.conflicts(defs, a))
                })
            {
                return Err("invalid doctrine ownership".into());
            }
            for (&id, usage) in &house.globals {
                if !defs.actions.get(usize::from(id)).is_some_and(|a| {
                    a.actors.is_empty() && house.requirements_met(w, a) && usage.valid(w.tick, a)
                }) {
                    return Err("invalid global mod action use".into());
                }
            }
        }
        for (&(object, id), usage) in &self.sources {
            // Capture can leave the new owner without the prerequisites.
            let i = usize::from(id);
            if !defs.actions.get(i).is_some_and(|a| usage.valid(w.tick, a))
                || !w
                    .obj(object)
                    .is_some_and(|o| catalog.resolved[i].actors.contains(&tech::type_of(o)))
            {
                return Err("invalid object mod action use".into());
            }
        }
        Ok(())
    }
}

// spec: S-0203 (end of tick). Also called after script-side edits.
pub(super) fn maintain(w: &mut World) {
    let Some(progress) = w.mod_actions.as_mut() else {
        return;
    };
    let Some(catalog) = w.rules.as_deref().and_then(|r| r.action_catalog()) else {
        return;
    };
    let defs = &catalog.defs.actions;
    for house in &mut progress.houses {
        house
            .globals
            .retain(|&id, usage| usage.keep(w.tick, &defs[usize::from(id)]));
    }
    progress.sources.retain(|&(id, action), usage| {
        let i = usize::from(action);
        usage.keep(w.tick, &defs[i])
            && w.objects
                .get(&id)
                .is_some_and(|o| catalog.resolved[i].actors.contains(&tech::type_of(o)))
    });
}

// Never use a peer's declared count as an allocation size. Check it
// before reading even one nested element, and also bound streaming inputs.
fn bounded_vec<'de, D, T, const MAX: usize>(de: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Bounded<T, const N: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for Bounded<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {N} mod entries")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            if seq.size_hint().is_some_and(|n| n > N) {
                return Err(A::Error::custom("oversized mod action list"));
            }
            let mut out = Vec::new();
            while let Some(value) = seq.next_element()? {
                if out.len() == N {
                    return Err(A::Error::custom("oversized mod action list"));
                }
                out.push(value);
            }
            Ok(out)
        }
    }
    de.deserialize_seq(Bounded::<T, MAX>(PhantomData))
}

fn ordered_map<'de, D, K, const MAX: usize>(de: D) -> Result<BTreeMap<K, Usage>, D::Error>
where
    D: Deserializer<'de>,
    K: Ord + Deserialize<'de>,
{
    struct Ordered<K, const N: usize>(PhantomData<K>);
    impl<'de, K: Ord + Deserialize<'de>, const N: usize> Visitor<'de> for Ordered<K, N> {
        type Value = BTreeMap<K, Usage>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {N} ordered mod action uses")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            if map.size_hint().is_some_and(|n| n > N) {
                return Err(A::Error::custom("oversized mod action map"));
            }
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key()? {
                if out.len() == N || out.last_key_value().is_some_and(|(prev, _)| prev >= &key) {
                    return Err(A::Error::custom("invalid mod action map order or length"));
                }
                out.insert(key, map.next_value()?);
            }
            Ok(out)
        }
    }
    de.deserialize_map(Ordered::<K, MAX>(PhantomData))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_actions::{ModTarget, admit, apply, start, status, validate};
    use crate::rules::Kind;
    use crate::{objects, save, testkit, upgrades};
    use glasnost_rules::mod_actions::{Actor, ActorKind, Effect, Resource, TargetKind};

    const A: HouseId = HouseId(0);

    fn button(i: usize) -> Action {
        Action {
            id: format!("a{i}"),
            label: format!("Action {i}"),
            tooltip: None,
            icon: None,
            hotkey: None,
            choice_only: false,
            kind: ActionKind::Ability,
            actors: vec![Actor {
                kind: ActorKind::Vehicle,
                type_name: "CART".into(),
            }],
            requires: vec![],
            exclusive_group: None,
            cost: None,
            cooldown_ticks: 5,
            charges: Some(3),
            target: TargetKind::None,
            relation: None,
            range: None,
            effect: Effect::Grant {
                id: "fuel".into(),
                amount: 1,
            },
        }
    }

    fn world(actions: Vec<Action>) -> World {
        let mut r = testkit::ruleset();
        r.sim.general.mod_actions = Some(ModActions {
            xp_per_kill: None,
            actions,
            resources: vec![Resource {
                id: "fuel".into(),
                label: "Fuel".into(),
                initial: 0,
                cap: 6,
                per_enemy_kill: 1,
            }],
        });
        let mut w = testkit::game_with(&r, 32, 7);
        w.econ.end.active = true;
        w.tick = 8;
        upgrades::start(&mut w);
        start(&mut w);
        w
    }

    // nocite: design #632: maximal encoded values even in combinations
    // impossible for one catalog, including the save section's Option tag.
    #[test]
    fn maximal_encoding_is_bounded_and_round_trips() {
        let usage = Usage {
            spent: u8::MAX,
            last: Some(u32::MAX),
        };
        let house = Account {
            owned: u64::MAX,
            resources: vec![u32::MAX; RESOURCES],
            globals: (0..ACTIONS).map(|i| (i as u8, usage)).collect(),
        };
        let progress = Progress {
            houses: vec![house; HOUSES],
            sources: (0..SOURCES)
                .map(|i| ((ObjectId(u32::MAX - i as u32), 63), usage))
                .collect(),
        };
        let bytes = postcard::to_allocvec(&Some(&progress)).unwrap();
        assert!(bytes.len() <= 512 * 1024);
        let decoded: Option<Progress> = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(postcard::to_allocvec(&decoded).unwrap(), bytes);
        let mut oversized = progress;
        oversized.sources.insert((ObjectId(1), 0), usage);
        assert!(
            postcard::from_bytes::<Progress>(&postcard::to_allocvec(&oversized).unwrap()).is_err()
        );
    }

    // nocite: design #632: ordered postcard map keys, strict nested lengths.
    #[test]
    fn noncanonical_maps_and_oversized_vectors_are_refused() {
        let use_once = Usage {
            spent: 1,
            last: None,
        };
        for second in [1u8, 2] {
            // A sequence of key/value pairs and a map have the same postcard shape.
            let pairs = vec![(2u8, use_once), (second, use_once)];
            let house = (0u64, vec![0u32], pairs);
            let bytes = postcard::to_allocvec(&(vec![house], 0u8)).unwrap();
            assert!(postcard::from_bytes::<Progress>(&bytes).is_err());
            let pair = |i| ((ObjectId(1), i), use_once);
            let bytes = postcard::to_allocvec(&(0u8, vec![pair(2u8), pair(second)])).unwrap();
            assert!(postcard::from_bytes::<Progress>(&bytes).is_err());
        }
        let mut p = Progress {
            houses: vec![Account::default(); HOUSES + 1],
            ..Progress::default()
        };
        assert!(postcard::from_bytes::<Progress>(&postcard::to_allocvec(&p).unwrap()).is_err());
        p.houses.truncate(1);
        p.houses[0].resources = vec![0; RESOURCES + 1];
        assert!(postcard::from_bytes::<Progress>(&postcard::to_allocvec(&p).unwrap()).is_err());
        p.houses[0].resources.clear();
        p.houses[0].globals = (0..=ACTIONS).map(|i| (i as u8, use_once)).collect();
        assert!(postcard::from_bytes::<Progress>(&postcard::to_allocvec(&p).unwrap()).is_err());
    }

    // nocite: design #632: canonical ownership, currency and usage records.
    #[test]
    fn malformed_progress_fails_restore() {
        let doctrine = |i| Action {
            actors: vec![],
            kind: ActionKind::Doctrine,
            cooldown_ticks: 0,
            charges: None,
            ..button(i)
        };
        let mut branch = doctrine(1);
        branch.requires.push("a0".into());
        branch.exclusive_group = Some("group".into());
        let mut alt = doctrine(2);
        alt.exclusive_group = branch.exclusive_group.clone();
        let global = Action {
            actors: vec![],
            ..button(3)
        };
        let mut w = world(vec![doctrine(0), branch, alt, global, button(4)]);
        let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 0, 0), 0);
        let good = Usage {
            spent: 1,
            last: Some(w.tick as u32),
        };
        assert!(apply(&mut w, A, 3, None, ModTarget::None));
        assert!(apply(&mut w, A, 4, Some(cart), ModTarget::None));
        let restore =
            |world: &World| save::load(&save::save(world), w.rules_arc(), testkit::catalogue());
        restore(&w).unwrap();
        let reject = |f: &dyn Fn(&mut Progress)| {
            let mut bad = w.clone();
            f(bad.mod_actions.as_mut().unwrap());
            assert!(restore(&bad).is_err());
        };
        for mask in [2, 7, 8, 1 << 20] {
            reject(&|p| p.houses[0].owned = mask);
        }
        reject(&|p| p.houses.clear());
        reject(&|p| p.houses[0].resources[0] = 7);
        reject(&|p| p.houses[0].resources.clear());
        for usage in [
            Usage::default(),
            Usage { spent: 4, ..good },
            Usage {
                last: Some(3),
                ..good
            },
            Usage {
                last: Some(9),
                ..good
            },
        ] {
            reject(&|p| {
                p.houses[0].globals.insert(3, usage);
            });
            reject(&|p| {
                p.sources.insert((cart, 4), usage);
            });
        }
        reject(&|p| {
            p.houses[0].globals.insert(4, good);
        });
        reject(&|p| {
            p.sources.insert((cart, 3), good);
        });
        reject(&|p| {
            p.sources.insert((cart, 255), good);
        });
        reject(&|p| {
            p.sources.insert((ObjectId(w.next_id), 4), good);
        });
        let mut absent = w.clone();
        absent.mod_actions = None;
        assert!(restore(&absent).is_err());
    }

    // nocite: design #632: wrap-safe tick deltas, no empty use records.
    #[test]
    fn cooldown_expiry_is_exact_across_both_clock_boundaries() {
        let mut a = button(0);
        a.charges = None;
        let global = Action {
            id: "global".into(),
            actors: vec![],
            ..a.clone()
        };
        for tick in [i32::MAX - 2, -2] {
            let mut w = world(vec![a.clone(), global.clone()]);
            let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 0, 0), 0);
            w.tick = tick;
            w.orders_blocked_through = i32::MIN;
            assert!(apply(&mut w, A, 0, Some(cart), ModTarget::None));
            assert!(apply(&mut w, A, 1, None, ModTarget::None));
            for elapsed in 0..=5 {
                w.tick = tick.wrapping_add(elapsed);
                maintain(&mut w);
                assert_eq!(status(&w, A, 0, Some(cart)).cooldown, 5 - elapsed as u32);
                assert_eq!(status(&w, A, 1, None).cooldown, 5 - elapsed as u32);
                assert!(validate(&w).is_ok());
            }
            assert!(w.mod_actions.as_ref().unwrap().sources.is_empty());
            assert!(w.mod_actions.as_ref().unwrap().houses[0].globals.is_empty());
            assert!(apply(&mut w, A, 0, Some(cart), ModTarget::None));
        }
    }

    // nocite: design #632: a global sparse limit, independent of live count.
    #[test]
    fn full_source_table_allows_existing_entries_and_reclaims_stale_bindings() {
        let mut w = world((0..ACTIONS).map(button).collect());
        let at = testkit::mid(32, 0, 0);
        let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, at, 0);
        let ty = w.obj(cart).unwrap().type_index;
        let mut ids = vec![cart];
        for _ in 1..SOURCES / ACTIONS {
            ids.push(objects::create(&mut w, Kind::Vehicle, ty, Some(A)));
        }
        let new = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(32, 1, 0), 0);
        for &id in &ids {
            for i in 0..ACTIONS {
                w.mod_actions.as_mut().unwrap().sources.insert(
                    (id, i as u8),
                    Usage {
                        spent: 1,
                        last: None,
                    },
                );
            }
        }
        validate(&w).unwrap();
        let hash = save::state_hash(&w);
        assert!(!admit(&w, A, 0, Some(new), ModTarget::None));
        assert!(!apply(&mut w, A, 0, Some(new), ModTarget::None));
        assert_eq!(save::state_hash(&w), hash);
        assert!(apply(&mut w, A, 0, Some(cart), ModTarget::None));
        let other = w.rules().index_of(Kind::Vehicle, "BUGGY").unwrap();
        w.obj_mut(cart).unwrap().type_index = other;
        maintain(&mut w);
        assert_eq!(
            w.mod_actions.as_ref().unwrap().sources.len(),
            SOURCES - ACTIONS
        );
        assert!(apply(&mut w, A, 0, Some(new), ModTarget::None));
        validate(&w).unwrap();
    }
}
