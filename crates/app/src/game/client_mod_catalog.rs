//! Remote community mod catalog browsing, digest-verified remote archive
//! fetching, transactional consent staging, and deterministic startup
//! deep-link dispatch.

use std::sync::{Arc, Weak};

use glasnost_mapgen::Pack;
use glasnost_ui::draw::DrawList;
use glasnost_ui::geom::Point;
use glasnost_ui::menu::MenuHit;
use glasnost_ui::mods::catalog::{
    CatalogFeedState, CatalogInstallStatus, CatalogItem, CatalogView,
};
use glasnost_ui::mods::review::{ReviewDialog, ReviewMod, ReviewStage};
use glasnost_ui::mods::{Action, Tab};
use glasnost_ui::shell::Screen;
use glasnost_ui::widget::Nav;

use super::{Client, Job, Key, packages};
use crate::game::mod_catalog::{DEFAULT_CATALOG_URL, MAX_CUSTOM_FEEDS, ModCatalog};
use crate::game::mod_fetch::{FetchError, FetchKind, FetchResponse, RemoteFetcher};
use crate::game::mod_package::{
    self, LOCAL_MAX_MODS, ModLibrary, ModPackage, RemoteMatch, TargetGame, Work,
};
use crate::game::mod_store;
use crate::game::mod_url::{MAX_URL_BYTES, ModLink, ValidatedUrl};

/// Maximum character count accepted in the catalog search query input.
pub(super) const MOD_CATALOG_SEARCH_MAX: usize = 64;

/// Maximum character count accepted in the custom catalog feed URL input.
pub(super) const MOD_CATALOG_FEED_MAX: usize = MAX_URL_BYTES;

/// Non-fatal persistence or session-only notice shown on Mod Manager tabs
/// and main menu status (never prefixed with `"Change failed"`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersistNotice {
    /// Persisted storage could not be read cleanly at startup; writes are suppressed.
    ReadOnly(String),
    /// No persistent mod store is attached for this session.
    NoStore(String),
    /// A persistence write failed (e.g. quota, I/O error, or cross-session conflict).
    WriteFailed(String),
}

impl PersistNotice {
    /// Returns the human-readable notice text for display in UI or menu status.
    pub fn message(&self) -> &str {
        match self {
            Self::ReadOnly(s) | Self::NoStore(s) | Self::WriteFailed(s) => s.as_str(),
        }
    }
}

/// Tracks monotonic generation numbers for asynchronous mod-library
/// persistence writes so stale completions never clobber newer outcomes.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default, Debug)]
pub(crate) struct ModSaveTracker {
    generation: u64,
}

#[cfg(any(target_arch = "wasm32", test))]
impl ModSaveTracker {
    /// Allocates the next generation token for an outgoing persistence write.
    pub(crate) fn begin(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Applies a completed persistence write to `client` if and only if
    /// `generation` matches the latest started write. Returns `true` when the
    /// completion was current and applied, or `false` when stale.
    pub(crate) fn finish(
        &mut self,
        generation: u64,
        result: Result<(), String>,
        client: &mut Client,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        match result {
            Ok(()) => client.mod_persist_succeeded(),
            Err(reason) => {
                log::warn!("web mod library not persisted: {reason}");
                client.mod_persist_failed(reason);
            }
        }
        true
    }
}

/// Advisory metadata captured from a catalog listing before downloading its ZIP.
///
/// Verified `mod.json` fields always take precedence once the archive is
/// downloaded and verified; these fields serve only as labeled `(catalog)`
/// fallbacks or discrepancy notices on the consent screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogMeta {
    /// Mod display name advertised by the catalog feed.
    pub name: String,
    /// Author name advertised by the catalog feed.
    pub author: String,
    /// Version string advertised by the catalog feed.
    pub version: String,
    /// Short summary advertised by the catalog feed.
    pub summary: String,
    /// Advisory target game declared by the catalog feed.
    pub target_game: TargetGame,
}

/// A validated remote mod archive download request from a catalog entry or
/// shareable deep link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteModRequest {
    /// Validated remote URL of the mod `.zip` archive.
    pub url: ValidatedUrl,
    /// Expected lowercase 64-character hex SHA-256 digest.
    pub expected_sha256: String,
    /// Optional exact byte count declared by a catalog entry.
    pub expected_bytes: Option<u32>,
    /// Optional human-readable mod name shown while downloading.
    pub label: Option<String>,
    /// Optional advisory catalog metadata for fallback display and discrepancy checks.
    pub catalog_meta: Option<CatalogMeta>,
}

/// A remote mod archive whose SHA-256 matched `expected_sha256` and whose
/// manifest and contents were verified inside an isolated scratch library.
#[derive(Clone, Debug)]
pub struct VerifiedRemoteMod {
    /// Exact origin URL the archive was fetched from.
    pub origin_url: ValidatedUrl,
    /// Verified lowercase 64-character hex SHA-256 digest.
    pub expected_sha256: String,
    /// Verified, immutable mod package parsed only after digest verification.
    pub package: Arc<ModPackage>,
    /// Optional advisory metadata from the originating catalog entry.
    pub catalog_meta: Option<CatalogMeta>,
}

/// Failure encountered while downloading, verifying, or indexing a remote mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteModError {
    /// Transport, HTTP status, timeout, redirect, or transfer-cap failure.
    Fetch(FetchError),
    /// Downloaded byte length did not match the catalog entry's declared `bytes`.
    SizeMismatch {
        /// Exact byte count declared by the catalog entry.
        expected: u32,
        /// Actual decoded byte count received.
        actual: usize,
    },
    /// Computed SHA-256 digest did not match the pinned digest (rejected before unpacking).
    DigestMismatch {
        /// Expected lowercase 64-character hex SHA-256 digest.
        expected: String,
        /// Actual computed lowercase 64-character hex SHA-256 digest.
        actual: String,
    },
    /// Verified bytes failed ZIP or manifest validation.
    InvalidPackage(String),
    /// Request was cancelled by the user or modal teardown.
    Cancelled,
}

impl RemoteModError {
    /// Uppercase dialog heading describing this failure category.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Fetch(_) => "DOWNLOAD FAILED",
            Self::SizeMismatch { .. } => "SIZE MISMATCH",
            Self::DigestMismatch { .. } => "CHECKSUM MISMATCH",
            Self::InvalidPackage(_) => "INVALID MOD PACKAGE",
            Self::Cancelled => "DOWNLOAD CANCELLED",
        }
    }

    /// Clear actionable error message for display on the review error stage.
    pub fn user_message(&self) -> String {
        match self {
            Self::Fetch(err) => err.user_message(),
            Self::SizeMismatch { expected, actual } => format!(
                "Downloaded ZIP size ({actual} bytes) does not match expected size ({expected} bytes)."
            ),
            Self::DigestMismatch { expected, actual } => format!(
                "SHA-256 checksum mismatch: archive was rejected before unpacking (expected {expected}, got {actual})."
            ),
            Self::InvalidPackage(why) => mod_package::diagnostic(why),
            Self::Cancelled => "Download cancelled.".into(),
        }
    }

    /// Whether retrying the same request may succeed without changing the link.
    pub fn retryable(&self) -> bool {
        match self {
            Self::Fetch(err) => err.retryable(),
            Self::SizeMismatch { .. }
            | Self::DigestMismatch { .. }
            | Self::InvalidPackage(_)
            | Self::Cancelled => false,
        }
    }
}

/// Active text field focus inside the Mod Manager Catalog tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CatalogFocus {
    Search,
    FeedUrl,
}

/// Loading state of the active remote catalog feed.
#[allow(clippy::large_enum_variant)]
pub(super) enum CatalogLoadState {
    Idle,
    Loading,
    Ready(ModCatalog),
    Error(String),
}

/// Mutable state for the Mod Manager Catalog tab.
pub(super) struct CatalogState {
    pub(super) search: String,
    pub(super) compatible_only: bool,
    pub(super) adding_feed: bool,
    pub(super) feed_input: String,
    pub(super) feed_input_error: Option<String>,
    pub(super) focus: Option<CatalogFocus>,
    /// Temporary feed URL supplied by `?catalog=` / `--catalog-url` without
    /// mutating persisted custom feeds.
    pub(super) ephemeral_feed: Option<String>,
    /// Active selection override for an ephemeral feed (when `None`, uses
    /// `settings.catalog_active`).
    pub(super) selected_url: Option<String>,
    /// Canonical URL of the feed currently loaded or being loaded.
    pub(super) loaded_url: Option<String>,
    pub(super) load: CatalogLoadState,
    pub(super) lifetime: Arc<()>,
    pub(super) active_fetch_id: Option<u64>,
    pub(super) reveal: Option<Action>,
}

impl Default for CatalogState {
    fn default() -> Self {
        Self {
            search: String::new(),
            compatible_only: false,
            adding_feed: false,
            feed_input: String::new(),
            feed_input_error: None,
            focus: None,
            ephemeral_feed: None,
            selected_url: None,
            loaded_url: None,
            load: CatalogLoadState::Idle,
            lifetime: Arc::new(()),
            active_fetch_id: None,
            reveal: None,
        }
    }
}

/// Active exclusive remote mod verification and consent modal state.
pub(super) enum RemoteReview {
    Downloading {
        id: u64,
        request: RemoteModRequest,
        _lifetime: Arc<()>,
    },
    Review(VerifiedRemoteMod),
    Error {
        title: &'static str,
        message: String,
        origin_url: Option<String>,
        retry: Option<RemoteModRequest>,
    },
}

#[cfg(not(target_arch = "wasm32"))]
async fn do_fetch(
    _id: u64,
    url: ValidatedUrl,
    kind: FetchKind,
    fetcher: RemoteFetcher,
    lifetime: Weak<()>,
) -> Result<FetchResponse, FetchError> {
    fetcher.fetch(url, kind, lifetime)
}

#[cfg(target_arch = "wasm32")]
async fn do_fetch(
    id: u64,
    url: ValidatedUrl,
    kind: FetchKind,
    fetcher: RemoteFetcher,
    lifetime: Weak<()>,
) -> Result<FetchResponse, FetchError> {
    if lifetime.upgrade().is_none() {
        return Err(FetchError::Cancelled);
    }
    let res = (fetcher.fetch)(id, url, kind).await;
    if lifetime.upgrade().is_none() {
        return Err(FetchError::Cancelled);
    }
    res
}

/// Downloads and validates a static-JSON community mod catalog feed.
pub(super) async fn fetch_catalog(
    id: u64,
    url: ValidatedUrl,
    fetcher: RemoteFetcher,
    lifetime: Weak<()>,
) -> Result<ModCatalog, FetchError> {
    if lifetime.upgrade().is_none() {
        return Err(FetchError::Cancelled);
    }
    let resp = do_fetch(id, url, FetchKind::Catalog, fetcher, lifetime.clone()).await?;
    if lifetime.upgrade().is_none() {
        return Err(FetchError::Cancelled);
    }
    ModCatalog::parse_json(&resp.bytes, &resp.url).map_err(FetchError::Other)
}

/// Downloads a remote mod ZIP, verifies its SHA-256 digest **before** opening
/// or indexing the ZIP, and parses it inside an isolated scratch library.
pub(super) async fn fetch_remote_mod(
    id: u64,
    request: RemoteModRequest,
    fetcher: RemoteFetcher,
    lifetime: Weak<()>,
) -> Result<VerifiedRemoteMod, RemoteModError> {
    if lifetime.upgrade().is_none() {
        return Err(RemoteModError::Cancelled);
    }
    if !mod_store::valid_sha256(&request.expected_sha256) {
        return Err(RemoteModError::Fetch(FetchError::InvalidUrl(
            "Expected a valid 64-character lowercase hex SHA-256 digest.".into(),
        )));
    }
    // Keep the wire cap at FetchKind::ModZip (MAX_BYTES = 64 MiB) so gzip
    // framing overhead never falsely rejects smaller valid ZIPs; enforce
    // declared catalog byte length after transfer and decompression.
    let resp = do_fetch(
        id,
        request.url.clone(),
        FetchKind::ModZip,
        fetcher,
        lifetime.clone(),
    )
    .await
    .map_err(|e| match e {
        FetchError::Cancelled => RemoteModError::Cancelled,
        other => RemoteModError::Fetch(other),
    })?;

    if lifetime.upgrade().is_none() {
        return Err(RemoteModError::Cancelled);
    }
    if let Some(expected) = request.expected_bytes
        && resp.bytes.len() != expected as usize
    {
        return Err(RemoteModError::SizeMismatch {
            expected,
            actual: resp.bytes.len(),
        });
    }

    let mut work = Work::until_cancelled(lifetime.clone());
    let file_info = work.file_info(&resp.bytes).await.map_err(|why| {
        if lifetime.upgrade().is_none() {
            RemoteModError::Cancelled
        } else {
            RemoteModError::InvalidPackage(why)
        }
    })?;

    let actual_sha = glasnost_net::sim::hex(&file_info.digest);
    if actual_sha != request.expected_sha256 {
        return Err(RemoteModError::DigestMismatch {
            expected: request.expected_sha256,
            actual: actual_sha,
        });
    }

    // Parse ONLY AFTER the SHA-256 digest matches, inside a scratch library
    // so live library and draft state can never be polluted.
    let mut scratch = ModLibrary::default();
    scratch
        .import_hashed(resp.bytes, file_info, &mut work)
        .await
        .map_err(|why| {
            if lifetime.upgrade().is_none() {
                RemoteModError::Cancelled
            } else {
                RemoteModError::InvalidPackage(why)
            }
        })?;
    let package =
        scratch.entries.pop().map(|e| e.package).ok_or_else(|| {
            RemoteModError::InvalidPackage("Mod archive produced no package.".into())
        })?;

    Ok(VerifiedRemoteMod {
        origin_url: resp.url,
        expected_sha256: request.expected_sha256,
        package,
        catalog_meta: request.catalog_meta,
    })
}

fn pack_label(pack: Pack) -> &'static str {
    match pack {
        Pack::Free => "Free Pack",
        Pack::Yuri => "Yuri's Revenge",
    }
}

impl Client {
    /// Overrides the built-in curated catalog URL (used by the hosted site to
    /// point to its same-origin `mods/catalog.json`, and by tests).
    pub fn set_default_catalog_url(&mut self, url: String) {
        if let Ok(valid) = ValidatedUrl::parse(url.trim()) {
            self.default_catalog_url = valid.as_str().to_owned();
        }
    }

    /// Configures a startup `?mod=<url>&sha256=<hex>` / `--mod-url` deep link
    /// (or validation error) to open once startup hydration settles.
    pub fn set_startup_mod_link(&mut self, link: Option<Result<ModLink, String>>) {
        self.pending_mod_link = link;
    }

    /// Configures a startup `?catalog=<url>` / `--catalog-url` deep link (or
    /// validation error) to open once startup hydration settles.
    pub fn set_startup_catalog_url(&mut self, url: Option<Result<ValidatedUrl, String>>) {
        self.pending_catalog_url = url;
    }

    /// Marks whether a browser `#invite=` payload is waiting to open once
    /// startup hydration and any higher-priority mod/catalog deep links settle.
    pub fn set_pending_browser_invite(&mut self, _pending: bool) {
        #[cfg(any(target_arch = "wasm32", test))]
        {
            self.pending_browser_invite = _pending;
        }
    }

    /// Overrides the remote HTTP(S) transport (platform web `fetch()` bridge
    /// or deterministic in-memory test transport).
    pub fn set_remote_fetcher(&mut self, fetcher: RemoteFetcher) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.remote_fetcher = fetcher;
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.remote_fetcher = Some(fetcher);
        }
    }

    /// Records whether the web IndexedDB mod store is attached for this
    /// session, arming startup hydration when `attached == true`.
    pub fn set_web_mod_store_attached(&mut self, attached: bool) {
        self.web_mod_store_attached = attached;
        if attached {
            self.mod_store_restored = false;
        } else if self.mod_store.is_none() {
            self.mod_store_restored = true;
        }
    }

    /// Consumes the remount flag requesting a fresh browser IndexedDB load.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(in crate::game) fn take_needs_web_mod_reload(&mut self) -> bool {
        std::mem::take(&mut self.needs_web_mod_reload)
    }

    /// Whether this client currently has an active writable persistent mod
    /// store (desktop file store or browser IndexedDB, not in read-only mode).
    pub fn has_persistent_mod_store(&self) -> bool {
        (self.mod_store.is_some() || self.web_mod_store_attached) && !self.mod_store_read_only
    }

    /// Whether unapplied mod changes exist (either a dirty Mod Manager draft
    /// or unapplied enabled mods left in `self.library` after a failed startup
    /// restore).
    pub fn has_pending_selection(&self) -> bool {
        if let Some(editor) = &self.editor {
            !editor.draft.same_list(&self.library)
                || !editor.draft.matches_set(self.package.as_deref())
        } else {
            !self.library.matches_set(self.package.as_deref())
        }
    }

    /// Current non-fatal persistence or session-only notice text, if any.
    pub(super) fn persist_notice_text(&self) -> Option<&str> {
        self.mod_persist_notice.as_ref().map(PersistNotice::message)
    }

    /// Returns a non-sensitive probe tag describing the active persistence
    /// notice (`"none"`, `"readonly"`, `"nostore"`, or `"write_failed"`).
    #[cfg(any(target_arch = "wasm32", test))]
    pub(in crate::game) fn persist_notice_kind(&self) -> &'static str {
        match &self.mod_persist_notice {
            None => "none",
            Some(PersistNotice::ReadOnly(_)) => "readonly",
            Some(PersistNotice::NoStore(_)) => "nostore",
            Some(PersistNotice::WriteFailed(_)) => "write_failed",
        }
    }

    /// Records a persistence write failure unless storage is already in
    /// read-only protection mode.
    pub fn mod_persist_failed(&mut self, reason: String) {
        if self.mod_store_read_only
            || matches!(self.mod_persist_notice, Some(PersistNotice::ReadOnly(_)))
        {
            return;
        }
        let msg =
            format!("Saved for this session only: could not write local mod storage ({reason}).");
        self.mod_persist_notice = Some(PersistNotice::WriteFailed(msg));
        if self.editor.is_none() && self.remote_review.is_none() {
            self.surface_persist_notice_on_status();
        }
    }

    /// Clears a transient write-failure notice after a subsequent persistence
    /// write succeeds, preserving read-only and session-only notices.
    pub fn mod_persist_succeeded(&mut self) {
        if let Some(PersistNotice::WriteFailed(prev)) = &self.mod_persist_notice {
            let prev = prev.clone();
            self.mod_persist_notice = None;
            if self.status == prev {
                if let Some(i) = &self.install {
                    self.status = packages::ready(i, self.active_mod());
                } else {
                    self.status.clear();
                }
            } else if let Some(stripped) = self.status.strip_suffix(&format!(" {prev}")) {
                self.status = stripped.to_owned();
            }
        }
    }

    pub(super) fn surface_persist_notice_on_status(&mut self) {
        if self.mount_failed || self.pending_mount_error.is_some() {
            return;
        }
        let Some(notice) = self.persist_notice_text().map(str::to_owned) else {
            return;
        };
        if self.status.starts_with("Could not ") || self.status.starts_with("Loading failed") {
            return;
        }
        if self.status.is_empty() || self.status == "Loading saved mod library..." {
            self.status = notice;
        } else if !self.status.contains(&notice) {
            self.status = format!("{} {notice}", self.status);
        }
    }

    pub(super) fn preserve_pending_mount_error(&mut self) {
        if self.pending_restore_library.is_some() {
            return;
        }
        if let Some(err) = self.pending_mount_error.take() {
            if self.status.is_empty() || self.status == "Loading saved mod library..." {
                self.status = err;
            } else if !self.status.contains(&err) {
                self.status = format!("{err} ({})", self.status);
            }
        }
    }

    fn next_fetch_id(&mut self) -> u64 {
        self.next_remote_fetch_id = self.next_remote_fetch_id.wrapping_add(1).max(1);
        self.next_remote_fetch_id
    }

    fn abort_remote_fetch(&self, _id: u64) {
        #[cfg(target_arch = "wasm32")]
        if let Some(fetcher) = self.remote_fetcher {
            (fetcher.abort)(_id);
        }
    }

    fn current_remote_fetcher(&self) -> Result<RemoteFetcher, FetchError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Ok(self.remote_fetcher.clone())
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.remote_fetcher.ok_or_else(|| {
                FetchError::Other("Remote downloads are not configured in this build.".into())
            })
        }
    }

    fn curated_catalog_url(&self) -> String {
        ValidatedUrl::parse(self.default_catalog_url.trim())
            .map(|u| u.as_str().to_owned())
            .unwrap_or_else(|_| DEFAULT_CATALOG_URL.to_owned())
    }

    pub(super) fn catalog_feed_urls(&self) -> Vec<String> {
        let mut feeds = vec![self.curated_catalog_url()];
        for feed in &self.settings.catalog_feeds {
            if let Ok(valid) = ValidatedUrl::parse(feed.trim()) {
                let s = valid.as_str().to_owned();
                if !feeds.contains(&s) {
                    feeds.push(s);
                }
            }
        }
        if let Some(eph) = &self.catalog.ephemeral_feed
            && !feeds.contains(eph)
        {
            feeds.push(eph.clone());
        }
        feeds
    }

    fn active_catalog_feed_index(&self, feeds: &[String]) -> usize {
        if let Some(selected) = &self.catalog.selected_url
            && let Some(idx) = feeds.iter().position(|u| u == selected)
        {
            return idx;
        }
        if !self.settings.catalog_active.is_empty()
            && let Some(idx) = feeds
                .iter()
                .position(|u| u == &self.settings.catalog_active)
        {
            return idx;
        }
        0
    }

    fn can_remove_catalog_feed(&self, url: &str) -> bool {
        url != self.curated_catalog_url()
            && (self.settings.catalog_feeds.iter().any(|u| u == url)
                || self.catalog.ephemeral_feed.as_deref() == Some(url))
    }

    pub(super) fn cancel_catalog_fetch(&mut self) {
        if let Some(id) = self.catalog.active_fetch_id.take() {
            self.abort_remote_fetch(id);
            self.catalog.lifetime = Arc::new(());
            if matches!(self.job, Some(Job::FetchCatalog { .. })) {
                self.job = None;
            }
            if self.remote_ticket.take().is_some() {
                self.busy = false;
            }
            if matches!(self.catalog.load, CatalogLoadState::Loading) {
                self.catalog.load = CatalogLoadState::Idle;
                self.catalog.loaded_url = None;
            }
        }
    }

    /// Pure teardown of the exclusive remote mod review modal (no startup dispatch).
    pub(super) fn clear_remote_review(&mut self) {
        let old = self.remote_review.take();
        if let Some(RemoteReview::Downloading { id, .. }) = old {
            self.abort_remote_fetch(id);
            if matches!(self.job, Some(Job::FetchRemoteMod { .. })) {
                self.job = None;
            }
            if self.remote_ticket.take().is_some() {
                self.busy = false;
            }
        } else if matches!(self.job, Some(Job::FetchRemoteMod { .. })) {
            self.job = None;
            self.remote_ticket = None;
            self.busy = false;
        }
        self.reset_mod_controls();
    }

    /// User Decline / Close / Escape / Cancel on the remote review modal:
    /// tears down the modal and then advances any pending startup queue.
    pub(super) fn close_remote_review(&mut self) {
        self.clear_remote_review();
        self.dispatch_pending_startup();
    }

    pub(super) fn start_catalog_fetch(&mut self) {
        self.cancel_catalog_fetch();
        let feeds = self.catalog_feed_urls();
        let idx = self.active_catalog_feed_index(&feeds);
        let raw_url = feeds[idx].clone();
        self.catalog.loaded_url = Some(raw_url.clone());
        let url = match ValidatedUrl::parse(&raw_url) {
            Ok(u) => u,
            Err(why) => {
                self.catalog.load = CatalogLoadState::Error(why);
                return;
            }
        };
        let fetcher = match self.current_remote_fetcher() {
            Ok(f) => f,
            Err(err) => {
                self.catalog.load = CatalogLoadState::Error(err.user_message());
                return;
            }
        };
        let id = self.next_fetch_id();
        self.catalog.lifetime = Arc::new(());
        self.catalog.active_fetch_id = Some(id);
        self.catalog.load = CatalogLoadState::Loading;
        self.begin_job(Job::FetchCatalog {
            id,
            url,
            fetcher,
            ticket: Arc::new(()),
            lifetime: Arc::downgrade(&self.catalog.lifetime),
        });
    }

    /// Starts downloading and verifying a remote mod archive inside the
    /// exclusive consent review modal.
    pub(super) fn start_remote_mod_download(&mut self, request: RemoteModRequest) {
        self.cancel_catalog_fetch();
        if let Some(RemoteReview::Downloading { id, .. }) = self.remote_review.take() {
            self.abort_remote_fetch(id);
        }
        self.reset_mod_controls();
        let fetcher = match self.current_remote_fetcher() {
            Ok(f) => f,
            Err(err) => {
                self.remote_review = Some(RemoteReview::Error {
                    title: "DOWNLOAD FAILED",
                    message: err.user_message(),
                    origin_url: Some(request.url.as_str().to_owned()),
                    retry: None,
                });
                return;
            }
        };
        let id = self.next_fetch_id();
        let lifetime = Arc::new(());
        let weak = Arc::downgrade(&lifetime);
        let job_request = request.clone();
        self.remote_review = Some(RemoteReview::Downloading {
            id,
            request,
            _lifetime: lifetime,
        });
        self.begin_job(Job::FetchRemoteMod {
            id,
            request: job_request,
            fetcher,
            ticket: Arc::new(()),
            lifetime: weak,
        });
    }

    pub(super) fn catalog_fetched(&mut self, result: Result<ModCatalog, FetchError>) {
        self.catalog.active_fetch_id = None;
        match result {
            Ok(catalog) => {
                self.catalog.loaded_url = Some(catalog.feed_url.as_str().to_owned());
                self.catalog.load = CatalogLoadState::Ready(catalog);
                self.reset_mod_controls();
            }
            Err(FetchError::Cancelled) => {
                if matches!(self.catalog.load, CatalogLoadState::Loading) {
                    self.catalog.load = CatalogLoadState::Idle;
                    self.catalog.loaded_url = None;
                }
            }
            Err(err) => {
                self.catalog.load = CatalogLoadState::Error(err.user_message());
                self.reset_mod_controls();
            }
        }
    }

    pub(super) fn remote_mod_fetched(&mut self, result: Result<VerifiedRemoteMod, RemoteModError>) {
        let Some(RemoteReview::Downloading { request, .. }) = self.remote_review.take() else {
            return;
        };
        self.reset_mod_controls();
        match result {
            Ok(verified) => {
                self.remote_review = Some(RemoteReview::Review(verified));
            }
            Err(RemoteModError::Cancelled) => {}
            Err(err) => {
                let retry = err.retryable().then_some(request.clone());
                self.remote_review = Some(RemoteReview::Error {
                    title: err.title(),
                    message: err.user_message(),
                    origin_url: Some(request.url.as_str().to_owned()),
                    retry,
                });
            }
        }
    }

    /// Panic-recovery path when the native loader unwinds during a remote fetch job.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn remote_job_failed(&mut self) {
        if let Some(RemoteReview::Downloading { request, .. }) = self.remote_review.take() {
            self.reset_mod_controls();
            self.remote_review = Some(RemoteReview::Error {
                title: "DOWNLOAD FAILED",
                message: "The remote download worker stopped unexpectedly. Try again.".into(),
                origin_url: Some(request.url.as_str().to_owned()),
                retry: Some(request),
            });
            return;
        }
        if self.catalog.active_fetch_id.take().is_some() {
            self.catalog.load = CatalogLoadState::Error(
                "The catalog loader stopped unexpectedly. Try Refresh.".into(),
            );
            self.reset_mod_controls();
        }
    }

    pub(super) fn open_catalog_tab(&mut self) {
        if self.editor.is_none() {
            self.open_mod_manager(self.library.clone());
        }
        self.catalog.focus = None;
        self.catalog.adding_feed = false;
        self.catalog.feed_input_error = None;
        self.reset_mod_controls();
        if let Some(editor) = &mut self.editor {
            editor.tab = Tab::Catalog;
        }
        let feeds = self.catalog_feed_urls();
        let idx = self.active_catalog_feed_index(&feeds);
        let active_url = feeds[idx].as_str();
        if self.catalog.loaded_url.as_deref() != Some(active_url)
            || matches!(self.catalog.load, CatalogLoadState::Idle)
        {
            self.start_catalog_fetch();
        }
    }

    pub(super) fn switch_to_installed_tab(&mut self) {
        self.cancel_catalog_fetch();
        self.catalog.focus = None;
        self.catalog.adding_feed = false;
        self.catalog.feed_input_error = None;
        self.reset_mod_controls();
        if let Some(editor) = &mut self.editor {
            editor.tab = Tab::Installed;
        }
    }

    pub(super) fn filtered_catalog_indices(&self) -> Vec<usize> {
        let CatalogLoadState::Ready(catalog) = &self.catalog.load else {
            return Vec::new();
        };
        let pack = self.active_pack();
        catalog
            .mods
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.matches_query(&self.catalog.search)
                    && (!self.catalog.compatible_only
                        || pack.is_none_or(|p| entry.target_game.matches(p)))
            })
            .map(|(idx, _)| idx)
            .collect()
    }

    fn submit_catalog_feed(&mut self) {
        let raw = self.catalog.feed_input.trim().to_owned();
        let valid = match ValidatedUrl::parse(&raw) {
            Ok(u) => u,
            Err(why) => {
                self.catalog.feed_input_error = Some(why);
                return;
            }
        };
        let canonical = valid.as_str().to_owned();
        let curated = self.curated_catalog_url();
        if canonical == curated {
            self.settings.catalog_active.clear();
            self.catalog.selected_url = None;
            self.settings_changed();
        } else if self.settings.catalog_feeds.contains(&canonical) {
            self.settings.catalog_active = canonical;
            self.catalog.selected_url = None;
            self.settings_changed();
        } else {
            if self.settings.catalog_feeds.len() >= MAX_CUSTOM_FEEDS {
                self.catalog.feed_input_error = Some(format!(
                    "Keep up to {MAX_CUSTOM_FEEDS} custom feeds. Remove one first."
                ));
                return;
            }
            self.settings.catalog_feeds.push(canonical.clone());
            self.settings.catalog_active = canonical;
            self.catalog.selected_url = None;
            self.settings_changed();
        }
        self.catalog.adding_feed = false;
        self.catalog.feed_input.clear();
        self.catalog.feed_input_error = None;
        self.catalog.focus = None;
        self.start_catalog_fetch();
    }

    /// Handles tab switching and all Catalog tab actions.
    pub(super) fn catalog_action(&mut self, action: Action) {
        match action {
            Action::Tab(Tab::Installed) => {
                self.switch_to_installed_tab();
                return;
            }
            Action::Tab(Tab::Catalog) | Action::OpenCatalog => {
                self.open_catalog_tab();
                return;
            }
            _ => {}
        }
        if self.busy {
            return;
        }
        match action {
            Action::CatalogSearchField => {
                self.catalog.focus = Some(CatalogFocus::Search);
                if self.touch_seen {
                    self.pending_typing_scroll = true;
                }
            }
            Action::CatalogClearSearch => {
                self.catalog.search.clear();
                self.catalog.focus = None;
            }
            Action::CatalogCompatibleOnly => {
                self.catalog.focus = None;
                self.catalog.compatible_only = !self.catalog.compatible_only;
            }
            Action::CatalogRefresh | Action::CatalogRetry => {
                self.catalog.focus = None;
                self.start_catalog_fetch();
            }
            Action::CatalogNextFeed => {
                self.catalog.focus = None;
                let feeds = self.catalog_feed_urls();
                if feeds.len() > 1 {
                    let cur = self.active_catalog_feed_index(&feeds);
                    let next_url = feeds[(cur + 1) % feeds.len()].clone();
                    if next_url == self.curated_catalog_url() {
                        self.settings.catalog_active.clear();
                        self.catalog.selected_url = None;
                        self.settings_changed();
                    } else if self.settings.catalog_feeds.contains(&next_url) {
                        self.settings.catalog_active = next_url;
                        self.catalog.selected_url = None;
                        self.settings_changed();
                    } else {
                        self.catalog.selected_url = Some(next_url);
                    }
                    self.start_catalog_fetch();
                }
            }
            Action::CatalogToggleAddFeed => {
                self.catalog.adding_feed = !self.catalog.adding_feed;
                self.catalog.feed_input_error = None;
                if self.catalog.adding_feed {
                    self.catalog.focus = Some(CatalogFocus::FeedUrl);
                    self.catalog.reveal = Some(Action::CatalogFeedUrlField);
                    if self.touch_seen {
                        self.pending_typing_scroll = true;
                    }
                } else {
                    self.catalog.focus = None;
                }
            }
            Action::CatalogFeedUrlField => {
                if self.catalog.adding_feed {
                    self.catalog.focus = Some(CatalogFocus::FeedUrl);
                    if self.touch_seen {
                        self.pending_typing_scroll = true;
                    }
                }
            }
            Action::CatalogAddFeed => {
                if self.catalog.adding_feed {
                    self.submit_catalog_feed();
                }
            }
            Action::CatalogRemoveFeed => {
                self.catalog.focus = None;
                let feeds = self.catalog_feed_urls();
                let idx = self.active_catalog_feed_index(&feeds);
                let active = feeds[idx].clone();
                if self.can_remove_catalog_feed(&active) {
                    self.settings.catalog_feeds.retain(|u| u != &active);
                    if self.catalog.ephemeral_feed.as_deref() == Some(active.as_str()) {
                        self.catalog.ephemeral_feed = None;
                    }
                    self.settings.catalog_active.clear();
                    self.catalog.selected_url = None;
                    self.settings_changed();
                    self.start_catalog_fetch();
                }
            }
            Action::CatalogDownload(display_idx) => {
                self.catalog.focus = None;
                let indices = self.filtered_catalog_indices();
                let Some(&entry_idx) = indices.get(display_idx) else {
                    return;
                };
                let CatalogLoadState::Ready(catalog) = &self.catalog.load else {
                    return;
                };
                let Some(entry) = catalog.mods.get(entry_idx) else {
                    return;
                };
                let request = RemoteModRequest {
                    url: entry.url.clone(),
                    expected_sha256: entry.sha256.clone(),
                    expected_bytes: Some(entry.bytes),
                    label: Some(entry.name.clone()),
                    catalog_meta: Some(CatalogMeta {
                        name: entry.name.clone(),
                        author: entry.author.clone(),
                        version: entry.version.clone(),
                        summary: entry.summary.clone(),
                        target_game: entry.target_game,
                    }),
                };
                self.start_remote_mod_download(request);
            }
            _ => {}
        }
    }

    pub(super) fn mod_catalog_typing(&self) -> bool {
        self.shell.screen == Screen::Menu
            && self.remote_review.is_none()
            && self.editor.as_ref().is_some_and(|e| e.tab == Tab::Catalog)
            && !self.busy
            && self.catalog.focus.is_some()
    }

    pub(super) fn mod_catalog_key(&mut self, k: Key) -> bool {
        if !self.mod_catalog_typing() {
            return false;
        }
        match (self.catalog.focus, k) {
            (Some(CatalogFocus::Search), Key::Backspace) => {
                self.catalog.search.pop();
                true
            }
            (Some(CatalogFocus::FeedUrl), Key::Backspace) => {
                self.catalog.feed_input.pop();
                self.catalog.feed_input_error = None;
                true
            }
            (Some(CatalogFocus::Search), Key::Enter) => {
                self.catalog.focus = None;
                true
            }
            (Some(CatalogFocus::FeedUrl), Key::Enter) => {
                self.submit_catalog_feed();
                true
            }
            (Some(_), Key::Escape) => {
                self.catalog.focus = None;
                true
            }
            _ => false,
        }
    }

    pub(super) fn mod_catalog_typed(&mut self, text: &str) {
        if !self.mod_catalog_typing() {
            return;
        }
        match self.catalog.focus {
            Some(CatalogFocus::Search) => {
                for c in text.chars() {
                    if self.catalog.search.chars().count() < MOD_CATALOG_SEARCH_MAX {
                        self.catalog.search.push(c);
                    }
                }
            }
            Some(CatalogFocus::FeedUrl) => {
                for c in text.chars() {
                    if self.catalog.feed_input.len() + c.len_utf8() <= MOD_CATALOG_FEED_MAX {
                        self.catalog.feed_input.push(c);
                    }
                }
                self.catalog.feed_input_error = None;
            }
            None => {}
        }
    }

    pub(super) fn set_catalog_mobile_text(&mut self, clean: &str) {
        match self.catalog.focus {
            Some(CatalogFocus::Search) => {
                self.catalog.search = clean.chars().take(MOD_CATALOG_SEARCH_MAX).collect();
            }
            Some(CatalogFocus::FeedUrl) => {
                let mut out = String::new();
                for c in clean.chars() {
                    if out.len() + c.len_utf8() > MOD_CATALOG_FEED_MAX {
                        break;
                    }
                    out.push(c);
                }
                self.catalog.feed_input = out;
                self.catalog.feed_input_error = None;
            }
            None => {}
        }
    }

    pub(super) fn dismiss_catalog_typing(&mut self) {
        self.catalog.focus = None;
    }

    pub(super) fn catalog_frame(&mut self, hover: Option<Point>) -> DrawList {
        let size = self.ui_size();
        let safe = self.effective_safe();
        let feeds = self.catalog_feed_urls();
        let feed_index = self.active_catalog_feed_index(&feeds);
        let feed_url = feeds[feed_index].clone();
        let can_remove_feed = self.can_remove_catalog_feed(&feed_url);
        let active_pack = self.active_pack();
        let reveal = self.catalog.reveal.take().or_else(|| {
            let editor = self.editor.as_mut()?;
            match (std::mem::take(&mut editor.reveal), self.menu_focus.at) {
                (true, Some(MenuHit::Manage(action))) => Some(action),
                _ => None,
            }
        });
        let base_lib = self.editor.as_ref().map_or(&self.library, |e| &e.draft);
        let installed_count = base_lib.entries.len();

        let indices = self.filtered_catalog_indices();
        let advisories: Vec<Option<String>> = match &self.catalog.load {
            CatalogLoadState::Ready(catalog) => indices
                .iter()
                .map(|&idx| {
                    let target = catalog.mods[idx].target_game;
                    active_pack
                        .filter(|&p| !target.matches(p))
                        .map(|_| format!("Catalog targets {}", target.label()))
                })
                .collect(),
            _ => Vec::new(),
        };
        let statuses: Vec<CatalogInstallStatus> = match &self.catalog.load {
            CatalogLoadState::Ready(catalog) => indices
                .iter()
                .map(|&idx| {
                    let entry = &catalog.mods[idx];
                    if let Some(local) = base_lib
                        .entries
                        .iter()
                        .find(|e| e.package.sha256_hex() == entry.sha256)
                    {
                        if local.enabled {
                            CatalogInstallStatus::InstalledActive
                        } else {
                            CatalogInstallStatus::InstalledDisabled
                        }
                    } else if base_lib.entries.iter().any(|e| {
                        e.package.name().eq_ignore_ascii_case(&entry.name)
                            || e.package.effective_id().eq_ignore_ascii_case(&entry.id)
                    }) {
                        CatalogInstallStatus::UpdateAvailable
                    } else {
                        CatalogInstallStatus::Available
                    }
                })
                .collect(),
            _ => Vec::new(),
        };

        let hide_footer = (self.touch_seen || self.keyboard_inset > 0) && self.mod_catalog_typing();
        let render = |this: &Self, scroll: i32, reveal: Option<Action>| {
            let (feed_name, total_count, state) = match &this.catalog.load {
                CatalogLoadState::Idle => (
                    if feed_index == 0 {
                        "Official Mod Catalog"
                    } else {
                        "Custom Catalog Feed"
                    },
                    0,
                    CatalogFeedState::Idle,
                ),
                CatalogLoadState::Loading => (
                    if feed_index == 0 {
                        "Official Mod Catalog"
                    } else {
                        "Custom Catalog Feed"
                    },
                    0,
                    CatalogFeedState::Loading,
                ),
                CatalogLoadState::Error(msg) => (
                    if feed_index == 0 {
                        "Official Mod Catalog"
                    } else {
                        "Custom Catalog Feed"
                    },
                    0,
                    CatalogFeedState::Error(msg.as_str()),
                ),
                CatalogLoadState::Ready(catalog) => {
                    let items: Vec<CatalogItem<'_>> = indices
                        .iter()
                        .enumerate()
                        .map(|(i, &idx)| {
                            let entry = &catalog.mods[idx];
                            CatalogItem {
                                name: &entry.name,
                                version: &entry.version,
                                author: &entry.author,
                                summary: &entry.summary,
                                tags: &entry.tags,
                                target: entry.target_game.label(),
                                target_advisory: advisories[i].as_deref(),
                                bytes: entry.bytes,
                                status: statuses[i],
                            }
                        })
                        .collect();
                    (
                        catalog.name.as_str(),
                        catalog.mods.len(),
                        CatalogFeedState::Ready(items),
                    )
                }
            };
            CatalogView {
                feed_name,
                feed_url: &feed_url,
                feed_index,
                feed_count: feeds.len(),
                can_remove_feed,
                adding_feed: this.catalog.adding_feed,
                feed_input: &this.catalog.feed_input,
                feed_input_focused: this.catalog.focus == Some(CatalogFocus::FeedUrl),
                feed_input_error: this.catalog.feed_input_error.as_deref(),
                search: &this.catalog.search,
                search_focused: this.catalog.focus == Some(CatalogFocus::Search),
                compatible_only: this.catalog.compatible_only,
                total_count,
                state,
                installed_count,
                capacity: LOCAL_MAX_MODS,
                notice: this.persist_notice_text(),
                busy: this.busy,
                hide_footer,
            }
            .view(size, safe, hover, scroll, reveal)
        };

        let (mut draw, targets, mut metrics, scroll) = render(self, self.screen_scroll, reveal);
        self.screen_scroll = scroll;
        self.update_scroll_metrics(metrics);
        self.menu_targets = targets;

        if std::mem::take(&mut self.pending_typing_scroll) && self.reveal_active_typing_rect() {
            let (d2, t2, m2, s2) = render(self, self.screen_scroll, None);
            draw = d2;
            metrics = m2;
            self.screen_scroll = s2;
            self.update_scroll_metrics(metrics);
            self.menu_targets = t2;
        }

        if matches!(self.menu_focus.at, Some(MenuHit::Manage(a)) if a.in_list()) {
            let mut mark = DrawList::new();
            self.menu_focus.mark(&mut mark, &self.menu_targets);
            draw.clipped(metrics.viewport, mark);
        } else {
            self.menu_focus.mark(&mut draw, &self.menu_targets);
        }
        draw
    }

    // Apply the same standalone generator restriction to the displayed actions
    // and their handlers. Disabled rows and unapplied drafts count as well.
    fn stage_remote_mod(
        &self,
        library: &ModLibrary,
        pkg: &Arc<ModPackage>,
        enabled: bool,
    ) -> Result<(ModLibrary, usize), String> {
        let staged = library.stage_remote(pkg.clone(), enabled)?;
        if self.lua_map.is_some() && !staged.0.all_local_cosmetic_only() {
            return Err(packages::LUA_MAP_COSMETIC_ONLY.into());
        }
        Ok(staged)
    }

    /// Renders the exclusive remote mod consent and verification modal.
    pub(super) fn remote_review_frame(&mut self, hover: Option<Point>) -> DrawList {
        let size = self.ui_size();
        let safe = self.effective_safe();
        let Some(review) = &self.remote_review else {
            return DrawList::new();
        };
        let (mut draw, targets, metrics) = match review {
            RemoteReview::Downloading { request, .. } => ReviewDialog {
                stage: ReviewStage::Downloading {
                    origin_url: request.url.as_str(),
                    expected_sha256: &request.expected_sha256,
                    label: request.label.as_deref(),
                },
            }
            .view(size, safe, hover, self.screen_scroll),
            RemoteReview::Error {
                title,
                message,
                origin_url,
                retry,
            } => ReviewDialog {
                stage: ReviewStage::Error {
                    title,
                    message,
                    origin_url: origin_url.as_deref(),
                    retryable: retry.is_some(),
                },
            }
            .view(size, safe, hover, self.screen_scroll),
            RemoteReview::Review(verified) => {
                let pkg = &verified.package;
                let active_pack = self.active_pack();
                let manifest_target = pkg.target_game();
                let target_incompatible =
                    active_pack.is_some_and(|pack| !manifest_target.matches(pack));
                let meta = verified.catalog_meta.as_ref();

                let version = pkg.version().or_else(|| meta.map(|m| m.version.as_str()));
                let version_from_catalog = pkg.version().is_none() && meta.is_some();
                let author = pkg.author().or_else(|| meta.map(|m| m.author.as_str()));
                let author_from_catalog = pkg.author().is_none() && meta.is_some();
                let description = pkg
                    .description()
                    .or_else(|| meta.map(|m| m.summary.as_str()));
                let description_from_catalog = pkg.description().is_none() && meta.is_some();

                let catalog_target_note = meta
                    .filter(|m| manifest_target.is_any() && !m.target_game.is_any())
                    .map(|m| {
                        format!(
                            "Target: {} (catalog; manifest allows any)",
                            m.target_game.label()
                        )
                    });
                let metadata_warning = meta
                    .filter(|m| {
                        !pkg.name().eq_ignore_ascii_case(&m.name)
                            || pkg
                                .author()
                                .is_some_and(|a| !a.eq_ignore_ascii_case(&m.author))
                            || (!manifest_target.is_any()
                                && !m.target_game.is_any()
                                && manifest_target != m.target_game)
                    })
                    .map(|_| {
                        "Catalog metadata differs from verified mod.json (verified manifest takes precedence)."
                    });

                let base_lib = self.editor.as_ref().map_or(&self.library, |e| &e.draft);
                let pending_selection = self.has_pending_selection();
                let conflict = base_lib.find_remote_conflict(pkg);
                let stage_on = self.stage_remote_mod(base_lib, pkg, true);
                let stage_off = self.stage_remote_mod(base_lib, pkg, false);

                let (
                    install_label,
                    can_install,
                    add_disabled_label,
                    can_add_disabled,
                    library_note,
                    add_disabled_note,
                ) = if pending_selection {
                    let can_install = !target_incompatible
                        && stage_on.is_ok()
                        && !matches!(conflict, RemoteMatch::Exact { enabled: true, .. });
                    let can_add_disabled =
                        !matches!(conflict, RemoteMatch::Exact { .. }) && stage_off.is_ok();
                    let add_disabled_label =
                        if matches!(conflict, RemoteMatch::Exact { enabled: true, .. }) {
                            None
                        } else {
                            Some("Stage disabled in draft")
                        };
                    let mut notes: Vec<String> = Vec::new();
                    if target_incompatible && let Some(pack) = active_pack {
                        notes.push(format!(
                            "{} targets {}, not {}.",
                            pkg.name(),
                            manifest_target.label(),
                            pack_label(pack)
                        ));
                    }
                    match &conflict {
                        RemoteMatch::Exact { enabled: true, .. } => {
                            notes.push("Already staged and enabled in your draft.".into());
                        }
                        RemoteMatch::Exact { enabled: false, .. } => {
                            notes.push("Already staged in your draft (disabled).".into());
                        }
                        RemoteMatch::Replaces { name, .. } => {
                            notes.push(format!("Replaces existing '{name}' in your library."));
                        }
                        RemoteMatch::None => {}
                    }
                    if let Some(why) = stage_on.as_ref().err().or_else(|| stage_off.as_ref().err())
                    {
                        notes.push(why.clone());
                    }
                    notes.push(
                        "You have unapplied mod changes. Accepting stages this mod in Mods for explicit Apply."
                            .into(),
                    );
                    (
                        "Stage enabled in draft",
                        can_install,
                        add_disabled_label,
                        can_add_disabled,
                        Some(notes.join("\n")),
                        None,
                    )
                } else {
                    let replaces_enabled =
                        matches!(&conflict, RemoteMatch::Replaces { enabled: true, .. });
                    let off_keeps_mounted = stage_off
                        .as_ref()
                        .is_ok_and(|(cand, _)| cand.matches_set(self.package.as_deref()));
                    let can_install = !target_incompatible
                        && stage_on.is_ok()
                        && !matches!(conflict, RemoteMatch::Exact { enabled: true, .. });
                    let can_add_disabled = !matches!(conflict, RemoteMatch::Exact { .. })
                        && !replaces_enabled
                        && off_keeps_mounted;
                    let install_label =
                        if matches!(conflict, RemoteMatch::Exact { enabled: false, .. }) {
                            "Enable and apply"
                        } else {
                            "Install and apply"
                        };
                    let add_disabled_label =
                        if matches!(conflict, RemoteMatch::Exact { enabled: true, .. }) {
                            None
                        } else {
                            Some("Add disabled")
                        };
                    let add_disabled_note = match &conflict {
                        RemoteMatch::Replaces {
                            name,
                            enabled: true,
                            ..
                        } => Some(if target_incompatible {
                            format!(
                                "Replaces currently enabled '{name}'. Disable it in Mods first."
                            )
                        } else {
                            format!(
                                "Replaces currently enabled '{name}'. Use Install and apply, or disable it in Mods first."
                            )
                        }),
                        _ => None,
                    };
                    let mut notes: Vec<String> = Vec::new();
                    if target_incompatible && let Some(pack) = active_pack {
                        notes.push(format!(
                            "{} targets {}, not {}.",
                            pkg.name(),
                            manifest_target.label(),
                            pack_label(pack)
                        ));
                    }
                    match &conflict {
                        RemoteMatch::Exact { enabled: true, .. } => {
                            notes.push(
                                "Already installed and enabled in your local mod library.".into(),
                            );
                        }
                        RemoteMatch::Exact { enabled: false, .. } => {
                            notes.push(
                                "Already installed in your local mod library (disabled).".into(),
                            );
                        }
                        RemoteMatch::Replaces {
                            name,
                            enabled: false,
                            ..
                        } => {
                            notes.push(format!("Replaces existing '{name}' in your library."));
                        }
                        RemoteMatch::Replaces {
                            name,
                            enabled: true,
                            ..
                        } => {
                            if target_incompatible {
                                notes.push(format!("Replaces existing '{name}' in your library."));
                            }
                        }
                        RemoteMatch::None => {}
                    }
                    if let Some(why) = stage_on.as_ref().err().or_else(|| stage_off.as_ref().err())
                    {
                        notes.push(why.clone());
                    }
                    let library_note = (!notes.is_empty()).then(|| notes.join("\n"));
                    (
                        install_label,
                        can_install,
                        add_disabled_label,
                        can_add_disabled,
                        library_note,
                        add_disabled_note,
                    )
                };

                let session_only_note = (!self.has_persistent_mod_store())
                    .then_some("Session-only: changes are not saved to local storage.");

                ReviewDialog {
                    stage: ReviewStage::Review(ReviewMod {
                        name: pkg.name(),
                        version,
                        version_from_catalog,
                        author,
                        author_from_catalog,
                        description,
                        description_from_catalog,
                        origin_url: verified.origin_url.as_str(),
                        sha256: &verified.expected_sha256,
                        bytes: pkg.archive.len() as u32,
                        target_label: manifest_target.label(),
                        target_incompatible,
                        catalog_target_note: catalog_target_note.as_deref(),
                        metadata_warning,
                        libraries: &pkg.library_details(),
                        has_modules: pkg.has_modules(),
                        contents: pkg.contents(),
                        client_only: pkg.is_local_cosmetic_only(),
                        named_ais: pkg.named_ai_count(),
                        maps: pkg.maps.len(),
                        generators: pkg.generator_count(),
                        effects: pkg.effect_count(),
                        requires: pkg.requires(),
                        conflicts: pkg.conflicts(),
                        load_after: pkg.load_after(),
                        library_note: library_note.as_deref(),
                        session_only_note,
                        install_label,
                        can_install,
                        add_disabled_label,
                        can_add_disabled,
                        add_disabled_note: add_disabled_note.as_deref(),
                    }),
                }
                .view(size, safe, hover, self.screen_scroll)
            }
        };
        self.update_scroll_metrics(metrics);
        let mut mark = DrawList::new();
        self.menu_focus.mark(&mut mark, &targets);
        draw.clipped(metrics.viewport, mark);
        self.menu_targets = targets;
        draw
    }

    /// Stage-gated handler for remote mod review modal actions.
    pub(super) fn remote_review_action(&mut self, action: Action) {
        if action == Action::ReviewClose {
            self.close_remote_review();
            return;
        }
        if action == Action::ReviewRetry {
            let retry = match &self.remote_review {
                Some(RemoteReview::Error {
                    retry: Some(req), ..
                }) => Some(req.clone()),
                _ => None,
            };
            if let Some(req) = retry {
                self.start_remote_mod_download(req);
            }
            return;
        }
        if !matches!(action, Action::ReviewInstall | Action::ReviewAddDisabled) {
            return;
        }
        let Some(RemoteReview::Review(verified)) = &self.remote_review else {
            return;
        };
        let enabled = action == Action::ReviewInstall;
        let pending_selection = self.has_pending_selection();
        let active_pack = self.active_pack();
        let pkg = verified.package.clone();

        if enabled && active_pack.is_some_and(|pack| !pkg.target_game().matches(pack)) {
            return;
        }
        let base_lib = self.editor.as_ref().map_or(&self.library, |e| &e.draft);
        let conflict = base_lib.find_remote_conflict(&pkg);
        if enabled && matches!(conflict, RemoteMatch::Exact { enabled: true, .. }) {
            return;
        }
        if !enabled && matches!(conflict, RemoteMatch::Exact { .. }) {
            return;
        }
        let Ok((candidate, idx)) = self.stage_remote_mod(base_lib, &pkg, enabled) else {
            return;
        };
        if !pending_selection
            && !enabled
            && (matches!(conflict, RemoteMatch::Replaces { enabled: true, .. })
                || !candidate.matches_set(self.package.as_deref()))
        {
            return;
        }

        // Pure teardown — never calls dispatch_pending_startup() prematurely.
        self.clear_remote_review();

        if pending_selection {
            // Dirty draft or failed startup restoration: stage into editor.draft
            // ONLY and require explicit Apply on Tab::Installed.
            match &mut self.editor {
                Some(editor) => {
                    editor.draft = candidate;
                    editor.tab = Tab::Installed;
                }
                None => {
                    self.editor = Some(packages::Editor::new(
                        candidate,
                        active_pack,
                        self.lua_map.is_some(),
                    ));
                }
            }
            self.edited_mods(Some(idx));
            return;
        }

        if !enabled {
            // Clean standalone or clean editor Add disabled: persist immediately
            // without touching active game.
            self.library = candidate.clone();
            if let Some(editor) = &mut self.editor {
                editor.draft = candidate;
                editor.preview = editor.draft.resolve_for(active_pack);
                editor.error = None;
            }
            self.persist_library();
            if self.editor.is_none() {
                self.status = format!("Added '{}' (disabled). Open Mods to enable it.", pkg.name());
                self.surface_persist_notice_on_status();
                self.dispatch_pending_startup();
            }
            return;
        }

        // Clean state Install and apply.
        let can_apply = candidate.resolve_for(active_pack).is_ok();
        match &mut self.editor {
            Some(editor) => {
                editor.draft = candidate;
                editor.preview = editor.draft.resolve_for(active_pack);
                editor.error = None;
                editor.tab = Tab::Installed;
            }
            None => {
                self.editor = Some(packages::Editor::new(
                    candidate,
                    active_pack,
                    self.lua_map.is_some(),
                ));
            }
        }
        if can_apply {
            self.apply_mods();
        } else {
            // Unmet requires / conflict / active cap: keep editor open on
            // Tab::Installed showing exact diagnostic and Auto-sort button.
            self.edited_mods(Some(idx));
        }
    }

    /// Keyboard navigation inside the exclusive remote review modal: reveals
    /// offscreen controls via scrolling and requires a visible hit rect before
    /// activating.
    pub(super) fn remote_review_nav(&mut self, nav: Nav) {
        self.fling = None;
        if !self.menu_focus.shown {
            self.menu_focus.at = None;
        }
        let hit = self.menu_focus.nav(&self.menu_targets, nav);
        let rect = self.menu_focus.rect(&self.menu_targets);
        self.scroll_focus_into_view(rect);
        if let Some(hit) = hit
            && self.menu_targets.rect_of(&hit).is_some()
        {
            self.menu_press(hit);
        }
    }

    /// Single deterministic startup settle dispatcher called at every
    /// return-to-menu settle point.
    pub(super) fn dispatch_pending_startup(&mut self) {
        // 1. Settle deferred web hydration first if the menu is now idle.
        #[cfg(any(target_arch = "wasm32", test))]
        if self.install.is_some()
            && self.idle_menu()
            && !self.mod_store_restored
            && let Some(outcome) = self.pending_web_hydrated.take()
        {
            self.settle_web_hydration(outcome);
            // If apply_restored_library spawned Job::Mod, !idle_menu() stops
            // further dispatch until Done::Mod settles.
        }

        // 2. Dispatch guard.
        if self.install.is_none()
            || !self.idle_menu()
            || !self.mod_store_restored
            || self.remote_review.is_some()
        {
            return;
        }

        // 3. Mod-specific pending work requires offer_mod(); browser invites
        //    still dispatch cleanly in local rules mode (?mode=game&rules=pick).
        if !self.offer_mod() {
            self.pending_open_mods = false;
            let had_link = self.pending_mod_link.take().is_some();
            let had_cat = self.pending_catalog_url.take().is_some();
            if had_link || had_cat {
                self.status = "Remote mod and catalog links are unavailable in this mode.".into();
            }
        } else {
            // 4. Priority 1: ?mod=<url>&sha256=<hex> / --mod-url deep link.
            if let Some(link_res) = self.pending_mod_link.take() {
                match link_res {
                    Ok(link) => {
                        self.start_remote_mod_download(RemoteModRequest {
                            url: link.url,
                            expected_sha256: link.sha256,
                            expected_bytes: None,
                            label: None,
                            catalog_meta: None,
                        });
                    }
                    Err(why) => {
                        self.reset_mod_controls();
                        self.remote_review = Some(RemoteReview::Error {
                            title: "INVALID MOD LINK",
                            message: why,
                            origin_url: None,
                            retry: None,
                        });
                    }
                }
                return;
            }

            // 5. Priority 2: ?catalog=<url> / --catalog-url deep link.
            if let Some(cat_res) = self.pending_catalog_url.take() {
                match cat_res {
                    Ok(url) => {
                        let canonical = url.as_str().to_owned();
                        let curated = self.curated_catalog_url();
                        if canonical == curated {
                            self.settings.catalog_active.clear();
                            self.catalog.selected_url = None;
                        } else if self.settings.catalog_feeds.contains(&canonical) {
                            self.settings.catalog_active = canonical;
                            self.catalog.selected_url = None;
                        } else {
                            self.catalog.ephemeral_feed = Some(canonical.clone());
                            self.catalog.selected_url = Some(canonical);
                        }
                        self.open_catalog_tab();
                    }
                    Err(why) => {
                        if self.editor.is_none() {
                            self.open_mod_manager(self.library.clone());
                        }
                        self.catalog.focus = None;
                        self.catalog.adding_feed = false;
                        self.catalog.feed_input_error = None;
                        self.reset_mod_controls();
                        if let Some(editor) = &mut self.editor {
                            editor.tab = Tab::Catalog;
                        }
                        let feeds = self.catalog_feed_urls();
                        let idx = self.active_catalog_feed_index(&feeds);
                        self.catalog.loaded_url = Some(feeds[idx].clone());
                        self.catalog.load = CatalogLoadState::Error(why);
                    }
                }
                return;
            }

            // 6. Priority 3: deferred user click on MenuHit::Mod while hydrating.
            if std::mem::take(&mut self.pending_open_mods) {
                self.open_mod_manager(self.library.clone());
                #[cfg(any(target_arch = "wasm32", test))]
                return;
            }
        }

        // 7. Priority 4: pending browser #invite=.
        #[cfg(any(target_arch = "wasm32", test))]
        if !self.benchmark && std::mem::take(&mut self.pending_browser_invite) {
            self.show_browser_invite();
        }
    }
}
