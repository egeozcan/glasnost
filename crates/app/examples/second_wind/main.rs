//! A conditional ability for both squads in Frost and Ember.
#[cfg(not(target_arch = "wasm32"))]
#[path = "../common/demo.rs"]
mod demo;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (out, map) = demo::layout(include_str!("../frost_and_ember/narrows.lua"), 10, 2, 80)?;
    demo::write(
        out,
        &[
            ("mod.json", include_bytes!("content/mod.json")),
            (
                "duel.jsonc",
                include_bytes!("../frost_and_ember/content/duel.jsonc"),
            ),
            (
                "charge.lua",
                include_bytes!("../frost_and_ember/content/charge.lua"),
            ),
            ("narrows.map", &map),
            ("wind.lua", include_bytes!("content/wind.lua")),
        ],
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {}
