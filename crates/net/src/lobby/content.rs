//! A room can offer an ordered list of ZIPs and/or the bytes of a generated
//! layout. The hub knows their sizes and identity, never their file paths.
//! Receivers pull one small window at a time over the reliable lobby link.

use std::collections::BTreeSet;

use glasnost_sim::mission::{MissionKey, shared_inputs_digest};
use glasnost_sim::mod_options::ModOptions;
use glasnost_sim::world::{AiDifficulty, AiSeat};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// SHA-256 of the entire offer, including its description and file boundaries.
pub type ContentId = [u8; 32];

/// Below the 64 KiB link limit with room for both message headers.
pub const CHUNK_BYTES: u32 = 48 * 1024;
/// At most 192 KiB in flight per guest. Another request acknowledges the window.
pub const WINDOW_BYTES: u32 = CHUNK_BYTES * 4;
/// Space in a load order and a room offer. A player's disabled files stay local.
pub const MAX_MODS: usize = 8;
/// Combined ZIP size, independent of the additional layout limit.
pub const MAX_ZIP: u32 = 64 * 1024 * 1024;
/// An accepted generator result has the same limit as one package layout.
pub const MAX_LAYOUT: u32 = 4 * 1024 * 1024;

/// Common label grammar for names in manifests and room offers.
pub fn valid_label(name: &str, max: usize) -> bool {
    (1..=max).contains(&name.len())
        && name.trim() == name
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" _-.'()".contains(&c))
}

/// Lua capabilities disclosed before accepting a room. Checked again after parsing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scripts {
    /// A custom opponent for Lua seats.
    pub ai: bool,
    /// Number of event programs that can affect all sides.
    pub gameplay: u8,
    /// The archive contains designs. Only the finished layout enters play.
    pub generators: bool,
}

/// A file's transfer boundary and identity. The hash is over the original
/// bytes, including ZIP members that are never used by the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    /// Byte count on the lobby link.
    pub len: u32,
    /// SHA-256 of exactly these bytes.
    pub digest: ContentId,
}

impl FileInfo {
    /// For an already bounded file.
    pub fn of(bytes: &[u8]) -> Self {
        Self {
            len: bytes.len().try_into().expect("bounded room file"),
            digest: Sha256::digest(bytes).into(),
        }
    }
}

/// One enabled package, in load order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModInfo {
    /// Display name from mod.json.
    pub name: String,
    /// Original archive, never a reconstructed ZIP.
    pub zip: FileInfo,
    /// Programs declared in this ZIP, including an overridden opponent.
    pub scripts: Scripts,
}

/// A resume file is limited separately from the ZIPs and layout. Its
/// journal is at most 16 MiB and its snapshot at most 64 MiB.
pub const MAX_RESUME: u32 = 81 * 1024 * 1024;

/// Why an option-bearing package is present in a network recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionSource {
    /// The room agreed to use all options from the shared packages.
    Shared,
    /// The original game used private rules. Its ZIPs supply no active options.
    LocalRulesOnly,
}

/// Immutable generation inputs for a fresh room. The accepted layout's
/// file digest is bound alongside these, even while another row is selected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutBinding {
    /// Public map description, independent of the host's local preview name.
    pub map: super::MapChoice,
    /// Exact values to restore when returning to this layout.
    pub options: ModOptions,
}

fn generated_map(map: &super::MapChoice) -> bool {
    // Same public label on every client and player range as mapgen's recipe.
    map.label == "Generated map"
        && (2..=8).contains(&map.starts)
        && super::room::check_map(map).is_ok()
}

/// Immutable public description of a saved match. It has no previous
/// connection, room code, chat or rejoin ticket. Names follow house order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    /// Framed journal and snapshot, without bundled ZIPs or keyframes.
    pub file: FileInfo,
    /// Original map and starts.
    pub map: super::MapChoice,
    /// Fixed lobby rows with resolved colours.
    pub setup: glasnost_ui::setup::Setup,
    /// Public names by house.
    pub names: Vec<String>,
    /// Original match seed.
    pub seed: u32,
    /// Number of completed simulation ticks before lockstep frame zero.
    pub tick: u32,
    /// Speed in force, independent of the original setup speed.
    pub speed: u8,
    /// Exact saved state hash, checked after restore on each peer.
    pub state: ContentId,
    /// Whether this game used the packages' shared Lua programs.
    pub shared_scripts: bool,
    /// Recorded option provenance, independent of Lua script activation.
    pub option_source: Option<OptionSource>,
    /// The original, unshared rules override is required on each peer.
    pub local_rules: bool,
}

impl Resume {
    fn valid(&self, has_mods: bool, has_layout: bool) -> bool {
        let inactive = self.setup.mod_options.is_empty() && !self.setup.option_layout_selected;
        let valid_source = match self.option_source {
            None => inactive,
            Some(OptionSource::LocalRulesOnly) => {
                has_mods && !self.local_rules && !self.shared_scripts && inactive
            }
            Some(OptionSource::Shared) => {
                has_mods
                    && !self.local_rules
                    && !self.setup.mod_options.is_empty()
                    && self.setup.option_layout_selected == has_layout
                    && (!has_layout || generated_map(&self.map))
            }
        };
        if !valid_source {
            return false;
        }
        (1..=MAX_RESUME).contains(&self.file.len)
            && self.tick <= 100_000_000
            && self.speed < super::room::SPEEDS
            && self.setup.map == 0
            && self.setup.speed < super::room::SPEEDS
            && super::room::check_map(&self.map).is_ok()
            && self.names.len() == self.setup.players().count()
            && self
                .names
                .iter()
                .all(|n| super::room::clean_name(n).as_ref() == Some(n))
            && self
                .setup
                .players()
                .all(|(i, s)| s.colour.is_some() && (i as u32) < self.map.starts)
            && self
                .setup
                .players()
                .any(|(_, s)| s.kind == glasnost_ui::setup::SlotKind::Human)
    }

    /// The original occupant of a lobby row, accounting for colour order.
    pub fn name(&self, row: usize) -> Option<&str> {
        let house = self.setup.house_order().iter().position(|&i| i == row)?;
        self.names.get(house).map(String::as_str)
    }
}

/// Pinned co-op campaign mission offer bound inside [`Offer`] (`#631`).
///
/// Freezes the authoritative [`MissionKey`], packaged [`super::MapChoice`],
/// and canonical [`glasnost_ui::setup::Setup`] so no unbound mutable selector
/// exists in the lobby protocol.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionOffer {
    /// Authoritative mission identity.
    pub key: MissionKey,
    /// Exact packaged map description (`starts`, public label, content hash).
    pub map: super::MapChoice,
    /// Exact canonical setup derived from the mission plan (no normalization).
    pub setup: glasnost_ui::setup::Setup,
}

impl MissionOffer {
    /// Validate mission-offer shape, shared ZIP digest and owner script
    /// capability, and canonical co-op setup constraints before any
    /// normalization or mutation.
    // nocite: design #631 pinned mission offer validation
    pub(crate) fn valid(&self, mods: &[ModInfo]) -> bool {
        use glasnost_ui::setup::{MAX_SLOTS, MapEntry, Slot, SlotKind, TEAMS, rows};

        if self.key.validate().is_err() || mods.is_empty() {
            return false;
        }
        let digests: Vec<[u8; 32]> = mods.iter().map(|m| m.zip.digest).collect();
        if shared_inputs_digest(&digests) != self.key.shared_inputs_digest {
            return false;
        }
        if !mods
            .iter()
            .any(|m| m.zip.digest == self.key.owner_zip_sha256 && m.scripts.gameplay > 0)
        {
            return false;
        }
        if super::room::check_map(&self.map).is_err() {
            return false;
        }
        let setup = &self.setup;
        if setup.map != 0
            || setup.option_layout_selected
            || setup.credits != 0
            || setup.units != 0
            || setup.flags[0]
            || setup.flags[2]
            || !setup.fixes
            || setup.speed >= super::room::SPEEDS
        {
            return false;
        }
        let map_rows = rows(Some(&MapEntry {
            label: self.map.label.clone(),
            starts: self.map.starts,
        }));
        let any_mod_ai = mods.iter().any(|m| m.scripts.ai);
        let mut seen_ai = false;
        let mut seen_closed = false;
        let mut human_count = 0usize;
        let mut ai_count = 0usize;
        let mut human_team: Option<u8> = None;
        let mut seen_starts = BTreeSet::new();

        for (i, &slot) in setup.slots.iter().enumerate() {
            if i >= map_rows || seen_closed {
                if slot != Slot::closed() {
                    return false;
                }
                seen_closed = true;
                continue;
            }
            match slot.kind {
                SlotKind::Closed => {
                    if slot != Slot::closed() {
                        return false;
                    }
                    seen_closed = true;
                }
                SlotKind::Human | SlotKind::Ai => {
                    if slot.country.is_none() || slot.colour != Some(i as u8) {
                        return false;
                    }
                    let Some(team) = slot.team else {
                        return false;
                    };
                    if team == 0 || team > TEAMS {
                        return false;
                    }
                    let Some(start) = slot.start else {
                        return false;
                    };
                    if start >= self.map.starts || !seen_starts.insert(start) {
                        return false;
                    }
                    if slot.kind == SlotKind::Human {
                        if seen_ai || slot.ai != AiSeat::DEFAULT {
                            return false;
                        }
                        human_count += 1;
                        match human_team {
                            None => human_team = Some(team),
                            Some(t) if t != team => return false,
                            Some(_) => {}
                        }
                    } else {
                        seen_ai = true;
                        ai_count += 1;
                        if human_team == Some(team) {
                            return false;
                        }
                        let allowed_script = slot.ai.script == AiSeat::DEFAULT_SCRIPT
                            || (glasnost_ai::scripts::mod_ai_index(slot.ai.script).is_some()
                                && any_mod_ai);
                        if slot.ai.difficulty != AiDifficulty::Normal || !allowed_script {
                            return false;
                        }
                    }
                }
            }
        }
        human_count >= 2 && ai_count >= 1 && (human_count + ai_count) <= map_rows.min(MAX_SLOTS)
    }
}

/// Small enough for the normal room preview. The content is frozen until
/// the last member leaves, independent of which member currently hosts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// Enabled ZIPs only. Empty for a standalone generated map.
    pub mods: Vec<ModInfo>,
    /// Optional accepted map at the end of the stream.
    pub layout: Option<FileInfo>,
    /// Present only on fresh generated offers with shared options.
    pub layout_binding: Option<LayoutBinding>,
    /// An exact saved game at the end of the stream, when resuming.
    pub resume: Option<Box<Resume>>,
    /// Pinned co-op campaign mission offer, when hosting a campaign mission (`#631`).
    pub mission: Option<Box<MissionOffer>>,
    /// Identity every member must confirm.
    pub id: ContentId,
}

impl Offer {
    /// Bind order, names, script capabilities, lengths and file digests.
    /// The host has already hashed its files during validation. No ZIP
    /// hashing or copying is needed on the input event that grants consent.
    pub fn new(mods: Vec<ModInfo>, layout: Option<FileInfo>) -> Option<Self> {
        Self::with_resume(mods, layout, None)
    }

    /// Bind an optional saved match and all its public metadata too.
    pub fn with_resume(
        mods: Vec<ModInfo>,
        layout: Option<FileInfo>,
        resume: Option<Box<Resume>>,
    ) -> Option<Self> {
        Self::build(mods, layout, None, resume, None)
    }

    /// Freeze a generated layout and the options used for its preview.
    pub fn with_layout_binding(
        mods: Vec<ModInfo>,
        layout: FileInfo,
        binding: LayoutBinding,
    ) -> Option<Self> {
        Self::build(mods, Some(layout), Some(binding), None, None)
    }

    /// Bind a fresh co-op campaign mission offer (`#631`).
    pub fn with_mission(mods: Vec<ModInfo>, mission: MissionOffer) -> Option<Self> {
        Self::build(mods, None, None, None, Some(Box::new(mission)))
    }

    /// Bind a saved co-op campaign mission resume offer (`#631`).
    pub fn with_mission_resume(
        mods: Vec<ModInfo>,
        mission: MissionOffer,
        resume: Box<Resume>,
    ) -> Option<Self> {
        Self::build(mods, None, None, Some(resume), Some(Box::new(mission)))
    }

    fn build(
        mods: Vec<ModInfo>,
        layout: Option<FileInfo>,
        layout_binding: Option<LayoutBinding>,
        resume: Option<Box<Resume>>,
        mission: Option<Box<MissionOffer>>,
    ) -> Option<Self> {
        let mut offer = Self {
            mods,
            layout,
            layout_binding,
            resume,
            mission,
            id: [0; 32],
        };
        if !offer.valid_files() {
            return None;
        }
        offer.id = offer.identity();
        Some(offer)
    }

    fn identity(&self) -> ContentId {
        let mut hash = Sha256::new();
        hash.update(b"glasnost room content v2");
        hash.update(
            postcard::to_allocvec(&(&self.mods, self.layout)).expect("an offer serializes"),
        );
        if let Some(binding) = &self.layout_binding {
            hash.update(b"glasnost room layout options v1");
            hash.update(postcard::to_allocvec(binding).expect("a layout binding serializes"));
        }
        if let Some(resume) = &self.resume {
            hash.update(b"glasnost room resume v1");
            hash.update(postcard::to_allocvec(resume).expect("a resume offer serializes"));
        }
        if let Some(mission) = &self.mission {
            // nocite: design #631 domain-separated mission offer identity suffix
            hash.update(b"glasnost room mission v1");
            hash.update(postcard::to_allocvec(mission).expect("a mission offer serializes"));
        }
        hash.finalize().into()
    }

    fn valid_files(&self) -> bool {
        if self.mods.len() > MAX_MODS
            || self
                .layout
                .is_some_and(|m| !(1..=MAX_LAYOUT).contains(&m.len))
            || self.layout_binding.as_ref().is_some_and(|b| {
                self.mods.is_empty()
                    || self.layout.is_none()
                    || self.resume.is_some()
                    || self.mission.is_some()
                    || b.options.is_empty()
                    || !generated_map(&b.map)
            })
            || self
                .resume
                .as_ref()
                .is_some_and(|s| !s.valid(!self.mods.is_empty(), self.layout.is_some()))
            || self.mods.is_empty() && self.layout.is_none() && self.resume.is_none()
        {
            return false;
        }
        if let Some(mission) = &self.mission {
            if self.layout.is_some() || self.layout_binding.is_some() || !mission.valid(&self.mods)
            {
                return false;
            }
            if let Some(saved) = &self.resume
                && (!saved.shared_scripts
                    || saved.local_rules
                    || saved.map != mission.map
                    || saved.setup != mission.setup)
            {
                return false;
            }
        }
        let mut remaining = MAX_ZIP;
        let mut programs = glasnost_ai::gameplay::MAX_SCRIPTS;
        for (i, m) in self.mods.iter().enumerate() {
            if !(1..=remaining).contains(&m.zip.len)
                || usize::from(m.scripts.gameplay) > programs
                || !valid_label(&m.name, 32)
                || self.mods[..i]
                    .iter()
                    .any(|other| other.name.eq_ignore_ascii_case(&m.name))
            {
                return false;
            }
            programs -= usize::from(m.scripts.gameplay);
            remaining -= m.zip.len;
        }
        true
    }

    /// Check untrusted metadata before displaying it or accepting any bytes.
    pub fn valid(&self) -> bool {
        self.valid_files() && self.id == self.identity()
    }

    /// Total bytes on the link, excluding framing.
    pub fn size(&self) -> u32 {
        self.files().fold(0, |sum, f| sum.saturating_add(f.len))
    }

    fn files(&self) -> impl Iterator<Item = FileInfo> + '_ {
        self.mods
            .iter()
            .map(|m| m.zip)
            .chain(self.layout)
            .chain(self.resume.iter().map(|s| s.file))
    }

    /// End of the requested window, clipped to the content.
    pub fn window_end(&self, offset: u32) -> u32 {
        offset.saturating_add(WINDOW_BYTES).min(self.size())
    }
}

/// Hash validated chunks as they arrive, even when one chunk straddles
/// several small files. A ready transfer ends exactly on the last digest.
#[derive(Default)]
pub struct Verifier {
    file: usize,
    offset: u32,
    hash: Sha256,
}

impl Verifier {
    /// Feed the next bytes for a previously validated offer.
    pub fn push(&mut self, offer: &Offer, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() {
            let Some(file) = offer.files().nth(self.file) else {
                return false;
            };
            if self.offset >= file.len {
                return false;
            }
            let take = bytes.len().min((file.len - self.offset) as usize);
            self.hash.update(&bytes[..take]);
            self.offset += take as u32;
            bytes = &bytes[take..];
            if self.offset == file.len {
                let digest: ContentId = self.hash.finalize_reset().into();
                if digest != file.digest {
                    return false;
                }
                self.offset = 0;
                self.file += 1;
            }
        }
        true
    }

    /// No missing or partial file.
    pub fn complete(&self, offer: &Offer) -> bool {
        self.offset == 0 && self.file == offer.files().count()
    }
}

/// One piece of the ordered ZIPs followed by the optional generated layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    /// Offer being served.
    pub id: ContentId,
    /// Byte offset, starting at zero.
    pub offset: u32,
    /// One full chunk, except for the final one.
    pub bytes: Vec<u8>,
}

impl Chunk {
    /// Validate at both hops. Never let a peer skip bytes or overrun a window.
    pub fn fits(&self, id: &ContentId, next: u32, end: u32) -> bool {
        self.id == *id
            && self.offset == next
            && next < end
            && self.bytes.len() == (end - next).min(CHUNK_BYTES) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lobby::wire;

    fn package(name: &str, data: &[u8]) -> ModInfo {
        ModInfo {
            name: name.into(),
            zip: FileInfo::of(data),
            scripts: Scripts::default(),
        }
    }

    #[test]
    fn one_chunk_can_finish_two_archives_and_begin_a_layout() {
        let a = package("Left", b"abc");
        let b = package("Right", b"de");
        let layout = Some(FileInfo::of(b"fg"));
        let offer = Offer::new(vec![a.clone(), b.clone()], layout).unwrap();
        assert_eq!(offer.size(), 7);
        let mut verifier = Verifier::default();
        for part in [b"a".as_slice(), b"bcdef", b"g"] {
            assert!(!verifier.complete(&offer));
            assert!(verifier.push(&offer, part));
        }
        assert!(verifier.complete(&offer));
        assert!(!verifier.push(&offer, b"h"));
        for bad in [b"deabcfg", b"abcDxfg", b"abcdefG"] {
            assert!(!Verifier::default().push(&offer, bad));
        }
        let reversed = Offer::new(vec![b, a], layout).unwrap();
        assert_ne!(offer.id, reversed.id);
        let split = Offer::new(
            vec![package("Left", b"ab"), package("Right", b"cde")],
            layout,
        )
        .unwrap();
        assert_ne!(offer.id, split.id, "same stream, different boundaries");
        let mut changed = offer.clone();
        changed.mods[1].scripts.ai = true;
        assert!(!changed.valid());
        changed.mods[1].scripts.ai = false;
        changed.mods[1].name.push('2');
        assert!(!changed.valid());
        let mut encoded = wire::encode(&offer);
        assert!(encoded.len() < 1024);
        assert_eq!(wire::decode::<Offer>(&encoded).unwrap(), offer);
        encoded[2] = 15;
        assert!(matches!(
            wire::decode::<Offer>(&encoded),
            Err(wire::Error::Version(15))
        ));
    }

    #[test]
    fn preview_bounds_apply_to_the_whole_selection() {
        let a = package("Alpha", b"a");
        let mut b = package("Beta", b"b");
        assert!(Offer::new(vec![], None).is_none());
        assert!(
            Offer::new(vec![], Some(FileInfo::of(b"map")))
                .unwrap()
                .valid()
        );
        for name in ["alpha", " ", "No/paths", "Ambiguous ", &"W".repeat(33)] {
            assert!(Offer::new(vec![a.clone(), package(name, b"b")], None).is_none());
        }
        let mut many = (0..MAX_MODS)
            .map(|i| package(&format!("Zip {i}"), b"x"))
            .collect::<Vec<_>>();
        assert!(Offer::new(many.clone(), None).unwrap().valid());
        many.push(a.clone());
        assert!(Offer::new(many, None).is_none());
        for n in [0, MAX_ZIP, u32::MAX] {
            b.zip.len = n;
            assert!(Offer::new(vec![a.clone(), b.clone()], None).is_none());
        }
        b.zip.len = MAX_ZIP - 1;
        b.scripts.gameplay = 4;
        let mut layout = FileInfo::of(b"map");
        layout.len = MAX_LAYOUT;
        assert_eq!(
            Offer::new(vec![a.clone(), b.clone()], Some(layout))
                .unwrap()
                .size(),
            MAX_ZIP + MAX_LAYOUT
        );
        layout.len += 1;
        assert!(Offer::new(vec![a.clone()], Some(layout)).is_none());
        let mut a = a;
        a.scripts.gameplay = 1;
        assert!(Offer::new(vec![a, b], None).is_none());
    }
}
