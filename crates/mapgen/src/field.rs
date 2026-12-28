//! Cell-precise drawing in centre-relative isometric coordinates.
//! No pack-specific indices or simulation state enter the drawing API.

use std::collections::VecDeque;

use glasnost_map::CellXY;
use glasnost_sim::econ::resource::TOP_STAGE;

use crate::Recipe;

// Separate from VM fuel. A tiny loop can request many whole-map strokes.
const WORK_LIMIT: usize = 2_000_000;
pub(super) const BASE: i32 = 5;
const SPACING: i32 = 18;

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
    pub starts: Vec<CellXY>,
    cells: Vec<Material>,
    remaining: usize,
}

impl Field {
    pub fn new(recipe: Recipe) -> Self {
        let side = 2 * recipe.radius() + 1;
        Self {
            recipe,
            starts: Vec::new(),
            cells: vec![Material::Clear; (side * side) as usize],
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

    pub fn validate(&self) -> Result<(), String> {
        if self.starts.len() != usize::from(self.recipe.players) {
            return Err(format!(
                "Expected {} starts, got {}",
                self.recipe.players,
                self.starts.len()
            ));
        }
        for (i, p) in self.starts.iter().enumerate() {
            for y in p.y - BASE..=p.y + BASE {
                for x in p.x - BASE..=p.x + BASE {
                    if self.get(CellXY::new(x, y)) != Material::Clear {
                        return Err(format!("Start {} needs an 11 x 11 clear area", i + 1));
                    }
                }
            }
        }
        let reached = self.reachable(|p| self.get(p) != Material::Water);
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
    pub fn reachable(&self, passable: impl Fn(CellXY) -> bool) -> Vec<bool> {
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
                    && passable(p)
                {
                    seen[i] = true;
                    queue.push_back(p);
                }
            }
        }
        seen
    }
}
