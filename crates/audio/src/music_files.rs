//! The music's files in a mounted install (S-0703 claim 8, S-0005): the
//! music database, the settings file's music keys, and each
//! track entry's file, found once when the install is read and read
//! through the picked file when a pick starts the track.

use std::collections::BTreeSet;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use glasnost_ini::Document;
use glasnost_vfs::Vfs;
use glasnost_vfs::game::Resolved;
use glasnost_vfs::source::ByteSource;

use crate::music::{Load, MusicDatabase, MusicSettings, TrackSource, playable};

#[cfg(not(target_arch = "wasm32"))]
mod stream;
#[cfg(not(target_arch = "wasm32"))]
pub use stream::TrackStream;

/// Size of the header probe and the native playback window.
const HEAD_LEN: u64 = 64 * 1024; // nocite: our own read size (fits any IMA block)

/// The music database's file name.
pub const MUSIC_DATABASE: &str = "thememd.ini"; // spec: S-0005 Import mapping (thememd.ini, the music database)
/// The settings file's name.
pub const SETTINGS_FILE: &str = "ra2md.ini"; // spec: S-0005 Import mapping (ra2md.ini, the settings file, loose only)

/// Where a track's bytes are: a picked file and a byte range in it.
#[derive(Clone)]
pub struct TrackLocation {
    /// The file name looked for (claim 1a).
    pub name: String,
    /// The picked file holding the bytes.
    pub source: Rc<dyn ByteSource>,
    /// Offset within it.
    pub offset: u64,
    /// Length.
    pub len: u64,
}

impl TrackLocation {
    /// Probe a long header by range on native files too. Asynchronous
    /// sources keep the original whole-file fallback for long headers.
    async fn plays(&self, len: usize) -> bool {
        let head = self.len.min(HEAD_LEN) as usize;
        if self
            .source
            .read_at(self.offset, head)
            .await
            .is_ok_and(|b| playable(&b, len).is_some())
        {
            return true;
        }
        if head == len {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = self.source.native_file() {
            return stream::open(file, self.offset, len).is_ok();
        }
        self.source
            .read_at(self.offset, len)
            .await
            .is_ok_and(|b| playable(&b, len).is_some())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native_stream(
    source: &dyn ByteSource,
    offset: u64,
    len: usize,
) -> Option<Result<Load, stream::Failure>> {
    if len <= HEAD_LEN as usize {
        return None;
    }
    Some(stream::open(source.native_file()?, offset, len))
}

/// Run on the loading screen's music worker. Deliver the first batch,
/// then handle refills here while the loading voice is alive.
#[cfg(not(target_arch = "wasm32"))]
pub async fn serve_loading_track(
    source: &dyn ByteSource,
    offset: u64,
    len: usize,
    deliver: impl FnOnce(Load),
) {
    if let Some(result) = native_stream(source, offset, len) {
        return match result {
            Ok(Load::Stream(info, stream)) => stream.serve(info, deliver),
            _ => deliver(Load::Failed),
        };
    }
    let load = source
        .read_at(offset, len)
        .await
        .map_or(Load::Failed, |b| Load::Ready(Arc::new(b)));
    deliver(load);
}

type Read = Pin<Box<dyn Future<Output = io::Result<Vec<u8>>>>>;

/// The track files of an install, by entry: a [`TrackSource`] over the
/// mounted install. Natively a read finishes at once; in the browser it
/// finishes a few frames later ([`Load::Pending`]).
#[derive(Default)]
pub struct VfsTracks {
    files: Rc<[Option<TrackLocation>]>,
    pending: Option<Read>,
    /// Entries whose file was read at once and does not parse as a playable
    /// sound, for this player.
    unplayable: BTreeSet<usize>,
}

impl Clone for VfsTracks {
    /// The same files, with no read under way and nothing remembered.
    fn clone(&self) -> Self {
        Self {
            files: self.files.clone(),
            pending: None,
            unplayable: BTreeSet::new(),
        }
    }
}

impl VfsTracks {
    /// Finds each entry's file in `vfs` (claim 8: presence is decided
    /// here, once, and does not change afterwards).
    pub fn find(vfs: &Vfs, db: &MusicDatabase) -> Self {
        let files = db
            .entries
            .iter()
            .map(|t| {
                // spec: S-0703 claim 1a and claim 8 (the file is looked for among the mounted archives and loose files, through the game's search order, S-0005)
                let name = t.file.as_deref()?;
                let r = vfs.resolve(name)?;
                let (source, offset, len) = match r {
                    Resolved::Loose { source, len, .. } => (source, 0, len),
                    Resolved::Member(f) => {
                        let loc = vfs.locate(&f).ok()?;
                        (loc.source, loc.offset, loc.len)
                    }
                };
                Some(TrackLocation {
                    name: name.to_owned(),
                    source: vfs.source(source)?,
                    offset,
                    len,
                })
            })
            .collect();
        Self {
            files,
            pending: None,
            unplayable: BTreeSet::new(),
        }
    }

    /// Where entry `k`'s file is, when present.
    pub fn location(&self, k: usize) -> Option<TrackLocation> {
        self.files.get(k).cloned().flatten()
    }

    /// Which entries have their file present (claim 8).
    pub fn present(&self) -> Vec<bool> {
        self.files.iter().map(Option::is_some).collect()
    }

    /// The importer warnings for present files that do not parse as a
    /// playable sound (S-0703 claim 8a), naming the entry. Such a file
    /// still counts as present.
    pub async fn warnings(&self, db: &MusicDatabase) -> Vec<String> {
        let mut out = Vec::new();
        for (k, f) in self.files.iter().enumerate() {
            let Some(f) = f else {
                continue;
            };
            let Ok(len) = usize::try_from(f.len) else {
                continue;
            };
            if !f.plays(len).await {
                let id = db.entries.get(k).map_or("?", |t| t.id.as_str());
                // spec: S-0703 claim 8a (our engine: the importer warning for a found sound file that does not parse, naming the entry; the file still counts as present)
                out.push(format!(
                    "music track {id}: sound file {} does not parse as a playable sound; its starts fail",
                    f.name
                ));
            }
        }
        out
    }

    fn step(&mut self) -> Load {
        let Some(read) = self.pending.as_mut() else {
            return Load::Pending;
        };
        match read.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Pending => Load::Pending,
            Poll::Ready(r) => {
                self.pending = None;
                // spec: S-0703 claim 8 (a file that can no longer be read: the start fails)
                r.map_or(Load::Failed, |b| Load::Ready(Arc::new(b)))
            }
        }
    }
}

impl TrackSource for VfsTracks {
    fn open(&mut self, k: usize) -> Load {
        self.pending = None;
        let Some(f) = self.files.get(k).and_then(Option::as_ref) else {
            return Load::Failed;
        };
        let Ok(n) = usize::try_from(f.len) else {
            return Load::Failed;
        };
        // design: perf (#563) a file this player read at once and found not
        // to parse fails again at once, without being read again: the start
        // fails at the same pass, as claim 8a's failed start, and the picks
        // and draws are those of a read. A file that could not be read is
        // read again (claim 8: it may come back). The player of the next
        // game reads it again.
        if self.unplayable.contains(&k) {
            return Load::Failed;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(result) = native_stream(f.source.as_ref(), f.offset, n) {
            return match result {
                Ok(load) => load,
                // spec: S-0703 claims 8 and 8a (unreadable files may come
                // back, only a successful read can rule out a format).
                Err(stream::Failure::Read) => Load::Failed,
                Err(stream::Failure::Format) => {
                    self.unplayable.insert(k);
                    Load::Failed
                }
            };
        }
        let (source, offset) = (f.source.clone(), f.offset);
        self.pending = Some(Box::pin(async move { source.read_at(offset, n).await }));
        let load = self.step();
        if let Load::Ready(b) = &load
            && playable(b, b.len()).is_none()
        {
            self.unplayable.insert(k);
        }
        load
    }

    fn poll(&mut self) -> Load {
        self.step()
    }
}

/// The music of an install: its database, the shuffle and repeat
/// settings, and its track files.
#[derive(Clone)]
pub struct InstallMusic {
    /// The track list.
    pub db: MusicDatabase,
    /// The settings file's shuffle and repeat settings.
    pub settings: MusicSettings,
    /// The track files.
    pub files: VfsTracks,
    /// The importer warnings for present files that do not play (S-0703
    /// claim 8a).
    pub warnings: Vec<String>,
}

impl InstallMusic {
    /// Reads the music of a mounted install: `None` when the music
    /// database does not resolve.
    pub async fn read(vfs: &Vfs) -> Option<Self> {
        // spec: S-0005 claim 17 and Import mapping (the music database, resolved once through the game's search order)
        let r = vfs.resolve(MUSIC_DATABASE)?;
        let bytes = vfs.read_resolved(&r).await.ok()?;
        let db = MusicDatabase::from_ini(&Document::parse(
            &bytes,
            Default::default(),
            &mut Vec::new(),
        ));
        // spec: S-0005 claim 5 (the settings file is read only as a loose file; a missing one means defaults)
        let settings = match vfs.loose_only(SETTINGS_FILE) {
            Some(r) => vfs
                .read_resolved(&r)
                .await
                .ok()
                .map(|b| Document::parse(&b, Default::default(), &mut Vec::new())),
            None => None,
        };
        let settings = MusicSettings::from_ini(settings.as_ref());
        let files = VfsTracks::find(vfs, &db);
        let warnings = files.warnings(&db).await;
        Some(Self {
            db,
            settings,
            files,
            warnings,
        })
    }

    /// A player for one game, reading the picked files.
    pub fn player(&self) -> crate::music::Music {
        self.player_with(Box::new(self.files.clone()))
    }

    /// A player for one game, reading through `source` (the web's music
    /// share).
    pub fn player_with(&self, source: Box<dyn TrackSource>) -> crate::music::Music {
        crate::music::Music::new(self.db.clone(), self.files.present(), self.settings, source)
    }

    /// How many entries have their file present.
    pub fn present_count(&self) -> usize {
        self.files.present().iter().filter(|p| **p).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_fmt::pcm::Pcm;
    use glasnost_vfs::PickedFile;
    use glasnost_vfs::source::MemSource;

    fn picked(path: &str, bytes: Vec<u8>) -> PickedFile {
        PickedFile {
            path: path.into(),
            source: Rc::new(MemSource(bytes)),
        }
    }

    fn tone() -> Vec<u8> {
        Pcm::synthetic_tone(8000, 1, 400, 40, 8000, 1).to_wav()
    }

    // spec: S-0703 claims 8, 10 and 11 (a superseded pending read must
    // never start, including when the replacing file is missing).
    #[test]
    fn a_late_read_cannot_replace_the_new_pick() {
        struct Delayed;
        impl ByteSource for Delayed {
            fn len(&self) -> u64 {
                tone().len() as u64
            }

            fn read_at(&self, _: u64, _: usize) -> glasnost_vfs::source::ReadFuture<'_> {
                let mut first = true;
                Box::pin(std::future::poll_fn(move |cx| {
                    if std::mem::take(&mut first) {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    } else {
                        Poll::Ready(Ok(tone()))
                    }
                }))
            }
        }

        let mut vfs = Vfs::default();
        let mut opts = *vfs.game_options();
        opts.mod_layer = true;
        let db = b"[Themes]\n0=A\n1=B\n[A]\nSound=a\n[B]\nSound=b\n";
        pollster::block_on(vfs.mount_install(vec![
            picked("thememd.ini", db.to_vec()),
            PickedFile {
                path: "a.wav".into(),
                source: Rc::new(Delayed),
            },
            picked("b.wav", tone()),
        ]));
        pollster::block_on(vfs.mount_startup(opts));
        let mut files = pollster::block_on(InstallMusic::read(&vfs)).unwrap().files;
        assert!(matches!(files.open(0), Load::Pending));
        assert!(matches!(files.open(1), Load::Ready(_)));
        assert!(matches!(files.poll(), Load::Pending));
        assert!(matches!(files.open(0), Load::Pending));
        assert!(matches!(files.open(2), Load::Failed));
        assert!(matches!(files.poll(), Load::Pending));
        assert!(matches!(files.open(0), Load::Pending));
        assert!(matches!(files.poll(), Load::Ready(b) if *b == tone()));
        assert!(matches!(files.poll(), Load::Pending));
    }

    // spec: S-0703 claim 8 and S-0005 claim 5 (presence decided when the install is read; the settings file read as a loose file)
    #[test]
    fn install_music_finds_loose_files() {
        let db = b"[Themes]\n0=A\n1=B\n[A]\nSound=$ta\n[B]\nSound=tb\n".to_vec();
        let mut vfs = Vfs::new(Default::default(), glasnost_vfs::MountOptions::default());
        let mut opts = *vfs.game_options();
        opts.mod_layer = true;
        pollster::block_on(vfs.mount_install(vec![
            picked("thememd.ini", db),
            picked("TA.wav", tone()),
            picked("ra2md.ini", b"[Audio]\nIsScoreShuffle=yes\n".to_vec()),
        ]));
        pollster::block_on(vfs.mount_startup(opts));
        let m = pollster::block_on(InstallMusic::read(&vfs)).expect("database");
        assert_eq!(m.files.present(), [true, false]);
        assert!(m.settings.shuffle && !m.settings.repeat);
        let mut files = m.files.clone();
        assert!(matches!(files.open(0), Load::Ready(b) if *b == *tone()));
        assert!(matches!(files.open(1), Load::Failed));
        // With the mod layer off (PLAN.md 4.3) a loose music database is
        // not used, while the settings file is still read.
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![
            picked("thememd.ini", b"[Themes]\n0=A\n".to_vec()),
            picked("RA2MD.INI", b"[Audio]\n".to_vec()),
        ]));
        pollster::block_on(vfs.mount_startup(Default::default()));
        assert!(pollster::block_on(InstallMusic::read(&vfs)).is_none());
        assert!(vfs.loose_only(SETTINGS_FILE).is_some());
    }

    // spec: S-0703 claim 1a (MU1 part m's engine fixture: a name already ending in .wav or .WAV gets the extension again, matched ignoring case; the file with the extension once is not found)
    #[test]
    fn a_name_ending_in_the_extension_gets_it_again() {
        for (name, twice) in [
            ("tone4.wav", false),
            ("tone4.wav", true),
            ("tone4.WAV", true),
        ] {
            let db = format!("[Themes]\n0=T4\n[T4]\nSound={name}\n").into_bytes();
            let mut vfs = Vfs::new(Default::default(), glasnost_vfs::MountOptions::default());
            let mut opts = *vfs.game_options();
            opts.mod_layer = true;
            let mut files = vec![picked("thememd.ini", db), picked("tone4.wav", tone())];
            if twice {
                files.push(picked("tone4.wav.wav", tone()));
            }
            pollster::block_on(vfs.mount_install(files));
            pollster::block_on(vfs.mount_startup(opts));
            let m = pollster::block_on(InstallMusic::read(&vfs)).expect("database");
            assert_eq!(m.files.present(), [twice], "{name}, twice: {twice}");
        }
    }

    /// A source that counts its reads.
    struct Counted {
        inner: MemSource,
        reads: Rc<std::cell::Cell<usize>>,
    }

    impl ByteSource for Counted {
        fn len(&self) -> u64 {
            self.inner.len()
        }

        fn read_at(&self, offset: u64, len: usize) -> glasnost_vfs::source::ReadFuture<'_> {
            self.reads.set(self.reads.get() + 1);
            self.inner.read_at(offset, len)
        }
    }

    // spec: S-0703 claims 6, 7 and 8a (a present file that does not parse fails each start, as a missing one; the picks and draws go on as before)
    #[test]
    fn an_unplayable_file_is_read_once_a_game() {
        let db = b"[Themes]\n0=T0\n1=T1\n[T0]\nSound=t0\n[T1]\nSound=t1\n".to_vec();
        let bad = b"not a sound file, only a few words of text".to_vec();
        let reads = Rc::new(std::cell::Cell::new(0));
        let mut vfs = Vfs::new(Default::default(), glasnost_vfs::MountOptions::default());
        let mut opts = *vfs.game_options();
        opts.mod_layer = true;
        pollster::block_on(vfs.mount_install(vec![
            picked("thememd.ini", db),
            PickedFile {
                path: "t0.wav".into(),
                source: Rc::new(Counted {
                    inner: MemSource(bad.clone()),
                    reads: reads.clone(),
                }),
            },
            picked("t1.wav", tone()),
            picked("ra2md.ini", b"[Audio]\nIsScoreShuffle=yes\n".to_vec()),
        ]));
        pollster::block_on(vfs.mount_startup(opts));
        let install = pollster::block_on(InstallMusic::read(&vfs)).expect("database");
        // The same files, held in memory and read afresh at every start.
        let mut memory = crate::music::MemoryTracks::new();
        memory.insert(0, bad);
        memory.insert(1, tone());
        let play = |source: Box<dyn TrackSource>| {
            let mut m = install.player_with(source);
            m.start_game(&[], None, None);
            let mut rng = glasnost_sim::rng::Rng::new(5);
            let mut log = Vec::new();
            for p in 0..2000 {
                m.update(p * 40, &mut rng, true, 8000);
                log.push(m.take_log());
            }
            (log, rng.taken())
        };
        reads.set(0);
        let first = play(Box::new(install.files.clone()));
        assert_eq!(reads.get(), 1, "read once by this game's player");
        let second = play(Box::new(install.files.clone()));
        assert_eq!(reads.get(), 2, "and once by the next game's");
        let fresh = play(Box::new(memory));
        assert_eq!(first, fresh, "the same updates and draws");
        assert_eq!(second, fresh);
        let failed = |u: &crate::music::Update| *u == crate::music::Update::Failed(0);
        let fails = fresh.0.iter().flatten().filter(|u| failed(u)).count();
        assert!(fails > 10, "{fails} failed starts");
    }

    /// Two 20 MB track files mounted loose: T0 plays, T1 does not parse.
    fn big_tracks() -> InstallMusic {
        let db = b"[Themes]\n0=T0\n1=T1\n[T0]\nSound=t0\n[T1]\nSound=t1\n".to_vec();
        let good = Pcm {
            sample_rate: 22050,
            channels: 2,
            samples: vec![300; 10 << 20],
        }
        .to_wav();
        let bad = vec![b'x'; 20 << 20];
        let mut vfs = Vfs::new(Default::default(), glasnost_vfs::MountOptions::default());
        let mut opts = *vfs.game_options();
        opts.mod_layer = true;
        pollster::block_on(vfs.mount_install(vec![
            picked("thememd.ini", db),
            picked("t0.wav", good),
            picked("t1.wav", bad),
        ]));
        pollster::block_on(vfs.mount_startup(opts));
        pollster::block_on(InstallMusic::read(&vfs)).expect("database")
    }

    /// #562 and #563's bench: the time to open a 20 MB track that plays and
    /// one that does not parse, 30 times each, as one game's player does;
    /// run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_music_open() {
        let m = big_tracks();
        let mut files = m.files.clone();
        for (k, what) in [(0, "playable"), (1, "unplayable")] {
            let start = std::time::Instant::now();
            let mut ready = 0;
            for _ in 0..30 {
                ready += usize::from(matches!(files.open(k), Load::Ready(_)));
            }
            println!(
                "bench_music_open: {what} 20 MB track, {:.3} ms an open, ready {ready} of 30",
                start.elapsed().as_secs_f64() * 1000.0 / 30.0
            );
        }
    }

    // spec: S-0703 claim 8a and MU10 part a's engine fixture (the importer warning names the entry whose present file does not parse; the file still counts as present)
    #[test]
    fn a_present_file_that_does_not_parse_gives_a_warning() {
        let db = b"[Themes]\n0=T0\n1=T1\n2=T2\n[T0]\nSound=t0\n[T1]\nSound=t1\n[T2]\nSound=t2\n"
            .to_vec();
        let mut vfs = Vfs::new(Default::default(), glasnost_vfs::MountOptions::default());
        let mut opts = *vfs.game_options();
        opts.mod_layer = true;
        // A header and no sample data after it.
        let mut empty = tone();
        let data = empty
            .windows(4)
            .position(|w| w == b"data")
            .expect("data chunk");
        empty.truncate(data + 8);
        empty[data + 4..data + 8].copy_from_slice(&0u32.to_le_bytes());
        pollster::block_on(vfs.mount_install(vec![
            picked("thememd.ini", db),
            picked("t0.wav", tone()),
            picked("t1.wav", empty),
            picked(
                "t2.wav",
                b"not a sound file, only a few words of text".to_vec(),
            ),
        ]));
        pollster::block_on(vfs.mount_startup(opts));
        let m = pollster::block_on(InstallMusic::read(&vfs)).expect("database");
        assert_eq!(m.files.present(), [true, true, true]);
        assert_eq!(m.warnings.len(), 2, "{:?}", m.warnings);
        assert!(m.warnings[0].contains("T1"), "{:?}", m.warnings);
        assert!(m.warnings[1].contains("T2"), "{:?}", m.warnings);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "music_files/native_tests.rs"]
mod native_tests;
