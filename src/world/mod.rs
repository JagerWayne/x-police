//! The domed megacity: a few shared meshes and materials, placed thousands of
//! times, which Bevy batches into instanced draws.

pub mod collision;
mod geometry;

use bevy::{
    camera::visibility::{RenderLayers, VisibilityRange},
    light::{CascadeShadowConfigBuilder, NotShadowCaster, VolumetricLight},
    mesh::MeshBuilder as _,
    prelude::*,
};

use crate::renderer::{
    DomeMaterial, FacadeMaterial, ROAD_LAYER, Reflection, VIEW_DISTANCE, WetExtension, WetMaterial, WindowLights, textures,
};
use collision::{Aabb, Capsule, Colliders, DOME_RADIUS};
use geometry::MeshBuilder;

/// Phone-only distance band, in metres from the camera: visible from `from` to `to`. Callers
/// insert it with `insert_if(.., || phone)`, so desktop never gets the component. Measured to
/// the bounds centre, so a tall tower is not judged from its ground origin.
pub fn lod(from: f32, to: f32) -> VisibilityRange {
    VisibilityRange { use_aabb: true, ..VisibilityRange::abrupt(from, to) }
}

/// Half width of the central patrol avenue. Nothing stands in it below y = 20.
pub const AVENUE: f32 = 22.0;
const PITCH: f32 = 44.0;
const BLOCK: f32 = 28.0;
const CITY_RADIUS: f32 = 390.0;
/// Where the fleeing carrier escapes.
pub const TUNNEL_Z: f32 = -330.0;
/// Avenue-side towers step out this far, so their ledges stay clear of the avenue.
const AVENUE_SETBACK: f32 = 0.8;
const FACES: [Vec3; 4] = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];

/// Street centre lines, for traffic.
pub fn street_x(k: i32) -> f32 {
    match k {
        0 => 0.0,
        k => k.signum() as f32 * (58.0 + (k.abs() - 1) as f32 * PITCH),
    }
}
pub fn street_z(k: i32) -> f32 {
    22.0 + k as f32 * PITCH
}

#[derive(Component)]
struct Searchlight {
    phase: f32,
}

/// A surface the mission can put hazards on: `at` is its centre at the top, `face` the
/// horizontal direction it looks out of (towards the avenue, for podiums).
pub struct Rooftop {
    pub at: Vec3,
    pub face: Vec3,
}

/// Low roofs, published by `generate`.
#[derive(Resource, Default)]
pub struct Rooftops(pub Vec<Rooftop>);

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Colliders>()
            .init_resource::<Rooftops>()
            .add_systems(Startup, generate)
            .add_systems(Update, sweep_searchlights);
    }
}

struct Rng(u32);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(1);
        textures::hash(self.0 as i32, 17, 99)
    }
    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.f()
    }
    fn pick(&mut self, n: usize) -> usize {
        ((self.f() * n as f32) as usize).min(n - 1)
    }
}

struct Building {
    walls: Handle<Mesh>,
    roofs: Handle<Mesh>,
    /// Concrete ledges, pilasters and cornices.
    trim: Handle<Mesh>,
    /// Wall units, pipes and braces.
    metal: Handle<Mesh>,
    /// (size, base height) of each stacked tier.
    tiers: Vec<(Vec3, f32)>,
    /// Wall units that stand off the facade, as (centre, size) in local space.
    units: Vec<(Vec3, Vec3)>,
}

fn building_variants(meshes: &mut Assets<Mesh>, rng: &mut Rng) -> Vec<Building> {
    (0..14)
        .map(|i| {
            let width = rng.range(7.0, 9.0);
            let depth = rng.range(7.0, 9.0);
            let height = 18.0 + (i % 7) as f32 * 11.0 + rng.range(0.0, 9.0);
            let tiers = match i % 3 {
                // Slab.
                0 => vec![(vec3(width, height, depth), 0.0)],
                // Stepped tower.
                1 => vec![
                    (vec3(width, height * 0.55, depth), 0.0),
                    (vec3(width * 0.75, height * 0.35, depth * 0.75), height * 0.55),
                    (vec3(width * 0.45, height * 0.3, depth * 0.45), height * 0.9),
                ],
                // Podium and needle.
                _ => vec![
                    (vec3(width, 10.0, depth), 0.0),
                    (vec3(width * 0.55, height, depth * 0.55), 10.0),
                ],
            };
            let (mut walls, mut roofs) = (MeshBuilder::default(), MeshBuilder::default());
            let (mut trim, mut metal) = (MeshBuilder::default(), MeshBuilder::default());
            let mut units = Vec::new();
            for &(size, base) in &tiers {
                walls.tier(&mut roofs, size, base);
                units.extend(dress(&mut trim, &mut metal, rng, size, base));
            }
            Building {
                walls: meshes.add(walls.build(true)),
                roofs: meshes.add(roofs.build(false)),
                trim: meshes.add(trim.build(false)),
                metal: meshes.add(metal.build(false)),
                tiers,
                units,
            }
        })
        .collect()
}

/// Ledges, corner pilasters, wall units, pipes and braces for one tier, in the
/// building's local space.
fn dress(trim: &mut MeshBuilder, metal: &mut MeshBuilder, rng: &mut Rng, size: Vec3, base: f32) -> Vec<(Vec3, Vec3)> {
    let mut units = Vec::new();
    let (hx, hz) = (size.x / 2.0, size.z / 2.0);
    let top = base + size.y;
    // Floor slabs every 4 m, counted down from the top so they fall on the window rows
    // (UV rows also start at the top), a little proud of the walls.
    let mut y = top - 4.0;
    while y > base + 1.0 {
        trim.cuboid(vec3(0.0, y, 0.0), vec3(size.x + 0.5, 0.3, size.z + 0.5));
        y -= 4.0;
    }
    trim.cuboid(vec3(0.0, top, 0.0), vec3(size.x + 0.8, 0.5, size.z + 0.8));
    for (sx, sz) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        trim.cuboid(vec3(sx * hx, base + size.y / 2.0, sz * hz), vec3(0.7, size.y, 0.7));
    }
    // Wall units stick out 0.6 m, which keeps them clear of the avenue.
    for _ in 0..2 {
        let normal = FACES[rng.pick(4)];
        let along = rng.range(-0.3, 0.3);
        let y = rng.range(base + 2.0, (top - 2.0).max(base + 2.5));
        let (at, unit) = if normal.x != 0.0 {
            (vec3(normal.x * hx, y, along * size.z), vec3(0.6, 1.0, 1.4))
        } else {
            (vec3(along * size.x, y, normal.z * hz), vec3(1.4, 1.0, 0.6))
        };
        metal.cuboid(at + normal * 0.3, unit);
        units.push((at + normal * 0.3, unit));
    }
    if rng.f() < 0.7 {
        let normal = FACES[rng.pick(4)];
        let along = if rng.f() < 0.5 { -0.36 } else { 0.36 };
        let at = if normal.x != 0.0 {
            vec3(normal.x * hx, base, along * size.z)
        } else {
            vec3(along * size.x, base, normal.z * hz)
        };
        metal.beam(at, at + Vec3::Y * size.y, normal, 0.25);
    }
    // Lattice braces on the ground tier of the taller towers.
    if base == 0.0 && size.y > 14.0 && rng.f() < 0.6 {
        for normal in FACES {
            let point = |s: f32, y: f32| {
                if normal.x != 0.0 { vec3(normal.x * hx, y, s * hz) } else { vec3(s * hx, y, normal.z * hz) }
            };
            let (lo, hi) = (base + 1.0, base + size.y * 0.55);
            metal.beam(point(-0.9, lo), point(0.9, hi), normal, 0.2);
            metal.beam(point(0.9, lo), point(-0.9, hi), normal, 0.2);
        }
    }
    units
}

/// Thickness of a dome rib, in metres. At the dome's 430 m radius, anything thinner
/// is lost in the fog.
const RIB: f32 = 10.0;

/// A unit cube scaled and turned to lie between `a` and `b`, with its solid tube.
fn rib(commands: &mut Commands, cube: &Handle<Mesh>, material: &Handle<StandardMaterial>, a: Vec3, b: Vec3, capsules: &mut Vec<Capsule>) {
    capsules.push(Capsule { a, b, radius: RIB / 2.0 });
    let dir = (b - a).normalize_or_zero();
    let up = if dir.y.abs() > 0.99 { Vec3::X } else { Vec3::Y };
    commands.spawn((
        Mesh3d(cube.clone()),
        MeshMaterial3d(material.clone()),
        Transform::from_translation((a + b) / 2.0)
            .looking_to(dir, up)
            .with_scale(vec3(RIB, RIB, a.distance(b))),
        NotShadowCaster,
    ));
}

/// A point on the dome sphere: `alpha` is the height angle, `phi` the bearing.
fn dome_point(phi: f32, alpha: f32) -> Vec3 {
    430.0 * vec3(alpha.cos() * phi.cos(), alpha.sin(), alpha.cos() * phi.sin())
}

#[allow(clippy::too_many_arguments)]
fn generate(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut wet: ResMut<Assets<WetMaterial>>,
    mut domes: ResMut<Assets<DomeMaterial>>,
    mut facade_materials: ResMut<Assets<FacadeMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut colliders: ResMut<Colliders>,
    mut rooftops: ResMut<Rooftops>,
    reflection: Res<Reflection>,
) {
    let mut rng = Rng(7);
    let phone = crate::touch::enabled();
    // Solid geometry, collected here and handed to `Colliders` at the end.
    let mut solids: Vec<Aabb> = Vec::new();
    let mut capsules: Vec<Capsule> = Vec::new();
    // Six shared muted facades: concrete, stone, slate, charcoal, weathered and brick. Adjacent
    // towers pick different ones, so they separate in the fog without a material per building.
    let facades: Vec<_> = [
        ([1.0, 1.0, 1.0], [1.0, 0.7, 0.38], 0.18),
        ([1.65, 1.35, 0.95], [1.0, 0.62, 0.3], 0.15),
        ([0.66, 0.75, 0.88], [0.7, 0.85, 1.0], 0.12),
        ([0.34, 0.34, 0.35], [1.0, 0.7, 0.38], 0.18),
        ([1.9, 1.8, 1.6], [1.0, 0.62, 0.3], 0.15),
        ([1.5, 0.8, 0.58], [1.0, 0.7, 0.38], 0.15),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (wall, tint, lit))| {
        facade_materials.add(FacadeMaterial {
            base: textures::facade(&mut images, wall, tint, lit, 40 + i as u32 * 10),
            extension: WindowLights::default(),
        })
    })
    .collect();
    let concrete = materials.add(StandardMaterial {
        base_color: Color::srgb(0.5, 0.51, 0.53),
        perceptual_roughness: 0.85,
        ..default()
    });
    let roof = materials.add(StandardMaterial {
        base_color: Color::srgb(0.22, 0.23, 0.25),
        perceptual_roughness: 0.7,
        ..default()
    });
    let steel = materials.add(StandardMaterial {
        base_color: Color::srgb(0.42, 0.44, 0.47),
        perceptual_roughness: 0.45,
        metallic: 0.6,
        ..default()
    });
    let lane = materials.add(StandardMaterial {
        base_color: Color::srgb(0.62, 0.63, 0.6),
        perceptual_roughness: 0.5,
        ..default()
    });
    let leaves = materials.add(StandardMaterial {
        base_color: Color::srgb(0.12, 0.24, 0.14),
        perceptual_roughness: 0.9,
        ..default()
    });
    let glow = |materials: &mut Assets<StandardMaterial>, c: LinearRgba, k: f32| {
        materials.add(StandardMaterial { base_color: Color::BLACK, emissive_exposure_weight: 1.0, emissive: c * k, ..default() })
    };
    let amber = glow(&mut materials, LinearRgba::rgb(1.0, 0.55, 0.12), 3000.0);
    let red = glow(&mut materials, LinearRgba::rgb(1.0, 0.03, 0.02), 3600.0);
    let cyan = glow(&mut materials, LinearRgba::rgb(0.05, 0.8, 1.0), 1800.0);
    let neon = [
        LinearRgba::rgb(1.0, 0.05, 0.6),
        LinearRgba::rgb(0.05, 0.85, 1.0),
        LinearRgba::rgb(1.0, 0.45, 0.02),
        LinearRgba::rgb(0.3, 1.0, 0.2),
        LinearRgba::rgb(0.6, 0.15, 1.0),
    ];
    // Glyph grids matched to each sign's proportions: boards, tall tubes, shop strips.
    let signs: Vec<_> = neon
        .into_iter()
        .enumerate()
        .map(|(i, c)| materials.add(textures::neon_sign(&mut images, c, 200 + i as u32, 3.0, 4.0)))
        .collect();
    let tall_signs: Vec<_> = neon
        .into_iter()
        .enumerate()
        .map(|(i, c)| materials.add(textures::neon_sign(&mut images, c, 300 + i as u32, 1.0, 4.0)))
        .collect();
    let shop_signs: Vec<_> = neon
        .into_iter()
        .enumerate()
        .map(|(i, c)| materials.add(textures::neon_sign(&mut images, c, 400 + i as u32, 5.0, 1.0)))
        .collect();
    let billboards: Vec<_> = (0..4)
        .map(|i| materials.add(textures::billboard(&mut images, i)))
        .collect();

    let cube = meshes.add(Cuboid::from_length(1.0));
    let sign_mesh = meshes.add(Rectangle::new(5.0, 7.0));
    let tall_sign = meshes.add(Rectangle::new(1.6, 6.0));
    let shop_sign = meshes.add(Rectangle::new(6.0, 1.6));
    let billboard_mesh = meshes.add(Rectangle::new(14.0, 8.0));
    let pole = meshes.add(Cylinder::new(0.12, 1.0));
    let trunk = meshes.add(Cylinder::new(0.2, 1.0));
    let crown = meshes.add(Sphere::new(2.4).mesh().uv(12, 8));
    let bollard = meshes.add(Cylinder::new(0.18, 1.0));
    let variants = building_variants(&mut meshes, &mut rng);

    // Zebra bars for crosswalks, one mesh shared by every crossing.
    let zebra = {
        let mut bars = MeshBuilder::default();
        for i in 0..27 {
            bars.cuboid(vec3(-19.5 + i as f32 * 1.5, 0.0, 0.0), vec3(0.7, 0.02, 3.0));
        }
        meshes.add(bars.build(false))
    };

    // A unit cube scaled into place; used for everything without a facade texture.
    // `band` is the phone drop-out distance; `None` for long pieces, which would vanish from their centre.
    let mut blocks: Vec<(Vec3, Vec3, Handle<StandardMaterial>, bool, Option<f32>)> = Vec::new();
    let mut slab = |center: Vec3, size: Vec3, material: &Handle<StandardMaterial>, solid: bool, band: Option<f32>| {
        blocks.push((center, size, material.clone(), solid, band));
    };

    let columns: Vec<f32> = (0..9).flat_map(|k| [-1.0, 1.0].map(|s| s * (36.0 + k as f32 * PITCH))).collect();
    let mut searchlights = 0;
    let mut towers = 0;
    let mut placed_billboards = 0;
    for &bx in &columns {
        for k in -9..9 {
            let bz = k as f32 * PITCH;
            if vec2(bx, bz).length() > CITY_RADIUS {
                continue;
            }
            // Leave the sector tunnel and a few plazas clear.
            if bx.abs() < 40.0 && bz < TUNNEL_Z + 30.0 {
                continue;
            }
            let plaza = textures::hash(bx as i32, k, 5) > 0.93;
            if plaza {
                continue;
            }
            // Nine footprints per block.
            for (ox, oz) in (0..9).map(|i| ((i % 3 - 1) as f32 * 9.5, (i / 3 - 1) as f32 * 9.5)) {
                if rng.f() < 0.08 {
                    continue;
                }
                let shift = if bx.abs() < 50.0 && ox * bx.signum() < 0.0 { AVENUE_SETBACK * bx.signum() } else { 0.0 };
                let center = vec3(bx + ox + shift, 0.0, bz + oz);
                // Taller towers line the avenue to make a canyon.
                let index = if bx.abs() < 50.0 { [4, 5, 6, 11, 12, 13][rng.pick(6)] } else { rng.pick(variants.len()) };
                let variant = &variants[index];
                towers += 1;
                let facade = &facades[rng.pick(facades.len())];
                // Trim and wall units are detail: they skip the shadow pass.
                commands
                    .spawn((Mesh3d(variant.walls.clone()), MeshMaterial3d(facade.clone()), Transform::from_translation(center)))
                    .insert_if(lod(0.0, 180.0), || phone);
                // Phone only: beyond the detail bands, the same boxes in the dark roof material.
                if phone {
                    commands.spawn((
                        Mesh3d(variant.walls.clone()),
                        MeshMaterial3d(roof.clone()),
                        Transform::from_translation(center),
                        NotShadowCaster,
                        lod(180.0, VIEW_DISTANCE),
                    ));
                }
                for (mesh, material, shadows, far) in [
                    (&variant.roofs, &roof, true, VIEW_DISTANCE),
                    (&variant.trim, &concrete, false, 110.0),
                    (&variant.metal, &steel, false, 60.0),
                ] {
                    let mut entity = commands.spawn((
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::from_translation(center),
                    ));
                    if !shadows {
                        entity.insert(NotShadowCaster);
                    }
                    entity.insert_if(lod(0.0, far), || phone);
                }
                for &(size, base) in &variant.tiers {
                    solids.push(Aabb::new(center + Vec3::Y * (base + size.y / 2.0), size));
                }
                for &(at, size) in &variant.units {
                    solids.push(Aabb::new(center + at, size));
                }
                let &(size, base) = variant.tiers.last().expect("every building has a tier");
                let top = base + size.y;
                let first = variant.tiers[0].0;
                // Low flat roofs and avenue podium ledges are where the mission puts fuel tanks.
                // No rng here: it would reshuffle the city.
                if top < 40.0 && size.x > 6.0 && size.z > 6.0 {
                    rooftops.0.push(Rooftop { at: center + Vec3::Y * top, face: Vec3::Z });
                }
                if variant.tiers.len() == 2 && bx.abs() < 50.0 && (first.y - 10.0).abs() < 0.01 {
                    // The podium ledge the needle does not cover, on the avenue side.
                    let face = vec3(-bx.signum(), 0.0, 0.0);
                    rooftops.0.push(Rooftop { at: center + Vec3::Y * first.y + face * (first.x * 0.39), face });
                }

                // Rooftop HVAC and antennas.
                let s = vec3(rng.range(1.2, 2.6), rng.range(0.8, 1.6), rng.range(1.2, 2.6));
                let at = vec3(rng.range(-0.3, 0.3) * size.x, top + s.y / 2.0, rng.range(-0.3, 0.3) * size.z);
                slab(center + at, s, &steel, true, Some(110.0));
                if rng.f() < 0.45 {
                    let h = rng.range(5.0, 14.0);
                    slab(center + Vec3::Y * (top + h / 2.0), vec3(0.18, h, 0.18), &steel, true, Some(110.0));
                    slab(center + Vec3::Y * (top + h), Vec3::splat(0.4), &red, false, Some(110.0));
                }
                // Neon on the faces that look onto the avenue or cross streets.
                let avenue_side = bx.abs() < 50.0;
                let face = if avenue_side { vec3(-bx.signum(), 0.0, 0.0) } else { Vec3::Z };
                let reach = (if face.x != 0.0 { first.x } else { first.z }) / 2.0 + 0.15;
                if rng.f() < if avenue_side { 0.55 } else { 0.12 } {
                    // Tall tubes low on the wall, or boards higher up.
                    let (mesh, set, y) = if rng.f() < 0.5 {
                        (&tall_sign, &tall_signs, rng.range(4.0, 9.0))
                    } else {
                        (&sign_mesh, &signs, rng.range(6.0, (first.y - 4.0).max(7.0)))
                    };
                    commands
                        .spawn((
                            Mesh3d(mesh.clone()),
                            MeshMaterial3d(set[rng.pick(set.len())].clone()),
                            Transform::from_translation(center + face * reach + Vec3::Y * y)
                                .looking_to(-face, Vec3::Y),
                            NotShadowCaster,
                        ))
                        .insert_if(lod(0.0, 160.0), || phone);
                }
                // Shopfront strips at street level, clear of the 0.25 m ledges.
                let shop_face = if avenue_side && rng.f() < 0.5 { face } else { FACES[rng.pick(4)] };
                if rng.f() < 0.3 {
                    let reach = (if shop_face.x != 0.0 { first.x } else { first.z }) / 2.0 + 0.5;
                    commands
                        .spawn((
                            Mesh3d(shop_sign.clone()),
                            MeshMaterial3d(shop_signs[rng.pick(shop_signs.len())].clone()),
                            Transform::from_translation(center + shop_face * reach + Vec3::Y * 3.0)
                                .looking_to(-shop_face, Vec3::Y),
                            NotShadowCaster,
                        ))
                        .insert_if(lod(0.0, 160.0), || phone);
                }
                // Billboards on the flat-sided tall towers, on the avenue face, at a few
                // blocks near the middle of the avenue.
                let slab_tower = index == 6 || index == 12;
                if placed_billboards < 4 && avenue_side && slab_tower && k % 2 == 0 && k.abs() <= 2 && ox * bx.signum() < 0.0 {
                    let y = top * 0.5;
                    commands
                        .spawn((
                            Mesh3d(billboard_mesh.clone()),
                            MeshMaterial3d(billboards[placed_billboards].clone()),
                            Transform::from_translation(center + face * (reach + 0.4) + Vec3::Y * y)
                                .looking_to(-face, Vec3::Y),
                            NotShadowCaster,
                        ))
                        .insert_if(lod(0.0, 160.0), || phone);
                    // The 14 m panel, a slab 0.4 m thick on the facade.
                    let panel = if face.x != 0.0 { vec3(0.4, 8.0, 14.0) } else { vec3(14.0, 8.0, 0.4) };
                    solids.push(Aabb::new(center + face * (reach + 0.4) + Vec3::Y * y, panel));
                    placed_billboards += 1;
                }
                if searchlights < 4 && bx.abs() < 50.0 && ox * bx.signum() < 0.0 && k % 4 == 1 && oz < 0.0 {
                    // Phone: no shadow map or volumetric beam for a light this far off.
                    commands
                        .spawn((
                            SpotLight {
                                color: Color::srgb(0.75, 0.9, 1.0),
                                intensity: 60_000_000.0,
                                range: 260.0,
                                inner_angle: 0.05,
                                outer_angle: 0.11,
                                shadow_maps_enabled: !phone,
                                ..default()
                            },
                            Searchlight { phase: searchlights as f32 * 1.7 },
                            Transform::from_translation(center + Vec3::Y * (top + 3.0)),
                        ))
                        .insert_if(VolumetricLight, || !phone);
                    searchlights += 1;
                }
            }
        }
    }

    // Sidewalks along the avenue, between the road and the towers.
    for side in [-1.0, 1.0] {
        slab(vec3(side * (AVENUE + 0.4), 0.06, 0.0), vec3(0.8, 0.12, CITY_RADIUS * 2.0), &concrete, false, None);
    }

    // Street furniture along the avenue and side streets.
    for k in -6..=6 {
        let x = street_x(k);
        // On the avenue, the lamp heads stay over the sidewalk.
        let edge = if k == 0 { AVENUE + 0.5 } else { 7.0 };
        let head = if k == 0 { vec3(0.5, 0.22, 0.45) } else { vec3(1.3, 0.22, 0.45) };
        let reach = (CITY_RADIUS * CITY_RADIUS - x * x).max(0.0).sqrt();
        let mut z = -reach;
        while z < reach {
            for side in [-1.0, 1.0] {
                let at = vec3(x + side * edge, 0.0, z);
                commands
                    .spawn((
                        Mesh3d(pole.clone()),
                        MeshMaterial3d(steel.clone()),
                        Transform::from_translation(at + Vec3::Y * 3.5).with_scale(vec3(1.0, 7.0, 1.0)),
                        NotShadowCaster,
                    ))
                    .insert_if(lod(0.0, 110.0), || phone);
                let arm = if k == 0 { 0.0 } else { -side * 0.5 };
                slab(at + vec3(arm, 7.0, 0.0), head, &amber, true, Some(110.0));
                solids.push(Aabb::new(at + Vec3::Y * 3.5, vec3(0.3, 7.0, 0.3)));
                for b in 1..4 {
                    slab(at + vec3(side * 0.6, 0.45, b as f32 * 4.0), vec3(0.3, 0.9, 0.3), &steel, false, Some(60.0));
                }
            }
            z += 22.0;
        }
        // Lane markings.
        let mut z = -reach;
        while z < reach {
            slab(vec3(x, 0.03, z), vec3(0.25, 0.02, 3.0), &lane, false, Some(110.0));
            z += 8.0;
        }
    }

    // Crosswalks across the avenue, either side of each cross street, and bollards on
    // the corners.
    for k in -6..=6 {
        let z = street_z(k);
        for dz in [-6.0, 6.0] {
            commands
                .spawn((
                    Mesh3d(zebra.clone()),
                    MeshMaterial3d(lane.clone()),
                    Transform::from_xyz(0.0, 0.03, z + dz),
                    NotShadowCaster,
                ))
                .insert_if(lod(0.0, 110.0), || phone);
        }
        for side in [-1.0, 1.0] {
            for dz in [-6.0, 6.0] {
                commands
                    .spawn((
                        Mesh3d(bollard.clone()),
                        MeshMaterial3d(lane.clone()),
                        Transform::from_translation(vec3(side * 22.4, 0.45, z + dz)).with_scale(vec3(1.0, 0.9, 1.0)),
                        NotShadowCaster,
                    ))
                    .insert_if(lod(0.0, 110.0), || phone);
                solids.push(Aabb::new(vec3(side * 22.4, 0.45, z + dz), vec3(0.36, 0.9, 0.36)));
            }
        }
    }

    // Trees at the corners of each cross street, off the traffic centre lines. Nothing
    // stands on the avenue below y = 20.
    for k in -6..=6 {
        let z = street_z(k);
        for side in [-1.0, 1.0] {
            for dz in [-6.5, 6.5] {
                let x = side * 25.0;
                commands
                    .spawn((
                        Mesh3d(trunk.clone()),
                        MeshMaterial3d(concrete.clone()),
                        Transform::from_xyz(x, 1.75, z + dz).with_scale(vec3(1.0, 3.5, 1.0)),
                        NotShadowCaster,
                    ))
                    .insert_if(lod(0.0, 110.0), || phone);
                commands
                    .spawn((
                        Mesh3d(crown.clone()),
                        MeshMaterial3d(leaves.clone()),
                        Transform::from_xyz(x, 5.4, z + dz),
                        NotShadowCaster,
                    ))
                    .insert_if(lod(0.0, 110.0), || phone);
                // Trunk, and the crown boxed up to its 2.4 m radius.
                solids.push(Aabb::new(vec3(x, 1.75, z + dz), vec3(0.4, 3.5, 0.4)));
                solids.push(Aabb::new(vec3(x, 5.4, z + dz), Vec3::splat(4.8)));
            }
        }
    }

    // Lane dashes and solid edge lines down the avenue, as one flat mesh.
    let markings = {
        let mut marks = MeshBuilder::default();
        let mut z = -CITY_RADIUS;
        while z < CITY_RADIUS {
            for x in [-9.0, -4.5, 4.5, 9.0] {
                marks.cuboid(vec3(x, 0.03, z), vec3(0.25, 0.02, 3.0));
            }
            z += 8.0;
        }
        for x in [-21.2, 21.2] {
            marks.cuboid(vec3(x, 0.03, 0.0), vec3(0.3, 0.02, CITY_RADIUS * 2.0));
        }
        // Every other street: edge lines between junctions, plus the cross streets' centre dashes.
        let inside = |x: f32, z: f32| x.hypot(z) < CITY_RADIUS;
        for k in -10..10 {
            let z = street_z(k);
            let mut x = -CITY_RADIUS;
            while x < CITY_RADIUS {
                if x.abs() > AVENUE + 2.0 && (-8..=8).all(|j| j == 0 || (x - street_x(j)).abs() > 8.0) && inside(x, z) {
                    marks.cuboid(vec3(x, 0.03, z), vec3(3.0, 0.02, 0.25));
                    for side in [-6.3, 6.3] {
                        marks.cuboid(vec3(x, 0.03, z + side), vec3(5.0, 0.02, 0.2));
                    }
                }
                x += 5.0;
            }
        }
        for k in (-8..=8).filter(|&k| k != 0) {
            let x = street_x(k);
            // The nearer streets already have dashes.
            if k.abs() > 6 {
                let mut z = -CITY_RADIUS;
                while z < CITY_RADIUS {
                    if inside(x, z) {
                        marks.cuboid(vec3(x, 0.03, z), vec3(0.25, 0.02, 3.0));
                    }
                    z += 8.0;
                }
            }
            let mut z = -CITY_RADIUS;
            while z < CITY_RADIUS {
                if (-10..10).all(|j| (z - street_z(j)).abs() > 8.0) && inside(x, z) {
                    for side in [-6.3, 6.3] {
                        marks.cuboid(vec3(x + side, 0.03, z), vec3(0.2, 0.02, 5.0));
                    }
                }
                z += 5.0;
            }
        }
        meshes.add(marks.build(false))
    };
    commands.spawn((
        Mesh3d(markings),
        MeshMaterial3d(lane.clone()),
        Transform::default(),
        NotShadowCaster,
    ));

    // Raised paving on every block, so the wet asphalt between them reads as road.
    let paving = {
        let mut pads = MeshBuilder::default();
        for &bx in &columns {
            let (near, far) = ((bx.abs() - 15.6).max(AVENUE), bx.abs() + 15.6);
            for k in -9..9 {
                let z = k as f32 * PITCH;
                if vec2(bx, z).length() < CITY_RADIUS {
                    pads.cuboid(vec3(bx.signum() * (near + far) / 2.0, 0.0, z), vec3(far - near, 0.03, 31.2));
                }
            }
        }
        meshes.add(pads.build(false))
    };
    commands.spawn((Mesh3d(paving), MeshMaterial3d(concrete.clone()), Transform::default(), NotShadowCaster));

    // Elevated road decks crossing the avenue, lit red underneath.
    for z in [street_z(-3), street_z(3)] {
        slab(vec3(0.0, 22.0, z), vec3(150.0, 1.6, 12.0), &steel, true, None);
        for side in [-1.0, 1.0] {
            slab(vec3(0.0, 23.2, z + side * 5.8), vec3(150.0, 0.25, 0.25), &cyan, true, None);
            slab(vec3(0.0, 21.1, z + side * 4.0), vec3(120.0, 0.15, 0.4), &red, false, None);
            slab(vec3(side * 26.0, 11.0, z), vec3(3.0, 22.0, 4.0), &steel, true, None);
        }
        for x in [-12.0, 12.0] {
            commands.spawn((
                PointLight { color: Color::srgb(1.0, 0.05, 0.02), intensity: 4_000_000.0, range: 45.0, ..default() },
                Transform::from_xyz(x, 18.0, z),
            ));
        }
    }

    // Guide strips of the elevated air lanes.
    for k in [-2, -1, 1, 2] {
        for y in [27.0, 43.0] {
            slab(vec3(street_x(k), y, 0.0), vec3(0.2, 0.12, 600.0), &cyan, false, None);
        }
    }

    // The red-lit sector tunnel at the far end of the avenue.
    let (start, end) = (TUNNEL_Z + 10.0, TUNNEL_Z - 60.0);
    let (mid, length) = ((start + end) / 2.0, start - end);
    for side in [-1.0, 1.0] {
        slab(vec3(side * 21.0, 9.0, mid), vec3(6.0, 18.0, length), &steel, true, None);
        slab(vec3(side * 17.8, 4.0, mid), vec3(0.2, 0.3, length), &red, false, None);
    }
    slab(vec3(0.0, 20.0, mid), vec3(48.0, 4.0, length), &steel, true, None);
    slab(vec3(0.0, 9.0, end), vec3(36.0, 18.0, 1.0), &roof, true, None);
    let mut z = start;
    while z > end {
        slab(vec3(0.0, 17.8, z), vec3(34.0, 0.3, 0.6), &red, false, None);
        z -= 12.0;
    }
    commands.spawn((
        PointLight { color: Color::srgb(1.0, 0.03, 0.02), intensity: 9_000_000.0, range: 70.0, ..default() },
        Transform::from_xyz(0.0, 13.0, TUNNEL_Z - 15.0),
    ));

    for (center, size, material, solid, band) in blocks {
        let mut entity = commands.spawn((
            Mesh3d(cube.clone()),
            MeshMaterial3d(material),
            Transform::from_translation(center).with_scale(size),
        ));
        if solid {
            solids.push(Aabb::new(center, size));
        } else {
            entity.insert(NotShadowCaster);
        }
        if let Some(end) = band {
            entity.insert_if(lod(0.0, end), || phone);
        }
    }

    // Hex ribs of the dome, seen from inside: three arches over the top and two
    // rings of chords between them.
    for k in 0..6 {
        let phi = k as f32 * std::f32::consts::FRAC_PI_3;
        let steps = 14;
        for i in 0..steps {
            let a0 = 0.08 + (std::f32::consts::FRAC_PI_2 - 0.08) * i as f32 / steps as f32;
            let a1 = 0.08 + (std::f32::consts::FRAC_PI_2 - 0.08) * (i + 1) as f32 / steps as f32;
            rib(&mut commands, &cube, &steel, dome_point(phi, a0), dome_point(phi, a1), &mut capsules);
        }
    }
    for alpha in [0.5, 1.0] {
        for k in 0..6 {
            let phi = k as f32 * std::f32::consts::FRAC_PI_3;
            let next = phi + std::f32::consts::FRAC_PI_3;
            rib(&mut commands, &cube, &steel, dome_point(phi, alpha), dome_point(next, alpha), &mut capsules);
        }
    }

    // Wet asphalt and glass plazas, which sample the mirror camera.
    let wet_material = |base: StandardMaterial| WetMaterial {
        base,
        extension: WetExtension { reflection: reflection.0.clone(), params: Vec4::X },
    };
    let ground = Plane3d::default().mesh().size(960.0, 960.0).build().with_generated_tangents();
    let road = wet.add(wet_material(textures::asphalt(&mut images, 40.0)));
    commands.spawn((
        Mesh3d(meshes.add(ground.expect("plane has UVs"))),
        MeshMaterial3d(road),
        RenderLayers::layer(ROAD_LAYER),
        NotShadowCaster,
    ));
    let glass = wet.add(wet_material(StandardMaterial {
        base_color: Color::srgb(0.02, 0.05, 0.07),
        perceptual_roughness: 0.06,
        metallic: 0.7,
        ..default()
    }));
    let plaza = meshes.add(Plane3d::default().mesh().size(BLOCK, BLOCK));
    for &bx in &columns {
        for k in -9..9 {
            if textures::hash(bx as i32, k, 5) > 0.93 && vec2(bx, k as f32 * PITCH).length() < CITY_RADIUS {
                commands
                    .spawn((
                        Mesh3d(plaza.clone()),
                        MeshMaterial3d(glass.clone()),
                        Transform::from_xyz(bx, 0.02, k as f32 * PITCH),
                        RenderLayers::layer(ROAD_LAYER),
                        NotShadowCaster,
                    ))
                    .insert_if(lod(0.0, VIEW_DISTANCE), || phone);
            }
        }
    }

    let dome = Sphere::new(DOME_RADIUS + 2.0).mesh().uv(64, 32);
    commands.spawn((
        Mesh3d(meshes.add(dome)),
        MeshMaterial3d(domes.add(DomeMaterial { params: vec4(0.12, 0.42, 0.34, 0.0) })),
        // Seen from inside.
        Transform::from_scale(vec3(-1.0, 1.0, 1.0)),
        NotShadowCaster,
    ));
    commands.spawn((
        DirectionalLight { color: Color::srgb(0.55, 0.75, 0.8), illuminance: 700.0, shadow_maps_enabled: true, ..default() },
        // Three cascades: the first is tight around the patrol, the last reaches the avenue's far end.
        CascadeShadowConfigBuilder { num_cascades: 3, first_cascade_far_bound: 30.0, maximum_distance: 260.0, ..default() }.build(),
        Transform::from_xyz(60.0, 100.0, 30.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Mast searchlights over the avenue, with a thin faint beam so it reads without a haze near the camera.
    let beam_mesh = meshes.add(Cone::new(3.2, 110.0));
    let beam = materials.add(StandardMaterial {
        base_color: Color::srgba(0.7, 0.82, 0.95, 0.035),
        fog_enabled: false,
        alpha_mode: AlphaMode::Add,
        unlit: true,
        cull_mode: None,
        ..default()
    });
    for (i, (side, z)) in [(-1.0f32, 70.0), (1.0, -20.0), (-1.0, -140.0)].into_iter().enumerate() {
        let at = vec3(side * 21.0, 52.0, z);
        commands
            .spawn((
                SpotLight {
                    color: Color::srgb(0.8, 0.9, 1.0),
                    intensity: 30_000_000.0,
                    range: 160.0,
                    inner_angle: 0.04,
                    outer_angle: 0.085,
                    ..default()
                },
                Searchlight { phase: i as f32 * 2.1 },
                Transform::from_translation(at).looking_to(vec3(-side, 0.4, -0.4), Vec3::Y),
                Visibility::default(),
            ))
            .insert_if(VolumetricLight, || !phone)
            .with_children(|light| {
                light
                    .spawn((
                        Mesh3d(beam_mesh.clone()),
                        MeshMaterial3d(beam.clone()),
                        Transform::from_xyz(0.0, 0.0, -55.0).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                        NotShadowCaster,
                    ))
                    .insert_if(lod(0.0, 160.0), || phone);
            });
    }
    *colliders = Colliders::new(solids, capsules);
    info!("city built: {} colliders, {} towers", colliders.boxes.len(), towers);
}

fn sweep_searchlights(time: Res<Time>, mut lights: Query<(&mut Transform, &Searchlight)>) {
    let t = time.elapsed_secs() * 0.25;
    for (mut transform, light) in &mut lights {
        let a = t + light.phase;
        let target = transform.translation + vec3(a.cos() * 60.0, 30.0, (a * 1.3).sin() * 60.0);
        transform.look_at(target, Vec3::Y);
    }
}
