//! Glasnost's own bitmap font: a square-cornered, stencil-like face drawn
//! for this project (our own work, GPL-3.0-or-later like the rest of the
//! repository). It is the interface font while no font reader for the
//! player's files exists.
//!
//! Each glyph is a mask of rows; capitals and digits are 7 rows tall, small
//! letters 5 rows above the baseline, with 2 rows of descender below it.
//! Glyphs are proportional: a glyph's advance is its mask width plus one
//! column of spacing.

/// Rows in a glyph mask (cap height 7 plus 2 descender rows).
pub const GLYPH_ROWS: i32 = 9;
/// Distance between baselines of successive lines.
pub const LINE_HEIGHT: i32 = 11;
/// Advance of a space.
pub const SPACE_ADVANCE: i32 = 3;
/// Columns between glyphs.
pub const SPACING: i32 = 1;

/// The masks, rows separated by `/`; `#` is ink. A missing row is empty.
///
/// The round capitals (C, G, O, Q, S) have cut corners and B a short
/// middle bar, so that they differ from the square digits 0, 5, 6, 8 and 9
/// at a glance; their widths are the old ones, so no layout moved.
// design: readable text and display scale (lead's request 2026-11-10)
const GLYPHS: &[(char, &str)] = &[
    ('A', "#####/#...#/#...#/#####/#...#/#...#/#...#"),
    ('B', "####./#...#/#...#/####./#...#/#...#/####."),
    ('C', ".####/#..../#..../#..../#..../#..../.####"),
    ('D', "####./#...#/#...#/#...#/#...#/#...#/####."),
    ('E', "#####/#..../#..../####./#..../#..../#####"),
    ('F', "#####/#..../#..../####./#..../#..../#...."),
    ('G', ".####/#..../#..../#.###/#...#/#...#/.###."),
    ('H', "#...#/#...#/#...#/#####/#...#/#...#/#...#"),
    ('I', "###/.#./.#./.#./.#./.#./###"),
    ('J', "..###/...#./...#./...#./...#./#..#./####."),
    ('K', "#...#/#..#./#.#../###../#.#../#..#./#...#"),
    ('L', "#..../#..../#..../#..../#..../#..../#####"),
    ('M', "#...#/##.##/#.#.#/#.#.#/#...#/#...#/#...#"),
    ('N', "#...#/##..#/#.#.#/#.#.#/#..##/#...#/#...#"),
    ('O', ".###./#...#/#...#/#...#/#...#/#...#/.###."),
    ('P', "#####/#...#/#...#/#####/#..../#..../#...."),
    ('Q', ".###./#...#/#...#/#...#/#.#.#/#..#./.##.#"),
    ('R', "#####/#...#/#...#/#####/#.#../#..#./#...#"),
    ('S', ".####/#..../#..../.###./....#/....#/####."),
    ('T', "#####/..#../..#../..#../..#../..#../..#.."),
    ('U', "#...#/#...#/#...#/#...#/#...#/#...#/#####"),
    ('V', "#...#/#...#/#...#/#...#/.#.#./.#.#./..#.."),
    ('W', "#...#/#...#/#...#/#.#.#/#.#.#/##.##/#...#"),
    ('X', "#...#/#...#/.#.#./..#../.#.#./#...#/#...#"),
    ('Y', "#...#/#...#/.#.#./..#../..#../..#../..#.."),
    ('Z', "#####/....#/...#./..#../.#.../#..../#####"),
    ('0', "#####/#...#/#..##/#.#.#/##..#/#...#/#####"),
    ('1', "..#../.##../..#../..#../..#../..#../.###."),
    ('2', "#####/....#/....#/#####/#..../#..../#####"),
    ('3', "#####/....#/....#/.####/....#/....#/#####"),
    ('4', "#...#/#...#/#...#/#####/....#/....#/....#"),
    ('5', "#####/#..../#..../#####/....#/....#/#####"),
    ('6', "#####/#..../#..../#####/#...#/#...#/#####"),
    ('7', "#####/....#/...#./..#../..#../..#../..#.."),
    ('8', "#####/#...#/#...#/#####/#...#/#...#/#####"),
    ('9', "#####/#...#/#...#/#####/....#/....#/#####"),
    ('a', "//####./....#/#####/#...#/#####"),
    ('b', "#..../#..../#####/#...#/#...#/#...#/#####"),
    ('c', "//#####/#..../#..../#..../#####"),
    ('d', "....#/....#/#####/#...#/#...#/#...#/#####"),
    ('e', "//#####/#...#/#####/#..../#####"),
    ('f', ".###/.#../####/.#../.#../.#../.#.."),
    ('g', "//#####/#...#/#...#/#...#/#####/....#/#####"),
    ('h', "#..../#..../#####/#...#/#...#/#...#/#...#"),
    ('i', "#//#/#/#/#/#"),
    ('j', "..#//..#/..#/..#/..#/..#/..#/###"),
    ('k', "#.../#.../#..#/#.#./##../#.#./#..#"),
    ('l', "#./#./#./#./#./#./##"),
    ('m', "//#####/#.#.#/#.#.#/#.#.#/#.#.#"),
    ('n', "//####./#...#/#...#/#...#/#...#"),
    ('o', "//#####/#...#/#...#/#...#/#####"),
    ('p', "//#####/#...#/#...#/#...#/#####/#..../#...."),
    ('q', "//#####/#...#/#...#/#...#/#####/....#/....#"),
    ('r', "//#.##/##../#.../#.../#..."),
    ('s', "//#####/#..../#####/....#/#####"),
    ('t', ".#../.#../####/.#../.#../.#../.###"),
    ('u', "//#...#/#...#/#...#/#...#/#####"),
    ('v', "//#...#/#...#/.#.#./.#.#./..#.."),
    ('w', "//#...#/#.#.#/#.#.#/#.#.#/#####"),
    ('x', "//#...#/.#.#./..#../.#.#./#...#"),
    ('y', "//#...#/#...#/#...#/#...#/#####/....#/#####"),
    ('z', "//#####/...#./..#../.#.../#####"),
    ('!', "#/#/#/#/#//#"),
    ('"', "#.#/#.#"),
    ('#', "/.#.#./#####/.#.#./#####/.#.#."),
    ('$', "..#../#####/#.#../#####/..#.#/#####/..#.."),
    ('%', "##..#/##.#./...#./..#../.#.../.#.##/#..##"),
    ('&', ".##../#..#./.##../.#..#/#.##./#..#./.##.#"),
    ('\'', "#/#"),
    ('(', ".#/#./#./#./#./#./.#"),
    (')', "#./.#/.#/.#/.#/.#/#."),
    ('*', "/#.#.#/.###./#####/.###./#.#.#"),
    ('+', "/..#../..#../#####/..#../..#.."),
    (',', "/////.#/.#/#."),
    ('-', "///###"),
    ('.', "//////#"),
    ('/', "....#/...#./...#./..#../.#.../.#.../#...."),
    (':', "//#///#"),
    (';', "//.#///.#/.#/#."),
    ('<', "...#/..#./.#../#.../.#../..#./...#"),
    ('=', "//####//####"),
    ('>', "#.../.#../..#./...#/..#./.#../#..."),
    ('?', "####/...#/...#/.###/.#..//.#.."),
    ('@', "#####/#...#/#.###/#.#.#/#.###/#..../#####"),
    ('[', "##/#./#./#./#./#./##"),
    ('\\', "#..../.#.../.#.../..#../...#./...#./....#"),
    (']', "##/.#/.#/.#/.#/.#/##"),
    ('^', "..#../.#.#./#...#"),
    ('_', "///////#####"),
    ('`', "#./.#"),
    ('{', "..#/.#./.#./#../.#./.#./..#"),
    ('|', "#/#/#/#/#/#/#/#/#"),
    ('}', "#../.#./.#./..#/.#./.#./#.."),
    ('~', "///.##.#/#.##."),
];

/// A glyph: its width and its mask, row by row (`true` is ink).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    /// The character.
    pub ch: char,
    /// Width of the mask in pixels.
    pub width: i32,
    /// `GLYPH_ROWS` × `width` cells, row by row.
    pub mask: Vec<bool>,
}

impl Glyph {
    /// The advance to the next glyph.
    pub fn advance(&self) -> i32 {
        self.width + SPACING
    }
}

/// Rows in a medium glyph mask (cap height 10 plus 3 descender rows).
pub const MED_GLYPH_ROWS: i32 = 13;
/// Cap height of the medium bitmap face in logical pixels.
pub const MED_CAP_HEIGHT: i32 = 10;
/// Advance of a space in the medium bitmap face.
pub const MED_SPACE_ADVANCE: i32 = 4;
/// Columns between glyphs in the medium bitmap face.
pub const MED_SPACING: i32 = 1;

/// Hand-crafted 7×10 uniform 1 px-stroke medium bitmap face (cap height 10,
/// x-height 7, 3 descender rows; our own original work matching Glasnost's
/// geometric stencil look). Renders at exact 1:1 logical pixels with zero
/// non-integer scaling distortion.
const MED_GLYPHS: &[(char, &str)] = &[
    (
        'A',
        ".#####./#.....#/#.....#/#.....#/#######/#.....#/#.....#/#.....#/#.....#/#.....#",
    ),
    (
        'B',
        "######./#.....#/#.....#/#.....#/#####../#.....#/#.....#/#.....#/#.....#/######.",
    ),
    (
        'C',
        ".#####./#.....#/#....../#....../#....../#....../#....../#....../#.....#/.#####.",
    ),
    (
        'D',
        "#####../#....#./#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/#....#./#####..",
    ),
    (
        'E',
        "#######/#....../#....../#....../######./#....../#....../#....../#....../#######",
    ),
    (
        'F',
        "#######/#....../#....../#....../######./#....../#....../#....../#....../#......",
    ),
    (
        'G',
        ".#####./#.....#/#....../#....../#..####/#.....#/#.....#/#.....#/#.....#/.#####.",
    ),
    (
        'H',
        "#.....#/#.....#/#.....#/#.....#/#######/#.....#/#.....#/#.....#/#.....#/#.....#",
    ),
    (
        'I',
        "#####/..#../..#../..#../..#../..#../..#../..#../..#../#####",
    ),
    (
        'J',
        "...####/.....#./.....#./.....#./.....#./.....#./.....#./#....#./#....#./.####..",
    ),
    (
        'K',
        "#.....#/#....#./#...#../#..#.../###..../#..#.../#...#../#....#./#.....#/#.....#",
    ),
    (
        'L',
        "#....../#....../#....../#....../#....../#....../#....../#....../#....../#######",
    ),
    (
        'M',
        "#.....#/##...##/#.#.#.#/#.#.#.#/#..#..#/#.....#/#.....#/#.....#/#.....#/#.....#",
    ),
    (
        'N',
        "#.....#/##....#/#.#...#/#..#..#/#..#..#/#...#.#/#...#.#/#....##/#.....#/#.....#",
    ),
    (
        'O',
        ".#####./#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/.#####.",
    ),
    (
        'P',
        "######./#.....#/#.....#/#.....#/#.....#/######./#....../#....../#....../#......",
    ),
    (
        'Q',
        ".#####./#.....#/#.....#/#.....#/#.....#/#.....#/#..#..#/#...#.#/#....#./.####.#",
    ),
    (
        'R',
        "######./#.....#/#.....#/#.....#/######./#..#.../#...#../#....#./#.....#/#.....#",
    ),
    (
        'S',
        ".#####./#.....#/#....../#....../.#####./......#/......#/......#/#.....#/.#####.",
    ),
    (
        'T',
        "#######/...#.../...#.../...#.../...#.../...#.../...#.../...#.../...#.../...#...",
    ),
    (
        'U',
        "#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/#.....#/.#####.",
    ),
    (
        'V',
        "#.....#/#.....#/#.....#/#.....#/#.....#/.#...#./.#...#./..#.#../..#.#../...#...",
    ),
    (
        'W',
        "#.....#/#.....#/#.....#/#.....#/#..#..#/#.#.#.#/#.#.#.#/##...##/#.....#/#.....#",
    ),
    (
        'X',
        "#.....#/#.....#/.#...#./..#.#../...#.../..#.#../.#...#./#.....#/#.....#/#.....#",
    ),
    (
        'Y',
        "#.....#/#.....#/.#...#./..#.#../...#.../...#.../...#.../...#.../...#.../...#...",
    ),
    (
        'Z',
        "#######/......#/.....#./....#../...#.../...#.../..#..../.#...../#....../#######",
    ),
    (
        '0',
        "#######/#.....#/#....##/#...#.#/#..#..#/#.#...#/##....#/#.....#/#.....#/#######",
    ),
    (
        '1',
        "..#../.##../..#../..#../..#../..#../..#../..#../..#../#####",
    ),
    (
        '2',
        "#######/......#/......#/......#/#######/#....../#....../#....../#....../#######",
    ),
    (
        '3',
        "#######/......#/......#/......#/.######/......#/......#/......#/......#/#######",
    ),
    (
        '4',
        "#.....#/#.....#/#.....#/#.....#/#######/......#/......#/......#/......#/......#",
    ),
    (
        '5',
        "#######/#....../#....../#....../#######/......#/......#/......#/......#/#######",
    ),
    (
        '6',
        "#######/#....../#....../#....../#######/#.....#/#.....#/#.....#/#.....#/#######",
    ),
    (
        '7',
        "#######/......#/.....#./....#../...#.../...#.../..#..../..#..../..#..../..#....",
    ),
    (
        '8',
        "#######/#.....#/#.....#/#.....#/#######/#.....#/#.....#/#.....#/#.....#/#######",
    ),
    (
        '9',
        "#######/#.....#/#.....#/#.....#/#######/......#/......#/......#/......#/#######",
    ),
    ('a', "///.####./.....#/.#####/#....#/#....#/#...##/.###.#"),
    (
        'b',
        "#...../#...../#...../#####./#....#/#....#/#....#/#....#/#....#/#####.",
    ),
    ('c', "///.####./#....#/#...../#...../#...../#....#/.####."),
    (
        'd',
        ".....#/.....#/.....#/.#####/#....#/#....#/#....#/#....#/#....#/.#####",
    ),
    ('e', "///.####./#....#/#....#/######/#...../#....#/.####."),
    (
        'f',
        "..###./.#...#/.#..../#####./.#..../.#..../.#..../.#..../.#..../.#....",
    ),
    (
        'g',
        "///.#####/#....#/#....#/#....#/#....#/#....#/.#####/.....#/.....#/.####.",
    ),
    (
        'h',
        "#...../#...../#...../#####./#....#/#....#/#....#/#....#/#....#/#....#",
    ),
    ('i', ".#./.../##./.#./.#./.#./.#./.#./.#./###"),
    ('j', "..#/..../..#/..#/..#/..#/..#/..#/..#/..#/#.#/#.#/.#."),
    (
        'k',
        "#..../#..../#..../#...#/#..#./#.#../##.../#.#../#..#./#...#",
    ),
    ('l', "##./.#./.#./.#./.#./.#./.#./.#./.#./###"),
    (
        'm',
        "///######./#..#..#/#..#..#/#..#..#/#..#..#/#..#..#/#..#..#",
    ),
    ('n', "///#####./#....#/#....#/#....#/#....#/#....#/#....#"),
    ('o', "///.####./#....#/#....#/#....#/#....#/#....#/.####."),
    (
        'p',
        "///#####./#....#/#....#/#....#/#....#/#....#/#####./#...../#...../#.....",
    ),
    (
        'q',
        "///.#####/#....#/#....#/#....#/#....#/#....#/.#####/.....#/.....#/.....#",
    ),
    ('r', "///#.###/##.../#..../#..../#..../#..../#...."),
    ('s', "///.#####/#...../#...../.####./.....#/.....#/#####."),
    (
        't',
        "..#../..#../..#../#####/..#../..#../..#../..#../..#../...##",
    ),
    ('u', "///#....#/#....#/#....#/#....#/#....#/#....#/.####."),
    ('v', "///#...#/#...#/#...#/#...#/.#.#./.#.#./..#.."),
    (
        'w',
        "///#.....#/#.....#/#.....#/#..#..#/#.#.#.#/#.#.#.#/.#...#.",
    ),
    ('x', "///#...#/#...#/.#.#./..#../.#.#./#...#/#...#"),
    (
        'y',
        "///#....#/#....#/#....#/#....#/#....#/#....#/.#####/.....#/.....#/.####.",
    ),
    ('z', "///######/.....#/....#./...#../..#.../.#..../######"),
    ('!', "#/#/#/#/#/#/#///#"),
    ('"', "#.#/#.#/#.#"),
    ('#', "//.#.#./.#.#./#####/.#.#./#####/.#.#./.#.#."),
    (
        '$',
        "...#.../..####./.#.#.../#..#.../.#####./...#..#/....#.#/..####./...#.../...#...",
    ),
    (
        '%',
        "##....#/##...#./....#../...#.../...#.../../..#..../.#...##/#....##",
    ),
    (
        '&',
        ".###../#...#./#...#./.###../#...#./#..#.#/#...#./#...#./.###.#",
    ),
    ('\'', "#/#/#"),
    ('(', "..#/.#./#../#../#../#../#../#../.#./..#"),
    (')', "#../.#./..#/..#/..#/..#/..#/..#/.#./#.."),
    ('*', "///#...#/.#.#./#####/.#.#./#...#"),
    ('+', "//..#../..#../#####/..#../..#.."),
    (',', "////////.#/.#/#."),
    ('-', "/////#####"),
    ('.', "/////////#"),
    (
        '/',
        ".....#/....#./....#./...#../..#.../..#.../.#..../.#..../#...../#.....",
    ),
    (':', "///#/////#"),
    (';', "///.#/////.#/.#/#."),
    ('<', "....#/...#./..#../.#.../#..../.#.../..#../...#./....#"),
    ('=', "////#####///#####"),
    ('>', "#..../.#.../..#../...#./....#/...#./..#../.#.../#...."),
    (
        '?',
        ".####./#....#/.....#/....#./...#../..#.../../..#.../../..#...",
    ),
    (
        '@',
        ".#####./#.....#/#..###./#.#...#/#.#.#.#/#.#.###/#......//#.....#/.#####.",
    ),
    ('[', "###/#../#../#../#../#../#../#../#../###"),
    (
        '\\',
        "#...../.#..../.#..../..#.../..#.../...#../....#./....#./.....#/.....#",
    ),
    (']', "###/..#/..#/..#/..#/..#/..#/..#/..#/###"),
    ('^', "..#../.#.#./#...#"),
    ('_', "//////////######"),
    ('`', "#../.#./..#"),
    ('{', "..#/.#./.#./.#./#../.#./.#./.#./.#./..#"),
    ('|', "#/#/#/#/#/#/#/#/#/#/#"),
    ('}', "#../.#./.#./.#./..#/.#./.#./.#./.#./#.."),
    ('~', "////.##..#/#..##."),
];

fn parse_rows(ch: char, s: &str, rows_total: i32) -> Glyph {
    let rows: Vec<&str> = s.split('/').collect();
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0) as i32;
    let mut mask = vec![false; (width * rows_total) as usize];
    for (y, r) in rows.iter().enumerate().take(rows_total as usize) {
        for (x, c) in r.bytes().enumerate() {
            if c == b'#' {
                mask[y * width as usize + x] = true;
            }
        }
    }
    Glyph { ch, width, mask }
}

fn parse(ch: char, s: &str) -> Glyph {
    parse_rows(ch, s, GLYPH_ROWS)
}

/// Every glyph of the medium bitmap face, in table order.
pub fn med_glyphs() -> Vec<Glyph> {
    MED_GLYPHS
        .iter()
        .map(|&(c, s)| parse_rows(c, s, MED_GLYPH_ROWS))
        .collect()
}

/// The medium glyph of `c`, or `?` for an unknown character; `None` for space.
pub fn med_glyph(c: char) -> Option<Glyph> {
    if c == ' ' {
        return None;
    }
    let s = MED_GLYPHS
        .iter()
        .find(|(g, _)| *g == c)
        .or_else(|| MED_GLYPHS.iter().find(|(g, _)| *g == '?'))?;
    Some(parse_rows(s.0, s.1, MED_GLYPH_ROWS))
}

const fn med_table_advance(c: char) -> i32 {
    let mut fallback = None;
    let mut i = 0;
    while i < MED_GLYPHS.len() {
        let (g, m) = MED_GLYPHS[i];
        if g == c {
            return mask_width(m) + MED_SPACING;
        }
        if g == '?' && fallback.is_none() {
            fallback = Some(mask_width(m) + MED_SPACING);
        }
        i += 1;
    }
    match fallback {
        Some(a) => a,
        None => MED_SPACE_ADVANCE,
    }
}

const MED_ADVANCES: [i32; 129] = {
    let mut g = 0;
    while g < MED_GLYPHS.len() {
        assert!(MED_GLYPHS[g].0.is_ascii(), "a medium glyph past ASCII");
        g += 1;
    }
    let mut t = [0; 129];
    let mut i = 0;
    while i < 128 {
        t[i] = if i == b' ' as usize {
            MED_SPACE_ADVANCE
        } else {
            med_table_advance(i as u8 as char)
        };
        i += 1;
    }
    t[128] = med_table_advance('\u{fffd}');
    t
};

/// The advance of one character in the medium bitmap face.
pub fn advance_med(c: char) -> i32 {
    MED_ADVANCES[(c as usize).min(128)]
}

/// The width of a line of text in the medium bitmap face (no trailing spacing).
pub fn text_width_med(s: &str) -> i32 {
    let w: i32 = s.chars().map(advance_med).sum();
    if w > 0 { w - MED_SPACING } else { 0 }
}

/// Wrap medium text in a left-aligned text rectangle without losing
/// characters. Two package names may differ only by a space or a suffix.
pub(crate) fn lines_med(text: &str, rect_width: i32) -> Vec<&str> {
    split_lines(text, rect_width - 6, advance_med, MED_SPACING)
}

/// Wrap a diagnostic for DrawList::text_left, including long IDs.
pub(crate) fn lines_small(text: &str, rect_width: i32) -> Vec<&str> {
    split_lines(text, rect_width - 4, advance, SPACING)
}

fn split_lines(mut text: &str, width: i32, advance: fn(char) -> i32, spacing: i32) -> Vec<&str> {
    let width = width.max(1);
    let mut lines = Vec::new();
    while !text.is_empty() {
        let mut used = 0;
        let mut end = text.len();
        let mut word = None;
        for (i, c) in text.char_indices() {
            // Keep the entire separator with the following word. Spaces
            // that trail a rendered line have no visible width.
            if i > 0 && c == ' ' && !text[..i].ends_with(' ') {
                word = Some(i);
            }
            used += advance(c);
            if i > 0 && used - spacing > width {
                end = word.unwrap_or(i);
                break;
            }
        }
        lines.push(&text[..end]);
        text = &text[end..];
    }
    lines
}

/// Cuts `s` to fit in `width` logical pixels in the medium bitmap face,
/// ending with `".."` when cut.
pub fn fit_med(s: &str, width: i32) -> String {
    if text_width_med(s) <= width {
        return s.to_owned();
    }
    let dots = 2 * advance_med('.');
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        w += advance_med(c);
        if w + dots - MED_SPACING > width {
            break;
        }
        out.push(c);
    }
    out.push_str("..");
    out
}

/// The end of `s` (with an optional `"_"` caret) that fits in `width` pixels
/// in the medium bitmap face.
pub fn tail_fit_med(s: &str, width: i32, caret: bool) -> String {
    let suffix = if caret { "_" } else { "" };
    let suffix_w = if caret { advance_med('_') } else { 0 };
    let mut chars: Vec<char> = Vec::new();
    let mut w = suffix_w;
    for c in s.chars().rev() {
        let next = w + advance_med(c);
        if next - MED_SPACING > width {
            break;
        }
        w = next;
        chars.push(c);
    }
    chars.reverse();
    let mut out: String = chars.into_iter().collect();
    out.push_str(suffix);
    out
}

/// Every glyph of the font, in table order.
pub fn glyphs() -> Vec<Glyph> {
    GLYPHS.iter().map(|&(c, s)| parse(c, s)).collect()
}

/// The glyph of `c`, or the glyph of `?` for a character the font lacks;
/// `None` for a space.
pub fn glyph(c: char) -> Option<Glyph> {
    if c == ' ' {
        return None;
    }
    let s = GLYPHS
        .iter()
        .find(|(g, _)| *g == c)
        .or_else(|| GLYPHS.iter().find(|(g, _)| *g == '?'))?;
    Some(parse(s.0, s.1))
}

/// The widest row of a mask, in columns.
const fn mask_width(m: &str) -> i32 {
    let b = m.as_bytes();
    let (mut i, mut row, mut widest) = (0, 0, 0);
    while i < b.len() {
        if b[i] == b'/' {
            row = 0;
        } else {
            row += 1;
            if row > widest {
                widest = row;
            }
        }
        i += 1;
    }
    widest
}

/// The advance of the glyph of `c`, or of `?` for a character the font
/// lacks, or a space's when even `?` is missing.
const fn table_advance(c: char) -> i32 {
    let mut fallback = None;
    let mut i = 0;
    while i < GLYPHS.len() {
        let (g, m) = GLYPHS[i];
        if g == c {
            return mask_width(m) + SPACING;
        }
        if g == '?' && fallback.is_none() {
            fallback = Some(mask_width(m) + SPACING);
        }
        i += 1;
    }
    match fallback {
        Some(a) => a,
        None => SPACE_ADVANCE,
    }
}

/// The advance of every ASCII character, then (`ADVANCES[128]`) the
/// advance of every character past ASCII.
///
/// design: render (#126): built once at compile time from the glyph
/// table, which is a constant, so no input can change it.
const ADVANCES: [i32; 129] = {
    let mut g = 0;
    while g < GLYPHS.len() {
        assert!(GLYPHS[g].0.is_ascii(), "a glyph past ASCII");
        g += 1;
    }
    let mut t = [0; 129];
    let mut i = 0;
    while i < 128 {
        t[i] = if i == b' ' as usize {
            SPACE_ADVANCE
        } else {
            table_advance(i as u8 as char)
        };
        i += 1;
    }
    // No glyph is past ASCII (asserted above), so every such character
    // takes the advance of a character without a glyph.
    t[128] = table_advance('\u{fffd}');
    t
};

/// The advance of one character.
pub fn advance(c: char) -> i32 {
    ADVANCES[(c as usize).min(128)]
}

/// The width of a line of text (no trailing spacing).
pub fn text_width(s: &str) -> i32 {
    let w: i32 = s.chars().map(advance).sum();
    if w > 0 { w - SPACING } else { 0 }
}

/// Cuts `s` to fit in `width` pixels, ending with ".." when cut.
///
/// design: render (#126): one pass over the widths of the prefixes; a
/// prefix and the ".." measure as their advances' sum less one spacing.
pub fn fit(s: &str, width: i32) -> String {
    if text_width(s) <= width {
        return s.to_owned();
    }
    let dots = 2 * advance('.');
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        w += advance(c);
        if w + dots - SPACING > width {
            break;
        }
        out.push(c);
    }
    out.push_str("..");
    out
}

/// Word-wraps `s` into lines that each fit within `width` pixels. A single
/// word wider than `width` is cut with [`fit`]; an empty string returns an
/// empty list.
pub fn wrap(s: &str, width: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        if cur.is_empty() {
            if text_width(word) <= width {
                cur.push_str(word);
            } else {
                lines.push(fit(word, width));
            }
        } else {
            let candidate_w = text_width(&cur) + SPACING + SPACE_ADVANCE + text_width(word);
            if candidate_w <= width {
                cur.push(' ');
                cur.push_str(word);
            } else {
                lines.push(std::mem::take(&mut cur));
                if text_width(word) <= width {
                    cur.push_str(word);
                } else {
                    lines.push(fit(word, width));
                }
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_printable_ascii_character_has_a_glyph() {
        let gs = glyphs();
        for c in '!'..='~' {
            assert!(gs.iter().any(|g| g.ch == c), "{c:?} has no glyph");
        }
        for g in &gs {
            assert!(g.width > 0 && g.width <= 6, "{:?} width {}", g.ch, g.width);
            assert!(g.mask.iter().any(|&b| b), "{:?} is empty", g.ch);
            assert_eq!(g.mask.len() as i32, g.width * GLYPH_ROWS);
        }
    }

    #[test]
    fn widths_and_fitting() {
        assert_eq!(text_width(""), 0);
        assert_eq!(text_width("A"), 5);
        assert_eq!(text_width("AB"), 11);
        assert_eq!(text_width("A B"), 5 + 1 + 3 + 5);
        assert_eq!(text_width("il"), 1 + 1 + 2);
        let f = fit("ABCDEFGHIJ", 30);
        assert!(f.ends_with(".."));
        assert!(text_width(&f) <= 30);
        assert_eq!(fit("AB", 30), "AB");
        // An unknown character draws as '?'.
        assert_eq!(glyph('é').map(|g| g.ch), Some('?'));
        assert_eq!(advance('é'), advance('?'));
    }

    /// No two characters look the same, and the reshaped capitals kept
    /// their widths (design: readable text and display scale, lead's
    /// request 2026-11-10).
    #[test]
    fn every_glyph_is_distinct_and_the_round_capitals_kept_their_width() {
        let gs = glyphs();
        for (i, a) in gs.iter().enumerate() {
            for b in &gs[i + 1..] {
                assert!(
                    a.width != b.width || a.mask != b.mask,
                    "{:?} and {:?} look the same",
                    a.ch,
                    b.ch
                );
            }
        }
        for c in ['B', 'C', 'G', 'O', 'Q', 'S'] {
            assert_eq!(glyph(c).unwrap().width, 5, "{c:?}");
        }
        // The letters that looked like digits now differ from them in at
        // least two cells.
        for (l, d) in [('S', '5'), ('O', '0'), ('B', '8'), ('G', '6'), ('O', 'D')] {
            let (l, d) = (glyph(l).unwrap(), glyph(d).unwrap());
            let differ = l.mask.iter().zip(&d.mask).filter(|(a, b)| a != b).count();
            assert!(
                differ >= 2,
                "{:?} and {:?} differ in {differ} cells",
                l.ch,
                d.ch
            );
        }
    }

    /// The measuring as it was before render perf RP3 (#126): a search of
    /// the glyph table per character, and a fit that measures every
    /// candidate again. The oracle of the measuring now.
    fn old_advance(c: char) -> i32 {
        if c == ' ' {
            return SPACE_ADVANCE;
        }
        let s = GLYPHS
            .iter()
            .find(|(g, _)| *g == c)
            .or_else(|| GLYPHS.iter().find(|(g, _)| *g == '?'));
        s.map_or(SPACE_ADVANCE, |(_, m)| {
            m.split('/').map(str::len).max().unwrap_or(0) as i32 + SPACING
        })
    }

    fn old_text_width(s: &str) -> i32 {
        let w: i32 = s.chars().map(old_advance).sum();
        if w > 0 { w - SPACING } else { 0 }
    }

    fn old_fit(s: &str, width: i32) -> String {
        if old_text_width(s) <= width {
            return s.to_owned();
        }
        let mut out = String::new();
        for c in s.chars() {
            let mut t = out.clone();
            t.push(c);
            t.push_str("..");
            if old_text_width(&t) > width {
                break;
            }
            out.push(c);
        }
        out.push_str("..");
        out
    }

    /// Invented texts for the oracle: every printable character, spaces,
    /// dots, characters the font lacks, in a fixed pseudo-random mix.
    fn texts() -> Vec<String> {
        let pool: Vec<char> = (' '..='~')
            .chain(['é', 'ß', '\u{1}', '\t', '\u{263a}', '.', '.', ' '])
            .collect();
        let mut seed = 12_345_u32;
        let mut out = vec![String::new(), " ".into(), "..".into(), "é".into()];
        for len in 1..40 {
            let s = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    pool[(seed >> 16) as usize % pool.len()]
                })
                .collect();
            out.push(s);
        }
        out
    }

    /// design: render (#126): every character measures as before, and
    /// every text's width and cut are the old ones at every width.
    #[test]
    fn render_perf_126_measures_match_the_old_ones() {
        for c in (0..0x3000).filter_map(char::from_u32) {
            assert_eq!(advance(c), old_advance(c), "{c:?}");
        }
        for s in texts() {
            assert_eq!(text_width(&s), old_text_width(&s), "{s:?}");
            for width in -4..=old_text_width(&s) + 4 {
                assert_eq!(fit(&s, width), old_fit(&s, width), "{s:?} in {width}");
            }
        }
    }

    #[test]
    fn descenders_use_the_rows_below_the_baseline() {
        let g = glyph('g').unwrap();
        let row = |y: i32| (0..g.width).any(|x| g.mask[(y * g.width + x) as usize]);
        assert!(row(7) && row(8));
        let a = glyph('A').unwrap();
        let row_a = |y: i32| (0..a.width).any(|x| a.mask[(y * a.width + x) as usize]);
        assert!(!row_a(7) && !row_a(8));
    }

    #[test]
    fn medium_font_covers_ascii_is_distinct_and_measures_accurately() {
        let gs = med_glyphs();
        for c in '!'..='~' {
            assert!(gs.iter().any(|g| g.ch == c), "medium {c:?} missing");
        }
        for g in &gs {
            assert!(
                g.width > 0 && g.width <= 7,
                "medium {:?} width {}",
                g.ch,
                g.width
            );
            assert!(g.mask.iter().any(|&b| b), "medium {:?} empty", g.ch);
            assert_eq!(g.mask.len() as i32, g.width * MED_GLYPH_ROWS);
        }
        for (i, a) in gs.iter().enumerate() {
            for b in &gs[i + 1..] {
                assert!(
                    a.width != b.width || a.mask != b.mask,
                    "medium {:?} and {:?} look identical",
                    a.ch,
                    b.ch
                );
            }
        }
        for (l, d) in [('S', '5'), ('O', '0'), ('B', '8'), ('G', '6'), ('O', 'D')] {
            let (l, d) = (med_glyph(l).unwrap(), med_glyph(d).unwrap());
            let differ = l.mask.iter().zip(&d.mask).filter(|(a, b)| a != b).count();
            assert!(differ >= 2, "medium {:?} vs {:?} too similar", l.ch, d.ch);
        }
        let g = med_glyph('g').unwrap();
        let row = |y: i32| (0..g.width).any(|x| g.mask[(y * g.width + x) as usize]);
        assert!(row(10) && row(11) && row(12), "medium g needs descenders");
        let a = med_glyph('A').unwrap();
        let row_a = |y: i32| (0..a.width).any(|x| a.mask[(y * a.width + x) as usize]);
        assert!(
            row_a(0) && row_a(9) && !row_a(10),
            "medium A should be 10px tall"
        );
        let f = fit_med("Frostline Basin (4)", 80);
        assert!(f.ends_with(".."));
        assert!(text_width_med(&f) <= 80);
    }

    #[test]
    fn wrap_breaks_lines_at_word_boundaries() {
        let lines = wrap("An independent engine for everyone", 80);
        assert!(lines.len() >= 2, "{lines:?}");
        for l in &lines {
            assert!(text_width(l) <= 80, "{l:?} width {}", text_width(l));
        }
        assert_eq!(lines.join(" "), "An independent engine for everyone");
        assert!(wrap("", 80).is_empty());
        let long = wrap("Superlongsinglewordwithoutspaces", 40);
        assert_eq!(long.len(), 1);
        assert!(text_width(&long[0]) <= 40);
    }
}
