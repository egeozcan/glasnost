//! An immutable input journal, a bounded seek cache and an independent
//! playback clock. Seeking works on a private game until the target is
//! reached. Cancelling just drops that game.

use std::collections::VecDeque;

use glasnost_ai::game::Game;
use glasnost_sim::save::Replay;

use super::{MatchFile, Origin};
use crate::game::{
    bench,
    capture::{self, Index, Snapshot},
    session::Session,
};

const SLICE_MS: f64 = 8.0;
const MAX_BATCH: usize = 128;
const HOT_BYTES: usize = 12 * 1024 * 1024;
const HOT_FRAMES: usize = 16;
const HOT_INTERVAL: i32 = 24;
const QUARTERS: [i64; 6] = [1, 2, 4, 8, 16, 32];

/// Use the prefix count rather than the tick alone. Accepted orders may
/// already be pending at the save boundary, even when more were issued on
/// the same tick after a load.
fn issue_due(game: &mut Game, replay: &Replay) -> Result<(), String> {
    let count = game.replay().orders.len();
    let tick = game.world.tick;
    if replay.mission.is_some() && game.outcome().is_some() {
        return Err("Cannot apply orders after a mission has ended.".into());
    }
    for (t, h, order) in replay
        .orders
        .get(count..)
        .ok_or("The replay lost its position.")?
    {
        if *t > tick {
            break;
        }
        if *t < tick || !game.issue(*h, order.clone()) {
            return Err(format!(
                "An order no longer applies at tick {tick}. Try the original build."
            ));
        }
    }
    Ok(())
}

fn finish(game: &mut Game, replay: &Replay) -> Result<(), String> {
    if let Some(outcome) = game.outcome() {
        // spec: S-0414 claims 19 and 23 (the last tick freezes and the
        // displayed scores are fixed once, just as in Play::follow_outcome).
        let listed = outcome.results.iter().map(|r| r.0).collect::<Vec<_>>();
        let already_finished = listed.iter().any(|&h| {
            glasnost_sim::econ::stats::of(&game.world, h)
                .shown
                .is_some()
        });
        if !already_finished {
            glasnost_sim::econ::stats::finish(&mut game.world, &listed);
        }
        if game.replay().ticks != replay.ticks {
            return Err(format!(
                "This game ended early at tick {}. Try the original build.",
                game.replay().ticks
            ));
        }
        if replay.mission.is_some()
            && (game.replay().orders.len() != replay.orders.len() || game.replay() != replay)
        {
            return Err(
                "The mission replay orders differ from the recording. Try the original build."
                    .into(),
            );
        }
    } else if game.replay().ticks == replay.ticks {
        issue_due(game, replay)?;
        if replay.mission.is_some()
            && (game.replay().orders.len() != replay.orders.len() || game.replay() != replay)
        {
            return Err(
                "The mission replay has unconsumed or mismatched orders. Try the original build."
                    .into(),
            );
        }
    }
    Ok(())
}

pub(in crate::game) struct Seek {
    pub game: Game,
    pub target: i32,
    pub start: i32,
    pub index: Index,
    nearby: Option<Snapshot>,
}

impl Seek {
    fn new(game: Game, target: i32) -> Self {
        Self {
            target,
            start: game.replay().ticks,
            game,
            index: Index::default(),
            nearby: None,
        }
    }

    pub fn rebuild(opening: &Game, replay: &Replay) -> Result<Self, String> {
        let game = opening
            .restore_checkpoint(&opening.checkpoint(), replay, 0)
            .map_err(|why| why.to_string())?;
        Ok(Self::new(game, replay.ticks))
    }

    /// True on completion. Both limits apply even with a coarse host clock.
    pub fn advance(&mut self, replay: &Replay) -> Result<bool, String> {
        let began = bench::now();
        let spacing = capture::spacing(replay.setup.game_speed);
        let game = &mut self.game;
        for _ in 0..MAX_BATCH {
            if game.replay().ticks >= self.target || game.outcome().is_some() {
                break;
            }
            issue_due(game, replay)?;
            let before = game.replay().ticks;
            game.step();
            if replay.mission.is_some() && game.replay().ticks <= before {
                return Err(
                    "Mission playback failed to advance simulation tick. Try the original build."
                        .into(),
                );
            }
            game.world.effects.clear();
            if game.replay().ticks % spacing == 0 && game.outcome().is_none() {
                self.index.insert(Snapshot::periodic(game));
            } else if game.replay().ticks == self.target - HOT_INTERVAL && game.outcome().is_none()
            {
                // A step backwards immediately after a scrub should cost
                // only the last few ticks, even between distant anchors.
                self.nearby = Some(Snapshot::take(game));
            }
            if bench::now() - began >= SLICE_MS {
                break;
            }
        }
        finish(game, replay)?;
        Ok(game.replay().ticks == self.target)
    }
}

/// One restore per input/update cycle keeps even a run of unreadable
/// checkpoints cancellable. The snapshots share their backing buffers.
pub(in crate::game) enum Jump {
    Restore {
        target: i32,
        points: Vec<Snapshot>,
        live: bool,
    },
    Run(Box<Seek>),
}

impl Jump {
    pub fn progress(&self) -> (i32, i32) {
        match self {
            Self::Restore { target, .. } => (0, *target),
            Self::Run(s) => (s.game.replay().ticks, s.target),
        }
    }
}

pub(in crate::game) struct Playback {
    pub file: MatchFile,
    opening: Snapshot,
    hot: VecDeque<Snapshot>,
    pub seek: Option<Jump>,
    pub playing: bool,
    pub rate: usize,
    pub dirty: bool,
    pub message: String,
    /// Set only after comparing the displayed game with the recorded
    /// final hash. A file's origin alone never verifies a playback.
    verified_end: bool,
    next_quarter: Option<i64>,
}

impl Playback {
    pub fn start(file: MatchFile, session: &mut Session) -> Result<Self, String> {
        let player = Self::new(file, &mut session.play.game)?;
        session.watch_replay();
        Ok(player)
    }

    /// Bind the whole recording, including network and local human games,
    /// to the same read-only observer transport.
    pub fn new(mut file: MatchFile, game: &mut Game) -> Result<Self, String> {
        file.core.check_start(game)?;
        let opening = Snapshot::take(game);
        if opening.ticks_run != 0 {
            return Err("Playback needs the opening game.".into());
        }
        finish(game, &file.core.journal)?;
        file.snapshot = None;
        // The reader discarded any incompatible points. Both retained
        // and newly captured checkpoints now use this engine's layout.
        file.core.checkpoint_formats = (!file.core.current_layout()).then_some(super::LAYOUT);
        // Re-export takes the active archives from Inputs. Detach the
        // layout so an included ZIP cannot pin the entire source file.
        file.zips.clear();
        file.layout = file.layout.as_deref().map(bytes::Bytes::copy_from_slice);
        let mut player = Self {
            file,
            opening,
            hot: VecDeque::new(),
            seek: None,
            playing: false,
            rate: 2,
            dirty: false,
            message: String::new(),
            verified_end: false,
            next_quarter: None,
        };
        if player.end() == 0 {
            player.at_end(game);
        }
        Ok(player)
    }

    pub fn end(&self) -> i32 {
        self.file.core.journal.ticks
    }

    pub fn verified(&self) -> bool {
        self.verified_end && self.seek.is_none()
    }

    /// The file's verification status is independent of temporary control
    /// feedback. Only a verified final frame confirms an exact recording.
    pub fn verification(&self) -> &'static str {
        match self.file.core.origin {
            Origin::Disputed => "Disputed (read-only)",
            Origin::Unverified => "Unverified",
            Origin::Recovered => "Recovered copy",
            Origin::Exact if self.verified() => "State verified",
            Origin::Exact => "",
        }
    }

    /// Simulation failed before the recorded end. Keep the weaker status
    /// on the recording even after jumping to a usable checkpoint or
    /// exporting a copy. Cancellation and skipped points are not failures.
    pub fn failed(&mut self, why: String) {
        self.pause();
        self.seek = None;
        self.verified_end = false;
        self.file.core.origin = self.file.core.origin.max(Origin::Unverified);
        self.message = why;
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.next_quarter = None;
    }

    pub fn speed(&mut self, delta: i32) {
        self.rate = (self.rate as i32 + delta).clamp(0, QUARTERS.len() as i32 - 1) as usize;
        self.next_quarter = None;
    }

    pub fn bookmark(&mut self, tick: i32) {
        let marks = &mut self.file.core.bookmarks;
        match marks.binary_search(&tick) {
            Ok(i) => {
                marks.remove(i);
                self.message = "Bookmark removed".into();
            }
            Err(i) if marks.len() < super::MAX_BOOKMARKS => {
                marks.insert(i, tick);
                self.message = "Bookmark added".into();
            }
            _ => {
                self.message = "Remove a bookmark to add another.".into();
                return;
            }
        }
        self.dirty = true;
    }

    pub fn next_bookmark(&self, tick: i32, forward: bool) -> Option<i32> {
        let marks = &self.file.core.bookmarks;
        if forward {
            marks.iter().copied().find(|&t| t > tick)
        } else {
            marks.iter().copied().rev().find(|&t| t < tick)
        }
    }

    fn keep(&mut self, point: Snapshot) {
        if point.bytes.len() > HOT_BYTES || point.ticks_run == 0 {
            return;
        }
        self.hot.retain(|p| p.ticks_run != point.ticks_run);
        self.hot.push_back(point);
        while self.hot.len() > HOT_FRAMES
            || self.hot.iter().map(|p| p.bytes.len()).sum::<usize>() > HOT_BYTES
        {
            self.hot.pop_front();
        }
    }

    pub fn seek_to(&mut self, current: &Game, target: i32) -> Result<(), String> {
        self.pause();
        let target = target.clamp(0, self.end());
        self.seek = None;
        if target == current.replay().ticks {
            return Ok(());
        }
        self.message.clear();
        let replay = &self.file.core.journal;
        let before_target = if target == replay.ticks {
            replay.orders.len()
        } else {
            replay.orders.partition_point(|o| o.0 < target)
        };
        let mut points = self
            .file
            .index
            .points()
            .iter()
            .chain(&self.hot)
            .chain([&self.opening])
            .filter(|p| p.ticks_run <= target && p.orders <= before_target)
            .cloned()
            .collect::<Vec<_>>();
        let live = (1..target).contains(&current.replay().ticks);
        points.sort_by_key(|p| p.ticks_run);
        self.seek = Some(Jump::Restore {
            target,
            points,
            live,
        });
        self.restore_point(current)
    }

    pub(super) fn restore_point(&mut self, current: &Game) -> Result<(), String> {
        let Some(Jump::Restore {
            target,
            points,
            live,
        }) = &mut self.seek
        else {
            return Ok(());
        };
        // The displayed frame stays valid until the jump finishes. Only
        // serialize it if every closer checkpoint has failed.
        let point = if *live
            && points
                .last()
                .is_some_and(|p| p.ticks_run < current.replay().ticks)
        {
            *live = false;
            Snapshot::take(current)
        } else {
            points.pop().expect("the opening is always a candidate")
        };
        if let Some(game) = point.restore(current, &self.file.core.journal) {
            self.seek = Some(Jump::Run(Box::new(Seek::new(game, *target))));
        } else if points.is_empty() {
            self.seek = None;
            return Err("Could not restore the opening match. Reopen this replay.".into());
        } else {
            self.file.index.discard(point.ticks_run);
            self.hot.retain(|p| p.ticks_run != point.ticks_run);
            self.message = "Skipped an unreadable checkpoint".into();
        }
        Ok(())
    }

    fn at_end(&mut self, game: &Game) {
        self.pause();
        let origin = self.file.core.verify(game);
        self.verified_end = origin == Origin::Exact;
        self.file.core.origin = origin;
        self.message = match origin {
            Origin::Exact | Origin::Recovered => "End of replay",
            Origin::Disputed => "Disputed run (diagnostic replay only)",
            Origin::Unverified
                if self.file.core.hash.is_empty() && self.file.core.receipt_v1.is_none() =>
            {
                "No original state hash"
            }
            Origin::Unverified => "Try the original build to confirm the ending",
        }
        .into();
    }

    pub fn deadline(&self, now: i64) -> Option<i64> {
        if self.seek.is_some() {
            return Some(now);
        }
        if !self.playing {
            return None;
        }
        let rate = QUARTERS[self.rate];
        Some(self.next_quarter.map_or(now, |at| (at + rate - 1) / rate))
    }

    fn tick(&mut self, s: &mut Session) -> Result<(), String> {
        self.verified_end = false;
        let replay = &self.file.core.journal;
        issue_due(&mut s.play.game, replay)?;
        let previous = s.play.game.replay().ticks;
        s.step();
        if s.play.game.replay().ticks == previous {
            return Err("Playback stopped. Try the original build.".into());
        }
        finish(&mut s.play.game, replay)?;
        let game = &s.play.game;
        let tick = game.replay().ticks;
        if tick < replay.ticks && tick % capture::spacing(replay.setup.game_speed) == 0 {
            // Long, unindexed recordings need anchors even if the viewer
            // has never scrubbed. Avoid recapturing points already on disk.
            if self
                .file
                .index
                .points()
                .binary_search_by_key(&tick, |p| p.ticks_run)
                .is_err()
            {
                self.file.index.insert(Snapshot::periodic(game));
            }
        } else if tick % HOT_INTERVAL == 0 && game.outcome().is_none() {
            self.keep(Snapshot::take(game));
        }
        Ok(())
    }

    /// The next displayed tick is an ordinary playback step. There is
    /// no reason to serialize and restore the whole game to advance it.
    pub fn step_forward(&mut self, s: &mut Session) -> Result<(), String> {
        self.pause();
        self.seek = None;
        let at = s.play.game.replay().ticks;
        if at >= self.end() {
            return Ok(());
        }
        if at > 0 && !self.hot.iter().any(|p| p.ticks_run == at) {
            self.keep(Snapshot::take(&s.play.game));
        }
        self.message.clear();
        self.tick(s)?;
        if s.play.game.replay().ticks == self.end() {
            self.at_end(&s.play.game);
        }
        Ok(())
    }

    /// A fast rate may advance several ticks on one displayed frame.
    /// Seeking leaves the old game visible. No audio or radar-history
    /// catchup is requested on a discontinuity.
    pub fn update(&mut self, s: &mut Session, now: i64) -> Result<bool, String> {
        if matches!(self.seek, Some(Jump::Restore { .. })) {
            self.restore_point(&s.play.game)?;
            return Ok(false);
        }
        if let Some(Jump::Run(mut seek)) = self.seek.take() {
            if seek.advance(&self.file.core.journal)? {
                for point in seek.index.points() {
                    self.file.index.insert(point.clone());
                }
                if let Some(point) = seek.nearby {
                    self.keep(point);
                }
                if seek.target > 0 && seek.target != seek.start {
                    self.keep(Snapshot::take(&seek.game));
                }
                self.verified_end = false;
                s.show_replay_frame(seek.game);
                if s.play.game.replay().ticks == self.end() {
                    self.at_end(&s.play.game);
                }
            } else {
                self.seek = Some(Jump::Run(seek));
            }
            return Ok(false);
        }
        if !self.playing {
            return Ok(false);
        }
        let clock = now * QUARTERS[self.rate];
        let period = self.file.core.period_ms() * 4;
        let mut due = self
            .next_quarter
            .unwrap_or(clock)
            .max(clock - MAX_BATCH as i64 * period);
        let start = bench::now();
        let mut ran = false;
        for _ in 0..MAX_BATCH {
            if due > clock || s.play.game.replay().ticks >= self.end() {
                break;
            }
            self.tick(s)?;
            ran = true;
            due += period;
            if bench::now() - start >= SLICE_MS {
                break;
            }
        }
        self.next_quarter = Some(due);
        if s.play.game.replay().ticks == self.end() {
            self.at_end(&s.play.game);
        }
        Ok(ran)
    }
}
