//! Bounded canonical deserializers for [`super::State`] (#634).
//!
//! Never trust size hints from untrusted save or snapshot bytes: verify every
//! bound before allocating, and enforce strictly ascending key order on maps.

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserializer;
use serde::de::{Error, MapAccess, SeqAccess, Visitor};

use super::{Key, MAX_CHOICE_OPTIONS, MAX_KEY_BYTES, MAX_LABEL_BYTES, MAX_TOTAL_RECORDS, Record};

fn bounded_str<'de, D: Deserializer<'de>, const MAX: usize>(d: D) -> Result<String, D::Error> {
    struct StrVisitor<const N: usize>;

    impl<const N: usize> Visitor<'_> for StrVisitor<N> {
        type Value = String;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a string of at most {N} bytes")
        }

        fn visit_str<E: Error>(self, v: &str) -> Result<Self::Value, E> {
            if v.len() > N {
                return Err(E::custom("oversized mod HUD string"));
            }
            Ok(v.to_owned())
        }

        fn visit_string<E: Error>(self, v: String) -> Result<Self::Value, E> {
            if v.len() > N {
                return Err(E::custom("oversized mod HUD string"));
            }
            Ok(v)
        }
    }

    d.deserialize_str(StrVisitor::<MAX>)
}

pub(super) fn bounded_key<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    bounded_str::<D, MAX_KEY_BYTES>(d)
}

pub(super) fn bounded_label<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    bounded_str::<D, MAX_LABEL_BYTES>(d)
}

pub(super) fn bounded_options<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    struct OptionsVisitor;

    impl<'de> Visitor<'de> for OptionsVisitor {
        type Value = Vec<u8>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "at most {MAX_CHOICE_OPTIONS} choice option indices")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            if seq.size_hint().is_some_and(|n| n > MAX_CHOICE_OPTIONS) {
                return Err(A::Error::custom("oversized mod HUD choice option list"));
            }
            let mut out = Vec::new();
            while let Some(v) = seq.next_element::<u8>()? {
                if out.len() == MAX_CHOICE_OPTIONS {
                    return Err(A::Error::custom("oversized mod HUD choice option list"));
                }
                out.push(v);
            }
            Ok(out)
        }
    }

    d.deserialize_seq(OptionsVisitor)
}

pub(super) fn ordered_records<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<Key, Record>, D::Error> {
    struct RecordsVisitor;

    impl<'de> Visitor<'de> for RecordsVisitor {
        type Value = BTreeMap<Key, Record>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "at most {MAX_TOTAL_RECORDS} strictly ordered HUD records"
            )
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            if map.size_hint().is_some_and(|n| n > MAX_TOTAL_RECORDS) {
                return Err(A::Error::custom("oversized mod HUD record map"));
            }
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key::<Key>()? {
                if out.len() == MAX_TOTAL_RECORDS
                    || out.last_key_value().is_some_and(|(prev, _)| prev >= &key)
                {
                    return Err(A::Error::custom("invalid mod HUD map order or length"));
                }
                let value = map.next_value::<Record>()?;
                out.insert(key, value);
            }
            Ok(out)
        }
    }

    d.deserialize_map(RecordsVisitor)
}
