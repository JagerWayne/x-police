//! Flares on X. A flare ejects two glowing decoys with smoke trails. Hostile missiles
//! that come within reach of one take it as their target and burn out on it; a raider
//! that is mid-lock loses the lock. `Countermeasures` is the readout the HUD shows.

use bevy::{light::NotShadowCaster, prelude::*};

use super::{Projectile, fx::Boom};
use crate::{
    Flight, GameState, MissionEntity,
    ai::Raider,
    audio::Sfx,
    player::Player,
    tuning::GameplayTuning,
    world::collision::Colliders,
};

/// How far a missile can see a flare, in metres.
const SEEK_RANGE: f32 = 160.0;
/// Turn rate of a missile in radians per second. Hard breaks can outrun it.
const TURN_RATE: f32 = 2.4;
const MISSILE_TOP_SPEED: f32 = 170.0;
/// Seconds between repeats of the lock alarm while a lock or inbound missile is live.
const WARNING_EVERY: f32 = 0.45;
const FLARE_LIFE: f32 = 5.0;
/// How much farther than the ship a flare can be and still decoy a missile. Flares drop a few
/// metres off the hull, so a missile from above or below is otherwise never decoyed.
const DECOY_MARGIN: f32 = 8.0;

/// A decoy ejected by a flare. Falls and drifts, then burns out or hits the ground.
#[derive(Component)]
pub struct Flare {
    velocity: Vec3,
    ttl: f32,
    smoke: f32,
}

/// Steers a hostile missile. Once it has taken a flare it never goes back to the ship.
#[derive(Component, Default)]
pub struct Seeker {
    pub decoy: Option<Entity>,
}

/// Countermeasures state and missile warning, read by the HUD.
#[derive(Resource, Default)]
pub struct Countermeasures {
    /// Seconds until the next flare can launch. Zero when ready.
    pub flare_cooldown: f32,
    /// A raider is locking on the ship.
    pub locking: bool,
    /// A missile is flying at the ship and has not taken a flare.
    pub inbound: bool,
    warn: f32,
}

#[derive(Resource)]
struct FlareAssets {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
}

pub struct CountermeasurePlugin;

impl Plugin for CountermeasurePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Countermeasures>()
            .add_systems(Startup, setup)
            .add_systems(OnEnter(GameState::Briefing), |mut c: ResMut<Countermeasures>| *c = Countermeasures::default())
            .add_systems(
                Update,
                (launch_flares, seekers, flares, threat)
                    .chain()
                    .in_set(Flight::Simulate)
                    .after(super::fire),
            );
    }
}

fn setup(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let material = materials.add(StandardMaterial {
        base_color: Color::BLACK,
        emissive: LinearRgba::rgb(1.0, 0.7, 0.3) * 4000.0,
        emissive_exposure_weight: 1.0,
        ..default()
    });
    commands.insert_resource(FlareAssets { mesh: meshes.add(Sphere::new(0.35).mesh().uv(10, 6)), material });
}

/// Where flares drop from: a pair fore and a pair aft, one each side, so a missile coming from
/// any direction has a decoy nearer to it than the ship. Forward is -Z.
pub fn flare_points(ship: &Transform) -> [Vec3; 4] {
    let r = ship.rotation;
    [(-6.0, -1.0), (-6.0, 1.0), (6.0, -1.0), (6.0, 1.0)]
        .map(|(fore, side)| ship.translation + r * Vec3::Z * fore + r * Vec3::X * side * 2.5 - r * Vec3::Y * 0.8)
}

/// The nearest flare within reach of `missile`, if any. A flare counts when it is nearer the
/// missile than the ship is, or at most `DECOY_MARGIN` farther, since the flare pack sits
/// a few metres off the hull. The nearest flare wins, so a head-on missile takes a fore flare.
pub fn choose_decoy(missile: Vec3, ship: Vec3, flares: impl IntoIterator<Item = (Entity, Vec3)>) -> Option<Entity> {
    let ship_range = ship.distance(missile);
    flares
        .into_iter()
        .filter(|(_, at)| {
            let range = at.distance(missile);
            range < SEEK_RANGE && range < ship_range + DECOY_MARGIN
        })
        .min_by(|a, b| a.1.distance(missile).total_cmp(&b.1.distance(missile)))
        .map(|(entity, _)| entity)
}

fn launch_flares(
    mut commands: Commands,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    tuning: Res<GameplayTuning>,
    assets: Res<FlareAssets>,
    ship: Single<(&Transform, &Player)>,
    mut counter: ResMut<Countermeasures>,
    mut raiders: Query<&mut Raider>,
    mut sfx: MessageWriter<Sfx>,
) {
    counter.flare_cooldown = (counter.flare_cooldown - time.delta_secs()).max(0.0);
    if !keys.just_pressed(KeyCode::KeyX) || counter.flare_cooldown > 0.0 {
        return;
    }
    counter.flare_cooldown = tuning.flare_cooldown;
    let (ship, player) = ship.into_inner();
    let (right, up) = (ship.rotation * Vec3::X, ship.rotation * Vec3::Y);
    for (side, at) in [-1.0, 1.0, -1.0, 1.0].into_iter().zip(flare_points(ship)) {
        commands.spawn((
            // Flares keep the ship's full velocity so a fast ship cannot overrun its own fore flares.
            Flare { velocity: player.velocity + right * side * 9.0 - up * 4.0, ttl: FLARE_LIFE, smoke: 0.0 },
            Mesh3d(assets.mesh.clone()),
            MeshMaterial3d(assets.material.clone()),
            Transform::from_translation(at),
            MissionEntity,
            NotShadowCaster,
        ));
    }
    // Any raider mid-lock has lost the lock.
    for mut raider in &mut raiders {
        raider.break_lock();
    }
    sfx.write(Sfx::Flare);
}

fn seekers(
    mut commands: Commands,
    time: Res<Time>,
    ship: Single<&Transform, (With<Player>, Without<Projectile>)>,
    flares: Query<(Entity, &Transform), (With<Flare>, Without<Projectile>)>,
    mut missiles: Query<(Entity, &Transform, &mut Projectile, &mut Seeker), (Without<Flare>, Without<Player>)>,
    mut booms: MessageWriter<Boom>,
    mut sfx: MessageWriter<Sfx>,
) {
    let dt = time.delta_secs();
    for (entity, transform, mut shot, mut seeker) in &mut missiles {
        if !shot.hostile || !shot.missile {
            continue;
        }
        let goal = match seeker.decoy {
            Some(flare) => match flares.get(flare) {
                Ok((_, at)) => at.translation,
                // The decoy is gone: the missile has nothing left to chase and bursts.
                Err(_) => {
                    booms.write(Boom::spark(transform.translation, true));
                    commands.entity(entity).try_despawn();
                    continue;
                }
            },
            None => {
                let decoy = choose_decoy(transform.translation, ship.translation, flares.iter().map(|(e, t)| (e, t.translation)));
                match decoy {
                    Some(flare) => {
                        seeker.decoy = Some(flare);
                        flares.get(flare).map_or(ship.translation, |(_, t)| t.translation)
                    }
                    None => ship.translation,
                }
            }
        };
        if let Some(flare) = seeker.decoy
            && transform.translation.distance(goal) < 3.0
        {
            // Reached the decoy: both go off, and the ship is never hit.
            commands.entity(flare).try_despawn();
            commands.entity(entity).try_despawn();
            booms.write(Boom::blast(transform.translation, 4.0));
            sfx.write(Sfx::Explosion);
            continue;
        }

        let to_goal = (goal - transform.translation).normalize_or_zero();
        if to_goal == Vec3::ZERO {
            continue;
        }
        let current = shot.velocity.normalize_or(to_goal);
        let angle = current.angle_between(to_goal);
        let axis = current.cross(to_goal).normalize_or_zero();
        let turn = (TURN_RATE * dt).min(angle);
        let steered = if axis == Vec3::ZERO { current } else { Quat::from_axis_angle(axis, turn) * current };
        let speed = (shot.velocity.length() + 60.0 * dt).min(MISSILE_TOP_SPEED);
        shot.velocity = steered * speed;
    }
}

fn flares(
    mut commands: Commands,
    time: Res<Time>,
    colliders: Res<Colliders>,
    mut flares: Query<(Entity, &mut Transform, &mut Flare)>,
    mut booms: MessageWriter<Boom>,
) {
    let dt = time.delta_secs();
    for (entity, mut transform, mut flare) in &mut flares {
        flare.ttl -= dt;
        flare.velocity *= (-1.6 * dt).exp();
        flare.velocity.y -= 4.0 * dt;
        let next = transform.translation + flare.velocity * dt;
        if flare.ttl <= 0.0 || colliders.blocked(next) {
            booms.write(Boom::spark(transform.translation, false));
            commands.entity(entity).try_despawn();
            continue;
        }
        transform.translation = next;
        // Slower than the missile trail, so flares do not smother the screen.
        flare.smoke -= dt;
        if flare.smoke <= 0.0 {
            flare.smoke = 0.07;
            booms.write(Boom::smoke(transform.translation));
        }
    }
}

/// Recomputes the HUD readout from live raiders and missiles every frame, so a dead
/// raider cannot leave the alarm running. Repeats the lock alarm while it is live.
fn threat(
    time: Res<Time>,
    mut counter: ResMut<Countermeasures>,
    raiders: Query<&Raider>,
    missiles: Query<&Seeker, With<Projectile>>,
    mut sfx: MessageWriter<Sfx>,
) {
    counter.locking = raiders.iter().any(|raider| raider.lock > 0.0);
    counter.inbound = missiles.iter().any(|seeker| seeker.decoy.is_none());
    if counter.locking || counter.inbound {
        counter.warn -= time.delta_secs();
        if counter.warn <= 0.0 {
            counter.warn = WARNING_EVERY;
            sfx.write(Sfx::LockWarning);
        }
    } else {
        counter.warn = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flare_in_reach_diverts_a_missile_and_out_of_reach_does_not() {
        let mut world = World::new();
        let near = world.spawn_empty().id();
        let far = world.spawn_empty().id();
        let missile = Vec3::ZERO;
        let ship = vec3(40.0, 0.0, 0.0);
        assert_eq!(choose_decoy(missile, ship, [(far, vec3(0.0, 0.0, 400.0)), (near, vec3(20.0, 0.0, 0.0))]), Some(near));
        assert_eq!(choose_decoy(missile, ship, [(far, vec3(0.0, 0.0, 400.0))]), None);
        // A flare behind the ship, from the missile's side, is not nearer than the ship.
        assert_eq!(choose_decoy(missile, ship, [(near, vec3(60.0, 0.0, 0.0))]), None);
    }

    /// A missile from any side, with the ship parked or flying flat out, meets a flare first:
    /// it bursts on a decoy and never comes within the ship's radius on the way.
    #[test]
    fn a_missile_from_any_direction_bursts_on_a_flare_and_never_reaches_the_ship() {
        use crate::player::{Player, SHIP_RADIUS};
        use crate::world::collision::Colliders;
        use bevy::time::TimeUpdateStrategy;
        use std::time::Duration;
        let approaches = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z, vec3(1.0, 0.0, -1.0).normalize()];
        for speed in [0.0, 70.0] {
            let ship_velocity = vec3(0.0, 0.0, -speed);
            for from in approaches {
                let mut app = App::new();
                app.add_plugins(MinimalPlugins)
                    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)))
                    .insert_resource(Colliders::new(vec![], vec![]))
                    .add_message::<Boom>()
                    .add_message::<Sfx>()
                    .add_message::<crate::combat::Destroyed>()
                    .add_message::<crate::tuning::PlayerHit>()
                    .add_systems(Update, (drive, seekers, flares, super::super::projectiles).chain());
                app.world_mut().spawn((Transform::IDENTITY, Player { velocity: ship_velocity, ..default() }));
                for at in flare_points(&Transform::IDENTITY) {
                    app.world_mut().spawn((
                        Flare { velocity: ship_velocity, ttl: FLARE_LIFE, smoke: 0.0 },
                        Transform::from_translation(at),
                    ));
                }
                let mut missile = Projectile::new(-from * 70.0, 28.0, true);
                missile.missile = true;
                let shot = app.world_mut().spawn((missile, Seeker::default(), Transform::from_translation(from * 30.0))).id();
                let mut closest = f32::MAX;
                for _ in 0..90 {
                    app.update();
                    let world = app.world_mut();
                    let ship = world.query::<(&Transform, &Player)>().single(world).unwrap().0.translation;
                    if let Some(at) = world.get::<Transform>(shot) {
                        closest = closest.min(at.translation.distance(ship));
                    }
                }
                let label = format!("from {from:?} at {speed} m/s");
                assert!(app.world().get_entity(shot).is_err(), "{label}: missile should have burst on a flare");
                assert!(closest > SHIP_RADIUS, "{label}: missile came within {closest} m of the ship");
                let player = app.world_mut().query::<&Player>().single(app.world()).unwrap();
                assert_eq!(player.hull + player.shield, 200.0, "{label}: ship was hit");
            }
        }
    }

    fn drive(time: Res<Time>, mut ships: Query<(&mut Transform, &Player)>) {
        for (mut transform, player) in &mut ships {
            transform.translation += player.velocity * time.delta_secs();
        }
    }

    #[test]
    fn a_flare_breaks_a_raider_lock_and_the_raider_waits_to_relock() {
        let mut raider = Raider::new(2, false, 60.0);
        raider.lock = 1.2;
        raider.break_lock();
        assert_eq!(raider.lock, 0.0);
        assert!(raider.relock > 0.0);
    }
}
