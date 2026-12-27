//! The three-stage patrol: scan the convoy, defend the barricade, stop the carrier.

use bevy::prelude::*;

use crate::{
    Flight, GameState,
    ai::{self, Flee},
    audio::Sfx,
    combat::{self, Destroyed, Kind, Target, volatile},
    player::Player,
    tuning::GameplayTuning,
    world::{Rooftops, TUNNEL_Z},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Phase {
    #[default]
    Scan,
    Defend,
    Chase,
}

/// What the mission rules need to know about the world this frame.
#[derive(Default, Clone, Copy)]
pub struct Facts {
    pub trucks_scanned: u32,
    pub trucks_lost: u32,
    pub raiders_left: u32,
    pub police_alive: u32,
    pub carrier_stopped: bool,
    pub carrier_escaped: bool,
    pub player_dead: bool,
}

#[derive(PartialEq, Debug)]
pub enum Verdict {
    Stay,
    Advance(Phase),
    Win,
    Fail(&'static str),
}

pub fn judge(phase: Phase, facts: &Facts) -> Verdict {
    if facts.player_dead {
        return Verdict::Fail("HAVR-X DESTROYED");
    }
    match phase {
        Phase::Scan if facts.trucks_lost > 0 => Verdict::Fail("A MARKED TRUCK WAS DESTROYED BEFORE CLEARANCE"),
        Phase::Scan if facts.trucks_scanned >= 3 => Verdict::Advance(Phase::Defend),
        Phase::Defend if facts.police_alive == 0 => Verdict::Fail("THE BARRICADE WAS OVERRUN"),
        Phase::Defend if facts.raiders_left == 0 => Verdict::Advance(Phase::Chase),
        Phase::Chase if facts.carrier_stopped => Verdict::Win,
        Phase::Chase if facts.carrier_escaped => Verdict::Fail("THE CARRIER ESCAPED THROUGH THE SECTOR TUNNEL"),
        _ => Verdict::Stay,
    }
}

const WAVES: u32 = 2;
const PER_WAVE: u32 = 3;
const MAX_ESCALATIONS: u32 = 4;
/// Hard caps on escalation reinforcements. Hostiles also count towards `raiders_left`,
/// so an uncapped stream would stop the defence from ever ending.
const MAX_HOSTILE_REINFORCEMENTS: u32 = 4;
const MAX_ALLIES: u32 = 4;
/// Raiders alive at once, counting escalation ones.
const RAIDER_CAP: u32 = 6;
const CHATTER_EVERY: f32 = 7.0;
const CHATTER: [&str; 4] = [
    "DISPATCH: All units, keep the lanes clear. Civilians on the avenue.",
    "SECTOR: Traffic control has the tunnel under watch.",
    "PATROL: Contact count rising in the north canyon. Hold formation.",
    "DISPATCH: Medevac standing by at the barricade.",
];

#[derive(Resource, Default)]
pub struct Mission {
    pub phase: Phase,
    pub facts: Facts,
    pub wave: u32,
    pub failure: &'static str,
    pub elapsed: f32,
    pause: f32,
    /// Trucks destroyed after they were scanned still count as checked.
    cleared_lost: u32,
    /// Seconds of continuous combat in the defend and chase phases.
    pub combat: f32,
    /// Escalation steps taken in the current fight.
    escalations: u32,
    chatter: f32,
    chatter_line: usize,
    hostile_reinforced: u32,
    allies_sent: u32,
}

#[derive(Message)]
pub struct Radio(pub String);

/// Recent radio lines with the seconds each has left.
#[derive(Resource, Default)]
pub struct Feed(pub Vec<(String, f32)>);

pub struct MissionPlugin;

impl Plugin for MissionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Mission>()
            .init_resource::<Feed>()
            .add_message::<Radio>()
            .add_systems(OnEnter(GameState::Briefing), setup)
            .add_systems(Update, run.in_set(Flight::Camera).after(combat::projectiles))
            .add_systems(Update, radio);
    }
}

fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    rooftops: Res<Rooftops>,
    mut mission: ResMut<Mission>,
    mut feed: ResMut<Feed>,
) {
    *mission = Mission::default();
    feed.0.clear();
    ai::spawn_civilians(&mut commands, &mut meshes, &mut materials);
    ai::spawn_convoy(&mut commands, &assets);
    ai::spawn_barricade(&mut commands, &assets);
    ai::spawn_escorts(&mut commands, &assets, &mut meshes, &mut materials);
    ai::spawn_props(&mut commands, &mut meshes, &mut materials);
    volatile::spawn(&mut commands, &mut meshes, &mut materials, &rooftops);
}

#[allow(clippy::too_many_arguments)]
fn run(
    mut commands: Commands,
    time: Res<Time>,
    assets: Res<AssetServer>,
    mut mission: ResMut<Mission>,
    mut next: ResMut<NextState<GameState>>,
    tuning: Res<GameplayTuning>,
    player: Single<&Player>,
    targets: Query<(&Target, &Transform, Has<Flee>, Has<ai::Rail>)>,
    mut destroyed: MessageReader<Destroyed>,
    mut radio: MessageWriter<Radio>,
    mut sfx: MessageWriter<Sfx>,
) {
    if mission.elapsed == 0.0 && time.delta_secs() > 0.0 {
        let how = if crate::touch::enabled() { "hold SCAN" } else { "hold F" };
        radio.write(Radio(format!("DISPATCH: Havr-X, three marked trucks in the canyon. Scan them ({how}).")));
    }
    mission.elapsed += time.delta_secs();
    mission.pause = (mission.pause - time.delta_secs()).max(0.0);

    let mut facts = Facts {
        player_dead: player.hull <= 0.0,
        trucks_lost: mission.facts.trucks_lost,
        carrier_stopped: mission.facts.carrier_stopped,
        ..default()
    };
    for message in destroyed.read() {
        let line = match message.kind {
            Kind::Truck => {
                if message.scanned {
                    mission.cleared_lost += 1;
                } else {
                    facts.trucks_lost += 1;
                }
                "A marked truck is gone."
            }
            Kind::Carrier => {
                facts.carrier_stopped = true;
                "Carrier destroyed."
            }
            Kind::Police => "UNIT DOWN! We've lost a cruiser!",
            Kind::Civilian => "DISPATCH: Check your fire! That was a civilian.",
            Kind::Raider => "Raider splashed.",
            Kind::Prop => continue,
        };
        radio.write(Radio(line.into()));
    }
    let mut raiders = 0;
    let mut carrier_alive = false;
    facts.trucks_scanned = mission.cleared_lost;
    for (target, transform, carrier, patrol) in &targets {
        match target.kind {
            Kind::Truck if target.scanned => facts.trucks_scanned += 1,
            Kind::Police if !patrol => facts.police_alive += 1,
            Kind::Raider => raiders += 1,
            Kind::Carrier if carrier => {
                carrier_alive = true;
                facts.carrier_stopped |= target.emp_hits >= 2;
                facts.carrier_escaped = transform.translation.z < TUNNEL_Z;
            }
            _ => {}
        }
    }
    // Waves still to launch count as raiders left.
    facts.raiders_left = raiders + (WAVES - mission.wave.min(WAVES)) * PER_WAVE;
    mission.facts = facts;

    // A fight that drags on escalates: reinforcements, then radio chatter, all capped.
    // Defend counts the waves still to launch, so the timer runs between waves too.
    let fighting = match mission.phase {
        Phase::Defend => facts.raiders_left > 0,
        Phase::Chase => raiders > 0 || carrier_alive,
        Phase::Scan => false,
    };
    if fighting {
        mission.combat += time.delta_secs();
    } else {
        mission.combat = 0.0;
        mission.escalations = 0;
        mission.chatter = 0.0;
    }
    let due = tuning.escalation_time + mission.escalations as f32 * tuning.escalation_step;
    if fighting && mission.escalations < MAX_ESCALATIONS && mission.combat >= due {
        mission.escalations += 1;
        let hostile_turn = mission.escalations % 2 == 1;
        if hostile_turn && mission.hostile_reinforced < MAX_HOSTILE_REINFORCEMENTS && raiders < RAIDER_CAP {
            mission.hostile_reinforced += 2;
            let z = if mission.escalations == 1 { -170.0 } else { 190.0 };
            for i in 0..2 {
                let at = vec3((i as f32 - 0.5) * 30.0, 50.0, z);
                // Index 2 is a heavy, so one of each pair carries a missile.
                ai::spawn_raider(&mut commands, &assets, at, 2 + 2 * i, false);
            }
            radio.write(Radio("DISPATCH: Hostile reinforcements inbound on the sector grid.".into()));
            sfx.write(Sfx::Radio);
        } else if !hostile_turn && mission.allies_sent < MAX_ALLIES {
            for _ in 0..2 {
                ai::spawn_ally(&mut commands, &assets, mission.allies_sent);
                mission.allies_sent += 1;
            }
            radio.write(Radio("DISPATCH: Friendly cruisers inbound on the air lane.".into()));
            sfx.write(Sfx::Radio);
        }
    }
    if fighting && mission.escalations > 0 {
        mission.chatter -= time.delta_secs();
        if mission.chatter <= 0.0 {
            mission.chatter = CHATTER_EVERY;
            mission.chatter_line += 1;
            radio.write(Radio(CHATTER[mission.chatter_line % CHATTER.len()].into()));
        }
    }

    let launch = mission.phase == Phase::Defend && raiders == 0 && mission.wave < WAVES && mission.pause == 0.0;
    if launch {
        let z = if mission.wave == 0 { -170.0 } else { 190.0 };
        for i in 0..PER_WAVE {
            let at = vec3((i as f32 - 1.0) * 14.0, 55.0 + i as f32 * 6.0, z);
            ai::spawn_raider(&mut commands, &assets, at, i + mission.wave * PER_WAVE, i < 2);
        }
        mission.wave += 1;
        mission.pause = 3.0;
        radio.write(Radio(format!("CONTACT: raider wave {} inbound on the barricade.", mission.wave)));
        sfx.write(Sfx::Radio);
    }

    match judge(mission.phase, &facts) {
        Verdict::Stay => {}
        Verdict::Advance(phase) => {
            mission.phase = phase;
            mission.pause = 4.0;
            sfx.write(Sfx::Radio);
            match phase {
                Phase::Defend => {
                    radio.write(Radio("DISPATCH: Ambush! Raiders are hitting the ground barricade. Cover them.".into()));
                }
                Phase::Chase => {
                    ai::spawn_carrier(&mut commands, &assets);
                    for i in 0..2 {
                        let at = ai::CARRIER_START + vec3(if i == 0 { -16.0 } else { 16.0 }, 22.0, 0.0);
                        // Index 2 is a heavy: the second escort carries a missile.
                        ai::spawn_raider(&mut commands, &assets, at, i * 2, false);
                    }
                    radio.write(Radio("DISPATCH: Illegal carrier running for the sector tunnel. Destroy it, or EMP it twice.".into()));
                }
                Phase::Scan => {}
            }
        }
        Verdict::Win => next.set(GameState::MissionComplete),
        Verdict::Fail(reason) => {
            mission.failure = reason;
            next.set(GameState::GameOver);
        }
    }
}

fn radio(time: Res<Time<Real>>, mut messages: MessageReader<Radio>, mut feed: ResMut<Feed>) {
    for line in &mut feed.0 {
        line.1 -= time.delta_secs();
    }
    for Radio(text) in messages.read() {
        feed.0.push((text.clone(), 9.0));
    }
    feed.0.retain(|line| line.1 > 0.0);
    let extra = feed.0.len().saturating_sub(4);
    feed.0.drain(..extra);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts { police_alive: 5, raiders_left: 6, ..default() }
    }

    #[test]
    fn walks_through_all_three_stages_to_victory() {
        let mut f = facts();
        assert_eq!(judge(Phase::Scan, &f), Verdict::Stay);
        f.trucks_scanned = 3;
        assert_eq!(judge(Phase::Scan, &f), Verdict::Advance(Phase::Defend));
        f.raiders_left = 0;
        assert_eq!(judge(Phase::Defend, &f), Verdict::Advance(Phase::Chase));
        f.carrier_stopped = true;
        assert_eq!(judge(Phase::Chase, &f), Verdict::Win);
    }

    #[test]
    fn every_way_to_lose() {
        let f = Facts { carrier_escaped: true, ..facts() };
        assert!(matches!(judge(Phase::Chase, &f), Verdict::Fail(_)));
        let f = Facts { police_alive: 0, ..facts() };
        assert!(matches!(judge(Phase::Defend, &f), Verdict::Fail(_)));
        let f = Facts { trucks_lost: 1, ..facts() };
        assert!(matches!(judge(Phase::Scan, &f), Verdict::Fail(_)));
        let f = Facts { player_dead: true, ..facts() };
        assert!(matches!(judge(Phase::Chase, &f), Verdict::Fail(_)));
    }
}
