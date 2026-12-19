// Field order mirrors `camera::Camera::uniform` (two trailing pad slots keep
// the uniform's 16-byte alignment).
// The two trailing slots carry the path filters: `_pad0` draws cutting moves,
// `_pad1` travel moves. A vertex whose alpha is below one is a travel move, the
// convention `scene.rs` writes when it colours the motion stream.
struct Camera { yaw: f32, tilt: f32, zoom: f32, pan_x: f32, pan_y: f32, aspect: f32, show_cutting: f32, show_travel: f32 }
@group(0) @binding(0) var<uniform> camera: Camera;
struct Output { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32> }
@vertex fn vs_main(@location(0) p: vec3<f32>, @location(1) color: vec4<f32>, @builtin(instance_index) instance: u32) -> Output {
    let a = camera.yaw;
    let x = p.x*cos(a)-p.y*sin(a);
    let y = p.x*sin(a)+p.y*cos(a);
    let t = camera.tilt;
    let yy = y*cos(t)+p.z*sin(t);
    let depth = clamp(0.5-(p.z*cos(t)-y*sin(t))*0.2, 0.01, 0.99);
    var out: Output;
    out.position = vec4((x+camera.pan_x)*camera.zoom/camera.aspect, (yy+camera.pan_y)*camera.zoom, depth, 1.0);
    out.color = color;
    // The selection pass reuses the artwork vertex buffer after stock is drawn.
    if (instance == 1u) {
        out.position.z = 0.;
        out.color = vec4(0.251, 0.8, 0.851, 1.);
        return out;
    }
    // Hiding a kind of move collapses its vertices out of the clip volume, so
    // travel and cutting can be shown independently.
    let travel = color.a < 0.99;
    let shown = select(camera.show_cutting, camera.show_travel, travel);
    if (shown < 0.5) {
        out.position = vec4(2.,2.,2.,1.);
    }
    return out;
}
@fragment fn fs_main(in: Output) -> @location(0) vec4<f32> { return in.color; }
