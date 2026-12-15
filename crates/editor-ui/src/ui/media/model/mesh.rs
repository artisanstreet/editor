pub(super) use glam::{DMat4 as Mat4, Vec3};

use std::collections::{HashMap, HashSet};

const DETAIL_TARGET: usize = 100_000;

pub(super) fn normal_matrix(world: Mat4) -> glam::DMat3 {
    let linear = glam::DMat3::from_mat4(world);
    linear.inverse_or_zero().transpose() * linear.determinant().signum()
}

pub(super) fn transform_normal(matrix: &glam::DMat3, normal: Vec3) -> Vec3 {
    (*matrix * normal.as_dvec3())
        .try_normalize()
        .map_or(Vec3::ZERO, glam::DVec3::as_vec3)
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Up {
    #[default]
    Y,
    Z,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Corner {
    pub position: Vec3,
    pub normal: Option<Vec3>,
    pub color: Option<Vec3>,
}

impl Corner {
    pub(super) fn at(position: Vec3) -> Self {
        Self {
            position,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct Mesh {
    pub(crate) positions: Vec<Vec3>,
    pub(crate) normals: Vec<Vec3>,
    pub(crate) colors: Option<Vec<Vec3>>,
}

type Face = [Corner; 3];
type Cell = [i64; 3];

#[derive(Default)]
pub(super) struct MeshBuilder {
    faces: Vec<Face>,
    spacing: Option<f64>,
    skipped: usize,
}

fn bounds(faces: &[Face]) -> (glam::DVec3, glam::DVec3) {
    faces
        .iter()
        .flatten()
        .map(|corner| corner.position.as_dvec3())
        .fold(
            (
                glam::DVec3::splat(f64::INFINITY),
                glam::DVec3::splat(f64::NEG_INFINITY),
            ),
            |(low, high), point| (low.min(point), high.max(point)),
        )
}

fn face_normal(corners: Face) -> Option<Vec3> {
    let [a, b, c] = corners.map(|corner| corner.position.as_dvec3());
    (b - a)
        .cross(c - a)
        .try_normalize()
        .map(glam::DVec3::as_vec3)
}

fn cluster(faces: &mut Vec<Face>, spacing: f64) {
    let key = |corner: Corner| -> Cell {
        (corner.position.as_dvec3() / spacing)
            .floor()
            .as_i64vec3()
            .to_array()
    };
    let mut vertices = HashMap::new();
    let mut seen = HashSet::new();
    let mut isolated = HashMap::new();
    let mut connected = HashSet::new();
    for (index, face) in faces.iter_mut().enumerate() {
        let cells = face.map(key);
        let [a, b, c] = cells;
        if a == b || b == c || a == c {
            isolated.entry(a).or_insert(index);
            continue;
        }
        let mut snapped = *face;
        for (corner, cell) in snapped.iter_mut().zip(cells) {
            corner.position = *vertices.entry(cell).or_insert(corner.position);
        }
        if face_normal(snapped).is_none() {
            isolated.entry(a).or_insert(index);
            continue;
        }
        connected.extend(cells);
        *face = snapped;
    }
    let mut ordinal = 0;
    faces.retain(|face| {
        let index = ordinal;
        ordinal += 1;
        let mut cells = face.map(key);
        let [a, b, c] = cells;
        if a == b || b == c || a == c {
            return !connected.contains(&a) && isolated.get(&a) == Some(&index);
        }
        if b < a && b < c {
            cells.rotate_left(1);
        } else if c < a && c < b {
            cells.rotate_left(2);
        }
        seen.insert(cells)
    });
}

impl MeshBuilder {
    pub(super) fn polygon(&mut self, corners: &[Corner]) -> Result<(), String> {
        let Some((first, rest)) = corners.split_first() else {
            return Ok(());
        };
        for pair in rest.windows(2) {
            self.triangle([*first, pair[0], pair[1]])?;
        }
        Ok(())
    }

    pub(super) fn triangle(&mut self, corners: Face) -> Result<(), String> {
        if corners.iter().any(|corner| !corner.position.is_finite()) {
            self.skipped += 1;
            return Ok(());
        }
        if face_normal(corners).is_some() {
            self.faces.try_reserve(1).map_err(|error| {
                format!("Cannot grow the mesh at face {}: {error}", self.faces.len())
            })?;
            self.faces.push(corners);
            if self.faces.len() > DETAIL_TARGET {
                self.simplify();
            }
        }
        Ok(())
    }

    fn simplify(&mut self) {
        let (low, high) = bounds(&self.faces);
        let minimum = (high - low).max_element() / 512.0;
        let mut spacing = self.spacing.unwrap_or(minimum).max(minimum);
        loop {
            cluster(&mut self.faces, spacing);
            if self.faces.len() <= DETAIL_TARGET * 3 / 4 {
                self.spacing = Some(spacing);
                break;
            }
            spacing *= 2.0;
        }
    }

    pub(super) fn finish(mut self, up: Up) -> Result<Mesh, String> {
        if self.faces.is_empty() {
            return Err(if self.skipped > 0 {
                "every face of the model has an invalid vertex".to_owned()
            } else {
                "the model has no faces".to_owned()
            });
        }
        if let Some(spacing) = self.spacing {
            cluster(&mut self.faces, spacing);
        }
        let lift = |v: Vec3| match up {
            Up::Y => v,
            Up::Z => Vec3::new(v.x, v.z, -v.y),
        };
        let (low, high) = bounds(&self.faces);
        let center = (low + high) * 0.5;
        let radius = self
            .faces
            .iter()
            .flatten()
            .map(|corner| (corner.position.as_dvec3() - center).length())
            .fold(0.0_f64, f64::max);
        let scale = radius.recip();
        let count = self.faces.len() * 3;
        let mut positions = Vec::with_capacity(count);
        let mut normals = Vec::with_capacity(count);
        let mut colors = self
            .faces
            .iter()
            .flatten()
            .any(|corner| corner.color.is_some_and(|color| color.is_finite()))
            .then(|| Vec::with_capacity(count));
        for face in self.faces {
            let fallback = face_normal(face).expect("invariant: mesh faces have a finite normal");
            for corner in face {
                positions.push(lift(
                    ((corner.position.as_dvec3() - center) * scale).as_vec3(),
                ));
                let normal = corner
                    .normal
                    .and_then(|normal| normal.as_dvec3().try_normalize().map(glam::DVec3::as_vec3))
                    .unwrap_or(fallback);
                normals.push(lift(normal));
                if let Some(colors) = colors.as_mut() {
                    let color = corner
                        .color
                        .filter(|color| color.is_finite())
                        .unwrap_or(Vec3::ONE);
                    colors.push(color.clamp(Vec3::ZERO, Vec3::ONE));
                }
            }
        }
        Ok(Mesh {
            positions,
            normals,
            colors,
        })
    }
}

pub(crate) fn srgb_to_linear(channel: f32) -> f32 {
    if channel <= 0.040_45 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}
