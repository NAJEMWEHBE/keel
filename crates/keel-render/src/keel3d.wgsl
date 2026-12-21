struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    fog_color: vec4<f32>,
    light_dir_and_density: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> cam: CameraUniform;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) emissive: f32,
};

struct InstanceIn {
    @location(4) m0: vec4<f32>,
    @location(5) m1: vec4<f32>,
    @location(6) m2: vec4<f32>,
    @location(7) m3: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) emissive: f32,
};

@vertex
fn vs_main(v: VertexIn, inst: InstanceIn) -> VertexOut {
    let model = mat4x4<f32>(inst.m0, inst.m1, inst.m2, inst.m3);
    let world_pos4 = model * vec4<f32>(v.position, 1.0);
    let normal_mat = mat3x3<f32>(inst.m0.xyz, inst.m1.xyz, inst.m2.xyz);

    var out: VertexOut;
    out.clip_pos = cam.view_proj * world_pos4;
    out.world_pos = world_pos4.xyz;
    out.world_normal = normalize(normal_mat * v.normal);
    out.color = v.color;
    out.emissive = v.emissive;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let light_dir = normalize(cam.light_dir_and_density.xyz);
    let view_dir = normalize(cam.camera_pos.xyz - in.world_pos);

    let ndl = max(dot(n, light_dir), 0.0);
    let hemi = 0.28 + 0.22 * (n.y * 0.5 + 0.5);
    let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 3.0) * 0.35;

    let lit = in.color * (hemi + ndl * 0.85) + vec3<f32>(0.10, 0.72, 0.88) * rim;
    let glow = in.color * (in.emissive * 1.35);
    let shaded = lit + glow;

    let dist = length(cam.camera_pos.xyz - in.world_pos);
    let density = cam.light_dir_and_density.w;
    let fog_factor = clamp(1.0 - exp(-dist * density), 0.0, 0.96);
    let final_rgb = mix(shaded, cam.fog_color.rgb, fog_factor);
    return vec4<f32>(final_rgb, 1.0);
}
