//! Build Signal Reach or four independent, two-file mods for the Free Pack.
//! See docs/game/mod-packages.md. No install archives enter the ZIPs.

#[cfg(not(target_arch = "wasm32"))]
#[path = "../common/demo.rs"]
mod demo;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let design = include_str!("content/crosscurrent.lua");
    let generator = ("crosscurrent.lua", design.as_bytes());
    let lookout = (
        "lookout.lua",
        include_bytes!("content/lookout.lua").as_slice(),
    );
    let funds = (
        "rules/setup.jsonc",
        include_bytes!("../../../../data/synthetic/user-rules/setup.jsonc").as_slice(),
    );

    let mut args = std::env::args_os().skip(1);
    let standalone = args.next().is_some_and(|a| a == "--standalone");
    let (seed, players, size) = (71, 4, 104);
    let (out, map) = if standalone {
        let (Some(base), Some(out), None) = (args.next(), args.next(), args.next()) else {
            return Err("expected --standalone FREE_PACK_FOLDER NEW_FOLDER".into());
        };
        (
            out.into(),
            demo::generate_layout(base.into(), design, seed, players, size)?,
        )
    } else {
        demo::layout(design, seed, players, size)?
    };
    let breakwater = ("maps/breakwater.map", map.as_slice());
    if standalone {
        std::fs::create_dir(&out)?;
        let parts: [(&str, &[u8], _); 4] = [
            (
                "Opening-Funds",
                include_bytes!("content/standalone/opening-funds.json"),
                funds,
            ),
            (
                "Lookout",
                include_bytes!("content/standalone/lookout.json"),
                lookout,
            ),
            (
                "Crosscurrent",
                include_bytes!("content/standalone/crosscurrent.json"),
                generator,
            ),
            (
                "Breakwater",
                include_bytes!("content/standalone/breakwater.json"),
                breakwater,
            ),
        ];
        for (name, manifest, input) in parts {
            demo::write(
                out.join(format!("{name}.zip")),
                &[("mod.json", manifest), input],
            )?;
        }
        return Ok(());
    }

    demo::write(
        out,
        &[
            ("mod.json", include_bytes!("content/mod.json")),
            funds,
            (
                "rules/lantern.jsonc",
                include_bytes!("content/rules/lantern.jsonc"),
            ),
            lookout,
            generator,
            breakwater,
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
