//! Two original squads, no buildings. See docs/game/mod-packages.md.
#[cfg(not(target_arch = "wasm32"))]
#[path = "../common/demo.rs"]
mod demo;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (out, map) = demo::layout(include_str!("narrows.lua"), 10, 2, 80)?;
    demo::write(
        out,
        &[
            ("mod.json", include_bytes!("content/mod.json")),
            ("duel.jsonc", include_bytes!("content/duel.jsonc")),
            ("charge.lua", include_bytes!("content/charge.lua")),
            ("narrows.map", &map),
        ],
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {}
