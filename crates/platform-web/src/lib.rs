//! Browser entry point, built for `wasm32-unknown-unknown` and bound with
//! `wasm-bindgen` (see docs/web.md).
//!
//! **Milestone M0**: starts the palette-quad demo. The `backend` query
//! parameter (`?backend=webgl2` or `?backend=webgpu`) overrides the runtime
//! choice; the default picks WebGPU where the browser offers it and WebGL2
//! otherwise. **M1**: `?mode=viewer` starts the asset viewer with its
//! folder picker. **M5b**: `?mode=game` starts the game client (menu,
//! skirmish setup, a game against the AI, end screen) with the same folder
//! picker. **M9 N3**: the game client's multiplayer screen reaches a relay
//! through the browser's WebSocket ([`socket`]); `?relay=ws://HOST:PORT/`
//! fills its relay address. **M9 N7**: network games also try direct
//! links between the peers through the browser's `RTCPeerConnection`
//! ([`rtc`]); `?direct=off` keeps a game on the relay only, and
//! `?ice=URL[ URL…]` names STUN or TURN servers (none by default).
//!
//! The page's entry point is the default feature `start`; without it (the
//! soak's wasm client, `glasnost-headless-web`, M9 N6) the crate is only its
//! WebSocket link and its report download.
//!
//! On native targets this crate is only its browser-free bookkeeping
//! ([`described`], [`queue`]), so that the whole workspace builds and tests with plain
//! `cargo`.

#[cfg(all(target_arch = "wasm32", feature = "start"))]
mod browser;
pub mod described;
#[cfg(target_arch = "wasm32")]
pub mod download;
#[cfg(all(target_arch = "wasm32", feature = "start"))]
mod mod_fetch;
#[cfg(all(target_arch = "wasm32", feature = "start"))]
mod mod_store;
pub mod queue;
#[cfg(target_arch = "wasm32")]
pub mod rtc;
#[cfg(target_arch = "wasm32")]
pub mod socket;

/// The game's way to open direct links, given whether this browser has
/// WebRTC: the page passes `rtc::available()` and `rtc::open`. Without
/// WebRTC there are none, so the game declines its peers' offers (as
/// `glasnost-headless-web` does under node) instead of opening attempts
/// that close at once and retry all game.
// design: net (#503)
pub fn direct_links<T>(available: bool, open: T) -> Option<T> {
    available.then_some(open)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #503: a browser without WebRTC makes no direct links at all, so the
    /// game declines the peers' offers instead of failing every attempt.
    #[test]
    fn a_browser_without_webrtc_makes_no_direct_links() {
        assert_eq!(direct_links(true, 7), Some(7));
        assert_eq!(direct_links(false, 7), None);
    }
}

#[cfg(all(target_arch = "wasm32", feature = "start"))]
mod rules;

#[cfg(all(target_arch = "wasm32", feature = "start"))]
mod web {
    #[cfg(feature = "viewer")]
    use glasnost_app::ViewerOptions;
    use glasnost_app::{DemoOptions, GameOptions, Status};
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(start)]
    pub fn start() {
        console_error_panic_hook::set_once();
        let _ = console_log::init_with_level(log::Level::Info);

        let search = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        let params = web_sys::UrlSearchParams::new_with_str(&search).ok();
        let param = |name: &str| {
            params
                .as_ref()
                .and_then(|p| p.get(name))
                .unwrap_or_default()
        };
        let backend = param("backend");
        let backend = match backend.parse() {
            Ok(b) => b,
            Err(e) => {
                Status::Error(e).publish();
                return;
            }
        };
        let has_remote_mod = params
            .as_ref()
            .is_some_and(|p| p.has("mod") || p.has("sha256") || p.has("catalog"));
        let raw_mode = param("mode");
        let raw_bench = param("bench");
        let rules = param("rules");
        if has_remote_mod
            && (raw_mode == "viewer"
                || raw_mode == "probe"
                || !raw_bench.is_empty()
                || !rules.is_empty())
        {
            Status::Error(
                "Remote mod/catalog parameters require game mode without ?bench= or ?rules=pick."
                    .into(),
            )
            .publish();
            return;
        }
        let mode = if raw_mode.is_empty() && has_remote_mod {
            "game".to_owned()
        } else {
            raw_mode
        };
        // The browser lane's page for `rtc::rtc_probe`: nothing runs.
        if mode == "probe" {
            return;
        }
        // `?bench=SPEC` runs the performance benchmark (M8 step C4) once
        // the game folder is picked.
        let bench = match Some(raw_bench).filter(|b| !b.is_empty()) {
            Some(spec) => match glasnost_app::game::bench::BenchOptions::parse(&spec) {
                Ok(b) => Some(b),
                Err(e) => {
                    Status::Error(e).publish();
                    return;
                }
            },
            None => None,
        };
        if !rules.is_empty() && (rules != "pick" || mode != "game" || bench.is_some()) {
            Status::Error("Use ?rules=pick in game mode without a benchmark.".into()).publish();
            return;
        }
        let result = if mode == "game" {
            let web_mod_store =
                (rules.is_empty() && bench.is_none()).then_some(crate::mod_store::store());
            let page_origin_path = web_sys::window().and_then(|w| {
                let loc = w.location();
                let origin = loc.origin().ok()?;
                let path = loc.pathname().ok()?;
                Some(format!("{origin}{path}"))
            });
            let startup_remote = if has_remote_mod {
                glasnost_app::game::mod_url::parse_startup_params(
                    &search,
                    page_origin_path.as_deref(),
                )
            } else {
                Default::default()
            };
            let default_catalog_url = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.body())
                .and_then(|b| b.get_attribute("data-glasnost-catalog"))
                .filter(|s| !s.trim().is_empty());
            let options = GameOptions {
                backend,
                game_dir: None,
                exit_after_frames: None,
                relay: Some(param("relay")).filter(|r| !r.is_empty()),
                connect: Some(crate::socket::connect),
                browser_rooms: (param("direct") != "off" && crate::rtc::available()).then(|| {
                    glasnost_app::game::link::BrowserRooms {
                        connect: crate::browser::connect,
                        invited: web_sys::window()
                            .and_then(|w| w.location().hash().ok())
                            .is_some_and(|h| h.starts_with("#invite=")),
                    }
                }),
                direct: crate::direct_links::<glasnost_app::game::direct::OpenPairFn>(
                    crate::rtc::available(),
                    crate::rtc::open,
                ),
                relay_only: param("direct") == "off",
                ice: Some(param("ice")).filter(|i| !i.trim().is_empty()),
                report: Some(crate::download::save),
                test: None,
                bench,
                // `?probe=1`: the browser check of touch scrolling reads the view.
                probe: param("probe") == "1",
                // design: #439 (dummy mode from the setup screen only on the web)
                dummy: false,
                rule_files: Default::default(),
                lua_ai: None,
                lua_map: None,
                mod_package: None,
                default_catalog_url,
                startup_mod_link: startup_remote.mod_link,
                startup_catalog_url: startup_remote.catalog_url,
                web_mod_store,
                web_mod_fetch: Some(crate::mod_fetch::fetcher()),
            };
            if rules == "pick" {
                wasm_bindgen_futures::spawn_local(crate::rules::launch(options));
                return;
            }
            glasnost_app::run_game(options)
        } else if mode == "viewer" {
            #[cfg(feature = "viewer")]
            {
                glasnost_app::run_viewer(ViewerOptions {
                    backend,
                    game_dir: None,
                    exit_after_frames: None,
                    // `?mode=viewer&map=NAME` opens the map viewer once an install is picked.
                    open_map: Some(param("map")).filter(|m| !m.is_empty()),
                })
            }
            #[cfg(not(feature = "viewer"))]
            {
                Status::Error("the asset viewer is not included in this build".into()).publish();
                return;
            }
        } else {
            glasnost_app::run_demo(DemoOptions {
                backend,
                exit_after_frames: None,
            })
        };
        if let Err(e) = result {
            Status::Error(e.to_string()).publish();
        }
    }
}
