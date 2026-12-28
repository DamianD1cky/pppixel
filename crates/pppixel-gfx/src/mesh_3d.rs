use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec2, Vec3};
use pppixel_core::{
    EngineError, EngineResult, ErrorStage, MultiLayerTileMap, SimWorld, TileLayer,
};

use crate::gbuffer::{pack_entity_id, LAYER_TAG_BODY, LAYER_TAG_GROUND};

pub const MAT_TEX_SIZE: u32 = 64;
pub const MAT_LAYER_COUNT: u32 = 22;

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatLayer {
    Cobble = 0,
    Terrace = 1,
    Grass = 2,
    StoneWall = 3,
    StairStone = 4,
    PierWood = 5,
    TavernWall = 6,
    TavernWindow = 7,
    TavernDoor = 8,
    RoofTile = 9,
    ChimneyBrick = 10,
    OakBark = 11,
    OakLeaves = 12,
    PineLeaves = 13,
    CrateWood = 14,
    BarrelWood = 15,
    BarrelTop = 16,
    BoatHull = 17,
    WroughtIron = 18,
    LanternGlass = 19,
    Seabed = 20,
    TavernFoundation = 21,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex3D {
    /// Y-up RH render space (`x = world.x`, `y = world.z`, `z = world.y`).
    pub pos: [f32; 3],
    /// Outward unit 3D normal in Y-up RH render space.
    pub normal: [f32; 3],
    /// Repeating world-scale UV into the `MAT_TEX_SIZE x MAT_TEX_SIZE` material layer.
    pub uv: [f32; 2],
    /// `rgb` = linear vertex tint * baked vertex AO; `a` = extra emissive boost.
    pub color_ao: [f32; 4],
    /// `x` = packed `(layer_tag << 24) | stable_id`, `y` = `(tex_layer << 8) | (mat_id & 0xFF)`.
    pub entity_mat: [u32; 2],
}

impl Vertex3D {
    pub fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
            0 => Float32x3,
            1 => Float32x3,
            2 => Float32x2,
            3 => Float32x4,
            4 => Uint32x2,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct CpuMesh3D {
    pub vertices: Vec<Vertex3D>,
    pub indices: Vec<u32>,
}

impl CpuMesh3D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
    }

    #[inline]
    pub fn pack_mat(mat_id: u32, layer: MatLayer) -> u32 {
        ((layer as u32) << 8) | (mat_id & 0xFF)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_tri(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        p2: Vec3,
        uv0: Vec2,
        uv1: Vec2,
        uv2: Vec2,
        normal: Vec3,
        c0: [f32; 4],
        c1: [f32; 4],
        c2: [f32; 4],
        entity_id: u32,
        mat_packed: u32,
    ) {
        let base = self.vertices.len() as u32;
        let n = normal.normalize_or_zero();
        let n_arr = if n.length_squared() > 0.001 {
            n.to_array()
        } else {
            [0.0, 1.0, 0.0]
        };
        self.vertices.push(Vertex3D {
            pos: p0.to_array(),
            normal: n_arr,
            uv: uv0.to_array(),
            color_ao: c0,
            entity_mat: [entity_id, mat_packed],
        });
        self.vertices.push(Vertex3D {
            pos: p1.to_array(),
            normal: n_arr,
            uv: uv1.to_array(),
            color_ao: c1,
            entity_mat: [entity_id, mat_packed],
        });
        self.vertices.push(Vertex3D {
            pos: p2.to_array(),
            normal: n_arr,
            uv: uv2.to_array(),
            color_ao: c2,
            entity_mat: [entity_id, mat_packed],
        });
        self.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }

    /// Pushes a counter-clockwise outward-facing quad `(p0, p1, p2, p3)`.
    #[allow(clippy::too_many_arguments)]
    pub fn push_quad(
        &mut self,
        p0: Vec3,
        p1: Vec3,
        p2: Vec3,
        p3: Vec3,
        uv0: Vec2,
        uv1: Vec2,
        uv2: Vec2,
        uv3: Vec2,
        c0: [f32; 4],
        c1: [f32; 4],
        c2: [f32; 4],
        c3: [f32; 4],
        entity_id: u32,
        mat_packed: u32,
    ) {
        let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        let base = self.vertices.len() as u32;
        let n_arr = if normal.length_squared() > 0.001 {
            normal.to_array()
        } else {
            [0.0, 1.0, 0.0]
        };
        self.vertices.push(Vertex3D {
            pos: p0.to_array(),
            normal: n_arr,
            uv: uv0.to_array(),
            color_ao: c0,
            entity_mat: [entity_id, mat_packed],
        });
        self.vertices.push(Vertex3D {
            pos: p1.to_array(),
            normal: n_arr,
            uv: uv1.to_array(),
            color_ao: c1,
            entity_mat: [entity_id, mat_packed],
        });
        self.vertices.push(Vertex3D {
            pos: p2.to_array(),
            normal: n_arr,
            uv: uv2.to_array(),
            color_ao: c2,
            entity_mat: [entity_id, mat_packed],
        });
        self.vertices.push(Vertex3D {
            pos: p3.to_array(),
            normal: n_arr,
            uv: uv3.to_array(),
            color_ao: c3,
            entity_mat: [entity_id, mat_packed],
        });
        self.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    /// Pushes an oriented 3D box whose bottom sits at `base_center.y` and extends upward by `size.y`.
    /// `layers = [front(+Z), back(-Z), right(+X), left(-X), top(+Y), bottom(-Y)]`.
    #[allow(clippy::too_many_arguments)]
    pub fn push_oriented_box(
        &mut self,
        base_center: Vec3,
        size: Vec3,
        yaw_rad: f32,
        layers: [MatLayer; 6],
        mat_id: u32,
        uv_scale: f32,
        tint: [f32; 3],
        ao_bot: f32,
        ao_top: f32,
        emissive: f32,
        entity_id: u32,
    ) {
        let hx = size.x * 0.5;
        let hy = size.y;
        let hz = size.z * 0.5;
        let rot = Quat::from_rotation_y(yaw_rad);
        let xform = |lx: f32, ly: f32, lz: f32| base_center + rot * Vec3::new(lx, ly, lz);
        let cb = [tint[0] * ao_bot, tint[1] * ao_bot, tint[2] * ao_bot, emissive];
        let ct = [tint[0] * ao_top, tint[1] * ao_top, tint[2] * ao_top, emissive];

        let ux = (size.x * uv_scale).max(0.25);
        let uy = (size.y * uv_scale).max(0.25);
        let uz = (size.z * uv_scale).max(0.25);

        // +Z front (facing South / camera)
        self.push_quad(
            xform(-hx, 0.0, hz),
            xform(hx, 0.0, hz),
            xform(hx, hy, hz),
            xform(-hx, hy, hz),
            Vec2::new(0.0, uy),
            Vec2::new(ux, uy),
            Vec2::new(ux, 0.0),
            Vec2::new(0.0, 0.0),
            cb,
            cb,
            ct,
            ct,
            entity_id,
            Self::pack_mat(mat_id, layers[0]),
        );
        // -Z back (facing North)
        self.push_quad(
            xform(hx, 0.0, -hz),
            xform(-hx, 0.0, -hz),
            xform(-hx, hy, -hz),
            xform(hx, hy, -hz),
            Vec2::new(0.0, uy),
            Vec2::new(ux, uy),
            Vec2::new(ux, 0.0),
            Vec2::new(0.0, 0.0),
            cb,
            cb,
            ct,
            ct,
            entity_id,
            Self::pack_mat(mat_id, layers[1]),
        );
        // +X right (East)
        self.push_quad(
            xform(hx, 0.0, hz),
            xform(hx, 0.0, -hz),
            xform(hx, hy, -hz),
            xform(hx, hy, hz),
            Vec2::new(0.0, uy),
            Vec2::new(uz, uy),
            Vec2::new(uz, 0.0),
            Vec2::new(0.0, 0.0),
            cb,
            cb,
            ct,
            ct,
            entity_id,
            Self::pack_mat(mat_id, layers[2]),
        );
        // -X left (West)
        self.push_quad(
            xform(-hx, 0.0, -hz),
            xform(-hx, 0.0, hz),
            xform(-hx, hy, hz),
            xform(-hx, hy, -hz),
            Vec2::new(0.0, uy),
            Vec2::new(uz, uy),
            Vec2::new(uz, 0.0),
            Vec2::new(0.0, 0.0),
            cb,
            cb,
            ct,
            ct,
            entity_id,
            Self::pack_mat(mat_id, layers[3]),
        );
        // +Y top
        self.push_quad(
            xform(-hx, hy, hz),
            xform(hx, hy, hz),
            xform(hx, hy, -hz),
            xform(-hx, hy, -hz),
            Vec2::new(0.0, uz),
            Vec2::new(ux, uz),
            Vec2::new(ux, 0.0),
            Vec2::new(0.0, 0.0),
            ct,
            ct,
            ct,
            ct,
            entity_id,
            Self::pack_mat(mat_id, layers[4]),
        );
    }

    /// Pushes a tapered cylinder / barrel (with optional mid-bulge) standing on `base_center`.
    #[allow(clippy::too_many_arguments)]
    pub fn push_cylinder(
        &mut self,
        base_center: Vec3,
        r_bot: f32,
        r_mid: f32,
        r_top: f32,
        height: f32,
        segs: u32,
        side_layer: MatLayer,
        top_layer: MatLayer,
        mat_id: u32,
        tint: [f32; 3],
        ao_bot: f32,
        ao_top: f32,
        entity_id: u32,
    ) {
        let segs = segs.max(5);
        let rings = [
            (0.0, r_bot, ao_bot, 1.0_f32),
            (height * 0.5, r_mid, (ao_bot + ao_top) * 0.52, 0.5_f32),
            (height, r_top, ao_top, 0.0_f32),
        ];
        let side_mat = Self::pack_mat(mat_id, side_layer);
        let top_mat = Self::pack_mat(mat_id, top_layer);

        for r_idx in 0..2 {
            let (y0, rad0, ao0, v0) = rings[r_idx];
            let (y1, rad1, ao1, v1) = rings[r_idx + 1];
            let c0 = [tint[0] * ao0, tint[1] * ao0, tint[2] * ao0, 0.0];
            let c1 = [tint[0] * ao1, tint[1] * ao1, tint[2] * ao1, 0.0];
            for s in 0..segs {
                let a0 = (s as f32 / segs as f32) * TAU;
                let a1 = ((s + 1) as f32 / segs as f32) * TAU;
                let (s0, cs0) = a0.sin_cos();
                let (s1, cs1) = a1.sin_cos();
                let p00 = base_center + Vec3::new(cs0 * rad0, y0, s0 * rad0);
                let p10 = base_center + Vec3::new(cs1 * rad0, y0, s1 * rad0);
                let p11 = base_center + Vec3::new(cs1 * rad1, y1, s1 * rad1);
                let p01 = base_center + Vec3::new(cs0 * rad1, y1, s0 * rad1);
                let u0 = s as f32 / segs as f32 * 2.0;
                let u1 = (s + 1) as f32 / segs as f32 * 2.0;
                // Note: in Y-up RH with angle increasing from +X toward +Z, outward normal is (p10-p00) x (p01-p00) = inward,
                // so wind p00 -> p01 -> p11 -> p10 for outward normals!
                self.push_quad(
                    p00,
                    p01,
                    p11,
                    p10,
                    Vec2::new(u0, v0),
                    Vec2::new(u0, v1),
                    Vec2::new(u1, v1),
                    Vec2::new(u1, v0),
                    c0,
                    c1,
                    c1,
                    c0,
                    entity_id,
                    side_mat,
                );
            }
        }

        // Top cap
        let top_center = base_center + Vec3::new(0.0, height, 0.0);
        let ct = [tint[0] * ao_top, tint[1] * ao_top, tint[2] * ao_top, 0.0];
        for s in 0..segs {
            let a0 = (s as f32 / segs as f32) * TAU;
            let a1 = ((s + 1) as f32 / segs as f32) * TAU;
            let (s0, cs0) = a0.sin_cos();
            let (s1, cs1) = a1.sin_cos();
            let p0 = base_center + Vec3::new(cs0 * r_top, height, s0 * r_top);
            let p1 = base_center + Vec3::new(cs1 * r_top, height, s1 * r_top);
            self.push_tri(
                top_center,
                p1,
                p0,
                Vec2::new(0.5, 0.5),
                Vec2::new(0.5 + cs1 * 0.45, 0.5 + s1 * 0.45),
                Vec2::new(0.5 + cs0 * 0.45, 0.5 + s0 * 0.45),
                Vec3::Y,
                ct,
                ct,
                ct,
                entity_id,
                top_mat,
            );
        }
    }

    /// Pushes a sculpted 3D faceted foliage cluster (ellipsoid with organic jitter & top-to-bottom AO).
    #[allow(clippy::too_many_arguments)]
    pub fn push_foliage_cluster(
        &mut self,
        center: Vec3,
        radii: Vec3,
        seed: u32,
        layer: MatLayer,
        mat_id: u32,
        tint: [f32; 3],
        entity_id: u32,
    ) {
        let stacks = 5usize;
        let slices = 10usize;
        let mat = Self::pack_mat(mat_id, layer);
        let vert_at = |st: usize, sl: usize| -> (Vec3, f32) {
            let phi = -PI * 0.5 + (st as f32 / stacks as f32) * PI;
            let theta = (sl % slices) as f32 / slices as f32 * TAU;
            let cp = phi.cos();
            let sp = phi.sin();
            let (st_h, ct_h) = theta.sin_cos();
            // Keep exact pole convergence at st == 0 and st == stacks so zero pinhole gaps appear!
            let bump = if st == 0 || st == stacks {
                1.0
            } else {
                let h = hash_f32(
                    seed.wrapping_mul(73)
                        ^ ((st as u32).wrapping_mul(31))
                        ^ (((sl % slices) as u32).wrapping_mul(97)),
                );
                0.90 + h * 0.20
            };
            let local = Vec3::new(ct_h * cp * radii.x, sp * radii.y, st_h * cp * radii.z) * bump;
            let ao = (0.58 + (sp * 0.5 + 0.5) * 0.48).clamp(0.45, 1.08);
            (center + local, ao)
        };

        for st in 0..stacks {
            for sl in 0..slices {
                let (p00, ao00) = vert_at(st, sl);
                let (p10, ao10) = vert_at(st, sl + 1);
                let (p11, ao11) = vert_at(st + 1, sl + 1);
                let (p01, ao01) = vert_at(st + 1, sl);

                let u0 = sl as f32 / slices as f32 * 2.2;
                let u1 = (sl + 1) as f32 / slices as f32 * 2.2;
                let v0 = st as f32 / stacks as f32 * 1.4;
                let v1 = (st + 1) as f32 / stacks as f32 * 1.4;
                let c = |ao: f32| [tint[0] * ao, tint[1] * ao, tint[2] * ao, 0.0];

                // Outward normal winding
                self.push_quad(
                    p00,
                    p01,
                    p11,
                    p10,
                    Vec2::new(u0, v0),
                    Vec2::new(u0, v1),
                    Vec2::new(u1, v1),
                    Vec2::new(u1, v0),
                    c(ao00),
                    c(ao01),
                    c(ao11),
                    c(ao10),
                    entity_id,
                    mat,
                );
            }
        }
    }

    pub fn append_transformed(&mut self, other: &CpuMesh3D, transform: Mat4, entity_id_override: Option<u32>) {
        let base = self.vertices.len() as u32;
        for v in &other.vertices {
            let p = transform.transform_point3(Vec3::from_array(v.pos));
            let n = transform
                .transform_vector3(Vec3::from_array(v.normal))
                .normalize_or_zero();
            let mut nv = *v;
            nv.pos = p.to_array();
            nv.normal = if n.length_squared() > 0.001 {
                n.to_array()
            } else {
                [0.0, 1.0, 0.0]
            };
            if let Some(eid) = entity_id_override {
                nv.entity_mat[0] = eid;
            }
            self.vertices.push(nv);
        }
        for &idx in &other.indices {
            self.indices.push(base + idx);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Pure-Rust glTF 2.0 / Binary GLB Loader (supports .glb and .gltf + .bin)
// ─────────────────────────────────────────────────────────────────────────────

pub fn load_gltf_or_glb(path: &Path, entity_id: u32, mat_id: u32) -> EngineResult<CpuMesh3D> {
    let bytes = std::fs::read(path).map_err(|source| EngineError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    let (json_val, embedded_bin): (serde_json::Value, Option<&[u8]>) =
        if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
            let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            if version != 2 {
                return Err(EngineError::Validation {
                    stage: ErrorStage::Baker,
                    message: format!("unsupported GLB version {version} in {}", path.display()),
                });
            }
            let mut offset = 12usize;
            let mut json_chunk: Option<&[u8]> = None;
            let mut bin_chunk: Option<&[u8]> = None;
            while offset + 8 <= bytes.len() {
                let chunk_len = u32::from_le_bytes([
                    bytes[offset],
                    bytes[offset + 1],
                    bytes[offset + 2],
                    bytes[offset + 3],
                ]) as usize;
                let chunk_type = &bytes[offset + 4..offset + 8];
                let data_start = offset + 8;
                let data_end = (data_start + chunk_len).min(bytes.len());
                if chunk_type == b"JSON" {
                    json_chunk = Some(&bytes[data_start..data_end]);
                } else if chunk_type == b"BIN\0" {
                    bin_chunk = Some(&bytes[data_start..data_end]);
                }
                offset = data_end;
            }
            let jc = json_chunk.ok_or_else(|| EngineError::Validation {
                stage: ErrorStage::Baker,
                message: format!("GLB missing JSON chunk in {}", path.display()),
            })?;
            let v: serde_json::Value =
                serde_json::from_slice(jc).map_err(|err| EngineError::Validation {
                    stage: ErrorStage::Baker,
                    message: format!("GLB JSON parse failed in {}: {err}", path.display()),
                })?;
            (v, bin_chunk)
        } else {
            let v: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|err| EngineError::Validation {
                    stage: ErrorStage::Baker,
                    message: format!("glTF JSON parse failed in {}: {err}", path.display()),
                })?;
            (v, None)
        };

    // Resolve buffers
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    if let Some(arr) = json_val.get("buffers").and_then(|v| v.as_array()) {
        for (idx, b) in arr.iter().enumerate() {
            if let Some(uri) = b.get("uri").and_then(|u| u.as_str()) {
                if let Some(b64) = uri.split_once(";base64,").map(|(_, d)| d) {
                    buffers.push(decode_base64_simple(b64));
                } else {
                    let bin_path = path.parent().unwrap_or_else(|| Path::new(".")).join(uri);
                    let data = std::fs::read(&bin_path).map_err(|source| EngineError::Io {
                        path: bin_path,
                        source,
                    })?;
                    buffers.push(data);
                }
            } else if idx == 0 {
                if let Some(eb) = embedded_bin {
                    buffers.push(eb.to_vec());
                } else {
                    buffers.push(Vec::new());
                }
            } else {
                buffers.push(Vec::new());
            }
        }
    } else if let Some(eb) = embedded_bin {
        buffers.push(eb.to_vec());
    }

    let buffer_views = json_val
        .get("bufferViews")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let accessors = json_val
        .get("accessors")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let materials = json_val
        .get("materials")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let meshes = json_val
        .get("meshes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let nodes = json_val
        .get("nodes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let read_accessor_slice = |acc_idx: usize| -> Option<(&[u8], usize, usize, u32)> {
        let acc = accessors.get(acc_idx)?;
        let bv_idx = acc.get("bufferView")?.as_u64()? as usize;
        let bv = buffer_views.get(bv_idx)?;
        let buf_idx = bv.get("buffer")?.as_u64()? as usize;
        let buf = buffers.get(buf_idx)?;
        let bv_off = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let acc_off = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let count = acc.get("count")?.as_u64()? as usize;
        let comp_type = acc.get("componentType")?.as_u64()? as u32;
        let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let start = bv_off + acc_off;
        if start > buf.len() {
            return None;
        }
        Some((&buf[start..], count, stride, comp_type))
    };

    let mut out = CpuMesh3D::new();
    let mat_packed = CpuMesh3D::pack_mat(mat_id, MatLayer::Terrace);

    let mut emit_mesh = |mesh_idx: usize, world_xform: Mat4| {
        let Some(mesh) = meshes.get(mesh_idx) else {
            return;
        };
        let Some(prims) = mesh.get("primitives").and_then(|p| p.as_array()) else {
            return;
        };
        for prim in prims {
            let Some(attrs) = prim.get("attributes") else {
                continue;
            };
            let Some(pos_idx) = attrs.get("POSITION").and_then(|v| v.as_u64()).map(|v| v as usize) else {
                continue;
            };
            let Some((pos_bytes, v_count, pos_stride, pos_ct)) = read_accessor_slice(pos_idx) else {
                continue;
            };
            if pos_ct != 5126 || v_count == 0 {
                continue;
            }
            let p_step = if pos_stride > 0 { pos_stride } else { 12 };
            let mut positions = Vec::with_capacity(v_count);
            for i in 0..v_count {
                let o = i * p_step;
                if o + 12 > pos_bytes.len() {
                    break;
                }
                let p = Vec3::new(
                    f32::from_le_bytes(pos_bytes[o..o + 4].try_into().unwrap()),
                    f32::from_le_bytes(pos_bytes[o + 4..o + 8].try_into().unwrap()),
                    f32::from_le_bytes(pos_bytes[o + 8..o + 12].try_into().unwrap()),
                );
                positions.push(world_xform.transform_point3(p));
            }

            let mut normals = vec![Vec3::ZERO; positions.len()];
            let mut has_normals = false;
            if let Some(n_idx) = attrs.get("NORMAL").and_then(|v| v.as_u64()).map(|v| v as usize) {
                if let Some((n_bytes, n_count, n_stride, 5126)) = read_accessor_slice(n_idx) {
                    let n_step = if n_stride > 0 { n_stride } else { 12 };
                    for (i, dst) in normals.iter_mut().enumerate().take(n_count) {
                        let o = i * n_step;
                        if o + 12 <= n_bytes.len() {
                            let n = Vec3::new(
                                f32::from_le_bytes(n_bytes[o..o + 4].try_into().unwrap()),
                                f32::from_le_bytes(n_bytes[o + 4..o + 8].try_into().unwrap()),
                                f32::from_le_bytes(n_bytes[o + 8..o + 12].try_into().unwrap()),
                            );
                            *dst = world_xform.transform_vector3(n).normalize_or_zero();
                        }
                    }
                    has_normals = true;
                }
            }

            let mut uvs = vec![Vec2::ZERO; positions.len()];
            if let Some(uv_idx) = attrs
                .get("TEXCOORD_0")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
            {
                if let Some((u_bytes, u_count, u_stride, 5126)) = read_accessor_slice(uv_idx) {
                    let u_step = if u_stride > 0 { u_stride } else { 8 };
                    for (i, dst) in uvs.iter_mut().enumerate().take(u_count) {
                        let o = i * u_step;
                        if o + 8 <= u_bytes.len() {
                            *dst = Vec2::new(
                                f32::from_le_bytes(u_bytes[o..o + 4].try_into().unwrap()),
                                f32::from_le_bytes(u_bytes[o + 4..o + 8].try_into().unwrap()),
                            );
                        }
                    }
                }
            }

            let mut base_color = [0.85_f32, 0.85, 0.85];
            let mut em_boost = 0.0_f32;
            if let Some(m_idx) = prim.get("material").and_then(|v| v.as_u64()).map(|v| v as usize) {
                if let Some(mat) = materials.get(m_idx) {
                    if let Some(bcf) = mat
                        .get("pbrMetallicRoughness")
                        .and_then(|p| p.get("baseColorFactor"))
                        .and_then(|a| a.as_array())
                    {
                        if bcf.len() >= 3 {
                            base_color = [
                                bcf[0].as_f64().unwrap_or(1.0) as f32,
                                bcf[1].as_f64().unwrap_or(1.0) as f32,
                                bcf[2].as_f64().unwrap_or(1.0) as f32,
                            ];
                        }
                    }
                    if let Some(ef) = mat.get("emissiveFactor").and_then(|a| a.as_array()) {
                        if ef.len() >= 3 {
                            let e_max = ef[0]
                                .as_f64()
                                .unwrap_or(0.0)
                                .max(ef[1].as_f64().unwrap_or(0.0))
                                .max(ef[2].as_f64().unwrap_or(0.0));
                            em_boost = e_max as f32;
                        }
                    }
                }
            }

            let mut prim_indices: Vec<u32> = Vec::new();
            if let Some(idx_acc) = prim.get("indices").and_then(|v| v.as_u64()).map(|v| v as usize) {
                if let Some((i_bytes, i_count, _, i_ct)) = read_accessor_slice(idx_acc) {
                    match i_ct {
                        5121 => {
                            for &b in i_bytes.iter().take(i_count) {
                                prim_indices.push(b as u32);
                            }
                        }
                        5123 => {
                            for i in 0..i_count {
                                let o = i * 2;
                                if o + 2 <= i_bytes.len() {
                                    prim_indices.push(u16::from_le_bytes([i_bytes[o], i_bytes[o + 1]]) as u32);
                                }
                            }
                        }
                        5125 => {
                            for i in 0..i_count {
                                let o = i * 4;
                                if o + 4 <= i_bytes.len() {
                                    prim_indices.push(u32::from_le_bytes(
                                        i_bytes[o..o + 4].try_into().unwrap(),
                                    ));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                prim_indices = (0..positions.len() as u32).collect();
            }

            if !has_normals {
                for tri in prim_indices.as_chunks::<3>().0 {
                    let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
                    if i0 < positions.len() && i1 < positions.len() && i2 < positions.len() {
                        let fnrm = (positions[i1] - positions[i0])
                            .cross(positions[i2] - positions[i0])
                            .normalize_or_zero();
                        normals[i0] += fnrm;
                        normals[i1] += fnrm;
                        normals[i2] += fnrm;
                    }
                }
                for n in &mut normals {
                    *n = if n.length_squared() > 1e-6 {
                        n.normalize()
                    } else {
                        Vec3::Y
                    };
                }
            }

            let base = out.vertices.len() as u32;
            for i in 0..positions.len() {
                out.vertices.push(Vertex3D {
                    pos: positions[i].to_array(),
                    normal: normals[i].to_array(),
                    uv: uvs[i].to_array(),
                    color_ao: [base_color[0], base_color[1], base_color[2], em_boost],
                    entity_mat: [entity_id, mat_packed],
                });
            }
            for idx in prim_indices {
                if (idx as usize) < positions.len() {
                    out.indices.push(base + idx);
                }
            }
        }
    };

    if nodes.is_empty() {
        for mi in 0..meshes.len() {
            emit_mesh(mi, Mat4::IDENTITY);
        }
    } else {
        let mut visited = vec![false; nodes.len()];
        fn visit_node(
            idx: usize,
            parent: Mat4,
            nodes: &[serde_json::Value],
            visited: &mut [bool],
            emit: &mut dyn FnMut(usize, Mat4),
        ) {
            if idx >= nodes.len() || visited[idx] {
                return;
            }
            visited[idx] = true;
            let node = &nodes[idx];
            let local = node_local_matrix(node);
            let world = parent * local;
            if let Some(mi) = node.get("mesh").and_then(|v| v.as_u64()) {
                emit(mi as usize, world);
            }
            if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                for ch in children {
                    if let Some(ci) = ch.as_u64() {
                        visit_node(ci as usize, world, nodes, visited, emit);
                    }
                }
            }
        }
        for i in 0..nodes.len() {
            if !visited[i] {
                visit_node(i, Mat4::IDENTITY, &nodes, &mut visited, &mut emit_mesh);
            }
        }
    }

    Ok(out)
}

fn node_local_matrix(node: &serde_json::Value) -> Mat4 {
    if let Some(m) = node.get("matrix").and_then(|v| v.as_array()) {
        if m.len() == 16 {
            let mut cols = [0.0f32; 16];
            for (i, v) in m.iter().enumerate() {
                cols[i] = v.as_f64().unwrap_or(0.0) as f32;
            }
            return Mat4::from_cols_array(&cols);
        }
    }
    let t = node
        .get("translation")
        .and_then(|v| v.as_array())
        .filter(|a| a.len() >= 3)
        .map(|a| {
            Vec3::new(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
            )
        })
        .unwrap_or(Vec3::ZERO);
    let r = node
        .get("rotation")
        .and_then(|v| v.as_array())
        .filter(|a| a.len() >= 4)
        .map(|a| {
            Quat::from_xyzw(
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
                a[3].as_f64().unwrap_or(1.0) as f32,
            )
            .normalize()
        })
        .unwrap_or(Quat::IDENTITY);
    let s = node
        .get("scale")
        .and_then(|v| v.as_array())
        .filter(|a| a.len() >= 3)
        .map(|a| {
            Vec3::new(
                a[0].as_f64().unwrap_or(1.0) as f32,
                a[1].as_f64().unwrap_or(1.0) as f32,
                a[2].as_f64().unwrap_or(1.0) as f32,
            )
        })
        .unwrap_or(Vec3::ONE);
    Mat4::from_scale_rotation_translation(s, r, t)
}

fn decode_base64_simple(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    out
}

// ─────────────────────────────────────────────────────────────────────────────
// High-Craft Pixel-Art 3D Material Texture Array (64x64 x 22 layers)
// ─────────────────────────────────────────────────────────────────────────────

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

#[inline]
fn hash_f32(seed: u32) -> f32 {
    (hash_u32(seed) & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let h = hash_u32(
        (x as u32).wrapping_mul(374_761_393)
            ^ (y as u32).wrapping_mul(668_265_263)
            ^ seed.wrapping_mul(1_442_695_041),
    );
    (h & 0xFFFF) as f32 / 65535.0
}

#[inline]
fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round().clamp(0.0, 255.0) as u8,
    ]
}

#[inline]
fn scale_rgb(c: [u8; 3], s: f32) -> [u8; 3] {
    [
        ((c[0] as f32) * s).round().clamp(0.0, 255.0) as u8,
        ((c[1] as f32) * s).round().clamp(0.0, 255.0) as u8,
        ((c[2] as f32) * s).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Builds the deterministic `64x64 x MAT_LAYER_COUNT` pixel-art albedo & auxiliary maps.
/// `aux_rgba`: `R = micro_normal_x`, `G = micro_normal_y`, `B = roughness`, `A = emissive`.
pub fn build_hd2d_material_layers() -> (Vec<u8>, Vec<u8>) {
    let s = MAT_TEX_SIZE as usize;
    let layer_bytes = s * s * 4;
    let mut albedo = vec![0u8; layer_bytes * MAT_LAYER_COUNT as usize];
    let mut aux = vec![0u8; layer_bytes * MAT_LAYER_COUNT as usize];

    for layer_idx in 0..MAT_LAYER_COUNT {
        let base = (layer_idx as usize) * layer_bytes;
        for y in 0..s {
            for x in 0..s {
                let (rgb, nx, ny, rough, emissive) = eval_pixel_material(layer_idx, x as i32, y as i32);
                let o = base + (y * s + x) * 4;
                albedo[o] = rgb[0];
                albedo[o + 1] = rgb[1];
                albedo[o + 2] = rgb[2];
                albedo[o + 3] = 255;

                aux[o] = ((nx * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                aux[o + 1] = ((ny * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                aux[o + 2] = (rough.clamp(0.0, 1.0) * 255.0).round() as u8;
                aux[o + 3] = (emissive.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    (albedo, aux)
}

fn eval_pixel_material(layer: u32, x: i32, y: i32) -> ([u8; 3], f32, f32, f32, f32) {
    match layer {
        // 0: Harbor Cobblestone
        0 => {
            let row = y / 8;
            let off = (row & 1) * 6;
            let col = ((x + off) % 64) / 12;
            let lx = (x + off) % 12;
            let ly = y % 8;
            let is_mortar = lx == 0 || ly == 0 || (lx == 1 && (ly == 1 || ly == 7));
            let stone_n = hash2(col, row, 101);
            let speck = hash2(x, y, 102);
            if is_mortar {
                let moss = if hash2(col, row, 103) > 0.78 && speck > 0.55 {
                    [64, 82, 56]
                } else {
                    [54, 58, 66]
                };
                (moss, 0.0, 0.0, 0.94, 0.0)
            } else {
                let base = lerp_rgb([126, 132, 140], [164, 156, 146], stone_n);
                let bevel = if ly == 1 || lx == 1 {
                    1.12
                } else if ly == 7 || lx == 11 {
                    0.82
                } else {
                    0.94 + speck * 0.12
                };
                let nx = if lx == 1 { -0.45 } else if lx == 11 { 0.45 } else { (speck - 0.5) * 0.12 };
                let ny = if ly == 1 { -0.45 } else if ly == 7 { 0.45 } else { 0.0 };
                (scale_rgb(base, bevel), nx, ny, 0.80, 0.0)
            }
        }
        // 1: Upper Terrace Warm Sandstone Flagstone
        1 => {
            let row = y / 16;
            let off = (row & 1) * 8;
            let col = ((x + off) % 64) / 16;
            let lx = (x + off) % 16;
            let ly = y % 16;
            let mortar = lx == 0 || ly == 0;
            let n = hash2(col, row, 201);
            let grain = hash2(x, y, 202);
            if mortar {
                ([92, 82, 70], 0.0, 0.0, 0.92, 0.0)
            } else {
                let base = lerp_rgb([196, 174, 142], [218, 198, 166], n);
                let b = if lx == 1 || ly == 1 {
                    1.08
                } else if lx == 15 || ly == 15 {
                    0.86
                } else {
                    0.96 + grain * 0.08
                };
                let nx = if lx == 1 { -0.35 } else if lx == 15 { 0.35 } else { 0.0 };
                let ny = if ly == 1 { -0.35 } else if ly == 15 { 0.35 } else { 0.0 };
                (scale_rgb(base, b), nx, ny, 0.84, 0.0)
            }
        }
        // 2: Lush Harbor Meadow Grass
        2 => {
            let patch = hash2(x / 4, y / 4, 301);
            let blade = hash2(x, y / 2, 302);
            let fine = hash2(x, y, 303);
            let mut col = lerp_rgb([74, 118, 54], [116, 156, 68], patch * 0.65 + blade * 0.35);
            if fine > 0.975 {
                col = [224, 214, 140]; // tiny wildflower highlight
            } else if fine < 0.14 {
                col = scale_rgb(col, 0.78);
            }
            (col, (fine - 0.5) * 0.25, (blade - 0.5) * 0.25, 0.88, 0.0)
        }
        // 3: Heavy Harbor Masonry Retaining / Sea Wall
        3 => {
            let row = y / 10;
            let off = (row & 1) * 8;
            let col = ((x + off) % 64) / 16;
            let lx = (x + off) % 16;
            let ly = y % 10;
            let mortar = lx == 0 || ly == 0;
            let n = hash2(col, row, 401);
            let grain = hash2(x, y, 402);
            let damp = if y > 48 { 0.72 } else { 1.0 };
            if mortar {
                ([38, 42, 48], 0.0, 0.0, 0.95, 0.0)
            } else {
                let mut base = lerp_rgb([82, 86, 94], [118, 114, 108], n);
                if y < 14 && hash2(x / 3, y / 3, 403) > 0.72 {
                    base = lerp_rgb(base, [66, 98, 52], 0.65); // hanging moss near top
                }
                let b = if ly == 1 {
                    1.14
                } else if ly == 9 {
                    0.76
                } else {
                    0.92 + grain * 0.14
                };
                let ny = if ly == 1 { -0.5 } else if ly == 9 { 0.5 } else { 0.0 };
                (scale_rgb(base, b * damp), (grain - 0.5) * 0.18, ny, 0.86, 0.0)
            }
        }
        // 4: Granite Stair Tread & Riser
        4 => {
            let col = x / 16;
            let lx = x % 16;
            let grain = hash2(x, y, 501);
            let block_n = hash2(col, y / 32, 502);
            if lx == 0 {
                ([68, 70, 74], 0.0, 0.0, 0.90, 0.0)
            } else {
                let base = lerp_rgb([162, 156, 146], [190, 182, 168], block_n);
                let nosing = if y < 6 { 1.12 } else if y > 58 { 0.82 } else { 0.95 + grain * 0.1 };
                (scale_rgb(base, nosing), 0.0, if y < 6 { -0.35 } else { 0.0 }, 0.82, 0.0)
            }
        }
        // 5: Weathered Pier Oak Planks
        5 => {
            let plank = y / 8;
            let ly = y % 8;
            let seam = ly == 0 || (x == ((plank * 23) % 48) + 8);
            let p_var = hash2(plank, 0, 601);
            let grain = hash2(x / 3, y, 602);
            if seam {
                ([54, 36, 24], 0.0, 0.0, 0.94, 0.0)
            } else {
                let base = lerp_rgb([142, 102, 64], [174, 128, 82], p_var);
                let nail = (x == 4 || x == 60) && (ly == 3 || ly == 4);
                if nail {
                    ([58, 56, 62], 0.0, 0.0, 0.45, 0.0)
                } else {
                    let b = if ly == 1 { 1.10 } else if ly == 7 { 0.84 } else { 0.93 + grain * 0.14 };
                    (scale_rgb(base, b), 0.0, if ly == 1 { -0.3 } else { 0.0 }, 0.78, 0.0)
                }
            }
        }
        // 6: Timber-Framed Tavern Cream Plaster Wall
        6 => {
            let is_beam = !(5..59).contains(&x)
                || !(5..59).contains(&y)
                || (29..34).contains(&y)
                || (30..34).contains(&x);
            let diag = (x - y).abs() <= 2 && x > 5 && x < 30 && y > 5 && y < 29;
            let grain = hash2(x, y, 701);
            if is_beam || diag {
                let wood = lerp_rgb([84, 54, 34], [108, 72, 44], hash2(x / 2, y / 4, 702));
                (scale_rgb(wood, 0.92 + grain * 0.16), 0.2, 0.0, 0.82, 0.0)
            } else {
                let plaster = lerp_rgb([224, 210, 184], [238, 226, 204], hash2(x / 4, y / 4, 703));
                (scale_rgb(plaster, 0.95 + grain * 0.08), (grain - 0.5) * 0.12, 0.0, 0.88, 0.0)
            }
        }
        // 7: Glowing Warm Mullioned Tavern Window (high emissive!)
        7 => {
            let frame = !(6..58).contains(&x) || !(6..58).contains(&y);
            let sill = (54..62).contains(&y) && (2..62).contains(&x);
            let mullion = (30..34).contains(&x) || (30..34).contains(&y);
            if sill {
                ([102, 70, 44], 0.0, -0.4, 0.78, 0.0)
            } else if frame || mullion {
                ([74, 48, 30], 0.0, 0.0, 0.80, 0.0)
            } else {
                let dx = (x as f32 - 32.0) / 26.0;
                let dy = (y as f32 - 34.0) / 26.0;
                let radial = (1.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                let glow = lerp_rgb([238, 152, 54], [255, 238, 168], radial);
                (glow, 0.0, 0.0, 0.22, 0.92)
            }
        }
        // 8: Arched Oak Tavern Door with Glowing Transom
        8 => {
            let frame = !(7..57).contains(&x) || y < 6;
            let transom = !frame && (6..20).contains(&y);
            if frame {
                ([72, 46, 28], 0.0, 0.0, 0.84, 0.0)
            } else if transom {
                let bar = (22..25).contains(&x) || (39..42).contains(&x) || y == 19;
                if bar {
                    ([68, 44, 28], 0.0, 0.0, 0.82, 0.0)
                } else {
                    ([255, 212, 114], 0.0, 0.0, 0.25, 0.85)
                }
            } else {
                let plank = x / 10;
                let seam = x % 10 == 0;
                let hinge = ((28..31).contains(&y) || (50..53).contains(&y)) && x < 24;
                let handle = (44..=48).contains(&x) && (40..=46).contains(&y);
                if hinge || handle {
                    ([58, 60, 66], 0.0, 0.0, 0.32, 0.0)
                } else if seam {
                    ([56, 34, 20], 0.0, 0.0, 0.92, 0.0)
                } else {
                    let base = lerp_rgb([116, 72, 40], [138, 88, 50], hash2(plank, 0, 801));
                    let g = hash2(x, y / 4, 802);
                    (scale_rgb(base, 0.92 + g * 0.14), 0.0, 0.0, 0.78, 0.0)
                }
            }
        }
        // 9: Terracotta Clay Roof Shingles
        9 => {
            let row = y / 8;
            let off = (row & 1) * 4;
            let col = ((x + off) % 64) / 8;
            let lx = (x + off) % 8;
            let ly = y % 8;
            let tile_n = hash2(col, row, 901);
            let grain = hash2(x, y, 902);
            let base = lerp_rgb([168, 66, 44], [206, 94, 56], tile_n);
            let shade = if ly == 7 {
                0.58 // deep overlap shadow
            } else if ly == 0 {
                1.14 // sunlit top ridge
            } else if lx == 0 {
                0.78 // vertical tile seam
            } else {
                0.94 + grain * 0.12
            };
            let ny = if ly == 7 { 0.55 } else if ly == 0 { -0.35 } else { 0.0 };
            (scale_rgb(base, shade), if lx == 0 { -0.3 } else { 0.0 }, ny, 0.74, 0.0)
        }
        // 10: Chimney Brickwork
        10 => {
            let row = y / 8;
            let off = (row & 1) * 8;
            let col = ((x + off) % 64) / 16;
            let lx = (x + off) % 16;
            let ly = y % 8;
            if lx == 0 || ly == 0 {
                ([116, 108, 100], 0.0, 0.0, 0.94, 0.0)
            } else {
                let n = hash2(col, row, 1001);
                let b = lerp_rgb([138, 72, 58], [166, 88, 68], n);
                (scale_rgb(b, 0.92 + hash2(x, y, 1002) * 0.14), 0.0, 0.0, 0.86, 0.0)
            }
        }
        // 11: Gnarled Oak Bark
        11 => {
            let ridge = (x as f32 * 0.45 + (y as f32 * 0.14).sin() * 1.8).sin() * 0.5 + 0.5;
            let n = hash2(x / 2, y / 4, 1101);
            let base = lerp_rgb([64, 44, 30], [108, 78, 52], ridge * 0.7 + n * 0.3);
            (base, (ridge - 0.5) * 0.6, 0.0, 0.90, 0.0)
        }
        // 12: Hand-Pixeled Oak Foliage Cluster
        12 => {
            // Staggered organic pixel-art leaf tufts (zero grid lines!)
            let row = y / 6;
            let stagger = (row * 5) % 9;
            let cx = ((x + stagger) % 64) / 9;
            let lx = ((x + stagger) % 9) - 4;
            let ly = (y % 6) - 3;
            let d2 = (lx * lx + ly * ly * 2) as f32;
            let clump = hash2(cx, row, 1201);
            let macro_n = hash2(x / 12, y / 12, 1205);
            let fine = hash2(x / 2, y / 2, 1202);
            let tuft = if d2 < 8.0 && ly <= 0 {
                0.86
            } else if d2 < 17.0 {
                0.54
            } else {
                0.22
            };
            let t = (tuft * 0.56 + clump * 0.20 + macro_n * 0.14 + fine * 0.10).clamp(0.0, 1.0);
            let col = if t > 0.74 {
                lerp_rgb([122, 168, 66], [164, 194, 84], (t - 0.74) / 0.26)
            } else if t > 0.38 {
                lerp_rgb([62, 114, 52], [122, 168, 66], (t - 0.38) / 0.36)
            } else {
                lerp_rgb([34, 68, 42], [62, 114, 52], t / 0.38)
            };
            (col, (lx as f32) * 0.08, (ly as f32) * 0.08, 0.78, 0.0)
        }
        // 13: Distant Pine / Cypress Foliage
        13 => {
            let clump = hash2(x / 6, y / 6, 1301);
            let fine = hash2(x / 2, y / 2, 1302);
            let t = (clump * 0.6 + fine * 0.4).clamp(0.0, 1.0);
            let col = lerp_rgb([34, 68, 56], [84, 126, 82], t);
            (col, (fine - 0.5) * 0.3, (clump - 0.5) * 0.3, 0.80, 0.0)
        }
        // 14: Braced Wooden Cargo Crate
        14 => {
            let border = !(8..56).contains(&x) || !(8..56).contains(&y);
            let diag = (x - y).abs() <= 4;
            let grain = hash2(x / 3, y, 1401);
            let bolt = (x == 4 || x == 59) && (y == 4 || y == 59);
            if bolt {
                ([56, 58, 64], 0.0, 0.0, 0.35, 0.0)
            } else if border || diag {
                let edge = x == 7 || x == 56 || y == 7 || y == 56;
                let wood = lerp_rgb([154, 108, 62], [176, 128, 76], grain);
                (scale_rgb(wood, if edge { 0.72 } else { 1.04 }), 0.0, 0.0, 0.78, 0.0)
            } else {
                let plank_seam = y % 12 == 0;
                if plank_seam {
                    ([68, 44, 24], 0.0, 0.0, 0.92, 0.0)
                } else {
                    let wood = lerp_rgb([124, 84, 48], [146, 102, 58], hash2(0, y / 12, 1402));
                    (scale_rgb(wood, 0.92 + grain * 0.14), 0.0, 0.0, 0.82, 0.0)
                }
            }
        }
        // 15: Iron-Hooped Oak Barrel Staves
        15 => {
            let hoop = (11..17).contains(&y) || (47..53).contains(&y);
            let rivet = hoop && (x % 16 == 8) && (y == 14 || y == 50);
            if rivet {
                ([112, 118, 128], 0.0, 0.0, 0.30, 0.0)
            } else if hoop {
                let edge = y == 11 || y == 47;
                let iron = if edge { [78, 84, 94] } else { [50, 54, 62] };
                (iron, 0.0, if edge { -0.4 } else { 0.0 }, 0.36, 0.0)
            } else {
                let stave = x / 8;
                let seam = x % 8 == 0;
                if seam {
                    ([52, 32, 20], 0.0, 0.0, 0.92, 0.0)
                } else {
                    let base = lerp_rgb([116, 76, 44], [144, 96, 56], hash2(stave, 0, 1501));
                    let g = hash2(x, y / 4, 1502);
                    (scale_rgb(base, 0.92 + g * 0.14), 0.0, 0.0, 0.80, 0.0)
                }
            }
        }
        // 16: Barrel Top Lid
        16 => {
            let dx = x - 32;
            let dy = y - 32;
            let r2 = dx * dx + dy * dy;
            if r2 > 26 * 26 {
                ([54, 58, 66], 0.0, 0.0, 0.38, 0.0)
            } else if x % 10 == 0 {
                ([58, 36, 22], 0.0, 0.0, 0.90, 0.0)
            } else {
                let base = lerp_rgb([126, 84, 50], [150, 102, 62], hash2(x / 10, 0, 1601));
                (base, 0.0, 0.0, 0.82, 0.0)
            }
        }
        // 17: Clinker-Built Coastal Boat Hull
        17 => {
            let strake = y / 10;
            let seam = y % 10 == 0;
            let g = hash2(x / 4, y, 1701);
            if seam {
                ([42, 32, 26], 0.0, 0.0, 0.90, 0.0)
            } else if strake < 2 {
                // Painted coastal slate-blue upper gunwale trim
                let col = lerp_rgb([64, 94, 118], [82, 114, 136], g);
                (col, 0.0, 0.0, 0.72, 0.0)
            } else {
                let col = lerp_rgb([138, 92, 54], [166, 114, 68], hash2(0, strake, 1702));
                (scale_rgb(col, 0.93 + g * 0.14), 0.0, 0.0, 0.76, 0.0)
            }
        }
        // 18: Wrought Iron
        18 => {
            let n = hash2(x / 2, y / 2, 1801);
            let col = lerp_rgb([46, 52, 62], [68, 76, 90], n);
            (col, 0.0, 0.0, 0.34, 0.0)
        }
        // 19: Glowing Lantern Glass (strong emissive!)
        19 => {
            let frame = !(6..58).contains(&x) || !(6..58).contains(&y) || (30..34).contains(&x);
            if frame {
                ([44, 48, 56], 0.0, 0.0, 0.38, 0.0)
            } else {
                let dx = (x as f32 - 32.0) / 26.0;
                let dy = (y as f32 - 32.0) / 26.0;
                let core = (1.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                let col = lerp_rgb([255, 166, 54], [255, 248, 198], core);
                (col, 0.0, 0.0, 0.15, 1.0)
            }
        }
        // 20: Harbor Seabed Sand & Submerged Pebbles
        20 => {
            let ripple = (x as f32 * 0.25 + y as f32 * 0.12).sin() * 0.5 + 0.5;
            let n = hash2(x / 2, y / 2, 2001);
            let col = lerp_rgb([42, 62, 68], [72, 92, 88], ripple * 0.55 + n * 0.45);
            (col, (ripple - 0.5) * 0.2, 0.0, 0.92, 0.0)
        }
        // 21: Tavern Rustic Stone Foundation Plinth
        _ => {
            let row = y / 12;
            let off = (row & 1) * 8;
            let col = ((x + off) % 64) / 16;
            let lx = (x + off) % 16;
            let ly = y % 12;
            if lx == 0 || ly == 0 {
                ([52, 50, 50], 0.0, 0.0, 0.94, 0.0)
            } else {
                let base = lerp_rgb([96, 92, 88], [130, 124, 118], hash2(col, row, 2101));
                let b = if ly == 1 { 1.12 } else if ly == 11 { 0.80 } else { 0.96 };
                (scale_rgb(base, b), 0.0, 0.0, 0.88, 0.0)
            }
        }
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Complete 3D Multi-Face Harbor / ARPG World Builder
// ─────────────────────────────────────────────────────────────────────────────

/// Determines the canonical 3D ground elevation at a tile cell `(tx, ty)`.
pub fn resolve_tile_elevation(tilemap: &MultiLayerTileMap, tx: i32, ty: i32) -> f32 {
    let raw_elev = tilemap.get_elevation(tx, ty);
    if raw_elev.abs() > 0.001 {
        return raw_elev;
    }
    let gid = tilemap.get_tile(TileLayer::Ground, tx, ty);
    if gid == 0 {
        return -1.15;
    }
    // Legacy harbor_tiles fallback so existing maps without explicit elevation_dm still get full 3D relief
    match gid {
        1..=8 => 1.55,           // Upper tavern terrace & meadow flanks
        9 | 10 => 1.55,          // Retaining wall top row
        11 | 12 => 0.25,         // Retaining wall base / quay transition
        13 => 1.15,              // Upper grand stair flight
        14 => 0.65,              // Lower grand stair flight
        15 | 16 => 1.25,         // Staircase stone wing walls
        17 | 18 => 0.25,         // Lower cobblestone harbor quay
        19 | 20 => 0.25,         // Harbor sea-wall coping
        21..=24 => 0.36,         // Wooden pier deck extending over water
        _ => 0.25,
    }
}

/// Resolves continuous 3D ground height at arbitrary world `(x, y)` (smoothly interpolated on stairs).
pub fn sample_hd2d_ground_z(tilemap: &MultiLayerTileMap, wx: f32, wy: f32) -> f32 {
    let tx = wx.floor() as i32;
    let ty = wy.floor() as i32;
    let gid = tilemap.get_tile(TileLayer::Ground, tx, ty);
    if gid == 13 || gid == 14 {
        // Smoothly interpolate stairs between row 6 (z=1.55) and row 8 (z=0.25)
        let t = ((wy - 6.0) / 2.0).clamp(0.0, 1.0);
        return 1.55 * (1.0 - t) + 0.25 * t;
    }
    resolve_tile_elevation(tilemap, tx, ty)
}

pub fn build_hd2d_scene_meshes(
    tilemap: &MultiLayerTileMap,
    sim: &SimWorld,
    custom_meshes: &HashMap<String, CpuMesh3D>,
) -> CpuMesh3D {
    let mut mesh = CpuMesh3D::new();
    build_terrain_and_harbor_architecture(&mut mesh, tilemap);
    build_entities_3d(&mut mesh, tilemap, sim, custom_meshes);
    mesh
}

fn build_terrain_and_harbor_architecture(mesh: &mut CpuMesh3D, tilemap: &MultiLayerTileMap) {
    let w = tilemap.width as i32;
    let h = tilemap.height as i32;
    let ground_eid = pack_entity_id(LAYER_TAG_GROUND, 0);

    // 1. Extended perimeter backdrop (northern hillside + eastern/western coastal embankments + distant seabed)
    // so tilted 3D perspective camera never sees floating void cutoffs.
    let pad = 16.0_f32;
    let wf = w as f32;
    let hf = h as f32;
    // Extended seabed under the whole harbor & horizon
    mesh.push_quad(
        Vec3::new(-pad, -1.25, hf + pad),
        Vec3::new(wf + pad, -1.25, hf + pad),
        Vec3::new(wf + pad, -1.25, 10.0),
        Vec3::new(-pad, -1.25, 10.0),
        Vec2::new(0.0, (hf + pad - 10.0) * 0.5),
        Vec2::new((wf + pad * 2.0) * 0.5, (hf + pad - 10.0) * 0.5),
        Vec2::new((wf + pad * 2.0) * 0.5, 0.0),
        Vec2::new(0.0, 0.0),
        [0.85, 0.9, 0.95, 0.0],
        [0.85, 0.9, 0.95, 0.0],
        [0.85, 0.9, 0.95, 0.0],
        [0.85, 0.9, 0.95, 0.0],
        ground_eid,
        CpuMesh3D::pack_mat(2, MatLayer::Seabed),
    );
    // Extended northern hillside meadow rising gently behind the tavern (z = 1.55 -> 3.8)
    mesh.push_quad(
        Vec3::new(-pad, 1.55, 0.0),
        Vec3::new(wf + pad, 1.55, 0.0),
        Vec3::new(wf + pad, 3.8, -14.0),
        Vec3::new(-pad, 3.8, -14.0),
        Vec2::new(0.0, 7.0),
        Vec2::new((wf + pad * 2.0) * 0.5, 7.0),
        Vec2::new((wf + pad * 2.0) * 0.5, 0.0),
        Vec2::new(0.0, 0.0),
        [0.92, 0.95, 0.90, 0.0],
        [0.92, 0.95, 0.90, 0.0],
        [0.78, 0.85, 0.82, 0.0],
        [0.78, 0.85, 0.82, 0.0],
        ground_eid,
        CpuMesh3D::pack_mat(4, MatLayer::Grass),
    );
    // West & East extended coastal flanks
    for &(x0, x1) in &[(-pad, 0.0_f32), (wf, wf + pad)] {
        // Upper terrace continuation aligned cleanly to retaining wall at y = 7.0
        mesh.push_oriented_box(
            Vec3::new((x0 + x1) * 0.5, -1.25, 3.5),
            Vec3::new(x1 - x0, 2.80, 7.0),
            0.0,
            [
                MatLayer::StoneWall,
                MatLayer::StoneWall,
                MatLayer::StoneWall,
                MatLayer::StoneWall,
                MatLayer::Grass,
                MatLayer::StoneWall,
            ],
            2,
            0.5,
            [0.94, 0.96, 0.92],
            0.78,
            1.0,
            0.0,
            ground_eid,
        );
        // Lower quay continuation aligned cleanly from y = 7.0 to sea-wall at y = 12.0
        mesh.push_oriented_box(
            Vec3::new((x0 + x1) * 0.5, -1.25, 9.5),
            Vec3::new(x1 - x0, 1.50, 5.0),
            0.0,
            [
                MatLayer::StoneWall,
                MatLayer::StoneWall,
                MatLayer::StoneWall,
                MatLayer::StoneWall,
                MatLayer::Cobble,
                MatLayer::StoneWall,
            ],
            2,
            0.5,
            [0.95, 0.95, 0.96],
            0.75,
            1.0,
            0.0,
            ground_eid,
        );
    }

    // Background pine & oak tree line along the northern hillside ridge for deep 3D horizon silhouettes
    for &(bx, by, scale, is_pine) in &[
        (-3.5_f32, -2.5_f32, 1.15_f32, true),
        (1.2, -2.0, 1.25, true),
        (4.8, -3.2, 1.05, false),
        (8.0, -3.8, 1.30, true),
        (15.8, -3.4, 1.22, true),
        (19.6, -2.2, 1.15, false),
        (23.5, -2.8, 1.35, true),
        (27.0, -1.8, 1.18, true),
    ] {
        let bz = 1.55 + (-by / 14.0) * 2.25;
        build_tree_3d(
            mesh,
            Vec3::new(bx, bz - 0.1, by),
            scale,
            ((bx * 17.0) as u32).wrapping_add(99),
            is_pine,
            ground_eid,
        );
    }

    // 2. Playable TileMap 3D terrain blocks, stepped grand staircase, retaining wall & wooden pier
    for ty in 0..h {
        for tx in 0..w {
            let gid = tilemap.get_tile(TileLayer::Ground, tx, ty);
            if gid == 0 {
                continue;
            }
            let x0 = tx as f32;
            let x1 = x0 + 1.0;
            let z0 = ty as f32;
            let z1 = z0 + 1.0;

            // Grand 3D Stepped Staircase (tiles 13 & 14)
            if gid == 13 || gid == 14 {
                let steps = 3;
                let (h_start, h_end) = if gid == 13 { (1.55, 0.90) } else { (0.90, 0.25) };
                for s in 0..steps {
                    let t0 = s as f32 / steps as f32;
                    let t1 = (s + 1) as f32 / steps as f32;
                    let step_z0 = z0 + t0;
                    let step_z1 = z0 + t1;
                    let step_top = h_start * (1.0 - t0) + h_end * t0;
                    mesh.push_oriented_box(
                        Vec3::new(x0 + 0.5, 0.0, (step_z0 + step_z1) * 0.5),
                        Vec3::new(1.0, step_top, step_z1 - step_z0),
                        0.0,
                        [
                            MatLayer::StairStone,
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::StairStone,
                            MatLayer::StoneWall,
                        ],
                        2,
                        1.0,
                        [1.0, 0.98, 0.95],
                        0.82,
                        1.0,
                        0.0,
                        ground_eid,
                    );
                }
                continue;
            }

            // Staircase flanking stepped stone balustrades / wing walls (tiles 15 & 16)
            if gid == 15 || gid == 16 {
                let wall_h = if ty == 6 { 1.92 } else { 1.12 };
                // Cobble/terrace base under balustrade
                mesh.push_oriented_box(
                    Vec3::new(x0 + 0.5, 0.0, z0 + 0.5),
                    Vec3::new(1.0, 0.25, 1.0),
                    0.0,
                    [MatLayer::StoneWall; 6],
                    2,
                    0.5,
                    [0.95, 0.95, 0.95],
                    0.85,
                    1.0,
                    0.0,
                    ground_eid,
                );
                // Balustrade stone pier
                mesh.push_oriented_box(
                    Vec3::new(x0 + 0.5, 0.25, z0 + 0.5),
                    Vec3::new(0.86, wall_h - 0.25, 0.98),
                    0.0,
                    [
                        MatLayer::StoneWall,
                        MatLayer::StoneWall,
                        MatLayer::StoneWall,
                        MatLayer::StoneWall,
                        MatLayer::StairStone,
                        MatLayer::StoneWall,
                    ],
                    2,
                    0.6,
                    [0.98, 0.96, 0.92],
                    0.82,
                    1.02,
                    0.0,
                    ground_eid,
                );
                // Stone cap block
                mesh.push_oriented_box(
                    Vec3::new(x0 + 0.5, wall_h, z0 + 0.5),
                    Vec3::new(0.96, 0.14, 1.04),
                    0.0,
                    [MatLayer::StairStone; 6],
                    2,
                    0.75,
                    [1.04, 1.02, 0.98],
                    0.90,
                    1.04,
                    0.0,
                    ground_eid,
                );
                continue;
            }

            // Retaining cliff face rows (tiles 9..=12): solid vertical masonry wall dropping 1.55 -> 0.25
            if matches!(gid, 9..=12) {
                if gid == 9 || gid == 10 {
                    // Upper retaining cliff wall block + coping ledge
                    mesh.push_oriented_box(
                        Vec3::new(x0 + 0.5, 0.25, z0 + 0.5),
                        Vec3::new(1.0, 1.30, 1.0),
                        0.0,
                        [
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::Terrace,
                            MatLayer::StoneWall,
                        ],
                        2,
                        0.65,
                        [0.95, 0.95, 0.96],
                        0.72,
                        1.0,
                        0.0,
                        ground_eid,
                    );
                    // Overhanging coping stones on cliff rim
                    mesh.push_oriented_box(
                        Vec3::new(x0 + 0.5, 1.50, z0 + 0.92),
                        Vec3::new(1.0, 0.16, 0.28),
                        0.0,
                        [MatLayer::StairStone; 6],
                        2,
                        0.8,
                        [1.02, 1.00, 0.96],
                        0.86,
                        1.04,
                        0.0,
                        ground_eid,
                    );
                } else {
                    // Row 7 base cobblestone apron right in front of the retaining wall
                    mesh.push_oriented_box(
                        Vec3::new(x0 + 0.5, -1.25, z0 + 0.5),
                        Vec3::new(1.0, 1.50, 1.0),
                        0.0,
                        [
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::StoneWall,
                            MatLayer::Cobble,
                            MatLayer::StoneWall,
                        ],
                        2,
                        0.5,
                        [0.92, 0.93, 0.96],
                        0.78,
                        0.96,
                        0.0,
                        ground_eid,
                    );
                }
                continue;
            }

            // Wooden Pier Deck extending over the harbor water (tiles 21..=24)
            if matches!(gid, 21..=24) {
                let deck_y = 0.36_f32;
                let deck_thick = 0.16_f32;
                // Thick wooden pier deck slab
                mesh.push_oriented_box(
                    Vec3::new(x0 + 0.5, deck_y - deck_thick, z0 + 0.5),
                    Vec3::new(1.0, deck_thick, 1.0),
                    0.0,
                    [
                        MatLayer::OakBark,
                        MatLayer::OakBark,
                        MatLayer::OakBark,
                        MatLayer::OakBark,
                        MatLayer::PierWood,
                        MatLayer::OakBark,
                    ],
                    1,
                    0.65,
                    [1.0, 0.97, 0.94],
                    0.78,
                    1.02,
                    0.0,
                    ground_eid,
                );
                // Heavy 3D cylindrical pilings at pier corners & edges plunging down into water
                let is_west_edge = gid == 22 || (gid == 24 && tx == 10);
                let is_east_edge = gid == 23 || (gid == 24 && tx == 13);
                if is_west_edge {
                    mesh.push_cylinder(
                        Vec3::new(x0 + 0.14, -1.25, z0 + 0.5),
                        0.12,
                        0.11,
                        0.11,
                        deck_y + 1.25 + if gid == 24 { 0.32 } else { 0.06 },
                        8,
                        MatLayer::OakBark,
                        MatLayer::PierWood,
                        1,
                        [0.88, 0.80, 0.72],
                        0.55,
                        0.98,
                        ground_eid,
                    );
                }
                if is_east_edge {
                    mesh.push_cylinder(
                        Vec3::new(x1 - 0.14, -1.25, z0 + 0.5),
                        0.12,
                        0.11,
                        0.11,
                        deck_y + 1.25 + if gid == 24 { 0.32 } else { 0.06 },
                        8,
                        MatLayer::OakBark,
                        MatLayer::PierWood,
                        1,
                        [0.88, 0.80, 0.72],
                        0.55,
                        0.98,
                        ground_eid,
                    );
                }
                continue;
            }

            // Standard elevated ground / terrace / grass / cobble / sea-wall cell
            let elev = resolve_tile_elevation(tilemap, tx, ty);
            let (top_layer, mat_id) = match gid {
                3 | 4 => (MatLayer::Grass, 4),
                1 | 2 | 5 | 6 | 7 | 8 => (MatLayer::Terrace, 2),
                17 | 18 => (MatLayer::Cobble, 2),
                19 | 20 => (MatLayer::StairStone, 2),
                _ => (MatLayer::Cobble, 2),
            };
            let top_mat = CpuMesh3D::pack_mat(mat_id, top_layer);
            let wall_mat = CpuMesh3D::pack_mat(2, MatLayer::StoneWall);
            let c_top = [1.0_f32, 1.0, 1.0, 0.0];

            // Top surface quad (world-tiled UV so adjacent tiles connect seamlessly!)
            mesh.push_quad(
                Vec3::new(x0, elev, z1),
                Vec3::new(x1, elev, z1),
                Vec3::new(x1, elev, z0),
                Vec3::new(x0, elev, z0),
                Vec2::new(x0 * 0.5, z1 * 0.5),
                Vec2::new(x1 * 0.5, z1 * 0.5),
                Vec2::new(x1 * 0.5, z0 * 0.5),
                Vec2::new(x0 * 0.5, z0 * 0.5),
                c_top,
                c_top,
                c_top,
                c_top,
                ground_eid,
                top_mat,
            );

            // Emit vertical 3D cliff / sea-wall skirt wherever an adjacent cell is lower!
            let neighbors = [
                (tx, ty + 1, Vec3::new(x0, elev, z1), Vec3::new(x1, elev, z1)), // South (+Z)
                (tx, ty - 1, Vec3::new(x1, elev, z0), Vec3::new(x0, elev, z0)), // North (-Z)
                (tx + 1, ty, Vec3::new(x1, elev, z1), Vec3::new(x1, elev, z0)), // East (+X)
                (tx - 1, ty, Vec3::new(x0, elev, z0), Vec3::new(x0, elev, z1)), // West (-X)
            ];
            for (nx, ny, p_top_l, p_top_r) in neighbors {
                let n_elev = if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    if ny >= h { -1.25 } else { elev }
                } else {
                    let ngid = tilemap.get_tile(TileLayer::Ground, nx, ny);
                    if ngid == 0 || matches!(ngid, 21..=24) {
                        -1.25
                    } else {
                        resolve_tile_elevation(tilemap, nx, ny)
                    }
                };
                if elev - n_elev > 0.08 {
                    let drop_h = elev - n_elev;
                    let p_bot_l = Vec3::new(p_top_l.x, n_elev, p_top_l.z);
                    let p_bot_r = Vec3::new(p_top_r.x, n_elev, p_top_r.z);
                    let cb = [0.68, 0.72, 0.78, 0.0];
                    let ct = [0.98, 0.98, 0.98, 0.0];
                    mesh.push_quad(
                        p_bot_l,
                        p_bot_r,
                        p_top_r,
                        p_top_l,
                        Vec2::new(0.0, drop_h * 0.65),
                        Vec2::new(0.65, drop_h * 0.65),
                        Vec2::new(0.65, 0.0),
                        Vec2::new(0.0, 0.0),
                        cb,
                        cb,
                        ct,
                        ct,
                        ground_eid,
                        wall_mat,
                    );
                }
            }

            // Stone harbor mooring bollards on quay sea-wall edge (tile 20)
            if gid == 20 {
                mesh.push_cylinder(
                    Vec3::new(x0 + 0.5, elev, z0 + 0.68),
                    0.14,
                    0.12,
                    0.15,
                    0.34,
                    8,
                    MatLayer::WroughtIron,
                    MatLayer::WroughtIron,
                    3,
                    [0.9, 0.92, 0.96],
                    0.72,
                    1.0,
                    ground_eid,
                );
            }
        }
    }
}

fn build_entities_3d(
    mesh: &mut CpuMesh3D,
    tilemap: &MultiLayerTileMap,
    sim: &SimWorld,
    custom_meshes: &HashMap<String, CpuMesh3D>,
) {
    for (sim_eid, entity) in &sim.entities {
        if !entity.active {
            continue;
        }
        // Skip animated characters / actors: Option 1 renders them as crisp 2D pixel-art billboards!
        if is_billboard_character(sim, sim_eid, entity) {
            continue;
        }
        let eid = pack_entity_id(LAYER_TAG_BODY, entity.stable_id);
        let key = entity.asset_key.to_ascii_lowercase();
        let name_lc = entity.name.to_ascii_lowercase();
        let matches_kw = |kw: &str| key.contains(kw) || name_lc.contains(kw);

        let base_y = if entity.pos.z.abs() > 0.01 {
            entity.pos.z
        } else if matches_kw("boat") || matches_kw("skiff") {
            0.04
        } else {
            sample_hd2d_ground_z(tilemap, entity.pos.x, entity.pos.y)
        };
        let base = Vec3::new(entity.pos.x, base_y, entity.pos.y);

        // If user/AI imported a real .glb/.gltf mesh for this asset_key, render it directly!
        if let Some(imported) = custom_meshes.get(&entity.asset_key) {
            let xform = Mat4::from_translation(base);
            mesh.append_transformed(imported, xform, Some(eid));
            continue;
        }

        // Match specific prop asset_keys BEFORE building/tavern keywords so e.g. `tavern_barrel_w` builds a barrel!
        if key.contains("crate") || matches_kw("crate") || key.contains("box") {
            let yaw = (hash_f32(entity.stable_id * 37) - 0.5) * 0.42;
            build_crate_3d(mesh, base, yaw, eid);
        } else if key.contains("barrel") || matches_kw("barrel") || key.contains("cask") {
            build_barrel_3d(mesh, base, eid);
        } else if key.contains("lantern") || matches_kw("lantern") || key.contains("lamp") {
            build_lantern_3d(mesh, base, eid);
        } else if key.contains("boat") || matches_kw("boat") || matches_kw("skiff") {
            let yaw = if entity.pos.x < 12.0 { 0.34 } else { -0.28 };
            build_boat_3d(mesh, base, yaw, eid);
        } else if key.contains("oak") || key.contains("tree") || matches_kw("oak") || matches_kw("pine") {
            build_tree_3d(mesh, base, 1.08, entity.stable_id, false, eid);
        } else if key.contains("tavern") || matches_kw("tavern") || matches_kw("building") || matches_kw("house") {
            build_tavern_3d(mesh, base, eid);
        } else {
            build_crate_3d(mesh, base, 0.0, eid);
        }
    }
}

/// Determines whether an entity should be rendered as a crisp HD-2D upright 2D pixel sprite billboard.
pub fn is_billboard_character(
    sim: &SimWorld,
    eid: pppixel_core::EntityId,
    entity: &pppixel_core::SimEntity,
) -> bool {
    let has_anim_set = sim
        .anim_states
        .get(eid)
        .and_then(|a| a.anim_set_key.as_ref())
        .is_some();
    if entity.is_player || has_anim_set {
        return true;
    }
    let k = entity.asset_key.to_ascii_lowercase();
    let n = entity.name.to_ascii_lowercase();
    k.contains("knight")
        || k.contains("raider")
        || n.contains("hero")
        || n.contains("enemy")
        || n.contains("npc")
}

/// Builds the 4-wall + stone plinth + glowing front & side windows + arched oak door +
/// porch awning + hanging signboard + overhanging gabled terracotta roof + roof dormer +
/// brick chimney 3D Harbor Tavern!
fn build_tavern_3d(mesh: &mut CpuMesh3D, base: Vec3, eid: u32) {
    // Anchor tavern centered horizontally at base.x, with its front door facing +Z (South) around base.z
    let center = Vec3::new(base.x, base.y, base.z - 1.35);
    let bw = 5.0_f32;
    let bd = 3.2_f32;
    let plinth_h = 0.62_f32;
    let wall_h = 1.92_f32;
    let eave_y = plinth_h + wall_h; // 2.54
    let ridge_h = 1.65_f32;
    let hw = bw * 0.5;
    let hd = bd * 0.5;

    // 1. Heavy stone foundation plinth (all 4 sides)
    mesh.push_oriented_box(
        center,
        Vec3::new(bw + 0.14, plinth_h, bd + 0.14),
        0.0,
        [MatLayer::TavernFoundation; 6],
        2,
        0.8,
        [0.98, 0.96, 0.94],
        0.74,
        0.98,
        0.0,
        eid,
    );

    // 2. Main timber-framed cream plaster walls (all 4 sides!)
    mesh.push_oriented_box(
        center + Vec3::new(0.0, plinth_h, 0.0),
        Vec3::new(bw, wall_h, bd),
        0.0,
        [MatLayer::TavernWall; 6],
        1,
        0.55,
        [1.0, 0.98, 0.94],
        0.86,
        1.0,
        0.0,
        eid,
    );

    // 3. Corner oak timber posts (3D structural relief on all 4 corners!)
    for &(sx, sz) in &[(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        mesh.push_oriented_box(
            center + Vec3::new(sx * (hw - 0.06), plinth_h, sz * (hd - 0.06)),
            Vec3::new(0.22, wall_h + 0.04, 0.22),
            0.0,
            [MatLayer::OakBark; 6],
            1,
            0.6,
            [0.88, 0.78, 0.68],
            0.80,
            0.96,
            0.0,
            eid,
        );
    }

    // 4. Front Arched Oak Door + stone entry step + timber awning porch (+Z wall)
    mesh.push_oriented_box(
        center + Vec3::new(0.0, 0.0, hd + 0.28),
        Vec3::new(1.36, 0.22, 0.56),
        0.0,
        [MatLayer::StairStone; 6],
        2,
        0.9,
        [1.0, 0.98, 0.94],
        0.82,
        1.0,
        0.0,
        eid,
    );
    mesh.push_oriented_box(
        center + Vec3::new(0.0, 0.22, hd + 0.05),
        Vec3::new(1.04, 1.62, 0.14),
        0.0,
        [
            MatLayer::TavernDoor,
            MatLayer::OakBark,
            MatLayer::OakBark,
            MatLayer::OakBark,
            MatLayer::OakBark,
            MatLayer::OakBark,
        ],
        1,
        0.65,
        [1.0, 1.0, 1.0],
        0.88,
        1.0,
        0.2,
        eid,
    );
    // Small timber porch hood over tavern entrance
    mesh.push_oriented_box(
        center + Vec3::new(0.0, 1.88, hd + 0.34),
        Vec3::new(1.56, 0.16, 0.68),
        0.0,
        [MatLayer::RoofTile; 6],
        1,
        0.9,
        [1.0, 0.94, 0.90],
        0.80,
        1.0,
        0.0,
        eid,
    );
    // Hanging glowing wooden tavern sign next to doorway
    mesh.push_oriented_box(
        center + Vec3::new(0.92, 1.48, hd + 0.26),
        Vec3::new(0.38, 0.38, 0.10),
        0.0,
        [MatLayer::LanternGlass; 6],
        1,
        1.0,
        [1.0, 0.92, 0.72],
        1.0,
        1.0,
        0.75,
        eid,
    );

    // 5. Glowing Front Windows (left & right of door on +Z wall)
    for &wx in &[-1.48_f32, 1.48_f32] {
        mesh.push_oriented_box(
            center + Vec3::new(wx, plinth_h + 0.42, hd + 0.05),
            Vec3::new(0.98, 0.92, 0.14),
            0.0,
            [
                MatLayer::TavernWindow,
                MatLayer::OakBark,
                MatLayer::OakBark,
                MatLayer::OakBark,
                MatLayer::OakBark,
                MatLayer::OakBark,
            ],
            1,
            1.02,
            [1.0, 0.98, 0.92],
            1.0,
            1.0,
            0.95,
            eid,
        );
    }

    // 6. Glowing Side Windows on BOTH West (-X) and East (+X) walls!
    // (Immediately visible in 3D perspective & oblique yaw views!)
    for &(side_x, side_idx) in &[(-hw - 0.05, 3usize), (hw + 0.05, 2usize)] {
        let mut win_faces = [MatLayer::OakBark; 6];
        win_faces[side_idx] = MatLayer::TavernWindow;
        for &wz in &[-0.65_f32, 0.65_f32] {
            mesh.push_oriented_box(
                center + Vec3::new(side_x, plinth_h + 0.46, wz),
                Vec3::new(0.14, 0.88, 0.86),
                0.0,
                win_faces,
                1,
                1.08,
                [1.0, 0.98, 0.92],
                1.0,
                1.0,
                0.92,
                eid,
            );
        }
    }

    // 7. Gable End Triangles on West (-X) and East (+X) walls
    let wall_mat = CpuMesh3D::pack_mat(1, MatLayer::TavernWall);
    let cw = [0.98, 0.96, 0.92, 0.0];
    let ctop = [1.0, 0.98, 0.95, 0.0];
    // West gable (-X)
    mesh.push_tri(
        center + Vec3::new(-hw, eave_y, -hd),
        center + Vec3::new(-hw, eave_y, hd),
        center + Vec3::new(-hw, eave_y + ridge_h, 0.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(1.5, 1.0),
        Vec2::new(0.75, 0.0),
        Vec3::NEG_X,
        cw,
        cw,
        ctop,
        eid,
        wall_mat,
    );
    // East gable (+X)
    mesh.push_tri(
        center + Vec3::new(hw, eave_y, hd),
        center + Vec3::new(hw, eave_y, -hd),
        center + Vec3::new(hw, eave_y + ridge_h, 0.0),
        Vec2::new(0.0, 1.0),
        Vec2::new(1.5, 1.0),
        Vec2::new(0.75, 0.0),
        Vec3::X,
        cw,
        cw,
        ctop,
        eid,
        wall_mat,
    );

    // 8. Overhanging Gabled Terracotta Roof (thick slabs with soffit & fascia beams!)
    let over_x = 0.36_f32;
    let over_z = 0.38_f32;
    let roof_y_eave = eave_y - 0.16;
    let roof_y_peak = eave_y + ridge_h + 0.12;
    let roof_thick = 0.16_f32;
    let roof_mat = CpuMesh3D::pack_mat(2, MatLayer::RoofTile);
    let timber_mat = CpuMesh3D::pack_mat(1, MatLayer::OakBark);
    let cr_eave = [0.90, 0.88, 0.86, 0.0];
    let cr_peak = [1.04, 1.02, 0.98, 0.0];
    let c_fascia = [0.82, 0.74, 0.66, 0.0];

    let rx0 = -hw - over_x;
    let rx1 = hw + over_x;
    let rz_front = hd + over_z;
    let rz_back = -hd - over_z;

    // Front roof slope (+Z)
    mesh.push_quad(
        center + Vec3::new(rx0, roof_y_eave, rz_front),
        center + Vec3::new(rx1, roof_y_eave, rz_front),
        center + Vec3::new(rx1, roof_y_peak, 0.0),
        center + Vec3::new(rx0, roof_y_peak, 0.0),
        Vec2::new(0.0, 2.2),
        Vec2::new(3.6, 2.2),
        Vec2::new(3.6, 0.0),
        Vec2::new(0.0, 0.0),
        cr_eave,
        cr_eave,
        cr_peak,
        cr_peak,
        eid,
        roof_mat,
    );
    // Back roof slope (-Z)
    mesh.push_quad(
        center + Vec3::new(rx1, roof_y_eave, rz_back),
        center + Vec3::new(rx0, roof_y_eave, rz_back),
        center + Vec3::new(rx0, roof_y_peak, 0.0),
        center + Vec3::new(rx1, roof_y_peak, 0.0),
        Vec2::new(0.0, 2.2),
        Vec2::new(3.6, 2.2),
        Vec2::new(3.6, 0.0),
        Vec2::new(0.0, 0.0),
        cr_eave,
        cr_eave,
        cr_peak,
        cr_peak,
        eid,
        roof_mat,
    );
    // Front eave timber fascia strip
    mesh.push_quad(
        center + Vec3::new(rx0, roof_y_eave - roof_thick, rz_front),
        center + Vec3::new(rx1, roof_y_eave - roof_thick, rz_front),
        center + Vec3::new(rx1, roof_y_eave, rz_front),
        center + Vec3::new(rx0, roof_y_eave, rz_front),
        Vec2::new(0.0, 0.3),
        Vec2::new(3.0, 0.3),
        Vec2::new(3.0, 0.0),
        Vec2::new(0.0, 0.0),
        c_fascia,
        c_fascia,
        c_fascia,
        c_fascia,
        eid,
        timber_mat,
    );
    // West & East bargeboards (roof thickness edges visible from oblique angles!)
    for &(gx, flip) in &[(rx0, false), (rx1, true)] {
        let p_f_top = center + Vec3::new(gx, roof_y_eave, rz_front);
        let p_f_bot = center + Vec3::new(gx, roof_y_eave - roof_thick, rz_front);
        let p_p_top = center + Vec3::new(gx, roof_y_peak, 0.0);
        let p_p_bot = center + Vec3::new(gx, roof_y_peak - roof_thick, 0.0);
        let p_b_top = center + Vec3::new(gx, roof_y_eave, rz_back);
        let p_b_bot = center + Vec3::new(gx, roof_y_eave - roof_thick, rz_back);
        if !flip {
            mesh.push_quad(p_p_bot, p_f_bot, p_f_top, p_p_top, Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y, c_fascia, c_fascia, c_fascia, c_fascia, eid, timber_mat);
            mesh.push_quad(p_b_bot, p_p_bot, p_p_top, p_b_top, Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y, c_fascia, c_fascia, c_fascia, c_fascia, eid, timber_mat);
        } else {
            mesh.push_quad(p_f_bot, p_p_bot, p_p_top, p_f_top, Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y, c_fascia, c_fascia, c_fascia, c_fascia, eid, timber_mat);
            mesh.push_quad(p_p_bot, p_b_bot, p_b_top, p_p_top, Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y, c_fascia, c_fascia, c_fascia, c_fascia, eid, timber_mat);
        }
    }
    // Roof ridge beam cap
    mesh.push_oriented_box(
        center + Vec3::new(0.0, roof_y_peak - 0.04, 0.0),
        Vec3::new(bw + over_x * 2.0 + 0.08, 0.16, 0.22),
        0.0,
        [MatLayer::ChimneyBrick; 6],
        2,
        0.8,
        [0.95, 0.85, 0.78],
        0.88,
        1.04,
        0.0,
        eid,
    );

    // 9. 3D Front Roof Dormer Window jutting out of the terracotta slope
    mesh.push_oriented_box(
        center + Vec3::new(0.0, eave_y + 0.36, hd * 0.56),
        Vec3::new(0.92, 0.82, 0.88),
        0.0,
        [
            MatLayer::TavernWindow,
            MatLayer::TavernWall,
            MatLayer::TavernWall,
            MatLayer::TavernWall,
            MatLayer::RoofTile,
            MatLayer::OakBark,
        ],
        1,
        1.05,
        [1.0, 0.98, 0.92],
        0.92,
        1.0,
        0.88,
        eid,
    );
    mesh.push_oriented_box(
        center + Vec3::new(0.0, eave_y + 1.18, hd * 0.58),
        Vec3::new(1.12, 0.16, 1.06),
        0.0,
        [MatLayer::RoofTile; 6],
        2,
        1.0,
        [1.0, 0.95, 0.90],
        0.86,
        1.04,
        0.0,
        eid,
    );

    // 10. Tall 3D Brick Chimney on the West roof slope with stepped chimney crown
    let ch_pos = center + Vec3::new(-1.55, eave_y + 0.55, -0.10);
    mesh.push_oriented_box(
        ch_pos,
        Vec3::new(0.66, 1.95, 0.66),
        0.0,
        [MatLayer::ChimneyBrick; 6],
        2,
        0.9,
        [0.98, 0.94, 0.90],
        0.82,
        1.0,
        0.0,
        eid,
    );
    mesh.push_oriented_box(
        ch_pos + Vec3::new(0.0, 1.92, 0.0),
        Vec3::new(0.82, 0.18, 0.82),
        0.0,
        [MatLayer::StairStone; 6],
        2,
        0.9,
        [0.92, 0.90, 0.88],
        0.85,
        1.0,
        0.0,
        eid,
    );
}

/// Builds a lush, volumetric multi-cluster 3D Oak or Pine tree (gnarled trunk + roots + 3D crown clusters).
fn build_tree_3d(
    mesh: &mut CpuMesh3D,
    base: Vec3,
    scale: f32,
    seed: u32,
    is_pine: bool,
    eid: u32,
) {
    // Tapered gnarled trunk with flared base
    let trunk_h = (if is_pine { 1.45 } else { 1.75 }) * scale;
    mesh.push_cylinder(
        base,
        0.36 * scale,
        0.24 * scale,
        0.19 * scale,
        trunk_h,
        8,
        MatLayer::OakBark,
        MatLayer::OakBark,
        1,
        [1.0, 0.96, 0.92],
        0.65,
        0.96,
        eid,
    );

    // 3 flared buttress roots grounding the tree into the 3D terrain
    for r in 0..3 {
        let a = (r as f32 / 3.0) * TAU + hash_f32(seed + r) * 0.6;
        let off = Vec3::new(a.cos() * 0.30 * scale, 0.0, a.sin() * 0.30 * scale);
        mesh.push_oriented_box(
            base + off,
            Vec3::new(0.32 * scale, 0.24 * scale, 0.18 * scale),
            -a,
            [MatLayer::OakBark; 6],
            1,
            0.8,
            [0.92, 0.88, 0.84],
            0.60,
            0.90,
            0.0,
            eid,
        );
    }

    if is_pine {
        // Tiered 3D conifer whorls
        for &(dy, rx, ry) in &[
            (1.35_f32, 1.15_f32, 0.68_f32),
            (2.15, 0.92, 0.66),
            (2.90, 0.64, 0.62),
            (3.52, 0.36, 0.46),
        ] {
            mesh.push_foliage_cluster(
                base + Vec3::new(0.0, dy * scale, 0.0),
                Vec3::new(rx * scale, ry * scale, rx * scale),
                seed.wrapping_add((dy * 10.0) as u32),
                MatLayer::PineLeaves,
                4,
                [0.94, 1.0, 0.95],
                eid,
            );
        }
    } else {
        // Sculpted multi-lobe 3D Oak canopy (7 overlapping 3D foliage clusters)
        let lobes: [(Vec3, Vec3, [f32; 3]); 7] = [
            (Vec3::new(0.0, 2.55, 0.0), Vec3::new(1.18, 0.88, 1.12), [1.02, 1.02, 0.94]),
            (Vec3::new(-0.88, 2.18, 0.34), Vec3::new(0.86, 0.68, 0.84), [0.96, 1.00, 0.90]),
            (Vec3::new(0.90, 2.22, 0.28), Vec3::new(0.84, 0.66, 0.82), [1.04, 1.02, 0.90]),
            (Vec3::new(-0.62, 2.28, -0.68), Vec3::new(0.82, 0.66, 0.80), [0.90, 0.96, 0.92]),
            (Vec3::new(0.68, 2.30, -0.62), Vec3::new(0.82, 0.68, 0.80), [0.96, 0.98, 0.90]),
            (Vec3::new(0.04, 2.10, 0.78), Vec3::new(0.84, 0.64, 0.78), [1.00, 1.02, 0.92]),
            (Vec3::new(-0.08, 3.18, -0.05), Vec3::new(0.82, 0.58, 0.78), [1.08, 1.06, 0.92]),
        ];
        for (idx, &(off, rad, tint)) in lobes.iter().enumerate() {
            mesh.push_foliage_cluster(
                base + off * scale,
                rad * scale,
                seed.wrapping_mul(19).wrapping_add(idx as u32 * 53),
                MatLayer::OakLeaves,
                4,
                tint,
                eid,
            );
        }
    }
}

fn build_crate_3d(mesh: &mut CpuMesh3D, base: Vec3, yaw: f32, eid: u32) {
    mesh.push_oriented_box(
        base,
        Vec3::new(0.76, 0.74, 0.76),
        yaw,
        [MatLayer::CrateWood; 6],
        1,
        1.32,
        [1.0, 0.98, 0.94],
        0.74,
        1.02,
        0.0,
        eid,
    );
}

fn build_barrel_3d(mesh: &mut CpuMesh3D, base: Vec3, eid: u32) {
    mesh.push_cylinder(
        base,
        0.30,
        0.36,
        0.30,
        0.84,
        10,
        MatLayer::BarrelWood,
        MatLayer::BarrelTop,
        1,
        [1.0, 0.98, 0.94],
        0.72,
        1.02,
        eid,
    );
}

fn build_lantern_3d(mesh: &mut CpuMesh3D, base: Vec3, eid: u32) {
    // Stone base plinth
    mesh.push_oriented_box(
        base,
        Vec3::new(0.36, 0.24, 0.36),
        0.0,
        [MatLayer::StairStone; 6],
        2,
        1.0,
        [0.95, 0.95, 0.95],
        0.76,
        1.0,
        0.0,
        eid,
    );
    // Tapered wrought-iron pole
    mesh.push_cylinder(
        base + Vec3::new(0.0, 0.24, 0.0),
        0.065,
        0.052,
        0.044,
        1.48,
        6,
        MatLayer::WroughtIron,
        MatLayer::WroughtIron,
        3,
        [0.95, 0.96, 1.0],
        0.80,
        1.0,
        eid,
    );
    // Lantern collar
    mesh.push_oriented_box(
        base + Vec3::new(0.0, 1.66, 0.0),
        Vec3::new(0.26, 0.08, 0.26),
        0.0,
        [MatLayer::WroughtIron; 6],
        3,
        1.0,
        [0.92, 0.94, 0.98],
        0.85,
        1.0,
        0.0,
        eid,
    );
    // Glowing 4-sided 3D glass lantern housing
    mesh.push_oriented_box(
        base + Vec3::new(0.0, 1.74, 0.0),
        Vec3::new(0.24, 0.34, 0.24),
        0.0,
        [MatLayer::LanternGlass; 6],
        3,
        4.1,
        [1.0, 0.96, 0.84],
        1.0,
        1.0,
        1.25,
        eid,
    );
    // Wrought-iron lantern roof cap & finial
    mesh.push_oriented_box(
        base + Vec3::new(0.0, 2.08, 0.0),
        Vec3::new(0.32, 0.09, 0.32),
        0.0,
        [MatLayer::WroughtIron; 6],
        3,
        1.0,
        [0.9, 0.92, 0.98],
        0.9,
        1.0,
        0.0,
        eid,
    );
    mesh.push_oriented_box(
        base + Vec3::new(0.0, 2.17, 0.0),
        Vec3::new(0.14, 0.10, 0.14),
        0.0,
        [MatLayer::WroughtIron; 6],
        3,
        1.0,
        [0.9, 0.92, 0.98],
        0.9,
        1.0,
        0.0,
        eid,
    );
}

/// Builds a real 3D clinker-built coastal fishing skiff floating in the harbor water!
fn build_boat_3d(mesh: &mut CpuMesh3D, base: Vec3, yaw: f32, eid: u32) {
    let rot = Quat::from_rotation_y(yaw);
    let xform = |p: Vec3| base + rot * p;

    // Profile stations along local X (stern = -1.15, bow = +1.25)
    let stations: [(f32, f32, f32, f32); 5] = [
        (-1.12, 0.38, 0.24, 0.46), // stern transom
        (-0.55, 0.56, 0.38, 0.40), // aft midship
        (0.05, 0.60, 0.42, 0.38),  // midship
        (0.68, 0.42, 0.26, 0.44),  // forward bow flare
        (1.24, 0.06, 0.02, 0.56),  // pointed bow prow
    ];
    let hull_mat = CpuMesh3D::pack_mat(1, MatLayer::BoatHull);
    let wood_mat = CpuMesh3D::pack_mat(1, MatLayer::PierWood);
    let c_bot = [0.68, 0.70, 0.74, 0.0];
    let c_top = [1.0, 0.98, 0.95, 0.0];
    let c_in = [0.80, 0.76, 0.72, 0.0];

    for i in 0..stations.len() - 1 {
        let (x0, wt0, wb0, h0) = stations[i];
        let (x1, wt1, wb1, h1) = stations[i + 1];
        let u0 = i as f32 * 0.45;
        let u1 = (i + 1) as f32 * 0.45;

        // Starboard (+Z) outer & inner hull planking
        let sb_b0 = xform(Vec3::new(x0, -0.14, wb0));
        let sb_b1 = xform(Vec3::new(x1, -0.14, wb1));
        let sb_t1 = xform(Vec3::new(x1, h1, wt1));
        let sb_t0 = xform(Vec3::new(x0, h0, wt0));
        mesh.push_quad(sb_b0, sb_b1, sb_t1, sb_t0, Vec2::new(u0, 1.0), Vec2::new(u1, 1.0), Vec2::new(u1, 0.0), Vec2::new(u0, 0.0), c_bot, c_bot, c_top, c_top, eid, hull_mat);
        mesh.push_quad(sb_t0, sb_t1, sb_b1, sb_b0, Vec2::new(u0, 0.0), Vec2::new(u1, 0.0), Vec2::new(u1, 1.0), Vec2::new(u0, 1.0), c_in, c_in, c_bot, c_bot, eid, wood_mat);

        // Port (-Z) outer & inner hull planking
        let pt_b0 = xform(Vec3::new(x0, -0.14, -wb0));
        let pt_b1 = xform(Vec3::new(x1, -0.14, -wb1));
        let pt_t1 = xform(Vec3::new(x1, h1, -wt1));
        let pt_t0 = xform(Vec3::new(x0, h0, -wt0));
        mesh.push_quad(pt_b1, pt_b0, pt_t0, pt_t1, Vec2::new(u1, 1.0), Vec2::new(u0, 1.0), Vec2::new(u0, 0.0), Vec2::new(u1, 0.0), c_bot, c_bot, c_top, c_top, eid, hull_mat);
        mesh.push_quad(pt_t1, pt_t0, pt_b0, pt_b1, Vec2::new(u1, 0.0), Vec2::new(u0, 0.0), Vec2::new(u0, 1.0), Vec2::new(u1, 1.0), c_in, c_in, c_bot, c_bot, eid, wood_mat);

        // Inner floorboards kept dry above waterline (base_y=0.04 -> y=0.14 > water_z=0.02)
        mesh.push_quad(
            xform(Vec3::new(x0, 0.10, wb0 * 0.94)),
            xform(Vec3::new(x1, 0.10, wb1 * 0.94)),
            xform(Vec3::new(x1, 0.10, -wb1 * 0.94)),
            xform(Vec3::new(x0, 0.10, -wb0 * 0.94)),
            Vec2::new(u0, 0.8),
            Vec2::new(u1, 0.8),
            Vec2::new(u1, 0.0),
            Vec2::new(u0, 0.0),
            c_in,
            c_in,
            c_in,
            c_in,
            eid,
            wood_mat,
        );
    }

    // Stern transom board
    let (sx, swt, swb, sh) = stations[0];
    mesh.push_quad(
        xform(Vec3::new(sx, -0.10, -swb)),
        xform(Vec3::new(sx, -0.10, swb)),
        xform(Vec3::new(sx, sh, swt)),
        xform(Vec3::new(sx, sh, -swt)),
        Vec2::new(0.0, 1.0),
        Vec2::new(0.8, 1.0),
        Vec2::new(0.8, 0.0),
        Vec2::new(0.0, 0.0),
        c_bot,
        c_bot,
        c_top,
        c_top,
        eid,
        hull_mat,
    );

    // 3 wooden thwart seating benches across the hull
    for &(bx, bw_bench) in &[(-0.62_f32, 0.96_f32), (0.04, 1.06), (0.58, 0.78)] {
        mesh.push_oriented_box(
            xform(Vec3::new(bx, 0.24, 0.0)),
            Vec3::new(0.24, 0.07, bw_bench),
            yaw,
            [MatLayer::PierWood; 6],
            1,
            1.0,
            [0.98, 0.94, 0.88],
            0.80,
            1.0,
            0.0,
            eid,
        );
    }
}

/// Builds a deterministic 3D mesh of drifting, tumbling, cupped sakura blossom petals
/// around `center` within `spread` at `time_sec` (compatible with 2x SS G-Buffer & real depth occlusion).
pub fn build_sakura_petals_mesh(
    time_sec: f32,
    count: u32,
    center: Vec3,
    spread: Vec3,
    base_entity_id: u32,
) -> CpuMesh3D {
    let mut mesh = CpuMesh3D::new();
    if count == 0 {
        return mesh;
    }
    let mat_packed = (crate::MAT_LAYER_VERTEX_COLOR << 8) | 4;
    let hash_u32 = |mut x: u32| -> f32 {
        x ^= x >> 16;
        x = x.wrapping_mul(0x7feb_352d);
        x ^= x >> 15;
        x = x.wrapping_mul(0x846c_a68b);
        x ^= x >> 16;
        (x as f32) / (u32::MAX as f32)
    };

    for idx in 0..count {
        let h0 = hash_u32(idx * 97 + 11);
        let h1 = hash_u32(idx * 193 + 37);
        let h2 = hash_u32(idx * 389 + 73);
        let h3 = hash_u32(idx * 769 + 131);

        let fall_speed = 0.28 + h0 * 0.22;
        let drift_x = 0.34 + h1 * 0.26;
        let y_phase = (h1 - time_sec * fall_speed).rem_euclid(1.0);
        let x_phase = (h0 + time_sec * drift_x).rem_euclid(1.0);
        let z_phase =
            (h2 + (time_sec * 0.55 + h3 * std::f32::consts::TAU).sin() * 0.14).rem_euclid(1.0);

        let px = center.x + (x_phase - 0.5) * spread.x * 2.0
            + (time_sec * (1.2 + h2) + h0 * std::f32::consts::TAU).sin() * 0.24;
        let py = (center.y + (y_phase - 0.5) * spread.y * 2.0).max(0.22);
        let pz = center.z + (z_phase - 0.5) * spread.z * 2.0;
        let pos = Vec3::new(px, py, pz);

        let yaw = h0 * std::f32::consts::TAU + time_sec * (0.9 + h2 * 1.1);
        let pitch = (h1 - 0.5) * 1.6 + (time_sec * (1.6 + h3) + h0 * 5.0).sin() * 0.65;
        let roll = h2 * std::f32::consts::TAU + time_sec * (0.7 + h1);
        let rot = glam::Mat3::from_euler(glam::EulerRot::YXZ, yaw, pitch, roll);

        let size = 0.085 + h3 * 0.055;
        let p_base = pos + rot * Vec3::new(-size * 0.9, 0.0, 0.0);
        let p_left = pos + rot * Vec3::new(size * 0.15, size * 0.22, -size * 0.62);
        let p_right = pos + rot * Vec3::new(size * 0.15, size * 0.22, size * 0.62);
        let p_tip = pos + rot * Vec3::new(size * 1.05, size * 0.36, 0.0);

        let deep_pink = if h3 > 0.5 {
            [0.82, 0.18, 0.42, 0.18]
        } else {
            [0.95, 0.34, 0.58, 0.20]
        };
        let soft_pink = [1.0, 0.56, 0.74, 0.24];
        let tip_white = [1.0, 0.86, 0.92, 0.30];

        let eid = base_entity_id.wrapping_add(idx);
        let uv = Vec2::ZERO;
        mesh.push_quad(
            p_base, p_left, p_tip, p_right, uv, uv, uv, uv, deep_pink, soft_pink, tip_white,
            soft_pink, eid, mat_packed,
        );
        mesh.push_quad(
            p_base, p_right, p_tip, p_left, uv, uv, uv, uv, deep_pink, soft_pink, tip_white,
            soft_pink, eid, mat_packed,
        );
    }

    mesh
}
