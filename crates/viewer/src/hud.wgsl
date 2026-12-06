// The picture of what is shown over the level (hud.rs), each of its pixels `scale` screen pixels each way, from the
// window's top left corner. Its colours are sRGB: read from an sRGB texture they come out linear, and the hardware
// encodes them back. Clear pixels leave the level as it is.

struct Place {
    // x: how many window pixels each pixel of the picture is, each way (the rest is padding).
    scale: vec4<f32>,
};

@group(0) @binding(0) var<uniform> place: Place;
@group(0) @binding(1) var picture: texture_2d<f32>;

// One triangle over the whole window.
@vertex
fn vs(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(picture));
    let texel = vec2<i32>(floor(at.xy / place.scale.x));
    if any(texel >= size) {
        discard;
    }
    let colour = textureLoad(picture, texel, 0);
    if colour.a == 0.0 {
        discard;
    }
    return colour;
}
