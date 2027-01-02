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
pub use lua::check_script;
pub use palette::Palette;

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

/// All public inputs to one invocation besides the source. Never a match seed.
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
    generate_script(recipe, lua::Script::Plain(source), palette)
}

/// Run a generator linked with its declared modules under the `=generator`
/// label. Each sample has a fresh VM and retains only its map and bounded logs.
pub fn generate_linked_with_logs(
    recipe: Recipe,
    linked: &glasnost_lua::Linked,
    palette: &Palette,
) -> Result<(Vec<u8>, Vec<String>), String> {
    generate_script(recipe, lua::Script::Linked(linked), palette)
}

fn generate_script(
    recipe: Recipe,
    script: lua::Script<'_>,
    palette: &Palette,
) -> Result<(Vec<u8>, Vec<String>), String> {
    recipe.validate()?;
    if palette.theater != recipe.theater {
        return Err("The map needs a different theater".into());
    }
    let (field, logs) = lua::draw_with_logs(recipe, script, palette)?;
    Ok((writer::encode(&field, palette), logs))
}

#[cfg(test)]
mod tests;
