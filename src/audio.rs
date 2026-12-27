//! Every sound is synthesised into an in-memory WAV at startup.

use bevy::{
    audio::{AudioSinkPlayback, Volume},
    prelude::*,
};
use std::f32::consts::TAU;

use crate::{
    GameState,
    combat::{Arsenal, Kind, LOCK_TIME, Target, Weapon},
    player::{Player, SHIP_RADIUS},
    world::{TUNNEL_Z, collision::Colliders},
};

#[derive(Message, Clone, Copy, PartialEq, Eq)]
pub enum Sfx {
    Cannon,
    Rocket,
    Missile,
    Explosion,
    Hit,
    EnemyFire,
    Emp,
    Scan,
    Locked,
    Select,
    Radio,
    Flare,
    LockWarning,
}

const RATE: u32 = 22_050;

/// Mono 16-bit PCM from a function of time in seconds.
fn wav(seconds: f32, mut sample: impl FnMut(f32) -> f32) -> AudioSource {
    let count = (seconds * RATE as f32) as u32;
    let data = count * 2;
    let mut bytes = Vec::with_capacity(44 + data as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for i in 0..count {
        let value = (sample(i as f32 / RATE as f32).clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    AudioSource { bytes: bytes.into() }
}

fn noise() -> impl FnMut() -> f32 {
    let mut seed = 0x2545_f491u32;
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// White noise through a one-pole low-pass; smaller `k` is duller.
fn rumble(k: f32) -> impl FnMut() -> f32 {
    let (mut white, mut low) = (noise(), 0.0);
    move || {
        low += (white() - low) * k;
        low
    }
}

#[derive(Resource)]
struct Sounds(Vec<Handle<AudioSource>>);

/// The police siren loop. Starts off; `N` toggles it.
#[derive(Resource, Default)]
pub struct Siren {
    pub on: bool,
}

#[derive(Component, Clone, Copy, PartialEq)]
enum Loop {
    Engine,
    /// Broadband layer, faded in when the engine is open and fast.
    EngineBright,
    Rain,
    Siren,
    Lock,
}

/// Smoothed engine parameters, plus the dash kick envelope.
struct EngineState {
    volume: f32,
    pitch: f32,
    bright: f32,
    kick: f32,
    last_cooldown: f32,
}

impl Default for EngineState {
    fn default() -> Self {
        Self { volume: 0.0, pitch: 1.0, bright: 0.0, kick: 0.0, last_cooldown: 0.0 }
    }
}

/// Engine loudness, pitch and brightness (0..=1) from ship speed, dash kick and enclosure.
/// Enclosure dulls the sound, as walls and tunnels absorb the high end.
fn engine_mix(speed: f32, kick: f32, enclosure: f32) -> (f32, f32, f32) {
    let effort = (speed / 70.0).clamp(0.0, 1.3);
    let kick = kick.clamp(0.0, 1.0);
    let enclosure = enclosure.clamp(0.0, 1.0);
    let volume = 0.2 + effort * 0.25 + kick * 0.1 + enclosure * 0.05;
    let pitch = 0.8 + effort * 0.7 + kick * 0.5;
    let bright = ((0.25 + effort * 0.5 + kick * 0.5) * (1.0 - enclosure * 0.7)).clamp(0.0, 1.0);
    (volume, pitch, bright)
}

/// 1 inside the sector tunnel, falling to 0 over 20 units clear of any solid geometry.
fn enclosure(at: Vec3, colliders: &Colliders) -> f32 {
    if at.x.abs() < 18.0 && at.y < 18.0 && at.z < TUNNEL_Z + 10.0 && at.z > TUNNEL_Z - 60.0 {
        return 1.0;
    }
    let gap = colliders
        .boxes
        .iter()
        .map(|b| (at.distance(at.clamp(b.min, b.max)) - SHIP_RADIUS).max(0.0))
        .fold(f32::MAX, f32::min);
    (1.0 - gap / 20.0).clamp(0.0, 1.0)
}

pub struct AudioPlugin;

impl Plugin for AudioPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Sfx>()
            .add_systems(Startup, setup)
            .init_resource::<Siren>()
            .add_systems(Update, (play, mix, toggle_siren));
    }
}

fn setup(mut commands: Commands, mut sources: ResMut<Assets<AudioSource>>) {
    // Order matches `Sfx`.
    let mut shots = Vec::new();
    let mut add = |source: AudioSource| shots.push(sources.add(source));
    let mut n = noise();
    add(wav(0.14, |t| ((TAU * (900.0 - 4200.0 * t) * t).sin() * 0.6 + n() * 0.25) * (1.0 - t / 0.14)));
    let mut r = rumble(0.25);
    add(wav(0.6, |t| r() * 2.0 * (t * 30.0).min(1.0) * (1.0 - t / 0.6)));
    let mut r = rumble(0.4);
    add(wav(1.0, |t| (r() * 1.5 + (TAU * (220.0 + 180.0 * t) * t).sin() * 0.2) * (1.0 - t)));
    let mut r = rumble(0.07);
    add(wav(1.4, |t| (r() * 4.0 + (TAU * 48.0 * t).sin() * 0.6) * (-3.0 * t).exp()));
    let mut r = rumble(0.5);
    add(wav(0.18, |t| (r() + (TAU * 140.0 * t).sin()) * 0.7 * (1.0 - t / 0.18)));
    add(wav(0.2, |t| (TAU * (420.0 - 900.0 * t) * t).sin().signum() * 0.25 * (1.0 - t / 0.2)));
    add(wav(0.9, |t| (TAU * (60.0 + 900.0 * t) * t).sin() * (TAU * 37.0 * t).sin() * (1.0 - t / 0.9)));
    add(wav(0.5, |t| (TAU * (500.0 + 700.0 * t) * t).sin() * 0.3));
    add(wav(0.25, |t| if ((t * 12.0) as u32).is_multiple_of(2) { (TAU * 1500.0 * t).sin() * 0.45 } else { 0.0 }));
    add(wav(0.06, |t| (TAU * 700.0 * t).sin() * 0.4 * (1.0 - t / 0.06)));
    let mut n = noise();
    add(wav(0.22, |t| ((TAU * 1100.0 * t).sin() * 0.2 + n() * 0.12) * (1.0 - t / 0.22)));
    let mut n = noise();
    add(wav(0.4, |t| ((TAU * (1700.0 - 1100.0 * t) * t).sin() * 0.25 + n() * 0.3) * (1.0 - t / 0.4)));
    // Harsh square two-tone, alternating every ~0.09 s.
    add(wav(0.36, |t| {
        let freq = if ((t * 9.0) as u32).is_multiple_of(2) { 660.0 } else { 880.0 };
        (TAU * freq * t).sin().signum() * 0.22 * (1.0 - t / 0.36)
    }));

    // Loops use whole cycles per buffer so the seam is silent.
    let engine = wav(1.0, |t| {
        (TAU * 55.0 * t).sin() * 0.45 + (TAU * 110.0 * t).sin() * 0.22 + (TAU * 331.0 * t).sin() * 0.06 * (TAU * 9.0 * t).sin()
    });
    // A buzzy sawtooth-like stack of 110 Hz harmonics, whole cycles per second.
    let bright = wav(1.0, |t| (1..=12).map(|h| (TAU * 110.0 * h as f32 * t).sin() / h as f32).sum::<f32>() * 0.3);
    let mut r = rumble(0.55);
    let rain = wav(3.0, |_| r() * 0.45);
    let siren = wav(4.0, |t| {
        // Phase integral of a tone sweeping 600..900 Hz once every two seconds.
        let phase = TAU * 750.0 * t - 300.0 * (TAU * 0.5 * t).cos();
        phase.sin() * 0.35
    });
    let lock = wav(0.4, |t| if t < 0.1 { (TAU * 1000.0 * t).sin() * 0.4 } else { 0.0 });
    for (kind, source, volume) in [
        (Loop::Engine, engine, 0.0),
        (Loop::EngineBright, bright, 0.0),
        (Loop::Rain, rain, 0.12),
        (Loop::Siren, siren, 0.0),
        (Loop::Lock, lock, 0.0),
    ] {
        commands.spawn((
            kind,
            AudioPlayer(sources.add(source)),
            PlaybackSettings::LOOP.with_volume(Volume::Linear(volume)),
        ));
    }
    commands.insert_resource(Sounds(shots));
}

fn toggle_siren(keys: Res<ButtonInput<KeyCode>>, mut siren: ResMut<Siren>) {
    if keys.just_pressed(KeyCode::KeyN) {
        siren.on = !siren.on;
    }
}

fn play(mut commands: Commands, mut requests: MessageReader<Sfx>, sounds: Res<Sounds>) {
    let mut played = Vec::new();
    for &sfx in requests.read() {
        // One copy of each per frame is plenty.
        if played.contains(&sfx) {
            continue;
        }
        played.push(sfx);
        let volume = match sfx {
            Sfx::Explosion => 0.7,
            Sfx::Cannon | Sfx::EnemyFire => 0.25,
            _ => 0.45,
        };
        commands.spawn((
            AudioPlayer(sounds.0[sfx as usize].clone()),
            PlaybackSettings::DESPAWN.with_volume(Volume::Linear(volume)),
        ));
    }
}

fn mix(
    state: Res<State<GameState>>,
    time: Res<Time>,
    arsenal: Res<Arsenal>,
    colliders: Res<Colliders>,
    siren_switch: Res<Siren>,
    ship: Query<(&Transform, &Player)>,
    targets: Query<(&Transform, &Target)>,
    mut engine: Local<EngineState>,
    mut loops: Query<(&Loop, &mut AudioSink)>,
) {
    let flying = *state.get() == GameState::Playing;
    let ship = ship.single().ok().filter(|_| flying);
    // The nearest police car sets how loud the distant siren is.
    let siren = ship.map_or(0.0, |(at, _)| {
        let nearest = targets
            .iter()
            .filter(|(_, t)| t.kind == Kind::Police)
            .map(|(t, _)| t.translation.distance(at.translation))
            .fold(f32::MAX, f32::min);
        (1.0 - nearest / 220.0).max(0.0) * 0.18
    });

    // A dash shows up as its cooldown jumping up, which a refused press never does.
    let dt = time.delta_secs().min(0.05);
    if let Some((at, p)) = ship {
        let dashed = p.boost_cooldown > engine.last_cooldown + 0.01;
        engine.last_cooldown = p.boost_cooldown;
        engine.kick = if dashed { 1.0 } else { engine.kick * (-2.0 * dt).exp() };
        let (volume, pitch, bright) = engine_mix(p.velocity.length(), engine.kick, enclosure(at.translation, &colliders));
        let k = 1.0 - (-6.0 * dt).exp();
        engine.volume += (volume - engine.volume) * k;
        engine.pitch += (pitch - engine.pitch) * (1.0 - (-12.0 * dt).exp());
        engine.bright += (bright - engine.bright) * k;
    }
    let (engine_volume, engine_pitch, engine_bright) = match ship {
        Some(_) => (engine.volume, engine.pitch, engine.bright),
        None => (0.0, 1.0, 0.0),
    };

    let locking = arsenal.selected == Weapon::Missiles && flying;
    for (kind, mut sink) in &mut loops {
        let (volume, speed) = match kind {
            Loop::Engine => (engine_volume, engine_pitch),
            Loop::EngineBright => (engine_volume * engine_bright * 0.6, engine_pitch),
            Loop::Rain => (0.12, 1.0),
            Loop::Siren => (if siren_switch.on { siren } else { 0.0 }, 1.0),
            // The beep quickens as the lock closes, then stays high.
            Loop::Lock => match arsenal.lock.filter(|_| locking) {
                Some((_, held)) if held >= LOCK_TIME => (0.45, 3.5),
                Some((_, held)) => (0.3, 1.0 + held),
                None => (0.0, 1.0),
            },
        };
        sink.set_volume(Volume::Linear(volume));
        sink.set_speed(speed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_mix_follows_speed_dash_and_walls() {
        let (v_idle, p_idle, b_idle) = engine_mix(0.0, 0.0, 0.0);
        let (_, p_fast, b_fast) = engine_mix(70.0, 0.0, 0.0);
        let (_, p_dash, b_dash) = engine_mix(70.0, 1.0, 0.0);
        let (_, _, b_walled) = engine_mix(70.0, 0.0, 1.0);
        assert!(v_idle > 0.0);
        assert!(p_idle < p_fast && p_fast < p_dash);
        assert!(b_idle < b_fast && b_fast <= b_dash);
        assert!(b_walled < b_fast);
        // Out-of-range inputs stay within bounds.
        let (v, p, b) = engine_mix(1e6, 9.0, -3.0);
        assert!(v.is_finite() && p.is_finite());
        assert!((0.0..=1.0).contains(&b));
    }

    #[test]
    fn wav_header_matches_payload() {
        let source = wav(0.5, |_| 0.0);
        let bytes = &source.bytes;
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize, bytes.len() - 44);
    }
}
