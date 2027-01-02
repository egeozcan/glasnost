//! An accepted offer lives on one connection. It never replaces the menu's
//! install, selected package, standalone rules, or generator state. A relay
//! ticket can pin the same bytes across a reconnect.
use std::collections::VecDeque;
use std::sync::Arc;

use glasnost_audio::names::SoundNames;
use glasnost_net::lobby::content::{
    CHUNK_BYTES, Chunk, ContentId, LayoutBinding, ModInfo, Offer, Verifier, WINDOW_BYTES,
};
use glasnost_net::lobby::{MapChoice, MemberId, RoomInfo, ToRelay};
use glasnost_ui::netmenu::{
    NetHit,
    share::{Dialog, ShareMod, Stage},
};
use glasnost_ui::setup::{MAX_SLOTS, SetupRules};
use glasnost_ui::shell::Screen;

use super::{Client, Intent, Job, Net};
use crate::game::client::{Import, ModChoice, packages::ReadResult};
use crate::game::install::{self, Install, LocalMap};
use crate::game::mod_package::{self, ModSet};
use crate::game::recording::{Inputs, MatchFile, SavedRoom, validate_options};
use crate::game::session::MapSource;

const CHANGED: &str = "The shared mod or map changed. Join again.";
const INTERRUPTED: &str = "The download stopped. Check the connection and join again.";

/// The disclosed list is exactly the one checked against the parsed files,
/// containing only shared-eligible packages in `ModSet::compose_shared()` order.
fn shared_descriptions(set: Option<&ModSet>) -> impl Iterator<Item = ModInfo> {
    set.into_iter()
        .flat_map(|p| &p.packages)
        .filter(|p| p.is_shared_eligible())
        .map(|p| p.info())
}

/// Immutable files approved for one room. No references to the local game folder.
pub(in crate::game::client) struct Shared {
    pub(in crate::game::client) offer: Offer,
    pub(super) saved: Option<Arc<SavedRoom>>,
    pub(in crate::game::client) package: Option<Arc<ModSet>>,
    generated: Option<Arc<LocalMap>>,
    maps: Vec<MapChoice>,
    /// Direct owner-ZIP mission map `(owner_zip_index, map_index, local_map)`
    /// resolved without consulting merged `ModSet::maps` or installed maps (`#631`).
    mission_map: Option<(usize, usize, Arc<LocalMap>)>,
}

impl Shared {
    /// Construct a verified shared room package for a fresh co-op campaign mission (`#631`).
    pub(in crate::game::client) fn for_mission(
        offer: Offer,
        package: Arc<ModSet>,
    ) -> Result<Arc<Self>, String> {
        if offer.mission.is_none() || offer.layout.is_some() || offer.resume.is_some() {
            return Err("Invalid campaign mission room offer.".into());
        }
        Self::new(offer, Some(package), None, None)
    }

    pub(in crate::game::client) async fn host(
        file: MatchFile,
        inputs: Inputs,
        work: &mut mod_package::Work,
    ) -> Result<Arc<Self>, String> {
        if inputs
            .package
            .as_ref()
            .is_some_and(|set| !set.packages.iter().all(|p| p.is_shared_eligible()))
        {
            return Err("Client-only cosmetic mods cannot be shared in multiplayer rooms.".into());
        }
        let shared_package = inputs
            .package
            .as_deref()
            .map(ModSet::compose_shared)
            .transpose()?
            .flatten();
        let (offer, saved) = SavedRoom::host(file, work).await?;
        Self::new(offer, shared_package, inputs.layout, Some(saved))
    }

    fn new(
        offer: Offer,
        package: Option<Arc<ModSet>>,
        generated: Option<Arc<LocalMap>>,
        saved: Option<Arc<SavedRoom>>,
    ) -> Result<Arc<Self>, String> {
        if package
            .as_ref()
            .is_some_and(|set| !set.packages.iter().all(|p| p.is_shared_eligible()))
        {
            return Err("The received mod does not match its description.".into());
        }
        if saved.is_some() != offer.resume.is_some()
            || shared_descriptions(package.as_deref()).ne(offer.mods.iter().cloned())
            || generated.as_ref().map(|m| m.bytes.len()) != offer.layout.map(|m| m.len as usize)
        {
            return Err("The received mod does not match its description.".into());
        }
        let maps: Vec<_> = package
            .iter()
            .flat_map(|p| p.maps.iter().map(Arc::as_ref))
            .map(|m| MapChoice {
                hash: m.hash.clone(),
                label: m.entry.label.clone(),
                starts: m.entry.starts,
            })
            // A host preview's local title includes its design and seed.
            // Use the same public label on every peer.
            .chain(generated.iter().map(|m| MapChoice {
                hash: m.hash.clone(),
                label: "Generated map".into(),
                starts: m.entry.starts,
            }))
            .collect();
        let package_ref = package.as_deref();
        let mission_map = if let Some(mission) = &offer.mission {
            if generated.is_some() || offer.layout.is_some() || offer.layout_binding.is_some() {
                return Err(CHANGED.into());
            }
            let p = package_ref.ok_or_else(|| CHANGED.to_owned())?;
            if p.shared_inputs_digest() != mission.key.shared_inputs_digest {
                return Err(CHANGED.into());
            }
            let active = p
                .campaign_by_owner(&mission.key.owner_id)
                .ok_or_else(|| CHANGED.to_owned())?;
            if active.campaign.owner_version() != mission.key.owner_version
                || active.package.zip_sha256() != mission.key.owner_zip_sha256
            {
                return Err(CHANGED.into());
            }
            let mdecl = active
                .campaign
                .mission(&mission.key.mission_id)
                .ok_or_else(|| CHANGED.to_owned())?;
            if mdecl.mode != crate::game::mod_package::campaign::CampaignMode::Coop
                || mdecl.map != mission.key.map_name
            {
                return Err(CHANGED.into());
            }
            let (map_idx, local_map, map_meta) = p
                .mission_map_with_meta(&mission.key.owner_id, &mission.key.map_name)
                .ok_or_else(|| CHANGED.to_owned())?;
            if map_meta.sha256() != mission.key.map_sha256 {
                return Err(CHANGED.into());
            }
            let expected_choice = MapChoice {
                hash: local_map.hash.clone(),
                label: crate::game::recording::map_label(local_map.entry.label.clone()),
                starts: local_map.entry.starts,
            };
            if expected_choice != mission.map || mission.setup.option_layout_selected {
                return Err(CHANGED.into());
            }
            validate_options(Some(p), &mission.setup.mod_options, None, false)?;
            Some((active.owner_zip_index, map_idx, local_map.clone()))
        } else {
            None
        };
        if let Some(resume) = &offer.resume {
            validate_options(
                package_ref,
                &resume.setup.mod_options,
                resume.option_source,
                true,
            )?;
            if resume.setup.option_layout_selected && maps.last() != Some(&resume.map) {
                return Err(CHANGED.into());
            }
        } else if offer.mission.is_none() {
            let required =
                generated.is_some() && package_ref.is_some_and(|p| !p.options().is_empty());
            if required != offer.layout_binding.is_some() {
                return Err(CHANGED.into());
            }
            if let Some(binding) = &offer.layout_binding {
                if maps.last() != Some(&binding.map) {
                    return Err(CHANGED.into());
                }
                validate_options(package_ref, &binding.options, None, false)?;
            }
        }
        Ok(Arc::new(Self {
            offer,
            package,
            generated,
            saved,
            maps,
            mission_map,
        }))
    }

    pub(super) fn initial_map(&self) -> Option<MapChoice> {
        if let Some(mission) = &self.offer.mission {
            return Some(mission.map.clone());
        }
        if self.generated.is_some() {
            self.maps.last()
        } else {
            self.maps.first()
        }
        .cloned()
    }

    fn source(&self, index: usize) -> Option<MapSource> {
        if let Some((_, _, ref local_map)) = self.mission_map {
            return (index == 0).then(|| MapSource::Generated(local_map.bytes.clone()));
        }
        let maps = self.package.as_ref().map_or(&[][..], |p| &p.maps[..]);
        let m = if index == maps.len() {
            self.generated.as_deref()?
        } else {
            maps.get(index)?
        };
        Some(MapSource::Generated(m.bytes.clone()))
    }

    fn chunk(&self, offset: u32) -> Chunk {
        let start = offset as usize;
        let end = (offset + CHUNK_BYTES).min(self.offer.size()) as usize;
        let mut bytes = Vec::with_capacity(end - start);
        let files = self
            .package
            .iter()
            .flat_map(|p| &p.packages)
            .map(|p| &p.archive[..])
            .chain(self.generated.iter().map(|m| &m.bytes[..]))
            .chain(self.saved.iter().map(|s| &s.bytes[..]));
        let mut base = 0;
        for data in files {
            let from = start.saturating_sub(base).min(data.len());
            let to = end.saturating_sub(base).min(data.len());
            bytes.extend_from_slice(&data[from..to]);
            base += data.len();
        }
        Chunk {
            id: self.offer.id,
            offset,
            bytes,
        }
    }
}

struct Download {
    code: String,
    offer: Offer,
    bytes: Vec<u8>,
    verifier: Verifier,
    end: u32,
    progress: u64,
}

impl Download {
    fn request(&mut self, intent: &Intent) -> ToRelay {
        let offset = self.bytes.len() as u32;
        self.end = self.offer.window_end(offset);
        let resume = match intent {
            Intent::Rejoin(r) => Some((r.slot, r.ticket)),
            _ => None,
        };
        ToRelay::Fetch {
            code: self.code.clone(),
            id: self.offer.id,
            offset,
            resume,
        }
    }

    fn add(&mut self, chunk: Chunk, now: u64) -> Result<(), String> {
        if !chunk.fits(&self.offer.id, self.bytes.len() as u32, self.end) {
            return Err("Received an invalid part of the shared mod or map.".into());
        }
        if !self.verifier.push(&self.offer, &chunk.bytes) {
            return Err("The shared files failed verification. Ask the host to try again.".into());
        }
        self.bytes.extend_from_slice(&chunk.bytes);
        self.progress = now;
        Ok(())
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Initial,
    Consent {
        code: String,
        offer: Offer,
    },
    Receiving(Download),
    Preparing {
        code: String,
        offer: Offer,
        layout: Option<Arc<LocalMap>>,
        saved: Option<Arc<SavedRoom>>,
        ticket: Arc<()>,
    },
    Refreshing {
        code: String,
        since: u64,
    },
    Sent {
        code: String,
        since: u64,
    },
}

struct Window {
    to: MemberId,
    offset: u32,
    end: u32,
}

pub(in crate::game::client) struct Rules {
    pub(super) setup: SetupRules,
    blind: SetupRules,
    names: SoundNames,
    pub(super) hash: String,
}

impl Rules {
    pub(in crate::game::client) fn new(i: Install) -> Arc<Self> {
        let mut blind = i.setup.clone();
        blind.colours = install::colour_blind_swatches();
        Arc::new(Self {
            setup: i.setup,
            blind,
            names: i.names,
            hash: i.rules_hash,
        })
    }
}

#[derive(Default)]
pub(in crate::game::client) struct Sharing {
    phase: Phase,
    pub(in crate::game::client) active: Option<Arc<Shared>>,
    pub(super) rules: Option<Arc<Rules>>,
    windows: VecDeque<Window>,
    last_window: Option<u64>,
}

impl Sharing {
    pub(super) fn id(&self) -> Option<ContentId> {
        self.active.as_ref().map(|s| s.offer.id)
    }

    /// Only a host and an ordinary direct rejoin can start without a
    /// preview. A pinned rejoin must finish verifying the original offer.
    pub(super) fn matches(
        &self,
        intent: &Intent,
        id: Option<ContentId>,
        room: Option<&str>,
    ) -> bool {
        if self.id() != id {
            return false;
        }
        match (&self.phase, intent) {
            (Phase::Initial, Intent::Host | Intent::Browser(super::BrowserRole::Host)) => true,
            (Phase::Initial, Intent::Rejoin(r)) => room.is_none() && r.content.is_none(),
            (Phase::Sent { code, .. }, Intent::Rejoin(r)) => {
                room.is_none() && r.code == *code && r.content == id
            }
            (Phase::Sent { code, .. }, _) => room.is_none_or(|name| name == code),
            _ => false,
        }
    }

    pub(super) fn package(&self) -> Option<&ModSet> {
        self.active.as_ref()?.package.as_deref()
    }

    pub(super) fn is_mission(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|s| s.offer.mission.is_some())
    }

    pub(super) fn mission_offer(&self) -> Option<&glasnost_net::lobby::content::MissionOffer> {
        self.active.as_ref()?.offer.mission.as_deref()
    }

    pub(super) fn verify_mission_against_rules(&self, i: &Install) -> Result<(), String> {
        let Some(shared) = self.active.as_ref() else {
            return Ok(());
        };
        let Some(mission) = shared.offer.mission.as_ref() else {
            return Ok(());
        };
        let pkg = shared
            .package
            .as_deref()
            .ok_or_else(|| CHANGED.to_owned())?;
        let rules = self.rules(i);
        super::super::campaign::verify_canonical_mission_offer(pkg, rules.as_ref(), mission)
    }

    fn allows_mod_ais(&self) -> bool {
        self.active.as_ref().is_some_and(|s| {
            s.package.is_some()
                && (s.offer.mission.is_some()
                    || s.offer.resume.as_ref().is_none_or(|r| r.shared_scripts))
        })
    }

    pub(super) fn rules<'a>(&'a self, install: &'a Install) -> std::borrow::Cow<'a, SetupRules> {
        let base = self.rules.as_ref().map_or(&install.setup, |r| &r.setup);
        if self.allows_mod_ais() || base.mod_ais.is_empty() {
            std::borrow::Cow::Borrowed(base)
        } else {
            let mut stripped = base.clone();
            stripped.mod_ais.clear();
            std::borrow::Cow::Owned(stripped)
        }
    }

    pub(super) fn shown<'a>(
        &'a self,
        fallback: &'a SetupRules,
        blind: bool,
    ) -> std::borrow::Cow<'a, SetupRules> {
        let base = self
            .rules
            .as_ref()
            .map_or(fallback, |r| if blind { &r.blind } else { &r.setup });
        if self.allows_mod_ais() || base.mod_ais.is_empty() {
            std::borrow::Cow::Borrowed(base)
        } else {
            let mut stripped = base.clone();
            stripped.mod_ais.clear();
            std::borrow::Cow::Owned(stripped)
        }
    }

    pub(super) fn hash<'a>(&'a self, install: &'a Install) -> &'a str {
        self.rules.as_ref().map_or(&install.rules_hash, |r| &r.hash)
    }

    fn extras(&self) -> &[MapChoice] {
        self.active.as_ref().map_or(&[], |s| s.maps.as_slice())
    }

    pub(super) fn has_binding(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|s| s.offer.layout_binding.is_some())
    }

    fn accepts_selection(&self, map: &MapChoice, selected: bool) -> bool {
        let offer = self.active.as_ref().map(|s| &s.offer);
        if let Some(mission) = offer.and_then(|o| o.mission.as_ref()) {
            return !selected && mission.map == *map;
        }
        if let Some(saved) = offer.and_then(|o| o.resume.as_ref()) {
            return saved.map == *map && saved.setup.option_layout_selected == selected;
        }
        !selected
            || offer
                .and_then(|o| o.layout_binding.as_ref())
                .is_some_and(|b| b.map == *map)
    }

    pub(super) fn accepts_options(
        &self,
        map: &MapChoice,
        setup: &glasnost_ui::setup::Setup,
    ) -> bool {
        if !self.accepts_selection(map, setup.option_layout_selected) {
            return false;
        }
        // Pinned campaign missions and saved setups are fixed and were checked
        // against the ZIPs in Shared::new.
        if let Some(shared) = &self.active {
            if let Some(mission) = &shared.offer.mission
                && (mission.map != *map || mission.setup != *setup)
            {
                return false;
            }
            if let Some(saved) = &shared.offer.resume {
                return saved.setup == *setup;
            }
            if setup.option_layout_selected
                && shared
                    .offer
                    .layout_binding
                    .as_ref()
                    .is_none_or(|b| b.options != setup.mod_options)
            {
                return false;
            }
        }
        validate_options(self.package(), &setup.mod_options, None, false).is_ok()
    }

    pub(in crate::game::client) fn index(
        &self,
        i: &Install,
        map: &MapChoice,
        selected: bool,
    ) -> Option<usize> {
        if let Some(shared) = self.active.as_ref()
            && let Some(mission) = shared.offer.mission.as_ref()
        {
            if selected || shared.mission_map.is_none() || *map != mission.map {
                return None;
            }
            return Some(i.maps.len());
        }
        if selected {
            let last = self.extras().last()?;
            return (last == map && self.active.as_ref()?.generated.is_some())
                .then(|| i.maps.len() + self.extras().len() - 1);
        }
        let hash = &map.hash;
        let extras = &self.extras()[..self.extras().len() - usize::from(self.has_binding())];
        let canon = crate::game::recording::map_label(map.label.clone());
        if let Some(extra) = extras.iter().position(|m| {
            &m.hash == hash
                && crate::game::recording::map_label(m.label.clone()).eq_ignore_ascii_case(&canon)
        }) {
            return Some(i.maps.len() + extra);
        }
        if let Some(row) = i.maps.iter().enumerate().position(|(idx, (_, entry))| {
            i.map_hashes.get(idx).is_some_and(|h| h == hash)
                && crate::game::recording::map_label(entry.label.clone())
                    .eq_ignore_ascii_case(&canon)
        }) {
            return Some(row);
        }
        // Prefer the immutable bytes if the same map is installed as well.
        extras
            .iter()
            .position(|m| &m.hash == hash)
            .map(|extra| i.maps.len() + extra)
            .or_else(|| i.map_hashes.iter().position(|h| h == hash))
    }

    /// Returns whether both a packaged extra map and an installed map share
    /// the exact `(hash, canonical_label)` pair.
    pub(super) fn has_installed_and_packaged_collision(
        &self,
        i: &Install,
        hash: &str,
        label: &str,
    ) -> bool {
        if self.is_mission() {
            return false;
        }
        let canon = crate::game::recording::map_label(label.to_owned());
        // The generated layout is a separate choice, never a packaged map.
        // An unselected copy is also absent when reopening the recording.
        let packaged = self.package().map_or(0, |p| p.maps.len());
        let has_extra = self.extras().iter().take(packaged).any(|m| {
            m.hash == hash
                && crate::game::recording::map_label(m.label.clone()).eq_ignore_ascii_case(&canon)
        });
        let has_installed = i.maps.iter().enumerate().any(|(idx, (_, entry))| {
            i.map_hashes.get(idx).is_some_and(|h| h == hash)
                && crate::game::recording::map_label(entry.label.clone())
                    .eq_ignore_ascii_case(&canon)
        });
        has_extra && has_installed
    }

    /// Skip aliases of the same hash and canonical label. Different labels
    /// can select different biomes even when the layout bytes are identical.
    /// A smaller map must still include every occupied row (S-0412 claim 15).
    pub(super) fn next_map(
        &self,
        i: &Install,
        at: Option<usize>,
        step: i32,
        last_seat: u8,
    ) -> Option<(MapChoice, bool)> {
        let n = (i.maps.len() + self.extras().len()) as i32;
        let first = at.map_or(0, |index| index as i32 + step);
        (0..n).find_map(|k| {
            let j = (first + k * step.signum()).rem_euclid(n) as usize;
            let map = self.choice(i, j)?;
            let bound = self.has_binding() && j + 1 == n as usize;
            (map.starts > u32::from(last_seat)
                && Some(j) != at
                && self.index(i, &map, bound) == Some(j))
            .then_some((map, bound))
        })
    }

    pub(super) fn choice(&self, i: &Install, index: usize) -> Option<MapChoice> {
        if let Some(shared) = self.active.as_ref()
            && let Some(mission) = shared.offer.mission.as_ref()
        {
            return (index == i.maps.len()).then(|| mission.map.clone());
        }
        if let Some((_, entry)) = i.maps.get(index) {
            Some(MapChoice {
                hash: i.map_hashes.get(index)?.clone(),
                label: entry.label.clone(),
                starts: entry.starts,
            })
        } else {
            self.extras().get(index - i.maps.len()).cloned()
        }
    }

    pub(super) fn source(&self, i: &Install, index: usize) -> Option<MapSource> {
        if self.is_mission() {
            return (index == i.maps.len())
                .then(|| self.active.as_ref()?.source(0))
                .flatten();
        }
        if let Some((listing, _)) = i.maps.get(index) {
            Some(listing.file.into())
        } else {
            self.active.as_ref()?.source(index - i.maps.len())
        }
    }

    pub(super) fn map_origin(&self, i: &Install, index: usize) -> crate::game::session::MapOrigin {
        if let Some(shared) = self.active.as_ref()
            && let Some((owner_index, map_index, _)) = shared.mission_map
        {
            return crate::game::session::MapOrigin::MissionPackaged {
                owner_index,
                map_index,
            };
        }
        if index < i.maps.len() {
            return crate::game::session::MapOrigin::Installed { row: index };
        }
        let extra = index - i.maps.len();
        let pkg_len = self
            .active
            .as_ref()
            .and_then(|s| s.package.as_ref())
            .map_or(0, |p| p.maps.len());
        if extra == pkg_len && self.active.as_ref().is_some_and(|s| s.generated.is_some()) {
            crate::game::session::MapOrigin::Generated
        } else {
            crate::game::session::MapOrigin::Packaged { index: extra }
        }
    }

    pub(super) fn generated_biome(
        &self,
        i: &Install,
        index: usize,
    ) -> Option<glasnost_mapgen::BiomeSlug> {
        if let Some(shared) = self.active.as_ref()
            && let Some((_, _, ref local_map)) = shared.mission_map
        {
            return local_map.biome.clone();
        }
        if index < i.maps.len() {
            return None;
        }
        let extra = index - i.maps.len();
        let active = self.active.as_ref()?;
        let pkg_len = active.package.as_ref().map_or(0, |p| p.maps.len());
        if extra == pkg_len {
            active.generated.as_ref().and_then(|m| m.biome.clone())
        } else {
            active
                .package
                .as_ref()
                .and_then(|p| p.maps.get(extra))
                .and_then(|m| m.biome.clone())
        }
    }

    pub(super) fn preparing(&self) -> bool {
        matches!(self.phase, Phase::Preparing { .. })
    }

    /// Budget all downloads together. On the fastest setting, a resend and
    /// a fresh frame per tick can use 125 of the relay's 200 messages/s.
    /// A snapshot can use another 40. Leave space for pings and controls.
    fn next_window(&mut self, now: u64, playing: bool, sending_save: bool) -> Option<Window> {
        let interval = if !playing {
            40 // lobby, 100 chunks/s
        } else if sending_save {
            160 // 25 chunks/s
        } else {
            64 // 62.5 chunks/s
        };
        if self
            .last_window
            .is_some_and(|t| now.saturating_sub(t) < interval)
        {
            return None;
        }
        let window = self.windows.pop_front()?;
        self.last_window = Some(now);
        Some(window)
    }

    pub(super) fn cancel_supply(&mut self, to: MemberId) {
        self.windows.retain(|w| w.to != to);
    }

    pub(super) fn requested(&mut self, to: MemberId, id: ContentId, offset: u32) {
        let Some(s) = &self.active else { return };
        if s.offer.id != id
            || offset >= s.offer.size()
            || !offset.is_multiple_of(WINDOW_BYTES)
            || self.windows.len() >= MAX_SLOTS
            || self.windows.iter().any(|w| w.to == to)
        {
            return;
        }
        self.windows.push_back(Window {
            to,
            offset,
            end: s.offer.window_end(offset),
        });
    }
}

impl Net {
    // spec: S-0701, S-0408 (the base sound names when this room has no rule overrides)
    pub(in crate::game::client) fn room_sound_names(&self) -> Option<&SoundNames> {
        self.sharing.rules.as_ref().map(|r| &r.names)
    }

    /// Forward one bounded window when it is this sender's turn.
    pub(super) fn pump_content(&mut self, now: u64) -> Result<(), String> {
        let waiting = match &self.sharing.phase {
            Phase::Receiving(d) => Some(d.progress),
            Phase::Refreshing { since, .. } => Some(*since),
            Phase::Sent { since, .. }
                if self.sharing.active.is_some() && self.room.is_none() && self.begin.is_none() =>
            {
                Some(*since)
            }
            _ => None,
        };
        if waiting.is_some_and(|t| now.saturating_sub(t) >= 30_000) {
            return Err(INTERRUPTED.into());
        }
        if let Some(mut w) =
            self.sharing
                .next_window(now, self.lockstep.is_some(), !self.serving.is_empty())
            && let Some(s) = self.sharing.active.clone()
        {
            while w.offset < w.end {
                let chunk = s.chunk(w.offset);
                w.offset += chunk.bytes.len() as u32;
                self.send(&ToRelay::Supply { to: w.to, chunk });
            }
        }
        Ok(())
    }

    fn download(&mut self, code: String, offer: Offer, now: u64) -> Result<(), String> {
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(offer.size() as usize)
            .map_err(|_| "Not enough memory to download the room files.")?;
        let mut d = Download {
            code,
            offer,
            bytes,
            verifier: Verifier::default(),
            end: 0,
            progress: now,
        };
        self.send(&d.request(&self.intent));
        self.sharing.phase = Phase::Receiving(d);
        Ok(())
    }
}

impl Client {
    fn refresh_content(&mut self, code: String, shared: Arc<Shared>) {
        let Some(n) = self.net.as_mut() else { return };
        // Keep verified files with the ticket before the next network round
        // trip. A dropped link or busy rejoin must not cost a second download.
        if matches!(n.intent, Intent::Rejoin(_)) {
            self.rejoin_content = Some(shared.clone());
        }
        n.sharing.active = Some(shared);
        n.send(&ToRelay::Peek { code: code.clone() });
        n.sharing.phase = Phase::Refreshing {
            code,
            since: self.clock.max(0) as u64,
        };
    }

    pub(in crate::game::client) fn resumed_game(
        &self,
    ) -> Option<&glasnost_net::lobby::content::Resume> {
        self.net
            .as_ref()?
            .sharing
            .active
            .as_ref()?
            .offer
            .resume
            .as_deref()
    }

    pub(in crate::game::client) fn room_has_programs(&self) -> bool {
        self.net.as_ref().is_some_and(|n| {
            n.sharing.is_mission()
                || n.sharing
                    .package()
                    .is_some_and(|p| p.ai.is_some() || !p.ais.is_empty() || !p.scripts.is_empty())
        })
    }

    pub(in crate::game::client) fn room_files(
        &self,
    ) -> (Option<Arc<ModSet>>, Option<&Arc<LocalMap>>) {
        let shared = self.net.as_ref().and_then(|n| n.sharing.active.as_ref());
        let package = if let Some(shared) = shared
            && shared.saved.is_some()
        {
            shared.package.clone()
        } else {
            shared.and_then(|s| s.package.clone()).or_else(|| {
                self.package
                    .as_deref()
                    .and_then(|p| p.compose_shared().ok().flatten())
            })
        };
        (package, shared.and_then(|s| s.generated.as_ref()))
    }

    /// The accepted list replaces local mod inputs for this match only.
    /// A shared layout on its own keeps the usual local rules and graphics.
    pub(in crate::game::client) fn match_package(&self) -> Option<&ModSet> {
        if let Some(inputs) = &self.files.active {
            return inputs.package.as_deref();
        }
        if self.resumed_game().is_some() {
            return self.net.as_ref()?.sharing.package();
        }
        self.net
            .as_ref()
            .and_then(|n| n.sharing.package())
            .or_else(|| self.active_mod())
    }

    pub(in crate::game::client) fn match_rules(&self) -> crate::game::RuleFiles {
        if let Some(p) = self.match_package() {
            return p.rules.clone();
        }
        if self.files.active.as_ref().is_some_and(|i| !i.loose_rules)
            || self
                .net
                .as_ref()
                .and_then(|n| n.sharing.active.as_ref())
                .and_then(|s| s.saved.as_ref())
                .is_some_and(|s| !s.file.core.loose_rules)
        {
            return Default::default();
        }
        self.rule_files.clone()
    }

    pub(in crate::game::client) fn reset_net_controls(&mut self) {
        self.cancel_game_gesture();
        self.net_focus = Default::default();
        self.net_targets = Default::default();
        self.netform.focus = None;
        self.reset_scroll();
    }

    pub(super) fn host_choice(&mut self, intent: Intent) {
        if self.campaign.pending_coop_host.is_none()
            && self.files.host.is_none()
            && shared_descriptions(self.active_mod()).next().is_none()
            && self.generation.selected.is_none()
        {
            return self.net_open(intent);
        }
        self.reset_net_controls();
        self.share_host = Some(intent);
    }

    fn share_selection(&self, with_layout: bool) -> Result<Arc<Shared>, String> {
        if let Some(mission_host) = &self.campaign.pending_coop_host {
            return Ok(mission_host.shared.clone());
        }
        if let Some(host) = &self.files.host {
            return Ok(host.shared.clone());
        }
        let (generated, layout) = if with_layout {
            let preview = self
                .generation
                .selected
                .as_ref()
                .ok_or("Generate a map first.")?;
            (Some(preview.map.clone()), Some(preview.sharing.clone()?))
        } else {
            (None, None)
        };
        let mods = shared_descriptions(self.active_mod()).collect();
        let shared_package = self
            .active_mod()
            .map(ModSet::compose_shared)
            .transpose()?
            .flatten();
        let offer = if let (Some(file), Some(preview), Some(p)) = (
            layout,
            self.generation.selected.as_ref(),
            shared_package.as_deref(),
        ) && !p.options().is_empty()
        {
            if preview.options != self.settings.mod_options.resolve(p) {
                return Err("Options changed. Generate a new map.".into());
            }
            Offer::with_layout_binding(
                mods,
                file,
                LayoutBinding {
                    map: MapChoice {
                        hash: preview.map.hash.clone(),
                        label: "Generated map".into(),
                        starts: preview.map.entry.starts,
                    },
                    options: preview.options.clone(),
                },
            )
        } else {
            Offer::new(mods, layout)
        }
        .ok_or("Cannot share these mods or map.")?;
        Shared::new(offer, shared_package, generated, None)
    }

    pub(super) fn sharing_action(&mut self, hit: NetHit) {
        if let Some(intent) = self.share_host.take() {
            self.reset_net_controls();
            match hit {
                NetHit::Share { layout } => match self.share_selection(layout) {
                    Ok(s) => self.open_room(intent, Some(s)),
                    Err(why) => self.net_status = (mod_package::diagnostic(&why), true),
                },
                NetHit::Private
                    if self.files.host.is_none() && self.campaign.pending_coop_host.is_none() =>
                {
                    self.net_open(intent)
                }
                _ => {}
            }
            return;
        }
        if hit == NetHit::Back {
            self.net_leave();
            self.reset_net_controls();
            self.net_status = ("Join cancelled.".into(), false);
            return;
        }
        if hit != NetHit::Accept {
            return;
        }
        let Some(n) = self.net.as_mut() else { return };
        if !matches!(n.sharing.phase, Phase::Consent { .. }) {
            return;
        }
        if let Phase::Consent { code, offer } = std::mem::take(&mut n.sharing.phase) {
            if let Err(why) = n.download(code, offer, self.clock.max(0) as u64) {
                return self.content_error(why);
            }
            self.reset_net_controls();
        }
    }

    pub(in crate::game::client) fn content_error(&mut self, why: String) {
        if self.session.is_some() {
            return self.net_lost(&mod_package::diagnostic(&why));
        }
        self.net_leave();
        self.shell.screen = Screen::Multiplayer;
        self.net_error(mod_package::diagnostic(&why));
    }

    /// Check the room again after download. A map edit must not cause a stale
    /// Join, and a changed offer must never silently replace the accepted one.
    pub(super) fn room_info(&mut self, info: RoomInfo, now: u64) -> Result<(), String> {
        let Some(n) = self.net.as_mut() else {
            return Ok(());
        };
        if n.room.is_some() || n.begin.is_some() {
            return Ok(());
        }
        let rejoin = match &n.intent {
            Intent::Join(code) if code == &info.code => None,
            Intent::Browser(super::BrowserRole::Guest) => None,
            Intent::Rejoin(r) if r.code == info.code && r.content.is_some() => Some(r.clone()),
            Intent::Rejoin(_) | Intent::Join(_) => return Err(CHANGED.into()),
            _ => return Ok(()),
        };
        if info.build != self.build {
            return Err(format!(
                "That room runs {}; this is {}. Everybody must run the same build.",
                info.build, self.build
            ));
        }
        if rejoin.is_some() != info.playing {
            return Err(if info.playing {
                "That room's game has begun."
            } else {
                "That game has ended."
            }
            .into());
        }
        if info.offer.as_ref().is_some_and(|o| !o.valid()) {
            return Err("That room offered an invalid mod or layout.".into());
        }
        if let Some(r) = &rejoin
            && r.content != info.offer.as_ref().map(|o| o.id)
        {
            return Err(CHANGED.into());
        }
        match &n.sharing.phase {
            Phase::Initial => {
                if let Some(offer) = info.offer {
                    if rejoin.is_some() {
                        if let Some(s) = &self.rejoin_content
                            && s.offer == offer
                        {
                            let choice = s.package.as_ref().map(|p| ModChoice::Apply(p.clone()));
                            return self.prepare_content(
                                info.code,
                                offer,
                                s.generated.clone(),
                                s.saved.clone(),
                                choice,
                            );
                        }
                        n.download(info.code, offer, now)?;
                    } else {
                        if info.open == 0 {
                            return Err("That room has no open seat.".into());
                        }
                        n.sharing.phase = Phase::Consent {
                            code: info.code,
                            offer,
                        };
                    }
                    return Ok(());
                }
            }
            Phase::Refreshing { code, .. }
                if *code == info.code
                    && n.sharing.active.as_ref().map(|s| &s.offer) == info.offer.as_ref() => {}
            _ => return Err(CHANGED.into()),
        }
        let i = self.install.as_ref().ok_or("Load a game folder first.")?;
        if n.sharing.is_mission() {
            n.sharing.verify_mission_against_rules(i)?;
        }
        if !n
            .sharing
            .accepts_selection(&info.map, info.option_layout_selected)
        {
            return Err(CHANGED.into());
        }
        let local = n
            .sharing
            .index(i, &info.map, info.option_layout_selected)
            .and_then(|index| n.sharing.choice(i, index))
            .filter(|m| m.starts == info.map.starts);
        if local.is_none()
            && (info.option_layout_selected || n.sharing.has_binding() || n.sharing.is_mission())
        {
            return Err("The selected map is unavailable. Check the game folder.".into());
        }
        let rules_hash = n.sharing.hash(i).to_owned();
        let content = n.sharing.id();
        let code = info.code;
        let is_mission = n.sharing.is_mission();
        let mission_meta = match rejoin.as_ref() {
            Some(r) if is_mission => Some(self.mission_rejoin_metadata(&r.code, r.slot)),
            _ => None,
        };
        let message = if let Some(r) = rejoin {
            // The same mod can resolve differently on another base. Give
            // the player a chance to correct it without losing the ticket.
            if rules_hash != info.rules_hash {
                return Err(
                    "Rules differ. Restore the original game folder and rules, then reconnect."
                        .into(),
                );
            }
            ToRelay::Rejoin {
                content,
                code: r.code,
                slot: r.slot,
                ticket: r.ticket,
                build: self.build.clone(),
                rules_hash,
                mission: mission_meta,
            }
        } else {
            let map_hash = local.map_or_else(|| "-".into(), |m| m.hash);
            ToRelay::Join {
                option_layout_selected: info.option_layout_selected,
                content,
                code: code.clone(),
                name: self.netform.name.trim().to_owned(),
                build: self.build.clone(),
                rules_hash,
                map_hash,
            }
        };
        if let Some(n) = self.net.as_mut() {
            n.sharing.phase = Phase::Sent { code, since: now };
            n.send(&message);
        }
        Ok(())
    }

    pub(super) fn content_part(&mut self, chunk: Chunk, now: u64) -> Result<(), String> {
        let Some(n) = self.net.as_mut() else {
            return Ok(());
        };
        let Phase::Receiving(d) = &mut n.sharing.phase else {
            return Err("Received unexpected room content.".into());
        };
        d.add(chunk, now)?;
        if d.bytes.len() < d.end as usize {
            return Ok(());
        }
        if d.end < d.offer.size() {
            let request = d.request(&n.intent);
            n.send(&request);
            return Ok(());
        }
        let Phase::Receiving(d) = std::mem::take(&mut n.sharing.phase) else {
            unreachable!()
        };
        if !d.verifier.complete(&d.offer) {
            return Err(INTERRUPTED.into());
        }
        let ticket = Arc::new(());
        n.sharing.phase = Phase::Preparing {
            code: d.code,
            offer: d.offer.clone(),
            layout: None,
            saved: None,
            ticket: ticket.clone(),
        };
        let request = Import::room(d.offer, d.bytes, Arc::downgrade(&n.lifetime), ticket);
        self.begin_job(Job::Import(request));
        self.busy = false;
        Ok(())
    }

    fn shared_files_error(&mut self, reason: String) {
        self.content_error(format!("Cannot use the shared files. {reason}"));
    }

    pub(in crate::game::client) fn imported_room(&mut self, ticket: Arc<()>, result: ReadResult) {
        let Some(n) = self.net.as_ref() else { return };
        let Phase::Preparing {
            code,
            offer,
            ticket: expected,
            ..
        } = &n.sharing.phase
        else {
            return;
        };
        if !Arc::ptr_eq(expected, &ticket) {
            return;
        }
        let (code, offer) = (code.clone(), offer.clone());
        let next = result.and_then(|files| {
            let choice = files.library.resolve()?.map(ModChoice::Apply);
            self.prepare_content(code, offer, files.layout, files.saved, choice)
        });
        if let Err(why) = next {
            self.shared_files_error(why);
        }
    }

    fn prepare_content(
        &mut self,
        code: String,
        offer: Offer,
        layout: Option<Arc<LocalMap>>,
        saved: Option<Arc<SavedRoom>>,
        choice: Option<ModChoice>,
    ) -> Result<(), String> {
        let n = self.net.as_mut().ok_or(INTERRUPTED)?;
        // A base-only save must not accidentally pick up unrelated menu
        // mods. A private game with standalone rules needs those locally.
        let choice = choice.or_else(|| {
            saved
                .as_ref()
                .filter(|s| !s.file.core.loose_rules)
                .map(|_| ModChoice::Remove)
        });
        let Some(choice) = choice else {
            if saved.is_some() && (self.package.is_some() || self.rule_files.is_empty()) {
                return Err(
                    "Restore the original --rules files before joining this saved game.".into(),
                );
            }
            self.refresh_content(code, Shared::new(offer, None, layout, saved)?);
            return Ok(());
        };
        let vfs = self.vfs.clone().ok_or("The install is busy.")?;
        let ticket = Arc::new(());
        let lifetime = Arc::downgrade(&n.lifetime);
        n.sharing.phase = Phase::Preparing {
            code,
            offer,
            layout,
            saved,
            ticket: ticket.clone(),
        };
        self.begin_job(Job::Mod {
            choice,
            vfs,
            pack: self.active_pack(),
            cosmetic_only_required: false,
            ticket,
            lifetime: Some(lifetime),
        });
        // The private copy is never committed to the local menu. Keep Cancel
        // live while it loads and invalidate the ticket if the link drops.
        self.busy = false;
        Ok(())
    }

    pub(in crate::game::client) fn preparing_content(&self) -> bool {
        self.net.as_ref().is_some_and(|n| n.sharing.preparing())
    }

    pub(in crate::game::client) fn prepared_content(
        &mut self,
        ticket: Arc<()>,
        package: Option<Arc<ModSet>>,
        menu: Result<Box<Install>, String>,
    ) {
        let Some(n) = self.net.as_mut() else { return };
        let Phase::Preparing {
            ticket: expected, ..
        } = &n.sharing.phase
        else {
            return;
        };
        if !Arc::ptr_eq(expected, &ticket) {
            return;
        }
        let Phase::Preparing {
            code,
            offer,
            layout,
            saved,
            ..
        } = std::mem::take(&mut n.sharing.phase)
        else {
            unreachable!()
        };
        let shared = match Shared::new(offer, package, layout, saved) {
            Ok(s) => s,
            Err(why) => {
                // A failed ZIP parse returned no package. Keep its diagnostic.
                let why = menu.err().unwrap_or(why);
                return self.shared_files_error(why);
            }
        };
        let mut i = match menu {
            Ok(i) => i,
            Err(why) if matches!(n.intent, Intent::Rejoin(_)) => {
                // The verified patch may reference a unit missing from this
                // install. Keep the files for the ticket, never the failed rules.
                self.rejoin_content = Some(shared);
                let why = mod_package::diagnostic(&why);
                return self.content_error(format!(
                    "Restore the original game folder and reconnect. {why}"
                ));
            }
            Err(why) => return self.shared_files_error(why),
        };
        crate::game::strings::apply_country_names(
            &mut i.setup,
            shared.package.as_deref().and_then(|p| p.strings.as_ref()),
        );
        i.setup.mod_ais = if shared
            .offer
            .resume
            .as_ref()
            .is_some_and(|r| !r.shared_scripts)
        {
            Vec::new()
        } else {
            shared
                .package
                .as_deref()
                .map(ModSet::ai_names)
                .unwrap_or_default()
        };
        if let Some(mission) = shared.offer.mission.as_ref()
            && let Some(pkg) = shared.package.as_deref()
            && let Err(why) =
                super::super::campaign::verify_canonical_mission_offer(pkg, &i.setup, mission)
        {
            return self.shared_files_error(why);
        }
        n.sharing.rules = Some(Rules::new(*i));
        self.refresh_content(code, shared);
    }

    pub(in crate::game::client) fn prepare_room_game(
        &self,
        s: &mut crate::game::session::Session,
    ) -> Result<(), String> {
        let Some(n) = self.net.as_ref() else {
            return Ok(());
        };
        let b = n.begin.as_ref().ok_or(CHANGED)?;
        if !n.sharing.accepts_options(&b.map, &b.setup)
            || s.play.game.replay().mod_options != b.setup.mod_options
        {
            return Err(CHANGED.into());
        }
        let Some(shared) = &n.sharing.active else {
            if s.play.game.has_unbound_named_ai() {
                return Err("Named mod AI requires shared mod scripts.".into());
            }
            return s
                .play
                .game
                .validate_action_scripts()
                .map_err(|e| e.to_string());
        };
        if s.map_id != b.map.hash || Some(shared.offer.id) != b.content {
            return Err(CHANGED.into());
        }
        b.check_saved_setup(&s.play.game.replay().setup, shared.saved.is_some())
            .map_err(|field| format!("The loaded game's {field} differs from the room."))?;
        if let Some(mission) = shared.offer.mission.as_ref() {
            if s.play.game.mission_key() != Some(&mission.key) {
                return Err(CHANGED.into());
            }
        } else if shared
            .offer
            .resume
            .as_ref()
            .is_none_or(|r| r.shared_scripts)
            && let Some(p) = &shared.package
            && (p.ai.is_some() || !p.ais.is_empty() || !p.scripts.is_empty())
        {
            let named = p.ai_programs();
            s.play
                .game
                .install_room_scripts_with_named(p.ai.as_ref(), &named, &p.scripts)
                .map_err(|e| format!("Cannot start the shared scripts. {e:?}"))?;
            s.play.capture.refresh_start(&s.play.game);
        } else if s.play.game.has_unbound_named_ai() {
            return Err("Named mod AI requires shared mod scripts.".into());
        }
        s.play
            .game
            .validate_action_scripts()
            .map_err(|e| e.to_string())?;
        if let Some(saved) = &shared.saved {
            let file = &saved.file;
            file.core.check_start(&s.play.game)?;
            let game = file.restore(&s.play.game).ok_or(
                "Cannot verify the original saved state. Check the game folder, rules and build.",
            )?;
            s.restore_match(game, file.index.clone(), &file.core.view, file.core.speed);
        }
        Ok(())
    }
}

impl Client {
    fn room_offer(&self) -> Option<(&Offer, Stage)> {
        let sharing = &self.net.as_ref()?.sharing;
        Some(match &sharing.phase {
            Phase::Consent { offer, .. } => (offer, Stage::Offer),
            Phase::Receiving(d) => {
                let percent = d.bytes.len() as u64 * 100 / u64::from(d.offer.size());
                (&d.offer, Stage::Receiving(percent as u8))
            }
            Phase::Preparing { offer, .. } => (offer, Stage::Preparing),
            Phase::Refreshing { .. } => (&sharing.active.as_ref()?.offer, Stage::Preparing),
            _ => return None,
        })
    }

    pub(in crate::game::client) fn sharing_stage(&self) -> Option<Stage> {
        if self.share_host.is_some() {
            Some(Stage::Host)
        } else {
            self.room_offer().map(|(_, stage)| stage)
        }
    }

    #[cfg(test)]
    pub(in crate::game::client) fn shared_offer(&self) -> Option<&Offer> {
        self.net.as_ref()?.sharing.active.as_ref().map(|s| &s.offer)
    }

    pub(in crate::game::client) fn content_dialog(&self) -> Option<Dialog> {
        let (mods, layout, stage, saved, mission, pkg) = if self.share_host.is_some()
            && let Some(mission_host) = &self.campaign.pending_coop_host
        {
            let offer = &mission_host.shared.offer;
            (
                offer.mods.clone(),
                0,
                Stage::Host,
                None,
                offer.mission.as_deref(),
                mission_host.shared.package.as_deref(),
            )
        } else if self.share_host.is_some() && self.files.host.is_some() {
            let shared = &self.files.host.as_ref()?.shared;
            let offer = &shared.offer;
            (
                offer.mods.clone(),
                offer.layout.map_or(0, |m| m.len),
                Stage::Host,
                offer.resume.as_deref(),
                offer.mission.as_deref(),
                shared.package.as_deref(),
            )
        } else if self.share_host.is_some() {
            let mods = shared_descriptions(self.active_mod()).collect();
            let layout = self
                .generation
                .selected
                .as_ref()
                .map_or(0, |p| p.map.bytes.len() as u32);
            (mods, layout, Stage::Host, None, None, None)
        } else {
            let (offer, stage) = self.room_offer()?;
            let pkg = self
                .net
                .as_ref()
                .and_then(|n| n.sharing.active.as_ref())
                .and_then(|a| a.package.as_deref());
            (
                offer.mods.clone(),
                offer.layout.map_or(0, |m| m.len),
                stage,
                offer.resume.as_deref(),
                offer.mission.as_deref(),
                pkg,
            )
        };
        let mission_summary = mission.map(|m| {
            let players = m
                .setup
                .players()
                .filter(|(_, s)| s.kind == glasnost_ui::setup::SlotKind::Human)
                .count();
            if let Some(ac) = pkg.and_then(|p| p.campaign_by_owner(&m.key.owner_id))
                && let Some(cm) = ac.campaign.mission(&m.key.mission_id)
            {
                let camp_title = ac
                    .campaign
                    .localize(None, &ac.campaign.title)
                    .unwrap_or(&m.key.owner_id);
                let mission_title = ac
                    .campaign
                    .localize(None, &cm.title)
                    .unwrap_or(&m.key.mission_id);
                format!(
                    "Co-op mission: {camp_title} - {mission_title} ({players}P, map: {})",
                    m.map.label
                )
            } else {
                format!(
                    "Co-op mission: {} v{} / {} ({players}P, map: {})",
                    m.key.owner_id, m.key.owner_version, m.key.mission_id, m.map.label
                )
            }
        });
        Some(Dialog {
            has_options: self.share_host.is_some()
                && self.campaign.pending_coop_host.is_none()
                && saved.is_none()
                && mission.is_none()
                && self.active_mod().is_some_and(|p| !p.options().is_empty()),
            saved: saved.map(|s| glasnost_ui::netmenu::share::SavedGame {
                map: s.map.label.clone(),
                tick: s.tick,
                bytes: s.file.len,
                local_rules: s.local_rules,
                scripts: s.shared_scripts,
            }),
            mission_summary,
            mods: mods
                .into_iter()
                .map(|m| ShareMod {
                    name: m.name,
                    zip: m.zip.len,
                    gameplay: m.scripts.gameplay,
                    ai: m.scripts.ai,
                    generators: m.scripts.generators,
                })
                .collect(),
            layout,
            stage,
        })
    }
}

#[test]
fn two_cold_downloads_leave_room_for_fast_frames_and_snapshot_parts() {
    use glasnost_net::hub::{Entropy, Hub, Limits};
    use glasnost_net::lobby::content::{MAX_LAYOUT, MAX_ZIP};

    struct Unused;
    impl Entropy for Unused {
        fn fill(&mut self, _: &mut [u8]) {
            unreachable!()
        }
    }

    let limits = Limits::default();
    let mut hub = Hub::new(limits, Box::new(Unused));
    let sender = hub.connect(0).unwrap();
    // The hub charges one token per message regardless of its contents.
    // Send pings to exercise its actual rate limiter without copying 136 MiB.
    let msg = glasnost_net::lobby::wire::encode(&ToRelay::Ping { stamp: 0 });
    let mut sharing = Sharing::default();
    for to in [0, 1] {
        sharing.windows.push_back(Window {
            to,
            offset: 0,
            end: WINDOW_BYTES,
        });
    }
    let period = super::net_period_ms(0) as u64;
    let mut next_part = 0;
    for now in (0..limits.grace_ms).step_by(8) {
        // A due resend before stepping and a new frame immediately after.
        let mut messages = 2 * u32::from(now.is_multiple_of(period));
        messages += u32::from(now.is_multiple_of(super::RELAY_PING_MS));
        let saving = now < 10_000;
        if saving && now >= next_part {
            messages += 1;
            next_part = now + super::PART_EVERY_MS;
        }
        if let Some(mut w) = sharing.next_window(now, true, saving) {
            messages += (w.end - w.offset).div_ceil(CHUNK_BYTES);
            if w.end < MAX_ZIP + MAX_LAYOUT {
                w.offset = w.end;
                w.end = (w.offset + WINDOW_BYTES).min(MAX_ZIP + MAX_LAYOUT);
                sharing.windows.push_back(w);
            }
        }
        for _ in 0..messages {
            hub.receive(now, sender, &msg);
        }
        hub.take_out();
        assert_eq!(hub.stats().closed_rate, 0, "donor dropped at {now} ms");
    }
    assert!(
        sharing.windows.is_empty(),
        "both transfers fit in the grace period"
    );
}

#[test]
fn sharing_strips_mod_ais_when_resumed_room_disables_shared_scripts() {
    use crate::game::mod_package::{ModLibrary, ModPackage, tests::zip};
    use glasnost_net::lobby::content::{FileInfo, Offer, Resume};

    let bytes = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Named","ais":[{"name":"Scout","file":"scout.lua"}]}"#,
        ),
        ("scout.lua", b"memory.n = 1"),
    ]);
    let pkg = Arc::new(ModPackage::parse(&bytes).unwrap());
    let set = ModLibrary::single(pkg).resolve().unwrap().unwrap();
    let mut offer = Offer::new(shared_descriptions(Some(&set)).collect(), None).unwrap();
    let fallback = SetupRules {
        money: 10000,
        money_range: (0, 10000, 500),
        units: 0,
        units_range: (0, 10),
        bases: true,
        flags: [false; 5],
        game_speed: 3,
        countries: vec!["West".into()],
        country_names: Vec::new(),
        mod_ais: vec!["Scout".into()],
        colours: Vec::new(),
    };

    // Regular shared room with a package keeps mod_ais.
    let mut sharing = Sharing {
        active: Some(Arc::new(Shared {
            offer: offer.clone(),
            saved: None,
            package: Some(set.clone()),
            generated: None,
            maps: Vec::new(),
            mission_map: None,
        })),
        ..Sharing::default()
    };
    assert_eq!(sharing.shown(&fallback, false).mod_ais, ["Scout"]);

    // Resumed room with shared_scripts: false strips mod_ais.
    offer.resume = Some(Box::new(Resume {
        option_source: None,
        file: FileInfo::of(b"save"),
        map: MapChoice {
            hash: "map-0".into(),
            label: "Test".into(),
            starts: 2,
        },
        setup: glasnost_ui::setup::Setup::new(&fallback),
        names: vec!["A".into(), "B".into()],
        seed: 1,
        tick: 10,
        speed: 3,
        state: [0; 32],
        local_rules: false,
        shared_scripts: false,
    }));
    sharing.active = Some(Arc::new(Shared {
        offer,
        saved: None,
        package: Some(set),
        generated: None,
        maps: Vec::new(),
        mission_map: None,
    }));
    assert!(sharing.shown(&fallback, false).mod_ais.is_empty());
}
