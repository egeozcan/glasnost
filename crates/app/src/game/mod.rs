//! The game client (milestone M5b): main menu, skirmish setup, the game
//! with its sidebar, and the end screen, drawn with our own interface
//! (`glasnost_ui`) through the 2D batch (`glasnost_render::batch2d`).
//!
//! - [`play`]: the running game's model without drawing (selection, tools,
//!   sidebar clicks, orders through `glasnost_ai::game::Game`).
//! - [`session`]: a game on a loaded map: camera, battlefield, radar,
//!   gestures and the interface's draw list.
//! - [`paint`]: draw lists to 2D-batch quads.
//! - [`client`]: the screens, pacing, sound and input without a window.
//! - [`install`]: the install's rules, maps and samples for the menus.
//! - [`link`]: the connection to a relay (M9 N3), native or from the web shell.
//! - [`pump`]: a network game's updates while its window draws no frames.
//! - [`report`]: where a desync report goes (M9 N4), a file or a download.
//! - [`name_tip`]: the name tip over the battlefield (S-0111 claims 20 to 26)
//!   and the timing, layout and look the sidebar's tips share with it.
//! - [`sidebar_tip`]: the sidebar's tips, their places and texts (S-0411
//!   claims 20 to 22).
//! - [`status_font`]: the game bitmap font for status text.
//! - [`strings`]: display texts from the string table (S-0004 claim 17).
//! - [`captions`]: captions for announcements (M8 step C3).
//! - [`bot`]: a person played by our AI over the relay (M9 N6, the soak).
//! - [`bench`]: the performance benchmark (M8 step C4).
//! - [`touch`]: touch gestures and touchpad swipes (our own addition).
//! - [`display`]: the display scale, view pixels to screen pixels (our own
//!   addition).

pub mod band;
pub mod bench;
pub mod bot;
pub mod brawl;
pub mod captions;
pub mod capture;
pub mod client;
pub mod cursor;
pub mod direct;
pub mod display;
pub mod install;
pub mod link;
pub mod mod_audio;
pub mod mod_catalog;
pub mod mod_fetch;
#[cfg(not(target_arch = "wasm32"))]
pub mod mod_fetch_native;
pub mod mod_package;
pub mod mod_store;
pub(crate) mod mod_tileset;
pub mod mod_url;
pub(crate) mod mod_vfx;
pub mod music_share;
pub mod name_tip;
#[cfg(not(target_arch = "wasm32"))]
mod native_jobs;
pub mod paint;
pub mod play;
pub mod pointing;
pub mod pump;
mod recording;
pub mod report;
#[cfg(not(target_arch = "wasm32"))]
pub mod rules_tool;
pub mod scroll;
pub mod session;
pub mod sidebar_art;
pub mod sidebar_tip;
pub mod status_font;
pub mod strings;
pub mod touch;
pub mod window;

pub use glasnost_convert::user_rules::RuleFiles;
pub use glasnost_net::desync::Perturb;
pub use window::{DrawLaps, DrawStats, GameOptions, GpuDraw, run_game};

/// Read a strategy explicitly selected on the command line, once, outside
/// the simulation. Install assets, maps and saved games never select files.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_lua_ai(path: &str) -> Result<glasnost_ai::lua::Program, String> {
    let text = lua_file(path, "strategy", glasnost_ai::lua::SOURCE_LIMIT)?;
    glasnost_ai::lua::Program::compile(&text)
}

/// Read an explicitly selected desktop map generator. A file error is
/// presented in the generator so the other maps are still playable.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_lua_map(path: &str) -> Result<String, String> {
    lua_file(path, "map", glasnost_mapgen::SOURCE_LIMIT)
}

#[cfg(not(target_arch = "wasm32"))]
fn lua_file(path: &str, kind: &str, limit: usize) -> Result<String, String> {
    use std::io::Read;

    let io = |e| format!("cannot read Lua {kind}: {e}");
    let info = std::fs::metadata(path).map_err(io)?;
    if !info.is_file() {
        return Err(format!("Lua {kind} must be a regular file"));
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .map_err(io)?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)
        .map_err(io)?;
    if text.len() > limit {
        return Err(format!("Lua source exceeds {limit} bytes"));
    }
    Ok(text)
}
