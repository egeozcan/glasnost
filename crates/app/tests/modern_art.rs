//! Optional end-to-end check on our generated free pack and the same
//! folder plus the modern_art example. See docs/art-packs.md.

#![cfg(not(target_arch = "wasm32"))]

use glasnost_ai::game::Game;
use glasnost_app::game::bench::{BenchOptions, start_headless};
use glasnost_app::game::session::Session;
use glasnost_net::start::StartInfo;
use glasnost_render::projection::project_lifted;
use glasnost_sim::save::Replay;
use glasnost_ui::geom::Scale;

fn start(var: &str) -> (Session, StartInfo) {
    let path = std::env::var(var).expect("set the two generated pack paths");
    let opts = BenchOptions::parse("map=0,seed=4242,players=2").unwrap();
    let (client, hash) = start_headless(opts, &path).expect("free pack");
    let mut session = client.session.unwrap();
    assert!(
        !session
            .loaded
            .map_warnings
            .iter()
            .any(|w| w.contains("glasnost-art"))
    );
    let game = &session.play.game;
    let start = StartInfo::new(
        "test",
        &game.world.rules().hash,
        &hash,
        &game.replay().setup,
        Default::default(),
    );
    let size = (1024, 640);
    session.resize(size, Scale::one(size));
    (session, start)
}

#[test]
#[ignore = "uses the generated free pack and the documented example"]
fn optional_art_changes_pixels_but_not_saves_replays_or_multiplayer_state() {
    // Same headroom as the native loader for debug import/map building.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(compare)
        .unwrap()
        .join()
        .unwrap();
}

fn compare() {
    let (mut original, a) = start("GLASNOST_FREE_PACK");
    let (mut custom, b) = start("GLASNOST_MODERN_PACK");
    assert_eq!(a.mismatch(&b), None);
    for s in [&mut original, &mut custom] {
        let w = s.play.world();
        let car = w
            .objects
            .values()
            .find(|o| {
                o.on_map
                    && w.rules()
                        .unit(o.kind, o.type_index)
                        .is_some_and(|ty| ty.name == "VCBEETLE")
            })
            .unwrap();
        s.set_centre(project_lifted(car.pos.x, car.pos.y, car.pos.z));
    }
    for i in 1..=90 {
        original.step();
        custom.step();
        if i % 30 == 0 {
            assert_eq!(
                original.play.game.state_hash(),
                custom.play.game.state_hash()
            );
        }
    }
    let count = |s: &Session| {
        s.scene()
            .items
            .iter()
            .filter(|i| s.scene().is_rgba(i.image))
            .count()
    };
    assert_eq!(count(&original), 0);
    assert!(count(&custom) >= 3);
    assert!(original.map_rgba() != custom.map_rgba());
    let game = &original.play.game;
    let other = &custom.play.game;
    assert!(game.save() == other.save());
    assert!(game.replay().to_bytes() == other.replay().to_bytes());
    for (from, to) in [(&original, &custom), (&custom, &original)] {
        let world = to.play.world();
        let rules = world.rules.clone().unwrap();
        let catalogue = world.catalogue.clone().unwrap();
        let restored =
            Game::load(&from.play.game.save(), rules.clone(), catalogue.clone()).unwrap();
        let replay = Replay::from_bytes(&from.play.game.replay().to_bytes()).unwrap();
        let played = Game::run_replay(&replay, rules, &to.loaded.map, catalogue, |_| {}).unwrap();
        assert_eq!(restored.state_hash(), to.play.game.state_hash());
        assert_eq!(played.state_hash(), to.play.game.state_hash());
    }
}
