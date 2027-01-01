//! A ZIP is an in-memory table of named inputs. No extraction, path
//! resolution or archive-wide name lookup (which could hide duplicates).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use zip::{CompressionMethod, unstable::read::ZipIterable};

use crate::art::valid_name;

/// Byte limit for the picked ZIP and for its expanded contents.
pub const MAX_BYTES: usize = glasnost_net::lobby::content::MAX_ZIP as usize;
pub(super) const MAX_FILE: u64 = 16 * 1024 * 1024;
pub(super) const MAX_ENTRIES: usize = 512;
pub(super) const MAX_MANIFEST: u64 = 64 * 1024;
const BAD_ZIP: &str = "Invalid ZIP. Check the headers and try zipping the files again.";

pub(in crate::game) fn key(name: &str) -> Result<String, String> {
    if name.len() > 192 || name.split('/').count() > 8 || !name.split('/').all(valid_name) {
        return Err("Use plain relative ZIP names with / between folders".into());
    }
    Ok(name.to_ascii_lowercase())
}

/// Aggregate archive limits: narrower for an active match / shared room,
/// wider for the local installed library.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub compressed: usize,
    pub expanded: u64,
    pub entries: usize,
}

impl Limits {
    /// Active match / multiplayer room archive limits (64 MiB / 512 entries).
    pub(super) const ACTIVE: Self = Self {
        compressed: MAX_BYTES,
        expanded: MAX_BYTES as u64,
        entries: MAX_ENTRIES,
    };

    /// Local installed library archive limits (256 MiB / 2048 entries).
    pub(super) const LOCAL: Self = Self {
        compressed: super::library::LOCAL_MAX_BYTES,
        expanded: super::library::LOCAL_MAX_BYTES as u64,
        entries: MAX_ENTRIES * 4,
    };
}

/// Retain the cost of unused entries too. Parsing a later ZIP only gets
/// the budget left after every package still in the library.
#[derive(Clone, Copy, Default)]
pub(super) struct Usage {
    pub compressed: usize,
    expanded: u64,
    entries: usize,
}

impl Usage {
    #[cfg(test)]
    pub fn add(&mut self, other: Self) -> Result<(), String> {
        self.add_within(other, Limits::ACTIVE)
    }

    pub fn add_within(&mut self, other: Self, limits: Limits) -> Result<(), String> {
        let mib = limits.compressed / (1024 * 1024);
        if other.compressed > limits.compressed - self.compressed {
            return Err(format!(
                "Use at most {mib} MiB of ZIPs. Remove an unused mod."
            ));
        }
        if other.expanded > limits.expanded - self.expanded {
            return Err(format!(
                "The combined ZIPs expand beyond {mib} MiB. Remove an unused mod."
            ));
        }
        if other.entries > limits.entries - self.entries {
            return Err(format!(
                "Use at most {} ZIP entries across all mods.",
                limits.entries
            ));
        }
        self.compressed += other.compressed;
        self.expanded += other.expanded;
        self.entries += other.entries;
        Ok(())
    }

    /// Enforce active-set archive caps across enabled mods when composing a [`super::ModSet`].
    pub fn add_active(&mut self, other: Self) -> Result<(), String> {
        if other.compressed > MAX_BYTES - self.compressed {
            return Err("Enabled mods exceed 64 MiB of ZIPs. Disable a mod.".into());
        }
        if other.expanded > MAX_BYTES as u64 - self.expanded {
            return Err("Enabled mods expand beyond 64 MiB. Disable a mod.".into());
        }
        if other.entries > MAX_ENTRIES - self.entries {
            return Err(format!(
                "Enabled mods exceed {MAX_ENTRIES} ZIP entries. Disable a mod."
            ));
        }
        self.compressed += other.compressed;
        self.expanded += other.expanded;
        self.entries += other.entries;
        Ok(())
    }
}

#[test]
fn each_library_limit_is_inclusive_and_failed_charges_leave_the_rest_available() {
    let mut usage = Usage {
        compressed: MAX_BYTES - 1,
        expanded: MAX_BYTES as u64 - 1,
        entries: MAX_ENTRIES - 1,
    };
    let last = Usage {
        compressed: 1,
        expanded: 1,
        entries: 1,
    };
    for other in [
        Usage {
            compressed: usize::MAX,
            ..last
        },
        Usage {
            expanded: u64::MAX,
            ..last
        },
        Usage {
            entries: usize::MAX,
            ..last
        },
    ] {
        assert!(usage.add(other).is_err());
    }
    usage.add(last).unwrap();
    assert!(usage.add(Usage::default()).is_ok());
    for extra in [
        Usage {
            compressed: 1,
            ..Usage::default()
        },
        Usage {
            expanded: 1,
            ..Usage::default()
        },
        Usage {
            entries: 1,
            ..Usage::default()
        },
    ] {
        assert!(usage.add(extra).is_err());
    }
}

#[derive(Default)]
pub(in crate::game) struct Files(BTreeMap<String, Vec<u8>>);

impl Files {
    pub(super) async fn read(
        bytes: &[u8],
        used: Usage,
        limits: Limits,
        work: &mut super::Work,
    ) -> Result<(Self, Usage), String> {
        if bytes.len() > MAX_BYTES {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        let mut zip = ZipIterable::try_new(Cursor::new(bytes), Default::default())
            .map_err(|_| BAD_ZIP)?
            .enforce_header_consistency(true);
        if zip.len() > MAX_ENTRIES {
            return Err(format!("Use at most {MAX_ENTRIES} ZIP entries in one mod."));
        }
        let mut usage = Usage {
            compressed: bytes.len(),
            entries: zip.len(),
            expanded: 0,
        };
        let mut total = used;
        total.add_within(usage, limits)?;
        let mut files = Self::default();
        let mut dirs = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut ranges = Vec::new();
        let mut central = bytes.len() as u64;
        for (index, entry) in zip.files().map_err(|_| BAD_ZIP)?.enumerate() {
            // Also yield across many tiny entries with little or no data.
            work.checkpoint(8192).await?;
            // Until the name is validated, identify the file by position only.
            let at = |why: &str| format!("ZIP entry {}: {why}", index + 1);
            let entry = entry.map_err(|_| at(BAD_ZIP))?;
            let raw =
                std::str::from_utf8(entry.name_raw()).map_err(|_| at("Use ASCII ZIP names"))?;
            if raw != entry.name().map_err(|_| at(BAD_ZIP))? {
                return Err(at("Ambiguous ZIP name. Use plain ASCII names"));
            }
            let dir = raw.ends_with('/');
            let name = key(raw.strip_suffix('/').unwrap_or(raw))
                .map_err(|why| at(&format!("{why}. Omit hidden files.")))?;
            let kind = entry.unix_mode().unwrap_or_default() & 0o170000;
            if entry.is_symlink()
                || (kind != 0 && kind != if dir { 0o040000 } else { 0o100000 })
                || dir != entry.is_dir()
                || (dir && entry.size() != 0)
            {
                return Err(at("Include only regular files and folders in the ZIP"));
            }
            if entry.encrypted()
                || !matches!(
                    entry.compression(),
                    CompressionMethod::Stored | CompressionMethod::Deflated
                )
            {
                return Err(at(
                    "Use unencrypted ZIP files with Store or Deflate compression",
                ));
            }
            for (i, _) in name.match_indices('/') {
                if files.0.contains_key(&name[..i]) {
                    return Err(at("A ZIP file also names a folder"));
                }
                dirs.insert(name[..i].to_owned());
            }
            if !names.insert(name.clone()) || (!dir && dirs.contains(&name)) {
                return Err(format!("Duplicate ZIP name or folder conflict: {name}"));
            }
            let size = entry.size();
            if size > MAX_FILE {
                return Err(format!("File exceeds 16 MiB: {name}"));
            }
            if name == "mod.json" && size > MAX_MANIFEST {
                return Err("mod.json exceeds 64 KiB".into());
            }
            usage.expanded += size;
            if usage.expanded > MAX_BYTES as u64 {
                return Err(at("ZIP expands beyond 64 MiB."));
            }
            if used.expanded + usage.expanded > limits.expanded {
                let mib = limits.expanded / (1024 * 1024);
                return Err(at(&format!(
                    "ZIPs expand beyond {mib} MiB. Remove an unused mod."
                )));
            }
            // The archive offset and each range come from the same verified
            // headers as the reader. Include the local header in the range.
            central = central.min(entry.central_header_start());
            let mut reader = Cursor::new(bytes);
            let file = entry
                .with_reader(&mut reader, Default::default())
                .map_err(|_| at(BAD_ZIP))?;
            let start = file.header_start();
            let end = file
                .data_start()
                .and_then(|n| n.checked_add(file.compressed_size()))
                .ok_or_else(|| at(BAD_ZIP))?;
            if start >= end || end > central || ranges.iter().any(|&(a, b)| a < end && b > start) {
                return Err(at("Overlapping or truncated ZIP entries"));
            }
            ranges.push((start, end));
            // Read through EOF for CRC verification, even for an unused file.
            let mut data = Vec::with_capacity(size as usize);
            let mut reader = file.take(size + 1);
            // Keep Cancel usable even when the first ZIP contains one
            // dominant member. Never inflate more than the declared size + 1.
            loop {
                let read = reader
                    .by_ref()
                    .take(256 * 1024)
                    .read_to_end(&mut data)
                    .map_err(|_| format!("Damaged ZIP data or checksum: {name}"))?;
                let progress = work.checkpoint(read + 1).await;
                #[cfg(target_arch = "wasm32")]
                if let Some(notify) = &work.on_expand {
                    match progress {
                        Ok(true) if data.len() < size as usize => notify(super::Expansion::Yielded),
                        Err(_) => notify(super::Expansion::Cancelled),
                        _ => {}
                    }
                }
                progress?;
                if read == 0 {
                    break;
                }
            }
            if data.len() as u64 != size {
                return Err(format!("Wrong expanded size: {name}"));
            }
            if !dir {
                files.0.insert(name, data);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(notify) = work.on_expand.take() {
            notify(super::Expansion::Complete);
        }
        Ok((files, usage))
    }

    pub(in crate::game) fn take(&mut self, name: &str, extension: &str) -> Result<Vec<u8>, String> {
        let path = key(name)?;
        self.take_key(&path, extension)
            .map_err(|why| format!("{why}: {path}"))
    }

    // The rules loader supplies a package, layer and short file label.
    pub(super) fn take_rule(&mut self, name: &str) -> Result<String, String> {
        let data = self.take_key(&key(name)?, ".jsonc")?;
        String::from_utf8(data).map_err(|_| "Expected UTF-8".into())
    }

    fn take_key(&mut self, path: &str, extension: &str) -> Result<Vec<u8>, String> {
        if !path.ends_with(extension) {
            return Err(format!("Expected a {extension} file"));
        }
        self.0
            .remove(path)
            .ok_or_else(|| "Missing or already used".into())
    }

    pub(super) fn art(self) -> impl Iterator<Item = (String, Vec<u8>)> {
        self.0.into_iter().filter_map(|(path, bytes)| {
            Some((path.strip_prefix("glasnost-art/")?.to_owned(), bytes))
        })
    }
}
