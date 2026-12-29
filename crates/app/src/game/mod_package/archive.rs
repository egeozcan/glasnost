//! A ZIP is an in-memory table of named inputs. No extraction, path
//! resolution or archive-wide name lookup (which could hide duplicates).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};

use zip::{CompressionMethod, unstable::read::ZipIterable};

use crate::art::valid_name;

/// Byte limit for the picked ZIP and for its expanded contents.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;
const BAD_ZIP: &str = "Invalid ZIP. Check the headers and try zipping the files again.";

pub(super) fn key(name: &str) -> Result<String, String> {
    if name.len() > 192 || name.split('/').count() > 8 || !name.split('/').all(valid_name) {
        return Err("Use plain relative ZIP names with / between folders".into());
    }
    Ok(name.to_ascii_lowercase())
}

#[derive(Default)]
pub(super) struct Files(BTreeMap<String, Vec<u8>>);

impl Files {
    pub(super) fn read(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        let mut zip = ZipIterable::try_new(Cursor::new(bytes), Default::default())
            .map_err(|_| BAD_ZIP)?
            .enforce_header_consistency(true);
        if zip.len() > MAX_ENTRIES {
            return Err(format!("Use at most {MAX_ENTRIES} ZIP entries"));
        }
        let mut files = Self::default();
        let mut dirs = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut ranges = Vec::new();
        let mut central = bytes.len() as u64;
        let mut remaining = MAX_BYTES as u64;
        for (index, entry) in zip.files().map_err(|_| BAD_ZIP)?.enumerate() {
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
            if name == "mod.json" && size > 64 * 1024 {
                return Err("mod.json exceeds 64 KiB".into());
            }
            remaining = remaining
                .checked_sub(size)
                .ok_or_else(|| at("ZIP expands beyond 64 MiB"))?;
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
            file.take(size + 1)
                .read_to_end(&mut data)
                .map_err(|_| format!("Damaged ZIP data or checksum: {name}"))?;
            if data.len() as u64 != size {
                return Err(format!("Wrong expanded size: {name}"));
            }
            if !dir {
                files.0.insert(name, data);
            }
        }
        Ok(files)
    }

    pub(super) fn take(&mut self, name: &str, extension: &str) -> Result<Vec<u8>, String> {
        let path = key(name)?;
        if !path.ends_with(extension) {
            return Err(format!("Expected a {extension} file: {path}"));
        }
        self.0
            .remove(&path)
            .ok_or_else(|| format!("Missing or already used: {path}"))
    }

    pub(super) fn art(self) -> impl Iterator<Item = (String, Vec<u8>)> {
        self.0.into_iter().filter_map(|(path, bytes)| {
            Some((path.strip_prefix("glasnost-art/")?.to_owned(), bytes))
        })
    }
}
