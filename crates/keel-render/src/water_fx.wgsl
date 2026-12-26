// The leading fields of the camera block in keel3d.wgsl.
struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    fog_color: vec4<f32>,
    sky_fog_color: vec4<f32>,
    light_dir_boost: vec4<f32>,
    zone_fx: vec4<f32>,          // rgb = zone depth glow, w = overhead shaft strength
};

@group(0) @binding(0)
var<uniform> cam: CameraUniform;

struct FxVertex {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct FxOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) dist: f32,
};

@vertex
fn vs_main(v: FxVertex) -> FxOut {
    let t = cam.camera_pos.w;
    let sway = sin(t * 0.65 + v.pos.z * 0.08) * 0.45 * v.uv.y;
    let world_pos = vec3<f32>(v.pos.x + sway, v.pos.y, v.pos.z);

    var out: FxOut;
    out.clip_pos = cam.view_proj * vec4<f32>(world_pos, 1.0);
    out.uv = v.uv;
    out.color = v.color;
    out.dist = length(cam.camera_pos.xyz - world_pos);
    return out;
}

fn shaft(in: FxOut) -> vec4<f32> {
    // Soft feathered shaft edge across X and gentle vertical fade down into the abyss
    let horiz = sin(clamp(in.uv.x, 0.0, 1.0) * 3.14159265);
    let vert = pow(1.0 - clamp(in.uv.y, 0.0, 1.0), 1.35) * smoothstep(0.0, 0.14, in.uv.y);
    let dist_fade = exp(-in.dist * 0.011);
    // Stronger overhead shafts in open zones, thinner in the deep; tinted by the zone's upper water.
    // Below 0.25 they ease away, so 0 draws none.
    let strength = clamp(cam.zone_fx.w, 0.0, 1.2);
    let zone_strength = (0.55 + 0.9 * strength) * smoothstep(0.0, 0.25, strength);
    let alpha = horiz * horiz * vert * dist_fade * in.color.a * zone_strength;
    let tint = mix(in.color.rgb, min(cam.sky_fog_color.rgb * 2.2, vec3<f32>(1.0)), 0.35);
    return vec4<f32>(tint * alpha, alpha);
}

@fragment
fn fs_main(in: FxOut) -> @location(0) vec4<f32> {
    return shaft(in);
}

// The kiosk camera stops at 95 m. Fade the shafts out before that plane cuts
// across them, over the same range as the scenery.
@fragment
fn fs_mobile(in: FxOut) -> @location(0) vec4<f32> {
    return shaft(in) * smoothstep(1.0 / 94.0, 1.0 / 58.0, in.clip_pos.w);
}
