//! X-Police: an original cyberpunk gunship combat game.

mod ai;
mod audio;
mod combat;
mod mission;
mod photo;
mod physics;
mod player;
mod renderer;
mod smoke;
mod touch;
mod tutorial;
mod tuning;
mod ui;
mod update;
mod world;

use bevy::{
    prelude::*,
    window::{CursorGrabMode, CursorOptions, MonitorSelection, PresentMode, PrimaryWindow, WindowMode, WindowResolution},
};

#[derive(States, Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum GameState {
    #[default]
    Menu,
    Briefing,
    Playing,
    Paused,
    /// Free camera over a frozen world. Entered and left with P.
    Photo,
    MissionComplete,
    GameOver,
}

/// Everything spawned for one sortie; despawned on restart.
#[derive(Component, Default)]
pub struct MissionEntity;

/// Gameplay systems that only run while flying, in this order.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum Flight {
    Input,
    Simulate,
    Camera,
}

/// Android entry point; `#[bevy_main]` only accepts a function named `main`.
#[cfg(target_os = "android")]
#[bevy_main]
fn main() {
    run();
}

pub fn run() {
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        // Smoke runs measure the real frame rate, so they are not capped to the monitor.
                        present_mode: if std::env::var_os("XP_SMOKE").is_some() { PresentMode::AutoNoVsync } else { PresentMode::AutoVsync },
                        title: "X-Police".into(),
                        resolution: if std::env::var_os("XP_TOUCH").is_some() { WindowResolution::new(1000, 450) } else { WindowResolution::new(1600, 900) },
                        // Phones are landscape and fullscreen, as in Bevy's mobile example.
                        mode: if cfg!(target_os = "android") { WindowMode::BorderlessFullscreen(MonitorSelection::Primary) } else { WindowMode::Windowed },
                        ..default()
                    }),
                    ..default()
                })
                // Assets sit next to Cargo.toml in development and next to the exe when shipped.
                .set(AssetPlugin { file_path: asset_dir(), ..default() }),
        )
        .init_state::<GameState>()
        .configure_sets(
            Update,
            (Flight::Input, Flight::Simulate, Flight::Camera)
                .chain()
                .run_if(in_state(GameState::Playing)),
        )
        .init_resource::<tuning::GameplayTuning>()
        .init_resource::<tuning::FlightMode>()
        .add_message::<tuning::PlayerHit>()
        .add_plugins((
            renderer::RendererPlugin,
            world::WorldPlugin,
            player::PlayerPlugin,
            combat::CombatPlugin,
            ai::AiPlugin,
            physics::PhysicsPlugin,
            mission::MissionPlugin,
            ui::UiPlugin,
            audio::AudioPlugin,
            smoke::SmokePlugin,
            photo::PhotoPlugin,
            touch::TouchPlugin,
            tutorial::TutorialPlugin,
            update::UpdatePlugin,
        ))
        .add_systems(Update, (menu_flow, cursor_grab))
        .run();
}

fn asset_dir() -> String {
    // Android serves assets from the APK; paths are relative to its assets root.
    if cfg!(target_os = "android") {
        return "assets".into();
    }
    let beside_exe = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("assets")))
        .filter(|p| p.is_dir());
    match beside_exe {
        Some(dir) => dir.to_string_lossy().into_owned(),
        None => concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
    }
}

fn menu_flow(
    keys: Res<ButtonInput<KeyCode>>,
    pads: Query<&Gamepad>,
    state: Res<State<GameState>>,
    mut next: ResMut<NextState<GameState>>,
    mut time: ResMut<Time<Virtual>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    let confirm = keys.just_pressed(KeyCode::Enter)
        || pads.iter().any(|p| p.just_pressed(GamepadButton::South));
    let pause = keys.just_pressed(KeyCode::Escape)
        || pads.iter().any(|p| p.just_pressed(GamepadButton::Start));
    let restart = keys.just_pressed(KeyCode::KeyR)
        || pads.iter().any(|p| p.just_pressed(GamepadButton::North));
    let minimized = windows.iter().any(|w| w.physical_width() == 0 || w.physical_height() == 0);

    use GameState::*;
    let target = match state.get() {
        Menu if confirm => Some(Briefing),
        Briefing if confirm => Some(Playing),
        Playing if pause || minimized => Some(Paused),
        Playing if keys.just_pressed(KeyCode::KeyP) => Some(Photo),
        Paused if pause => Some(Playing),
        Photo if pause || keys.just_pressed(KeyCode::KeyP) => Some(Playing),
        Paused if restart => Some(Briefing),
        // Not pad A: it is also dash, and would skip the result screen.
        MissionComplete | GameOver
            if keys.just_pressed(KeyCode::Enter) || restart || pads.iter().any(|p| p.just_pressed(GamepadButton::Start)) =>
        {
            Some(Briefing)
        }
        _ => None,
    };
    if let Some(target) = target {
        next.set(target);
    }
    // Freeze simulation and particles everywhere except in flight and the end screens.
    let frozen = matches!(state.get(), Paused | Briefing | Photo);
    if frozen != time.is_paused() {
        if frozen { time.pause() } else { time.unpause() }
    }
}

fn cursor_grab(
    state: Res<State<GameState>>,
    smoke: Res<smoke::Smoke>,
    mut windows: Query<(&Window, &mut CursorOptions), With<PrimaryWindow>>,
) {
    let Ok((window, mut cursor)) = windows.single_mut() else { return };
    let grab = matches!(state.get(), GameState::Playing | GameState::Photo) && window.focused && !smoke.active;
    if cursor.visible == grab {
        cursor.visible = !grab;
        cursor.grab_mode = if grab { CursorGrabMode::Locked } else { CursorGrabMode::None };
    }
}
