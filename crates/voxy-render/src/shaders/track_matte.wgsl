// Track matte (design proposal §4.2): the last step of a layer's chain.
//
// `src` is the chain's result and `matte` the matte source drawn in the same
// texels, both premultiplied RGBA16F in the working space. The result is
// `src × coverage`, texel for texel, so it stays premultiplied. Coverage is
// the matte's alpha, or the Rec. 709 luma of its premultiplied colour (so
// transparent counts as black), clamped to 0..1, then inverted if asked.
// Luma uses the working-space values as they are (linear light in a linear
// project, sRGB-encoded values in an sRGB-compatible one), like Luma Key.
//
// MATTE_MODE is prepended per pipeline: bit 0 = invert, bit 1 = luma.

@group(1) @binding(0) var src: texture_2d<f32>;
@group(1) @binding(3) var matte: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return fullscreen_position(vi);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(pos.xy);
    let c = textureLoad(src, p, 0);
    let size = vec2<i32>(textureDimensions(matte));
    var m = vec4<f32>(0.0);
    if p.x < size.x && p.y < size.y {
        m = textureLoad(matte, p, 0);
    }
    var v = m.a;
    if (MATTE_MODE & 2u) != 0u {
        v = dot(m.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    }
    v = clamp(v, 0.0, 1.0);
    if (MATTE_MODE & 1u) != 0u {
        v = 1.0 - v;
    }
    return c * v;
}
