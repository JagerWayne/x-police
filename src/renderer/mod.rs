//! HDR camera, post effects, planar reflection, custom materials and graphics settings.

pub mod textures;
pub(crate) mod ibl;
mod instancing;
mod weather;

use weather::{HAZE_DENSITY, Weather};

use bevy::{
    anti_alias::fxaa::Fxaa,
    camera::{Exposure, Hdr, RenderTarget, primitives::Aabb, visibility::{RenderLayers, VisibilityRange, VisibilitySystems}},
    core_pipeline::{prepass::{DepthPrepass, NormalPrepass}, tonemapping::Tonemapping},
    gltf::GltfMaterialName,
    light::{DirectionalLightShadowMap, FogVolume, VolumetricFog, VolumetricLight},
    math::reflection_matrix,
    pbr::{ExtendedMaterial, MaterialExtension, ScreenSpaceAmbientOcclusion, ScreenSpaceAmbientOcclusionQualityLevel},
    post_process::{
        bloom::Bloom,
        effect_stack::{ChromaticAberration, Vignette},
    },
    prelude::*,
    render::{
        render_resource::{AsBindGroup, TextureFormat},
        view::{ColorGrading, DebandDither, Msaa},
    },
    shader::ShaderRef,
    ui_render::prelude::{MaterialNode, UiMaterial, UiMaterialPlugin},
    window::PrimaryWindow,
};

/// Seen by both the main and the mirror camera.
pub const WORLD_LAYER: usize = 0;
/// Reflective ground; hidden from the mirror so it never samples its own target.
pub const ROAD_LAYER: usize = 1;
/// Cockpit interior and HUD-only geometry, never reflected.
pub const COCKPIT_LAYER: usize = 2;

#[derive(Resource, Clone)]
pub struct GraphicsSettings {
    pub bloom: f32,
    pub fog: f32,
    pub exposure_ev: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub shadows: bool,
    pub ssao: bool,
    pub reflections: bool,
    pub volumetrics: bool,
    pub vignette: bool,
    pub rain: bool,
    /// Mirror camera size as a divisor of the window: 2 is half size.
    pub reflection_divisor: u32,
    /// Shadow maps for spotlights (searchlights, player lamp).
    pub spot_shadows: bool,
}

/// Phone (Android, or `XP_TOUCH` on PC for testing) gets the mobile preset; desktop values are unchanged.
pub fn phone() -> bool {
    crate::touch::enabled()
}

/// Largest mesh radius (m) that gets a distance cut-off; bigger meshes always draw and rely on fog.
const CULL_MAX_RADIUS: f32 = 60.0;

/// Phone draw distance: geometry past this is culled and fully fogged to black.
pub const VIEW_DISTANCE: f32 = 260.0;
/// Phone fog starts here and reaches full black at `VIEW_DISTANCE`.
/// Squared-exponential: 67% of the light left at 60 m, 26% at 110 m, 6% at 160 m, black by 225 m.
/// A linear ramp leaves lit windows bright until the end, where they snap off.
const FOG_DENSITY: f32 = 0.0105;

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            bloom: 0.09,
            fog: 0.007,
            exposure_ev: 9.0,
            contrast: 1.0,
            saturation: 1.0,
            shadows: false,
            ssao: false,
            reflections: !phone(),
            volumetrics: !phone(),
            vignette: true,
            rain: true,
            reflection_divisor: if phone() { 4 } else { 2 },
            spot_shadows: !phone(),
        }
    }
}

#[derive(Component)]
pub struct MainCamera;
#[derive(Component)]
pub struct MirrorCamera;

pub type WetMaterial = ExtendedMaterial<StandardMaterial, WetExtension>;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct WetExtension {
    #[texture(100)]
    #[sampler(101)]
    pub reflection: Handle<Image>,
    #[uniform(102)]
    pub params: Vec4,
}

impl MaterialExtension for WetExtension {
    fn fragment_shader() -> ShaderRef {
        "shaders/wet_road.wesl".into()
    }
}

/// Building facades: the shared tinted facade with lit windows that switch on their own slots.
pub type FacadeMaterial = ExtendedMaterial<StandardMaterial, WindowLights>;

// No data of its own: the shader reads the global clock. Declared bindless on desktop because a
// non-bindless extension turns bindless off for the whole facade material and costs ~15 fps.
// Android drops it: the base material may be non-bindless there while this one is bindless,
// and the layout then mismatches the allocator. Without `bindless` the whole material is plain.
#[derive(Asset, AsBindGroup, TypePath, Debug, Clone, Default)]
#[cfg_attr(not(target_os = "android"), data(50, Vec4, binding_array(101)))]
#[cfg_attr(target_os = "android", data(50, Vec4))]
#[cfg_attr(not(target_os = "android"), bindless(index_table(range(50..51), binding(100))))]
pub struct WindowLights {}

impl From<&WindowLights> for Vec4 {
    fn from(_: &WindowLights) -> Self {
        Vec4::ZERO
    }
}

impl MaterialExtension for WindowLights {
    fn fragment_shader() -> ShaderRef {
        "shaders/windows.wesl".into()
    }
}

#[cfg(test)]
mod window_tests {
    /// Rust mirror of `window_hash` in assets/shaders/windows.wesl.
    fn window_hash(a: u32, b: u32, c: u32) -> f32 {
        let mut h = a.wrapping_mul(374_761_393) ^ b.wrapping_mul(668_265_263) ^ c.wrapping_mul(2_246_822_519);
        h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
        ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
    }

    /// Seconds between one window's on/off rolls: 60 to 240, from the window's id.
    fn window_period(id: u32) -> f32 {
        60.0 + 180.0 * window_hash(id, 11, 0)
    }

    #[test]
    fn window_periods_stay_between_one_and_four_minutes() {
        let mut lowest = f32::MAX;
        let mut highest = f32::MIN;
        for id in 0..20_000u32 {
            let period = window_period(id);
            lowest = lowest.min(period);
            highest = highest.max(period);
            assert!((60.0..=240.0).contains(&period), "id {id} period {period}");
        }
        // The hash spreads windows across the whole range, not a narrow band.
        assert!(lowest < 65.0 && highest > 235.0, "range {lowest}..{highest}");
    }
}

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct DomeMaterial {
    #[uniform(0)]
    pub params: Vec4,
}

impl Material for DomeMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/dome.wesl".into()
    }

}

#[derive(Asset, AsBindGroup, TypePath, Debug, Clone)]
pub struct RainMaterial {
    #[uniform(0)]
    pub params: Vec4,
    /// x = share of streak columns drawn, set by the weather level.
    #[uniform(1)]
    pub weather: Vec4,
}

impl UiMaterial for RainMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/rain.wesl".into()
    }
}

#[derive(Resource)]
pub struct Reflection(pub Handle<Image>);

#[derive(Resource)]
pub struct Rain(pub Handle<RainMaterial>);

pub struct RendererPlugin;

impl Plugin for RendererPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ibl::IblPlugin,
            instancing::InstancingPlugin,
            MaterialPlugin::<WetMaterial>::default(),
            MaterialPlugin::<DomeMaterial>::default(),
            MaterialPlugin::<FacadeMaterial>::default(),
            UiMaterialPlugin::<RainMaterial>::default(),
        ))
        .init_resource::<GraphicsSettings>()
        .init_resource::<Weather>()
        .insert_resource(ClearColor(if phone() { Color::BLACK } else { Color::srgb(0.34, 0.41, 0.48) }))
        .insert_resource(DirectionalLightShadowMap { size: 2048 })
        .insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.55, 0.66, 0.78),
            brightness: 2300.0,
            ..default()
        })
        .add_systems(PreStartup, setup_cameras)
        .init_resource::<Strobes>()
        .add_systems(Update, (resize_reflection, apply_settings, animate_materials, visor_stress, limit_spot_shadows))
        .add_systems(Update, (weather::ease_weather, weather::apply_fog))
        .add_systems(Update, (boost_model_glow, pulse_strobes).chain())
        .add_systems(PostUpdate, sync_mirror.before(TransformSystems::Propagate));
    if phone() {
        app.add_systems(Update, (hide_dome, fog_standard_materials))
            .add_systems(PostUpdate, cull_by_distance.after(TransformSystems::Propagate).after(VisibilitySystems::CalculateBounds));
    }
    }
}

/// Phone: the frustum test ignores the far plane, so meshes get a distance cut-off at VIEW_DISTANCE
/// plus their own radius. Beyond that they are fully fogged anyway. Huge meshes are left alone.
fn cull_by_distance(
    mut commands: Commands,
    added: Query<(Entity, &Aabb, &GlobalTransform), (Added<Aabb>, Without<VisibilityRange>)>,
) {
    for (entity, aabb, global) in &added {
        let radius = global.radius_vec3a(aabb.half_extents);
        if radius > CULL_MAX_RADIUS {
            continue;
        }
        let end = VIEW_DISTANCE + radius;
        commands.entity(entity).insert(VisibilityRange { start_margin: 0.0..0.0, end_margin: end..end, use_aabb: true });
    }
}

/// Phone: some StandardMaterials opt out of fog (searchlight beams), so they would glow past the fog.
/// Fog is slight up close, so turning it on is harmless for near-field pieces such as the cockpit screen.
fn fog_standard_materials(
    mut materials: ResMut<Assets<StandardMaterial>>,
    added: Query<&MeshMaterial3d<StandardMaterial>, Added<MeshMaterial3d<StandardMaterial>>>,
) {
    for handle in &added {
        if materials.get(&handle.0).is_some_and(|m| !m.fog_enabled) {
            if let Some(mut material) = materials.get_mut(&handle.0) {
                material.fog_enabled = true;
            }
        }
    }
}

/// Phone: the biodome lies beyond VIEW_DISTANCE and its shader has no fog, so it is not drawn.
fn hide_dome(mut commands: Commands, added: Query<Entity, Added<MeshMaterial3d<DomeMaterial>>>) {
    for entity in &added {
        commands.entity(entity).insert(Visibility::Hidden);
    }
}

fn reflection_size(window: Option<&Window>, divisor: u32) -> Option<UVec2> {
    let size = window.map(|w| uvec2(w.physical_width(), w.physical_height()))?;
    // A minimized window reports zero; keep the old target instead.
    (size.x > 1 && size.y > 1).then(|| (size / divisor).max(UVec2::ONE))
}

fn new_target(images: &mut Assets<Image>, size: UVec2) -> Handle<Image> {
    images.add(Image::new_target_texture(size.x, size.y, TextureFormat::Rgba16Float, None))
}

fn haze() -> DistanceFog {
    if phone() {
        // Black fog of war: gone well before VIEW_DISTANCE, matching the black clear colour.
        return DistanceFog {
            color: Color::BLACK,
            falloff: FogFalloff::ExponentialSquared { density: FOG_DENSITY },
            ..default()
        };
    }
    DistanceFog {
        color: Color::srgb(0.3, 0.37, 0.43),
        falloff: FogFalloff::Exponential { density: HAZE_DENSITY },
        ..default()
    }
}

fn main_fog() -> VolumetricFog {
    VolumetricFog { ambient_intensity: 0.08, step_count: 48, jitter: 0.5, ..default() }
}

/// Ambient-only occlusion; the radius is in metres of view space, so the city needs more than the default.
fn ssao() -> ScreenSpaceAmbientOcclusion {
    ScreenSpaceAmbientOcclusion { quality_level: ScreenSpaceAmbientOcclusionQualityLevel::Medium, radius: 2.0, ..default() }
}

fn setup_cameras(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut rain: ResMut<Assets<RainMaterial>>,
    settings: Res<GraphicsSettings>,
) {
    let target = new_target(&mut images, uvec2(800, 450));
    commands.insert_resource(Reflection(target.clone()));
    commands.insert_resource(Rain(rain.add(RainMaterial { params: Vec4::ZERO, weather: Vec4::ZERO })));

    let projection = || {
        Projection::Perspective(PerspectiveProjection {
            fov: 72f32.to_radians(),
            far: if phone() { VIEW_DISTANCE + 10.0 } else { 1600.0 },
            ..default()
        })
    };

    commands.spawn((
        MainCamera,
        Camera3d::default(),
        projection(),
        Hdr,
        Msaa::Off,
        Fxaa::default(),
        Tonemapping::AcesFitted,
        Exposure { ev100: settings.exposure_ev },
        Bloom { intensity: settings.bloom, max_mip_dimension: if phone() { 256 } else { 512 }, ..Bloom::NATURAL },
        (
            Vignette { intensity: 0.75, radius: 0.8, smoothness: 3.0, ..default() },
            ChromaticAberration { intensity: 0.0, ..default() },
            ColorGrading::default(),
        ),
        main_fog(),
        haze(),
        Transform::from_xyz(0.0, 30.0, 200.0),
        RenderLayers::from_layers(&[WORLD_LAYER, ROAD_LAYER, COCKPIT_LAYER]),
        IsDefaultUiCamera,
    ));
    commands.spawn((
        MirrorCamera,
        Camera3d::default(),
        Camera { order: -2, invert_culling: true, ..default() },
        RenderTarget::Image(target.into()),
        projection(),
        Hdr,
        Msaa::Off,
        // Camera3d defaults to dither; the mirror has no tonemapping, so dither would be ignored.
        Tonemapping::None,
        DebandDither::Disabled,
        haze(),
        Exposure { ev100: settings.exposure_ev },
        Transform::default(),
        RenderLayers::layer(WORLD_LAYER),
    ));
    commands.spawn((
        FogVolume {
            fog_color: Color::srgb(0.45, 0.52, 0.55),
            density_factor: settings.fog,
            absorption: 0.0,
            scattering: 0.35,
            ..default()
        },
        Transform::from_xyz(0.0, 90.0, 0.0).with_scale(vec3(940.0, 190.0, 940.0)),
    ));
}

/// The camera mirrored across the ground plane y = 0, with an oblique near plane
/// on that plane so nothing below the street leaks into the reflection.
pub fn mirrored_view(camera: &Transform) -> (Transform, Vec4) {
    let mirrored = Transform::from_matrix(
        Mat4::from_mat3a(reflection_matrix(Vec3::Y)) * camera.to_matrix(),
    );
    let view_normal = (camera.rotation.inverse() * Vec3::NEG_Y).normalize();
    let height = camera.translation.y.max(0.2);
    (mirrored, view_normal.extend(-height))
}

fn sync_mirror(
    main: Single<(&Transform, &Projection), (With<MainCamera>, Without<MirrorCamera>)>,
    mirror: Single<(&mut Transform, &mut Projection, &mut Camera), With<MirrorCamera>>,
    settings: Res<GraphicsSettings>,
) {
    let (main_transform, main_projection) = main.into_inner();
    let (mut transform, mut projection, mut camera) = mirror.into_inner();
    camera.is_active = settings.reflections;
    let Projection::Perspective(main_projection) = main_projection else { return };
    let (mirrored, clip) = mirrored_view(main_transform);
    *transform = mirrored;
    *projection = Projection::Perspective(PerspectiveProjection {
        near_clip_plane: clip,
        ..main_projection.clone()
    });
}

fn resize_reflection(
    windows: Query<&Window, With<PrimaryWindow>>,
    settings: Res<GraphicsSettings>,
    mut reflection: ResMut<Reflection>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<WetMaterial>>,
    mut target: Single<&mut RenderTarget, With<MirrorCamera>>,
) {
    let Some(size) = reflection_size(windows.single().ok(), settings.reflection_divisor) else { return };
    if images.get(&reflection.0).is_none_or(|i| i.size() == size) {
        return;
    }
    let image = new_target(&mut images, size);
    **target = RenderTarget::Image(image.clone().into());
    let ids: Vec<_> = materials.ids().collect();
    for id in ids {
        if let Some(mut material) = materials.get_mut(id) {
            material.extension.reflection = image.clone();
        }
    }
    reflection.0 = image;
}

fn apply_settings(
    settings: Res<GraphicsSettings>,
    mut commands: Commands,
    camera: Single<(Entity, &mut Bloom, &mut Exposure, &mut Vignette, &mut ColorGrading), With<MainCamera>>,
    mut mirror: Single<&mut Exposure, (With<MirrorCamera>, Without<MainCamera>)>,
    mut suns: Query<(Entity, &mut DirectionalLight)>,
) {
    if !settings.is_changed() {
        return;
    }
    let (entity, mut bloom, mut exposure, mut vignette, mut grading) = camera.into_inner();
    bloom.intensity = settings.bloom;
    exposure.ev100 = settings.exposure_ev;
    mirror.ev100 = settings.exposure_ev;
    vignette.intensity = if settings.vignette { 0.75 } else { 0.0 };
    grading.midtones.contrast = settings.contrast;
    grading.global.post_saturation = settings.saturation;
    // SSAO needs its prepasses; removing all three stops them being drawn.
    if settings.ssao {
        commands.entity(entity).insert(ssao());
    } else {
        commands.entity(entity).remove::<(ScreenSpaceAmbientOcclusion, DepthPrepass, NormalPrepass)>();
    }
    // Fog density is written every frame by weather::apply_fog.
    if settings.volumetrics {
        commands.entity(entity).insert(main_fog());
    } else {
        commands.entity(entity).remove::<VolumetricFog>();
    }
    // Volumetric sun light needs a shadow map, so it follows both toggles.
    for (sun, mut light) in &mut suns {
        light.shadow_maps_enabled = settings.shadows;
        if settings.shadows && settings.volumetrics {
            commands.entity(sun).insert(VolumetricLight);
        } else {
            commands.entity(sun).remove::<VolumetricLight>();
        }
    }
}

/// Spotlights are spawned by world and player code, so each new one is cleared as it appears.
/// Only turns shadows off, so desktop keeps whatever each light was spawned with.
fn limit_spot_shadows(settings: Res<GraphicsSettings>, mut spots: Query<&mut SpotLight, Added<SpotLight>>) {
    if settings.spot_shadows {
        return;
    }
    for mut spot in &mut spots {
        spot.shadow_maps_enabled = false;
    }
}

fn animate_materials(
    time: Res<Time>,
    settings: Res<GraphicsSettings>,
    weather: Res<Weather>,
    mut wet: ResMut<Assets<WetMaterial>>,
    mut domes: ResMut<Assets<DomeMaterial>>,
    mut rain: ResMut<Assets<RainMaterial>>,
    rain_handle: Res<Rain>,
    view: Res<crate::player::ViewState>,
    state: Res<State<crate::GameState>>,
) {
    let t = time.elapsed_secs_wrapped();
    let strength = if settings.reflections { 1.0 } else { 0.0 };
    let ids: Vec<_> = wet.ids().collect();
    for id in ids {
        if let Some(mut m) = wet.get_mut(id) {
            // z = wetness: 1 is the mission default, higher pools more water.
            m.extension.params = vec4(strength, t, weather.level.max(0.0), 0.0);
        }
    }
    let ids: Vec<_> = domes.ids().collect();
    for id in ids {
        if let Some(mut m) = domes.get_mut(id) {
            m.params.w = t;
        }
    }
    if let Some(mut m) = rain.get_mut(&rain_handle.0) {
        let on = if settings.rain { 1.0 } else { 0.0 };
        let parked = matches!(
            state.get(),
            crate::GameState::Menu
                | crate::GameState::Briefing
                | crate::GameState::MissionComplete
                | crate::GameState::GameOver
        );
        let glass = if view.cockpit && !parked { on } else { 0.0 };
        m.params = vec4(t, on * 0.38, glass * 0.22, view.airspeed);
        m.weather = vec4(weather::rain_keep(weather.level), 0.0, 0.0, 0.0);
    }
}

/// Chromatic fringing that flares on each hit while hull or shield is under 30%.
fn visor_stress(
    state: Res<State<crate::GameState>>,
    players: Query<&crate::player::Player>,
    mut camera: Query<&mut ChromaticAberration, With<MainCamera>>,
) {
    let low = players.iter().any(|p| p.hull < 30.0 || p.shield < 30.0);
    let since_hit = players.iter().map(|p| p.since_hit).fold(f32::MAX, f32::min);
    let intensity = aberration(*state.get() == crate::GameState::Playing, low, since_hit);
    for mut ca in &mut camera {
        ca.intensity = intensity;
    }
}

fn aberration(playing: bool, low: bool, since_hit: f32) -> f32 {
    if playing && low { 0.03 * (1.0 - since_hit).clamp(0.0, 1.0) } else { 0.0 }
}

/// Police lightbar materials, pulsed red and blue in turn.
#[derive(Resource, Default)]
struct Strobes(Vec<(Handle<StandardMaterial>, LinearRgba, bool)>);

/// Blender's emission strengths are far below what an exposed HDR camera shows.
const MODEL_GLOW: f32 = 450.0;

fn boost_model_glow(
    added: Query<(&GltfMaterialName, &MeshMaterial3d<StandardMaterial>), Added<GltfMaterialName>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut done: Local<std::collections::HashSet<AssetId<StandardMaterial>>>,
    mut strobes: ResMut<Strobes>,
) {
    for (name, handle) in &added {
        // Instances share materials, so each is boosted once.
        if name.0 == "screen" || !done.insert(handle.id()) {
            continue;
        }
        let Some(mut material) = materials.get_mut(&handle.0) else {
            done.remove(&handle.id());
            continue;
        };
        material.emissive = material.emissive * MODEL_GLOW;
        material.emissive_exposure_weight = 1.0;
        if name.0.starts_with("strobe") {
            strobes.0.push((handle.0.clone(), material.emissive, name.0 == "strobe_red"));
        }
    }
}

fn pulse_strobes(time: Res<Time>, strobes: Res<Strobes>, mut materials: ResMut<Assets<StandardMaterial>>) {
    let red_turn = (time.elapsed_secs() * 3.0).fract() < 0.5;
    for (handle, glow, red) in &strobes.0 {
        if let Some(mut material) = materials.get_mut(handle) {
            material.emissive = if *red == red_turn { *glow } else { *glow * 0.04 };
        }
    }
}

/// Full-screen rain layer, drawn under the HUD.
pub fn rain_node(rain: &Rain) -> impl Bundle {
    (
        MaterialNode(rain.0.clone()),
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            ..default()
        },
        GlobalZIndex(-10),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preset_matches_platform() {
        let s = GraphicsSettings::default();
        assert!(!s.shadows && !s.ssao);
        assert_eq!(s.volumetrics, !phone());
        assert_eq!(s.spot_shadows, !phone());
        assert_eq!(s.reflection_divisor, if phone() { 4 } else { 2 });
    }

    #[test]
    fn aberration_only_flares_briefly_when_low() {
        assert_eq!(aberration(true, false, 0.0), 0.0);
        assert_eq!(aberration(true, true, 5.0), 0.0);
        assert!(aberration(true, true, 0.0) > 0.0);
        assert_eq!(aberration(false, true, 0.0), 0.0);
    }

    #[test]
    fn mirror_reflects_position_and_clips_at_ground() {
        let camera = Transform::from_xyz(3.0, 20.0, -5.0).looking_at(vec3(3.0, 0.0, -30.0), Vec3::Y);
        let (mirrored, clip) = mirrored_view(&camera);
        assert!(mirrored.translation.abs_diff_eq(vec3(3.0, -20.0, -5.0), 1e-4));
        // The point where the view ray meets the ground must lie on the clip plane.
        let ground = vec3(3.0, 0.0, -30.0);
        let in_view = camera.to_matrix().inverse().transform_point3(ground);
        assert!((clip.truncate().dot(in_view) + clip.w).abs() < 1e-3);
    }
}
