use super::super::mesh::{Corner, Mat4, MeshBuilder, Vec3, normal_matrix, transform_normal};
use base64::Engine as _;
use gltf::{Semantic, buffer::Source, mesh::Mode};
use std::borrow::Cow;

pub(in super::super) fn is_glb(bytes: &[u8]) -> bool {
    bytes.starts_with(b"glTF")
}
pub(in super::super) fn is_json(bytes: &[u8]) -> bool {
    let head = super::text_head(bytes);
    head.trim_start().starts_with('{') && head.contains("\"asset\"")
}

pub(in super::super) fn parse(bytes: &[u8], mesh: &mut MeshBuilder) -> Result<(), String> {
    if is_glb(bytes) {
        let declared = bytes
            .get(8..12)
            .and_then(|length| length.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or("GLB header is truncated")?;
        if declared < 12 || declared as usize != bytes.len() {
            return Err("GLB declared length does not match its bytes".into());
        }
    }
    let file = gltf::Gltf::from_slice(bytes).map_err(|error| format!("Invalid glTF: {error}"))?;
    for accessor in file.accessors() {
        validate_accessor(&accessor)?;
    }
    let mut buffers = Vec::new();
    for buffer in file.buffers() {
        if buffer.length() > bytes.len() {
            return Err("glTF buffer cannot fit in this self-contained file".into());
        }
        let data = match buffer.source() {
            Source::Bin => {
                Cow::Borrowed(file.blob.as_deref().ok_or("GLB binary buffer is missing")?)
            }
            Source::Uri(uri) => {
                let Some(data) = uri.strip_prefix("data:") else {
                    return Err(format!(
                        "glTF buffer `{uri}` is external; use a self-contained .glb"
                    ));
                };
                let (header, body) = data.split_once(',').ok_or("Invalid glTF data URI")?;
                if !header.ends_with(";base64") {
                    return Err("glTF buffer data URI must be base64".into());
                }
                Cow::Owned(
                    base64::engine::general_purpose::STANDARD
                        .decode(body)
                        .map_err(|error| format!("Invalid glTF buffer: {error}"))?,
                )
            }
        };
        if data.len() < buffer.length() {
            return Err("glTF buffer is shorter than declared".into());
        }
        buffers.push(data);
    }
    if let Some(scene) = file.default_scene().or_else(|| file.scenes().next()) {
        let mut stack: Vec<_> = scene.nodes().map(|node| (node, Mat4::IDENTITY)).collect();
        let mut visited = vec![false; file.nodes().len()];
        while let Some((node, parent)) = stack.pop() {
            if std::mem::replace(&mut visited[node.index()], true) {
                return Err(format!(
                    "glTF node {} occurs twice in one scene",
                    node.index()
                ));
            }
            let matrix = node.transform().matrix();
            let flat = std::array::from_fn(|index| matrix[index / 4][index % 4]);
            let world = parent * Mat4::from_cols_array(&flat.map(f64::from));
            if let Some(entry) = node.mesh() {
                primitive_mesh(&entry, world, &buffers, mesh)?;
            }
            stack.extend(node.children().map(|child| (child, world)));
        }
    } else {
        for entry in file.meshes() {
            primitive_mesh(&entry, Mat4::IDENTITY, &buffers, mesh)?;
        }
    }
    Ok(())
}

fn validate_accessor(accessor: &gltf::Accessor<'_>) -> Result<(), String> {
    let fits = |view: &gltf::buffer::View<'_>, offset: usize, count: usize, width: usize| {
        let stride = view.stride().unwrap_or(width);
        stride >= width
            && count > 0
            && view
                .offset()
                .checked_add(view.length())
                .is_some_and(|end| end <= view.buffer().length())
            && offset.checked_add(width).is_some_and(|end| {
                end <= view.length() && count - 1 <= (view.length() - end) / stride
            })
    };
    let width = accessor.size();
    let count = accessor.count();
    let invalid = || {
        format!(
            "glTF accessor {} does not fit its buffer view",
            accessor.index()
        )
    };
    if let Some(view) = accessor.view() {
        if !fits(&view, accessor.offset(), count, width) {
            return Err(invalid());
        }
    } else if accessor.sparse().is_none() || count > 64 * 1024 * 1024 / width {
        return Err(format!(
            "glTF accessor {} has an invalid implicit array",
            accessor.index()
        ));
    }
    if let Some(sparse) = accessor.sparse() {
        let indices = sparse.indices();
        let values = sparse.values();
        if sparse.count() > count
            || !fits(
                &indices.view(),
                indices.offset(),
                sparse.count(),
                indices.index_type().size(),
            )
            || !fits(&values.view(), values.offset(), sparse.count(), width)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

#[expect(
    clippy::many_single_char_names,
    reason = "x, y, z and r, g, b name the channels they hold"
)]
fn primitive_mesh(
    entry: &gltf::Mesh<'_>,
    world: Mat4,
    buffers: &[Cow<'_, [u8]>],
    mesh: &mut MeshBuilder,
) -> Result<(), String> {
    let normal_matrix = normal_matrix(world);
    for primitive in entry.primitives() {
        let mode = primitive.mode();
        if !matches!(
            mode,
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            continue;
        }
        if primitive.get(&Semantic::Positions).is_none() {
            continue;
        }
        let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(AsRef::as_ref));
        let positions: Vec<_> = reader
            .read_positions()
            .ok_or("glTF positions cannot be read")?
            .collect();
        let normals = reader.read_normals().map(Iterator::collect::<Vec<_>>);
        let colors = reader
            .read_colors(0)
            .map(|colors| colors.into_rgba_f32().collect::<Vec<_>>());
        let has_color = colors.is_some() || primitive.material().index().is_some();
        let factor = primitive
            .material()
            .pbr_metallic_roughness()
            .base_color_factor();
        let corner = |index: usize| -> Result<Corner, String> {
            let [x, y, z] = *positions
                .get(index)
                .ok_or("glTF index points past its vertices")?;
            let [r, g, b, _] = colors
                .as_ref()
                .and_then(|colors| colors.get(index))
                .copied()
                .unwrap_or([1.0; 4]);
            Ok(Corner {
                position: world
                    .transform_point3(Vec3::new(x, y, z).as_dvec3())
                    .as_vec3(),
                normal: normals
                    .as_ref()
                    .and_then(|normals| normals.get(index))
                    .map(|[x, y, z]| transform_normal(&normal_matrix, Vec3::new(*x, *y, *z))),
                color: has_color.then(|| Vec3::new(r * factor[0], g * factor[1], b * factor[2])),
            })
        };
        let emit = |[a, b, c]: [usize; 3]| mesh.triangle([corner(a)?, corner(b)?, corner(c)?]);
        match reader.read_indices() {
            Some(indices) => assemble(mode, indices.into_u32().map(|index| index as usize), emit)?,
            None if primitive.indices().is_some() => {
                return Err("glTF indices cannot be read".into());
            }
            None => assemble(mode, 0..positions.len(), emit)?,
        }
    }
    Ok(())
}

fn assemble(
    mode: Mode,
    mut indices: impl Iterator<Item = usize>,
    mut emit: impl FnMut([usize; 3]) -> Result<(), String>,
) -> Result<(), String> {
    match mode {
        Mode::Triangles => {
            while let Some(a) = indices.next() {
                let (Some(b), Some(c)) = (indices.next(), indices.next()) else {
                    return Err("glTF triangle has incomplete indices".into());
                };
                emit([a, b, c])?;
            }
        }
        Mode::TriangleStrip | Mode::TriangleFan => {
            let (Some(mut a), Some(mut b)) = (indices.next(), indices.next()) else {
                return Err("glTF triangle strip or fan has incomplete indices".into());
            };
            for (index, c) in indices.enumerate() {
                let strip = mode == Mode::TriangleStrip;
                emit(if strip && index % 2 == 1 {
                    [b, a, c]
                } else {
                    [a, b, c]
                })?;
                if strip {
                    a = b;
                }
                b = c;
            }
        }
        Mode::Points | Mode::Lines | Mode::LineLoop | Mode::LineStrip => {
            unreachable!("invariant: only triangles reach mesh assembly");
        }
    }
    Ok(())
}
