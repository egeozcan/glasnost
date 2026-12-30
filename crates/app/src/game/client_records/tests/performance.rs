//! Run with --release --ignored --nocapture. Only correctness and work
//! bounds are assertions. Machine-dependent timings are observations.

use super::*;
use crate::game::{capture::Index, recording::Seek};
use glasnost_sim::{orders::Order, world::HouseId};
use std::time::Instant;

fn measure<T>(name: &str, samples: usize, mut run: impl FnMut() -> T) -> T {
    let mut times = Vec::new();
    let mut value = None;
    for _ in 0..samples {
        let start = Instant::now();
        let v = run();
        times.push(start.elapsed());
        value = Some(v);
    }
    times.sort();
    println!(
        "{name} (median of {samples}) {:.2?}, range {:.2?} to {:.2?}",
        times[samples / 2],
        times[0],
        times[samples - 1]
    );
    value.unwrap()
}

fn run_to(c: &mut Client, end: i32) {
    let session = c.session.as_mut().unwrap();
    let g = &mut session.play.game;
    while g.replay().ticks < end {
        let i = g.replay().ticks;
        assert!(g.outcome().is_none(), "game ended at {i}");
        if i >= 100 && i % 10 == 0 {
            assert!(g.issue(HouseId(0), Order::Cheer), "input refused at {i}");
        }
        g.step();
        g.world.effects.clear();
        session.play.capture.after_tick(g);
    }
}

fn save(c: &Client, kind: Kind) -> Bytes {
    let inputs = c.files.active.as_ref().unwrap();
    let s = c.session.as_ref().unwrap();
    let data: Bytes = measure(&format!("{kind:?} capture + encode"), 5, || {
        let f = MatchFile::capture(
            &s.play.game,
            &s.play.capture,
            inputs,
            kind,
            View::default(),
            s.speed,
        );
        f.encode(true, false).unwrap()
    })
    .into();
    let file = measure("parse + verify sections", 5, || {
        MatchFile::decode(data.clone()).unwrap()
    });
    let points = file.index.points();
    let ticks = file.core.journal.ticks;
    let mut gap = 0;
    let mut prev = 0;
    for t in points.iter().map(|p| p.ticks_run).chain([ticks]) {
        gap = gap.max(t - prev);
        prev = t;
    }
    println!(
        "{ticks} ticks, {} orders, {} bytes, {} checkpoints, max gap {gap}",
        file.core.journal.orders.len(),
        data.len(),
        points.len()
    );
    assert!(
        points.len() <= Index::COUNT
            && points.iter().map(|p| p.bytes.len()).sum::<usize>() <= Index::BYTES
    );
    if let Some(dir) = std::env::var_os("GLASNOST_MATCH_SCREENS") {
        std::fs::write(
            std::path::Path::new(&dir).join(format!("long.{}", kind.extension())),
            &data,
        )
        .unwrap();
    }
    if kind == Kind::Save {
        let g = measure("restore + verify snapshot", 5, || {
            file.restore(&s.play.game).unwrap()
        });
        assert_eq!(g.state_hash(), s.play.game.state_hash());
    }
    data
}

fn jump(c: &mut Client, target: i32) -> i32 {
    let v = c.files.viewer.as_mut().unwrap();
    let s = c.session.as_mut().unwrap();
    v.seek_to(&s.play.game, target).unwrap();
    let n = target - v.seek.as_ref().unwrap().progress().0;
    while v.seek.is_some() {
        v.update(s, 0).unwrap();
    }
    assert_eq!(s.play.game.replay().ticks, target);
    n
}

#[test]
#[ignore = "release performance probe, requires GLASNOST_FREE_PACK"]
fn indexed_seeking_across_a_reload() {
    on_stack(|| {
        let mut c = player(true);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/mods/Signal-Reach.zip");
        c.select_mod(ModChoice::File(path));
        settle(&mut c);
        assert!(c.active_mod().is_some());
        // A second ZIP supplies a defensive AI that constructs a base
        // without ending the long timing sample by overrunning the player.
        use crate::game::mod_package::{ModPackage, tests::zip};
        let script = br#"
            memory.decisions = (memory.decisions or 0) + 1
            local yard
            for _,u in ipairs(game.own) do
                if u.role == "mcv" and u.resting then order.deploy(u) end
                if u.role == "yard" then yard = u end
            end
            if yard and #game.own < 12 then
                for _,item in ipairs(game.icons) do
                    if item.kind == "building" then
                        if item.ready then order.place_near(item, yard)
                        elseif item.available and game.credits >= item.price then order.build(item) end
                        break
                    end
                end
            end"#;
        let archive = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Sentinel","ai":"test.lua"}"#,
            ),
            ("test.lua", script),
        ]);
        let mut library = c.library.clone();
        library
            .add(Arc::new(ModPackage::parse(&archive).unwrap()))
            .unwrap();
        c.open_mod_manager(library);
        c.apply_mods();
        settle(&mut c);
        c.menu_press(MenuHit::Skirmish);
        c.update(0);
        c.next_seed = 193;
        c.setup_press(SetupHit::Start_);
        settle(&mut c);
        let setup = &c.session.as_ref().unwrap().play.game.replay().setup;
        assert!(setup.houses[1].ai);
        assert!(setup.ai.iter().any(|a| a.script == glasnost_ai::lua::ID));
        println!(
            "seed {}, {} ms/tick",
            setup.seed,
            crate::game::recording::period_ms(setup)
        );
        const MIDDLE: i32 = 6000;
        const END: i32 = 12000;
        const EARLY: i32 = 4813;
        run_to(&mut c, EARLY);
        let early = c.session.as_ref().unwrap().play.game.state_hash();
        run_to(&mut c, MIDDLE);
        panel(&mut c);
        let data = save(&c, Kind::Save);
        let hash = c.session.as_ref().unwrap().play.game.state_hash();
        drop(c);
        let mut c = player(true);
        panel(&mut c);
        read(&mut c, data);
        measure("prepare mod, map, restore and show Options", 1, || {
            hit(&mut c, Hit::Load)
        });
        assert_eq!(hash, c.session.as_ref().unwrap().play.game.state_hash());
        run_to(&mut c, END);
        assert_eq!(
            c.session.as_ref().unwrap().play.game.lua_faults().count(),
            0
        );
        let data = save(&c, Kind::Replay);
        let hash = c.session.as_ref().unwrap().play.game.state_hash();
        drop(c);
        let mut c = player(true);
        panel(&mut c);
        read(&mut c, data);
        measure("prepare mod, map and viewer", 1, || hit(&mut c, Hit::Watch));
        let v = c.files.viewer.as_ref().unwrap();
        let prior = v
            .file
            .index
            .points()
            .iter()
            .rev()
            .find(|p| p.ticks_run <= EARLY)
            .unwrap()
            .ticks_run;
        let linear = measure("rebuild to end from tick 0", 1, || {
            let r = &v.file.core.journal;
            let mut seek = Seek::rebuild(&c.session.as_ref().unwrap().play.game, r).unwrap();
            while !seek.advance(r).unwrap() {}
            seek.game.state_hash()
        });
        assert_eq!(linear, hash);
        let forward = measure("cold forward to end", 1, || jump(&mut c, END));
        assert_eq!(hash, c.session.as_ref().unwrap().play.game.state_hash());
        let back = measure("cold backward across save", 1, || jump(&mut c, EARLY));
        assert_eq!(back, EARLY - prior);
        assert_eq!(early, c.session.as_ref().unwrap().play.game.state_hash());
        println!("simulated {forward} and {back} intervening ticks");
        measure("warm forward and back pair", 5, || {
            assert_eq!(jump(&mut c, prior), 0);
            assert_eq!(jump(&mut c, EARLY), 0);
        });
        measure("one step forward, one step back", 5, || {
            let s = c.session.as_mut().unwrap();
            c.files.viewer.as_mut().unwrap().step_forward(s).unwrap();
            assert_eq!(s.play.game.replay().ticks, EARLY + 1);
            assert_eq!(jump(&mut c, EARLY), 0);
        });
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            println!(
                "{}",
                status
                    .lines()
                    .find(|s| s.starts_with("VmHWM"))
                    .unwrap_or_default()
            );
        }
    });
}
