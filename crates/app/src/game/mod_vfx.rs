//! Presentation-only custom VFX particles, beams, decals, and unit status
//! styles (`vfx.json`).
//!
//! All data here is strictly client-side presentation: it never enters
//! simulation state, layout hashes, or multiplayer content offers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use image::{ImageFormat, RgbaImage};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use super::mod_package::{ProviderId, Work, archive};

/// Maximum size in bytes of a mod's `vfx.json` manifest (256 KiB).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Maximum particle emitter specs per mod and combined across active mods.
pub const MAX_PARTICLES: usize = 64;
/// Maximum beam specs per mod and combined across active mods.
pub const MAX_BEAMS: usize = 32;
/// Maximum decal specs per mod and combined across active mods.
pub const MAX_DECALS: usize = 32;
/// Maximum status style specs per mod and combined across active mods.
pub const MAX_STATUSES: usize = 32;
/// Maximum status tag rules per mod and combined across active mods.
pub const MAX_TAG_RULES: usize = 64;
/// Maximum VFX hooks per mod and combined across active mods.
pub const MAX_HOOKS: usize = 128;
/// Maximum unit types listed in a single `TagPredicate`.
pub const MAX_UNIT_TYPES_PER_RULE: usize = 16;

/// Active match pixel budget for VFX sprite sheets, decals, and status overlays (4M px = 16 MiB RGBA).
pub const MAX_VFX_PIXELS: u64 = 4 * 1024 * 1024;
/// Local library pixel budget for VFX images across all installed packages (16M px = 64 MiB RGBA).
pub const LOCAL_MAX_VFX_PIXELS: u64 = 16 * 1024 * 1024;

/// Maximum per-image raw byte size for `scale == 1` VFX textures (4 MiB).
pub const MAX_VFX_IMAGE_BYTES_1X: usize = 4 * 1024 * 1024;
/// Maximum per-image raw byte size for `scale in 2..=4` VFX textures (8 MiB).
pub const MAX_VFX_IMAGE_BYTES_HD: usize = 8 * 1024 * 1024;
/// Maximum texture side in physical pixels.
pub const MAX_VFX_IMAGE_SIDE: u32 = 2048;
/// Maximum decoded pixels for a single VFX image (4M px).
pub const MAX_VFX_IMAGE_PIXELS: u64 = 4 * 1024 * 1024;

/// Compact compiled index into [`ModVfx::particles`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ParticleId(pub(crate) u16);

/// Compact compiled index into [`ModVfx::beams`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct BeamId(pub(crate) u16);

/// Compact compiled index into [`ModVfx::decals`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct DecalId(pub(crate) u16);

/// Compact compiled index into [`ModVfx::statuses`] (assigned in lexical key order).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct StatusId(pub(crate) u16);

/// Blend mode for particles and decals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum BlendMode {
    #[default]
    Alpha,
    Additive,
}

/// Blend mode for beams.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum BeamBlend {
    #[default]
    Additive,
    Alpha,
    Opaque,
}

/// Frame selection mode for decals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum DecalFrameSelect {
    #[default]
    Random,
    Sequence,
}

/// End behavior for sequence decals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum DecalEndMode {
    #[default]
    Hold,
    Loop,
}

/// Tint mode for unit status styles (maps 1-to-1 to `glasnost_render::compose::TintMode` 1..=6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum VfxTintMode {
    Mix,
    Additive,
    Multiply,
    Desaturate,
    Rim,
    Scanline,
}

/// Recipient for `apply_status` on weapon/warhead hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum StatusTarget {
    Victim,
    Attacker,
    SelfTarget,
}

/// Anchor location for `weapon` hooks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum HookAnchor {
    #[default]
    Muzzle,
    Target,
}

/// Trigger event kind for a VFX hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum HookEvent {
    Destroyed,
    Anim,
    Weapon,
    Warhead,
    Detonation,
    MoveTrail,
    DamagedTrail,
}

/// Verified built-in simulation status predicates (Section 3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum BuiltinSimState {
    MindControlled,
    Phased,
    BeingErased,
    Deactivated,
    BeingDrained,
    Smoking,
    Shielded,
    IronCurtain,
    ForceShield,
    Cloaked,
    Slowed,
    Buffed,
    Berserk,
    Veteran,
    Elite,
    Damaged,
}

impl BuiltinSimState {
    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "mind_controlled" => Some(Self::MindControlled),
            "phased" => Some(Self::Phased),
            "being_erased" => Some(Self::BeingErased),
            "deactivated" => Some(Self::Deactivated),
            "being_drained" => Some(Self::BeingDrained),
            "smoking" => Some(Self::Smoking),
            "shielded" => Some(Self::Shielded),
            "iron_curtain" => Some(Self::IronCurtain),
            "force_shield" => Some(Self::ForceShield),
            "cloaked" => Some(Self::Cloaked),
            "slowed" => Some(Self::Slowed),
            "buffed" => Some(Self::Buffed),
            "berserk" => Some(Self::Berserk),
            "veteran" => Some(Self::Veteran),
            "elite" => Some(Self::Elite),
            "damaged" => Some(Self::Damaged),
            _ => None,
        }
    }
}

/// Validated sprite-sheet asset used by textured particles, decals, or status overlays.
#[derive(Clone, Debug)]
pub(crate) struct VfxSpriteSheet {
    pub(crate) file: String,
    pub(crate) image: Arc<RgbaImage>,
    /// Unique sheet ID assigned during [`ModVfx::merge`] (0 prior to merge).
    pub(crate) sheet_id: usize,
    pub(crate) columns: u32,
    pub(crate) rows: u32,
    pub(crate) scale: u8,
    #[allow(dead_code)] // validated on load; constructed in mapview::mod_vfx_play tests
    pub(crate) physical_size: (u32, u32),
    #[allow(dead_code)] // validated on load; constructed in mapview::mod_vfx_play tests
    pub(crate) logical_size: (i32, i32),
    pub(crate) offset: [i32; 2],
}

impl VfxSpriteSheet {
    pub(crate) fn render_sheet(&self) -> Result<crate::art::Sheet, &'static str> {
        let grid = crate::art::EffectGrid::new(
            self.file.clone(),
            self.columns,
            self.rows,
            self.offset,
            self.scale,
        );
        // The archive loader already checked the encoded VFX byte limit.
        let mut sheet = grid.with_decoded_limits(
            self.image.clone(),
            0,
            MAX_VFX_IMAGE_PIXELS,
            MAX_VFX_IMAGE_SIDE,
        )?;
        sheet.set_id(self.sheet_id);
        Ok(sheet)
    }

    pub(crate) fn frame_count(&self) -> usize {
        (self.columns * self.rows) as usize
    }

    pub(crate) fn is_hd(&self) -> bool {
        self.scale > 1
    }
}

/// Textured sprite configuration for a particle emitter.
#[derive(Clone, Debug)]
pub(crate) struct ParticleSpriteSpec {
    pub(crate) sheet: VfxSpriteSheet,
    pub(crate) fps: f32,
    pub(crate) loop_frames: bool,
}

/// Validated particle emitter specification.
#[derive(Clone, Debug)]
pub(crate) struct ParticleEmitterSpec {
    pub(crate) count: u16,
    pub(crate) lifetime_ms: [u32; 2],
    pub(crate) speed: [f32; 2],
    pub(crate) spread_deg: f32,
    pub(crate) gravity: f32,
    pub(crate) drag: f32,
    pub(crate) z_offset: i32,
    pub(crate) size: u8,
    pub(crate) color_start: [u8; 4],
    pub(crate) color_end: [u8; 4],
    pub(crate) blend: BlendMode,
    pub(crate) trail_interval_ms: u32,
    pub(crate) sprite: Option<ParticleSpriteSpec>,
}

/// Validated beam specification.
#[derive(Clone, Debug)]
pub(crate) struct BeamSpec {
    pub(crate) id: String,
    pub(crate) duration_ms: u32,
    pub(crate) width: u8,
    pub(crate) color: [u8; 4],
    pub(crate) core_color: Option<[u8; 4]>,
    pub(crate) blend: BeamBlend,
    pub(crate) arc_segments: u8,
    pub(crate) arc_jitter: u8,
    pub(crate) fade: bool,
    #[allow(dead_code)] // verified by merge provenance tests
    pub(crate) provider: ProviderId,
}

/// Validated ground decal specification.
#[derive(Clone, Debug)]
pub(crate) struct DecalSpec {
    #[allow(dead_code)] // constructed in mapview::mod_vfx_play tests
    pub(crate) id: String,
    pub(crate) sheet: VfxSpriteSheet,
    pub(crate) frame_select: DecalFrameSelect,
    pub(crate) fps: f32,
    pub(crate) end_mode: DecalEndMode,
    pub(crate) lifetime_ms: u32,
    pub(crate) fade_ms: u32,
    pub(crate) blend: BlendMode,
    #[allow(dead_code)] // constructed in mapview::mod_vfx_play tests
    pub(crate) provider: ProviderId,
}

/// Validated status tint parameters.
#[derive(Clone, Debug)]
pub(crate) struct StatusTintSpec {
    pub(crate) mode: VfxTintMode,
    pub(crate) color: [u8; 3],
    pub(crate) intensity: f32,
    pub(crate) pulse_min: Option<f32>,
    pub(crate) pulse_hz: f32,
}

/// Validated animated status overlay parameters.
#[derive(Clone, Debug)]
pub(crate) struct StatusOverlaySpec {
    pub(crate) sheet: VfxSpriteSheet,
    pub(crate) fps: f32,
}

/// Validated status visual style specification.
#[derive(Clone, Debug)]
pub(crate) struct StatusStyleSpec {
    pub(crate) priority: i32,
    pub(crate) tint: Option<StatusTintSpec>,
    pub(crate) translucency: Option<u8>,
    pub(crate) overlay: Option<StatusOverlaySpec>,
}

/// Validated predicate for a status tag rule (all specified fields combine via logical AND).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagPredicate {
    /// Uppercase unit/building type IDs (empty = unrestricted, else up to 16 entries).
    pub(crate) unit_types: Vec<String>,
    pub(crate) state: Option<BuiltinSimState>,
    pub(crate) health_below_pct: Option<u8>,
    pub(crate) speed_below_pct: Option<u16>,
    pub(crate) speed_above_pct: Option<u16>,
    pub(crate) firepower_above_pct: Option<u16>,
    pub(crate) armour_above_pct: Option<u16>,
}

/// Validated status tag rule prior to cross-layer ID compilation.
#[derive(Clone, Debug)]
pub(crate) struct StatusTagRuleSpec {
    pub(crate) tag: String,
    pub(crate) when: TagPredicate,
}

/// Validated `apply_status` action on a `weapon` or `warhead` hook (uncompiled).
#[derive(Clone, Debug)]
pub(crate) struct ApplyStatusSpec {
    pub(crate) tag: String,
    pub(crate) target: StatusTarget,
    pub(crate) duration_ms: u32,
}

/// Validated VFX hook prior to cross-layer ID compilation.
#[derive(Clone, Debug)]
pub(crate) struct VfxHookSpec {
    pub(crate) on: HookEvent,
    /// Normalized ASCII-uppercase target ID, if present.
    pub(crate) target: Option<String>,
    pub(crate) particles: Vec<String>,
    pub(crate) beams: Vec<String>,
    pub(crate) decals: Vec<String>,
    pub(crate) anchor: HookAnchor,
    pub(crate) apply_status: Option<ApplyStatusSpec>,
    pub(crate) health_below_pct: u8,
    pub(crate) delay_ms: u32,
    pub(crate) provider: ProviderId,
}

/// Per-package validated VFX layer retained on [`super::mod_package::ModPackage`].
#[derive(Clone, Debug)]
pub(crate) struct VfxLayer {
    pub(crate) particles: BTreeMap<String, ParticleEmitterSpec>,
    pub(crate) beams: BTreeMap<String, BeamSpec>,
    pub(crate) decals: BTreeMap<String, DecalSpec>,
    pub(crate) statuses: BTreeMap<String, StatusStyleSpec>,
    pub(crate) tag_rules: Vec<StatusTagRuleSpec>,
    pub(crate) hooks: Vec<VfxHookSpec>,
    unique_pixels: u64,
}

impl VfxLayer {
    /// Total decoded RGBA pixels across unique images retained by this layer.
    pub(crate) fn unique_pixels(&self) -> u64 {
        self.unique_pixels
    }
}

/// Compiled `apply_status` action referencing a compact [`StatusId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompiledApplyStatus {
    pub(crate) status: StatusId,
    pub(crate) target: StatusTarget,
    pub(crate) duration_ms: u32,
}

/// Compiled status tag rule referencing a compact [`StatusId`].
#[derive(Clone, Debug)]
pub(crate) struct CompiledTagRule {
    pub(crate) status: StatusId,
    pub(crate) when: TagPredicate,
}

/// Compiled VFX hook referencing compact `u16` IDs.
#[derive(Clone, Debug)]
pub(crate) struct CompiledHook {
    pub(crate) on: HookEvent,
    pub(crate) target: Option<String>,
    pub(crate) particles: Vec<ParticleId>,
    pub(crate) beams: Vec<BeamId>,
    pub(crate) decals: Vec<DecalId>,
    pub(crate) anchor: HookAnchor,
    pub(crate) apply_status: Option<CompiledApplyStatus>,
    pub(crate) health_below_pct: u8,
    pub(crate) delay_ms: u32,
    #[allow(dead_code)] // constructed in mapview::mod_vfx_play tests and verified by merge tests
    pub(crate) provider: ProviderId,
}

/// Composed, ID-compiled presentation-only VFX set merged across ordered providers.
#[derive(Clone, Debug, Default)]
pub(crate) struct ModVfx {
    pub(crate) particles: Vec<ParticleEmitterSpec>,
    pub(crate) beams: Vec<BeamSpec>,
    pub(crate) decals: Vec<DecalSpec>,
    pub(crate) statuses: Vec<StatusStyleSpec>,
    pub(crate) tag_rules: Vec<CompiledTagRule>,
    pub(crate) hooks: Vec<CompiledHook>,
    /// Direct built-in status keys declared in `statuses`, mapped to their compact [`StatusId`].
    pub(crate) builtin_statuses: Vec<(BuiltinSimState, StatusId)>,
    /// Hook lookup index keyed by `(HookEvent, Option<uppercase_target>) -> index in `hooks``.
    pub(crate) hook_index: BTreeMap<(HookEvent, Option<String>), usize>,
    #[allow(dead_code)] // visible for mapview::mod_vfx_play struct-update test construction
    pub(crate) unique_pixels: u64,
}

impl ModVfx {
    /// Merge ordered `(ProviderId, &VfxLayer)` layers with last-wins override
    /// semantics by ID and `(on, normalized_target)`, enforcing all combined caps.
    pub(crate) fn merge(layers: &[(ProviderId, &VfxLayer)]) -> Result<Self, String> {
        let mut particles_map: BTreeMap<String, ParticleEmitterSpec> = BTreeMap::new();
        let mut beams_map: BTreeMap<String, BeamSpec> = BTreeMap::new();
        let mut decals_map: BTreeMap<String, DecalSpec> = BTreeMap::new();
        let mut statuses_map: BTreeMap<String, StatusStyleSpec> = BTreeMap::new();
        let mut raw_tag_rules: Vec<StatusTagRuleSpec> = Vec::new();
        let mut hooks_map: BTreeMap<(HookEvent, Option<String>), VfxHookSpec> = BTreeMap::new();

        for &(provider, layer) in layers {
            for (k, v) in &layer.particles {
                particles_map.insert(k.clone(), v.clone());
            }
            for (k, v) in &layer.beams {
                let mut item = v.clone();
                item.provider = provider;
                beams_map.insert(k.clone(), item);
            }
            for (k, v) in &layer.decals {
                let mut item = v.clone();
                item.provider = provider;
                decals_map.insert(k.clone(), item);
            }
            for (k, v) in &layer.statuses {
                statuses_map.insert(k.clone(), v.clone());
            }
            for rule in &layer.tag_rules {
                raw_tag_rules.push(rule.clone());
            }
            for hook in &layer.hooks {
                let mut h = hook.clone();
                h.provider = provider;
                hooks_map.insert((h.on, h.target.clone()), h);
            }
        }

        if particles_map.len() > MAX_PARTICLES {
            return Err(format!(
                "VFX: combined particle emitters exceed {MAX_PARTICLES}"
            ));
        }
        if beams_map.len() > MAX_BEAMS {
            return Err(format!("VFX: combined beams exceed {MAX_BEAMS}"));
        }
        if decals_map.len() > MAX_DECALS {
            return Err(format!("VFX: combined decals exceed {MAX_DECALS}"));
        }
        if statuses_map.len() > MAX_STATUSES {
            return Err(format!("VFX: combined status styles exceed {MAX_STATUSES}"));
        }
        if raw_tag_rules.len() > MAX_TAG_RULES {
            return Err(format!(
                "VFX: combined status tag_rules exceed {MAX_TAG_RULES}"
            ));
        }
        if hooks_map.len() > MAX_HOOKS {
            return Err(format!("VFX: combined hooks exceed {MAX_HOOKS}"));
        }

        // Count unique decoded RGBA pixels retained across merged entries.
        let mut seen_ptrs = BTreeSet::new();
        let mut unique_pixels = 0u64;
        let mut charge_sheet = |sheet: &VfxSpriteSheet| {
            let ptr = Arc::as_ptr(&sheet.image) as usize;
            if seen_ptrs.insert(ptr) {
                let (w, h) = sheet.image.dimensions();
                unique_pixels = unique_pixels.saturating_add(u64::from(w) * u64::from(h));
            }
        };
        for p in particles_map.values() {
            if let Some(s) = &p.sprite {
                charge_sheet(&s.sheet);
            }
        }
        for d in decals_map.values() {
            charge_sheet(&d.sheet);
        }
        for st in statuses_map.values() {
            if let Some(o) = &st.overlay {
                charge_sheet(&o.sheet);
            }
        }
        if unique_pixels > MAX_VFX_PIXELS {
            return Err(format!(
                "VFX: combined decoded textures exceed {}M pixel budget",
                MAX_VFX_PIXELS / (1024 * 1024)
            ));
        }

        let mut next_sheet_id = 0usize;
        let mut particle_ids = BTreeMap::new();
        let mut particles = Vec::with_capacity(particles_map.len());
        for (k, mut spec) in particles_map {
            let id = ParticleId(particles.len() as u16);
            if let Some(s) = &mut spec.sprite {
                s.sheet.sheet_id = next_sheet_id;
                next_sheet_id += 1;
            }
            particle_ids.insert(k, id);
            particles.push(spec);
        }

        let mut beam_ids = BTreeMap::new();
        let mut beams = Vec::with_capacity(beams_map.len());
        for (k, spec) in beams_map {
            let id = BeamId(beams.len() as u16);
            beam_ids.insert(k, id);
            beams.push(spec);
        }

        let mut decal_ids = BTreeMap::new();
        let mut decals = Vec::with_capacity(decals_map.len());
        for (k, mut spec) in decals_map {
            let id = DecalId(decals.len() as u16);
            spec.sheet.sheet_id = next_sheet_id;
            next_sheet_id += 1;
            decal_ids.insert(k, id);
            decals.push(spec);
        }

        let mut status_ids = BTreeMap::new();
        let mut statuses = Vec::with_capacity(statuses_map.len());
        let mut builtin_statuses = Vec::new();
        for (k, mut spec) in statuses_map {
            let id = StatusId(statuses.len() as u16);
            if let Some(o) = &mut spec.overlay {
                o.sheet.sheet_id = next_sheet_id;
                next_sheet_id += 1;
            }
            if let Some(builtin) = BuiltinSimState::parse(&k) {
                builtin_statuses.push((builtin, id));
            }
            status_ids.insert(k, id);
            statuses.push(spec);
        }

        let mut tag_rules = Vec::with_capacity(raw_tag_rules.len());
        for rule in raw_tag_rules {
            let status = *status_ids
                .get(&rule.tag)
                .ok_or_else(|| format!("VFX: tag_rule references unknown status '{}'", rule.tag))?;
            tag_rules.push(CompiledTagRule {
                status,
                when: rule.when,
            });
        }

        let mut hooks = Vec::with_capacity(hooks_map.len());
        let mut hook_index = BTreeMap::new();
        for ((on, target), h) in hooks_map {
            let p_ids: Vec<ParticleId> = h
                .particles
                .iter()
                .map(|id| {
                    particle_ids
                        .get(id)
                        .copied()
                        .ok_or_else(|| format!("VFX: hook references unknown particle '{id}'"))
                })
                .collect::<Result<_, _>>()?;
            let b_ids: Vec<BeamId> = h
                .beams
                .iter()
                .map(|id| {
                    beam_ids
                        .get(id)
                        .copied()
                        .ok_or_else(|| format!("VFX: hook references unknown beam '{id}'"))
                })
                .collect::<Result<_, _>>()?;
            let d_ids: Vec<DecalId> = h
                .decals
                .iter()
                .map(|id| {
                    decal_ids
                        .get(id)
                        .copied()
                        .ok_or_else(|| format!("VFX: hook references unknown decal '{id}'"))
                })
                .collect::<Result<_, _>>()?;
            let apply_status = h
                .apply_status
                .map(|a| {
                    let status = *status_ids.get(&a.tag).ok_or_else(|| {
                        format!(
                            "VFX: hook apply_status references unknown status '{}'",
                            a.tag
                        )
                    })?;
                    Ok::<_, String>(CompiledApplyStatus {
                        status,
                        target: a.target,
                        duration_ms: a.duration_ms,
                    })
                })
                .transpose()?;
            let idx = hooks.len();
            hook_index.insert((on, target.clone()), idx);
            hooks.push(CompiledHook {
                on,
                target,
                particles: p_ids,
                beams: b_ids,
                decals: d_ids,
                anchor: h.anchor,
                apply_status,
                health_below_pct: h.health_below_pct,
                delay_ms: h.delay_ms,
                provider: h.provider,
            });
        }

        Ok(Self {
            particles,
            beams,
            decals,
            statuses,
            tag_rules,
            hooks,
            builtin_statuses,
            hook_index,
            unique_pixels,
        })
    }

    /// Look up the compiled hook for `(event, target)` applying exact-target > wildcard precedence.
    pub(crate) fn find_hook(
        &self,
        event: HookEvent,
        target_upper: Option<&str>,
    ) -> Option<&CompiledHook> {
        if let Some(t) = target_upper
            && let Some(&idx) = self.hook_index.get(&(event, Some(t.to_owned())))
        {
            return self.hooks.get(idx);
        }
        if matches!(
            event,
            HookEvent::Destroyed
                | HookEvent::MoveTrail
                | HookEvent::DamagedTrail
                | HookEvent::Detonation
        ) && let Some(&idx) = self.hook_index.get(&(event, None))
        {
            return self.hooks.get(idx);
        }
        None
    }

    /// Whether any compiled particle sprite, decal, or status overlay uses HD (`scale > 1`).
    pub(crate) fn has_hd_art(&self) -> bool {
        self.particles
            .iter()
            .any(|p| p.sprite.as_ref().is_some_and(|s| s.sheet.is_hd()))
            || self.decals.iter().any(|d| d.sheet.is_hd())
            || self
                .statuses
                .iter()
                .any(|s| s.overlay.as_ref().is_some_and(|o| o.sheet.is_hd()))
    }
}

// ---------------------------------------------------------------------------
// Strict raw-JSON parsing & validation
// ---------------------------------------------------------------------------

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn format_json_error(e: &serde_json::Error) -> String {
    let detail = e.to_string();
    let reason = if detail.starts_with("duplicate field") {
        "duplicate field"
    } else if detail.starts_with("missing field") {
        "missing required field"
    } else if detail.starts_with("unknown field") {
        "unknown field"
    } else if e.is_data() {
        "wrong field type or value"
    } else {
        "invalid JSON"
    };
    format!("line {}, column {}: {reason}", e.line(), e.column())
}

fn parse_json_object<T: DeserializeOwned>(raw: &RawValue) -> Result<T, String> {
    let bytes = raw.get().as_bytes();
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    serde_json::from_slice(bytes).map_err(|e| format_json_error(&e))
}

fn valid_slug(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=48).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn valid_target_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

fn image_format_and_ext(path: &str) -> Result<(ImageFormat, &'static str), String> {
    archive::key(path)?;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        Ok((ImageFormat::Png, ".png"))
    } else if lower.ends_with(".webp") {
        Ok((ImageFormat::WebP, ".webp"))
    } else if lower.ends_with(".jpg") {
        Ok((ImageFormat::Jpeg, ".jpg"))
    } else if lower.ends_with(".jpeg") {
        Ok((ImageFormat::Jpeg, ".jpeg"))
    } else {
        Err(format!(
            "expected a .png, .webp, .jpg or .jpeg image: {path}"
        ))
    }
}

fn image_max_bytes(scale: u8) -> usize {
    if scale <= 1 {
        MAX_VFX_IMAGE_BYTES_1X
    } else {
        MAX_VFX_IMAGE_BYTES_HD
    }
}

struct StrictSlugMap {
    section: &'static str,
    max_entries: usize,
}

impl<'de> de::DeserializeSeed<'de> for StrictSlugMap {
    type Value = Vec<(String, Box<RawValue>)>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StrictSlugMap {
    type Value = Vec<(String, Box<RawValue>)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a JSON object for {}", self.section)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        while let Some((key, val)) = map.next_entry::<String, Box<RawValue>>()? {
            if out.len() >= self.max_entries {
                return Err(de::Error::custom(format!(
                    "{}: use at most {} entries",
                    self.section, self.max_entries
                )));
            }
            if !valid_slug(&key) {
                return Err(de::Error::custom(format!(
                    "{}: invalid slug id",
                    self.section
                )));
            }
            if !seen.insert(key.to_ascii_lowercase()) {
                return Err(de::Error::custom(format!(
                    "{}: duplicate key (case-insensitive)",
                    self.section
                )));
            }
            out.push((key, val));
        }
        Ok(out)
    }
}

struct RawVfxManifest {
    schema: u32,
    particles: Vec<(String, Box<RawValue>)>,
    beams: Vec<(String, Box<RawValue>)>,
    decals: Vec<(String, Box<RawValue>)>,
    statuses: Vec<(String, Box<RawValue>)>,
    tag_rules: Vec<Box<RawValue>>,
    hooks: Vec<Box<RawValue>>,
}

struct RawVfxManifestVisitor;

impl<'de> Visitor<'de> for RawVfxManifestVisitor {
    type Value = RawVfxManifest;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a vfx.json object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut schema = None;
        let mut particles = None;
        let mut beams = None;
        let mut decals = None;
        let mut statuses = None;
        let mut tag_rules = None;
        let mut hooks = None;
        let mut seen_keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen_keys.insert(key.to_ascii_lowercase()) {
                return Err(de::Error::custom("duplicate field"));
            }
            match key.as_str() {
                "schema" => schema = Some(map.next_value::<u32>()?),
                "particles" => {
                    particles = Some(map.next_value_seed(StrictSlugMap {
                        section: "particles",
                        max_entries: MAX_PARTICLES,
                    })?);
                }
                "beams" => {
                    beams = Some(map.next_value_seed(StrictSlugMap {
                        section: "beams",
                        max_entries: MAX_BEAMS,
                    })?);
                }
                "decals" => {
                    decals = Some(map.next_value_seed(StrictSlugMap {
                        section: "decals",
                        max_entries: MAX_DECALS,
                    })?);
                }
                "statuses" => {
                    statuses = Some(map.next_value_seed(StrictSlugMap {
                        section: "statuses",
                        max_entries: MAX_STATUSES,
                    })?);
                }
                "tag_rules" => {
                    let list: Vec<Box<RawValue>> = map.next_value()?;
                    if list.len() > MAX_TAG_RULES {
                        return Err(de::Error::custom(format!(
                            "tag_rules: use at most {MAX_TAG_RULES} entries"
                        )));
                    }
                    tag_rules = Some(list);
                }
                "hooks" => {
                    let list: Vec<Box<RawValue>> = map.next_value()?;
                    if list.len() > MAX_HOOKS {
                        return Err(de::Error::custom(format!(
                            "hooks: use at most {MAX_HOOKS} entries"
                        )));
                    }
                    hooks = Some(list);
                }
                _ => {
                    return Err(de::Error::custom(
                        "unknown field (expected schema, particles, beams, decals, statuses, tag_rules or hooks)",
                    ));
                }
            }
        }
        let schema = schema.ok_or_else(|| de::Error::missing_field("schema"))?;
        Ok(RawVfxManifest {
            schema,
            particles: particles.unwrap_or_default(),
            beams: beams.unwrap_or_default(),
            decals: decals.unwrap_or_default(),
            statuses: statuses.unwrap_or_default(),
            tag_rules: tag_rules.unwrap_or_default(),
            hooks: hooks.unwrap_or_default(),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParticleSprite {
    file: String,
    columns: u32,
    rows: u32,
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    fps: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    loop_frames: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    offset: Option<[i32; 2]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawParticleSpec {
    #[serde(default, deserialize_with = "present")]
    count: Option<u16>,
    lifetime_ms: [u32; 2],
    #[serde(default, deserialize_with = "present")]
    speed: Option<[f32; 2]>,
    #[serde(default, deserialize_with = "present")]
    spread_deg: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    gravity: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    drag: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    z_offset: Option<i32>,
    #[serde(default, deserialize_with = "present")]
    size: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    color_start: Option<[u8; 4]>,
    #[serde(default, deserialize_with = "present")]
    color_end: Option<[u8; 4]>,
    #[serde(default, deserialize_with = "present")]
    blend: Option<String>,
    #[serde(default, deserialize_with = "present")]
    trail_interval_ms: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    sprite: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBeamSpec {
    duration_ms: u32,
    #[serde(default, deserialize_with = "present")]
    width: Option<u8>,
    color: [u8; 4],
    #[serde(default, deserialize_with = "present")]
    core_color: Option<[u8; 4]>,
    #[serde(default, deserialize_with = "present")]
    blend: Option<String>,
    #[serde(default, deserialize_with = "present")]
    arc_segments: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    arc_jitter: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    fade: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDecalSpec {
    file: String,
    columns: u32,
    rows: u32,
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    offset: Option<[i32; 2]>,
    #[serde(default, deserialize_with = "present")]
    frame_select: Option<String>,
    #[serde(default, deserialize_with = "present")]
    fps: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    end_mode: Option<String>,
    lifetime_ms: u32,
    #[serde(default, deserialize_with = "present")]
    fade_ms: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    blend: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStatusTint {
    mode: String,
    color: [u8; 3],
    intensity: f32,
    #[serde(default, deserialize_with = "present")]
    pulse_min: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    pulse_hz: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStatusOverlay {
    file: String,
    columns: u32,
    rows: u32,
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    offset: Option<[i32; 2]>,
    #[serde(default, deserialize_with = "present")]
    fps: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStatusStyle {
    #[serde(default, deserialize_with = "present")]
    priority: Option<i32>,
    #[serde(default, deserialize_with = "present")]
    tint: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    translucency: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    overlay: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTagPredicate {
    #[serde(default, deserialize_with = "present")]
    unit_types: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    state: Option<String>,
    #[serde(default, deserialize_with = "present")]
    health_below_pct: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    speed_below_pct: Option<u16>,
    #[serde(default, deserialize_with = "present")]
    speed_above_pct: Option<u16>,
    #[serde(default, deserialize_with = "present")]
    firepower_above_pct: Option<u16>,
    #[serde(default, deserialize_with = "present")]
    armour_above_pct: Option<u16>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTagRule {
    tag: String,
    when: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawApplyStatus {
    tag: String,
    target: String,
    duration_ms: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVfxHook {
    on: String,
    #[serde(default, deserialize_with = "present")]
    target: Option<String>,
    #[serde(default, deserialize_with = "present")]
    particles: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    beams: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    decals: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    anchor: Option<String>,
    #[serde(default, deserialize_with = "present")]
    apply_status: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    health_below_pct: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    delay_ms: Option<u32>,
}

struct ParsedSheetRef {
    file: String,
    columns: u32,
    rows: u32,
    scale: u8,
    offset: [i32; 2],
}

struct ParsedParticle {
    id: String,
    count: u16,
    lifetime_ms: [u32; 2],
    speed: [f32; 2],
    spread_deg: f32,
    gravity: f32,
    drag: f32,
    z_offset: i32,
    size: u8,
    color_start: [u8; 4],
    color_end: [u8; 4],
    blend: BlendMode,
    trail_interval_ms: u32,
    sprite: Option<(ParsedSheetRef, f32, bool)>,
}

struct ParsedDecal {
    id: String,
    sheet: ParsedSheetRef,
    frame_select: DecalFrameSelect,
    fps: f32,
    end_mode: DecalEndMode,
    lifetime_ms: u32,
    fade_ms: u32,
    blend: BlendMode,
}

struct ParsedStatus {
    key: String,
    priority: i32,
    tint: Option<StatusTintSpec>,
    translucency: Option<u8>,
    overlay: Option<(ParsedSheetRef, f32)>,
}

struct ParsedVfxManifest {
    particles: Vec<ParsedParticle>,
    beams: Vec<BeamSpec>,
    decals: Vec<ParsedDecal>,
    statuses: Vec<ParsedStatus>,
    tag_rules: Vec<StatusTagRuleSpec>,
    hooks: Vec<VfxHookSpec>,
}

fn parse_blend(s: &str, ctx: &str) -> Result<BlendMode, String> {
    match s {
        "alpha" => Ok(BlendMode::Alpha),
        "additive" => Ok(BlendMode::Additive),
        _ => Err(format!("{ctx}: blend must be 'alpha' or 'additive'")),
    }
}

fn parse_sheet_meta(
    file: String,
    columns: u32,
    rows: u32,
    scale: Option<u8>,
    offset: Option<[i32; 2]>,
    ctx: &str,
) -> Result<ParsedSheetRef, String> {
    image_format_and_ext(&file).map_err(|why| format!("{ctx}: {why}"))?;
    if !(1..=16).contains(&columns) || !(1..=16).contains(&rows) || columns * rows > 64 {
        return Err(format!(
            "{ctx}: columns and rows must be 1-16 with at most 64 cells"
        ));
    }
    let scale = scale.unwrap_or(1);
    if !(1..=4).contains(&scale) {
        return Err(format!("{ctx}: scale must be 1-4"));
    }
    let offset = offset.unwrap_or([0, 0]);
    if offset.iter().any(|v| v.unsigned_abs() > 512) {
        return Err(format!("{ctx}: offset must be within -512..=512"));
    }
    Ok(ParsedSheetRef {
        file,
        columns,
        rows,
        scale,
        offset,
    })
}

/// Validated `(physical_size, logical_size)` cell dimensions for a VFX sprite sheet.
type SheetCellDimensions = ((u32, u32), (i32, i32));

fn validate_sheet_dimensions(
    image: &RgbaImage,
    meta: &ParsedSheetRef,
    ctx: &str,
) -> Result<SheetCellDimensions, String> {
    let (w, h) = image.dimensions();
    if !w.is_multiple_of(meta.columns) || !h.is_multiple_of(meta.rows) {
        return Err(format!("{ctx}: grid must divide image dimensions exactly"));
    }
    let (cw, ch) = (w / meta.columns, h / meta.rows);
    let s = u32::from(meta.scale);
    if !cw.is_multiple_of(s) || !ch.is_multiple_of(s) {
        return Err(format!("{ctx}: cell dimensions must be divisible by scale"));
    }
    let (lw, lh) = (cw / s, ch / s);
    if lw == 0 || lh == 0 || lw > 512 || lh > 512 {
        return Err(format!("{ctx}: logical cell size must be 1-512 pixels"));
    }
    if cw > MAX_VFX_IMAGE_SIDE || ch > MAX_VFX_IMAGE_SIDE {
        return Err(format!(
            "{ctx}: physical cell size exceeds {MAX_VFX_IMAGE_SIDE} pixels"
        ));
    }
    Ok(((cw, ch), (lw as i32, lh as i32)))
}

fn parse_manifest(bytes: &[u8]) -> Result<ParsedVfxManifest, String> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(format!("exceeds {MAX_MANIFEST_BYTES} bytes"));
    }
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let raw = de
        .deserialize_map(RawVfxManifestVisitor)
        .map_err(|e| format_json_error(&e))?;
    de.end().map_err(|e| format_json_error(&e))?;
    if raw.schema != 1 {
        return Err("expected schema 1".into());
    }
    if raw.particles.is_empty()
        && raw.beams.is_empty()
        && raw.decals.is_empty()
        && raw.statuses.is_empty()
        && raw.tag_rules.is_empty()
        && raw.hooks.is_empty()
    {
        return Err(
            "declare at least one entry in particles, beams, decals, statuses, tag_rules or hooks"
                .into(),
        );
    }

    let mut particle_names = BTreeSet::new();
    let mut particles = Vec::with_capacity(raw.particles.len());
    for (id, val) in raw.particles {
        let ctx = format!("particles.{id}");
        let spec: RawParticleSpec =
            parse_json_object(&val).map_err(|why| format!("{ctx}: {why}"))?;
        let count = spec.count.unwrap_or(8);
        if !(1..=64).contains(&count) {
            return Err(format!("{ctx}: count must be 1-64"));
        }
        let [lt_min, lt_max] = spec.lifetime_ms;
        if !(50..=10_000).contains(&lt_min) || !(50..=10_000).contains(&lt_max) || lt_min > lt_max {
            return Err(format!(
                "{ctx}: lifetime_ms must be [min, max] within 50..=10000"
            ));
        }
        let speed = spec.speed.unwrap_or([20.0, 60.0]);
        if !speed[0].is_finite()
            || !speed[1].is_finite()
            || !(0.0..=500.0).contains(&speed[0])
            || !(0.0..=500.0).contains(&speed[1])
            || speed[0] > speed[1]
        {
            return Err(format!(
                "{ctx}: speed must be [min, max] within 0.0..=500.0"
            ));
        }
        let spread_deg = spec.spread_deg.unwrap_or(360.0);
        if !spread_deg.is_finite() || !(0.0..=360.0).contains(&spread_deg) {
            return Err(format!("{ctx}: spread_deg must be 0.0..=360.0"));
        }
        let gravity = spec.gravity.unwrap_or(0.0);
        if !gravity.is_finite() || !(-500.0..=500.0).contains(&gravity) {
            return Err(format!("{ctx}: gravity must be -500.0..=500.0"));
        }
        let drag = spec.drag.unwrap_or(0.0);
        if !drag.is_finite() || !(0.0..=10.0).contains(&drag) {
            return Err(format!("{ctx}: drag must be 0.0..=10.0"));
        }
        let z_offset = spec.z_offset.unwrap_or(0);
        if !(-512..=512).contains(&z_offset) {
            return Err(format!("{ctx}: z_offset must be -512..=512"));
        }
        let size = spec.size.unwrap_or(2);
        if !(1..=6).contains(&size) {
            return Err(format!("{ctx}: size must be 1-6"));
        }
        let color_start = spec.color_start.unwrap_or([255, 255, 255, 255]);
        let color_end = spec.color_end.unwrap_or([255, 255, 255, 0]);
        let blend = match spec.blend.as_deref() {
            Some(b) => parse_blend(b, &ctx)?,
            None => BlendMode::Alpha,
        };
        let trail_interval_ms = spec.trail_interval_ms.unwrap_or(100);
        if !(32..=2000).contains(&trail_interval_ms) {
            return Err(format!("{ctx}: trail_interval_ms must be 32-2000"));
        }
        let sprite = match spec.sprite {
            Some(raw_sprite) => {
                let s_ctx = format!("{ctx}.sprite");
                let s: RawParticleSprite =
                    parse_json_object(&raw_sprite).map_err(|why| format!("{s_ctx}: {why}"))?;
                let meta = parse_sheet_meta(s.file, s.columns, s.rows, s.scale, s.offset, &s_ctx)?;
                let fps = s.fps.unwrap_or(15.0);
                if !fps.is_finite() || !(1.0..=60.0).contains(&fps) {
                    return Err(format!("{s_ctx}: fps must be 1.0..=60.0"));
                }
                let loop_frames = s.loop_frames.unwrap_or(false);
                Some((meta, fps, loop_frames))
            }
            None => None,
        };
        particle_names.insert(id.clone());
        particles.push(ParsedParticle {
            id,
            count,
            lifetime_ms: [lt_min, lt_max],
            speed,
            spread_deg,
            gravity,
            drag,
            z_offset,
            size,
            color_start,
            color_end,
            blend,
            trail_interval_ms,
            sprite,
        });
    }

    let mut beam_names = BTreeSet::new();
    let mut beams = Vec::with_capacity(raw.beams.len());
    for (id, val) in raw.beams {
        let ctx = format!("beams.{id}");
        let spec: RawBeamSpec = parse_json_object(&val).map_err(|why| format!("{ctx}: {why}"))?;
        if !(50..=3000).contains(&spec.duration_ms) {
            return Err(format!("{ctx}: duration_ms must be 50-3000"));
        }
        let width = spec.width.unwrap_or(2);
        if !(1..=5).contains(&width) {
            return Err(format!("{ctx}: width must be 1-5"));
        }
        if spec.color[3] == 0 {
            return Err(format!("{ctx}: color alpha must be > 0"));
        }
        let blend = match spec.blend.as_deref() {
            None | Some("additive") => BeamBlend::Additive,
            Some("alpha") => BeamBlend::Alpha,
            Some("opaque") => BeamBlend::Opaque,
            Some(_) => {
                return Err(format!(
                    "{ctx}: blend must be 'additive', 'alpha' or 'opaque'"
                ));
            }
        };
        let arc_segments = spec.arc_segments.unwrap_or(1);
        if !(1..=16).contains(&arc_segments) {
            return Err(format!("{ctx}: arc_segments must be 1-16"));
        }
        let arc_jitter = spec.arc_jitter.unwrap_or(0);
        if arc_jitter > 24 {
            return Err(format!("{ctx}: arc_jitter must be 0-24"));
        }
        if arc_segments == 1 && arc_jitter != 0 {
            return Err(format!(
                "{ctx}: arc_jitter must be 0 when arc_segments is 1"
            ));
        }
        let fade = spec.fade.unwrap_or(blend != BeamBlend::Opaque);
        if blend == BeamBlend::Opaque
            && (fade || spec.color[3] < 255 || spec.core_color.is_some_and(|c| c[3] < 255))
        {
            return Err(format!(
                "{ctx}: opaque beams require fade=false and alpha=255"
            ));
        }
        beam_names.insert(id.clone());
        beams.push(BeamSpec {
            id,
            duration_ms: spec.duration_ms,
            width,
            color: spec.color,
            core_color: spec.core_color,
            blend,
            arc_segments,
            arc_jitter,
            fade,
            provider: ProviderId::Package(0),
        });
    }

    let mut decal_names = BTreeSet::new();
    let mut decals = Vec::with_capacity(raw.decals.len());
    for (id, val) in raw.decals {
        let ctx = format!("decals.{id}");
        let spec: RawDecalSpec = parse_json_object(&val).map_err(|why| format!("{ctx}: {why}"))?;
        let sheet = parse_sheet_meta(
            spec.file,
            spec.columns,
            spec.rows,
            spec.scale,
            spec.offset,
            &ctx,
        )?;
        let frame_select = match spec.frame_select.as_deref() {
            None | Some("random") => DecalFrameSelect::Random,
            Some("sequence") => DecalFrameSelect::Sequence,
            Some(_) => {
                return Err(format!(
                    "{ctx}: frame_select must be 'random' or 'sequence'"
                ));
            }
        };
        let fps = spec.fps.unwrap_or(10.0);
        if !fps.is_finite() || !(1.0..=30.0).contains(&fps) {
            return Err(format!("{ctx}: fps must be 1.0..=30.0"));
        }
        let end_mode = match spec.end_mode.as_deref() {
            None | Some("hold") => DecalEndMode::Hold,
            Some("loop") => DecalEndMode::Loop,
            Some(_) => return Err(format!("{ctx}: end_mode must be 'hold' or 'loop'")),
        };
        if spec.lifetime_ms != 0 && !(250..=600_000).contains(&spec.lifetime_ms) {
            return Err(format!("{ctx}: lifetime_ms must be 0 or 250..=600000"));
        }
        let fade_ms = spec.fade_ms.unwrap_or(0);
        if spec.lifetime_ms == 0 {
            if fade_ms != 0 {
                return Err(format!("{ctx}: fade_ms must be 0 when lifetime_ms is 0"));
            }
        } else if fade_ms > spec.lifetime_ms {
            return Err(format!("{ctx}: fade_ms cannot exceed lifetime_ms"));
        }
        let blend = match spec.blend.as_deref() {
            Some(b) => parse_blend(b, &ctx)?,
            None => BlendMode::Alpha,
        };
        decal_names.insert(id.clone());
        decals.push(ParsedDecal {
            id,
            sheet,
            frame_select,
            fps,
            end_mode,
            lifetime_ms: spec.lifetime_ms,
            fade_ms,
            blend,
        });
    }

    let mut status_names = BTreeSet::new();
    let mut statuses = Vec::with_capacity(raw.statuses.len());
    for (key, val) in raw.statuses {
        let ctx = format!("statuses.{key}");
        let spec: RawStatusStyle =
            parse_json_object(&val).map_err(|why| format!("{ctx}: {why}"))?;
        let priority = spec.priority.unwrap_or(0);
        if !(-1000..=1000).contains(&priority) {
            return Err(format!("{ctx}: priority must be -1000..=1000"));
        }
        let tint = match spec.tint {
            Some(raw_tint) => {
                let t_ctx = format!("{ctx}.tint");
                let t: RawStatusTint =
                    parse_json_object(&raw_tint).map_err(|why| format!("{t_ctx}: {why}"))?;
                let mode = match t.mode.as_str() {
                    "mix" => VfxTintMode::Mix,
                    "additive" => VfxTintMode::Additive,
                    "multiply" => VfxTintMode::Multiply,
                    "desaturate" => VfxTintMode::Desaturate,
                    "rim" => VfxTintMode::Rim,
                    "scanline" => VfxTintMode::Scanline,
                    _ => {
                        return Err(format!(
                            "{t_ctx}: mode must be mix, additive, multiply, desaturate, rim or scanline"
                        ));
                    }
                };
                if !t.intensity.is_finite() || !(0.05..=1.0).contains(&t.intensity) {
                    return Err(format!("{t_ctx}: intensity must be 0.05..=1.0"));
                }
                if let Some(pmin) = t.pulse_min
                    && (!pmin.is_finite() || pmin < 0.0 || pmin > t.intensity)
                {
                    return Err(format!("{t_ctx}: pulse_min must be 0.0..=intensity"));
                }
                let pulse_hz = t.pulse_hz.unwrap_or(0.0);
                if !pulse_hz.is_finite() || !(0.0..=8.0).contains(&pulse_hz) {
                    return Err(format!("{t_ctx}: pulse_hz must be 0.0..=8.0"));
                }
                Some(StatusTintSpec {
                    mode,
                    color: t.color,
                    intensity: t.intensity,
                    pulse_min: t.pulse_min,
                    pulse_hz,
                })
            }
            None => None,
        };
        if let Some(tr) = spec.translucency
            && !(1..=3).contains(&tr)
        {
            return Err(format!("{ctx}: translucency must be 1-3"));
        }
        let overlay = match spec.overlay {
            Some(raw_ov) => {
                let o_ctx = format!("{ctx}.overlay");
                let o: RawStatusOverlay =
                    parse_json_object(&raw_ov).map_err(|why| format!("{o_ctx}: {why}"))?;
                let meta = parse_sheet_meta(o.file, o.columns, o.rows, o.scale, o.offset, &o_ctx)?;
                let fps = o.fps.unwrap_or(10.0);
                if !fps.is_finite() || !(1.0..=30.0).contains(&fps) {
                    return Err(format!("{o_ctx}: fps must be 1.0..=30.0"));
                }
                Some((meta, fps))
            }
            None => None,
        };
        if tint.is_none() && spec.translucency.is_none() && overlay.is_none() {
            return Err(format!(
                "{ctx}: declare at least one of tint, translucency or overlay"
            ));
        }
        status_names.insert(key.clone());
        statuses.push(ParsedStatus {
            key,
            priority,
            tint,
            translucency: spec.translucency,
            overlay,
        });
    }

    let mut tag_rules = Vec::with_capacity(raw.tag_rules.len());
    for (i, val) in raw.tag_rules.iter().enumerate() {
        let ctx = format!("tag_rules[{}]", i + 1);
        let spec: RawTagRule = parse_json_object(val).map_err(|why| format!("{ctx}: {why}"))?;
        if !valid_slug(&spec.tag) || !status_names.contains(&spec.tag) {
            return Err(format!(
                "{ctx}: tag '{}' must match a declared status in statuses",
                spec.tag
            ));
        }
        let pred: RawTagPredicate =
            parse_json_object(&spec.when).map_err(|why| format!("{ctx}.when: {why}"))?;
        let unit_types = match pred.unit_types {
            Some(list) => {
                if list.is_empty() || list.len() > MAX_UNIT_TYPES_PER_RULE {
                    return Err(format!(
                        "{ctx}.when: unit_types must list 1-{MAX_UNIT_TYPES_PER_RULE} IDs"
                    ));
                }
                let mut seen = BTreeSet::new();
                let mut out = Vec::with_capacity(list.len());
                for id in list {
                    if !valid_target_id(&id) {
                        return Err(format!("{ctx}.when: invalid unit_types entry"));
                    }
                    let upper = id.to_ascii_uppercase();
                    if !seen.insert(upper.clone()) {
                        return Err(format!("{ctx}.when: duplicate unit_types entry '{id}'"));
                    }
                    out.push(upper);
                }
                out
            }
            None => Vec::new(),
        };
        let state = match pred.state {
            Some(s) => Some(
                BuiltinSimState::parse(&s)
                    .ok_or_else(|| format!("{ctx}.when: unknown built-in sim state '{s}'"))?,
            ),
            None => None,
        };
        if let Some(pct) = pred.health_below_pct
            && !(1..=99).contains(&pct)
        {
            return Err(format!("{ctx}.when: health_below_pct must be 1-99"));
        }
        if let Some(pct) = pred.speed_below_pct
            && !(1..=199).contains(&pct)
        {
            return Err(format!("{ctx}.when: speed_below_pct must be 1-199"));
        }
        if let Some(pct) = pred.speed_above_pct
            && !(101..=500).contains(&pct)
        {
            return Err(format!("{ctx}.when: speed_above_pct must be 101-500"));
        }
        if let Some(pct) = pred.firepower_above_pct
            && !(101..=500).contains(&pct)
        {
            return Err(format!("{ctx}.when: firepower_above_pct must be 101-500"));
        }
        if let Some(pct) = pred.armour_above_pct
            && !(101..=500).contains(&pct)
        {
            return Err(format!("{ctx}.when: armour_above_pct must be 101-500"));
        }
        if unit_types.is_empty()
            && state.is_none()
            && pred.health_below_pct.is_none()
            && pred.speed_below_pct.is_none()
            && pred.speed_above_pct.is_none()
            && pred.firepower_above_pct.is_none()
            && pred.armour_above_pct.is_none()
        {
            return Err(format!(
                "{ctx}.when: declare at least one predicate condition"
            ));
        }
        tag_rules.push(StatusTagRuleSpec {
            tag: spec.tag,
            when: TagPredicate {
                unit_types,
                state,
                health_below_pct: pred.health_below_pct,
                speed_below_pct: pred.speed_below_pct,
                speed_above_pct: pred.speed_above_pct,
                firepower_above_pct: pred.firepower_above_pct,
                armour_above_pct: pred.armour_above_pct,
            },
        });
    }

    let mut hooks = Vec::with_capacity(raw.hooks.len());
    let mut seen_hooks: BTreeSet<(HookEvent, Option<String>)> = BTreeSet::new();
    for (i, val) in raw.hooks.iter().enumerate() {
        let ctx = format!("hooks[{}]", i + 1);
        let spec: RawVfxHook = parse_json_object(val).map_err(|why| format!("{ctx}: {why}"))?;
        let on = match spec.on.as_str() {
            "destroyed" => HookEvent::Destroyed,
            "anim" => HookEvent::Anim,
            "weapon" => HookEvent::Weapon,
            "warhead" => HookEvent::Warhead,
            "detonation" => HookEvent::Detonation,
            "move_trail" => HookEvent::MoveTrail,
            "damaged_trail" => HookEvent::DamagedTrail,
            _ => {
                return Err(format!(
                    "{ctx}: on must be destroyed, anim, weapon, warhead, detonation, move_trail or damaged_trail"
                ));
            }
        };

        // Per-event target validation.
        let target = match (on, spec.target) {
            (HookEvent::Anim | HookEvent::Weapon | HookEvent::Warhead, None) => {
                return Err(format!("{ctx}: '{}' hook requires target", spec.on));
            }
            (HookEvent::Detonation, Some(_)) => {
                return Err(format!("{ctx}: 'detonation' hook forbids target"));
            }
            (_, Some(t)) => {
                if !valid_target_id(&t) {
                    return Err(format!("{ctx}: invalid target id"));
                }
                Some(t.to_ascii_uppercase())
            }
            (_, None) => None,
        };

        if !seen_hooks.insert((on, target.clone())) {
            return Err(format!(
                "{ctx}: duplicate hook for ('{}', {:?})",
                spec.on, target
            ));
        }

        // Per-event forbidden field checks.
        if spec.beams.is_some() && on != HookEvent::Weapon {
            return Err(format!("{ctx}: beams is only allowed on 'weapon' hooks"));
        }
        if spec.anchor.is_some() && on != HookEvent::Weapon {
            return Err(format!("{ctx}: anchor is only allowed on 'weapon' hooks"));
        }
        if spec.apply_status.is_some() && !matches!(on, HookEvent::Weapon | HookEvent::Warhead) {
            return Err(format!(
                "{ctx}: apply_status is only allowed on 'weapon' and 'warhead' hooks"
            ));
        }
        if spec.decals.is_some() && matches!(on, HookEvent::MoveTrail | HookEvent::DamagedTrail) {
            return Err(format!("{ctx}: decals is forbidden on '{}' hooks", spec.on));
        }
        if spec.health_below_pct.is_some() && on != HookEvent::DamagedTrail {
            return Err(format!(
                "{ctx}: health_below_pct is only allowed on 'damaged_trail' hooks"
            ));
        }
        if spec.delay_ms.is_some() && on != HookEvent::Anim {
            return Err(format!("{ctx}: delay_ms is only allowed on 'anim' hooks"));
        }

        let particles_list = spec.particles.unwrap_or_default();
        let beams_list = spec.beams.unwrap_or_default();
        let decals_list = spec.decals.unwrap_or_default();

        if particles_list.len() > 4 {
            return Err(format!("{ctx}: list at most 4 particles"));
        }
        if beams_list.len() > 2 {
            return Err(format!("{ctx}: list at most 2 beams"));
        }
        if decals_list.len() > 2 {
            return Err(format!("{ctx}: list at most 2 decals"));
        }
        if matches!(on, HookEvent::MoveTrail | HookEvent::DamagedTrail) && particles_list.is_empty()
        {
            return Err(format!(
                "{ctx}: '{}' hook requires at least 1 particle emitter",
                spec.on
            ));
        }

        for p in &particles_list {
            if !particle_names.contains(p) {
                return Err(format!("{ctx}: unknown particle '{p}'"));
            }
        }
        for b in &beams_list {
            if !beam_names.contains(b) {
                return Err(format!("{ctx}: unknown beam '{b}'"));
            }
        }
        for d in &decals_list {
            if !decal_names.contains(d) {
                return Err(format!("{ctx}: unknown decal '{d}'"));
            }
        }

        let anchor = match spec.anchor.as_deref() {
            None | Some("muzzle") => HookAnchor::Muzzle,
            Some("target") => HookAnchor::Target,
            Some(_) => return Err(format!("{ctx}: anchor must be 'muzzle' or 'target'")),
        };

        let apply_status = match spec.apply_status {
            Some(raw_as) => {
                let a_ctx = format!("{ctx}.apply_status");
                let a: RawApplyStatus =
                    parse_json_object(&raw_as).map_err(|why| format!("{a_ctx}: {why}"))?;
                if !valid_slug(&a.tag) || !status_names.contains(&a.tag) {
                    return Err(format!(
                        "{a_ctx}: tag '{}' must match a declared status in statuses",
                        a.tag
                    ));
                }
                let target = match a.target.as_str() {
                    "victim" => StatusTarget::Victim,
                    "attacker" => StatusTarget::Attacker,
                    "self" => StatusTarget::SelfTarget,
                    _ => {
                        return Err(format!(
                            "{a_ctx}: target must be 'victim', 'attacker' or 'self'"
                        ));
                    }
                };
                if !(100..=60_000).contains(&a.duration_ms) {
                    return Err(format!("{a_ctx}: duration_ms must be 100..=60000"));
                }
                Some(ApplyStatusSpec {
                    tag: a.tag,
                    target,
                    duration_ms: a.duration_ms,
                })
            }
            None => None,
        };

        let health_below_pct = match (on, spec.health_below_pct) {
            (HookEvent::DamagedTrail, Some(pct)) => {
                if !(1..=99).contains(&pct) {
                    return Err(format!("{ctx}: health_below_pct must be 1-99"));
                }
                pct
            }
            (HookEvent::DamagedTrail, None) => 50,
            _ => 50,
        };

        let delay_ms = match (on, spec.delay_ms) {
            (HookEvent::Anim, Some(ms)) => {
                if ms > 10_000 {
                    return Err(format!("{ctx}: delay_ms must be 0..=10000"));
                }
                ms
            }
            _ => 0,
        };

        if particles_list.is_empty()
            && beams_list.is_empty()
            && decals_list.is_empty()
            && apply_status.is_none()
        {
            return Err(format!(
                "{ctx}: hook must declare at least one particle, beam, decal or apply_status"
            ));
        }

        hooks.push(VfxHookSpec {
            on,
            target,
            particles: particles_list,
            beams: beams_list,
            decals: decals_list,
            anchor,
            apply_status,
            health_below_pct,
            delay_ms,
            provider: ProviderId::Package(0),
        });
    }

    Ok(ParsedVfxManifest {
        particles,
        beams,
        decals,
        statuses,
        tag_rules,
        hooks,
    })
}

/// Return the deduplicated, declaration-ordered list of image file paths
/// referenced by a `vfx.json` manifest (shared by `pack.rs` and package import).
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn referenced_files(bytes: &[u8]) -> Result<Vec<String>, String> {
    Ok(referenced_files_with_limits(bytes)?
        .into_iter()
        .map(|(path, _)| path)
        .collect())
}

/// Return deduplicated `(path, max_bytes)` pairs for every image referenced by
/// a `vfx.json` manifest, keeping the tightest required byte ceiling if a file
/// is referenced at multiple scales.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn referenced_files_with_limits(bytes: &[u8]) -> Result<Vec<(String, usize)>, String> {
    let parsed = parse_manifest(bytes)?;
    let mut order: Vec<(String, String)> = Vec::new();
    let mut limits: BTreeMap<String, usize> = BTreeMap::new();
    let mut record = |file: &str, scale: u8| -> Result<(), String> {
        let key = archive::key(file)?;
        let max_bytes = image_max_bytes(scale);
        if let Some(existing) = limits.get_mut(&key) {
            *existing = (*existing).min(max_bytes);
        } else {
            limits.insert(key.clone(), max_bytes);
            order.push((key, file.to_owned()));
        }
        Ok(())
    };
    for p in &parsed.particles {
        if let Some((meta, _, _)) = &p.sprite {
            record(&meta.file, meta.scale)?;
        }
    }
    for d in &parsed.decals {
        record(&d.sheet.file, d.sheet.scale)?;
    }
    for st in &parsed.statuses {
        if let Some((meta, _)) = &st.overlay {
            record(&meta.file, meta.scale)?;
        }
    }
    Ok(order
        .into_iter()
        .map(|(key, path)| (path, limits[&key]))
        .collect())
}

/// Load and validate a `vfx.json` manifest and all referenced images from an
/// archive, charging unique decoded pixels against both per-package and
/// library-wide pixel budgets before full image allocation.
pub(in crate::game) async fn load_from_archive(
    manifest_bytes: &[u8],
    files: &mut archive::Files,
    prior_pixels: u64,
    pixel_limit: u64,
    work: &mut Work,
) -> Result<VfxLayer, String> {
    let parsed = parse_manifest(manifest_bytes)?;
    let mut decoded: BTreeMap<String, (usize, Arc<RgbaImage>)> = BTreeMap::new();
    let mut pkg_pixels = 0u64;
    let mut total_pixels = prior_pixels;

    #[allow(clippy::too_many_arguments)]
    async fn fetch_sheet(
        meta: ParsedSheetRef,
        ctx: &str,
        files: &mut archive::Files,
        decoded: &mut BTreeMap<String, (usize, Arc<RgbaImage>)>,
        pkg_pixels: &mut u64,
        total_pixels: &mut u64,
        pixel_limit: u64,
        work: &mut Work,
    ) -> Result<VfxSpriteSheet, String> {
        let (format, ext) = image_format_and_ext(&meta.file).map_err(|w| format!("{ctx}: {w}"))?;
        let key = archive::key(&meta.file).map_err(|w| format!("{ctx}: {w}"))?;
        let max_bytes = image_max_bytes(meta.scale);
        let image = if let Some((byte_len, existing)) = decoded.get(&key) {
            if *byte_len > max_bytes {
                return Err(format!("{ctx}: {} exceeds {max_bytes} bytes", meta.file));
            }
            existing.clone()
        } else {
            let data = files
                .take(&meta.file, ext)
                .map_err(|w| format!("{ctx}: {w}"))?;
            if data.len() > max_bytes {
                return Err(format!("{ctx}: {} exceeds {max_bytes} bytes", meta.file));
            }
            work.checkpoint(data.len()).await?;
            let remaining = MAX_VFX_PIXELS
                .saturating_sub(*pkg_pixels)
                .min(pixel_limit.saturating_sub(*total_pixels));
            if remaining == 0 {
                return Err(format!("{ctx}: VFX pixel budget exceeded"));
            }
            let cap = MAX_VFX_IMAGE_PIXELS.min(remaining);
            let img = crate::art::decode_mod_image(&data, format, cap, MAX_VFX_IMAGE_SIDE)
                .map_err(|w| format!("{ctx}: {w}"))?;
            let px = u64::from(img.width()) * u64::from(img.height());
            *pkg_pixels = pkg_pixels.saturating_add(px);
            *total_pixels = total_pixels.saturating_add(px);
            decoded.insert(key, (data.len(), img.clone()));
            img
        };
        let (physical_size, logical_size) = validate_sheet_dimensions(&image, &meta, ctx)?;
        Ok(VfxSpriteSheet {
            file: meta.file,
            image,
            sheet_id: 0,
            columns: meta.columns,
            rows: meta.rows,
            scale: meta.scale,
            physical_size,
            logical_size,
            offset: meta.offset,
        })
    }

    let mut particles = BTreeMap::new();
    for p in parsed.particles {
        let ctx = format!("particles.{}", p.id);
        let sprite = match p.sprite {
            Some((meta, fps, loop_frames)) => {
                let sheet = fetch_sheet(
                    meta,
                    &format!("{ctx}.sprite"),
                    files,
                    &mut decoded,
                    &mut pkg_pixels,
                    &mut total_pixels,
                    pixel_limit,
                    work,
                )
                .await?;
                Some(ParticleSpriteSpec {
                    sheet,
                    fps,
                    loop_frames,
                })
            }
            None => None,
        };
        particles.insert(
            p.id,
            ParticleEmitterSpec {
                count: p.count,
                lifetime_ms: p.lifetime_ms,
                speed: p.speed,
                spread_deg: p.spread_deg,
                gravity: p.gravity,
                drag: p.drag,
                z_offset: p.z_offset,
                size: p.size,
                color_start: p.color_start,
                color_end: p.color_end,
                blend: p.blend,
                trail_interval_ms: p.trail_interval_ms,
                sprite,
            },
        );
    }

    let mut beams = BTreeMap::new();
    for b in parsed.beams {
        beams.insert(b.id.clone(), b);
    }

    let mut decals = BTreeMap::new();
    for d in parsed.decals {
        let ctx = format!("decals.{}", d.id);
        let sheet = fetch_sheet(
            d.sheet,
            &ctx,
            files,
            &mut decoded,
            &mut pkg_pixels,
            &mut total_pixels,
            pixel_limit,
            work,
        )
        .await?;
        decals.insert(
            d.id.clone(),
            DecalSpec {
                id: d.id,
                sheet,
                frame_select: d.frame_select,
                fps: d.fps,
                end_mode: d.end_mode,
                lifetime_ms: d.lifetime_ms,
                fade_ms: d.fade_ms,
                blend: d.blend,
                provider: ProviderId::Package(0),
            },
        );
    }

    let mut statuses = BTreeMap::new();
    for st in parsed.statuses {
        let ctx = format!("statuses.{}", st.key);
        let overlay = match st.overlay {
            Some((meta, fps)) => {
                let sheet = fetch_sheet(
                    meta,
                    &format!("{ctx}.overlay"),
                    files,
                    &mut decoded,
                    &mut pkg_pixels,
                    &mut total_pixels,
                    pixel_limit,
                    work,
                )
                .await?;
                Some(StatusOverlaySpec { sheet, fps })
            }
            None => None,
        };
        statuses.insert(
            st.key,
            StatusStyleSpec {
                priority: st.priority,
                tint: st.tint,
                translucency: st.translucency,
                overlay,
            },
        );
    }

    Ok(VfxLayer {
        particles,
        beams,
        decals,
        statuses,
        tag_rules: parsed.tag_rules,
        hooks: parsed.hooks,
        unique_pixels: pkg_pixels,
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scale_one_vfx_and_legacy_grids_keep_distinct_pixel_limits() {
        for (columns, rows, width, height, legacy_ok, vfx_ok) in [
            (4, 4, 1024, 1024, true, true),
            (6, 4, 1536, 1024, false, true),
            (8, 8, 2048, 2048, false, true),
            (8, 8, 2056, 2048, false, false),
        ] {
            let image = Arc::new(RgbaImage::new(width, height));
            let grid = crate::art::EffectGrid::new("test.png".into(), columns, rows, [0; 2], 1);
            assert_eq!(grid.with_decoded(image.clone(), 0).is_ok(), legacy_ok);
            let sheet = VfxSpriteSheet {
                file: "test.png".into(),
                image,
                sheet_id: 7,
                columns,
                rows,
                scale: 1,
                physical_size: (width / columns, height / rows),
                logical_size: ((width / columns) as i32, (height / rows) as i32),
                offset: [0; 2],
            };
            assert_eq!(sheet.render_sheet().is_ok(), vfx_ok, "{width}x{height}");
        }
    }

    #[test]
    fn strict_vfx_manifest_validation_covers_events_duplicates_nulls_and_arrays() {
        // Positional arrays rejected at root and nested levels.
        assert!(parse_manifest(b"[1]").is_err());
        assert!(parse_manifest(br#"{"schema":1}"#).is_err());
        assert!(parse_manifest(br#"{"schema":2,"beams":{}}"#).is_err());

        // Raw and case-folded duplicate keys rejected before insertion.
        let dup_raw = br#"{"schema":1,"beams":{"a":{"duration_ms":100,"color":[255,0,0,255]},"a":{"duration_ms":200,"color":[0,255,0,255]}}}"#;
        assert!(parse_manifest(dup_raw).is_err());
        let dup_root =
            br#"{"schema":1,"beams":{"a":{"duration_ms":100,"color":[255,0,0,255]}},"BEAMS":{}}"#;
        assert!(parse_manifest(dup_root).is_err());

        // Explicit null rejected.
        let with_null = br#"{"schema":1,"beams":{"a":{"duration_ms":100,"color":[255,0,0,255],"core_color":null}}}"#;
        assert!(parse_manifest(with_null).is_err());

        // Opaque beam rejects fade=true or alpha < 255.
        for bad_beam in [
            json!({"duration_ms": 200, "color": [255, 255, 255, 255], "blend": "opaque", "fade": true}),
            json!({"duration_ms": 200, "color": [255, 255, 255, 200], "blend": "opaque", "fade": false}),
            json!({"duration_ms": 200, "color": [255, 255, 255, 255], "core_color": [255, 0, 0, 128], "blend": "opaque", "fade": false}),
            json!({"duration_ms": 200, "color": [255, 255, 255, 255], "arc_segments": 1, "arc_jitter": 4}),
        ] {
            let doc = json!({"schema": 1, "beams": {"b": bad_beam}}).to_string();
            assert!(parse_manifest(doc.as_bytes()).is_err(), "{doc}");
        }
        let ok_opaque = json!({
            "schema": 1,
            "beams": {"b": {"duration_ms": 200, "color": [255, 255, 255, 255], "blend": "opaque"}}
        })
        .to_string();
        let parsed = parse_manifest(ok_opaque.as_bytes()).unwrap();
        assert!(!parsed.beams[0].fade);

        // Decal lifetime/fade rules.
        for bad_decal in [
            json!({"file": "c.png", "columns": 1, "rows": 1, "lifetime_ms": 100}),
            json!({"file": "c.png", "columns": 1, "rows": 1, "lifetime_ms": 0, "fade_ms": 10}),
            json!({"file": "c.png", "columns": 1, "rows": 1, "lifetime_ms": 500, "fade_ms": 600}),
        ] {
            let doc = json!({"schema": 1, "decals": {"d": bad_decal}}).to_string();
            assert!(parse_manifest(doc.as_bytes()).is_err(), "{doc}");
        }

        // Hook event validation: damaged_trail accepts health_below_pct, move_trail rejects it;
        // anim accepts delay_ms and requires target; detonation forbids target; no-op rejected.
        let valid_full = json!({
            "schema": 1,
            "particles": {
                "smoke": {"lifetime_ms": [200, 600], "blend": "alpha"}
            },
            "beams": {
                "laser": {"duration_ms": 150, "color": [0, 255, 255, 255], "blend": "additive"}
            },
            "decals": {
                "crater": {"file": "vfx/crater.png", "columns": 2, "rows": 1, "lifetime_ms": 0}
            },
            "statuses": {
                "burning": {"priority": 10, "tint": {"mode": "additive", "color": [255, 120, 0], "intensity": 0.5}}
            },
            "tag_rules": [
                {"tag": "burning", "when": {"unit_types": ["HTNK"], "health_below_pct": 40}}
            ],
            "hooks": [
                {"on": "destroyed", "particles": ["smoke"], "decals": ["crater"]},
                {"on": "anim", "target": "EXPLODE", "particles": ["smoke"], "delay_ms": 250},
                {"on": "weapon", "target": "CANNON", "beams": ["laser"], "anchor": "target", "apply_status": {"tag": "burning", "target": "victim", "duration_ms": 2000}},
                {"on": "warhead", "target": "AP", "particles": ["smoke"], "apply_status": {"tag": "burning", "target": "victim", "duration_ms": 1500}},
                {"on": "detonation", "decals": ["crater"]},
                {"on": "move_trail", "particles": ["smoke"]},
                {"on": "damaged_trail", "particles": ["smoke"], "health_below_pct": 60}
            ]
        })
        .to_string();
        let parsed = parse_manifest(valid_full.as_bytes()).unwrap();
        assert_eq!(parsed.hooks.len(), 7);
        assert_eq!(
            referenced_files(valid_full.as_bytes()).unwrap(),
            vec!["vfx/crater.png".to_owned()]
        );

        // Reject health_below_pct on move_trail, delay_ms on weapon, target on detonation, no-op hook, duplicate hook.
        for bad_hook in [
            json!({"on": "move_trail", "particles": ["smoke"], "health_below_pct": 50}),
            json!({"on": "move_trail", "particles": []}),
            json!({"on": "weapon", "target": "CANNON", "beams": ["laser"], "delay_ms": 100}),
            json!({"on": "detonation", "target": "ANY", "particles": ["smoke"]}),
            json!({"on": "destroyed"}),
            json!({"on": "destroyed", "beams": ["laser"]}),
            json!({"on": "warhead", "target": "AP", "apply_status": {"tag": "missing", "target": "victim", "duration_ms": 1000}}),
        ] {
            let doc = json!({
                "schema": 1,
                "particles": {"smoke": {"lifetime_ms": [200, 600]}},
                "beams": {"laser": {"duration_ms": 150, "color": [0, 255, 255, 255]}},
                "hooks": [bad_hook]
            })
            .to_string();
            assert!(parse_manifest(doc.as_bytes()).is_err(), "{doc}");
        }
    }

    #[test]
    fn merge_compiles_compact_ids_and_overrides_last_wins() {
        let mk = |priority: i32, duration: u32| VfxLayer {
            particles: BTreeMap::new(),
            beams: BTreeMap::from([(
                "ray".into(),
                BeamSpec {
                    id: "ray".into(),
                    duration_ms: duration,
                    width: 2,
                    color: [255, 255, 255, 255],
                    core_color: None,
                    blend: BeamBlend::Additive,
                    arc_segments: 1,
                    arc_jitter: 0,
                    fade: true,
                    provider: ProviderId::Package(0),
                },
            )]),
            decals: BTreeMap::new(),
            statuses: BTreeMap::from([(
                "burning".into(),
                StatusStyleSpec {
                    priority,
                    tint: Some(StatusTintSpec {
                        mode: VfxTintMode::Mix,
                        color: [255, 0, 0],
                        intensity: 0.5,
                        pulse_min: None,
                        pulse_hz: 0.0,
                    }),
                    translucency: None,
                    overlay: None,
                },
            )]),
            tag_rules: vec![StatusTagRuleSpec {
                tag: "burning".into(),
                when: TagPredicate {
                    unit_types: vec!["HTNK".into()],
                    state: None,
                    health_below_pct: Some(50),
                    speed_below_pct: None,
                    speed_above_pct: None,
                    firepower_above_pct: None,
                    armour_above_pct: None,
                },
            }],
            hooks: vec![VfxHookSpec {
                on: HookEvent::Weapon,
                target: Some("LASER".into()),
                particles: Vec::new(),
                beams: vec!["ray".into()],
                decals: Vec::new(),
                anchor: HookAnchor::Muzzle,
                apply_status: Some(ApplyStatusSpec {
                    tag: "burning".into(),
                    target: StatusTarget::Victim,
                    duration_ms: 1000,
                }),
                health_below_pct: 50,
                delay_ms: 0,
                provider: ProviderId::Package(0),
            }],
            unique_pixels: 0,
        };
        let a = mk(10, 100);
        let b = mk(20, 300);
        let merged =
            ModVfx::merge(&[(ProviderId::Package(0), &a), (ProviderId::Package(1), &b)]).unwrap();
        assert_eq!(merged.beams.len(), 1);
        assert_eq!(merged.beams[0].duration_ms, 300);
        assert_eq!(merged.beams[0].provider, ProviderId::Package(1));
        assert_eq!(merged.statuses[0].priority, 20);
        assert_eq!(merged.tag_rules.len(), 2);
        assert_eq!(merged.tag_rules[0].status, StatusId(0));
        assert_eq!(merged.hooks.len(), 1);
        assert_eq!(merged.hooks[0].beams, vec![BeamId(0)]);
        assert_eq!(merged.hooks[0].provider, ProviderId::Package(1));
    }
}
