//! A small skirmish with a clear firing lane.
use glasnost_freepack::rules;
use glasnost_render::voxel;
use glasnost_sim::{
    rules::SimRules,
    testkit,
    world::{HouseId, World},
};
use std::sync::Arc;

pub const SIZE: i32 = 32;
pub const PLAYER: HouseId = HouseId(0);

/// An aircraft at speed, pitching and banking as in the pack's rules.
// spec: S-0105 claim 42 and Import mapping (angle defaults in degrees)
pub fn flight(ini: &str, name: &str, turn: i32) -> voxel::FlightAttitude {
    let angle = |key, default| {
        rules::value(ini, name, key)
            .map_or(default, |v| v.parse::<f64>().unwrap())
            .to_radians()
    };
    voxel::flight_attitude(
        600,
        1.0,
        turn,
        0.25,
        angle("PitchAngle", 20.0),
        angle("RollAngle", 30.0),
    )
}

pub fn arena(r: Arc<SimRules>) -> World {
    let mut setup = testkit::setup(42);
    for (house, side) in setup.houses.iter_mut().zip(rules::SIDES) {
        house.country = side.3[0].into();
    }
    let mut w =
        glasnost_sim::load::new_game(r, &testkit::empty_map(SIZE), testkit::catalogue(), &setup)
            .unwrap();
    testkit::run(&mut w, 4);
    w
}
