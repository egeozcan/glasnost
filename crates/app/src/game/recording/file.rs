//! Framing, bounds and migrations. The manifest and every attachment
//! have separate checksums so an unusable accelerator or ZIP need not
//! prevent recovery from the remaining data.

use super::{Core, Kind, MAX_BOOKMARKS, MatchFile, Origin, View};
use crate::game::capture::{self, Index, Snapshot};
use crate::game::mod_package::Work;
use bytes::Bytes;
use glasnost_net::lobby::{
    MapChoice,
    content::{FileInfo, MAX_LAYOUT, MissionOffer, Offer},
};
use glasnost_sim::{
    deathmatch::Mode,
    mission::shared_inputs_digest,
    orders::{self, Order},
    save::{FORMAT_VERSION, Replay, accepted_replay_version},
    world::HouseRole,
};
use glasnost_ui::setup::{MAX_SLOTS, TEAMS};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAGIC: &[u8; 8] = b"GLASMCH\0";
const READER: u32 = 2;
const MIB: usize = 1024 * 1024;
const MAX_MANIFEST: usize = 16 * MIB;
const MAX_SAVE: usize = 64 * MIB;
pub(in crate::game) const MAX_FILE: usize = 184 * MIB;
const MAX_TICKS: i32 = 100_000_000;
const MAX_ORDERS: usize = 250_000;
const HEADER: usize = 8 + 4 + 32;
const MAX_PARTS: usize = Index::COUNT + 32;
const OPTIONS_FEATURE: &str = "mod-options-v1";
/// Required GLASMCH feature marking a scripted campaign mission recording (`#631`).
pub(super) const CAMPAIGN_FEATURE: &str = "campaign-v1";

#[derive(Deserialize, Serialize)]
struct Manifest<C> {
    version: u32,
    min_reader: u32,
    #[serde(default)]
    required: Vec<String>,
    core: C,
    #[serde(default)]
    parts: Vec<Part>,
    #[serde(flatten, skip_serializing, deserialize_with = "extra_metadata")]
    skipped_metadata: bool,
}

/// Only keep a flag. Unknown names and values never appear in messages,
/// a subsequent export, or the shared room.
pub(super) fn extra_metadata<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    use serde::de::IgnoredAny;
    Ok(!std::collections::BTreeMap::<String, IgnoredAny>::deserialize(d)?.is_empty())
}

#[derive(Deserialize, Serialize)]
struct Part {
    kind: String,
    file: FileInfo,
    #[serde(default)]
    tick: i32,
    #[serde(default)]
    index: usize,
}

fn text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}

fn check(core: &Core) -> Result<(), String> {
    core.check_roster_options()?;
    if core.origin.is_disputed() && (core.kind == Kind::Save || !core.requires_campaign()) {
        return Err(
            "Disputed provenance is only allowed on read-only campaign mission replays.".into(),
        );
    }
    let r = &core.journal;
    let s = &r.setup;
    let houses = s.houses.len();
    let players = s
        .houses
        .iter()
        .take_while(|h| h.role == HouseRole::Player)
        .count();
    let player = |i: u8| usize::from(i) < players;
    if !(0..=MAX_TICKS).contains(&r.ticks) || r.orders.len() > MAX_ORDERS {
        return Err("The order history is too long for this reader.".into());
    }
    if core.map.hash != r.map
        || !text(&r.map, 128)
        || !text(&core.map.label, super::MAX_MAP_LABEL)
        || !text(&r.rules_hash, 512)
        || !text(&core.writer, 256)
        || core.map.starts > 256
        || !core.hash.is_empty()
            && (core.hash.len() != 64 || !core.hash.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err("The recorded map, build or game identity is invalid.".into());
    }
    if s.sandbox
        || !(1..=MAX_SLOTS).contains(&players)
        || houses > players + 2
        || s.houses.iter().enumerate().any(|(i, h)| {
            (i < players) != (h.role == HouseRole::Player)
                || !text(&h.country, 256)
                || !text(&h.name, 256)
                || h.start.is_some_and(|p| p >= 256)
                || i >= players && (h.ai || h.human)
        })
        || s.ai.len() > houses
        || s.skirmish.houses.len() > houses
        // spec: S-0412 claims 7 and 15 (lobby colours and teams)
        || s.skirmish.houses.iter().any(|h|
            h.colour.is_some_and(|c| usize::from(c) >= MAX_SLOTS)
            || h.team.is_some_and(|t| !(1..=TEAMS).contains(&t)))
        || s.ai
            .iter()
            .any(|seat| glasnost_ai::scripts::known(*seat) != *seat)
        || s.alliances.len() > houses * houses
        || s.alliances.iter().any(|&(a, b)| !player(a) || !player(b))
        || !(0..=4096).contains(&s.unit_count)
        || s.game_speed > 6
        || core.speed > 6
        || match &s.skirmish.mode {
            Mode::Standard => false,
            Mode::Deathmatch(commanders) => s.skirmish.network || !commanders.is_empty(),
            Mode::AllBaseUnits => true,
        }
    {
        return Err("This match has an unsupported mode, player, AI or starting setup. Try the original build.".into());
    }
    if let Some(roster) = &core.roster
        && (!s.skirmish.network
            || roster.setup.map != 0
            || roster.setup.house_order().len() != players
            || roster.names.len() != players
            || roster.names.iter().any(|n| !text(n, 128))
            || roster.setup.fixes != core.layers.play_fixes
            || roster.setup.speed > 6
            || roster.setup.players().any(|(i, row)| {
                i as u32 >= core.map.starts
                    || row.start.is_some_and(|p| p >= core.map.starts)
                    || row.team.is_some_and(|t| !(1..=TEAMS).contains(&t))
                    || row.colour.is_none_or(|c| usize::from(c) >= MAX_SLOTS)
            }))
    {
        return Err("The saved multiplayer seats do not match this game.".into());
    }
    if !core.mods.is_empty() && Offer::new(core.mods.clone(), None).is_none() {
        return Err("The mod list is invalid or too large. Check the original ZIPs.".into());
    }
    if let Some(mission) = &r.mission {
        mission
            .validate()
            .map_err(|why| format!("The campaign mission identity is invalid: {why}"))?;
        if core.loose_rules || core.loose_ai {
            return Err("Campaign mission recordings cannot use loose --rules or --lua-ai.".into());
        }
        if s.bases
            || s.unit_count != 0
            || s.dummy
            || s.skirmish.mode != Mode::Standard
            || players < 2
            || !r.rules_hash.contains(glasnost_ai::game::MISSION_TAG)
            || !glasnost_ai::gameplay::required_by(r)
        {
            return Err(
                "This campaign mission recording has an invalid mission setup or controller tag."
                    .into(),
            );
        }
        let mut seen_ai = false;
        let mut human_count = 0usize;
        let mut ai_count = 0usize;
        for h in &s.houses[..players] {
            if !h.human {
                return Err(
                    "Campaign mission player houses must have human participation enabled.".into(),
                );
            }
            if h.ai {
                seen_ai = true;
                ai_count += 1;
            } else {
                if seen_ai {
                    return Err(
                        "Campaign mission human houses must precede AI houses in authored order."
                            .into(),
                    );
                }
                human_count += 1;
            }
        }
        if human_count == 0 || ai_count == 0 || (s.skirmish.network && human_count < 2) {
            return Err("Campaign mission player counts disagree with mission mode.".into());
        }
        if core.raw_source {
            if core.kind != Kind::Replay
                || core.origin != Origin::Unverified
                || !core.mods.is_empty()
                || core.roster.is_some()
            {
                return Err("Raw campaign replay metadata is inconsistent.".into());
            }
        } else {
            if core.mods.is_empty() {
                return Err(
                    "Framed campaign mission recordings must list their shared mod ZIPs.".into(),
                );
            }
            let digests: Vec<[u8; 32]> = core.mods.iter().map(|m| m.zip.digest).collect();
            if shared_inputs_digest(&digests) != mission.shared_inputs_digest {
                return Err(
                    "The recorded mod list disagrees with the campaign mission's shared input digest."
                        .into(),
                );
            }
            if !core
                .mods
                .iter()
                .any(|m| m.zip.digest == mission.owner_zip_sha256 && m.scripts.gameplay > 0)
            {
                return Err(
                    "The campaign mission's owner mod ZIP is missing from the recording.".into(),
                );
            }
            if s.skirmish.network {
                let Some(roster) = &core.roster else {
                    return Err(
                        "Framed co-op campaign recordings must include their player roster.".into(),
                    );
                };
                if !roster.shared_scripts
                    || roster.setup.option_layout_selected
                    || Offer::with_mission(
                        core.mods.clone(),
                        MissionOffer {
                            key: mission.clone(),
                            map: core.map.clone(),
                            setup: roster.setup.clone(),
                        },
                    )
                    .is_none()
                {
                    return Err(
                        "The saved co-op campaign seats or mission setup are invalid.".into(),
                    );
                }
            }
        }
    }
    let mut previous = 0;
    for (tick, house, order) in &r.orders {
        if !(previous..=r.ticks).contains(tick)
            || !player(house.0)
            || !orders::in_window(order)
            || matches!(order, Order::Routed(_) | Order::GameSpeed { speed: 7.. })
            || matches!(order, Order::Alliance { house } if usize::from(house.0) >= houses)
        {
            return Err("The order history contains an invalid player, tick or order.".into());
        }
        previous = *tick;
    }
    Ok(())
}

impl MatchFile {
    /// For room transport the map and ZIPs are separate, already checked
    /// parts of the offer. Seek points and camera are local only.
    pub fn encode(&self, include_mods: bool, room: bool) -> Result<Vec<u8>, String> {
        self.encode_with_manifest_limit(include_mods, room, MAX_MANIFEST)
    }

    pub(super) fn encode_with_manifest_limit(
        &self,
        include_mods: bool,
        room: bool,
        limit: usize,
    ) -> Result<Vec<u8>, String> {
        check(&self.core)?;
        if self.core.raw_source && self.core.requires_campaign() {
            return Err(
                "Raw campaign mission replays cannot be re-exported as framed match files.".into(),
            );
        }
        if self.core.requires_campaign() && self.layout.is_some() {
            return Err("Campaign mission recordings cannot attach a generated map layout.".into());
        }
        self.core.check_layout(self.layout.is_some())?;
        let mut sections = Vec::new();
        let packed;
        if let Some(s) = &self.snapshot {
            if s.len() > MAX_SAVE {
                return Err("This game exceeds the save limit. Export a replay instead.".into());
            }
            packed = capture::pack(s);
            match &packed {
                Some(data) => sections.push(("snapshot-zlib", data, 0, 0)),
                None => sections.push(("snapshot", s, 0, 0)),
            }
        }
        if !room {
            if let Some(layout) = &self.layout {
                sections.push(("layout", layout, 0, 0));
            }
            if include_mods {
                for (i, info) in self.core.mods.iter().enumerate() {
                    let bytes = self
                        .zips
                        .get(i)
                        .and_then(Option::as_ref)
                        .ok_or_else(|| format!("Locate {} first.", info.name))?;
                    sections.push(("zip", bytes, 0, i));
                }
            }
            for p in self.index.points() {
                if p.ticks_run < self.core.journal.ticks {
                    let kind = if p.packed {
                        "checkpoint-zlib"
                    } else {
                        "checkpoint"
                    };
                    sections.push((kind, &p.bytes, p.ticks_run, p.orders));
                }
            }
        }
        let parts = sections
            .iter()
            .map(|(kind, bytes, tick, index)| Part {
                kind: (*kind).into(),
                // A ZIP is immutable and already hashed when added to
                // the library. Don't hash up to 64 MiB a second time here.
                file: if *kind == "zip" {
                    self.core.mods[*index].zip
                } else {
                    FileInfo::of(bytes)
                },
                tick: *tick,
                index: *index,
            })
            .collect();
        let mut manifest = Manifest {
            version: READER,
            min_reader: 1,
            required: vec!["journal-v1".into()],
            core: &self.core,
            parts,
            skipped_metadata: false,
        };
        if self.core.requires_options() {
            // Earlier readers reject any feature beyond journal-v1.
            manifest.required.push(OPTIONS_FEATURE.into());
        }
        if self.core.requires_campaign() {
            // Earlier readers reject campaign-v1.
            manifest.required.push(CAMPAIGN_FEATURE.into());
        }
        let room_core;
        if room {
            room_core = Core {
                view: View::clock_only(self.core.view.clock_units),
                bookmarks: Vec::new(),
                ..self.core.clone()
            };
            manifest.core = &room_core;
        }
        let mut header = serde_json::to_vec(&manifest).map_err(|why| why.to_string())?;
        if header.len() > limit {
            // Checkpoints are optional and always last. Remove just enough
            // descriptors (and their commas) without serializing the whole
            // journal on every iteration.
            let mut excess = header.len() - limit;
            while excess > 0 {
                let Some(part) = manifest
                    .parts
                    .last()
                    .filter(|p| matches!(p.kind.as_str(), "checkpoint" | "checkpoint-zlib"))
                else {
                    return Err(
                        "The order history and match details exceed the file format limit.".into(),
                    );
                };
                let bytes = serde_json::to_vec(part)
                    .map_err(|why| why.to_string())?
                    .len();
                excess = excess.saturating_sub(bytes + usize::from(manifest.parts.len() > 1));
                manifest.parts.pop();
                sections.pop();
            }
            header.clear();
            serde_json::to_writer(&mut header, &manifest).map_err(|why| why.to_string())?;
        }
        let size = sections.iter().fold(HEADER + header.len(), |sum, s| {
            sum.saturating_add(s.1.len())
        });
        if header.len() > limit || size > MAX_FILE {
            return Err("The file is too large. Try exporting without embedded mods.".into());
        }
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(header.len() as u32).to_le_bytes());
        out.extend_from_slice(&Sha256::digest(&header));
        out.extend_from_slice(&header);
        for (_, bytes, ..) in sections {
            out.extend_from_slice(bytes);
        }
        Ok(out)
    }

    #[cfg(test)]
    pub fn decode(bytes: Bytes) -> Result<Self, String> {
        pollster::block_on(Self::read(bytes, &mut Work::default()))
    }

    pub async fn read(bytes: Bytes, work: &mut Work) -> Result<Self, String> {
        Self::read_with_layout(bytes, work, false).await
    }

    /// Only a room transfer can supply the selected layout out of band.
    pub(super) async fn read_with_layout(
        bytes: Bytes,
        work: &mut Work,
        external_layout: bool,
    ) -> Result<Self, String> {
        work.check()?;
        if bytes.is_empty() || bytes.len() > MAX_FILE {
            return Err("Choose a non-empty Glasnost save or replay under 184 MiB.".into());
        }
        if !bytes.starts_with(MAGIC) {
            return Self::legacy(&bytes);
        }
        let corrupt = "The file header or order history is damaged. Try another copy.";
        let prefix = bytes.get(..HEADER).ok_or(corrupt)?;
        let len = u32::from_le_bytes(prefix[8..12].try_into().unwrap()) as usize;
        if len > MAX_MANIFEST {
            return Err("The file's order history exceeds this reader's limit.".into());
        }
        let mut offset = HEADER + len;
        let header = bytes.get(HEADER..offset).ok_or(corrupt)?;
        if work.file_info(header).await?.digest != prefix[12..] {
            return Err(corrupt.into());
        }
        let mut warnings = Vec::new();
        let manifest = read_manifest(header, &mut warnings)?;
        if manifest.parts.len() > MAX_PARTS {
            return Err("Too many attachments in this match.".into());
        }
        let mut core = manifest.core;
        // The serialized world and the named order journal have different
        // compatibility rules. Bind a readable journal to the current engine.
        core.journal.version = FORMAT_VERSION;
        check(&core)?;
        let mut index = Index::default();
        let mut zips = vec![None; core.mods.len()];
        let mut snapshot = None;
        let mut attempted_snapshot = false;
        let mut layout = None;
        let mut point_bytes = 0;
        for part in manifest.parts {
            let start = offset;
            offset = offset
                .checked_add(part.file.len as usize)
                .filter(|&v| v <= MAX_FILE)
                .ok_or(corrupt)?;
            if offset > bytes.len() || part.file.len == 0 {
                warnings.push("An attachment is missing.".to_owned());
                continue;
            }
            let data = bytes.slice(start..offset);
            if work.file_info(&data).await? != part.file {
                // Keep one warning per category, even if a large seek
                // index has many broken entries or unknown part names.
                let label = match part.kind.as_str() {
                    "checkpoint" | "checkpoint-zlib" => "seek point",
                    "snapshot" | "snapshot-zlib" => "snapshot",
                    "layout" => "map layout",
                    "zip" => "mod ZIP",
                    _ => "attachment",
                };
                warnings.push(format!("Damaged {label} skipped."));
                continue;
            }
            match part.kind.as_str() {
                "snapshot" | "snapshot-zlib"
                    if data.len() <= MAX_SAVE && !attempted_snapshot && core.current_layout() =>
                {
                    attempted_snapshot = true;
                    snapshot = if part.kind == "snapshot-zlib" {
                        capture::unpack(&data, MAX_SAVE)
                    } else {
                        Some(data)
                    };
                }
                "layout"
                    if data.len() <= MAX_LAYOUT as usize
                        && layout.is_none()
                        && glasnost_net::start::content_hash(&data) == core.map.hash =>
                {
                    layout = Some(data)
                }
                "zip"
                    if core
                        .mods
                        .get(part.index)
                        .is_some_and(|m| m.zip == part.file) =>
                {
                    zips[part.index] = Some(data);
                }
                "checkpoint" | "checkpoint-zlib"
                    if manifest.current_index
                        && (1..core.journal.ticks).contains(&part.tick)
                        && part.index <= core.journal.orders.len()
                        && point_bytes + data.len() <= Index::BYTES =>
                {
                    point_bytes += data.len();
                    // Detach long-lived frames from the original allocation,
                    // which may also contain a large ZIP or private view.
                    index.insert(Snapshot {
                        tick: part.tick,
                        ticks_run: part.tick,
                        orders: part.index,
                        bytes: Bytes::copy_from_slice(&data),
                        packed: part.kind == "checkpoint-zlib",
                    });
                }
                "snapshot" | "snapshot-zlib" if !core.current_layout() => {}
                "checkpoint" | "checkpoint-zlib" if !manifest.current_index => {}
                _ => warnings.push("An unsupported or invalid attachment was skipped.".into()),
            }
        }
        if offset < bytes.len() {
            return Err("The match has unexpected data past its end.".into());
        }
        core.check_layout(external_layout || layout.is_some())?;
        if core.requires_campaign() && (external_layout || layout.is_some()) {
            return Err("Campaign mission recordings cannot use a generated map layout.".into());
        }
        if !core.current_layout() {
            warnings.push("Older state layout. Using the order history.".into());
        } else if core.kind == Kind::Save && snapshot.is_none() {
            warnings.push("Snapshot unavailable. Rebuild from orders.".into());
        }
        if core.hash.is_empty() && core.receipt_v1.is_none() {
            core.origin = core.origin.max(Origin::Unverified);
        }
        let original_count = core.bookmarks.len();
        core.bookmarks
            .retain(|t| (0..=core.journal.ticks).contains(t));
        if original_count != core.bookmarks.len() {
            warnings.push("Bookmarks outside the recorded match were skipped.".into());
        }
        core.bookmarks.sort_unstable();
        core.bookmarks.dedup();
        if core.bookmarks.len() > MAX_BOOKMARKS {
            warnings.push(format!(
                "Only the first {MAX_BOOKMARKS} bookmarks will open or carry over to a new copy."
            ));
            core.bookmarks.truncate(MAX_BOOKMARKS);
        }
        if core.view.groups.len() + core.view.selection.len() > 32768
            || !View::valid_clock(core.view.clock_units)
        {
            core.view = View::default();
            warnings.push("Unavailable camera or selection ignored.".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        warnings.retain(|warning| seen.insert(warning.clone()));
        Ok(Self {
            core,
            snapshot,
            index,
            layout,
            zips,
            warnings,
        })
    }

    fn legacy(bytes: &[u8]) -> Result<Self, String> {
        let wrong = "Choose a Glasnost .gsave, .greplay or compatible .replay file.";
        if bytes.len() > MAX_MANIFEST
            || !postcard::take_from_bytes::<u32>(bytes)
                .is_ok_and(|(v, _)| accepted_replay_version(v))
        {
            return Err(wrong.into());
        }
        let mut journal = Replay::from_bytes(bytes).map_err(|_| wrong)?;
        let writer = format!("Headless replay {}", journal.version);
        journal.version = FORMAT_VERSION;
        let core = Core {
            kind: Kind::Replay,
            writer,
            formats: None,
            checkpoint_formats: None,
            origin: Origin::Unverified,
            map: MapChoice {
                hash: journal.map.clone(),
                label: journal.map.clone(),
                starts: 0,
            },
            layers: if journal.mission.is_some() {
                super::Layers::PLAY_FIXES
            } else {
                Default::default()
            },
            mods: vec![],
            loose_ai: false,
            loose_rules: false,
            roster: None,
            speed: journal.setup.game_speed,
            view: View::default(),
            bookmarks: vec![],
            hash: String::new(),
            receipt_v1: None,
            journal,
            skipped_metadata: false,
            raw_source: true,
        };
        check(&core)?;
        Ok(Self {
            core,
            snapshot: None,
            index: Index::default(),
            layout: None,
            zips: vec![],
            warnings: vec![],
        })
    }
}

struct ParsedManifest {
    core: Core,
    parts: Vec<Part>,
    current_index: bool,
}

/// Keep the original JSON tokens during optional metadata recovery. A Value
/// round trip could silently collapse repeated keys in a required input.
fn raw_fields(raw: &RawValue) -> serde_json::Result<BTreeMap<String, &RawValue>> {
    use serde::de::{Deserializer, MapAccess, Visitor};
    struct Fields;
    impl<'de> Visitor<'de> for Fields {
        type Value = BTreeMap<String, &'de RawValue>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a match object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if fields.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate match field"));
                }
            }
            Ok(fields)
        }
    }
    serde_json::Deserializer::from_str(raw.get()).deserialize_map(Fields)
}

/// Check the reader contract before interpreting fields a future build
/// might have changed. The raw core borrows the header for the common path.
fn read_manifest(header: &[u8], warnings: &mut Vec<String>) -> Result<ParsedManifest, String> {
    let bad = |e| format!("This file needs a different reader or is damaged. {e}");
    let m: Manifest<&RawValue> = serde_json::from_slice(header).map_err(bad)?;
    if m.version == 0 || m.min_reader > READER {
        return Err(format!(
            "This file needs match reader {}. Update Glasnost.",
            m.min_reader
        ));
    }
    if let Some(feature) = m.required.iter().find(|f| {
        !matches!(
            f.as_str(),
            "journal-v1" | OPTIONS_FEATURE | CAMPAIGN_FEATURE
        )
    }) {
        return Err(format!(
            "Update Glasnost for required feature {}.",
            feature.chars().take(40).collect::<String>()
        ));
    }
    let mut readable_index_format = true;
    let core = if m.version != 1
        && let Ok(core) = serde_json::from_str::<Core>(m.core.get())
    {
        core
    } else {
        // The v1 draft used recording and setup.speed. Normalize the old
        // field before applying the default values for later additions.
        let normalized;
        let mut fields = raw_fields(m.core).map_err(bad)?;
        if m.version == 1
            && let Some(&raw) = fields.get("recording")
        {
            let migrated;
            let mut recording = raw_fields(raw).map_err(bad)?;
            if let Some(&raw) = recording.get("setup") {
                let mut setup = raw_fields(raw).map_err(bad)?;
                if let Some(speed) = setup.remove("speed") {
                    setup.entry("game_speed".into()).or_insert(speed);
                    migrated = to_raw_value(&setup).map_err(bad)?;
                    recording.insert("setup".into(), &migrated);
                    normalized = to_raw_value(&recording).map_err(bad)?;
                    fields.insert("recording".into(), &normalized);
                }
            }
        }
        // A later client may change how it stores camera, annotations
        // or binary layout hints. Only discard optional fields we cannot
        // read. Never drop a required input, a trust marker or an order.
        for name in [
            "view",
            "bookmarks",
            "formats",
            "checkpoint_formats",
            "receipt_v1",
        ] {
            let Some(value) = fields.get(name) else {
                continue;
            };
            let usable = match name {
                "view" => serde_json::from_str::<View>(value.get()).is_ok(),
                "bookmarks" => serde_json::from_str::<Vec<i32>>(value.get()).is_ok(),
                "formats" | "checkpoint_formats" => {
                    serde_json::from_str::<Option<(u32, u32)>>(value.get()).is_ok()
                }
                _ => serde_json::from_str::<Option<[u8; 32]>>(value.get()).is_ok(),
            };
            if !usable {
                fields.remove(name);
                let label = match name {
                    "receipt_v1" => "extra state check",
                    "checkpoint_formats" => {
                        // Only an absent hint inherits the snapshot layout.
                        readable_index_format = false;
                        continue;
                    }
                    "formats" => "snapshot format",
                    _ => name,
                };
                warnings.push(format!("Unsupported {label} skipped."));
            }
        }
        serde_json::from_slice(&serde_json::to_vec(&fields).map_err(bad)?).map_err(bad)?
    };
    let marked = m
        .required
        .iter()
        .filter(|f| f.as_str() == OPTIONS_FEATURE)
        .count();
    if marked != usize::from(core.requires_options()) {
        return Err("The required mod-options-v1 feature and recorded inputs disagree.".into());
    }
    let campaign_marked = m
        .required
        .iter()
        .filter(|f| f.as_str() == CAMPAIGN_FEATURE)
        .count();
    if campaign_marked != usize::from(core.requires_campaign()) {
        return Err("The required campaign-v1 feature and recorded inputs disagree.".into());
    }
    if core.origin.is_disputed() && (core.kind == Kind::Save || !core.requires_campaign()) {
        return Err(
            "Disputed provenance is only allowed on read-only campaign mission replays.".into(),
        );
    }
    if m.skipped_metadata || core.skipped_metadata || core.view.skipped_metadata {
        warnings.push("Unknown optional metadata skipped. New copies leave it out.".into());
    }
    let current_index =
        readable_index_format && core.checkpoint_formats.or(core.formats) == Some(super::LAYOUT);
    if !current_index
        && (!readable_index_format
            || m.parts
                .iter()
                .any(|p| matches!(p.kind.as_str(), "checkpoint" | "checkpoint-zlib")))
    {
        warnings.push("Unsupported seek point format. The first jumps may take longer.".into());
    }
    Ok(ParsedManifest {
        core,
        parts: m.parts,
        current_index,
    })
}
