//! Option controls edit a local choice or send one host request. The room
//! always displays the last authoritative revision, including after migration.

use glasnost_net::lobby::{Edit, MapChoice, RoomView, ToRelay};
use glasnost_sim::mod_options::{Entry, ModOptions};
use glasnost_ui::draw::DrawList;
use glasnost_ui::geom::Point;
use glasnost_ui::setup::{Setup, SetupHit, options};
use glasnost_ui::shell::Screen;
use sha2::{Digest, Sha256};

use super::{BrowserRole, Client, Intent, Net};
use crate::game::client::Key;
use crate::game::mod_package::ModSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::game::client) enum OptionNote {
    Refused,
    Regenerate,
    NotSaved,
    RegenerateAndNotSaved,
}

impl OptionNote {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Refused => "The room refused that option.",
            Self::Regenerate => "Options changed. Generate a new map.",
            Self::NotSaved => "Could not save options on this device.",
            Self::RegenerateAndNotSaved => "Could not save options. Generate a new map.",
        }
    }
}

pub(super) fn ticket_digest(setup: &Setup) -> Option<[u8; 32]> {
    (!setup.mod_options.is_empty()).then(|| {
        Sha256::new()
            .chain_update(b"glasnost.rejoin.options.v1")
            .chain_update(setup.mod_options.digest())
            .chain_update([u8::from(setup.option_layout_selected)])
            .finalize()
            .into()
    })
}

impl Net {
    fn option_lock(&self, v: &RoomView) -> Option<&'static str> {
        if self
            .sharing
            .active
            .as_ref()
            .is_some_and(|s| s.offer.mission.is_some())
        {
            Some("Campaign options are fixed when the room is created.")
        } else if self
            .sharing
            .active
            .as_ref()
            .is_some_and(|s| s.saved.is_some())
        {
            Some("These options belong to the saved game.")
        } else if v.host != v.you {
            Some("Only the host can change these options.")
        } else if v.setup.option_layout_selected {
            Some(
                "This generated map fixes the options. Switch maps to edit or generate a new map before hosting.",
            )
        } else {
            None
        }
    }

    /// Keep a revision pending through unrelated chat and ready broadcasts.
    /// A matching confirmation keeps keyboard focus, even for migrated hosts.
    pub(super) fn confirm_options(&mut self, v: &RoomView) -> Option<Entry> {
        let (revision, _) = self.pending_options.as_ref()?;
        if *revision == v.seat_revision && v.you == v.host {
            return None;
        }
        let (revision, expected) = self.pending_options.take()?;
        if !(v.you == v.host
            && revision.checked_add(1) == Some(v.seat_revision)
            && self
                .room
                .as_ref()
                .is_some_and(|old| old.you == v.you && old.host == v.host)
            && self.option_lock(v).is_none()
            && expected == v.setup.mod_options)
        {
            return None;
        }
        // Persist only the one requested change, never other room values.
        let previous = &self.room.as_ref()?.setup.mod_options;
        expected
            .as_slice()
            .iter()
            .zip(previous.as_slice())
            .find_map(|(new, old)| (new != old).then(|| new.clone()))
    }

    pub(super) fn map_edit(&self, map: MapChoice, bound: bool, revision: u64) -> Edit {
        if bound {
            Edit::SelectBoundLayout { revision }
        } else if self.sharing.has_binding() {
            Edit::UnboundMap { revision, map }
        } else {
            Edit::Map(map)
        }
    }
}

impl Client {
    fn option_values(&self) -> Option<(&ModSet, ModOptions, Option<&'static str>)> {
        let data = match self.shell.screen {
            Screen::Room => {
                let net = self.net.as_ref()?;
                let v = net.room.as_ref()?;
                (
                    net.sharing.package()?,
                    v.setup.mod_options.clone(),
                    net.option_lock(v),
                )
            }
            Screen::Setup => (
                self.active_mod()?,
                self.shell.setup.as_ref()?.mod_options.clone(),
                None,
            ),
            Screen::Campaigns if !self.campaign.guest_briefing => {
                let p = self
                    .campaign
                    .retry_override
                    .as_ref()
                    .map(|ov| ov.package.as_ref())
                    .or_else(|| self.active_mod())?;
                let vals = self
                    .campaign
                    .retry_override
                    .as_ref()
                    .map(|ov| ov.mod_options.clone())
                    .unwrap_or_else(|| self.settings.mod_options.resolve(p));
                (p, vals, None)
            }
            Screen::Multiplayer
                if self.share_host.is_some()
                    && self.files.host.is_none()
                    && self.campaign.pending_coop_host.is_none() =>
            {
                let p = self.active_mod()?;
                (p, self.settings.mod_options.resolve(p), None)
            }
            _ => return None,
        };
        (!data.1.is_empty()).then_some(data)
    }

    fn reset_option_controls(&mut self) {
        self.reset_net_controls();
        self.setup_targets = Default::default();
        self.setup_focus = Default::default();
        self.chat_field = None;
        self.option_note = None;
        self.local_option_note_pending = false;
        self.pending_typing_scroll = false;
        if let Some(net) = &mut self.net {
            net.typing = false;
            net.confirm_layout = None;
        }
    }

    pub(in crate::game::client) fn open_options(&mut self) {
        if self.busy || self.option_values().is_none() {
            return;
        }
        self.reset_option_controls();
        // This modal consumes arrow releases. Do not carry menu navigation
        // into a later game as camera movement (S-0213 claim 23).
        self.held = [false; 4];
        self.options_open = true;
    }

    pub(in crate::game::client) fn close_options(&mut self) {
        if std::mem::take(&mut self.options_open) {
            self.reset_option_controls();
        }
    }

    fn dismiss_options(&mut self) {
        // Outside a room there is no footer to carry a warning after
        // dismissal. Let the player see the change before closing.
        if self.local_option_note_pending {
            self.reset_scroll();
        } else {
            self.close_options();
        }
    }

    pub(in crate::game::client) fn option_frame(&mut self, hover: Option<Point>) -> DrawList {
        let Some((package, values, lock)) = self.option_values() else {
            self.close_options();
            return DrawList::new();
        };
        let (mut draw, targets, metrics) = options::view(
            self.ui_size(),
            self.effective_safe(),
            hover,
            self.screen_scroll,
            package.options(),
            &values,
            lock.map_or(
                options::Access::Edit(self.option_note.map(OptionNote::message)),
                options::Access::Locked,
            ),
        );
        self.setup_targets = targets;
        // A host can close the panel before the first frame after an
        // acknowledgement. Only retire feedback the panel actually shows.
        if lock.is_none() && self.screen_scroll == 0 {
            self.local_option_note_pending = false;
            if let Some(net) = &mut self.net
                && net.option_notice == self.option_note
            {
                net.option_notice = None;
            }
        }
        self.setup_focus.mark(&mut draw, &self.setup_targets);
        self.update_scroll_metrics(metrics);
        draw
    }

    pub(in crate::game::client) fn option_key(&mut self, key: Key) {
        if key == Key::Escape {
            self.dismiss_options();
        } else if matches!(key, Key::PageUp | Key::PageDown) {
            let step = self.scroll_metrics.viewport.h.max(1);
            self.scroll_screen(if key == Key::PageUp { -step } else { step });
        } else if !self.setup_targets.stops.is_empty()
            && let Some(nav) = self.nav_of(key)
        {
            // During a revision change the cursor may survive but no
            // controls are safe to navigate until the new frame is drawn.
            let hit = self.setup_focus.nav(&self.setup_targets, nav);
            if self.setup_focus.at != Some(SetupHit::OptionsDone) {
                self.scroll_focus_into_view(self.setup_focus.rect(&self.setup_targets));
            }
            if let Some(hit) = hit
                && self.setup_targets.rect_of(&hit).is_some()
            {
                self.option_press(hit);
            }
        }
    }

    pub(in crate::game::client) fn option_press(&mut self, hit: SetupHit) {
        if hit == SetupHit::OptionsDone {
            return self.dismiss_options();
        }
        let Some((package, mut values, None)) = self.option_values() else {
            return;
        };
        let Some(entry) = options::edit(package.options(), &values, hit) else {
            return;
        };
        if values
            .set(&entry.mod_id, &entry.key, entry.value.clone())
            .is_err()
            || package.option_constraints().validate(&values).is_err()
        {
            return;
        }
        if self.shell.screen == Screen::Room {
            let Some(net) = self.net.as_mut() else {
                return;
            };
            let Some(v) = net.room.as_ref() else {
                return;
            };
            if net.pending_options.is_some() || net.begin.is_some() {
                return;
            }
            let revision = v.seat_revision;
            net.pending_options = Some((revision, values));
            net.send(&ToRelay::Edit(Edit::ModOption {
                revision,
                mod_id: entry.mod_id,
                key: entry.key,
                value: entry.value,
            }));
        } else if self.shell.screen == Screen::Campaigns
            && let Some(ov) = self.campaign.retry_override.as_mut()
        {
            let _ = ov
                .mod_options
                .set(&entry.mod_id, &entry.key, entry.value)
                .and_then(|()| ov.package.option_constraints().validate(&ov.mod_options));
        } else {
            self.remember_options(entry);
        }
    }

    pub(super) fn remember_options(&mut self, entry: Entry) {
        let Some(package) = self.package.as_deref() else {
            return;
        };
        // A migrated host may edit the room, but only the original host
        // can persist an edit for the same locally applied option owners.
        if self.shell.screen == Screen::Room
            && !self.net.as_ref().is_some_and(|net| {
                matches!(
                    net.intent,
                    Intent::Host | Intent::Browser(BrowserRole::Host)
                ) && net
                    .sharing
                    .package()
                    .is_some_and(|p| p.shares_option_owners(package))
            })
        {
            return;
        }
        let mut values = self.settings.mod_options.resolve(package);
        if values.set(&entry.mod_id, &entry.key, entry.value).is_err()
            || package.option_constraints().validate(&values).is_err()
        {
            return;
        }
        self.settings.mod_options.remember(package, &values);
        if let Some(s) = &mut self.shell.setup {
            s.mod_options = values;
        }
        let old_note = self.option_note;
        let regenerate = self.invalidate_option_maps()
            || matches!(
                old_note,
                Some(OptionNote::Regenerate | OptionNote::RegenerateAndNotSaved)
            );
        let unsaved = self
            .store
            .as_ref()
            .is_none_or(|store| store.write(&self.settings.to_text()).is_err());
        let note = match (regenerate, unsaved) {
            (true, true) => Some(OptionNote::RegenerateAndNotSaved),
            (true, false) => Some(OptionNote::Regenerate),
            (false, true) => Some(OptionNote::NotSaved),
            (false, false) => None,
        };
        if let Some(net) = &mut self.net {
            // Until presented in the panel or room, keep the notice
            // independent of transient messages from the relay.
            net.option_notice = note;
        }
        if self.options_open {
            self.option_note = note;
        }
        if self.options_open && self.option_note != old_note {
            self.local_option_note_pending = note.is_some() && self.shell.screen != Screen::Room;
            self.setup_targets = Default::default();
            self.cancel_game_gesture();
            self.reset_scroll();
        }
    }
}
