# PPPixel

[English](README.md) | **简体中文**

[![CI](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml/badge.svg)](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-Pure%20Native-orange?logo=rust)](https://www.rust-lang.org/)
[![wgpu](https://img.shields.io/badge/Renderer-wgpu%2024%20%2B%20Compute%20Voxel%20GI-blue)](https://wgpu.rs/)
[![Scripting](https://img.shields.io/badge/Scripting-Sandboxed%20Luau-purple)](https://luau.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

**PPPixel** 是一款面向 AI-Agent 原生工作流的 **纯 Rust（`wgpu` + Compute Voxel GI + Luau + `egui`）** 高精度体素转 2D 像素（HD-2D）游戏引擎、零付费 3D API 资产编译器与原生导演台。

你可以在 3D 空间中使用高精度 MagicaVoxel `.vox` 资产（最高支持 `256³`、`MATL` 材质与多节点场景树）搭建世界，通过原生 **Compute Shader Voxel GI** 实时计算软阴影与自发光溢色，再经由 **2× 超采样细节保留 Resolve + OKLab 色板 LUT** 压缩为锐利手绘感的 2D 像素画面；使用确定性 **沙箱 Luau** 编写玩法与像素 HUD，并一键导出独立的桌面原生可执行游戏（`PPPAK v2`）。

> - 核心理念与架构宪章：[DESIGN_PHILOSOPHY.md](DESIGN_PHILOSOPHY.md)
> - 纯 Rust 分阶段实施计划：[docs/designs/v3_pure_rust_implementation_plan.md](docs/designs/v3_pure_rust_implementation_plan.md)

---

## 引擎实拍渲染预览

*以下画面均由 `pppixel render capture` 调用原生 6-Pass `wgpu` 渲染管线真实离线渲染生成：*

| Cozy Pastel（柔和手绘风格 DNA） | 同一场景 · 切换为 Dungeon Ember 风格 DNA |
| :---: | :---: |
| ![ARPG Cozy Pastel](docs/images/arpg_cozy_beauty.png) | ![ARPG Dungeon Ember](docs/images/dungeon_ember_beauty.png) |

| 参数化体素小屋 · 8 角度转盘（`--mode turntable`） | 参数化体素小屋 · 6 视图正交法线导图（`--mode guide`） |
| :---: | :---: |
| ![Cottage Turntable](docs/images/cottage_turntable.png) | ![Cottage Normal Guide](docs/images/cottage_guide.png) |

---

## 核心特性

- **原生 6-Pass `wgpu` Voxel GI + 2× 像素压缩管线**
  - **Pass 0 — Compute Shader Voxel GI**：3D 场景实时体素化 + DDA 软阴影 + 自发光灯源漫反射溢色。
  - **Pass 1 — 2× 超采样紧凑体素 G-Buffer**：按 `(normal, material)` 合并的 Greedy Meshing + `Rg8Unorm` 2D Face-Atlas + Cavity AO + VRAM LRU 缓存。
  - **Pass 2 — 细节优先 Resolve + OKLab Palette Shading LUT**：`2×2 max()` 保留 1 体素自发光峰值、Bayer 4×4 有序抖动、清晰外轮廓与世界观色板锁定。
  - **Pass 3 — 前向半透明与 3D 叠层**：玻璃体素、水面、2D Sprite、粒子与编辑器 Gizmo。
  - **Pass 4 — 引擎内置像素 UI**：9-Slice 面板、Flex 盒模型与像素/CJK 点阵字库，直接绑定 `style.dna.json` 色阶。
  - **Pass 5 — 整数倍最近邻 Present** + 256 字节行对齐离屏 `render_to_rgba` 截图。
- **世界观 `style.dna.json` 单一真相源**
  - 在 `style.dna.json` 中统一锁定 `vox_per_meter` 物理尺度、OKLab 语义色阶（`matte` / `metal` / `glass` / `emissive`）、Voxel GI 与像素压缩规则，横跨渲染器、体素编译器、导演台与 AI Skills。
- **零付费 3D API 体素编译器（`pppixel-vox-compiler`）**
  - **反转主链路**：`vox build`（参数化 CSG/屋顶/拱门/镜像灰盒）→ `render capture --vox ... --mode guide`（6 视图法线导图）→ 任意 2D 生图模型上色 → `vox project`（线性空间去光照 + 6 轴法线投影 + 显式自发光/浮雕掩码）→ `vox inspect --strict` 与 `--mode turntable` 终审。
  - **多视图软雕刻降级轨**：`vox from-views` 支持显式视角清单、跨视角轮廓 **IoU ≥ 0.78** 质量门禁（失败自动输出 RGB 错位诊断图）以及 K-of-N 软投票（`vote_ratio=0.75`，保护细长结构）。
  - **多部件拼装**：`vox assemble` 支持 90° Y 轴整数旋转、标准 `nTRN/nGRP/nSHP` 多部件 `.vox` 导出与 `<name>.vox.meta.json` 碰撞体元数据生成。
- **内嵌确定性沙箱 Luau 脚本（`pppixel-script`）**
  - 基于 `mlua`（内置 Luau，支持 `--!strict`）、固定 `60Hz` 物理步长、可复现 `ctx.rng.next()`、`ctx.ui.*` 像素 HUD 构建器，禁用 `io`/`os`/`debug` 并配备指令/内存熔断 Watchdog，已通过 600 帧跨次运行 SHA-256 100% 一致性验收。
- **原生 `egui` 导演台（`pppixel-studio`）与独立播放器（`pppixel-player`）**
  - 彻底摆脱 Electron / WebView：原生 `winit + wgpu + egui` 导演台集成零拷贝 3D 视口、3D Transform Gizmo、`SceneHierarchy`、`Inspector`、`StyleDnaBar`、试玩内存快照无损回滚、5 类磁盘资产（`.vox` / `style.dna.json` / `.scene.json` / `.luau` / `.wgsl`）实时热重载，以及一键导出 `PPPAK v2` 与独立原生游戏包（与 `pppixel-player` 双端画面 100% 逐像素一致）。
- **AI-Agent 原生 CLI 与常驻热守护进程（`pppixel` / `pppixeld`）**
  - 统一 JSON 信封（`{ ok, revision, backend, data, error }`）、语义退出码（`0/2/3/4/5`）、原子写盘（`tmp + fsync + rename`）、`--expected-revision` 乐观锁、目录越界防护，以及预热 `pppixeld` 常驻进程（软件 Vulkan Lavapipe 下热态截图约 20ms）。

---

## 工作区架构（7 Crates）

| Crate | 职责 |
| :--- | :--- |
| [`crates/pppixel-core`](crates/pppixel-core) | 世界状态、`StyleDna` 与 OKLab Palette LUT 编译器、`project.pppixel.json` / `<name>.vox.meta.json`、完整 `256³` 多节点 `MATL` `.vox` 编解码（`nTRN/nGRP/nSHP`）、像素对齐 `Camera25D`、确定性物理与 `UiRenderCommand`。 |
| [`crates/pppixel-gfx`](crates/pppixel-gfx) | 6-Pass 原生 `wgpu` 渲染器（Compute Voxel GI、Greedy Mesher、Face-Atlas LRU、2× G-Buffer、Palette LUT Resolve、Pixel UI、`naga` 校验 `.wgsl` 热重载、无头 `render_to_rgba`）。 |
| [`crates/pppixel-script`](crates/pppixel-script) | 确定性沙箱 `mlua` Luau 脚本运行时（`60Hz` 固定步长、Watchdog、`ScriptCommand` 与 `UiBuilder`、`<1ms` 热重载）。 |
| [`crates/pppixel-vox-compiler`](crates/pppixel-vox-compiler) | 零付费 3D API 体素资产编译器：`build`、`register`（IoU `0.78` 门禁）、`project`（去光照 + OKLab 锁定）、`carve`（K-of-N 软投票）、`relief`（显式掩码）、`assemble` 与 `inspect`。 |
| [`crates/pppixel-player`](crates/pppixel-player) | 轻量独立原生桌面游戏播放器（`winit + wgpu` + Luau）与带 CRC32 校验的 `PPPAK v2` 二进制归档打包/解包器。 |
| [`crates/pppixel-cli`](crates/pppixel-cli) | AI-Agent 命令行工具（`pppixel`）与常驻热守护进程（`pppixeld`），涵盖 `project`、`style`、`scene`、`vox`、`render`、`sim`、`build`、`play`、`daemon`。 |
| [`crates/pppixel-studio`](crates/pppixel-studio) | 原生 `winit + wgpu + egui` 导演台（3D Gizmo、`SceneHierarchy`、`Inspector`、`StyleDnaBar`、试玩回滚、5 类资产磁盘热重载与一键原生导出）。 |

官方 AI Agent Skills 位于 [`skills/`](skills)：
- [`skills/pppixel-style-dna/SKILL.md`](skills/pppixel-style-dna/SKILL.md)
- [`skills/pppixel-vox-craft/SKILL.md`](skills/pppixel-vox-craft/SKILL.md)
- [`skills/pppixel-scene-director/SKILL.md`](skills/pppixel-scene-director/SKILL.md)

---

## 快速开始

### 环境要求
- Rust 工具链（`rustup`，Edition 2021）
- 支持 Vulkan / Metal / DX12 的显卡驱动（无头 Linux 环境自动降级至 Mesa Lavapipe / SwiftShader / WARP）

### 1. 编译并运行全工作区测试
```bash
cargo test --workspace
```

### 2. 通过 CLI 创建工程、编译体素资产并无头渲染
```bash
# 初始化 PPPixel v3 工程
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon project init \
  --name my_game --template arpg --style cozy-pastel

# 参数化构建体素小屋灰盒并做严格质检
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon vox build \
  --preset cottage --out assets/vox/cottage.vox
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon vox inspect \
  assets/vox/cottage.vox --strict

# 摆入场景并渲染实景图与 8 角度资产转盘
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon scene place cottage_01 \
  --vox-asset assets/vox/cottage.vox --x 11.5 --y 0.35 --z 9.5
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon render capture \
  --mode beauty --out captures/beauty.png
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon render capture \
  --vox assets/vox/cottage.vox --mode turntable --out captures/cottage_turntable.png

# 运行 600 帧 Luau + 物理双次确定性校验
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon sim verify \
  --frames 600 --seed 1337 --repeat 2
```

### 3. 启动原生导演台 GUI（`pppixel-studio`）
```bash
cargo run -p pppixel-studio -- my_game
```

### 4. 打包并运行独立原生游戏（`pppixel-player`）
```bash
# 打包为 PPPAK v2 二进制归档
cargo run -p pppixel-cli --bin pppixel -- --project my_game --no-daemon build pack \
  --out dist/my_game.pppak

# 使用独立原生播放器直接运行
cargo run -p pppixel-player -- play my_game/dist/my_game.pppak
```

---

## 参与贡献

欢迎提交 Issue、设计建议与 Pull Request！提交 PR 前请先在本地确认全仓零警告通过：
```bash
cargo check --workspace --all-targets
cargo test --workspace
```

## 开源协议

本项目采用 [MIT License](LICENSE) 开源。
