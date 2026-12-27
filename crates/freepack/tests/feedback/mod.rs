//! Unit feedback through the same rules, bank and mixer as a match.

use super::support::{self, PLAYER, SIZE};
use glasnost_audio::{
    Audio, bank, catalog::SoundCatalog, mixer::View, names::SoundNames, output::NullOutput,
};
use glasnost_sim::{
    rng::Rng,
    rules::{Kind, SimRules},
    targeting::{self, ClickOn, KeyCommand},
    testkit::{mid, spawn},
    world::World,
};
use glasnost_vfs::{Vfs, theater::Theater};
use std::collections::BTreeSet;
use std::sync::Arc;

const RATE: usize = 22050;

fn document(vfs: &Vfs, name: &str) -> glasnost_ini::Document {
    let source = pollster::block_on(glasnost_convert::inputs::read(vfs, name)).unwrap();
    glasnost_ini::Document::parse(&source.bytes, Default::default(), &mut Vec::new())
}

fn game() -> (World, Audio) {
    let game = super::imported(Theater::Temperate);
    let rules = glasnost_rules::resolve_ruleset(Some((game.tree, game.provenance)), &[]).unwrap();
    let w = support::arena(Arc::new(SimRules::new(
        &rules.ruleset,
        &rules.sim_rules_hash,
    )));
    let q = w.rules().quirks;
    let mut a = Audio::new(Box::new(NullOutput::new(RATE as u32, "test")));
    a.set_quirks(q);
    a.set_names(SoundNames::from_ruleset(&rules.ruleset));
    let vfs = super::mount();
    a.set_catalog(SoundCatalog::from_ini(
        &document(&vfs, "soundmd.ini"),
        q.default_sound_priority_ignored,
        q.full_volume_16383,
    ));
    a.set_bank(pollster::block_on(bank::discover(&vfs)).0);
    a.start(&w, Some(PLAYER));
    a.set_view(View {
        origin: (0, 0),
        size: (800, 600),
        project: |_, _, _| (400, 300),
    });
    (w, a)
}

fn render(a: &mut Audio, ms: usize) -> Vec<i16> {
    let mut out = vec![0; 2 * (RATE * ms / 1000)];
    a.mixer_mut().render(&mut out);
    out
}

fn peak(samples: &[i16]) -> u16 {
    samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

fn rms(samples: &[i16]) -> f64 {
    let power = samples.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
    (power / samples.len() as f64).sqrt()
}

/// Include the pack's volume setting. At the centre of the screen and
/// with the effects slider at full, either channel gives the same gain.
// spec: S-0701 F3 and F4
fn centre_gain(level: i32) -> f64 {
    let (left, _) = glasnost_audio::mixer::gains(level, glasnost_audio::catalog::FULL / 2);
    left as f64 / 65536.0
}

fn check_level(samples: &[i16], name: &str, gain: f64, range: std::ops::RangeInclusive<f64>) {
    // A DC offset inflates RMS without making the clip any louder.
    let dc = samples.iter().map(|&s| i64::from(s)).sum::<i64>() / samples.len() as i64;
    assert!(dc.abs() < 512, "{name} DC offset {dc}");
    let level = gain * rms(samples);
    assert!(range.contains(&level), "{name} level {level}");
    assert!(peak(samples) < 32767, "{name} clips");
}

// spec: S-0701 claims 8 and 19 (one screen sound per command)
#[test]
fn keyboard_commands_have_distinct_short_cues() {
    let (_, mut a) = game();
    let mut rng = Rng::new(7);
    let mut heard = BTreeSet::new();
    let mut levels = Vec::new();
    for (i, cmd) in [KeyCommand::Guard, KeyCommand::Stop, KeyCommand::Scatter]
        .into_iter()
        .enumerate()
    {
        a.key(cmd);
        a.service(i as i64 * 300, &mut rng);
        let out = render(&mut a, 300);
        assert!(
            peak(&out[..RATE / 50]) > 2000,
            "{cmd:?} did not sound promptly"
        );
        assert_eq!(a.mixer().alive(), 0, "{cmd:?} ran long");
        levels.push(rms(&out));
        assert!(heard.insert(out), "{cmd:?} repeated another command");
    }
    let low = levels.iter().copied().reduce(f64::min).unwrap();
    let high = levels.iter().copied().reduce(f64::max).unwrap();
    assert!(high < 1.25 * low, "uneven command levels {levels:?}");
}

/// Check the actual compressed loop boundaries. A long sample can keep
/// playing after the unit stops, even after it has left the grace period.
// spec: S-0701 claims 6, 8, 14 and 23
#[test]
fn movement_is_local_quiet_and_releases_promptly() {
    let (w, mut a) = game();
    let r = w.rules();
    // The Trike has wheels and the Kite has ducted fans. Neither uses
    // the same drive as its side's heavier vehicle or strike aircraft.
    let drive = |kind, name: &str| {
        let i = r.index_of(kind, name).unwrap();
        &a.names().of_type(kind, i).unwrap().move_sound
    };
    assert_ne!(
        drive(Kind::Vehicle, "KIRIVET"),
        drive(Kind::Vehicle, "KIANVIL")
    );
    assert_ne!(
        drive(Kind::Vehicle, "MEKITE"),
        drive(Kind::Aircraft, "MESWIFT")
    );
    let mut motion = BTreeSet::new();
    for unit in r.infantry.iter().chain(&r.vehicles).chain(&r.aircraft) {
        let name = &unit.name;
        let i = r.index_of(unit.kind, name).unwrap();
        let sounds = a.names().of_type(unit.kind, i).unwrap();
        assert!(!sounds.move_sound.is_empty(), "{name} moves silently");
        if unit.turret {
            assert!(sounds.turret_rotate.is_some(), "{name} turns silently");
        }
        motion.extend(
            sounds
                .move_sound
                .iter()
                .chain(&sounds.turret_rotate)
                .cloned(),
        );
    }
    for name in motion {
        let id = a.catalog().resolve(&name).unwrap();
        let sound = a.prepare(id).unwrap();
        let e = &sound.entry;
        assert!(
            e.control.looped && e.placement.shroud && !e.placement.global,
            "{name}"
        );
        assert!(e.control.random && sound.clips.len() >= 2, "{name}");
        assert!((1..=3).contains(&e.limit), "{name}");
        let mut takes = BTreeSet::new();
        for clip in sound.clips {
            let s = &clip.samples;
            assert!(s.len() <= RATE * 3 / 4, "{name} rings on too long");
            assert!(
                peak(&s[..2]) < 500 && peak(&s[s.len() - 2..]) < 500,
                "click at {name} join"
            );
            check_level(s, &name, centre_gain(e.level), 500.0..=900.0);
            assert!(takes.insert(clip.samples.clone()), "{name} repeats a take");
        }
    }
}

// spec: S-0701 claims 8, 16 to 18 and 23 (movement limits and one group response)
#[test]
fn squad_shares_footsteps_and_answers_an_order_once() {
    let (mut w, mut a) = game();
    let mut rng = Rng::new(1);
    let mut squad = Vec::new();
    for x in -2..=2 {
        for y in -2..=2 {
            squad.push(spawn(
                &mut w,
                Kind::Infantry,
                "MEWARD",
                0,
                mid(SIZE, x, y),
                0,
            ));
        }
    }
    let pos = w.obj(squad[0]).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut w, PLAYER, pos, 10);
    a.tick(&w, &[], &mut rng);
    for &id in &squad {
        w.obj_mut(id).unwrap().pos.x += 8;
    }
    a.tick(&w, &[], &mut rng);
    a.service(0, &mut rng);
    let second = render(&mut a, 1000);
    assert!(peak(&second[RATE..]) > 500, "no footsteps");
    assert_eq!(playing(&a), ["MovBoot", "MovBoot"]);

    let goal = ClickOn::Cell(mid(SIZE, 5, 4));
    let click = targeting::click(&w, PLAYER, &squad, goal, Default::default());
    a.ordered(&w, &squad, &click, &mut rng);
    a.tick(&w, &[], &mut rng);
    a.service(1000, &mut rng);
    let replies = playing(&a)
        .into_iter()
        .filter(|&n| n == "MEWARDMov")
        .count();
    assert_eq!(replies, 1);
    assert!(peak(&render(&mut a, 1000)) < 32767);
    for _ in 0..4 {
        a.tick(&w, &[], &mut rng);
    }
    render(&mut a, 1000);
    assert_eq!(a.mixer().alive(), 0);
}

/// Responses share a slot. Long silent lead-ins or lingering reverb can
/// keep a move or attack waiting behind the selection.
// spec: S-0701 claims 14 and 16 to 18
#[test]
fn each_unit_has_prompt_balanced_responses() {
    let (w, mut a) = game();
    let r = w.rules();
    let mut heard = BTreeSet::new();
    for unit in r.infantry.iter().chain(&r.vehicles).chain(&r.aircraft) {
        let name = &unit.name;
        if name.starts_with("CV") {
            continue;
        }
        let i = r.index_of(unit.kind, name).unwrap();
        let t = a.names().of_type(unit.kind, i).unwrap().clone();
        let lists = [
            &t.voice_select,
            &t.voice_move,
            &t.voice_attack,
            &t.voice_special_attack,
        ];
        assert!(
            lists.iter().all(|l| !l.is_empty()),
            "missing response for {name}"
        );
        let yard = glasnost_sim::econ::deploy::deploys_into(&w, unit.kind, i);
        let deploy = unit.deployer || unit.passengers > 0 || yard.is_some();
        let air = unit.secondary.is_some() && !unit.deployer;
        assert_eq!(t.voice_secondary_attack, t.voice_secondary_elite_attack);
        let orders = [
            ("enter", true, t.voice_enter),
            ("capture", unit.engineer, t.voice_capture),
            ("harvest", unit.harvester, t.voice_harvest),
            ("deploy", deploy, t.voice_deploy),
            ("undeploy", unit.deployer, t.voice_undeploy),
            ("secondary attack", air, t.voice_secondary_attack),
        ];
        for (action, needed, response) in &orders {
            assert!(!needed || response.is_some(), "{name} lacks {action}");
        }
        let specials = orders.iter().filter_map(|(_, _, voice)| voice.as_ref());
        for entry in lists.into_iter().flatten().chain(specials) {
            let id = a.catalog().resolve(entry).unwrap();
            let sound = a.prepare(id).unwrap();
            assert!(
                sound.entry.control.random && sound.clips.len() >= 2,
                "{entry}"
            );
            for clip in sound.clips {
                let s = &clip.samples;
                assert!(peak(&s[..RATE / 100]) > 2000, "slow start to {entry}");
                assert!(s.len() <= RATE, "long reply {entry}");
                assert!(
                    peak(&s[s.len() - RATE / 200..]) < 500,
                    "cut tail in {entry}"
                );
                check_level(s, entry, centre_gain(sound.entry.level), 3200.0..=4200.0);
                assert!(heard.insert(clip.samples.clone()), "duplicate take {entry}");
            }
        }
    }
}

fn playing(a: &Audio) -> Vec<&str> {
    a.mixer()
        .channel_entries()
        .into_iter()
        .flatten()
        .map(|id| a.catalog().entry(id).name.as_str())
        .collect()
}

/// Order a move before the unit finishes answering the selection. Only
/// the first reply plays at first, and the next tick after it ends gives
/// the move response without requiring a second click.
// spec: S-0701 claims 16 to 18, S-0214 claim 14
#[test]
fn selection_then_move_then_attack() {
    let (mut w, mut a) = game();
    let mut rng = Rng::new(1);
    let id = spawn(&mut w, Kind::Infantry, "MEWARD", 0, mid(SIZE, 0, 0), 0);
    let enemy = spawn(&mut w, Kind::Infantry, "KISTOKE", 1, mid(SIZE, 3, 0), 0);
    let pos = w.obj(id).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut w, PLAYER, pos, 6);
    a.selected(&w, id, &mut rng);
    a.tick(&w, &[], &mut rng);
    a.service(0, &mut rng);
    assert_eq!(playing(&a), ["MEWARDSel"]);
    let start = render(&mut a, 100);
    assert!(peak(&start[..RATE / 50]) > 1000);

    let click = |on| targeting::click(&w, PLAYER, &[id], on, Default::default());
    let go = click(ClickOn::Cell(mid(SIZE, 1, 2)));
    a.ordered(&w, &[id], &go, &mut rng);
    a.tick(&w, &[], &mut rng);
    a.service(100, &mut rng);
    assert_eq!(playing(&a), ["MEWARDSel"]);
    render(&mut a, 900);
    a.tick(&w, &[], &mut rng);
    a.service(1000, &mut rng);
    assert_eq!(playing(&a), ["MEWARDMov"]);
    assert!(peak(&render(&mut a, 1000)) > 2000);

    let fire = click(ClickOn::Object(enemy));
    a.ordered(&w, &[id], &fire, &mut rng);
    a.tick(&w, &[], &mut rng);
    a.service(2000, &mut rng);
    assert_eq!(playing(&a), ["MEWARDAtt"]);
    assert!(peak(&render(&mut a, 1000)) > 2000);
}

// spec: S-0701 claim 18 and F6, S-0214 claim 14
#[test]
fn orders_for_specialists_reach_their_own_responses() {
    let (mut w, mut a) = game();
    let mut rng = Rng::new(1);
    let miner = spawn(&mut w, Kind::Vehicle, "KIHAUL", 0, mid(SIZE, 0, 0), 0);
    let wright = spawn(&mut w, Kind::Infantry, "MEWRIGHT", 0, mid(SIZE, -2, 0), 0);
    let yard = spawn(&mut w, Kind::Building, "KIYARD", 1, mid(SIZE, -4, -4), 0);
    let ship = spawn(&mut w, Kind::Vehicle, "MEBARGE", 0, mid(SIZE, 4, 0), 0);
    let cantor = spawn(&mut w, Kind::Infantry, "VCCANTOR", 0, mid(SIZE, 0, 4), 0);
    let ore = mid(SIZE, 1, 2);
    glasnost_sim::econ::resource::add_resource_cell(&mut w, ore, 0, 5);
    let pos = w.obj(miner).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut w, PLAYER, pos, 10);
    for (i, (actor, target, entry)) in [
        (miner, ClickOn::Cell(ore), "KIHAULHar"),
        (wright, ClickOn::Object(yard), "MEWRIGHTCap"),
        (wright, ClickOn::Object(ship), "MEWRIGHTEnt"),
        (cantor, ClickOn::Object(cantor), "VCCANTORDep"),
    ]
    .into_iter()
    .enumerate()
    {
        let click = targeting::click(&w, PLAYER, &[actor], target, Default::default());
        a.ordered(&w, &[actor], &click, &mut rng);
        a.tick(&w, &[], &mut rng);
        a.service(i as i64 * 1000, &mut rng);
        assert_eq!(playing(&a), [entry], "{click:?}");
        let out = render(&mut a, 1000);
        assert!(peak(&out) > 2000);
    }
}

// spec: S-0415 claims 6 and 9, S-0701 claims 19 and 23
#[test]
fn construction_vehicles_unfold_and_pack_up_at_the_yard() {
    use glasnost_sim::{
        combat::effects::{Effect, Sound},
        econ::{TypeRef, deploy},
        world::Pos,
    };
    let (mut w, mut a) = game();
    let mut rng = Rng::new(1);
    let pos = Pos::centre(mid(SIZE, 0, 0), 0);
    glasnost_sim::econ::shroud::area_reveal(&mut w, PLAYER, pos, 4);
    let mut at = 0;
    for name in ["MEFOUND", "KIWORKS", "VCMOTHER"] {
        let v = w.rules().index_of(Kind::Vehicle, name).unwrap();
        let yard = deploy::deploys_into(&w, Kind::Vehicle, v).unwrap();
        let mut heard = BTreeSet::new();
        for (sound, kind, index) in [
            (Sound::Deploy, Kind::Vehicle, v),
            (Sound::Packup, Kind::Building, yard),
        ] {
            let effect = Effect::Sound {
                house: Some(PLAYER),
                pos: Some(pos),
                of: Some(TypeRef { kind, index }),
                sound,
            };
            a.tick(&w, &[effect], &mut rng);
            a.service(at, &mut rng);
            let out = render(&mut a, 1000);
            assert!(peak(&out) > 2000, "{name} silent for {sound:?}");
            assert!(
                heard.insert(out),
                "{name} sounds the same in both directions"
            );
            at += 1000;
        }
    }
}

/// Command announcements like a rally point or a refused deployment use
/// separate WAV files, loaded for the local side when a match starts.
// spec: S-0701 claims 26 and 34
#[test]
fn all_three_announcers_can_be_heard() {
    use glasnost_audio::{bank::SoundBank, speech::SpeechCatalog};

    let (_, mut a) = game();
    let vfs = super::mount();
    let lines = SpeechCatalog::from_ini(&document(&vfs, "evamd.ini"));
    let mut voices = SoundBank::new();
    for side in 0..3 {
        let names = lines.files(side);
        assert_eq!(names.len(), glasnost_freepack::text::NEWS.len());
        for name in names {
            let file = pollster::block_on(glasnost_convert::inputs::read(&vfs, &name))
                .unwrap_or_else(|| panic!("missing announcement {name}"));
            assert!(voices.add_file_bytes(&name, &file.bytes), "{name}");
            let clip = voices.clip(&name).unwrap();
            check_level(&clip.samples, &name, 1.0, 4000.0..=5200.0);
        }
    }
    a.set_speech(lines);
    a.set_voices(voices);
    a.cue(glasnost_audio::UiCue::RallySet);
    a.service(0, &mut Rng::new(1));
    let out = render(&mut a, 1000);
    assert!(peak(&out) > 2000, "missing rally point confirmation");
}
