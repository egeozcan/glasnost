//! Explicit consent and verification dialog for remote mod archives fetched
//! from a community catalog or shareable URL.

use crate::consent::{self, Button, Panel, Style};
use crate::draw::{DrawList, Rgba, colour};
use crate::geom::{Point, SafeArea};
use crate::menu::MenuHit;
use crate::mods::{Action, Contents, file_size};
use crate::widget::{ScrollMetrics, Targets};

/// Verified manifest details and decision options presented on the remote mod
/// consent screen.
pub struct ReviewMod<'a> {
    /// Verified mod display name from `mod.json`.
    pub name: &'a str,
    /// Optional version string (from `mod.json`, or catalog fallback).
    pub version: Option<&'a str>,
    /// True when `version` fell back to unverified catalog metadata.
    pub version_from_catalog: bool,
    /// Optional author string (from `mod.json`, or catalog fallback).
    pub author: Option<&'a str>,
    /// True when `author` fell back to unverified catalog metadata.
    pub author_from_catalog: bool,
    /// Optional description (from `mod.json`, or catalog fallback).
    pub description: Option<&'a str>,
    /// True when `description` fell back to unverified catalog metadata.
    pub description_from_catalog: bool,
    /// Exact origin URL the archive was fetched from.
    pub origin_url: &'a str,
    /// Verified lowercase 64-character hex SHA-256 digest of the ZIP bytes.
    pub sha256: &'a str,
    /// Exact verified ZIP byte size.
    pub bytes: u32,
    /// Authoritative target game label (e.g. `"Any"`, `"Free Pack"`, `"Yuri's Revenge"`).
    pub target_label: &'a str,
    /// True when an explicit non-`Any` manifest target contradicts the mounted pack.
    pub target_incompatible: bool,
    /// Optional advisory note when catalog target metadata differs from `mod.json`.
    pub catalog_target_note: Option<&'a str>,
    /// Optional discrepancy warning when verified `mod.json` contradicts catalog metadata.
    pub metadata_warning: Option<&'a str>,
    /// High-level content capabilities detected in the verified archive.
    pub contents: Contents,
    /// Library capabilities and pins from the verified manifest.
    pub libraries: &'a [String],
    /// Local or imported Lua modules, including export-only libraries.
    pub has_modules: bool,
    /// The package is excluded from room offers and replay dependencies.
    pub client_only: bool,
    /// Number of named Lua AI opponents bundled in the archive.
    pub named_ais: usize,
    /// Number of playable maps bundled in the archive.
    pub maps: usize,
    /// Number of Lua map generators bundled in the archive.
    pub generators: usize,
    /// Number of custom visual effects bundled in the archive.
    pub effects: usize,
    /// Declared `requires` mod IDs from `mod.json`.
    pub requires: &'a [String],
    /// Declared `conflicts` mod IDs from `mod.json`.
    pub conflicts: &'a [String],
    /// Declared `load_after` mod IDs from `mod.json`.
    pub load_after: &'a [String],
    /// Optional local library status or staging disclosure note.
    pub library_note: Option<&'a str>,
    /// Optional session-only persistence disclosure shown before acceptance.
    pub session_only_note: Option<&'a str>,
    /// Label for the primary accept button (e.g. `"Install and apply"`,
    /// `"Enable and apply"`, or `"Stage enabled in draft"`).
    pub install_label: &'a str,
    /// Whether the primary accept action is currently permitted.
    pub can_install: bool,
    /// Optional label for the secondary disabled-add action (e.g.
    /// `"Add disabled"` or `"Stage disabled in draft"`). Hidden when `None`.
    pub add_disabled_label: Option<&'a str>,
    /// Whether the secondary disabled-add action is currently permitted.
    pub can_add_disabled: bool,
    /// Optional explanation shown when disabled-add is blocked (e.g. replacing
    /// a currently enabled mod).
    pub add_disabled_note: Option<&'a str>,
}

/// Current stage of the remote mod verification and consent modal.
#[allow(clippy::large_enum_variant)]
pub enum ReviewStage<'a> {
    /// Downloading the remote archive bytes before verification.
    Downloading {
        /// Exact remote URL being requested.
        origin_url: &'a str,
        /// Expected 64-character hex SHA-256 digest.
        expected_sha256: &'a str,
        /// Optional human-readable mod name from the catalog entry.
        label: Option<&'a str>,
    },
    /// Computing SHA-256 and indexing the verified archive in isolation.
    Verifying {
        /// Exact remote URL that was fetched.
        origin_url: &'a str,
        /// Expected 64-character hex SHA-256 digest.
        expected_sha256: &'a str,
    },
    /// Verified archive awaiting explicit user consent.
    Review(ReviewMod<'a>),
    /// Actionable failure before or during download, verification, or indexing.
    Error {
        /// Uppercase error heading.
        title: &'a str,
        /// Actionable error explanation shown in red.
        message: &'a str,
        /// Origin URL involved in the failure, if known.
        origin_url: Option<&'a str>,
        /// Whether retrying the fetch can succeed.
        retryable: bool,
    },
}

/// Explicit remote mod consent and verification dialog built on
/// [`crate::consent::Panel`].
pub struct ReviewDialog<'a> {
    /// Active stage to present.
    pub stage: ReviewStage<'a>,
}

impl ReviewMod<'_> {
    fn details(&self) -> Vec<(String, Rgba)> {
        let mut details = Vec::new();
        let title = match self.version {
            Some(v) => {
                let ver = if v.starts_with(['v', 'V']) {
                    v.to_owned()
                } else {
                    format!("v{v}")
                };
                if self.version_from_catalog {
                    format!("{}  {ver} (catalog)", self.name)
                } else {
                    format!("{}  {ver}", self.name)
                }
            }
            None => self.name.to_owned(),
        };
        details.push((title, colour::TEXT));

        let author = match self.author {
            Some(a) if self.author_from_catalog => format!("Author: {a} (catalog)"),
            Some(a) => format!("Author: {a}"),
            None => "Author: Unknown".to_owned(),
        };
        details.push((author, colour::DIM));

        if let Some(desc) = self.description {
            let line = if self.description_from_catalog {
                format!("{desc} (catalog)")
            } else {
                desc.to_owned()
            };
            details.push((line, colour::TEXT));
        }

        details.push((format!("Origin: {}", self.origin_url), colour::TEXT));
        details.push(("SHA-256: VERIFIED".to_owned(), colour::GOOD));
        details.push((self.sha256.to_owned(), colour::DIM));

        details.push((
            format!(
                "ZIP {}   /   Target: {}",
                file_size(self.bytes),
                self.target_label
            ),
            if self.target_incompatible {
                colour::BAD
            } else {
                colour::TEXT
            },
        ));

        if let Some(note) = self.catalog_target_note {
            details.push((note.to_owned(), colour::ACCENT));
        }
        if let Some(warn) = self.metadata_warning {
            details.push((warn.to_owned(), colour::ACCENT));
        }

        let mut caps = Vec::new();
        if self.contents.rules {
            caps.push("Rules".to_owned());
        }
        if self.contents.options {
            caps.push("Options".to_owned());
        }
        if self.contents.art {
            caps.push("Art".to_owned());
        }
        if self.contents.animated_models {
            caps.push("Animated models".to_owned());
        }
        if self.contents.vfx {
            caps.push("VFX".to_owned());
        }
        if self.contents.tilesets {
            caps.push("Tilesets".to_owned());
        }
        if self.contents.audio {
            caps.push("Audio".to_owned());
        }
        if self.contents.strings {
            caps.push("Strings".to_owned());
        }
        if self.effects > 0 {
            caps.push(format!("Effects ({})", self.effects));
        }
        if self.maps > 0 {
            caps.push(format!("Maps ({})", self.maps));
        } else if self.contents.maps {
            caps.push("Maps".to_owned());
        }
        if self.contents.gameplay > 0 {
            caps.push(format!("Gameplay Lua ({})", self.contents.gameplay));
        }
        if self.named_ais > 0 {
            caps.push(format!("Lua AI ({})", self.named_ais));
        } else if self.contents.ai {
            caps.push("Lua AI".to_owned());
        }
        if self.generators > 0 {
            caps.push(format!("Map generators ({})", self.generators));
        } else if self.contents.generators {
            caps.push("Map generators".to_owned());
        }
        if !caps.is_empty() {
            details.push((format!("Capabilities: {}", caps.join(" / ")), colour::TEXT));
        }
        if self.client_only {
            details.push((
                "Client only. Excluded from room offers and replay requirements.".to_owned(),
                colour::DIM,
            ));
        }
        if self.contents.gameplay > 0 {
            details.push(("Gameplay Lua affects all sides.".to_owned(), colour::ACCENT));
        }
        let has_lua = self.contents.gameplay > 0
            || self.contents.ai
            || self.named_ais > 0
            || self.contents.generators
            || self.generators > 0;
        details.extend(
            self.libraries
                .iter()
                .map(|line| (line.clone(), colour::TEXT)),
        );
        if !has_lua && !self.has_modules {
            details.push(("No Lua scripts".to_owned(), colour::DIM));
        }

        if !self.requires.is_empty() {
            details.push((
                format!("Requires: {}", self.requires.join(", ")),
                colour::TEXT,
            ));
        }
        if !self.conflicts.is_empty() {
            details.push((
                format!("Conflicts: {}", self.conflicts.join(", ")),
                colour::ACCENT,
            ));
        }
        if !self.load_after.is_empty() {
            details.push((
                format!("Load after: {}", self.load_after.join(", ")),
                colour::DIM,
            ));
        }

        if let Some(note) = self.library_note {
            for part in note.split('\n') {
                if !part.is_empty() {
                    details.push((part.to_owned(), colour::ACCENT));
                }
            }
        }
        if let Some(note) = self.add_disabled_note {
            details.push((note.to_owned(), colour::ACCENT));
        }
        if let Some(note) = self.session_only_note {
            details.push((note.to_owned(), colour::ACCENT));
        }
        details
    }
}

impl ReviewDialog<'_> {
    /// Renders the remote mod review modal inside `safe` with scrollable body
    /// and touch-friendly action buttons.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<MenuHit>, ScrollMetrics) {
        let panel = match &self.stage {
            ReviewStage::Downloading {
                origin_url,
                expected_sha256,
                label,
            } => {
                let mut details = Vec::new();
                if let Some(name) = label {
                    details.push(((*name).to_owned(), colour::TEXT));
                }
                details.push((format!("Origin: {origin_url}"), colour::TEXT));
                details.push((format!("Expected SHA-256: {expected_sha256}"), colour::DIM));
                Panel {
                    heading: "DOWNLOADING MOD",
                    details,
                    copy: "Downloading the remote mod archive. You can cancel without changing your local mod library.",
                    progress: Some(consent::PROGRESS_INDETERMINATE),
                    actions: vec![Button {
                        hit: MenuHit::Manage(Action::ReviewClose),
                        label: "Cancel",
                        style: Style::Quiet,
                        enabled: true,
                    }],
                }
            }
            ReviewStage::Verifying {
                origin_url,
                expected_sha256,
            } => Panel {
                heading: "VERIFYING MOD",
                details: vec![
                    (format!("Origin: {origin_url}"), colour::TEXT),
                    (format!("Expected SHA-256: {expected_sha256}"), colour::DIM),
                ],
                copy: "Checking SHA-256 digest and inspecting the archive manifest before showing review details.",
                progress: Some(100),
                actions: vec![Button {
                    hit: MenuHit::Manage(Action::ReviewClose),
                    label: "Cancel",
                    style: Style::Quiet,
                    enabled: true,
                }],
            },
            ReviewStage::Review(m) => {
                let mut actions = vec![Button {
                    hit: MenuHit::Manage(Action::ReviewInstall),
                    label: m.install_label,
                    style: Style::Primary,
                    enabled: m.can_install,
                }];
                if let Some(label) = m.add_disabled_label {
                    actions.push(Button {
                        hit: MenuHit::Manage(Action::ReviewAddDisabled),
                        label,
                        style: Style::Secondary,
                        enabled: m.can_add_disabled,
                    });
                }
                let close_label = if !m.can_install && m.add_disabled_label.is_none() {
                    "Close"
                } else {
                    "Decline"
                };
                actions.push(Button {
                    hit: MenuHit::Manage(Action::ReviewClose),
                    label: close_label,
                    style: Style::Quiet,
                    enabled: true,
                });
                Panel {
                    heading: "REVIEW REMOTE MOD",
                    details: m.details(),
                    copy: "Only install mods from sources you trust. Accepting adds this verified ZIP to your local mod library.",
                    progress: None,
                    actions,
                }
            }
            ReviewStage::Error {
                title,
                message,
                origin_url,
                retryable,
            } => {
                let mut details = Vec::new();
                if let Some(url) = origin_url {
                    details.push((format!("Origin: {url}"), colour::DIM));
                }
                details.push(((*message).to_owned(), colour::BAD));
                let mut actions = Vec::new();
                if *retryable {
                    actions.push(Button {
                        hit: MenuHit::Manage(Action::ReviewRetry),
                        label: "Retry",
                        style: Style::Primary,
                        enabled: true,
                    });
                }
                actions.push(Button {
                    hit: MenuHit::Manage(Action::ReviewClose),
                    label: "Close",
                    style: Style::Quiet,
                    enabled: true,
                });
                Panel {
                    heading: title,
                    details,
                    copy: "Your local mod library and active game were not changed.",
                    progress: None,
                    actions,
                }
            }
        };
        panel.view(size, safe, hover, scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inset() -> SafeArea {
        SafeArea {
            left: 12,
            right: 12,
            top: 21,
            bottom: 32,
        }
    }

    const SAMPLE_SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sample_mod<'a>(
        requires: &'a [String],
        conflicts: &'a [String],
        load_after: &'a [String],
    ) -> ReviewMod<'a> {
        ReviewMod {
            name: "Field Command",
            version: Some("1.2.0"),
            version_from_catalog: true,
            author: Some("Glasnost Project"),
            author_from_catalog: true,
            description: Some("Tactical balance tweaks for skirmish matches."),
            description_from_catalog: true,
            origin_url: "https://example.com/mods/Field-Command.zip",
            sha256: SAMPLE_SHA,
            bytes: 32_768,
            target_label: "Any",
            target_incompatible: false,
            catalog_target_note: Some("Target: Free Pack (catalog; manifest allows any)"),
            metadata_warning: Some(
                "Catalog metadata differs from verified mod.json (verified manifest takes precedence).",
            ),
            libraries: &[],
            has_modules: false,
            contents: Contents {
                options: false,
                rules: true,
                gameplay: 2,
                ai: true,
                maps: true,
                generators: true,
                art: true,
                strings: true,
                audio: true,
                ..Contents::default()
            },
            client_only: false,
            named_ais: 1,
            maps: 2,
            generators: 1,
            effects: 3,
            requires,
            conflicts,
            load_after,
            library_note: Some(
                "You have unapplied mod changes. Accepting stages this mod in Mods for explicit Apply.",
            ),
            session_only_note: Some("Session-only: changes are not saved to local storage."),
            install_label: "Stage enabled in draft",
            can_install: true,
            add_disabled_label: Some("Stage disabled in draft"),
            can_add_disabled: true,
            add_disabled_note: None,
        }
    }

    #[test]
    fn downloading_and_verifying_stages_expose_only_cancel() {
        let downloading = ReviewDialog {
            stage: ReviewStage::Downloading {
                origin_url: "https://example.com/mod.zip",
                expected_sha256: SAMPLE_SHA,
                label: Some("Field Command"),
            },
        };
        let verifying = ReviewDialog {
            stage: ReviewStage::Verifying {
                origin_url: "https://example.com/mod.zip",
                expected_sha256: SAMPLE_SHA,
            },
        };
        for (dialog, heading, marker) in [
            (&downloading, "DOWNLOADING MOD", "Working..."),
            (&verifying, "VERIFYING MOD", "100%"),
        ] {
            for size in [(960, 600), (320, 480), (264, 195)] {
                let (draw, _, metrics) = dialog.view(size, inset(), None, 0);
                let text = draw.texts().concat();
                assert!(text.contains(heading), "{size:?} {text}");
                assert!(text.contains(marker), "{size:?} {text}");
                assert!(text.contains("https://example.com/mod.zip"), "{text}");
                assert!(text.contains(SAMPLE_SHA), "{text}");
                let (_, targets, _) = dialog.view(size, inset(), None, metrics.max_scroll());
                assert_eq!(targets.stops.len(), 1);
                let close = MenuHit::Manage(Action::ReviewClose);
                let r = targets.rect_of(&close).unwrap();
                assert_eq!(r.h, 44);
                assert_eq!(targets.hit(r.centre()), Some(close));
            }
        }
    }

    #[test]
    fn review_stage_shows_verified_metadata_capabilities_dependencies_and_actions() {
        let requires = vec!["core-pack".to_owned()];
        let conflicts = vec!["old-balance".to_owned()];
        let load_after = vec!["base-art".to_owned()];
        let dialog = ReviewDialog {
            stage: ReviewStage::Review(sample_mod(&requires, &conflicts, &load_after)),
        };
        for size in [(960, 600), (320, 480), (264, 195)] {
            let (draw, _, metrics) = dialog.view(size, inset(), None, 0);
            let text = draw.texts().concat();
            for needle in [
                "REVIEW REMOTE MOD",
                "Field Command  v1.2.0 (catalog)",
                "Author: Glasnost Project (catalog)",
                "SHA-256: VERIFIED",
                SAMPLE_SHA,
                "ZIP 32.0 KiB   /   Target: Any",
                "Target: Free Pack (catalog; manifest allows any)",
                "Catalog metadata differs from verified mod.json",
                "Capabilities: Rules / Art / Audio / Strings / Effects (3) / Maps (2) / Gameplay Lua (2) / Lua AI (1) / Map generators (1)",
                "Gameplay Lua affects all sides.",
                "Requires: core-pack",
                "Conflicts: old-balance",
                "Load after: base-art",
                "Session-only: changes are not saved to local storage.",
                "Only install mods from sources you trust.",
            ] {
                assert!(
                    text.contains(needle),
                    "missing {needle:?} at {size:?}: {text}"
                );
            }
            let (_, bottom_targets, _) = dialog.view(size, inset(), None, metrics.max_scroll());
            assert_eq!(bottom_targets.stops.len(), 3);
            let close = MenuHit::Manage(Action::ReviewClose);
            let r = bottom_targets.rect_of(&close).unwrap();
            assert_eq!(r.h, 44);
            assert_eq!(bottom_targets.hit(r.centre()), Some(close));
        }
    }

    #[test]
    fn options_alone_are_disclosed_without_implying_lua() {
        let mut m = sample_mod(&[], &[], &[]);
        m.contents = Contents {
            options: true,
            ..Contents::default()
        };
        m.named_ais = 0;
        m.maps = 0;
        m.generators = 0;
        m.effects = 0;
        let mut total = Contents::default();
        total.include(m.contents);
        total.include(Contents::default());
        assert_eq!(total.summary(None), "Options");
        let dialog = ReviewDialog {
            stage: ReviewStage::Review(m),
        };
        let (draw, ..) = dialog.view((320, 480), inset(), None, 0);
        let text = draw.texts().concat();
        assert!(text.contains("Capabilities: Options"));
        assert!(text.contains("No Lua scripts"));
    }

    #[test]
    fn review_stage_handles_no_lua_blocked_install_and_already_installed_close() {
        let m = ReviewMod {
            name: "Pure Rules",
            version: None,
            version_from_catalog: false,
            author: None,
            author_from_catalog: false,
            description: None,
            description_from_catalog: false,
            origin_url: "https://example.com/pure.zip",
            sha256: SAMPLE_SHA,
            bytes: 512,
            target_label: "Yuri's Revenge",
            target_incompatible: true,
            catalog_target_note: None,
            metadata_warning: None,
            libraries: &[],
            has_modules: false,
            contents: Contents {
                rules: true,
                ..Contents::default()
            },
            client_only: false,
            named_ais: 0,
            maps: 0,
            generators: 0,
            effects: 0,
            requires: &[],
            conflicts: &[],
            load_after: &[],
            library_note: Some("Already installed in your local mod library."),
            session_only_note: None,
            install_label: "Install and apply",
            can_install: false,
            add_disabled_label: None,
            can_add_disabled: false,
            add_disabled_note: None,
        };
        let dialog = ReviewDialog {
            stage: ReviewStage::Review(m),
        };
        let (draw, targets, _) = dialog.view((960, 600), inset(), None, 0);
        let text = draw.texts().concat();
        assert!(text.contains("Author: Unknown"), "{text}");
        assert!(text.contains("No Lua scripts"), "{text}");
        assert!(text.contains("Close"), "{text}");
        assert!(!text.contains("Decline"), "{text}");
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::ReviewInstall))
                .is_none()
        );
        assert!(
            targets
                .rect_of(&MenuHit::Manage(Action::ReviewAddDisabled))
                .is_none()
        );
        assert_eq!(targets.stops.len(), 1);
        assert_eq!(targets.stops[0].main, MenuHit::Manage(Action::ReviewClose));
    }

    #[test]
    fn error_stage_exposes_retry_only_when_retryable() {
        for retryable in [true, false] {
            let dialog = ReviewDialog {
                stage: ReviewStage::Error {
                    title: "DOWNLOAD FAILED",
                    message: "Remote host rejected the request.",
                    origin_url: Some("https://example.com/bad.zip"),
                    retryable,
                },
            };
            let (draw, targets, _) = dialog.view((640, 480), inset(), None, 0);
            let text = draw.texts().concat();
            assert!(text.contains("DOWNLOAD FAILED"), "{text}");
            assert!(text.contains("Remote host rejected the request."), "{text}");
            assert!(text.contains("https://example.com/bad.zip"), "{text}");
            assert_eq!(
                targets
                    .rect_of(&MenuHit::Manage(Action::ReviewRetry))
                    .is_some(),
                retryable
            );
            assert!(
                targets
                    .rect_of(&MenuHit::Manage(Action::ReviewClose))
                    .is_some()
            );
        }
    }
}
