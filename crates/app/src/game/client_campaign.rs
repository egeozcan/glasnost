//! Scripted campaign browser, mission briefing, result flow, local progression,
//! and co-op mission interruption/terminal agreement state machine (`#631`).

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use glasnost_ai::game::{Game, MissionOutcome};
use glasnost_audio::CueBus;
use glasnost_net::hub::MISSION_DECISION_TIMEOUT_MS;
use glasnost_net::lobby::content::{MissionOffer, ModInfo, Offer};
use glasnost_net::lobby::{
    Begin, MapChoice, MissionBegin, MissionDecision, MissionRejoin, MissionReport,
    MissionResultKind, ToRelay,
};
use glasnost_net::rejoin::{Transfer, mission_chain_seed};
use glasnost_net::sim::hash_from_hex;
use glasnost_net::{Session as Lockstep, StartInfo};
use glasnost_sim::mission::{
    MissionHouseRole, MissionKey, MissionOpening, MissionRuntimeMeta, MissionSurrenderTracker,
};
use glasnost_sim::mod_options::ModOptions;
use glasnost_sim::world::{AiDifficulty, AiSeat};
use glasnost_ui::campaign::{
    self, BRIEFING_IMAGE, BriefingRole, BriefingView, CampaignHit, CampaignMetrics, CampaignModel,
    CampaignState, CampaignSummary, CueButtonState, MissionLockState, MissionModeBadge,
    MissionSummary,
};
use glasnost_ui::draw::DrawList;
use glasnost_ui::end::{CampaignAgreementView, CampaignEnd, End};
use glasnost_ui::geom::{Point, SafeArea};
use glasnost_ui::mod_hud::{MissionHudLookup, ObjectiveRow, TrackerRow};
use glasnost_ui::setup::{MAX_SLOTS, MapEntry, Setup, SetupRules, Slot, SlotKind};
use glasnost_ui::shell::Screen;
use glasnost_ui::widget::{Focus, Targets};
use sha2::{Digest, Sha256};

use super::net::Shared;
use super::records::{MissionStartJob, MissionStarted};
use super::{Client, Key};
use crate::game::mod_package::campaign::{CampaignManifest, CampaignMission, CampaignMode};
use crate::game::mod_package::{LaunchPrograms, ModSet};
use crate::game::recording::map_label;
use crate::game::session::MapOrigin;
use crate::settings::{FinalReportRecord, MissionInterruption, ProgressKey};

/// Canonical SHA-256 digest of a [`StartInfo`] used to pin interruption evidence.
pub(super) fn start_info_digest(info: &StartInfo) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"glasnost mission start info v1\0");
    h.update(postcard::to_allocvec(info).expect("StartInfo serializes"));
    h.finalize().into()
}

pub(super) fn encode_result_kind(kind: MissionResultKind) -> u8 {
    match kind {
        MissionResultKind::Success => 1,
        MissionResultKind::Draw => 2,
        MissionResultKind::Failure => 3,
    }
}

/// Immutable verified mission launch plan carried across worker boundaries and
/// retained for the duration of the active match and its result screen.
#[derive(Clone)]
pub(in crate::game::client) struct MissionStartPlan {
    pub owner_id: String,
    pub owner_version: String,
    pub owner_zip_sha256: [u8; 32],
    pub mission_id: String,
    pub map_name: String,
    pub map_label: String,
    pub map_origin: MapOrigin,
    pub opening: MissionOpening,
    pub meta: MissionRuntimeMeta,
    pub key: MissionKey,
    pub programs: LaunchPrograms,
    pub hud_lookup: MissionHudLookup,
    pub mod_options: ModOptions,
    pub default_ai: Option<glasnost_ai::lua::Program>,
    pub named_ais: Vec<glasnost_ai::lua::Program>,
    pub package: Arc<ModSet>,
    pub is_coop: bool,
    pub is_guest: bool,
}

impl MissionStartPlan {
    pub(super) fn progress_key(&self) -> Option<ProgressKey> {
        ProgressKey::new(&self.owner_id, &self.owner_version, self.owner_zip_sha256)
    }
}

/// Frozen co-op campaign host staging kept between clicking `Host co-op` on
/// the briefing screen and creating the room on the Multiplayer screen.
pub(super) struct CoopMissionHost {
    pub shared: Arc<Shared>,
    #[allow(dead_code)]
    pub owner_id: String,
    #[allow(dead_code)]
    pub mission_id: String,
    #[allow(dead_code)]
    pub mod_options: ModOptions,
}

/// Guest retry context kept in memory after a co-op mission result screen so
/// a guest can explicitly re-host or retry the just-played mission through
/// refreshed consent without auto-installing guest ZIPs into `self.library`.
#[derive(Clone)]
pub(super) struct RetryOverride {
    pub package: Arc<ModSet>,
    pub owner_id: String,
    pub mission_id: String,
    pub mod_options: ModOptions,
}

/// Terminal agreement state for the currently active campaign mission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MissionAgreement {
    Solo,
    Pending {
        started_ms: i64,
        report: MissionReport,
    },
    Confirmed {
        unlocked: bool,
    },
    Unconfirmed {
        reason: String,
    },
}

/// Compact snapshot of campaign agreement UI state tracked by `NetworkView`
/// and `BackgroundView` (`#631` R6 P2.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CampaignAgreementSnapshot {
    Solo,
    Pending { seconds_left: u32 },
    Confirmed { unlocked: bool },
    Unconfirmed { reason: String },
}

/// Runtime state for the currently live or just-finished campaign mission.
pub(super) struct ActiveMission {
    pub plan: MissionStartPlan,
    #[allow(dead_code)]
    pub launch_ticket: u64,
    pub credited: bool,
    pub agreement: MissionAgreement,
    pub disputed_reason: Option<String>,
    pub interruption: Option<MissionInterruption>,
    pub base_ticks: u32,
    #[allow(dead_code)]
    pub base_orders_len: usize,
    pub match_digest: Option<[u8; 32]>,
    pub instance: Option<[u8; 16]>,
    pub start_info_digest: Option<[u8; 32]>,
    pub slot: Option<u8>,
    pub interruption_gen: u64,
    pub report_sent: bool,
    pub abort_sent: bool,
    pub early_decision: Option<MissionDecision>,
    pub result_cue: Option<(Arc<Vec<u8>>, CueBus)>,
}

/// Outcome of reconciling an incoming co-op mission `Transfer` against
/// independently retained interruption evidence (`#631` R2 P1 / R3 P1).
pub(super) enum MissionReconcile {
    /// Nonterminal donor is strictly behind our observed `H` (or behind `F.ran`).
    /// Reject transfer, close catch-up connection before `CaughtUp`, keep ticket
    /// and evidence intact for retry.
    Stale(String),
    /// Transfer is structurally valid and may be installed; if `veto` is `Some`,
    /// the launch is permanently marked disputed/unconfirmed (diagnostic only).
    Adopt { veto: Option<String> },
}

/// Campaign UI, briefing, launch, and agreement state owned by [`Client`].
pub(super) struct State {
    pub ui: CampaignState,
    pub targets: Targets<CampaignHit>,
    pub focus: Focus<CampaignHit>,
    pub metrics: CampaignMetrics,
    pub guest_briefing: bool,
    pub status: Option<(String, bool)>,
    pub uploaded_art: Option<(String, String, String)>,
    pub pending_coop_host: Option<CoopMissionHost>,
    pub retry_override: Option<RetryOverride>,
    pub active: Option<ActiveMission>,
    pub in_memory_interruption: Option<MissionInterruption>,
    pub next_launch_ticket: u64,
    pub launch_lifetime: Arc<()>,
    pub pending_mission_ticket: Option<u64>,
    pub pending_mission_net: bool,
    pub pending_ordinary_programs: Option<LaunchPrograms>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            ui: CampaignState::default(),
            targets: Targets::new(),
            focus: Focus::new(),
            metrics: CampaignMetrics::default(),
            guest_briefing: false,
            status: None,
            uploaded_art: None,
            pending_coop_host: None,
            retry_override: None,
            active: None,
            in_memory_interruption: None,
            next_launch_ticket: 1,
            launch_lifetime: Arc::new(()),
            pending_mission_ticket: None,
            pending_mission_net: false,
            pending_ordinary_programs: None,
        }
    }
}

impl State {
    pub(super) fn alloc_ticket(&mut self) -> (u64, Weak<()>) {
        self.next_launch_ticket = self.next_launch_ticket.wrapping_add(1).max(1);
        self.launch_lifetime = Arc::new(());
        (
            self.next_launch_ticket,
            Arc::downgrade(&self.launch_lifetime),
        )
    }

    pub(super) fn invalidate_pending_launch(&mut self) {
        self.launch_lifetime = Arc::new(());
        self.pending_mission_ticket = None;
        self.pending_mission_net = false;
    }
}

/// Build the canonical pinned [`Setup`] and direct owner [`MapChoice`] for one
/// campaign mission from verified packages and resolved [`SetupRules`].
pub(super) fn build_mission_setup(
    set: &ModSet,
    owner_id: &str,
    mission_id: &str,
    rules: &SetupRules,
    mod_options: ModOptions,
) -> Result<(Setup, MapChoice), String> {
    let active = set
        .campaign_by_owner(owner_id)
        .ok_or_else(|| format!("campaign owner '{owner_id}' is not active"))?;
    let mission = active
        .campaign
        .mission(mission_id)
        .ok_or_else(|| format!("campaign '{owner_id}' has no mission '{mission_id}'"))?;
    let (_map_idx, local_map, _meta) = set
        .mission_map_with_meta(owner_id, &mission.map)
        .ok_or_else(|| {
            format!(
                "campaign '{owner_id}' mission '{mission_id}' map '{}' missing in owner ZIP",
                mission.map
            )
        })?;
    set.option_constraints()
        .validate(&mod_options)
        .map_err(|why| format!("invalid campaign mod options: {why}"))?;

    let named_ais = set.ai_names();
    let mut slots = [Slot::closed(); MAX_SLOTS];
    if mission.scenario.houses.len() > MAX_SLOTS {
        return Err("mission scenario exceeds maximum player slots".into());
    }
    for (i, house) in mission.scenario.houses.iter().enumerate() {
        let mut matches = rules
            .countries
            .iter()
            .enumerate()
            .filter(|(_, c)| c.as_str() == house.country);
        let Some((country_idx, _)) = matches.next() else {
            return Err(format!(
                "mission '{}' house '{}': country '{}' is not offered by this installation",
                mission.id, house.id, house.country
            ));
        };
        if matches.next().is_some() {
            return Err(format!(
                "mission '{}' house '{}': country '{}' is ambiguous",
                mission.id, house.id, house.country
            ));
        }
        let ai = match house.role {
            MissionHouseRole::Human => AiSeat::DEFAULT,
            MissionHouseRole::Ai => match &house.ai {
                None => AiSeat::DEFAULT,
                Some(ai_name) => {
                    let ai_matches: Vec<usize> = named_ais
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, n)| n.eq_ignore_ascii_case(ai_name).then_some(idx))
                        .collect();
                    if ai_matches.len() != 1 {
                        return Err(format!(
                            "mission '{}' house '{}': named AI '{}' is unavailable or ambiguous",
                            mission.id, house.id, ai_name
                        ));
                    }
                    let idx = ai_matches[0];
                    if idx >= glasnost_ai::scripts::MAX_MOD_AIS {
                        return Err(format!(
                            "mission '{}' house '{}': named AI '{}' index out of range",
                            mission.id, house.id, ai_name
                        ));
                    }
                    AiSeat {
                        script: glasnost_ai::scripts::MOD_ID_BASE + idx as u8,
                        difficulty: AiDifficulty::Normal,
                    }
                }
            },
        };
        slots[i] = Slot {
            kind: match house.role {
                MissionHouseRole::Human => SlotKind::Human,
                MissionHouseRole::Ai => SlotKind::Ai,
            },
            country: Some(country_idx),
            colour: Some(i as u8),
            team: Some(house.team),
            start: Some(house.start),
            ai,
        };
    }
    let setup = Setup::mission_pinned(rules, slots, mod_options);
    let map = MapChoice {
        hash: local_map.hash.clone(),
        label: map_label(local_map.entry.label.clone()),
        starts: local_map.entry.starts,
    };
    let entries = [MapEntry {
        label: map.label.clone(),
        starts: map.starts,
    }];
    // Revalidate pinned lobby shape strictly (including strict AI script bounds).
    let _ = setup.mission_lobby(rules, &entries)?;
    Ok((setup, map))
}

/// Independently rebuild and verify every canonical field of a [`MissionOffer`]
/// from verified enabled packages and resolved [`SetupRules`] (never trusting
/// relay metadata).
pub(super) fn verify_canonical_mission_offer(
    set: &ModSet,
    rules: &SetupRules,
    offer: &MissionOffer,
) -> Result<(), String> {
    let key = &offer.key;
    key.validate()?;
    if set.shared_inputs_digest() != key.shared_inputs_digest {
        return Err("Room shared ZIP list disagrees with the campaign mission digest.".into());
    }
    let active = set.campaign_by_owner(&key.owner_id).ok_or_else(|| {
        format!(
            "Campaign owner '{}' is missing from room mods.",
            key.owner_id
        )
    })?;
    if active.campaign.owner_version() != key.owner_version
        || active.package.zip_sha256() != key.owner_zip_sha256
    {
        return Err("Campaign archive version or digest disagrees with the room offer.".into());
    }
    let mission = active
        .campaign
        .mission(&key.mission_id)
        .ok_or_else(|| format!("Mission '{}' is not declared in campaign.", key.mission_id))?;
    if mission.mode != CampaignMode::Coop {
        return Err("Only co-op campaign missions can be hosted in a multiplayer room.".into());
    }
    if mission.map != key.map_name {
        return Err("Mission map name disagrees with the campaign manifest.".into());
    }
    let (_map_idx, _local_map, map_meta) = set
        .mission_map_with_meta(&key.owner_id, &key.map_name)
        .ok_or_else(|| format!("Mission map '{}' missing from owner archive.", key.map_name))?;
    if map_meta.sha256() != key.map_sha256 {
        return Err("Mission map SHA-256 disagrees with the campaign archive.".into());
    }
    if offer.setup.option_layout_selected {
        return Err("Campaign mission room cannot use a generated option layout.".into());
    }
    let (expected_setup, expected_map) = build_mission_setup(
        set,
        &key.owner_id,
        &key.mission_id,
        rules,
        offer.setup.mod_options.clone(),
    )?;
    if offer.map != expected_map {
        return Err("Room mission map disagrees with the campaign archive.".into());
    }
    if offer.setup != expected_setup {
        return Err("Room mission setup disagrees with the canonical campaign scenario.".into());
    }
    Ok(())
}

/// Build verified [`MissionHudLookup`] for a mission in `locale` (with fallback
/// to `campaign.default_locale`).
pub(super) fn build_mission_hud_lookup(
    campaign: &CampaignManifest,
    mission: &CampaignMission,
    locale: Option<&str>,
) -> MissionHudLookup {
    let resolved = campaign.resolve_locale(locale);
    let objectives = mission
        .objectives
        .iter()
        .map(|o| {
            let label = campaign
                .localize(Some(resolved), &o.text)
                .unwrap_or(&o.id)
                .to_owned();
            (o.id.clone(), label)
        })
        .collect();
    let transmissions = mission
        .transmissions
        .iter()
        .map(|t| {
            let text = campaign
                .localize(Some(resolved), &t.text)
                .unwrap_or(&t.id)
                .to_owned();
            (t.id.clone(), text)
        })
        .collect();
    MissionHudLookup {
        publisher: 0,
        objectives,
        transmissions,
    }
}

/// Build the deterministic [`MissionStartPlan`] (opening, key, runtime metadata,
/// mission-bound `LaunchPrograms`, direct owner map origin, and HUD localization)
/// from an active shared [`ModSet`].
pub(super) fn build_mission_start_plan(
    package: Arc<ModSet>,
    owner_id: &str,
    mission_id: &str,
    mod_options: ModOptions,
    locale: Option<&str>,
    is_coop: bool,
    is_guest: bool,
) -> Result<MissionStartPlan, String> {
    let active = package
        .campaign_by_owner(owner_id)
        .ok_or_else(|| format!("campaign owner '{owner_id}' is not active"))?;
    let mission = active
        .campaign
        .mission(mission_id)
        .ok_or_else(|| format!("campaign '{owner_id}' has no mission '{mission_id}'"))?;
    let expected_mode = if is_coop {
        CampaignMode::Coop
    } else {
        CampaignMode::Solo
    };
    if mission.mode != expected_mode {
        return Err(format!(
            "mission '{}' is a {} mission",
            mission.id,
            mission.mode.as_str()
        ));
    }
    let (map_index, local_map, map_meta) = package
        .mission_map_with_meta(owner_id, &mission.map)
        .ok_or_else(|| {
            format!(
                "campaign '{owner_id}' mission '{mission_id}' map '{}' missing in owner ZIP",
                mission.map
            )
        })?;
    package
        .option_constraints()
        .validate(&mod_options)
        .map_err(|why| format!("invalid campaign mod options: {why}"))?;

    let opening = mission.scenario.to_mission_opening();
    opening.validate()?;
    let key = MissionKey {
        owner_id: active.campaign.owner_id().to_owned(),
        owner_version: active.campaign.owner_version().to_owned(),
        owner_zip_sha256: active.campaign.owner_zip_sha256(),
        mission_id: mission.id.clone(),
        map_name: mission.map.clone(),
        map_sha256: map_meta.sha256(),
        shared_inputs_digest: package.shared_inputs_digest(),
    };
    key.validate()?;
    let objective_ids = mission.objectives.iter().map(|o| o.id.clone()).collect();
    let transmission_ids = mission.transmissions.iter().map(|t| t.id.clone()).collect();
    let meta =
        MissionRuntimeMeta::from_opening(key.clone(), &opening, objective_ids, transmission_ids)?;
    let programs = package.launch_programs_for_mission(owner_id, mission_id, &meta)?;
    let hud_lookup = build_mission_hud_lookup(active.campaign, mission, locale);
    let default_ai = package.ai.clone();
    let named_ais = package.ai_programs();
    let owner_version = active.campaign.owner_version().to_owned();
    let owner_zip_sha256 = active.campaign.owner_zip_sha256();
    let map_origin = MapOrigin::MissionPackaged {
        owner_index: active.owner_zip_index,
        map_index,
    };
    let map_lbl = map_label(local_map.entry.label.clone());
    Ok(MissionStartPlan {
        owner_id: owner_id.to_owned(),
        owner_version,
        owner_zip_sha256,
        mission_id: mission_id.to_owned(),
        map_name: mission.map.clone(),
        map_label: map_lbl,
        map_origin,
        opening,
        meta,
        key,
        programs,
        hud_lookup,
        mod_options,
        default_ai,
        named_ais,
        package,
        is_coop,
        is_guest,
    })
}

fn mission_lock_state(
    campaign: &CampaignManifest,
    mission: &CampaignMission,
    completed: &BTreeSet<String>,
    locale: &str,
) -> MissionLockState {
    if completed.contains(&mission.id) {
        return MissionLockState::Completed;
    }
    let missing: Vec<String> = mission
        .requires
        .iter()
        .filter(|req| !completed.contains(req.as_str()))
        .map(|req| {
            campaign
                .mission(req)
                .and_then(|m| campaign.localize(Some(locale), &m.title))
                .unwrap_or(req.as_str())
                .to_owned()
        })
        .collect();
    if missing.is_empty() {
        MissionLockState::Unlocked
    } else {
        MissionLockState::Locked(format!("Complete {} first.", missing.join(", ")))
    }
}

fn dependencies_notice(set: &ModSet, owner_id: &str) -> Option<String> {
    let shared_count = set
        .packages
        .iter()
        .filter(|p| p.is_shared_eligible())
        .count();
    let active = set.campaign_by_owner(owner_id)?;
    let mut parts = Vec::new();
    if shared_count > 1 {
        parts.push(format!("{shared_count} shared mod ZIPs active"));
    }
    if !active.package.metadata().dependencies.is_empty() {
        let deps: Vec<&str> = active
            .package
            .metadata()
            .dependencies
            .iter()
            .map(|d| d.id.as_str())
            .collect();
        parts.push(format!("Libraries: {}", deps.join(", ")));
    }
    parts.push("Mission runs only this campaign's controller script.".into());
    Some(parts.join("  /  "))
}

fn progress_key_of(campaign: &CampaignManifest) -> Option<ProgressKey> {
    ProgressKey::new(
        campaign.owner_id(),
        campaign.owner_version(),
        campaign.owner_zip_sha256(),
    )
}

impl Client {
    /// Whether the currently applied mod set contains at least one campaign.
    pub fn has_campaigns(&self) -> bool {
        self.active_mod().is_some_and(ModSet::has_campaigns)
    }

    /// Clear `BRIEFING_IMAGE` from Painter metadata, CPU fallback images, and
    /// queue its ID for GPU texture removal via `FrameImages::cleared` (`#631` R7 P2.1).
    pub(super) fn clear_briefing_image(&mut self) {
        self.painter.clear_image(BRIEFING_IMAGE);
        self.cpu_images.remove(&BRIEFING_IMAGE);
        self.campaign.uploaded_art = None;
        if !self.pending_cleared_images.contains(&BRIEFING_IMAGE) {
            self.pending_cleared_images.push(BRIEFING_IMAGE);
        }
    }

    /// Play a replaceable campaign audio cue (briefing, result, or in-game
    /// transmission), lazy-initializing `Audio` on music-less / Free Pack
    /// installs (`#631` R6 P1.2 / R8 P2.2).
    pub(super) fn play_campaign_cue(&mut self, bytes: Arc<Vec<u8>>, bus: CueBus) -> bool {
        if self.audio.is_none() {
            self.audio = Some(glasnost_audio::events::Audio::platform());
            self.apply_settings();
        }
        let Some(a) = self.audio.as_mut() else {
            return false;
        };
        a.resume();
        if matches!(a.state(), glasnost_audio::output::OutputState::Silent(_)) {
            a.stop_cue();
            return false;
        }
        match a.play_cue(bytes, bus) {
            Ok(()) => true,
            Err(why) => {
                log::warn!("campaign audio cue skipped: {why}");
                false
            }
        }
    }

    /// Stop any active campaign audio cue immediately.
    pub(super) fn stop_campaign_cue(&mut self) {
        if let Some(a) = self.audio.as_mut() {
            a.stop_cue();
        }
    }

    /// Poll `Session::take_new_transmission_cue()` and play any newly posted
    /// live campaign transmission WAV cue without blocking simulation or network.
    pub(super) fn poll_transmission_cue(&mut self) {
        let tx_id = match self.session.as_mut() {
            Some(s) => s.take_new_transmission_cue(),
            None => return,
        };
        let Some(tx_id) = tx_id else {
            return;
        };
        let cue = self.campaign.active.as_ref().and_then(|active| {
            let camp = active
                .plan
                .package
                .campaign_by_owner(&active.plan.owner_id)?;
            let mission = camp.campaign.mission(&active.plan.mission_id)?;
            let tx = mission.transmissions.iter().find(|t| t.id == tx_id)?;
            let cue_id = tx.cue.as_deref()?;
            let c = camp.campaign.cue_by_id(cue_id)?;
            Some((c.bytes.clone(), c.bus))
        });
        if let Some((bytes, bus)) = cue {
            let _ = self.play_campaign_cue(bytes, bus);
        }
    }

    /// Open the campaign browser and briefing screen from the main menu.
    pub(super) fn open_campaigns(&mut self) {
        if !self.has_campaigns() || self.install.is_none() {
            return;
        }
        self.stop_campaign_cue();
        self.campaign.guest_briefing = false;
        self.campaign.status = None;
        self.campaign.ui.confirm_reset = false;
        self.campaign.ui.list_scroll = 0;
        self.campaign.ui.intel_scroll = 0;
        self.campaign.focus = Focus::new();
        self.campaign.targets = Targets::new();
        self.campaign.retry_override = None;
        self.shell.screen = Screen::Campaigns;
    }

    /// Open the verified room mission briefing (for co-op guests before Ready,
    /// or when a host reopens briefing from the room).
    pub(super) fn open_room_mission_briefing(&mut self, guest_only: bool) {
        self.stop_campaign_cue();
        self.campaign.guest_briefing = guest_only;
        self.campaign.status = None;
        self.campaign.ui.confirm_reset = false;
        self.campaign.ui.intel_scroll = 0;
        self.campaign.focus = Focus::new();
        self.campaign.targets = Targets::new();
        self.shell.screen = Screen::Campaigns;
    }

    pub(super) fn selected_campaign_and_mission(
        &self,
    ) -> Option<(&ModSet, &CampaignManifest, &CampaignMission)> {
        if self.campaign.guest_briefing {
            let net = self.net.as_ref()?;
            let shared = net.sharing.active.as_ref()?;
            let offer = shared.offer.mission.as_ref()?;
            let set = shared.package.as_deref()?;
            let active = set.campaign_by_owner(&offer.key.owner_id)?;
            let mission = active.campaign.mission(&offer.key.mission_id)?;
            return Some((set, active.campaign, mission));
        }
        let set = self
            .campaign
            .retry_override
            .as_ref()
            .map(|r| r.package.as_ref())
            .or_else(|| self.active_mod())?;
        let camps = set.campaigns();
        if camps.is_empty() {
            return None;
        }
        let ci = self.campaign.ui.selected_campaign.min(camps.len() - 1);
        let camp = camps[ci].campaign;
        if camp.missions.is_empty() {
            return None;
        }
        let mi = self
            .campaign
            .ui
            .selected_mission
            .min(camp.missions.len() - 1);
        Some((set, camp, &camp.missions[mi]))
    }

    fn build_campaign_model(&self) -> CampaignModel {
        if self.campaign.guest_briefing {
            let briefing = self.build_guest_briefing_view();
            return CampaignModel {
                campaigns: Vec::new(),
                briefing,
                guest_only: true,
            };
        }
        let Some(set) = self
            .campaign
            .retry_override
            .as_ref()
            .map(|r| r.package.as_ref())
            .or_else(|| self.active_mod())
        else {
            return CampaignModel::default();
        };
        let active_campaigns = set.campaigns();
        if active_campaigns.is_empty() {
            return CampaignModel::default();
        }
        let mut summaries = Vec::with_capacity(active_campaigns.len());
        for ac in &active_campaigns {
            let camp = ac.campaign;
            let pkey = progress_key_of(camp);
            let completed: BTreeSet<String> = pkey
                .as_ref()
                .map(|k| {
                    self.settings
                        .campaign_progress
                        .completed(k)
                        .iter()
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let selected_locale = pkey
                .as_ref()
                .and_then(|k| self.settings.campaign_progress.locale(k));
            let loc = camp.resolve_locale(selected_locale);
            let title = camp
                .localize(Some(loc), &camp.title)
                .unwrap_or(camp.owner_id())
                .to_owned();
            let missions: Vec<MissionSummary> = camp
                .missions
                .iter()
                .map(|m| MissionSummary {
                    id: m.id.clone(),
                    title: camp
                        .localize(Some(loc), &m.title)
                        .unwrap_or(&m.id)
                        .to_owned(),
                    mode: match m.mode {
                        CampaignMode::Solo => MissionModeBadge::Solo,
                        CampaignMode::Coop => MissionModeBadge::Coop,
                    },
                    players_required: m.scenario.human_count(),
                    lock: mission_lock_state(camp, m, &completed, loc),
                })
                .collect();
            let completed_count = missions
                .iter()
                .filter(|m| m.lock == MissionLockState::Completed)
                .count();
            summaries.push(CampaignSummary {
                owner_id: camp.owner_id().to_owned(),
                owner_version: camp.owner_version().to_owned(),
                title,
                dependencies_notice: dependencies_notice(set, camp.owner_id()),
                completed_count,
                total_missions: missions.len(),
                missions,
            });
        }
        let ci = self
            .campaign
            .ui
            .selected_campaign
            .min(active_campaigns.len() - 1);
        let camp = active_campaigns[ci].campaign;
        let briefing = if camp.missions.is_empty() {
            None
        } else {
            let mi = self
                .campaign
                .ui
                .selected_mission
                .min(camp.missions.len() - 1);
            let mission = &camp.missions[mi];
            let pkey = progress_key_of(camp);
            let completed: BTreeSet<String> = pkey
                .as_ref()
                .map(|k| {
                    self.settings
                        .campaign_progress
                        .completed(k)
                        .iter()
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let selected_locale = pkey
                .as_ref()
                .and_then(|k| self.settings.campaign_progress.locale(k));
            let loc = camp.resolve_locale(selected_locale);
            let mut lock = mission_lock_state(camp, mission, &completed, loc);
            // Explicit retry of a just-played guest mission from results is
            // permitted even if prerequisites are not locally unlocked (`LOCAL.md`).
            if self
                .campaign
                .retry_override
                .as_ref()
                .is_some_and(|ov| ov.owner_id == camp.owner_id() && ov.mission_id == mission.id)
                && !lock.is_playable()
            {
                lock = MissionLockState::Unlocked;
            }
            let art = mission
                .art
                .as_deref()
                .and_then(|id| camp.art_by_id(id))
                .map(|a| {
                    (
                        BRIEFING_IMAGE,
                        (a.image.width as i32, a.image.height as i32),
                    )
                });
            let cue = match mission.cue.as_deref().and_then(|id| camp.cue_by_id(id)) {
                None => CueButtonState::None,
                Some(_) => {
                    if self.audio.as_ref().is_some_and(|a| a.has_cue()) {
                        CueButtonState::Playing
                    } else {
                        CueButtonState::Stopped
                    }
                }
            };
            let role = match mission.mode {
                CampaignMode::Solo => BriefingRole::Solo,
                CampaignMode::Coop => BriefingRole::CoopHost,
            };
            Some(BriefingView {
                campaign_title: camp
                    .localize(Some(loc), &camp.title)
                    .unwrap_or(camp.owner_id())
                    .to_owned(),
                owner_id: camp.owner_id().to_owned(),
                owner_version: camp.owner_version().to_owned(),
                dependencies_notice: dependencies_notice(set, camp.owner_id()),
                locales: camp.locale_ids().into_iter().map(str::to_owned).collect(),
                selected_locale: loc.to_owned(),
                mission_id: mission.id.clone(),
                mission_title: camp
                    .localize(Some(loc), &mission.title)
                    .unwrap_or(&mission.id)
                    .to_owned(),
                mode: match mission.mode {
                    CampaignMode::Solo => MissionModeBadge::Solo,
                    CampaignMode::Coop => MissionModeBadge::Coop,
                },
                players_required: mission.scenario.human_count(),
                lock,
                intel: camp
                    .localize(Some(loc), &mission.intel)
                    .unwrap_or("")
                    .to_owned(),
                objectives: mission
                    .objectives
                    .iter()
                    .map(|o| {
                        camp.localize(Some(loc), &o.text)
                            .unwrap_or(&o.id)
                            .to_owned()
                    })
                    .collect(),
                art,
                cue,
                has_options: !set.options().is_empty(),
                role,
                status: self.campaign.status.clone(),
            })
        };
        CampaignModel {
            campaigns: summaries,
            briefing,
            guest_only: false,
        }
    }

    fn build_guest_briefing_view(&self) -> Option<BriefingView> {
        let net = self.net.as_ref()?;
        let shared = net.sharing.active.as_ref()?;
        let offer = shared.offer.mission.as_ref()?;
        let set = shared.package.as_deref()?;
        let active = set.campaign_by_owner(&offer.key.owner_id)?;
        let camp = active.campaign;
        let mission = camp.mission(&offer.key.mission_id)?;
        let pkey = progress_key_of(camp);
        let selected_locale = pkey
            .as_ref()
            .and_then(|k| self.settings.campaign_progress.locale(k));
        let loc = camp.resolve_locale(selected_locale);
        let art = mission
            .art
            .as_deref()
            .and_then(|id| camp.art_by_id(id))
            .map(|a| {
                (
                    BRIEFING_IMAGE,
                    (a.image.width as i32, a.image.height as i32),
                )
            });
        let cue = match mission.cue.as_deref().and_then(|id| camp.cue_by_id(id)) {
            None => CueButtonState::None,
            Some(_) => {
                if self.audio.as_ref().is_some_and(|a| a.has_cue()) {
                    CueButtonState::Playing
                } else {
                    CueButtonState::Stopped
                }
            }
        };
        let room = net.room.as_ref();
        let me_ready = room.is_some_and(|v| {
            v.members
                .iter()
                .find(|m| m.id == v.you)
                .is_some_and(|m| m.ready)
        });
        let can_ready = room.is_some_and(|v| {
            v.you != v.host
                && self
                    .install
                    .as_ref()
                    .and_then(|i| net.sharing.index(i, &v.map, v.setup.option_layout_selected))
                    .is_some()
        });
        Some(BriefingView {
            campaign_title: camp
                .localize(Some(loc), &camp.title)
                .unwrap_or(camp.owner_id())
                .to_owned(),
            owner_id: camp.owner_id().to_owned(),
            owner_version: camp.owner_version().to_owned(),
            dependencies_notice: dependencies_notice(set, camp.owner_id()),
            locales: camp.locale_ids().into_iter().map(str::to_owned).collect(),
            selected_locale: loc.to_owned(),
            mission_id: mission.id.clone(),
            mission_title: camp
                .localize(Some(loc), &mission.title)
                .unwrap_or(&mission.id)
                .to_owned(),
            mode: MissionModeBadge::Coop,
            players_required: mission.scenario.human_count(),
            lock: MissionLockState::Unlocked,
            intel: camp
                .localize(Some(loc), &mission.intel)
                .unwrap_or("")
                .to_owned(),
            objectives: mission
                .objectives
                .iter()
                .map(|o| {
                    camp.localize(Some(loc), &o.text)
                        .unwrap_or(&o.id)
                        .to_owned()
                })
                .collect(),
            art,
            cue,
            has_options: false,
            role: BriefingRole::CoopGuest {
                ready: me_ready,
                can_ready,
            },
            status: self.campaign.status.clone(),
        })
    }

    /// Synchronize `BRIEFING_IMAGE` upload or removal with the currently
    /// selected mission's optional art asset (`#631` R7 P2.1).
    fn sync_briefing_art(&mut self, changed: &mut Vec<(u32, u32, u32, Vec<u8>)>) {
        let wanted = self
            .selected_campaign_and_mission()
            .and_then(|(_, camp, mission)| {
                let art_id = mission.art.as_deref()?;
                let art = camp.art_by_id(art_id)?;
                Some((
                    (
                        camp.owner_id().to_owned(),
                        camp.owner_version().to_owned(),
                        art.id.clone(),
                    ),
                    art.image.clone(),
                ))
            });
        match wanted {
            Some((identity, img)) => {
                if self.campaign.uploaded_art.as_ref() != Some(&identity) {
                    let w = img.width;
                    let h = img.height;
                    self.painter
                        .set_image_size(BRIEFING_IMAGE, (w as i32, h as i32));
                    changed.push((BRIEFING_IMAGE, w, h, img.rgba.clone()));
                    self.campaign.uploaded_art = Some(identity);
                }
            }
            None => {
                if self.campaign.uploaded_art.is_some() {
                    self.clear_briefing_image();
                }
            }
        }
    }

    /// Render the campaign browser & briefing screen.
    pub(super) fn campaign_frame(
        &mut self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        changed: &mut Vec<(u32, u32, u32, Vec<u8>)>,
    ) -> DrawList {
        self.sync_briefing_art(changed);
        let model = self.build_campaign_model();
        let (mut draw, targets, metrics) =
            campaign::view(size, safe, hover, &self.campaign.ui, &model);
        self.campaign.metrics = metrics;
        self.campaign.ui.list_scroll = metrics.list.clamp(self.campaign.ui.list_scroll);
        self.campaign.ui.intel_scroll = metrics.intel.clamp(self.campaign.ui.intel_scroll);
        self.campaign.focus.mark(&mut draw, &targets);
        self.campaign.targets = targets;
        draw
    }

    pub(super) fn campaign_reset_controls(&mut self) {
        self.campaign.targets = Targets::new();
        self.campaign.focus = Focus::new();
    }

    /// Scroll whichever campaign pane (`list` or `intel`) the pointer rests on.
    pub(super) fn campaign_scroll(&mut self, dy: i32) {
        let on_list = self.pointer.is_some_and(|p| {
            let ui = self.ui_scale().to_ui(p);
            self.campaign.metrics.list.max_scroll() > 0
                && self.campaign.metrics.list.viewport.contains(ui)
        });
        if on_list {
            self.campaign.ui.list_scroll = self
                .campaign
                .metrics
                .list
                .clamp(self.campaign.ui.list_scroll.saturating_add(dy));
        } else if self.campaign.metrics.intel.max_scroll() > 0 {
            self.campaign.ui.intel_scroll = self
                .campaign
                .metrics
                .intel
                .clamp(self.campaign.ui.intel_scroll.saturating_add(dy));
        }
    }

    pub(super) fn campaign_back(&mut self) {
        if self.campaign.ui.confirm_reset {
            self.campaign.ui.confirm_reset = false;
            self.campaign_reset_controls();
            return;
        }
        if self.campaign.guest_briefing {
            self.campaign_press(CampaignHit::GuestBack);
        } else {
            self.campaign_press(CampaignHit::Back);
        }
    }

    pub(super) fn campaign_key(&mut self, k: Key) {
        if k == Key::Escape {
            self.campaign_back();
            return;
        }
        if matches!(k, Key::PageUp | Key::PageDown) {
            let step = (self.campaign.metrics.intel.viewport.h - 16).max(32);
            self.campaign_scroll(if k == Key::PageUp { -step } else { step });
            return;
        }
        let Some(nav) = self.nav_of(k) else {
            return;
        };
        if let Some(hit) = self.campaign.focus.nav(&self.campaign.targets, nav)
            && self.campaign.targets.rect_of(&hit).is_some()
        {
            self.campaign_press(hit);
        }
    }

    /// Handle an interactive campaign browser / briefing hit.
    pub(super) fn campaign_press(&mut self, hit: CampaignHit) {
        self.campaign.status = None;
        match hit {
            CampaignHit::Back => {
                self.stop_campaign_cue();
                self.clear_briefing_image();
                self.campaign.ui.confirm_reset = false;
                self.campaign.retry_override = None;
                self.shell.screen = Screen::Menu;
                self.dispatch_pending_startup();
            }
            CampaignHit::SelectCampaign(idx) => {
                if self.campaign.ui.selected_campaign != idx {
                    self.stop_campaign_cue();
                    self.campaign.ui.selected_campaign = idx;
                    self.campaign.ui.selected_mission = 0;
                    self.campaign.ui.list_scroll = 0;
                    self.campaign.ui.intel_scroll = 0;
                    self.campaign.ui.confirm_reset = false;
                    self.campaign_reset_controls();
                }
            }
            CampaignHit::SelectMission(idx) => {
                if self.campaign.ui.selected_mission != idx {
                    self.stop_campaign_cue();
                    self.campaign.ui.selected_mission = idx;
                    self.campaign.ui.intel_scroll = 0;
                    self.campaign.ui.confirm_reset = false;
                    self.campaign_reset_controls();
                }
            }
            CampaignHit::SelectLocale(tag) => {
                // Switching locale NEVER alters lobby readiness or starts/stops lockstep.
                let key = self
                    .selected_campaign_and_mission()
                    .and_then(|(_, camp, _)| {
                        camp.locales
                            .iter()
                            .any(|l| l.id == tag)
                            .then(|| progress_key_of(camp))
                            .flatten()
                    });
                if let Some(pkey) = key
                    && self.settings.campaign_progress.set_locale(pkey, Some(tag))
                    && let Err(why) = self.save_campaign_settings()
                {
                    self.campaign.status = Some((
                        format!("Language changed for this session, but could not save: {why}"),
                        true,
                    ));
                }
            }
            CampaignHit::OpenOptions => {
                if !self.campaign.guest_briefing {
                    self.open_options();
                }
            }
            CampaignHit::ResetProgress => {
                if !self.campaign.guest_briefing {
                    self.campaign.ui.confirm_reset = true;
                    self.campaign_reset_controls();
                }
            }
            CampaignHit::CancelReset => {
                self.campaign.ui.confirm_reset = false;
                self.campaign_reset_controls();
            }
            CampaignHit::ConfirmReset => {
                self.campaign.ui.confirm_reset = false;
                self.campaign_reset_controls();
                let key = self
                    .selected_campaign_and_mission()
                    .and_then(|(_, camp, _)| progress_key_of(camp));
                if let Some(pkey) = key
                    && self.settings.campaign_progress.reset_campaign(&pkey)
                {
                    match self.save_campaign_settings() {
                        Ok(()) => {
                            self.campaign.status = Some(("Campaign progress reset.".into(), false));
                        }
                        Err(why) => {
                            self.campaign.status = Some((
                                format!(
                                    "Progress reset for this session, but could not save: {why}"
                                ),
                                true,
                            ));
                        }
                    }
                }
            }
            CampaignHit::PlayCue => {
                let cue = self
                    .selected_campaign_and_mission()
                    .and_then(|(_, camp, m)| {
                        let id = m.cue.as_deref()?;
                        let c = camp.cue_by_id(id)?;
                        Some((c.bytes.clone(), c.bus))
                    });
                if let Some((bytes, bus)) = cue
                    && !self.play_campaign_cue(bytes, bus)
                {
                    self.campaign.status =
                        Some(("Audio output is unavailable on this device.".into(), false));
                }
            }
            CampaignHit::StopCue => {
                self.stop_campaign_cue();
            }
            CampaignHit::ScrollIntel(dir) => {
                let step = (self.campaign.metrics.intel.viewport.h / 2).max(32);
                self.campaign.ui.intel_scroll = self
                    .campaign
                    .metrics
                    .intel
                    .clamp(self.campaign.ui.intel_scroll.saturating_add(dir * step));
            }
            CampaignHit::StartSolo => {
                let target = self
                    .selected_campaign_and_mission()
                    .map(|(_, camp, m)| (camp.owner_id().to_owned(), m.id.clone()));
                if let Some((owner_id, mission_id)) = target {
                    self.start_solo_mission(&owner_id, &mission_id);
                }
            }
            CampaignHit::HostCoop => {
                let target = self
                    .selected_campaign_and_mission()
                    .map(|(_, camp, m)| (camp.owner_id().to_owned(), m.id.clone()));
                if let Some((owner_id, mission_id)) = target {
                    self.start_coop_mission_host(&owner_id, &mission_id);
                }
            }
            CampaignHit::GuestReady => {
                if let Some(net) = self.net.as_mut()
                    && let Some(v) = net.room.as_ref()
                    && v.you != v.host
                {
                    let ready = !v
                        .members
                        .iter()
                        .find(|m| m.id == v.you)
                        .is_some_and(|m| m.ready);
                    let map_hash = v.map.hash.clone();
                    let seat_revision = v.seat_revision;
                    net.send(&ToRelay::Ready {
                        seat_revision,
                        ready,
                        map_hash,
                    });
                }
            }
            CampaignHit::GuestBack => {
                self.stop_campaign_cue();
                self.clear_briefing_image();
                self.campaign.guest_briefing = false;
                self.net_leave();
                self.net_status = ("You left the room.".into(), false);
                self.shell.screen = Screen::Multiplayer;
            }
        }
    }

    /// Persist settings after a local campaign progress or locale edit without
    /// treating storage failure as fatal to in-session state (`LOCAL.md`).
    fn save_campaign_settings(&mut self) -> Result<(), String> {
        self.apply_settings();
        if let Some(store) = self.store.as_ref() {
            store.write(&self.settings.to_text())?;
        }
        Ok(())
    }

    /// Launch a solo campaign mission using an immutable [`MissionStartPlan`]
    /// bound to a fresh launch ticket and lifetime.
    pub(super) fn start_solo_mission(&mut self, owner_id: &str, mission_id: &str) {
        if self.busy {
            return;
        }
        let Some(install) = self.install.as_ref() else {
            self.campaign.status = Some(("Load a game folder first.".into(), true));
            return;
        };
        let shared = match self
            .campaign
            .retry_override
            .as_ref()
            .map(|ov| Ok(ov.package.clone()))
            .unwrap_or_else(|| {
                self.active_mod()
                    .ok_or_else(|| "No active campaign mod.".to_owned())?
                    .compose_shared()?
                    .ok_or_else(|| "Campaign requires shared mod inputs.".to_owned())
            }) {
            Ok(p) => p,
            Err(why) => {
                self.campaign.status = Some((why, true));
                return;
            }
        };
        // Enforce local unlock prerequisites for solo launches.
        let Some(ac) = shared.campaign_by_owner(owner_id) else {
            self.campaign.status = Some((format!("Campaign '{owner_id}' is not active."), true));
            return;
        };
        let pkey = progress_key_of(ac.campaign);
        let completed: BTreeSet<String> = pkey
            .as_ref()
            .map(|k| {
                self.settings
                    .campaign_progress
                    .completed(k)
                    .iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if !ac.campaign.is_mission_unlocked(mission_id, &completed) {
            self.campaign.status = Some((
                "Complete prerequisite missions before starting this mission.".into(),
                true,
            ));
            return;
        }
        let locale = pkey
            .as_ref()
            .and_then(|k| self.settings.campaign_progress.locale(k))
            .map(str::to_owned);
        let mod_options = self
            .campaign
            .retry_override
            .as_ref()
            .filter(|ov| ov.owner_id == owner_id && ov.mission_id == mission_id)
            .map(|ov| ov.mod_options.clone())
            .unwrap_or_else(|| self.settings.mod_options.resolve(&shared));
        let plan = match build_mission_start_plan(
            shared.clone(),
            owner_id,
            mission_id,
            mod_options.clone(),
            locale.as_deref(),
            false,
            false,
        ) {
            Ok(p) => p,
            Err(why) => {
                self.campaign.status = Some((why, true));
                return;
            }
        };
        let (setup, map_choice) =
            match build_mission_setup(&shared, owner_id, mission_id, &install.setup, mod_options) {
                Ok(pair) => pair,
                Err(why) => {
                    self.campaign.status = Some((why, true));
                    return;
                }
            };
        let entries = [MapEntry {
            label: map_choice.label.clone(),
            starts: map_choice.starts,
        }];
        let lobby = match setup.mission_lobby(&install.setup, &entries) {
            Ok(l) => l,
            Err(why) => {
                self.campaign.status = Some((why, true));
                return;
            }
        };
        let Some((_idx, local_map)) = shared.mission_map(owner_id, &plan.map_name) else {
            self.campaign.status =
                Some(("Mission map is missing from its campaign ZIP.".into(), true));
            return;
        };
        let file = crate::game::session::MapSource::Generated(local_map.bytes.clone());
        let selected_biome = local_map.biome.clone();
        let presentation = self.build_presentation_content(
            Some(&shared),
            selected_biome,
            Some(plan.map_label.clone()),
            false,
        );
        let offered = install.setup.countries.clone();
        let speech = install
            .speech
            .as_ref()
            .map(glasnost_audio::speech::SpeechCatalog::from_ini)
            .unwrap_or_default();
        let cursor = install.cursor_palette.clone();
        let Some(vfs) = self.vfs.clone() else {
            self.campaign.status = Some(("The install is busy.".into(), true));
            return;
        };

        self.stop_campaign_cue();
        self.clear_briefing_image();
        let (ticket, lifetime) = self.campaign.alloc_ticket();
        self.campaign.pending_mission_ticket = Some(ticket);
        self.campaign.pending_mission_net = false;
        self.loading_audio = presentation.audio.clone();
        self.session = None;
        self.files = super::records::Files::default();
        self.rules_error = None;
        self.status = "Loading mission...".into();
        self.shell.screen = Screen::Game;

        let job = MissionStartJob {
            ticket,
            net_start: false,
            plan,
            rule_files: shared.rules.clone(),
            presentation,
            file,
            lobby,
            offered,
            seed: self.next_seed,
            speech,
            local: None,
            cursor,
            palettes: self.palettes.clone(),
            colour_blind: self.settings.colour_blind,
            xbrz_upscale: self.loads_xbrz(),
        };
        self.begin_job(super::Job::Match(
            Some(vfs),
            Box::new(super::records::MatchJob::start_mission(lifetime, job)),
        ));
        self.loading_music();
    }

    /// Prepare a frozen co-op campaign [`Offer::with_mission`] and open the
    /// existing Multiplayer host consent flow (with NO private fallback).
    pub(super) fn start_coop_mission_host(&mut self, owner_id: &str, mission_id: &str) {
        if self.busy {
            return;
        }
        let Some(install) = self.install.as_ref() else {
            self.campaign.status = Some(("Load a game folder first.".into(), true));
            return;
        };
        let is_retry_override = self
            .campaign
            .retry_override
            .as_ref()
            .is_some_and(|ov| ov.owner_id == owner_id && ov.mission_id == mission_id);
        let shared_pkg = match self
            .campaign
            .retry_override
            .as_ref()
            .map(|ov| Ok(ov.package.clone()))
            .unwrap_or_else(|| {
                self.active_mod()
                    .ok_or_else(|| "No active campaign mod.".to_owned())
                    .and_then(|m| {
                        m.compose_shared()?
                            .ok_or_else(|| "Campaign requires shared mod inputs.".to_owned())
                    })
            }) {
            Ok(p) => p,
            Err(why) => {
                self.campaign.status = Some((why, true));
                return;
            }
        };
        let Some(ac) = shared_pkg.campaign_by_owner(owner_id) else {
            self.campaign.status = Some((format!("Campaign '{owner_id}' is not active."), true));
            return;
        };
        let pkey = progress_key_of(ac.campaign);
        let completed: BTreeSet<String> = pkey
            .as_ref()
            .map(|k| {
                self.settings
                    .campaign_progress
                    .completed(k)
                    .iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if !is_retry_override && !ac.campaign.is_mission_unlocked(mission_id, &completed) {
            self.campaign.status = Some((
                "Complete prerequisite missions before hosting this mission.".into(),
                true,
            ));
            return;
        }
        let Some(mission) = ac.campaign.mission(mission_id) else {
            self.campaign.status = Some((format!("Mission '{mission_id}' not found."), true));
            return;
        };
        if mission.mode != CampaignMode::Coop {
            self.campaign.status = Some(("Selected mission is not a co-op mission.".into(), true));
            return;
        }
        let mod_options = if is_retry_override {
            self.campaign
                .retry_override
                .as_ref()
                .unwrap()
                .mod_options
                .clone()
        } else {
            self.settings.mod_options.resolve(&shared_pkg)
        };
        let (setup, map_choice) = match build_mission_setup(
            &shared_pkg,
            owner_id,
            mission_id,
            &install.setup,
            mod_options.clone(),
        ) {
            Ok(pair) => pair,
            Err(why) => {
                self.campaign.status = Some((why, true));
                return;
            }
        };
        let Some((_idx, _local_map, map_meta)) =
            shared_pkg.mission_map_with_meta(owner_id, &mission.map)
        else {
            self.campaign.status =
                Some(("Mission map is missing from its campaign ZIP.".into(), true));
            return;
        };
        let key = MissionKey {
            owner_id: ac.campaign.owner_id().to_owned(),
            owner_version: ac.campaign.owner_version().to_owned(),
            owner_zip_sha256: ac.campaign.owner_zip_sha256(),
            mission_id: mission.id.clone(),
            map_name: mission.map.clone(),
            map_sha256: map_meta.sha256(),
            shared_inputs_digest: shared_pkg.shared_inputs_digest(),
        };
        let mission_offer = MissionOffer {
            key,
            map: map_choice,
            setup,
        };
        if let Err(why) =
            verify_canonical_mission_offer(&shared_pkg, &install.setup, &mission_offer)
        {
            self.campaign.status = Some((why, true));
            return;
        }
        let mods: Vec<ModInfo> = shared_pkg
            .packages
            .iter()
            .filter(|p| p.is_shared_eligible())
            .map(|p| p.info())
            .collect();
        let Some(offer) = Offer::with_mission(mods, mission_offer) else {
            self.campaign.status =
                Some(("Cannot build a valid co-op campaign offer.".into(), true));
            return;
        };
        let mission_id_label = mission.id.clone();
        let shared = match Shared::for_mission(offer, shared_pkg) {
            Ok(s) => s,
            Err(why) => {
                self.campaign.status = Some((why, true));
                return;
            }
        };
        self.stop_campaign_cue();
        self.clear_briefing_image();
        self.campaign.pending_coop_host = Some(CoopMissionHost {
            shared,
            owner_id: owner_id.to_owned(),
            mission_id: mission_id.to_owned(),
            mod_options,
        });
        self.net_status = (
            format!(
                "Host co-op mission '{mission_id_label}': choose Host room to share the campaign ZIPs."
            ),
            false,
        );
        self.shell.screen = Screen::Multiplayer;
        self.reset_net_controls();
    }

    /// Handle completion of a mission start worker job (`Finished::MissionStarted`),
    /// discarding stale completions whose ticket or lifetime expired.
    pub(super) fn campaign_mission_started(&mut self, started: MissionStarted) {
        if self.campaign.pending_mission_ticket != Some(started.ticket) {
            return;
        }
        self.campaign.pending_mission_ticket = None;
        self.campaign.pending_mission_net = false;
        self.net_loading = false;
        self.loading_audio = None;
        self.busy = false;
        let _ = self.finish_room_start();

        if started.net_start && self.net.is_none() {
            return;
        }
        let mut session = *started.session;
        session.selected_map_label = Some(started.plan.map_label.clone());
        session.selected_map_origin = Some(started.plan.map_origin);

        if started.net_start
            && let Err(why) = self.prepare_room_game(&mut session)
        {
            return self.content_error(why);
        }

        let base_ticks = if started.net_start {
            self.resumed_game().map_or(0, |r| r.tick)
        } else {
            0
        };
        let base_orders_len = session.play.game.replay().orders.len();
        self.campaign.active = Some(ActiveMission {
            plan: started.plan,
            launch_ticket: started.ticket,
            credited: false,
            agreement: MissionAgreement::Solo,
            disputed_reason: None,
            interruption: None,
            base_ticks,
            base_orders_len,
            match_digest: None,
            instance: None,
            start_info_digest: None,
            slot: None,
            interruption_gen: 0,
            report_sent: false,
            abort_sent: false,
            early_decision: None,
            result_cue: None,
        });
        self.campaign.pending_coop_host = None;
        self.files.active = self.match_inputs(&session);
        self.enter_game(session, started.voices, started.net_start);
    }

    pub(super) fn campaign_mission_start_failed(
        &mut self,
        ticket: u64,
        net_start: bool,
        why: String,
    ) {
        if self.campaign.pending_mission_ticket != Some(ticket) {
            return;
        }
        self.campaign.pending_mission_ticket = None;
        self.campaign.pending_mission_net = false;
        self.net_loading = false;
        self.loading_audio = None;
        self.busy = false;
        let _ = self.finish_room_start();
        let why = crate::game::mod_package::diagnostic(&why);
        if net_start || self.net.is_some() {
            self.net_leave();
            self.net_error(format!("The mission did not start: {why}"));
            self.shell.screen = Screen::Multiplayer;
        } else {
            self.campaign.status = Some((format!("Could not start mission: {why}"), true));
            self.shell.screen = Screen::Campaigns;
        }
    }

    /// Whether the active live co-op campaign launch is disputed/unconfirmed
    /// (`#631` R2 P2.3).
    pub(super) fn is_mission_disputed(&self) -> bool {
        let Some(active) = self.campaign.active.as_ref() else {
            return false;
        };
        if !active.plan.is_coop {
            return false;
        }
        active.disputed_reason.is_some()
            || matches!(active.agreement, MissionAgreement::Unconfirmed { .. })
            || active.interruption.as_ref().is_some_and(|i| i.veto)
            || self.net.as_ref().is_some_and(|n| {
                n.desynced.is_some()
                    || n.lockstep
                        .as_ref()
                        .and_then(Lockstep::mission_veto)
                        .is_some()
            })
    }

    /// Permanently latch disputed/unconfirmed status on the current co-op
    /// mission launch, cancel any pending save write (`#631` R2 P2.3), and send
    /// `ToRelay::MissionAbort` when connected.
    pub(super) fn latch_mission_disputed(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        let send_abort = if let Some(active) = self.campaign.active.as_mut() {
            if !active.plan.is_coop {
                return;
            }
            if active.disputed_reason.is_none() {
                active.disputed_reason = Some(reason.clone());
            }
            if let Some(inter) = active.interruption.as_mut() {
                inter.veto = true;
            }
            if let Some(inter) = self.campaign.in_memory_interruption.as_mut()
                && Some(inter.instance) == active.instance
            {
                inter.veto = true;
            }
            let should_send = !active.abort_sent;
            if should_send {
                active.abort_sent = true;
            }
            should_send.then_some(reason.clone())
        } else {
            None
        };
        if let Some(ls) = self.net.as_mut().and_then(|n| n.lockstep.as_mut()) {
            ls.latch_mission_veto(reason.clone());
        }
        if let Some(why) = send_abort
            && let Some(net) = self.net.as_mut()
            && let Some(b) = net.begin.as_ref()
            && let (Some(mb), Some(content)) = (b.mission, b.content)
        {
            net.send(&ToRelay::MissionAbort {
                instance: mb.instance,
                content,
                seed: b.seed,
                reason: why,
            });
        }
        self.cancel_pending_disputed_save();
    }

    /// Whether a co-op campaign result is currently pending confirmation on
    /// `Screen::End`.
    pub(super) fn campaign_terminal_pending(&self) -> bool {
        matches!(self.shell.screen, Screen::End(_))
            && self
                .campaign
                .active
                .as_ref()
                .is_some_and(|a| matches!(a.agreement, MissionAgreement::Pending { .. }))
    }

    /// Absolute host-clock deadline (ms) for the local 120 s co-op terminal
    /// agreement timeout while pending on `Screen::End` (`#631` R6 P2.2).
    pub(super) fn campaign_terminal_deadline_ms(&self) -> Option<i64> {
        if !matches!(self.shell.screen, Screen::End(_)) {
            return None;
        }
        match &self.campaign.active.as_ref()?.agreement {
            MissionAgreement::Pending { started_ms, .. } => {
                Some(started_ms.saturating_add(MISSION_DECISION_TIMEOUT_MS as i64))
            }
            _ => None,
        }
    }

    /// Compact snapshot of campaign agreement state for `NetworkView` and
    /// `BackgroundView` (`#631` R6 P2.2).
    pub(super) fn campaign_agreement_snapshot(
        &self,
        now_ms: i64,
    ) -> Option<CampaignAgreementSnapshot> {
        if !matches!(self.shell.screen, Screen::End(_)) {
            return None;
        }
        let active = self.campaign.active.as_ref()?;
        Some(match &active.agreement {
            MissionAgreement::Solo => CampaignAgreementSnapshot::Solo,
            MissionAgreement::Pending { started_ms, .. } => {
                let elapsed = now_ms.saturating_sub(*started_ms).max(0) as u64;
                let left = MISSION_DECISION_TIMEOUT_MS.saturating_sub(elapsed);
                CampaignAgreementSnapshot::Pending {
                    seconds_left: left.div_ceil(1_000) as u32,
                }
            }
            MissionAgreement::Confirmed { unlocked } => CampaignAgreementSnapshot::Confirmed {
                unlocked: *unlocked,
            },
            MissionAgreement::Unconfirmed { reason } => CampaignAgreementSnapshot::Unconfirmed {
                reason: reason.clone(),
            },
        })
    }

    /// Once-per-start local progression credit guard. Only called on verified
    /// live terminal success (solo immediately; co-op only after matching
    /// unanimous `MissionDecision` with zero vetoes/surrenders/faults).
    fn grant_campaign_credit(&mut self) -> bool {
        let Some(active) = self.campaign.active.as_mut() else {
            return false;
        };
        if active.credited {
            return false;
        }
        active.credited = true;
        let Some(pkey) = active.plan.progress_key() else {
            return false;
        };
        let mission_id = active.plan.mission_id.clone();
        let changed = self
            .settings
            .campaign_progress
            .record_completion(pkey, &mission_id);
        if changed && let Err(why) = self.save_campaign_settings() {
            log::warn!("campaign progress could not be saved: {why}");
        }
        changed
    }

    /// Synchronously sample `H`, `checkpoint_count`, `checkpoint_chain`,
    /// `surrender_mask`, `surrender_digest`, and `final_report` `F` after every
    /// individual lockstep step (both live and catch-up) (`#631` R2 P1 / R3 P1).
    pub(super) fn sample_mission_step(&mut self, _now_ms: i64) {
        let (Some(net), Some(s)) = (self.net.as_mut(), self.session.as_ref()) else {
            return;
        };
        let Some(ls) = net.lockstep.as_mut() else {
            return;
        };
        let Some(active) = self.campaign.active.as_mut() else {
            return;
        };
        if !active.plan.is_coop {
            return;
        }

        // Mirror any Session-sourced veto (desync, conflict, remote report) immediately.
        let mut veto_reason = ls.mission_veto().map(str::to_owned).or_else(|| {
            net.desynced
                .map(|t| format!("Desync detected at tick {t}."))
        });

        let ran = ls.ran();
        let (count, chain) = ls.mission_chain().unwrap_or((0, [0; 32]));
        let game = &s.play.game;

        if let Some(inter) = active.interruption.as_mut() {
            if game.outcome().is_none() {
                if let Some(ref f) = inter.final_report
                    && ran >= f.ran
                {
                    veto_reason.get_or_insert_with(|| {
                        "Simulation remained nonterminal at or beyond previously observed terminal tick."
                            .into()
                    });
                }
                if ran > inter.h {
                    inter.h = ran;
                    inter.checkpoint_count = count;
                    inter.checkpoint_chain = chain;
                    inter.surrender_mask = game.mission_surrender_mask().unwrap_or(0);
                    inter.surrender_digest = game.mission_surrender_digest().unwrap_or([0; 32]);
                    inter.state_hash_at_h = None;
                }
            } else {
                // Terminal outcome reached! Do NOT increase `H`.
                if ran <= inter.h {
                    veto_reason.get_or_insert_with(|| {
                        "Terminal outcome occurred at or before previously observed nonterminal tick."
                            .into()
                    });
                }
                let completed_ticks = active
                    .base_ticks
                    .checked_add(ran)
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(i32::MAX);
                let state_hash = hash_from_hex(&game.state_hash()).unwrap_or([0; 32]);
                let result_kind = MissionResultKind::from(
                    game.mission_outcome_summary()
                        .unwrap_or(MissionOutcome::Failure),
                );
                let record = FinalReportRecord {
                    completed_ticks,
                    ran,
                    chain,
                    state_hash,
                    result: encode_result_kind(result_kind),
                };
                if let Some(ref prev) = inter.final_report {
                    if prev != &record {
                        veto_reason.get_or_insert_with(|| {
                            "Terminal outcome disagrees with previously observed final state."
                                .into()
                        });
                    }
                } else {
                    inter.final_report = Some(record);
                    inter.checkpoint_count = count;
                    inter.checkpoint_chain = chain;
                }
                ls.mark_mission_terminal();
            }
            if veto_reason.is_some() {
                inter.veto = true;
            }
            self.campaign.in_memory_interruption = Some(inter.clone());
        }

        if let Some(why) = veto_reason {
            self.latch_mission_disputed(why);
        }
    }

    /// Freeze and persist `MissionInterruption` ONLY on observed connection
    /// loss (`net_lost`) while live lockstep is active, after simulation stops
    /// (zero per-tick disk writes!).
    pub(super) fn freeze_mission_interruption(&mut self) {
        // Mirror `rejoin_index` in `net_lost_inner`: never overwrite retained
        // interruption evidence if this disconnect happened before live lockstep
        // started (e.g., during a rejoin map load after `FromRelay::Rejoined`).
        if !self.net.as_ref().is_some_and(|n| n.lockstep.is_some()) {
            return;
        }
        let Some(active) = self.campaign.active.as_mut() else {
            return;
        };
        if !active.plan.is_coop || self.settings.rejoin.is_none() {
            return;
        }
        let Some(inter) = active.interruption.as_mut() else {
            return;
        };
        if active.disputed_reason.is_some()
            || self.net.as_ref().is_some_and(|n| {
                n.desynced.is_some()
                    || n.lockstep
                        .as_ref()
                        .and_then(Lockstep::mission_veto)
                        .is_some()
            })
        {
            inter.veto = true;
        }
        // Compute state_hash_at_h ONCE on nonterminal interruption.
        if inter.final_report.is_none()
            && inter.state_hash_at_h.is_none()
            && let Some(s) = self.session.as_ref()
            && self
                .net
                .as_ref()
                .and_then(|n| n.lockstep.as_ref())
                .is_some_and(|ls| ls.ran() == inter.h)
            && s.play.game.outcome().is_none()
        {
            inter.state_hash_at_h = hash_from_hex(&s.play.game.state_hash());
        }
        // A nonterminal record without a state hash at H cannot verify exact
        // equality at H and must carry veto so it stays structurally valid.
        if inter.final_report.is_none() && inter.state_hash_at_h.is_none() {
            inter.veto = true;
        }
        let frozen = inter.clone();
        self.campaign.in_memory_interruption = Some(frozen.clone());
        self.settings.rejoin_mission = Some(Box::new(frozen));
        self.settings_changed();
    }

    /// Build [`MissionRejoin`] metadata for `ToRelay::Rejoin` from warm
    /// in-memory interruption evidence or cold persisted `settings.rejoin_mission`.
    pub(super) fn mission_rejoin_metadata(&self, code: &str, slot: u8) -> MissionRejoin {
        let rec = self
            .campaign
            .in_memory_interruption
            .as_ref()
            .filter(|r| r.room_code == code && r.slot == slot)
            .or_else(|| {
                self.settings
                    .rejoin_mission
                    .as_deref()
                    .filter(|r| r.room_code == code && r.slot == slot)
            });
        MissionRejoin {
            prior_gen: rec.map(|r| r.interruption_gen),
            veto: rec.is_some_and(|r| r.veto),
        }
    }

    /// Update retained interruption evidence when `FromRelay::Rejoined(b)` is
    /// accepted (before map load completes), rotating `interruption_gen` and
    /// latching veto on `prior_abort`, missing record, or instance mismatch.
    pub(super) fn note_mission_rejoined(&mut self, b: &Begin, code: &str) {
        let Some(mb) = b.mission else {
            return;
        };
        let existing = self
            .campaign
            .in_memory_interruption
            .clone()
            .filter(|r| r.room_code == code && r.slot == b.you)
            .or_else(|| {
                self.settings
                    .rejoin_mission
                    .as_deref()
                    .cloned()
                    .filter(|r| r.room_code == code && r.slot == b.you)
            });
        match existing {
            Some(mut rec) => {
                if rec.instance != mb.instance {
                    rec.veto = true;
                }
                if mb.prior_abort {
                    rec.veto = true;
                }
                rec.interruption_gen = mb.interruption_gen;
                self.campaign.in_memory_interruption = Some(rec.clone());
                if self.settings.rejoin.is_some() {
                    self.settings.rejoin_mission = Some(Box::new(rec));
                    self.settings_changed();
                }
            }
            None => {
                // Cold reconnect without independent interruption evidence:
                // allow play for diagnostics only, never credit or save.
                let placeholder = MissionInterruption {
                    room_code: code.to_owned(),
                    instance: mb.instance,
                    start_info_digest: [0; 32],
                    slot: b.you,
                    interruption_gen: mb.interruption_gen,
                    h: 0,
                    checkpoint_count: 0,
                    checkpoint_chain: [0; 32],
                    surrender_mask: 0,
                    surrender_digest: [0; 32],
                    state_hash_at_h: None,
                    final_report: None,
                    veto: true,
                };
                self.campaign.in_memory_interruption = Some(placeholder.clone());
                if self.settings.rejoin.is_some() {
                    self.settings.rejoin_mission = Some(Box::new(placeholder));
                    self.settings_changed();
                }
            }
        }
        if let Some(active) = self.campaign.active.as_mut() {
            active.interruption_gen = mb.interruption_gen;
            active.interruption = None;
        }
    }

    /// Reconcile a validated mission [`Transfer`] and loaded [`Game`] against
    /// our independently retained [`MissionInterruption`] BEFORE installing it
    /// (`#631` R2 P1 / R3 P1 / R4 P2).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reconcile_mission_transfer(
        &self,
        t: &Transfer,
        game: &Game,
        info: &StartInfo,
        base: u32,
        base_orders_len: usize,
        mb: MissionBegin,
        code: &str,
        slot: u8,
    ) -> MissionReconcile {
        let Some(history) = t.mission_history.as_ref() else {
            return MissionReconcile::Adopt {
                veto: Some("Missing mission checkpoint history in transfer.".into()),
            };
        };
        let rec = self
            .campaign
            .in_memory_interruption
            .as_ref()
            .filter(|r| r.room_code == code && r.slot == slot)
            .or_else(|| {
                self.settings
                    .rejoin_mission
                    .as_deref()
                    .filter(|r| r.room_code == code && r.slot == slot)
            });

        let Some(rec) = rec else {
            return MissionReconcile::Adopt {
                veto: Some(
                    "Missing interruption evidence from before disconnect; result cannot be confirmed."
                        .into(),
                ),
            };
        };

        let donor_ran = t.catchup.ran;
        let donor_terminal = game.outcome().is_some();
        let hash_every = info.params.sane().hash_every;

        // 1. Stale nonterminal donor check FIRST (before latching veto):
        //    never install or step from a nonterminal donor behind `H` or `F.ran`.
        if !donor_terminal
            && (donor_ran < rec.h || rec.final_report.as_ref().is_some_and(|f| donor_ran < f.ran))
        {
            return MissionReconcile::Stale(
                "The serving player is behind your last observed tick. Reconnect again once they catch up."
                    .into(),
            );
        }

        // 2. Prior veto or Hub prior_abort is permanent.
        if rec.veto || mb.prior_abort {
            return MissionReconcile::Adopt {
                veto: Some(
                    "Disagreement or missing interruption history latched; result cannot be confirmed."
                        .into(),
                ),
            };
        }

        // 3. Pinned instance and StartInfo digest check.
        if rec.instance != mb.instance || rec.start_info_digest != start_info_digest(info) {
            return MissionReconcile::Adopt {
                veto: Some("Rejoined mission instance disagrees with prior start record.".into()),
            };
        }

        // 4. Terminal / nonterminal boundary consistency against `H` and `F`.
        if donor_terminal && donor_ran <= rec.h {
            return MissionReconcile::Adopt {
                veto: Some(
                    "Donor reached terminal outcome at or before our nonterminal boundary.".into(),
                ),
            };
        }
        if let Some(ref f) = rec.final_report {
            if !donor_terminal && donor_ran >= f.ran {
                return MissionReconcile::Adopt {
                    veto: Some(
                        "Donor is still nonterminal at or past our observed terminal tick.".into(),
                    ),
                };
            }
            if donor_terminal {
                let completed_ticks = base
                    .checked_add(donor_ran)
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(i32::MAX);
                let result_kind = MissionResultKind::from(
                    game.mission_outcome_summary()
                        .unwrap_or(MissionOutcome::Failure),
                );
                let donor_f = FinalReportRecord {
                    completed_ticks,
                    ran: donor_ran,
                    chain: history.chain,
                    state_hash: t.hash,
                    result: encode_result_kind(result_kind),
                };
                if donor_f != *f {
                    return MissionReconcile::Adopt {
                        veto: Some(
                            "Donor terminal state disagrees with our previously observed result."
                                .into(),
                        ),
                    };
                }
            }
        }

        // 5. Periodic checkpoint chain overlap check (`rec.checkpoint_count` vs `history.count`).
        let c = rec.checkpoint_count;
        if c > history.count {
            return MissionReconcile::Adopt {
                veto: Some(
                    "Donor checkpoint count is behind our observed periodic checkpoint.".into(),
                ),
            };
        }
        if c == 0 {
            if rec.checkpoint_chain != mission_chain_seed(history.match_digest) {
                return MissionReconcile::Adopt {
                    veto: Some("Mission checkpoint chain seed disagrees with prior record.".into()),
                };
            }
        } else {
            match history.digest_at(c, hash_every) {
                None => {
                    return MissionReconcile::Adopt {
                        veto: Some(
                            "Checkpoint overlap falls outside the retained 4096-checkpoint window."
                                .into(),
                        ),
                    };
                }
                Some(digest) if digest != rec.checkpoint_chain => {
                    return MissionReconcile::Adopt {
                        veto: Some(
                            "Periodic checkpoint chain disagrees with prior observed history."
                                .into(),
                        ),
                    };
                }
                Some(_) => {}
            }
        }

        // 6. Exact nonterminal boundary state hash when `donor_ran == H`.
        if !donor_terminal && donor_ran == rec.h {
            match rec.state_hash_at_h {
                Some(expected_hash) if t.hash == expected_hash => {}
                Some(_) => {
                    return MissionReconcile::Adopt {
                        veto: Some(
                            "State hash at tick H disagrees with prior observed state.".into(),
                        ),
                    };
                }
                None => {
                    return MissionReconcile::Adopt {
                        veto: Some(
                            "Missing nonterminal state hash at tick H; state cannot be confirmed."
                                .into(),
                        ),
                    };
                }
            }
        }

        // 7. Ordered human-surrender history through `H` (R4 P2).
        if let (Some(key), Some(meta)) = (game.mission_key(), game.mission_meta()) {
            let exclusive_tick = i32::try_from(base.saturating_add(rec.h)).unwrap_or(i32::MAX);
            let rebuilt = MissionSurrenderTracker::prefix_through(
                key,
                meta.human_count,
                &game.replay().orders,
                exclusive_tick,
                base_orders_len,
            );
            if rebuilt.mask() != rec.surrender_mask || rebuilt.digest() != rec.surrender_digest {
                return MissionReconcile::Adopt {
                    veto: Some(
                        "Human surrender history through tick H disagrees with prior record."
                            .into(),
                    ),
                };
            }
        }

        MissionReconcile::Adopt { veto: None }
    }

    /// Update `ActiveMission` and interruption evidence immediately upon
    /// adopting a verified mission snapshot in `net_resume`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn adopt_mission_snapshot_evidence(
        &mut self,
        is_terminal: bool,
        surrender_mask: u8,
        surrender_digest: [u8; 32],
        state_hash: [u8; 32],
        outcome_summary: Option<MissionOutcome>,
        ran: u32,
        count: u32,
        chain: [u8; 32],
        base: u32,
        mb: MissionBegin,
        info: &StartInfo,
        match_digest: [u8; 32],
        code: &str,
        slot: u8,
        veto: Option<String>,
    ) {
        let sdigest = start_info_digest(info);
        let prev = self
            .campaign
            .in_memory_interruption
            .clone()
            .filter(|r| r.room_code == code && r.slot == slot);
        let mut inter = prev.unwrap_or(MissionInterruption {
            room_code: code.to_owned(),
            instance: mb.instance,
            start_info_digest: sdigest,
            slot,
            interruption_gen: mb.interruption_gen,
            h: 0,
            checkpoint_count: 0,
            checkpoint_chain: mission_chain_seed(match_digest),
            surrender_mask: 0,
            surrender_digest: [0; 32],
            state_hash_at_h: None,
            final_report: None,
            veto: veto.is_some(),
        });
        inter.interruption_gen = mb.interruption_gen;
        if veto.is_some() {
            inter.veto = true;
        }
        if !is_terminal {
            if ran >= inter.h {
                inter.h = ran;
                inter.checkpoint_count = count;
                inter.checkpoint_chain = chain;
                inter.surrender_mask = surrender_mask;
                inter.surrender_digest = surrender_digest;
                inter.state_hash_at_h = Some(state_hash);
            }
        } else {
            let completed_ticks = base
                .checked_add(ran)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(i32::MAX);
            let result_kind =
                MissionResultKind::from(outcome_summary.unwrap_or(MissionOutcome::Failure));
            inter.final_report = Some(FinalReportRecord {
                completed_ticks,
                ran,
                chain,
                state_hash,
                result: encode_result_kind(result_kind),
            });
            inter.checkpoint_count = count;
            inter.checkpoint_chain = chain;
        }
        if let Some(active) = self.campaign.active.as_mut() {
            active.instance = Some(mb.instance);
            active.match_digest = Some(match_digest);
            active.start_info_digest = Some(sdigest);
            active.slot = Some(slot);
            active.interruption_gen = mb.interruption_gen;
            active.interruption = Some(inter.clone());
            active.report_sent = false;
            active.abort_sent = false;
        }
        self.campaign.in_memory_interruption = Some(inter);
        if let Some(why) = veto {
            self.latch_mission_disputed(why);
        }
    }

    /// Populate `end.campaign` and trigger solo credit or co-op terminal
    /// agreement upon reaching final live outcome (`#631` R5).
    pub(super) fn finish_campaign_game(&mut self, end: &mut End, now_ms: i64, networked: bool) {
        let Some(s) = self.session.as_ref() else {
            return;
        };
        let Some(active) = self.campaign.active.as_ref() else {
            return;
        };
        let succeeded = s.play.game.mission_succeeded().unwrap_or(false);
        let outcome_summary = s
            .play
            .game
            .mission_outcome_summary()
            .unwrap_or(MissionOutcome::Failure);
        let is_coop = active.plan.is_coop;

        // Extract final objectives in declared display order.
        let model = glasnost_ui::mod_hud::build_model_with_mission(
            s.play.world(),
            None,
            true,
            None,
            false,
            s.mission_hud_lookup(),
        );
        let objectives: Vec<ObjectiveRow> = model
            .rows
            .into_iter()
            .filter_map(|row| match row {
                TrackerRow::Objective(obj) => Some(obj),
                _ => None,
            })
            .collect();

        // Resolve localized title, narrative result text, and optional result cue.
        let (mission_title, result_text, result_cue) = active
            .plan
            .package
            .campaign_by_owner(&active.plan.owner_id)
            .and_then(|ac| {
                let camp = ac.campaign;
                let mission = camp.mission(&active.plan.mission_id)?;
                let pkey = progress_key_of(camp);
                let loc = camp.resolve_locale(
                    pkey.as_ref()
                        .and_then(|k| self.settings.campaign_progress.locale(k)),
                );
                let title = camp
                    .localize(Some(loc), &mission.title)
                    .unwrap_or(&mission.id)
                    .to_owned();
                let text_key = if succeeded {
                    mission.win_text.as_deref()
                } else {
                    mission.loss_text.as_deref()
                };
                let text = text_key.and_then(|k| camp.localize(Some(loc), k).map(str::to_owned));
                let cue_id = if succeeded {
                    mission.win_cue.as_deref()
                } else {
                    mission.loss_cue.as_deref()
                };
                let cue = cue_id
                    .and_then(|id| camp.cue_by_id(id))
                    .map(|c| (c.bytes.clone(), c.bus));
                Some((title, text, cue))
            })
            .unwrap_or_else(|| (active.plan.mission_id.clone(), None, None));

        if let Some(a) = self.campaign.active.as_mut() {
            a.result_cue = result_cue.clone();
        }
        if let Some((bytes, bus)) = result_cue {
            let _ = self.play_campaign_cue(bytes, bus);
        }

        if !networked || !is_coop {
            if succeeded {
                let _ = self.grant_campaign_credit();
            }
            if let Some(a) = self.campaign.active.as_mut() {
                a.agreement = MissionAgreement::Solo;
            }
        } else {
            // Co-op terminal agreement (R5): mark lockstep terminal, flush
            // any no-marker replies, then send MissionResult (or MissionAbort).
            if let Some(net) = self.net.as_mut()
                && let Some(ls) = net.lockstep.as_mut()
            {
                ls.mark_mission_terminal();
                for reply in ls.take_mission_no_markers() {
                    net.send(&ToRelay::MissionNoMarker {
                        instance: reply.instance,
                        slot: reply.slot,
                        serve: reply.serve,
                        kind: reply.kind,
                        frame: reply.frame,
                    });
                }
            }
            // Process any queued errors/desync before deciding whether to vote.
            self.sample_mission_step(now_ms);
            let veto_reason = self
                .campaign
                .active
                .as_ref()
                .and_then(|a| a.disputed_reason.clone())
                .or_else(|| {
                    self.net
                        .as_ref()
                        .and_then(|n| n.lockstep.as_ref())
                        .and_then(Lockstep::mission_veto)
                        .map(str::to_owned)
                })
                .or_else(|| {
                    self.net
                        .as_ref()
                        .and_then(|n| n.desynced)
                        .map(|t| format!("Desync detected at tick {t}."))
                });
            let early_fail = self
                .campaign
                .active
                .as_ref()
                .and_then(|a| a.early_decision.as_ref())
                .filter(|d| d.agreed.is_none())
                .map(|d| {
                    d.reason
                        .clone()
                        .unwrap_or_else(|| "Co-op result agreement failed.".into())
                });

            let report = self.build_local_mission_report(outcome_summary);
            if let Some(why) = veto_reason.or(early_fail) {
                self.latch_mission_disputed(why.clone());
                // Even after failure/abort, send terminal report for Hub marker
                // cleanup only (never restores credit!).
                if let Some(report) = report
                    && let Some(net) = self.net.as_mut()
                {
                    net.send(&ToRelay::MissionResult(report));
                }
                if let Some(a) = self.campaign.active.as_mut() {
                    a.agreement = MissionAgreement::Unconfirmed { reason: why };
                    a.report_sent = true;
                }
            } else if let Some(report) = report {
                if let Some(net) = self.net.as_mut() {
                    net.send(&ToRelay::MissionResult(report));
                }
                if let Some(a) = self.campaign.active.as_mut() {
                    a.agreement = MissionAgreement::Pending {
                        started_ms: now_ms,
                        report,
                    };
                    a.report_sent = true;
                }
            } else if let Some(a) = self.campaign.active.as_mut() {
                a.agreement = MissionAgreement::Unconfirmed {
                    reason: "Could not compute terminal mission report.".into(),
                };
            }
        }

        end.campaign = Some(Box::new(self.build_campaign_end(
            mission_title,
            succeeded,
            result_text,
            objectives,
            now_ms,
        )));
    }

    fn build_local_mission_report(&self, outcome_summary: MissionOutcome) -> Option<MissionReport> {
        let s = self.session.as_ref()?;
        let net = self.net.as_ref()?;
        let b = net.begin.as_ref()?;
        let mb = b.mission?;
        let content = b.content?;
        let ls = net.lockstep.as_ref()?;
        let active = self.campaign.active.as_ref()?;
        let match_digest = active.match_digest?;
        let ran = ls.ran();
        let completed_ticks = i32::try_from(active.base_ticks.checked_add(ran)?).ok()?;
        let (_count, chain) = ls.mission_chain()?;
        let state_hash = hash_from_hex(&s.play.game.state_hash())?;
        Some(MissionReport {
            instance: mb.instance,
            content,
            seed: b.seed,
            match_digest,
            completed_ticks,
            ran,
            chain,
            state_hash,
            result: MissionResultKind::from(outcome_summary),
        })
    }

    fn next_eligible_mission(&self) -> Option<(String, String)> {
        let active = self.campaign.active.as_ref()?;
        let ac = active
            .plan
            .package
            .campaign_by_owner(&active.plan.owner_id)?;
        let camp = ac.campaign;
        let idx = camp
            .missions
            .iter()
            .position(|m| m.id == active.plan.mission_id)?;
        let pkey = progress_key_of(camp);
        let completed: BTreeSet<String> = pkey
            .as_ref()
            .map(|k| {
                self.settings
                    .campaign_progress
                    .completed(k)
                    .iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let loc = camp.resolve_locale(
            pkey.as_ref()
                .and_then(|k| self.settings.campaign_progress.locale(k)),
        );
        // Find the first later mission whose local prerequisites are satisfied
        // (or would be satisfied once the current mission is credited).
        let mut with_current = completed.clone();
        with_current.insert(active.plan.mission_id.clone());
        let check_set = match active.agreement {
            MissionAgreement::Solo | MissionAgreement::Confirmed { .. } => &completed,
            MissionAgreement::Pending { .. } => &with_current,
            MissionAgreement::Unconfirmed { .. } => &completed,
        };
        camp.missions.iter().skip(idx + 1).find_map(|m| {
            camp.is_mission_unlocked(&m.id, check_set).then(|| {
                let label = camp
                    .localize(Some(loc), &m.title)
                    .unwrap_or(&m.id)
                    .to_owned();
                (m.id.clone(), format!("Next: {label}"))
            })
        })
    }

    fn build_campaign_end(
        &self,
        mission_title: String,
        succeeded: bool,
        result_text: Option<String>,
        objectives: Vec<ObjectiveRow>,
        now_ms: i64,
    ) -> CampaignEnd {
        let active = self.campaign.active.as_ref();
        let is_coop = active.is_some_and(|a| a.plan.is_coop);
        let agreement = match active.map(|a| &a.agreement) {
            None | Some(MissionAgreement::Solo) => CampaignAgreementView::Solo,
            Some(MissionAgreement::Pending { started_ms, .. }) => {
                let elapsed = now_ms.saturating_sub(*started_ms).max(0) as u64;
                let left = MISSION_DECISION_TIMEOUT_MS.saturating_sub(elapsed);
                CampaignAgreementView::Pending {
                    seconds_left: left.div_ceil(1_000) as u32,
                    forfeit_warning: "Leaving before confirmation forfeits local progress credit."
                        .into(),
                }
            }
            Some(MissionAgreement::Confirmed { unlocked }) => CampaignAgreementView::Confirmed {
                unlocked: *unlocked,
            },
            Some(MissionAgreement::Unconfirmed { reason }) => CampaignAgreementView::Unconfirmed {
                reason: reason.clone(),
            },
        };
        let next = if succeeded {
            self.next_eligible_mission()
        } else {
            None
        };
        let cue_playing = active.and_then(|a| {
            a.result_cue
                .as_ref()
                .map(|_| self.audio.as_ref().is_some_and(|au| au.has_cue()))
        });
        CampaignEnd {
            mission_title,
            succeeded,
            result_text,
            objectives,
            agreement,
            can_retry: true,
            can_next: next.is_some(),
            next_label: next.map(|(_, lbl)| lbl),
            is_coop,
            cue_playing,
        }
    }

    /// Refresh the live `CampaignEnd` view on `Screen::End` after agreement
    /// state, countdown, or cue playback changes.
    fn refresh_campaign_end_view(&mut self, now_ms: i64) {
        let Some(existing) = (match &self.shell.screen {
            Screen::End(e) => e.campaign.as_deref().cloned(),
            _ => None,
        }) else {
            return;
        };
        let updated = self.build_campaign_end(
            existing.mission_title,
            existing.succeeded,
            existing.result_text,
            existing.objectives,
            now_ms,
        );
        if let Screen::End(ref mut end) = self.shell.screen {
            end.campaign = Some(Box::new(updated));
        }
    }

    /// Process an incoming [`FromRelay::MissionDecision`] (`#631` R5).
    pub(super) fn handle_mission_decision(&mut self, dec: MissionDecision, now_ms: i64) {
        let matches_launch = self
            .net
            .as_ref()
            .and_then(|n| n.begin.as_ref())
            .is_some_and(|b| {
                b.mission.is_some_and(|mb| mb.instance == dec.instance)
                    && b.content == Some(dec.content)
                    && b.seed == dec.seed
            });
        if !matches_launch {
            return;
        }
        let Some(active) = self.campaign.active.as_ref() else {
            return;
        };
        if !active.plan.is_coop {
            return;
        }

        // Never cache an early success before local terminal outcome!
        if !matches!(self.shell.screen, Screen::End(_)) {
            if dec.agreed.is_none() {
                let why = dec
                    .reason
                    .clone()
                    .unwrap_or_else(|| "Co-op result agreement failed.".into());
                if let Some(a) = self.campaign.active.as_mut() {
                    a.early_decision = Some(dec);
                }
                self.latch_mission_disputed(why);
            }
            return;
        }

        let pending_report = match &active.agreement {
            MissionAgreement::Pending { report, .. } => *report,
            _ => return,
        };

        // Re-check local errors/desync/veto before granting credit.
        if self.is_mission_disputed() {
            let reason = self
                .campaign
                .active
                .as_ref()
                .and_then(|a| a.disputed_reason.clone())
                .unwrap_or_else(|| "Local disagreement prevented result confirmation.".into());
            if let Some(a) = self.campaign.active.as_mut() {
                a.agreement = MissionAgreement::Unconfirmed { reason };
            }
            self.keep_rejoin(None);
            self.refresh_campaign_end_view(now_ms);
            return;
        }

        if dec.matches_report(&pending_report) {
            let unlocked = if pending_report.result == MissionResultKind::Success {
                self.grant_campaign_credit()
            } else {
                false
            };
            if let Some(a) = self.campaign.active.as_mut() {
                a.agreement = MissionAgreement::Confirmed { unlocked };
            }
            self.keep_rejoin(None);
        } else {
            let reason = dec
                .reason
                .unwrap_or_else(|| "Players did not confirm a matching mission result.".into());
            self.latch_mission_disputed(reason.clone());
            if let Some(a) = self.campaign.active.as_mut() {
                a.agreement = MissionAgreement::Unconfirmed { reason };
            }
            self.keep_rejoin(None);
        }
        self.refresh_campaign_end_view(now_ms);
    }

    /// Immediately transition a pending co-op terminal agreement on
    /// `Screen::End` to `Unconfirmed` (used on browser-hosted `LinkState::Closed`
    /// or `FromRelay::Closing` when `!lost`, `#631` R8 P2.1).
    pub(super) fn fail_pending_campaign_end(&mut self, reason: String) {
        if !self.campaign_terminal_pending() {
            return;
        }
        if let Some(a) = self.campaign.active.as_mut() {
            a.agreement = MissionAgreement::Unconfirmed { reason };
        }
        self.keep_rejoin(None);
        self.refresh_campaign_end_view(self.clock);
    }

    /// Advance countdown & enforce the 120 s local decision timeout while on
    /// `Screen::End` (called from BOTH `update` and `background_pump`, `#631` R6 P2.2).
    pub(super) fn tick_campaign_end(&mut self, now_ms: i64) {
        if !matches!(self.shell.screen, Screen::End(_)) {
            return;
        }
        let timed_out = self
            .campaign_terminal_deadline_ms()
            .is_some_and(|deadline| now_ms >= deadline);
        if timed_out {
            if let Some(a) = self.campaign.active.as_mut() {
                a.agreement = MissionAgreement::Unconfirmed {
                    reason: "Timed out waiting for all players to confirm the result.".into(),
                };
            }
            self.keep_rejoin(None);
        }
        self.refresh_campaign_end_view(now_ms);
    }

    /// Handle `EndHit::ToggleCue` on `Screen::End`.
    pub(super) fn campaign_toggle_result_cue(&mut self) {
        if self.audio.as_ref().is_some_and(|a| a.has_cue()) {
            self.stop_campaign_cue();
        } else if let Some((bytes, bus)) = self
            .campaign
            .active
            .as_ref()
            .and_then(|a| a.result_cue.clone())
        {
            let _ = self.play_campaign_cue(bytes, bus);
        }
        self.refresh_campaign_end_view(self.clock);
    }

    /// Handle `EndHit::Retry` from `Screen::End`: fresh briefing with the same
    /// pinned options and fresh seed; for co-op guests, retains the accepted
    /// package set in memory without installing guest ZIPs into `self.library`.
    pub(super) fn campaign_end_retry(&mut self) {
        let Some(plan) = self.campaign.active.as_ref().map(|a| a.plan.clone()) else {
            return self.end_press();
        };
        let is_guest = plan.is_guest;
        let package = plan.package.clone();
        let owner_id = plan.owner_id.clone();
        let mission_id = plan.mission_id.clone();
        let mod_options = plan.mod_options.clone();

        self.stop_campaign_cue();
        self.close_session();
        self.keep_rejoin(None);
        self.net_leave();
        self.clear_active_mission();
        self.main_menu_music();

        // Keep accepted set in memory for guest retry or when local active set differs.
        let active_matches = self
            .active_mod()
            .and_then(|m| m.campaign_by_owner(&owner_id))
            .is_some_and(|ac| ac.package.zip_sha256() == plan.owner_zip_sha256);
        if is_guest || !active_matches {
            self.campaign.retry_override = Some(RetryOverride {
                package,
                owner_id: owner_id.clone(),
                mission_id: mission_id.clone(),
                mod_options,
            });
        } else {
            self.campaign.retry_override = None;
        }
        self.select_campaign_mission_in_ui(&owner_id, &mission_id);
        self.campaign.guest_briefing = false;
        self.campaign.status = None;
        self.campaign.ui.confirm_reset = false;
        self.campaign.ui.intel_scroll = 0;
        self.campaign_reset_controls();
        self.shell.screen = Screen::Campaigns;
    }

    /// Handle `EndHit::NextMission` from `Screen::End` (only active once
    /// confirmed for co-op, and when local prerequisites are satisfied).
    pub(super) fn campaign_end_next(&mut self) {
        let enabled = match &self.shell.screen {
            Screen::End(e) => e.campaign.as_deref().is_some_and(CampaignEnd::next_enabled),
            _ => false,
        };
        if !enabled {
            return;
        }
        let Some((next_id, _)) = self.next_eligible_mission() else {
            return self.end_press();
        };
        let Some(plan) = self.campaign.active.as_ref().map(|a| a.plan.clone()) else {
            return self.end_press();
        };
        let owner_id = plan.owner_id.clone();
        let package = plan.package.clone();
        let mod_options = plan.mod_options.clone();
        let owner_sha = plan.owner_zip_sha256;

        self.stop_campaign_cue();
        self.close_session();
        self.keep_rejoin(None);
        self.net_leave();
        self.clear_active_mission();
        self.main_menu_music();

        let active_matches = self
            .active_mod()
            .and_then(|m| m.campaign_by_owner(&owner_id))
            .is_some_and(|ac| ac.package.zip_sha256() == owner_sha);
        if !active_matches {
            self.campaign.retry_override = Some(RetryOverride {
                package,
                owner_id: owner_id.clone(),
                mission_id: next_id.clone(),
                mod_options,
            });
        } else {
            self.campaign.retry_override = None;
        }
        self.select_campaign_mission_in_ui(&owner_id, &next_id);
        self.campaign.guest_briefing = false;
        self.campaign.status = None;
        self.campaign.ui.confirm_reset = false;
        self.campaign.ui.intel_scroll = 0;
        self.campaign_reset_controls();
        self.shell.screen = Screen::Campaigns;
    }

    fn select_campaign_mission_in_ui(&mut self, owner_id: &str, mission_id: &str) {
        let found = self
            .campaign
            .retry_override
            .as_ref()
            .map(|r| r.package.as_ref())
            .or_else(|| self.active_mod())
            .and_then(|set| {
                let camps = set.campaigns();
                let ci = camps
                    .iter()
                    .position(|c| c.campaign.owner_id() == owner_id)?;
                let mi = camps[ci]
                    .campaign
                    .missions
                    .iter()
                    .position(|m| m.id == mission_id);
                Some((ci, mi))
            });
        if let Some((ci, mi)) = found {
            self.campaign.ui.selected_campaign = ci;
            if let Some(mi) = mi {
                self.campaign.ui.selected_mission = mi;
            }
        }
    }

    /// Clear active campaign mission state (e.g. on explicit exit from game or
    /// end screen).
    pub(super) fn clear_active_mission(&mut self) {
        self.campaign.active = None;
        self.campaign.pending_coop_host = None;
        self.campaign.invalidate_pending_launch();
    }
}
