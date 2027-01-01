//! Browser IndexedDB bridge for persisting the local mod library and profiles.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;

use glasnost_app::game::mod_package::{LOCAL_MAX_BYTES, LOCAL_MAX_MODS, MAX_BYTES};
use glasnost_app::game::mod_store::{
    ArchiveBytes, MAX_STATE_BYTES, RawPersisted, VerifiedCallback, WebModStore, valid_sha256,
};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen(raw_module = "./mod-store.js")]
extern "C" {
    #[wasm_bindgen(js_name = load)]
    fn idb_load() -> js_sys::Promise;

    #[wasm_bindgen(js_name = save)]
    fn idb_save(
        state_json: &str,
        zip_keys: js_sys::Array,
        zip_blobs: js_sys::Array,
        keep_keys: js_sys::Array,
    ) -> js_sys::Promise;
}

thread_local! {
    /// Content-addressed ZIP digests verified by hydration or confirmed saved in IndexedDB.
    static STORED_KEYS: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    /// Monotonic counter incremented on each save so stale completions never poison `STORED_KEYS`.
    static SAVE_GEN: Cell<u64> = const { Cell::new(0) };
    /// Monotonic counter incremented on each load so stale hydrations never poison `STORED_KEYS`.
    static LOAD_GEN: Cell<u64> = const { Cell::new(0) };
}

/// Returns the browser IndexedDB persistence hooks for [`glasnost_app::GameOptions`].
pub(crate) fn store() -> WebModStore {
    WebModStore { load, save }
}

fn load() -> Pin<Box<dyn Future<Output = Result<Option<RawPersisted>, String>>>> {
    Box::pin(async {
        let load_gen = LOAD_GEN.with(|g| {
            let next = g.get().wrapping_add(1);
            g.set(next);
            next
        });
        let save_gen = SAVE_GEN.with(Cell::get);
        let value = JsFuture::from(idb_load())
            .await
            .map_err(|e| format!("{e:?}"))?;
        if value.is_null() || value.is_undefined() {
            if SAVE_GEN.with(Cell::get) == save_gen && LOAD_GEN.with(Cell::get) == load_gen {
                STORED_KEYS.with(|stored| stored.borrow_mut().clear());
            }
            return Ok(None);
        }
        if let Ok(err_val) = js_sys::Reflect::get(&value, &JsValue::from_str("error"))
            && let Some(err_msg) = err_val.as_string()
        {
            return Err(err_msg);
        }
        let state_val = js_sys::Reflect::get(&value, &JsValue::from_str("state"))
            .map_err(|e| format!("{e:?}"))?;
        let state_js: js_sys::JsString = state_val
            .dyn_into()
            .map_err(|_| "missing state string from IndexedDB".to_owned())?;
        if state_js.length() as usize > MAX_STATE_BYTES {
            return Err("persisted mod metadata exceeds size limit".into());
        }
        let state_json: String = state_js.into();
        if state_json.len() > MAX_STATE_BYTES {
            return Err("persisted mod metadata exceeds size limit".into());
        }
        let keys_val = js_sys::Reflect::get(&value, &JsValue::from_str("zipKeys"))
            .map_err(|e| format!("{e:?}"))?;
        let blobs_val = js_sys::Reflect::get(&value, &JsValue::from_str("zipBlobs"))
            .map_err(|e| format!("{e:?}"))?;
        let keys = js_sys::Array::from(&keys_val);
        let blobs = js_sys::Array::from(&blobs_val);
        if keys.length() as usize > LOCAL_MAX_MODS || blobs.length() as usize > LOCAL_MAX_MODS {
            return Err("persisted mod list exceeds local mod limit".into());
        }
        let len = keys.length().min(blobs.length());
        let mut zips = Vec::with_capacity(len as usize);
        let mut total_bytes = 0usize;
        for i in 0..len {
            let Ok(sha_js) = keys.get(i).dyn_into::<js_sys::JsString>() else {
                continue;
            };
            if sha_js.length() != 64 {
                continue;
            }
            let sha: String = sha_js.into();
            if !valid_sha256(&sha) {
                continue;
            }
            let Ok(arr) = blobs.get(i).dyn_into::<js_sys::Uint8Array>() else {
                continue;
            };
            let byte_len = arr.byte_length() as usize;
            if byte_len > MAX_BYTES {
                continue;
            }
            if total_bytes.saturating_add(byte_len) > LOCAL_MAX_BYTES {
                continue;
            }
            total_bytes += byte_len;
            zips.push((sha, arr.to_vec().into()));
        }
        // Never trust unverified IndexedDB keys; only hydrate_raw's on_verified or save() populates them.
        if SAVE_GEN.with(Cell::get) == save_gen && LOAD_GEN.with(Cell::get) == load_gen {
            STORED_KEYS.with(|stored| stored.borrow_mut().clear());
        }
        let on_verified: VerifiedCallback = Box::new(move |verified: &[String]| {
            if SAVE_GEN.with(Cell::get) == save_gen && LOAD_GEN.with(Cell::get) == load_gen {
                STORED_KEYS.with(|stored| {
                    let mut set = stored.borrow_mut();
                    set.clear();
                    for sha in verified {
                        if valid_sha256(sha) {
                            set.insert(sha.clone());
                        }
                    }
                });
            }
        });
        Ok(Some(RawPersisted {
            state_json,
            zips,
            on_verified: Some(on_verified),
        }))
    })
}

fn build_save_payload(
    zips: &[(String, ArchiveBytes)],
    send_all: bool,
) -> (js_sys::Array, js_sys::Array, Vec<String>) {
    let zip_keys = js_sys::Array::new();
    let zip_blobs = js_sys::Array::new();
    let mut sent_keys = Vec::new();
    for (sha, bytes) in zips {
        if !valid_sha256(sha) || bytes.len() > MAX_BYTES {
            continue;
        }
        if !send_all && STORED_KEYS.with(|stored| stored.borrow().contains(sha)) {
            continue;
        }
        zip_keys.push(&JsValue::from_str(sha));
        // Uint8Array::from copies into a JS-owned buffer safe across awaits.
        zip_blobs.push(&js_sys::Uint8Array::from(bytes.as_ref()).into());
        sent_keys.push(sha.clone());
    }
    (zip_keys, zip_blobs, sent_keys)
}

fn js_keep_keys(keep_set: &BTreeSet<String>) -> js_sys::Array {
    let keep_keys = js_sys::Array::new();
    for sha in keep_set {
        keep_keys.push(&JsValue::from_str(sha));
    }
    keep_keys
}

fn save(
    state_json: String,
    zips: Vec<(String, ArchiveBytes)>,
    keep: Vec<String>,
) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
    Box::pin(async move {
        let my_gen = SAVE_GEN.with(|g| {
            let next = g.get().wrapping_add(1);
            g.set(next);
            next
        });
        let keep_set: BTreeSet<String> = keep.into_iter().filter(|k| valid_sha256(k)).collect();
        // Prune removed keys before awaiting so a concurrent re-add never skips sending bytes.
        STORED_KEYS.with(|stored| stored.borrow_mut().retain(|k| keep_set.contains(k)));
        let (zip_keys, zip_blobs, sent_keys) = build_save_payload(&zips, false);
        let status = JsFuture::from(idb_save(
            &state_json,
            zip_keys,
            zip_blobs,
            js_keep_keys(&keep_set),
        ))
        .await
        .map_err(|e| format!("{e:?}"))?;
        let (status, sent_keys) = if status.as_string().as_deref() == Some("missing") {
            // A newer save already supersedes this aborted write; do not overwrite it.
            if SAVE_GEN.with(Cell::get) != my_gen {
                return Ok(());
            }
            STORED_KEYS.with(|stored| stored.borrow_mut().clear());
            let (retry_keys, retry_blobs, retry_sent) = build_save_payload(&zips, true);
            let retry_status = JsFuture::from(idb_save(
                &state_json,
                retry_keys,
                retry_blobs,
                js_keep_keys(&keep_set),
            ))
            .await
            .map_err(|e| format!("{e:?}"))?;
            (retry_status, retry_sent)
        } else {
            (status, sent_keys)
        };
        match status.as_string().as_deref() {
            Some("ok") => {
                if SAVE_GEN.with(Cell::get) == my_gen {
                    STORED_KEYS.with(|stored| {
                        let mut set = stored.borrow_mut();
                        set.extend(sent_keys);
                        set.retain(|k| keep_set.contains(k));
                    });
                }
                Ok(())
            }
            Some("conflict") => Err(
                "Saved mod list changed in another tab. Reload the page to sync before saving."
                    .into(),
            ),
            _ => Err("IndexedDB write failed or quota exceeded".into()),
        }
    })
}
