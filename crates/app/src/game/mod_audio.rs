//! Presentation-only custom audio overrides supplied by mods: sound effects
//! and unit voices (`sounds`), EVA announcements (`speech`), and music tracks
//! (`music`).
//!
//! All audio data is validated at package import time using `glasnost_fmt` and
//! `glasnost_audio` (zero extra dependencies, identical on native and `wasm32`)
//! and never touches the deterministic simulation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use glasnost_audio::bank::{
    DEFAULT_CACHE_BYTES, SoundBank, validate_aud_within, validate_wav, validate_wav_within,
};
use glasnost_audio::catalog::{
    Control, MAX_NAME as MAX_SOUND_NAME, Placement, Priority, SoundCatalog, SoundEntry,
    level_from_percent, min_level_from_percent,
};
use glasnost_audio::music::{
    LayeredTracks, Music, MusicDatabase, MusicSettings, TrackEntry, TrackSource, playable,
};
use glasnost_audio::music_files::InstallMusic;
use glasnost_audio::speech::{LinePriority, SpeechCatalog, file_name as speech_file_name};
use glasnost_fmt::aud::{AudCompression, AudHeader};
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use super::mod_package::{Work, archive};

/// Maximum size in bytes of a mod's `audio.json` manifest (128 KiB).
pub const MAX_MANIFEST_BYTES: usize = 128 * 1024;
/// Maximum raw size in bytes of a single mod audio file (8 MiB).
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum combined raw bytes across unique mod audio files in a library or set (32 MiB).
pub const MAX_AUDIO_BYTES: usize = 32 * 1024 * 1024;
/// Maximum decoded 16-bit PCM size in bytes of a single mod sound or speech
/// clip (16 MiB, strictly within [`DEFAULT_CACHE_BYTES`] so every validated
/// clip fits in `SoundBank`'s LRU cache).
pub const MAX_DECODED_CLIP_BYTES: usize = 16 * 1024 * 1024;
const _: () = assert!(MAX_DECODED_CLIP_BYTES <= DEFAULT_CACHE_BYTES);

/// Maximum `sounds` entries allowed in a single mod package.
pub const MAX_SOUNDS: usize = 128;
/// Maximum audio files allowed per sound entry.
pub const MAX_FILES_PER_SOUND: usize = 8;
/// Maximum `speech` entries allowed in a single mod package.
pub const MAX_SPEECH: usize = 64;
/// Maximum `music` tracks allowed in a single mod package.
pub const MAX_MUSIC: usize = 16;

/// Maximum combined `sounds` entries across all enabled mods.
pub const MAX_COMBINED_SOUNDS: usize = 256;
/// Maximum combined `speech` entries across all enabled mods.
pub const MAX_COMBINED_SPEECH: usize = 128;
/// Maximum combined `music` tracks across all enabled mods.
pub const MAX_COMBINED_MUSIC: usize = 32;

const MAX_SPEECH_NAME: usize = 64;
const MAX_MUSIC_ID: usize = 31;
const MAX_MUSIC_NAME: usize = 64;
const MAX_SIDE_INDEX: usize = 15;
const MAX_RANGE: u16 = 255;
const MAX_LIMIT: u16 = 64;

const DEFAULT_VOLUME: u8 = 80;
const DEFAULT_MIN_VOLUME: u8 = 20;
const DEFAULT_RANGE: u16 = 10;
const DEFAULT_LIMIT: u16 = 5;

/// Validated sound effect or unit voice entry from `audio.json`.
#[derive(Clone, Debug)]
pub struct ModSoundEntry {
    /// Entry name as declared (1-31 printable ASCII bytes).
    pub name: String,
    /// Validated WAV or AUD audio payloads (1-8 entries).
    pub files: Vec<Arc<Vec<u8>>>,
    /// Entry volume percentage (`0..=100`, default 80).
    pub volume: u8,
    /// Minimum volume percentage (`0..=100`, default 20).
    pub min_volume: u8,
    /// Sound priority.
    pub priority: Priority,
    /// Range in cells (`0..=255`, default 10).
    pub range: u16,
    /// Per-entry instance limit (`0..=64`, default 5; 0 = unlimited).
    pub limit: u16,
    /// Whether the body loops (`Control::looped`).
    pub looped: bool,
    /// Whether samples are chosen randomly (`Control::random`).
    pub random: bool,
    /// Distance attenuation from view centre (`Placement::local`).
    pub local: bool,
    /// Minimum level clamp (`Placement::global`).
    pub global: bool,
    /// Silent under shroud (`Placement::shroud`).
    pub shroud: bool,
}

/// Validated EVA announcement override from `audio.json`.
#[derive(Clone, Debug)]
pub struct ModSpeechEntry {
    /// Announcement name as declared (1-64 printable ASCII bytes).
    pub name: String,
    /// Per-voice-set (`[Allied, Soviet, Yuri]`) audio payloads. `None` leaves
    /// that voice set untouched when overriding an existing announcement.
    pub samples: [Option<Arc<Vec<u8>>>; 3],
    /// Optional priority override (`None` preserves existing priority on override).
    pub priority: Option<LinePriority>,
}

/// Validated music track entry from `audio.json`.
#[derive(Clone, Debug)]
pub struct ModMusicTrack {
    /// Track identifier (1-31 printable ASCII bytes, e.g. `LOADING` or `MOD_THEME_1`).
    pub id: String,
    /// Optional human-readable track title.
    pub name: Option<String>,
    /// Original declared file path (for diagnostics).
    pub file: String,
    /// Validated RIFF/WAVE payload.
    pub bytes: Arc<Vec<u8>>,
    /// Whether the track joins the normal skirmish playlist.
    pub normal: bool,
    /// Whether the track repeats on completion.
    pub repeat: bool,
    /// Optional side index restriction (`0` = Allied, `1` = Soviet, `2` = Yuri, ...).
    pub side: Option<usize>,
}

/// Validated presentation-only audio overrides supplied by one or more mods.
#[derive(Clone, Debug, Default)]
pub struct ModAudio {
    /// Sound entries keyed by ASCII-uppercased name.
    pub sounds: BTreeMap<String, ModSoundEntry>,
    /// EVA announcement entries keyed by ASCII-uppercased name.
    pub speech: BTreeMap<String, ModSpeechEntry>,
    /// Music tracks in declaration order.
    pub music: Vec<ModMusicTrack>,
}

// Optional fields can be omitted; an explicit `null` is never valid.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn validate_ascii_label(s: &str, max: usize, label: &str) -> Result<(), String> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > max {
        return Err(format!("{label}: length must be 1-{max} ASCII bytes"));
    }
    if bytes[0] == b' '
        || bytes[bytes.len() - 1] == b' '
        || !bytes.iter().all(|b| (0x20..=0x7E).contains(b))
    {
        return Err(format!(
            "{label}: use trimmed printable ASCII without control characters"
        ));
    }
    Ok(())
}

fn parse_sound_priority(s: &str) -> Result<Priority, String> {
    match s {
        "lowest" => Ok(Priority::Lowest),
        "low" => Ok(Priority::Low),
        "normal" => Ok(Priority::Normal),
        "high" => Ok(Priority::High),
        "critical" => Ok(Priority::Critical),
        _ => Err("priority must be lowest, low, normal, high or critical".into()),
    }
}

fn parse_speech_priority(s: &str) -> Result<LinePriority, String> {
    match s {
        "low" => Ok(LinePriority::Low),
        "normal" => Ok(LinePriority::Normal),
        "important" => Ok(LinePriority::Important),
        "critical" => Ok(LinePriority::Critical),
        _ => Err("priority must be low, normal, important or critical".into()),
    }
}

fn parse_side_name(s: &str) -> Result<usize, String> {
    match s {
        "allied" => Ok(0),
        "soviet" => Ok(1),
        "yuri" => Ok(2),
        _ => Err("side must be allied, soviet or yuri".into()),
    }
}

fn audio_extension(path: &str, allow_aud: bool) -> Result<&'static str, String> {
    let key = archive::key(path)?;
    if key.ends_with(".wav") {
        Ok(".wav")
    } else if allow_aud && key.ends_with(".aud") {
        Ok(".aud")
    } else if allow_aud {
        Err(format!("expected a .wav or .aud file: {path}"))
    } else {
        Err(format!("expected a .wav file: {path}"))
    }
}

fn format_json_error(e: &serde_json::Error) -> String {
    // Avoid duplicating serde's trailing `at line X column Y` or echoing
    // untrusted JSON values/keys supplied in the manifest.
    let detail = e.to_string();
    let reason = if detail.starts_with("duplicate field") {
        "duplicate field"
    } else if detail.starts_with("missing field") {
        "missing required field"
    } else if detail.starts_with("unknown field") {
        "unknown field"
    } else if detail.starts_with("sounds: ")
        || detail.starts_with("speech: ")
        || detail.starts_with("music: ")
    {
        detail
            .rsplit_once(" at line ")
            .map_or(detail.as_str(), |(msg, _)| msg)
    } else if e.is_data() {
        "wrong field type"
    } else {
        "invalid JSON"
    };
    format!("line {}, column {}: {reason}", e.line(), e.column())
}

fn parse_json_object<T: de::DeserializeOwned>(raw: &RawValue) -> Result<T, String> {
    let s = raw.get();
    if !s.trim_ascii_start().starts_with('{') {
        return Err("expected a JSON object".into());
    }
    serde_json::from_str(s).map_err(|e| format_json_error(&e))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSoundSpec {
    files: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    volume: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    min_volume: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    priority: Option<String>,
    #[serde(default, deserialize_with = "present")]
    range: Option<u16>,
    #[serde(default, deserialize_with = "present")]
    limit: Option<u16>,
    #[serde(rename = "loop", default, deserialize_with = "present")]
    looped: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    random: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    local: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    global: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    shroud: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSpeechSpec {
    file: String,
    #[serde(default, deserialize_with = "present")]
    sides: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    priority: Option<String>,
}

enum RawMusicSide {
    Index(usize),
}

impl<'de> Deserialize<'de> for RawMusicSide {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SideVisitor;

        impl Visitor<'_> for SideVisitor {
            type Value = RawMusicSide;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "'allied', 'soviet', 'yuri', or a side index 0-15")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                parse_side_name(v)
                    .map(RawMusicSide::Index)
                    .map_err(de::Error::custom)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                if v <= MAX_SIDE_INDEX as u64 {
                    Ok(RawMusicSide::Index(v as usize))
                } else {
                    Err(de::Error::custom(format!(
                        "side index must be 0-{MAX_SIDE_INDEX}"
                    )))
                }
            }
        }

        deserializer.deserialize_any(SideVisitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMusicSpec {
    id: String,
    #[serde(default, deserialize_with = "present")]
    name: Option<String>,
    file: String,
    #[serde(default, deserialize_with = "present")]
    normal: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    repeat: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    side: Option<RawMusicSide>,
}

struct StrictSectionMap {
    section: &'static str,
    max_entries: usize,
    max_key_len: usize,
}

impl<'de> de::DeserializeSeed<'de> for StrictSectionMap {
    type Value = Vec<(String, Box<RawValue>)>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StrictSectionMap {
    type Value = Vec<(String, Box<RawValue>)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a JSON object for {}", self.section)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        while let Some((key, val)) = map.next_entry::<String, Box<RawValue>>()? {
            if out.len() >= self.max_entries {
                return Err(de::Error::custom(format!(
                    "{}: use at most {} entries per mod",
                    self.section, self.max_entries
                )));
            }
            validate_ascii_label(&key, self.max_key_len, self.section)
                .map_err(de::Error::custom)?;
            if !seen.insert(key.to_ascii_uppercase()) {
                return Err(de::Error::custom(format!(
                    "{}: duplicate key (case-insensitive)",
                    self.section
                )));
            }
            out.push((key, val));
        }
        Ok(out)
    }
}

struct RawAudioManifest {
    schema: u32,
    sounds: Vec<(String, Box<RawValue>)>,
    speech: Vec<(String, Box<RawValue>)>,
    music: Vec<Box<RawValue>>,
}

struct RawAudioManifestVisitor;

impl<'de> Visitor<'de> for RawAudioManifestVisitor {
    type Value = RawAudioManifest;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "an audio.json object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut schema = None;
        let mut sounds = None;
        let mut speech = None;
        let mut music = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "schema" => {
                    if schema.is_some() {
                        return Err(de::Error::duplicate_field("schema"));
                    }
                    schema = Some(map.next_value::<u32>()?);
                }
                "sounds" => {
                    if sounds.is_some() {
                        return Err(de::Error::duplicate_field("sounds"));
                    }
                    sounds = Some(map.next_value_seed(StrictSectionMap {
                        section: "sounds",
                        max_entries: MAX_SOUNDS,
                        max_key_len: MAX_SOUND_NAME,
                    })?);
                }
                "speech" => {
                    if speech.is_some() {
                        return Err(de::Error::duplicate_field("speech"));
                    }
                    speech = Some(map.next_value_seed(StrictSectionMap {
                        section: "speech",
                        max_entries: MAX_SPEECH,
                        max_key_len: MAX_SPEECH_NAME,
                    })?);
                }
                "music" => {
                    if music.is_some() {
                        return Err(de::Error::duplicate_field("music"));
                    }
                    let list: Vec<Box<RawValue>> = map.next_value()?;
                    if list.len() > MAX_MUSIC {
                        return Err(de::Error::custom(format!(
                            "music: use at most {MAX_MUSIC} tracks per mod"
                        )));
                    }
                    music = Some(list);
                }
                _ => {
                    return Err(de::Error::custom(
                        "unknown field (expected schema, sounds, speech or music)",
                    ));
                }
            }
        }
        let schema = schema.ok_or_else(|| de::Error::missing_field("schema"))?;
        Ok(RawAudioManifest {
            schema,
            sounds: sounds.unwrap_or_default(),
            speech: speech.unwrap_or_default(),
            music: music.unwrap_or_default(),
        })
    }
}

struct ParsedSound {
    name: String,
    files: Vec<String>,
    volume: u8,
    min_volume: u8,
    priority: Priority,
    range: u16,
    limit: u16,
    looped: bool,
    random: bool,
    local: bool,
    global: bool,
    shroud: bool,
}

struct ParsedSpeech {
    name: String,
    file: String,
    sides: [bool; 3],
    priority: Option<LinePriority>,
}

struct ParsedMusic {
    id: String,
    name: Option<String>,
    file: String,
    normal: bool,
    repeat: bool,
    side: Option<usize>,
}

struct ParsedAudioManifest {
    sounds: Vec<ParsedSound>,
    speech: Vec<ParsedSpeech>,
    music: Vec<ParsedMusic>,
}

fn parse_manifest(bytes: &[u8]) -> Result<ParsedAudioManifest, String> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(format!("exceeds {MAX_MANIFEST_BYTES} bytes"));
    }
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let raw = de
        .deserialize_map(RawAudioManifestVisitor)
        .map_err(|e| format_json_error(&e))?;
    de.end().map_err(|e| format_json_error(&e))?;
    if raw.schema != 1 {
        return Err("expected schema 1".into());
    }
    if raw.sounds.is_empty() && raw.speech.is_empty() && raw.music.is_empty() {
        return Err("declare at least one entry in sounds, speech or music".into());
    }

    let mut sounds = Vec::with_capacity(raw.sounds.len());
    for (name, val) in raw.sounds {
        let spec: RawSoundSpec =
            parse_json_object(&val).map_err(|why| format!("sounds.{name}: {why}"))?;
        if spec.files.is_empty() || spec.files.len() > MAX_FILES_PER_SOUND {
            return Err(format!(
                "sounds.{name}: list 1-{MAX_FILES_PER_SOUND} audio files"
            ));
        }
        for f in &spec.files {
            audio_extension(f, true).map_err(|why| format!("sounds.{name}: {why}"))?;
        }
        let volume = spec.volume.unwrap_or(DEFAULT_VOLUME);
        if volume > 100 {
            return Err(format!("sounds.{name}: volume must be 0-100"));
        }
        let min_volume = spec.min_volume.unwrap_or(DEFAULT_MIN_VOLUME);
        if min_volume > 100 {
            return Err(format!("sounds.{name}: min_volume must be 0-100"));
        }
        let priority = spec
            .priority
            .as_deref()
            .map(parse_sound_priority)
            .transpose()
            .map_err(|why| format!("sounds.{name}: {why}"))?
            .unwrap_or(Priority::Normal);
        let range = spec.range.unwrap_or(DEFAULT_RANGE);
        if range > MAX_RANGE {
            return Err(format!("sounds.{name}: range must be 0-{MAX_RANGE}"));
        }
        let limit = spec.limit.unwrap_or(DEFAULT_LIMIT);
        if limit > MAX_LIMIT {
            return Err(format!("sounds.{name}: limit must be 0-{MAX_LIMIT}"));
        }
        sounds.push(ParsedSound {
            name,
            files: spec.files,
            volume,
            min_volume,
            priority,
            range,
            limit,
            looped: spec.looped.unwrap_or(false),
            random: spec.random.unwrap_or(false),
            local: spec.local.unwrap_or(false),
            global: spec.global.unwrap_or(false),
            shroud: spec.shroud.unwrap_or(false),
        });
    }

    let mut speech = Vec::with_capacity(raw.speech.len());
    for (name, val) in raw.speech {
        let spec: RawSpeechSpec =
            parse_json_object(&val).map_err(|why| format!("speech.{name}: {why}"))?;
        audio_extension(&spec.file, true).map_err(|why| format!("speech.{name}: {why}"))?;
        let sides = match spec.sides {
            None => [true, true, true],
            Some(list) => {
                if list.is_empty() || list.len() > 3 {
                    return Err(format!("speech.{name}: sides must list 1-3 voice sets"));
                }
                let mut mask = [false; 3];
                for side in list {
                    let idx =
                        parse_side_name(&side).map_err(|why| format!("speech.{name}: {why}"))?;
                    if mask[idx] {
                        return Err(format!("speech.{name}: duplicate side '{side}'"));
                    }
                    mask[idx] = true;
                }
                mask
            }
        };
        let priority = spec
            .priority
            .as_deref()
            .map(parse_speech_priority)
            .transpose()
            .map_err(|why| format!("speech.{name}: {why}"))?;
        speech.push(ParsedSpeech {
            name,
            file: spec.file,
            sides,
            priority,
        });
    }

    let mut music = Vec::with_capacity(raw.music.len());
    let mut seen_music_ids = BTreeSet::new();
    for (i, val) in raw.music.iter().enumerate() {
        let n = i + 1;
        let spec: RawMusicSpec =
            parse_json_object(val).map_err(|why| format!("music[{n}]: {why}"))?;
        validate_ascii_label(&spec.id, MAX_MUSIC_ID, &format!("music[{n}] id"))?;
        if !seen_music_ids.insert(spec.id.to_ascii_uppercase()) {
            return Err(format!("music[{n}]: duplicate track id (case-insensitive)"));
        }
        if let Some(title) = &spec.name {
            validate_ascii_label(title, MAX_MUSIC_NAME, &format!("music[{n}] name"))?;
        }
        audio_extension(&spec.file, false).map_err(|why| format!("music[{n}]: {why}"))?;
        music.push(ParsedMusic {
            id: spec.id,
            name: spec.name,
            file: spec.file,
            normal: spec.normal.unwrap_or(true),
            repeat: spec.repeat.unwrap_or(false),
            side: spec.side.map(|RawMusicSide::Index(idx)| idx),
        });
    }

    Ok(ParsedAudioManifest {
        sounds,
        speech,
        music,
    })
}

/// Parse `audio.json` and return the deduplicated audio file paths in
/// deterministic staging order: `(path, requires_wav)`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn referenced_files(bytes: &[u8]) -> Result<Vec<(String, bool)>, String> {
    let parsed = parse_manifest(bytes)?;
    let mut order: Vec<(String, bool)> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    let mut record = |path: &str, requires_wav: bool| -> Result<(), String> {
        let key = archive::key(path)?;
        if let Some(&pos) = index.get(&key) {
            order[pos].1 |= requires_wav;
        } else {
            index.insert(key, order.len());
            order.push((path.to_owned(), requires_wav));
        }
        Ok(())
    };
    // Sort sound and speech sections by key so staging order is deterministic
    // regardless of JSON key ordering.
    let mut sound_refs: Vec<(&str, &[String])> = parsed
        .sounds
        .iter()
        .map(|s| (s.name.as_str(), s.files.as_slice()))
        .collect();
    sound_refs.sort_by_key(|(a, _)| a.to_ascii_uppercase());
    for (_, files) in sound_refs {
        for f in files {
            record(f, false)?;
        }
    }
    let mut speech_refs: Vec<(&str, &str)> = parsed
        .speech
        .iter()
        .map(|s| (s.name.as_str(), s.file.as_str()))
        .collect();
    speech_refs.sort_by_key(|(a, _)| a.to_ascii_uppercase());
    for (_, file) in speech_refs {
        record(file, false)?;
    }
    for track in &parsed.music {
        record(&track.file, true)?;
    }
    Ok(order)
}

fn westwood_decoded_bytes(raw: &[u8]) -> usize {
    AudHeader::parse(raw)
        .ok()
        .filter(|h| h.compression == AudCompression::Westwood)
        .map_or(0, |h| {
            (h.output_size as usize)
                .saturating_mul(2)
                .min(MAX_DECODED_CLIP_BYTES)
        })
}

/// Load and validate all audio assets declared in `audio.json` from a ZIP's
/// remaining file table, deduplicating shared paths and enforcing byte and
/// format budgets.
pub(super) async fn load_from_archive(
    manifest_bytes: &[u8],
    files: &mut archive::Files,
    prior_audio_bytes: usize,
    audio_limit: usize,
    work: &mut Work,
) -> Result<ModAudio, String> {
    let parsed = parse_manifest(manifest_bytes)?;
    let mut loaded: BTreeMap<String, (Arc<Vec<u8>>, &'static str, bool)> = BTreeMap::new();
    let mut validated_music: BTreeSet<String> = BTreeSet::new();
    let mut pkg_audio_bytes = 0usize;
    let mut audio_bytes = prior_audio_bytes;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AudioRole {
        Clip,
        Music,
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch(
        path: &str,
        role: AudioRole,
        files: &mut archive::Files,
        loaded: &mut BTreeMap<String, (Arc<Vec<u8>>, &'static str, bool)>,
        pkg_audio_bytes: &mut usize,
        audio_bytes: &mut usize,
        audio_limit: usize,
        work: &mut Work,
    ) -> Result<(String, Arc<Vec<u8>>, &'static str), String> {
        let as_clip = role == AudioRole::Clip;
        let ext = audio_extension(path, as_clip)?;
        let key = archive::key(path)?;
        if let Some((bytes, file_ext, validated_clip)) = loaded.get_mut(&key) {
            if as_clip && !*validated_clip {
                if *file_ext == ".wav" {
                    if validate_wav_within(bytes, MAX_DECODED_CLIP_BYTES).is_none() {
                        return Err(format!("invalid or unsupported WAV audio: {path}"));
                    }
                } else {
                    let decoded_bytes = westwood_decoded_bytes(bytes);
                    if !validate_aud_within(bytes, MAX_DECODED_CLIP_BYTES) {
                        return Err(format!("invalid or unsupported AUD audio: {path}"));
                    }
                    if decoded_bytes > 0 {
                        work.checkpoint(decoded_bytes).await?;
                    }
                }
                *validated_clip = true;
            }
            return Ok((key, bytes.clone(), *file_ext));
        }
        let raw = files.take(path, ext)?;
        if raw.len() > MAX_FILE_BYTES {
            return Err(format!("audio file exceeds 8 MiB: {path}"));
        }
        let next_pkg = pkg_audio_bytes.saturating_add(raw.len());
        if next_pkg > MAX_AUDIO_BYTES {
            return Err("combined mod audio exceeds 32 MiB budget".into());
        }
        let next_total = audio_bytes.saturating_add(raw.len());
        if next_total > audio_limit {
            let mib = audio_limit / (1024 * 1024);
            return Err(format!("combined mod audio exceeds {mib} MiB budget"));
        }
        work.checkpoint(raw.len()).await?;
        if ext == ".wav" {
            let valid = if as_clip {
                validate_wav_within(&raw, MAX_DECODED_CLIP_BYTES).is_some()
            } else {
                validate_wav(&raw).is_some()
            };
            if !valid {
                return Err(format!("invalid or unsupported WAV audio: {path}"));
            }
        } else {
            let decoded_bytes = westwood_decoded_bytes(&raw);
            if !validate_aud_within(&raw, MAX_DECODED_CLIP_BYTES) {
                return Err(format!("invalid or unsupported AUD audio: {path}"));
            }
            if decoded_bytes > 0 {
                work.checkpoint(decoded_bytes).await?;
            }
        }
        *pkg_audio_bytes = next_pkg;
        *audio_bytes = next_total;
        let shared = Arc::new(raw);
        loaded.insert(key.clone(), (shared.clone(), ext, as_clip));
        Ok((key, shared, ext))
    }

    let mut out = ModAudio::default();

    for s in parsed.sounds {
        let mut blobs = Vec::with_capacity(s.files.len());
        for f in &s.files {
            let (_, bytes, _) = fetch(
                f,
                AudioRole::Clip,
                files,
                &mut loaded,
                &mut pkg_audio_bytes,
                &mut audio_bytes,
                audio_limit,
                work,
            )
            .await?;
            blobs.push(bytes);
        }
        let key = s.name.to_ascii_uppercase();
        out.sounds.insert(
            key,
            ModSoundEntry {
                name: s.name,
                files: blobs,
                volume: s.volume,
                min_volume: s.min_volume,
                priority: s.priority,
                range: s.range,
                limit: s.limit,
                looped: s.looped,
                random: s.random,
                local: s.local,
                global: s.global,
                shroud: s.shroud,
            },
        );
    }

    for sp in parsed.speech {
        let (_, bytes, _) = fetch(
            &sp.file,
            AudioRole::Clip,
            files,
            &mut loaded,
            &mut pkg_audio_bytes,
            &mut audio_bytes,
            audio_limit,
            work,
        )
        .await?;
        let samples = sp.sides.map(|enabled| enabled.then(|| bytes.clone()));
        let key = sp.name.to_ascii_uppercase();
        out.speech.insert(
            key,
            ModSpeechEntry {
                name: sp.name,
                samples,
                priority: sp.priority,
            },
        );
    }

    for tr in parsed.music {
        let (key, bytes, ext) = fetch(
            &tr.file,
            AudioRole::Music,
            files,
            &mut loaded,
            &mut pkg_audio_bytes,
            &mut audio_bytes,
            audio_limit,
            work,
        )
        .await?;
        if ext != ".wav" {
            return Err(format!("music track {} must be a .wav file", tr.id));
        }
        if validated_music.insert(key) && playable(&bytes, bytes.len()).is_none() {
            return Err(format!("invalid or unplayable music WAV: {}", tr.file));
        }
        out.music.push(ModMusicTrack {
            id: tr.id,
            name: tr.name,
            file: tr.file,
            bytes,
            normal: tr.normal,
            repeat: tr.repeat,
            side: tr.side,
        });
    }

    Ok(out)
}

impl ModAudio {
    /// Total raw byte footprint of all unique audio blobs retained by this
    /// package or composed set (shared `Arc` pointers are counted once).
    pub fn unique_bytes(&self) -> usize {
        let mut seen = BTreeSet::new();
        let mut total = 0usize;
        let mut count = |blob: &Arc<Vec<u8>>| {
            if seen.insert(Arc::as_ptr(blob) as usize) {
                total = total.saturating_add(blob.len());
            }
        };
        for s in self.sounds.values() {
            for blob in &s.files {
                count(blob);
            }
        }
        for sp in self.speech.values() {
            for blob in sp.samples.iter().flatten() {
                count(blob);
            }
        }
        for tr in &self.music {
            count(&tr.bytes);
        }
        total
    }

    /// Layer a later mod's audio overrides on top of `self`. Matching
    /// case-folded sound/speech/music identifiers are overridden in place.
    pub fn merge_from(&mut self, later: &Self) {
        for (k, v) in &later.sounds {
            self.sounds.insert(k.clone(), v.clone());
        }
        for (k, v) in &later.speech {
            if let Some(existing) = self.speech.get_mut(k) {
                for (dst, src) in existing.samples.iter_mut().zip(&v.samples) {
                    if let Some(blob) = src {
                        *dst = Some(blob.clone());
                    }
                }
                if let Some(p) = v.priority {
                    existing.priority = Some(p);
                }
            } else {
                self.speech.insert(k.clone(), v.clone());
            }
        }
        for tr in &later.music {
            if let Some(existing) = self
                .music
                .iter_mut()
                .find(|t| t.id.eq_ignore_ascii_case(&tr.id))
            {
                *existing = tr.clone();
            } else {
                self.music.push(tr.clone());
            }
        }
    }

    /// Verify combined active-set entry and byte budgets.
    pub fn check_combined_limits(&self, mod_name: &str) -> Result<(), String> {
        if self.sounds.len() > MAX_COMBINED_SOUNDS {
            return Err(format!(
                "{mod_name} brings the total above {MAX_COMBINED_SOUNDS} custom sounds. Disable a mod."
            ));
        }
        if self.speech.len() > MAX_COMBINED_SPEECH {
            return Err(format!(
                "{mod_name} brings the total above {MAX_COMBINED_SPEECH} custom speech entries. Disable a mod."
            ));
        }
        if self.music.len() > MAX_COMBINED_MUSIC {
            return Err(format!(
                "{mod_name} brings the total above {MAX_COMBINED_MUSIC} custom music tracks. Disable a mod."
            ));
        }
        if self.unique_bytes() > MAX_AUDIO_BYTES {
            return Err(format!(
                "{mod_name} brings combined mod audio above 32 MiB. Disable a mod."
            ));
        }
        Ok(())
    }

    /// Apply sound effect / unit voice overrides to a cloned `SoundCatalog`
    /// and `SoundBank`, without touching the base install's copies.
    pub fn apply_sounds(
        &self,
        catalog: &mut SoundCatalog,
        bank: &mut SoundBank,
        full_volume_16383: bool,
    ) {
        let mut blob_stems: BTreeMap<usize, String> = BTreeMap::new();
        for s in self.sounds.values() {
            let mut stems = Vec::with_capacity(s.files.len());
            for blob in &s.files {
                let ptr = Arc::as_ptr(blob) as usize;
                let next_idx = blob_stems.len();
                let stem = blob_stems
                    .entry(ptr)
                    .or_insert_with(|| {
                        let stem = format!("__mod_sfx_{next_idx}");
                        let _ = bank.override_file_bytes(&stem, blob.clone());
                        stem
                    })
                    .clone();
                stems.push(stem);
            }
            catalog.override_entry(SoundEntry {
                name: s.name.clone(),
                samples: stems,
                level: level_from_percent(s.volume, full_volume_16383),
                vshift: 0,
                min_level: min_level_from_percent(s.min_volume),
                priority: s.priority,
                attack: 0,
                decay: 0,
                control: Control {
                    looped: s.looped,
                    random: s.random,
                    ..Control::default()
                },
                placement: Placement {
                    local: s.local,
                    global: s.global,
                    shroud: s.shroud,
                },
                limit: i32::from(s.limit),
                loop_count: 0,
                range: i32::from(s.range),
                delay: (0, 0),
                fshift: (0, 0),
            });
        }
    }

    /// Apply EVA speech overrides to a cloned `SpeechCatalog` and the separate
    /// `voices` `SoundBank` (S-0701 claim 34: announcements never share the SFX
    /// sample bank).
    pub fn apply_speech(&self, catalog: &mut SpeechCatalog, voices: &mut SoundBank) {
        let mut blob_stems: BTreeMap<usize, String> = BTreeMap::new();
        for sp in self.speech.values() {
            let mut side_stems: [Option<String>; 3] = [None, None, None];
            for (i, slot) in sp.samples.iter().enumerate() {
                if let Some(blob) = slot {
                    let ptr = Arc::as_ptr(blob) as usize;
                    let next_idx = blob_stems.len();
                    let stem = blob_stems
                        .entry(ptr)
                        .or_insert_with(|| {
                            let stem = format!("__mod_eva_{next_idx}");
                            let key = speech_file_name(&stem);
                            let _ = voices.override_file_bytes(&key, blob.clone());
                            stem
                        })
                        .clone();
                    side_stems[i] = Some(stem);
                }
            }
            let refs = [
                side_stems[0].as_deref(),
                side_stems[1].as_deref(),
                side_stems[2].as_deref(),
            ];
            catalog.override_line(&sp.name, refs, sp.priority);
        }
    }
}

/// Build a [`Music`] player layering any mod music tracks over the base
/// install's music (or creating a mod-only player if the install has none).
pub(super) fn build_music_player(
    base_music: Option<&InstallMusic>,
    base_source: Option<Box<dyn TrackSource>>,
    mod_audio: Option<&ModAudio>,
    sides: &[String],
) -> Option<Music> {
    let mod_tracks = mod_audio.map(|a| a.music.as_slice()).unwrap_or(&[]);
    if mod_tracks.is_empty() {
        return base_music
            .zip(base_source)
            .map(|(m, src)| m.player_with(src));
    }
    let (mut db, mut present, settings) = match base_music {
        Some(m) => (m.db.clone(), m.files.present(), m.settings),
        None => (
            MusicDatabase::default(),
            Vec::new(),
            MusicSettings::default(),
        ),
    };
    present.resize(db.len(), false);
    let mut overrides = BTreeMap::new();
    for tr in mod_tracks {
        let side = tr.side.map(|idx| {
            sides
                .get(idx)
                .cloned()
                .unwrap_or_else(|| format!("__mod_side_{idx}"))
        });
        let idx = db.override_entry(TrackEntry {
            id: tr.id.clone(),
            file: Some(tr.file.clone()),
            normal: tr.normal,
            repeat: tr.repeat,
            side,
        });
        if idx >= present.len() {
            present.resize(idx + 1, false);
        }
        present[idx] = true;
        overrides.insert(idx, tr.bytes.clone());
    }
    let layered = LayeredTracks::new(overrides, base_source);
    Some(Music::new(db, present, settings, Box::new(layered)))
}
