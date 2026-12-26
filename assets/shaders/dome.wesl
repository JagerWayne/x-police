// Hexagonal geodesic biodome, drawn additively from the inside.
import bevy_pbr::render::forward_io::VertexOutput;

// xyz = colour, w = time
@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> params: vec4<f32>;

// Distance to the nearest hexagon edge (0 on the edge) and the cell id.
fn hex(p: vec2<f32>) -> vec3<f32> {
    let s = vec2<f32>(1.0, 1.7320508);
    let a = p - s * floor(p / s) - s * 0.5;
    let q = p - s * 0.5;
    let b = q - s * floor(q / s) - s * 0.5;
    let g = select(b, a, dot(a, a) < dot(b, b));
    let d = abs(g);
    let edge = 0.5 - max(d.x, dot(d, s * 0.5));
    return vec3<f32>(edge, p - g);
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let n = normalize(in.world_position.xyz);
    let a = abs(n);
    // Cube-face projection avoids the pinching a latitude/longitude grid has at the zenith.
    var uv: vec2<f32>;
    if (a.y >= a.x && a.y >= a.z) {
        uv = n.xz / a.y;
    } else if (a.x >= a.z) {
        uv = n.zy / a.x + vec2<f32>(7.0, 0.0);
    } else {
        uv = n.xy / a.z + vec2<f32>(0.0, 7.0);
    }
    let h = hex(uv * 9.0);
    let line = smoothstep(0.035, 0.0, h.x);
    let flicker = fract(sin(dot(floor(h.yz * 10.0), vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let panel = step(0.965, flicker) * (0.5 + 0.5 * sin(params.w * 0.7 + flicker * 90.0));
    let low = 1.0 - smoothstep(0.0, 0.55, n.y);
    let glow = params.xyz * (line * (0.25 + low) + panel * 0.12 + low * low * 0.05);
    // Overcast sky behind the lattice, brightest at the horizon. Opaque: it has to
    // survive the fog volume in front of it.
    let sky = mix(vec3<f32>(0.30, 0.38, 0.46), vec3<f32>(0.11, 0.15, 0.20), smoothstep(0.0, 0.7, n.y));
    return vec4<f32>(sky + glow, 1.0);
}
