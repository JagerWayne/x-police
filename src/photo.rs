//! Photo mode: the world freezes (virtual time is paused by `menu_flow`), a free camera
//! flies around it, and H hides the HUD. Leaving restores the exact chase or cockpit pose.

use bevy::{input::mouse::AccumulatedMouseMotion, prelude::*};

use crate::{
    Flight, GameState,
    player::{CockpitRoot, Player, ViewState},
    renderer::MainCamera,
};

/// Mouse look radians per pixel, the same as the pilot's.
const LOOK: f32 = 0.0022;
const FLY_SPEED: f32 = 18.0;
const FAST: f32 = 3.0;

/// Marks UI that H hides in photo mode (banner, settings text).
#[derive(Component)]
pub struct HudOverlay;
/// The key hint shown along the bottom while the HUD is on in photo mode.
#[derive(Component)]
pub struct PhotoHint;

#[derive(Resource)]
pub struct PhotoMode {
    /// Whether the HUD is drawn in photo mode. H toggles it.
    pub hud: bool,
    eye: Vec3,
    yaw: f32,
    pitch: f32,
    /// Camera pose and lens from before photo mode, restored on exit.
    saved: Option<(Transform, Projection)>,
}

impl Default for PhotoMode {
    fn default() -> Self {
        Self { hud: true, eye: Vec3::ZERO, yaw: 0.0, pitch: 0.0, saved: None }
    }
}

pub struct PhotoPlugin;

impl Plugin for PhotoPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PhotoMode>()
            .add_systems(OnEnter(GameState::Photo), enter)
            .add_systems(OnExit(GameState::Photo), exit)
            // The chase rig writes the camera first; this overrides it for the photo.
            .add_systems(
                Update,
                fly_camera.after(Flight::Camera).run_if(in_state(GameState::Photo)),
            );
    }
}

/// Pure free-camera move: `input` is x = right, y = up, z = forward, each in -1..1.
pub fn free_step(eye: Vec3, rotation: Quat, input: Vec3, fast: bool, dt: f32) -> Vec3 {
    let speed = FLY_SPEED * if fast { FAST } else { 1.0 };
    let forward = rotation * Vec3::NEG_Z;
    let right = rotation * Vec3::X;
    eye + (right * input.x + Vec3::Y * input.y + forward * input.z) * speed * dt
}

fn enter(
    mut photo: ResMut<PhotoMode>,
    view: Res<ViewState>,
    time: Res<Time<Virtual>>,
    camera: Single<(&Transform, &Projection), With<MainCamera>>,
    ship: Query<&Transform, With<Player>>,
) {
    let (transform, projection) = *camera;
    photo.saved = Some((*transform, projection.clone()));
    // From the cockpit, start behind the hull so the exterior model is what you see.
    let (eye, rotation) = match ship.single() {
        Ok(ship) if view.cockpit => {
            let eye = ship.translation + ship.rotation * vec3(0.0, 5.0, 15.0);
            let dir = (ship.translation - eye).normalize_or(Vec3::NEG_Z);
            (eye, Quat::from_euler(EulerRot::YXZ, (-dir.x).atan2(-dir.z), dir.y.asin(), 0.0))
        }
        _ => (transform.translation, transform.rotation),
    };
    let (yaw, pitch, _) = rotation.to_euler(EulerRot::YXZ);
    photo.eye = eye;
    photo.yaw = yaw;
    photo.pitch = pitch;
    info!("photo mode on at virtual {:.2}s", time.elapsed_secs());
}

fn fly_camera(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    motion: Res<AccumulatedMouseMotion>,
    mut photo: ResMut<PhotoMode>,
    mut camera: Single<&mut Transform, With<MainCamera>>,
    mut cockpit: Query<&mut Visibility, With<CockpitRoot>>,
) {
    if keys.just_pressed(KeyCode::KeyH) {
        photo.hud = !photo.hud;
    }
    photo.yaw -= motion.delta.x * LOOK;
    photo.pitch = (photo.pitch - motion.delta.y * LOOK).clamp(-1.5, 1.5);
    let rotation = Quat::from_euler(EulerRot::YXZ, photo.yaw, photo.pitch, 0.0);

    let axis = |plus: &[KeyCode], minus: &[KeyCode]| {
        keys.any_pressed(plus.iter().copied()) as i32 as f32 - keys.any_pressed(minus.iter().copied()) as i32 as f32
    };
    let input = vec3(
        axis(&[KeyCode::KeyD], &[KeyCode::KeyA]),
        axis(&[KeyCode::Space], &[KeyCode::ControlLeft, KeyCode::ControlRight]),
        axis(&[KeyCode::KeyW], &[KeyCode::KeyS]),
    );
    let fast = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    photo.eye = free_step(photo.eye, rotation, input, fast, time.delta_secs());

    camera.translation = photo.eye;
    camera.rotation = rotation;
    // Hidden even if the chase rig had the cockpit up; the exterior model shows instead.
    for mut visibility in &mut cockpit {
        *visibility = Visibility::Hidden;
    }
}

fn exit(
    mut photo: ResMut<PhotoMode>,
    time: Res<Time<Virtual>>,
    camera: Single<(&mut Transform, &mut Projection), With<MainCamera>>,
    mut mouse: ResMut<ButtonInput<MouseButton>>,
) {
    let (mut transform, mut projection) = camera.into_inner();
    if let Some((saved_transform, saved_projection)) = photo.saved.take() {
        *transform = saved_transform;
        *projection = saved_projection;
    }
    info!("photo mode off at virtual {:.2}s", time.elapsed_secs());
    // A held fire button must not fire on the first frame back in the cockpit.
    mouse.reset_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_step_moves_along_view_and_is_speed_scaled() {
        let forward = free_step(Vec3::ZERO, Quat::IDENTITY, Vec3::Z, false, 1.0);
        assert!((forward - Vec3::NEG_Z * FLY_SPEED).length() < 1e-4);
        let fast = free_step(Vec3::ZERO, Quat::IDENTITY, Vec3::Y, true, 0.5);
        assert!((fast - Vec3::Y * FLY_SPEED * FAST * 0.5).length() < 1e-4);
        let still = free_step(Vec3::ONE, Quat::IDENTITY, Vec3::ZERO, false, 1.0);
        assert_eq!(still, Vec3::ONE);
    }
}
