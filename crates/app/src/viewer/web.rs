//! Browser side of the viewer: the folder picker.
//!
//! The page holds a hidden `<input type="file" webkitdirectory>` with id
//! [`crate::files::PICKER_ID`]. The viewer's button clicks it; when the user
//! picks a folder, its files become `PickedFile`s read lazily with
//! `File.slice`.

use winit::event_loop::EventLoopProxy;

use super::ViewerEvent;
use super::tasks;
pub(crate) use crate::files::{on_folder_picked, open_folder_picker};

/// Mounts whatever folder the user picks.
pub(super) fn install_folder_picker(proxy: EventLoopProxy<ViewerEvent>) {
    on_folder_picked(move |files| {
        let proxy = proxy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let result = tasks::mount(files).await;
            let _ = proxy.send_event(ViewerEvent::Task(result));
        });
    });
}
