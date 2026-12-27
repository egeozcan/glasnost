//! S-0703 music on the same file-backed sources as the native client.
use super::*;
use crate::music::{Update, logical_ms};
use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
use glasnost_fmt::pcm::Pcm;
use glasnost_sim::rng::Rng;
use glasnost_vfs::PickedFile;
use glasnost_vfs::source::{FileSource, MemSource};
use std::io::Write;

struct Fixture(std::path::PathBuf);

impl Fixture {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("glasnost-{name}-{}", std::process::id()));
        let mut f = std::fs::File::create_new(&path).unwrap();
        let guard = Self(path);
        f.write_all(bytes).unwrap();
        guard
    }

    fn install(&self, as_mix: bool) -> InstallMusic {
        let source = Rc::new(FileSource::open(&self.0).unwrap());
        let mut files = vec![PickedFile {
            path: "thememd.ini".into(),
            source: Rc::new(MemSource(
                b"[Themes]\n0=A\n1=B\n[A]\nSound=a\n[B]\nSound=b\n".to_vec(),
            )),
        }];
        if as_mix {
            files.push(PickedFile {
                path: "thememd.mix".into(),
                source,
            });
        } else {
            for path in ["a.wav", "b.wav"] {
                files.push(PickedFile {
                    path: path.into(),
                    source: source.clone(),
                });
            }
        }
        let mut vfs = Vfs::default();
        let mut opts = *vfs.game_options();
        opts.mod_layer = true;
        pollster::block_on(vfs.mount_install(files));
        pollster::block_on(vfs.mount_startup(opts));
        pollster::block_on(InstallMusic::read(&vfs)).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

// spec: S-0703 claims 8, 10 and 11. Hold the loading worker after the
// first batch. The mixer must return without reading the next window,
// then pick up at the exact sample where the worker fell behind.
#[test]
fn a_delayed_loading_refill_keeps_the_voice_and_sample_position() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    struct Once(Load);
    impl TrackSource for Once {
        fn open(&mut self, _: usize) -> Load {
            std::mem::replace(&mut self.0, Load::Failed)
        }
        fn poll(&mut self) -> Load {
            Load::Pending
        }
    }

    let pcm = Pcm {
        sample_rate: 8000,
        channels: 2,
        samples: (0..100_000).map(|i| (i % 30_000 + 1) as i16).collect(),
    };
    let fixture = Fixture::new("loading-refill", &pcm.to_wav());
    let mut install = fixture.install(false);
    install.db.entries[0].id = crate::music::LOADING_TRACK.into();
    let file = FileSource::open(&fixture.0).unwrap();
    let (tx, rx) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let timeout = Duration::from_secs(30);
    let worker = std::thread::spawn(move || {
        pollster::block_on(serve_loading_track(&file, 0, file.len() as usize, |load| {
            tx.send(load).unwrap();
            wait.recv_timeout(timeout).unwrap();
        }));
    });
    let load = rx.recv_timeout(timeout).unwrap();
    let mut player = install.player_with(Box::new(Once(load)));
    let mut voice = player.loading_track(8000).unwrap();
    let mut out = vec![0; pcm.samples.len()];
    voice.mix(&mut out, 1 << 16);
    let mut at = out.iter().position(|&s| s == 0).unwrap();
    assert!(at > 0 && !voice.finished());
    assert!(out[at..].iter().all(|&s| s == 0));
    resume.send(()).unwrap();
    let deadline = Instant::now() + timeout;
    while !voice.finished() {
        assert!(Instant::now() < deadline);
        voice.mix(&mut out[at..], 1 << 16);
        at += out[at..].iter().take_while(|&&s| s != 0).count();
        std::thread::yield_now();
    }
    assert_eq!(at, pcm.samples.len());
    assert!(
        out.iter()
            .copied()
            .eq(pcm.samples.into_iter().map(i64::from))
    );
    drop(voice);
    worker.join().unwrap();
}

// spec: S-0703 claims 8, 8a and 10; S-0005 claim 12 (mounted music
// archive). A cut-short PCM member, a long odd-sized ancillary chunk and
// an IMA fact count that ends partway through the final block.
#[test]
fn streamed_members_play_every_sample_and_change_on_the_end_pass() {
    let mut pcm = Pcm::synthetic_tone(8000, 2, 53001, 40, 8000, 11);
    let mut a = pcm.to_wav();
    a.truncate(a.len() - 3);
    pcm.samples.truncate(53000 * 2);
    let (mut b, recon) =
        glasnost_fmt::wav::ima_wav(&Pcm::synthetic_tone(8000, 2, 160003, 41, 9000, 12), 512);
    let mut junk = b"JUNK".to_vec();
    junk.extend_from_slice(&70001u32.to_le_bytes());
    junk.resize(8 + 70002, 0);
    b.splice(12..12, junk);
    let riff_len = (b.len() - 8) as u32;
    b[4..8].copy_from_slice(&riff_len.to_le_bytes());
    let archive = MixWriter {
        layout: WriteLayout::Plain,
        files: vec![(id_hash("a.wav"), a), (id_hash("b.wav"), b)],
    }
    .write();
    let fixture = Fixture::new("tracks", &archive);
    let install = fixture.install(true);
    assert!(install.warnings.is_empty());
    assert!(install.files.location(0).unwrap().offset > 0);
    let mut m = install.player();
    m.start_game(&[], None, None);
    let mut rng = Rng::new(1);
    let mut at = 0;
    for (i, samples) in [pcm.samples, recon].into_iter().enumerate() {
        let mut voice = m.update(at, &mut rng, true, 8000).unwrap().unwrap();
        assert_eq!(m.take_log(), [Update::Started(i)]);
        for expected in samples.chunks(734) {
            let mut out = vec![0; expected.len()];
            voice.mix(&mut out, 1 << 16);
            assert!(out.iter().zip(expected).all(|(&s, &e)| s == i64::from(e)));
        }
        assert!(voice.finished());
        at += logical_ms((samples.len() / 2) as u64, 8000);
        assert!(m.update(at - 1, &mut rng, true, 8000).is_none());
    }
    assert!(m.update(at, &mut rng, true, 8000).unwrap().is_some());
    assert_eq!(m.take_log(), [Update::Started(0)]);
    assert_eq!(rng.taken(), 0);
}

// spec: S-0703 claims 8 and 10 (a mono file streamed through `TrackStream`
// mixes bit-for-bit identically to a whole-file `MusicVoice::new` across chunk
// refills, `read_head` compactions and resampling).
#[test]
fn streamed_mono_track_compaction_and_resampling_matches_whole_file_mix() {
    let src_rate = 22_050;
    let out_rate = 48_000;
    let wav = Pcm::synthetic_tone(src_rate, 1, 45_007, 40, 14_000, 17).to_wav();
    assert!(wav.len() > HEAD_LEN as usize);
    let fixture = Fixture::new("mono-stream-compact", &wav);
    let install = fixture.install(false);
    assert!(matches!(install.files.clone().open(0), Load::Stream(..)));

    let mut m = install.player();
    m.start_game(&[], None, None);
    let mut rng = Rng::new(1);
    let mut streamed = m.update(0, &mut rng, true, out_rate).unwrap().unwrap();

    let info = crate::music::playable(&wav, wav.len()).unwrap();
    let mut whole = crate::music::MusicVoice::new(info, Arc::new(wav), out_rate);

    let gain = crate::music::music_gain(crate::catalog::FULL * 3 / 4);
    let chunk_frames = [337usize, 521, 919, 137];
    let mut step_idx = 0;
    let mut total_out_frames = 0usize;
    let mut non_zero = false;
    while !streamed.finished() || !whole.finished() {
        let n = chunk_frames[step_idx % chunk_frames.len()];
        step_idx += 1;
        let mut got = vec![0i64; n * 2];
        let mut want = vec![0i64; n * 2];
        streamed.mix(&mut got, gain);
        whole.mix(&mut want, gain);
        assert_eq!(got, want, "mismatch on chunk {step_idx} (frames={n})");
        non_zero |= got.iter().any(|&s| s != 0);
        total_out_frames += n;
        assert!(
            total_out_frames < 200_000,
            "voice did not finish in expected output frame bound"
        );
    }
    assert!(non_zero);
    assert!(streamed.finished());
    assert!(streamed.played_out());
    assert!(whole.finished());
    assert!(whole.played_out());
    assert!(total_out_frames >= 97_900);
}

// spec: S-0703 claims 4, 8, 8a and 10 (a missing tail fails the start
// even if the header is readable. A later pick can succeed again).
#[test]
fn a_shortened_file_is_retried_and_a_bad_format_is_remembered() {
    let wav = Pcm::synthetic_tone(8000, 1, 100000, 40, 8000, 3).to_wav();
    let fixture = Fixture::new("retry", &wav);
    let install = fixture.install(false);
    let mut files = install.files.clone();
    std::fs::write(&fixture.0, &wav[..100000]).unwrap();
    assert!(matches!(files.open(0), Load::Failed));
    std::fs::write(&fixture.0, &wav).unwrap();
    assert!(matches!(files.open(0), Load::Stream(..)));
    std::fs::write(&fixture.0, vec![0; wav.len()]).unwrap();
    assert!(matches!(files.open(1), Load::Failed));
    std::fs::write(&fixture.0, &wav).unwrap();
    assert!(matches!(files.open(1), Load::Failed));
    assert!(matches!(files.clone().open(1), Load::Stream(..)));
}

// spec: S-0703 claims 8 and 8a. A partial read must not leave the next
// window's samples cached at the header's offset.
#[test]
fn a_failed_refill_does_not_corrupt_a_later_header_read() {
    let wav = Pcm::synthetic_tone(8000, 1, 100000, 40, 8000, 3).to_wav();
    let fixture = Fixture::new("refill", &wav);
    let Load::Stream(info, mut stream) = fixture.install(false).files.open(0) else {
        panic!("expected a streamed track");
    };
    std::fs::write(&fixture.0, &wav[..70000]).unwrap();
    let mut out = Vec::new();
    assert!(info.decode_from(&mut stream, 8, &mut out).is_err());
    std::fs::write(&fixture.0, &wav).unwrap();
    assert_eq!(
        glasnost_fmt::wav::WavInfo::parse_from(&mut stream).unwrap(),
        info
    );
}

// spec: S-0703 claim 12 (repeat only after the whole score track has
// played out). Losing the file during a refill is not a completion.
#[test]
fn an_interrupted_score_track_does_not_repeat() {
    let wav = Pcm::synthetic_tone(8000, 1, 100000, 40, 8000, 3).to_wav();
    let fixture = Fixture::new("score", &wav);
    let mut install = fixture.install(false);
    install.db.entries[0].id = crate::music::SCORE_TRACK.into();
    install.settings.repeat = true;
    let mut audio = crate::Audio::new(Box::new(crate::output::NullOutput::new(8000, "test")));
    audio.set_music(Some(install.player()));
    audio.game_over_music();
    let mut out = vec![0; 8000];
    audio.mixer_mut().render(&mut out);
    assert!(out.iter().any(|&s| s != 0));
    std::fs::write(&fixture.0, []).unwrap();
    for _ in 0..10 {
        audio.mixer_mut().render(&mut out);
    }
    assert!(!audio.mixer().has_music());
    std::fs::write(&fixture.0, &wav).unwrap();
    audio.menu_service();
    audio.menu_service();
    assert_eq!(audio.music_mut().unwrap().take_log(), [Update::Started(0)]);
    assert_eq!(audio.music().unwrap().playing(), None);
    assert!(!audio.mixer().has_music());
}

/// #562: force one transition per frame, including a 60 ms output
/// refill. File-system cache state is up to the host.
#[test]
#[ignore]
fn bench_music_frames() {
    use crate::output::{Output, OutputState};
    use std::time::{Duration, Instant};

    struct Sink([i16; 2 * 2880]);
    impl Output for Sink {
        fn rate(&self) -> u32 {
            48000
        }
        fn state(&self) -> OutputState {
            OutputState::Running
        }
        fn pump(&mut self, mixer: &mut crate::mixer::Mixer) {
            mixer.render(&mut self.0);
            assert!(self.0.iter().all(|&s| s == 300));
        }
    }

    let wav = Pcm {
        sample_rate: 22050,
        channels: 2,
        samples: vec![300; 10 << 20],
    }
    .to_wav();
    let fixture = Fixture::new("music-bench", &wav);
    let mut music = fixture.install(false).player();
    music.start_game(&[], None, None);
    let mut audio = crate::Audio::new(Box::new(Sink([0; 2 * 2880])));
    audio.set_music(Some(music));
    // nocite: compare the rendered samples with the fixture at unity gain.
    audio.mixer_mut().set_music_volume(crate::catalog::FULL);
    let mut rng = glasnost_sim::rng::Rng::new(1);
    let mut frames = [Duration::ZERO; 30];
    for (i, elapsed) in frames.iter_mut().enumerate() {
        let start = Instant::now();
        audio.frame_in(i as i64 * 300_000, crate::Stand::Play, &mut rng);
        *elapsed = start.elapsed();
        assert_eq!(
            audio.music_mut().unwrap().take_log(),
            [crate::music::Update::Started(i % 2)]
        );
    }
    frames.sort();
    println!(
        "30 transitions, 20 MiB file, 60 ms rendered: median {:?}, max {:?}",
        frames[15], frames[29]
    );
}
