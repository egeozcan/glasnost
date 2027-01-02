//! The sample bank: samples by name, from the player's files.
//!
//! Samples come from indexed sample banks (IDX/BAG, [`glasnost_fmt::idx`]),
//! AUD files ([`glasnost_fmt::aud`]) and plain PCM WAVE files
//! ([`glasnost_fmt::pcm::Pcm::from_wav`]). They are decoded when first
//! played and then kept.
//!
//! The samples of sound entries come from one indexed bank, found by name
//! through the game's file lookup (S-0701 claim 34, [`discover`]). Which copy
//! wins when the index lists a name twice is not specified (Q-0263): the
//! first copy wins, our interim rule.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use glasnost_fmt::adpcm::IMA_MAX_INDEX;
use glasnost_fmt::aud::{Aud, AudCompression, AudHeader};
use glasnost_fmt::idx::{Idx, IdxEntry};
use glasnost_fmt::limits::MAX_DECOMPRESSED;
use glasnost_fmt::pcm::Pcm;
use glasnost_fmt::wav::WavCoding;
pub use glasnost_fmt::wav::WavInfo;
use glasnost_vfs::Vfs;

use crate::mixer::Clip;

/// Default PCM byte budget for lazy-decoded clips cached by [`SoundBank`]
/// (our design: 24 MiB of decoded 16-bit PCM).
pub const DEFAULT_CACHE_BYTES: usize = 24 * 1024 * 1024;
/// Maximum decoded 16-bit PCM size accepted for a campaign audio cue
/// (16 MiB; nocite: design #631).
pub const MAX_CUE_DECODED_BYTES: usize = 16 * 1024 * 1024;
/// Maximum duration accepted for a campaign audio cue, in seconds
/// (120 s; nocite: design #631).
pub const MAX_CUE_SECONDS: u32 = 120;

/// Where a sample's bytes are.
#[derive(Clone, Debug)]
enum Source {
    /// An entry of an indexed bank, with the bank's data file.
    Idx { entry: IdxEntry, bag: Arc<Vec<u8>> },
    /// An AUD file, decoded on first play.
    Aud(Arc<Vec<u8>>),
    /// A validated RIFF/WAVE file, decoded on first play.
    Wav { info: WavInfo, bytes: Arc<Vec<u8>> },
    /// Already decoded (never evicted by the LRU cache).
    Clip(Arc<Clip>),
}

/// One cached decode outcome in [`SoundBank`].
#[derive(Clone, Debug)]
struct CachedClip {
    /// Uppercase key stored in `cache_index`, used to unlink on eviction.
    key: String,
    clip: Option<Arc<Clip>>,
    /// Decoded PCM sample bytes (`0` for cached failures or free slots,
    /// neither of which are linked into the LRU list).
    bytes: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Samples by name. Names compare with ASCII case folding (S-0701 claim 34:
/// samples are looked up ignoring case).
#[derive(Clone, Debug)]
pub struct SoundBank {
    sources: BTreeMap<String, Source>,
    cache_index: BTreeMap<String, usize>,
    cache_entries: Vec<CachedClip>,
    free_slots: Vec<usize>,
    /// Most-recently-used slot in `cache_entries`.
    lru_head: Option<usize>,
    /// Least-recently-used slot in `cache_entries`.
    lru_tail: Option<usize>,
    cache_bytes: usize,
    cache_budget: usize,
    /// Incremented whenever sources change or a cached clip is evicted so
    /// downstream caches (such as `Audio`'s prepared entries) can release
    /// evicted clips.
    generation: u64,
    misses: u64,
    failures: u64,
}

impl Default for SoundBank {
    fn default() -> Self {
        Self::new()
    }
}

/// The key a name is stored under.
fn key(name: &str) -> String {
    name.to_ascii_uppercase()
}

/// Decoded PCM footprint in bytes of an optional clip.
fn clip_bytes(clip: &Option<Arc<Clip>>) -> usize {
    clip.as_ref()
        .map_or(0, |c| c.samples.len() * std::mem::size_of::<i16>())
}

/// Validates a WAVE file without decoding its sample data, requiring its
/// decoded 16-bit PCM size to fit within `max_pcm_bytes` (capped at
/// [`MAX_DECOMPRESSED`]). Matches the acceptance rules of
/// `Pcm::from_wav(bytes).ok().and_then(Clip::from_pcm)`.
pub fn validate_wav_within(bytes: &[u8], max_pcm_bytes: usize) -> Option<WavInfo> {
    let limit = max_pcm_bytes.min(MAX_DECOMPRESSED) as u64;
    let info = WavInfo::parse(bytes).ok()?;
    let frames = info.frames(bytes.len());
    if frames == 0 {
        return None;
    }
    let samples = frames.saturating_mul(u64::from(info.channels));
    if samples.saturating_mul(2) > limit {
        return None;
    }
    if let WavCoding::Ima { block_align } = info.coding {
        let ch = usize::from(info.channels);
        let present = info.data_present(bytes.len());
        for k in 0..info.chunks(bytes.len()) {
            let start = k.saturating_mul(block_align);
            if start >= present {
                break;
            }
            let block_start = info.data_offset + start;
            for c in 0..ch {
                let &idx = bytes.get(block_start + c * 4 + 2)?;
                if idx > IMA_MAX_INDEX {
                    return None;
                }
            }
        }
    }
    Some(info)
}

/// Validates a WAVE file without decoding its sample data, requiring its
/// decoded 16-bit PCM size to fit within `max_decoded_bytes` (capped at
/// [`MAX_DECOMPRESSED`]) and its duration to be strictly positive and at
/// most `max_seconds` seconds using exact integer arithmetic.
// nocite: design #631
pub fn validate_wav_within_duration(
    bytes: &[u8],
    max_decoded_bytes: usize,
    max_seconds: u32,
) -> Result<WavInfo, String> {
    let info =
        validate_wav_within(bytes, max_decoded_bytes).ok_or_else(|| {
            match WavInfo::parse(bytes) {
                Err(e) => format!("invalid WAVE audio: {e}"),
                Ok(parsed) => {
                    let frames = parsed.frames(bytes.len());
                    let limit = max_decoded_bytes.min(MAX_DECOMPRESSED) as u64;
                    let decoded = frames
                        .saturating_mul(u64::from(parsed.channels))
                        .saturating_mul(2);
                    if frames == 0 {
                        "WAVE audio has zero frames".into()
                    } else if decoded > limit {
                        format!(
                            "WAVE decoded PCM size ({decoded} bytes) exceeds limit ({limit} bytes)"
                        )
                    } else {
                        "WAVE audio contains invalid IMA ADPCM block header".into()
                    }
                }
            }
        })?;
    let frames = info.frames(bytes.len());
    if frames == 0 || info.sample_rate == 0 {
        return Err("WAVE audio has zero duration".into());
    }
    let max_frames = u64::from(info.sample_rate)
        .checked_mul(u64::from(max_seconds))
        .ok_or_else(|| "WAVE duration limit overflow".to_owned())?;
    if frames > max_frames {
        return Err(format!(
            "WAVE audio duration exceeds {max_seconds}s limit ({frames} frames at {} Hz)",
            info.sample_rate
        ));
    }
    Ok(info)
}

/// Validates a WAVE file without decoding its sample data, matching the exact
/// acceptance rules of `Pcm::from_wav(bytes).ok().and_then(Clip::from_pcm)`.
pub fn validate_wav(bytes: &[u8]) -> Option<WavInfo> {
    validate_wav_within(bytes, MAX_DECOMPRESSED)
}

/// Validates an AUD file's header, chunk structure, and decoded 16-bit PCM size
/// against `max_pcm_bytes` (capped at [`MAX_DECOMPRESSED`]) without keeping the
/// decoded samples.
pub fn validate_aud_within(bytes: &[u8], max_pcm_bytes: usize) -> bool {
    let limit = max_pcm_bytes.min(MAX_DECOMPRESSED) as u64;
    let Ok(header) = AudHeader::parse(bytes) else {
        return false;
    };
    let out = u64::from(header.output_size);
    let channels = u64::from(header.channels());
    let samples = if header.sixteen_bit() { out / 2 } else { out };
    if samples < channels || out > MAX_DECOMPRESSED as u64 || samples.saturating_mul(2) > limit {
        return false;
    }
    let Ok(aud) = Aud::parse(bytes) else {
        return false;
    };
    if aud.header.compression == AudCompression::Westwood {
        return aud.decode().ok().and_then(Clip::from_pcm).is_some();
    }
    true
}

/// Validates an AUD file's header, chunk structure, and decoded PCM size
/// without keeping the decoded samples.
pub fn validate_aud(bytes: &[u8]) -> bool {
    validate_aud_within(bytes, MAX_DECOMPRESSED)
}

impl SoundBank {
    /// An empty bank with [`DEFAULT_CACHE_BYTES`] PCM cache budget.
    pub fn new() -> Self {
        Self {
            sources: BTreeMap::new(),
            cache_index: BTreeMap::new(),
            cache_entries: Vec::new(),
            free_slots: Vec::new(),
            lru_head: None,
            lru_tail: None,
            cache_bytes: 0,
            cache_budget: DEFAULT_CACHE_BYTES,
            generation: 0,
            misses: 0,
            failures: 0,
        }
    }

    /// Sets the PCM byte budget for lazy-decoded clips, evicting the least
    /// recently used cached entries immediately if the cache exceeds `bytes`.
    pub fn set_cache_budget(&mut self, bytes: usize) {
        self.cache_budget = bytes;
        self.evict_to(bytes);
    }

    /// The current decoded PCM bytes held in the lazy-decode cache.
    pub fn cache_bytes(&self) -> usize {
        self.cache_bytes
    }

    /// Monotonic generation bumped on source additions and cache evictions.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    fn lru_detach(&mut self, idx: usize) {
        let prev = self.cache_entries[idx].prev.take();
        let next = self.cache_entries[idx].next.take();
        match prev {
            Some(p) => self.cache_entries[p].next = next,
            None => self.lru_head = next,
        }
        match next {
            Some(n) => self.cache_entries[n].prev = prev,
            None => self.lru_tail = prev,
        }
    }

    fn lru_push_front(&mut self, idx: usize) {
        let old_head = self.lru_head;
        self.cache_entries[idx].prev = None;
        self.cache_entries[idx].next = old_head;
        match old_head {
            Some(h) => self.cache_entries[h].prev = Some(idx),
            None => self.lru_tail = Some(idx),
        }
        self.lru_head = Some(idx);
    }

    fn lru_touch(&mut self, idx: usize) {
        if self.lru_head != Some(idx) {
            self.lru_detach(idx);
            self.lru_push_front(idx);
        }
    }

    fn insert_cache_entry(&mut self, owned: String, clip: Option<Arc<Clip>>, bytes: usize) {
        let entry = CachedClip {
            key: owned.clone(),
            clip,
            bytes,
            prev: None,
            next: None,
        };
        let idx = match self.free_slots.pop() {
            Some(slot) => {
                self.cache_entries[slot] = entry;
                slot
            }
            None => {
                let slot = self.cache_entries.len();
                self.cache_entries.push(entry);
                slot
            }
        };
        self.cache_index.insert(owned, idx);
        if bytes > 0 {
            self.lru_push_front(idx);
            self.cache_bytes += bytes;
        }
    }

    fn evict_to(&mut self, target_bytes: usize) {
        let mut evicted = false;
        while self.cache_bytes > target_bytes {
            let Some(tail) = self.lru_tail else {
                break;
            };
            self.lru_detach(tail);
            let entry = &mut self.cache_entries[tail];
            let key = std::mem::take(&mut entry.key);
            let bytes = entry.bytes;
            entry.clip = None;
            entry.bytes = 0;
            self.cache_index.remove(&key);
            self.free_slots.push(tail);
            self.cache_bytes = self.cache_bytes.saturating_sub(bytes);
            evicted = true;
        }
        if evicted {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    fn evict_cached(&mut self, key: &str) {
        let Some(idx) = self.cache_index.remove(key) else {
            return;
        };
        let bytes = self.cache_entries[idx].bytes;
        if bytes > 0 {
            self.lru_detach(idx);
            self.cache_bytes = self.cache_bytes.saturating_sub(bytes);
        }
        let entry = &mut self.cache_entries[idx];
        entry.key.clear();
        entry.clip = None;
        entry.bytes = 0;
        self.free_slots.push(idx);
    }

    /// Adds every sample of an indexed bank; `bag` is its data file. A
    /// name the bank already holds keeps its first copy (Q-0263 interim).
    /// Returns how many samples were added.
    pub fn add_idx(&mut self, idx: &Idx, bag: Rc<[u8]>) -> usize {
        self.add_shared_idx(idx, Arc::new(bag.to_vec()))
    }

    fn add_shared_idx(&mut self, idx: &Idx, bag: Arc<Vec<u8>>) -> usize {
        let mut added = 0;
        for e in &idx.entries {
            if let std::collections::btree_map::Entry::Vacant(v) = self.sources.entry(key(&e.name))
            {
                v.insert(Source::Idx {
                    entry: e.clone(),
                    bag: bag.clone(),
                });
                added += 1;
            }
        }
        if added > 0 {
            self.generation = self.generation.wrapping_add(1);
        }
        added
    }

    /// Adds a sound file by name: an AUD file, or a plain PCM/IMA WAVE file.
    /// A name the bank already holds keeps its first copy. Returns whether
    /// the bytes were recognised and added.
    pub fn add_file(&mut self, name: &str, bytes: Rc<[u8]>) -> bool {
        self.add_file_bytes(name, &bytes)
    }

    /// Like [`Self::add_file`], borrowing the input so the loader need
    /// not allocate a temporary reference-counted copy of each voice.
    /// WAVE files are validated up front and decoded lazily on first play.
    pub fn add_file_bytes(&mut self, name: &str, bytes: &[u8]) -> bool {
        if crate::with_ascii_upper(name, |k| self.sources.contains_key(k)) {
            return false;
        }
        let source = if bytes.starts_with(b"RIFF") {
            match validate_wav(bytes) {
                Some(info) => Source::Wav {
                    info,
                    bytes: Arc::new(bytes.to_vec()),
                },
                None => return false,
            }
        } else if Aud::parse(bytes).is_ok() {
            Source::Aud(Arc::new(bytes.to_vec()))
        } else {
            return false;
        };
        self.sources.insert(key(name), source);
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Adds or replaces a sound file by name: an AUD file, or a plain PCM/IMA
    /// WAVE file. Unlike [`Self::add_file_bytes`], an existing source under
    /// `stem` is replaced, any cached decode is evicted from the LRU cache,
    /// and the bank's generation is incremented. Returns whether the bytes
    /// were recognised and stored.
    pub fn override_file_bytes(&mut self, stem: &str, bytes: Arc<Vec<u8>>) -> bool {
        let source = if bytes.starts_with(b"RIFF") {
            match validate_wav(&bytes) {
                Some(info) => Source::Wav { info, bytes },
                None if validate_aud(&bytes) => Source::Aud(bytes),
                None => return false,
            }
        } else if validate_aud(&bytes) {
            Source::Aud(bytes)
        } else {
            return false;
        };
        let k = key(stem);
        self.evict_cached(&k);
        self.sources.insert(k, source);
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Adds decoded PCM by name (first copy wins). Returns whether it was
    /// playable and added.
    pub fn add_pcm(&mut self, name: &str, pcm: Pcm) -> bool {
        if crate::with_ascii_upper(name, |k| self.sources.contains_key(k)) {
            return false;
        }
        match Clip::from_pcm(pcm) {
            Some(c) => {
                self.sources.insert(key(name), Source::Clip(Arc::new(c)));
                self.generation = self.generation.wrapping_add(1);
                true
            }
            None => false,
        }
    }

    /// Samples held.
    pub fn len(&self) -> usize {
        self.sources.len()
    }

    /// Whether the bank is empty.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Whether the bank holds a sample of that name.
    pub fn contains(&self, name: &str) -> bool {
        crate::with_ascii_upper(name, |k| self.sources.contains_key(k))
    }

    /// Sample names, in key order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.sources.keys().map(String::as_str)
    }

    /// Lookups of names the bank does not hold (for diagnostics: how much
    /// of the rules data's sound names resolve under the interim rules).
    pub fn misses(&self) -> u64 {
        self.misses
    }

    /// Samples that failed to decode.
    pub fn failures(&self) -> u64 {
        self.failures
    }

    /// The decoded sample of that name, decoding it on first use.
    pub fn clip(&mut self, name: &str) -> Option<Arc<Clip>> {
        crate::with_ascii_upper(name, |k| {
            if let Some(&idx) = self.cache_index.get(k) {
                if self.cache_entries[idx].bytes > 0 {
                    self.lru_touch(idx);
                }
                return self.cache_entries[idx].clip.clone();
            }
            let Some(source) = self.sources.get(k) else {
                self.misses += 1;
                return None;
            };
            let decoded = match source {
                Source::Clip(c) => return Some(c.clone()),
                Source::Idx { entry, bag } => {
                    // An entry's offset is into its own bank's data file.
                    entry
                        .decode(bag)
                        .ok()
                        .and_then(Clip::from_pcm)
                        .map(Arc::new)
                }
                Source::Aud(bytes) => Aud::parse(bytes)
                    .and_then(|a| a.decode())
                    .ok()
                    .and_then(Clip::from_pcm)
                    .map(Arc::new),
                Source::Wav { info, bytes } => info
                    .decode(bytes)
                    .ok()
                    .and_then(Clip::from_pcm)
                    .map(Arc::new),
            };
            let bytes = clip_bytes(&decoded);
            if decoded.is_none() {
                self.failures += 1;
                self.insert_cache_entry(k.to_owned(), None, 0);
            } else if bytes <= self.cache_budget {
                let target = self.cache_budget.saturating_sub(bytes);
                self.evict_to(target);
                self.insert_cache_entry(k.to_owned(), decoded.clone(), bytes);
            }
            decoded
        })
    }
}

/// What [`discover`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoverReport {
    /// Index files found (0 or 1).
    pub banks: usize,
    /// Index files whose data file was missing or unreadable, or that did
    /// not parse.
    pub unpaired: usize,
    /// Samples added.
    pub samples: usize,
}

/// The sample bank's index file (S-0701 Import mapping, claim 34).
pub const INDEX_FILE: &str = "audio.idx"; // spec: S-0701 Import mapping (`AUDIO.IDX`, matched ignoring case)
/// The sample bank's data file (S-0701 Import mapping, claim 34).
pub const DATA_FILE: &str = "audio.bag"; // spec: S-0701 Import mapping (`AUDIO.BAG`, matched ignoring case)

/// Builds the sample bank: the index file and the data file, each found
/// through the game's file lookup (S-0005), so either may be a member of a
/// mounted archive or a loose file (S-0701 claim 34).
pub async fn discover(vfs: &Vfs) -> (SoundBank, DiscoverReport) {
    let mut bank = SoundBank::new();
    let mut report = DiscoverReport::default();
    // spec: S-0701 claim 34 and S-0005 claim 10a (one named bank: its index file and data file each resolved on its own through the ordinary file lookup; no other bank is searched)
    let Some(idx_ref) = vfs.resolve(INDEX_FILE) else {
        return (bank, report);
    };
    report.banks = 1;
    let idx = match vfs.read_resolved(&idx_ref).await {
        Ok(bytes) => Idx::parse(&bytes).ok(),
        Err(_) => None,
    };
    let bag = match vfs.resolve(DATA_FILE) {
        Some(r) => vfs.read_resolved(&r).await.ok(),
        None => None,
    };
    match (idx, bag) {
        (Some(idx), Some(bag)) => report.samples = bank.add_shared_idx(&idx, Arc::new(bag)),
        _ => report.unpaired = 1,
    }
    (bank, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_fmt::aud::{AudCompression, AudWriter};
    use glasnost_fmt::idx::{IdxEncoding, IdxSound, IdxWriter};

    fn tone(rate: u32, channels: u16, seed: u64) -> Pcm {
        Pcm::synthetic_tone(rate, channels, 600, 40, 6000, seed)
    }

    /// An indexed bank of our own with invented sample names.
    fn bank_bytes(names: &[&str], seed: u64) -> (Vec<u8>, Vec<u8>) {
        IdxWriter {
            sounds: names
                .iter()
                .enumerate()
                .map(|(i, n)| IdxSound {
                    name: (*n).into(),
                    pcm: tone(22050, 1, seed + i as u64),
                    encoding: if i % 2 == 0 {
                        IdxEncoding::RawPcm
                    } else {
                        IdxEncoding::Ima
                    },
                })
                .collect(),
        }
        .write()
    }

    #[test]
    fn idx_samples_resolve_case_insensitively_and_decode_once() {
        let (idx, bag) = bank_bytes(&["zap01", "Hum02"], 1);
        let mut b = SoundBank::new();
        assert_eq!(b.add_idx(&Idx::parse(&idx).unwrap(), Rc::from(bag)), 2);
        let raw = b.clip("ZAP01").unwrap();
        assert_eq!(raw.samples, tone(22050, 1, 1).samples);
        let ima = b.clip("hum02").unwrap();
        assert!(ima.frames() >= 600, "{}", ima.frames());
        assert!(Arc::ptr_eq(&ima, &b.clip("HUM02").unwrap()));
        assert!(b.clip("nothing").is_none());
        assert_eq!(b.misses(), 1);
    }

    #[test]
    fn the_first_copy_of_a_name_wins() {
        let (i1, b1) = bank_bytes(&["dup"], 10);
        let (i2, b2) = bank_bytes(&["DUP", "other"], 20);
        let mut b = SoundBank::new();
        b.add_idx(&Idx::parse(&i1).unwrap(), Rc::from(b1));
        assert_eq!(b.add_idx(&Idx::parse(&i2).unwrap(), Rc::from(b2)), 1);
        assert_eq!(b.clip("dup").unwrap().samples, tone(22050, 1, 10).samples);
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn aud_and_wav_files_are_added_by_name() {
        let pcm = tone(11025, 1, 3);
        let aud = AudWriter {
            compression: AudCompression::Ima,
            pcm: pcm.clone(),
            chunk_frames: 256,
        }
        .write();
        let mut b = SoundBank::new();
        assert!(b.add_file("beep.aud", Rc::from(aud)));
        assert!(b.add_file("boop.wav", Rc::from(pcm.to_wav())));
        assert!(!b.add_file("junk", Rc::from(&b"not sound"[..])));
        assert!(b.clip("BEEP.AUD").unwrap().frames() >= 600);
        assert_eq!(b.clip("boop.wav").unwrap().samples, pcm.samples);
        assert!(b.add_pcm("made", tone(8000, 1, 4)));
        assert!(b.contains("MADE"));
    }

    // spec: S-0701 claim 34 (the bank's two files by name through the file lookup, loose files included; other banks are not read)
    #[test]
    fn discover_reads_the_named_bank_files() {
        use glasnost_fmt::mix::{HeaderCipher, MixKeys};
        use glasnost_fmt::mix_key::RsaKeyPair;
        use glasnost_vfs::source::MemSource;
        use glasnost_vfs::{GameOptions, MountOptions, PickedFile};

        let (i1, b1) = bank_bytes(&["alpha", "shared"], 1);
        let (i2, b2) = bank_bytes(&["beta"], 9);
        let picked = |path: &str, bytes: Vec<u8>| PickedFile {
            path: path.into(),
            source: Rc::new(MemSource(bytes)),
        };
        let files = vec![
            picked("AUDIO.IDX", i1),
            picked("Audio.Bag", b1),
            picked("other.idx", i2),
            picked("other.bag", b2),
        ];
        let keys = MixKeys {
            rsa: RsaKeyPair::synthetic().public().clone(),
            cipher: HeaderCipher::BigEndianWords,
        };
        let mut vfs = Vfs::new(keys, MountOptions::default());
        pollster::block_on(vfs.mount_install(files));
        let on = GameOptions {
            mod_layer: true,
            ..GameOptions::default()
        };
        pollster::block_on(vfs.mount_startup(on));
        let (mut bank, report) = pollster::block_on(discover(&vfs));
        assert_eq!(
            report,
            DiscoverReport {
                banks: 1,
                unpaired: 0,
                samples: 2
            }
        );
        assert!(bank.clip("SHARED").is_some());
        assert!(bank.clip("beta").is_none());
    }

    #[test]
    fn no_index_file_gives_an_empty_bank() {
        use glasnost_fmt::mix::{HeaderCipher, MixKeys};
        use glasnost_fmt::mix_key::RsaKeyPair;
        use glasnost_vfs::MountOptions;

        let keys = MixKeys {
            rsa: RsaKeyPair::synthetic().public().clone(),
            cipher: HeaderCipher::BigEndianWords,
        };
        let vfs = Vfs::new(keys, MountOptions::default());
        let (bank, report) = pollster::block_on(discover(&vfs));
        assert_eq!(report, DiscoverReport::default());
        assert!(bank.is_empty());
    }

    /// Benchmarks loading 64 announcer IMA WAV files into a `SoundBank` and
    /// performing 100k case-folded lookups.
    #[test]
    #[ignore]
    fn bench_bank_wav_load_and_lookup() {
        use std::time::Instant;

        let wavs: Vec<(String, Vec<u8>)> = (0..64)
            .map(|i| {
                let pcm = Pcm::synthetic_tone(22_050, 1, 33_075, 40, 8000, i as u64 + 1);
                let (wav, _) = glasnost_fmt::wav::ima_wav(&pcm, 512);
                (format!("eva_line_{i:02}.wav"), wav)
            })
            .collect();

        let t0 = Instant::now();
        let mut bank = SoundBank::new();
        for (name, bytes) in &wavs {
            assert!(bank.add_file_bytes(name, bytes));
        }
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

        // Warm 4 clips and time 100k lookups
        for (name, _) in wavs.iter().take(4) {
            assert!(bank.clip(name).is_some());
        }
        let t1 = Instant::now();
        let mut hits = 0usize;
        for k in 0..100_000usize {
            if bank.clip(&wavs[k % 4].0).is_some() {
                hits += 1;
            }
        }
        let lookup_ns = t1.elapsed().as_secs_f64() * 1e9 / 100_000.0;
        assert_eq!(hits, 100_000);
        println!(
            "bench_bank_wav_load_and_lookup: load 64 IMA WAVs in {load_ms:.3} ms, lookup {lookup_ns:.1} ns/call"
        );
    }

    #[test]
    fn lazy_wav_validates_corrupt_files_and_decodes_on_first_play() {
        let pcm = tone(22050, 2, 11);
        let (ima, recon) = glasnost_fmt::wav::ima_wav(&pcm, 256);
        let plain = pcm.to_wav();

        // Corrupt IMA step index (> 88) inside the first block header.
        let info = WavInfo::parse(&ima).unwrap();
        let mut bad_ima_idx = ima.clone();
        bad_ima_idx[info.data_offset + 2] = IMA_MAX_INDEX + 1;

        // Header with 0 data frames.
        let empty_wav = Pcm {
            sample_rate: 22050,
            channels: 1,
            samples: Vec::new(),
        }
        .to_wav();

        // Unsupported format code (2).
        let mut bad_fmt = plain.clone();
        bad_fmt[20..22].copy_from_slice(&2u16.to_le_bytes());

        let mut b = SoundBank::new();
        assert!(!b.add_file_bytes("bad_idx.wav", &bad_ima_idx));
        assert!(!b.add_file_bytes("empty.wav", &empty_wav));
        assert!(!b.add_file_bytes("bad_fmt.wav", &bad_fmt));
        assert!(!b.add_file_bytes("short.wav", b"RIFF1234"));
        assert!(b.is_empty());

        // Valid WAVs are accepted lazily without populating the PCM cache yet.
        assert!(b.add_file_bytes("plain.wav", &plain));
        assert!(b.add_file_bytes("ima.wav", &ima));
        assert_eq!(b.cache_bytes(), 0);

        let c_plain = b.clip("PLAIN.WAV").unwrap();
        assert_eq!(c_plain.samples, pcm.samples);
        let c_ima = b.clip("IMA.WAV").unwrap();
        assert_eq!(c_ima.samples, recon);
        assert!(b.cache_bytes() > 0);
        assert!(Arc::ptr_eq(&c_ima, &b.clip("ima.wav").unwrap()));
    }

    #[test]
    fn lru_cache_evicts_oldest_and_never_evicts_predecoded_clips() {
        let (idx, bag) = bank_bytes(&["a", "b", "c"], 1);
        let mut b = SoundBank::new();
        b.add_idx(&Idx::parse(&idx).unwrap(), Rc::from(bag));
        b.add_pcm("pinned", tone(22050, 1, 99));
        let pinned_ptr = b.clip("pinned").unwrap();
        assert_eq!(b.cache_bytes(), 0, "Source::Clip bypasses LRU cache");

        // Each tone has 600 mono i16 samples = 1200 bytes (or slightly more for IMA).
        let a = b.clip("a").unwrap();
        let a_bytes = a.samples.len() * 2;
        let b_clip = b.clip("b").unwrap();
        let b_bytes = b_clip.samples.len() * 2;
        // Budget fits two clips, not three.
        let budget = a_bytes + b_bytes;
        b.set_cache_budget(budget);
        assert_eq!(b.cache_bytes(), a_bytes + b_bytes);

        // Touch `a` so `b` becomes the least recently used.
        assert!(Arc::ptr_eq(&a, &b.clip("A").unwrap()));
        let gen_before = b.generation();
        let c = b.clip("c").unwrap();
        assert!(b.cache_bytes() <= budget);
        assert_ne!(b.generation(), gen_before, "eviction bumps generation");

        // `a` and `c` remain cached; `b` was evicted and re-decodes identically.
        assert!(Arc::ptr_eq(&a, &b.clip("a").unwrap()));
        assert!(Arc::ptr_eq(&c, &b.clip("c").unwrap()));
        let b_again = b.clip("b").unwrap();
        assert!(!Arc::ptr_eq(&b_clip, &b_again));
        assert_eq!(b_again.samples, b_clip.samples);

        // Pre-decoded `Source::Clip` is never evicted even with a 0-byte budget.
        b.set_cache_budget(0);
        assert_eq!(b.cache_bytes(), 0);
        assert!(Arc::ptr_eq(&pinned_ptr, &b.clip("PINNED").unwrap()));
        // Oversized clip still decodes and returns without caching.
        assert_eq!(b.clip("a").unwrap().samples, a.samples);
        assert_eq!(b.cache_bytes(), 0);
    }

    #[test]
    fn override_file_bytes_evicts_lru_updates_generation_and_decodes_replacement() {
        let base_pcm = tone(22050, 1, 10);
        let mod_pcm = tone(22050, 1, 42);
        let other_pcm = tone(22050, 1, 77);
        let aud = AudWriter {
            compression: AudCompression::Ima,
            pcm: tone(11025, 1, 99),
            chunk_frames: 256,
        }
        .write();

        let mut b = SoundBank::new();
        assert!(b.add_file_bytes("sfx01", &base_pcm.to_wav()));
        assert!(b.add_file_bytes("keep", &other_pcm.to_wav()));

        // Decode both into the LRU cache.
        let c_base = b.clip("SFX01").unwrap();
        let c_keep = b.clip("KEEP").unwrap();
        assert_eq!(c_base.samples, base_pcm.samples);
        let expected_bytes = (c_base.samples.len() + c_keep.samples.len()) * 2;
        assert_eq!(b.cache_bytes(), expected_bytes);

        // Invalid replacement is rejected without touching the existing source or generation.
        let gen_before = b.generation();
        assert!(!b.override_file_bytes("sfx01", Arc::new(b"not audio".to_vec())));
        assert_eq!(b.generation(), gen_before);
        assert_eq!(b.cache_bytes(), expected_bytes);
        assert!(Arc::ptr_eq(&c_base, &b.clip("sfx01").unwrap()));

        // Valid WAV replacement evicts only `sfx01`, subtracts its cached bytes,
        // bumps generation, and decodes the replacement on next lookup.
        assert!(b.override_file_bytes("SfX01", Arc::new(mod_pcm.to_wav())));
        assert_ne!(b.generation(), gen_before);
        assert_eq!(b.cache_bytes(), c_keep.samples.len() * 2);
        assert!(Arc::ptr_eq(&c_keep, &b.clip("keep").unwrap()));
        let c_mod = b.clip("sfx01").unwrap();
        assert_eq!(c_mod.samples, mod_pcm.samples);
        assert_eq!(
            b.cache_bytes(),
            (c_mod.samples.len() + c_keep.samples.len()) * 2
        );

        // Valid AUD replacement also works and adds new stems cleanly.
        let gen_aud = b.generation();
        assert!(b.override_file_bytes("brand_new", Arc::new(aud)));
        assert_ne!(b.generation(), gen_aud);
        assert!(b.clip("BRAND_NEW").unwrap().frames() >= 600);
    }

    #[test]
    fn validate_within_caps_decoded_pcm_for_wav_and_westwood_aud() {
        // WAV: 600 mono 16-bit samples = 1200 decoded PCM bytes.
        let pcm = tone(22050, 1, 5);
        let (ima, _) = glasnost_fmt::wav::ima_wav(&pcm, 256);
        let decoded_wav_bytes = WavInfo::parse(&ima).unwrap().frames(ima.len()) as usize * 2;
        assert!(validate_wav_within(&ima, decoded_wav_bytes).is_some());
        assert!(validate_wav_within(&ima, decoded_wav_bytes - 1).is_none());

        // Small valid Westwood AUD: 600 mono 8-bit samples = 1200 decoded 16-bit PCM bytes.
        let ww = AudWriter {
            compression: AudCompression::Westwood,
            pcm: pcm.clone(),
            chunk_frames: 256,
        }
        .write();
        assert!(validate_aud_within(&ww, 1200));
        assert!(!validate_aud_within(&ww, 1199));

        // Tiny Westwood AUD decompression bomb claiming >16 MiB decoded 16-bit PCM
        // (140 chunks * 64_000 8-bit samples = 8_960_000 samples = 17_920_000 PCM bytes).
        let chunk_out: u16 = 64_000;
        let chunk_in: u16 = 1_000;
        let chunks: u32 = 140;
        let output_size = u32::from(chunk_out) * chunks;
        let compressed_size = (8 + u32::from(chunk_in)) * chunks;
        let mut bomb = Vec::with_capacity(12 + compressed_size as usize);
        bomb.extend_from_slice(&22050u16.to_le_bytes());
        bomb.extend_from_slice(&compressed_size.to_le_bytes());
        bomb.extend_from_slice(&output_size.to_le_bytes());
        bomb.push(0); // mono 8-bit
        bomb.push(AudCompression::Westwood.code());
        for _ in 0..chunks {
            bomb.extend_from_slice(&chunk_in.to_le_bytes());
            bomb.extend_from_slice(&chunk_out.to_le_bytes());
            bomb.extend_from_slice(&glasnost_fmt::aud::CHUNK_ID.to_le_bytes());
            bomb.resize(bomb.len() + usize::from(chunk_in), 0x00);
        }
        assert!(bomb.len() < 200 * 1024);
        assert!(Aud::parse(&bomb).is_ok(), "structurally valid AUD header");
        assert!(!validate_aud_within(&bomb, 16 * 1024 * 1024));
    }

    #[test]
    fn override_file_bytes_accepts_aud_starting_with_riff_bytes() {
        // AUD header bytes 0..2 are u16 sample_rate (`RI` = 18770 Hz) and bytes
        // 2..6 are u32 compressed_size (`FF\0\0` = 0x00004646 = 17990 bytes).
        // Two IMA chunks of 18000 and 17948 mono samples yield:
        // (8 + 9000) + (8 + 8974) = 17990 compressed bytes.
        let sample_rate = u32::from(u16::from_le_bytes(*b"RI"));
        let pcm = Pcm::synthetic_tone(sample_rate, 1, 18_000 + 17_948, 40, 5000, 7);
        let aud = AudWriter {
            compression: AudCompression::Ima,
            pcm,
            chunk_frames: 18_000,
        }
        .write();
        assert!(aud.starts_with(b"RIFF"), "AUD starts with RIFF magic");
        assert!(validate_wav(&aud).is_none());
        assert!(validate_aud(&aud));

        let mut bank = SoundBank::new();
        assert!(bank.override_file_bytes("riff_aud", Arc::new(aud)));
        assert_eq!(bank.clip("RIFF_AUD").unwrap().frames(), 18_000 + 17_948);
    }

    // nocite: design #631
    #[test]
    fn validate_wav_within_duration_enforces_frames_duration_and_decoded_cap() {
        // Positive valid WAV at exact 120s boundary (100 Hz * 120s = 12_000 frames).
        let exact_120s = Pcm {
            sample_rate: 100,
            channels: 1,
            samples: vec![1000; 12_000],
        }
        .to_wav();
        let info =
            validate_wav_within_duration(&exact_120s, MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS)
                .expect("exact 120s WAV must pass");
        assert_eq!(info.sample_rate, 100);
        assert_eq!(info.frames(exact_120s.len()), 12_000);

        // 1 frame over 120s must fail with exact integer math (no float rounding).
        let over_120s = Pcm {
            sample_rate: 100,
            channels: 1,
            samples: vec![1000; 12_001],
        }
        .to_wav();
        assert!(
            validate_wav_within_duration(&over_120s, MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS)
                .is_err(),
            "1 frame over 120s must fail"
        );

        // Zero frames fails.
        let empty_wav = Pcm {
            sample_rate: 22_050,
            channels: 1,
            samples: Vec::new(),
        }
        .to_wav();
        assert!(
            validate_wav_within_duration(&empty_wav, MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS)
                .is_err()
        );

        // Zero max_seconds fails for any positive WAV, and tight decoded limit is enforced.
        let short_wav = tone(22_050, 1, 7).to_wav();
        assert!(validate_wav_within_duration(&short_wav, MAX_CUE_DECODED_BYTES, 0).is_err());
        assert!(validate_wav_within_duration(&short_wav, 1200, MAX_CUE_SECONDS).is_ok());
        assert!(validate_wav_within_duration(&short_wav, 1199, MAX_CUE_SECONDS).is_err());

        // Non-WAV input fails.
        assert!(
            validate_wav_within_duration(b"not a wave", MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS)
                .is_err()
        );

        // Valid mono IMA ADPCM WAV within <= 120s duration (87.9s @ 96 kHz) whose
        // decoded 16-bit PCM exceeds 16 MiB (8_300 * 1017 * 2 = 16_882_200 bytes).
        let block_align: u16 = 512;
        let blocks = 8_300usize;
        let data_len = blocks * usize::from(block_align);
        let mut over_16mib = Vec::with_capacity(44 + data_len);
        over_16mib.extend_from_slice(b"RIFF");
        over_16mib.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        over_16mib.extend_from_slice(b"WAVE");
        over_16mib.extend_from_slice(b"fmt ");
        over_16mib.extend_from_slice(&16u32.to_le_bytes());
        over_16mib.extend_from_slice(&0x11u16.to_le_bytes()); // IMA ADPCM
        over_16mib.extend_from_slice(&1u16.to_le_bytes()); // mono
        over_16mib.extend_from_slice(&96_000u32.to_le_bytes()); // 96 kHz
        over_16mib.extend_from_slice(&48_000u32.to_le_bytes()); // byte rate
        over_16mib.extend_from_slice(&block_align.to_le_bytes());
        over_16mib.extend_from_slice(&4u16.to_le_bytes()); // 4-bit IMA
        over_16mib.extend_from_slice(b"data");
        over_16mib.extend_from_slice(&(data_len as u32).to_le_bytes());
        over_16mib.resize(over_16mib.len() + data_len, 0);

        let parsed = WavInfo::parse(&over_16mib).expect("valid IMA WAV header");
        let decoded_bytes = parsed.frames(over_16mib.len()) as usize * 2;
        assert!(decoded_bytes > MAX_CUE_DECODED_BYTES);
        assert!(
            validate_wav_within_duration(&over_16mib, MAX_CUE_DECODED_BYTES, MAX_CUE_SECONDS)
                .is_err(),
            "decoded PCM over 16 MiB must fail"
        );
        assert!(
            validate_wav_within_duration(&over_16mib, decoded_bytes, MAX_CUE_SECONDS).is_ok(),
            "raising decoded cap accepts the same <=120s IMA WAV"
        );
    }
}
