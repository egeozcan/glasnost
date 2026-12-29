//! Write one original, editable mod ZIP for the Free Pack. No install
//! archives are copied into the package. See docs/game/mod-packages.md.

#[cfg(not(target_arch = "wasm32"))]
#[path = "../common/demo.rs"]
mod demo;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let design = include_str!("content/crosscurrent.lua");
    let (out, map) = demo::layout(design, 71, 4, 104)?;
    demo::write(
        out,
        &[
            ("mod.json", include_bytes!("content/mod.json")),
            (
                "rules/setup.jsonc",
                include_bytes!("../../../../data/synthetic/user-rules/setup.jsonc"),
            ),
            (
                "rules/lantern.jsonc",
                include_bytes!("content/rules/lantern.jsonc"),
            ),
            ("lookout.lua", include_bytes!("content/lookout.lua")),
            ("crosscurrent.lua", design.as_bytes()),
            ("maps/breakwater.map", &map),
            (
                "glasnost-art/pack.json",
                include_bytes!("content/glasnost-art/pack.json"),
            ),
            (
                "glasnost-art/beacon.obj",
                include_bytes!("content/glasnost-art/beacon.obj"),
            ),
            (
                "glasnost-art/beacon.mtl",
                include_bytes!("content/glasnost-art/beacon.mtl"),
            ),
        ],
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {}
