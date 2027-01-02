//! The integer Lua source profile shared by maps, AI and gameplay mods.
//! Each host supplies its own isolated VM, fuel limits and capabilities.

pub mod options;

use moonseed::{CompileLimits, CompiledChunk};

/// Largest script accepted by the host and the compiler, in bytes.
pub const SOURCE_LIMIT: usize = 64 * 1024; // nocite: design: bounded Lua, Lua source budget
const CODE_LIMIT: usize = 16_384; // nocite: design: bounded Lua, Lua code budget
const DEPTH_LIMIT: usize = 32; // nocite: design: bounded Lua, bound native compiler recursion

/// Compile UTF-8 Lua source in the integer-only profile. The name is a
/// constant diagnostic label supplied by the host, never a file path.
pub fn compile(text: &str, name: &[u8]) -> Result<CompiledChunk, String> {
    if text.len() > SOURCE_LIMIT {
        return Err(format!("Lua source exceeds {SOURCE_LIMIT} bytes"));
    }
    check_tokens(text.as_bytes()).map_err(|(at, why)| {
        let (line, col) = moonseed::line_col(text.as_bytes(), at as u32);
        format!("Lua line {line}, column {col}: {why}")
    })?;
    // nocite: design: bounded Lua, compile-time limits per function and per script
    let limits = CompileLimits {
        max_instructions: CODE_LIMIT,
        max_constants: 2048,
        max_functions: 128,
        max_source_bytes: SOURCE_LIMIT,
    };
    let chunk = moonseed::compile_named_with_limits(text.as_bytes(), name, &limits)
        .map_err(|e| format!("Lua line {}: {}", e.line, e.message))?;
    if chunk.instruction_count() > CODE_LIMIT {
        return Err("Lua source has too many instructions".into());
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
            return Err((start, "Lua source nested too deeply"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(source: &str) -> Result<CompiledChunk, String> {
        compile(source, b"=test")
    }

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
            assert!(program(s).is_err(), "{s}");
        }
        program(
            "local a1 = 7 // 3 -- .5 /^ \nfor i in range(1,2) do a1=a1%2 end\ns='\\'/' .. \"^\"",
        )
        .unwrap();
        assert!(program(&" ".repeat(SOURCE_LIMIT + 1)).is_err());
        assert!(program(&format!("x={}1{}", "(".repeat(9000), ")".repeat(9000))).is_err());
        assert!(program(&format!("x={}true", "not ".repeat(10000))).is_err());
        assert!(program(&format!("x={}1", "1+".repeat(20000))).is_err());
    }
}
