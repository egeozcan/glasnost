//! The resolve pipeline, steps 1 to 3 of PLAN.md 4.6: a base tree, patch
//! layers merged in order (RFC 7396 merge patch), then inheritance, `null`
//! removal and set operations. Every value records the layers that set it
//! ([`Provenance`]), which `rules explain` prints.
//!
//! Inheritance (`inherits`, `^abstract` templates) and set operations
//! (`{"+": [...], "-": [...]}`) exist only in our own collections and their
//! set-like fields ([`COLLECTIONS`], [`SET_FIELDS`]). Imported INI data can
//! hold any bytes as names, including `^Foo`, `+` or `inherits`, so those
//! words mean nothing special anywhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Included, Unbounded};

use crate::jsonc::{self, Member, Node, Span, Value};

/// A path into the tree: object member names and array positions.
pub type Path = Vec<String>;

/// Top-level collections whose members are instances that may inherit.
pub const COLLECTIONS: [&str; 4] = ["objects", "weapons", "warheads", "owners"]; // nocite: our format's shape

/// Set-like fields: (collection, field). Their values accept set
/// operations.
// nocite: our format's shape
pub const SET_FIELDS: [(&str, &str); 3] = [
    ("objects", "owners"),
    ("objects", "prerequisites"),
    ("objects", "immune_to"),
];

/// What happened to a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A layer set it.
    Set,
    /// A layer removed it (`null`).
    Removed,
    /// A layer changed a set with `+`/`-`.
    SetOperation,
    /// It came from a parent instance.
    Inherited(String),
    /// The converter derived it from imported data; the detail says how.
    Imported,
}

/// One entry of a value's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// The layer (`import`, `mod 1: name`, ...).
    pub layer: String,
    /// The file, with its archive or folder when imported.
    pub file: String,
    /// 1-based line, 0 when not known.
    pub line: u32,
    /// What happened.
    pub event: Event,
    /// The value as written, or a note.
    pub detail: String,
}

/// The history of every value, by path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provenance {
    entries: BTreeMap<Path, Vec<Origin>>,
}

impl Provenance {
    /// Appends `origin` to the history of `path`.
    pub fn record(&mut self, path: Path, origin: Origin) {
        self.entries.entry(path).or_default().push(origin);
    }

    /// The history of exactly `path`.
    pub fn get(&self, path: &[String]) -> &[Origin] {
        self.entries.get(path).map_or(&[], Vec::as_slice)
    }

    /// Every recorded path at or below `prefix`, in path order.
    pub fn below<'a>(
        &'a self,
        prefix: &'a [String],
    ) -> impl Iterator<Item = (&'a Path, &'a [Origin])> {
        self.entries
            .range::<[String], _>((Included(prefix), Unbounded))
            .take_while(move |(p, _)| p.starts_with(prefix))
            .map(|(p, o)| (p, o.as_slice()))
    }

    /// Number of recorded paths.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is recorded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Each parent used to prepend its whole history, moving all previous
    /// entries again. Collect those blocks in their final order, then append
    /// each path's own history just once (#539).
    fn inherit(&mut self, to: &[String], parents: &[String]) {
        let mut inherited = BTreeMap::<Path, Vec<Origin>>::new();
        for parent in parents.iter().rev() {
            let from = [to[0].clone(), parent.clone()];
            for (path, origins) in self.below(&from) {
                let dest = to.iter().chain(&path[from.len()..]).cloned().collect();
                inherited
                    .entry(dest)
                    .or_default()
                    .extend(origins.iter().map(|o| Origin {
                        layer: o.layer.clone(),
                        file: o.file.clone(),
                        line: o.line,
                        event: Event::Inherited(parent.clone()),
                        detail: o.detail.clone(),
                    }));
            }
        }
        for (path, mut history) in inherited {
            let own = self.entries.entry(path).or_default();
            history.append(own);
            *own = history;
        }
    }
}

/// One patch layer's text.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    /// Layer label.
    pub layer: &'a str,
    /// File name.
    pub file: &'a str,
    /// JSONC text.
    pub text: &'a str,
}

/// A resolve error with its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveError {
    /// File.
    pub file: String,
    /// 1-based line (0 when not known).
    pub line: usize,
    /// 1-based column (0 when not known).
    pub column: usize,
    /// What went wrong.
    pub message: String,
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.file, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ResolveError {}

fn empty_object() -> Node {
    Node {
        value: Value::Object(Vec::new()),
        span: Span::default(),
    }
}

fn is_set_field(path: &[String]) -> bool {
    // nocite: collection, instance, field
    path.len() == 3
        && SET_FIELDS
            .iter()
            .any(|(c, f)| path[0] == *c && path[2] == *f)
}

/// A set operation: items to remove, then items to add.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SetOp {
    add: Vec<String>,
    remove: Vec<String>,
}

impl SetOp {
    /// Reads `{"+": [...], "-": [...]}`; `None` if `node` is not one.
    fn read(node: &Node) -> Option<Self> {
        let members = node.members()?;
        let mut op = Self::default();
        for m in members {
            let list = match &m.value.value {
                Value::Array(items) => items
                    .iter()
                    .map(|i| i.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()?,
                _ => return None,
            };
            match m.key.as_str() {
                "+" => op.add = list,
                "-" => op.remove = list,
                _ => return None,
            }
        }
        Some(op)
    }

    fn to_node(&self) -> Node {
        let list = |v: &[String]| Node {
            value: Value::Array(
                v.iter()
                    .map(|s| Node {
                        value: Value::String(s.clone()),
                        span: Span::default(),
                    })
                    .collect(),
            ),
            span: Span::default(),
        };
        Node {
            value: Value::Object(vec![
                Member {
                    key: "+".into(),
                    key_span: Span::default(),
                    value: list(&self.add),
                },
                Member {
                    key: "-".into(),
                    key_span: Span::default(),
                    value: list(&self.remove),
                },
            ]),
            span: Span::default(),
        }
    }

    /// This operation followed by `next`.
    fn then(&self, next: &SetOp) -> SetOp {
        let mut remove = self.remove.clone();
        for r in &next.remove {
            if !remove.contains(r) {
                remove.push(r.clone());
            }
        }
        let mut add: Vec<String> = self
            .add
            .iter()
            .filter(|a| !next.remove.contains(a))
            .cloned()
            .collect();
        for a in &next.add {
            if !add.contains(a) {
                add.push(a.clone());
            }
        }
        SetOp { add, remove }
    }

    /// Applies the operation to a list of strings, keeping order.
    fn apply(&self, base: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for b in base {
            if !self.remove.contains(b) && !out.contains(b) {
                out.push(b.clone());
            }
        }
        for a in &self.add {
            if !out.contains(a) {
                out.push(a.clone());
            }
        }
        out
    }
}

fn string_list(node: &Node) -> Option<Vec<String>> {
    match &node.value {
        Value::Array(items) => items
            .iter()
            .map(|i| i.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}

fn list_node(items: &[String]) -> Node {
    Node {
        value: Value::Array(
            items
                .iter()
                .map(|s| Node {
                    value: Value::String(s.clone()),
                    span: Span::default(),
                })
                .collect(),
        ),
        span: Span::default(),
    }
}

/// Builds a resolved tree from a base and patch layers.
#[derive(Clone, Debug)]
pub struct Resolver {
    root: Node,
    provenance: Provenance,
}

impl Default for Resolver {
    fn default() -> Self {
        Self {
            root: empty_object(),
            provenance: Provenance::default(),
        }
    }
}

struct Ctx<'a> {
    src: &'a Source<'a>,
    provenance: &'a mut Provenance,
    /// Byte offsets of the source's line feeds, in order, built once per
    /// applied source: an origin's line is found by a binary search instead
    /// of a scan of the text from its start.
    line_feeds: Vec<usize>,
}

impl Ctx<'_> {
    /// The line of `offset`, as [`jsonc::line_col`] gives it: one plus the
    /// number of line feeds before it.
    fn line(&self, offset: usize) -> usize {
        self.line_feeds.partition_point(|&p| p < offset) + 1
    }

    fn origin(&self, span: Span, event: Event, detail: String) -> Origin {
        let line = self.line(span.start);
        Origin {
            layer: self.src.layer.to_owned(),
            file: self.src.file.to_owned(),
            line: u32::try_from(line).unwrap_or(u32::MAX),
            event,
            detail,
        }
    }

    // Clearing an object also removes each of its fields. Record this
    // before replacing it, even if a later patch restores some fields.
    fn record_removal(&mut self, prior: Option<&Node>, path: &mut Path, span: Span) {
        let o = self.origin(span, Event::Removed, "null".into());
        self.provenance.record(path.clone(), o);
        if let Some(members) = prior.and_then(Node::members) {
            for member in members {
                if !matches!(member.value.value, Value::Null) {
                    path.push(member.key.clone());
                    self.record_removal(Some(&member.value), path, span);
                    path.pop();
                }
            }
        }
    }

    /// Records `Set` for every leaf of `node` at `path`.
    fn record_leaves(&mut self, node: &Node, path: &mut Path) {
        match &node.value {
            Value::Object(members) if !members.is_empty() => {
                for m in members {
                    path.push(m.key.clone());
                    self.record_leaves(&m.value, path);
                    path.pop();
                }
            }
            _ => {
                let o = self.origin(node.span, Event::Set, render_value(node));
                self.provenance.record(path.clone(), o);
            }
        }
    }
}

/// Render leaves as JSON for histories. Summarize whole sections only.
pub fn render_value(node: &Node) -> String {
    match &node.value {
        Value::Object(members) => format!("{{{} members}}", members.len()),
        _ => jsonc::inline(node),
    }
}

impl Resolver {
    /// Starts from an already built tree (the converter's output) and its
    /// history.
    pub fn with_base(base: Node, provenance: Provenance) -> Self {
        Self {
            root: base,
            provenance,
        }
    }

    /// The tree so far.
    pub fn tree(&self) -> &Node {
        &self.root
    }

    /// Parses `src` and merges it as the next layer.
    pub fn apply(&mut self, src: &Source) -> Result<(), ResolveError> {
        let node = jsonc::parse(src.text).map_err(|e| {
            let (line, column) = jsonc::line_col(src.text, e.span.start);
            ResolveError {
                file: src.file.to_owned(),
                line,
                column,
                message: e.to_string(),
            }
        })?;
        self.apply_node(&node, src)
    }

    /// Merges an already parsed layer.
    pub fn apply_node(&mut self, node: &Node, src: &Source) -> Result<(), ResolveError> {
        if !matches!(node.value, Value::Object(_)) {
            let (line, column) = jsonc::line_col(src.text, node.span.start);
            return Err(ResolveError {
                file: src.file.to_owned(),
                line,
                column,
                message: "a layer must be an object".into(),
            });
        }
        let mut ctx = Ctx {
            src,
            provenance: &mut self.provenance,
            line_feeds: src
                .text
                .bytes()
                .enumerate()
                .filter_map(|(i, b)| (b == b'\n').then_some(i))
                .collect(),
        };
        merge(&mut self.root, node, &mut Vec::new(), &mut ctx);
        Ok(())
    }

    /// Steps 3 of the pipeline: inheritance, set operations, abstract
    /// templates and `null` tombstones. Returns the resolved tree and the
    /// history, or every error found.
    pub fn finish(mut self) -> Result<(Node, Provenance), Vec<ResolveError>> {
        let mut errors = Vec::new();
        if let Value::Object(members) = &mut self.root.value {
            for m in members.iter_mut() {
                if COLLECTIONS.contains(&m.key.as_str()) {
                    inherit_collection(&m.key, &mut m.value, &mut self.provenance, &mut errors);
                }
            }
        }
        finalize(&mut self.root, &mut Vec::new());
        if errors.is_empty() {
            Ok((self.root, self.provenance))
        } else {
            Err(errors)
        }
    }
}

/// RFC 7396 merge of `patch` into `target`, keeping `null` as a tombstone
/// (removed in [`finalize`], after inheritance) and applying set operations
/// at set-like fields.
fn merge(target: &mut Node, patch: &Node, path: &mut Path, ctx: &mut Ctx) {
    if is_set_field(path)
        && let Some(op) = SetOp::read(patch)
    {
        let o = ctx.origin(patch.span, Event::SetOperation, render_value(patch));
        ctx.provenance.record(path.clone(), o);
        let merged = match (string_list(target), SetOp::read(target)) {
            (Some(list), _) => list_node(&op.apply(&list)),
            (None, Some(earlier)) => earlier.then(&op).to_node(),
            _ => op.to_node(),
        };
        *target = merged;
        return;
    }
    let (Value::Object(patch_members), Value::Object(target_members)) =
        (&patch.value, &target.value)
    else {
        // Anything but object-into-object replaces.
        *target = patch.clone();
        ctx.record_leaves(patch, path);
        return;
    };
    let mut at = KeyIndex::of(target_members, patch_members.iter());
    for pm in patch_members {
        path.push(pm.key.clone());
        let Value::Object(target_members) = &mut target.value else {
            break;
        };
        let existing = at.find(target_members, &pm.key);
        if matches!(pm.value.value, Value::Null) {
            ctx.record_removal(
                existing.map(|i| &target_members[i].value),
                path,
                pm.value.span,
            );
        }
        match existing {
            Some(i) if matches!(pm.value.value, Value::Null) => {
                target_members[i].value = pm.value.clone();
            }
            Some(i) => merge(&mut target_members[i].value, &pm.value, path, ctx),
            None => {
                let mut fresh = Member {
                    key: pm.key.clone(),
                    key_span: pm.key_span,
                    value: empty_object(),
                };
                if matches!(pm.value.value, Value::Object(_)) && !is_set_field(path) {
                    merge(&mut fresh.value, &pm.value, path, ctx);
                } else if is_set_field(path) && SetOp::read(&pm.value).is_some() {
                    fresh.value = Node {
                        value: Value::Null,
                        span: Span::default(),
                    };
                    merge(&mut fresh.value, &pm.value, path, ctx);
                } else {
                    fresh.value = pm.value.clone();
                    if !matches!(pm.value.value, Value::Null) {
                        ctx.record_leaves(&pm.value, path);
                    }
                }
                at.pushed(&pm.key, target_members.len());
                target_members.push(fresh);
            }
        }
        path.pop();
    }
}

/// Merges an instance's own data over its inherited base: own members win,
/// objects merge member by member, set operations apply to the base's
/// list, `null` removes.
fn overlay(base: &mut Node, own: &Node, path: &mut Path) {
    if is_set_field(path)
        && let Some(op) = SetOp::read(own)
    {
        let list = string_list(base).unwrap_or_default();
        *base = list_node(&op.apply(&list));
        return;
    }
    let (Value::Object(own_members), Value::Object(base_members)) = (&own.value, &mut base.value)
    else {
        *base = own.clone();
        return;
    };
    overlay_members(base_members, own_members.iter(), path);
}

fn overlay_members<'a>(
    base_members: &mut Vec<Member>,
    own_members: impl Iterator<Item = &'a Member> + Clone,
    path: &mut Path,
) {
    let mut at = KeyIndex::of(base_members, own_members.clone());
    // Many parents can add one field each to the same nested object.
    // Keep those overlays in encounter order by destination slot, so the
    // nested object also gets one index and one compaction pass (#539).
    let mut nested = BTreeMap::<usize, Vec<&[Member]>>::new();
    // design: perf (#539) a member `null` removes is marked here and all are dropped in one pass at the end, in order, as removing each at once left them
    let mut gone: Vec<bool> = vec![false; base_members.len()];
    for om in own_members {
        path.push(om.key.clone());
        match at.find_live(base_members, &gone, &om.key) {
            Some(i) if matches!(om.value.value, Value::Null) => {
                nested.remove(&i);
                gone[i] = true;
                at.removed(&om.key, i);
            }
            Some(i) => {
                let base = &mut base_members[i].value;
                if matches!(at, KeyIndex::Indexed { .. })
                    && let (Value::Object(_), Value::Object(fields)) =
                        (&base.value, &om.value.value)
                    && !is_set_field(path)
                {
                    nested.entry(i).or_default().push(fields);
                } else {
                    // Replacement discards any pending object fields. Set
                    // operations always run immediately against the list.
                    nested.remove(&i);
                    overlay(base, &om.value, path);
                }
            }
            None if matches!(om.value.value, Value::Null) => {}
            // nocite: our own rules format (PLAN.md 4.6, #328): a new member is overlaid on nothing, so a set operation becomes its list before heirs see it
            None => {
                let mut value = empty_object();
                overlay(&mut value, &om.value, path);
                value.span = om.value.span;
                at.pushed(&om.key, base_members.len());
                gone.push(false);
                base_members.push(Member {
                    key: om.key.clone(),
                    key_span: om.key_span,
                    value,
                });
            }
        }
        path.pop();
    }
    for (i, layers) in nested {
        let member = &mut base_members[i];
        if let Value::Object(fields) = &mut member.value.value {
            path.push(member.key.clone());
            overlay_members(fields, layers.iter().copied().flatten(), path);
            path.pop();
        }
    }
    if gone.contains(&true) {
        let mut i = 0;
        base_members.retain(|_| {
            i += 1;
            !gone[i - 1]
        });
    }
}

/// Where each key stands among an object's members, the first of equal
/// keys, as a scan from the front finds it.
// design: perf (#539) an index for large merges, where a scan per incoming member was quadratic; small objects are scanned as before
enum KeyIndex {
    Scan,
    Indexed {
        first: BTreeMap<String, usize>,
        // Only programmatically built objects can have duplicate keys.
        next: BTreeMap<usize, usize>,
    },
}

impl KeyIndex {
    fn of<'a>(members: &[Member], incoming: impl Iterator<Item = &'a Member>) -> Self {
        // Even an empty target can grow by one member per lookup. Only
        // look ahead as far as the threshold in a chain of parent fields.
        if incoming.take(jsonc::INDEX_FROM).count() < jsonc::INDEX_FROM {
            return Self::Scan;
        }
        let mut first = BTreeMap::new();
        let mut next = BTreeMap::new();
        for (i, m) in members.iter().enumerate().rev() {
            if let Some(later) = first.insert(m.key.clone(), i) {
                next.insert(i, later);
            }
        }
        Self::Indexed { first, next }
    }

    /// The first member with `key`.
    fn find(&self, members: &[Member], key: &str) -> Option<usize> {
        match self {
            Self::Indexed { first, .. } => first.get(key).copied(),
            Self::Scan => members.iter().position(|m| m.key == key),
        }
    }

    /// The first member with `key` not marked `gone`.
    fn find_live(&self, members: &[Member], gone: &[bool], key: &str) -> Option<usize> {
        match self {
            Self::Indexed { first, .. } => first.get(key).copied(),
            Self::Scan => members
                .iter()
                .zip(gone)
                .position(|(m, &g)| !g && m.key == key),
        }
    }

    /// A member was appended at `i`.
    fn pushed(&mut self, key: &str, i: usize) {
        if let Self::Indexed { first, .. } = self {
            first.insert(key.to_owned(), i);
        }
    }

    /// Member `i` was marked gone: its key now names the next live member
    /// with that key, if any.
    fn removed(&mut self, key: &str, i: usize) {
        if let Self::Indexed { first, next } = self {
            if let Some(j) = next.remove(&i) {
                first.insert(key.to_owned(), j);
            } else {
                first.remove(key);
            }
        }
    }
}

fn inherit_collection(
    collection: &str,
    node: &mut Node,
    provenance: &mut Provenance,
    errors: &mut Vec<ResolveError>,
) {
    let Value::Object(members) = &node.value else {
        return;
    };
    let ids: Vec<String> = members.iter().map(|m| m.key.clone()).collect();
    // design: perf (#539) each instance is found by key through an index (the first of equal keys, as `Node::get` finds it), not a scan of the collection
    let mut by_key: BTreeMap<&str, &Node> = BTreeMap::new();
    for m in members {
        by_key.entry(m.key.as_str()).or_insert(&m.value);
    }
    let mut done: BTreeMap<String, Node> = BTreeMap::new();
    for id in &ids {
        let mut visiting = Vec::new();
        resolve_instance(
            collection,
            id,
            &by_key,
            &mut done,
            &mut visiting,
            provenance,
            errors,
        );
    }
    // Abstract templates exist only to be inherited from.
    // design: perf (#539) each resolved instance is moved out, not copied, when no id is named twice (else copied, as before)
    let unique = by_key.len() == ids.len();
    let resolved: Vec<Member> = ids
        .iter()
        .filter(|id| !id.starts_with('^'))
        .filter_map(|id| {
            let value = if unique {
                done.remove(id)?
            } else {
                done.get(id)?.clone()
            };
            Some(Member {
                key: id.clone(),
                key_span: Span::default(),
                value,
            })
        })
        .collect();
    node.value = Value::Object(resolved);
}

fn error(message: String) -> ResolveError {
    ResolveError {
        file: String::new(),
        line: 0,
        column: 0,
        message,
    }
}

fn resolve_instance(
    collection: &str,
    id: &str,
    node: &BTreeMap<&str, &Node>,
    done: &mut BTreeMap<String, Node>,
    visiting: &mut Vec<String>,
    provenance: &mut Provenance,
    errors: &mut Vec<ResolveError>,
) {
    // design: perf (#539) the answer is left in `done` for the caller to read, not copied out
    if done.contains_key(id) {
        return;
    }
    if visiting.iter().any(|v| v == id) {
        errors.push(error(format!(
            "{collection}: inheritance cycle {} -> {id}",
            visiting.join(" -> ")
        )));
        return;
    }
    let Some(&own) = node.get(id) else {
        return;
    };
    visiting.push(id.to_owned());
    // nocite: our own rules format (PLAN.md 4.6: `null` removes a key; a removed `inherits` names no parents)
    let parents = match own.get("inherits") {
        None => Vec::new(),
        Some(p) if matches!(p.value, Value::Null) => Vec::new(),
        Some(p) => string_list(p).unwrap_or_else(|| {
            errors.push(error(format!(
                "{collection}.{id}: inherits must be a list of names"
            )));
            Vec::new()
        }),
    };
    for parent in &parents {
        match node.get(parent.as_str()).map(|p| &p.value) {
            None => {
                errors.push(error(format!(
                    "{collection}.{id}: unknown parent {parent:?}"
                )));
                continue;
            }
            // nocite: our own rules format (PLAN.md 4.6): a parent removed by a layer's `null` is not there to inherit from (#330)
            Some(Value::Null) => {
                errors.push(error(format!(
                    "{collection}.{id}: parent {parent:?} was removed by a layer"
                )));
                continue;
            }
            Some(Value::Object(_)) => {}
            // nocite: our own rules format (PLAN.md 4.6): an instance is an object (#330)
            Some(_) => {
                errors.push(error(format!(
                    "{collection}.{id}: parent {parent:?} is not an object"
                )));
                continue;
            }
        }
        resolve_instance(collection, parent, node, done, visiting, provenance, errors);
    }
    visiting.pop();

    // On failure only diagnostics escape. Still memoize the visit so a
    // later reference does not repeat those diagnostics.
    let mut base = empty_object();
    if errors.is_empty() {
        if let Some(fields) = own.members() {
            let mut path = vec![collection.to_owned(), id.to_owned()];
            provenance.inherit(&path, &parents);
            // Resolve parents first, then overlay their fields in list order
            // and our own last. Many small parents share one index (#539).
            let inherited = parents
                .iter()
                .filter_map(|p| done.get(p)?.members())
                .flatten();
            let own = fields.iter().filter(|m| m.key != "inherits");
            let mut members = Vec::new();
            overlay_members(&mut members, inherited.chain(own), &mut path);
            base.value = Value::Object(members);
        } else {
            base = own.clone();
        }
    }
    done.insert(id.to_owned(), base);
}

/// Removes `null` tombstones and turns leftover set operations into lists.
fn finalize(node: &mut Node, path: &mut Path) {
    if is_set_field(path)
        && let Some(op) = SetOp::read(node)
    {
        *node = list_node(&op.apply(&[]));
        return;
    }
    match &mut node.value {
        Value::Object(members) => {
            members.retain(|m| !matches!(m.value.value, Value::Null));
            for m in members.iter_mut() {
                path.push(m.key.clone());
                finalize(&mut m.value, path);
                path.pop();
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter_mut().enumerate() {
                path.push(i.to_string());
                finalize(item, path);
                path.pop();
            }
        }
        _ => {}
    }
}

/// Keys of `node` if it is an object.
pub fn keys(node: &Node) -> BTreeSet<String> {
    node.members()
        .map(|m| m.iter().map(|x| x.key.clone()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(layers: &[&str]) -> (Node, Provenance) {
        let mut r = Resolver::default();
        for (i, text) in layers.iter().enumerate() {
            let file = format!("layer{i}.jsonc");
            r.apply(&Source {
                layer: "test",
                file: &file,
                text,
            })
            .unwrap();
        }
        r.finish().unwrap()
    }

    fn at<'a>(n: &'a Node, path: &[&str]) -> Option<&'a Node> {
        path.iter().try_fold(n, |n, k| n.get(k))
    }

    /// #539: with members enough for the key index on both sides, a patch
    /// layer and an inheritance with removals and new keys keep the order
    /// a scan gave: kept members where they stood, new ones appended.
    // nocite: our own rules format (PLAN.md 4.6: merge, inheritance, `null` removes)
    #[test]
    fn large_objects_keep_member_order() {
        let keys = |p: &str, r: std::ops::Range<usize>| -> Vec<String> {
            r.map(|i| format!("{p}{i:02}")).collect()
        };
        let obj = |members: &[(String, String)]| -> String {
            let body: Vec<String> = members
                .iter()
                .map(|(k, v)| format!("\"{k}\": {v}"))
                .collect();
            format!("{{{}}}", body.join(", "))
        };
        let parent: Vec<(String, String)> = keys("k", 0..20)
            .into_iter()
            .map(|k| (k, "1".into()))
            .collect();
        let mut own: Vec<(String, String)> = vec![("inherits".into(), "[\"^p\"]".into())];
        own.push(("k03".into(), "null".into()));
        own.push(("k05".into(), "2".into()));
        own.push(("k17".into(), "null".into()));
        own.extend(keys("n", 0..20).into_iter().map(|k| (k, "3".into())));
        // The patch: changes to old keys, then new keys, interleaved.
        let mut patch: Vec<(String, String)> = Vec::new();
        for i in 0..20 {
            patch.push((format!("n{i:02}"), "4".into()));
            patch.push((format!("m{i:02}"), "5".into()));
        }
        let base = format!(
            "{{\"objects\": {{\"^p\": {}, \"c\": {}}}}}",
            obj(&parent),
            obj(&own)
        );
        let layer = format!("{{\"objects\": {{\"c\": {}}}}}", obj(&patch));
        let (t, _) = resolve(&[&base, &layer]);
        let c = at(&t, &["objects", "c"]).unwrap();
        let mut want: Vec<String> = keys("k", 0..20)
            .into_iter()
            .filter(|k| k != "k03" && k != "k17")
            .collect();
        want.extend(keys("n", 0..20));
        want.extend(keys("m", 0..20));
        let got: Vec<String> = c.members().unwrap().iter().map(|m| m.key.clone()).collect();
        assert_eq!(got, want);
        assert_eq!(render_value(at(c, &["k05"]).unwrap()), "2");
        assert_eq!(render_value(at(c, &["n07"]).unwrap()), "4");
    }

    /// Programmatically built nodes can repeat keys. Applying one member
    /// at a time always takes the scan path and removes tombstones at once.
    // nocite: our own rules format (PLAN.md 4.6, #539)
    #[test]
    fn wide_merges_and_overlays_match_one_member_at_a_time() {
        let fields = (0..64).map(|i| (format!("f{i}"), jsonc::integer(i)));
        let duplicate = |value| ("dup".to_owned(), jsonc::integer(value));
        let remove = || ("dup".to_owned(), jsonc::parse("null").unwrap());
        let full = jsonc::object(
            [duplicate(1)]
                .into_iter()
                .chain(fields)
                .chain([duplicate(2)]),
        );
        let mut once = full.clone();
        let single_removal = jsonc::object(
            [remove()]
                .into_iter()
                .chain((0..64).map(|i| (format!("f{i}"), jsonc::integer(i)))),
        );
        overlay(&mut once, &single_removal, &mut Vec::new());
        assert_eq!(once.get("dup"), Some(&jsonc::integer(2)));
        assert_eq!(once.members().unwrap().last().unwrap().key, "dup");
        let incoming = jsonc::object(
            [remove(), duplicate(3), remove(), remove(), duplicate(4)]
                .into_iter()
                .chain((0..64).rev().map(|i| {
                    let value = if i % 2 == 0 {
                        jsonc::parse("null").unwrap()
                    } else {
                        jsonc::integer(i + 1)
                    };
                    (format!("f{i}"), value)
                })),
        );
        let src = Source {
            layer: "test",
            file: "layer",
            text: "",
        };
        for base in [empty_object(), jsonc::parse(r#"{"f3":0}"#).unwrap(), full] {
            let mut merged = Resolver::with_base(base.clone(), Provenance::default());
            let mut scanned = merged.clone();
            let mut overlaid = base.clone();
            let mut expected = base;
            merged.apply_node(&incoming, &src).unwrap();
            overlay(&mut overlaid, &incoming, &mut Vec::new());
            for m in incoming.members().unwrap() {
                let one = jsonc::object([(m.key.clone(), m.value.clone())]);
                scanned.apply_node(&one, &src).unwrap();
                overlay(&mut expected, &one, &mut Vec::new());
            }
            assert_eq!(merged.finish(), scanned.finish());
            assert_eq!(overlaid, expected);
        }
    }

    // nocite: our own rules format (PLAN.md 4.6, #539)
    #[test]
    fn nested_overlays_preserve_order_and_drop_superseded_fields() {
        let mut layer = String::from(r#"{"objects":{"#);
        for i in 0..32 {
            let reset = match i {
                0..16 => r#"{"early":true}"#,
                16 => "0",
                _ => r#"{"late":true}"#,
            };
            layer.push_str(&format!(
                r#""^p{i}":{{"nested":{{"f{i}":{i},"shared":{i}}},"reset":{reset},"owners":["o{i}"]}},"#
            ));
        }
        layer.push_str(r#""child":{"nested":{"f0":null},"owners":{"+":["last"]},"inherits":["#);
        for i in 0..32 {
            layer.push_str(&format!(r#""^p{i}","#));
        }
        layer.push_str("]}}}");
        let (tree, _) = resolve(&[&layer]);
        let child = at(&tree, &["objects", "child"]).unwrap();
        assert!(at(child, &["reset", "early"]).is_none());
        assert!(at(child, &["reset", "late"]).is_some());
        let nested = child.get("nested").unwrap();
        assert_eq!(nested.members().unwrap().len(), 32);
        assert_eq!(nested.members().unwrap()[0].key, "shared");
        assert_eq!(render_value(nested.get("shared").unwrap()), "31");
        assert!(nested.get("f0").is_none());
        assert_eq!(
            render_value(child.get("owners").unwrap()),
            r#"["o31", "last"]"#
        );
    }

    // nocite: our own rules format (PLAN.md 4.6, #539)
    #[test]
    fn repeated_instance_ids_keep_the_first_definition_in_each_position() {
        let objects = jsonc::object([
            ("a".into(), jsonc::parse(r#"{"cost":3}"#).unwrap()),
            ("b".into(), jsonc::parse(r#"{"inherits":["a"]}"#).unwrap()),
            ("a".into(), jsonc::parse(r#"{"cost":9}"#).unwrap()),
        ]);
        let base = jsonc::object([("objects".into(), objects)]);
        let (tree, _) = Resolver::with_base(base, Provenance::default())
            .finish()
            .unwrap();
        let objects = tree.get("objects").unwrap().members().unwrap();
        assert_eq!(
            objects.iter().map(|m| &m.key).collect::<Vec<_>>(),
            ["a", "b", "a"]
        );
        for m in objects {
            assert_eq!(render_value(m.value.get("cost").unwrap()), "3");
        }
    }

    // nocite: our own rules format (PLAN.md 4.6, #539)
    #[test]
    fn inherited_history_prepends_each_parent_as_a_block() {
        let (tree, history) = resolve(&[
            r#"{"objects":{
                "child":{"inherits":["^a","^a","^b"],"cost":4},
                "^a":{"inherits":["^grand"],"cost":2},
                "^grand":{"cost":1},
                "^b":{"cost":3}
            }}"#,
            r#"{"objects":{"^a":{"cost":5},"child":{"cost":null}}}"#,
        ]);
        assert!(at(&tree, &["objects", "child", "cost"]).is_none());
        let path = ["objects".into(), "child".into(), "cost".into()];
        let got: Vec<_> = history
            .get(&path)
            .iter()
            .map(|o| (o.event.clone(), o.detail.as_str(), o.line, o.file.as_str()))
            .collect();
        let a = Event::Inherited("^a".into());
        assert_eq!(
            got,
            [
                (Event::Inherited("^b".into()), "3", 5, "layer0.jsonc"),
                (a.clone(), "1", 4, "layer0.jsonc"),
                (a.clone(), "2", 3, "layer0.jsonc"),
                (a.clone(), "5", 1, "layer1.jsonc"),
                (a.clone(), "1", 4, "layer0.jsonc"),
                (a.clone(), "2", 3, "layer0.jsonc"),
                (a, "5", 1, "layer1.jsonc"),
                (Event::Set, "4", 2, "layer0.jsonc"),
                (Event::Removed, "null", 1, "layer1.jsonc"),
            ]
        );
    }

    #[test]
    fn merge_patch_and_null() {
        let (t, p) = resolve(&[
            r#"{"globals": {"economy": {"a": 1, "b": 2}}, "x": [1, 2]}"#,
            "{\"globals\": {\"economy\": {\"a\": 5, \"b\": null}}, \"x\": [3]}",
        ]);
        assert_eq!(
            render_value(at(&t, &["globals", "economy", "a"]).unwrap()),
            "5"
        );
        assert!(at(&t, &["globals", "economy", "b"]).is_none());
        assert_eq!(render_value(at(&t, &["x"]).unwrap()), "[3]");
        let h = p.get(&["globals".into(), "economy".into(), "a".into()]);
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].line, h[1].file.as_str()), (1, "layer1.jsonc"));
    }

    #[test]
    fn inheritance_sets_and_abstract_templates() {
        let (t, p) = resolve(&[
            r#"{"objects": {
                "^base": {"speed": 9, "owners": ["a"], "armament": {"primary": {"weapon": "w"}}},
                "child": {"inherits": ["^base"], "cost": 3, "owners": {"+": ["b"]}},
                "grand": {"inherits": ["child"], "armament": null, "owners": {"-": ["a"]}}
            }}"#,
            r#"{"objects": {"child": {"owners": {"+": ["c"]}}}}"#,
        ]);
        assert!(at(&t, &["objects", "^base"]).is_none());
        assert_eq!(
            render_value(at(&t, &["objects", "child", "speed"]).unwrap()),
            "9"
        );
        assert_eq!(
            render_value(at(&t, &["objects", "child", "owners"]).unwrap()),
            r#"["a", "b", "c"]"#
        );
        assert_eq!(
            render_value(at(&t, &["objects", "grand", "owners"]).unwrap()),
            r#"["b", "c"]"#
        );
        assert!(at(&t, &["objects", "grand", "armament"]).is_none());
        assert!(at(&t, &["objects", "child", "inherits"]).is_none());
        let h = p.get(&["objects".into(), "child".into(), "speed".into()]);
        assert_eq!(h[0].event, Event::Inherited("^base".into()));
    }

    // nocite: our own rules format (PLAN.md 4.6, #539)
    #[test]
    fn parent_errors_keep_traversal_order_without_repeating_failed_visits() {
        let mut r = Resolver::default();
        r.apply(&Source {
            layer: "t",
            file: "f",
            text: r#"{"objects":{
                "a":{"inherits":["b","missing"]},
                "b":{"inherits":["a"]},
                "c":{"inherits":["a","zz"]}
            }}"#,
        })
        .unwrap();
        let errors = r.finish().unwrap_err();
        assert_eq!(
            errors,
            [
                error("objects: inheritance cycle a -> b -> a".into()),
                error(r#"objects.a: unknown parent "missing""#.into()),
                error(r#"objects.c: unknown parent "zz""#.into()),
            ]
        );
    }

    /// Imported names are bytes: `^`, `+`, `-` and `inherits` mean nothing there.
    #[test]
    fn imported_data_is_left_alone() {
        let (t, _) = resolve(&[
            r#"{"types": {"buildings": {"^Odd": {"ini": {"+": "1", "-": "2", "inherits": "x"}}}},
                "ini_globals": {"^Sec": {"inherits": "y"}}}"#,
            r#"{"types": {"buildings": {"^Odd": {"ini": {"+": "3"}}}}}"#,
        ]);
        let ini = at(&t, &["types", "buildings", "^Odd", "ini"]).unwrap();
        assert_eq!(render_value(ini.get("+").unwrap()), "\"3\"");
        assert_eq!(render_value(ini.get("-").unwrap()), "\"2\"");
        assert_eq!(render_value(ini.get("inherits").unwrap()), "\"x\"");
        assert!(at(&t, &["ini_globals", "^Sec", "inherits"]).is_some());
    }

    #[test]
    fn set_operation_composition() {
        let a = SetOp {
            add: vec!["x".into()],
            remove: vec!["y".into()],
        };
        let b = SetOp {
            add: vec!["y".into()],
            remove: vec!["x".into()],
        };
        let ab = a.then(&b);
        let base = vec!["x".into(), "y".into(), "z".into()];
        assert_eq!(ab.apply(&base), b.apply(&a.apply(&base)));
    }
}
