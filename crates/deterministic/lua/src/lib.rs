//! The integer Lua source profile shared by maps, AI and gameplay mods.
//! Each host supplies its own isolated VM, fuel limits and capabilities.

pub mod options;

use moonseed::{CompileLimits, CompiledChunk};

/// Largest script accepted by the host and the compiler, in bytes.
pub const SOURCE_LIMIT: usize = 64 * 1024; // nocite: design: bounded Lua, Lua source budget
const CODE_LIMIT: usize = 16_384; // nocite: design: bounded Lua, Lua code budget
const DEPTH_LIMIT: usize = 32; // nocite: design: bounded Lua, bound native compiler recursion

const FUNCTION_LIMIT: usize = 128; // nocite: design: bounded Lua, functions including root
const CONSTANT_LIMIT: usize = 2048; // nocite: design: bounded Lua, byte constants

mod link;
mod tokens;

pub use link::{LinkPlan, Linked, Module, SourceMap, Unit};
use tokens::{Profile, Scan};
pub use tokens::{check_legacy_imports, valid_module_name};

/// Compile UTF-8 Lua source in the integer-only profile. The name is a
/// constant diagnostic label supplied by the host, never a file path.
pub fn compile(text: &str, name: &[u8]) -> Result<CompiledChunk, String> {
    compile_profile(text, name, Profile::Plain).map(|(chunk, _)| chunk)
}

fn compile_profile(
    text: &str,
    name: &[u8],
    profile: Profile<'_>,
) -> Result<(CompiledChunk, Scan), String> {
    let scan = tokens::check(text, profile)?;
    let limits = CompileLimits {
        max_instructions: CODE_LIMIT,
        max_constants: CONSTANT_LIMIT,
        max_functions: FUNCTION_LIMIT,
        max_source_bytes: profile.source_limit(),
    };
    let chunk = moonseed::compile_named_with_limits(text.as_bytes(), name, &limits)
        .map_err(|e| profile.diagnostic(e.line, None, &e.message))?;
    if chunk.instruction_count() > CODE_LIMIT {
        return Err("Lua source has too many instructions".into());
    }
    if chunk.prototype_count() > FUNCTION_LIMIT {
        return Err("Lua source has too many functions".into());
    }
    Ok((chunk, scan))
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
