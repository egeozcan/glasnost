//! Two small typefaces of our own: a proportional one for the game font
//! and narrow capitals for the icons.

use glasnost_fmt::fnt::Font;

use crate::solid::Picture;

/// The glyphs: a character, then its rows from the top of the capitals to
/// the foot of the tails.
const FACE: &str = "\
A .###./#...#/#...#/#####/#...#/#...#/#...#
B ####./#...#/#...#/####./#...#/#...#/####.
C .###./#...#/#..../#..../#..../#...#/.###.
D ####./#...#/#...#/#...#/#...#/#...#/####.
E ####/#.../#.../###./#.../#.../####
F ####/#.../#.../###./#.../#.../#...
G .###./#...#/#..../#.###/#...#/#...#/.###.
H #...#/#...#/#...#/#####/#...#/#...#/#...#
I ###/.#./.#./.#./.#./.#./###
J ..##/...#/...#/...#/...#/#..#/.##.
K #...#/#..#./#.#../##.../#.#../#..#./#...#
L #.../#.../#.../#.../#.../#.../####
M #...#/##.##/#.#.#/#.#.#/#...#/#...#/#...#
N #...#/##..#/#.#.#/#..##/#...#/#...#/#...#
O .###./#...#/#...#/#...#/#...#/#...#/.###.
P ####./#...#/#...#/####./#..../#..../#....
Q .###./#...#/#...#/#...#/#.#.#/#..#./.##.#
R ####./#...#/#...#/####./#.#../#..#./#...#
S .####/#..../#..../.###./....#/....#/####.
T #####/..#../..#../..#../..#../..#../..#..
U #...#/#...#/#...#/#...#/#...#/#...#/.###.
V #...#/#...#/#...#/#...#/.#.#./.#.#./..#..
W #...#/#...#/#...#/#.#.#/#.#.#/##.##/#...#
X #...#/#...#/.#.#./..#../.#.#./#...#/#...#
Y #...#/#...#/.#.#./..#../..#../..#../..#..
Z #####/....#/...#./..#../.#.../#..../#####
a ..../..../.##./...#/.###/#..#/.###
b #.../#.../###./#..#/#..#/#..#/###.
c .../.../.##/#../#../#../.##
d ...#/...#/.###/#..#/#..#/#..#/.###
e ..../..../.##./#..#/####/#.../.###
f .##/#../###/#../#../#../#..
g ..../..../.###/#..#/#..#/#..#/.###/...#/.##.
h #.../#.../###./#..#/#..#/#..#/#..#
i #/./#/#/#/#/#
j ..#/.../..#/..#/..#/..#/..#/..#/##.
k #.../#.../#..#/#.#./##../#.#./#..#
l #/#/#/#/#/#/#
m ...../...../####./#.#.#/#.#.#/#.#.#/#.#.#
n ..../..../###./#..#/#..#/#..#/#..#
o ..../..../.##./#..#/#..#/#..#/.##.
p ..../..../###./#..#/#..#/#..#/###./#.../#...
q ..../..../.###/#..#/#..#/#..#/.###/...#/...#
r .../.../#.#/##./#../#../#..
s ..../..../.###/#.../.##./...#/###.
t #../#../###/#../#../#../.##
u ..../..../#..#/#..#/#..#/#..#/.###
v ...../...../#...#/#...#/#...#/.#.#./..#..
w ...../...../#...#/#.#.#/#.#.#/#.#.#/.#.#.
x ..../..../#..#/#..#/.##./#..#/#..#
y ..../..../#..#/#..#/#..#/#..#/.###/...#/.##.
z ..../..../####/...#/.##./#.../####
0 .##./#..#/#..#/#..#/#..#/#..#/.##.
1 .#./##./.#./.#./.#./.#./###
2 .##./#..#/...#/..#./.#../#.../####
3 ###./...#/...#/.##./...#/...#/###.
4 ..#./.##./#.#./#.#./####/..#./..#.
5 ####/#.../#.../###./...#/...#/###.
6 .##./#.../#.../###./#..#/#..#/.##.
7 ####/...#/...#/..#./..#./.#../.#..
8 .##./#..#/#..#/.##./#..#/#..#/.##.
9 .##./#..#/#..#/.###/...#/...#/.##.
. ./././././#
, ../../../../../.#/.#/#.
: ././#/././#/.
; ../../.#/../../.#/.#/#.
! #/#/#/#/#/./#
? .##./#..#/...#/..#./.#../..../.#..
' #/#/./././././
\" #.#/#.#/.../.../.../.../...
- .../.../.../###/.../.../...
_ ..../..../..../..../..../..../..../####
+ .../.../.#./###/.#./.../...
= .../.../###/.../###/.../...
/ ..#/..#/.#./.#./.#./#../#..
\\ #../#../.#./.#./.#./..#/..#
( .#/#./#./#./#./#./.#
) #./.#/.#/.#/.#/.#/#.
[ ##/#./#./#./#./#./##
] ##/.#/.#/.#/.#/.#/##
{ .##/.#./.#./#../.#./.#./.##
} ##./.#./.#./..#/.#./.#./##.
< ..#/.#./#../#../.#./..#/...
> #../.#./..#/..#/.#./#../...
% ##..#/##.#./..#../..#../.#.##/#..##/.....
$ ..#../.####/#.#../.###./..#.#/####./..#..
# .#.#./#####/.#.#./.#.#./#####/.#.#./.....
& .##../#..#./.##../.#.../#.#.#/#..#./.##.#
* .../#.#/.#./#.#/.../.../...
@ .###./#...#/#.###/#.#.#/#.###/#..../.###.
^ .#./#.#/.../.../.../.../...
| #/#/#/#/#/#/#/#
~ ..../..../.#.#/#.#./..../..../....";

fn rows(c: char) -> Option<Vec<&'static str>> {
    FACE.lines().find_map(|l| {
        let mut p = l.chars();
        (p.next() == Some(c)).then(|| l[c.len_utf8() + 1..].split('/').collect())
    })
}

/// The marks above a letter: rows drawn over its top.
const ACCENTS: [(&str, &str, [&str; 2]); 6] = [
    (
        "\u{c0}\u{c8}\u{cc}\u{d2}\u{d9}\u{e0}\u{e8}\u{ec}\u{f2}\u{f9}",
        "AEIOUaeiou",
        [".#..", "..#."],
    ),
    (
        "\u{c1}\u{c9}\u{cd}\u{d3}\u{da}\u{e1}\u{e9}\u{ed}\u{f3}\u{fa}",
        "AEIOUaeiou",
        ["..#.", ".#.."],
    ),
    (
        "\u{c2}\u{ca}\u{ce}\u{d4}\u{db}\u{e2}\u{ea}\u{ee}\u{f4}\u{fb}",
        "AEIOUaeiou",
        [".##.", "#..#"],
    ),
    (
        "\u{c4}\u{cb}\u{cf}\u{d6}\u{dc}\u{e4}\u{eb}\u{ef}\u{f6}\u{fc}",
        "AEIOUaeiou",
        ["#..#", "...."],
    ),
    (
        "\u{d1}\u{f1}\u{c3}\u{e3}\u{d5}\u{f5}",
        "NnAaOo",
        [".#.#", "#.#."],
    ),
    ("\u{c5}\u{e5}", "Aa", [".##.", ".##."]),
];

/// The game's font file.
// spec: S-0014 (the bitmap font)
pub fn file() -> Vec<u8> {
    // Three rows above the capitals for marks, two below for tails.
    const H: usize = 13;
    let mut font = Font::empty(1, H, 14);
    let mut add = |c: char, top: &[&str], body: &[&str]| {
        let w = body[0].len();
        let blank = ".".repeat(w + 1);
        let fit = |r: &str| {
            let mut s: String = r.chars().take(w + 1).collect();
            while s.len() < w + 1 {
                s.push('.');
            }
            s
        };
        let mut all: Vec<String> = Vec::new();
        for r in top {
            all.push(fit(r));
        }
        while all.len() < 3 {
            all.push(blank.clone());
        }
        all.extend(body.iter().map(|r| fit(r)));
        while all.len() < H {
            all.push(blank.clone());
        }
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        let j = font.push_glyph(w as u8 + 1, &refs);
        font.map_unit(c as u16, Some(j));
    };
    add(' ', &[], &["..."]);
    add('\u{a0}', &[], &["..."]);
    for l in FACE.lines() {
        if let Some(c) = l.chars().next()
            && let Some(r) = rows(c)
        {
            add(c, &[], &r);
        }
    }
    for (with, plain, mark) in ACCENTS {
        for (c, p) in with.chars().zip(plain.chars()) {
            if let Some(mut r) = rows(p) {
                if p.is_lowercase() {
                    // The mark sits in the letter's two empty rows.
                    r[0] = mark[0];
                    r[1] = mark[1];
                    let w = r[2].len();
                    let r: Vec<String> = r
                        .iter()
                        .map(|s| s.chars().chain(std::iter::repeat('.')).take(w).collect())
                        .collect();
                    let r: Vec<&str> = r.iter().map(String::as_str).collect();
                    add(c, &[], &r);
                } else {
                    add(c, &[mark[0], mark[1]], &r);
                }
            }
        }
    }
    font.write()
}

/// Narrow capitals, three by five, a bit per point from the top left.
const TINY: &str = "A2bed B6bae C3923 D6b6e E79a7 F79a4 G396b H5bed I7497 J126a L4927 O2b6a P6ba4 Q2b7b R6bad S388e T7492 U5b6f V5b52 X5aad Y5a92 Z72a7";

/// The letters that need more than three columns.
const BROAD: [(char, [&str; 5]); 4] = [
    ('K', ["#..#", "#.#.", "##..", "#.#.", "#..#"]),
    ('M', ["#...#", "##.##", "#.#.#", "#...#", "#...#"]),
    ('N', ["#..#", "##.#", "#.##", "#..#", "#..#"]),
    ('W', ["#...#", "#...#", "#.#.#", "#.#.#", ".#.#."]),
];

fn broad(c: char) -> Option<[&'static str; 5]> {
    BROAD.iter().find(|b| b.0 == c).map(|b| b.1)
}

/// The columns that a letter and the gap after it take.
fn advance(c: char) -> i32 {
    match broad(c.to_ascii_uppercase()) {
        Some(b) => b[0].len() as i32 + 1,
        None if c == ' ' => 2,
        None => 4,
    }
}

/// Writes text in the narrow capitals; returns the column after it.
pub fn tiny(p: &mut Picture, x: i32, y: i32, text: &str, ink: u8) -> i32 {
    let mut x = x;
    for c in text.to_uppercase().chars() {
        if let Some(b) = broad(c) {
            for (j, row) in (0..).zip(b) {
                for (i, dot) in (0..).zip(row.chars()) {
                    if dot == '#' {
                        p.set(x + i, y + j, ink);
                    }
                }
            }
        }
        let bits = TINY
            .split(' ')
            .find(|e| e.starts_with(c) && e.len() == 5)
            .and_then(|e| u32::from_str_radix(&e[1..], 16).ok());
        if let Some(b) = bits {
            for k in 0..15 {
                if b >> (14 - k) & 1 == 1 {
                    p.set(x + k % 3, y + k / 3, ink);
                }
            }
        }
        x += advance(c);
    }
    x
}

/// The width of text in the narrow capitals.
pub fn tiny_width(text: &str) -> i32 {
    text.chars().map(advance).sum::<i32>() - 1
}
