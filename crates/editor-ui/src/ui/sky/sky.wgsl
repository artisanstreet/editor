struct Parameters {
    parameters: array<vec4<f32>, 10>,
}

@group(0) @binding(0) var<uniform> params: Parameters;

struct Input {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

fn srgb(linear_rgb: vec3<f32>) -> vec3<f32> {
    let low = linear_rgb * 12.92;
    let high = 1.055 * pow(max(linear_rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear_rgb <= vec3<f32>(0.0031308));
}

fn lab_srgb(lab: vec3<f32>) -> vec3<f32> {
    var lms = vec3<f32>(
        lab.x + 0.3963377774 * lab.y + 0.2158037573 * lab.z,
        lab.x - 0.1055613458 * lab.y - 0.0638541728 * lab.z,
        lab.x - 0.0894841775 * lab.y - 1.2914855480 * lab.z,
    );
    lms = lms * lms * lms;
    let linear_rgb = vec3<f32>(
        4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
        -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
        -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z,
    );
    return srgb(max(linear_rgb, vec3<f32>(0.0)));
}

fn gradient_segment(
    a: vec3<f32>,
    b: vec3<f32>,
    slope_a: vec3<f32>,
    slope_b: vec3<f32>,
    width: f32,
    position: f32,
) -> vec3<f32> {
    let t = clamp(position / width, 0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    return (2.0 * t3 - 3.0 * t2 + 1.0) * a
        + (t3 - 2.0 * t2 + t) * width * slope_a
        + (-2.0 * t3 + 3.0 * t2) * b
        + (t3 - t2) * width * slope_b;
}

fn sky_color(altitude: f32) -> vec3<f32> {
    let p0 = params.parameters[2].xyz;
    let p1 = params.parameters[3].xyz;
    let p2 = params.parameters[4].xyz;
    let p3 = params.parameters[5].xyz;
    let p4 = params.parameters[6].xyz;
    let m0 = (p1 - p0) / 0.24;
    let m1 = (p2 - p0) / 0.46;
    let m2 = (p3 - p1) / 0.44;
    let m3 = (p4 - p2) / 0.42;
    let m4 = (p4 - p3) / 0.20;
    var lab: vec3<f32>;
    if altitude < 0.24 {
        lab = gradient_segment(p0, p1, m0, m1, 0.24, altitude);
    } else if altitude < 0.46 {
        lab = gradient_segment(p1, p2, m1, m2, 0.22, altitude - 0.24);
    } else if altitude < 0.68 {
        lab = gradient_segment(p2, p3, m2, m3, 0.22, altitude - 0.46);
    } else {
        lab = gradient_segment(p3, p4, m3, m4, 0.20, altitude - 0.68);
    }
    return lab_srgb(lab);
}

fn screen_noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

fn hash(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}

fn noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    var f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(cell), hash(cell + vec2<f32>(1.0, 0.0)), f.x),
        mix(hash(cell + vec2<f32>(0.0, 1.0)), hash(cell + vec2<f32>(1.0, 1.0)), f.x),
        f.y,
    );
}

@fragment
fn winter_sky(input: Input) -> @location(0) vec4<f32> {
    let own = params.parameters[0].xy;
    let frame = params.parameters[9];
    let scale = params.parameters[0].w;
    var size = own;
    var uv = input.uv;
    if frame.z > 0.0 {
        size = frame.zw * scale;
        uv = (input.uv * own + frame.xy * scale) / size;
    }
    let sunlight = params.parameters[7].rgb;
    let time = params.parameters[0].z;
    let unit = min(size.x, size.y * 1.4);
    let x = (uv.x - 0.5) * size.x / unit;
    let y = (uv.y - params.parameters[8].x) * size.y / unit;
    let altitude = 0.16 * x * x - y;
    let pixel = 1.0 / unit;
    let background = params.parameters[1].rgb;
    let above = smoothstep(-pixel, pixel * 1.5, altitude);
    let gradient = 0.88 - max(altitude, 0.0) * 2.2;
    var color = background;
    if altitude > -pixel {
        color = mix(background, sky_color(gradient), above);
    }
    if abs(altitude) < 0.06 {
        let burn_time = time * 0.55;
        let coarse = noise(vec2<f32>(x * 22.0 - burn_time * 0.3, burn_time * 0.4));
        let serration = noise(vec2<f32>(x * 100.0 - burn_time * 0.5, burn_time * 1.4));
        let chatter = noise(vec2<f32>(x * 270.0 + burn_time * 0.8, burn_time * 3.7));
        let warp = (coarse - 0.5) * 0.0012 + (chatter - 0.5) * 0.0006;
        let distance_to_rim = altitude + warp;
        let reach = 0.0010 + serration * serration * serration * 0.005;
        let flame = noise(vec2<f32>(x * 180.0 + coarse - 0.5, altitude * 180.0 - burn_time * 2.5));
        let burn = exp(-abs(distance_to_rim) / reach) * smoothstep(0.25, 0.85, flame)
            * (1.0 - smoothstep(0.004, 0.009, distance_to_rim))
            * smoothstep(-0.003, 0.001, distance_to_rim);
        let rim = exp(-abs(distance_to_rim) * 1000.0) * (0.85 + chatter * 0.12)
            * (0.95 + serration * 0.10);
        let glow = exp(-abs(distance_to_rim) * 150.0) * 0.20;
        let sun = exp(-x * x * 35.0) * exp(-abs(distance_to_rim) * 140.0) * 0.10;
        color += sunlight * (rim * 0.70 + burn * 0.40 + glow * 0.40 + sun);
        color += sky_color(0.68) * (glow * 0.40 + burn * 0.50);
    }
    let edge = smoothstep(0.0, 0.13, uv.x) * smoothstep(0.0, 0.13, 1.0 - uv.x)
        * smoothstep(0.0, 0.12, uv.y) * smoothstep(0.0, 0.16, 1.0 - uv.y);
    color = mix(params.parameters[1].rgb, color, edge);
    let screen_pixel = floor(vec2<f32>(uv.x * size.x, (1.0 - uv.y) * size.y));
    let dither = vec3<f32>(
        screen_noise(screen_pixel),
        screen_noise(screen_pixel + vec2<f32>(17.0, 59.0)),
        screen_noise(screen_pixel + vec2<f32>(43.0, 11.0)),
    ) - 0.5;
    let edge_pixel = min(min(uv.x, 1.0 - uv.x) * size.x, min(uv.y, 1.0 - uv.y) * size.y);
    color = max(color + dither / 255.0 * smoothstep(0.0, 1.0, edge_pixel), vec3<f32>(0.0));
    let radius = params.parameters[7].w * params.parameters[0].w;
    let corner = abs((uv - 0.5) * size) - size * 0.5 + radius;
    let distance = length(max(corner, vec2<f32>(0.0))) + min(max(corner.x, corner.y), 0.0) - radius;
    let coverage = clamp(0.5 - distance, 0.0, 1.0);
    return vec4<f32>(color * coverage, coverage);
}
