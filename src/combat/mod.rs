//! Weapons, target lock, scanner, projectiles and damage.

pub mod countermeasures;
pub mod fx;
pub mod volatile;

use bevy::{light::NotShadowCaster, prelude::*};

use crate::{
    Flight, GameState, MissionEntity,
    audio::Sfx,
    mission::Radio,
    player::{self, Controls, Player, SHIP_RADIUS},
    world::collision::Colliders,
};
use fx::{Boom, FxAssets};

pub const BOLT_SPEED: f32 = 320.0;
pub const LOCK_TIME: f32 = 1.1;
pub const SCAN_TIME: f32 = 1.2;
pub const EMP_RADIUS: f32 = 75.0;
/// Reticle range when no focused contact gives a lead solution.
pub const LEAD_RANGE: f32 = 150.0;

/// Time for a bolt of `speed` to meet a target at offset `d` moving at `v` (both relative to
/// the shooter): the smallest positive root of |d + v t| = speed t. `None` if it cannot connect.
pub fn intercept(d: Vec3, v: Vec3, speed: f32) -> Option<f32> {
    let a = v.length_squared() - speed * speed;
    let b = 2.0 * d.dot(v);
    let c = d.length_squared();
    let roots = if a.abs() < 1e-4 {
        if b.abs() < 1e-6 {
            return None;
        }
        [-c / b, f32::NAN]
    } else {
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let root = disc.sqrt();
        [(-b - root) / (2.0 * a), (-b + root) / (2.0 * a)]
    };
    roots.into_iter().filter(|t| *t > 0.0).min_by(f32::total_cmp)
}

/// Centre gun muzzle; the lead solution is worked from here.
pub fn muzzle_centre(ship: &Transform) -> Vec3 {
    ship.translation + ship.rotation * vec3(0.0, -0.7, -4.6)
}

/// Where a bolt from `muzzle` must be aimed to hit a target. Bolts fly at `BOLT_SPEED` plus
/// half the player's velocity, so that drift is taken off the target's velocity. The point
/// returned is `target + v t`, which lies on the bolt's line from the muzzle.
pub fn lead_point(muzzle: Vec3, player_velocity: Vec3, target: Vec3, target_velocity: Vec3) -> Option<Vec3> {
    let v = target_velocity - 0.5 * player_velocity;
    let t = intercept(target - muzzle, v, BOLT_SPEED)?;
    Some(target + v * t)
}

/// The reticle: on the nose, at the lead point's range for the focused contact, else `LEAD_RANGE`.
/// Guns fire along the nose toward it, so a lead marker under the reticle is a hit.
pub fn aim_point(ship: &Transform, player_velocity: Vec3, focus: Option<(Vec3, Vec3)>) -> Vec3 {
    // Measured from the muzzle the bolts leave, so the aim line is exactly the bolt line.
    let muzzle = muzzle_centre(ship);
    let range = focus
        .and_then(|(at, v)| lead_point(muzzle, player_velocity, at, v))
        .map_or(LEAD_RANGE, |p| p.distance(muzzle).clamp(10.0, 400.0));
    muzzle + *ship.forward() * range
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Civilian,
    Police,
    Truck,
    Raider,
    Carrier,
    Prop,
}

#[derive(Component, Clone, Debug)]
#[require(crate::ai::Inertia)]
pub struct Target {
    pub kind: Kind,
    pub hp: f32,
    pub shield: f32,
    pub max: f32,
    pub radius: f32,
    pub illegal: bool,
    pub scanned: bool,
    /// Seconds left stalled by the EMP.
    pub disabled: f32,
    pub emp_hits: u8,
    pub velocity: Vec3,
}

impl Target {
    pub fn new(kind: Kind, hp: f32, shield: f32, radius: f32) -> Self {
        Self {
            kind,
            hp,
            shield,
            max: hp + shield,
            radius,
            illegal: false,
            scanned: false,
            disabled: 0.0,
            emp_hits: 0,
            velocity: Vec3::ZERO,
        }
    }

    /// Returns true when this hit destroys the target.
    pub fn damage(&mut self, amount: f32) -> bool {
        let absorbed = amount.min(self.shield);
        self.shield -= absorbed;
        let was_alive = self.hp > 0.0;
        self.hp -= amount - absorbed;
        was_alive && self.hp <= 0.0
    }

    pub fn status(&self) -> &'static str {
        match self.kind {
            Kind::Raider => "HOSTILE",
            Kind::Police => "LEGAL",
            _ if !self.scanned => "UNSCANNED",
            _ if self.illegal => "ILLEGAL",
            _ => "LEGAL",
        }
    }

    pub fn hostile(&self) -> bool {
        matches!(self.kind, Kind::Raider | Kind::Carrier)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Weapon {
    #[default]
    Plasma,
    Rockets,
    Missiles,
    Emp,
}

impl Weapon {
    pub const ALL: [Weapon; 4] = [Weapon::Plasma, Weapon::Rockets, Weapon::Missiles, Weapon::Emp];
    pub fn label(self) -> &'static str {
        match self {
            Weapon::Plasma => "PLASMA",
            Weapon::Rockets => "ROCKETS",
            Weapon::Missiles => "MIS-IR",
            Weapon::Emp => "EMP",
        }
    }
}

#[derive(Resource)]
pub struct Arsenal {
    pub selected: Weapon,
    pub heat: f32,
    pub overheated: bool,
    pub rockets: u32,
    pub missiles: u32,
    pub emp: f32,
    cooldown: f32,
    /// Missile lock: target and seconds held.
    pub lock: Option<(Entity, f32)>,
    /// Target under the reticle.
    pub focus: Option<Entity>,
    pub scan: f32,
    pub scanning: Option<Entity>,
    muzzle: f32,
}

impl Default for Arsenal {
    fn default() -> Self {
        Self {
            selected: Weapon::Plasma,
            heat: 0.0,
            overheated: false,
            rockets: 48,
            missiles: 12,
            emp: 1.0,
            cooldown: 0.0,
            lock: None,
            focus: None,
            scan: 0.0,
            scanning: None,
            muzzle: 1.0,
        }
    }
}

impl Arsenal {
    pub fn charge(&self, weapon: Weapon) -> f32 {
        match weapon {
            Weapon::Plasma => 1.0 - self.heat.min(1.0),
            Weapon::Rockets => self.rockets as f32 / 48.0,
            Weapon::Missiles => self.missiles as f32 / 12.0,
            Weapon::Emp => self.emp,
        }
    }
}

#[derive(Component)]
pub struct Projectile {
    pub velocity: Vec3,
    pub ttl: f32,
    pub damage: f32,
    pub splash: f32,
    pub hostile: bool,
    pub homing: Option<Entity>,
    pub trail: bool,
    /// A missile: a hostile one is steered by `countermeasures::Seeker`.
    pub missile: bool,
    /// Friendly shots that only hit hostiles (escalation allies).
    pub only_hostile: bool,
    smoke: f32,
}

impl Projectile {
    pub fn new(velocity: Vec3, damage: f32, hostile: bool) -> Self {
        Self {
            velocity,
            ttl: 2.5,
            damage,
            splash: 0.0,
            hostile,
            homing: None,
            trail: false,
            missile: false,
            only_hostile: false,
            smoke: 0.0,
        }
    }
}

#[derive(Message)]
pub struct Destroyed {
    pub kind: Kind,
    pub scanned: bool,
}

pub struct CombatPlugin;

impl Plugin for CombatPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((fx::FxPlugin, countermeasures::CountermeasurePlugin, volatile::VolatilePlugin))
            .init_resource::<Arsenal>()
            .add_message::<Destroyed>()
            .add_systems(OnEnter(GameState::Briefing), |mut a: ResMut<Arsenal>| *a = Arsenal::default())
            .add_systems(Update, (select_weapon, sensors, fire).chain().in_set(Flight::Simulate).after(player::fly))
            .add_systems(Update, (projectiles, deaths).chain().in_set(Flight::Camera));
    }
}

fn select_weapon(controls: Res<Controls>, mut arsenal: ResMut<Arsenal>, mut sfx: MessageWriter<Sfx>) {
    let Some(slot) = controls.select else { return };
    let current = Weapon::ALL.iter().position(|w| *w == arsenal.selected).unwrap_or(0);
    arsenal.selected = Weapon::ALL[if slot == usize::MAX { (current + 1) % 4 } else { slot.min(3) }];
    arsenal.lock = None;
    sfx.write(Sfx::Select);
}

/// True when no building stands between the two points.
pub(crate) fn line_of_sight(colliders: &Colliders, from: Vec3, to: Vec3) -> bool {
    let steps = (from.distance(to) / 4.0).ceil().max(1.0) as u32;
    (1..steps).all(|i| !colliders.blocked(from.lerp(to, i as f32 / steps as f32)))
}

/// Reticle focus, scanner and missile lock.
#[allow(clippy::too_many_arguments)]
fn sensors(
    time: Res<Time>,
    controls: Res<Controls>,
    colliders: Res<Colliders>,
    ship: Single<&Transform, With<Player>>,
    mut targets: Query<(Entity, &Transform, &mut Target), Without<Player>>,
    mut arsenal: ResMut<Arsenal>,
    mut sfx: MessageWriter<Sfx>,
    mut radio: MessageWriter<Radio>,
    volatile: Query<(), With<volatile::Volatile>>,
) {
    let dt = time.delta_secs();
    let forward = *ship.forward();
    // How far off the nose a contact is, if it is in range, in the cone and in view.
    let sighted = |transform: &Transform, target: &Target| {
        let to = transform.translation - ship.translation;
        let distance = to.length();
        let off = forward.angle_between(to);
        let size = (target.radius / distance.max(1.0)).atan();
        (distance < 260.0 && off < 0.09 + size && line_of_sight(&colliders, ship.translation, transform.translation))
            // Traffic and crates never steal the reticle from a marked contact.
            .then_some(match target.kind {
                Kind::Civilian | Kind::Prop => off + 1.0,
                Kind::Police => off + 0.5,
                // Unscanned marked trucks outrank everything else in the cone.
                Kind::Truck if !target.scanned => off - 1.0,
                _ => off,
            })
    };
    let focus = targets
        .iter()
        .filter_map(|(entity, transform, target)| sighted(transform, target).map(|off| (entity, off)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(e, _)| e);
    arsenal.focus = focus;

    // A scan stays on its contact for as long as that contact stays sighted.
    let held = arsenal.scanning.filter(|e| {
        targets.get(*e).is_ok_and(|(_, transform, target)| !target.scanned && sighted(transform, target).is_some())
    });
    // A marked truck in the cone takes the scan from a civilian or police contact.
    let truck = focus.filter(|e| targets.get(*e).is_ok_and(|(_, _, t)| t.kind == Kind::Truck && !t.scanned));
    // Fuel tanks and hazard cars are never the scan objective.
    let scan = truck.or(held).or(focus).filter(|e| !volatile.contains(*e));
    if controls.scan && let Some(entity) = scan {
        if arsenal.scanning != Some(entity) {
            arsenal.scanning = Some(entity);
            arsenal.scan = 0.0;
            sfx.write(Sfx::Scan);
        }
        if let Ok((_, _, mut target)) = targets.get_mut(entity) {
            arsenal.scan = (arsenal.scan + dt / SCAN_TIME).min(1.0);
            if arsenal.scan >= 1.0 && !target.scanned {
                target.scanned = true;
                sfx.write(Sfx::Locked);
                radio.write(Radio(format!("SCAN COMPLETE: {:?} is {}", target.kind, target.status())));
            }
        }
    } else {
        arsenal.scanning = None;
        arsenal.scan = 0.0;
    }

    // Missile lock sweeps in while fire is held, and survives a brief look away.
    if arsenal.selected == Weapon::Missiles && controls.fire {
        let held = arsenal.lock.filter(|(e, _)| targets.contains(*e));
        arsenal.lock = match (held, focus) {
            (Some((e, t)), f) if f == Some(e) || f.is_none() => {
                let next = t + dt;
                if t < LOCK_TIME && next >= LOCK_TIME {
                    sfx.write(Sfx::Locked);
                }
                Some((e, next))
            }
            (_, Some(e)) => Some((e, 0.0)),
            (held, None) => held,
        };
    } else if !controls.fire_released {
        arsenal.lock = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn fire(
    mut commands: Commands,
    time: Res<Time>,
    controls: Res<Controls>,
    assets: Res<FxAssets>,
    ship: Single<(&Transform, &Player)>,
    mut arsenal: ResMut<Arsenal>,
    mut targets: Query<(&Transform, &mut Target), Without<Player>>,
    mut sfx: MessageWriter<Sfx>,
    mut booms: MessageWriter<Boom>,
    mut radio: MessageWriter<Radio>,
) {
    let dt = time.delta_secs();
    let (ship, player) = ship.into_inner();
    arsenal.cooldown -= dt;
    arsenal.heat = (arsenal.heat - dt * 0.35).max(0.0);
    arsenal.emp = (arsenal.emp + dt / 9.0).min(1.0);
    if arsenal.overheated && arsenal.heat < 0.35 {
        arsenal.overheated = false;
    }
    let forward = *ship.forward();
    // Guns converge on the point the reticle marks.
    let focus = arsenal.focus.and_then(|e| targets.get(e).ok()).map(|(t, target)| (t.translation, target.velocity));
    let aim = aim_point(ship, player.velocity, focus);
    let muzzle = |side: f32| ship.translation + ship.rotation * vec3(side, -0.7, -4.6);
    let shell = |at: Vec3, direction: Vec3| Transform::from_translation(at).looking_to(direction, Vec3::Y);

    // Missiles launch on release, once the lock has completed.
    if arsenal.selected == Weapon::Missiles {
        if controls.fire_released
            && let Some((target, held)) = arsenal.lock.take()
            && held >= LOCK_TIME
            && arsenal.missiles > 0
        {
            arsenal.missiles -= 1;
            arsenal.muzzle = -arsenal.muzzle;
            let mut missile = Projectile::new((forward + Vec3::Y * 0.15) * 90.0, 95.0, false);
            (missile.homing, missile.trail, missile.splash, missile.ttl) = (Some(target), true, 7.0, 6.0);
            commands.spawn((missile, assets.missile(), shell(muzzle(arsenal.muzzle * 1.6), forward), MissionEntity, NotShadowCaster));
            sfx.write(Sfx::Missile);
        }
        return;
    }
    if !controls.fire || arsenal.cooldown > 0.0 {
        return;
    }
    match arsenal.selected {
        Weapon::Plasma if !arsenal.overheated => {
            arsenal.cooldown = 0.09;
            arsenal.heat += 0.045;
            arsenal.overheated = arsenal.heat >= 1.0;
            arsenal.muzzle = -arsenal.muzzle;
            let at = muzzle(arsenal.muzzle * 0.5);
            let direction = (aim - at).normalize();
            let bolt = Projectile::new(direction * BOLT_SPEED + player.velocity * 0.5, 9.0, false);
            commands.spawn((bolt, assets.bolt(), shell(at, direction), MissionEntity, NotShadowCaster));
            sfx.write(Sfx::Cannon);
        }
        Weapon::Rockets if arsenal.rockets > 0 => {
            arsenal.cooldown = 0.55;
            for (k, side) in [-1.8, 1.8, -1.0, 1.0].into_iter().enumerate().take(arsenal.rockets.min(4) as usize) {
                arsenal.rockets -= 1;
                let at = muzzle(side);
                let spread = ship.rotation * vec3(side * 0.012, (k as f32 - 1.5) * 0.008, 0.0);
                let direction = ((aim - at).normalize() + spread).normalize();
                let mut rocket = Projectile::new(direction * 130.0, 34.0, false);
                (rocket.splash, rocket.trail, rocket.ttl) = (13.0, true, 3.0);
                commands.spawn((rocket, assets.missile(), shell(at, direction), MissionEntity, NotShadowCaster));
            }
            sfx.write(Sfx::Rocket);
        }
        Weapon::Emp if arsenal.emp >= 1.0 => {
            arsenal.emp = 0.0;
            sfx.write(Sfx::Emp);
            booms.write(Boom::emp(ship.translation));
            let mut stalled = 0;
            for (transform, mut target) in &mut targets {
                if transform.translation.distance(ship.translation) < EMP_RADIUS + target.radius
                    && !matches!(target.kind, Kind::Police | Kind::Prop)
                {
                    target.shield = 0.0;
                    target.disabled = 8.0;
                    target.emp_hits = target.emp_hits.saturating_add(1);
                    stalled += 1;
                }
            }
            radio.write(Radio(format!("EMP DISCHARGE: {stalled} contacts stalled")));
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn projectiles(
    mut commands: Commands,
    time: Res<Time>,
    colliders: Res<Colliders>,
    mut shots: Query<(Entity, &mut Transform, &mut Projectile)>,
    mut targets: Query<(Entity, &Transform, &mut Target), (Without<Projectile>, Without<Player>)>,
    ship: Single<(&Transform, &mut Player), Without<Projectile>>,
    mut booms: MessageWriter<Boom>,
    mut destroyed: MessageWriter<Destroyed>,
    mut sfx: MessageWriter<Sfx>,
    mut hits: MessageWriter<crate::tuning::PlayerHit>,
) {
    let dt = time.delta_secs();
    let (ship, mut player) = ship.into_inner();
    for (entity, mut transform, mut shot) in &mut shots {
        shot.ttl -= dt;
        if let Some(target) = shot.homing {
            if let Ok((_, at, _)) = targets.get(target) {
                let want = (at.translation - transform.translation).normalize_or_zero();
                let speed = (shot.velocity.length() + 90.0 * dt).min(170.0);
                let current = shot.velocity.normalize_or_zero();
                shot.velocity = current.lerp(want, 1.0 - (-4.5 * dt).exp()).normalize_or_zero() * speed;
            } else {
                shot.homing = None;
            }
        }
        if shot.trail {
            shot.smoke -= dt;
            if shot.smoke <= 0.0 {
                shot.smoke = 0.06;
                booms.write(Boom::smoke(transform.translation));
            }
        }

        // Sweep the step in small pieces so fast bolts cannot tunnel through things.
        // `Some(None)` is the player, `None` is scenery.
        let step = shot.velocity * dt;
        let pieces = (step.length() / 1.5).ceil().max(1.0) as u32;
        let mut hit = None;
        for i in 1..=pieces {
            let at = transform.translation + step * (i as f32 / pieces as f32);
            let near = |t: &Transform, target: &Target| at.distance(t.translation) < target.radius;
            let victim = if shot.hostile {
                if at.distance(ship.translation) < SHIP_RADIUS {
                    Some(None)
                } else {
                    targets
                        .iter()
                        .find(|(_, t, target)| target.kind == Kind::Police && near(t, target))
                        .map(|(e, _, _)| Some(e))
                }
            } else {
                targets.iter().find(|(_, t, target)| near(t, target) && (!shot.only_hostile || target.hostile())).map(|(e, _, _)| Some(e))
            };
            if let Some(victim) = victim {
                hit = Some((at, Some(victim)));
                break;
            }
            if colliders.blocked(at) {
                hit = Some((at, None));
                break;
            }
        }
        let Some((at, victim)) = hit else {
            transform.translation += step;
            transform.look_to(shot.velocity, Vec3::Y);
            if shot.ttl <= 0.0 {
                commands.entity(entity).try_despawn();
            }
            continue;
        };
        commands.entity(entity).try_despawn();

        let mut hurt = |victim: Entity, amount: f32, target: &mut Target| {
            if target.damage(amount) {
                destroyed.write(Destroyed { kind: target.kind, scanned: target.scanned });
                commands.entity(victim).insert(fx::Dying);
            }
        };
        let direct = victim.flatten();
        if victim == Some(None) {
            player.damage(shot.damage);
            hits.write(crate::tuning::PlayerHit { from: at - shot.velocity });
            sfx.write(Sfx::Hit);
        }
        if let Some(Ok((e, _, mut target))) = direct.map(|v| targets.get_mut(v)) {
            hurt(e, shot.damage, &mut target);
        }
        if shot.splash > 0.0 {
            for (e, t, mut target) in &mut targets {
                let distance = (t.translation.distance(at) - target.radius).max(0.0);
                if distance < shot.splash && direct != Some(e) {
                    hurt(e, shot.damage * (1.0 - distance / shot.splash), &mut target);
                }
            }
            booms.write(Boom::blast(at, shot.splash * 0.55));
            sfx.write(Sfx::Explosion);
        } else {
            if shot.missile {
                booms.write(Boom::blast(at, 4.0));
                sfx.write(Sfx::Explosion);
            } else {
                booms.write(Boom::spark(at, shot.hostile));
            }
        }
    }
}

fn deaths(
    mut commands: Commands,
    time: Res<Time>,
    dying: Query<(Entity, &Transform, &Target), With<fx::Dying>>,
    mut stalled: Query<&mut Target, Without<fx::Dying>>,
    mut booms: MessageWriter<Boom>,
    mut sfx: MessageWriter<Sfx>,
) {
    for mut target in &mut stalled {
        if target.disabled > 0.0 {
            target.disabled = (target.disabled - time.delta_secs()).max(0.0);
        }
    }
    for (entity, transform, target) in &dying {
        booms.write(Boom::blast(transform.translation, target.radius * 1.6));
        sfx.write(Sfx::Explosion);
        commands.entity(entity).try_despawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shield_then_hull_and_dies_once() {
        let mut target = Target::new(Kind::Raider, 30.0, 20.0, 3.0);
        assert!(!target.damage(25.0));
        assert_eq!((target.shield, target.hp), (0.0, 25.0));
        assert!(target.damage(25.0));
        assert!(!target.damage(25.0));
    }
}

#[cfg(test)]
mod lead_tests {
    use super::*;

    /// Closest approach of a bolt fired along `aim` from `muzzle` against a target moving on a line.
    fn closest(muzzle: Vec3, aim: Vec3, player_velocity: Vec3, target: Vec3, target_velocity: Vec3) -> f32 {
        let dir = (aim - muzzle).normalize();
        (1..2000)
            .map(|i| i as f32 * 0.001)
            .map(|t| {
                let bolt = muzzle + (dir * BOLT_SPEED + 0.5 * player_velocity) * t;
                bolt.distance(target + target_velocity * t)
            })
            .fold(f32::MAX, f32::min)
    }

    #[test]
    fn stationary_target_straight_ahead_takes_range_over_speed() {
        let t = intercept(vec3(0.0, 0.0, -100.0), Vec3::ZERO, BOLT_SPEED).unwrap();
        assert!((t - 100.0 / BOLT_SPEED).abs() < 1e-4);
    }

    #[test]
    fn receding_and_closing_targets_solve_both_ways() {
        let receding = intercept(vec3(0.0, 0.0, -100.0), vec3(0.0, 0.0, -100.0), BOLT_SPEED).unwrap();
        assert!((receding - 100.0 / 220.0).abs() < 1e-3, "receding {receding}");
        let closing = intercept(vec3(0.0, 0.0, -100.0), vec3(0.0, 0.0, 100.0), BOLT_SPEED).unwrap();
        assert!((closing - 100.0 / 420.0).abs() < 1e-3, "closing {closing}");
    }

    #[test]
    fn a_target_faster_than_the_bolt_across_the_line_has_no_solution() {
        assert!(intercept(vec3(0.0, 0.0, -100.0), vec3(500.0, 0.0, 0.0), BOLT_SPEED).is_none());
    }

    /// Points the nose at the lead point (a fixed point: the muzzle moves with the nose) and
    /// checks that a bolt along the reticle passes through the target.
    fn aligned_hit(player_velocity: Vec3, target: Vec3, target_velocity: Vec3) -> (f32, f32) {
        let focus = Some((target, target_velocity));
        let mut ship = Transform::IDENTITY;
        for _ in 0..6 {
            let lead = lead_point(muzzle_centre(&ship), player_velocity, target, target_velocity).unwrap();
            let nose = (lead - muzzle_centre(&ship)).normalize();
            ship = Transform::from_translation(Vec3::ZERO).looking_to(nose, Vec3::Y);
        }
        let aim = aim_point(&ship, player_velocity, focus);
        let aligned = closest(muzzle_centre(&ship), aim, player_velocity, target, target_velocity);
        // The same ship facing a little off the lead point: the bolt must miss.
        let off = Transform::from_translation(Vec3::ZERO).looking_to(ship.forward().as_vec3().lerp(Vec3::X, 0.05), Vec3::Y);
        let missed = closest(muzzle_centre(&off), aim_point(&off, player_velocity, focus), player_velocity, target, target_velocity);
        (aligned, missed)
    }

    #[test]
    fn nose_on_the_lead_point_hits_a_drifting_target_from_a_still_ship() {
        let (aligned, _) = aligned_hit(Vec3::ZERO, vec3(40.0, 0.0, -200.0), vec3(0.0, 0.0, -15.0));
        assert!(aligned < 1.0, "aligned bolt passed {aligned} m off");
    }

    #[test]
    fn nose_on_the_lead_point_hits_when_the_ship_is_moving() {
        let (aligned, missed) = aligned_hit(vec3(30.0, 0.0, -20.0), vec3(-60.0, 5.0, -180.0), vec3(12.0, 0.0, 0.0));
        assert!(aligned < 1.0, "aligned bolt passed {aligned} m off");
        assert!(missed > 1.0, "a bolt well off the lead should miss, got {missed} m");
    }

    #[test]
    fn a_static_target_is_hit_when_the_ship_is_still_and_moving_alike() {
        let (aligned, _) = aligned_hit(vec3(0.0, 0.0, -70.0), vec3(0.0, 0.0, -250.0), Vec3::ZERO);
        assert!(aligned < 1.0, "aligned bolt passed {aligned} m off");
    }
}
