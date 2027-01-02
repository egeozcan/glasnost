//! The Glasnost free pack: a complete, original set of game data in the
//! game's own file formats, so that Glasnost can be played without an
//! install of the game.
//!
//! The crate generates the settings, models, sprites, terrain, effects,
//! fonts, sounds, music and maps. It captions the artwork in `cameos/`
//! and mixes the recorded unit replies in `voices/`.
//! The three sides, their units and all numbers are inventions of the pack.
//! Nothing comes from the game's data.
//! [`pack::write`] puts the result into a folder of archives that the
//! ordinary importer reads like an install.
//!
//! The generator runs outside the simulation, so it may use floating-point
//! numbers and threads. Its output is the same on every run.

// Proportions of models that happen to lie near a constant are not angles.
#![allow(clippy::approx_constant)]

pub mod audio;
pub mod buildings;
pub mod buildup;
pub mod cameo;
pub mod font;
pub mod fx;
pub mod infantry;
pub mod maps;
pub mod pack;
pub mod palette;
pub mod panel;
pub mod portrait;
pub mod rules;
pub mod site_assets;
pub mod solid;
pub mod speech;
pub mod sprite;
pub mod stencil;
pub mod terrain;
pub mod text;
pub mod units;
pub mod volume;
pub mod voxels;
