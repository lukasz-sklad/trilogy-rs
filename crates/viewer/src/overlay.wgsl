// What egui lays out: triangles in points from the window's top left corner, coloured (sRGB, alpha premultiplied)
// and textured (the font's glyphs). Drawn into an sRGB view: the colours are made linear here, the hardware encodes
// them back.

struct Screen {
    // The window's size in points.
    size: vec2<f32>,
    padding: vec2<f32>,
};

@group(0) @binding(0) var<uniform> screen: Screen;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct Between {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
};

@vertex
fn vs(@location(0) position: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) colour: vec4<f32>) -> Between {
    var out: Between;
    out.position = vec4<f32>(
        2.0 * position.x / screen.size.x - 1.0,
        1.0 - 2.0 * position.y / screen.size.y,
        0.0,
        1.0,
    );
    out.uv = uv;
    out.colour = colour;
    return out;
}

// The sRGB curve, undone.
fn linear(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

@fragment
fn fs(in: Between) -> @location(0) vec4<f32> {
    // Both in sRGB, as egui means them: the texture is not an sRGB one, so it is sampled as stored.
    let encoded = in.colour * textureSample(image, image_sampler, in.uv);
    return vec4<f32>(linear(encoded.rgb), encoded.a);
}
