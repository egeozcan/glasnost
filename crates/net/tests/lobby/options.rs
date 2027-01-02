//! Synthetic option domains and offers. The relay has no ZIP parser or UI.
use super::*;
use glasnost_net::lobby::content::{
    FileInfo, LayoutBinding, MAX_MODS, ModInfo, Offer, OptionSource, Resume,
};
use glasnost_sim::mod_options::{
    Constraint, Constraints, Domain, Entry, MAX_CHOICES, MAX_OPTIONS, MAX_PER_MOD, ModOptions,
    Value::{self as Choice, Bool, Enum, Int},
};

fn package(name: &str) -> ModInfo {
    ModInfo {
        name: name.into(),
        zip: FileInfo::of(name.as_bytes()),
        scripts: Default::default(),
    }
}

fn inputs() -> (Constraints, ModOptions) {
    let rows = [
        (
            "tickets",
            Domain::Int {
                min: -10,
                max: 10,
                step: 5,
            },
            Int(-5),
        ),
        ("waves", Domain::Bool, Bool(false)),
        (
            "weather",
            Domain::Enum(vec!["dry".into(), "wet".into()]),
            Enum("dry".into()),
        ),
    ];
    let (domains, values) = rows
        .into_iter()
        .map(|(key, domain, value)| {
            (
                Constraint {
                    mod_id: "example".into(),
                    key: key.into(),
                    domain,
                },
                Entry {
                    mod_id: "example".into(),
                    key: key.into(),
                    value,
                },
            )
        })
        .unzip();
    (
        Constraints::new(domains).unwrap(),
        ModOptions::new(values).unwrap(),
    )
}

fn request(bound: bool) -> ToRelay {
    let mut m = create();
    let ToRelay::Create {
        offer,
        constraints,
        setup,
        map,
        ..
    } = &mut m
    else {
        unreachable!()
    };
    (*constraints, setup.mod_options) = inputs();
    setup.slots[3] = Slot::closed();
    setup.option_layout_selected = bound;
    let mods = vec![package("Example")];
    *offer = Some(if bound {
        map.label = "Generated map".into();
        Offer::with_layout_binding(
            mods,
            FileInfo::of(b"map"),
            LayoutBinding {
                map: map.clone(),
                options: setup.mod_options.clone(),
            },
        )
        .unwrap()
    } else {
        Offer::new(mods, None).unwrap()
    });
    m
}

fn guest(room: &Room) -> ToRelay {
    let info = room.info();
    let mut m = join("Bea");
    let ToRelay::Join {
        content,
        option_layout_selected,
        map_hash,
        ..
    } = &mut m
    else {
        unreachable!()
    };
    *content = info.offer.map(|o| o.id);
    *option_layout_selected = info.option_layout_selected;
    *map_hash = info.map.hash;
    m
}

fn change(revision: u64, key: &str, value: Choice) -> Edit {
    Edit::ModOption {
        revision,
        mod_id: "example".into(),
        key: key.into(),
        value,
    }
}

#[test]
fn create_requires_exact_domains_and_authorized_layout() {
    for case in 0..10 {
        let mut m = request(true);
        let ToRelay::Create {
            offer,
            constraints,
            setup,
            map,
            ..
        } = &mut m
        else {
            unreachable!()
        };
        match case {
            0 => *constraints = Constraints::default(),
            1 => setup.mod_options = ModOptions::default(),
            2 => setup
                .mod_options
                .set("example", "tickets", Int(-4))
                .unwrap(),
            3 => setup
                .mod_options
                .set("example", "waves", Bool(true))
                .unwrap(),
            4 => setup.option_layout_selected = false,
            5 => map.starts -= 1,
            6 => *offer = None,
            7 => *offer = Offer::new(vec![], Some(FileInfo::of(b"map"))),
            8 => *offer = Offer::new(vec![package("Example")], Some(FileInfo::of(b"map"))),
            _ => {
                let mut domains = constraints.as_slice().to_vec();
                domains[2].domain = Domain::Bool;
                *constraints = Constraints::new(domains).unwrap();
            }
        }
        assert!(
            Room::create("CODE0000".into(), HOST, &m).is_err(),
            "case {case}"
        );
    }
    let mut m = request(false);
    let ToRelay::Create { offer, .. } = &mut m else {
        unreachable!()
    };
    *offer = None;
    assert!(Room::create("CODE0000".into(), HOST, &m).is_err());
}

#[test]
fn edits_are_atomic_host_only_and_require_fresh_consent_after_reverting() {
    let mut r = Room::create("CODE0000".into(), HOST, &request(false)).unwrap();
    r.join(B, &guest(&r)).unwrap();
    r.set_ready(B, true, "m4", 0).unwrap();
    let before = r.clone();
    let waves = change(0, "waves", Bool(true));
    assert_eq!(r.edit(C, &waves), Err(Refusal::NotInRoom));
    assert_eq!(r.edit(B, &waves), Err(Refusal::NotHost));
    for edit in [
        change(0, "tickets", Int(-4)),
        change(0, "tickets", Int(15)),
        change(0, "waves", Int(1)),
        change(0, "weather", Enum("fog".into())),
        change(0, "unknown", Bool(true)),
        Edit::ModOption {
            revision: 0,
            mod_id: "other".into(),
            key: "waves".into(),
            value: Bool(true),
        },
        Edit::SelectBoundLayout { revision: 0 },
        Edit::UnboundMap {
            revision: 0,
            map: map("other", 3),
        },
    ] {
        assert!(r.edit(HOST, &edit).is_err());
        assert_eq!(r, before);
    }

    r.edit(HOST, &waves).unwrap();
    assert!(!r.ready(B));
    r.edit(HOST, &change(1, "waves", Bool(false))).unwrap();
    assert_eq!(r.setup(), before.setup());
    assert_eq!(r.set_ready(B, true, "m4", 0), Err(Refusal::SeatsChanged));
    assert_eq!(r.edit(HOST, &waves), Err(Refusal::SeatsChanged));
    r.edit(HOST, &change(2, "tickets", Int(10))).unwrap();
    r.edit(HOST, &change(3, "weather", Enum("wet".into())))
        .unwrap();
    assert_eq!(r.offer(), before.offer());
    r.set_ready(B, true, "m4", 4).unwrap();
    assert_eq!(
        r.start(HOST, 5, Params::default(), 0),
        Err(Refusal::SeatsChanged)
    );
    let view = r.view(B);
    let mut begin = r
        .start(HOST, 5, Params::default(), 4)
        .unwrap()
        .begin_for(B)
        .unwrap();
    assert_eq!(begin.check_room(&view), Ok(()));
    begin.setup.mod_options = before.setup().mod_options.clone();
    assert_eq!(begin.check_room(&view), Err(Field::Setup));
    assert_eq!(r.edit(HOST, &waves), Err(Refusal::Playing));
}

#[test]
fn identical_map_rows_still_require_the_peeked_source_and_restore_frozen_values() {
    let mut r = Room::create("CODE0000".into(), HOST, &request(true)).unwrap();
    let preview = guest(&r);
    let alias = r.map().clone();
    let original = r.setup().mod_options.clone();
    let unbind = Edit::UnboundMap {
        revision: 0,
        map: alias.clone(),
    };
    let bind = Edit::SelectBoundLayout { revision: 2 };
    let edit = change(1, "tickets", Int(10));
    for command in [&unbind, &bind, &edit] {
        let bytes = lobby::wire::encode(command);
        assert_eq!(lobby::wire::decode::<Edit>(&bytes).as_ref(), Ok(command));
    }
    assert!(r.info().option_layout_selected);
    assert!(r.edit(HOST, &change(0, "tickets", Int(10))).is_err());
    assert!(r.edit(HOST, &Edit::Map(alias.clone())).is_err());
    r.join(B, &preview).unwrap();
    assert_eq!(r.edit(B, &unbind), Err(Refusal::NotHost));
    r.set_ready(B, true, "m4", 0).unwrap();
    r.edit(HOST, &unbind).unwrap();
    assert!(!r.info().option_layout_selected);
    assert!(!r.ready(B));
    assert_eq!(r.map(), &alias);
    r.edit(
        HOST,
        &Edit::Row {
            row: 3,
            kind: SlotKind::Human,
        },
    )
    .unwrap();
    r.set_ready(B, true, "m4", 1).unwrap();
    let before = r.clone();
    // An open row makes a stale join observably different from a full room.
    assert_eq!(r.join(C, &preview), Err(Refusal::Mismatch(Field::MapHash)));
    assert_eq!(r.edit(HOST, &unbind), Err(Refusal::SeatsChanged));
    assert_eq!(r.edit(HOST, &bind), Err(Refusal::SeatsChanged));
    assert_eq!(r, before);

    r.edit(
        HOST,
        &Edit::Row {
            row: 3,
            kind: SlotKind::Closed,
        },
    )
    .unwrap();
    r.leave(HOST);
    assert_eq!(r.host(), B);
    r.edit(B, &edit).unwrap();
    assert_ne!(r.setup().mod_options, original);
    let unbound = guest(&r);
    r.edit(B, &bind).unwrap();
    assert!(r.info().option_layout_selected);
    assert_eq!(r.setup().mod_options, original);
    assert_eq!(r.view(B).seat_revision, 3);
    assert_eq!(r.join(C, &unbound), Err(Refusal::Mismatch(Field::MapHash)));
    r.join(C, &preview).unwrap();
    r.set_ready(C, true, "m4", 3).unwrap();
    let mut begin = r
        .start(B, 5, Params::default(), 3)
        .unwrap()
        .begin_for(C)
        .unwrap();
    assert_eq!(begin.check_room(&r.view(C)), Ok(()));
    begin.setup.option_layout_selected = false;
    assert_eq!(begin.check_room(&r.view(C)), Err(Field::Setup));
}

#[test]
fn bound_map_transitions_preserve_seats_on_refusal() {
    let mut r = Room::create("CODE0000".into(), HOST, &request(true)).unwrap();
    r.edit(
        HOST,
        &Edit::UnboundMap {
            revision: 0,
            map: map("big", 6),
        },
    )
    .unwrap();
    r.edit(
        HOST,
        &Edit::Row {
            row: 5,
            kind: SlotKind::Human,
        },
    )
    .unwrap();
    let m = guest(&r);
    r.join(B, &m).unwrap();
    assert_eq!(r.join(C, &m), Ok(5));
    r.set_ready(B, true, "big", 1).unwrap();
    let before = r.clone();
    for edit in [
        Edit::SelectBoundLayout { revision: 1 },
        Edit::UnboundMap {
            revision: 1,
            map: map("small", 2),
        },
    ] {
        assert_eq!(r.edit(HOST, &edit), Err(Refusal::Seated(5)));
        assert_eq!(r, before);
    }
}

#[test]
fn saved_room_pins_option_provenance_and_source_even_without_scripts() {
    let mut m = request(true);
    let ToRelay::Create {
        offer, setup, map, ..
    } = &mut m
    else {
        unreachable!()
    };
    setup.resolve_colours(5);
    let mut saved = Resume {
        file: FileInfo::of(b"saved game"),
        map: map.clone(),
        setup: setup.clone(),
        names: vec!["Host".into(), "Bea".into(), "CPU".into()],
        seed: 5,
        tick: 9,
        speed: 3,
        state: [1; 32],
        shared_scripts: false,
        option_source: Some(OptionSource::Shared),
        local_rules: false,
    };
    let resume = |s: &Resume, layout| {
        Offer::with_resume(vec![package("Example")], layout, Some(Box::new(s.clone())))
    };
    let layout = Some(FileInfo::of(b"map"));
    assert!(resume(&saved, None).is_none());
    *offer = Some(resume(&saved, layout).unwrap());
    let mut r = Room::create("CODE0000".into(), HOST, &m).unwrap();
    assert!(r.info().option_layout_selected);
    let before = r.clone();
    assert!(
        r.edit(
            HOST,
            &change(r.view(HOST).seat_revision, "waves", Bool(true))
        )
        .is_err()
    );
    assert_eq!(r, before);
    let ToRelay::Create { setup, .. } = &mut m else {
        unreachable!()
    };
    setup
        .mod_options
        .set("example", "waves", Bool(true))
        .unwrap();
    assert!(Room::create("CODE0000".into(), HOST, &m).is_err());
    saved.option_source = None;
    assert!(resume(&saved, layout).is_none());
    saved.option_source = Some(OptionSource::LocalRulesOnly);
    saved.setup.option_layout_selected = false;
    assert!(resume(&saved, None).is_none());
    saved.setup.mod_options = ModOptions::default();
    assert!(resume(&saved, None).is_some());
    saved.shared_scripts = true;
    assert!(resume(&saved, None).is_none());
}

#[test]
fn maximum_domains_and_frozen_values_fit_the_lobby_link() {
    let ids: Vec<_> = (0..MAX_CHOICES).map(|i| format!("id{i:030}")).collect();
    let (domains, entries) = (0..MAX_OPTIONS)
        .map(|i| {
            let mod_id = format!("mod{:045}", i / MAX_PER_MOD);
            let key = format!("k{i:031}");
            (
                Constraint {
                    mod_id: mod_id.clone(),
                    key: key.clone(),
                    domain: Domain::Enum(ids.clone()),
                },
                Entry {
                    mod_id,
                    key,
                    value: Enum(ids[0].clone()),
                },
            )
        })
        .unzip();
    let mut m = request(true);
    let ToRelay::Create {
        offer,
        setup,
        constraints,
        map,
        ..
    } = &mut m
    else {
        unreachable!()
    };
    *constraints = Constraints::new(domains).unwrap();
    setup.mod_options = ModOptions::new(entries).unwrap();
    assert!(postcard::to_allocvec(constraints).unwrap().len() < 21 * 1024);
    assert!(postcard::to_allocvec(&setup.mod_options).unwrap().len() < 4 * 1024);
    let layout = FileInfo::of(b"map");
    let mods: Vec<_> = (0..MAX_MODS)
        .map(|i| package(&format!("Package{i:025}")))
        .collect();
    let mut binding = LayoutBinding {
        map: map.clone(),
        options: setup.mod_options.clone(),
    };
    let frozen = Offer::with_layout_binding(mods.clone(), layout, binding.clone()).unwrap();
    let mut broken = frozen.clone();
    broken.layout = None;
    assert!(!broken.valid());
    let mut changed = frozen.clone();
    changed.layout_binding.as_mut().unwrap().map.starts += 1;
    assert!(!changed.valid());
    binding
        .options
        .set(
            &constraints.as_slice()[0].mod_id,
            &constraints.as_slice()[0].key,
            Enum(ids[1].clone()),
        )
        .unwrap();
    let other = Offer::with_layout_binding(mods.clone(), layout, binding.clone()).unwrap();
    assert_ne!(other.id, frozen.id);
    binding.map.label = "host preview".into();
    assert!(Offer::with_layout_binding(mods, layout, binding).is_none());
    *offer = Some(frozen);
    let cap = glasnost_net::hub::Limits::default().max_message;
    let bytes = lobby::wire::encode(&m);
    assert!(bytes.len() < cap);
    assert_eq!(lobby::wire::decode::<ToRelay>(&bytes).unwrap(), m);
    let mut r = Room::create("CODE0000".into(), HOST, &m).unwrap();
    r.join(B, &guest(&r)).unwrap();
    r.set_ready(B, true, "m4", 0).unwrap();
    let view = r.view(B);
    let begin = r
        .start(HOST, 5, Params::default(), 0)
        .unwrap()
        .begin_for(B)
        .unwrap();
    for frame in [
        FromRelay::Info(r.info()),
        FromRelay::Room(view),
        FromRelay::Begin(begin.clone()),
        FromRelay::Rejoined(begin),
    ] {
        let bytes = lobby::wire::encode(&frame);
        assert!(bytes.len() < cap);
        assert_eq!(lobby::wire::decode::<FromRelay>(&bytes).unwrap(), frame);
    }
}

#[test]
fn previous_protocol_is_rejected_by_both_decoders() {
    use glasnost_net::wire::{self, Body, Envelope, WireError};
    let mut lobby = lobby::wire::encode(&request(true));
    let mut game = wire::encode(&Envelope {
        from: 0,
        body: Body::Resume { slot: 1 },
    });
    assert_eq!(
        (lobby[2], game[2]),
        (wire::WIRE_VERSION, wire::WIRE_VERSION)
    );
    lobby[2] = 18;
    game[2] = 18;
    assert_eq!(
        lobby::wire::decode::<ToRelay>(&lobby),
        Err(lobby::wire::Error::Version(18))
    );
    assert_eq!(
        wire::decode(&game),
        Err(WireError::Version {
            from: 0,
            version: 18
        })
    );
}
