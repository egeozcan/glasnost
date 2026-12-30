//! Shared install-mounting and folder-picker helpers used by both the game
//! client and the asset viewer, with no `egui` dependency.

use glasnost_vfs::{GameOptions, PickedFile, Vfs};

/// Mounts the picked files into a [`Vfs`] and returns a human-readable summary.
pub(crate) async fn mount(files: Vec<PickedFile>) -> Result<(Vfs, String), String> {
    let mut vfs = Vfs::default();
    let report = vfs.mount_install(files).await;
    // The game's search order (S-0005), loose data files off (PLAN.md 4.3).
    let startup = vfs.mount_startup(GameOptions::default()).await;
    let mut summary = format!(
        "{} archives mounted ({} nested), {} failed, {} loose files not opened; \
         {} in the game's search order",
        report.top_level.len() + report.nested.len(),
        report.nested.len(),
        report.failed.len(),
        vfs.loose_files().len(),
        vfs.search_order().len(),
    );
    if !startup.starts() {
        summary += &format!(
            "; the game would not start without {}",
            startup.missing_required.join(", ")
        );
    }
    for (a, b) in &report.case_clashes {
        summary += &format!("; {a} and {b} differ only in letter case (import error)");
    }
    if report.top_level.is_empty() {
        Err(format!("no archives could be mounted: {summary}"))
    } else {
        Ok((vfs, summary))
    }
}

/// The picked files of a native folder. The optional art folder is kept
/// separate from top-level files, exactly as with the web folder picker.
#[cfg(not(target_arch = "wasm32"))]
pub fn native_files(dir: &std::path::Path) -> Result<Vec<PickedFile>, String> {
    use std::rc::Rc;

    use glasnost_vfs::source::{FileSource, Unopened};
    use glasnost_vfs::{ByteSource, MountOptions};

    let archive_ext = MountOptions::default().archive_extensions;
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list the folder ({:?})", e.kind()))?;
    let mut files = Vec::new();
    for e in entries.flatten() {
        if e.file_name().eq_ignore_ascii_case(crate::art::DIRECTORY)
            && e.file_type().is_ok_and(|t| t.is_dir())
        {
            art_files(&e.path(), &mut files);
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let ext = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_ascii_lowercase())
            .unwrap_or_default();
        // The settings file is opened too: it is read only as a loose file
        // (S-0005 claim 5), for the music's shuffle and repeat (S-0703).
        let settings = name.eq_ignore_ascii_case(glasnost_audio::music_files::SETTINGS_FILE);
        let source: Rc<dyn ByteSource> = if archive_ext.contains(&ext) || settings {
            match FileSource::open(&e.path()) {
                Ok(f) => Rc::new(f),
                Err(_) => continue,
            }
        } else {
            Rc::new(Unopened(meta.len()))
        };
        files.push(PickedFile { path: name, source });
    }
    Ok(files)
}

/// Read only named resources, without keeping a file descriptor for
/// every asset. The path comes from directory enumeration, never pack text.
#[cfg(not(target_arch = "wasm32"))]
fn art_files(dir: &std::path::Path, files: &mut Vec<PickedFile>) {
    use glasnost_vfs::source::{FileSource, SharedSource};
    use glasnost_vfs::{ByteSource, ReadFuture};

    #[derive(Clone)]
    struct ArtFile(std::path::PathBuf, u64);

    impl ByteSource for ArtFile {
        fn shared(&self) -> Option<SharedSource> {
            Some(std::sync::Arc::new(self.clone()))
        }
        fn len(&self) -> u64 {
            self.1
        }
        fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
            Box::pin(async move {
                if !self.0.symlink_metadata()?.is_file()
                    || !self
                        .0
                        .parent()
                        .is_some_and(|p| p.symlink_metadata().is_ok_and(|m| m.is_dir()))
                {
                    return Err(std::io::ErrorKind::InvalidInput.into());
                }
                FileSource::open(&self.0)?.read_at(offset, len).await
            })
        }
    }

    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    if !entries.flatten().any(|entry| {
        entry.file_name().eq_ignore_ascii_case(crate::art::MANIFEST)
            && entry.file_type().is_ok_and(|t| t.is_file())
    }) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !crate::art::resource_name(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() && entry.file_type().is_ok_and(|t| t.is_file()) {
            files.push(PickedFile {
                path: format!("{}/{name}", crate::art::DIRECTORY),
                source: std::rc::Rc::new(ArtFile(entry.path(), meta.len())),
            });
        }
    }
}

/// Id of the folder input element in `web/index.html` and `site/index.html`.
#[cfg(target_arch = "wasm32")]
pub(crate) const PICKER_ID: &str = "glasnost-folder";

#[cfg(target_arch = "wasm32")]
fn picker(id: &str) -> Option<web_sys::HtmlInputElement> {
    use wasm_bindgen::JsCast;

    web_sys::window()?
        .document()?
        .get_element_by_id(id)?
        .dyn_into()
        .ok()
}

/// Opens the browser's folder dialog.
#[cfg(target_arch = "wasm32")]
pub(crate) fn open_folder_picker() {
    if let Some(input) = picker(PICKER_ID) {
        input.click();
    }
}

/// Calls `f` with the files of each folder the user picks.
#[cfg(target_arch = "wasm32")]
pub(crate) fn on_folder_picked(mut f: impl FnMut(Vec<PickedFile>) + 'static) {
    use std::rc::Rc;

    use glasnost_vfs::source::WebFileSource;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;

    let Some(input) = picker(PICKER_ID) else {
        log::warn!("the page has no #{PICKER_ID} input; folder picking is unavailable");
        return;
    };
    let target = input.clone();
    let on_change = Closure::<dyn FnMut()>::new(move || {
        let Some(list) = target.files() else { return };
        let mut files = Vec::new();
        for i in 0..list.length() {
            let Some(file) = list.get(i) else { continue };
            // `webkitRelativePath` is "Folder/sub/name"; drop the picked
            // folder's own name so top-level files have no '/'.
            let rel = js_sys::Reflect::get(&file, &"webkitRelativePath".into())
                .ok()
                .and_then(|v| v.as_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| file.name());
            let path = rel
                .split_once('/')
                .map_or(rel.as_str(), |(_, p)| p)
                .to_owned();
            files.push(PickedFile {
                path,
                source: Rc::new(WebFileSource::new(file)),
            });
        }
        f(files);
    });
    input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
    on_change.forget();
}

/// Must run in the event that the player used to press Add ZIP or Replace ZIP.
#[cfg(target_arch = "wasm32")]
pub(crate) fn open_mod_picker(f: impl FnOnce(Option<web_sys::File>) + 'static) {
    open_file_picker("glasnost-mod", f);
}

/// Use the hidden input from the host page during the user's click event.
#[cfg(target_arch = "wasm32")]
pub(crate) fn open_file_picker(id: &str, f: impl FnOnce(Option<web_sys::File>) + 'static) {
    use wasm_bindgen::{JsCast, closure::Closure};

    let Some(input) = picker(id) else {
        f(None);
        return;
    };
    let target = input.clone();
    let done = Closure::once_into_js(move || {
        target.set_onchange(None);
        target.set_oncancel(None);
        let file = target.files().and_then(|list| list.get(0));
        // Release the browser's copy and permit retrying the very same file.
        target.set_value("");
        if let Some(canvas) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.query_selector("canvas").ok().flatten())
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = canvas.focus();
        }
        f(file);
    });
    input.set_onchange(Some(done.unchecked_ref()));
    input.set_oncancel(Some(done.unchecked_ref()));
    input.click();
}
