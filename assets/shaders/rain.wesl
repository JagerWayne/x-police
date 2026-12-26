// Screen-space rain streaks, plus droplets on the cockpit glass.
import bevy_ui_render::ui_vertex_output::UiVertexOutput;

// x = time, y = streak strength, z = droplet strength, w = airspeed 0..1
@group(1) @binding(0) var<uniform> params: vec4<f32>;
// x = share of streak columns drawn (weather density)
@group(1) @binding(1) var<uniform> weather: vec4<f32>;

fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(41.3, 289.1))) * 45758.5453);
}

fn streaks(uv: vec2<f32>, columns: f32, speed: f32, length: f32) -> f32 {
    let slanted = vec2<f32>(uv.x + uv.y * 0.08, uv.y);
    let col = floor(slanted.x * columns);
    let seed = hash(vec2<f32>(col, columns));
    let y = fract(slanted.y * 0.9 - params.x * speed * (0.7 + seed * 0.6) + seed);
    let x = abs(fract(slanted.x * columns) - 0.5);
    return smoothstep(0.08, 0.0, x) * smoothstep(length, 0.0, y) * step(1.0 - weather.x, seed);
}

// Drops that sit on the glass and slide down, faster with airspeed.
fn droplets(uv: vec2<f32>) -> f32 {
    let grid = vec2<f32>(26.0, 12.0);
    var p = uv * grid;
    let col = floor(p.x);
    p.y -= params.x * (0.15 + params.w * 2.5) * (0.3 + hash(vec2<f32>(col, 3.0)));
    let cell = floor(p);
    let seed = hash(cell);
    let centre = vec2<f32>(0.3 + 0.4 * hash(cell + 1.7), 0.5);
    let d = (fract(p) - centre) * vec2<f32>(1.0, 0.7);
    let r = 0.04 + 0.06 * seed;
    let body = smoothstep(r, r * 0.6, length(d));
    let rim = smoothstep(r * 0.4, r, length(d));
    let tail = smoothstep(0.025, 0.0, abs(d.x)) * step(d.y, 0.0) * smoothstep(-0.45, 0.0, d.y);
    return (body * (0.25 + rim) + tail * 0.3) * step(0.72, seed);
}

@fragment
fn fragment(in: UiVertexOutput) -> @location(0) vec4<f32> {
    let rain = streaks(in.uv, 110.0, 1.6, 0.16) * 0.55 + streaks(in.uv, 190.0, 1.1, 0.1) * 0.35;
    // Keep the centre of the view clearer than the edges.
    let edge = smoothstep(0.05, 0.6, distance(in.uv, vec2<f32>(0.5)));
    let alpha = rain * params.y * (0.25 + 0.75 * edge) + droplets(in.uv) * params.z * edge;
    return vec4<f32>(0.55, 0.72, 0.8, clamp(alpha, 0.0, 0.55));
}
