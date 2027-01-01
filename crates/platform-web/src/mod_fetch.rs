//! Browser `fetch()` bridge for downloading remote mod catalog feeds and
//! digest-pinned mod archives (`web/mod-fetch.js`).

use glasnost_app::game::mod_fetch::{
    FetchError, FetchKind, FetchResponse, RemoteFetcher, WebFetchFuture,
};
use glasnost_app::game::mod_url::ValidatedUrl;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen(raw_module = "./mod-fetch.js")]
extern "C" {
    #[wasm_bindgen(js_name = fetchBytes)]
    fn js_fetch_bytes(
        id: f64,
        url: &str,
        max_bytes: f64,
        timeout_ms: u32,
        accept: &str,
    ) -> js_sys::Promise;

    #[wasm_bindgen(js_name = abortFetch)]
    fn js_abort_fetch(id: f64);
}

struct AbortOnDrop(Option<u64>);

impl AbortOnDrop {
    fn new(id: u64) -> Self {
        Self(Some(id))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(id) = self.0.take() {
            js_abort_fetch(id as f64);
        }
    }
}

/// Returns the browser `fetch()` transport hooks for [`glasnost_app::GameOptions`].
pub(crate) fn fetcher() -> RemoteFetcher {
    RemoteFetcher { fetch, abort }
}

fn abort(id: u64) {
    js_abort_fetch(id as f64);
}

fn fetch(id: u64, url: ValidatedUrl, kind: FetchKind) -> WebFetchFuture {
    Box::pin(async move {
        let mut guard = AbortOnDrop::new(id);
        let limit = kind.max_bytes();
        let res = JsFuture::from(js_fetch_bytes(
            id as f64,
            url.as_str(),
            limit as f64,
            kind.timeout_ms(),
            kind.accept(),
        ))
        .await;
        guard.disarm();
        let value = res.map_err(|e| FetchError::CorsOrNetwork(format!("{e:?}")))?;
        let ok = js_sys::Reflect::get(&value, &JsValue::from_str("ok"))
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if ok {
            let bytes_val = js_sys::Reflect::get(&value, &JsValue::from_str("bytes"))
                .map_err(|e| FetchError::Other(format!("{e:?}")))?;
            let arr: js_sys::Uint8Array = bytes_val.dyn_into().map_err(|_| {
                FetchError::Other("Missing response bytes from browser fetch.".into())
            })?;
            let len = arr.byte_length() as usize;
            if len > limit {
                return Err(FetchError::TooLarge { limit });
            }
            return Ok(FetchResponse {
                bytes: arr.to_vec().into(),
                url,
            });
        }
        let kind_str = js_sys::Reflect::get(&value, &JsValue::from_str("kind"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        let message = js_sys::Reflect::get(&value, &JsValue::from_str("message"))
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default();
        match kind_str.as_str() {
            "invalid_url" => Err(FetchError::InvalidUrl(message)),
            "redirect" => Err(FetchError::Redirect(
                "Redirects are not allowed for remote mod downloads; use the direct HTTPS URL."
                    .into(),
            )),
            "http" => {
                let status = js_sys::Reflect::get(&value, &JsValue::from_str("status"))
                    .ok()
                    .and_then(|v| v.as_f64())
                    .map(|n| n as u16)
                    .unwrap_or(0);
                Err(FetchError::HttpStatus(status))
            }
            "too_large" => Err(FetchError::TooLarge { limit }),
            "timeout" => Err(FetchError::Timeout),
            "cancelled" => Err(FetchError::Cancelled),
            "cors" | "cors_or_network" => Err(FetchError::CorsOrNetwork(message)),
            _ => Err(FetchError::Other(if message.is_empty() {
                "Remote download failed.".into()
            } else {
                message
            })),
        }
    })
}
