//! Volatile props: rooftop fuel tanks, neon billboards and parked hazard cars. Shot
//! apart, each lights a short fuse, then burns the raiders and other volatiles within
//! reach. Each link in the chain fires one fuse-delay after the last, so it reads as a
//! sequence. They are `Kind::Prop` targets: no scan objective, no radio line, and they
//! lose focus to any mission target in sight.

use bevy::{light::NotShadowCaster, prelude::*};

use super::{Destroyed, Kind, Target, fx::{Boom, Dying}};
use crate::{
    MissionEntity,
    audio::Sfx,
    physics::Body,
    player::Player,
    tuning::GameplayTuning,
    world::Rooftops,
};

/// Marks a prop that detonates when destroyed.
#[derive(Component)]
pub struct Volatile;

/// A lit fuse. Goes off when `timer` runs out, at `at`.
#[derive(Component)]
pub struct Fuse {
    at: Vec3,
    timer: f32,
}

/// Seconds between one volatile dying and the next one going off.
const FUSE_DELAY: f32 = 0.35;

pub struct VolatilePlugin;

impl Plugin for VolatilePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (ignite.after(super::projectiles).before(super::deaths), fuses.after(ignite).before(super::deaths))
                .in_set(crate::Flight::Camera),
        );
    }
}

/// Applies `amount` to a target. Returns true when this hit destroys it, and writes
/// `Destroyed` for the mission rules alongside the `Dying` marker.
pub fn wound(commands: &mut Commands, destroyed: &mut MessageWriter<Destroyed>, victim: Entity, target: &mut Target, amount: f32) -> bool {
    let dies = target.damage(amount);
    if dies {
        destroyed.write(Destroyed { kind: target.kind, scanned: target.scanned });
        commands.entity(victim).insert(Dying);
    }
    dies
}

/// A volatile destroyed by a direct or splash hit lights its fuse here, before `deaths`
/// despawns it.
fn ignite(mut commands: Commands, dying: Query<&Transform, (With<Dying>, With<Volatile>)>) {
    for transform in &dying {
        commands.spawn((Fuse { at: transform.translation, timer: FUSE_DELAY }, MissionEntity));
    }
}

fn fuses(
    mut commands: Commands,
    time: Res<Time>,
    mut fuses: Query<(Entity, &mut Fuse)>,
    mut targets: Query<(Entity, &Transform, &mut Target, Has<Volatile>), Without<Player>>,
    tuning: Res<GameplayTuning>,
    mut destroyed: MessageWriter<Destroyed>,
    mut booms: MessageWriter<Boom>,
    mut sfx: MessageWriter<Sfx>,
) {
    let dt = time.delta_secs();
    for (fuse_entity, mut fuse) in &mut fuses {
        fuse.timer -= dt;
        if fuse.timer > 0.0 {
            continue;
        }
        commands.entity(fuse_entity).try_despawn();
        booms.write(Boom::blast(fuse.at, tuning.chain_radius * 0.6));
        sfx.write(Sfx::Explosion);
        for (victim, transform, mut target, volatile) in &mut targets {
            if !(target.hostile() || volatile) || transform.translation.distance(fuse.at) >= tuning.chain_radius + target.radius {
                continue;
            }
            // A volatile that dies here lights its own fuse now, so the chain staggers.
            if wound(&mut commands, &mut destroyed, victim, &mut target, tuning.chain_damage) && volatile {
                commands.spawn((Fuse { at: transform.translation, timer: FUSE_DELAY }, MissionEntity));
            }
        }
    }
}

/// Places fuel tanks and a neon billboard on the low roofs nearest the barricade, and
/// parks hazard cars in pairs along the avenue shoulders.
pub fn spawn(commands: &mut Commands, meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, rooftops: &Rooftops) {
    let hazard = materials.add(StandardMaterial {
        base_color: Color::srgb(0.9, 0.35, 0.05),
        emissive: LinearRgba::rgb(1.0, 0.4, 0.05) * 60.0,
        emissive_exposure_weight: 1.0,
        metallic: 0.3,
        perceptual_roughness: 0.4,
        ..default()
    });
    let neon = materials.add(StandardMaterial {
        base_color: Color::BLACK,
        emissive: LinearRgba::rgb(1.0, 0.1, 0.8) * 400.0,
        emissive_exposure_weight: 1.0,
        cull_mode: None,
        double_sided: true,
        ..default()
    });
    let paint = materials.add(StandardMaterial { base_color: Color::srgb(0.45, 0.05, 0.03), metallic: 0.7, perceptual_roughness: 0.3, ..default() });
    let tank = meshes.add(Cylinder::new(0.9, 2.8));
    let pole = meshes.add(Cuboid::new(0.3, 3.0, 0.3));
    let panel = meshes.add(Rectangle::new(6.0, 3.0));
    let car = meshes.add(Cuboid::new(1.9, 0.9, 4.0));
    let stripe = meshes.add(Cuboid::new(1.95, 0.2, 4.05));

    let barricade = crate::ai::BARRICADE;
    let mut roofs: Vec<_> = rooftops.0.iter().filter(|r| r.at.distance(barricade) < 240.0).collect();
    roofs.sort_by(|a, b| a.at.distance(barricade).total_cmp(&b.at.distance(barricade)));
    for roof in roofs.into_iter().take(4) {
        // Along the roof, across the face the billboard looks out of.
        let lateral = roof.face.cross(Vec3::Y);
        for side in [-1.0, 1.0] {
            commands.spawn((
                Transform::from_translation(roof.at + lateral * side * 1.6 + Vec3::Y * 1.4),
                Visibility::default(),
                Mesh3d(tank.clone()),
                MeshMaterial3d(hazard.clone()),
                Target::new(Kind::Prop, 30.0, 0.0, 1.0),
                Body::sphere(1.0, 0.0),
                Volatile,
                MissionEntity,
                NotShadowCaster,
            ));
        }
        // Billboard on a pole, facing out over the avenue. The tanks sit inside its chain radius.
        commands
            .spawn((
                Transform::from_translation(roof.at + Vec3::Y * 4.5).looking_to(-roof.face, Vec3::Y),
                Visibility::default(),
                Target::new(Kind::Prop, 40.0, 0.0, 4.0),
                Body::sphere(3.0, 0.0),
                Volatile,
                MissionEntity,
            ))
            .with_children(|board| {
                board.spawn((Mesh3d(pole.clone()), MeshMaterial3d(hazard.clone()), Transform::from_xyz(0.0, -1.5, 0.0), NotShadowCaster));
                board.spawn((Mesh3d(panel.clone()), MeshMaterial3d(neon.clone()), Transform::from_xyz(0.0, 0.0, 0.2), NotShadowCaster));
            });
    }

    for (x, z) in [(20.0, -110.0), (20.0, -104.0), (-20.0, 92.0), (-20.0, 98.0)] {
        commands
            .spawn((
                Transform::from_xyz(x, 1.0, z),
                Visibility::default(),
                Target::new(Kind::Prop, 30.0, 0.0, 2.4),
                Body::along(4.0, 0.95, 1.0).free(),
                Volatile,
                MissionEntity,
            ))
            .with_children(|vehicle| {
                vehicle.spawn((Mesh3d(car.clone()), MeshMaterial3d(paint.clone()), Transform::default()));
                vehicle.spawn((Mesh3d(stripe.clone()), MeshMaterial3d(hazard.clone()), Transform::from_xyz(0.0, 0.5, 0.0)));
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::{Kind, deaths};
    use crate::tuning::GameplayTuning;
    use crate::world::collision::Colliders;
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    fn fuse_count(app: &mut App) -> usize {
        let world = app.world_mut();
        world.query::<&Fuse>().iter(world).count()
    }

    fn spawn_prop(app: &mut App, at: Vec3, target: Target, volatile: bool) -> Entity {
        let mut entity = app.world_mut().spawn((Transform::from_translation(at), target));
        if volatile {
            entity.insert(Volatile);
        }
        entity.id()
    }

    #[test]
    fn a_chain_staggers_hurts_hostiles_spares_trucks_and_kills_a_carrier() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)))
            .insert_resource(Colliders::new(vec![], vec![]))
            .insert_resource(GameplayTuning::default())
            .add_message::<Destroyed>()
            .add_message::<Boom>()
            .add_message::<Sfx>()
            .add_systems(Update, (ignite, fuses, deaths).chain());

        let first = spawn_prop(&mut app, vec3(0.0, 5.0, 0.0), Target::new(Kind::Prop, 30.0, 0.0, 1.8), true);
        app.world_mut().entity_mut(first).insert(Dying);
        let second = spawn_prop(&mut app, vec3(5.0, 5.0, 0.0), Target::new(Kind::Prop, 30.0, 0.0, 1.8), true);
        let raider = spawn_prop(&mut app, vec3(0.0, 5.0, 6.0), Target::new(Kind::Raider, 140.0, 60.0, 5.6), false);
        let truck = spawn_prop(&mut app, vec3(0.0, 5.0, -6.0), Target::new(Kind::Truck, 160.0, 40.0, 4.0), false);
        let carrier = spawn_prop(&mut app, vec3(0.0, 5.0, 8.0), Target::new(Kind::Carrier, 1.0, 0.0, 6.5), false);

        app.update();
        assert!(app.world().get_entity(first).is_err(), "the first volatile should be gone");
        assert_eq!(app.world().get::<Target>(second).unwrap().hp, 30.0, "second volatile hit before its fuse");

        // Past the first fuse: the raider is hurt, the truck untouched, the carrier killed.
        for _ in 0..24 {
            app.update();
        }
        let raider_now = app.world().get::<Target>(raider).unwrap();
        assert!(raider_now.shield < 60.0 || raider_now.hp < 140.0, "raider not hurt");
        assert_eq!(app.world().get::<Target>(truck).unwrap().hp, 160.0, "truck was hurt by a chain");
        assert!(app.world().get_entity(carrier).is_err(), "carrier should die in the chain");
        // The first fuse killed the second volatile, which lit its own fuse rather than exploding at once.
        assert!(app.world().get_entity(second).is_err(), "second volatile should die to the first fuse");
        assert_eq!(fuse_count(&mut app), 1, "the second volatile should have lit a fuse");
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(fuse_count(&mut app), 0, "the chain should burn out");
    }
}
