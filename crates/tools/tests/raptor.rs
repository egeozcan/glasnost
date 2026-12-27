//! Opt-in playing-strength test on a generated free pack. See
//! docs/dev/ai-scripts.md for the command and the scoring convention.

use std::path::Path;

use glasnost_sim::save::Replay;
use glasnost_sim::world::AiSeat;
use glasnost_tools::ai_tournament::{self, GameResult, Options};

#[test]
#[ignore = "plays every free-pack country pairing on every map in GLASNOST_FREEPACK_DIR"]
fn raptor_wins_nine_in_ten_with_each_country() {
    let dir = std::env::var("GLASNOST_FREEPACK_DIR")
        .expect("set GLASNOST_FREEPACK_DIR to a generated free pack");
    let maps = pollster::block_on(async {
        let vfs = glasnost_tools::local_lane::mount(Path::new(&dir))
            .await
            .unwrap();
        glasnost_convert::find::find_maps(&vfs).await.len()
    });
    assert!(maps > 0);
    let mut grounds: Vec<_> = (0..maps)
        .map(|i| ai_tournament::replay_ground(&format!("install map {i}"), Some(&dir)).unwrap())
        .collect();
    let countries = [
        "Averne",
        "Solhavn",
        "Tirenne",
        "Brightwater",
        "Dravik",
        "Morrowgate",
        "Cinderholt",
        "Lithe",
        "Vesper",
        "Umbrel",
    ]
    .map(String::from);
    for g in &grounds {
        assert!(
            g.rules.country_names.starts_with(&countries),
            "expected the free pack"
        );
    }

    let options = Options {
        game: "install".into(),
        entrants: vec![
            ai_tournament::parse_entrant("raptor:normal").unwrap(),
            AiSeat::DEFAULT,
        ],
        seeds: vec![101],
        // The free pack's MultiplayerDialogSettings.UnitCount.
        units: 4,
        threads: std::thread::available_parallelism().map_or(1, usize::from),
        ..Options::default()
    };
    let jobs = ai_tournament::jobs(&options, maps);
    let mut record = vec![(0, 0); countries.len()];
    for (a, first) in countries.iter().enumerate() {
        for (b, second) in countries.iter().enumerate().skip(a) {
            for g in &mut grounds {
                g.countries = [first.clone(), second.clone()];
            }
            // The tournament balances house, start and country across
            // four games per pair, including same-country mirrors.
            for game in ai_tournament::play_all(&options, &grounds, &jobs) {
                let game = game.expect("every game must run");
                let job = game.job;
                let (zero, one) = if job.swap_side { (b, a) } else { (a, b) };
                let (country, opponent, win) = if job.a == 0 {
                    (zero, one, GameResult::A)
                } else {
                    (one, zero, GameResult::B)
                };
                // Check the actual seats and countries before crediting
                // a win. Both houses must play unaided, with no handicap.
                let replay = Replay::from_bytes(&game.replay).unwrap();
                let setup = &replay.setup;
                let ours = usize::from(job.a != 0);
                assert_eq!(setup.ai_seat(ours), options.entrants[0]);
                assert_eq!(setup.ai_seat(1 - ours), AiSeat::DEFAULT);
                assert_eq!(setup.houses[ours].country, countries[country]);
                assert_eq!(setup.houses[1 - ours].country, countries[opponent]);
                assert!(setup.skirmish.houses.iter().all(|h| h.handicap.is_none()));
                assert!(!setup.dummy && !setup.sandbox && replay.orders.is_empty());
                let (wins, played) = &mut record[country];
                *played += 1;
                if game.over && game.result == win {
                    *wins += 1;
                } else {
                    eprintln!(
                        "Raptor {} vs Default {} on {} {job:?}, {:?} at tick {} (over={})",
                        countries[country],
                        countries[opponent],
                        grounds[job.ground].name,
                        game.result,
                        game.ticks,
                        game.over
                    );
                }
            }
        }
    }
    for (country, &(wins, played)) in countries.iter().zip(&record) {
        println!("{country} won {wins}/{played} outright");
        assert_eq!(played, maps * (countries.len() + 1) * 2);
        assert!(10 * wins >= 9 * played, "{country} fell below 90%");
    }
}
