//! Scripted campaign manifest, locale tables, art, audio cues, and deterministic
//! mission scenarios (`#631`).
//!
//! All parsing enforces strict JSON object / `deny_unknown_fields` / `present`
//! semantics with bounded visitors independent of supplied size hints, rejecting
//! duplicate keys, nulls, floats, exponents, unknown fields, and out-of-range
//! values. Media and text budgets are charged with checked arithmetic before
//! decoding or allocation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Cursor;
use std::sync::Arc;

use glasnost_audio::CueBus;
use glasnost_audio::bank::{
    MAX_CUE_DECODED_BYTES as AUDIO_MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS as AUDIO_MAX_CUE_SECONDS,
    validate_wav_within_duration,
};
use glasnost_map::CellXY;
use glasnost_net::lobby::content::valid_label;
use glasnost_sim::gameplay::MAX_CREDITS;
use glasnost_sim::mission::{
    COMMS_KEY, MAX_FORCES, MAX_OBJECTIVES, MAX_SLOTS, MAX_TRANSMISSIONS, MAX_WAYPOINTS,
    MAX_ZONE_CELLS, MAX_ZONES, MissionForce, MissionForceKind, MissionForceOwner, MissionHouse,
    MissionHouseRole, MissionKey, MissionOpening, MissionRuntimeMeta, MissionWaypoint, MissionZone,
    NEUTRAL_OWNER_ID, TEAMS, valid_mission_id, valid_rule_id,
};
use glasnost_sim::orders::{WINDOW_MAX, WINDOW_MIN};
use glasnost_sim::rules::{Kind, SimRules};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use serde::{Deserialize, Deserializer, de};
use serde_json::value::RawValue;

use super::layout::LayoutMeta;
use super::{Files, Work, archive, mod_audio, object, present};

/// Maximum missions declared in a single campaign ZIP.
// nocite: design #631 campaign mission count bound
pub const MAX_MISSIONS: usize = 16;

/// Maximum locale tables declared in a single campaign ZIP.
// nocite: design #631 campaign locale count bound
pub const MAX_LOCALES: usize = 8;

/// Maximum raw byte size of one locale JSON file (64 KiB).
// nocite: design #631 campaign locale file byte bound
pub const MAX_LOCALE_BYTES: usize = 64 * 1024;

/// Maximum key-value entries in one locale JSON file.
// nocite: design #631 campaign locale entry count bound
pub const MAX_LOCALE_ENTRIES: usize = 512;

/// Maximum briefing/result PNG images declared in one campaign ZIP.
// nocite: design #631 campaign art file count bound
pub const MAX_ART_FILES: usize = 8;

/// Maximum raw byte size of one campaign art PNG file (2 MiB).
// nocite: design #631 campaign art file byte bound
pub const MAX_ART_FILE_BYTES: usize = 2 * 1024 * 1024;

/// Maximum width of a campaign art PNG image in pixels.
// nocite: design #631 campaign art width bound
pub const MAX_ART_WIDTH: u32 = 1024;

/// Maximum height of a campaign art PNG image in pixels.
// nocite: design #631 campaign art height bound
pub const MAX_ART_HEIGHT: u32 = 768;

/// Maximum decoded campaign art pixels per ZIP (2M px).
// nocite: design #631 campaign art per-ZIP pixel budget
pub const MAX_CAMPAIGN_ART_PIXELS: u64 = 2_000_000;

/// Maximum decoded campaign art pixels across all active/enabled mods (4M px).
// nocite: design #631 campaign art active pixel budget
pub const ACTIVE_CAMPAIGN_ART_PIXELS: u64 = 4_000_000;

/// Maximum decoded campaign art pixels across all installed local mods (8M px).
// nocite: design #631 campaign art local library pixel budget
pub const LOCAL_CAMPAIGN_ART_PIXELS: u64 = 8_000_000;

/// Maximum unique WAV cues declared in one campaign ZIP.
// nocite: design #631 campaign audio cue count bound
pub const MAX_CUES: usize = 16;

/// Maximum raw byte size of one campaign WAV cue file (8 MiB).
// nocite: design #631 campaign audio cue file byte bound
pub const MAX_CUE_FILE_BYTES: usize = mod_audio::MAX_FILE_BYTES;

/// Maximum decoded 16-bit PCM byte size of one campaign WAV cue (16 MiB).
// nocite: design #631 campaign audio cue decoded PCM bound
pub const MAX_CUE_DECODED_BYTES: usize = AUDIO_MAX_CUE_DECODED_BYTES;

/// Maximum duration of one campaign WAV cue in seconds (120 s).
// nocite: design #631 campaign audio cue duration bound
pub const MAX_CUE_SECONDS: u32 = AUDIO_MAX_CUE_SECONDS;

/// Maximum raw byte size of one mission scenario JSON file (64 KiB).
// nocite: design #631 campaign scenario file byte bound
pub const MAX_SCENARIO_BYTES: usize = 64 * 1024;

/// Maximum combined campaign JSON text bytes (locales + scenarios) per ZIP (512 KiB).
// nocite: design #631 campaign text per-ZIP byte budget
pub const MAX_CAMPAIGN_TEXT_BYTES: usize = 512 * 1024;

/// Maximum combined campaign JSON text bytes across active/enabled mods (2 MiB).
// nocite: design #631 campaign text active byte budget
pub const ACTIVE_CAMPAIGN_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// Maximum combined campaign JSON text bytes across installed local mods (8 MiB).
// nocite: design #631 campaign text local library byte budget
pub const LOCAL_CAMPAIGN_TEXT_BYTES: usize = 8 * 1024 * 1024;

/// Maximum length of a localized campaign or mission title.
// nocite: design #631 campaign title length cap
pub const MAX_TITLE_LEN: usize = 64;

/// Maximum length of a localized objective label.
// nocite: design #631 campaign objective label length cap
pub const MAX_OBJECTIVE_LEN: usize = 48;

/// Maximum length of a localized briefing intel or win/loss result text.
// nocite: design #631 campaign intel/result text length cap
pub const MAX_INTEL_LEN: usize = 1024;

/// Maximum length of a localized transmission banner message.
// nocite: design #631 campaign transmission text length cap
pub const MAX_TRANSMISSION_LEN: usize = 192;

/// Whether `s` is a valid campaign identifier (`^[a-z][a-z0-9_-]{0,23}$`).
pub fn valid_campaign_id(s: &str) -> bool {
    valid_mission_id(s)
}

/// Whether `s` is a valid campaign locale tag (`^[a-z]{2,3}(-[a-z0-9]{2,8})?$`).
pub fn valid_locale_tag(s: &str) -> bool {
    let (lang, rest) = match s.split_once('-') {
        Some((l, r)) => (l, Some(r)),
        None => (s, None),
    };
    let lang_ok = (2..=3).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_lowercase());
    let rest_ok = match rest {
        None => true,
        Some(r) => {
            (2..=8).contains(&r.len())
                && r.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        }
    };
    lang_ok && rest_ok
}

/// Whether `s` is trimmed, nonblank printable ASCII (`0x20..=0x7E`).
fn valid_ascii_text(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && s.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

/// Campaign mission player mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CampaignMode {
    /// Single human player versus one or more AI opponents.
    Solo,
    /// Two or more human players on the same team versus one or more AI opponents.
    Coop,
}

impl CampaignMode {
    /// Lowercase manifest representation (`"solo"` or `"coop"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solo => "solo",
            Self::Coop => "coop",
        }
    }
}

/// Shared immutable RGBA briefing/result image decoded from a validated single-frame PNG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignImage {
    /// Image width in pixels (`1..=1024`).
    pub width: u32,
    /// Image height in pixels (`1..=768`).
    pub height: u32,
    /// Tightly packed 8-bit RGBA pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl CampaignImage {
    /// Decoded pixel count (`width * height`).
    pub fn pixels(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// Validated flat localization table for one campaign language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignLocale {
    /// Lowercase locale tag (e.g. `"en"`, `"es"`, `"pt-br"`).
    pub id: String,
    /// Declared archive path.
    pub file: String,
    /// Flat key-to-string entries.
    pub entries: BTreeMap<String, String>,
}

/// Validated campaign art asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignArt {
    /// Resource ID referenced by missions.
    pub id: String,
    /// Declared archive path.
    pub file: String,
    /// Shared immutable decoded RGBA image.
    pub image: Arc<CampaignImage>,
}

/// Validated campaign WAV audio cue retained as raw shared bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignCue {
    /// Resource ID referenced by missions or transmissions.
    pub id: String,
    /// Declared archive path.
    pub file: String,
    /// Audio mixer bus (`Voice` or `Music`).
    pub bus: CueBus,
    /// Validated raw RIFF/WAVE bytes (decoded lazily on play).
    pub bytes: Arc<Vec<u8>>,
}

/// One declared public objective in a campaign mission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignObjective {
    /// Stable objective ID (`valid_campaign_id`, never `"mission_comms"`).
    pub id: String,
    /// Locale key for the objective display text (cap 48).
    pub text: String,
}

/// One declared transmission definition in a campaign mission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignTransmission {
    /// Stable transmission ID (`valid_campaign_id`; may equal an objective ID).
    pub id: String,
    /// Locale key for the transmission banner text (cap 192).
    pub text: String,
    /// Optional audio cue ID in the owning campaign's `cues` list.
    pub cue: Option<String>,
}

/// One declared house in a mission's scenario JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignScenarioHouse {
    /// Scenario house identifier (`valid_campaign_id`, never `"neutral"`).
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
    /// Optional named mod AI reference (only allowed for AI houses).
    pub ai: Option<String>,
}

/// One declared opening force in a mission's scenario JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignScenarioForce {
    /// Unit or building.
    pub kind: MissionForceKind,
    /// Exact rule type ID from the resolved ruleset.
    pub rule_id: String,
    /// Owning house (zero-based index into `houses`) or neutral.
    pub owner: MissionForceOwner,
    /// Target map cell.
    pub cell: CellXY,
    /// Initial facing (`0..=255`, always `0` for buildings).
    pub facing: u8,
}

/// Parsed, structurally validated scenario specification for one mission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignScenario {
    /// Declared player houses (humans first in author order, then AIs).
    pub houses: Vec<CampaignScenarioHouse>,
    /// Opening forces placed in author order (`1..=MAX_FORCES`).
    pub forces: Vec<CampaignScenarioForce>,
    /// Named map waypoints (`0..=MAX_WAYPOINTS`).
    pub waypoints: Vec<MissionWaypoint>,
    /// Named inclusive zones (`0..=MAX_ZONES`, each `<= MAX_ZONE_CELLS`).
    pub zones: Vec<MissionZone>,
}

impl CampaignScenario {
    /// Number of declared human houses (occupying indices `0..human_count`).
    pub fn human_count(&self) -> usize {
        self.houses
            .iter()
            .filter(|h| h.role == MissionHouseRole::Human)
            .count()
    }

    /// Number of declared AI opponent houses.
    pub fn ai_count(&self) -> usize {
        self.houses
            .iter()
            .filter(|h| h.role == MissionHouseRole::Ai)
            .count()
    }

    /// Convert to the deterministic [`MissionOpening`] consumed by `sim`.
    pub fn to_mission_opening(&self) -> MissionOpening {
        MissionOpening {
            houses: self
                .houses
                .iter()
                .map(|h| MissionHouse {
                    id: h.id.clone(),
                    role: h.role,
                    country: h.country.clone(),
                    team: h.team,
                    start: h.start,
                    credits: h.credits,
                })
                .collect(),
            forces: self
                .forces
                .iter()
                .map(|f| MissionForce {
                    kind: f.kind,
                    rule_id: f.rule_id.clone(),
                    owner: f.owner,
                    cell: f.cell,
                    facing: f.facing,
                })
                .collect(),
            waypoints: self.waypoints.clone(),
            zones: self.zones.clone(),
        }
    }
}

/// One validated mission entry inside a [`CampaignManifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignMission {
    /// Stable mission identifier (`valid_campaign_id`).
    pub id: String,
    /// Solo or co-op mode.
    pub mode: CampaignMode,
    /// Exact same-ZIP `maps[].name` referenced by this mission.
    pub map: String,
    /// Index of the referenced map in the owning [`super::ModPackage`]'s `maps` list.
    pub map_index: usize,
    /// Declared archive path of the scenario JSON file.
    pub scenario_file: String,
    /// Validated mission scenario data.
    pub scenario: CampaignScenario,
    /// Locale key for the mission title (cap 64).
    pub title: String,
    /// Locale key for the briefing intel text (cap 1024).
    pub intel: String,
    /// Optional briefing art resource ID.
    pub art: Option<String>,
    /// Optional briefing audio cue ID.
    pub cue: Option<String>,
    /// Resolved prerequisite mission IDs (all strictly earlier in `missions`).
    pub requires: Vec<String>,
    /// Declared public objectives in authored display order (`1..=8`).
    pub objectives: Vec<CampaignObjective>,
    /// Declared transmission definitions (`0..=16`).
    pub transmissions: Vec<CampaignTransmission>,
    /// Optional locale key for victory result text (cap 1024).
    pub win_text: Option<String>,
    /// Optional locale key for defeat result text (cap 1024).
    pub loss_text: Option<String>,
    /// Optional audio cue ID played on victory.
    pub win_cue: Option<String>,
    /// Optional audio cue ID played on defeat.
    pub loss_cue: Option<String>,
}

/// Fully validated, immutable campaign data owned by one [`super::ModPackage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignManifest {
    owner_id: String,
    owner_version: String,
    owner_zip_sha256: [u8; 32],
    /// Locale key for the campaign title (cap 64).
    pub title: String,
    /// Default fallback locale tag.
    pub default_locale: String,
    /// Validated locale tables in declaration order (`1..=8`).
    pub locales: Vec<CampaignLocale>,
    /// Validated briefing/result art images in declaration order (`0..=8`).
    pub art: Vec<CampaignArt>,
    /// Validated raw WAV audio cues in declaration order (`0..=16`).
    pub cues: Vec<CampaignCue>,
    /// Ordered campaign missions (`1..=16`).
    pub missions: Vec<CampaignMission>,
    art_pixels: u64,
    cue_audio_bytes: usize,
    text_bytes: usize,
}

impl CampaignManifest {
    /// Explicit package ID of the owning campaign ZIP.
    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    /// Declared package version of the owning campaign ZIP.
    pub fn owner_version(&self) -> &str {
        &self.owner_version
    }

    /// Full SHA-256 digest of the owning campaign ZIP bytes.
    pub fn owner_zip_sha256(&self) -> [u8; 32] {
        self.owner_zip_sha256
    }

    /// Total decoded campaign art pixels retained by this package.
    pub fn art_pixels(&self) -> u64 {
        self.art_pixels
    }

    /// Total raw WAV bytes retained across this campaign's audio cues.
    pub fn unique_audio_bytes(&self) -> usize {
        self.cue_audio_bytes
    }

    /// Total campaign JSON text bytes (locales + scenarios) charged to this package.
    pub fn text_bytes(&self) -> usize {
        self.text_bytes
    }

    /// Look up a mission by ID.
    pub fn mission(&self, id: &str) -> Option<&CampaignMission> {
        self.missions.iter().find(|m| m.id == id)
    }

    /// Look up a campaign art image by resource ID.
    pub fn art_by_id(&self, id: &str) -> Option<&CampaignArt> {
        self.art.iter().find(|a| a.id == id)
    }

    /// Look up a campaign WAV cue by resource ID.
    pub fn cue_by_id(&self, id: &str) -> Option<&CampaignCue> {
        self.cues.iter().find(|c| c.id == id)
    }

    /// Ordered locale tags declared by this campaign.
    pub fn locale_ids(&self) -> Vec<&str> {
        self.locales.iter().map(|l| l.id.as_str()).collect()
    }

    /// Resolve a requested locale tag against declared locales, falling back to
    /// [`Self::default_locale`] on mismatch or `None`.
    pub fn resolve_locale(&self, requested: Option<&str>) -> &str {
        if let Some(tag) = requested
            && let Some(loc) = self.locales.iter().find(|l| l.id == tag)
        {
            return &loc.id;
        }
        &self.default_locale
    }

    /// Look up localized string `key` in `locale`, falling back to
    /// [`Self::default_locale`] if `locale` is absent, unknown, or omits `key`.
    pub fn localize(&self, locale: Option<&str>, key: &str) -> Option<&str> {
        if let Some(tag) = locale
            && let Some(table) = self.locales.iter().find(|l| l.id == tag)
            && let Some(val) = table.entries.get(key)
        {
            return Some(val.as_str());
        }
        self.locales
            .iter()
            .find(|l| l.id == self.default_locale)
            .and_then(|table| table.entries.get(key))
            .map(String::as_str)
    }

    /// Whether `mission_id` has all prerequisite missions present in `completed`.
    pub fn is_mission_unlocked(&self, mission_id: &str, completed: &BTreeSet<String>) -> bool {
        self.mission(mission_id)
            .is_some_and(|m| m.requires.iter().all(|req| completed.contains(req)))
    }

    /// Validate a mission scenario against the final mounted ruleset, offered
    /// multiplayer countries, checked map metadata, and mounted named AI list,
    /// producing the deterministic `(MissionOpening, MissionRuntimeMeta, MissionKey)`
    /// triple.
    pub fn build_mission_opening(
        &self,
        mission: &CampaignMission,
        rules: &SimRules,
        offered_countries: &[String],
        map: &LayoutMeta,
        named_ais: &[&str],
        shared_inputs_digest: [u8; 32],
    ) -> Result<(MissionOpening, MissionRuntimeMeta, MissionKey), String> {
        check_scenario_against_map(&mission.scenario, map)
            .map_err(|why| format!("mission '{}': {why}", mission.id))?;

        // Validate house countries against final rules & offered_countries, and
        // validate named AI references against the mounted shared named AI list.
        for house in &mission.scenario.houses {
            let mut rule_matches = rules
                .country_names
                .iter()
                .enumerate()
                .filter(|(_, name)| name.as_str() == house.country);
            let Some((country_idx, _)) = rule_matches.next() else {
                return Err(format!(
                    "mission '{}' house '{}': unknown country '{}'",
                    mission.id, house.id, house.country
                ));
            };
            if rule_matches.next().is_some() {
                return Err(format!(
                    "mission '{}' house '{}': ambiguous country '{}'",
                    mission.id, house.id, house.country
                ));
            }
            if rules.countries.get(country_idx).is_none_or(|c| c.passive) {
                return Err(format!(
                    "mission '{}' house '{}': country '{}' cannot be passive",
                    mission.id, house.id, house.country
                ));
            }
            let offered_matches = offered_countries
                .iter()
                .filter(|c| c.as_str() == house.country)
                .count();
            if offered_matches != 1 {
                return Err(format!(
                    "mission '{}' house '{}': country '{}' must have a unique entry in offered countries",
                    mission.id, house.id, house.country
                ));
            }
            if let Some(ai_name) = &house.ai {
                let matches: Vec<usize> = named_ais
                    .iter()
                    .enumerate()
                    .filter_map(|(i, n)| n.eq_ignore_ascii_case(ai_name).then_some(i))
                    .collect();
                if matches.is_empty() {
                    return Err(format!(
                        "mission '{}' house '{}': unknown named AI '{}'",
                        mission.id, house.id, ai_name
                    ));
                }
                if matches.len() > 1 {
                    return Err(format!(
                        "mission '{}' house '{}': ambiguous named AI '{}'",
                        mission.id, house.id, ai_name
                    ));
                }
                if matches[0] >= glasnost_ai::scripts::MAX_MOD_AIS {
                    return Err(format!(
                        "mission '{}' house '{}': named AI '{}' index out of range",
                        mission.id, house.id, ai_name
                    ));
                }
            }
        }

        // Validate opening force rule type IDs unambiguously by kind against final rules.
        for (idx, force) in mission.scenario.forces.iter().enumerate() {
            match force.kind {
                MissionForceKind::Unit => {
                    let mut found = 0usize;
                    for kind in [Kind::Vehicle, Kind::Infantry, Kind::Aircraft] {
                        if glasnost_sim::objects::type_index(rules, kind, force.rule_id.as_bytes())
                            .is_some()
                        {
                            found += 1;
                        }
                    }
                    if found == 0 {
                        return Err(format!(
                            "mission '{}' force #{}: unknown unit type '{}'",
                            mission.id,
                            idx + 1,
                            force.rule_id
                        ));
                    }
                    if found > 1 {
                        return Err(format!(
                            "mission '{}' force #{}: ambiguous unit type '{}'",
                            mission.id,
                            idx + 1,
                            force.rule_id
                        ));
                    }
                }
                MissionForceKind::Building => {
                    if glasnost_sim::objects::type_index(
                        rules,
                        Kind::Building,
                        force.rule_id.as_bytes(),
                    )
                    .is_none()
                    {
                        return Err(format!(
                            "mission '{}' force #{}: unknown building type '{}'",
                            mission.id,
                            idx + 1,
                            force.rule_id
                        ));
                    }
                }
            }
        }

        let opening = mission.scenario.to_mission_opening();
        opening
            .validate()
            .map_err(|why| format!("mission '{}': {why}", mission.id))?;

        let key = MissionKey {
            owner_id: self.owner_id.clone(),
            owner_version: self.owner_version.clone(),
            owner_zip_sha256: self.owner_zip_sha256,
            mission_id: mission.id.clone(),
            map_name: mission.map.clone(),
            map_sha256: map.sha256(),
            shared_inputs_digest,
        };
        key.validate()?;

        let objective_ids = mission.objectives.iter().map(|o| o.id.clone()).collect();
        let transmission_ids = mission.transmissions.iter().map(|t| t.id.clone()).collect();
        let meta = MissionRuntimeMeta::from_opening(
            key.clone(),
            &opening,
            objective_ids,
            transmission_ids,
        )
        .map_err(|why| format!("mission '{}': {why}", mission.id))?;

        Ok((opening, meta, key))
    }
}

/// Validate a parsed [`CampaignScenario`] against checked [`LayoutMeta`]
/// without re-expanding the `.map` file.
pub fn check_scenario_against_map(
    scenario: &CampaignScenario,
    map_meta: &LayoutMeta,
) -> Result<(), String> {
    if map_meta.has_preplaced_objects() {
        return Err(
            "mission map must not declare [Structures], [Units] or [Infantry] sections".into(),
        );
    }
    let starts = map_meta.starts();
    if scenario.houses.len() > starts as usize {
        return Err(format!(
            "scenario declares {} houses, exceeding map start count ({starts})",
            scenario.houses.len()
        ));
    }
    for house in &scenario.houses {
        if house.start >= starts {
            return Err(format!(
                "house '{}' start {} is outside 0..{starts}",
                house.id, house.start
            ));
        }
    }
    for (i, force) in scenario.forces.iter().enumerate() {
        if !map_meta.is_usable(force.cell) {
            return Err(format!(
                "force #{} cell ({}, {}) is outside usable map bounds",
                i + 1,
                force.cell.x,
                force.cell.y
            ));
        }
    }
    for wp in &scenario.waypoints {
        if !map_meta.is_usable(wp.cell) {
            return Err(format!(
                "waypoint '{}' cell ({}, {}) is outside usable map bounds",
                wp.id, wp.cell.x, wp.cell.y
            ));
        }
    }
    for zone in &scenario.zones {
        for y in zone.y1..=zone.y2 {
            for x in zone.x1..=zone.x2 {
                if !map_meta.is_usable(CellXY::new(x, y)) {
                    return Err(format!(
                        "zone '{}' cell ({x}, {y}) is outside usable map bounds",
                        zone.id
                    ));
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Strict bounded JSON parsing helpers
// ---------------------------------------------------------------------------

/// Deserialize a JSON array of at most `limit` raw elements without trusting
/// any supplied size hint. Rejects `null` and non-arrays.
fn bounded_raw_list(raw: &RawValue, limit: usize) -> Result<Vec<&RawValue>, String> {
    struct Bounded(usize);

    impl<'de> de::Visitor<'de> for Bounded {
        type Value = Vec<&'de RawValue>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "an array of at most {} items", self.0)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                if items.len() == self.0 {
                    return Err(de::Error::invalid_length(items.len() + 1, &self));
                }
                items.push(item);
            }
            Ok(items)
        }
    }

    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(Bounded(limit))
        .map_err(|_| format!("expected an array of at most {limit} items"))
}

/// Deserialize a JSON array of at most `limit` strings without trusting size hints.
fn bounded_string_list(raw: &RawValue, limit: usize) -> Result<Vec<String>, String> {
    struct BoundedStrings(usize);

    impl<'de> de::Visitor<'de> for BoundedStrings {
        type Value = Vec<String>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "an array of at most {} strings", self.0)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element::<String>()? {
                if items.len() == self.0 {
                    return Err(de::Error::invalid_length(items.len() + 1, &self));
                }
                items.push(item);
            }
            Ok(items)
        }
    }

    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(BoundedStrings(limit))
        .map_err(|_| format!("expected an array of at most {limit} strings"))
}

/// Parse a strict non-negative decimal JSON integer (`0` or `[1-9][0-9]*`).
/// Rejects floats (`1.0`), exponents (`1e2`), signs (`-1`, `+1`), nulls, strings,
/// booleans, and out-of-range values.
fn parse_strict_nonneg_u64(raw: &RawValue, field: &str) -> Result<u64, String> {
    let s = raw.get();
    let b = s.as_bytes();
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) || (b.len() > 1 && b[0] == b'0') {
        return Err(format!("{field}: expected a non-negative integer"));
    }
    s.parse::<u64>()
        .map_err(|_| format!("{field}: integer out of range"))
}

fn parse_strict_u8(raw: &RawValue, field: &str) -> Result<u8, String> {
    let v = parse_strict_nonneg_u64(raw, field)?;
    u8::try_from(v).map_err(|_| format!("{field}: integer out of range 0..=255"))
}

fn parse_strict_u32(raw: &RawValue, field: &str) -> Result<u32, String> {
    let v = parse_strict_nonneg_u64(raw, field)?;
    u32::try_from(v).map_err(|_| format!("{field}: integer out of range"))
}

fn parse_strict_nonneg_i32(raw: &RawValue, field: &str) -> Result<i32, String> {
    let v = parse_strict_nonneg_u64(raw, field)?;
    i32::try_from(v).map_err(|_| format!("{field}: integer out of range"))
}

/// Parse a strict flat `key -> string` locale JSON file, rejecting non-objects,
/// duplicate keys, invalid keys, non-string values, control/non-ASCII/untrimmed
/// strings, and entry counts exceeding [`MAX_LOCALE_ENTRIES`].
fn parse_locale_json(bytes: &[u8]) -> Result<BTreeMap<String, String>, String> {
    if bytes.len() > MAX_LOCALE_BYTES {
        return Err(format!(
            "locale file exceeds {} KiB",
            MAX_LOCALE_BYTES / 1024
        ));
    }
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a flat JSON object".into());
    }

    struct LocaleVisitor;

    impl<'de> de::Visitor<'de> for LocaleVisitor {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a flat object mapping locale keys to trimmed printable ASCII strings")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if out.len() == MAX_LOCALE_ENTRIES {
                    return Err(de::Error::custom(format!(
                        "locale exceeds {MAX_LOCALE_ENTRIES} entries"
                    )));
                }
                if !valid_campaign_id(&key) {
                    return Err(de::Error::custom("invalid locale key"));
                }
                let val: String = map.next_value()?;
                if !valid_ascii_text(&val) {
                    return Err(de::Error::custom(
                        "locale value must be trimmed nonblank printable ASCII",
                    ));
                }
                if val.len() > MAX_INTEL_LEN {
                    return Err(de::Error::custom(format!(
                        "locale value exceeds {MAX_INTEL_LEN} bytes"
                    )));
                }
                if out.insert(key, val).is_some() {
                    return Err(de::Error::custom("duplicate locale key"));
                }
            }
            Ok(out)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(bytes);
    let table = de.deserialize_map(LocaleVisitor).map_err(|e| {
        let msg = e.to_string();
        if let Some((reason, _)) = msg.rsplit_once(" at line ") {
            format!("line {}, column {}: {reason}", e.line(), e.column())
        } else {
            format!(
                "line {}, column {}: invalid locale JSON",
                e.line(),
                e.column()
            )
        }
    })?;
    de.end().map_err(|e| {
        format!(
            "line {}, column {}: trailing JSON data",
            e.line(),
            e.column()
        )
    })?;
    Ok(table)
}

// ---------------------------------------------------------------------------
// Manifest-level campaign declaration (validated in Manifest::parse & pack)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(super) struct LocaleDecl {
    pub(super) id: String,
    pub(super) file: String,
}

#[derive(Clone, Debug)]
pub(super) struct ArtDecl {
    pub(super) id: String,
    pub(super) file: String,
}

#[derive(Clone, Debug)]
pub(super) struct CueDecl {
    pub(super) id: String,
    pub(super) file: String,
    pub(super) bus: CueBus,
}

#[derive(Clone, Debug)]
pub(super) struct MissionDecl {
    pub(super) id: String,
    pub(super) mode: CampaignMode,
    pub(super) map: String,
    pub(super) map_index: usize,
    pub(super) scenario: String,
    pub(super) title: String,
    pub(super) intel: String,
    pub(super) art: Option<String>,
    pub(super) cue: Option<String>,
    pub(super) requires: Vec<String>,
    pub(super) objectives: Vec<CampaignObjective>,
    pub(super) transmissions: Vec<CampaignTransmission>,
    pub(super) win_text: Option<String>,
    pub(super) loss_text: Option<String>,
    pub(super) win_cue: Option<String>,
    pub(super) loss_cue: Option<String>,
}

/// Validated `mod.json` `campaign` declaration before archive payloads are read.
#[derive(Clone, Debug)]
pub(super) struct CampaignDecl {
    pub(super) title: String,
    pub(super) default_locale: String,
    pub(super) locales: Vec<LocaleDecl>,
    pub(super) art: Vec<ArtDecl>,
    pub(super) cues: Vec<CueDecl>,
    pub(super) missions: Vec<MissionDecl>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCampaign<'a> {
    title: String,
    default_locale: String,
    #[serde(borrow)]
    locales: &'a RawValue,
    #[serde(default, borrow, deserialize_with = "present")]
    art: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    cues: Option<&'a RawValue>,
    #[serde(borrow)]
    missions: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLocale {
    id: String,
    file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArt {
    id: String,
    file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCue {
    id: String,
    file: String,
    bus: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMission<'a> {
    id: String,
    mode: String,
    map: String,
    scenario: String,
    title: String,
    intel: String,
    #[serde(default, deserialize_with = "present")]
    art: Option<String>,
    #[serde(default, deserialize_with = "present")]
    cue: Option<String>,
    #[serde(default, borrow, deserialize_with = "present")]
    requires: Option<&'a RawValue>,
    #[serde(borrow)]
    objectives: &'a RawValue,
    #[serde(default, borrow, deserialize_with = "present")]
    transmissions: Option<&'a RawValue>,
    #[serde(default, deserialize_with = "present")]
    win_text: Option<String>,
    #[serde(default, deserialize_with = "present")]
    loss_text: Option<String>,
    #[serde(default, deserialize_with = "present")]
    win_cue: Option<String>,
    #[serde(default, deserialize_with = "present")]
    loss_cue: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawObjective {
    id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTransmission {
    id: String,
    text: String,
    #[serde(default, deserialize_with = "present")]
    cue: Option<String>,
}

fn check_unique_file(
    seen_files: &mut BTreeSet<String>,
    path: &str,
    ext: &str,
    label: &str,
) -> Result<(), String> {
    let key = archive::key(path).map_err(|why| format!("{label}: {why}"))?;
    if !key.ends_with(ext) {
        return Err(format!("{label}: expected a {ext} file"));
    }
    if !seen_files.insert(key) {
        return Err(format!(
            "{label}: duplicate file path (reuse resources by ID, not path alias)"
        ));
    }
    Ok(())
}

/// Parse and structurally validate `mod.json`'s `campaign` object against the
/// owning package's declared `maps[].name` list.
pub(super) fn parse_decl(raw: &RawValue, raw_map_names: &[String]) -> Result<CampaignDecl, String> {
    let raw_c: RawCampaign<'_> =
        object(raw.get().as_bytes()).map_err(|why| format!("mod.json campaign: {why}"))?;

    if !valid_campaign_id(&raw_c.title) {
        return Err("mod.json campaign.title: invalid locale key".into());
    }
    if !valid_locale_tag(&raw_c.default_locale) {
        return Err("mod.json campaign.default_locale: invalid locale tag".into());
    }

    let mut seen_files = BTreeSet::new();

    // 1. Locales (1..=8)
    let raw_locales = bounded_raw_list(raw_c.locales, MAX_LOCALES)
        .map_err(|why| format!("mod.json campaign.locales: {why}"))?;
    if raw_locales.is_empty() {
        return Err("mod.json campaign.locales: declare at least 1 locale".into());
    }
    let mut locales = Vec::with_capacity(raw_locales.len());
    let mut locale_ids = BTreeSet::new();
    for (i, item) in raw_locales.into_iter().enumerate() {
        let n = i + 1;
        let loc: RawLocale = object(item.get().as_bytes())
            .map_err(|why| format!("mod.json campaign.locales[{n}]: {why}"))?;
        if !valid_locale_tag(&loc.id) {
            return Err(format!(
                "mod.json campaign.locales[{n}]: invalid locale tag"
            ));
        }
        if !locale_ids.insert(loc.id.clone()) {
            return Err(format!(
                "mod.json campaign.locales[{n}]: duplicate locale '{}'",
                loc.id
            ));
        }
        check_unique_file(
            &mut seen_files,
            &loc.file,
            ".json",
            &format!("mod.json campaign.locales[{n}]"),
        )?;
        locales.push(LocaleDecl {
            id: loc.id,
            file: loc.file,
        });
    }
    if !locale_ids.contains(&raw_c.default_locale) {
        return Err(format!(
            "mod.json campaign.default_locale '{}' is not declared in locales",
            raw_c.default_locale
        ));
    }

    // 2. Art (0..=8)
    let mut art = Vec::new();
    let mut art_ids = BTreeSet::new();
    if let Some(raw_art_val) = raw_c.art {
        let raw_art = bounded_raw_list(raw_art_val, MAX_ART_FILES)
            .map_err(|why| format!("mod.json campaign.art: {why}"))?;
        for (i, item) in raw_art.into_iter().enumerate() {
            let n = i + 1;
            let a: RawArt = object(item.get().as_bytes())
                .map_err(|why| format!("mod.json campaign.art[{n}]: {why}"))?;
            if !valid_campaign_id(&a.id) {
                return Err(format!("mod.json campaign.art[{n}]: invalid art id"));
            }
            if !art_ids.insert(a.id.clone()) {
                return Err(format!(
                    "mod.json campaign.art[{n}]: duplicate art id '{}'",
                    a.id
                ));
            }
            check_unique_file(
                &mut seen_files,
                &a.file,
                ".png",
                &format!("mod.json campaign.art[{n}]"),
            )?;
            art.push(ArtDecl {
                id: a.id,
                file: a.file,
            });
        }
    }

    // 3. Cues (0..=16)
    let mut cues = Vec::new();
    let mut cue_ids = BTreeSet::new();
    if let Some(raw_cues_val) = raw_c.cues {
        let raw_cues = bounded_raw_list(raw_cues_val, MAX_CUES)
            .map_err(|why| format!("mod.json campaign.cues: {why}"))?;
        for (i, item) in raw_cues.into_iter().enumerate() {
            let n = i + 1;
            let c: RawCue = object(item.get().as_bytes())
                .map_err(|why| format!("mod.json campaign.cues[{n}]: {why}"))?;
            if !valid_campaign_id(&c.id) {
                return Err(format!("mod.json campaign.cues[{n}]: invalid cue id"));
            }
            if !cue_ids.insert(c.id.clone()) {
                return Err(format!(
                    "mod.json campaign.cues[{n}]: duplicate cue id '{}'",
                    c.id
                ));
            }
            let bus = match c.bus.as_str() {
                "voice" => CueBus::Voice,
                "music" => CueBus::Music,
                _ => {
                    return Err(format!(
                        "mod.json campaign.cues[{n}]: bus must be 'voice' or 'music'"
                    ));
                }
            };
            check_unique_file(
                &mut seen_files,
                &c.file,
                ".wav",
                &format!("mod.json campaign.cues[{n}]"),
            )?;
            cues.push(CueDecl {
                id: c.id,
                file: c.file,
                bus,
            });
        }
    }

    // 4. Missions (1..=16)
    let raw_missions = bounded_raw_list(raw_c.missions, MAX_MISSIONS)
        .map_err(|why| format!("mod.json campaign.missions: {why}"))?;
    if raw_missions.is_empty() {
        return Err("mod.json campaign.missions: declare at least 1 mission".into());
    }
    let mut missions: Vec<MissionDecl> = Vec::with_capacity(raw_missions.len());
    let mut mission_ids = BTreeSet::new();
    for (i, item) in raw_missions.into_iter().enumerate() {
        let n = i + 1;
        let rm: RawMission<'_> = object(item.get().as_bytes())
            .map_err(|why| format!("mod.json campaign.missions[{n}]: {why}"))?;
        if !valid_campaign_id(&rm.id) {
            return Err(format!(
                "mod.json campaign.missions[{n}]: invalid mission id"
            ));
        }
        if !mission_ids.insert(rm.id.clone()) {
            return Err(format!(
                "mod.json campaign.missions[{n}]: duplicate mission id '{}'",
                rm.id
            ));
        }
        let mode = match rm.mode.as_str() {
            "solo" => CampaignMode::Solo,
            "coop" => CampaignMode::Coop,
            _ => {
                return Err(format!(
                    "mod.json campaign.missions[{n}] '{}': mode must be 'solo' or 'coop'",
                    rm.id
                ));
            }
        };
        let map_index = raw_map_names
            .iter()
            .position(|name| name == &rm.map)
            .ok_or_else(|| {
                format!(
                    "mod.json campaign.missions[{n}] '{}': unknown same-ZIP map '{}'",
                    rm.id, rm.map
                )
            })?;
        check_unique_file(
            &mut seen_files,
            &rm.scenario,
            ".json",
            &format!("mod.json campaign.missions[{n}] '{}'", rm.id),
        )?;
        if !valid_campaign_id(&rm.title) {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': invalid title locale key",
                rm.id
            ));
        }
        if !valid_campaign_id(&rm.intel) {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': invalid intel locale key",
                rm.id
            ));
        }
        if let Some(ref art_ref) = rm.art
            && (!valid_campaign_id(art_ref) || !art_ids.contains(art_ref))
        {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': unknown art id '{}'",
                rm.id, art_ref
            ));
        }
        if let Some(ref cue_ref) = rm.cue
            && (!valid_campaign_id(cue_ref) || !cue_ids.contains(cue_ref))
        {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': unknown cue id '{}'",
                rm.id, cue_ref
            ));
        }
        if let Some(ref k) = rm.win_text
            && !valid_campaign_id(k)
        {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': invalid win_text locale key",
                rm.id
            ));
        }
        if let Some(ref k) = rm.loss_text
            && !valid_campaign_id(k)
        {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': invalid loss_text locale key",
                rm.id
            ));
        }
        if let Some(ref cue_ref) = rm.win_cue
            && (!valid_campaign_id(cue_ref) || !cue_ids.contains(cue_ref))
        {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': unknown win_cue id '{}'",
                rm.id, cue_ref
            ));
        }
        if let Some(ref cue_ref) = rm.loss_cue
            && (!valid_campaign_id(cue_ref) || !cue_ids.contains(cue_ref))
        {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': unknown loss_cue id '{}'",
                rm.id, cue_ref
            ));
        }

        // DAG prerequisites: omitted => previous mission (except first); explicit [] => root.
        let requires = match rm.requires {
            None => {
                if let Some(prev) = missions.last() {
                    vec![prev.id.clone()]
                } else {
                    Vec::new()
                }
            }
            Some(raw_req) => {
                let list = bounded_string_list(raw_req, MAX_MISSIONS - 1).map_err(|why| {
                    format!(
                        "mod.json campaign.missions[{n}] '{}' requires: {why}",
                        rm.id
                    )
                })?;
                let mut seen_req = BTreeSet::new();
                for req in &list {
                    if !valid_campaign_id(req) {
                        return Err(format!(
                            "mod.json campaign.missions[{n}] '{}' requires: invalid mission id",
                            rm.id
                        ));
                    }
                    if !seen_req.insert(req.as_str()) {
                        return Err(format!(
                            "mod.json campaign.missions[{n}] '{}' requires: duplicate prerequisite '{req}'",
                            rm.id
                        ));
                    }
                    if !missions.iter().any(|prev| prev.id == *req) {
                        return Err(format!(
                            "mod.json campaign.missions[{n}] '{}' requires: '{req}' must reference an earlier mission",
                            rm.id
                        ));
                    }
                }
                list
            }
        };

        // Objectives (1..=8), rejecting reserved `mission_comms`.
        let raw_objs = bounded_raw_list(rm.objectives, MAX_OBJECTIVES).map_err(|why| {
            format!(
                "mod.json campaign.missions[{n}] '{}' objectives: {why}",
                rm.id
            )
        })?;
        if raw_objs.is_empty() {
            return Err(format!(
                "mod.json campaign.missions[{n}] '{}': declare at least 1 objective",
                rm.id
            ));
        }
        let mut objectives = Vec::with_capacity(raw_objs.len());
        let mut obj_ids = BTreeSet::new();
        for (j, item) in raw_objs.into_iter().enumerate() {
            let obj: RawObjective = object(item.get().as_bytes()).map_err(|why| {
                format!(
                    "mod.json campaign.missions[{n}] '{}' objective {}: {why}",
                    rm.id,
                    j + 1
                )
            })?;
            if !valid_campaign_id(&obj.id) || obj.id == COMMS_KEY {
                return Err(format!(
                    "mod.json campaign.missions[{n}] '{}' objective {}: invalid or reserved objective id '{}'",
                    rm.id,
                    j + 1,
                    obj.id
                ));
            }
            if !obj_ids.insert(obj.id.clone()) {
                return Err(format!(
                    "mod.json campaign.missions[{n}] '{}' objective {}: duplicate objective id '{}'",
                    rm.id,
                    j + 1,
                    obj.id
                ));
            }
            if !valid_campaign_id(&obj.text) {
                return Err(format!(
                    "mod.json campaign.missions[{n}] '{}' objective {}: invalid text locale key",
                    rm.id,
                    j + 1
                ));
            }
            objectives.push(CampaignObjective {
                id: obj.id,
                text: obj.text,
            });
        }

        // Transmissions (0..=16); IDs may match objective IDs.
        let mut transmissions = Vec::new();
        if let Some(raw_txs_val) = rm.transmissions {
            let raw_txs = bounded_raw_list(raw_txs_val, MAX_TRANSMISSIONS).map_err(|why| {
                format!(
                    "mod.json campaign.missions[{n}] '{}' transmissions: {why}",
                    rm.id
                )
            })?;
            let mut tx_ids = BTreeSet::new();
            for (j, item) in raw_txs.into_iter().enumerate() {
                let tx: RawTransmission = object(item.get().as_bytes()).map_err(|why| {
                    format!(
                        "mod.json campaign.missions[{n}] '{}' transmission {}: {why}",
                        rm.id,
                        j + 1
                    )
                })?;
                if !valid_campaign_id(&tx.id) {
                    return Err(format!(
                        "mod.json campaign.missions[{n}] '{}' transmission {}: invalid id",
                        rm.id,
                        j + 1
                    ));
                }
                if !tx_ids.insert(tx.id.clone()) {
                    return Err(format!(
                        "mod.json campaign.missions[{n}] '{}' transmission {}: duplicate id '{}'",
                        rm.id,
                        j + 1,
                        tx.id
                    ));
                }
                if !valid_campaign_id(&tx.text) {
                    return Err(format!(
                        "mod.json campaign.missions[{n}] '{}' transmission {}: invalid text locale key",
                        rm.id,
                        j + 1
                    ));
                }
                if let Some(ref cue_ref) = tx.cue
                    && (!valid_campaign_id(cue_ref) || !cue_ids.contains(cue_ref))
                {
                    return Err(format!(
                        "mod.json campaign.missions[{n}] '{}' transmission {}: unknown cue id '{}'",
                        rm.id,
                        j + 1,
                        cue_ref
                    ));
                }
                transmissions.push(CampaignTransmission {
                    id: tx.id,
                    text: tx.text,
                    cue: tx.cue,
                });
            }
        }

        missions.push(MissionDecl {
            id: rm.id,
            mode,
            map: rm.map,
            map_index,
            scenario: rm.scenario,
            title: rm.title,
            intel: rm.intel,
            art: rm.art,
            cue: rm.cue,
            requires,
            objectives,
            transmissions,
            win_text: rm.win_text,
            loss_text: rm.loss_text,
            win_cue: rm.win_cue,
            loss_cue: rm.loss_cue,
        });
    }

    Ok(CampaignDecl {
        title: raw_c.title,
        default_locale: raw_c.default_locale,
        locales,
        art,
        cues,
        missions,
    })
}

// ---------------------------------------------------------------------------
// Scenario JSON parsing
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScenario<'a> {
    #[serde(borrow)]
    houses: &'a RawValue,
    #[serde(borrow)]
    forces: &'a RawValue,
    #[serde(default, borrow, deserialize_with = "present")]
    waypoints: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    zones: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHouse<'a> {
    id: String,
    role: String,
    country: String,
    #[serde(borrow)]
    team: &'a RawValue,
    #[serde(borrow)]
    start: &'a RawValue,
    #[serde(borrow)]
    credits: &'a RawValue,
    #[serde(default, deserialize_with = "present")]
    ai: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawForce<'a> {
    kind: String,
    #[serde(rename = "type")]
    rule_id: String,
    owner: String,
    #[serde(borrow)]
    x: &'a RawValue,
    #[serde(borrow)]
    y: &'a RawValue,
    #[serde(default, borrow, deserialize_with = "present")]
    facing: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWaypoint<'a> {
    id: String,
    #[serde(borrow)]
    x: &'a RawValue,
    #[serde(borrow)]
    y: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawZone<'a> {
    id: String,
    #[serde(borrow)]
    x1: &'a RawValue,
    #[serde(borrow)]
    y1: &'a RawValue,
    #[serde(borrow)]
    x2: &'a RawValue,
    #[serde(borrow)]
    y2: &'a RawValue,
}

fn parse_scenario_json(bytes: &[u8], mode: CampaignMode) -> Result<CampaignScenario, String> {
    if bytes.len() > MAX_SCENARIO_BYTES {
        return Err(format!(
            "scenario exceeds {} KiB",
            MAX_SCENARIO_BYTES / 1024
        ));
    }
    let raw: RawScenario<'_> = object(bytes)?;

    // 1. Houses (2..=MAX_SLOTS)
    let raw_houses =
        bounded_raw_list(raw.houses, MAX_SLOTS).map_err(|why| format!("houses: {why}"))?;
    if raw_houses.len() < 2 {
        return Err("houses: declare at least 2 houses".into());
    }
    let mut houses = Vec::with_capacity(raw_houses.len());
    let mut house_indices: BTreeMap<String, u8> = BTreeMap::new();
    let mut seen_starts = BTreeSet::new();
    let mut seen_ai = false;
    let mut human_count = 0usize;
    let mut ai_count = 0usize;
    let mut human_team: Option<u8> = None;

    for (i, item) in raw_houses.into_iter().enumerate() {
        let n = i + 1;
        let rh: RawHouse<'_> =
            object(item.get().as_bytes()).map_err(|why| format!("houses[{n}]: {why}"))?;
        if !valid_campaign_id(&rh.id) || rh.id == NEUTRAL_OWNER_ID {
            return Err(format!("houses[{n}]: invalid house id '{}'", rh.id));
        }
        if house_indices.contains_key(&rh.id) {
            return Err(format!("houses[{n}]: duplicate house id '{}'", rh.id));
        }
        let role = match rh.role.as_str() {
            "human" => MissionHouseRole::Human,
            "ai" => MissionHouseRole::Ai,
            _ => {
                return Err(format!(
                    "houses[{n}] '{}': role must be 'human' or 'ai'",
                    rh.id
                ));
            }
        };
        if !valid_rule_id(&rh.country) {
            return Err(format!("houses[{n}] '{}': invalid country id", rh.id));
        }
        let team = parse_strict_u8(rh.team, &format!("houses[{n}] '{}'.team", rh.id))?;
        if !(1..=TEAMS).contains(&team) {
            return Err(format!(
                "houses[{n}] '{}': team {team} must be in 1..={TEAMS}",
                rh.id
            ));
        }
        let start = parse_strict_u32(rh.start, &format!("houses[{n}] '{}'.start", rh.id))?;
        if start >= MAX_SLOTS as u32 {
            return Err(format!(
                "houses[{n}] '{}': start {start} must be in 0..{MAX_SLOTS}",
                rh.id
            ));
        }
        if !seen_starts.insert(start) {
            return Err(format!("houses[{n}] '{}': duplicate start {start}", rh.id));
        }
        let credits =
            parse_strict_nonneg_i32(rh.credits, &format!("houses[{n}] '{}'.credits", rh.id))?;
        if credits > MAX_CREDITS {
            return Err(format!(
                "houses[{n}] '{}': credits {credits} exceeds {MAX_CREDITS}",
                rh.id
            ));
        }
        match role {
            MissionHouseRole::Human => {
                if seen_ai {
                    return Err("houses: all human houses must precede AI houses".into());
                }
                if rh.ai.is_some() {
                    return Err(format!(
                        "houses[{n}] '{}': human house cannot specify an ai strategy",
                        rh.id
                    ));
                }
                human_count += 1;
                match human_team {
                    None => human_team = Some(team),
                    Some(t) if t != team => {
                        return Err("houses: all human houses must share one team".into());
                    }
                    Some(_) => {}
                }
            }
            MissionHouseRole::Ai => {
                seen_ai = true;
                ai_count += 1;
                if human_team == Some(team) {
                    return Err(format!(
                        "houses[{n}] '{}': AI house cannot share the human team",
                        rh.id
                    ));
                }
                if let Some(ref ai_name) = rh.ai
                    && !valid_label(ai_name, 24)
                {
                    return Err(format!(
                        "houses[{n}] '{}': invalid named AI reference",
                        rh.id
                    ));
                }
            }
        }
        house_indices.insert(rh.id.clone(), i as u8);
        houses.push(CampaignScenarioHouse {
            id: rh.id,
            role,
            country: rh.country,
            team,
            start,
            credits,
            ai: rh.ai,
        });
    }

    match mode {
        CampaignMode::Solo if human_count != 1 => {
            return Err(format!(
                "solo mission requires exactly 1 human house, got {human_count}"
            ));
        }
        CampaignMode::Coop if human_count < 2 => {
            return Err(format!(
                "co-op mission requires at least 2 human houses, got {human_count}"
            ));
        }
        _ => {}
    }
    if ai_count == 0 {
        return Err("mission requires at least 1 AI house".into());
    }

    // 2. Forces (1..=MAX_FORCES)
    let raw_forces =
        bounded_raw_list(raw.forces, MAX_FORCES).map_err(|why| format!("forces: {why}"))?;
    if raw_forces.is_empty() {
        return Err("forces: declare at least 1 opening force".into());
    }
    let mut forces = Vec::with_capacity(raw_forces.len());
    let mut house_has_force = vec![false; houses.len()];
    for (i, item) in raw_forces.into_iter().enumerate() {
        let n = i + 1;
        let rf: RawForce<'_> =
            object(item.get().as_bytes()).map_err(|why| format!("forces[{n}]: {why}"))?;
        let kind = match rf.kind.as_str() {
            "unit" => MissionForceKind::Unit,
            "building" => MissionForceKind::Building,
            _ => {
                return Err(format!("forces[{n}]: kind must be 'unit' or 'building'"));
            }
        };
        if !valid_rule_id(&rf.rule_id) {
            return Err(format!("forces[{n}]: invalid rule type id"));
        }
        let owner = if rf.owner == NEUTRAL_OWNER_ID {
            MissionForceOwner::Neutral
        } else if let Some(&idx) = house_indices.get(&rf.owner) {
            house_has_force[usize::from(idx)] = true;
            MissionForceOwner::House(idx)
        } else {
            return Err(format!("forces[{n}]: unknown owner '{}'", rf.owner));
        };
        let x = parse_strict_nonneg_i32(rf.x, &format!("forces[{n}].x"))?;
        let y = parse_strict_nonneg_i32(rf.y, &format!("forces[{n}].y"))?;
        if !(WINDOW_MIN..=WINDOW_MAX).contains(&x) || !(WINDOW_MIN..=WINDOW_MAX).contains(&y) {
            return Err(format!("forces[{n}]: cell ({x}, {y}) out of range"));
        }
        let facing = match (kind, rf.facing) {
            (MissionForceKind::Building, Some(_)) => {
                return Err(format!(
                    "forces[{n}]: facing is only allowed on mobile units"
                ));
            }
            (MissionForceKind::Building, None) => 0,
            (MissionForceKind::Unit, None) => 0,
            (MissionForceKind::Unit, Some(raw_f)) => {
                parse_strict_u8(raw_f, &format!("forces[{n}].facing"))?
            }
        };
        forces.push(CampaignScenarioForce {
            kind,
            rule_id: rf.rule_id,
            owner,
            cell: CellXY::new(x, y),
            facing,
        });
    }
    for (i, has_force) in house_has_force.into_iter().enumerate() {
        if !has_force {
            return Err(format!(
                "house '{}' must have at least one opening force",
                houses[i].id
            ));
        }
    }

    // 3. Waypoints (0..=MAX_WAYPOINTS)
    let mut waypoints = Vec::new();
    if let Some(raw_wps_val) = raw.waypoints {
        let raw_wps = bounded_raw_list(raw_wps_val, MAX_WAYPOINTS)
            .map_err(|why| format!("waypoints: {why}"))?;
        let mut wp_ids = BTreeSet::new();
        for (i, item) in raw_wps.into_iter().enumerate() {
            let n = i + 1;
            let rw: RawWaypoint<'_> =
                object(item.get().as_bytes()).map_err(|why| format!("waypoints[{n}]: {why}"))?;
            if !valid_campaign_id(&rw.id) {
                return Err(format!("waypoints[{n}]: invalid waypoint id"));
            }
            if !wp_ids.insert(rw.id.clone()) {
                return Err(format!("waypoints[{n}]: duplicate waypoint id '{}'", rw.id));
            }
            let x = parse_strict_nonneg_i32(rw.x, &format!("waypoints[{n}].x"))?;
            let y = parse_strict_nonneg_i32(rw.y, &format!("waypoints[{n}].y"))?;
            if !(WINDOW_MIN..=WINDOW_MAX).contains(&x) || !(WINDOW_MIN..=WINDOW_MAX).contains(&y) {
                return Err(format!(
                    "waypoints[{n}] '{}': cell ({x}, {y}) out of range",
                    rw.id
                ));
            }
            waypoints.push(MissionWaypoint {
                id: rw.id,
                cell: CellXY::new(x, y),
            });
        }
    }

    // 4. Zones (0..=MAX_ZONES)
    let mut zones = Vec::new();
    if let Some(raw_zones_val) = raw.zones {
        let raw_zones =
            bounded_raw_list(raw_zones_val, MAX_ZONES).map_err(|why| format!("zones: {why}"))?;
        let mut zone_ids = BTreeSet::new();
        for (i, item) in raw_zones.into_iter().enumerate() {
            let n = i + 1;
            let rz: RawZone<'_> =
                object(item.get().as_bytes()).map_err(|why| format!("zones[{n}]: {why}"))?;
            if !valid_campaign_id(&rz.id) {
                return Err(format!("zones[{n}]: invalid zone id"));
            }
            if !zone_ids.insert(rz.id.clone()) {
                return Err(format!("zones[{n}]: duplicate zone id '{}'", rz.id));
            }
            let x1 = parse_strict_nonneg_i32(rz.x1, &format!("zones[{n}].x1"))?;
            let y1 = parse_strict_nonneg_i32(rz.y1, &format!("zones[{n}].y1"))?;
            let x2 = parse_strict_nonneg_i32(rz.x2, &format!("zones[{n}].x2"))?;
            let y2 = parse_strict_nonneg_i32(rz.y2, &format!("zones[{n}].y2"))?;
            if !(WINDOW_MIN..=WINDOW_MAX).contains(&x1)
                || !(WINDOW_MIN..=WINDOW_MAX).contains(&y1)
                || !(WINDOW_MIN..=WINDOW_MAX).contains(&x2)
                || !(WINDOW_MIN..=WINDOW_MAX).contains(&y2)
                || x1 > x2
                || y1 > y2
            {
                return Err(format!("zones[{n}] '{}': invalid zone bounds", rz.id));
            }
            let width = i64::from(x2) - i64::from(x1) + 1;
            let height = i64::from(y2) - i64::from(y1) + 1;
            if width
                .checked_mul(height)
                .is_none_or(|area| area > MAX_ZONE_CELLS)
            {
                return Err(format!(
                    "zones[{n}] '{}': exceeds {MAX_ZONE_CELLS} cells",
                    rz.id
                ));
            }
            zones.push(MissionZone {
                id: rz.id,
                x1,
                y1,
                x2,
                y2,
            });
        }
    }

    let scenario = CampaignScenario {
        houses,
        forces,
        waypoints,
        zones,
    };
    // Double-check against deterministic `MissionOpening::validate`.
    scenario.to_mission_opening().validate()?;
    Ok(scenario)
}

// ---------------------------------------------------------------------------
// Single-frame PNG validation & bounded decoding
// ---------------------------------------------------------------------------

/// Inspect raw PNG chunks without allocating pixel buffers, validating
/// signature, IHDR dimensions (`<= 1024x768`), single-frame (rejecting APNG
/// `acTL`/`fcTL`/`fdAT`), and complete `IEND`.
fn inspect_single_frame_png(bytes: &[u8]) -> Result<(u32, u32), String> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || !bytes.starts_with(PNG_SIG) {
        return Err("expected a valid PNG file".into());
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return Err("invalid PNG header (missing IHDR)".into());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 || width > MAX_ART_WIDTH || height > MAX_ART_HEIGHT {
        return Err(format!(
            "campaign art dimensions {width}x{height} exceed {MAX_ART_WIDTH}x{MAX_ART_HEIGHT}"
        ));
    }
    let mut offset = 8usize;
    let mut saw_iend = false;
    while offset < bytes.len() {
        if bytes.len() - offset < 12 {
            return Err("truncated PNG chunk header".into());
        }
        let len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        let chunk_type = &bytes[offset + 4..offset + 8];
        let next = offset
            .checked_add(12)
            .and_then(|n| n.checked_add(len))
            .ok_or_else(|| "invalid PNG chunk length".to_owned())?;
        if next > bytes.len() {
            return Err("truncated PNG chunk data".into());
        }
        if matches!(chunk_type, b"acTL" | b"fcTL" | b"fdAT") {
            return Err("animated/multi-frame PNG is not supported for campaign art".into());
        }
        offset = next;
        if chunk_type == b"IEND" {
            saw_iend = true;
            break;
        }
    }
    if !saw_iend || offset != bytes.len() {
        return Err("invalid or truncated PNG (missing IEND or trailing data)".into());
    }
    Ok((width, height))
}

fn decode_campaign_png(
    bytes: &[u8],
    remaining_pkg_pixels: u64,
    remaining_global_pixels: u64,
) -> Result<Arc<CampaignImage>, String> {
    if bytes.len() > MAX_ART_FILE_BYTES {
        return Err(format!(
            "campaign art file exceeds {} MiB",
            MAX_ART_FILE_BYTES / (1024 * 1024)
        ));
    }
    let (width, height) = inspect_single_frame_png(bytes)?;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| "campaign art pixel count overflow".to_owned())?;
    if pixels > remaining_pkg_pixels {
        return Err("campaign art exceeds 2M pixel per-ZIP budget".into());
    }
    if pixels > remaining_global_pixels {
        return Err("combined campaign art exceeds pixel budget".into());
    }
    if image::guess_format(bytes).ok() != Some(ImageFormat::Png) {
        return Err("image header does not match PNG format".into());
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ART_WIDTH);
    limits.max_image_height = Some(MAX_ART_HEIGHT);
    // 1024 * 768 * 4 = 3 MiB; cap decoder allocations at 16 MiB.
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|_| "invalid or oversized PNG header")?;
    let (dw, dh) = decoder.dimensions();
    if (dw, dh) != (width, height) {
        return Err("PNG header dimensions mismatch".into());
    }
    let rgba = DynamicImage::from_decoder(decoder)
        .map_err(|_| "invalid PNG image data")?
        .into_rgba8()
        .into_raw();
    Ok(Arc::new(CampaignImage {
        width,
        height,
        rgba,
    }))
}

// ---------------------------------------------------------------------------
// Archive loader
// ---------------------------------------------------------------------------

/// Prior and global budget limits supplied when loading a campaign from a ZIP.
pub(super) struct LoadLimits {
    pub(super) prior_art_pixels: u64,
    pub(super) art_pixel_limit: u64,
    pub(super) prior_text_bytes: usize,
    pub(super) text_byte_limit: usize,
    pub(super) pkg_prior_audio_bytes: usize,
    pub(super) prior_audio_bytes: usize,
    pub(super) audio_byte_limit: usize,
}

/// Collect shortest referencing length caps for every locale key referenced by `decl`.
fn referenced_key_caps<'a>(decl: &'a CampaignDecl) -> BTreeMap<&'a str, usize> {
    fn record<'a>(caps: &mut BTreeMap<&'a str, usize>, key: &'a str, cap: usize) {
        caps.entry(key)
            .and_modify(|existing| *existing = (*existing).min(cap))
            .or_insert(cap);
    }
    let mut caps: BTreeMap<&'a str, usize> = BTreeMap::new();
    record(&mut caps, &decl.title, MAX_TITLE_LEN);
    for m in &decl.missions {
        record(&mut caps, &m.title, MAX_TITLE_LEN);
        record(&mut caps, &m.intel, MAX_INTEL_LEN);
        if let Some(ref k) = m.win_text {
            record(&mut caps, k, MAX_INTEL_LEN);
        }
        if let Some(ref k) = m.loss_text {
            record(&mut caps, k, MAX_INTEL_LEN);
        }
        for obj in &m.objectives {
            record(&mut caps, &obj.text, MAX_OBJECTIVE_LEN);
        }
        for tx in &m.transmissions {
            record(&mut caps, &tx.text, MAX_TRANSMISSION_LEN);
        }
    }
    caps
}

/// Load, validate, and decode all campaign locales, art PNGs, WAV cues, and
/// mission scenarios from `files`, checking every map reference against the
/// already-validated `map_metas` without re-expanding any `.map` file.
#[allow(clippy::too_many_arguments)]
pub(super) async fn load_from_archive(
    decl: CampaignDecl,
    owner_id: String,
    owner_version: String,
    owner_zip_sha256: [u8; 32],
    files: &mut Files,
    map_metas: &[LayoutMeta],
    limits: LoadLimits,
    work: &mut Work,
) -> Result<CampaignManifest, String> {
    let mut pkg_text_bytes = 0usize;
    let mut total_text_bytes = limits.prior_text_bytes;
    let mut charge_text = |len: usize, label: &str| -> Result<(), String> {
        let next_pkg = pkg_text_bytes
            .checked_add(len)
            .ok_or_else(|| format!("{label}: campaign text byte overflow"))?;
        if next_pkg > MAX_CAMPAIGN_TEXT_BYTES {
            return Err(format!(
                "{label}: campaign text exceeds {} KiB per-ZIP budget",
                MAX_CAMPAIGN_TEXT_BYTES / 1024
            ));
        }
        let next_total = total_text_bytes
            .checked_add(len)
            .ok_or_else(|| format!("{label}: combined campaign text byte overflow"))?;
        if next_total > limits.text_byte_limit {
            let mib = limits.text_byte_limit / (1024 * 1024);
            return Err(format!(
                "{label}: combined campaign text exceeds {mib} MiB budget"
            ));
        }
        pkg_text_bytes = next_pkg;
        total_text_bytes = next_total;
        Ok(())
    };

    // 1. Load & validate locale JSON tables.
    let key_caps = referenced_key_caps(&decl);
    let mut locales = Vec::with_capacity(decl.locales.len());
    for loc in &decl.locales {
        let data = files
            .take(&loc.file, ".json")
            .map_err(|why| format!("Campaign locale '{}': {why}", loc.id))?;
        work.checkpoint(data.len().max(16 * 1024)).await?;
        charge_text(data.len(), &format!("Campaign locale '{}'", loc.id))?;
        let entries = parse_locale_json(&data)
            .map_err(|why| format!("Campaign locale '{}': {why}", loc.id))?;
        locales.push(CampaignLocale {
            id: loc.id.clone(),
            file: loc.file.clone(),
            entries,
        });
    }

    // Verify default locale covers every referenced key, no translation defines
    // extra keys absent in default, and every locale enforces the shortest
    // referencing length cap.
    let default_entries = &locales
        .iter()
        .find(|l| l.id == decl.default_locale)
        .ok_or_else(|| "Campaign missing default locale table".to_owned())?
        .entries;
    for (&key, &cap) in &key_caps {
        let Some(val) = default_entries.get(key) else {
            return Err(format!(
                "Campaign default locale '{}' is missing key '{key}'",
                decl.default_locale
            ));
        };
        if val.len() > cap {
            return Err(format!(
                "Campaign locale '{}' key '{key}' exceeds {cap} characters",
                decl.default_locale
            ));
        }
    }
    for loc in &locales {
        if loc.id == decl.default_locale {
            continue;
        }
        for (key, val) in &loc.entries {
            if !default_entries.contains_key(key) {
                return Err(format!(
                    "Campaign locale '{}' defines unknown key '{key}' absent in default locale '{}'",
                    loc.id, decl.default_locale
                ));
            }
            if let Some(&cap) = key_caps.get(key.as_str())
                && val.len() > cap
            {
                return Err(format!(
                    "Campaign locale '{}' key '{key}' exceeds {cap} characters",
                    loc.id
                ));
            }
        }
    }

    // 2. Load & validate single-frame campaign art PNGs.
    let mut pkg_art_pixels = 0u64;
    let mut total_art_pixels = limits.prior_art_pixels;
    let mut art = Vec::with_capacity(decl.art.len());
    for a in &decl.art {
        let data = files
            .take(&a.file, ".png")
            .map_err(|why| format!("Campaign art '{}': {why}", a.id))?;
        work.checkpoint(data.len().max(64 * 1024)).await?;
        let rem_pkg = MAX_CAMPAIGN_ART_PIXELS.saturating_sub(pkg_art_pixels);
        let rem_global = limits.art_pixel_limit.saturating_sub(total_art_pixels);
        let image = decode_campaign_png(&data, rem_pkg, rem_global)
            .map_err(|why| format!("Campaign art '{}': {why}", a.id))?;
        let px = image.pixels();
        pkg_art_pixels = pkg_art_pixels
            .checked_add(px)
            .ok_or_else(|| "campaign art pixel budget overflow".to_owned())?;
        total_art_pixels = total_art_pixels
            .checked_add(px)
            .ok_or_else(|| "combined campaign art pixel budget overflow".to_owned())?;
        art.push(CampaignArt {
            id: a.id.clone(),
            file: a.file.clone(),
            image,
        });
    }

    // 3. Load & validate WAV audio cues without decoding whole library to PCM.
    let mut pkg_cue_audio_bytes = 0usize;
    let mut pkg_combined_audio_bytes = limits.pkg_prior_audio_bytes;
    let mut total_audio_bytes = limits.prior_audio_bytes;
    let mut cues = Vec::with_capacity(decl.cues.len());
    for c in &decl.cues {
        let data = files
            .take(&c.file, ".wav")
            .map_err(|why| format!("Campaign cue '{}': {why}", c.id))?;
        work.checkpoint(data.len().max(64 * 1024)).await?;
        if data.len() > MAX_CUE_FILE_BYTES {
            return Err(format!(
                "Campaign cue '{}': file exceeds {} MiB",
                c.id,
                MAX_CUE_FILE_BYTES / (1024 * 1024)
            ));
        }
        let next_pkg_cue = pkg_cue_audio_bytes
            .checked_add(data.len())
            .ok_or_else(|| "campaign audio byte overflow".to_owned())?;
        let next_pkg_audio = pkg_combined_audio_bytes
            .checked_add(data.len())
            .ok_or_else(|| "campaign audio byte overflow".to_owned())?;
        if next_pkg_audio > mod_audio::MAX_AUDIO_BYTES {
            return Err(format!(
                "Campaign cue '{}': combined audio exceeds {} MiB budget",
                c.id,
                mod_audio::MAX_AUDIO_BYTES / (1024 * 1024)
            ));
        }
        let next_total_audio = total_audio_bytes
            .checked_add(data.len())
            .ok_or_else(|| "combined mod audio byte overflow".to_owned())?;
        if next_total_audio > limits.audio_byte_limit {
            let mib = limits.audio_byte_limit / (1024 * 1024);
            return Err(format!(
                "Campaign cue '{}': combined mod audio exceeds {mib} MiB budget",
                c.id
            ));
        }
        validate_wav_within_duration(&data, MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS)
            .map_err(|why| format!("Campaign cue '{}': {why}", c.id))?;
        pkg_cue_audio_bytes = next_pkg_cue;
        pkg_combined_audio_bytes = next_pkg_audio;
        total_audio_bytes = next_total_audio;
        cues.push(CampaignCue {
            id: c.id.clone(),
            file: c.file.clone(),
            bus: c.bus,
            bytes: Arc::new(data),
        });
    }

    // 4. Load & validate mission scenario JSON files against checked map_metas.
    let mut missions = Vec::with_capacity(decl.missions.len());
    for m in decl.missions {
        let data = files
            .take(&m.scenario, ".json")
            .map_err(|why| format!("Campaign mission '{}': {why}", m.id))?;
        work.checkpoint(data.len().max(16 * 1024)).await?;
        charge_text(data.len(), &format!("Campaign mission '{}'", m.id))?;
        let scenario = parse_scenario_json(&data, m.mode)
            .map_err(|why| format!("Campaign mission '{}' scenario: {why}", m.id))?;
        let map_meta = map_metas.get(m.map_index).ok_or_else(|| {
            format!(
                "Campaign mission '{}': map '{}' missing from package",
                m.id, m.map
            )
        })?;
        check_scenario_against_map(&scenario, map_meta)
            .map_err(|why| format!("Campaign mission '{}': {why}", m.id))?;
        missions.push(CampaignMission {
            id: m.id,
            mode: m.mode,
            map: m.map,
            map_index: m.map_index,
            scenario_file: m.scenario,
            scenario,
            title: m.title,
            intel: m.intel,
            art: m.art,
            cue: m.cue,
            requires: m.requires,
            objectives: m.objectives,
            transmissions: m.transmissions,
            win_text: m.win_text,
            loss_text: m.loss_text,
            win_cue: m.win_cue,
            loss_cue: m.loss_cue,
        });
    }

    Ok(CampaignManifest {
        owner_id,
        owner_version,
        owner_zip_sha256,
        title: decl.title,
        default_locale: decl.default_locale,
        locales,
        art,
        cues,
        missions,
        art_pixels: pkg_art_pixels,
        cue_audio_bytes: pkg_cue_audio_bytes,
        text_bytes: pkg_text_bytes,
    })
}
