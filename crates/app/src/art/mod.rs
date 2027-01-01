//! Optional local presentation data. Only the renderer and HUD see this
//! layer. The import, rules hashes and serializable game state never do.

mod composite;
mod mesh;
mod raster;
mod resources;
mod sheet;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::Vec3;
use glasnost_convert::Import;
use glasnost_convert::kinds::Kind as ArtKind;
use glasnost_sim::econ::TypeRef;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_ui::hud::CAMEO;
use glasnost_vfs::Vfs;
use image::RgbaImage;
use serde::Deserialize;

use crate::mapview::build::{Assets, find_type, rule_bool};
pub(crate) use composite::{Composite, Composites};
use mesh::RigDecodeBudget;
pub(crate) use mesh::rig::sample_time;
pub(crate) use raster::{AnimatedKey, AnimatedPoseRequest, Poses};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use resources::resource_name;
pub use resources::{ArtLayers, Bundle};
pub(crate) use resources::{MANIFEST, decode_mod_image, valid_name};
use resources::{Resources, Result};
pub(crate) use sheet::{DowngradeReport, EffectGrid, Frames, Sheet};

pub(crate) const DIRECTORY: &str = "glasnost-art";
const MAX_ENTRIES: usize = 256;
const MAX_WARNINGS: usize = 24;
const ANIMATED_ZIP_ERROR: &str = "Animated models ('animations' in glasnost-art/pack.json) require a client-only cosmetic package (set \"client_only\": true in mod.json with no gameplay fields, or place animated overrides in visuals/ and use 'mod_tool pack --split-cosmetics').";

/// Monotonic GPU memory degradation tier shared across render/app presentation caches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GpuDegradeTier {
    #[default]
    Normal = 0,
    Tier1 = 1,
    Tier2 = 2,
    Tier3 = 3,
}

impl GpuDegradeTier {
    /// Maximum allowed custom/composite texel density at this degradation tier.
    pub fn max_scale(self) -> u8 {
        match self {
            Self::Normal => 4,
            Self::Tier1 | Self::Tier2 | Self::Tier3 => 1,
        }
    }
}

/// Declarative animation states supported on custom glTF models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum AnimState {
    Idle,
    Move,
    Attack,
    TurretRotate,
    RadarSpin,
    Deploy,
    Death,
}

impl AnimState {
    pub(crate) const ALL: [Self; 7] = [
        Self::Idle,
        Self::Move,
        Self::Attack,
        Self::TurretRotate,
        Self::RadarSpin,
        Self::Deploy,
        Self::Death,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Move => "move",
            Self::Attack => "attack",
            Self::TurretRotate => "turret_rotate",
            Self::RadarSpin => "radar_spin",
            Self::Deploy => "deploy",
            Self::Death => "death",
        }
    }

    pub(crate) fn allows_loop(self) -> bool {
        matches!(
            self,
            Self::Idle | Self::Move | Self::TurretRotate | Self::RadarSpin
        )
    }
}

/// Validated animation clip binding resolved against a glTF rig's clip list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ResolvedClip {
    pub(crate) clip_idx: u8,
    pub(crate) duration_sec: f32,
    pub(crate) duration_ms: f32,
    pub(crate) looping: bool,
    pub(crate) speed: f32,
    pub(crate) scale_with_speed: bool,
    pub(crate) reference_speed: f32,
    pub(crate) steps: u8,
}

/// Binding state for a declared animation state on a `Model`.
/// `None` on `ModelAnimations` means the state was omitted; `Some(Missing)` means
/// it was explicitly declared but failed to resolve (falling back to pinned `1×` rest).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ClipBinding {
    Resolved(ResolvedClip),
    Missing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ModelAnimations {
    pub(crate) idle: Option<ClipBinding>,
    pub(crate) r#move: Option<ClipBinding>,
    pub(crate) attack: Option<ClipBinding>,
    pub(crate) turret_rotate: Option<ClipBinding>,
    pub(crate) radar_spin: Option<ClipBinding>,
    pub(crate) deploy: Option<ClipBinding>,
    pub(crate) death: Option<ClipBinding>,
}

impl ModelAnimations {
    pub(crate) fn get(&self, state: AnimState) -> Option<ClipBinding> {
        match state {
            AnimState::Idle => self.idle,
            AnimState::Move => self.r#move,
            AnimState::Attack => self.attack,
            AnimState::TurretRotate => self.turret_rotate,
            AnimState::RadarSpin => self.radar_spin,
            AnimState::Deploy => self.deploy,
            AnimState::Death => self.death,
        }
    }

    fn set(&mut self, state: AnimState, binding: ClipBinding) {
        match state {
            AnimState::Idle => self.idle = Some(binding),
            AnimState::Move => self.r#move = Some(binding),
            AnimState::Attack => self.attack = Some(binding),
            AnimState::TurretRotate => self.turret_rotate = Some(binding),
            AnimState::RadarSpin => self.radar_spin = Some(binding),
            AnimState::Deploy => self.deploy = Some(binding),
            AnimState::Death => self.death = Some(binding),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        AnimState::ALL.iter().all(|&s| self.get(s).is_none())
    }
}

/// Whether a map warning or live note originated from `glasnost-art` (with or
/// without a multi-layer mod-name prefix).
pub(crate) fn is_warning(message: &str) -> bool {
    message.starts_with(DIRECTORY)
        || message
            .split_once(": ")
            .is_some_and(|(_, rest)| rest.starts_with(DIRECTORY))
}

/// Whether a declaration was rejected or kept with a supported fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtSeverity {
    /// Valid entry with a presentation fallback.
    Warning,
    /// Rejected manifest or entry, or a failure to draw installed art.
    Error,
}

/// One loader diagnostic before menu aggregation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ArtDiagnostic {
    /// Classification assigned by the loader.
    pub severity: ArtSeverity,
    /// Package name, including for a single packaged layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// One-based manifest entry, if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<usize>,
    /// Reason and affected target, without the menu's layer prefix.
    pub message: String,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct Pack {
    pub(crate) diagnostics: Vec<ArtDiagnostic>,
    pub(crate) sprites: BTreeMap<Vec<u8>, Sheet>,
    pub(crate) icons: BTreeMap<TypeRef, Arc<RgbaImage>>,
    /// Opt-in `version: 2` HD icons (`scale > 1`), kept alongside the 1× base
    /// cameo in `icons` so logical layout and v1 packs stay untouched.
    pub(crate) hd_icons: BTreeMap<TypeRef, (Arc<RgbaImage>, u8)>,
    pub(crate) models: BTreeMap<(ArtKind, usize), Model>,
}

impl Pack {
    /// Whether this pack contains any HD map artwork (`scale > 1` sprites or
    /// models). Icon-only packs return `false` so map rendering stays at 1×.
    pub(crate) fn has_hd_map_art(&self) -> bool {
        self.sprites.values().any(Sheet::is_hd) || self.models.values().any(|m| m.max_scale > 1)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Model {
    id: usize,
    /// Optional layer name for multi-layer runtime diagnostics (`None` for single/loose pack).
    layer: Option<Arc<str>>,
    /// 1-based entry index within this layer's `pack.json` for diagnostics.
    entry: usize,
    mesh: Arc<mesh::Mesh>,
    /// Validated once per mapping, shared across scene and pack clones.
    prepared_rest: Option<Arc<raster::BaseImages>>,
    turret: Option<Arc<mesh::Mesh>>,
    barrel: Option<Arc<mesh::Mesh>>,
    turret_offset: [f32; 3],
    barrel_offset: [f32; 3],
    /// Optional validated skeletal/transform rig for animated models.
    rig: Option<Arc<mesh::rig::RawRig>>,
    /// Common normalization `(centre, inv_span)` shared by `rig`, `mesh`, `turret`, and `barrel`.
    rig_centre: [f32; 3],
    rig_inv_span: f32,
    /// Resolved declarative animation bindings (`Resolved` or `Missing`).
    pub(crate) animations: ModelAnimations,
    pub(crate) size: u32,
    yaw: f32,
    pub(crate) shadow: bool,
    pub(crate) ground_anchor: bool,
    /// Maximum HD rasterization density (`1` for v1 / default, `2..=4` for v2 opt-in).
    pub(crate) max_scale: u8,
    /// Proven enclosing 1× raster origin (`>= size + 1`), sizing scratch without clipping.
    pub(crate) raster_origin: i32,
    /// Proven enclosing 1× upper bound on body `CanonicalRect` width.
    pub(crate) max_body_w_1x: usize,
    /// Proven enclosing 1× upper bound on body `CanonicalRect` height.
    pub(crate) max_body_h_1x: usize,
    /// Proven enclosing 1× upper bound on shadow cropped width (`0` when `!shadow`).
    pub(crate) max_shadow_w_1x: usize,
    /// Proven enclosing 1× upper bound on shadow cropped height (`0` when `!shadow`).
    pub(crate) max_shadow_h_1x: usize,
}

impl Model {
    pub(crate) fn is_articulated(&self) -> bool {
        self.turret.is_some() || self.barrel.is_some()
    }

    pub(crate) fn is_animated(&self) -> bool {
        self.rig.is_some() || !self.animations.is_empty()
    }

    pub(crate) fn assembled_triangles(&self) -> usize {
        let body = self
            .rig
            .as_ref()
            .map_or(self.mesh.triangles.len(), |r| r.total_triangles);
        let turret = self.turret.as_ref().map_or(0, |m| m.triangles.len());
        let barrel = self.barrel.as_ref().map_or(0, |m| m.triangles.len());
        body.saturating_add(turret).saturating_add(barrel)
    }

    /// Proven enclosing 1× base + shadow pixel reservation (Section 1.2).
    pub(crate) fn est_base_px(&self) -> usize {
        self.max_body_w_1x
            .saturating_mul(self.max_body_h_1x)
            .saturating_add(self.max_shadow_w_1x.saturating_mul(self.max_shadow_h_1x))
    }

    /// Proven enclosing pixel cull radius covering animated & articulated excursions.
    pub(crate) fn cull_radius(&self) -> i32 {
        self.raster_origin
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    // Deserialize the entries independently. A schema error should cost
    // us just that one replacement.
    entries: Vec<Box<serde_json::value::RawValue>>,
}

// Optional fields can be omitted. An explicit null is never valid.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Clone, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(untagged)]
enum ClipRef {
    Name(String),
    Index(usize),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnimSpecObj {
    clip: ClipRef,
    #[serde(default, rename = "loop", deserialize_with = "present")]
    looping: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    speed: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    scale_with_speed: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    reference_speed: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    steps: Option<u8>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AnimSpec {
    Short(ClipRef),
    Full(AnimSpecObj),
}

struct ValidatedAnimSpec {
    clip: ClipRef,
    looping: bool,
    speed: f32,
    scale_with_speed: bool,
    reference_speed: f32,
    steps: u8,
}

impl AnimSpec {
    fn validate(&self, state: AnimState) -> Result<ValidatedAnimSpec> {
        let (clip, looping, speed, scale_with_speed, reference_speed, steps) = match self {
            Self::Short(c) => (
                match c {
                    ClipRef::Name(s) => ClipRef::Name(s.clone()),
                    ClipRef::Index(i) => ClipRef::Index(*i),
                },
                state.allows_loop(),
                1.0,
                state == AnimState::Move,
                6.0,
                12,
            ),
            Self::Full(o) => {
                let looping = o.looping.unwrap_or_else(|| state.allows_loop());
                if looping && !state.allows_loop() {
                    return Err("loop cannot be true for attack, deploy or death animations");
                }
                let speed = o.speed.unwrap_or(1.0);
                if !speed.is_finite() || !(0.05..=20.0).contains(&speed) {
                    return Err("animation speed out of range");
                }
                let scale_with_speed = o.scale_with_speed.unwrap_or(state == AnimState::Move);
                let reference_speed = o.reference_speed.unwrap_or(6.0);
                if !reference_speed.is_finite() || !(0.1..=100.0).contains(&reference_speed) {
                    return Err("animation reference_speed out of range");
                }
                let steps = o.steps.unwrap_or(12);
                if !(2..=24).contains(&steps) {
                    return Err("animation steps must be between 2 and 24");
                }
                (
                    match &o.clip {
                        ClipRef::Name(s) => ClipRef::Name(s.clone()),
                        ClipRef::Index(i) => ClipRef::Index(*i),
                    },
                    looping,
                    speed,
                    scale_with_speed,
                    reference_speed,
                    steps,
                )
            }
        };
        if let ClipRef::Name(ref s) = clip
            && (s.trim().is_empty() || s.chars().any(char::is_control))
        {
            return Err("invalid animation clip name");
        }
        Ok(ValidatedAnimSpec {
            clip,
            looping,
            speed,
            scale_with_speed,
            reference_speed,
            steps,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAnimations {
    #[serde(default, deserialize_with = "present")]
    idle: Option<AnimSpec>,
    #[serde(default, rename = "move", deserialize_with = "present")]
    r#move: Option<AnimSpec>,
    #[serde(default, deserialize_with = "present")]
    attack: Option<AnimSpec>,
    #[serde(default, deserialize_with = "present")]
    turret_rotate: Option<AnimSpec>,
    #[serde(default, deserialize_with = "present")]
    radar_spin: Option<AnimSpec>,
    #[serde(default, deserialize_with = "present")]
    deploy: Option<AnimSpec>,
    #[serde(default, deserialize_with = "present")]
    death: Option<AnimSpec>,
}

impl RawAnimations {
    fn iter(&self) -> impl Iterator<Item = (AnimState, &AnimSpec)> {
        [
            (AnimState::Idle, self.idle.as_ref()),
            (AnimState::Move, self.r#move.as_ref()),
            (AnimState::Attack, self.attack.as_ref()),
            (AnimState::TurretRotate, self.turret_rotate.as_ref()),
            (AnimState::RadarSpin, self.radar_spin.as_ref()),
            (AnimState::Deploy, self.deploy.as_ref()),
            (AnimState::Death, self.death.as_ref()),
        ]
        .into_iter()
        .filter_map(|(state, spec)| spec.map(|s| (state, s)))
    }

    fn validate_all(&self) -> Result<Vec<(AnimState, ValidatedAnimSpec)>> {
        let mut out = Vec::new();
        for (state, spec) in self.iter() {
            out.push((state, spec.validate(state)?));
        }
        Ok(out)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelEntry {
    model: String,
    kind: Option<String>,
    file: String,
    size: Option<u32>,
    #[serde(default)]
    yaw: f32,
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    turret_file: Option<String>,
    #[serde(default, deserialize_with = "present")]
    barrel_file: Option<String>,
    #[serde(default, deserialize_with = "present")]
    turret_offset: Option<[f32; 3]>,
    #[serde(default, deserialize_with = "present")]
    barrel_offset: Option<[f32; 3]>,
    #[serde(default, deserialize_with = "present")]
    animations: Option<RawAnimations>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestPolicy {
    Animated,
    StaticArticulated,
    Uncharged,
}

impl ModelEntry {
    fn rest_policy(&self) -> RestPolicy {
        if self.animations.is_some() {
            RestPolicy::Animated
        } else if (self.turret_file.is_some() || self.barrel_file.is_some())
            && self.kind.as_deref().is_some_and(|kind| {
                kind.eq_ignore_ascii_case("infantry") || kind.eq_ignore_ascii_case("building")
            })
        {
            // These explicit mappings also allocate independent normalized parts.
            RestPolicy::StaticArticulated
        } else {
            // Preserve legacy static vehicle/aircraft budgets.
            RestPolicy::Uncharged
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Entry {
    Model(Box<ModelEntry>),
    Sprite(sheet::Grid),
    Icon {
        icon: String,
        kind: Option<String>,
        file: String,
        #[serde(default, deserialize_with = "present")]
        scale: Option<u8>,
    },
}

fn entry_scale(version: u32, scale: Option<u8>) -> Result<u8> {
    match (version, scale) {
        (1, Some(_)) => Err("scale requires pack version 2"),
        (_, None) => Ok(1),
        (_, Some(s)) if (1..=4).contains(&s) => Ok(s),
        _ => Err("scale must be between 1 and 4"),
    }
}

fn validate_offset(offset: Option<[f32; 3]>) -> Result<[f32; 3]> {
    let o = offset.unwrap_or([0.0, 0.0, 0.0]);
    if o.iter().any(|v| !v.is_finite() || v.abs() > 1000.0) {
        return Err("model offset out of range");
    }
    Ok(o)
}

impl Entry {
    /// Validate a package declaration without making assumptions about
    /// which type IDs or sprites the player's chosen map will resolve,
    /// returning all referenced files in declaration order.
    fn declared_files(&self, version: u32) -> Result<Vec<&str>> {
        let mut files = Vec::with_capacity(3);
        let target = match self {
            Self::Model(m) => {
                let ModelEntry {
                    model,
                    file,
                    size,
                    yaw,
                    kind,
                    scale,
                    turret_file,
                    barrel_file,
                    turret_offset,
                    barrel_offset,
                    animations,
                } = m.as_ref();
                mesh::model_extension(file)?;
                model_size(*size, *yaw)?;
                entry_scale(version, *scale)?;
                validate_offset(*turret_offset)?;
                validate_offset(*barrel_offset)?;
                if let Some(anims) = animations {
                    anims.validate_all()?;
                }
                if let Some(k) = kind {
                    named_kind(EXPLICIT_MODEL_KINDS, k)?;
                }
                files.push(file.as_str());
                if let Some(tf) = turret_file {
                    mesh::model_extension(tf)?;
                    files.push(tf.as_str());
                }
                if let Some(bf) = barrel_file {
                    mesh::model_extension(bf)?;
                    files.push(bf.as_str());
                }
                model
            }
            Self::Icon {
                icon,
                file,
                kind,
                scale,
            } => {
                resources::image_format(file)?;
                entry_scale(version, *scale)?;
                if let Some(k) = kind {
                    named_kind(ICON_KINDS, k)?;
                }
                files.push(file.as_str());
                icon
            }
            Self::Sprite(grid) => {
                resources::image_format(&grid.file)?;
                grid.dimensions(version)?;
                files.push(grid.file.as_str());
                &grid.sprite
            }
        };
        if target.trim().is_empty() || target.chars().any(char::is_control) {
            return Err("invalid art target");
        }
        for file in &files {
            if !valid_name(file) {
                return Err("invalid file name");
            }
        }
        Ok(files)
    }

    /// Full sanitized detail and, when needed, a shorter menu label.
    fn labels(&self) -> (String, Option<String>) {
        let (kind, target, file) = match self {
            Self::Icon { icon, file, .. } => ("icon", icon, file),
            Self::Sprite(grid) => ("sprite", &grid.sprite, &grid.file),
            Self::Model(m) => ("model", &m.model, &m.file),
        };
        // Don't echo arbitrary paths or malformed input to the log.
        let target = if valid_name(target) { target } else { "?" };
        let file = if valid_name(file) {
            file
        } else {
            "invalid file name"
        };
        // Leave room for both labels beside the reason on a small menu.
        fn short(s: &str) -> String {
            match s.get(..36) {
                Some(prefix) if prefix != s => format!("{prefix}..."),
                _ => s.into(),
            }
        }
        let compact = (target.len() > 36 || file.len() > 36)
            .then(|| format!("{kind} {}, {}", short(target), short(file)));
        (format!("{kind} {target}, {file}"), compact)
    }
}

const IMPLICIT_MODEL_KINDS: &[(&str, ArtKind)] = &[
    ("vehicle", ArtKind::Vehicles),
    ("aircraft", ArtKind::Aircraft),
];
const EXPLICIT_MODEL_KINDS: &[(&str, ArtKind)] = &[
    ("vehicle", ArtKind::Vehicles),
    ("aircraft", ArtKind::Aircraft),
    ("building", ArtKind::Buildings),
    ("infantry", ArtKind::Infantry),
];
const ICON_KINDS: &[(&str, Kind)] = &[
    ("building", Kind::Building),
    ("vehicle", Kind::Vehicle),
    ("infantry", Kind::Infantry),
    ("aircraft", Kind::Aircraft),
];

const DEFAULT_MODEL_SIZE: u32 = 64;

fn model_size(size: Option<u32>, yaw: f32) -> Result<u32> {
    let size = size.unwrap_or(DEFAULT_MODEL_SIZE);
    if !(4..=128).contains(&size) || !yaw.is_finite() || yaw.abs() > 360.0 {
        return Err("model size or yaw out of range");
    }
    Ok(size)
}

fn named_kind<K: Copy>(kinds: &[(&str, K)], requested: &str) -> Result<K> {
    kinds
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(requested))
        .map(|&(_, kind)| kind)
        .ok_or("unsupported kind for this target")
}

// Different type registries may use the same name (S-0007 A22(e)).
// Never infer the kind from iteration order.
fn resolve_type<K: Copy, T>(
    kinds: &[(&str, K)],
    requested: Option<&str>,
    lookup: impl Fn(K) -> Option<T>,
    unknown: &'static str,
) -> Result<T> {
    if let Some(requested) = requested {
        let kind = named_kind(kinds, requested)?;
        return lookup(kind).ok_or("unknown type ID for requested kind");
    }
    let mut matches = kinds.iter().filter_map(|&(_, kind)| lookup(kind));
    let target = matches.next().ok_or(unknown)?;
    if matches.next().is_some() {
        return Err("ambiguous type ID, specify kind");
    }
    Ok(target)
}

fn icon_type(rules: &SimRules, name: &str, requested: Option<&str>) -> Result<TypeRef> {
    let folded = name.as_bytes().to_ascii_lowercase();
    resolve_type(
        ICON_KINDS,
        requested,
        |kind| {
            rules
                .index_of_folded(kind, &folded)
                .map(|index| TypeRef { kind, index })
        },
        "unknown icon type",
    )
}

/// Fit to a card, retaining aspect ratio. Filter premultiplied channels so
/// transparent padding doesn't tint the visible edges.
pub(crate) fn fit_icon(image: &Arc<RgbaImage>, bounds: (i32, i32)) -> Arc<RgbaImage> {
    let (w, h) = image.dimensions();
    let scale = (bounds.0 as f32 / w as f32).min(bounds.1 as f32 / h as f32);
    let fitted = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    if (fitted(w), fitted(h)) == (w, h) {
        return image.clone();
    }
    let mut tmp = (**image).clone();
    for pixel in tmp.pixels_mut() {
        let a = u32::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut resized = image::imageops::thumbnail(&tmp, fitted(w), fitted(h));
    for pixel in resized.pixels_mut() {
        let a = u32::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u32::from(*c) * 255 + a / 2) / a.max(1)).min(255) as u8;
        }
    }
    Arc::new(resized)
}

/// Parameters that affect model admission in a single layer. Animation playback
/// settings do not affect the load-time sweep, only the clips and step counts do.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ModelValidationKey {
    target: String,
    kind: Option<String>,
    file: String,
    turret: Option<String>,
    barrel: Option<String>,
    turret_offset: [u32; 3],
    barrel_offset: [u32; 3],
    size: u32,
    yaw: u32,
    scale: Option<u8>,
    sweep: Option<Vec<(ClipRef, u8)>>,
}

impl ModelValidationKey {
    fn new(model: &ModelEntry, animations: Option<&[(AnimState, ValidatedAnimSpec)]>) -> Self {
        let obj = resources::extension(&model.file) == "obj";
        Self {
            target: model.model.to_ascii_lowercase(),
            kind: model.kind.as_deref().map(str::to_ascii_lowercase),
            file: model.file.to_ascii_lowercase(),
            turret: model.turret_file.as_deref().map(str::to_ascii_lowercase),
            barrel: model.barrel_file.as_deref().map(str::to_ascii_lowercase),
            turret_offset: model.turret_offset.unwrap_or_default().map(f32::to_bits),
            barrel_offset: model.barrel_offset.unwrap_or_default().map(f32::to_bits),
            size: model.size.unwrap_or(DEFAULT_MODEL_SIZE),
            yaw: model.yaw.to_bits(),
            scale: model.scale,
            sweep: animations.map(|specs| {
                if obj {
                    return Vec::new();
                }
                specs
                    .iter()
                    .map(|(_, spec)| (spec.clip.clone(), spec.steps))
                    .collect()
            }),
        }
    }
}

/// Immutable source names identify rigs only within one layer. Keep just
/// raw extrema (or a failure), even if the mapping releases its geometry.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct SweepKey {
    file: String,
    centre: [u32; 3],
    clip: u8,
    steps: u8,
}

struct LayerLoader<'a, 'b> {
    files: Resources<'a>,
    provider: Option<&'a str>,
    layer: Option<Arc<str>>,
    version: u32,
    import: &'a Import,
    assets: &'a Assets,
    rules: Option<&'a SimRules>,
    /// Per-layer derivative cache keyed by `(folded_filename, target_scale)` so
    /// 1× and HD variants of the same image never alias, and layers stay isolated.
    fitted: BTreeMap<(String, u8), Arc<RgbaImage>>,
    /// Separate static mesh vs animated rig caches (Section 1.1) so skinned GLBs
    /// load in `AnimatedRig` without poisoning `Static` and vice versa.
    raw_meshes: BTreeMap<String, Result<Arc<mesh::RawMesh>>>,
    raw_rigs: BTreeMap<String, Result<Arc<mesh::rig::RawRig>>>,
    // At most MAX_ENTRIES × seven declared states, discarded after this layer.
    sweeps: BTreeMap<SweepKey, Result<(Vec3, Vec3)>>,
    meshes: BTreeMap<String, Result<Arc<mesh::Mesh>>>,
    /// Body-only OBJ fallbacks share a normalized mesh, possibly with an
    /// earlier static entry that did not reserve animated storage.
    charged_bodies: BTreeSet<String>,
    rejected_models: BTreeMap<ModelValidationKey, &'static str>,
    seen_models: BTreeSet<(ArtKind, usize)>,
    seen_sprites: BTreeSet<Vec<u8>>,
    seen_icons: BTreeSet<TypeRef>,
    model_pixels: &'b mut u64,
    sheet_pixels: &'b mut u64,
    rig_budget: &'b mut RigDecodeBudget,
    rig_sweep_tris: &'b mut u64,
    pack: &'b mut Pack,
    warnings: &'b mut Vec<String>,
}

impl LayerLoader<'_, '_> {
    fn diagnostic(&mut self, severity: ArtSeverity, entry: usize, message: String) {
        self.pack.diagnostics.push(ArtDiagnostic {
            severity,
            provider: self.provider.map(str::to_owned),
            entry: Some(entry),
            message,
        });
    }

    fn animation_fallback(&mut self, entry: usize, state: AnimState, reason: &str) {
        let message = format!(
            "{DIRECTORY} entry {entry} animation '{}' {reason}, using rest pose fallback",
            state.as_str()
        );
        self.diagnostic(ArtSeverity::Warning, entry, message.clone());
        self.warn(message);
    }

    fn warn(&mut self, message: String) {
        let full = match &self.layer {
            Some(name) => format!("{name}: {message}"),
            None => message,
        };
        if self.provider.is_none() {
            log::warn!("{full}");
        }
        self.warnings.push(full);
    }

    fn sprite_frames(&self, key: &[u8]) -> Result<Option<usize>> {
        // spec: S-0007 claims 6, 11, 13 and 15, S-0402 claim 5a. A file
        // extension alone can't distinguish map colour frames from tiles,
        // fog or light masks. Harvesting uses a fixed name outside the import.
        if key != crate::mapview::harvesting::SPRITE_FILE
            && !self.import.arts.values().any(|a| {
                a.sprite
                    .iter()
                    .chain(a.building_sprites.values())
                    .any(|name| name.eq_ignore_ascii_case(key))
            })
        {
            return Err("target is not a resolved colour sprite");
        }
        // The import resolves all types, but a map only loads the terrain,
        // overlays and smudges it uses. Ignore inactive mappings without
        // opening files or spending any of the pack's budgets.
        let Some(bytes) = self.assets.get(key) else {
            return Ok(None);
        };
        glasnost_fmt::shp::Shp::parse(bytes)
            .map(|shp| Some(shp.frames.len()))
            .map_err(|_| "invalid sprite target")
    }

    async fn load_raw_mesh(&mut self, file: &str) -> Result<Arc<mesh::RawMesh>> {
        let key = file.to_ascii_lowercase();
        if let Some(result) = self.raw_meshes.get(&key) {
            return result.clone();
        }
        let result = mesh::load_raw(&mut self.files, file).await;
        // An earlier part of this mapping can temporarily occupy the storage
        // a later part needs. Such a failure belongs to the whole mapping.
        if !matches!(result, Err(mesh::TRIANGLE_LIMIT)) {
            self.raw_meshes.insert(key, result.clone());
        }
        result
    }

    fn sweep_bounds(
        &mut self,
        file: &str,
        rig: &mesh::rig::RawRig,
        centre: Vec3,
        clip: u8,
        steps: u8,
    ) -> Result<(Vec3, Vec3)> {
        let key = SweepKey {
            file: file.to_ascii_lowercase(),
            centre: centre.to_array().map(f32::to_bits),
            clip,
            steps,
        };
        *self.sweeps.entry(key).or_insert_with(|| {
            // Reserve both allowances atomically before allocating transforms.
            // A failed sample still spends the full grid.
            let triangles = (rig.total_triangles as u64)
                .checked_mul(u64::from(steps))
                .and_then(|cost| self.rig_sweep_tris.checked_sub(cost))
                .ok_or("animated rig sweep budget exceeded")?;
            let index = usize::from(clip);
            rig.charge_evaluations(
                &mut self.files.model_work.rig_evaluations,
                Some(index),
                steps,
            )?;
            *self.rig_sweep_tris = triangles;
            let duration = rig.clip_duration(index).ok_or("unknown animation clip")?;
            let mut min = rig.rest_min;
            let mut max = rig.rest_max;
            for step in 0..steps {
                let t = sample_time(step, steps, duration);
                let (lo, hi, radius) = rig.evaluate_raw_bounds(index, t, centre)?;
                if !radius.is_finite() || radius > rig.rest_span * 2.5 {
                    return Err("animated clip excursion exceeds limit");
                }
                min = min.min(lo);
                max = max.max(hi);
            }
            Ok((min, max))
        })
    }

    async fn load_raw_rig(&mut self, file: &str) -> Result<Arc<mesh::rig::RawRig>> {
        let key = file.to_ascii_lowercase();
        if let Some(result) = self.raw_rigs.get(&key) {
            return result.clone();
        }
        let result = mesh::load_rig(&mut self.files, file, self.rig_budget).await;
        self.raw_rigs.insert(key, result.clone());
        result
    }

    async fn load_static_mesh(&mut self, file: &str) -> Result<Arc<mesh::Mesh>> {
        let key = file.to_ascii_lowercase();
        if let Some(result) = self.meshes.get(&key) {
            return result.clone();
        }
        let result = match self.load_raw_mesh(file).await {
            Ok(raw) => {
                let centre = raw.min + (raw.max - raw.min) * Vec3::new(0.5, 0.0, 0.5);
                raw.normalize_body(centre, 1.0 / raw.span)
            }
            Err(e) => Err(e),
        };
        self.meshes.insert(key, result.clone());
        result
    }

    #[allow(clippy::type_complexity)]
    async fn load_static_or_articulated(
        &mut self,
        policy: RestPolicy,
        file: &str,
        turret_file: Option<&str>,
        barrel_file: Option<&str>,
        turret_offset: [f32; 3],
        barrel_offset: [f32; 3],
    ) -> Result<(
        Arc<mesh::Mesh>,
        Option<Arc<mesh::Mesh>>,
        Option<Arc<mesh::Mesh>>,
        [f32; 3],
        [f32; 3],
    )> {
        if turret_file.is_none() && barrel_file.is_none() {
            if policy == RestPolicy::Animated
                && !self.charged_bodies.contains(&file.to_ascii_lowercase())
            {
                let raw = self.load_raw_mesh(file).await?;
                let triangles = self.rig_budget.reserve_rest(policy, [raw.rest_size()])?;
                if !self.meshes.contains_key(&file.to_ascii_lowercase()) {
                    self.files.model_work.charge_rig(triangles, 0)?;
                }
            }
            let mesh = self.load_static_mesh(file).await?;
            return Ok((mesh, None, None, [0.0; 3], [0.0; 3]));
        }
        let body_raw = self.load_raw_mesh(file).await?;
        let turret_raw = match turret_file {
            Some(tf) => Some(self.load_raw_mesh(tf).await?),
            None => None,
        };
        let barrel_raw = match barrel_file {
            Some(bf) => Some(self.load_raw_mesh(bf).await?),
            None => None,
        };
        let triangles = self.rig_budget.reserve_rest(
            policy,
            std::iter::once(&body_raw)
                .chain(&turret_raw)
                .chain(&barrel_raw)
                .map(|part| part.rest_size()),
        )?;
        let centre = body_raw.min + (body_raw.max - body_raw.min) * Vec3::new(0.5, 0.0, 0.5);
        let t_off = Vec3::from(turret_offset);
        let b_off = Vec3::from(barrel_offset);
        let mut norm_span = body_raw.span;
        if let Some(t) = &turret_raw {
            norm_span = norm_span.max(t_off.length() + t.max_radius);
        }
        if let Some(b) = &barrel_raw {
            norm_span = norm_span.max(t_off.length() + b_off.length() + b.max_radius);
        }
        if !norm_span.is_finite() || norm_span <= 0.0 {
            return Err("empty geometry");
        }
        let inv_span = 1.0 / norm_span;
        self.files.model_work.charge_rig(triangles, 0)?;
        let body_mesh = body_raw.normalize_body(centre, inv_span)?;
        let turret_mesh = turret_raw
            .as_ref()
            .map(|t| t.scale_part(inv_span))
            .transpose()?;
        let barrel_mesh = barrel_raw
            .as_ref()
            .map(|b| b.scale_part(inv_span))
            .transpose()?;
        Ok((
            body_mesh,
            turret_mesh,
            barrel_mesh,
            (t_off * inv_span).to_array(),
            (b_off * inv_span).to_array(),
        ))
    }

    async fn install(&mut self, id: usize, entry_num: usize, entry: Entry) -> Result<()> {
        let Entry::Model(model) = &entry else {
            return self.install_entry(id, entry_num, entry, None).await;
        };

        let animations = model
            .animations
            .as_ref()
            .map(RawAnimations::validate_all)
            .transpose()?;
        let key = ModelValidationKey::new(model, animations.as_deref());
        if let Some(&reason) = self.rejected_models.get(&key) {
            return Err(reason);
        }

        // Reclaim only storage on failure. Decode, expansion, sweep and
        // canonical raster work stay charged across entries and layers.
        let body = model.file.to_ascii_lowercase();
        let new_rig = !self.raw_rigs.contains_key(&body);
        let new_mesh = !self.meshes.contains_key(&body);
        let new_sources: Vec<_> = std::iter::once(&model.file)
            .chain(&model.turret_file)
            .chain(&model.barrel_file)
            .map(|name| name.to_ascii_lowercase())
            .filter(|key| !self.raw_meshes.contains_key(key))
            .collect();
        let retained_before = (*self.rig_budget, self.files.triangles);
        let result = self.install_entry(id, entry_num, entry, animations).await;
        if let Err(reason) = result {
            self.rejected_models.insert(key, reason);
            (*self.rig_budget, self.files.triangles) = retained_before;
            // Files are immutable within the layer. Keep failed source
            // decodes cached, but release all newly decoded payloads.
            if new_rig && self.raw_rigs.get(&body).is_some_and(|rig| rig.is_ok()) {
                self.raw_rigs.remove(&body);
            }
            if new_mesh && self.meshes.get(&body).is_some_and(|mesh| mesh.is_ok()) {
                self.meshes.remove(&body);
            }
            for key in new_sources {
                if self.raw_meshes.get(&key).is_some_and(|mesh| mesh.is_ok()) {
                    self.raw_meshes.remove(&key);
                }
            }
        }
        result
    }

    async fn install_entry(
        &mut self,
        id: usize,
        entry_num: usize,
        entry: Entry,
        validated_anims: Option<Vec<(AnimState, ValidatedAnimSpec)>>,
    ) -> Result<()> {
        match entry {
            Entry::Model(m) => {
                let policy = m.rest_policy();
                let ModelEntry {
                    model,
                    kind,
                    file,
                    size,
                    yaw,
                    scale,
                    turret_file,
                    barrel_file,
                    turret_offset,
                    barrel_offset,
                    animations: _,
                } = *m;
                let max_scale = entry_scale(self.version, scale)?;
                let turret_offset = validate_offset(turret_offset)?;
                let barrel_offset = validate_offset(barrel_offset)?;
                let kinds = if kind.is_some() {
                    EXPLICIT_MODEL_KINDS
                } else {
                    IMPLICIT_MODEL_KINDS
                };
                let (kind, idx) = resolve_type(
                    kinds,
                    kind.as_deref(),
                    |k| find_type(self.import, k, model.as_bytes()).map(|i| (k, i)),
                    "unknown vehicle or aircraft type",
                )?;
                if self.seen_models.contains(&(kind, idx)) {
                    return Err("duplicate model");
                }
                let size = model_size(size, yaw)?;
                // Reserve the worst-case 1× cropped rectangles of all 32 headings
                // at load time. Turning a unit can never evict another model; HD,
                // articulated and animated poses use separate bounded caches.
                let cost = 32 * u64::from(size + 2).pow(2);
                if cost > *self.model_pixels {
                    return Err("model pixel limit exceeded");
                }
                // spec: S-0105 claims 29, 40 and 44 (no-shadow and ground anchors).
                let shadow = !rule_bool(self.import, kind, idx, b"NoShadow", false);
                let ground_anchor = kind == ArtKind::Aircraft
                    || rule_bool(self.import, kind, idx, b"HunterSeeker", false);
                let has_anim_decl = validated_anims.is_some();
                let ext = mesh::model_extension(&file)?;

                let mut candidate = if let Some(anim_specs) = validated_anims {
                    if matches!(ext.as_str(), "gltf" | "glb") {
                        let rig = self.load_raw_rig(&file).await?;
                        let turret_raw = match turret_file.as_deref() {
                            Some(tf) => Some(self.load_raw_mesh(tf).await?),
                            None => None,
                        };
                        let barrel_raw = match barrel_file.as_deref() {
                            Some(bf) => Some(self.load_raw_mesh(bf).await?),
                            None => None,
                        };
                        let triangles = self.rig_budget.reserve_rest(
                            policy,
                            std::iter::once(rig.rest_size()).chain(
                                turret_raw
                                    .iter()
                                    .chain(&barrel_raw)
                                    .map(|part| part.rest_size()),
                            ),
                        )?;
                        let centre =
                            rig.rest_min + (rig.rest_max - rig.rest_min) * Vec3::new(0.5, 0.0, 0.5);
                        let t_off = Vec3::from(turret_offset);
                        let b_off = Vec3::from(barrel_offset);
                        let mut norm_span = rig.rest_span;
                        if let Some(t) = &turret_raw {
                            norm_span = norm_span.max(t_off.length() + t.max_radius);
                        }
                        if let Some(b) = &barrel_raw {
                            norm_span =
                                norm_span.max(t_off.length() + b_off.length() + b.max_radius);
                        }
                        if !norm_span.is_finite() || norm_span <= 0.0 {
                            return Err("empty geometry");
                        }
                        let inv_span = 1.0 / norm_span;
                        let norm_t_off = t_off * inv_span;
                        let norm_b_off = b_off * inv_span;

                        // Resolve declared animation clips against the rig.
                        let mut model_anims = ModelAnimations::default();
                        let mut sweep_pairs: BTreeSet<(u8, u8)> = BTreeSet::new();
                        let mut missing_states: Vec<AnimState> = Vec::new();
                        for (state, spec) in anim_specs {
                            let found = match &spec.clip {
                                ClipRef::Name(name) => rig.find_clip_by_name(name),
                                ClipRef::Index(i) => rig.find_clip_by_index(*i),
                            };
                            if let Some((clip_idx, duration_sec)) = found {
                                sweep_pairs.insert((clip_idx, spec.steps));
                                model_anims.set(
                                    state,
                                    ClipBinding::Resolved(ResolvedClip {
                                        clip_idx,
                                        duration_sec,
                                        duration_ms: duration_sec * 1000.0,
                                        looping: spec.looping,
                                        speed: spec.speed,
                                        scale_with_speed: spec.scale_with_speed,
                                        reference_speed: spec.reference_speed,
                                        steps: spec.steps,
                                    }),
                                );
                            } else {
                                model_anims.set(state, ClipBinding::Missing);
                                missing_states.push(state);
                            }
                        }

                        // Only the raw body excursion is shared. Normalization,
                        // articulation and projection remain mapping-specific.
                        let mut swept_min = (rig.rest_min - centre) * inv_span;
                        let mut swept_max = (rig.rest_max - centre) * inv_span;
                        for (clip, steps) in sweep_pairs {
                            let (min, max) = self.sweep_bounds(&file, &rig, centre, clip, steps)?;
                            swept_min = swept_min.min((min - centre) * inv_span);
                            swept_max = swept_max.max((max - centre) * inv_span);
                        }

                        // Fold articulated turret & barrel worst-case reach into swept bounds.
                        if let Some(t) = &turret_raw {
                            let tr = norm_t_off.length() + t.max_radius * inv_span;
                            swept_min = swept_min.min(Vec3::new(
                                -tr,
                                norm_t_off.y - t.max_radius * inv_span,
                                -tr,
                            ));
                            swept_max = swept_max.max(Vec3::new(
                                tr,
                                norm_t_off.y + t.max_radius * inv_span,
                                tr,
                            ));
                        }
                        if let Some(b) = &barrel_raw {
                            let br =
                                norm_t_off.length() + norm_b_off.length() + b.max_radius * inv_span;
                            let by = norm_t_off.y + norm_b_off.y;
                            swept_min =
                                swept_min.min(Vec3::new(-br, by - b.max_radius * inv_span, -br));
                            swept_max =
                                swept_max.max(Vec3::new(br, by + b.max_radius * inv_span, br));
                        }

                        let bounds = raster::compute_enclosing_bounds(
                            size, yaw, shadow, swept_min, swept_max,
                        )?;

                        let mut work = self.files.model_work;
                        work.charge_rig(triangles, 0)?;
                        rig.charge_evaluations(&mut work.rig_evaluations, None, 1)?;
                        self.files.model_work = work;
                        let body_mesh = rig.evaluate_rest(centre, inv_span)?;
                        let turret_mesh = turret_raw
                            .as_ref()
                            .map(|t| t.scale_part(inv_span))
                            .transpose()?;
                        let barrel_mesh = barrel_raw
                            .as_ref()
                            .map(|b| b.scale_part(inv_span))
                            .transpose()?;

                        for state in missing_states {
                            self.animation_fallback(entry_num, state, "clip not found");
                        }

                        Model {
                            id,
                            layer: self.layer.clone(),
                            entry: entry_num,
                            prepared_rest: None,
                            mesh: body_mesh,
                            turret: turret_mesh,
                            barrel: barrel_mesh,
                            turret_offset: norm_t_off.to_array(),
                            barrel_offset: norm_b_off.to_array(),
                            rig: Some(rig),
                            rig_centre: centre.to_array(),
                            rig_inv_span: inv_span,
                            animations: model_anims,
                            size,
                            yaw,
                            shadow,
                            ground_anchor,
                            max_scale,
                            raster_origin: bounds.raster_origin,
                            max_body_w_1x: bounds.max_body_w_1x,
                            max_body_h_1x: bounds.max_body_h_1x,
                            max_shadow_w_1x: bounds.max_shadow_w_1x,
                            max_shadow_h_1x: bounds.max_shadow_h_1x,
                        }
                    } else {
                        // OBJ model declaring `animations`: load static mesh and mark declared states `Missing`.
                        let (mesh, turret, barrel, norm_turret_offset, norm_barrel_offset) = self
                            .load_static_or_articulated(
                                policy,
                                &file,
                                turret_file.as_deref(),
                                barrel_file.as_deref(),
                                turret_offset,
                                barrel_offset,
                            )
                            .await?;
                        let mut model_anims = ModelAnimations::default();
                        for (state, _) in anim_specs {
                            model_anims.set(state, ClipBinding::Missing);
                            self.animation_fallback(entry_num, state, "unsupported on OBJ model");
                        }
                        let s2 = (size + 2) as usize;
                        Model {
                            id,
                            layer: self.layer.clone(),
                            entry: entry_num,
                            prepared_rest: None,
                            mesh,
                            turret,
                            barrel,
                            turret_offset: norm_turret_offset,
                            barrel_offset: norm_barrel_offset,
                            rig: None,
                            rig_centre: [0.0; 3],
                            rig_inv_span: 1.0,
                            animations: model_anims,
                            size,
                            yaw,
                            shadow,
                            ground_anchor,
                            max_scale,
                            raster_origin: size as i32 + 1,
                            max_body_w_1x: s2,
                            max_body_h_1x: s2,
                            max_shadow_w_1x: if shadow { s2 } else { 0 },
                            max_shadow_h_1x: if shadow { s2 } else { 0 },
                        }
                    }
                } else {
                    let (mesh, turret, barrel, norm_turret_offset, norm_barrel_offset) = self
                        .load_static_or_articulated(
                            policy,
                            &file,
                            turret_file.as_deref(),
                            barrel_file.as_deref(),
                            turret_offset,
                            barrel_offset,
                        )
                        .await?;
                    let s2 = (size + 2) as usize;
                    Model {
                        id,
                        layer: self.layer.clone(),
                        entry: entry_num,
                        prepared_rest: None,
                        mesh,
                        turret,
                        barrel,
                        turret_offset: norm_turret_offset,
                        barrel_offset: norm_barrel_offset,
                        rig: None,
                        rig_centre: [0.0; 3],
                        rig_inv_span: 1.0,
                        animations: ModelAnimations::default(),
                        size,
                        yaw,
                        shadow,
                        ground_anchor,
                        max_scale,
                        raster_origin: size as i32 + 1,
                        max_body_w_1x: s2,
                        max_body_h_1x: s2,
                        max_shadow_w_1x: if shadow { s2 } else { 0 },
                        max_shadow_h_1x: if shadow { s2 } else { 0 },
                    }
                };

                // For animated models and explicit building/infantry models, validate
                // the canonical 1× rest pose at load time before registering in `Pack::models`
                // (preserving existing static vehicle/aircraft runtime fallback semantics).
                if has_anim_decl || matches!(kind, ArtKind::Buildings | ArtKind::Infantry) {
                    let rest = raster::prepare_rest_pose(
                        &candidate,
                        &mut self.files.model_work.rest_samples,
                    )?;
                    // The same pack reservation bounds retained copies and
                    // the total pixels installed when opening each scene.
                    if rest.pixels() > cost {
                        return Err("model pixel limit exceeded");
                    }
                    candidate.prepared_rest = Some(Arc::new(rest));
                }
                if has_anim_decl && candidate.rig.is_none() && !candidate.is_articulated() {
                    // Commit only after validation, alongside the budget and mesh.
                    self.charged_bodies.insert(file.to_ascii_lowercase());
                }

                *self.model_pixels -= cost;
                self.seen_models.insert((kind, idx));
                self.pack.models.insert((kind, idx), candidate);
            }
            Entry::Sprite(grid) => {
                grid.dimensions(self.version)?;
                let key = grid.sprite.as_bytes().to_ascii_uppercase();
                if self.seen_sprites.contains(&key) {
                    return Err("duplicate sprite");
                }
                let Some(count) = self.sprite_frames(&key)? else {
                    return Ok(());
                };
                let img = self.files.image(&grid.file).await?;
                let sheet = Sheet::new(
                    id,
                    self.layer.clone(),
                    entry_num,
                    img,
                    count,
                    grid,
                    self.version,
                    self.sheet_pixels,
                )?;
                self.seen_sprites.insert(key.clone());
                self.pack.sprites.insert(key, sheet);
            }
            Entry::Icon {
                icon,
                kind,
                file,
                scale,
            } => {
                let scale = entry_scale(self.version, scale)?;
                let rules = self.rules.ok_or("unknown icon type")?;
                let ty = icon_type(rules, &icon, kind.as_deref())?;
                if self.seen_icons.contains(&ty) {
                    return Err("duplicate icon");
                }
                if !self.pack.icons.contains_key(&ty) && self.pack.icons.len() >= 128 {
                    return Err("icon limit exceeded");
                }
                let image = self.files.image(&file).await?;
                let folded = file.to_ascii_lowercase();
                let base = self
                    .fitted
                    .entry((folded.clone(), 1))
                    .or_insert_with(|| fit_icon(&image, CAMEO))
                    .clone();
                if scale > 1 {
                    let s = i32::from(scale).min(crate::game::display::MAX_COMPACT_FACTOR);
                    let bounds = (CAMEO.0 * s, CAMEO.1 * s);
                    let hd = self
                        .fitted
                        .entry((folded, scale))
                        .or_insert_with(|| fit_icon(&image, bounds))
                        .clone();
                    self.pack.hd_icons.insert(ty, (hd, scale));
                } else {
                    self.pack.hd_icons.remove(&ty);
                }
                self.seen_icons.insert(ty);
                self.pack.icons.insert(ty, base);
            }
        }
        Ok(())
    }
}

fn manifest(bytes: &[u8]) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| "invalid manifest")?;
    if !matches!(m.version, 1 | 2) {
        return Err("unsupported pack version");
    }
    if m.entries.len() > MAX_ENTRIES {
        return Err("too many entries");
    }
    Ok(m)
}

/// Parse the same declarations for archive imports and directory staging.
fn package_entries(bytes: &[u8]) -> std::result::Result<(u32, Vec<Entry>), String> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("pack.json: expected a JSON object".into());
    }
    let manifest = manifest(bytes).map_err(|why| format!("pack.json: {why}"))?;
    if manifest.entries.is_empty() {
        return Err("pack.json needs at least one entry".into());
    }
    let entries = manifest
        .entries
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            if !raw.get().starts_with('{') {
                return Err(format!("pack.json: expected an object at entry {}", i + 1));
            }
            serde_json::from_str(raw.get())
                .map_err(|_| format!("pack.json: invalid art entry {}", i + 1))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok((manifest.version, entries))
}

fn declared_files(
    entry: &Entry,
    version: u32,
    index: usize,
) -> std::result::Result<Vec<&str>, String> {
    entry
        .declared_files(version)
        .map_err(|why| format!("pack.json entry {}: {why}", index + 1))
}

impl Bundle {
    /// Validate declarations for a packaged ZIP, rejecting `"animations"` unless
    /// `allow_animations` is `true` (client-only cosmetic package).
    /// Returns whether any entry declares model animations.
    fn check_zip(&self, allow_animations: bool) -> std::result::Result<bool, String> {
        let bytes = self.get(MANIFEST).ok_or("Missing glasnost-art/pack.json")?;
        let (version, entries) = package_entries(bytes)?;
        let mut animated = false;
        for (i, entry) in entries.iter().enumerate() {
            if matches!(entry, Entry::Model(m) if m.animations.is_some()) {
                if !allow_animations {
                    return Err(ANIMATED_ZIP_ERROR.into());
                }
                animated = true;
            }
            for file in declared_files(entry, version, i)? {
                if self.get(file).is_none() {
                    return Err(format!("Missing art file: {file}"));
                }
            }
        }
        Ok(animated)
    }
}

/// Decode each primary once without requiring an installation. The same
/// reader stages just the files the game requests, with no directory glob.
/// Dispatches by load mode (`Static` vs `AnimatedRig`) with separate caches so
/// skinned GLBs load in animated entries without poisoning static entries.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn stage_files(
    read: &mut impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> std::result::Result<(), String> {
    stage_files_with_budget(read, &mut RigDecodeBudget::default()).await
}

#[cfg(not(target_arch = "wasm32"))]
async fn stage_files_with_budget(
    read: &mut impl FnMut(&str, u64) -> Result<Vec<u8>>,
    pack_budget: &mut RigDecodeBudget,
) -> std::result::Result<(), String> {
    let mut budget = *pack_budget;
    let mut files = Resources::staging(read);
    let bytes = files.read(MANIFEST).await?;
    let (version, entries) = package_entries(&bytes)?;
    if version >= 2 {
        let mut v2_upgraded = false;
        files.enable_v2_budgets(&mut v2_upgraded);
    }
    let mut static_models = BTreeMap::new();
    let mut animated_rigs = BTreeMap::new();
    let mut charged_bodies = BTreeSet::new();
    for (i, entry) in entries.iter().enumerate() {
        let names = declared_files(entry, version, i)?;
        match entry {
            Entry::Model(m) => {
                let policy = m.rest_policy();
                let use_rig = policy == RestPolicy::Animated
                    && matches!(resources::extension(&m.file).as_str(), "gltf" | "glb");
                let mut parts = Vec::with_capacity(names.len());
                for (pos, name) in names.into_iter().enumerate() {
                    let error =
                        |why: &'static str| format!("{DIRECTORY}/{name} (entry {}): {why}", i + 1);
                    let is_rig_body = use_rig && pos == 0;
                    let cache = if is_rig_body {
                        &mut animated_rigs
                    } else {
                        &mut static_models
                    };
                    let size = match cache.entry(name.to_ascii_lowercase()) {
                        std::collections::btree_map::Entry::Occupied(e) => *e.get(),
                        std::collections::btree_map::Entry::Vacant(e) => {
                            let size = if is_rig_body {
                                mesh::load_rig(&mut files, name, &mut budget)
                                    .await
                                    .map_err(error)?
                                    .rest_size()
                            } else {
                                mesh::load_raw(&mut files, name)
                                    .await
                                    .map_err(error)?
                                    .rest_size()
                            };
                            e.insert(size);
                            size
                        }
                    };
                    parts.push(size);
                }
                let shared_body = policy == RestPolicy::Animated && !use_rig && parts.len() == 1;
                if !shared_body || charged_bodies.insert(m.file.to_ascii_lowercase()) {
                    budget.reserve_rest(policy, parts).map_err(|why| {
                        format!("{DIRECTORY}/{} (entry {}): {why}", m.file, i + 1)
                    })?;
                }
            }
            Entry::Icon { .. } | Entry::Sprite(_) => {
                let name = names[0];
                let error =
                    |why: &'static str| format!("{DIRECTORY}/{name} (entry {}): {why}", i + 1);
                // Images are cached, but each grid must fit the shared pixels.
                let image = files.image(name).await.map_err(error)?;
                if let Entry::Sprite(grid) = entry {
                    grid.cell_size(&image, version).map_err(error)?;
                }
            }
        }
    }
    *pack_budget = budget;
    Ok(())
}

const V1_SHEET_PIXELS: u64 = 4 * 1024 * 1024;
const HD_SHEET_PIXELS: u64 = 32 * 1024 * 1024;
const MAX_RIG_RETAINED_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RIG_EXPANDED_TRIS: usize = 131_072;
const MAX_EXPANDED_KEY_VALUES_PACK: usize = 65_536;
const MAX_SWEEP_TRIS_PACK: u64 = 2_000_000;

struct LoadBudgets {
    model_pixels: u64,
    sheet_pixels: u64,
    v1_sheet_pixels: u64,
    v2_sheet_upgraded: bool,
    decode_pixels: u64,
    v1_decode_pixels: u64,
    v2_decode_upgraded: bool,
    triangles: usize,
    model_work: resources::ModelWork,
    rig_budget: RigDecodeBudget,
    rig_sweep_tris: u64,
    next_id: usize,
}

impl Default for LoadBudgets {
    fn default() -> Self {
        Self {
            model_pixels: 8 * 1024 * 1024,
            sheet_pixels: V1_SHEET_PIXELS,
            v1_sheet_pixels: V1_SHEET_PIXELS,
            v2_sheet_upgraded: false,
            decode_pixels: resources::PACK_PIXELS,
            v1_decode_pixels: resources::PACK_PIXELS,
            v2_decode_upgraded: false,
            triangles: resources::PACK_TRIANGLES,
            model_work: resources::ModelWork::default(),
            rig_budget: RigDecodeBudget::default(),
            rig_sweep_tris: MAX_SWEEP_TRIS_PACK,
            next_id: 0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn load_layer<'a>(
    mut files: Resources<'a>,
    provider: Option<&'a str>,
    prefix_layer: bool,
    import: &'a Import,
    assets: &'a Assets,
    rules: Option<&'a SimRules>,
    budgets: &mut LoadBudgets,
    pack: &mut Pack,
    warnings: &mut Vec<String>,
) {
    let layer_prefix = provider.filter(|_| prefix_layer);
    let manifest = match files.read(MANIFEST).await.and_then(|b| manifest(&b)) {
        Ok(m) => m,
        Err(e) => {
            let msg = format!("{DIRECTORY}/{MANIFEST} ignored ({e}), using original art");
            pack.diagnostics.push(ArtDiagnostic {
                severity: ArtSeverity::Error,
                provider: provider.map(str::to_owned),
                entry: None,
                message: msg.clone(),
            });
            let full = match layer_prefix {
                Some(name) => format!("{name}: {msg}"),
                None => msg,
            };
            if provider.is_none() {
                log::warn!("{full}");
            }
            warnings.push(full);
            return;
        }
    };
    let version = manifest.version;
    let (start_decode, start_sheet) = if version >= 2 {
        if !budgets.v2_sheet_upgraded {
            budgets.sheet_pixels = budgets
                .sheet_pixels
                .saturating_add(HD_SHEET_PIXELS - V1_SHEET_PIXELS);
            budgets.v2_sheet_upgraded = true;
        }
        files = files.with_budgets(budgets.decode_pixels, budgets.triangles);
        files.enable_v2_budgets(&mut budgets.v2_decode_upgraded);
        (files.remaining_budgets().0, budgets.sheet_pixels)
    } else {
        let decode = budgets.decode_pixels.min(budgets.v1_decode_pixels);
        let sheet = budgets.sheet_pixels.min(budgets.v1_sheet_pixels);
        files = files.with_budgets(decode, budgets.triangles);
        (decode, sheet)
    };
    files.model_work = budgets.model_work;
    let mut layer_sheet = start_sheet;
    let mut loader = LayerLoader {
        files,
        provider,
        layer: layer_prefix.map(Arc::<str>::from),
        version,
        import,
        assets,
        rules,
        fitted: BTreeMap::new(),
        raw_meshes: BTreeMap::new(),
        raw_rigs: BTreeMap::new(),
        sweeps: BTreeMap::new(),
        meshes: BTreeMap::new(),
        charged_bodies: BTreeSet::new(),
        rejected_models: BTreeMap::new(),
        seen_models: BTreeSet::new(),
        seen_sprites: BTreeSet::new(),
        seen_icons: BTreeSet::new(),
        model_pixels: &mut budgets.model_pixels,
        sheet_pixels: &mut layer_sheet,
        rig_budget: &mut budgets.rig_budget,
        rig_sweep_tris: &mut budgets.rig_sweep_tris,
        pack,
        warnings,
    };
    let mut bad = 0;
    for (i, value) in manifest.entries.into_iter().enumerate() {
        let id = budgets.next_id;
        budgets.next_id += 1;
        let entry_num = i + 1;
        let ((label, compact), result) = match serde_json::from_str::<Entry>(value.get()) {
            Ok(entry) => (entry.labels(), loader.install(id, entry_num, entry).await),
            Err(_) => (("unknown target".into(), None), Err("invalid entry fields")),
        };
        if let Err(e) = result {
            bad += 1;
            let message = |target: &str| {
                format!(
                    "{DIRECTORY} entry {entry_num} skipped ({e}), keeping existing art ({target})"
                )
            };
            loader.diagnostic(ArtSeverity::Error, entry_num, message(&label));
            if bad <= MAX_WARNINGS {
                loader.warn(message(compact.as_deref().unwrap_or(&label)));
            }
        }
    }
    if bad > MAX_WARNINGS {
        loader.warn(format!(
            "{DIRECTORY} skipped {} more invalid entries",
            bad - MAX_WARNINGS
        ));
    }
    let (decode_pixels, triangles) = loader.files.remaining_budgets();
    budgets.triangles = triangles;
    budgets.model_work = loader.files.model_work;
    if version >= 2 {
        budgets.decode_pixels = decode_pixels;
        budgets.sheet_pixels = layer_sheet;
    } else {
        let spent_decode = start_decode - decode_pixels;
        budgets.decode_pixels -= spent_decode;
        budgets.v1_decode_pixels -= spent_decode;
        let spent_sheet = start_sheet - layer_sheet;
        budgets.sheet_pixels -= spent_sheet;
        budgets.v1_sheet_pixels -= spent_sheet;
    }
}

pub(crate) async fn load(
    vfs: &Vfs,
    bundles: &[(String, Arc<Bundle>)],
    import: &Import,
    assets: &Assets,
    rules: Option<&SimRules>,
    warnings: &mut Vec<String>,
) -> Pack {
    let mut pack = Pack::default();
    let mut budgets = LoadBudgets::default();

    if bundles.is_empty() {
        let Some(picked) = Resources::picked(vfs) else {
            return pack;
        };
        load_layer(
            picked,
            None,
            false,
            import,
            assets,
            rules,
            &mut budgets,
            &mut pack,
            warnings,
        )
        .await;
        return pack;
    }

    let multi = bundles.len() > 1;
    for (name, bundle) in bundles {
        load_layer(
            Resources::bundled(bundle),
            Some(name),
            multi,
            import,
            assets,
            rules,
            &mut budgets,
            &mut pack,
            warnings,
        )
        .await;
    }
    pack
}
