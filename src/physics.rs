//! Contacts between every solid thing. Bodies are unions of spheres: moving things
//! push each other apart with inverse-mass weighting and lose their closing speed,
//! and everything is slid out of the static world. Drivers (rails, raiders, the
//! carrier, the ship) keep their own motion and only read back what contacts did.

use bevy::prelude::*;

use crate::{
    Flight,
    ai::{self, Rail},
    combat::Target,
    player::Player,
    world::collision::Colliders,
};

/// Fraction of an overlap taken back from a pair of bodies in one pass.
const SHARE: f32 = 0.8;
const RESTITUTION: f32 = 0.2;
/// How fast free bodies (props, parked cruisers) lose their speed.
const FRICTION: f32 = 1.2;
const PASSES: usize = 3;
/// Closing speed above which the ship takes damage, as for walls.
const SAFE_IMPACT: f32 = 18.0;

pub struct PhysicsPlugin;

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            collide
                .in_set(Flight::Simulate)
                .after(crate::player::fly)
                .after(ai::raiders)
                .after(ai::flee),
        );
    }
}

/// A body is a union of spheres in its own frame; the transform places it.
#[derive(Component, Clone, Debug)]
pub struct Body {
    pub spheres: Vec<(Vec3, f32)>,
    pub mass: f32,
    /// Nothing drives it, so the solver integrates it and friction slows it.
    pub free: bool,
    /// Seconds left with contacts ignored. Set only to unstick a driver.
    pub ghost: f32,
    /// Whether the last solve touched anything.
    pub touching: bool,
}

impl Body {
    pub fn sphere(radius: f32, mass: f32) -> Self {
        Self { spheres: vec![(Vec3::ZERO, radius)], mass, free: false, ghost: 0.0, touching: false }
    }

    /// A long body along its local Z axis, covered by overlapping spheres so it
    /// has no hollow middle.
    pub fn along(length: f32, radius: f32, mass: f32) -> Self {
        let span = (length - 2.0 * radius).max(0.0);
        let n = (span / (2.0 * radius)).ceil() as usize + 1;
        let spheres = (0..n)
            .map(|i| {
                let z = if n == 1 { 0.0 } else { -span / 2.0 + span * i as f32 / (n - 1) as f32 };
                (Vec3::Z * z, radius)
            })
            .collect();
        Self { spheres, mass, free: false, ghost: 0.0, touching: false }
    }

    pub fn free(mut self) -> Self {
        self.free = true;
        self
    }
}

/// Per-body scratch for one step.
struct Node {
    pos: Vec3,
    start: Vec3,
    vel: Vec3,
    rot: Quat,
    inv_mass: f32,
    active: bool,
    impact: f32,
    /// Where the hardest contact happened, for the damage indicator.
    hit_from: Vec3,
    touch: bool,
}

#[allow(clippy::type_complexity)]
pub(crate) fn collide(
    time: Res<Time>,
    colliders: Res<Colliders>,
    mut bodies: Query<(&mut Transform, &mut Body, Option<&mut Target>, Option<&mut Player>, Option<&mut Rail>)>,
) {
    let dt = time.delta_secs().min(0.05);
    let mut items: Vec<_> = bodies.iter_mut().collect();
    let mut nodes: Vec<Node> = items
        .iter()
        .map(|(transform, body, target, player, _)| {
            let vel = match (target, player) {
                (Some(t), _) => t.velocity,
                (None, Some(p)) => p.velocity,
                _ => Vec3::ZERO,
            };
            Node {
                pos: transform.translation,
                start: transform.translation,
                vel,
                rot: transform.rotation,
                inv_mass: if body.mass > 0.0 { 1.0 / body.mass } else { 0.0 },
                active: body.ghost <= 0.0,
                impact: 0.0,
                hit_from: transform.translation,
                touch: false,
            }
        })
        .collect();
    // Shapes flattened over all bodies: (node, local centre, radius).
    let shapes: Vec<(usize, Vec3, f32)> = items
        .iter()
        .enumerate()
        .flat_map(|(i, (_, body, _, _, _))| body.spheres.iter().map(move |&(local, r)| (i, local, r)))
        .collect();
    for (node, body) in nodes.iter_mut().zip(items.iter().map(|(_, b, _, _, _)| b)) {
        if body.free && node.active {
            node.pos += node.vel * dt;
            node.vel *= (-FRICTION * dt).exp();
        }
    }

    for _ in 0..PASSES {
        let centres: Vec<Vec3> = shapes.iter().map(|&(n, local, _)| nodes[n].pos + nodes[n].rot * local).collect();
        let mut order: Vec<usize> = (0..shapes.len()).collect();
        order.sort_by(|&a, &b| (centres[a].x - shapes[a].2).total_cmp(&(centres[b].x - shapes[b].2)));

        // Body against body, sweeping along x.
        for (k, &a) in order.iter().enumerate() {
            for &b in &order[k + 1..] {
                if centres[b].x - shapes[b].2 > centres[a].x + shapes[a].2 {
                    break;
                }
                let (na, nb) = (shapes[a].0, shapes[b].0);
                if na == nb || !nodes[na].active || !nodes[nb].active {
                    continue;
                }
                let d = centres[a] - centres[b];
                let reach = shapes[a].2 + shapes[b].2;
                let dist = d.length();
                if dist >= reach {
                    continue;
                }
                let n = if dist > 1e-5 { d / dist } else { Vec3::Y };
                let pen = reach - dist;
                let (ia, ib) = (nodes[na].inv_mass, nodes[nb].inv_mass);
                let w = ia + ib;
                if w <= 0.0 {
                    continue;
                }
                nodes[na].pos += n * pen * SHARE * ia / w;
                nodes[nb].pos -= n * pen * SHARE * ib / w;
                let closing = (nodes[na].vel - nodes[nb].vel).dot(n);
                if closing < 0.0 {
                    let j = -(1.0 + RESTITUTION) * closing / w;
                    nodes[na].vel += n * j * ia;
                    nodes[nb].vel -= n * j * ib;
                    if -closing > nodes[na].impact {
                        nodes[na].impact = -closing;
                        nodes[na].hit_from = centres[b];
                    }
                    if -closing > nodes[nb].impact {
                        nodes[nb].impact = -closing;
                        nodes[nb].hit_from = centres[a];
                    }
                }
                nodes[na].touch = true;
                nodes[nb].touch = true;
            }
        }

        // Static world, one sphere at a time.
        for &(n, local, radius) in &shapes {
            if !nodes[n].active {
                continue;
            }
            let before = nodes[n].pos + nodes[n].rot * local;
            let mut at = before;
            let mut vel = nodes[n].vel;
            let impact = colliders.slide(&mut at, &mut vel, radius);
            let delta = at - before;
            nodes[n].pos += delta;
            nodes[n].vel = vel;
            if impact > nodes[n].impact {
                nodes[n].impact = impact;
                nodes[n].hit_from = before;
            }
            if delta.length_squared() > 1e-10 || impact > 0.0 {
                nodes[n].touch = true;
            }
        }
    }

    for (node, (transform, body, target, player, rail)) in nodes.iter().zip(items.iter_mut()) {
        transform.translation = node.pos;
        body.touching = node.touch;
        if let Some(rail) = rail {
            // Drivers rebuild the position from the lane each frame, so the shove stays
            // in `push` and eases back there.
            rail.push += node.pos - node.start;
        }
        if let Some(target) = target {
            target.velocity = node.vel;
        }
        if let Some(player) = player {
            player.velocity = node.vel;
            if node.impact > SAFE_IMPACT {
                player.damage((node.impact - SAFE_IMPACT) * 0.6);
                player.pending_hit = Some(node.hit_from);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(1.0 / 60.0)))
            .insert_resource(Colliders::new(vec![], vec![]))
            .add_systems(Update, collide);
        app
    }

    #[test]
    fn overlapping_bodies_separate_and_lose_closing_speed() {
        let mut app = app();
        let a = app
            .world_mut()
            .spawn((Transform::from_xyz(0.0, 5.0, 0.0), Body::sphere(1.0, 1.0), Target::new(crate::combat::Kind::Civilian, 1.0, 0.0, 1.0)))
            .id();
        let b = app
            .world_mut()
            .spawn((Transform::from_xyz(1.0, 5.0, 0.0), Body::sphere(1.0, 1.0), Target::new(crate::combat::Kind::Civilian, 1.0, 0.0, 1.0)))
            .id();
        app.world_mut().get_mut::<Target>(a).unwrap().velocity = vec3(5.0, 0.0, 0.0);
        app.world_mut().get_mut::<Target>(b).unwrap().velocity = vec3(-5.0, 0.0, 0.0);
        app.update();
        let (pa, pb) = (app.world().get::<Transform>(a).unwrap().translation, app.world().get::<Transform>(b).unwrap().translation);
        assert!(pa.distance(pb) > 1.95, "still overlapping: {}", pa.distance(pb));
        let va = app.world().get::<Target>(a).unwrap().velocity;
        assert!(va.x < 0.0, "A keeps driving into B: {va}");
    }

    #[test]
    fn heavier_body_moves_less() {
        let mut app = app();
        let light = app.world_mut().spawn((Transform::from_xyz(0.0, 5.0, 0.0), Body::sphere(1.0, 1.0))).id();
        let heavy = app.world_mut().spawn((Transform::from_xyz(1.0, 5.0, 0.0), Body::sphere(1.0, 9.0))).id();
        app.update();
        let moved_light = app.world().get::<Transform>(light).unwrap().translation.x.abs();
        let moved_heavy = (app.world().get::<Transform>(heavy).unwrap().translation.x - 1.0).abs();
        assert!(moved_light > 5.0 * moved_heavy, "light {moved_light} heavy {moved_heavy}");
    }

    #[test]
    fn a_long_body_is_covered_by_its_spheres() {
        let car = Body::along(4.0, 0.95, 1.0);
        assert_eq!(car.spheres.len(), 3);
        assert!(car.spheres.iter().all(|(c, r)| c.z.abs() <= 1.1 && *r == 0.95));
    }
}
