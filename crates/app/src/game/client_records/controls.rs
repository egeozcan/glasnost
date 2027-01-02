//! Capture only gestures begun on the transport. A modal captures all
//! input, including a release from before a picker or layout change.

use super::{Client, Hit, Page};
use crate::game::{client::Key, play::Button, session::SideKey, touch};
use glasnost_ui::{geom::Point, records, shell::Screen};

impl Client {
    pub(in crate::game::client) fn file_scroll(&mut self, amount: i32) -> bool {
        if !self.files.modal() {
            return false;
        }
        self.files.scroll = self
            .files
            .metrics
            .clamp(self.files.scroll.saturating_add(amount));
        true
    }

    fn file_hit(&self, p: Point) -> Option<Hit> {
        if !self.files.modal()
            && (self.shell.screen != Screen::Game
                || self
                    .session
                    .as_ref()
                    .is_none_or(|s| s.paused || s.choice_modal_open()))
        {
            return None;
        }
        self.files.targets.hit(self.ui_scale().to_ui(p))
    }

    pub(in crate::game::client) fn file_down(&mut self, b: Button, p: Point) -> bool {
        let Some(hit) = self.file_hit(p) else {
            self.files.pressed = None;
            if self.files.modal() {
                self.files.pressed = Some((Hit::Bar, p));
                return true;
            }
            return false;
        };
        self.files.focus.shown = false;
        if b == Button::Left {
            self.files.pressed = Some((hit, p));
            if hit == Hit::Timeline {
                if let Some(v) = &mut self.files.viewer {
                    v.pause();
                }
                self.file_move(p);
            }
        }
        true
    }

    pub(in crate::game::client) fn file_move(&mut self, p: Point) -> bool {
        if let Some((hit, at)) = self.files.pressed {
            let ui = self.ui_scale();
            let q = ui.to_ui(p);
            if hit == Hit::Timeline
                && let Some(track) = self.files.targets.rect_of(&hit)
                && let Some(viewer) = &self.files.viewer
            {
                self.files.preview = Some(records::scrub(track, q.x, viewer.end()));
            } else if self.files.modal() && self.files.metrics.viewport.contains(ui.to_ui(at)) {
                let dy = ui.to_ui(at).y - q.y;
                if dy.abs() > 2 {
                    self.file_scroll(dy);
                    self.files.pressed = Some((Hit::Bar, p));
                }
            }
            return true;
        }
        self.files.modal() || self.file_hit(p).is_some()
    }

    pub(in crate::game::client) fn file_up(&mut self, b: Button, p: Point) -> bool {
        let hover = self.file_hit(p);
        let Some((hit, _)) = self.files.pressed.take() else {
            if self.files.modal() || hover.is_some() {
                self.cancel_game_gesture();
                return true;
            }
            return false;
        };
        if b == Button::Left {
            if hit == Hit::Timeline {
                if let Some(track) = self.files.targets.rect_of(&hit)
                    && let Some(v) = &self.files.viewer
                {
                    let target = records::scrub(track, self.ui_scale().to_ui(p).x, v.end());
                    self.replay_jump(target);
                }
            } else if hover == Some(hit) && hit != Hit::Bar {
                self.file_action(hit);
            }
        }
        self.files.preview = None;
        true
    }

    pub(in crate::game::client) fn file_touch(
        &mut self,
        phase: touch::Phase,
        id: u64,
        p: Point,
        now: i64,
    ) -> bool {
        match phase {
            touch::Phase::Start if self.files.finger.is_some() => {
                self.files.pressed = None;
                self.files.preview = None;
            }
            touch::Phase::Start if self.file_down(Button::Left, p) => {
                self.gesture();
                self.files.finger = Some(id);
                self.touch_seen = true;
            }
            _ if self.files.finger != Some(id) => return self.files.modal(),
            touch::Phase::Move => {
                self.file_move(p);
            }
            touch::Phase::End => {
                self.files.finger = None;
                self.file_up(Button::Left, p);
            }
            touch::Phase::Cancel => {
                self.files.finger = None;
                self.files.pressed = None;
                self.files.preview = None;
            }
            _ => return false,
        }
        self.touches.keep_mouse_quiet(now);
        true
    }

    pub(in crate::game::client) fn file_key(
        &mut self,
        k: Key,
        down: bool,
        synthetic: bool,
    ) -> bool {
        if self.files.modal() {
            if !down || synthetic {
                return true;
            }
            match k {
                Key::Escape => self.back_from_files(),
                Key::PageUp | Key::PageDown => {
                    let direction = if k == Key::PageUp { -1 } else { 1 };
                    self.file_action(Hit::Page(direction));
                }
                _ => {
                    if let Some(nav) = self.nav_of(k)
                        && let Some(hit) = self.files.focus.nav(&self.files.targets, nav)
                    {
                        self.file_action(hit);
                    }
                }
            }
            return true;
        }
        if self.files.viewer.is_none()
            || self.shell.screen != Screen::Game
            || !down
            || self
                .session
                .as_ref()
                .is_none_or(|s| s.paused || s.choice_modal_open())
        {
            return false;
        }
        if synthetic {
            return true;
        }
        let hit = match k {
            Key::Space => Hit::Play,
            Key::Char('j') => Hit::Jump(-10),
            Key::Char('l') => Hit::Jump(10),
            Key::Char('a') => Hit::Step(-1),
            Key::Char('d') => Hit::Step(1),
            Key::Char('s') => Hit::Rate(-1),
            Key::Char('f') => Hit::Rate(1),
            Key::Char('b') => Hit::Mark,
            Key::Char('n') => Hit::Bookmark(false),
            Key::Char('m') => Hit::Bookmark(true),
            Key::Char('h') => Hit::Help,
            Key::PageUp => Hit::Edge(false),
            Key::PageDown => Hit::Edge(true),
            Key::Escape if self.files.viewer.as_ref().is_some_and(|v| v.seek.is_some()) => {
                Hit::CancelSeek
            }
            Key::Enter => {
                if let Some(s) = &mut self.session {
                    let was_modal = s.choice_modal_open();
                    s.sidebar_key(SideKey::Press {
                        shift: self.mods.force_select,
                    });
                    if s.choice_modal_open() != was_modal {
                        self.held = [false; 4];
                        self.cancel_game_gesture();
                        self.action_consumed |= 1u32 << 27;
                    }
                }
                return true;
            }
            // Let the Watch panel have Tab, arrows, number keys and zoom.
            _ => return false,
        };
        self.file_action(hit);
        true
    }

    fn replay_jump(&mut self, target: i32) {
        let (Some(v), Some(s)) = (&mut self.files.viewer, &mut self.session) else {
            return;
        };
        self.captions.clear();
        if let Some(audio) = &mut self.audio {
            audio.reset_effects();
        }
        s.play.effects.clear();
        s.abandon_press();
        let result = crate::mapview::live::guarded(|| {
            if target == s.play.game.replay().ticks + 1 {
                v.step_forward(s)
            } else {
                v.seek_to(&s.play.game, target)
            }
        })
        .and_then(|r| r);
        if let Err(why) = result {
            v.failed(why);
        }
    }

    pub(super) fn replay_action(&mut self, hit: Hit) {
        let (Some(v), Some(s)) = (&mut self.files.viewer, &self.session) else {
            return;
        };
        let tick = s.play.game.replay().ticks;
        let target = match hit {
            Hit::Play if v.playing => {
                v.pause();
                return;
            }
            Hit::Play if tick == v.end() => {
                self.replay_jump(0);
                if let Some(v) = &mut self.files.viewer {
                    v.playing = v.end() > 0;
                }
                return;
            }
            Hit::Play => {
                v.playing = true;
                v.message.clear();
                return;
            }
            Hit::Rate(delta) => {
                v.speed(delta);
                return;
            }
            Hit::Step(step) => tick + step,
            Hit::Edge(end) => {
                if end {
                    v.end()
                } else {
                    0
                }
            }
            Hit::Jump(seconds) => {
                tick + (1000 * i64::from(seconds) / v.file.core.period_ms()) as i32
            }
            Hit::Bookmark(forward) => {
                let Some(t) = v.next_bookmark(tick, forward) else {
                    v.message = "No bookmark in that direction".into();
                    return;
                };
                t
            }
            Hit::Mark => {
                v.bookmark(tick);
                return;
            }
            Hit::CancelSeek => {
                v.seek = None;
                v.pause();
                v.message = "Seek cancelled".into();
                return;
            }
            Hit::More => {
                self.files.expanded = !self.files.expanded;
                self.files.reset_controls();
                return;
            }
            Hit::Help => {
                v.pause();
                self.held = [false; 4];
                self.cancel_game_gesture();
                self.files.set(Some(Page::Help));
                return;
            }
            _ => return,
        };
        self.replay_jump(target);
    }

    pub(in crate::game::client) fn update_viewer(&mut self, now: i64) -> bool {
        let modal = self.files.modal();
        let (Some(v), Some(s)) = (&mut self.files.viewer, &mut self.session) else {
            return false;
        };
        if s.paused || modal || !self.focused {
            s.view_still();
            self.files.last_pan = None;
            v.pause();
            return false;
        }
        let result = crate::mapview::live::guarded(|| v.update(s, now)).and_then(|r| r);
        match result {
            Err(why) => {
                v.failed(why);
                false
            }
            Ok(ran) => {
                if ran {
                    // Client::update scrolls once after a live tick.
                    self.files.last_pan = Some(now);
                } else if !s.choice_modal_open()
                    && let Some(at) = self.files.pan_deadline(s, self.held, now)
                {
                    if now >= at {
                        s.scroll_cycle(now.max(0) as u64, self.held, true);
                        self.files.last_pan = Some(now);
                    }
                } else {
                    // No future tick may arrive to unblock unit tooltips.
                    s.view_still();
                    self.files.last_pan = None;
                }
                ran
            }
        }
    }
}
