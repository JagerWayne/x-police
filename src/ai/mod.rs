//! Civilian and police traffic, the convoy, raiders and the fleeing carrier.

use bevy::{light::NotShadowCaster, prelude::*};

use crate::{
    Flight, GameState, MissionEntity,
    audio::Sfx,
    combat::{Kind, Projectile, Target, countermeasures::Seeker, fx::FxAssets},
    mission::data::{Spawns, Truck},
    physics::Body,
    player::Player,
    renderer::textures,
    tuning::GameplayTuning,
    world::{self, collision::Colliders},
};

mod panic;

/// A closed polyline, sampled by distance travelled.
pub struct Route {
    points: Vec<Vec3>,
    pub length: f32,
}

impl Route {
    pub fn new(points: Vec<Vec3>) -> Self {
        let length = (0..points.len())
            .map(|i| points[i].distance(points[(i + 1) % points.len()]))
            .sum();
        Self { points, length }
    }

    /// Position and heading after `distance` metres, wrapping around.
    pub fn at(&self, distance: f32) -> (Vec3, Vec3) {
        let mut left = distance.rem_euclid(self.length);
        for i in 0..self.points.len() {
            let (a, b) = (self.points[i], self.points[(i + 1) % self.points.len()]);
            let span = a.distance(b);
            if left <= span && span > 0.0 {
                return (a.lerp(b, left / span), (b - a) / span);
            }
            left -= span;
        }
        (self.points[0], Vec3::NEG_Z)
    }

    /// Metres from `distance` to the next turn.
    pub fn to_corner(&self, distance: f32) -> f32 {
        let mut left = distance.rem_euclid(self.length);
        for i in 0..self.points.len() {
            let span = self.points[i].distance(self.points[(i + 1) % self.points.len()]);
            if left <= span {
                return span - left;
            }
            left -= span;
        }
        0.0
    }

    /// A rectangle along street centre lines, driving on the right of each street.
    fn block(x0: i32, x1: i32, z0: i32, z1: i32, y: f32) -> Self {
        let (a, b) = (world::street_x(x0) + 3.0, world::street_x(x1) - 3.0);
        let (c, d) = (world::street_z(z0) + 3.0, world::street_z(z1) - 3.0);
        Self::new(vec![vec3(a, y, c), vec3(b, y, c), vec3(b, y, d), vec3(a, y, d)])
    }
}

#[derive(Resource)]
pub struct Routes(Vec<Route>);

#[derive(Component)]
pub struct Rail {
    route: usize,
    distance: f32,
    /// Cruising speed; `current` eases towards what the road allows.
    speed: f32,
    current: f32,
    /// Non-zero for drivers that change lanes.
    weave: f32,
    /// Sideways shove from contacts. Eases back to the lane.
    pub push: Vec3,
    /// The velocity written last frame, to tell what contacts took off it.
    pub sent: Vec3,
    /// Seconds spent blocked at a standstill.
    pub stuck: f32,
    /// Seconds left in a panic reaction. Only civilians panic.
    pub panic: f32,
    pub dodge: Dodge,
    /// Horizontal direction away from the gunfire or blast that panicked this driver.
    pub away: Vec3,
}

impl Rail {
    pub fn distance(&self) -> f32 {
        self.distance
    }

    pub fn current(&self) -> f32 {
        self.current
    }

    fn new(route: usize, distance: f32, speed: f32) -> Self {
        Self {
            route,
            distance,
            speed,
            current: speed,
            weave: 0.0,
            push: Vec3::ZERO,
            sent: Vec3::ZERO,
            stuck: 0.0,
            panic: 0.0,
            dodge: Dodge::Brake,
            away: Vec3::ZERO,
        }
    }
}

/// How a civilian reacts when gunfire or a blast lands near it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Dodge {
    #[default]
    Brake,
    Swerve,
    Flee,
}

/// Seconds a panic reaction lasts after the last shot or blast nearby.
pub const PANIC_TIME: f32 = 2.5;

/// How fast a contact shove eases back to the lane.
const PUSH_RELAX: f32 = 1.5;
/// Blocked this long, a driver is let through its obstacle instead of freezing.
const STUCK_LIMIT: f32 = 4.0;

const ACCELERATE: f32 = 6.0;
const BRAKE: f32 = 14.0;
/// Following distance, and how far ahead a corner starts to slow a driver.
const GAP: f32 = 11.0;
const CORNER: f32 = 14.0;

/// Eases `current` towards `wanted`, braking harder than accelerating.
fn throttle(current: f32, wanted: f32, dt: f32) -> f32 {
    if wanted > current { (current + ACCELERATE * dt).min(wanted) } else { (current - BRAKE * dt).max(wanted) }
}

#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Approach,
    Attack,
    Evade,
}

#[derive(Component)]
pub struct Raider {
    velocity: Vec3,
    mood: Mood,
    timer: f32,
    reload: f32,
    /// Seeds the evasive direction, so wings don't move in step.
    quirk: f32,
    hunts_police: bool,
    last_hp: f32,
    /// Heavies carry the homing missile.
    heavy: bool,
    /// Seconds of missile lock held on the ship. Zero when not locking.
    pub lock: f32,
    /// Seconds before a new lock may start, after flares broke one.
    pub relock: f32,
    missile_reload: f32,
}

const MISSILE_RELOAD: f32 = 9.0;
/// Pause before a broken lock can start over.
const RELOCK_TIME: f32 = 4.0;

impl Raider {
    pub fn new(index: u32, hunts_police: bool, hp: f32) -> Self {
        Self {
            velocity: Vec3::ZERO,
            mood: Mood::Approach,
            timer: 0.0,
            reload: 2.0 + index as f32 * 0.4,
            quirk: index as f32 * 2.4,
            hunts_police,
            last_hp: hp,
            heavy: index % 3 == 2,
            lock: 0.0,
            relock: 0.0,
            missile_reload: 4.0,
        }
    }

    /// Flares spoil the lock; the raider must wait before it starts another.
    pub fn break_lock(&mut self) {
        self.lock = 0.0;
        self.relock = RELOCK_TIME;
    }
}

/// A friendly cruiser sent in as escalation. Flies the air lane and shoots hostiles only.
#[derive(Component)]
pub struct Ally {
    reload: f32,
}

#[derive(Component)]
pub struct Flee;

/// First of the four ground-level avenue lanes.
const STREET_ROUTE: usize = 16;

pub const CARRIER_START: Vec3 = vec3(0.0, 9.0, 130.0);
const CARRIER_SPEED: f32 = 6.5;
/// Civilian car footprint, from its mesh.
const CAR_LENGTH: f32 = 4.0;
const CAR_HALF_WIDTH: f32 = 0.95;

/// Police spinner footprint, scaled with the model.
fn spinner_body(scale: f32, mass: f32) -> Body {
    Body::along(4.7 * scale, 1.1 * scale, mass)
}
/// The air lane the two patrol cars circle on; see `build_routes`.
const PATROL_ROUTE: usize = 4;

pub struct AiPlugin;

impl Plugin for AiPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, build_routes)
            .add_systems(Update, (panic::startle, rails, raiders, flee, inertia).chain().in_set(Flight::Simulate))
            .add_systems(Update, allies.in_set(Flight::Simulate))
            // Time is paused in the briefing, so this only puts traffic on its lanes.
            .add_systems(Update, rails.run_if(in_state(GameState::Briefing)));
    }
}

/// Up the avenue on the right-hand side and back down the other, between two points.
fn avenue(lane: f32, y: f32, south: f32, north: f32) -> Route {
    Route::new(vec![vec3(lane, y, south), vec3(lane, y, north), vec3(-lane, y, north), vec3(-lane, y, south)])
}

fn build_routes(mut commands: Commands) {
    // Route 0 is the convoy's loop, hovering over the middle lanes.
    let mut routes = vec![avenue(6.75, 4.0, 140.0, -150.0)];
    for (i, y) in [1.0, 27.0, 43.0, 1.0, 34.0].into_iter().enumerate() {
        let k = i as i32;
        routes.push(Route::block(-2, 2, -4 + k % 3, 3 + k % 3, y));
        routes.push(Route::block(-5, -1, -6 + k, k, y + 0.01));
        routes.push(Route::block(1, 5, -k, 6 - k, y + 0.02));
    }
    // Ground traffic turns round short of the barricade on either side of it.
    for lane in [2.25, 11.25] {
        routes.push(avenue(lane, 1.0, 196.0, 56.0));
        routes.push(avenue(lane, 1.0, 24.0, -240.0));
    }
    commands.insert_resource(Routes(routes));
}

/// A GLB under a root that carries the gameplay components.
fn model(commands: &mut Commands, assets: &AssetServer, name: &str, transform: Transform, scale: f32, bundle: impl Bundle) {
    commands
        .spawn((transform, Visibility::default(), MissionEntity, bundle))
        .with_child((
            WorldAssetRoot(assets.load(GltfAssetLabel::Scene(0).from_asset(format!("models/{name}.glb")))),
            Transform::from_scale(Vec3::splat(scale)),
        ));
}

/// Civilians are a few instanced boxes each, so hundreds stay cheap.
pub fn spawn_civilians(commands: &mut Commands, meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, count: u32) {
    let body = meshes.add(Cuboid::new(1.9, 0.9, 4.0));
    let lamp = meshes.add(Cuboid::new(1.7, 0.18, 0.12));
    let paints = [(0.12, 0.13, 0.16), (0.22, 0.05, 0.05), (0.05, 0.12, 0.2), (0.3, 0.3, 0.32)].map(|(r, g, b)| {
        materials.add(StandardMaterial {
            base_color: Color::srgb(r, g, b),
            metallic: 0.8,
            perceptual_roughness: 0.25,
            ..default()
        })
    });
    let mut glow = |c: LinearRgba| materials.add(StandardMaterial { emissive_exposure_weight: 1.0, emissive: c * 5400.0, ..default() });
    let head = glow(LinearRgba::rgb(1.0, 0.9, 0.7));
    let tail = glow(LinearRgba::rgb(1.0, 0.03, 0.01));
    let phone = crate::touch::enabled();
    for i in 0..count as i32 {
        let route = 1 + (i as usize % 15);
        commands
            .spawn((
                Mesh3d(body.clone()),
                MeshMaterial3d(paints[i as usize % paints.len()].clone()),
                Transform::default(),
                Target::new(Kind::Civilian, 25.0, 0.0, 2.4),
                // Spaced out along the lane so nobody starts inside another car.
                Rail::new(route, (i / 15) as f32 * 47.0 + textures::hash(i, 1, 3) * 20.0, 9.0 + (route % 5) as f32 * 2.5),
                Body::along(CAR_LENGTH, CAR_HALF_WIDTH, 1.0),
                MissionEntity,
            ))
            .with_children(|car| {
                for (z, material) in [(-2.02, &head), (2.02, &tail)] {
                    car.spawn((
                        Mesh3d(lamp.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::from_xyz(0.0, 0.05, z),
                        NotShadowCaster,
                    ))
                    .insert_if(world::lod(0.0, 110.0), || phone);
                }
            });
    }
}

/// The marked convoy trucks, placed and flagged by the mission script.
pub fn spawn_convoy(commands: &mut Commands, assets: &AssetServer, trucks: &[Truck]) {
    for truck in trucks {
        let mut target = Target::new(Kind::Truck, 160.0, 40.0, 4.0);
        target.illegal = truck.illegal;
        let mut rail = Rail::new(0, truck.distance, 8.0);
        rail.weave = truck.weave;
        model(commands, assets, "cargo_carrier", Transform::default(), 0.55, (target, rail, Body::along(5.8, 1.0, 6.0)));
    }
}

/// Police cruisers on the avenue and convoy loop, plus lamp cars and the avenue traffic.
pub fn spawn_escorts(commands: &mut Commands, assets: &AssetServer, meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, spawns: &Spawns) {
    // Cruisers working the avenue at street level, lightbars going.
    for i in 0..spawns.street_cruisers as usize {
        let rail = Rail::new(STREET_ROUTE + i % 4, (i / 4) as f32 * 130.0 + 5.0, 12.0);
        let target = Target::new(Kind::Police, 120.0, 40.0, 3.0);
        model(commands, assets, "police_spinner", Transform::default(), 1.1, (target, rail, spinner_body(1.1, 2.0)));
    }
    for &distance in &spawns.convoy_cruisers {
        let rail = Rail::new(0, distance, 8.0);
        let target = Target::new(Kind::Police, 120.0, 40.0, 3.0);
        model(commands, assets, "police_spinner", Transform::default(), 0.9, (target, rail, spinner_body(0.9, 2.0)));
    }
    // Extra civilians so the avenue reads as a busy road.
    let body = meshes.add(Cuboid::new(1.9, 0.9, 4.0));
    let tail = meshes.add(Cuboid::new(1.7, 0.2, 0.12));
    let paint = materials.add(StandardMaterial { base_color: Color::srgb(0.2, 0.22, 0.26), metallic: 0.7, perceptual_roughness: 0.2, ..default() });
    let red = materials.add(StandardMaterial { emissive_exposure_weight: 1.0, emissive: LinearRgba::rgb(1.0, 0.03, 0.01) * 4500.0, ..default() });
    let phone = crate::touch::enabled();
    for i in 0..spawns.avenue_civilians as usize {
        let rail = Rail::new(STREET_ROUTE + i % 4, 30.0 + (i / 4) as f32 * 24.0, 11.0);
        commands
            .spawn((Mesh3d(body.clone()), MeshMaterial3d(paint.clone()), Transform::default(), Target::new(Kind::Civilian, 25.0, 0.0, 2.4), rail, Body::along(CAR_LENGTH, CAR_HALF_WIDTH, 1.0), MissionEntity))
            .with_children(|car| {
                car.spawn((Mesh3d(tail.clone()), MeshMaterial3d(red.clone()), Transform::from_xyz(0.0, 0.05, 2.02), NotShadowCaster))
                    .insert_if(world::lod(0.0, 110.0), || phone);
            });
    }
    let body = meshes.add(Cuboid::new(1.4, 0.45, 1.4));
    let lamp = meshes.add(Sphere::new(0.28));
    let shell = materials.add(StandardMaterial {
        base_color: Color::srgb(0.08, 0.1, 0.14),
        metallic: 0.8,
        perceptual_roughness: 0.3,
        ..default()
    });
    let blue = materials.add(StandardMaterial { emissive_exposure_weight: 1.0, emissive: LinearRgba::rgb(0.05, 0.3, 1.0) * 9000.0, ..default() });
    for i in 0..spawns.lamp_cars as usize {
        commands
            .spawn((
                Mesh3d(body.clone()),
                MeshMaterial3d(shell.clone()),
                Transform::default(),
                Target::new(Kind::Police, 30.0, 0.0, 1.4),
                Rail::new(1 + i % 15, i as f32 * 61.0, 17.0),
                Body::along(1.4, 0.7, 1.0),
                MissionEntity,
            ))
            .with_child((Mesh3d(lamp.clone()), MeshMaterial3d(blue.clone()), Transform::from_xyz(0.0, -0.3, -0.6), NotShadowCaster));
    }
}

pub const BARRICADE: Vec3 = vec3(0.0, 1.2, 40.0);

/// A line of cruisers centred on `BARRICADE`, eight metres apart, and patrols circling above.
pub fn spawn_barricade(commands: &mut Commands, assets: &AssetServer, count: u32, patrols: u32) {
    let cruiser = || Target::new(Kind::Police, 180.0, 40.0, 3.4);
    let middle = (count as f32 - 1.0) / 2.0;
    for i in 0..count {
        let offset = i as f32 - middle;
        let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2 + offset * 0.18);
        let at = Transform::from_translation(BARRICADE + Vec3::X * offset * 8.0).with_rotation(turn);
        model(commands, assets, "police_spinner", at, 1.3, (cruiser(), spinner_body(1.3, 2.0).free()));
    }
    for i in 0..patrols {
        let rail = Rail::new(PATROL_ROUTE, i as f32 * 90.0, 14.0);
        model(commands, assets, "police_spinner", Transform::default(), 1.3, (cruiser(), rail, spinner_body(1.3, 2.0)));
    }
}

pub fn spawn_raider(commands: &mut Commands, assets: &AssetServer, at: Vec3, index: u32, hunts_police: bool) {
    let heavy = index % 3 == 2;
    let target = if heavy { Target::new(Kind::Raider, 140.0, 60.0, 5.6) } else { Target::new(Kind::Raider, 60.0, 25.0, 3.6) };
    let body = if heavy { Body::sphere(4.0, 1.2) } else { Body::sphere(2.6, 0.5) };
    let raider = Raider::new(index, hunts_police, target.max);
    model(commands, assets, "raider_drone", Transform::from_translation(at), if heavy { 1.9 } else { 1.15 }, (target, raider, body));
}

pub fn spawn_carrier(commands: &mut Commands, assets: &AssetServer) {
    let mut target = Target::new(Kind::Carrier, 600.0, 200.0, 6.5);
    target.illegal = true;
    target.scanned = true;
    model(commands, assets, "cargo_carrier", Transform::from_translation(CARRIER_START), 1.2, (target, Flee, Body::along(12.6, 2.1, 40.0)));
}

/// Stacks of contraband crates that can be shot apart.
pub fn spawn_props(commands: &mut Commands, meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, count: u32) {
    let crate_mesh = meshes.add(Cuboid::from_length(1.8));
    let material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.5, 0.33, 0.03),
        emissive_exposure_weight: 1.0, emissive: LinearRgba::rgb(0.4, 0.2, 0.0) * 120.0,
        metallic: 0.5,
        perceptual_roughness: 0.4,
        ..default()
    });
    for i in 0..count as i32 {
        let side = if i % 2 == 0 { -15.0 } else { 15.0 };
        commands.spawn((
            Mesh3d(crate_mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::from_xyz(side, 0.9, 120.0 - (i / 2) as f32 * 23.0)
                .with_rotation(Quat::from_rotation_y(i as f32)),
            Target::new(Kind::Prop, 18.0, 0.0, 1.5),
            Body::sphere(0.9, 0.4).free(),
            MissionEntity,
        ));
    }
}

/// Escalation reinforcement: a friendly cruiser on the air lane.
pub fn spawn_ally(commands: &mut Commands, assets: &AssetServer, index: u32) {
    let target = Target::new(Kind::Police, 120.0, 40.0, 3.0);
    let rail = Rail::new(PATROL_ROUTE, index as f32 * 45.0, 14.0);
    model(commands, assets, "police_spinner", Transform::default(), 1.1, (target, rail, spinner_body(1.1, 2.0), Ally { reload: 0.0 }));
}

/// Allies fire at the nearest raider in range. Their bolts only ever hit hostiles.
pub(crate) fn allies(
    mut commands: Commands,
    time: Res<Time>,
    assets: Res<FxAssets>,
    mut allies: Query<(&Transform, &mut Ally)>,
    raiders: Query<(&Transform, &Target), With<Raider>>,
    mut sfx: MessageWriter<Sfx>,
) {
    let dt = time.delta_secs();
    for (transform, mut ally) in &mut allies {
        ally.reload = (ally.reload - dt).max(0.0);
        if ally.reload > 0.0 {
            continue;
        }
        let from = transform.translation;
        // Lead the raider: the bolt takes distance / speed to arrive.
        let Some((to, velocity)) = raiders
            .iter()
            .map(|(t, target)| (t.translation, target.velocity))
            .filter(|(p, _)| p.distance(from) < 120.0)
            .min_by(|a, b| a.0.distance(from).total_cmp(&b.0.distance(from)))
        else {
            continue;
        };
        ally.reload = 0.9;
        let aim = to + velocity * (to.distance(from) / 170.0);
        let direction = (aim - from).normalize_or_zero();
        let mut shot = Projectile::new(direction * 170.0, 12.0, false);
        shot.only_hostile = true;
        let at = from + direction * 4.0;
        commands.spawn((shot, assets.bolt(), Transform::from_translation(at).looking_to(direction, Vec3::Y), MissionEntity, NotShadowCaster));
        sfx.write(Sfx::Cannon);
    }
}

pub(crate) fn rails(
    time: Res<Time>,
    routes: Res<Routes>,
    mut movers: Query<(Entity, &mut Transform, &mut Rail, &mut Target, &mut Body)>,
) {
    let dt = time.delta_secs();
    // Where everyone is along their lane, so followers can queue.
    let mut lanes: Vec<Vec<(f32, Entity)>> = routes.0.iter().map(|_| Vec::new()).collect();
    for (entity, _, rail, _, _) in &movers {
        lanes[rail.route].push((rail.distance.rem_euclid(routes.0[rail.route].length), entity));
    }
    for lane in &mut lanes {
        lane.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    for (entity, mut transform, mut rail, mut target, mut body) in &mut movers {
        let route = &routes.0[rail.route];
        let lane = &lanes[rail.route];
        let here = rail.distance.rem_euclid(route.length);
        body.ghost = (body.ghost - dt).max(0.0);
        rail.panic = (rail.panic - dt).max(0.0);
        let before = (route.at(rail.distance + 3.0).0 - route.at(rail.distance - 3.0).0).normalize_or(Vec3::NEG_Z);
        // Whatever contacts took off the velocity we sent is gone for good.
        rail.current = (rail.current - (rail.sent - target.velocity).dot(before)).max(0.0);
        let ahead = lane
            .iter()
            .position(|(_, e)| *e == entity)
            .filter(|_| lane.len() > 1)
            .map_or(f32::MAX, |i| (lane[(i + 1) % lane.len()].0 - here).rem_euclid(route.length));
        let mut wanted = rail.speed;
        if rail.panic > 0.0 {
            wanted = match rail.dodge {
                Dodge::Brake => 0.0,
                Dodge::Swerve => rail.speed * 1.1,
                Dodge::Flee => rail.speed * 2.4,
            };
        }
        if route.to_corner(rail.distance) < CORNER {
            wanted *= 0.45;
        }
        if ahead < GAP {
            wanted *= ((ahead - 5.0) / (GAP - 5.0)).clamp(0.0, 1.0);
        }
        if target.disabled > 0.0 {
            wanted = 0.0;
        }
        // Blocked by something it cannot queue behind: let it through rather than freeze.
        if body.touching && target.disabled <= 0.0 && rail.panic <= 0.0 && rail.current < 0.5 && rail.speed > 3.0 {
            rail.stuck += dt;
        } else {
            rail.stuck = 0.0;
        }
        if rail.stuck > STUCK_LIMIT {
            rail.stuck = 0.0;
            rail.push = Vec3::ZERO;
            body.ghost = 2.0;
        }
        rail.current = throttle(rail.current, wanted, dt);
        rail.distance += rail.current * dt;

        let (mut at, _) = route.at(rail.distance);
        // Looking a few metres either side turns corners gradually.
        let heading = (route.at(rail.distance + 3.0).0 - route.at(rail.distance - 3.0).0).normalize_or(Vec3::NEG_Z);
        if rail.weave > 0.0 {
            // Signals out one lane and back.
            let swing = ((rail.distance * 0.045 + rail.weave * 2.0).sin() * 2.5 - 1.0).clamp(0.0, 1.0);
            at += heading.cross(Vec3::Y) * swing * swing * (3.0 - 2.0 * swing) * 4.5;
        }
        // Swerving shoves sideways, away from the side the shot came from, then eases back to the lane.
        if rail.dodge == Dodge::Swerve && rail.panic > PANIC_TIME - 0.9 {
            let lateral = heading.cross(Vec3::Y);
            let side = if rail.away.dot(lateral) < 0.0 { -1.0 } else { 1.0 };
            rail.push += lateral * side * 5.0 * dt;
        }
        rail.push *= (-PUSH_RELAX * dt).exp();
        at += rail.push;
        target.velocity = heading * rail.current;
        rail.sent = target.velocity;
        transform.translation = at;
        transform.look_to(heading, Vec3::Y);
    }
}

/// Sprung body motion: vehicles squat, dive and lean as their velocity changes.
#[derive(Component, Default)]
pub struct Inertia {
    last: Option<Vec3>,
    /// x = pitch, y = roll, in radians.
    tilt: Vec2,
    rate: Vec2,
}

impl Inertia {
    /// (pitch, roll) of the sprung body; negative pitch is nose down.
    pub fn tilt(&self) -> Vec2 {
        self.tilt
    }

    /// `local` is acceleration in the vehicle's frame: x right, y forward.
    pub fn step(&mut self, velocity: Vec3, heading: Quat, dt: f32) -> Quat {
        let accel = (velocity - self.last.unwrap_or(velocity)) / dt.max(1e-4);
        self.last = Some(velocity);
        let local = vec2(accel.dot(heading * Vec3::X), accel.dot(heading * Vec3::NEG_Z));
        // Braking drops the nose; cornering leans the body out.
        let goal = vec2((local.y * 0.014).clamp(-0.2, 0.2), (local.x * 0.012).clamp(-0.25, 0.25));
        let dt = dt.min(0.05);
        self.rate += ((goal - self.tilt) * 70.0 - self.rate * 8.0) * dt;
        self.tilt += self.rate * dt;
        Quat::from_euler(EulerRot::XYZ, self.tilt.x, 0.0, self.tilt.y)
    }
}

#[allow(clippy::type_complexity)]
fn inertia(
    time: Res<Time>,
    mut vehicles: Query<(&mut Transform, &mut Inertia, &Target, Option<&Children>, Has<Rail>), Without<WorldAssetRoot>>,
    mut models: Query<&mut Transform, With<WorldAssetRoot>>,
) {
    let dt = time.delta_secs();
    if dt == 0.0 {
        return;
    }
    for (mut transform, mut body, target, children, rail) in &mut vehicles {
        let tilt = body.step(target.velocity, transform.rotation, dt);
        let model = children.into_iter().flatten().find(|c| models.contains(**c));
        if let Some(mut model) = model.and_then(|c| models.get_mut(*c).ok()) {
            model.rotation = tilt;
        } else if rail {
            // `rails` rewrites the rotation every frame, so this cannot accumulate.
            transform.rotation *= tilt;
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn raiders(
    mut commands: Commands,
    time: Res<Time>,
    colliders: Res<Colliders>,
    assets: Res<FxAssets>,
    ship: Single<(&Transform, &Player), Without<Raider>>,
    police: Query<(&Transform, &Target), Without<Raider>>,
    mut drones: Query<(&mut Transform, &mut Raider, &mut Target)>,
    tuning: Res<GameplayTuning>,
    mut sfx: MessageWriter<Sfx>,
) {
    let dt = time.delta_secs().min(0.05);
    let (ship, player) = *ship;
    for (mut transform, mut drone, mut target) in &mut drones {
        // Contacts write the velocity onto `target`; pick it up before flying on.
        drone.velocity = target.velocity;
        // Attacking drones face whatever they are shooting at.
        let mut aim = ship.translation - transform.translation;
        if target.disabled > 0.0 {
            // Stalled drones sink until their systems come back.
            drone.lock = 0.0;
            drone.velocity = drone.velocity * (-2.0 * dt).exp() - Vec3::Y * 6.0 * dt;
        } else {
            let position = transform.translation;
            // Police first if this drone was sent for them and any survive.
            let prey = police
                .iter()
                .filter(|(_, t)| drone.hunts_police && t.kind == Kind::Police)
                .min_by(|a, b| a.0.translation.distance(position).total_cmp(&b.0.translation.distance(position)))
                .map(|(t, info)| (t.translation, info.velocity))
                .unwrap_or((ship.translation, player.velocity));
            let to = prey.0 - position;
            let distance = to.length();
            drone.timer -= dt;
            // Taking fire breaks off the attack run.
            let hurt = target.hp + target.shield < drone.last_hp;
            drone.last_hp = target.hp + target.shield;
            if drone.mood != Mood::Evade && (hurt || distance < 22.0) {
                (drone.mood, drone.timer) = (Mood::Evade, 1.6);
                if hurt && drone.quirk % 2.0 < 1.0 {
                    drone.hunts_police = false;
                }
            } else if drone.mood != Mood::Evade || drone.timer <= 0.0 {
                drone.mood = if distance < 85.0 { Mood::Attack } else { Mood::Approach };
            }
            aim = to;
            let toward = to.normalize_or_zero();
            let side = to.cross(Vec3::Y).normalize_or_zero();
            let (goal, speed) = match drone.mood {
                Mood::Approach => (toward + Vec3::Y * 0.25, 34.0),
                Mood::Attack => (toward + side * (time.elapsed_secs() + drone.quirk).sin(), 20.0),
                Mood::Evade => (side * drone.quirk.sin().signum() + Vec3::Y * 0.8 - toward * 0.4, 42.0),
            };
            let mut wanted = goal.normalize_or_zero() * speed;
            // Climb over anything in the flight path, and keep a floor under them.
            if colliders.blocked(position + drone.velocity * 0.7) || position.y < 12.0 {
                wanted += Vec3::Y * 40.0;
            }
            drone.velocity = drone.velocity.lerp(wanted, 1.0 - (-2.2 * dt).exp());

            drone.reload -= dt;
            drone.relock = (drone.relock - dt).max(0.0);
            drone.missile_reload = (drone.missile_reload - dt).max(0.0);
            // Heavies lock on before a missile. The telegraph is the warning for flares.
            let locking = drone.heavy
                && drone.missile_reload <= 0.0
                && drone.relock <= 0.0
                && drone.mood != Mood::Evade
                && (25.0..140.0).contains(&distance)
                && crate::combat::line_of_sight(&colliders, position, ship.translation);
            drone.lock = if locking { drone.lock + dt } else { 0.0 };
            if drone.lock >= tuning.missile_lock {
                drone.lock = 0.0;
                drone.missile_reload = MISSILE_RELOAD;
                let direction = (prey.0 - position).normalize_or_zero();
                let at = position + transform.rotation * vec3(0.0, 0.8, -2.0);
                let mut missile = Projectile::new(direction * 70.0, 28.0, true);
                (missile.missile, missile.trail, missile.ttl) = (true, true, 8.0);
                commands.spawn((
                    missile,
                    Seeker::default(),
                    assets.missile(),
                    Transform::from_translation(at).looking_to(direction, Vec3::Y),
                    MissionEntity,
                    NotShadowCaster,
                ));
                sfx.write(Sfx::Missile);
            }
            if drone.mood == Mood::Attack && drone.reload <= 0.0 && distance < 110.0 {
                drone.reload = 1.3;
                let lead = prey.0 + prey.1 * (distance / 150.0) * 0.6;
                for wing in [-2.9, 2.9] {
                    let at = position + transform.rotation * vec3(wing, 0.0, -2.0);
                    let direction = (lead - at).normalize_or_zero();
                    commands.spawn((
                        Projectile::new(direction * 150.0, 5.0, true),
                        assets.enemy_bolt(),
                        Transform::from_translation(at).looking_to(direction, Vec3::Y),
                        MissionEntity,
                        NotShadowCaster,
                    ));
                }
                sfx.write(Sfx::EnemyFire);
            }
        }
        let mut position = transform.translation + drone.velocity * dt;
        colliders.slide(&mut position, &mut drone.velocity, 2.5);
        transform.translation = position;
        target.velocity = drone.velocity;
        let face = match drone.mood {
            Mood::Attack => aim,
            _ => drone.velocity,
        };
        if face.length_squared() > 1.0 {
            transform.look_to(face, Vec3::Y);
        }
    }
}

pub(crate) fn flee(time: Res<Time>, mut carriers: Query<(&mut Transform, &mut Target), With<Flee>>) {
    let dt = time.delta_secs();
    for (mut transform, mut target) in &mut carriers {
        // Two EMP hits burn out its drive for good.
        let stalled = target.disabled > 0.0 || target.emp_hits >= 2;
        let sprint = if target.hp + target.shield < target.max { 1.35 } else { 1.0 };
        // Ramming shoves carry on and ease back to the run.
        let wanted = if stalled { Vec3::ZERO } else { Vec3::NEG_Z * CARRIER_SPEED * sprint };
        target.velocity = wanted + (target.velocity - wanted) * (-6.0 * dt).exp();
        transform.translation += target.velocity * dt;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braking_dips_the_nose_then_settles() {
        let mut body = Inertia::default();
        let dt = 1.0 / 60.0;
        let mut speed = 14.0;
        body.step(Vec3::NEG_Z * speed, Quat::IDENTITY, dt);
        for _ in 0..30 {
            speed = throttle(speed, 0.0, dt);
            body.step(Vec3::NEG_Z * speed, Quat::IDENTITY, dt);
        }
        assert!(body.tilt.x < -0.1, "nose down is negative pitch: {}", body.tilt.x);
        for _ in 0..240 {
            body.step(Vec3::NEG_Z * speed, Quat::IDENTITY, dt);
        }
        assert!(body.tilt.x.abs() < 0.01);
    }

    #[test]
    fn corner_distance_counts_down_along_each_side() {
        let square = Route::new(vec![Vec3::ZERO, Vec3::X * 10.0, vec3(10.0, 0.0, 10.0), Vec3::Z * 10.0]);
        assert_eq!(square.to_corner(4.0), 6.0);
        assert_eq!(square.to_corner(12.0), 8.0);
    }

    #[test]
    fn route_wraps_and_reports_heading() {
        let square = Route::new(vec![Vec3::ZERO, Vec3::X * 10.0, vec3(10.0, 0.0, 10.0), Vec3::Z * 10.0]);
        assert_eq!(square.length, 40.0);
        assert_eq!(square.at(5.0), (Vec3::X * 5.0, Vec3::X));
        assert_eq!(square.at(45.0), square.at(5.0));
        assert_eq!(square.at(35.0).1, Vec3::NEG_Z);
    }

    fn sphere_gap(app: &App, a: Entity, b: Entity) -> f32 {
        let spheres = |e: Entity| {
            let t = app.world().get::<Transform>(e).unwrap();
            let body = app.world().get::<Body>(e).unwrap();
            body.spheres.iter().map(|&(local, r)| (t.translation + t.rotation * local, r)).collect::<Vec<_>>()
        };
        let (sa, sb) = (spheres(a), spheres(b));
        sa.iter().flat_map(|&(pa, ra)| sb.iter().map(move |&(pb, rb)| pa.distance(pb) - ra - rb)).fold(f32::MAX, f32::min)
    }

    #[test]
    fn queued_car_stops_behind_a_stalled_one_without_overlapping() {
        use bevy::time::TimeUpdateStrategy;
        use std::time::Duration;
        let square = Route::new(vec![vec3(0.0, 1.0, 0.0), vec3(300.0, 1.0, 0.0), vec3(300.0, 1.0, 300.0), vec3(0.0, 1.0, 300.0)]);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)))
            .insert_resource(Colliders::new(vec![], vec![]))
            .insert_resource(Routes(vec![square]))
            .add_systems(Update, (rails, crate::physics::collide).chain());
        let car = || (Transform::default(), Target::new(Kind::Civilian, 25.0, 0.0, 2.4), Body::along(4.0, 0.95, 1.0));
        let stalled = app.world_mut().spawn((car(), Rail::new(0, 60.0, 10.0))).id();
        app.world_mut().get_mut::<Target>(stalled).unwrap().disabled = 1.0e6;
        let follower = app.world_mut().spawn((car(), Rail::new(0, 40.0, 10.0))).id();

        let mut closest = f32::MAX;
        for _ in 0..900 {
            app.update();
            closest = closest.min(sphere_gap(&app, stalled, follower));
        }
        assert!(closest > -0.05, "cars overlapped by {}", -closest);
        let rail = app.world().get::<Rail>(follower).unwrap();
        assert!(rail.current < 0.5, "follower still rolling at {}", rail.current);
        assert!(rail.distance < 60.0);
    }
}
