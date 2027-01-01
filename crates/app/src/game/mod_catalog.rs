//! Static-JSON community mod catalog parsing, validation, and search matching.

use std::collections::BTreeSet;

use glasnost_net::lobby::content::valid_label;
use serde::Deserialize;

use super::mod_package::{MAX_BYTES, TargetGame};
use super::mod_store::valid_sha256;
use super::mod_url::ValidatedUrl;

/// Current JSON schema version for static mod catalog feeds.
pub const CATALOG_SCHEMA: u32 = 1;

/// Maximum JSON payload accepted for one remote catalog feed (512 KiB).
pub const MAX_CATALOG_BYTES: usize = 512 * 1024;

/// Maximum number of mod entries allowed in a single catalog feed.
pub const MAX_CATALOG_ENTRIES: usize = 256;

/// Maximum number of user-added custom catalog feeds persisted in settings.
pub const MAX_CUSTOM_FEEDS: usize = 16;

/// Built-in fallback curated catalog URL used on desktop and standalone web builds.
pub const DEFAULT_CATALOG_URL: &str = "https://egeozcan.github.io/glasnost/mods/catalog.json";

/// Maximum number of tags permitted on one [`CatalogEntry`].
const MAX_TAGS: usize = 8;

/// A validated static-JSON mod catalog feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModCatalog {
    /// Human-readable catalog title (1-48 printable ASCII characters).
    pub name: String,
    /// Optional single-line catalog description (1-160 printable ASCII characters).
    pub description: Option<String>,
    /// Optional resolved catalog homepage URL.
    pub homepage: Option<ValidatedUrl>,
    /// Optional ASCII update timestamp or version marker (1-32 characters).
    pub updated: Option<String>,
    /// Validated origin URL from which this catalog was loaded.
    pub feed_url: ValidatedUrl,
    /// Validated catalog entries in feed order (up to [`MAX_CATALOG_ENTRIES`]).
    pub mods: Vec<CatalogEntry>,
}

/// One validated mod listing inside a [`ModCatalog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    /// Unique lowercase catalog identifier (`1..=48` slug characters).
    pub id: String,
    /// Display name matching Glasnost's mod label rules (`1..=32` characters).
    pub name: String,
    /// Author name (`1..=48` printable ASCII characters).
    pub author: String,
    /// ASCII version string (`1..=32` characters).
    pub version: String,
    /// Short single-line summary (`1..=160` printable ASCII characters).
    pub summary: String,
    /// Up to 8 unique lowercase slug tags (`1..=24` characters each).
    pub tags: Vec<String>,
    /// Advisory target base game declared by the catalog feed.
    pub target_game: TargetGame,
    /// Resolved remote URL of the mod ZIP archive.
    pub url: ValidatedUrl,
    /// Expected exact archive byte length (`1..=MAX_BYTES`).
    pub bytes: u32,
    /// Strict lowercase 64-character hex SHA-256 digest of the ZIP archive.
    pub sha256: String,
    /// Optional resolved thumbnail URL.
    pub thumbnail: Option<ValidatedUrl>,
    /// Optional resolved homepage or source URL.
    pub homepage: Option<ValidatedUrl>,
}

// Optional fields may be omitted, but an explicit JSON `null` is rejected.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCatalog {
    schema: u32,
    name: String,
    #[serde(default, deserialize_with = "present")]
    description: Option<String>,
    #[serde(default, deserialize_with = "present")]
    homepage: Option<String>,
    #[serde(default, deserialize_with = "present")]
    updated: Option<String>,
    mods: Vec<RawCatalogEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCatalogEntry {
    id: String,
    name: String,
    author: String,
    version: String,
    summary: String,
    #[serde(default, deserialize_with = "present")]
    tags: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    target_game: Option<TargetGame>,
    url: String,
    bytes: u64,
    sha256: String,
    #[serde(default, deserialize_with = "present")]
    thumbnail: Option<String>,
    #[serde(default, deserialize_with = "present")]
    homepage: Option<String>,
}

impl ModCatalog {
    /// Parses and strictly validates a static-JSON catalog payload relative to `feed_url`.
    ///
    /// All entry `url`, `thumbnail`, and `homepage` links (as well as the
    /// top-level `homepage`) are resolved via [`ValidatedUrl::resolve`], which
    /// enforces the HTTPS / localhost boundary uniformly.
    pub fn parse_json(bytes: &[u8], feed_url: &ValidatedUrl) -> Result<Self, String> {
        if bytes.len() > MAX_CATALOG_BYTES {
            return Err("Catalog exceeds 512 KiB size limit.".into());
        }
        if !bytes.trim_ascii_start().starts_with(b"{") {
            return Err("Catalog must be a JSON object.".into());
        }
        let raw: RawCatalog = serde_json::from_slice(bytes).map_err(|e| {
            let detail = e.to_string();
            let reason = if detail.starts_with("duplicate field") {
                "duplicate field"
            } else if detail.starts_with("missing field") {
                "missing required field"
            } else if detail.starts_with("unknown field") {
                "unknown field"
            } else if e.is_data() {
                "wrong field type"
            } else {
                "invalid JSON"
            };
            format!(
                "catalog.json line {}, column {}: {reason}",
                e.line(),
                e.column()
            )
        })?;

        if raw.schema != CATALOG_SCHEMA {
            return Err(format!("Unsupported catalog schema {}.", raw.schema));
        }
        if !valid_metadata_text(&raw.name, 48) {
            return Err("Catalog name must be 1-48 trimmed printable ASCII characters.".into());
        }
        if let Some(desc) = &raw.description
            && !valid_metadata_text(desc, 160)
        {
            return Err(
                "Catalog description must be 1-160 trimmed printable ASCII characters.".into(),
            );
        }
        let homepage = raw
            .homepage
            .as_deref()
            .map(|h| {
                feed_url
                    .resolve(h)
                    .map_err(|why| format!("Catalog homepage: {why}"))
            })
            .transpose()?;
        if let Some(updated) = &raw.updated
            && !valid_metadata_text(updated, 32)
        {
            return Err(
                "Catalog updated field must be 1-32 trimmed printable ASCII characters.".into(),
            );
        }
        if raw.mods.len() > MAX_CATALOG_ENTRIES {
            return Err(format!(
                "Catalog has {} entries (max {MAX_CATALOG_ENTRIES}).",
                raw.mods.len()
            ));
        }

        let mut seen_ids = BTreeSet::new();
        let mut mods = Vec::with_capacity(raw.mods.len());
        for (i, entry) in raw.mods.into_iter().enumerate() {
            let n = i + 1;
            if !valid_slug(&entry.id, 48) {
                return Err(format!("Catalog entry {n}: invalid id."));
            }
            if !seen_ids.insert(entry.id.clone()) {
                return Err(format!("Catalog entry {n}: duplicate id '{}'.", entry.id));
            }
            if !valid_label(&entry.name, 32) {
                return Err(format!("Catalog entry {n}: invalid name."));
            }
            if !valid_metadata_text(&entry.author, 48) {
                return Err(format!("Catalog entry {n}: invalid author."));
            }
            if !valid_version(&entry.version) {
                return Err(format!("Catalog entry {n}: invalid version."));
            }
            if !valid_metadata_text(&entry.summary, 160) {
                return Err(format!("Catalog entry {n}: invalid summary."));
            }

            let tags = entry.tags.unwrap_or_default();
            if tags.len() > MAX_TAGS {
                return Err(format!("Catalog entry {n}: use at most {MAX_TAGS} tags."));
            }
            let mut seen_tags = BTreeSet::new();
            for tag in &tags {
                if !valid_slug(tag, 24) {
                    return Err(format!("Catalog entry {n}: invalid tag."));
                }
                if !seen_tags.insert(tag.as_str()) {
                    return Err(format!("Catalog entry {n}: duplicate tag '{tag}'."));
                }
            }

            if entry.bytes == 0 || entry.bytes > MAX_BYTES as u64 {
                return Err(format!(
                    "Catalog entry {n}: bytes must be between 1 and {MAX_BYTES}."
                ));
            }
            if !valid_sha256(&entry.sha256) {
                return Err(format!(
                    "Catalog entry {n}: sha256 must be 64 lowercase hex characters."
                ));
            }

            let url = feed_url
                .resolve(&entry.url)
                .map_err(|why| format!("Catalog entry {n} url: {why}"))?;
            let thumbnail = entry
                .thumbnail
                .as_deref()
                .map(|t| {
                    feed_url
                        .resolve(t)
                        .map_err(|why| format!("Catalog entry {n} thumbnail: {why}"))
                })
                .transpose()?;
            let entry_homepage = entry
                .homepage
                .as_deref()
                .map(|h| {
                    feed_url
                        .resolve(h)
                        .map_err(|why| format!("Catalog entry {n} homepage: {why}"))
                })
                .transpose()?;

            mods.push(CatalogEntry {
                id: entry.id,
                name: entry.name,
                author: entry.author,
                version: entry.version,
                summary: entry.summary,
                tags,
                target_game: entry.target_game.unwrap_or_default(),
                url,
                bytes: entry.bytes as u32,
                sha256: entry.sha256,
                thumbnail,
                homepage: entry_homepage,
            });
        }

        Ok(Self {
            name: raw.name,
            description: raw.description,
            homepage,
            updated: raw.updated,
            feed_url: feed_url.clone(),
            mods,
        })
    }
}

impl CatalogEntry {
    /// Returns whether every whitespace-separated token in `query` matches
    /// (ASCII case-insensitive substring) at least one of this entry's
    /// `name`, `id`, `author`, `summary`, `tags`, or `target_game.label()`.
    pub fn matches_query(&self, query: &str) -> bool {
        let target_label = self.target_game.label();
        query.split_whitespace().all(|token| {
            let needle = token.to_ascii_lowercase();
            contains_ascii_ci(&self.name, &needle)
                || contains_ascii_ci(&self.id, &needle)
                || contains_ascii_ci(&self.author, &needle)
                || contains_ascii_ci(&self.summary, &needle)
                || contains_ascii_ci(target_label, &needle)
                || self.tags.iter().any(|tag| contains_ascii_ci(tag, &needle))
        })
    }
}

fn contains_ascii_ci(haystack: &str, lowercase_needle: &str) -> bool {
    if lowercase_needle.is_empty() {
        return true;
    }
    haystack.to_ascii_lowercase().contains(lowercase_needle)
}

fn valid_slug(s: &str, max: usize) -> bool {
    let bytes = s.as_bytes();
    (1..=max).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn valid_version(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
}

fn valid_metadata_text(s: &str, max: usize) -> bool {
    let bytes = s.as_bytes();
    (1..=max).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_feed_url() -> ValidatedUrl {
        ValidatedUrl::parse(DEFAULT_CATALOG_URL).unwrap()
    }

    fn valid_entry_json() -> serde_json::Value {
        json!({
            "id": "demo-mod",
            "name": "Demo Mod",
            "author": "Glasnost Project",
            "version": "1.0.0",
            "summary": "A short summary for testing.",
            "tags": ["rules", "skirmish"],
            "target_game": "free",
            "url": "Demo-Mod.zip",
            "bytes": 1024,
            "sha256": "a".repeat(64),
            "thumbnail": "narrows.png",
            "homepage": "https://example.com/demo"
        })
    }

    #[test]
    fn parses_valid_catalog_and_matches_queries() {
        let feed = sample_feed_url();
        let payload = json!({
            "schema": 1,
            "name": "Community Feed",
            "description": "Curated test mods",
            "homepage": "https://example.com/mods/",
            "updated": "2026-01-01",
            "mods": [valid_entry_json()]
        });
        let catalog = ModCatalog::parse_json(payload.to_string().as_bytes(), &feed).unwrap();
        assert_eq!(catalog.name, "Community Feed");
        assert_eq!(catalog.mods.len(), 1);
        let entry = &catalog.mods[0];
        assert_eq!(
            entry.url.as_str(),
            "https://egeozcan.github.io/glasnost/mods/Demo-Mod.zip"
        );
        assert_eq!(
            entry.thumbnail.as_ref().unwrap().as_str(),
            "https://egeozcan.github.io/glasnost/mods/narrows.png"
        );
        assert!(entry.matches_query(""));
        assert!(entry.matches_query("   "));
        assert!(entry.matches_query("DEMO skirmish"));
        assert!(entry.matches_query("free pack"));
        assert!(entry.matches_query("glasnost rules"));
        assert!(!entry.matches_query("demo nonexistent"));
    }

    #[test]
    fn rejects_invalid_catalogs_unknown_fields_nulls_and_localhost_escape() {
        let feed = sample_feed_url();

        // Oversized payload rejected before parsing.
        let huge = vec![b' '; MAX_CATALOG_BYTES + 1];
        assert!(ModCatalog::parse_json(&huge, &feed).is_err());

        // Non-object JSON rejected.
        assert!(ModCatalog::parse_json(b"[]", &feed).is_err());

        // Unknown top-level and entry fields rejected.
        let unknown_top = json!({"schema": 1, "name": "Feed", "mods": [], "extra": 1});
        assert!(ModCatalog::parse_json(unknown_top.to_string().as_bytes(), &feed).is_err());

        let mut bad_entry = valid_entry_json();
        bad_entry["extra"] = json!(true);
        let unknown_entry = json!({"schema": 1, "name": "Feed", "mods": [bad_entry]});
        assert!(ModCatalog::parse_json(unknown_entry.to_string().as_bytes(), &feed).is_err());

        // Explicit null on optional fields rejected.
        let null_desc = json!({"schema": 1, "name": "Feed", "description": null, "mods": []});
        assert!(ModCatalog::parse_json(null_desc.to_string().as_bytes(), &feed).is_err());

        let mut null_thumb = valid_entry_json();
        null_thumb["thumbnail"] = json!(null);
        let with_null_thumb = json!({"schema": 1, "name": "Feed", "mods": [null_thumb]});
        assert!(ModCatalog::parse_json(with_null_thumb.to_string().as_bytes(), &feed).is_err());

        // Remote HTTPS feed must reject localhost URLs in url, thumbnail, and homepage.
        for field in ["url", "thumbnail", "homepage"] {
            let mut local_ref = valid_entry_json();
            local_ref[field] = json!("http://localhost:8080/evil.zip");
            let doc = json!({"schema": 1, "name": "Feed", "mods": [local_ref]});
            assert!(
                ModCatalog::parse_json(doc.to_string().as_bytes(), &feed).is_err(),
                "expected remote feed to reject localhost in {field}"
            );
        }

        // Uppercase SHA-256 rejected.
        let mut upper_sha = valid_entry_json();
        upper_sha["sha256"] = json!("A".repeat(64));
        let doc = json!({"schema": 1, "name": "Feed", "mods": [upper_sha]});
        assert!(ModCatalog::parse_json(doc.to_string().as_bytes(), &feed).is_err());

        // Duplicate entry IDs rejected.
        let dup_ids = json!({
            "schema": 1,
            "name": "Feed",
            "mods": [valid_entry_json(), valid_entry_json()]
        });
        assert!(ModCatalog::parse_json(dup_ids.to_string().as_bytes(), &feed).is_err());

        // Duplicate tags and >8 tags rejected.
        let mut dup_tags = valid_entry_json();
        dup_tags["tags"] = json!(["rules", "rules"]);
        let doc = json!({"schema": 1, "name": "Feed", "mods": [dup_tags]});
        assert!(ModCatalog::parse_json(doc.to_string().as_bytes(), &feed).is_err());

        let mut too_many_tags = valid_entry_json();
        too_many_tags["tags"] = json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        let doc = json!({"schema": 1, "name": "Feed", "mods": [too_many_tags]});
        assert!(ModCatalog::parse_json(doc.to_string().as_bytes(), &feed).is_err());

        // Zero or oversized bytes rejected.
        for bad_bytes in [0u64, MAX_BYTES as u64 + 1] {
            let mut e = valid_entry_json();
            e["bytes"] = json!(bad_bytes);
            let doc = json!({"schema": 1, "name": "Feed", "mods": [e]});
            assert!(ModCatalog::parse_json(doc.to_string().as_bytes(), &feed).is_err());
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn shipped_site_catalog_matches_every_zip_on_disk() {
        let mods_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("site")
            .join("mods");
        let catalog_bytes = std::fs::read(mods_dir.join("catalog.json"))
            .expect("site/mods/catalog.json must exist");
        let feed = ValidatedUrl::parse(DEFAULT_CATALOG_URL).unwrap();
        let catalog = ModCatalog::parse_json(&catalog_bytes, &feed)
            .expect("site/mods/catalog.json must parse cleanly");
        assert_eq!(catalog.mods.len(), 10);

        for entry in &catalog.mods {
            let file_name = entry
                .url
                .path_and_query()
                .rsplit('/')
                .next()
                .expect("zip filename");
            let zip_path = mods_dir.join(file_name);
            let data = std::fs::read(&zip_path)
                .unwrap_or_else(|e| panic!("missing {}: {e}", zip_path.display()));
            assert_eq!(
                data.len(),
                entry.bytes as usize,
                "byte size mismatch for {file_name}"
            );
            assert_eq!(
                crate::game::mod_store::sha256_hex(&data),
                entry.sha256,
                "sha256 mismatch for {file_name}"
            );
            if let Some(thumb) = &entry.thumbnail {
                let thumb_name = thumb.path_and_query().rsplit('/').next().unwrap();
                assert!(
                    mods_dir.join(thumb_name).is_file(),
                    "missing thumbnail {thumb_name} for {file_name}"
                );
            }
        }
    }
}
