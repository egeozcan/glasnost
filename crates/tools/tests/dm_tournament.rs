//! The Deathmatch tournament on the synthetic fixture: the same options give
//! the same report however many threads ran, the report lands in the output
//! folder, and each game's replay plays the game again to the same hash.

use glasnost_ai::game::Game;
use glasnost_sim::save::Replay;
use glasnost_tools::dm_tournament::{self, Options};

fn options(threads: usize, out: &std::path::Path) -> Options {
    let words = [
        "seats=2".to_owned(),
        "entrants=baseline,plan".to_owned(),
        "seeds=1".to_owned(),
        "rotations=all".to_owned(),
        format!("threads={threads}"),
        format!("out={}", out.display()),
    ];
    Options::parse(&words).expect("options")
}

#[test]
fn the_same_options_give_the_same_report_and_replays_play_again() {
    let dir = std::env::temp_dir().join(format!("glasnost-dm-tournament-{}", std::process::id()));
    let one = dm_tournament::run(&options(1, &dir.join("one")), None).expect("runs");
    let two = dm_tournament::run(&options(2, &dir.join("two")), None).expect("runs");
    assert_eq!(one, two);
    assert!(one.contains("baseline") && one.contains("plan"), "{one}");
    assert!(one.contains("(0 failed)"), "{one}");
    let written = std::fs::read_to_string(dir.join("one").join("report.txt")).expect("report");
    assert_eq!(written, one);

    let o = options(1, &dir);
    let jobs = dm_tournament::jobs(&o, 1);
    // Two seats, every rotation: each plan plays from each start.
    assert_eq!(jobs.len(), 2);
    let g = dm_tournament::fixture_ground();
    for job in jobs {
        let played = dm_tournament::play(&o, &g, job).expect("plays");
        assert!(one.contains(&played.hash), "{one}");
        let replay = Replay::from_bytes(&played.replay).expect("reads");
        let again = Game::run_replay(&replay, g.rules.clone(), &g.map, g.tiles.clone(), |_| {})
            .expect("replays");
        assert_eq!(&again.state_hash()[..16], played.hash);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
