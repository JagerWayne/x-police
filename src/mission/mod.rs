//! Scripted sorties: each mission is an ordered list of stages (scan, defend, chase) read from
//! `assets/missions.json`. See `data` for the schema and its checks.

use bevy::prelude::*;
use serde::Deserialize;

use crate::{
    Flight, GameState,
    ai::{self, Flee},
    audio::Sfx,
    combat::{self, Destroyed, Kind, Target, volatile},
    player::Player,
    tuning::GameplayTuning,
    world::{Rooftops, TUNNEL_Z},
};

pub mod data;

use data::{MissionDef, Stage};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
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

#[derive(PartialEq, Debug, Clone, Copy)]
pub enum Failure {
    PlayerDead,
    TruckLost,
    Overrun,
    Escaped,
}

#[derive(PartialEq, Debug)]
pub enum Verdict {
    Stay,
    /// The stage's goal is met; the caller moves on or wins.
    Advance,
    Fail(Failure),
}

pub fn judge(stage: &Stage, facts: &Facts) -> Verdict {
    if facts.player_dead {
        return Verdict::Fail(Failure::PlayerDead);
    }
    match stage.kind {
        Phase::Scan if facts.trucks_lost > 0 => Verdict::Fail(Failure::TruckLost),
        Phase::Scan if facts.trucks_scanned >= stage.trucks_needed => Verdict::Advance,
        Phase::Defend if facts.police_alive == 0 => Verdict::Fail(Failure::Overrun),
        Phase::Defend if facts.raiders_left == 0 => Verdict::Advance,
        Phase::Chase if facts.carrier_stopped => Verdict::Advance,
        Phase::Chase if facts.carrier_escaped => Verdict::Fail(Failure::Escaped),
        _ => Verdict::Stay,
    }
}

/// The missions in order, read once at startup.
#[derive(Resource)]
pub struct Campaign {
    pub missions: Vec<MissionDef>,
}

impl Campaign {
    /// `assets/missions.json` beside the game on desktop if it parses and checks; otherwise the built-in copy.
    pub fn load() -> Self {
        #[cfg(not(target_os = "android"))]
        {
            let path = std::path::Path::new(&crate::asset_dir()).join("missions.json");
            if let Ok(text) = std::fs::read_to_string(&path) {
                match data::parse(&text) {
                    Ok(missions) => return Self { missions },
                    Err(e) => error!("{} is not a usable mission script, using the built-in one: {e}", path.display()),
                }
            }
        }
        Self { missions: data::embedded() }
    }
}

#[derive(Resource, Default)]
pub struct Mission {
    /// Index into `Campaign::missions`. Kept across setup, so a retry replays the same sortie.
    pub index: usize,
    /// Set by a win: the next setup moves on to the following sortie.
    pub won: bool,
    /// Index into the mission's stages.
    pub stage: usize,
    /// Kind of the current stage.
    pub phase: Phase,
    pub facts: Facts,
    pub wave: u32,
    pub failure: String,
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

impl Mission {
    pub fn def<'a>(&self, campaign: &'a Campaign) -> &'a MissionDef {
        &campaign.missions[self.index]
    }

    pub fn stage_def<'a>(&self, campaign: &'a Campaign) -> Option<&'a Stage> {
        self.def(campaign).stages.get(self.stage)
    }

    /// Weather scale of the current stage, before the user's setting.
    pub fn weather(&self, campaign: &Campaign) -> f32 {
        self.stage_def(campaign).map_or(1.0, |stage| stage.weather)
    }

    /// HUD objective with the stage's placeholders filled in.
    pub fn objective(&self, campaign: &Campaign, facts: &Facts, tunnel: f32) -> String {
        let def = self.def(campaign);
        let Some(stage) = def.stages.get(self.stage) else { return String::new() };
        stage
            .objective
            .replace("{number}", &(self.stage + 1).to_string())
            .replace("{stages}", &def.stages.len().to_string())
            .replace("{scanned}", &facts.trucks_scanned.to_string())
            .replace("{needed}", &stage.trucks_needed.to_string())
            .replace("{units}", &facts.police_alive.to_string())
            .replace("{raiders}", &facts.raiders_left.to_string())
            .replace("{tunnel}", &format!("{tunnel:.0}"))
    }

    /// Result screen. After a win `index` already points at the next sortie.
    pub fn complete_text(&self, campaign: &Campaign, phone: bool) -> String {
        let def = self.def(campaign);
        let next = &campaign.missions[(self.index + 1) % campaign.missions.len()];
        def.complete.get(phone).replace("{seconds}", &format!("{:.0}", self.elapsed)).replace("{next}", &next.title)
    }
}

#[derive(Message)]
pub struct Radio(pub String);

/// Recent radio lines with the seconds each has left.
#[derive(Resource, Default)]
pub struct Feed(pub Vec<(String, f32)>);

pub struct MissionPlugin;

impl Plugin for MissionPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Campaign::load())
            .init_resource::<Mission>()
            .init_resource::<Feed>()
            .add_message::<Radio>()
            .add_systems(OnEnter(GameState::Briefing), setup)
            .add_systems(Update, run.in_set(Flight::Camera).after(combat::projectiles).run_if(not(crate::tutorial::running)))
            .add_systems(Update, radio);
    }
}

fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    rooftops: Res<Rooftops>,
    campaign: Res<Campaign>,
    mut mission: ResMut<Mission>,
    mut feed: ResMut<Feed>,
) {
    // A retry keeps the index; after a win the campaign moves on to the next sortie.
    let index = if mission.won { (mission.index + 1) % campaign.missions.len() } else { mission.index };
    *mission = Mission { index, ..default() };
    feed.0.clear();
    let def = mission.def(&campaign);
    mission.phase = def.stages[0].kind;
    ai::spawn_civilians(&mut commands, &mut meshes, &mut materials, def.spawns.civilians);
    ai::spawn_convoy(&mut commands, &assets, &def.trucks);
    ai::spawn_barricade(&mut commands, &assets, def.spawns.barricade, def.spawns.barricade_patrols);
    ai::spawn_escorts(&mut commands, &assets, &mut meshes, &mut materials, &def.spawns);
    ai::spawn_props(&mut commands, &mut meshes, &mut materials, def.spawns.crates);
    volatile::spawn(&mut commands, &mut meshes, &mut materials, &rooftops);
}

#[allow(clippy::too_many_arguments)]
fn run(
    mut commands: Commands,
    time: Res<Time>,
    assets: Res<AssetServer>,
    campaign: Res<Campaign>,
    mut mission: ResMut<Mission>,
    mut next: ResMut<NextState<GameState>>,
    tuning: Res<GameplayTuning>,
    player: Single<&Player>,
    targets: Query<(&Target, &Transform, Has<Flee>, Has<ai::Rail>)>,
    mut destroyed: MessageReader<Destroyed>,
    mut radio: MessageWriter<Radio>,
    mut sfx: MessageWriter<Sfx>,
) {
    let touch = crate::touch::enabled();
    let def = mission.def(&campaign);
    // The smoke tour sets `phase` directly; keep the stage index on the first stage of that kind.
    if def.stages[mission.stage].kind != mission.phase
        && let Some(index) = def.stages.iter().position(|s| s.kind == mission.phase)
    {
        mission.stage = index;
    }
    let esc = &def.escalation;
    let stage = &def.stages[mission.stage];
    let dt = time.delta_secs();
    if mission.elapsed == 0.0 && dt > 0.0 {
        radio.write(Radio(def.opening.get(touch).into()));
    }
    mission.elapsed += dt;
    mission.pause = (mission.pause - dt).max(0.0);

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
    facts.raiders_left = raiders + (stage.waves - mission.wave.min(stage.waves)) * stage.per_wave;
    mission.facts = facts;

    // A fight that drags on escalates: reinforcements, then radio chatter, all capped.
    // Defend counts the waves still to launch, so the timer runs between waves too.
    let fighting = match mission.phase {
        Phase::Defend => facts.raiders_left > 0,
        Phase::Chase => raiders > 0 || carrier_alive,
        Phase::Scan => false,
    };
    if fighting {
        mission.combat += dt;
    } else {
        mission.combat = 0.0;
        mission.escalations = 0;
        mission.chatter = 0.0;
    }
    let due = tuning.escalation_time + mission.escalations as f32 * tuning.escalation_step;
    if fighting && mission.escalations < esc.max_steps && mission.combat >= due {
        mission.escalations += 1;
        let hostile_turn = mission.escalations % 2 == 1;
        if hostile_turn && mission.hostile_reinforced < esc.hostile_cap && raiders < esc.raider_cap {
            mission.hostile_reinforced += 2;
            let step = (mission.escalations as usize - 1).min(esc.hostile_z.len() - 1);
            let z = esc.hostile_z[step];
            for i in 0..2 {
                let at = vec3((i as f32 - 0.5) * 30.0, 50.0, z);
                // Index 2 is a heavy, so one of each pair carries a missile.
                ai::spawn_raider(&mut commands, &assets, at, 2 + 2 * i, false);
            }
            radio.write(Radio(esc.hostile_text.clone()));
            sfx.write(Sfx::Radio);
        } else if !hostile_turn && mission.allies_sent < esc.ally_cap {
            for _ in 0..2 {
                ai::spawn_ally(&mut commands, &assets, mission.allies_sent);
                mission.allies_sent += 1;
            }
            radio.write(Radio(esc.ally_text.clone()));
            sfx.write(Sfx::Radio);
        }
    }
    if fighting && mission.escalations > 0 {
        mission.chatter -= dt;
        if mission.chatter <= 0.0 {
            mission.chatter = esc.chatter_every;
            mission.chatter_line += 1;
            radio.write(Radio(esc.chatter[mission.chatter_line % esc.chatter.len()].clone()));
        }
    }

    let launch = mission.phase == Phase::Defend && raiders == 0 && mission.wave < stage.waves && mission.pause == 0.0;
    if launch {
        let z = stage.launch_z[(mission.wave as usize).min(stage.launch_z.len() - 1)];
        for i in 0..stage.per_wave {
            // Three lanes across the barricade, wrapping for larger waves.
            let at = vec3((i % 3) as f32 * 14.0 - 14.0, 55.0 + i as f32 * 6.0, z);
            ai::spawn_raider(&mut commands, &assets, at, i + mission.wave * stage.per_wave, i < stage.hunters);
        }
        mission.wave += 1;
        mission.pause = 3.0;
        if let Some(text) = &stage.launch_text {
            radio.write(Radio(text.replace("{wave}", &mission.wave.to_string())));
        }
        sfx.write(Sfx::Radio);
    }

    match judge(stage, &facts) {
        Verdict::Stay => {}
        Verdict::Advance if mission.stage + 1 < def.stages.len() => {
            mission.stage += 1;
            let next_stage = &def.stages[mission.stage];
            mission.phase = next_stage.kind;
            if next_stage.kind == Phase::Defend {
                mission.wave = 0;
            }
            mission.pause = 4.0;
            sfx.write(Sfx::Radio);
            if next_stage.kind == Phase::Chase {
                ai::spawn_carrier(&mut commands, &assets);
                for i in 0..next_stage.carrier_escorts {
                    // Pairs flank the carrier, each further pair one car length back.
                    let side = if i % 2 == 0 { -16.0 } else { 16.0 };
                    let at = ai::CARRIER_START + vec3(side, 22.0, (i / 2) as f32 * 10.0);
                    // Index 2 is a heavy, so the second escort carries a missile.
                    ai::spawn_raider(&mut commands, &assets, at, i * 2, false);
                }
            }
            if let Some(line) = &next_stage.radio {
                radio.write(Radio(line.get(touch).into()));
            }
        }
        Verdict::Advance => {
            // Last stage done: the result screen offers the next sortie.
            mission.won = true;
            next.set(GameState::MissionComplete);
        }
        Verdict::Fail(failure) => {
            mission.failure = def.failures.text(failure).to_string();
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

    fn patrol() -> Vec<Stage> {
        data::embedded().swap_remove(0).stages
    }

    fn facts() -> Facts {
        Facts { police_alive: 5, raiders_left: 6, ..default() }
    }

    #[test]
    fn walks_through_all_three_stages_to_victory() {
        let stages = patrol();
        let mut f = facts();
        assert_eq!(judge(&stages[0], &f), Verdict::Stay);
        f.trucks_scanned = 3;
        assert_eq!(judge(&stages[0], &f), Verdict::Advance);
        f.raiders_left = 0;
        assert_eq!(judge(&stages[1], &f), Verdict::Advance);
        f.carrier_stopped = true;
        assert_eq!(judge(&stages[2], &f), Verdict::Advance);
    }

    #[test]
    fn scan_needs_the_stage_count() {
        let mut stage = patrol().swap_remove(0);
        stage.trucks_needed = 2;
        let f = Facts { trucks_scanned: 2, ..facts() };
        assert_eq!(judge(&stage, &f), Verdict::Advance);
    }

    #[test]
    fn result_screen_names_the_next_sortie_and_wraps_to_the_first() {
        let campaign = Campaign { missions: data::embedded() };
        let mut mission = Mission::default();
        assert!(mission.complete_text(&campaign, false).contains("next sortie: SIDE CANYON"));
        mission.index = campaign.missions.len() - 1;
        assert!(mission.complete_text(&campaign, true).contains("next sortie: PATROL"));
    }

    #[test]
    fn every_way_to_lose() {
        let stages = patrol();
        let f = Facts { carrier_escaped: true, ..facts() };
        assert_eq!(judge(&stages[2], &f), Verdict::Fail(Failure::Escaped));
        let f = Facts { police_alive: 0, ..facts() };
        assert_eq!(judge(&stages[1], &f), Verdict::Fail(Failure::Overrun));
        let f = Facts { trucks_lost: 1, ..facts() };
        assert_eq!(judge(&stages[0], &f), Verdict::Fail(Failure::TruckLost));
        let f = Facts { player_dead: true, ..facts() };
        assert_eq!(judge(&stages[2], &f), Verdict::Fail(Failure::PlayerDead));
    }
}
