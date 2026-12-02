//! Decoder costs named by the format perf issues of batch PF1 (#579, #577,
//! #580): an encrypted archive header of many entries and the name hash,
//! a voxel model of many limbs, a large map pack and a long IMA ADPCM
//! sound. A measurement only, on synthetic data generated here; its only
//! assertions are that the decoders still agree with what was written, so
//! it is ignored by default. Run it in a release build, one bench at a
//! time:
//!
//! ```sh
//! cargo test --release -p glasnost-fmt --test perf_pf1 -- --ignored --nocapture --test-threads=1
//! ```

// The clock and the printed figures belong to the bench.
#![allow(clippy::cast_precision_loss)]

use std::hint::black_box;
use std::time::Instant;

use glasnost_fmt::bytes::F32Bits;
use glasnost_fmt::image::Palette;
use glasnost_fmt::mappack::{self, PackCodec};
use glasnost_fmt::mix::{
    HeaderCipher, MixIndex, MixKeys, MixWriter, WriteLayout, id_hash, id_hash_bytes,
};
use glasnost_fmt::mix_key::RsaKeyPair;
use glasnost_fmt::pcm::Pcm;
use glasnost_fmt::synth::SynthRng;
use glasnost_fmt::vxl::{Limb, Voxel, Vxl, VxlWriter};
use glasnost_fmt::wav::{WavInfo, ima_wav};

/// Runs `f` `iters` times, `rounds` times over, and prints the best and
/// the median round's mean time per call in microseconds.
fn time(label: &str, rounds: usize, iters: usize, mut f: impl FnMut()) {
    let mut per_call: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            t.elapsed().as_secs_f64() * 1e6 / iters as f64
        })
        .collect();
    per_call.sort_by(f64::total_cmp);
    println!(
        "{label}: best {:.2} µs, median {:.2} µs a call ({rounds} rounds of {iters})",
        per_call[0],
        per_call[rounds / 2]
    );
}

/// An encrypted archive of `n` small invented files.
fn encrypted_archive(n: usize) -> (Vec<u8>, MixKeys) {
    let mut rng = SynthRng::new(579);
    let files = (0..n)
        .map(|i| {
            let mut data = vec![0u8; (rng.next_u64() % 64) as usize];
            rng.fill(&mut data);
            (id_hash(&format!("pf1-{i}.shp")), data)
        })
        .collect();
    let mut key = [0u8; 56];
    rng.fill(&mut key);
    let pair = RsaKeyPair::synthetic();
    let keys = MixKeys {
        rsa: pair.public().clone(),
        cipher: HeaderCipher::BigEndianWords,
    };
    let bytes = MixWriter {
        layout: WriteLayout::Encrypted {
            key,
            rsa: pair,
            cipher: HeaderCipher::BigEndianWords,
        },
        files,
    }
    .write();
    (bytes, keys)
}

/// #579: one parse of a 3000-entry encrypted header, and the name hash.
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_mix_header() {
    let (bytes, keys) = encrypted_archive(3000);
    let index = MixIndex::parse(&bytes, &keys).unwrap();
    assert_eq!(index.entries.len(), 3000);
    let header = &bytes[..usize::try_from(index.body_offset).unwrap()];
    time("mix: parse 3000-entry encrypted header", 15, 200, || {
        black_box(MixIndex::parse(black_box(header), &keys).unwrap());
    });
    let names: Vec<String> = (0..10_000)
        .map(|i| format!("{}{i}.shp", "abcdefgh".get(..i % 8).unwrap()))
        .collect();
    time("mix: id_hash_bytes over 10000 names", 15, 50, || {
        for n in &names {
            black_box(id_hash_bytes(black_box(n.as_bytes())));
        }
    });
}

/// A model of `limbs` limbs of 32 × 32 × 32 cells, each column holding a
/// few runs of voxels and some columns marked empty.
fn voxel_model(limbs: usize) -> Vxl {
    let mut rng = SynthRng::new(577);
    let size = [32u8, 32, 32];
    let limbs = (0..limbs)
        .map(|i| {
            let mut voxels = Vec::new();
            for y in 0..32u8 {
                for x in 0..32u8 {
                    let r = rng.next_u64();
                    if r.is_multiple_of(5) {
                        continue;
                    }
                    for z in 0..32u8 {
                        if (r >> (z % 60)) & 3 == 0 {
                            voxels.push(Voxel {
                                x,
                                y,
                                z,
                                color: (r >> 8) as u8,
                                normal: z,
                            });
                        }
                    }
                }
            }
            Limb {
                name: format!("limb{i}").into_bytes(),
                number: i as u32,
                header_raw: [1, 0],
                scale: F32Bits(0x3D80_0000),
                transform: [[F32Bits::default(); 4]; 3],
                min: [F32Bits::default(); 3],
                max: [F32Bits::default(); 3],
                size,
                normals_mode: 4,
                voxels,
                columns: Vec::new(),
            }
        })
        .collect();
    Vxl {
        palette_count: 1,
        header_raw: [0, 0],
        palette: Palette::default(),
        limbs,
    }
}

/// #577: parsing a voxel model of 24 limbs.
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_vxl_parse() {
    let model = voxel_model(24);
    let bytes = VxlWriter { model: &model }.write();
    let parsed = Vxl::parse(&bytes).unwrap();
    for (a, b) in parsed.limbs.iter().zip(&model.limbs) {
        assert_eq!(a.voxels, b.voxels);
    }
    let voxels: usize = parsed.limbs.iter().map(|l| l.voxels.len()).sum();
    println!(
        "vxl: {} limbs, {voxels} voxels, {} bytes",
        parsed.limbs.len(),
        bytes.len()
    );
    time("vxl: parse 24-limb model", 15, 40, || {
        black_box(Vxl::parse(black_box(&bytes)).unwrap());
    });
}

/// Map-pack input: runs of repeated cells with random breaks, roughly as
/// compressible as terrain, `len` bytes.
fn terrain_like(len: usize) -> Vec<u8> {
    let mut rng = SynthRng::new(580);
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        let r = rng.next_u64();
        let run = 1 + (r % 40) as usize;
        let cell = [
            (r >> 8) as u8,
            (r >> 16) as u8 & 3,
            0,
            (r >> 24) as u8 & 7,
            0,
        ];
        for _ in 0..run {
            out.extend_from_slice(&cell);
        }
    }
    out.truncate(len);
    out
}

/// #580: unpacking a 1.5 MB map pack (both codecs), and decoding three
/// minutes of stereo IMA ADPCM.
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_mappack_and_wav() {
    let plain = terrain_like(1_500_000);
    for (codec, name) in [(PackCodec::Lzo, "lzo"), (PackCodec::Lcw, "lcw")] {
        let packed = mappack::pack(&plain, codec, mappack::MAX_BLOCK);
        let (out, problem) = mappack::unpack_prefix(&packed, codec);
        assert_eq!(problem, None);
        assert_eq!(out, plain);
        time(
            &format!(
                "mappack: unpack_prefix 1.5 MB ({name}, {} chunks)",
                plain.len().div_ceil(mappack::MAX_BLOCK)
            ),
            15,
            10,
            || {
                black_box(mappack::unpack_prefix(black_box(&packed), codec));
            },
        );
    }

    let rate = 22_050u32;
    let frames = rate as usize * 180;
    let mut rng = SynthRng::new(5801);
    let samples: Vec<i16> = (0..frames * 2)
        .map(|i| {
            let wave = ((i / 2) % 200) as i16 * 160 - 16_000;
            wave.wrapping_add((rng.next_u64() % 512) as i16)
        })
        .collect();
    let pcm = Pcm {
        sample_rate: rate,
        channels: 2,
        samples,
    };
    let (file, expect) = ima_wav(&pcm, 1024);
    let info = WavInfo::parse(&file).unwrap();
    assert_eq!(info.decode(&file).unwrap().samples, expect);
    time("wav: decode 3 min stereo IMA ADPCM", 15, 3, || {
        black_box(info.decode(black_box(&file)).unwrap());
    });
}
