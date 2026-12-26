//! Civilians that hear gunfire or see a blast near them brake, swerve or accelerate
//! away. `rails` does the driving; this only decides when and how to react.

use bevy::prelude::*;

use super::{Dodge, PANIC_TIME, Rail};
use crate::{
    combat::{Kind, Projectile, Target, fx::Boom},
    tuning::GameplayTuning,
};

/// Starts a panic in every civilian within `panic_radius` of a shot or blast. Each
/// panic picks one reaction; later shots only refresh its timer, so it does not flicker.
pub(super) fn startle(
    tuning: Res<GameplayTuning>,
    mut booms: MessageReader<Boom>,
    shots: Query<&Transform, Added<Projectile>>,
    mut civilians: Query<(&Transform, &Target, &mut Rail)>,
) {
    let mut events: Vec<Vec3> = shots.iter().map(|t| t.translation).collect();
    events.extend(booms.read().filter_map(|boom| match boom {
        Boom::Blast { at, .. } | Boom::Emp { at } => Some(*at),
        Boom::Spark { .. } | Boom::Smoke { .. } => None,
    }));
    if events.is_empty() {
        return;
    }
    let radius_sq = tuning.panic_radius * tuning.panic_radius;
    for (transform, target, mut rail) in &mut civilians {
        if target.kind != Kind::Civilian {
            continue;
        }
        let here = transform.translation;
        let nearest = events
            .iter()
            .copied()
            .filter(|at| at.distance_squared(here) < radius_sq)
            .min_by(|a, b| a.distance_squared(here).total_cmp(&b.distance_squared(here)));
        let Some(at) = nearest else { continue };
        if rail.panic > 0.0 {
            rail.panic = PANIC_TIME;
            continue;
        }
        rail.panic = PANIC_TIME;
        rail.dodge = match (rail.route + rail.distance.max(0.0) as usize) % 3 {
            0 => Dodge::Brake,
            1 => Dodge::Swerve,
            _ => Dodge::Flee,
        };
        let away = here - at;
        rail.away = vec3(away.x, 0.0, away.z).normalize_or_zero();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{Routes, Route, rails};
    use crate::physics::Body;
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    #[test]
    fn panicked_civilian_reacts_then_returns_to_its_lane() {
        let square = Route::new(vec![vec3(0.0, 1.0, 0.0), vec3(300.0, 1.0, 0.0), vec3(300.0, 1.0, 300.0), vec3(0.0, 1.0, 300.0)]);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)))
            .insert_resource(crate::world::collision::Colliders::new(vec![], vec![]))
            .insert_resource(GameplayTuning::default())
            .insert_resource(Routes(vec![square]))
            .add_message::<Boom>()
            .add_systems(Update, (startle, rails).chain());
        let lane = vec3(0.0, 1.0, 0.0);
        let car = app
            .world_mut()
            .spawn((
                Transform::from_translation(lane + Vec3::X * 98.0),
                Target::new(Kind::Civilian, 25.0, 0.0, 2.4),
                Body::along(4.0, 0.95, 1.0),
                Rail::new(0, 98.0, 10.0),
            ))
            .id();
        // A blast 12 m off the lane, to the car's left, while it cruises at 10 m/s.
        app.world_mut().write_message(Boom::blast(lane + vec3(100.0, 1.0, 12.0), 5.0));
        app.update();
        {
            let rail = app.world().get::<Rail>(car).unwrap();
            assert!(rail.panic > 0.0, "not panicking");
            assert_eq!(rail.dodge, Dodge::Flee, "route 0 at 98 m picks Flee");
        }

        let start = app.world().get::<Rail>(car).unwrap().distance;
        for _ in 0..60 {
            app.update();
        }
        let rail = app.world().get::<Rail>(car).unwrap();
        assert!(rail.current > 12.0, "fleeing car did not speed up: {}", rail.current);
        assert!(rail.distance - start > 10.0, "fleeing car covered {}", rail.distance - start);

        // Quiet for long enough: the panic ends and the car is back in its lane.
        for _ in 0..400 {
            app.update();
        }
        let rail = app.world().get::<Rail>(car).unwrap();
        assert_eq!(rail.panic, 0.0);
        assert!(rail.current > 9.0, "did not return to cruising speed: {}", rail.current);
        assert!(rail.push.length() < 0.05, "still shoved sideways: {}", rail.push.length());
    }
}
