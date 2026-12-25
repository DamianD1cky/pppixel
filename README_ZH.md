# PPPixel V5

[![CI](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml/badge.svg)](https://github.com/DamianD1cky/pppixel/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

[English README](README.md) | [设计哲学 (DESIGN_PHILOSOPHY.md)](DESIGN_PHILOSOPHY.md)

**PPPixel V5** 是一款 **AI-Agent 原生、纯 Rust（`wgpu` + `Luau`）高精度 2D/2.5D 像素 ARPG 游戏引擎**，面向桌面端（Windows / macOS / Linux）。

## 实时渲染预览（海港酒馆 2.5D ARPG 垂直切片）

![海港酒馆 2.5D ARPG 合成帧 (1280x720)](docs/images/harbor_arpg_composite.png)

| 纯 2.5D 像素舞台 (`640x360`) | 八面体法线 G-Buffer (`--debug normal`) |
| --- | --- |
| ![海港舞台帧](docs/images/harbor_arpg_stage.png) | ![海港法线调试图](docs/images/harbor_arpg_normal.png) |

## 核心能力
- **7-Pass 2.5D 浮雕渲染管线（`pppixel-gfx`）**：视锥剔除多层瓦片图 + Y 轴排序 2.5D 浮雕精灵、八面体法线贴图与高度图定向阴影、最多 64 盏动态点光源、Pass 2 屋顶/树冠遮挡自动透视、Gerstner 波动水面与屏幕空间反射（SSR）+ 岸线白沫、GPU Compute 2.5D 粒子、整数倍像素无抖动呈像，以及**原生物理高分中文 CJK UI**（`taffy` + `fontdue`）。
- **确定性分级资产烘焙管线（`pppixel-baker`）**：支持 Tier 0 PNG、Tier 1 Aseprite（`.aseprite` 图层/动画/挂点）与 Tiled（`.tmj` 多层地图）、Tier 2 `Blueprint25D` 高度分层蓝图；内置不可绕过质量门禁（防混杂像素、OKLab 色板池预算、图集与显存预算）及确定性 `PPPAK v3` 打包。
- **无状态沙盒 Luau 脚本（`pppixel-script`）**：启用 `lua.sandbox(true)`、8ms 原子看门狗、受限 `scripts/` `require`、零拷贝 `WorldView` + `CommandBuffer` 及 Keep-Last-Good 原子热重载，通过 `pppixel sim verify --strict-stateless` 机械验证无非法脚本状态泄漏。
- **统一内容寻址运行时与存储层（`pppixel-runtime`）**：60Hz 确定性 ARPG 仿真（顿帧、战斗判定盒、瓦片碰撞、动画帧事件、本地存档快照）、基于 SHA-256 差异检测与乐观锁（`E_REVISION_CONFLICT`）的统一 `ProjectStore`、键鼠 + 可选 `gilrs` 手柄输入，以及轻量化只读 `PPPAK v3` VFS。
- **Agent CLI、常驻守护进程与轻量化 2.5D Studio**：`pppixel`（人类可读默认输出 + `--json` 结构化协议与可重试退出码）、`pppixeld`（常驻温热 GPU 守护进程）、`pppixel-studio`（4 视图 2.5D 工作台、增量 `SceneCommand` 撤销/重做、像素级拾取、热重载日志）与零冗余依赖的 `pppixel-player` 桌面播放器。

## Workspace 架构（8 个 Crate）
| Crate | 职责 |
| --- | --- |
| `pppixel-core` | 纯数据与确定性仿真核：`WorldPos25D`、Schema v4 `SceneDocument`、`StyleDnaV5`、`MultiLayerTileMap`、`SimWorld`、物理与拾取、`EngineError`。 |
| `pppixel-baker` | Tier 0/1/2 2.5D 浮雕烘焙器、Aseprite/Tiled 导入器、OKLab 色板量化、质量门禁、`PPPAK v3` 写入器。 |
| `pppixel-gfx` | 7-Pass 2.5D `wgpu` 渲染器、GPU 图集与色板管理、原生高分中文 UI、分层无头截帧、`naga` WGSL 校验。 |
| `pppixel-script` | 无状态沙盒 Luau 宿主（`ScriptHost`、8ms 看门狗、`WorldView`/`CmdContext`、Keep-Last-Good 热重载）。 |
| `pppixel-runtime` | 60Hz 确定性 `RuntimeEngine`、`ProjectStore`（SHA-256 + 原子写 + 乐观锁）、`PakVfs`、`InputCollector`。 |
| `pppixel-player` | 极简桌面独立播放器（仅依赖 `winit` + `wgpu` + `pppixel-runtime`，不含 `egui`/`pppixel-baker`）。 |
| `pppixel-cli` | `pppixel` CLI 与 `pppixeld` 守护进程（`project` / `asset` / `scene` / `render capture` / `sim verify` / `build desktop` / `shaders validate`）。 |
| `pppixel-studio` | 轻量化 2.5D 桌面编辑器（`egui` + `Renderer25D`、`SceneCommand` 撤销重做、CPU 像素级拾取、SHA-256 热重载、`PPPAK v3` 导出）。 |

## 快速体验（海港酒馆 2.5D ARPG 垂直切片）
```bash
# 1. 通过 naga 静态校验全部 WGSL 着色器
cargo run -p pppixel-cli --bin pppixel -- shaders validate

# 2. 烘焙海港酒馆垂直切片的 Tier 0/1/2 资产
cargo run -p pppixel-cli --bin pppixel -- asset bake templates/arpg_harbor_slice

# 3. 运行 120 帧确定性仿真与 --strict-stateless 无状态脚本强校验
cargo run -p pppixel-cli --bin pppixel -- sim verify templates/arpg_harbor_slice --frames 120 --strict-stateless

# 4. 无头分层截帧（1280x720 合成帧 / 舞台帧 / UI 帧 / 法线调试视图）
cargo run -p pppixel-cli --bin pppixel -- render capture templates/arpg_harbor_slice --layer composite --viewport 1280x720 --out target/harbor_composite.png
cargo run -p pppixel-cli --bin pppixel -- render capture templates/arpg_harbor_slice --layer stage --debug normal --out target/harbor_normal.png

# 5. 打包独立桌面版 PPPAK v3 发布包
cargo run -p pppixel-cli --bin pppixel -- build desktop templates/arpg_harbor_slice --out target/harbor_dist

# 6. 启动桌面播放器或 2.5D Studio
cargo run -p pppixel-player -- templates/arpg_harbor_slice
cargo run -p pppixel-studio -- templates/arpg_harbor_slice
```

## 开源协议
MIT — 详见 [LICENSE](LICENSE)。
