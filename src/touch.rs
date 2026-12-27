//! Touch controls for Android, or desktop with XP_TOUCH set. Touches only write into the
//! existing seams: one-shot actions press the same keys the keyboard uses, and flight
//! input is merged into `Controls` after `read_controls` each frame.
//!
//! Layout (fractions of the screen; x of width, y of height): a floating movement stick on the
//! left, a floating turn stick on the right (yaw and pitch rates), and a climb slider beside the
//! left stick. Drag-to-aim on the right is an alternative, toggled on the pause screen.

use bevy::{
    input::{
        keyboard::{Key, KeyboardInput},
        touch::Touches,
    },
    prelude::*,
    text::FontSize,
    window::{AppLifecycle, PrimaryWindow, WindowFocused},
};
use std::f32::consts::{PI, TAU};

use crate::{
    GameState,
    audio::Siren,
    combat::{Arsenal, Weapon, countermeasures::Countermeasures},
    player::{Controls, Player, read_controls},
    tuning::FlightMode,
    ui::canvas::Canvas,
    update::UpdateBanner,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Btn {
    Pause,
    Resume,
    Restart,
    Aim,
    Scan,
    Fire,
    Lock,
    Dash,
    Weapon,
    Flare,
    Camera,
    Mode,
    Siren,
    Skip,
}

/// Button centres (x of width, y of height) and diameter as a fraction of width. The fire
/// group sits bottom-right, the menu keys along the top, and the sticks own the left and right.
const BUTTONS: [(Btn, f32, f32, f32); 14] = [
    (Btn::Fire, 0.685, 0.78, 0.10),
    (Btn::Scan, 0.675, 0.52, 0.065),
    (Btn::Lock, 0.76, 0.42, 0.07),
    (Btn::Dash, 0.775, 0.58, 0.070),
    (Btn::Flare, 0.875, 0.46, 0.062),
    (Btn::Weapon, 0.955, 0.50, 0.062),
    (Btn::Pause, 0.665, 0.085, 0.052),
    (Btn::Camera, 0.730, 0.085, 0.052),
    (Btn::Mode, 0.795, 0.085, 0.052),
    (Btn::Siren, 0.860, 0.085, 0.052),
    (Btn::Resume, 0.38, 0.70, 0.09),
    (Btn::Restart, 0.62, 0.70, 0.09),
    (Btn::Aim, 0.5, 0.82, 0.12),
    (Btn::Skip, 0.065, 0.30, 0.052),
];

/// Which stick a touch is driving: left moves the ship, right turns it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Left,
    Right,
}

/// Touches left of this fraction of width, not on a button, start the movement stick.
const STICK_SIDE: f32 = 0.45;
/// Touches right of this fraction of width start the turn stick (in stick mode).
const RIGHT_STICK_SIDE: f32 = 0.55;
/// Stick radius as a fraction of width, and where each ring rests when idle.
const STICK_RADIUS: f32 = 0.085;
const STICK_HOME: Vec2 = Vec2::new(0.13, 0.72);
const TURN_HOME: Vec2 = Vec2::new(0.83, 0.73);
/// Stick deflection inside this fraction of the radius is ignored; the rest is rescaled.
const STICK_DEAD: f32 = 0.15;
/// Response curve: deflection^STICK_CURVE, so small pushes are gentle and full throw is full.
const STICK_CURVE: f32 = 1.4;
/// Turn stick rates at full deflection, radians per second: yaw (unlimited) and pitch.
const TURN_RATE: f32 = 2.6;
const PITCH_RATE: f32 = 1.5;

/// Aim: radians of yaw per full screen width of drag; pitch runs at `PITCH_RATIO` of that.
const AIM_RAD_PER_WIDTH: f32 = 5.5;
const PITCH_RATIO: f32 = 0.7;

/// Climb slider: track centre, width and height (of width and of height), and its dead zone.
const SLIDER_X: f32 = 0.275;
const SLIDER_Y: f32 = 0.72;
const SLIDER_W: f32 = 0.055;
const SLIDER_H: f32 = 0.40;
const SLIDER_DEAD: f32 = 0.2;
/// Knob diameter as a fraction of width.
const SLIDER_KNOB: f32 = 0.065;

/// UI units of screen height on a phone; the HUD is designed in these.
const PHONE_HEIGHT: f32 = 560.0;

/// Buttons take touches slightly outside their drawn circle, nearest centre first.
const HIT_SLOP: f32 = 1.15;

const ICON: [u8; 4] = [150, 255, 200, 255];

pub struct TouchPlugin;

impl Plugin for TouchPlugin {
    fn build(&self, app: &mut App) {
        if !enabled() {
            return;
        }
        app.init_resource::<TouchState>()
            .add_systems(Startup, spawn_overlay)
            .add_systems(Update, (show_buttons, style_buttons, captions, draw_stick, fit_ui, apply_touch.after(read_controls).before(crate::Flight::Simulate)))
            .add_systems(PreUpdate, touch_input.after(bevy::input::InputSystems));
    }
}

/// Whether the phone layout and touch controls are in use.
pub fn enabled() -> bool {
    cfg!(target_os = "android") || std::env::var_os("XP_TOUCH").is_some()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    /// Floating stick, anchored where the thumb landed.
    Stick(Side, Vec2),
    /// Relative aim drag (drag-aim mode only).
    Look,
    Slider,
    Button(Btn),
}

/// A touch that has claimed a role. `at` is where it was last seen, so each frame's drag is
/// the difference from that, not Bevy's `Touch::delta`, which repeats on frames without input.
#[derive(Clone, Copy)]
struct Held {
    id: u64,
    role: Role,
    at: Vec2,
}

/// This frame's touch intent, merged into `Controls` by `apply_touch`.
#[derive(Default)]
struct TouchFrame {
    stick: Vec2,
    turn: Vec2,
    climb: f32,
    look: Vec2,
    fire: bool,
    fire_released: bool,
    scan: bool,
    dash: bool,
    cycle: bool,
}

#[derive(Resource, Default)]
pub(crate) struct TouchState {
    held: Vec<Held>,
    frame: TouchFrame,
    /// The climb knob as drawn: follows the thumb, then eases back to centre on release.
    knob: f32,
    /// Right side aims by drag instead of the turn stick. Toggled on the pause screen.
    aim_drag: bool,
}

#[derive(Component)]
struct TouchButton(Btn);

#[derive(Component)]
struct TouchCaption(Btn);

#[derive(Component)]
struct SliderCaption;

/// Stick ring and knob for each side, and the climb slider's knob, which only moves in the slider.
#[derive(Component, Clone, Copy)]
enum Part {
    Ring(Side),
    Knob(Side),
    SliderKnob,
}

/// Parts shown only while flying.
#[derive(Component)]
struct FlightOnly;

fn shown(btn: Btn, state: GameState, tutorial: bool) -> bool {
    match btn {
        Btn::Resume | Btn::Restart | Btn::Aim => state == GameState::Paused,
        Btn::Skip => tutorial && matches!(state, GameState::Playing | GameState::Paused),
        _ => state == GameState::Playing,
    }
}

/// The visible button under `pos` (logical window pixels), nearest centre first.
fn button_at(pos: Vec2, screen: Vec2, state: GameState, tutorial: bool) -> Option<Btn> {
    BUTTONS
        .iter()
        .filter(|&&(btn, ..)| shown(btn, state, tutorial))
        .map(|&(btn, x, y, d)| (btn, (pos - vec2(x * screen.x, y * screen.y)).length() / (d * screen.x / 2.0)))
        .filter(|&(_, reach)| reach <= HIT_SLOP)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(btn, _)| btn)
}

/// The climb slider takes touches in a column around it, so a thumb can grab it loosely.
fn on_slider(pos: Vec2, screen: Vec2) -> bool {
    (pos.x - SLIDER_X * screen.x).abs() <= 0.045 * screen.x && (pos.y - SLIDER_Y * screen.y).abs() <= SLIDER_H * screen.y * 0.6
}

/// Stick deflection in -1..1 from the anchor, `radius` pixels to full deflection, with a scaled
/// radial dead zone and a response curve. Dragging up on screen gives +y (forward), right gives +x.
pub fn stick_axes(origin: Vec2, pos: Vec2, radius: f32) -> Vec2 {
    let d = (pos - origin) / radius;
    let len = d.length();
    if len <= STICK_DEAD {
        return Vec2::ZERO;
    }
    let mag = ((len - STICK_DEAD) / (1.0 - STICK_DEAD)).min(1.0).powf(STICK_CURVE);
    let dir = d / len;
    Vec2::new(dir.x, -dir.y) * mag
}

/// Climb from the finger's height on the slider: +1 at the top of the track, -1 at the bottom,
/// zero inside the dead zone at the centre.
pub fn climb_value(pos_y: f32, screen_h: f32) -> f32 {
    let v = ((SLIDER_Y * screen_h - pos_y) / (SLIDER_H * screen_h / 2.0)).clamp(-1.0, 1.0);
    let a = v.abs();
    if a <= SLIDER_DEAD { 0.0 } else { v.signum() * (a - SLIDER_DEAD) / (1.0 - SLIDER_DEAD) }
}

/// Look change for a finger drag of `delta` pixels. Same signs as the mouse look.
pub fn aim(delta: Vec2, screen_w: f32) -> Vec2 {
    let k = AIM_RAD_PER_WIDTH / screen_w;
    vec2(delta.x * k, delta.y * k * PITCH_RATIO)
}

/// Look change for one frame of the turn stick. Stick up is nose up, which is negative look.y.
pub fn turn_look(turn: Vec2, dt: f32) -> Vec2 {
    vec2(turn.x * TURN_RATE * dt, -turn.y * PITCH_RATE * dt)
}

fn has_stick(held: &[Held], side: Side) -> bool {
    held.iter().any(|h| matches!(h.role, Role::Stick(s, _) if s == side))
}

fn touch_input(
    mut touches: ResMut<Touches>,
    window: Single<&Window, With<PrimaryWindow>>,
    state: Res<State<GameState>>,
    mut keyboard: MessageReader<KeyboardInput>,
    mut focus: MessageReader<WindowFocused>,
    mut lifecycle: MessageReader<AppLifecycle>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut touch: ResMut<TouchState>,
    update_banner: Query<(), With<UpdateBanner>>,
    tutorial: Res<crate::tutorial::Tutorial>,
) {
    let screen = Vec2::new(window.width(), window.height());
    let state = *state.get();
    let mut frame = TouchFrame::default();

    // Losing focus or suspend can drop the release events, which would leave touches stuck.
    // The bitwise OR reads both readers every frame.
    let lost = focus.read().any(|e| !e.focused)
        | lifecycle.read().any(|e| matches!(e, AppLifecycle::WillSuspend | AppLifecycle::Suspended));
    if lost {
        touches.reset_all();
        touch.held.clear();
    }

    // Android Back pauses in flight (and resumes when paused), as Escape does on the keyboard.
    let back = keyboard
        .read()
        .any(|e| e.state.is_pressed() && matches!(e.logical_key, Key::BrowserBack | Key::GoBack));
    if back && matches!(state, GameState::Playing | GameState::Paused) {
        press(&mut keys, KeyCode::Escape);
    }

    // Any tap on a menu or end screen confirms, as Enter does. On the title screen the left
    // half starts the tutorial (T) and the right half goes straight to mission 1 (Enter).
    if matches!(state, GameState::Menu | GameState::Briefing | GameState::MissionComplete | GameState::GameOver)
        // The bottom strip belongs to the update banner while one is up.
        && let Some(tap) = touches.iter_just_pressed().map(|t| t.position()).find(|p| update_banner.is_empty() || p.y < screen.y * 0.75)
    {
        let tutorial_half = state == GameState::Menu && tap.x < screen.x * 0.5;
        press(&mut keys, if tutorial_half { KeyCode::KeyT } else { KeyCode::Enter });
    }

    release(&mut touch, &mut frame, |id| touches.just_released(id) || touches.just_canceled(id));

    for t in touches.iter_just_pressed() {
        let pos = t.position();
        // Ids are reused by the OS: a role left under this id belongs to a finger that is gone.
        touch.held.retain(|h| h.id != t.id());
        let flying = state == GameState::Playing;
        let role = match button_at(pos, screen, state, tutorial.active) {
            Some(btn) => Role::Button(btn),
            None if !flying => continue,
            // One finger each: a resting palm must not override the thumb already there.
            None if on_slider(pos, screen) && !touch.held.iter().any(|h| h.role == Role::Slider) => Role::Slider,
            None if pos.x < screen.x * STICK_SIDE && !has_stick(&touch.held, Side::Left) => Role::Stick(Side::Left, pos),
            None if touch.aim_drag => Role::Look,
            None if pos.x >= screen.x * RIGHT_STICK_SIDE && !has_stick(&touch.held, Side::Right) => Role::Stick(Side::Right, pos),
            None => continue,
        };
        touch.held.push(Held { id: t.id(), role, at: pos });
        if let Role::Button(btn) = role {
            match btn {
                Btn::Pause | Btn::Resume => press(&mut keys, KeyCode::Escape),
                Btn::Restart => press(&mut keys, KeyCode::KeyR),
                Btn::Flare => press(&mut keys, KeyCode::KeyX),
                Btn::Camera => press(&mut keys, KeyCode::KeyC),
                Btn::Mode => press(&mut keys, KeyCode::KeyV),
                Btn::Lock => press(&mut keys, KeyCode::KeyT),
                Btn::Siren => press(&mut keys, KeyCode::KeyN),
                Btn::Skip => press(&mut keys, KeyCode::Tab),
                Btn::Aim => touch.aim_drag = !touch.aim_drag,
                Btn::Dash => frame.dash = true,
                Btn::Weapon => frame.cycle = true,
                // Set on landing too, so a tap shorter than a frame still shoots.
                Btn::Fire => frame.fire = true,
                Btn::Scan => frame.scan = true,
            }
        }
    }

    for t in touches.iter() {
        let Some(h) = touch.held.iter_mut().find(|h| h.id == t.id()) else { continue };
        let pos = t.position();
        let delta = pos - h.at;
        h.at = pos;
        match h.role {
            Role::Stick(side, origin) => {
                let axes = stick_axes(origin, pos, screen.x * STICK_RADIUS);
                match side {
                    Side::Left => frame.stick = axes,
                    Side::Right => frame.turn = axes,
                }
            }
            Role::Slider => frame.climb = climb_value(pos.y, screen.y),
            Role::Look => frame.look += aim(delta, screen.x),
            Role::Button(btn) => {
                // Fire and scan can also be dragged to aim while held.
                if matches!(btn, Btn::Fire | Btn::Scan) {
                    frame.look += aim(delta, screen.x);
                }
                frame.fire |= btn == Btn::Fire;
                frame.scan |= btn == Btn::Scan;
            }
        }
    }

    // A tap that began and ended within one frame is no longer pressed.
    release(&mut touch, &mut frame, |id| touches.get_pressed(id).is_none());
    touch.frame = frame;
}

/// Drops the held touches whose id is `gone`, noting a lifted fire button.
fn release(touch: &mut TouchState, frame: &mut TouchFrame, gone: impl Fn(u64) -> bool) {
    touch.held.retain(|h| {
        let lifted = gone(h.id);
        frame.fire_released |= lifted && h.role == Role::Button(Btn::Fire);
        !lifted
    });
}

/// Presses and releases in one frame: `just_pressed` survives until the next frame's input clear.
fn press(keys: &mut ButtonInput<KeyCode>, key: KeyCode) {
    keys.press(key);
    keys.release(key);
}

pub(crate) fn apply_touch(touch: Res<TouchState>, time: Res<Time>, mut controls: ResMut<Controls>) {
    let f = &touch.frame;
    controls.thrust = (controls.thrust + vec3(f.stick.x, f.climb, f.stick.y)).clamp(Vec3::splat(-1.0), Vec3::splat(1.0));
    controls.look += f.look + turn_look(f.turn, time.delta_secs());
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

/// A stick's ring centre and knob position (pixels): the anchor and the thumb, or home when idle.
fn stick_pose(touch: &TouchState, side: Side, screen: Vec2) -> (Vec2, Vec2) {
    let home = (if side == Side::Left { STICK_HOME } else { TURN_HOME }) * screen;
    let (origin, finger) = touch
        .held
        .iter()
        .find_map(|h| match h.role {
            Role::Stick(s, origin) if s == side => Some((origin, h.at)),
            _ => None,
        })
        .unwrap_or((home, home));
    (origin, origin + (finger - origin).clamp_length_max(screen.x * STICK_RADIUS))
}

fn draw_stick(
    state: Res<State<GameState>>,
    time: Res<Time>,
    window: Single<&Window, With<PrimaryWindow>>,
    mut touch: ResMut<TouchState>,
    mut parts: Query<(&Part, &mut Node)>,
    mut visible: Query<&mut Visibility, With<FlightOnly>>,
) {
    let screen = Vec2::new(window.width(), window.height());
    // Indexed by `Side as usize`: left, then right.
    let poses = [Side::Left, Side::Right].map(|side| stick_pose(&touch, side, screen));

    let slider_held = touch.held.iter().any(|h| h.role == Role::Slider);
    touch.knob = if slider_held { touch.frame.climb } else { touch.knob * (-time.delta_secs() * 12.0).exp() };

    for (part, mut node) in &mut parts {
        match *part {
            Part::Ring(side) | Part::Knob(side) => {
                let (origin, knob) = poses[side as usize];
                let at = if matches!(part, Part::Knob(_)) { knob } else { origin } / screen;
                (node.left, node.top) = (percent(at.x * 100.0), percent(at.y * 100.0));
            }
            Part::SliderKnob => node.top = percent((0.5 - touch.knob * 0.5) * 100.0),
        }
    }
    let want = if *state.get() == GameState::Playing { Visibility::Inherited } else { Visibility::Hidden };
    for mut visibility in &mut visible {
        if *visibility != want {
            *visibility = want;
        }
    }
}

/// Draws one button's icon into a square canvas, centred a little above the caption.
fn draw_icon(c: &mut Canvas, btn: Btn) {
    let m = vec2(24.0, 16.0);
    let at = |angle: f32, r: f32| m + Vec2::from_angle(angle) * r;
    match btn {
        Btn::Fire => {
            c.arc(m, Vec2::splat(11.0), 0.0, TAU, ICON);
            c.disc(m, 2.0, ICON);
            for a in [0.0, PI / 2.0, PI, 3.0 * PI / 2.0] {
                c.line(at(a, 6.0), at(a, 14.0), ICON);
            }
        }
        Btn::Scan => {
            c.arc(m, Vec2::splat(11.0), PI, TAU, ICON);
            c.arc(m, Vec2::splat(6.0), PI, TAU, ICON);
            c.line(m, at(-PI * 0.3, 11.0), ICON);
            c.disc(m, 1.5, ICON);
        }
        Btn::Dash => {
            for dx in [-6.0, 2.0] {
                c.line(m + vec2(dx, -7.0), m + vec2(dx + 6.0, 0.0), ICON);
                c.line(m + vec2(dx + 6.0, 0.0), m + vec2(dx, 7.0), ICON);
            }
        }
        Btn::Flare => {
            for i in 0..8 {
                let a = i as f32 * TAU / 8.0;
                c.line(at(a, 5.0), at(a, 12.0), ICON);
            }
            c.disc(m, 2.0, ICON);
        }
        Btn::Weapon => {
            // A missile on its side: body, nose, fins.
            for dx in [-3.0, 3.0] {
                c.line(m + vec2(dx, -4.0), m + vec2(dx, 8.0), ICON);
                c.line(m + vec2(dx, -4.0), m + vec2(0.0, -11.0), ICON);
                c.line(m + vec2(dx, 3.0), m + vec2(dx.signum() * 8.0, 9.0), ICON);
            }
            c.line(m + vec2(-3.0, 8.0), m + vec2(3.0, 8.0), ICON);
        }
        Btn::Pause => {
            c.rect(m + vec2(-6.0, -8.0), m + vec2(-2.0, 8.0), ICON);
            c.rect(m + vec2(2.0, -8.0), m + vec2(6.0, 8.0), ICON);
        }
        Btn::Camera => {
            let (a, b) = (m + vec2(-12.0, -6.0), m + vec2(12.0, 8.0));
            c.line(a, vec2(b.x, a.y), ICON);
            c.line(vec2(b.x, a.y), b, ICON);
            c.line(b, vec2(a.x, b.y), ICON);
            c.line(vec2(a.x, b.y), a, ICON);
            c.line(m + vec2(-5.0, -6.0), m + vec2(-3.0, -9.0), ICON);
            c.line(m + vec2(-3.0, -9.0), m + vec2(3.0, -9.0), ICON);
            c.line(m + vec2(3.0, -9.0), m + vec2(5.0, -6.0), ICON);
            c.arc(m + vec2(0.0, 1.0), Vec2::splat(4.0), 0.0, TAU, ICON);
        }
        Btn::Mode => {
            c.arc(m + vec2(-5.0, 0.0), Vec2::splat(7.0), 0.0, TAU, ICON);
            c.arc(m + vec2(5.0, 0.0), Vec2::splat(7.0), 0.0, TAU, ICON);
        }
        Btn::Skip => {
            // Two chevrons pointing right and a bar at the end.
            for dx in [-7.0, 0.0] {
                c.line(m + vec2(dx - 4.0, -7.0), m + vec2(dx + 3.0, 0.0), ICON);
                c.line(m + vec2(dx + 3.0, 0.0), m + vec2(dx - 4.0, 7.0), ICON);
            }
            c.line(m + vec2(8.0, -7.0), m + vec2(8.0, 7.0), ICON);
        }
        Btn::Lock => {
            // Target brackets around a centre dot.
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = m + vec2(sx * 10.0, sy * 10.0);
                c.line(corner, corner + vec2(-sx * 5.0, 0.0), ICON);
                c.line(corner, corner + vec2(0.0, -sy * 5.0), ICON);
            }
            c.disc(m, 2.0, ICON);
        }
        Btn::Siren => {
            // A beacon dome on a base, with two waves above it.
            c.arc(m + vec2(0.0, 4.0), Vec2::splat(8.0), PI, TAU, ICON);
            c.line(m + vec2(-9.0, 4.0), m + vec2(9.0, 4.0), ICON);
            c.arc(m + vec2(0.0, 4.0), Vec2::splat(13.0), PI * 1.2, PI * 1.8, ICON);
            c.arc(m + vec2(0.0, 4.0), Vec2::splat(18.0), PI * 1.25, PI * 1.75, ICON);
        }
        Btn::Aim => {
            // A stick in its gate: a ring with the knob pushed to one side.
            c.arc(m, Vec2::splat(11.0), 0.0, TAU, ICON);
            c.disc(m + vec2(4.0, -4.0), 3.0, ICON);
        }
        Btn::Resume => {
            // Filled play triangle: lines between points on two edges sweep the whole shape.
            let (a, b, t) = (m + vec2(-5.0, -8.0), m + vec2(-5.0, 8.0), m + vec2(8.0, 0.0));
            for i in 0..=16 {
                let f = i as f32 / 16.0;
                c.line(a.lerp(b, f), a.lerp(t, f), ICON);
            }
        }
        Btn::Restart => {
            let (from, to) = (PI * 0.2, PI * 1.6);
            c.arc(m, Vec2::splat(10.0), from, to, ICON);
            let tip = at(to, 10.0);
            c.line(tip, tip + vec2(4.0, 1.0), ICON);
            c.line(tip, tip + vec2(-1.0, 4.0), ICON);
        }
    }
}

fn caption(btn: Btn, ship: &Player, arsenal: &Arsenal, counter: &Countermeasures, flight: &FlightMode, siren: &Siren, aim_drag: bool) -> String {
    let ready = |left: f32| if left > 0.0 { format!("{left:.1}s") } else { "READY".into() };
    match btn {
        Btn::Fire => "FIRE".into(),
        Btn::Scan => "SCAN".into(),
        Btn::Lock => "LOCK".into(),
        Btn::Skip => "SKIP".into(),
        Btn::Pause => "PAUSE".into(),
        Btn::Camera => "CAM".into(),
        Btn::Resume => "RESUME".into(),
        Btn::Restart => "RESTART".into(),
        Btn::Aim => (if aim_drag { "AIM: DRAG" } else { "AIM: STICKS" }).into(),
        Btn::Siren => (if siren.on { "SIREN ON" } else { "SIREN OFF" }).into(),
        Btn::Dash => ready(ship.boost_cooldown),
        Btn::Flare => ready(counter.flare_cooldown),
        Btn::Weapon => {
            let short = match arsenal.selected {
                Weapon::Plasma => "PLS",
                Weapon::Rockets => "RKT",
                Weapon::Missiles => "IR",
                Weapon::Emp => "EMP",
            };
            if arsenal.selected == Weapon::Plasma && arsenal.overheated {
                format!("{short} HOT")
            } else {
                format!("{short} {:.0}%", arsenal.charge(arsenal.selected) * 100.0)
            }
        }
        Btn::Mode => (if flight.decoupled { "DECOUPLED" } else { "COUPLED" }).into(),
    }
}

/// Live captions: cooldowns, the current weapon and its charge, flight mode and altitude.
fn captions(
    ship: Query<(&Transform, &Player)>,
    arsenal: Res<Arsenal>,
    counter: Res<Countermeasures>,
    flight: Res<FlightMode>,
    siren: Res<Siren>,
    touch: Res<TouchState>,
    mut buttons: Query<(&TouchCaption, &mut Text)>,
    mut slider: Query<&mut Text, (With<SliderCaption>, Without<TouchCaption>)>,
) {
    let Ok((transform, player)) = ship.single() else { return };
    for (TouchCaption(btn), mut text) in &mut buttons {
        let value = caption(*btn, player, &arsenal, &counter, &flight, &siren, touch.aim_drag);
        if text.0 != value {
            text.0 = value;
        }
    }
    let altitude = format!("ALT {:.0}M", transform.translation.y);
    for mut text in &mut slider {
        if text.0 != altitude {
            text.0 = altitude.clone();
        }
    }
}

/// Brightens and slightly shrinks a button while a thumb is on it.
fn style_buttons(
    touch: Res<TouchState>,
    mut buttons: Query<(&TouchButton, &mut BackgroundColor, &mut BorderColor, &mut UiTransform, &mut ImageNode)>,
) {
    for (TouchButton(btn), mut fill, mut edge, mut transform, mut icon) in &mut buttons {
        let held = touch.held.iter().any(|h| h.role == Role::Button(*btn));
        let (base, alpha, edge_alpha, scale, tint) = if held {
            ((0.16, 0.42, 0.3), 0.85, 1.0, 0.92, 1.0)
        } else {
            ((0.05, 0.12, 0.1), 0.45, 0.7, 1.0, 0.75)
        };
        fill.0 = Color::srgba(base.0, base.1, base.2, alpha);
        *edge = BorderColor::all(Color::srgba(0.3, 1.0, 0.7, edge_alpha));
        transform.scale = Vec2::splat(scale);
        icon.color = Color::srgba(1.0, 1.0, 1.0, tint);
    }
}

fn spawn_overlay(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    commands
        .spawn(Node { position_type: PositionType::Absolute, width: percent(100), height: percent(100), ..default() })
        .with_children(|root| {
            // Each stick's ring, then its knob.
            for side in [Side::Left, Side::Right] {
                let home = if side == Side::Left { STICK_HOME } else { TURN_HOME };
                for (part, size) in [(Part::Ring(side), STICK_RADIUS * 2.0), (Part::Knob(side), 0.06)] {
                    root.spawn((
                        part,
                        FlightOnly,
                        Visibility::Hidden,
                        disc(home, size),
                        BackgroundColor(Color::srgba(0.3, 1.0, 0.7, if matches!(part, Part::Knob(_)) { 0.35 } else { 0.08 })),
                        BorderColor::all(Color::srgba(0.3, 1.0, 0.7, 0.5)),
                    ));
                }
            }

            for (btn, cx, cy, side) in BUTTONS {
                let mut icon = Canvas::new(&mut images, 48, 48, 2);
                draw_icon(&mut icon, btn);
                icon.upload(&mut images);
                root.spawn((
                    TouchButton(btn),
                    Visibility::Hidden,
                    disc(Vec2::new(cx, cy), side),
                    ImageNode::new(icon.image.clone()),
                    BackgroundColor(Color::srgba(0.05, 0.12, 0.1, 0.45)),
                    BorderColor::all(Color::srgba(0.3, 1.0, 0.7, 0.7)),
                    UiTransform::default(),
                ))
                .with_child((
                    TouchCaption(btn),
                    Text::default(),
                    TextFont { font_size: FontSize::Px(9.0), ..default() },
                    TextColor(Color::srgb(0.6, 1.0, 0.85)),
                    TextLayout::justify(Justify::Center),
                    Node { position_type: PositionType::Absolute, bottom: percent(12), width: percent(100), ..default() },
                ));
            }

            // Climb slider: a track with a centre notch, a knob, and the altitude above it.
            root.spawn((
                FlightOnly,
                Visibility::Hidden,
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(SLIDER_X * 100.0),
                    top: percent(SLIDER_Y * 100.0),
                    margin: UiRect { left: vw(-SLIDER_W * 50.0), top: vh(-SLIDER_H * 50.0), ..default() },
                    width: vw(SLIDER_W * 100.0),
                    height: vh(SLIDER_H * 100.0),
                    border: UiRect::all(px(2)),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.08, 0.06, 0.45)),
                BorderColor::all(Color::srgba(0.3, 1.0, 0.7, 0.6)),
            ))
            .with_children(|track| {
                track.spawn((
                    Node { position_type: PositionType::Absolute, top: percent(50), width: percent(100), height: px(2), ..default() },
                    BackgroundColor(Color::srgba(0.3, 1.0, 0.7, 0.5)),
                ));
                track.spawn((
                    Part::SliderKnob,
                    Node {
                        position_type: PositionType::Absolute,
                        left: percent(50),
                        top: percent(50),
                        margin: UiRect { left: vw(-SLIDER_KNOB * 50.0), top: vw(-SLIDER_KNOB * 50.0), ..default() },
                        width: vw(SLIDER_KNOB * 100.0),
                        height: vw(SLIDER_KNOB * 100.0),
                        border: UiRect::all(px(2)),
                        border_radius: BorderRadius::MAX,
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.3, 1.0, 0.7, 0.35)),
                    BorderColor::all(Color::srgba(0.3, 1.0, 0.7, 0.8)),
                ));
                track.spawn((
                    SliderCaption,
                    Text::default(),
                    TextFont { font_size: FontSize::Px(10.0), ..default() },
                    TextColor(Color::srgb(0.6, 1.0, 0.85)),
                    TextLayout::justify(Justify::Center),
                    Node {
                        position_type: PositionType::Absolute,
                        bottom: percent(100),
                        left: percent(-100),
                        width: percent(300),
                        margin: UiRect::bottom(px(4)),
                        ..default()
                    },
                ));
            });
        });
}

fn show_buttons(state: Res<State<GameState>>, tutorial: Res<crate::tutorial::Tutorial>, mut buttons: Query<(&TouchButton, &mut Visibility)>) {
    for (button, mut visibility) in &mut buttons {
        let want = if shown(button.0, *state.get(), tutorial.active) { Visibility::Visible } else { Visibility::Hidden };
        if *visibility != want {
            *visibility = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The phone's logical size, 20:9.
    const PHONE: Vec2 = Vec2::new(955.0, 450.0);

    #[test]
    fn stick_has_a_dead_zone_and_a_curve() {
        let origin = Vec2::new(100.0, 300.0);
        // Inside the 15% dead zone nothing moves, so a resting thumb is still.
        assert_eq!(stick_axes(origin, origin + Vec2::new(0.1 * 50.0, 0.0), 50.0), Vec2::ZERO);
        // Full throw is unit length, and beyond it clamps; dragging up is forward (+y).
        assert!((stick_axes(origin, origin + Vec2::new(0.0, -50.0), 50.0).y - 1.0).abs() < 1e-5);
        assert!((stick_axes(origin, origin + Vec2::new(500.0, 0.0), 50.0).x - 1.0).abs() < 1e-5);
        // Halfway through the live band the curve gives 0.5^1.4, not 0.5.
        let half = origin + Vec2::new(0.575 * 50.0, 0.0);
        assert!((stick_axes(origin, half, 50.0).x - 0.5f32.powf(1.4)).abs() < 1e-4);
    }

    #[test]
    fn aim_is_resolution_independent() {
        // A full-width drag is 5.5 rad of yaw; pitch is 0.7 of that, and the signs match the mouse.
        assert!((aim(Vec2::new(800.0, 0.0), 800.0).x - AIM_RAD_PER_WIDTH).abs() < 1e-5);
        assert!((aim(Vec2::new(0.0, 400.0), 800.0).y - AIM_RAD_PER_WIDTH * PITCH_RATIO / 2.0).abs() < 1e-5);
        assert_eq!(aim(Vec2::ZERO, 800.0), Vec2::ZERO);
    }

    #[test]
    fn slider_maps_height_to_climb_with_a_dead_zone() {
        let centre = SLIDER_Y * PHONE.y;
        assert_eq!(climb_value(centre, PHONE.y), 0.0);
        // Inside the 20% dead zone, still zero.
        assert_eq!(climb_value(centre - 0.1 * SLIDER_H * PHONE.y / 2.0, PHONE.y), 0.0);
        // Top of the track is full climb, bottom full dive, and the live band is rescaled.
        assert!((climb_value(centre - SLIDER_H * PHONE.y / 2.0, PHONE.y) - 1.0).abs() < 1e-5);
        assert!((climb_value(centre + SLIDER_H * PHONE.y / 2.0, PHONE.y) + 1.0).abs() < 1e-5);
        let halfway = centre - SLIDER_H * PHONE.y / 4.0;
        assert!((climb_value(halfway, PHONE.y) - (0.5 - SLIDER_DEAD) / (1.0 - SLIDER_DEAD)).abs() < 1e-5);
    }

    #[test]
    fn buttons_hit_in_their_circle_only() {
        let fire = vec2(0.685 * PHONE.x, 0.78 * PHONE.y);
        assert_eq!(button_at(fire, PHONE, GameState::Playing, false), Some(Btn::Fire));
        assert_eq!(button_at(fire, PHONE, GameState::Paused, false), None);
        // The corner of the bounding square is outside the circle.
        let r = 0.10 * PHONE.x / 2.0;
        assert_eq!(button_at(fire + Vec2::splat(r * 0.95), PHONE, GameState::Playing, false), None);
        assert_eq!(button_at(vec2(10.0, 10.0), PHONE, GameState::Playing, false), None);
        assert_eq!(button_at(vec2(0.38 * PHONE.x, 0.70 * PHONE.y), PHONE, GameState::Paused, false), Some(Btn::Resume));
    }

    #[test]
    fn turn_stick_yaws_right_and_pitches_nose_up() {
        // Full right is positive look.x (turns right, as the mouse does), at 2.6 rad/s.
        assert!((turn_look(vec2(1.0, 0.0), 0.5).x - TURN_RATE * 0.5).abs() < 1e-5);
        // Stick up is negative look.y, which pitches the nose up.
        assert!((turn_look(vec2(0.0, 1.0), 0.1).y + PITCH_RATE * 0.1).abs() < 1e-5);
        assert_eq!(turn_look(Vec2::ZERO, 0.1), Vec2::ZERO);
    }

    #[test]
    fn no_two_buttons_overlap_on_a_phone() {
        let px_of = |&(_, x, y, d): &(Btn, f32, f32, f32)| (vec2(x * PHONE.x, y * PHONE.y), d * PHONE.x / 2.0);
        for (i, a) in BUTTONS.iter().enumerate() {
            for b in &BUTTONS[i + 1..] {
                if shown(a.0, GameState::Playing, true) == shown(b.0, GameState::Playing, true) {
                    let ((ca, ra), (cb, rb)) = (px_of(a), px_of(b));
                    assert!((ca - cb).length() > ra + rb, "{:?} overlaps {:?}", a.0, b.0);
                }
            }
        }
        // Neither stick's home lies under a flight button, and the turn stick's home is clear of them.
        for home in [STICK_HOME, TURN_HOME] {
            for &(btn, x, y, d) in BUTTONS.iter().filter(|b| shown(b.0, GameState::Playing, true)) {
                let centre = vec2(x * PHONE.x, y * PHONE.y);
                assert!((centre - home * PHONE).length() > d * PHONE.x / 2.0, "{btn:?} covers a stick home");
            }
        }
        // The climb slider track stays clear of every flight button.
        for &(btn, x, y, d) in BUTTONS.iter().filter(|b| shown(b.0, GameState::Playing, true)) {
            let centre = vec2(x * PHONE.x, y * PHONE.y);
            let radius = d * PHONE.x / 2.0;
            let nearest = vec2(centre.x.clamp(SLIDER_X * PHONE.x - SLIDER_W * PHONE.x / 2.0, SLIDER_X * PHONE.x + SLIDER_W * PHONE.x / 2.0), centre.y.clamp(SLIDER_Y * PHONE.y - SLIDER_H * PHONE.y / 2.0, SLIDER_Y * PHONE.y + SLIDER_H * PHONE.y / 2.0));
            assert!((centre - nearest).length() > radius, "{btn:?} touches the slider");
        }
    }
}
