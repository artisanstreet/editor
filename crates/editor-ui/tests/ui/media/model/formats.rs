use super::{Format, Up, parse};
use base64::Engine as _;
use serde_json::json;

fn indexed_model(indices: &[u8], mode: u32) -> serde_json::Value {
    let mut vertices = [
        0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect::<Vec<_>>();
    let length = vertices.len();
    vertices.extend_from_slice(indices);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&vertices);
    json!({
        "asset": {"version":"2.0"},
        "buffers": [{"uri":format!("data:application/octet-stream;base64,{encoded}"),"byteLength":vertices.len()}],
        "bufferViews":[
            {"buffer":0,"byteLength":length},
            {"buffer":0,"byteOffset":length,"byteLength":indices.len()}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5121,"count":indices.len(),"type":"SCALAR"}
        ],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"mode":mode,"indices":1}]}]
    })
}

#[test]
fn gltf_reaches_late_vertices_and_preserves_strip_and_fan_winding() {
    let mut indices = [0, 1, 2].repeat(100_001);
    indices.extend_from_slice(&[2, 1, 3]);
    for spec in [
        indexed_model(&indices, 4),
        indexed_model(&[0, 1, 2, 3], 5),
        indexed_model(&[0, 1, 3, 2], 6),
    ] {
        let mesh = parse(
            &serde_json::to_vec(&spec).unwrap(),
            Some(Format::Gltf),
            None,
        )
        .unwrap();
        assert_eq!(mesh.positions.len(), 6);
        assert!(mesh.positions.iter().any(|v| v.x > 0.0 && v.y > 0.0));
        assert!(mesh.normals.iter().all(|v| v.z > 0.99));
    }
}

#[test]
fn gltf_rejects_bad_view_lengths_and_cycles_before_assembling_faces() {
    let mut spec = indexed_model(&[0, 1, 2], 4);
    spec["accessors"][0]["count"] = json!(4_294_967_295_u32);
    let fail = |spec: &serde_json::Value| {
        parse(&serde_json::to_vec(spec).unwrap(), None, None).unwrap_err()
    };
    assert!(fail(&spec).contains("accessor"));
    spec["accessors"][0]["count"] = json!(4);
    spec["scenes"] = json!([{"nodes":[0]}]);
    spec["nodes"] = json!([{"children":[0]}]);
    assert!(fail(&spec).contains("twice"));
}

#[test]
fn ply_reads_faces_in_either_order_and_refuses_impossible_counts() {
    let vertices = "element vertex 3\nproperty float x\nproperty float y\nproperty float z\n";
    let face = "element face 1\nproperty list uchar int vertex_indices\n";
    let points = "0 0 0\n1 0 0\n0 1 0\n";
    let indices = "3 0 1 2\n";
    let ply = |elements: &str, data: &str| {
        let bytes = format!("ply\nformat ascii 1.0\n{elements}end_header\n{data}");
        parse(bytes.as_bytes(), None, Some(Up::Y))
    };
    let a = ply(&format!("{vertices}{face}"), &format!("{points}{indices}")).unwrap();
    let b = ply(&format!("{face}{vertices}"), &format!("{indices}{points}")).unwrap();
    assert_eq!(a.positions, b.positions);
    assert_eq!(a.normals, b.normals);
    let error = ply(&vertices.replace("vertex 3", "vertex 999999999"), points)
        .expect_err("an impossible vertex count");
    assert!(error.contains("do not fit"));
}

#[test]
fn long_ply_headers_and_large_faces_reach_the_same_surface_as_obj() {
    use std::fmt::Write as _;
    let vertices = 4_200_u16;
    let comment = "comment surface sampled from an outline\n".repeat(2_000);
    let mut ply = format!(
        "ply\nformat ascii 1.0\n{comment}element vertex {vertices}\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uint int vertex_indices\nend_header\n"
    );
    let mut obj = String::new();
    for i in 0..vertices {
        let radians = f32::from(i) * std::f32::consts::TAU / f32::from(vertices);
        let (y, x) = radians.sin_cos();
        writeln!(ply, "{x} {y} 0").unwrap();
        writeln!(obj, "v {x} {y} 0").unwrap();
    }
    write!(ply, "{vertices}").unwrap();
    obj.push('f');
    for i in 0..vertices {
        write!(ply, " {i}").unwrap();
        write!(obj, " {}", i + 1).unwrap();
    }
    ply.push('\n');
    obj.push('\n');
    for (source, format) in [(&ply, Format::Ply), (&obj, Format::Obj)] {
        let mesh = parse(source.as_bytes(), Some(format), None).unwrap();
        assert!(
            mesh.positions.len() >= 3 * 4_096,
            "{format:?} lost the end of its face"
        );
        assert!(mesh.positions.iter().any(|v| v.x < -0.5));
        assert!(mesh.positions.iter().any(|v| v.x > 0.5));
    }
    let invalid = ply.replace("\n4200 0 1 2 ", "\n4294967295 0 1 2 ");
    parse(invalid.as_bytes(), Some(Format::Ply), None)
        .expect_err("the list claims indices beyond the file");
}
