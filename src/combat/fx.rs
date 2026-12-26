//! Explosions, debris, sparks, smoke and the EMP shell.
//!
//! Blasts are made of soft billboards whose noise textures break up the edge.
//! Glowing parts are additive and emissive, so bloom picks up the hot core.
//! Smoke is alpha-blended. A particle's colour and opacity change over its life
//! by swapping between a few shared materials, so nothing is created per frame.

use std::f32::consts::TAU;

use bevy::{
    light::NotShadowCaster,
    prelude::*,
    transform::TransformSystems,
};

use crate::{
    MissionEntity,
    renderer::{MainCamera, textures},
};

/// Marks a destroyed target until its death effects have played.
#[derive(Component)]
pub struct Dying;

#[derive(Message, Clone, Copy)]
pub enum Boom {
    Blast { at: Vec3, size: f32 },
    Spark { at: Vec3, hostile: bool },
    Smoke { at: Vec3 },
    Emp { at: Vec3 },
}

impl Boom {
    pub fn blast(at: Vec3, size: f32) -> Self {
        Self::Blast { at, size }
    }
    pub fn spark(at: Vec3, hostile: bool) -> Self {
        Self::Spark { at, hostile }
    }
    pub fn smoke(at: Vec3) -> Self {
        Self::Smoke { at }
    }
    pub fn emp(at: Vec3) -> Self {
        Self::Emp { at }
    }
}

#[derive(Resource)]
pub struct FxAssets {
    sphere: Handle<Mesh>,
    cube: Handle<Mesh>,
    quad: Handle<Mesh>,
    bolt_mesh: Handle<Mesh>,
    plasma: Handle<StandardMaterial>,
    enemy_plasma: Handle<StandardMaterial>,
    ember: Handle<StandardMaterial>,
    trail: Handle<StandardMaterial>,
    charred: Handle<StandardMaterial>,
    spark: Handle<StandardMaterial>,
    flash: Handle<StandardMaterial>,
    shock: Handle<StandardMaterial>,
    emp: Handle<StandardMaterial>,
    /// White-hot to deep red, then dark smoke. Indexed by `FIRE_AT`.
    fire: Vec<Handle<StandardMaterial>>,
    /// Dark to thin smoke. Indexed by `SMOKE_AT`.
    smoke: Vec<Handle<StandardMaterial>>,
    wisp: Handle<StandardMaterial>,
}

impl FxAssets {
    pub fn bolt(&self) -> (Mesh3d, MeshMaterial3d<StandardMaterial>) {
        (Mesh3d(self.bolt_mesh.clone()), MeshMaterial3d(self.plasma.clone()))
    }
    pub fn enemy_bolt(&self) -> (Mesh3d, MeshMaterial3d<StandardMaterial>) {
        (Mesh3d(self.bolt_mesh.clone()), MeshMaterial3d(self.enemy_plasma.clone()))
    }
    pub fn missile(&self) -> (Mesh3d, MeshMaterial3d<StandardMaterial>) {
        (Mesh3d(self.bolt_mesh.clone()), MeshMaterial3d(self.ember.clone()))
    }
}

/// Life fractions at which each fire material takes over.
const FIRE_AT: [f32; 6] = [0.0, 0.1, 0.28, 0.5, 0.7, 0.85];
/// Life fractions at which each smoke material takes over.
const SMOKE_AT: [f32; 4] = [0.0, 0.25, 0.5, 0.75];

/// Index of the last threshold that `t` has passed.
fn stage(thresholds: &[f32], t: f32) -> usize {
    thresholds.iter().rposition(|&at| t >= at).unwrap_or(0)
}

/// How a particle is oriented.
#[derive(Clone, Copy, Default, PartialEq)]
enum Shape {
    /// Faces the camera and rolls in its own plane.
    #[default]
    Billboard,
    /// Cube that tumbles about its centre.
    Tumble,
    /// Cube stretched along its velocity, like a spark trail.
    Streak,
    /// Mesh scaled by radius, with no rotation.
    Solid,
}

/// Which material ramp, if any, a particle walks through.
#[derive(Clone, Copy, Default, PartialEq)]
enum Ramp {
    #[default]
    Fixed,
    Fire,
    Smoke,
}

/// A short-lived particle. `start` and `end` are radii, or cube sides for debris.
#[derive(Component, Default)]
struct Particle {
    age: f32,
    life: f32,
    velocity: Vec3,
    gravity: f32,
    /// Buoyancy: hot gas and smoke climb against gravity.
    lift: f32,
    /// Fraction of velocity lost per second.
    drag: f32,
    start: f32,
    end: f32,
    /// Tumble rates in radians per second. For a billboard, `z` is the roll rate.
    spin: Vec3,
    roll: f32,
    shape: Shape,
    ramp: Ramp,
    /// Life fraction already spent cooling when the particle spawns.
    heat: f32,
    /// Per-axis stretch for debris shards (`Tumble` only).
    aspect: Vec3,
}

/// A light that flickers and dies away.
#[derive(Component)]
struct Flash {
    age: f32,
    life: f32,
    peak: f32,
    seed: f32,
}

pub struct FxPlugin;

impl Plugin for FxPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Boom>()
            .add_systems(Startup, setup)
            // Billboards turn to face the camera after every camera move this frame, so photo mode
            // and the chase cam never show a frame-old orientation. Propagation follows, so they must run first.
            .add_systems(Update, spawn)
            .add_systems(PostUpdate, animate.before(TransformSystems::Propagate));
    }
}

fn emissive(color: LinearRgba, strength: f32, texture: Option<Handle<Image>>, alpha_mode: AlphaMode) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::BLACK,
        emissive: color * strength,
        emissive_texture: texture,
        emissive_exposure_weight: 1.0,
        reflectance: 0.0,
        perceptual_roughness: 1.0,
        alpha_mode,
        cull_mode: None,
        double_sided: true,
        ..default()
    }
}

/// Unlit, soft-edged smoke.
fn smoke_material(color: Color, texture: &Handle<Image>) -> StandardMaterial {
    StandardMaterial {
        base_color: color,
        base_color_texture: Some(texture.clone()),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        cull_mode: None,
        double_sided: true,
        ..default()
    }
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let glow = textures::image(&mut images, false, glow_texel);
    let puff = textures::image(&mut images, false, puff_texel);
    let ring = textures::image(&mut images, false, ring_texel);
    let g = |c, s, a| emissive(c, s, Some(glow.clone()), a);
    let mut add = |m: StandardMaterial| materials.add(m);
    // Saturated stages: little green or blue, so overlaps stay orange rather than cream.
    let fire = vec![
        add(g(LinearRgba::rgb(1.0, 0.92, 0.8), 14000.0, AlphaMode::Add)),
        add(g(LinearRgba::rgb(1.0, 0.55, 0.1), 6000.0, AlphaMode::Add)),
        add(g(LinearRgba::rgb(1.0, 0.24, 0.02), 3500.0, AlphaMode::Add)),
        add(g(LinearRgba::rgb(0.6, 0.07, 0.01), 1200.0, AlphaMode::Add)),
        add(smoke_material(Color::srgba(0.36, 0.2, 0.12, 0.25), &glow)),
        add(smoke_material(Color::srgba(0.42, 0.40, 0.38, 0.15), &glow)),
    ];
    // Warm inside and faint when young, then mid-grey and thin as it climbs. Never near-black.
    let smoke = vec![
        add(smoke_material(Color::srgba(0.30, 0.20, 0.14, 0.18), &puff)),
        add(smoke_material(Color::srgba(0.42, 0.41, 0.40, 0.14), &puff)),
        add(smoke_material(Color::srgba(0.50, 0.50, 0.50, 0.10), &puff)),
        add(smoke_material(Color::srgba(0.55, 0.55, 0.55, 0.10), &puff)),
    ];
    // Rocket and flare trails: a fine, faint wisp, not a grey column.
    let wisp = add(smoke_material(Color::srgba(0.6, 0.6, 0.62, 0.04), &puff));
    let flash = add(g(LinearRgba::rgb(1.0, 0.95, 0.85), 30000.0, AlphaMode::Add));
    let shock = add(emissive(LinearRgba::rgb(0.75, 0.85, 1.0), 25.0, Some(ring), AlphaMode::Add));
    let spark = add(emissive(LinearRgba::rgb(1.0, 0.6, 0.2), 6000.0, None, AlphaMode::Add));
    let ember = add(emissive(LinearRgba::rgb(1.0, 0.5, 0.15), 3500.0, None, AlphaMode::Opaque));
    let trail = add(emissive(LinearRgba::rgb(1.0, 0.4, 0.1), 5000.0, None, AlphaMode::Add));
    let charred = add(StandardMaterial {
        base_color: Color::srgb(0.07, 0.065, 0.06),
        perceptual_roughness: 0.9,
        ..default()
    });
    let plasma = add(emissive(LinearRgba::rgb(0.1, 1.0, 0.7), 9000.0, None, AlphaMode::Opaque));
    let enemy_plasma = add(emissive(LinearRgba::rgb(1.0, 0.2, 0.05), 9000.0, None, AlphaMode::Opaque));
    let emp = add(StandardMaterial {
        base_color: Color::srgba(0.2, 0.6, 1.0, 0.06),
        emissive_exposure_weight: 1.0,
        emissive: LinearRgba::rgb(0.05, 0.25, 0.6) * 900.0,
        alpha_mode: AlphaMode::Add,
        cull_mode: None,
        ..default()
    });
    commands.insert_resource(FxAssets {
        sphere: meshes.add(Sphere::new(1.0).mesh().uv(16, 10)),
        cube: meshes.add(Cuboid::from_length(1.0)),
        quad: meshes.add(Rectangle::new(1.0, 1.0)),
        bolt_mesh: meshes.add(Cuboid::new(0.22, 0.22, 2.6)),
        plasma,
        enemy_plasma,
        ember,
        trail,
        charred,
        spark,
        flash,
        shock,
        emp,
        fire,
        smoke,
        wisp,
    });
}

/// Value noise on an unbounded lattice.
fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (ix, iy) = (x0 as i32, y0 as i32);
    let at = |dx: i32, dy: i32| textures::hash(ix + dx, iy + dy, seed);
    at(0, 0).lerp(at(1, 0), sx).lerp(at(0, 1).lerp(at(1, 1), sx), sy)
}

/// Four octaves of value noise, in 0..1.
fn fbm(x: f32, y: f32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut freq) = (0.0, 0.5, 1.0);
    for octave in 0..4 {
        sum += amp * value_noise(x * freq, y * freq, seed + octave);
        freq *= 2.0;
        amp *= 0.5;
    }
    sum / 0.9375
}

/// Radial soft falloff with a turbulent edge. Used as emissive mask and as alpha.
fn glow_texel(u: f32, v: f32) -> [f32; 4] {
    let p = vec2(u, v) * 2.0 - 1.0;
    let d = p.length();
    let warped = d * (0.7 + 0.6 * fbm(p.x * 3.0 + 5.0, p.y * 3.0, 11));
    let soft = (1.0 - warped).clamp(0.0, 1.0);
    let soft = soft * soft * (3.0 - 2.0 * soft);
    let lumps = (0.75 + 0.5 * fbm(p.x * 6.0, p.y * 6.0, 17)) * (1.0 - d).clamp(0.0, 1.0);
    let a = (soft * lumps).clamp(0.0, 1.0);
    [a, a, a, a]
}

/// Lumpy white puff for smoke; colour comes from the material.
fn puff_texel(u: f32, v: f32) -> [f32; 4] {
    let p = vec2(u, v) * 2.0 - 1.0;
    let d = p.length();
    let big = fbm(p.x * 2.5 + 3.0, p.y * 2.5, 23);
    let small = fbm(p.x * 7.0, p.y * 7.0, 29);
    let edge = (1.0 - d * (0.6 + 0.8 * big)).clamp(0.0, 1.0);
    let a = (edge * (0.35 + 0.9 * small) * (1.0 - d).clamp(0.0, 1.0) * 1.4).clamp(0.0, 1.0);
    [1.0, 1.0, 1.0, a]
}

/// Thin bright ring for the shockwave.
fn ring_texel(u: f32, v: f32) -> [f32; 4] {
    let p = vec2(u, v) * 2.0 - 1.0;
    let d = p.length();
    let wobble = (fbm(p.x * 4.0, p.y * 4.0, 31) - 0.5) * 0.2;
    let k = (d - 0.82 - wobble) / 0.1;
    // Fades to nothing before the quad edge, so no square frame shows at the midpoints.
    let a = (-k * k).exp() * ((1.0 - d) / 0.15).clamp(0.0, 1.0);
    [a, a, a, a]
}

/// A uniformly random direction, from a random source in 0..1.
fn unit(r: &mut impl FnMut() -> f32) -> Vec3 {
    let dir = vec3(r() * 2.0 - 1.0, r() * 2.0 - 1.0, r() * 2.0 - 1.0);
    dir.try_normalize().unwrap_or(Vec3::Y)
}

fn piece(commands: &mut Commands, mesh: &Handle<Mesh>, material: &Handle<StandardMaterial>, at: Vec3, p: Particle) {
    commands.spawn((
        Mesh3d(mesh.clone()),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(at),
        p,
        MissionEntity,
        NotShadowCaster,
    ));
}

fn spawn(mut commands: Commands, mut booms: MessageReader<Boom>, assets: Res<FxAssets>, mut seed: Local<i32>) {
    let mut r = || {
        *seed = seed.wrapping_add(1);
        textures::hash(*seed, 3, 77)
    };
    for boom in booms.read() {
        match *boom {
            Boom::Blast { at, size } => blast(&mut commands, &assets, &mut r, at, size.max(0.5)),
            Boom::Spark { at, hostile } => {
                let material = if hostile { &assets.enemy_plasma } else { &assets.plasma };
                for _ in 0..4 {
                    let p = Particle {
                        velocity: unit(&mut r) * 14.0,
                        gravity: 18.0,
                        drag: 0.5,
                        life: 0.25,
                        start: 0.2,
                        end: 0.02,
                        shape: Shape::Streak,
                        ..default()
                    };
                    piece(&mut commands, &assets.cube, material, at, p);
                }
            }
            Boom::Smoke { at } => {
                // A thin wisp per emission: small, faint and short-lived.
                let p = Particle { ramp: Ramp::Fixed, life: 0.45 + 0.2 * r(), ..smoke_puff(&mut r, 0.25, 0.4) };
                piece(&mut commands, &assets.quad, &assets.wisp, at, p);
            }
            Boom::Emp { at } => piece(&mut commands, &assets.sphere, &assets.emp, at, Particle {
                life: 0.6,
                start: 2.0,
                end: crate::combat::EMP_RADIUS,
                shape: Shape::Solid,
                ..default()
            }),
        }
    }
}

/// A dark puff that climbs and spreads, growing from `size` radius.
fn smoke_puff(r: &mut impl FnMut() -> f32, size: f32, life: f32) -> Particle {
    let drift = unit(r) * vec3(1.0, 0.0, 1.0) * 1.5;
    Particle {
        life: life + r() * 1.5,
        velocity: drift + Vec3::Y * (2.0 + r() * 2.0),
        lift: 1.6,
        drag: 0.7,
        start: size * (0.6 + 0.3 * r()),
        end: size * (1.2 + 0.6 * r()),
        roll: r() * TAU,
        spin: vec3(0.0, 0.0, (r() * 2.0 - 1.0) * 0.2),
        shape: Shape::Billboard,
        ramp: Ramp::Smoke,
        ..default()
    }
}

fn blast(commands: &mut Commands, a: &FxAssets, r: &mut impl FnMut() -> f32, at: Vec3, size: f32) {
    // White-hot flash, then a fast shockwave ring.
    piece(commands, &a.quad, &a.flash, at, Particle {
        life: 0.12,
        start: size * 0.5,
        end: size * 1.0,
        roll: r() * TAU,
        shape: Shape::Billboard,
        ..default()
    });
    piece(commands, &a.quad, &a.shock, at, Particle {
        life: 0.4,
        start: size * 0.5,
        end: size * 4.5,
        roll: r() * TAU,
        shape: Shape::Billboard,
        ..default()
    });

    // Turbulent fireball: overlapping soft puffs that cool from white to dark red.
    // Few, large puffs: a white-hot core, then saturated orange shells that start cooler.
    for i in 0..(5.0 + size * 1.5) as u32 {
        let dir = unit(r);
        let core = i == 0;
        let start = size * if core { 0.4 } else { 0.4 + 0.3 * r() };
        let p = Particle {
            life: 0.9 + 0.5 * r() + 0.03 * size,
            velocity: dir * size * (0.8 + 0.8 * r()) + Vec3::Y * size * 0.3,
            lift: size * 0.5,
            drag: 2.5,
            start,
            end: start * (1.6 + 0.6 * r()),
            roll: r() * TAU,
            spin: vec3(0.0, 0.0, (r() * 2.0 - 1.0) * 1.5),
            shape: Shape::Billboard,
            ramp: Ramp::Fire,
            heat: if core { 0.0 } else { 0.3 },
            ..default()
        };
        piece(commands, &a.quad, &a.fire[0], at + dir * size * 0.35, p);
    }

    // A few lingering flame puffs that cool to deep red and then to smoke.
    for _ in 0..3 {
        let dir = unit(r);
        let start = size * (0.3 + 0.2 * r());
        let p = Particle {
            life: 1.6 + 0.6 * r(),
            velocity: dir * size * 0.5 + Vec3::Y * size * 0.4,
            lift: size * 0.4,
            drag: 2.0,
            start,
            end: start * 1.6,
            roll: r() * TAU,
            spin: vec3(0.0, 0.0, r() * 2.0 - 1.0),
            shape: Shape::Billboard,
            ramp: Ramp::Fire,
            heat: 0.45,
            ..default()
        };
        piece(commands, &a.quad, &a.fire[2], at + dir * size * 0.3, p);
    }

    // Hot streaking sparks, falling under gravity and slowed by air.
    for _ in 0..(14.0 + size * 4.0) as u32 {
        let dir = unit(r);
        let p = Particle {
            life: 0.4 + 0.6 * r(),
            velocity: dir * (8.0 + size * (1.5 + 1.5 * r())),
            gravity: 16.0,
            drag: 0.8,
            start: 0.14 + 0.14 * r(),
            end: 0.02,
            shape: Shape::Streak,
            ..default()
        };
        piece(commands, &a.cube, &a.spark, at, p);
    }

    // Dark irregular shards, and glowing chunks that leave a trail while they fly.
    for _ in 0..(4.0 + size * 1.2) as u32 {
        let dir = unit(r);
        let side = (0.3 + 0.5 * r()) * (1.0 + size * 0.1);
        let glowing = r() < 0.3;
        let p = if glowing {
            Particle {
                life: 1.8 + 1.0 * r(),
                velocity: dir * (8.0 + size * 2.0) + Vec3::Y * 4.0,
                gravity: 22.0,
                drag: 0.25,
                start: side * 0.5,
                end: side * 0.3,
                shape: Shape::Streak,
                ..default()
            }
        } else {
            Particle {
                life: 1.2 + 1.4 * r(),
                velocity: dir * (8.0 + size * 2.0) + Vec3::Y * 4.0,
                gravity: 22.0,
                drag: 0.25,
                start: side,
                end: side * 0.6,
                spin: unit(r) * (3.0 + 7.0 * r()),
                shape: Shape::Tumble,
                aspect: vec3(1.0 + r(), 0.3 + 0.4 * r(), 0.6 + r()),
                ..default()
            }
        };
        let material = if glowing { &a.trail } else { &a.charred };
        piece(commands, &a.cube, material, at, p);
    }

    // Smoke that lingers and climbs.
    for _ in 0..(6.0 + size * 0.8) as u32 {
        let offset = unit(r) * size * 0.4;
        let p = smoke_puff(r, size, 3.0 + size * 0.1);
        piece(commands, &a.quad, &a.smoke[0], at + offset, p);
    }

    commands.spawn((
        PointLight {
            color: Color::srgb(1.0, 0.6, 0.25),
            range: size * 12.0,
            ..default()
        },
        Transform::from_translation(at),
        Flash { age: 0.0, life: 1.2, peak: size * 900_000.0, seed: r() * 20.0 },
        MissionEntity,
    ));
}

fn animate(
    mut commands: Commands,
    time: Res<Time>,
    assets: Res<FxAssets>,
    camera: Query<&Transform, (With<MainCamera>, Without<Particle>)>,
    mut particles: Query<(Entity, &mut Transform, &mut Particle, &mut MeshMaterial3d<StandardMaterial>)>,
    mut flashes: Query<(Entity, &mut PointLight, &mut Flash)>,
) {
    let dt = time.delta_secs();
    let view = camera.single().map(|c| c.rotation).unwrap_or(Quat::IDENTITY);
    for (entity, mut transform, mut p, mut material) in &mut particles {
        p.age += dt;
        let t = p.age / p.life;
        if t >= 1.0 {
            commands.entity(entity).try_despawn();
            continue;
        }
        let damping = (-p.drag * dt).exp();
        p.velocity *= damping;
        p.velocity.y += (p.lift - p.gravity) * dt;
        transform.translation += p.velocity * dt;
        // Growth eases out, and each particle shrinks away over its last fifth.
        let fade = ((1.0 - t) * 5.0).min(1.0);
        let size = p.start.lerp(p.end, t.sqrt()) * fade;
        match p.ramp {
            Ramp::Fixed => {}
            Ramp::Fire => material.0 = assets.fire[stage(&FIRE_AT, (t + p.heat).min(1.0))].clone(),
            Ramp::Smoke => material.0 = assets.smoke[stage(&SMOKE_AT, t)].clone(),
        }
        match p.shape {
            Shape::Billboard => {
                transform.rotation = view * Quat::from_rotation_z(p.roll + p.spin.z * p.age);
                transform.scale = Vec3::splat(size * 2.0);
            }
            Shape::Tumble => {
                let spin = p.spin * dt;
                transform.rotate(Quat::from_euler(EulerRot::XYZ, spin.x, spin.y, spin.z));
                transform.scale = Vec3::splat(size) * p.aspect;
            }
            Shape::Streak => {
                let dir = p.velocity.try_normalize().unwrap_or(Vec3::Y);
                transform.rotation = Quat::from_rotation_arc(Vec3::Z, dir);
                transform.scale = vec3(size, size, (p.velocity.length() * 0.06 + size) * fade);
            }
            Shape::Solid => transform.scale = Vec3::splat(size),
        }
    }
    for (entity, mut light, mut flash) in &mut flashes {
        flash.age += dt;
        let t = flash.age / flash.life;
        if t >= 1.0 {
            commands.entity(entity).try_despawn();
            continue;
        }
        // Fire doesn't hold steady: two out-of-phase sines make the light waver.
        let flicker = 0.8 + 0.2 * (flash.age * 41.0 + flash.seed).sin() * (flash.age * 23.0).cos();
        light.intensity = flash.peak * (1.0 - t).powi(2) * flicker;
    }
}
