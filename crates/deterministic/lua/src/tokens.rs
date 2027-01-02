//! Shared lexical checks for the integer profile and static module references.
//! Moonseed still parses each whole file and the final linked chunk.

use crate::{CONSTANT_LIMIT, DEPTH_LIMIT, SOURCE_LIMIT, SourceMap, link::GENERATED_LIMIT};
use std::ops::Range;

// nocite: design: limit retained call spans even for unlinked modules
const IMPORT_LIMIT: usize = 1024;
// nocite: design: linker locals cannot be captured or shadowed by guest code
pub(super) const PREFIX: &str = "__glasnost_";

/// A logical module name, independent of any archive member path.
pub fn valid_module_name(name: &str) -> bool {
    // nocite: design: bounded, lowercase dotted identifiers
    (1..=64).contains(&name.len())
        && !name.ends_with(".lua")
        && name.split('.').all(|segment| {
            let mut bytes = segment.bytes();
            matches!(bytes.next(), Some(b'a'..=b'z' | b'_'))
                && bytes.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        })
}

/// Catch unambiguous calls to an undeclared loader in a legacy ZIP.
/// The host still compiles the original source with the plain compiler.
pub fn check_legacy_imports(text: &str) -> Result<(), String> {
    check(text, Profile::Legacy).map(|_| ())
}

#[derive(Clone, Copy)]
pub(super) enum Profile<'a> {
    Plain,
    Legacy,
    Module,
    Linked(&'a SourceMap),
}

impl Profile<'_> {
    pub(super) fn source_limit(self) -> usize {
        match self {
            Self::Linked(_) => GENERATED_LIMIT,
            _ => SOURCE_LIMIT,
        }
    }

    pub(super) fn diagnostic(self, line: u32, column: Option<u32>, why: &str) -> String {
        let location = match self {
            Self::Linked(lines) => match lines.location(line) {
                Some(location) => location,
                None => return "Lua linker: generated wrapper exceeds compiler limits".into(),
            },
            _ => match column {
                Some(col) => format!("Lua line {line}, column {col}"),
                None => format!("Lua line {line}"),
            },
        };
        // Moonseed diagnostics may contain authored names. Never include a
        // near-token dump or an unbounded identifier in a linker error.
        // nocite: design: diagnostic bound
        if matches!(self, Self::Module | Self::Linked(_))
            && (why.len() > 160 || why.chars().any(char::is_control))
        {
            return format!("{location}: invalid Lua source");
        }
        format!("{location}: {why}")
    }
}

#[derive(Debug)]
pub(super) struct Import {
    pub start: usize,
    pub name: Range<usize>,
    pub line: u32,
}

#[derive(Default, Debug)]
pub(super) struct Scan {
    pub imports: Vec<Import>,
    pub reserved: Option<u32>,
    pub lines: u32,
}

pub(super) fn check(text: &str, profile: Profile<'_>) -> Result<Scan, String> {
    let limit = profile.source_limit();
    if text.len() > limit {
        return Err(format!("Lua source exceeds {limit} bytes"));
    }
    scan(text.as_bytes(), profile).map_err(|(at, why)| {
        let (line, col) = moonseed::line_col(text.as_bytes(), at as u32);
        profile.diagnostic(line, Some(col), why)
    })
}

type Error = (usize, &'static str);

fn scan(s: &[u8], profile: Profile<'_>) -> Result<Scan, Error> {
    let mut lexer = Lexer {
        s,
        pos: 0,
        line: 1,
        depth: 0,
        // nocite: design: one call/group and one function body around each checked unit
        max_depth: if matches!(profile, Profile::Linked(_)) {
            DEPTH_LIMIT + 2
        } else {
            DEPTH_LIMIT
        },
        in_for: false,
    };
    let mut result = Scan::default();
    let mut previous: &[u8] = b"";
    let mut first_call = None;
    let mut ambiguous = false;
    let mut local_names = false;
    let mut constants = 0;
    loop {
        let token = lexer.next()?;
        let word = token.bytes;
        let qualified = matches!(previous, b"function" | b"." | b":");
        match profile {
            Profile::Legacy => {
                // A definition, probe, alias, field or explicit environment
                // anywhere in the file makes scope inference unsafe.
                // A local name list can end directly before a statement
                // beginning with "(". Its last name is still a declaration.
                let declaration = local_names && matches!(previous, b"local" | b",");
                ambiguous |= word == b"_ENV" || (word == b"require" && (qualified || declaration));
                local_names = word == b"local"
                    || (declaration && token.identifier())
                    || (local_names && word == b",");
                if previous == b"require" && !matches!(word, b"(" | b"{") && !token.quoted() {
                    ambiguous = true;
                }
                if word == b"require" {
                    first_call.get_or_insert(token.start);
                }
            }
            Profile::Module if word == b"require" => {
                if qualified {
                    return Err((token.start, "require must be a bare literal call"));
                }
                if result.imports.len() >= IMPORT_LIMIT {
                    return Err((token.start, "too many require calls (maximum 1024)"));
                }
                result.imports.push(lexer.import(token.start)?);
                previous = b")";
                continue;
            }
            Profile::Module if word.starts_with(PREFIX.as_bytes()) => {
                result.reserved.get_or_insert(lexer.line);
            }
            // Moonseed 0.2 const_index only interns string literals and
            // names (including field, method and global keys). It limits
            // distinct bytes per function. Count occurrences across all
            // functions, including glue, as a conservative chunk bound.
            Profile::Linked(_) if token.quoted() || token.identifier() => {
                constants += 1;
                if constants > CONSTANT_LIMIT {
                    return Err((
                        token.start,
                        "too many linked Lua constants (identifiers and strings)",
                    ));
                }
            }
            _ => {}
        }
        if word.is_empty() {
            break;
        }
        previous = word;
    }
    if let Some(at) = first_call
        && !ambiguous
    {
        return Err((
            at,
            "undeclared require call: declare modules or module imports",
        ));
    }
    result.lines = lexer.line;
    Ok(result)
}

struct Token<'a> {
    bytes: &'a [u8],
    start: usize,
}

impl Token<'_> {
    fn quoted(&self) -> bool {
        matches!(self.bytes.first(), Some(b'"' | b'\''))
    }

    fn identifier(&self) -> bool {
        matches!(self.bytes.first(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
            && !matches!(
                self.bytes,
                b"and"
                    | b"break"
                    | b"do"
                    | b"else"
                    | b"elseif"
                    | b"end"
                    | b"false"
                    | b"for"
                    | b"function"
                    | b"goto"
                    | b"if"
                    | b"in"
                    | b"local"
                    | b"nil"
                    | b"not"
                    | b"or"
                    | b"repeat"
                    | b"return"
                    | b"then"
                    | b"true"
                    | b"until"
                    | b"while"
            )
    }
}

struct Lexer<'a> {
    s: &'a [u8],
    pos: usize,
    line: u32,
    depth: usize,
    max_depth: usize,
    in_for: bool,
}

impl<'a> Lexer<'a> {
    fn import(&mut self, start: usize) -> Result<Import, Error> {
        let line = self.line;
        let syntax = (
            start,
            "expected require(\"module.name\") with one literal argument",
        );
        if self.next()?.bytes != b"(" {
            return Err(syntax);
        }
        let literal = self.next()?;
        // nocite: design: both quotes must be present
        if !literal.quoted()
            || literal.bytes.len() < 2
            || literal.bytes.last() != literal.bytes.first()
            || self.next()?.bytes != b")"
        {
            return Err(syntax);
        }
        let name = literal.start + 1..literal.start + literal.bytes.len() - 1;
        if !std::str::from_utf8(&self.s[name.clone()]).is_ok_and(valid_module_name) {
            return Err((start, "invalid require module name"));
        }
        Ok(Import { start, name, line })
    }

    // Consume the second byte of a paired line break, including after
    // an escaped newline in a quoted string.
    fn newline(&mut self, first: u8) {
        if matches!(
            (first, self.s.get(self.pos)),
            (b'\r', Some(b'\n')) | (b'\n', Some(b'\r'))
        ) {
            self.pos += 1;
        }
        self.line += 1;
    }

    // Reject float-producing syntax, numeric for loops and long brackets.
    // Syntax errors inside short strings are left to Moonseed. A backslash
    // always protects at least the following byte from quote recognition.
    fn next(&mut self) -> Result<Token<'a>, Error> {
        let s = self.s;
        let long = |i| s.get(i) == Some(&b'[') && matches!(s.get(i + 1), Some(b'[' | b'='));
        while let Some(&c) = s.get(self.pos) {
            let start = self.pos;
            self.pos += 1;
            match c {
                b' ' | b'\t' | b'\x0b' | b'\x0c' => continue,
                b'\n' | b'\r' => {
                    self.newline(c);
                    continue;
                }
                b'-' if s.get(self.pos) == Some(&b'-') => {
                    self.pos += 1;
                    if long(self.pos) {
                        return Err((start, "use single-line comments"));
                    }
                    while s.get(self.pos).is_some_and(|c| !matches!(c, b'\n' | b'\r')) {
                        self.pos += 1;
                    }
                    continue;
                }
                b'"' | b'\'' => {
                    while let Some(&b) = s.get(self.pos) {
                        self.pos += 1;
                        if b == c {
                            break;
                        }
                        let b = if b == b'\\' {
                            let Some(&escaped) = s.get(self.pos) else {
                                break;
                            };
                            self.pos += 1;
                            escaped
                        } else {
                            b
                        };
                        if matches!(b, b'\n' | b'\r') {
                            self.newline(b);
                        }
                    }
                }
                b'[' if long(start) => return Err((start, "use quoted strings")),
                b'(' | b'[' | b'{' => self.depth += 1,
                b')' | b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                b'/' if s.get(self.pos) == Some(&b'/') => self.pos += 1,
                b'/' | b'^' => return Err((start, "use integer arithmetic (// for division)")),
                b':' if s.get(self.pos) == Some(&b':') => self.pos += 1,
                b'.' if s.get(self.pos) == Some(&b'.') => {
                    self.pos += 1;
                    if s.get(self.pos) == Some(&b'.') {
                        self.pos += 1;
                    }
                }
                b'.' if s.get(self.pos).is_some_and(u8::is_ascii_digit) => {
                    return Err((start, "use decimal integers"));
                }
                b'0'..=b'9' => {
                    while s.get(self.pos).is_some_and(u8::is_ascii_digit) {
                        self.pos += 1;
                    }
                    if matches!(s.get(self.pos), Some(b'.' | b'x' | b'X' | b'e' | b'E'))
                        || std::str::from_utf8(&s[start..self.pos])
                            .unwrap()
                            .parse::<i64>()
                            .is_err()
                    {
                        return Err((start, "expected a signed 64-bit decimal integer"));
                    }
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    while s
                        .get(self.pos)
                        .is_some_and(|v| v.is_ascii_alphanumeric() || *v == b'_')
                    {
                        self.pos += 1;
                    }
                    match &s[start..self.pos] {
                        b"for" => self.in_for = true,
                        b"in" => self.in_for = false,
                        b"function" | b"if" | b"do" | b"repeat" => self.depth += 1,
                        b"end" | b"until" => self.depth = self.depth.saturating_sub(1),
                        _ => {}
                    }
                }
                b'=' if self.in_for => return Err((start, "use for i in range(first, last) do")),
                _ => {}
            }
            if self.depth > self.max_depth {
                return Err((start, "Lua source nested too deeply"));
            }
            return Ok(Token {
                bytes: &s[start..self.pos],
                start,
            });
        }
        Ok(Token {
            bytes: b"",
            start: s.len(),
        })
    }
}
