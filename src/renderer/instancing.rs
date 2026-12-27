//! GPU-instanced rooftop clutter: vents, AC units, crates and pipe runs. Every piece
//! shares one of four meshes and one bindless material, so Bevy batches them into a
//! handful of draws. Each piece's `MeshTag` seed drives its tint in `clutter.wesl`.

use std::f32::consts::{FRAC_PI_2, TAU};

use bevy::{
    light::NotShadowCaster,
    mesh::MeshTag,
    pbr::{ExtendedMaterial, MaterialExtension, MaterialPlugin},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

use crate::world::{
    Rooftops,
    collision::{Aabb, Colliders},
};

/// Hard cap on pieces: each one is an entity Bevy extracts and culls every frame.
const MAX_PIECES: usize = 900;
/// Pieces per square metre of roof.
const DENSITY: f32 = 0.2;
/// Piece centres stay this close to the roof centre. Flat roofs are over 6 m wide.
const ROOF_REACH: f32 = 2.0;
const MIN_SPACING: f32 = 2.4;

/// Piece sizes: crate, vent stack, AC unit, pipe run (lying along x).
const KINDS: [Vec3; 4] = [vec3(0.9, 0.9, 0.9), vec3(1.1, 0.8, 1.1), vec3(1.8, 1.1, 1.2), vec3(2.4, 0.4, 0.4)];

pub struct InstancingPlugin;

impl Plugin for InstancingPlugin {
    fn build(&self, app: &mut App) {
        // PostStartup runs after the world's Startup generation has filled `Rooftops`.
        app.add_plugins(MaterialPlugin::<ClutterMaterial>::default())
            .add_systems(PostStartup, spawn_clutter);
    }
}

pub type ClutterMaterial = ExtendedMaterial<StandardMaterial, ClutterTint>;

// No data of its own: the shader tints each piece from its `MeshTag`. Bindless on desktop like
// `WindowLights`; Android is plain, for the same mixed-layout reason (see renderer/mod.rs).
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
#[cfg_attr(not(target_os = "android"), data(50, Vec4, binding_array(101)))]
#[cfg_attr(target_os = "android", data(50, Vec4))]
#[cfg_attr(not(target_os = "android"), bindless(index_table(range(50..51), binding(100))))]
pub struct ClutterTint {}

impl From<&ClutterTint> for Vec4 {
    fn from(_: &ClutterTint) -> Self {
        Vec4::ZERO
    }
}

impl MaterialExtension for ClutterTint {
    fn fragment_shader() -> ShaderRef {
        "shaders/clutter.wesl".into()
    }
}

/// Procedural scatter: points in a disc, dart-thrown so none is closer than `min_spacing`.
#[derive(Clone, Copy, Debug)]
pub struct Scatter {
    /// Points per square metre of the disc.
    pub density: f32,
    pub radius: f32,
    pub min_spacing: f32,
    pub seed: u32,
}

/// Offsets from the disc centre. Gives up after a bounded number of tries, so it may
/// return fewer points than the density asks for when the disc is too crowded.
pub fn scatter(spec: Scatter) -> Vec<Vec2> {
    let radius = spec.radius.max(0.0);
    let target = (spec.density.max(0.0) * std::f32::consts::PI * radius * radius).round() as usize;
    let mut rng = Xorshift(spec.seed.max(1));
    let mut points = Vec::with_capacity(target);
    for _ in 0..target * 30 {
        if points.len() == target {
            break;
        }
        let r = radius * rng.unit().sqrt();
        let p = Vec2::from_angle(rng.unit() * TAU) * r;
        if points.iter().all(|q: &Vec2| q.distance(p) >= spec.min_spacing) {
            points.push(p);
        }
    }
    points
}

struct Xorshift(u32);

impl Xorshift {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// Integer hash for per-piece choices (kind, turn, tag).
fn mix(v: u32) -> u32 {
    let h = v.wrapping_mul(2_246_822_519);
    let h = (h ^ (h >> 15)).wrapping_mul(3_266_489_917);
    h ^ (h >> 16)
}

fn spawn_clutter(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ClutterMaterial>>,
    rooftops: Res<Rooftops>,
    mut colliders: ResMut<Colliders>,
) {
    let phone = crate::touch::enabled();
    let handles: Vec<Handle<Mesh>> =
        KINDS.iter().map(|s| meshes.add(Cuboid::new(s.x, s.y, s.z))).collect();
    let material = materials.add(ClutterMaterial {
        base: StandardMaterial {
            base_color: Color::srgb(0.42, 0.42, 0.44),
            perceptual_roughness: 0.85,
            ..default()
        },
        extension: ClutterTint {},
    });

    let mut boxes = Vec::new();
    'roofs: for (index, roof) in rooftops.0.iter().enumerate() {
        // Avenue-edge ledges have a horizontal face direction with an x part; keep them bare.
        if roof.face.x != 0.0 {
            continue;
        }
        let seed = (index as u32).wrapping_mul(2_654_435_761).wrapping_add(1);
        let spec = Scatter { density: DENSITY, radius: ROOF_REACH, min_spacing: MIN_SPACING, seed };
        for offset in scatter(spec) {
            if boxes.len() == MAX_PIECES {
                break 'roofs;
            }
            let tag = mix(seed ^ (boxes.len() as u32).wrapping_mul(0x9E37_79B9));
            let kind = (tag % KINDS.len() as u32) as usize;
            let turn = mix(tag) % 4;
            let size = KINDS[kind];
            // Quarter turns keep each collision box exact: swap its footprint on odd turns.
            let footprint = if turn % 2 == 1 { vec3(size.z, size.y, size.x) } else { size };
            let center = roof.at + vec3(offset.x, size.y / 2.0, offset.y);
            commands
                .spawn((
                    Mesh3d(handles[kind].clone()),
                    MeshMaterial3d(material.clone()),
                    Transform::from_translation(center)
                        .with_rotation(Quat::from_rotation_y(turn as f32 * FRAC_PI_2)),
                    MeshTag::new(tag),
                    NotShadowCaster,
                ))
                .insert_if(crate::world::lod(0.0, 110.0), || phone);
            boxes.push(Aabb::new(center, footprint));
        }
    }

    // Pieces are solid: the player can land on or bump into them.
    let mut all = std::mem::take(&mut colliders.boxes);
    all.extend(&boxes);
    let capsules = std::mem::take(&mut colliders.capsules);
    *colliders = Colliders::new(all, capsules);
    info!("rooftop clutter: {} pieces", boxes.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(density: f32, seed: u32) -> Scatter {
        Scatter { density, radius: 2.0, min_spacing: 0.8, seed }
    }

    #[test]
    fn zero_density_yields_nothing() {
        assert!(scatter(spec(0.0, 7)).is_empty());
        assert!(scatter(spec(-1.0, 7)).is_empty());
    }

    #[test]
    fn points_stay_in_disc_and_respect_min_spacing() {
        for seed in 1..50 {
            let points = scatter(spec(0.5, seed));
            assert!(!points.is_empty(), "seed {seed} placed nothing");
            for (i, p) in points.iter().enumerate() {
                assert!(p.length() <= 2.0 + 1e-4, "outside disc: {p}");
                for q in &points[..i] {
                    assert!(p.distance(*q) >= 0.8 - 1e-4, "too close: {p} {q}");
                }
            }
        }
    }

    #[test]
    fn crowded_disc_stops_short_of_density() {
        // Ten points per square metre cannot fit at 0.8 m spacing; the generator must stop.
        let points = scatter(spec(10.0, 3));
        assert!(points.len() < (10.0 * std::f32::consts::PI * 4.0) as usize);
    }
}
