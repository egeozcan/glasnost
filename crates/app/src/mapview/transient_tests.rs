//! Tests of the transient voxel images of the live view (design: render
//! (#104), our own: S-0105 claim 26 draws these poses fresh and requires no
//! storage lifetime): a rocking, sinking or tumbling body and a rocket's
//! fresh pitch draw images that the painter releases once no redraw has
//! used them for a while, so the images the scene holds level off, and a
//! pose drawn again after its images went draws the same pictures. Vehicle
//! shadows (design: render (#106)) keep their unmasked footprints out of
//! the scene and share one image for every appearance their parts leave
//! as it is. Every type name and number is made up.

use glasnost_convert::art::TypeArt;
use glasnost_convert::kinds::Kind;
use glasnost_convert::map::{DecodeContext, decode};
use glasnost_fmt::vxl::{VxlWriter, synthetic_model};
use glasnost_ini::{Document, Quirks};
use glasnost_render::palette::{PaletteQuirks, PaletteState};
use glasnost_render::scene::Scene;
use glasnost_sim::world::ObjectId;

use super::build::{Attitude, Inputs, Mobile, Options, Painter, build_parts};
use super::live::sim_code;
use super::tests::{RULES, context_with, scene_map_text};

/// Runs `f` with the inputs, painter and scene of a map with one vehicle
/// type with a turret, drawn from a synthetic voxel model.
fn with_painter(f: impl FnOnce(&Inputs, &mut Painter, &mut Scene)) {
    with_painter_of(synthetic_model(), f);
}

/// [`with_painter`] with the vehicle's body and turret drawn from `model`.
fn with_painter_of(
    model: glasnost_fmt::vxl::Vxl,
    f: impl FnOnce(&Inputs, &mut Painter, &mut Scene),
) {
    let rules = format!("{RULES}[CARX]\nTurret=yes\n");
    let (mut import, catalogue, mut assets) = context_with(&rules);
    import.arts.insert(
        (Kind::Vehicles, 0),
        TypeArt {
            voxels: [
                ("body".to_string(), b"hull.vxl".to_vec()),
                ("turret".to_string(), b"hull.vxl".to_vec()),
            ]
            .into(),
            ..Default::default()
        },
    );
    assets.insert(b"hull.vxl", VxlWriter { model: &model }.write());
    let doc = Document::parse(&scene_map_text(), Quirks::default(), &mut Vec::new());
    let map = decode(
        &doc,
        &DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    )
    .map;
    let palettes = PaletteState::at_program_start(None, None, PaletteQuirks::default());
    let options = Options::default();
    let inputs = Inputs {
        map: &map,
        import: &import,
        catalogue: &catalogue,
        palettes: &palettes,
        assets: &assets,
        options: &options,
        rules: None,
        cells: None,
    };
    let (built, mut painter) = build_parts(&inputs, true);
    let mut scene: Scene = built.scene;
    f(&inputs, &mut painter, &mut scene);
}

/// The vehicle of object `n` in `attitude`.
fn vehicle(n: u32, attitude: Attitude) -> Mobile {
    Mobile {
        kind: Kind::Vehicles,
        idx: 0,
        owner: std::sync::Arc::from(b"Neutral".as_slice()),
        pos: (3 * 256 + 128, 3 * 256 + 128, 0),
        body: 8192,
        turret: 24576,
        elevation: 16384,
        anim: 0,
        infantry: None,
        object: sim_code(ObjectId(5 + n)),
        harvesting: None,
        shadow: None,
        alternative: false,
        attitude,
        disabled: false,
        above: 0,
        protection: None,
        generic_shadow: None,
        berserk: None,
        turret_index: None,
        walk: Default::default(),
        deck: false,
        allow_custom_model: true,
        anim_pose: None,
    }
}

/// Pose `k` of a sequence of rocking, sinking, rocket and tumbling poses,
/// none of which repeats for the first few hundred `k`.
fn pose(k: u32) -> Attitude {
    let small = |n: u32| 0.02 + 0.005 * (n % 100) as f32;
    let other = |n: u32| 0.005 * (n / 100) as f32;
    match k % 4 {
        0 => Attitude::Rocking {
            pitch: small(k / 4).to_bits(),
            roll: (-other(k / 4)).to_bits(),
            drawn: true,
        },
        1 => Attitude::Sinking {
            pitch: (-small(k / 4)).to_bits(),
            roll: other(k / 4).to_bits(),
            drawn: true,
        },
        2 => Attitude::Rocket {
            pitch: (0.1 + 0.003 * (k / 4) as f32).to_bits(),
            initial: 0.5f32.to_bits(),
            final_: 0.25f32.to_bits(),
        },
        _ => Attitude::Flying {
            height: 500,
            speed: 0.5f64.to_bits(),
            turn: 0,
            crashing: true,
            tumble: (
                (0.05 * (k / 4) as f32).to_bits(),
                (0.07 * (k / 4) as f32).to_bits(),
            ),
        },
    }
}

/// What one drawn frame shows: each item's image (size and pixels), place
/// and paint.
type Shown = Vec<((u32, u32), Vec<u8>, i32, i32, String)>;

/// Draws two vehicles in poses `poses(frame)` for `frames` redraws, ending
/// each redraw when `evict`: what each frame shows and the images the scene
/// holds after it.
fn run(frames: u32, evict: bool, poses: impl Fn(u32) -> [Attitude; 2]) -> (Vec<Shown>, Vec<usize>) {
    let mut shown = Vec::new();
    let mut held = Vec::new();
    with_painter(|inputs, painter, scene| {
        for frame in 0..frames {
            let [a, b] = poses(frame);
            let (entries, _) = painter.mobiles(inputs, scene, &[vehicle(0, a), vehicle(1, b)]);
            if evict {
                painter.end_redraw(scene);
            }
            let items: Shown = entries
                .iter()
                .flat_map(|e| &e.items)
                .map(|i| {
                    let img = &scene.images[i.image as usize];
                    (
                        (img.width(), img.height()),
                        img.pixels().to_vec(),
                        i.x,
                        i.y,
                        format!("{:?}", i.paint),
                    )
                })
                .collect();
            // design: render (#104): no item drawn in a redraw names an image released at its end
            assert!(
                items.iter().all(|(size, ..)| size.0 > 0 && size.1 > 0),
                "frame {frame}: an item names a released image"
            );
            shown.push(items);
            held.push(scene.held().0);
        }
    });
    (shown, held)
}

/// design: render (#104): poses that never repeat (rocking, sinking,
/// rocket pitches, crash tumbles) do not make the scene's images grow
/// without end.
#[test]
fn transient_images_level_off() {
    let (_, held) = run(400, true, |f| [pose(2 * f), pose(2 * f + 1)]);
    let (early, late) = (held[100], held[399]);
    assert!(
        late <= early,
        "the scene held {early} images after 100 redraws and {late} after 400"
    );
}

/// design: render (#104): a pose drawn again after its images were released
/// draws the same pictures as a painter that kept them.
#[test]
fn released_poses_draw_the_same_pictures() {
    let poses = |f: u32| {
        // Every pose comes back after 24 redraws, long after a release.
        let k = f % 24;
        [pose(2 * k), pose(2 * k + 1)]
    };
    let (evicting, held) = run(72, true, poses);
    let (keeping, _) = run(72, false, poses);
    assert_eq!(evicting.len(), keeping.len());
    for (frame, (a, b)) in evicting.iter().zip(&keeping).enumerate() {
        assert_eq!(a, b, "frame {frame}");
    }
    assert!(held[71] <= held[23], "{held:?}");
}

/// The vehicle of object 0 with body facing step `f` of 32, its turret
/// `t` steps of 32 further round, standing `h` leptons above its surface.
fn turned(f: u16, t: u16, h: i32) -> Mobile {
    let mut m = vehicle(0, Attitude::None);
    m.body = f * 2048;
    m.turret = (f + t) % 32 * 2048;
    m.pos.2 = h;
    m.above = h;
    m
}

/// The image of the shadow item of the only mobile drawn in `entries`.
fn shadow_image(entries: &[super::build::GroundEntry]) -> Option<u32> {
    entries
        .iter()
        .flat_map(|e| &e.items)
        .find(|i| i.paint == glasnost_render::compose::Paint::Shadow)
        .map(|i| i.image)
}

/// design: render (#106): a turreted vehicle driving through all facings at
/// two heights leaves no scene image held that no item has drawn (the
/// unmasked shadow footprints stay in the painter).
#[test]
fn every_held_vehicle_image_is_drawn() {
    with_painter(|inputs, painter, scene| {
        let before = scene.images.len();
        let mut drawn = std::collections::BTreeSet::new();
        for h in [0, 300] {
            for f in 0..32 {
                for t in [0, 8, 16, 24] {
                    let (entries, _) = painter.mobiles(inputs, scene, &[turned(f, t, h)]);
                    drawn.extend(entries.iter().flat_map(|e| &e.items).map(|i| i.image));
                    painter.end_redraw(scene);
                }
            }
        }
        let undrawn = (before..scene.images.len())
            .filter(|&i| !drawn.contains(&(i as u32)) && scene.images[i].width() > 0)
            .count();
        assert_eq!(
            undrawn,
            0,
            "of {} images added, {undrawn} were never drawn",
            scene.images.len() - before
        );
    });
}

/// design: render (#106): a shadow lowered clear of the vehicle's parts is
/// its footprint as it is: one scene image at every such height, with the
/// same pixels and place as a cutout would have.
#[test]
fn a_shadow_clear_of_the_parts_is_its_footprint() {
    with_painter(|inputs, painter, scene| {
        let mut shown = Vec::new();
        for h in [3000, 3200, 3400] {
            let (entries, _) = painter.mobiles(inputs, scene, &[turned(4, 8, h)]);
            let id = shadow_image(&entries).expect("a shadow is drawn");
            let img = &scene.images[id as usize];
            shown.push((id, img.width(), img.height(), img.pixels().to_vec()));
        }
        assert!(shown.iter().all(|s| s.1 > 0 && s.2 > 0));
        assert!(
            shown.iter().all(|s| s == &shown[0]),
            "the shadow images: {:?}",
            shown.iter().map(|s| s.0).collect::<Vec<_>>()
        );
    });
}

/// The synthetic model with section bounds of ±`half` in x and y: each
/// part image it draws is far larger than any of ordinary art.
fn huge_model(half: f32) -> glasnost_fmt::vxl::Vxl {
    let mut model = synthetic_model();
    let f = glasnost_fmt::bytes::F32Bits::new;
    for limb in &mut model.limbs {
        limb.min = [f(-half), f(-half), f(0.0)];
        limb.max = [f(half), f(half), f(10.0)];
    }
    model
}

/// The pixels of the scene images before any redraw and after each of
/// `drawn` redraws (body facings 0, 4, 8, … of 32) and then `idle` redraws
/// drawing nothing, each ended; and the largest image drawn.
fn huge_run(drawn: u16, idle: u32) -> (Vec<u64>, u64) {
    let mut held = Vec::new();
    let mut largest = 0;
    with_painter_of(huge_model(1500.0), |inputs, painter, scene| {
        held.push(scene.held().1);
        for f in 0..drawn {
            let (entries, _) = painter.mobiles(inputs, scene, &[turned(f * 4 % 32, 0, 0)]);
            for i in entries.iter().flat_map(|e| &e.items) {
                let img = &scene.images[i.image as usize];
                largest = largest.max(u64::from(img.width()) * u64::from(img.height()));
            }
            painter.end_redraw(scene);
            held.push(scene.held().1);
        }
        for _ in 0..idle {
            painter.end_redraw(scene);
            held.push(scene.held().1);
        }
    });
    (held, largest)
}

/// design: render (#108): the settled part images of a model whose images
/// are far larger than ordinary art's are not kept for ever: once no redraw
/// has used them for a while they are released, so the pixels the scene
/// holds after the vehicle is gone fall back.
#[test]
fn oversized_settled_images_are_released_when_unused() {
    let (held, largest) = huge_run(8, 8);
    assert!(
        largest > 1 << 21,
        "the model's images are huge: {largest} pixels"
    );
    let start = held[0];
    let peak = held.iter().copied().max().unwrap() - start;
    let after = held.last().unwrap() - start;
    assert!(
        after < largest,
        "the scene still holds {after} pixels more than before (peak {peak}, one image {largest})"
    );
}

/// design: render (#108): an oversized image drawn again after its release
/// shows the same picture as when it was first drawn.
#[test]
fn oversized_images_drawn_again_show_the_same_pictures() {
    with_painter_of(huge_model(1500.0), |inputs, painter, scene| {
        let draw = |painter: &mut Painter, scene: &mut Scene| -> Shown {
            let (entries, _) = painter.mobiles(inputs, scene, &[turned(4, 8, 0)]);
            entries
                .iter()
                .flat_map(|e| &e.items)
                .map(|i| {
                    let img = &scene.images[i.image as usize];
                    (
                        (img.width(), img.height()),
                        img.pixels().to_vec(),
                        i.x,
                        i.y,
                        format!("{:?}", i.paint),
                    )
                })
                .collect()
        };
        let first = draw(painter, scene);
        painter.end_redraw(scene);
        for _ in 0..8 {
            painter.end_redraw(scene);
        }
        let again = draw(painter, scene);
        assert!(!first.is_empty());
        assert_eq!(first, again);
    });
}

/// Our own bound (enhanced visuals): settled enhanced poses stay for their
/// next use while they fit the budget; over it the longest unused go first,
/// and a pose still in use stays whatever it holds.
#[test]
fn enhanced_poses_over_the_budget_go_longest_unused_first() {
    use super::build::trim_enhanced_for_test as trim;
    // (image, last use, bytes); uses before redraw 10 are stale.
    let poses = [(1, 5, 40), (2, 3, 40), (3, 12, 40), (4, 4, 40)];
    assert_eq!(
        trim(&poses, 160, 10),
        Vec::<u32>::new(),
        "within the budget"
    );
    assert_eq!(trim(&poses, 159, 10), vec![2]);
    assert_eq!(trim(&poses, 80, 10), vec![2, 4]);
    assert_eq!(trim(&poses, 0, 10), vec![2, 4, 1], "the pose in use stays");
    // A large image (0 budget bytes) is not the budget's to release.
    assert_eq!(trim(&[(1, 1, 0), (2, 2, 50)], 10, 10), vec![2]);
}

/// Our own view behaviour (enhanced visuals): an enhanced vehicle's settled
/// images are kept when it turns away and used again when it turns back.
#[test]
fn enhanced_settled_poses_are_kept_within_the_budget() {
    with_painter(|inputs, painter, scene| {
        painter.render_scale = 2;
        painter.sync_voxel_scale(scene, 1, true, |_| Default::default());
        let draw = |painter: &mut Painter, scene: &mut Scene, facing: u16| -> Vec<u32> {
            let (entries, _) = painter.mobiles(inputs, scene, &[turned(facing, 0, 0)]);
            painter.end_redraw(scene);
            let items = entries.iter().flat_map(|e| &e.items);
            let ids: Vec<u32> = items
                .map(|i| i.image)
                .filter(|&i| scene.is_shaded_palette(i))
                .collect();
            assert!(ids.iter().all(|&i| scene.logical_size(i).0 > 0));
            ids
        };
        let first = draw(painter, scene, 4);
        assert_eq!(first.len(), 2, "an enhanced body and turret");
        for _ in 0..8 {
            draw(painter, scene, 12);
        }
        assert_eq!(draw(painter, scene, 4), first, "the kept images");
        // A renderer with no room to spare: only the poses in use stay.
        painter.pose_budget = 0;
        for _ in 0..8 {
            draw(painter, scene, 12);
        }
        assert!(first.iter().all(|&i| scene.logical_size(i).0 == 0));
    });
}

/// design: perf: many vehicles at once are drawn on the worker threads, few
/// on this one. Both draw the same pictures in the same places, with the
/// classic voxels and the enhanced ones.
#[test]
fn many_vehicles_at_once_look_as_drawn_one_by_one() {
    type Picture = (i32, i32, (u32, u32), u8, bool, Vec<u8>, Vec<u8>);
    let mobiles: Vec<Mobile> = (0..12u16)
        .map(|k| {
            let mut m = turned(2 * k, k, 0);
            m.object = sim_code(ObjectId(5 + u32::from(k)));
            m
        })
        .collect();
    let pictures = |enhanced: bool, at_once: usize| -> Vec<Vec<Picture>> {
        let mut out = Vec::new();
        with_painter(|inputs, painter, scene| {
            painter.render_scale = 2;
            painter.sync_voxel_scale(scene, 2, enhanced, |_| Default::default());
            for some in mobiles.chunks(at_once) {
                let (entries, _) = painter.mobiles(inputs, scene, some);
                out.extend(entries.iter().map(|e| {
                    let picture = |i: &glasnost_render::scene::Item| {
                        let (id, shaded) = (i.image, scene.is_shaded_palette(i.image));
                        // An enhanced image's shading is the image after it.
                        let shading = scene.images.get(id as usize + 1).filter(|_| shaded);
                        (
                            i.x,
                            i.y,
                            scene.logical_size(id),
                            scene.image_scale(id),
                            shaded,
                            scene.images[id as usize].pixels().to_vec(),
                            shading.map_or(Vec::new(), |s| s.pixels().to_vec()),
                        )
                    };
                    e.items.iter().map(picture).collect()
                }));
            }
        });
        out
    };
    for enhanced in [false, true] {
        let one_by_one = pictures(enhanced, 1);
        assert_eq!(one_by_one.len(), mobiles.len());
        for (k, p) in one_by_one.iter().enumerate() {
            let shaded = p.iter().filter(|i| i.4).count();
            assert_eq!(shaded, if enhanced { 2 } else { 0 }, "vehicle {k}");
            assert!(p.iter().all(|i| i.3 == 2), "vehicle {k} at 2x");
        }
        assert!(pictures(enhanced, 12) == one_by_one, "enhanced: {enhanced}");
    }
}
