//! The skirmish setup's map picker in the client (design: map picker
//! (lead's request 2026-11-13)): the facts it filters on, the chosen map's
//! preview, the picker's keys, wheel and touch, and its search and filters
//! kept in the settings.
//!
//! A preview is decoded only when its map is chosen, in [`Client::update`]
//! and never while a frame is drawn, at most one per update; the last
//! [`KEPT`] decoded previews are kept, and the shown one is uploaded once,
//! as image [`PREVIEW_IMAGE`]. The map list itself holds each preview
//! packed (`install::MapInfo`), so hundreds of maps hold no pictures.

use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use glasnost_ui::draw::{DrawList, colour};
use glasnost_ui::font;
use glasnost_ui::geom::{Point, Rect};
use glasnost_ui::mapgen::GenHit;
use glasnost_ui::mappick::{self, PreviewShow, Shown};
use glasnost_ui::setup::{Listed, SetupHit};
use glasnost_ui::shell::Screen;
use glasnost_ui::widget::Focus;

use super::install::{Install, MapInfo};
use super::{Client, Key, busy_veil, generation};

/// A separate cache key for an uncommitted generator result.
pub(super) const DRAFT: usize = usize::MAX;

fn preview_info<'a>(
    install: &'a Install,
    g: &'a generation::State,
    at: usize,
) -> (usize, Option<&'a MapInfo>) {
    if g.open {
        (DRAFT, g.draft.as_ref().map(|p| &p.map.info))
    } else if at >= install.maps.len() {
        (at, g.local(at - install.maps.len()).map(|m| &m.info))
    } else {
        (at, install.map_info.get(at))
    }
}

/// The image id of the chosen map's preview (the game's battlefield and
/// radar are 1 and 2).
pub const PREVIEW_IMAGE: u32 = 3;

/// Decoded previews kept.
// design: map picker (lead's request 2026-11-13)
const KEPT: usize = 32;

/// Wheel notches move the picker's list this many rows.
// design: map picker (lead's request 2026-11-13)
const WHEEL_ROWS: i32 = 3;

/// A decoded preview, ready to upload.
pub(super) struct Decoded {
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) rgba: Vec<u8>,
}

/// Cache key separating decoded & uploaded previews by map slot, active biome
/// fingerprint, and draft sequence counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreviewKey {
    at: usize,
    biome_fp: Option<u64>,
    draft_seq: u64,
}

fn normalize_theater_id(label: &str) -> String {
    label
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn biome_fingerprint(b: &crate::game::mod_tileset::Biome) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.provider.hash(&mut h);
    b.id.as_str().hash(&mut h);
    for v in b.ambiance.ambient_tint {
        v.to_bits().hash(&mut h);
    }
    b.ambiance.ambient_level.to_bits().hash(&mut h);
    for v in b.ambiance.ground_tint {
        v.to_bits().hash(&mut h);
    }
    b.ambiance.fog_color.hash(&mut h);
    b.ambiance.fog_strength.to_bits().hash(&mut h);
    b.ambiance.palette_saturation.to_bits().hash(&mut h);
    for (role, rgb) in &b.ambiance.minimap_colors {
        role.hash(&mut h);
        rgb.hash(&mut h);
    }
    h.finish()
}

/// The decoded previews kept, and the one uploaded.
#[derive(Default)]
pub(super) struct Previews {
    /// `(key, preview)`, the most recently used last.
    kept: VecDeque<(PreviewKey, Decoded)>,
    /// The map whose preview is uploaded as [`PREVIEW_IMAGE`].
    uploaded: Option<PreviewKey>,
}

impl Previews {
    fn get(&self, key: PreviewKey) -> Option<&Decoded> {
        self.kept.iter().find(|(k, _)| *k == key).map(|(_, d)| d)
    }

    fn insert(&mut self, key: PreviewKey, d: Decoded) {
        self.kept.retain(|(k, _)| *k != key);
        while self.kept.len() >= KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back((key, d));
    }

    pub(super) fn forget(&mut self, at: usize) {
        self.kept.retain(|(k, _)| k.at != at);
        if self.uploaded.is_some_and(|k| k.at == at) {
            self.forget_upload();
        }
    }

    /// The device holds no preview (a new one, or none yet).
    pub(super) fn forget_upload(&mut self) {
        self.uploaded = None;
    }

    /// How many previews are kept decoded.
    #[cfg(test)]
    pub(super) fn kept(&self) -> usize {
        self.kept.len()
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn decoded(&self, at: usize) -> &Decoded {
        &self.kept.iter().rev().find(|(k, _)| k.at == at).unwrap().1
    }
}

/// The map picker's samples as RGBA, ready for upload.
pub(super) fn preview_rgba(preview: &glasnost_map::Preview) -> Decoded {
    let (w, h, pixels) = preview.picker_pixels();
    let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
    for [r, g, b] in pixels {
        rgba.extend_from_slice(&[r, g, b, 255]);
    }
    Decoded { w, h, rgba }
}

impl Client {
    /// Applies the picker's selection rule to the setup (after the
    /// skirmish screen opens with a kept search and filters).
    pub(super) fn refilter_maps(&mut self) {
        self.shell.refilter_list(&mut self.map_list);
        self.reveal_picker_selection();
    }

    /// Packaged maps can follow the entire installed catalogue. Use the
    /// filtered order and the actual compact row height, including when a
    /// keyboard selection follows a partial touch scroll.
    pub(super) fn reveal_picker_selection(&mut self) {
        let size = self.ui_size();
        if !self.picker_scrolls() || !glasnost_ui::geom::is_compact(size) {
            return;
        }
        let Some(s) = &self.shell.setup else { return };
        let (_, _, shown) = self.map_list.rows(&self.shell.picker.query);
        if let Some(row) = shown.iter().position(|&i| i == s.map) {
            let (_, h) = mappick::MapPicker::list_metrics(size);
            let top = row as i32 * h;
            // Until the first layout the viewport is empty. Start on the
            // selection and let the view clamp to the end of the list.
            let space = (self.scroll_metrics.viewport.h - h).max(0);
            let offset = &mut self.shell.picker.scroll_px;
            *offset = (*offset).clamp((top - space).max(0), top);
        }
    }

    /// Keeps the picker's search and filters in the settings when they
    /// changed (only the store is written: nothing else follows them).
    pub(super) fn keep_map_query(&mut self) {
        // The mod can temporarily clear a saved filter to reveal its maps.
        // Keep searches in this catalogue local to the mod session.
        if self.active_mod().is_some() || self.settings.maps == self.shell.picker.query {
            return;
        }
        self.settings.maps = self.shell.picker.query.clone();
        if let Some(store) = self.store.as_ref()
            && let Err(e) = store.write(&self.settings.to_text())
        {
            log::warn!("settings not kept: {e}");
        }
    }

    /// A setup-screen control pressed (a click or the keyboard).
    pub(super) fn setup_press(&mut self, hit: SetupHit) {
        if self.options_open {
            return self.option_press(hit);
        }
        if hit == SetupHit::ModOptions && !self.shell.picker.open {
            return self.open_options();
        }
        if let SetupHit::Generate(g) = hit {
            return self.generate_press(g);
        }
        if self.generation.open {
            return;
        }
        if let SetupHit::ScrollMaps(rows) = hit
            && self.picker_scrolls()
            && glasnost_ui::geom::is_compact(self.ui_size())
        {
            let (_, row_h) = mappick::MapPicker::list_metrics(self.ui_size());
            self.scroll_picker_px(rows.saturating_mul(row_h));
            return;
        }
        let Some(i) = self.install.as_ref() else {
            return;
        };
        let was_open = self.shell.picker.open;
        let e = self.shell.setup_list(hit, &i.setup, &mut self.map_list);
        if self.shell.picker.open != was_open {
            // Another set of controls: the keyboard focus and scroll start again.
            self.setup_focus = Focus::new();
            self.reset_scroll();
            self.shell.picker.scroll_px = 0;
            // On touch devices do not pop the soft keyboard immediately when
            // opening the map list; the user taps the search field if desired.
            if self.shell.picker.open && self.touch_seen {
                self.shell.picker.typing = false;
            }
        }
        self.reveal_picker_selection();
        self.keep_map_query();
        self.event(e);
        if hit == SetupHit::Back && self.shell.screen == Screen::Menu {
            self.dispatch_pending_startup();
        }
    }

    /// Scrolls the compact map picker's list smoothly by `dy` logical pixels.
    pub(super) fn scroll_picker_px(&mut self, dy: i32) {
        if self.scroll_metrics.max_scroll() > 0 {
            self.shell.picker.scroll_px = self
                .scroll_metrics
                .clamp(self.shell.picker.scroll_px.saturating_add(dy));
        }
    }

    /// Text typed into the picker's search or the generator's seed.
    pub(super) fn search_typed(&mut self, text: &str) {
        if self.busy {
            return;
        }
        if self.shell.picker.open && self.shell.picker.typing {
            if self.generation.open {
                self.generation.seed_text(text, false);
                return;
            }
            self.shell.picker.query.type_text(text);
            self.refilter_maps();
        }
        self.keep_map_query();
    }

    /// The picker's own keys while it is open: Backspace in the search,
    /// Escape closes it, and with no control focused Enter closes it and
    /// Up and Down choose the previous or next map of the list. Returns
    /// whether the key was taken.
    pub(super) fn picker_key(&mut self, k: Key) -> bool {
        if self.shell.screen != Screen::Setup || !self.shell.picker.open || self.busy {
            return false;
        }
        if self.generation.open {
            return self.generator_key(k);
        }
        let free = !self.setup_focus.shown;
        match k {
            Key::Backspace if self.shell.picker.typing => {
                self.shell.picker.query.backspace();
                self.refilter_maps();
                self.keep_map_query();
            }
            Key::Escape => self.setup_press(SetupHit::MapsDone),
            // On touch, the mobile keyboard's Search/Enter action dismisses the
            // keyboard while keeping the filtered map list open for selection.
            Key::Enter if self.touch_seen && self.shell.picker.typing => {
                self.shell.picker.typing = false;
            }
            Key::Enter if free => self.setup_press(SetupHit::MapsDone),
            Key::Up if free => self.setup_press(SetupHit::Map(-1)),
            Key::Down if free => self.setup_press(SetupHit::Map(1)),
            _ => return false,
        }
        true
    }

    /// After a focus step on the picker: typing goes to the search while
    /// it has the focus.
    pub(super) fn picker_focus_moved(&mut self) {
        if self.shell.picker.open {
            self.shell.picker.typing = matches!(
                self.setup_focus.target(&self.setup_targets),
                Some(SetupHit::SearchField | SetupHit::Generate(GenHit::Seed))
            );
        }
    }

    pub(super) fn pinned_setup_hit(hit: SetupHit, saved: bool) -> bool {
        // Invite sits above the settings in a new room, but in the footer
        // when reclaiming seats in a saved room.
        matches!(
            hit,
            SetupHit::Back | SetupHit::Start_ | SetupHit::OptionsDone
        ) || (saved && hit == SetupHit::Invite)
    }

    pub(super) fn setup_scroll_to_focus(&mut self) {
        let target = self.setup_focus.target(&self.setup_targets);
        // Off-screen controls keep logical stops but no pointer targets.
        // The footer is pinned, and the picker scrolls its list separately.
        let rect = match target {
            Some(h) if Self::pinned_setup_hit(h, self.resumed_game().is_some()) => None,
            Some(SetupHit::Generate(GenHit::Preview | GenHit::Use | GenHit::Back)) => None,
            Some(h) if self.picker_scrolls() => self.setup_targets.rect_of(&h),
            Some(_) => self.setup_focus.rect(&self.setup_targets),
            None => None,
        };
        self.scroll_focus_into_view(rect);
    }

    /// Whether the open picker takes the wheel and touch drags.
    pub(super) fn picker_scrolls(&self) -> bool {
        self.shell.screen == Screen::Setup && self.shell.picker.open && !self.generation.open
    }

    /// A wheel step `delta` (S-0411 claim 18's sign: positive, the content
    /// moves down) on the open picker scrolls its list.
    pub(super) fn picker_wheel(&mut self, delta: i32) {
        self.setup_press(SetupHit::ScrollMaps(-delta.signum() * WHEEL_ROWS));
    }

    /// `rows` rows of a swipe or a drag (positive, the content moves down)
    /// on the open picker scroll its list with the finger.
    pub(super) fn picker_rows(&mut self, rows: i32) {
        if rows != 0 {
            self.setup_press(SetupHit::ScrollMaps(-rows));
        }
    }

    /// A list row's height in the client's pixels.
    pub(super) fn picker_pitch(&self) -> i32 {
        let (_, row_h) = mappick::MapPicker::list_metrics(self.ui_size());
        self.ui_scale().rect(Rect::new(0, 0, 1, row_h)).h.max(1)
    }

    fn preview_biome(
        &self,
        i: &Install,
        at: usize,
    ) -> Option<Arc<crate::game::mod_tileset::Biome>> {
        let tilesets = self.active_tilesets()?;
        if at == DRAFT {
            let draft = self.generation.draft.as_ref()?;
            let theater = normalize_theater_id(&draft.map.info.facts.theater);
            let label = crate::game::recording::map_label(draft.map.entry.label.clone());
            let (resolved, _) = tilesets.resolve_biome(
                draft.map.biome.as_ref(),
                Some(&label),
                &draft.map.hash,
                &theater,
                false,
                None,
            );
            return resolved.map(|(b, _)| b);
        }
        if at >= i.maps.len() {
            let local = self.generation.local(at - i.maps.len())?;
            let theater = normalize_theater_id(&local.info.facts.theater);
            let label = crate::game::recording::map_label(local.entry.label.clone());
            let (resolved, _) = tilesets.resolve_biome(
                local.biome.as_ref(),
                Some(&label),
                &local.hash,
                &theater,
                false,
                None,
            );
            return resolved.map(|(b, _)| b);
        }
        let (_, entry) = i.maps.get(at)?;
        let hash = i.map_hashes.get(at)?;
        let info = i.map_info.get(at)?;
        let theater = normalize_theater_id(&info.facts.theater);
        let label = crate::game::recording::map_label(entry.label.clone());
        let (resolved, _) = tilesets.resolve_biome(None, Some(&label), hash, &theater, false, None);
        resolved.map(|(b, _)| b)
    }

    fn preview_key(
        &self,
        i: &Install,
        at: usize,
    ) -> (PreviewKey, Option<Arc<crate::game::mod_tileset::Biome>>) {
        let biome = self.preview_biome(i, at);
        let biome_fp = biome.as_deref().map(biome_fingerprint);
        let draft_seq = if at == DRAFT {
            self.generation.draft_seq
        } else {
            0
        };
        (
            PreviewKey {
                at,
                biome_fp,
                draft_seq,
            },
            biome,
        )
    }

    /// Decodes the chosen map's preview when it is not kept yet (at most
    /// one per update, outside the frame).
    pub(super) fn decode_preview(&mut self) {
        if self.shell.screen != Screen::Setup {
            return;
        }
        let (Some(s), Some(i)) = (self.shell.setup.as_ref(), self.install.as_ref()) else {
            return;
        };
        let (at, info) = preview_info(i, &self.generation, s.map);
        let (key, biome) = self.preview_key(i, at);
        if self.previews.get(key).is_some() {
            return;
        }
        let Some(src) = info.and_then(|m| m.preview.as_ref()) else {
            return;
        };
        // spec: S-0009 claim 24 and S-0012 claim 8 (the preview's pixels, read row by row from its expanded block; a short stream leaves the rest black)
        let mut p = src.decode();
        let generated = if at == DRAFT {
            self.generation.draft.as_ref()
        } else if at == i.maps.len() + self.generation.maps.len() {
            self.generation.selected.as_ref()
        } else {
            None
        };
        if let (Some(preview), Some(biome)) = (generated, biome.as_deref()) {
            crate::mapview::tileset_apply::remap_generated_preview(
                &mut p.rgb,
                &preview.roles,
                biome,
            );
        }
        let mut d = preview_rgba(&p);
        if let Some(biome) = biome {
            crate::mapview::tileset_apply::preview_rgba_with_biome(&mut d.rgba, d.w, d.h, &biome);
        }
        self.previews.insert(key, d);
    }

    /// The chosen map's preview for this frame, uploaded when the image
    /// holds another.
    fn preview_shown(&mut self, changed: &mut Vec<(u32, u32, u32, Vec<u8>)>) -> PreviewShow {
        let (Some(s), Some(i)) = (self.shell.setup.as_ref(), self.install.as_ref()) else {
            return PreviewShow::None;
        };
        let (at, info) = preview_info(i, &self.generation, s.map);
        if !info.is_some_and(|m| m.preview.is_some()) {
            return PreviewShow::None;
        }
        let (key, _) = self.preview_key(i, at);
        let Some(d) = self.previews.get(key) else {
            return PreviewShow::Pending;
        };
        let size = (d.w as i32, d.h as i32);
        if self.previews.uploaded != Some(key) {
            changed.push((PREVIEW_IMAGE, d.w, d.h, d.rgba.clone()));
            self.previews.uploaded = Some(key);
        }
        self.painter.set_image_size(PREVIEW_IMAGE, size);
        PreviewShow::Image {
            id: PREVIEW_IMAGE,
            size,
        }
    }

    /// The skirmish screen, or the picker over it.
    pub(super) fn setup_frame(
        &mut self,
        size: (i32, i32),
        hover: Option<Point>,
        changed: &mut Vec<(u32, u32, u32, Vec<u8>)>,
    ) -> DrawList {
        let preview = self.preview_shown(changed);
        let safe = self.effective_safe();
        let biome_label = self.generation_biome_label();
        let (Some(setup), Some(i)) = (self.shell.setup.as_ref(), self.install.as_ref()) else {
            return DrawList::new();
        };
        let marks = preview_info(i, &self.generation, setup.map)
            .1
            .and_then(|m| m.marks.as_ref());
        let shown = Shown { preview, marks };
        let (maps, facts, list) = self.map_list.rows(&self.shell.picker.query);
        let (mut d, t, metrics) = if self.generation.open {
            self.generation
                .view(
                    shown,
                    biome_label.as_deref(),
                    self.shell.picker.typing,
                    self.touch_seen,
                )
                .view(size, safe, hover, self.screen_scroll)
        } else if self.shell.picker.open {
            // The shell keeps the desktop row offset even in compact mode.
            // Only the independent pixel offset uses the compact row height.
            let (_, pitch) = mappick::MapPicker::list_metrics(size);
            let picker = &mut self.shell.picker;
            let keyboard_mode = self.touch_seen && picker.typing;
            let draw = |p: &mappick::MapPicker| {
                p.view_mobile(
                    size,
                    safe,
                    maps,
                    facts,
                    setup.map,
                    list,
                    &shown,
                    hover,
                    keyboard_mode,
                )
            };
            let mut view = draw(picker);
            // Search, the keyboard and the preview can change the viewport
            // independently. Keep a visible row in view when it shrinks,
            // without undoing a deliberate scroll away from the selection.
            let old_h = self.scroll_metrics.viewport.h;
            let new_h = view.2.viewport.h;
            if new_h > 0
                && new_h < old_h
                && let Some(row) = list.iter().position(|&i| i == setup.map)
            {
                let bottom = (row as i32 + 1) * pitch - picker.scroll_px;
                if bottom > new_h && bottom <= old_h {
                    picker.scroll_px += bottom - new_h;
                    view = draw(picker);
                }
            }
            picker.scroll_px = view.2.clamp(picker.scroll_px);
            view
        } else {
            let listed = Listed {
                any: !list.is_empty(),
                shown,
                dummy: self.shell.dummy,
                deathmatch: self.shell.deathmatch,
            };
            setup.view_listed_safe(
                size,
                safe,
                self.shown_setup_rules(&i.setup),
                self.map_list.entries(),
                hover,
                &listed,
                self.screen_scroll,
            )
        };
        let map = setup.map;
        self.update_scroll_metrics(metrics);
        self.setup_focus.mark(&mut d, &t);
        if self.busy {
            let status = if self.generation.open {
                "Generating map..."
            } else {
                &self.status
            };
            busy_veil(&mut d, size, status);
        } else if !self.generation.open
            && !self.shell.picker.open
            && let Some((at, reason)) = &self.rules_error
            && *at == map
        {
            // Use the heading area and keep the map chooser available.
            let w = (size.0 - safe.left - safe.right - 12).max(1);
            let mut lines = font::wrap(reason, w);
            // An ID can wrap over the entire heading. Keep its location on
            // one line in that case, leaving the other two for the cause.
            if lines.len() > 3
                && let Some((location, cause)) = reason.rsplit_once(": ")
            {
                lines = vec![font::fit(location, w)];
                lines.extend(font::wrap(cause, w));
            }
            for (n, line) in lines.iter().take(3).enumerate() {
                let row = Rect::new(safe.left + 6, safe.top + n as i32 * 13, w, 13);
                d.fill(row, colour::PANEL);
                d.text_centred(row, line, colour::BAD);
            }
        }
        self.setup_targets = t;
        d
    }
}
