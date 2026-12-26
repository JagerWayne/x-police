//! Tileable PBR maps synthesised at startup: no texture files ship with the game.

use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor},
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

pub const SIZE: u32 = 256;

pub fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393)
        ^ (y as u32).wrapping_mul(668_265_263)
        ^ seed.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

/// Value noise that wraps every `period` cells, so it tiles.
fn noise(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    let (x, y) = (u * period as f32, v * period as f32);
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x.fract(), y.fract());
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let at = |a: i32, b: i32| hash(a.rem_euclid(period), b.rem_euclid(period), seed);
    let top = at(ix, iy).lerp(at(ix + 1, iy), sx);
    let bottom = at(ix, iy + 1).lerp(at(ix + 1, iy + 1), sx);
    top.lerp(bottom, sy)
}

fn fbm(u: f32, v: f32, period: i32, seed: u32) -> f32 {
    (0..4)
        .map(|o| noise(u, v, period << o, seed + o) * 0.5f32.powi(o as i32 + 1))
        .sum::<f32>()
        / 0.9375
}

/// Builds a repeating, mipmapped image from a per-texel function.
pub fn image(
    images: &mut Assets<Image>,
    srgb: bool,
    texel: impl Fn(f32, f32) -> [f32; 4],
) -> Handle<Image> {
    let mut level: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|i| {
            let uv = ((i % SIZE) as f32 / SIZE as f32, (i / SIZE) as f32 / SIZE as f32);
            texel(uv.0, uv.1).map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8)
        })
        .collect();
    let mut data = level.clone();
    let mut size = SIZE as usize;
    let mut levels = 1;
    while size > 1 {
        let half = size / 2;
        let next: Vec<u8> = (0..half * half * 4)
            .map(|i| {
                let (x, y, c) = ((i / 4) % half, (i / 4) / half, i % 4);
                let at = |dx: usize, dy: usize| level[((y * 2 + dy) * size + x * 2 + dx) * 4 + c] as u16;
                ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4) as u8
            })
            .collect();
        data.extend_from_slice(&next);
        level = next;
        size = half;
        levels += 1;
    }

    let mut image = Image::new_uninit(
        Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
        TextureDimension::D2,
        if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm },
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.mip_level_count = levels;
    image.data = Some(data);
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    });
    images.add(image)
}

fn normal_from(images: &mut Assets<Image>, strength: f32, height: impl Fn(f32, f32) -> f32) -> Handle<Image> {
    let step = 1.0 / SIZE as f32;
    image(images, false, move |u, v| {
        let dx = (height((u + step).fract(), v) - height((u + 1.0 - step).fract(), v)) * strength;
        let dy = (height(u, (v + step).fract()) - height(u, (v + 1.0 - step).fract())) * strength;
        let n = vec3(-dx, -dy, 1.0).normalize() * 0.5 + 0.5;
        [n.x, n.y, n.z, 1.0]
    })
}

fn asphalt_rough(u: f32, v: f32) -> f32 {
    // Low-frequency noise picks where water pools.
    let puddle = ((fbm(u, v, 4, 11) - 0.5) * 6.0).clamp(0.0, 1.0);
    0.04f32.lerp(0.38 + fbm(u, v, 32, 3) * 0.35, puddle)
}

pub fn asphalt(images: &mut Assets<Image>, repeat: f32) -> StandardMaterial {
    let color = image(images, true, |u, v| {
        // Slate grey, a shade lighter than wet black so the lane lines read.
        let g = 0.13 + fbm(u, v, 24, 1) * 0.08 - (1.0 - asphalt_rough(u, v)) * 0.03;
        [g * 0.94, g, g * 1.05, 1.0]
    });
    // glTF packing: green = roughness, blue = metallic.
    let rough = image(images, false, |u, v| [1.0, asphalt_rough(u, v), 0.15, 1.0]);
    let occlusion = image(images, false, |u, v| {
        let ao = 0.75 + 0.25 * fbm(u, v, 16, 9);
        [ao, ao, ao, 1.0]
    });
    let normal = normal_from(images, 1.6, |u, v| fbm(u, v, 48, 5) * (asphalt_rough(u, v) * 1.6).min(1.0));
    StandardMaterial {
        base_color_texture: Some(color),
        metallic_roughness_texture: Some(rough),
        normal_map_texture: Some(normal),
        occlusion_texture: Some(occlusion),
        perceptual_roughness: 1.0,
        metallic: 1.0,
        uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(repeat)),
        ..default()
    }
}

/// What a facade tile shows at a point.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Wall,
    Frame,
    Glass,
}

/// A facade tile is 8 x 8 cells: one window per cell, one floor per row.
/// Glass sits in an aluminium frame with a mullion down the middle. The mullion is
/// wide enough to survive mipmapping at 32 texels per cell.
fn window_part(u: f32, v: f32) -> Part {
    let (fx, fy) = ((u * 8.0).fract(), (v * 8.0).fract());
    if !((0.15..0.85).contains(&fx) && (0.2..0.75).contains(&fy)) {
        Part::Wall
    } else if !((0.2..0.8).contains(&fx) && (0.25..0.7).contains(&fy)) || (0.44..0.56).contains(&fx) {
        Part::Frame
    } else {
        Part::Glass
    }
}

/// The concrete slab edge at the bottom of each floor.
fn slab_edge(v: f32) -> bool {
    (v * 8.0).fract() < 0.12
}

/// A facade tile of concrete, glass and frames. `wall` tints the concrete (muted, around 1.0),
/// `tint` colours the lit windows and `lit` is the share of windows with a light on.
pub fn facade(images: &mut Assets<Image>, wall: [f32; 3], tint: [f32; 3], lit: f32, seed: u32) -> StandardMaterial {
    let color = image(images, true, |u, v| {
        let g = match window_part(u, v) {
            Part::Glass => {
                let h = hash((u * 8.0) as i32, (v * 8.0) as i32, seed);
                let g = 0.06 + 0.03 * h;
                return [g, g * 1.1, g * 1.3, 1.0];
            }
            Part::Frame => 0.6,
            Part::Wall => 0.44 + 0.1 * fbm(u, v, 8, seed) + if slab_edge(v) { 0.05 } else { 0.0 },
        };
        [g * wall[0], g * wall[1], g * wall[2], 1.0]
    });
    let emissive = image(images, true, move |u, v| {
        let (cx, cy) = ((u * 8.0) as i32, (v * 8.0) as i32);
        if window_part(u, v) != Part::Glass || hash(cx, cy, seed) > lit {
            return [0.0, 0.0, 0.0, 1.0];
        }
        let level = 0.35 + 0.65 * hash(cx, cy, seed + 1);
        // Emissive is ~400 at full level, so the scene tone-maps it to a lit window, not a flare.
        // Blinds and silhouettes keep lit windows from looking flat.
        let blind = 0.7 + 0.3 * noise(u, v, 64, seed + 2);
        let cold = hash(cx, cy, seed + 3) > 0.85;
        let c = if cold { [0.6, 0.8, 1.0] } else { tint };
        [c[0] * level * blind, c[1] * level * blind, c[2] * level * blind, 1.0]
    });
    // Glass recessed, frames and slabs proud.
    let normal = normal_from(images, 2.5, |u, v| match window_part(u, v) {
        Part::Glass => 0.0,
        Part::Frame => 0.6,
        Part::Wall if slab_edge(v) => 0.8,
        Part::Wall => 0.5,
    });
    let rough = image(images, false, |u, v| match window_part(u, v) {
        Part::Glass => [1.0, 0.1, 0.5, 1.0],
        Part::Frame => [1.0, 0.45, 0.1, 1.0],
        Part::Wall => [1.0, 0.85, 0.0, 1.0],
    });
    let occlusion = image(images, false, |u, v| {
        let ao = match window_part(u, v) {
            Part::Glass => 0.5,
            Part::Frame => 0.85,
            Part::Wall if slab_edge(v) => 0.8,
            Part::Wall => 1.0,
        };
        [ao, ao, ao, 1.0]
    });
    StandardMaterial {
        base_color_texture: Some(color),
        emissive_texture: Some(emissive),
        emissive_exposure_weight: 1.0, emissive: LinearRgba::rgb(1300.0, 1300.0, 1300.0),
        metallic_roughness_texture: Some(rough),
        normal_map_texture: Some(normal),
        occlusion_texture: Some(occlusion),
        perceptual_roughness: 1.0,
        // Metal comes from the texture's blue channel: 0 for concrete, 0.5 for glass.
        metallic: 1.0,
        ..default()
    }
}

/// Blocky invented glyphs inside a frame. `cols` x `rows` glyphs fill the sign, so
/// the grid matches the sign's proportions.
pub fn neon_sign(images: &mut Assets<Image>, color: LinearRgba, seed: u32, cols: f32, rows: f32) -> StandardMaterial {
    let mask = image(images, true, move |u, v| {
        let frame = !(0.04..0.96).contains(&u) || !(0.04..0.96).contains(&v);
        let (gx, gy) = (u * cols, v * rows);
        let (px, py) = ((gx.fract() * 5.0) as i32, (gy.fract() * 5.0) as i32);
        let glyph = (1..4).contains(&px)
            && (1..4).contains(&py)
            && hash(px + gx as i32 * 7, py + gy as i32 * 5, seed) > 0.45;
        let on = if frame || glyph { 1.0 } else { 0.04 };
        [on, on, on, 1.0]
    });
    StandardMaterial {
        base_color: Color::BLACK,
        emissive_exposure_weight: 1.0, emissive: color * 2000.0,
        emissive_texture: Some(mask),
        ..default()
    }
}

/// A procedurally drawn advert: bars, a disc and a frame, on a dark screen.
pub fn billboard(images: &mut Assets<Image>, seed: u32) -> StandardMaterial {
    let palette = [[1.0, 0.25, 0.6], [0.1, 0.85, 1.0], [1.0, 0.6, 0.15], [0.45, 1.0, 0.3]];
    let accent = palette[seed as usize % 4];
    let other = palette[(seed as usize + 1) % 4];
    let art = image(images, true, move |u, v| {
        let frame = !(0.03..0.97).contains(&u) || !(0.04..0.96).contains(&v);
        let slot = (u * 6.0).fract();
        let height = 0.2 + 0.5 * hash((u * 6.0) as i32, 0, seed);
        let in_bar = (0.2..0.8).contains(&slot) && 1.0 - v < height;
        let disc = (u - 0.72).hypot(v - 0.4) < 0.2;
        let c = if frame {
            [0.45, 0.45, 0.5]
        } else if disc {
            accent
        } else if in_bar {
            other
        } else {
            [0.03, 0.04, 0.08]
        };
        // Scan lines, so it reads as a screen.
        let scan = if (v * 128.0) as i32 % 2 == 0 { 0.85 } else { 1.0 };
        [c[0] * scan, c[1] * scan, c[2] * scan, 1.0]
    });
    StandardMaterial {
        base_color_texture: Some(art.clone()),
        emissive_texture: Some(art),
        emissive_exposure_weight: 1.0, emissive: LinearRgba::rgb(600.0, 600.0, 600.0),
        perceptual_roughness: 0.7,
        ..default()
    }
}
