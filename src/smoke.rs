//! Unattended check: set `XP_SMOKE=<folder>` to fly a scripted tour, save
//! screenshots there, report the frame rate and exit.

use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, save_to_disk},
};

use crate::{
    Flight, GameState,
    ai,
    combat::{Arsenal, Kind, Target, Weapon, fx::{Boom, Dying}},
    tuning::PlayerHit,
    mission::{Mission, Phase},
    player::{Controls, Player, ViewState},
};

#[derive(Resource)]
pub struct Smoke {
    pub active: bool,
    folder: String,
    frames: u32,
    window_start: f32,
    window_frames: u32,
    since: f32,
    /// Unforced soak (`XP_SOAK=<folder>`): no scripted phases, state logged every 10 s.
    pub soak: bool,
    soak_stage: u8,
    soak_next: f32,
}

pub struct SmokePlugin;

impl Plugin for SmokePlugin {
    fn build(&self, app: &mut App) {
        let folder = std::env::var("XP_SMOKE").unwrap_or_default();
        let soak = std::env::var_os("XP_SOAK").is_some();
        app.insert_resource(Smoke { active: !folder.is_empty(), folder, frames: 0, window_start: 0.0, window_frames: 0, since: 0.0, soak, soak_stage: 0, soak_next: 10.0 })
            .add_systems(Update, soak_run.run_if(|s: Res<Smoke>| s.soak || s.active))
            .add_systems(
                Update,
                fake_input.after(Flight::Input).before(Flight::Simulate).run_if(|s: Res<Smoke>| s.active),
            )
            // After input collection, so the scripted key press is seen this frame.
            .add_systems(PreUpdate, tour.after(bevy::input::InputSystems).run_if(|s: Res<Smoke>| s.active))
            .add_systems(PreUpdate, drills.after(bevy::input::InputSystems).run_if(|s: Res<Smoke>| s.active));
    }
}

/// Seconds since launch at which each screenshot is taken.
const SHOTS: [(f32, &str); 24] = [
    (5.0, "01_menu"),
    (6.6, "02_briefing"),
    (8.4, "03_paused"),
    (10.0, "04_cockpit"),
    (11.8, "05a_drive"),
    (12.6, "05b_brake"),
    (13.8, "05_chase"),
    (17.0, "06_scan"),
    (23.0, "07_raiders"),
    (26.5, "08_missile"),
    (27.05, "09a_blast_50ms"),
    (27.3, "09_explosion"),
    (28.0, "09b_blast_1s"),
    (28.3, "10_emp"),
    (33.0, "11_carrier"),
    (37.0, "12_settings"),
    (40.0, "13_complete"),
    (46.0, "14_gameover"),
    (50.0, "15_restarted"),
    (51.5, "16_flight_decoupled"),
    (52.8, "17_flare_out"),
    (53.6, "18_hit_arc_right"),
    (57.2, "19_low_health"),
    (59.0, "20_rocket_trail"),
];

fn crossed(now: f32, before: f32, at: f32) -> bool {
    before < at && now >= at
}

#[allow(clippy::too_many_arguments)]
fn tour(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut smoke: ResMut<Smoke>,
    state: Res<State<GameState>>,
    mut next: ResMut<NextState<GameState>>,
    mut view: ResMut<ViewState>,
    mut mission: ResMut<Mission>,
    targets: Query<(Entity, &Target)>,
    ship: Query<&Transform, With<Player>>,
    assets: Res<AssetServer>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut booms: MessageWriter<Boom>,
    mut hits: MessageWriter<PlayerHit>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = time.elapsed_secs();
    let before = smoke.since;
    smoke.since = now;
    smoke.frames += 1;
    smoke.window_frames += 1;
    if now - smoke.window_start >= 2.0 {
        let fps = smoke.window_frames as f32 / (now - smoke.window_start);
        info!("smoke fps {fps:.0} in {:?} at {now:.0}s", state.get());
        smoke.window_start = now;
        smoke.window_frames = 0;
    }
    let at = |moment: f32| crossed(now, before, moment);
    for (moment, name) in SHOTS {
        if at(moment) {
            let path = format!("{}/{name}.png", smoke.folder);
            info!("smoke {name}: state {:?}, {:.0} fps average", state.get(), smoke.frames as f32 / now);
            commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path));
        }
    }
    for (moment, to) in [
        (6.0, GameState::Briefing),
        (7.0, GameState::Playing),
        (8.0, GameState::Paused),
        (8.7, GameState::Playing),
        (41.0, GameState::Briefing),
        (42.0, GameState::Playing),
        (47.0, GameState::Briefing),
        (48.0, GameState::Playing),
    ] {
        if at(moment) {
            next.set(to);
        }
    }
    if at(11.0) {
        view.cockpit = false;
    }
    // Force the later stages so each gets looked at.
    if at(18.0) {
        for (entity, target) in &targets {
            let mut target = target.clone();
            target.scanned = true;
            commands.entity(entity).insert(target);
        }
    }
    if at(27.0)
        && let Ok(ship) = ship.single()
    {
        booms.write(Boom::blast(ship.translation + *ship.forward() * 45.0 + Vec3::Y * 8.0, 7.0));
    }
    if at(29.0) {
        mission.phase = Phase::Chase;
        ai::spawn_carrier(&mut commands, &assets);
        for (entity, target) in &targets {
            if target.kind == Kind::Raider {
                commands.entity(entity).insert(Dying);
            }
        }
    }
    if at(35.0) || at(37.5) {
        keys.release(KeyCode::F1);
        keys.press(KeyCode::F1);
    }
    if at(38.0) {
        for (entity, target) in &targets {
            if target.kind == Kind::Carrier {
                let mut target = target.clone();
                target.emp_hits = 2;
                commands.entity(entity).insert(target);
            }
        }
    }
    // Photo mode in cockpit view: P in, shoot, P out; the cockpit must stay hidden, then return.
    if at(10.2) || at(10.9) {
        keys.release(KeyCode::KeyP);
        keys.press(KeyCode::KeyP);
    }
    if at(10.6) {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(format!("{}/04b_photo.png", smoke.folder)));
    }
    // Flight assist V, flares X, a hit from the right (arc on the right), low health, rockets.
    if at(51.2) {
        keys.press(KeyCode::KeyV);
    }
    if at(52.5) {
        keys.press(KeyCode::KeyX);
    }
    if at(53.4)
        && let Ok(ship) = ship.single()
    {
        hits.write(PlayerHit { from: ship.translation + *ship.right() * 40.0 });
    }
    // Tutorial: back to the title screen, T starts it, ENTER launches; a shot once it is running.
    if at(68.2) {
        next.set(GameState::Menu);
    }
    if at(68.6) {
        keys.press(KeyCode::KeyT);
    }
    if at(70.0) {
        keys.press(KeyCode::Enter);
    }
    if at(72.0) {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(format!("{}/21_tutorial.png", smoke.folder)));
    }
    if at(75.0) {
        exit.write(AppExit::Success);
    }
}

fn fake_input(
    smoke: Res<Smoke>,
    mut controls: ResMut<Controls>,
    mut arsenal: ResMut<Arsenal>,
    mut ship: Query<&mut Player>,
    targets: Query<(Entity, &Target)>,
    mission: Res<crate::mission::Mission>,
    trucks: Query<(&Transform, &Target)>,
    eye: Query<&Transform, With<Player>>,
    mut released: Local<bool>,
    mut scan_log: Local<f32>,
) {
    let now = smoke.since;
    // Aim the nose at the nearest unscanned marked truck, so the scan has a truck to take.
    if (13.9..18.2).contains(&now)
        && let Ok(eye) = eye.single()
        && let Some((truck, _)) = trucks
            .iter()
            .filter(|(_, t)| t.kind == Kind::Truck && !t.scanned)
            .map(|(tr, t)| (tr.translation, t))
            .min_by(|a, b| a.0.distance(eye.translation).total_cmp(&b.0.distance(eye.translation)))
            .map(|(p, t)| (p, t))
    {
        let d = truck - eye.translation;
        for mut player in &mut ship {
            player.yaw = (-d.x).atan2(-d.z);
            player.pitch = d.y.atan2(d.xz().length());
        }
    }
    // Scan check: what the reticle is on, and whether the scan completes.
    if (13.9..18.2).contains(&now) && now >= *scan_log {
        *scan_log = now + 0.5;
        let focus = arsenal.focus.and_then(|e| targets.get(e).ok()).map(|(_, t)| format!("{:?} scanned={}", t.kind, t.scanned));
        info!("smoke scan t={now:.1} focus={focus:?} scanning={:?} progress={:.2} trucks_scanned={}", arsenal.scanning.is_some(), arsenal.scan, mission.facts.trucks_scanned);
    }
    for mut player in &mut ship {
        // Invulnerable, except for the stretch that checks the defeat screen.
        player.hull = if (44.0..47.0).contains(&now) { 0.0 } else if (56.0..58.5).contains(&now) || (66.0..67.6).contains(&now) { 20.0 } else { 100.0 };
    }
    controls.look = Vec2::ZERO;
    controls.thrust = match now {
        9.0..12.0 => Vec3::Z * 0.8,
        12.0..12.8 => Vec3::NEG_Z,
        _ => Vec3::ZERO,
    };
    controls.scan = (14.0..18.0).contains(&now);
    controls.fire = (19.0..26.0).contains(&now) || (28.0..28.2).contains(&now) || (58.0..58.2).contains(&now);
    if (50.5..68.0).contains(&now) {
        arsenal.heat = arsenal.heat.max(0.9);
    }
    if (57.5..59.5).contains(&now) {
        arsenal.selected = Weapon::Rockets;
    }
    controls.fire_released = false;
    if (19.0..23.5).contains(&now) {
        arsenal.selected = if now < 21.0 { Weapon::Plasma } else { Weapon::Rockets };
    } else if (23.5..27.5).contains(&now) {
        arsenal.selected = Weapon::Missiles;
    } else if (28.0..29.0).contains(&now) {
        arsenal.selected = Weapon::Emp;
    }
    // Release one missile with a completed lock on any hostile.
    if now >= 26.0 && !*released {
        *released = true;
        if let Some((entity, _)) = targets.iter().find(|(_, t)| t.kind == Kind::Raider) {
            arsenal.lock = Some((entity, 2.0));
            controls.fire = false;
            controls.fire_released = true;
        }
        info!("smoke missile release: {} left before launch", arsenal.missiles);
    }
    if (26.4..26.45).contains(&now) {
        info!("smoke missiles after launch: {}", arsenal.missiles);
    }
}

/// Unforced soak: only menu and briefing are driven, the hull is held full and nothing is
/// forced. Logs the barricade, the marked trucks and how many lane cars are queued.
#[allow(clippy::too_many_arguments)]
fn soak_run(
    time: Res<Time<Real>>,
    state: Res<State<GameState>>,
    mut next: ResMut<NextState<GameState>>,
    mission: Res<Mission>,
    mut smoke: ResMut<Smoke>,
    mut ship: Query<&mut Player>,
    cruisers: Query<(&Transform, &Target), (Without<ai::Rail>, With<Target>)>,
    rails: Query<(&Transform, &Target, &ai::Rail)>,
    mut exit: MessageWriter<AppExit>,
) {
    let now = time.elapsed_secs();
    // The scripted tour drives its own states; only the soak drives them here.
    if smoke.soak && smoke.soak_stage == 0 && now >= 6.0 {
        smoke.soak_stage = 1;
        next.set(GameState::Briefing);
    }
    if smoke.soak && smoke.soak_stage == 1 && now >= 7.0 {
        smoke.soak_stage = 2;
        next.set(GameState::Playing);
    }
    if smoke.soak {
        for mut player in &mut ship {
            player.hull = 100.0;
        }
    }
    if now >= smoke.soak_next {
        smoke.soak_next += 10.0;
        let barricade: Vec<String> = cruisers
            .iter()
            .filter(|(_, t)| t.kind == Kind::Police)
            .map(|(tr, t)| format!("({:.1},{:.1},{:.1}) hp{:.0}", tr.translation.x, tr.translation.y, tr.translation.z, t.hp))
            .collect();
        info!("soak t={now:.0} state={:?} phase={:?} unrailed_police={} [{}]", state.get(), mission.phase, barricade.len(), barricade.join(" "));
        for (tr, t, rail) in rails.iter().filter(|(_, t, _)| t.kind == Kind::Truck) {
            info!("soak truck hp{:.0} at ({:.1},{:.1},{:.1}) distance {:.1} current {:.2} disabled {:.1}", t.hp, tr.translation.x, tr.translation.y, tr.translation.z, rail.distance(), rail.current(), t.disabled);
        }
        let all = rails.iter().count();
        let stalled = rails.iter().filter(|(_, _, r)| r.current() < 0.5).count();
        info!("soak rails stalled {stalled}/{all}");
    }
    if smoke.soak && now >= 200.0 {
        exit.write(AppExit::Success);
    }
}

/// Item 5 checks, run in the scripted tour only: a tank chain, traffic panic and the
/// low-hull distortion. Each step logs its evidence.
#[allow(clippy::too_many_arguments)]
fn drills(
    mut commands: Commands,
    time: Res<Time<Real>>,
    smoke: Res<Smoke>,
    assets: Res<AssetServer>,
    mut tanks: Query<(Entity, &Transform, &mut Target), With<crate::combat::volatile::Volatile>>,
    raiders: Query<(&Transform, &Target), (With<ai::Raider>, Without<crate::combat::volatile::Volatile>)>,
    civilians: Query<(&Transform, &Target, &ai::Rail), (Without<Player>, Without<crate::combat::volatile::Volatile>)>,
    ship: Query<(&Transform, &Player)>,
    mut booms: MessageWriter<Boom>,
    mut hits: MessageWriter<PlayerHit>,
    mut tank_at: Local<Option<Vec3>>,
    mut last: Local<f32>,
) {
    let now = time.elapsed_secs();
    let before = *last;
    *last = now;
    let at = |moment: f32| crossed(now, before, moment);
    let Ok((ship_tf, _)) = ship.single() else { return };
    if at(60.0) {
        let tanks_alive = tanks.iter().count();
        // Tank next to a raider: a raider spawned 6 m off a fuel tank.
        if let Some((_, tf, _)) = tanks.iter().next() {
            let spot = tf.translation;
            *tank_at = Some(spot);
            ai::spawn_raider(&mut commands, &assets, spot + Vec3::X * 6.0, 0, false);
            info!("drill chain: {tanks_alive} volatiles, raider placed 6 m from a tank at {spot:.1?}");
        } else {
            info!("drill chain: no volatile tank in this mission");
        }
    }
    if at(60.15) {
        if let Some(spot) = *tank_at {
            let near = |tr: &Transform| tr.translation.distance(spot) < 12.0;
            let hp: Vec<String> = raiders.iter().filter(|(tr, _)| near(tr)).map(|(_, t)| format!("{:.0}", t.hp)).collect();
            info!("drill chain before: raiders near tank hp [{}]", hp.join(" "));
            // Kill the tank through normal damage, the same path a shot takes.
            if let Some((entity, _, mut target)) = tanks.iter_mut().min_by(|a, b| a.1.translation.distance(spot).total_cmp(&b.1.translation.distance(spot))) {
                let dies = target.damage(1.0e4);
                commands.entity(entity).insert(crate::combat::fx::Dying);
                info!("drill chain: tank destroyed={dies}");
            }
        }
    }
    if at(60.5) || at(60.9) || at(61.3) {
        if let Some(spot) = *tank_at {
            let near = |tr: &Transform| tr.translation.distance(spot) < 12.0;
            let hp: Vec<String> = raiders.iter().filter(|(tr, _)| near(tr)).map(|(_, t)| format!("{:.0}", t.hp)).collect();
            let tanks_alive = tanks.iter().count();
            info!("drill chain after: raiders near tank hp [{}], volatiles alive {tanks_alive}", hp.join(" "));
        }
    }
    // Panic: a blast beside traffic. Count panicking civilians before and after.
    if at(64.0) {
        let panicking = civilians.iter().filter(|(_, _, r)| r.panic > 0.0).count();
        let nearest = civilians.iter().min_by(|a, b| a.0.translation.distance(ship_tf.translation).total_cmp(&b.0.translation.distance(ship_tf.translation)));
        if let Some((tf, _, _)) = nearest {
            let blast_at = tf.translation + Vec3::Y * 1.0 + Vec3::X * 6.0;
            booms.write(Boom::blast(blast_at, 4.0));
            info!("drill panic: blast 6 m from traffic at {:.1?}; panicking before {panicking}", blast_at);
        }
    }
    if at(65.0) {
        let panicking = civilians.iter().filter(|(_, _, r)| r.panic > 0.0).count();
        info!("drill panic after 1 s: panicking {panicking} of {} civilians", civilians.iter().filter(|(_, t, _)| t.kind == Kind::Civilian).count());
    }
    // Distortion: hull is 20 (under 30) from 66 s; shoot the chromatic fringe 50 ms after a hit.
    if at(66.5) {
        hits.write(PlayerHit { from: ship_tf.translation + *ship_tf.right() * 40.0 });
        info!("drill distortion: hit written at hull 20");
    }
    if at(66.55) {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(format!("{}/21_distortion_50ms.png", smoke.folder)));
    }
}
