//! Light-glow images of glow-casting buildings on the live battlefield
//! (S-0110 claims 6 and 11): each building type's light-glow image, read
//! at load, and the glows placed by the buildings in play, in the order
//! they entered play.

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_convert::Import;
use glasnost_convert::kinds::Kind;
use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::shp::Shp;
use glasnost_render::projection::{LEVEL_LEPTONS, project_lifted};
use glasnost_render::scene::View;
use glasnost_render::shroud::Glow;
use glasnost_sim::rules::{Kind as SimKind, SimRules};
use glasnost_sim::world::{ObjectId, World};

use super::build::{Assets, find_type};
use super::live::name_bytes;

/// Frame 0 of a light-glow image, as claim 11 places it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GlowSprite {
    /// Frame 0's rectangle; every pixel takes part (claim 6).
    image: IndexedImage,
    /// The rectangle's top-left corner from the object's world pixel: its
    /// place in the canvas less half the canvas size, rounded down.
    dx: i32,
    /// See `dx`.
    dy: i32,
}

impl GlowSprite {
    /// Frame 0 of `shp` placed on its canvas, or `None` when the sprite has
    /// no frame 0 or frame 0 holds no pixel.
    fn of(shp: &Shp<'_>) -> Option<Self> {
        let f = *shp.frames.first()?;
        // spec: S-0110 claim 11 (image frame 0 only, placed in the canvas as any sprite frame is)
        let image = shp.decode_frame(0).ok()?;
        // design: render (#476): a frame 0 without pixels changes no value, so it places nothing
        if image.width() == 0 || image.height() == 0 {
            return None;
        }
        // spec: S-0110 claim 11 (top-left (px − ⌊W/2⌋, py − ⌊H/2⌋) for the canvas size W × H)
        let (hw, hh) = (i32::from(shp.width) / 2, i32::from(shp.height) / 2);
        Some(Self {
            image,
            dx: i32::from(f.x) - hw,
            dy: i32::from(f.y) - hh,
        })
    }
}

/// One glow in play: the building it belongs to and its rectangle's
/// top-left world pixel, fixed from the moment the building entered play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// The building.
    pub object: ObjectId,
    /// The rectangle's top-left world pixel.
    pub x: i32,
    /// See `x`.
    pub y: i32,
    /// The glow image (an index into [`Glows`]' images).
    sprite: usize,
}

/// The light-glow images of the building types and the glows of the
/// buildings in play.
#[derive(Clone, Debug, Default)]
pub struct Glows {
    /// The immutable images can be shared with a lighting snapshot.
    sprites: Arc<[GlowSprite]>,
    /// The image of each simulation building type, by type index.
    by_type: Vec<Option<usize>>,
    /// The glows in play, in the order their buildings entered play.
    placed: Vec<Placed>,
}

impl Glows {
    /// Reads the light-glow image of each of `rules`' building types from
    /// `assets` (S-0007 claim 23: the type's translucent sprite). A type
    /// whose image is missing or does not decode casts no glow.
    pub fn load(rules: &SimRules, import: &Import, assets: &Assets) -> Self {
        let mut sprites = Vec::new();
        let mut read: BTreeMap<Vec<u8>, Option<usize>> = BTreeMap::new();
        let by_type = rules
            .buildings
            .iter()
            .map(|b| {
                let idx = find_type(import, Kind::Buildings, &name_bytes(&b.name))?;
                // spec: S-0007 claim 23 (the type's translucent sprite is its light-glow image)
                let file = import
                    .arts
                    .get(&(Kind::Buildings, idx))?
                    .translucent
                    .as_ref()?;
                *read.entry(file.to_ascii_uppercase()).or_insert_with(|| {
                    let sprite = assets
                        .get(file)
                        .and_then(|b| Shp::parse(b).ok())
                        .and_then(|s| GlowSprite::of(&s))?;
                    sprites.push(sprite);
                    Some(sprites.len() - 1)
                })
            })
            .collect();
        Self {
            sprites: sprites.into(),
            by_type,
            placed: Vec::new(),
        }
    }

    /// Brings the glows up to `world` after a logic step (or at the start):
    /// a glow stays while its building is on the map; the glow of a
    /// glow-casting building new in play is placed after those already in
    /// play, in the game's update order.
    pub fn update(&mut self, world: &World) {
        let is_building = |id: &ObjectId| {
            world
                .objects
                .get(id)
                .is_some_and(|o| o.on_map && o.kind == SimKind::Building)
        };
        // spec: S-0110 claim 11 (removal: once its object is removed, the glow acts in no drawn frame after the next logic step ends)
        self.placed.retain(|p| is_building(&p.object));
        if self.sprites.is_empty() {
            return;
        }
        let rules = world.rules();
        // spec: S-0110 claim 12 (one order: a glow goes to the end when its object enters play; buildings take turns, so their glows are in their update order, S-0203 claim 3; same logic step: the order that step puts them into play; game start: the map's order of S-0203 claim 3)
        for id in &world.update.order {
            let Some(o) = world.objects.get(id) else {
                continue;
            };
            if !o.on_map || o.kind != SimKind::Building {
                continue;
            }
            let Some(&Some(sprite)) = self.by_type.get(o.type_index as usize) else {
                continue;
            };
            if self.placed.iter().any(|p| p.object == *id) {
                continue;
            }
            let Some(t) = rules.buildings.get(o.type_index as usize) else {
                continue;
            };
            let (w, h) = t.foundation;
            let top = o.pos.cell();
            // spec: S-0108 claim 8 (a building is drawn at its foundation's top-left cell's height level)
            let level = world.cells.grid.get(top).map_or(0, |c| c.level);
            // spec: S-0110 claim 11 (the centre of the whole foundation at the building's height, S-0101 F1 with the height lift the building is drawn with)
            let (px, py) = project_lifted(
                256 * top.x + 128 * w,
                256 * top.y + 128 * h,
                LEVEL_LEPTONS * i32::from(level),
            );
            let s = &self.sprites[sprite];
            // spec: S-0110 claim 11 (fixed on the map: the rectangle never moves afterwards)
            self.placed.push(Placed {
                object: *id,
                x: px + s.dx,
                y: py + s.dy,
                sprite,
            });
        }
    }

    /// Places the glows afresh from `world`, a game put in place (a load or
    /// a rejoin): the order of the glows kept so far is dropped.
    pub fn rebuild(&mut self, world: &World) {
        // spec: S-0110 claim 12 (*Saved games*, *Our engine (design)*: the order is game state that a saved game and a joining client's state carry, so no client rebuilds it from anything else)
        self.placed.clear();
        self.update(world);
    }

    /// Whether simulation building type `type_index` casts a glow (its
    /// light-glow image was read).
    pub fn casts(&self, type_index: u32) -> bool {
        matches!(self.by_type.get(type_index as usize), Some(Some(_)))
    }

    /// The glows in play, in the order their buildings entered play.
    pub fn placed(&self) -> &[Placed] {
        &self.placed
    }

    pub(crate) fn art(&self) -> &Arc<[GlowSprite]> {
        &self.sprites
    }

    /// The glows in play whose rectangle meets `view`, in the order their
    /// buildings entered play.
    pub fn meeting(&self, view: &View) -> Vec<Placed> {
        self.meeting_iter(view).collect()
    }

    /// As `meeting`, without allocating a list on a cache hit.
    pub(crate) fn meeting_iter(&self, view: &View) -> impl Iterator<Item = Placed> + '_ {
        let (w, h) = (i64::from(view.size.0), i64::from(view.size.1));
        let (ox, oy) = (i64::from(view.origin.0), i64::from(view.origin.1));
        // spec: S-0110 claim 11 (its part inside the battlefield view acts, also when the object lies outside the view)
        self.placed
            .iter()
            .filter(move |p| {
                self.sprites.get(p.sprite).is_some_and(|s| {
                    let (x, y) = (i64::from(p.x), i64::from(p.y));
                    x < ox + w
                        && x + i64::from(s.image.width()) > ox
                        && y < oy + h
                        && y + i64::from(s.image.height()) > oy
                })
            })
            .copied()
    }

    /// `placed` (glows of these images) as the light-alpha pass takes them.
    pub fn glows(&self, placed: &[Placed]) -> Vec<Glow<'_>> {
        placed
            .iter()
            .filter_map(|p| {
                Some(Glow {
                    image: &self.sprites.get(p.sprite)?.image,
                    x: p.x,
                    y: p.y,
                })
            })
            .collect()
    }
}
