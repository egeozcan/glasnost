//! Finding the maps of a mounted install: archive entries whose text holds
//! `[Map]` and `[IsoMapPack5]` (archives keep only name hashes, so maps are
//! found by content).

use glasnost_fmt::sniff::{Kind, SNIFF_LEN, sniff};
use glasnost_ini::Document;
use glasnost_vfs::{ArchiveId, FileRef, MountError, Vfs};

/// Largest text entry looked at.
const MAX_MAP: u32 = 16 << 20;
/// Shortest entry that could possibly contain `[IsoMapPack5]`.
const MIN_MAP_LEN: u32 = 13;
/// Short first-stage probe read to discard binary archive entries (almost all
/// carry a NUL byte in the first 16 bytes) before reading a full [`SNIFF_LEN`]
/// prefix.
const PROBE_LEN: u64 = 16;
/// Maximum archive entries probed per chunk so candidate and prefix buffers
/// stay tightly bounded (including on wasm32).
const PROBE_BATCH_COUNT: usize = 512;
/// Byte budget for one coalesced full-text read batch before visiting and
/// dropping its entries (prevents overlapping MIX entries from exhausting RAM).
const FULL_BATCH_BYTES: u64 = 4 * 1024 * 1024;

/// One map found in the install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// Where it is.
    pub file: FileRef,
    /// The archive holding it.
    pub archive: String,
    /// Its map-list name (S-0009 Import mapping, `[Basic] Name`), or, when
    /// the map has none, the entry's file name if known, else its archive's
    /// name with the entry's position.
    pub name: String,
    /// Its theater value as written.
    pub theater: String,
    /// Whether start waypoints 0 and 1 are defined (a multiplayer map).
    pub multiplayer: bool,
}

/// Every map in `vfs`, in archive and entry order. Nested archives are not
/// themselves read as maps, and the archive of high-resolution pictures
/// ([`glasnost_vfs::HD_ARCHIVE`]) is not looked through.
pub async fn find_maps(vfs: &Vfs) -> Vec<Listing> {
    find_maps_with(vfs, |_, _, _| {}).await
}

fn inspect_map_bytes(
    vfs: &Vfs,
    file: FileRef,
    bytes: &[u8],
    out: &mut Vec<Listing>,
    visit: &mut impl FnMut(&Listing, &[u8], &Document),
) {
    if !bytes
        .windows(13)
        .any(|w| w.eq_ignore_ascii_case(b"[IsoMapPack5]"))
    {
        return;
    }
    let doc = Document::parse(bytes, Default::default(), &mut Vec::new());
    if !crate::map::is_map(&doc) {
        return;
    }
    let archive = &vfs.archives()[file.archive.0 as usize];
    let text = |s: &[u8], k: &[u8]| {
        doc.value(s, k)
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .unwrap_or_default()
    };
    let wp = |k: &[u8]| doc.value(b"Waypoints", k).is_some();
    let mut name = text(b"Basic", b"Name");
    if name.is_empty() {
        name = match vfs.names().get(file.entry.id) {
            Some(n) => n.to_owned(),
            None => format!("{} #{}", archive.name, out.len()),
        };
    }
    let listing = Listing {
        file,
        archive: archive.name.clone(),
        name,
        theater: text(b"Map", b"Theater"),
        multiplayer: wp(b"0") && wp(b"1"),
    };
    visit(&listing, bytes, &doc);
    out.push(listing);
}

// A short candidate is already complete after sniffing. Keep it in the
// same sequence as the pending full reads so callbacks and fallback names
// stay in archive/index order (S-0009 Import mapping).
struct Candidate {
    file: FileRef,
    complete: Option<Vec<u8>>,
}

async fn inspect_candidates(
    vfs: &Vfs,
    batch: &mut Vec<Candidate>,
    out: &mut Vec<Listing>,
    visit: &mut impl FnMut(&Listing, &[u8], &Document),
) {
    let files: Vec<_> = batch
        .iter()
        .filter(|c| c.complete.is_none())
        .map(|c| c.file)
        .collect();
    let mut reads = vfs.read_batch(&files).await.into_iter();
    for Candidate { file, complete } in batch.drain(..) {
        if let Some(bytes) = complete.or_else(|| reads.next()?.ok()) {
            inspect_map_bytes(vfs, file, &bytes, out, visit);
        }
    }
}

async fn process_probe_chunk(
    vfs: &Vfs,
    files: &mut Vec<FileRef>,
    out: &mut Vec<Listing>,
    visit: &mut impl FnMut(&Listing, &[u8], &Document),
) {
    // A NUL anywhere in the sniff rules out text. Leave all other
    // classification to sniff, including the printable fraction. Retry a
    // failed short probe at the original sniff length.
    let mut probes = vfs.read_prefixes(files, PROBE_LEN).await.into_iter();
    files.retain(|file| match probes.next().expect("one probe per file") {
        Ok(probe) => !probe.contains(&0),
        Err(MountError::Io(_)) => u64::from(file.entry.size) > PROBE_LEN,
        Err(_) => false,
    });
    if files.is_empty() {
        return;
    }
    let prefixes = vfs.read_prefixes(files, SNIFF_LEN as u64).await;
    let mut pending = Vec::new();
    let mut pending_bytes = 0;
    for (file, prefix) in files.drain(..).zip(prefixes) {
        let Ok(prefix) = prefix else { continue };
        let size = u64::from(file.entry.size);
        if sniff(&prefix, size) != Kind::Text {
            continue;
        }
        let complete = (size <= SNIFF_LEN as u64).then_some(prefix);
        if complete.is_none() {
            if pending_bytes + size > FULL_BATCH_BYTES && !pending.is_empty() {
                inspect_candidates(vfs, &mut pending, out, visit).await;
                pending_bytes = 0;
            }
            pending_bytes += size;
        }
        pending.push(Candidate { file, complete });
    }
    if !pending.is_empty() {
        inspect_candidates(vfs, &mut pending, out, visit).await;
    }
}

/// [`find_maps`], handing `visit` each listing with the file's bytes and
/// its parsed document as they are found, so a caller that needs them does
/// not read and parse the map again.
// design: perf (#568)
pub async fn find_maps_with(
    vfs: &Vfs,
    mut visit: impl FnMut(&Listing, &[u8], &Document),
) -> Vec<Listing> {
    let nested: std::collections::BTreeSet<(ArchiveId, u32)> =
        vfs.archives().iter().filter_map(|a| a.parent).collect();
    let mut out = Vec::new();
    let mut chunk = Vec::with_capacity(PROBE_BATCH_COUNT);
    for (i, archive) in vfs.archives().iter().enumerate() {
        // Tens of thousands of pictures: in a browser, a read for each took
        // seconds at every mount and every change of mods.
        if archive.is_hd() {
            continue;
        }
        let aid = ArchiveId(i as u32);
        for entry in archive.index.entries.iter().copied() {
            if nested.contains(&(aid, entry.id)) || entry.size > MAX_MAP || entry.size < MIN_MAP_LEN
            {
                continue;
            }
            chunk.push(FileRef {
                archive: aid,
                entry,
            });
            if chunk.len() == PROBE_BATCH_COUNT {
                process_probe_chunk(vfs, &mut chunk, &mut out, &mut visit).await;
            }
        }
    }
    if !chunk.is_empty() {
        process_probe_chunk(vfs, &mut chunk, &mut out, &mut visit).await;
    }
    out
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use glasnost_fmt::mix::{IndexOrder, MixWriter, WriteLayout, id_hash};
    use glasnost_vfs::source::MemSource;
    use glasnost_vfs::{MountOptions, PickedFile, Vfs};

    use super::*;
    use crate::test_support::{CountingSource, overlapping_mix};

    fn make_map(name: Option<&str>, theater: &str, mp: bool, pad: usize) -> Vec<u8> {
        let mut s = String::from("[Basic]\n");
        if let Some(n) = name {
            s.push_str(&format!("Name={n}\n"));
        }
        s.push_str(&format!(
            "[Map]\nTheater={theater}\nSize=0,0,4,4\nLocalSize=0,0,4,4\n"
        ));
        if mp {
            s.push_str("[Waypoints]\n0=100\n1=200\n");
        }
        s.push_str("[IsoMapPack5]\n1=AA==\n");
        if pad > 0 {
            s.push(';');
            s.extend(std::iter::repeat_n('x', pad));
            s.push('\n');
        }
        s.into_bytes()
    }

    /// spec: S-0009 Import mapping (`[Basic] Name`, `[Map] Theater`,
    /// `[Waypoints] 0, 1`, `[IsoMapPack5]`). Preserves exact archive and entry
    /// order across interleaved short and long maps, BOM-prefixed maps,
    /// rejected candidates, unreadable entries, multiple archives and unnamed
    /// fallback indices.
    #[test]
    fn two_stage_coalesced_find_maps_preserves_exact_order_and_fallback_indices() {
        // Explicit deterministic entry IDs in Archive A (sorted by u32 via
        // UnsignedAscending so we know the exact index order independently).
        let short_named = make_map(Some("ShortNamed"), "TEMPERATE", true, 0);
        let long_unnamed = make_map(None, "SNOW", false, 1500);
        let mut bom_long = b"\xef\xbb\xbf; leading comment\n".to_vec();
        bom_long.extend_from_slice(&make_map(Some("BomMap"), "URBAN", true, 1200));
        let non_map_text = b"[General]\nName=NotAMap\n".to_vec();
        let short_unnamed_b = make_map(None, "DESERT", false, 0);
        let long_named_b = make_map(Some("ArchiveBMap"), "LUNAR", true, 1400);

        // Archive A: dense binary noise interleaved with short & long maps.
        let mut entries_a: Vec<(u32, Vec<u8>)> = vec![
            (10, short_named.clone()),
            (20, non_map_text),
            (30, long_unnamed.clone()),
            (40, bom_long.clone()),
        ];
        for i in 0..100u32 {
            entries_a.push((1000 + i, vec![0u8; 64]));
        }
        let archive_a = MixWriter {
            layout: WriteLayout::Plain,
            files: entries_a,
        }
        .write_ordered(IndexOrder::UnsignedAscending);

        // Archive B (mounted second because "b_maps.mix" sorts after "a_maps.mix").
        let archive_b = MixWriter {
            layout: WriteLayout::Plain,
            files: vec![
                (1, short_unnamed_b.clone()),
                (2, vec![0u8; 32]),
                (3, long_named_b.clone()),
            ],
        }
        .write_ordered(IndexOrder::UnsignedAscending);

        let src_a = Rc::new(CountingSource {
            inner: MemSource(archive_a),
            ..Default::default()
        });
        let src_b = Rc::new(CountingSource {
            inner: MemSource(archive_b),
            ..Default::default()
        });
        let mut vfs = Vfs::new(Default::default(), MountOptions::default());
        pollster::block_on(vfs.mount_install(vec![
            PickedFile {
                path: "b_maps.mix".into(),
                source: src_b.clone(),
            },
            PickedFile {
                path: "a_maps.mix".into(),
                source: src_a.clone(),
            },
        ]));

        src_a.reset();
        src_b.reset();
        let mut visited_bytes = Vec::new();
        let found = pollster::block_on(find_maps_with(&vfs, |l, bytes, _| {
            visited_bytes.push((l.name.clone(), bytes.to_vec()));
        }));
        assert!(
            src_a.reads.borrow().len() < 15,
            "dense binary entries should coalesce, got {} reads",
            src_a.reads.borrow().len()
        );

        let summary: Vec<(&str, &str, &str, bool)> = found
            .iter()
            .map(|l| {
                (
                    l.archive.as_str(),
                    l.name.as_str(),
                    l.theater.as_str(),
                    l.multiplayer,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("a_maps.mix", "ShortNamed", "TEMPERATE", true),
                ("a_maps.mix", "a_maps.mix #1", "SNOW", false),
                ("a_maps.mix", "BomMap", "URBAN", true),
                ("b_maps.mix", "b_maps.mix #3", "DESERT", false),
                ("b_maps.mix", "ArchiveBMap", "LUNAR", true),
            ]
        );
        assert_eq!(
            visited_bytes,
            vec![
                ("ShortNamed".into(), short_named.clone()),
                ("a_maps.mix #1".into(), long_unnamed.clone()),
                ("BomMap".into(), bom_long.clone()),
                ("b_maps.mix #3".into(), short_unnamed_b),
                ("ArchiveBMap".into(), long_named_b),
            ]
        );

        // Fault injection: rejecting 16-byte probes still falls back to SNIFF_LEN
        // and returns the exact same listings.
        let src_fault = Rc::new(CountingSource {
            inner: MemSource(src_a.inner.0.clone()),
            reject_len: Some(PROBE_LEN as usize),
            ..Default::default()
        });
        let mut vfs_fault = Vfs::new(Default::default(), MountOptions::default());
        pollster::block_on(vfs_fault.mount_install(vec![PickedFile {
            path: "a_maps.mix".into(),
            source: src_fault.clone(),
        }]));
        src_fault.reset();
        let fault_found = pollster::block_on(find_maps(&vfs_fault));
        assert!(src_fault.rejected.get() > 0);
        let expected_a: Vec<(&str, &str, bool)> = found[..3]
            .iter()
            .map(|l| (l.name.as_str(), l.theater.as_str(), l.multiplayer))
            .collect();
        let actual_a: Vec<(&str, &str, bool)> = fault_found
            .iter()
            .map(|l| (l.name.as_str(), l.theater.as_str(), l.multiplayer))
            .collect();
        assert_eq!(actual_a, expected_a);
    }

    /// spec: S-0009 Import mapping. A persistent error in one full map must
    /// leave both neighbours visible and must not consume a fallback index.
    #[test]
    fn unreadable_map_does_not_hide_its_neighbours() {
        let map = make_map(None, "TEMPERATE", true, 2000);
        let archive = MixWriter {
            layout: WriteLayout::Plain,
            files: (1..=3).map(|id| (id, map.clone())).collect(),
        }
        .write();
        let bad_byte = archive.len() - map.len() - 1;
        let source = Rc::new(CountingSource {
            inner: MemSource(archive),
            reject_byte: Some(bad_byte as u64),
            ..Default::default()
        });
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![PickedFile {
            path: "maps.mix".into(),
            source: source.clone(),
        }]));
        source.reset();
        let mut ids = Vec::new();
        let found = pollster::block_on(find_maps_with(&vfs, |listing, bytes, _| {
            assert_eq!(bytes, map);
            ids.push(listing.file.entry.id);
        }));
        assert!(source.rejected.get() >= 2); // Shared window and individual read.
        assert_eq!(ids, [1, 3]);
        assert_eq!(found[0].name, "maps.mix #0");
        assert_eq!(found[1].name, "maps.mix #1");
    }

    /// The archive of high-resolution pictures is mounted, but the search
    /// reads nothing of it, and the maps of the others stay as they were.
    #[test]
    fn the_hd_archive_is_not_searched() {
        let mix = |files| {
            MixWriter {
                layout: WriteLayout::Plain,
                files,
            }
            .write()
        };
        let hd = Rc::new(CountingSource {
            inner: MemSource(mix((1..=600).map(|id| (id, vec![0x89; 64])).collect())),
            ..Default::default()
        });
        let maps = mix(vec![(1, make_map(None, "TEMPERATE", true, 0))]);
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![
            PickedFile {
                path: "Glasnost-HD.mix".into(),
                source: hd.clone(),
            },
            PickedFile {
                path: "maps.mix".into(),
                source: Rc::new(MemSource(maps)),
            },
        ]));
        assert_eq!(vfs.archives().len(), 2);
        hd.reset();
        let found = pollster::block_on(find_maps(&vfs));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "maps.mix #0");
        assert!(hd.reads.borrow().is_empty());
    }

    /// Overlapping MIX entries referencing the same 1 MiB text body are
    /// visited in byte-budgeted batches rather than materializing all copies
    /// concurrently before the first visit.
    #[test]
    fn overlapping_large_entries_are_visited_in_bounded_batches() {
        let body = make_map(Some("Shared"), "TEMPERATE", true, 1024 * 1024);
        let entry_count = 10u32; // 10 x 1 MiB > FULL_BATCH_BYTES (4 MiB)
        let ids: Vec<_> = (0..entry_count)
            .map(|i| id_hash(&format!("dup{i}.map")))
            .collect();
        let mix_bytes = overlapping_mix(&ids, &body);

        let src = Rc::new(CountingSource {
            inner: MemSource(mix_bytes),
            ..Default::default()
        });
        let mut vfs = Vfs::new(Default::default(), MountOptions::default());
        pollster::block_on(vfs.mount_install(vec![PickedFile {
            path: "shared.mix".into(),
            source: src.clone(),
        }]));
        src.reset();
        let mut first_visit_bytes = None;
        let found = pollster::block_on(find_maps_with(&vfs, |_, _, _| {
            if first_visit_bytes.is_none() {
                first_visit_bytes = Some(src.bytes());
            }
        }));
        assert_eq!(found.len(), entry_count as usize);
        // The first map is visited after the first <= 4 MiB batch, well before
        // all 10 entries have been read.
        assert!(
            first_visit_bytes.unwrap() < 5 * 1024 * 1024,
            "first visit happened after {} bytes",
            first_visit_bytes.unwrap()
        );
    }
}
