//! Audio: sound effects, voices and announcements (M5b), music (M8), and the asset
//! viewer's previews (M1).
//!
//! The pipeline, front to back:
//!
//! 1. [`bank::SoundBank`]: samples by name, decoded from the player's files
//!    (IDX/BAG banks, AUD, plain PCM WAVE) through `glasnost-fmt` and
//!    `glasnost-vfs`; [`bank::discover`] builds one from the mounted
//!    archives.
//! 2. [`catalog::SoundCatalog`]: the sound entries of `[SoundList]`
//!    (S-0701 claims 1 to 4); [`speech::SpeechCatalog`]: the announcement
//!    entries of `[DialogList]` (S-0701 claim 26).
//! 3. [`names::SoundNames`]: the rules data's sound names by role, from the
//!    keys the specs' Import mappings give.
//! 4. [`mixer::Mixer`]: the pure-Rust, integer software mixer of S-0701
//!    (placement, F2 to F4 levels and balance, per-entry limits, the 16
//!    channels and their victims, audio passes, the announcement voice),
//!    rendered offline in tests.
//! 5. [`output::Output`]: streams the mix to a device: WebAudio on wasm32,
//!    the default output device through cpal natively with feature
//!    `device` (through the lock-free [`ring::Ring`]), or nothing.
//! 6. [`music::Music`]: the music database's track list and the
//!    next-track rule of S-0703, streaming the picked track to the mixer's
//!    music voice.
//! 7. [`Audio`]: what the game client calls every frame
//!    ([`Audio::tick`], [`Audio::selected`], [`Audio::ordered`],
//!    [`Audio::key`], [`Audio::cue`], [`Audio::set_view`],
//!    [`Audio::frame`] or, for the stand-stills of [`stand::Stand`],
//!    [`Audio::frame_in`], [`Audio::resume`]).
//!
//! Sound never feeds back into the simulation. Every interim rule is listed
//! in docs/development.md, "Audio (M5b)".

pub mod bank;
pub mod catalog;
#[cfg(all(not(target_arch = "wasm32"), feature = "device"))]
pub mod device;
pub mod events;
pub mod mixer;
pub mod music;
pub mod music_files;
pub mod names;
pub mod output;
mod preview;
pub mod ring;
pub mod speech;
pub mod stand;
#[cfg(target_arch = "wasm32")]
pub mod web;

pub use events::{Audio, UiCue};
pub use mixer::{CueBus, View, Where};
pub use names::{Announcement, SoundNames};
pub use preview::{Player, wav_bytes};
pub use stand::Stand;

/// Stack buffer capacity for ASCII uppercasing; longer or non-ASCII names fall
/// back to heap allocation.
const ASCII_UPPER_STACK_LEN: usize = 64;

/// Calls `f` with the ASCII-uppercased form of `s`, avoiding heap allocation
/// when `s` contains no ASCII lowercase letters or fits in the
/// `ASCII_UPPER_STACK_LEN`-byte ASCII stack buffer.
pub(crate) fn with_ascii_upper<R>(s: &str, f: impl FnOnce(&str) -> R) -> R {
    let bytes = s.as_bytes();
    if !bytes.iter().any(u8::is_ascii_lowercase) {
        return f(s);
    }
    if bytes.len() <= ASCII_UPPER_STACK_LEN && bytes.is_ascii() {
        let mut buf = [0u8; ASCII_UPPER_STACK_LEN];
        for (dst, &b) in buf.iter_mut().zip(bytes) {
            *dst = b.to_ascii_uppercase();
        }
        let upper = std::str::from_utf8(&buf[..bytes.len()]).expect("ASCII is valid UTF-8");
        f(upper)
    } else {
        f(&s.to_ascii_uppercase())
    }
}
