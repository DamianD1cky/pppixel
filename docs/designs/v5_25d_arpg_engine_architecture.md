# PPPixel V5：桌面端纯 2D/2.5D 高精度像素 ARPG 引擎架构与实施规格

*   **Author:** DamianD1cky
*   **Status:** Proposed
*   **Date:** 2026-12-24

--------------------------------------------------------------------------------

## Overview

PPPixel V5 是一次不保留旧 3D 兼容的破坏性架构重构，将当前基于“3D 体素网格 + 6 轴向法线 + 单一低分虚拟画布”的原型引擎，重构为**桌面端纯 2D / 2.5D 高精度像素 ARPG 游戏引擎**（支持 Windows / macOS / Linux，基于原生 `wgpu` 与 `mlua` Luau）。

本次重构围绕三条主线展开：
1. **美术与渲染画质跃迁**：以确定性分级离线烘焙器（`pppixel-baker`）统一承接 AI 2D 资产（单图保底 / 侧车掩码 / 多层浮雕 / 2.5D 蓝图引导）与手工资产（PNG / Aseprite / Tiled / LDtk），输出连续法线、局部相对高度、`body/canopy` 分层浮雕与高容量颜色/材质/自发光表；渲染端彻底移除 3D 体素管线，建立统一 2.5D 延迟 G-Buffer、多光源高度场阴影、屋檐冠层透视、动态水面屏幕空间倒影（SSR）、装饰性 2.5D GPU Compute 粒子与独立于低分像素舞台的原生分辨率清晰 CJK 像素 UI。
2. **桌面 ARPG 核心玩法与工程底座补齐**：补齐多向 2.5D 动画状态机与战斗帧事件（Hitbox/Hurtbox/Hitstop/挂点/色板替换）、多图层区块 TileMap、键鼠世界反投影 + 纯 Rust 手柄输入（`gilrs`）、无状态 Luau 脚本宿主（引擎托管确定性状态 + 句柄按需查询 + 沙箱 `require`）、本地确定性存档，以及对 `World`（2,592 行）和 `PixelRenderer`（4,069 行）上帝对象的彻底拆分。
3. **AI-Agent Native 闭环强化**：引入 `tracing` 结构化日志、Pass 级耗时与 VRAM 遥测、基于 SHA-256 与单调 `revision` 的 Keep-Last-Good 原子热重载、`stage / ui / composite` 分层无头抓帧、全量确定性 `sim_state_hash` 验收，以及收敛为轻量 2.5D 预览与调试台的 Studio。

## The Problem

对照目标视觉基准（`/data00/home/dingyuhang.pqdn/Feed-the-Kraken` 的 2.5D 分层浮雕、连续法线、动态水体倒影与清晰原生中文 UI）与真实桌面 ARPG 开发需求，当前 V4 代码库存在四类无法通过局部修补解决的根因阻塞：

1. **3D 体素底层锁死像素画精度上限**：
   * `crates/pppixel-gfx/src/shaders.wgsl:30-52` 仅编码 3 bit 6 个轴向法线，`pixel_resolve.wgsl:36,268` 绑定 3D `voxel_gi_tex` 与 3D 轨道相机；而 2D 精灵（`crates/pppixel-core/src/sprite.rs:13`）被 `u8` 限制在 `<= 128×128` 纯 RGBA，且在 Pass 3（`shaders.wgsl:351-367`）完全绕过光照与阴影。无论输入多高质量的 AI 2D 原画或手工像素图，引擎既无连续法线/高度/自发光通道，也受限于 `style.rs:7-12,366` 的 2 bit（4 类）材质与 256 槽色表硬顶。
2. **美术资产管线全链路空白**：
   * 现有 `crates/pppixel-vox-compiler`（3,000 行）与 `vox_api.rs`（840 行）全部服务于 `.vox` 体素雕刻；全仓没有 PNG 精灵表、Aseprite（`.ase`/`.aseprite`）、Tiled/LDtk 导入，也没有面向 2D/2.5D 图像的确定性离线烘焙器、质量门禁或锚点/碰撞契约。同时，单张无约束 AI 2D 图自带烘焙光影且缺乏深度，不能靠黑盒 CV 盲猜几何，必须建立可验证的分级输入契约。
3. **ARPG 基础运行时与中文 UI 处于空桩状态**：
   * `crates/pppixel-gfx/src/pixel_ui.rs:670-687` 仅硬编码 **16 个 8×8 汉字**（其余变 ``），`Icon` 是空桩，且渲染在低分虚拟舞台内，无法显示 ARPG 对话、属性面板与装备提示；
   * `crates/pppixel-player/src/window.rs:173` 将 `mouse_x`/`mouse_y` 硬编码为 `0.0`，全仓无鼠标按键、世界坐标反投影与手柄支持；
   * `TileMap`（`pppixel-core/src/lib.rs:254`）仅单层 8 种硬编码色块，`nav.rs:29` 与 `physics.rs:232` 硬编码 tile ID；`sprite.rs` 无动画剪辑、变长帧率、多朝向、帧事件或挂点；
   * 现有单层渲染管线无“主角穿行屋檐/拱门/树冠背后时自动半透显形”机制。
4. **架构债与 AI-Agent 闭环可靠性退化**：
   * `World`（2,592 行，40+ 字段）混杂静态资产、持久场景、运行时瞬态与 Studio 编辑器选中态；`PixelRenderer`（4,069 行）将所有 Pass 揉进单体结构；
   * `pppixel-script/src/lib.rs:815` 每帧全量重建所有实体的 Lua Table，`lib.rs:1609` 禁用 `require`，且未禁止跨帧业务状态落入 Lua 局部 upvalue，导致 `sim_state_hash`、热重载与存档无法保持一致；`window.rs:190` 重载失败直接将 `script_runtime` 置 `None`；
   * `pppixel-studio/src/session.rs:671` 依赖 180ms 定时器防热重载自触发，Undo 靠 50 步 `World.clone()`，全仓无 `tracing` 结构化日志，无 VRAM/Pass 遥测，`compute_world_state_hash` 遗漏 `TileMap` 与实体属性。

## Goals

*   **G1 — 彻底清除 3D 体素与版本硬隔离**：在打完回滚基线 Tag `v0.2-voxel-archive` 后，删除 `pppixel-vox-compiler`、`vox.rs`、`voxel_gi.*`、`greedy.rs`、`face_atlas.rs`、`vox_api.rs` 及 v1–v3 迁移代码；确立 `Schema v4`、`BakedRelief v1`、`PPPAK v3`，加载任何旧版本文件 100% 返回显式错误码（零静默兼容）。
*   **G2 — 确定性分级离线烘焙器（`pppixel-baker`）**：支持 Tier 0（单张透明 PNG 轮廓保底）、Tier 1（侧车掩码 / 多层浮雕 26 邻域连续法线 / Aseprite `.ase`/`.aseprite` 与 Tiled/LDtk 导入）、Tier 2（2.5D 蓝图 JSON + 外部去光照 AI 2D 图）；相同输入跨 Windows/macOS/Linux 产出字节一致的 `content_sha256`；内置 Alpha 黑边、像素混合（mixels）、光影方差与 VRAM 预算门禁及调试拼图输出。
*   **G3 — 高工艺 2.5D 延迟渲染与冠层遮挡**：统一低分整数像素舞台 G-Buffer（`RGBA8` Albedo + `RG8` 八面体连续法线 + `R16Float/R16Unorm` 世界高度 + `Depth24Plus/32Float` + 材质/自发光 + `R32Uint` ID），实现 `Indexed16`/`DirectRGBA8` 双源资产合批、2D 延迟多光源（>16 盏）、高度场软阴影、建筑 `body/canopy` 冠层半透显形、解析波浪动态水体 + 屏幕空间倒影（SSR）、局部辉光与 2.5D Compute 装饰性粒子（碰撞 2.5D 高度/掩码，绝不回写仿真）。
*   **G4 — 独立原生分辨率清晰 CJK 像素 UI**：在舞台 Present 之后渲染物理像素对齐的原生分辨率 UI Pass；内置开源像素中文字体 + 纯 Rust 动态字形 LRU 图集（覆盖常用 CJK 字符，零缺失方框）；支持图标、自动折行、富文本着色、列表滚动、键鼠命中与手柄焦点导航，提供精确 Stage↔UI 坐标锚定；UI 瞬态留在 Presentation 层不污染 `sim_state_hash`。
*   **G5 — 完整桌面 ARPG 核心玩法底座**：实现 4/8 向动画状态机 + 变长帧率 + 帧事件（Hitbox/Hurtbox/Hitstop/无敌帧/挂点/受击闪白与阵营换色）、多图层区块 2.5D TileMap（含数据驱动碰撞与动态障碍 A*）、完整键鼠世界反投影 + `gilrs` 手柄与 Action Map、以及本地确定性存档/读档。
*   **G6 — 无状态 Luau 宿主与去上帝对象拆分**：将 `pppixel-core` 拆为 `AssetRegistry / SceneDocument / SimWorld`（`EditorState` 移入 Studio）；`pppixel-gfx` 按 Pass 拆分为单文件 500–800 行模块；`pppixel-script` 封装 `ScriptHost` Trait，废除每帧全量表拷贝，开放沙箱 `require`，强制跨帧玩法状态托管于 `SimWorld` 确定性容器（SlotMap/`BTreeMap`）并实现 Keep-Last-Good 原子热重载。
*   **G7 — 可观测性、AI-Agent 闭环与旗舰 ARPG 垂直切片**：全仓接入 `tracing` 结构化日志（带 `asset_hash`/`scene_revision`/`sim_frame`）与 `FrameTelemetry`（Pass 耗时 + VRAM 预算）；`pppixeld` 与轻量 2.5D Studio 共享 `ProjectStore`（SHA-256 热重载 + Command Undo + 复用 ID 拾取）；`render capture` 支持 `--layer stage|ui|composite`；交付 1 个含 AI 烘焙建筑（带水面 SSR 与屋檐穿行）+ Aseprite 角色战斗 + 原生中文 UI 的桌面 ARPG 垂直切片并通过 120 帧 `sim verify` 与 `.dmg`/`.exe` 独立包验收。

## Non-Goals

*   **NG1 — 不做 Web / WASM 浏览器支持**：V1 不引入 `wasm-bindgen`、WebGL2 降级管线、浏览器音频/存储适配或 Web 导出器。
*   **NG2 — 不做策略类（Strategy）专属系统**：V1 不实现千级单位流场/ORCA 集群寻路、多单位框选、战争迷雾、战术暂停/多倍速或宏观缩略图 LOD。
*   **NG3 — 不做 3D 渲染与旧体素向后兼容**：不保留 `.vox`、自由 3D 轨道相机、3D Voxel GI 或 v1–v3 迁移兼容层。
*   **NG4 — 不在 Rust 引擎或烘焙器内嵌 AI/ML 推理**：不耦合 Python/PyTorch/ONNX，外部 AI 生图与平光去阴影工具仅通过 Tier 1/2 中间文件对接。
*   **NG5 — 不做音频引擎**：V1 仅保留动画帧事件与脚本信号槽位，不引入 `cpal`/`kira`/`rodio` 音频播放后端（清理无消费代码的 `audio_story.rs` 死字段）。
*   **NG6 — 不做全功能重型可视化 IDE**：Studio 收敛为轻量 2.5D 实时预览、法线/高度/ID/碰撞调试、锚点微调与热重载观察台，不做复杂节点图编辑或重型关卡编辑器（复杂关卡编辑由 Tiled/LDtk 导入承接）。

## Open Questions

（Step 3 前置架构权衡 `OQ1`–`OQ3` 已由作者拍板并合入下方 `Technical Plan`；当前无未决阻塞问题。）

## Critical User Journeys (CUJs)

### CUJ 1：AI 2D 蓝图烘焙 + Aseprite 角色导入与同屏质量门禁

*   **Given**: 开发者或 AI Agent 准备了一个带挑檐的海岸酒馆 2.5D 蓝图 JSON + 经外部预处理去光照的 AI 2D 贴图（Tier 2），以及一份含 `idle/run/attack` 标签、帧时长与武器挂点图层的 Aseprite 角色文件（Tier 1）。
*   **When**: 运行 `pppixel asset bake` 编译建筑（自动拆分为 `body` 与 `canopy` 子面片并检查像素对齐、Alpha 杂边与光照方差）以及 `pppixel asset import-aseprite` 导入角色，随后调用 `pppixel render capture --layer stage --debug normal,height,id` 抓取同屏重打光验收图。
*   **Then**: 离线烘焙器返回退出码 0、稳定的 `content_sha256`、VRAM 预算报告与零越界告警；若输入图存在明显烘焙阴影或黑边，烘焙器返回明确错误码与调试拼图，禁止静默产出脏资产；同屏验收图中建筑与角色像素粒度一致，均正确响应动态点光、高度场软阴影与水面倒影。

### CUJ 2：桌面 ARPG 实时战斗、屋檐冠层透视与原生 CJK UI 交互

*   **Given**: 玩家在 1080p/1440p 桌面显示器上运行打包好的 ARPG 场景，同时连接键鼠或手柄，场景包含动态海岸水面、摇曳植被、多盏火把点光与一座可穿行屋檐的酒馆。
*   **When**: 玩家使用 WASD/手柄左摇杆移动至酒馆挑檐后方，鼠标指向/右摇杆瞄准敌人触发多段连击攻击（动画帧事件在指定帧激活 Hitbox、触发 Hitstop、受击闪白与 2.5D GPU 火花粒子），并打开中文装备/对话面板翻阅词条。
*   **Then**: 角色走到屋檐后方时 `canopy` 层自动半透/点阵显形并显示主角轮廓；鼠标坐标与像素级 ID 拾取零卡顿命中目标；角色头顶血条与伤害飘字通过 `ViewportTransform` 紧贴舞台坐标零 1 帧滞后；中文 UI 以物理原生分辨率锐利渲染、零缺失方框且支持手柄焦点导航；装饰性 GPU 粒子碰撞地面/墙体掩码但不影响 `sim_state_hash`。

### CUJ 3：AI-Agent 协同热重载、分层无头验收与故障保护

*   **Given**: 开发者已打开轻量 2.5D Studio 实时预览场景，同时 AI Agent 通过 `pppixel` CLI / `pppixeld` 并发修改 Luau 战斗脚本（含 `require` 子模块）、场景光照参数或重烘资产。
*   **When**: Agent 提交一次合法修改后运行 `pppixel sim verify --frames 120` 与 `pppixel render capture --layer composite --viewport 1280x720`；随后刻意写入一处 Luau 语法错误触发热重载。
*   **Then**: `ProjectStore` 通过文件内容 SHA-256 与乐观锁 `revision` 原子同步变更，Studio 与 `pppixeld` 无状态漂移；合法修改的 120 帧仿真输出跨次运行 100% 一致的 `state_hash`（含 TileMap、实体属性、黑板与动画状态）及带 Pass/VRAM 遥测的 `composite` 抓图；写入语法错误时运行时保持上一版可用脚本继续运行（Keep-Last-Good），并在 `tracing` 日志、CLI JSON 响应与 Studio HUD 持久化展示具体文件、行号与错误码。

### CUJ 4：旧 3D 资产 Fail-Fast 隔离与桌面端独立打包发行

*   **Given**: 开发者完成一个 ARPG 垂直切片项目，同时本地留有一份历史 V3 体素场景文件或旧版 `PPPAK v2` 归档。
*   **When**: 尝试加载旧 V3 场景/归档验证兼容性边界；随后执行 `pppixel build desktop` 生成含 `PPPAK v3`（压缩资源包 + 内置像素 CJK 字体）的独立桌面发行包。
*   **Then**: 加载旧 V3 场景或 `PPPAK v2` 立即以显式版本不兼容错误码终止（零静默字段吞没）；生成的桌面包不依赖外部系统字体或开发环境，在干净的 Windows / macOS / Linux 机器上直接启动并 60fps 运行。

## Technical Plan (Architecture)

### 1. Workspace 与 Crate 依赖拓扑

重构后工作区精简为 8 个职责单一的纯桌面 Rust Crate（删除 `pppixel-vox-compiler`，新增 `pppixel-baker` 与 `pppixel-runtime`），核心模块单文件软上限约束在 500–800 行，禁止循环依赖与向上层反向泄漏：

```mermaid
flowchart TD
    CORE["pppixel-core<br/>2.5D 数学 / AssetRegistry / SceneDocument v4 / SimWorld / ARPG 原语 / EngineError"]
    BAKER["pppixel-baker<br/>Tier 0-2 确定性烘焙 / SceneSwatchTable / Aseprite·Tiled 导入 / 质量门禁 / PPPAK v3"]
    GFX["pppixel-gfx<br/>模块化 2.5D Pass Graph / 深度浮雕 / 光影·冠层·水体SSR / Compute 粒子 / taffy+CJK UI"]
    SCRIPT["pppixel-script<br/>ScriptHost Trait / 无状态 Luau 运行时 / Handle·Query 视图 / 沙箱 require"]
    RUNTIME["pppixel-runtime<br/>桌面主循环 / ProjectStore 事务 / 键鼠+gilrs 手柄 / 确定性步进与存档 / Telemetry"]
    PLAYER["pppixel-player<br/>极薄桌面 winit 壳 + .dmg/.exe 独立发行目标"]
    CLI["pppixel-cli / pppixeld<br/>CLI JSON 协议 / asset bake·import / stage·ui·composite 无头捕获 / sim verify"]
    STUDIO["pppixel-studio<br/>轻量 2.5D 实时预览与调试台 / EditorState / Command Undo / 复用 ID 拾取"]

    BAKER --> CORE
    GFX --> CORE
    SCRIPT --> CORE
    RUNTIME --> CORE
    RUNTIME --> GFX
    RUNTIME --> SCRIPT
    PLAYER --> RUNTIME
    CLI --> RUNTIME
    CLI --> BAKER
    STUDIO --> RUNTIME
    STUDIO --> BAKER
```

依赖卫生约束：
* `pppixel-core` 零 `wgpu`、`winit`、`mlua`、`egui`、`taffy` 依赖，保持纯数据与确定性数学内核。
* `pppixel-player` 仅依赖 `pppixel-runtime` 与 `winit`（Release 构建关闭 `naga` WGSL 校验与 `pppixel-baker` 依赖）。
* 全工作区统一采用 `thiserror` 驱动的结构化 `EngineError`（稳定错误码 + 错误阶段 + 资产/行号上下文），禁止核心 API 返回裸 `Result<_, String>`。

---

### 2. 纯 2.5D 空间坐标系、`SubpixelPresent` 与 `ViewportTransform`

彻底废除 3D 轨道相机（`yaw_deg/pitch_deg/roll_deg`、`CameraMode::Ortho3D`、`vox_per_meter`），全引擎冻结单一 2.5D 空间心智模型：

* **逻辑世界坐标系**：右手法则地面平面 `(x, y)`（单位：逻辑像素或世界米，按 `ProjectConfig.pixels_per_meter` 固定换算，例如 `32 px/m`）+ 垂直逻辑高程 `z >= 0`（单位同上）。
* **固定 2.5D 斜正交投影（Top-Down Oblique）**：
  * 逻辑坐标 `(x, y, z)` 映射到虚拟像素舞台坐标：
    `screen_x = (x - cam_x) * ppu + stage_w * 0.5`
    `screen_y = ((y - cam_y) * foreshorten_y - z * height_scale_y) * ppu + stage_h * 0.5`
  * 默认 `foreshorten_y = 0.75`（可按项目在 `0.5..=1.0` 配置，如 `0.75` 对应典型 3/4 俯视 ARPG 透视压缩），所有场景实体、TileMap、阴影步进与水面反射共享同一投影常数。
* **`SubpixelPresent` 过扫描与零抖动对齐（已锁定 OQ1）**：
  * 逻辑相机坐标 `cam_px = (cam_x * ppu, cam_y * foreshorten_y * ppu)` 拆分为整数部分 `cam_snap = floor(cam_px)` 与小数残差 `cam_frac = cam_px - cam_snap`（范围 `[0.0, 1.0)`）。
  * 低分虚拟舞台尺寸为逻辑可视尺寸加 2 虚拟像素过扫描：`stage_tex = (W_vis + 2, H_vis + 2)`（默认 `W_vis × H_vis = 480×270` 或 `640×360`）。
  * Stage G-Buffer 内所有绘制严格按 `cam_snap` 吸附至整虚拟像素网格（彻底消除精灵移动与镜头跟随时边缘像素蠕动）。
  * Present Pass 按最大整数倍率 `S_stage = floor(min(win_w / W_vis, win_h / H_vis))` 近邻放大，在物理像素坐标上施加 `-round(cam_frac * S_stage)` 的亚像素平滑偏移并裁切到精确可视矩形 `stage_rect_phys`。
* **统一 `ViewportTransform` 中介者**：
  * 舞台世界坐标 `(x, y, z)` → 物理屏幕 UI 锚点：复用完全一致的 `cam_snap`、`cam_frac` 与 `S_stage`，确保头顶血条、Buff 图标与伤害飘字在 60Hz 镜头移动下与角色严格贴合、零 1 帧滞后。
  * 鼠标物理坐标 `(mx, my)` → 先由原生 UI 树命中检测消费；未消费时逆变换为舞台虚拟像素坐标 `(sx, sy)` 与地面平面世界坐标 `(wx, wy)`（供 ARPG 指向瞄准与像素级 ID 拾取）。

---

### 3. `pppixel-core` 四层拆分与 ARPG 玩法原语

将现有 2,592 行 `World` 上帝对象彻底按生命周期与职责拆分为四层，禁止字段跨层混用：

```rust
// 1. 只读句柄化编译期资产注册表（从 BakedRelief v1 / PPPAK v3 加载，绝不参与 Undo 克隆）
pub struct AssetRegistry {
    pub assets: SlotMap<AssetId, CompiledAsset25D>,
    pub tilesets: SlotMap<TileSetId, CompiledTileSet>,
    pub swatch_table: SceneSwatchTable,
    pub content_hashes: BTreeMap<AssetId, [u8; 32]>,
}

// 2. 纯持久化场景文档（Schema v4，强类型枚举，支持磁盘序列化与 ProjectStore 增量 Patch）
pub struct SceneDocument {
    pub schema_version: u32, // 必须 == 4；<= 3 立即返回 EngineError::UnsupportedSchemaVersion
    pub metadata: SceneMetadata,
    pub camera_config: Camera25DConfig,
    pub style_dna: StyleDnaV5,
    pub tilemap: MultiLayerTileMap,
    pub placements: BTreeMap<PlacementId, EntityPlacement>,
    pub lights: BTreeMap<LightId, PointLight25D>,
    pub water_zones: BTreeMap<WaterZoneId, WaterZone25D>,
    pub wind_config: WindFieldConfig,
}

// 3. 纯确定性仿真状态（所有跨帧 ARPG 状态唯一真相源；禁用 HashMap，全部使用确定性顺序结构）
pub struct SimWorld {
    pub sim_frame: u64,
    pub rng: DeterministicRng,
    pub entities: SlotMap<EntityId, SimEntity>,
    pub anim_states: SecondaryMap<EntityId, AnimFsmState>,
    pub combat_states: SecondaryMap<EntityId, CombatState>,
    pub tile_runtime: TileRuntimeDelta, // 动态开关门、破坏物、地面湿润度变化
    pub active_ripples: FixedRingBuffer<WaterRipple, 32>,
    pub field_kernels: Vec<FieldKernel25D>,
    pub hitstop_frames: u16,
    pub blackboard: BTreeMap<String, BlackboardValue>, // Luau 业务状态托管容器（背包/任务/冷却/AI）
    pub entity_props: SecondaryMap<EntityId, BTreeMap<String, BlackboardValue>>,
}

// 4. EditorState 完全移出 pppixel-core，仅存在于 pppixel-studio
```

核心 ARPG 原语契约：
* **2.5D 动画状态机（`AnimFsmState`）**：资产包含命名 `AnimClip`（`idle`/`run`/`dash`/`attack_1`..`die`）、4/8 朝向变体、每帧独立毫秒时长、每帧 `FrameEvent`（`EnableHitbox { shape, offset, damage_tag }`、`DisableHitbox`、`SetInvuln(bool)`、`SpawnVfx { id, socket }`、`EmitSignal(String)` 供未来音频/脚本响应）及 Paper-doll `SocketAttach` 挂点表（武器、盾牌、光环随当前帧偏移与层级自动跟随）。支持受击闪白（`hit_flash_frames`）与阵营/精英语义槽位重映射。
* **多图层区块 2.5D `TileMap`**：以 `16×16` 瓦片为 Chunk 管理，显式支持 5 个语义层：`Ground`（地表高程与物理行走属性）、`Decal`（路面/污渍/落叶）、`Body`（实心墙柱，写入 `Depth` 与物理碰撞）、`Overhang`（拱门/屋檐/树冠，自动归入 `canopy` 透视层）与 `CollisionMask`（数据驱动通行代价 `move_cost: u16`、障碍位掩码、水深标记，彻底清除 `nav.rs:29` 与 `physics.rs:232` 的硬编码 tile ID）。导航复用确定性 8 方向防切角 A*，支持动态障碍与按图块代价寻路。
* **输入与 `ActionMap`**：统一桌面 `InputFrame`（纳入确定性录制与 `sim verify` 重放）：键鼠离散按键 + 鼠标物理/舞台/世界坐标 + `gilrs` 手柄双摇杆（左摇杆移动、右摇杆瞄准、死区钳制）与按钮，映射到可配置的逻辑动作（`MoveVec`、`AimVec`、`PrimaryAttack`、`Dodge`、`Interact`、`UiConfirm`/`UiCancel`/`UiNav`）。
* **确定性状态哈希与本地存档**：`SimWorld::compute_state_hash()` 覆盖 `sim_frame`、`rng`、全部 `entities`（坐标、高程、朝向、生命/硬直）、`anim_states`、`combat_states`、`tile_runtime`、`active_ripples`、`blackboard` 与 `entity_props`。本地存档直接序列化 `SimWorld` 托管状态（JSON 调试格式 / 压缩二进制发行格式），读取后可逐帧复现。

---

### 4. `pppixel-baker`：确定性分级离线烘焙与 `SceneSwatchTable`

`pppixel-baker` 是纯 Rust 离线编译工具链（同时被 CLI 与 Studio 增量重载调用），严禁引入 Python/PyTorch/ONNX，确保相同输入跨 Windows/macOS/Linux 产出字节一致的 `content_sha256`：

#### 分级输入契约（Tier 0 / 1 / 2）
| 级别 | 输入文件 | 确定性编译逻辑 | 典型用途 |
| :--- | :--- | :--- | :--- |
| **Tier 0** | 单张透明 PNG（或网格精灵表） | 按 Alpha 轮廓执行距离场斜角派生 `height_u8` 与连续法线 `RG8`；自动提取底部中心脚点 Pivot 与紧致 AABB 碰撞盒。 | 快速原型、图标、简单道具、占位素材 |
| **Tier 1** | (A) `albedo.png` + 侧车图（`_height.png` / `_mat.png` / `_emissive.png` / `_canopy.png`）或 `layers/*.png` 多层浮雕栈；<br>(B) Aseprite `.ase`/`.aseprite`（约定图层名 `albedo`/`normal`/`height`/`emissive`/`canopy`/`hitbox` + 动画 Tag + 帧时长 + Slice 挂点）；<br>(C) Tiled (`.tmj`) / LDtk (`.ldtk`) 关卡地图 | 多层浮雕栈执行 **26 邻域连续法线烘焙**（参考 `Feed-the-Kraken/scripts/assets/bake.mjs:159`）；单高度图执行 Sobel+双边平滑连续法线；有 `canopy` 图层/掩码时强制输出 `body` 与 `canopy` 双子面片元数据。 | ARPG 角色多向动画、手工精修物件、Tiled/LDtk 关卡 |
| **Tier 2** | 轻量 **2.5D 浮雕蓝图 JSON**（底面脚印 `footprint`、高度带 `elevation_bands`、屋檐悬挑区 `canopy_mask`、锚点/碰撞体/光源挂点）+ 经外部预处理脚本**平光去阴影（de-lighting）**后的 AI 2D 贴图 | 先由蓝图导出正交高度与剪影引导图供外部 AI 工具生图；烘焙期以**蓝图高度场作为低频宏观法线与深度的唯一真相源**，对外部 AI 图仅执行确定性数学步骤：虚拟像素中心重采样对齐、动态范围钳制、硬 Alpha 阈值去黑边、极克制高频微浮雕叠加，以及自动拆分 `body` / `canopy` 双子面片。 | 高精度 2.5D 建筑、海岸码头、地标物件、大型分段 Boss |

#### `BakedRelief v1` 与场景级共享色表池 `SceneSwatchTable`（已锁定 OQ3）
* **资产表面编码**：
  * 每资产支持 `Indexed16`（表面为 `R16Uint` 全局槽位索引）或 `DirectRGBA8`（直接存真彩 `RGBA8` Albedo，附带独立 `mat_id` 与 `emissive` 字节）两种源格式，打包进分页 2D Texture Atlas（单页上限 `4096×4096`，避免旧版 `2048` 溢出）。
  * 配套表面通道：`normal_mat`（`RG8` 八面体连续法线 + `B8` 扩展材质 ID `0..255` + `A8` 自发光强度与风动/水面标志位）与 `height_local`（`R8Unorm` 局部相对高度 `0..255`，配合实例 `base_z: f32` 与 `height_scale: f32` 还原高精度世界高度）。
* **场景级共享色表池 `SceneSwatchTable`（上限 65,535 槽位）**：
  * 每条 Swatch 记录为固定 16 字节 GPU 结构体：`{ albedo_rgba8: [u8; 4], roughness: u8, metallic: u8, emissive_boost: u8, semantic_group: u8, specular_tint: [u8; 4], flags: u32 }`。
  * **打包/发布模式（`pppixel scene bake` / `build desktop`）**：汇总场景内全部 `Indexed16` 资产条目，在 OKLab 空间按可配置容差（如 `ΔE <= 0.008`）确定性去重并按 `semantic_group`（木、石、金属、植被、敌方护甲、水岸等）分块排序，重映射全部 `R16Uint` 纹理索引。运行时支持 1 帧批量修改指定 `semantic_group` 的染色/明度覆写，且 Geometry Pass 零每实例 `palette_offset` 开销。
  * **开发态热重载加速（Append-Only Arena）**：为规避单资产迭代触发整场景重索引的延迟，运行态/Studio 热重载模式将 `SceneSwatchTable` 设为追加式内存池（空槽用完或显式 `scene bake` 时才触发紧凑重排），单张 AI 资产或 Aseprite 修改重烘后仅增量上传该资产分页区域与新增 Swatch，热重载保持 `< 20ms`。
* **烘焙质量门禁（Quality Gates）**：
  * `AlphaFringeGate`：检测半透明边缘暗边/白边像素占比，超阈值报错并提示硬阈值修边参数。
  * `MixelAlignmentGate`：检测 Tier 2 重采样前的非整数像素块能量，超阈值警告像素密度不匹配。
  * `LightingVarianceGate`：检测去光照后固有色图阴影/高光对比度方差，防止自带重阴影的 AI 图直接入库造成双重打光变脏。
  * `VramBudgetGate`：汇总场景图集页数与显存占用，超项目预算即终止构建。
  * 所有门禁失败均输出机器可读 `EngineError` + 调试拼图（Albedo / Normal / Height / Canopy / Collider 叠加预览 PNG）供人类与 AI Agent 自愈。
* **`PPPAK v3` 归档与版本硬隔离**：
  * 头部魔数 `PPPK` + `version = 3` + `schema_version = 4` + `baker_version` + Zstd 压缩块索引表 + SHA-256 校验；加载 `PPPAK <= 2` 或 `Schema <= 3` 立即 Fail-Fast 返回 `EngineError::IncompatibleArchiveVersion`。

---

### 5. `pppixel-gfx` 模块化 2.5D Pass Graph 与原生 CJK UI

彻底废弃 4,069 行单体 `PixelRenderer`，按 Pass 拆分为 8 个独立子模块（每模块 300–700 行）：

```mermaid
flowchart LR
    P1["Pass 1: relief_gbuffer<br/>(Tile Ground/Body + 静态/动态实体 body<br/>写入统一 G-Buffer + WorldHeight R16F + Depth)"]
    P2["Pass 2: canopy_reveal<br/>(Overhang 瓦片 + 建筑 canopy 子面片<br/>主角遮挡区点阵半透 + 主角剪影轮廓)"]
    P3["Pass 3: lighting_25d<br/>(太阳光 + 2D 延迟叠加点光四边形<br/>8-16步高度场软阴影 + StyleDna 调色)"]
    P4["Pass 4: water_ssr<br/>(解析式波浪法线 + 泛化高度差 SSR 扫描<br/>+ 局部自发光辉光 Bloom)"]
    P5["Pass 5: gpu_particles_25d<br/>(桌面 Compute 模拟碰撞 2.5D 高度/掩码<br/>纯视觉装饰层，绝不回写 SimWorld)"]
    P6["Pass 6: stage_present<br/>(W+2×H+2 过扫描舞台整数倍近邻放大<br/>+ SubpixelPresent 物理亚像素偏移)"]
    P7["Pass 7: native_cjk_ui<br/>(taffy 整数物理布局 + 自研 wgpu 9-Slice<br/>+ fontdue/swash CJK LRU 图集 + Stage 锚定)"]

    P1 --> P2 --> P3 --> P4 --> P5 --> P6 --> P7
```

* **统一 2.5D G-Buffer 附件规范（尺寸 `(W_vis + 2) × (H_vis + 2)`）**：
  * `rt_albedo: Rgba8UnormSrgb` — Geometry Pass 统一输出最终固有色（`Indexed16` 当场查 `SceneSwatchTable` 与受击闪白覆写，`DirectRGBA8` 直通，消除 Resolve Pass 双管线分裂）。
  * `rt_normal_mat: Rgba8Unorm` — `RG` 为八面体编码连续世界法线，`B` 为材质 ID（查材质高光/粗糙度/可选光照步进量化参数），`A` 为自发光强度与标志位。
  * `rt_world_height: R16Float` — 片元写入 `base_z + height_u8 * height_scale` 精确世界高度（消除 8-bit 高度阶梯伪影，供全场景跨物件高度场阴影与多高程水面 SSR 共享）。
  * `rt_entity_id: R32Uint` — 32-bit 实体与部位 ID（高 8 bit 标记图层/部位，低 24 bit 存实体 ID，支持 1,600 万实体）。
  * `depth_tex: Depth32Float` — 片元按逻辑深度 `(y_world, world_height)` 映射写入精确 `@builtin(frag_depth)`；渲染前按 Chunk 视锥裁剪与 Y 粗排（front-to-back）抑制 Overdraw。
* **冠层透视（Pass 2 `canopy_reveal`）**：
  * 仅绘制 `Overhang` 瓦片与资产的 `canopy` 子面片。着色器接收主角屏幕坐标与半径，当主角位于 `canopy` 后方（比较主角深度与冠层深度）时，在圆形过渡区内采用 4×4 Bayer 点阵丢弃像素并触发主角纯色轮廓描边，既保留像素锐度又避免 ARPG 角色被屋檐/树冠遮盲。
* **2D 延迟多光源、高度场阴影与水面 SSR（Pass 3 & Pass 4）**：
  * 环境光与定向太阳光沿光照方向在 `rt_world_height` 上执行 8–16 步固定步长高度场光线步进产生软硬可控的 2.5D 投射阴影；局部点光/火把/法术光以 2D 光影响半径四边形做 Additive 延迟叠加，突破 4/16 盏点光硬顶。
  * 材质表支持可选 `posterize_steps`（0 = 连续光滑光照，3–6 = 硬朗像素色阶步进），使场景在 `Feed-the-Kraken` 写实光影与经典像素阶调间数据驱动可调。
  * 水体区域读取与 `pppixel-core/src/water.rs` 同源的解析式 4 波 Gerstner + 32 涟漪高度/法线扰动，按 `delta_h = world_height - water_z` 做垂直屏幕空间反射扫描（屏幕顶部边缘平滑衰减至天空/环境反射色，无硬裁切接缝），叠加局部自发光辉光。
* **非阻塞像素级 ID 拾取**：
  * 60Hz 游戏内悬停与点击**绝不每帧执行同步 `readPixels` GPU 停顿**：运行时维护基于 `SpatialHashGrid` 的 2.5D 包围盒粗筛 + CPU 侧查资产压缩位图 Alpha 掩码与 `height_u8` 深度比较，0 GPU Stall 且 100% 确定性；Studio 调试视图需要逐像素校验 G-Buffer 时，走按需异步 `1×1` Staging Buffer 读回。
* **原生分辨率 CJK 像素 UI（Pass 7，已锁定 OQ2）**：
  * 使用 `taffy` 计算 Flexbox / CSS Grid 布局并对所有矩形取整数物理像素；
  * 桌面发行包内置开源像素中文字体（默认捆绑 Fusion Pixel 12px/16px 等宽简体，支持项目配置替换），运行时通过 `fontdue`（或 `swash`）按需光栅化至 `R8Unorm` 2048×2048 LRU 动态字形图集（禁用亚像素抗锯齿，保持点阵锐利）；
  * 自研 `wgpu` UI Batcher 绘制 9-Slice 像素框、图标精灵、富文本着色与自动折行文本；UI 保留态（滚动偏移、鼠标悬停、手柄焦点路径、动画缓动）严格留在 `UiPresentationState`，仅向确定性 `InputFrame` 发送离散语义事件（如 `EquipItem(slot)`、`DialogueChoose(idx)`）。

---

### 6. `pppixel-script` 无状态 Luau 宿主架构

保留 `mlua` (`luau`, `vendored`) 的桌面性能与零构建热重载优势，同时彻底清除现有耦合与确定性漏洞：

* **抽象 `ScriptHost` Trait**：`pppixel-runtime`、`pppixel-cli`、`pppixel-studio` 仅依赖 `dyn ScriptHost`，隔离 `mlua` 具体类型。
* **无状态 Luau 逻辑契约（Stateless Luau Logic）**：
  * 强制规则：Luau 脚本只包含纯逻辑函数（`on_init`、`on_fixed_step`、`on_anim_event`、`on_hit`、`on_interact`、`on_ui_intent`），所有跨帧业务数据（角色属性、背包、Buff、冷却、任务旗标、Boss AI 状态机）必须通过 `ctx:bb_get/bb_set` 或 `ctx:prop_get/prop_set` 读写 `SimWorld` 托管的确定性 `BTreeMap` 黑板。
  * 自动化守卫：`sim verify --strict-stateless` 在仿真中段自动销毁并重建全新 Luau VM 重新加载脚本继续运行剩余帧，若最终 `sim_state_hash` 与不重建 VM 的对照运行不一致，直接报错暴露非法隐藏在 Lua upvalue 中的状态泄漏！
* **按需 Handle/Query 视图 + 领域 `CommandBuffer`**：
  * 废除 `build_world_snapshot_table` 每帧全量实体表拷贝；Luau 仅接收轻量的只读 `WorldView` userdata（按需调用 `world:get_pos(id)`、`world:query_circle(x, y, r)`、`world:raycast(...)`、`world:get_tile(tx, ty)`），修改统一写入领域分组命令缓冲（`EntityCmd` / `CombatCmd` / `EnvCmd` / `CameraCmd` / `UiCmd` / `SaveCmd`），在每帧固定阶段按确定性顺序提交至 `SimWorld`。
* **沙箱 `require` 与 Keep-Last-Good 热重载**：
  * 开放限定在项目 `scripts/` 目录内的确定性 `require("combat/hitbox")`，支持模块缓存与原子整组重载；
  * 新脚本先在临时沙箱 VM 完成语法编译、依赖解析与入口签名校验，全部通过后才原子替换活跃 VM；任何错误保留上一版可用 VM 继续运行，并将结构化错误信息持久化上报至 `tracing`、CLI 与 Studio HUD。

---

### 7. 可观测性、`ProjectStore`、分层无头捕获与轻量 2.5D Studio

* **结构化观测与预算遥测**：
  * 全工作区引入 `tracing` + `tracing-subscriber`（CLI `--json` 输出结构化事件流，Studio 写入内存 RingBuffer 面板），所有核心操作自动附带 `trace_id`、`asset_hash`、`scene_revision`、`sim_frame` 与 `error_code`。
  * 升级 `FrameStats` 为 `FrameTelemetry`：记录 7 个 Pass 各自 CPU/GPU 耗时（ms）、图集分页数与 VRAM 字节占用/预算占比、活跃 GPU 粒子数、Luau 单帧步进耗时（µs）与 Watchdog 余量、以及 `SceneSwatchTable` 槽位利用率。
* **统一 `ProjectStore` 事务层**：
  * `pppixeld` 与 `pppixel-studio` 共享同一 `ProjectStore`，彻底废除 `session.rs:671` 的 180ms 墙钟防重入窗口；改用**文件内容 SHA-256 + 单调递增 `scene_revision` + 原子写盘（tmp + rename）**识别内外部变更。
  * Studio Undo/Redo 废除 50 步 `World.clone()`，改为轻量 `SceneCommand` 增量逆操作栈，仅作用于 `SceneDocument` 与 `EditorState`。
* **CLI 协议与分层无头抓图**：
  * CLI 命令域全面 2.5D 化：`project` / `asset bake | import-aseprite | import-tiled | inspect` / `scene` / `render capture` / `sim verify` / `build desktop` / `daemon`。
  * 默认终端输出简洁人类可读摘要，`--json` 输出标准 `ApiEnvelope`；拆分退出码——可自动重试的并发 `revision` 冲突与不可重试的资产/门禁校验失败使用独立退出码。
  * `render capture` 支持 `--layer stage | ui | composite`、`--viewport WxH` 与 `--debug normal | height | canopy | id | lighting`，并在跨硬件比对中区分同后端精确 `pixel_sha256` 与跨后端 PSNR/SSIM 容差；逻辑确定性始终以 `sim_state_hash` 为唯一锚点。
* **轻量 2.5D Studio**：
  * 删除 3D 轨道 Gizmo 与 `.vox` 面板，收敛为 4 个核心视图：2.5D 实时舞台（支持 `final / normal / height / canopy / id / collider` 调试视图切换、复用引擎像素级 ID 拾取点选实体与微调锚点/碰撞体）、场景层级与属性检视器（单向发射 `SceneCommand`）、烘焙门禁与热重载日志面板、以及 `FrameTelemetry` 性能预算条。

## Alternatives Considered

### Alternative A：同时交付 Desktop + Web（替换 Luau 为纯 Rust VM 并降级 WebGL2 零 Compute）

*   **Pros**：支持浏览器直接打开试玩，扩大玩家分发渠道。
*   **Cons**：`mlua` (`luau` + `vendored` C++) 无法编译到 `wasm32-unknown-unknown`，必须重写整套脚本引擎并放弃 Luau `--!strict` 与热重载生态；同时需放弃 Compute 粒子、将 `wgpu`/输入/IO 全量异步化，并承担 `< 2.5MB` WASM 包体与 `< 192MB` 浏览器显存硬限制。
*   **Reason for Rejection**: Rejected by author: V1 聚焦桌面端单目标，保留 `mlua` Luau 与原生 `wgpu` Compute/完整显存特性，避免重构周期和复杂度在跨端兼容上失控。

### Alternative B：V1 同时建设 ARPG 与 Strategy 双品类完整底座

*   **Pros**：引擎首发即可宣称覆盖动作与策略两类游戏。
*   **Cons**：ARPG 强依赖 60Hz 亚像素手感、动画帧事件、屋檐穿行与手柄交互；Strategy 强依赖千级单位流场/ORCA 寻路、多单位框选、战争迷雾、战术暂停/4× 加速与宏观缩略图 LOD。双品类并行会导致 UI 复杂度、寻路内核与验证垂直切片互相拉扯。
*   **Reason for Rejection**: Rejected by author: 首期聚焦打穿 1 个高精度桌面 ARPG 垂直切片，底层保持数据驱动以便后续扩展策略原语。

### Alternative C：在纯 Rust 烘焙器内实现“单张 AI 2D PNG 全自动推导分层/法线/碰撞”黑盒 CV

*   **Pros**：理想状态下美术只需丢进一张 AI 2D 图即可出资产，表面门槛最低。
*   **Cons**：单张无约束 RGB 图自带烘焙光影且缺失真实深度，信息论上无法区分深色涂装与几何凹槽；若硬编码启发式阈值（如 `Feed-the-Kraken/scripts/assets/lanternwake.mjs`）则换图即崩，若内嵌 Python/PyTorch/ONNX 推理则破坏纯 Rust 确定性构建与跨平台分发。
*   **Reason for Rejection**: Rejected by author: 改用确定性分级输入契约（Tier 0/1/2），把 AI 生图与平光去阴影留在外部可替换预处理脚本，确保烘焙确定性、可控精度与可读失败诊断。

### Alternative D：保留旧 3D 体素 Schema v1–v3 兼容并在现有 `PixelRenderer` 上增量叠加 2.5D

*   **Pros**：旧版 3D 体素演示场景无需重写即可继续运行。
*   **Cons**：`World`（2,592 行）与 `PixelRenderer`（4,069 行）已与 3D 轨道相机、6 轴向法线、3D `VoxelGiPass` 和 `.vox` 管线深度耦合，保留兼容意味着长期维护双套 G-Buffer、双套相机与双套资产 Schema。
*   **Reason for Rejection**: Rejected by author: 明确放弃旧 3D 兼容，一次性清除体素历史债并通过 `v0.2-voxel-archive` Tag 保留独立回滚基线。

### Alternative E：直接照搬 `Feed-the-Kraken` 的 255 槽位压缩表 + 8-bit ID + 每物件 32 层切片堆叠

*   **Pros**：纹理体积极小，已有验证过的 WebGL2 着色器参考。
*   **Cons**：255 色槽位上限在丰富 AI 原画上极易触发 `'Backdrop palette overflow'`；8-bit ID 上限 255 实体且 32 层切片在含数百物件的可移动 ARPG 大地图上会产生严重的 Alpha-Test Overdraw。
*   **Reason for Rejection**: Rejected by author: 改为单面片深度浮雕为主（带挑檐建筑拆 `body/canopy` 双子面片）+ 65,535 槽 `SceneSwatchTable` / `DirectRGBA8` + `R32Uint` ID，消除容量与 Overdraw 瓶颈。

### Alternative F：设计权衡中否决的局部子方案（`OQ1`–`OQ3`）

*   **严格虚拟像素相机吸附（`StrictVirtualPixel`）**：
    *   **Pros**：无过扫描边缘裁切，像素与物理网格 1:1 绝对锁定。
    *   **Cons**：慢速行走或镜头缓动时存在 1 虚拟像素（1080p 下约 4 物理像素）离散阶跃感。
    *   **Reason for Rejection**: Rejected by author: 选用 `SubpixelPresent`（舞台内部虚拟像素吸附 + Present 物理亚像素平滑偏移），兼顾无像素蠕动与 ARPG 60Hz 丝滑镜头跟随。
*   **纯手写轻量 UI 布局 / 在 Player 内嵌入 `egui`**：
    *   **Pros**：前者零外部依赖，后者开发复杂表格最快。
    *   **Cons**：纯手写布局在 ARPG 多列背包/装备词条网格下维护成本高；Player 内嵌 `egui` 增大发行包体且难以严格保证物理像素锐利对齐与手柄焦点路由。
    *   **Reason for Rejection**: Rejected by author: 选用纯 Rust `taffy` 负责 Flexbox/Grid 整数物理像素布局 + 自研 `wgpu` 像素渲染与 `fontdue/swash` CJK 字形 LRU 图集。
*   **每资产独立局部调色板表（Per-Asset Local Table）**：
    *   **Pros**：资产与场景完全解耦，零重索引成本。
    *   **Cons**：Geometry Pass 需按实例传 `palette_offset`，无法在运行时 1 帧通过单一共享表完成全场景语义分组批量换色。
    *   **Reason for Rejection**: Rejected by author: 选用场景级共享色表池 `SceneSwatchTable`（发布期全场景 OKLab 去重合并 + 开发期追加式 Arena 规避单资产热重载抖动）。

--------------------------------------------------------------------------------

## Non-Functional Requirements

### 性能与帧预算（桌面端 60Hz ARPG 基线）
*   **帧率与 CPU 预算**：在主流独立/集成桌面 GPU（1080p/1440p 窗口，虚拟舞台 `480×270` 或 `640×360`）上稳定 60 fps（单帧总耗时 `<= 16.6ms`）；其中固定步长仿真 + Luau 脚本步进总耗时 `<= 2.5ms/frame`（Watchdog 硬熔断阈值 `8ms` 防止死循环卡死主线程），CPU 空间索引 ID 拾取单次查询 `<= 0.1ms`（零每帧同步 GPU `readPixels` 停顿）。
*   **热重载响应**：开发态修改单个 Luau 脚本文件热重载完成时间 `<= 20ms`；修改单个 Tier 1/2 资产并通过 `SceneSwatchTable` Append-Only Arena 增量上传完成时间 `<= 100ms`。
*   **显存与归档预算**：单页纹理图集硬上限 `4096×4096`；默认单场景 VRAM 预算上限 `512 MiB`（`VramBudgetGate` 与 `FrameTelemetry` 超过 85% 触发告警，超过 100% 在打包期报错）；`PPPAK v3` 采用 Zstd 压缩，确保独立桌面发行包资源体积可控。

### 确定性与数据完整性
*   **仿真确定性**：`SimWorld` 内严禁使用无序 `HashMap`/`HashSet` 迭代顺序影响仿真；同一套初始场景 + 确定性 `InputFrame` 序列在同平台重复运行 120 帧后 `sim_state_hash` 必须 100% 字节一致；`sim verify --strict-stateless`（中段重建 Luau VM）必须产出与连续运行完全一致的 `sim_state_hash`。
*   **装饰层物理隔离**：Pass 5 桌面 GPU Compute 粒子仅读取 G-Buffer/高度掩码进行视觉碰撞，禁止任何路径向 `SimWorld` 回写数据。
*   **原子写盘与崩溃保护**：`ProjectStore` 全部写盘操作走“写入同目录临时文件 → fsync → 原子 rename”，防止断电或并发读写损坏场景 JSON；所有热重载执行“校验通过再切换（Keep-Last-Good）”。

### 安全与沙箱边界
*   **路径穿越防护**：`pppixel-baker`、`ProjectStore`、`PPPAK v3` 解包器及 Luau 沙箱 `require` 均强制通过 `safe_resolve_in_project` 校验规范化路径，拒绝访问项目根目录之外的文件或符号链接逃逸。
*   **Luau 沙箱隔离**：禁用 `io`、`os.execute`、`package.loadlib` 与裸文件系统 API；仅暴露只读 `WorldView`、`CommandBuffer` 与项目内 `scripts/` 沙箱 `require`。

### 发布与回滚安全（Rollout & Rollback）
*   **不可变回滚基线**：在 Gate 1 删除任何旧 3D 代码前，必须在当前最后一个绿灯提交打不可变 Git Tag `v0.2-voxel-archive` 并推送远端；任何紧急需求均可直接检出该 Tag 构建历史 3D 版本。
*   **版本硬隔离（Fail-Fast）**：`Schema v4`、`BakedRelief v1`、`PPPAK v3` 均显式写入格式版本号与 `baker_version`；加载任意 `Schema <= 3` 或 `PPPAK <= 2` 文件时立即返回 `EngineError::UnsupportedSchemaVersion` / `EngineError::IncompatibleArchiveVersion`，拒绝静默按默认值吞没字段。

--------------------------------------------------------------------------------

### Additional Resources

*   上游头脑风暴与 7 视角 Goldfish 审计结论：`concepts_brief.md`
*   历史引擎设计理念参考：`DESIGN_PHILOSOPHY.md`
*   既有 V3/V4 架构演进记录：`docs/designs/v3_pure_rust_implementation_plan.md`、`docs/designs/v4_living_world_architecture.md`
*   视觉与离线烘焙基准参考：`/data00/home/dingyuhang.pqdn/Feed-the-Kraken/scripts/assets/bake.mjs`、`/data00/home/dingyuhang.pqdn/Feed-the-Kraken/packages/engine/src/pixelShaders.js`

### Future Improvements

*   **跨端 Web / WASM 支持（V2）**：若未来需要浏览器分发，可在保留 `ScriptHost` Trait 与 `pppixel-runtime` 无 IO 边界的前提下，替换/新增纯 Rust `wasm32` 脚本后端并补齐 WebGL2 零 Compute 降级 Pass。
*   **策略类（Strategy）原语包（V2）**：在当前数据驱动 `MultiLayerTileMap` 与 `SimWorld` 基础上，按需扩展流场/ORCA 集群寻路、战争迷雾遮罩、多单位框选、双时钟（战术暂停/多倍速）与宏观 `overview` 双级烘焙 LOD。
*   **桌面音频后端（V2）**：对接 V1 已预留的 `AnimFrameEvent::EmitSignal` 与脚本事件槽位，接入 `kira`/`cpal` 音频混音与空间音效播放。
*   **高阶 2.5D 全局光照（V2）**：在当前高度场软阴影与延迟点光基础上，评估引入 2D Radiance Cascades 作为可选桌面高画质档位。

--------------------------------------------------------------------------------

## Detailed Implementation Plan

本实施计划按 **Gate 0 → Gate 1 → Gate 2 → Gate 3** 四个顺序门禁推进；每个门禁结束前必须通过对应编译、单测、无头验收与遥测门禁，方能进入下一阶段。

### Phase / Gate 0：归档基线与 Workspace 契约冻结

#### 1. Git 归档基线（前置运维步骤，无代码改动）
*   **操作**：在当前 V4 绿灯主线提交上创建并推送不可变 Tag `v0.2-voxel-archive`，留存 3D 体素时代的完整回滚基线。

#### 2. `Cargo.toml`（Modify）
*   **Type / Scope**: Workspace 配置
*   **Proposed Changes**:
    *   从 `workspace.members` 中移除 `crates/pppixel-vox-compiler`，新增 `crates/pppixel-baker` 与 `crates/pppixel-runtime`。
    *   在 `workspace.dependencies` 统一锁定新增核心依赖：`slotmap`、`thiserror`、`tracing`、`tracing-subscriber`、`zstd`、`taffy`、`fontdue`、`gilrs`、`asefile`；将 `naga` 保留为 `pppixel-gfx` 的可选 `shader-validation` feature（仅 CLI/Studio/测试默认开启，Player Release 关闭）。

---

### Phase / Gate 1：去 3D 骨架、`pppixel-core` 四层拆分与 `pppixel-baker` 确定性分级烘焙

#### 3. 删除旧 3D 体素与无消费死代码（Delete）
*   `crates/pppixel-vox-compiler/`（整个目录，共 8 个文件：`Cargo.toml`、`src/{lib,assemble,build,carve,project,register,relief}.rs`）— 彻底移除 3D 体素雕刻/投影编译器。
*   `crates/pppixel-core/src/vox.rs` — 移除 MagicaVoxel 解析器与 `VoxelModel`。
*   `crates/pppixel-core/src/audio_story.rs` — 移除无任何运行时消费代码的音频与剧情空壳结构体（V1 音频延后，待 V2 按真实后端重建）。
*   `crates/pppixel-cli/src/vox_api.rs` — 移除 `vox build/from-views/assemble/project/inspect` 旧命令族。
*   `skills/pppixel-vox-craft/SKILL.md` — 废弃 3D 体素雕刻 Skill，由新 2.5D 资产烘焙 Skill 替代。

#### 4. `crates/pppixel-core/`（Modify + Create，单文件软上限 500–800 行）
*   **`crates/pppixel-core/Cargo.toml`（Modify）**：新增 `slotmap`、`thiserror`、`tracing`；保持零 `wgpu`/`winit`/`mlua`/`egui`/`taffy` 依赖。
*   **`crates/pppixel-core/src/error.rs`（Create）**：定义全局结构化 `EngineError` 枚举（稳定错误码、阶段标签、资产路径/行号/版本号上下文），包含 `UnsupportedSchemaVersion` 与 `IncompatibleArchiveVersion` Fail-Fast 变体。
*   **`crates/pppixel-core/src/spatial.rs`（Create）**：定义 2.5D 逻辑坐标系 `(x, y, z)`、固定斜正交投影 `Camera25DConfig`、`SubpixelPresent` 过扫描分解（`cam_snap`/`cam_frac`）与单一 `ViewportTransform`（Stage↔UI 坐标锚定与鼠标物理→舞台→世界逆变换）。
*   **`crates/pppixel-core/src/asset.rs`（Create）**：定义 `AssetRegistry`、`CompiledAsset25D`（`Indexed16`/`DirectRGBA8`、`body/canopy` 双子面片元数据、`height_u8` + `base_z`/`height_scale`、压缩 Alpha 拾取掩码）、`SceneSwatchTable`（上限 65,535 槽、16B Swatch 结构体、语义分组标签）与 `BakedRelief v1` 二进制/清单元数据。
*   **`crates/pppixel-core/src/anim.rs`（Create）**：替换旧 `sprite.rs` 的 `<=128px` 扁平数组，实现 `AnimClip`、变长帧率、4/8 朝向、`AnimFrameEvent`（`EnableHitbox`/`DisableHitbox`/`SetInvuln`/`SpawnVfx`/`EmitSignal`）、Paper-doll `SocketAttach` 与 `AnimFsmState`。
*   **`crates/pppixel-core/src/tilemap.rs`（Create）**：实现 `16×16` 分块多图层 2.5D `MultiLayerTileMap`（`Ground`/`Decal`/`Body`/`Overhang`/`CollisionMask`）、Auto-Tile 位掩码规则与数据驱动瓦片通行代价表。
*   **`crates/pppixel-core/src/scene.rs`（Create）**：定义 `SceneDocument`（`CURRENT_SCHEMA_VERSION = 4`，强类型枚举，彻底清除 `String` 物理/碰撞字段、3D 旋转字段与 v1–v3 迁移逻辑），加载 `schema_version <= 3` 立即返回 `EngineError::UnsupportedSchemaVersion`。
*   **`crates/pppixel-core/src/sim.rs`（Create）**：定义纯确定性 `SimWorld`（`SlotMap`/`SecondaryMap`/`BTreeMap` 黑板与 `entity_props`、禁用无序 `HashMap`）、`CombatState`、`InputFrame`、`ActionMap` 及全量覆盖的 `SimWorld::compute_state_hash()`。
*   **`crates/pppixel-core/src/lib.rs`（Modify）**：从 2,592 行上帝文件瘦身为干净的模块导出层（`< 150` 行），移除 `World`、`VoxelPrefab`、`CameraMode::Ortho3D` 与内置 3D 演示模板。
*   **`crates/pppixel-core/src/{physics,nav,field,water,style,project,particle}.rs`（Modify）**：
    *   `physics.rs` / `nav.rs`：移除 3D 四元数与硬编码 tile ID，接入 `MultiLayerTileMap` 通行代价与动态障碍，补充 CPU 2.5D 像素级 ID 拾取查询（空间哈希粗筛 + 压缩 Alpha/`height_u8` 精筛）。
    *   `field.rs` / `water.rs`：去除 3D `Quat` 依赖，保留确定性行波风场与 4 波 Gerstner + 32 涟漪解析式方程供 CPU 与 WGSL 共享。
    *   `style.rs`：移除 `ScaleConfig.vox_per_meter` 与 `VoxelGiConfig`，升级为 `StyleDnaV5`（保留 OKLab 量化与昼夜/色温调色分级、材质 `posterize_steps` 配置，移除 2 bit 材质硬顶）。
    *   `project.rs`：保留 `sha256_hex` 与 `safe_resolve_in_project`，将 `VoxMeta` 替换为 `AssetManifestV5`；`sprite.rs` 收敛为兼容导出或由 `anim.rs` + `asset.rs` 替代并删除冗余文件。

#### 5. `crates/pppixel-baker/`（Create）
*   **`crates/pppixel-baker/Cargo.toml`（Create）**：依赖 `pppixel-core`、`image`、`asefile`、`serde`/`serde_json`、`zstd`、`tracing`、`thiserror`。
*   **`crates/pppixel-baker/src/lib.rs`（Create）**：烘焙管线编排入口、`BakerConfig` 与确定性 `content_sha256` 计算。
*   **`crates/pppixel-baker/src/tier0_png.rs`（Create）**：单张透明 PNG/精灵表确定性距离场斜角高度、连续 `RG8` 八面体法线、自动脚点 Pivot 与 AABB 碰撞盒生成。
*   **`crates/pppixel-baker/src/tier1_import.rs`（Create）**：侧车图（`_height/_mat/_emissive/_canopy`）、`layers/*.png` 26 邻域连续法线烘焙、Aseprite `.ase`/`.aseprite` 多图层与动画 Tag/帧时长/Slice 导入、Tiled (`.tmj`) 与 LDtk (`.ldtk`) 多图层地图导入。
*   **`crates/pppixel-baker/src/tier2_blueprint.rs`（Create）**：2.5D 浮雕蓝图 JSON 解析、正交高度/剪影引导图导出、外部去光照 AI 2D 图虚拟像素中心重采样、动态范围钳制、硬 Alpha 去黑边、高频微浮雕融合与强制 `body/canopy` 双子面片拆分。
*   **`crates/pppixel-baker/src/swatch_pool.rs`（Create）**：`SceneSwatchTable` 构建器（发布期全场景 OKLab 去重与按 `semantic_group` 排序重映射；开发期追加式 Arena 增量分配器）。
*   **`crates/pppixel-baker/src/atlas.rs`（Create）**：分页 2D Texture Atlas 打包器（单页上限 `4096×4096`，同步打包 `Indexed16`/`DirectRGBA8`、`normal_mat`、`height_local` 与压缩 Alpha 拾取掩码）。
*   **`crates/pppixel-baker/src/gates.rs`（Create）**：实现 `AlphaFringeGate`、`MixelAlignmentGate`、`LightingVarianceGate`、`VramBudgetGate` 与 Albedo/Normal/Height/Canopy/Collider 诊断拼图 PNG 导出。
*   **`crates/pppixel-baker/src/pak.rs`（Create）**：`PPPAK v3`（Zstd 压缩 + SHA-256 块校验 + 路径穿越防护）打包与读取器，拒绝 `PPPAK <= 2`。
*   **`crates/pppixel-baker/tests/baker_determinism.rs`（Create）**：验证 Tier 0/1/2 跨次字节一致哈希、门禁拦阻、Aseprite/Tiled 导入、`body/canopy` 拆分与旧版 Fail-Fast；同时产出 **Gate 1 强制视觉前置验收资产（AI 烘焙建筑 + Aseprite 角色）**。

---

### Phase / Gate 2：模块化 `pppixel-gfx` 2.5D 渲染管线与原生 CJK UI

#### 6. 删除旧 3D 渲染与旧低分 UI 文件（Delete）
*   `crates/pppixel-gfx/src/{voxel_gi.rs, voxel_gi.wgsl, greedy.rs, face_atlas.rs, shaders.wgsl, pixel_resolve.wgsl, pixel_ui.rs, pixel_ui.wgsl}` — 彻底移除 3D 体素 GI、6 向法线体素 G-Buffer 与仅含 16 汉字的低分 UI。

#### 7. `crates/pppixel-gfx/`（Modify + Create，按 Pass 模块化拆分）
*   **`crates/pppixel-gfx/Cargo.toml`（Modify）**：新增 `taffy`、`fontdue`、`tracing`、`thiserror`；将 `naga` 置入可选 `shader-validation` feature；打包内置开源像素中文字体（如 `assets/fonts/fusion-pixel-12px-zh_hans.ttf`）。
*   **`crates/pppixel-gfx/src/lib.rs`（Modify）**：重构为精简渲染器入口 `Renderer25D`（`< 500` 行），编排 Pass 1–7、管理 `FrameTelemetry`（Pass GPU/CPU 耗时与 VRAM 统计）与分层无头回读（`capture_stage` / `capture_ui` / `capture_composite`）。
*   **`crates/pppixel-gfx/src/gbuffer.rs`（Create）**：创建 `(W_vis + 2) × (H_vis + 2)` 过扫描 G-Buffer 附件（`rt_albedo`、`rt_normal_mat`、`rt_world_height: R16Float`、`rt_entity_id: R32Uint`、`depth_tex: Depth32Float`）与调试视图导出。
*   **`crates/pppixel-gfx/src/atlas_gpu.rs`（Create）**：GPU 分页图集纹理数组与 `SceneSwatchTable` Storage Buffer（含开发态增量区间更新与语义分组染色覆写）。
*   **`crates/pppixel-gfx/src/pass_relief.rs` + `shaders/relief_gbuffer.wgsl`（Create）**：Pass 1 — Chunk 视锥裁剪 + Y 粗排合批绘制 TileMap `Ground/Body` 与实体 `body` 子面片；`Indexed16` 查表与 `DirectRGBA8` 直通统一输出 `RGBA8` Albedo，写入 `R16Float` 世界高度与 `@builtin(frag_depth)`。
*   **`crates/pppixel-gfx/src/pass_canopy.rs` + `shaders/canopy_reveal.wgsl`（Create）**：Pass 2 — 绘制 `Overhang` 与 `canopy` 子面片；主角遮挡半径内 4×4 Bayer 点阵半透与主角纯色轮廓剪影。
*   **`crates/pppixel-gfx/src/pass_lighting.rs` + `shaders/lighting_25d.wgsl`（Create）**：Pass 3 — 定向光 8–16 步高度场阴影光线步进、2D 延迟叠加多点光四边形（>16 盏）、可选材质 `posterize_steps` 色阶量化与 `StyleDnaV5` 昼夜调色。
*   **`crates/pppixel-gfx/src/pass_water_ssr.rs` + `shaders/water_ssr.wgsl`（Create）**：Pass 4 — 解析式 Gerstner/涟漪波浪法线、基于 `world_height - water_z` 的屏幕空间反射扫描（含视口顶部边缘衰减）与局部自发光辉光 Bloom。
*   **`crates/pppixel-gfx/src/gpu_particles.rs` + `particles_sim.wgsl` + `particles_render.wgsl`（Modify）**：Pass 5 — 移除 3D `voxel_gi_occ` 绑定，改为采样 2.5D 世界高度与碰撞掩码；声明为纯装饰视觉层，严禁回写 `SimWorld`。
*   **`crates/pppixel-gfx/src/pass_present.rs` + `shaders/stage_present.wgsl`（Create）**：Pass 6 — `SubpixelPresent` 过扫描整数倍近邻放大与物理像素级小数残差平移裁切。
*   **`crates/pppixel-gfx/src/native_ui/`（Create：`mod.rs`、`layout.rs`、`font_atlas.rs`、`batcher.rs`、`ui_native.wgsl`）**：Pass 7 — 接入 `taffy` Flexbox/Grid 整数物理像素布局、内置开源像素 CJK 字体 + `fontdue` `R8Unorm` 2048² LRU 动态字形图集（禁用亚像素抗锯齿）、9-Slice/图标/富文本/折行绘制、Stage↔UI 锚定及 Presentation 层焦点/滚动保留态。
*   **`crates/pppixel-gfx/src/picking.rs`（Create）**：调试视图按需异步 `1×1` GPU `rt_entity_id` Staging 回读（常规 60Hz 交互走 `pppixel-core` CPU 空间索引拾取）。
*   **`crates/pppixel-gfx/tests/render_passes_25d.rs`（Create）**：无头 GPU 验证 G-Buffer 高度精度、屋檐冠层半透、>16 点光、水面 SSR、`SubpixelPresent` 偏移、原生 CJK 常见字零缺失方框及 Gate 1+2 “AI 建筑 + Aseprite 角色”同屏重打光验收。

---

### Phase / Gate 3：无状态 Luau、`pppixel-runtime`、CLI/Studio 轻量化与 ARPG 垂直切片

#### 8. `crates/pppixel-script/`（Modify + Create）
*   **`crates/pppixel-script/Cargo.toml`（Modify）**：保留 `mlua` (`luau`, `vendored`, `serialize`)，新增 `thiserror`、`tracing`。
*   **`crates/pppixel-script/src/host.rs`（Create）**：定义与实现解耦的 `ScriptHost` Trait、领域分组 `CommandBuffer`（`EntityCmd`/`CombatCmd`/`EnvCmd`/`CameraCmd`/`UiCmd`/`SaveCmd`）与 `ScriptReloadReport`。
*   **`crates/pppixel-script/src/luau_vm.rs`（Create）**：重构原 1,650 行 `lib.rs`，实现只读按需 `WorldView` userdata（废除 `build_world_snapshot_table`）、`SimWorld` 黑板 `bb_get/bb_set` 绑定、项目 `scripts/` 沙箱 `require`、8ms Watchdog 熔断、Keep-Last-Good 原子重载与 `--strict-stateless` VM 重建验证接口。
*   **`crates/pppixel-script/src/lib.rs`（Modify）**：收敛为公开导出与集成测试入口，验证无状态检测、沙箱路径拒止与故障保底重载。

#### 9. `crates/pppixel-runtime/`（Create）
*   **`crates/pppixel-runtime/Cargo.toml`（Create）**：依赖 `pppixel-core`、`pppixel-gfx`、`pppixel-script`、`gilrs`、`tracing`、`thiserror`（不依赖 `winit` 与 `egui`）。
*   **`crates/pppixel-runtime/src/store.rs`（Create）**：实现供 `pppixeld` 与 `pppixel-studio` 共用的 `ProjectStore`（文件内容 SHA-256 + 单调 `scene_revision` + 临时文件原子 rename 写盘，废除 180ms 定时抑制）。
*   **`crates/pppixel-runtime/src/input.rs`（Create）**：整合键鼠事件、鼠标 `ViewportTransform` 世界坐标反投影、`gilrs` 手柄双摇杆/按键轮询与 `ActionMap` 映射，生成确定性 `InputFrame`。
*   **`crates/pppixel-runtime/src/engine.rs`（Create）**：桌面主循环驱动（固定 60Hz 仿真步进、Hitstop、Luau 步进、GPU 渲染提交、UI 保留态路由与 `UiIntent` 采集、本地确定性存档/读档、`FrameTelemetry` 汇总）。
*   **`crates/pppixel-runtime/src/lib.rs`（Create）**：对外导出与确定性 120 帧回放测试。

#### 10. `crates/pppixel-player/`（Modify）
*   **`crates/pppixel-player/Cargo.toml`（Modify）**：收敛为极薄桌面壳，依赖 `pppixel-runtime`、`winit`、`tracing-subscriber`（关闭 `naga` 校验 feature）。
*   **`crates/pppixel-player/src/{lib.rs, window.rs, main.rs}`（Modify）**：移除旧 `PPPAK v1/v2` 逻辑（改调 `pppixel-baker::pak` 的 v3 读取器或 `pppixel-runtime` VFS）、移除 `mouse_x = 0.0` 硬编码与失败置 `script_runtime = None` 缺陷，改为转发窗口/输入/渲染事件至 `pppixel-runtime`。

#### 11. `crates/pppixel-cli/`（Modify）
*   **`crates/pppixel-cli/Cargo.toml`（Modify）**：移除 `pppixel-vox-compiler`，新增 `pppixel-baker`、`pppixel-runtime`、`tracing-subscriber`。
*   **`crates/pppixel-cli/src/protocol.rs`（Modify）**：拆分退出码——可重试并发 `revision` 冲突与不可重试资产/门禁失败分立独立退出码；默认终端输出人类可读摘要，`--json` 输出标准 `ApiEnvelope`。
*   **`crates/pppixel-cli/src/{main.rs, agent_api.rs}`（Modify）**：替换旧 3D 命令为 2.5D 命令域：`project` / `asset bake | import-aseprite | import-tiled | inspect` / `scene` / `render capture` / `sim verify [--strict-stateless]` / `build desktop` / `daemon`。
*   **`crates/pppixel-cli/src/headless.rs`（Modify）**：移除 3D `Turntable`/`Guide` 模式；支持 `--layer stage | ui | composite`、`--viewport WxH`、`--debug normal | height | canopy | id | lighting`，输出含 `FrameTelemetry` 与同后端 `pixel_sha256` / 跨后端 SSIM 的结构化报告。
*   **`crates/pppixel-cli/src/{daemon.rs, bin/pppixeld.rs}`（Modify）**：接入统一 `ProjectStore`，保留常驻 GPU 预热并将错误结构化上报（禁止静默返回 `"unavailable"`）。
*   **`crates/pppixel-cli/tests/`（Delete 旧体素测试 + Create 新 E2E）**：删除或归档依赖旧 3D V3/V4 Schema 的 `phase3_e2e.rs`、`phase4_e2e.rs`、`v4_living_world_e2e.rs`；新增 `tests/v5_arpg_e2e.rs` 覆盖 CUJ 1–4。

#### 12. `crates/pppixel-studio/`（Modify — 轻量化 2.5D 改造）
*   **`crates/pppixel-studio/Cargo.toml`（Modify）**：移除 `pppixel-vox-compiler`，接入 `pppixel-baker`、`pppixel-runtime`、`tracing`。
*   **`crates/pppixel-studio/src/{session.rs, hot_reload.rs, export.rs, app.rs}`（Modify）**：
    *   `session.rs`：移入 `EditorState`，接入统一 `ProjectStore`（消除与 `pppixeld` 的双轨缓存漂移与 180ms 防重入），将 50 步 `World.clone()` Undo 替换为增量 `SceneCommand` 逆操作栈；移除 3D 射线拾取代码，直接调用引擎像素级 ID 拾取。
    *   `hot_reload.rs`：将 `notify` 事件与 `ProjectStore` SHA-256 比对结合，错误结构化记录至 RingBuffer（禁止 `.ok()` 静默丢弃），支持 Tier 1/2 资产与 Luau 脚本 Keep-Last-Good 热重载。
    *   `export.rs`：对接 `pppixel-baker` 生成含 `PPPAK v3` 与内置 CJK 字体的独立桌面应用包。
*   **`crates/pppixel-studio/src/ui/{state,viewport,hierarchy,inspector,overlays,bottom_dock,topbar,theme,widgets}.rs`（Modify）**：移除 3D 轨道 Gizmo 与 `.vox` 过滤器，精简为 2.5D 视口（含 `final/normal/height/canopy/id/collider` 调试切换、锚点/碰撞体编辑）、单向 `SceneCommand` 检视器、烘焙门禁日志与 `FrameTelemetry` 预算条。
*   **`crates/pppixel-studio/tests/phase5_e2e.rs`（Modify）**：更新为测试 2.5D 场景加载、Command Undo、SHA-256 Keep-Last-Good 热重载与桌面导出。

#### 13. 旗舰 ARPG 垂直切片、脚本模板、文档与 CI/打包配置（Create + Modify）
*   **`templates/arpg_harbor_slice/`（Create）**：完整桌面 ARPG 垂直切片工程——含 Tier 2 蓝图 + AI 海岸酒馆（带挑檐 `body/canopy` 与水岸 SSR）、Tiled 多图层地图、Tier 1 Aseprite 4/8 向主角与敌人动画、模块化 Luau 战斗脚本（`scripts/main.luau`、`scripts/combat/hitbox.luau`、`scripts/ui/hud.luau`）及原生中文对话/装备面板。
*   **`scripts/lib/sequencer.luau`（Modify）**：适配新无状态 `WorldView` + `CommandBuffer` + 黑板 API。
*   **`skills/pppixel-asset-baker/SKILL.md`（Create）**、**`skills/pppixel-scene-director/SKILL.md`（Modify）**、**`skills/pppixel-style-dna/SKILL.md`（Modify）**：同步更新为 V5 2.5D CLI 动词与分级烘焙工作流。
*   **`DESIGN_PHILOSOPHY.md`、`README.md`、`README_ZH.md`（Modify）**：重写为纯 2D/2.5D 桌面 ARPG 架构说明、分级烘焙契约与新版示例渲染图（替换 `docs/images/*.png` 中旧体素截图）。
*   **`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`packaging/windows/pppixel.iss`（Modify）**：CI 增加 `v5_arpg_e2e` 与 `sim verify --strict-stateless` 门禁；Release 打包同步更新为 V5 桌面 `.dmg` 与 `.exe` 产物（内置像素 CJK 字体与 `PPPAK v3` 运行时）。

---

### Verification Plan

*   **编译与静态检查（每个 Gate 必过）**：
    *   `RUSTFLAGS="-D warnings" cargo check --workspace --all-targets`
    *   `cargo clippy --workspace --all-targets -- -D warnings`
    *   验证 `pppixel-player` Release 依赖树不含 `naga`、`egui`、`pppixel-vox-compiler` 与 `pppixel-baker`（`cargo tree -p pppixel-player --no-default-features`）。
*   **单元测试与确定性校验**：
    *   `cargo test --workspace`：覆盖 `pppixel-core` 投影/拾取/A*/哈希、`pppixel-baker` Tier 0–2 字节一致 `content_sha256` + 4 项质量门禁 + 旧 Schema v3/`PPPAK v2` Fail-Fast 拒绝、`pppixel-script` 沙箱 `require` + Watchdog 8ms 熔断 + Keep-Last-Good 重载、`pppixel-runtime` `ProjectStore` SHA-256 事务与本地存档往返一致。
    *   `pppixel sim verify templates/arpg_harbor_slice --frames 120 --strict-stateless`：连续运行与中段销毁重建 Luau VM 运行的 `sim_state_hash` 必须 100% 字节一致。
*   **分层视觉与性能门禁**：
    *   **Gate 1 末期前置检查**：产出“Tier 2 AI 烘焙酒馆 + Tier 1 Aseprite 角色”同屏重打光验收图，人工确认像素粒度无割裂、无双重打光发黑、屋檐 `body/canopy` 拆分准确。
    *   **Gate 2–3 无头验收**：执行 `pppixel render capture --layer stage`、`--layer ui`、`--layer composite --viewport 1280x720` 与 `--debug normal,height,canopy,id`，验证中文 UI 零方框、冠层半透显形、水面 SSR 无硬边截断、`FrameTelemetry` 满足单帧 `<= 16.6ms`（脚本 `<= 2.5ms`、VRAM `< 512 MiB`）。
*   **端到端与独立桌面打包验证**：
    *   `cargo test -p pppixel-cli --test v5_arpg_e2e` 与 `cargo test -p pppixel-studio --test phase5_e2e`。
    *   运行 `pppixel build desktop templates/arpg_harbor_slice` 验证产物在无系统字体依赖、无开发环境的干净目录中 60fps 正常启动，键鼠与手柄操作、战斗受击与存档读档全链路通过。

--------------------------------------------------------------------------------

<!-- Provenance: Indicates initial structural drafting via EGM. -->

*Drafted with EGM*
