//! Deterministic mission identity, validated opening structures, runtime
//! metadata, and derived human-surrender tracking for scripted campaign mods
//! (`#631`).
//!
//! No UI strings, media bytes, locales, or player progression enter this
//! module. All containers are ordered and all bounds are checked before
//! allocating or executing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use glasnost_map::CellXY;
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use crate::gameplay::MAX_CREDITS;
use crate::mod_hud::{self, MissionHudRules};
use crate::mod_options;
use crate::orders::{Order, WINDOW_MAX, WINDOW_MIN};
use crate::world::HouseId;

/// Maximum number of player slots in a skirmish or mission (`S-0412` claim 15).
// spec: S-0412 claim 15 (at most eight rows)
pub const MAX_SLOTS: usize = 8;

/// Number of distinct lobby teams (`1..=TEAMS`, `S-0412` claim 15).
// spec: S-0412 claim 15 (four distinct teams)
pub const TEAMS: u8 = 4;

/// Maximum UTF-8 byte length of a mission owner's effective package ID.
// nocite: design #631 owner package ID length bound
pub const MAX_OWNER_ID_BYTES: usize = 48;

/// Maximum UTF-8 byte length of a mission owner's version string.
// nocite: design #631 owner version string length bound
pub const MAX_OWNER_VERSION_BYTES: usize = 32;

/// Maximum UTF-8 byte length of a packaged mission map name.
// nocite: design #631 packaged map name length bound
pub const MAX_MAP_NAME_BYTES: usize = 24;

/// Maximum UTF-8 byte length of a scenario rule/country type identifier.
// nocite: design #631 rule/country identifier length bound
pub const MAX_RULE_ID_BYTES: usize = 64;

/// Maximum opening forces placed by one mission scenario.
// nocite: design #631 maximum opening forces per mission
pub const MAX_FORCES: usize = 128;

/// Maximum named waypoints declared by one mission scenario.
// nocite: design #631 maximum named waypoints per mission
pub const MAX_WAYPOINTS: usize = 32;

/// Maximum named rectangular zones declared by one mission scenario.
// nocite: design #631 maximum named zones per mission
pub const MAX_ZONES: usize = 16;

/// Maximum inclusive cell area of a single named mission zone.
// nocite: design #631 maximum cell area per named zone
pub const MAX_ZONE_CELLS: i64 = 2048;

/// Maximum public objectives declared by one mission.
// nocite: design #631 maximum public objectives per mission
pub const MAX_OBJECTIVES: usize = 8;

/// Maximum transmission definitions declared by one mission.
// nocite: design #631 maximum transmission IDs per mission
pub const MAX_TRANSMISSIONS: usize = 16;

/// Reserved HUD slot key for the single active campaign transmission banner.
// nocite: design #631 reserved mission transmission HUD slot key
pub const COMMS_KEY: &str = "mission_comms";

/// Reserved force-owner token addressing the map's `HouseRole::Neutral` house.
// nocite: design #631 reserved neutral force owner identifier
pub const NEUTRAL_OWNER_ID: &str = "neutral";

// nocite: design #631 canonical domain separator for MissionKey::digest
const KEY_DOMAIN: &[u8] = b"glasnost mission key v1\0";
// nocite: design #631 canonical domain separator for MissionSurrenderTracker
const SURRENDER_DOMAIN: &[u8] = b"glasnost mission surrender v1\0";
// nocite: design #631 canonical domain separator for ordered shared ZIP digests
const SHARED_INPUTS_DOMAIN: &[u8] = b"glasnost mission shared inputs v1\0";

/// Whether `s` is a valid mission owner package ID (`^[a-z0-9][a-z0-9._-]{0,47}$`).
// nocite: design #631 owner ID syntax validation
pub fn valid_owner_id(s: &str) -> bool {
    mod_options::valid_mod_id(s)
}

/// Whether `s` is a valid owner version string (`^[A-Za-z0-9][A-Za-z0-9.+_-]{0,31}$`).
// nocite: design #631 owner version syntax validation
pub fn valid_owner_version(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=MAX_OWNER_VERSION_BYTES).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b".+_-".contains(c))
}

/// Whether `s` is a valid mission, house, waypoint, zone, objective, or
/// transmission ID (`^[a-z][a-z0-9_-]{0,23}$`).
// nocite: design #631 mission identifier syntax validation
pub fn valid_mission_id(s: &str) -> bool {
    mod_hud::valid_key(s)
}

/// Whether `s` is a valid packaged map name (`1..=24` trimmed label characters).
// nocite: design #631 packaged map name validation
pub fn valid_map_name(s: &str) -> bool {
    (1..=MAX_MAP_NAME_BYTES).contains(&s.len())
        && s.trim() == s
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" _-.'()".contains(&c))
}

/// Whether `s` is a valid trimmed printable ASCII rule/country ID (`1..=64`).
// nocite: design #631 scenario rule/country identifier validation
pub fn valid_rule_id(s: &str) -> bool {
    (1..=MAX_RULE_ID_BYTES).contains(&s.len())
        && s.trim() == s
        && s.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Domain-separated canonical SHA-256 over the ordered shared ZIP SHA-256
/// digests (including resolved providers, excluding local cosmetics).
// nocite: design #631 canonical shared inputs digest
pub fn shared_inputs_digest(ordered_zip_sha256s: &[[u8; 32]]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(SHARED_INPUTS_DOMAIN);
    h.update((ordered_zip_sha256s.len() as u32).to_le_bytes());
    for digest in ordered_zip_sha256s {
        h.update(digest);
    }
    h.finalize().into()
}

fn de_bounded_str<'de, D: Deserializer<'de>>(
    d: D,
    check: fn(&str) -> bool,
    what: &'static str,
) -> Result<String, D::Error> {
    struct StrVisitor {
        check: fn(&str) -> bool,
        what: &'static str,
    }
    impl Visitor<'_> for StrVisitor {
        type Value = String;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.what)
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            if (self.check)(v) {
                Ok(v.to_owned())
            } else {
                Err(E::custom(format!("invalid {}", self.what)))
            }
        }
    }
    d.deserialize_str(StrVisitor { check, what })
}

fn de_owner_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    de_bounded_str(d, valid_owner_id, "mission owner id")
}

fn de_owner_version<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    de_bounded_str(d, valid_owner_version, "mission owner version")
}

fn de_mission_id<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    de_bounded_str(d, valid_mission_id, "mission id")
}

fn de_map_name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    de_bounded_str(d, valid_map_name, "mission map name")
}

fn write_framed(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn hash_framed(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u32).to_le_bytes());
    h.update(bytes);
}

/// Authoritative, immutable identity of a selected campaign mission.
///
/// Carried in extended replays, saves, offers, and state hashes; excludes
/// mutable local preferences, language choice, and player progression.
// nocite: design #631 fixed-width SHA-256 digests and bounded mission identity fields
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissionKey {
    /// Effective package ID of the owning campaign ZIP.
    #[serde(deserialize_with = "de_owner_id")]
    pub owner_id: String,
    /// Declared version of the owning campaign ZIP.
    #[serde(deserialize_with = "de_owner_version")]
    pub owner_version: String,
    /// Full SHA-256 of the owning campaign ZIP bytes.
    pub owner_zip_sha256: [u8; 32],
    /// Stable mission identifier within the campaign.
    #[serde(deserialize_with = "de_mission_id")]
    pub mission_id: String,
    /// Exact same-ZIP `maps[].name` referenced by this mission.
    #[serde(deserialize_with = "de_map_name")]
    pub map_name: String,
    /// Full SHA-256 of the packaged `.map` file bytes.
    pub map_sha256: [u8; 32],
    /// Canonical digest of the ordered shared ZIP digests (incl. providers).
    pub shared_inputs_digest: [u8; 32],
}

impl MissionKey {
    /// Validate every bounded string field on this key.
    pub fn validate(&self) -> Result<(), String> {
        if !valid_owner_id(&self.owner_id) {
            return Err("invalid mission owner_id".into());
        }
        if !valid_owner_version(&self.owner_version) {
            return Err("invalid mission owner_version".into());
        }
        if !valid_mission_id(&self.mission_id) {
            return Err("invalid mission_id".into());
        }
        if !valid_map_name(&self.map_name) {
            return Err("invalid mission map_name".into());
        }
        Ok(())
    }

    /// Whether every field satisfies the bounded key grammar.
    pub fn is_valid(&self) -> bool {
        self.validate().is_ok()
    }

    /// Canonical length-framed SHA-256 digest of this key.
    // nocite: design #631 length-framed canonical MissionKey digest
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(KEY_DOMAIN);
        hash_framed(&mut h, self.owner_id.as_bytes());
        hash_framed(&mut h, self.owner_version.as_bytes());
        h.update(self.owner_zip_sha256);
        hash_framed(&mut h, self.mission_id.as_bytes());
        hash_framed(&mut h, self.map_name.as_bytes());
        h.update(self.map_sha256);
        h.update(self.shared_inputs_digest);
        h.finalize().into()
    }
}

/// Control role of a declared mission house.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MissionHouseRole {
    /// Human participant slot (placed first in authored order).
    Human,
    /// Computer-controlled opponent slot (placed after all humans).
    Ai,
}

/// One declared player house in a deterministic mission opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionHouse {
    /// Scenario house identifier (`valid_mission_id`, never `"neutral"`).
    pub id: String,
    /// Human or AI control role.
    pub role: MissionHouseRole,
    /// Exact non-passive country ID from the resolved ruleset.
    pub country: String,
    /// Fixed lobby team (`1..=TEAMS`).
    pub team: u8,
    /// Unique zero-based map start index.
    pub start: u32,
    /// Exact starting credits (`0..=MAX_CREDITS`).
    pub credits: i32,
}

/// Entity kind for an opening mission force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MissionForceKind {
    /// Mobile unit (infantry, vehicle, or aircraft).
    Unit,
    /// Building placed instantaneously on its foundation.
    Building,
}

/// Owner of an opening mission force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MissionForceOwner {
    /// Zero-based index into [`MissionOpening::houses`].
    House(u8),
    /// The map's auxiliary `HouseRole::Neutral` house.
    Neutral,
}

/// One initial unit or building placed during mission opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionForce {
    /// Unit or building.
    pub kind: MissionForceKind,
    /// Exact rule type ID from the resolved ruleset.
    pub rule_id: String,
    /// Owning house (player house index or neutral).
    pub owner: MissionForceOwner,
    /// Target map cell (top-left cell for buildings).
    pub cell: CellXY,
    /// Initial facing byte (`0..=255`, must be `0` for buildings).
    pub facing: u8,
}

/// One named waypoint exposed read-only to the mission controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionWaypoint {
    /// Waypoint identifier (`valid_mission_id`).
    pub id: String,
    /// Usable map cell.
    pub cell: CellXY,
}

/// One named inclusive rectangular zone exposed read-only to the mission controller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionZone {
    /// Zone identifier (`valid_mission_id`).
    pub id: String,
    /// Inclusive left X coordinate (`0 <= x1 <= x2`).
    pub x1: i32,
    /// Inclusive top Y coordinate (`0 <= y1 <= y2`).
    pub y1: i32,
    /// Inclusive right X coordinate.
    pub x2: i32,
    /// Inclusive bottom Y coordinate.
    pub y2: i32,
}

/// Typed, immutable deterministic opening specification passed to
/// [`crate::load::new_mission_game`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionOpening {
    /// Declared player houses: humans first, then AIs (`2..=MAX_SLOTS`).
    pub houses: Vec<MissionHouse>,
    /// Opening forces placed in author order (`1..=MAX_FORCES`).
    pub forces: Vec<MissionForce>,
    /// Named map waypoints (`0..=MAX_WAYPOINTS`).
    pub waypoints: Vec<MissionWaypoint>,
    /// Named inclusive zones (`0..=MAX_ZONES`, each `<= MAX_ZONE_CELLS`).
    pub zones: Vec<MissionZone>,
}

fn valid_nonneg_window_cell(cell: CellXY) -> bool {
    cell.x >= 0
        && cell.y >= 0
        && (WINDOW_MIN..=WINDOW_MAX).contains(&cell.x)
        && (WINDOW_MIN..=WINDOW_MAX).contains(&cell.y)
}

impl MissionOpening {
    /// Number of human player houses (occupying indices `0..human_count`).
    pub fn human_count(&self) -> u8 {
        self.houses
            .iter()
            .filter(|h| h.role == MissionHouseRole::Human)
            .count() as u8
    }

    /// Validate all structural, roster, team, start, force, waypoint, and zone
    /// invariants that do not depend on rules or map terrain.
    // nocite: design #631 deterministic opening structural bounds
    pub fn validate(&self) -> Result<(), String> {
        if !(2..=MAX_SLOTS).contains(&self.houses.len()) {
            return Err(format!(
                "mission requires 2..={MAX_SLOTS} houses, got {}",
                self.houses.len()
            ));
        }
        let mut seen_ids = BTreeSet::new();
        let mut seen_starts = BTreeSet::new();
        let mut seen_ai = false;
        let mut human_count: usize = 0;
        let mut ai_count: usize = 0;
        let mut human_team: Option<u8> = None;

        for house in &self.houses {
            if !valid_mission_id(&house.id) || house.id == NEUTRAL_OWNER_ID {
                return Err(format!("invalid mission house id {:?}", house.id));
            }
            if !seen_ids.insert(house.id.as_str()) {
                return Err(format!("duplicate mission house id {:?}", house.id));
            }
            if !valid_rule_id(&house.country) {
                return Err(format!("invalid country id for house {:?}", house.id));
            }
            if !(1..=TEAMS).contains(&house.team) {
                return Err(format!(
                    "mission house {:?} team {} outside 1..={TEAMS}",
                    house.id, house.team
                ));
            }
            if !seen_starts.insert(house.start) {
                return Err(format!("duplicate mission start index {}", house.start));
            }
            if !(0..=MAX_CREDITS).contains(&house.credits) {
                return Err(format!(
                    "mission house {:?} credits {} outside 0..={MAX_CREDITS}",
                    house.id, house.credits
                ));
            }
            match house.role {
                MissionHouseRole::Human => {
                    if seen_ai {
                        return Err(
                            "mission human houses must precede all AI houses in authored order"
                                .into(),
                        );
                    }
                    human_count += 1;
                    match human_team {
                        None => human_team = Some(house.team),
                        Some(t) if t != house.team => {
                            return Err("all mission human houses must share one team".into());
                        }
                        Some(_) => {}
                    }
                }
                MissionHouseRole::Ai => {
                    seen_ai = true;
                    ai_count += 1;
                    if human_team == Some(house.team) {
                        return Err(format!(
                            "mission AI house {:?} cannot share the human team",
                            house.id
                        ));
                    }
                }
            }
        }
        if human_count == 0 {
            return Err("mission requires at least one human house".into());
        }
        if ai_count == 0 {
            return Err("mission requires at least one AI opponent house".into());
        }

        if !(1..=MAX_FORCES).contains(&self.forces.len()) {
            return Err(format!(
                "mission requires 1..={MAX_FORCES} forces, got {}",
                self.forces.len()
            ));
        }
        let mut house_has_force = vec![false; self.houses.len()];
        for (i, force) in self.forces.iter().enumerate() {
            if !valid_rule_id(&force.rule_id) {
                return Err(format!("mission force #{i} has invalid rule id"));
            }
            if !valid_nonneg_window_cell(force.cell) {
                return Err(format!(
                    "mission force #{i} cell ({}, {}) out of bounds",
                    force.cell.x, force.cell.y
                ));
            }
            if force.kind == MissionForceKind::Building && force.facing != 0 {
                return Err(format!(
                    "mission building force #{i} cannot specify nonzero facing"
                ));
            }
            match force.owner {
                MissionForceOwner::House(h) => {
                    let idx = usize::from(h);
                    if idx >= self.houses.len() {
                        return Err(format!(
                            "mission force #{i} references out-of-range house index {h}"
                        ));
                    }
                    house_has_force[idx] = true;
                }
                MissionForceOwner::Neutral => {}
            }
        }
        for (i, has_force) in house_has_force.into_iter().enumerate() {
            if !has_force {
                return Err(format!(
                    "mission house {:?} must have at least one opening force",
                    self.houses[i].id
                ));
            }
        }

        if self.waypoints.len() > MAX_WAYPOINTS {
            return Err(format!(
                "mission allows at most {MAX_WAYPOINTS} waypoints, got {}",
                self.waypoints.len()
            ));
        }
        let mut wp_ids = BTreeSet::new();
        for wp in &self.waypoints {
            if !valid_mission_id(&wp.id) {
                return Err(format!("invalid mission waypoint id {:?}", wp.id));
            }
            if !wp_ids.insert(wp.id.as_str()) {
                return Err(format!("duplicate mission waypoint id {:?}", wp.id));
            }
            if !valid_nonneg_window_cell(wp.cell) {
                return Err(format!(
                    "mission waypoint {:?} cell ({}, {}) out of bounds",
                    wp.id, wp.cell.x, wp.cell.y
                ));
            }
        }

        if self.zones.len() > MAX_ZONES {
            return Err(format!(
                "mission allows at most {MAX_ZONES} zones, got {}",
                self.zones.len()
            ));
        }
        let mut zone_ids = BTreeSet::new();
        for zone in &self.zones {
            if !valid_mission_id(&zone.id) {
                return Err(format!("invalid mission zone id {:?}", zone.id));
            }
            if !zone_ids.insert(zone.id.as_str()) {
                return Err(format!("duplicate mission zone id {:?}", zone.id));
            }
            if !valid_nonneg_window_cell(CellXY::new(zone.x1, zone.y1))
                || !valid_nonneg_window_cell(CellXY::new(zone.x2, zone.y2))
                || zone.x1 > zone.x2
                || zone.y1 > zone.y2
            {
                return Err(format!("invalid bounds for mission zone {:?}", zone.id));
            }
            let width = i64::from(zone.x2) - i64::from(zone.x1) + 1;
            let height = i64::from(zone.y2) - i64::from(zone.y1) + 1;
            if width
                .checked_mul(height)
                .is_none_or(|area| area > MAX_ZONE_CELLS)
            {
                return Err(format!(
                    "mission zone {:?} exceeds {MAX_ZONE_CELLS} cells",
                    zone.id
                ));
            }
        }
        Ok(())
    }
}

/// Immutable, deterministic runtime metadata bound onto a campaign mission
/// controller program (`Program::bind_mission`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionRuntimeMeta {
    /// Authoritative mission identity.
    pub key: MissionKey,
    /// Sorted map from scenario house ID to zero-based `HouseId` index.
    pub houses: BTreeMap<String, u8>,
    /// Number of human player houses (`1..houses.len()`, occupying `0..human_count`).
    pub human_count: u8,
    /// Sorted map from waypoint ID to cell coordinate.
    pub waypoints: BTreeMap<String, CellXY>,
    /// Sorted map from zone ID to inclusive rectangle `(x1, y1, x2, y2)`.
    pub zones: BTreeMap<String, (i32, i32, i32, i32)>,
    /// Declared public objective IDs in authored display order (`1..=MAX_OBJECTIVES`).
    pub objective_ids: Vec<String>,
    /// Declared transmission definition IDs in authored order (`0..=MAX_TRANSMISSIONS`).
    pub transmission_ids: Vec<String>,
}

impl MissionRuntimeMeta {
    /// Construct and validate runtime metadata directly from a validated
    /// [`MissionKey`], [`MissionOpening`], and declared objective/transmission IDs.
    pub fn from_opening(
        key: MissionKey,
        opening: &MissionOpening,
        objective_ids: Vec<String>,
        transmission_ids: Vec<String>,
    ) -> Result<Self, String> {
        key.validate()?;
        opening.validate()?;
        let mut houses = BTreeMap::new();
        for (i, h) in opening.houses.iter().enumerate() {
            houses.insert(h.id.clone(), i as u8);
        }
        let mut waypoints = BTreeMap::new();
        for wp in &opening.waypoints {
            waypoints.insert(wp.id.clone(), wp.cell);
        }
        let mut zones = BTreeMap::new();
        for z in &opening.zones {
            zones.insert(z.id.clone(), (z.x1, z.y1, z.x2, z.y2));
        }
        let meta = Self {
            key,
            houses,
            human_count: opening.human_count(),
            waypoints,
            zones,
            objective_ids,
            transmission_ids,
        };
        meta.validate()?;
        Ok(meta)
    }

    /// Validate all structural bounds and identifier constraints.
    // nocite: design #631 mission runtime metadata bounds
    pub fn validate(&self) -> Result<(), String> {
        self.key.validate()?;
        if !(2..=MAX_SLOTS).contains(&self.houses.len()) {
            return Err("mission runtime meta house count out of range".into());
        }
        let total = self.houses.len();
        let humans = usize::from(self.human_count);
        if humans == 0 || humans >= total {
            return Err("mission runtime meta requires at least one human and one AI house".into());
        }
        let mut seen_indices = vec![false; total];
        for (id, &idx) in &self.houses {
            if !valid_mission_id(id) || id == NEUTRAL_OWNER_ID {
                return Err(format!("invalid mission runtime house id {id:?}"));
            }
            let pos = usize::from(idx);
            if pos >= total || seen_indices[pos] {
                return Err(format!("invalid or duplicate mission house index {idx}"));
            }
            seen_indices[pos] = true;
        }
        if self.waypoints.len() > MAX_WAYPOINTS {
            return Err("mission runtime meta exceeds maximum waypoints".into());
        }
        for (id, &cell) in &self.waypoints {
            if !valid_mission_id(id) || !valid_nonneg_window_cell(cell) {
                return Err(format!("invalid mission runtime waypoint {id:?}"));
            }
        }
        if self.zones.len() > MAX_ZONES {
            return Err("mission runtime meta exceeds maximum zones".into());
        }
        for (id, &(x1, y1, x2, y2)) in &self.zones {
            if !valid_mission_id(id)
                || !valid_nonneg_window_cell(CellXY::new(x1, y1))
                || !valid_nonneg_window_cell(CellXY::new(x2, y2))
                || x1 > x2
                || y1 > y2
            {
                return Err(format!("invalid mission runtime zone {id:?}"));
            }
            let w = i64::from(x2) - i64::from(x1) + 1;
            let h = i64::from(y2) - i64::from(y1) + 1;
            if w.checked_mul(h).is_none_or(|a| a > MAX_ZONE_CELLS) {
                return Err(format!("mission runtime zone {id:?} exceeds cell limit"));
            }
        }
        if !(1..=MAX_OBJECTIVES).contains(&self.objective_ids.len()) {
            return Err(format!(
                "mission requires 1..={MAX_OBJECTIVES} objective IDs, got {}",
                self.objective_ids.len()
            ));
        }
        let mut seen_obj = BTreeSet::new();
        for id in &self.objective_ids {
            if !valid_mission_id(id) || id == COMMS_KEY {
                return Err(format!("invalid mission objective id {id:?}"));
            }
            if !seen_obj.insert(id.as_str()) {
                return Err(format!("duplicate mission objective id {id:?}"));
            }
        }
        if self.transmission_ids.len() > MAX_TRANSMISSIONS {
            return Err(format!(
                "mission allows at most {MAX_TRANSMISSIONS} transmission IDs, got {}",
                self.transmission_ids.len()
            ));
        }
        let mut seen_tx = BTreeSet::new();
        for id in &self.transmission_ids {
            if !valid_mission_id(id) {
                return Err(format!("invalid mission transmission id {id:?}"));
            }
            if !seen_tx.insert(id.as_str()) {
                return Err(format!("duplicate mission transmission id {id:?}"));
            }
        }
        Ok(())
    }

    /// Derive the [`MissionHudRules`] enforced on publisher 0 during HUD
    /// batch staging and save restore.
    pub fn hud_rules(&self) -> MissionHudRules {
        MissionHudRules {
            publisher: 0,
            objective_ids: self.objective_ids.iter().cloned().collect(),
            transmission_ids: self.transmission_ids.iter().cloned().collect(),
        }
    }

    /// Length-framed canonical byte encoding folded into a mission-bound
    /// gameplay program digest.
    // nocite: design #631 canonical MissionRuntimeMeta digest encoding
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.key.digest());
        out.push(self.human_count);

        out.extend_from_slice(&(self.houses.len() as u32).to_le_bytes());
        for (id, &idx) in &self.houses {
            write_framed(&mut out, id.as_bytes());
            out.push(idx);
        }

        out.extend_from_slice(&(self.waypoints.len() as u32).to_le_bytes());
        for (id, cell) in &self.waypoints {
            write_framed(&mut out, id.as_bytes());
            out.extend_from_slice(&cell.x.to_le_bytes());
            out.extend_from_slice(&cell.y.to_le_bytes());
        }

        out.extend_from_slice(&(self.zones.len() as u32).to_le_bytes());
        for (id, &(x1, y1, x2, y2)) in &self.zones {
            write_framed(&mut out, id.as_bytes());
            out.extend_from_slice(&x1.to_le_bytes());
            out.extend_from_slice(&y1.to_le_bytes());
            out.extend_from_slice(&x2.to_le_bytes());
            out.extend_from_slice(&y2.to_le_bytes());
        }

        out.extend_from_slice(&(self.objective_ids.len() as u32).to_le_bytes());
        for id in &self.objective_ids {
            write_framed(&mut out, id.as_bytes());
        }

        out.extend_from_slice(&(self.transmission_ids.len() as u32).to_le_bytes());
        for id in &self.transmission_ids {
            write_framed(&mut out, id.as_bytes());
        }

        out
    }
}

/// Derived human-surrender eligibility mask and ordered SHA-256 history digest
/// for a campaign mission (`#631` R3/R4).
///
/// Never serialized into `World` or `SavedGame`: maintained incrementally on
/// accepted live orders and rebuilt deterministically from the verified journal
/// prefix on load, snapshot restore, and compact checkpoint attachment.
// nocite: design #631 SHA-256 surrender history digest
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissionSurrenderTracker {
    mask: u8,
    digest: [u8; 32],
}

impl MissionSurrenderTracker {
    /// Seed a fresh tracker for `key` with no surrenders recorded.
    pub fn new(key: &MissionKey) -> Self {
        let mut h = Sha256::new();
        h.update(SURRENDER_DOMAIN);
        h.update(key.digest());
        Self {
            mask: 0,
            digest: h.finalize().into(),
        }
    }

    /// Bitmask of original human houses (`0..human_count`, under `MAX_SLOTS`)
    /// that have ever had an accepted `Order::Surrender` recorded.
    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Ordered SHA-256 digest over all accepted human surrenders (including
    /// duplicates and their exact journal indices and ticks).
    // nocite: design #631 SHA-256 digest width
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Whether any original human house has ever surrendered.
    pub fn any_surrendered(&self) -> bool {
        self.mask != 0
    }

    /// Whether `house` has its human surrender bit set.
    pub fn has_surrendered(&self, house: HouseId) -> bool {
        usize::from(house.0) < MAX_SLOTS && (self.mask & (1u8 << house.0)) != 0
    }

    /// Single shared reducer used for both live `Game::issue` and journal
    /// rebuild. Every accepted human `Order::Surrender` (including duplicates)
    /// updates `mask` and folds `(prev_digest, order_index LE u64, tick LE i32,
    /// house u8)` into SHA-256.
    // nocite: design #631 R4 P2 ordered human-surrender reducer
    pub fn record_if_human_surrender(
        &mut self,
        order_index: u64,
        tick: i32,
        house: HouseId,
        order: &Order,
        human_count: u8,
    ) {
        let count = usize::from(human_count).min(MAX_SLOTS);
        if matches!(order, Order::Surrender) && usize::from(house.0) < count {
            self.mask |= 1u8 << house.0;
            let mut h = Sha256::new();
            h.update(self.digest);
            h.update(order_index.to_le_bytes());
            h.update(tick.to_le_bytes());
            h.update([house.0]);
            self.digest = h.finalize().into();
        }
    }

    /// Rebuild mask and digest from an entire verified journal order slice.
    pub fn rebuild(key: &MissionKey, human_count: u8, orders: &[(i32, HouseId, Order)]) -> Self {
        let mut tracker = Self::new(key);
        for (idx, (tick, house, order)) in orders.iter().enumerate() {
            tracker.record_if_human_surrender(idx as u64, *tick, *house, order, human_count);
        }
        tracker
    }

    /// Rebuild mask and digest from the exact prefix `orders[..count]`.
    pub fn prefix_through_count(
        key: &MissionKey,
        human_count: u8,
        orders: &[(i32, HouseId, Order)],
        count: usize,
    ) -> Self {
        let end = count.min(orders.len());
        Self::rebuild(key, human_count, &orders[..end])
    }

    /// Rebuild mask and digest from all entries strictly before `exclusive_tick`
    /// while preserving each entry's zero-based index in `orders`.
    pub fn prefix_before_tick(
        key: &MissionKey,
        human_count: u8,
        orders: &[(i32, HouseId, Order)],
        exclusive_tick: i32,
    ) -> Self {
        Self::prefix_through(key, human_count, orders, exclusive_tick, 0)
    }

    /// Rebuild mask and digest through an interruption boundary: includes every
    /// entry with `idx < min_count || tick < exclusive_tick` (accounting for
    /// initial pending orders from a starting save alongside ticks `< base + H`).
    pub fn prefix_through(
        key: &MissionKey,
        human_count: u8,
        orders: &[(i32, HouseId, Order)],
        exclusive_tick: i32,
        min_count: usize,
    ) -> Self {
        let mut tracker = Self::new(key);
        for (idx, (tick, house, order)) in orders.iter().enumerate() {
            if idx < min_count || *tick < exclusive_tick {
                tracker.record_if_human_surrender(idx as u64, *tick, *house, order, human_count);
            }
        }
        tracker
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_key() -> MissionKey {
        MissionKey {
            owner_id: "harbor-campaign".into(),
            owner_version: "1.0.0".into(),
            owner_zip_sha256: [0x11; 32],
            mission_id: "bay_01".into(),
            map_name: "Harbor".into(),
            map_sha256: [0x22; 32],
            shared_inputs_digest: shared_inputs_digest(&[[0x11; 32]]),
        }
    }

    fn sample_opening() -> MissionOpening {
        MissionOpening {
            houses: vec![
                MissionHouse {
                    id: "crew".into(),
                    role: MissionHouseRole::Human,
                    country: "Allies".into(),
                    team: 1,
                    start: 0,
                    credits: 500,
                },
                MissionHouse {
                    id: "guard".into(),
                    role: MissionHouseRole::Ai,
                    country: "Soviets".into(),
                    team: 2,
                    start: 1,
                    credits: 300,
                },
            ],
            forces: vec![
                MissionForce {
                    kind: MissionForceKind::Unit,
                    rule_id: "WALKER".into(),
                    owner: MissionForceOwner::House(0),
                    cell: CellXY::new(8, 8),
                    facing: 0,
                },
                MissionForce {
                    kind: MissionForceKind::Building,
                    rule_id: "CYARD".into(),
                    owner: MissionForceOwner::House(1),
                    cell: CellXY::new(16, 16),
                    facing: 0,
                },
            ],
            waypoints: vec![MissionWaypoint {
                id: "entry".into(),
                cell: CellXY::new(10, 10),
            }],
            zones: vec![MissionZone {
                id: "drop".into(),
                x1: 8,
                y1: 8,
                x2: 12,
                y2: 12,
            }],
        }
    }

    #[test]
    fn mission_key_validation_and_length_framed_digest() {
        let key = sample_key();
        assert!(key.is_valid());

        // Length-framing prevents concatenation ambiguity between adjacent strings.
        let mut key_a = key.clone();
        key_a.owner_id = "ab".into();
        key_a.owner_version = "cd".into();
        let mut key_b = key.clone();
        key_b.owner_id = "a".into();
        key_b.owner_version = "bcd".into();
        assert_ne!(key_a.digest(), key_b.digest());

        // Bounded deserialization rejects invalid/oversized strings.
        let mut bad = key.clone();
        bad.mission_id = "BadUpper".into();
        assert!(!bad.is_valid());
        let bad_bytes = postcard::to_allocvec(&bad).unwrap();
        assert!(postcard::from_bytes::<MissionKey>(&bad_bytes).is_err());

        let mut bad_owner = key.clone();
        bad_owner.owner_id = "a".repeat(MAX_OWNER_ID_BYTES + 1);
        assert!(!bad_owner.is_valid());
        let bad_bytes = postcard::to_allocvec(&bad_owner).unwrap();
        assert!(postcard::from_bytes::<MissionKey>(&bad_bytes).is_err());

        let mut bad_map = key;
        bad_map.map_name = " leading".into();
        assert!(!bad_map.is_valid());
    }

    #[test]
    fn mission_opening_and_runtime_meta_enforce_bounds() {
        let opening = sample_opening();
        assert!(opening.validate().is_ok());
        assert_eq!(opening.human_count(), 1);

        // Human after AI is rejected.
        let mut bad_order = opening.clone();
        bad_order.houses.swap(0, 1);
        assert!(bad_order.validate().is_err());

        // AI sharing human team is rejected.
        let mut bad_team = opening.clone();
        bad_team.houses[1].team = 1;
        assert!(bad_team.validate().is_err());

        // House named "neutral" is rejected.
        let mut bad_id = opening.clone();
        bad_id.houses[0].id = NEUTRAL_OWNER_ID.into();
        assert!(bad_id.validate().is_err());

        // Building with nonzero facing is rejected.
        let mut bad_facing = opening.clone();
        bad_facing.forces[1].facing = 64;
        assert!(bad_facing.validate().is_err());

        // Zone exceeding 2048 cells is rejected.
        let mut bad_zone = opening.clone();
        bad_zone.zones[0] = MissionZone {
            id: "huge".into(),
            x1: 0,
            y1: 0,
            x2: 63,
            y2: 32, // 64 * 33 = 2112 > 2048
        };
        assert!(bad_zone.validate().is_err());

        // Objective ID equal to mission_comms is rejected.
        assert!(
            MissionRuntimeMeta::from_opening(
                sample_key(),
                &opening,
                vec![COMMS_KEY.into()],
                vec![]
            )
            .is_err()
        );

        // Transmission ID may equal an objective ID.
        let meta = MissionRuntimeMeta::from_opening(
            sample_key(),
            &opening,
            vec!["rescue".into()],
            vec!["rescue".into(), "radio".into()],
        )
        .unwrap();
        let rules = meta.hud_rules();
        assert_eq!(rules.reserved_rows(), 2);
        assert_eq!(
            rules.generic_screen_row_limit(),
            mod_hud::MAX_SCREEN_ROWS - 2
        );
    }

    #[test]
    fn surrender_tracker_distinguishes_duplicates_relocations_and_swaps() {
        let key = sample_key();
        let base = MissionSurrenderTracker::new(&key);
        assert_eq!(base.mask(), 0);
        assert!(!base.any_surrendered());

        // AI and non-surrender orders leave mask and digest untouched.
        let non_human = vec![
            (1, HouseId(0), Order::Cheer),
            (2, HouseId(2), Order::Surrender),
        ];
        assert_eq!(MissionSurrenderTracker::rebuild(&key, 2, &non_human), base);

        // Single human surrender vs duplicate surrender: same mask, different digest!
        let once = vec![(5, HouseId(0), Order::Surrender)];
        let twice = vec![
            (5, HouseId(0), Order::Surrender),
            (5, HouseId(0), Order::Surrender),
        ];
        let t_once = MissionSurrenderTracker::rebuild(&key, 2, &once);
        let t_twice = MissionSurrenderTracker::rebuild(&key, 2, &twice);
        assert_eq!(t_once.mask(), 0b01);
        assert_eq!(t_twice.mask(), 0b01);
        assert_ne!(t_once.digest(), t_twice.digest());

        // Moving surrender to a different tick or different index changes digest.
        let moved_tick = vec![(6, HouseId(0), Order::Surrender)];
        let moved_index = vec![
            (5, HouseId(0), Order::Cheer),
            (5, HouseId(0), Order::Surrender),
        ];
        assert_ne!(
            t_once.digest(),
            MissionSurrenderTracker::rebuild(&key, 2, &moved_tick).digest()
        );
        assert_ne!(
            t_once.digest(),
            MissionSurrenderTracker::rebuild(&key, 2, &moved_index).digest()
        );

        // Swapping two human surrenders preserves mask 0b11 but changes digest.
        let ab = vec![
            (5, HouseId(0), Order::Surrender),
            (5, HouseId(1), Order::Surrender),
        ];
        let ba = vec![
            (5, HouseId(1), Order::Surrender),
            (5, HouseId(0), Order::Surrender),
        ];
        let t_ab = MissionSurrenderTracker::rebuild(&key, 2, &ab);
        let t_ba = MissionSurrenderTracker::rebuild(&key, 2, &ba);
        assert_eq!(t_ab.mask(), 0b11);
        assert_eq!(t_ba.mask(), 0b11);
        assert_ne!(t_ab.digest(), t_ba.digest());

        // Prefix helper includes base_prefix_len entries even at H=0 (exclusive_tick == base).
        let with_later = vec![
            (5, HouseId(0), Order::Surrender),
            (6, HouseId(1), Order::Surrender),
        ];
        assert_eq!(
            MissionSurrenderTracker::prefix_through(&key, 2, &with_later, 5, 1),
            t_once
        );
        assert_eq!(
            MissionSurrenderTracker::prefix_before_tick(&key, 2, &with_later, 6),
            t_once
        );
    }
}
