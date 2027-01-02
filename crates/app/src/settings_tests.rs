//! The settings format, the key bindings and the stores. The settings are
//! our own client choices (nocite); only the defaults that a spec fixes cite
//! it.

use super::*;
use std::cell::RefCell;
use std::collections::BTreeMap;

fn preference_line(id: &str) -> String {
    let row = serde_json::json!([1, id, null, "ab".repeat(32), [
        ["enabled", {"Bool":true}], ["offset", {"Int":-3}], ["sky", {"Enum":"cloudy"}]
    ]]);
    format!("mod.options={row}\n")
}

fn custom() -> Settings {
    let mut b = Bindings::default();
    b.rebind(Action::Stop, 'q').unwrap();
    b.rebind(Action::Cheer, '7').unwrap();
    let mut campaign_progress = CampaignProgress::default();
    let progress_key = ProgressKey::new("harbor-ops", "1.0.0", [0x42; 32]).unwrap();
    campaign_progress.set_locale(progress_key.clone(), Some("es".into()));
    campaign_progress.record_completion(progress_key, "bay");
    Settings {
        sound: 30,
        voices: 0,
        music: 70,
        scroll_index: 0,
        ui_scale: 150,
        display_scale: 2,
        enhanced_visuals: true,
        sprite_filter: SpriteFilter::Sharp,
        vfx_quality: VfxQuality::Low,
        captions: false,
        colour_blind: true,
        bindings: b,
        relay: "ws://relay.example:9000/".into(),
        rejoin: Some(Rejoin {
            content: Some([0x6a; 32]),
            options_digest: Some([0x15; 32]),
            relay: "ws://relay.example:9000/a b".into(),
            code: "ABCD2345".into(),
            slot: 3,
            ticket: [0xa5; 16],
        }),
        direct: false,
        ice: "stun:stun.example:3478 turn:turn.example:3478".into(),
        tool_tips: false,
        touchpad_scroll: false,
        maps: MapQuery {
            search: "Ridge cove".into(),
            players: 6,
            size: glasnost_ui::mappick::SizeClass::Large,
            theater: "New urban".into(),
            preview: glasnost_ui::mappick::PreviewFilter::With,
            sort: glasnost_ui::mappick::Sort::Players,
        },
        catalog_feeds: vec![
            "https://mods.example/catalog.json".into(),
            "http://localhost:8080/mods/catalog.json".into(),
        ],
        catalog_active: "https://mods.example/catalog.json".into(),
        mod_options: Settings::from_text(&preference_line("weather")).mod_options,
        campaign_progress,
        rejoin_mission: Some(Box::new(MissionInterruption {
            room_code: "ABCD2345".into(),
            instance: [0x11; 16],
            start_info_digest: [0x22; 32],
            slot: 3,
            interruption_gen: 7,
            h: 45,
            checkpoint_count: 1,
            checkpoint_chain: [0x33; 32],
            surrender_mask: 0,
            surrender_digest: [0x44; 32],
            state_hash_at_h: Some([0x55; 32]),
            final_report: None,
            veto: false,
        })),
    }
}

#[test]
fn option_preferences_are_bounded_and_duplicate_owners_are_ambiguous() {
    let line = preference_line("weather");
    let other = preference_line("second");
    assert!(!Settings::default().to_text().contains("mod.options="));
    assert!(custom().to_text().contains(&line));
    let duplicate = Settings::from_text(&format!("{line}{other}{}", line.repeat(2)));
    assert_eq!(
        duplicate.mod_options,
        Settings::from_text(&other).mod_options
    );
    for bad in [
        "mod.options={broken\n".to_string(),
        line.replace("[1,", "[2,"),
        line.replace("null", "\"bad version\""),
        line.replace(&"ab".repeat(32), "abcd"),
        line.replace("weather", "../outside"),
        line.replace("offset", "enabled"),
        format!("{}{}\n", line.trim_end(), " ".repeat(4096)),
    ] {
        let s = Settings::from_text(&format!("{bad}{other}sound=13\n"));
        assert_eq!(s.sound, 13);
        assert_eq!(s.mod_options, Settings::from_text(&other).mod_options);
    }

    let many: String = (0..40)
        .map(|i| preference_line(&format!("mod{i}")))
        .collect();
    let written = Settings::from_text(&many).to_text();
    assert_eq!(written.matches("mod.options=").count(), 32);
    assert!(written.contains(&preference_line("mod31")));
    assert!(!written.contains(&preference_line("mod32")));
    let padding = format!(
        "mod.options={}\n",
        " ".repeat(4096 - "mod.options=\n".len())
    );
    let s = Settings::from_text(&format!("{}{line}sound=23\n", padding.repeat(32)));
    assert_eq!(s.sound, 23);
    assert_eq!(s.mod_options, OptionPreferences::default());
}

#[test]
fn rejoin_preserves_legacy_forms_and_never_drops_a_bad_options_binding() {
    let ticket = "a5".repeat(16);
    let content = "6a".repeat(32);
    let digest = "15".repeat(32);
    for (suffix, id, options) in [
        (String::new(), None, None),
        (format!(":{content}"), Some([0x6a; 32]), None),
        (
            format!(":{content}:options={digest}"),
            Some([0x6a; 32]),
            Some([0x15; 32]),
        ),
    ] {
        let line = format!("rejoin=ABCD2345 3 {ticket}{suffix} ws://relay/a b\n");
        let s = Settings::from_text(&line);
        let r = s.rejoin.as_ref().unwrap();
        assert_eq!((r.content, r.options_digest), (id, options));
        assert!(s.to_text().contains(&line));
    }
    for suffix in [
        format!(":options={digest}"),
        format!("::options={digest}"),
        format!(":{content}:options="),
        format!(":{content}:options={digest}:options={digest}"),
        format!(":{content}:options={}", "é".repeat(32)),
        format!(":{content}:unknown={digest}"),
    ] {
        let line = format!("rejoin=ABCD2345 3 {ticket}{suffix} ws://relay/\n");
        assert!(Settings::from_text(&line).rejoin.is_none());
    }
    let mut invalid = custom();
    invalid.rejoin.as_mut().unwrap().content = None;
    assert!(!invalid.to_text().contains("rejoin="));
}

/// The map picker's search, filters and sort (design: map picker (lead's
/// request 2026-11-13)) come back from the text; a file written before them
/// (no `maps.` lines) reads with none; a wrong value is left at its
/// default; the default writes no line.
#[test]
fn the_map_query_is_kept() {
    let s = custom();
    let text = s.to_text();
    assert!(text.contains("maps.search=Ridge cove\n"), "{text}");
    assert!(text.contains("maps.theater=New urban\n"), "{text}");
    assert_eq!(Settings::from_text(&text).maps, s.maps);
    let old = "version=1\nsound=40\nscale=125\ntool_tips=0\nrelay=ws://a/\n";
    let read = Settings::from_text(old);
    assert!(read.maps.is_default());
    assert_eq!(read.sound, 40);
    assert!(!Settings::default().to_text().contains("maps."));
    let wrong = Settings::from_text(
        "maps.players=lots\nmaps.sort=sideways\nmaps.size=Small\nmaps.unknown=1\n",
    );
    assert_eq!(wrong.maps.players, 0);
    assert_eq!(wrong.maps.sort, glasnost_ui::mappick::Sort::Listed);
    assert_eq!(wrong.maps.size, glasnost_ui::mappick::SizeClass::Small);
}

/// spec: S-0101 Import mapping (a missing saved scroll setting gives 3), S-0213 claim 22
/// (fresh-profile keys), S-0701 F3 and claim 35 (volume options at full)
#[test]
fn defaults_are_the_specified_ones() {
    let s = Settings::default();
    assert_eq!(s.scroll_index, 3);
    assert_eq!((s.sound, s.voices), (100, 100));
    assert_eq!(s.music, 30);
    for (a, c) in ACTIONS.iter().zip(['s', 'x', 'g', 'd', 'c']) {
        assert_eq!(s.bindings.key(*a), c);
    }
    // Our own diagnostics keys (M8 A4), none of claim 22's.
    assert_eq!(s.bindings.key(Action::PathReport), 'p');
    assert_eq!(s.bindings.key(Action::Mark), 'm');
    // Our key for S-0214's type-select role, whose key is the player's.
    assert_eq!(s.bindings.key(Action::TypeSelect), 't');
    // Our key for S-0213 claim 16's route mode, whose key is the player's.
    assert_eq!(s.bindings.key(Action::RouteMode), 'z');
    assert_eq!(Settings::mixer_level(100), 16384);
    assert_eq!(Settings::mixer_level(0), 0);
}

/// Direct links (M9 N7): on, with no STUN or TURN server, unless the
/// settings say otherwise; the default text has neither line.
#[test]
fn direct_links_are_on_with_no_servers_by_default() {
    let s = Settings::default();
    assert!(s.direct);
    assert!(s.ice.is_empty());
    let text = s.to_text();
    assert!(
        !text.contains("direct=") && !text.contains("ice="),
        "{text}"
    );
    let off = Settings::from_text("version=1\ndirect=0\nice= stun:a:1  \n");
    assert!(!off.direct);
    assert_eq!(off.ice, "stun:a:1");
    assert!(Settings::from_text("direct=yes").direct);
}

/// spec: S-0111 claim 20 and Import mapping (the tooltip option is on unless the player's
/// settings turn it off: a settings text without the key gives it on)
#[test]
fn the_tooltip_option_is_on_unless_turned_off() {
    assert!(Settings::default().tool_tips);
    assert!(Settings::from_text("version=1\n").tool_tips);
    assert!(!Settings::from_text("version=1\ntool_tips=0\n").tool_tips);
    assert!(Settings::from_text("version=1\ntool_tips=1\n").tool_tips);
}

/// Touchpad scrolling (design: touch and touchpad scrolling (lead's
/// request 2026-11-10)): on by default and in a file without the key
/// (every file written before it); the default text has no line. The
/// setting's first key, `touch`, still turns it off.
#[test]
fn touchpad_scrolling_is_on_unless_turned_off() {
    let s = Settings::default();
    assert!(s.touchpad_scroll);
    assert!(!s.to_text().contains("touch"), "{}", s.to_text());
    assert!(Settings::from_text("version=1\n").touchpad_scroll);
    let off = Settings::from_text("version=1\ntouchpad=0\n");
    assert!(!off.touchpad_scroll);
    assert!(off.to_text().contains("touchpad=0\n"));
    let old = Settings::from_text("version=1\ntouch=0\n");
    assert!(!old.touchpad_scroll, "the first key's meaning is kept");
    assert!(old.to_text().contains("touchpad=0\n"));
    assert!(Settings::from_text("touchpad=maybe").touchpad_scroll);
}

#[test]
fn text_round_trips() {
    for s in [Settings::default(), custom()] {
        assert_eq!(Settings::from_text(&s.to_text()), s);
    }
    assert!(custom().to_text().starts_with("version=2\n"));
}

#[test]
fn interface_size_follows_the_view_unless_a_size_was_chosen() {
    let old = Settings::from_text("version=1\nscale=100\nsound=40\n");
    assert_eq!(old.ui_scale, AUTO_SCALE);
    assert_eq!(old.sound, 40);
    assert!(old.to_text().contains("scale=auto\n"));
    assert_eq!(Settings::from_text("version=1\nscale=125\n").ui_scale, 125);
    for ui_scale in SCALES {
        let s = Settings {
            ui_scale,
            ..Settings::default()
        };
        assert_eq!(Settings::from_text(&s.to_text()), s);
    }
}

/// An older file lacking fields, a newer one with more, and garbage all load.
#[test]
fn missing_unknown_and_wrong_fields_take_defaults() {
    let s = Settings::from_text("version=1\nsound=40\n");
    assert_eq!(s.sound, 40);
    assert_eq!(s.music, 30);
    assert_eq!(Settings::from_text("music=bad\n").music, 30);
    assert_eq!(Settings::from_text("music=100\n").music, 100);
    assert_eq!(s.bindings, Bindings::default());
    let s = Settings::from_text("version=9\nsound=41\nfuture=1\nrelay=ws://x/\n");
    assert_eq!((s.sound, s.relay.as_str()), (41, "ws://x/"));
    assert_eq!(
        Settings::from_text("\u{0}garbage\n===\nsound=abc"),
        Settings::default()
    );
    assert_eq!(Settings::from_text(""), Settings::default());
    // A game to rejoin (M9 N5) that is not whole is no game to rejoin.
    let hex = "00112233445566778899aabbccddeeff";
    let s = Settings::from_text(&format!("rejoin=ABCD2345 1 {hex} ws://r/\n"));
    let r = s.rejoin.expect("a game to rejoin");
    assert_eq!(
        (r.code.as_str(), r.slot, r.relay.as_str()),
        ("ABCD2345", 1, "ws://r/")
    );
    assert_eq!(r.ticket[15], 0xff);
    assert!(r.content.is_none());
    for bad in [
        format!("rejoin=ABCD2345 1 {hex}"),
        format!("rejoin=ABCD2345 1 {hex}:abcd ws://r/"),
        format!("rejoin=ABCD2345 1 {hex}:{} ws://r/", "é".repeat(32)),
        format!("rejoin=ABCD2345 x {hex} ws://r/"),
        format!("rejoin=ABCD2345 1 {} ws://r/", &hex[..30]),
        "rejoin=ABCD2345 1 zz112233445566778899aabbccddeeff ws://r/".into(),
        format!("rejoin=AB-D 1 {hex} ws://r/"),
    ] {
        assert_eq!(Settings::from_text(&bad).rejoin, None, "{bad}");
    }
    // Out-of-range values clamp; an unoffered scale is ignored.
    let s = Settings::from_text("sound=900\nmusic=-5\nscroll=99\nscale=77\n");
    assert_eq!(
        (s.sound, s.music, s.scroll_index, s.ui_scale),
        (100, 0, 6, AUTO_SCALE)
    );
}

/// The display scale (design: readable text and display scale (lead's
/// request 2026-11-10)): a file written before it, which has no `display`
/// line, loads as Auto with its interface size kept as it was; each
/// choice round-trips and a wrong value is ignored.
#[test]
fn a_file_older_than_the_display_scale_loads_as_auto() {
    let old = "version=1\nsound=40\nvoices=100\nmusic=100\nscroll=3\nscale=200\n\
               captions=1\ncolour_blind=0\ntool_tips=1\nrelay=\n";
    let s = Settings::from_text(old);
    assert_eq!(s.display_scale, crate::game::display::AUTO);
    assert_eq!((s.ui_scale, s.sound), (200, 40));
    assert!(Settings::default().to_text().contains("display=auto\n"));
    for d in crate::game::display::CHOICES {
        let s = Settings {
            display_scale: d,
            ..Settings::default()
        };
        assert_eq!(Settings::from_text(&s.to_text()).display_scale, d);
    }
    for bad in ["display=0", "display=4", "display=2x", "display="] {
        assert_eq!(Settings::from_text(bad).display_scale, 0, "{bad}");
    }
    assert_eq!(Settings::from_text("display= 3 ").display_scale, 3);
}

#[test]
fn bindings_refuse_conflicts_and_bad_keys() {
    let mut b = Bindings::default();
    assert_eq!(
        b.rebind(Action::Stop, 'x'),
        Err(BindError::Taken(Action::Scatter))
    );
    assert_eq!(b.key(Action::Stop), 's', "a refused key changes nothing");
    assert_eq!(b.rebind(Action::Stop, ' '), Err(BindError::NotBindable));
    assert_eq!(
        b.rebind(Action::Stop, 'S'),
        Ok(()),
        "own key again, any case"
    );
    assert_eq!(b.rebind(Action::Stop, 'q'), Ok(()));
    assert_eq!(b.action('q'), Some(Action::Stop));
    assert_eq!(b.action('s'), None);
}

#[test]
fn a_file_with_clashing_keys_falls_back_to_the_default_keys() {
    let s = Settings::from_text("key.stop=x\nkey.scatter=x\nsound=20\n");
    assert_eq!(s.bindings, Bindings::default());
    assert_eq!(s.sound, 20, "the other fields still load");
    let s = Settings::from_text("key.stop=!\n");
    assert_eq!(s.bindings, Bindings::default());
}

/// A file written before the pathing-report keys (M8 A4) that gives P to
/// a command: the command keeps P and the report key moves to a free key;
/// one that leaves P and M alone gets them.
#[test]
fn a_file_older_than_the_report_keys_keeps_its_own() {
    let s =
        Settings::from_text("key.stop=p\nkey.scatter=x\nkey.guard=g\nkey.deploy=d\nkey.cheer=c\n");
    assert_eq!(s.bindings.key(Action::Stop), 'p');
    assert_eq!(s.bindings.key(Action::PathReport), 'a');
    assert_eq!(s.bindings.key(Action::Mark), 'm');
    let s = Settings::from_text("key.stop=q\n");
    assert_eq!(s.bindings.key(Action::PathReport), 'p');
    assert_eq!(s.bindings.key(Action::Mark), 'm');
    assert_eq!(s.bindings.key(Action::TypeSelect), 't');
    // A file older than the type-select key that gives T to a command.
    let s = Settings::from_text("key.stop=t\nkey.report=a\n");
    assert_eq!(s.bindings.key(Action::Stop), 't');
    assert_eq!(s.bindings.key(Action::TypeSelect), 'b');
    assert_eq!(s.bindings.key(Action::PathReport), 'a');
    // A written type-select key comes back.
    let s = Settings::from_text("key.typeselect=y\n");
    assert_eq!(s.bindings.key(Action::TypeSelect), 'y');
    assert_eq!(Settings::from_text(&s.to_text()).bindings, s.bindings);
}

/// A file written before the make-group key (M8 A4 round 5 seams, our
/// design) keeps N for it unless the file gives N to another action; it
/// then takes the first free key. A written make-group key comes back.
#[test]
fn a_file_older_than_the_make_group_key_keeps_its_own() {
    let s = Settings::from_text("key.stop=q\n");
    assert_eq!(s.bindings.key(Action::MakeGroup), 'n');
    let s = Settings::from_text("key.stop=n\n");
    assert_eq!(s.bindings.key(Action::Stop), 'n');
    assert_eq!(s.bindings.key(Action::MakeGroup), 'a');
    let s = Settings::from_text("key.group=j\n");
    assert_eq!(s.bindings.key(Action::MakeGroup), 'j');
    assert!(s.to_text().contains("key.group=j"));
    assert_eq!(Settings::from_text(&s.to_text()).bindings, s.bindings);
}

/// The trace key (#442, our own diagnostics): unbound in a fresh profile,
/// written empty and read back unbound; bound, it is kept and acts; it can
/// be unbound again, which no other action can; an unbound key clashes
/// with nothing and no key press gives it.
#[test]
fn the_trace_key_is_unbound_until_bound() {
    let s = Settings::default();
    assert_eq!(s.bindings.key(Action::Trace), UNBOUND);
    assert_eq!(s.bindings.key_text(Action::Trace), "none");
    assert!(s.to_text().contains("key.trace=\n"), "{}", s.to_text());
    assert_eq!(Settings::from_text(&s.to_text()).bindings, s.bindings);
    assert_eq!(s.bindings.action(UNBOUND), None);
    let mut b = s.bindings;
    assert_eq!(
        b.rebind(Action::Trace, 'p'),
        Err(BindError::Taken(Action::PathReport))
    );
    b.rebind(Action::Trace, 'Q').unwrap();
    assert_eq!(b.action('q'), Some(Action::Trace));
    assert_eq!(b.key_text(Action::Trace), "Q");
    let bound = Settings {
        bindings: b,
        ..Settings::default()
    };
    assert!(bound.to_text().contains("key.trace=q\n"));
    assert_eq!(Settings::from_text(&bound.to_text()).bindings, b);
    b.unbind(Action::Trace).unwrap();
    assert_eq!(b, Bindings::default());
    assert_eq!(b.unbind(Action::Stop), Err(BindError::NotBindable));
    // A file that binds the trace key keeps every other key.
    let s = Settings::from_text("key.stop=q\nkey.trace=w\n");
    assert_eq!(s.bindings.key(Action::Stop), 'q');
    assert_eq!(s.bindings.key(Action::Trace), 'w');
    // One that gives it a key another action has spoils the set as before.
    let s = Settings::from_text("key.trace=s\n");
    assert_eq!(s.bindings, Bindings::default());
}

#[test]
fn steps_stay_in_range() {
    let mut s = Settings::default();
    s.step_scroll(10);
    assert_eq!(s.scroll_index, 0);
    assert_eq!(s.scroll_label(), "7 of 7");
    s.step_scroll(-10);
    assert_eq!(s.scroll_label(), "1 of 7");
    s.step_scale(-1);
    assert_eq!(s.ui_scale, AUTO_SCALE);
    s.step_scale(1);
    assert_eq!(s.ui_scale, 100);
    s.step_scale(1);
    assert_eq!(s.ui_scale, 125);
    for _ in 0..9 {
        s.step_scale(1);
    }
    assert_eq!(s.ui_scale, 400);
    // The display scale steps Auto, 1x, 2x, 3x and stops at either end.
    s.step_display(-1);
    assert_eq!(s.display_scale, 0);
    for want in [1, 2, 3, 3] {
        s.step_display(1);
        assert_eq!(s.display_scale, want);
    }
    assert_eq!(s.display_label(), "3");
    assert_eq!(step_volume(95, 1), 100);
    assert_eq!(step_volume(5, -1), 0);
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("glasnost-settings-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// The native file: written, read back, replaced, with its folder created.
#[test]
fn the_native_file_round_trips() {
    let dir = scratch("file");
    let store = FileStore(dir.join("glasnost").join("settings.txt"));
    assert_eq!(store.read(), None, "no file: defaults");
    store.write(&custom().to_text()).unwrap();
    assert_eq!(Settings::from_text(&store.read().unwrap()), custom());
    store.write(&Settings::default().to_text()).unwrap();
    assert_eq!(
        Settings::from_text(&store.read().unwrap()),
        Settings::default()
    );
    assert!(!dir.join("glasnost").join("settings.tmp").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unwritable_place_reports_instead_of_panicking() {
    let dir = scratch("blocked");
    std::fs::create_dir_all(&dir).unwrap();
    // A file where the folder should be.
    std::fs::write(dir.join("glasnost"), "x").unwrap();
    let store = FileStore(dir.join("glasnost").join("settings.txt"));
    assert!(store.write(&custom().to_text()).is_err());
    assert_eq!(store.read(), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_config_folder_follows_the_platform() {
    let env = |pairs: &'static [(&str, &str)]| {
        move |k: &str| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_owned())
        }
    };
    let tail = |p: Option<PathBuf>| p.map(|p| p.to_string_lossy().replace('\\', "/"));
    assert_eq!(
        tail(config_path(
            Host::Unix,
            env(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/h")])
        )),
        Some("/c/glasnost/settings.txt".into())
    );
    assert_eq!(
        tail(config_path(Host::Unix, env(&[("HOME", "/h")]))),
        Some("/h/.config/glasnost/settings.txt".into())
    );
    // A relative XDG folder is not used (the spec of the variable says so).
    assert_eq!(
        tail(config_path(
            Host::Unix,
            env(&[("XDG_CONFIG_HOME", "rel"), ("HOME", "/h")])
        )),
        Some("/h/.config/glasnost/settings.txt".into())
    );
    assert_eq!(
        tail(config_path(Host::Mac, env(&[("HOME", "/machome")]))),
        Some("/machome/Library/Application Support/glasnost/settings.txt".into())
    );
    assert_eq!(config_path(Host::Unix, env(&[])), None);
    #[cfg(windows)]
    assert_eq!(
        tail(config_path(
            Host::Windows,
            env(&[("APPDATA", "C:\\wuser\\AppData\\Roaming")])
        )),
        Some("C:/wuser/AppData/Roaming/glasnost/settings.txt".into())
    );
}

/// A browser-like storage that may refuse.
struct Mem {
    items: RefCell<BTreeMap<String, String>>,
    blocked: bool,
}

impl KeyValue for Mem {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        if self.blocked {
            return Err("SecurityError".into());
        }
        Ok(self.items.borrow().get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.blocked {
            return Err("QuotaExceededError".into());
        }
        self.items.borrow_mut().insert(key.into(), value.into());
        Ok(())
    }
}

/// The web layer's logic: round trip under its key, and a blocked storage
/// reads as empty (defaults) and reports on writing.
#[test]
fn the_web_storage_layer_round_trips_and_survives_a_block() {
    let open = KvStore(Mem {
        items: RefCell::default(),
        blocked: false,
    });
    assert_eq!(open.read(), None);
    open.write(&custom().to_text()).unwrap();
    assert_eq!(Settings::from_text(&open.read().unwrap()), custom());
    assert!(open.0.items.borrow().contains_key(WEB_KEY));

    let blocked = KvStore(Mem {
        items: RefCell::default(),
        blocked: true,
    });
    assert_eq!(blocked.read(), None);
    assert!(blocked.write(&custom().to_text()).is_err());
    assert_eq!(
        Settings::from_text(&blocked.read().unwrap_or_default()),
        Settings::default()
    );
}

#[test]
fn enhanced_visuals_and_sprite_filter_default_step_and_round_trip() {
    let def = Settings::default();
    assert!(!def.enhanced_visuals);
    assert_eq!(def.sprite_filter, SpriteFilter::Crisp);
    let def_text = def.to_text();
    assert!(!def_text.contains("enhanced_visuals="), "{def_text}");
    assert!(!def_text.contains("sprite_filter="), "{def_text}");

    let mut s = Settings::default();
    s.step_sprite_filter(1);
    assert_eq!(s.sprite_filter, SpriteFilter::Sharp);
    s.step_sprite_filter(1);
    assert_eq!(s.sprite_filter, SpriteFilter::Xbrz);
    s.step_sprite_filter(1);
    assert_eq!(s.sprite_filter, SpriteFilter::Xbrz);
    s.step_sprite_filter(-1);
    assert_eq!(s.sprite_filter, SpriteFilter::Sharp);
    s.enhanced_visuals = true;

    let text = s.to_text();
    assert!(text.contains("enhanced_visuals=1\n"), "{text}");
    assert!(text.contains("sprite_filter=sharp\n"), "{text}");
    assert_eq!(Settings::from_text(&text), s);

    // Unknown or invalid values keep defaults.
    let bad = Settings::from_text("enhanced_visuals=maybe\nsprite_filter=blurry\n");
    assert!(!bad.enhanced_visuals);
    assert_eq!(bad.sprite_filter, SpriteFilter::Crisp);
}

#[test]
fn vfx_quality_defaults_steps_and_round_trips() {
    let def = Settings::default();
    assert_eq!(def.vfx_quality, VfxQuality::High);
    assert!(!def.to_text().contains("vfx_quality="));

    let mut s = Settings::default();
    s.step_vfx_quality(-1);
    assert_eq!(s.vfx_quality, VfxQuality::Medium);
    s.step_vfx_quality(-1);
    assert_eq!(s.vfx_quality, VfxQuality::Low);
    s.step_vfx_quality(-1);
    assert_eq!(s.vfx_quality, VfxQuality::Low);
    s.step_vfx_quality(1);
    assert_eq!(s.vfx_quality, VfxQuality::Medium);

    let text = s.to_text();
    assert!(text.contains("vfx_quality=medium\n"), "{text}");
    assert_eq!(Settings::from_text(&text), s);

    assert_eq!(
        Settings::from_text("vfx_quality=low\n").vfx_quality,
        VfxQuality::Low
    );
    assert_eq!(
        Settings::from_text("vfx_quality=high\n").vfx_quality,
        VfxQuality::High
    );
    assert_eq!(
        Settings::from_text("vfx_quality=ultra\n").vfx_quality,
        VfxQuality::default()
    );
}

#[test]
fn catalog_feeds_and_active_round_trip_dedup_cap_and_reject_invalid() {
    let def = Settings::default();
    assert!(def.catalog_feeds.is_empty());
    assert!(def.catalog_active.is_empty());
    let def_text = def.to_text();
    assert!(!def_text.contains("catalog."), "{def_text}");

    // Round-trip valid feeds and active selection.
    let s = custom();
    let text = s.to_text();
    assert!(
        text.contains("catalog.feed=https://mods.example/catalog.json\n"),
        "{text}"
    );
    assert!(
        text.contains("catalog.feed=http://localhost:8080/mods/catalog.json\n"),
        "{text}"
    );
    assert!(
        text.contains("catalog.active=https://mods.example/catalog.json\n"),
        "{text}"
    );
    let parsed = Settings::from_text(&text);
    assert_eq!(parsed.catalog_feeds, s.catalog_feeds);
    assert_eq!(parsed.catalog_active, s.catalog_active);

    // Deduplicates normalized URLs, ignores invalid/non-HTTPS feeds, and caps at MAX_CUSTOM_FEEDS.
    let mut lines = String::new();
    lines += "catalog.feed=http://insecure.example/feed.json\n";
    lines += "catalog.feed=javascript:alert(1)\n";
    lines += "catalog.feed=https://mods.example/a.json#frag\n";
    lines += "catalog.feed=HTTPS://MODS.EXAMPLE:443/feed0.json\n";
    lines += "catalog.feed=https://mods.example/feed0.json\n";
    for i in 1..25 {
        lines += &format!("catalog.feed=https://mods.example/feed{i}.json\n");
    }
    lines += "catalog.active=http://insecure.example/feed.json\n";
    let read = Settings::from_text(&lines);
    assert_eq!(
        read.catalog_feeds.len(),
        crate::game::mod_catalog::MAX_CUSTOM_FEEDS
    );
    assert_eq!(read.catalog_feeds[0], "https://mods.example/feed0.json");
    assert_eq!(read.catalog_feeds[1], "https://mods.example/feed1.json");
    assert!(read.catalog_active.is_empty());
}
