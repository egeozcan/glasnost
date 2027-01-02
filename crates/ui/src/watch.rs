//! design: watch mode. The all-computer game's comparison panel and
//! individual profiles read the match without ever becoming a player.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use glasnost_sim::econ::{TypeRef, power, production, stats, victory};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, HouseRole, World};

use crate::geom::Point;
use crate::hud::ViewBox;

mod panel;
pub use panel::{compact_layout, view, view_compact};

#[cfg(test)]
mod tests;

/// Which parts of the battlefield a profile shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Vision {
    /// The unrestricted watch view.
    All,
    /// Explored cells with the player's detection.
    #[default]
    Player,
    /// Additionally dim areas outside active sight.
    Fog,
}

/// Observer controls only. None of these are game orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Widen the view.
    ZoomOut,
    /// Move closer.
    ZoomIn,
    /// Return to one world pixel per screen pixel.
    ResetZoom,
    /// Open a specific player's profile.
    Profile(HouseId),
    /// Return to the unrestricted comparison.
    Overview,
    /// Switch profiles, skipping defeated players.
    Cycle(bool),
    /// Change the current profile's vision.
    Vision(Vision),
    /// Toggle between following AI orders and free navigation.
    Follow,
    /// Visit the player's base and release the camera.
    Home,
    /// Advance through this many pages of production lines.
    NextPage(usize),
}

/// The current zoom and the reason it cannot go any further out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zoom {
    /// Percent of normal size.
    pub percent: i32,
    /// A short label when at the minimum.
    pub stop: Option<&'static str>,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            percent: 100,
            stop: None,
        }
    }
}

/// Active objects, excluding queued, carried and dead objects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Forces {
    /// Infantry on the field.
    pub infantry: i32,
    /// Vehicles, including ships.
    pub vehicles: i32,
    /// Aircraft on the field.
    pub aircraft: i32,
    /// Standing buildings.
    pub buildings: i32,
}

impl Forces {
    /// Mobile objects in play.
    pub fn units(self) -> i32 {
        self.infantry + self.vehicles + self.aircraft
    }
}

/// One player house's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HouseRow {
    /// The actual house, independent of the row number.
    pub house: HouseId,
    /// The house's name.
    pub name: String,
    /// The country name used in skirmish setup.
    pub country: String,
    /// The lobby team, if any.
    pub team: Option<u8>,
    /// Its colour (S-0103).
    pub colour: [u8; 3],
    /// Its available credits (S-0416).
    pub credits: i32,
    /// Whether it is defeated (S-0414).
    pub defeated: bool,
    /// Fielded objects by kind.
    pub forces: Forces,
    /// Kills, losses and the running score (S-0414).
    pub stats: stats::Stats,
    /// Ever built, all four kinds (S-0414).
    pub built: i32,
    /// Power output and drain (S-0405).
    pub power: (i32, i32),
    /// The simulation's low power flag.
    pub low_power: bool,
    /// What following this player would show right now.
    pub activity: Option<&'static str>,
}

/// A line with a current item or orders waiting in its queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Production {
    /// The current or next type.
    pub name: String,
    /// Progress of the current item, in percent.
    pub percent: i32,
    /// Special state shown in place of a percentage.
    pub status: Option<&'static str>,
    /// Items behind the named item.
    pub queued: usize,
}

/// Information specific to one player's profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The house being watched.
    pub house: HouseId,
    /// The camera tracks its latest activity.
    pub following: bool,
    /// Which vision overlay is selected.
    pub vision: Vision,
    /// The order marker in radar coordinates.
    pub marker: Option<Point>,
    /// The most common fielded unit types, largest counts first.
    pub units: Vec<(String, i32)>,
    /// The player's active production lines.
    pub lines: Vec<Production>,
    /// Which page of production to show.
    pub page: usize,
}

/// The watch panel's model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchModel {
    /// The battlefield's scale.
    pub zoom: Zoom,
    /// Elapsed game seconds.
    pub seconds: i32,
    /// Player houses in house order.
    pub houses: Vec<HouseRow>,
    /// The selected player, or the comparison when absent.
    pub profile: Option<Profile>,
    /// The battlefield view's outline on the radar (S-0410 claim 11).
    pub view_box: Option<ViewBox>,
    /// Scripted mod HUD public radar markers and timed alert pings (#634).
    pub radar_overlays: crate::mod_hud::RadarOverlay,
    /// The lines that say what the selected object is, empty with none.
    pub selected: Vec<String>,
}

/// Player slots, including defeated players so that shortcuts stay put.
pub fn players(w: &World) -> impl Iterator<Item = HouseId> + '_ {
    w.houses.iter().enumerate().filter_map(|(i, h)| {
        // spec: S-0414 claim 7 (the houses that get a result)
        if h.role != HouseRole::Player || h.removed || h.econ.setup.observer {
            return None;
        }
        Some(HouseId(u8::try_from(i).ok()?))
    })
}

/// Count all players' forces and the selected player's most common
/// mobile units in one pass. Break ties in type registration order.
pub fn roster(
    w: &World,
    selected: Option<HouseId>,
    colour: impl Fn(HouseId) -> [u8; 3],
    activity: impl Fn(HouseId) -> Option<&'static str>,
) -> (Vec<HouseRow>, Vec<(TypeRef, i32)>) {
    let mut field = vec![Forces::default(); w.houses.len()];
    let mut counts = BTreeMap::new();
    for o in w.objects.values().filter(|o| o.on_map && o.health > 0) {
        let Some(f) = o.owner.and_then(|h| field.get_mut(usize::from(h.0))) else {
            continue;
        };
        match o.kind {
            Kind::Infantry => f.infantry += 1,
            Kind::Aircraft => f.aircraft += 1,
            Kind::Vehicle => f.vehicles += 1,
            Kind::Building => {
                f.buildings += 1;
                continue;
            }
            Kind::Terrain => continue,
        }
        if o.owner == selected {
            let t = TypeRef {
                kind: o.kind,
                index: o.type_index,
            };
            *counts.entry(t).or_insert(0) += 1;
        }
    }
    let houses = players(w)
        .map(|h| {
            let i = usize::from(h.0);
            // spec: S-0416 (available credits), S-0405 claim 4 (power), S-0414 claims 20-23 (the running counters, never finalise a score here)
            HouseRow {
                house: h,
                name: w.houses[i].name.clone(),
                // spec: S-0412 claims 8 and 15 (team and country)
                country: w
                    .rules()
                    .country_names
                    .get(w.houses[i].country as usize)
                    .cloned()
                    .unwrap_or_default(),
                team: w.houses[i].econ.setup.team,
                colour: colour(h),
                credits: production::available_credits(w, h),
                defeated: victory::defeated(w, h),
                forces: field[i],
                stats: stats::of(w, h),
                built: stats::built_total(w, h),
                power: power::totals(w, h),
                low_power: power::low_power(w, h),
                activity: activity(h),
            }
        })
        .collect();
    let mut units: Vec<_> = counts.into_iter().collect();
    units.sort_unstable_by_key(|&(t, n)| (Reverse(n), t));
    units.truncate(5);
    (houses, units)
}

/// Production in line order. Between items a queue can still be nonempty.
pub fn production_lines(
    w: &World,
    h: HouseId,
    label: impl Fn(TypeRef) -> String,
) -> Vec<Production> {
    w.econ
        .lines
        .lines
        .iter()
        .filter(|l| l.house == h)
        .filter_map(|l| {
            // spec: S-0403 claim 1 (steps), S-0404 claims 1, 3-5, 8 (lines, queue, funds and holds)
            if let Some(item) = &l.item {
                let status = if item.done() {
                    Some("Ready")
                } else if item.hold != production::Hold::None {
                    Some("Held")
                } else if item.waiting {
                    Some("No funds")
                } else {
                    None
                };
                Some(Production {
                    name: label(item.t),
                    percent: item.progress * 100 / production::STEPS,
                    status,
                    queued: l.queue.len(),
                })
            } else {
                Some(Production {
                    name: label(*l.queue.first()?),
                    percent: 0,
                    status: Some("Queued"),
                    queued: l.queue.len() - 1,
                })
            }
        })
        .collect()
}
