//! Text-only compilation from bundled, local or explicitly accepted ZIP sources.
//! Saves and snapshots carry identities and state, never code.

use std::sync::{Arc, LazyLock};

pub use glasnost_lua::SOURCE_LIMIT;
use glasnost_lua::compile;
use moonseed::CompiledChunk;
use sha2::{Digest, Sha256};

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
