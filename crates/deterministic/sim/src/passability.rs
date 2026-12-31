//! Entering a cell by class, the passability category and the zone table
//! (S-0211 claims 10 to 12, 14).

use glasnost_map::terrain::land;
use glasnost_map::{CellXY, NO_OVERLAY};
use glasnost_num::F32;
use glasnost_rules::sim::{LocomotionClass, MovementZone};

use crate::rules::{Kind, SimRules, UnitRules};
use crate::world::{Layer, ObjectId, World};

/// Passability categories (S-0211 Terms).
pub mod category {
    /// Open.
    pub const OPEN: u8 = 0; // spec: S-0211 Terms (category 0 open)
    /// Crushable.
    pub const CRUSHABLE: u8 = 1; // spec: S-0211 Terms (category 1 crushable)
    /// Wall-like.
    pub const WALL_LIKE: u8 = 2; // spec: S-0211 Terms (category 2 wall-like)
    /// Beach.
    pub const BEACH: u8 = 3; // spec: S-0211 Terms (category 3 beach)
    /// Water.
    pub const WATER: u8 = 4; // spec: S-0211 Terms (category 4 water)
    /// Partial obstacle.
    pub const PARTIAL: u8 = 5; // spec: S-0211 Terms (category 5 partial obstacle)
    /// Blocked.
    pub const BLOCKED: u8 = 6; // spec: S-0211 Terms (category 6 blocked)
    /// Off-map.
    pub const OFF_MAP: u8 = 7; // spec: S-0211 Terms (category 7 off-map)
}

/// A zone-table answer (S-0211 claim 12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The zone may cross the category.
    Yes,
    /// It may not.
    No,
    /// The stronger no of the off-map column.
    Never,
}

/// The zone table of S-0211 claim 12.
pub fn zone_table(zone: MovementZone, cat: u8) -> Answer {
    use MovementZone as Z;
    if cat >= category::OFF_MAP {
        // spec: S-0211 claim 12 (column 7: never for every zone)
        return Answer::Never;
    }
    // spec: S-0211 claim 12 (the zone table, columns 0 open … 6 blocked)
    let row: [bool; 7] = match zone {
        Z::Normal => [true, false, false, false, false, false, false],
        Z::Crusher => [true, true, false, false, false, false, false],
        Z::Destroyer => [true, true, true, false, false, false, false],
        Z::AmphibiousDestroyer => [true, true, true, true, true, true, false],
        Z::AmphibiousCrusher => [true, true, false, true, true, false, false],
        Z::Amphibious => [true, false, false, true, true, false, false],
        Z::Subterranean => [true, true, true, false, false, false, true],
        Z::Infantry => [true, false, false, false, false, true, false],
        Z::InfantryDestroyer => [true, true, true, false, false, true, false],
        Z::Fly => [true, true, true, true, true, true, true],
        Z::Water => [false, false, false, false, true, false, false],
        Z::WaterBeach => [false, false, false, true, true, false, false],
        Z::CrusherAll => [true, true, true, false, false, false, false],
    };
    if row[usize::from(cat)] {
        Answer::Yes
    } else {
        Answer::No
    }
}

#[inline]
fn nonzero(m: F32) -> bool {
    // spec: S-0211 Formulas (zero tests are exact on the single-precision value)
    // nocite: IEEE 754 binary32 zero check (magnitude bits != 0; matches !m.to_f64().eq_num(F64::ZERO) for all bit patterns including ±0 and NaN)
    (m.0 & 0x7fff_ffff) != 0
}

/// The passability category of a cell (S-0211 claim 11), from its land type,
/// overlay and the deciding objects listed in its ground layer.
pub fn compute_category(w: &World, c: CellXY) -> u8 {
    let r = w.rules();
    let Some(cell) = w.cells.cell(c) else {
        return category::OFF_MAP;
    };
    // spec: S-0211 claim 11 (rule 1: outside the usable area)
    if !w.cells.usable(c) {
        return category::OFF_MAP;
    }
    let wheel = LocomotionClass::Wheel;
    // spec: S-0211 claim 11 (rule 2: the overlay's flags and land type)
    if cell.overlay != NO_OVERLAY
        && let Some(o) = r.overlays.get(usize::from(cell.overlay))
    {
        if o.crushable {
            return category::CRUSHABLE;
        }
        if o.wall {
            return category::WALL_LIKE;
        }
        let zero = if r.quirks.passability_wheel_column {
            !nonzero(r.multiplier(o.land, wheel))
        } else {
            // spec: S-0211 claim 11 (`quirks.passability_wheel_column` off: rule 2 also needs M = 0 for every ground class)
            GROUND_CLASSES
                .iter()
                .all(|&c| !nonzero(r.multiplier(o.land, c)))
        };
        if zero {
            return category::BLOCKED;
        }
        if o.rock {
            return category::BLOCKED;
        }
        if o.rubble {
            return category::OPEN;
        }
    }
    // spec: S-0211 claim 11 (rule 3: water, beach, M(ℓ, wheel) ≤ 0.01)
    if cell.land == land::WATER {
        return category::WATER;
    }
    if cell.land == land::BEACH {
        return category::BEACH;
    }
    let blocked_by_land = if r.quirks.passability_wheel_column {
        low(r.multiplier(cell.land, wheel))
    } else {
        // spec: S-0211 claim 11 (`quirks.passability_wheel_column` off: every ground class)
        GROUND_CLASSES
            .iter()
            .all(|&c| low(r.multiplier(cell.land, c)))
    };
    if blocked_by_land {
        return category::BLOCKED;
    }
    // spec: S-0211 claim 11 (rule 4: deciding objects; the first listed decides)
    for id in w.cells.list(c, crate::world::Layer::Ground) {
        if let Some(o) = w.obj(*id)
            && o.kind == Kind::Terrain
        {
            let t = &r.terrain[o.type_index as usize];
            let pattern = if w.theater_snow() {
                t.occupation.1
            } else {
                t.occupation.0
            };
            // spec: S-0211 claim 11 (pattern 7 gives 2, any other pattern 5)
            return if pattern == 7 {
                category::WALL_LIKE
            } else {
                category::PARTIAL
            };
        }
    }
    // spec: S-0211 claim 11 (rule 5)
    category::OPEN
}

// spec: S-0211 claim 2 (the seven classes that move on the ground)
const GROUND_CLASSES: [LocomotionClass; 7] = [
    LocomotionClass::Foot,
    LocomotionClass::Track,
    LocomotionClass::Wheel,
    LocomotionClass::Hover,
    LocomotionClass::Float,
    LocomotionClass::Amphibious,
    LocomotionClass::FloatBeach,
];

/// M ≤ the double nearest to 0.01 (S-0211 Formulas, rule 3 threshold).
fn low(m: F32) -> bool {
    // spec: S-0211 Formulas (category rule 3 threshold: the double nearest 0.01, compared exactly)
    m.to_f64().le(crate::consts::LOW_MULTIPLIER)
}

/// Whether an object of locomotion class `class` and movement zone `zone`
/// may enter cell `c` by its land and overlay (S-0211 claim 10). `deck`: it
/// will stand on the cell's bridge deck.
pub fn enterable_by_class(
    r: &SimRules,
    w: &World,
    c: CellXY,
    class: Option<LocomotionClass>,
    zone: MovementZone,
    deck: bool,
) -> bool {
    let Some(cell) = w.cells.cell(c) else {
        return false;
    };
    enterable_by_class_cell(r, cell, class, zone, deck)
}

/// Fast-path [`enterable_by_class`] with a pre-fetched `&Cell`.
#[inline]
pub(crate) fn enterable_by_class_cell(
    r: &SimRules,
    cell: &glasnost_map::Cell,
    class: Option<LocomotionClass>,
    zone: MovementZone,
    deck: bool,
) -> bool {
    // spec: S-0211 claim 3 (departure: a type with no class reads as if the key were absent; no class enters nothing)
    let Some(class) = class else {
        return false;
    };
    // spec: S-0211 claim 10 (in symbols: c = winged, or ¬W ∧ (D ∨ M(ℓ, c) ≠ 0), or W ∧ Z ∧ (D ∨ M(clear, c) ≠ 0))
    // spec: S-0211 claim 10 (i) (winged: always, a wall overlay included)
    if class == LocomotionClass::Winged {
        return true;
    }
    if cell.overlay != NO_OVERLAY
        && let Some(o) = r.overlays.get(usize::from(cell.overlay))
        && o.wall
    {
        use MovementZone as Z;
        // spec: S-0211 claim 10 (iii) (a wall cell: destroyer zones and crusher-all, crushers for crushable walls; on the deck or as clear)
        let may = matches!(
            zone,
            Z::Destroyer | Z::AmphibiousDestroyer | Z::InfantryDestroyer | Z::CrusherAll
        ) || (matches!(zone, Z::Crusher | Z::AmphibiousCrusher) && o.crushable);
        return may && (deck || nonzero(r.multiplier(land::CLEAR, class)));
    }
    // spec: S-0211 claim 10 (ii) (no wall: on the cell's bridge deck, or M(ℓ, c) ≠ 0)
    deck || nonzero(r.multiplier(cell.land, class))
}

/// A ship needs actual water as well as a nonzero class multiplier.
/// Test the layer it will occupy, including the channel below a bridge.
pub(crate) fn suitable_surface(w: &World, u: &UnitRules, c: CellXY, layer: Layer) -> bool {
    // design: C7-P7, S-0211 claims 10, 12 and 14.
    let deck = layer == Layer::Deck;
    if crate::naval::water_only(u)
        && (deck
            || !w.cells.cell(c).is_some_and(|cell| {
                cell.land == land::WATER
                    || (cell.land == land::BEACH && u.zone == MovementZone::WaterBeach)
            }))
    {
        return false;
    }
    enterable_by_class(w.rules(), w, c, u.class, u.zone, deck)
        && restricted_allows(w, c, u.restricted_to, deck)
}

/// Extra checks at game start and at a naval yard. A vehicle needs a
/// free cell including incoming reservations. For infantry the starting
/// search checks individual standing positions.
pub(crate) fn ground_placement_ok(w: &World, id: ObjectId, c: CellXY) -> bool {
    // design: C7-P7, S-0009 claim 46, S-0404 claim 13 and S-0209 claim 1.
    if w.rules().quirks.unchecked_unit_placement {
        return true;
    }
    let Some(o) = w.obj(id) else { return false };
    let Some(u) = w.rules().unit(o.kind, o.type_index) else {
        return false;
    };
    suitable_surface(w, u, c, Layer::Ground)
        && (o.kind == Kind::Infantry
            || (w.cells.list(c, Layer::Ground).is_empty()
                && w.cells.occ(c, Layer::Ground).is_some_and(|occ| occ.empty())))
}

/// The restricted-land rule of S-0211 claim 14.
pub fn restricted_allows(w: &World, c: CellXY, restricted: Option<u8>, on_deck: bool) -> bool {
    let Some(want) = restricted else {
        return true;
    };
    let Some(i) = w.cells.idx(c) else {
        return false;
    };
    restricted_allows_at(w, &w.cells.grid.cells()[i], i, Some(want), on_deck)
}

/// Fast-path [`restricted_allows`] with pre-resolved dense cell index and `&Cell`.
#[inline]
pub(crate) fn restricted_allows_at(
    w: &World,
    cell: &glasnost_map::Cell,
    c_idx: usize,
    restricted: Option<u8>,
    on_deck: bool,
) -> bool {
    let Some(want) = restricted else {
        return true;
    };
    // spec: S-0211 claim 14 (the restricted land type itself)
    if cell.land == want {
        return true;
    }
    if cell.land == land::TUNNEL {
        // spec: S-0211 claim 14 (tunnel cells; on 3×4/3×5 tiles only sub-tile 6, on 4×3/5×3 only sub-tile 2)
        let size = w.tile_size(cell.tile);
        return match size {
            Some((3, 4) | (3, 5)) => cell.sub_tile == 6, // spec: S-0211 claim 14 (3×4 and 3×5 tunnel tiles: sub-tile 6)
            Some((4, 3) | (5, 3)) => cell.sub_tile == 2, // spec: S-0211 claim 14 (4×3 and 5×3 tunnel tiles: sub-tile 2)
            _ => true,
        };
    }
    // spec: S-0211 claim 14 (overlay registration indices 237 and 238 under a deck; quirk off: any high-bridge cell)
    on_deck
        && ((w.rules().quirks.restricted_deck_overlay_indices
            && (cell.overlay == 237 || cell.overlay == 238))
            || (!w.rules().quirks.restricted_deck_overlay_indices && w.cells.deck[c_idx]))
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: S-0211 claim 12 (spot checks of the zone table)
    #[test]
    fn zone_table_rows() {
        use MovementZone as Z;
        assert_eq!(zone_table(Z::Normal, category::OPEN), Answer::Yes);
        assert_eq!(zone_table(Z::Normal, category::CRUSHABLE), Answer::No);
        assert_eq!(zone_table(Z::Crusher, category::CRUSHABLE), Answer::Yes);
        assert_eq!(zone_table(Z::Infantry, category::PARTIAL), Answer::Yes);
        assert_eq!(zone_table(Z::Water, category::OPEN), Answer::No);
        assert_eq!(zone_table(Z::WaterBeach, category::BEACH), Answer::Yes);
        assert_eq!(zone_table(Z::Subterranean, category::BLOCKED), Answer::Yes);
        assert_eq!(zone_table(Z::Fly, category::OFF_MAP), Answer::Never);
        assert_eq!(
            zone_table(Z::AmphibiousDestroyer, category::BLOCKED),
            Answer::No
        );
    }
}
