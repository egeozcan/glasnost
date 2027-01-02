//! Local campaign progress (`campaign.progress=`) and detached co-op mission
//! interruption evidence (`rejoin.mission=`) persistence (design #631).
//!
//! Each `campaign.progress=` line is compact JSON:
//! `[1, mod_id, version, zip_sha256_hex, locale_or_null, [completed_mission_id, ...]]`.
//! Rows are kept in most-recently-edited order (newest first), bounded to
//! [`MAX_ROWS`] entries, [`MAX_LINE`] bytes per row, and [`MAX_BYTES`] total.
//!
//! At most one `rejoin.mission=` line holds the detached co-op interruption
//! record (format [`INTERRUPTION_FORMAT`], `<= MAX_INTERRUPTION_LINE` bytes).
//! Malformed, oversized, or duplicate lines are ignored/invalidated without
//! affecting unrelated settings.

use crate::game::mod_package::valid_version;
use serde::{Deserialize, Serialize};

// nocite: design #631, independent version and storage budget including line framing.
/// Storage format version for `campaign.progress=` lines.
pub const FORMAT: u8 = 1;
/// Maximum persisted campaign progress rows (newest-edited first).
pub const MAX_ROWS: usize = 64;
/// Maximum byte length of one `campaign.progress=` line, including framing.
pub const MAX_LINE: usize = 2048;
/// Maximum cumulative bytes across all `campaign.progress=` lines.
pub const MAX_BYTES: usize = 128 * 1024;
/// Maximum completed mission IDs stored per campaign row.
pub const MAX_COMPLETED: usize = 16;

/// Storage format version for `rejoin.mission=` lines.
pub const INTERRUPTION_FORMAT: u8 = 1;
/// Maximum byte length of the `rejoin.mission=` line, including framing.
pub const MAX_INTERRUPTION_LINE: usize = 2048;

const PROGRESS_PREFIX: &str = "campaign.progress=";
const INTERRUPTION_PREFIX: &str = "rejoin.mission=";
const MAX_MOD_ID: usize = 64;
const MAX_ROOM_CODE: usize = 64;

/// Whether `s` is a valid persisted campaign `mod_id` (1..=64 printable ASCII, non-empty).
pub fn valid_campaign_mod_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=MAX_MOD_ID).contains(&b.len()) && b.iter().all(|c| c.is_ascii_graphic())
}

/// Whether `s` matches a valid campaign locale tag `^[a-z]{2,3}(-[a-z0-9]{2,8})?$`.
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

/// Whether `s` matches a valid campaign mission/key identifier `^[a-z][a-z0-9_-]{0,23}$`.
pub fn valid_campaign_key(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=24).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

fn parse_lower_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.as_bytes();
    if b.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = (digit(b[2 * i])? << 4) | digit(b[2 * i + 1])?;
    }
    Some(out)
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Exact campaign archive identity scoping local progression and locale choice.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProgressKey {
    /// Declared manifest `id` of the campaign package.
    pub mod_id: String,
    /// Declared manifest `version` of the campaign package (mandatory, non-empty).
    pub version: String,
    /// SHA-256 digest of the original campaign ZIP archive.
    pub zip_sha256: [u8; 32],
}

impl ProgressKey {
    /// Constructs a validated key, returning `None` if `mod_id` or `version` is invalid.
    pub fn new(
        mod_id: impl Into<String>,
        version: impl Into<String>,
        zip_sha256: [u8; 32],
    ) -> Option<Self> {
        let key = Self {
            mod_id: mod_id.into(),
            version: version.into(),
            zip_sha256,
        };
        key.is_valid().then_some(key)
    }

    /// Whether `mod_id` and `version` satisfy the persistence bounds.
    pub fn is_valid(&self) -> bool {
        valid_campaign_mod_id(&self.mod_id) && valid_version(&self.version)
    }
}

/// Persisted local state for one exact campaign archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressRow {
    /// Exact campaign archive identity.
    pub key: ProgressKey,
    /// Optional player-selected locale tag for this campaign.
    pub locale: Option<String>,
    /// Unique declared mission IDs completed locally (0..=16).
    pub completed: Vec<String>,
}

impl ProgressRow {
    fn parse(json: &str) -> Option<Self> {
        type RawRow = (u8, String, String, String, Option<String>, Vec<String>);
        let (format, mod_id, version, sha_hex, locale, completed_raw): RawRow =
            serde_json::from_str(json).ok()?;
        if format != FORMAT
            || !valid_campaign_mod_id(&mod_id)
            || !valid_version(&version)
            || locale.as_deref().is_some_and(|l| !valid_locale_tag(l))
            || completed_raw.len() > MAX_COMPLETED
        {
            return None;
        }
        let zip_sha256 = parse_lower_hex::<32>(&sha_hex)?;
        let mut completed = Vec::with_capacity(completed_raw.len());
        for (i, mission_id) in completed_raw.iter().enumerate() {
            if !valid_campaign_key(mission_id)
                || completed_raw[..i].iter().any(|prev| prev == mission_id)
            {
                return None;
            }
            completed.push(mission_id.clone());
        }
        Some(Self {
            key: ProgressKey {
                mod_id,
                version,
                zip_sha256,
            },
            locale,
            completed,
        })
    }

    fn is_empty(&self) -> bool {
        self.locale.is_none() && self.completed.is_empty()
    }

    fn is_valid(&self) -> bool {
        self.key.is_valid()
            && self.locale.as_deref().is_none_or(valid_locale_tag)
            && self.completed.len() <= MAX_COMPLETED
            && self.completed.iter().enumerate().all(|(i, id)| {
                valid_campaign_key(id) && !self.completed[..i].iter().any(|prev| prev == id)
            })
    }
}

/// Bounded incremental reader for `campaign.progress=` lines.
///
/// Enforces per-line and cumulative byte budgets before JSON parsing, and
/// keeps duplicate campaign identities poisoned across the entire file so a
/// third occurrence cannot revive an ambiguous row.
#[derive(Default)]
pub(super) struct Reader {
    bytes: usize,
    rows: Vec<(ProgressRow, bool)>,
}

impl Reader {
    pub(super) fn read(&mut self, line_len: usize, json: &str) {
        let bytes = line_len.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        if bytes > MAX_LINE || self.bytes > MAX_BYTES {
            return;
        }
        let Some(row) = ProgressRow::parse(json) else {
            return;
        };
        if let Some((_, poisoned)) = self.rows.iter_mut().find(|(r, _)| r.key == row.key) {
            *poisoned = true;
        } else if self.rows.len() < MAX_ROWS {
            self.rows.push((row, false));
        }
    }

    pub(super) fn finish(self) -> CampaignProgress {
        let rows = self
            .rows
            .into_iter()
            .filter_map(|(row, poisoned)| (!poisoned && !row.is_empty()).then_some(row))
            .collect();
        CampaignProgress(rows)
    }
}

/// Recently edited local campaign progress and locale selections.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CampaignProgress(Vec<ProgressRow>);

impl CampaignProgress {
    /// Returns the stored row for `key`, if any.
    pub fn row(&self, key: &ProgressKey) -> Option<&ProgressRow> {
        self.0.iter().find(|r| &r.key == key)
    }

    /// Returns all stored rows in most-recently-edited order (newest first).
    pub fn rows(&self) -> &[ProgressRow] {
        &self.0
    }

    /// Returns whether no campaign progress rows are stored.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the completed mission IDs for `key` (empty slice if none).
    pub fn completed(&self, key: &ProgressKey) -> &[String] {
        self.row(key).map_or(&[], |r| r.completed.as_slice())
    }

    /// Returns the selected locale tag for `key`, if any.
    pub fn locale(&self, key: &ProgressKey) -> Option<&str> {
        self.row(key).and_then(|r| r.locale.as_deref())
    }

    /// Records local completion of `mission_id` for `key`.
    ///
    /// Returns `true` iff state changed. On change, moves the row to the front
    /// and trims to [`MAX_ROWS`].
    pub fn record_completion(&mut self, key: ProgressKey, mission_id: &str) -> bool {
        if !key.is_valid() || !valid_campaign_key(mission_id) {
            return false;
        }
        if let Some(idx) = self.0.iter().position(|r| r.key == key) {
            if self.0[idx].completed.iter().any(|m| m == mission_id)
                || self.0[idx].completed.len() >= MAX_COMPLETED
            {
                return false;
            }
            let mut row = self.0.remove(idx);
            row.completed.push(mission_id.to_owned());
            self.0.insert(0, row);
            self.0.truncate(MAX_ROWS);
            true
        } else {
            self.0.insert(
                0,
                ProgressRow {
                    key,
                    locale: None,
                    completed: vec![mission_id.to_owned()],
                },
            );
            self.0.truncate(MAX_ROWS);
            true
        }
    }

    /// Updates the player-selected locale for `key`.
    ///
    /// Returns `true` iff state changed. On change, moves a non-empty row to
    /// the front and trims to [`MAX_ROWS`], or removes the row if both locale
    /// and completions become empty.
    pub fn set_locale(&mut self, key: ProgressKey, locale: Option<String>) -> bool {
        if !key.is_valid() || locale.as_deref().is_some_and(|l| !valid_locale_tag(l)) {
            return false;
        }
        if let Some(idx) = self.0.iter().position(|r| r.key == key) {
            if self.0[idx].locale == locale {
                return false;
            }
            let mut row = self.0.remove(idx);
            row.locale = locale;
            if !row.is_empty() {
                self.0.insert(0, row);
                self.0.truncate(MAX_ROWS);
            }
            true
        } else {
            if locale.is_none() {
                return false;
            }
            self.0.insert(
                0,
                ProgressRow {
                    key,
                    locale,
                    completed: Vec::new(),
                },
            );
            self.0.truncate(MAX_ROWS);
            true
        }
    }

    /// Removes all stored progress and locale preference for `key`.
    ///
    /// Returns `true` iff a row was removed.
    pub fn reset_campaign(&mut self, key: &ProgressKey) -> bool {
        if let Some(idx) = self.0.iter().position(|r| &r.key == key) {
            self.0.remove(idx);
            true
        } else {
            false
        }
    }

    /// Clears all stored campaign progress rows.
    ///
    /// Returns `true` iff any row was removed.
    pub fn clear_all(&mut self) -> bool {
        if self.0.is_empty() {
            false
        } else {
            self.0.clear();
            true
        }
    }

    /// Writes `campaign.progress=` lines into `text`, enforcing per-line and
    /// cumulative byte caps.
    pub fn write_to(&self, text: &mut String) {
        let mut written = 0usize;
        for row in self.0.iter().take(MAX_ROWS) {
            if row.is_empty() || !row.is_valid() {
                continue;
            }
            let sha_hex = encode_lower_hex(&row.key.zip_sha256);
            let fields = (
                FORMAT,
                &row.key.mod_id,
                &row.key.version,
                &sha_hex,
                &row.locale,
                &row.completed,
            );
            if let Ok(json) = serde_json::to_string(&fields) {
                let line_bytes = PROGRESS_PREFIX.len() + json.len() + 1;
                if line_bytes <= MAX_LINE && written.saturating_add(line_bytes) <= MAX_BYTES {
                    text.push_str(PROGRESS_PREFIX);
                    text.push_str(&json);
                    text.push('\n');
                    written += line_bytes;
                }
            }
        }
    }
}

/// Terminal mission report captured locally at or before interruption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinalReportRecord {
    /// Total completed simulation ticks (`saved_base + ran`).
    pub completed_ticks: i32,
    /// Session frames run in this launch (`ran > h`).
    pub ran: u32,
    /// Rolling 32-byte periodic checkpoint chain at the terminal boundary.
    pub chain: [u8; 32],
    /// Finalized mission `Game::state_hash` at the terminal boundary.
    pub state_hash: [u8; 32],
    /// Encoded terminal outcome discriminant.
    pub result: u8,
}

/// Detached co-op mission interruption evidence persisted on `rejoin.mission=`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionInterruption {
    /// Room code (non-empty ASCII alphanumeric, matching `Rejoin::code`).
    pub room_code: String,
    /// Fresh 16-byte public game instance issued by Hub at `Begin`.
    pub instance: [u8; 16],
    /// Canonical 32-byte digest of shared `StartInfo`.
    pub start_info_digest: [u8; 32],
    /// Local original human slot index.
    pub slot: u8,
    /// Hub-issued per-slot interruption generation.
    pub interruption_gen: u64,
    /// Highest observed nonterminal `Session::ran`.
    pub h: u32,
    /// Highest observed periodic checkpoint count.
    pub checkpoint_count: u32,
    /// Rolling 32-byte periodic checkpoint chain at `checkpoint_count`.
    pub checkpoint_chain: [u8; 32],
    /// Derived human-surrender eligibility mask at `h`.
    pub surrender_mask: u8,
    /// Ordered 32-byte human-surrender history digest at `h`.
    pub surrender_digest: [u8; 32],
    /// `Game::state_hash` at `h`, present when interrupted while nonterminal.
    pub state_hash_at_h: Option<[u8; 32]>,
    /// Locally reached final report `F`, if any (even if unsent).
    pub final_report: Option<FinalReportRecord>,
    /// Sticky veto from local mismatch, desync, or Hub abort/failure.
    pub veto: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireFinalReport {
    completed_ticks: i32,
    ran: u32,
    chain: String,
    state_hash: String,
    result: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireMissionInterruption {
    format: u8,
    room_code: String,
    instance: String,
    start_info_digest: String,
    slot: u8,
    interruption_gen: u64,
    h: u32,
    checkpoint_count: u32,
    checkpoint_chain: String,
    surrender_mask: u8,
    surrender_digest: String,
    state_hash_at_h: Option<String>,
    final_report: Option<WireFinalReport>,
    veto: bool,
}

impl MissionInterruption {
    /// Checks structural and cross-field invariants on this record.
    pub fn is_valid(&self) -> bool {
        if self.room_code.is_empty()
            || self.room_code.len() > MAX_ROOM_CODE
            || !self.room_code.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return false;
        }
        if let Some(ref f) = self.final_report
            && (self.h >= f.ran || i64::from(f.completed_ticks) < i64::from(f.ran))
        {
            return false;
        }
        if self.final_report.is_none() && !self.veto && self.state_hash_at_h.is_none() {
            return false;
        }
        true
    }

    /// Serializes this record to compact JSON if valid.
    pub fn to_json(&self) -> Option<String> {
        if !self.is_valid() {
            return None;
        }
        let wire = WireMissionInterruption {
            format: INTERRUPTION_FORMAT,
            room_code: self.room_code.clone(),
            instance: encode_lower_hex(&self.instance),
            start_info_digest: encode_lower_hex(&self.start_info_digest),
            slot: self.slot,
            interruption_gen: self.interruption_gen,
            h: self.h,
            checkpoint_count: self.checkpoint_count,
            checkpoint_chain: encode_lower_hex(&self.checkpoint_chain),
            surrender_mask: self.surrender_mask,
            surrender_digest: encode_lower_hex(&self.surrender_digest),
            state_hash_at_h: self.state_hash_at_h.as_ref().map(|h| encode_lower_hex(h)),
            final_report: self.final_report.as_ref().map(|f| WireFinalReport {
                completed_ticks: f.completed_ticks,
                ran: f.ran,
                chain: encode_lower_hex(&f.chain),
                state_hash: encode_lower_hex(&f.state_hash),
                result: f.result,
            }),
            veto: self.veto,
        };
        serde_json::to_string(&wire).ok()
    }

    /// Parses and validates a compact JSON record.
    pub fn parse_json(json: &str) -> Option<Self> {
        let wire: WireMissionInterruption = serde_json::from_str(json).ok()?;
        if wire.format != INTERRUPTION_FORMAT {
            return None;
        }
        let record = Self {
            room_code: wire.room_code,
            instance: parse_lower_hex::<16>(&wire.instance)?,
            start_info_digest: parse_lower_hex::<32>(&wire.start_info_digest)?,
            slot: wire.slot,
            interruption_gen: wire.interruption_gen,
            h: wire.h,
            checkpoint_count: wire.checkpoint_count,
            checkpoint_chain: parse_lower_hex::<32>(&wire.checkpoint_chain)?,
            surrender_mask: wire.surrender_mask,
            surrender_digest: parse_lower_hex::<32>(&wire.surrender_digest)?,
            state_hash_at_h: match wire.state_hash_at_h {
                Some(s) => Some(parse_lower_hex::<32>(&s)?),
                None => None,
            },
            final_report: match wire.final_report {
                Some(f) => Some(FinalReportRecord {
                    completed_ticks: f.completed_ticks,
                    ran: f.ran,
                    chain: parse_lower_hex::<32>(&f.chain)?,
                    state_hash: parse_lower_hex::<32>(&f.state_hash)?,
                    result: f.result,
                }),
                None => None,
            },
            veto: wire.veto,
        };
        record.is_valid().then_some(record)
    }

    /// Appends a `rejoin.mission=<json>\n` line to `text` if valid and within
    /// [`MAX_INTERRUPTION_LINE`].
    pub fn write_to(&self, text: &mut String) {
        if let Some(json) = self.to_json()
            && INTERRUPTION_PREFIX.len() + json.len() < MAX_INTERRUPTION_LINE
        {
            text.push_str(INTERRUPTION_PREFIX);
            text.push_str(&json);
            text.push('\n');
        }
    }
}

/// Bounded single-record reader for `rejoin.mission=` lines.
///
/// Any duplicate `rejoin.mission=` line invalidates the record completely, and
/// lines exceeding [`MAX_INTERRUPTION_LINE`] are rejected before JSON parsing.
#[derive(Default)]
pub(super) struct InterruptionReader {
    seen: u32,
    record: Option<MissionInterruption>,
}

impl InterruptionReader {
    pub(super) fn read(&mut self, line_len: usize, json: &str) {
        self.seen = self.seen.saturating_add(1);
        if self.seen > 1 {
            self.record = None;
            return;
        }
        let bytes = line_len.saturating_add(1);
        if bytes > MAX_INTERRUPTION_LINE {
            return;
        }
        self.record = MissionInterruption::parse_json(json);
    }

    pub(super) fn finish(self) -> Option<MissionInterruption> {
        (self.seen == 1).then_some(self.record).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn key(id: &str, version: &str, fill: u8) -> ProgressKey {
        ProgressKey::new(id, version, [fill; 32]).expect("valid progress key")
    }

    fn progress_line(
        id: &str,
        version: &str,
        fill: u8,
        locale: Option<&str>,
        done: &[&str],
    ) -> String {
        let sha = encode_lower_hex(&[fill; 32]);
        let row = serde_json::json!([FORMAT, id, version, sha, locale, done]);
        format!("{PROGRESS_PREFIX}{row}\n")
    }

    fn sample_interruption(terminal: bool, veto: bool) -> MissionInterruption {
        MissionInterruption {
            room_code: "CAMP2027".into(),
            instance: [0x11; 16],
            start_info_digest: [0x22; 32],
            slot: 1,
            interruption_gen: 7,
            h: 45,
            checkpoint_count: 1,
            checkpoint_chain: [0x33; 32],
            surrender_mask: 0b0000_0010,
            surrender_digest: [0x44; 32],
            state_hash_at_h: Some([0x55; 32]),
            final_report: terminal.then_some(FinalReportRecord {
                completed_ticks: 160,
                ran: 60,
                chain: [0x66; 32],
                state_hash: [0x77; 32],
                result: 1,
            }),
            veto,
        }
    }

    #[test]
    fn campaign_progress_round_trips_and_maintains_lru_order() {
        let k1 = key("harbor-ops", "1.0.0", 0xaa);
        let k2 = key("harbor-ops", "1.1.0", 0xbb);
        let k3 = key("desert-run", "2.0", 0xcc);

        let mut p = CampaignProgress::default();
        assert!(p.is_empty());
        assert!(p.completed(&k1).is_empty());
        assert_eq!(p.locale(&k1), None);

        assert!(p.record_completion(k1.clone(), "m01_bay"));
        assert!(!p.record_completion(k1.clone(), "m01_bay"));
        assert!(p.set_locale(k1.clone(), Some("es-419".into())));
        assert!(!p.set_locale(k1.clone(), Some("es-419".into())));

        assert!(p.record_completion(k2.clone(), "m01_bay"));
        assert!(p.record_completion(k2.clone(), "m02_dock"));
        assert!(p.set_locale(k3.clone(), Some("fr".into())));

        // Most recently edited order: k3, k2, k1.
        assert_eq!(
            p.rows().iter().map(|r| &r.key).collect::<Vec<_>>(),
            vec![&k3, &k2, &k1]
        );

        // Touching k1 moves it back to the front.
        assert!(p.record_completion(k1.clone(), "m02_raid"));
        assert_eq!(
            p.rows().iter().map(|r| &r.key).collect::<Vec<_>>(),
            vec![&k1, &k3, &k2]
        );
        assert_eq!(p.completed(&k1), &["m01_bay", "m02_raid"][..]);
        assert_eq!(p.locale(&k1), Some("es-419"));

        // Clearing locale on a row with no completions removes the empty row.
        assert!(p.set_locale(k3.clone(), None));
        assert!(p.row(&k3).is_none());
        assert!(!p.set_locale(k3.clone(), None));

        let s = Settings {
            sound: 42,
            campaign_progress: p.clone(),
            ..Settings::default()
        };
        let text = s.to_text();
        assert_eq!(text.matches(PROGRESS_PREFIX).count(), 2);
        let parsed = Settings::from_text(&text);
        assert_eq!(parsed.sound, 42);
        assert_eq!(parsed.campaign_progress, p);

        // Reset one campaign, then clear all.
        assert!(p.reset_campaign(&k2));
        assert!(!p.reset_campaign(&k2));
        assert!(p.row(&k2).is_none());
        assert!(p.row(&k1).is_some());
        assert!(p.clear_all());
        assert!(!p.clear_all());
        assert!(p.is_empty());
    }

    #[test]
    fn campaign_progress_enforces_row_cap_and_mutation_validation() {
        let mut p = CampaignProgress::default();
        for i in 0..70u8 {
            let k = key(&format!("camp-{i}"), "1.0", i);
            assert!(p.record_completion(k, "m1"));
        }
        assert_eq!(p.rows().len(), MAX_ROWS);
        // Newest 64 (69 down to 6) are retained; oldest 0..6 evicted.
        assert!(p.row(&key("camp-69", "1.0", 69)).is_some());
        assert!(p.row(&key("camp-6", "1.0", 6)).is_some());
        assert!(p.row(&key("camp-5", "1.0", 5)).is_none());

        // Invalid keys, locales, mission IDs, and >16 completions are rejected.
        let valid_k = key("valid-mod", "1.0", 0x01);
        let bad_k = ProgressKey {
            mod_id: "bad mod".into(),
            version: "1.0".into(),
            zip_sha256: [0x01; 32],
        };
        assert!(!p.record_completion(bad_k.clone(), "m1"));
        assert!(!p.set_locale(bad_k, Some("en".into())));
        assert!(!p.record_completion(valid_k.clone(), "BadCap"));
        assert!(!p.record_completion(valid_k.clone(), "1starts_digit"));
        assert!(!p.set_locale(valid_k.clone(), Some("EN".into())));
        assert!(!p.set_locale(valid_k.clone(), Some("en-toolongsubtag".into())));

        let mut capped = CampaignProgress::default();
        for i in 0..MAX_COMPLETED {
            assert!(capped.record_completion(valid_k.clone(), &format!("m{i}")));
        }
        assert!(!capped.record_completion(valid_k.clone(), "m16"));
        assert_eq!(capped.completed(&valid_k).len(), MAX_COMPLETED);
    }

    #[test]
    fn campaign_progress_reader_enforces_caps_and_rejects_corrupt_or_duplicate_rows() {
        let good = progress_line("alpha", "1.0", 0x11, Some("en"), &["m1"]);
        let other = progress_line("beta", "2.0", 0x22, Some("de"), &["m2"]);

        // Duplicate identity poisons the row even on a third occurrence.
        let dup_text = format!("{good}{other}{good}{good}sound=17\n");
        let dup = Settings::from_text(&dup_text);
        assert_eq!(dup.sound, 17);
        assert_eq!(
            dup.campaign_progress,
            Settings::from_text(&other).campaign_progress
        );

        // Corrupt, unsupported version, uppercase hex, missing version, bad locale/mission,
        // duplicate completed mission, >16 completed missions, and >2 KiB line are ignored
        // without affecting other rows or unrelated settings.
        let too_many_done: Vec<String> = (0..17).map(|i| format!("m{i}")).collect();
        let too_many_line = format!(
            "{PROGRESS_PREFIX}{}\n",
            serde_json::json!([FORMAT, "bad", "1.0", "11".repeat(32), null, too_many_done])
        );
        let bad_cases = [
            format!("{PROGRESS_PREFIX}{{broken\n"),
            good.replace("[1,", "[2,"),
            good.replace("\"1.0\"", "null"),
            good.replace("\"1.0\"", "\"bad version\""),
            good.replace(&"11".repeat(32), &"11".repeat(31)),
            good.replace(&"11".repeat(32), &"AA".repeat(32)),
            good.replace("\"alpha\"", "\"\""),
            good.replace("\"alpha\"", &format!("\"{}\"", "a".repeat(65))),
            good.replace("\"en\"", "\"EN\""),
            good.replace("\"en\"", "\"e\""),
            good.replace("\"m1\"", "\"M1\""),
            format!(
                "{PROGRESS_PREFIX}{}\n",
                serde_json::json!([FORMAT, "dup-m", "1.0", "11".repeat(32), null, ["m1", "m1"]])
            ),
            too_many_line,
            format!("{}{}\n", good.trim_end(), " ".repeat(MAX_LINE)),
        ];
        for bad in bad_cases {
            let s = Settings::from_text(&format!("{bad}{other}sound=13\n"));
            assert_eq!(s.sound, 13, "unrelated setting disturbed by {bad}");
            assert_eq!(
                s.campaign_progress,
                Settings::from_text(&other).campaign_progress,
                "bad line was not ignored: {bad}"
            );
        }

        // 64-row cap on read.
        let many: String = (0..70u8)
            .map(|i| progress_line(&format!("m{i}"), "1.0", i, None, &["a"]))
            .collect();
        let read_many = Settings::from_text(&many);
        assert_eq!(read_many.campaign_progress.rows().len(), MAX_ROWS);
        assert!(
            read_many
                .campaign_progress
                .row(&key("m63", "1.0", 63))
                .is_some()
        );
        assert!(
            read_many
                .campaign_progress
                .row(&key("m64", "1.0", 64))
                .is_none()
        );

        // 128 KiB cumulative cap enforced before parsing subsequent lines.
        let max_valid_pad = format!(
            "{PROGRESS_PREFIX}{}\n",
            " ".repeat(MAX_LINE - PROGRESS_PREFIX.len() - 1)
        );
        assert_eq!(max_valid_pad.len(), MAX_LINE);
        let filled = format!("{}{good}sound=29\n", max_valid_pad.repeat(MAX_ROWS));
        let capped = Settings::from_text(&filled);
        assert_eq!(capped.sound, 29);
        assert!(capped.campaign_progress.is_empty());
    }

    #[test]
    fn mission_interruption_round_trips_nonterminal_terminal_and_veto() {
        for (terminal, veto) in [(false, false), (false, true), (true, false), (true, true)] {
            let rec = sample_interruption(terminal, veto);
            let s = Settings {
                voices: 55,
                rejoin_mission: Some(Box::new(rec.clone())),
                ..Settings::default()
            };
            let text = s.to_text();
            assert_eq!(text.matches(INTERRUPTION_PREFIX).count(), 1);
            let parsed = Settings::from_text(&text);
            assert_eq!(parsed.voices, 55);
            assert_eq!(parsed.rejoin_mission.as_deref(), Some(&rec));
        }
    }

    #[test]
    fn mission_interruption_rejects_invalid_duplicate_and_oversized_lines() {
        let valid = sample_interruption(true, false);
        let json = valid.to_json().expect("valid interruption JSON");
        let valid_line = format!("{INTERRUPTION_PREFIX}{json}\n");

        // Duplicate rejoin.mission= lines invalidate the record completely.
        let dup = Settings::from_text(&format!("{valid_line}{valid_line}sound=19\n"));
        assert_eq!(dup.sound, 19);
        assert_eq!(dup.rejoin_mission, None);

        // Duplicate where second line is corrupt still invalidates.
        let dup_corrupt = Settings::from_text(&format!(
            "{valid_line}{INTERRUPTION_PREFIX}{{broken\nsound=21\n"
        ));
        assert_eq!(dup_corrupt.sound, 21);
        assert_eq!(dup_corrupt.rejoin_mission, None);

        // h >= final_report.ran rejected (both equal and greater).
        let mut h_eq = sample_interruption(true, false);
        h_eq.h = 60;
        assert!(!h_eq.is_valid());
        assert!(h_eq.to_json().is_none());
        let h_eq_json = json.replace("\"h\":45", "\"h\":60");
        let h_gt_json = json.replace("\"h\":45", "\"h\":61");

        // completed_ticks < ran rejected.
        let bad_completed = json.replace("\"completed_ticks\":160", "\"completed_ticks\":59");

        // Unknown/extra field rejected (both top-level and inside final_report).
        let extra_top = format!("{},\"extra\":1}}", &json[..json.len() - 1]);
        let extra_final = json.replace("\"result\":1}", "\"result\":1,\"extra\":true}");

        // Nonterminal, non-vetoed record without state_hash_at_h is rejected (#631 CR1-B P1 #2).
        let mut nonterm_no_hash = sample_interruption(false, false);
        nonterm_no_hash.state_hash_at_h = None;
        assert!(!nonterm_no_hash.is_valid());
        assert!(nonterm_no_hash.to_json().is_none());
        let nonterm_valid_json = sample_interruption(false, false)
            .to_json()
            .expect("valid nonterminal interruption JSON");
        let nonterm_null_hash_json = nonterm_valid_json.replace(
            &format!("\"state_hash_at_h\":\"{}\"", "55".repeat(32)),
            "\"state_hash_at_h\":null",
        );
        assert_ne!(nonterm_null_hash_json, nonterm_valid_json);

        // Vetoed nonterminal and terminal records remain valid with state_hash_at_h: None.
        let mut vetoed_no_hash = sample_interruption(false, true);
        vetoed_no_hash.state_hash_at_h = None;
        assert!(vetoed_no_hash.is_valid());
        assert_eq!(
            MissionInterruption::parse_json(&vetoed_no_hash.to_json().unwrap()),
            Some(vetoed_no_hash)
        );
        let mut term_no_hash = sample_interruption(true, false);
        term_no_hash.state_hash_at_h = None;
        assert!(term_no_hash.is_valid());
        assert_eq!(
            MissionInterruption::parse_json(&term_no_hash.to_json().unwrap()),
            Some(term_no_hash)
        );

        // Wrong format, bad hex, uppercase hex, bad room_code, missing nonterminal hash, oversized >2048 bytes.
        let bad_cases = [
            format!("{INTERRUPTION_PREFIX}{nonterm_null_hash_json}\n"),
            format!("{INTERRUPTION_PREFIX}{h_eq_json}\n"),
            format!("{INTERRUPTION_PREFIX}{h_gt_json}\n"),
            format!("{INTERRUPTION_PREFIX}{bad_completed}\n"),
            format!("{INTERRUPTION_PREFIX}{extra_top}\n"),
            format!("{INTERRUPTION_PREFIX}{extra_final}\n"),
            format!(
                "{INTERRUPTION_PREFIX}{}\n",
                json.replace("\"format\":1", "\"format\":2")
            ),
            format!(
                "{INTERRUPTION_PREFIX}{}\n",
                json.replace(&"11".repeat(16), &"11".repeat(15))
            ),
            format!(
                "{INTERRUPTION_PREFIX}{}\n",
                json.replace(&"22".repeat(32), &"AA".repeat(32))
            ),
            format!(
                "{INTERRUPTION_PREFIX}{}\n",
                json.replace("CAMP2027", "BAD-CODE")
            ),
            format!("{INTERRUPTION_PREFIX}{}\n", json.replace("CAMP2027", "")),
            format!("{INTERRUPTION_PREFIX}{{not-json\n"),
            format!(
                "{}{}\n",
                valid_line.trim_end(),
                " ".repeat(MAX_INTERRUPTION_LINE)
            ),
        ];

        for bad in bad_cases {
            let s = Settings::from_text(&format!("{bad}sound=31\n"));
            assert_eq!(s.sound, 31, "unrelated setting disturbed by {bad}");
            assert_eq!(s.rejoin_mission, None, "invalid line accepted: {bad}");
        }
    }
}
