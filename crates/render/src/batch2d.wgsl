// The 2D interface batch: instanced quads in screen pixels.
//
// WebGL2 core path only: one uniform block, plain textures read with
// textureLoad, per-instance integer vertex attributes, vertices from the
// vertex index. No samplers, storage buffers, compute or indirect draws.
//
// Modes (bits 0..6, must match batch2d.rs; bit 7 = HD physical sampling):
//   0 solid:  the instance colour
//   1 sprite: atlas index through a palette row; index 0 is transparent
//   2 glyph:  atlas index 0 is transparent, any other index the colour
//   3 image:  an RGBA image texel (HD: exact Grid-first physical map blit)
//   4 RGBA sprite: consecutive RGBA texels from palettes (legacy) or bound
//                  group-1 icon page (HD)

struct Screen {
    size: vec2<f32>,
    display_factor: u32,
    map_scale: u32,
};

@group(0) @binding(0) var<uniform> screen: Screen;
// R8Uint: the atlas of palette indices (sprites and glyphs).
@group(0) @binding(1) var atlas: texture_2d<u32>;
// RGBA8: 256 columns × one row per palette.
@group(0) @binding(2) var palettes: texture_2d<f32>;
// RGBA8: the image or HD icon page of this run (a 1 × 1 dummy when none).
@group(1) @binding(0) var image: texture_2d<f32>;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) src: vec4<i32>,
    @location(2) @interpolate(flat) dsize: vec2<i32>,
    @location(3) @interpolate(flat) rgba: u32,
    @location(4) @interpolate(flat) mode_row: u32,
    @location(5) @interpolate(flat) full_dst: vec4<i32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vertex: u32,
    @location(0) dst: vec4<i32>,
    @location(1) src: vec4<i32>,
    @location(2) rgba: u32,
    @location(3) mode_row: u32,
    @location(4) full_dst: vec4<i32>,
) -> VsOut {
    let cx = f32((vertex == 1u) || (vertex == 4u) || (vertex == 5u));
    let cy = f32((vertex == 2u) || (vertex == 3u) || (vertex == 5u));
    let corner = vec2<f32>(cx, cy);
    let size = vec2<f32>(dst.zw);
    let px = vec2<f32>(dst.xy) + corner * size;
    var out: VsOut;
    out.position = vec4<f32>(px.x / screen.size.x * 2.0 - 1.0, 1.0 - px.y / screen.size.y * 2.0, 0.0, 1.0);
    out.local = corner * size;
    out.src = src;
    out.dsize = dst.zw;
    out.rgba = rgba;
    out.mode_row = mode_row;
    out.full_dst = full_dst;
    return out;
}

fn unpack(c: u32) -> vec4<f32> {
    return vec4<f32>(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u), f32(c >> 24u)) / 255.0;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let mode = in.mode_row & 127u;
    let hd = (in.mode_row & 128u) != 0u;
    let row = i32(in.mode_row >> 8u);
    if (mode == 0u) {
        return unpack(in.rgba);
    }
    if (hd && mode == 3u) {
        let f = max(i32(screen.display_factor), 1);
        let s = max(i32(screen.map_scale), 1);
        let p = max(vec2<i32>(floor(in.position.xy)) - f * in.full_dst.xy, vec2<i32>(0));
        let d = p / f;
        let r = p - d * f;
        let v = max(in.src.zw / s, vec2<i32>(1));
        let world = ((2 * d + vec2<i32>(1)) * v) / (2 * max(in.full_dst.zw, vec2<i32>(1)));
        let sub = ((2 * r + vec2<i32>(1)) * s) / (2 * f);
        let texel = in.src.xy + clamp(world * s + sub, vec2<i32>(0), in.src.zw - vec2<i32>(1));
        return textureLoad(image, texel, 0);
    }
    if (hd && mode == 4u) {
        let f = max(i32(screen.display_factor), 1);
        let p = max(vec2<i32>(floor(in.position.xy)) - f * in.full_dst.xy, vec2<i32>(0));
        let t = ((2 * p + vec2<i32>(1)) * in.src.zw) / (2 * max(in.full_dst.zw, vec2<i32>(1)) * f);
        let texel = in.src.xy + clamp(t, vec2<i32>(0), in.src.zw - vec2<i32>(1));
        return textureLoad(image, texel, 0);
    }
    // Same integer pixel centres as batch2d::texel. On a downscaled
    // image, a float reciprocal can round a texel boundary one pixel low.
    let l = vec2<i32>(floor(in.local));
    let t = ((2 * l + vec2<i32>(1)) * in.src.zw) / (2 * in.dsize);
    let texel = in.src.xy + clamp(t, vec2<i32>(0, 0), in.src.zw - vec2<i32>(1, 1));
    if (mode == 3u) {
        return textureLoad(image, texel, 0);
    }
    if (mode == 4u) {
        let at = texel.y * i32(in.rgba) + texel.x;
        return textureLoad(palettes, vec2<i32>(at % 256, row + at / 256), 0);
    }
    let index = textureLoad(atlas, texel, 0).r;
    if (index == 0u) {
        discard;
    }
    if (mode == 2u) {
        return unpack(in.rgba);
    }
    return textureLoad(palettes, vec2<i32>(i32(index), row), 0);
}
