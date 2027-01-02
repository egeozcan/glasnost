//! Declarative, bounded, deterministic mod HUD widgets and world-space
//! indicators (#634).
//!
//! Gameplay scripts publish typed records into per-publisher namespaces.
//! Presentation reads canonical [`World::mod_hud`] state through pure
//! read-only iterators; the simulation never depends on UI or Lua.

mod codec;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use glasnost_map::CellXY;
use serde::{Deserialize, Serialize};

use crate::deathmatch::Mode;
use crate::econ::victory;
use crate::gameplay::{self, ChoiceEvent};
use crate::upgrades;
use crate::world::{HouseId, ObjectId, World};

/// Maximum number of concurrent HUD publishers (matches gameplay `MAX_SCRIPTS`).
// nocite: design: #634 publisher cap matches gameplay script cap
pub const MAX_PUBLISHERS: usize = 4;

/// Bitmask covering all valid publisher bits (`0..MAX_PUBLISHERS`).
// nocite: design: #634 4-bit publisher bitmask
pub const MAX_PUBLISHER_MASK: u8 = (1u8 << MAX_PUBLISHERS) - 1;

/// Maximum UTF-8 byte length of a HUD record key (`^[a-z][a-z0-9_-]{0,23}$`).
// nocite: design: #634 bounded HUD record key length
pub const MAX_KEY_BYTES: usize = 24;

/// Maximum UTF-8 byte length of a HUD label (1..=48 printable ASCII with non-space).
// nocite: design: #634 bounded HUD label length
pub const MAX_LABEL_BYTES: usize = 48;

/// Maximum numeric value or cap for scores, resources, and unit bars.
// nocite: design: #634 numeric value bound
pub const MAX_VALUE: u32 = 1_000_000_000;

/// Minimum cap value for scores, resources, and unit bars.
// nocite: design: #634 positive cap bound
pub const MIN_CAP: u32 = 1;

/// Maximum tick duration for timers, pings, and choice offers.
// nocite: design: #634 tick duration bound
pub const MAX_TICKS: u32 = 1_000_000;

/// Minimum world-space ring radius in cells.
// nocite: design: #634 ring radius lower bound
pub const MIN_RING_RADIUS: u8 = 1;

/// Maximum world-space ring radius in cells.
// nocite: design: #634 ring radius upper bound
pub const MAX_RING_RADIUS: u8 = 25;

/// Maximum progress percentage on a world-space ring (`0..=100`).
// nocite: design: #634 ring progress percentage bound
pub const MAX_RING_PROGRESS: u8 = 100;

/// Minimum pip count on a unit badge (`1..=8`).
// nocite: design: #634 badge pip lower bound
pub const MIN_BADGE_PIPS: u8 = 1;

/// Maximum pip count on a unit badge (`1..=8`).
// nocite: design: #634 badge pip upper bound
pub const MAX_BADGE_PIPS: u8 = 8;

/// Minimum number of options on a choice card.
// nocite: design: #634 choice option count lower bound
pub const MIN_CHOICE_OPTIONS: usize = 2;

/// Maximum number of options on a choice card.
// nocite: design: #634 choice option count upper bound
pub const MAX_CHOICE_OPTIONS: usize = 4;

/// Maximum ordinary screen rows (`Objective | Score | Resource | Timer`) per publisher.
// nocite: design: #634 per-publisher screen row cap
pub const MAX_SCREEN_ROWS: usize = 16;

/// Maximum concurrent choice cards per publisher.
// nocite: design: #634 per-publisher choice card cap
pub const MAX_CHOICES: usize = 8;

/// Maximum world-space rings per publisher.
// nocite: design: #634 per-publisher world ring cap
pub const MAX_RINGS: usize = 4;

/// Maximum unit attachments (`Badge | Bar`) per publisher.
// nocite: design: #634 per-publisher unit attachment cap
pub const MAX_UNIT_ATTACHMENTS: usize = 16;

/// Maximum radar entries (`Marker | Ping`) per publisher.
// nocite: design: #634 per-publisher radar entry cap
pub const MAX_RADAR_ENTRIES: usize = 8;

/// Maximum total records owned by a single publisher (`16 + 8 + 4 + 16 + 8 = 52`).
// nocite: design: #634 per-publisher total record cap
pub const MAX_RECORDS_PER_PUBLISHER: usize =
    MAX_SCREEN_ROWS + MAX_CHOICES + MAX_RINGS + MAX_UNIT_ATTACHMENTS + MAX_RADAR_ENTRIES;

/// Maximum total HUD records across the entire match (`4 * 52 = 208`).
// nocite: design: #634 match-wide HUD record cap
pub const MAX_TOTAL_RECORDS: usize = MAX_PUBLISHERS * MAX_RECORDS_PER_PUBLISHER;

/// Maximum HUD commands accepted in a single script batch.
// nocite: design: #634 per-batch HUD command budget
pub const MAX_BATCH_OPS: usize = 64;

/// Maximum serialized byte length of the `MOD_HUD_BIT` save section.
// nocite: design: #634 bounded save section decode window
pub const MAX_HUD_SAVE_BYTES: usize = 64 * 1024;

/// Convert a zero-based publisher index into its single bit in the 4-bit masks.
pub fn publisher_bit(publisher: u8) -> Option<u8> {
    (usize::from(publisher) < MAX_PUBLISHERS).then(|| 1u8 << publisher)
}

/// Whether `s` is a valid HUD record key (`^[a-z][a-z0-9_-]{0,23}$`).
// nocite: design: #634 key syntax validation
pub fn valid_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_KEY_BYTES
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Whether `s` is a valid HUD label (1..=48 printable ASCII `0x20..=0x7E`,
/// containing at least one non-space byte).
// nocite: design: #634 label syntax validation
pub fn valid_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_LABEL_BYTES
        && s.bytes().all(|b| (0x20..=0x7E).contains(&b))
        && s.bytes().any(|b| b != b' ')
}

/// Canonical ordered key identifying one HUD record: `(publisher, id)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    /// Zero-based engine dispatch index of the publishing script (`0..4`).
    pub publisher: u8,
    /// Stable record key within the publisher's namespace.
    #[serde(deserialize_with = "codec::bounded_key")]
    pub id: String,
}

/// Visibility and choice-authority scope of a HUD record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    /// Visible to all players and observers; public choices go to the first contender.
    Public,
    /// Visible only to one player house; house choices are restricted to that house.
    House(HouseId),
}

/// Theme-resolved semantic color token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorToken {
    /// Highlight / primary accent.
    Accent,
    /// Positive / allied / success.
    Good,
    /// Caution / attention.
    Warning,
    /// Hazard / hostile / urgent.
    Danger,
    /// Neutral default.
    #[default]
    Neutral,
}

/// Engine-rendered icon token (no custom texture dependency).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconToken {
    /// Star / primary objective.
    Star,
    /// Flag / capture point or carrier.
    Flag,
    /// Shield / defense or buff.
    Shield,
    /// Bolt / power or charge.
    Bolt,
    /// Crate / supply or resource.
    Crate,
    /// Clock / timer or wave.
    Clock,
    /// Alert / warning or ping.
    Alert,
    /// Simple dot default.
    #[default]
    Dot,
}

/// Completion state of a checklist objective (`#631` shared type).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectiveStatus {
    /// Currently in progress.
    Active,
    /// Finished successfully.
    Complete,
    /// Missed or lost.
    Failed,
}

/// A single bounded checklist objective (`#631` shared interface).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Objective {
    /// Concise printable ASCII description.
    #[serde(deserialize_with = "codec::bounded_label")]
    pub label: String,
    /// Current completion state.
    pub status: ObjectiveStatus,
}

/// Timed public campaign transmission banner stored under `"mission_comms"` (`#631`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transmission {
    /// Declared transmission definition ID (`valid_key`).
    #[serde(deserialize_with = "codec::bounded_key")]
    pub id: String,
    /// Completed tick when posted (`0` when posted in `start`, else `ticks_run >= 1`).
    pub posted_tick: i32,
    /// Remaining ticks before expiry (`1..=MAX_TICKS` while live).
    pub remaining: u32,
}

/// Mission-specific HUD constraints enforced on publisher 0 (`#631`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionHudRules {
    /// Zero-based publisher index of the mission controller (`0`).
    pub publisher: u8,
    /// Declared public objective IDs (`1..=8`, none equal to `"mission_comms"`).
    pub objective_ids: BTreeSet<String>,
    /// Declared transmission definition IDs (`0..=16`).
    pub transmission_ids: BTreeSet<String>,
}

impl MissionHudRules {
    /// Screen row slots permanently reserved for mission objectives plus the
    /// single `"mission_comms"` transmission banner (`objectives.len() + 1`).
    pub fn reserved_rows(&self) -> usize {
        self.objective_ids.len().saturating_add(1)
    }

    /// Remaining generic `ScreenRow` capacity available to `game.hud.set`.
    pub fn generic_screen_row_limit(&self) -> usize {
        MAX_SCREEN_ROWS.saturating_sub(self.reserved_rows())
    }

    /// Whether `id` is reserved for mission objectives or `"mission_comms"`.
    pub fn is_reserved_key(&self, id: &str) -> bool {
        id == crate::mission::COMMS_KEY || self.objective_ids.contains(id)
    }
}

/// A live modal choice offer wired back to `Order::ModAction` with `ModTarget::Choice`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChoiceOffer {
    /// Strictly monotonic non-zero offer ID allocated by the engine.
    pub offer_id: u64,
    /// Card title.
    #[serde(deserialize_with = "codec::bounded_label")]
    pub label: String,
    /// Remaining ticks before expiry (`1..=MAX_TICKS` while live).
    pub remaining: u32,
    /// 2..=4 unique compact `choice_only` action indices in canonical order.
    #[serde(deserialize_with = "codec::bounded_options")]
    pub options: Vec<u8>,
}

// nocite: design: #634 five distinct per-publisher HUD quota categories
const CATEGORY_COUNT: usize = 5;

/// Per-publisher quota category for a HUD record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Category {
    /// `Objective | Score | Resource | Timer` (cap 16).
    ScreenRow = 0,
    /// `Choice` (cap 8).
    Choice = 1,
    /// `Ring` (cap 4).
    Ring = 2, // nocite: design: #634 category ordinal
    /// `Badge | Bar` (cap 16).
    UnitAttachment = 3, // nocite: design: #634 category ordinal
    /// `Marker | Ping` (cap 8).
    RadarEntry = 4, // nocite: design: #634 category ordinal
}

impl Category {
    /// Per-publisher limit for this category.
    pub const fn limit(self) -> usize {
        match self {
            Self::ScreenRow => MAX_SCREEN_ROWS,
            Self::Choice => MAX_CHOICES,
            Self::Ring => MAX_RINGS,
            Self::UnitAttachment => MAX_UNIT_ATTACHMENTS,
            Self::RadarEntry => MAX_RADAR_ENTRIES,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// Typed payload of a stored HUD record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordKind {
    /// Checklist item (`#631` shared type).
    Objective(Objective),
    /// Scoreboard or ticket progress row.
    Score {
        /// Row label.
        #[serde(deserialize_with = "codec::bounded_label")]
        label: String,
        /// Current score value (`0..=MAX_VALUE`, `<= cap` when capped).
        value: u32,
        /// Optional ticket cap (`1..=MAX_VALUE`).
        cap: Option<u32>,
        /// Optional associated player house.
        house: Option<HouseId>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Custom resource counter or bar.
    Resource {
        /// Row label.
        #[serde(deserialize_with = "codec::bounded_label")]
        label: String,
        /// Resource icon token.
        icon: IconToken,
        /// Current amount (`0..=MAX_VALUE`, `<= cap` when capped).
        value: u32,
        /// Optional maximum (`1..=MAX_VALUE`).
        cap: Option<u32>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Tick-backed countdown timer (remains at `0` until replaced or removed).
    Timer {
        /// Timer label.
        #[serde(deserialize_with = "codec::bounded_label")]
        label: String,
        /// Remaining ticks (`0..=MAX_TICKS`).
        remaining: u32,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Modal choice card.
    Choice(ChoiceOffer),
    /// World-space ground ring anchored to a usable cell.
    Ring {
        /// Center cell.
        cell: CellXY,
        /// Radius in cells (`1..=25`).
        radius: u8,
        /// Semantic color token.
        color: ColorToken,
        /// Optional progress arc (`0..=100`).
        progress: Option<u8>,
    },
    /// World-space icon/pip badge attached to a live mobile unit.
    Badge {
        /// Attached mobile unit.
        unit: ObjectId,
        /// Badge icon token.
        icon: IconToken,
        /// Optional pip count (`1..=8`).
        pips: Option<u8>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// World-space secondary bar attached to a live mobile unit.
    Bar {
        /// Attached mobile unit.
        unit: ObjectId,
        /// Current value (`0..=cap`).
        value: u32,
        /// Bar maximum (`1..=MAX_VALUE`).
        cap: u32,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Persistent minimap marker anchored to a usable cell.
    Marker {
        /// Anchor cell.
        cell: CellXY,
        /// Marker icon token.
        icon: IconToken,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Timed minimap alert ping anchored to a usable cell.
    Ping {
        /// Anchor cell.
        cell: CellXY,
        /// Ping icon token.
        icon: IconToken,
        /// Remaining ticks (`1..=MAX_TICKS` while live).
        remaining: u32,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Timed public campaign transmission banner (`#631`, variant 10 preserving `0..=9`).
    Transmission(Transmission),
}

impl RecordKind {
    /// Quota category of this record.
    pub const fn category(&self) -> Category {
        match self {
            Self::Objective(_)
            | Self::Score { .. }
            | Self::Resource { .. }
            | Self::Timer { .. }
            | Self::Transmission(_) => Category::ScreenRow,
            Self::Choice(_) => Category::Choice,
            Self::Ring { .. } => Category::Ring,
            Self::Badge { .. } | Self::Bar { .. } => Category::UnitAttachment,
            Self::Marker { .. } | Self::Ping { .. } => Category::RadarEntry,
        }
    }
}

/// One authoritative HUD record stored in [`State::records`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Visibility and choice-authority scope.
    pub scope: Scope,
    /// Record payload.
    pub kind: RecordKind,
}

/// Authoritative, persisted mod HUD state stored on [`World::mod_hud`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Bitmask of opted-in HUD publishers (`bits 0..4`).
    pub eligible_mask: u8,
    /// Bitmask of currently active (non-faulted) HUD publishers (subset of `eligible_mask`).
    pub active_mask: u8,
    /// Bitmask of opted-in HUD publishers subscribed to `EventKind::ModAction` (subset of `eligible_mask`).
    pub subscriber_mask: u8,
    /// Monotonic high-water mark for choice offer IDs (starts at `0`, never decrements).
    pub last_offer_id: u64,
    /// Authoritative HUD records ordered strictly by `(publisher, id)`.
    #[serde(deserialize_with = "codec::ordered_records")]
    pub records: BTreeMap<Key, Record>,
}

impl State {
    /// Construct initial HUD state for a match with the given publisher bitmasks.
    pub fn new(eligible_mask: u8, subscriber_mask: u8) -> Self {
        let eligible = eligible_mask & MAX_PUBLISHER_MASK;
        let subscriber = subscriber_mask & eligible;
        Self {
            eligible_mask: eligible,
            active_mask: eligible,
            subscriber_mask: subscriber,
            last_offer_id: 0,
            records: BTreeMap::new(),
        }
    }
}

/// Input payload for publishing or replacing a HUD record via [`stage_batch`].
/// Unlike [`RecordKind::Choice`], `Choice` inputs carry no `offer_id` because
/// the engine allocates it monotonically on stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordKindInput {
    /// Checklist item (`#631` shared type).
    Objective(Objective),
    /// Scoreboard or ticket progress row.
    Score {
        /// Row label.
        label: String,
        /// Current score value.
        value: u32,
        /// Optional cap.
        cap: Option<u32>,
        /// Optional associated player house.
        house: Option<HouseId>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Custom resource counter or bar.
    Resource {
        /// Row label.
        label: String,
        /// Resource icon token.
        icon: IconToken,
        /// Current amount.
        value: u32,
        /// Optional cap.
        cap: Option<u32>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Countdown timer (`1..=MAX_TICKS` on set).
    Timer {
        /// Timer label.
        label: String,
        /// Initial remaining ticks (`1..=MAX_TICKS`).
        remaining: u32,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Modal choice card (`offer_id` allocated by engine).
    Choice {
        /// Card title.
        label: String,
        /// Initial remaining ticks (`1..=MAX_TICKS`).
        remaining: u32,
        /// 2..=4 unique compact `choice_only` action indices.
        options: Vec<u8>,
    },
    /// World-space ground ring.
    Ring {
        /// Center cell.
        cell: CellXY,
        /// Radius in cells (`1..=25`).
        radius: u8,
        /// Semantic color token.
        color: ColorToken,
        /// Optional progress arc (`0..=100`).
        progress: Option<u8>,
    },
    /// World-space unit badge.
    Badge {
        /// Attached mobile unit.
        unit: ObjectId,
        /// Badge icon token.
        icon: IconToken,
        /// Optional pip count (`1..=8`).
        pips: Option<u8>,
        /// Semantic color token.
        color: ColorToken,
    },
    /// World-space unit bar.
    Bar {
        /// Attached mobile unit.
        unit: ObjectId,
        /// Current value (`0..=cap`).
        value: u32,
        /// Bar cap (`1..=MAX_VALUE`).
        cap: u32,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Persistent minimap marker.
    Marker {
        /// Anchor cell.
        cell: CellXY,
        /// Marker icon token.
        icon: IconToken,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Timed minimap ping (`1..=MAX_TICKS`).
    Ping {
        /// Anchor cell.
        cell: CellXY,
        /// Ping icon token.
        icon: IconToken,
        /// Initial remaining ticks (`1..=MAX_TICKS`).
        remaining: u32,
        /// Semantic color token.
        color: ColorToken,
    },
    /// Mission-only transmission payload (`#631`; only valid via [`HudOp::MissionTransmit`]).
    Transmission {
        /// Declared transmission definition ID.
        id: String,
        /// Initial remaining ticks (`1..=MAX_TICKS`).
        remaining: u32,
    },
}

/// One staged record input passed to [`HudOp::Set`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordInput {
    /// Visibility and choice-authority scope.
    pub scope: Scope,
    /// Record payload.
    pub kind: RecordKindInput,
}

/// One declarative HUD mutation command queued during a gameplay script batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HudOp {
    /// Insert or fully replace the record at `id`.
    Set {
        /// Stable key (`^[a-z][a-z0-9_-]{0,23}$`).
        id: String,
        /// Full replacement record.
        record: RecordInput,
    },
    /// Remove the record at `id` (idempotent if missing).
    Remove(String),
    /// Clear all non-reserved records owned by this publisher.
    Clear,
    /// Mission-only: update a declared public objective on publisher 0 (`#631`).
    MissionObjective {
        /// Declared objective ID (also stored as invariant label).
        id: String,
        /// New completion state.
        status: ObjectiveStatus,
    },
    /// Mission-only: post or replace the single public transmission slot (`#631`).
    MissionTransmit {
        /// Declared transmission definition ID.
        id: String,
        /// Display duration in ticks (`1..=MAX_TICKS`).
        ticks: u32,
    },
}

/// Why [`stage_batch`] rejected a publisher's HUD command batch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudBatchError {
    /// `World::mod_hud` is not enabled for this match.
    Disabled,
    /// Publisher index is out of range or not active in `active_mask`.
    InactivePublisher,
    /// More than [`MAX_BATCH_OPS`] HUD commands were queued in one batch.
    BatchLimitExceeded,
    /// Key failed [`valid_key`].
    InvalidKey,
    /// Label failed [`valid_label`].
    InvalidLabel,
    /// Scope or score house did not refer to a valid player house.
    InvalidScope,
    /// Numeric value, cap, tick count, radius, progress, or pip count out of range.
    InvalidRange,
    /// Cell anchor is not usable (`!w.cells.usable(cell)`).
    InvalidCell,
    /// Unit attachment does not reference a live mobile unit on the map.
    InvalidUnit,
    /// Publisher attempted to publish a choice without subscribing to `EventKind::ModAction`.
    UnsubscribedChoice,
    /// Match has no active `mod_actions` catalog required for choice cards.
    ModActionsUnavailable,
    /// Choice option list has wrong length, duplicate indices, or non-`choice_only` actions.
    InvalidChoiceOption,
    /// Publishing this record would exceed the per-publisher cap for its category.
    CategoryLimitExceeded(Category),
    /// `last_offer_id` reached `u64::MAX` and cannot allocate another offer ID.
    OfferIdOverflow,
    /// Generic `Set`/`Remove` targeted a mission-reserved objective or `mission_comms` key.
    ReservedKey,
    /// Mission-only HUD operation used outside a mission controller batch.
    MissionOnly,
    /// Mission objective or transmission ID is not declared for this mission.
    UnknownMissionId,
    /// More than one `MissionTransmit` was queued in a single batch.
    DuplicateTransmission,
}

impl fmt::Display for HudBatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => write!(f, "mod HUD is not enabled for this match"),
            Self::InactivePublisher => write!(f, "HUD publisher is inactive or out of range"),
            Self::BatchLimitExceeded => write!(f, "HUD batch command limit exceeded"),
            Self::InvalidKey => write!(f, "invalid HUD record key"),
            Self::InvalidLabel => write!(f, "invalid HUD label"),
            Self::InvalidScope => write!(f, "invalid HUD house scope"),
            Self::InvalidRange => write!(f, "HUD numeric field out of range"),
            Self::InvalidCell => write!(f, "HUD cell anchor is not usable"),
            Self::InvalidUnit => write!(f, "HUD unit handle is not a live mobile unit"),
            Self::UnsubscribedChoice => {
                write!(f, "choice publisher must subscribe to mod_action events")
            }
            Self::ModActionsUnavailable => write!(f, "choices require active mod_actions"),
            Self::InvalidChoiceOption => write!(f, "invalid choice card option list"),
            Self::CategoryLimitExceeded(_) => write!(f, "HUD category record limit exceeded"),
            Self::OfferIdOverflow => write!(f, "HUD choice offer ID counter exhausted"),
            Self::ReservedKey => {
                write!(f, "cannot mutate mission-reserved HUD key via generic HUD")
            }
            Self::MissionOnly => write!(f, "operation is restricted to a mission controller"),
            Self::UnknownMissionId => write!(f, "undeclared mission objective or transmission ID"),
            Self::DuplicateTransmission => {
                write!(f, "at most one mission transmission may be sent per batch")
            }
        }
    }
}

/// Validated, atomically committable HUD changes for a single publisher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedBatch {
    publisher: u8,
    records: BTreeMap<String, Record>,
    last_offer_id: u64,
}

impl StagedBatch {
    /// Zero-based publisher index that owns this staged batch.
    pub fn publisher(&self) -> u8 {
        self.publisher
    }

    /// Tentative `last_offer_id` after applying this batch.
    pub fn last_offer_id(&self) -> u64 {
        self.last_offer_id
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct CategoryCounts([usize; CATEGORY_COUNT]);

impl CategoryCounts {
    fn inc(&mut self, cat: Category) {
        self.0[cat.index()] += 1;
    }

    fn dec(&mut self, cat: Category) {
        self.0[cat.index()] = self.0[cat.index()].saturating_sub(1);
    }

    fn can_add(&self, cat: Category) -> bool {
        self.0[cat.index()] < cat.limit()
    }
}

fn validate_value_and_cap(value: u32, cap: Option<u32>) -> bool {
    if value > MAX_VALUE {
        return false;
    }
    match cap {
        Some(c) => (MIN_CAP..=MAX_VALUE).contains(&c) && value <= c,
        None => true,
    }
}

fn validate_choice_options(w: &World, options: &[u8]) -> Result<(), HudBatchError> {
    let Some(defs) = crate::mod_actions::definitions(w) else {
        return Err(HudBatchError::ModActionsUnavailable);
    };
    if !(MIN_CHOICE_OPTIONS..=MAX_CHOICE_OPTIONS).contains(&options.len()) {
        return Err(HudBatchError::InvalidChoiceOption);
    }
    let mut seen = 0u64;
    for &opt in options {
        let Some(action) = defs.actions.get(usize::from(opt)) else {
            return Err(HudBatchError::InvalidChoiceOption);
        };
        if !action.choice_only {
            return Err(HudBatchError::InvalidChoiceOption);
        }
        let bit = 1u64 << opt;
        if seen & bit != 0 {
            return Err(HudBatchError::InvalidChoiceOption);
        }
        seen |= bit;
    }
    Ok(())
}

/// Whether `scope` is currently eligible to hold or receive a live choice card.
///
/// Enforced uniformly across publish, prune, save validation, and choice
/// authorization/status.
// nocite: design: #634 uniform choice eligibility gate
pub fn choice_eligible(w: &World, scope: Scope) -> bool {
    if !w.econ.end.active
        || w.econ.settings.mode != Mode::Standard
        || victory::ended(w)
        || w.econ.end.committed
        || w.econ.end.finished
    {
        return false;
    }
    match scope {
        Scope::House(h) => upgrades::contending(w, h) && !w.is_defeated_locked(h),
        Scope::Public => (0..w.houses.len()).any(|i| {
            let h = HouseId(i as u8);
            upgrades::contending(w, h) && !w.is_defeated_locked(h)
        }),
    }
}

/// Validate and stage a batch of HUD operations for `publisher` without
/// mutating [`World`].
///
/// Category caps are checked in command order at every step after accounting
/// for replacements and removals. If a structurally valid `Choice` targets an
/// ineligible recipient or ending match, any prior record at that key is
/// removed and nothing is published without faulting or allocating an offer ID.
// nocite: design: #634 atomic batch staging without World clone
pub fn stage_batch(w: &World, publisher: u8, ops: &[HudOp]) -> Result<StagedBatch, HudBatchError> {
    stage_batch_with_mission(w, publisher, ops, None)
}

/// Validate and stage a batch of HUD operations for `publisher` without
/// mutating [`World`], enforcing optional mission reserved keys and
/// screen-row capacity (`#631`).
// nocite: design #631 mission-aware atomic HUD batch staging
pub fn stage_batch_with_mission(
    w: &World,
    publisher: u8,
    ops: &[HudOp],
    mission: Option<&MissionHudRules>,
) -> Result<StagedBatch, HudBatchError> {
    let Some(bit) = publisher_bit(publisher) else {
        return Err(HudBatchError::InactivePublisher);
    };
    let Some(hud) = w.mod_hud.as_deref() else {
        return Err(HudBatchError::Disabled);
    };
    if hud.active_mask & bit == 0 {
        return Err(HudBatchError::InactivePublisher);
    }
    if ops.len() > MAX_BATCH_OPS {
        return Err(HudBatchError::BatchLimitExceeded);
    }

    let mission_rules = mission.filter(|m| m.publisher == publisher);
    let generic_screen_row_limit =
        mission_rules.map_or(MAX_SCREEN_ROWS, MissionHudRules::generic_screen_row_limit);

    let mut mine = BTreeMap::new();
    let mut counts = CategoryCounts::default();
    let mut generic_screen_rows: usize = 0;
    for (key, record) in &hud.records {
        if key.publisher == publisher {
            let cat = record.kind.category();
            counts.inc(cat);
            if cat == Category::ScreenRow
                && !mission_rules.is_some_and(|m| m.is_reserved_key(&key.id))
            {
                generic_screen_rows += 1;
            }
            mine.insert(key.id.clone(), record.clone());
        }
    }
    let mut last_offer_id = hud.last_offer_id;
    let is_subscriber = hud.subscriber_mask & bit != 0;
    let mut sent_transmission = false;

    for op in ops {
        match op {
            HudOp::Clear => {
                if let Some(rules) = mission_rules {
                    mine.retain(|id, _| rules.is_reserved_key(id));
                    counts = CategoryCounts::default();
                    for record in mine.values() {
                        counts.inc(record.kind.category());
                    }
                    generic_screen_rows = 0;
                } else {
                    mine.clear();
                    counts = CategoryCounts::default();
                    generic_screen_rows = 0;
                }
            }
            HudOp::Remove(id) => {
                if !valid_key(id) {
                    return Err(HudBatchError::InvalidKey);
                }
                if mission_rules.is_some_and(|r| r.is_reserved_key(id)) {
                    return Err(HudBatchError::ReservedKey);
                }
                if let Some(prev) = mine.remove(id) {
                    let prev_cat = prev.kind.category();
                    counts.dec(prev_cat);
                    if prev_cat == Category::ScreenRow {
                        generic_screen_rows = generic_screen_rows.saturating_sub(1);
                    }
                }
            }
            HudOp::MissionObjective { id, status } => {
                let Some(rules) = mission_rules else {
                    return Err(HudBatchError::MissionOnly);
                };
                if !valid_key(id) {
                    return Err(HudBatchError::InvalidKey);
                }
                if !rules.objective_ids.contains(id) {
                    return Err(HudBatchError::UnknownMissionId);
                }
                let rec = Record {
                    scope: Scope::Public,
                    kind: RecordKind::Objective(Objective {
                        label: id.clone(),
                        status: *status,
                    }),
                };
                let replacing_same = mine
                    .get(id)
                    .is_some_and(|prev| prev.kind.category() == Category::ScreenRow);
                if !replacing_same && !counts.can_add(Category::ScreenRow) {
                    return Err(HudBatchError::CategoryLimitExceeded(Category::ScreenRow));
                }
                if let Some(prev) = mine.insert(id.clone(), rec) {
                    counts.dec(prev.kind.category());
                }
                counts.inc(Category::ScreenRow);
            }
            HudOp::MissionTransmit { id, ticks } => {
                let Some(rules) = mission_rules else {
                    return Err(HudBatchError::MissionOnly);
                };
                if sent_transmission {
                    return Err(HudBatchError::DuplicateTransmission);
                }
                if !valid_key(id) {
                    return Err(HudBatchError::InvalidKey);
                }
                if !rules.transmission_ids.contains(id) {
                    return Err(HudBatchError::UnknownMissionId);
                }
                if !(1..=MAX_TICKS).contains(ticks) {
                    return Err(HudBatchError::InvalidRange);
                }
                sent_transmission = true;
                let posted_tick = crate::tick::ticks_run(w);
                let slot_key = crate::mission::COMMS_KEY.to_owned();
                let rec = Record {
                    scope: Scope::Public,
                    kind: RecordKind::Transmission(Transmission {
                        id: id.clone(),
                        posted_tick,
                        remaining: *ticks,
                    }),
                };
                let replacing_same = mine
                    .get(&slot_key)
                    .is_some_and(|prev| prev.kind.category() == Category::ScreenRow);
                if !replacing_same && !counts.can_add(Category::ScreenRow) {
                    return Err(HudBatchError::CategoryLimitExceeded(Category::ScreenRow));
                }
                if let Some(prev) = mine.insert(slot_key, rec) {
                    counts.dec(prev.kind.category());
                }
                counts.inc(Category::ScreenRow);
            }
            HudOp::Set { id, record } => {
                if !valid_key(id) {
                    return Err(HudBatchError::InvalidKey);
                }
                if mission_rules.is_some_and(|r| r.is_reserved_key(id)) {
                    return Err(HudBatchError::ReservedKey);
                }
                if let Scope::House(h) = record.scope
                    && !gameplay::valid_player_house(w, h)
                {
                    return Err(HudBatchError::InvalidScope);
                }
                let built: Option<RecordKind> = match &record.kind {
                    RecordKindInput::Objective(obj) => {
                        if !valid_label(&obj.label) {
                            return Err(HudBatchError::InvalidLabel);
                        }
                        Some(RecordKind::Objective(obj.clone()))
                    }
                    RecordKindInput::Score {
                        label,
                        value,
                        cap,
                        house,
                        color,
                    } => {
                        if !valid_label(label) {
                            return Err(HudBatchError::InvalidLabel);
                        }
                        if !validate_value_and_cap(*value, *cap) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        if let Some(h) = *house
                            && !gameplay::valid_player_house(w, h)
                        {
                            return Err(HudBatchError::InvalidScope);
                        }
                        Some(RecordKind::Score {
                            label: label.clone(),
                            value: *value,
                            cap: *cap,
                            house: *house,
                            color: *color,
                        })
                    }
                    RecordKindInput::Resource {
                        label,
                        icon,
                        value,
                        cap,
                        color,
                    } => {
                        if !valid_label(label) {
                            return Err(HudBatchError::InvalidLabel);
                        }
                        if !validate_value_and_cap(*value, *cap) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        Some(RecordKind::Resource {
                            label: label.clone(),
                            icon: *icon,
                            value: *value,
                            cap: *cap,
                            color: *color,
                        })
                    }
                    RecordKindInput::Timer {
                        label,
                        remaining,
                        color,
                    } => {
                        if !valid_label(label) {
                            return Err(HudBatchError::InvalidLabel);
                        }
                        if !(1..=MAX_TICKS).contains(remaining) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        Some(RecordKind::Timer {
                            label: label.clone(),
                            remaining: *remaining,
                            color: *color,
                        })
                    }
                    RecordKindInput::Choice {
                        label,
                        remaining,
                        options,
                    } => {
                        if !is_subscriber {
                            return Err(HudBatchError::UnsubscribedChoice);
                        }
                        validate_choice_options(w, options)?;
                        if !valid_label(label) {
                            return Err(HudBatchError::InvalidLabel);
                        }
                        if !(1..=MAX_TICKS).contains(remaining) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        if !choice_eligible(w, record.scope) {
                            None
                        } else {
                            let replacing_same = mine
                                .get(id)
                                .is_some_and(|prev| prev.kind.category() == Category::Choice);
                            if !replacing_same && !counts.can_add(Category::Choice) {
                                return Err(HudBatchError::CategoryLimitExceeded(Category::Choice));
                            }
                            last_offer_id = last_offer_id
                                .checked_add(1)
                                .ok_or(HudBatchError::OfferIdOverflow)?;
                            Some(RecordKind::Choice(ChoiceOffer {
                                offer_id: last_offer_id,
                                label: label.clone(),
                                remaining: *remaining,
                                options: options.clone(),
                            }))
                        }
                    }
                    RecordKindInput::Ring {
                        cell,
                        radius,
                        color,
                        progress,
                    } => {
                        if !w.cells.usable(*cell) {
                            return Err(HudBatchError::InvalidCell);
                        }
                        if !(MIN_RING_RADIUS..=MAX_RING_RADIUS).contains(radius)
                            || progress.is_some_and(|p| p > MAX_RING_PROGRESS)
                        {
                            return Err(HudBatchError::InvalidRange);
                        }
                        Some(RecordKind::Ring {
                            cell: *cell,
                            radius: *radius,
                            color: *color,
                            progress: *progress,
                        })
                    }
                    RecordKindInput::Badge {
                        unit,
                        icon,
                        pips,
                        color,
                    } => {
                        if gameplay::live_unit(w, *unit).is_none() {
                            return Err(HudBatchError::InvalidUnit);
                        }
                        if pips.is_some_and(|p| !(MIN_BADGE_PIPS..=MAX_BADGE_PIPS).contains(&p)) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        Some(RecordKind::Badge {
                            unit: *unit,
                            icon: *icon,
                            pips: *pips,
                            color: *color,
                        })
                    }
                    RecordKindInput::Bar {
                        unit,
                        value,
                        cap,
                        color,
                    } => {
                        if gameplay::live_unit(w, *unit).is_none() {
                            return Err(HudBatchError::InvalidUnit);
                        }
                        if !validate_value_and_cap(*value, Some(*cap)) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        Some(RecordKind::Bar {
                            unit: *unit,
                            value: *value,
                            cap: *cap,
                            color: *color,
                        })
                    }
                    RecordKindInput::Marker { cell, icon, color } => {
                        if !w.cells.usable(*cell) {
                            return Err(HudBatchError::InvalidCell);
                        }
                        Some(RecordKind::Marker {
                            cell: *cell,
                            icon: *icon,
                            color: *color,
                        })
                    }
                    RecordKindInput::Ping {
                        cell,
                        icon,
                        remaining,
                        color,
                    } => {
                        if !w.cells.usable(*cell) {
                            return Err(HudBatchError::InvalidCell);
                        }
                        if !(1..=MAX_TICKS).contains(remaining) {
                            return Err(HudBatchError::InvalidRange);
                        }
                        Some(RecordKind::Ping {
                            cell: *cell,
                            icon: *icon,
                            remaining: *remaining,
                            color: *color,
                        })
                    }
                    RecordKindInput::Transmission { .. } => {
                        return Err(HudBatchError::MissionOnly);
                    }
                };

                match built {
                    None => {
                        if let Some(prev) = mine.remove(id) {
                            let prev_cat = prev.kind.category();
                            counts.dec(prev_cat);
                            if prev_cat == Category::ScreenRow {
                                generic_screen_rows = generic_screen_rows.saturating_sub(1);
                            }
                        }
                    }
                    Some(kind) => {
                        let new_cat = kind.category();
                        let replacing_same = mine
                            .get(id)
                            .is_some_and(|prev| prev.kind.category() == new_cat);
                        if new_cat == Category::ScreenRow {
                            if !replacing_same
                                && (generic_screen_rows >= generic_screen_row_limit
                                    || !counts.can_add(Category::ScreenRow))
                            {
                                return Err(HudBatchError::CategoryLimitExceeded(
                                    Category::ScreenRow,
                                ));
                            }
                        } else if !replacing_same && !counts.can_add(new_cat) {
                            return Err(HudBatchError::CategoryLimitExceeded(new_cat));
                        }
                        if let Some(prev) = mine.insert(
                            id.clone(),
                            Record {
                                scope: record.scope,
                                kind,
                            },
                        ) {
                            let prev_cat = prev.kind.category();
                            counts.dec(prev_cat);
                            if prev_cat == Category::ScreenRow {
                                generic_screen_rows = generic_screen_rows.saturating_sub(1);
                            }
                        }
                        counts.inc(new_cat);
                        if new_cat == Category::ScreenRow {
                            generic_screen_rows += 1;
                        }
                    }
                }
            }
        }
    }

    Ok(StagedBatch {
        publisher,
        records: mine,
        last_offer_id,
    })
}

/// Atomically apply a previously validated [`StagedBatch`] and immediately
/// prune any references invalidated by earlier mutations in the same commit
/// (without rewinding `last_offer_id`).
// nocite: design: #634 atomic HUD commit followed by reference pruning
pub fn commit_batch(w: &mut World, staged: StagedBatch) {
    if let Some(hud) = w.mod_hud.as_deref_mut() {
        let publisher = staged.publisher;
        hud.records.retain(|k, _| k.publisher != publisher);
        for (id, record) in staged.records {
            hud.records.insert(Key { publisher, id }, record);
        }
        hud.last_offer_id = staged.last_offer_id;
    }
    prune(w);
}

/// Disable a faulted publisher and retire all of its HUD records while
/// retaining `last_offer_id`.
// nocite: design: #634 fault isolation removes only faulted publisher records
pub fn fault_publisher(w: &mut World, publisher: u8) {
    let Some(bit) = publisher_bit(publisher) else {
        return;
    };
    let Some(hud) = w.mod_hud.as_deref_mut() else {
        return;
    };
    hud.active_mask &= !bit;
    hud.records.retain(|k, _| k.publisher != publisher);
}

/// Age timed HUD records at the end of each simulation step (except the
/// opening step where pre-step `ticks_run(w) == 0`), then prune stale
/// world references and ineligible offers.
// nocite: design: #634 tick-backed HUD aging and pruning
pub fn end_tick(w: &mut World, opening: bool) {
    if w.mod_hud.is_none() {
        return;
    }
    if !opening && let Some(hud) = w.mod_hud.as_deref_mut() {
        hud.records.retain(|_, record| match &mut record.kind {
            RecordKind::Timer { remaining, .. } => {
                *remaining = remaining.saturating_sub(1);
                true
            }
            RecordKind::Ping { remaining, .. } => {
                *remaining = remaining.saturating_sub(1);
                *remaining > 0
            }
            RecordKind::Choice(offer) => {
                offer.remaining = offer.remaining.saturating_sub(1);
                offer.remaining > 0
            }
            RecordKind::Transmission(tx) => {
                tx.remaining = tx.remaining.saturating_sub(1);
                tx.remaining > 0
            }
            _ => true,
        });
    }
    prune(w);
}

/// Remove HUD records whose unit attachment is no longer live on the map,
/// whose cell anchor is no longer usable, or whose choice offer is no longer
/// eligible or backed by an active subscribed publisher.
// nocite: design: #634 prune dangling world and choice references
pub fn prune(w: &mut World) {
    let Some(hud) = w.mod_hud.as_deref() else {
        return;
    };
    let has_actions = w.mod_actions.is_some();
    let active_mask = hud.active_mask;
    let choice_mask = hud.active_mask & hud.subscriber_mask;
    let mut drop_keys = Vec::new();
    for (key, record) in &hud.records {
        let Some(bit) = publisher_bit(key.publisher) else {
            drop_keys.push(key.clone());
            continue;
        };
        if active_mask & bit == 0 {
            drop_keys.push(key.clone());
            continue;
        }
        let keep = match &record.kind {
            RecordKind::Badge { unit, .. } | RecordKind::Bar { unit, .. } => {
                gameplay::live_unit(w, *unit).is_some()
            }
            RecordKind::Ring { cell, .. }
            | RecordKind::Marker { cell, .. }
            | RecordKind::Ping { cell, .. } => w.cells.usable(*cell),
            RecordKind::Choice(offer) => {
                has_actions
                    && (choice_mask & bit != 0)
                    && offer.remaining > 0
                    && choice_eligible(w, record.scope)
            }
            RecordKind::Objective(_)
            | RecordKind::Score { .. }
            | RecordKind::Resource { .. }
            | RecordKind::Timer { .. } => true,
            RecordKind::Transmission(tx) => tx.remaining > 0,
        };
        if !keep {
            drop_keys.push(key.clone());
        }
    }
    if !drop_keys.is_empty()
        && let Some(hud) = w.mod_hud.as_deref_mut()
    {
        for key in drop_keys {
            hud.records.remove(&key);
        }
    }
}

/// Locate a live choice offer by its unique monotonic `offer_id`.
pub fn find_choice(w: &World, offer_id: u64) -> Option<(&Key, Scope, &ChoiceOffer)> {
    if offer_id == 0 {
        return None;
    }
    let hud = w.mod_hud.as_deref()?;
    hud.records
        .iter()
        .find_map(|(key, record)| match &record.kind {
            RecordKind::Choice(offer) if offer.offer_id == offer_id => {
                Some((key, record.scope, offer))
            }
            _ => None,
        })
}

/// Consume the entire choice card identified by `offer_id`, returning its
/// fixed-size [`ChoiceEvent`] snapshot captured before removal.
pub fn consume_choice(w: &mut World, offer_id: u64) -> Option<ChoiceEvent> {
    if offer_id == 0 {
        return None;
    }
    let key = find_choice(w, offer_id)?.0.clone();
    let hud = w.mod_hud.as_deref_mut()?;
    let removed = hud.records.remove(&key)?;
    debug_assert!(matches!(removed.kind, RecordKind::Choice(ref o) if o.offer_id == offer_id));
    Some(ChoiceEvent::new(key.publisher, &key.id))
}

/// Ordered read-only view of all authoritative HUD records in `(publisher, id)` order.
pub fn records(w: &World) -> impl Iterator<Item = (&Key, &Record)> {
    w.mod_hud
        .as_deref()
        .into_iter()
        .flat_map(|hud| hud.records.iter())
}

/// Ordered read-only view of all objective rows (`#631` shared interface),
/// independent of Lua or UI presentation.
pub fn objectives(w: &World) -> impl Iterator<Item = (&Key, Scope, &Objective)> {
    records(w).filter_map(|(key, record)| match &record.kind {
        RecordKind::Objective(obj) => Some((key, record.scope, obj)),
        _ => None,
    })
}

/// Active public campaign transmission on `publisher`, if any (`#631`).
pub fn transmission(w: &World, publisher: u8) -> Option<&Transmission> {
    let hud = w.mod_hud.as_deref()?;
    let key = Key {
        publisher,
        id: crate::mission::COMMS_KEY.to_owned(),
    };
    match &hud.records.get(&key)?.kind {
        RecordKind::Transmission(tx) => Some(tx),
        _ => None,
    }
}

/// Whether `World::mod_hud` currently contains any [`RecordKind::Transmission`] record.
pub fn has_transmission(w: &World) -> bool {
    records(w).any(|(_, r)| matches!(r.kind, RecordKind::Transmission(_)))
}

/// Validate `World::mod_hud` invariants on save/snapshot load or direct inspection.
// nocite: design: #634 full save/restore validation of mod HUD state
pub fn validate(w: &World) -> Result<(), String> {
    let Some(hud) = w.mod_hud.as_deref() else {
        return Ok(());
    };
    if !w.econ.end.active || w.econ.settings.mode != Mode::Standard {
        return Err("mod HUD is only valid in standard skirmish games".into());
    }
    if hud.eligible_mask == 0 || (hud.eligible_mask & !MAX_PUBLISHER_MASK) != 0 {
        return Err("invalid mod HUD eligible publisher mask".into());
    }
    if (hud.active_mask & !hud.eligible_mask) != 0 {
        return Err("mod HUD active mask is not a subset of eligible mask".into());
    }
    if (hud.subscriber_mask & !hud.eligible_mask) != 0 {
        return Err("mod HUD subscriber mask is not a subset of eligible mask".into());
    }
    if crate::tick::ticks_run(w) == 0
        && (!hud.records.is_empty()
            || hud.last_offer_id != 0
            || hud.active_mask != hud.eligible_mask)
    {
        return Err("mod HUD must be empty and pristine at tick zero".into());
    }
    if (w.mod_actions.is_none() || hud.subscriber_mask == 0) && hud.last_offer_id != 0 {
        return Err("mod HUD cannot carry choice offer IDs without subscribed mod_actions".into());
    }
    if hud.records.len() > MAX_TOTAL_RECORDS {
        return Err("mod HUD record count exceeds match limit".into());
    }

    let mut per_pub = [CategoryCounts::default(); MAX_PUBLISHERS];
    let mut seen_offers = BTreeSet::new();
    let defs = crate::mod_actions::definitions(w);

    for (key, record) in &hud.records {
        let Some(bit) = publisher_bit(key.publisher) else {
            return Err("mod HUD record has out-of-range publisher".into());
        };
        if hud.active_mask & bit == 0 {
            return Err("mod HUD record belongs to an inactive publisher".into());
        }
        if !valid_key(&key.id) {
            return Err("mod HUD record has invalid key syntax".into());
        }
        if let Scope::House(h) = record.scope
            && !gameplay::valid_player_house(w, h)
        {
            return Err("mod HUD record has invalid house scope".into());
        }
        let cat = record.kind.category();
        let pub_counts = &mut per_pub[usize::from(key.publisher)];
        if !pub_counts.can_add(cat) {
            return Err("mod HUD publisher exceeded category record limit".into());
        }
        pub_counts.inc(cat);

        match &record.kind {
            RecordKind::Objective(obj) => {
                if !valid_label(&obj.label) {
                    return Err("mod HUD objective has invalid label".into());
                }
            }
            RecordKind::Score {
                label,
                value,
                cap,
                house,
                ..
            } => {
                if !valid_label(label) || !validate_value_and_cap(*value, *cap) {
                    return Err("mod HUD score has invalid label or value".into());
                }
                if let Some(h) = *house
                    && !gameplay::valid_player_house(w, h)
                {
                    return Err("mod HUD score references invalid player house".into());
                }
            }
            RecordKind::Resource {
                label, value, cap, ..
            } => {
                if !valid_label(label) || !validate_value_and_cap(*value, *cap) {
                    return Err("mod HUD resource has invalid label or value".into());
                }
            }
            RecordKind::Timer {
                label, remaining, ..
            } => {
                if !valid_label(label) || *remaining > MAX_TICKS {
                    return Err("mod HUD timer has invalid label or remaining ticks".into());
                }
            }
            RecordKind::Choice(offer) => {
                let Some(defs) = defs else {
                    return Err("mod HUD choice requires active mod_actions".into());
                };
                if hud.subscriber_mask & bit == 0 {
                    return Err("mod HUD choice belongs to unsubscribed publisher".into());
                }
                if !choice_eligible(w, record.scope) {
                    return Err("mod HUD choice is not eligible in current match state".into());
                }
                if !valid_label(&offer.label)
                    || !(1..=MAX_TICKS).contains(&offer.remaining)
                    || offer.offer_id == 0
                    || offer.offer_id > hud.last_offer_id
                    || !seen_offers.insert(offer.offer_id)
                {
                    return Err("mod HUD choice has invalid label, timer, or offer ID".into());
                }
                if !(MIN_CHOICE_OPTIONS..=MAX_CHOICE_OPTIONS).contains(&offer.options.len()) {
                    return Err("mod HUD choice option count out of range".into());
                }
                let mut seen_opts = 0u64;
                for &opt in &offer.options {
                    let Some(action) = defs.actions.get(usize::from(opt)) else {
                        return Err("mod HUD choice references unknown action".into());
                    };
                    if !action.choice_only {
                        return Err("mod HUD choice references non-choice_only action".into());
                    }
                    let opt_bit = 1u64 << opt;
                    if seen_opts & opt_bit != 0 {
                        return Err("mod HUD choice has duplicate option".into());
                    }
                    seen_opts |= opt_bit;
                }
            }
            RecordKind::Ring {
                cell,
                radius,
                progress,
                ..
            } => {
                if !w.cells.usable(*cell)
                    || !(MIN_RING_RADIUS..=MAX_RING_RADIUS).contains(radius)
                    || progress.is_some_and(|p| p > MAX_RING_PROGRESS)
                {
                    return Err("mod HUD ring has invalid cell, radius, or progress".into());
                }
            }
            RecordKind::Badge { unit, pips, .. } => {
                if gameplay::live_unit(w, *unit).is_none()
                    || pips.is_some_and(|p| !(MIN_BADGE_PIPS..=MAX_BADGE_PIPS).contains(&p))
                {
                    return Err("mod HUD badge has invalid unit or pips".into());
                }
            }
            RecordKind::Bar {
                unit, value, cap, ..
            } => {
                if gameplay::live_unit(w, *unit).is_none()
                    || !validate_value_and_cap(*value, Some(*cap))
                {
                    return Err("mod HUD bar has invalid unit, value, or cap".into());
                }
            }
            RecordKind::Marker { cell, .. } => {
                if !w.cells.usable(*cell) {
                    return Err("mod HUD marker has unusable cell".into());
                }
            }
            RecordKind::Ping {
                cell, remaining, ..
            } => {
                if !w.cells.usable(*cell) || !(1..=MAX_TICKS).contains(remaining) {
                    return Err("mod HUD ping has unusable cell or invalid ticks".into());
                }
            }
            RecordKind::Transmission(tx) => {
                let ticks_run = crate::tick::ticks_run(w);
                if key.id != crate::mission::COMMS_KEY {
                    return Err("mod HUD transmission must use the mission_comms key".into());
                }
                if record.scope != Scope::Public {
                    return Err("mod HUD transmission must have public scope".into());
                }
                if !valid_key(&tx.id) || !(1..=MAX_TICKS).contains(&tx.remaining) {
                    return Err("mod HUD transmission has invalid ID or remaining ticks".into());
                }
                if ticks_run < 1 || tx.posted_tick < 0 || tx.posted_tick > ticks_run {
                    return Err("mod HUD transmission has invalid posted tick".into());
                }
                let elapsed = if tx.posted_tick == 0 {
                    ticks_run - 1
                } else {
                    ticks_run - tx.posted_tick
                };
                if u64::from(tx.remaining) + u64::from(elapsed as u32) > u64::from(MAX_TICKS) {
                    return Err("mod HUD transmission lifetime exceeds maximum duration".into());
                }
            }
        }
    }

    Ok(())
}

/// Validate mission-specific HUD constraints against `rules` on save/snapshot
/// load (`#631` R6 P2.3): publisher 0 ownership, declared transmission and
/// objective IDs, invariant public objective labels/scopes, and reserved
/// `ScreenRow` capacity.
// nocite: design #631 mission HUD save/restore validation
pub fn validate_mission_rules(w: &World, rules: &MissionHudRules) -> Result<(), String> {
    let Some(hud) = w.mod_hud.as_deref() else {
        return Ok(());
    };
    let mut generic_screen_rows: usize = 0;
    let generic_limit = rules.generic_screen_row_limit();

    for (key, record) in &hud.records {
        match &record.kind {
            RecordKind::Transmission(tx) => {
                if key.publisher != rules.publisher {
                    return Err("mod HUD transmission belongs to non-mission publisher".into());
                }
                if key.id != crate::mission::COMMS_KEY {
                    return Err("mod HUD transmission must use mission_comms key".into());
                }
                if record.scope != Scope::Public {
                    return Err("mod HUD transmission must be public".into());
                }
                if !rules.transmission_ids.contains(&tx.id) {
                    return Err("mod HUD transmission references undeclared mission ID".into());
                }
            }
            _ => {
                if key.publisher == rules.publisher {
                    if key.id == crate::mission::COMMS_KEY {
                        return Err("mission_comms slot must hold a transmission record".into());
                    }
                    if rules.objective_ids.contains(&key.id) {
                        if record.scope != Scope::Public {
                            return Err("mission objective must have public scope".into());
                        }
                        if !matches!(&record.kind, RecordKind::Objective(obj) if obj.label == key.id)
                        {
                            return Err(
                                "mission objective record must match its declared ID label".into(),
                            );
                        }
                    } else if record.kind.category() == Category::ScreenRow {
                        generic_screen_rows += 1;
                        if generic_screen_rows > generic_limit {
                            return Err(
                                "generic mod HUD screen rows exceed mission-reserved capacity"
                                    .into(),
                            );
                        }
                    }
                }
            }
        }
    }

    Ok(())
}
