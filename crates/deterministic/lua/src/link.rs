//! Static linking for sandboxed Lua. The package resolver supplies the
//! authorized graph. No package information or lookup API enters the VM.

use crate::compile_profile;
use crate::tokens::{PREFIX, Profile, Scan};
use moonseed::CompiledChunk;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

const MODULE_LIMIT: usize = 32; // nocite: design: per-entry closure
const AUTHORED_LIMIT: usize = 256 * 1024; // nocite: design: combined source
pub(super) const GENERATED_LIMIT: usize = 320 * 1024; // nocite: design: final compiler input

/// A standalone syntax-checked module or entry, with original import sites.
#[derive(Clone, Debug)]
pub struct Unit {
    source: Arc<str>,
    scan: Arc<Scan>,
}

impl Unit {
    /// Check the integer profile, literal import syntax and independent
    /// compilation limits. Does not resolve imports or run the unit.
    pub fn parse(source: &str) -> Result<Self, String> {
        let (_, scan) = compile_profile(source, b"=unit", Profile::Module)?;
        Ok(Self {
            source: source.into(),
            scan: Arc::new(scan),
        })
    }

    /// Reject linker-private identifiers before deferring external bindings.
    /// Plain entry points without imports never need the private namespace.
    pub fn check_linkable(&self, name: &str) -> Result<(), String> {
        if let Some(line) = self.scan.reserved {
            return Err(format!(
                "{name} line {line}: reserved Lua identifier prefix {PREFIX}"
            ));
        }
        Ok(())
    }

    /// The exact authored bytes, before replacing any import identifiers.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Logical names and one-based source lines, in source order.
    pub fn imports(&self) -> impl Iterator<Item = (&str, u32)> {
        self.scan
            .imports
            .iter()
            .map(|site| (&self.source[site.name.clone()], site.line))
    }
}

/// A reachable module in dependency-first order.
#[derive(Debug)]
pub struct Module<'a> {
    /// Owner-qualified identity for diagnostics and hashing only.
    pub name: &'a str,
    /// Independently checked source.
    pub unit: &'a Unit,
    /// Each imported name in this owner's scope maps to an earlier module.
    pub bindings: &'a BTreeMap<String, usize>,
}

/// One immutable chunk and the metadata shared by its invocations.
#[derive(Clone, Debug)]
pub struct Linked {
    /// Run once in the host's normal, fresh VM.
    pub chunk: Arc<CompiledChunk>,
    /// Loader and dependency identity, to be combined with the host API.
    pub digest: [u8; 32], // nocite: SHA-256
    /// Nonserialized diagnostic information.
    pub lines: SourceMap,
}

/// Authored line ranges within a linked chunk. Plain chunks use the empty map.
#[derive(Clone, Debug, Default)]
pub struct SourceMap(Arc<[(Range<u32>, String)]>);

impl SourceMap {
    /// Map a VM line to the original source. Wrapper lines have no author.
    pub fn location(&self, line: u32) -> Option<String> {
        let (range, name) = self.0.iter().find(|(range, _)| range.contains(&line))?;
        Some(format!("{name} line {}", line - range.start + 1))
    }
}

#[derive(Debug)]
struct Block {
    name: String,
    unit: Unit,
    // One target per call site. Repeated aliases share the same thunk.
    targets: Vec<usize>,
    thunk: String,
}

/// A checked closure whose exact generated cost can be charged before
/// emitting any chunks. The last block is always the entry.
#[derive(Clone, Debug)]
pub struct LinkPlan {
    blocks: Arc<[Block]>,
    generated_len: usize,
}

// nocite: design: per-invocation memoizer. State is independent of the value
// so false, nil and no results are cached too. A recursive callback into a
// running thunk faults without looking up any guest-replaceable global.
const MEMO: &str = "\
local function __glasnost_memo(init)
    local state, value = 0
    return function()
        if state == 1 then (nil)() end
        if state == 0 then
            state = 1
            value = init()
            state = 2
        end
        return value
    end
end
";

impl LinkPlan {
    /// Bind checked units to a nonempty, unique, dependency-first closure.
    /// The package resolver is responsible for import authorization.
    pub fn new(
        entry: &Unit,
        modules: &[Module<'_>],
        bindings: &BTreeMap<String, usize>,
    ) -> Result<Self, String> {
        if modules.is_empty() || modules.len() > MODULE_LIMIT {
            return Err(format!("expected 1 to {MODULE_LIMIT} linked Lua modules"));
        }
        let mut names = BTreeSet::new();
        let mut authored = entry.source.len();
        for module in modules {
            // nocite: design: bounded printable owner and logical name
            if module.name.is_empty()
                || module.name.len() > 128
                || !module.name.bytes().all(|c| c.is_ascii_graphic())
                || !names.insert(module.name)
            {
                return Err("invalid or duplicate Lua module identity".into());
            }
            authored = authored
                .checked_add(module.unit.source.len())
                .filter(|&n| n <= AUTHORED_LIMIT)
                .ok_or("linked Lua sources exceed 256 KiB")?;
        }

        let mut referenced = [false; MODULE_LIMIT];
        let mut blocks = Vec::with_capacity(modules.len() + 1);
        let root = Module {
            name: "entry",
            unit: entry,
            bindings,
        };
        for (index, module) in modules.iter().chain([&root]).enumerate() {
            let Module {
                name,
                unit,
                bindings,
            } = *module;
            unit.check_linkable(name)?;
            let mut targets = Vec::with_capacity(unit.scan.imports.len());
            let mut used = BTreeSet::new();
            for (alias, line) in unit.imports() {
                let Some(&target) = bindings.get(alias).filter(|&&id| id < index) else {
                    return Err(format!(
                        "{name} line {line}: unresolved or forward Lua import '{alias}'"
                    ));
                };
                used.insert(alias);
                referenced[target] = true;
                targets.push(target);
            }
            if bindings.len() != used.len() {
                return Err(format!("{name}: unused Lua module binding"));
            }
            blocks.push(Block {
                name: name.into(),
                unit: unit.clone(),
                targets,
                // Fixed-width indices keep the known byte cost stable
                // when a provider adds transitive nodes before this one.
                thunk: format!("{PREFIX}module_thunk_{index:02}"),
            });
        }
        // Every edge points backwards, so a node without incoming calls
        // is the only possible root of a disconnected component.
        if referenced[..modules.len()].contains(&false) {
            return Err("unreachable Lua module in link plan".into());
        }

        let mut plan = Self {
            blocks: blocks.into(),
            generated_len: 0,
        };
        let mut size: Option<usize> = Some(0);
        plan.fragments(|part| size = size.and_then(|n| n.checked_add(part.len())));
        plan.generated_len = size
            .filter(|&n| n <= GENERATED_LIMIT)
            .ok_or("generated Lua source exceeds 320 KiB")?;
        Ok(plan)
    }

    /// Exact byte cost of the single chunk, including all wrappers.
    pub fn generated_len(&self) -> usize {
        self.generated_len
    }

    /// Check the entire chunk's syntax and limits without returning an
    /// executable. Used for minimum-cost checks of unresolved closures.
    pub fn validate(&self) -> Result<(), String> {
        self.compile_chunk(b"=check").map(|_| ())
    }

    /// Compile without execution. The label is a fixed host diagnostic name.
    pub fn compile(&self, label: &[u8]) -> Result<Linked, String> {
        let (chunk, lines) = self.compile_chunk(label)?;
        Ok(Linked {
            chunk: Arc::new(chunk),
            digest: self.digest(),
            lines,
        })
    }

    fn compile_chunk(&self, label: &[u8]) -> Result<(CompiledChunk, SourceMap), String> {
        let mut source = String::with_capacity(self.generated_len);
        self.fragments(|part| source.push_str(part));
        debug_assert_eq!(source.len(), self.generated_len);
        let lines = self.source_map();
        let (chunk, _) = compile_profile(&source, label, Profile::Linked(&lines))?;
        Ok((chunk, lines))
    }

    // Counting and rendering take exactly the same path. Spaces keep a
    // leading/trailing CR from pairing with a wrapper LF. "return" prevents
    // the entry's opening parenthesis from continuing the last memo call.
    fn fragments(&self, mut emit: impl FnMut(&str)) {
        emit(MEMO);
        for (i, block) in self.blocks.iter().enumerate() {
            let entry = i + 1 == self.blocks.len();
            if entry {
                emit("return (function(...)\n ");
            } else {
                emit("local ");
                emit(&block.thunk);
                emit(" = __glasnost_memo(function(...)\n ");
            }
            let source = block.unit.source();
            let mut start = 0;
            for (site, &target) in block.unit.scan.imports.iter().zip(&block.targets) {
                emit(&source[start..site.start]);
                emit(&self.blocks[target].thunk);
                start = site.start + "require".len();
            }
            emit(&source[start..]);
            emit(if entry { " \nend)()\n" } else { " \nend)\n" });
        }
    }

    fn source_map(&self) -> SourceMap {
        let mut next = moonseed::line_col(MEMO.as_bytes(), MEMO.len() as u32).0;
        let mut ranges = Vec::with_capacity(self.blocks.len());
        for (i, block) in self.blocks.iter().enumerate() {
            let first = next + 1; // header line
            let end = first + block.unit.scan.lines;
            let label = if block.name == "entry" && i + 1 < self.blocks.len() {
                "module entry".to_owned()
            } else {
                block.name.clone()
            };
            ranges.push((first..end, label));
            next = end + 1; // closing line
        }
        SourceMap(ranges.into())
    }

    // nocite: design: SHA-256, fixed-width length framing. Bump the domain
    // version if the wrapper or rewriting semantics change. Hash resolved
    // identities in call order, never array indices or host paths.
    fn digest(&self) -> [u8; 32] {
        fn field(hash: &mut Sha256, text: &str) {
            hash.update((text.len() as u32).to_le_bytes());
            hash.update(text.as_bytes());
        }
        let mut hash = Sha256::new();
        hash.update(b"glasnost-lua-link-v1\0");
        hash.update((self.blocks.len() as u32).to_le_bytes());
        for block in &*self.blocks {
            field(&mut hash, &block.name);
            field(&mut hash, block.unit.source());
            hash.update((block.targets.len() as u32).to_le_bytes());
            for ((alias, _), &target) in block.unit.imports().zip(&block.targets) {
                field(&mut hash, alias);
                field(&mut hash, &self.blocks[target].name);
            }
        }
        hash.finalize().into()
    }
}

#[cfg(test)]
mod tests;
