//! The match file belongs to the client. A journal describes the match
//! independently of the current engine's binary layout. Binary sections
//! are replaceable accelerators or explicitly shared inputs.
//!
//! See docs/match-files.md for the reader contract and compatibility policy.

mod file;
mod inputs;
mod playback;
mod room;
pub(super) use room::SavedRoom;

#[cfg(test)]
use file::CAMPAIGN_FEATURE;
pub(super) use file::MAX_FILE;
pub(super) use inputs::{Dependencies, InputError, Inputs, Source};
pub(super) use playback::{Playback, Seek};

use bytes::Bytes;
use glasnost_ai::game::{GAME_FORMAT_VERSION, Game};
use glasnost_net::lobby::{
    MapChoice,
    content::{ModInfo, OptionSource},
};
use glasnost_rules::layers::Layers;
use glasnost_sim::mod_options::ModOptions;
use glasnost_sim::save::{FORMAT_VERSION, Replay};
use glasnost_sim::world::HouseId;
use glasnost_ui::setup::Setup;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::capture::{self, Index};
use super::mod_package::ModSet;

const LAYOUT: (u32, u32) = (FORMAT_VERSION, GAME_FORMAT_VERSION);
const MAX_BOOKMARKS: usize = 128;
const MAX_MAP_LABEL: usize = 256;

/// A local listing can contain a path or a longer title than the match
/// format supports. Only the content hash identifies the recorded map.
pub(super) fn map_label(mut label: String) -> String {
    if label.trim().is_empty() || label.contains(['/', '\\']) || label.chars().any(char::is_control)
    {
        return "Skirmish".into();
    }
    if label.len() > MAX_MAP_LABEL {
        label.truncate(label.floor_char_boundary(MAX_MAP_LABEL - 3));
        label.push_str("...");
    }
    label
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Save,
    Replay,
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Save => "gsave",
            Self::Replay => "greplay",
        }
    }
}

/// A weaker origin survives saving, loading and re-exporting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Origin {
    #[default]
    Exact,
    Recovered,
    Unverified,
    /// Diagnostic read-only replay captured from a disputed or unconfirmed
    /// co-op campaign run (`#631` R2 P2.3 / R6 P1.1). Never loadable, hostable,
    /// or upgraded/downgraded by verification or playback failure.
    Disputed,
}

impl Origin {
    /// Positive loadability check: only `Exact` and `Recovered` may be loaded
    /// or continued into live play (`#631` R6 P1.1).
    pub(in crate::game) fn is_loadable(self) -> bool {
        matches!(self, Self::Exact | Self::Recovered)
    }

    /// Whether this recording carries disputed co-op campaign provenance.
    pub(in crate::game) fn is_disputed(self) -> bool {
        self == Self::Disputed
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct View {
    pub centre: Option<(i32, i32)>,
    pub selection: Vec<u32>,
    pub groups: Vec<(u32, u8, HouseId)>,
    pub clock_units: i64,
    #[serde(flatten, skip_serializing, deserialize_with = "file::extra_metadata")]
    pub(super) skipped_metadata: bool,
}

impl View {
    /// Apply the same bound to active time received from disk and peers.
    pub fn valid_clock(units: i64) -> bool {
        (0..=i64::from(i32::MAX)).contains(&units)
    }

    /// Replays and room transfers never carry private camera or group state.
    pub fn clock_only(clock_units: i64) -> Self {
        Self {
            clock_units,
            ..Self::default()
        }
    }
}

/// Only public information about the match, never a Begin or RoomView.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Roster {
    #[serde(serialize_with = "recorded_setup")]
    pub setup: Setup,
    pub names: Vec<String>,
    #[serde(default)]
    pub shared_scripts: bool,
    /// Private rooms can record a local rules ZIP whose options were inactive.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_source"
    )]
    pub option_source: Option<OptionSource>,
}

// Wire Setup always includes both option fields. Keep the original ordered
// JSON projection for optionless recordings, including their header digest.
fn recorded_setup<S: serde::Serializer>(setup: &Setup, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    if !serializer.is_human_readable()
        || !setup.mod_options.is_empty()
        || setup.option_layout_selected
    {
        return setup.serialize(serializer);
    }
    let Setup {
        map,
        slots,
        credits,
        units,
        flags,
        speed,
        fixes,
        mod_options: _,
        option_layout_selected: _,
    } = setup;
    let mut fields = serializer.serialize_struct("Setup", 7)?;
    fields.serialize_field("map", map)?;
    fields.serialize_field("slots", slots)?;
    fields.serialize_field("credits", credits)?;
    fields.serialize_field("units", units)?;
    fields.serialize_field("flags", flags)?;
    fields.serialize_field("speed", speed)?;
    fields.serialize_field("fixes", fixes)?;
    fields.end()
}

fn present_source<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<OptionSource>, D::Error> {
    OptionSource::deserialize(d).map(Some)
}

/// Check the actual consented packages, including replacements. Only a
/// private network recording can carry inactive option declarations.
pub(in crate::game) fn validate_options(
    package: Option<&ModSet>,
    values: &ModOptions,
    source: Option<OptionSource>,
    network: bool,
) -> Result<(), String> {
    let declared = package.is_some_and(|p| !p.option_constraints().is_empty());
    if network {
        match source {
            Some(OptionSource::LocalRulesOnly) if declared && values.is_empty() => return Ok(()),
            Some(OptionSource::Shared) if declared && !values.is_empty() => {}
            None if !declared && values.is_empty() => return Ok(()),
            _ => {
                return Err(
                    "The multiplayer mod options differ. Supply the original mod ZIPs.".into(),
                );
            }
        }
    }
    if let Some(p) = package {
        p.option_constraints()
            .validate(values)
            .map_err(|why| format!("The recorded mod options do not match these ZIPs. {why}"))
    } else if values.is_empty() {
        Ok(())
    } else {
        Err("Missing mod options. Add the original mod ZIPs before opening this match.".into())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Core {
    pub kind: Kind,
    pub writer: String,
    /// The binary layout belongs to the optional snapshot, not the journal.
    #[serde(default)]
    pub formats: Option<(u32, u32)>,
    /// Re-exporting a legacy replay can add current checkpoints without
    /// changing the original verification evidence or script provenance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint_formats: Option<(u32, u32)>,
    #[serde(default)]
    pub origin: Origin,
    pub map: MapChoice,
    #[serde(default)]
    pub layers: Layers,
    #[serde(default)]
    pub mods: Vec<ModInfo>,
    #[serde(default)]
    pub loose_rules: bool,
    #[serde(default)]
    pub loose_ai: bool,
    #[serde(default)]
    pub roster: Option<Roster>,
    pub speed: u8,
    #[serde(default)]
    pub view: View,
    #[serde(default)]
    pub bookmarks: Vec<i32>,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub receipt_v1: Option<[u8; 32]>,
    #[serde(alias = "recording")]
    pub journal: Replay,
    #[serde(flatten, skip_serializing, deserialize_with = "file::extra_metadata")]
    skipped_metadata: bool,
    /// Decoder-owned marker set strictly by `file::legacy` for raw `.replay`
    /// binary inputs (`#631` R2). Never deserialized from JSON.
    #[serde(skip)]
    pub raw_source: bool,
}

pub(super) fn period_ms(setup: &glasnost_sim::world::GameSetup) -> i64 {
    if setup.skirmish.network {
        glasnost_ui::setup::net_period_ms(setup.game_speed)
    } else {
        glasnost_ui::setup::period_ms(setup.game_speed)
    }
}

impl Core {
    fn requires_options(&self) -> bool {
        !self.journal.mod_options.is_empty()
            || self
                .roster
                .as_ref()
                .is_some_and(|r| r.option_source.is_some())
    }

    /// Whether this match file is bound to a scripted campaign mission (`#631`).
    pub fn requires_campaign(&self) -> bool {
        self.journal.mission.is_some()
    }

    /// The public setup and the replay must agree before reading any ZIPs.
    fn check_roster_options(&self) -> Result<(), String> {
        let Some(r) = &self.roster else { return Ok(()) };
        let shared = r.option_source == Some(OptionSource::Shared);
        if self.journal.mod_options != r.setup.mod_options
            || shared == r.setup.mod_options.is_empty()
            || r.option_source.is_some() && (self.mods.is_empty() || self.loose_rules)
            || r.option_source == Some(OptionSource::LocalRulesOnly) && r.shared_scripts
            || r.setup.option_layout_selected && !shared
        {
            return Err("The saved multiplayer mod options disagree with the recording.".into());
        }
        Ok(())
    }

    /// In option-bearing shared games the selector distinguishes even
    /// byte-identical installed, packaged and generated map rows.
    fn check_layout(&self, attached: bool) -> Result<(), String> {
        if let Some(r) = &self.roster
            && r.option_source == Some(OptionSource::Shared)
            && (r.setup.option_layout_selected != attached
                || attached && self.map.label != "Generated map")
        {
            return Err("The saved map selection differs from the generated layout.".into());
        }
        Ok(())
    }

    /// Headless recordings identify the program and map preview, but
    /// don't say if the Lua strategy was bundled or supplied by the user.
    pub fn legacy_lua(&self) -> bool {
        self.formats.is_none()
            && !self.requires_campaign()
            && self.origin == Origin::Unverified
            && !self.journal.setup.skirmish.network
            && (self.journal.rules_hash.contains(":lua:")
                || (self.journal.rules_hash.contains(":luas:")
                    && self.journal.setup.houses.iter().enumerate().any(|(i, h)| {
                        h.ai && h.role == glasnost_sim::world::HouseRole::Player
                            && self.journal.setup.ai_seat(i).script == glasnost_ai::lua::ID
                    })))
    }

    pub fn current_layout(&self) -> bool {
        self.formats == Some(LAYOUT)
    }

    pub fn period_ms(&self) -> i64 {
        period_ms(&self.journal.setup)
    }

    /// Check only a fully bound opening game, including script identities.
    pub fn check_start(&self, g: &Game) -> Result<(), String> {
        self.check_roster_options()?;
        let r = g.replay();
        if self.journal.mission != r.mission {
            return Err("The opening campaign mission differs from this recording.".into());
        }
        if self.journal.mod_options != r.mod_options {
            return Err("The opening mod options differ from this recording.".into());
        }
        if self.journal.map != r.map || self.journal.setup != r.setup {
            return Err("The opening map, players or seed differ. Check the game folder.".into());
        }
        if self.journal.rules_hash != r.rules_hash {
            return Err(format!(
                "Rules or Lua scripts differ. Check the game folder and original mods{}{}.",
                if self.loose_rules {
                    ", including --rules"
                } else {
                    ""
                },
                if self.loose_ai || self.legacy_lua() {
                    " and --lua-ai"
                } else {
                    ""
                }
            ));
        }
        Ok(())
    }

    pub fn verify(&self, g: &Game) -> Origin {
        if self.check_roster_options().is_err()
            || g.replay() != &self.journal
            || self.journal.setup.skirmish.network && g.world.game_speed != self.speed
        {
            return self.origin.max(Origin::Unverified);
        }
        if !self.hash.is_empty() && g.state_hash() == self.hash {
            self.origin
        } else if !self.current_layout() && self.receipt_v1.is_some_and(|id| id == receipt_v1(g)) {
            self.origin.max(Origin::Recovered)
        } else {
            self.origin.max(Origin::Unverified)
        }
    }
}

/// Receipt v1 freezes this ordered projection, not the shape of World or
/// Seat. A match can reproduce these fields after a layout change without
/// proving hidden AI memory identical. Only a full hash earns exact status.
fn receipt_v1(g: &Game) -> [u8; 32] {
    let w = &g.world;
    let players: Vec<_> = w
        .houses
        .iter()
        .map(|h| {
            let result = &h.econ.result;
            (
                h.credits,
                result.defeated,
                result.doomed,
                result.verdict,
                result.stats.score,
                &h.pending,
            )
        })
        .collect();
    let objects: Vec<_> = w
        .objects
        .values()
        .map(|o| {
            (
                o.id.0,
                o.kind,
                o.type_index,
                o.owner,
                o.pos.x,
                o.pos.y,
                o.pos.z,
                o.health,
                o.on_map,
                o.target,
                o.dest,
            )
        })
        .collect();
    let lines: Vec<_> = w
        .econ
        .lines
        .lines
        .iter()
        .map(|l| {
            (
                l.house,
                l.kind,
                l.item
                    .as_ref()
                    .map(|i| (i.object.0, i.progress, i.owed, i.due, i.hold)),
                l.queue
                    .iter()
                    .map(|t| (t.kind, t.index))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    let values = (
        "glasnost-receipt-1",
        g.replay().ticks,
        w.tick,
        w.game_speed,
        w.rng.taken(),
        w.next_id,
        players,
        objects,
        lines,
        w.projectiles.len(),
        // Activation counts are diagnostic and restart on load. Fault
        // positions and ticks, by contrast, are part of the saved game.
        g.gameplay_faults()
            .map(|(slot, tick, _)| (slot, tick))
            .collect::<Vec<_>>(),
    );
    Sha256::digest(serde_json::to_vec(&values).expect("receipt contains only data")).into()
}

#[derive(Clone, Debug)]
pub(super) struct MatchFile {
    pub core: Core,
    pub snapshot: Option<Bytes>,
    pub index: Index,
    pub layout: Option<Bytes>,
    pub zips: Vec<Option<Bytes>>,
    pub warnings: Vec<String>,
}

impl MatchFile {
    pub fn capture(
        game: &Game,
        ring: &capture::Ring,
        inputs: &Inputs,
        kind: Kind,
        view: View,
        speed: u8,
    ) -> Self {
        let (snapshot, hash) = match kind {
            Kind::Save => {
                let (bytes, hash) = game.save_and_state_hash();
                (Some(bytes.into()), hash)
            }
            Kind::Replay => (None, game.state_hash()),
        };
        let core = Core {
            kind,
            writer: capture::build_id(),
            formats: Some(LAYOUT),
            checkpoint_formats: None,
            origin: inputs.origin,
            map: inputs.map.clone(),
            layers: ring.layers,
            mods: inputs.mods(),
            loose_rules: inputs.loose_rules,
            loose_ai: inputs.loose_ai,
            roster: inputs.roster.clone(),
            speed,
            view,
            bookmarks: Vec::new(),
            hash,
            receipt_v1: Some(receipt_v1(game)),
            journal: game.replay().clone(),
            skipped_metadata: false,
            raw_source: false,
        };
        Self {
            core,
            snapshot,
            index: ring.index.clone(),
            layout: inputs
                .layout
                .as_ref()
                .map(|m| Bytes::copy_from_slice(&m.bytes)),
            zips: inputs.zips(),
            warnings: Vec::new(),
        }
    }

    /// Build a diagnostic read-only replay from a disputed or unconfirmed co-op
    /// campaign run (`#631` R2 P2.3). Forces `Kind::Replay`, `Origin::Disputed`,
    /// and no resumable snapshot or host/upgrade path.
    pub fn capture_disputed_replay(
        game: &Game,
        ring: &capture::Ring,
        inputs: &Inputs,
        view: View,
        speed: u8,
    ) -> Result<Self, String> {
        if game.mission_key().is_none() {
            return Err("Disputed diagnostic replays are only valid for campaign missions.".into());
        }
        let mut disputed = inputs.clone();
        disputed.origin = Origin::Disputed;
        Ok(Self::capture(
            game,
            ring,
            &disputed,
            Kind::Replay,
            view,
            speed,
        ))
    }

    /// Fail over to the independent journal when a same-layout save is
    /// unreadable. The caller owns the original session until verification.
    pub fn restore(&self, like: &Game) -> Option<Game> {
        if !self.core.current_layout() || self.core.raw_source || self.core.origin.is_disputed() {
            return None;
        }
        let game = like.restore_snapshot(self.snapshot.as_deref()?).ok()?;
        // For this layout verification always needs the full hash. A
        // locally re-saved recovery can use that fast path, but it still
        // requires confirmation and can never supply a saved room.
        let usable = match self.core.verify(&game) {
            Origin::Exact => true,
            Origin::Recovered => !self.core.journal.setup.skirmish.network,
            Origin::Unverified | Origin::Disputed => false,
        };
        (usable && game.outcome().is_none()).then_some(game)
    }
}

#[cfg(test)]
mod tests;
