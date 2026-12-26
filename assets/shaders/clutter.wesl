// Rooftop clutter: each piece gets a muted tint and brightness from its MeshTag seed.
// Pieces share one mesh and material, so the seed is the only per-instance input.
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_functions::get_tag,
};

fn tag_hash(v: u32) -> f32 {
    var h = v * 2246822519u;
    h = (h ^ (h >> 15u)) * 3266489917u;
    return f32((h ^ (h >> 16u)) & 0xffffu) / 65535.0;
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    let tag = get_tag(in.instance_index);
    // Grey concrete through faded rust, never a bright colour.
    let hue = tag_hash(tag);
    let tint = mix(vec3<f32>(0.85, 0.85, 0.86), vec3<f32>(0.95, 0.8, 0.66), hue);
    let shade = 0.82 + 0.3 * tag_hash(tag ^ 0x9e3779b9u);
    let base = pbr_input.material.base_color;
    pbr_input.material.base_color = vec4<f32>(base.rgb * tint * shade, base.a);

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
