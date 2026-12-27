use std::cell::{Cell, RefCell};

use glasnost_fmt::mix::{HeaderCipher, MixWriter, WriteLayout};
use glasnost_fmt::mix_key::RsaKeyPair;

use super::*;
use crate::theater::Theater;
use glasnost_fmt::mix::may_be_mix;

fn synthetic_keys() -> MixKeys {
    MixKeys {
        rsa: RsaKeyPair::synthetic().public().clone(),
        cipher: HeaderCipher::BigEndianWords,
    }
}

fn mix(layout: WriteLayout, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    MixWriter {
        layout,
        files: files.iter().map(|(n, d)| (id_hash(n), d.clone())).collect(),
    }
    .write()
}

fn encrypted() -> WriteLayout {
    WriteLayout::Encrypted {
        key: [9u8; 56],
        rsa: RsaKeyPair::synthetic(),
        cipher: HeaderCipher::BigEndianWords,
    }
}

/// Counts reads, to check that mounting stays lazy.
struct Counting {
    inner: MemSource,
    reads: RefCell<Vec<(u64, usize)>>,
}

impl ByteSource for Counting {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        self.reads.borrow_mut().push((offset, len));
        self.inner.read_at(offset, len)
    }
}

/// Counts reads, and refuses every read longer than a probe except those
/// of exactly `allowed` bytes (the first header read of an archive), so
/// shared probe reads fail and the scan must fall back to single probes.
struct ProbeReads {
    inner: MemSource,
    reads: Cell<u64>,
    refused: Cell<u64>,
    allowed: Option<usize>,
}

impl ByteSource for ProbeReads {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        self.reads.set(self.reads.get() + 1);
        if let Some(allowed) = self.allowed
            && len > PROBE_LEN as usize
            && len != allowed
        {
            self.refused.set(self.refused.get() + 1);
            return Box::pin(std::future::ready(Err(io::Error::other("refused"))));
        }
        self.inner.read_at(offset, len)
    }
}

fn picked(path: &str, bytes: Vec<u8>) -> PickedFile {
    PickedFile {
        path: path.into(),
        source: Rc::new(MemSource(bytes)),
    }
}

fn install() -> Vec<PickedFile> {
    let inner = mix(
        encrypted(),
        &[
            ("deep.dat", b"deep".to_vec()),
            ("shared.dat", b"inner".to_vec()),
        ],
    );
    let a = mix(
        WriteLayout::Plain,
        &[
            ("inner.mix", inner),
            ("shared.dat", b"from-a".to_vec()),
            ("only-a.dat", vec![1, 2, 3]),
        ],
    );
    let b = mix(WriteLayout::Classic, &[("shared.dat", b"from-b".to_vec())]);
    vec![
        picked("readme.txt", b"not an archive".to_vec()),
        picked("b.MIX", b),
        picked("a.mix", a),
        picked("sub/c.mix", vec![0; 8]),
    ]
}

fn mounted() -> (Vfs, MountReport) {
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    let report = pollster::block_on(vfs.mount_install(install()));
    (vfs, report)
}

#[test]
fn mounts_top_level_and_nested_archives() {
    let (vfs, report) = mounted();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.top_level.len(), 2);
    assert_eq!(report.nested.len(), 1);
    let names: Vec<_> = vfs.archives().iter().map(|a| a.path.as_str()).collect();
    let inner_hex = format!("{:08X}", id_hash("inner.mix"));
    assert_eq!(
        names,
        [
            "a.mix".to_owned(),
            format!("a.mix/{inner_hex}"),
            "b.MIX".into()
        ]
    );
    assert!(vfs.archives()[1].encrypted());
    let loose: Vec<_> = vfs.loose_files().iter().map(|f| f.name.as_str()).collect();
    assert_eq!(loose, ["readme.txt", "sub/c.mix"]);
}

#[test]
fn nothing_resolves_before_the_search_order_is_built() {
    let (vfs, _) = mounted();
    assert!(vfs.search_order().is_empty());
    assert!(vfs.find("shared.dat").is_none());
    // Browsing still lists every copy.
    assert_eq!(vfs.find_all(id_hash("shared.dat")).len(), 3);
}

fn plain(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    mix(WriteLayout::Plain, files)
}

/// An invented install laid out like S-0005 Table 1 (names only; contents
/// are ours).
fn game_install(extra: Vec<PickedFile>) -> Vec<PickedFile> {
    let cachemd = plain(&[("shared.dat", b"cachemd".to_vec())]);
    let localmd = plain(&[
        ("rules.txt", b"localmd".to_vec()),
        ("only-local.dat", b"L".to_vec()),
    ]);
    let ra2md = plain(&[
        ("cachemd.mix", cachemd),
        ("localmd.mix", localmd),
        ("shared.dat", b"ra2md".to_vec()),
        ("conqmd.mix", plain(&[("unit.shp", b"conq".to_vec())])),
    ]);
    let language = plain(&[("lang.dat", b"language".to_vec())]);
    let langmd = plain(&[
        ("language.mix", language),
        ("audiomd.mix", plain(&[("sfx.dat", b"audio".to_vec())])),
        ("shared.dat", b"langmd".to_vec()),
    ]);
    let tem = plain(&[("tile.tem", b"temperate".to_vec())]);
    let sno = plain(&[("tile.tem", b"snow-group".to_vec())]);
    let mut files = vec![
        picked("langmd.mix", langmd),
        picked("RA2MD.MIX", ra2md),
        picked(
            "expandmd01.mix",
            plain(&[("rules.txt", b"expand01".to_vec())]),
        ),
        picked(
            "expandmd02.mix",
            plain(&[("rules.txt", b"expand02".to_vec())]),
        ),
        picked("ecacheB.mix", plain(&[("e.dat", b"B".to_vec())])),
        picked("ecacheA.mix", plain(&[("e.dat", b"A".to_vec())])),
        picked("elocal1.mix", plain(&[("e.dat", b"L".to_vec())])),
        picked("conquer.mix", plain(&[("c.dat", vec![1])])),
        picked("cameomd.mix", plain(&[("c.dat", vec![2])])),
        picked("cameo.mix", plain(&[("c.dat", vec![3])])),
        picked("mapsmd03.mix", plain(&[("m.dat", vec![4])])),
        picked("multimd.mix", plain(&[("m.dat", vec![5])])),
        picked("movies03.mix", plain(&[("v.dat", vec![6])])),
        picked("missions.yro", plain(&[("missions.pkt", vec![7])])),
        picked("zeta.yro", plain(&[("zeta.pkt", vec![8])])),
        picked("alpha.yro", plain(&[("alpha.pkt", vec![9])])),
        picked("loadmd.mix", plain(&[("tile.tem", b"loading".to_vec())])),
        picked("temperat.mix", tem),
        picked("snow.mix", sno),
        picked("sidec01.mix", plain(&[("side.dat", b"side1".to_vec())])),
        picked("rulesmd.ini", b"loose".to_vec()),
        picked("MAPS01.MIX", plain(&[("rules.txt", b"never".to_vec())])),
    ];
    files.extend(extra);
    files
}

fn startup(extra: Vec<PickedFile>, options: GameOptions) -> (Vfs, StartupReport) {
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs.mount_install(game_install(extra)));
    let report = pollster::block_on(vfs.mount_startup(options));
    (vfs, report)
}

fn read(vfs: &Vfs, name: &str) -> Vec<u8> {
    pollster::block_on(vfs.read_resolved(&vfs.resolve(name).unwrap())).unwrap()
}

/// spec: S-0005 claims 9 to 12 and 14a, Table 1
#[test]
fn startup_order_follows_table_one() {
    let (vfs, report) = startup(vec![], GameOptions::default());
    let names: Vec<&str> = vfs.search_order().iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "langmd.mix",
            "language.mix",
            "expandmd02.mix",
            "expandmd01.mix",
            "ra2md.mix",
            "cachemd.mix",
            "localmd.mix",
            "audiomd.mix",
            "ecacheA.mix",
            "ecacheB.mix",
            "elocal1.mix",
            "conqmd.mix",
            "conquer.mix",
            "cameomd.mix",
            "cameo.mix",
            "mapsmd03.mix",
            "multimd.mix",
            "movies03.mix",
            "alpha.yro",
            "zeta.yro",
        ]
    );
    // language.mix came from inside langmd.mix (claim 5), langmd.mix is loose.
    let rank = |n: &str| vfs.search_order().iter().find(|r| r.name == n).unwrap();
    assert!(matches!(
        rank("language.mix").origin,
        game::Origin::Member(_)
    ));
    assert!(matches!(rank("langmd.mix").origin, game::Origin::Loose));
    assert!(report.starts(), "{:?}", report.missing_required);
    // MAPS01.MIX is browsable but never searched (claim 15).
    assert_eq!(read(&vfs, "rules.txt"), b"expand02");
}

/// spec: S-0005 claims 7 and 9 (language archives first, higher expansion first)
#[test]
fn first_ranked_archive_wins() {
    let (vfs, _) = startup(vec![], GameOptions::default());
    assert_eq!(read(&vfs, "shared.dat"), b"langmd");
    assert_eq!(read(&vfs, "only-local.dat"), b"L");
    assert_eq!(read(&vfs, "e.dat"), b"A");
    assert_eq!(read(&vfs, "SFX.DAT"), b"audio");
}

/// spec: S-0005 claim 3 (a loose nested-archive name replaces the whole archive)
#[test]
fn loose_copy_replaces_a_nested_archive_whole() {
    let loose_cache = plain(&[("other.dat", b"x".to_vec())]);
    let (vfs, _) = startup(
        vec![picked("CacheMD.mix", loose_cache)],
        GameOptions::default(),
    );
    let rank = vfs
        .search_order()
        .iter()
        .find(|r| r.name == "cachemd.mix")
        .unwrap();
    assert!(matches!(rank.origin, game::Origin::Loose));
    assert_eq!(read(&vfs, "other.dat"), b"x");
}

/// spec: S-0005 claims 1 and 2; PLAN.md 4.3 (loose data files are an opt-in mod layer)
#[test]
fn loose_data_files_only_with_the_mod_layer() {
    let extra = || vec![picked("rules.TXT", b"loose-rules".to_vec())];
    let (vfs, _) = startup(extra(), GameOptions::default());
    assert_eq!(read(&vfs, "rules.txt"), b"expand02");
    assert!(vfs.shadowing_loose("RULES.txt").is_some());
    let on = GameOptions {
        mod_layer: true,
        ..GameOptions::default()
    };
    let (vfs, _) = startup(extra(), on);
    assert_eq!(read(&vfs, "rules.txt"), b"loose-rules");
    assert!(vfs.shadowing_loose("rules.txt").is_none());
    assert_eq!(read(&vfs, "RulesMD.ini"), b"loose");
}

/// spec: S-0005 claim 16 (required archives; either movie archive)
#[test]
fn missing_required_archives_are_reported() {
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs.mount_install(vec![picked("langmd.mix", plain(&[("a", vec![1])]))]));
    let report = pollster::block_on(vfs.mount_startup(GameOptions::default()));
    assert!(!report.starts());
    assert_eq!(report.missing_required.len(), 7);
}

/// spec: S-0005 claims 13, 13a and 14
#[test]
fn per_game_groups() {
    let (mut vfs, _) = startup(vec![], GameOptions::default());
    let report = pollster::block_on(vfs.mount_game(Theater::Temperate, Some(0)));
    assert_eq!(report.side_number, Some(1));
    assert!(!report.never_reaches_play);
    // While loading, loadmd.mix ranks above the theater group mounted for this game.
    assert_eq!(read(&vfs, "tile.tem"), b"loading");
    vfs.finish_loading();
    assert_eq!(read(&vfs, "tile.tem"), b"temperate");
    assert_eq!(read(&vfs, "side.dat"), b"side1");
    // Same theater: the group stays, so it now ranks above the loading archives.
    pollster::block_on(vfs.mount_game(Theater::Temperate, Some(0)));
    assert_eq!(read(&vfs, "tile.tem"), b"temperate");
    // Side index 1 asks for sidec02.mix, which is absent: never reaches play.
    let report = pollster::block_on(vfs.mount_game(Theater::Snow, Some(1)));
    assert!(report.never_reaches_play);
    vfs.finish_loading();
    assert_eq!(read(&vfs, "tile.tem"), b"snow-group");
    assert!(vfs.resolve("side.dat").is_none());
    let report = pollster::block_on(vfs.mount_game(Theater::Snow, None));
    assert!(report.never_reaches_play);
}

/// spec: S-0005 claim 6 (names longer than 259 bytes are not found) and Edge cases (case clash)
#[test]
fn long_names_and_case_clashes() {
    let (vfs, _) = startup(vec![], GameOptions::default());
    assert!(vfs.resolve(&"a".repeat(260)).is_none());
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    let report = pollster::block_on(vfs.mount_install(vec![
        picked("rulesmd.ini", b"1".to_vec()),
        picked("RULESMD.INI", b"2".to_vec()),
    ]));
    assert_eq!(report.case_clashes.len(), 1);
    assert_eq!(vfs.case_clashes().len(), 1);
}

/// spec: S-0005 claim 8 (a member the bisection misses counts as absent; the search goes on)
#[test]
fn unsigned_index_hides_members() {
    use glasnost_fmt::mix::IndexOrder;
    // Two names whose ids straddle 2^31, in an index sorted as unsigned.
    let names: Vec<String> = (0..200).map(|i| format!("probe{i}.dat")).collect();
    let lo = names.iter().find(|n| id_hash(n) < 0x8000_0000).unwrap();
    let hi = names.iter().find(|n| id_hash(n) >= 0x8000_0000).unwrap();
    let bad = MixWriter {
        layout: WriteLayout::Plain,
        files: vec![(id_hash(lo), b"lo".to_vec()), (id_hash(hi), b"hi".to_vec())],
    }
    .write_ordered(IndexOrder::UnsignedAscending);
    let backup = plain(&[(lo, b"backup-lo".to_vec()), (hi, b"backup-hi".to_vec())]);
    let files = || {
        vec![
            picked("langmd.mix", bad.clone()),
            picked("ra2md.mix", backup.clone()),
        ]
    };
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs.mount_install(files()));
    pollster::block_on(vfs.mount_startup(GameOptions::default()));
    let got = [read(&vfs, lo), read(&vfs, hi)];
    assert!(got.contains(&b"backup-lo".to_vec()) || got.contains(&b"backup-hi".to_vec()));
    let fixed = GameOptions {
        quirks: GameQuirks {
            mix_signed_binary_search: false,
            ..GameQuirks::default()
        },
        ..GameOptions::default()
    };
    pollster::block_on(vfs.mount_startup(fixed));
    assert_eq!(
        [read(&vfs, lo), read(&vfs, hi)],
        [b"lo".to_vec(), b"hi".to_vec()]
    );
}

#[test]
fn learning_a_name_renames_nested_archives() {
    let (mut vfs, _) = mounted();
    vfs.learn_name("Inner.mix");
    assert_eq!(vfs.archives()[1].path, "a.mix/inner.mix");
}

#[test]
fn mounting_reads_only_headers() {
    let big = vec![7u8; 1 << 20];
    let bytes = mix(WriteLayout::Plain, &[("big.dat", big)]);
    let source = Rc::new(Counting {
        inner: MemSource(bytes),
        reads: RefCell::default(),
    });
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs.mount_top("big.mix", source.clone())).unwrap();
    let bytes_read: usize = source.reads.borrow().iter().map(|&(_, len)| len).sum();
    assert!(bytes_read < 8192, "read {bytes_read}");
}

fn encrypted_files(count: u32) -> Vec<u8> {
    MixWriter {
        layout: encrypted(),
        files: (0..count).map(|id| (id, vec![7; 32])).collect(),
    }
    .write()
}

#[test]
fn encrypted_indexes_read_only_the_probe_and_the_needed_header() {
    let keys = synthetic_keys();
    // Both sides of the 4 KiB boundary, plus a short archive and the PF1 case.
    for count in [1, 333, 334, 3000] {
        let archive = encrypted_files(count);
        let len = archive.len() as u64;
        let expected = MixIndex::parse(&archive, &keys).unwrap();
        let mut bytes = vec![0; 31];
        let base = bytes.len() as u64;
        bytes.extend(archive);
        let source = Counting {
            inner: MemSource(bytes),
            reads: RefCell::default(),
        };
        let actual = pollster::block_on(read_index(&source, base, len, &keys)).unwrap();
        assert_eq!(actual, expected);
        actual.check_consistent(len).unwrap();
        let mut reads = vec![(base, len.min(4096) as usize)];
        if expected.body_offset > 4096 {
            reads.push((base, expected.body_offset as usize));
        }
        assert_eq!(*source.reads.borrow(), reads, "{count} entries");
    }
}

#[test]
fn encrypted_index_errors_preserve_the_archive_bound() {
    use glasnost_fmt::Error;
    let keys = synthetic_keys();
    let bytes = encrypted_files(3000);
    let needed = MixIndex::parse(&bytes, &keys).unwrap().body_offset;
    let source = Counting {
        inner: MemSource(bytes),
        reads: RefCell::default(),
    };
    // Even when the source has more bytes, the archive may end inside the
    // key source, the first block, or the rest of the encrypted header.
    for len in [83, 91, 4096, needed - 1] {
        let err = pollster::block_on(read_index(&source, 0, len, &keys)).unwrap_err();
        let expected = if len <= 4096 {
            Error::Invalid("MIX header longer than the archive")
        } else {
            Error::Truncated { needed }
        };
        assert!(
            matches!(err, MountError::Format(e) if e == expected),
            "{err}"
        );
        assert_eq!(source.reads.take(), [(0, len.min(4096) as usize)]);
    }

    // A failed second read is still an I/O error.
    let short = MemSource(source.inner.0[..4096].to_vec());
    let err = pollster::block_on(read_index(&short, 0, needed, &keys)).unwrap_err();
    assert!(matches!(err, MountError::Io(e) if e.kind() == io::ErrorKind::UnexpectedEof));

    // A complete header with a short body still fails the mount check.
    let mut bytes = source.inner.0;
    bytes.pop();
    let mut vfs = Vfs::new(keys, MountOptions::default());
    let err = pollster::block_on(vfs.mount_top("bad.mix", Rc::new(MemSource(bytes)))).unwrap_err();
    assert!(matches!(
        err,
        MountError::Format(Error::Invalid(
            "MIX header does not match the archive length"
        ))
    ));
}

/// An archive of many small files (some empty) with three nested archives
/// of each layout among them, every nested one longer than the first
/// header read so it is read with exactly that many bytes.
fn many_small_with_nested() -> Vec<u8> {
    let mut files: Vec<(String, Vec<u8>)> = (0..300)
        .map(|i| (format!("small{i}.dat"), vec![i as u8; (i * 7) % 200]))
        .collect();
    let filler = ("filler.dat", vec![3u8; 5000]);
    for (k, layout) in [WriteLayout::Plain, WriteLayout::Classic, encrypted()]
        .into_iter()
        .enumerate()
    {
        let nested = mix(layout, &[filler.clone(), ("leaf.dat", vec![k as u8; 9])]);
        files.insert(60 + 100 * k, (format!("nested{k}.mix"), nested));
    }
    let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
    mix(WriteLayout::Plain, &files)
}

/// One mounted archive: path, parent, depth, location and index.
type Found = (String, Option<(ArchiveId, u32)>, u32, Location, MixIndex);

/// What a mount found, comparable across sources.
fn found(vfs: &Vfs) -> Vec<Found> {
    vfs.archives()
        .iter()
        .map(|a| {
            (
                a.path.clone(),
                a.parent,
                a.depth,
                a.location,
                a.index.clone(),
            )
        })
        .collect()
}

/// #567: the nested scan reads neighbouring probes together, finds the
/// same archives as single probes do, and falls back to single probes
/// when a shared read fails.
#[test]
fn nested_scan_shares_probe_reads() {
    let bytes = many_small_with_nested();
    let mount = |allowed| {
        let source = Rc::new(ProbeReads {
            inner: MemSource(bytes.clone()),
            reads: Cell::new(0),
            refused: Cell::new(0),
            allowed,
        });
        let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
        let (_, nested) = pollster::block_on(vfs.mount_top("top.mix", source.clone())).unwrap();
        assert_eq!(nested.rejected, 0);
        (found(&vfs), source.reads.get(), source.refused.get())
    };
    let (shared, reads, refused) = mount(None);
    assert_eq!(refused, 0);
    let mut paths: Vec<String> = shared.iter().map(|a| a.0.clone()).collect();
    paths.sort();
    let id = |n: &str| format!("top.mix/{:08X}", id_hash(n));
    let mut want = vec![
        "top.mix".to_owned(),
        id("nested0.mix"),
        id("nested1.mix"),
        id("nested2.mix"),
    ];
    want.sort();
    assert_eq!(paths, want);
    // One header read, a few shared probe reads and one header read per
    // nested archive (each of whose two entries is probed too), against
    // 303 probes read one by one.
    assert!(reads < 20, "{reads} reads");

    // Every shared read refused: the same archives, from single probes.
    let (alone, reads_alone, refused) = mount(Some(4096));
    assert!(refused > 0);
    assert!(reads_alone > 303, "{reads_alone} reads");
    assert_eq!(alone, shared);
}

#[test]
fn inconsistent_archives_fail_to_mount() {
    let mut bytes = mix(WriteLayout::Plain, &[("x.dat", vec![1; 10])]);
    bytes.push(0);
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    let err = pollster::block_on(vfs.mount_top("x.mix", Rc::new(MemSource(bytes)))).unwrap_err();
    assert!(matches!(err, MountError::Format(_)), "{err}");
}

#[test]
fn depth_and_count_limits_hold() {
    // Ten levels of nesting; only max_depth of them are followed.
    let mut bytes = mix(WriteLayout::Plain, &[("leaf.dat", vec![1])]);
    for level in 0..10 {
        bytes = mix(WriteLayout::Plain, &[(&format!("level{level}.mix"), bytes)]);
    }
    let options = MountOptions {
        max_depth: 3,
        ..MountOptions::default()
    };
    let mut vfs = Vfs::new(synthetic_keys(), options);
    pollster::block_on(vfs.mount_top("top.mix", Rc::new(MemSource(bytes)))).unwrap();
    assert_eq!(vfs.archives().len(), 4);
}

#[test]
fn probe_matches_writer_output() {
    for layout in [WriteLayout::Classic, WriteLayout::Plain, encrypted()] {
        let plain = !matches!(layout, WriteLayout::Encrypted { .. });
        let bytes = mix(layout, &[("f.dat", vec![5; 33])]);
        assert!(may_be_mix(&bytes[..16], bytes.len() as u64));
        // Plain headers must imply the exact length; encrypted ones are
        // only checked by the full parse.
        assert_eq!(may_be_mix(&bytes[..16], bytes.len() as u64 - 1), !plain);
    }
    assert!(!may_be_mix(&[0, 0, 0, 0x40], 100));
    assert!(!may_be_mix(&[], 0));
}

#[test]
fn coalesced_batch_and_prefix_reads_preserve_order_and_isolate_errors() {
    let mut entries_a: Vec<(String, Vec<u8>)> = (0..80)
        .map(|i| {
            let len = if i == 5 { 0 } else { 32 + (i * 37) % 200 };
            (format!("a{i:02}.dat"), vec![(i as u8).wrapping_add(1); len])
        })
        .collect();
    // Large file that exceeds BATCH_WINDOW so it must be read individually.
    entries_a.push(("huge.dat".into(), vec![0xAB; (BATCH_WINDOW as usize) + 64]));
    let a_refs: Vec<(&str, Vec<u8>)> = entries_a
        .iter()
        .map(|(n, d)| (n.as_str(), d.clone()))
        .collect();
    let archive_a = mix(WriteLayout::Plain, &a_refs);
    let archive_b = mix(
        WriteLayout::Plain,
        &[
            ("b0.dat", b"hello-from-b0".to_vec()),
            ("b1.dat", b"hello-from-b1-longer".to_vec()),
        ],
    );

    let src_a = Rc::new(Counting {
        inner: MemSource(archive_a.clone()),
        reads: RefCell::default(),
    });
    let src_b = Rc::new(Counting {
        inner: MemSource(archive_b),
        reads: RefCell::default(),
    });
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs.mount_install(vec![
        PickedFile {
            path: "ra2md.mix".into(),
            source: src_a.clone(),
        },
        PickedFile {
            path: "conquer.mix".into(),
            source: src_b.clone(),
        },
        PickedFile {
            path: "loose.dat".into(),
            source: Rc::new(MemSource(b"loose-payload".to_vec())),
        },
    ]));
    pollster::block_on(vfs.mount_startup(GameOptions {
        mod_layer: true,
        ..Default::default()
    }));

    // Build an unsorted request list mixing both archives, duplicates, an
    // empty entry, the oversized entry, and an invalid FileRef.
    let mut file_refs = Vec::new();
    for i in (0..80).rev() {
        file_refs.push(vfs.find(&format!("a{i:02}.dat")).unwrap());
    }
    file_refs.push(vfs.find("a00.dat").unwrap());
    file_refs.push(vfs.find("b1.dat").unwrap());
    file_refs.push(vfs.find("b0.dat").unwrap());
    file_refs.push(vfs.find("huge.dat").unwrap());
    let bad_ref = FileRef {
        archive: ArchiveId(999),
        entry: file_refs[0].entry,
    };
    file_refs.push(bad_ref);

    src_a.reads.borrow_mut().clear();
    src_b.reads.borrow_mut().clear();
    let prefixes = pollster::block_on(vfs.read_prefixes(&file_refs, 16));
    let prefix_reads = src_a.reads.borrow().len() + src_b.reads.borrow().len();
    assert!(
        prefix_reads < 10,
        "expected coalesced prefix reads, got {prefix_reads}"
    );
    assert_eq!(prefixes.len(), file_refs.len());
    for (f, got) in file_refs.iter().zip(&prefixes) {
        let want = pollster::block_on(vfs.read_prefix(f, 16));
        assert_eq!(got.as_ref().ok(), want.as_ref().ok());
    }
    assert!(prefixes.last().unwrap().is_err());

    src_a.reads.borrow_mut().clear();
    src_b.reads.borrow_mut().clear();
    let full = pollster::block_on(vfs.read_batch(&file_refs));
    let full_reads = src_a.reads.borrow().len() + src_b.reads.borrow().len();
    assert!(
        full_reads < 10,
        "expected coalesced batch reads, got {full_reads}"
    );
    for (f, got) in file_refs.iter().zip(&full) {
        let want = pollster::block_on(vfs.read(f));
        assert_eq!(got.as_ref().ok(), want.as_ref().ok());
    }

    // Resolved batch mixing archive members and loose files.
    let resolved = vec![
        vfs.resolve("loose.dat").unwrap(),
        vfs.resolve("a10.dat").unwrap(),
        vfs.resolve("a02.dat").unwrap(),
        vfs.resolve("b0.dat").unwrap(),
        vfs.resolve("a05.dat").unwrap(),
        Resolved::Member(bad_ref),
    ];
    src_a.reads.borrow_mut().clear();
    let got_res = pollster::block_on(vfs.read_resolved_batch(&resolved));
    assert_eq!(
        src_a.reads.borrow().len(),
        1,
        "three members in ra2md.mix coalesce into one read"
    );
    for (r, got) in resolved.iter().zip(&got_res) {
        let want = pollster::block_on(vfs.read_resolved(r));
        assert_eq!(got.as_ref().ok(), want.as_ref().ok());
    }

    let got_res_prefix = pollster::block_on(vfs.read_resolved_prefixes(&resolved, 5));
    for (r, got) in resolved.iter().zip(&got_res_prefix) {
        let want = pollster::block_on(vfs.read_resolved_prefix(r, 5));
        assert_eq!(got.as_ref().ok(), want.as_ref().ok());
    }

    // Shared window failure falls back cleanly to per-entry reads.
    let refusing = Rc::new(ProbeReads {
        inner: MemSource(archive_a),
        reads: Cell::new(0),
        refused: Cell::new(0),
        allowed: Some(4096),
    });
    let mut vfs2 = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs2.mount_top("ra2md.mix", refusing.clone())).unwrap();
    let aid = ArchiveId(0);
    let small_refs: Vec<FileRef> = vfs2.archive(aid).unwrap().index.entries[..20]
        .iter()
        .map(|&entry| FileRef {
            archive: aid,
            entry,
        })
        .collect();
    refusing.refused.set(0);
    let fallback = pollster::block_on(vfs2.read_prefixes(&small_refs, PROBE_LEN));
    assert!(
        refusing.refused.get() > 0,
        "shared window should be refused"
    );
    for (f, got) in small_refs.iter().zip(&fallback) {
        assert_eq!(
            got.as_ref().unwrap(),
            &pollster::block_on(vfs2.read_prefix(f, PROBE_LEN)).unwrap()
        );
    }
}

#[test]
fn prefix_and_batch_policies_bound_transferred_bytes_across_layouts() {
    let measure = |files: Vec<(String, Vec<u8>)>, max: u64| -> (usize, usize) {
        let refs: Vec<(&str, Vec<u8>)> =
            files.iter().map(|(n, d)| (n.as_str(), d.clone())).collect();
        let archive = mix(WriteLayout::Plain, &refs);
        let src = Rc::new(Counting {
            inner: MemSource(archive),
            reads: RefCell::default(),
        });
        let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
        pollster::block_on(vfs.mount_top("top.mix", src.clone())).unwrap();
        let aid = ArchiveId(0);
        let file_refs: Vec<FileRef> = vfs
            .archive(aid)
            .unwrap()
            .index
            .entries
            .iter()
            .map(|&entry| FileRef {
                archive: aid,
                entry,
            })
            .collect();
        src.reads.borrow_mut().clear();
        let got = pollster::block_on(vfs.read_prefixes(&file_refs, max));
        assert_eq!(got.len(), file_refs.len());
        for (f, r) in file_refs.iter().zip(&got) {
            assert_eq!(
                r.as_ref().unwrap().len(),
                (f.entry.size as u64).min(max) as usize
            );
        }
        let reads = src.reads.borrow();
        (reads.len(), reads.iter().map(|&(_, l)| l).sum())
    };

    // Sparse large entries (16 x 16 KiB) with 16-byte probes: must NOT bridge
    // the 16 KiB payloads (256 B transferred, not 245 KiB).
    let sparse_bin: Vec<_> = (0..16)
        .map(|i| (format!("big{i:02}.bin"), vec![0u8; 16 * 1024]))
        .collect();
    let (reads, bytes) = measure(sparse_bin, 16);
    assert_eq!(reads, 16);
    assert_eq!(bytes, 16 * 16);

    // Medium entries (100 x 1,872 B tiles) with 72-byte probes: must NOT read
    // the 1,800 B pixel bodies between headers (>95% byte savings).
    let tiles: Vec<_> = (0..100)
        .map(|i| (format!("t{i:03}.tem"), vec![7u8; 1872]))
        .collect();
    let (reads, bytes) = measure(tiles, 72);
    assert_eq!(reads, 100);
    assert_eq!(bytes, 100 * 72);

    // Both tiny files and the free pack's common 972-byte entries fit
    // within the per-entry cost of the old 1 KiB sniff.
    for len in [128, 972] {
        let dense: Vec<_> = (0..100)
            .map(|i| (format!("s{i:03}.dat"), vec![i as u8; len]))
            .collect();
        let (reads, bytes) = measure(dense, 16);
        assert_eq!(reads, 1);
        assert_eq!(bytes, 99 * len + 16);
    }

    // Mixed layout: dense cluster of small entries + large entries.
    let mut mixed: Vec<_> = (0..40)
        .map(|i| (format!("m_small{i:02}.dat"), vec![1u8; 96]))
        .collect();
    for i in 0..8 {
        mixed.push((format!("m_big{i:02}.bin"), vec![2u8; 20 * 1024]));
    }
    let (reads, bytes) = measure(mixed, 16);
    assert!(reads < 25, "small entries should coalesce, got {reads}");
    assert!(
        bytes < 12 * 1024,
        "large payloads must not be read, got {bytes}"
    );
}

#[test]
fn web_map_probes_bridge_small_entries_within_one_bounded_window() {
    // At 4 KiB spacing the first 32 probes fit. The 33rd starts a new
    // window, and a single byte more spacing must break the run.
    let mut body = vec![0; 34 * 4096 + 1];
    let mut offsets: Vec<_> = (0..=32).map(|i| i * 4096).collect();
    offsets.push(33 * 4096 + 1);
    for (i, &offset) in offsets.iter().enumerate() {
        body[offset..offset + 16].fill(i as u8);
    }
    let src = Rc::new(Counting {
        inner: MemSource(plain(&[("body", body)])),
        reads: RefCell::default(),
    });
    let mut vfs = Vfs::default();
    let (archive, _) = pollster::block_on(vfs.mount_top("a.mix", src.clone())).unwrap();
    let files: Vec<_> = offsets
        .iter()
        .rev()
        .map(|&offset| FileRef {
            archive,
            entry: MixEntry {
                id: 1,
                offset: offset as u32,
                size: 4096,
            },
        })
        .collect();
    for web in [false, true] {
        src.reads.borrow_mut().clear();
        // Exercise the public dispatch here and simulate the other target.
        let got = if web == cfg!(target_arch = "wasm32") {
            pollster::block_on(vfs.read_prefixes(&files, 16))
        } else {
            let locs = files.iter().map(|f| vfs.locate(f)).collect();
            let policy = CoalescePolicy::archive_prefix(16, web);
            pollster::block_on(vfs.read_coalesced(locs, Some(16), policy, |b| b.into_owned()))
        };
        assert_eq!(got.len(), files.len());
        for (i, result) in got.into_iter().rev().enumerate() {
            assert_eq!(result.unwrap(), [i as u8; 16]);
        }
        let lengths: Vec<_> = src.reads.borrow().iter().map(|&(_, n)| n).collect();
        if web {
            assert_eq!(lengths, [31 * 4096 + 16, 16, 16]);
        } else {
            assert_eq!(lengths, vec![16; files.len()]);
        }
    }
    for max in [15, 17, 72, 1024] {
        assert_eq!(
            CoalescePolicy::archive_prefix(max, true).max_gap,
            CoalescePolicy::prefix(max).max_gap
        );
    }
}

#[test]
fn large_prefixes_and_whole_files_limit_gap_bytes_and_window_sizes() {
    let src = Rc::new(Counting {
        inner: MemSource(plain(&[("body", vec![7; 2 << 20])])),
        reads: RefCell::default(),
    });
    let mut vfs = Vfs::default();
    let (archive, _) = pollster::block_on(vfs.mount_top("a.mix", src.clone())).unwrap();
    let member = |offset, size| {
        Resolved::Member(FileRef {
            archive,
            entry: MixEntry {
                id: 1,
                offset,
                size,
            },
        })
    };
    let measure = |items: &[Resolved], max: Option<u64>| {
        src.reads.borrow_mut().clear();
        let results = match max {
            Some(bytes) => pollster::block_on(vfs.read_resolved_prefixes(items, bytes)),
            None => pollster::block_on(vfs.read_resolved_batch(items)),
        };
        for (r, item) in results.into_iter().zip(items) {
            assert_eq!(
                r.unwrap().len() as u64,
                item.len().min(max.unwrap_or(u64::MAX))
            );
        }
        let reads = src.reads.borrow();
        let limit = if max.is_some() {
            PREFIX_WINDOW
        } else {
            BATCH_WINDOW
        };
        assert!(reads.iter().all(|&(_, len)| len as u64 <= limit));
        (
            reads.len(),
            reads.iter().map(|&(_, len)| len).sum::<usize>(),
        )
    };

    // The full batch splits at 1 MiB. The same files' 4 KiB probes
    // skip all 60 KiB gaps. A mixed layout joins just the two clusters.
    let adjacent: Vec<_> = (0..32).map(|i| member(i << 16, 1 << 16)).collect();
    assert_eq!(measure(&adjacent, None), (2, 2 << 20));
    assert_eq!(measure(&adjacent, Some(4096)), (32, 32 * 4096));
    let mixed = [0, 8, 16, 160, 168].map(|i| member(i * 1024, 4096));
    assert_eq!(measure(&mixed, None), (2, 32 * 1024));
    assert_eq!(measure(&mixed, Some(4096)), (2, 32 * 1024));
    let sparse = [0, 32, 64].map(|i| member(i * 1024, 1024));
    assert_eq!(measure(&sparse, None), (3, 3072));
}

#[test]
fn visitor_charges_each_owned_result_even_when_ranges_overlap() {
    let src = Rc::new(Counting {
        inner: MemSource(vec![1; 5 << 20]),
        reads: RefCell::default(),
    });
    let mut vfs = Vfs::default();
    let source = vfs.push_source("shared", src.clone());
    let sizes = [1, 1, 1, 1, 1, 5, 1, 1];
    let items = sizes.into_iter().enumerate().map(|(i, mib)| {
        (
            i,
            Resolved::Loose {
                name: i.to_string(),
                source,
                len: mib << 20,
            },
        )
    });
    let mut visited = Vec::new();
    pollster::block_on(vfs.visit_resolved(items, |i, result| {
        assert_eq!(result.unwrap().len() as u64, sizes[i] << 20);
        visited.push((i, src.reads.borrow().len()));
    }));
    // The five-MiB item exceeds the budget. It is read and consumed alone.
    assert_eq!(
        visited,
        [
            (0, 1),
            (1, 1),
            (2, 1),
            (3, 1),
            (4, 2),
            (5, 3),
            (6, 4),
            (7, 4)
        ]
    );
}

#[test]
fn resolved_ranges_adaptive_prefixes_and_isize_max_guard() {
    // 1. Adaptive prefix + sub-range reads on contiguous 4,808 B entries.
    let entries: Vec<(String, Vec<u8>)> = (0..20)
        .map(|i| {
            let mut b = vec![i as u8; 4808];
            b[0] = 0xAA;
            b[4807] = 0x55;
            (format!("s{i:02}.shp"), b)
        })
        .collect();
    let refs: Vec<(&str, Vec<u8>)> = entries
        .iter()
        .map(|(n, d)| (n.as_str(), d.clone()))
        .collect();
    let archive = mix(WriteLayout::Plain, &refs);
    let src = Rc::new(Counting {
        inner: MemSource(archive),
        reads: RefCell::default(),
    });
    let mut vfs = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs.mount_install(vec![PickedFile {
        path: "ra2md.mix".into(),
        source: src.clone(),
    }]));
    pollster::block_on(vfs.mount_startup(GameOptions::default()));

    let items: Vec<Resolved> = (0..20)
        .map(|i| vfs.resolve(&format!("s{i:02}.shp")).unwrap())
        .collect();
    src.reads.borrow_mut().clear();
    let adapted =
        pollster::block_on(vfs.read_resolved_prefixes_adaptive(&items, 4096, |_, _, _| Some(4808)));
    // All 20 contiguous 4,808 B entries fit in one 256 KiB window; 19 get all
    // 4,808 B directly from that window, and only the last entry at the window
    // end needs its 712 B tail.
    assert_eq!(src.reads.borrow().len(), 1);
    let mut tails = Vec::new();
    for (idx, got) in adapted.iter().enumerate() {
        let bytes = got.as_ref().unwrap();
        if bytes.len() < 4808 {
            tails.push((
                idx,
                ResolvedRange {
                    file: items[idx].clone(),
                    offset: bytes.len() as u64,
                    len: (4808 - bytes.len()) as u64,
                },
            ));
        }
    }
    assert!(tails.len() <= 1, "at most the final entry needs a tail");
    let ranges: Vec<ResolvedRange> = tails.iter().map(|(_, r)| r.clone()).collect();
    let tail_bytes = pollster::block_on(vfs.read_resolved_ranges(&ranges));
    for ((idx, _), tail) in tails.into_iter().zip(tail_bytes) {
        let mut full = adapted[idx].as_ref().unwrap().clone();
        full.extend_from_slice(&tail.unwrap());
        assert_eq!(full.len(), 4808);
        assert_eq!(full[0], 0xAA);
        assert_eq!(full[4807], 0x55);
    }

    // 2. Oversized length > isize::MAX is rejected before touching the source.
    struct GiantSource {
        len: u64,
        called: Cell<bool>,
    }
    impl ByteSource for GiantSource {
        fn len(&self) -> u64 {
            self.len
        }
        fn read_at(&self, _offset: u64, _len: usize) -> ReadFuture<'_> {
            self.called.set(true);
            Box::pin(std::future::ready(Err(io::Error::other(
                "must not be called",
            ))))
        }
    }
    let giant = Rc::new(GiantSource {
        len: (isize::MAX as u64).saturating_add(1),
        called: Cell::new(false),
    });
    let mut vfs_giant = Vfs::new(synthetic_keys(), MountOptions::default());
    pollster::block_on(vfs_giant.mount_install(vec![PickedFile {
        path: "giant.bin".into(),
        source: giant.clone(),
    }]));
    pollster::block_on(vfs_giant.mount_startup(GameOptions {
        mod_layer: true,
        ..Default::default()
    }));
    let r = vfs_giant.resolve("giant.bin").unwrap();
    assert_eq!(r.len(), (isize::MAX as u64).saturating_add(1));
    assert!(matches!(
        pollster::block_on(vfs_giant.read_resolved(&r)),
        Err(MountError::Limit("read too large"))
    ));
    let batch = pollster::block_on(vfs_giant.read_resolved_batch(&[r]));
    assert!(matches!(batch[0], Err(MountError::Limit("read too large"))));
    assert!(
        !giant.called.get(),
        "read_at must not be invoked past isize::MAX"
    );
}
