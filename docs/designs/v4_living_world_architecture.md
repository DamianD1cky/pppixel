# PPPixel v4：活体世界精简架构设计与分阶段实施计划（Living World Architecture RFC）

- **Author**: DamianD1cky
- **Status**: Draft (Revised per EGM Goldfish Review)
- **Date**: 2026-12-24
- **Architecture Baseline**: PPPixel v3.0（配套 [DESIGN_PHILOSOPHY.md](../../DESIGN_PHILOSOPHY.md) 与 [v3_pure_rust_implementation_plan.md](./v3_pure_rust_implementation_plan.md)）

---

## Locked Decisions

| 编号 | 决议主题 | 锁定结论 |
| :--- | :--- | :--- |
| **V4-D1** | 范围边界（音频与原画模式排除） | 本期 V4 仅覆盖空间风/力场、3D 姿态与湿面/水面光学、多时段色板与聚光灯、以及无竞态 GPU Compute 粒子；程序化音频（`cpal`/`rodio` 与 `SfxAsset` DSP）留待 V5；保持纯 3D 体素原生 2.5D 像素路线，不引入 2D 静态原画分层合成模式。 |
| **V4-D2** | 7-Pass 管线与零新增 G-Buffer 目标 | 渲染管线由 V3 6-Pass 扩展为 **7-Pass**（仅新增 1 个可选 Pass 0b GPU Compute 粒子通道）；**不新增 `RT2`**，维持原有 2× G-Buffer（`RT0`, `RT1`, `Depth32Float`）与硬件 `resolved_depth_view`，通过紧凑 `TileMap` `W×H` `Rgba8Unorm` 表面场纹理（~1–16 KB）在 Pass 2 采样湿度与岸距。 |
| **V4-D3** | 统一光源与 3 层色板 LUT 数组 | 在既有 `PointLight`（16 槽位）上原地扩展可选聚光锥角与实体挂载字段，不建并行 `SpotLight` 管线；在既有 `PaletteConfig` 上预烘焙 3 层（昼/黄昏/夜）`texture_2d_array<f32>` LUT（~8 KB VRAM），由 `RenderSettings` 控制时段插值，消除逐帧 CPU 烘焙卡顿与双重偏色。 |
| **V4-D4** | 解析水面与确定性 4 点浮力 | 在 Pass 2（`pixel_resolve.wgsl`）水/熔岩分支直接评估 2–4 阶 Gerstner 波 + 最多 16 个解析径向涟漪 + 岸距调制像素 Voronoi 焦散 + 斜率切割光源碎光倒影，不引入 Pass 3a 颜色拷贝与 256×256 波动方程 PDE；CPU 侧在 `World::step_fixed` 中用同源解析公式解算最多 64 个 `BuoyancyBody` 的 4 点沉浮与倾角（限制常规倾角 `<= ±25°` 以避开 3-bit 轴向法线跳变）。 |
| **V4-D5** | 60 Hz 无竞态 GPU Compute 粒子 | 新增可选 Pass 0b（`particles_sim.wgsl`，60 Hz 固定步长，单世界硬上限 `32_768` 活跃粒子，默认 `16_384`），1 线程严格独占 1 粒子、零 storage atomic、碰撞 `TileMap` 高度纹理（可选在 `voxel_gi.enabled == true` 时读取 Pass 0a `voxel_gi_occ_r32u` 做垂面弹跳）；Pass 3 用 `draw_instanced` 复用硬件 `resolved_depth_view`（Early-Z）；v3 `ParticleEmitter` 保持默认旧路径零回归。 |
| **V4-D6** | 编排归属与向后兼容 Schema | 不在 Rust 内核或 `pppixel-studio` 重复建设封闭枚举 `Timeline` 曲线编辑器，时间序列编排继续由内嵌 `<1ms` 热重载 Luau 沙箱承担（附带可选轻量 `scripts/lib/sequencer.luau`）；保持 `CURRENT_SCHEMA_VERSION = 3`，所有 V4 新增字段均标注 `#[serde(default)]`，保证 v3 `.scene.json` 与 `style.dna.json` 无损向后兼容。 |
| **V4-D7** | 确定性与无头 `sim_epoch` 契约 | 所有确定性 CPU 物理/风场/浮力步进统一归口 `pppixel-core::World::step_fixed`（脚本与无脚本场景共用单一真相源）并纳入 `compute_world_state_hash`；GPU 粒子缓冲在 `PixelRenderer` 上绑定 `sim_epoch` / `reset_gpu_sim(seed)` 契约，保证 `pppixeld` 跨场景复用、Studio 试玩回滚与 `render capture --frames N --seed S` 同硬件像素可复现。 |

---

## Overview

PPPixel v3.0 已建成纯 Rust 原生 6-Pass `wgpu` 渲染器（Compute Voxel GI、2× 超采样紧凑体素 G-Buffer、非线性特征优先 Resolve 与 2D `PaletteShadingLut`、前向透明、引擎内置 Pixel UI、整数倍最近邻 Present）、`mlua` Luau 确定性沙箱、`pppixel-vox-compiler`、`pppixel-cli`/`pppixeld`、`pppixel-player` 与 `pppixel-studio`。

V4 在不破坏既有 v3 架构约束与 `wgpu::Features::empty()` 兼容性的前提下，分 3 个独立可交付阶段补齐引擎在动态环境耦合上的核心短板：**解析风场/实体力场核与 3D 姿态/湿面/聚光/多时段 LUT**、**Pass 2 解析交互水面与确定性 4 点浮力**，以及 **60 Hz 无竞态 GPU Compute 万级粒子与多帧无头渲染验收**。所有新能力均以通用引擎原语实现，遵循 [DESIGN_PHILOSOPHY.md](../../DESIGN_PHILOSOPHY.md) 的采样物理诚实、色板解耦与极简导演台公理。

---

## The Problem

核查 v3.0 代码后，以下五个具体技术限制阻碍了高密度动态像素环境的构建：

1. **缺乏跨子系统物理场媒介**：`crates/pppixel-core/src/physics.rs` 当前仅提供旋转 2D OBB（SAT）/圆形碰撞与离散速度积分；植被、粒子与移动实体之间缺少共享的解析风压传播与局部推力/尾流涡旋核。
2. **实体姿态与材质表达受限**：`Entity`（`crates/pppixel-core/src/lib.rs:346`）与 `WorldTransform`（`crates/pppixel-core/src/lib.rs:403`）仅有单轴 `yaw_deg`，无法表达船体俯仰/横摇、车轮子体自转或载具倾角；体素模型缺少顶点级风动摇曳；地面 Tile 缺少湿度信息与面向光源的破碎镜面高光。
3. **光源与时段过渡能力单一**：`PointLight`（`crates/pppixel-core/src/lib.rs:410`）仅支持全向无遮罩衰减且不能随实体移动；`RenderSettings`（`crates/pppixel-core/src/lib.rs:421`）虽然已有 `sun_azimuth_deg`/`sun_elevation_deg`，但昼夜切换仅靠单一 `night: f32` 标量与单张 `PaletteShadingLut`（`crates/pppixel-core/src/style.rs:218`），缺乏昼→黄昏→夜的多阶段冷暖色带平滑插值。
4. **水面与熔岩仅为静态正弦叠色**：`TileMap` 的 `water (4)` 与 `lava (6)` 在 `crates/pppixel-gfx/src/pixel_resolve.wgsl:326` 仅做单行 `sin/cos` 亮色叠加，缺乏波面法线、浅水焦散、交互涟漪、光源倒影碎光以及船体浮力解算。
5. **CPU 解析粒子规模封顶且无物理状态**：`build_particle_emitter_mesh`（`crates/pppixel-gfx/src/lib.rs:2951`）每帧在 CPU 重建顶点，单发射器硬上限 `em.count.min(200)`，无法支撑数万级受风/尾流驱动、与地形碰撞并具备 3D 翻滚投影的像素微粒。

---

## Goals

1. **统一解析风场与实体力场核**：提供零环形缓冲、任意空间跨度可用的解析行进波风场 `eval_wind(cfg, pos_xz, time)`，以及实体挂载的通用 `FieldEmitter`（推力/尾流双涡旋/径向脉冲/湍流，活跃上限 `16`），供 CPU 逻辑、顶点风动与 GPU 粒子共享。
2. **3D 姿态、统一聚光/挂载光源、3 层 LUT 与湿面破碎高光**：扩展 `Entity`/`WorldTransform` 支持 `pitch_deg`/`roll_deg` 与 3D 父子级联变换；在既有 16 槽位 `PointLight` 上支持可选方向锥角与实体挂载；将昼/黄昏/夜 3 套色板预烘焙进 ~8 KB `texture_2d_array<f32>` LUT 并在 GPU 连续插值；通过 `TileMap` `W×H` 表面场纹理在 Pass 2 实现湿地面破碎高光（零新增 `RT2`）。
3. **Pass 2 解析交互水面与确定性 4 点浮力**：在 `pixel_resolve.wgsl` 水/熔岩分支实现 2–4 阶 Gerstner 波 + 最多 `16` 个衰减解析径向涟漪 + 岸距调制像素 Voronoi 焦散 + 斜率切割的光源垂直碎光倒影；在 `World::step_fixed` 中支持最多 `64` 个 `BuoyancyBody` 在 CPU 侧按 4 个角点采样同源 Gerstner 波与活跃解析涟漪，确定性输出 `y`、`pitch_deg`、`roll_deg`（倾角钳制 `<= ±25°`）。
4. **60 Hz 无竞态 GPU Compute 万级粒子**：新增可选 Pass 0b，在原生 `wgpu` Compute Shader 中以 `60 Hz` 步进最多 `32_768` 活跃 3D 翻滚像素片（默认 `16_384`），支持正反面区分着色、窄边压缩防抖、地形碰撞弹跳与风压再起飞；复用 Pass 3 硬件 `resolved_depth_view` 做精确深度遮挡；在 `480×270` 与 `960×540` 虚拟画布下（参考硬件：Apple M2 / RTX 3060 级别原生 Metal/Vulkan/DX12 后端）总帧时间保持 `<= 16.6 ms`（`>= 60 FPS`）。
5. **向后兼容、确定性无头验收与热重载**：保持 `CURRENT_SCHEMA_VERSION = 3`，所有既有 v3 工程与 66 个测试无需修改即可通过；所有新增 CPU 状态纳入 `compute_world_state_hash`；`render capture` 支持 `--frames N --seed S` 确定性步进；新增 2 个 `.wgsl` 着色器全部纳入 `HotReloadShaderKind` 与 `classify_wgsl_shader_kind` 热重载。

---

## Non-Goals

- **不做音频子系统**：不引入 `cpal`/`rodio`，不修改 `crates/pppixel-core/src/audio_story.rs`（留待 V5）。
- **不做 `RT2` 第三张 G-Buffer 目标或八面体法线重构**：保持 `RT0`/`RT1`/`Depth32Float` 布局不变，避免 +50% G-Buffer 带宽开销。
- **不做 `256×256` GPU 波动方程 PDE、`DepositionTex` 原子累积与 `CaptureKernel[64]`**：避免 storage texture 原子非法、CFL 数值发散与静态 `64m×64m` 包围盒死胡同。
- **不做 Rust 内置 `Timeline` 曲线引擎与 Studio 曲线面板**：遵循极简导演台公理，序列编排交由热重载 Luau（提供可选脚本库）。
- **不做写实 PBR、全屏 SSR、骨骼蒙皮、WebGL2/WASM 降级或题材硬编码**：所有光影继续收敛至 `PaletteShadingLut` 与 Bayer 4×4 有序抖动。

---

## Open Questions

None — 经 EGM 5 阶段评审收敛后，所有架构选型、资源格式、绑定槽位与模块归属均已在本规范中锁定。

---

## Critical User Journeys (CUJs)

### CUJ 1：解析风场、实体尾流涡旋与万级 GPU 粒子互动

- **Given**：场景配置了 1 个 `SpatialFieldConfig`（行进波风向、基准风压、阵风波幅与波速）、若干带 `sway_strength > 0` 的体素树木、1 个沿路径移动并挂载 `FieldEmitter::WakeVortex` 的载具实体，以及 1 个 `ParticleSimMode::GpuStateful` 发射器（`16_384` 粒子）。
- **When**：Luau 剧本随 `sim_time` 提高风压并驱动载具沿街道移动。
- **Then**：
  1. 树木顶点按 `eval_wind(cfg, inst.pos.xz, time)` 产生上风先动、下风滞后的双谐波摇曳；
  2. 粒子在 Pass 0b 以 60 Hz 响应同一风压波阵面与载具尾流双涡旋，触地按 `restitution` 弹跳并在低速进入贴地态，风压或尾流超 `lift_threshold` 时重新起飞；
  3. 粒子在 Pass 3 经 `resolved_depth_view` 硬件深度测试自然掠过载具前景并被车体与建筑遮挡，侧翻投影短轴 `< 0.35 px` 时退化剔除降低单像素闪烁；
  4. 在参考硬件 `960×540` 画布下维持 `>= 60 FPS`。

### CUJ 2：Pass 2 解析交互水面、4 点浮力与昼→黄昏→夜重打光

- **Given**：场景包含 `TileMap` 水域（`tile == 4`）、1 艘挂载 `BuoyancyBody` 的体素小船、岸边 5 盏点光源、载具上挂载的 2 盏锥角 `PointLight`（聚光模式），以及铺设了 `wetness > 0` 的街道 Tile。
- **When**：Luau 将 `RenderSettings.time_of_day` 从 `0.0`（白天）平滑推至 `0.65`（黄昏）与 `1.0`（入夜），并注入若干 `RippleImpulse`。
- **Then**：
  1. Pass 2 从 3 层 `texture_2d_array<f32>` LUT 连续插值阴影与高光色带，无 CPU 重建卡顿，也无色带跳变；
  2. 水面在 Pass 2 叠加 2–4 阶 Gerstner 法线、解析径向涟漪、基于 `shore_dist` 的浅水像素 Voronoi 焦散，以及沿波面斜率按 `reflection_vertical_scale`（默认 `0.62`）压缩切割的光源碎光倒影；
  3. 湿润街道 Tile 在锥角移动光源下产生受世界坐标微法线扰动的破碎镜面高光；
  4. 小船在 `World::step_fixed` 中按 4 角点同源波高实时更新 `y`、`pitch_deg`、`roll_deg`（钳制在 `[-max_tilt_deg, +max_tilt_deg]`，`max_tilt_deg <= 25°`），无穿模或高频发散。

### CUJ 3：AI Agent 无头确定性验证与着色器热重载

- **Given**：一个启用了 V4 风场、浮力、聚光与 GPU 粒子的工程目录。
- **When**：运行 `cargo run -p pppixel-cli --bin pppixel -- --project <dir> sim verify --frames 180 --seed 77 --repeat 2 --json` 与 `cargo run -p pppixel-cli --bin pppixel -- --project <dir> render capture --frames 30 --seed 77 --width 480 --height 270 --out captures/v4.png`。
- **Then**：
  1. `sim verify` 两次重复运行产出完全相等的 `state_hash`（覆盖 3D 姿态、风场、浮力、涟漪与附加光源状态）；
  2. 同硬件重复执行 `render capture --frames 30 --seed 77` 产出字节级一致的 RGBA 像素哈希（因 Pass 0b 无跨线程原子写竞态）；
  3. 修改磁盘上 `particles_sim.wgsl` 或 `particles_render.wgsl` 后，`pppixel-studio` 经 `classify_wgsl_shader_kind` 热重载；语法错误时保留旧管线并返回结构化错误不崩溃。

### CUJ 4：v3 旧工程零修改向后兼容

- **Given**：任意既有 v3.0 工程（`schema_version: 3`、仅有 `yaw_deg`、旧 `ParticleEmitter`、旧 `PointLight`、单一 `night: f32`）。
- **When**：用 V4 引擎加载运行并执行 `cargo test --workspace`。
- **Then**：旧工程无需修改任何 JSON 字段即可加载运行；当未启用 `GpuStateful` 粒子时 Pass 0b 自动跳过；原有 66 个测试全部通过。

---

## Technical Plan (Architecture)

### 1. 升级后的 7-Pass 原生 `wgpu` 渲染管线（V3 6-Pass → V4 7-Pass）

V4 严格保留 v3 的 6 个 Pass，仅在 Pass 0 中新增 **1 个可选 Compute Pass（Pass 0b）**；所有湿面高光、3 层 LUT 插值、统一聚光灯与解析交互水面全部在现有 Pass 1/2/3 内原地增强：

```mermaid
flowchart TB
    CPU["pppixel-core::World::step_fixed (60Hz)<br/>Analytic Wind -> Buoyancy (4-pt) -> Physics -> Attached Lights<br/>(+ Luau ctx.world / ctx.cmd choreography)"] --> P0A
    CPU --> P0B
    subgraph Pass0 ["Pass 0: GPU Compute 预计算"]
        P0A["Pass 0a: Existing Compute Voxel GI<br/>voxel_gi.wgsl (可选, 输出 3D 辐照度与占据网格)"]
        P0B["Pass 0b: Optional Stateful GPU Particles<br/>particles_sim.wgsl (60Hz, 零原子写, 碰撞 TileMap 高度 + 可选 GI 占据)"]
    end
    P0A --> P2
    P0A -. "可选垂面弹跳 (gi.enabled)" .-> P0B
    P0B --> P3
    P1["Pass 1: 现有 2x 超采样 G-Buffer (2W x 2H, 无 RT2)<br/>RT0 + RT1 + Depth32Float<br/>新增: 3D 四元数姿态 + 解析顶点风动"] --> P2
    P2["Pass 2: 增强型非线性特征优先 Resolve (W x H)<br/>3层 LUT 数组 (昼/黄昏/夜) + 统一 16 Point/Spot 光源<br/>+ TileMap 表面场纹理 (湿面微法线高光 + 解析水面/焦散/涟漪/碎光倒影)<br/>输出 color_view + 硬件 resolved_depth_view"] --> P3
    P3["Pass 3: 现有前向透明 / Sprite / Gizmo + Instanced GPU 粒子 (W x H)<br/>绑定硬件 resolved_depth_view (Early-Z 深度遮挡)"] --> P4
    P4["Pass 4: 现有引擎内置 Pixel UI (W x H)"] --> P5
    P5["Pass 5: 现有整数倍最近邻 Present / 无头 RGBA"]
```

### 2. 核心子系统架构与数据流

#### 子系统 A：解析空间风场与实体力场核（`crates/pppixel-core/src/field.rs`）
- **零缓冲解析风场 `SpatialFieldConfig`**：用纯解析函数替代历史环形缓冲——在任意点 `(x, z)` 和时刻 `t` 下，定义空间相位 `phase = t - dot([x, z] - origin_xz, normalize(dir_xz)) / max(wave_speed, 0.25)`，叠加基准风压 `base_strength` 与两阶低频行进阵风波 `gust_amp_1 * sin(phase * gust_freq_1) + gust_amp_2 * sin(phase * gust_freq_2 + 1.7)` 及可外部叠加的 `strength_scale`。优势：零环形缓冲内存、零 GPU 历史上传、无限世界空间传播跨度、Luau 任意 `time` 跳转无陈旧历史，且 Rust 与 WGSL 逐位同公式。
- **实体力场核 `FieldEmitter`（挂载于 `Entity`）**：支持 `DirectionalPush`、`WakeVortex`（左右对称反向旋转双涡旋 + 中心低压吸升）、`RadialImpulse`、`TurbulenceZone` 四种通用核，硬上限 `16` 个活跃核。`World::step_fixed` 同步解析核世界位置与实体速度，打包上传为紧凑 Uniform 数组，供 CPU 采样与 GPU 粒子读取。

#### 子系统 B：3D 姿态、统一聚光/挂载光源、3 层 LUT 与 `TileMap` 表面场纹理（`crates/pppixel-core/src/lib.rs`, `physics.rs`, `style.rs`）
- **3D 姿态（`pitch_deg`/`roll_deg`）**：`Entity` 与 `WorldTransform` 新增 `#[serde(default)] pitch_deg: f32` 与 `roll_deg: f32`。`physics.rs::resolve_entity_world_transform` 与 `World::set_entity_parent` 升级为 `glam::Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll)` 3D 级联变换；`voxel_gi.rs`、`VoxInstanceRaw`、Prefab 网格生成同步使用完整 3D 四元数。保留现有 3-bit 轴向法线 `RT0` 编码不增加 `RT2`，并通过浮力/风动倾角边界（`<= ±25°`）避免 45° 轴向法线跳变；旋转子部件（如车轮）直接作为 `parent_id` 子实体表达。
- **解析顶点风动**：`Entity` 新增单标量 `#[serde(default)] pub sway_strength: f32`（`0.0` 表示刚性不摇曳），编码进 `VoxInstanceRaw` 的空闲槽位，不增加 `32B` 额外实例带宽、不依赖脆弱的 `secondary_part_min_id`。`vs_gbuffer_vox` 在顶点阶段直接调用 `eval_wind` 并按 `clamp((local_y - min_y) / max(height, 0.01), 0.0, 1.0)^2` 施加双谐波水平弯折（消除 `local_y < 0` 导致的 `pow` `NaN`）。
- **统一 `PointLight`（含聚光锥角与实体挂载）**：在既有 `PointLight`（16 槽位）上新增可选 `#[serde(default)]` 字段：`dir: [f32; 3]`、`inner_cone_deg: f32`（默认 `180.0` 表示全向）、`outer_cone_deg: f32`（默认 `180.0`）、`attach_entity_id: Option<u32>`、`local_offset: [f32; 3]`、`local_dir: [f32; 3]`、`wet_specular_boost: f32`（默认 `1.0`）。全仓维持单一 16 光源数组与单一 Shader 循环。
- **3 层预烘焙 LUT 数组（归属清晰无冲突）**：
  - `PaletteConfig`（存 `style.dna.json`）新增可选 `dusk_highlight_shift`、`dusk_shadow_shift`、`night_highlight_shift`、`night_shadow_shift`（均带 `#[serde(default)]`），在 `sync_palette_lut` 时一次性烘焙为 3 层 `texture_2d_array<f32>`（层 0=昼，层 1=黄昏，层 2=夜；约 `8 KB` VRAM）。
  - `RenderSettings`（存 `.scene.json`）新增 `#[serde(default)] pub time_of_day: Option<f32>`（范围 `[0.0, 1.0]`，`None` 时退回兼容 `settings.night`），并在 `pixel_resolve.wgsl` 内按连续权重混合相邻两层 LUT——彻底解决 `style.dna.json` 覆盖 `.scene.json` 冲突、CPU 重建卡顿以及后处理双重偏色。
- **`TileMap` 表面场纹理（替代 `RT2`）**：`TileMap` 新增可选 `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub wetness: Vec<u8>`（支持 base64/紧凑序列化或空数组默认全干），网格更新时在 CPU `O(W×H)` 计算 BFS 岸距 `shore_dist`（到最近非水格的格距归一化 `0..255`），打包上传为 1 张 `width × height` `Rgba8Unorm` 纹理（`R = tile_top_y / 8.0`, `G = wetness`, `B = shore_dist`, `A = tile_kind_flags`，32×32 地图仅 `4 KB`）。Pass 2 利用已重建的 `world_pos.xz` 采样该纹理并叠加程序化微法线哈希，完成湿地面破碎镜面高光（零新增 `RT2`）。

#### 子系统 C：Pass 2 解析交互水面与确定性 4 点浮力（`crates/pppixel-core/src/water.rs`）
- **Pass 2 水/熔岩升级（零 Pass 3a、零颜色拷贝、零假河床）**：
  - 在 `pixel_resolve.wgsl` 既有 `flags & 0x02`（水）和 `flags & 0x04`（熔岩）分支中，当 `water_surface.enabled == true` 时启用解析水体着色：
  - 叠加 `2..=4` 阶 Gerstner 解析波法线 + 最多 `16` 个衰减解析径向 `RippleImpulse`（均匀缓冲传入 `{ pos_x, pos_z, start_time, amp_radius }`）合成总波面法线 `N_water`；
  - 用 `TileMap` 表面场纹理 `B` 通道的 `shore_dist` 驱动像素网格对齐的浅水 Voronoi 焦散与岸边阶梯泡沫（天然兼容所有无河床几何体的 v3 地图，也支持多海拔水域与熔岩）；
  - 遍历统一 16 盏光源，将位于水面上方的光源按镜像位置投影到水面，利用 `N_water.xz` 斜率将倒影柱体垂直压缩至 `reflection_vertical_scale`（默认 `0.62`）并切碎为水平像素光带，最后统一经 `bayer4` 抖动 + 3 层 LUT 数组输出，严格维持色板一致性与现有 `resolved_depth_view`。
- **确定性 4 点 CPU 浮力**：`Entity` 新增可选 `#[serde(default, skip_serializing_if = "Option::is_none")] pub buoyancy: Option<BuoyancyBody>`（含 `sample_offsets_xz: [[f32; 2]; 4]` 固定顺序 `[bow, stern, port, starboard]`，随实体 `yaw_deg` 旋转）及运行时状态 `#[serde(skip)] pub buoyancy_state: BuoyancyState { vy, vpitch, vroll }`。`World::step_fixed` 在 CPU 端用与 WGSL 完全一致的 `eval_water_height(cfg, ripples, x, z, t)` 采 4 点波高，以阻尼弹簧更新 `y`/`pitch_deg`/`roll_deg`（钳制 `max_tilt_deg <= 25.0`），并在船体垂直速度超过 `splash_vel_threshold` 时向 `World::ripples` 推入 1 个解析 `RippleImpulse`（环形覆盖上限 `16`）。

#### 子系统 D：60 Hz 无竞态 GPU Compute 粒子（`crates/pppixel-core/src/particle.rs` + `crates/pppixel-gfx/src/gpu_particles.rs`）
- **单向独立线程（零原子、零竞态）**：每个 `GpuParticle` 固定 `64` 字节（`pos_age: vec4<f32>`, `vel_life: vec4<f32>`, `euler_meta: vec4<f32>`, `ramp_size_drag: vec4<f32>`），1 个 Compute 线程独占 1 个粒子槽位，按固定 `dt = 1/60s` 执行确定性 PCG32 哈希（基于 `sim_epoch_seed` + `particle_idx` + `cycle`）。
- **物理与碰撞**：采样同一解析 `eval_wind` 与 `FieldKernelGpu[16]`；采样 `TileMap` 表面场纹理 `R` 通道做精确地形高度碰撞与弹跳（最多 `max_bounces` 次后贴地休眠，当局部风压或涡旋超 `lift_threshold` 时自动再起飞）；当 `world.style.voxel_gi.enabled == true` 时可选读取 Pass 0a 的 `voxel_gi_occ_r32u` 3D 占据网格做建筑垂面/屋檐弹跳。
- **色板约束与 Pass 3 硬件深度遮挡**：粒子严格绑定 `palette_ramps`（`ramp_id: u8` + 正反面明暗偏移，禁止绕过色板的 raw RGB），在 Pass 3 通过 `draw_instanced(0..6, 0..active_count)` 以 3D 正交基构建翻滚像素片，短轴投影 `< 0.35 px` 时退化剔除，直接绑定 Pass 2 输出的硬件 `resolved_depth_view`（`CompareFunction::LessEqual`，`depth_write_enabled: false`），零手动 2×2 深度采样。
- **向后兼容与多发射器配额**：旧 `ParticleEmitter` 默认 `sim_mode = ParticleSimMode::LegacyAnalytic` 继续走现有 CPU 路径不改动；`build_particle_emitter_mesh` 显式跳过 `GpuStateful` 发射器防止双重渲染；多 `GpuStateful` 发射器按 `emitter.id` 升序切片分配 `32_768` 全局池（剩余槽位用完即止）。

---

## Alternatives Considered

### Alternative A：新增 Pass 0b `256×256` Ping-Pong 波动方程 PDE + Pass 3a 专用水面 Pass
- **Pros**：理论上可模拟复杂障碍物多重反射波，以及穿透水面的屏幕折射。
- **Cons**：显式 2D 波动方程对任意 `world_bounds_xz` 存在 CFL 发散风险；单张 `256×256` 网格锁死单一海拔且无法区分水与熔岩；Pass 3a 读 Pass 2 颜色会触发 `wgpu` 读写冲突（需全屏颜色拷贝），且 v3 `TileMap` 下方无河床导致 `scene_depth - surface_depth == 0`。
- **Reason for Rejection**：Rejected by author: 在 `480×270`–`960×540` 低分辨率像素画布上，Pass 2 内的 2–4 阶 Gerstner + 16 阶解析径向涟漪 + `shore_dist` 焦散/碎光倒影零发散、零颜色拷贝、天然支持多海拔与 v3 地图，且 CPU 浮力可直接共享同源解析波高实现零回读确定性。

### Alternative B：新增第三张 2× G-Buffer 目标 `RT2 (Rgba8Unorm)` 承载湿度与微法线
- **Pros**：可将逐模型任意像素的湿度/粗糙度直接光栅化进 G-Buffer。
- **Cons**：在 `960×540`（2× = `1920×1080`）下增加 8.3 MB VRAM 与 +50% 不透明像素 G-Buffer 写带宽（对 Lavapipe/SwiftShader 软件后端冲击更大）；而地面湿度本身按 Tile 粒度定义、微法线按 `world_pos.xz` 程序化哈希，Pass 2 已重建 `world_pos`。
- **Reason for Rejection**：Rejected by author: 复用 4 KB 级 `TileMap` 表面场纹理与 Pass 2 程序化微法线哈希即可达成同等湿面破碎反光，零 `RT2` 带宽成本且不改动任何 Pass 1 输出附件。

### Alternative C：保留 `DepositionTex` 原子高度场 + `CaptureKernel[64]` + 120 Hz 粒子子步
- **Pros**：可在地面额外叠加一层与粒子堆积相关的暗化阴影贴图。
- **Cons**：WGSL 不支持 `texture_storage_2d` 原子写（且全仓使用 `wgpu::Features::empty()`）；65k 粒子 × 64 捕获核 × 120 Hz 产生 800 万次以上每帧循环与热点原子写竞争，破坏同硬件确定性；静态 `256×256` 沉积图存在世界尺寸上限死胡同。
- **Reason for Rejection**：Rejected by author: 60 Hz 无原子独立线程 Compute 粒子本身已在墙角/地面可见并受地形碰撞与风压再起飞控制，消除全部原子竞态并使 GPU 粒子步进开销降低 4× 以上。

### Alternative D：在 Rust 内核与 Studio 新增封闭枚举 `Timeline` 曲线编辑器
- **Pros**：提供内置可视化关键帧轨。
- **Cons**：与 `pppixel-script` 现有 `<1ms` 热重载 Luau 确定性沙箱和 `World::event_rules` 高度重复；封闭枚举无法扩展自定义玩法属性，且在 `pppixel-studio` 塞入重型曲线编辑器违背 [DESIGN_PHILOSOPHY.md](../../DESIGN_PHILOSOPHY.md) 公理 6（极简导演台）。
- **Reason for Rejection**：Rejected by author: 通过 Luau 脚本与轻量 `scripts/lib/sequencer.luau` 即可编排风压、时段、光源与运镜，零 Rust Schema 膨胀与零 Studio UI 复杂度增加。

### Alternative E：逐帧在 CPU 按阈值重建 2D `PaletteShadingLut` + 维护 256 采样 `WindPressureHistory` 环形缓冲
- **Pros**：看似直观，不需要改纹理维度。
- **Cons**：阈值重建会在 `time_of_day` 连续过渡时造成全屏阶跃跳色，每帧重建又浪费 CPU/上传；256 采样 `1/60s` 风压缓冲在低风速（3–4 m/s）下覆盖不足 17m 且在时间跳转时陈旧失效。
- **Reason for Rejection**：Rejected by author: 3 层 ~8 KB `texture_2d_array<f32>` LUT 实现零卡顿连续 GPU 混合；纯解析行进波风场零缓冲、无限空间跨度且时间跳转天然精确。

### Alternative F：继续在 CPU 端维护数万粒子仅改 GPU Instancing 渲染
- **Pros**：无需编写 Compute Shader。
- **Cons**：每帧需在 CPU 积分 16k–32k 粒子的风场、力场核与地形碰撞并上传数 MB 实例顶点缓冲，单核开销高且挤压玩法脚本预算。
- **Reason for Rejection**：Rejected by author: PPPixel v3 已锁定原生 `wgpu` Compute 能力，无原子 60 Hz Compute 粒子仅需 ~2.1 MB 显存，完全解放 CPU。

---

## Non-Functional Requirements

- **性能目标**：
  - 基准虚拟分辨率 `480×270`（v3 默认）与高密分辨率 `960×540`：开启 `16_384` GPU 粒子 + Pass 2 解析水面（4 阶 Gerstner + 16 涟漪）+ 16 统一光源 + Voxel GI 时，在原生 Metal/Vulkan/DX12 硬件（参考基线：Apple M2 / NVIDIA RTX 3060）单帧 GPU 渲染时间目标 `<= 12.0 ms`，整帧稳定 `>= 60 FPS`。
  - 软件回退后端（CI 中的 Lavapipe / SwiftShader / WARP）：集成验收用例强制使用 `480×270` 分辨率、`<= 4_096` 粒子与 `<= 30` 步进帧，确保单条 E2E 渲染测试耗时 `< 10 s`。
- **精确 VRAM 增量预算（相比 v3.0 512 MB 上限）**：
  - 3 层 LUT 数组（`256 × 4 × 3 × 4B`）：`~12 KB`（净增 `~8 KB`）
  - `TileMap` 表面场纹理（`64 × 64 × 4B`）：`16 KB`（最大 `256×256` 仅 `256 KB`）
  - GPU 粒子缓冲（`32_768 × 64B`）：`2.0 MB` + 发射器/力场核 Uniforms（`< 16 KB`）
  - **总 VRAM 净增量**：`<= 2.5 MB`（`RT2 = 0 MB`，`Water PDE = 0 MB`，`Deposition = 0 MB`）。
  - 注：当未启用 `GpuStateful` 粒子发射器时，Pass 0b Compute Dispatch 与 Pass 3 粒子 Instanced Draw 自动跳过；3 层 LUT 与 `TileMap` 表面场纹理作为极轻量常驻资源（`< 270 KB`）保留。
- **确定性与可复现性**：
  - CPU 权威状态（3D 姿态、风场参数、浮力状态、活跃涟漪、附加光源）全部纳入 `compute_world_state_hash`，`sim verify --repeat 2` 在无 GPU 环境下产出一致 SHA-256 哈希。
  - GPU 粒子无任何跨线程原子写或无序环形缓冲，同硬件同 `seed` 同 `--frames N` 两次 `render capture` 产出完全一致的像素 SHA-256（跨不同 GPU 驱动/厂商比较使用既有 SSIM 阈值）。
- **安全配额与校验规则**：
  - `max_gpu_particles`: 硬上限 `32_768`（超限静默钳制并记录告警）
  - `max_field_kernels`: 硬上限 `16`（按 `entity.id` 升序截取前 16 个）
  - `max_gerstner_waves`: 硬上限 `4`（超限截断取前 4 阶）
  - `max_active_ripples`: 硬上限 `16`（环形覆写最旧槽位）
  - `max_buoyancy_bodies`: 硬上限 `64`（按 `entity.id` 升序处理前 64 个，且 `max_tilt_deg` 钳制在 `0.0..=25.0`）
  - `TileMap::wetness`: 长度仅允许为 `0` 或 `width * height`（反序列化或校验不匹配时安全回退清零并由 `scene validate` 报错）
  - `wgpu::Features`: 严格保持 `wgpu::Features::empty()`，不使用 `FLOAT32_FILTERABLE` 或 `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`。

---

## Risks & Mitigations

| 风险项 | 触发条件与影响 | 缓解策略 |
| :--- | :--- | :--- |
| **1. 3-bit 轴向法线在 3D 旋转下跳变** | `RT0` 仅存 6 方向轴向法线；若 `pitch`/`roll` 跨越 `±45°`，Pass 2 明暗与折痕描边会出现瞬间跳变。 | 浮力 `max_tilt_deg` 硬钳制 `<= 25°`、顶点风动弯折角度限制在 `<= 15°`，常规摇晃永不跨越 45° 边界；对需要 360° 翻转的刚体子件（如车轮），文档明确其遵循像素块状法线对齐美学。 |
| **2. 多场景复用与试玩回滚导致 GPU 粒子串味** | `pppixeld` 长期持有单个 `HeadlessRenderer`，`pppixel-studio` 退出试玩直接覆盖 `self.world = snapshot`，若不重置 GPU 粒子缓冲会残留上一场景粒子。 | 引入 `World::sim_epoch: u64`（场景加载/重置/试玩开始退出时递增）与 `PixelRenderer::reset_gpu_sim(seed)`，检测到 `sim_epoch` 或场景签名变化时立即按确定性种子清空并重建粒子缓冲。 |
| **3. 软件 GPU（Lavapipe/SwiftShader）CI 超时** | 无头 CI 若跑 `960×540` × `32k` 粒子 × `90` 帧会导致分钟级超时。 | `render capture --frames N` 提供专用 `step_gpu_sim_only`（前 `N-1` 帧仅跑轻量 Compute 不执行全屏 G-Buffer/Resolve/RGBA 回读），CI E2E 固定用 `480×270` + `2_048` 粒子 + `24` 帧。 |
| **4. 负 `local_y` 导致 WGSL `pow` `NaN` 污染** | 体素模型 `pivot[1] > 0` 时局部顶点 `local_y < 0`，直接 `pow(local_y / h, exp)` 在 WGSL 产生 `NaN` 毁坏 G-Buffer。 | 顶点风动统一先计算 `let h = clamp((input.pos.y - min_y) / max(height, 0.01), 0.0, 1.0);` 再做 `h * h`（避免任意非整数 `pow`）。 |
| **5. `StyleDna` 覆盖 `.scene.json` 导致时段丢失** | `load_world_from_source` 会用 `style.dna.json` 覆盖 `world.style`。 | 严格划分归属：昼/黄昏/夜色带偏移定义在 `StyleDna.palette`（`style.dna.json`），当前场景的 `time_of_day`、太阳角度与光源定义在 `World.settings` / `World.lights`（`.scene.json`），二者互不覆盖。 |
| **6. `parent_id` 环路与 `wetness` JSON 膨胀** | 恶意或损坏场景文件包含 `parent_id` 循环或超长 `wetness` 数组。 | 沿用 `resolve_entity_world_transform` 既有 32 步环路保护与 `visited` 检测；`wetness` 长度在加载和 `scene validate` 校验，且仅在存在非零湿度时序列化。 |

---

## Additional Resources

- [PPPixel 设计哲学与架构宪章](../../DESIGN_PHILOSOPHY.md)
- [PPPixel v3 纯 Rust 原生架构实施计划](./v3_pure_rust_implementation_plan.md)

---

## Future Improvements

- **V5 零采样程序化音频引擎**：基于 `cpal` 落地 48 kHz 立体声实时合成，打通既有 `SfxAsset` 波形结构并扩展空间风声与实体速度绑定音效。
- **动态局部积雪/落叶持久化表层**：在未来需要大面积持久地形改造时，采用跟随相机的环形滑动窗口（Toroidal Clipmap）避免静态世界包围盒限制。
- **可选 2.5D 静态原画图层插件**：作为独立工具模式支持导入 2D 原画与深度图复用 V4 空间场与粒子系统。

---

## Detailed Implementation Plan

实施计划拆分为 **3 个独立可编译、可测试、可验收的增量 Phase**。每个 Phase 结束必须保证 `cargo test --workspace` 全绿、`cargo clippy --workspace --all-targets -- -D warnings` 零告警，且不破坏任何已有 v3 场景与测试。

### 规范 GPU 数据布局与绑定契约（Canonical GPU Appendix）

1. **`ResolveUniforms`（`crates/pppixel-gfx/src/lib.rs` & `pixel_resolve.wgsl` `@group(0) @binding(0)`）**：
   - 保留原有 `inv_view_proj`、`sun_dir_night`、`gi_origin_voxel`、`gi_dims_enabled`、`silhouette_rgba`、`compression0`、`compression1`、`screen_params`、`bg_color_grid`、`light_pos_rad[16]`、`light_col_int[16]`。
   - 新增（全部 16-byte 对齐）：
     - `light_dir_inner: [[f32; 4]; 16]`（`xyz = normalized dir`, `w = cos(inner_cone_rad)`；全向灯 `w = -2.0`）
     - `light_outer_wet: [[f32; 4]; 16]`（`x = cos(outer_cone_rad)`, `y = wet_specular_boost`, `z = 0.0`, `w = 0.0`）
     - `atmosphere_params: [f32; 4]`（`x = effective_time_of_day (0..1)`, `y = fog_density`, `z = global_wetness`, `w = water_enabled (0/1)`）
     - `fog_color_pad: [f32; 4]`（`rgb = fog_color`, `w = water_level_y`）
     - `tilemap_bounds: [f32; 4]`（`x = origin_x`, `y = origin_z`, `z = width_f32`, `w = height_f32`；Tile 格 `(gx, gy)` 对应世界 `[gx, gx+1] × [gy, gy+1]`，1 Tile = `style.scale.tile_size_meters`，默认 `1.0 m`）
     - `water_params: [f32; 4]`（`x = wave_count`, `y = caustic_intensity`, `z = reflection_vertical_scale`, `w = reflection_intensity`）
     - `gerstner_waves: [[f32; 4]; 4]`（每阶：`x = dir_x`, `y = dir_z`, `z = amplitude`, `w = wavelength`）
     - `gerstner_extra: [[f32; 4]; 4]`（每阶：`x = speed`, `y = steepness`, `z = 0.0`, `w = 0.0`）
     - `ripples_pos_age: [[f32; 4]; 16]`（每个：`x = pos_x`, `y = pos_z`, `z = age_sec`, `w = active (0/1)`）
     - `ripples_meta: [[f32; 4]; 16]`（每个：`x = amplitude`, `y = radius`, `z = speed`, `w = decay`）
2. **`pixel_resolve.wgsl` `@group(0)` 绑定槽位**：
   - `@binding(0..=3)` 不变（`res`, `gbuf_rt0`, `gbuf_rt1`, `gbuf_depth`）
   - `@binding(4)`: `palette_lut: texture_2d_array<f32>`（3 层：0=昼, 1=黄昏, 2=夜；`TextureViewDimension::D2Array`）
   - `@binding(5..=7)` 不变（`voxel_gi_tex`, `nearest_sampler`, `linear_sampler`）
   - `@binding(8)`: `tile_surface_tex: texture_2d<f32>`（`Rgba8Unorm`, `width × height`：`R = top_y / 8.0`, `G = wetness`, `B = shore_dist`, `A = tile_flags`）
3. **`VoxInstanceRaw` / `VoxInstanceIn`（`crates/pppixel-gfx/src/lib.rs` & `shaders.wgsl`）**：
   - `@location(3) pos_scale: vec4<f32>`（`xyz = world_pos`, `w = uniform_scale`）
   - `@location(4) rot_quat: vec4<f32>`（`xyzw = normalized Quat(YXZ)`）
   - `@location(5) meta_sway: vec4<f32>`（`x = hit_flash`, `y = object_id_f32`, `z = emissive_override`, `w = sway_strength`）
   - `@location(6) bounds_y: vec4<f32>`（`x = model_min_y`, `y = model_height`, `z = 0.0`, `w = 0.0`）
   - `SceneUniforms` 新增 `wind_params0: vec4<f32>`（`dir_x, dir_z, base_strength, wave_speed`）与 `wind_params1: vec4<f32>`（`origin_x, origin_z, gust_amp, gust_freq`）供 `vs_gbuffer_vox` 解析风动使用。
4. **`GpuParticle`（`64` 字节，`#[repr(C)]`，`particles_sim.wgsl` & `particles_render.wgsl`）**：
   - `pos_age: [f32; 4]`（`xyz = world_pos`, `w = age`）
   - `vel_life: [f32; 4]`（`xyz = vel`, `w = max_life`）
   - `euler_state: [f32; 4]`（`xyz = yaw/pitch/roll rad`, `w = bitcast<f32>(state_u32)`；`state_u32`: `bits 0..7 = emitter_idx`, `bits 8..11 = bounces_left`, `bit 12 = settled`, `bits 16..23 = ramp_id`, `bits 24..31 = seed_byte`）
   - `size_drag: [f32; 4]`（`x = size`, `y = drag`, `z = wind_sensitivity`, `w = backface_shade_delta`）
5. **共享解析公式（Rust 与 WGSL 逐项一致）**：
   - **解析风场 `eval_wind(cfg, pos_xz, t)`**：
     - `dir = normalize(cfg.direction_xz)`，`ws = max(cfg.wave_speed, 0.25)`
     - `phase = t - dot(pos_xz - cfg.origin_xz, dir) / ws`
     - `mag = (cfg.base_strength + cfg.gust_amp * (0.65 * sin(phase * cfg.gust_freq) + 0.35 * sin(phase * cfg.gust_freq * 1.73 + 1.7))) * cfg.strength_scale`
     - 输出水平风向量 `[dir.x * mag, 0.0, dir.y * mag]`。
   - **尾流双涡旋 `WakeVortex`**：给定核中心 `c`、前向单位向量 `fwd_xz`、右向 `right_xz = (-fwd_xz.z, fwd_xz.x)`、点偏移 `d = pos - c`、`dist = length(d)`，在 `dist < radius` 时令 `falloff = (1.0 - dist / radius)^2`、`side = sign(dot(d.xz, right_xz))`（`0` 取 `1`）、切向旋流 `swirl_vec = normalize(vec3(-d.z * side, 0.0, d.x * side)) * swirl * speed_factor`、中心吸升 `vec3(0.0, lift * speed_factor, 0.0)`，总力乘以 `falloff`。
   - **解析水面高度 `eval_water_height(cfg, ripples, x, z, t)`**：
     - 对每阶波 `i < min(waves.len(), 4)`：`k = TAU / max(wavelength, 0.25)`，`theta = k * (dir.x * x + dir.z * z) - speed * k * t`，累加 `amplitude * sin(theta)`；
     - 对每个活跃涟漪 `r < min(ripples.len(), 16)`：`dist = hypot(x - r.pos_x, z - r.pos_z)`，`front = r.age * r.speed`，`env = exp(-r.age * r.decay) * exp(-((dist - front) / max(r.radius, 0.15))^2)`，累加 `r.amplitude * env * cos((dist - front) * TAU / max(r.radius, 0.15))`。

---

### Phase 1：3D 姿态、统一聚光/挂载光源、3 层 LUT、解析风场与湿面高光（0 新增 Pass）

**阶段目标**：在不新增任何 Render/Compute Pass 与 G-Buffer 目标的前提下，落地 3D 实体旋转、解析行进波风场与实体力场核、`PointLight` 聚光/挂载扩展、3 层昼/黄昏/夜 LUT 数组、`TileMap` 表面场纹理（湿面破碎高光 + `DebugView::Wetness`）及单标量解析顶点风动。

#### Target Files to Create / Modify

1. **`crates/pppixel-core/src/field.rs`** (Create)
   - **Type / Scope**: 解析空间风场与实体力场核（纯 Rust，零 GPU 依赖）。
   - **Proposed Changes**:
     - 定义 `SpatialFieldConfig { enabled: bool, origin_xz: [f32; 2], direction_xz: [f32; 2], base_strength: f32, strength_scale: f32, wave_speed: f32, gust_amp: f32, gust_freq: f32 }`（全部合理 `Default`）。
     - 定义 `FieldKernelKind { DirectionalPush, WakeVortex, RadialImpulse, TurbulenceZone }`、`FieldEmitter { enabled: bool, kind: FieldKernelKind, local_offset: [f32; 3], radius: f32, strength: f32, lift: f32, swirl: f32, velocity_scale: f32 }` 与 `ResolvedFieldKernel`。
     - 实现 `eval_wind(cfg: &SpatialFieldConfig, pos_xz: [f32; 2], time: f32) -> [f32; 3]`、`collect_active_field_kernels(world: &World) -> Vec<ResolvedFieldKernel>`（硬上限 `16`，按 `entity.id` 升序）及 `sample_spatial_field(cfg, kernels, pos, time) -> [f32; 3]`。

2. **`crates/pppixel-core/src/lib.rs`** & **`crates/pppixel-core/src/physics.rs`** (Modify)
   - **Type / Scope**: 3D 姿态、统一 `PointLight`、`TileMap` 湿度与岸距、`World::step_fixed` 归口。
   - **Proposed Changes**:
     - `lib.rs`：保持 `CURRENT_SCHEMA_VERSION = 3`；导出 `pub mod field;`。
     - `DebugView` 新增 `Wetness`（`as_u32() => 4`）。
     - `Entity` 新增 `#[serde(default)] pub pitch_deg: f32`、`#[serde(default)] pub roll_deg: f32`、`#[serde(default)] pub sway_strength: f32`、`#[serde(default, skip_serializing_if = "Option::is_none")] pub field_emitter: Option<FieldEmitter>`。
     - `WorldTransform` 新增 `pub pitch_deg: f32`、`pub roll_deg: f32`；在 `physics.rs::resolve_entity_world_transform`（及 `physics.rs` 内全部 7 处 `WorldTransform` 构造）升级为 `Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll)` 3D 父子级联，并同步更新 `World::set_entity_parent`（`lib.rs:1334`）使用 3D 四元数逆变换。
     - `PointLight` 新增 `#[serde(default = "default_light_dir")] pub dir: [f32; 3]`、`#[serde(default = "default_cone_180")] pub inner_cone_deg: f32`、`#[serde(default = "default_cone_180")] pub outer_cone_deg: f32`、`#[serde(default, skip_serializing_if = "Option::is_none")] pub attach_entity_id: Option<u32>`、`#[serde(default)] pub local_offset: [f32; 3]`、`#[serde(default = "default_light_dir")] pub local_dir: [f32; 3]`、`#[serde(default = "default_one")] pub wet_specular_boost: f32`。
     - `RenderSettings` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] pub time_of_day: Option<f32>`、`#[serde(default)] pub fog_density: f32`、`#[serde(default = "default_fog_color")] pub fog_color: [f32; 3]`、`#[serde(default)] pub global_wetness: f32`。
     - `TileMap` 新增 `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub wetness: Vec<u8>`，实现 `wetness_at(&self, gx: i32, gy: i32) -> f32`、`set_wetness(&mut self, gx: i32, gy: i32, w: u8)`（惰性分配 `width * height` 并递增 `self.revision`）及 `build_surface_field_rgba8(&self) -> Vec<u8>`（打包 `R = height_y/8`, `G = wetness`, `B = BFS shore_dist`, `A = flags`）。
     - `World` 新增 `#[serde(default)] pub spatial_field: SpatialFieldConfig`、`#[serde(skip)] pub sim_epoch: u64`；在 `World::step_fixed`（及 `World::step` 的固定步循环）中统一同步 `attach_entity_id` 挂载光源位置与朝向。
     - `ScriptCommand` 新增 `SetEntityRotation { id: u32, yaw_deg: f32, pitch_deg: f32, roll_deg: f32 }`、`SetSpatialField { enabled: Option<bool>, strength_scale: Option<f32>, direction_xz: Option<[f32; 2]>, wave_speed: Option<f32> }`、`SetTileWetness { gx: i32, gy: i32, wetness: u8 }`、`SetTimeOfDay { time_of_day: Option<f32> }`，并在 `World::apply_commands`（`lib.rs:1408`）落实。

3. **`crates/pppixel-core/src/style.rs`** (Modify)
   - **Type / Scope**: 3 层昼/黄昏/夜 LUT 烘焙。
   - **Proposed Changes**:
     - `PaletteConfig` 新增 `#[serde(default = "default_dusk_hi")] pub dusk_highlight_shift: [f32; 3]`、`#[serde(default = "default_dusk_sh")] pub dusk_shadow_shift: [f32; 3]`（默认偏冷紫 `[0.76, 0.72, 1.06]`）、`#[serde(default = "default_night_hi")] pub night_highlight_shift: [f32; 3]`、`#[serde(default = "default_night_sh")] pub night_shadow_shift: [f32; 3]`。
     - 新增 `PaletteConfig::build_shading_lut_layers(&self) -> Result<[PaletteShadingLut; 3], String>`，复用既有 `build_shading_lut()` 色带量化逻辑分别烘焙昼/黄昏/夜 3 层。

4. **`crates/pppixel-gfx/src/voxel_gi.rs`**, **`crates/pppixel-gfx/src/shaders.wgsl`**, **`crates/pppixel-gfx/src/pixel_resolve.wgsl`**, **`crates/pppixel-gfx/src/lib.rs`** (Modify)
   - **Type / Scope**: 3D 旋转体素与 GI、`VoxInstanceRaw` 顶点风动、3 层 LUT 数组、统一聚光灯与湿面高光。
   - **Proposed Changes**:
     - `voxel_gi.rs:157`：补充 `WorldTransform` 的 `pitch_deg`/`roll_deg` 并改用 `Quat::from_euler(EulerRot::YXZ, ...)` 旋转体素。
     - `shaders.wgsl` & `gfx/src/lib.rs`：更新 `VoxInstanceRaw`/`VoxInstanceIn` 与 `gbuf_vox_pipeline` 属性至 `@location(3..=6)`；`vs_gbuffer_vox` 执行四元数旋转、法线旋转与解析顶点风动（先 `clamp((pos.y - min_y) / max(height, 0.01), 0.0, 1.0)` 再平方，无 `pow` `NaN`）；`build_entity_voxel_mesh` / `push_box` 支持 3D `Quat` 旋转；`sync_palette_lut` 上传 3 层 `D2Array` LUT；按 `tilemap.revision` 上传 `tile_surface_tex`（`@binding(8)`），并在 `ensure_virtual_size` / `rebuild_resolve_bg` 中保持绑定。
     - `pixel_resolve.wgsl`：绑定 3 层 `palette_lut` 与 `tile_surface_tex`；在 16 光源循环中增加聚光圆锥衰减；在 `wetness > 0.05` 的表面叠加由 `world_pos.xz` 微法线哈希调制的破碎镜面高光（乘 `wet_specular_boost`）；增加 `debug_view == 4`（`DebugView::Wetness`）灰度可视化；按 `effective_time_of_day` 插值相邻 LUT 层。

5. **`crates/pppixel-script/src/lib.rs`**, **`crates/pppixel-cli/src/agent_api.rs`**, **`crates/pppixel-cli/src/main.rs`**, **`crates/pppixel-player/src/window.rs`**, **`crates/pppixel-studio/src/app.rs`** (Modify)
   - **Type / Scope**: Luau `ctx.world`/`ctx.cmd` 绑定、CLI、播放器与 Studio 适配。
   - **Proposed Changes**:
     - `pppixel-script`：在 `build_world_snapshot_table`（`ctx.world`）新增只读 `sample_field(x, y, z) -> (fx, fy, fz)` 并向实体快照表补充 `pitch_deg`/`roll_deg`；在 `build_cmd_table`（`ctx.cmd`）新增 `set_entity_rotation(id, yaw, pitch, roll)`、`set_wind(opts)`、`set_tile_wetness(gx, gy, w)`、`set_time_of_day(t)`；将 `pitch_deg`/`roll_deg`/`spatial_field`/`time_of_day`/挂载光源坐标纳入 `compute_world_state_hash`。
     - `pppixel-cli/src/agent_api.rs` & `main.rs`：`parse_debug_view` 支持 `"wetness"`；`scene transform` 新增 `--pitch F --roll F`；`scene lighting` 新增 `--time-of-day F --global-wetness F`；新增 `scene wind [--enabled B --strength F --dir-x F --dir-z F --wave-speed F]`；更新 `main.rs` 帮助文本。
     - `pppixel-player/src/window.rs:334` & `pppixel-studio/src/app.rs:556`：补齐 `DebugView::Wetness` 枚举分支与检视器中的 `pitch/roll`、`time_of_day`、风场、聚光锥角控件。

#### Phase 1 Verification Plan
- **Compilation & Lint**: `cargo check --workspace --all-targets && cargo clippy --workspace --all-targets -- -D warnings`
- **Unit Tests**:
  - `pppixel_core::field::tests::analytic_wind_phase_delay_and_wake_vortex_symmetry`（验证上风与下风相位差精确等于 `dot(dp, dir) / wave_speed`，`WakeVortex` 两侧切向反向对称且上限截断至 16 核）
  - `pppixel_core::tests::entity_3d_euler_parent_child_and_v3_backward_compat`（验证 v3 JSON 缺失新字段时无损反序列化，3D 父子级联与 `set_entity_parent` 往返误差 `< 1e-4`）
  - `pppixel_core::tests::tilemap_wetness_bounds_and_shore_dist_bfs`（验证 `set_wetness` 递增 `revision`、越界忽略与 `shore_dist` 单调递增）
  - `pppixel_core::style::tests::shading_lut_3_layer_bake_distinct_dusk_cool_shift`（验证黄昏层低亮度色带 B/R 比高于昼层）
- **Headless Render & Static WGSL Validation**:
  - `naga` 校验 `shaders.wgsl` 与 `pixel_resolve.wgsl`；
  - `pppixel-gfx` 无头渲染验证 `DebugView::Lit` 与 `DebugView::Wetness`，断言 `wetness = 255` 区域在聚光灯照射下的平均亮度 `>= 1.15×` 干燥基准。

---

### Phase 2：Pass 2 解析交互水面（Gerstner + 16 涟漪 + 焦散 + 碎光倒影）与 4 点浮力（0 新增 Pass）

**阶段目标**：在现有 Pass 2 内将水/熔岩升级为物理波谱 + 解析涟漪 + 岸距焦散 + 光源斜率碎光倒影，并在 `pppixel-core::World::step_fixed` 中落地与 WGSL 逐位同源的确定性 4 点 CPU 浮力。

#### Target Files to Create / Modify

1. **`crates/pppixel-core/src/water.rs`** (Create)
   - **Type / Scope**: 解析波谱、活跃涟漪队列与确定性 4 点 CPU 浮力。
   - **Proposed Changes**:
     - 定义 `GerstnerWave { dir_xz: [f32; 2], amplitude: f32, wavelength: f32, steepness: f32, speed: f32 }` 与 `ReactiveSurfaceConfig { enabled: bool, water_level_y: f32, caustic_intensity: f32, reflection_vertical_scale: f32, reflection_intensity: f32, foam_shore_width: f32, waves: Vec<GerstnerWave> }`（默认 `reflection_vertical_scale = 0.62`，`waves` 钳制 `<= 4`）。
     - 定义 `RippleImpulse { pos_xz: [f32; 2], age: f32, amplitude: f32, radius: f32, speed: f32, decay: f32 }`（`World::ripples` 硬上限 `16`，超出环形覆写最旧，衰减至 `age > 4.0 / max(decay, 0.25)` 自动回收）。
     - 定义 `BuoyancyBody { enabled: bool, sample_offsets_xz: [[f32; 2]; 4], buoyancy_offset_y: f32, heave_stiffness: f32, tilt_stiffness: f32, damping: f32, max_tilt_deg: f32, splash_vel_threshold: f32, ripple_amplitude: f32 }`（索引约定 `[0]=bow, [1]=stern, [2]=port, [3]=starboard`，`max_tilt_deg` 钳制 `0.0..=25.0`）与 `BuoyancyState { vy: f32, vpitch: f32, vroll: f32 }`。
     - 实现纯函数 `eval_water_height(cfg, ripples, x, z, time) -> f32` 与 `step_water_and_buoyancy(world: &mut World, dt: f32)`（推进涟漪 `age`、回收过期涟漪、按 `entity.id` 升序解算最多 `64` 个 `BuoyancyBody` 的 `y`/`pitch_deg`/`roll_deg`，垂直速度超 `splash_vel_threshold` 时注入 `RippleImpulse`）。

2. **`crates/pppixel-core/src/lib.rs`** (Modify)
   - **Type / Scope**: 水面配置、活跃涟漪、浮力组件与固定步接入。
   - **Proposed Changes**:
     - 导出 `pub mod water;`；`Entity` 新增 `#[serde(default, skip_serializing_if = "Option::is_none")] pub buoyancy: Option<BuoyancyBody>` 与 `#[serde(skip)] pub buoyancy_state: BuoyancyState`。
     - `World` 新增 `#[serde(default)] pub water_surface: ReactiveSurfaceConfig`、`#[serde(default)] pub ripples: Vec<RippleImpulse>`；`World::step_fixed` 在物理步进后调用 `step_water_and_buoyancy(self, fixed_dt)`。
     - `ScriptCommand` 新增 `SpawnWaterRipple { x: f32, z: f32, amplitude: f32, radius: f32 }`，并在 `World::apply_commands` 落实。

3. **`crates/pppixel-gfx/src/pixel_resolve.wgsl`** & **`crates/pppixel-gfx/src/lib.rs`** (Modify)
   - **Type / Scope**: Pass 2 解析水面与熔岩渲染。
   - **Proposed Changes**:
     - `gfx/src/lib.rs`：每帧将 `world.water_surface`（最多 4 阶波）与 `world.ripples`（最多 16 个）写入 `ResolveUniforms`。
     - `pixel_resolve.wgsl`：当 `water_enabled > 0.5` 且 `(primary.flags & 0x02u) != 0u`（水）或 `(primary.flags & 0x04u) != 0u`（熔岩）时：
       - 计算 Gerstner + 活跃涟漪中心差分波面法线 `N_water`；
       - 读取 `tile_surface_tex.b`（`shore_dist`），在浅水区叠加像素量化 Voronoi 焦散与岸边阶梯泡沫；
       - 对 16 盏统一光源中位于水面上方的灯源，沿 `N_water.xz` 斜率将垂直光柱按 `reflection_vertical_scale` 压缩切碎，经 `bayer4` + 3 层 `palette_lut` 量化输出；
       - 当 `water_enabled < 0.5` 时完全保留既有 v3 水/熔岩着色。

4. **`crates/pppixel-script/src/lib.rs`** & **`crates/pppixel-studio/src/app.rs`** (Modify)
   - **Type / Scope**: Luau `ctx.cmd.spawn_ripple`、状态哈希与 Studio 水面控件。
   - **Proposed Changes**:
     - `pppixel-script`：在 `build_cmd_table` 新增 `ctx.cmd.spawn_ripple(x, z, amplitude, radius)`；将 `buoyancy_state` 与 `ripples` 纳入 `compute_world_state_hash`。
     - `pppixel-studio/src/app.rs`：检视器新增 `ReactiveSurfaceConfig` 与 `BuoyancyBody` 开关/参数控件。

#### Phase 2 Verification Plan
- **Compilation & Lint**: `cargo check --workspace --all-targets && cargo clippy --workspace --all-targets -- -D warnings`
- **Unit Tests**:
  - `pppixel_core::water::tests::buoyancy_4_point_deterministic_and_tilt_clamped_25_deg`（验证同输入两次步进 300 帧后 `y`/`pitch_deg`/`roll_deg` 位级一致，倾角严格 `<= 25.0°`，且超 64 体安全截断）
  - `pppixel_core::water::tests::gerstner_4_wave_and_16_ripple_ring_quotas`（验证超 4 阶波与超 16 涟漪安全钳制/环形覆写）
- **Headless Render & Static WGSL Validation**:
  - `naga` 校验更新后的 `pixel_resolve.wgsl`；
  - `pppixel-gfx` 无头测试：构建水域 + 岸边点光源场景，断言水源正下方像素 ROI 平均亮度 `>= 1.25×` 无灯基准，且注入 `RippleImpulse` 后波面像素与静止帧存在非零差异。

---

### Phase 3：60 Hz 无竞态 GPU Compute 粒子、`sim_epoch` 重置与多帧无头验收（+1 可选 Compute Pass）

**阶段目标**：新增 1 个可选 Pass 0b GPU Compute 粒子模拟通道（`<= 32_768` 粒子、零原子写、Pass 3 硬件深度遮挡），落地 `sim_epoch` 重置契约、`render capture --frames N --seed S`、可选 Luau 编排库与综合 E2E 验收。

#### Target Files to Create / Modify

1. **`crates/pppixel-core/src/particle.rs`** & **`crates/pppixel-core/src/lib.rs`** (Modify)
   - **Type / Scope**: 粒子运行模式扩展与配额钳制。
   - **Proposed Changes**:
     - `particle.rs`：新增 `ParticleSimMode { LegacyAnalytic, GpuStateful }`（默认 `LegacyAnalytic`）；`ParticleEmitter` 新增（均 `#[serde(default)]`，`from_preset` 统一展开默认基础字段）：`sim_mode: ParticleSimMode`、`max_particles: u32`（钳制 `<= 32_768`）、`drag: f32`、`wind_sensitivity: f32`、`restitution: f32`、`max_bounces: u8`、`lift_threshold: f32`、`tumble_speed: f32`、`backface_shade_delta: f32`、`palette_ramps: Vec<u8>`。
     - `lib.rs`：`ScriptCommand` 新增 `SpawnParticleBurst { emitter_id: u32, count: u32, pos: Option<[f32; 3]> }`；`ScriptCommand::SetEmitter` 对 `GpuStateful` 发射器将 `count` 钳制至 `1..=32_768` 更新 `max_particles`（对 `LegacyAnalytic` 保持 `1..=200`）。

2. **`crates/pppixel-gfx/src/particles_sim.wgsl`** & **`crates/pppixel-gfx/src/particles_render.wgsl`** (Create)
   - **Type / Scope**: 60 Hz 无原子 Compute 粒子模拟与 Pass 3 实例化 3D 翻滚渲染着色器。
   - **Proposed Changes**:
     - `particles_sim.wgsl`（`@workgroup_size(64)`）：读取 `ParticleSimUniforms`、`EmitterDescBuf[16]`、`FieldKernelGpu[16]`、`tile_surface_tex`（高度 `R` 通道）与可选 `voxel_gi_occ_r32u`（仅当 `gi_enabled == 1`）；1 线程独占 1 个 `GpuParticle`，执行 60 Hz 积分、确定性 PCG32 重生、地形弹跳/休眠与风压再起飞（零 storage atomic）。
     - `particles_render.wgsl`：按 `instance_index` 读 `ParticleBuffer`（只读 storage），用 `(yaw, pitch, roll)` 正交基构建 3D 像素片 Quad；当屏幕短轴投影 `< 0.35 px` 时将顶点退化至裁剪外剔除；片元按正反面明暗偏移查 3 层 `palette_lut` 数组输出，由 Pass 3 硬件 `resolved_depth_view` 执行 Early-Z 遮挡测试。

3. **`crates/pppixel-gfx/src/gpu_particles.rs`** (Create) & **`crates/pppixel-gfx/src/lib.rs`** (Modify)
   - **Type / Scope**: `GpuParticlePass` 资源管理、`sim_epoch` 重置、热重载与 Pass 0b / Pass 3 接入。
   - **Proposed Changes**:
     - `gpu_particles.rs`：管理 `32_768 × 64B`（2.0 MB）`ParticleBuffer`、发射器切片分配（按 `emitter.id` 升序，超总池截断）、`reset(queue, seed)` 与 `encode_step(encoder, ...)`；公开 `step_gpu_sim_only(&mut self, device, queue, world, steps: u32, seed: u64)` 供无头多帧预热使用。
     - `gfx/src/lib.rs`：在 `build_particle_emitter_mesh` 跳过 `sim_mode == ParticleSimMode::GpuStateful` 发射器；检测 `world.sim_epoch` 变更时自动重置 GPU 粒子缓冲；`HotReloadShaderKind` 新增 `ParticlesSim` 与 `ParticlesRender`；无 `GpuStateful` 发射器时跳过 Pass 0b 与粒子 Draw。

4. **`crates/pppixel-script/src/lib.rs`**, **`crates/pppixel-cli/src/agent_api.rs`**, **`crates/pppixel-cli/src/headless.rs`**, **`crates/pppixel-cli/src/daemon.rs`**, **`crates/pppixel-cli/src/main.rs`** (Modify)
   - **Type / Scope**: Luau 爆发 API、`render capture --frames N --seed S`（直连与守护进程双支持）及轻量 Luau 编排库。
   - **Proposed Changes**:
     - `pppixel-script`：在 `build_cmd_table` 新增 `ctx.cmd.spawn_particle_burst(emitter_id, count, x, y, z)`；提供可选内嵌/示例辅助脚本 `scripts/lib/sequencer.luau`（线性/SmoothStep 关键帧求值，零 Rust 内核侵入）。
     - `pppixel-cli`：`CaptureOptions` 新增 `frames: u32`（默认 `0`）与 `seed: u64`（默认 `1`）；`cmd_render_capture` 保留 `loaded.script_source` 并在 `HeadlessRenderer::capture_world` / `daemon.rs` 中先按 `seed` 重置 `sim_epoch` 并确定性步进 `frames` 帧（CPU `step_world_fixed` / `World::step_fixed` + GPU `step_gpu_sim_only`），再执行最终帧完整渲染与 PNG 导出；同步更新 `main.rs` 帮助文本。

5. **`crates/pppixel-studio/src/session.rs`**, **`crates/pppixel-studio/src/app.rs`**, **`crates/pppixel-player/src/window.rs`** (Modify)
   - **Type / Scope**: Studio WGSL 分类热重载、试玩回滚 `sim_epoch` 递增与播放器集成。
   - **Proposed Changes**:
     - `pppixel-studio/src/session.rs:79`（`classify_wgsl_shader_kind`）：新增 `"particles_sim"` → `HotReloadShaderKind::ParticlesSim` 与 `"particles_render"` → `HotReloadShaderKind::ParticlesRender`；进入/退出试玩模式时递增 `self.world.sim_epoch`。
     - `pppixel-studio/src/app.rs`：粒子检视器新增 `sim_mode`（Legacy / GPU Stateful）与核心物理参数控件。
     - `pppixel-player/src/window.rs`：加载场景时递增 `sim_epoch`，保持既有固定步循环调用 `step_world_fixed`（有脚本）或 `world.step`（无脚本，其内部已统一驱动 `World::step_fixed`），彻底避免双步进。

6. **`crates/pppixel-cli/tests/v4_living_world_e2e.rs`** (Create)
   - **Type / Scope**: V4 全栈确定性与无头渲染 E2E 测试套件（面向软件 GPU CI 优化，`< 10 s`）。
   - **Proposed Changes**:
     - 构建综合 V4 测试工程（风场 + 移动 `WakeVortex` 实体 + `2_048` GPU 粒子 + 水域与 4 点浮力小船 + 2 盏挂载聚光灯 + 湿石板 Tile + Luau 时段过渡脚本）；
     - 校验 `sim verify --frames 120 --seed 77 --repeat 2` 两次 `state_hash` 相等；
     - 校验 `render capture --frames 24 --seed 77 --width 480 --height 270` 两次运行产出字节级一致像素哈希且非空白；
     - 校验 `classify_wgsl_shader_kind` 对 `particles_sim.wgsl` / `particles_render.wgsl` 的路由与错误 WGSL 热重载安全回滚；
     - 校验 v3 四个模板（`arpg`/`tactics`/`platformer`/`night_raid`）通过既有加载与仿真测试。

#### Phase 3 Verification Plan
- **Compilation & Lint**: `cargo build --workspace && cargo clippy --workspace --all-targets -- -D warnings`
- **Unit & Integration Tests**: `cargo test --workspace`（覆盖全 7 crates、全部 6 项配额断言、`naga` 校验 `particles_sim.wgsl`/`particles_render.wgsl`、`size_of::<GpuParticle>() == 64`、以及 `v4_living_world_e2e`）
- **CLI Determinism & Capture Commands**（示例工程目录 `<proj>`）：
  - `cargo run -p pppixel-cli --bin pppixel -- --project <proj> sim verify --frames 180 --seed 77 --repeat 2 --json`（自动断言两次 `state_hash` 一致）
  - `cargo run -p pppixel-cli --bin pppixel -- --project <proj> render capture --frames 24 --seed 77 --width 480 --height 270 --out captures/v4_verify.png`（生成验收 PNG 供人工目视核查像素锐利度、水面碎光与湿面高光）

---

*Drafted with EGM*
