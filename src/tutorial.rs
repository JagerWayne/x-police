//! The flight tutorial: one step per control, each advancing only when the player does it.
//! Practice targets sit ahead of the ship; nothing can kill the pilot or run dry. Skipping, or
//! finishing, goes to mission 1's briefing with the practice world cleared.

use bevy::{
    prelude::*,
    text::FontSize,
};

use crate::ui::Overlay;
use crate::{
    Flight, GameState, MissionEntity,
    audio::Siren,
    combat::{Arsenal, Kind, Target, Weapon, countermeasures::Countermeasures},
    mission::{Feed, Mission},
    player::{Controls, Player, ViewState, read_controls},
    touch,
    tuning::FlightMode,
};

/// What the step rules can see this frame. `start` is the snapshot taken when the step began.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snap {
    pub state: GameState,
    pub thrust: Vec3,
    pub look: Vec2,
    pub boost_cooldown: f32,
    pub decoupled: bool,
    pub cockpit: bool,
    /// Target lock is on (T), and a contact is held.
    pub engaged: bool,
    pub tracked: bool,
    pub truck_scanned: bool,
    pub siren: bool,
    pub flare: f32,
    pub weapon: Weapon,
    pub heat: f32,
    pub rockets: u32,
    pub missiles: u32,
    pub emp: f32,
    pub f1: bool,
}

pub struct Step {
    pub pc: &'static str,
    pub touch: &'static str,
    /// Needs a key the phone does not have (photo mode, graphics): skipped on the phone.
    pub pc_only: bool,
    pub done: fn(&Snap, &Snap) -> bool,
}

/// Every control, in the order a pilot would meet them. Each is done when its effect shows.
pub const STEPS: &[Step] = &[
    Step { pc: "Hold W to fly forward.", touch: "Push the right stick up.", pc_only: false, done: |n, _| n.thrust.z > 0.5 },
    Step { pc: "Hold S to fly backwards.", touch: "Pull the right stick down.", pc_only: false, done: |n, _| n.thrust.z < -0.5 },
    Step { pc: "Hold A to strafe left.", touch: "Push the right stick left to strafe.", pc_only: false, done: |n, _| n.thrust.x < -0.5 },
    Step { pc: "Hold D to strafe right.", touch: "Push the right stick right to strafe.", pc_only: false, done: |n, _| n.thrust.x > 0.5 },
    Step { pc: "Hold SPACE or E to climb.", touch: "Push the left stick up to climb.", pc_only: false, done: |n, _| n.thrust.y > 0.5 },
    Step { pc: "Hold CTRL or Q to dive.", touch: "Pull the left stick down to descend.", pc_only: false, done: |n, _| n.thrust.y < -0.5 },
    Step { pc: "Move the mouse left or right to turn the nose.", touch: "Push the left stick left or right to turn.", pc_only: false, done: |n, _| n.look.x.abs() > 0.004 },
    Step { pc: "Move the mouse up or down to pitch the nose.", touch: "Hold FIRE and drag up or down to pitch the nose.", pc_only: false, done: |n, _| n.look.y.abs() > 0.004 },
    Step { pc: "Tap SHIFT to dash.", touch: "Tap DASH.", pc_only: false, done: |n, _| n.boost_cooldown > 0.0 },
    Step { pc: "Press V to switch to decoupled flight.", touch: "Tap MODE to switch to decoupled flight.", pc_only: false, done: |n, _| n.decoupled },
    Step { pc: "Press V again for coupled flight.", touch: "Tap MODE again for coupled flight.", pc_only: false, done: |n, _| !n.decoupled },
    Step { pc: "Press C to switch between cockpit and chase camera.", touch: "Tap CAM to switch the camera.", pc_only: false, done: |n, s| n.cockpit != s.cockpit },
    Step { pc: "Press ESC to pause.", touch: "Tap PAUSE.", pc_only: false, done: |n, _| n.state == GameState::Paused },
    Step { pc: "Press ESC to resume.", touch: "Tap RESUME.", pc_only: false, done: |n, _| n.state == GameState::Playing },
    Step { pc: "Press P for photo mode. The world freezes.", touch: "", pc_only: true, done: |n, _| n.state == GameState::Photo },
    Step { pc: "Press P again to return to flight.", touch: "", pc_only: true, done: |n, _| n.state == GameState::Playing },
    Step { pc: "Point the nose at the marked truck ahead and hold F (or right mouse) to scan it.", touch: "Aim at the marked truck ahead and hold SCAN.", pc_only: false, done: |n, _| n.truck_scanned },
    Step { pc: "Point at the drone ahead and press T to lock on.", touch: "Aim at the drone ahead and tap LOCK.", pc_only: false, done: |n, _| n.engaged && n.tracked },
    Step { pc: "Press T again to release the lock.", touch: "Tap LOCK again to release it.", pc_only: false, done: |n, _| !n.engaged },
    Step { pc: "Hold LEFT MOUSE to fire the plasma cannons. Watch the heat gauge.", touch: "Hold FIRE to shoot the plasma cannons.", pc_only: false, done: |n, _| n.heat > 0.0 },
    Step { pc: "Press 2 to select rockets.", touch: "Tap WPN until RKT shows.", pc_only: false, done: |n, _| n.weapon == Weapon::Rockets },
    Step { pc: "Hold LEFT MOUSE to fire rockets.", touch: "Hold FIRE to fire rockets.", pc_only: false, done: |n, s| n.rockets < s.rockets },
    Step { pc: "Press 3 to select IR missiles.", touch: "Tap WPN until IR shows.", pc_only: false, done: |n, _| n.weapon == Weapon::Missiles },
    Step { pc: "Hold LEFT MOUSE on the drone until the lock tone, then let go to launch.", touch: "Hold FIRE on the drone until the lock tone, then lift to launch.", pc_only: false, done: |n, s| n.missiles < s.missiles },
    Step { pc: "Press 4 to select the EMP.", touch: "Tap WPN until EMP shows.", pc_only: false, done: |n, _| n.weapon == Weapon::Emp },
    Step { pc: "Hold LEFT MOUSE to fire the EMP.", touch: "Hold FIRE to fire the EMP.", pc_only: false, done: |n, _| n.emp < 1.0 },
    Step { pc: "Press 1 to return to the plasma cannons.", touch: "Tap WPN until PLS shows.", pc_only: false, done: |n, _| n.weapon == Weapon::Plasma },
    Step { pc: "Press X to drop flares. They pull missiles away from the ship.", touch: "Tap FLARE.", pc_only: false, done: |n, _| n.flare > 0.0 },
    Step { pc: "Press N to switch the police siren on.", touch: "Tap SIREN.", pc_only: false, done: |n, s| n.siren != s.siren },
    Step { pc: "Press F1 for graphics settings.", touch: "", pc_only: true, done: |n, _| n.f1 },
];

/// Index of the first step at or after `i` this platform performs. Equal to `STEPS.len()` when none is left.
fn playable(mut i: usize, touch: bool) -> usize {
    while i < STEPS.len() && touch && STEPS[i].pc_only {
        i += 1;
    }
    i
}

#[derive(Resource, Default)]
pub struct Tutorial {
    pub active: bool,
    /// Done or skipped; the tutorial stays active until the briefing so mission rules never judge it.
    finished: bool,
    pub step: usize,
    start: Snap,
    /// The first frame of a run takes its baseline without judging a step.
    fresh: bool,
    /// Practice targets are placed once per run, on the first frame of flight.
    spawned: bool,
}

impl Tutorial {
    fn restart(&mut self, touch: bool) {
        self.step = playable(0, touch);
        self.fresh = true;
        self.spawned = false;
    }

    /// Judges the current step against `now`, moving on at most one step a frame.
    /// Returns true once every step is done.
    pub fn advance(&mut self, now: &Snap, touch: bool) -> bool {
        if self.fresh {
            self.fresh = false;
            self.start = *now;
            return false;
        }
        let Some(step) = STEPS.get(self.step) else { return true };
        if (step.done)(now, &self.start) {
            self.step = playable(self.step + 1, touch);
            self.start = *now;
        }
        self.step >= STEPS.len()
    }
}

/// Run condition for the tutorial's own systems.
pub fn running(tutorial: Res<Tutorial>, state: Res<State<GameState>>) -> bool {
    tutorial.active && matches!(state.get(), GameState::Playing | GameState::Paused | GameState::Photo)
}


/// Run condition: the tutorial is set up and this is its briefing.
fn briefing_run(tutorial: Res<Tutorial>, state: Res<State<GameState>>) -> bool {
    tutorial.active && *state.get() == GameState::Briefing
}

/// Practice targets: the marked truck to scan and the drone to lock and shoot. Tagged
/// `MissionEntity`, so restarting a sortie clears them.
#[derive(Component)]
pub(crate) struct Practice;

#[derive(Component)]
struct Prompt;

pub struct TutorialPlugin;

impl Plugin for TutorialPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tutorial>()
            .add_systems(Startup, spawn_prompt)
            .add_systems(Update, menu_choice.run_if(in_state(GameState::Menu)))
            .add_systems(OnEnter(GameState::Briefing), finish)
            .add_systems(Update, rewind.run_if(briefing_run))
            .add_systems(
                Update,
                progress
                    .run_if(running)
                    .after(read_controls)
                    .after(crate::touch::apply_touch)
                    .before(Flight::Simulate),
            )
            .add_systems(Update, prompt);
    }
}

/// T starts the tutorial from the menu; ENTER (or a tap on the right) skips to mission 1.
fn menu_choice(keys: Res<ButtonInput<KeyCode>>, mut tutorial: ResMut<Tutorial>, mut next: ResMut<NextState<GameState>>) {
    if keys.just_pressed(KeyCode::KeyT) {
        tutorial.active = true;
        next.set(GameState::Briefing);
    } else if keys.just_pressed(KeyCode::Enter) {
        tutorial.active = false;
    }
}

/// Leaves the tutorial, undoing what it switched on: the siren and the graphics panel.
fn finish(mut tutorial: ResMut<Tutorial>, mut siren: ResMut<Siren>, mut overlay: ResMut<Overlay>) {
    if tutorial.finished {
        tutorial.finished = false;
        tutorial.active = false;
        siren.on = false;
        overlay.open = false;
    }
}

/// In tutorial briefing: clears the mission world that the briefing's setup just spawned,
/// restarts the steps, and lets TAB skip straight to mission 1.
fn rewind(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut tutorial: ResMut<Tutorial>,
    mut next: ResMut<NextState<GameState>>,
    mut mission: ResMut<Mission>,
    mut feed: ResMut<Feed>,
    world: Query<Entity, (With<MissionEntity>, Without<Player>)>,
) {
    if keys.just_pressed(KeyCode::Tab) {
        tutorial.finished = true;
        // Re-enters briefing, so mission 1's setup runs on a clean world.
        next.set(GameState::Briefing);
        return;
    }
    for entity in &world {
        commands.entity(entity).despawn();
    }
    feed.0.clear();
    // Stops mission 1's opening radio line from playing over the tutorial.
    mission.elapsed = 1.0;
    tutorial.restart(touch::enabled());
}

fn spawn_practice(commands: &mut Commands, meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, ship: &Transform) {
    let forward = *ship.forward();
    let ahead = ship.translation + forward * 70.0;
    let block = |color: Color| StandardMaterial { base_color: color, ..default() };
    commands.spawn((
        Practice,
        MissionEntity,
        // Huge hit points: shots only ever count as hits, so the scan truck is never lost.
        Target::new(Kind::Truck, 1.0e6, 0.0, 4.0),
        Mesh3d(meshes.add(Cuboid::new(6.0, 4.0, 12.0))),
        MeshMaterial3d(materials.add(block(Color::srgb(0.9, 0.6, 0.1)))),
        Transform::from_translation(ahead - Vec3::Y * 8.0).with_rotation(ship.rotation),
        Visibility::default(),
    ));
    commands.spawn((
        Practice,
        MissionEntity,
        Target::new(Kind::Raider, 1.0e6, 0.0, 3.0),
        Mesh3d(meshes.add(Cuboid::new(4.0, 2.0, 4.0))),
        MeshMaterial3d(materials.add(block(Color::srgb(1.0, 0.2, 0.3)))),
        Transform::from_translation(ahead + forward * 25.0 + Vec3::Y * 6.0),
        Visibility::default(),
    ));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn progress(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    state: Res<State<GameState>>,
    mut next: ResMut<NextState<GameState>>,
    keys: Res<ButtonInput<KeyCode>>,
    controls: Res<Controls>,
    mut arsenal: ResMut<Arsenal>,
    counter: Res<Countermeasures>,
    mode: Res<FlightMode>,
    view: Res<ViewState>,
    siren: Res<Siren>,
    mut tutorial: ResMut<Tutorial>,
    mut ship: Query<(&Transform, &mut Player)>,
    mut targets: Query<(&Target, &mut Transform), (With<Practice>, Without<Player>)>,
) {
    let Ok((transform, mut player)) = ship.single_mut() else { return };
    if *state.get() == GameState::Playing && !tutorial.spawned {
        tutorial.spawned = true;
        spawn_practice(&mut commands, &mut meshes, &mut materials, transform);
    }
    let snap = Snap {
        state: *state.get(),
        thrust: controls.thrust,
        look: controls.look,
        boost_cooldown: player.boost_cooldown,
        decoupled: mode.decoupled,
        cockpit: view.cockpit,
        engaged: arsenal.engaged,
        tracked: arsenal.tracked.is_some(),
        truck_scanned: targets.iter().any(|(t, _)| t.kind == Kind::Truck && t.scanned),
        siren: siren.on,
        flare: counter.flare_cooldown,
        weapon: arsenal.selected,
        heat: arsenal.heat,
        rockets: arsenal.rockets,
        missiles: arsenal.missiles,
        emp: arsenal.emp,
        f1: keys.just_pressed(KeyCode::F1),
    };
    let step = tutorial.step;
    if keys.just_pressed(KeyCode::Tab) || tutorial.advance(&snap, touch::enabled()) {
        tutorial.finished = true;
        next.set(GameState::Briefing);
        return;
    }
    // A new step, or a target left far behind: both come back onto the avenue ahead of the nose.
    let side = if transform.forward().z > 0.0 { 1.0 } else { -1.0 };
    for (target, mut at) in &mut targets {
        if step != tutorial.step || at.translation.distance(transform.translation) > 120.0 {
            let (ahead, lift) = if target.kind == Kind::Truck { (70.0, -8.0) } else { (95.0, 6.0) };
            let z = (transform.translation.z + side * ahead).clamp(-220.0, 220.0);
            at.translation = vec3(0.0, (transform.translation.y + lift).max(3.0), z);
        }
    }
    // Practice never strands the pilot: no death, and ammo and heat are topped up after this
    // frame's reading (so a shot is still seen on the next frame).
    player.hull = 100.0;
    player.shield = 100.0;
    arsenal.heat = arsenal.heat.min(0.5);
    arsenal.overheated = false;
    let full = Arsenal::default();
    if arsenal.rockets == 0 {
        arsenal.rockets = full.rockets;
    }
    if arsenal.missiles == 0 {
        arsenal.missiles = full.missiles;
    }
}

fn spawn_prompt(mut commands: Commands) {
    commands.spawn((
        Prompt,
        Text::default(),
        TextFont { font_size: FontSize::Px(16.0), ..default() },
        TextColor(Color::srgb(0.6, 1.0, 0.85)),
        TextLayout::justify(Justify::Center),
        Node { position_type: PositionType::Absolute, top: percent(22), width: percent(100), ..default() },
        Visibility::Hidden,
    ));
}

/// The current step's instruction, in the wording for this platform, with the skip key.
fn prompt(
    state: Res<State<GameState>>,
    tutorial: Res<Tutorial>,
    mut prompts: Query<(&mut Text, &mut Visibility), With<Prompt>>,
) {
    let show = tutorial.active && matches!(state.get(), GameState::Playing | GameState::Paused | GameState::Photo);
    let touch = touch::enabled();
    let body = match STEPS.get(tutorial.step) {
        Some(step) if show => {
            let total = STEPS.iter().filter(|s| !(touch && s.pc_only)).count();
            let done = (0..tutorial.step).filter(|&i| !(touch && STEPS[i].pc_only)).count();
            let wording = if touch { step.touch } else { step.pc };
            let skip = if touch { "Tap SKIP to leave the tutorial" } else { "TAB skips the tutorial" };
            format!("TUTORIAL {}/{total}\n{wording}\n{skip}", done + 1)
        }
        _ => String::new(),
    };
    for (mut text, mut visibility) in &mut prompts {
        if text.0 != body {
            text.0 = body.clone();
        }
        let want = if show { Visibility::Visible } else { Visibility::Hidden };
        if *visibility != want {
            *visibility = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The snapshot the game would show at the start of a fresh flight.
    fn idle() -> Snap {
        Snap {
            state: GameState::Playing,
            cockpit: true,
            weapon: Weapon::Plasma,
            rockets: 48,
            missiles: 12,
            emp: 1.0,
            ..default()
        }
    }

    /// What a pilot does for step `i`, applied to `s`. Indexes follow `STEPS`.
    fn perform(i: usize, s: &mut Snap, start: &Snap) {
        match i {
            0 => s.thrust.z = 1.0,
            1 => s.thrust.z = -1.0,
            2 => s.thrust.x = -1.0,
            3 => s.thrust.x = 1.0,
            4 => s.thrust.y = 1.0,
            5 => s.thrust.y = -1.0,
            6 => s.look.x = 0.1,
            7 => s.look.y = 0.1,
            8 => s.boost_cooldown = 2.0,
            9 => s.decoupled = true,
            10 => s.decoupled = false,
            11 => s.cockpit = !start.cockpit,
            12 => s.state = GameState::Paused,
            13 => s.state = GameState::Playing,
            14 => s.state = GameState::Photo,
            15 => s.state = GameState::Playing,
            16 => s.truck_scanned = true,
            17 => (s.engaged, s.tracked) = (true, true),
            18 => (s.engaged, s.tracked) = (false, false),
            19 => s.heat = 0.1,
            20 => s.weapon = Weapon::Rockets,
            21 => s.rockets = start.rockets - 1,
            22 => s.weapon = Weapon::Missiles,
            23 => s.missiles = start.missiles - 1,
            24 => s.weapon = Weapon::Emp,
            25 => s.emp = start.emp - 0.5,
            26 => s.weapon = Weapon::Plasma,
            27 => s.flare = 5.0,
            28 => s.siren = !start.siren,
            29 => s.f1 = true,
            _ => unreachable!("no scripted action for step {i}"),
        }
    }

    /// Feeds the game a player who does every step, in order, for one platform.
    fn run_to_end(touch: bool) -> usize {
        let mut tutorial = Tutorial { active: true, ..default() };
        tutorial.restart(touch);
        let mut now = idle();
        tutorial.advance(&now, touch);
        let mut performed = 0;
        while tutorial.step < STEPS.len() {
            let start = tutorial.start;
            let i = tutorial.step;
            perform(i, &mut now, &start);
            let before = tutorial.step;
            tutorial.advance(&now, touch);
            assert!(tutorial.step > before, "step {i} did not advance");
            performed += 1;
        }
        assert!(tutorial.advance(&now, touch), "finished once every step is done");
        performed
    }

    #[test]
    fn every_step_can_be_done_on_pc_and_phone() {
        // Phone runs one step fewer per photo/F1 step: the pc-only ones are skipped there.
        let pc_only = STEPS.iter().filter(|s| s.pc_only).count();
        assert_eq!(run_to_end(false), STEPS.len());
        assert_eq!(run_to_end(true), STEPS.len() - pc_only);
    }

    #[test]
    fn phone_skips_pc_only_steps() {
        // Photo in and out are steps 14 and 15; the pilot moves on to the scan at 16.
        assert_eq!(playable(14, false), 14);
        assert_eq!(playable(14, true), 16);
        // F1 is the last step and pc only, so a phone run ends at the end of the list.
        assert_eq!(playable(29, true), STEPS.len());
    }

    #[test]
    fn a_step_waits_for_its_own_control() {
        let mut tutorial = Tutorial { active: true, ..default() };
        tutorial.restart(false);
        let idle = idle();
        tutorial.advance(&idle, false);
        // Idle, and the wrong direction, do not advance the forward step.
        assert!(!tutorial.advance(&Snap { thrust: Vec3::NEG_Z, ..idle }, false));
        assert_eq!(tutorial.step, 0);
        // Forward does, once.
        tutorial.advance(&Snap { thrust: Vec3::Z, ..idle }, false);
        assert_eq!(tutorial.step, 1);
    }

    #[test]
    fn a_step_judges_change_from_where_it_started() {
        let mut tutorial = Tutorial { active: true, ..default() };
        tutorial.restart(false);
        let mut now = idle();
        tutorial.advance(&now, false);
        // The rockets fire step begins with 47 rockets; only a drop below that passes it.
        tutorial.step = 21;
        tutorial.start = Snap { rockets: 47, ..idle() };
        now.rockets = 47;
        tutorial.advance(&now, false);
        assert_eq!(tutorial.step, 21, "no shot yet");
        now.rockets = 46;
        tutorial.advance(&now, false);
        assert_eq!(tutorial.step, 22);
    }
}
