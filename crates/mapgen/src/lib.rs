//! Original skirmish maps generated before a game starts. Lua submits drawing
//! operations, the host checks the resulting landscape, then the writer uses
//! the mounted game's tiles and resource definitions to make an ordinary map.
//! See docs/dev/lua-mapgen.md for the author contract.

mod field;
mod lua;
mod palette;
mod writer;

pub use glasnost_lua::SOURCE_LIMIT;
use glasnost_map::Theater;
use glasnost_sim::mod_options::ModOptions;
pub use lua::check_script;
pub use palette::Palette;
pub use writer::{PreviewRole, PreviewRoles};

/// Minimum supported public Lua contract, independent of AI scripts and saved games.
pub const VERSION: i32 = 1;
/// Highest supported public Lua contract.
pub const MAX_VERSION: i32 = 2;
/// Square theater sizes offered by the picker.
pub const SIZES: [i32; 2] = [80, 104];
/// Player counts offered by the bundled designs.
pub const STARTS: [u8; 3] = [2, 4, 8];
/// Theaters with both land and water in the supported packs.
pub const THEATERS: [Theater; 2] = [Theater::Temperate, Theater::Snow];

/// Pack presented to the script. Tile and overlay indices always come from
/// the actual mount. This choice only affects the script and menu ordering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pack {
    /// An installed copy of Yuri's Revenge.
    Yuri,
    /// Glasnost's own pack.
    Free,
}

impl Pack {
    /// The Free Pack's three original factions each have a signature country.
    pub fn from_countries(countries: &[String]) -> Self {
        if ["Averne", "Dravik", "Lithe"]
            .iter()
            .all(|n| countries.iter().any(|c| c.eq_ignore_ascii_case(n)))
        {
            Self::Free
        } else {
            Self::Yuri
        }
    }

    /// The script identifier.
    pub fn id(self) -> &'static str {
        match self {
            Self::Yuri => "yr",
            Self::Free => "free",
        }
    }
}

/// A script shipped in both clients. All four can run in either pack.
#[derive(Clone, Copy, Debug)]
pub struct Generator {
    /// Menu title.
    pub name: &'static str,
    /// How this battlefield plays.
    pub description: &'static str,
    /// Lua source exactly as shipped.
    pub source: &'static str,
}

const SWITCHYARD: Generator = Generator {
    name: "Switchyard",
    description: "Mirrored canals. Race to hold the crossings and the central gem island.",
    source: include_str!("../scripts/yr/switchyard.lua"),
};
const SHATTER_SEA: Generator = Generator {
    name: "Shatter Sea",
    description: "Chaotic coastlines. Scout broken channels and claim scattered gem islands.",
    source: include_str!("../scripts/yr/shatter-sea.lua"),
};
const TIDAL_LOOM: Generator = Generator {
    name: "Tidal Loom",
    description: "Rotational symmetry. Follow the spokes into a contested gem court.",
    source: include_str!("../scripts/free/tidal-loom.lua"),
};
const WILD_BLOOM: Generator = Generator {
    name: "Wild Bloom",
    description: "Chaotic wetlands. Hunt for rich veins along winding paths between pools.",
    source: include_str!("../scripts/free/wild-bloom.lua"),
};

/// The pack's pair first, followed by the other pair.
pub fn generators(pack: Pack) -> [Generator; 4] {
    match pack {
        Pack::Yuri => [SWITCHYARD, SHATTER_SEA, TIDAL_LOOM, WILD_BLOOM],
        Pack::Free => [TIDAL_LOOM, WILD_BLOOM, SWITCHYARD, SHATTER_SEA],
    }
}

/// Generation settings independent of the source and mod options. Never a match seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recipe {
    /// Content pack.
    pub pack: Pack,
    /// Private generation seed.
    pub seed: u32,
    /// Number of start positions, 2 through 8.
    pub players: u8,
    /// Map width and height in cells, one of [SIZES].
    pub size: i32,
    /// Terrain artwork, one of [THEATERS].
    pub theater: Theater,
}

impl Recipe {
    fn radius(self) -> i32 {
        // Keep the entire playable diamond inside the usable footprint, with
        // a water rim. No extra ground on the long side of a staggered row.
        self.size - 12
    }

    fn validate(self) -> Result<(), String> {
        if !(2..=8).contains(&self.players)
            || !SIZES.contains(&self.size)
            || !THEATERS.contains(&self.theater)
        {
            return Err("Unsupported map size, theater or start count".into());
        }
        Ok(())
    }
}

/// Validated lowercase slug identifying a custom biome (1-48 ASCII lowercase
/// letters, digits, dots, underscores or hyphens starting with a letter or digit).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BiomeSlug(String);

impl BiomeSlug {
    /// Parse and validate a biome slug.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let bytes = raw.as_bytes();
        if !(1..=48).contains(&bytes.len())
            || !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
            || !bytes[1..].iter().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            })
        {
            return Err(
                "biome slug must use 1-48 lowercase letters, digits, dots, underscores or hyphens starting with a letter or digit"
                    .into(),
            );
        }
        Ok(Self(raw.to_owned()))
    }

    /// Borrow the validated slug string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for BiomeSlug {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for BiomeSlug {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Complete result of running a map generator, keeping presentation-only biome
/// metadata strictly separate from the deterministic `.map` bytes.
#[derive(Clone, Debug)]
pub struct GeneratedMap {
    /// Encoded `.map` file bytes (100% independent of `biome` and `logs`).
    pub bytes: Vec<u8>,
    /// Local picker metadata only. Never encoded into the map or shared layout.
    pub preview_roles: PreviewRoles,
    /// Bounded developer log lines emitted via `map.log(...)`.
    pub logs: Vec<String>,
    /// Optional presentation-only biome slug declared via `map.biome(slug)`.
    pub biome: Option<BiomeSlug>,
}

/// Generate a complete map file. A failure never produces a partial map.
pub fn generate(recipe: Recipe, source: &str, palette: &Palette) -> Result<Vec<u8>, String> {
    generate_with_logs(recipe, source, palette).map(|(bytes, _)| bytes)
}

/// Generate a complete map file along with bounded developer log lines emitted
/// via `map.log(...)`. Logs never affect the generated map bytes.
pub fn generate_with_logs(
    recipe: Recipe,
    source: &str,
    palette: &Palette,
) -> Result<(Vec<u8>, Vec<String>), String> {
    generate_with_options(recipe, source, palette, &ModOptions::default())
}

/// Generate a map and bounded logs using the frozen match options. Both API
/// versions expose nonempty inputs as the read-only `map.options` table.
pub fn generate_with_options(
    recipe: Recipe,
    source: &str,
    palette: &Palette,
    options: &ModOptions,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let generated = generate_with_metadata_and_options(recipe, source, palette, true, options)?;
    Ok((generated.bytes, generated.logs))
}

/// Generate a complete map file along with developer logs and optional
/// presentation-only biome metadata.
///
/// Set `allow_biome_call` to `false` when running packaged mod generators
/// (which must bind biomes through `tilesets.json`'s `generator_bindings` in a
/// client-only cosmetic package rather than mutating the shared generator).
pub fn generate_with_metadata(
    recipe: Recipe,
    source: &str,
    palette: &Palette,
    allow_biome_call: bool,
) -> Result<GeneratedMap, String> {
    generate_with_metadata_and_options(
        recipe,
        source,
        palette,
        allow_biome_call,
        &ModOptions::default(),
    )
}

/// Generate the map, log and local biome preview with frozen match inputs.
pub fn generate_with_metadata_and_options(
    recipe: Recipe,
    source: &str,
    palette: &Palette,
    allow_biome_call: bool,
    options: &ModOptions,
) -> Result<GeneratedMap, String> {
    generate_script(
        recipe,
        lua::Script::Plain(source),
        palette,
        allow_biome_call,
        options,
    )
}

/// Generate a packaged map from linked Lua. A biome binding belongs
/// to the local tileset even when the caller uses imported helpers.
pub fn generate_linked_with_metadata(
    recipe: Recipe,
    linked: &glasnost_lua::Linked,
    palette: &Palette,
) -> Result<GeneratedMap, String> {
    generate_linked_with_options(recipe, linked, palette, &ModOptions::default())
}

/// Linked generators get the same read-only options and packaged biome policy.
pub fn generate_linked_with_options(
    recipe: Recipe,
    linked: &glasnost_lua::Linked,
    palette: &Palette,
    options: &ModOptions,
) -> Result<GeneratedMap, String> {
    generate_script(recipe, lua::Script::Linked(linked), palette, false, options)
}

fn generate_script(
    recipe: Recipe,
    source: lua::Script<'_>,
    palette: &Palette,
    allow_biome_call: bool,
    options: &ModOptions,
) -> Result<GeneratedMap, String> {
    recipe.validate()?;
    if palette.theater != recipe.theater {
        return Err("The map needs a different theater".into());
    }
    let (field, logs, biome) =
        lua::draw_with_metadata(recipe, source, palette, allow_biome_call, options)?;
    let (bytes, preview_roles) = writer::encode(&field, palette);
    Ok(GeneratedMap {
        bytes,
        preview_roles,
        logs,
        biome,
    })
}

#[cfg(test)]
mod tests;
