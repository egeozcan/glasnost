//! One source of truth for the map, the preview and the numbered markers.

use std::fmt::Write as _;

use glasnost_convert::map::{
    synth::{MapText, Record, overlay_stream, record_bytes},
    to_vfs_theater,
};
use glasnost_map::{CellXY, Footprint, NO_OVERLAY, Theater};

use crate::{
    Palette,
    field::{Field, Material},
};

const DEEP: [u8; 3] = [22, 61, 93];

/// Classifiable ground visible in a locally generated picker preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewRole {
    /// Open ground, including materials that fell back to the clear tile.
    Clear,
    /// Rough ground.
    Rough,
    /// Sand.
    Sand,
    /// Grass.
    Green,
    /// Paving.
    Road,
    /// Water, including shallows.
    Water,
    /// A slope with a resolved ramp tile.
    Ramp,
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    role: Option<PreviewRole>,
    rgb: [u8; 3],
}

/// Local sidecar for the generated RGB preview. Each projected pixel has
/// one quarter from a diamond edge and three quarters from its neighbour.
/// Missing contributions at the map boundary retain the background colour.
#[derive(Clone, Debug)]
pub struct PreviewRoles(Vec<[Sample; 2]>);

impl PreviewRoles {
    /// Remap a freshly decoded preview, retaining the exact original RGB for
    /// unclassified contributions and roles without overrides.
    pub fn remap(&self, rgb: &mut [u8], color: impl Fn(PreviewRole) -> Option<[u8; 3]>) {
        let (pixels, tail) = rgb.as_chunks_mut::<3>();
        if !tail.is_empty() || pixels.len() != self.0.len() {
            return;
        }
        for (pixel, samples) in pixels.iter_mut().zip(&self.0) {
            let [edge, center] = samples.map(|s| s.role.and_then(&color).unwrap_or(s.rgb));
            *pixel = [0, 1, 2].map(|i| ((u16::from(edge[i]) + 3 * u16::from(center[i])) / 4) as u8);
        }
    }
}

fn colour(field: &Field, p: CellXY, material: Material) -> [u8; 3] {
    use Material::*;
    let snow = field.recipe.theater == Theater::Snow;
    match material {
        Water => {
            let shore = [(0, 1), (0, -1), (1, 0), (-1, 0)]
                .into_iter()
                .any(|(x, y)| field.get(CellXY::new(p.x + x, p.y + y)) != Water);
            if shore { [67, 161, 185] } else { DEEP }
        }
        Ore(d) => [255, 164 + 6 * d, 39],
        Gems(d) => [246, 78 + 5 * d, 229],
        Pave => [131, 135, 141],
        Rough => {
            if snow {
                [115, 131, 136]
            } else {
                [117, 91, 62]
            }
        }
        Green => {
            if snow {
                [130, 173, 165]
            } else {
                [54, 113, 78]
            }
        }
        Sand => {
            if snow {
                [183, 197, 194]
            } else {
                [211, 183, 122]
            }
        }
        Clear => {
            if snow {
                [221, 231, 234]
            } else {
                [146, 162, 100]
            }
        }
    }
}

// spec: S-0009 claims 7, 12, 13, 24 and 25. Only validated numeric values
// and enum names enter the file. The script never contributes INI text.
pub(super) fn encode(field: &Field, palette: &Palette) -> (Vec<u8>, PreviewRoles) {
    let n = field.recipe.size;
    // spec: S-0009 claim 4. LocalSize spans an even number of screen
    // half-rows and an odd number of half-columns. Centre the entire
    // canvas and three cells of water on every side. The one staggered
    // half-row left at the bottom contains only water.
    let inset = 4;
    let span = n - 2 * inset;
    let local = [inset, inset, span, span - 1];
    let fp = Footprint::new(n, n, local);
    let (pw, ph) = (4 * n, 2 * n);
    let mut preview = DEEP.map(|c| i16::from(c) * 4).repeat((pw * ph) as usize);
    let mut roles = PreviewRoles(vec![
        [Sample {
            role: None,
            rgb: DEEP
        }; 2];
        (pw * ph) as usize
    ]);
    let mut records = Vec::with_capacity(fp.legal_count() as usize + 1);
    let (mut types, mut stages) = (Vec::new(), Vec::new());
    for cell in fp.visiting_order(false) {
        let p = CellXY::new(cell.x - n, cell.y - n);
        let material = field.get(p);
        let level = field.level(p);
        let shape = field.ramp_shape(p);
        let ramp = palette.ramp(shape);
        let tile = ramp.unwrap_or_else(|| palette.tile(material));
        records.push(Record {
            x: cell.x as u16,
            y: cell.y as u16,
            tile,
            sub_tile: 0,
            level,
            ice: 0,
        });
        let shown = match material {
            Material::Ore(d) | Material::Gems(d) => {
                let run = if matches!(material, Material::Ore(_)) {
                    &palette.ore
                } else {
                    &palette.gems
                };
                // The variant is invariant under reflection and quarter turns.
                let variant = (p.x * p.x + p.y * p.y) as usize % run.len();
                types.push((cell.x as usize, cell.y as usize, run[variant]));
                stages.push((cell.x as usize, cell.y as usize, d));
                material
            }
            _ if tile == palette.clear => Material::Clear,
            _ => material,
        };
        // A projected cell covers a 4x2 diamond. Blend its two edges at
        // actual pixel coverage to avoid sawtooth canals at picker scale.
        let (px, py) = (2 * (n + p.x - p.y), n + p.x + p.y);
        let mut rgb = colour(field, p, shown);
        let mut role = match shown {
            Material::Ore(_) | Material::Gems(_) => None,
            _ if ramp.is_some() => Some(PreviewRole::Ramp),
            Material::Water => Some(PreviewRole::Water),
            Material::Pave => Some(PreviewRole::Road),
            Material::Rough => Some(PreviewRole::Rough),
            Material::Green => Some(PreviewRole::Green),
            Material::Sand => Some(PreviewRole::Sand),
            Material::Clear => Some(PreviewRole::Clear),
        };
        if field.is_structure_cell(p) {
            rgb = [214, 198, 128];
            role = None;
        } else if !palette.trees.is_empty() && field.trees.contains_key(&p) {
            rgb = rgb.map(|c| ((u16::from(c) * 3) / 5) as u8);
            role = None;
        } else if level > 0 && shown != Material::Water {
            let boost = level.saturating_mul(7);
            rgb = rgb.map(|c| c.saturating_add(boost));
        }
        for y in py - 1..(py + 1).min(ph) {
            for (dx, weight) in [(-2, 1), (-1, 3), (0, 3), (1, 1)] {
                let i = (3 * (y * pw + px + dx)) as usize;
                roles.0[i / 3][usize::from(weight == 3)] = Sample { role, rgb };
                for k in 0..3 {
                    preview[i + k] += weight * (i16::from(rgb[k]) - i16::from(DEEP[k]));
                }
            }
        }
    }
    records.push(Record {
        x: 0,
        y: 0,
        tile: 0,
        sub_tile: 0,
        level: 0,
        ice: 0,
    });

    let players = field.starts.len();
    let mut ini = format!(
        "[Basic]\nName=Generated {}\nNewINIFormat=4\nMinPlayers=2\nMaxPlayers={players}\nGameMode=standard\nMultiplayerOnly=1\nTiberiumGrowthEnabled=yes\n\
         [Map]\nSize=0,0,{n},{n}\nLocalSize={},{},{},{}\nTheater={}\n[Waypoints]\n",
        field.recipe.seed,
        local[0],
        local[1],
        local[2],
        local[3],
        to_vfs_theater(field.recipe.theater).identifier(),
    );
    for (i, p) in field.starts.iter().enumerate() {
        let _ = writeln!(ini, "{i}={}", (n + p.x) + 1000 * (n + p.y));
    }
    let extent = 2 * n;
    let _ = writeln!(
        ini,
        "[Header]\nNumberStartingPoints={players}\nStartX=0\nStartY=0\nWidth={extent}\nHeight={extent}"
    );
    for (i, p) in field.starts.iter().enumerate() {
        let _ = writeln!(ini, "Waypoint{}={},{}", i + 1, n + p.x - p.y, n + p.x + p.y);
    }
    if !field.trees.is_empty() && !palette.trees.is_empty() {
        ini += "[Terrain]\n";
        for (&p, &variant) in &field.trees {
            let idx = (variant - 1) as usize % palette.trees.len();
            let id = &palette.trees[idx];
            let _ = writeln!(ini, "{}={id}", (n + p.x) + 1000 * (n + p.y));
        }
    }
    if !field.structures.is_empty()
        && let Some(owner) = palette.neutral_house.as_deref()
    {
        ini += "[Structures]\n";
        for (i, s) in field.structures.iter().enumerate() {
            let _ = writeln!(
                ini,
                "{i}={owner},{},256,{},{},64,None,0,0,1,0,0,None,None,None,0,0",
                s.id,
                n + s.pos.x,
                n + s.pos.y
            );
        }
    }
    let _ = writeln!(ini, "[Preview]\nSize=0,0,{pw},{ph}");
    let bytes = MapText {
        ini,
        terrain: Some(record_bytes(&records)),
        overlay: Some(overlay_stream(NO_OVERLAY, &types)),
        overlay_data: Some(overlay_stream(0, &stages)),
        preview: Some(preview.into_iter().map(|v| (v / 4) as u8).collect()),
    }
    .text()
    .into_bytes();
    (bytes, roles)
}
