//! Mount costs named by the file-system perf issues of batch PF1 (#579,
//! #567): reading a large encrypted archive's index, and the nested-archive
//! scan's per-entry probes. A measurement only, ignored by default; the
//! synthetic benches use data generated here, and the install bench runs
//! only when `GLASNOST_GAME_DIR` is set (local lane; it prints counts and
//! timings, nothing of the install). Run in a release build:
//!
//! ```sh
//! cargo test --release -p glasnost-vfs --test perf_pf1 -- --ignored --nocapture --test-threads=1
//! ```

// The clock and the printed figures belong to the bench.
#![allow(clippy::cast_precision_loss)]

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use glasnost_fmt::mix::{HeaderCipher, MixKeys, MixWriter, WriteLayout, id_hash};
use glasnost_fmt::mix_key::RsaKeyPair;
use glasnost_fmt::synth::SynthRng;
use glasnost_vfs::source::FileSource;
use glasnost_vfs::{ByteSource, MemSource, MountOptions, PickedFile, ReadFuture, Vfs, read_index};

/// Counts the reads a source answers.
struct Counting<S> {
    inner: S,
    reads: Rc<Cell<u64>>,
}

impl<S: ByteSource> ByteSource for Counting<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        self.reads.set(self.reads.get() + 1);
        self.inner.read_at(offset, len)
    }
}

fn synthetic_keys() -> MixKeys {
    MixKeys {
        rsa: RsaKeyPair::synthetic().public().clone(),
        cipher: HeaderCipher::BigEndianWords,
    }
}

fn encrypted() -> WriteLayout {
    WriteLayout::Encrypted {
        key: [9u8; 56],
        rsa: RsaKeyPair::synthetic(),
        cipher: HeaderCipher::BigEndianWords,
    }
}

/// `n` invented files of 0 to `max` bytes.
fn files(seed: u64, n: usize, max: u64, prefix: &str) -> Vec<(u32, Vec<u8>)> {
    let mut rng = SynthRng::new(seed);
    (0..n)
        .map(|i| {
            let mut data = vec![0u8; (rng.next_u64() % max) as usize];
            rng.fill(&mut data);
            (id_hash(&format!("{prefix}{i}.shp")), data)
        })
        .collect()
}

/// Best and median of `rounds` timed runs of `f`, in microseconds a call.
fn time(label: &str, rounds: usize, iters: usize, mut f: impl FnMut()) {
    let mut per_call: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / iters as f64
        })
        .collect();
    per_call.sort_by(f64::total_cmp);
    println!(
        "{label}: best {:.2} µs, median {:.2} µs a call ({rounds} rounds of {iters})",
        per_call[0],
        per_call[rounds / 2]
    );
}

/// #579: the index of a 3000-entry encrypted archive, as mounting reads it.
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_read_index_encrypted() {
    let bytes = MixWriter {
        layout: encrypted(),
        files: files(579, 3000, 64, "pf1-"),
    }
    .write();
    let keys = synthetic_keys();
    let reads = Rc::new(Cell::new(0));
    let source = Counting {
        inner: MemSource(bytes),
        reads: reads.clone(),
    };
    let len = source.len();
    let index = pollster::block_on(read_index(&source, 0, len, &keys)).unwrap();
    assert_eq!(index.entries.len(), 3000);
    println!("read_index: {} reads for one index", reads.get());
    time("read_index: 3000-entry encrypted archive", 15, 200, || {
        std::hint::black_box(pollster::block_on(read_index(&source, 0, len, &keys)).unwrap());
    });
}

/// #567: mounting an archive of 20000 small files and four nested
/// archives from a file on disk, with the nested scan.
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_scan_nested_file() {
    let mut all = files(567, 20_000, 4000, "pf1-");
    for k in 0..4u64 {
        let inner = MixWriter {
            layout: WriteLayout::Plain,
            files: files(100 + k, 200, 4000, "inner-"),
        }
        .write();
        all.insert(
            5000 * k as usize,
            (id_hash(&format!("inner{k}.mix")), inner),
        );
    }
    let bytes = MixWriter {
        layout: WriteLayout::Plain,
        files: all,
    }
    .write();
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("pf1-scan.mix");
    std::fs::write(&path, &bytes).unwrap();
    let reads = Rc::new(Cell::new(0));
    let mut mounted = 0;
    time("mount_top with nested scan, 20004 entries", 11, 1, || {
        let source = Counting {
            inner: FileSource::open(&path).unwrap(),
            reads: reads.clone(),
        };
        let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
        let (_, nested) = pollster::block_on(vfs.mount_top("top.mix", Rc::new(source))).unwrap();
        mounted = nested.mounted.len();
    });
    println!(
        "mount_top: {mounted} nested archives, {} reads a mount",
        reads.get() / 11
    );
    assert_eq!(mounted, 4);
    std::fs::remove_file(&path).unwrap();
}

/// #567 on the user's install (local lane only): reads and time of
/// `mount_install` with the default options.
#[test]
#[ignore = "local lane; needs GLASNOST_GAME_DIR"]
fn bench_mount_install() {
    let Some(dir) = std::env::var_os("GLASNOST_GAME_DIR") else {
        println!("GLASNOST_GAME_DIR not set; skipped");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let ext = MountOptions::default().archive_extensions;
    let mut names: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| ext.contains(&x.to_string_lossy().to_ascii_lowercase()))
        })
        .collect();
    names.sort();
    let reads = Rc::new(Cell::new(0));
    let mut per_run = Vec::new();
    let mut summary = (0, 0, 0, 0);
    for _ in 0..7 {
        reads.set(0);
        let picked: Vec<PickedFile> = names
            .iter()
            .map(|p| PickedFile {
                path: p.file_name().unwrap().to_string_lossy().into_owned(),
                source: Rc::new(Counting {
                    inner: FileSource::open(p).unwrap(),
                    reads: reads.clone(),
                }),
            })
            .collect();
        let mut vfs = Vfs::default();
        let t = Instant::now();
        let report = pollster::block_on(vfs.mount_install(picked));
        per_run.push(t.elapsed().as_secs_f64() * 1e3);
        let entries: usize = vfs.archives().iter().map(|a| a.index.entries.len()).sum();
        summary = (
            report.top_level.len(),
            report.nested.len(),
            entries,
            reads.get(),
        );
    }
    per_run.sort_by(f64::total_cmp);
    println!(
        "mount_install: {} top-level, {} nested archives, {} entries, {} reads; best {:.1} ms, median {:.1} ms (7 runs)",
        summary.0, summary.1, summary.2, summary.3, per_run[0], per_run[3]
    );
}
