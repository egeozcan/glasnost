# Unit voice recordings

The 47 FLAC files hold 657 spoken replies from the [unit script](../src/text.rs). We generated each line with a built-in English voice of [Inworld TTS-1.5 Max on fal.ai](https://fal.ai/models/fal-ai/inworld-tts/api), using the same preset for every line of a given unit. No reference voices or game recordings were used. The Hound, combat cries and announcements use the crate's own synthesiser.

Each file holds one unit's edited voice before radio effects. We trimmed silence, shortened long pauses and adjusted tempo without changing pitch so a reply fits in the shared response slot. The generator reads these recordings offline and applies the radio processing, level matching and bank compression. The client reads the ordinary game sound bank.

## Editing a take

Use mono, signed 16-bit audio at 22,050 Hz. Keep each take under 950 ms to leave room for the Choir's delayed voices. Keep the start and end quiet. Leave the radio click to the generator.

The FLAC tags give the unit ID in `title`, the voice preset in `artist` and the fal endpoint in `model`. Each `CUE_<action>_<take>` tag contains the zero-based start sample, sample count and exact script line separated by spaces. The generator finds a recording by unit ID and words, so changing the order of the alternatives keeps the audio with its line.

These commands inspect one unit's cues, export the finished voices and run the playback checks.

```sh
ffprobe -v error -show_entries format_tags -of json crates/freepack/voices/MEWARD.flac
cargo run -p glasnost-freepack --example sheets -- target/unit-sounds units
cargo test -p glasnost-freepack --lib every_spoken_response
cargo test -p glasnost-freepack --test pack feedback::
```
