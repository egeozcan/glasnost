//! Package maps are layouts like those produced by glasnost-mapgen. A
//! general map may also contain rules, triggers and missions. Do not send
//! those through the layout slot, or decode a preview on trust.

use std::collections::BTreeSet;

use base64::{Engine, engine::general_purpose::STANDARD};
use glasnost_fmt::mappack::{ISO_TILE_LEN, PackCodec, iso_tiles, unpack_prefix_limited};
use glasnost_ini::{Document, Section, value};
use glasnost_map::{
    CellXY, Footprint,
    geometry::{CELL_NUMBER_BASE, decode_cell_number},
};
use glasnost_sim::objects::behaviour_by_name;
use glasnost_ui::setup::MapEntry;
use glasnost_vfs::theater::Theater;
use sha2::{Digest, Sha256};

use crate::game::install::{LocalMap, MapInfo, map_info_of, start_count_of};

type Result<T> = std::result::Result<T, &'static str>;

pub(super) const MAP_BUDGET: usize = 32 * 1024 * 1024;
pub(super) const MAX_MAP: usize = 4 * 1024 * 1024;
const MAX_ELEVATION: i8 = 14;
const MAX_TERRAIN: usize = 1024;
const MAX_STRUCTURES: usize = 256;
const MAX_UNITS: usize = 256;
const MAX_INFANTRY: usize = 256;
const MAX_OBJECT_ENTRY_LEN: usize = 127;

/// Checked layout metadata retained per packaged map so mission scenario
/// validation reuses footprint bounds, usable cells, start count, SHA-256,
/// and pre-placed object presence without re-expanding `IsoMapPack5` per
/// mission (`#631`).
#[derive(Clone, Debug)]
pub struct LayoutMeta {
    footprint: Footprint,
    side: usize,
    usable_bits: Vec<u8>,
    starts: u32,
    has_preplaced_objects: bool,
    sha256: [u8; 32],
}

impl LayoutMeta {
    /// Map footprint (`Size` and `LocalSize`).
    pub fn footprint(&self) -> Footprint {
        self.footprint
    }

    /// Number of consecutive start waypoints (`0..starts`).
    pub fn starts(&self) -> u32 {
        self.starts
    }

    /// Whether the map declared any `[Structures]`, `[Units]`, or `[Infantry]`
    /// section (disallowed for campaign mission maps).
    pub fn has_preplaced_objects(&self) -> bool {
        self.has_preplaced_objects
    }

    /// Full SHA-256 digest of the validated `.map` bytes.
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// Whether `cell` is inside the map's legal footprint.
    pub fn is_legal(&self, cell: CellXY) -> bool {
        self.footprint.is_legal(cell)
    }

    /// Whether `cell` is usable under the map's `[LocalSize]` and checked
    /// `IsoMapPack5` elevation levels.
    pub fn is_usable(&self, cell: CellXY) -> bool {
        if cell.x < 0 || cell.y < 0 {
            return false;
        }
        let (x, y) = (cell.x as usize, cell.y as usize);
        if x >= self.side || y >= self.side {
            return false;
        }
        let bit = y * self.side + x;
        (self.usable_bits[bit >> 3] & (1u8 << (bit & 7))) != 0
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Budget {
    text: usize,
    decoded: usize,
}

impl Budget {
    /// Record just this archive's cost, so a later resolution never
    /// double-counts maps already charged by the room importer.
    pub(super) fn since(self, prior: Self) -> Self {
        Self {
            text: self.text - prior.text,
            decoded: self.decoded - prior.decoded,
        }
    }

    pub(super) fn include(&mut self, other: Self) -> std::result::Result<(), String> {
        self.text += other.text;
        self.decoded += other.decoded;
        if self.text > MAP_BUDGET || self.decoded > MAP_BUDGET {
            return Err(
                "Use at most 32 MiB of map text and 32 MiB of decoded maps in total.".into(),
            );
        }
        Ok(())
    }

    pub(super) fn map(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
    ) -> std::result::Result<LocalMap, String> {
        let (map, _meta) = self.map_with_meta(name, bytes)?;
        Ok(map)
    }

    pub(super) fn map_with_meta(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
    ) -> std::result::Result<(LocalMap, LayoutMeta), String> {
        let (info, meta) = self.check_detailed(&bytes)?;
        let starts = meta.starts;
        Ok((
            LocalMap {
                hash: glasnost_net::start::content_hash(&bytes),
                bytes,
                info,
                entry: MapEntry {
                    label: format!("Mod {name}"),
                    starts,
                },
                biome: None,
            },
            meta,
        ))
    }

    pub(super) fn check(&mut self, bytes: &[u8]) -> std::result::Result<(MapInfo, u32), String> {
        let (info, meta) = self.check_detailed(bytes)?;
        Ok((info, meta.starts))
    }

    pub(super) fn check_detailed(
        &mut self,
        bytes: &[u8],
    ) -> std::result::Result<(MapInfo, LayoutMeta), String> {
        self.text += bytes.len();
        if bytes.len() > MAX_MAP || self.text > MAP_BUDGET {
            return Err("Use at most 4 MiB per map and 32 MiB of maps".into());
        }
        let doc = layout(bytes)?;
        let fp = footprint(&doc).map_err(|e| format!("[Map] {e}"))?;
        let homes = waypoints(&doc, &fp).map_err(|e| format!("[Waypoints] {e}"))?;
        let starts = homes.len() as u32;
        markers(&doc, starts).map_err(|e| format!("[Header] {e}"))?;
        let (side, usable_bits) = self
            .terrain(&doc, &fp, &homes)
            .map_err(|e| format!("IsoMapPack5: {e}"))?;
        // spec: S-0009 claims 12, 13 and 24. Require complete, paired
        // overlay streams and exactly three bytes per preview pixel.
        if doc.section(b"OverlayPack").is_some() || doc.section(b"OverlayDataPack").is_some() {
            // spec: S-0009 claim 11. Earlier formats ignore both blocks.
            if !matches!(numbers(doc.value(b"Basic", b"NewINIFormat")), Ok([version]) if version >= 2)
            {
                return Err("Overlays need NewINIFormat=2 or later in [Basic]".into());
            }
            for section in ["OverlayPack", "OverlayDataPack"] {
                self.unpack(&doc, section.as_bytes(), PackCodec::Lcw, 512 * 512)
                    .map_err(|e| format!("{section}: {e}"))?;
            }
        }
        if doc.section(b"Preview").is_some() || doc.section(b"PreviewPack").is_some() {
            let [x, y, w, h] = numbers(doc.value(b"Preview", b"Size"))
                .map_err(|e| format!("[Preview] Size: {e}"))?;
            if (x, y) != (0, 0)
                || !(1..=1024).contains(&w)
                || !(1..=1024).contains(&h)
                || w * h > 512 * 1024
            {
                return Err("Invalid preview size or over 512k pixels".into());
            }
            self.unpack(&doc, b"PreviewPack", PackCodec::Lzo, (w * h * 3) as usize)
                .map_err(|e| format!("PreviewPack: {e}"))?;
        }
        let has_preplaced_objects = [b"Structures".as_slice(), b"Units", b"Infantry"]
            .into_iter()
            .any(|s| doc.section(s).is_some());
        let has_objects = has_preplaced_objects || doc.section(b"Terrain").is_some();
        if has_objects
            && !matches!(numbers(doc.value(b"Basic", b"NewINIFormat")), Ok([version]) if version >= 4)
        {
            return Err("Object sections need NewINIFormat=4 or later in [Basic]".into());
        }
        terrain_objects(&doc, &fp).map_err(|e| format!("[Terrain] {e}"))?;
        structures(&doc, &fp).map_err(|e| format!("[Structures] {e}"))?;
        units(&doc, &fp).map_err(|e| format!("[Units] {e}"))?;
        infantry(&doc, &fp).map_err(|e| format!("[Infantry] {e}"))?;
        let sha256: [u8; 32] = Sha256::digest(bytes).into();
        let meta = LayoutMeta {
            footprint: fp,
            side,
            usable_bits,
            starts,
            has_preplaced_objects,
            sha256,
        };
        Ok((map_info_of(&doc), meta))
    }

    fn unpack(
        &mut self,
        doc: &Document,
        name: &[u8],
        codec: PackCodec,
        size: usize,
    ) -> Result<Vec<u8>> {
        let section = doc
            .section(name)
            .ok_or("Missing terrain, overlay or preview block")?;
        // spec: S-0012 claims 1 and 2. Require canonical padded base64
        // and preserve the importer's enumeration order without truncation.
        let mut text = Vec::new();
        for (i, entry) in section.entries().iter().enumerate() {
            if entry.key != (i + 1).to_string().as_bytes() || entry.value.len() > 127 {
                return Err("Use numbered map blocks with up to 127 characters per value");
            }
            text.extend_from_slice(&entry.value);
        }
        let packed = STANDARD
            .decode(&text)
            .map_err(|_| "Invalid map block base64")?;
        let limit = size.min(MAP_BUDGET - self.decoded);
        let (data, error) = unpack_prefix_limited(&packed, codec, limit);
        if error.is_some()
            || (data.len() != size
                && !(name == b"IsoMapPack5" && data.len() + ISO_TILE_LEN == size))
        {
            return Err("Damaged map block, wrong size or over 32 MiB decoded");
        }
        self.decoded += data.len();
        Ok(data)
    }

    fn terrain(
        &mut self,
        doc: &Document,
        fp: &Footprint,
        homes: &BTreeSet<CellXY>,
    ) -> Result<(usize, Vec<u8>)> {
        // spec: S-0009 claims 1, 2 and 7. Exactly one record per legal
        // cell, optionally followed by the writer's zero end record.
        let count = fp.legal_count() as usize;
        let bytes = self.unpack(
            doc,
            b"IsoMapPack5",
            PackCodec::Lzo,
            (count + 1) * ISO_TILE_LEN,
        )?;
        if bytes[count * ISO_TILE_LEN..].iter().any(|b| *b != 0) {
            return Err("Invalid terrain end record");
        }
        let side = usize::from(fp.coordinate_side());
        let mut usable_bits = vec![0u8; (side * side).div_ceil(8)];
        let mut seen = BTreeSet::new();
        for tile in iso_tiles(&bytes[..count * ISO_TILE_LEN]).map_err(|_| "Bad terrain")? {
            let cell = CellXY::new(tile.x.into(), tile.y.into());
            if !fp.is_legal(cell) || !seen.insert(cell) {
                return Err("Terrain needs one record per legal cell");
            }
            let level = tile.level as i8;
            if !(0..=MAX_ELEVATION).contains(&level) {
                return Err("Use terrain height levels from 0 to 14");
            }
            let usable = fp.is_usable_with(cell, i32::from(level));
            // spec: S-0009 claims 4 and 7. A legal start can project above
            // the playable area at the signed level stored in its record.
            if homes.contains(&cell) && !usable {
                return Err("Check terrain height at the start positions");
            }
            if usable && (cell.x as usize) < side && (cell.y as usize) < side {
                let bit = (cell.y as usize) * side + (cell.x as usize);
                usable_bits[bit >> 3] |= 1u8 << (bit & 7);
            }
        }
        Ok((side, usable_bits))
    }
}

fn layout(bytes: &[u8]) -> Result<Document> {
    // spec: S-0001, S-0002. Reject ignored or truncated lines and name
    // collisions. A final LF also gives layer and document reads the same EOF.
    if !bytes.ends_with(b"\n") {
        return Err("End the map with a newline");
    }
    let mut lines = 0;
    for (i, line) in bytes.split_inclusive(|&b| b == b'\n').enumerate() {
        let line = &line[..line.len() - 1];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if i >= 65_536
            || line.len() > 511
            || line.iter().any(|b| !(32..=126).contains(b) || *b == b';')
        {
            return Err("Use at most 65536 short printable map lines without comments");
        }
        let line = line.trim_ascii();
        if line.starts_with(b"[") && line.iter().position(|&b| b == b']') != Some(line.len() - 1) {
            return Err("Malformed map section");
        }
        lines += usize::from(!line.is_empty());
    }
    let mut warnings = Vec::new();
    let doc = Document::parse(bytes, Default::default(), &mut warnings);
    let read: usize = doc.sections().iter().map(|s| 1 + s.entries().len()).sum();
    if read != lines || !warnings.is_empty() {
        return Err("Duplicate, ambiguous or unreadable map line");
    }
    for section in doc.sections() {
        for entry in section.entries() {
            let key = entry.key.as_slice();
            let allowed = match section.name() {
                b"Map" => matches!(key, b"Size" | b"LocalSize" | b"Theater"),
                b"Preview" => key == b"Size",
                b"Basic" => matches!(
                    key,
                    b"Name"
                        | b"NewINIFormat"
                        | b"MinPlayers"
                        | b"MaxPlayers"
                        | b"GameMode"
                        | b"MultiplayerOnly"
                        | b"TiberiumGrowthEnabled"
                ),
                b"Waypoints" => matches!(key, [b'0'..=b'7']),
                b"Header" => {
                    matches!(
                        key,
                        b"NumberStartingPoints" | b"StartX" | b"StartY" | b"Width" | b"Height"
                    ) || matches!(key.strip_prefix(b"Waypoint"), Some([b'1'..=b'8']))
                }
                // Fully checked by unpack and object section validators.
                b"IsoMapPack5" | b"PreviewPack" | b"OverlayPack" | b"OverlayDataPack"
                | b"Terrain" | b"Structures" | b"Units" | b"Infantry" => true,
                _ => false,
            };
            if !allowed {
                return Err("Use skirmish layout sections and keys only");
            }
        }
    }
    Ok(doc)
}

fn numbers<const N: usize>(stored: Option<&[u8]>) -> Result<[i32; N]> {
    // spec: S-0003 claims 9 and 10. Use the importer's actual tuple
    // reader, refusing truncation, fallback components and partial numbers.
    let stored = stored.ok_or("Missing map coordinate")?;
    if stored.len() > value::TUPLE_TEXT_LIMIT {
        return Err("Use at most 63 bytes per coordinate list");
    }
    let bad = "Use decimal coordinates without spaces before commas";
    let mut parts = stored.split(|&b| b == b',');
    let mut out = [0; N];
    for (n, parsed) in out.iter_mut().zip(value::int_tuple::<N>(stored)) {
        let part = parts.next().ok_or(bad)?.trim_ascii();
        if part.is_empty() || part.len() > 6 || !part.iter().all(u8::is_ascii_digit) {
            return Err(bad);
        }
        *n = parsed.ok_or(bad)?;
    }
    if parts.next().is_some() {
        return Err(bad);
    }
    Ok(out)
}

fn footprint(doc: &Document) -> Result<Footprint> {
    let [x, y, w, h] = numbers(doc.value(b"Map", b"Size"))?;
    let local @ [left, top, width, height] = numbers(doc.value(b"Map", b"LocalSize"))?;
    if (x, y) != (0, 0)
        || !(2..=160).contains(&w)
        || !(2..=160).contains(&h)
        || width < 2
        || height < 2
        || left + width > w
        || top + height > h
    {
        return Err("Check Size and LocalSize (maximum 160 by 160)");
    }
    if doc
        .value(b"Map", b"Theater")
        .and_then(Theater::from_identifier)
        .is_none()
    {
        return Err("Missing or unknown map theater");
    }
    Ok(Footprint::new(w, h, local))
}

fn waypoints(doc: &Document, fp: &Footprint) -> Result<BTreeSet<CellXY>> {
    // spec: S-0009 claims 4, 15 and 23. Picker count and in-game starts
    // must agree. Require the exact contiguous keys the game will look up.
    let starts = start_count_of(doc);
    if !(2..=8).contains(&starts)
        || doc
            .section(b"Waypoints")
            .is_none_or(|s| s.entries().len() != starts as usize)
    {
        return Err("Use 2-8 starts numbered from 0");
    }
    let mut seen = BTreeSet::new();
    for i in 0..starts {
        let [n] = numbers(doc.value(b"Waypoints", i.to_string().as_bytes()))?;
        let (x, y) = decode_cell_number(n, CELL_NUMBER_BASE);
        let cell = CellXY::new(x, y);
        // Usability depends on the cell's elevation in [IsoMapPack5]
        // (checked in `terrain`); require legality and distinctness here.
        if !fp.is_legal(cell) || !seen.insert(cell) {
            return Err("Use distinct starts inside the playable area");
        }
    }
    Ok(seen)
}

fn markers(doc: &Document, starts: u32) -> Result<()> {
    // spec: S-0009 claim 25. Check all of the optional header as a unit.
    let Some(header) = doc.section(b"Header") else {
        return Ok(());
    };
    let read = |s: &Section, key: &[u8]| numbers::<1>(s.value(key)).map(|[v]| v);
    let (x, y) = (read(header, b"StartX")?, read(header, b"StartY")?);
    let (w, h) = (read(header, b"Width")?, read(header, b"Height")?);
    if header.entries().len() != starts as usize + 5
        || read(header, b"NumberStartingPoints")? != starts as i32
        || w == 0
        || h == 0
        || x + w > 1024
        || y + h > 1024
    {
        return Err("Check header start count and extent");
    }
    let mut seen = BTreeSet::new();
    for i in 1..=starts {
        let [px, py] = numbers(header.value(format!("Waypoint{i}").as_bytes()))?;
        if !(x..=x + w).contains(&px) || !(y..=y + h).contains(&py) {
            return Err("Start marker outside header extent");
        }
        if !seen.insert((px, py)) {
            return Err("Use distinct start markers in [Header]");
        }
    }
    Ok(())
}

fn plain_int(raw: &[u8], min: i32, max: i32) -> Result<i32> {
    if raw.is_empty() || raw.len() > 11 {
        return Err("Invalid integer field");
    }
    let (neg, digits) = match raw.strip_prefix(b"-") {
        Some(rest) if min < 0 => (true, rest),
        Some(_) => return Err("Integer out of range"),
        None => (false, raw),
    };
    if digits.is_empty()
        || !digits.iter().all(u8::is_ascii_digit)
        || (digits.len() > 1 && digits[0] == b'0')
        || (neg && digits == b"0")
    {
        return Err("Use plain decimal integers");
    }
    let text = std::str::from_utf8(raw).map_err(|_| "Invalid integer field")?;
    let val = text.parse::<i32>().map_err(|_| "Integer out of range")?;
    if !(min..=max).contains(&val) {
        return Err("Integer out of range");
    }
    Ok(val)
}

fn plain_bool(raw: &[u8]) -> Result<()> {
    match raw {
        b"0" | b"1" => Ok(()),
        _ => Err("Use 0 or 1 for boolean flags"),
    }
}

fn is_ascii_id(raw: &[u8]) -> bool {
    (1..=32).contains(&raw.len())
        && raw
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn is_type_id(raw: &[u8]) -> bool {
    is_ascii_id(raw) && !raw.eq_ignore_ascii_case(b"none")
}

/// Tags on pre-placed objects must never reference triggers or scripts.
/// Because `split_entry` collapses empty fields under
/// `quirks.object_empty_fields_collapse`, an empty tag is accepted only as the
/// final field; otherwise it must be literally `"None"`.
fn check_tag(raw: &[u8], is_last: bool) -> Result<()> {
    if raw.eq_ignore_ascii_case(b"none") || (is_last && raw.is_empty()) {
        Ok(())
    } else {
        Err("Object tags are not allowed in skirmish layouts")
    }
}

fn check_legal_cell(fp: &Footprint, x: &[u8], y: &[u8]) -> Result<CellXY> {
    let cell = CellXY::new(plain_int(x, 0, 511)?, plain_int(y, 0, 511)?);
    if !fp.is_legal(cell) {
        return Err("Object cell outside the map footprint");
    }
    Ok(cell)
}

fn terrain_objects(doc: &Document, fp: &Footprint) -> Result<()> {
    let Some(section) = doc.section(b"Terrain") else {
        return Ok(());
    };
    if section.entries().len() > MAX_TERRAIN {
        return Err("Use at most 1024 terrain objects");
    }
    let mut seen = BTreeSet::new();
    for entry in section.entries() {
        let n = plain_int(&entry.key, 0, 511_999)?;
        let (x, y) = decode_cell_number(n, CELL_NUMBER_BASE);
        let cell = CellXY::new(x, y);
        if !fp.is_legal(cell) || !seen.insert(cell) {
            return Err("Terrain object cell outside the map footprint");
        }
        if !is_type_id(&entry.value) {
            return Err("Invalid terrain object type");
        }
    }
    Ok(())
}

fn structures(doc: &Document, fp: &Footprint) -> Result<()> {
    let Some(section) = doc.section(b"Structures") else {
        return Ok(());
    };
    if section.entries().len() > MAX_STRUCTURES {
        return Err("Use at most 256 structures");
    }
    for entry in section.entries() {
        plain_int(&entry.key, 0, 65_535)?;
        if entry.value.len() > MAX_OBJECT_ENTRY_LEN {
            return Err("Object entry exceeds 127 characters");
        }
        let f: Vec<&[u8]> = entry.value.split(|&b| b == b',').collect();
        if !(6..=17).contains(&f.len()) {
            return Err("Use 6 to 17 fields per structure");
        }
        if !is_ascii_id(f[0]) || !is_type_id(f[1]) {
            return Err("Invalid structure owner or type");
        }
        plain_int(f[2], 1, 256)?;
        check_legal_cell(fp, f[3], f[4])?;
        plain_int(f[5], 0, 255)?;
        if let Some(&tag) = f.get(6) {
            check_tag(tag, f.len() == 7)?;
        }
        if let Some(&v) = f.get(7) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(8) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(9) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(10) {
            plain_int(v, 0, 3)?;
        }
        if let Some(&v) = f.get(11) {
            plain_int(v, 0, 255)?;
        }
        for idx in 12..=14 {
            if let Some(&u) = f.get(idx)
                && !u.eq_ignore_ascii_case(b"none")
                && !is_type_id(u)
            {
                return Err("Invalid structure upgrade type");
            }
        }
        if let Some(&v) = f.get(15) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(16) {
            plain_bool(v)?;
        }
    }
    Ok(())
}

fn units(doc: &Document, fp: &Footprint) -> Result<()> {
    let Some(section) = doc.section(b"Units") else {
        return Ok(());
    };
    if section.entries().len() > MAX_UNITS {
        return Err("Use at most 256 units");
    }
    for entry in section.entries() {
        plain_int(&entry.key, 0, 65_535)?;
        if entry.value.len() > MAX_OBJECT_ENTRY_LEN {
            return Err("Object entry exceeds 127 characters");
        }
        let f: Vec<&[u8]> = entry.value.split(|&b| b == b',').collect();
        if !(7..=14).contains(&f.len()) {
            return Err("Use 7 to 14 fields per unit");
        }
        if !is_ascii_id(f[0]) || !is_type_id(f[1]) {
            return Err("Invalid unit owner or type");
        }
        plain_int(f[2], 1, 256)?;
        check_legal_cell(fp, f[3], f[4])?;
        plain_int(f[5], 0, 255)?;
        if behaviour_by_name(f[6]).is_none() {
            return Err("Invalid unit behaviour");
        }
        if let Some(&tag) = f.get(7) {
            check_tag(tag, f.len() == 8)?;
        }
        if let Some(&v) = f.get(8) {
            plain_int(v, 0, 256)?;
        }
        if let Some(&v) = f.get(9) {
            plain_int(v, -1, 255)?;
        }
        if let Some(&v) = f.get(10) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(11) {
            plain_int(v, -1, 255)?;
        }
        if let Some(&v) = f.get(12) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(13) {
            plain_bool(v)?;
        }
    }
    Ok(())
}

fn infantry(doc: &Document, fp: &Footprint) -> Result<()> {
    let Some(section) = doc.section(b"Infantry") else {
        return Ok(());
    };
    if section.entries().len() > MAX_INFANTRY {
        return Err("Use at most 256 infantry");
    }
    for entry in section.entries() {
        plain_int(&entry.key, 0, 65_535)?;
        if entry.value.len() > MAX_OBJECT_ENTRY_LEN {
            return Err("Object entry exceeds 127 characters");
        }
        let f: Vec<&[u8]> = entry.value.split(|&b| b == b',').collect();
        if !(8..=14).contains(&f.len()) {
            return Err("Use 8 to 14 fields per infantry");
        }
        if !is_ascii_id(f[0]) || !is_type_id(f[1]) {
            return Err("Invalid infantry owner or type");
        }
        plain_int(f[2], 1, 256)?;
        check_legal_cell(fp, f[3], f[4])?;
        plain_int(f[5], 0, 4)?;
        if behaviour_by_name(f[6]).is_none() {
            return Err("Invalid infantry behaviour");
        }
        plain_int(f[7], 0, 255)?;
        if let Some(&tag) = f.get(8) {
            check_tag(tag, f.len() == 9)?;
        }
        if let Some(&v) = f.get(9) {
            plain_int(v, 0, 256)?;
        }
        if let Some(&v) = f.get(10) {
            plain_int(v, -1, 255)?;
        }
        if let Some(&v) = f.get(11) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(12) {
            plain_bool(v)?;
        }
        if let Some(&v) = f.get(13) {
            plain_bool(v)?;
        }
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn map_text_and_inner_streams_have_separate_package_limits() {
    let m = super::tests::tiny();
    let bytes = m.text().into_bytes();
    let mut budget = Budget {
        text: MAP_BUDGET - bytes.len(),
        decoded: MAP_BUDGET - m.terrain.as_ref().unwrap().len() - m.preview.as_ref().unwrap().len(),
    };
    let prior = budget;
    assert!(budget.map("Last", bytes.clone()).is_ok());
    assert_eq!((budget.text, budget.decoded), (MAP_BUDGET, MAP_BUDGET));
    let current = budget.since(prior);
    let mut combined = prior;
    combined.include(current).unwrap();
    assert_eq!((combined.text, combined.decoded), (MAP_BUDGET, MAP_BUDGET));
    assert!(combined.include(current).is_err());
    assert!(budget.map("Next", bytes.clone()).is_err());
    budget.text = 0;
    budget.decoded -= m.terrain.as_ref().unwrap().len();
    assert!(matches!(budget.map("Next", bytes), Err(e) if e.starts_with("PreviewPack:")));
}
