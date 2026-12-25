use std::collections::BTreeMap;

use pppixel_core::{
    oklab_distance_sq, srgb_to_oklab, EngineError, EngineResult, SceneSwatchTable, SwatchEntry,
    MAX_SWATCH_SLOTS,
};

use crate::{BakedSubMeshPayload, EncodedColorData, RawSurface25D};

#[derive(Debug, Clone)]
pub struct PublishPoolResult {
    pub swatch_table: SceneSwatchTable,
    pub remapped_indices: Vec<Vec<u16>>,
}

/// Publish-mode deterministic SceneSwatchTable builder:
/// collects all `Indexed16` pixel swatches across every asset in a scene, sorts them canonically
/// by `(semantic_group, material_props, rgb)`, deduplicates within `oklab_tolerance`, and remaps
/// every submesh's `R16Uint` surface indices into global slot IDs (`<= 65,535`).
pub fn build_compact_scene_pool(
    surfaces: &[&RawSurface25D],
    alpha_threshold: u8,
    oklab_tolerance: f32,
) -> EngineResult<PublishPoolResult> {
    type ExactKey = (u8, u8, u8, u8, [u8; 4], u32, [u8; 4]);
    let mut unique_exact: BTreeMap<ExactKey, SwatchEntry> = BTreeMap::new();

    for surf in surfaces {
        for i in 0..surf.pixel_count() {
            if surf.albedo_rgba[i][3] == 0 || surf.albedo_rgba[i][3] < alpha_threshold {
                continue;
            }
            let e = surf.swatch_at(i);
            let key: ExactKey = (
                e.semantic_group,
                e.roughness,
                e.metallic,
                e.emissive_boost,
                e.specular_tint,
                e.flags,
                e.albedo_rgba8,
            );
            unique_exact.entry(key).or_insert(e);
        }
    }

    let mut table = SceneSwatchTable::new();
    let mut exact_to_slot: BTreeMap<ExactKey, u16> = BTreeMap::new();
    let tol_sq = oklab_tolerance.max(0.0).powi(2);

    for (key, entry) in unique_exact {
        let target_lab = srgb_to_oklab([
            entry.albedo_rgba8[0],
            entry.albedo_rgba8[1],
            entry.albedo_rgba8[2],
        ]);
        let mut matched: Option<u16> = None;
        if tol_sq > 0.0 {
            for (idx, existing) in table.entries.iter().enumerate().skip(1) {
                if existing.semantic_group == entry.semantic_group
                    && existing.roughness == entry.roughness
                    && existing.metallic == entry.metallic
                    && existing.emissive_boost == entry.emissive_boost
                    && existing.specular_tint == entry.specular_tint
                    && existing.flags == entry.flags
                    && existing.albedo_rgba8[3] == entry.albedo_rgba8[3]
                {
                    let lab = srgb_to_oklab([
                        existing.albedo_rgba8[0],
                        existing.albedo_rgba8[1],
                        existing.albedo_rgba8[2],
                    ]);
                    if oklab_distance_sq(lab, target_lab) <= tol_sq {
                        matched = Some(idx as u16);
                        break;
                    }
                }
            }
        }
        let slot = match matched {
            Some(s) => s,
            None => {
                if table.entries.len() >= MAX_SWATCH_SLOTS {
                    return Err(EngineError::SwatchPoolOverflow {
                        requested: table.entries.len() + 1,
                        max_slots: MAX_SWATCH_SLOTS,
                    });
                }
                let s = table.entries.len() as u16;
                table.entries.push(entry);
                s
            }
        };
        exact_to_slot.insert(key, slot);
    }

    let mut remapped_indices = Vec::with_capacity(surfaces.len());
    for surf in surfaces {
        let mut indices = Vec::with_capacity(surf.pixel_count());
        for i in 0..surf.pixel_count() {
            if surf.albedo_rgba[i][3] == 0 || surf.albedo_rgba[i][3] < alpha_threshold {
                indices.push(0);
            } else {
                let e = surf.swatch_at(i);
                let key: ExactKey = (
                    e.semantic_group,
                    e.roughness,
                    e.metallic,
                    e.emissive_boost,
                    e.specular_tint,
                    e.flags,
                    e.albedo_rgba8,
                );
                indices.push(*exact_to_slot.get(&key).unwrap_or(&0));
            }
        }
        remapped_indices.push(indices);
    }

    table.arena_dirty_start = 0;
    Ok(PublishPoolResult {
        swatch_table: table,
        remapped_indices,
    })
}

/// Dev-mode append-only Arena helper: incrementally encodes a hot-reloaded asset without
/// re-indexing any other asset in the scene, returning the dirty slot range `[start, end)`.
pub fn append_surface_to_arena(
    table: &mut SceneSwatchTable,
    raw: &RawSurface25D,
    alpha_threshold: u8,
    oklab_tolerance: f32,
) -> EngineResult<(Vec<u16>, std::ops::Range<usize>)> {
    let before = table.len();
    let mut indices = Vec::with_capacity(raw.pixel_count());
    for i in 0..raw.pixel_count() {
        if raw.albedo_rgba[i][3] == 0 || raw.albedo_rgba[i][3] < alpha_threshold {
            indices.push(0);
        } else {
            let slot = table.alloc_or_find(raw.swatch_at(i), oklab_tolerance)?;
            indices.push(slot);
        }
    }
    let after = table.len();
    if after > before {
        table.arena_dirty_start = table.arena_dirty_start.min(before);
    }
    Ok((indices, before..after))
}

/// Resolves a `BakedSubMeshPayload` to displayable `RGBA8` pixels using `table`.
pub fn resolve_payload_rgba(
    payload: &BakedSubMeshPayload,
    table: &SceneSwatchTable,
) -> Vec<[u8; 4]> {
    match &payload.color {
        EncodedColorData::Indexed16(slots) => {
            slots.iter().map(|&s| table.resolve_rgba(s)).collect()
        }
        EncodedColorData::DirectRgba8(pxs) => pxs.clone(),
    }
}
