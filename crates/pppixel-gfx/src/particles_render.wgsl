struct GpuParticle25D {
    pos_age: vec4<f32>,
    vel_life: vec4<f32>,
    color_start: vec4<f32>,
    color_end: vec4<f32>,
    props: vec4<f32>,
    aux: vec4<f32>,
};

struct ParticleRenderUniforms {
    cam0: vec4<f32>,       // x = virt_w, y = virt_h, z = cam_snap_x, w = cam_snap_y
    cam1: vec4<f32>,       // x = ppu, y = foreshorten_y, z = height_scale_y, w = stage_w
    stage_h_pad: vec4<f32>, // x = stage_h, y = is_persp
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> u_ren: ParticleRenderUniforms;
@group(0) @binding(1) var<storage, read> particles: array<GpuParticle25D>;
@group(0) @binding(2) var tex_world_height: texture_2d<f32>;

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) world_z: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let p = particles[iid];
    var out: VsOut;
    if (p.vel_life.w <= 0.0 || p.pos_age.w >= p.vel_life.w) {
        out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        out.color = vec4<f32>(0.0);
        out.world_z = 0.0;
        return out;
    }

    let half_w = u_ren.cam0.x * 0.5 + 1.0;
    let half_h = u_ren.cam0.y * 0.5 + 1.0;
    let ppu = u_ren.cam1.x;
    let foreshorten = u_ren.cam1.y;
    let h_scale = u_ren.cam1.z;
    let stage_w = u_ren.cam1.w;
    let stage_h = u_ren.stage_h_pad.x;
    let is_persp = u_ren.stage_h_pad.y > 0.5;

    var base_x = 0.0;
    var base_y = 0.0;
    if (is_persp) {
        let clip_p = u_ren.view_proj * vec4<f32>(p.pos_age.x, p.pos_age.z, p.pos_age.y, 1.0);
        if (clip_p.w <= 0.1) {
            out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
            out.color = vec4<f32>(0.0);
            out.world_z = 0.0;
            return out;
        }
        let ndc = clip_p.xyz / clip_p.w;
        base_x = floor((ndc.x * 0.5 + 0.5) * stage_w);
        base_y = floor((0.5 - ndc.y * 0.5) * stage_h);
    } else {
        let wx = p.pos_age.x * ppu;
        let wy = (p.pos_age.y * foreshorten - p.pos_age.z * h_scale) * ppu;
        base_x = floor(wx - u_ren.cam0.z + half_w);
        base_y = floor(wy - u_ren.cam0.w + half_h);
    }
    let sz = max(p.props.x, 1.0);
    let c = corners[vid];
    let sx = base_x + c.x * sz;
    let sy = base_y + c.y * sz;

    let ndc_x = (sx / stage_w) * 2.0 - 1.0;
    let ndc_y = 1.0 - (sy / stage_h) * 2.0;
    let t = clamp(p.pos_age.w / max(p.vel_life.w, 1e-4), 0.0, 1.0);
    var col = mix(p.color_start, p.color_end, t);
    if (p.props.w > 0.5) {
        col = vec4<f32>(min(col.rgb * 1.45, vec3<f32>(1.0)), col.a);
    }

    out.clip_pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
    out.color = col;
    out.world_z = p.pos_age.z;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (in.color.a < 0.02) {
        discard;
    }
    let dims = vec2<i32>(textureDimensions(tex_world_height, 0));
    let px = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));
    let scene_h = textureLoad(tex_world_height, px, 0).x;
    if (scene_h > in.world_z + 0.45) {
        discard;
    }
    return in.color;
}
