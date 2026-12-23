---
name: pppixel-style-dna
description: Author, tune, and validate PPPixel v3 Style DNA (`style.dna.json`) including `vox_per_meter` scale contracts, OKLab Material Ramps, Voxel GI, and 2x pixel compression settings. Use before generating voxel assets or lighting a scene.
---

# PPPixel Style DNA

`style.dna.json` is the single visual and physical source of truth for a PPPixel v3 project. Always establish and validate `style.dna.json` before crafting `.vox` assets or building scenes so every asset shares identical scale, palette ramps, lighting response, and pixel density.

## 1. Initialize or Reset Style DNA

Choose a curated preset matching the target mood:

```bash
pppixel --project <dir> --json style init --preset cozy-pastel
pppixel --project <dir> --json style init --preset neon-noir
pppixel --project <dir> --json style init --preset dungeon-ember
```

Pass `--expected-revision <N>` when mutating an existing project concurrently with another agent or Studio.

## 2. Core Contracts in `style.dna.json`

- **Unified Scale (`scale.vox_per_meter`)**:
  - Range: `4.0..=64.0` (default `32.0`, i.e., `1 voxel = 3.125 cm`).
  - Never hand-tune `scale` on individual entities to fix mismatched asset proportions; keep `entity.scale = 1.0` and author voxel sizes from `vox_per_meter` (or `size_meters` in `VoxBuildSpec`).
- **Palette & Material Ramps (`palette.ramps`)**:
  - Every ramp defines `id`, `name`, `base` hex RGB, `material` (`matte`, `metal`, `glass`, `emissive`, `foliage`, `water`), `steps` (`2..=8`), `shadow_hue_shift_deg`, and `highlight_hue_shift_deg`.
  - Keep `shadow_hue_shift_deg` negative (cooler shadows) and `highlight_hue_shift_deg` positive (warmer highlights) for crisp hand-painted pixel shading.
  - `pppixel-gfx` compiles `palette.ramps` into the 2D Palette Shading LUT and `pppixel-vox-compiler` quantizes projected colors in OKLab strictly onto these ramps while preserving material types.
- **Voxel GI (`voxel_gi`)**:
  - `enabled`, `bounce_strength`, `ambient_occlusion`, `emissive_boost`.
  - For night or neon scenes (`neon-noir`, `dungeon-ember`), elevate `emissive_boost` and pair with explicit `emissive` ramps rather than over-brightening ambient fill.
- **2x Pixel Compression & Edges (`camera`, `pixel_art`)**:
  - Render G-Buffer at `2x` virtual resolution and resolve to `camera.virtual_resolution` (e.g., `480x270`) with Bayer ordered dithering (`dither_strength`), depth/normal crease outlines (`edge_darkening`), and texel-snapped orthographic camera (`texel_snap: true`).

## 3. Validate & Visually Verify

Always validate after editing `style.dna.json`:

```bash
pppixel --project <dir> --json style validate
pppixel --project <dir> --json render capture --mode beauty --out captures/style_check.png
```

- Exit code `0`: valid schema and ramps; `palette_binding_version` is updated for downstream `.vox.meta.json` compatibility checks.
- Exit code `2`: schema or range violation; fix the reported field before building assets.

## 4. Re-binding Existing Assets After Palette Changes

If you change `palette.ramps`, `compute_palette_binding_version` changes. Run:

```bash
pppixel --project <dir> --json vox inspect assets/vox/<asset>.vox --strict
```

Any asset with a stale `palette_binding_version` will be flagged so you can re-project or re-assemble it against the new Style DNA.
