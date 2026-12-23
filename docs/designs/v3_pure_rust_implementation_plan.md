# PPPixel v3 纯 Rust 原生架构实施计划（Detailed Implementation Plan RFC）

- **状态**：v3.0（配套 [DESIGN_PHILOSOPHY.md](../../DESIGN_PHILOSOPHY.md)）
- **日期**：2026-12-23
- **架构基准**：全栈纯 Rust Cargo 工作区（Native `wgpu` + Compute Voxel GI + `egui` 导演台 + `mlua` Luau 脚本 + 原生 `pppixel-vox-compiler` + `PPPAK v2` 独立原生交付）

---

## 0. 已锁定架构决议（Locked Decisions）

| 编号 | 决议主题 | 锁定结论 |
| :--- | :--- | :--- |
| **D1** | 技术栈与目标形态 | **纯 Rust 原生栈（路线 C）**：面向 Windows/macOS/Linux 独立原生像素游戏（~10–15MB 可执行包，Steam 就绪）；彻底移除 Electron/React/WASM/Node 跨语言胶水税，解除 WebGL2 硬件限制，全开原生 `wgpu` Compute Shader。 |
| **D2** | 玩法脚本运行时 | **内嵌沙箱 Luau（`mlua` + Luau）**：零外部构建工具链、纯文本 `<1ms` 热重载、支持 `--!strict` 可选静态类型、指令熔断与确定性时钟/PRNG 注入，全端（Studio / Player / `sim verify`）共用单一运行时。 |
| **D3** | 实时全局光照与细节压缩 | 原生 `wgpu` 6-Pass 管线：**Compute Shader Voxel GI（3D 场景体素辐照度网格 + DDA 软阴影 + 自发光灯笼漫反射溢色）** + 2× 超采样紧凑体素 G-Buffer + 非线性特征优先 Palette LUT Resolve + 引擎内置像素 UI Pass + 磁盘 `.wgsl` 着色器热重载。 |
| **D4** | 零付费 3D API 造物链路 | **反转主链**（3D 参数化体素灰盒 `vox build` → 无头正交引导图 → 任意 2D 生图模型上色 → 去光照法线投影 `vox project`）为主路径；显式清单多视图软雕刻（`vox from-views`，IoU `0.78` 门禁 + K-of-N 软投票）为降级轨。 |

---

## 1. 全局硬不变量与协议契约（Global Invariants）

### 1.1 坐标系、旋转与尺度单一真相源
- **MagicaVoxel Z-up → PPPixel Y-up 映射**：
  - 体素 `(vx, vy, vz)` → 引擎局部 `(x = vx, y = vz, z = -vy)`。
  - `nTRN` 节点 `_r`（1-byte 压缩 3×3 正交矩阵）先还原为 `R_mv`，经基底变换 `B = [[1,0,0],[0,0,1],[0,-1,0]]` 转为 `R_eng = B * R_mv * B^-1`；位移 `_t = (tx, ty, tz)` 映射为 `(tx, tz, -ty)`。
  - 默认局部锚点（Pivot）固定为底面中心 `(cx, min_y, cz)`。
- **尺度单一真相源**：体素世界尺寸严格为 `1.0 / style.dna.scale.vox_per_meter`；单资产仅在 `<name>.vox.meta.json` 声明 `override_vox_per_meter` 时覆盖，并由 `scene validate` 告警。

### 1.2 安全配额与资产元数据契约
- **防炸弹配额**：单块维度 `1..=256`（`[u16; 3]`）；单文件非空体素上限 `500_000`；场景树最大深度 `32` + DAG 环路检测；VRAM 网格预算 `512 MB` 配 LRU 淘汰。
- **统一元数据文件**：`<name>.vox.meta.json`，包含 `schema_version`、`asset`、`content_hash`、`ground_offset_vox`、`collider`（`layer: solid | ground | decor | trigger`）、`palette_binding_version`（仅哈希 `ramps[].{id, material}`）与 `source`。

### 1.3 `PPPAK v2` 二进制归档格式
- Magic: `b"PPPK"`（4B） + Version: `2u32` LE（4B） + Entry Count: `u32` LE（4B）。
- 每个 Entry：`path_len (u16 LE)` + `path (UTF-8)` + `flags (u8: 0=utf8_text, 1=raw_binary)` + `payload_len (u32 LE)` + `payload (raw bytes)` + `crc32 (u32 LE)`。
- 兼容读取 `version == 1`。

### 1.4 6-Pass 原生 `wgpu` Voxel GI + 像素压缩管线
- **Pass 0 — Compute Voxel GI（原生 Compute Shader + 3D Texture）**：
  - 将场景体素与自发光灯源体素化写入 3D 场景占据/自发光网格（`R32Uint` / `Rgba16Float` 3D Texture），执行 Compute Shader 多向体素 DDA 光线步进与 1–2 次漫反射反弹累积，输出 3D 辐照度体积（Voxel Radiance Grid）供 Resolve 阶段按世界坐标 + 表面法线三线性采样。
- **Pass 1 — 2× 超采样紧凑体素 G-Buffer（`2W × 2H`）**：
  - `RT0 (Rgba8Unorm)`：`ramp_id` / `(mat_type:2b | layer_ground:1b | emissive_5b)` / `cavity_ao_8b` / `(normal_idx_3b | flags_5b)`；
  - `RT1 (Rgba8Unorm)`：`object_id_16b` / `part_id_16b`；
  - `Depth32Float`。
- **Pass 2 — 非线性特征优先 Resolve + Palette Shading LUT（`W × H`）**：
  - `2×2` 子像素 `emissive` 执行 `max()` 保峰；最小深度裁决主表面；外描边/凸边高光/凹缝压暗 + 方向光 + 动态点光 + **Pass 0 Voxel GI 漫反射溢色** + Bayer 4×4 抖动查 2D Palette Shading LUT（支持自由冷暖色彩偏移与世界观色板锁定）。
- **Pass 3 — 前向半透明与 3D 叠加层（`W × H`，只读深度）**：`glass` 透明体素、水体/反射、2D Sprite、粒子与编辑器 3D Gizmo。
- **Pass 4 — 引擎内置游戏内像素 UI（`W × H`）**：9-Slice、Flex 盒模型、像素/CJK 点阵字体 Atlas，直接绑定 `style.dna.json` 色板。
- **Pass 5 — 整数倍最近邻 Present Pass**（`integer_letterbox` / `integer_crop`）+ 离屏无头 `render_to_rgba`。

### 1.5 CLI / 守护进程与热重载协议
- 统一 JSON 信封 `{ ok, revision, backend, data, error }` 与退出码 `0/2/3/4/5`。
- 全部写盘走 `tmp + fsync + atomic rename` + `expected_revision` 乐观锁 + `canonicalize` 工程目录越界校验。
- 热重载覆盖范围（零 Rust 重编译）：`style.dna.json`、`.vox`、`scenes/*.scene.json`、`scripts/*.luau`、`shaders/*.wgsl`。

---

## 2. Phase 1 — 内核资产、Style DNA 与 `PPPAK v2` 地基（当前执行中）

### 文件写边界
- **Create**:
  - `crates/pppixel-core/src/style.rs`（`StyleDna`、`MaterialRamp`、`PixelCompressionConfig`、`VoxelGiConfig`、OKLab 量化与 2D Palette Shading LUT 生成器、默认 Preset）
  - `crates/pppixel-core/src/project.rs`（`ProjectManifest` for `project.pppixel.json`、`VoxMeta` for `<name>.vox.meta.json`、`palette_binding_version` 稳定哈希、Schema v3 迁移桥）
- **Modify**:
  - `crates/pppixel-core/src/vox.rs`（升级 `size: [u16; 3]` 上限 `256³`、废除 `<=48³` 强制降采样、完整解析 `PACK/SIZE/XYZI/RGBA/MATL/nTRN/nGRP/nSHP`、Z-up→Y-up 坐标与 `_r` 旋转映射、安全配额 + DAG 环路检测、`VoxAssetRegistry` 内容寻址注册表）
  - `crates/pppixel-core/src/lib.rs`（注册 `style`/`project`；清理 `hp`、手电 `VisionSettings`、`BulletTracer`、中文默认枪械表与 `tag == "player"` 特判；将 `roof_reveal` 泛化为通用 `OcclusionHideVolume`；新增 `UiRenderCommand`；支持外置 `vox_asset` 引用与旧 Schema v2 内存迁移）
  - `crates/pppixel-core/src/physics.rs`（补全 `parent_id` 链式变换至碰撞体与 `erase_at_world`；删除品类硬编码；按实体 ID 排序遍历保障跨运行确定性）
  - `crates/pppixel-gfx/src/lib.rs`（适配 `[u16; 3]` 新 `VoxelModel`、移除 `tag == "player"` 与 `BulletTracer`/`VisionSettings` 耦合，保持全仓编译与既有单测绿灯）
  - `crates/pppixel-player/src/lib.rs`, `window.rs`（升级 `PPPAK v2` 二进制 Blob + UTF-8 混合打包/解包与 CRC32 校验，兼容读取 v1；适配新核心类型）
- **Verify**: `cargo test --workspace` 全绿（覆盖 `256³` 多节点 `MATL` `.vox` 解析、环路/超额防护、OKLab Palette LUT、`parent_id` 物理传播、`PPPAK v2` 二进制回环）。

---

## 3. Phase 2 — 原生 `wgpu` Compute Voxel GI、2× 像素压缩与像素 UI

### 文件写边界
- **Create**:
  - `crates/pppixel-gfx/src/greedy.rs`（按 `(normal_idx, mat_type)` 合并最大共面矩形 + 逐体素 Cavity AO）
  - `crates/pppixel-gfx/src/face_atlas.rs`（`Rg8Unorm` 2D Face-Atlas 逐体素 `ramp_id + cavity_ao` + `(asset_path, content_hash)` VRAM LRU 缓存）
  - `crates/pppixel-gfx/src/voxel_gi.rs` & `voxel_gi.wgsl`（Pass 0：3D 场景体素网格体素化 + Compute Shader DDA 软阴影与自发光漫反射溢色 Voxel GI）
  - `crates/pppixel-gfx/src/pixel_resolve.wgsl`（Pass 2：2×2 `max()` 自发光保峰 + 边缘增强 + Direct/Voxel GI + Palette Shading LUT）
  - `crates/pppixel-gfx/src/pixel_ui.rs` & `pixel_ui.wgsl`（Pass 4：9-Slice、Flex、内置像素/CJK 字形 Atlas）
- **Modify**:
  - `crates/pppixel-gfx/src/lib.rs`, `shaders.wgsl`（6-Pass 管线、磁盘 `.wgsl` 着色器热重载校验、`render_to_rgba` 256 字节行对齐离屏回读、统一读取 `style.scale.vox_per_meter`）
  - `crates/pppixel-player/src/window.rs`
- **Verify**: `naga` 全 WGSL 静态校验 + Greedy 减面率 + Voxel GI 灯笼溢色断言 + 1-voxel 自发光保峰 + `render_to_rgba` 行对齐单测。

---

## 4. Phase 3 — Luau 脚本运行时（`mlua`）与 AI-Agent CLI / 守护进程

### 文件写边界
- **Create**:
  - `crates/pppixel-script/`（`Cargo.toml` 依赖 `mlua = { version = "0.10", features = ["luau", "vendored", "serialize"] }`；`src/lib.rs` 实现确定性 Luau 沙箱、注入 `rng.next()`/`sim_time`、禁用 IO/OS、指令熔断 Watchdog、`60Hz` 固定步长 `ScriptCommand` 与 `UiBuilder` 绑定）
  - `crates/pppixel-cli/`（`[[bin]] pppixel` + `[[bin]] pppixeld`；`headless.rs` 硬件→Lavapipe/SwiftShader/WARP 降级截图、`daemon.rs` 常驻预热 `wgpu` 与原子写乐观锁、`agent_api.rs` 全命令域实现）
- **Modify**:
  - `Cargo.toml`（加入 `pppixel-script`、`pppixel-cli`）
  - `crates/pppixel-player/`（接入 `pppixel-script` 驱动完整原生可玩游戏；旧 `check` 迁入 `pppixel sim verify`）
- **Verify**: 无头软件 GPU 截图 `<20ms` 热态、Luau 600 帧跨次运行状态哈希 100% 一致、死循环脚本 Watchdog 熔断、路径越界与乐观锁冲突防护。

---

## 5. Phase 4 — 零付费 3D API 体素编译器与官方 Skills

### 文件写边界
- **Create**:
  - `crates/pppixel-vox-compiler/`（`build.rs` 参数化灰盒、`project.rs` 去光照正交投影、`register.rs` 显式视角轴表 + IoU `0.78` 门禁、`carve.rs` K-of-N 软投票、`relief.rs` 显式掩码浮雕/自发光、`assemble.rs` 多部件与 `<name>.vox.meta.json`）
  - `skills/pppixel-{style-dna,vox-craft,scene-director}/SKILL.md`
- **Modify**: `Cargo.toml`、`crates/pppixel-cli/`（接入 `pppixel vox build|project|from-views|assemble|inspect`）。
- **Verify**: 确定性合成 PNG 夹具全绿 + `vox build → render capture --mode guide → vox project → render capture --mode turntable` 端到端闭环。

---

## 6. Phase 5 — 原生 `egui` 导演台（`pppixel-studio`）与原生一键打包

### 文件写边界
- **Create**:
  - `crates/pppixel-studio/`（`winit + wgpu + egui + egui-wgpu + egui-winit + notify` 极简原生导演台：3D 视口 + 变换 Gizmo、`SceneHierarchy`、`Inspector`、`StyleDnaBar` 实时调参、试玩与内存快照回滚、磁盘全热重载（`.vox`/`style.dna.json`/`.scene.json`/`.luau`/`.wgsl`）、一键导出 `PPPAK v2` + 原生可执行游戏包）
- **Modify**: `Cargo.toml`（加入 `pppixel-studio`）。
- **Verify**: 启动 `<1s`、修改磁盘资产/Luau/WGSL `<100ms` 视口热刷新、导出独立 `pppixel-player` 原生游戏双端画面与像素 UI 100% 一致。
