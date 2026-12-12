//! Which cells are shadowed (S-0104 claim 19): the marks of intact high
//! bridges and of the tiles of shadow-casting tilesets. A mobile object in a
//! shadowed cell takes claim 13's penalty.

use glasnost_convert::theater::Catalogue;
use glasnost_map::{CellGrid, CellXY};
use std::collections::BTreeSet;

/// The terrain a mark reads in a cell: its tile number as stored and its
/// overlay index.
pub type CellTerrain = (i32, u8);

/// Each marking direction's two high-bridge overlays, tested together.
/// spec: S-0211 claim 15 and S-0104 claim 19 (north marks steps −1 to
/// 2, west marks −2 to 2).
const BRIDGES: [([u8; 2], (i32, i32), i32); 2] =
    [([24, 237], (0, -1), -1), ([25, 238], (-1, 0), -2)];

/// Table T read by displacement: for each (dx, dy), the tileset positions
/// that cast that mark. Look up the source cell just once for all of them.
// spec: S-0104 claim 19 (table T)
const TILE_MARKS: &[((i32, i32), &[i32])] = &[
    ((0, -1), &[20, 21]),
    ((-1, -2), &[20, 21]),
    ((-1, -3), &[22, 23, 24, 26, 27, 28, 29]),
    ((0, -3), &[22, 23, 24, 25, 26, 27, 28, 29, 32]),
    ((1, -3), &[26]),
    ((-2, -3), &[26, 27, 28, 29, 30, 31]),
    ((-3, -2), &[27]),
];

/// The position of the tile stored as `stored` in its tileset when that
/// tileset casts shadows (S-0104 claim 19, S-0010 claim 18), else `None`.
pub fn casting_position(catalogue: &Catalogue, stored: i32) -> Option<i32> {
    // spec: S-0009 claim 8 (the tile a cell shows: the marker and numbers beyond the tile count are the clear tile)
    let t = catalogue.art_tile(stored)?;
    let (set, ordinal) = catalogue.locate(t)?;
    // spec: S-0104 claim 19 and S-0010 Terms (the position: the tile number minus its tileset's first tile); S-0010 claim 18
    set.casts_shadows().then_some(ordinal - 1)
}

/// Whether cell `c` is shadowed (S-0104 claim 19), with `cell` the terrain
/// of a cell of the map (`None` outside it) and `position` the
/// shadow-casting position of a stored tile number ([`casting_position`]).
///
/// Each mark that could cover `c` is looked for from `c` back to the cell
/// it would come from; a mark whose cell is outside the map marks nothing.
pub fn cell_shadowed(
    c: CellXY,
    cell: impl Fn(CellXY) -> Option<CellTerrain>,
    mut position: impl FnMut(i32) -> Option<i32>,
) -> bool {
    // spec: S-0104 claim 19 (one mark suffices, only intact bridges mark)
    BRIDGES.iter().any(|&(overlays, d, first)| {
        (first..=2).any(|j| {
            let from = CellXY::new(c.x - j * d.0, c.y - j * d.1);
            cell(from).is_some_and(|(_, o)| overlays.contains(&o))
        })
    }) || TILE_MARKS.iter().any(|&((dx, dy), positions)| {
        let from = CellXY::new(c.x - dx, c.y - dy);
        cell(from)
            .and_then(|(tile, _)| position(tile))
            .is_some_and(|p| positions.contains(&p))
    })
}

/// The occupied cells under at least one mark. Read the current grid even
/// on a second redraw of the same tick (S-0104 claim 19): tiles as well as
/// bridges can change. Only the catalogue answer for a tile is reusable.
pub(super) fn shadowed_cells(
    grid: &CellGrid,
    catalogue: &Catalogue,
    occupied: impl Iterator<Item = CellXY>,
) -> BTreeSet<CellXY> {
    let mut cells: Vec<_> = occupied.collect();
    cells.sort_unstable();
    cells.dedup();
    let terrain = |c| grid.get(c).map(|cell| (cell.tile, cell.overlay));
    // design: perf (#554). Bound the scratch space independently of the
    // theater's tile count. Collisions just repeat a catalogue lookup.
    let mut positions = [None; 256];
    let mut position = |tile: i32| {
        let slot = tile as usize % positions.len();
        let entry = &mut positions[slot];
        if let Some((stored, p)) = *entry
            && stored == tile
        {
            return p;
        }
        let p = casting_position(catalogue, tile);
        *entry = Some((tile, p));
        p
    };
    cells
        .into_iter()
        .filter(|&c| cell_shadowed(c, terrain, &mut position))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_map::NO_OVERLAY;
    use std::collections::BTreeMap;

    /// A tile number of ours standing for a shadow-casting tile at position
    /// `p`; plain ground is tile 0, which casts none.
    const CASTING: i32 = 1000;

    fn position(t: i32) -> Option<i32> {
        (t >= CASTING).then_some(t - CASTING)
    }

    /// A 20 × 20 map of plain ground with `placed` terrain, and the cells
    /// it shadows.
    fn shadowed(placed: &[(CellXY, CellTerrain)]) -> BTreeSet<(i32, i32)> {
        let mut grid: BTreeMap<CellXY, CellTerrain> = (0..20)
            .flat_map(|x| (0..20).map(move |y| (CellXY::new(x, y), (0, NO_OVERLAY))))
            .collect();
        grid.extend(placed.iter().copied());
        let cell = |c: CellXY| grid.get(&c).copied();
        grid.keys()
            .filter(|&&c| cell_shadowed(c, cell, position))
            .map(|c| (c.x, c.y))
            .collect()
    }

    fn set(cells: &[(i32, i32)]) -> BTreeSet<(i32, i32)> {
        cells.iter().copied().collect()
    }

    /// spec: S-0104 claim 19 (Bridge marks: an overlay of marking direction map north, S-0211
    /// claim 15's indices 24 and 237, marks (x, y + 1), (x, y), (x, y − 1) and (x, y − 2); one of
    /// map west, 25 and 238, also (x + 2, y): (x + 2, y) … (x − 2, y))
    #[test]
    fn claim_19_bridge_marks() {
        let at = CellXY::new(8, 8);
        for overlay in [24, 237] {
            assert_eq!(
                shadowed(&[(at, (0, overlay))]),
                set(&[(8, 9), (8, 8), (8, 7), (8, 6)]),
                "{overlay}"
            );
        }
        for overlay in [25, 238] {
            assert_eq!(
                shadowed(&[(at, (0, overlay))]),
                set(&[(10, 8), (9, 8), (8, 8), (7, 8), (6, 8)]),
                "{overlay}"
            );
        }
        // A destroyed bridge (its overlay gone) and any other overlay, a low bridge's too, mark
        // nothing.
        for overlay in [NO_OVERLAY, 0, 23, 26, 236, 239] {
            assert!(shadowed(&[(at, (0, overlay))]).is_empty(), "{overlay}");
        }
        // Marks that would fall outside the map mark nothing; the rest still do.
        assert_eq!(
            shadowed(&[(CellXY::new(0, 1), (0, 24))]),
            set(&[(0, 2), (0, 1), (0, 0)])
        );
        assert_eq!(
            shadowed(&[(CellXY::new(18, 3), (0, 25))]),
            set(&[(19, 3), (18, 3), (17, 3), (16, 3)])
        );
    }

    /// spec: S-0104 claim 19 (Tile marks: a cell whose tile belongs to a shadow-casting tileset
    /// marks (x + dx, y + dy) for table T's displacements at the tile's position; positions it
    /// does not list, 40 and above included, mark nothing), checked at every position from 0 to 41
    #[test]
    fn claim_19_tile_marks_follow_table_t() {
        let table: BTreeMap<i32, &[(i32, i32)]> = [
            (20, &[(0, -1), (-1, -2)][..]),
            (21, &[(0, -1), (-1, -2)]),
            (22, &[(-1, -3), (0, -3)]),
            (23, &[(-1, -3), (0, -3)]),
            (24, &[(-1, -3), (0, -3)]),
            (25, &[(0, -3)]),
            (26, &[(0, -3), (1, -3), (-1, -3), (-2, -3)]),
            (27, &[(0, -3), (-1, -3), (-2, -3), (-3, -2)]),
            (28, &[(0, -3), (-1, -3), (-2, -3)]),
            (29, &[(0, -3), (-1, -3), (-2, -3)]),
            (30, &[(-2, -3)]),
            (31, &[(-2, -3)]),
            (32, &[(0, -3)]),
        ]
        .into();
        let (x, y) = (9, 10);
        for p in 0..=41 {
            let expected: BTreeSet<(i32, i32)> = table
                .get(&p)
                .copied()
                .unwrap_or(&[])
                .iter()
                .map(|&(dx, dy)| (x + dx, y + dy))
                .collect();
            assert_eq!(
                shadowed(&[(CellXY::new(x, y), (CASTING + p, NO_OVERLAY))]),
                expected,
                "position {p}"
            );
        }
        // A tileset that casts no shadow marks nothing, whatever the position.
        assert!(shadowed(&[(CellXY::new(x, y), (25, NO_OVERLAY))]).is_empty());
        // Marks outside the map mark nothing.
        assert!(shadowed(&[(CellXY::new(4, 1), (CASTING + 25, NO_OVERLAY))]).is_empty());
        // A tile covering several cells marks from each; marks add up.
        assert_eq!(
            shadowed(&[
                (CellXY::new(5, 10), (CASTING + 25, NO_OVERLAY)),
                (CellXY::new(6, 10), (CASTING + 25, NO_OVERLAY)),
                (CellXY::new(6, 9), (CASTING + 30, NO_OVERLAY)),
            ]),
            set(&[(5, 7), (6, 7), (4, 6)])
        );
    }

    /// spec: S-0104 claim 19 (a cell is shadowed while at least one mark covers it: a bridge
    /// destroyed over a cell a tile also marks leaves the tile's mark; our engine's rule in place
    /// of the original's single state)
    #[test]
    fn claim_19_one_mark_is_enough() {
        let tile = (CellXY::new(8, 11), (CASTING + 25, NO_OVERLAY));
        let bridge = (CellXY::new(8, 8), (0, 24));
        assert!(shadowed(&[tile, bridge]).contains(&(8, 8)));
        let destroyed = (CellXY::new(8, 8), (0, NO_OVERLAY));
        assert_eq!(shadowed(&[tile, destroyed]), set(&[(8, 8)]));
    }

    /// design: perf (#554). Even with no early hit, each of the seven
    /// tile displacements needs just one lookup (S-0104 claim 19).
    #[test]
    fn plain_ground_checks_each_tile_source_once() {
        let mut tiles = BTreeSet::new();
        let mut queries = 0;
        assert!(!cell_shadowed(
            CellXY::new(8, 8),
            |c| Some((20 * c.y + c.x, NO_OVERLAY)),
            |tile| {
                queries += 1;
                tiles.insert(tile);
                None
            }
        ));
        assert_eq!((tiles.len(), queries), (7, 7));
    }

    /// spec: S-0104 claim 19 and S-0010 claim 18. Tiles sharing a cache
    /// slot, repeated mobile cells, and a bridge that appears between draws.
    #[test]
    fn occupied_cells_keep_distinct_tile_marks() {
        use glasnost_ini::{Document, Quirks};
        let text = b"[TileSet0000]\nTilesInSet=256\n[TileSet0001]\nTilesInSet=40\nShadowCaster=yes\nShadowTiles=1\n";
        let doc = Document::parse(text, Quirks::default(), &mut Vec::new());
        let catalogue = Catalogue::read(&doc, glasnost_vfs::theater::Theater::Temperate);
        let mut grid = glasnost_sim::testkit::empty_map(32).cells;
        let a = CellXY::new(30, 30);
        let b = CellXY::new(35, 30);
        let occupied = [b, a, b, a];
        let marks = |g: &CellGrid| shadowed_cells(g, &catalogue, occupied.into_iter());
        let source = |c: CellXY| CellXY::new(c.x, c.y + 3);
        grid.get_mut(source(a)).unwrap().tile = 25;
        grid.get_mut(source(b)).unwrap().tile = 256 + 25;
        assert_eq!(marks(&grid), [b].into());
        grid.get_mut(a).unwrap().overlay = 237;
        assert_eq!(marks(&grid), [a, b].into());
        grid.get_mut(a).unwrap().overlay = NO_OVERLAY;
        grid.get_mut(source(a)).unwrap().tile = 256 + 25;
        grid.get_mut(source(b)).unwrap().tile = 25;
        assert_eq!(marks(&grid), [a].into());
    }

    /// spec: S-0104 claim 19 and S-0010 claim 18 (the position is the tile number minus its
    /// tileset's first tile, for a tileset with the shadow-caster flag and a shadow-tile count
    /// other than 0); S-0009 claim 8 (the marker shows the clear tile)
    #[test]
    fn claim_19_positions_come_from_shadow_casting_tilesets() {
        use glasnost_ini::{Document, Quirks};
        let text = "[General]\nClearTile=0\n[TileSet0000]\nTilesInSet=2\n\
                    [TileSet0001]\nTilesInSet=40\nShadowCaster=yes\nShadowTiles=4\n\
                    [TileSet0002]\nTilesInSet=30\nShadowCaster=yes\n";
        let doc = Document::parse(text.as_bytes(), Quirks::default(), &mut Vec::new());
        let c = Catalogue::read(&doc, glasnost_vfs::theater::Theater::Temperate);
        assert_eq!(casting_position(&c, 0), None, "a tileset that casts none");
        assert_eq!(casting_position(&c, 2), Some(0));
        assert_eq!(casting_position(&c, 2 + 25), Some(25));
        assert_eq!(casting_position(&c, 41), Some(39));
        assert_eq!(casting_position(&c, 42 + 25), None, "a count of 0");
        assert_eq!(
            casting_position(&c, glasnost_map::NO_TILE),
            None,
            "the clear tile"
        );
    }
}
