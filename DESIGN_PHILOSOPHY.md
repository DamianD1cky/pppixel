# PPPixel 设计哲学与架构宪章（Design Philosophy & Architecture Charter）

- **状态**：v3.0（纯 Rust 原生栈 + Compute Voxel GI + Luau 脚本 + `egui` 导演台）
- **日期**：2026-12-23
- **适用范围**：`crates/pppixel-core`、`crates/pppixel-gfx`、`crates/pppixel-player`、`crates/pppixel-script`（新增，Luau）、`crates/pppixel-cli`（新增，`pppixel` + `pppixeld`）、`crates/pppixel-vox-compiler`（新增）、`crates/pppixel-studio`（新增，原生 `egui` 导演台）及官方 `skills/`
- **配套实施计划**：文件级写边界、精确 Schema、依赖与验证门禁见 [docs/designs/v3_pure_rust_implementation_plan.md](docs/designs/v3_pure_rust_implementation_plan.md)

---

## 1. 问题与背景（The Problem）

PPPixel 早期原型试图在 Electron + React + WASM + Rust 之间做双栖引擎，结果超过 20% 的代码沦为跨语言 FFI 胶水，不仅迫使 `wgpu` 退守 WebGL2 硬件下限（无法发挥 Compute Shader 实时体素全局光照潜力），还在桌面原生发行与浏览器运行时之间制造了严重的脚本分裂。同时内核仍遗留：

1. **通用引擎幻觉与品类硬编码**：`crates/pppixel-core/src/lib.rs` 与 `physics.rs` 硬编码了示范玩法字段（`hp`、手电 `VisionSettings`、`BulletTracer`、中文枪械表、`tag == "player"` 渲染特判与写死的 `roof_reveal`）。
2. **体素精度截断**：`crates/pppixel-core/src/vox.rs` 仅解析单个 `XYZI` 块，将维度截断在 `64³`（`size: [u8; 3]`）并将外部 `.vox` 强制降采样压扁至 `<=48³`，丢弃了多节点场景树与 `MATL` 材质。
3. **无实时体素全局光照与无统一脚本运行时**：原生 `pppixel-player` 尚缺轻量化确定性脚本虚拟机与 Compute Voxel GI 管线。

与此同时，AI 时代像素游戏创作存在三个未被同时满足的空白：
- **单模型转盘 vs 整款游戏统一**：类似 `sprite-stacking.dev`（`ply2d` 开源库，基于 CPU 2D 逐层铺片渲染）的方案适合做单个旋转模型，但缺乏全游戏统一的比例尺与色板契约，且纯 2D 逐层堆叠在低俯仰角和大场景动态光照下易撕裂。
- **静态 2D 底图 vs 实时 2.5D 交互**：基于 3D 灰盒加分块扩图（多米诺扩图）生成的 2D 等距底图画风精致，但视角、实时动态打光与 360° 物体旋转被静态预渲染锁死。
- **昂贵图生 3D API 门槛 vs 普通创作者可达性**：强绑定付费图生 3D Mesh API（Tripo / Meshy 等）会把多数独立创作者挡在门外；而纯靠 2D 生图模型盲画多视图又天然存在 5%–15% 跨视图透视错位。

---

## 2. 北极星定位、目标与反目标（North Star, Goals & Non-Goals）

### 2.1 北极星定位（One-Sentence Thesis）
**PPPixel 是一个纯 Rust 原生、AI-Agent 优先的高精度体素 2.5D 像素游戏引擎与导演台：项目从第 0 步锁定全游戏的 `style.dna.json`，以高精度多节点 `.vox` 建构世界，由原生 `wgpu` 通过 Compute Voxel GI（体素全局光照）与 2× 超采样像素压缩管线将 3D 精密压制为细节不丢、光影温润的 2D 像素画（含引擎内置像素 UI），以零构建热重载的 Luau 脚本驱动玩法，并通过统一 CLI/守护进程 API 与 ~10–15MB 原生播放器，让 AI Agent 与人类开发者共同完成从 0 到 Steam/桌面可玩交付的全流程。**

### 2.2 核心目标（Goals）
1. **3D 精密压缩为 2D 像素 + 实时体素全局光照（Voxel GI）**：完整支持多节点、含 `MATL` 材质的高精度 `.vox`（单块最高 `256³`），在原生 `wgpu` 上运行 **Compute Shader Voxel GI（体素 DDA 软阴影 + 自发光灯笼漫反射溢色 + 3D 辐照度网格）** 与 **2× 超采样非线性特征优先 Resolve**，确保 1px 自发光亮点、轮廓、凸边高光与凹缝细节不丢且光影层次媲美 HD-2D 精品游戏。
2. **世界观先于单模型（Style DNA + Palette LUT）**：通过 `style.dna.json` 锁死整款游戏的体素密度（`vox_per_meter`）、角色标尺、语义材质色带（Material Ramp）、Voxel GI 氛围与像素压缩规则；运行时编译为 2D Palette Shading LUT，支持 1 帧全局实时换色。
3. **零付费 3D API 的高精度造物主链**：采用**反转主链（3D 参数化体素灰盒 → 无头导出 0 误差正交多视图引导图 → 任意 2D 生图模型细化上色 → 去光照并投影回 `.vox`）**作为主路径，同时提供显式清单驱动的软投票多视图 PNG 雕刻作为纯图生降级轨。
4. **纯 Rust 底座 + 创作期零重编译热重载（AI-Agent Native）**：Rust 引擎一次编译，创作期所有 `.vox`、`style.dna.json`、`scenes/*.scene.json`、`scripts/*.luau` 乃至 `.wgsl` 着色器全部毫秒级热重载；通过 `pppixel` CLI 与常驻守护进程 `pppixeld` 暴露结构化 `--json` API、原子写与乐观锁。
5. **单一原生运行时与内置像素 UI**：原生 `egui` 导演台试玩、无头 `sim verify` 与 ~10–15MB 原生游戏播放器 `pppixel-player` 共享同一套 Rust 内核、内嵌 **Luau（`mlua`）确定性沙箱**与 `pppixel-gfx` 像素 UI Render Pass，彻底告别 Web/Electron 胶水与高清 CSS 覆盖层。

### 2.3 坚决不做的红线（Non-Goals / Anti-Goals）
- **不做** WebGL2/Electron/WASM/Node 跨语言双栈维护（以原生跨平台桌面游戏 Windows/macOS/Linux 为唯一一等公民）。
- **不做** 通用写实 3D PBR 引擎、骨骼蒙皮动画、通用开放世界地形或网页内置低配像素画板/雕刻器/合成器。
- **不将** 付费图生 3D Mesh API 设为默认前置依赖（外部 `.vox` 仅作为开放导入路径）。
- **不在 Rust 内核硬编码** 特定游戏品类的玩法数值或规则（清除 `hp`、手电、弹道、中文枪械表、`tag == "player"` 渲染特判；将 `roof_reveal` 抽象为通用可配置遮挡隐藏组件）。
- **不对物理上不可实现的光学目标做虚假承诺**：不做“任意连续自由角度 + 1× 点采样零闪烁”或“纯启发式盲猜单张生图明暗自动雕出精准 3D 镂空”的不可验证承诺。

---

## 3. 六条核心设计公理（Design Axioms）

所有功能提案、PR、Shader 改动与 Skill 规范必须通过以下 6 条公理审查：

1. **3D 为骨、2D 像素为魂、采样物理诚实**
   先在 2× 超采样紧凑体素 G-Buffer 中捕获亚像素级法线、深度与自发光峰值，再经非线性特征优先 Resolve 压回 1× 虚拟像素画布，确保 1px 亮点与凹缝不因欠采样消失。
2. **Style DNA 先行，语义色带解耦光影（Worldview Before Asset）**
   `.vox` 资产存储去光照后的**语义材质色带 ID（Material Ramp ID）**而非烘焙光照后的死 RGB，由 `style.dna.json` 在渲染期即时查 Palette Shading LUT，彻底消除双重打光与二次量化脏色。
3. **3D 灰盒锁结构，2D 生图赋质感（Zero-Paid-3D-API First）**
   绝不让 2D 生图模型在无约束下盲画多视图；先由引擎无头导出严格正交的 3D 灰盒引导图锁死比例与镂空，再由常规 2D 生图模型完成像素笔触与材质表现，零额外 3D API 费用。
4. **纯文本工程与零重编译热重载（Agent-Native）**
   工程目录采用统一清单 `project.pppixel.json`（含 `style.dna.json`、`scenes/*.scene.json`、`assets/vox/*.vox` + `<name>.vox.meta.json`、`scripts/*.luau`、`shaders/*.wgsl`），引擎编译一次、内容全程热重载，一切写盘走原子替换与乐观锁。
5. **先无头实机验收，后资产入库（Closed-Loop Verification）**
   AI 产出的每个 `.vox`、场景与脚本都必须经过 `pppixel render capture`（1:1 实机像素图与比例尺）与 `pppixel sim verify`（确定性物理+脚本步进）双重自动化验收。
6. **极简导演台 + 单一轻量跨端运行时**
   原生 `egui` Studio 专注视口预览、3D Gizmo 摆景、Style/GI 实时调参、试玩回滚与一键打包；播放器（`pppixel-player`，~10–15MB）与本地创作守护进程（`pppixeld`）职责分离，保持玩家交付极致轻量。

---

## 4. 核心技术架构与系统契约（Architecture & Contracts）

### 4.1 端到端人机协同数据流（End-to-End Human-Agent Dataflow）

```mermaid
flowchart LR
    U["人类导演 / Coding Agent"] --> DNA["style.dna.json<br/>尺度 · 语义色带 · Voxel GI · 压缩规则"]
    U -->|"主链: 参数化体素 API (vox build)"| GB["3D 灰盒骨架 (.vox)<br/>精准比例 · 窗洞 · 镂空"]
    GB -->|"无头导出 0 误差正交引导图"| IMG["任意 2D 生图模型<br/>(API 或网页手拖)"]
    IMG -->|"去光照 + 法线投影 / 软投票降级"| COMP["pppixel-vox-compiler (Rust)<br/>色带映射 + MATL + .vox.meta.json"]
    DNA --> COMP
    COMP --> VOX["磁盘资产 assets/vox/*.vox<br/>+ scripts/*.luau + shaders/*.wgsl"]
    VOX --> DAEMON["pppixeld 常驻本地守护进程<br/>预热 wgpu + 原子写盘 + 乐观锁"]
    DNA --> DAEMON
    DAEMON -->|"render capture / sim verify (<20ms 热态)"| U
    DAEMON -->|"本地事件推送 / 磁盘监听 (<50ms)"| STUDIO["pppixel-studio 原生导演台<br/>(winit + wgpu + egui)"]
    VOX --> SHIP["极简原生交付 (PPPAK v2)<br/>~10–15MB pppixel-player (wgpu + Luau)"]
```

### 4.2 契约 A：世界观风格与色带查找表（`style.dna.json` & Palette Shading LUT）

每个工程根目录包含 `style.dna.json`（若缺省则自动回退到引擎内置默认 Preset，不阻塞快速开箱）。`style.dna.json` 唯一驱动渲染器与 AI Skill，消除编/运双重色板量化：

```json
{
  "schema_version": 1,
  "name": "coastal-clockwork",
  "scale": {
    "vox_per_meter": 32,
    "character_height_vox": 56,
    "tile_size_meters": 1.0
  },
  "camera": {
    "virtual_resolution": [480, 270],
    "default_preset": "isometric",
    "texel_snap": true,
    "yaw_mode": "free_drag_snap_rest",
    "snap_yaw_step_deg": 15,
    "present_scale_mode": "integer_letterbox"
  },
  "palette": {
    "ramp_steps": 4,
    "quantize_space": "oklab",
    "warm_highlight_shift": [1.06, 1.02, 0.94],
    "cool_shadow_shift": [0.84, 0.88, 1.08],
    "ramps": [
      { "id": 1, "name": "ink_dark", "base": "#2b1d20", "material": "matte" },
      { "id": 2, "name": "warm_plaster", "base": "#e6d8bd", "material": "matte" },
      { "id": 3, "name": "terracotta", "base": "#c85f4b", "material": "matte" },
      { "id": 4, "name": "lantern_glow", "base": "#ffd97d", "material": "emissive" }
    ]
  },
  "pixel_compression": {
    "silhouette_outline_px": 1,
    "silhouette_mode": "tint_dark_cool",
    "silhouette_color": "#2b1d20",
    "ground_outline": false,
    "convex_edge_highlight_steps": 1,
    "concave_crease_darken_steps": 1,
    "preserve_emissive_peaks": true,
    "dither_strength": 0.15
  }
}
```

- **确定性 Palette LUT 展开规则**：每个 `ramps[i]` 在线性光（Linear RGB）空间内按 `ramp_steps`（如 4 阶：深影 / 暗面 / 固有中调 / 暖高光）乘以 `cool_shadow_shift` 与 `warm_highlight_shift` 展开，生成一张 `N_ramps × (ramp_steps × 2)` 的 2D LUT 纹理；色板量化统一在 **OKLab 感知空间**中匹配最近 Ramp ID，`emissive` 材质豁免暗部压暗并保留自身色度。
- **合成顺序**：实时光照与 `convex_edge_highlight_steps` / `concave_crease_darken_steps` 直接偏移 LUT 亮度阶索引（而非自由混合产生脏色），再叠加 Bayer 4×4 抖动并查表输出，保证最终像素 100% 落在世界观色阶内；修改 `style.dna.json` 时仅重建该 2D LUT，实现 **1 帧全局无重编换色**。
- **非整倍窗口策略**：`present_scale_mode` 支持 `integer_letterbox`（默认，整数倍最近邻放大并居中黑边，适配 1440p 与 Electron 任意窗口）或 `integer_crop`（按整数倍动态裁切视口边缘），并显式感知 HiDPI `devicePixelRatio`。

### 4.3 契约 B：高精度多节点 `.vox`、元数据与二进制资产流（Voxel Asset Contract）

- **完整 `.vox` 解析与维度升级**：
  - 废除 `crates/pppixel-core/src/vox.rs` 中 `<=48³` 强制降采样与 `size: [u8; 3]`（最大 255）限制，将维度类型升级为 **`[u16; 3]`**，单模型支持至 `256³`。
  - 完整解析 MagicaVoxel chunk：`PACK`、`SIZE`、`XYZI`、`RGBA`、`MATL`（映射为 `matte` / `metal` / `glass` / `emissive` 4 类语义）以及场景树 `nTRN` / `nGRP` / `nSHP`。
  - **显式坐标系转换**：明确锁定 MagicaVoxel Z-up 右手系 `(vx, vy, vz)` → PPPixel Y-up 世界系 `(x = vx, y = vz, z = -vy)`，并完整实现 `nTRN` 的 1-byte 旋转矩阵 `_r` 与整格位移 `_t` 到引擎局部变换矩阵的确定性映射；默认模型原点为底面中心 `(cx, min_y, cz)`。
  - **体素缩放单一真相源**：废除 `crates/pppixel-gfx/src/lib.rs` 中硬编码缩放公式，体素世界尺寸严格由 `1.0 / style.dna.scale.vox_per_meter` 决定；若单资产元数据声明独立 `override_vox_per_meter`，以显式告警并在校验器中标示。
- **冷热路径分离与 `PPPAK v2` 原生资产流**：
  - 场景 JSON（Schema v3）仅存相对路径引用 `vox_asset: "assets/vox/cafe_counter.vox"` 与实体变换，**严禁在场景 JSON 中内联展开的体素数组**；运行时由 `VoxAssetRegistry` 按 `(asset_path, content_hash)` 懒加载并常驻内存/VRAM 缓存。
  - 游戏发行统一通过 **PPPAK v2 二进制归档**（支持二进制 `.vox`/音频 Blob 与 UTF-8 `.scene.json`/`.luau`/`style.dna.json` 混合打包 + CRC32 校验）分发。
  - 旧 Schema v2 场景在内存迁移（`migrate_from_json`）时将内联体素注册到临时 `embedded://<id>` 内存资产表以保持向后兼容。
- **统一元数据后缀（`<name>.vox.meta.json`）**：全仓统一采用 `<name>.vox.meta.json`（如 `cafe_counter.vox.meta.json`）。v2 遵循 YAGNI 原则仅包含当前运行时有真实消费者的字段：`ground_offset_vox`、简化碰撞体（`collider`: AABB / 圆柱 + 碰撞层 `layer`: `solid | ground | decor | trigger`）、`palette_binding_version`（仅校验色带槽位契约哈希，改动 `style.dna.name` 或相机参数绝不误报资产失效）与生成来源溯源。`hinges` / `sockets` 延后至引入骨骼/挂点动画系统时再扩充。

### 4.4 契约 C：原生 `wgpu` Compute Voxel GI + 2× 像素压缩与像素 UI（`pppixel-gfx`）

纯 Rust 原生 `wgpu` 彻底解锁 Compute Shader、Storage Buffer 与 3D 纹理，渲染管线确立为 6 个严格有序 Pass，并支持磁盘 `.wgsl` 热重载：

0. **几何压缩与 Pass 0 — Compute Shader Voxel GI（体素全局光照）**
   - Greedy Meshing 仅按 `(plane_normal, material_class)` 合并最大共面矩形，输出 `VertexBuffer + IndexBuffer` 与按面打包的 `Rg8Unorm` **2D Face-Atlas（`ramp_id + cavity_ao`）**，按 `(asset_path, content_hash)` 增量常驻 VRAM（512MB 预算 + LRU 回收）。
   - **Voxel GI Compute Pass**：将场景体素与 `emissive` 光源写入 3D 占据/自发光体素网格（3D Texture / Storage Buffer），在 Compute Shader 中执行多向体素 DDA 光线步进（软阴影、天空半球遮蔽与自发光灯笼漫反射溢色 Color Bleeding），生成 3D 辐照度体积（Voxel Radiance Grid）。在 `480×270` 虚拟像素分辨率下可稳定保持 60–120fps。
1. **Pass 1 — 2× 超采样紧凑体素 G-Buffer（Opaque Pass，`2W × 2H`）**
   - `RT0 (Rgba8Unorm)`：`ramp_id` / `(mat_type:2b | layer_ground:1b | emissive_5b)` / `cavity_ao_8b` / `(normal_3b | flags_5b)`；
   - `RT1 (Rgba8Unorm)`：`RG = object_id_16b`、`BA = part_id_16b`；`Depth32Float`。
2. **Pass 2 — 非线性特征优先像素压缩合成（Detail-Preserving Resolve → `W × H`）**
   - 对 `2×2` 子像素块执行 `emissive` **`max()` 保峰**与前景最小深度主表面裁决；
   - 结合 4 邻域 `object_id`/深度/法线跳变绘制 1px 外描边（可配置地面豁免）、凸边升阶高光与凹缝压暗；
   - 融合方向光、动态点光源与 **Pass 0 Voxel GI 漫反射溢色**，按 Bayer 4×4 抖动查 `style.dna.json` 的 2D Palette Shading LUT，兼得真实全局光氛围与克制的像素色板美感。
3. **Pass 3 — 前向半透明与叠加层（`W × H`，只读深度）**
   - 从远到近绘制 `glass` 透明体素、动画水体、2D Sprite Atlas、粒子以及编辑器 3D 变换 Gizmo。
4. **Pass 4 — 引擎内置游戏内像素 UI（In-Game Pixel UI Pass，`W × H`）**
   - 直接在 `pppixel-gfx` 1× 虚拟像素画布上绘制 9-Slice 边框、Flex 盒模型、像素/CJK 点阵字体 Atlas、对话窗与 HUD，色调严格绑定 `style.dna.json` 色板，Studio 试玩与原生播放器输出 100% 一致。
5. **Pass 5 — Integer Present Pass**
   - 按 `present_scale_mode` 执行整数倍最近邻（Nearest-Neighbor）放大输出至原生窗口或离屏 `render_to_rgba` 回读。

### 4.5 契约 D：零付费 3D API 的造物主链与自研 Skill 管线（Asset Pipeline & Skills）

完全不依赖任何昂贵图生 3D Mesh API，建立**「3D 灰盒反转主链 + 纯多视图软雕刻降级轨」**双轨编译架构：

- **主链（推荐，几何 0 错位）：3D 参数化灰盒 → 正交引导图 → 2D 生图上色 → 投影回 `.vox`**
  1. **参数化 3D 骨架建造（`pppixel vox build`）**：AI Agent 读取 `style.dna.json` 的 `vox_per_meter` 与标尺，调用声明式体素原语 JSON（长方体、斜屋顶、布尔减镂空窗洞/拱门、对称镜像、倒角、分层部件）快速建出结构精准的高精 3D 灰盒 `.vox`。
  2. **无头正交引导图导出（`pppixel render capture --mode guide`）**：由引擎无头渲染器导出严格正交、像素级对齐的 4–6 视图线稿/法线/冷暖光影引导图（前/后/左/右/顶 + 可选 45° 水平正交）。
  3. **常规 2D 生图模型细化上色**：将引导图与 `style.dna.json` 风格提示词送入任意 2D 生图模型（支持 API 或零 API 网页手拖）生成同比例像素外观图。
  4. **去光照与法线朝向投影（`pppixel vox project`）**：在本地对外观图执行低频去光照归一化（De-lighting），按体素表面 6 向法线从对应视图采样并映射到 `style.dna.json` 语义 Material Ramp ID，生成最终 `.vox` 与 `<name>.vox.meta.json`。
- **降级轨（纯手拖 2D 多视图 PNG）：显式清单 + 软投票雕刻（`pppixel vox from-views`）**
  - 强制要求显式输入视图清单（具名 `--front`/`--back`/`--left`/`--right`/`--top`/`--diag45`，或显式指定规则拼图 `--grid cols,rows --order ...`），杜绝黑箱猜测视图方向。
  - 执行自动抠底、外描边剥离与包围盒对齐后，先计算跨视图**投影剪影一致性（IoU）**：低于配置阈值（默认 `0.78`）直接返回结构化错误码与错位诊断图，绝不静默切毁模型。
  - 采用 **K-of-N 概率软投票占据场**替代刚性硬交集以容忍生图轻微漂移，并保护细结构最小连通厚度；表面浮雕与 `emissive` 材质仅在显式提供掩码（`--emissive-mask` / `--relief-mask`）或用户主动开启保守模式时启用，默认禁止仅凭灰度盲猜凹凸。
- **统一闭环验收（`pppixel render capture`）**
  - 每个产出的 `.vox` 自动经无头 `wgpu` 渲染 **8 角度 1:1 实机像素转盘 + 角色身高标尺对照 + G-Buffer 调试图**，AI Agent 肉眼核验通过后才落盘入库。

### 4.6 契约 E：单一确定性 Luau 脚本运行时（`crates/pppixel-script`）

纯 Rust 单栈彻底消除跨端脚本分裂，游戏玩法与 UI 交互统一采用内嵌 **Luau（`mlua`）**：

- **零构建 `<1ms` 热重载**：直接读取磁盘 `scripts/*.luau` 纯文本加载运行，支持 `--!strict` 可选静态类型注解；彻底告别 Node / npm / 打包器，AI Agent 改完一行 Luau 保存即在原生 Studio 视口内实时生效。
- **确定性沙箱与安全熔断**：默认禁用 `io` / `os` / 文件系统模块；注入引擎确定性 `rng:next()` 与 `sim_time`（覆写非确定性 `math.random` / `os.clock`）；通过指令计数器 Hook 实施每帧执行预算熔断（Watchdog），防止死循环卡死引擎。
- **全场景单一真相源**：`pppixel-studio` 试玩、`pppixel-player` 独立可执行文件与 `pppixel sim verify` 链接同一份 `crates/pppixel-script`，以严格 `60Hz` 固定步长执行 `on_init` / `on_fixed_update` / `on_destroy` 并提交 `ScriptCommand` 与 `UiRenderCommand`。

### 4.7 契约 F：AI-Agent 原生 API 表面（`pppixel` CLI + `pppixeld` 守护进程）

- **进程职责分离**：
  - `pppixel-player`：纯轻量原生游戏播放器（`winit` + `wgpu` + `mlua` Luau + `PPPAK v2`，~10–15MB），面向最终玩家交付，绝不携带体素编译器或开发工具栈。
  - `pppixel-studio`：轻量原生 `egui` 导演台（`winit` + `wgpu` + `egui` + `notify`），专注 3D 视口、Gizmo 摆景、`StyleDnaBar` / Voxel GI 实时调参、试玩回滚与一键原生打包。
  - `pppixel`（CLI）与 `pppixeld`（常驻本地创作守护进程）：面向人类与 Coding Agent；`pppixeld` 在内存中预热常驻 `wgpu` Device、Voxel GI Pipeline 与 `.vox` 网格缓存，将热态 `render capture` 压至 `<20ms`，并与 `pppixel-studio` 共享工程磁盘监听与版本乐观锁。
  - **MCP 薄封装延后原则**：Coding Agent（Codex / Claude Code / Cursor / Antigravity）天生可直接调用 `--json` CLI；待 CLI JSON 契约经集成测试稳定后，再按需包一层零逻辑复用的薄 MCP Server，避免早期双栈漂移。
- **统一命令规范（`<domain> <verb>`）与 JSON 信封**：
  - 所有接口统一返回 `{ "ok": true|false, "revision": <u64>, "backend": "...", "data": ..., "error": { "code": "...", "message": "...", "hint": "..." } }` 与稳定退出码（`0` 成功、`2` 参数/Schema 错误、`3` 资产校验/IoU 失败、`4` 仿真断言失败、`5` 渲染后端不可用）。
  - 全部磁盘写入必须采用 **`tmp + fsync + atomic rename`** 并携带 `expected_revision` 乐观锁，彻底消灭热重载撕裂读与人机并发写覆盖。

| 命令域 | 核心命令 | 职责说明 |
| :--- | :--- | :--- |
| **工程与风格** | `project init` / `style init` / `style validate` | 初始化/校验 `project.pppixel.json` 与 `style.dna.json` |
| **造物编译** | `vox build` / `vox project` / `vox from-views` / `vox assemble` / `vox inspect` | 灰盒建模、2D 投影上色、多视图软雕刻、多部件拼装与几何/连通性诊断 |
| **场景导演** | `scene create` / `scene place` / `scene transform` / `scene lighting` / `scene validate` | 实体/灯光/区域编排与按碰撞层区分的合法贴合/非法穿模校验 |
| **视觉自检** | `render capture` | 无头 `wgpu` 输出 1:1 实机像素图、8 角度转盘、灰盒引导图与 G-Buffer 调试图 |
| **仿真自检** | `sim verify` | 确定性运行 N 帧物理、寻路与脚本（整合替代旧 `check`），输出结构化诊断 |
| **构建交付** | `build pack` / `build native` / `play` | 输出 `PPPAK v2`、独立原生桌面可执行包或直接拉起播放器 |

---

## 5. 风险、限制与缓解措施（Risks, Limits & Mitigations）

| 风险域 | 硬性限制 / 失败模式 | 缓解措施 |
| :--- | :--- | :--- |
| **内存、VRAM 与 `.vox` 解析炸弹** | 单块 `256³` 体素理论网格达 1,677 万格；恶意或损坏 `.vox` 的超长 `XYZI` / `nGRP` 循环引用可导致 OOM 或栈溢出。 | 设硬配额：单资产维度上限 `256³`、非空体素总数默认上限 `500,000`、场景树最大深度 `32` 并做 DAG 环路检测、单场景 GPU 网格预算上限 `512MB` 配 LRU 淘汰；超限返回结构化错误而非崩溃。 |
| **AI 多视图生图畸变与色彩污染** | 常规 2D 生图存在非刚性比例漂移、伪透视与强烘焙阴影，直接雕刻易切穿细结构或把花纹误判为凹凸。 | 主链强制走“3D 灰盒正交引导图前置”锁死几何；降级轨强制执行投影 IoU 门禁（`<0.78` 报错）+ K-of-N 软投票 + 低频去光照；表面浮雕默认保守关闭除非显式提供掩码。 |
| **脚本沙箱与本地文件安全** | 第三方 `.pppak` 或 AI 生成的 `.luau` 脚本可能包含死循环或恶意访问；CLI / 守护进程拥有本地工程读写权。 | Luau 沙箱彻底剥离 IO/OS 库并配置每帧指令熔断 Watchdog；CLI/守护进程对所有路径做 `canonicalize` 并拒绝 symlink 越界工程根目录；`pppixeld` 仅监听本机回环并校验随机令牌。 |
| **无头 GPU 缺失与跨驱动像素差异** | Linux CI / SSH 容器常无物理 GPU，直接请求硬件 Adapter 会失败；不同驱动在边缘像素上可能有 1px 舍入差异。 | `headless.rs` 实现显式降级链：`Hardware GPU → Vulkan Lavapipe / SwiftShader / DX12 WARP 软件后端`，并在 JSON `backend` 字段如实上报；黄金帧回归测试支持“精确像素哈希（同软件后端）+ SSIM 阈值（跨硬件）”。 |
| **人机并发写冲突与热重载卡顿** | Agent 批量改盘与人类在 Studio 拖 Gizmo 并发发生时可能互相覆盖或触发半写撕裂读；大 `.vox` 重建网格可能掉帧。 | 全部落盘经 `tmp + atomic rename` 与单调递增 `project_revision` 乐观锁协调；Studio 冲突时弹出提示不静默覆盖；大资产网格构建放在后台 Rust 线程池异步执行，热重载检测 `<50ms`、`64³` 刷新 `<100ms`。 |
| **物理与脚本确定性漂移** | `HashMap` 遍历顺序或系统随机数会导致 `sim verify` 复现失败。 | 固定 `60Hz` 步长、全链路按实体 ID 排序遍历、Luau 脚本强制使用注入式确定性 PRNG 与仿真时钟，CI 建立 600 帧多次运行 SHA-256 一致性测试。 |

---

## 6. 被否决的替代方案（Alternatives Considered）

1. **继续对标 Unity / Godot 做通用 2D/3D 商业引擎**
   - *Rejected by author*：通用引擎在编辑器布局、物理、骨骼动画与全端生态上存在 40–100+ 人月的硬结构护城河，小团队追赶通用广度只会稀释像素美学差异化。
2. **以付费图生 3D Mesh API（Tripo / Meshy 等）作为默认造物主链**
   - *Rejected by author*：单资产调用成本高且强绑定外部付费服务，阻碍普通创作者普及；Mesh 导入仅作为开放可选扩展，主链锁定零 3D API 成本的“灰盒引导 + 2D 生图投影”。
3. **完全依赖纯启发式 2D 多视图 CV 雕刻（无 3D 灰盒约束）作为主链**
   - *Rejected by author（v2 修订）*：经 7-Goldfish 审查验证，无约束 2D 生图多视图的伪透视与 Albedo/Shading 歧义会让纯启发式 CV 编译器成为高风险无底洞；因此反转为“参数化 3D 灰盒锁结构 + 2D 生图上色”为主链，纯多视图降级为带 IoU 门禁的软雕刻辅助轨。
4. **维持 Rust + WASM + Electron + React + QuickJS 混合双栈**
   - *Rejected by author（v3 修订）*：超过 20% 的代码沦为跨语言 FFI 胶水且被迫妥协 WebGL2 硬件下限、无法释放 Compute Voxel GI 潜力；由于目标面向原生桌面精品游戏，果断收敛为纯 Rust 原生栈 + Luau 脚本。
5. **采用纯 CPU 2D 逐层铺片渲染（如 `ply2d`）或纯静态 2D 预渲染等距底图引擎**
   - *Rejected by author*：前者在低俯仰角与多动态光源大场景下受限，后者锁死了实时视角旋转与动态光影；PPPixel 以原生 `wgpu` 实时高精度体素 + Voxel GI 与其形成清晰错位。

---

## 7. 全仓库留 / 改 / 砍分诊表（Complete Repository Triage）

| 模块 / 目录 | 处置 | 事实与目标演进方向 |
| :--- | :--- | :--- |
| `crates/pppixel-core/` | **重构强化** | 升级 `[u16; 3]`（`256³`）多节点 `MATL` `.vox` 解析；新增 `style.rs`（`StyleDna` + OKLab Palette LUT）与 `project.rs`（Schema v3 + `<name>.vox.meta.json`）；剥离品类硬编码并补全 `parent_id` 确定性物理传播 |
| `crates/pppixel-gfx/` | **核心升级** | 原生 `wgpu` 全开：Compute Shader Voxel GI + `(normal, mat)` Greedy Meshing + 2D Face-Atlas + 2× G-Buffer + Palette LUT Resolve + 透明前向 + `pppixel-gfx` 像素 UI Pass + `.wgsl` 热重载 + 离屏 `render_to_rgba` |
| `crates/pppixel-player/` | **精简强化** | 定位 ~10–15MB 原生独立游戏播放器：`PPPAK v2` 二进制归档 + 内嵌 `pppixel-script`（Luau） |
| `crates/pppixel-script/` | **新建（Phase 3）** | `mlua` Luau 确定性沙箱脚本运行时（`<1ms` 热重载、Watchdog 熔断、`CommandBuffer` / `UiBuilder` 绑定） |
| `crates/pppixel-cli/` | **新建（Phase 3）** | `pppixel` CLI 与 `pppixeld` 常驻本地守护进程（热态 `<20ms` 无头 `render capture`、`sim verify`、原子写乐观锁） |
| `crates/pppixel-vox-compiler/` | **新建（Phase 4）** | 零付费 3D API 体素编译器（`vox build`、`vox project`、`vox from-views`、`vox assemble`） |
| `crates/pppixel-studio/` | **新建（Phase 5）** | 原生 `winit + wgpu + egui` 极简导演台（3D Gizmo、`StyleDnaBar`、全文件热重载、试玩回滚、一键原生打包） |
| `apps/studio/`, `packages/*`, `crates/pppixel-wasm/`, `package.json`, `pnpm-*` | **已删除** | 彻底卸除 Electron / React / WASM / Node 跨语言双栈包袱，全仓收口为纯 Rust Cargo 工作区 |

---

## 8. 分阶段演进里程碑（Roadmap Overview）

文件级写边界、接口签名与验证门禁见 [docs/designs/v3_pure_rust_implementation_plan.md](docs/designs/v3_pure_rust_implementation_plan.md)：

1. **Phase 1 — 内核资产与 `PPPAK v2` 地基**：`style.dna.json`、`project.pppixel.json` v3、`[u16; 3]` 多节点 `MATL` `.vox` 解析、`physics.rs` 清理与 `parent_id` 确定性传播、`PPPAK v2` 二进制打包。
2. **Phase 2 — Compute Voxel GI、2× 像素压缩与像素 UI**：`(normal, mat)` Greedy Meshing + 2D Face-Atlas、原生 Compute Shader Voxel GI、2× G-Buffer + Palette LUT Resolve、透明前向、`pppixel-gfx` 像素 UI Pass、`.wgsl` 热重载与无头离屏渲染。
3. **Phase 3 — Luau 脚本运行时与 AI-Agent CLI/守护进程**：`pppixel-script`（`mlua` Luau 确定性沙箱）与 `pppixel-cli`（`pppixel` + `pppixeld` 无头渲染、软件 GPU 降级、`sim verify` 与原子写乐观锁）。
4. **Phase 4 — 零 3D API 体素编译器与官方 Skills**：`pppixel-vox-compiler`（主链 `vox build` + `vox project`，降级轨 `vox from-views`）与 3 套官方 Skill。
5. **Phase 5 — 原生 `egui` 导演台（`pppixel-studio`）与原生交付**：轻量原生导演台、3D Gizmo、全热重载与 ~10–15MB 原生游戏打包。

*Drafted with EGM (v3.0 — Pure Rust Native)*
