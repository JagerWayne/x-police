//! Every gameplay number meant for easy tweaking.

use bevy::prelude::*;

#[derive(Resource)]
pub struct GameplayTuning {
    pub flare_cooldown: f32,
    pub wall_bounce_force: f32,
    pub panic_radius: f32,
    /// 0 is a drizzle, 1 the mission default, 2 a downpour. Scales the phase weather.
    pub weather_intensity: f32,
    /// Seconds of continuous combat before reinforcements are dispatched.
    pub escalation_time: f32,
    /// Velocity damping per second while flight assist is coupled.
    pub coupled_damping: f32,
    pub decoupled_damping: f32,
    /// Decoupled drift is capped at this speed unless it is already higher (boosts).
    pub decoupled_top_speed: f32,
    /// Seconds a heavy raider holds its lock before firing a homing missile.
    pub missile_lock: f32,
    /// Metres within which one destroyed prop sets off the next.
    pub chain_radius: f32,
    /// Damage each chain blast deals to hostiles and other props in reach.
    pub chain_damage: f32,
    /// Seconds between escalation steps once the first one is due.
    pub escalation_step: f32,
}

impl Default for GameplayTuning {
    fn default() -> Self {
        Self {
            flare_cooldown: 6.0,
            wall_bounce_force: 14.0,
            panic_radius: 55.0,
            weather_intensity: 1.0,
            escalation_time: 45.0,
            coupled_damping: 2.2,
            decoupled_damping: 0.15,
            decoupled_top_speed: 70.0,
            missile_lock: 1.6,
            chain_radius: 17.0,
            chain_damage: 90.0,
            escalation_step: 18.0,
        }
    }
}

/// Flight assist mode, toggled with V.
#[derive(Resource, Default)]
pub struct FlightMode {
    pub decoupled: bool,
}

/// The player was hurt by something at `from` (world space).
#[derive(Message)]
pub struct PlayerHit {
    pub from: Vec3,
}
