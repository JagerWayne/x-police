//! Glass-cockpit HUD, the cockpit's live screens, menus and the settings overlay.

pub(crate) mod canvas;

use bevy::{camera::RenderTarget, gltf::GltfMaterialName, prelude::*, render::render_resource::TextureFormat, text::FontSize};
use std::f32::consts::{PI, TAU};

use crate::{
    GameState,
    combat::{
        Arsenal, Kind, LOCK_TIME, Target, Weapon, aim_point, countermeasures::Countermeasures, lead_point, muzzle_centre,
    },
    mission::{Feed, Mission, Phase},
    photo::{HudOverlay, PhotoHint, PhotoMode},
    player::{CockpitRoot, Player},
    tuning::{FlightMode, PlayerHit},
    renderer::{self, GraphicsSettings, MainCamera, Rain},
    world::{TUNNEL_Z, collision::Colliders},
};
use canvas::Canvas;

const GREEN: Color = Color::srgb(0.4, 1.0, 0.65);
const AMBER: Color = Color::srgb(1.0, 0.75, 0.2);
const RED: Color = Color::srgb(1.0, 0.25, 0.2);
const ACCENT: Color = Color::srgb(0.35, 0.85, 1.0);
const WHITE_TXT: Color = Color::srgb(0.92, 0.98, 0.96);
const DIM_TXT: Color = Color::srgba(0.4, 1.0, 0.65, 0.6);
const PANEL: Color = Color::srgba(0.02, 0.1, 0.07, 0.3);
const G: [u8; 4] = [90, 255, 160, 230];
const G_DIM: [u8; 4] = [60, 200, 130, 90];
const R: [u8; 4] = [255, 70, 55, 255];
const B: [u8; 4] = [70, 160, 255, 255];
const Y: [u8; 4] = [255, 200, 60, 255];
const RADAR_RANGE: f32 = 230.0;
const BOXES: usize = 20;
/// Altitude and speed scales for the two brackets.
const ALT_MAX: f32 = 130.0;
const SPEED_MAX_KMH: f32 = 300.0;
/// Screen emissive. The material is exposure-weighted (see `screen_material`), so at EV100 9
/// lines land near white-green while the unlit background stays almost black.
const SCREEN_GLOW: f32 = 1000.0;
const ALT_MARKS: [(f32, &str); 3] = [(20.0 / ALT_MAX, "20M"), (40.0 / ALT_MAX, "40M"), (110.0 / ALT_MAX, "110M")];
const SPEED_MARKS: [(f32, &str); 2] = [(100.0 / SPEED_MAX_KMH, "100"), (200.0 / SPEED_MAX_KMH, "200")];

/// Text nodes refreshed every frame.
#[derive(Component, Clone, Copy, PartialEq)]
enum Label {
    Target,
    Objective,
    Radio,
    Integrity,
    Weapons,
    Ammo,
    Selector,
    Altitude,
    Speed,
    Flight,
    Flares,
    Warning,
    Threat,
    Banner,
    Settings,
    ScreenRadar,
    ScreenHeat,
    ScreenThreat,
    ScreenHull,
}

#[derive(Component)]
struct HudRoot;
#[derive(Component)]
struct WorldBox(usize);
#[derive(Component)]
struct LeadMarker;
/// Target lock: a ring on the locked contact, or an arrow at the screen edge when it is off screen.
#[derive(Component, Clone, Copy, PartialEq)]
enum LockHud {
    Ring,
    Arrow,
}
#[derive(Component)]
struct ReticleNode;
#[derive(Component)]
struct ArcNode;

/// Hits taken recently: where each came from (world space) and how long ago.
#[derive(Resource, Default)]
struct HitArcs(Vec<(Vec3, f32)>);

/// Seconds a damage arc stays on screen before it has faded out.
const ARC_LIFE: f32 = 1.2;
/// Most arcs drawn at once; a barrage beyond this shows the newest.
const ARC_MAX: usize = 12;

#[derive(Resource)]
struct Gauges {
    radar: Canvas,
    ring: Canvas,
    left: Canvas,
    right: Canvas,
    reticle: Canvas,
    /// Damage arcs, drawn on a ring around the reticle node.
    arcs: Canvas,
    /// Radar scope, wireframe map, targeting scope, systems. Quadrant order matches the atlas.
    screens: [Canvas; 4],
    /// Off-screen render target the four screens are drawn into; the cockpit material shows it.
    target: Handle<Image>,
}

#[derive(Resource, Default)]
struct Overlay {
    open: bool,
    row: usize,
}

pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Overlay>()
            .init_resource::<HitArcs>()
            .add_systems(OnEnter(GameState::Briefing), |mut arcs: ResMut<HitArcs>| arcs.0.clear())
            .add_systems(Startup, setup)
            .add_systems(
                Update,
                (settings_overlay, visibility, banner, texts, gauges, markers, lock_hud, damage_arcs, screen_material, sensor_beam),
            );
    }
}

fn text(label: Label, size: f32, color: Color, node: Node) -> impl Bundle {
    (
        label,
        Text::default(),
        TextFont { font_size: FontSize::Px(size), ..default() },
        TextColor(color),
        node,
    )
}

fn plain(value: &str, size: f32, color: Color, node: Node) -> impl Bundle {
    (Text::new(value), TextFont { font_size: FontSize::Px(size), ..default() }, TextColor(color), node)
}

fn absolute(left: Val, top: Val, width: Val, height: Val) -> Node {
    Node { position_type: PositionType::Absolute, left, top, width, height, ..default() }
}

fn full() -> Node {
    absolute(px(0), px(0), percent(100), percent(100))
}

fn setup(mut commands: Commands, mut images: ResMut<Assets<Image>>, rain: Res<Rain>) {
    // Logical sizes are the on-screen sizes; each canvas is drawn at 2x for smooth thin lines.
    let gauges = Gauges {
        radar: Canvas::new(&mut images, 340, 110, 2),
        ring: Canvas::new(&mut images, 96, 96, 2),
        left: Canvas::new(&mut images, 130, 260, 2),
        right: Canvas::new(&mut images, 130, 260, 2),
        reticle: Canvas::new(&mut images, 96, 96, 2),
        arcs: Canvas::new(&mut images, 160, 160, 1),
        screens: std::array::from_fn(|_| Canvas::new(&mut images, 256, 144, 2)),
        target: images.add(Image::new_target_texture(1024, 576, TextureFormat::Rgba8UnormSrgb, None)),
    };
    commands.spawn(renderer::rain_node(&rain));

    let pin = |left: Option<f32>, right: Option<f32>, top: Option<f32>, bottom: Option<f32>| {
        let val = |v: Option<f32>| v.map_or(Val::Auto, px);
        Node {
            position_type: PositionType::Absolute,
            left: val(left),
            right: val(right),
            top: val(top),
            bottom: val(bottom),
            padding: UiRect::all(px(8)),
            ..default()
        }
    };
    // The phone HUD drops what the touch buttons, slider or radar already show: the bottom weapon
    // block and the bottom readout column.
    let phone = crate::touch::enabled();
    let desktop_only = if phone { Display::None } else { Display::Flex };
    commands.spawn((HudRoot, full(), Visibility::Hidden)).with_children(|hud| {
        // Top-left: title, then the compact target, objective and radio feed.
        hud.spawn(Node {
            position_type: PositionType::Absolute,
            left: px(28),
            top: px(18),
            width: px(300),
            flex_direction: FlexDirection::Column,
            row_gap: px(12),
            ..default()
        })
        .with_children(|column| {
            column.spawn(Node { column_gap: px(12), display: desktop_only, ..default() }).with_children(|title| {
                title.spawn((Node { width: px(3), height: px(46), ..default() }, BackgroundColor(ACCENT)));
                title.spawn(Node { flex_direction: FlexDirection::Column, ..default() }).with_children(|stack| {
                    stack.spawn(plain("X-POLICE", 28.0, WHITE_TXT, Node::default()));
                    stack.spawn(plain("UNIT 04", 13.0, ACCENT, Node::default()));
                });
            });
            column.spawn(Node { flex_direction: FlexDirection::Column, row_gap: px(6), ..default() }).with_children(|feed| {
                for (label, color) in [(Label::Target, GREEN), (Label::Objective, AMBER), (Label::Radio, DIM_TXT)] {
                    feed.spawn((text(label, 12.0, color, Node { padding: UiRect::all(px(6)), ..default() }), BackgroundColor(PANEL)));
                }
            });
        });

        // Top-centre: a flat translucent radar disc.
        hud.spawn((
            Node {
                position_type: PositionType::Absolute,
                top: px(14),
                left: percent(50),
                margin: UiRect::left(px(-170)),
                width: px(340),
                height: px(110),
                ..default()
            },
            ImageNode::new(gauges.radar.image.clone()),
        ));

        // Top-right: segmented integrity ring with the number centred inside.
        hud.spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(28),
                top: px(18),
                width: px(96),
                height: px(96),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            ImageNode::new(gauges.ring.image.clone()),
        ))
        .with_children(|ring| {
            ring.spawn(text(Label::Integrity, 26.0, GREEN, Node::default())).insert(TextLayout::justify(Justify::Center));
        });
        hud.spawn(plain(
            "INTEGRITY",
            10.0,
            DIM_TXT,
            Node { position_type: PositionType::Absolute, right: px(34), top: px(118), display: desktop_only, ..default() },
        ));

        // Brackets left (altitude) and right (speed), each with ticks, labels and a pointer.
        for (right, image, marks) in [(false, gauges.left.image.clone(), &ALT_MARKS[..]), (true, gauges.right.image.clone(), &SPEED_MARKS[..])] {
            let mut node = Node {
                position_type: PositionType::Absolute,
                top: percent(50),
                margin: UiRect::top(px(-130)),
                width: px(130),
                height: px(260),
                display: desktop_only,
                ..default()
            };
            if right {
                node.right = percent(22);
            } else {
                node.left = percent(22);
            }
            hud.spawn((node, ImageNode::new(image))).with_children(|bracket| {
                for &(fraction, label) in marks {
                    let p = bracket_point(right, fraction);
                    let x = if right { p.x - 30.0 } else { p.x + 12.0 };
                    bracket.spawn(plain(
                        label,
                        11.0,
                        GREEN,
                        Node { position_type: PositionType::Absolute, left: px(x), top: px(p.y - 7.0), ..default() },
                    ));
                }
            });
        }

        // Bottom-left: compact 1-4 weapon selector, then the active weapon and ammo lines.
        hud.spawn(Node {
            position_type: PositionType::Absolute,
            left: px(28),
            bottom: px(22),
            display: desktop_only,
            flex_direction: FlexDirection::Column,
            row_gap: px(4),
            ..default()
        })
        .with_children(|column| {
            column.spawn(text(Label::Selector, 11.0, GREEN, Node { display: desktop_only, ..default() }));
            column.spawn(text(Label::Weapons, 16.0, GREEN, Node::default()));
            column.spawn(text(Label::Ammo, 13.0, GREEN, Node::default()));
        });

        // Bottom-right: altitude and threat readouts.
        hud.spawn(Node {
            position_type: PositionType::Absolute,
            right: px(28),
            bottom: px(22),
            display: desktop_only,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::End,
            row_gap: px(2),
            ..default()
        })
        .with_children(|column| {
            column.spawn(plain("ALTITUDE:", 13.0, DIM_TXT, Node::default()));
            column.spawn(text(Label::Altitude, 34.0, GREEN, Node::default()));
            column.spawn(text(Label::Speed, 12.0, GREEN, Node { display: desktop_only, ..default() }));
            column.spawn(text(Label::Flight, 12.0, GREEN, Node { margin: UiRect::top(px(6)), ..default() }));
            column.spawn(text(Label::Flares, 12.0, GREEN, Node::default()));
            column.spawn(plain("THREAT:", 13.0, DIM_TXT, Node { margin: UiRect::top(px(10)), ..default() }));
            column.spawn(text(Label::Threat, 22.0, GREEN, Node::default()));
        });

        hud.spawn((ReticleNode, absolute(px(0), px(0), px(96), px(96)), ImageNode::new(gauges.reticle.image.clone())))
            .with_children(|reticle| {
                reticle.spawn((ArcNode, absolute(px(-32), px(-32), px(160), px(160)), ImageNode::new(gauges.arcs.image.clone())));
            });
        // Missile warning, centred above the reticle.
        hud.spawn(Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            top: percent(30),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|row| {
            row.spawn(text(Label::Warning, 26.0, RED, Node::default()));
        });
        hud.spawn((
            LeadMarker,
            Node { border: UiRect::all(px(2)), border_radius: BorderRadius::MAX, ..absolute(px(0), px(0), px(14), px(14)) },
            BorderColor::all(AMBER),
            Visibility::Hidden,
        ));
        hud.spawn((
            LockHud::Ring,
            Node { border: UiRect::all(px(2)), border_radius: BorderRadius::MAX, ..absolute(px(0), px(0), px(40), px(40)) },
            BorderColor::all(ACCENT),
            Visibility::Hidden,
        ));
        hud.spawn((
            LockHud::Arrow,
            Node { border: UiRect { top: px(3), right: px(3), ..default() }, ..absolute(px(0), px(0), px(16), px(16)) },
            BorderColor::all(ACCENT),
            UiTransform::IDENTITY,
            Visibility::Hidden,
        ));
        for i in 0..BOXES {
            hud.spawn((
                WorldBox(i),
                Node { border: UiRect::all(px(1.5)), ..absolute(px(0), px(0), px(10), px(10)) },
                BorderColor::all(GREEN),
                Visibility::Hidden,
            ));
        }
    });

    commands
        .spawn((
            Node { align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..full() },
            GlobalZIndex(5),
            HudOverlay,
            Visibility::Inherited,
        ))
        .with_children(|centre| {
            centre.spawn((
                text(Label::Banner, 22.0, GREEN, Node { padding: UiRect::all(px(24)), ..default() }),
                TextLayout::justify(Justify::Center),
                BackgroundColor(Color::NONE),
            ));
        });
    commands.spawn((
        text(Label::Settings, 17.0, AMBER, Node {
            position_type: PositionType::Absolute,
            left: percent(50),
            margin: UiRect::left(px(-190)),
            bottom: px(20),
            width: px(380),
            padding: UiRect::all(px(12)),
            ..default()
        }),
        BackgroundColor(Color::NONE),
        GlobalZIndex(6),
        HudOverlay,
        Visibility::Inherited,
    ));
    commands.spawn((
        plain(
            "PHOTO MODE    WASD move    SPACE / CTRL up / down    SHIFT fast    MOUSE look\nH hide HUD    P or ESC resume",
            13.0,
            DIM_TXT,
            Node {
                position_type: PositionType::Absolute,
                left: percent(50),
                margin: UiRect::left(px(-420)),
                bottom: px(18),
                width: px(840),
                justify_content: JustifyContent::Center,
                ..default()
            },
        ),
        TextLayout::justify(Justify::Center),
        PhotoHint,
        Visibility::Hidden,
        GlobalZIndex(6),
    ));

    // The cockpit's four panels are quadrants of one off-screen UI. Each quadrant shows its own canvas.
    let screen_camera = commands
        .spawn((
            Camera2d,
            Camera { order: -1, clear_color: ClearColorConfig::Custom(Color::srgb(0.0, 0.012, 0.009)), ..default() },
            RenderTarget::Image(gauges.target.clone().into()),
        ))
        .id();
    let quadrant = |i: usize| Node {
        position_type: PositionType::Absolute,
        left: px((i % 2) as f32 * 512.0),
        top: px((i / 2) as f32 * 288.0),
        width: px(512),
        height: px(288),
        border: UiRect::all(px(2)),
        ..default()
    };
    commands.spawn((full(), UiTargetCamera(screen_camera))).with_children(|root| {
        for i in 0..4 {
            root.spawn((
                quadrant(i),
                ImageNode::new(gauges.screens[i].image.clone()),
                BorderColor::all(Color::srgba(0.25, 0.9, 0.55, 0.3)),
            ))
            .with_children(|panel| match i {
                0 => {
                    panel.spawn(plain("RADAR", 15.0, DIM_TXT, pin(Some(14.0), None, Some(10.0), None)));
                    panel.spawn(text(Label::ScreenRadar, 15.0, GREEN, pin(Some(14.0), None, None, Some(10.0))));
                }
                1 => {
                    panel.spawn(plain("WIREFRAME MAP", 15.0, DIM_TXT, pin(Some(14.0), None, Some(10.0), None)));
                }
                2 => {
                    panel.spawn(plain("TARGETING", 15.0, DIM_TXT, pin(Some(14.0), None, Some(10.0), None)));
                    panel.spawn(text(Label::ScreenHeat, 15.0, GREEN, pin(None, Some(14.0), Some(10.0), None)));
                }
                _ => {
                    panel.spawn(plain("SYSTEMS", 15.0, DIM_TXT, pin(Some(14.0), None, Some(10.0), None)));
                    panel.spawn(text(Label::ScreenHull, 15.0, GREEN, pin(None, Some(14.0), Some(10.0), None)));
                    panel.spawn(text(Label::ScreenThreat, 15.0, GREEN, pin(None, Some(14.0), None, Some(10.0))));
                }
            });
        }
    });
    commands.insert_resource(gauges);
}

/// Replaces the cockpit model's blank panel material with the live atlas.
fn screen_material(
    mut commands: Commands,
    added: Query<(Entity, &GltfMaterialName), Added<GltfMaterialName>>,
    parents: Query<&ChildOf>,
    cockpit: Query<(), With<CockpitRoot>>,
    gauges: Res<Gauges>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (entity, name) in &added {
        if name.0 == "screen" && parents.iter_ancestors(entity).any(|a| cockpit.contains(a)) {
            let material = materials.add(StandardMaterial {
                base_color: Color::BLACK,
                // No sheen, or the sky light greys out the dark background.
                reflectance: 0.0,
                perceptual_roughness: 1.0,
                emissive: LinearRgba::WHITE * SCREEN_GLOW,
                emissive_texture: Some(gauges.target.clone()),
                // Without this the emissive ignores exposure and the dark background would glow white.
                emissive_exposure_weight: 1.0,
                fog_enabled: false,
                ..default()
            });
            commands.entity(entity).insert(MeshMaterial3d(material));
        }
    }
}

fn visibility(
    state: Res<State<GameState>>,
    photo: Res<PhotoMode>,
    mut hud: Single<&mut Visibility, With<HudRoot>>,
    mut hint: Query<&mut Visibility, (With<PhotoHint>, Without<HudRoot>)>,
    mut overlays: Query<&mut Visibility, (With<HudOverlay>, Without<HudRoot>, Without<PhotoHint>)>,
) {
    let photo_mode = *state.get() == GameState::Photo;
    let flying = matches!(state.get(), GameState::Playing | GameState::Paused) || photo_mode;
    let show_hud = flying && (!photo_mode || photo.hud);
    **hud = if show_hud { Visibility::Visible } else { Visibility::Hidden };
    let show = |on: bool| if on { Visibility::Visible } else { Visibility::Hidden };
    for mut v in &mut hint {
        *v = show(photo_mode && photo.hud);
    }
    // Banner and settings are outside the HUD root, so they follow H separately.
    for mut v in &mut overlays {
        *v = show(!photo_mode || photo.hud);
    }
}

fn banner(
    state: Res<State<GameState>>,
    mission: Res<Mission>,
    mut banner: Query<(&Label, &mut Text, &mut BackgroundColor, &mut TextColor)>,
    ship: Query<&Player>,
    time: Res<Time>,
    mut over: Local<f32>,
) {
    *over = if *state.get() == GameState::GameOver { *over + time.delta_secs() } else { 0.0 };
    // Let the wreck animation play before the result covers it.
    let burning = *over < crate::player::WRECK_TIME && ship.single().is_ok_and(|p| p.hull <= 0.0);
    let phone = crate::touch::enabled();
    let (message, color) = match state.get() {
        GameState::GameOver if burning => (String::new(), RED),
        GameState::Menu if phone => (
            "X - P O L I C E\nSector 9 airborne patrol\n\nTAP TO START\n\nLeft stick: forward, back, strafe      Right stick: turn 360 and pitch\nLeft slider: climb and dive      FIRE, SCAN, LOCK, SIREN on the right\nPAUSE, then AIM: STICKS or AIM: DRAG (drag to aim anywhere)".to_string(),
            GREEN,
        ),
        GameState::Briefing if phone => (
            "PATROL BRIEFING - HAVR-X\n\n1. Scan the three marked convoy trucks in the avenue canyon.\n2. Break the raider ambush on the police barricade.\n3. Stop the illegal cargo carrier before the red sector tunnel.\n\nHold SCAN on a contact. IR missiles: hold FIRE to lock, lift to launch.\nThe EMP stalls vehicles; two hits disable the carrier.\n\nTAP TO LAUNCH".to_string(),
            GREEN,
        ),
        GameState::Paused if phone => ("PAUSED".to_string(), GREEN),
        GameState::MissionComplete if phone => (
            format!("MISSION COMPLETE\n\nSector 9 secured in {:.0} s\n\nTAP to fly again", mission.elapsed),
            GREEN,
        ),
        GameState::GameOver if phone => (format!("PATROL FAILED\n\n{}\n\nTAP to retry", mission.failure), RED),
        GameState::Menu => (
            "X - P O L I C E\nSector 9 airborne patrol\n\nPress ENTER (pad A)\n\nWASD thrust    SPACE/E climb    CTRL/Q dive    SHIFT dash\nMouse aim    LMB fire    F / RMB scan    1-4 weapons    C camera\nV flight mode (coupled / decoupled)    X flares    ESC pause    P photo mode    F1 graphics\nT target lock    N police siren on/off".to_string(),
            GREEN,
        ),
        GameState::Briefing => (
            "PATROL BRIEFING - HAVR-X\n\n1. Scan the three marked convoy trucks in the avenue canyon.\n2. Break the raider ambush on the police barricade.\n3. Stop the illegal cargo carrier before the red sector tunnel.\n\nHold F on a contact to scan it. IR missiles: hold fire to lock, release to launch.\nThe EMP stalls vehicles; two hits disable the carrier.\n\nPress ENTER to launch".to_string(),
            GREEN,
        ),
        GameState::Playing | GameState::Photo => (String::new(), GREEN),
        GameState::Paused => ("PAUSED\n\nESC resume    R restart sortie    F1 graphics".to_string(), GREEN),
        GameState::MissionComplete => (
            format!("MISSION COMPLETE\n\nSector 9 secured in {:.0} s\n\nENTER to fly again", mission.elapsed),
            GREEN,
        ),
        GameState::GameOver => (format!("PATROL FAILED\n\n{}\n\nENTER to retry", mission.failure), RED),
    };
    for (label, mut text, mut background, mut text_color) in &mut banner {
        if *label == Label::Banner {
            background.0 = if message.is_empty() { Color::NONE } else { Color::srgba(0.01, 0.05, 0.04, 0.82) };
            text_color.0 = color;
            if text.0 != message {
                text.0.clone_from(&message);
            }
        }
    }
}

fn bar(value: f32) -> String {
    let filled = (value.clamp(0.0, 1.0) * 10.0).round() as usize;
    format!("[{}{}]", "|".repeat(filled), ".".repeat(10 - filled))
}

/// Long display name for the HUD; `Weapon::label()` stays the short name.
fn weapon_name(weapon: Weapon) -> &'static str {
    match weapon {
        Weapon::Plasma => "PLASMA CANNON",
        Weapon::Rockets => "ROCKET POD",
        Weapon::Missiles => "HE-LOCK",
        Weapon::Emp => "EMP PULSE",
    }
}

#[allow(clippy::too_many_arguments)]
fn texts(
    ship: Query<(&Transform, &Player)>,
    arsenal: Res<Arsenal>,
    mission: Res<Mission>,
    feed: Res<Feed>,
    targets: Query<(&Transform, &Target)>,
    flight: Res<FlightMode>,
    counter: Res<Countermeasures>,
    time: Res<Time>,
    mut labels: Query<(&Label, &mut Text, &mut TextColor)>,
) {
    let Ok((ship, player)) = ship.single() else { return };
    let key = if crate::touch::enabled() { "" } else { " [X]" };
    let flares = if counter.flare_cooldown > 0.0 {
        format!("FLARES{key} {:.1}s", counter.flare_cooldown)
    } else {
        format!("FLARES{key} READY")
    };
    // Inbound missiles outrank a raider's lock, and the warning blinks to be noticed.
    let (warning, warning_color) = if counter.inbound {
        ("MISSILE INBOUND", RED)
    } else if counter.locking {
        ("MISSILE LOCK", AMBER)
    } else {
        ("", AMBER)
    };
    let warning = if (time.elapsed_secs() * 6.0) as u32 % 2 == 0 { warning.to_string() } else { String::new() };
    let subject = arsenal.scanning.or(arsenal.lock.map(|l| l.0)).or(arsenal.tracked).or(arsenal.focus);
    let lock = if arsenal.engaged { "  LOCK" } else { "" };
    let (preview, preview_color) = match subject.and_then(|e| targets.get(e).ok()) {
        Some((transform, target)) => {
            let scanning = arsenal.scanning.is_some() && !target.scanned;
            let status = if scanning { format!("SCANNING {}", bar(arsenal.scan)) } else { target.status().into() };
            let color = match target.status() {
                "HOSTILE" | "ILLEGAL" => RED,
                "LEGAL" => GREEN,
                _ => AMBER,
            };
            let health = (target.hp + target.shield) / target.max;
            (
                format!(
                    "TARGET  {:?}  {status}{lock}\nRANGE {:.0}m  ARMOR {}",
                    target.kind,
                    transform.translation.distance(ship.translation),
                    bar(health)
                ),
                color,
            )
        }
        None if arsenal.engaged => ("LOCK  NO TARGET".into(), AMBER),
        None => ("NO TARGET".into(), GREEN),
    };
    let facts = mission.facts;
    let objective = match mission.phase {
        Phase::Scan => format!("OBJECTIVE 1/3\nScan marked trucks  {}/3", facts.trucks_scanned),
        Phase::Defend => format!("OBJECTIVE 2/3\nDefend the barricade  {} units\nRaiders left  {}", facts.police_alive, facts.raiders_left),
        Phase::Chase => {
            let carrier = targets.iter().find(|(_, t)| t.kind == Kind::Carrier);
            let left = carrier.map_or(0.0, |(t, _)| (t.translation.z - TUNNEL_Z).max(0.0));
            format!("OBJECTIVE 3/3\nStop the carrier\nTunnel in {left:.0}m")
        }
    };
    let radio = feed.0.iter().map(|l| l.0.as_str()).collect::<Vec<_>>().join("\n");

    let selector = Weapon::ALL
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            let marker = if w == arsenal.selected { ">" } else { " " };
            format!("{marker}{} {:<7} {}", i + 1, w.label(), bar(arsenal.charge(w)))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let dash = if player.boost_cooldown > 0.0 { format!("DASH {:.1}s", player.boost_cooldown) } else { "DASH READY".into() };
    let selector = format!("{selector}\n{dash}");

    let status = if arsenal.selected == Weapon::Plasma && arsenal.overheated {
        "OVERHEAT"
    } else if arsenal.charge(arsenal.selected) <= 0.0 {
        "EMPTY"
    } else {
        "ACTIVE"
    };
    let weapon = format!("WEAPON: {} - {status}", weapon_name(arsenal.selected));
    let ammo = format!("HE-LOCK x{}  RKT x{}  EMP {:.0}%", arsenal.missiles, arsenal.rockets, arsenal.emp * 100.0);

    let integrity = player.integrity();
    let hull_color = if player.hull < 35.0 { RED } else { GREEN };
    let hostiles = targets.iter().filter(|(_, t)| t.hostile()).count();
    let near = targets.iter().filter(|(t, tg)| tg.hostile() && t.translation.distance(ship.translation) < 400.0).count();
    let (threat, threat_color) = if near > 0 { ("DETECTED", RED) } else { ("CLEAR", GREEN) };
    let wave_threat = match hostiles {
        0 => "CLEAR",
        1..=2 => "GUARDED",
        _ => "SEVERE",
    };
    let contacts = targets.iter().filter(|(_, t)| blip_color(t).is_some()).count();
    let kmh = player.velocity.length() * 3.6;

    for (label, mut text, mut color) in &mut labels {
        let (value, tint) = match label {
            Label::Target => (preview.clone(), preview_color),
            Label::Objective => (objective.clone(), AMBER),
            Label::Radio => (radio.clone(), color.0),
            Label::Integrity => (format!("{integrity:.0}"), hull_color),
            Label::Selector => (selector.clone(), if arsenal.overheated { AMBER } else { GREEN }),
            Label::Weapons => (weapon.clone(), if arsenal.overheated { AMBER } else { GREEN }),
            Label::Ammo => (ammo.clone(), GREEN),
            Label::Altitude => (format!("{:.0}m", ship.translation.y), GREEN),
            Label::Speed => (format!("SPD {kmh:.0} KM/H"), GREEN),
            Label::Flight => (format!("FLIGHT {}", if flight.decoupled { "DECOUPLED" } else { "COUPLED" }), GREEN),
            Label::Flares => (flares.clone(), if counter.flare_cooldown > 0.0 { DIM_TXT } else { GREEN }),
            Label::Warning => (warning.clone(), warning_color),
            Label::Threat => (threat.to_string(), threat_color),
            Label::ScreenRadar => (format!("RANGE {RADAR_RANGE:.0}M\nCONTACTS {contacts}"), GREEN),
            Label::ScreenHeat => (
                format!("HEAT {:.0}%  {}", arsenal.heat * 100.0, arsenal.selected.label()),
                if arsenal.overheated { RED } else { GREEN },
            ),
            Label::ScreenThreat => (
                format!("WAVE {}  {wave_threat}", mission.wave),
                if hostiles > 2 { RED } else { GREEN },
            ),
            Label::ScreenHull => (
                format!("HULL {:.0}\nSHIELD {:.0}", player.hull, player.shield),
                hull_color,
            ),
            Label::Banner | Label::Settings => continue,
        };
        if text.0 != value {
            text.0 = value;
        }
        if color.0 != tint {
            color.0 = tint;
        }
    }
}

fn blip_color(target: &Target) -> Option<[u8; 4]> {
    match target.kind {
        Kind::Raider | Kind::Carrier => Some(R),
        Kind::Police => Some(B),
        Kind::Truck => Some(Y),
        _ => None,
    }
}

/// Point on a bracket arc, `fraction` 0 at the bottom to 1 at the top. The left arc bulges
/// outward to the left and the right arc to the right, in the bracket's 130x260 canvas.
fn bracket_point(right: bool, fraction: f32) -> Vec2 {
    let (cx, theta) = if right { (12.0, 0.2 * PI - fraction * 0.4 * PI) } else { (118.0, 0.8 * PI + fraction * 0.4 * PI) };
    vec2(cx + theta.cos() * 100.0, 130.0 + theta.sin() * 118.0)
}

/// Draws one bracket: an outer arc, ticks every `step` of the scale, and an inward pointer at `value`.
fn draw_bracket(canvas: &mut Canvas, right: bool, value: f32, step: f32, steps: u32, major: fn(u32) -> bool) {
    let centre = if right { vec2(12.0, 130.0) } else { vec2(118.0, 130.0) };
    let (from, to) = if right { (-0.2 * PI, 0.2 * PI) } else { (0.8 * PI, 1.2 * PI) };
    canvas.clear();
    canvas.arc(centre, vec2(100.0, 118.0), from, to, G);
    canvas.arc(centre, vec2(92.0, 110.0), from, to, G_DIM);
    for k in 0..=steps {
        let p = bracket_point(right, k as f32 * step);
        let inward = (centre - p).normalize_or_zero();
        let (length, color) = if major(k) { (10.0, G) } else { (5.0, G_DIM) };
        canvas.line(p, p + inward * length, color);
    }
    // Pointer: an arrow outside the arc, tip on the arc at the current value.
    let p = bracket_point(right, value.clamp(0.0, 1.0));
    let outward = (p - centre).normalize_or_zero();
    let tail = p + outward * 16.0;
    let wing = Vec2::new(-outward.y, outward.x) * 5.0;
    canvas.line(tail, p, G);
    canvas.line(tail + wing, p, G);
    canvas.line(tail - wing, p, G);
}

/// Outline of a rectangle, in canvas units.
fn frame(canvas: &mut Canvas, min: Vec2, max: Vec2, color: [u8; 4]) {
    let corners = [vec2(min.x, min.y), vec2(max.x, min.y), vec2(max.x, max.y), vec2(min.x, max.y)];
    for i in 0..4 {
        canvas.line(corners[i], corners[(i + 1) % 4], color);
    }
}

/// Colour of a sweep wedge at normalised position `n`, brightest at the sweep arm.
fn wedge(n: Vec2, sweep: f32, width: f32, alpha: f32) -> Option<[u8; 4]> {
    let behind = (sweep - n.y.atan2(n.x)).rem_euclid(TAU);
    (behind < width).then(|| [90, 255, 160, (alpha * (1.0 - behind / width)) as u8])
}

#[allow(clippy::too_many_arguments)]
fn gauges(
    time: Res<Time<Real>>,
    ship: Query<(&Transform, &Player)>,
    arsenal: Res<Arsenal>,
    colliders: Res<Colliders>,
    targets: Query<(&Transform, &Target)>,
    mut gauges: ResMut<Gauges>,
    mut images: ResMut<Assets<Image>>,
) {
    let Ok((ship, player)) = ship.single() else { return };
    let heading = Quat::from_rotation_y(player.yaw).inverse();
    let relative = |at: Vec3| heading * (at - ship.translation);
    let gauges = &mut *gauges;
    let sweep = time.elapsed_secs() * 1.6 % TAU;
    let hostiles = targets.iter().filter(|(_, t)| t.hostile()).count();
    // Contacts in ship space: forward is -Z, up is +Y.
    let contacts: Vec<(Vec3, [u8; 4])> = targets
        .iter()
        .filter_map(|(t, target)| blip_color(target).map(|c| (relative(t.translation), c)))
        .collect();

    // Top-centre radar: a flat translucent disc with a sweep wedge, crosshair ticks and blips.
    let radar = &mut gauges.radar;
    radar.clear();
    let (centre, radii) = (vec2(170.0, 55.0), vec2(165.0, 50.0));
    radar.fill_ellipse(centre, radii, |n| Some([60, 255, 170, 6 + ((1.0 - n.length()) * 10.0) as u8]));
    radar.fill_ellipse(centre, radii, |n| wedge(n, sweep, 0.8, 70.0));
    radar.arc(centre, radii, 0.0, TAU, G);
    radar.arc(centre, radii * 0.5, 0.0, TAU, G_DIM);
    for d in [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y] {
        radar.line(centre + d * 14.0, centre + d * radii * 0.9, G_DIM);
    }
    radar.line(centre, centre + vec2(sweep.cos(), sweep.sin()) * radii, G);
    for (at, color) in &contacts {
        // Contacts past range sit on the rim.
        let flat = (vec2(at.x, at.z) / RADAR_RANGE).clamp_length_max(1.0);
        let base = centre + flat * radii;
        let blip = base - Vec2::Y * (at.y / RADAR_RANGE * 20.0).clamp(-10.0, 14.0);
        radar.line(base, blip, [color[0], color[1], color[2], 140]);
        radar.disc(blip, 2.5, *color);
    }
    radar.disc(centre, 1.5, G);
    radar.upload(&mut images);

    // Integrity ring: 12 segments; hull outside, shield as a thin inner band.
    let ring = &mut gauges.ring;
    ring.clear();
    const SEGMENTS: usize = 12;
    for i in 0..SEGMENTS {
        let from = -PI / 2.0 + i as f32 / SEGMENTS as f32 * TAU + 0.06;
        let to = from + TAU / SEGMENTS as f32 - 0.12;
        let lit = |v: f32| (i as f32) < v / 100.0 * SEGMENTS as f32;
        let hull = if lit(player.hull) { if player.hull < 35.0 { R } else { G } } else { [40, 80, 60, 90] };
        let shield = if lit(player.shield) { B } else { [30, 50, 80, 90] };
        for r in 38..44 {
            ring.arc(Vec2::splat(48.0), Vec2::splat(r as f32), from, to, hull);
        }
        for r in 31..35 {
            ring.arc(Vec2::splat(48.0), Vec2::splat(r as f32), from, to, shield);
        }
    }
    ring.upload(&mut images);

    // Brackets: altitude on the left, speed on the right.
    let kmh = player.velocity.length() * 3.6;
    draw_bracket(&mut gauges.left, false, ship.translation.y / ALT_MAX, 10.0 / ALT_MAX, 13, |k| [2, 4, 11].contains(&k));
    draw_bracket(&mut gauges.right, true, kmh / SPEED_MAX_KMH, 25.0 / SPEED_MAX_KMH, 12, |k| k % 4 == 0);
    gauges.left.upload(&mut images);
    gauges.right.upload(&mut images);

    // Reticle: the crosshair, scan progress and missile lock sweep.
    let reticle = &mut gauges.reticle;
    reticle.clear();
    let c = Vec2::splat(48.0);
    let color = match arsenal.focus.and_then(|e| targets.get(e).ok()) {
        Some((_, t)) if t.hostile() => R,
        Some(_) => Y,
        None => G,
    };
    reticle.arc(c, Vec2::splat(20.0), 0.0, TAU, color);
    for d in [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y] {
        reticle.line(c + d * 14.0, c + d * 30.0, color);
    }
    reticle.disc(c, 1.5, color);
    if arsenal.scan > 0.0 {
        reticle.arc(c, Vec2::splat(36.0), -PI / 2.0, -PI / 2.0 + arsenal.scan * TAU, Y);
        reticle.arc(c, Vec2::splat(37.0), -PI / 2.0, -PI / 2.0 + arsenal.scan * TAU, Y);
    }
    // Lock-on arc sweeps closed as the missile seeker settles.
    if let Some((_, held)) = arsenal.lock {
        let end = -PI / 2.0 + (held / LOCK_TIME).min(1.0) * TAU;
        for r in [42.0, 43.0, 44.0] {
            reticle.arc(c, Vec2::splat(r), -PI / 2.0, end, R);
        }
    }
    reticle.upload(&mut images);

    // Screen 0: radar scope with sweep and contacts.
    let scope = &mut gauges.screens[0];
    scope.clear();
    let (c0, r0) = (vec2(128.0, 76.0), vec2(64.0, 64.0));
    scope.fill_ellipse(c0, r0, |_| Some([60, 255, 170, 14]));
    for k in [1.0, 0.66, 0.33] {
        scope.arc(c0, r0 * k, 0.0, TAU, G_DIM);
    }
    scope.line(c0 - vec2(r0.x, 0.0), c0 + vec2(r0.x, 0.0), G_DIM);
    scope.line(c0 - vec2(0.0, r0.y), c0 + vec2(0.0, r0.y), G_DIM);
    scope.fill_ellipse(c0, r0, |n| wedge(n, sweep, 0.9, 120.0));
    scope.line(c0, c0 + vec2(sweep.cos(), sweep.sin()) * r0, G);
    for (at, color) in &contacts {
        let flat = (vec2(at.x, at.z) / RADAR_RANGE).clamp_length_max(1.0);
        let p = c0 + flat * r0;
        scope.arc(p, Vec2::splat(3.0), 0.0, TAU, *color);
        scope.disc(p, 1.5, *color);
    }
    scope.disc(c0, 1.5, G);

    // Screen 1: wireframe perspective map of the nearest buildings, nose up.
    const HORIZON: f32 = 104.0;
    const FOCAL: f32 = 110.0;
    let map = &mut gauges.screens[1];
    map.clear();
    let mut near: Vec<(f32, Vec3, Vec3)> = colliders
        .boxes
        .iter()
        .filter(|b| b.min.y <= 1.0)
        .map(|b| (((b.min + b.max) / 2.0).distance_squared(ship.translation), b.min, b.max))
        .filter(|(d, _, _)| *d < 220.0 * 220.0)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    for &(_, min, max) in near.iter().take(40) {
        let corners: [Option<Vec2>; 8] = std::array::from_fn(|i| {
            let corner = vec3(
                if i & 1 != 0 { max.x } else { min.x },
                if i & 2 != 0 { max.y } else { min.y },
                if i & 4 != 0 { max.z } else { min.z },
            );
            let r = relative(corner);
            (-r.z > 3.0).then(|| vec2(128.0 + r.x * FOCAL / -r.z, HORIZON - r.y * FOCAL / -r.z))
        });
        for i in 0..8 {
            for bit in [1, 2, 4] {
                if i & bit != 0 {
                    continue;
                }
                if let (Some(a), Some(b)) = (corners[i], corners[i | bit])
                    && a.distance(b) < 400.0
                {
                    map.line(a, b, [40, 255, 170, 170]);
                }
            }
        }
    }
    for (at, color) in &contacts {
        if -at.z > 3.0 {
            map.disc(vec2(128.0 + at.x * FOCAL / -at.z, HORIZON - at.y * FOCAL / -at.z), 2.0, *color);
        }
    }
    map.line(vec2(0.0, HORIZON), vec2(256.0, HORIZON), G_DIM);
    map.line(vec2(128.0, 140.0), vec2(128.0, 128.0), G);
    map.line(vec2(128.0, 128.0), vec2(122.0, 138.0), G);
    map.line(vec2(128.0, 128.0), vec2(134.0, 138.0), G);

    // Screen 2: circular targeting scope with weapon heat bars.
    let target_scope = &mut gauges.screens[2];
    target_scope.clear();
    let c2 = vec2(64.0, 80.0);
    for r in [54.0, 36.0, 18.0] {
        target_scope.arc(c2, Vec2::splat(r), 0.0, TAU, G_DIM);
    }
    for d in [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y] {
        target_scope.line(c2 + d * 20.0, c2 + d * 54.0, G_DIM);
    }
    if arsenal.scan > 0.0 {
        target_scope.arc(c2, Vec2::splat(60.0), -PI / 2.0, -PI / 2.0 + arsenal.scan * TAU, Y);
    }
    if let Some((_, held)) = arsenal.lock {
        let end = -PI / 2.0 + (held / LOCK_TIME).min(1.0) * TAU;
        for r in [58.0, 59.0] {
            target_scope.arc(c2, Vec2::splat(r), -PI / 2.0, end, R);
        }
    }
    let focus_colour = match arsenal.focus.and_then(|e| targets.get(e).ok()) {
        Some((_, t)) if t.hostile() => R,
        Some(_) => Y,
        None => G,
    };
    target_scope.arc(c2, Vec2::splat(6.0), 0.0, TAU, focus_colour);
    target_scope.disc(c2, 1.5, focus_colour);
    // Heat, then the rocket, missile and EMP charges; the selected weapon's bar is outlined brighter.
    for i in 0..4 {
        let weapon = Weapon::ALL[i];
        let value = if i == 0 { arsenal.heat } else { arsenal.charge(weapon) };
        let value = value.clamp(0.0, 1.0);
        let x = 140.0 + i as f32 * 26.0;
        let (top, bottom) = (30.0, 126.0);
        let fill = if i == 0 && arsenal.overheated { R } else if i == 0 { Y } else { G };
        frame(target_scope, vec2(x, top), vec2(x + 14.0, bottom), if weapon == arsenal.selected { G } else { G_DIM });
        if value > 0.0 {
            let height = (bottom - top - 4.0) * value;
            target_scope.rect(vec2(x + 2.0, bottom - 2.0 - height), vec2(x + 12.0, bottom - 2.0), fill);
        }
    }

    // Screen 3: hull, shield and threat-wave bars, and a grid of keys that light with use.
    let systems = &mut gauges.screens[3];
    systems.clear();
    let bars = [
        (player.hull / 100.0, if player.hull < 35.0 { R } else { G }),
        (player.shield / 100.0, B),
        (hostiles as f32 / 6.0, R),
    ];
    systems.line(vec2(16.0, 118.0), vec2(120.0, 118.0), G_DIM);
    for (i, (value, color)) in bars.into_iter().enumerate() {
        let x = 24.0 + i as f32 * 32.0;
        frame(systems, vec2(x, 36.0), vec2(x + 16.0, 116.0), G_DIM);
        let value = value.clamp(0.0, 1.0);
        if value > 0.0 {
            systems.rect(vec2(x + 2.0, 114.0 - 76.0 * value), vec2(x + 14.0, 114.0), color);
        }
    }
    let selected = Weapon::ALL.iter().position(|&w| w == arsenal.selected);
    for row in 0..3 {
        for col in 0..4 {
            let index = row * 4 + col;
            let lit = match index {
                0..=3 => selected == Some(index),
                4 => arsenal.scanning.is_some(),
                5 => player.boost_cooldown <= 0.0,
                _ => false,
            };
            let (x, y) = (140.0 + col as f32 * 26.0, 40.0 + row as f32 * 22.0);
            frame(systems, vec2(x, y), vec2(x + 18.0, y + 14.0), if lit { G } else { G_DIM });
            if lit {
                systems.rect(vec2(x + 2.0, y + 2.0), vec2(x + 16.0, y + 12.0), [60, 255, 170, 110]);
            }
        }
    }

    for screen in &gauges.screens {
        screen.upload(&mut images);
    }
}

/// Red arcs round the reticle, one per recent hit, centred on the bearing the hit came from
/// (0 is dead ahead, clockwise to the right). Each fades over `ARC_LIFE`.
fn damage_arcs(
    time: Res<Time>,
    ship: Query<&Transform, With<Player>>,
    mut hits: MessageReader<PlayerHit>,
    mut arcs: ResMut<HitArcs>,
    mut gauges: ResMut<Gauges>,
    mut images: ResMut<Assets<Image>>,
) {
    let dt = time.delta_secs();
    arcs.0.retain_mut(|(_, age)| {
        *age += dt;
        *age < ARC_LIFE
    });
    arcs.0.extend(hits.read().map(|hit| (hit.from, 0.0)));
    let excess = arcs.0.len().saturating_sub(ARC_MAX);
    arcs.0.drain(..excess);

    let canvas = &mut gauges.arcs;
    canvas.clear();
    if let Ok(ship) = ship.single() {
        let c = Vec2::splat(80.0);
        for &(from, age) in &arcs.0 {
            let local = ship.rotation.inverse() * (from - ship.translation);
            let bearing = local.x.atan2(-local.z);
            let alpha = (255.0 * (1.0 - age / ARC_LIFE)) as u8;
            // Canvas angles run clockwise from 3 o'clock, so a bearing of 0 (the nose) is -PI/2.
            let (start, end) = (bearing - 0.28 - PI / 2.0, bearing + 0.28 - PI / 2.0);
            for r in [50.0, 51.0, 52.0] {
                canvas.arc(c, Vec2::splat(r), start, end, [255, 60, 50, alpha]);
            }
        }
    }
    canvas.upload(&mut images);
}

/// Screen-space reticle, lock boxes and lead indicator.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn markers(
    scale: Res<UiScale>,
    camera: Single<(&Camera, &GlobalTransform), With<MainCamera>>,
    ship: Query<(&Transform, &Player)>,
    arsenal: Res<Arsenal>,
    time: Res<Time>,
    targets: Query<(Entity, &Transform, &Target)>,
    mut boxes: Query<(&WorldBox, &mut Node, &mut Visibility, &mut BorderColor), (Without<ReticleNode>, Without<LeadMarker>)>,
    mut reticle: Query<&mut Node, (With<ReticleNode>, Without<LeadMarker>)>,
    mut lead: Query<(&mut Node, &mut Visibility), (With<LeadMarker>, Without<ReticleNode>)>,
) {
    let Ok((ship, player)) = ship.single() else { return };
    let (camera, eye) = *camera;
    let project = |at: Vec3| camera.world_to_viewport(eye, at).ok().map(|p| p / scale.0);
    // Same aim point the guns use, so the reticle and the bolts agree.
    let focus = arsenal
        .focus
        .and_then(|e| targets.get(e).ok())
        .map(|(_, transform, target)| (transform.translation, target.velocity));
    let aim = aim_point(ship, player.velocity, focus);
    if let (Ok(mut node), Some(at)) = (reticle.single_mut(), project(aim)) {
        (node.left, node.top) = (px(at.x - 48.0), px(at.y - 48.0));
    }

    let mut contacts: Vec<_> = targets
        .iter()
        .filter(|(_, t, target)| {
            (target.hostile()
                || target.kind == Kind::Truck && !target.scanned
                || target.kind == Kind::Police && t.translation.distance(ship.translation) < 75.0)
                && t.translation.distance(ship.translation) < 320.0
        })
        .collect();
    contacts.sort_by(|a, b| {
        a.1.translation.distance_squared(ship.translation).total_cmp(&b.1.translation.distance_squared(ship.translation))
    });
    let shown: Vec<_> = contacts
        .iter()
        .filter_map(|&(entity, transform, target)| {
            let centre = project(transform.translation)?;
            let edge = project(transform.translation + *eye.right() * target.radius)?;
            Some((entity, target, centre, centre.distance(edge).clamp(8.0, 240.0)))
        })
        .collect();
    for (slot, mut node, mut visibility, mut border) in &mut boxes {
        let Some(&(entity, target, centre, mut half)) = shown.get(slot.0) else {
            *visibility = Visibility::Hidden;
            continue;
        };
        let mut color = if target.hostile() { RED } else if target.kind == Kind::Truck { AMBER } else { Color::srgb(0.3, 0.65, 1.0) };
        if target.kind == Kind::Truck && target.scanned {
            color = if target.illegal { RED } else { GREEN };
        }
        // The missile lock box sweeps inward, then turns solid white.
        if let Some((locked, held)) = arsenal.lock
            && locked == entity
        {
            let progress = (held / LOCK_TIME).min(1.0);
            half *= 1.0 + (1.0 - progress) * 2.0;
            color = if progress >= 1.0 { Color::WHITE } else if (time.elapsed_secs() * 12.0) as u32 % 2 == 0 { AMBER } else { RED };
        }
        (node.left, node.top) = (px(centre.x - half), px(centre.y - half));
        (node.width, node.height) = (px(half * 2.0), px(half * 2.0));
        *border = BorderColor::all(color);
        *visibility = Visibility::Inherited;
    }

    // The marker sits where a bolt along the nose must meet the target, even when it is still.
    let lead_marker = focus.and_then(|(at, v)| lead_point(muzzle_centre(ship), player.velocity, at, v));
    let lead_point = lead_marker.and_then(project);
    if let Ok((mut node, mut visibility)) = lead.single_mut() {
        match lead_point {
            Some(at) => {
                (node.left, node.top) = (px(at.x - 7.0), px(at.y - 7.0));
                *visibility = Visibility::Inherited;
            }
            None => *visibility = Visibility::Hidden,
        }
    }
}

/// Target lock marker: a ring on the locked contact, or an arrow on the screen edge toward it.
fn lock_hud(
    scale: Res<UiScale>,
    camera: Single<(&Camera, &GlobalTransform), With<MainCamera>>,
    arsenal: Res<Arsenal>,
    targets: Query<&Transform, With<Target>>,
    mut hud: Query<(&LockHud, &mut Node, &mut Visibility, &mut UiTransform)>,
) {
    let (camera, eye) = *camera;
    let at = arsenal.tracked.filter(|_| arsenal.engaged).and_then(|e| targets.get(e).ok()).map(|t| t.translation);
    let (Some(at), Some(view)) = (at, camera.logical_viewport_size().map(|v| v / scale.0)) else {
        for (_, _, mut visibility, _) in &mut hud {
            *visibility = Visibility::Hidden;
        }
        return;
    };
    // Camera-space offset: x right, y up, z forward (negative when behind the lens).
    let offset = at - eye.translation();
    let (x, y, z) = (offset.dot(*eye.right()), offset.dot(*eye.up()), offset.dot(*eye.forward()));
    let on_screen = camera
        .world_to_viewport(eye, at)
        .ok()
        .map(|p| p / scale.0)
        .filter(|p| z > 0.0 && p.cmpge(Vec2::ZERO).all() && p.cmple(view).all());
    for (kind, mut node, mut visibility, mut turn) in &mut hud {
        match (kind, on_screen) {
            (LockHud::Ring, Some(p)) => {
                (node.left, node.top) = (px(p.x - 20.0), px(p.y - 20.0));
                *visibility = Visibility::Inherited;
            }
            (LockHud::Arrow, None) => {
                // Screen direction toward the contact; straight behind points down.
                let dir = Vec2::new(x, -y).try_normalize().unwrap_or(Vec2::Y);
                let half = view * 0.5 - Vec2::splat(24.0);
                let reach = (half.x / dir.x.abs().max(1e-6)).min(half.y / dir.y.abs().max(1e-6));
                let p = view * 0.5 + dir * reach;
                (node.left, node.top) = (px(p.x - 8.0), px(p.y - 8.0));
                // The node's corner points clockwise from north; aim it along `dir`.
                turn.rotation = Rot2::radians(dir.x.atan2(-dir.y) - std::f32::consts::FRAC_PI_4);
                *visibility = Visibility::Inherited;
            }
            _ => *visibility = Visibility::Hidden,
        }
    }
}

/// The active scanner's beam from the chin of the ship to its contact.
fn sensor_beam(
    state: Res<State<GameState>>,
    arsenal: Res<Arsenal>,
    ship: Query<&Transform, With<Player>>,
    targets: Query<&Transform, With<Target>>,
    mut gizmos: Gizmos,
) {
    if *state.get() != GameState::Playing {
        return;
    }
    if let Ok(ship) = ship.single()
        && let Some(Ok(target)) = arsenal.scanning.map(|e| targets.get(e))
    {
        let chin = ship.translation + ship.rotation * vec3(0.0, -1.0, -3.4);
        gizmos.line(chin, target.translation, LinearRgba::rgb(0.2, 3.0, 1.6));
    }
}

/// Rows in the F1 graphics panel; keep in step with `settings_overlay`'s `rows`.
const GRAPHICS_ROWS: usize = 13;

fn settings_overlay(
    keys: Res<ButtonInput<KeyCode>>,
    pads: Query<&Gamepad>,
    mut overlay: ResMut<Overlay>,
    mut settings: ResMut<GraphicsSettings>,
    mut ibl: ResMut<renderer::ibl::IblSettings>,
    mut label: Query<(&Label, &mut Text, &mut BackgroundColor)>,
) {
    let pad = |b| pads.iter().any(|p| p.just_pressed(b));
    if keys.just_pressed(KeyCode::F1) || pad(GamepadButton::Select) {
        overlay.open = !overlay.open;
    }
    if overlay.open {
        if keys.just_pressed(KeyCode::ArrowDown) || pad(GamepadButton::DPadDown) {
            overlay.row = (overlay.row + 1) % GRAPHICS_ROWS;
        }
        if keys.just_pressed(KeyCode::ArrowUp) || pad(GamepadButton::DPadUp) {
            overlay.row = (overlay.row + GRAPHICS_ROWS - 1) % GRAPHICS_ROWS;
        }
        let right = keys.just_pressed(KeyCode::ArrowRight) || pad(GamepadButton::DPadRight);
        let left = keys.just_pressed(KeyCode::ArrowLeft) || pad(GamepadButton::DPadLeft);
        if right || left {
            let step = if right { 1.0 } else { -1.0 };
            match overlay.row {
                0 => settings.bloom = (settings.bloom + step * 0.02).clamp(0.0, 0.6),
                1 => settings.fog = (settings.fog + step * 0.003).clamp(0.0, 0.06),
                2 => settings.exposure_ev = (settings.exposure_ev - step * 0.25).clamp(7.0, 12.0),
                3 => settings.contrast = (settings.contrast + step * 0.05).clamp(0.5, 1.5),
                4 => settings.saturation = (settings.saturation + step * 0.05).clamp(0.5, 1.5),
                5 => settings.shadows = right,
                6 => settings.ssao = right,
                7 => ibl.enabled = right,
                8 => ibl.intensity = (ibl.intensity + step * 100.0).clamp(0.0, 1500.0),
                9 => settings.reflections = right,
                10 => settings.volumetrics = right,
                11 => settings.vignette = right,
                _ => settings.rain = right,
            }
        }
    }
    let on = |v: bool| if v { "ON" } else { "OFF" };
    let rows = [
        format!("Bloom       {}", bar(settings.bloom / 0.6)),
        format!("Fog density {}", bar(settings.fog / 0.06)),
        format!("Exposure    {}", bar((12.0 - settings.exposure_ev) / 5.0)),
        format!("Contrast    {}", bar((settings.contrast - 0.5) / 1.0)),
        format!("Saturation  {}", bar((settings.saturation - 0.5) / 1.0)),
        format!("Shadows     {}", on(settings.shadows)),
        format!("SSAO        {}", on(settings.ssao)),
        format!("IBL         {}", on(ibl.enabled)),
        format!("IBL level   {}", bar(ibl.intensity / 1500.0)),
        format!("Reflections {}", on(settings.reflections)),
        format!("Volumetrics {}", on(settings.volumetrics)),
        format!("Vignette    {}", on(settings.vignette)),
        format!("Rain        {}", on(settings.rain)),
    ];
    debug_assert_eq!(rows.len(), GRAPHICS_ROWS);
    let body = if overlay.open {
        let lines: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{} {r}", if i == overlay.row { ">" } else { " " }))
            .collect();
        format!("GRAPHICS  (arrows, F1 closes)\n{}", lines.join("\n"))
    } else {
        String::new()
    };
    for (kind, mut text, mut background) in &mut label {
        if *kind == Label::Settings {
            background.0 = if overlay.open { Color::srgba(0.0, 0.03, 0.02, 0.88) } else { Color::NONE };
            if text.0 != body {
                text.0.clone_from(&body);
            }
        }
    }
}
