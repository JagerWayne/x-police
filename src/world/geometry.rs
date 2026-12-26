//! Hand-built triangles for the city's shared meshes: walls, ledges, braces, stripes.

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};

/// Collects quads into one mesh. Each face is turned to match a facing hint, so
/// callers never have to get winding order right.
#[derive(Default)]
pub struct MeshBuilder {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl MeshBuilder {
    /// A planar quad with its corners in order around it. `facing` picks the side
    /// that is seen. UVs are in world units (one tile per 16 m).
    pub fn quad(&mut self, mut corners: [Vec3; 4], facing: Vec3) {
        if (corners[1] - corners[0]).cross(corners[3] - corners[0]).dot(facing) < 0.0 {
            corners.reverse();
        }
        let (edge_u, edge_v) = (corners[1] - corners[0], corners[3] - corners[0]);
        let normal = edge_u.cross(edge_v).normalize_or_zero();
        let (u, v) = (edge_u.length() / 16.0, edge_v.length() / 16.0);
        let base = self.positions.len() as u32;
        for (p, uv) in corners.into_iter().zip([[0.0, v], [u, v], [u, 0.0], [0.0, 0.0]]) {
            self.positions.push(p.to_array());
            self.normals.push(normal.to_array());
            self.uvs.push(uv);
        }
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }

    /// A closed box with outward faces.
    pub fn cuboid(&mut self, center: Vec3, size: Vec3) {
        let h = size / 2.0;
        let p = |x: f32, y: f32, z: f32| center + vec3(x * h.x, y * h.y, z * h.z);
        let faces = [
            ([p(1.0, -1.0, 1.0), p(1.0, -1.0, -1.0), p(1.0, 1.0, -1.0), p(1.0, 1.0, 1.0)], Vec3::X),
            ([p(-1.0, -1.0, -1.0), p(-1.0, -1.0, 1.0), p(-1.0, 1.0, 1.0), p(-1.0, 1.0, -1.0)], Vec3::NEG_X),
            ([p(-1.0, 1.0, 1.0), p(1.0, 1.0, 1.0), p(1.0, 1.0, -1.0), p(-1.0, 1.0, -1.0)], Vec3::Y),
            ([p(-1.0, -1.0, -1.0), p(1.0, -1.0, -1.0), p(1.0, -1.0, 1.0), p(-1.0, -1.0, 1.0)], Vec3::NEG_Y),
            ([p(-1.0, -1.0, 1.0), p(1.0, -1.0, 1.0), p(1.0, 1.0, 1.0), p(-1.0, 1.0, 1.0)], Vec3::Z),
            ([p(1.0, -1.0, -1.0), p(-1.0, -1.0, -1.0), p(-1.0, 1.0, -1.0), p(1.0, 1.0, -1.0)], Vec3::NEG_Z),
        ];
        for (corners, facing) in faces {
            self.quad(corners, facing);
        }
    }

    /// Walls of one stacked tier; its top goes to `roof`.
    pub fn tier(&mut self, roof: &mut MeshBuilder, size: Vec3, base_y: f32) {
        let (hx, hz) = (size.x / 2.0, size.z / 2.0);
        let (lo, hi) = (base_y, base_y + size.y);
        let at = |px: f32, pz: f32, y: f32| vec3(px, y, pz);
        self.quad([at(-hx, hz, lo), at(hx, hz, lo), at(hx, hz, hi), at(-hx, hz, hi)], Vec3::Z);
        self.quad([at(hx, hz, lo), at(hx, -hz, lo), at(hx, -hz, hi), at(hx, hz, hi)], Vec3::X);
        self.quad([at(hx, -hz, lo), at(-hx, -hz, lo), at(-hx, -hz, hi), at(hx, -hz, hi)], Vec3::NEG_Z);
        self.quad([at(-hx, -hz, lo), at(-hx, hz, lo), at(-hx, hz, hi), at(-hx, -hz, hi)], Vec3::NEG_X);
        roof.quad([vec3(-hx, hi, hz), vec3(hx, hi, hz), vec3(hx, hi, -hz), vec3(-hx, hi, -hz)], Vec3::Y);
    }

    /// A square-section bar from `a` to `b`, standing `thickness` out from a face with
    /// outward `normal`. Open at both ends, which sit inside the wall.
    pub fn beam(&mut self, a: Vec3, b: Vec3, normal: Vec3, thickness: f32) {
        let along = (b - a).normalize_or_zero();
        let side = normal.cross(along).normalize_or_zero();
        let o = [normal * thickness, side * thickness, -normal * thickness, -side * thickness];
        for i in 0..4 {
            let (p, q) = (o[i], o[(i + 1) % 4]);
            self.quad([a + p, b + p, b + q, a + q], p + q);
        }
    }

    /// Builds the mesh. Tangents are only needed where a normal map is used.
    pub fn build(self, tangents: bool) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs)
            .with_inserted_indices(Indices::U32(self.indices));
        // A mesh without tangents still renders, so a failure is only a warning.
        if tangents {
            if let Err(error) = mesh.generate_tangents() {
                warn!("no tangents: {error}");
            }
        }
        mesh
    }
}
