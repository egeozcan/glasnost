//! Standard skirmish doctrines and abilities, in canonical order (#632).
//! The schema and its limits are our own design. The resolved JSONC tree,
//! including presentation, contributes to the normal simulation hash.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod validate;

/// Serde may include an entire unknown key or variant name in an error.
/// Preserve normal diagnostics and their source spans.
// nocite: design: #632 bound diagnostics from untrusted rule layers
pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ModActions>, D::Error> {
    Option::<ModActions>::deserialize(d).map_err(|e| {
        if e.to_string().len() > 512 {
            serde::de::Error::custom(
                "sim.general.mod_actions contains an oversized invalid field or value",
            )
        } else {
            e
        }
    })
}

/// One optional catalogue. The index of each action is its compact order ID.
// nocite: design: #632 catalogue and XP limits
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModActions {
    /// XP per credited enemy mobile kill. May inherit the legacy upgrade rate.
    #[schemars(range(min = 1, max = 999))]
    pub xp_per_kill: Option<u16>,
    /// Complete ordered list of buttons.
    #[serde(deserialize_with = "bounded::<_, _, 1, 64>")]
    #[schemars(with = "Vec<Action>", length(min = 1, max = 64))]
    pub actions: Vec<Action>,
    /// Per-house currencies in balance order.
    #[serde(default, deserialize_with = "bounded::<_, _, 0, 8>")]
    #[schemars(with = "Vec<Resource>", length(max = 8))]
    pub resources: Vec<Resource>,
}

/// One currency. Rewards saturate at the cap.
// nocite: design: #632 resource limits
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    /// Stable currency ID.
    #[schemars(regex(pattern = "^[a-z][a-z0-9_-]{0,31}$"))]
    pub id: String,
    /// Printable name in the action panel.
    #[schemars(regex(pattern = "^[ -~]{1,32}$"))]
    pub label: String,
    /// Opening balance, at most the cap.
    #[serde(default)]
    #[schemars(range(max = 1000000000))]
    pub initial: u32,
    /// Largest possible balance.
    #[schemars(range(min = 1, max = 1000000000))]
    pub cap: u32,
    /// Reward on the same kills as XP.
    #[serde(default)]
    #[schemars(range(max = 1000000000))]
    pub per_enemy_kill: u32,
}

/// A once-only purchase or repeatable ability.
// nocite: design: #632 presentation, graph and use limits
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Action {
    /// Stable reference used by prerequisites and scripts.
    #[schemars(regex(pattern = "^[a-z][a-z0-9_-]{0,31}$"))]
    pub id: String,
    /// Printable button text.
    #[schemars(regex(pattern = "^[ -~]{1,32}$"))]
    pub label: String,
    /// Optional explanation in the panel.
    #[schemars(regex(pattern = "^[ -~]{0,128}$"))]
    pub tooltip: Option<String>,
    /// Monochrome bitmap, top row first, one character per pixel.
    #[serde(default, deserialize_with = "icon_rows")]
    #[schemars(schema_with = "icon_schema")]
    pub icon: Option<Vec<String>>,
    /// Unique single lowercase letter used while the panel has focus.
    #[schemars(regex(pattern = "^[a-z]$"))]
    pub hotkey: Option<String>,
    /// Only selectable through a scripted HUD choice card, never the action panel (#634).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub choice_only: bool,
    /// Purchase or ability.
    pub kind: ActionKind,
    /// Omit for a house button. Otherwise select one of these types.
    #[serde(
        default,
        deserialize_with = "bounded::<_, _, 1, 16>",
        skip_serializing_if = "Vec::is_empty"
    )]
    #[schemars(with = "Vec<Actor>", length(min = 1, max = 16))]
    pub actors: Vec<Actor>,
    /// All of these doctrines must be owned.
    #[serde(default, deserialize_with = "bounded::<_, _, 0, 8>")]
    #[schemars(with = "Vec<String>", length(max = 8))]
    pub requires: Vec<String>,
    /// At most one doctrine in this group may be purchased.
    #[schemars(regex(pattern = "^[a-z][a-z0-9_-]{0,31}$"))]
    pub exclusive_group: Option<String>,
    /// Omit for a free action.
    pub cost: Option<Cost>,
    /// Ticks between uses of the same ability by the same source.
    #[serde(default)]
    #[schemars(range(max = 1000000))]
    pub cooldown_ticks: u32,
    /// Lifetime uses per source. Omit for unlimited uses.
    #[schemars(range(min = 1, max = 255))]
    pub charges: Option<u8>,
    /// What the player picks.
    pub target: TargetKind,
    /// Required exactly for a unit target.
    pub relation: Option<Relation>,
    /// Whole cells, required for actors picking a unit or cell.
    #[schemars(range(max = 512))]
    pub range: Option<u16>,
    /// A single atomic effect.
    pub effect: Effect,
}

// nocite: design: #632 bound the bitmap before allocating its row vector
fn icon_rows<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    Ok(Option::<[String; 10]>::deserialize(d)?.map(Vec::from))
}

// nocite: design: #632 fixed HUD bitmap dimensions
fn icon_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["array", "null"],
        "minItems": 10, "maxItems": 10,
        "items": {"type": "string", "pattern": "^[01]{12}$"}
    })
}

/// A registered type in one of the four production registries (S-0004).
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    /// Registry to look up.
    pub kind: ActorKind,
    /// Exact registry spelling.
    #[serde(rename = "type")]
    #[schemars(length(min = 1))]
    pub type_name: String,
}

/// A mobile or building registry.
#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// Infantry.
    Infantry,
    /// Vehicle.
    Vehicle,
    /// Aircraft.
    Aircraft,
    /// Building.
    Building,
}

/// How a house acquires or uses a button.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// A once-per-house global purchase.
    Doctrine,
    /// A repeatable global or actor action.
    Ability,
}

/// The target variant carried by the order.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// No target.
    None,
    /// The source actor.
    #[serde(rename = "self")]
    SelfActor,
    /// A map cell.
    Cell,
    /// A mobile or building.
    Unit,
}

/// Target ownership from the issuing house's perspective.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    /// Issuing house.
    Own,
    /// Another allied house.
    Ally,
    /// Enemy house.
    Enemy,
}

/// A single currency and price.
// nocite: design: #632 cost limits
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Cost {
    /// Standard production credits.
    Credits(#[schemars(range(min = 1, max = 1000000000))] u32),
    /// House XP shared with upgrades.
    Xp(#[schemars(range(min = 1, max = 1000000000))] u32),
    /// A named currency.
    Resource {
        /// Resource ID.
        #[schemars(regex(pattern = "^[a-z][a-z0-9_-]{0,31}$"))]
        id: String,
        /// Balance required and spent.
        #[schemars(range(min = 1, max = 1000000000))]
        amount: u32,
    },
}

/// Exactly one effect per action. Every committed action can also notify Lua.
// nocite: design: #632 effect bounds and shapes
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    /// Increase vehicle travel.
    Speed {
        /// Drive or hover vehicle types.
        #[serde(deserialize_with = "bounded::<_, _, 1, 64>")]
        #[schemars(with = "Vec<Actor>", length(min = 1, max = 64))]
        types: Vec<Actor>,
        /// Whole percentage improvement.
        #[schemars(range(min = 1, max = 50))]
        percent: u8,
    },
    /// Increase positive shot damage.
    Firepower {
        /// Firing types.
        #[serde(deserialize_with = "bounded::<_, _, 1, 64>")]
        #[schemars(with = "Vec<Actor>", length(min = 1, max = 64))]
        types: Vec<Actor>,
        /// Whole percentage improvement.
        #[schemars(range(min = 1, max = 50))]
        percent: u8,
    },
    /// Lower production prices for listed types or one entire kind.
    Discount {
        /// Individual types. Omit when specifying a kind.
        #[serde(
            default,
            deserialize_with = "bounded::<_, _, 1, 64>",
            skip_serializing_if = "Vec::is_empty"
        )]
        #[schemars(with = "Vec<Actor>", length(min = 1, max = 64))]
        types: Vec<Actor>,
        /// Entire production kind, excluding buildings with free units.
        kind: Option<ActorKind>,
        /// Whole percentage reduction.
        #[schemars(range(min = 1, max = 50))]
        percent: u8,
    },
    /// Restore health to a damaged friendly object.
    Heal {
        /// Hit points before clamping to maximum health.
        #[schemars(range(min = 1, max = 2147483647))]
        amount: i32,
    },
    /// Reveal cells.
    Reveal {
        /// Sight radius in cells (S-0409 claim 6).
        // spec: S-0409 claim 6
        #[schemars(range(min = 1, max = 10))]
        radius: u8,
    },
    /// Trigger a supported weapon.
    Weapon {
        /// Exact name in sim.weapons.
        #[schemars(length(min = 1))]
        name: String,
    },
    /// Reinforce a ground cell.
    Spawn {
        /// Walking infantry or unrestricted drive vehicle.
        unit: Actor,
    },
    /// Credit a custom currency.
    Grant {
        /// Resource ID.
        #[schemars(regex(pattern = "^[a-z][a-z0-9_-]{0,31}$"))]
        id: String,
        /// Increase before applying the cap.
        #[schemars(range(min = 1, max = 1000000000))]
        amount: u32,
    },
    /// Broadcast the action to gameplay scripts with no native effect.
    Custom,
}

/// Reject oversized lists before allocating a typed copy or visiting elements
/// when the JSONC reader knows the count. Also bound streaming deserializers.
fn bounded<'de, D, T, const MIN: usize, const MAX: usize>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    use serde::de::{Error, SeqAccess, Visitor};
    use std::{fmt, marker::PhantomData};

    struct List<T, const MIN: usize, const MAX: usize>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>, const MIN: usize, const MAX: usize> Visitor<'de>
        for List<T, MIN, MAX>
    {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "an array of {MIN} to {MAX} items")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            if let Some(n) = seq.size_hint()
                && n > MAX
            {
                return Err(A::Error::invalid_length(n, &self));
            }
            let mut values = Vec::new();
            while let Some(value) = seq.next_element()? {
                if values.len() == MAX {
                    return Err(A::Error::invalid_length(MAX + 1, &self));
                }
                values.push(value);
            }
            if values.len() < MIN {
                return Err(A::Error::invalid_length(values.len(), &self));
            }
            Ok(values)
        }
    }

    d.deserialize_seq(List::<T, MIN, MAX>(PhantomData))
}
