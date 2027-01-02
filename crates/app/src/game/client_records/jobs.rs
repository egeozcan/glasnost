//! Staged reads never move the player's install or replace the running
//! session. Expanding ZIPs requires a separate, explicit Open action.

use bytes::Bytes;
use glasnost_audio::{bank::SoundBank, speech::SpeechCatalog};
use glasnost_net::lobby::MapChoice;
use glasnost_vfs::{FileRef, Vfs};
use std::sync::{Arc, Weak};

use super::{Client, Hosted, LabelProvenance, OpenAs, Review};
use crate::game::{
    RuleFiles,
    client::{
        campaign::{MissionStartPlan, build_mission_hud_lookup, build_mission_start_plan},
        load_voices,
        net::Shared,
    },
    install::Install,
    mod_package::{Content, ModPackage, PresentationContent, Work, layer_presentation_content},
    recording::{
        Dependencies, InputError, Inputs, Kind, MatchFile, Origin, Seek, View, map_label,
        validate_options,
    },
    session::{CursorPaletteKeep, MapOrigin, MapSource, MissionLaunch, Session, content_hash},
};

/// Asynchronous worker payload for starting a solo or co-op campaign mission
/// via `Session::start_mission_with_content` (`#631`).
pub(in crate::game::client) struct MissionStartJob {
    pub ticket: u64,
    pub net_start: bool,
    pub plan: MissionStartPlan,
    pub rule_files: RuleFiles,
    pub presentation: PresentationContent,
    pub file: MapSource,
    pub lobby: glasnost_ui::setup::Lobby,
    pub offered: Vec<String>,
    pub seed: u32,
    pub speech: SpeechCatalog,
    pub local: Option<glasnost_sim::world::HouseId>,
    pub cursor: CursorPaletteKeep,
    pub palettes: Option<Box<glasnost_render::palette::PaletteState>>,
    pub colour_blind: bool,
    pub xbrz_upscale: bool,
}

/// Completed campaign mission session returned from the worker (`#631`).
pub(in crate::game::client) struct MissionStarted {
    pub ticket: u64,
    pub net_start: bool,
    pub plan: MissionStartPlan,
    pub session: Box<Session>,
    pub voices: SoundBank,
}

/// A private, cancellable file job. Only the mount has to be converted to
/// shared handles on its way to the desktop worker.
pub struct MatchJob {
    pub(super) ticket: Weak<()>,
    pub(super) task: Task,
}

impl MatchJob {
    pub(in crate::game::client) fn start_mission(lifetime: Weak<()>, job: MissionStartJob) -> Self {
        Self {
            ticket: lifetime,
            task: Task::StartMission(Box::new(job)),
        }
    }
}

pub(super) enum Task {
    Read(Bytes),
    Locate(Bytes, bool),
    Encode(Box<MatchFile>, bool),
    Open(Box<Open>),
    Host(Box<Staged>),
    StartMission(Box<MissionStartJob>),
}

/// A successful open is still staged until the client accepts this result.
pub struct MatchResult {
    pub(in crate::game::client) ticket: Weak<()>,
    pub(in crate::game::client) result: Result<Finished, String>,
}

pub(in crate::game::client) enum Finished {
    Read(Arc<MatchFile>, Option<FileRef>),
    Located(Arc<ModPackage>, bool),
    SkipIncluded(usize, String),
    Encoded(String, Vec<u8>),
    Opened(Box<Staged>),
    Hosted(Box<Hosted>),
    MissionStarted(Box<MissionStarted>),
    MissionStartFailed(u64, bool, String),
}

pub(in crate::game::client) struct Staged {
    pub session: Box<Session>,
    pub inputs: Inputs,
    pub voices: SoundBank,
    pub opening: OpenAs,
    pub rebuild: Option<Box<Seek>>,
    pub host_rules: Option<Arc<crate::game::client::net::Rules>>,
    pub mission_plan: Option<MissionStartPlan>,
}

pub(super) struct Open {
    review: Review,
    opening: OpenAs,
    pack: Option<glasnost_mapgen::Pack>,
    target: glasnost_mapgen::Pack,
    mission_locale: Option<String>,
    installed_candidates: Vec<(FileRef, String)>,
    legacy_map: Option<FileRef>,
    label_provenance: LabelProvenance,
    local_cosmetics: Vec<Arc<ModPackage>>,
    vfx_quality: crate::settings::VfxQuality,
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
        let mission_locale = c.journal.mission.as_ref().and_then(|key| {
            let pkey = crate::settings::ProgressKey::new(
                &key.owner_id,
                &key.owner_version,
                key.owner_zip_sha256,
            )?;
            client
                .settings
                .campaign_progress
                .locale(&pkey)
                .map(str::to_owned)
        });
        let installed_candidates: Vec<(FileRef, String)> = i
            .maps
            .iter()
            .enumerate()
            .filter(|(idx, _)| {
                i.map_hashes.get(*idx).map(String::as_str) == Some(c.map.hash.as_str())
            })
            .map(|(_, (listing, entry))| (listing.file, map_label(entry.label.clone())))
            .collect();
        let legacy_map = review.legacy_map;
        let label_provenance = review.label_provenance.clone();
        let local_cosmetics = client.committed_local_cosmetics();
        let explicit = client.package.is_none() && c.loose_rules;
        Self {
            pack: client.active_pack(),
            target: client.generation.pack,
            mission_locale,
            installed_candidates,
            legacy_map,
            label_provenance,
            local_cosmetics,
            vfx_quality: client.settings.vfx_quality,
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
        // design: #631 R6 P1.1: Origin::Disputed and raw mission replays are strictly read-only.
        match self.opening {
            OpenAs::Load => {
                if !core.origin.is_loadable() || core.raw_source {
                    return Err(
                        "This recording is read-only and cannot be loaded for live play.".into(),
                    );
                }
            }
            OpenAs::Host => {
                if core.origin != Origin::Exact || core.raw_source {
                    return Err("Only a verified multiplayer save can start a room.".into());
                }
            }
            OpenAs::Watch => {}
        }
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
        // Preserve `file.core.map` verbatim (keeping hash sentinel intact for
        // `LabelProvenance::FingerprintOnly`), except for raw mission replays
        // where `Dependencies::prepare` resolved the direct owner `MapChoice`.
        if !(core.raw_source && core.requires_campaign()) {
            inputs.map = self.review.file.core.map.clone();
        }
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

        // design: #631 R2: campaign mission recordings bypass fallback map/layer
        // heuristics and resolve strictly from the verified owner ZIP.
        if let Some(mission_key) = core.journal.mission.clone() {
            return Box::pin(self.stage_mission(vfs, work, inputs, &mission_key)).await;
        }

        // Canonical map row resolution BEFORE `supplied`, separating byte
        // availability (`MapSource`) from biome identity (`map_label`, `decline_ambiguous_biome`).
        let pkg_maps: &[Arc<crate::game::install::LocalMap>] = package.map_or(&[][..], |p| &p.maps);
        let layout_match = inputs.layout.as_ref().filter(|m| m.hash == core.map.hash);
        let (
            mut installed_file,
            supplied_bytes,
            resolved_map_label,
            decline_ambiguous_biome,
            resolved_origin,
        ) = match &self.label_provenance {
            LabelProvenance::FingerprintOnly => {
                let inst = self
                    .legacy_map
                    .or_else(|| self.installed_candidates.first().map(|(f, _)| *f));
                let pkg = pkg_maps
                    .iter()
                    .enumerate()
                    .find(|(_, m)| m.hash == core.map.hash);
                let supplied = layout_match
                    .map(|m| m.bytes.clone())
                    .or_else(|| pkg.map(|(_, m)| m.bytes.clone()));
                let origin = if layout_match.is_some() {
                    MapOrigin::Generated
                } else if inst.is_some() {
                    MapOrigin::Installed { row: 0 }
                } else if let Some((idx, _)) = pkg {
                    MapOrigin::Packaged { index: idx }
                } else {
                    MapOrigin::Installed { row: 0 }
                };
                (inst, supplied, None, false, origin)
            }
            LabelProvenance::Explicit(target) => {
                if let Some(m) = layout_match {
                    (
                        None,
                        Some(m.bytes.clone()),
                        Some(target.clone()),
                        false,
                        MapOrigin::Generated,
                    )
                } else {
                    let pkg_exact = pkg_maps.iter().enumerate().find(|(_, m)| {
                        m.hash == core.map.hash
                            && map_label(m.entry.label.clone()).eq_ignore_ascii_case(target)
                    });
                    let inst_exact = self
                        .installed_candidates
                        .iter()
                        .enumerate()
                        .find(|(_, (_, lbl))| lbl.eq_ignore_ascii_case(target));
                    let inst = self
                        .legacy_map
                        .or_else(|| inst_exact.map(|(_, (f, _))| *f))
                        .or_else(|| self.installed_candidates.first().map(|(f, _)| *f));
                    let pkg_fallback = pkg_exact.or_else(|| {
                        pkg_maps
                            .iter()
                            .enumerate()
                            .find(|(_, m)| m.hash == core.map.hash)
                    });
                    let supplied = pkg_fallback.map(|(_, m)| m.bytes.clone());
                    let decline = pkg_exact.is_some() && inst_exact.is_some();
                    let origin = if let Some((idx, _)) = pkg_exact {
                        if inst.is_some() && inst_exact.is_some() {
                            MapOrigin::Installed { row: 0 }
                        } else {
                            MapOrigin::Packaged { index: idx }
                        }
                    } else if inst.is_some() {
                        MapOrigin::Installed { row: 0 }
                    } else if let Some((idx, _)) = pkg_fallback {
                        MapOrigin::Packaged { index: idx }
                    } else {
                        MapOrigin::Installed { row: 0 }
                    };
                    (inst, supplied, Some(target.clone()), decline, origin)
                }
            }
        };

        if installed_file.is_none()
            && supplied_bytes.is_none()
            && core.formats.is_none()
            && core.origin == Origin::Unverified
        {
            // A re-export keeps a digest instead of the tool's listing
            // number. Search beyond the lobby only on a legacy miss.
            glasnost_convert::find::find_maps_with(&vfs, |entry, bytes, _| {
                if installed_file.is_none() && content_hash(bytes) == core.map.hash {
                    installed_file = Some(entry.file);
                }
            })
            .await;
            work.pause().await?;
        }
        let source = || match (installed_file, supplied_bytes.as_ref()) {
            (Some(map), _) => Ok(MapSource::Installed(map)),
            (_, Some(bytes)) => Ok(MapSource::Generated(bytes.clone())),
            _ => Err(format!(
                "Missing map {}. Add its mod ZIP or choose the original game folder and reopen the file.",
                core.map.label
            )),
        };

        let (mut presentation, cosmetic_warnings) = layer_presentation_content(
            package,
            &self.local_cosmetics,
            self.target,
            self.vfx_quality,
            false,
        );
        for w in cosmetic_warnings {
            log::warn!("replay presentation cosmetic: {w}");
        }
        presentation.map_label = resolved_map_label.clone();
        presentation.decline_ambiguous_biome = decline_ambiguous_biome;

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
        let art_slice = if !presentation.art.as_slice().is_empty() {
            presentation.art.as_slice()
        } else {
            package.map_or(&[][..], |m| m.art.as_slice())
        };
        let presentation_ref = &presentation;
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
                        art: art_slice,
                        bind_base_sounds: true,
                        presentation: Some(presentation_ref),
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
        session.selected_map_label = resolved_map_label;
        session.selected_map_origin = Some(resolved_origin);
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
        session
            .play
            .game
            .validate_action_scripts()
            .map_err(|e| e.to_string())?;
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
            mission_plan: None,
        })))
    }

    async fn stage_mission(
        self,
        mut vfs: Vfs,
        work: &mut Work,
        mut inputs: Inputs,
        mission_key: &glasnost_sim::mission::MissionKey,
    ) -> Result<Finished, String> {
        let file = &self.review.file;
        let core = &file.core;
        let pkg = inputs.package.clone().ok_or_else(|| {
            "Campaign mission recordings require the original mod ZIPs.".to_owned()
        })?;
        if pkg.shared_inputs_digest() != mission_key.shared_inputs_digest {
            return Err("Staged campaign mod ZIPs disagree with the recorded input digest.".into());
        }
        let active = pkg
            .campaign_by_owner(&mission_key.owner_id)
            .ok_or_else(|| format!("Campaign owner '{}' is not present.", mission_key.owner_id))?;
        let mission = active
            .campaign
            .mission(&mission_key.mission_id)
            .ok_or_else(|| format!("Mission '{}' is not declared.", mission_key.mission_id))?;
        let (map_index, local_map, map_meta) = pkg
            .mission_map_with_meta(&mission_key.owner_id, &mission_key.map_name)
            .ok_or_else(|| {
                format!(
                    "Mission map '{}' is missing in owner ZIP.",
                    mission_key.map_name
                )
            })?;
        if map_meta.sha256() != mission_key.map_sha256 || local_map.hash != core.journal.map {
            return Err("Mission map digest disagrees with the recording.".into());
        }
        let is_coop = core.journal.setup.skirmish.network;
        let plan = build_mission_start_plan(
            pkg.clone(),
            &mission_key.owner_id,
            &mission_key.mission_id,
            core.journal.mod_options.clone(),
            self.mission_locale.as_deref(),
            is_coop,
            false,
        )?;
        if plan.key != *mission_key {
            return Err("Reconstructed mission key disagrees with the recording.".into());
        }

        let (mut presentation, cosmetic_warnings) = layer_presentation_content(
            Some(&pkg),
            &self.local_cosmetics,
            self.target,
            self.vfx_quality,
            false,
        );
        for w in cosmetic_warnings {
            log::warn!("mission replay presentation cosmetic: {w}");
        }
        presentation.selected_biome = local_map.biome.clone();
        presentation.map_label = Some(plan.map_label.clone());
        presentation.decline_ambiguous_biome = false;

        let subscribed = pkg.has_any_action_listener();
        let mut menu = Box::pin(crate::game::install::prepare_with_listener(
            &mut vfs,
            &pkg.rules,
            Some(subscribed),
        ))
        .await?;
        crate::game::strings::apply_country_names(&mut menu.setup, pkg.strings.as_ref());
        menu.setup.mod_ais = pkg.ai_names();
        work.pause().await?;
        let setup_rules = menu.setup.clone();
        let offered_countries = setup_rules.countries.clone();

        let mut room = None;
        let host_rules = if self.opening == OpenAs::Host {
            let roster = core.roster.as_ref().ok_or("Missing saved players.")?;
            if !roster.shared_scripts {
                return Err("Campaign saves require shared mission scripts.".into());
            }
            let lobby = crate::game::client::net::mission_room_lobby(
                &roster.setup,
                &setup_rules,
                &core.map,
            )?;
            room = Some((lobby, offered_countries.clone()));
            Some(crate::game::client::net::Rules::new(menu))
        } else {
            None
        };

        let make = |rules: &glasnost_sim::rules::SimRules| {
            let (opening, meta, key) = pkg.build_mission_opening(
                &mission_key.owner_id,
                &mission_key.mission_id,
                rules,
                &offered_countries,
            )?;
            if opening != plan.opening || meta != plan.meta || key != plan.key {
                return Err("Mission opening metadata disagrees with the recording.".into());
            }
            let original = &core.journal.setup;
            if let Some((lobby, countries)) = &room {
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
            // Reconstruct canonical GameSetup from the mission scenario using
            // real resolved SetupRules (never copying untrusted setup fields
            // from the recording) and require full exact equality.
            let (pinned, map_choice) = crate::game::client::campaign::build_mission_setup(
                &pkg,
                &mission_key.owner_id,
                &mission_key.mission_id,
                &setup_rules,
                core.journal.mod_options.clone(),
            )?;
            let lobby = if is_coop {
                crate::game::client::net::mission_room_lobby(&pinned, &setup_rules, &map_choice)?
            } else {
                let entries = [glasnost_ui::setup::MapEntry {
                    label: map_choice.label.clone(),
                    starts: map_choice.starts,
                }];
                pinned.mission_lobby(&setup_rules, &entries)?
            };
            let mut rebuilt = glasnost_ui::setup::game_setup(
                &lobby,
                rules,
                &offered_countries,
                original.seed,
                original.seed,
            )
            .map_err(|why| why.to_string())?;
            rebuilt.bases = false;
            if rebuilt != *original {
                return Err("The reconstructed mission setup differs from this recording.".into());
            }
            Ok(rebuilt)
        };

        let art_slice = if !presentation.art.as_slice().is_empty() {
            presentation.art.as_slice()
        } else {
            pkg.art.as_slice()
        };
        let hud_lookup =
            build_mission_hud_lookup(active.campaign, mission, self.mission_locale.as_deref());
        let launch = MissionLaunch {
            opening: &plan.opening,
            key: plan.key.clone(),
            meta: &plan.meta,
            programs: &plan.programs,
            mod_options: plan.mod_options.clone(),
            default_ai: plan.default_ai.as_ref(),
            named_ais: &plan.named_ais,
            hud_lookup: Some(hud_lookup),
        };
        let layers = if core.raw_source {
            glasnost_rules::layers::Layers {
                play_fixes: glasnost_ui::setup::FIXES_BY_DEFAULT,
            }
        } else {
            core.layers
        };
        let mut session = Box::new(
            Box::pin(Session::start_mission_with_content(
                &mut vfs,
                MapSource::Generated(local_map.bytes.clone()),
                &make,
                None,
                &self.cursor,
                self.palettes.map(|p| *p),
                self.blind,
                self.xbrz_upscale,
                false,
                layers,
                Content {
                    rules: &pkg.rules,
                    art: art_slice,
                    bind_base_sounds: true,
                    presentation: Some(&presentation),
                },
                launch,
            ))
            .await?,
        );
        session.selected_map_label = Some(plan.map_label.clone());
        session.selected_map_origin = Some(MapOrigin::MissionPackaged {
            owner_index: active.owner_zip_index,
            map_index,
        });
        work.check()?;
        core.check_start(&session.play.game)?;
        session.play.capture.refresh_start(&session.play.game);
        inputs.loose_rules = false;
        inputs.loose_ai = false;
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
            load_voices(&mut vfs, &self.speech, &session).await
        } else {
            SoundBank::new()
        };
        let mission_plan = (self.opening == OpenAs::Load && !is_coop).then_some(plan);
        Ok(Finished::Opened(Box::new(Staged {
            session,
            inputs,
            voices,
            opening: self.opening,
            rebuild,
            host_rules,
            mission_plan,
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
                    let legacy = if file.core.origin == Origin::Unverified
                        && file.core.formats.is_none()
                        && !file.core.requires_campaign()
                    {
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
                Task::StartMission(job) => {
                    let ticket = job.ticket;
                    let net_start = job.net_start;
                    match Box::pin(run_mission_start(*job, mount()?, &mut work)).await {
                        Ok(started) => Finished::MissionStarted(Box::new(started)),
                        Err(why) => Finished::MissionStartFailed(ticket, net_start, why),
                    }
                }
            })
        }
        .await;
        Box::new(MatchResult { ticket, result })
    }
}

async fn run_mission_start(
    job: MissionStartJob,
    mut vfs: Vfs,
    work: &mut Work,
) -> Result<MissionStarted, String> {
    work.check()?;
    let make = |rules: &glasnost_sim::rules::SimRules| {
        let (opening, meta, key) = job.plan.package.build_mission_opening(
            &job.plan.owner_id,
            &job.plan.mission_id,
            rules,
            &job.offered,
        )?;
        if opening != job.plan.opening || meta != job.plan.meta || key != job.plan.key {
            return Err("Mission opening metadata disagrees with the prepared launch plan.".into());
        }
        let mut setup =
            glasnost_ui::setup::game_setup(&job.lobby, rules, &job.offered, job.seed, job.seed)
                .map_err(|e| e.to_string())?;
        setup.bases = false;
        Ok(setup)
    };
    let art_slice = if !job.presentation.art.as_slice().is_empty() {
        job.presentation.art.as_slice()
    } else {
        job.plan.package.art.as_slice()
    };
    let launch = MissionLaunch {
        opening: &job.plan.opening,
        key: job.plan.key.clone(),
        meta: &job.plan.meta,
        programs: &job.plan.programs,
        mod_options: job.plan.mod_options.clone(),
        default_ai: job.plan.default_ai.as_ref(),
        named_ais: &job.plan.named_ais,
        hud_lookup: Some(job.plan.hud_lookup.clone()),
    };
    let session = Box::pin(Session::start_mission_with_content(
        &mut vfs,
        job.file,
        &make,
        job.local,
        &job.cursor,
        job.palettes.map(|p| *p),
        job.colour_blind,
        job.xbrz_upscale,
        false,
        job.lobby.layers,
        Content {
            rules: &job.rule_files,
            art: art_slice,
            bind_base_sounds: false,
            presentation: Some(&job.presentation),
        },
        launch,
    ))
    .await?;
    work.check()?;
    let voices = Box::pin(load_voices(&mut vfs, &job.speech, &session)).await;
    Ok(MissionStarted {
        ticket: job.ticket,
        net_start: job.net_start,
        plan: job.plan,
        session: Box::new(session),
        voices,
    })
}
