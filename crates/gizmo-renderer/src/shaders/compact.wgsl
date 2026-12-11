#define_import_path gizmo::compact

// A copy of a compact `MeshInstances` set: `components::CompactInstance`'s 32 bytes. The shaders that
// draw one bind the set's beside `instances` (binding 1 of their instance group), and have what the
// copies share — their entity's transform and their material's values — in `instances[0]`; each says
// so in its `instance_at`. For every other draw the binding is one copy long, and not read.
struct CompactInstance {
    translation_x: f32,
    translation_y: f32,
    translation_z: f32,
    // The rotation: a quaternion's four parts, 16 bits each, as fractions of one.
    rotation_xy: u32,
    rotation_zw: u32,
    // The scale along each axis, then the colour: 16-bit floats.
    scale_xy: u32,
    scale_z_red: u32,
    green_blue: u32,
};

// The copy's place in its entity's space: scaled, turned, moved.
fn compact_model(one: CompactInstance) -> mat4x4<f32> {
    let q = normalize(vec4<f32>(unpack2x16snorm(one.rotation_xy), unpack2x16snorm(one.rotation_zw)));
    let scale = vec3<f32>(unpack2x16float(one.scale_xy), unpack2x16float(one.scale_z_red).x);
    let twice = q.xyz * 2.0;
    let x = q.x * twice;
    let y = q.y * twice;
    let z = q.z * twice;
    let w = q.w * twice;
    return mat4x4<f32>(
        vec4<f32>(vec3<f32>(1.0 - y.y - z.z, x.y + w.z, x.z - w.y) * scale.x, 0.0),
        vec4<f32>(vec3<f32>(x.y - w.z, 1.0 - x.x - z.z, y.z + w.x) * scale.y, 0.0),
        vec4<f32>(vec3<f32>(x.z + w.y, y.z - w.x, 1.0 - x.x - y.y) * scale.z, 0.0),
        vec4<f32>(one.translation_x, one.translation_y, one.translation_z, 1.0),
    );
}

// What the copy multiplies its material's colour by.
fn compact_color(one: CompactInstance) -> vec3<f32> {
    return vec3<f32>(unpack2x16float(one.scale_z_red).y, unpack2x16float(one.green_blue));
}
