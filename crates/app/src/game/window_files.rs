//! File dialogs are asynchronous on both platforms. In particular a
//! desktop save dialog never holds up a lockstep game or rejoin transfer.

use super::{EventLoopProxy, GameEvent};
use crate::game::{
    client::{FileAnswer, FileDialog, FileRequest},
    mod_package, recording,
};

#[cfg(not(target_arch = "wasm32"))]
fn read(path: &std::path::Path, cap: usize) -> Result<FileAnswer, String> {
    use std::{fs, io::Read};
    let read = || -> std::io::Result<Vec<u8>> {
        let f = fs::File::open(path)?;
        let meta = f.metadata()?;
        if !meta.is_file() || meta.len() > cap as u64 {
            return Err(std::io::Error::other(
                "Choose a regular file within the size limit.",
            ));
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        f.take(cap as u64 + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().map_err(|why| format!("Could not read the file. {why}"))?;
    if bytes.len() > cap {
        return Err("File too large.".into());
    }
    Ok(FileAnswer::Read(bytes.into()))
}

#[cfg(not(target_arch = "wasm32"))]
fn write(
    path: &std::path::Path,
    ext: &str,
    data: &[u8],
    ticket: &std::sync::Weak<()>,
) -> Result<FileAnswer, String> {
    use std::io::Write;
    let dir = path.parent().ok_or("Choose a save folder.")?;
    let io = |e| format!("Could not save this file. {e}");
    let mut temporary = tempfile::NamedTempFile::new_in(dir).map_err(io)?;
    temporary.write_all(data).map_err(io)?;
    temporary.as_file().sync_all().map_err(io)?;
    // Flushing a busy disk can take much longer than choosing the name.
    // Re-check cancellation immediately before the atomic replacement.
    if ticket.upgrade().is_none() {
        return Ok(FileAnswer::Cancelled);
    }
    if !path
        .extension()
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(ext))
    {
        // The extra suffix did not go through the native overwrite prompt.
        let mut full = path.as_os_str().to_owned();
        full.push(".");
        full.push(ext);
        temporary
            .persist_noclobber(std::path::Path::new(&full))
            .map_err(|e| io(e.error))?;
    } else {
        temporary.persist(path).map_err(|e| io(e.error))?;
    }
    Ok(FileAnswer::Written)
}

#[cfg(not(target_arch = "wasm32"))]
fn native(request: FileRequest, sender: &EventLoopProxy<GameEvent>) -> Result<FileAnswer, String> {
    let chosen = || {
        let _ = sender.send_event(GameEvent::File(
            request.ticket.clone(),
            Ok(FileAnswer::Chosen),
        ));
    };
    let dialog = rfd::FileDialog::new();
    let (path, limit) = match request.dialog {
        FileDialog::Open => (
            dialog
                .set_title("Open a Glasnost match")
                .add_filter("Game saves and replays", &["gsave", "greplay", "replay"])
                .add_filter("All files", &["*"])
                .pick_file(),
            recording::MAX_FILE,
        ),
        FileDialog::Zip => (
            dialog
                .set_title("Locate a mod ZIP")
                .add_filter("Mods", &["zip"])
                .pick_file(),
            mod_package::MAX_BYTES,
        ),
        FileDialog::Write { name, data } => {
            let ext = name.rsplit('.').next().unwrap();
            let Some(path) = dialog
                .set_title("Save a Glasnost match")
                .add_filter("Match file", &[ext])
                .set_file_name(&name)
                .save_file()
            else {
                return Ok(FileAnswer::Cancelled);
            };
            if request.ticket.upgrade().is_none() {
                return Ok(FileAnswer::Cancelled);
            }
            chosen();
            return write(&path, ext, &data, &request.ticket);
        }
    };
    match path {
        Some(path) if request.ticket.upgrade().is_some() => {
            chosen();
            read(&path, limit)
        }
        _ => Ok(FileAnswer::Cancelled),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn dispatch(proxy: &EventLoopProxy<GameEvent>, request: FileRequest) {
    let ticket = request.ticket.clone();
    let sender = proxy.clone();
    let key = ticket.clone();
    let started = std::thread::Builder::new()
        .name("match-dialog".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(|| native(request, &sender))
                .unwrap_or_else(|_| Err("The file dialog failed. Try another location.".into()));
            let _ = sender.send_event(GameEvent::File(key, result));
        });
    if started.is_err() {
        let _ = proxy.send_event(GameEvent::File(
            ticket,
            Err("The file dialog could not open.".into()),
        ));
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn dispatch(
    proxy: &EventLoopProxy<GameEvent>,
    request: FileRequest,
    download: Option<crate::game::report::SaveReport>,
) {
    let FileRequest { ticket, dialog } = request;
    let (id, cap) = match dialog {
        FileDialog::Open => ("glasnost-match", recording::MAX_FILE),
        FileDialog::Zip => ("glasnost-mod", mod_package::MAX_BYTES),
        FileDialog::Write { name, data } => {
            let answer = download
                .ok_or_else(|| "Downloads are unavailable here.".to_owned())
                .and_then(|save| save(&name, &data))
                .map(|_| FileAnswer::Written);
            let _ = proxy.send_event(GameEvent::File(ticket, answer));
            return;
        }
    };
    let sender = proxy.clone();
    crate::files::open_file_picker(id, move |file| {
        wasm_bindgen_futures::spawn_local(async move {
            if ticket.upgrade().is_none() {
                return;
            }
            if file.is_some() {
                let _ = sender.send_event(GameEvent::File(ticket.clone(), Ok(FileAnswer::Chosen)));
            }
            let answer = match file {
                None => Ok(FileAnswer::Cancelled),
                Some(f) if f.size() > cap as f64 => Err("The selected file is too large.".into()),
                Some(f) => wasm_bindgen_futures::JsFuture::from(f.array_buffer())
                    .await
                    .map(|buffer| {
                        FileAnswer::Read(js_sys::Uint8Array::new(&buffer).to_vec().into())
                    })
                    .map_err(|_| "The browser could not read this file. Select it again.".into()),
            };
            let _ = sender.send_event(GameEvent::File(ticket, answer));
        });
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    #[test]
    fn bounded_read_and_atomic_publication_respect_the_chosen_path() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("test");
        let file = base.with_extension("gsave");
        let owner = std::sync::Arc::new(());
        let ticket = std::sync::Arc::downgrade(&owner);
        write(&base, "gsave", b"old", &ticket).unwrap();
        assert!(write(&base, "gsave", b"other", &ticket).is_err());
        assert!(matches!(
            write(&file, "gsave", b"cancelled", &std::sync::Weak::new()).unwrap(),
            FileAnswer::Cancelled
        ));
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        write(&file, "gsave", b"complete", &ticket).unwrap();
        assert!(read(&file, 4).is_err());
        let FileAnswer::Read(bytes) = read(&file, 8).unwrap() else {
            panic!()
        };
        assert_eq!(&bytes[..], b"complete");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let dotted = dir.path().join("winter.1");
        write(&dotted, "greplay", b"match", &ticket).unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("winter.1.greplay")).unwrap(),
            b"match"
        );
        assert!(!dotted.exists());
    }
}
