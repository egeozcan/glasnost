//! Tests of the `sim` section on invented data (every name and number here
//! is made up).

use std::collections::BTreeMap;

use glasnost_ini::binfloat::Format;
use glasnost_ini::value::{self, Decimal as IniDecimal, DecimalField};
use glasnost_num::Rounding;
use glasnost_num::decimal::{self as num_decimal, Field};
use glasnost_rules::sim::{LandType, LocomotionClass, MovementZone, SimData};

use super::*;
use crate::inputs::{InputFile, Inputs};
use crate::layers::Warning;
use crate::{ImportOptions, convert};

fn file(name: &str, text: &str) -> InputFile {
    InputFile {
        name: name.into(),
        origin: "test".into(),
        bytes: text.as_bytes().to_vec(),
    }
}

/// Converts base rules, map and art and resolves the tree; returns the
/// typed `sim` data and the import's warnings.
fn sim_with(base: &str, map: &str, art: &str, options: &ImportOptions) -> (SimData, Vec<Warning>) {
    let inputs = Inputs {
        base: Some(file("rules.ini", base)),
        map: Some(file("test.map", map)),
        art: Some(file("art.ini", art)),
        ..Inputs::default()
    };
    let import = convert(&inputs, options);
    let r = glasnost_rules::resolve_ruleset(Some((import.tree, import.provenance)), &[])
        .unwrap_or_else(|e| panic!("{e}"));
    (r.ruleset.sim, import.warnings)
}

fn sim(base: &str, map: &str, art: &str) -> (SimData, Vec<Warning>) {
    sim_with(base, map, art, &ImportOptions::default())
}

fn dec(d: &Option<glasnost_rules::sim::Decimal>) -> Option<&str> {
    d.as_ref().map(|d| d.0.as_str())
}

fn warned(w: &[Warning], text: &str) -> bool {
    w.iter().any(|w| w.message.contains(text))
}

/// The bits S-0003 gives a stored decimal, as a double.
fn ini_bits(stored: &str, field: DecimalField) -> Option<u64> {
    match value::decimal(stored.as_bytes(), field) {
        IniDecimal::Value { value, .. } => Some(value.convert_rz(Format::Double).bits),
        IniDecimal::NoNumber => None,
    }
}

/// spec: S-0003 claims 6 and 7 (our decimal text reads as the stored text does)
#[test]
fn decimal_text_reproduces_the_stored_value() {
    let cases = [
        "0.1",
        ".5",
        "5.",
        "-0",
        "1e2",
        "1e",
        "16777217",
        "3.4028235e38",
        "1e39",
        "1e-45",
        "1e-50",
        "50%",
        "50 %",
        "100%%",
        "0.5%",
        "-100%",
        "1,5%",
        "  +2.25x",
        "-7.125e-3",
        "0.0000001",
        "123456789012345678901234567890",
        "1.5E+3",
        "10%",
    ];
    for stored in cases {
        let ours = decimal_text(stored.as_bytes()).unwrap_or_else(|| panic!("{stored}"));
        for (ini_field, num_field) in [
            (DecimalField::Double, Field::Decimal),
            (DecimalField::Single, Field::Single),
        ] {
            let want = ini_bits(stored, ini_field).unwrap();
            let got = num_decimal::parse(&ours, num_field, Rounding::TowardZero)
                .unwrap_or_else(|e| panic!("{stored} -> {ours}: {e}"));
            assert_eq!(got.0, want, "{stored:?} -> {ours:?} ({num_field:?})");
        }
    }
    for none in ["abc", "%5", ".", "-"] {
        assert_eq!(decimal_text(none.as_bytes()), None, "{none}");
    }
}

/// spec: S-0003 claims 6, 7 and 18, S-0006 claim 3. Check both numeric
/// comparisons against the former exact-text tests, including the two
/// formats that can result from a percentage field.
#[test]
fn decimal_sentinels_and_percentage_warnings_match_exact_text() {
    for rule in [true, false] {
        let mut options = ImportOptions::default();
        options.ini.decimal_conversion_rounding = rule;
        for stored in [
            "0",
            "-0",
            "1",
            "-1",
            "-1.0",
            "0.99999994",
            "-0.99999994",
            "-0.9999999701976776123046875",
            "1.000000059604644775390625",
            "1.00000012",
            "-1.00000012",
            "100%",
            "-100%",
            "-100.00001%",
            "150%",
            "-1e39",
            "1e39",
            "1e-45",
            "invalid",
        ] {
            let exact =
                match value::decimal_converted(stored.as_bytes(), DecimalField::Double, true, rule)
                {
                    IniDecimal::Value { value, .. } => value.to_exact_decimal(),
                    IniDecimal::NoNumber => String::new(),
                };
            assert_eq!(
                crate::layers::global_value_not_given_with(
                    b"General",
                    b"CloseEnough",
                    stored.as_bytes(),
                    rule
                ),
                exact == "-1",
                "{stored} rule={rule}"
            );

            let inputs = Inputs {
                base: Some(file(
                    "rules.ini",
                    &format!("[AudioVisual]\nConditionYellow={stored}\n"),
                )),
                ..Inputs::default()
            };
            let warnings = convert(&inputs, &options).warnings;
            let m = exact.trim_start_matches('-');
            let (int, frac) = m.split_once('.').unwrap_or((m, ""));
            let int = int.trim_start_matches('0');
            let above = !int.is_empty() && (int != "1" || frac.bytes().any(|b| b != b'0'));
            assert_eq!(
                warned(
                    &warnings,
                    &format!("ConditionYellow \"{stored}\" has no `%`")
                ),
                !stored.contains('%') && above,
                "{stored} rule={rule}"
            );
        }
    }
}

/// spec: S-0209 Import mapping, S-0210 F2, S-0215 Import mapping (−1 keeps the held value); S-0003 claim 18; S-0211 Edge cases
#[test]
fn game_wide_fields_and_not_given_values() {
    let base = "[General]\nCloseEnough=2.25\nGuardModeStray=1.5\nCliffBackImpassability=258\n\
                NormalTargetingDelay=$1F\nEngineerCaptureLevel=40%\n\
                [CombatDamage]\nCrush=1.75\nPlayerScatter=yes\nPlayerReturnFire=maybe\n\
                [AI]\nBlockagePathDelay=12\nPathDelay=0.5\n[IQ]\nScatter=2\nMaxIQLevels=4\n\
                [AudioVisual]\nConditionYellow=50\nConditionRed=25%\nIdleActionFrequency=0.25\n\
                [MultiplayerDialogSettings]\nGameSpeed=3\n";
    let map = "[General]\nCloseEnough=-1.0\nGuardModeStray=-100%\n[CombatDamage]\nCrush=-1\n";
    let (s, w) = sim(base, map, "");
    let g = &s.general;
    assert_eq!(dec(&g.close_enough), Some("225e-2"));
    assert_eq!(dec(&g.guard_mode_stray), Some("15e-1"));
    assert_eq!(dec(&g.crush_range), Some("175e-2"));
    assert_eq!(g.cliff_back_impassability, Some(258));
    assert_eq!(g.normal_targeting_delay, Some(31));
    assert_eq!(dec(&g.engineer_capture_level), Some("40%"));
    assert_eq!(g.player_scatter, Some(true));
    // spec: S-0003 claim 2 (an unrecognised boolean keeps the value in force: here the default)
    assert_eq!(g.player_return_fire, None);
    assert_eq!(g.blockage_path_delay, Some(12));
    assert_eq!(dec(&g.path_delay), Some("5e-1"));
    assert_eq!((g.iq_scatter, g.iq_max), (Some(2), Some(4)));
    assert_eq!(dec(&g.condition_yellow), Some("50"));
    assert_eq!(dec(&g.condition_red), Some("25%"));
    assert_eq!(dec(&g.idle_action_frequency), Some("25e-2"));
    assert_eq!(g.lobby_game_speed, Some(3));
    assert_eq!(g.guard_area_targeting_delay, None);
    assert!(warned(&w, "CliffBackImpassability 258"));
    assert!(warned(&w, "ConditionYellow \"50\" has no `%`"));
    assert!(!warned(&w, "ConditionRed"));
    // Another number replaces the held value.
    let (s, _) = sim(base, "[General]\nCloseEnough=-1.5\n", "");
    assert_eq!(dec(&s.general.close_enough), Some("-15e-1"));
    // spec: S-0003 claim 8 (no number: the value in force is kept, with a warning)
    let (s, w) = sim(base, "[AI]\nPathDelay=soon\n", "");
    assert_eq!(dec(&s.general.path_delay), Some("5e-1"));
    assert!(warned(&w, "PathDelay \"soon\" has no number"));
}

/// spec: S-0202 Import mapping (OreTwinkle an animation-type name, OreTwinkleChance a signed integer; omitted or empty layered values keep the value in force)
#[test]
fn resource_glint_fields() {
    let base =
        "[Animations]\n1=Glint\n[General]\nOreTwinkle=Glint\n[AudioVisual]\nOreTwinkleChance=-3\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.general.ore_twinkle.as_deref(), Some("Glint"));
    assert_eq!(s.general.ore_twinkle_chance, Some(-3));
    // An empty value keeps the value in force; `none` names no animation.
    let (s, _) = sim(base, "[AudioVisual]\nOreTwinkleChance=\n", "");
    assert_eq!(s.general.ore_twinkle_chance, Some(-3));
    let (s, _) = sim(base, "[General]\nOreTwinkle=none\n", "");
    assert_eq!(s.general.ore_twinkle, None);
    let (s, _) = sim("", "", "");
    assert_eq!(
        (s.general.ore_twinkle, s.general.ore_twinkle_chance),
        (None, None)
    );
}

/// spec: S-0207 Import mapping ([General] Wake, the game-wide wake animation of claim 23; absent: none)
#[test]
fn general_wake() {
    let (s, _) = sim("[Animations]\n1=Ripple\n[General]\nWake=Ripple\n", "", "");
    assert_eq!(s.general.wake.as_deref(), Some("Ripple"));
    let (s, _) = sim("[General]\nShipyard=Bgen\n", "", "");
    assert_eq!(s.general.wake, None);
}

/// spec: S-0207 Import mapping (the teleporting locomotor's [General] keys, WarpOut, the [AudioVisual] and per-type chrono sounds) and F9 Edge cases (k = 0 with the trigger on: a warning)
#[test]
fn teleport_fields() {
    let base = "[Animations]\n1=Flash\n[VehicleTypes]\n1=Cart\n\
                [General]\nChronoDistanceFactor=-7\nChronoTrigger=no\nChronoMinimumDelay=-2\n\
                ChronoRangeMinimum=9\nWarpOut=Flash\n\
                [AudioVisual]\nChronoOutSound=Away\nChronoInSound=Back\n\
                [Cart]\nChronoOutSound=Off\nChronoInSound=On\n";
    let (s, w) = sim(base, "", "");
    let g = &s.general;
    assert_eq!(g.chrono_distance_factor, Some(-7));
    assert_eq!(g.chrono_trigger, Some(false));
    assert_eq!(g.chrono_minimum_delay, Some(-2));
    assert_eq!(g.chrono_range_minimum, Some(9));
    assert_eq!(g.warp_out.as_deref(), Some("Flash"));
    assert_eq!(g.chrono_out_sound.as_deref(), Some("Away"));
    assert_eq!(g.chrono_in_sound.as_deref(), Some("Back"));
    let cart = &s.vehicles["Cart"];
    assert_eq!(cart.chrono_out_sound.as_deref(), Some("Off"));
    assert_eq!(cart.chrono_in_sound.as_deref(), Some("On"));
    assert!(!warned(&w, "ChronoDistanceFactor"));
    // k = 0 with the trigger on (also when the trigger is not given): a warning.
    let (_, w) = sim("[General]\nChronoDistanceFactor=0\n", "", "");
    assert!(warned(&w, "ChronoDistanceFactor is 0"));
    let (_, w) = sim(
        "[General]\nChronoDistanceFactor=0\nChronoTrigger=no\n",
        "",
        "",
    );
    assert!(!warned(&w, "ChronoDistanceFactor"));
}

/// spec: S-0207 claim 1, S-0208 Import mapping (Speed −1 keeps; warnings), S-0215 Import mapping (GuardRange −1)
#[test]
fn speed_and_guard_range() {
    let base = "[VehicleTypes]\n1=Cart\n[InfantryTypes]\n1=Walker\n[AircraftTypes]\n1=Kite\n\
                [Cart]\nSpeed=7\nGuardRange=3.5\n[Walker]\nSpeed=140\n[Kite]\nSpeed=9\n";
    let map = "[Cart]\nSpeed=$FFFFFFFF\nGuardRange=-1\n[Walker]\nSpeed=-1\n[Kite]\nSpeed=-1\n";
    let (s, w) = sim(base, map, "");
    assert_eq!(s.vehicles["Cart"].speed, Some(7));
    assert_eq!(dec(&s.vehicles["Cart"].guard_range), Some("35e-1"));
    assert_eq!(s.infantry["Walker"].speed, Some(140));
    // No spec gives aircraft a "not given" speed: −1 is a value.
    assert_eq!(s.aircraft["Kite"].speed, Some(-1));
    assert!(warned(&w, "Walker Speed 140"));
    assert!(!warned(&w, "Speed -1"));
    let (_, w) = sim(base, "[Cart]\nSpeed=-2\n", "");
    assert!(warned(&w, "Cart Speed -2"));
}

/// spec: S-0211 claim 2 (whole rows per layer, start-up row warning, negative multipliers)
#[test]
fn land_type_rows() {
    let base = "[Clear]\nFoot=50%\nTrack=0.75\nBuildable=yes\n[Road]\nWheel=1.5\n\
                [Water]\nFloat=1\n[Rock]\nFoot=0\n[Wall]\nX=1\n[Tiberium]\nX=1\n[Beach]\nX=1\n\
                [Rough]\nX=1\n[Ice]\nX=1\n[Railroad]\nX=1\n[Tunnel]\nX=1\n";
    let map = "[Road]\nHover=-0.5\n[Weeds]\nBuildable=yes\n";
    let (s, w) = sim(base, map, "");
    let clear = &s.land_types[&LandType::Clear];
    assert_eq!(dec(&clear.foot), Some("50%"));
    assert_eq!(dec(&clear.track), Some("75e-2"));
    assert_eq!(clear.buildable, Some(true));
    assert_eq!(clear.wheel, None);
    // The map's [Road] resets the base's Wheel (claim 2: the layer sets the whole row).
    let road = &s.land_types[&LandType::Road];
    assert_eq!(dec(&road.hover), Some("-5e-1"));
    assert_eq!(road.wheel, None);
    assert!(warned(&w, "[Road] Hover is negative"));
    // A section with only unread keys still sets the row.
    assert_eq!(s.land_types[&LandType::Wall], Default::default());
    // Weeds: given by the map only, and the base lacks it.
    assert_eq!(s.land_types[&LandType::Weeds].buildable, Some(true));
    assert!(warned(&w, "lack the land-type section [Weeds]"));
    assert!(!warned(&w, "lack the land-type section [Clear]"));
    // A land type no layer gives has no row (the start-up row).
    let (s, _) = sim("[Clear]\nFoot=1\n", "", "");
    assert!(!s.land_types.contains_key(&LandType::Water));
}

/// spec: S-0006 claim 5 (land-type rows reset on override; `quirks.override_resets_keys` off keeps the held value), S-0211 claim 2
#[test]
fn land_type_resets_follow_the_switch() {
    let base = "[Road]\nWheel=0.5\nBuildable=yes\n";
    let map = "[Road]\nHover=0.25\n";
    let (s, _) = sim(base, map, "");
    let road = &s.land_types[&LandType::Road];
    assert_eq!(road.wheel, None);
    assert_eq!(road.buildable, None);
    assert_eq!(dec(&road.hover), Some("25e-2"));
    let mut o = ImportOptions::default();
    o.quirks.override_resets_keys = false;
    let (s, _) = sim_with(base, map, "", &o);
    let road = &s.land_types[&LandType::Road];
    assert_eq!(dec(&road.wheel), Some("5e-1"));
    assert_eq!(road.buildable, Some(true));
    assert_eq!(dec(&road.hover), Some("25e-2"));
}

/// spec: S-0215 Import mapping (behaviour sections and keys), claim 21 (`quirks.anti_air_rate_layer_reset`)
#[test]
fn behaviours_and_anti_air_rate() {
    let base = "[Area Guard]\nRate=0.5\nAARate=0.25\nParalyzed=yes\n\
                [QMove]\nNoThreat=true\nScatter=no\n[Spyplane Approach]\nZombie=1\n\
                [Guard]\nRate=0.5\nAARate=0.125\n[Sticky]\nAARate=0.75\n";
    let map = "[Area Guard]\nRetaliate=no\n[Guard]\nRate=2\nAARate=0\n[Sticky]\nRecruitable=no\n";
    let (s, _) = sim(base, map, "");
    let b = &s.behaviours;
    let area = &b["area_guard"];
    assert_eq!(area.paralysed, Some(true));
    assert_eq!(area.retaliate, Some(false));
    assert_eq!(dec(&area.rate), Some("5e-1"));
    // The map's section gives no anti-air rate: it becomes the rate after that layer.
    assert_eq!(dec(&area.aa_rate), Some("5e-1"));
    assert_eq!(b["queued_move"].no_threat, Some(true));
    assert_eq!(b["queued_move"].scatter, Some(false));
    assert_eq!(b["spy_plane_approach"].zombie, Some(true));
    // An explicit 0 becomes the rate.
    assert_eq!(dec(&b["guard"].aa_rate), Some("2"));
    // No rate given: absent, which the simulation reads as the rate.
    assert_eq!(b["sticky"].aa_rate, None);
    assert!(!b.contains_key("move"));
    // Switch off: an absent anti-air rate keeps the held value.
    let options = ImportOptions {
        quirks: LayerQuirks {
            anti_air_rate_layer_reset: false,
            ..LayerQuirks::default()
        },
        ..ImportOptions::default()
    };
    let (s, _) = sim_with(base, map, "", &options);
    assert_eq!(dec(&s.behaviours["area_guard"].aa_rate), Some("25e-2"));
    assert_eq!(dec(&s.behaviours["sticky"].aa_rate), Some("75e-2"));
    assert_eq!(s.behaviours["guard"].aa_rate, None);
}

/// spec: S-0207 Import mapping, S-0208 Import mapping (country fields)
#[test]
fn countries() {
    let base = "[Countries]\n1=Ruritania\n[Ruritania]\nSpeedUnitsMult=1.25\nSpeedInfantryMult=90%\nMultiplayPassive=yes\n";
    let (s, _) = sim(base, "", "");
    let c = &s.countries["Ruritania"];
    assert_eq!(dec(&c.speed_units_mult), Some("125e-2"));
    assert_eq!(dec(&c.speed_infantry_mult), Some("90%"));
    assert_eq!(c.multiplay_passive, Some(true));
}

/// spec: S-0211 claim 3 (the locomotion class table and its departure)
#[test]
fn locomotion_classes() {
    let base = "[VehicleTypes]\n1=Roller\n2=Rover\n3=Skiff\n4=Odd\n[InfantryTypes]\n1=Walker\n\
                [AircraftTypes]\n1=Kite\n\
                [Roller]\nCrusher=yes\n[Rover]\nX=1\n[Skiff]\nSpeedType=floatbeach\n\
                [Odd]\nSpeedType=Wheel\n[Walker]\nX=1\n";
    // The map sets Rover's crusher flag: its class stays wheel. Odd's new value names no class.
    let map = "[Rover]\nCrusher=yes\n[Odd]\nSpeedType=Tracked\n";
    let (s, w) = sim(base, map, "");
    assert_eq!(
        s.vehicles["Roller"].locomotion_class,
        Some(LocomotionClass::Track)
    );
    assert_eq!(
        s.vehicles["Rover"].locomotion_class,
        Some(LocomotionClass::Wheel)
    );
    assert_eq!(
        s.vehicles["Skiff"].locomotion_class,
        Some(LocomotionClass::FloatBeach)
    );
    assert_eq!(
        s.vehicles["Odd"].locomotion_class,
        Some(LocomotionClass::Wheel)
    );
    assert!(warned(
        &w,
        "SpeedType \"Tracked\" names no locomotion class"
    ));
    assert_eq!(
        s.infantry["Walker"].locomotion_class,
        Some(LocomotionClass::Foot)
    );
    assert_eq!(
        s.aircraft["Kite"].locomotion_class,
        Some(LocomotionClass::Winged)
    );
    // A vehicle type whose first reading names no class gets the default.
    let (s, _) = sim("[VehicleTypes]\n1=Odd\n[Odd]\nSpeedType=Hoover\n", "", "");
    assert_eq!(
        s.vehicles["Odd"].locomotion_class,
        Some(LocomotionClass::Wheel)
    );
}

/// spec: S-0207 claim 14 and table T3 (class identifiers: case, blanks, ignored values, unknown identifiers, layering)
#[test]
fn locomotor_field() {
    let drive = "{4A582741-9839-11D1-B709-00A024DDAFD1}";
    let walk = "{4A582744-9839-11D1-B709-00A024DDAFD1}";
    let ship = "{2BEA74E1-7CCA-11D3-BE14-00104B62A16C}";
    let unknown = "{00000000-0000-0000-0000-000000000001}";
    let base = format!(
        "[VehicleTypes]\n1=A\n2=B\n3=C\n4=S\n5=U\n6=Boat\n[InfantryTypes]\n1=I\n2=J\n\
         [AircraftTypes]\n1=P\n\
         [A]\nX=1\n[B]\nLocomotor={}\n[C]\nLocomotor=drive\n[S]\nLocomotor={drive}\n\
         [U]\nLocomotor={drive}\n[Boat]\nLocomotor={ship}\n[I]\nX=1\n[J]\nLocomotor={walk}\n[P]\nX=1\n",
        drive.to_ascii_lowercase()
    );
    // A later layer: an ignored value keeps S's locomotor, an unknown one keeps U's.
    let map =
        format!("[S]\nLocomotor=drive\n[U]\nLocomotor={unknown}\n[Boat]\nLocomotor=  {drive}  \n");
    let (s, w) = sim(&base, &map, "");
    use glasnost_rules::sim::Locomotor as L;
    assert_eq!(
        s.vehicles["A"].locomotor, None,
        "absent: no field, the teleporting default"
    );
    assert_eq!(
        s.vehicles["B"].locomotor,
        Some(L::Drive),
        "lower-case digits"
    );
    assert_eq!(s.vehicles["C"].locomotor, None, "a name is ignored");
    assert_eq!(
        s.vehicles["S"].locomotor,
        Some(L::Drive),
        "ignored value keeps the layer's locomotor"
    );
    assert_eq!(
        s.vehicles["U"].locomotor,
        Some(L::Drive),
        "unknown identifier: kept (departure)"
    );
    assert_eq!(
        s.vehicles["Boat"].locomotor,
        Some(L::Drive),
        "blanks around the value"
    );
    assert_eq!(s.infantry["I"].locomotor, None);
    assert_eq!(s.infantry["J"].locomotor, Some(L::Walk));
    assert_eq!(s.aircraft["P"].locomotor, None);
    assert!(warned(
        &w,
        "C Locomotor \"drive\" is not a class identifier"
    ));
    assert!(warned(
        &w,
        "S Locomotor \"drive\" is not a class identifier"
    ));
    assert!(warned(&w, "U Locomotor"));
    assert!(warned(&w, "names no known locomotor"));
    for bad in [
        "{4A582741983911D1B70900A024DDAFD1}",
        "4A582741-9839-11D1-B709-00A024DDAFD1",
        "{4A582741-9839-11D1-B709-00A024DDAFD}",
        "{4A58274G-9839-11D1-B709-00A024DDAFD1}",
        "",
    ] {
        assert_eq!(class_identifier(bad.as_bytes()), None, "{bad}");
    }
    assert_eq!(
        class_identifier(format!("{drive}x").as_bytes()),
        None,
        "characters after the brace"
    );
}

/// spec: S-0210 claim 13 and Import mapping (DamageLevels from the art data's image section, Strength from the rules section), claim 14 (the wall-owner key)
#[test]
fn wall_data_and_wall_owner_flag() {
    let base = "[OverlayTypes]\n0=Fence\n1=Pale\n2=Bare\n[Countries]\n0=Land\n1=Isle\n\
                [Fence]\nWall=yes\nStrength=700\nImage=FENCEART\n\
                [Pale]\nWall=yes\nDamageLevels=3\n[Bare]\nWall=yes\n\
                [Land]\nWallOwner=no\n[Isle]\nX=1\n";
    let art = "[FENCEART]\nDamageLevels=4\n[Fence]\nDamageLevels=9\n[Pale]\nX=1\n";
    let (s, _) = sim(base, "", art);
    assert_eq!(
        s.overlays["Fence"].damage_levels,
        Some(4),
        "the image section's key"
    );
    assert_eq!(s.overlays["Fence"].strength, Some(700));
    assert_eq!(
        s.overlays["Pale"].damage_levels, None,
        "the rules section's key is not read"
    );
    assert_eq!(s.overlays["Bare"].damage_levels, None);
    assert_eq!(s.overlays["Bare"].strength, None);
    assert_eq!(s.countries["Land"].wall_owner, Some(false));
    assert!(
        s.countries
            .get("Isle")
            .is_none_or(|c| c.wall_owner.is_none())
    );
}

/// spec: S-0203 Import mapping (SpawnsTiberium, a terrain type's spawns-resources flag)
#[test]
fn terrain_spawns_resources_flag() {
    let base = "[TerrainTypes]\n0=Tree\n1=Grower\n[Tree]\nSpawnsTiberium=no\n[Grower]\nSpawnsTiberium=yes\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.terrain_objects["Tree"].spawns_tiberium, Some(false));
    assert_eq!(s.terrain_objects["Grower"].spawns_tiberium, Some(true));
}

/// spec: S-0401 claim 15 (N, the image-frame count of an ore mine's sprite: the
/// count of the sprite found for the type; no sprite found gives no count)
#[test]
fn terrain_image_frames_from_the_sprite() {
    let base = "[TerrainTypes]\n0=Grower\n1=Bare\n[Grower]\nSpawnsTiberium=yes\n";
    let layers = [crate::layers::Layer {
        role: crate::layers::Role::Base,
        file: "rules.ini".into(),
        doc: Document::parse(base.as_bytes(), Default::default(), &mut Vec::new()),
    }];
    let art = Document::empty(Default::default());
    let outcome = crate::layers::apply(
        &layers,
        &art,
        "art.ini",
        Default::default(),
        &LayerQuirks::default(),
    );
    let arts = BTreeMap::from([
        (
            (Kind::TerrainObjects, 0),
            TypeArt {
                sprite: Some(b"grower.tem".to_vec()),
                sprite_frames: Some(12),
                ..TypeArt::default()
            },
        ),
        ((Kind::TerrainObjects, 1), TypeArt::default()),
    ]);
    let (node, _) = build(SimInputs {
        outcome: &outcome,
        art: &art,
        arts: Some(&arts),
        quirks: &LayerQuirks::default(),
        art_quirks: &ArtQuirks::default(),
        ini_quirks: &Default::default(),
        sim_quirks: &SimQuirks::default(),
    });
    let parsed: SimData = glasnost_rules::de::from_node(&node).unwrap();
    assert_eq!(parsed.terrain_objects["Grower"].image_frames, Some(12));
    assert!(
        parsed
            .terrain_objects
            .get("Bare")
            .is_none_or(|t| t.image_frames.is_none())
    );
}

/// spec: S-0211 claim 4 and Import mapping (zone names, restricted land types)
#[test]
fn zones_and_restrictions() {
    let base = "[VehicleTypes]\n1=Mole\n2=Barge\n3=Boat\n4=Tram\n\
                [Mole]\nMovementZone=subterannean\n[Barge]\nMovementZone=AMPHIBIOUSDESTROYER\n\
                MovementRestrictedTo=water\n[Boat]\nMovementZone=WaterBeach\nMovementRestrictedTo=Sea\n\
                [Tram]\nMovementZone=Crusher\nMovementRestrictedTo=Railroad\n";
    let map = "[Tram]\nMovementZone=Subterranean\nMovementRestrictedTo=<none>\n";
    let (s, w) = sim(base, map, "");
    let v = &s.vehicles;
    assert_eq!(v["Mole"].movement_zone, Some(MovementZone::Subterranean));
    assert_eq!(
        v["Barge"].movement_zone,
        Some(MovementZone::AmphibiousDestroyer)
    );
    assert_eq!(v["Barge"].movement_restricted_to, Some(LandType::Water));
    assert_eq!(v["Boat"].movement_zone, Some(MovementZone::WaterBeach));
    assert_eq!(v["Boat"].movement_restricted_to, None);
    assert!(warned(&w, "MovementRestrictedTo \"Sea\""));
    // The two-r spelling is not a zone: the held zone stays.
    assert_eq!(v["Tram"].movement_zone, Some(MovementZone::Crusher));
    assert!(warned(
        &w,
        "MovementZone \"Subterranean\" is not a movement zone"
    ));
    assert_eq!(v["Tram"].movement_restricted_to, None);
    assert!(!warned(&w, "<none>"));
}

/// spec: S-0211 claims 4 and 5 (overlay land types; ore and gems get tiberium)
#[test]
fn overlay_land_types() {
    let base = "[OverlayTypes]\n1=Ore\n2=Gem\n3=Fence\n4=Pebble\n5=Mud\n\
                [Ore]\nTiberium=yes\n[Gem]\nTiberium=yes\nLand=<none>\n\
                [Fence]\nLand=Wall\nWall=yes\nIsARock=no\n[Pebble]\nLand=Gravel\n[Mud]\nLand=rough\n";
    let (s, w) = sim(base, "", "");
    let o = &s.overlays;
    assert_eq!(o["Ore"].land, Some(LandType::Tiberium));
    assert_eq!(o["Gem"].land, Some(LandType::Tiberium));
    assert_eq!(o["Fence"].land, Some(LandType::Wall));
    assert_eq!(o["Fence"].wall, Some(true));
    assert_eq!(o["Fence"].rock, Some(false));
    assert_eq!(o["Pebble"].land, Some(LandType::Clear));
    assert_eq!(o["Mud"].land, Some(LandType::Rough));
    assert!(warned(&w, "Gem Land \"<none>\" gives no land type"));
    assert!(warned(&w, "Pebble Land \"Gravel\""));
    // Without the art lookup, has_art stays absent.
    assert_eq!(o["Ore"].has_art, None);
}

/// spec: S-0009 claim 12 (has_art from the art lookup)
#[test]
fn overlay_art_flag() {
    let base = "[OverlayTypes]\n1=Ore\n2=Ghost\n";
    let layers = [crate::layers::Layer {
        role: crate::layers::Role::Base,
        file: "rules.ini".into(),
        doc: Document::parse(base.as_bytes(), Default::default(), &mut Vec::new()),
    }];
    let art = Document::empty(Default::default());
    let outcome = crate::layers::apply(
        &layers,
        &art,
        "art.ini",
        Default::default(),
        &LayerQuirks::default(),
    );
    let arts = BTreeMap::from([
        (
            (Kind::Overlays, 0),
            TypeArt {
                sprite: Some(b"ore.tem".to_vec()),
                ..TypeArt::default()
            },
        ),
        ((Kind::Overlays, 1), TypeArt::default()),
    ]);
    let (node, _) = build(SimInputs {
        outcome: &outcome,
        art: &art,
        arts: Some(&arts),
        quirks: &LayerQuirks::default(),
        art_quirks: &ArtQuirks::default(),
        ini_quirks: &Default::default(),
        sim_quirks: &SimQuirks::default(),
    });
    let parsed: SimData = glasnost_rules::de::from_node(&node).unwrap();
    assert_eq!(parsed.overlays["Ore"].has_art, Some(true));
    assert_eq!(parsed.overlays["Ghost"].has_art, Some(false));
}

/// spec: S-0009 claim 12 and Import mapping (CellAnim: the overlay type's
/// cell animation, an animation type name compared without regard to letter
/// case; none and <none> clear it, an empty value keeps it; the "artwork or
/// cell animation" test reads the same value)
#[test]
fn overlay_cell_animation() {
    let base = "[OverlayTypes]\n1=Glow\n2=Fade\n3=Keep\n4=Plain\n[Animations]\n1=Spark\n\
                [Glow]\nCellAnim=SPARK\n[Fade]\nCellAnim=Spark\n[Keep]\nCellAnim=Spark\n";
    let map = "[Fade]\nCellAnim=<NONE>\n[Keep]\nCellAnim=\n";
    let (s, _) = sim(base, map, "");
    let o = &s.overlays;
    assert_eq!(o["Glow"].cell_anim.as_deref(), Some("Spark"));
    assert!(o.get("Fade").is_none_or(|p| p.cell_anim.is_none()));
    assert_eq!(o["Keep"].cell_anim.as_deref(), Some("Spark"));
    assert!(o.get("Plain").is_none_or(|p| p.cell_anim.is_none()));

    // The art test: a type without artwork but with a cell animation counts as drawn.
    let base = "[OverlayTypes]\n1=Ghost\n2=Bare\n[Ghost]\nCellAnim=Spark\n[Bare]\nCellAnim=none\n";
    let layers = [crate::layers::Layer {
        role: crate::layers::Role::Base,
        file: "rules.ini".into(),
        doc: Document::parse(base.as_bytes(), Default::default(), &mut Vec::new()),
    }];
    let art = Document::empty(Default::default());
    let outcome = crate::layers::apply(
        &layers,
        &art,
        "art.ini",
        Default::default(),
        &LayerQuirks::default(),
    );
    let arts = BTreeMap::from([
        ((Kind::Overlays, 0), TypeArt::default()),
        ((Kind::Overlays, 1), TypeArt::default()),
    ]);
    let (node, _) = build(SimInputs {
        outcome: &outcome,
        art: &art,
        arts: Some(&arts),
        quirks: &LayerQuirks::default(),
        art_quirks: &ArtQuirks::default(),
        ini_quirks: &Default::default(),
        sim_quirks: &SimQuirks::default(),
    });
    let parsed: SimData = glasnost_rules::de::from_node(&node).unwrap();
    assert_eq!(parsed.overlays["Ghost"].has_art, Some(true));
    assert_eq!(parsed.overlays["Bare"].has_art, Some(false));
}

/// spec: S-0102 claim 23 and S-0009 claim 42 (a terrain type's strength:
/// unset until a layer gives it; after each layer holding its section an
/// unset strength takes the game-wide tree strength as it stands then, 25
/// when absent; −1 unsets it; quirks.tree_strength_fixed_at_first_section);
/// S-0006 claim 5 (an explicit −1 replaces an earlier strength with the
/// current tree strength; an omitted key fills only while the strength is −1)
#[test]
fn terrain_strength_and_tree_strength() {
    let base = "[General]\nTreeStrength=40\n[TerrainTypes]\n0=Oak\n1=Elm\n2=Ash\n3=Yew\n\
                [Oak]\nX=1\n[Elm]\nStrength=7\n[Ash]\nX=1\n[Yew]\nStrength=9\n";
    let map = "[General]\nTreeStrength=1\n[Ash]\nStrength=-1\n[Yew]\nStrength=-1\n";
    let (s, _) = sim(base, map, "");
    let t = &s.terrain_objects;
    // Oak took the base layer's tree strength and keeps it (the map changes only the tree strength).
    assert_eq!(t["Oak"].strength, Some(40));
    assert_eq!(t["Elm"].strength, Some(7));
    // −1 unsets: the map layer sets it again to its own tree strength.
    assert_eq!(t["Ash"].strength, Some(1));
    assert_eq!(t["Yew"].strength, Some(1));

    // Absent game-wide key: 25.
    let (s, _) = sim("[TerrainTypes]\n0=Oak\n[Oak]\nX=1\n", "", "");
    assert_eq!(s.terrain_objects["Oak"].strength, Some(25));

    // Switch off: an unset type takes the tree strength in force after the last layer.
    let options = ImportOptions {
        sim: SimQuirks {
            tree_strength_fixed_at_first_section: false,
            ..SimQuirks::default()
        },
        ..ImportOptions::default()
    };
    let (s, _) = sim_with(base, map, "", &options);
    let t = &s.terrain_objects;
    assert_eq!(t["Oak"].strength, Some(1));
    assert_eq!(t["Elm"].strength, Some(7));
    assert_eq!(t["Ash"].strength, Some(1));
}

/// spec: S-0003 claim 12 (lists), S-0107 Import mapping (art fields), S-0107 claim 22
#[test]
fn infantry_art_and_lists() {
    let base = "[InfantryTypes]\n1=Walker\n2=Runner\n[Walker]\nImage=WLK\nVeteranAbilities=faster,,Scatter\n\
                [Runner]\nX=1\n";
    let map = "[Walker]\nEliteAbilities=crusher\n";
    let long = format!("1,2,{}3,N", " ".repeat(30));
    let art = format!(
        "[WLK]\nCrawls=no\nFireUp=3\nSecondaryProne=5\nSequence=WalkSeq\n\
         [WalkSeq]\nReady=0,1,1\nWalk=8,6,6,E\nFireUp=1,2\nIdle1=4,x,9\nDie1=1,2,3,ne\n\
         Cheer=5,6,7,SW\nPanic={long}\nDeployedFire=1,2,3,4,5\n\
         [Runner]\nCrawls=yes\n"
    );
    let (s, w) = sim(base, map, &art);
    let wk = &s.infantry["Walker"];
    assert_eq!(wk.veteran_abilities, ["FASTER", "SCATTER"]);
    assert_eq!(wk.elite_abilities, ["CRUSHER"]);
    assert_eq!(wk.crawls, Some(false));
    assert_eq!(wk.fire_frames, Some([3, 0, 0, 5]));
    let q = &wk.sequences;
    let e = |k: &str| (q[k].start, q[k].count, q[k].multiplier, q[k].direction);
    assert_eq!(e("stand"), (0, 1, 1, None));
    assert_eq!(e("walk"), (8, 6, 6, Some(2)));
    // A missing field keeps it and every later one at 0.
    assert_eq!(e("fire_standing"), (1, 2, 0, None));
    assert_eq!(e("idle_a"), (4, 0, 0, None));
    // Lower case: no declared direction.
    assert_eq!(e("die_1"), (1, 2, 3, None));
    assert_eq!(e("cheer"), (5, 6, 7, Some(5)));
    // Cut at 31 bytes: the multiplier lies beyond the cut.
    assert_eq!(e("panic"), (1, 2, 0, None));
    assert_eq!(e("deployed_fire"), (1, 2, 3, None));
    assert!(!q.contains_key("guard"));
    assert!(warned(
        &w,
        "Idle1=\"4,x,9\": the count field does not parse"
    ));
    assert!(warned(
        &w,
        "FireUp=\"1,2\": the multiplier field is missing"
    ));
    assert!(warned(&w, "Die1=\"1,2,3,ne\": the direction"));
    assert!(warned(&w, "longer than 31 bytes"));
    assert!(!warned(&w, "Ready="));
    assert_eq!(s.infantry["Runner"].crawls, Some(true));
    assert!(s.infantry["Runner"].sequences.is_empty());
    // Switches off: no cut, any case.
    let options = ImportOptions {
        art: ArtQuirks {
            sequence_value_length_limit: false,
            case_sensitive_direction: false,
            ..ArtQuirks::default()
        },
        ..ImportOptions::default()
    };
    let (s, _) = sim_with(base, map, &art, &options);
    let q = &s.infantry["Walker"].sequences;
    assert_eq!(q["die_1"].direction, Some(1));
    assert_eq!((q["panic"].multiplier, q["panic"].direction), (3, Some(0)));
}

/// spec: S-0107 claim 17 and Edge cases (the importer warns about an infantry type whose die-1 or die-2 entry has no image frames, with quirks.refused_death_keeps_unit on or off)
#[test]
fn empty_death_entries_warn() {
    let base =
        "[InfantryTypes]\n1=Full\n2=NoDie2\n3=Bare\n[Full]\nX=1\n[NoDie2]\nX=1\n[Bare]\nX=1\n";
    let art = "[Full]\nSequence=FullSeq\n[FullSeq]\nDie1=1,2,3\nDie2=4,5,6\n\
               [NoDie2]\nSequence=HalfSeq\n[HalfSeq]\nDie1=1,2,3\nDie2=4,0,6\n";
    let (_, w) = sim(base, "", art);
    let names: Vec<&str> = ["Full", "NoDie2", "Bare"]
        .into_iter()
        .filter(|n| warned(&w, &format!("infantry {n}: its die-1 or die-2")))
        .collect();
    // A die-2 entry with count 0, and the all-zero table of a type without a sequence section.
    assert_eq!(names, ["NoDie2", "Bare"]);
}

/// spec: S-0312 Edge cases (quirks.refused_air_death_end_keeps_unit: the importer warns about any crashable infantry type whose air-death-end entry has no image frames, whichever way the switch is set) and claim 16 (A turned-down air-death-end request)
#[test]
fn empty_air_death_end_entries_of_crashable_types_warn() {
    let base = "[InfantryTypes]\n1=Flyer\n2=NoEnd\n3=Bare\n4=Walker\n5=Off\n\
                [Flyer]\nCrashable=yes\n[NoEnd]\nCrashable=yes\n[Bare]\nCrashable=yes\n\
                [Walker]\nX=1\n[Off]\nCrashable=no\n";
    let art = "[Flyer]\nSequence=FlySeq\n[FlySeq]\nAirDeathFinish=1,2,3\n\
               [NoEnd]\nSequence=EndSeq\n[EndSeq]\nAirDeathFinish=1,0,3\n";
    let (_, w) = sim(base, "", art);
    let names: Vec<&str> = ["Flyer", "NoEnd", "Bare", "Walker", "Off"]
        .into_iter()
        .filter(|n| warned(&w, &format!("infantry {n}: its air-death-end")))
        .collect();
    // An air-death-end entry with count 0, and the all-zero table of a crashable type without a
    // sequence section; not a type that is not crashable.
    assert_eq!(names, ["NoEnd", "Bare"]);
}

/// spec: S-0108 Import mapping (Foundation: vocabulary, fallback, image and id sections)
#[test]
fn building_foundations() {
    let base = "[BuildingTypes]\n1=Hut\n2=Barn\n3=Silo\n4=Shed\n5=Tent\n\
                [Hut]\nImage=HUTART\nStrength=40\nNaval=yes\n[Barn]\nImage=BARNART\n\
                [Silo]\nX=1\n[Shed]\nImage=SHEDART\n[Tent]\nX=1\n";
    let art = "[HUTART]\nFoundation=3x3refinery\n[Barn]\nFoundation=1x1\n[BARNART]\nFoundation=2X3\n\
               [Silo]\nFoundation=Huge\n[SHEDART]\nFoundation=2x2\n[Shed]\nFoundation=0x0\n";
    let (s, w) = sim(base, "[Silo]\nY=2\n", art);
    let b = &s.buildings;
    assert_eq!(b["Hut"].foundation, Some([3, 3]));
    assert_eq!(b["Hut"].strength, Some(40));
    assert_eq!(b["Hut"].naval, Some(true));
    // The id's section cannot set the size back to 1x1.
    assert_eq!(b["Barn"].foundation, Some([2, 3]));
    assert_eq!(b["Silo"].foundation, Some([1, 1]));
    // Read in two layers, from one section that is both the image's and the id's: one warning.
    assert_eq!(
        w.iter()
            .filter(|w| w.message.contains("Foundation \"Huge\""))
            .count(),
        1
    );
    // The id's section decides with another size.
    assert_eq!(b["Shed"].foundation, Some([0, 0]));
    assert!(!b.contains_key("Tent"));
}

/// Every record kind with many fields resolves through `resolve_ruleset`
/// (`deny_unknown_fields` catches any misnamed field).
/// spec: S-0004 (registries), S-0006 claim 3
#[test]
fn every_record_kind_resolves() {
    let unit_keys: String = UNIT_FIELDS
        .iter()
        .map(|(_, k, f)| match f {
            Form::Int => format!("{k}=3\n"),
            Form::Bool => format!("{k}=yes\n"),
            Form::Dec => format!("{k}=0.5\n"),
            Form::Text | Form::Ref(_) | Form::Refs(_) => format!("{k}=Name{k}\n"),
            Form::Texts => format!("{k}=A{k},B{k}\n"),
            Form::Maxima => format!("{k}=1,2\n"),
        })
        .collect();
    let section = |name: &str, table: &[(&str, &str, Form)]| -> String {
        let mut s = format!("[{name}]\n");
        for (_, k, f) in table {
            s.push_str(&match f {
                Form::Int => format!("{k}=2\n"),
                Form::Bool => format!("{k}=no\n"),
                Form::Dec => format!("{k}=25%\n"),
                Form::Text | Form::Ref(_) | Form::Refs(_) => format!("{k}=T{k}\n"),
                Form::Texts => format!("{k}=A{k},B{k}\n"),
                Form::Maxima => format!("{k}=3,4\n"),
            });
        }
        s
    };
    let mut base = String::from(
        "[InfantryTypes]\n1=Walker\n[VehicleTypes]\n1=Cart\n[AircraftTypes]\n1=Kite\n\
         [BuildingTypes]\n1=Hut\n[OverlayTypes]\n1=Ore\n[TerrainTypes]\n1=Elm\n\
         [Warheads]\n1=Pow\n[Countries]\n1=Ruritania\n\
         [Hut]\nPrimary=Zap\n[Zap]\nProjectile=Dart\nWarhead=Pow\n",
    );
    base.push_str(&format!(
        "[Walker]\n{unit_keys}SpeedType=Foot\nMovementZone=Infantry\n\
         [Cart]\n{unit_keys}MovementRestrictedTo=Road\n[Kite]\n{unit_keys}"
    ));
    base.push_str(&section("Ruritania", COUNTRY_FIELDS));
    base.push_str(&section("Ore", OVERLAY_FIELDS));
    base.push_str("Land=Clear\n");
    base.push_str(&section("Elm", TERRAIN_OBJECT_FIELDS));
    base.push_str(&section("Pow", WARHEAD_FIELDS));
    let mut sections: BTreeMap<String, String> = BTreeMap::new();
    for (_, sec, key, f) in GENERAL_FIELDS {
        let v = match f {
            Form::Int => "1",
            Form::Bool => "yes",
            _ => "0.5",
        };
        sections
            .entry(show(sec))
            .or_default()
            .push_str(&format!("{key}={v}\n"));
    }
    for (sec, keys) in sections {
        base.push_str(&format!("[{sec}]\n{keys}"));
    }
    let map = section("Hut", BUILDING_FIELDS);
    let (s, _) = sim(&base, &map, "[Hut]\nFoundation=2x2\n");
    assert_eq!(s.infantry["Walker"].sight, Some(3));
    assert_eq!(
        s.vehicles["Cart"].movement_restricted_to,
        Some(LandType::Road)
    );
    assert_eq!(dec(&s.aircraft["Kite"].guard_range), Some("5e-1"));
    assert_eq!(s.buildings["Hut"].tech_level, Some(2));
    // spec: S-0311 F1, S-0314 claim 5 (the building cost field)
    assert_eq!(s.buildings["Hut"].cost, Some(2));
    assert_eq!(s.buildings["Hut"].foundation, Some([2, 2]));
    assert_eq!(s.overlays["Ore"].crate_, Some(false));
    assert_eq!(s.terrain_objects["Elm"].snow_occupation_bits, Some(2));
    assert_eq!(s.warheads["Pow"].inf_death, Some(2));
    assert_eq!(dec(&s.countries["Ruritania"].speed_units_mult), Some("25%"));
    assert_eq!(s.general.iq_auto_crush, Some(1));
    assert_eq!(s.general.player_auto_crush, Some(true));
    // Weapons and projectiles exist by reference only (S-0004 claims 3 and
    // 13): the building's primary weapon and that weapon's projectile.
    assert_eq!(s.weapons.keys().collect::<Vec<_>>(), ["Zap"]);
    assert_eq!(s.projectiles.keys().collect::<Vec<_>>(), ["Dart"]);
}

/// spec: S-0004 claims 2 and 13 (a weapon's projectile and warhead references find the existing type without regard to letter case; the ruleset holds that type's key)
#[test]
fn weapon_references_ignore_letter_case() {
    let base = "[BuildingTypes]\n1=Hut\n[Warheads]\n1=Pow\n\
                [Hut]\nPrimary=Zap\nSecondary=Zip\n\
                [Zap]\nProjectile=Dart\nWarhead=Pow\n\
                [Zip]\nProjectile=dART\nWarhead=pOW\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.projectiles.keys().collect::<Vec<_>>(), ["Dart"]);
    for w in ["Zap", "Zip"] {
        assert_eq!(s.weapons[w].projectile.as_deref(), Some("Dart"), "{w}");
        assert_eq!(s.weapons[w].warhead.as_deref(), Some("Pow"), "{w}");
    }
}

/// Weapon and projectile records carry valid field names (the record is
/// put in both registries by hand, so that one section feeds both).
/// spec: S-0004 claim 3
#[test]
fn weapon_and_projectile_fields_resolve() {
    let text = "[Warheads]\n1=Zap\n[Zap]\nDamage=5\nProjectile=Dart\nWarhead=Pow\nOmniFire=yes\n\
                AreaFire=no\nRadLevel=2\nAmbientDamage=1\nROT=3\nAG=yes\n";
    let layers = [crate::layers::Layer {
        role: crate::layers::Role::Base,
        file: "rules.ini".into(),
        doc: Document::parse(text.as_bytes(), Default::default(), &mut Vec::new()),
    }];
    let art = Document::empty(Default::default());
    let mut outcome = crate::layers::apply(
        &layers,
        &art,
        "art.ini",
        Default::default(),
        &LayerQuirks::default(),
    );
    let zap = outcome.registries[&Kind::Warheads][0].clone();
    outcome.registries.insert(Kind::Weapons, vec![zap.clone()]);
    outcome.registries.insert(Kind::Projectiles, vec![zap]);
    let (node, _) = build(SimInputs {
        outcome: &outcome,
        art: &art,
        arts: None,
        quirks: &LayerQuirks::default(),
        art_quirks: &ArtQuirks::default(),
        ini_quirks: &Default::default(),
        sim_quirks: &SimQuirks::default(),
    });
    let parsed: SimData = glasnost_rules::de::from_node(&node).unwrap();
    let w = &parsed.weapons["Zap"];
    assert_eq!(
        (w.damage, w.ambient_damage, w.rad_level),
        (Some(5), Some(1), Some(2))
    );
    assert_eq!(w.projectile.as_deref(), Some("Dart"));
    assert_eq!((w.omni_fire, w.area_fire), (Some(true), Some(false)));
    assert_eq!(
        (parsed.projectiles["Zap"].rot, parsed.projectiles["Zap"].ag),
        (Some(3), Some(true))
    );
}

/// spec: S-0215 claim 36 (b) and Questions for the project lead (decided: no layer gives the guard stray distance: the importer warns)
#[test]
fn guard_stray_absent_warns() {
    let (s, w) = sim("[General]\nCloseEnough=1\n", "", "");
    assert_eq!(s.general.guard_mode_stray, None);
    assert!(warned(&w, "GuardModeStray is given by no rules layer"));
    let (_, w) = sim("[General]\nGuardModeStray=2\n", "", "");
    assert!(!warned(&w, "GuardModeStray"));
}

/// spec: S-0215 Import mapping (AIAutoDeployFrameDelay: a list of integers in ticks, one per difficulty index); S-0215 claim 31 and Edge cases (the importer warns for fewer than 3 entries)
#[test]
fn auto_deploy_delay_list() {
    let (s, w) = sim(
        "[General]
AIAutoDeployFrameDelay=300,40,5
",
        "",
        "",
    );
    assert_eq!(s.general.ai_auto_deploy_frame_delay, Some(vec![300, 40, 5]));
    assert!(!warned(&w, "AIAutoDeployFrameDelay"));
    let (s, w) = sim(
        "[General]
AIAutoDeployFrameDelay=300,40,5
",
        "[General]
AIAutoDeployFrameDelay=70
",
        "",
    );
    assert_eq!(s.general.ai_auto_deploy_frame_delay, Some(vec![70]));
    assert!(warned(
        &w,
        "AIAutoDeployFrameDelay has fewer than 3 entries"
    ));
}

/// spec: S-0003 claim 22, row C20 and scenario V17 (the auto-deploy delays: decimal-prefix items, an unreadable non-empty item 0 in its place, empty items none, 511-byte limit; a missing or empty key keeps the held list) (Q-0171)
#[test]
fn auto_deploy_delay_items() {
    let read = |text: &str| {
        let (s, _) = sim(
            &format!("[General]\nAIAutoDeployFrameDelay={text}\n"),
            "",
            "",
        );
        s.general.ai_auto_deploy_frame_delay
    };
    assert_eq!(read("5,abc,90"), Some(vec![5, 0, 90]));
    assert_eq!(read("5,$10,90"), Some(vec![5, 0, 90]));
    assert_eq!(read("5,10h,90"), Some(vec![5, 10, 90]));
    assert_eq!(read("5,0x10,90"), Some(vec![5, 0, 90]));
    assert_eq!(read("5,,40"), Some(vec![5, 40]));
    assert_eq!(read("5, ,40"), Some(vec![5, 0, 40]));
    assert_eq!(read("5,4294967336,90"), Some(vec![5, 40, 90]));
    // The text-limit control: the second item lies beyond byte 127.
    assert_eq!(read(&format!("5{}40", ",".repeat(130))), Some(vec![5, 40]));
    // Layer retention: absent and empty keep the held list; a readable list replaces it.
    let layered = |map: &str| {
        let (s, w) = sim("[General]\nAIAutoDeployFrameDelay=5,40,90\n", map, "");
        (s.general.ai_auto_deploy_frame_delay, w)
    };
    assert_eq!(layered("").0, Some(vec![5, 40, 90]));
    assert_eq!(
        layered("[General]\nAIAutoDeployFrameDelay=\n").0,
        Some(vec![5, 40, 90])
    );
    assert_eq!(
        layered("[General]\nAIAutoDeployFrameDelay=5,abc,90\n").0,
        Some(vec![5, 0, 90])
    );
    // The entry-count warning counts the same items.
    let (_, w) = sim(
        &format!(
            "[General]\nAIAutoDeployFrameDelay=5{}40,7\n",
            ",".repeat(130)
        ),
        "",
        "",
    );
    assert!(!warned(&w, "AIAutoDeployFrameDelay has fewer"));
}

/// spec: S-0214 Import mapping (VoiceSelect: the selection responses, a list of sound names kept in the listed order, no entry dropped or reordered; absent: empty)
#[test]
fn voice_select_keeps_every_entry() {
    let base = "[InfantryTypes]\n1=Walker\n2=Mute\n[BuildingTypes]\n1=Hut\n\
                [Walker]\nVoiceSelect=Hi,none,Yo\n[Mute]\nStrength=5\n[Hut]\nVoiceSelect=Hum\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(
        s.infantry["Walker"].voice_select,
        Some(vec!["Hi".to_string(), "none".to_string(), "Yo".to_string()])
    );
    assert_eq!(s.infantry["Mute"].voice_select, None);
    assert_eq!(
        s.buildings["Hut"].voice_select,
        Some(vec!["Hum".to_string()])
    );
}

/// spec: S-0107 Import mapping and claim 17 (revision 22, Q-1715 answered: DeadBodies of an infantry type and of [General] and DeathAnims are lists of animation names; no-type and empty items are left out and later entries move down; an unknown name keeps its place; absent: empty)
#[test]
fn corpse_and_death_animation_lists() {
    let base = "[InfantryTypes]\n1=Walker\n2=Plain\n3=Odd\n[Animations]\n1=Ba\n2=Bb\n\
                [General]\nDeadBodies=Ba,none,Bb\n\
                [Walker]\nDeadBodies=<none>,Bb\nDeathAnims=Ba,none,Bb\n[Plain]\nStrength=5\n\
                [Odd]\nDeathAnims=Zz,,Ba\n";
    let (s, _) = sim(base, "", "");
    let names = |v: &[&str]| Some(v.iter().map(|x| x.to_string()).collect::<Vec<_>>());
    assert_eq!(s.general.dead_bodies, names(&["Ba", "Bb"]));
    assert_eq!(s.infantry["Walker"].dead_bodies, names(&["Bb"]));
    assert_eq!(s.infantry["Walker"].death_anims, names(&["Ba", "Bb"]));
    assert_eq!(s.infantry["Odd"].death_anims, names(&["Zz", "Ba"]));
    assert_eq!(s.infantry["Plain"].dead_bodies, None);
    assert_eq!(s.infantry["Plain"].death_anims, None);
}

/// spec: S-0107 claim 17 (revision 22: a list of only no-type items has no entries but still replaces an earlier layer's list; an empty value cannot clear it) and Import mapping (DeathAnims, DeadBodies)
#[test]
fn death_animation_lists_cleared_by_a_later_layer() {
    let base = "[InfantryTypes]\n1=Walker\n2=Keeper\n[Animations]\n1=Ba\n\
                [Walker]\nDeathAnims=Ba\nDeadBodies=Ba\n[Keeper]\nDeathAnims=Ba\nDeadBodies=Ba\n";
    let later = "[Walker]\nDeathAnims=none\nDeadBodies=none,<none>\n\
                 [Keeper]\nDeathAnims=\nDeadBodies=\n";
    let (s, _) = sim(base, later, "");
    assert_eq!(s.infantry["Walker"].death_anims, Some(Vec::new()));
    assert_eq!(s.infantry["Walker"].dead_bodies, Some(Vec::new()));
    assert_eq!(
        s.infantry["Keeper"].death_anims,
        Some(vec!["Ba".to_string()])
    );
    assert_eq!(
        s.infantry["Keeper"].dead_bodies,
        Some(vec!["Ba".to_string()])
    );
}

/// spec: S-0215 Edge cases (the importer warns for a turreted building type whose turn-rate field is outside 0 to 127, quirks.turret_snap_bound_wraps)
#[test]
fn turret_snap_bound_warning() {
    let base = "[BuildingTypes]
1=Tower
2=Post
3=Wall
                [Tower]
Turret=yes
ROT=200
[Post]
Turret=yes
ROT=127
[Wall]
ROT=300
";
    let (_, w) = sim(base, "", "");
    assert!(warned(&w, "Tower ROT 200 is outside 0 to 127"));
    assert!(!warned(&w, "Post ROT"));
    assert!(!warned(&w, "Wall ROT"));
}

/// spec: S-0214 Import mapping (Selectable, on units and buildings)
#[test]
fn selectable_flag() {
    let base = "[VehicleTypes]\n1=Cart\n[BuildingTypes]\n1=Door\n\
                [Cart]\nSelectable=no\n[Door]\nSelectable=no\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.vehicles["Cart"].selectable, Some(false));
    assert_eq!(s.buildings["Door"].selectable, Some(false));
}

/// spec: S-0214 Import mapping (Teleporter); S-0215 Import mapping (DeployTime and GateCloseDelay, game minutes)
#[test]
fn teleporter_and_gate_times() {
    let base = "[VehicleTypes]\n1=Cart\n[BuildingTypes]\n1=Door\n\
                [Cart]\nTeleporter=yes\n[Door]\nGate=yes\nDeployTime=0.1\nGateCloseDelay=0.2\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.vehicles["Cart"].teleporter, Some(true));
    let d = &s.buildings["Door"];
    assert_eq!(d.gate, Some(true));
    assert_eq!(dec(&d.deploy_time), Some("1e-1"));
    assert_eq!(dec(&d.gate_close_delay), Some("2e-1"));
}

/// spec: S-0009 Import mapping and claims 33 and 45 (starting-unit fields; the game's tech level and the early phase's passive field from the base rules only); S-0112 Import mapping (gate and tower types); S-0202 Import mapping (IsVeins)
#[test]
fn starting_unit_gate_and_vein_fields() {
    let base = "[Countries]\n0=Alpha\n1=Beta\n[VehicleTypes]\n0=TRUCK\n1=MASON\n[InfantryTypes]\n0=GUY\n\
                [BuildingTypes]\n0=GATEA\n1=TOWER\n[OverlayTypes]\n0=VEIN\n\
                [General]\nBaseUnit=mason,NOPE\nGDIGateOne=gatea\nWallTower=TOWER\n\
                [MultiplayerDialogSettings]\nTechLevel=7\n\
                [Alpha]\nMultiplayPassive=no\n[Beta]\n\
                [TRUCK]\nCost=600\nTechLevel=3\nOwner=beta,Alpha, Beta,Gamma\nLargeVisceroid=yes\n\
                [GUY]\nAllowedToStartInMultiplayer=no\n[VEIN]\nIsVeins=yes\n";
    let map = "[MultiplayerDialogSettings]\nTechLevel=2\n[Alpha]\nMultiplayPassive=yes\n";
    let (s, _) = sim(base, map, "");
    let g = &s.general;
    // spec: S-0004 claim 13 ([General] BaseUnit is a creating list field)
    assert_eq!(
        g.base_unit,
        Some(vec!["MASON".to_string(), "NOPE".to_string()])
    );
    assert_eq!(
        g.multiplayer_tech_level,
        Some(7),
        "the base rules' value only"
    );
    assert_eq!(g.allied_gate_one.as_deref(), Some("GATEA"));
    assert_eq!(g.wall_tower.as_deref(), Some("TOWER"));
    assert_eq!(g.soviet_gate_one, None);
    let truck = &s.vehicles["TRUCK"];
    assert_eq!((truck.cost, truck.tech_level), (Some(600), Some(3)));
    assert_eq!(truck.large_visceroid, Some(true));
    // S-0003 claim 12: items are not trimmed, so " Beta" names no country.
    assert_eq!(
        truck.owner,
        Some(vec!["Beta".to_string(), "Alpha".to_string()])
    );
    assert_eq!(
        s.infantry["GUY"].allowed_to_start_in_multiplayer,
        Some(false)
    );
    let alpha = &s.countries["Alpha"];
    assert_eq!(alpha.multiplay_passive, Some(true));
    assert_eq!(alpha.multiplay_passive_base, Some(false));
    assert_eq!(s.overlays["VEIN"].is_veins, Some(true));
}

/// spec: S-0109 Import mapping and claim 3 (an animation type's random rate pair, −1 keeping that end; the bouncing flags, the chain reaction and the middle-event effects); S-0202 Import mapping and S-0004 claim 2 (SpawnsParticle names a particle type, <none> none, none a type called none while quirks.particle_none_is_a_name is on; NumParticles an integer)
#[test]
fn animation_fields() {
    let base = "[Animations]\n0=SPARK\n1=ROCK\n2=DUST\n[Particles]\n0=Puff\n";
    let art = "[SPARK]\nRandomRate=-1,30\nTiberiumChainReaction=yes\nSpawnsParticle=PUFF\nNumParticles=3\nRate=450\nNormalized=yes\n\
               [ROCK]\nIsMeteor=yes\nSpawnsParticle=<none>\nRate=-1\n[DUST]\nSpawnsParticle=none\n";
    let (s, _) = sim(base, "", art);
    let spark = &s.animations["SPARK"];
    assert_eq!(spark.random_rate, Some([0, 30]));
    assert_eq!(spark.tiberium_chain_reaction, Some(true));
    assert_eq!(spark.spawns_particle.as_deref(), Some("Puff"));
    assert_eq!(spark.num_particles, Some(3));
    // No art lookup ran: μ is unknown.
    assert_eq!(spark.middle_frame, None);
    assert_eq!((spark.frame_count, spark.canvas_height), (None, None));
    // spec: S-0109 Import mapping (Rate an integer, -1 not given; Normalized a boolean) for S-0513 claim 46
    assert_eq!(spark.rate, Some(450));
    assert_eq!(spark.normalized, Some(true));
    assert_eq!(s.animations["ROCK"].rate, None);
    let rock = &s.animations["ROCK"];
    assert_eq!(rock.is_meteor, Some(true));
    assert_eq!(rock.spawns_particle, None);
    assert_eq!(
        s.animations["DUST"].spawns_particle.as_deref(),
        Some("none")
    );
}

/// spec: S-0319 Import mapping (the bouncing keys: decimals kept as text, integers, IsTiberium a boolean, the named types canonicalised and none naming none) and claims 9, 12 and 14 (the importer's warnings)
#[test]
fn bouncing_animation_fields() {
    let base = "[Animations]\n0=DROP\n1=FLAT\n2=PUFF\n3=TRAIL\n[Warheads]\n0=Boom\n\
                [OverlayTypes]\n0=Ore1\n1=Ore2\n2=Ore3\n3=Ore4\n";
    let art = "[DROP]\nBouncer=yes\nMaxXYVel=2.5\nMinZVel=1.25\nMaxZVel=4\nElasticity=0.5\n\
               DamageRadius=96\nWarhead=BOOM\nBounceAnim=puff\nExpireAnim=<none>\nTrailerAnim=trail\n\
               TrailerSeperation=3\nSpawns=PUFF\nSpawnCount=2\nIsTiberium=yes\nTiberiumSpawnType=ORE1\n\
               TiberiumSpreadRadius=2\n\
               [FLAT]\nBouncer=yes\nMaxXYVel=0.25\nMinZVel=4.5\nMaxZVel=3.5\nTrailerAnim=TRAIL\nSpawnCount=2147483647\n";
    let (s, w) = sim(base, "", art);
    let drop = &s.animations["DROP"];
    assert_eq!(dec(&drop.max_xy_vel), Some("25e-1"));
    assert_eq!(dec(&drop.min_z_vel), Some("125e-2"));
    assert_eq!(dec(&drop.max_z_vel), Some("4"));
    assert_eq!(dec(&drop.elasticity), Some("5e-1"));
    assert_eq!(drop.damage_radius, Some(96));
    assert_eq!(drop.warhead.as_deref(), Some("Boom"));
    assert_eq!(drop.bounce_anim.as_deref(), Some("PUFF"));
    assert_eq!(drop.expire_anim, None, "<none> names no type");
    assert_eq!(drop.trailer_anim.as_deref(), Some("TRAIL"));
    assert_eq!(drop.trailer_separation, Some(3));
    assert_eq!(drop.spawns.as_deref(), Some("PUFF"));
    assert_eq!(drop.spawn_count, Some(2));
    assert_eq!(drop.is_tiberium, Some(true));
    assert_eq!(drop.tiberium_spawn_type.as_deref(), Some("Ore1"));
    assert_eq!(drop.tiberium_spread_radius, Some(2));
    // DROP's spans are 5 and 3, and its trailer has a separation.
    assert!(!w.iter().any(|w| w.message.contains("animations DROP")));
    // FLAT: trunc(0.5) = 0 horizontally, trunc(3.5 − 4.5 + 1) = 0 vertically under either setting.
    assert!(warned(
        &w,
        "animations FLAT: its horizontal speed span is 0"
    ));
    assert!(warned(
        &w,
        "animations FLAT: its vertical speed span is 0, which"
    ));
    assert!(warned(
        &w,
        "animations FLAT: a trailer animation with no TrailerSeperation"
    ));
    assert!(warned(&w, "animations FLAT: SpawnCount 2147483647"));
    assert_eq!(s.animations["PUFF"].spawn_count, None);
}

/// spec: S-0319 claim 7 and Constants (the importer warns when the bound H = max(|M|, ||W_xy| − 1 − M|) on the first horizontal speed is 256 or more, and names quirks.random_magnitude_overflow when only |M + |W_xy| − 1| reaches it) and claim 10 (a spawn overlay type with fewer than three overlay types after it)
#[test]
fn bouncing_importer_warnings() {
    let base = "[Animations]\n0=FAST\n1=BACK\n2=OVER\n3=CALM\n4=TIBEND\n5=TIBOK\n\
                [OverlayTypes]\n0=Ore1\n1=Ore2\n2=Ore3\n3=Ore4\n";
    // FAST: |M| = 256. BACK: M = −100, W = −200, |199 + 100| = 299. OVER: M = 200, W = 400,
    // 200 and 199 plainly, 599 for −2147483648 only. CALM: M = 15, W = 30, 15, 14 and 44.
    let art = "[FAST]\nBouncer=yes\nMaxXYVel=256\n[BACK]\nBouncer=yes\nMaxXYVel=-100\n\
               [OVER]\nIsMeteor=yes\nMaxXYVel=200\n[CALM]\nBouncer=yes\n\
               [TIBEND]\nIsTiberium=yes\nTiberiumSpawnType=Ore2\n\
               [TIBOK]\nIsTiberium=yes\nTiberiumSpawnType=Ore1\n";
    let (_, w) = sim(base, "", art);
    let speed = |who: &str, note: &str| {
        format!(
            "animations {who}: its first horizontal speed can reach a magnitude of 256 or more{note}, which"
        )
    };
    assert!(warned(&w, &speed("FAST", "")));
    assert!(warned(&w, &speed("BACK", "")));
    assert!(warned(
        &w,
        &speed(
            "OVER",
            " under quirks.random_magnitude_overflow (the default), for the raw value −2147483648"
        )
    ));
    assert!(!w.iter().any(|w| w.message.contains("animations CALM")));
    assert!(warned(
        &w,
        "animations TIBEND: TiberiumSpawnType has fewer than three overlay types after it"
    ));
    assert!(!w.iter().any(|w| w.message.contains("animations TIBOK")));
}

/// spec: S-0319 claim 2 and claim 14 (the importer checks the vertical span under both settings of quirks.anim_fixed_upper_vertical_speed and names the one that gives 0)
#[test]
fn bouncing_span_names_the_upper_vertical_switch() {
    let base = "[Animations]\n0=HIGH\n1=LOW\n";
    // HIGH: 3.5 − 4.5 + 1 = 0 with the fixed limit, 9 − 4.5 + 1 = 5 with its own.
    // LOW: 3.5 − 1 + 1 = 3 with the fixed limit, 0.5 − 1 + 1 = 0 with its own.
    let art =
        "[HIGH]\nBouncer=yes\nMinZVel=4.5\nMaxZVel=9\n[LOW]\nBouncer=yes\nMinZVel=1\nMaxZVel=0.5\n";
    let (_, w) = sim(base, "", art);
    assert!(warned(
        &w,
        "animations HIGH: its vertical speed span is 0 under quirks.anim_fixed_upper_vertical_speed (the default)"
    ));
    assert!(warned(
        &w,
        "animations LOW: its vertical speed span is 0 with quirks.anim_fixed_upper_vertical_speed off"
    ));
}

/// spec: S-0007 claim 34 (an animation's playback and drawing properties come exclusively from its own art section, even when its image name names another section; a missing or empty own property does not inherit the image-named section's value)
#[test]
fn animation_properties_are_the_own_sections() {
    let base = "[Animations]\n0=DAMAGED\n1=OMITS\n";
    let art = "[DAMAGED]\nImage=SHARED\nStart=3\nRate=450\nShadow=no\n\
               [OMITS]\nImage=SHARED\nStart=\n\
               [SHARED]\nStart=7\nRate=9\nShadow=yes\nNormalized=yes\nIsMeteor=yes\nNumParticles=4\nRandomRate=5,6\n";
    let (s, _) = sim(base, "", art);
    let damaged = &s.animations["DAMAGED"];
    assert_eq!(damaged.start, Some(3), "the own start field");
    assert_eq!(damaged.rate, Some(450));
    assert_eq!(damaged.shadow, Some(false));
    assert_eq!(damaged.normalized, None);
    assert_eq!(damaged.is_meteor, None);
    assert_eq!(damaged.num_particles, None);
    assert_eq!(damaged.random_rate, None);
    let omits = &s.animations["OMITS"];
    assert_eq!(
        omits.start, None,
        "an empty own value: the default, never 7"
    );
    assert_eq!(omits.rate, None);
    assert_eq!(omits.shadow, None);
}

/// spec: S-0202 Import mapping and claim 15 (a particle type's BehavesLike, case-insensitive, unrecognised giving none; MaxEC kept over an empty later value, zero warning unless railgun; ColorList from the last section read only; StartColor1 and StartColor2 byte triples keeping the held components)
#[test]
fn particle_fields() {
    let base = "[Particles]\n0=Fog\n1=Beam\n2=Odd\n\
                [Fog]\nBehavesLike=SMOKE\nMaxEC=0\nColorList=(1,2,3),(4,5,6)\nStartColor1=1,2,3\n\
                [Beam]\nBehavesLike=Railgun\nMaxEC=0\nColorList=(1,1,1)\n\
                [Odd]\nBehavesLike=Wobble\nMaxEC=7\n";
    let map = "[Fog]\nMaxEC=\nStartColor1=9\n[Beam]\nBehavesLike=Spark\n";
    let (s, w) = sim(base, map, "");
    let fog = &s.particles["Fog"];
    // The map's section of Fog omits BehavesLike, which an override resets (S-0006 claim 5).
    assert_eq!(fog.behaves_like, None);
    assert_eq!(fog.max_ec, Some(0));
    // The map's section of Fog gives no colour list: empty.
    assert_eq!(fog.color_count, None);
    assert_eq!(fog.start_color1, Some([9, 2, 3]));
    assert_eq!(fog.start_color2, None);
    let beam = &s.particles["Beam"];
    assert_eq!(beam.behaves_like.as_deref(), Some("spark"));
    assert_eq!(beam.color_count, None);
    let odd = &s.particles["Odd"];
    assert_eq!(odd.behaves_like, None);
    assert_eq!(odd.max_ec, Some(7));
    assert!(warned(&w, "particle Fog: MaxEC 0"));
    // Beam's behaviour in force is spark, so its zero lifetime field warns too.
    assert!(warned(&w, "particle Beam: MaxEC 0"));
    let (s, w) = sim(base, "", "");
    assert_eq!(s.particles["Fog"].behaves_like.as_deref(), Some("smoke"));
    assert_eq!(s.particles["Fog"].color_count, Some(2));
    assert_eq!(s.particles["Beam"].color_count, Some(1));
    assert!(!warned(&w, "particle Beam: MaxEC 0"));
}

/// spec: S-0202 Import mapping (ColorList: parenthesised triples, components
/// reduced modulo 256), S-0616 Import mapping (ColorSpeed a double;
/// Translucent25State, Translucent50State stages; SpawnTranslucencyCutoff a
/// single-precision number) and claim 29 (a spark or railgun type with
/// fewer than two entries warns; a sprite kind does not)
#[test]
fn particle_look_fields() {
    let base = "[Particles]\n0=Glow\n1=Lone\n2=Bare\n3=Puff\n[ParticleSystems]\n0=Cloud\n\
                [Glow]\nBehavesLike=Spark\nColorList=(1,2,3),(256,-1,7)\nColorSpeed=0.25\n\
                [Lone]\nBehavesLike=Railgun\nColorList=(9,9,9)\n\
                [Bare]\nBehavesLike=Spark\n\
                [Puff]\nBehavesLike=Fire\nTranslucent25State=3\nTranslucent50State=5\n\
                [Cloud]\nSpawnTranslucencyCutoff=0.75\n";
    let (s, w) = sim(base, "", "");
    let glow = &s.particles["Glow"];
    assert_eq!(glow.color_count, Some(2));
    assert_eq!(glow.color_list, Some(vec![[1, 2, 3], [0, 255, 7]]));
    assert_eq!(
        glow.color_speed.as_ref().map(|d| d.0.as_str()),
        Some("25e-2")
    );
    assert_eq!(s.particles["Lone"].color_list, Some(vec![[9, 9, 9]]));
    assert_eq!(s.particles["Bare"].color_list, None);
    let puff = &s.particles["Puff"];
    assert_eq!(
        (puff.translucent25_state, puff.translucent50_state),
        (Some(3), Some(5))
    );
    assert_eq!(puff.color_list, None);
    let cloud = &s.particle_systems["Cloud"];
    assert_eq!(
        cloud
            .spawn_translucency_cutoff
            .as_ref()
            .map(|d| d.0.as_str()),
        Some("75e-2")
    );
    assert!(!warned(&w, "particle Glow: a spark or railgun type"));
    assert!(warned(&w, "particle Lone: a spark or railgun type with 1"));
    assert!(warned(&w, "particle Bare: a spark or railgun type with 0"));
    assert!(!warned(&w, "particle Puff: a spark or railgun type"));
}

/// spec: S-0215 Import mapping (ApproachTargetResetMultiplier, an integer in [General]; CanApproachTarget, a type boolean; absent keeps the held value)
#[test]
fn approach_keys() {
    let base = "[General]\nApproachTargetResetMultiplier=3\n[VehicleTypes]\n1=Cart\n2=Rover\n\
                [Cart]\nCanApproachTarget=no\n[Rover]\nSpeed=5\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.general.approach_target_reset_multiplier, Some(3));
    assert_eq!(s.vehicles["Cart"].can_approach_target, Some(false));
    assert_eq!(s.vehicles["Rover"].can_approach_target, None);
}

/// spec: S-0108 claim 5 (N_b from the build-up sprite; no resolved file, no
/// build-up sprite) and S-0406 claim 18 and Import mapping (the importer
/// warns about a positive-delay range of 1 stage or fewer)
#[test]
fn buildup_frames_and_single_stage_warning() {
    let base = "[BuildingTypes]\n1=Tall\n2=Short\n3=Bare\n4=Lost\n5=Door\n[Tall]\nSight=1\n\
                [Short]\nSight=1\n[Bare]\nSight=1\n[Lost]\nSight=1\n[Door]\nGate=yes\n";
    let art_text = "[Tall]\nBuildup=TallMk\n[Short]\nBuildup=ShortMk\n[Bare]\nBuildup=BareMk\n\
                    [Lost]\nBuildup=LostMk\n[Door]\nBuildup=DoorMk\nGateStages=0\n";
    let layers = [crate::layers::Layer {
        role: crate::layers::Role::Base,
        file: "rules.ini".into(),
        doc: Document::parse(base.as_bytes(), Default::default(), &mut Vec::new()),
    }];
    let art = Document::parse(art_text.as_bytes(), Default::default(), &mut Vec::new());
    let outcome = crate::layers::apply(
        &layers,
        &art,
        "art.ini",
        Default::default(),
        &LayerQuirks::default(),
    );
    let with = |image: &str, frames: Option<i32>| TypeArt {
        image: image.as_bytes().to_vec(),
        building_sprites: BTreeMap::from([("buildup", b"x.shp".to_vec())]),
        buildup_frames: frames,
        ..TypeArt::default()
    };
    let arts = BTreeMap::from([
        ((Kind::Buildings, 0), with("Tall", Some(10))),
        ((Kind::Buildings, 1), with("Short", Some(3))),
        ((Kind::Buildings, 2), with("Bare", Some(1))),
        (
            (Kind::Buildings, 3),
            TypeArt {
                image: b"Lost".to_vec(),
                ..TypeArt::default()
            },
        ),
        ((Kind::Buildings, 4), with("Door", Some(10))),
    ]);
    let (node, w) = build(SimInputs {
        outcome: &outcome,
        art: &art,
        arts: Some(&arts),
        quirks: &LayerQuirks::default(),
        art_quirks: &ArtQuirks::default(),
        ini_quirks: &Default::default(),
        sim_quirks: &SimQuirks::default(),
    });
    let s: SimData = glasnost_rules::de::from_node(&node).unwrap();
    let b = &s.buildings;
    assert_eq!(b["Tall"].econ.buildup, Some(true));
    assert_eq!(b["Tall"].econ.buildup_frames, Some(10));
    assert_eq!(b["Short"].econ.buildup_frames, Some(3));
    assert!(b.get("Lost").is_none_or(|t| t.econ.buildup.is_none()));
    assert!(!warned(&w, "buildings Tall:"));
    assert!(warned(&w, "buildings Short: its build-up has 1 stage(s)"));
    assert!(warned(&w, "buildings Bare: its build-up has 0 stage(s)"));
    assert!(!warned(&w, "buildings Lost:"));
    assert!(warned(&w, "buildings Door: its build-up has 1 stage(s)"));
}

/// spec: S-0108 claim 5 and F1 (d_b = trunc(B × 900 / n) is positive when B × 900 ≥ n)
#[test]
fn buildup_delay_sign() {
    use super::econ::decimal_times_at_least;
    assert!(decimal_times_at_least("5e-2", 900, 1));
    assert!(decimal_times_at_least("5e-2", 900, 45));
    assert!(!decimal_times_at_least("5e-2", 900, 46));
    assert!(!decimal_times_at_least("0", 900, 1));
    assert!(!decimal_times_at_least("-1", 900, 1));
    assert!(decimal_times_at_least("1%", 900, 9));
    assert!(!decimal_times_at_least("1%", 900, 10));
    assert!(decimal_times_at_least("2", 900, 1800));
}

/// spec: S-0606 Edge cases (the importer warns when a tank bunker type's foundation is not 2 × 2; none for a 2 × 2 bunker or a non-bunker)
#[test]
fn bunker_foundation_warning() {
    let base = "[BuildingTypes]\n1=Pit\n2=Big\n3=Bare\n4=Shed\n\
                [Pit]\nBunker=yes\n[Big]\nBunker=yes\n[Bare]\nBunker=yes\n[Shed]\nX=1\n";
    let art = "[Pit]\nFoundation=2x2\n[Big]\nFoundation=3x2\n[Shed]\nFoundation=3x3\n";
    let (s, w) = sim(base, "", art);
    assert_eq!(s.buildings["Pit"].bunker, Some(true));
    assert!(!warned(&w, "buildings Pit is a tank bunker"));
    assert!(warned(
        &w,
        "buildings Big is a tank bunker with a 3x2 foundation"
    ));
    assert!(warned(
        &w,
        "buildings Bare is a tank bunker with a 1x1 foundation"
    ));
    assert!(!warned(&w, "buildings Shed"));
}

/// spec: S-0606 claim 20 and Edge cases (the importer warns when a type is both a tank bunker and a repair depot; not for either flag alone)
#[test]
fn bunker_depot_warning() {
    let base = "[BuildingTypes]\n1=Both\n2=Pit\n3=Depot\n\
                [Both]\nBunker=yes\nUnitRepair=yes\n[Pit]\nBunker=yes\n[Depot]\nUnitRepair=yes\n";
    let art = "[Both]\nFoundation=2x2\n[Pit]\nFoundation=2x2\n[Depot]\nFoundation=2x2\n";
    let (_, w) = sim(base, "", art);
    assert!(warned(
        &w,
        "buildings Both is both a tank bunker and a repair depot"
    ));
    assert!(!warned(&w, "buildings Pit is both"));
    assert!(!warned(&w, "buildings Depot is both"));
}

/// spec: S-0513 claim 29a (a held protection selector below 0 or above 15 warns once for each
/// such key, naming key and value; not reduced modulo 16; a later layer's valid value replaces an
/// earlier bad one, and an unreadable later value keeps it), S-0513 Import mapping
#[test]
fn protection_selector_outside_the_table_warns() {
    let count = |w: &[Warning], key: &str| w.iter().filter(|w| w.message.contains(key)).count();
    let base = "[AudioVisual]\nIronCurtainColor=16\nForceShieldColor=-1\n";
    let (_, w) = sim(base, "", "");
    assert_eq!(count(&w, "IronCurtainColor=16 names no position"), 1);
    assert_eq!(count(&w, "ForceShieldColor=-1 names no position"), 1);
    let at = w
        .iter()
        .find(|w| w.message.contains("IronCurtainColor"))
        .map(|w| (w.file.clone(), w.line));
    assert_eq!(at, Some(("rules.ini (test)".to_owned(), 2)));
    // After every layer: the map's valid value replaces the bad one.
    let (_, w) = sim(
        "[AudioVisual]\nIronCurtainColor=20\n",
        "[AudioVisual]\nIronCurtainColor=5\n",
        "",
    );
    assert!(!warned(&w, "IronCurtainColor"));
    // A later value with no hexadecimal digit keeps the held selector (S-0003 claim 3), and so
    // the warning.
    let (_, w) = sim(
        "[AudioVisual]\nIronCurtainColor=20\n",
        "[AudioVisual]\nIronCurtainColor=zzh\n",
        "",
    );
    assert_eq!(count(&w, "IronCurtainColor=20 names no position"), 1);
    // 0 … 15 and an absent selector do not warn.
    let (_, w) = sim(
        "[AudioVisual]\nIronCurtainColor=0\nForceShieldColor=15\n",
        "",
        "",
    );
    assert!(!warned(&w, "names no position"));
    let (_, w) = sim("", "", "");
    assert!(!warned(&w, "names no position"));
}

/// spec: S-0519 claim 26 (selector outside the table: after every rules layer a held laser-target
/// selector below 0 or above 15 gives no laser-target mask, and the importer warns once, naming the
/// key and its value; a departure, no switch; a later layer's out-of-range value does not keep the
/// earlier layer's), Edge cases (out-of-range laser-target selector), Import mapping
/// (`LaserTargetColor`)
#[test]
fn laser_target_selector_outside_the_table_warns() {
    let count = |w: &[Warning], key: &str| w.iter().filter(|w| w.message.contains(key)).count();
    for bad in ["16", "-1"] {
        let (_, w) = sim(&format!("[AudioVisual]\nLaserTargetColor={bad}\n"), "", "");
        let key = format!("LaserTargetColor={bad} names no position");
        assert_eq!(
            count(&w, &key),
            1,
            "{bad}: one warning naming the key and value"
        );
        let at = w
            .iter()
            .find(|w| w.message.contains("LaserTargetColor"))
            .map(|w| {
                (
                    w.file.clone(),
                    w.line,
                    w.message.contains("S-0519 claim 26"),
                )
            });
        assert_eq!(at, Some(("rules.ini (test)".to_owned(), 2, true)), "{bad}");
        // An earlier layer's valid selector is not kept: the map's bad value is held and warned.
        let (_, w) = sim(
            "[AudioVisual]\nLaserTargetColor=3\n",
            &format!("[AudioVisual]\nLaserTargetColor={bad}\n"),
            "",
        );
        assert_eq!(count(&w, &key), 1, "{bad} over an earlier valid layer");
    }
    // After every layer: the map's valid value replaces the bad one.
    let (_, w) = sim(
        "[AudioVisual]\nLaserTargetColor=16\n",
        "[AudioVisual]\nLaserTargetColor=5\n",
        "",
    );
    assert!(!warned(&w, "LaserTargetColor"));
    // A later value with no hexadecimal digit keeps the held selector (S-0003 claim 3), and so
    // the warning.
    let (_, w) = sim(
        "[AudioVisual]\nLaserTargetColor=-1\n",
        "[AudioVisual]\nLaserTargetColor=zzh\n",
        "",
    );
    assert_eq!(count(&w, "LaserTargetColor=-1 names no position"), 1);
    // 0 … 15 and an absent selector do not warn.
    for ok in ["0", "15"] {
        let (_, w) = sim(&format!("[AudioVisual]\nLaserTargetColor={ok}\n"), "", "");
        assert!(!warned(&w, "LaserTargetColor"), "{ok}");
    }
    let (_, w) = sim("", "", "");
    assert!(!warned(&w, "LaserTargetColor"));
}

/// The entries of a colour-list text under one setting of
/// `quirks.colour_list_item_triples`.
fn colours(text: &str, item_triples: bool) -> Vec<[i32; 3]> {
    colour_list(text.as_bytes(), item_triples).entries
}

/// spec: S-0202 claim 17 (the colour list read as comma-separated items in
/// threes, parentheses ordinary bytes; red without its first byte, blue
/// without its last; every row of the claim's table of malformed groups)
#[test]
fn colour_list_item_triples_table() {
    let table: &[(&str, &[[i32; 3]])] = &[
        ("(10,20)", &[]),
        ("(10,20),(30,40,50)", &[[10, 20, 0]]),
        ("(1,2,3,4)", &[[1, 2, 0]]),
        ("(1,2,3,4),(5,6,7)", &[[1, 2, 0], [0, 0, 0]]),
        ("(1,x,3)", &[[1, 0, 3]]),
        ("( ,2,3)", &[[0, 2, 3]]),
        ("(1,,3)", &[]),
        ("(1,2,3),(4,5", &[[1, 2, 3]]),
        ("(1,2,3),(4,5,67", &[[1, 2, 3], [4, 5, 6]]),
        ("( 7,+8,9z)", &[[7, 8, 9]]),
        ("(1,2,3), (4,5,6)", &[[1, 2, 3], [0, 5, 6]]),
        ("junk(1,2,3)", &[[0, 2, 3]]),
        ("(1,2,3)junk", &[[1, 2, 3]]),
        ("1,2,3", &[[0, 2, 0]]),
    ];
    for (text, want) in table {
        assert_eq!(colours(text, true), *want, "{text}");
    }
    // A clean list: one entry per triple, in order.
    assert_eq!(
        colours("(1,2,3),(4,5,6),(7,8,9)", true),
        [[1, 2, 3], [4, 5, 6], [7, 8, 9]]
    );
}

/// spec: S-0202 claim 17 (components: the decimal form of S-0003 claim 3
/// only, with claim 4's wrapping, reduced modulo 256 to the least
/// non-negative residue; R16's two discriminating texts)
#[test]
fn colour_list_components_decimal_modulo_256() {
    // Not the hexadecimal forms: `1Fh` reads 1 and `$20` reads 0.
    assert_eq!(colours("(1Fh,$20,-1)", true), [[1, 0, 255]]);
    // Wrapping to 32 bits, then modulo 256: neither limited to the 32-bit range nor clamped to 0 … 255.
    assert_eq!(colours("(300,-56,4294967340)", true), [[44, 200, 44]]);
    assert_eq!(colours("(256,-1,7)", true), [[0, 255, 7]]);
    // The same component reading under the off setting.
    assert_eq!(colours("(1Fh,$20,-1)", false), [[1, 0, 255]]);
    assert_eq!(colours("(300,-56,4294967340)", false), [[44, 200, 44]]);
}

/// spec: S-0202 claim 17 (the value cut to its first 511 bytes, trailing
/// whitespace of the cut removed: a cut ending in `(4,5,6 ` leaves the
/// item `6`, whose blue reads 0; the importer warns about the cut) and
/// Edge cases (off: the cut leaves an unclosed group, which gives nothing)
#[test]
fn colour_list_511_byte_cut() {
    // 63 clean triples of 8 bytes each fill 504 bytes; the next 7 bytes are `(4,5,6 `.
    let text = format!("{}(4,5,6 7)", "(1,2,3),".repeat(63));
    assert_eq!(&text.as_bytes()[504..511], b"(4,5,6 ");
    let on = colour_list(text.as_bytes(), true);
    assert_eq!(on.entries.len(), 64);
    assert_eq!(on.entries[63], [4, 5, 0]);
    assert!(on.unclean.iter().any(|w| w.contains("511-byte")));
    let off = colour_list(text.as_bytes(), false);
    assert_eq!(off.entries, vec![[1, 2, 3]; 63]);
    assert_eq!(
        off.unclean, on.unclean,
        "the warning is the same with either setting"
    );
    // A clean list of exactly 511 bytes is not cut and does not warn.
    let exact = format!("{}(4,5,6)", "(1,2,3),".repeat(63));
    assert_eq!(exact.len(), 511);
    let read = colour_list(exact.as_bytes(), true);
    assert_eq!(read.entries.len(), 64);
    assert_eq!(read.entries[63], [4, 5, 6]);
    assert!(read.unclean.is_empty(), "{:?}", read.unclean);
}

/// spec: S-0202 Edge cases (quirks.colour_list_item_triples off: the
/// parenthesis-aware reading; a group from an opening parenthesis to the
/// first closing one; a group with another opening parenthesis inside
/// gives nothing; text outside groups and an unclosed final group give
/// nothing; empty parts kept, missing or digitless parts 0, parts after the
/// third ignored; on a clean list the two readings agree)
#[test]
fn colour_list_parenthesis_aware_reading() {
    let table: &[(&str, &[[i32; 3]])] = &[
        ("(10,20)", &[[10, 20, 0]]),
        ("(10,20),(30,40,50)", &[[10, 20, 0], [30, 40, 50]]),
        ("(1,2,3,4)", &[[1, 2, 3]]),
        ("(1,2,3,4),(5,6,7)", &[[1, 2, 3], [5, 6, 7]]),
        ("(1,x,3)", &[[1, 0, 3]]),
        ("( ,2,3)", &[[0, 2, 3]]),
        ("(1,,3)", &[[1, 0, 3]]),
        ("(1,2,3),(4,5", &[[1, 2, 3]]),
        ("(1,2,3),(4,5,67", &[[1, 2, 3]]),
        ("( 7,+8,9z)", &[[7, 8, 9]]),
        ("(1,2,3), (4,5,6)", &[[1, 2, 3], [4, 5, 6]]),
        ("junk(1,2,3)", &[[1, 2, 3]]),
        ("(1,2,3)junk", &[[1, 2, 3]]),
        ("1,2,3", &[]),
        ("((1,2,3))", &[]),
        ("(1,(2,3)", &[]),
        ("(1,(2,3),(4,5,6)", &[[4, 5, 6]]),
        (")(1,2,3)", &[[1, 2, 3]]),
        ("(1,2,00,4)", &[[1, 2, 0]]),
    ];
    for (text, want) in table {
        assert_eq!(colours(text, false), *want, "{text}");
    }
    for clean in ["(1,2,3)", "(1,2,3),(4,5,6)", "(1, 2, 3),(4, 5 ,6)"] {
        assert_eq!(colours(clean, false), colours(clean, true), "{clean}");
    }
}

/// spec: S-0202 claim 17 (the importer warning, with either setting: (a)
/// the two readings differ, (b) a component without a digit or with other
/// bytes after its digits, (c) bytes outside groups, an unclosed group
/// included, (d) a malformed group or a group of other than three parts;
/// `(1,2,00,4)` warns under (d) alone; a clean list does not warn)
#[test]
fn colour_list_unclean_warning() {
    let reasons = |text: &str| {
        let on = colour_list(text.as_bytes(), true).unclean;
        assert_eq!(on, colour_list(text.as_bytes(), false).unclean, "{text}");
        on
    };
    for clean in [
        "(1,2,3)",
        "(1,2,3),(4,5,6)",
        "(1, 2, 3),(4, 5 ,6)",
        "(-1,+2,300)",
    ] {
        assert!(reasons(clean).is_empty(), "{clean}: {:?}", reasons(clean));
    }
    let has = |text: &str, what: &str| reasons(text).iter().any(|r| r.contains(what));
    assert!(has("(1,2,3), (4,5,6)", "readings differ"));
    assert_eq!(
        reasons("(1,x,3)"),
        ["a component has no digit or other bytes after its digits"]
    );
    assert!(has("( 7,+8,9z)", "no digit or other bytes"));
    assert_eq!(
        reasons("(1,2,3),)"),
        ["bytes lie outside the parenthesised groups"]
    );
    assert!(has("(1,2,3),(4,5", "outside the parenthesised groups"));
    assert!(has("junk(1,2,3)", "outside the parenthesised groups"));
    assert_eq!(
        reasons("(1,2,00,4)"),
        ["a group is malformed or has other than three components"]
    );
    assert!(has("((1,2,3))", "malformed"));
    assert!(has("(10,20)", "malformed"));
}

/// spec: S-0202 claim 17, Edge cases and Import mapping (ColorList read by
/// quirks.colour_list_item_triples; a reading with no entry is an empty
/// list, which claim 15's colour draw does not take; the importer warns
/// with either setting and the warning does not change the result),
/// S-0616 claim 29 (a spark type with fewer than two entries warns)
#[test]
fn colour_list_switch_in_the_import() {
    let base = "[Particles]\n0=Pair\n1=Shift\n2=Clean\n\
                [Pair]\nBehavesLike=Smoke\nColorList=(200,100)\nStartColor1=1,2,3\n\
                [Shift]\nBehavesLike=Spark\nColorList=(200,100),(50,150,250)\n\
                [Clean]\nBehavesLike=Spark\nColorList=(1,2,3),(4,5,6)\n";
    let (s, w) = sim(base, "", "");
    let p = &s.particles;
    assert_eq!(p["Pair"].color_count, None, "two items: no entry");
    assert_eq!(p["Pair"].color_list, None);
    assert_eq!(p["Shift"].color_list, Some(vec![[200, 100, 0]]));
    assert_eq!(p["Clean"].color_list, Some(vec![[1, 2, 3], [4, 5, 6]]));
    assert!(warned(&w, "particle Pair: ColorList is not a clean list"));
    assert!(warned(&w, "particle Shift: ColorList is not a clean list"));
    assert!(!warned(&w, "particle Clean: ColorList"));
    assert!(warned(
        &w,
        "particle Shift: a spark or railgun type with 1 colour-list entries"
    ));

    let options = ImportOptions {
        sim: SimQuirks {
            colour_list_item_triples: false,
            ..SimQuirks::default()
        },
        ..ImportOptions::default()
    };
    let (s, w) = sim_with(base, "", "", &options);
    let p = &s.particles;
    assert_eq!(p["Pair"].color_count, Some(1));
    assert_eq!(p["Pair"].color_list, Some(vec![[200, 100, 0]]));
    assert_eq!(
        p["Shift"].color_list,
        Some(vec![[200, 100, 0], [50, 150, 250]])
    );
    assert_eq!(p["Clean"].color_list, Some(vec![[1, 2, 3], [4, 5, 6]]));
    assert!(warned(&w, "particle Pair: ColorList is not a clean list"));
    assert!(warned(&w, "particle Shift: ColorList is not a clean list"));
    assert!(!warned(&w, "particle Clean: ColorList"));
}

/// spec: S-0215 Import mapping (the infantry type whose identifier matches the fixed name without regard to case carries the named area-fire deployer flag; no other type does) and Terms (#232)
#[test]
fn named_area_fire_deployer_flag() {
    let base = "[InfantryTypes]\n1=Walker\n2=deso\n[Walker]\nX=1\n[deso]\nX=1\n";
    let (s, _) = sim(base, "", "");
    assert_eq!(s.infantry["deso"].named_area_fire_deployer, Some(true));
    assert_eq!(s.infantry["Walker"].named_area_fire_deployer, None);
    // A vehicle type of that name is not singled out.
    let (s, _) = sim("[VehicleTypes]\n1=DESO\n[DESO]\nX=1\n", "", "");
    assert_eq!(s.vehicles["DESO"].named_area_fire_deployer, None);
}

/// design: sim (#153) (the importer warns for an edge-scroll multiplier outside S-0101 F9's range and keeps it as read); spec: S-0101 F9 (finite non-negative μ whose magnitude trunc₀(rz(448 × μ)) fits a signed 32-bit integer)
#[test]
fn a_scroll_multiplier_outside_f9s_range_warns() {
    let run = |v: &str| sim(&format!("[AudioVisual]\nScrollMultiplier={v}\n"), "", "");
    let negative = "is negative: S-0101 F9";
    let wide = "does not fit a signed 32-bit integer";
    // 448 × 4793490 = 2147483520 fits; 448 × 4793491 = 2147483968 does not.
    for v in ["1", "0", "-0", "50%", "4793490"] {
        let (_, w) = run(v);
        assert!(!warned(&w, negative) && !warned(&w, wide), "{v}: {w:#?}");
    }
    for v in ["-1", "-0.5"] {
        let (s, w) = run(v);
        assert!(warned(&w, negative), "{v}: {w:#?}");
        assert!(s.general.scroll_multiplier.is_some());
    }
    for v in ["4793491", "1e30"] {
        let (s, w) = run(v);
        assert!(warned(&w, wide), "{v}: {w:#?}");
        assert!(s.general.scroll_multiplier.is_some());
    }
}

/// design: perf (#569); spec: S-0003 claim 14 (type names compare with ASCII case folding), S-0004 claim 8 (a second type of the same stored name keeps its own key): the builder's name index finds the same type key as a scan of the registry, the first type of a name winning
#[test]
fn the_type_key_index_finds_what_a_scan_finds() {
    let rec = |name: &str| TypeRec {
        name: name.as_bytes().to_vec(),
        created_in: 0,
        how: crate::layers::How::List,
        reads: Vec::new(),
        keys: BTreeMap::new(),
        side: None,
    };
    let reg: Vec<TypeRec> = [
        "Alpha", "ALPHA", "beta", "Gamma", "alpha", "BETA", "Delta~1", "Delta",
    ]
    .into_iter()
    .map(rec)
    .collect();
    let scan = |name: &[u8]| {
        let i = reg
            .iter()
            .position(|t| value::type_name_eq(&t.name, name))?;
        type_keys(&reg).get(i).cloned()
    };
    let index = KindKeys::new(&reg);
    for probe in [
        "alpha", "ALPHA", "Alpha", "aLpHa", "beta", "Beta", "BETA", "gamma", "GAMMA", "delta~1",
        "DELTA", "Epsilon", "", "alph", "alphaa",
    ] {
        let found = index.index(probe.as_bytes()).map(|i| index.keys[i].clone());
        assert_eq!(found, scan(probe.as_bytes()), "{probe}");
    }
    // The first type of a name wins, whatever its case.
    assert_eq!(index.index(b"ALPHA"), Some(0));
    assert_eq!(index.index(b"Beta"), Some(2));
}
