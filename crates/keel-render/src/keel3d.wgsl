struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,       // xyz = pos, w = time_sec
    fog_color: vec4<f32>,        // rgb = deep fog, w = caustic_strength
    sky_fog_color: vec4<f32>,    // rgb = upper water scatter, w = fog_density
    light_dir_boost: vec4<f32>,  // xyz = sun dir, w = boost_factor (0..1)
    zone_fx: vec4<f32>,          // rgb = zone depth glow, w = overhead shaft strength
    sun: vec4<f32>,
    sky_light: vec4<f32>,        // soft light on faces that look up
    ground_light: vec4<f32>,     // and on faces that look down
};

struct MaterialUniform {
    base_color: vec4<f32>,         // rgba
    emissive_and_metal: vec4<f32>, // rgb = emissive factor, w = metallic
    roughness_and_flags: vec4<f32>, // x = roughness, y = has_normal_map, z = has_emissive_map, w = grain tiles per uv unit
};

@group(0) @binding(0)
var<uniform> cam: CameraUniform;

@group(1) @binding(0)
var<uniform> mat: MaterialUniform;
@group(1) @binding(1)
var base_tex: texture_2d<f32>;
@group(1) @binding(2)
var normal_tex: texture_2d<f32>;
@group(1) @binding(3)
var emissive_tex: texture_2d<f32>;
@group(1) @binding(4)
var mat_sampler: sampler;
@group(1) @binding(5)
var grain_tex: texture_2d<f32>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) color: vec3<f32>,
    @location(5) emissive: f32,
};

struct InstanceIn {
    @location(6) m0: vec4<f32>,
    @location(7) m1: vec4<f32>,
    @location(8) m2: vec4<f32>,
    @location(9) m3: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) world_tangent: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) color: vec3<f32>,
    @location(5) emissive: f32,
    @location(6) @interpolate(flat) scale: f32, // of the placed model
};

fn caustic_wave(p: vec2<f32>, t: f32) -> f32 {
    let a = sin(p.x * 0.42 + t * 1.15 + cos(p.y * 0.37 - t * 0.85));
    let b = cos(p.y * 0.51 - t * 0.95 + sin(p.x * 0.31 + t * 0.72));
    let ridge = 1.0 - abs(a + b) * 0.5;
    return pow(clamp(ridge, 0.0, 1.0), 5.0);
}

// Water stays clear for the first metres, so the hero and nearby scenery keep
// their full contrast. Beyond that the haze builds a little faster.
fn haze_metres(dist: f32) -> f32 {
    return max(dist - 10.0, 0.0) * 1.3;
}

// Fine stone grain for surfaces larger than their texture can cover. Its mips
// settle on mid grey, so it fades out with distance instead of shimmering.
// A model placed at twice its size needs twice the tiles.
fn grain(uv: vec2<f32>, scale: f32) -> f32 {
    let tiles = mat.roughness_and_flags.w * scale;
    return 1.0 + (textureSample(grain_tex, mat_sampler, uv * tiles).r - 0.5) * 1.1 * min(tiles, 1.0);
}

@vertex
fn vs_main(v: VertexIn, inst: InstanceIn) -> VertexOut {
    let model = mat4x4<f32>(inst.m0, inst.m1, inst.m2, inst.m3);
    let world_pos4 = model * vec4<f32>(v.position, 1.0);
    let normal_mat = mat3x3<f32>(inst.m0.xyz, inst.m1.xyz, inst.m2.xyz);

    var out: VertexOut;
    out.clip_pos = cam.view_proj * world_pos4;
    out.world_pos = world_pos4.xyz;
    out.world_normal = normalize(normal_mat * v.normal);
    let wt = normalize(normal_mat * v.tangent.xyz);
    out.world_tangent = vec4<f32>(wt, v.tangent.w);
    out.uv = v.uv;
    out.color = v.color;
    out.emissive = v.emissive;
    out.scale = length(inst.m2.xyz);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let base_sample = textureSample(base_tex, mat_sampler, in.uv);
    let albedo = base_sample.rgb * mat.base_color.rgb * in.color;

    let n_geom = normalize(in.world_normal);
    var n = n_geom;
    if mat.roughness_and_flags.y > 0.5 {
        let t_raw = normalize(in.world_tangent.xyz);
        let t = normalize(t_raw - n_geom * dot(n_geom, t_raw));
        let b = cross(n_geom, t) * in.world_tangent.w;
        let map_n = textureSample(normal_tex, mat_sampler, in.uv).xyz * 2.0 - vec3<f32>(1.0);
        n = normalize(t * map_n.x + b * map_n.y + n_geom * map_n.z);
    }

    let view_vec = cam.camera_pos.xyz - in.world_pos;
    let dist = length(view_vec);
    let view_dir = view_vec / max(dist, 0.0001);
    let light_dir = normalize(cam.light_dir_boost.xyz);
    let half_vec = normalize(light_dir + view_dir);

    let ndl = max(dot(n, light_dir), 0.0);
    let ndv = max(dot(n, view_dir), 0.0);
    let ndh = max(dot(n, half_vec), 0.0);

    let metallic = clamp(mat.emissive_and_metal.w, 0.0, 1.0);
    let roughness = clamp(mat.roughness_and_flags.x, 0.08, 1.0);
    let shininess = mix(128.0, 10.0, roughness * roughness);
    let spec_pow = pow(ndh, shininess) * mix(0.22, 1.65, metallic);
    let spec_tint = mix(vec3<f32>(0.52, 0.80, 0.96), albedo * 1.15, metallic);

    // Deep cathedral blue shadows: darker cobalt floor of the hemisphere, crisp overhead skylight
    let hemi_t = n.y * 0.5 + 0.5;
    let sky_hemi = mix(cam.ground_light.rgb, cam.sky_light.rgb, hemi_t * hemi_t);
    let diffuse = albedo * (1.0 - metallic * 0.68) * (sky_hemi + cam.sun.rgb * pow(ndl, 1.35));
    let specular = spec_tint * spec_pow * (0.35 + 0.65 * ndl);

    // Hard silver-blue Fresnel rim separating dark sculpted titanium from deep water
    let fresnel = pow(1.0 - ndv, 3.6);
    let rim_color = mix(vec3<f32>(0.10, 0.42, 0.64), vec3<f32>(0.58, 0.82, 0.96), metallic);
    let rim = rim_color * fresnel * (0.20 + 0.48 * metallic);

    // Subtle animated underwater caustics on upward surfaces
    let t = cam.camera_pos.w;
    let c1 = caustic_wave(in.world_pos.xz * 0.55, t);
    let c2 = caustic_wave(in.world_pos.xz * 1.05 + vec2<f32>(7.3, -4.1), t * 1.25);
    let up_mask = pow(max(n.y, 0.0), 2.0);
    let caustic_fade = exp(-dist * 0.024) * cam.fog_color.w;
    let caustics = vec3<f32>(0.22, 0.66, 0.86) * ((c1 * 0.60 + c2 * 0.40) * up_mask * caustic_fade * 0.55);

    // Strong overhead volumetric light shafts falling on upward faces in soft drifting bands
    let shaft_bands = pow(0.5 + 0.5 * sin(in.world_pos.x * 0.21 + in.world_pos.z * 0.047 + sin(t * 0.27) * 1.6), 6.0);
    let shaft_mask = pow(max(n.y, 0.0), 3.0) * exp(-dist * 0.018);
    let shafts = vec3<f32>(0.30, 0.64, 0.88) * (shaft_bands * shaft_mask * cam.zone_fx.w * 0.42);

    // Rich glowing amber & cyan emissive accents popping against dark cathedral stone
    var emissive_rgb = albedo * (in.emissive * 1.6);
    if mat.roughness_and_flags.z > 0.5 {
        let em_sample = textureSample(emissive_tex, mat_sampler, in.uv).rgb;
        emissive_rgb = emissive_rgb + em_sample * mat.emissive_and_metal.rgb * 2.55;
    }

    let lit = (diffuse + specular + rim + caustics + shafts) * grain(in.uv, in.scale) + emissive_rgb;

    // Deep cathedral volumetric depth fog (moody navy-teal, never milky)
    let view_y = clamp(-view_dir.y * 0.5 + 0.5, 0.0, 1.0);
    // Warm amber depth glow rising from below in the deepest zone
    let depth_glow = cam.zone_fx.rgb * pow(1.0 - view_y, 3.0) * 0.24;
    let water_fog = mix(cam.fog_color.rgb, cam.sky_fog_color.rgb, pow(view_y, 1.5)) + depth_glow;
    let density = cam.sky_fog_color.w;
    let fog_factor = clamp(1.0 - exp(-haze_metres(dist) * density), 0.0, 0.96);
    let final_rgb = mix(lit, water_fog, fog_factor);

    // Filmic ACES-like shoulder preserving deep blacks and bright amber emissives
    let a = final_rgb * (final_rgb * 2.51 + vec3<f32>(0.03));
    let b = final_rgb * (final_rgb * 2.43 + vec3<f32>(0.59)) + vec3<f32>(0.14);
    return vec4<f32>(clamp(a / b, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// On tile-based GPUs interpolate smooth light, scatter and fog across
// triangles. Retain textured albedo, emission and moving light on the surface.
struct LitVertex {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) diffuse: vec3<f32>,
    @location(2) fill: vec3<f32>,
    @location(3) water: vec4<f32>,
    @location(4) @interpolate(flat) scale: f32,
};

@vertex
fn vs_mobile(v: VertexIn, inst: InstanceIn) -> LitVertex {
    let model = mat4x4<f32>(inst.m0, inst.m1, inst.m2, inst.m3);
    let p = model * vec4<f32>(v.position, 1.0);
    let n = normalize((model * vec4<f32>(v.normal, 0.0)).xyz);
    let eye = cam.camera_pos.xyz - p.xyz;
    let dist = length(eye);
    let dir = eye / max(dist, 0.0001);
    let light = normalize(cam.light_dir_boost.xyz);
    let metal = clamp(mat.emissive_and_metal.w, 0.0, 1.0);
    let sun = max(0.0, dot(n, light));
    let hemi = n.y * 0.5 + 0.5;
    let sky = mix(cam.ground_light.rgb, cam.sky_light.rgb, hemi * hemi);
    let diffuse = (1.0 - metal * 0.68) * (sky + cam.sun.rgb * sun * sqrt(sun));
    let grazing = 1.0 - max(dot(n, dir), 0.0);
    let rim = mix(vec3<f32>(0.02, 0.084, 0.128), vec3<f32>(0.39, 0.56, 0.65), metal)
        * grazing * grazing * grazing * grazing;
    let shine = max(dot(n, normalize(light + dir)), 0.0);
    let spec = pow(shine, 100.0 - 75.0 * clamp(mat.roughness_and_flags.x, 0.08, 1.0))
        * (0.12 + metal * 0.55) * vec3<f32>(0.52, 0.8, 0.96);
    let up = max(n.y, 0.0);
    let t = cam.camera_pos.w;
    let bands = 0.5 + 0.5 * sin(p.x * 0.21 + p.z * 0.047 + sin(t * 0.27) * 1.6);
    let shaft = bands * bands * bands * up * cam.zone_fx.w * 0.32;
    let scatter = up * up * exp(-dist * 0.024);
    let y = clamp(0.5 - dir.y * 0.5, 0.0, 1.0);
    let fog = mix(cam.fog_color.rgb, cam.sky_fog_color.rgb, y * sqrt(y))
        + cam.zone_fx.rgb * (1.0 - y) * (1.0 - y) * (1.0 - y) * 0.24;
    let trans = exp(-haze_metres(dist) * cam.sky_fog_color.w);
    var out: LitVertex;
    out.clip_pos = cam.view_proj * p;
    out.uv = v.uv;
    out.diffuse = mat.base_color.rgb * v.color * (diffuse + vec3<f32>(v.emissive * 1.6)) * trans;
    out.fill = (rim + spec + vec3<f32>(0.3, 0.64, 0.88) * shaft * scatter) * trans + fog * (1.0 - trans);
    out.water = vec4<f32>(p.xz * 0.055 + t * vec2<f32>(0.09, -0.075),
        scatter * cam.fog_color.w * trans * 0.32, trans);
    out.scale = length(inst.m2.xyz);
    return out;
}

@fragment
fn fs_mobile(in: LitVertex) -> @location(0) vec4<f32> {
    let base = textureSample(base_tex, mat_sampler, in.uv).rgb;
    let emission = textureSample(emissive_tex, mat_sampler, in.uv).rgb * mat.emissive_and_metal.rgb;
    let wave = abs(fract(in.water.xy + 0.12 * sin(in.water.yx * 6.28)) - 0.5);
    let ridge = max(0.0, 1.0 - 8.0 * abs(wave.x + wave.y - 0.5));
    // Grain shapes the light on the surface, and fades with it into the haze.
    let c = (base * in.diffuse + in.fill + vec3<f32>(0.22, 0.66, 0.86) * ridge * ridge * in.water.z)
        * mix(1.0, grain(in.uv, in.scale), in.water.w) + emission * (in.water.w * 2.55);
    let film = clamp((c * (2.51 * c + 0.03)) / (c * (2.43 * c + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
    // Fragment position.w is reciprocal clip w. End the fade before the
    // 95 m clip plane, in exactly the same linear color as the clear.
    let near = smoothstep(1.0 / 94.0, 1.0 / 58.0, in.clip_pos.w);
    return vec4<f32>(mix(cam.fog_color.rgb, film, near), 1.0);
}

// Boost turbine halo rings: thin translucent concentric rings, feathered on both
// edges (uv.x 0 inner .. 1 outer), faded per ring (uv.y), drawn additively.
@fragment
fn fs_glow(in: VertexOut) -> @location(0) vec4<f32> {
    let edge = sin(clamp(in.uv.x, 0.0, 1.0) * 3.14159265);
    let feather = edge * edge;
    let view_vec = cam.camera_pos.xyz - in.world_pos;
    let dist_fade = exp(-length(view_vec) * 0.02);
    let pulse = 0.82 + 0.18 * sin(cam.camera_pos.w * 9.0 + in.world_pos.z * 6.0);
    let boost = clamp(cam.light_dir_boost.w, 0.0, 1.0);
    let alpha = feather * clamp(in.uv.y, 0.0, 1.0) * dist_fade * pulse * boost * in.emissive;
    let rgb = in.color * mat.base_color.rgb * mat.emissive_and_metal.rgb * alpha;
    return vec4<f32>(rgb, alpha * 0.5);
}
