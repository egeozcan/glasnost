//! The resume attachment is a checked subset of the local save format.
//! Never forward the original user file, which may contain a private view,
//! duplicated ZIPs, annotations, or optional sections we don't understand.

use super::{Kind, MatchFile, Origin};
use crate::game::mod_package::Work;
use bytes::Bytes;
use glasnost_net::lobby::content::{FileInfo, Offer, Resume};
use std::sync::Arc;

pub(in crate::game) struct SavedRoom {
    pub bytes: Bytes,
    pub file: MatchFile,
}

impl SavedRoom {
    fn describe(file: &MatchFile, info: FileInfo, has_layout: bool) -> Result<Box<Resume>, String> {
        let c = &file.core;
        let roster = c.roster.as_ref().ok_or("Missing saved players.")?;
        c.check_roster_options()?;
        c.check_layout(has_layout)?;
        if c.kind != Kind::Save
            || !c.journal.setup.skirmish.network
            || c.origin != Origin::Exact
            || !c.current_layout()
            || file.snapshot.is_none()
            || c.loose_ai
            || c.loose_rules && !c.mods.is_empty()
        {
            return Err("Only a verified multiplayer save can start a room.".into());
        }
        // Keep space for lockstep history in a subsequent rejoin.
        if file
            .snapshot
            .as_ref()
            .is_some_and(|s| s.len() > glasnost_net::rejoin::MAX_TRANSFER - 1024 * 1024)
        {
            return Err("This match is too large to support multiplayer reconnects.".into());
        }
        Ok(Box::new(Resume {
            file: info,
            map: c.map.clone(),
            setup: roster.setup.clone(),
            names: roster.names.clone(),
            tick: c.journal.ticks as u32,
            seed: c.journal.setup.seed,
            speed: c.speed,
            state: glasnost_net::sim::hash_from_hex(&c.hash).ok_or("Missing saved state hash.")?,
            shared_scripts: roster.shared_scripts,
            option_source: roster.option_source,
            local_rules: c.loose_rules,
        }))
    }

    pub async fn host(mut file: MatchFile, work: &mut Work) -> Result<(Offer, Arc<Self>), String> {
        let bytes: Bytes = file.encode(false, true)?.into();
        // Yield between encoding and the transport hashes in a browser.
        // Work also checks for cancellation between chunks of a long file.
        work.pause().await?;
        let resume = Self::describe(&file, work.file_info(&bytes).await?, file.layout.is_some())?;
        let layout = match &file.layout {
            Some(m) => Some(work.file_info(m).await?),
            None => None,
        };
        let offer = Offer::with_resume(file.core.mods.clone(), layout, Some(resume))
            .ok_or("Check the original players, map and mod list before hosting.")?;
        file.layout = None;
        file.zips.clear();
        Ok((offer, Arc::new(Self { file, bytes })))
    }

    /// The caller finished the incremental transfer hash. Re-read the
    /// framing and compare every public claim before preparing a game.
    pub async fn receive(
        bytes: Bytes,
        offer: &Offer,
        work: &mut Work,
    ) -> Result<Arc<Self>, String> {
        let file = MatchFile::read_with_layout(bytes.clone(), work, offer.layout.is_some()).await?;
        if file.core.mods != offer.mods
            || !file.warnings.is_empty()
            || file.layout.is_some()
            || !file.index.points().is_empty()
            || file.zips.iter().any(Option::is_some)
            || offer.layout_binding.is_some()
            || offer.resume.as_ref()
                != Some(&Self::describe(
                    &file,
                    work.file_info(&bytes).await?,
                    offer.layout.is_some(),
                )?)
        {
            return Err("The received save differs from the accepted match.".into());
        }
        Ok(Arc::new(Self { file, bytes }))
    }
}
