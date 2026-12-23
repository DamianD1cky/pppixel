# PPPixel

**English** | [简体中文](README_ZH.md)

[![CI](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml/badge.svg)](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-Pure%20Native-orange?logo=rust)](https://www.rust-lang.org/)
[![wgpu](https://img.shields.io/badge/Renderer-wgpu%2024%20%2B%20Compute%20Voxel%20GI-blue)](https://wgpu.rs/)
[![Scripting](https://img.shields.io/badge/Scripting-Sandboxed%20Luau-purple)](https://luau.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

**PPPixel** is an AI-Agent Native, **Pure Rust (`wgpu` + Compute Voxel GI + Luau + `egui`)** High-Precision Voxel-to-2D-Pixel (HD-2D) Game Engine, Asset Compiler, and Director Workbench.

Build 3D worlds out of high-precision MagicaVoxel `.vox` assets (up to `256³` with `MATL` materials and multi-node scene graphs), illuminate them in real time with a **Compute Shader Voxel GI** pipeline, compress them through a **2× supersampled detail-preserving Palette LUT Resolve** pass into crisp 2D pixel art, script gameplay in deterministic **sandboxed Luau**, and ship standalone native desktop games via **`PPPAK v2`**.

> - Architecture Charter & Philosophy: [DESIGN_PHILOSOPHY.md](DESIGN_PHILOSOPHY.md)
> - Pure Rust Implementation Plan: [docs/designs/v3_pure_rust_implementation_plan.md](docs/designs/v3_pure_rust_implementation_plan.md)

---

## Real-Engine Previews

*All previews below were rendered headlessly by `pppixel render capture` using the native 6-pass `wgpu` pipeline:*

| Cozy Pastel (`style.dna.json`) | Same Scene · Swapped to Dungeon Ember DNA |
| :---: | :---: |
| ![ARPG Cozy Pastel](docs/images/arpg_cozy_beauty.png) | ![ARPG Dungeon Ember](docs/images/dungeon_ember_beauty.png) |

| Parametric Cottage · 8-Angle Turntable (`--mode turntable`) | Parametric Cottage · 6-View Ortho Normal Guide (`--mode guide`) |
| :---: | :---: |
| ![Cottage Turntable](docs/images/cottage_turntable.png) | ![Cottage Normal Guide](docs/images/cottage_guide.png) |

---

## Key Highlights

- **6-Pass Native `wgpu` Voxel GI + 2× Pixel Compression**
  - **Pass 0 — Compute Shader Voxel GI**: 3D scene voxelization + DDA soft shadows + emissive color bleeding.
  - **Pass 1 — 2× Compact Voxel G-Buffer**: `(normal, material)` Greedy Meshing + `Rg8Unorm` 2D Face-Atlas + Cavity AO + VRAM LRU cache.
  - **Pass 2 — Detail-Preserving Resolve + OKLab Palette Shading LUT**: `2×2 max()` preserves 1-voxel emissive peaks, Bayer ordered dithering, crisp silhouette outlines, and worldview palette locking.
  - **Pass 3 — Forward Transparent & Overlay**: glass voxels, water, sprites, particles, and gizmos.
  - **Pass 4 — In-Engine Pixel UI**: 9-Slice panels, Flex layout, pixel/CJK glyph atlas bound directly to `style.dna.json`.
  - **Pass 5 — Integer Nearest-Neighbor Present** + 256-byte row-aligned headless `render_to_rgba`.
- **Worldview `style.dna.json` Single Source of Truth**
  - Locks `vox_per_meter` real-world scale, semantic OKLab Material Ramps (`matte`, `metal`, `glass`, `emissive`), Voxel GI, and pixel compression rules across the renderer, voxel compiler, Studio, and AI skills.
- **Zero-Paid-3D-API Voxel Compiler (`pppixel-vox-compiler`)**
  - **Inverted Primary Track**: `vox build` (parametric CSG/roof/arch/mirror graybox) → `render capture --vox ... --mode guide` (6-view normal guide) → 2D image styling → `vox project` (linear de-lighting + 6-axis normal projection + explicit emissive/relief masks) → `vox inspect --strict` & `--mode turntable`.
  - **Fallback Track**: `vox from-views` with explicit axis manifest, cross-view silhouette **IoU ≥ 0.78** gate (with RGB mismatch diagnostic PNG), and K-of-N soft voting (`vote_ratio=0.75`, thin-bridge protection).
  - **Multi-Part Assembly**: `vox assemble` with 90° Y rotations, `nTRN/nGRP/nSHP` multi-part `.vox` export, and `<name>.vox.meta.json` colliders.
- **Embedded Sandboxed Luau Scripting (`pppixel-script`)**
  - Powered by `mlua` (vendored Luau, `--!strict` ready), deterministic `60Hz` fixed timestep, seeded `ctx.rng.next()`, `ctx.ui.*` HUD builder, disabled `io`/`os`/`debug`, and instruction/memory Watchdog. Verified for 600-frame SHA-256 determinism.
- **Native `egui` Director Workbench (`pppixel-studio`) & Standalone Player (`pppixel-player`)**
  - Zero Electron/WebView overhead: native `winit + wgpu + egui` workbench with zero-copy 3D viewport, 3D Transform Gizmos, `SceneHierarchy`, `Inspector`, `StyleDnaBar`, Play/Pause/Stop memory-snapshot rollback, live `notify` hot reload (`.vox`, `style.dna.json`, `.scene.json`, `.luau`, `.wgsl`), and one-click `PPPAK v2` / standalone native bundle export with 100% pixel parity against `pppixel-player`.
- **AI-Agent First CLI & Warm Daemon (`pppixel` / `pppixeld`)**
  - Structured JSON envelopes (`{ ok, revision, backend, data, error }`), semantic exit codes (`0/2/3/4/5`), atomic writes (`tmp + fsync + rename`), `--expected-revision` optimistic locking, path-traversal protection, and warm loopback `pppixeld` rendering (~20ms captures on software Vulkan Lavapipe).

---

## Workspace Architecture

| Crate | Role |
| :--- | :--- |
| [`crates/pppixel-core`](crates/pppixel-core) | World state, `StyleDna` & OKLab Palette LUT compiler, `project.pppixel.json` / `<name>.vox.meta.json`, full `256³` multi-node `MATL` `.vox` codec (`nTRN/nGRP/nSHP`), `Camera25D` texel snapping, deterministic physics & `UiRenderCommand`. |
| [`crates/pppixel-gfx`](crates/pppixel-gfx) | 6-pass native `wgpu` renderer (Compute Voxel GI, Greedy Mesher, Face-Atlas LRU, 2× G-Buffer, Palette LUT Resolve, Pixel UI, `naga`-validated `.wgsl` hot reload, headless `render_to_rgba`). |
| [`crates/pppixel-script`](crates/pppixel-script) | Deterministic sandboxed `mlua` Luau runtime (`60Hz` fixed step, Watchdog, `ScriptCommand` & `UiBuilder`, `<1ms` hot reload). |
| [`crates/pppixel-vox-compiler`](crates/pppixel-vox-compiler) | Zero-paid-3D-API voxel asset compiler: `build`, `register` (IoU `0.78` gate), `project` (de-lighting + OKLab lock), `carve` (K-of-N soft voting), `relief` (explicit masks), `assemble` & `inspect`. |
| [`crates/pppixel-player`](crates/pppixel-player) | Lean standalone native desktop game player (`winit + wgpu` + Luau) and `PPPAK v2` binary archive packer/unpacker with CRC32 verification. |
| [`crates/pppixel-cli`](crates/pppixel-cli) | AI-Agent CLI (`pppixel`) and warm loopback daemon (`pppixeld`) covering `project`, `style`, `scene`, `vox`, `render`, `sim`, `build`, `play`, and `daemon`. |
| [`crates/pppixel-studio`](crates/pppixel-studio) | Native `winit + wgpu + egui` Director Workbench with 3D Gizmos, `SceneHierarchy`, `Inspector`, `StyleDnaBar`, Play/Rollback, 5-asset disk hot reload, and one-click export. |

Official AI Agent Skills are included under [`skills/`](skills):
- [`skills/pppixel-style-dna/SKILL.md`](skills/pppixel-style-dna/SKILL.md)
- [`skills/pppixel-vox-craft/SKILL.md`](skills/pppixel-vox-craft/SKILL.md)
- [`skills/pppixel-scene-director/SKILL.md`](skills/pppixel-scene-director/SKILL.md)

---

## Quick Start

### Prerequisites
- Rust toolchain (`rustup`, Edition 2021)
- A Vulkan / Metal / DX12 GPU driver (or Mesa Lavapipe / SwiftShader / WARP software fallback for headless Linux CI)

### 1. Build & Run Full Test Suite
```bash
cargo test --workspace
```

### 2. Create a Project & Build a Voxel Asset via CLI
```bash
# Initialize a new PPPixel v3 project
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon project init \
  --name my_game --template arpg --style cozy-pastel

# Build a parametric voxel graybox cottage and inspect it
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon vox build \
  --preset cottage --out assets/vox/cottage.vox
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon vox inspect \
  assets/vox/cottage.vox --strict

# Place into scene & capture beauty frame + 8-angle asset turntable
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon scene place cottage_01 \
  --vox-asset assets/vox/cottage.vox --x 11.5 --y 0.35 --z 9.5
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon render capture \
  --mode beauty --out captures/beauty.png
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon render capture \
  --vox assets/vox/cottage.vox --mode turntable --out captures/cottage_turntable.png

# Run 600-frame deterministic Luau + Physics verification
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon sim verify \
  --frames 600 --seed 1337 --repeat 2
```

### 3. Launch Native Director Workbench GUI (`pppixel-studio`)
```bash
cargo run -p pppixel-studio -- my_game
```

### 4. Export & Play Standalone Native Game (`pppixel-player`)
```bash
# Pack project into PPPAK v2 binary archive
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon build pack \
  --out dist/my_game.pppak

# Play directly in the standalone native player window
cargo run -p pppixel-player -- play my_game/dist/my_game.pppak
```

---

## Contributing

Issues, design feedback, and pull requests are welcome! Before opening a PR, please run:
```bash
cargo check --workspace --all-targets
cargo test --workspace
```

## License

Licensed under the [MIT License](LICENSE).
