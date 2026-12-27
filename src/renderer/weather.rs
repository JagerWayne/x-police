//! Weather level, eased toward the mission phase. It scales rain density, road wetness and fog.

use bevy::{light::FogVolume, prelude::*};

use super::GraphicsSettings;
use crate::{
    mission::{Mission, Phase},
    tuning::GameplayTuning,
};

/// Haze density the cameras start from before weather scales it.
pub const HAZE_DENSITY: f32 = 0.0036;
/// Ease rate toward the target level, per second of virtual time.
const EASE_RATE: f32 = 0.5;

/// Per-phase weather scale before the tuning multiplier. Defend is the mission default.
fn phase_scale(phase: Phase) -> f32 {
    match phase {
        Phase::Scan => 0.7,
        Phase::Defend => 1.0,
        Phase::Chase => 1.3,
    }
}

/// 1.0 reproduces the tuned look. 0 is a drizzle, not dry: each mapping keeps a floor.
#[derive(Resource, Default)]
pub struct Weather {
    pub level: f32,
    primed: bool,
}

/// Share of rain columns that draw a streak. 0.45 at level 1 is the original look.
pub fn rain_keep(level: f32) -> f32 {
    (0.2 + 0.25 * level).clamp(0.0, 1.0)
}

/// Multiplier on the user's fog setting and the haze density.
pub fn fog_scale(level: f32) -> f32 {
    (0.4 + 0.6 * level).max(0.0)
}

pub fn ease_weather(
    time: Res<Time>,
    tuning: Res<GameplayTuning>,
    mission: Res<Mission>,
    mut weather: ResMut<Weather>,
) {
    let target = (tuning.weather_intensity * phase_scale(mission.phase)).max(0.0);
    // Start at the phase value so each launch does not ramp up from dry.
    if !weather.primed {
        weather.level = target;
        weather.primed = true;
        return;
    }
    // Virtual time, so the ease stops while the game is paused.
    let step = 1.0 - (-EASE_RATE * time.delta_secs()).exp();
    weather.level += (target - weather.level) * step;
}

/// The only writer of fog density. Runs every frame so the F1 slider still applies.
pub fn apply_fog(
    weather: Res<Weather>,
    settings: Res<GraphicsSettings>,
    mut haze: Query<&mut DistanceFog>,
    mut volume: Query<&mut FogVolume>,
) {
    let scale = fog_scale(weather.level);
    // Phone keeps its fixed black linear fog, so the density writer must not overwrite it.
    if !super::phone() {
        for mut fog in &mut haze {
            fog.falloff = FogFalloff::Exponential { density: HAZE_DENSITY * scale };
        }
    }
    for mut fog in &mut volume {
        fog.density_factor = settings.fog * scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_one_keeps_the_tuned_values() {
        assert!((rain_keep(1.0) - 0.45).abs() < 1e-6);
        assert!((fog_scale(1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn drizzle_still_has_rain_and_fog() {
        assert!(rain_keep(0.0) > 0.0);
        assert!(fog_scale(0.0) > 0.0);
    }
}
