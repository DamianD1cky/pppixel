---
name: pppixel-vox-craft
description: Zero-paid-3D-API voxel asset production workflow for PPPixel v3 using parametric grayboxes, orthographic guide rendering, 2D painting projection, K-of-N multi-view carving, explicit emissive/relief masks, and multi-part assembly.
---

# PPPixel Vox Craft (Zero Paid 3D API Pipeline)

PPPixel v3 builds production `.vox` assets without third-party 3D generation APIs. Follow the **Primary Inverted Track** whenever clean architecture, hard edges, or exact game scale matters; use the **Fallback Carving Track** only for organic silhouettes without a parametric graybox.

## Track A (Primary): Graybox -> Guide -> 2D Paint -> Project -> Turntable

This inverted workflow guarantees 100% 3D structural fidelity and real-world scale before any 2D pixels are projected.

### Step 1: Build Parametric Graybox (`vox build`)

Author a `VoxBuildSpec` JSON (using `size_meters` so dimensions derive automatically from `style.dna.json`'s `vox_per_meter`) with `box`, `cylinder`, `sphere`, `gable_roof`, `slope_roof`, `arch`, `mirror`, and `bevel` ops (`add` / `subtract`), or start from the built-in preset:

```bash
pppixel --project <dir> --json vox build --spec specs/cottage.json --out assets/vox/cottage_graybox.vox
# or quick preset:
pppixel --project <dir> --json vox build --preset cottage --out assets/vox/cottage_graybox.vox
```

### Step 2: Render 6-View Orthographic Normal Guide (`render capture --vox --mode guide`)

```bash
pppixel --project <dir> --json render capture \
  --vox assets/vox/cottage_graybox.vox \
  --mode guide \
  --out captures/cottage_guide.png
```

The guide sheet is a `3x2` grid ordered `front,right,back,left,top,diag45`. Feed it to a 2D image generator or pixel painter to paint clean, flat-lit surface textures strictly aligned to the 6 cells.

### Step 3: De-light & Project onto Graybox (`vox project`)

```bash
pppixel --project <dir> --json vox project \
  --graybox assets/vox/cottage_graybox.vox \
  --sheet assets/painted/cottage_sheet.png \
  --grid 3,2 \
  --order front,right,back,left,top,diag45 \
  --emissive-mask front:assets/masks/cottage_emissive_front.png \
  --relief-mask front:assets/masks/cottage_relief_front.png \
  --mismatch-out captures/cottage_iou_mismatch.png \
  --out assets/vox/cottage.vox
```

Key invariants enforced automatically by `vox project`:
- **De-lighting**: strips baked low-frequency shading in linear RGB so PPPixel's real-time Voxel GI and Palette LUT handle lighting.
- **Material Preservation**: OKLab quantization matches the target voxel's existing material (`matte`/`glass`/`emissive`), so painted matte walls never turn into glowing lamps.
- **Explicit Masks Only**: emissive windows/signs and `+1/-1` voxel relief require explicit `--emissive-mask` / `--relief-mask` PNGs; grayscale texture patterns are never blindly extruded.

## Track B (Fallback): Multi-View Silhouette Carving (`vox from-views`)

When crafting organic characters or props directly from orthographic views:

```bash
pppixel --project <dir> --json vox from-views \
  --name lantern_golem \
  --front assets/views/front.png \
  --right assets/views/right.png \
  --back assets/views/back.png \
  --left assets/views/left.png \
  --height-vox 36 \
  --vote-ratio 0.75 \
  --min-thickness 2 \
  --iou-threshold 0.78 \
  --mismatch-out captures/golem_iou_mismatch.png \
  --out assets/vox/lantern_golem.vox
```

- **Explicit Axis Manifest**: always pass explicit flags (`--front`, `--right`, `--back`, `--left`, `--top`, `--diag45`) or `--sheet` + `--grid` + `--order`. Never rely on unnamed view guessing.
- **IoU `0.78` Gate**: cross-view silhouettes must achieve `min_iou >= 0.78`. On failure, `pppixel` exits with code `3` and writes an RGB mismatch diagnostic PNG to `--mismatch-out`. Inspect it, fix or regenerate inconsistent views, or switch to Track A.
- **K-of-N Soft Voting**: default `--vote-ratio 0.75` plus `--min-thickness 2` protects thin limbs/weapons from disappearing under slight view jitter.

## Track C: Multi-Part Assembly (`vox assemble`)

Combine modular `.vox` sub-parts with integer 90-degree Y rotations, offsets, `part_id` tags, ground alignment, and automatic AABB collider metadata (`<name>.vox.meta.json`):

```bash
pppixel --project <dir> --json vox assemble \
  --spec specs/tavern_assemble.json \
  --out assets/vox/tavern.vox
```

## Final Quality Gate (`vox inspect` + Turntable)

Every asset must pass strict structural inspection and 8-angle turntable review before placement in a scene:

```bash
pppixel --project <dir> --json vox inspect assets/vox/cottage.vox --strict
pppixel --project <dir> --json render capture \
  --vox assets/vox/cottage.vox \
  --mode turntable \
  --out captures/cottage_turntable.png
```

`vox inspect --strict` returns exit code `3` if floating voxel islands exist, ground contact is missing, or `palette_binding_version` mismatches `style.dna.json`.
