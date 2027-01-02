//! The hub grants a guest a single, bounded window from one serving member.
//! There is no archive cache. A window is valid only on its original two
//! connections, in the same room and phase. A fresh request acknowledges it.

use super::{ConnId, Entry, Field, FromRelay, Hub, MAX_SLOTS, Refusal, RoomId, Ticket};
use crate::lobby::content::{Chunk, ContentId, Offer, WINDOW_BYTES};

#[derive(Clone, Debug)]
pub(super) struct Fetch {
    room: RoomId,
    source: ConnId,
    id: ContentId,
    slot: Option<u8>,
    next: u32,
    end: u32,
    progress: u64,
}

const MISMATCH: Refusal = Refusal::Mismatch(Field::Content);
const INTERRUPTED: &str = "shared content transfer interrupted";

impl Fetch {
    fn surrendered(&self, entry: &Entry) -> bool {
        matches!((&entry.game, self.slot), (Some(g), Some(slot)) if g.human(slot) && g.surrendered(slot))
    }

    // A window stays with the same live peer even if a lower-numbered
    // slot is readmitted while this guest is still downloading.
    fn has_source(&self, entry: &Entry) -> bool {
        match (&entry.game, self.slot) {
            (None, None) => entry.room.host() == self.source,
            (Some(game), Some(_)) => game.slot_of(self.source).is_some(),
            _ => false,
        }
    }
}

impl Hub {
    /// Ordinary downloads are only for a lobby with an open seat. In a game,
    /// authenticate a returning slot *before* asking a live player for data.
    /// The normal Rejoin still runs after the receiver has resolved the rules.
    fn provider(
        &self,
        room: RoomId,
        resume: Option<(u8, Ticket)>,
    ) -> Result<(&Offer, ConnId), Refusal> {
        let entry = self.rooms.get(&room).ok_or(Refusal::NoRoom)?;
        let offer = entry.room.offer().ok_or(MISMATCH)?;
        match (&entry.game, resume) {
            (None, None) => {
                if entry.room.info().open == 0 {
                    return Err(Refusal::RoomFull);
                }
                Ok((offer, entry.room.host()))
            }
            (Some(_), None) => Err(Refusal::Playing),
            (None, Some(_)) => Err(Refusal::NoGame),
            (Some(game), Some((slot, ticket))) => {
                if !game.human(slot) || game.tickets[usize::from(slot)] != ticket {
                    return Err(Refusal::Ticket);
                }
                if game.surrendered(slot) {
                    return Err(Refusal::Surrendered);
                }
                if game.conns[usize::from(slot)].is_some()
                    || game.has_terminal_conn(slot)
                    || game.rejoin.as_ref().is_some_and(|r| r.slot == slot)
                {
                    return Err(Refusal::Rejoining);
                }
                let (_, source) = game.live().next().ok_or(Refusal::NoGame)?;
                Ok((offer, source))
            }
        }
    }

    pub(super) fn fetch(
        &mut self,
        now: u64,
        to: ConnId,
        code: &str,
        id: ContentId,
        offset: u32,
        resume: Option<(u8, Ticket)>,
    ) -> Result<(), Refusal> {
        let room = self.typed_room(code).ok_or(Refusal::NoRoom)?;
        let (offer, first_source) = self.provider(room, resume)?;
        if id != offer.id || offset >= offer.size() {
            return Err(MISMATCH);
        }
        let receiver = &self.conns[&to];
        if receiver.room.is_some() {
            return Err(Refusal::InRoom);
        }
        let slot = resume.map(|r| r.0);
        let source = match &receiver.fetch {
            None if offset == 0 => {
                let active = self
                    .conns
                    .values()
                    .filter_map(|c| c.fetch.as_ref())
                    .filter(|f| f.room == room && f.next < offer.size());
                if active.count() >= MAX_SLOTS - 1 {
                    return Err(Refusal::RoomFull);
                }
                first_source
            }
            Some(f)
                if f.room == room
                    && f.id == id
                    && f.slot == slot
                    && f.next == offset
                    && f.end == offset =>
            {
                if !f.has_source(&self.rooms[&room]) {
                    // A disconnect is retryable. A content refusal would
                    // tell a returning player to forget their valid ticket.
                    self.close(now, to, INTERRUPTED);
                    return Ok(());
                }
                f.source
            }
            _ => return Err(MISMATCH),
        };
        let end = offer.window_end(offset);
        self.conns.get_mut(&to).expect("receiver").fetch = Some(Fetch {
            room,
            source,
            id,
            slot,
            next: offset,
            end,
            progress: now,
        });
        self.send_lobby(now, source, &FromRelay::Requested { to, id, offset });
        Ok(())
    }

    /// Free the sender's queue entry before we can grant this capacity
    /// to another connection. Once a chunk arrives the sender has already
    /// dequeued the entire window. The lobby link preserves this ordering.
    pub(super) fn cancel_fetch(&mut self, now: u64, to: ConnId) {
        if let Some(f) = self.conns.get_mut(&to).and_then(|c| c.fetch.take())
            && f.next < f.end
            && f.next.is_multiple_of(WINDOW_BYTES)
        {
            self.send_lobby(now, f.source, &FromRelay::CancelSupply { to });
        }
    }

    /// A dropped sender can be retried. A seat past its grace period
    /// cannot, so report the same refusal as a new Fetch would receive.
    fn stop_fetch(&mut self, now: u64, to: ConnId) {
        let Some(f) = self.conns.get(&to).and_then(|c| c.fetch.as_ref()) else {
            return;
        };
        if self.rooms.get(&f.room).is_some_and(|e| f.surrendered(e)) {
            self.refuse(now, to, Refusal::Surrendered);
        } else {
            self.close(now, to, INTERRUPTED);
        }
    }

    pub(super) fn supply(&mut self, now: u64, source: ConnId, to: ConnId, chunk: Chunk) {
        let Some(receiver) = self.conns.get_mut(&to) else {
            return;
        };
        let Some(f) = receiver.fetch.as_mut().filter(|f| f.source == source) else {
            return;
        };
        let Some(entry) = self.rooms.get(&f.room) else {
            return;
        };
        let allowed = match (&entry.game, f.slot) {
            (None, None) => entry.room.info().open > 0,
            (Some(game), Some(slot)) => {
                game.human(slot)
                    && game.conns[usize::from(slot)].is_none()
                    && !game.has_terminal_conn(slot)
                    && !game.surrendered(slot)
                    && game.rejoin.as_ref().is_none_or(|r| r.slot != slot)
            }
            _ => false,
        };
        if !allowed || !f.has_source(entry) || !chunk.fits(&f.id, f.next, f.end) {
            return self.stop_fetch(now, to);
        }
        f.next += chunk.bytes.len() as u32;
        f.progress = now;
        // A slow but advancing download can exceed the pre-Join idle limit.
        // Pings and empty requests alone cannot keep the connection alive.
        receiver.idle_since = Some(now);
        self.send_lobby(now, to, &FromRelay::Content(chunk));
    }

    /// Abort a stalled request or one whose source/room has gone away.
    pub(super) fn expire_fetches(&mut self, now: u64) {
        let expired: Vec<_> = self
            .conns
            .iter()
            .filter_map(|(&to, receiver)| {
                let f = receiver.fetch.as_ref()?;
                let Some(entry) = self.rooms.get(&f.room) else {
                    return Some(to);
                };
                let gone = !f.has_source(entry) || f.surrendered(entry);
                // Include gaps between windows. A receiver must not be able
                // to retain a stream indefinitely by sending only pings.
                let pending = entry.room.offer().is_some_and(|o| f.next < o.size());
                (gone || (pending && now.saturating_sub(f.progress) >= 30_000)).then_some(to)
            })
            .collect();
        for to in expired {
            self.stop_fetch(now, to);
        }
    }
}
