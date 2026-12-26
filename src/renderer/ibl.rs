//! Image-based lighting. A sky cubemap is built once at startup: `assets/hdri/sky.hdr` or
//! `assets/hdri/sky.ktx2` when present, otherwise a procedural overcast sky. Bevy's
//! `GeneratedEnvironmentMapLight` filters it on the GPU (irradiance, GGX mip chain, and the
//! BRDF LUT), and the main and mirror cameras share the result.

use std::path::PathBuf;

use bevy::{
    color::LinearRgba,
    image::{CompressedImageFormats, Image, ImageSampler, ImageType},
    light::{EnvironmentMapLight, GeneratedEnvironmentMapLight},
    math::Vec3,
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDimension, TextureFormat, TextureUsages, TextureViewDescriptor,
        TextureViewDimension,
    },
    asset::RenderAssetUsages,
};

use super::{MainCamera, MirrorCamera};

/// Edge length of the procedural cube faces. Filtering runs on the GPU, so this only sets
/// the resolution of the sharpest reflection source.
const CUBE_SIZE: u32 = 128;

/// Image-based light, shared by the main and mirror cameras. `intensity` is in cd/m² and is
/// exposed like the rest of the scene. Set `enabled` to false to bypass it without rebuilding.
#[derive(Resource, Clone, Copy, Debug)]
pub struct IblSettings {
    pub enabled: bool,
    pub intensity: f32,
}

impl Default for IblSettings {
    fn default() -> Self {
        // Sky radiance is about 0.3 in linear units; 614 is 1 / (1.2 * 2^9), the factor that
        // exposure ev100 9 applies. That gives roughly the dome's brightness as light.
        Self { enabled: true, intensity: 614.0 }
    }
}

/// The filtered source; both cameras read the same generated maps.
#[derive(Resource)]
struct SkyCube(Handle<Image>);

pub struct IblPlugin;

impl Plugin for IblPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<IblSettings>()
            .add_systems(Startup, build_sky)
            .add_systems(Update, (attach_ibl, share_ibl, apply_ibl).chain());
    }
}

fn build_sky(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let image = load_hdri().unwrap_or_else(|| fill_cube(CUBE_SIZE, sky));
    commands.insert_resource(SkyCube(images.add(image)));
}

/// Loads `hdri/sky.hdr` (equirectangular, converted to a cube) or `hdri/sky.ktx2` (must
/// already be a square power-of-two cube of 6 layers in `Rgba16Float`). Returns `None` when
/// neither loads, so the caller falls back silently.
fn load_hdri() -> Option<Image> {
    let root = PathBuf::from(crate::asset_dir());
    let hdr = std::fs::read(root.join("hdri/sky.hdr"))
        .ok()
        .and_then(|bytes| decode(&bytes, "hdr"));
    if let Some(src) = hdr {
        return Some(equirect_to_cube(&src, CUBE_SIZE));
    }
    let ktx = std::fs::read(root.join("hdri/sky.ktx2")).ok()?;
    let mut image = decode(&ktx, "ktx2")?;
    let size = image.texture_descriptor.size;
    let valid = size.width == size.height
        && size.width.is_power_of_two()
        && size.width <= 8192
        && size.depth_or_array_layers == 6
        && image.texture_descriptor.format == TextureFormat::Rgba16Float;
    if !valid {
        return None;
    }
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    image.texture_view_descriptor =
        Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
    Some(image)
}

fn decode(bytes: &[u8], extension: &str) -> Option<Image> {
    Image::from_buffer(
        bytes,
        ImageType::Extension(extension),
        CompressedImageFormats::NONE,
        false,
        ImageSampler::linear(),
        RenderAssetUsages::RENDER_WORLD,
    )
    .ok()
}

/// Attaches the generator to the main camera once. The mirror copies its result below.
fn attach_ibl(
    mut commands: Commands,
    sky: Res<SkyCube>,
    settings: Res<IblSettings>,
    cameras: Query<
        Entity,
        (With<MainCamera>, Without<GeneratedEnvironmentMapLight>, Without<EnvironmentMapLight>),
    >,
) {
    for entity in &cameras {
        commands.entity(entity).insert(GeneratedEnvironmentMapLight {
            environment_map: sky.0.clone(),
            intensity: effective(&settings),
            ..default()
        });
    }
}

/// Gives the mirror camera the main camera's filtered maps, so reflections see the same sky.
fn share_ibl(
    mut commands: Commands,
    main: Query<&EnvironmentMapLight, With<MainCamera>>,
    mirror: Query<Entity, (With<MirrorCamera>, Without<EnvironmentMapLight>)>,
) {
    let Ok(light) = main.single() else { return };
    for entity in &mirror {
        commands.entity(entity).insert(light.clone());
    }
}

/// Writes the enabled flag and intensity into both cameras. The generator copies its
/// intensity only once, so this is the only place it changes afterwards.
fn apply_ibl(
    settings: Res<IblSettings>,
    mut lights: Query<&mut EnvironmentMapLight, Or<(With<MainCamera>, With<MirrorCamera>)>>,
) {
    let target = effective(&settings);
    for mut light in &mut lights {
        if light.intensity != target {
            light.intensity = target;
        }
    }
}

fn effective(settings: &IblSettings) -> f32 {
    if settings.enabled { settings.intensity.max(0.0) } else { 0.0 }
}

/// Overcast sky radiance for a unit direction. The colours and the smoothstep match
/// `assets/shaders/dome.wesl`. The horizon gets a small glow, and below the horizon the
/// value is halved so ground reflections read darker than the sky.
pub fn sky(dir: Vec3) -> LinearRgba {
    let y = dir.y;
    let horizon = Vec3::new(0.30, 0.38, 0.46);
    let zenith = Vec3::new(0.11, 0.15, 0.20);
    let t = smoothstep(0.0, 0.7, y);
    let glow = 0.12 * (1.0 - smoothstep(0.0, 0.35, y.abs()));
    let base = horizon.lerp(zenith, t) + Vec3::splat(glow);
    let c = if y < 0.0 { base * 0.5 } else { base };
    LinearRgba::rgb(c.x, c.y, c.z)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Direction through texel centre `(u, v)` in `[-1, 1]` on a cube face. Faces are in wgpu
/// layer order: +X, -X, +Y, -Y, +Z, -Z, with `v` running down the image.
fn face_direction(face: u32, u: f32, v: f32) -> Vec3 {
    match face {
        0 => Vec3::new(1.0, -v, -u),
        1 => Vec3::new(-1.0, -v, u),
        2 => Vec3::new(u, 1.0, v),
        3 => Vec3::new(u, -1.0, -v),
        4 => Vec3::new(u, -v, 1.0),
        _ => Vec3::new(-u, -v, -1.0),
    }
}

fn texel_to_uv(index: u32, size: u32) -> f32 {
    2.0 * (index as f32 + 0.5) / size as f32 - 1.0
}

/// Builds a 6-layer `Rgba16Float` cube by evaluating `radiance` at each texel's direction.
fn fill_cube(size: u32, radiance: impl Fn(Vec3) -> LinearRgba) -> Image {
    let mut image = Image::new_fill(
        Extent3d { width: size, height: size, depth_or_array_layers: 6 },
        TextureDimension::D2,
        &[0; 8],
        TextureFormat::Rgba16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    image.texture_view_descriptor =
        Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
    for face in 0..6 {
        for y in 0..size {
            for x in 0..size {
                let dir = face_direction(face, texel_to_uv(x, size), texel_to_uv(y, size));
                // Cannot fail: coordinates are in range and the format is Rgba16Float.
                let _ = image.set_color_at_3d(x, y, face, radiance(dir.normalize()).into());
            }
        }
    }
    image
}

/// Resamples an equirectangular HDRI into a cube with nearest-texel lookups. Row 0 is up
/// and column 0 is -X at lon = -PI, following the usual lat-long layout.
fn equirect_to_cube(src: &Image, size: u32) -> Image {
    let width = src.texture_descriptor.size.width.max(1);
    let height = src.texture_descriptor.size.height.max(1);
    fill_cube(size, |dir| {
        let lon = dir.z.atan2(dir.x);
        let lat = dir.y.clamp(-1.0, 1.0).asin();
        let x = (((lon / std::f32::consts::TAU) + 0.5) * width as f32) as u32;
        let y = ((0.5 - lat / std::f32::consts::PI) * height as f32) as u32;
        let color = src
            .get_color_at(x.min(width - 1), y.min(height - 1))
            .unwrap_or(bevy::color::Color::BLACK);
        color.into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sky_horizon_is_brighter_than_zenith_and_matches_dome() {
        let zenith = sky(Vec3::Y);
        let horizon = sky(Vec3::X);
        assert!(horizon.red > zenith.red && horizon.green > zenith.green && horizon.blue > zenith.blue);
        assert!((zenith.red - 0.11).abs() < 1e-5);
        assert!((zenith.green - 0.15).abs() < 1e-5);
        assert!((zenith.blue - 0.20).abs() < 1e-5);
        assert!(sky(Vec3::NEG_Y).red < horizon.red);
    }

    #[test]
    fn cube_face_centres_point_along_their_axis() {
        let axes = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];
        for (face, axis) in axes.iter().enumerate() {
            assert!(face_direction(face as u32, 0.0, 0.0).abs_diff_eq(*axis, 1e-6));
        }
    }
}
