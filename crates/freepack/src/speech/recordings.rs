//! Dry Inworld TTS performances from fal.ai. Each unit has one lossless
//! recording with sample-accurate cues. The game itself needs no FLAC decoder.

use crate::audio::RATE;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::OnceLock;

struct Recording {
    samples: Vec<i16>,
    lines: BTreeMap<String, Range<usize>>,
}

impl Recording {
    fn decode(unit: &str, bytes: &[u8]) -> Self {
        let mut reader = claxon::FlacReader::new(bytes).expect("unit voice recording");
        let info = reader.streaminfo();
        assert_eq!(
            (info.channels, info.bits_per_sample, info.sample_rate),
            (1, 16, RATE as u32)
        );
        assert_eq!(reader.get_tag("title").next(), Some(unit));
        let samples: Vec<i16> = reader
            .samples()
            .map(|s| s.expect("unit voice sample") as i16)
            .collect();
        let mut lines = BTreeMap::new();
        for (_, cue) in reader.tags().filter(|(k, _)| k.starts_with("CUE_")) {
            // CUE_<action>_<take> holds the first sample, count and script.
            // Key by the words so a reordered list cannot play the wrong line.
            let mut fields = cue.splitn(3, ' ');
            let start: usize = fields.next().unwrap().parse().expect("cue offset");
            let len: usize = fields.next().unwrap().parse().expect("cue length");
            let words = fields.next().expect("cue words");
            assert!(len > 0 && start + len <= samples.len(), "{unit}: {words}");
            let old = lines.insert(words.to_owned(), start..start + len);
            assert!(old.is_none(), "duplicate line for {unit}: {words}");
        }
        Self { samples, lines }
    }
}

/// Decode each unit once, even when the pack renders its lines in parallel.
pub(super) fn take(unit: &str, words: &str) -> Option<&'static [i16]> {
    macro_rules! cast {
        ($($id:literal),+ $(,)?) => {
            match unit {
                $($id => {
                    static VOICE: OnceLock<Recording> = OnceLock::new();
                    VOICE.get_or_init(|| Recording::decode(
                        $id, include_bytes!(concat!("../../voices/", $id, ".flac"))
                    ))
                },)+
                _ => return None,
            }
        };
    }
    let voice = cast!(
        // Meridian Compact
        "MEWARD", "MEARC", "MEWRIGHT", "MEAEGIS", "MEAUREL", "MEFOUND", "MEGLEAN", "MESKIFF",
        "MEHALO", "MEVIGIL", "MELENS", "MEBARGE", "MEKEEL", "MESPIRE", "MESWIFT", "MEKITE",
        // Kiln Combine
        "KISTOKE", "KIBOIL", "KIFITTER", "KIBURN", "KIFOREM", "KIWORKS", "KIHAUL", "KIRIVET",
        "KIANVIL", "KIRATTLE", "KITHUMP", "KICRATE", "KIGYRO", "KITUG", "KIDREAD", "KIBOMB",
        // Verdant Choir
        "VCACOLY", "VCSPIT", "VCGRAFT", "VCCANTOR", "VCMOTHER", "VCGRAZE", "VCBEETLE", "VCBEHEM",
        "VCTHORN", "VCSNAIL", "VCLOUSE", "VCWASP", "VCEEL", "VCKRAKEN", "VCMOTH",
    );
    let range = voice.lines.get(words)?;
    Some(&voice.samples[range.clone()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spoken_response_has_a_recording() {
        for reply in crate::text::responses() {
            for &words in reply.lines {
                let clip = take(reply.unit, words);
                // The Hound growls and huffs instead of speaking.
                if reply.unit == "VCHOUND" {
                    assert!(clip.is_none());
                } else {
                    let samples = clip.unwrap_or_else(|| panic!("{}: {words}", reply.unit));
                    assert!(!samples.is_empty() && samples.len() < crate::audio::RATE as usize);
                }
            }
        }
    }
}
