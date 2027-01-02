//! A room can identify content without the relay holding a copy.
use super::*;
use glasnost_net::lobby::content::{CHUNK_BYTES, Chunk, MAX_ZIP, Offer, Scripts, WINDOW_BYTES};

fn room(h: &mut Hub, size: u32) -> (String, ConnId, Offer) {
    let source = h.connect(0).unwrap();
    use glasnost_net::lobby::content::{FileInfo, ModInfo};
    let value = Offer::new(
        vec![ModInfo {
            name: "Example".into(),
            scripts: Scripts::default(),
            zip: FileInfo::of(&vec![7; size as usize]),
        }],
        None,
    )
    .unwrap();
    let mut m: ToRelay = lobby::wire::decode(&create(&[SlotKind::Human; 2])).unwrap();
    let ToRelay::Create { offer, .. } = &mut m else {
        unreachable!()
    };
    *offer = Some(value.clone());
    h.receive(0, source, &msg(&m));
    let out = lobby_out(&h.take_out());
    let [(_, FromRelay::Room(v))] = &out[..] else {
        panic!("{out:?}")
    };
    assert_eq!(v.content, Some(value.id));
    (v.code.clone(), source, value)
}

fn fetch(code: &str, offer: &Offer, offset: u32, resume: Option<(u8, [u8; 16])>) -> Vec<u8> {
    msg(&ToRelay::Fetch {
        code: code.into(),
        id: offer.id,
        offset,
        resume,
    })
}

fn supply(to: ConnId, offer: &Offer, offset: u32) -> Vec<u8> {
    let chunk = Chunk {
        id: offer.id,
        offset,
        bytes: vec![7; (offer.size() - offset).min(CHUNK_BYTES) as usize],
    };
    msg(&ToRelay::Supply { to, chunk })
}

fn confirmed(code: &str, offer: &Offer) -> Vec<u8> {
    let mut m: ToRelay = lobby::wire::decode(&join(code, "B", "build-1")).unwrap();
    let ToRelay::Join { content, .. } = &mut m else {
        unreachable!()
    };
    *content = Some(offer.id);
    msg(&m)
}

#[test]
fn preview_requires_a_matching_content_id_and_only_the_host_can_answer_requests() {
    let mut h = hub();
    let (code, host, offer) = room(&mut h, 5);
    let guest = h.connect(0).unwrap();
    let (_, other, _) = room(&mut h, 5);
    h.receive(0, guest, &msg(&ToRelay::Peek { code: code.clone() }));
    assert!(
        matches!(&lobby_out(&h.take_out())[..], [(_, FromRelay::Info(i))] if i.offer.as_ref() == Some(&offer))
    );
    h.receive(0, guest, &join(&code, "B", "build-1"));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(guest, FromRelay::Refused(Refusal::Mismatch(Field::Content)))]
    );
    let bytes = supply(guest, &offer, 0);
    h.receive(0, host, &bytes);
    assert!(h.take_out().is_empty());
    h.receive(1, guest, &fetch(&code, &offer, 0, None));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(
            host,
            FromRelay::Requested {
                to: guest,
                id: offer.id,
                offset: 0
            }
        )]
    );
    h.receive(2, other, &bytes);
    assert!(h.take_out().is_empty());
    h.receive(3, host, &bytes);
    assert!(
        matches!(&lobby_out(&h.take_out())[..], [(to, FromRelay::Content(c))] if *to == guest && c.bytes == [7; 5])
    );
    h.receive(4, guest, &confirmed(&code, &offer));
    assert_eq!(lobby_out(&h.take_out()).len(), 2);
    h.receive(5, host, &bytes);
    assert!(h.take_out().is_empty());
    h.closed(6, host);
    h.take_out();
    let third = h.connect(7).unwrap();
    h.receive(7, third, &fetch(&code, &offer, 0, None));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(
            guest,
            FromRelay::Requested {
                to: third,
                id: offer.id,
                offset: 0
            }
        )]
    );
}

#[test]
fn progressive_download_can_exceed_idle_limit_and_stalls_are_released() {
    let mut h = hub();
    let (code, host, offer) = room(&mut h, WINDOW_BYTES * 4 + 3);
    let guest = h.connect(0).unwrap();
    let mut offset = 0;
    let mut now = 0;
    while offset < offer.size() {
        if offset % WINDOW_BYTES == 0 {
            h.receive(now, guest, &fetch(&code, &offer, offset, None));
            assert_eq!(
                lobby_out(&h.take_out()),
                [(
                    host,
                    FromRelay::Requested {
                        to: guest,
                        id: offer.id,
                        offset
                    }
                )]
            );
        }
        now += 10_000;
        h.heard(now, guest);
        let chunk = supply(guest, &offer, offset);
        assert!(chunk.len() < h.limits().max_message);
        h.receive(now, host, &chunk);
        h.tick(now);
        let out = h.take_out();
        assert!(closes(&out).is_empty());
        assert!(matches!(&lobby_out(&out)[..], [(_, FromRelay::Content(c))] if c.offset == offset));
        offset += CHUNK_BYTES;
    }
    assert!(now > h.limits().idle_ms);
    h.receive(now, guest, &confirmed(&code, &offer));
    assert_eq!(lobby_out(&h.take_out()).len(), 2);
    h.closed(now, guest);
    let stalled = h.connect(now).unwrap();
    h.receive(now, stalled, &fetch(&code, &offer, 0, None));
    now += 31_000;
    h.heard(now, host);
    h.heard(now, stalled);
    h.tick(now);
    assert_eq!(closes(&h.take_out())[0].0, stalled);
}

#[test]
fn no_skipped_bytes_or_unbounded_windows() {
    let mut h = hub();
    let (code, host, offer) = room(&mut h, WINDOW_BYTES + 1);
    let guest = h.connect(0).unwrap();
    let mismatch = [(guest, FromRelay::Refused(Refusal::Mismatch(Field::Content)))];
    h.receive(0, guest, &fetch(&code, &offer, 1, None));
    assert_eq!(lobby_out(&h.take_out()), mismatch);
    h.receive(1, guest, &fetch(&code, &offer, 0, None));
    h.take_out();
    h.receive(2, guest, &fetch(&code, &offer, WINDOW_BYTES, None));
    assert_eq!(lobby_out(&h.take_out()), mismatch);
    h.receive(3, host, &supply(guest, &offer, 1));
    assert_eq!(closes(&h.take_out())[0].0, guest);
    let mut oversized = offer.clone();
    oversized.mods[0].zip.len = MAX_ZIP + 1;
    assert!(!oversized.valid());
    let mut m: ToRelay = lobby::wire::decode(&create(&[SlotKind::Human; 2])).unwrap();
    let ToRelay::Create { offer, .. } = &mut m else {
        unreachable!()
    };
    *offer = Some(oversized);
    let other = h.connect(4).unwrap();
    h.receive(4, other, &msg(&m));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(other, FromRelay::Refused(Refusal::Mismatch(Field::Content)))]
    );
}

#[test]
fn losing_the_last_seat_stops_an_outstanding_download_even_if_play_has_started() {
    for playing in [false, true] {
        let mut h = hub();
        let (code, host, offer) = room(&mut h, CHUNK_BYTES + 1);
        let waiting = h.connect(0).unwrap();
        let seated = h.connect(0).unwrap();
        h.receive(1, waiting, &fetch(&code, &offer, 0, None));
        h.receive(2, host, &supply(waiting, &offer, 0));
        assert!(lobby_out(&h.take_out()).iter().any(|(to, m)| {
            *to == waiting && matches!(m, FromRelay::Content(c) if c.offset == 0)
        }));

        h.receive(3, seated, &confirmed(&code, &offer));
        h.receive(4, seated, &ready());
        if playing {
            h.receive(5, host, &msg(&ToRelay::Start { seat_revision: 0 }));
        }
        h.receive(6, host, &supply(waiting, &offer, CHUNK_BYTES));
        if !playing {
            h.receive(7, host, &msg(&ToRelay::Start { seat_revision: 0 }));
        }
        let out = h.take_out();
        assert!(matches!(&closes(&out)[..], [(to, _)] if *to == waiting));
        let sent = lobby_out(&out);
        assert!(sent.iter().all(|(to, m)| {
            !matches!(m, FromRelay::Content(_))
                && (*to != waiting || matches!(m, FromRelay::Closing(_)))
        }));
        for player in [host, seated] {
            assert!(
                sent.iter()
                    .any(|(to, m)| *to == player && matches!(m, FromRelay::Begin(_)))
            );
        }
        h.receive(8, host, &frames(0, 0, 1));
        assert!(matches!(&game_out(&h.take_out())[..], [(to, _)] if *to == seated));
    }
}

#[test]
fn content_during_play_requires_a_dropped_slots_ticket() {
    let mut h = hub();
    let (code, host, offer) = room(&mut h, CHUNK_BYTES + 1);
    let guest = h.connect(0).unwrap();
    h.receive(0, guest, &confirmed(&code, &offer));
    h.receive(0, guest, &ready());
    h.receive(0, host, &msg(&ToRelay::Start { seat_revision: 0 }));
    let b = lobby_out(&h.take_out())
        .into_iter()
        .find_map(|(to, m)| match m {
            FromRelay::Begin(b) if to == host => Some(b),
            _ => None,
        })
        .unwrap();
    assert_eq!(b.content, Some(offer.id));
    h.closed(1, host);
    h.take_out();
    let back = h.connect(2).unwrap();
    h.receive(2, back, &fetch(&code, &offer, 0, None));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(back, FromRelay::Refused(Refusal::Playing))]
    );
    let mut wrong = b.ticket;
    wrong[0] ^= 1;
    h.receive(3, back, &fetch(&code, &offer, 0, Some((b.you, wrong))));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(back, FromRelay::Refused(Refusal::Ticket))]
    );
    h.receive(4, back, &fetch(&code, &offer, 0, Some((b.you, b.ticket))));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(
            guest,
            FromRelay::Requested {
                to: back,
                id: offer.id,
                offset: 0
            }
        )]
    );
    h.receive(5, guest, &supply(back, &offer, 0));
    assert!(matches!(
        lobby_out(&h.take_out()).as_slice(),
        [(_, FromRelay::Content(_))]
    ));

    // Cover a quiet connection and a receiver that asks again before
    // the hub's next tick as well as a transfer with a chunk in flight.
    let stalled = h.connect(5).unwrap();
    let asking = h.connect(5).unwrap();
    let request = fetch(&code, &offer, 0, Some((b.you, b.ticket)));
    for to in [stalled, asking] {
        h.receive(5, to, &request);
        assert!(matches!(lobby_out(&h.take_out()).as_slice(),
            [(_, FromRelay::Requested { to: client, .. })] if *client == to));
    }

    // The guest plays past the surrender tick before sending the last
    // chunk. The host must forget this ticket instead of retrying.
    let grace = b.params.grace_ticks;
    h.receive(6, guest, &frames_ran(1, grace, 1, grace + 1));
    h.take_out();
    h.receive(7, guest, &supply(back, &offer, CHUNK_BYTES));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(back, FromRelay::Refused(Refusal::Surrendered))]
    );
    h.receive(8, asking, &request);
    assert_eq!(
        lobby_out(&h.take_out()),
        [
            (asking, FromRelay::Refused(Refusal::Surrendered)),
            (guest, FromRelay::CancelSupply { to: asking }),
        ]
    );
    h.tick(9);
    assert_eq!(
        lobby_out(&h.take_out()),
        [
            (stalled, FromRelay::Refused(Refusal::Surrendered)),
            (guest, FromRelay::CancelSupply { to: stalled }),
        ]
    );
    h.receive(10, guest, &supply(back, &offer, CHUNK_BYTES));
    h.receive(10, guest, &supply(stalled, &offer, 0));
    h.tick(11);
    assert!(h.take_out().is_empty());
}

/// A full window with no request for the next one is still a stalled
/// download. Every held stream is released even when the link is healthy.
#[test]
fn the_room_limits_active_downloads_and_reclaims_stalled_windows() {
    let mut h = hub();
    let (code, host, offer) = room(&mut h, WINDOW_BYTES + 1);
    let receivers: Vec<_> = (1..glasnost_ui::setup::MAX_SLOTS)
        .map(|_| h.connect(1).unwrap())
        .collect();
    for &to in &receivers {
        h.receive(1, to, &fetch(&code, &offer, 0, None));
        assert!(matches!(
            lobby_out(&h.take_out()).as_slice(),
            [(_, FromRelay::Requested { .. })]
        ));
    }
    let waiting = h.connect(2).unwrap();
    h.receive(2, waiting, &fetch(&code, &offer, 0, None));
    assert_eq!(
        lobby_out(&h.take_out()),
        [(waiting, FromRelay::Refused(Refusal::RoomFull))]
    );
    for offset in (0..WINDOW_BYTES).step_by(CHUNK_BYTES as usize) {
        h.receive(3, host, &supply(receivers[0], &offer, offset));
    }
    assert_eq!(
        lobby_out(&h.take_out()).len(),
        (WINDOW_BYTES / CHUNK_BYTES) as usize
    );
    for &c in receivers.iter().chain([&host, &waiting]) {
        h.heard(30_004, c);
    }
    h.tick(30_004);
    let out = h.take_out();
    let closed = closes(&out);
    assert_eq!(closed.len(), receivers.len());
    assert!(
        receivers
            .iter()
            .all(|c| closed.iter().any(|(id, _)| id == c))
    );
    // Only the first receiver's window was already served. The rest
    // must release their queue entries before the next request.
    let notices = lobby_out(&out);
    for &to in &receivers {
        assert_eq!(
            notices.contains(&(host, FromRelay::CancelSupply { to })),
            to != receivers[0]
        );
    }
    h.receive(30_005, waiting, &fetch(&code, &offer, 0, None));
    assert!(matches!(
        lobby_out(&h.take_out()).as_slice(),
        [(_, FromRelay::Requested { .. })]
    ));
    h.closed(30_006, host);
    h.tick(30_007);
    assert_eq!(closes(&h.take_out())[0].0, waiting);
}

/// Another readmission may change the first live slot between two windows.
/// The original sender stays responsible until its link goes away.
#[test]
fn overlapping_reconnects_keep_the_download_on_its_live_sender() {
    for lose_sender in [false, true] {
        let mut h = hub();
        let (code, host, offer) = room(&mut h, WINDOW_BYTES + 1);
        h.receive(
            0,
            host,
            &msg(&ToRelay::Edit(lobby::Edit::Row {
                row: 2,
                kind: SlotKind::Human,
            })),
        );
        let guest = h.connect(0).unwrap();
        let source = h.connect(0).unwrap();
        for c in [guest, source] {
            h.receive(0, c, &confirmed(&code, &offer));
        }
        for c in [guest, source] {
            h.receive(0, c, &ready());
        }
        h.receive(0, host, &msg(&ToRelay::Start { seat_revision: 0 }));
        let mut tickets = [[0; 16]; 3];
        for (c, m) in lobby_out(&h.take_out()) {
            if let FromRelay::Begin(b) = m {
                assert_eq!([host, guest, source][b.you as usize], c);
                tickets[b.you as usize] = b.ticket;
            }
        }
        h.closed(1, host);
        h.closed(1, guest);
        h.take_out();

        // Slot 1 is downloading from slot 2. Slot 0 already has the files.
        let cold = h.connect(2).unwrap();
        let resume = Some((1, tickets[1]));
        h.receive(2, cold, &fetch(&code, &offer, 0, resume));
        assert!(
            matches!(lobby_out(&h.take_out()).as_slice(), [(c, FromRelay::Requested { .. })] if *c == source)
        );
        for offset in (0..WINDOW_BYTES).step_by(CHUNK_BYTES as usize) {
            h.receive(3, source, &supply(cold, &offer, offset));
        }
        let warm = h.connect(4).unwrap();
        let reconnect = |slot: u8| {
            let mut m: ToRelay =
                lobby::wire::decode(&rejoin(&code, slot, tickets[slot as usize])).unwrap();
            let ToRelay::Rejoin { content, .. } = &mut m else {
                unreachable!()
            };
            *content = Some(offer.id);
            msg(&m)
        };
        h.receive(4, warm, &reconnect(0));
        h.receive(5, warm, &msg(&ToRelay::CaughtUp));
        h.receive(6, source, &marker(2, 0, 0));
        assert_eq!(h.stats().readmitted, 1);
        h.take_out();

        if lose_sender {
            h.closed(7, source);
            h.take_out();
        }
        h.receive(8, cold, &fetch(&code, &offer, WINDOW_BYTES, resume));
        let out = h.take_out();
        if lose_sender {
            // A retryable closing notice, never a permanent content mismatch.
            assert!(
                matches!(lobby_out(&out).as_slice(), [(to, FromRelay::Closing(_))] if *to == cold),
                "{:?}",
                lobby_out(&out)
            );
            let retry = h.connect(9).unwrap();
            h.receive(9, retry, &fetch(&code, &offer, 0, resume));
            assert!(
                matches!(lobby_out(&h.take_out()).as_slice(), [(c, FromRelay::Requested { .. })] if *c == warm)
            );
        } else {
            assert_eq!(
                lobby_out(&out),
                [(
                    source,
                    FromRelay::Requested {
                        to: cold,
                        id: offer.id,
                        offset: WINDOW_BYTES
                    }
                )]
            );
            h.receive(9, source, &supply(cold, &offer, WINDOW_BYTES));
            assert!(
                matches!(lobby_out(&h.take_out()).as_slice(), [(to, FromRelay::Content(_))] if *to == cold)
            );
            h.receive(10, cold, &reconnect(1));
            assert_eq!(h.rejoining(&code), Some(1));
            h.receive(11, cold, &msg(&ToRelay::CaughtUp));
            h.receive(12, warm, &marker(0, h.kept(&code, 0).unwrap(), 1));
            assert_eq!(h.stats().readmitted, 2);
        }
    }
}

#[test]
fn option_edits_broadcast_to_both_members_and_stale_consent_is_refused() {
    use glasnost_net::lobby::content::{FileInfo, ModInfo};
    use glasnost_sim::mod_options::{
        Constraint, Constraints, Domain, Entry, ModOptions, Value as Choice,
    };

    let mut h = hub();
    let host = h.connect(0).unwrap();
    let guest = h.connect(0).unwrap();
    let package = ModInfo {
        name: "Test".into(),
        scripts: Scripts::default(),
        zip: FileInfo::of(b"test"),
    };
    let files = Offer::new(vec![package], None).unwrap();
    let mut m: ToRelay = lobby::wire::decode(&create(&[SlotKind::Human; 2])).unwrap();
    let ToRelay::Create {
        offer,
        constraints,
        setup,
        ..
    } = &mut m
    else {
        unreachable!()
    };
    *offer = Some(files.clone());
    *constraints = Constraints::new(vec![Constraint {
        mod_id: "test".into(),
        key: "waves".into(),
        domain: Domain::Bool,
    }])
    .unwrap();
    setup.mod_options = ModOptions::new(vec![Entry {
        mod_id: "test".into(),
        key: "waves".into(),
        value: Choice::Bool(false),
    }])
    .unwrap();
    h.receive(0, host, &msg(&m));
    let out = lobby_out(&h.take_out());
    let [(_, FromRelay::Room(v))] = &out[..] else {
        panic!("{out:?}")
    };
    h.receive(1, guest, &confirmed(&v.code, &files));
    h.receive(2, guest, &ready());
    h.take_out();

    let edit = msg(&ToRelay::Edit(lobby::Edit::ModOption {
        revision: 0,
        mod_id: "test".into(),
        key: "waves".into(),
        value: Choice::Bool(true),
    }));
    h.receive(3, guest, &edit);
    assert_eq!(
        lobby_out(&h.take_out()),
        [(guest, FromRelay::Refused(Refusal::NotHost))]
    );
    h.receive(4, host, &edit);
    let views = lobby_out(&h.take_out());
    assert_eq!(views.len(), 2);
    for (to, m) in &views {
        let FromRelay::Room(v) = m else {
            panic!("{m:?}")
        };
        assert_eq!(v.you, *to);
        assert_eq!(v.content, Some(files.id));
        assert_eq!(v.seat_revision, 1);
        assert_eq!(v.setup.mod_options.as_slice()[0].value, Choice::Bool(true));
        assert!(v.members.iter().all(|m| !m.ready));
    }
    for (sender, stale) in [
        (guest, ready()),
        (host, edit),
        (host, msg(&ToRelay::Start { seat_revision: 0 })),
    ] {
        h.receive(5, sender, &stale);
        assert_eq!(
            lobby_out(&h.take_out()),
            [(sender, FromRelay::Refused(Refusal::SeatsChanged))]
        );
    }
    h.receive(
        6,
        guest,
        &msg(&ToRelay::Ready {
            seat_revision: 1,
            ready: true,
            map_hash: "m4".into(),
        }),
    );
    h.take_out();
    h.receive(7, host, &msg(&ToRelay::Start { seat_revision: 1 }));
    let begins = lobby_out(&h.take_out());
    assert_eq!(begins.len(), 2);
    for (to, m) in &begins {
        let FromRelay::Begin(b) = m else {
            panic!("{m:?}")
        };
        let (_, FromRelay::Room(v)) = views.iter().find(|(id, _)| id == to).unwrap() else {
            unreachable!()
        };
        assert_eq!(b.check_room(v), Ok(()));
    }
    let (_, FromRelay::Begin(b)) = begins.iter().find(|(id, _)| *id == guest).unwrap() else {
        unreachable!()
    };
    h.closed(8, guest);
    h.take_out();
    let back = h.connect(9).unwrap();
    h.receive(
        9,
        back,
        &msg(&ToRelay::Rejoin {
            code: v.code.clone(),
            content: b.content,
            slot: b.you,
            ticket: b.ticket,
            build: b.build.clone(),
            rules_hash: b.rules_hash.clone(),
            mission: None,
        }),
    );
    assert!(lobby_out(&h.take_out()).contains(&(back, FromRelay::Rejoined(b.clone()))));
}
