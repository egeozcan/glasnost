//! Text-only compilation from bundled, local or explicitly accepted ZIP sources.
//! Saves and snapshots carry identities and state, never code.

use std::sync::{Arc, LazyLock};

pub use glasnost_lua::SOURCE_LIMIT;
use glasnost_lua::compile;
use moonseed::CompiledChunk;
use sha2::Digest;

use crate::lua_host::{Locations, Source};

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
    pub(crate) lines: Locations,
    digest: [u8; 32], // nocite: SHA-256
}

impl Program {
    /// Compile the integer subset of Lua used by the game. Does not run the script.
    pub fn compile(source: &str) -> Result<Self, String> {
        Self::compile_source(Source::Plain(source))
    }

    /// Compile one strategy and its resolved modules without executing them.
    pub fn compile_linked(plan: &glasnost_lua::LinkPlan) -> Result<Self, String> {
        Self::compile_source(Source::Linked(plan))
    }

    fn compile_source(source: Source<'_>) -> Result<Self, String> {
        let mut hash = source.hasher();
        hash.update(b"glasnost-lua\0");
        hash.update(super::VERSION.to_le_bytes());
        hash.update(API);
        hash.update([0]);
        let (chunk, lines) = source.compile(b"=strategy", &mut hash)?;
        Ok(Self {
            chunk,
            lines,
            digest: hash.finalize().into(),
        })
    }

    /// The script shipped with this build, also used by ordinary network games.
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
