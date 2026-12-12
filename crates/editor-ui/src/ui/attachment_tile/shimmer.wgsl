struct Parameters {
    frame: vec4<f32>,
    sweep: vec4<f32>,
}

@group(0) @binding(0) var<uniform> parameters: Parameters;

@fragment
fn attachment_shimmer(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let sweep = parameters.sweep;
    let center = sweep.x + sweep.y * fract(parameters.frame.z / sweep.z);
    let position = (uv.x + 1.0 - uv.y) * 0.5;
    let light = 1.0 - smoothstep(0.0, sweep.w, abs(position - center));
    return vec4<f32>(vec3<f32>(0.24 * light), mix(0.09, 0.24, light));
}
