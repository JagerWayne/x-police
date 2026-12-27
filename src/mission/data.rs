//! The mission script: `assets/missions.json`, parsed and checked once at load.
//! A file that fails the checks is logged and the built-in copy is used instead.

use serde::Deserialize;

use super::{Failure, Phase};

/// Built-in copy for Android (no file system) and as the fallback for a broken file.
pub const EMBEDDED: &str = include_str!("../../assets/missions.json");

/// Text that mentions a control: `pc` for keyboard and pad, `touch` on the phone.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Words {
    Same(String),
    PerInput { pc: String, touch: String },
}

impl Words {
    pub fn get(&self, phone: bool) -> &str {
        match self {
            Words::Same(text) => text,
            Words::PerInput { pc, touch } => {
                if phone {
                    touch
                } else {
                    pc
                }
            }
        }
    }

    fn texts(&self) -> [&str; 2] {
        match self {
            Words::Same(text) => [text, text],
            Words::PerInput { pc, touch } => [pc, touch],
        }
    }
}

fn unit() -> f32 {
    1.0
}

/// One ordered stage. Fields other than `kind`, `objective` and `weather` apply to some kinds only.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub kind: Phase,
    /// HUD text. Placeholders: {number} {stages} {scanned} {needed} {units} {raiders} {tunnel}.
    pub objective: String,
    /// Weather scale for this stage, before the user's weather setting.
    #[serde(default = "unit")]
    pub weather: f32,
    /// Radio line when the stage starts.
    #[serde(default)]
    pub radio: Option<Words>,
    /// Scan: marked trucks that must be checked to clear the stage.
    #[serde(default)]
    pub trucks_needed: u32,
    /// Defend: raider waves, and raiders per wave.
    #[serde(default)]
    pub waves: u32,
    #[serde(default)]
    pub per_wave: u32,
    /// Defend: raiders in each wave that hunt police first. Wave launch z, by wave (the last repeats).
    #[serde(default)]
    pub hunters: u32,
    #[serde(default)]
    pub launch_z: Vec<f32>,
    /// Defend: radio line per wave. {wave} is the wave number.
    #[serde(default)]
    pub launch_text: Option<String>,
    /// Chase: heavy escorts that launch with the carrier.
    #[serde(default)]
    pub carrier_escorts: u32,
}

/// A marked convoy truck: its distance along the avenue loop, weave strength, and contraband.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Truck {
    pub distance: f32,
    #[serde(default = "unit")]
    pub weave: f32,
    #[serde(default)]
    pub illegal: bool,
}

/// How many of each thing the spawn functions place.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Spawns {
    /// Civilian cars on the lanes.
    pub civilians: u32,
    /// Civilian cars on the street-level avenue.
    pub avenue_civilians: u32,
    /// Police cruisers working the street-level avenue.
    pub street_cruisers: u32,
    /// Police cruisers on the convoy loop, by distance along it.
    pub convoy_cruisers: Vec<f32>,
    /// Small police cars with blue lamps, spread over the lanes.
    pub lamp_cars: u32,
    /// Police cruisers in the barricade line.
    pub barricade: u32,
    /// Police cruisers circling above the barricade.
    pub barricade_patrols: u32,
    /// Contraband crates on the avenue.
    pub crates: u32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Escalation {
    /// Escalation steps per fight.
    pub max_steps: u32,
    /// Hostile reinforcement raiders, counted in steps of two.
    pub hostile_cap: u32,
    /// Friendly cruisers sent in, counted one by one.
    pub ally_cap: u32,
    /// Raiders alive at once, counting reinforcements.
    pub raider_cap: u32,
    /// Spawn z for each hostile reinforcement step, by step (the last repeats).
    pub hostile_z: Vec<f32>,
    pub hostile_text: String,
    pub ally_text: String,
    /// Seconds between chatter lines during a long fight.
    pub chatter_every: f32,
    pub chatter: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Failures {
    pub player_dead: String,
    pub truck_lost: String,
    pub overrun: String,
    pub escaped: String,
}

impl Failures {
    pub fn text(&self, failure: Failure) -> &str {
        match failure {
            Failure::PlayerDead => &self.player_dead,
            Failure::TruckLost => &self.truck_lost,
            Failure::Overrun => &self.overrun,
            Failure::Escaped => &self.escaped,
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct MissionDef {
    pub title: String,
    /// Briefing screen, before launch.
    pub briefing: Words,
    /// Radio line when the sortie starts.
    pub opening: Words,
    /// Result screen after success. {seconds} is the time taken, {next} the next mission's title.
    pub complete: Words,
    pub failures: Failures,
    pub escalation: Escalation,
    pub spawns: Spawns,
    pub trucks: Vec<Truck>,
    pub stages: Vec<Stage>,
}

#[derive(Deserialize)]
struct File {
    missions: Vec<MissionDef>,
}

/// Parse and check a missions file.
pub fn parse(text: &str) -> Result<Vec<MissionDef>, String> {
    let file: File = serde_json::from_str(text).map_err(|e| e.to_string())?;
    validate(&file.missions)?;
    Ok(file.missions)
}

fn within(what: &str, value: u32, min: u32, max: u32) -> Result<(), String> {
    if (min..=max).contains(&value) { Ok(()) } else { Err(format!("{what} is {value}, must be {min} to {max}")) }
}

fn filled(what: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() { Err(format!("{what} is empty")) } else { Ok(()) }
}

fn words(what: &str, words: &Words) -> Result<(), String> {
    words.texts().into_iter().try_for_each(|text| filled(what, text))
}

/// Raiders spawned far off the map never arrive, and the stage could not be cleared.
fn on_map(name: &str, values: &[f32]) -> Result<(), String> {
    match values.iter().all(|z| z.abs() <= 400.0) {
        true => Ok(()),
        false => Err(format!("{name} must be between -400 and 400")),
    }
}

pub fn validate(missions: &[MissionDef]) -> Result<(), String> {
    if missions.is_empty() {
        return Err("no missions".into());
    }
    for (n, mission) in missions.iter().enumerate() {
        check(mission).map_err(|e| format!("mission {} ({}): {e}", n + 1, mission.title))?;
    }
    Ok(())
}

fn check(m: &MissionDef) -> Result<(), String> {
    filled("title", &m.title)?;
    words("briefing", &m.briefing)?;
    words("opening", &m.opening)?;
    words("complete", &m.complete)?;
    for text in [&m.failures.player_dead, &m.failures.truck_lost, &m.failures.overrun, &m.failures.escaped] {
        filled("failure text", text)?;
    }

    let s = &m.spawns;
    within("trucks", m.trucks.len() as u32, 1, 6)?;
    // Upper limits are the counts the spawn placement formulas were laid out for (mission 1's).
    within("civilians", s.civilians, 0, 220)?;
    within("avenue_civilians", s.avenue_civilians, 0, 40)?;
    within("street_cruisers", s.street_cruisers, 0, 8)?;
    within("convoy_cruisers", s.convoy_cruisers.len() as u32, 0, 3)?;
    within("lamp_cars", s.lamp_cars, 0, 12)?;
    within("barricade", s.barricade, 1, 5)?;
    within("barricade_patrols", s.barricade_patrols, 0, 4)?;
    within("crates", s.crates, 0, 24)?;
    if m.trucks.iter().any(|t| !t.distance.is_finite() || t.distance < 0.0 || !t.weave.is_finite()) {
        return Err("a truck has a bad distance or weave".into());
    }
    if s.convoy_cruisers.iter().any(|d| !d.is_finite() || *d < 0.0) {
        return Err("a convoy cruiser has a bad distance".into());
    }

    let e = &m.escalation;
    within("escalation max_steps", e.max_steps, 0, 12)?;
    within("hostile_cap", e.hostile_cap, 0, 12)?;
    within("ally_cap", e.ally_cap, 0, 12)?;
    within("raider_cap", e.raider_cap, 1, 12)?;
    if e.hostile_z.is_empty() || e.hostile_z.len() > 6 {
        return Err("hostile_z needs 1 to 6 entries".into());
    }
    on_map("hostile_z", &e.hostile_z)?;
    if e.chatter.is_empty() {
        return Err("chatter needs at least one line".into());
    }
    if !(e.chatter_every.is_finite() && e.chatter_every > 0.0) {
        return Err("chatter_every must be above zero".into());
    }
    filled("hostile_text", &e.hostile_text)?;
    filled("ally_text", &e.ally_text)?;
    e.chatter.iter().try_for_each(|line| filled("chatter line", line))?;

    within("stages", m.stages.len() as u32, 1, 6)?;
    for (n, stage) in m.stages.iter().enumerate() {
        check_stage(stage, m.trucks.len()).map_err(|e| format!("stage {}: {e}", n + 1))?;
    }
    // The carrier only spawns on entering a chase stage, and a second one would win at once.
    let chases: Vec<usize> = m.stages.iter().enumerate().filter(|(_, s)| s.kind == Phase::Chase).map(|(n, _)| n).collect();
    if chases.len() > 1 {
        return Err("at most one chase stage".into());
    }
    if chases.first().is_some_and(|&n| n == 0 || n + 1 != m.stages.len()) {
        return Err("the chase stage must come last, after a stage that spawns the carrier".into());
    }
    Ok(())
}

fn check_stage(stage: &Stage, trucks: usize) -> Result<(), String> {
    filled("objective", &stage.objective)?;
    if !(stage.weather.is_finite() && (0.0..=3.0).contains(&stage.weather)) {
        return Err("weather must be 0 to 3".into());
    }
    if let Some(radio) = &stage.radio {
        words("radio", radio)?;
    }
    match stage.kind {
        Phase::Scan => within("trucks_needed", stage.trucks_needed, 1, trucks as u32)?,
        Phase::Defend => {
            within("waves", stage.waves, 1, 6)?;
            within("per_wave", stage.per_wave, 1, 8)?;
            within("hunters", stage.hunters, 0, stage.per_wave)?;
            if stage.launch_z.is_empty() || stage.launch_z.len() > 6 {
                return Err("launch_z needs 1 to 6 entries".into());
            }
            on_map("launch_z", &stage.launch_z)?;
            match &stage.launch_text {
                Some(text) => filled("launch_text", text)?,
                None => return Err("defend needs launch_text".into()),
            }
        }
        Phase::Chase => within("carrier_escorts", stage.carrier_escorts, 0, 4)?,
    }
    Ok(())
}

/// The embedded file is checked by a unit test, so this only fails if that test was skipped.
pub fn embedded() -> Vec<MissionDef> {
    parse(EMBEDDED).expect("built-in assets/missions.json must pass its own checks")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_file_parses_and_validates() {
        let missions = parse(EMBEDDED).expect("embedded missions.json");
        assert!(missions.len() >= 3);
    }

    #[test]
    fn patrol_is_the_original_three_stages() {
        let patrol = &embedded()[0];
        let kinds: Vec<Phase> = patrol.stages.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [Phase::Scan, Phase::Defend, Phase::Chase]);
        assert_eq!(patrol.trucks.len(), 3);
        assert_eq!(patrol.stages[0].trucks_needed, 3);
        assert_eq!((patrol.stages[1].waves, patrol.stages[1].per_wave), (2, 3));
    }

    #[test]
    fn words_pick_the_device_line() {
        let both: Words = serde_json::from_str(r#""tap""#).unwrap();
        assert_eq!(both.get(true), "tap");
        let split: Words = serde_json::from_str(r#"{"pc":"press","touch":"tap"}"#).unwrap();
        assert_eq!((split.get(false), split.get(true)), ("press", "tap"));
    }

    #[test]
    fn chase_must_come_last_and_once() {
        let mut missions = embedded();
        let chase = missions[0].stages[2].clone();
        missions[0].stages.insert(0, chase.clone());
        assert!(validate(&missions).is_err());
        let mut missions = embedded();
        missions[0].stages.push(chase);
        assert!(validate(&missions).is_err());
    }

    #[test]
    fn rejects_broken_input() {
        assert!(parse("not json").is_err());
        assert!(parse(r#"{"missions": []}"#).is_err());
        let good = EMBEDDED;
        // A typo in a key must not be silently ignored.
        assert!(parse(&good.replacen("\"crates\"", "\"cratez\"", 1)).is_err());
        // More scans than trucks can never finish.
        assert!(parse(&good.replacen("\"trucks_needed\": 3", "\"trucks_needed\": 9", 1)).is_err());
        // No stages at all.
        let mut missions = embedded();
        missions[0].stages.clear();
        assert!(validate(&missions).is_err());
        // Out-of-range counts.
        let mut missions = embedded();
        missions[0].spawns.civilians = 100_000;
        assert!(validate(&missions).is_err());
        // Empty chatter would panic the radio; reject it.
        let mut missions = embedded();
        missions[0].escalation.chatter.clear();
        assert!(validate(&missions).is_err());
    }
}
