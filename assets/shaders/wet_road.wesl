// Wet asphalt: normal PBR lighting plus the half-resolution planar reflection.
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::view,
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
};

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var reflection_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var reflection_sampler: sampler;
// x = strength, y = time, z = wetness (1 is the mission default)
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var<uniform> params: vec4<f32>;

fn hash(p: vec2<f32>) -> vec2<f32> {
    let q = vec2<f32>(dot(p, vec2<f32>(127.1, 311.7)), dot(p, vec2<f32>(269.5, 183.3)));
    return fract(sin(q) * 43758.5453);
}

// Expanding raindrop rings, returned as a horizontal normal offset.
fn ripples(p: vec2<f32>, time: f32) -> vec2<f32> {
    let cell = floor(p);
    var offset = vec2<f32>(0.0);
    for (var x = -1; x <= 1; x++) {
        for (var y = -1; y <= 1; y++) {
            let c = cell + vec2<f32>(f32(x), f32(y));
            let h = hash(c);
            let d = p - (c + h);
            let age = fract(time * 0.8 + h.x * 7.0);
            let r = length(d);
            let ring = sin((r - age) * 30.0) * smoothstep(0.12, 0.0, abs(r - age)) * (1.0 - age);
            offset += d / max(r, 0.001) * ring;
        }
    }
    return offset;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);
    let wet = clamp(params.z, 0.0, 2.0);
    // Standing water smooths the surface; dry asphalt is rougher than the baked value.
    pbr_input.material.perceptual_roughness *= mix(1.3, 1.0, clamp(wet, 0.0, 1.0));
    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);

    let roughness = pbr_input.material.perceptual_roughness;
    let puddle = 1.0 - smoothstep(0.08, 0.2 + 0.35 * wet, roughness);
    // Reflections off (strength 0) add nothing, so skip the ripples and the five samples.
    if params.x > 0.0 {
        let world = in.world_position.xyz;
        let ripple = ripples(world.xz * 0.9, params.y) * puddle;
        // The baked normal map supplies the fine asphalt distortion.
        let perturb = (pbr_input.N.xz - in.world_normal.xz) * 0.015 + ripple * 0.006;

        let uv = (in.position.xy - view.viewport.xy) / view.viewport.zw + perturb;
        let to_eye = normalize(view.world_position - world);
        let fresnel = 0.04 + 0.96 * pow(1.0 - clamp(to_eye.y, 0.0, 1.0), 5.0);

        let spread = vec2<f32>(0.0012, 0.006) * roughness;
        var reflected = vec3<f32>(0.0);
        for (var i = -2; i <= 2; i++) {
            let at = clamp(uv + spread * f32(i), vec2<f32>(0.001), vec2<f32>(0.999));
            reflected += textureSampleLevel(reflection_texture, reflection_sampler, at, 0.0).rgb;
        }
        reflected /= 5.0;

        let amount = params.x * 0.65 * mix(0.25, 1.0, puddle) * clamp(fresnel * 5.0, 0.12, 1.0) * mix(0.7, 1.0, wet);
        out.color = vec4<f32>(out.color.rgb + reflected * amount, out.color.a);
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
