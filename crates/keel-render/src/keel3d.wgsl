struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,       // xyz = pos, w = time_sec
    fog_color: vec4<f32>,        // rgb = deep fog, w = caustic_strength
    sky_fog_color: vec4<f32>,    // rgb = upper water scatter, w = fog_density
    light_dir_boost: vec4<f32>,  // xyz = sun dir, w = boost_factor (0..1)
};

struct MaterialUniform {
    base_color: vec4<f32>,         // rgba
    emissive_and_metal: vec4<f32>, // rgb = emissive factor, w = metallic
    roughness_and_flags: vec4<f32>, // x = roughness, y = has_normal_map, z = has_emissive_map, w = unused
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
};

fn caustic_wave(p: vec2<f32>, t: f32) -> f32 {
    let a = sin(p.x * 0.42 + t * 1.15 + cos(p.y * 0.37 - t * 0.85));
    let b = cos(p.y * 0.51 - t * 0.95 + sin(p.x * 0.31 + t * 0.72));
    let ridge = 1.0 - abs(a + b) * 0.5;
    return pow(clamp(ridge, 0.0, 1.0), 5.0);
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

    // Deep cathedral blue-black underwater lighting: strong shadow contrast + crisp overhead skylight
    let sky_hemi = mix(vec3<f32>(0.006, 0.022, 0.052), vec3<f32>(0.055, 0.165, 0.255), n.y * 0.5 + 0.5);
    let sun_color = vec3<f32>(0.24, 0.62, 0.86) * 0.92;
    let diffuse = albedo * (1.0 - metallic * 0.68) * (sky_hemi + sun_color * pow(ndl, 1.2));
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

    // Rich glowing amber & cyan emissive accents popping against dark cathedral stone
    var emissive_rgb = albedo * (in.emissive * 1.6);
    if mat.roughness_and_flags.z > 0.5 {
        let em_sample = textureSample(emissive_tex, mat_sampler, in.uv).rgb;
        emissive_rgb = emissive_rgb + em_sample * mat.emissive_and_metal.rgb * 2.55;
    }

    let lit = diffuse + specular + rim + caustics + emissive_rgb;

    // Deep cathedral volumetric depth fog (moody navy-teal, never milky)
    let view_y = clamp(-view_dir.y * 0.5 + 0.5, 0.0, 1.0);
    let water_fog = mix(cam.fog_color.rgb, cam.sky_fog_color.rgb, pow(view_y, 1.5));
    let density = cam.sky_fog_color.w;
    let fog_factor = clamp(1.0 - exp(-dist * density), 0.0, 0.96);
    let final_rgb = mix(lit, water_fog, fog_factor);

    // Filmic ACES-like shoulder preserving deep blacks and bright amber emissives
    let a = final_rgb * (final_rgb * 2.51 + vec3<f32>(0.03));
    let b = final_rgb * (final_rgb * 2.43 + vec3<f32>(0.59)) + vec3<f32>(0.14);
    return vec4<f32>(clamp(a / b, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
