//! Virtual file system over the user's own game install.
//!
//! - **Mounting for browsing.** Top-level archives come from the folder the
//!   user picked ([`Vfs::mount_install`]). Archives nested inside them are
//!   found by content: an entry whose bytes start with a MIX header that is
//!   exactly consistent with the entry's size is mounted as an archive
//!   (names are not stored in archives, so content is the only reliable
//!   signal for browsing).
//! - **The game's search order** (S-0005) is built separately by
//!   [`Vfs::mount_startup`] and [`Vfs::mount_game`]: archives are mounted by
//!   name, in the original's order, each resolved through the loose files
//!   and the archives mounted before it. Only archives in that order take
//!   part in [`Vfs::resolve`]; the others stay browsable. See [`game`].
//! - **Reads are lazy**: mounting reads only headers, and file contents are
//!   read by range from the picked files when asked for.
//! - **Loose files** in the picked folder are honoured as S-0005 says for
//!   the archives of the search order; loose *data* files win over archive
//!   members only when the mod layer is on ([`game::GameOptions::mod_layer`],
//!   PLAN.md 4.3: off by default). Otherwise a loose file that would have won
//!   is reported, never read.
//!
//! Nothing here ever ships or caches game data in this repository; see
//! CONTRIBUTING.md, "No EA bytes, anywhere". Errors carry offsets, sizes
//! and archive names, never contents.

use std::io;
use std::rc::Rc;

use glasnost_fmt::mix::{
    MixEntry, MixIndex, MixIndexReader, MixKeys, MixLayout, id_hash, may_be_mix,
};

pub mod game;
pub mod names;
pub mod source;
pub mod theater;

pub use game::{GameOptions, GameQuirks, Resolved, SearchRank, StartupReport};
pub use names::Names;
pub use source::{ByteSource, MemSource, ReadFuture};

/// File name of the optional top-level archive of high-resolution art. It
/// holds pictures alone: it is mounted for the drawing to read, and takes no
/// part in the search order or in looking through archives by content.
pub const HD_ARCHIVE: &str = "glasnost-hd.mix";

/// Index of a picked file in a [`Vfs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceId(pub u32);

/// Index of a mounted archive in a [`Vfs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArchiveId(pub u32);

/// Bytes of one picked file: `len` bytes at `offset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    /// The picked file holding the bytes.
    pub source: SourceId,
    /// Offset within it.
    pub offset: u64,
    /// Length.
    pub len: u64,
}

/// A mounted archive.
#[derive(Clone, Debug)]
pub struct Archive {
    /// Its own name: the file name for top-level archives, else a known name
    /// or the hex ID.
    pub name: String,
    /// Path for display: parent path, `/`, own name.
    pub path: String,
    /// Containing archive and the entry ID there, if nested.
    pub parent: Option<(ArchiveId, u32)>,
    /// Nesting depth (top level is 0).
    pub depth: u32,
    /// Where the archive's bytes are.
    pub location: Location,
    /// Its index.
    pub index: MixIndex,
}

impl Archive {
    /// Whether this is the top-level [`HD_ARCHIVE`].
    pub fn is_hd(&self) -> bool {
        self.parent.is_none() && self.name.eq_ignore_ascii_case(HD_ARCHIVE)
    }

    /// Whether the header was encrypted.
    pub fn encrypted(&self) -> bool {
        matches!(
            self.index.layout,
            MixLayout::Flagged {
                encrypted: true,
                ..
            }
        )
    }
}

/// A file found by lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRef {
    /// Archive holding it.
    pub archive: ArchiveId,
    /// Its index entry.
    pub entry: MixEntry,
}

/// A byte sub-range within a [`Resolved`] file, for [`Vfs::read_resolved_ranges`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRange {
    /// The resolved file.
    pub file: Resolved,
    /// Byte offset from the start of `file`.
    pub offset: u64,
    /// Maximum bytes to read (clamped to the remaining bytes of `file`).
    pub len: u64,
}

/// A file in the picked folder that is not mounted as an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LooseFile {
    /// Name relative to the picked folder.
    pub name: String,
    /// Size in bytes.
    pub len: u64,
    /// Its bytes (read only when the mod layer allows it).
    pub source: SourceId,
}

/// One file of the folder the user picked.
pub struct PickedFile {
    /// Path relative to the picked folder, with `/` separators.
    pub path: String,
    /// Its bytes.
    pub source: Rc<dyn ByteSource>,
}

/// Why an archive could not be mounted.
#[derive(Debug)]
pub enum MountError {
    /// Reading failed.
    Io(io::Error),
    /// The header is malformed or inconsistent with the archive's size.
    Format(glasnost_fmt::Error),
    /// A configured limit was reached (depth or archive count).
    Limit(&'static str),
}

impl std::fmt::Display for MountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "read failed: {e}"),
            Self::Format(e) => write!(f, "{e}"),
            Self::Limit(what) => write!(f, "limit reached: {what}"),
        }
    }
}

impl std::error::Error for MountError {}

impl From<io::Error> for MountError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<glasnost_fmt::Error> for MountError {
    fn from(e: glasnost_fmt::Error) -> Self {
        Self::Format(e)
    }
}

/// Mounting options.
#[derive(Clone, Debug)]
pub struct MountOptions {
    /// Look for archives inside archives.
    pub scan_nested: bool,
    /// Deepest nesting followed (top level is 0).
    pub max_depth: u32,
    /// Most archives mounted in total.
    pub max_archives: usize,
    /// File extensions (lower-case) of top-level files mounted as archives.
    pub archive_extensions: Vec<String>,
}

impl Default for MountOptions {
    fn default() -> Self {
        Self {
            scan_nested: true,
            // Engineering bounds of our own against hostile archives.
            max_depth: 4,
            max_archives: 4096,
            // MIX containers: archives, and the two map-package extensions,
            // which are MIX containers too.
            archive_extensions: vec!["mix".into(), "mmx".into(), "yro".into()],
        }
    }
}

/// Outcome of [`Vfs::mount_install`].
#[derive(Debug, Default)]
pub struct MountReport {
    /// Top-level archives mounted.
    pub top_level: Vec<ArchiveId>,
    /// Nested archives mounted.
    pub nested: Vec<ArchiveId>,
    /// Top-level archives that failed, with the reason.
    pub failed: Vec<(String, MountError)>,
    /// Nested candidates (entries that start like a MIX header) that turned
    /// out not to be consistent archives.
    pub nested_rejected: usize,
    /// Top-level files whose names differ only in letter case (S-0005 Edge
    /// cases: an import error; the second name is ignored).
    pub case_clashes: Vec<(String, String)>,
}

/// The mounted install. Cloning the mount gives a private search order and
/// archive index while sharing the underlying byte sources.
#[derive(Clone)]
pub struct Vfs<S = Rc<dyn ByteSource>> {
    keys: MixKeys,
    options: MountOptions,
    sources: Vec<(String, S)>,
    archives: Vec<Archive>,
    names: Names,
    loose: Vec<LooseFile>,
    /// Top-level files of the picked folder by upper-cased name.
    top: std::collections::BTreeMap<Vec<u8>, game::TopFile>,
    /// The game's search order, rank 1 first (S-0005).
    search: Vec<SearchRank>,
    /// Top-level files whose names differ only in letter case.
    case_clashes: Vec<(String, String)>,
    game: game::GameState,
}

/// A mounted native install between threads. Archive indexes, locations
/// and search order move intact. Only the local handles are rewrapped.
#[cfg(not(target_arch = "wasm32"))]
pub type SharedVfs = Vfs<source::SharedSource>;

#[cfg(not(target_arch = "wasm32"))]
impl<S> Vfs<S> {
    fn map_sources<T>(self, mut f: impl FnMut(S) -> T) -> Vfs<T> {
        Vfs {
            sources: self
                .sources
                .into_iter()
                .map(|(name, s)| (name, f(s)))
                .collect(),
            keys: self.keys,
            options: self.options,
            archives: self.archives,
            names: self.names,
            loose: self.loose,
            top: self.top,
            search: self.search,
            case_clashes: self.case_clashes,
            game: self.game,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Vfs {
    /// Prepare a move to a worker. Return the original mount if it has
    /// any thread-local sources (for example a custom test reader).
    pub fn into_shared(self) -> Result<SharedVfs, Box<Self>> {
        let Some(handles) = self
            .sources
            .iter()
            .map(|(_, s)| s.shared())
            .collect::<Option<Vec<_>>>()
        else {
            return Err(Box::new(self));
        };
        let mut handles = handles.into_iter();
        Ok(self.map_sources(|_| handles.next().expect("one handle per source")))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SharedVfs {
    /// Recreate the local handles on the receiving thread.
    pub fn into_local(self) -> Vfs {
        self.map_sources(|s| Rc::new(s) as Rc<dyn ByteSource>)
    }
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new(MixKeys::default(), MountOptions::default())
    }
}

/// Bytes read first when looking for an archive's header; enough for most
/// plain headers, and [`MixIndexReader::parse`] asks for more when needed.
const FIRST_HEADER_READ: u64 = 4096;
/// Bytes read from each entry to decide whether it may be an archive.
const PROBE_LEN: u64 = 16;
/// Most bytes one read spans when neighbouring probes are read together.
// design: perf (#567)
const PROBE_WINDOW: u64 = 64 * 1024;
/// Largest gap between one probe's end and the next one's start for the
/// two to share a read: the bytes read but not used stay small next to
/// the read saved.
// design: perf (#567)
const PROBE_GAP: u64 = 16 * 1024;
/// Most bytes one coalesced small-prefix read spans across neighbouring entries.
const SMALL_PREFIX_WINDOW: u64 = 128 * 1024;
/// Most bytes one coalesced larger-prefix read spans across neighbouring entries.
const PREFIX_WINDOW: u64 = 256 * 1024;
/// Largest file eligible for speculative reads between adjacent adaptive probes.
const ADAPTIVE_FILE_LIMIT: u64 = 16 * 1024;
/// Most bytes one coalesced full-asset batch read spans across neighbouring entries.
const BATCH_WINDOW: u64 = 1024 * 1024;
/// Largest gap bridged between two full-asset reads in the same source.
const BATCH_GAP: u64 = 32 * 1024;
/// Minimum slack in bytes allowed before enforcing the aggregate waste ratio.
const WASTE_SLACK: u64 = 4096;

/// Bounds governing how neighbouring reads are coalesced into one window.
#[derive(Clone, Copy, Debug)]
struct CoalescePolicy {
    window: u64,
    max_gap: u64,
    /// Before bridging an ordinary gap, limit total gap bytes in the proposed
    /// window to `covered.max(WASTE_SLACK)`. Adjacent adaptive probes can
    /// bypass this check, but their gaps still count toward later checks.
    bound_waste_to_covered: bool,
}

impl CoalescePolicy {
    const PROBE: Self = Self {
        window: PROBE_WINDOW,
        max_gap: PROBE_GAP,
        bound_waste_to_covered: false,
    };

    const BATCH: Self = Self {
        window: BATCH_WINDOW,
        max_gap: BATCH_GAP,
        bound_waste_to_covered: true,
    };

    // Ranges commonly fill holes left by earlier prefix reads. Bridging
    // their gaps would transfer the same bytes twice.
    const RANGES: Self = Self {
        window: BATCH_WINDOW,
        max_gap: 0,
        bound_waste_to_covered: false,
    };

    fn archive_prefix(max: u64, web: bool) -> Self {
        // Map discovery probes 16 bytes per entry. On the web each File
        // slice costs a promise, so allow up to 4 KiB per probe including
        // the gap. Keep the 128 KiB window and the usual policy for the
        // second sniff, resolved assets and native reads.
        let mut policy = Self::prefix(max);
        if web && max == 16 {
            policy.max_gap = 4096 - max;
        }
        policy
    }

    fn prefix(max: u64) -> Self {
        if max == 0 {
            Self {
                window: SMALL_PREFIX_WINDOW,
                max_gap: 0,
                bound_waste_to_covered: false,
            }
        } else if max < 1024 {
            // A probe plus its gap costs at most the 1 KiB sniff that map
            // discovery used to request. Nearby small entries share a read
            // without pulling in the bodies of larger images.
            Self {
                window: SMALL_PREFIX_WINDOW,
                max_gap: 1024 - max,
                bound_waste_to_covered: false,
            }
        } else {
            // Larger prefixes normally bound both individual and total gaps.
            // See read_resolved_prefixes_adaptive for the adjacency exception.
            Self {
                window: PREFIX_WINDOW,
                max_gap: max.saturating_mul(2).min(8 * 1024),
                bound_waste_to_covered: true,
            }
        }
    }
}

/// The first bytes of an entry, as the nested scan reads them.
type Probe = ([u8; PROBE_LEN as usize], usize);

/// Requests a longer prefix when a shared read already contains more bytes.
type PrefixLength<'a> = dyn FnMut(usize, &[u8], u64) -> Option<u64> + 'a;

impl Vfs {
    /// An empty file system.
    pub fn new(keys: MixKeys, options: MountOptions) -> Self {
        Self {
            keys,
            options,
            sources: Vec::new(),
            archives: Vec::new(),
            names: Names::default(),
            loose: Vec::new(),
            top: std::collections::BTreeMap::new(),
            search: Vec::new(),
            case_clashes: Vec::new(),
            game: game::GameState::default(),
        }
    }

    /// Known names.
    pub fn names(&self) -> &Names {
        &self.names
    }

    /// Adds a known name; renames a nested archive that has this ID.
    pub fn learn_name(&mut self, name: &str) -> u32 {
        let id = self.names.insert(name);
        let known = self.names.get(id).map(str::to_owned);
        if let Some(known) = known {
            for i in 0..self.archives.len() {
                if self.archives[i].parent.is_some_and(|(_, e)| e == id) {
                    self.archives[i].name.clone_from(&known);
                }
            }
            self.refresh_paths();
        }
        id
    }

    /// Whether any mounted archive holds this ID.
    pub fn contains_id(&self, id: u32) -> bool {
        self.archives.iter().any(|a| a.index.find(id).is_some())
    }

    /// All mounted archives in mount order.
    pub fn archives(&self) -> &[Archive] {
        &self.archives
    }

    /// One archive.
    pub fn archive(&self, id: ArchiveId) -> Option<&Archive> {
        self.archives.get(id.0 as usize)
    }

    /// The game's search order (S-0005 Table 1), rank 1 first. Empty until
    /// [`Vfs::mount_startup`] runs.
    pub fn search_order(&self) -> &[SearchRank] {
        &self.search
    }

    /// Pairs of top-level file names that differ only in letter case
    /// (S-0005 Edge cases: an import error; the second name is ignored).
    pub fn case_clashes(&self) -> &[(String, String)] {
        &self.case_clashes
    }

    /// Loose files of the picked folder (not mounted as archives).
    pub fn loose_files(&self) -> &[LooseFile] {
        &self.loose
    }

    /// A picked file, for reads that must not borrow the file system (an
    /// async task reading a [`Location`]).
    pub fn source(&self, id: SourceId) -> Option<Rc<dyn ByteSource>> {
        self.sources.get(id.0 as usize).map(|(_, s)| s.clone())
    }

    /// Name of a picked file.
    pub fn source_name(&self, id: SourceId) -> Option<&str> {
        self.sources.get(id.0 as usize).map(|(n, _)| n.as_str())
    }

    /// Finds an archive member by name in the game's search order (S-0005
    /// claims 6 to 8); loose files are not considered (see
    /// [`Vfs::resolve`]).
    pub fn find(&self, name: &str) -> Option<FileRef> {
        if name.len() > game::LONGEST_NAME {
            return None;
        }
        self.find_id(id_hash(name))
    }

    /// Finds an archive member by ID in the game's search order.
    pub fn find_id(&self, id: u32) -> Option<FileRef> {
        self.search.iter().find_map(|rank| {
            let entry = game::index_search(
                &self.archives[rank.archive.0 as usize].index,
                id,
                &self.game.options.quirks,
            )?;
            Some(FileRef {
                archive: rank.archive,
                entry,
            })
        })
    }

    /// Every mounted archive that lists `id`: first the archives of the
    /// search order in rank order, then the others in mount order. The
    /// first one of the search order is the copy the game uses.
    pub fn find_all(&self, id: u32) -> Vec<FileRef> {
        let ranked = self.search.iter().map(|r| r.archive);
        let rest = (0..self.archives.len())
            .map(|i| ArchiveId(i as u32))
            .filter(|a| !self.search.iter().any(|r| r.archive == *a));
        ranked
            .chain(rest)
            .filter_map(|a| {
                let entry = *self.archive(a)?.index.find(id)?;
                Some(FileRef { archive: a, entry })
            })
            .collect()
    }

    /// Where a file's bytes are. Fails if the entry lies outside its
    /// archive's body (reported here, at read time, not at mount).
    pub fn locate(&self, file: &FileRef) -> Result<Location, MountError> {
        let archive = self
            .archive(file.archive)
            .ok_or(MountError::Limit("unknown archive"))?;
        let range = archive.index.range(&file.entry)?;
        if range.end > archive.location.len {
            return Err(MountError::Format(glasnost_fmt::Error::Invalid(
                "entry extends past its archive",
            )));
        }
        Ok(Location {
            source: archive.location.source,
            offset: archive.location.offset + range.start,
            len: range.end - range.start,
        })
    }

    /// Where a resolved file's bytes lie. Fails if an archive entry lies
    /// outside its archive's body.
    pub fn locate_resolved(&self, r: &Resolved) -> Result<Location, MountError> {
        match r {
            Resolved::Member(f) => self.locate(f),
            Resolved::Loose { source, len, .. } => Ok(Location {
                source: *source,
                offset: 0,
                len: *len,
            }),
        }
    }

    /// Where a sub-range of a resolved file lies, clamped to the file's length.
    fn locate_resolved_range(&self, r: &ResolvedRange) -> Result<Location, MountError> {
        let loc = self.locate_resolved(&r.file)?;
        let rel = r.offset.min(loc.len);
        let offset = loc
            .offset
            .checked_add(rel)
            .ok_or(MountError::Limit("read offset overflow"))?;
        let len = (loc.len - rel).min(r.len);
        Ok(Location {
            source: loc.source,
            offset,
            len,
        })
    }

    /// Reads a whole file.
    pub async fn read(&self, file: &FileRef) -> Result<Vec<u8>, MountError> {
        let loc = self.locate(file)?;
        self.read_location(loc, loc.len).await
    }

    /// Reads up to `max` bytes from the start of a file.
    pub async fn read_prefix(&self, file: &FileRef, max: u64) -> Result<Vec<u8>, MountError> {
        let loc = self.locate(file)?;
        self.read_location(loc, loc.len.min(max)).await
    }

    /// Reads up to `max` bytes from the start of a resolved file.
    pub async fn read_resolved_prefix(
        &self,
        r: &Resolved,
        max: u64,
    ) -> Result<Vec<u8>, MountError> {
        let loc = self.locate_resolved(r)?;
        self.read_location(loc, loc.len.min(max)).await
    }

    /// Reads up to `max` bytes from the start of each file in `files`,
    /// coalescing neighbouring reads that share a source into bounded
    /// windows and returning results in exact input order. If a shared
    /// window fails, its entries fall back to individual reads so errors
    /// match calling [`Vfs::read_prefix`] on each entry alone.
    /// On wasm32, 16-byte map probes can share a read across gaps up to
    /// 4,080 bytes. Other short prefixes retain the 1 KiB spacing limit.
    pub async fn read_prefixes(
        &self,
        files: &[FileRef],
        max: u64,
    ) -> Vec<Result<Vec<u8>, MountError>> {
        let locs = files.iter().map(|f| self.locate(f)).collect();
        let policy = CoalescePolicy::archive_prefix(max, cfg!(target_arch = "wasm32"));
        self.read_coalesced(locs, Some(max), policy, |b| b.into_owned())
            .await
    }

    /// Reads every file in `files`, coalescing neighbouring reads that share
    /// a source into bounded windows and returning results in exact input
    /// order with per-entry fallback if a shared window fails.
    pub async fn read_batch(&self, files: &[FileRef]) -> Vec<Result<Vec<u8>, MountError>> {
        let locs = files.iter().map(|f| self.locate(f)).collect();
        self.read_coalesced(locs, None, CoalescePolicy::BATCH, |b| b.into_owned())
            .await
    }

    /// Reads up to `max` bytes from the start of each resolved item in
    /// `items`, coalescing neighbouring reads that share a source into
    /// bounded windows and returning results in exact input order with
    /// per-entry fallback if a shared window fails.
    pub async fn read_resolved_prefixes(
        &self,
        items: &[Resolved],
        max: u64,
    ) -> Vec<Result<Vec<u8>, MountError>> {
        let locs = items.iter().map(|r| self.locate_resolved(r)).collect();
        self.read_coalesced(locs, Some(max), CoalescePolicy::prefix(max), |b| {
            b.into_owned()
        })
        .await
    }

    /// Reads at least `initial` bytes (clamped to each file's length) from
    /// each item in `items` using coalesced windows. When a shared window
    /// already holds more of an item than `initial`, `needed_len(index,
    /// initial_bytes, file_len)` may request a longer prefix (clamped to
    /// `file_len`), returning as many bytes as are already present in that
    /// window without issuing a second read.
    ///
    /// To avoid separate reads for long frame tables, a probe of at least
    /// 1 KiB can bridge to the next file when the two files are adjacent
    /// and each is at most 16 KiB. This bypasses both gap limits within the
    /// 256 KiB window. For short tables this can transfer up to 15 KiB of
    /// unused pixels per gap even if the callback needs only the probe.
    pub async fn read_resolved_prefixes_adaptive(
        &self,
        items: &[Resolved],
        initial: u64,
        mut needed_len: impl FnMut(usize, &[u8], u64) -> Option<u64>,
    ) -> Vec<Result<Vec<u8>, MountError>> {
        let locs = items.iter().map(|r| self.locate_resolved(r)).collect();
        self.read_coalesced_inner(
            locs,
            Some(initial),
            CoalescePolicy::prefix(initial),
            |b| b.into_owned(),
            Some(&mut needed_len),
        )
        .await
    }

    /// Reads every resolved item in `items`, coalescing neighbouring reads
    /// that share a source into bounded windows and returning results in
    /// exact input order with per-entry fallback if a shared window fails.
    pub async fn read_resolved_batch(
        &self,
        items: &[Resolved],
    ) -> Vec<Result<Vec<u8>, MountError>> {
        let locs = items.iter().map(|r| self.locate_resolved(r)).collect();
        self.read_coalesced(locs, None, CoalescePolicy::BATCH, |b| b.into_owned())
            .await
    }

    /// Reads files in bounded groups, passing each result and its caller's
    /// key to `visit` in input order. Unlike [`Self::read_resolved_batch`],
    /// this bounds the total buffered output as well as each source read.
    /// A file larger than the group budget is always read on its own.
    pub async fn visit_resolved<K>(
        &self,
        items: impl IntoIterator<Item = (K, Resolved)>,
        mut visit: impl FnMut(K, Result<Vec<u8>, MountError>),
    ) {
        // Count overlapping entries independently, since each returns owned
        // bytes. Also cap the metadata for batches of tiny or empty files.
        const MAX_BYTES: u64 = 4 * 1024 * 1024;
        const MAX_FILES: usize = 512;
        let mut items = items.into_iter().peekable();
        let mut keys = Vec::new();
        let mut files = Vec::new();
        while items.peek().is_some() {
            let mut remaining = MAX_BYTES;
            while files.len() < MAX_FILES
                && let Some((key, file)) =
                    items.next_if(|(_, f)| files.is_empty() || f.len() <= remaining)
            {
                remaining = remaining.saturating_sub(file.len());
                keys.push(key);
                files.push(file);
                if remaining == 0 {
                    break;
                }
            }
            let results = self.read_resolved_batch(&files).await;
            for (key, result) in keys.drain(..).zip(results) {
                visit(key, result);
            }
            files.clear();
        }
    }

    /// Reads arbitrary byte sub-ranges of resolved files, coalescing
    /// contiguous or overlapping ranges in a source into bounded windows and
    /// returning results in exact input order with per-entry fallback if a
    /// shared window fails.
    pub async fn read_resolved_ranges(
        &self,
        ranges: &[ResolvedRange],
    ) -> Vec<Result<Vec<u8>, MountError>> {
        let locs = ranges
            .iter()
            .map(|r| self.locate_resolved_range(r))
            .collect();
        self.read_coalesced(locs, None, CoalescePolicy::RANGES, |b| b.into_owned())
            .await
    }

    pub(crate) async fn read_location(
        &self,
        loc: Location,
        len: u64,
    ) -> Result<Vec<u8>, MountError> {
        let (_, source) = self
            .sources
            .get(loc.source.0 as usize)
            .ok_or(MountError::Limit("unknown source"))?;
        // Reject lengths above `isize::MAX` before calling the source so
        // 32-bit wasm32 builds never attempt an impossible `Vec<u8>` allocation.
        let len = usize::try_from(len)
            .ok()
            .filter(|&n| n <= isize::MAX as usize)
            .ok_or(MountError::Limit("read too large"))?;
        Ok(source.read_at(loc.offset, len).await?)
    }

    /// Mounts the top-level archives of a picked folder (files directly in
    /// it whose extension is in [`MountOptions::archive_extensions`]), in
    /// case-insensitive name order, and their nested archives, for browsing.
    /// Every other file is recorded as loose and read only when the mod
    /// layer allows it. The game's search order is built afterwards by
    /// [`Vfs::mount_startup`].
    pub async fn mount_install(&mut self, files: Vec<PickedFile>) -> MountReport {
        let mut report = MountReport::default();
        let mut top: Vec<PickedFile> = Vec::new();
        for f in files {
            let is_top = !f.path.contains('/');
            let ext = f
                .path
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            if is_top && self.options.archive_extensions.contains(&ext) {
                top.push(f);
            } else {
                let source = self.push_source(&f.path, f.source.clone());
                if is_top {
                    self.note_top(&f.path, source, f.source.len(), None, &mut report);
                }
                self.loose.push(LooseFile {
                    name: f.path.clone(),
                    len: f.source.len(),
                    source,
                });
            }
        }
        top.sort_by_key(|f| f.path.to_ascii_lowercase());
        for f in top {
            let len = f.source.len();
            match self.mount_top(&f.path, f.source.clone()).await {
                Ok((id, nested)) => {
                    let source = self.archives[id.0 as usize].location.source;
                    self.note_top(&f.path, source, len, Some(id), &mut report);
                    report.top_level.push(id);
                    report.nested.extend(nested.mounted);
                    report.nested_rejected += nested.rejected;
                }
                Err(e) => {
                    let source = self.push_source(&f.path, f.source);
                    self.note_top(&f.path, source, len, None, &mut report);
                    report.failed.push((f.path, e));
                }
            }
        }
        report
    }

    fn push_source(&mut self, name: &str, source: Rc<dyn ByteSource>) -> SourceId {
        let id = SourceId(u32::try_from(self.sources.len()).unwrap_or(u32::MAX));
        self.sources.push((name.to_owned(), source));
        id
    }

    /// Records a top-level file for the loose-file test (S-0005 claims 1
    /// and 2), and a clash when two names differ only in letter case.
    fn note_top(
        &mut self,
        name: &str,
        source: SourceId,
        len: u64,
        archive: Option<ArchiveId>,
        report: &mut MountReport,
    ) {
        let key = name.to_ascii_uppercase().into_bytes();
        let file = game::TopFile {
            name: name.to_owned(),
            source,
            len,
            archive,
        };
        if let Some(previous) = self.top.get(&key) {
            // spec: S-0005 Edge cases (loose names that differ only in letter case: an error)
            let pair = (previous.name.clone(), name.to_owned());
            report.case_clashes.push(pair.clone());
            self.case_clashes.push(pair);
            return;
        }
        self.top.insert(key, file);
    }

    /// Mounts one top-level archive and (if enabled) its nested archives.
    pub async fn mount_top(
        &mut self,
        name: &str,
        source: Rc<dyn ByteSource>,
    ) -> Result<(ArchiveId, NestedReport), MountError> {
        if self.archives.len() >= self.options.max_archives {
            return Err(MountError::Limit("too many archives"));
        }
        let len = source.len();
        let index = read_index(source.as_ref(), 0, len, &self.keys).await?;
        index.check_consistent(len)?;
        let source_id = self.push_source(name, source);
        let id = self.push_archive(Archive {
            name: name.to_owned(),
            path: name.to_owned(),
            parent: None,
            depth: 0,
            location: Location {
                source: source_id,
                offset: 0,
                len,
            },
            index,
        });
        let nested = if self.options.scan_nested && !name.eq_ignore_ascii_case(HD_ARCHIVE) {
            self.scan_nested(id).await
        } else {
            NestedReport::default()
        };
        Ok((id, nested))
    }

    fn push_archive(&mut self, archive: Archive) -> ArchiveId {
        let id = ArchiveId(u32::try_from(self.archives.len()).unwrap_or(u32::MAX));
        self.archives.push(archive);
        id
    }

    /// Depth-first search for archives nested in `root`.
    async fn scan_nested(&mut self, root: ArchiveId) -> NestedReport {
        let mut report = NestedReport::default();
        let mut stack = vec![root];
        while let Some(parent) = stack.pop() {
            let Some(archive) = self.archive(parent) else {
                continue;
            };
            if archive.depth >= self.options.max_depth {
                continue;
            }
            let (depth, parent_path, source) = (
                archive.depth + 1,
                archive.path.clone(),
                archive.location.source,
            );
            let entries = archive.index.entries.clone();
            let locs: Vec<Option<Location>> = entries
                .iter()
                .map(|&entry| {
                    self.locate(&FileRef {
                        archive: parent,
                        entry,
                    })
                    .ok()
                })
                .collect();
            let probes = self.read_probes(&locs).await;
            let mut children = Vec::new();
            for (i, entry) in entries.into_iter().enumerate() {
                if self.archives.len() + children.len() >= self.options.max_archives {
                    break;
                }
                let Some(loc) = locs[i] else {
                    continue;
                };
                let Some((probe, n)) = &probes[i] else {
                    continue;
                };
                if !may_be_mix(&probe[..*n], loc.len) {
                    continue;
                }
                let Some((_, src)) = self.sources.get(source.0 as usize) else {
                    continue;
                };
                let src = src.clone();
                let parsed = read_index(src.as_ref(), loc.offset, loc.len, &self.keys)
                    .await
                    .and_then(|ix| {
                        ix.check_consistent(loc.len)?;
                        Ok(ix)
                    });
                match parsed {
                    Ok(index) => {
                        let name = self
                            .names
                            .get(entry.id)
                            .map_or_else(|| format!("{:08X}", entry.id), str::to_owned);
                        children.push(Archive {
                            path: format!("{parent_path}/{name}"),
                            name,
                            parent: Some((parent, entry.id)),
                            depth,
                            location: loc,
                            index,
                        });
                    }
                    Err(_) => report.rejected += 1,
                }
            }
            // Push in reverse so the stack visits children in file order.
            let mut ids: Vec<ArchiveId> =
                children.into_iter().map(|c| self.push_archive(c)).collect();
            report.mounted.extend(&ids);
            ids.reverse();
            stack.extend(ids);
        }
        report
    }

    /// The first [`PROBE_LEN`] bytes (fewer for a shorter entry) of each
    /// located entry of one archive, `None` where the entry has no location
    /// or its read fails. Entries close together in the archive are read
    /// with one read of their span (#567): each such read replaced one read
    /// per entry, a promise each on the web. If a shared read fails, its
    /// entries are read one by one, as before, so every answer is the one
    /// a read of that entry alone gives.
    async fn read_probes(&self, locs: &[Option<Location>]) -> Vec<Option<Probe>> {
        let inputs: Vec<Result<Location, MountError>> = locs
            .iter()
            .map(|l| l.ok_or(MountError::Limit("unlocated")))
            .collect();
        self.read_coalesced(inputs, Some(PROBE_LEN), CoalescePolicy::PROBE, |bytes| {
            if bytes.len() > PROBE_LEN as usize {
                return None;
            }
            let mut probe = [0u8; PROBE_LEN as usize];
            probe[..bytes.len()].copy_from_slice(&bytes);
            Some((probe, bytes.len()))
        })
        .await
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let want = locs[i]?.len.min(PROBE_LEN) as usize;
            r.ok().flatten().filter(|&(_, n)| n == want)
        })
        .collect()
    }

    async fn read_coalesced<T>(
        &self,
        locs: Vec<Result<Location, MountError>>,
        max: Option<u64>,
        policy: CoalescePolicy,
        take: impl FnMut(std::borrow::Cow<'_, [u8]>) -> T,
    ) -> Vec<Result<T, MountError>> {
        self.read_coalesced_inner(locs, max, policy, take, None)
            .await
    }

    /// Coalesces neighbouring reads that share a [`SourceId`] into bounded
    /// windows, returning one result per input location in the exact input
    /// order. If a shared window fails, every entry in that window falls
    /// back to an individual read so errors stay isolated per entry.
    async fn read_coalesced_inner<T>(
        &self,
        locs: Vec<Result<Location, MountError>>,
        max: Option<u64>,
        policy: CoalescePolicy,
        mut take: impl FnMut(std::borrow::Cow<'_, [u8]>) -> T,
        mut adaptive: Option<&mut PrefixLength<'_>>,
    ) -> Vec<Result<T, MountError>> {
        let mut out: Vec<Option<Result<T, MountError>>> = (0..locs.len()).map(|_| None).collect();
        let mut order: Vec<(Location, u64, usize)> = Vec::with_capacity(locs.len());
        for (i, loc) in locs.into_iter().enumerate() {
            match loc {
                Ok(l) => {
                    let want = max.map_or(l.len, |m| l.len.min(m));
                    order.push((l, want, i));
                }
                Err(e) => out[i] = Some(Err(e)),
            }
        }
        order.sort_unstable_by_key(|&(l, _, i)| (l.source, l.offset, i));
        let mut k = 0;
        while k < order.len() {
            let (first, first_want, _) = order[k];
            let start = first.offset;
            let mut end = start.checked_add(first_want);
            let mut covered = first_want;
            let mut j = k + 1;
            if let Some(mut span_end) = end {
                while let Some(&(l, want, _)) = order.get(j) {
                    if l.source != first.source {
                        break;
                    }
                    let Some(item_end) = l.offset.checked_add(want) else {
                        break;
                    };
                    let next_end = item_end.max(span_end);
                    let next_span = next_end - start;
                    if next_span > policy.window {
                        break;
                    }
                    let added_covered = item_end.saturating_sub(span_end.max(l.offset));
                    let next_covered = covered + added_covered;
                    // Only a new gap can add waste. Rechecking speculative
                    // bytes here for an alias or contiguous range would split
                    // the window and could force a second read of those bytes.
                    if l.offset > span_end {
                        let (prev, prev_want, _) = order[j - 1];
                        let dense = adaptive.is_some()
                            && prev_want >= 1024
                            && prev.len <= ADAPTIVE_FILE_LIMIT
                            && l.len <= ADAPTIVE_FILE_LIMIT
                            && prev.offset.checked_add(prev.len) == Some(l.offset);
                        let excess_waste = policy.bound_waste_to_covered
                            && next_span - next_covered > next_covered.max(WASTE_SLACK);
                        if !dense && (l.offset - span_end > policy.max_gap || excess_waste) {
                            break;
                        }
                    }
                    span_end = next_end;
                    covered = next_covered;
                    j += 1;
                }
                end = Some(span_end);
            }
            let has_bytes = order[k..j].iter().any(|&(_, w, _)| w > 0);
            let shared = if j - k > 1
                && let Some(span_end) = end
                && (span_end == start || has_bytes)
            {
                let span = Location {
                    source: first.source,
                    offset: start,
                    len: span_end - start,
                };
                self.read_location(span, span.len)
                    .await
                    .ok()
                    .filter(|w| w.len() as u64 == span.len)
            } else {
                None
            };
            for &(l, want, i) in &order[k..j] {
                let result = if let Some(window) = &shared {
                    // The checked window covers every requested interval.
                    // Only shared windows get here, so all relative offsets
                    // fit usize even on wasm32.
                    let available = &window[(l.offset - start) as usize..];
                    let requested = adaptive
                        .as_deref_mut()
                        .and_then(|ask| ask(i, &available[..want as usize], l.len))
                        .unwrap_or(want)
                        .clamp(want, l.len);
                    let count = requested.min(available.len() as u64) as usize;
                    Ok(take(std::borrow::Cow::Borrowed(&available[..count])))
                } else {
                    self.read_location(l, want)
                        .await
                        .map(|b| take(std::borrow::Cow::Owned(b)))
                };
                out[i] = Some(result);
            }
            k = j;
        }
        out.into_iter()
            .map(|r| r.expect("every input slot filled"))
            .collect()
    }

    fn refresh_paths(&mut self) {
        for i in 0..self.archives.len() {
            let path = match self.archives[i].parent {
                Some((p, _)) => format!(
                    "{}/{}",
                    self.archives
                        .get(p.0 as usize)
                        .map_or("?", |a| a.path.as_str()),
                    self.archives[i].name
                ),
                None => self.archives[i].name.clone(),
            };
            self.archives[i].path = path;
        }
    }
}

/// Nested archives found under one top-level archive.
#[derive(Debug, Default)]
pub struct NestedReport {
    /// Archives mounted.
    pub mounted: Vec<ArchiveId>,
    /// Candidates rejected as inconsistent.
    pub rejected: usize,
}

/// Reads an archive index at `base` in `source`, fetching more of the
/// header as [`MixIndexReader::parse`] asks for it.
pub async fn read_index(
    source: &dyn ByteSource,
    base: u64,
    len: u64,
    keys: &MixKeys,
) -> Result<MixIndex, MountError> {
    let mut reader = MixIndexReader::new(keys);
    let mut want = len.min(FIRST_HEADER_READ);
    // Each round at least grows the read; the header is bounded, so a few
    // rounds always suffice.
    for _ in 0..8 {
        let n = usize::try_from(want).map_err(|_| MountError::Limit("header too large"))?;
        let prefix = source.read_at(base, n).await?;
        match reader.parse(&prefix) {
            Ok(index) => return Ok(index),
            Err(glasnost_fmt::Error::Truncated { needed }) if needed > want && needed <= len => {
                want = needed;
            }
            Err(e @ glasnost_fmt::Error::Truncated { .. }) => {
                return Err(MountError::Format(if want >= len {
                    glasnost_fmt::Error::Invalid("MIX header longer than the archive")
                } else {
                    e
                }));
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(MountError::Limit("header read did not converge"))
}

#[cfg(test)]
mod tests;
