# PPPixel V5

[![CI](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml/badge.svg)](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

[中文文档 (README_ZH.md)](README_ZH.md) | [Design Philosophy](DESIGN_PHILOSOPHY.md)

**PPPixel V5** is an **AI-Agent Native, Pure Rust (`wgpu` + `Luau`) High-Precision 2D/2.5D Pixel ARPG Engine** for desktop (Windows, macOS, Linux).

## Preview (Harbor Tavern 2.5D ARPG Vertical Slice)

![Harbor Tavern 2.5D ARPG Composite (1280x720)](docs/images/harbor_arpg_composite.png)

| Pure 2.5D Pixel Stage (`640x360`) | Octahedral Normal G-Buffer (`--debug normal`) |
| --- | --- |
| ![Harbor Stage](docs/images/harbor_arpg_stage.png) | ![Harbor Normal](docs/images/harbor_arpg_normal.png) |

## Key Capabilities
- **7-Pass 2.5D Relief Renderer (`pppixel-gfx`)**: Frustum-culled multi-layer tilemaps + Y-sorted 2.5D relief sprites, octahedral normal-mapped lighting with height-map cast shadows, up to 64 flickering point lights, Pass 2 overhanging roof/tree canopy auto-reveal, Gerstner water with SSR & shoreline foam, GPU compute 2.5D particles, integer subpixel-smooth pixel presentation, and **native high-resolution CJK UI** (`taffy` + `fontdue`).
- **Deterministic Tier 0/1/2 Asset Baker (`pppixel-baker`)**: Bakes raw PNGs, Aseprite `.aseprite` sprites/animations/sockets, Tiled `.tmj` multi-layer maps, and `Blueprint25D` elevation blueprints through strict quality gates into OKLab `SceneSwatchTable` atlases and deterministic `PPPAK v3` archives.
- **Stateless Sandboxed Luau Gameplay (`pppixel-script`)**: Sandboxed Luau VM (`8ms` atomic watchdog, sandboxed `require`, zero-copy `WorldView` + `CommandBuffer`, Keep-Last-Good hot reload) verified by `pppixel sim verify --strict-stateless`.
- **Unified Content-Addressed Runtime & Store (`pppixel-runtime`)**: 60Hz deterministic ARPG simulation (hitstop, combat hitboxes, tilemap collision, animation FSM events, save/load snapshots), SHA-256 `ProjectStore` with optimistic concurrency (`E_REVISION_CONFLICT`), keyboard/mouse + optional `gilrs` gamepad input, and lightweight read-only `PPPAK v3` VFS.
- **Agent CLI, Local Daemon & 2.5D Studio**: `pppixel` (human + `--json` structured protocol with retryable exit codes), `pppixeld` (persistent warm GPU daemon), `pppixel-studio` (4-view 2.5D egui workbench with incremental `SceneCommand` Undo/Redo and SHA-256 hot reload), and thin `pppixel-player` desktop shell.

## Workspace Architecture (8 Crates)
| Crate | Responsibility |
| --- | --- |
| `pppixel-core` | Pure data model: `WorldPos25D`, Schema v4 `SceneDocument`, `StyleDnaV5`, `MultiLayerTileMap`, `SimWorld`, deterministic physics/picking, `EngineError`. |
| `pppixel-baker` | Tier 0/1/2 2.5D relief baker, Aseprite & Tiled importers, OKLab swatch quantization, Quality Gates, `PPPAK v3` writer. |
| `pppixel-gfx` | 7-Pass 2.5D `wgpu` renderer, GPU atlas/swatch manager, native high-res CJK UI pass, layered headless capture, `naga` WGSL validator (`shader-validation` feature). |
| `pppixel-script` | Stateless sandboxed Luau host (`ScriptHost` trait, 8ms watchdog, `WorldView`/`CmdContext`, Keep-Last-Good reload). |
| `pppixel-runtime` | 60Hz deterministic `RuntimeEngine`, `ProjectStore` (SHA-256 + atomic writes + revision concurrency), `PakVfs` (`PPPAK v3` reader), `InputCollector`. |
| `pppixel-player` | Minimal standalone desktop player (`winit` + `wgpu` + `pppixel-runtime`; zero `egui`/`pppixel-baker` dependencies). |
| `pppixel-cli` | `pppixel` CLI & `pppixeld` warm-GPU daemon (`project`, `asset`, `scene`, `render capture`, `sim verify`, `build desktop`, `shaders validate`). |
| `pppixel-studio` | Lightweight 2.5D desktop editor (`egui` + `Renderer25D`, `SceneCommand` Undo/Redo, CPU pixel picking, Keep-Last-Good hot reload, `PPPAK v3` export). |

## Quick Start (Flagship ARPG Vertical Slice)
```bash
# 1. Validate all WGSL shaders via naga
cargo run -p pppixel-cli --bin pppixel -- shaders validate

# 2. Bake Tier 0/1/2 assets for the flagship Harbor Tavern ARPG slice
cargo run -p pppixel-cli --bin pppixel -- asset bake templates/arpg_harbor_slice

# 3. Run 120-frame deterministic + strict-stateless Luau verification
cargo run -p pppixel-cli --bin pppixel -- sim verify templates/arpg_harbor_slice --frames 120 --strict-stateless

# 4. Render 1280x720 layered headless captures (composite, stage, ui, debug normal)
cargo run -p pppixel-cli --bin pppixel -- render capture templates/arpg_harbor_slice --layer composite --viewport 1280x720 --out target/harbor_composite.png
cargo run -p pppixel-cli --bin pppixel -- render capture templates/arpg_harbor_slice --layer stage --debug normal --out target/harbor_normal.png

# 5. Package a standalone desktop PPPAK v3 bundle
cargo run -p pppixel-cli --bin pppixel -- build desktop templates/arpg_harbor_slice --out target/harbor_dist

# 6. Launch desktop player or 2.5D Studio
cargo run -p pppixel-player -- templates/arpg_harbor_slice
cargo run -p pppixel-studio -- templates/arpg_harbor_slice
```

## License
MIT — see [LICENSE](LICENSE).
