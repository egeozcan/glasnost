//! Cell-precise drawing in centre-relative isometric coordinates.
//! No pack-specific indices or simulation state enter the drawing API.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glasnost_map::{CellXY, Footprint};
use glasnost_sim::econ::resource::TOP_STAGE;

use crate::Recipe;

// Separate from VM fuel. A tiny loop can request many whole-map strokes.
const WORK_LIMIT: usize = 2_000_000;
pub(super) const BASE: i32 = 5;
const SPACING: i32 = 18;
pub(super) const MAX_ELEVATION: i32 = 8;
pub(super) const MAX_TREES: usize = 1024;
pub(super) const MAX_STRUCTURES: usize = 256;

// spec: S-0211 claim 8 (the six neighbour cells checked by the cliff-back rule)
const CLIFF_BACK_NEIGHBOURS: [(i32, i32); 6] = [(0, -1), (1, -1), (-1, 0), (-1, 1), (1, 1), (2, 2)];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Material {
    Clear,
    Rough,
    Sand,
    Green,
    Pave,
    Water,
    Ore(u8),
    Gems(u8),
}

impl Material {
    pub fn parse(name: &str, stage: Option<i32>) -> Result<Self, String> {
        if stage.is_some() && !matches!(name, "ore" | "gems") {
            return Err("only ore and gems accept a stage".into());
        }
        let stage = stage.unwrap_or(i32::from(TOP_STAGE));
        if !(0..=i32::from(TOP_STAGE)).contains(&stage) {
            return Err(format!("resource stage must be 0 to {TOP_STAGE}"));
        }
        Ok(match name {
            "clear" => Self::Clear,
            "rough" => Self::Rough,
            "sand" => Self::Sand,
            "green" => Self::Green,
            "pave" => Self::Pave,
            "water" => Self::Water,
            "ore" => Self::Ore(stage as u8),
            "gems" => Self::Gems(stage as u8),
            _ => return Err("unknown map material".into()),
        })
    }

    pub fn is_resource(self) -> bool {
        matches!(self, Self::Ore(_) | Self::Gems(_))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum StructureRole {
    Oil,
    Hospital,
    Airport,
    Bunker,
    Tech,
}

impl StructureRole {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "oil" => Ok(Self::Oil),
            "hospital" => Ok(Self::Hospital),
            "airport" => Ok(Self::Airport),
            "bunker" => Ok(Self::Bunker),
            "tech" => Ok(Self::Tech),
            _ => Err("unknown structure role".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oil => "oil",
            Self::Hospital => "hospital",
            Self::Airport => "airport",
            Self::Bunker => "bunker",
            Self::Tech => "tech",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PlacedStructure {
    pub pos: CellXY,
    pub role: StructureRole,
    pub id: String,
    pub foundation: (i32, i32),
}

pub(super) enum Brush {
    Cell,
    Disc(i32),
    Rect(CellXY),
    Line(CellXY, i32),
}

// Exact squared distance from a point to a closed line segment. Avoid
// direction-dependent rounding, including when a stroke is reflected.
fn on_line(p: CellXY, a: CellXY, b: CellXY, r: i32) -> bool {
    let (u, v) = (b.x - a.x, b.y - a.y);
    let (x, y) = (p.x - a.x, p.y - a.y);
    let along = x * u + y * v;
    let length2 = u * u + v * v;
    if along <= 0 {
        x * x + y * y <= r * r
    } else if along >= length2 {
        (p.x - b.x).pow(2) + (p.y - b.y).pow(2) <= r * r
    } else {
        i64::from(x * v - y * u).pow(2) <= i64::from(r * r) * i64::from(length2)
    }
}

pub(super) struct Field {
    pub recipe: Recipe,
    pub api_version: i32,
    pub starts: Vec<CellXY>,
    cells: Vec<Material>,
    levels: Vec<u8>,
    pub has_elevation: bool,
    pub ramp_mask: u16,
    pub trees: BTreeMap<CellXY, u32>,
    pub structures: Vec<PlacedStructure>,
    remaining: usize,
}

impl Field {
    pub fn new(recipe: Recipe, ramp_mask: u16) -> Self {
        let side = 2 * recipe.radius() + 1;
        let count = (side * side) as usize;
        Self {
            recipe,
            api_version: crate::VERSION,
            starts: Vec::new(),
            cells: vec![Material::Clear; count],
            levels: vec![0; count],
            has_elevation: false,
            ramp_mask,
            trees: BTreeMap::new(),
            structures: Vec::new(),
            remaining: WORK_LIMIT,
        }
    }

    pub(super) fn index(&self, c: CellXY) -> Option<usize> {
        let r = self.recipe.radius();
        (c.x.abs() + c.y.abs() <= r).then(|| ((c.y + r) * (2 * r + 1) + c.x + r) as usize)
    }

    pub fn get(&self, c: CellXY) -> Material {
        self.index(c).map_or(Material::Water, |i| self.cells[i])
    }

    pub fn level(&self, c: CellXY) -> u8 {
        self.index(c).map_or(0, |i| self.levels[i])
    }

    pub fn footprint(&self) -> Footprint {
        let n = self.recipe.size;
        let inset = 4;
        let span = n - 2 * inset;
        Footprint::new(n, n, [inset, inset, span, span - 1])
    }

    pub fn map_cell(&self, c: CellXY) -> CellXY {
        let n = self.recipe.size;
        CellXY::new(n + c.x, n + c.y)
    }

    pub fn start(&mut self, p: CellXY) -> Result<(), String> {
        if self.starts.len() >= usize::from(self.recipe.players) {
            return Err("too many player starts".into());
        }
        if p.x.abs() + p.y.abs() > self.recipe.radius() - 2 * BASE {
            return Err("start too close to the map edge".into());
        }
        if self
            .starts
            .iter()
            .any(|a| (a.x - p.x).pow(2) + (a.y - p.y).pow(2) < SPACING * SPACING)
        {
            return Err(format!("starts must be at least {SPACING} cells apart"));
        }
        self.starts.push(p);
        Ok(())
    }

    /// The Lua reader bounds every input coordinate before calling this.
    pub fn paint(&mut self, a: CellXY, brush: Brush, tile: Material) -> Result<(), String> {
        let r = self.recipe.radius();
        let (b, width) = match brush {
            Brush::Cell if self.index(a).is_none() => return Err("cell outside the map".into()),
            Brush::Cell => (a, 0),
            Brush::Disc(radius) => (a, radius),
            Brush::Rect(b) => (b, 0),
            Brush::Line(b, radius) => (b, radius),
        };
        if !(0..=r).contains(&width) {
            return Err(format!("brush radius must be 0 to {r}"));
        }
        let bounds = |i: i32, j: i32| (i.min(j) - width).max(-r)..=(i.max(j) + width).min(r);
        let xs = bounds(a.x, b.x);
        let ys = bounds(a.y, b.y);
        let cost = xs.clone().count() * ys.clone().count();
        self.remaining = self
            .remaining
            .checked_sub(cost)
            .ok_or("drawing limit exceeded, use fewer or smaller brushes")?;
        for y in ys {
            for x in xs.clone() {
                let p = CellXY::new(x, y);
                let Some(i) = self.index(p) else { continue };
                if !matches!(brush, Brush::Disc(_) | Brush::Line(..)) || on_line(p, a, b, width) {
                    self.cells[i] = tile;
                }
            }
        }
        Ok(())
    }

    /// Set integer elevation `level` in `0..=MAX_ELEVATION` across a disc or rect.
    pub fn elevate(&mut self, a: CellXY, brush: Brush, level: i32) -> Result<(), String> {
        if !(0..=MAX_ELEVATION).contains(&level) {
            return Err(format!("elevation must be 0 to {MAX_ELEVATION}"));
        }
        let r = self.recipe.radius();
        let (b, width) = match brush {
            Brush::Disc(radius) => (a, radius),
            Brush::Rect(b) => (b, 0),
            _ => return Err("invalid elevation brush".into()),
        };
        if !(0..=r).contains(&width) {
            return Err(format!("brush radius must be 0 to {r}"));
        }
        let bounds = |i: i32, j: i32| (i.min(j) - width).max(-r)..=(i.max(j) + width).min(r);
        let xs = bounds(a.x, b.x);
        let ys = bounds(a.y, b.y);
        let cost = xs.clone().count() * ys.clone().count();
        self.remaining = self
            .remaining
            .checked_sub(cost)
            .ok_or("drawing limit exceeded, use fewer or smaller brushes")?;
        let lv = level as u8;
        if lv > 0 {
            self.has_elevation = true;
        }
        for y in ys {
            for x in xs.clone() {
                let p = CellXY::new(x, y);
                let Some(i) = self.index(p) else { continue };
                if !matches!(brush, Brush::Disc(_)) || on_line(p, a, b, width) {
                    self.levels[i] = lv;
                }
            }
        }
        Ok(())
    }

    /// Record a tree placement on `p` with 1-based `variant`.
    /// When the mounted pack has no tree types (`available == false`), validates
    /// arguments and skips placement gracefully.
    pub fn tree(&mut self, p: CellXY, variant: i32, available: bool) -> Result<(), String> {
        if self.index(p).is_none() {
            return Err("cell outside the map".into());
        }
        if variant < 1 {
            return Err("tree variant must be at least 1".into());
        }
        if !available {
            return Ok(());
        }
        if !self.trees.contains_key(&p) && self.trees.len() >= MAX_TREES {
            return Err(format!("too many trees (maximum {MAX_TREES})"));
        }
        self.trees.insert(p, variant as u32);
        Ok(())
    }

    /// Record a neutral structure placement on `p` (top-left of foundation).
    /// When the mounted pack does not provide an asset for `role`, skips gracefully.
    pub fn structure(
        &mut self,
        p: CellXY,
        role: StructureRole,
        asset: Option<(String, (i32, i32))>,
    ) -> Result<(), String> {
        if self.index(p).is_none() {
            return Err("cell outside the map".into());
        }
        let Some((id, foundation)) = asset else {
            return Ok(());
        };
        if self.structures.len() >= MAX_STRUCTURES {
            return Err(format!("too many structures (maximum {MAX_STRUCTURES})"));
        }
        self.structures.push(PlacedStructure {
            pos: p,
            role,
            id,
            foundation,
        });
        Ok(())
    }

    pub fn in_start_clearing(&self, p: CellXY) -> bool {
        self.starts
            .iter()
            .any(|s| (p.x - s.x).abs() <= BASE && (p.y - s.y).abs() <= BASE)
    }

    pub fn is_structure_cell(&self, p: CellXY) -> bool {
        self.structures.iter().any(|s| {
            p.x >= s.pos.x
                && p.x < s.pos.x + s.foundation.0
                && p.y >= s.pos.y
                && p.y < s.pos.y + s.foundation.1
        })
    }

    pub fn behind_cliff(&self, p: CellXY) -> bool {
        if !self.has_elevation {
            return false;
        }
        let h = i32::from(self.level(p));
        CLIFF_BACK_NEIGHBOURS.iter().any(|&(dx, dy)| {
            let n = CellXY::new(p.x + dx, p.y + dy);
            i32::from(self.level(n)) >= h + 4
        })
    }

    /// Slope shape (S-0106, `1..=16`, or `0` for flat) assigned to cell `p`
    /// when adjacent dry terrain rises by 1 level. Shared by validation and encoding.
    pub fn ramp_shape(&self, p: CellXY) -> u8 {
        if !self.has_elevation || self.index(p).is_none() {
            return 0;
        }
        let mat = self.get(p);
        if mat == Material::Water
            || self.in_start_clearing(p)
            || self.trees.contains_key(&p)
            || self.is_structure_cell(p)
        {
            return 0;
        }
        let h = self.level(p);
        let dirs = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        let mut up = [false; 4];
        for (idx, &(dx, dy)) in dirs.iter().enumerate() {
            let q = CellXY::new(p.x + dx, p.y + dy);
            if self.index(q).is_none() {
                continue;
            }
            let nh = self.level(q);
            if nh > h + 1 {
                return 0;
            }
            if nh == h + 1 && self.get(q) != Material::Water {
                up[idx] = true;
            }
        }
        let candidate = match up {
            [true, false, false, false] => 1,
            [false, true, false, false] => 2,
            [false, false, true, false] => 3,
            [false, false, false, true] => 4,
            [true, true, false, false] if !mat.is_resource() => 9,
            [false, true, true, false] if !mat.is_resource() => 10,
            [false, false, true, true] if !mat.is_resource() => 11,
            [true, false, false, true] if !mat.is_resource() => 12,
            _ => 0,
        };
        if candidate > 0 && (self.ramp_mask & (1u16 << (candidate - 1))) != 0 {
            candidate
        } else {
            0
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.starts.len() != usize::from(self.recipe.players) {
            return Err(format!(
                "Expected {} starts, got {}",
                self.recipe.players,
                self.starts.len()
            ));
        }
        let fp = self.footprint();
        for (i, p) in self.starts.iter().enumerate() {
            let start_level = self.level(*p);
            for y in p.y - BASE..=p.y + BASE {
                for x in p.x - BASE..=p.x + BASE {
                    let q = CellXY::new(x, y);
                    if self.get(q) != Material::Clear {
                        return Err(format!("Start {} needs an 11 x 11 clear area", i + 1));
                    }
                    if self.level(q) != start_level {
                        return Err(format!(
                            "Start {} needs a flat 11 x 11 area at a single elevation",
                            i + 1
                        ));
                    }
                    if !fp.is_usable_with(self.map_cell(q), i32::from(start_level))
                        || self.behind_cliff(q)
                    {
                        return Err(format!(
                            "Start {} clearing is unusable at elevation {start_level}",
                            i + 1
                        ));
                    }
                }
            }
        }

        let mut structure_cells = BTreeSet::new();
        for s in &self.structures {
            let base_level = self.level(s.pos);
            for dy in 0..s.foundation.1 {
                for dx in 0..s.foundation.0 {
                    let q = CellXY::new(s.pos.x + dx, s.pos.y + dy);
                    if self.index(q).is_none()
                        || !fp.is_usable_with(self.map_cell(q), i32::from(base_level))
                    {
                        return Err(format!(
                            "Structure {} footprint extends outside usable area",
                            s.role.as_str()
                        ));
                    }
                    let mat = self.get(q);
                    if mat == Material::Water || mat.is_resource() {
                        return Err(format!(
                            "Structure {} needs dry ground without ore or gems",
                            s.role.as_str()
                        ));
                    }
                    if self.level(q) != base_level || self.behind_cliff(q) {
                        return Err(format!(
                            "Structure {} needs flat ground at a single elevation",
                            s.role.as_str()
                        ));
                    }
                    if self.in_start_clearing(q) {
                        return Err(format!(
                            "Structure {} cannot overlap a start clearing",
                            s.role.as_str()
                        ));
                    }
                    if !structure_cells.insert(q) {
                        return Err("Structures cannot overlap".into());
                    }
                }
            }
        }

        for &p in self.trees.keys() {
            let lv = self.level(p);
            if !fp.is_usable_with(self.map_cell(p), i32::from(lv)) {
                return Err("Tree outside usable area".into());
            }
            let mat = self.get(p);
            if mat == Material::Water {
                return Err("Tree must be placed on dry land".into());
            }
            if mat.is_resource() {
                return Err("Tree cannot be placed on ore or gems".into());
            }
            if self.in_start_clearing(p) {
                return Err("Tree cannot be placed inside a start clearing".into());
            }
            if structure_cells.contains(&p) {
                return Err("Tree cannot overlap a structure".into());
            }
        }

        let reached = self.reachable_steps(|a, b| {
            let passable = |c: CellXY| {
                self.get(c) != Material::Water
                    && fp.is_usable(
                        self.map_cell(c),
                        i32::from(self.level(c)),
                        self.ramp_shape(c) != 0,
                    )
                    && !self.behind_cliff(c)
                    && !self.trees.contains_key(&c)
                    && !structure_cells.contains(&c)
            };
            if !passable(a) || !passable(b) {
                return false;
            }
            let la = i32::from(self.level(a));
            let lb = i32::from(self.level(b));
            match lb - la {
                0 => true,
                1 => self.ramp_shape(a) != 0,
                -1 => self.ramp_shape(b) != 0,
                _ => false,
            }
        });
        if self
            .starts
            .iter()
            .any(|&p| !reached[self.index(p).unwrap()])
        {
            return Err("Connect all starts with dry land".into());
        }
        Ok(())
    }

    /// Only count paths with edge-adjacent cells. Corners alone are not a crossing.
    #[cfg(test)]
    pub fn reachable(&self, passable: impl Fn(CellXY) -> bool) -> Vec<bool> {
        self.reachable_steps(|_, b| passable(b))
    }

    fn reachable_steps(&self, can_step: impl Fn(CellXY, CellXY) -> bool) -> Vec<bool> {
        let mut seen = vec![false; self.cells.len()];
        let mut queue = VecDeque::new();
        let first = self.starts[0];
        seen[self.index(first).unwrap()] = true;
        queue.push_back(first);
        while let Some(c) = queue.pop_front() {
            for (dx, dy) in [(0, 1), (1, 0), (0, -1), (-1, 0)] {
                let p = CellXY::new(c.x + dx, c.y + dy);
                if let Some(i) = self.index(p)
                    && !seen[i]
                    && can_step(c, p)
                {
                    seen[i] = true;
                    queue.push_back(p);
                }
            }
        }
        seen
    }
}
