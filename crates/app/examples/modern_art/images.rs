//! An animated drone with keyed panels, and two sidebar cameos.

use image::{Rgb, RgbImage, Rgba, RgbaImage};
use std::f32::consts::TAU;

fn pixel(x: f32, y: f32, angle: f32, stage: f32) -> [u8; 4] {
    let (a, b) = angle.sin_cos();
    let (u, v) = (a * x - b * y * 1.6, b * x + a * y * 1.6);
    let r = (x * x + y * y * 2.56).sqrt();
    let navy = [8, 23, 48, 255];
    let gold = [255, 163, 36, 255];
    let teal = [15, 187, 190, 255];
    let glow = [99, 255, 255, 230];
    let white = [237, 255, 249, 255];
    let mut c = [0; 4];
    if r < 16.0 && r > 11.0 {
        c = [61, 236, 255, ((16.0 - r) * 21.) as u8];
    }
    if (r - 12.5).abs() < 0.85 && v.abs() > 3. {
        c = glow;
    }
    let wing = v.abs();
    if (wing - 9.0).abs() < 3.8 && u.abs() < 6.0 {
        c = navy;
    }
    if wing > 7. && wing < 11. && u < 4.2 && u > -3.2 {
        c = if u > 1.6 { white } else { teal };
    }
    if wing > 7.5 && wing < 10.5 && u < -5. && u > -9.0 - 2.0 * stage {
        c = if u > -6.0 { white } else { glow };
    }
    if ((u - 1.0) * 0.66).abs() + 1.0 * wing < 8.6 {
        c = navy;
    }
    if ((u - 1.0) * 0.66).abs() + 1.0 * wing < 7.0 {
        c = if v > 0.0 { [255, 0, 255, 255] } else { gold };
    }
    if u > 8.5 && u < 11.0 && wing < 1.6 {
        c = white;
    }
    let eye = (x * x + (y + 3.) * (y + 3.) * 1.55).sqrt();
    if eye < 6.9 {
        c = navy;
    }
    if eye < 5.7 {
        c = if y < -3.5 { white } else { [58, 112, 147, 255] };
    }
    if eye < 4.3 {
        c = navy;
    }
    if eye < 3.0 {
        c = teal;
    }
    if eye < 1.9 {
        c = white;
    }
    if (x + 1.6).hypot(y + 4.4) < 1.1 {
        c = white;
    }
    c
}
/// The free pack's ready frames, then eight walking frames per direction.
fn beacon_sheet() -> RgbaImage {
    let mut sheet = RgbaImage::new(36 * 8, 32 * 9);
    for i in 0..72 {
        let (d, frame) = if i < 8 {
            (i, 0)
        } else {
            ((i - 8) / 8, (i - 8) % 8)
        };
        // spec: S-0107 claim 3. The groups run counterclockwise from screen up.
        let angle = -TAU * d as f32 / 8.0;
        let stage = (TAU * frame as f32 / 8.).sin();
        for y in 0..32 {
            for x in 0..36 {
                let p = pixel(x as f32 - 17.5, y as f32 - 16.5 + stage * 1.8, angle, stage);
                sheet.put_pixel(i % 8 * 36 + x, i / 8 * 32 + y, Rgba(p));
            }
        }
    }
    sheet
}

/// spec: S-0107 claim 3. Group 2 faces screen left and 6 faces right.
/// Check the white nose on the ready and first walking frames.
#[test]
fn beacon_points_in_the_direction_of_travel() {
    let sheet = beacon_sheet();
    for (group, nose) in [(2, 8), (6, 27)] {
        for frame in [group, 8 + group * 8] {
            let pixel = |x: u32| sheet.get_pixel(frame % 8 * 36 + x, frame / 8 * 32 + 16).0;
            assert_eq!(pixel(nose), [237, 255, 249, 255]);
            assert_ne!(pixel(35 - nose), [237, 255, 249, 255]);
        }
    }
}

pub(super) fn write(out: &std::path::Path) -> image::ImageResult<()> {
    let sheet = beacon_sheet();
    {
        use image::{ImageEncoder, codecs::png::*};
        let output = std::fs::File::create(out.join("beacon.png"))?;
        PngEncoder::new_with_quality(output, CompressionType::Best, FilterType::NoFilter)
            .write_image(
                sheet.as_raw(),
                sheet.width(),
                sheet.height(),
                image::ExtendedColorType::Rgba8,
            )?;
    }
    let mut icon = RgbaImage::new(136, 104);
    for (x, y, p) in icon.enumerate_pixels_mut() {
        let (x, y) = (x as f32, y as f32);
        let mut c = [8 + (y / 4.) as u8, 17 + (y / 3.) as u8, 47 + (y / 2.) as u8];
        if ((x + y * 0.4) % 12.0) < 1.1 || (y % 12.) < 1.1 {
            c = [36, 63, 92];
        }
        if (x - 68.).hypot(y - 52.) < 47. {
            c = [11, 54, 78];
        }
        if ((x - 68.).hypot(y - 52.) - 45.).abs() < 1.2 {
            c = [85, 213, 225];
        }
        let fg = pixel((x - 68.) / 3.6, (y - 55.) / 3.6, 1.0, 0.);
        if fg[3] > 160 {
            c = if fg[..3] == [255, 0, 255] {
                [244, 82, 20]
            } else {
                [fg[0], fg[1], fg[2]]
            };
        }
        if !(4.0..=131.).contains(&x) || !(4.0..=99.).contains(&y) {
            c = [6, 25, 48];
        }
        if ((5.0..8.).contains(&x) || (128.0..131.).contains(&x)) && !(18.0..86.).contains(&y)
            || ((5.0..8.).contains(&y) || (96.0..99.).contains(&y)) && !(18.0..118.).contains(&x)
        {
            c = [255, 206, 93];
        }
        let alpha = if (x - 68.).abs() + (y - 52.).abs() > 112. {
            0
        } else {
            255
        };
        *p = Rgba([c[0], c[1], c[2], alpha]);
    }
    icon.save(out.join("beacon.webp"))?;
    cell().save(out.join("cell.jpg"))
}

fn cell() -> RgbImage {
    let mut icon = RgbImage::new(136, 104);
    for (x, y, p) in icon.enumerate_pixels_mut() {
        let (u, v) = ((x as f32 + 0.5) / 2., (y as f32 + 0.5) / 2.);
        let (x, y) = (u - 34., v - 26.);
        let r = x.hypot(y + 0.5);
        let mut c = [8, 18, 31];
        if x.abs() + y.abs() < 53. && x.abs() < 33. && y.abs() < 25. {
            let glow = (26. - r).max(0.);
            c = [9, (35. + glow * 4.5) as u8, (56. + glow * 5.0) as u8];
            if ((x + y + 56.) % 7.) < 1. {
                c[1] += 10;
                c[2] += 12;
            }
            if r > 19.5 && r < 21. {
                c = [35, 145, 151];
            }
            if r > 14.7 && r < 17.5 && (x.abs() > 3. && y.abs() > 3.) {
                c = if y < 0. {
                    [246, 153, 49]
                } else {
                    [231, 69, 34]
                }
            }
            if x.abs() < 14. && y.abs() < 12. && x.abs() + y.abs() < 19. {
                c = [3, 50, 62];
            }
            if x.abs() < 11. && y.abs() < 10. && x.abs() + y.abs() < 16. {
                c = [4, 140, 130];
            }
            if r < 10. {
                c = [5, 218, 162];
            }
            if x.abs() > 24. && x.abs() < 30. && y.abs() < 13. && ((v + 1.) % 4.) < 2.8 {
                c = if y > 1. {
                    [55, 124, 145]
                } else {
                    [83, 214, 220]
                }
            }
            for (a, b) in [(-1., 1.), (1., -1.)] {
                let (h, k) = (a * x, b * y);
                let s = h + 0.6 * k;
                if (-2.0..18.0).contains(&k) && s > -3.2 && s < 9.0 - k * 0.61 && h + 1.6 * k < 23.0
                {
                    c = [247, 183, 35];
                }
                if (-1.0..16.0).contains(&k) && s > -2. && s < 7.7 - k * 0.58 && h + 1.6 * k < 21.8
                {
                    c = [255, 250, 197];
                }
            }
            if x.abs() > 27. && y.abs() > 17. {
                c = [255, 190, 52];
            }
        }
        *p = Rgb(c);
    }
    icon
}
