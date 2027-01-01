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

pub(super) use file::MAX_FILE;
pub(super) use inputs::{Dependencies, InputError, Inputs, Source};
pub(super) use playback::{Playback, Seek};

use bytes::Bytes;
use glasnost_ai::game::{GAME_FORMAT_VERSION, Game};
use glasnost_net::lobby::{MapChoice, content::ModInfo};
use glasnost_rules::layers::Layers;
use glasnost_sim::save::{FORMAT_VERSION, Replay};
use glasnost_sim::world::HouseId;
use glasnost_ui::setup::Setup;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::capture::{self, Index};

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
    pub setup: Setup,
    pub names: Vec<String>,
    #[serde(default)]
    pub shared_scripts: bool,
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
}

pub(super) fn period_ms(setup: &glasnost_sim::world::GameSetup) -> i64 {
    if setup.skirmish.network {
        glasnost_ui::setup::net_period_ms(setup.game_speed)
    } else {
        glasnost_ui::setup::period_ms(setup.game_speed)
    }
}

impl Core {
    /// Headless recordings identify the program and map preview, but
    /// don't say if the Lua strategy was bundled or supplied by the user.
    pub fn legacy_lua(&self) -> bool {
        self.formats.is_none()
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
        let r = g.replay();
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
        if g.replay() != &self.journal
            || self.journal.setup.skirmish.network && g.world.game_speed != self.speed
        {
            return Origin::Unverified;
        }
        if !self.hash.is_empty() && g.state_hash() == self.hash {
            self.origin
        } else if !self.current_layout() && self.receipt_v1.is_some_and(|id| id == receipt_v1(g)) {
            self.origin.max(Origin::Recovered)
        } else {
            Origin::Unverified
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

    /// Fail over to the independent journal when a same-layout save is
    /// unreadable. The caller owns the original session until verification.
    pub fn restore(&self, like: &Game) -> Option<Game> {
        if !self.core.current_layout() {
            return None;
        }
        let game = like.restore_snapshot(self.snapshot.as_deref()?).ok()?;
        // For this layout verification always needs the full hash. A
        // locally re-saved recovery can use that fast path, but it still
        // requires confirmation and can never supply a saved room.
        let usable = match self.core.verify(&game) {
            Origin::Exact => true,
            Origin::Recovered => !self.core.journal.setup.skirmish.network,
            Origin::Unverified => false,
        };
        (usable && game.outcome().is_none()).then_some(game)
    }
}

#[cfg(test)]
mod tests;
