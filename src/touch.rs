//! Touch controls for Android, or desktop with XP_TOUCH set. Touches only write into the
//! existing seams: one-shot actions press the same keys the keyboard uses, and flight
//! input is merged into `Controls` after `read_controls` each frame.

use bevy::{
    input::{
        keyboard::{Key, KeyboardInput},
        touch::Touches,
    },
    prelude::*,
    text::FontSize,
    window::PrimaryWindow,
};

use crate::{
    GameState,
    player::{Controls, read_controls},
    update::UpdateBanner,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn {
    Pause,
    Resume,
    Restart,
    Climb,
    Dive,
    Scan,
    Fire,
    Dash,
    Weapon,
    Flare,
    Camera,
    Mode,
}

/// Button centres as fractions of the screen (x of width, y of height) and side as a fraction of
/// width. Laid out for a 20:9 phone: menu keys along the top, the right thumb bottom-right, and
/// the left half free for the stick.
const BUTTONS: [(Btn, f32, f32, f32, &str); 12] = [
    (Btn::Pause, 0.690, 0.085, 0.058, "PAUSE"),
    (Btn::Camera, 0.765, 0.085, 0.058, "CAM"),
    (Btn::Mode, 0.840, 0.085, 0.058, "MODE"),
    (Btn::Resume, 0.300, 0.700, 0.100, "RESUME"),
    (Btn::Restart, 0.700, 0.700, 0.100, "RESTART"),
    (Btn::Climb, 0.675, 0.640, 0.072, "UP"),
    (Btn::Dive, 0.675, 0.860, 0.072, "DOWN"),
    (Btn::Dash, 0.765, 0.610, 0.080, "DASH"),
    (Btn::Scan, 0.770, 0.850, 0.085, "SCAN"),
    (Btn::Flare, 0.860, 0.455, 0.070, "FLARE"),
    (Btn::Weapon, 0.945, 0.455, 0.070, "WPN"),
    (Btn::Fire, 0.900, 0.750, 0.130, "FIRE"),
];

/// Where the stick rests until a thumb lands, as screen fractions.
const STICK_HOME: Vec2 = Vec2::new(0.13, 0.72);
/// UI units of screen height on a phone; the HUD is designed in these.
const PHONE_HEIGHT: f32 = 560.0;

const LOOK_SENSITIVITY: f32 = 0.0035;
const STICK_RADIUS: f32 = 0.085;

pub struct TouchPlugin;

impl Plugin for TouchPlugin {
    fn build(&self, app: &mut App) {
        if !enabled() {
            return;
        }
        app.init_resource::<TouchState>()
            .add_systems(Startup, spawn_overlay)
            .add_systems(Update, (show_buttons, fit_ui, draw_stick, apply_touch.after(read_controls)))
            .add_systems(PreUpdate, touch_input.after(bevy::input::InputSystems));
    }
}

/// Whether the phone layout and touch controls are in use.
pub fn enabled() -> bool {
    cfg!(target_os = "android") || std::env::var_os("XP_TOUCH").is_some()
}

#[derive(Clone, Copy)]
enum Role {
    /// Floating stick, anchored where the thumb landed.
    Stick(Vec2),
    Look,
    Button(Btn),
}

/// This frame's touch intent, merged into `Controls` by `apply_touch`.
#[derive(Default)]
struct TouchFrame {
    stick: Vec2,
    climb: f32,
    look: Vec2,
    fire: bool,
    fire_released: bool,
    scan: bool,
    dash: bool,
    cycle: bool,
}

#[derive(Resource, Default)]
struct TouchState {
    roles: Vec<(u64, Role)>,
    frame: TouchFrame,
}

#[derive(Component)]
struct TouchButton(Btn);

/// The stick's ring (false) and its knob (true).
#[derive(Component)]
struct StickPart(bool);

fn shown(btn: Btn, state: GameState) -> bool {
    match btn {
        Btn::Resume | Btn::Restart => state == GameState::Paused,
        _ => state == GameState::Playing,
    }
}

/// The button under `pos` (logical window pixels) that is visible in `state`.
fn button_at(pos: Vec2, screen: Vec2, state: GameState) -> Option<Btn> {
    BUTTONS.iter().find_map(|&(btn, cx, cy, side, _)| {
        let half = side * screen.x / 2.0;
        (shown(btn, state) && (pos.x - cx * screen.x).abs() <= half && (pos.y - cy * screen.y).abs() <= half).then_some(btn)
    })
}

/// Stick deflection in -1..1 from the anchor, `radius` pixels to full deflection.
/// Dragging up on screen gives +y (forward), dragging right gives +x.
pub fn stick_axes(origin: Vec2, pos: Vec2, radius: f32) -> Vec2 {
    let d = (pos - origin) / radius;
    Vec2::new(d.x, -d.y).clamp_length_max(1.0)
}

fn touch_input(
    touches: Res<Touches>,
    window: Single<&Window, With<PrimaryWindow>>,
    state: Res<State<GameState>>,
    mut keyboard: MessageReader<KeyboardInput>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut touch: ResMut<TouchState>,
    update_banner: Query<(), With<UpdateBanner>>,
) {
    let screen = Vec2::new(window.width(), window.height());
    let state = *state.get();
    let mut frame = TouchFrame::default();

    // Android Back pauses in flight (and resumes when paused), as Escape does on the keyboard.
    let back = keyboard
        .read()
        .any(|e| e.state.is_pressed() && matches!(e.logical_key, Key::BrowserBack | Key::GoBack));
    if back && matches!(state, GameState::Playing | GameState::Paused) {
        press(&mut keys, KeyCode::Escape);
    }

    // Any tap on a menu or end screen confirms, as Enter does.
    if matches!(state, GameState::Menu | GameState::Briefing | GameState::MissionComplete | GameState::GameOver)
        // The bottom strip belongs to the update banner while one is up.
        && touches.iter_just_pressed().any(|t| update_banner.is_empty() || t.position().y < screen.y * 0.75)
    {
        press(&mut keys, KeyCode::Enter);
    }

    for t in touches.iter_just_pressed() {
        let pos = t.position();
        let role = match button_at(pos, screen, state) {
            Some(btn) => Role::Button(btn),
            None if state == GameState::Playing && pos.x < screen.x * 0.5 => Role::Stick(pos),
            None if state == GameState::Playing => Role::Look,
            None => continue,
        };
        touch.roles.push((t.id(), role));
        if let Role::Button(btn) = role {
            match btn {
                Btn::Pause | Btn::Resume => press(&mut keys, KeyCode::Escape),
                Btn::Restart => press(&mut keys, KeyCode::KeyR),
                Btn::Flare => press(&mut keys, KeyCode::KeyX),
                Btn::Camera => press(&mut keys, KeyCode::KeyC),
                Btn::Mode => press(&mut keys, KeyCode::KeyV),
                Btn::Dash => frame.dash = true,
                Btn::Weapon => frame.cycle = true,
                _ => {}
            }
        }
    }

    for t in touches.iter() {
        let Some((_, role)) = touch.roles.iter().find(|(id, _)| *id == t.id()) else { continue };
        match *role {
            Role::Stick(origin) => frame.stick = stick_axes(origin, t.position(), screen.x * STICK_RADIUS),
            Role::Look => frame.look += t.delta() * LOOK_SENSITIVITY,
            Role::Button(Btn::Fire) => frame.fire = true,
            Role::Button(Btn::Scan) => frame.scan = true,
            Role::Button(Btn::Climb) => frame.climb += 1.0,
            Role::Button(Btn::Dive) => frame.climb -= 1.0,
            Role::Button(_) => {}
        }
    }

    let ended: Vec<u64> = touches.iter_just_released().chain(touches.iter_just_canceled()).map(|t| t.id()).collect();
    for id in ended {
        if let Some(pos) = touch.roles.iter().position(|(rid, _)| *rid == id) {
            let (_, role) = touch.roles.swap_remove(pos);
            frame.fire_released |= matches!(role, Role::Button(Btn::Fire));
        }
    }
    touch.frame = frame;
}

/// Presses and releases in one frame: `just_pressed` survives until the next frame's input clear.
fn press(keys: &mut ButtonInput<KeyCode>, key: KeyCode) {
    keys.press(key);
    keys.release(key);
}

fn apply_touch(touch: Res<TouchState>, mut controls: ResMut<Controls>) {
    let f = &touch.frame;
    controls.thrust = (controls.thrust + vec3(f.stick.x, f.climb, f.stick.y)).clamp(Vec3::splat(-1.0), Vec3::splat(1.0));
    controls.look += f.look;
    controls.boost |= f.dash;
    controls.fire |= f.fire;
    controls.fire_released |= f.fire_released;
    controls.scan |= f.scan;
    if f.cycle {
        controls.select = Some(usize::MAX);
    }
}

fn fit_ui(window: Single<&Window, With<PrimaryWindow>>, mut scale: ResMut<UiScale>) {
    let want = window.height() / PHONE_HEIGHT;
    if want > 0.0 && scale.0 != want {
        scale.0 = want;
    }
}

/// A round node `side` viewport-widths across, centred on the screen fraction `at`.
fn disc(at: Vec2, side: f32) -> Node {
    Node {
        position_type: PositionType::Absolute,
        left: percent(at.x * 100.0),
        top: percent(at.y * 100.0),
        // Centre on the point, in viewport width units, matching `button_at`.
        margin: UiRect { left: vw(-side * 50.0), top: vw(-side * 50.0), ..default() },
        width: vw(side * 100.0),
        height: vw(side * 100.0),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        border: UiRect::all(px(2)),
        border_radius: BorderRadius::MAX,
        ..default()
    }
}

fn draw_stick(
    state: Res<State<GameState>>,
    touches: Res<Touches>,
    touch: Res<TouchState>,
    window: Single<&Window, With<PrimaryWindow>>,
    mut parts: Query<(&StickPart, &mut Node, &mut Visibility)>,
) {
    let screen = Vec2::new(window.width(), window.height());
    let held = touch.roles.iter().find_map(|&(id, role)| match role {
        Role::Stick(origin) => touches.get_pressed(id).map(|t| (origin, t.position())),
        _ => None,
    });
    let (origin, finger) = held.unwrap_or((STICK_HOME * screen, STICK_HOME * screen));
    let knob = origin + (finger - origin).clamp_length_max(screen.x * STICK_RADIUS);
    for (part, mut node, mut visibility) in &mut parts {
        let at = if part.0 { knob } else { origin } / screen;
        (node.left, node.top) = (percent(at.x * 100.0), percent(at.y * 100.0));
        *visibility = if *state.get() == GameState::Playing { Visibility::Inherited } else { Visibility::Hidden };
    }
}

fn spawn_overlay(mut commands: Commands) {
    commands
        .spawn(Node { position_type: PositionType::Absolute, width: percent(100), height: percent(100), ..default() })
        .with_children(|root| {
            for (knob, side) in [(false, STICK_RADIUS * 2.0), (true, 0.07)] {
                root.spawn((
                    StickPart(knob),
                    Visibility::Hidden,
                    disc(STICK_HOME, side),
                    BackgroundColor(Color::srgba(0.3, 1.0, 0.7, if knob { 0.35 } else { 0.08 })),
                    BorderColor::all(Color::srgba(0.3, 1.0, 0.7, 0.5)),
                ));
            }
            for (btn, cx, cy, side, label) in BUTTONS {
                root.spawn((
                    TouchButton(btn),
                    Visibility::Hidden,
                    disc(Vec2::new(cx, cy), side),
                    BackgroundColor(Color::srgba(0.05, 0.12, 0.1, 0.45)),
                    BorderColor::all(Color::srgba(0.3, 1.0, 0.7, 0.7)),
                ))
                .with_child((
                    Text::new(label),
                    TextFont { font_size: FontSize::Px(14.0), ..default() },
                    TextColor(Color::srgb(0.6, 1.0, 0.85)),
                ));
            }
        });
}

fn show_buttons(state: Res<State<GameState>>, mut buttons: Query<(&TouchButton, &mut Visibility)>) {
    for (button, mut visibility) in &mut buttons {
        let want = if shown(button.0, *state.get()) { Visibility::Visible } else { Visibility::Hidden };
        if *visibility != want {
            *visibility = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_and_buttons_map_as_expected() {
        let origin = Vec2::new(100.0, 300.0);
        // Dragging right by the radius is full strafe right; dragging up on screen is forward.
        assert_eq!(stick_axes(origin, origin + Vec2::new(50.0, 0.0), 50.0), Vec2::new(1.0, 0.0));
        assert_eq!(stick_axes(origin, origin + Vec2::new(0.0, -50.0), 50.0), Vec2::new(0.0, 1.0));
        // Past the radius it clamps to unit length, and no drag is centred.
        assert!((stick_axes(origin, origin + Vec2::new(500.0, 500.0), 50.0).length() - 1.0).abs() < 1e-5);
        assert_eq!(stick_axes(origin, origin, 50.0), Vec2::ZERO);

        let screen = Vec2::new(1000.0, 500.0);
        let fire = Vec2::new(0.90 * 1000.0, 0.75 * 500.0);
        assert_eq!(button_at(fire, screen, GameState::Playing), Some(Btn::Fire));
        assert_eq!(button_at(fire, screen, GameState::Paused), None);
        assert_eq!(button_at(Vec2::new(10.0, 10.0), screen, GameState::Playing), None);
        // No two buttons of one screen overlap on a 20:9 phone.
        for (i, &(a, ax, ay, asize, _)) in BUTTONS.iter().enumerate() {
            for &(b, bx, by, bsize, _) in &BUTTONS[i + 1..] {
                if shown(a, GameState::Paused) == shown(b, GameState::Paused) {
                    let reach = (asize + bsize) / 2.0;
                    assert!((ax - bx).abs() > reach || (ay - by).abs() * 0.45 > reach, "{a:?} overlaps {b:?}");
                }
            }
        }
    }
}
