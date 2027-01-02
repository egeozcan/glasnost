//! Staged reads never move the player's install or replace the running
//! session. Expanding ZIPs requires a separate, explicit Open action.

use bytes::Bytes;
use glasnost_audio::{bank::SoundBank, speech::SpeechCatalog};
use glasnost_net::lobby::MapChoice;
use glasnost_vfs::{FileRef, Vfs};
use std::sync::{Arc, Weak};

use super::{Client, Hosted, OpenAs, Review};
use crate::game::{
    RuleFiles,
    client::{load_voices, net::Shared},
    install::Install,
    mod_package::{Content, ModPackage, Work},
    recording::{
        Dependencies, InputError, Inputs, Kind, MatchFile, Origin, Seek, View, map_label,
        validate_options,
    },
    session::{CursorPaletteKeep, MapSource, Session, content_hash},
};

/// A private, cancellable file job. Only the mount has to be converted to
/// shared handles on its way to the desktop worker.
pub struct MatchJob {
    pub(super) ticket: Weak<()>,
    pub(super) task: Task,
}

pub(super) enum Task {
    Read(Bytes),
    Locate(Bytes, bool),
    Encode(Box<MatchFile>, bool),
    Open(Box<Open>),
    Host(Box<Staged>),
}

/// A successful open is still staged until the client accepts this result.
pub struct MatchResult {
    pub(super) ticket: Weak<()>,
    pub(super) result: Result<Finished, String>,
}

pub(super) enum Finished {
    Read(Arc<MatchFile>, Option<FileRef>),
    Located(Arc<ModPackage>, bool),
    SkipIncluded(usize, String),
    Encoded(String, Vec<u8>),
    Opened(Box<Staged>),
    Hosted(Box<Hosted>),
}

pub(super) struct Staged {
    pub session: Box<Session>,
    pub inputs: Inputs,
    pub voices: SoundBank,
    pub opening: OpenAs,
    pub rebuild: Option<Box<Seek>>,
    pub host_rules: Option<Arc<crate::game::client::net::Rules>>,
}

pub(super) struct Open {
    review: Review,
    opening: OpenAs,
    pack: Option<glasnost_mapgen::Pack>,
    installed: Option<FileRef>,
    cursor: CursorPaletteKeep,
    palettes: Option<Box<glasnost_render::palette::PaletteState>>,
    blind: bool,
    xbrz_upscale: bool,
    speech: SpeechCatalog,
    loose: RuleFiles,
    strategy: Option<glasnost_ai::lua::Program>,
    trial: bool,
}

impl Open {
    pub(super) fn new(
        client: &Client,
        i: &Install,
        review: Review,
        opening: OpenAs,
        trial: bool,
    ) -> Self {
        let c = &review.file.core;
        let installed = review.legacy_map.or_else(|| {
            i.map_hashes
                .iter()
                .position(|hash| *hash == c.map.hash)
                .map(|p| i.maps[p].0.file)
        });
        let explicit = client.package.is_none() && c.loose_rules;
        Self {
            pack: client.active_pack(),
            installed,
            cursor: i.cursor_palette.clone(),
            palettes: client.palettes.clone(),
            blind: client.settings.colour_blind,
            xbrz_upscale: client.loads_xbrz(),
            speech: i
                .speech
                .as_ref()
                .map(SpeechCatalog::from_ini)
                .unwrap_or_default(),
            loose: if explicit {
                client.rule_files.clone()
            } else {
                RuleFiles::default()
            },
            strategy: if c.loose_ai || c.legacy_lua() {
                client.lua_ai.clone()
            } else {
                None
            },
            review,
            opening,
            trial,
        }
    }

    async fn stage(self, mut vfs: Vfs, work: &mut Work) -> Result<Finished, String> {
        let file = &self.review.file;
        let core = &file.core;
        let mut inputs = match self
            .review
            .deps
            .prepare(file, self.trial, self.pack, work)
            .await
        {
            Ok(inputs) => inputs,
            Err(InputError::Included(i, why)) => return Ok(Finished::SkipIncluded(i, why)),
            Err(InputError::Other(why)) => return Err(why),
        };
        inputs.map = self.review.map();
        work.pause().await?;
        let package = inputs.package.as_deref();
        // Raw replays have no roster. Like local files, they need an
        // exact set of declared options even when the map is available.
        validate_options(
            package,
            &core.journal.mod_options,
            core.roster.as_ref().and_then(|r| r.option_source),
            core.roster.is_some(),
        )?;
        let rules = package.map_or(&self.loose, |p| &p.rules);
        let options = *vfs.game_options();
        vfs.mount_startup(options).await;
        let supplied = inputs
            .layout
            .iter()
            .chain(package.iter().flat_map(|p| p.maps.iter()))
            .find(|m| m.hash == core.map.hash);
        let mut installed = if core
            .roster
            .as_ref()
            .is_some_and(|r| r.setup.option_layout_selected)
        {
            None
        } else {
            self.installed
        };
        if installed.is_none()
            && supplied.is_none()
            && core.formats.is_none()
            && core.origin == Origin::Unverified
        {
            // A re-export keeps a digest instead of the tool's listing
            // number. Search beyond the lobby only on a legacy miss.
            glasnost_convert::find::find_maps_with(&vfs, |entry, bytes, _| {
                if installed.is_none() && content_hash(bytes) == core.map.hash {
                    installed = Some(entry.file);
                }
            })
            .await;
            work.pause().await?;
        }
        let source = || match (installed, supplied) {
            (Some(map), _) => Ok(MapSource::Installed(map)),
            (_, Some(m)) => Ok(MapSource::Generated(m.bytes.clone())),
            _ => Err(format!(
                "Missing map {}. Add its mod ZIP or choose the original game folder and reopen the file.",
                core.map.label
            )),
        };
        let mut room = None;
        let host_rules = if self.opening == OpenAs::Host {
            let mut menu =
                Box::pin(crate::game::install::prepare_with_rules(&mut vfs, rules)).await?;
            crate::game::strings::apply_country_names(
                &mut menu.setup,
                package.and_then(|p| p.strings.as_ref()),
            );
            let roster = core.roster.as_ref().ok_or("Missing saved players.")?;
            menu.setup.mod_ais = if roster.shared_scripts {
                package
                    .map(crate::game::mod_package::ModSet::ai_names)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            work.pause().await?;
            let lobby =
                crate::game::client::net::room_lobby(&roster.setup, &menu.setup, &core.map)?;
            room = Some((lobby, menu.setup.countries.clone()));
            Some(crate::game::client::net::Rules::new(menu))
        } else {
            None
        };
        let make = |rules: &glasnost_sim::rules::SimRules| {
            let original = &core.journal.setup;
            if let Some((lobby, countries)) = &room {
                // Check the roster by constructing the same opening as
                // net_begin before sending this offer to any other player.
                let setup = glasnost_ui::setup::game_setup(
                    lobby,
                    rules,
                    countries,
                    original.seed,
                    original.seed,
                )
                .map_err(|why| why.to_string())?;
                if setup != *original {
                    return Err(
                        "The saved multiplayer seats or settings differ from the recording.".into(),
                    );
                }
            }
            Ok(original.clone())
        };
        let start = |mut vfs: Vfs, map, layers| {
            let make = &make;
            let cursor = &self.cursor;
            let palettes = self.palettes.clone();
            async move {
                let s = Box::pin(Session::start_with_content(
                    &mut vfs,
                    map,
                    make,
                    None,
                    cursor,
                    palettes.map(|p| *p),
                    self.blind,
                    self.xbrz_upscale,
                    false,
                    layers,
                    Content {
                        rules,
                        art: package.map_or(&[], |m| m.art.as_slice()),
                        bind_base_sounds: true,
                    },
                ))
                .await?;
                Ok::<_, String>((Box::new(s), vfs))
            }
        };
        let (mut session, mut mount) = Box::pin(start(vfs.clone(), source()?, core.layers)).await?;
        // A pre-feature headless replay did not store the layer choice.
        // Try both built-ins, keeping only the matching rules identity.
        if core.origin == Origin::Unverified
            && core.formats.is_none()
            && !core
                .journal
                .rules_hash
                .starts_with(&session.play.game.world.rules().hash)
        {
            work.pause().await?;
            let other = glasnost_rules::layers::Layers {
                play_fixes: !core.layers.play_fixes,
            };
            (session, mount) = Box::pin(start(vfs, source()?, other)).await?;
        }
        if let Some(p) = package
            && !p.effects.is_empty()
            && let Some(live) = &mut session.loaded.live
        {
            live.set_mod_effects(p.effects.clone());
        }
        work.check()?;
        session
            .play
            .game
            .set_mod_options(core.journal.mod_options.clone())
            .map_err(|why| why.to_string())?;
        if core.journal.setup.skirmish.network {
            if core.roster.as_ref().is_some_and(|r| r.shared_scripts)
                && let Some(p) = package
            {
                let named = p.ai_programs();
                session
                    .play
                    .game
                    .install_room_scripts_with_named(p.ai.as_ref(), &named, &p.scripts)
                    .map_err(|why| why.to_string())?;
            } else if session.play.game.has_unbound_named_ai() {
                return Err("Named mod AI requires shared mod scripts.".into());
            }
        } else {
            // A legacy Lua seat may already match the built-in strategy.
            // Only try the explicitly supplied program if it does not.
            // Bind any mod scripts first so `:luas:` hashes include named
            // mod AIs before checking whether the `lua::ID` seat used the
            // bundled strategy.
            let mut strategy = self.strategy.as_ref();
            if core.legacy_lua() && strategy.is_some() {
                Client::bind_local_scripts(&mut session, package, None)
                    .map_err(|why| why.to_string())?;
                if core
                    .journal
                    .rules_hash
                    .starts_with(&session.play.game.replay().rules_hash)
                {
                    strategy = None;
                } else {
                    Client::bind_local_scripts(&mut session, package, strategy)
                        .map_err(|why| why.to_string())?;
                }
            } else {
                Client::bind_local_scripts(&mut session, package, strategy)
                    .map_err(|why| why.to_string())?;
            }
            if session.play.game.has_unbound_named_ai() {
                return Err("Named mod AI requires a regular skirmish.".into());
            }
            inputs.loose_ai = strategy.is_some()
                && package.is_none_or(|p| p.ai.is_none())
                && session
                    .play
                    .game
                    .seats()
                    .iter()
                    .any(|seat| seat.choice().script == glasnost_ai::lua::ID);
        }
        core.check_start(&session.play.game)?;
        session.play.capture.refresh_start(&session.play.game);
        // An explicitly picked ZIP can provide an identical copy of
        // previously loose inputs. Keep the actual source for re-export.
        inputs.loose_rules = package.is_none() && !rules.is_empty();
        if self.opening == OpenAs::Load && core.journal.setup.skirmish.network {
            return Err("Host this multiplayer save or watch it as a replay.".into());
        }
        let mut rebuild = None;
        if self.opening != OpenAs::Watch {
            work.pause().await?;
            if let Some(game) = file.restore(&session.play.game) {
                session.restore_match(game, file.index.clone(), &core.view, core.speed);
            } else {
                rebuild = Some(Box::new(Seek::rebuild(&session.play.game, &core.journal)?));
            }
        }
        let voices = if self.opening == OpenAs::Load {
            load_voices(&mut mount, &self.speech, &session).await
        } else {
            SoundBank::new()
        };
        Ok(Finished::Opened(Box::new(Staged {
            session,
            inputs,
            voices,
            opening: self.opening,
            rebuild,
            host_rules,
        })))
    }
}

/// Historic tool output numbers *all* map listings, even the entries not
/// displayed by the skirmish menu. Never treat it as a filtered menu index.
async fn legacy_map(file: &mut MatchFile, mut vfs: Vfs) -> Result<Option<FileRef>, String> {
    let c = &mut file.core;
    let Some(number) = c.map.hash.strip_prefix("install map ") else {
        if c.map.hash.starts_with("map-") {
            return Ok(None);
        }
        return Err("This headless replay names a synthetic or unavailable map. Use the original headless scenario.".into());
    };
    let index = number
        .parse::<usize>()
        .map_err(|_| "Invalid legacy map index.")?;
    let options = *vfs.game_options();
    vfs.mount_startup(options).await;
    let list = glasnost_convert::find::find_maps(&vfs).await;
    let entry = list
        .get(index)
        .ok_or("Legacy map index missing. Choose the original game folder.")?;
    let bytes = vfs
        .read(&entry.file)
        .await
        .map_err(|_| "Could not read the recorded map.")?;
    c.map = MapChoice {
        label: map_label(entry.name.clone()),
        hash: content_hash(&bytes),
        starts: crate::game::install::start_count(&bytes),
    };
    c.journal.map.clone_from(&c.map.hash);
    Ok(Some(entry.file))
}

impl MatchJob {
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::game) fn failed(self, reason: String) -> Box<MatchResult> {
        Box::new(MatchResult {
            ticket: self.ticket,
            result: Err(reason),
        })
    }

    pub(in crate::game::client) async fn run(self, vfs: Option<Vfs>) -> Box<MatchResult> {
        let ticket = self.ticket;
        let mut work = Work::until_cancelled(ticket.clone());
        let result = async {
            let mount = || vfs.ok_or("Choose a game folder first.");
            work.check()?;
            Ok(match self.task {
                Task::Read(bytes) => {
                    let mut file = MatchFile::read(bytes, &mut work).await?;
                    let legacy =
                        if file.core.origin == Origin::Unverified && file.core.formats.is_none() {
                            legacy_map(&mut file, mount()?).await?
                        } else {
                            None
                        };
                    Finished::Read(Arc::new(file), legacy)
                }
                Task::Locate(bytes, extra) => {
                    Finished::Located(Dependencies::locate(bytes, &mut work).await?, extra)
                }
                Task::Encode(file, include) => {
                    let name = format!(
                        "glasnost-{}-{}.{}",
                        file.core.journal.setup.seed,
                        file.core.journal.ticks,
                        file.core.kind.extension()
                    );
                    Finished::Encoded(name, file.encode(include, false)?)
                }
                Task::Host(staged) => {
                    let Staged {
                        session,
                        inputs,
                        host_rules,
                        ..
                    } = *staged;
                    let rules = host_rules.ok_or("Check the saved room settings.")?;
                    // A recovered save may no longer have its original
                    // snapshot. Re-encode under the approved inputs without
                    // transferring the source file or private view settings.
                    work.pause().await?;
                    let file = MatchFile::capture(
                        &session.play.game,
                        &session.play.capture,
                        &inputs,
                        Kind::Save,
                        View::clock_only(session.play.clock_units),
                        session.speed,
                    );
                    drop(session);
                    work.pause().await?;
                    let shared = Shared::host(file, inputs, &mut work).await?;
                    Finished::Hosted(Box::new(Hosted { shared, rules }))
                }
                Task::Open(open) => Box::pin(open.stage(mount()?, &mut work)).await?,
            })
        }
        .await;
        Box::new(MatchResult { ticket, result })
    }
}
