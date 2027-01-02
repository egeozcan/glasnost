//! #629. Named journals migrate independently of the binary save layout.
//! In postcard, a replay can be followed immediately by gameplay state.
//! Only the replay version may decide how many fields to read.

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{FORMAT_VERSION, GameSetup, HouseId, ModOptions, Order, Replay};
use crate::mission::MissionKey;

// nocite: design: bit 28 belongs to Replay and the enclosing AI Game, never World
const OPTIONS_BIT: u32 = 1 << 28;
// nocite: design #631 bit 27 belongs to Replay and the enclosing AI Game, never World
const MISSION_BIT: u32 = 1 << 27;
// nocite: design #631 combined mask of supported binary replay extension flags
const REPLAY_FLAG_MASK: u32 = OPTIONS_BIT | MISSION_BIT;

/// Whether a raw postcard replay header names a supported layout.
pub fn accepted_replay_version(version: u32) -> bool {
    version & !REPLAY_FLAG_MASK == FORMAT_VERSION
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Replay", deny_unknown_fields)]
struct NamedReplay {
    version: u32,
    rules_hash: String,
    map: String,
    setup: GameSetup,
    orders: Vec<(i32, HouseId, Order)>,
    ticks: i32,
    #[serde(default, skip_serializing_if = "ModOptions::is_empty")]
    mod_options: ModOptions,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "de_present_mission"
    )]
    mission: Option<MissionKey>,
}

fn de_present_mission<'de, D: Deserializer<'de>>(d: D) -> Result<Option<MissionKey>, D::Error> {
    MissionKey::deserialize(d).map(Some)
}

impl Serialize for Replay {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            return NamedReplay::serialize(self, serializer);
        }
        // Postcard tuples add no framing. Keep the six legacy fields in
        // order and borrow the journal even when writing an extended save.
        let body = (
            &self.rules_hash,
            &self.map,
            &self.setup,
            &self.orders,
            self.ticks,
        );
        match (!self.mod_options.is_empty(), self.mission.as_ref()) {
            (false, None) => (self.version, body).serialize(serializer),
            (true, None) => {
                (self.version | OPTIONS_BIT, (body, &self.mod_options)).serialize(serializer)
            }
            (false, Some(mission)) => {
                (self.version | MISSION_BIT, (body, mission)).serialize(serializer)
            }
            (true, Some(mission)) => (
                self.version | OPTIONS_BIT | MISSION_BIT,
                (body, &self.mod_options, mission),
            )
                .serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Replay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            let journal = NamedReplay::deserialize(deserializer)?;
            if journal.version & REPLAY_FLAG_MASK != 0 {
                return Err(D::Error::custom("binary extension marker in named replay"));
            }
            if let Some(ref key) = journal.mission {
                key.validate().map_err(D::Error::custom)?;
            }
            return Ok(journal);
        }
        // nocite: design: (version, version-specific body)
        deserializer.deserialize_tuple(2, BinaryReplay)
    }
}

struct BinaryReplay;

impl<'de> Visitor<'de> for BinaryReplay {
    type Value = Replay;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a supported binary replay")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Replay, A::Error> {
        let version = seq
            .next_element()?
            .ok_or_else(|| A::Error::missing_field("version"))?;
        if !accepted_replay_version(version) {
            return Err(A::Error::custom(format!("replay format version {version}")));
        }
        type Body = (String, String, GameSetup, Vec<(i32, HouseId, Order)>, i32);
        let missing = || A::Error::custom("missing replay data");
        let has_options = version & OPTIONS_BIT != 0;
        let has_mission = version & MISSION_BIT != 0;
        let ((rules_hash, map, setup, orders, ticks), mod_options, mission) =
            match (has_options, has_mission) {
                (false, false) => (
                    seq.next_element::<Body>()?.ok_or_else(missing)?,
                    ModOptions::default(),
                    None,
                ),
                (true, false) => {
                    let (body, options) = seq
                        .next_element::<(Body, ModOptions)>()?
                        .ok_or_else(missing)?;
                    if options.is_empty() {
                        return Err(A::Error::custom("empty replay options extension"));
                    }
                    (body, options, None)
                }
                (false, true) => {
                    let (body, key) = seq
                        .next_element::<(Body, MissionKey)>()?
                        .ok_or_else(missing)?;
                    key.validate().map_err(A::Error::custom)?;
                    (body, ModOptions::default(), Some(key))
                }
                (true, true) => {
                    let (body, options, key) = seq
                        .next_element::<(Body, ModOptions, MissionKey)>()?
                        .ok_or_else(missing)?;
                    if options.is_empty() {
                        return Err(A::Error::custom("empty replay options extension"));
                    }
                    key.validate().map_err(A::Error::custom)?;
                    (body, options, Some(key))
                }
            };
        Ok(Replay {
            version: FORMAT_VERSION,
            rules_hash,
            map,
            setup,
            orders,
            ticks,
            mod_options,
            mission,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_options::{Entry, Value};
    use crate::testkit;

    fn entries() -> Vec<Entry> {
        [
            ("count", Value::Int(-3)),
            ("enabled", Value::Bool(false)),
            ("weather", Value::Enum("dry".into())),
        ]
        .map(|(key, value)| Entry {
            mod_id: "waves".into(),
            key: key.into(),
            value,
        })
        .into()
    }

    // The pre-#629 writer, independent of Replay::serialize.
    fn legacy_body(r: &Replay, version: u32) -> Vec<u8> {
        postcard::to_allocvec(&(version, &r.rules_hash, &r.map, &r.setup, &r.orders, r.ticks))
            .unwrap()
    }

    #[test]
    fn replay_bytes_and_nested_tail_are_exact_with_and_without_options() {
        let mut r = testkit::scripted_replay(5, 120);
        let mut expected = legacy_body(&r, FORMAT_VERSION);
        for extended in [false, true] {
            if extended {
                r.mod_options = ModOptions::new(entries()).unwrap();
                expected = legacy_body(&r, FORMAT_VERSION | (1 << 28));
                expected.extend(postcard::to_allocvec(&entries()).unwrap());
                // A plain rules hash cannot authorize ignoring mod inputs.
                assert!(
                    r.run(
                        testkit::rules(),
                        &testkit::map(),
                        testkit::catalogue(),
                        |_| panic!("unexpected tick")
                    )
                    .is_err()
                );
            }
            assert_eq!(r.to_bytes(), expected);
            assert_eq!(Replay::from_bytes(&expected).unwrap(), r);
            let tail = [1, 0, 3];
            expected.extend(tail);
            assert!(Replay::from_bytes(&expected).is_err());
            let (decoded, rest) = postcard::take_from_bytes::<Replay>(&expected).unwrap();
            assert_eq!(decoded, r);
            assert_eq!(rest, tail);
        }
    }

    #[test]
    fn invalid_binary_versions_and_option_extensions_are_refused() {
        let r = testkit::scripted_replay(5, 120);
        let flagged = FORMAT_VERSION | OPTIONS_BIT;
        for version in [
            FORMAT_VERSION - 1,
            FORMAT_VERSION | (1 << 29),
            flagged | (1 << 31),
        ] {
            assert!(!accepted_replay_version(version));
            assert!(Replay::from_bytes(&legacy_body(&r, version)).is_err());
        }
        let prefix = legacy_body(&r, flagged);
        let suffix = postcard::to_allocvec(&entries()).unwrap();
        for n in 0..suffix.len() {
            assert!(Replay::from_bytes(&[prefix.as_slice(), &suffix[..n]].concat()).is_err());
        }
        let mut unordered = entries();
        unordered.reverse();
        let mut repeated = entries();
        repeated.push(repeated[0].clone());
        for malformed in [vec![], unordered, repeated] {
            let bytes = postcard::to_extend(&malformed, prefix.clone()).unwrap();
            assert!(Replay::from_bytes(&bytes).is_err());
        }
        let unmarked = postcard::to_extend(&entries(), r.to_bytes()).unwrap();
        assert!(Replay::from_bytes(&unmarked).is_err());
    }

    #[test]
    fn named_journals_default_only_an_absent_option_field() {
        // Use the existing integer-only JSON reader in the rules crate.
        let read = |version: u32, extra: &str| {
            let json = format!(
                r#"{{
                "version":{version},"rules_hash":"sample","map":"sample",
                "setup":{{"seed":5,"game_speed":4,"houses":[],"alliances":[],
                         "sandbox":true,"unit_count":0,"bases":false}},
                "orders":[],"ticks":0{extra}
            }}"#
            );
            glasnost_rules::de::from_node::<Replay>(&glasnost_rules::jsonc::parse(&json).unwrap())
        };
        let old = read(227, "").unwrap();
        assert_eq!(old.version, 227);
        assert!(old.mod_options.is_empty());
        let extra = r#","mod_options":[
           {"mod_id":"waves","key":"count","value":{"Int":-3}},
           {"mod_id":"waves","key":"enabled","value":{"Bool":false}},
           {"mod_id":"waves","key":"weather","value":{"Enum":"dry"}}
        ]"#;
        assert_eq!(
            read(FORMAT_VERSION, extra).unwrap().mod_options.as_slice(),
            entries()
        );
        assert!(read(FORMAT_VERSION | OPTIONS_BIT, extra).is_err());
        assert!(read(FORMAT_VERSION | MISSION_BIT, extra).is_err());
        assert!(read(FORMAT_VERSION, r#","mod_options":null"#).is_err());
        assert!(read(FORMAT_VERSION, r#","mission":null"#).is_err());
        assert!(read(FORMAT_VERSION, &extra.replace("weather", "count")).is_err());
    }

    fn sample_mission() -> MissionKey {
        MissionKey {
            owner_id: "campaign-pack".into(),
            owner_version: "1.2.0".into(),
            owner_zip_sha256: [0x33; 32],
            mission_id: "harbor_1".into(),
            map_name: "Harbor".into(),
            map_sha256: [0x44; 32],
            shared_inputs_digest: crate::mission::shared_inputs_digest(&[[0x33; 32]]),
        }
    }

    #[test]
    fn mission_replay_binary_and_json_round_trip_and_refusals() {
        let key = sample_mission();
        for with_options in [false, true] {
            let mut r = testkit::scripted_replay(5, 120);
            if with_options {
                r.mod_options = ModOptions::new(entries()).unwrap();
            }
            r.mission = Some(key.clone());

            // Simulation-only Replay::run must refuse mission replays.
            assert!(
                r.run(
                    testkit::rules(),
                    &testkit::map(),
                    testkit::catalogue(),
                    |_| panic!("unexpected tick")
                )
                .is_err()
            );

            let flags = MISSION_BIT | if with_options { OPTIONS_BIT } else { 0 };
            let mut expected = legacy_body(&r, FORMAT_VERSION | flags);
            if with_options {
                expected.extend(postcard::to_allocvec(&entries()).unwrap());
            }
            expected.extend(postcard::to_allocvec(&key).unwrap());

            assert_eq!(r.to_bytes(), expected);
            assert_eq!(Replay::from_bytes(&expected).unwrap(), r);

            // Truncated mission suffix must fail.
            for n in 1..=10 {
                assert!(Replay::from_bytes(&expected[..expected.len() - n]).is_err());
            }

            // Trailing bytes fail Replay::from_bytes, while take_from_bytes preserves tail.
            let tail = [9, 8, 7];
            let mut with_tail = expected.clone();
            with_tail.extend(tail);
            assert!(Replay::from_bytes(&with_tail).is_err());
            let (decoded, rest) = postcard::take_from_bytes::<Replay>(&with_tail).unwrap();
            assert_eq!(decoded, r);
            assert_eq!(rest, tail);
        }

        // Invalid MissionKey in binary stream must be rejected.
        let r = testkit::scripted_replay(5, 120);
        let mut bad_key = key.clone();
        bad_key.mission_id = "BAD".into();
        let mut bad_bytes = legacy_body(&r, FORMAT_VERSION | MISSION_BIT);
        bad_bytes.extend(postcard::to_allocvec(&bad_key).unwrap());
        assert!(Replay::from_bytes(&bad_bytes).is_err());

        // Unsupported bit 26 must be rejected.
        assert!(!accepted_replay_version(FORMAT_VERSION | (1 << 26)));

        // Named JSON mission round-trip and flag rejection.
        let zeros = format!("[{}]", vec!["0"; 32].join(","));
        let mission_json = format!(
            r#","mission":{{"owner_id":"campaign-pack","owner_version":"1.2.0","owner_zip_sha256":{zeros},"mission_id":"harbor_1","map_name":"Harbor","map_sha256":{zeros},"shared_inputs_digest":{zeros}}}"#
        );
        let json = format!(
            r#"{{"version":{FORMAT_VERSION},"rules_hash":"sample","map":"Harbor","setup":{{"seed":5,"game_speed":4,"houses":[],"alliances":[],"sandbox":true,"unit_count":0,"bases":false}},"orders":[],"ticks":0{mission_json}}}"#
        );
        let parsed: Replay =
            glasnost_rules::de::from_node(&glasnost_rules::jsonc::parse(&json).unwrap()).unwrap();
        assert_eq!(parsed.mission.as_ref().unwrap().mission_id, "harbor_1");

        // Explicit `"mission": null` must be rejected in named JSON replays.
        let null_mission_json = format!(
            r#"{{"version":{FORMAT_VERSION},"rules_hash":"sample","map":"Harbor","setup":{{"seed":5,"game_speed":4,"houses":[],"alliances":[],"sandbox":true,"unit_count":0,"bases":false}},"orders":[],"ticks":0,"mission":null}}"#
        );
        assert!(
            glasnost_rules::de::from_node::<Replay>(
                &glasnost_rules::jsonc::parse(&null_mission_json).unwrap()
            )
            .is_err()
        );
    }
}
