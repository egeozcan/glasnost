//! The importer's input files (S-0005 Import mapping): which copy is used,
//! the databases the game cannot start without, and the integrity digest
//! of the language rules file (S-0005 claims 16, 21 and 21b; S-0006 claim
//! 12).

use std::borrow::Borrow;

use base64::Engine as _;
use glasnost_ini::value::{self, COMMON_TEXT_LIMIT};
use glasnost_ini::{Document, Quirks, Warning as IniWarning};
use glasnost_vfs::{Resolved, Vfs};
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// The base rules (S-0005 Import mapping).
pub const BASE_RULES: &str = "rulesmd.ini"; // spec: S-0005 Import mapping
/// The art database.
pub const ART: &str = "artmd.ini"; // spec: S-0005 Import mapping
/// The language rules file (S-0005 claim 21).
pub const LANGUAGE_RULES: &str = "langrule.ini"; // spec: S-0005 Import mapping
/// Databases the game refuses to start without (S-0005 claim 16): they must
/// resolve and hold at least one section.
// spec: S-0005 claim 16 (art, sound, speech and music databases)
pub const REQUIRED_DATABASES: [&str; 4] = ["artmd.ini", "soundmd.ini", "evamd.ini", "thememd.ini"];
/// The integrity digest section (S-0005 Import mapping).
const DIGEST: &[u8] = b"Digest"; // spec: S-0005 Import mapping (integrity digest section)
/// Length of the checksum (S-0005 Constants).
const CHECKSUM_LEN: usize = 20; // spec: S-0005 Constants (integrity digest checksum length)

/// One input file as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputFile {
    /// Requested name.
    pub name: String,
    /// Where it was found: an archive path, or `loose file NAME`.
    pub origin: String,
    /// Its bytes.
    pub bytes: Vec<u8>,
}

impl InputFile {
    /// `name (origin)`, for histories and warnings.
    pub fn label(&self) -> String {
        format!("{} ({})", self.name, self.origin)
    }

    /// SHA-256 of the bytes, hexadecimal.
    pub fn sha256(&self) -> String {
        Sha256::digest(&self.bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Everything read for one import.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// The base rules; `None` when missing (treated as empty, S-0005 claim
    /// 16).
    pub base: Option<InputFile>,
    /// The language rules file, if it resolves.
    pub language: Option<InputFile>,
    /// The game-mode file, if one was named and resolves.
    pub mode: Option<InputFile>,
    /// The map, if given.
    pub map: Option<InputFile>,
    /// The art database.
    pub art: Option<InputFile>,
    /// Required databases that did not resolve or hold no section.
    pub missing_databases: Vec<String>,
    /// Import-file names a loose file would supply if the mod layer were on
    /// (PLAN.md 4.3).
    pub shadowing_loose: Vec<String>,
    /// Top-level file names that differ only in letter case (S-0005 Edge
    /// cases).
    pub case_clashes: Vec<(String, String)>,
    /// The game-mode file's name: the one named in the options, or the
    /// one the mode list gives (S-0006 claim 13).
    pub mode_name: Option<String>,
    /// Warnings about the mode list (S-0006 claim 13, Bad data).
    pub mode_warnings: Vec<crate::layers::Warning>,
}

fn origin_of(vfs: &Vfs, r: &Resolved) -> String {
    match r {
        Resolved::Loose { name, .. } => format!("loose file {name}"),
        Resolved::Member(_) => vfs.describe(r),
    }
}

/// Reads one file through the game's search order.
pub async fn read(vfs: &Vfs, name: &str) -> Option<InputFile> {
    let r = vfs.resolve(name)?;
    let bytes = vfs.read_resolved(&r).await.ok()?;
    Some(InputFile {
        name: name.to_owned(),
        origin: origin_of(vfs, &r),
        bytes,
    })
}

/// Reads the inputs of an import. `mode` names the game-mode file (the
/// one the options name, or the one the mode list gives).
pub async fn read_inputs(
    vfs: &Vfs,
    mode: Option<&str>,
    map: Option<InputFile>,
    quirks: Quirks,
) -> Inputs {
    let (mut inputs, art) = read_with_art(vfs, mode, quirks).await;
    inputs.art = art.map(|a| a.file);
    inputs.map = map;
    inputs
}

/// Keep the diagnostics with a document read early, so conversion can still
/// report them in layer order (design: perf #570, #571).
/// The map file is borrowed for its digest and the art file moves into
/// the import for the renderer.
pub(crate) struct Parsed<F> {
    pub file: F,
    pub doc: Document,
    pub warnings: Vec<(String, IniWarning)>,
}

impl<F: Borrow<InputFile>> Parsed<F> {
    pub fn new(file: F, quirks: Quirks) -> Self {
        let mut warnings = Vec::new();
        let doc = parse(file.borrow(), quirks, &mut warnings);
        Self {
            file,
            doc,
            warnings,
        }
    }
}

/// Read the installation files and retain the art database checked below.
pub(crate) async fn read_with_art(
    vfs: &Vfs,
    mode: Option<&str>,
    quirks: Quirks,
) -> (Inputs, Option<Parsed<InputFile>>) {
    // Prefix length tried first when checking whether required INI databases
    // hold at least one section without reading and parsing the whole file.
    const REQUIRED_PROBE_LEN: u64 = 4096;

    let mut inputs = Inputs {
        case_clashes: vfs.case_clashes().to_vec(),
        ..Inputs::default()
    };
    let mut art = None;
    let main = [
        (Some(BASE_RULES), &mut inputs.base),
        (Some(LANGUAGE_RULES), &mut inputs.language),
        (Some(ART), &mut art),
        (mode, &mut inputs.mode),
    ]
    .into_iter()
    .filter_map(|(name, slot)| {
        let name = name?;
        let file = vfs.resolve(name)?;
        Some(((slot, name, origin_of(vfs, &file)), file))
    });
    vfs.visit_resolved(main, |(slot, name, origin), result| {
        *slot = result.ok().map(|bytes| InputFile {
            name: name.to_owned(),
            origin,
            bytes,
        });
    })
    .await;
    let art = art.map(|f| Parsed::new(f, quirks));

    // Check required databases (S-0005 claim 16) using `Document::has_section`
    // over a coalesced prefix read first, falling back to full reads only when
    // the prefix does not yet contain a complete non-empty section.
    let mut db_ok = [false; REQUIRED_DATABASES.len()];
    let mut probe_reqs: Vec<(usize, Resolved)> = Vec::new();
    for (i, &name) in REQUIRED_DATABASES.iter().enumerate() {
        if name == ART {
            db_ok[i] = art.as_ref().is_some_and(|a| !a.doc.is_empty());
        } else if let Some(r) = vfs.resolve(name) {
            probe_reqs.push((i, r));
        }
    }
    if !probe_reqs.is_empty() {
        let probe_items: Vec<Resolved> = probe_reqs.iter().map(|(_, r)| r.clone()).collect();
        let probes = vfs
            .read_resolved_prefixes(&probe_items, REQUIRED_PROBE_LEN)
            .await;
        let mut need_full: Vec<(usize, Resolved)> = Vec::new();
        // On a proper prefix, treat the cut final line as unterminated so only
        // complete newline-terminated lines can confirm a section early.
        let prefix_quirks = Quirks {
            ini_final_line_needs_newline: true,
            ..quirks
        };
        for ((i, r), res) in probe_reqs.into_iter().zip(probes) {
            let file_len = r.len();
            match res {
                Ok(prefix) => {
                    if (prefix.len() as u64) == file_len {
                        db_ok[i] = Document::has_section(&prefix, quirks);
                    } else if Document::has_section(&prefix, prefix_quirks) {
                        db_ok[i] = true;
                    } else {
                        need_full.push((i, r));
                    }
                }
                // Retry full-file read if a source rejected the shorter prefix.
                Err(glasnost_vfs::MountError::Io(_)) if REQUIRED_PROBE_LEN < file_len => {
                    need_full.push((i, r));
                }
                Err(_) => {}
            }
        }
        vfs.visit_resolved(need_full, |i, result| {
            if let Ok(bytes) = result {
                db_ok[i] = Document::has_section(&bytes, quirks);
            }
        })
        .await;
    }
    for (i, &name) in REQUIRED_DATABASES.iter().enumerate() {
        if !db_ok[i] {
            inputs.missing_databases.push(name.to_owned());
        }
    }

    let mut names = vec![BASE_RULES, LANGUAGE_RULES];
    names.extend(REQUIRED_DATABASES);
    names.extend(mode);
    for n in names {
        if vfs.shadowing_loose(n).is_some() && !inputs.shadowing_loose.iter().any(|x| x == n) {
            inputs.shadowing_loose.push(n.to_owned());
        }
    }
    (inputs, art)
}

/// The outcome of the integrity digest check (S-0005 claim 21b).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DigestCheck {
    /// The file holds no section: accepted without a check, changes nothing.
    Empty,
    /// The digest section is present and matches.
    Valid,
    /// The digest section is missing (or decodes to nothing).
    Missing,
    /// The digest does not match (or is not valid base64, or decodes to
    /// fewer than 20 bytes: our engine treats both as a mismatch).
    Mismatch,
}

/// The text form whose SHA-1 the digest holds (S-0005 Formulas,
/// *Integrity digest*): every non-empty section in document order except
/// the digest section that a lookup finds, each as `[name]` CRLF and
/// `key=value` CRLF per entry, sections joined by CRLF.
pub fn digest_text(doc: &Document) -> Vec<u8> {
    let skip = doc.section_index(DIGEST);
    // spec: S-0005 Formulas (L = CR LF)
    let crlf: &[u8] = b"\r\n";
    let mut out = Vec::new();
    let mut first = true;
    for (i, s) in doc.sections().iter().enumerate() {
        if Some(i) == skip {
            continue;
        }
        if !first {
            out.extend_from_slice(crlf);
        }
        first = false;
        out.push(b'[');
        out.extend_from_slice(s.name());
        out.push(b']');
        out.extend_from_slice(crlf);
        for e in s.entries() {
            out.extend_from_slice(&e.key);
            out.push(b'=');
            out.extend_from_slice(&e.value);
            out.extend_from_slice(crlf);
        }
    }
    out
}

/// Checks the integrity digest of a language rules file (S-0005 claims 21
/// and 21b).
pub fn check_digest(doc: &Document) -> DigestCheck {
    if doc.is_empty() {
        // spec: S-0005 claim 21 (a file with no section is accepted without any check)
        return DigestCheck::Empty;
    }
    let Some(section) = doc.section(DIGEST) else {
        return DigestCheck::Missing;
    };
    // spec: S-0005 claim 21b, Formulas (each entry's piece: the lookup's value, cut to 127 bytes, trailing whitespace removed)
    let mut text = Vec::new();
    for e in section.entries() {
        let w = section.value(&e.key).unwrap_or(&e.value);
        text.extend_from_slice(value::text(w, COMMON_TEXT_LIMIT));
    }
    let decoded = match base64::engine::general_purpose::STANDARD.decode(&text) {
        Ok(d) => d,
        Err(_) => return DigestCheck::Mismatch,
    };
    if decoded.is_empty() {
        // spec: S-0005 Formulas (a section whose text decodes to no bytes counts as missing)
        return DigestCheck::Missing;
    }
    if decoded.len() < CHECKSUM_LEN {
        return DigestCheck::Mismatch;
    }
    let checksum = Sha1::digest(digest_text(doc));
    if decoded[..CHECKSUM_LEN] == checksum[..] {
        DigestCheck::Valid
    } else {
        DigestCheck::Mismatch
    }
}

/// Parses `file` and labels its warnings.
pub fn parse(
    file: &InputFile,
    quirks: Quirks,
    warnings: &mut Vec<(String, IniWarning)>,
) -> Document {
    #[cfg(test)]
    crate::pipeline_tests::count_parse(&file.name);
    let mut w = Vec::new();
    let doc = Document::parse(&file.bytes, quirks, &mut w);
    let label = file.label();
    warnings.extend(w.into_iter().map(|w| (label.clone(), w)));
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        Document::parse(text.as_bytes(), Quirks::default(), &mut Vec::new())
    }

    fn with_digest(body: &str, split: usize) -> String {
        let d = doc(body);
        let sum = Sha1::digest(digest_text(&d));
        let b64 = base64::engine::general_purpose::STANDARD.encode(sum);
        let (a, b) = b64.split_at(split);
        format!("{body}[Digest]\n1={a}\n2={b}   \n")
    }

    /// spec: S-0005 claim 21b (text form, SHA-1, base64 over entries in order)
    #[test]
    fn digests() {
        let body = "; comment\n[A]\nk = v\nempty=\n[B]\nx=1\n";
        assert_eq!(digest_text(&doc(body)), b"[A]\r\nk=v\r\n\r\n[B]\r\nx=1\r\n");
        assert_eq!(
            check_digest(&doc(&with_digest(body, 10))),
            DigestCheck::Valid
        );
        // Comments, blank lines and trimmed whitespace make no difference.
        let reformatted = with_digest(body, 10).replace("k = v", "  k=v ;c");
        assert_eq!(check_digest(&doc(&reformatted)), DigestCheck::Valid);
        // Entry order and letter case do.
        let changed = with_digest(body, 10).replace("x=1", "X=1");
        assert_eq!(check_digest(&doc(&changed)), DigestCheck::Mismatch);
        assert_eq!(check_digest(&doc(body)), DigestCheck::Missing);
        assert_eq!(check_digest(&doc("")), DigestCheck::Empty);
        assert_eq!(
            check_digest(&doc("[A]\nk=v\n[Digest]\n1=@@@@\n")),
            DigestCheck::Mismatch
        );
    }
}
