//! The map viewer (milestone M2): decode a map (S-0009), build its scene
//! (S-0101 to S-0105, S-0107, S-0108) and show it with scrolling, a
//! minimap, layer toggles and object info.

/// Fast non-cryptographic Fx-style hasher for presentation-layer caches
/// (never used in deterministic simulation crates; maps using it are never
/// iterated for ordering).
#[derive(Default)]
pub(crate) struct FastHasher(u64);

impl std::hash::Hasher for FastHasher {
    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let v = u64::from_ne_bytes(bytes[..8].try_into().unwrap());
            self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
            bytes = &bytes[8..];
        }
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ (i as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

pub(crate) type FastBuildHasher = std::hash::BuildHasherDefault<FastHasher>;
pub(crate) type FastHashMap<K, V> = std::collections::HashMap<K, V, FastBuildHasher>;
pub(crate) type FastHashSet<K> = std::collections::HashSet<K, FastBuildHasher>;

pub mod anims;
pub mod beams;
pub mod bolts;
pub mod build;
pub mod building_lights;
#[cfg(test)]
mod buildup_tests;
#[cfg(test)]
mod capture_tests;
pub mod combat;
pub mod cover;
pub mod credits;
pub mod find;
pub mod glow;
#[cfg(test)]
mod ground_order_tests;
pub mod harvesting;
#[cfg(test)]
mod jumpjet_tilt_tests;
pub mod layers;
pub mod live;
#[cfg(test)]
mod live_tests;
pub mod load;
pub(crate) mod mod_vfx_play;
pub(crate) mod model_anim;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod modern_tests;
#[cfg(test)]
mod named_palette_tests;
pub mod particles;
pub mod piece_pool;
#[cfg(test)]
mod piece_tests;
pub mod pip_scale;
pub mod png;
#[cfg(test)]
mod projectile_tests;
pub mod projectiles;
pub mod protection;
pub mod quirks;
pub mod radar;
#[cfg(test)]
mod radar_tests;
#[cfg(test)]
mod ring_tests;
pub mod rocking;
#[cfg(test)]
mod rocking_tests;
pub mod shadowing;
#[cfg(test)]
mod shot_anim_tests;
pub mod sidebar;
#[cfg(test)]
mod sinking_tests;
pub mod slot_play;
pub mod slots;
pub mod strike_line;
#[cfg(test)]
mod strike_line_tests;
#[cfg(test)]
mod tests;
pub(crate) mod tileset_apply;
#[cfg(test)]
mod transient_tests;
#[cfg(test)]
mod tree_depth_tests;
#[cfg(test)]
mod turret_index_tests;
pub mod unload;
mod vehicle_effects;
pub mod walk;
pub(crate) mod watch;
