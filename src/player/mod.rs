//! Gunship input, the VTOL flight model, both cameras and the cockpit.

use bevy::{
    camera::visibility::RenderLayers,
    gltf::GltfMaterialName,
    input::mouse::AccumulatedMouseMotion,
    light::{NotShadowCaster, VolumetricLight},
    prelude::*,
};

use crate::{
    Flight, GameState, MissionEntity,
    ai::Inertia,
    audio::Sfx,
    combat::{Arsenal, fx::Boom},
    renderer::{COCKPIT_LAYER, MainCamera},
    tuning::{FlightMode, GameplayTuning, PlayerHit},
    world::collision::Colliders,
};

pub const SHIP_RADIUS: f32 = 3.2;
const BOOST_COOLDOWN: f32 = 2.0;
/// Extra radius probed for soft wall push-back, in metres.
const SKIN: f32 = 1.5;
/// Top speed a boost can leave you at in decoupled mode.
const BOOST_TOP_SPEED: f32 = 120.0;
/// Seconds between wall spark emissions while skimming.
const SPARK_INTERVAL: f32 = 0.08;

#[derive(Component)]
pub struct Player {
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub boost_cooldown: f32,
    pub hull: f32,
    pub shield: f32,
    pub since_hit: f32,
    pub shake: f32,
    /// Hit origin set by collisions this frame; `report_hits` turns it into a `PlayerHit`.
    pub pending_hit: Option<Vec3>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            velocity: Vec3::ZERO,
            yaw: 0.0,
            pitch: -0.05,
            roll: 0.0,
            boost_cooldown: 0.0,
            hull: 100.0,
            shield: 100.0,
            since_hit: 10.0,
            shake: 0.0,
            pending_hit: None,
        }
    }
}

/// Camera punch from blasts and launches. Keeps the peak, never sums, and decays fast.
#[derive(Resource, Default)]
pub struct CameraPunch {
    pub amount: f32,
}

impl CameraPunch {
    pub fn kick(&mut self, amount: f32) {
        self.amount = self.amount.max(amount).min(1.0);
    }
}

/// Chassis kick from our own cannon and rocket fire, same rules as `CameraPunch`.
#[derive(Resource, Default)]
pub struct Recoil {
    pub kick: f32,
}

impl Recoil {
    pub fn kick(&mut self, amount: f32) {
        self.kick = self.kick.max(amount).min(1.0);
    }
}

/// Exponential decay to zero; tiny values snap to zero so the decay ends.
pub fn decay_kick(amount: f32, dt: f32) -> f32 {
    let left = amount * (-9.0 * dt).exp();
    if left < 1e-3 { 0.0 } else { left }
}

/// Glow mesh and shared emissive material for the weapon barrels and cockpit vents.
#[derive(Resource)]
struct HeatGlowAssets {
    /// Cockpit vent glow.
    vent: Handle<Mesh>,
    /// Barrel glow, larger because it is seen from outside.
    barrel: Handle<Mesh>,
    material: Handle<StandardMaterial>,
}

/// Marks a glow mesh; all of them share one material driven by the heat gauge.
#[derive(Component)]
struct HeatGlow;

impl Player {
    pub fn damage(&mut self, amount: f32) {
        let absorbed = amount.min(self.shield);
        self.shield -= absorbed;
        self.hull = (self.hull - (amount - absorbed)).max(0.0);
        self.since_hit = 0.0;
        self.shake = (self.shake + amount / 25.0).min(1.0);
    }

    /// Shield counts for half of the single integrity figure on the HUD.
    pub fn integrity(&self) -> f32 {
        (self.hull + self.shield) / 2.0
    }
}

/// This frame's pilot commands from keyboard, mouse and gamepad.
#[derive(Resource, Default)]
pub struct Controls {
    /// x = strafe right, y = climb, z = forward.
    pub thrust: Vec3,
    pub look: Vec2,
    pub boost: bool,
    pub fire: bool,
    pub fire_released: bool,
    pub scan: bool,
    /// Weapon slot, or `usize::MAX` to cycle.
    pub select: Option<usize>,
}

#[derive(Resource)]
pub struct ViewState {
    pub cockpit: bool,
    pub airspeed: f32,
}

#[derive(Component)]
pub struct CockpitRoot;
#[derive(Component)]
struct ShipModel;
#[derive(Component)]
struct Plume;
/// A swivelling nacelle; `side` is -1 on the left, 1 on the right.
#[derive(Component)]
struct Pod {
    side: f32,
    angle: f32,
}

pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Controls>()
            .insert_resource(ViewState { cockpit: true, airspeed: 0.0 })
            .add_systems(Startup, spawn_cockpit)
            .add_systems(OnEnter(GameState::Briefing), spawn_ship)
            .init_resource::<CameraPunch>()
            .init_resource::<Recoil>()
            .add_systems(Update, (read_controls, toggle_camera, toggle_flight).in_set(Flight::Input))
            .add_systems(Update, fly.in_set(Flight::Simulate))
            .add_systems(Update, report_hits.after(crate::physics::collide).in_set(Flight::Simulate))
            .add_systems(Update, camera_rig.after(Flight::Simulate).before(Flight::Camera))
            .add_systems(Update, wreck.before(camera_rig))
            .add_systems(Update, (feel_shots, body_motion).chain())
            .add_systems(Update, (dress_cockpit, fit_pods, swivel_pods, plumes, heat_glow));
    }
}

fn spawn_cockpit(
    mut commands: Commands,
    assets: Res<AssetServer>,
    camera: Single<Entity, With<MainCamera>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let glow = HeatGlowAssets {
        vent: meshes.add(Cuboid::new(0.07, 0.008, 0.012)),
        barrel: meshes.add(Sphere::new(0.13)),
        material: materials.add(heat_material()),
    };
    // Vent slots on the glare shield lip, from the cockpit model (Blender Y forward, Z up).
    let vents = [vec3(-0.68, -0.33, -0.94), vec3(0.68, -0.33, -0.94)];
    let (mesh, material) = (glow.vent.clone(), glow.material.clone());
    commands.insert_resource(glow);
    let cockpit = commands
        .spawn((
            CockpitRoot,
            WorldAssetRoot(assets.load(GltfAssetLabel::Scene(0).from_asset("models/cockpit.glb"))),
            Transform::default(),
            Visibility::Hidden,
        ))
        .with_child((
            PointLight { color: Color::srgb(0.3, 0.9, 0.7), intensity: 3000.0, range: 3.0, ..default() },
            Transform::from_xyz(0.0, -0.15, -0.7),
        ))
        .with_children(|cockpit| {
            for at in vents {
                cockpit.spawn((
                    HeatGlow,
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(material.clone()),
                    RenderLayers::layer(COCKPIT_LAYER),
                    NotShadowCaster,
                    Transform::from_translation(at),
                ));
            }
        })
        .id();
    commands.entity(*camera).add_child(cockpit);
}

/// The cockpit must stay out of the reflection pass, and scene meshes don't
/// inherit render layers, so tag them as they appear.
fn dress_cockpit(
    mut commands: Commands,
    added: Query<Entity, Added<GltfMaterialName>>,
    parents: Query<&ChildOf>,
    cockpit: Query<(), With<CockpitRoot>>,
) {
    for entity in &added {
        if parents.iter_ancestors(entity).any(|a| cockpit.contains(a)) {
            commands.entity(entity).insert((RenderLayers::layer(COCKPIT_LAYER), NotShadowCaster));
        }
    }
}

fn heat_material() -> StandardMaterial {
    StandardMaterial { base_color: Color::srgb(0.05, 0.05, 0.05), emissive_exposure_weight: 1.0, ..default() }
}

fn spawn_ship(
    mut commands: Commands,
    assets: Res<AssetServer>,
    existing: Query<Entity, With<MissionEntity>>,
    glow: Res<HeatGlowAssets>,
    mut view: ResMut<ViewState>,
    mut mode: ResMut<FlightMode>,
) {
    // Restarting a sortie clears the previous one. Runs before anything respawns
    // because commands apply in order.
    for entity in &existing {
        commands.entity(entity).try_despawn();
    }
    view.cockpit = true;
    mode.decoupled = false;
    // Plasma barrels, matching the muzzle points in `combat::fire`.
    let barrels = [vec3(-0.5, -0.7, -4.6), vec3(0.5, -0.7, -4.6)];
    commands
        .spawn((
            Player::default(),
            crate::physics::Body::sphere(SHIP_RADIUS, 3.0),
            MissionEntity,
            // Above the deck bridge at street_z(3), which tops out near 23 m.
            Transform::from_xyz(0.0, 36.0, 190.0),
            Visibility::default(),
        ))
        .with_children(|ship| {
            ship.spawn((
                ShipModel,
                Inertia::default(),
                WorldAssetRoot(assets.load(GltfAssetLabel::Scene(0).from_asset("models/havr_x_gunship.glb"))),
                Visibility::default(),
            ))
            .with_children(|model| {
                for at in barrels {
                    model.spawn((
                        HeatGlow,
                        Mesh3d(glow.barrel.clone()),
                        MeshMaterial3d(glow.material.clone()),
                        NotShadowCaster,
                        Transform::from_translation(at),
                    ));
                }
            });
            ship.spawn((
                SpotLight {
                    color: Color::srgb(0.9, 0.95, 1.0),
                    intensity: 9_000_000.0,
                    range: 160.0,
                    inner_angle: 0.1,
                    outer_angle: 0.3,
                    shadow_maps_enabled: true,
                    ..default()
                },
                VolumetricLight,
                Transform::from_xyz(0.0, -1.0, -3.4).looking_to(vec3(0.0, -0.22, -1.0), Vec3::Y),
            ));
        });
}

pub fn read_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    pads: Query<&Gamepad>,
    time: Res<Time>,
    mut controls: ResMut<Controls>,
) {
    let axis = |plus: &[KeyCode], minus: &[KeyCode]| {
        keys.any_pressed(plus.iter().copied()) as i32 as f32
            - keys.any_pressed(minus.iter().copied()) as i32 as f32
    };
    use KeyCode::*;
    let mut thrust = vec3(
        axis(&[KeyD], &[KeyA]),
        axis(&[Space, KeyE], &[ControlLeft, KeyQ]),
        axis(&[KeyW], &[KeyS]),
    );
    let mut look = motion.delta * 0.0022;
    let mut boost = keys.just_pressed(ShiftLeft) || keys.just_pressed(ShiftRight);
    let mut fire = mouse.pressed(MouseButton::Left);
    let mut released = mouse.just_released(MouseButton::Left);
    let mut scan = keys.pressed(KeyF) || mouse.pressed(MouseButton::Right);
    let mut select = [Digit1, Digit2, Digit3, Digit4].iter().position(|k| keys.just_pressed(*k));

    for pad in &pads {
        let deadzone = |v: Vec2| if v.length() < 0.15 { Vec2::ZERO } else { v };
        let left = deadzone(pad.left_stick());
        let right = deadzone(pad.right_stick());
        let button = |b| pad.pressed(b) as i32 as f32;
        thrust += vec3(
            left.x,
            button(GamepadButton::RightTrigger) - button(GamepadButton::LeftTrigger),
            left.y,
        );
        look += vec2(right.x, -right.y) * 2.4 * time.delta_secs();
        boost |= pad.just_pressed(GamepadButton::South);
        fire |= pad.pressed(GamepadButton::RightTrigger2);
        released |= pad.just_released(GamepadButton::RightTrigger2);
        scan |= pad.pressed(GamepadButton::LeftTrigger2);
        if pad.just_pressed(GamepadButton::East) {
            select = Some(usize::MAX);
        }
    }
    *controls = Controls {
        thrust: thrust.clamp(Vec3::splat(-1.0), Vec3::splat(1.0)),
        look,
        boost,
        fire,
        fire_released: released,
        scan,
        select,
    };
}

fn toggle_camera(keys: Res<ButtonInput<KeyCode>>, pads: Query<&Gamepad>, mut view: ResMut<ViewState>) {
    if keys.just_pressed(KeyCode::KeyC) || pads.iter().any(|p| p.just_pressed(GamepadButton::West)) {
        view.cockpit = !view.cockpit;
    }
}

fn toggle_flight(keys: Res<ButtonInput<KeyCode>>, mut mode: ResMut<FlightMode>) {
    if keys.just_pressed(KeyCode::KeyV) {
        mode.decoupled = !mode.decoupled;
    }
}

/// Clamps `v` to the faster of `prev` and `floor`, so thrust cannot run away
/// in decoupled mode while a boost that already exceeded it can still decay.
pub fn cap_speed(v: Vec3, prev: Vec3, floor: f32) -> Vec3 {
    v.clamp_length_max(prev.length().max(floor))
}

/// One step of the flight model: thrust in the yaw frame, then damping.
/// Coupled bleeds sideways drift fast and hovers; decoupled keeps momentum.
pub fn thrust_step(
    velocity: Vec3,
    yaw: f32,
    pitch: f32,
    thrust: Vec3,
    dt: f32,
    tuning: &GameplayTuning,
    decoupled: bool,
) -> Vec3 {
    let heading = Quat::from_rotation_y(yaw);
    let right = heading * Vec3::X;
    // Some of the nose pitch feeds forward thrust, so aiming down dives.
    let forward = (heading * Quat::from_rotation_x(pitch * 0.6)) * Vec3::NEG_Z;
    let accel = forward * thrust.z * 62.0 + right * thrust.x * 48.0 + Vec3::Y * thrust.y * 40.0;
    let mut v = velocity + accel * dt;
    if decoupled {
        v = cap_speed(v, velocity, tuning.decoupled_top_speed);
        return v * (-tuning.decoupled_damping * dt).exp();
    }
    // Sideways drift bleeds faster than forward speed.
    let lateral = right * v.dot(right);
    let damping = if thrust.x == 0.0 { tuning.coupled_damping } else { 0.4 };
    v -= lateral * (1.0 - (-damping * dt).exp());
    v * (-0.95 * dt).exp()
}

#[allow(clippy::too_many_arguments)]
pub fn fly(
    time: Res<Time>,
    controls: Res<Controls>,
    colliders: Res<Colliders>,
    tuning: Res<GameplayTuning>,
    mode: Res<FlightMode>,
    mut booms: MessageWriter<Boom>,
    mut spark_clock: Local<f32>,
    mut view: ResMut<ViewState>,
    ship: Single<(&mut Transform, &mut Player)>,
) {
    let dt = time.delta_secs().min(0.05);
    let (mut transform, mut player) = ship.into_inner();

    player.yaw -= controls.look.x;
    player.pitch = (player.pitch - controls.look.y).clamp(-1.0, 1.0);

    let mut velocity =
        thrust_step(player.velocity, player.yaw, player.pitch, controls.thrust, dt, &tuning, mode.decoupled);
    player.boost_cooldown = (player.boost_cooldown - dt).max(0.0);
    if controls.boost && player.boost_cooldown == 0.0 {
        // Dodge along the stick; straight ahead when idle.
        let input = controls.thrust;
        let local = if input == Vec3::ZERO { Vec3::NEG_Z } else { vec3(input.x, input.y, -input.z) };
        velocity += Quat::from_rotation_y(player.yaw) * local.normalize() * 55.0;
        if mode.decoupled {
            velocity = cap_speed(velocity, player.velocity, BOOST_TOP_SPEED);
        }
        player.boost_cooldown = BOOST_COOLDOWN;
        player.shake = (player.shake + 0.5).min(1.0);
    }

    // Soft skin: probe a fatter sphere first. Skimming a wall pushes the ship off
    // it and throws sparks; the hard solve below still stops it at the real radius.
    let target = transform.translation + velocity * dt;
    let mut probe = target;
    let mut probe_velocity = velocity;
    colliders.slide(&mut probe, &mut probe_velocity, SHIP_RADIUS + SKIN);
    let offset = probe - target;
    let depth = offset.length();
    // Floors (normal up) are left to the hard solve, so hovering low does not bounce.
    let wall = (depth > 1e-4).then(|| offset / depth).filter(|n| n.y < 0.7);
    if let Some(normal) = wall {
        let fraction = (depth / SKIN).min(1.0);
        velocity += normal * tuning.wall_bounce_force * fraction * dt;
        let slip = velocity - normal * velocity.dot(normal);
        *spark_clock -= dt;
        if slip.length() > 10.0 && *spark_clock <= 0.0 {
            *spark_clock = SPARK_INTERVAL;
            booms.write(Boom::spark(target - normal * SHIP_RADIUS, false));
        }
    }

    let mut position = target;
    let impact = colliders.slide(&mut position, &mut velocity, SHIP_RADIUS);
    if let Some(normal) = wall.filter(|_| impact > 0.0) {
        // A real hit rebounds a little, capped so it stays a nudge.
        velocity += normal * (impact * 0.25).min(tuning.wall_bounce_force);
    }
    if impact > 18.0 {
        player.damage((impact - 18.0) * 0.6);
        let contact = wall.map_or(position, |n| position - n * SHIP_RADIUS);
        player.pending_hit = Some(contact);
    }
    transform.translation = position;
    player.velocity = velocity;

    // Bank into turns and strafes, returning to level.
    let bank = (controls.look.x / dt.max(1e-4) * -0.12 - controls.thrust.x * 0.35).clamp(-0.6, 0.6);
    player.roll = player.roll.lerp(bank, 1.0 - (-6.0 * dt).exp());
    transform.rotation = Quat::from_euler(EulerRot::YXZ, player.yaw, player.pitch, player.roll);

    player.since_hit += dt;
    if player.since_hit > 4.0 {
        player.shield = (player.shield + 7.0 * dt).min(100.0);
    }
    player.shake = (player.shake - dt * 1.6).max(0.0);
    view.airspeed = (velocity.length() / 70.0).min(1.0);
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn camera_rig(
    time: Res<Time<Real>>,
    controls: Res<Controls>,
    state: Res<State<GameState>>,
    view: Res<ViewState>,
    colliders: Res<Colliders>,
    punch: Res<CameraPunch>,
    recoil: Res<Recoil>,
    ship: Query<(&Transform, &Player), Without<MainCamera>>,
    camera: Single<(&mut Transform, &mut Projection), With<MainCamera>>,
    cockpit: Single<
        (&mut Visibility, &mut Transform),
        (With<CockpitRoot>, Without<MainCamera>, Without<Player>, Without<ShipModel>),
    >,
    mut models: Query<(&mut Visibility, &Inertia), (With<ShipModel>, Without<CockpitRoot>)>,
) {
    let flying = matches!(state.get(), GameState::Playing | GameState::Paused);
    let in_cockpit = view.cockpit && flying;
    let (mut cockpit_visibility, mut cockpit_transform) = cockpit.into_inner();
    *cockpit_visibility = if in_cockpit { Visibility::Visible } else { Visibility::Hidden };
    // The hull's sprung tilt, so braking is felt from the seat too.
    let mut tilt = Vec2::ZERO;
    let dead = ship.single().is_ok_and(|(_, player)| player.hull <= 0.0);
    for (mut model, body) in &mut models {
        // A wreck's model is shown or hidden by `wreck`.
        if !dead {
            *model = if in_cockpit { Visibility::Hidden } else { Visibility::Inherited };
        }
        tilt = body.tilt();
    }
    let (mut camera, mut projection) = camera.into_inner();
    let smoothing = 1.0 - (-14.0 * time.delta_secs()).exp();
    // The active sensor zooms the view.
    if let Projection::Perspective(lens) = &mut *projection {
        let fov = if flying && controls.scan { 46f32 } else { 72f32 }.to_radians();
        lens.fov = lens.fov.lerp(fov, smoothing);
    }
    let Ok((ship, player)) = ship.single() else {
        // Menu flyover down the avenue.
        let t = time.elapsed_secs() * 0.06;
        let eye = vec3(t.sin() * 14.0, 34.0 + (t * 1.7).sin() * 8.0, 130.0 + t.cos() * 60.0);
        *camera = Transform::from_translation(eye).looking_at(vec3(0.0, 24.0, -60.0), Vec3::Y);
        return;
    };
    let t = time.elapsed_secs() * 47.0;
    let wobble = vec3(t.sin() * 1.3, (t * 1.7).cos(), 0.0) * player.shake * player.shake * 0.05;
    // The head lurches into the dash under braking, and the dash dips with the nose.
    cockpit_transform.translation = wobble * 0.4 + vec3(tilt.y * 0.2, tilt.x * 0.25 - 0.07, -tilt.x * 0.5);
    cockpit_transform.rotation = Quat::from_euler(EulerRot::XYZ, tilt.x * 0.25, 0.0, tilt.y * 0.3);
    // Punch and recoil are rotation only and rebuilt each frame, so they never accumulate.
    let jolt = if *state.get() == GameState::Playing {
        punch_offset(punch.amount, time.elapsed_secs()) * Quat::from_rotation_x(recoil.kick * 0.012)
    } else {
        Quat::IDENTITY
    };
    if in_cockpit {
        camera.translation = ship.translation + ship.rotation * (vec3(0.0, 0.9, -1.0) + wobble);
        camera.rotation = ship.rotation * Quat::from_rotation_x(tilt.x * 0.4) * jolt;
    } else {
        let heading = Quat::from_euler(EulerRot::YXZ, player.yaw, player.pitch * 0.6, player.roll * 0.3);
        let mut eye = ship.translation + heading * vec3(0.0, 5.0, 15.0) + wobble;
        // Pull in when a wall is between the ship and the camera.
        let mut reach = 1.0;
        while reach > 0.3 && colliders.blocked(ship.translation.lerp(eye, reach)) {
            reach -= 0.1;
        }
        eye = ship.translation.lerp(eye, reach);
        let from = camera.translation;
        camera.translation = if from.distance(eye) > 40.0 { eye } else { from.lerp(eye, smoothing) };
        camera.rotation = heading * Quat::from_rotation_x(-0.12) * jolt;
    }
}

/// Seconds a wreck burns before it blows apart, and before the result screen shows.
pub const WRECK_TIME: f32 = 2.5;

/// A shot-down ship tumbles, falls and explodes: on impact or after `WRECK_TIME`.
fn wreck(
    time: Res<Time>,
    state: Res<State<GameState>>,
    colliders: Res<Colliders>,
    ship: Single<(&mut Transform, &mut Player)>,
    mut models: Query<&mut Visibility, With<ShipModel>>,
    mut booms: MessageWriter<Boom>,
    mut sfx: MessageWriter<Sfx>,
    lamps: Query<Entity, (With<SpotLight>, With<VolumetricLight>, With<ChildOf>)>,
    mut commands: Commands,
    // (seconds burning, seconds to the next puff); `None` once it has blown up.
    mut burning: Local<Option<(f32, f32)>>,
) {
    let (mut transform, mut player) = ship.into_inner();
    let dt = time.delta_secs().min(0.05);
    // Armed while flying; failing with the hull intact leaves the ship alone.
    if player.hull > 0.0 {
        *burning = Some((0.0, 0.0));
        return;
    }
    if *state.get() != GameState::GameOver {
        return;
    }
    let Some((age, puff)) = burning.as_mut() else { return };
    if *age == 0.0 {
        booms.write(Boom::blast(transform.translation, 3.0));
        sfx.write(Sfx::Explosion);
        // Show the hull even if the pilot was in the cockpit.
        for mut model in &mut models {
            *model = Visibility::Inherited;
        }
    }
    *age += dt;
    *puff -= dt;
    player.velocity += Vec3::NEG_Y * 18.0 * dt;
    let mut position = transform.translation + player.velocity * dt;
    let impact = colliders.slide(&mut position, &mut player.velocity, SHIP_RADIUS);
    transform.translation = position;
    transform.rotate_local(Quat::from_euler(EulerRot::XYZ, 1.6 * dt, 0.7 * dt, 3.5 * dt));
    if *puff <= 0.0 {
        *puff = 0.12;
        booms.write(Boom::smoke(position));
        booms.write(Boom::spark(position, true));
    }
    if impact > 4.0 || *age >= WRECK_TIME {
        booms.write(Boom::blast(position, 9.0));
        sfx.write(Sfx::Explosion);
        // The headlight hangs off the ship, not the model.
        for lamp in &lamps {
            commands.entity(lamp).despawn();
        }
        for mut model in &mut models {
            *model = Visibility::Hidden;
        }
        *burning = None;
    }
}

/// Rotation jitter for a punch of `amount` (0..1). Quadratic so small kicks stay small.
pub fn punch_offset(amount: f32, t: f32) -> Quat {
    let a = amount * amount * 0.03;
    Quat::from_euler(EulerRot::XYZ, (t * 61.0).sin() * a, (t * 47.0).cos() * a, (t * 53.0).sin() * a * 0.5)
}

/// The model's nacelle pivots arrive with the scene; give each a plume and a swivel.
fn fit_pods(
    mut commands: Commands,
    added: Query<(Entity, &Name), Added<Name>>,
    parents: Query<&ChildOf>,
    ships: Query<(), With<ShipModel>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (entity, name) in &added {
        let side = match name.as_str() {
            "pod_l" => -1.0,
            "pod_r" => 1.0,
            _ => continue,
        };
        if !parents.iter_ancestors(entity).any(|a| ships.contains(a)) {
            continue;
        }
        let material = materials.add(StandardMaterial {
            base_color: Color::srgba(0.1, 0.45, 1.0, 0.5),
            emissive_exposure_weight: 1.0,
            emissive: LinearRgba::rgb(0.1, 0.5, 1.0) * 1500.0,
            alpha_mode: AlphaMode::Add,
            ..default()
        });
        commands.entity(entity).insert(Pod { side, angle: std::f32::consts::FRAC_PI_2 }).with_child((
            Plume,
            Mesh3d(meshes.add(Cone::new(0.22, 2.4))),
            MeshMaterial3d(material),
            // Cone tip points out of the nozzle (+Z).
            Transform::from_xyz(0.0, 0.0, 2.5).with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
            NotShadowCaster,
        ));
    }
}

/// Where a nozzle should point, as radians below dead astern: 90 degrees is a
/// hover, small values drive forward, past 90 brakes. `turn` is -1..1, right positive.
pub fn nozzle_angle(side: f32, thrust: Vec3, forward_speed: f32, turn: f32) -> f32 {
    let down = 1.0 + thrust.y * 0.6;
    // The outer nacelle drives harder into a turn or strafe.
    let aft = thrust.z * 1.4 + forward_speed / 60.0 - side * (turn * 0.6 + thrust.x * 0.25);
    down.atan2(aft).clamp(0.05, 2.5)
}

fn swivel_pods(
    time: Res<Time>,
    controls: Res<Controls>,
    ship: Query<(&Transform, &Player), Without<Pod>>,
    mut pods: Query<(&mut Transform, &mut Pod)>,
) {
    let dt = time.delta_secs();
    let (forward_speed, turn) = ship.single().map_or((0.0, 0.0), |(at, player)| {
        let turn = (controls.look.x / dt.max(1e-4) * 0.4).clamp(-1.0, 1.0);
        (player.velocity.dot(*at.forward()), turn)
    });
    for (mut transform, mut pod) in &mut pods {
        let goal = nozzle_angle(pod.side, controls.thrust, forward_speed, turn);
        pod.angle = pod.angle.lerp(goal, 1.0 - (-6.0 * dt).exp());
        transform.rotation = Quat::from_rotation_x(pod.angle);
    }
}

/// The hull dips its nose under braking and squats under power.
fn body_motion(
    time: Res<Time>,
    recoil: Res<Recoil>,
    ship: Query<(&Transform, &Player), Without<ShipModel>>,
    mut model: Query<(&mut Transform, &mut Inertia), With<ShipModel>>,
) {
    let dt = time.delta_secs();
    let Ok((ship, player)) = ship.single() else { return };
    for (mut transform, mut body) in &mut model {
        if dt > 0.0 {
            transform.rotation = body.step(player.velocity, ship.rotation, dt);
        }
        // Set, not added, so the kick cannot build up. +Z is aft.
        transform.translation = Vec3::Z * recoil.kick * 0.25;
    }
}

/// Turns this frame's shots and blasts into camera punch and chassis recoil, then
/// lets both decay. Everything is off outside flight so photo mode stays still.
#[allow(clippy::too_many_arguments)]
fn feel_shots(
    time: Res<Time>,
    state: Res<State<GameState>>,
    arsenal: Res<Arsenal>,
    ship: Query<&Transform, With<Player>>,
    mut last: Local<Option<(f32, u32, u32)>>,
    mut punch: ResMut<CameraPunch>,
    mut recoil: ResMut<Recoil>,
    mut booms: MessageReader<Boom>,
) {
    if *state.get() != GameState::Playing {
        *punch = CameraPunch::default();
        *recoil = Recoil::default();
        for _ in booms.read() {}
        *last = None;
        return;
    }
    let dt = time.delta_secs();
    let previous = last.unwrap_or((arsenal.heat, arsenal.rockets, arsenal.missiles));
    // Heat only rises on a shot; rockets and missiles only fall on a launch.
    if arsenal.heat > previous.0 {
        recoil.kick(0.2);
    }
    if arsenal.rockets < previous.1 {
        recoil.kick(0.6);
        punch.kick(0.15);
    }
    if arsenal.missiles < previous.2 {
        punch.kick(0.5);
        recoil.kick(0.3);
    }
    *last = Some((arsenal.heat, arsenal.rockets, arsenal.missiles));
    if let Ok(ship) = ship.single() {
        for boom in booms.read() {
            if let Boom::Blast { at, size } = *boom {
                let reach = 40.0 + size * 4.0;
                let near = (1.0 - at.distance(ship.translation) / reach).clamp(0.0, 1.0);
                punch.kick(near * (0.4 + 0.1 * size).min(1.0));
            }
        }
    }
    punch.amount = decay_kick(punch.amount, dt);
    recoil.kick = decay_kick(recoil.kick, dt);
}

/// Routes collision and bolt damage to the HUD's direction arcs.
fn report_hits(mut ship: Single<&mut Player>, mut hits: MessageWriter<PlayerHit>) {
    if let Some(from) = ship.pending_hit.take() {
        hits.write(PlayerHit { from });
    }
}

/// Keeps every barrel and vent glow on the same ramp: white-hot at a full gauge,
/// with a flare while overheated.
fn heat_glow(arsenal: Res<Arsenal>, glow: Res<HeatGlowAssets>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let Some(mut material) = materials.get_mut(&glow.material) else { return };
    let heat = arsenal.heat.clamp(0.0, 1.0);
    let level = if arsenal.overheated { 1.0 } else { heat * heat };
    material.emissive = LinearRgba::rgb(1.0, 0.1 + 0.3 * level, 0.02) * 500.0 * level;
}

fn plumes(time: Res<Time>, controls: Res<Controls>, mut plumes: Query<&mut Transform, With<Plume>>) {
    let flicker = 1.0 + (time.elapsed_secs() * 40.0).sin() * 0.08;
    let power = (0.55 + controls.thrust.z.abs() * 0.8 + controls.thrust.y.abs() * 0.3) * flicker;
    for mut transform in &mut plumes {
        transform.scale = vec3(1.0, power, 1.0);
        // The cone's base stays on the nozzle, 0.9 m behind the pivot.
        transform.translation.z = 0.9 + 1.2 * power;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thrust_accelerates_and_drift_dies() {
        let tuning = GameplayTuning::default();
        let mut v = Vec3::ZERO;
        for _ in 0..120 {
            v = thrust_step(v, 0.0, 0.0, Vec3::Z, 1.0 / 60.0, &tuning, false);
        }
        assert!(v.z < -30.0 && v.x.abs() < 1e-4);
        let mut drift = vec3(30.0, 0.0, 0.0);
        for _ in 0..120 {
            drift = thrust_step(drift, 0.0, 0.0, Vec3::ZERO, 1.0 / 60.0, &tuning, false);
        }
        assert!(drift.length() < 1.0);
    }

    #[test]
    fn coupled_matches_the_original_handling() {
        let tuning = GameplayTuning::default();
        let (dt, v) = (1.0 / 60.0f32, vec3(20.0, 3.0, -40.0));
        let thrust = vec3(0.0, 0.5, 1.0);
        // The pre-flight-assist model: lateral bleed 2.2 when not strafing, then 0.95 overall.
        let heading = Quat::IDENTITY;
        let right = heading * Vec3::X;
        let accel = heading * Vec3::NEG_Z * 62.0 + Vec3::Y * 0.5 * 40.0;
        let mut expected = v + accel * dt;
        expected -= right * expected.dot(right) * (1.0 - (-2.2 * dt).exp());
        expected *= (-0.95 * dt).exp();
        let got = thrust_step(v, 0.0, 0.0, thrust, dt, &tuning, false);
        assert!(got.distance(expected) < 1e-4, "got {got} expected {expected}");
    }

    #[test]
    fn decoupled_keeps_most_of_its_drift_and_coupled_stops_it() {
        let tuning = GameplayTuning::default();
        let (dt, steps) = (1.0 / 60.0, 120);
        let mut free = vec3(30.0, 0.0, 0.0);
        let mut hovering = free;
        for _ in 0..steps {
            free = thrust_step(free, 0.0, 0.0, Vec3::ZERO, dt, &tuning, true);
            hovering = thrust_step(hovering, 0.0, 0.0, Vec3::ZERO, dt, &tuning, false);
        }
        // Two seconds at 0.15/s keeps exp(-0.3) of the momentum.
        assert!((free.x / 30.0 - (-0.3f32).exp()).abs() < 0.01, "decoupled kept {}", free.x / 30.0);
        assert!(hovering.length() < 1.0, "coupled kept {}", hovering.length());
    }

    #[test]
    fn decoupled_thrust_cannot_run_away() {
        let tuning = GameplayTuning::default();
        let mut v = Vec3::ZERO;
        for _ in 0..3000 {
            v = thrust_step(v, 0.0, 0.0, Vec3::Z, 1.0 / 60.0, &tuning, true);
        }
        assert!(v.length() <= tuning.decoupled_top_speed + 1e-3, "speed {}", v.length());
        // A faster boost is kept rather than clipped back down.
        let boosted = cap_speed(vec3(0.0, 0.0, -100.0), vec3(0.0, 0.0, -110.0), tuning.decoupled_top_speed);
        assert!((boosted.length() - 100.0).abs() < 1e-3);
    }

    #[test]
    fn punch_and_recoil_decay_and_never_add_up() {
        let mut punch = CameraPunch::default();
        punch.kick(0.4);
        punch.kick(0.3);
        assert!((punch.amount - 0.4).abs() < 1e-6, "kicks summed: {}", punch.amount);
        let mut amount = punch.amount;
        for _ in 0..30 {
            let next = decay_kick(amount, 1.0 / 60.0);
            assert!(next <= amount);
            amount = next;
        }
        assert!(amount < 0.2, "still {amount} after half a second");
        for _ in 0..120 {
            amount = decay_kick(amount, 1.0 / 60.0);
        }
        assert_eq!(amount, 0.0);
        assert!(punch_offset(0.0, 1.0).angle_between(Quat::IDENTITY) < 1e-6);
    }

    #[test]
    fn nozzles_point_down_at_rest_aft_when_driving_and_forward_when_braking() {
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!((nozzle_angle(1.0, Vec3::ZERO, 0.0, 0.0) - quarter).abs() < 1e-4);
        assert!(nozzle_angle(1.0, Vec3::Z, 40.0, 0.0) < 0.6);
        assert!(nozzle_angle(1.0, Vec3::NEG_Z, 20.0, 0.0) > quarter + 0.3);
        // Turning right: the left nacelle drives harder than the right.
        assert!(nozzle_angle(-1.0, Vec3::ZERO, 0.0, 1.0) < nozzle_angle(1.0, Vec3::ZERO, 0.0, 1.0));
    }

    #[test]
    fn shield_absorbs_before_hull() {
        let mut p = Player::default();
        p.damage(130.0);
        assert_eq!((p.shield, p.hull), (0.0, 70.0));
    }
}

#[cfg(test)]
mod wreck_tests {
    use super::*;
    use bevy::state::app::StatesPlugin;
    use std::time::Duration;

    #[test]
    fn a_shot_down_ship_falls_and_blows_up_once() {
        let mut app = App::new();
        app.add_plugins(StatesPlugin)
            .init_state::<GameState>()
            .init_resource::<Time>()
            .init_resource::<Colliders>()
            .add_message::<Boom>()
            .add_message::<Sfx>()
            .add_systems(Update, wreck);
        let ship = app.world_mut().spawn((Player::default(), Transform::from_xyz(0.0, 60.0, 0.0))).id();
        app.update();
        app.world_mut().get_mut::<Player>(ship).unwrap().hull = 0.0;
        app.world_mut().resource_mut::<NextState<GameState>>().set(GameState::GameOver);
        let mut blasts = 0;
        for _ in 0..80 {
            app.world_mut().resource_mut::<Time>().advance_by(Duration::from_millis(50));
            app.update();
            let mut booms = app.world_mut().resource_mut::<Messages<Boom>>();
            blasts += booms.drain().filter(|b| matches!(b, Boom::Blast { .. })).count();
        }
        assert_eq!(blasts, 2, "one on the killing hit, one when the wreck goes");
        assert!(app.world().get::<Transform>(ship).unwrap().translation.y < 45.0);
    }
}
