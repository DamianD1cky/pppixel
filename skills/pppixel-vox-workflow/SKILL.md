---
name: pppixel-vox-workflow
description: End-to-end AI 3D voxel modeling, tri-view/multi-angle reference conversion, structural self-check, and mandatory multi-view visual audit loop for PPPixel V5 HD-2D `.vox` assets.
---

# PPPixel V5 3D Voxel Modeling & Visual-Audit Skill

Use this skill whenever an AI agent creates, converts from 2D reference views, refines, or audits `.vox` 3D voxel models for PPPixel V5. The goal is **3D compressed into crisp 2D pixel art with zero lost detail**—cohesive silhouettes, grounded geometry, disciplined material palettes, and verified 360° visual quality before entering a game scene.

## Core Design Principles
1. **No Paid Image-to-Mesh Dependency**: Convert user specs or 2D tri-view / multi-angle reference images directly into modular, parameterized Python voxel scripts (`scripts/vox_builder.py`), then close the accuracy gap with PPPixel's native renderer and vision audit.
2. **Engine-Native Rendering Truth**: Always judge models through `pppixel --json render vox-turntable` (which runs PPPixel's real 2× supersampled G-Buffer Resolve, per-material hue-harmonized outlines, convex edge highlights, SSAO, directional shadows, and bloom)—never guess from raw voxel coordinates.
3. **Zero-Defect Visual Loop**: No `.vox` asset is complete until both the JSON structural `audit` passes **and** all 4 or 6 turntable panels are visually inspected with `view_image`.

## 6-Stage AI Closed-Loop Workflow

### Stage 1 — Spec & Reference Anchoring
- **Extract Proportions**: If the user supplies tri-view / multi-angle images (Front, Side, Back, 3/4, Top), inspect them first with `view_image` and write down concrete voxel ratios before coding:
  - Total `[width, height, depth]` in voxels (`voxel_size = 0.045` default → ~22.2 voxels per world meter).
  - Recommended voxel budgets:
    - Small props (barrels, crates, lanterns, signs): `12–28` vx max axis.
    - Characters / creatures: `16–24` vx wide × `28–40` vx tall.
    - Modular structures / hero landmarks: `36–112` vx max axis.
  - Break the silhouette into 4–6 stacked elevation bands (e.g., plinth `y=0..5`, lower walls `y=5..24`, corbels/gallery `y=24..34`, pitched roof `y=34..48`, finial `y=48..54`).
- **Lock a Disciplined Palette**: Use 3-tone value ramps per material (`shadow`, `mid`, `highlight`) plus optional accent tones and explicit emissive slots (`MATL` `_emit` + `_flux`). Keep total active palette colors disciplined (`<= 32` for props, `<= 64` for hero buildings).

### Stage 2 — Modular Procedural Voxel Synthesis
Use the zero-dependency Python 3 stdlib builder at `skills/pppixel-vox-workflow/scripts/vox_builder.py`:
- Import `VoxCanvas` (authored in intuitive **Y-up** coordinates: `x = East`, `y = Up` with `y = 0` flush on ground, `z = South` where `z = depth - 1` is **FRONT** facing camera `yaw = 0°`).
- `VoxCanvas.save(path)` automatically maps Y-up `(x, y, z)` to MagicaVoxel v150 Z-up `SIZE`/`XYZI`/`RGBA`/`MATL` binary format matching `pppixel-gfx`'s `VoxModel::from_bytes`.
- Author cleanly by structural sub-module:
  1. **Grounded Base / Plinth** (`y = 0`): Wide, chamfered or stepped stone/wood footing so the asset anchors solidly on terrain.
  2. **Primary Massing**: Walls, hulls, trunks, torsos using `box`, `hollow_box`, `cylinder`, `cone`.
  3. **Depth Carving & Recesses**: Inset doorways, windows, arrow slits, and alcoves by `1–2` voxels via `carve` + interior backing so SSAO and concave crease outlines pop cleanly.
  4. **Overhangs & Roofline**: Add projecting eaves, corbels, cornices, timber beams, and pitched `gable_roof` / `hip_roof` caps (`>= 2` vx structural thickness so 2× SS Resolve preserves silhouettes at game distance).
  5. **360° Secondary Detail**: Add quoins, iron brackets, balustrades, moss/weathering, back-side windows/buttresses (never leave a blank flat back wall), and warm emissive lantern/window cores.

```bash
# Quick reference demo (generates a multi-material harbor watchtower shrine)
python3 skills/pppixel-vox-workflow/scripts/vox_builder.py --demo /tmp/demo_watchtower.vox
```

### Stage 3 — Automated Structural Self-Check
Render a 6-view (`3×2`: Front, 3/4 Hero, Right, Back, Left, Top 3/4) or 4-view (`2×2`) auto-framed turntable contact sheet with real studio plinth shadows:

```bash
pppixel --json render vox-turntable \
  --vox /path/to/model.vox \
  --views 6 \
  --time day \
  --out /tmp/model_turntable_day.png
```

Inspect the returned JSON `data.audit` object **before** opening the image:
- `floating_components`: **Must be `0`** for solid props/buildings (unless intentionally detached floating VFX).
- `ground_contact_ratio`: Should be `>= 0.05` (or grounded feet/plinth present at `y == 0`) so the asset never hovers.
- `voxel_dims` & `bounding_fill_ratio`: Check against flat-plane warnings or unintended hollow clipping.
- `palette_colors_used`: Confirm cohesive swatch discipline (avoid noisy 200-color random gradients).
- `emissive_voxel_count`: If the asset has windows, beacons, or lanterns, confirm `> 0` and also render a `--time dusk` or `--time night` sheet to inspect bloom and warm contrast!

### Stage 4 — Mandatory Vision Audit (`view_image`)
Call `mcp__image_viewer__view_image` on the generated turntable PNG and inspect **every single panel**:
1. **Silhouette Readability (`FRONT` + `3/4 HERO`)**: Does the silhouette read instantly at pixel scale? Are roof overhangs, shoulders, limbs, or eaves thick enough (`>= 2` vx) without single-voxel dust?
2. **360° Completeness (`RIGHT`, `BACK`, `LEFT`)**: Are the sides and back modeled with architectural/anatomical continuity (buttresses, side windows, trim, rear details), never a flat slab?
3. **Top-Down Footprint (`TOP 3/4`)**: Does the roof ridge, cap, chimney, or crown read cleanly from PPPixel's elevated HD-2D camera pitch (`26°–45°`)?
4. **Depth & Crease Pop**: Do recessed windows, archways, and timber frames catch crisp concave outlines and convex sun-facing edge highlights?
5. **Palette & Material Separation**: Do stone, wood, roof slate, metal, and emissive glass separate cleanly without muddy midtone blending?
6. **Grounding & Shadows**: Does the base meet the plinth cleanly at `y = 0` with natural cast shadows and zero floating artifacts?

### Stage 5 — Targeted Refinement Loop
If any panel shows a defect (flat back wall, noisy speckles, thin 1-voxel spikes, weak contrast, misaligned door, missing emissive glow):
1. Patch the Python builder script with targeted fixes (do not rewrite from scratch).
2. Re-generate the `.vox` file.
3. Re-run `pppixel --json render vox-turntable` and re-inspect with `view_image`.
4. Repeat up to 2–3 passes until all 6 panels pass cleanly.

### Stage 6 — In-Context HD-2D Scene Verification
Once the turntable passes, verify scale, shadows, water reflections, and Style DNA harmony inside a real scene composition with `pppixel render vox-preview`:

```bash
pppixel --json render vox-preview \
  --vox /path/to/model.vox@0.0,0.9,0.0,0.0,1.0 \
  --time dusk \
  --stage 640x360 \
  --viewport 1280x720 \
  --present seam \
  --out /tmp/model_in_context.png
```
Optional flags to test style variants:
- `--posterize 5` (test stepped cel-shaded pixel palette quantization with 4×4 Bayer micro-dither).
- `--present nearest` vs `--present seam` (verify 1px sharp subpixel seam upscaling).
- `--no-ss2x` (A/B compare against legacy 1× G-Buffer).

## PPPixel V5 Voxel Craft Quick Reference
- **Axis Mapping**: Author in `VoxCanvas(w, h, d)` Y-up (`y=0` ground, `z=d-1` front). `save()` writes MagicaVoxel Z-up `(vx=x, vy=d-1-z, vz=y)`.
- **Emissive Windows / Lanterns**: Register swatches with `canvas.add_color(r, g, b, emit=0.85, flux=2.0)` **and** use warm hues (`#fff7cc`, `#ffe07d`, `#ffb84d`, `#ff922b`) so both explicit `MATL` chunks and fallback warm-emissive detection drive crisp bloom.
- **Anti-Noise Rule**: Break large flat walls with deliberate architectural masonry/planks (2–3 tone checker or coursed bands, timber framing, recessed seams), never per-voxel random RGB noise.

## Hi-Bit Hero Weapon & Multi-Part Exploded Prop Workshop (`scripts/prop_kit.py`)
When creating showcase-grade weapons, relics, artifacts, or multi-part inspectable props (swords, Tang Dao, katanas, firearms, staves, shields, lanterns, chests) with **zero Image-to-Mesh API cost**:

1. **Reuse `PartVoxCanvas` + Curated 5–8 Tone Hue-Shifted Palettes**:
   - Import `PartVoxCanvas`, `LocalFrame`, `PALETTE_PRESETS`, and parametric primitives (`sweep_blade`, `build_lobed_guard`, `build_wrapped_hilt`, `build_ring_pommel`, `build_tassel`, `build_gem_core`) from `skills/pppixel-vox-workflow/scripts/prop_kit.py`.
   - Use `canvas.register_presets("damascus_steel", "imperial_gilt", "kingfisher_jade", ...)` instead of inventing muddy flat RGB values (`python3 skills/pppixel-vox-workflow/scripts/prop_kit.py --list-palettes`).
   - Wrap each logical component in `with canvas.part("blade"):`, `with canvas.part("guard"):`, etc., so every voxel automatically carries its part tag.
2. **Zero-Floating-Voxel Discipline for Thin Details**:
   - Never draw diagonal cords, tassels, or chains as sparse isolated points; connect consecutive control points with `canvas.line_3d(...)` or `canvas.capsule(...)` so `vox-turntable` structural audit stays clean.
3. **Export Assembled + Exploded Manifest in One Run**:
   - Call `canvas.save(out_dir / "prop.vox")` for the assembled model and `canvas.export_exploded_parts(out_dir / "parts", explode_vecs=..., voxel_size=0.028, exclude_parts=("stand",))` for the exploded assembly.
   - Reference implementations:
     - Original Tang Hengdao (7-part exploded assembly + scabbard + zitan stand): `skills/pppixel-vox-workflow/scripts/tang_dao.py`
     - Built-in 5-part Jade Cloud Jian self-test: `python3 skills/pppixel-vox-workflow/scripts/prop_kit.py --demo /tmp/pppixel_prop_kit_demo`
4. **Studio Showcase & Exploded Visual Verification**:
   - Render both assembled and exploded Hi-Bit `640×360 → 1280×720` showcase frames with `--studio` (dark matte gallery + upper-left volumetric beam), `--shimmer` (animated diagonal metallic comet sweep), optional `--petals` (3D tumbling sakura petals), and `--present seam`:

```bash
# Assembled hero showcase
pppixel render vox-preview \
  --vox /tmp/pppixel_prop_kit_demo/jade_cloud_jian.vox@0,1.0,0,0,1.0 \
  --stage 640x360 --viewport 1280x720 \
  --yaw -14 --pitch 16 --fov 32 --cam-dist 10.0 --target 0.0,3.1,0.0 \
  --voxel-size 0.028 --outline 0.85 --posterize 0 --present seam \
  --shimmer 1.15 --time-sec 1.45 --studio --no-harbor \
  --out /tmp/pppixel_prop_kit_demo/hero.png

# Multi-part exploded view
pppixel render vox-preview \
  --explode-manifest /tmp/pppixel_prop_kit_demo/parts/manifest.json --explode 1.0 \
  --stage 640x360 --viewport 1280x720 \
  --yaw -14 --pitch 16 --fov 32 --cam-dist 12.8 --target -0.1,2.9,0.0 \
  --voxel-size 0.028 --outline 0.85 --posterize 0 --present seam \
  --shimmer 1.05 --time-sec 1.35 --studio --no-harbor \
  --out /tmp/pppixel_prop_kit_demo/exploded.png
```
5. **Concept-Image / Tri-View Translation Loop**:
   - When a user provides a 2D concept image or tri-view (from any image generator or sketch), first inspect it via `view_image`, decompose it into 4–10 named mechanical/ornamental parts + 2–4 hue-shifted material ramps, build the script with `prop_kit.py`, render both turntable + studio showcase, inspect with `view_image`, and refine proportions/clipping over 1–2 targeted passes.
