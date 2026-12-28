//! Text-only compilation. No executable code crosses a save or network boundary.

use std::sync::{Arc, LazyLock};

use moonseed::{CompileLimits, CompiledChunk};
use sha2::{Digest, Sha256};

/// Largest strategy file accepted by the host and the compiler, in bytes.
pub const SOURCE_LIMIT: usize = 64 * 1024; // nocite: design: own AI, Lua source budget
const CODE_LIMIT: usize = 16_384; // nocite: design: own AI, Lua code budget
const DEPTH_LIMIT: usize = 32; // nocite: design: own AI, bound native compiler recursion
// nocite: design: own AI, embedded helper source
const API: &str = include_str!("api.lua");
// nocite: design: own AI, bundled skirmish strategy
const TIDE: &str = include_str!("tide.lua");

// nocite: design: own AI, cache immutable helper bytecode
pub(super) static PRELUDE: LazyLock<CompiledChunk> =
    LazyLock::new(|| compile(API, b"=api").expect("checked Lua API"));

/// An immutable, shareable Lua strategy. A seat owns its state independently.
#[derive(Clone, Debug)]
pub struct Program {
    pub(super) chunk: Arc<CompiledChunk>,
    digest: [u8; 32], // nocite: SHA-256
}

impl Program {
    /// Compile the integer subset of Lua used by the game. Does not run the script.
    pub fn compile(source: &str) -> Result<Self, String> {
        let chunk = Arc::new(compile(source, b"=strategy")?);
        let mut hash = Sha256::new();
        hash.update(b"glasnost-lua\0");
        hash.update(super::VERSION.to_le_bytes());
        hash.update(API);
        hash.update([0]);
        hash.update(source);
        Ok(Self {
            chunk,
            digest: hash.finalize().into(),
        })
    }

    /// The script shipped with this build, also used in all network games.
    pub fn bundled() -> Self {
        // nocite: design: own AI, cache the immutable bundled program
        static PROGRAM: LazyLock<Program> =
            LazyLock::new(|| Program::compile(TIDE).expect("checked Tide strategy"));
        PROGRAM.clone()
    }

    /// Identity of the API, helpers and exact source text for compatibility checks.
    // nocite: SHA-256
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
}

fn compile(text: &str, name: &[u8]) -> Result<CompiledChunk, String> {
    if text.len() > SOURCE_LIMIT {
        return Err(format!("Lua strategy exceeds {SOURCE_LIMIT} bytes"));
    }
    check_tokens(text.as_bytes()).map_err(|(at, why)| {
        let (line, col) = moonseed::line_col(text.as_bytes(), at as u32);
        format!("Lua line {line}, column {col}: {why}")
    })?;
    // nocite: design: own AI, compile-time limits per function and per script
    let limits = CompileLimits {
        max_instructions: CODE_LIMIT,
        max_constants: 2048,
        max_functions: 128,
        max_source_bytes: SOURCE_LIMIT,
    };
    let chunk = moonseed::compile_named_with_limits(text.as_bytes(), name, &limits)
        .map_err(|e| format!("Lua line {}: {}", e.line, e.message))?;
    if chunk.instruction_count() > CODE_LIMIT {
        return Err("Lua strategy has too many instructions".into());
    }
    Ok(chunk)
}

// Moonseed accepts all Lua numerals. Exclude the syntax that can produce
// floats before compiling. There is no string arithmetic library, tonumber
// or load, and no numeric for (which can convert strings itself). Reject
// long brackets so that a comment/string can never hide code from this pass.
// The Lua compiler is still responsible for syntax and structural limits.
fn check_tokens(s: &[u8]) -> Result<(), (usize, &'static str)> {
    let long = |i| s.get(i) == Some(&b'[') && matches!(s.get(i + 1), Some(b'[' | b'='));
    let mut i = 0;
    let mut in_for = false;
    let mut depth: usize = 0;
    while let Some(&c) = s.get(i) {
        let start = i;
        i += 1;
        match c {
            b'-' if s.get(i) == Some(&b'-') => {
                i += 1;
                if long(i) {
                    return Err((start, "use single-line comments"));
                }
                while s.get(i).is_some_and(|c| !matches!(c, b'\n' | b'\r')) {
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                while let Some(&b) = s.get(i) {
                    i += 1;
                    if b == c {
                        break;
                    }
                    if b == b'\\' {
                        i += 1;
                    }
                }
            }
            b'[' if long(start) => return Err((start, "use quoted strings")),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'/' if s.get(i) == Some(&b'/') => i += 1,
            b'/' | b'^' => return Err((start, "use integer arithmetic (// for division)")),
            b'.' if s.get(i) == Some(&b'.') => {
                i += 1;
                if s.get(i) == Some(&b'.') {
                    i += 1;
                }
            }
            b'.' if s.get(i).is_some_and(u8::is_ascii_digit) => {
                return Err((start, "use decimal integers"));
            }
            b'0'..=b'9' => {
                while s.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if matches!(s.get(i), Some(b'.' | b'x' | b'X' | b'e' | b'E'))
                    || std::str::from_utf8(&s[start..i])
                        .unwrap()
                        .parse::<i64>()
                        .is_err()
                {
                    return Err((start, "expected a signed 64-bit decimal integer"));
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                while s
                    .get(i)
                    .is_some_and(|v| v.is_ascii_alphanumeric() || *v == b'_')
                {
                    i += 1;
                }
                match &s[start..i] {
                    b"for" => in_for = true,
                    b"in" => in_for = false,
                    b"function" | b"if" | b"do" | b"repeat" => depth += 1,
                    b"end" | b"until" => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            b'=' if in_for => return Err((start, "use for i in range(first, last) do")),
            _ => {}
        }
        if depth > DEPTH_LIMIT {
            return Err((start, "Lua strategy nested too deeply"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_profile() {
        for s in [
            "n=1.0",
            "n=.5",
            "n=1.",
            "n=1e2",
            "n=0X1",
            "n=9223372036854775808",
            "n=2^3",
            "n=1/2",
            "for j -- wait\r = '1', 2 do end",
            "n=[[hey]]",
            "--[==[ok]==] n=3/2",
            "-- line\rn=.3",
            "n='a\\'' .. .3",
            "n=1 // 2 / 3",
        ] {
            assert!(Program::compile(s).is_err(), "{s}");
        }
        Program::compile(
            "local a1 = 7 // 3 -- .5 /^ \nfor i in range(1,2) do a1=a1%2 end\ns='\\'/' .. \"^\"",
        )
        .unwrap();
        assert!(Program::compile(&" ".repeat(SOURCE_LIMIT + 1)).is_err());
        assert!(Program::compile(&format!("x={}1{}", "(".repeat(9000), ")".repeat(9000))).is_err());
        assert!(Program::compile(&format!("x={}true", "not ".repeat(10000))).is_err());
        assert!(Program::compile(&format!("x={}1", "1+".repeat(20000))).is_err());
    }
}
