//! Ground vehicle movement, the drive locomotor (S-0207), with the turn in
//! place of S-0206 claim 12, a driving unit's blocked steps (S-0212 claims
//! 20 and 22) and crushing at cell centres (S-0210 claims 3, 7 to 9).

use glasnost_map::terrain::land;
use glasnost_map::{CellXY, NO_OVERLAY};
use glasnost_num::F64;
use glasnost_num::geom::root_floor;
use glasnost_rules::sim::{LocomotionClass, MovementZone};
use serde::{Deserialize, Serialize};

use crate::occupancy::{self, Outcome};
use crate::path::{self, Mode, Search};
use crate::process;
use crate::regions::STEPS;
use crate::rules::{Behaviour, Kind, Locomotor, SimRules, UnitRules};
use crate::trace;
use crate::tracks::{self, Point};
use crate::world::{Layer, ObjectId, Pos, Target, World};

pub(crate) mod clearance;

/// The track a vehicle is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    /// Current step d.
    pub d: u8,
    /// The next step the track was chosen with (`None`: straight or
    /// diagonal for d alone).
    pub e: Option<u8>,
    /// The track target (a cell centre), map x and y.
    pub target: (i32, i32),
    /// The cell the track ends in.
    pub target_cell: CellXY,
    /// The heading point's stored world height: the vehicle's height when
    /// the track began (S-0207 claim 24).
    pub height: i32,
    /// Index of the next point to pass.
    pub next: u32,
    /// The last point passed (for `quirks.drive_subpoint_compounding` off).
    pub last: (i32, i32),
    /// The cells of the step or steps (first, and second for a curve).
    pub cells: Vec<CellXY>,
    /// Crush mode (S-0207 claim 7).
    pub crush: bool,
    /// The exit track of a factory (S-0417 table T1) instead of a track
    /// of S-0207.
    #[serde(default)]
    pub exit: bool,
    /// A tank bunker's entry or release track (S-0606 tables T1 and T2)
    /// instead of a track of S-0207.
    #[serde(default)]
    pub bunker: Option<crate::structures::bunker::BunkerTrack>,
}

impl Track {
    /// Whether `next` lies within this track's points.
    pub(crate) fn is_consistent(&self) -> bool {
        (self.next as usize) <= self.view().len()
    }

    /// The points before the target, in driven order.
    fn points(&self) -> Vec<Point> {
        if let Some(b) = self.bunker {
            // spec: S-0606 Terms (the entry and release tracks of tables T1 and T2, special drive tracks under S-0207's track rules)
            crate::structures::bunker::track_points(b)
        } else if self.exit {
            // spec: S-0417 Terms (the exit track: table T1, distinct from the ordinary movement tracks)
            crate::econ::release::exit_track_points()
        } else {
            tracks::track(self.d, self.e).0
        }
    }

    /// The points of [`Track::points`] as a view: an ordinary track's are
    /// read from its table without collecting them.
    fn view(&self) -> Points {
        if self.bunker.is_some() || self.exit {
            Points::Owned(self.points())
        } else {
            Points::Shape(tracks::shape(self.d, self.e).0)
        }
    }
}

/// The points of a track, as [`Track::view`] gives them.
enum Points {
    Shape(tracks::Shape),
    Owned(Vec<Point>),
}

impl Points {
    fn len(&self) -> usize {
        match self {
            Points::Shape(s) => s.len(),
            Points::Owned(v) => v.len(),
        }
    }

    fn get(&self, i: usize) -> Point {
        match self {
            Points::Shape(s) => s.get(i),
            Points::Owned(v) => v[i],
        }
    }

    fn last(&self) -> Option<Point> {
        match self {
            Points::Shape(s) => s.last(),
            Points::Owned(v) => v.last().copied(),
        }
    }
}

/// A driving vehicle's locomotor state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveState {
    /// Progress budget A.
    pub budget: i32,
    /// Speed fraction ρ (a double).
    pub rho: F64,
    /// Target fraction ρₜ.
    pub rho_t: F64,
    /// The track it is on.
    pub track: Option<Track>,
    /// Turning in place before a step (S-0206 claim 12).
    pub turning_in_place: bool,
    /// The body's turn start for the turn in place (the tick of the order
    /// for a turn that completes at once), and its duration.
    pub turn: Option<(i32, i32)>,
    /// Cells whose vehicle-present flag it set, each with the record layer
    /// it was set in (S-0209 claim 1).
    pub claims: Vec<(CellXY, Layer)>,
    /// Between steps (S-0209 Terms).
    pub between_steps: bool,
    /// Tick of the last movement.
    pub moved_tick: Option<i32>,
    /// The scatter requests sent this tick, cell and layer, kept only with
    /// `quirks.drive_duplicate_scatter_request` off (S-0207 Edge cases).
    #[serde(default)]
    pub requests: Option<(i32, Vec<(CellXY, Layer)>)>,
    /// The integer progress step s earned in the vehicle's latest drive
    /// tick (S-0207 claim 2), kept for the movement test of S-0402 claim 5a.
    #[serde(default)]
    pub step: i32,
    /// The locomotor destination point (S-0207 claim 25): the movement goal
    /// locomotion accepted, separate from the order-level destination and
    /// from the heading point.
    #[serde(default)]
    pub goal: Option<Pos>,
    /// The order-level destination the locomotor last took ([`take_destination`]).
    #[serde(default)]
    pub for_dest: Option<Target>,
}

impl DriveState {
    /// A new vehicle's state: ρ = 0 (S-0207 Terms).
    pub fn new() -> Self {
        Self {
            budget: 0,
            // spec: S-0207 Terms (new vehicles start with ρ = 0)
            rho: F64::ZERO,
            rho_t: F64::ZERO,
            track: None,
            turning_in_place: false,
            turn: None,
            claims: Vec::new(),
            // spec: S-0209 Terms (a vehicle that has not advanced since it was created is between steps)
            between_steps: true,
            moved_tick: None,
            requests: None,
            step: 0,
            // spec: S-0207 claim 25 (a newly created driving or ship locomotor has no locomotor destination point)
            goal: None,
            for_dest: None,
        }
    }
}

/// The height added to a high-bridge cell's surface for a supplied
/// destination point, leptons.
// spec: S-0207 claim 25 and Import mapping (the 416-lepton high-bridge lift, applied once at acceptance)
const GOAL_DECK_LIFT: i32 = 416;

/// The arrival height tolerance of the locomotor destination point,
/// leptons: a qualifying completion needs a height difference strictly
/// below it.
// spec: S-0207 claim 25 and Import mapping (the strict 208-lepton arrival tolerance)
const GOAL_HEIGHT_TOLERANCE: i32 = 208;

/// The movement point an order-level destination supplies to locomotion
/// (S-0207 claim 25): a cell's centre at its surface height, plus 416 on a
/// high-bridge cell; for an object, [`path::object_point`]: the depot's or
/// bunker's docking point in contact (S-0314 claim 18, S-0606 claim 4), a
/// building's point of S-0208 claim 27, else its position.
fn supplied_point(w: &World, id: ObjectId, dest: Target) -> Option<Pos> {
    match dest {
        Target::Cell(c) => {
            // spec: S-0204 claim 3 (the cell centre)
            let (x, y) = (256 * c.x + 128, 256 * c.y + 128);
            // spec: S-0207 claim 25 (a high-bridge target adds 416 leptons to the supplied height)
            let lift = if w.high_bridge(c) { GOAL_DECK_LIFT } else { 0 };
            Some(Pos::new(x, y, w.surface_at(x, y) + lift))
        }
        // spec: S-0314 claims 17 and 18 (an accepted enter order supplies the depot's docking point, even in the vehicle's own cell)
        // spec: S-0606 claim 4 (a vehicle approaching a bunker it is in contact with drives toward the docking point)
        // spec: S-0208 claim 27 (r82, Q-3317: a building supplies a vehicle's locomotion its docking point or its centre, S-0207 claim 25)
        Target::Object(t) => path::object_point(w, id, t),
    }
}

/// The move destination (S-0207 Terms), which braking (claim 10) and the
/// give-up test (claim 15) measure to: the point the current move order
/// leads to, at the deck's height when its cell is a high-bridge cell.
fn move_destination(w: &World, id: ObjectId) -> Option<Pos> {
    measured_point(w, id)
}

/// The point a driving vehicle's movement readings measure to (S-0207
/// claim 29): the locomotor destination point installed at the last
/// assignment ([`goal`]), which is also its move destination (S-0207
/// Terms). Its searches, the start of the recomputation, braking and the
/// give-up test read it; apart from claim 30's installs they do not ask the
/// destination again, and with no point there is nothing to measure to. A
/// ship reads its stored point, else the point its destination supplies.
pub fn measured_point(w: &World, id: ObjectId) -> Option<Pos> {
    if driving(w, id) {
        // spec: S-0207 claim 29 (r103, Q-3373 and Q-3374: the readings use the locomotor destination point of claim 25 only, the point the last assignment or an install of claim 30 supplied, until claim 25's table clears it; the factory exit track's point included) and Terms (Move destination: the locomotor destination point as installed; on a high-bridge cell the 416-lepton lift it carries)
        return goal(w, id);
    }
    // spec: S-0207 Terms (Move destination: the point the current move order leads to; claim 29 is the driving locomotor's)
    goal(w, id).or_else(|| supplied_point(w, id, w.obj(id)?.dest?))
}

/// Whether `id` has a drive state and the driving locomotor is its current
/// one (S-0207 claims 29 to 31 hold for the driving locomotor only).
pub(crate) fn driving(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| o.drive.is_some())
        && crate::lift::current_locomotor(w, id) == Some(Locomotor::Drive)
}

/// The locomotor takes the order-level destination just assigned (S-0207
/// claim 25): an accepted instruction with a point installs it at once,
/// before any path search, even in the vehicle's own cell; one with no
/// point (a stop) leaves none. Called when a destination is assigned, and
/// at the start of the vehicle's tick for a destination set without that
/// call.
pub fn take_destination(w: &mut World, id: ObjectId) {
    take(w, id, true);
}

fn take(w: &mut World, id: ObjectId, given: bool) {
    let Some(o) = w.obj(id) else { return };
    let Some(d) = o.drive.as_ref() else { return };
    if !given && o.dest == d.for_dest {
        return;
    }
    let dest = o.dest;
    // spec: S-0207 claim 27 (the one-application suppression skips a nonempty point: the order-level destination changes without a new locomotor destination point; claim 25's driving point is covered equally)
    if dest.is_some() && given && crate::refresh::skip_point(w, id) {
        if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
            d.for_dest = dest;
        }
        return;
    }
    // spec: S-0207 claim 25 (an accepted instruction with a point replaces the old one; one with no point, or a stop that removes the order destination, leaves it absent)
    let goal = dest.and_then(|t| supplied_point(w, id, t));
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.for_dest = dest;
        d.goal = goal;
    }
}

/// The locomotor destination point goes absent at once (S-0207 claim 25,
/// claim 27's fallback stop); a begun track finishes.
pub fn stop_point(w: &mut World, id: ObjectId) {
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.goal = None;
    }
}

/// Claim 31's clearing of a driving vehicle's locomotor destination point
/// at a failed fresh search (S-0207 r103), the point counted as taken for
/// the order-level destination the vehicle holds after the failure's own
/// clearing, so that it does not supply the point again through [`goal`].
pub(crate) fn clear_after_failure(w: &mut World, id: ObjectId) {
    if !driving(w, id) {
        return;
    }
    if let Some(o) = w.obj_mut(id) {
        let held = o.dest;
        if let Some(d) = o.drive.as_mut() {
            // spec: S-0207 claim 31 (r103, Q-3373: a fresh search of a driving vehicle that finds no path clears its locomotor destination point in that update, as by a stop, claim 25, whatever its distance from the point) and claim 25's table (Driving only: a fresh search that finds no path)
            d.goal = None;
            d.for_dest = held;
        }
    }
}

/// Claim 30's install at a locomotion update with no point (S-0207 r103):
/// the vehicle on no track, with no stored steps and no locomotor
/// destination point, holding an order-level destination, installs the
/// point that destination supplies now, except while it sinks, while its
/// body turns, or in *guard* or *unload*. Whether it installed one.
fn install_again(w: &mut World, id: ObjectId) -> bool {
    let t = w.tick;
    let Some(o) = w.obj(id) else { return false };
    let Some(d) = o.drive.as_ref() else {
        return false;
    };
    let Some(dest) = o.dest else { return false };
    if !driving(w, id) || d.track.is_some() || d.goal.is_some() || !o.path.steps.is_empty() {
        return false;
    }
    // spec: S-0207 claim 30 (r103: no install while the vehicle is sinking, while its body is turning, or while its current behaviour is guard or unload)
    if crate::naval::sinking(w, id)
        || o.body.turning(t)
        || matches!(o.beh.current, Some(Behaviour::Guard | Behaviour::Unload))
    {
        return false;
    }
    // spec: S-0207 claim 30 (r103: the point the order-level destination supplies at that update, from the vehicle's position and contacts then; not an assignment: no retry delay or blockage timer is ended or restarted, and claim 27's refresh state plays no part)
    let Some(p) = supplied_point(w, id, dest) else {
        return false;
    };
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.goal = Some(p);
    }
    true
}

/// Claim 30's ask at a track's end (S-0207 r103): after claim 25's
/// completion row, a driving vehicle that still has a locomotor destination
/// point or stored steps and whose order-level destination is an infantry
/// unit installs the point that unit supplies now when it differs, unless
/// its current behaviour is *unload*.
fn ask_infantry_again(w: &mut World, id: ObjectId) {
    let Some(o) = w.obj(id) else { return };
    let Some(Target::Object(t)) = o.dest else {
        return;
    };
    let installed = o.drive.as_ref().and_then(|d| d.goal);
    // spec: S-0207 claim 30 (r103: the vehicle still has a locomotor destination point or stored steps after claim 25's completion row; a destination of any other kind than an infantry unit is not asked at a track's end; not in unload)
    if !driving(w, id)
        || (installed.is_none() && o.path.steps.is_empty())
        || w.obj(t).is_none_or(|x| x.kind != Kind::Infantry)
        || o.beh.current == Some(Behaviour::Unload)
    {
        return;
    }
    let Some(p) = supplied_point(w, id, Target::Object(t)) else {
        return;
    };
    if installed != Some(p)
        && let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut())
    {
        // spec: S-0207 claim 30 (r103: installed when it differs from the installed one; not an assignment)
        d.goal = Some(p);
    }
}

/// Whether a driving vehicle on no track and with no stored steps holds a
/// locomotor destination point in its own cell (S-0207 claim 31: it has
/// not arrived, so it searches for that cell).
fn point_in_own_cell(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    let Some(d) = o.drive.as_ref() else {
        return false;
    };
    driving(w, id)
        && d.track.is_none()
        && o.path.steps.is_empty()
        && goal(w, id).is_some_and(|p| p.cell() == o.pos.cell())
}

/// The driving movement report of a vehicle with a driving locomotor
/// (S-0207 claim 27, S-0417 claim 5): true unless there is no locomotor
/// destination point and no heading point horizontally different from the
/// vehicle's actual position. With `assigning`, only the stored point
/// counts (a destination being assigned has not been taken yet).
pub fn movement_report(w: &World, id: ObjectId, assigning: bool) -> bool {
    let Some(o) = w.obj(id) else { return false };
    let Some(d) = o.drive.as_ref() else {
        return false;
    };
    let point = if assigning {
        d.goal.is_some()
    } else {
        goal_present(w, id)
    };
    // spec: S-0207 claim 27 (the heading point is the track's target; horizontally different from the actual position)
    let heading = d
        .track
        .as_ref()
        .is_some_and(|t| t.target != (o.pos.x, o.pos.y));
    point || heading
}

/// Whether the driving or ship locomotor destination point is present
/// (S-0207 claim 25; S-0314 claim 17). An order-level destination assigned
/// but not yet taken counts with the point it supplies, a removed one as
/// already cleared.
pub fn goal_present(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    let Some(d) = o.drive.as_ref() else {
        return false;
    };
    if o.dest != d.for_dest {
        // spec: S-0207 claim 25 (assignment installs the point immediately; a stop clears it immediately)
        return o.dest.is_some_and(|t| supplied_point(w, id, t).is_some());
    }
    d.goal.is_some()
}

/// The locomotor destination point, if present.
pub fn goal(w: &World, id: ObjectId) -> Option<Pos> {
    let o = w.obj(id)?;
    let d = o.drive.as_ref()?;
    if o.dest != d.for_dest {
        return o.dest.and_then(|t| supplied_point(w, id, t));
    }
    d.goal
}

/// The qualifying track completion of S-0207 claim 25: with an order
/// destination still present, the vehicle in the cell of the point that
/// destination supplies now (claim 29: asked again, not the installed
/// point's cell) and its height within 208 leptons of the installed
/// point's, the point is cleared.
fn completion_clears_goal(w: &mut World, id: ObjectId) {
    let Some(o) = w.obj(id) else { return };
    let Some(p) = o.drive.as_ref().and_then(|d| d.goal) else {
        return;
    };
    // spec: S-0207 claim 29 (r92, Q-3353: the completion row asks the destination for its point at the moment the track ends, from the vehicle's position and contacts then)
    let now = o.dest.and_then(|t| supplied_point(w, id, t));
    // spec: S-0207 claim 25 (an order destination still present, the vehicle in the cell of the movement point that destination supplies at that moment, |vehicle height − locomotor destination height| < 208, integer leptons)
    let qualifies = now.is_some_and(|n| o.pos.cell() == n.cell())
        && (o.pos.z - p.z).abs() < GOAL_HEIGHT_TOLERANCE;
    if qualifies && let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.goal = None;
    }
}

impl Default for DriveState {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a vehicle is between steps or at a chain point (S-0209 Terms).
pub fn between_steps_or_chain(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| between_steps_or_chain_obj(w, o))
}

/// [`between_steps_or_chain`] for an already-resolved object reference.
#[inline]
pub(crate) fn between_steps_or_chain_obj(w: &World, o: &crate::world::Object) -> bool {
    o.drive.as_ref().is_some_and(|d| d.between_steps)
        || (o.hover.is_some() && crate::hover::between_steps(w, o.id))
        || (o.lift.seized && crate::lift::stand_in_between_steps(w, o.id))
        || at_chain_point_obj(o)
}

/// Whether a vehicle is at a chain point (S-0209 Terms).
pub fn at_chain_point(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(at_chain_point_obj)
}

/// [`at_chain_point`] for an already-resolved object reference.
#[inline]
pub(crate) fn at_chain_point_obj(o: &crate::world::Object) -> bool {
    let Some(d) = o.drive.as_ref() else {
        return false;
    };
    let Some(t) = d.track.as_ref() else {
        return false;
    };
    let Some(e) = t.e else { return false };
    if !o.path.steps.first().is_some_and(|&g| g != e) {
        return false;
    }
    let Some(cp) = tracks::chain_point(t.d, e) else {
        return false;
    };
    // At the chain point: its position is that point (the step after the curve turns again: next stored step).
    let (shape, _) = tracks::shape(t.d, Some(e));
    let p = shape.get(cp);
    (t.target.0 + p.0, t.target.1 + p.1) == (o.pos.x, o.pos.y)
}

/// Releases every vehicle-present claim of a vehicle.
pub fn release_claims(w: &mut World, id: ObjectId) {
    let claims = held_claims(w, id);
    for &(c, layer) in &claims {
        w.cells.claim_vehicle(c, layer, false);
    }
    if let Some(o) = w.obj_mut(id) {
        if let Some(d) = o.drive.as_mut() {
            d.claims.clear();
        }
        if let Some(h) = o.hover.as_mut() {
            h.claims.clear();
        }
        if let Some(t) = o.teleport.as_mut() {
            // The released records are no longer held.
            t.held = None;
            t.deck_mark = None;
        }
        if let Some(j) = o.jump.as_mut()
            && j.mark
                .is_some_and(|m| m.position.is_none() && claims.contains(&(m.cell, m.layer)))
        {
            // spec: S-0502 claim 4 (the released vehicle mark is no longer held, so the jumpjet does not release it again) (#188)
            j.mark = None;
        }
    }
}

/// The vehicle-present claims a vehicle holds, with their record layers:
/// the ones [`release_claims`] releases.
pub(crate) fn held_claims(w: &World, id: ObjectId) -> Vec<(CellXY, Layer)> {
    match w.obj(id) {
        // spec: S-0209 claim 1 and S-0503 claim 13 (a hovering vehicle clears the flags it set)
        Some(o) if o.hover.is_some() => o
            .hover
            .as_ref()
            .map(|h| h.claims.clone())
            .unwrap_or_default(),
        // spec: S-0502 claim 4 (a jumpjet vehicle's vehicle-present flag is its actual-position mark, which hovering and cruising do not hold) and S-0209 claim 1 (a vehicle at rest below keeps its own flag) (#188)
        Some(o)
            if o.jump.is_some()
                && w.rules()
                    .unit(o.kind, o.type_index)
                    .is_some_and(|u| u.locomotor == crate::rules::Locomotor::Jump) =>
        {
            o.jump
                .as_ref()
                .and_then(|j| j.mark)
                .filter(|m| m.position.is_none())
                .map(|m| (m.cell, m.layer))
                .into_iter()
                .collect()
        }
        // spec: S-0209 claim 1 (a vehicle taken out of a cell's list while between steps clears that cell's flag; one without the driving locomotor never advanced)
        // spec: S-0207 claim 20 (a) and (e) (a teleporting vehicle's mark is on the cell of its landing point until the jump, in its reservation record; after it, the remembered reservation and any deck mark)
        Some(o) if o.drive.is_none() && o.kind == Kind::Vehicle => {
            crate::teleport::removal_marks(w, id)
        }
        Some(o) => o
            .drive
            .as_ref()
            .map(|d| d.claims.clone())
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

/// Sets the vehicle-present flag of `c` for the vehicle in the record of
/// `layer`, the cell layer its position is in there (S-0209 claim 1).
fn claim(w: &mut World, id: ObjectId, c: CellXY, layer: Layer) {
    let Some(o) = w.obj(id) else { return };
    if o.drive
        .as_ref()
        .is_some_and(|d| d.claims.iter().any(|x| x.0 == c))
    {
        return;
    }
    w.cells.claim_vehicle(c, layer, true);
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.claims.push((c, layer));
        d.claims.sort();
    }
}

/// Clears the vehicle's flag of `c` (S-0209 claim 1), in the record it was
/// set in: the cell layer of its position there, which is the layer of
/// its position when the flag is cleared.
fn release(w: &mut World, id: ObjectId, c: CellXY) {
    let Some(o) = w.obj(id) else { return };
    let Some(&(_, layer)) = o
        .drive
        .as_ref()
        .and_then(|d| d.claims.iter().find(|x| x.0 == c))
    else {
        return;
    };
    w.cells.claim_vehicle(c, layer, false);
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.claims.retain(|x| x.0 != c);
    }
}

/// The cell layer of a driving vehicle's position after it crosses from
/// cell `old` into cell `new` while in `layer` (S-0207 claim 5): onto the
/// deck into a high-bridge cell exactly 4 levels below the cell left, off
/// it into a cell that is not a high-bridge cell, otherwise unchanged.
pub(crate) fn entered_layer(w: &World, old: CellXY, new: CellXY, layer: Layer) -> Layer {
    if new == old {
        return layer;
    }
    let high = |c: CellXY| w.cells.idx(c).is_some_and(|i| w.cells.deck[i]);
    let level = |c: CellXY| w.cells.cell(c).map_or(0, |x| i32::from(x.level));
    // spec: S-0207 claim 5 (onto the deck: into a high-bridge cell exactly 4 levels below the cell left)
    if high(new) && level(new) == level(old) - 4 {
        Layer::Deck
    } else if high(old) && !high(new) {
        // spec: S-0207 claim 5 (off the deck: from a high-bridge cell into one that is not)
        Layer::Ground
    } else {
        layer
    }
}

/// The braking floor F₀.₃ (single-precision 0.3 widened, S-0207 claim 10).
fn f03() -> F64 {
    // spec: S-0207 claim 10 (F₀.₃ = 0.300000011920928955078125, single-precision 0.3)
    crate::consts::BRAKE_FLOOR
}

/// The target fraction of a track entering `cell` (S-0207 claim 9, F6).
fn target_fraction(w: &World, id: ObjectId, u: &UnitRules, cell: CellXY) -> F64 {
    let r = w.rules();
    let mode = r.mode;
    let Some(o) = w.obj(id) else { return F64::ZERO };
    let here = o.pos.cell();
    // spec: S-0207 claim 9 (a) (λ: the current cell's level, plus 4 on a deck)
    let lambda = w.cells.cell(here).map_or(0, |c| i32::from(c.level))
        + if o.layer == Layer::Deck { 4 } else { 0 };
    let entered = w.cells.cell(cell);
    let lv = entered.map_or(0, |c| i32::from(c.level));
    // spec: S-0207 claim 9 (a) (a difference below 2 uses the cell's land type, otherwise road)
    let l = if (lv - lambda).abs() < 2 {
        entered.map_or(land::CLEAR, |c| c.land)
    } else {
        land::ROAD
    };
    let one = F64::from_i64(1, mode);
    let class = u.class.unwrap_or(LocomotionClass::Wheel);
    // spec: S-0207 claim 9 (b) (g = min(M(ℓ, c), 1), widened to double)
    let g = r.multiplier(l, class).to_f64().min(one);
    // spec: S-0207 claim 9 (c) (uphill or downhill factor by the surface heights; tracked or wheeled)
    let h_entered = w.surface_at(256 * cell.x + 128, 256 * cell.y + 128);
    let h_here = w.surface_at(o.pos.x, o.pos.y);
    let tracked = class == LocomotionClass::Track;
    let s = &r.general.slopes;
    let uf = if h_entered > h_here {
        if tracked { s[0] } else { s[2] } // spec: S-0207 claim 9 (c) (tracked uphill, wheeled uphill)
    } else if h_entered < h_here {
        if tracked { s[1] } else { s[3] } // spec: S-0207 claim 9 (c) (tracked downhill, wheeled downhill)
    } else {
        one
    };
    let gu = g.mul(uf, mode);
    // spec: S-0207 claim 9 (d) (0.5 where g × u = 0 exactly)
    let z = if gu.eq_num(F64::ZERO) {
        crate::consts::HALF
    } else {
        gu
    };
    // spec: S-0207 claim 9 (e) and S-0108 F3 (0.75 when health / strength ≤ yellow, divided in binary64)
    let strength = u.strength;
    let damaged = strength != 0
        && F64::from_i64(i64::from(o.health), mode)
            .div(F64::from_i64(i64::from(strength), mode), mode)
            .le(r.general.condition_yellow);
    let h = if damaged {
        crate::consts::THREE_QUARTERS
    } else {
        one
    };
    h.mul(z, mode)
}

/// One update of the speed fraction (S-0207 claim 10).
fn update_rho(w: &mut World, id: ObjectId, u: &UnitRules) {
    let r = w.rules_arc();
    let mode = r.mode;
    let Some(o) = w.obj(id) else { return };
    let Some(d) = o.drive.as_ref() else { return };
    // The fields the update reads, as it begins.
    let (pos, crush_slowdown) = (o.pos, o.crush_slowdown);
    let (d_rho, d_rho_t, exit) = (d.rho, d.rho_t, d.track.as_ref().is_some_and(|t| t.exit));
    let one = F64::from_i64(1, mode);
    let clamp = |x: F64| x.max(F64::ZERO).min(one);
    let (rho, rho_t) = if exit && u.accelerates {
        // spec: S-0417 claim 6 (a type marked to accelerate gets no ordinary acceleration on the exit track)
        (d_rho, d_rho_t)
    } else if !u.accelerates {
        // spec: S-0207 claim 10 (acceleration flag off: ρ = clamp(ρₜ, 0, 1))
        (clamp(d_rho_t), d_rho_t)
    } else if u.passive {
        // spec: S-0207 claim 10 (passive with acceleration: no case applies)
        (d_rho, d_rho_t)
    } else {
        let v = F64::from_i64(i64::from(u.speed), mode);
        // spec: S-0207 claim 10 and Terms (dₘ measures to the move destination)
        let dm = move_destination(w, id).map(|p| {
            let dx = i64::from(p.x - pos.x);
            let dy = i64::from(p.y - pos.y);
            let dz = i64::from(p.z - pos.z);
            // spec: S-0207 F5 (dₘ = ⌊r(Δx² + Δy² + Δz²)⌋)
            root_floor(
                (dx * dx + dy * dy + dz * dz) as u64,
                r.quirks.table_root_distance,
                mode,
            ) as i64
        });
        let braking = dm.is_some_and(|dm| dm < i64::from(u.slowdown_distance));
        let floor = f03();
        if crush_slowdown {
            // spec: S-0207 claim 10 case 1 and S-0210 F4 (min(ρₜ, 0.2); the target takes this value)
            let cap = crate::consts::CRUSH_CAP;
            let x = d_rho_t.min(cap);
            (clamp(x), x)
        } else if braking && (r.quirks.drive_brake_floor_raises || d_rho.gt(floor)) {
            // spec: S-0207 claim 10 case 2 (max(ρ − V × η, F₀.₃))
            (
                clamp(d_rho.sub(v.mul(u.deceleration, mode), mode).max(floor)),
                d_rho_t,
            )
        } else {
            // spec: S-0207 claim 10 cases 4 to 6 (accelerating, decelerating, steady)
            let x = if d_rho.lt(d_rho_t) {
                d_rho.add(u.acceleration, mode).min(d_rho_t)
            } else if d_rho.gt(d_rho_t) {
                d_rho.sub(v.mul(u.deceleration, mode), mode).max(d_rho_t)
            } else {
                d_rho
            };
            // spec: S-0207 Edge cases (`quirks.drive_brake_floor_raises` off: capped at F₀.₃ within the slowdown distance)
            let x = if braking { x.min(floor) } else { x };
            (clamp(x), d_rho_t)
        }
    };
    if let Some(dd) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        dd.rho = rho;
        dd.rho_t = rho_t;
    }
}

/// Progress per tick s (S-0207 claim 2, F2), with the speed fraction the
/// vehicle holds now.
pub(crate) fn progress(w: &World, id: ObjectId, u: &UnitRules) -> i32 {
    let rho = w
        .obj(id)
        .and_then(|o| o.drive.as_ref())
        .map_or(F64::ZERO, |d| d.rho);
    progress_with(w, id, u, rho)
}

/// Progress per tick s (S-0207 claim 2, F2) with the speed fraction `rho`;
/// the hovering locomotor's *s* (S-0503 claim 4) uses its own ρ.
pub(crate) fn progress_with(w: &World, id: ObjectId, u: &UnitRules, rho: F64) -> i32 {
    let r = w.rules();
    let mode = r.mode;
    let Some(o) = w.obj(id) else { return 0 };
    let kappa = o
        .owner
        .and_then(|h| r.countries.get(w.houses[usize::from(h.0)].country as usize))
        .map_or(F64::from_i64(1, mode), |c| c.speed_units);
    // spec: S-0207 F2 (s₁ = trunc((V × κ) × b); s₂ = trunc(s₁ × ν) with the faster ability, else s₁; s = trunc(s₂ × ρ))
    let s1 = F64::from_i64(i64::from(u.speed), mode)
        .mul(kappa, mode)
        .mul(o.speed_bonus, mode)
        .to_i32_common();
    let s2 = if crate::combat::veterancy::has_ability(w, id, crate::combat::data::Ability::Faster) {
        F64::from_i64(i64::from(s1), mode)
            .mul(r.general.veteran_speed, mode)
            .to_i32_common()
    } else {
        s1
    };
    F64::from_i64(i64::from(s2), mode)
        .mul(rho, mode)
        .to_i32_common()
}

/// Keeps the tick's step s (S-0207 claim 2) for S-0402 claim 5a.
fn record_step(w: &mut World, id: ObjectId, s: i32) {
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d.step = s;
    }
}

/// The speed estimate of a vehicle for the lead of S-0306 claim 3 and F6
/// (S-0207 claim 18, F2a): F2 with the speed fraction the vehicle holds now,
/// read without updating the fraction or earning progress. The integer is
/// taken as leptons per tick by the lead, with no conversion. A hovering
/// vehicle holds its own fraction (S-0503 claim 4). A vehicle with neither
/// a driving nor a hovering state holds no fraction here, so its estimate is
/// 0 (the fraction of another locomotor is not defined yet, S-0306 Open
/// questions). No object carries a flag in this simulation, so the
/// flag-carrier halving of F2 never applies.
// spec: S-0207 claim 18 and F2a; S-0306 claim 3 (the speed estimate u)
pub fn speed_estimate(w: &World, id: ObjectId) -> i32 {
    let Some(o) = w.obj(id) else { return 0 };
    let Some(u) = w.rules().unit(o.kind, o.type_index) else {
        return 0;
    };
    let s = if let Some(rho) = crate::hover::speed_fraction(w, id) {
        // spec: S-0306 claim 3 and Open questions (a hovering vehicle's speed fraction is S-0503's) and S-0503 claim 4 (its s contains its own ρ)
        progress_with(w, id, u, rho)
    } else {
        progress(w, id, u)
    };
    crate::upgrades::step(w, id, s).distance
}

fn cell_of(x: i32, y: i32) -> CellXY {
    Pos::new(x, y, 0).cell()
}

/// Moves the vehicle to a new ground position, handling the cell change
/// (S-0209 claim 13, S-0211 claim 5, S-0210 claim 9) and getting onto or
/// off a bridge deck (S-0207 claim 5). `at_point`: the position is a track
/// point or the track target, where the world height is set (claim 5);
/// between points (claim 4) the height is kept.
fn set_pos(w: &mut World, id: ObjectId, x: i32, y: i32, at_point: bool, crush: bool) {
    let Some(o) = w.obj(id) else { return };
    let (pos, old_layer) = (o.pos, o.layer);
    let old = pos.cell();
    let new = cell_of(x, y);
    let layer = entered_layer(w, old, new, old_layer);
    let z = if at_point {
        // spec: S-0207 claim 5 (the surface height H, plus 416 leptons on a bridge deck)
        w.surface_at(x, y) + if layer == Layer::Deck { 416 } else { 0 }
    } else {
        pos.z
    };
    if let Some(ob) = w.obj_mut(id) {
        ob.pos = Pos::new(x, y, z);
        ob.layer = layer;
    }
    if new != old {
        w.cells.leave(old, old_layer, id);
        w.cells.enter(new, layer, id, false);
        // spec: S-0212 claims 13 and 16a (recorded in a cell of another threat block: its threat amount moves there)
        crate::threat::relisted(w, id, new);
        crate::load::recalc_cells(w, &[old, new]);
        // spec: S-0210 claim 9 (each time it drives into a new cell on a crush-mode track: the track being driven, also when the move to its target, made after the track is cleared, is the entry)
        crate::crush::entered_cell_on(w, id, new, crush);
    }
}

/// The cell one step from `c` in step direction `d`.
pub(crate) fn neighbour(c: CellXY, d: u8) -> CellXY {
    let (dx, dy) = STEPS[usize::from(d % 8)]; // spec: S-0212 Terms (step directions 0 to 7)
    CellXY::new(c.x + dx, c.y + dy)
}

/// The facing of 8-direction `d` (S-0207 claim 6: 8192 × d).
fn facing_of(d: u8) -> u16 {
    // spec: S-0207 claim 6 (a track begins only when the body facing equals 8192 × d exactly)
    u16::from(d % 8) * 8192
}

/// The entry outcome a step check uses, with the substitutions of S-0209
/// claim 5f (S-0207 Terms, *step check*).
fn checked_outcome(w: &World, id: ObjectId, u: &UnitRules, from: CellXY, to: CellXY) -> Outcome {
    let r = w.rules();
    let reference = occupancy::reference_level(w, id);
    let mut outcome = path::step_outcome(w, id, from, to, reference);
    if u.train && outcome != Outcome::Blocked {
        // spec: S-0209 claim 5f (a train: every outcome other than blocked counts as clear)
        outcome = Outcome::Clear;
    }
    if u.crusher
        && r.quirks.crusher_overlay_index0_clear
        && matches!(outcome, Outcome::FriendlyObstacle | Outcome::EnemyObstacle)
        && w.cells.cell(to).is_some_and(|c| c.overlay == 0)
    {
        // spec: S-0209 claim 5f (a crusher-flag vehicle: obstacles count as clear on overlay index 0)
        outcome = Outcome::Clear;
    }
    outcome
}

/// Begins a track from the vehicle's current cell (S-0207 claims 6, 7 and
/// 15). Returns `false` when the step cannot begin this tick.
fn begin_track(w: &mut World, id: ObjectId, u: &UnitRules) -> bool {
    let t = w.tick;
    let Some(o) = w.obj(id) else {
        return false;
    };
    let Some(&d) = o.path.steps.first() else {
        return false;
    };
    // The vehicle as the step begins, which the tests below read.
    let (here, facing) = (o.pos.cell(), o.body.value(t));
    let turn = o
        .drive
        .as_ref()
        .and_then(|x| x.turn.filter(|_| x.turning_in_place));
    if crate::spawn::track_held(w, id) {
        // spec: S-0207 claim 6 and S-0506 claim 10 (a launching vehicle begins no track: it waits, destination kept; precedence against other waits not established, checked first here)
        wait(w, id);
        trace::record(w, id, || trace::What::Waited { why: "launching" });
        return false;
    }
    let first = neighbour(here, d);
    if let Some(gate) = process::closed_friendly_gate(w, id, first) {
        trace::step(
            w,
            id,
            trace::Mover::Drive,
            here,
            first,
            Outcome::ClosedFriendlyGate,
            false,
        );
        // spec: S-0207 claim 15 (an allied closed gate: told to open; the vehicle waits without a track and without turning)
        process::gate_met(w, gate);
        wait(w, id);
        return false;
    }
    if facing != facing_of(d) {
        turn_in_place(w, id, u, d);
        return false;
    }
    if let Some((t0, dur)) = turn {
        // spec: S-0206 claim 12 (a turn completing at once begins the track in tick t₀ + 1; otherwise in t₀ + Θ)
        let begin = if dur == 0 { t0 + 1 } else { t0 + dur };
        if t < begin {
            wait(w, id);
            return false;
        }
        if let Some(dd) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
            dd.turning_in_place = false;
            dd.turn = None;
        }
    }
    step_check(w, id, u, false, false)
}

/// A turn in place towards the facing of step `d` (S-0207 claim 6). A turn
/// in place towards another facing (the path changed) is replaced.
fn turn_in_place(w: &mut World, id: ObjectId, u: &UnitRules, d: u8) {
    let t = w.tick;
    let Some(o) = w.obj(id) else { return };
    let want = facing_of(d);
    if o.drive.as_ref().is_some_and(|x| x.turning_in_place) && o.body.target == want {
        return;
    }
    let mut body = o.body;
    body.turn_to(want, t, u.turn_rate);
    let dur = body.duration;
    // spec: S-0206 claims 3 and 12 (the same target again keeps the body's turn, its start included; the track begins in the tick the body reaches the step's facing, t₀ + 1 for a turn that completes at once, the tick of the order)
    let t0 = if dur == 0 { t } else { body.t0 };
    if let Some(ob) = w.obj_mut(id) {
        ob.body = body;
        if let Some(dd) = ob.drive.as_mut() {
            dd.turning_in_place = true;
            dd.turn = Some((t0, dur));
            // spec: S-0207 claim 3 (the budget is set to 0 in every tick of a turn in place)
            dd.budget = 0;
        }
    }
}

/// The step check (S-0207 claim 15, tables T4 and T5): a first check, or
/// the repeated check that follows a search made at once. Begins the track
/// when the check lets it; returns whether it did. With `no_curve` the
/// check cannot begin a two-cell curve (the step check after the search of
/// T5's obstacle row).
fn step_check(w: &mut World, id: ObjectId, u: &UnitRules, repeated: bool, no_curve: bool) -> bool {
    step_check_with(w, id, u, repeated, no_curve, true)
}

/// [`step_check`]. `refresh`: whether the recomputation of S-0212 claim 20
/// may still be made in this check; false for the check made on the new
/// path after a recomputation with `quirks.path_refresh_keeps_old_step` off.
fn step_check_with(
    w: &mut World,
    id: ObjectId,
    u: &UnitRules,
    repeated: bool,
    no_curve: bool,
    refresh: bool,
) -> bool {
    let t = w.tick;
    let r = w.rules_arc();
    let Some(o) = w.obj(id) else {
        return false;
    };
    let Some(&d) = o.path.steps.first() else {
        return false;
    };
    // The stored path as the check begins, which the track below reads.
    let (mut e, steps_len) = (o.path.steps.get(1).copied(), o.path.steps.len());
    let facing = o.body.value(t);
    let here = o.pos.cell();
    let first = neighbour(here, d);
    let check_clearance = !r.quirks.crossing_tracks_unchecked && !u.train;
    let outcome = checked_outcome(w, id, u, here, first);
    trace::step(w, id, trace::Mover::Drive, here, first, outcome, repeated);
    match outcome {
        Outcome::Clear => {
            // spec: S-0520 claim 6 (a driving or ship mover collects the crate of the cell it commits to, before it arrives; a successful unit crate blocks the step and clears its movement target)
            if !check_clearance && crate::crates::pickup(w, id, first) {
                discard_path(w, id);
                return false;
            }
        }
        Outcome::ClosedFriendlyGate => {
            // spec: S-0207 claim 15 table T4 (closed friendly gate: it tells the gate to open and waits)
            if let Some(gate) = process::closed_friendly_gate(w, id, first) {
                process::gate_met(w, gate);
            }
            wait(w, id);
            return false;
        }
        Outcome::MovingBlocker => {
            // spec: S-0207 claim 15 table T4 (moving blocker: S-0212 claim 22)
            blocked_step(w, id);
            return false;
        }
        outcome @ (Outcome::FriendlyObstacle
        | Outcome::EnemyObstacle
        | Outcome::StationaryFriendly) => {
            if !repeated {
                // spec: S-0207 claim 15 table T4 (first check: discard the path, search at once whatever the retry timer, then the repeated check)
                return search_and_recheck(w, id, u);
            }
            wait(w, id);
            if outcome == Outcome::StationaryFriendly {
                // spec: S-0207 claim 15 table T4 (repeated check, stationary friendly: give up, or a scatter request to the cell)
                // spec: S-0207 Edge cases (`quirks.drive_giveup_ignores_contact`: the step check's give-up test does not ask about contact)
                let contact = !r.quirks.drive_giveup_ignores_contact;
                if give_up_test(w, id, contact) {
                    give_up(w, id);
                } else {
                    request_scatter(w, id, first);
                }
            } else {
                // spec: S-0207 claim 15 table T4 (repeated check, obstacle: wait, and attack what blocks)
                attack_obstacle(w, id, first);
            }
            return false;
        }
        Outcome::CloakedBlocker => {
            // spec: S-0207 claim 15 table T4 (cloaked blocker); S-0516 claim 11 (e) (the cell's ground-layer cloaked objects start uncloaking)
            crate::cloak::machine::blocked_reveal(w, first);
            if repeated {
                give_up(w, id);
                return false;
            }
            discard_path(w, id);
            wait(w, id);
            // spec: S-0207 claim 15 table T4 (the fresh search on the same tick only when the path retry timer has run out); S-0212 claim 21 (a changed destination has ended it)
            if !path::waits(w, id) {
                return search_and_recheck(w, id, u);
            }
            return false;
        }
        Outcome::Blocked => {
            if repeated {
                // spec: S-0207 claim 15 table T4 (repeated check, blocked: it gives up the move)
                give_up(w, id);
                return false;
            }
            // design: C7-P4 stalled blockers (a step blocked by a unit with a destination, the close case of S-0212 claim 27 among them, starts the blockage timer as a moving blocker does, so a deadlock of such steps is seen)
            if !r.quirks.path_through_stalled_blockers
                && w.cells.list(first, Layer::Ground).iter().any(|&b| {
                    b != id
                        && w.obj(b).is_some_and(|x| {
                            matches!(x.kind, Kind::Vehicle | Kind::Infantry) && x.dest.is_some()
                        })
                })
                && let Some(ob) = w.obj_mut(id)
            {
                ob.path.blocked_since.get_or_insert(t);
            }
            // spec: S-0207 claim 15 table T4 and S-0212 claim 22 (first check, blocked: clear the stored path, a fresh search in mode 0 on the same tick whatever the retry timer, then the repeated check)
            return search_and_recheck(w, id, u);
        }
    }
    // spec: S-0212 claim 20 (the driving locomotor recomputes as a step begins with no further step stored after it, once the step check of that step's cell has given clear, heading point beyond 512; a two-cell curve over the last two stored steps makes none)
    // The new path of a recomputation with the switch on, kept for T5's moving-blocker row.
    let mut refreshed: Option<Vec<u8>> = None;
    if refresh && steps_len == 1 && refresh_due(w, id, first) {
        let Some((old, keep_pos)) = w.obj(id).map(|o| (o.path.steps.clone(), o.pos)) else {
            return false;
        };
        let found = if u.train {
            // spec: S-0212 claim 20 (for a train type the step in progress is kept on purpose: the search starts where that step leads)
            path::compute_from(w, id, Mode::Fresh, first) == Search::Found
        } else {
            path::compute(w, id, Mode::Fresh) == Search::Found
        };
        let Some(ob) = w.obj_mut(id) else {
            return false;
        };
        ob.pos = keep_pos;
        let new = std::mem::take(&mut ob.path.steps);
        match new.first() {
            Some(&nd) if found && u.train => {
                // spec: S-0212 claim 20 (a train's search result is stored after the step in progress, still up to 24 steps in total, so the quirk does not arise; the step and the result's first step choose the track as the current and next step of S-0207 claim 7)
                e = Some(nd);
                ob.path.steps = std::iter::once(d).chain(new).take(path::STORED).collect();
            }
            Some(&nd) if found => {
                if r.quirks.path_refresh_keeps_old_step {
                    // spec: S-0212 claim 20 (switch on: the unit still takes the old step and the new path's first step is dropped; the old step and the new path's second step choose the track as the current and next step of S-0207 claim 7)
                    e = new.get(1).copied();
                    ob.path.steps = std::iter::once(d)
                        .chain(new.iter().skip(1).copied())
                        .collect();
                    refreshed = Some(new);
                } else {
                    // spec: S-0212 claim 20 and Edge cases (quirks.path_refresh_keeps_old_step off: the unit takes the new path's first step instead of the old one, after a turn when it does not face it, S-0207 claim 6; that step is checked without a recomputation of its own)
                    ob.path.steps = new;
                    if facing != facing_of(nd) {
                        turn_in_place(w, id, u, nd);
                        return false;
                    }
                    return step_check_with(w, id, u, repeated, no_curve, false);
                }
            }
            _ => {
                // design: S-0212 claim 20 (a search that finds nothing gives no new path, so the old step is taken in either switch position)
                ob.path.steps = old;
            }
        }
    }
    // spec: S-0207 claim 7 (the next step chooses the track; crush mode drives straight)
    let second = neighbour(first, e.unwrap_or(d));
    let crush = crush_mode(w, id, u, first, second);
    // spec: S-0207 claim 15 (after the search of T5's obstacle row the step check cannot begin a two-cell curve)
    let mut use_e = if crush || no_curve { None } else { e };
    let (_, two) = tracks::shape(d, use_e);
    if two {
        // spec: S-0207 claim 15 table T5 (the second cell of a curve, checked after the first gave clear)
        let outcome = checked_outcome(w, id, u, first, second);
        trace::step(w, id, trace::Mover::Drive, first, second, outcome, repeated);
        match outcome {
            Outcome::Clear => {}
            Outcome::MovingBlocker => {
                // spec: S-0207 claim 7 and table T5 (moving blocker: the straight or diagonal track into the first cell; path kept)
                use_e = None;
                if let Some(new) = refreshed.take() {
                    // spec: S-0212 claim 20 (after a recomputation, T5's moving-blocker row takes the new path's first step from the unit's cell instead, after a turn when the unit does not face it and a step check of the cell it enters; no step of the new path is dropped)
                    let nd = new[0];
                    if let Some(ob) = w.obj_mut(id) {
                        ob.path.steps = new;
                    }
                    if nd != d {
                        if facing != facing_of(nd) {
                            turn_in_place(w, id, u, nd);
                            return false;
                        }
                        return step_check_with(w, id, u, repeated, true, false);
                    }
                }
            }
            Outcome::ClosedFriendlyGate => {
                // spec: S-0207 table T5 (closed friendly gate: the gate is told to open; path discarded, stop at once with ρ = 0)
                if let Some(gate) = process::closed_friendly_gate(w, id, second) {
                    process::gate_met(w, gate);
                }
                stop_at_once(w, id);
                return false;
            }
            Outcome::FriendlyObstacle | Outcome::EnemyObstacle => {
                // spec: S-0207 table T5 (obstacle: discard the path; a fresh search once the retry timer has run out)
                discard_path(w, id);
                wait(w, id);
                // spec: S-0212 claim 21 (a changed destination has ended the retry timer)
                if !path::waits(w, id) && fresh_search(w, id, u) == Search::Found {
                    // spec: S-0207 claim 15 (after T5's obstacle row: the look at the new first cell, then, facing the new first step, a step check of the same kind that begins only a straight or diagonal track; not facing it, it turns and makes no step check)
                    let Some(nd) = w.obj(id).and_then(|x| x.path.steps.first().copied()) else {
                        return false;
                    };
                    if w.obj(id).is_none_or(|x| x.dest.is_none()) {
                        return false;
                    }
                    // spec: S-0207 claim 15 (a vehicle whose next cell holds an allied closed gate waits without a track and without turning until the gate is open, whether or not it faces the step; the look at the first cell has told the gate to open)
                    if process::closed_friendly_gate(w, id, neighbour(here, nd)).is_some() {
                        return false;
                    }
                    if w.obj(id).is_some_and(|x| x.body.value(t) != facing_of(nd)) {
                        turn_in_place(w, id, u, nd);
                        return false;
                    }
                    return step_check(w, id, u, repeated, true);
                }
                return false;
            }
            // design: C7-P7, S-0207 table T5. A re-path around a
            // standing unit may start with a single safe step. A
            // second-cell obstruction must not undo that detour.
            Outcome::StationaryFriendly
                if check_clearance
                    && w.obj(id).is_some_and(|o| o.path.blocked_since.is_some())
                    && clearance::check_exits(w, id, here, Mode::Avoid) =>
            {
                use_e = None;
            }
            Outcome::StationaryFriendly => {
                if !repeated {
                    // spec: S-0207 table T5 (stationary friendly, first check: as in T4)
                    return search_and_recheck(w, id, u);
                }
                // spec: S-0207 table T5 (repeated check: the give-up test of F7 without contact, or the request to the second cell; stop at once)
                if give_up_test(w, id, false) {
                    give_up(w, id);
                } else {
                    request_scatter(w, id, second);
                }
                stop_at_once(w, id);
                return false;
            }
            Outcome::CloakedBlocker => {
                // spec: S-0207 table T5 (cloaked blocker: as in T4); S-0516 claim 11 (e)
                crate::cloak::machine::blocked_reveal(w, second);
                if repeated {
                    give_up(w, id);
                    return false;
                }
                discard_path(w, id);
                wait(w, id);
                // spec: S-0207 table T5 (cloaked blocker: as in T4); S-0212 claim 21 (a changed destination has ended the retry timer)
                if !path::waits(w, id) {
                    return search_and_recheck(w, id, u);
                }
                return false;
            }
            Outcome::Blocked => {
                if repeated {
                    // spec: S-0207 table T5 (repeated check, blocked: it gives up the move)
                    give_up(w, id);
                    return false;
                }
                // spec: S-0207 table T5 (blocked: discard the path and search at once)
                return search_and_recheck(w, id, u);
            }
        }
    }
    // design: C7-P7, S-0207 claim 15. When a turn would cross a track
    // already in use, take only its first step if that is safe. Otherwise
    // wait without consuming the path or building up a burst of speed.
    if check_clearance && clearance::blocker(w, id, d, use_e).is_some() {
        if !two || clearance::blocker(w, id, d, None).is_some() {
            clearance::wait_for_clearance(w, id);
            return false;
        }
        use_e = None;
    }
    // design: C7-P7, S-0520 claim 6. Only a committed step takes the
    // crate. A vehicle waiting for a crossing must leave it in place.
    if check_clearance && crate::crates::pickup(w, id, first) {
        discard_path(w, id);
        return false;
    }
    let (_, two) = tracks::shape(d, use_e);
    let target_cell = if two { second } else { first };
    let target = (256 * target_cell.x + 128, 256 * target_cell.y + 128); // spec: S-0204 claim 3 (a cell centre: (256x + 128, 256y + 128))
    let cells = if two {
        vec![first, second]
    } else {
        vec![first]
    };
    // spec: S-0207 claim 7 (a straight or diagonal track takes one stored step, a two-cell curve two)
    let used = if two { 2 } else { 1 };
    let rho_t = target_fraction(w, id, u, first);
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps.drain(..used.min(ob.path.steps.len()));
        if let Some(dd) = ob.drive.as_mut() {
            dd.track = Some(Track {
                d,
                e: use_e,
                target,
                target_cell,
                // spec: S-0207 claim 24 (the heading point receives the vehicle's current world height when the track begins, before any progress: an exact copy, no terrain sampling or deck lift)
                height: ob.pos.z,
                next: 0,
                last: (ob.pos.x, ob.pos.y),
                cells: cells.clone(),
                crush,
                exit: false,
                bunker: None,
            });
            dd.rho_t = rho_t;
        }
        // spec: S-0212 claim 22 (a blockage ends once the unit has taken a step again)
        ob.path.blocked_since = None;
    }
    // spec: S-0209 claim 1 (a step sets the flag of the cell it enters at once; a two-cell curve both cells)
    claim_track(w, id, &cells);
    // spec: S-0210 claim 7 (a crusher warns the infantry of the first cell each time it begins a track, crush mode or not)
    if occupancy::is_crusher(w, id) {
        crate::crush::warn_ahead(w, id, first);
    }
    true
}

/// Whether the recomputation of S-0212 claim 20 is due as the track that
/// ends in `target_cell` begins: the searched point, the one installed at
/// the assignment (S-0207 claim 29), is more than 512 leptons away and not
/// in that cell.
fn refresh_due(w: &World, id: ObjectId, target_cell: CellXY) -> bool {
    // spec: S-0207 claim 29 (r92, Q-3353: the distance of more than 512 leptons that starts S-0212 claim 20's recomputation is measured to the installed point)
    let (Some(hp), Some(pos)) = (measured_point(w, id), w.obj(id).map(|o| o.pos)) else {
        return false;
    };
    let r = w.rules();
    let dx = i64::from(hp.x - pos.x);
    let dy = i64::from(hp.y - pos.y);
    let dz = i64::from(hp.z - pos.z);
    // spec: S-0212 F6c (the heading point more than 512 leptons away)
    let dist = root_floor(
        (dx * dx + dy * dy + dz * dz) as u64,
        r.quirks.table_root_distance,
        r.mode,
    );
    // spec: S-0212 claim 20 (the heading point more than 512 leptons away)
    dist > 512 && hp.cell() != target_cell
}

/// A vehicle that waits gets no track on this tick and its budget is
/// emptied (S-0207 claims 3 and 15).
fn wait(w: &mut World, id: ObjectId) {
    set_budget_zero(w, id);
}

/// Discards the stored path.
pub(crate) fn discard_path(w: &mut World, id: ObjectId) {
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps.clear();
    }
}

/// Discards the path and stops at once with ρ = 0 (S-0207 table T5).
fn stop_at_once(w: &mut World, id: ObjectId) {
    discard_path(w, id);
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        // spec: S-0207 table T5 (it discards its stored path and stops at once with ρ = 0)
        d.rho = F64::ZERO;
        d.budget = 0;
    }
}

/// A first check's reaction to an obstacle or stationary friends (S-0207
/// table T4): the stored path is discarded, a fresh search is made at once,
/// and when it finds a path the repeated check follows on the same tick if
/// the vehicle faces the new step.
fn search_and_recheck(w: &mut World, id: ObjectId, u: &UnitRules) -> bool {
    let t = w.tick;
    discard_path(w, id);
    wait(w, id);
    if fresh_search(w, id, u) != Search::Found {
        return false;
    }
    let Some(o) = w.obj(id) else { return false };
    let Some(&d) = o.path.steps.first() else {
        return false;
    };
    // spec: S-0207 claim 15 (the repeated check follows on that tick when the vehicle faces the step)
    if o.body.value(t) != facing_of(d) || o.dest.is_none() {
        return false;
    }
    step_check(w, id, u, true, false)
}

/// A fresh search (S-0212 claim 20) and, when it finds a path, the look at
/// the first cell of the new path (S-0207 claim 15).
fn fresh_search(w: &mut World, id: ObjectId, u: &UnitRules) -> Search {
    let res = path::compute(w, id, Mode::Fresh);
    if res != Search::Found {
        path::failed(w, id, res, false);
        return res;
    }
    if crate::refresh::stopped(w, id) {
        // spec: S-0402 claim 10a (A chrono miner: a substitute the computation adopted got claim 27's fallback; the miner stops and the substitute is not driven to)
        if let Some(ob) = w.obj_mut(id) {
            ob.path.steps.clear();
        }
        return Search::SearchFailed;
    }
    first_cell_look(w, id, u);
    res
}

/// The look at the first cell of a new path (S-0207 claim 15).
fn first_cell_look(w: &mut World, id: ObjectId, u: &UnitRules) {
    let Some(o) = w.obj(id) else { return };
    let Some(&d) = o.path.steps.first() else {
        return;
    };
    let (here, owner) = (o.pos.cell(), o.owner);
    let cell = neighbour(here, d);
    // spec: S-0207 claim 15 (first cell of a new path: an allied closed gate is told to open)
    if let Some(gate) = process::closed_friendly_gate(w, id, cell) {
        process::gate_met(w, gate);
    }
    // spec: S-0207 claim 15 (stationary friendly, not a train, the object nearest the cell's centre allied)
    if u.train || checked_outcome(w, id, u, here, cell) != Outcome::StationaryFriendly {
        return;
    }
    // spec: S-0207 claim 15 (the deck layer when z > H + 208 in exact integer leptons)
    let Some(near) = nearest_object(w, id, cell, 208) else {
        return;
    };
    let near_owner = w.obj(near).and_then(|x| x.owner);
    if !w.allied(owner, near_owner) {
        return;
    }
    // spec: S-0207 claim 15 and F7 (the look's give-up test adds contact with nothing)
    if give_up_test(w, id, true) {
        give_up(w, id);
    } else {
        request_scatter(w, id, cell);
    }
}

/// The nearest object of the look at a new path's first cell `c` (S-0207
/// claim 15, F8), looked for in the deck layer when the vehicle's world
/// height is more than `deck_above` leptons (208 for driving, 312 for
/// hovering, S-0503 claim 12) above the surface height at the cell's
/// centre, otherwise in the ground layer. Only infantry units, vehicles,
/// aircraft and buildings take part; each one's distance dₙ is measured
/// along the map from the top corner of the cell holding its position;
/// the smallest dₙ wins, ties to the object listed first.
pub(crate) fn nearest_object(
    w: &World,
    id: ObjectId,
    c: CellXY,
    deck_above: i32,
) -> Option<ObjectId> {
    let o = w.obj(id)?;
    let cx = 256 * c.x + 128; // spec: S-0204 claim 3 (a cell centre: (256x + 128, 256y + 128))
    let cy = 256 * c.y + 128; // spec: S-0204 claim 3 (a cell centre)
    let h = w.surface_at(cx, cy);
    let layer = if o.pos.z > h + deck_above {
        Layer::Deck
    } else {
        Layer::Ground
    };
    let mut best: Option<(u64, ObjectId)> = None;
    for &x in w.cells.list(c, layer) {
        let Some(ob) = w.obj(x) else { continue };
        // spec: S-0207 claim 15 (only infantry units, vehicles, aircraft and buildings take part; the vehicle itself is not left out)
        if !matches!(
            ob.kind,
            Kind::Infantry | Kind::Vehicle | Kind::Aircraft | Kind::Building
        ) {
            continue;
        }
        let dist = nearest_distance(w, ob.pos.x, ob.pos.y);
        // spec: S-0207 claim 15 and F8 (the smallest dₙ, compared as integers; ties to the one listed first, in S-0209 claim 13's listing order)
        if best.is_none_or(|(b, _)| dist < b) {
            best = Some((dist, x));
        }
    }
    best.map(|b| b.1)
}

/// The distance dₙ of S-0207 F8 for an object at (`x`, `y`) in leptons:
/// ⌊r(u² + w²)⌋ with u = x mod 256 and w = y mod 256 (from 0 to 255), the
/// position within the cell holding it measured from that cell's top
/// corner; heights play no part.
pub fn nearest_distance(w: &World, x: i32, y: i32) -> u64 {
    let r = w.rules();
    // spec: S-0207 F8 (u = x mod 256, w = y mod 256, each the residue from 0 to 255)
    let (mut u, mut v) = (i64::from(x.rem_euclid(256)), i64::from(y.rem_euclid(256)));
    if !r.quirks.drive_nearest_from_top_corner {
        // spec: S-0207 F8 (`quirks.drive_nearest_from_top_corner` off: (x mod 256) − 128 and (y mod 256) − 128, from the centre)
        u -= 128; // spec: S-0207 F8 (switch off: (x mod 256) − 128)
        v -= 128; // spec: S-0207 F8 (switch off: (y mod 256) − 128)
    }
    // spec: S-0207 F8 (dₙ = ⌊r(n)⌋ with S-0204's table square root; `quirks.table_root_distance` off: ⌊√n⌋)
    root_floor((u * u + v * v) as u64, r.quirks.table_root_distance, r.mode)
}

/// The give-up test of S-0207 F7; `contact` adds the condition that the
/// vehicle is in contact with nothing.
pub(crate) fn give_up_test(w: &World, id: ObjectId, contact: bool) -> bool {
    let Some(o) = w.obj(id) else { return false };
    let r = w.rules();
    // spec: S-0207 claim 15 and Terms (the give-up test measures to the move destination)
    let Some(dest) = move_destination(w, id) else {
        return false;
    };
    let dx = i64::from(dest.x - o.pos.x);
    let dy = i64::from(dest.y - o.pos.y);
    let dz = i64::from(dest.z - o.pos.z);
    // spec: S-0207 F7 (dₘ of F5 below the close-enough distance)
    let dm = root_floor(
        (dx * dx + dy * dy + dz * dz) as u64,
        r.quirks.table_root_distance,
        r.mode,
    ) as i64;
    let tunnel = w
        .cells
        .cell(o.pos.cell())
        .is_some_and(|c| c.land == land::TUNNEL);
    // spec: S-0207 F7 (dₘ < C, |zᵈ − zᵛ| < 208, the vehicle's own cell not a tunnel)
    dm < i64::from(r.general.close_enough)
        && dz.abs() < 208
        && !tunnel
        && (!contact || o.contact.is_none())
}

/// Giving up the move (S-0207 Terms): no track on this tick; with approach
/// destinations it stops and falls back to rest (S-0215 claim 13),
/// otherwise its destination is removed.
pub(crate) fn give_up(w: &mut World, id: ObjectId) {
    trace::record(w, id, || trace::What::GaveUp);
    let approach = w.obj(id).is_some_and(|o| !o.queued_dests.is_empty());
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps.clear();
        ob.dest = None;
        if let Some(d) = ob.drive.as_mut() {
            // spec: S-0207 claim 11 (a vehicle at a track target with no further step is at rest: ρ = 0)
            d.rho = F64::ZERO;
            d.budget = 0;
        }
    }
    if approach {
        // spec: S-0207 Terms (giving up with approach destinations: it stops and falls back to rest)
        crate::process::fall_back(w, id, false);
    }
}

/// The scatter request of a blocked vehicle (S-0207 claim 15): no threat
/// point, forced and move-anywhere, to every object listed in the cell layer
/// it drives on.
pub(crate) fn request_scatter(w: &mut World, id: ObjectId, c: CellXY) {
    trace::record(w, id, || trace::What::AskedRoom { cell: c });
    let Some(o) = w.obj(id) else { return };
    let deck = w.cells.idx(c).is_some_and(|i| w.cells.deck[i]);
    let cell_level = w.cells.cell(c).map_or(0, |x| i32::from(x.level));
    // spec: S-0207 claim 15 (the vehicle's height level trunc(z / 104), rounded toward zero)
    let level = o.pos.z / 104;
    // spec: S-0207 claim 15 (the deck layer of a high-bridge cell when the levels differ by 3 or more)
    let layer = if deck && (level - cell_level).abs() >= 3 {
        Layer::Deck
    } else {
        Layer::Ground
    };
    if !w.rules().quirks.drive_duplicate_scatter_request {
        // spec: S-0207 Edge cases (quirks.drive_duplicate_scatter_request off: of one vehicle's requests to the same cell and layer in a tick only the earliest is sent)
        let tick = w.tick;
        let Some(o) = w.obj_mut(id) else { return };
        // A hovering vehicle keeps its own record of the tick's requests (S-0503 claim 12).
        let requests = match (o.drive.as_mut(), o.hover.as_mut()) {
            (Some(d), _) => &mut d.requests,
            (None, Some(h)) => &mut h.requests,
            (None, None) => return,
        };
        let sent = requests.get_or_insert_with(|| (tick, Vec::new()));
        if sent.0 != tick {
            *sent = (tick, Vec::new());
        }
        if sent.1.contains(&(c, layer)) {
            return;
        }
        sent.1.push((c, layer));
    }
    crate::scatter::cell_request(
        w,
        c,
        layer,
        crate::scatter::ScatterRequest {
            threat: None,
            forced: true,
            anywhere: true,
        },
    );
}

/// The target of a vehicle refused by an obstacle at its repeated check
/// (S-0207 table T4): the first object listed in the cell when the
/// vehicle's house is not allied with it, else, with no object listed, the
/// cell's wall whatever its owner. It attacks by an override (S-0215 claim
/// 10).
pub(crate) fn attack_obstacle(w: &mut World, id: ObjectId, c: CellXY) {
    let Some(owner) = w.obj(id).map(|o| o.owner) else {
        return;
    };
    let r = w.rules_arc();
    let reference = occupancy::reference_level(w, id);
    let layer = occupancy::layers_for(w, c, reference).0;
    let target = match w.cells.list(c, layer).first().copied() {
        // spec: S-0207 table T4 (the first listed object when its house is not allied; a terrain object is never allied)
        Some(f) => {
            let fo = w.obj(f);
            let allied = fo.is_some_and(|x| x.kind != Kind::Terrain && w.allied(owner, x.owner));
            // design: #439 (dummy mode: another house's vehicle never attacks a dummy-mode house's object in its way)
            let spared = fo.is_some_and(|x| w.dummy_spares(owner, x.owner));
            (!allied && !spared).then_some(Target::Object(f))
        }
        // spec: S-0207 table T4 (no object listed: the cell's wall, whatever its owner)
        // spec: S-0009 claim 12 (the value 255 means no overlay: walls::is_wall tests it first)
        None => w
            .cells
            .cell(c)
            .filter(|cell| crate::walls::is_wall(w, cell.overlay))
            .map(|_| Target::Cell(c)),
    };
    let Some(target) = target else { return };
    let q = r.quirks;
    if let Some(ob) = w.obj_mut(id) {
        // spec: S-0215 claim 10 (an override puts the target and destination aside and replaces them)
        if ob.beh.override_with(
            Behaviour::Attack,
            q.refused_override_retargets,
            q.override_suspends_queued,
        ) {
            ob.beh.aside = Some((ob.target, ob.dest));
            ob.target = Some(target);
            // spec: S-0309 claim 24 (a target set by an override is not an opportunity target) and S-0518 claim 15 (the charging mark clears at an ordinary target change)
            ob.combat.opportunity = false;
            ob.combat.charging = false;
            // spec: S-0207 claim 15 (the override gives no destination: the move destination is put aside until the override is reverted)
            ob.dest = None;
            ob.path.steps.clear();
        }
    }
    // spec: S-0301 claim 5, Moment of a retarget's let-go (revision 67, Q-2246: at the change of the firer's target)
    crate::emitters::retarget_let_go(w, id);
}

/// Crush mode (S-0207 claim 7).
fn crush_mode(w: &World, id: ObjectId, u: &UnitRules, first: CellXY, second: CellXY) -> bool {
    let r = w.rules();
    let all = u.zone == MovementZone::CrusherAll;
    let overlay_crush = |c: CellXY, walls: bool| -> bool {
        w.cells.cell(c).is_some_and(|cell| {
            // spec: S-0009 claim 12 (the value 255 means no overlay, not an index into the overlay type list)
            cell.overlay != NO_OVERLAY
                && r.overlays
                    .get(usize::from(cell.overlay))
                    .is_some_and(|o| o.crushable || (walls && all && o.wall))
        })
    };
    // spec: S-0607 claims 22 and 23 (a seized unit's stand-in, not its own type's locomotor, is the one that moves it)
    if crate::lift::current_locomotor(w, id) == Some(Locomotor::Ship) {
        // spec: S-0210 claim 9 (the ship locomotor's crush mode: the first cell, whose entry outcome is clear here, or the second holds a crushable overlay or, for crusher-all, a wall overlay; never set by a vehicle)
        return overlay_crush(first, true) || overlay_crush(second, true);
    }
    // spec: S-0207 claim 7 (the second cell: a crushable overlay, or for crusher-all a wall or a vehicle)
    let second_vehicle = all
        && w.cells.list(second, Layer::Ground).iter().any(|&x| {
            x != id
                && w.obj(x)
                    .is_some_and(|o| o.kind == crate::rules::Kind::Vehicle)
        });
    // spec: S-0207 claim 7 (the first cell: a crushable overlay, or for crusher-all a wall; a vehicle there does not count)
    overlay_crush(second, true) || second_vehicle || overlay_crush(first, true)
}

/// A driving, ship or hovering unit's next step is blocked by a moving
/// blocker (S-0212 claim 22, S-0207 table T4, S-0503 table T1).
pub(crate) fn blocked_step(w: &mut World, id: ObjectId) {
    let t = w.tick;
    let Some(o) = w.obj(id) else { return };
    let (since, retry_at) = (o.path.blocked_since.unwrap_or(t), o.path.retry_at);
    if let Some(ob) = w.obj_mut(id) {
        ob.path.blocked_since = Some(since);
        if let Some(dd) = ob.drive.as_mut() {
            dd.budget = 0;
        }
    }
    let waiting = path::delay_runs(w, id);
    trace::record(w, id, || trace::What::Blocked {
        since,
        waiting_until: waiting.then_some(retry_at),
    });
    // spec: S-0212 claim 22 (a re-path for a blocked next step waits for the retry delay); claim 21 (a changed destination has ended it)
    if path::waits(w, id) {
        return;
    }
    let delay = w.rules().general.blockage_delay;
    // spec: S-0212 claim 22 (mode 1 while the blockage timer runs, mode 2 once it has run out)
    let mode = if t.wrapping_sub(since) >= delay {
        Mode::Avoid
    } else {
        Mode::Blocked
    };
    let res = path::compute(w, id, mode);
    let r = w.rules().general.retry_delay;
    match res {
        Search::GateFailed => path::failed(w, id, res, true),
        other => {
            // spec: S-0212 claim 21 (after a re-path for a blocked step the delay R starts again; a failed search that clears the destination ends it again for the driving locomotor, path::failed)
            if let Some(ob) = w.obj_mut(id) {
                path::start_delay(ob, t, r);
            }
            if other == Search::SearchFailed {
                path::failed(w, id, other, true);
            }
        }
    }
}

/// [`spend`], then at a reached track target the arrival-time stop of
/// S-0207 claim 19 (a): when its conditions hold the vehicle clears its
/// destination and discards its remaining steps, keeping its target, so
/// it begins no further track.
fn spend_and_stop(w: &mut World, id: ObjectId) -> bool {
    let ended = spend(w, id);
    // spec: S-0507 claim 6 (arriving at the cell of the transport it is entering: it boards, or is turned away)
    if ended && crate::transport::arrival(w, id) {
        return true;
    }
    // spec: S-0605 claim 8 (reaching a cell of the vehicle absorber it is entering: it goes in, or is refused)
    if ended && crate::structures::absorb::vehicle_arrival(w, id) {
        return true;
    }
    // spec: S-0603 claim 5 (a cell-arrival update in a cell of the building it is eaten by: it is consumed)
    if ended && crate::structures::grinder::vehicle_arrival(w, id) {
        return true;
    }
    if ended {
        // spec: S-0314 claim 17 (reaching the docking-point cell during movement: the depot's movement-arrival exchange)
        crate::depot::movement_arrival(w, id);
        // spec: S-0606 claim 5 (reaching the docking cell of the bunker it is in contact with: arrival)
        crate::structures::bunker::arrival(w, id);
    }
    // spec: S-0207 claim 19 (a) (at a track target, not between track targets; it does not wait for a behaviour processing)
    if ended
        && crate::walk::arrival_stop_holds(w, id)
        && let Some(ob) = w.obj_mut(id)
    {
        // spec: S-0207 claim 19 (a) (it clears its destination and discards all remaining path steps; it keeps its target)
        ob.dest = None;
        ob.path.steps.clear();
    }
    if ended {
        // spec: S-0417 claims 7 and 8 (a driving vehicle's cell-arrival update: reaching a track target, also when a further track follows in the same tick, Q-0223)
        crate::econ::release::arrival(w, id);
    }
    ended
}

/// Puts a released vehicle on the exit track towards cell `e`'s centre
/// (S-0417 claims 5 and 6), without a path search.
pub fn begin_exit_track(w: &mut World, id: ObjectId, e: CellXY) {
    let mode = w.rules().mode;
    let Some(o) = w.obj(id) else { return };
    let (x, y) = (o.pos.x, o.pos.y);
    // spec: S-0417 F3 (E's centre: (256 Ex + 128, 256 Ey + 128) leptons)
    let target = (256 * e.x + 128, 256 * e.y + 128);
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps.clear();
        if let Some(dd) = ob.drive.as_mut() {
            dd.track = Some(Track {
                // spec: S-0417 Constants (exit track facing 64: map east, step direction 2)
                d: 2,
                e: None,
                target,
                target_cell: e,
                // spec: S-0207 claim 24 and S-0417 claim 5 (the factory exit track's heading point stores world height 0, not the starting, terrain or deck height, with no deck lift)
                height: 0,
                next: 0,
                last: (x, y),
                cells: vec![e],
                crush: false,
                exit: true,
                bunker: None,
            });
            dd.turning_in_place = false;
            dd.turn = None;
            // spec: S-0417 claim 6 and Constants (the exit-track instruction sets the target fraction to 1.0)
            dd.rho_t = F64::from_i64(1, mode);
            // spec: S-0207 claim 25 and S-0417 claim 5 (a successful driving exit-track instruction supplies the locomotor destination point at E's horizontal centre with height 0)
            dd.goal = Some(Pos::new(target.0, target.1, 0));
            dd.for_dest = ob.dest;
        }
    }
    // spec: S-0209 claim 1 (a step sets the flag of the cell it enters at once)
    claim_track(w, id, &[e]);
}

/// Sets the flags of a track's cells, in order (S-0209 claim 1): each in
/// the record of the cell layer the vehicle's position will be in there,
/// by S-0207 claim 5's rule from the cell before it. So a step onto the
/// deck sets the deck flag and a step off it the ground flag, the records
/// the flags are later cleared from and that the step's own entry check
/// reads (S-0209 Terms, *cell layer*).
fn claim_track(w: &mut World, id: ObjectId, cells: &[CellXY]) {
    let Some(o) = w.obj(id) else { return };
    let (mut prev, mut layer) = (o.pos.cell(), o.layer);
    for &c in cells {
        layer = entered_layer(w, prev, c, layer);
        claim(w, id, c, layer);
        prev = c;
    }
}

/// Puts a vehicle on a tank bunker's entry or release track toward
/// `target` (S-0606 claims 6, 12 and 13), without a path search: ρₜ and ρ
/// are set to 1.0 and no locomotor destination point is supplied.
pub fn begin_bunker_track(
    w: &mut World,
    id: ObjectId,
    kind: crate::structures::bunker::BunkerTrack,
    target: Pos,
) {
    let mode = w.rules().mode;
    let t = w.tick;
    let Some(o) = w.obj(id) else { return };
    let (x, y) = (o.pos.x, o.pos.y);
    let facing = o.body.value(t);
    let cell = target.cell();
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps.clear();
        if let Some(dd) = ob.drive.as_mut() {
            dd.track = Some(Track {
                // nocite: the step direction of the body facing, read by nothing on a bunker track
                d: glasnost_num::geom::n_step(facing, 8) as u8,
                e: None,
                // spec: S-0606 tables T1 and T2 (the track target: the reference point, or F4)
                target: (target.x, target.y),
                target_cell: cell,
                // spec: S-0606 F4 (height: the reference point's own)
                height: target.z,
                next: 0,
                last: (x, y),
                cells: vec![cell],
                crush: false,
                exit: false,
                bunker: Some(kind),
            });
            dd.turning_in_place = false;
            dd.turn = None;
            // spec: S-0606 claims 6, 12 and 13 (ρₜ and ρ set to 1.0)
            dd.rho_t = F64::from_i64(1, mode);
            dd.rho = F64::from_i64(1, mode);
        }
    }
    // spec: S-0209 claim 1 (a step sets the flag of the cell it enters at once)
    claim_track(w, id, &[cell]);
}

/// Spends the budget on the current track (S-0207 claims 3 to 5). Returns
/// whether the track ended.
fn spend(w: &mut World, id: ObjectId) -> bool {
    let r = w.rules_arc();
    let mode = r.mode;
    let Some(o) = w.obj(id) else {
        return false;
    };
    let Some(dd) = o.drive.as_ref() else {
        return false;
    };
    // The vehicle and its track as the spending begins, which it reads.
    let (pos, budget, between_steps) = (o.pos, dd.budget, dd.between_steps);
    let Some(tr) = dd.track.as_ref() else {
        return false;
    };
    let pts = tr.view();
    let tr_next = tr.next as usize;
    let (target, target_cell, crush, last0) = (tr.target, tr.target_cell, tr.crush, tr.last);
    let release_at = tr.e.and_then(|e| tracks::release_point(tr.d, e));
    let first_cell = tr.cells.first().copied();
    let remaining = pts.len() - tr_next + 1; // the target included
    let mut a = budget;
    // spec: S-0207 claim 3 (k = 0 when A ≤ 7, else the largest k with A − 7k ≥ 1, at most the points left)
    let k = if a <= 7 {
        0
    } else {
        (((a - 1) / 7) as usize).min(remaining)
    };
    a -= 7 * k as i32; // spec: S-0207 claim 3 (7 of the budget per point)
    let mut next = tr_next + k;
    let mut last = last0;
    if k > 0 && between_steps && pos.cell() != target_cell {
        // spec: S-0209 claim 1 (passing the first point of a track while between steps clears the flag of the cell it is leaving; a bunker track that ends in the cell it starts in leaves none, S-0606 tables T1 and T2)
        release(w, id, pos.cell());
        if let Some(d2) = w.obj_mut(id).and_then(|ob| ob.drive.as_mut()) {
            // spec: S-0209 Terms (between steps until it next advances along a track)
            d2.between_steps = false;
        }
    }
    if let Some(rp) = release_at
        && tr_next <= rp
        && next > rp
        && let Some(c) = first_cell
    {
        // spec: S-0209 claim 1 (reaching a curve's release point clears the flag of the curve's first cell)
        release(w, id, c);
    }
    if k > 0 {
        if next > pts.len() {
            // spec: S-0207 claim 3 (the track target reached: A′ = A + trunc(7 × (1 − m/11)))
            a += tracks::end_correction_from(pts.last());
            if let Some(d2) = w.obj_mut(id).and_then(|ob| ob.drive.as_mut()) {
                d2.budget = a;
                d2.track = None;
                d2.between_steps = true;
            }
            set_pos(w, id, target.0, target.1, true, crush);
            if let Some((_, _, f)) = pts.last() {
                set_facing(w, id, f);
            }
            // spec: S-0207 claim 25 (a qualifying track completion clears the locomotor destination point before the cell-arrival report)
            completion_clears_goal(w, id);
            // spec: S-0207 claim 30 (r103: an infantry destination is asked again when a track ends, after claim 25's completion row)
            ask_infantry_again(w, id);
            // spec: S-0516 claims 13 and 22 (arrival at the track target's cell centre is the completed-cell movement event: the sensor disc moves and a cloaked mover takes the adjacency check)
            crate::cloak::machine::cell_movement_completed(w, id);
            // spec: S-0409 claim 8 and Terms (a driving unit removes and adds its sight at the position reached on each arrival in a cell, the movement arrival update; not at a boundary crossing) and S-0207 claim 12 (reaching the track target is the cell-arrival update)
            crate::econ::shroud::refresh_sight(w, id);
            // spec: S-0402 claim 10 (second route: the arrival report at the track target, after the position and the cleared track, before cell-centre crushing and any next track)
            crate::econ::harvest::track_arrival(w, id);
            crate::crush::at_cell_centre(w, id);
            // spec: S-0207 claim 22 (reaching a track target raises the cell's entered-by tag, after the arrival report and cell-centre crushing; the cell it actually occupies)
            crate::objects::arrival_raise(w, id);
            return true;
        }
        let p: Point = pts.get(next - 1);
        let (x, y) = (target.0 + p.0, target.1 + p.1);
        // spec: S-0207 claim 5 (at a point: ground position target + displacement, height H, facing 256f)
        set_pos(w, id, x, y, true, crush);
        set_facing(w, id, p.2);
        last = (x, y);
    }
    if next > pts.len() {
        next = pts.len();
    }
    // spec: S-0207 claim 4 (between points: moved towards P when A ≥ 1 and P is not the end)
    if a >= 1 && next < pts.len() {
        let p = pts.get(next);
        let pp = (target.0 + p.0, target.1 + p.1);
        let cur = w.obj(id).map_or((0, 0), |o| (o.pos.x, o.pos.y));
        let q0 = if r.quirks.drive_subpoint_compounding {
            cur
        } else {
            last
        };
        // spec: S-0207 F4 (t = single(A × (1/7)), 1/7 the double nearest; both roundings by the mode)
        let seventh = crate::consts::SEVENTH;
        let tt = F64::from_i64(i64::from(a), mode)
            .mul(seventh, mode)
            .to_f32(mode)
            .to_f64();
        let ox = F64::from_i64(i64::from(pp.0 - q0.0), mode)
            .mul(tt, mode)
            .to_i32_common();
        let oy = F64::from_i64(i64::from(pp.1 - q0.1), mode)
            .mul(tt, mode)
            .to_i32_common();
        let qn = (q0.0 + ox, q0.1 + oy);
        let qc = cell_of(q0.0, q0.1);
        let pc = cell_of(pp.0, pp.1);
        let nc = cell_of(qn.0, qn.1);
        // spec: S-0207 claim 4 (Q′ in the cell of Q or P; else P when A > 3; else Q)
        let dest = if nc == qc || nc == pc {
            qn
        } else if a > 3 {
            pp
        } else {
            q0
        };
        if dest != cur {
            set_pos(w, id, dest.0, dest.1, false, crush);
        }
    }
    if let Some(d2) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d2.budget = a;
        if let Some(t2) = d2.track.as_mut() {
            t2.next = next as u32;
            t2.last = last;
        }
    }
    false
}

fn set_facing(w: &mut World, id: ObjectId, f: u8) {
    let t = w.tick;
    let keeps = w.rules().quirks.set_facing_keeps_target;
    if let Some(ob) = w.obj_mut(id) {
        // spec: S-0206 claim 12 (while driving, the body facing is set at once to the track's facing)
        ob.body.set(u16::from(f) * 256, t, keeps);
    }
}

/// Whether the vehicle's move goes on after a track ends: it has a stored
/// step and a destination.
fn move_goes_on(w: &World, id: ObjectId) -> bool {
    w.obj(id)
        .is_some_and(|o| o.dest.is_some() && !o.path.steps.is_empty())
}

/// One tick of a driving vehicle (S-0207 claim 12). Returns whether it
/// moved.
pub fn tick(w: &mut World, id: ObjectId) -> bool {
    let t = w.tick;
    let r = w.rules_arc();
    let Some(o) = w.obj(id) else {
        return false;
    };
    let Some(u) = r.unit(o.kind, o.type_index) else {
        return false;
    };
    if o.drive.is_none() {
        return false;
    }
    // spec: S-0207 claim 25 (a destination assigned or removed without the assignment hook is taken before the movement)
    take(w, id, false);
    let Some(o) = w.obj(id) else {
        return false;
    };
    let Some(dd) = o.drive.as_ref() else {
        return false;
    };
    // The vehicle as it stands after the take, which the update reads.
    let (on_track, turning_in_place) = (dd.track.is_some(), dd.turning_in_place);
    let (pos, no_dest, no_steps) = (o.pos, o.dest.is_none(), o.path.steps.is_empty());
    let before = (pos.x, pos.y);
    let cap = r.quirks.drive_track_end_cap;
    if on_track {
        // spec: S-0207 claim 12 (a tick begun on a track: one update, s earned once)
        update_rho(w, id, u);
        let s = crate::upgrades::step(w, id, progress(w, id, u)).commit(w, id);
        record_step(w, id, s);
        add_budget(w, id, s);
        let mut ended = spend_and_stop(w, id);
        let mut finished = usize::from(ended);
        while ended && move_goes_on(w, id) {
            // spec: S-0207 claim 12 (the move goes on: a second update, the next track begins this tick)
            if !begin_track(w, id, u) {
                break;
            }
            update_rho(w, id, u);
            ended = spend_and_stop(w, id);
            finished += usize::from(ended);
            // spec: S-0207 claim 12 (at most two tracks when the tick began on one; quirks.drive_track_end_cap)
            if cap && finished >= 2 {
                break;
            }
        }
        if ended && !move_goes_on(w, id) {
            arrive_or_rest(w, id);
        }
        own_cell_search(w, id, u, ended);
    } else {
        // spec: S-0207 claim 31 (r103: a driving vehicle holding a point has not arrived, even in that point's cell; the factory exit point with no order-level destination is searched for too)
        if no_dest && !point_in_own_cell(w, id) {
            if turning_in_place && let Some(d2) = w.obj_mut(id).and_then(|ob| ob.drive.as_mut()) {
                // spec: S-0207 claim 11 (revision 39, Q-1160 question 2: a destination cancelled during the pre-step turn leaves no heading point and no independent pre-step movement hold; the cancelled step is not taken; the cancellation neither stops the body's turn nor retargets it, so the body completes its existing turn without displacement) and S-0206 Terms (a vehicle standing still with neither a move destination nor a next point is not being moved, even while its body turns)
                d2.turning_in_place = false;
                d2.turn = None;
            }
            return false;
        }
        // spec: S-0207 claim 26 (the first locomotion update without an active track removes a cell goal in the vehicle's cell, and a guard goal at the exact point, in that update's tick; also the assignment tick when assignment precedes the update)
        if goal_cleanup(w, id) {
            return false;
        }
        // spec: S-0207 claims 27 and 28 (stopped by the dock fallback: no locomotor destination point, so no track begins until a later effective assignment supplies one)
        if crate::refresh::stopped(w, id) {
            if let Some(ob) = w.obj_mut(id) {
                ob.path.steps.clear();
            }
            return false;
        }
        if no_steps {
            // spec: S-0207 claim 30 (r103, Q-3373: no point at a locomotion update, an order-level destination held: its point is installed, after claim 26's rows, and no track begins in that update)
            if install_again(w, id) {
                return false;
            }
            // spec: S-0207 claim 29 (r92, Q-3353: the cell the searches look for, the installed point's)
            let goal = path::search_goal(w, id);
            // spec: S-0207 claim 31 (r103: a driving vehicle in its point's cell searches for that cell, which fails, S-0212 claim 12, and clears the point; a ship rests there as before)
            if goal.is_none() || (goal == Some(pos.cell()) && !driving(w, id)) {
                // spec: S-0207 claim 26 (a building goal in its supplied point's cell is kept: cell equality alone removes neither destination)
                arrive_or_rest(w, id);
                return false;
            }
            // spec: S-0212 claims 20 and 21 (a fresh search once the retry delay is over; r97: for the driving locomotor a destination changed to a different one or cleared has ended it)
            // spec: S-0207 claim 3 (without a path the vehicle is not due to begin a track: its budget is kept)
            if path::waits(w, id) {
                return false;
            }
            // spec: S-0207 claim 15 (a fresh search that finds a path looks at the new path's first cell)
            if fresh_search(w, id, u) != Search::Found {
                if goal == Some(pos.cell()) {
                    // spec: S-0314 claim 21 (r116, Q-3389: the failed own-cell search of a contacted driving vehicle in its docking-point cell counts as its movement arrival)
                    crate::depot::own_cell_failure(w, id);
                }
                return false;
            }
        }
        if !begin_track(w, id, u) {
            return false;
        }
        // spec: S-0207 claim 12 (a tick begun without a track: one update towards the new track, s once)
        update_rho(w, id, u);
        let s = crate::upgrades::step(w, id, progress(w, id, u)).commit(w, id);
        record_step(w, id, s);
        add_budget(w, id, s);
        let mut ended = spend_and_stop(w, id);
        let mut more = ended && move_goes_on(w, id);
        // spec: S-0207 claim 12 (a tick begun without a track finishes at most one; quirks.drive_track_end_cap off: no limit) and claim 11 (rest with ρ = 0 only when the last track worked on ended at a track target with no further step)
        while more && !cap {
            if !begin_track(w, id, u) {
                break;
            }
            update_rho(w, id, u);
            ended = spend_and_stop(w, id);
            more = ended && move_goes_on(w, id);
        }
        if ended && !move_goes_on(w, id) {
            arrive_or_rest(w, id);
        }
        own_cell_search(w, id, u, ended);
    }
    let after = w.obj(id).map_or(before, |o| (o.pos.x, o.pos.y));
    let moved = after != before;
    if moved && let Some(d2) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        d2.moved_tick = Some(t);
    }
    moved
}

/// The search of S-0207 claim 31 in the update in which a track ends
/// (`ended`) with the vehicle in its point's cell, no track and no stored
/// steps left: made at once when no retry delay runs. It finds no path
/// (S-0212 claim 12), and the failure clears the point.
fn own_cell_search(w: &mut World, id: ObjectId, u: &UnitRules, ended: bool) {
    if !ended || !w.obj(id).is_some_and(|o| o.on_map) || !point_in_own_cell(w, id) {
        return;
    }
    // spec: S-0207 claim 31 (r103: at once when no retry delay runs, the update in which a track ends there included) and S-0212 claim 21 (the fresh search waits for a running retry delay)
    if path::waits(w, id) {
        return;
    }
    if fresh_search(w, id, u) != Search::Found {
        // spec: S-0314 claim 21 (r116, Q-3389: the failed own-cell search of a contacted driving vehicle in its docking-point cell counts as its movement arrival)
        crate::depot::own_cell_failure(w, id);
    }
}

fn add_budget(w: &mut World, id: ObjectId, s: i32) {
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        // spec: S-0207 claim 3 (the vehicle adds s to its budget)
        d.budget = d.budget.wrapping_add(s);
    }
}

fn set_budget_zero(w: &mut World, id: ObjectId) {
    if let Some(d) = w.obj_mut(id).and_then(|o| o.drive.as_mut()) {
        // spec: S-0207 claim 3 (due to begin a track but waiting for a gate or refused by the step check: the budget is 0)
        d.budget = 0;
    }
}

/// A track target reached with no further step (S-0207 claim 11): the
/// vehicle is at rest. Completion alone leaves the order-level destination
/// in place (claim 26, final track); the next update that begins without a
/// track decides its removal ([`goal_cleanup`]).
fn arrive_or_rest(w: &mut World, id: ObjectId) {
    let keeps = w.rules().quirks.drive_leftover_kept_at_rest;
    if let Some(d) = w.obj_mut(id).and_then(|ob| ob.drive.as_mut()) {
        // spec: S-0207 claim 11 (a vehicle at rest has ρ = 0)
        d.rho = F64::ZERO;
        // spec: S-0207 claim 3 and Edge cases (a vehicle that comes to rest keeps its leftover budget; quirks.drive_leftover_kept_at_rest off: cleared)
        if !keeps {
            d.budget = 0;
        }
    }
}

/// The removal of the order-level goal by a locomotion update that begins
/// without an active track (S-0207 claim 26); whether the goal was removed.
/// A cell goal is removed while the vehicle occupies that cell, whatever the
/// behaviour and with no search, height tolerance or exact alignment. A
/// goal naming an object (a building, vehicle, infantry unit or aircraft,
/// a transport included, S-0504 claim 1, S-0507 claims 5 and 6) is not
/// removed by cell equality; only a vehicle at rest in
/// guard whose world point equals the locomotor destination point in all
/// three coordinates loses it too. With approach destinations the goal is
/// abandoned and the vehicle falls back to rest (S-0215 claim 13), as for a
/// give-up. Removing the destination clears the locomotor destination point
/// at once (claim 25, `goal`).
fn goal_cleanup(w: &mut World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    let Some(dest) = o.dest else { return false };
    // spec: S-0207 claim 26 (Q-0830: a destination naming an object, a building, vehicle, infantry unit or aircraft, moving or stationary, is not a cell destination)
    let named = matches!(dest, Target::Object(t) if w.obj(t).is_some());
    let goal_c = path::goal_cell(w, id);
    let here = o.pos.cell();
    // spec: S-0207 claim 26 (an order-level cell destination, the vehicle occupying that cell: removed; a destination naming an object never, by cell equality alone)
    let cell_goal = !named && (goal_c.is_none() || goal_c == Some(here));
    // spec: S-0207 claim 26 (at rest in guard, the locomotor destination point present and equal to the vehicle's world point in x, y and z: the same removal, a destination naming a building, vehicle, infantry unit or aircraft included, compared with the retained locomotor point and not with the named unit's present position)
    let guard_goal = o.beh.current == Some(Behaviour::Guard) && goal(w, id) == Some(o.pos);
    if !cell_goal && !guard_goal {
        return false;
    }
    let approach = !o.queued_dests.is_empty();
    arrive_or_rest(w, id);
    if let Some(ob) = w.obj_mut(id) {
        ob.dest = None;
        ob.path.steps.clear();
    }
    if approach {
        // spec: S-0207 claim 26 (with approach destinations the current goal is abandoned and the vehicle falls back to rest, S-0215 claim 13, with any replacement goal that rule supplies)
        process::fall_back(w, id, false);
    }
    true
}

/// Whether a vehicle on the driving or ship locomotor is *moving now* for
/// its wake (S-0207 claim 23, S-0504 claim 2; Q-0600): its body is turning,
/// or it has a heading point (the active track's target) and its integer
/// progress rate s, worked out with its current speed fraction at the check,
/// is above 0.
pub(crate) fn moving_now(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    if o.body.turning(w.tick) {
        // spec: S-0207 claim 23 and S-0504 claim 2 (moving now: its body is turning)
        return true;
    }
    let Some(u) = w.rules().unit(o.kind, o.type_index) else {
        return false;
    };
    // spec: S-0207 claim 23 and S-0504 claim 2 (a heading point, the active track's target, and s = trunc(s₂ × ρ) above 0 with the current ρ; not ρ itself nor a remembered rate)
    o.drive.as_ref().is_some_and(|d| d.track.is_some()) && progress(w, id, u) > 0
}

/// The shared wake test of S-0207 claim 23 and S-0504 claim 2: in a tick
/// whose number is divisible by `period`, a vehicle that is moving now, off
/// a bridge deck, on a cell of land type water, creates one game-wide wake
/// animation at its own position, if that animation is defined, with no
/// draw of its own beyond the animation's creation draws. The check reads
/// the state after the tick's locomotor movement.
pub(crate) fn wake_check(w: &mut World, id: ObjectId, period: i32) {
    if period <= 0 || w.tick % period != 0 {
        return;
    }
    let Some(wake) = w.rules().wake.clone() else {
        // spec: S-0207 claim 23 and S-0504 claim 2 (only when the game-wide wake animation is defined)
        return;
    };
    if !moving_now(w, id) {
        return;
    }
    let Some(o) = w.obj(id) else { return };
    // spec: S-0207 claim 23 and S-0504 claim 2 (off a bridge deck, on a cell whose land type is water)
    let water = w
        .cells
        .cell(o.pos.cell())
        .is_some_and(|c| c.land == land::WATER);
    if o.layer == Layer::Deck || !water {
        return;
    }
    let at = o.pos;
    // spec: S-0207 claim 23 and S-0504 claim 2 (one instance at its own post-movement position; only the animation's creation draws, S-0109 claim 3)
    crate::combat::effects::anim(w, &wake, at);
}

/// The driving wake of S-0207 claim 23: ticks divisible by 10, with no
/// underwater-type exclusion. Created in the vehicle's turn right after its
/// drive update, at its position after the move (Q-0600, answered).
pub fn driving_wake(w: &mut World, id: ObjectId) {
    // spec: S-0207 claim 23 (ticks whose number is divisible by 10)
    wake_check(w, id, 10);
}

/// A stop while on a track (S-0207 claim 11): the target fraction becomes
/// min(ρₜ, F₀.₃) and the track is finished.
pub fn stop(w: &mut World, id: ObjectId) {
    let floor = f03();
    if let Some(ob) = w.obj_mut(id) {
        ob.path.steps.clear();
        if let Some(d) = ob.drive.as_mut() {
            // spec: S-0207 claim 11 (stopping: ρₜ = min(ρₜ, F₀.₃); it finishes the track it is on)
            d.rho_t = d.rho_t.min(floor);
            d.turning_in_place = false;
            d.turn = None;
        }
    }
}

/// The rules of a unit (helper for tests).
pub fn unit_rules(r: &SimRules, w: &World, id: ObjectId) -> Option<UnitRules> {
    let o = w.obj(id)?;
    r.unit(o.kind, o.type_index).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Kind;
    use crate::testkit;

    /// The world after `n` scatter requests from a vehicle to a friendly
    /// walker's cell in one tick, with the duplicate-request switch `on`.
    fn after_requests(on: bool, n: usize) -> World {
        let mut r = testkit::ruleset();
        r.globals.quirks.drive_duplicate_scatter_request = on;
        let mut w = testkit::game_with(&r, 40, 3);
        let v = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(40, 0, 0), 0);
        let c = testkit::mid(40, 0, -1);
        let walker = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, c, 0);
        if let Some(o) = w.obj_mut(v) {
            o.drive.get_or_insert_with(DriveState::new);
        }
        for _ in 0..n {
            request_scatter(&mut w, v, c);
            // The walker that accepted holds a destination, so it has
            // movement in progress and would refuse a second request
            // (S-0417 claim 17, No path; S-0208 claim 11): clear it, so that
            // a request that reaches it is accepted and draws. Its extra
            // locomotion (S-0208 claim 6, r46) chose a walking target and a
            // stored path: clear those too.
            if let Some(o) = w.obj_mut(walker) {
                o.dest = None;
                o.path.steps.clear();
                if let Some(s) = o.walk.as_mut() {
                    s.target = None;
                }
            }
        }
        w
    }

    // spec: S-0207 claim 15 and Edge cases (quirks.drive_duplicate_scatter_request: on, a second request in the tick reaches the receiver again and takes its draw; off, it is omitted with its draws)
    #[test]
    fn duplicate_request_in_one_tick() {
        let once = after_requests(true, 1).rng;
        let twice = after_requests(true, 2).rng;
        assert_ne!(once, twice, "on: the second request draws again");
        let once = after_requests(false, 1).rng;
        let twice = after_requests(false, 2).rng;
        assert_eq!(once, twice, "off: the second request is not sent");
    }
}
