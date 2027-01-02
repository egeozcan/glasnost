//! #629. Named journals migrate independently of the binary save layout.
//! In postcard, a replay can be followed immediately by gameplay state.
//! Only the replay version may decide how many fields to read.

use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{FORMAT_VERSION, GameSetup, HouseId, ModOptions, Order, Replay};

// nocite: design: bit 28 belongs to Replay and the enclosing AI Game, never World
const OPTIONS_BIT: u32 = 1 << 28;

/// Whether a raw postcard replay header names a supported layout.
pub fn accepted_replay_version(version: u32) -> bool {
    version & !OPTIONS_BIT == FORMAT_VERSION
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
        if self.mod_options.is_empty() {
            (self.version, body).serialize(serializer)
        } else {
            (self.version | OPTIONS_BIT, (body, &self.mod_options)).serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for Replay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            let journal = NamedReplay::deserialize(deserializer)?;
            if journal.version & OPTIONS_BIT != 0 {
                return Err(D::Error::custom("binary options marker in named replay"));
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
        let ((rules_hash, map, setup, orders, ticks), mod_options) = if version & OPTIONS_BIT != 0 {
            let (body, options) = seq
                .next_element::<(Body, ModOptions)>()?
                .ok_or_else(missing)?;
            if options.is_empty() {
                return Err(A::Error::custom("empty replay options extension"));
            }
            (body, options)
        } else {
            (
                seq.next_element::<Body>()?.ok_or_else(missing)?,
                ModOptions::default(),
            )
        };
        Ok(Replay {
            version: FORMAT_VERSION,
            rules_hash,
            map,
            setup,
            orders,
            ticks,
            mod_options,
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
        assert!(read(FORMAT_VERSION, r#","mod_options":null"#).is_err());
        assert!(read(FORMAT_VERSION, &extra.replace("weather", "count")).is_err());
    }
}
