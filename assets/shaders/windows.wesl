// Facade windows: each glass cell is lit or dark on its own random slot, switched instantly.
// Mirrors `window_period` and `window_hash` in src/renderer/mod.rs.
import bevy_pbr::render::{
    forward_io::{VertexOutput, FragmentOutput},
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{apply_pbr_lighting, main_pass_post_lighting_processing},
    mesh_view_bindings::globals,
};

fn window_hash(a: u32, b: u32, c: u32) -> f32 {
    var h = (a * 374761393u) ^ (b * 668265263u) ^ (c * 2246822519u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    return f32((h ^ (h >> 16u)) & 0xffffu) / 65535.0;
}

fn bits(v: f32) -> u32 {
    return bitcast<u32>(i32(floor(v)));
}

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) is_front: bool) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    // Same glass layout as the facade texture: 8x8 cells, framed glass with a mullion.
    let uv8 = in.uv * 8.0;
    let f = fract(uv8);
    let glass = f.x >= 0.2 && f.x < 0.8 && f.y >= 0.25 && f.y < 0.7 && !(f.x >= 0.44 && f.x < 0.56);

    var lit = vec3<f32>(0.0);
    if glass {
        // Identity: the 6 m street block and storey the wall is on, then the window cell.
        let block = window_hash(bits(in.world_position.x / 6.0), bits(in.world_position.z / 6.0), bits(in.world_position.y / 3.2));
        let key = u32(block * 65535.0);
        let id = window_hash(key, bits(uv8.x), bits(uv8.y));
        let idk = u32(id * 65535.0);
        // Period 60..240 s, phase within the period, and one random on/off roll per slot.
        let period = 60.0 + 180.0 * window_hash(idk, 11u, 0u);
        let phase = period * window_hash(idk, 23u, 0u);
        let slot = floor((globals.time + phase) / period);
        let on = window_hash(idk, bitcast<u32>(i32(slot)), 5u) < 0.28;
        // Muted room colours: warm, neutral, cool.
        let pick = window_hash(idk, 9u, 0u);
        var room = vec3<f32>(1.0, 0.74, 0.46);
        if pick > 0.66 {
            room = vec3<f32>(0.62, 0.8, 1.0);
        } else if pick > 0.33 {
            room = vec3<f32>(1.0, 0.9, 0.78);
        }
        let level = 0.4 + 0.6 * window_hash(idk, 13u, 0u);
        if on {
            // Bright enough to bloom; 600 is display white.
            lit = room * level * 2600.0;
        }
    }
    pbr_input.material.emissive = vec4<f32>(lit, 1.0);

    var out: FragmentOutput;
    out.color = apply_pbr_lighting(pbr_input);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
