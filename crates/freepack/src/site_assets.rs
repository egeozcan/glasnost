//! Generates static showcase assets (`catalog.json`, ray-traced unit/building
//! posters, high-resolution hero renders, in-engine isometric gameplay scenes,
//! battlefield previews and playable audio previews) for the hosted GitHub
//! Pages site (`cargo xtask site`).
//!
//! Every statistic in `catalog.json` is parsed directly from [`rules::rules_ini`]
//! so the site stays in step with the free pack automatically.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use glasnost_fmt::hva::Hva;
use glasnost_fmt::pcm::Pcm;
use glasnost_fmt::shp::Shp;
use glasnost_fmt::vpl::Vpl;
use glasnost_fmt::vxl::Vxl;
use glasnost_render::palette::ramp;
use glasnost_render::voxel::{self, VoxelQuirks};

use crate::buildings::{Civil, Role, Style};
use crate::solid::{Lens, Picture};
use crate::terrain::{Ground, Theater};
use crate::{
    audio, cameo, fx, infantry, maps, palette, rules, sprite, terrain, text, units, voxels,
};

/// High-resolution hero subjects rendered at 600x480 for the landing page and
/// faction showcase banners (four per side: flagship armor, hero infantry,
/// strategic building and strike superweapon).
pub const HERO_IDS: &[&str] = &[
    "MEHALO",
    "MEAUREL",
    "MESTRK",
    "HaloStorm",
    "KIANVIL",
    "KIFOREM",
    "KISTRK",
    "FurnaceRocket",
    "VCBEHEM",
    "VCCANTOR",
    "VCSTRK",
    "GrandChorus",
];

/// Playable unit voice clips exported to `audio/voice-<ID>.wav`.
const VOICE_PREVIEW_IDS: &[&str] = &[
    "MEHALO", "MEAUREL", "KIANVIL", "KIFOREM", "VCBEHEM", "VCCANTOR",
];

/// Counts of exported site assets.
#[derive(Debug, Clone, Copy)]
pub struct Summary {
    /// Standard 240x192 roster posters written to `units/`.
    pub unit_posters: usize,
    /// High-resolution 600x480 hero renders written to `hero/`.
    pub hero_posters: usize,
    /// Authentic 960x540 isometric gameplay scenes written to `scenes/`.
    pub gameplay_scenes: usize,
    /// Battlefield preview images written to `maps/`.
    pub map_previews: usize,
    /// Playable WAV previews (voices + soundtrack clips) written to `audio/`.
    pub audio_previews: usize,
}

/// Writes `catalog.json`, `units/*.png`, `hero/*.png`, `scenes/*.png`,
/// `maps/*.png` and `audio/*.wav` into `dir`.
pub fn write(dir: &Path) -> Result<Summary, String> {
    let units_dir = dir.join("units");
    let hero_dir = dir.join("hero");
    let scenes_dir = dir.join("scenes");
    let maps_dir = dir.join("maps");
    let audio_dir = dir.join("audio");
    for d in [
        dir,
        &units_dir,
        &hero_dir,
        &scenes_dir,
        &maps_dir,
        &audio_dir,
    ] {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }

    let (unit_posters, hero_posters) = cameo::render_site_posters(HERO_IDS);
    for p in &unit_posters {
        let path = units_dir.join(format!("{}.png", p.id));
        fs::write(&path, sprite::png(p.width, p.height, &p.rgb))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    for p in &hero_posters {
        let path = hero_dir.join(format!("{}.png", p.id));
        fs::write(&path, sprite::png(p.width, p.height, &p.rgb))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }

    let gameplay_scenes = render_gameplay_scenes(&scenes_dir)?;
    let map_previews = render_maps(&maps_dir)?;
    let audio_previews = render_audio_previews(&audio_dir)?;

    let catalog = build_catalog();
    let catalog_path = dir.join("catalog.json");
    fs::write(&catalog_path, catalog.as_bytes())
        .map_err(|e| format!("{}: {e}", catalog_path.display()))?;

    Ok(Summary {
        unit_posters: unit_posters.len(),
        hero_posters: hero_posters.len(),
        gameplay_scenes,
        map_previews,
        audio_previews,
    })
}

/// Renders three authentic 960x540 isometric gameplay scenes using the pack's
/// own terrain shader, ray-traced buildings, voxel craft renderer, infantry
/// sprites, ore crystals, trees and weapon effects (zero shroud).
type SceneBuilder = fn() -> (u32, u32, Vec<u8>);

fn render_gameplay_scenes(dir: &Path) -> Result<usize, String> {
    let scenes: [(&str, SceneBuilder); 3] = [
        ("battle-temperate", scene_temperate_clash),
        ("choir-siege", scene_choir_urban),
        ("naval-coastal", scene_naval_coastal),
    ];
    let rendered: Vec<(&str, Vec<u8>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = scenes
            .into_iter()
            .map(|(name, build)| {
                scope.spawn(move || {
                    let (w, h, rgb) = build();
                    (name, sprite::png(w, h, &rgb))
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("scene render thread"))
            .collect()
    });
    for (name, png) in &rendered {
        let path = dir.join(format!("{name}.png"));
        fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(rendered.len())
}

const SCENE_W: i32 = 960;
const SCENE_H: i32 = 540;

struct Canvas {
    w: i32,
    h: i32,
    rgb: Vec<u8>,
}

impl Canvas {
    fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            rgb: vec![0; (w * h * 3) as usize],
        }
    }

    /// Converts continuous isometric cell coordinates `(cx, cy)` into screen
    /// pixels (`60x30` diamond cells matching the in-game projection).
    fn iso(cx: f32, cy: f32) -> (i32, i32) {
        let sx = (cx - cy) * 30.0 + (SCENE_W as f32) * 0.5;
        let sy = (cx + cy) * 15.0 - 95.0;
        (sx.round() as i32, sy.round() as i32)
    }

    fn blend_px(&mut self, x: i32, y: i32, c: [u8; 3], alpha: f32) {
        if !(0..self.w).contains(&x) || !(0..self.h).contains(&y) {
            return;
        }
        let at = ((y * self.w + x) * 3) as usize;
        for (dst, &src) in self.rgb[at..at + 3].iter_mut().zip(&c) {
            let v = f32::from(*dst) * (1.0 - alpha) + f32::from(src) * alpha;
            *dst = v.clamp(0.0, 255.0) as u8;
        }
    }

    fn add_glow(&mut self, x: i32, y: i32, c: [f32; 3], k: f32) {
        if !(0..self.w).contains(&x) || !(0..self.h).contains(&y) {
            return;
        }
        let at = ((y * self.w + x) * 3) as usize;
        for (dst, &src) in self.rgb[at..at + 3].iter_mut().zip(&c) {
            let v = f32::from(*dst) + src * 255.0 * k;
            *dst = v.clamp(0.0, 255.0) as u8;
        }
    }

    fn draw_picture(
        &mut self,
        pic: &Picture,
        pal: &[palette::Rgb; 256],
        cx: i32,
        cy: i32,
        alpha: f32,
    ) {
        let x0 = cx - pic.w / 2;
        let y0 = cy - pic.h / 2;
        for py in 0..pic.h {
            for px in 0..pic.w {
                let idx = pic.get(px, py);
                if idx == 0 {
                    continue;
                }
                let (sx, sy) = (x0 + px, y0 + py);
                if !(0..self.w).contains(&sx) || !(0..self.h).contains(&sy) {
                    continue;
                }
                if idx == palette::SHADOW {
                    self.blend_px(sx, sy, [10, 12, 16], 0.46 * alpha);
                } else {
                    let c = pal[usize::from(idx)].map(|v| (v * 255.0).clamp(0.0, 255.0) as u8);
                    self.blend_px(sx, sy, c, alpha);
                }
            }
        }
    }

    fn draw_beam(&mut self, a: (i32, i32), b: (i32, i32), inner: [f32; 3], outer: [f32; 3]) {
        let (dx, dy) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
        let len = dx.hypot(dy).max(1.0);
        let steps = (len * 1.5) as i32;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let px = (a.0 as f32 + dx * t).round() as i32;
            let py = (a.1 as f32 + dy * t).round() as i32;
            for oy in -6..=6i32 {
                for ox in -6..=6i32 {
                    let r = ((ox * ox + oy * oy) as f32).sqrt();
                    if r <= 6.0 {
                        let glow = (-r * r / 8.5).exp();
                        self.add_glow(px + ox, py + oy, outer, 0.36 * glow);
                        if r <= 1.8 {
                            self.add_glow(px + ox, py + oy, inner, 0.72 * (1.0 - r / 2.0));
                        }
                    }
                }
            }
        }
    }

    fn draw_wake(&mut self, cx: i32, cy: i32, rx: f32, ry: f32) {
        let irx = rx.ceil() as i32 + 2;
        let iry = ry.ceil() as i32 + 2;
        for dy in -iry..=iry {
            for dx in -irx..=irx {
                let d = ((dx as f32 / rx).powi(2) + (dy as f32 / ry).powi(2)).sqrt();
                if (0.78..1.05).contains(&d) {
                    let ring = 1.0 - ((d - 0.92).abs() / 0.14).min(1.0);
                    self.add_glow(cx + dx, cy + dy, [0.55, 0.80, 0.96], 0.38 * ring);
                }
            }
        }
    }
}

fn house_palette(color_name: &str) -> [palette::Rgb; 256] {
    let mut p = *palette::master();
    let hsv = rules::COLOURS
        .iter()
        .find(|(n, _)| *n == color_name)
        .map_or(rules::COLOURS[10].1, |c| c.1);
    let start = usize::from(palette::HOUSE);
    let shades = ramp(hsv).map(|c| [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0));
    p[start..start + shades.len()].copy_from_slice(&shades);
    p
}

fn paint_isometric_terrain(
    canvas: &mut Canvas,
    theater: Theater,
    classify: impl Fn(f32, f32) -> (bool, Ground, f32),
) {
    for sy in 0..canvas.h {
        for sx in 0..canvas.w {
            let rx = (sx as f32 - (SCENE_W as f32) * 0.5) / 30.0;
            let ry = (sy as f32 + 95.0) / 15.0;
            let cx = 0.5 * (ry + rx);
            let cy = 0.5 * (ry - rx);
            let (wet, ground, elev) = classify(cx, cy);
            let (u, v) = (cx.rem_euclid(1.0), cy.rem_euclid(1.0));
            let cell_seed = (cx.floor() as i32)
                .wrapping_mul(37)
                .wrapping_add((cy.floor() as i32).wrapping_mul(91));
            let c = if wet {
                let wave = 0.5 + 0.5 * ((cx * 2.7 + cy * 1.4).sin() * (cy * 3.1 - cx * 0.9).cos());
                let shimmer = 0.055 * wave;
                [0.09 + shimmer * 0.6, 0.25 + shimmer, 0.42 + shimmer * 1.2]
            } else {
                let mut g = theater.ground(ground, u, v, cell_seed & 7);
                let shade = (1.0 + elev * 0.14).clamp(0.74, 1.22);
                for ch in &mut g {
                    *ch = (*ch * shade).clamp(0.0, 1.0);
                }
                g
            };
            let at = ((sy * canvas.w + sx) * 3) as usize;
            for (dst, &src) in canvas.rgb[at..at + 3].iter_mut().zip(&c) {
                *dst = (src * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn render_building_sprite(style: Style, role: Role, turret_id: Option<&str>) -> Picture {
    let mut model = role.model(style, 0.15);
    if let Some(tid) = turret_id {
        let bearing = if style == Style::Meridian {
            -0.40
        } else {
            2.45
        };
        units::mount_gun(&mut model, tid, bearing);
    }
    let lens = Lens::centred(220, 220);
    let mut pic = lens.shadow(&model);
    pic.paste(&lens.body(&model), 0, 0);
    pic
}

fn render_civil_sprite(civil: Civil) -> Picture {
    let model = civil.model(0.1);
    let lens = Lens::centred(220, 220);
    let mut pic = lens.shadow(&model);
    pic.paste(&lens.body(&model), 0, 0);
    pic
}

fn render_voxel_sprite(id: &str, facing: u16, turret_facing: u16, lift: i32) -> Picture {
    let vpl = Vpl::parse(&palette::lighting_table()).expect("vpl");
    let quirks = VoxelQuirks::default();
    let files: Vec<_> = units::craft(id)
        .files()
        .into_iter()
        .map(|(part, model, motion)| {
            let model = Vxl::parse(&model).expect("vxl");
            let motion = Hva::parse(&motion).expect("hva");
            (part, voxel::VoxelModel::new(&model, Some(&motion), &quirks))
        })
        .collect();
    let pose = voxel::vehicle_parts(
        facing,
        turret_facing,
        units::turret_offset(id),
        voxel::ELEVATION_LEVEL,
        &quirks,
    );
    let (w, h) = (148, 132 + 2 * lift);
    let mut p = Picture::new(w, h);
    let mut paste = |img: voxel::PartImage, shadow: bool| {
        // The hull rises while the footprint stays on the terrain.
        // spec: S-0105 claims 29-31
        let cy = h / 2 - if shadow { 0 } else { lift };
        for y in 0..img.height {
            for x in 0..img.width {
                let c = img.pixels[(y * img.width + x) as usize];
                if c != 0 {
                    p.set(
                        x as i32 + img.offset[0] as i32 + w / 2,
                        y as i32 + img.offset[1] as i32 + cy,
                        if shadow { palette::SHADOW } else { c },
                    );
                }
            }
        }
    };
    let air = matches!(
        id,
        "MESWIFT" | "KIBOMB" | "VCMOTH" | "MEKITE" | "KIGYRO" | "VCWASP"
    );
    let order = if pose.turret_first {
        ["", "TUR", "BARL"]
    } else {
        ["", "BARL", "TUR"]
    };
    for part in order {
        let Some((_, model)) = files.iter().find(|f| f.0 == part) else {
            continue;
        };
        let at = match part {
            "" => &pose.body,
            "TUR" => &pose.turret,
            _ => &pose.barrel,
        };
        if part.is_empty()
            && let Some(sh) =
                voxel::draw_shadow(model, voxels::SHADOW_SECTION, &pose.shadow, 0, air, &quirks)
        {
            paste(sh, true);
        }
        if let Some(img) = voxel::draw_model(model, 0, at, Some(&vpl), false, &quirks) {
            paste(img, false);
        }
    }
    p
}

fn decode_shp_frame(bytes: &[u8], frame_idx: usize) -> Picture {
    let s = Shp::parse(bytes).expect("shp");
    let idx = frame_idx.min(s.frames.len().saturating_sub(1));
    let img = s.decode_on_canvas(idx).expect("decode shp");
    Picture {
        w: img.width() as i32,
        h: img.height() as i32,
        px: img.pixels().to_vec(),
    }
}

fn place_ore_patch(canvas: &mut Canvas, gem: bool, cells: &[(f32, f32)]) {
    let resources = terrain::resources();
    let pal = palette::master();
    for (i, &(cx, cy)) in cells.iter().enumerate() {
        let idx = if gem { 20 + (i % 6) } else { i % 10 };
        if let Some((_, shp)) = resources.get(idx) {
            let pic = decode_shp_frame(shp, 10);
            let (sx, sy) = Canvas::iso(cx, cy);
            canvas.draw_picture(&pic, pal, sx, sy, 1.0);
        }
    }
}

fn place_tree(canvas: &mut Canvas, theater: Theater, variant: usize, cx: f32, cy: f32) {
    let m = terrain::plant(theater, variant % 8);
    let lens = Lens::centred(120, 130);
    let mut pic = lens.shadow(&m);
    pic.paste(&lens.body(&m), 0, 0);
    let (sx, sy) = Canvas::iso(cx, cy);
    canvas.draw_picture(&pic, palette::master(), sx, sy - 18, 1.0);
}

enum SceneObj {
    Building {
        cx: f32,
        cy: f32,
        style: Style,
        role: Role,
        turret: Option<&'static str>,
        color: &'static str,
    },
    Civil {
        cx: f32,
        cy: f32,
        civil: Civil,
    },
    Vehicle {
        cx: f32,
        cy: f32,
        id: &'static str,
        facing: u16,
        turret: u16,
        color: &'static str,
        lift: i32,
    },
    Infantry {
        cx: f32,
        cy: f32,
        id: &'static str,
        facing: usize,
        color: &'static str,
    },
    Tree {
        cx: f32,
        cy: f32,
        theater: Theater,
        variant: usize,
    },
    Effect {
        cx: f32,
        cy: f32,
        name: &'static str,
        frame: usize,
        alpha: f32,
        lift: i32,
    },
}

impl SceneObj {
    fn depth(&self) -> f32 {
        match *self {
            SceneObj::Building { cx, cy, .. }
            | SceneObj::Civil { cx, cy, .. }
            | SceneObj::Vehicle { cx, cy, .. }
            | SceneObj::Infantry { cx, cy, .. }
            | SceneObj::Tree { cx, cy, .. } => cx + cy,
            SceneObj::Effect { cx, cy, .. } => cx + cy + 1.5,
        }
    }
}

/// Project the same primary mount as in a match, with the pose used
/// to paint its owner. Only the four beam sources in these scenes fire.
// spec: S-0313 claims 1-3 and 7, S-0105 claims 3-4 and 8
fn beam_start(objs: &[SceneObj], name: &str) -> (i32, i32) {
    let gun = rules::gun(name);
    let tower = rules::side_buildings()
        .into_iter()
        .find(|(id, _, role)| id == name && *role == Role::Heavy)
        .map(|(_, side, _)| rules::SIDES[side].2);
    for obj in objs {
        match *obj {
            SceneObj::Building {
                cx,
                cy,
                style,
                role: Role::Heavy,
                ..
            } if tower == Some(style) => {
                let (x, y) = Canvas::iso(cx, cy);
                // The building's origin is 16 px above the scene point.
                // Its emitter is over the centre of its one-cell foundation.
                return (
                    x,
                    y - 16 + 15 - glasnost_render::projection::height_lift(gun[2]),
                );
            }
            SceneObj::Vehicle {
                cx,
                cy,
                id,
                facing,
                turret,
                lift,
                ..
            } if id == name => {
                let (x, y) = Canvas::iso(cx, cy);
                let pose = voxel::vehicle_parts(
                    facing,
                    turret,
                    units::turret_offset(id),
                    voxel::ELEVATION_LEVEL,
                    &VoxelQuirks::default(),
                );
                let [u, v, _] = pose.turret.apply(gun.map(voxel::vehicle_turret_shift));
                return (x + u.round() as i32, y - lift - v.round() as i32);
            }
            _ => {}
        }
    }
    panic!("missing beam source {name}");
}

fn draw_sorted_objects(canvas: &mut Canvas, mut objs: Vec<SceneObj>) {
    objs.sort_by(|a, b| a.depth().total_cmp(&b.depth()));
    let mut pals: BTreeMap<&'static str, [palette::Rgb; 256]> = BTreeMap::new();
    let mut pal_for = |c: &'static str| -> [palette::Rgb; 256] {
        *pals.entry(c).or_insert_with(|| house_palette(c))
    };
    for obj in objs {
        match obj {
            SceneObj::Building {
                cx,
                cy,
                style,
                role,
                turret,
                color,
            } => {
                let pic = render_building_sprite(style, role, turret);
                let pal = pal_for(color);
                let (sx, sy) = Canvas::iso(cx, cy);
                canvas.draw_picture(&pic, &pal, sx, sy - 16, 1.0);
            }
            SceneObj::Civil { cx, cy, civil } => {
                let pic = render_civil_sprite(civil);
                let (sx, sy) = Canvas::iso(cx, cy);
                canvas.draw_picture(&pic, palette::master(), sx, sy - 16, 1.0);
            }
            SceneObj::Vehicle {
                cx,
                cy,
                id,
                facing,
                turret,
                color,
                lift,
            } => {
                let pic = render_voxel_sprite(id, facing, turret, lift);
                let pal = pal_for(color);
                let (sx, sy) = Canvas::iso(cx, cy);
                canvas.draw_picture(&pic, &pal, sx, sy, 1.0);
            }
            SceneObj::Infantry {
                cx,
                cy,
                id,
                facing,
                color,
            } => {
                let pic = infantry::standing(id, facing);
                let pal = pal_for(color);
                let (sx, sy) = Canvas::iso(cx, cy);
                canvas.draw_picture(&pic, &pal, sx, sy, 1.0);
            }
            SceneObj::Tree {
                cx,
                cy,
                theater,
                variant,
            } => {
                place_tree(canvas, theater, variant, cx, cy);
            }
            SceneObj::Effect {
                cx,
                cy,
                name,
                frame,
                alpha,
                lift,
            } => {
                let frames = fx::frames(name);
                if !frames.is_empty() {
                    let pic = &frames[frame % frames.len()];
                    let (sx, sy) = Canvas::iso(cx, cy);
                    canvas.draw_picture(pic, palette::master(), sx, sy - lift, alpha);
                }
            }
        }
    }
}

/// Scene 1: Meridian Compact forward base defending an ore crossing against an
/// advancing Kiln Combine armored column (Temperate theater).
fn scene_temperate_clash() -> (u32, u32, Vec<u8>) {
    let mut canvas = Canvas::new(SCENE_W, SCENE_H);
    paint_isometric_terrain(&mut canvas, Theater::Temperate, |cx, cy| {
        // River snakes cleanly across the north-east ridge (cy ~ 5.0), well
        // behind the fighting so every vehicle, soldier, and tree sits on dry ground.
        let river_center = 5.0 + 1.15 * (cx * 0.28).sin();
        let river = (cy - river_center).abs() < 1.55;
        let sand = !river && (cy - river_center).abs() < 2.25;
        let road = !river
            && !sand
            && ((cy - 16.5).abs() < 1.1 || ((cx - 10.5).abs() < 1.0 && cy > 9.0 && cy < 23.0));
        let rough = ((cx * 0.4).sin() + (cy * 0.45).cos()) > 1.15;
        let g = if road {
            Ground::Pave
        } else if sand {
            Ground::Sand
        } else if rough {
            Ground::Rough
        } else {
            Ground::Clear
        };
        let elev = ((cx * 0.25).sin() * (cy * 0.25).cos()) * 0.55;
        (river, g, elev)
    });

    place_ore_patch(
        &mut canvas,
        false,
        &[
            (7.5, 21.8),
            (8.6, 21.3),
            (9.4, 22.3),
            (10.3, 21.7),
            (8.2, 23.0),
            (10.0, 23.1),
            (11.1, 22.4),
            (7.2, 22.7),
        ],
    );

    let objs = vec![
        // North bank rural landmarks across the river
        SceneObj::Civil {
            cx: 8.6,
            cy: 1.9,
            civil: Civil::Farm,
        },
        SceneObj::Civil {
            cx: 13.0,
            cy: 1.6,
            civil: Civil::Workshop,
        },
        SceneObj::Tree {
            cx: 5.8,
            cy: 2.2,
            theater: Theater::Temperate,
            variant: 1,
        },
        SceneObj::Tree {
            cx: 6.9,
            cy: 1.5,
            theater: Theater::Temperate,
            variant: 3,
        },
        SceneObj::Tree {
            cx: 11.1,
            cy: 2.0,
            theater: Theater::Temperate,
            variant: 5,
        },
        SceneObj::Tree {
            cx: 15.6,
            cy: 1.4,
            theater: Theater::Temperate,
            variant: 2,
        },
        // Meridian Compact main base (Cobalt, left side, all on dry ground cy >= 8.5)
        SceneObj::Building {
            cx: 6.5,
            cy: 10.6,
            style: Style::Meridian,
            role: Role::Yard,
            turret: None,
            color: "Cobalt",
        },
        SceneObj::Building {
            cx: 3.8,
            cy: 13.6,
            style: Style::Meridian,
            role: Role::Power,
            turret: None,
            color: "Cobalt",
        },
        SceneObj::Building {
            cx: 9.8,
            cy: 8.8,
            style: Style::Meridian,
            role: Role::Radar,
            turret: None,
            color: "Cobalt",
        },
        SceneObj::Building {
            cx: 5.5,
            cy: 16.8,
            style: Style::Meridian,
            role: Role::Refinery,
            turret: None,
            color: "Cobalt",
        },
        SceneObj::Building {
            cx: 10.8,
            cy: 12.0,
            style: Style::Meridian,
            role: Role::Factory,
            turret: None,
            color: "Cobalt",
        },
        SceneObj::Building {
            cx: 13.4,
            cy: 14.8,
            style: Style::Meridian,
            role: Role::Heavy,
            turret: None,
            color: "Cobalt",
        },
        SceneObj::Building {
            cx: 13.4,
            cy: 19.2,
            style: Style::Meridian,
            role: Role::Gun,
            turret: Some("METURR"),
            color: "Cobalt",
        },
        // Meridian defenders
        SceneObj::Vehicle {
            cx: 9.8,
            cy: 20.0,
            id: "MEGLEAN",
            facing: 0xA000,
            turret: 0xA000,
            color: "Cobalt",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 15.0,
            cy: 17.0,
            id: "MEHALO",
            facing: 0x3800,
            turret: 0x3000,
            color: "Cobalt",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 15.8,
            cy: 19.0,
            id: "MESKIFF",
            facing: 0x3400,
            turret: 0x3400,
            color: "Cobalt",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 14.0,
            cy: 21.4,
            id: "MELENS",
            facing: 0x3000,
            turret: 0x3000,
            color: "Cobalt",
            lift: 0,
        },
        SceneObj::Infantry {
            cx: 14.8,
            cy: 15.4,
            id: "MEAUREL",
            facing: 2,
            color: "Cobalt",
        },
        SceneObj::Infantry {
            cx: 15.6,
            cy: 16.0,
            id: "MEWARD",
            facing: 2,
            color: "Cobalt",
        },
        SceneObj::Infantry {
            cx: 15.2,
            cy: 16.6,
            id: "MEARC",
            facing: 2,
            color: "Cobalt",
        },
        // Kiln Combine forward outpost & armored assault (Scarlet, dry ground cy >= 9.5)
        SceneObj::Building {
            cx: 21.4,
            cy: 10.6,
            style: Style::Kiln,
            role: Role::Power,
            turret: None,
            color: "Scarlet",
        },
        SceneObj::Building {
            cx: 19.2,
            cy: 11.4,
            style: Style::Kiln,
            role: Role::Gun,
            turret: Some("KITURR"),
            color: "Scarlet",
        },
        SceneObj::Vehicle {
            cx: 19.8,
            cy: 16.2,
            id: "KIANVIL",
            facing: 0xB800,
            turret: 0xB800,
            color: "Scarlet",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 21.4,
            cy: 18.2,
            id: "KIANVIL",
            facing: 0xB600,
            turret: 0xB600,
            color: "Scarlet",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 20.6,
            cy: 14.0,
            id: "KIRIVET",
            facing: 0xBA00,
            turret: 0xB800,
            color: "Scarlet",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 22.8,
            cy: 15.8,
            id: "KIRATTLE",
            facing: 0xB800,
            turret: 0xB800,
            color: "Scarlet",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 23.8,
            cy: 17.6,
            id: "KITHUMP",
            facing: 0xB800,
            turret: 0xB800,
            color: "Scarlet",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 17.8,
            cy: 10.6,
            id: "KIBOMB",
            facing: 0xB400,
            turret: 0xB400,
            color: "Scarlet",
            lift: 60,
        },
        SceneObj::Infantry {
            cx: 19.8,
            cy: 19.2,
            id: "KIFOREM",
            facing: 6,
            color: "Scarlet",
        },
        SceneObj::Infantry {
            cx: 20.8,
            cy: 19.8,
            id: "KISTOKE",
            facing: 6,
            color: "Scarlet",
        },
        SceneObj::Infantry {
            cx: 21.5,
            cy: 19.3,
            id: "KIBURN",
            facing: 6,
            color: "Scarlet",
        },
        // Scenic Temperate woods (all strictly on dry ground)
        SceneObj::Tree {
            cx: 2.0,
            cy: 11.2,
            theater: Theater::Temperate,
            variant: 4,
        },
        SceneObj::Tree {
            cx: 3.4,
            cy: 19.6,
            theater: Theater::Temperate,
            variant: 1,
        },
        SceneObj::Tree {
            cx: 5.4,
            cy: 20.8,
            theater: Theater::Temperate,
            variant: 3,
        },
        SceneObj::Tree {
            cx: 14.2,
            cy: 9.8,
            theater: Theater::Temperate,
            variant: 2,
        },
        SceneObj::Tree {
            cx: 15.8,
            cy: 9.5,
            theater: Theater::Temperate,
            variant: 5,
        },
        SceneObj::Tree {
            cx: 23.8,
            cy: 12.2,
            theater: Theater::Temperate,
            variant: 4,
        },
        SceneObj::Tree {
            cx: 16.5,
            cy: 23.4,
            theater: Theater::Temperate,
            variant: 0,
        },
        SceneObj::Tree {
            cx: 18.0,
            cy: 23.8,
            theater: Theater::Temperate,
            variant: 6,
        },
        // Combat explosions
        SceneObj::Effect {
            cx: 19.8,
            cy: 16.2,
            name: "ZAPL",
            frame: 2,
            alpha: 0.92,
            lift: 18,
        },
        SceneObj::Effect {
            cx: 17.3,
            cy: 17.9,
            name: "BOOMM",
            frame: 3,
            alpha: 0.9,
            lift: 16,
        },
    ];
    let prism = beam_start(&objs, "MEHEVY");
    let halo = beam_start(&objs, "MEHALO");
    draw_sorted_objects(&mut canvas, objs);

    // Prism Column cyan laser striking the lead Anvil
    let target = Canvas::iso(19.8, 16.2);
    canvas.draw_beam(
        prism,
        (target.0 - 4, target.1 - 16),
        [0.85, 1.0, 1.0],
        [0.12, 0.85, 1.0],
    );
    // Halo Tank firing cyan beam
    let target2 = Canvas::iso(20.6, 14.0);
    canvas.draw_beam(
        halo,
        (target2.0 - 4, target2.1 - 14),
        [0.85, 1.0, 1.0],
        [0.10, 0.78, 1.0],
    );

    (SCENE_W as u32, SCENE_H as u32, canvas.rgb)
}

/// Scene 2: Verdant Choir walker stronghold & psionic assault on New Urban streets
/// contesting purple crystal gems against Meridian Compact forces.
fn scene_choir_urban() -> (u32, u32, Vec<u8>) {
    let mut canvas = Canvas::new(SCENE_W, SCENE_H);
    paint_isometric_terrain(&mut canvas, Theater::NewUrban, |cx, cy| {
        let canal = (cy - 22.8).abs() < 1.5;
        let street = (cx - 16.5).abs() < 1.4 || (cy - 15.8).abs() < 1.3 || (cy - 7.8).abs() < 1.1;
        let g = if street {
            Ground::Pave
        } else if ((cx.floor() as i32 + cy.floor() as i32) & 3) == 0 {
            Ground::Rough
        } else {
            Ground::Clear
        };
        (canal, g, 0.0)
    });

    place_ore_patch(
        &mut canvas,
        true,
        &[
            (17.6, 17.4),
            (18.5, 17.8),
            (19.2, 18.6),
            (18.0, 19.0),
            (17.2, 18.4),
            (19.6, 17.6),
        ],
    );

    let objs = vec![
        // Authentic New Urban city blocks framing the upper avenue
        SceneObj::Civil {
            cx: 2.2,
            cy: 11.4,
            civil: Civil::Flats,
        },
        SceneObj::Civil {
            cx: 5.4,
            cy: 10.6,
            civil: Civil::Hotel,
        },
        SceneObj::Civil {
            cx: 8.6,
            cy: 10.6,
            civil: Civil::Tower,
        },
        SceneObj::Civil {
            cx: 11.8,
            cy: 10.6,
            civil: Civil::Twin(0),
        },
        SceneObj::Civil {
            cx: 14.2,
            cy: 10.6,
            civil: Civil::Shop,
        },
        SceneObj::Civil {
            cx: 3.4,
            cy: 6.4,
            civil: Civil::Shop,
        },
        SceneObj::Civil {
            cx: 6.8,
            cy: 4.8,
            civil: Civil::Twin(1),
        },
        SceneObj::Civil {
            cx: 10.4,
            cy: 4.4,
            civil: Civil::Cinema,
        },
        SceneObj::Civil {
            cx: 13.8,
            cy: 3.8,
            civil: Civil::Terrace,
        },
        SceneObj::Civil {
            cx: 17.6,
            cy: 4.8,
            civil: Civil::Store,
        },
        SceneObj::Civil {
            cx: 12.2,
            cy: 12.8,
            civil: Civil::Pump,
        },
        SceneObj::Tree {
            cx: 4.2,
            cy: 12.4,
            theater: Theater::NewUrban,
            variant: 2,
        },
        SceneObj::Tree {
            cx: 10.4,
            cy: 12.5,
            theater: Theater::NewUrban,
            variant: 0,
        },
        SceneObj::Tree {
            cx: 15.0,
            cy: 7.0,
            theater: Theater::NewUrban,
            variant: 4,
        },
        // Verdant Choir compound (Leaf green, right side)
        SceneObj::Building {
            cx: 21.0,
            cy: 10.5,
            style: Style::Choir,
            role: Role::Yard,
            turret: None,
            color: "Leaf",
        },
        SceneObj::Building {
            cx: 24.0,
            cy: 12.8,
            style: Style::Choir,
            role: Role::Strike,
            turret: None,
            color: "Leaf",
        },
        SceneObj::Building {
            cx: 18.2,
            cy: 11.4,
            style: Style::Choir,
            role: Role::Power,
            turret: None,
            color: "Leaf",
        },
        SceneObj::Building {
            cx: 21.8,
            cy: 15.2,
            style: Style::Choir,
            role: Role::Heavy,
            turret: None,
            color: "Leaf",
        },
        // Verdant Choir walkers & hero
        SceneObj::Vehicle {
            cx: 18.8,
            cy: 15.0,
            id: "VCBEHEM",
            facing: 0xB200,
            turret: 0xB200,
            color: "Leaf",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 16.8,
            cy: 13.8,
            id: "VCBEETLE",
            facing: 0xB000,
            turret: 0xB000,
            color: "Leaf",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 21.4,
            cy: 18.2,
            id: "VCSNAIL",
            facing: 0xB800,
            turret: 0xB800,
            color: "Leaf",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 19.4,
            cy: 12.6,
            id: "VCMOTH",
            facing: 0xB400,
            turret: 0xB400,
            color: "Leaf",
            lift: 54,
        },
        SceneObj::Vehicle {
            cx: 15.2,
            cy: 11.5,
            id: "VCWASP",
            facing: 0xA800,
            turret: 0xA800,
            color: "Leaf",
            lift: 48,
        },
        SceneObj::Infantry {
            cx: 17.0,
            cy: 15.6,
            id: "VCCANTOR",
            facing: 6,
            color: "Leaf",
        },
        SceneObj::Infantry {
            cx: 17.8,
            cy: 16.2,
            id: "VCACOLY",
            facing: 6,
            color: "Leaf",
        },
        SceneObj::Infantry {
            cx: 16.3,
            cy: 16.4,
            id: "VCHOUND",
            facing: 6,
            color: "Leaf",
        },
        // Meridian & Kiln contenders on left
        SceneObj::Vehicle {
            cx: 11.8,
            cy: 16.5,
            id: "MEHALO",
            facing: 0x3600,
            turret: 0x3600,
            color: "Sky",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 13.0,
            cy: 18.4,
            id: "MEVIGIL",
            facing: 0x3600,
            turret: 0x3600,
            color: "Sky",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 10.6,
            cy: 19.6,
            id: "MEBARGE",
            facing: 0x3200,
            turret: 0x3200,
            color: "Sky",
            lift: 0,
        },
        SceneObj::Infantry {
            cx: 13.5,
            cy: 16.0,
            id: "MEAEGIS",
            facing: 2,
            color: "Sky",
        },
        SceneObj::Infantry {
            cx: 12.6,
            cy: 15.4,
            id: "MEAEGIS",
            facing: 2,
            color: "Sky",
        },
        SceneObj::Tree {
            cx: 8.2,
            cy: 14.5,
            theater: Theater::NewUrban,
            variant: 1,
        },
        SceneObj::Tree {
            cx: 9.0,
            cy: 21.0,
            theater: Theater::NewUrban,
            variant: 3,
        },
        SceneObj::Tree {
            cx: 24.5,
            cy: 19.2,
            theater: Theater::NewUrban,
            variant: 2,
        },
        SceneObj::Effect {
            cx: 14.8,
            cy: 16.8,
            name: "SPLATL",
            frame: 2,
            alpha: 0.9,
            lift: 14,
        },
        SceneObj::Effect {
            cx: 13.0,
            cy: 18.4,
            name: "PSYRING",
            frame: 2,
            alpha: 0.85,
            lift: 22,
        },
    ];
    let screamer = beam_start(&objs, "VCHEVY");
    draw_sorted_objects(&mut canvas, objs);

    // Acid/electric arc from Choir Screamer tower
    let target = Canvas::iso(11.8, 16.5);
    canvas.draw_beam(
        screamer,
        (target.0 + 6, target.1 - 14),
        [0.85, 1.0, 0.72],
        [0.24, 0.92, 0.35],
    );

    (SCENE_W as u32, SCENE_H as u32, canvas.rgb)
}

/// Scene 3: Land, sea and air engagement along a Temperate shoreline.
fn scene_naval_coastal() -> (u32, u32, Vec<u8>) {
    let mut canvas = Canvas::new(SCENE_W, SCENE_H);
    paint_isometric_terrain(&mut canvas, Theater::Temperate, |cx, cy| {
        let shore = cx + 0.55 * cy;
        let wet = shore > 23.0 + 1.2 * (cy * 0.4).sin();
        let beach = !wet && shore > 21.4 + 1.2 * (cy * 0.4).sin();
        let road = !wet
            && !beach
            && ((cy - 15.5).abs() < 1.0 || (cx - 10.2).abs() < 0.95 && cy > 4.5 && cy < 16.5);
        let g = if beach {
            Ground::Sand
        } else if road {
            Ground::Pave
        } else {
            Ground::Clear
        };
        (wet, g, 0.0)
    });

    place_ore_patch(
        &mut canvas,
        false,
        &[
            (6.0, 5.2),
            (6.9, 4.8),
            (7.7, 5.4),
            (6.5, 6.2),
            (7.4, 6.4),
            (5.5, 6.0),
        ],
    );

    // Draw subtle water wakes beneath ships before pasting hulls
    for &(cx, cy, rx, ry) in &[
        (17.2, 17.2, 42.0, 20.0),
        (21.2, 15.0, 34.0, 16.0),
        (18.6, 19.6, 44.0, 21.0),
        (21.2, 17.8, 36.0, 17.0),
        (22.6, 12.6, 30.0, 14.0),
        (14.8, 21.0, 30.0, 14.0),
    ] {
        let (sx, sy) = Canvas::iso(cx, cy);
        canvas.draw_wake(sx, sy - 4, rx, ry);
    }

    let objs = vec![
        // Upper coastal headland base (all well inland of the beach)
        SceneObj::Building {
            cx: 4.8,
            cy: 10.4,
            style: Style::Kiln,
            role: Role::Yard,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 2.2,
            cy: 11.4,
            style: Style::Kiln,
            role: Role::Power,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 8.6,
            cy: 8.0,
            style: Style::Kiln,
            role: Role::Refinery,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 12.2,
            cy: 6.2,
            style: Style::Kiln,
            role: Role::Barracks,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 15.8,
            cy: 5.4,
            style: Style::Kiln,
            role: Role::Factory,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Civil {
            cx: 14.4,
            cy: 2.4,
            civil: Civil::Pump,
        },
        SceneObj::Vehicle {
            cx: 7.4,
            cy: 6.6,
            id: "KIHAUL",
            facing: 0,
            turret: 0,
            color: "Tangerine",
            lift: 0,
        },
        // Coastal strategic facilities & slipway
        SceneObj::Building {
            cx: 9.2,
            cy: 14.2,
            style: Style::Kiln,
            role: Role::Strike,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 11.8,
            cy: 11.4,
            style: Style::Kiln,
            role: Role::Pad,
            turret: None,
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 14.5,
            cy: 14.8,
            style: Style::Kiln,
            role: Role::Flak,
            turret: Some("KIFLAKT"),
            color: "Tangerine",
        },
        SceneObj::Building {
            cx: 17.6,
            cy: 12.6,
            style: Style::Kiln,
            role: Role::Dock,
            turret: None,
            color: "Tangerine",
        },
        // Amphibious landing & naval clash (fully framed inside the viewport)
        SceneObj::Vehicle {
            cx: 14.8,
            cy: 21.0,
            id: "MEBARGE",
            facing: 0xC200,
            turret: 0xC200,
            color: "Cobalt",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 17.2,
            cy: 17.2,
            id: "KIDREAD",
            facing: 0x3000,
            turret: 0x3000,
            color: "Tangerine",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 21.2,
            cy: 15.0,
            id: "KITUG",
            facing: 0x3400,
            turret: 0x3400,
            color: "Tangerine",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 18.6,
            cy: 19.6,
            id: "MESPIRE",
            facing: 0xB200,
            turret: 0xB200,
            color: "Cobalt",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 21.2,
            cy: 17.8,
            id: "VCKRAKEN",
            facing: 0xB600,
            turret: 0xB600,
            color: "Leaf",
            lift: 0,
        },
        SceneObj::Vehicle {
            cx: 22.6,
            cy: 12.6,
            id: "VCEEL",
            facing: 0xA800,
            turret: 0xA800,
            color: "Leaf",
            lift: 0,
        },
        // Air cover overhead
        SceneObj::Vehicle {
            cx: 16.0,
            cy: 14.8,
            id: "MESWIFT",
            facing: 0xC800,
            turret: 0xC800,
            color: "Cobalt",
            lift: 64,
        },
        SceneObj::Vehicle {
            cx: 13.0,
            cy: 17.6,
            id: "MEKITE",
            facing: 0xD200,
            turret: 0xD200,
            color: "Cobalt",
            lift: 48,
        },
        SceneObj::Vehicle {
            cx: 20.6,
            cy: 11.0,
            id: "KIGYRO",
            facing: 0x4200,
            turret: 0x4200,
            color: "Tangerine",
            lift: 52,
        },
        // Headland woods
        SceneObj::Tree {
            cx: 3.0,
            cy: 7.4,
            theater: Theater::Temperate,
            variant: 1,
        },
        SceneObj::Tree {
            cx: 4.2,
            cy: 6.2,
            theater: Theater::Temperate,
            variant: 3,
        },
        SceneObj::Tree {
            cx: 10.6,
            cy: 3.4,
            theater: Theater::Temperate,
            variant: 5,
        },
        SceneObj::Tree {
            cx: 17.8,
            cy: 2.8,
            theater: Theater::Temperate,
            variant: 2,
        },
        SceneObj::Tree {
            cx: 8.5,
            cy: 18.4,
            theater: Theater::Temperate,
            variant: 2,
        },
        SceneObj::Tree {
            cx: 10.2,
            cy: 19.6,
            theater: Theater::Temperate,
            variant: 4,
        },
        SceneObj::Tree {
            cx: 7.4,
            cy: 11.6,
            theater: Theater::Temperate,
            variant: 0,
        },
        SceneObj::Effect {
            cx: 17.9,
            cy: 16.9,
            name: "SPLASH2",
            frame: 2,
            alpha: 0.9,
            lift: 8,
        },
        SceneObj::Effect {
            cx: 16.5,
            cy: 14.5,
            name: "BOOMAIR",
            frame: 2,
            alpha: 0.9,
            lift: 44,
        },
    ];
    let spire = beam_start(&objs, "MESPIRE");
    draw_sorted_objects(&mut canvas, objs);

    let dread = Canvas::iso(17.2, 17.2);
    canvas.draw_beam(
        spire,
        (dread.0 + 4, dread.1 - 14),
        [0.85, 1.0, 1.0],
        [0.12, 0.85, 1.0],
    );

    (SCENE_W as u32, SCENE_H as u32, canvas.rgb)
}

/// Renders all 28 free-pack battlefield previews with high-contrast cyan/white
/// start beacons that stay distinct from gold ore and purple gems.
fn render_maps(dir: &Path) -> Result<usize, String> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let rendered: Vec<(&'static str, Vec<u8>)> = std::thread::scope(|scope| {
        let hands: Vec<_> = (0..threads)
            .map(|t| {
                scope.spawn(move || {
                    maps::MAPS
                        .iter()
                        .skip(t)
                        .step_by(threads)
                        .map(|m| {
                            let f = m.field();
                            let (pw, ph) = (2 * m.size.0, m.size.1);
                            let px = f.preview(pw, ph);
                            let (w, h) = (pw as usize, (ph * 2) as usize);
                            let mut rgb: Vec<u8> =
                                px.chunks(w * 3).flat_map(|r| [r, r].concat()).collect();
                            draw_start_beacons(&mut rgb, w, h, m.size.0, &f.starts);
                            (m.file, sprite::png(w as u32, h as u32, &rgb))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hands
            .into_iter()
            .flat_map(|h| h.join().expect("map preview thread"))
            .collect()
    });
    for (file, png) in &rendered {
        let path = dir.join(format!("{file}.png"));
        fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(rendered.len())
}

/// Marks each start position with a high-contrast white-core cyan beacon
/// framed in deep charcoal so it never blends with gold ore or purple crystals.
fn draw_start_beacons(rgb: &mut [u8], w: usize, h: usize, map_w: i32, starts: &[(i32, i32)]) {
    for &(sx, sy) in starts {
        let cx = sx - sy + map_w;
        let cy = sx + sy - map_w - 1;
        for dy in -6..=6i32 {
            for dx in -6..=6i32 {
                let dist = dx.abs() + dy.abs();
                if dist > 6 {
                    continue;
                }
                let (x, y) = (cx + dx, cy + dy);
                if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
                    continue;
                }
                let at = (y as usize * w + x as usize) * 3;
                let color = if dist <= 2 {
                    [255, 255, 255]
                } else if dist <= 4 {
                    [56, 217, 245]
                } else {
                    [11, 13, 17]
                };
                rgb[at..at + 3].copy_from_slice(&color);
            }
        }
    }
}

/// Exports 6 iconic unit voice replies and 6-second mono fade-out previews of
/// all 9 synthesized soundtrack tracks as browser-native WAV files.
fn render_audio_previews(dir: &Path) -> Result<usize, String> {
    let mut count = 0;

    // 6 flagship unit voice clips (selection reply take 0)
    for &unit_id in VOICE_PREVIEW_IDS {
        if let Some(resp) = text::responses().find(|r| r.unit == unit_id && r.action == "Select") {
            let pcm = resp.take(0);
            let path = dir.join(format!("voice-{unit_id}.wav"));
            fs::write(&path, pcm.to_wav()).map_err(|e| format!("{}: {e}", path.display()))?;
            count += 1;
        }
    }

    // 9 soundtrack previews (6 seconds, downmixed to mono with smooth fade-out)
    let tracks: Vec<(usize, Vec<u8>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..text::TUNES.len())
            .map(|idx| {
                scope.spawn(move || {
                    let full = audio::tune(idx);
                    let preview = trim_mono_preview(&full, 6.0, 0.85);
                    (idx + 1, preview.to_wav())
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("music preview thread"))
            .collect()
    });
    for (num, wav) in tracks {
        let path = dir.join(format!("track-{num:02}.wav"));
        fs::write(&path, wav).map_err(|e| format!("{}: {e}", path.display()))?;
        count += 1;
    }

    Ok(count)
}

fn trim_mono_preview(pcm: &Pcm, seconds: f32, fade_secs: f32) -> Pcm {
    let ch = usize::from(pcm.channels.max(1));
    let total_frames = pcm.frames();
    let keep = ((pcm.sample_rate as f32 * seconds) as usize).min(total_frames);
    let fade = ((pcm.sample_rate as f32 * fade_secs) as usize).min(keep);
    let fade_in = ((pcm.sample_rate as f32 * 0.05) as usize).min(keep);
    let mut mono = Vec::with_capacity(keep);
    for f in 0..keep {
        let mut acc = 0i32;
        for c in 0..ch {
            acc += i32::from(pcm.samples[f * ch + c]);
        }
        let mut s = (acc as f32) / (ch as f32);
        if f < fade_in && fade_in > 0 {
            s *= f as f32 / fade_in as f32;
        }
        if f + fade > keep && fade > 0 {
            let rem = (keep - f) as f32 / fade as f32;
            s *= rem;
        }
        mono.push(s.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16);
    }
    Pcm {
        sample_rate: pcm.sample_rate,
        channels: 1,
        samples: mono,
    }
}

type Sections = BTreeMap<String, BTreeMap<String, String>>;

fn parse_ini(text: &str) -> Sections {
    let mut out: Sections = BTreeMap::new();
    let mut cur = String::new();
    for raw in text.lines() {
        let line = raw.split(';').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            cur = name.trim().to_owned();
            out.entry(cur.clone()).or_default();
        } else if let Some((k, v)) = line.split_once('=')
            && !cur.is_empty()
        {
            out.entry(cur.clone())
                .or_default()
                .insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    out
}

fn get<'a>(ini: &'a Sections, sec: &str, key: &str) -> &'a str {
    ini.get(sec)
        .and_then(|m| m.get(key))
        .map(String::as_str)
        .unwrap_or("")
}

fn get_i32(ini: &Sections, sec: &str, key: &str) -> i32 {
    get(ini, sec, key).parse().unwrap_or(0)
}

fn is_yes(ini: &Sections, sec: &str, key: &str) -> bool {
    get(ini, sec, key).eq_ignore_ascii_case("yes")
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_str_list(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|s| json_str(s)).collect();
    format!("[{}]", parts.join(", "))
}

fn theater_label(t: Theater) -> &'static str {
    match t {
        Theater::Temperate => "Temperate",
        Theater::Snow => "Snow",
        Theater::Urban => "Urban",
        Theater::Desert => "Desert",
        Theater::NewUrban => "New Urban",
        Theater::Lunar => "Lunar",
    }
}

struct WeaponMeta {
    json: String,
    hits_ground: bool,
    hits_air: bool,
    dps: f32,
    range: f32,
}

fn parse_verses(
    ini: &Sections,
    warhead: &str,
    aa: bool,
    ag: bool,
) -> (i32, i32, i32, i32, Vec<String>, Vec<String>) {
    let raw = get(ini, warhead, "Verses");
    let vals: Vec<i32> = raw
        .split(',')
        .map(|s| s.trim().trim_end_matches('%').parse::<i32>().unwrap_or(100))
        .collect();
    if vals.len() < 9 {
        return (100, 100, 100, 100, Vec::new(), Vec::new());
    }
    // 0:none 1:flak 2:plate | 3:light | 4:medium 5:heavy | 6:wood 7:steel 8:concrete
    let infantry = ((vals[0] + vals[1] + vals[2]) as f32 / 3.0).round() as i32;
    let light = vals[3];
    let heavy = ((vals[4] + vals[5]) as f32 / 2.0).round() as i32;
    let building = ((vals[6] + vals[7] + vals[8]) as f32 / 3.0).round() as i32;

    let mut strong = Vec::new();
    let mut weak = Vec::new();
    if aa && !ag {
        // Dedicated anti-air weapons only engage airborne units (all Free Pack
        // aircraft use Light armor); never recommend ground targets.
        if light >= 85 {
            strong.push("Aircraft (Light)".to_owned());
        } else if light < 45 {
            weak.push("Aircraft (Light)".to_owned());
        }
    } else {
        for (label, pct) in [
            ("Infantry", infantry),
            ("Light Armor", light),
            ("Heavy Armor", heavy),
            ("Buildings", building),
        ] {
            if pct >= 85 {
                strong.push(label.to_owned());
            } else if pct < 45 {
                weak.push(label.to_owned());
            }
        }
        if aa && light >= 85 {
            strong.push("Aircraft".to_owned());
        }
    }
    (infantry, light, heavy, building, strong, weak)
}

fn format_weapon(ini: &Sections, id: &str, block_land_targeting: bool) -> Option<WeaponMeta> {
    if id.is_empty() || !ini.contains_key(id) {
        return None;
    }
    let damage = get_i32(ini, id, "Damage");
    let rof = get_i32(ini, id, "ROF").max(1);
    let rof_secs = rof as f32 / 15.0;
    let range_str = get(ini, id, "Range");
    let range: f32 = range_str.parse().unwrap_or(0.0);
    let min_range = get(ini, id, "MinimumRange");
    let burst = get(ini, id, "Burst").parse::<i32>().unwrap_or(1);
    let dps = (damage * burst) as f32 / rof_secs;
    let proj = get(ini, id, "Projectile");
    let warhead = get(ini, id, "Warhead");
    let aa = is_yes(ini, proj, "AA");
    let ag = !block_land_targeting && !get(ini, proj, "AG").eq_ignore_ascii_case("no");
    let arcing = is_yes(ini, proj, "Arcing");
    let laser = is_yes(ini, id, "IsLaser");
    let electric = is_yes(ini, id, "IsElectricBolt");
    let area_fire = is_yes(ini, id, "AreaFire");
    let mind_control = is_yes(ini, warhead, "MindControl");
    let spread = get(ini, warhead, "CellSpread");
    let (v_inf, v_light, v_heavy, v_bld, strong_vs, weak_vs) = parse_verses(ini, warhead, aa, ag);

    let mut flags = Vec::new();
    if aa && !ag {
        flags.push("Anti-Air Only".to_owned());
    } else if aa {
        flags.push("Ground & Air".to_owned());
    } else {
        flags.push("Ground".to_owned());
    }
    if laser {
        flags.push("Beam".to_owned());
    }
    if electric {
        flags.push("Arc Bolt".to_owned());
    }
    if arcing {
        flags.push("Indirect Arc".to_owned());
    }
    if mind_control {
        flags.push("Mind Control".to_owned());
    }
    if area_fire {
        flags.push("Area Pulse".to_owned());
    }
    if !spread.is_empty() && spread != ".3" && spread != "0.3" && spread != ".4" {
        flags.push(format!("Splash {spread}"));
    }
    if burst > 1 {
        flags.push(format!("{burst}x Burst"));
    }

    let json = format!(
        "{{\"id\":{},\"name\":{},\"warhead\":{},\"damage\":{damage},\"rof\":{rof},\"rofSeconds\":{rof_secs:.2},\"dps\":{dps:.1},\"range\":{},\"rangeNum\":{range:.2},\"minRange\":{},\"burst\":{burst},\"aa\":{aa},\"ag\":{ag},\"flags\":{},\"verses\":{{\"infantry\":{v_inf},\"light\":{v_light},\"heavy\":{v_heavy},\"building\":{v_bld}}},\"strongVs\":{},\"weakVs\":{}}}",
        json_str(id),
        json_str(&humanize_weapon(id)),
        json_str(warhead),
        json_str(range_str),
        json_str(min_range),
        json_str_list(&flags),
        json_str_list(&strong_vs),
        json_str_list(&weak_vs),
    );
    Some(WeaponMeta {
        json,
        hits_ground: ag,
        hits_air: aa,
        dps,
        range,
    })
}

fn humanize_weapon(id: &str) -> String {
    let mut out = String::new();
    for (i, ch) in id.chars().enumerate() {
        if i > 0 && ch.is_uppercase() {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn resolve_prereqs(raw: &str, side_prefix: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|token| {
            let mapped = match token {
                "POWER" => format!("{side_prefix}POWR"),
                "PROC" => format!("{side_prefix}REFN"),
                "BARRACKS" => format!("{side_prefix}BARR"),
                "FACTORY" => format!("{side_prefix}FACT"),
                "RADAR" => format!("{side_prefix}RADR"),
                "TECH" => format!("{side_prefix}LABO"),
                other => other.to_owned(),
            };
            let name = rules::name_of(&mapped);
            if name == "?" { mapped } else { name.to_owned() }
        })
        .collect()
}

fn unit_role_and_blurb(id: &str) -> (&'static str, &'static str, &'static str) {
    match id {
        "MEWARD" => (
            "line_infantry",
            "Line Infantry",
            "Rifle trooper equipped with a pulse rifle; can garrison civilian buildings.",
        ),
        "MEARC" => (
            "anti_armor_infantry",
            "Anti-Armor & AA",
            "Fires homing arc darts against both vehicles and aircraft.",
        ),
        "MEWRIGHT" => (
            "engineer",
            "Engineer",
            "Captures enemy and neutral structures, repairs damaged friendly buildings, and restores bridges.",
        ),
        "MEAEGIS" => (
            "heavy_infantry",
            "Heavy Trooper",
            "Crush-proof plated soldier armed with a short-range beam lance.",
        ),
        "MEAUREL" => (
            "hero",
            "Hero Commando",
            "Single-limit commando carrying a long-range sun lance, anti-air flare launcher, C4 charges, and self-healing.",
        ),
        "KISTOKE" => (
            "line_infantry",
            "Line Infantry",
            "Low-cost automatic rifleman suited for early pressure and garrisoning urban blocks.",
        ),
        "KIBOIL" => (
            "anti_armor_infantry",
            "Anti-Armor & AA",
            "Heavy flak-armored trooper firing rockets at armor and aircraft.",
        ),
        "KIFITTER" => (
            "engineer",
            "Engineer",
            "Captures neutral oil pumps and rival structures, or repairs friendly buildings instantaneously.",
        ),
        "KIBURN" => (
            "heavy_infantry",
            "Close Assault",
            "Short-range flame trooper whose fuel tank detonates in a fiery blast on death.",
        ),
        "KIFOREM" => (
            "hero",
            "Hero Commando",
            "Heavily armored single-limit commando with a rapid rivet cannon, C4 demolition, and self-healing.",
        ),
        "VCACOLY" => (
            "line_infantry",
            "Line Infantry",
            "Fast self-healing thorn rifleman that excels at garrisoning and skirmish raids.",
        ),
        "VCSPIT" => (
            "anti_armor_infantry",
            "Anti-Armor & AA",
            "Self-healing specialist launching corrosive seeker spores at armor and aircraft.",
        ),
        "VCGRAFT" => (
            "engineer",
            "Engineer",
            "Captures neutral tech buildings and enemy structures or mends damaged Choir works.",
        ),
        "VCHOUND" => (
            "heavy_infantry",
            "Scout & Anti-Infantry",
            "Swift self-healing hound that shreds enemy infantry in melee and detects disguises.",
        ),
        "VCCANTOR" => (
            "hero",
            "Psionic Hero",
            "Single-limit psionic commander that takes control of enemy units and deploys to unleash a hostile-only shriek.",
        ),
        "MEFOUND" => (
            "mcv",
            "Mobile Construction Yard",
            "Deploys into a Compact Yard to establish or relocate a base.",
        ),
        "MEGLEAN" => (
            "harvester",
            "Ore Harvester",
            "Hovering mineral collector that ferries ore and crystal loads back to the Ore Lock.",
        ),
        "MESKIFF" => (
            "light_armor",
            "Fast Assault Tank",
            "Swift hovercraft firing lance bolts for flanking maneuvers and harvester raids.",
        ),
        "MEHALO" => (
            "heavy_armor",
            "Heavy Beam Tank",
            "Armored main battle tank whose rotating emitter cuts through heavy armor with cyan beams.",
        ),
        "MEVIGIL" => (
            "anti_air_vehicle",
            "Anti-Air & Scout",
            "Fast dual-role patrol craft pairing a ground pulse gun with a dedicated long-range anti-air flak launcher.",
        ),
        "MELENS" => (
            "artillery",
            "Long-Range Siege",
            "Precision beam carriage firing high-intensity split beams from far outside base defense range.",
        ),
        "MEBARGE" => (
            "transport",
            "Amphibious Transport",
            "Hover transport carrying up to 8 infantry or vehicles across both land and open water.",
        ),
        "MEKITE" => (
            "hover_flyer",
            "Airborne Raider",
            "Agile jumpjet craft that cruises over cliffs and water to harass ground and air targets.",
        ),
        "MEKEEL" => (
            "destroyer",
            "Naval Escort",
            "Fast warship combining deck bolts with long-range anti-air fire to screen fleets.",
        ),
        "MESPIRE" => (
            "capital_ship",
            "Siege Warship",
            "Long-range capital vessel projecting devastating split beams deep inland from the coast.",
        ),
        "MESWIFT" => (
            "strike_aircraft",
            "Strike Fighter",
            "High-speed pad-launched fighter delivering rapid double dart salvos.",
        ),
        "KIWORKS" => (
            "mcv",
            "Mobile Construction Yard",
            "Heavily armored tracked yard carrier that deploys into a Works Yard.",
        ),
        "KIHAUL" => (
            "harvester",
            "Ore Harvester",
            "High-capacity heavy tracked hauler built to survive raids while harvesting ore.",
        ),
        "KIRIVET" => (
            "light_armor",
            "Main Battle Tank",
            "Durable tracked gun carrier with heavy armor and armor-piercing shells.",
        ),
        "KIANVIL" => (
            "heavy_armor",
            "Heavy Assault Tank",
            "Self-healing twin-barrel juggernaut armed with dual cannons and anti-air rocket racks.",
        ),
        "KIRATTLE" => (
            "anti_air_vehicle",
            "Anti-Air & Anti-Infantry",
            "Rapid-fire turret vehicle shredding infantry on the ground and aircraft overhead.",
        ),
        "KITHUMP" => (
            "artillery",
            "Siege Mortar",
            "Lobbed high-explosive mortar that reaches over slopes and walls to demolish fortified bases.",
        ),
        "KICRATE" => (
            "transport",
            "Amphibious Transport",
            "Heavy hover barge carrying up to 10 slots of troops and armor across land and sea.",
        ),
        "KIGYRO" => (
            "hover_flyer",
            "Airborne Gunship",
            "Rotary gunship strafing ground troops and intercepting aircraft from aloft.",
        ),
        "KITUG" => (
            "destroyer",
            "Naval Escort",
            "Steam-driven ironclad pairing heavy deck shells with flak air cover.",
        ),
        "KIDREAD" => (
            "capital_ship",
            "Siege Battleship",
            "Massive artillery warship raining twin long-range mortar salvos across coastal strongholds.",
        ),
        "KIBOMB" => (
            "strike_aircraft",
            "Heavy Bomber",
            "Tough three-bomb strike aircraft releasing guided high-explosive bombs on attack runs.",
        ),
        "VCMOTHER" => (
            "mcv",
            "Mobile Construction Yard",
            "Self-healing mobile pod that roots into a Mother House.",
        ),
        "VCGRAZE" => (
            "harvester",
            "Ore Harvester",
            "Self-healing legged collector harvesting ore and crystals for the Retort House.",
        ),
        "VCBEETLE" => (
            "light_armor",
            "Assault Walker",
            "Agile self-healing walker spitting corrosive acid bolts at enemy armor.",
        ),
        "VCBEHEM" => (
            "heavy_armor",
            "Heavy Siege Walker",
            "Self-healing heavy walker combining area bile blasts with twin anti-air quill volleys.",
        ),
        "VCTHORN" => (
            "anti_air_vehicle",
            "Anti-Air & Anti-Infantry",
            "Nimble self-healing walker firing thorn bursts at ground targets and quill volleys at aircraft.",
        ),
        "VCSNAIL" => (
            "artillery",
            "Siege Artillery",
            "Armored self-healing mortar walker lobbing heavy corrosive bile shells over slopes.",
        ),
        "VCLOUSE" => (
            "transport",
            "Amphibious Transport",
            "Self-healing amphibious walker carrying up to 8 slots across land and sea.",
        ),
        "VCWASP" => (
            "hover_flyer",
            "Airborne Striker",
            "Fastest airborne skirmisher, swooping in with dual bursts against land and air.",
        ),
        "VCEEL" => (
            "destroyer",
            "Naval Escort",
            "Swift self-healing electric warship jolting surface foes while launching anti-air quills.",
        ),
        "VCKRAKEN" => (
            "capital_ship",
            "Siege Leviathan",
            "Heavily armored naval artillery vessel hurling long-range bile salvos onto coastal bases.",
        ),
        "VCMOTH" => (
            "strike_aircraft",
            "Strike Flyer",
            "Self-healing airborne bomber releasing dual payloads of corrosive bile dust.",
        ),
        _ => ("other", "Unit", "Original Glasnost Free Pack combatant."),
    }
}

fn building_role_and_blurb(id: &str) -> (&'static str, &'static str, &'static str) {
    if id.ends_with("WALL") {
        return (
            "wall",
            "Perimeter Wall",
            "Defensive barrier blocking enemy ground vehicles and low-trajectory shells.",
        );
    }
    match &id[2..] {
        "YARD" => (
            "yard",
            "Construction Yard",
            "Heart of the base; builds structures and can pack back up into a Mobile Construction Yard.",
        ),
        "POWR" => (
            "power",
            "Power Generator",
            "Supplies electrical power to keep radar, defenses, and superweapons running at full speed.",
        ),
        "REFN" => (
            "refinery",
            "Ore Refinery",
            "Processes harvested ore and crystals into credits; comes with one free harvester on completion.",
        ),
        "BARR" => (
            "barracks",
            "Infantry Barracks",
            "Trains infantry squads and unlocks basic base defenses.",
        ),
        "FACT" => (
            "factory",
            "Vehicle Factory",
            "Assembles ground armor, artillery, harvesters, and airborne skirmishers. Extra factories speed up production.",
        ),
        "RADR" => (
            "radar",
            "Radar Station",
            "Activates the battlefield minimap and unlocks mid-tier artillery, jumpjets, and heavy defenses.",
        ),
        "LABO" => (
            "lab",
            "Technology Center",
            "Unlocks elite heavy armor, capital ships, faction heroes, ore purifiers, and superweapons.",
        ),
        "PADS" => (
            "pad",
            "Aircraft Pad",
            "Builds, houses, and reloads fixed-wing strike aircraft.",
        ),
        "DOCK" => (
            "dock",
            "Naval Yard",
            "Water-bound shipyard building amphibious transports, escort warships, and coastal siege vessels.",
        ),
        "DEPO" => (
            "depot",
            "Repair Bay",
            "Restores damaged vehicles and unlocks replacement Mobile Construction Yards.",
        ),
        "GUNN" => (
            "gun_defense",
            "Anti-Ground Turret",
            "Powered rotating turret guarding base approaches against vehicles and infantry.",
        ),
        "FLAK" => (
            "aa_defense",
            "Anti-Air Emplacement",
            "Dedicated air-defense turret protecting the base against bombers and airborne raiders (air targets only).",
        ),
        "HEVY" => (
            "heavy_defense",
            "Heavy Base Defense",
            "High-powered tier-2 emplacement capable of halting armored pushes.",
        ),
        "STRK" => (
            "strike_super",
            "Strike Superweapon",
            "Single-limit strategic facility charging the faction's offensive superweapon.",
        ),
        "SUPP" => (
            "support_super",
            "Support Superweapon",
            "Single-limit tactical support installation charging the faction's defensive or intel superweapon.",
        ),
        "MINT" => (
            "mint",
            "Ore Purifier",
            "Single-limit economic amplifier boosting every harvested ore and crystal delivery by 24%.",
        ),
        _ => (
            "other",
            "Structure",
            "Original Glasnost Free Pack structure.",
        ),
    }
}

fn superweapon_blurb(id: &str) -> (&'static str, &'static str, bool, &'static str) {
    match id {
        "HaloStorm" => (
            "ME",
            "Strike",
            true,
            "Summons an electrical storm over the target sector, striking buildings and units with cascading cyan lightning bolts. Can be aimed on the radar.",
        ),
        "AegisDome" => (
            "ME",
            "Support",
            false,
            "Projects a temporary invulnerability shield over friendly buildings in a 4-cell radius at the cost of a brief base power blackout. Aim directly on a friendly or allied structure.",
        ),
        "FurnaceRocket" => (
            "KI",
            "Strike",
            true,
            "Launches a vertical furnace warhead that ignites a massive fireball before blanketing the impact zone in blast damage and lingering thermal fallout. Can be aimed on the radar.",
        ),
        "SlagPlating" => (
            "KI",
            "Support",
            false,
            "Coats armored vehicles or structures in molten protective slag, granting temporary invulnerability against enemy fire. Aim on the battlefield.",
        ),
        "GrandChorus" => (
            "VC",
            "Strike",
            true,
            "Unleashes a devastating psionic shockwave that permanently converts surviving enemy units near the epicenter to the Choir while blasting surrounding structures. Can be aimed on the radar.",
        ),
        "FarWhisper" => (
            "VC",
            "Support",
            true,
            "Clears the shroud over a wide radius anywhere on the battlefield on a fast 3-minute recharge, revealing enemy tech and staging areas. Can be aimed on the radar.",
        ),
        _ => ("ME", "Support", true, "Strategic faction superweapon."),
    }
}

fn map_opening_note(name: &str) -> (bool, &'static str) {
    match name {
        "Lockwater" => (
            false,
            "Classic river valley with three dry fords; contest the center crossing or flank wide.",
        ),
        "Twin Dunes" => (
            false,
            "Classic desert ridges and scattered oasis pools rewarding early scouting and high-ground artillery.",
        ),
        "Frostmere" => (
            false,
            "Classic four-corner frozen lake—push around the shores or launch amphibious raids across open water.",
        ),
        "Parish Ring" => (
            false,
            "Classic urban block ring forming natural garrison corridors around a dry central square.",
        ),
        "Quiet Basin" => (
            false,
            "Classic cratered lunar highlands funneling armor through narrow passes between scattered pools.",
        ),
        "Salt Market" => (
            false,
            "Classic coastal desert trade town flanked by open water on both sides—watch for naval bombardments.",
        ),
        "Embassy Row" => (
            false,
            "Classic six-player street grid packed with garrisonable towers and straight armored avenues.",
        ),
        "Eightfold Shore" => (
            false,
            "Classic eight-player temperate theater around a wide inland sea built for combined land and naval warfare.",
        ),
        "The Weir" => (
            true,
            "Take the workshop on the spillway or race across a side ford for gems.",
        ),
        "Glassworks" => (
            true,
            "Garrison the factory strip between cooling canals or turn the corner to secure a pump.",
        ),
        "Moth Wings" => (
            true,
            "Rush the pump along the narrow spine or go around the meltwater wings to raid a mine.",
        ),
        "Sun Dog" => (
            true,
            "Split your force around the lake or hold one arc and use the dunes to reach a workshop.",
        ),
        "Kite String" => (
            true,
            "Follow the triangle to an infirmary or slip behind an impact basin for a second ore field.",
        ),
        "Heron Delta" => (
            true,
            "Take a pump on the inside bank or contest a crossing where two river channels meet.",
        ),
        "Night Tram" => (
            true,
            "Patrol the outer tram line for ore or fight through the shop fronts to the inner gem beds.",
        ),
        "Crab Pots" => (
            true,
            "Turn left or right around the lagoon to contest a fishing village. Watch the sea behind your base.",
        ),
        "Paper Mountains" => (
            true,
            "Send a miner beyond the ridge for gems or escort it down a switchback to renewable ore.",
        ),
        "Tank Farm" => (
            true,
            "Work through the grid of settling ponds for pumps or circle outside to hit a miner.",
        ),
        "Evening Star" => (
            true,
            "Hold a tip of the flooded star or race down a spoke for the gems in its folds.",
        ),
        "Silk Fans" => (
            true,
            "Expand along the wide side of a curved canal or take the inner loop to the oil pump.",
        ),
        "Honeycomb" => (
            true,
            "Capture the nearer pump, then choose which neighboring salt pan to contest for ore.",
        ),
        "Tuning Forks" => (
            true,
            "Push down the strip between the twin inlets for gems or round the ends to secure ore.",
        ),
        "Closing Time" => (
            true,
            "Fight for gems at a canal crossing or get inside the clock face to hold the ore district.",
        ),
        "Water Lilies" => (
            true,
            "Take gems between two pads or follow your own stem inward for ore and a pump.",
        ),
        "Escapement" => (
            true,
            "Hold the outer ore circuit or move through the staggered canals toward a workshop.",
        ),
        "Breakwater" => (
            true,
            "Defend a shared wharf or take the customs ring and threaten another harbor.",
        ),
        "Redshift" => (
            true,
            "Race along the orbital road for workshops or send miners into the spiral between craters.",
        ),
        "Wind Rose" => (
            true,
            "Capture an outer pump or race down a valley for the gem beds around the central infirmary.",
        ),
        _ => (false, "Procedural Free Pack battlefield."),
    }
}

type BonusFormatter = fn(f32) -> (String, String);

fn country_bonus(ini: &Sections, country: &str) -> (String, String, String) {
    let keys: &[(&str, BonusFormatter)] = &[
        ("ROF", |v: f32| {
            let pct = ((1.0 - v) * 100.0).round() as i32;
            (
                format!("+{pct}% Fire Rate"),
                format!("All weapons reload {pct}% faster."),
            )
        }),
        ("CostAircraftMult", |v: f32| {
            let pct = ((1.0 - v) * 100.0).round() as i32;
            (
                format!("-{pct}% Air Cost"),
                format!("Fixed-wing aircraft cost {pct}% fewer credits."),
            )
        }),
        ("SpeedUnitsMult", |v: f32| {
            let pct = ((v - 1.0) * 100.0).round() as i32;
            (
                format!("+{pct}% Unit Speed"),
                format!("Vehicles and ships move {pct}% faster."),
            )
        }),
        ("IncomeMult", |v: f32| {
            let pct = ((v - 1.0) * 100.0).round() as i32;
            (
                format!("+{pct}% Income"),
                format!("Harvesters return {pct}% more credits per load."),
            )
        }),
        ("ArmorUnitsMult", |v: f32| {
            let pct = (((1.0 / v) - 1.0) * 100.0).round() as i32;
            (
                format!("+{pct}% Vehicle Dmg Taken"),
                format!(
                    "Uses a {v:.2}x armor divisor: vehicles take roughly {pct}% more damage per hit (high-risk challenge pick)."
                ),
            )
        }),
        ("BuildTimeUnitsMult", |v: f32| {
            let pct = ((1.0 - v) * 100.0).round() as i32;
            (
                format!("-{pct}% Unit Build Time"),
                format!("Vehicles and ships finish {pct}% faster."),
            )
        }),
        ("Firepower", |v: f32| {
            let pct = ((v - 1.0) * 100.0).round() as i32;
            (
                format!("+{pct}% Firepower"),
                format!("Every unit and base defense deals {pct}% extra damage."),
            )
        }),
        ("SpeedInfantryMult", |v: f32| {
            let pct = ((v - 1.0) * 100.0).round() as i32;
            (
                format!("+{pct}% Infantry Speed"),
                format!("Infantry squads march {pct}% faster."),
            )
        }),
        ("CostInfantryMult", |v: f32| {
            let pct = ((1.0 - v) * 100.0).round() as i32;
            (
                format!("-{pct}% Infantry Cost"),
                format!("Infantry squads cost {pct}% fewer credits."),
            )
        }),
        ("CostDefensesMult", |v: f32| {
            let pct = ((1.0 - v) * 100.0).round() as i32;
            (
                format!("-{pct}% Defense Cost"),
                format!("Base defense turrets and walls cost {pct}% less."),
            )
        }),
    ];
    for &(k, describe) in keys {
        let raw = get(ini, country, k);
        if !raw.is_empty()
            && let Ok(val) = raw.parse::<f32>()
        {
            let (short, detail) = describe(val);
            return (format!("{k}={raw}"), short, detail);
        }
    }
    (
        String::new(),
        "Standard".to_owned(),
        "Standard faction doctrine.".to_owned(),
    )
}

fn build_catalog() -> String {
    let raw_ini = rules::rules_ini();
    let ini = parse_ini(&raw_ini);

    let side_meta = [
        (
            "ME",
            "meridian",
            "#38d9f5",
            "Hovercraft, Precision Beams & Orbital Storms",
            "Polished steel domes, pale trim, and rings lit with cyan energy. The Meridian Compact favors speed, long-range beam accuracy, and decisive surgical strikes over raw hull weight.",
            "Hover & Beams",
            "Fast hover raiders, pinpoint split-beam artillery, and defensive Aegis shields",
            "MEAUREL",
            "HaloStorm",
            "AegisDome",
            &["MEHALO", "MEAUREL", "MESTRK", "HaloStorm"][..],
        ),
        (
            "KI",
            "kiln",
            "#f27430",
            "Heavy Iron, Tracked Armor & Furnace Fire",
            "Riveted black iron, firebrick deckhouses, hazard stripes, and glowing fireboxes. The Kiln Combine overwhelms front lines with durable tracked armor, twin-barrel tanks, arcing mortars, and apocalyptic rocket strikes.",
            "Tracks & Furnace Fire",
            "High hull health, twin-barrel Anvils, heavy mortars, and Slag Plating invulnerability",
            "KIFOREM",
            "FurnaceRocket",
            "SlagPlating",
            &["KIANVIL", "KIFOREM", "KISTRK", "FurnaceRocket"][..],
        ),
        (
            "VC",
            "choir",
            "#54dc76",
            "Self-Healing Walkers, Acid Vats & Psionic Command",
            "Patinated copper, brass pipes, and glowing glass vats of green acid. Every Verdant Choir combatant regenerates in the field, combining agile walkers, corrosive bile artillery, and The Cantor's mind control.",
            "Walkers, Acid & Regeneration",
            "Army-wide passive self-healing, mind control, psychic sensor network, and rapid intel sweeps",
            "VCCANTOR",
            "GrandChorus",
            "FarWhisper",
            &["VCBEHEM", "VCCANTOR", "VCSTRK", "GrandChorus"][..],
        ),
    ];

    let mut out = String::from("{\n  \"sides\": [\n");
    for (
        idx,
        &(
            prefix,
            slug,
            accent,
            tagline,
            summary,
            mobility,
            strength,
            hero_id,
            strike_sw,
            support_sw,
            hero_art,
        ),
    ) in side_meta.iter().enumerate()
    {
        let (_, name, _, countries) = rules::SIDES
            .iter()
            .find(|s| s.0 == prefix)
            .expect("side exists");
        let country_json: Vec<String> = countries
            .iter()
            .map(|c| {
                let (rule, short_bonus, bonus) = country_bonus(&ini, c);
                let color = get(&ini, c, "Color");
                format!(
                    "{{\"name\":{},\"color\":{},\"rule\":{},\"shortBonus\":{},\"bonus\":{}}}",
                    json_str(c),
                    json_str(color),
                    json_str(&rule),
                    json_str(&short_bonus),
                    json_str(&bonus),
                )
            })
            .collect();
        let hero_art_paths: Vec<String> =
            hero_art.iter().map(|id| format!("hero/{id}.png")).collect();
        let comma = if idx + 1 < side_meta.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"id\":{},\"slug\":{},\"name\":{},\"accent\":{},\"tagline\":{},\"summary\":{},\"mobility\":{},\"strength\":{},\"heroId\":{},\"strikeSuperweapon\":{},\"supportSuperweapon\":{},\"heroArt\":{},\"countries\":[{}]}}{comma}",
            json_str(prefix),
            json_str(slug),
            json_str(name),
            json_str(accent),
            json_str(tagline),
            json_str(summary),
            json_str(mobility),
            json_str(strength),
            json_str(hero_id),
            json_str(strike_sw),
            json_str(support_sw),
            json_str_list(&hero_art_paths),
            country_json.join(", "),
        );
    }
    out.push_str("  ],\n  \"units\": [\n");

    let mut unit_entries: Vec<(&str, &str)> = Vec::new();
    for id in infantry::IDS {
        if id.starts_with("CV") {
            continue;
        }
        unit_entries.push((id, "infantry"));
    }
    for (prefix, ..) in rules::SIDES {
        for id in units::fleet(prefix) {
            let cat = if matches!(id, "MESWIFT" | "KIBOMB" | "VCMOTH") {
                "aircraft"
            } else if rules::naval(id) || matches!(id, "MEBARGE" | "KICRATE" | "VCLOUSE") {
                "naval"
            } else if matches!(id, "MEKITE" | "KIGYRO" | "VCWASP") {
                "aircraft"
            } else {
                "vehicle"
            };
            unit_entries.push((id, cat));
        }
    }

    for (idx, &(id, category)) in unit_entries.iter().enumerate() {
        let side = &id[..2];
        let cost = get_i32(&ini, id, "Cost");
        let hp = get_i32(&ini, id, "Strength");
        let armor = get(&ini, id, "Armor");
        let speed = get_i32(&ini, id, "Speed");
        let sight = get_i32(&ini, id, "Sight");
        let prereqs = resolve_prereqs(get(&ini, id, "Prerequisite"), side);
        let primary = format_weapon(&ini, get(&ini, id, "Primary"), false);
        let secondary = format_weapon(&ini, get(&ini, id, "Secondary"), false);
        let hits_ground = primary.as_ref().is_some_and(|w| w.hits_ground)
            || secondary.as_ref().is_some_and(|w| w.hits_ground);
        let hits_air = primary.as_ref().is_some_and(|w| w.hits_air)
            || secondary.as_ref().is_some_and(|w| w.hits_air);
        let ground_dps = [primary.as_ref(), secondary.as_ref()]
            .into_iter()
            .flatten()
            .filter(|w| w.hits_ground)
            .map(|w| w.dps)
            .fold(0.0f32, f32::max);
        let air_dps = [primary.as_ref(), secondary.as_ref()]
            .into_iter()
            .flatten()
            .filter(|w| w.hits_air)
            .map(|w| w.dps)
            .fold(0.0f32, f32::max);
        let ground_range = [primary.as_ref(), secondary.as_ref()]
            .into_iter()
            .flatten()
            .filter(|w| w.hits_ground)
            .map(|w| w.range)
            .fold(0.0f32, f32::max);
        let air_range = [primary.as_ref(), secondary.as_ref()]
            .into_iter()
            .flatten()
            .filter(|w| w.hits_air)
            .map(|w| w.range)
            .fold(0.0f32, f32::max);
        let max_dps = ground_dps.max(air_dps);
        let max_range = ground_range.max(air_range);
        let locomotion = if category == "infantry" {
            "Foot"
        } else if is_yes(&ini, id, "JumpJet") {
            "Jumpjet"
        } else if get(&ini, id, "SpeedType") == "Winged" {
            "Fixed-Wing"
        } else if get(&ini, id, "MovementZone") == "Amphibious" {
            "Amphibious Hover"
        } else if rules::naval(id) {
            "Naval"
        } else if side == "ME" {
            "Hover"
        } else if side == "VC" {
            "Walker"
        } else {
            "Tracked"
        };

        let mut traits = Vec::new();
        if is_yes(&ini, id, "SelfHealing") {
            traits.push("Self-Healing".to_owned());
        }
        if is_yes(&ini, id, "Occupier") {
            traits.push("Garrison".to_owned());
        }
        if is_yes(&ini, id, "Engineer") {
            traits.push("Engineer".to_owned());
        }
        if get_i32(&ini, id, "BuildLimit") == 1 {
            traits.push("Hero (Limit 1)".to_owned());
        }
        if is_yes(&ini, id, "C4") {
            traits.push("C4 Demolition".to_owned());
        }
        if get(&ini, id, "PipScale") == "MindControl" {
            traits.push("Mind Control".to_owned());
        }
        if is_yes(&ini, id, "DeployFire") {
            traits.push("Deploy Shriek".to_owned());
        }
        if is_yes(&ini, id, "DetectDisguise") {
            traits.push("Detects Disguise".to_owned());
        }
        if is_yes(&ini, id, "Explodes") {
            traits.push("Explodes on Death".to_owned());
        }
        if get(&ini, id, "Crushable").eq_ignore_ascii_case("no") {
            traits.push("Uncrushable".to_owned());
        }
        if !get(&ini, id, "DeploysInto").is_empty() {
            traits.push("Deploys to Yard".to_owned());
        }
        if is_yes(&ini, id, "Harvester") {
            let cap = get_i32(&ini, id, "Storage");
            traits.push(format!("Harvester ({cap} loads)"));
        }
        let pax = get_i32(&ini, id, "Passengers");
        if pax > 0 {
            traits.push(format!("Carries {pax}"));
        }
        if get(&ini, id, "MovementZone") == "Amphibious" {
            traits.push("Amphibious".to_owned());
        }
        let ammo = get_i32(&ini, id, "Ammo");
        if ammo > 0 {
            traits.push(format!("Ammo {ammo}"));
        }

        let quotes: Vec<String> = text::unit_quotes(id)
            .map(|[sel, mov, atk]| vec![sel[0].to_owned(), mov[0].to_owned(), atk[0].to_owned()])
            .unwrap_or_default();
        let voice_audio = if VOICE_PREVIEW_IDS.contains(&id) {
            json_str(&format!("audio/voice-{id}.wav"))
        } else {
            "null".to_owned()
        };
        let (role_key, role_label, blurb) = unit_role_and_blurb(id);
        let comma = if idx + 1 < unit_entries.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"id\":{},\"name\":{},\"side\":{},\"category\":{},\"roleKey\":{},\"roleLabel\":{},\"cost\":{cost},\"hp\":{hp},\"armor\":{},\"speed\":{speed},\"sight\":{sight},\"locomotion\":{},\"hitsGround\":{hits_ground},\"hitsAir\":{hits_air},\"maxDps\":{max_dps:.1},\"groundDps\":{ground_dps:.1},\"airDps\":{air_dps:.1},\"maxRange\":{max_range:.2},\"groundRange\":{ground_range:.2},\"airRange\":{air_range:.2},\"prerequisites\":{},\"primary\":{},\"secondary\":{},\"traits\":{},\"quotes\":{},\"voiceAudio\":{voice_audio},\"description\":{},\"image\":{}}}{comma}",
            json_str(id),
            json_str(rules::name_of(id)),
            json_str(side),
            json_str(category),
            json_str(role_key),
            json_str(role_label),
            json_str(armor),
            json_str(locomotion),
            json_str_list(&prereqs),
            primary.map_or_else(|| "null".to_owned(), |w| w.json),
            secondary.map_or_else(|| "null".to_owned(), |w| w.json),
            json_str_list(&traits),
            json_str_list(&quotes),
            json_str(blurb),
            json_str(&format!("units/{id}.png")),
        );
    }

    out.push_str("  ],\n  \"buildings\": [\n");
    let mut building_ids: Vec<String> = rules::side_buildings().into_iter().map(|b| b.0).collect();
    for (prefix, ..) in rules::SIDES {
        building_ids.push(format!("{prefix}WALL"));
    }
    for (idx, id) in building_ids.iter().enumerate() {
        let side = &id[..2];
        let cost = get_i32(&ini, id, "Cost");
        let hp = get_i32(&ini, id, "Strength");
        let power = get_i32(&ini, id, "Power");
        let armor = get(&ini, id, "Armor");
        let sight = get_i32(&ini, id, "Sight");
        let prereqs = resolve_prereqs(get(&ini, id, "Prerequisite"), side);
        let no_land = get(&ini, id, "LandTargeting") == "1";
        let weapon = format_weapon(&ini, get(&ini, id, "Primary"), no_land);
        let hits_ground = weapon.as_ref().is_some_and(|w| w.hits_ground);
        let hits_air = weapon.as_ref().is_some_and(|w| w.hits_air);
        let ground_dps = weapon
            .as_ref()
            .filter(|w| w.hits_ground)
            .map_or(0.0f32, |w| w.dps);
        let air_dps = weapon
            .as_ref()
            .filter(|w| w.hits_air)
            .map_or(0.0f32, |w| w.dps);
        let ground_range = weapon
            .as_ref()
            .filter(|w| w.hits_ground)
            .map_or(0.0f32, |w| w.range);
        let air_range = weapon
            .as_ref()
            .filter(|w| w.hits_air)
            .map_or(0.0f32, |w| w.range);
        let max_dps = ground_dps.max(air_dps);
        let max_range = ground_range.max(air_range);
        let sw = get(&ini, id, "SuperWeapon");
        let category = if id.ends_with("WALL") {
            "wall"
        } else if !sw.is_empty() {
            "superweapon_building"
        } else if is_yes(&ini, id, "IsBaseDefense") {
            "defense"
        } else {
            "base"
        };
        let mut traits = Vec::new();
        if is_yes(&ini, id, "Powered") {
            traits.push("Requires Power".to_owned());
        }
        if get_i32(&ini, id, "BuildLimit") == 1 {
            traits.push("Limit 1".to_owned());
        }
        if is_yes(&ini, id, "OrePurifier") {
            traits.push("+24% Harvest Income".to_owned());
        }
        let free = get(&ini, id, "FreeUnit");
        if !free.is_empty() {
            traits.push(format!("Free {}", rules::name_of(free)));
        }
        if is_yes(&ini, id, "UnitRepair") {
            traits.push("Repairs Vehicles".to_owned());
        }
        if is_yes(&ini, id, "WaterBound") {
            traits.push("Water Placement".to_owned());
        }
        if is_yes(&ini, id, "Radar") {
            traits.push("Enables Radar".to_owned());
        }
        if is_yes(&ini, id, "SelfHealing") {
            traits.push("Self-Healing".to_owned());
        }
        let sensor = get_i32(&ini, id, "PsychicDetectionRadius");
        if sensor > 0 {
            traits.push(format!("Psychic Sensor ({sensor} cells)"));
        }
        if no_land {
            traits.push("Anti-Air Only".to_owned());
        }
        let (role_key, role_label, blurb) = building_role_and_blurb(id);
        let comma = if idx + 1 < building_ids.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"id\":{},\"name\":{},\"side\":{},\"category\":{},\"roleKey\":{},\"roleLabel\":{},\"cost\":{cost},\"hp\":{hp},\"armor\":{},\"power\":{power},\"sight\":{sight},\"hitsGround\":{hits_ground},\"hitsAir\":{hits_air},\"maxDps\":{max_dps:.1},\"groundDps\":{ground_dps:.1},\"airDps\":{air_dps:.1},\"maxRange\":{max_range:.2},\"groundRange\":{ground_range:.2},\"airRange\":{air_range:.2},\"prerequisites\":{},\"weapon\":{},\"superweapon\":{},\"traits\":{},\"description\":{},\"image\":{}}}{comma}",
            json_str(id),
            json_str(rules::name_of(id)),
            json_str(side),
            json_str(category),
            json_str(role_key),
            json_str(role_label),
            json_str(armor),
            json_str_list(&prereqs),
            weapon.map_or_else(|| "null".to_owned(), |w| w.json),
            if sw.is_empty() {
                "null".to_owned()
            } else {
                json_str(rules::name_of(sw))
            },
            json_str_list(&traits),
            json_str(blurb),
            json_str(&format!("units/{id}.png")),
        );
    }

    out.push_str("  ],\n  \"superweapons\": [\n");
    let supers = rules::super_icons();
    for (idx, (id, _)) in supers.iter().enumerate() {
        let (side, kind, radar_aim, blurb) = superweapon_blurb(id);
        let recharge = get(&ini, id, "RechargeTime");
        let range = get(&ini, id, "Range");
        let bld_id = building_ids
            .iter()
            .find(|b| get(&ini, b, "SuperWeapon") == id)
            .map(String::as_str)
            .unwrap_or("");
        let comma = if idx + 1 < supers.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"id\":{},\"name\":{},\"side\":{},\"kind\":{},\"buildingId\":{},\"buildingName\":{},\"rechargeMinutes\":{},\"radius\":{},\"radarAimable\":{radar_aim},\"description\":{},\"image\":{}}}{comma}",
            json_str(id),
            json_str(rules::name_of(id)),
            json_str(side),
            json_str(kind),
            json_str(bld_id),
            json_str(rules::name_of(bld_id)),
            json_str(recharge),
            json_str(range),
            json_str(blurb),
            json_str(&format!("units/{id}.png")),
        );
    }

    out.push_str("  ],\n  \"neutralStructures\": [\n");
    let neutrals = [
        (
            "CVPUMP",
            "Grants +800 credits immediately upon engineer capture and +25 credits on a steady periodic drip.",
        ),
        (
            "CVINFI",
            "Grants passive self-healing to all friendly infantry while controlled.",
        ),
        (
            "CVWORX",
            "Grants passive self-healing to all friendly vehicles while controlled.",
        ),
    ];
    for (idx, (id, effect)) in neutrals.iter().enumerate() {
        let hp = get_i32(&ini, id, "Strength");
        let armor = get(&ini, id, "Armor");
        let comma = if idx + 1 < neutrals.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"id\":{},\"name\":{},\"hp\":{hp},\"armor\":{},\"effect\":{},\"image\":{}}}{comma}",
            json_str(id),
            json_str(rules::name_of(id)),
            json_str(armor),
            json_str(effect),
            json_str(&format!("units/{id}.png")),
        );
    }

    out.push_str("  ],\n  \"warheadGuide\": [\n");
    // Exact profiles computed across every named warhead in rules.rs so no
    // diverging warhead (e.g. Shock vs Beam vs Acid, BigBlast vs Blast) is ever
    // misrepresented by a single unrelated sample.
    let warhead_rows: &[(&[&str], &str, &str, bool)] = &[
        (
            &["Pulse", "Slug", "Barb"],
            "Small Arms (Pulse / Slug / Barb)",
            "Rifle infantry, light AA vehicles (ground), airborne raiders",
            false,
        ),
        (
            &["Lance", "Pierce"],
            "Anti-Armor Bolts & Shells (Lance / Pierce)",
            "Skiff, Rivet Trike, Anvil cannon, Arcbearer, Boilermaker, destroyers, gun posts",
            false,
        ),
        (
            &["Beam"],
            "High-Energy Beams (Beam)",
            "Halo Tank, Aurelie Sun Lance, Aegis Guard, Prism Column",
            false,
        ),
        (&["Acid"], "Corrosive Acid (Acid)", "Beetle, Spitter", false),
        (
            &["Shock"],
            "Electric Shock (Shock)",
            "Volt Eel, Screamer tower",
            false,
        ),
        (
            &["SplitBeam"],
            "Split-Beam Siege (SplitBeam)",
            "Lens Carriage, Spireship",
            false,
        ),
        (
            &["Blast"],
            "Explosive Mortar (Blast)",
            "Thumper siege mortar",
            false,
        ),
        (
            &["BigBlast"],
            "Heavy Siege & Bombs (BigBlast)",
            "Ironbreaker battleship, Dropforge heavy bomber",
            false,
        ),
        (
            &["Bile"],
            "Corrosive Bile Siege (Bile)",
            "Behemoth, Bile Snail, Deep One, Dust Moth",
            false,
        ),
        (
            &["Torch"],
            "Incendiary & Slag (Torch)",
            "Burner, Slag Thrower",
            false,
        ),
        (
            &["Burst", "IonBurst", "QuillBurst"],
            "Anti-Air Flak & Quills (Burst / IonBurst / QuillBurst)",
            "Dart Post, Flak Nest, Quill Gun & AA secondary launchers",
            true,
        ),
    ];
    let range_fmt = |vals: &[i32]| -> (i32, String) {
        let min = vals.iter().copied().min().unwrap_or(0);
        let max = vals.iter().copied().max().unwrap_or(0);
        let text = if min == max {
            format!("{min}%")
        } else {
            format!("{min}–{max}%")
        };
        (min, text)
    };
    for (idx, &(whs, family, users, air_only)) in warhead_rows.iter().enumerate() {
        let parsed: Vec<_> = whs
            .iter()
            .map(|wh| parse_verses(&ini, wh, air_only, !air_only))
            .collect();
        let inf_vals: Vec<i32> = parsed.iter().map(|p| p.0).collect();
        let light_vals: Vec<i32> = parsed.iter().map(|p| p.1).collect();
        let heavy_vals: Vec<i32> = parsed.iter().map(|p| p.2).collect();
        let bld_vals: Vec<i32> = parsed.iter().map(|p| p.3).collect();
        let (v_inf, inf_label) = range_fmt(&inf_vals);
        let (v_light, light_label) = range_fmt(&light_vals);
        let (v_heavy, heavy_label) = range_fmt(&heavy_vals);
        let (v_bld, bld_label) = range_fmt(&bld_vals);
        let air_light_label = format!("{light_label} (Air)");
        let comma = if idx + 1 < warhead_rows.len() {
            ","
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "    {{\"family\":{},\"users\":{},\"airOnly\":{air_only},\"infantry\":{v_inf},\"infantryLabel\":{},\"light\":{v_light},\"lightLabel\":{},\"heavy\":{v_heavy},\"heavyLabel\":{},\"building\":{v_bld},\"buildingLabel\":{}}}{comma}",
            json_str(family),
            json_str(users),
            json_str(if air_only { "Air only" } else { &inf_label }),
            json_str(if air_only {
                &air_light_label
            } else {
                &light_label
            }),
            json_str(if air_only { "Air only" } else { &heavy_label }),
            json_str(if air_only { "Air only" } else { &bld_label }),
        );
    }

    out.push_str("  ],\n  \"maps\": [\n");
    for (idx, m) in maps::MAPS.iter().enumerate() {
        let field = m.field();
        let players = field.starts.len();
        let features: Vec<String> = field
            .site_features()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let (authored, opening) = map_opening_note(m.name);
        let comma = if idx + 1 < maps::MAPS.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"file\":{},\"name\":{},\"theater\":{},\"players\":{players},\"width\":{},\"height\":{},\"authored\":{authored},\"features\":{},\"opening\":{},\"image\":{}}}{comma}",
            json_str(m.file),
            json_str(m.name),
            json_str(theater_label(m.theater)),
            m.size.0,
            m.size.1,
            json_str_list(&features),
            json_str(opening),
            json_str(&format!("maps/{}.png", m.file)),
        );
    }

    out.push_str("  ],\n  \"soundtrack\": [\n");
    for (idx, (_, title, in_battle)) in text::TUNES.iter().enumerate() {
        let context = match idx {
            0 => "Main Menu",
            1 => "Results Screen",
            2 => "Loading Screen",
            _ if *in_battle => "Skirmish",
            _ => "Screen",
        };
        let comma = if idx + 1 < text::TUNES.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "    {{\"track\":{},\"title\":{},\"context\":{},\"audio\":{}}}{comma}",
            idx + 1,
            json_str(title),
            json_str(context),
            json_str(&format!("audio/track-{:02}.wav", idx + 1)),
        );
    }
    out.push_str("  ]\n}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_contains_every_free_pack_side_unit_building_and_map() {
        let json = build_catalog();
        assert!(json.contains("\"Meridian Compact\""));
        assert!(json.contains("\"Kiln Combine\""));
        assert!(json.contains("\"Verdant Choir\""));
        assert!(json.contains("\"Halo Storm\""));
        assert!(json.contains("\"Furnace Rocket\""));
        assert!(json.contains("\"Grand Chorus\""));
        assert!(json.contains("\"Oil Pump\""));
        assert!(json.contains("\"The Weir\""));
        assert!(json.contains("\"Signal Corps\""));
        assert!(json.contains("\"warheadGuide\""));
        // Dedicated AA buildings must never report ground targeting or ground counter recommendations.
        assert!(json.contains("\"id\":\"MEFLAK\",\"name\":\"Dart Post\""));
        assert!(json.contains("\"hitsGround\":false,\"hitsAir\":true"));
        assert!(json.contains("\"groundDps\":"));
        assert!(json.contains("\"airDps\":"));
        assert!(json.contains("\"Electric Shock (Shock)\""));
        assert!(json.contains("\"infantryLabel\":\"102%\""));
        assert!(json.contains("\"Heavy Siege & Bombs (BigBlast)\""));
        assert!(json.contains("\"Corrosive Bile Siege (Bile)\""));
        assert!(json.contains("\"name\":\"The Weir\""));
        assert!(json.contains("\"Oil Pump\""));
        // Verify the catalog never references any other game or publisher.
        let lower = json.to_lowercase();
        for forbidden in ["electronic arts", "command & conquer", "red alert", "yuri"] {
            assert!(!lower.contains(forbidden), "unexpected term: {forbidden}");
        }
    }
}
