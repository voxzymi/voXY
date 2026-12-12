// Composites one shape paint (docs/design-shapes.md §6.2).
//
// `coverage` is vello's 8-bit rasterization of the paint in opaque white:
// its alpha is the analytic area coverage of each texel. The colour is
// premultiplied and already encoded for the working space (with the paint
// and item opacity applied), so the "over" happens in the working space,
// exactly as for solids. The target has the coverage texture's texel grid.

struct PaintUniform {
    color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> paint: PaintUniform;
@group(0) @binding(1) var coverage: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the whole target.
    let x = f32((vi << 1u) & 2u);
    let y = f32(vi & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(coverage, vec2<i32>(position.xy), 0).a;
    return paint.color * c;
}
