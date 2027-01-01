//! Input names have already passed the ZIP grammar. Resolve their ASCII
//! spelling one component at a time and never follow a link in the source.

use std::fs::File;
use std::io::Read;
use std::path::Path;

#[cfg(unix)]
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};

const FOLDER: &str = "Choose a readable source directory without links";
const READ: &str = "Cannot read the requested file or folder";
const REGULAR: &str = "Include only regular files in ordinary folders, without links";

pub(in super::super) struct Source {
    #[cfg(unix)]
    root: File,
    #[cfg(not(unix))]
    root: std::path::PathBuf,
    reserved_top_dir: Option<&'static str>,
}

// Compare original bytes and ignore unrelated non-ASCII names. Avoid the
// host filesystem's treatment of aliases, case, and directory order.
fn consider(found: &mut Option<String>, requested: &str, name: &[u8]) -> Result<(), &'static str> {
    if name.eq_ignore_ascii_case(requested.as_bytes()) {
        if found.is_some() {
            return Err("Ambiguous names differing only in case");
        }
        *found = Some(std::str::from_utf8(name).expect("ASCII match").to_owned());
    }
    Ok(())
}

impl Source {
    pub(in super::super) fn new(dir: &Path) -> Result<Self, String> {
        Self::with_reserved_top_dir(dir, None)
    }

    pub(in super::super) fn with_reserved_top_dir(
        dir: &Path,
        reserved_top_dir: Option<&'static str>,
    ) -> Result<Self, String> {
        // Remove a trailing slash or '/.' so the final link cannot be
        // followed as an intermediate component of the root path.
        let root = dir.components().collect::<std::path::PathBuf>();
        #[cfg(unix)]
        let root = File::from(
            open(
                &root,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|_| FOLDER)?,
        );
        #[cfg(not(unix))]
        if !regular(&root, true) {
            return Err(FOLDER.into());
        }
        Ok(Self {
            root,
            reserved_top_dir,
        })
    }

    pub(in super::super) fn exists_regular(&self, name: &str) -> Result<bool, String> {
        self.file(name)
            .map(|file| file.is_some())
            .map_err(|why| format!("{name}: {why}"))
    }

    pub(in super::super) fn read(
        &self,
        name: &str,
        limit: u64,
    ) -> Result<(String, Vec<u8>), String> {
        if let Some(reserved) = self.reserved_top_dir
            && name
                .split('/')
                .next()
                .is_some_and(|first| first.eq_ignore_ascii_case(reserved))
        {
            return Err(format!(
                "{name}: base mod cannot reference files under '{reserved}/' in --split-cosmetics mode; keep independent copies outside '{reserved}/'"
            ));
        }
        let (actual, file) = self
            .file(name)
            .map_err(|why| format!("{name}: {why}"))?
            .ok_or_else(|| format!("{name}: Missing source file or folder"))?;
        let info = file.metadata().map_err(|_| format!("{name}: {READ}"))?;
        if !info.is_file() {
            return Err(format!("{name}: {REGULAR}"));
        }
        if info.len() > limit {
            return Err(format!(
                "{name}: exceeds the remaining limit of {limit} bytes"
            ));
        }
        let mut bytes = Vec::with_capacity(info.len() as usize);
        file.take(info.len() + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| format!("{name}: {READ}"))?;
        if bytes.len() as u64 != info.len() {
            return Err(format!("{name}: file length changed while packing"));
        }
        Ok((actual, bytes))
    }

    #[cfg(unix)]
    fn file(&self, name: &str) -> Result<Option<(String, File)>, &'static str> {
        let mut dir = self.root.try_clone().map_err(|_| READ)?;
        let mut actual = Vec::new();
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            let mut found = None;
            for entry in Dir::read_from(&dir).map_err(|_| READ)? {
                consider(
                    &mut found,
                    part,
                    entry.map_err(|_| READ)?.file_name().to_bytes(),
                )?;
            }
            // Only a complete, successful scan with no match means absent.
            let Some(found) = found else {
                return Ok(None);
            };
            let folder = parts.peek().is_some();
            let kind = if folder {
                FileType::Directory
            } else {
                FileType::RegularFile
            };
            let stat = statat(&dir, &found, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| READ)?;
            if FileType::from_raw_mode(stat.st_mode) != kind {
                return Err(REGULAR);
            }
            // Pin each directory by its descriptor. If an entry changes
            // between lookup and open, do not follow a link or wait on a pipe.
            let flags = OFlags::RDONLY
                | OFlags::CLOEXEC
                | OFlags::NOFOLLOW
                | if folder {
                    OFlags::DIRECTORY
                } else {
                    OFlags::NONBLOCK
                };
            dir = File::from(openat(&dir, &found, flags, Mode::empty()).map_err(|_| READ)?);
            actual.push(found);
        }
        Ok(Some((actual.join("/"), dir)))
    }

    #[cfg(not(unix))]
    fn file(&self, name: &str) -> Result<Option<(String, File)>, &'static str> {
        let mut path = self.root.clone();
        let mut actual = Vec::new();
        let mut parts = name.split('/').peekable();
        #[cfg(windows)]
        let mut parents = vec![open_windows(&path, true)?];
        while let Some(part) = parts.next() {
            let mut found = None;
            for entry in std::fs::read_dir(&path).map_err(|_| READ)? {
                consider(
                    &mut found,
                    part,
                    entry.map_err(|_| READ)?.file_name().as_encoded_bytes(),
                )?;
            }
            // Only a complete, successful scan with no match means absent.
            let Some(found) = found else {
                return Ok(None);
            };
            path.push(&found);
            actual.push(found);
            let folder = parts.peek().is_some();
            if !regular(&path, folder) {
                return Err(REGULAR);
            }
            #[cfg(windows)]
            if folder {
                parents.push(open_windows(&path, true)?);
            }
        }
        #[cfg(windows)]
        let file = open_windows(&path, false)?;
        #[cfg(not(windows))]
        let file = File::open(path).map_err(|_| READ)?;
        Ok(Some((actual.join("/"), file)))
    }
}

#[cfg(not(unix))]
fn regular(path: &Path, folder: bool) -> bool {
    let Ok(info) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if folder {
        info.is_dir()
    } else {
        info.is_file()
    }
}

#[cfg(windows)]
fn open_windows(path: &Path, folder: bool) -> Result<File, &'static str> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    // Keep parent handles open without FILE_SHARE_DELETE. Open junctions
    // and other reparse points as such, then refuse them.
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const REPARSE_POINT: u32 = 0x400;
    const SHARE_READ_WRITE: u32 = 3;
    let file = File::options()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .custom_flags(OPEN_REPARSE_POINT | if folder { BACKUP_SEMANTICS } else { 0 })
        .open(path)
        .map_err(|_| READ)?;
    let info = file.metadata().map_err(|_| READ)?;
    if info.file_attributes() & REPARSE_POINT != 0 || info.is_dir() != folder {
        return Err(REGULAR);
    }
    Ok(file)
}
