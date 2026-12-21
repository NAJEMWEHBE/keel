struct HudVertex {
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct HudOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(v: HudVertex) -> HudOut {
    var out: HudOut;
    out.clip_pos = vec4<f32>(v.pos, 0.0, 1.0);
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: HudOut) -> @location(0) vec4<f32> {
    return in.color;
}
