struct Uniforms {
    view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    // x: where the fog starts, y: where it is complete.
    fog: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var pages: texture_2d_array<f32>;
@group(0) @binding(2) var pages_sampler: sampler;

// Four colours a light, one for each corner of a face: 1.0 leaves a texel as it is, 2.0 doubles it.
struct Lights {
    colours: array<vec4<f32>, 512>,
}

@group(0) @binding(3) var<uniform> lights: Lights;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) layer: u32,
    @location(3) light: u32,
}

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) layer: u32,
    @location(2) colour: vec3<f32>,
    @location(3) distance: f32,
}

@vertex
fn vs(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip = u.view_projection * vec4<f32>(v.position, 1.0);
    out.uv = v.uv;
    out.layer = v.layer;
    // The game shades the texel as shown, before the screen's gamma; the texture is sampled linear.
    out.colour = pow(lights.colours[min(v.light, 511u)].rgb, vec3<f32>(2.2));
    out.distance = distance(v.position, u.eye.xyz);
    return out;
}

fn lit(texel: vec3<f32>, colour: vec3<f32>, distance: f32) -> vec3<f32> {
    let fog = clamp((distance - u.fog.x) / (u.fog.y - u.fog.x), 0.0, 1.0);
    return mix(min(texel * colour, vec3<f32>(1.0)), vec3<f32>(0.0), fog);
}

@fragment
fn fs_opaque(v: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(pages, pages_sampler, v.uv, v.layer);
    if texel.a < 0.5 {
        discard;
    }
    return vec4<f32>(lit(texel.rgb, v.colour, v.distance), 1.0);
}

@fragment
fn fs_see_through(v: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(pages, pages_sampler, v.uv, v.layer);
    if texel.a < 0.5 {
        discard;
    }
    return vec4<f32>(lit(texel.rgb, v.colour, v.distance), 0.5);
}
