use std::path::PathBuf;

use glam::{Vec2, Vec3};
use image::{Rgba, RgbaImage};
use pppixel_baker::atlas::{AtlasColorPlane, AtlasPageBuilder};
use pppixel_baker::tier0_png::build_tier0_surface;
use pppixel_baker::tier2_blueprint::{bake_tier2_blueprint, Blueprint25D, ElevationBand};
use pppixel_baker::{finalize_raw_asset, BakerConfig, FinalizeAssetInput, RawSurface25D};
use pppixel_core::{
    encode_oct_normal_rg8, AnimFsmState, AssetRegistry, BodyKind, Camera25DConfig, Collider2D,
    CompiledTileSet, EngineError, Facing8,
    FieldKernel25D, FieldKernelKind, GroupTintOverride, MultiLayerTileMap, ParticleBurst25D,
    ParticleEmitter25D, PointLight25D, SceneSwatchTable, SemanticGroup, SimEntity, SimWorld,
    SocketDef, StyleDnaV5, SurfaceEncoding, SwatchEntry, TileLayer, TimeOfDay, UiIntent,
    ViewportTransform, WaterRipple, WaterZone25D, WindFieldConfig, WorldPos25D,
};
use pppixel_gfx::{
    create_offscreen_target, readback_rgba8_texture, AtlasPageColorInput, AtlasPageUpload,
    DebugViewMode, FontAtlas, NineSliceStyle, RenderFrameInput, Renderer25D, RichTextSpan, UiNode,
    UiPointerResult, BUILTIN_CJK_PIXEL_FONT_BYTES, BUILTIN_CJK_PIXEL_FONT_LICENSE, LAYER_TAG_BODY,
    LAYER_TAG_CANOPY, LAYER_TAG_GROUND, MAX_GPU_PARTICLES_25D,
};

fn save_rgba_png(name: &str, w: u32, h: u32, rgba: Vec<u8>) {
    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
    let _ = std::fs::create_dir_all(&out_dir);
    let img = RgbaImage::from_raw(w, h, rgba).expect("valid rgba buffer dimensions");
    img.save(out_dir.join(name))
        .expect("save gate2 gpu acceptance png");
}

fn upload_baker_atlas(
    renderer: &mut Renderer25D,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    builder: &AtlasPageBuilder,
) {
    let uploads: Vec<AtlasPageUpload<'_>> = builder
        .pages
        .iter()
        .map(|p| AtlasPageUpload {
            width: p.width,
            height: p.height,
            color: match &p.color {
                AtlasColorPlane::Indexed16(s) => AtlasPageColorInput::Indexed16(s),
                AtlasColorPlane::DirectRgba8(s) => AtlasPageColorInput::DirectRgba8(s),
            },
            normal_mat_rgba: &p.normal_mat_rgba,
            height_u8: &p.height_u8,
        })
        .collect();
    renderer
        .atlas
        .upload_pages(device, queue, &uploads)
        .expect("upload atlas pages");
}

fn build_harbor_tavern_asset() -> (Blueprint25D, RgbaImage) {
    let bp = Blueprint25D {
        key: "harbor_tavern".into(),
        canvas_width: 96,
        canvas_height: 84,
        pivot_px: [48.0, 82.0],
        height_scale: 3.4,
        footprint_collider: Collider2D::Aabb {
            half_extents: [1.45, 0.72],
        },
        bands: vec![
            ElevationBand {
                name: "stone_base".into(),
                x: 8,
                y: 48,
                width: 80,
                height: 36,
                base_h: 16,
                top_h: 96,
                is_canopy: false,
                semantic_group: SemanticGroup::Stone,
                material_id: 2,
                surface_profile: Default::default(),
            },
            ElevationBand {
                name: "timber_upper".into(),
                x: 12,
                y: 30,
                width: 72,
                height: 22,
                base_h: 96,
                top_h: 158,
                is_canopy: false,
                semantic_group: SemanticGroup::Wood,
                material_id: 1,
                surface_profile: Default::default(),
            },
            ElevationBand {
                name: "overhanging_roof".into(),
                x: 2,
                y: 4,
                width: 92,
                height: 34,
                base_h: 156,
                top_h: 248,
                is_canopy: true,
                semantic_group: SemanticGroup::Wood,
                material_id: 1,
                surface_profile: Default::default(),
            },
        ],
        sockets: vec![SocketDef {
            name: "door_lantern".into(),
            offset_px: [0.0, -24.0],
            z_offset: 1.8,
        }],
    };

    let mut img = RgbaImage::from_pixel(96, 84, Rgba([0, 0, 0, 0]));
    // Stone foundation with masonry joints
    for y in 48..84u32 {
        for x in 8..88u32 {
            let mortar = (y % 6 == 0) || ((x + (y / 6) * 5) % 10 == 0);
            let c = if mortar {
                [86, 88, 96, 255]
            } else {
                [128, 126, 122, 255]
            };
            img.put_pixel(x, y, Rgba(c));
        }
    }
    // Arched wooden doorway
    for y in 58..84u32 {
        for x in 40..56u32 {
            let plank = if x % 4 == 0 { 88 } else { 116 };
            img.put_pixel(x, y, Rgba([plank, 74, 46, 255]));
        }
    }
    // Timber wall + warm lit tavern windows
    for y in 30..52u32 {
        for x in 12..84u32 {
            let beam = x % 18 < 2 || y == 30 || y == 50;
            let win_l = (20..34).contains(&x) && (35..46).contains(&y);
            let win_r = (62..76).contains(&x) && (35..46).contains(&y);
            let c = if win_l || win_r {
                [242, 198, 108, 255]
            } else if beam {
                [94, 62, 40, 255]
            } else {
                [178, 158, 130, 255]
            };
            img.put_pixel(x, y, Rgba(c));
        }
    }
    // Terracotta shingled roof (canopy overhang)
    for y in 4..38u32 {
        for x in 2..94u32 {
            let shingle = ((x + (y / 4) * 3) % 6 == 0) || (y % 4 == 0);
            let c = if shingle {
                [126, 46, 38, 255]
            } else {
                [168, 66, 52, 255]
            };
            img.put_pixel(x, y, Rgba(c));
        }
    }
    (bp, img)
}

fn build_knight_sprite() -> RgbaImage {
    let mut img = RgbaImage::from_pixel(24, 32, Rgba([0, 0, 0, 0]));
    // Steel helmet
    for y in 3..12u32 {
        for x in 8..16u32 {
            let visor = y == 8 && (9..15).contains(&x);
            let c = if visor {
                [34, 42, 58, 255]
            } else {
                [188, 198, 214, 255]
            };
            img.put_pixel(x, y, Rgba(c));
        }
    }
    // Crimson cape + cuirass
    for y in 12..25u32 {
        for x in 6..18u32 {
            let chest = (9..15).contains(&x) && (12..21).contains(&y);
            let c = if chest {
                [162, 174, 192, 255]
            } else {
                [194, 48, 56, 255]
            };
            img.put_pixel(x, y, Rgba(c));
        }
    }
    // Boots
    for y in 25..31u32 {
        for x in 8..11u32 {
            img.put_pixel(x, y, Rgba([78, 58, 44, 255]));
        }
        for x in 13..16u32 {
            img.put_pixel(x, y, Rgba([78, 58, 44, 255]));
        }
    }
    // Bright steel sword on right side
    for y in 9..24u32 {
        img.put_pixel(19, y, Rgba([224, 236, 248, 255]));
    }
    img
}

fn build_quay_tileset_surface() -> RawSurface25D {
    // 2 seamless flat ground tiles side-by-side (32x24 each -> 64x24):
    // tile 1 = stone cobble quay, tile 2 = weathered wooden dock planks with subtle mortar/plank micro-relief.
    let (w, h) = (64u32, 24u32);
    let n = (w * h) as usize;
    let mut albedo_rgba = vec![[0u8; 4]; n];
    let mut normal_rg = vec![[128u8, 128u8]; n];
    let mut mat_id = vec![2u8; n];
    let emissive_flags = vec![0u8; n];
    let mut height_u8 = vec![200u8; n];
    let mut semantic_group = vec![SemanticGroup::Stone; n];

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) as usize;
            if x < 32 {
                // Stone cobble plaza: flat upward normal with gentle brick-edge bevels
                let row = y / 8;
                let bx = (x + row * 6) % 10;
                let by = y % 8;
                let seam = by == 0 || bx == 0;
                let stone_hash = ((x / 10) * 13 + row * 29) % 5;
                let shade: i16 = match stone_hash {
                    0 => -6,
                    1 => 4,
                    2 => -2,
                    3 => 7,
                    _ => 0,
                };
                albedo_rgba[idx] = if seam {
                    [68, 66, 68, 255]
                } else {
                    [
                        (104 + shade).clamp(0, 255) as u8,
                        (99 + shade).clamp(0, 255) as u8,
                        (94 + shade).clamp(0, 255) as u8,
                        255,
                    ]
                };
                let nx = if bx == 1 {
                    -0.18
                } else if bx == 9 {
                    0.18
                } else {
                    0.0
                };
                let ny = if by == 1 {
                    -0.18
                } else if by == 7 {
                    0.18
                } else {
                    0.0
                };
                normal_rg[idx] = encode_oct_normal_rg8(Vec3::new(nx, ny, 1.0).normalize());
                height_u8[idx] = if seam { 120 } else { 210 };
                mat_id[idx] = 2; // stone
                semantic_group[idx] = SemanticGroup::Stone;
            } else {
                // Wooden dock planks bordering the harbor water
                let lx = x - 32;
                let py = y % 6;
                let plank = y / 6;
                let seam = py == 0 || (lx == 16 && plank % 2 == 0) || (lx == 4 && plank % 2 == 1);
                let grain = if (lx + plank * 5) % 7 == 0 { -5i16 } else { 0 };
                let edge_lip = y >= 21;
                albedo_rgba[idx] = if seam {
                    [58, 40, 28, 255]
                } else if edge_lip {
                    [82, 58, 38, 255]
                } else {
                    [
                        (114 + grain).clamp(0, 255) as u8,
                        (84 + grain).clamp(0, 255) as u8,
                        (56 + grain).clamp(0, 255) as u8,
                        255,
                    ]
                };
                let ny = if edge_lip {
                    0.35
                } else if py == 1 {
                    -0.15
                } else if py == 5 {
                    0.15
                } else {
                    0.0
                };
                normal_rg[idx] = encode_oct_normal_rg8(Vec3::new(0.0, ny, 1.0).normalize());
                height_u8[idx] = if seam { 110 } else if edge_lip { 160 } else { 220 };
                mat_id[idx] = 1; // wood
                semantic_group[idx] = SemanticGroup::Wood;
            }
        }
    }

    RawSurface25D {
        width: w,
        height: h,
        albedo_rgba,
        normal_rg,
        mat_id,
        emissive_flags,
        height_u8,
        semantic_group,
        pivot_px: [0.0, 0.0],
        height_scale: 0.04,
    }
}

fn build_arpg_cjk_hud(tavern_world: WorldPos25D, knight_world: WorldPos25D) -> Vec<UiNode> {
    let mut status_panel = UiNode::panel("hud_status", NineSliceStyle::default());
    status_panel.screen_offset = Some([20, 18]);
    status_panel.width_px = Some(300.0);
    status_panel.children = vec![
        UiNode::label("hero_title", "海港骑士 · 等级 12", 24, [252, 224, 152, 255]),
        UiNode::label("hp_text", "生命 180 / 200", 12, [240, 236, 228, 255]),
        UiNode::progress_bar("hp_bar", 260.0, 14.0, 0.90, [212, 56, 64, 255]),
        UiNode::label("mp_text", "法力 85 / 120", 12, [214, 232, 252, 255]),
        UiNode::progress_bar("mp_bar", 260.0, 12.0, 0.71, [54, 148, 236, 255]),
    ];

    let mut quest_panel = UiNode::panel("hud_quest", NineSliceStyle::default());
    quest_panel.screen_offset = Some([920, 18]);
    quest_panel.width_px = Some(336.0);
    quest_panel.children = vec![
        UiNode::label("quest_header", "当前任务 · 潮汐灯塔", 24, [120, 226, 255, 255]),
        UiNode::rich_text(
            "quest_body",
            vec![
                RichTextSpan {
                    text: "前往".into(),
                    color: [232, 230, 224, 255],
                },
                RichTextSpan {
                    text: "海港酒馆".into(),
                    color: [255, 208, 108, 255],
                },
                RichTextSpan {
                    text: "与老板娘对话，调查港口夜雾与深海遗物。".into(),
                    color: [232, 230, 224, 255],
                },
            ],
            12,
        ),
    ];

    let mut skill_bar = UiNode::panel("hud_skills", NineSliceStyle::default());
    skill_bar.screen_offset = Some([420, 646]);
    skill_bar.row = true;
    skill_bar.gap_px = 10.0;
    skill_bar.children = vec![
        UiNode::button(
            "btn_slash",
            "[1] 裂潮斩击",
            12,
            UiIntent {
                kind: "skill".into(),
                payload: "slash".into(),
            },
        ),
        UiNode::button(
            "btn_dodge",
            "[2] 翻滚闪避",
            12,
            UiIntent {
                kind: "skill".into(),
                payload: "dodge".into(),
            },
        ),
        UiNode::button(
            "btn_bag",
            "[I] 装备背包",
            12,
            UiIntent {
                kind: "equip_item".into(),
                payload: "0".into(),
            },
        ),
    ];

    let mut tavern_tag = UiNode::panel("world_tavern_tag", NineSliceStyle::default());
    tavern_tag.padding_px = 4.0;
    tavern_tag.world_anchor = Some((
        WorldPos25D::new(tavern_world.x, tavern_world.y, tavern_world.z + 3.2),
        [-56, -18],
    ));
    tavern_tag.children = vec![UiNode::label(
        "tavern_name",
        "海港酒馆",
        12,
        [255, 226, 148, 255],
    )];

    let mut hero_tag = UiNode::label("hero_tag", "主角", 12, [132, 240, 255, 255]);
    hero_tag.world_anchor = Some((
        WorldPos25D::new(knight_world.x, knight_world.y, knight_world.z + 1.3),
        [-12, -16],
    ));

    vec![status_panel, quest_panel, skill_bar, tavern_tag, hero_tag]
}

#[test]
fn native_cjk_ui_zero_missing_glyphs_layout_and_intents() {
    #[cfg(feature = "shader-validation")]
    pppixel_gfx::validate_all_wgsl_shaders().expect("all 8 WGSL shaders must validate under naga");

    let (device, queue, _info) =
        pollster::block_on(Renderer25D::create_headless_device()).expect("headless wgpu device");
    let cam = Camera25DConfig::default();
    let mut renderer = Renderer25D::new(&device, &cam, wgpu::TextureFormat::Rgba8UnormSrgb)
        .expect("init renderer");

    // Verify zero missing glyphs across 150+ common ARPG Chinese characters.
    let sample_cjk = "海港酒馆灯塔潮汐骑士勇者剑士法师弓手生命法力体力耐力经验等级属性攻击防御暴击闪避格挡斩击突刺火球冰霜雷电治疗药剂装备背包仓库商店铁匠铺老板娘商人守卫任务主线支线地图坐标传送确认取消返回关闭保存读取设置音量画质帧率手柄键盘鼠标对话选择接受完成失败奖励金币银币宝石遗物深海迷雾渔船码头栈桥屋檐窗口木箱石墙火把灯笼阴影倒影波浪微风粒子效果渲染管线确定性仿真存档";
    for ch in sample_cjk.chars() {
        assert!(
            renderer.pass_ui.fonts.has_glyph(ch),
            "built-in CJK pixel font missing common glyph '{ch}'"
        );
    }

    let vp = ViewportTransform::new(cam, Vec2::new(8.0, 5.5), 1280, 720);
    let hud = build_arpg_cjk_hud(
        WorldPos25D::new(8.0, 4.8, 0.0),
        WorldPos25D::new(8.0, 6.2, 0.0),
    );
    let (w, h, ui_rgba) = renderer
        .capture_ui(&device, &queue, [1280, 720], Some(&vp), &hud)
        .expect("capture_ui");
    assert_eq!((w, h), (1280, 720));
    assert_eq!(
        renderer.pass_ui.fonts.missing_glyph_hits, 0,
        "must have zero missing CJK glyph boxes"
    );
    let opaque_ui_pixels = ui_rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 200).count();
    assert!(
        opaque_ui_pixels > 8000,
        "UI capture should render crisp panels & CJK text, got {opaque_ui_pixels} opaque px"
    );
    // Transparent background outside panels must stay alpha == 0 for clean layered capture.
    assert_eq!(ui_rgba[(360 * 1280 + 640) * 4 + 3], 0);

    // Presentation focus cycling & click intent emission (isolated from SimWorld).
    let elements = renderer.last_ui_elements.clone();
    assert_eq!(renderer.pass_ui.presentation.focused_id, None);
    renderer.pass_ui.presentation.cycle_focus(&elements, 1);
    assert_eq!(
        renderer.pass_ui.presentation.focused_id.as_deref(),
        Some("btn_slash"),
        "initial cycle_focus(+1) from None must select the first button, not skip it"
    );
    renderer.pass_ui.presentation.focused_id = None;
    renderer.pass_ui.presentation.cycle_focus(&elements, -1);
    assert_eq!(
        renderer.pass_ui.presentation.focused_id.as_deref(),
        Some("btn_bag"),
        "initial cycle_focus(-1) from None must select the last button"
    );
    let slash_btn = elements
        .iter()
        .find(|e| e.id == "btn_slash")
        .expect("btn_slash laid out");
    let ptr = renderer.pass_ui.presentation.handle_pointer(
        &elements,
        slash_btn.rect.x + 4,
        slash_btn.rect.y + 4,
        true,
    );
    assert!(ptr.consumed);
    assert!(matches!(ptr.intent, Some(UiIntent { ref kind, .. }) if kind == "skill"));

    // OFL 1.1 license notice is bundled and non-empty.
    assert!(BUILTIN_CJK_PIXEL_FONT_LICENSE.contains("SIL OPEN FONT LICENSE"));
    assert!(BUILTIN_CJK_PIXEL_FONT_LICENSE.contains("TakWolf"));
    assert!(BUILTIN_CJK_PIXEL_FONT_LICENSE.contains("Fusion Pixel"));

    // Translucent NineSliceStyle::default() interior preserves alpha (232) without stacking opaque border rects underneath.
    let mut translucent_panel = UiNode::panel("translucent_check", NineSliceStyle::default());
    translucent_panel.width_px = Some(80.0);
    translucent_panel.height_px = Some(48.0);
    translucent_panel.screen_offset = Some([20, 20]);
    let (_, _, trans_rgba) = renderer
        .capture_ui(&device, &queue, [160, 120], None, &[translucent_panel])
        .expect("capture translucent panel");
    let border_alpha = trans_rgba[(20 * 160 + 20) * 4 + 3];
    let center_alpha = trans_rgba[(44 * 160 + 60) * 4 + 3];
    assert_eq!(border_alpha, 255, "outer border must remain opaque");
    assert!(
        center_alpha.abs_diff(232) <= 2,
        "translucent nine-slice center alpha must stay ~232 (not forced to 255 by stacked border rects), got {center_alpha}"
    );

    // CSS Grid layout (`grid_columns = Some(2)`) positions 4 inventory cells into a 2x2 grid.
    let mut grid_panel = UiNode::panel("inv_grid", NineSliceStyle::default());
    grid_panel.grid_columns = Some(2);
    grid_panel.padding_px = 6.0;
    grid_panel.gap_px = 4.0;
    grid_panel.screen_offset = Some([10, 10]);
    for idx in 0..4u32 {
        let mut cell = UiNode::panel(format!("slot_{idx}"), NineSliceStyle::default());
        cell.width_px = Some(32.0);
        cell.height_px = Some(32.0);
        grid_panel.children.push(cell);
    }
    let (_, _, _) = renderer
        .capture_ui(&device, &queue, [160, 160], None, &[grid_panel])
        .expect("capture 2x2 grid ui");
    let find_rect = |id: &str| {
        renderer
            .last_ui_elements
            .iter()
            .find(|e| e.id == id)
            .expect("grid cell laid out")
            .rect
    };
    let s0 = find_rect("slot_0");
    let s1 = find_rect("slot_1");
    let s2 = find_rect("slot_2");
    let s3 = find_rect("slot_3");
    assert_eq!(s0.y, s1.y, "slot_0 and slot_1 must share row 0");
    assert!(s1.x > s0.x, "slot_1 must be to the right of slot_0");
    assert_eq!(s0.x, s2.x, "slot_0 and slot_2 must share column 0");
    assert!(s2.y > s0.y, "slot_2 must be below slot_0");
    assert_eq!((s3.x, s3.y), (s1.x, s2.y), "slot_3 must align at (col 1, row 1)");

    // Wrapped RichText with explicit newline expands height accurately inside a narrow fixed-width panel.
    let mut narrow_panel = UiNode::panel("narrow_wrap", NineSliceStyle::default());
    narrow_panel.width_px = Some(130.0);
    narrow_panel.screen_offset = Some([20, 20]);
    narrow_panel.children.push(UiNode::rich_text(
        "wrapped_cjk",
        vec![
            RichTextSpan {
                text: "深港酒馆任务简报：请前往南岸码头巡查暗潮异动。".into(),
                color: [248, 236, 208, 255],
            },
            RichTextSpan {
                text: "\n第二行：警惕潮汐祭坛守卫。".into(),
                color: [255, 198, 96, 255],
            },
        ],
        16,
    ));
    let (_, _, _) = renderer
        .capture_ui(&device, &queue, [320, 240], None, &[narrow_panel])
        .expect("capture wrapped rich text ui");
    let wrapped_el = renderer
        .last_ui_elements
        .iter()
        .find(|e| e.id == "wrapped_cjk")
        .expect("wrapped_cjk laid out");
    let panel_el = renderer
        .last_ui_elements
        .iter()
        .find(|e| e.id == "narrow_wrap")
        .expect("narrow_wrap laid out");
    let single_line_h = renderer.pass_ui.fonts.line_height_px(16);
    assert!(
        wrapped_el.rect.height >= single_line_h * 3,
        "wrapped RichText must expand vertically across multiple lines, got {} (line_h={single_line_h})",
        wrapped_el.rect.height
    );
    assert!(panel_el.rect.height >= wrapped_el.rect.height);

    // Opaque NineSlicePanel blocks pointer click-through to buttons behind it.
    let mut under_btn = UiNode::button(
        "under_btn",
        "底层按钮",
        16,
        UiIntent {
            kind: "under".into(),
            payload: "0".into(),
        },
    );
    under_btn.screen_offset = Some([20, 20]);
    let mut cover_panel = UiNode::panel("cover_panel", NineSliceStyle::default());
    cover_panel.width_px = Some(220.0);
    cover_panel.height_px = Some(80.0);
    cover_panel.screen_offset = Some([16, 16]);
    let (_, _, _) = renderer
        .capture_ui(&device, &queue, [320, 240], None, &[under_btn, cover_panel])
        .expect("capture occluded button ui");
    let occluded_hit = renderer.pass_ui.presentation.handle_pointer(
        &renderer.last_ui_elements,
        40,
        36,
        true,
    );
    assert_eq!(
        occluded_hit,
        UiPointerResult {
            consumed: true,
            intent: None,
        },
        "opaque top panel must consume click and block button beneath"
    );

    // UiWidgetKind::Icon rendering + scrollable panel scissor clipping & scroll offset hit-testing.
    let mut icon_rgba = Vec::with_capacity(16 * 16 * 4);
    for _ in 0..(16 * 16) {
        icon_rgba.extend_from_slice(&[255, 64, 32, 255]);
    }
    renderer
        .pass_ui
        .set_icon_atlas_rgba(&device, &queue, 16, 16, &icon_rgba)
        .expect("upload icon atlas");
    let mut scroll_panel = UiNode::panel("scroll_box", NineSliceStyle::default());
    scroll_panel.width_px = Some(160.0);
    scroll_panel.height_px = Some(48.0);
    scroll_panel.padding_px = 4.0;
    scroll_panel.gap_px = 4.0;
    scroll_panel.scrollable = true;
    scroll_panel.screen_offset = Some([16, 16]);
    scroll_panel.children.push(UiNode::icon(
        "sword_icon",
        24.0,
        24.0,
        [0.0, 0.0],
        [1.0, 1.0],
        [255, 255, 255, 255],
    ));
    scroll_panel.children.push(UiNode::label(
        "spacer_lbl",
        "滚动占位行",
        16,
        [220, 220, 220, 255],
    ));
    scroll_panel.children.push(UiNode::button(
        "scrolled_btn",
        "底部操作",
        16,
        UiIntent {
            kind: "scroll_click".into(),
            payload: "1".into(),
        },
    ));
    let (_, _, scroll_rgba) = renderer
        .capture_ui(&device, &queue, [320, 240], None, &[scroll_panel.clone()])
        .expect("capture scroll icon ui");
    // Reddish icon pixels must appear inside the scroll viewport.
    let icon_red_px = scroll_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 200 && p[0] > 200 && p[1] < 100)
        .count();
    assert!(icon_red_px >= 200, "icon quad must render red pixels, got {icon_red_px}");
    // Clipped button outside the 48px viewport must NOT accept pointer clicks before scrolling.
    let unclipped_btn = renderer
        .last_ui_elements
        .iter()
        .find(|e| e.id == "scrolled_btn")
        .expect("scrolled_btn exists");
    let pre_scroll = renderer.pass_ui.presentation.handle_pointer(
        &renderer.last_ui_elements,
        unclipped_btn.rect.x + 8,
        unclipped_btn.rect.y + 8,
        true,
    );
    assert!(
        pre_scroll.intent.is_none(),
        "button clipped outside scroll viewport must not fire click intent"
    );
    // Scroll down so scrolled_btn enters viewport; clicking inside viewport now fires intent.
    renderer
        .pass_ui
        .presentation
        .scroll_offsets
        .insert("scroll_box".into(), 44);
    let (_, _, _) = renderer
        .capture_ui(&device, &queue, [320, 240], None, &[scroll_panel])
        .expect("capture scrolled ui");
    let scrolled_btn = renderer
        .last_ui_elements
        .iter()
        .find(|e| e.id == "scrolled_btn")
        .expect("scrolled_btn laid out after scroll");
    let clip = scrolled_btn.clip_rect.expect("scrolled_btn has clip_rect");
    let click_y = scrolled_btn.rect.y.max(clip.y) + 4;
    let post_scroll = renderer.pass_ui.presentation.handle_pointer(
        &renderer.last_ui_elements,
        scrolled_btn.rect.x + 8,
        click_y,
        true,
    );
    assert!(
        matches!(post_scroll.intent, Some(UiIntent { ref kind, .. }) if kind == "scroll_click"),
        "scrolled-into-view button must fire click intent"
    );

    // FontAtlas 64x64 LRU compaction + oversized glyph guard + replace_font_bytes.
    let mut tiny_atlas =
        FontAtlas::from_bytes_with_size(&device, BUILTIN_CJK_PIXEL_FONT_BYTES, 64)
            .expect("create tiny 64x64 FontAtlas");
    let oversized = tiny_atlas.get_or_rasterize(&queue, '港', 96);
    assert_eq!(oversized.width, 0, "oversized glyph must return empty glyph safely");
    let sample_chars: Vec<char> = "深港酒馆暗潮剑术生命耐力重斩旋风格挡药水仓库任务地图系统设置0123456789"
        .chars()
        .collect();
    for chunk in sample_chars.chunks(6) {
        tiny_atlas.begin_frame();
        let pairs: Vec<(char, u16)> = chunk.iter().map(|&c| (c, 16)).collect();
        tiny_atlas.prepare_glyphs(&queue, &pairs);
        for &(ch, sz) in &pairs {
            let g = tiny_atlas.get_or_rasterize(&queue, ch, sz);
            assert!(g.width > 0, "active-frame glyph {ch} must be rasterized after compaction");
            assert!(g.uv_min[0] >= 0.0 && g.uv_max[0] <= 1.0);
            assert!(g.uv_min[1] >= 0.0 && g.uv_max[1] <= 1.0);
        }
    }
    assert!(
        tiny_atlas.eviction_count > 0 && tiny_atlas.atlas_epoch > 0,
        "64x64 atlas must trigger LRU compaction (evictions={}, epoch={})",
        tiny_atlas.eviction_count,
        tiny_atlas.atlas_epoch
    );
    // Mixed ASCII/CJK RichText with spaces wraps identically to measure_text_node (dropping post-wrap space),
    // and width-constrained Button keeps its label inside padding + 4px horizontal insets.
    let mut space_wrap_panel = UiNode::panel("space_wrap_panel", NineSliceStyle::default());
    space_wrap_panel.width_px = Some(104.0);
    space_wrap_panel.padding_px = 6.0;
    space_wrap_panel.screen_offset = Some([16, 16]);
    space_wrap_panel.children.push(UiNode::rich_text(
        "spaced_rich",
        vec![
            RichTextSpan {
                text: "HP 180 / 200 ".into(),
                color: [248, 236, 208, 255],
            },
            RichTextSpan {
                text: "MP 85 / 120 深港".into(),
                color: [120, 210, 255, 255],
            },
        ],
        16,
    ));
    let mut constrained_btn = UiNode::button(
        "constrained_btn",
        "长按钮文本测试",
        16,
        UiIntent {
            kind: "btn".into(),
            payload: "ok".into(),
        },
    );
    constrained_btn.width_px = Some(76.0);
    constrained_btn.height_px = Some(48.0);
    constrained_btn.padding_px = 6.0;
    constrained_btn.screen_offset = Some([150, 16]);
    let (_, _, wrap_btn_rgba) = renderer
        .capture_ui(
            &device,
            &queue,
            [320, 240],
            None,
            &[space_wrap_panel, constrained_btn],
        )
        .expect("capture space_wrap_panel & constrained_btn");
    let sw_panel_el = renderer
        .last_ui_elements
        .iter()
        .find(|e| e.id == "space_wrap_panel")
        .expect("space_wrap_panel laid out");
    // No glyph pixels may spill below the measured panel bottom border.
    let below_y = (sw_panel_el.rect.y + sw_panel_el.rect.height as i32 + 2) as usize;
    let spilled_below = (sw_panel_el.rect.x as usize
        ..(sw_panel_el.rect.x as usize + sw_panel_el.rect.width as usize))
        .filter(|&x| wrap_btn_rgba[(below_y * 320 + x) * 4 + 3] > 0)
        .count();
    assert_eq!(
        spilled_below, 0,
        "RichText wrap must not overflow measured panel height"
    );
    // Width-constrained button text must stay inside right border + 6px padding + 4px inset (keep right 6px margin clean of white glyphs).
    let cbtn_el = renderer
        .last_ui_elements
        .iter()
        .find(|e| e.id == "constrained_btn")
        .expect("constrained_btn laid out");
    let right_gutter_start = (cbtn_el.rect.x + cbtn_el.rect.width as i32 - 6) as usize;
    let right_gutter_end = (cbtn_el.rect.x + cbtn_el.rect.width as i32 - 2) as usize;
    let mut white_overshoot = 0usize;
    for y in (cbtn_el.rect.y as usize + 6)..(cbtn_el.rect.y as usize + cbtn_el.rect.height as usize - 6) {
        for x in right_gutter_start..right_gutter_end {
            let i = (y * 320 + x) * 4;
            if wrap_btn_rgba[i] > 200 && wrap_btn_rgba[i + 1] > 200 && wrap_btn_rgba[i + 2] > 180 {
                white_overshoot += 1;
            }
        }
    }
    assert_eq!(
        white_overshoot, 0,
        "width-constrained button text must not overshoot right padding gutter"
    );

    // Single-frame FontAtlas overflow: vertex emission uses read-only get_cached after prepare_glyphs
    // so atlas_epoch never mutates mid-batch even when unique glyphs in one frame exceed 64x64 capacity.
    let overflow_text =
        "深港酒馆暗潮剑术生命耐力重斩旋风格挡药水仓库任务地图系统设置海港骑士等级潮汐灯塔老板娘夜雾遗物";
    let mut tiny_overflow =
        FontAtlas::from_bytes_with_size(&device, BUILTIN_CJK_PIXEL_FONT_BYTES, 64)
            .expect("create 64x64 overflow FontAtlas");
    tiny_overflow.begin_frame();
    let overflow_pairs: Vec<(char, u16)> = overflow_text.chars().map(|ch| (ch, 16)).collect();
    tiny_overflow.prepare_glyphs(&queue, &overflow_pairs);
    let epoch_after_prepare = tiny_overflow.atlas_epoch;
    assert!(epoch_after_prepare > 0, "single-frame overflow must trigger compaction in prepare_glyphs");
    for &(ch, sz) in &overflow_pairs {
        let g = tiny_overflow.get_cached(ch, sz);
        assert!(g.advance_px > 0, "get_cached must return valid advance_px even if evicted");
    }
    assert_eq!(
        tiny_overflow.atlas_epoch, epoch_after_prepare,
        "read-only get_cached must NEVER mutate or compact atlas mid-batch"
    );
    renderer.pass_ui.fonts = tiny_overflow;
    renderer
        .pass_ui
        .batcher
        .rebind_textures(&device, &renderer.pass_ui.fonts.view, None);
    let mut overflow_panel = UiNode::panel("overflow_panel", NineSliceStyle::default());
    overflow_panel.width_px = Some(280.0);
    overflow_panel.screen_offset = Some([8, 8]);
    overflow_panel.children.push(UiNode::label(
        "overflow_lbl",
        overflow_text,
        16,
        [240, 232, 210, 255],
    ));
    let (_, _, _) = renderer
        .capture_ui(&device, &queue, [320, 240], None, &[overflow_panel])
        .expect("capture_ui survives single-frame FontAtlas overflow safely");

    renderer
        .pass_ui
        .replace_font_bytes(&device, BUILTIN_CJK_PIXEL_FONT_BYTES)
        .expect("replace_font_bytes");
    assert_eq!(renderer.pass_ui.fonts.cached_glyph_count(), 0);
}

#[test]
fn gate2_full_7pass_harbor_tavern_relight_and_acceptance() {
    let (device, queue, info) =
        pollster::block_on(Renderer25D::create_headless_device()).expect("headless wgpu device");
    tracing::info!(adapter = %info.name, backend = ?info.backend, "running Gate 2 GPU test");

    let cam = Camera25DConfig {
        virtual_width: 320,
        virtual_height: 180,
        pixels_per_unit: 32.0,
        foreshorten_y: 0.75,
        height_scale_y: 1.0,
        ..Default::default()
    };
    let mut renderer = Renderer25D::new(&device, &cam, wgpu::TextureFormat::Rgba8UnormSrgb)
        .expect("create Renderer25D");

    // Bake Tier 2 Tavern (Indexed16 + body/canopy), Tier 0 Knight (DirectRgba8), and Quay Tileset (Indexed16).
    let mut registry = AssetRegistry::new();
    let mut atlas_builder = AtlasPageBuilder::new(512);
    let idx_cfg = BakerConfig {
        encoding: SurfaceEncoding::Indexed16,
        ..Default::default()
    };
    let direct_cfg = BakerConfig {
        encoding: SurfaceEncoding::DirectRgba8,
        ..Default::default()
    };

    let (tavern_bp, tavern_img) = build_harbor_tavern_asset();
    let (t_body, t_canopy) = bake_tier2_blueprint(&tavern_bp, &tavern_img, 128).unwrap();
    let tavern_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "harbor_tavern".into(),
            raw_source_for_gates: None,
            body_raw: &t_body,
            canopy_raw: t_canopy.as_ref(),
            collider: tavern_bp.footprint_collider,
            sockets: tavern_bp.sockets.clone(),
            anim_set: None,
        },
        &idx_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let tavern_aid = registry.register_asset(tavern_out.compiled);

    let knight_img = build_knight_sprite();
    let (k_surf, k_col) =
        build_tier0_surface(&knight_img, 128, SemanticGroup::ArmorAlly, 3, 1.4, 32.0).unwrap();
    let knight_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "knight".into(),
            raw_source_for_gates: None,
            body_raw: &k_surf,
            canopy_raw: None,
            collider: k_col,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let knight_aid = registry.register_asset(knight_out.compiled);

    let ts_surf = build_quay_tileset_surface();
    let ts_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "harbor_quay_tiles".into(),
            raw_source_for_gates: None,
            body_raw: &ts_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &idx_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let tileset = CompiledTileSet {
        key: "harbor_quay_tiles".into(),
        tile_width: 32,
        tile_height: 24,
        columns: 2,
        tile_count: 2,
        atlas_rect: ts_out.compiled.body.atlas_rect,
        content_sha256: ts_out.compiled.content_sha256,
    };

    // Demonstrate 1-frame runtime semantic group tint override on GPU.
    registry.swatch_table.set_group_override(
        SemanticGroup::Wood,
        GroupTintOverride {
            tint_rgb: [1.05, 0.98, 0.92],
            brightness: 1.0,
        },
    );
    upload_baker_atlas(&mut renderer, &device, &queue, &atlas_builder);
    renderer
        .atlas
        .sync_swatch_table(&device, &queue, &mut registry.swatch_table, true);

    // Multi-layer harbor tilemap: rows 0..7 are stone quay + dock planks, rows 7..14 are harbor water.
    let mut tilemap = MultiLayerTileMap::new(16, 14, 1.0, "harbor_quay_tiles");
    for y in 0..7i32 {
        for x in 0..16i32 {
            let tid = if y == 6 { 2 } else { 1 };
            tilemap.set_tile(TileLayer::Ground, x, y, tid);
            tilemap.set_elevation(x, y, 0.2);
        }
    }

    let mut sim = SimWorld::new(2026);
    let tavern_pos = WorldPos25D::new(8.0, 5.2, 0.2);
    let knight_pos = WorldPos25D::new(8.0, 6.2, 0.2);
    sim.spawn_entity(SimEntity {
        stable_id: 10,
        name: "harbor_tavern".into(),
        asset_key: "harbor_tavern".into(),
        asset_id: Some(tavern_aid),
        pos: tavern_pos,
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: tavern_bp.footprint_collider,
        is_player: false,
        active: true,
    });
    let knight_eid = sim.spawn_entity(SimEntity {
        stable_id: 20,
        name: "hero_knight".into(),
        asset_key: "knight".into(),
        asset_id: Some(knight_aid),
        pos: knight_pos,
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Dynamic,
        collider: k_col,
        is_player: true,
        active: true,
    });
    sim.push_ripple(WaterRipple {
        origin_xy: [8.0, 8.2],
        birth_time: 0.4,
        amplitude: 0.055,
        wavelength: 0.85,
        speed: 1.6,
    });
    sim.field_kernels.push(FieldKernel25D {
        kind: FieldKernelKind::WakeVortex,
        pos_xy: [7.6, 5.0],
        dir_xy: [1.0, 0.0],
        radius: 2.5,
        strength: 0.8,
        birth_time: 0.0,
        lifetime: 10.0,
    });

    // 24 simultaneous point lights (>16 deferred additive lights!).
    let mut lights = vec![
        PointLight25D {
            name: "door_lantern".into(),
            pos: WorldPos25D::new(8.0, 5.3, 1.8),
            color_rgb: [1.0, 0.68, 0.28],
            intensity: 1.65,
            radius: 3.2,
            flicker_amp: 0.08,
            flicker_hz: 3.0,
        },
        PointLight25D {
            name: "left_window".into(),
            pos: WorldPos25D::new(7.1, 4.9, 1.9),
            color_rgb: [1.0, 0.78, 0.36],
            intensity: 1.25,
            radius: 2.4,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
        PointLight25D {
            name: "right_window".into(),
            pos: WorldPos25D::new(8.9, 4.9, 1.9),
            color_rgb: [1.0, 0.78, 0.36],
            intensity: 1.25,
            radius: 2.4,
            flicker_amp: 0.0,
            flicker_hz: 0.0,
        },
    ];
    for i in 0..21u32 {
        let lx = 3.2 + (i as f32) * 0.46;
        let ly = if i % 2 == 0 { 6.3 } else { 3.2 };
        let cool = i % 3 == 0;
        lights.push(PointLight25D {
            name: format!("harbor_lamp_{i}"),
            pos: WorldPos25D::new(lx, ly, 1.2),
            color_rgb: if cool {
                [0.42, 0.82, 1.0]
            } else {
                [1.0, 0.64, 0.26]
            },
            intensity: 0.85,
            radius: 1.6,
            flicker_amp: 0.05,
            flicker_hz: 2.4,
        });
    }
    assert!(lights.len() > 16);

    let water_zones = vec![WaterZone25D {
        name: "harbor_bay".into(),
        min_xy: [0.0, 6.7],
        max_xy: [16.0, 14.0],
        water_z: 0.14,
        deep_color_rgb: [0.06, 0.14, 0.24],
        shallow_color_rgb: [0.14, 0.32, 0.42],
        reflection_intensity: 0.88,
        reflection_vertical_scale: 0.72,
        foam_shore_width: 0.24,
        ..Default::default()
    }];
    let emitters = vec![ParticleEmitter25D {
        name: "tavern_embers".into(),
        pos: WorldPos25D::new(8.0, 5.4, 1.8),
        rate_per_sec: 48.0,
        lifetime_sec: 1.4,
        ..Default::default()
    }];
    let bursts = vec![ParticleBurst25D {
        pos: WorldPos25D::new(8.0, 6.0, 0.9),
        count: 32,
        speed: 1.2,
        color_rgba: [255, 210, 96, 255],
        emissive: true,
    }];
    let wind = WindFieldConfig::default();
    let style = StyleDnaV5 {
        time_of_day: TimeOfDay::Dusk,
        ..Default::default()
    };
    let hud = build_arpg_cjk_hud(tavern_pos, knight_pos);

    let sim_hash_before = sim.compute_state_hash();
    let vp = ViewportTransform::new(cam.clone(), Vec2::new(8.0, 5.8), 1280, 720);

    // Step 1: Capture full 7-pass composite (1280x720) & warm up GPU particles across 3 frames.
    let mut composite_rgba = Vec::new();
    for step in 0..3u32 {
        let input = RenderFrameInput {
            viewport: &vp,
            tilemap: &tilemap,
            tileset: Some(&tileset),
            sim: &sim,
            registry: &registry,
            style: &style,
            lights: &lights,
            water_zones: &water_zones,
            emitters: &emitters,
            bursts: if step == 0 { &bursts } else { &[] },
            wind: &wind,
            ui_roots: &hud,
            debug_mode: DebugViewMode::Final,
            dt_sec: 1.0 / 60.0,
            time_sec: 0.8 + step as f32 * (1.0 / 60.0),
        };
        let (_, _, rgba) = renderer
            .capture_composite(&device, &queue, [1280, 720], &input)
            .expect("capture_composite");
        composite_rgba = rgba;
    }
    // Strictly decorative GPU particles must NEVER mutate deterministic SimWorld!
    assert_eq!(sim.compute_state_hash(), sim_hash_before);
    assert!(renderer.last_telemetry.draw_calls >= 6);
    assert!(renderer.last_telemetry.active_gpu_particles > 0);
    assert!(renderer.last_telemetry.total_vram_bytes() > 0);
    assert_eq!(renderer.last_telemetry.atlas_pages, 2);
    save_rgba_png("gate2_gpu_composite.png", 1280, 720, composite_rgba.clone());

    // Verify GPU debug picking on knight body & tavern canopy roof.
    let knight_stage = vp.world_to_stage_px(knight_pos);
    let pick_knight = renderer
        .debug_pick_stage_px(
            &device,
            &queue,
            knight_stage.x as u32,
            (knight_stage.y - 12.0) as u32,
        )
        .expect("pick knight");
    assert_eq!(pick_knight.layer_tag, LAYER_TAG_BODY);
    assert_eq!(pick_knight.stable_id, 20);

    let tavern_stage = vp.world_to_stage_px(tavern_pos);
    let pick_roof = renderer
        .debug_pick_stage_px(
            &device,
            &queue,
            tavern_stage.x as u32,
            (tavern_stage.y - 64.0) as u32,
        )
        .expect("pick tavern roof canopy");
    assert_eq!(pick_roof.layer_tag, LAYER_TAG_CANOPY);
    assert_eq!(pick_roof.stable_id, 10);

    // Layered capture: raw stage only & UI only & Debug views (Normal + Height).
    let stage_input = RenderFrameInput {
        viewport: &vp,
        tilemap: &tilemap,
        tileset: Some(&tileset),
        sim: &sim,
        registry: &registry,
        style: &style,
        lights: &lights,
        water_zones: &water_zones,
        emitters: &[],
        bursts: &[],
        wind: &wind,
        ui_roots: &[],
        debug_mode: DebugViewMode::Final,
        dt_sec: 1.0 / 60.0,
        time_sec: 0.85,
    };
    let (sw, sh, stage_rgba) = renderer
        .capture_stage(&device, &queue, &stage_input)
        .expect("capture_stage");
    assert_eq!((sw, sh), (322, 182));
    save_rgba_png("gate2_gpu_stage_only.png", sw, sh, stage_rgba.clone());

    let (_, _, ui_rgba) = renderer
        .capture_ui(&device, &queue, [1280, 720], Some(&vp), &hud)
        .expect("capture_ui");
    save_rgba_png("gate2_gpu_ui_only.png", 1280, 720, ui_rgba);

    let normal_input = RenderFrameInput {
        debug_mode: DebugViewMode::Normal,
        ..stage_input
    };
    let (_, _, normal_rgba) = renderer
        .capture_composite(&device, &queue, [1280, 720], &normal_input)
        .expect("capture normal debug");
    save_rgba_png("gate2_gpu_debug_normal.png", 1280, 720, normal_rgba);

    let height_input = RenderFrameInput {
        debug_mode: DebugViewMode::Height,
        ..stage_input
    };
    let (_, _, height_rgba) = renderer
        .capture_composite(&device, &queue, [1280, 720], &height_input)
        .expect("capture height debug");
    save_rgba_png("gate2_gpu_debug_height.png", 1280, 720, height_rgba);

    // Verify >16 deferred additive lights illuminate the scene visibly more than 0 lights.
    let no_light_input = RenderFrameInput {
        lights: &[],
        ..stage_input
    };
    let (_, _, dark_stage_rgba) = renderer
        .capture_stage(&device, &queue, &no_light_input)
        .expect("capture 0-light stage");
    let lit_sum: u64 = stage_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64)
        .sum();
    let dark_sum: u64 = dark_stage_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0] as u64 + p[1] as u64 + p[2] as u64)
        .sum();
    assert!(
        lit_sum > dark_sum + 20_000,
        "24 additive point lights must visibly brighten stage (lit={lit_sum}, dark={dark_sum})"
    );

    // Verify capture_stage honors every non-Final DebugViewMode (1:1 stage resolution).
    let mut debug_stage_outputs = Vec::new();
    for mode in [
        DebugViewMode::Albedo,
        DebugViewMode::Normal,
        DebugViewMode::Height,
        DebugViewMode::Canopy,
        DebugViewMode::EntityId,
        DebugViewMode::Lighting,
    ] {
        let dbg_input = RenderFrameInput {
            debug_mode: mode,
            ..stage_input
        };
        let (dw, dh, dbg_rgba) = renderer
            .capture_stage(&device, &queue, &dbg_input)
            .expect("capture_stage debug mode");
        assert_eq!((dw, dh), (322, 182));
        assert_ne!(
            dbg_rgba, stage_rgba,
            "capture_stage({mode:?}) must render debug visualization rather than Final"
        );
        debug_stage_outputs.push((mode, dbg_rgba));
    }
    assert_ne!(
        debug_stage_outputs[1].1, debug_stage_outputs[2].1,
        "Normal and Height stage debug modes must differ"
    );

    // Verify Pass 4 water SSR reflection on the EXACT SAME water pixels (reflection=0.88 vs 0.0).
    let refl_px = vp.world_to_stage_px(WorldPos25D::new(8.0, 7.6, 0.14));
    let mut no_ssr_zones = water_zones.clone();
    no_ssr_zones[0].reflection_intensity = 0.0;
    let no_ssr_input = RenderFrameInput {
        water_zones: &no_ssr_zones,
        ..stage_input
    };
    let (_, _, no_ssr_rgba) = renderer
        .capture_stage(&device, &queue, &no_ssr_input)
        .expect("capture stage without SSR");
    let mut ssr_l1_delta = 0u64;
    let mut ssr_warmth = 0i64;
    let mut no_ssr_warmth = 0i64;
    for dy in -8i32..=8 {
        for dx in -16i32..=16 {
            let x = (refl_px.x as i32 + dx).clamp(0, sw as i32 - 1) as u32;
            let y = (refl_px.y as i32 + dy).clamp(0, sh as i32 - 1) as u32;
            let i = ((y * sw + x) * 4) as usize;
            for c in 0..3 {
                ssr_l1_delta += stage_rgba[i + c].abs_diff(no_ssr_rgba[i + c]) as u64;
            }
            ssr_warmth += stage_rgba[i] as i64 - stage_rgba[i + 2] as i64;
            no_ssr_warmth += no_ssr_rgba[i] as i64 - no_ssr_rgba[i + 2] as i64;
        }
    }
    assert!(
        ssr_l1_delta > 4000 && ssr_warmth > no_ssr_warmth + 1500,
        "SSR reflection_intensity=0.88 must visibly reflect warm tavern/knight onto identical water pixels vs 0.0 (l1_delta={ssr_l1_delta}, warmth={ssr_warmth} vs {no_ssr_warmth})"
    );

    // Verify Pass 6 SubpixelPresent smooth physical offset on fractional camera shift.
    let vp_sub = ViewportTransform::new(cam.clone(), Vec2::new(8.0 + 0.015625, 5.8), 1280, 720);
    assert_ne!(vp.camera.present_offset_phys, vp_sub.camera.present_offset_phys);
    let sub_input = RenderFrameInput {
        viewport: &vp_sub,
        ..stage_input
    };
    let (_, _, sub_rgba) = renderer
        .capture_composite(&device, &queue, [1280, 720], &sub_input)
        .expect("capture subpixel present");
    let (_, _, base_present_rgba) = renderer
        .capture_composite(&device, &queue, [1280, 720], &stage_input)
        .expect("capture base present");
    assert_ne!(
        sub_rgba, base_present_rgba,
        "SubpixelPresent must reflect physical subpixel offset on fractional camera movement"
    );

    // Verify Pass 2 Canopy 4x4 Bayer reveal + cyan player silhouette when player walks behind roof!
    // Sample HUD-free stage roof ROI before and after player moves behind tavern canopy.
    let roof_roi_center = vp.world_to_stage_px(WorldPos25D::new(8.0, 3.6, 0.55));
    let count_cyan_in_roi = |buf: &[u8], cx: i32, cy: i32| -> usize {
        let mut count = 0usize;
        for dy in -20i32..=20 {
            for dx in -16i32..=16 {
                let x = (cx + dx).clamp(0, sw as i32 - 1) as u32;
                let y = (cy + dy).clamp(0, sh as i32 - 1) as u32;
                let i = ((y * sw + x) * 4) as usize;
                if buf[i + 2] > buf[i].saturating_add(35)
                    && buf[i + 1] > buf[i].saturating_add(20)
                {
                    count += 1;
                }
            }
        }
        count
    };
    let cyan_before = count_cyan_in_roi(&stage_rgba, roof_roi_center.x as i32, roof_roi_center.y as i32);

    sim.entities[knight_eid].pos = WorldPos25D::new(8.0, 3.6, 0.2);
    let occluded_hud = build_arpg_cjk_hud(tavern_pos, sim.entities[knight_eid].pos);
    let canopy_stage_input = RenderFrameInput {
        viewport: &vp,
        tilemap: &tilemap,
        tileset: Some(&tileset),
        sim: &sim,
        registry: &registry,
        style: &style,
        lights: &lights,
        water_zones: &water_zones,
        emitters: &[],
        bursts: &[],
        wind: &wind,
        ui_roots: &[],
        debug_mode: DebugViewMode::Final,
        dt_sec: 1.0 / 60.0,
        time_sec: 0.85,
    };
    let (_, _, canopy_stage_rgba) = renderer
        .capture_stage(&device, &queue, &canopy_stage_input)
        .expect("capture canopy reveal stage");
    let cyan_after =
        count_cyan_in_roi(&canopy_stage_rgba, roof_roi_center.x as i32, roof_roi_center.y as i32);
    assert!(
        cyan_after > cyan_before + 10,
        "HUD-free roof ROI must gain cyan player silhouette pixels under canopy (before={cyan_before}, after={cyan_after})"
    );

    let canopy_input = RenderFrameInput {
        viewport: &vp,
        tilemap: &tilemap,
        tileset: Some(&tileset),
        sim: &sim,
        registry: &registry,
        style: &style,
        lights: &lights,
        water_zones: &water_zones,
        emitters: &[],
        bursts: &[],
        wind: &wind,
        ui_roots: &occluded_hud,
        debug_mode: DebugViewMode::Final,
        dt_sec: 1.0 / 60.0,
        time_sec: 0.85,
    };
    let (_, _, canopy_rgba) = renderer
        .capture_composite(&device, &queue, [1280, 720], &canopy_input)
        .expect("capture canopy reveal");
    save_rgba_png("gate2_gpu_canopy_reveal.png", 1280, 720, canopy_rgba);
}

#[test]
fn gate2_goldfish_review_regressions_and_boundaries() {
    let (device, queue, _) =
        pollster::block_on(Renderer25D::create_headless_device()).expect("headless wgpu device");
    let cam = Camera25DConfig {
        virtual_width: 320,
        virtual_height: 180,
        pixels_per_unit: 32.0,
        foreshorten_y: 0.75,
        height_scale_y: 1.0,
        ..Default::default()
    };
    let mut renderer = Renderer25D::new(&device, &cam, wgpu::TextureFormat::Rgba8UnormSrgb)
        .expect("create Renderer25D");
    let vp = ViewportTransform::new(cam.clone(), Vec2::new(5.0, 3.0), 640, 360);
    let wind = WindFieldConfig::default();
    let neutral_style = StyleDnaV5 {
        time_of_day: TimeOfDay::Day,
        ..Default::default()
    };

    // 1. Zero-dimension capture & readback validation must return Err (never panic).
    assert!(matches!(
        renderer.capture_ui(&device, &queue, [0, 64], None, &[]),
        Err(EngineError::Validation { .. })
    ));
    let empty_sim = SimWorld::new(1);
    let empty_reg = AssetRegistry::new();
    let empty_map = MultiLayerTileMap::new(10, 8, 1.0, "empty");
    let empty_input = RenderFrameInput {
        viewport: &vp,
        tilemap: &empty_map,
        tileset: None,
        sim: &empty_sim,
        registry: &empty_reg,
        style: &neutral_style,
        lights: &[],
        water_zones: &[],
        emitters: &[],
        bursts: &[],
        wind: &wind,
        ui_roots: &[],
        debug_mode: DebugViewMode::Final,
        dt_sec: 1.0 / 60.0,
        time_sec: 0.0,
    };
    assert!(matches!(
        renderer.capture_composite(&device, &queue, [64, 0], &empty_input),
        Err(EngineError::Validation { .. })
    ));
    let (tiny_tex, _) =
        create_offscreen_target(&device, "tiny_test", 4, 4, wgpu::TextureFormat::Rgba8UnormSrgb);
    assert!(matches!(
        readback_rgba8_texture(&device, &queue, &tiny_tex, 0, 4),
        Err(EngineError::Validation { .. })
    ));
    assert!(matches!(
        readback_rgba8_texture(&device, &queue, &tiny_tex, 4, 0),
        Err(EngineError::Validation { .. })
    ));

    // 2. GpuAtlasManager swatch table empty / >256 / incremental updates & upload_subrect validation.
    let mut sw_table = SceneSwatchTable {
        entries: Vec::new(),
        group_overrides: Default::default(),
        arena_dirty_start: 0,
    };
    renderer
        .atlas
        .sync_swatch_table(&device, &queue, &mut sw_table, true);
    assert_eq!(renderer.atlas.swatch_count(), 0);
    for idx in 0..260u32 {
        let v = (idx % 255) as u8;
        sw_table.entries.push(SwatchEntry::matte(
            [v, 128, 255 - v],
            SemanticGroup::Default,
        ));
    }
    renderer
        .atlas
        .sync_swatch_table(&device, &queue, &mut sw_table, true);
    assert_eq!(renderer.atlas.swatch_count(), 260);
    for idx in 0..4u8 {
        sw_table.entries.push(SwatchEntry::matte(
            [200, 100 + idx * 10, 50],
            SemanticGroup::Default,
        ));
    }
    renderer
        .atlas
        .sync_swatch_table(&device, &queue, &mut sw_table, false);
    assert_eq!(renderer.atlas.swatch_count(), 264);

    // Build assets for depth-band, parity, flip_x, hit_flash, and solid-wall silhouette tests.
    let mut registry = AssetRegistry::new();
    let mut atlas_builder = AtlasPageBuilder::new(512);
    let idx_cfg = BakerConfig {
        encoding: SurfaceEncoding::Indexed16,
        ..Default::default()
    };
    let direct_cfg = BakerConfig {
        encoding: SurfaceEncoding::DirectRgba8,
        ..Default::default()
    };

    let ts_surf = build_quay_tileset_surface();
    let ts_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "reg_tiles".into(),
            raw_source_for_gates: None,
            body_raw: &ts_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &idx_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let tileset = CompiledTileSet {
        key: "reg_tiles".into(),
        tile_width: 32,
        tile_height: 24,
        columns: 2,
        tile_count: 2,
        atlas_rect: ts_out.compiled.body.atlas_rect,
        content_sha256: ts_out.compiled.content_sha256,
    };

    // Asymmetric sprite (left red, right blue) for flip_x + hit_flash.
    let mut asym_img = RgbaImage::from_pixel(24, 24, Rgba([0, 0, 0, 0]));
    for y in 2..22 {
        for x in 2..12 {
            asym_img.put_pixel(x, y, Rgba([220, 40, 40, 255]));
        }
        for x in 12..22 {
            asym_img.put_pixel(x, y, Rgba([40, 80, 230, 255]));
        }
    }
    let (asym_surf, _) =
        build_tier0_surface(&asym_img, 128, SemanticGroup::Default, 1, 1.0, 32.0).unwrap();
    let asym_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "asym".into(),
            raw_source_for_gates: None,
            body_raw: &asym_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let asym_aid = registry.register_asset(asym_out.compiled);

    // Identical solid color sprite baked as DirectRgba8 vs Indexed16 for encoding parity.
    let solid_img = RgbaImage::from_pixel(24, 24, Rgba([180, 110, 70, 255]));
    let (solid_surf, _) =
        build_tier0_surface(&solid_img, 128, SemanticGroup::Default, 1, 1.0, 32.0).unwrap();
    let solid_direct_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "solid_direct".into(),
            raw_source_for_gates: None,
            body_raw: &solid_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let solid_direct_aid = registry.register_asset(solid_direct_out.compiled);
    let solid_indexed_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "solid_indexed".into(),
            raw_source_for_gates: None,
            body_raw: &solid_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &idx_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let solid_indexed_aid = registry.register_asset(solid_indexed_out.compiled);

    // Tall solid Pass 1 wall (canopy: None) to verify Pass 2b silhouette never bleeds through walls.
    let wall_img = RgbaImage::from_pixel(40, 64, Rgba([96, 86, 78, 255]));
    let (wall_surf, _) =
        build_tier0_surface(&wall_img, 128, SemanticGroup::Stone, 2, 2.0, 32.0).unwrap();
    let wall_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "solid_wall".into(),
            raw_source_for_gates: None,
            body_raw: &wall_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let wall_aid = registry.register_asset(wall_out.compiled);

    // Separate canopy-bearing prop so Pass 2a + Pass 2b genuinely execute during the solid-wall occlusion test.
    let canopy_body_img = RgbaImage::from_pixel(24, 24, Rgba([110, 74, 48, 255]));
    let canopy_roof_img = RgbaImage::from_pixel(24, 24, Rgba([170, 56, 44, 255]));
    let (canopy_body_surf, _) =
        build_tier0_surface(&canopy_body_img, 128, SemanticGroup::Wood, 1, 1.0, 32.0).unwrap();
    let (canopy_roof_surf, _) =
        build_tier0_surface(&canopy_roof_img, 128, SemanticGroup::Wood, 1, 1.5, 32.0).unwrap();
    let canopy_prop_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "side_canopy".into(),
            raw_source_for_gates: None,
            body_raw: &canopy_body_surf,
            canopy_raw: Some(&canopy_roof_surf),
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let canopy_prop_aid = registry.register_asset(canopy_prop_out.compiled);

    // Tall vertical wall (32x96, height_scale = 3.0) with exact linear height_u8 for elevated 2.5D point-light sphere test.
    let mut tower_albedo = Vec::with_capacity(32 * 96);
    let mut tower_normal = Vec::with_capacity(32 * 96);
    let mut tower_height = Vec::with_capacity(32 * 96);
    let tower_n = encode_oct_normal_rg8(Vec3::new(0.0, 1.0, 0.0));
    for y in 0..96u32 {
        let h = (((95 - y) as f32 / 95.0) * 255.0).round() as u8;
        for _x in 0..32u32 {
            tower_albedo.push([190, 190, 190, 255]);
            tower_normal.push(tower_n);
            tower_height.push(h);
        }
    }
    let tower_surf = RawSurface25D {
        width: 32,
        height: 96,
        pivot_px: [16.0, 95.0],
        height_scale: 3.0,
        albedo_rgba: tower_albedo,
        normal_rg: tower_normal,
        mat_id: vec![1; 32 * 96],
        emissive_flags: vec![0; 32 * 96],
        height_u8: tower_height,
        semantic_group: vec![SemanticGroup::Stone; 32 * 96],
    };
    let tower_out = finalize_raw_asset(
        FinalizeAssetInput {
            key: "tall_tower".into(),
            raw_source_for_gates: None,
            body_raw: &tower_surf,
            canopy_raw: None,
            collider: Collider2D::None,
            sockets: vec![],
            anim_set: None,
        },
        &direct_cfg,
        &mut registry.swatch_table,
        &mut atlas_builder,
    )
    .unwrap();
    let tower_aid = registry.register_asset(tower_out.compiled);

    upload_baker_atlas(&mut renderer, &device, &queue, &atlas_builder);
    renderer
        .atlas
        .sync_swatch_table(&device, &queue, &mut registry.swatch_table, true);

    // Validate upload_subrect rejects mismatched slices and accepts exact slices.
    assert!(matches!(
        renderer.atlas.upload_subrect(
            &queue,
            0,
            0,
            0,
            4,
            4,
            AtlasPageColorInput::Indexed16(&[0u16; 8]),
            &[[128, 128, 0, 0]; 16],
            &[0u8; 16],
        ),
        Err(EngineError::Validation { .. })
    ));
    assert!(matches!(
        renderer.atlas.upload_subrect(
            &queue,
            0,
            0,
            0,
            4,
            4,
            AtlasPageColorInput::Indexed16(&[0u16; 16]),
            &[[128, 128, 0, 0]; 12],
            &[0u8; 16],
        ),
        Err(EngineError::Validation { .. })
    ));
    assert!(matches!(
        renderer.atlas.upload_subrect(
            &queue,
            0,
            0,
            0,
            4,
            4,
            AtlasPageColorInput::Indexed16(&[0u16; 16]),
            &[[128, 128, 0, 0]; 16],
            &[0u8; 10],
        ),
        Err(EngineError::Validation { .. })
    ));
    renderer
        .atlas
        .upload_subrect(
            &queue,
            0,
            480,
            480,
            4,
            4,
            AtlasPageColorInput::Indexed16(&[0u16; 16]),
            &[[128, 128, 0, 0]; 16],
            &[0u8; 16],
        )
        .expect("valid upload_subrect succeeds");

    // 3. Depth-band stratification: Body boots at y=2.2 MUST win over Ground tile centered at wy=2.5.
    // Also populate only x < 5 with ground tiles so x >= 5 is empty void for point-light z=0 vs void test!
    let mut tilemap = MultiLayerTileMap::new(10, 8, 1.0, "reg_tiles");
    for ty in 0..8i32 {
        for tx in 0..5i32 {
            tilemap.set_tile(TileLayer::Ground, tx, ty, 1);
        }
    }
    let mut sim = SimWorld::new(77);
    let boot_pos = WorldPos25D::new(4.5, 2.2, 0.0);
    sim.spawn_entity(SimEntity {
        stable_id: 101,
        name: "standing_unit".into(),
        asset_key: "asym".into(),
        asset_id: Some(asym_aid),
        pos: boot_pos,
        vel: [0.0, 0.0],
        facing: Facing8::East,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });

    let depth_input = RenderFrameInput {
        viewport: &vp,
        tilemap: &tilemap,
        tileset: Some(&tileset),
        sim: &sim,
        registry: &registry,
        style: &neutral_style,
        lights: &[],
        water_zones: &[],
        emitters: &[],
        bursts: &[],
        wind: &wind,
        ui_roots: &[],
        debug_mode: DebugViewMode::Final,
        dt_sec: 1.0 / 60.0,
        time_sec: 0.0,
    };
    let _ = renderer
        .capture_stage(&device, &queue, &depth_input)
        .expect("capture depth band stage");
    let boot_px = vp.world_to_stage_px(boot_pos);
    let boot_pick = renderer
        .debug_pick_stage_px(&device, &queue, boot_px.x as u32, (boot_px.y - 3.0) as u32)
        .expect("pick standing boots");
    assert_eq!(
        (boot_pick.layer_tag, boot_pick.stable_id),
        (LAYER_TAG_BODY, 101),
        "standing boots at y=2.2 must NEVER be clipped by ground tile centered at y=2.5"
    );
    let ground_px = vp.world_to_stage_px(WorldPos25D::new(2.5, 2.5, 0.0));
    let ground_pick = renderer
        .debug_pick_stage_px(&device, &queue, ground_px.x as u32, ground_px.y as u32)
        .expect("pick ground tile");
    assert_eq!(ground_pick.layer_tag, LAYER_TAG_GROUND);

    // 4. Async DebugGpuPicker non-blocking path (enqueue_pick -> request_map -> try_take_result).
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test.async_pick"),
    });
    renderer
        .debug_picker
        .enqueue_pick(
            &mut encoder,
            &renderer.gbuf,
            boot_px.x as u32,
            (boot_px.y - 3.0) as u32,
        )
        .expect("enqueue_pick");
    queue.submit(std::iter::once(encoder.finish()));
    renderer.debug_picker.request_map();
    device.poll(wgpu::Maintain::Wait);
    let async_pick = renderer
        .debug_picker
        .try_take_result(&device)
        .expect("async pick ready after device poll")
        .expect("async pick ok");
    assert_eq!((async_pick.layer_tag, async_pick.stable_id), (LAYER_TAG_BODY, 101));

    // 5. z=0 ground receives point light while empty void (world_h == -4.0) stays unlit.
    let boundary_light = [PointLight25D {
        name: "boundary_lamp".into(),
        pos: WorldPos25D::new(5.0, 3.0, 1.4),
        color_rgb: [1.0, 0.75, 0.35],
        intensity: 2.0,
        radius: 3.0,
        flicker_amp: 0.0,
        flicker_hz: 0.0,
    }];
    let night_style = StyleDnaV5 {
        time_of_day: TimeOfDay::Night,
        ..Default::default()
    };
    let lit_boundary_input = RenderFrameInput {
        sim: &empty_sim,
        style: &night_style,
        lights: &boundary_light,
        debug_mode: DebugViewMode::Lighting,
        ..depth_input
    };
    let (sw, sh, light_only_rgba) = renderer
        .capture_stage(&device, &queue, &lit_boundary_input)
        .expect("capture LightOnly boundary");
    let unlit_boundary_input = RenderFrameInput {
        sim: &empty_sim,
        style: &night_style,
        lights: &[],
        debug_mode: DebugViewMode::Lighting,
        ..depth_input
    };
    let (_, _, no_pt_rgba) = renderer
        .capture_stage(&device, &queue, &unlit_boundary_input)
        .expect("capture LightOnly boundary without point light");
    let px_rgb = |buf: &[u8], w_pos: WorldPos25D| -> [u8; 3] {
        let p = vp.world_to_stage_px(w_pos);
        let x = (p.x as u32).min(sw - 1);
        let y = (p.y as u32).min(sh - 1);
        let i = ((y * sw + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    let ground_lit = px_rgb(&light_only_rgba, WorldPos25D::new(4.5, 3.0, 0.0));
    let ground_unlit = px_rgb(&no_pt_rgba, WorldPos25D::new(4.5, 3.0, 0.0));
    let void_lit = px_rgb(&light_only_rgba, WorldPos25D::new(5.5, 3.0, 0.0));
    let void_unlit = px_rgb(&no_pt_rgba, WorldPos25D::new(5.5, 3.0, 0.0));
    let ground_lit_sum: u32 = ground_lit.iter().map(|&c| c as u32).sum();
    let ground_unlit_sum: u32 = ground_unlit.iter().map(|&c| c as u32).sum();
    assert!(
        ground_lit_sum > ground_unlit_sum + 25 && ground_lit[0] > ground_unlit[0] + 12,
        "z=0 ground tile under elevated point light must be brightly lit (lit={ground_lit:?}, unlit={ground_unlit:?})"
    );
    assert_eq!(
        void_lit, void_unlit,
        "void pixels (world_h == -4.0) inside point light radius must receive zero point-light contribution"
    );

    // 6. DirectRgba8 vs Indexed16 parity, Facing8::West flip_x, and hit_flash.
    let mut parity_sim = SimWorld::new(88);
    let p_direct = WorldPos25D::new(3.5, 3.0, 0.0);
    let p_indexed = WorldPos25D::new(6.5, 3.0, 0.0);
    parity_sim.spawn_entity(SimEntity {
        stable_id: 201,
        name: "direct".into(),
        asset_key: "solid_direct".into(),
        asset_id: Some(solid_direct_aid),
        pos: p_direct,
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    parity_sim.spawn_entity(SimEntity {
        stable_id: 202,
        name: "indexed".into(),
        asset_key: "solid_indexed".into(),
        asset_id: Some(solid_indexed_aid),
        pos: p_indexed,
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    let parity_input = RenderFrameInput {
        tilemap: &empty_map,
        tileset: None,
        sim: &parity_sim,
        debug_mode: DebugViewMode::Albedo,
        ..depth_input
    };
    let (_, _, parity_rgba) = renderer
        .capture_stage(&device, &queue, &parity_input)
        .expect("capture parity albedo");
    let c_direct = px_rgb(&parity_rgba, WorldPos25D::new(3.5, 3.0, 0.35));
    let c_indexed = px_rgb(&parity_rgba, WorldPos25D::new(6.5, 3.0, 0.35));
    for ch in 0..3 {
        assert!(
            c_direct[ch].abs_diff(c_indexed[ch]) <= 3,
            "DirectRgba8 ({c_direct:?}) and Indexed16 ({c_indexed:?}) albedo must match closely"
        );
    }

    let mut flip_sim = SimWorld::new(89);
    let flip_pos = WorldPos25D::new(5.0, 3.0, 0.0);
    let flip_eid = flip_sim.spawn_entity(SimEntity {
        stable_id: 301,
        name: "asym_ent".into(),
        asset_key: "asym".into(),
        asset_id: Some(asym_aid),
        pos: flip_pos,
        vel: [0.0, 0.0],
        facing: Facing8::East,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    let (_, _, east_rgba) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                sim: &flip_sim,
                ..parity_input
            },
        )
        .expect("capture east sprite");
    let left_east = px_rgb(&east_rgba, WorldPos25D::new(4.85, 3.0, 0.35));
    let right_east = px_rgb(&east_rgba, WorldPos25D::new(5.15, 3.0, 0.35));
    assert!(
        left_east[0] > left_east[2].saturating_add(80),
        "East facing left side must be red: {left_east:?}"
    );
    assert!(
        right_east[2] > right_east[0].saturating_add(80),
        "East facing right side must be blue: {right_east:?}"
    );

    flip_sim.entities[flip_eid].facing = Facing8::West;
    let (_, _, west_rgba) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                sim: &flip_sim,
                ..parity_input
            },
        )
        .expect("capture west sprite");
    let left_west = px_rgb(&west_rgba, WorldPos25D::new(4.85, 3.0, 0.35));
    let right_west = px_rgb(&west_rgba, WorldPos25D::new(5.15, 3.0, 0.35));
    assert!(
        left_west[2] > left_west[0].saturating_add(80),
        "West facing flip_x left side must be blue: {left_west:?}"
    );
    assert!(
        right_west[0] > right_west[2].saturating_add(80),
        "West facing flip_x right side must be red: {right_west:?}"
    );

    flip_sim.anim_states.insert(
        flip_eid,
        AnimFsmState {
            facing: Facing8::West,
            hit_flash_frames: 4,
            ..Default::default()
        },
    );
    let (_, _, flash_rgba) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                sim: &flip_sim,
                ..parity_input
            },
        )
        .expect("capture hit_flash sprite");
    let left_flash = px_rgb(&flash_rgba, WorldPos25D::new(4.85, 3.0, 0.35));
    let sum_normal: u32 = left_west.iter().map(|&c| c as u32).sum();
    let sum_flash: u32 = left_flash.iter().map(|&c| c as u32).sum();
    assert!(
        sum_flash > sum_normal + 120,
        "hit_flash must visibly brighten sprite toward white (normal={left_west:?}, flash={left_flash:?})"
    );

    // 7. Solid Pass 1 wall occluding player must NOT bleed Pass 2b cyan silhouette EVEN WHEN Pass 2b is active.
    let mut wall_sim = SimWorld::new(90);
    wall_sim.spawn_entity(SimEntity {
        stable_id: 401,
        name: "hero".into(),
        asset_key: "asym".into(),
        asset_id: Some(asym_aid),
        pos: WorldPos25D::new(5.0, 2.7, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Dynamic,
        collider: Collider2D::None,
        is_player: true,
        active: true,
    });
    wall_sim.spawn_entity(SimEntity {
        stable_id: 402,
        name: "stone_wall".into(),
        asset_key: "solid_wall".into(),
        asset_id: Some(wall_aid),
        pos: WorldPos25D::new(5.0, 3.4, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    // Place an active canopy prop elsewhere in the viewport so Pass 2a & Pass 2b actually execute!
    wall_sim.spawn_entity(SimEntity {
        stable_id: 403,
        name: "side_canopy_prop".into(),
        asset_key: "side_canopy".into(),
        asset_id: Some(canopy_prop_aid),
        pos: WorldPos25D::new(2.0, 2.5, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    let (_, _, wall_stage_rgba) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                tilemap: &empty_map,
                tileset: None,
                sim: &wall_sim,
                debug_mode: DebugViewMode::Final,
                ..depth_input
            },
        )
        .expect("capture solid wall occluder");
    let side_canopy_px = vp.world_to_stage_px(WorldPos25D::new(2.0, 2.5, 0.35));
    let side_pick = renderer
        .debug_pick_stage_px(&device, &queue, side_canopy_px.x as u32, side_canopy_px.y as u32)
        .expect("pick side canopy prop");
    assert_eq!(
        (side_pick.layer_tag, side_pick.stable_id),
        (LAYER_TAG_CANOPY, 403),
        "side canopy must be rendered in Pass 2a so Pass 2b silhouette guard is genuinely exercised"
    );
    let wall_cyan_px = wall_stage_rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[2] > p[0].saturating_add(35) && p[1] > p[0].saturating_add(20))
        .count();
    assert_eq!(
        wall_cyan_px, 0,
        "solid Pass 1 wall must NOT trigger canopy-only cyan silhouette, got {wall_cyan_px} px"
    );

    // 8. Pass 5 GPU particles: rate_per_sec=0 spawns 0, ring-buffer wrap burst, and TTL decay back to 0.
    let zero_rate_emitter = [ParticleEmitter25D {
        name: "idle_emitter".into(),
        pos: WorldPos25D::new(5.0, 3.0, 1.0),
        rate_per_sec: 0.0,
        lifetime_sec: 1.0,
        ..Default::default()
    }];
    for step in 0..5u32 {
        let _ = renderer
            .capture_stage(
                &device,
                &queue,
                &RenderFrameInput {
                    sim: &empty_sim,
                    emitters: &zero_rate_emitter,
                    bursts: &[],
                    dt_sec: 0.1,
                    time_sec: step as f32 * 0.1,
                    ..parity_input
                },
            )
            .expect("zero-rate emitter frame");
    }
    assert_eq!(
        renderer.last_telemetry.active_gpu_particles, 0,
        "rate_per_sec=0 emitter must report 0 active GPU particles"
    );

    // Burst past the 2048-slot burst ring buffer (9 * 256 > 2048) to exercise wrap, then advance past 0.75s TTL.
    let mut wrap_bursts = Vec::new();
    for idx in 0..9u32 {
        wrap_bursts.push(ParticleBurst25D {
            pos: WorldPos25D::new(5.0, 3.0, 1.0),
            count: if idx == 8 { 200 } else { 256 },
            speed: 0.8,
            color_rgba: if idx % 2 == 0 {
                [255, 200, 90, 255]
            } else {
                [120, 220, 255, 255]
            },
            emissive: true,
        });
    }
    let _ = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                sim: &empty_sim,
                emitters: &[],
                bursts: &wrap_bursts,
                dt_sec: 1.0 / 60.0,
                time_sec: 1.0,
                ..parity_input
            },
        )
        .expect("wrapped burst frame");
    assert_eq!(
        renderer.last_telemetry.active_gpu_particles,
        MAX_GPU_PARTICLES_25D as u32
    );
    for step in 0..20u32 {
        let _ = renderer
            .capture_stage(
                &device,
                &queue,
                &RenderFrameInput {
                    sim: &empty_sim,
                    emitters: &[],
                    bursts: &[],
                    dt_sec: 0.05,
                    time_sec: 1.05 + step as f32 * 0.05,
                    ..parity_input
                },
            )
            .expect("decay particle frame");
    }
    assert_eq!(
        renderer.last_telemetry.active_gpu_particles, 0,
        "active_gpu_particles must decay cleanly back to 0 once bursts expire"
    );

    // 9. Elevated 2.5D point light must illuminate upper 3D light sphere on tall wall without quad clipping.
    // Light at (5.0, 4.08, 1.0), R = 2.2; sample on tall tower at (5.0, 3.0, 2.44) has 3D dist = sqrt(1.08^2 + 1.44^2) = 1.80 < 2.2
    // and projects to stage_y = 12.9px (strictly above the old broken ground-centered quad y_min = 14.5px!).
    let mut tower_sim = SimWorld::new(91);
    tower_sim.spawn_entity(SimEntity {
        stable_id: 501,
        name: "tall_tower".into(),
        asset_key: "tall_tower".into(),
        asset_id: Some(tower_aid),
        pos: WorldPos25D::new(5.0, 3.0, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    let upper_light = [PointLight25D {
        name: "upper_sphere_lantern".into(),
        pos: WorldPos25D::new(5.0, 4.08, 1.0),
        color_rgb: [1.0, 0.72, 0.30],
        intensity: 8.0,
        radius: 2.2,
        flicker_amp: 0.0,
        flicker_hz: 0.0,
    }];
    let (_, _, tower_unlit) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                tilemap: &empty_map,
                tileset: None,
                sim: &tower_sim,
                style: &night_style,
                lights: &[],
                debug_mode: DebugViewMode::Lighting,
                ..depth_input
            },
        )
        .expect("capture unlit tall tower");
    let (_, _, tower_lit) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                tilemap: &empty_map,
                tileset: None,
                sim: &tower_sim,
                style: &night_style,
                lights: &upper_light,
                debug_mode: DebugViewMode::Lighting,
                ..depth_input
            },
        )
        .expect("capture lit tall tower");
    let top_unlit = px_rgb(&tower_unlit, WorldPos25D::new(5.0, 3.0, 2.44));
    let top_lit = px_rgb(&tower_lit, WorldPos25D::new(5.0, 3.0, 2.44));
    assert!(
        top_lit[0] > top_unlit[0].saturating_add(15),
        "upper 3D light sphere on tall wall must NOT be clipped by point-light quad (lit={top_lit:?}, unlit={top_unlit:?})"
    );

    // 10. Bgra8UnormSrgb target readback swizzles R/B cleanly and unsupported formats return Err.
    let mut bgra_renderer = Renderer25D::new(&device, &cam, wgpu::TextureFormat::Bgra8UnormSrgb)
        .expect("create Bgra8UnormSrgb Renderer25D");
    upload_baker_atlas(&mut bgra_renderer, &device, &queue, &atlas_builder);
    let mut bgra_swatches = registry.swatch_table.clone();
    bgra_renderer
        .atlas
        .sync_swatch_table(&device, &queue, &mut bgra_swatches, true);

    let mut red_panel = UiNode::panel(
        "bgra_red",
        NineSliceStyle {
            bg_color: [220, 36, 36, 255],
            border_outer: [220, 36, 36, 255],
            border_inner: [220, 36, 36, 255],
            border_px: 2,
        },
    );
    red_panel.width_px = Some(64.0);
    red_panel.height_px = Some(64.0);
    red_panel.screen_offset = Some([8, 8]);
    let (_, _, bgra_ui_rgba) = bgra_renderer
        .capture_ui(&device, &queue, [128, 128], None, &[red_panel.clone()])
        .expect("capture_ui on Bgra8UnormSrgb");
    let ui_i = (32 * 128 + 32) * 4;
    assert!(
        bgra_ui_rgba[ui_i] > 180 && bgra_ui_rgba[ui_i + 2] < 80,
        "capture_ui on Bgra8UnormSrgb must return RGBA (not BGRA swapped), got {:?}",
        &bgra_ui_rgba[ui_i..ui_i + 4]
    );

    let bgra_comp_input = RenderFrameInput {
        tilemap: &empty_map,
        tileset: None,
        sim: &empty_sim,
        ui_roots: &[red_panel],
        debug_mode: DebugViewMode::Final,
        ..depth_input
    };
    let (_, _, bgra_comp_rgba) = bgra_renderer
        .capture_composite(&device, &queue, [128, 128], &bgra_comp_input)
        .expect("capture_composite on Bgra8UnormSrgb");
    assert!(
        bgra_comp_rgba[ui_i] > 180 && bgra_comp_rgba[ui_i + 2] < 80,
        "capture_composite on Bgra8UnormSrgb must return RGBA (not BGRA swapped), got {:?}",
        &bgra_comp_rgba[ui_i..ui_i + 4]
    );

    let mut red_sprite_sim = SimWorld::new(92);
    red_sprite_sim.spawn_entity(SimEntity {
        stable_id: 601,
        name: "red_check".into(),
        asset_key: "asym".into(),
        asset_id: Some(asym_aid),
        pos: WorldPos25D::new(5.0, 3.0, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::East,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    let (_, _, bgra_albedo_rgba) = bgra_renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                tilemap: &empty_map,
                tileset: None,
                sim: &red_sprite_sim,
                debug_mode: DebugViewMode::Albedo,
                ..depth_input
            },
        )
        .expect("capture_stage(Albedo) on Bgra8UnormSrgb");
    let red_left = px_rgb(&bgra_albedo_rgba, WorldPos25D::new(4.85, 3.0, 0.35));
    assert!(
        red_left[0] > 160 && red_left[2] < 80,
        "capture_stage(Albedo) on Bgra8UnormSrgb must return RGBA (not BGRA swapped), got {red_left:?}"
    );

    let (hdr_tex, _) =
        create_offscreen_target(&device, "hdr_reject", 4, 4, wgpu::TextureFormat::Rgba16Float);
    assert!(matches!(
        readback_rgba8_texture(&device, &queue, &hdr_tex, 4, 4),
        Err(EngineError::Validation { .. })
    ));

    // 11. Dynamic stage resize (`ensure_stage_size`) reallocates G-Buffer and rebinds all 6 pass bind groups.
    let resized_cam = Camera25DConfig {
        virtual_width: 400,
        virtual_height: 224,
        pixels_per_unit: 32.0,
        foreshorten_y: 0.75,
        height_scale_y: 1.0,
        ..Default::default()
    };
    let resized_vp = ViewportTransform::new(resized_cam, Vec2::new(5.0, 3.0), 800, 448);
    let resized_water = [WaterZone25D {
        name: "resize_pond".into(),
        min_xy: [0.0, 4.0],
        max_xy: [10.0, 8.0],
        water_z: 0.1,
        ..Default::default()
    }];
    let (rw, rh, resized_rgba) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                viewport: &resized_vp,
                tilemap: &tilemap,
                tileset: Some(&tileset),
                sim: &wall_sim,
                water_zones: &resized_water,
                lights: &upper_light,
                debug_mode: DebugViewMode::Final,
                ..depth_input
            },
        )
        .expect("capture_stage after dynamic stage resize");
    assert_eq!((rw, rh), (402, 226));
    assert_eq!(resized_rgba.len(), (402 * 226 * 4) as usize);
    let resized_canopy_px = resized_vp.world_to_stage_px(WorldPos25D::new(2.0, 2.5, 0.35));
    let resized_pick = renderer
        .debug_pick_stage_px(
            &device,
            &queue,
            resized_canopy_px.x as u32,
            resized_canopy_px.y as u32,
        )
        .expect("pick after dynamic resize");
    assert_eq!((resized_pick.layer_tag, resized_pick.stable_id), (LAYER_TAG_CANOPY, 403));
}

#[test]
fn perspective_hd2d_3d_meshes_shadows_billboards_and_glb_loader() {
    let (device, queue, _info) =
        pollster::block_on(Renderer25D::create_headless_device()).expect("headless wgpu device");
    let cam_left = Camera25DConfig {
        virtual_width: 320,
        virtual_height: 180,
        pixels_per_unit: 32.0,
        foreshorten_y: 0.75,
        height_scale_y: 1.0,
        projection: pppixel_core::CameraProjection::PerspectiveHd2D,
        fov_y_deg: 36.0,
        pitch_deg: 44.0,
        yaw_deg: -18.0,
        cam_distance: 16.0,
        target_z: 1.0,
    };
    let mut cam_right = cam_left.clone();
    cam_right.yaw_deg = 22.0;

    let mut renderer = Renderer25D::new(&device, &cam_left, wgpu::TextureFormat::Rgba8UnormSrgb)
        .expect("create Renderer25D");

    // Minimal synthetic binary .glb triangle to verify pure-Rust GLB 2.0 loader
    let mut bin = Vec::new();
    for v in [
        0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.5, 1.0, 0.0,
    ] {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let json_str = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}]}}"#,
        bin.len(),
        bin.len()
    );
    let mut json_bytes = json_str.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&bin);

    let glb_path = std::env::temp_dir().join("pppixel_test_tri.glb");
    std::fs::write(&glb_path, &glb).expect("write test glb");
    renderer
        .register_gltf_mesh("custom_glb_prop", &glb_path)
        .expect("load synthetic .glb mesh");
    let _ = std::fs::remove_file(&glb_path);

    let mut tilemap = MultiLayerTileMap::new(16, 12, 1.0, "harbor_tiles");
    for y in 0..12 {
        for x in 0..16 {
            let gid = if y < 5 { 1 } else if y < 7 { 13 } else { 17 };
            tilemap.set_tile(TileLayer::Ground, x, y, gid);
        }
    }
    let mut sim = SimWorld::new(7);
    sim.spawn_entity(SimEntity {
        stable_id: 1,
        name: "harbor_tavern_building".into(),
        asset_key: "harbor_tavern".into(),
        asset_id: None,
        pos: WorldPos25D::new(8.0, 4.5, 0.0),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });
    sim.spawn_entity(SimEntity {
        stable_id: 2,
        name: "custom_prop".into(),
        asset_key: "custom_glb_prop".into(),
        asset_id: None,
        pos: WorldPos25D::new(6.0, 8.0, 0.25),
        vel: [0.0, 0.0],
        facing: Facing8::South,
        body_kind: BodyKind::Static,
        collider: Collider2D::None,
        is_player: false,
        active: true,
    });

    let registry = AssetRegistry::default();
    let style = StyleDnaV5::default();
    let lights = [PointLight25D {
        name: "test_lamp".into(),
        pos: WorldPos25D::new(8.0, 7.5, 1.8),
        color_rgb: [1.0, 0.72, 0.34],
        intensity: 2.2,
        radius: 5.0,
        flicker_amp: 0.0,
        flicker_hz: 0.0,
    }];
    let water = [WaterZone25D {
        name: "basin".into(),
        min_xy: [0.0, 9.5],
        max_xy: [16.0, 14.0],
        water_z: 0.02,
        ..Default::default()
    }];
    let wind = WindFieldConfig::default();

    let vp_left = ViewportTransform::new(cam_left, Vec2::new(8.0, 7.5), 640, 360);
    let vp_right = ViewportTransform::new(cam_right, Vec2::new(8.0, 7.5), 640, 360);

    let (w1, h1, img_left) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                viewport: &vp_left,
                tilemap: &tilemap,
                tileset: None,
                sim: &sim,
                registry: &registry,
                style: &style,
                lights: &lights,
                water_zones: &water,
                emitters: &[],
                bursts: &[],
                wind: &wind,
                ui_roots: &[],
                debug_mode: DebugViewMode::Final,
                dt_sec: 1.0 / 60.0,
                time_sec: 0.5,
            },
        )
        .expect("capture_stage perspective left yaw");
    let (w2, h2, img_right) = renderer
        .capture_stage(
            &device,
            &queue,
            &RenderFrameInput {
                viewport: &vp_right,
                tilemap: &tilemap,
                tileset: None,
                sim: &sim,
                registry: &registry,
                style: &style,
                lights: &lights,
                water_zones: &water,
                emitters: &[],
                bursts: &[],
                wind: &wind,
                ui_roots: &[],
                debug_mode: DebugViewMode::Final,
                dt_sec: 1.0 / 60.0,
                time_sec: 0.5,
            },
        )
        .expect("capture_stage perspective right yaw");
    assert_eq!((w1, h1), (322, 182));
    assert_eq!((w2, h2), (322, 182));
    assert_ne!(
        img_left, img_right,
        "different 3D camera yaw angles must render distinct perspective projections"
    );
}
