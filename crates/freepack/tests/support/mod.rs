//! A small skirmish with a clear firing lane.
use glasnost_freepack::rules;
use glasnost_sim::{
    rules::SimRules,
    testkit,
    world::{HouseId, World},
};
use std::sync::Arc;

pub const SIZE: i32 = 32;
pub const PLAYER: HouseId = HouseId(0);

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
