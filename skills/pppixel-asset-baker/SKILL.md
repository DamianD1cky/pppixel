---
name: pppixel-asset-baker
description: Deterministic Tier 0/1/2 2.5D relief asset baking, Aseprite & Tiled import, quality gates, and PPPAK v3 bundling for PPPixel V5 ARPG projects.
---

# PPPixel V5 Asset Baker Skill

Use this skill when creating, importing, baking, or auditing 2D/2.5D pixel-art assets in a PPPixel V5 project.

## Asset Tiers
- **Tier 0 (`assets/sources/*.png`)**: Clean pixel PNGs -> distance-transform relief height, octahedral normal map, `AlphaMask`, and OKLab `SceneSwatchTable` quantization (`Indexed16` or `DirectRgba8`). Ground tilesets named `*_tiles.png` automatically receive flat upward normals and register as `CompiledTileSet`.
- **Tier 1 (`*.aseprite`, `*.tmj`, sidecars)**: Native Aseprite layers (`albedo`, `height`, `material`, `emissive`, `canopy`), animation tags/events, sockets, and Tiled JSON multi-layer maps (`Ground`, `Decal`, `Body`, `Overhang`, `Collision`).
- **Tier 2 (`*.blueprint.json` + `*.png`)**: Authoritative `Blueprint25D` elevation bands with explicit `base_h`/`top_h`, semantic material groups, and `is_canopy` split for Pass 2 Canopy Auto-Reveal.

## Mandatory Quality Gates (Non-Bypassable)
- **`AlphaFringeGate`**: Rejects soft semi-transparent alpha halo bleed around pixel silhouettes.
- **`MixelAlignmentGate`**: Detects mixed-resolution blur / sub-pixel mixel artifacts on source pixel art.
- **`LightingVarianceGate`**: Rejects excessive source luminance variance (`stddev` above threshold) to block pre-lit/pre-shadowed AI art that would double-shade under 2.5D relighting.
- **`VramBudgetGate`**: Enforces the scene VRAM budget alongside the `<= 65,535` `SceneSwatchTable` slot cap and `<= 4096x4096` atlas page limit (`AtlasPageBuilder`).

## CLI Workflow
```bash
pppixel asset bake <project_dir>
pppixel asset import-aseprite <project_dir> --file <sprite.aseprite>
pppixel asset import-tiled <project_dir> --file <map.tmj> [--tileset <key>] [--expected-revision N]
pppixel asset inspect <project_dir>
pppixel build desktop <project_dir> --out <dist_dir>
```
