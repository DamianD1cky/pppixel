use std::collections::BTreeMap;

use pppixel_core::{UiIntent, ViewportTransform, WorldPos25D};
use taffy::prelude::*;

use super::font_atlas::FontAtlas;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x
            && py >= self.y
            && px < self.x + self.width as i32
            && py < self.y + self.height as i32
    }

    pub fn intersect(&self, other: PhysicalRect) -> Option<PhysicalRect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width as i32).min(other.x + other.width as i32);
        let y1 = (self.y + self.height as i32).min(other.y + other.height as i32);
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(PhysicalRect {
                x: x0,
                y: y0,
                width: (x1 - x0) as u32,
                height: (y1 - y0) as u32,
            })
        }
    }
}

#[derive(Debug, Clone)]
pub struct RichTextSpan {
    pub text: String,
    pub color: [u8; 4],
}

#[derive(Debug, Clone)]
pub struct NineSliceStyle {
    pub bg_color: [u8; 4],
    pub border_outer: [u8; 4],
    pub border_inner: [u8; 4],
    pub border_px: u32,
}

impl Default for NineSliceStyle {
    fn default() -> Self {
        Self {
            bg_color: [16, 20, 30, 232],
            border_outer: [212, 174, 108, 255],
            border_inner: [68, 54, 38, 255],
            border_px: 2,
        }
    }
}

#[derive(Debug, Clone)]
pub enum UiWidgetKind {
    Container,
    NineSlicePanel(NineSliceStyle),
    Label {
        text: String,
        font_size: u16,
        color: [u8; 4],
        shadow: bool,
    },
    RichText {
        spans: Vec<RichTextSpan>,
        font_size: u16,
        shadow: bool,
    },
    ProgressBar {
        fraction: f32,
        fill_color: [u8; 4],
        bg_color: [u8; 4],
        border_color: [u8; 4],
    },
    Button {
        label: String,
        font_size: u16,
        intent: UiIntent,
        style: NineSliceStyle,
        focused_border: [u8; 4],
    },
    Icon {
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        tint: [u8; 4],
    },
}

#[derive(Debug, Clone)]
pub struct UiNode {
    pub id: String,
    pub kind: UiWidgetKind,
    pub width_px: Option<f32>,
    pub height_px: Option<f32>,
    pub padding_px: f32,
    pub gap_px: f32,
    pub row: bool,
    pub grid_columns: Option<u16>,
    pub scrollable: bool,
    pub world_anchor: Option<(WorldPos25D, [i32; 2])>,
    pub screen_offset: Option<[i32; 2]>,
    pub children: Vec<UiNode>,
}

impl UiNode {
    pub fn panel(id: impl Into<String>, style: NineSliceStyle) -> Self {
        Self {
            id: id.into(),
            kind: UiWidgetKind::NineSlicePanel(style),
            width_px: None,
            height_px: None,
            padding_px: 10.0,
            gap_px: 6.0,
            row: false,
            grid_columns: None,
            scrollable: false,
            world_anchor: None,
            screen_offset: None,
            children: Vec::new(),
        }
    }

    pub fn label(
        id: impl Into<String>,
        text: impl Into<String>,
        font_size: u16,
        color: [u8; 4],
    ) -> Self {
        Self {
            id: id.into(),
            kind: UiWidgetKind::Label {
                text: text.into(),
                font_size,
                color,
                shadow: true,
            },
            width_px: None,
            height_px: None,
            padding_px: 0.0,
            gap_px: 0.0,
            row: false,
            grid_columns: None,
            scrollable: false,
            world_anchor: None,
            screen_offset: None,
            children: Vec::new(),
        }
    }

    pub fn rich_text(id: impl Into<String>, spans: Vec<RichTextSpan>, font_size: u16) -> Self {
        Self {
            id: id.into(),
            kind: UiWidgetKind::RichText {
                spans,
                font_size,
                shadow: true,
            },
            width_px: None,
            height_px: None,
            padding_px: 0.0,
            gap_px: 0.0,
            row: false,
            grid_columns: None,
            scrollable: false,
            world_anchor: None,
            screen_offset: None,
            children: Vec::new(),
        }
    }

    pub fn progress_bar(
        id: impl Into<String>,
        width_px: f32,
        height_px: f32,
        fraction: f32,
        fill_color: [u8; 4],
    ) -> Self {
        Self {
            id: id.into(),
            kind: UiWidgetKind::ProgressBar {
                fraction: fraction.clamp(0.0, 1.0),
                fill_color,
                bg_color: [28, 22, 26, 255],
                border_color: [212, 174, 108, 255],
            },
            width_px: Some(width_px),
            height_px: Some(height_px),
            padding_px: 0.0,
            gap_px: 0.0,
            row: false,
            grid_columns: None,
            scrollable: false,
            world_anchor: None,
            screen_offset: None,
            children: Vec::new(),
        }
    }

    pub fn button(
        id: impl Into<String>,
        label: impl Into<String>,
        font_size: u16,
        intent: UiIntent,
    ) -> Self {
        Self {
            id: id.into(),
            kind: UiWidgetKind::Button {
                label: label.into(),
                font_size,
                intent,
                style: NineSliceStyle::default(),
                focused_border: [96, 232, 255, 255],
            },
            width_px: None,
            height_px: None,
            padding_px: 6.0,
            gap_px: 0.0,
            row: false,
            grid_columns: None,
            scrollable: false,
            world_anchor: None,
            screen_offset: None,
            children: Vec::new(),
        }
    }

    pub fn icon(
        id: impl Into<String>,
        width_px: f32,
        height_px: f32,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        tint: [u8; 4],
    ) -> Self {
        Self {
            id: id.into(),
            kind: UiWidgetKind::Icon {
                uv_min,
                uv_max,
                tint,
            },
            width_px: Some(width_px),
            height_px: Some(height_px),
            padding_px: 0.0,
            gap_px: 0.0,
            row: false,
            grid_columns: None,
            scrollable: false,
            world_anchor: None,
            screen_offset: None,
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ComputedUiElement {
    pub id: String,
    pub rect: PhysicalRect,
    pub kind: UiWidgetKind,
    pub padding_px: i32,
    pub clip_rect: Option<PhysicalRect>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct UiPointerResult {
    /// True if the pointer landed on any opaque UI panel or interactive widget (blocks world-space click-through).
    pub consumed: bool,
    /// Discrete gameplay intent emitted when an interactive widget is activated.
    pub intent: Option<UiIntent>,
}

/// Presentation-only UI retained state (scroll, hover, gamepad focus path).
/// Strictly isolated from `SimWorld`; only emits discrete `UiIntent` actions on user input.
#[derive(Debug, Default, Clone)]
pub struct UiPresentationState {
    pub hovered_id: Option<String>,
    pub focused_id: Option<String>,
    pub scroll_offsets: BTreeMap<String, i32>,
}

impl UiPresentationState {
    pub fn handle_pointer(
        &mut self,
        elements: &[ComputedUiElement],
        phys_x: i32,
        phys_y: i32,
        clicked: bool,
    ) -> UiPointerResult {
        self.hovered_id = None;
        for el in elements.iter().rev() {
            if let Some(clip) = el.clip_rect {
                if !clip.contains(phys_x, phys_y) {
                    continue;
                }
            }
            if el.rect.contains(phys_x, phys_y) {
                match &el.kind {
                    UiWidgetKind::Button { intent, .. } => {
                        self.hovered_id = Some(el.id.clone());
                        if clicked {
                            self.focused_id = Some(el.id.clone());
                            return UiPointerResult {
                                consumed: true,
                                intent: Some(intent.clone()),
                            };
                        }
                        return UiPointerResult {
                            consumed: true,
                            intent: None,
                        };
                    }
                    UiWidgetKind::NineSlicePanel(_) => {
                        return UiPointerResult {
                            consumed: true,
                            intent: None,
                        };
                    }
                    _ => {}
                }
            }
        }
        UiPointerResult::default()
    }

    pub fn cycle_focus(&mut self, elements: &[ComputedUiElement], delta: i32) {
        let buttons: Vec<&str> = elements
            .iter()
            .filter_map(|e| match e.kind {
                UiWidgetKind::Button { .. } => Some(e.id.as_str()),
                _ => None,
            })
            .collect();
        if buttons.is_empty() {
            self.focused_id = None;
            return;
        }
        let next = match self
            .focused_id
            .as_deref()
            .and_then(|fid| buttons.iter().position(|&b| b == fid))
        {
            Some(cur) => (cur as i32 + delta).rem_euclid(buttons.len() as i32) as usize,
            None => {
                if delta < 0 {
                    buttons.len() - 1
                } else {
                    0
                }
            }
        };
        self.focused_id = Some(buttons[next].to_string());
    }

    /// Activates the currently focused interactive UI element (for keyboard Enter / gamepad confirm).
    pub fn activate_focused(&self, elements: &[ComputedUiElement]) -> Option<UiIntent> {
        let fid = self.focused_id.as_deref()?;
        elements.iter().find_map(|el| {
            if el.id == fid {
                if let UiWidgetKind::Button { intent, .. } = &el.kind {
                    return Some(intent.clone());
                }
            }
            None
        })
    }

    /// Applies vertical mouse-wheel scroll delta to the hovered/focused container or active panel.
    pub fn scroll_by(&mut self, elements: &[ComputedUiElement], delta_px: i32) {
        let target_id = self
            .hovered_id
            .clone()
            .or_else(|| self.focused_id.clone())
            .or_else(|| {
                elements.iter().rev().find_map(|el| match el.kind {
                    UiWidgetKind::NineSlicePanel(_) => Some(el.id.clone()),
                    _ => None,
                })
            });
        if let Some(id) = target_id {
            let entry = self.scroll_offsets.entry(id).or_insert(0);
            *entry = (*entry + delta_px).max(0);
        }
    }
}

/// Computes integer physical-pixel layouts via `taffy` Flexbox/Grid and resolves Stage<->UI anchors.
pub fn compute_ui_layout(
    roots: &[UiNode],
    window_width: u32,
    window_height: u32,
    viewport: Option<&ViewportTransform>,
    fonts: &FontAtlas,
) -> Vec<ComputedUiElement> {
    let empty_scroll = BTreeMap::new();
    compute_ui_layout_with_scroll(
        roots,
        window_width,
        window_height,
        viewport,
        fonts,
        &empty_scroll,
    )
}

pub fn compute_ui_layout_with_scroll(
    roots: &[UiNode],
    window_width: u32,
    window_height: u32,
    viewport: Option<&ViewportTransform>,
    fonts: &FontAtlas,
    scroll_offsets: &BTreeMap<String, i32>,
) -> Vec<ComputedUiElement> {
    let mut out = Vec::new();
    for root in roots {
        let mut taffy: TaffyTree<Option<&UiNode>> = TaffyTree::new();
        let root_id = build_taffy_node(&mut taffy, root, fonts, false);
        let avail = Size {
            width: AvailableSpace::Definite(window_width as f32),
            height: AvailableSpace::Definite(window_height as f32),
        };
        let _ = taffy.compute_layout_with_measure(
            root_id,
            avail,
            |known, available, _nid, node_ctx, _style| {
                let Some(Some(node)) = node_ctx else {
                    return Size::ZERO;
                };
                measure_text_node(node, known, available, fonts)
            },
        );

        let origin = if let (Some((world_pos, offset)), Some(vp)) = (root.world_anchor, viewport) {
            let phys = vp.world_to_phys_ui(world_pos);
            [
                phys.x.round() as i32 + offset[0],
                phys.y.round() as i32 + offset[1],
            ]
        } else {
            root.screen_offset.unwrap_or([0, 0])
        };

        collect_layout_rects(
            &taffy,
            root_id,
            root,
            origin[0],
            origin[1],
            None,
            scroll_offsets,
            &mut out,
        );
    }
    out
}

fn build_taffy_node<'a>(
    taffy: &mut TaffyTree<Option<&'a UiNode>>,
    node: &'a UiNode,
    fonts: &FontAtlas,
    in_scrollable: bool,
) -> NodeId {
    let child_ids: Vec<NodeId> = node
        .children
        .iter()
        .map(|c| build_taffy_node(taffy, c, fonts, node.scrollable))
        .collect();

    let is_dynamic_text = matches!(
        node.kind,
        UiWidgetKind::Label { .. } | UiWidgetKind::RichText { .. }
    ) && node.children.is_empty();

    let (intrinsic_w, intrinsic_h) = if is_dynamic_text {
        (None, None)
    } else {
        measure_intrinsic(node, fonts)
    };
    let width = node
        .width_px
        .map(Dimension::Length)
        .or_else(|| intrinsic_w.map(Dimension::Length))
        .unwrap_or(Dimension::Auto);
    let height = node
        .height_px
        .map(Dimension::Length)
        .or_else(|| intrinsic_h.map(Dimension::Length))
        .unwrap_or(Dimension::Auto);

    let mut style = Style {
        display: if node.grid_columns.is_some() {
            Display::Grid
        } else {
            Display::Flex
        },
        flex_direction: if node.row {
            FlexDirection::Row
        } else {
            FlexDirection::Column
        },
        size: Size { width, height },
        padding: Rect::length(node.padding_px),
        gap: Size::length(node.gap_px),
        flex_shrink: if in_scrollable { 0.0 } else { 1.0 },
        ..Default::default()
    };
    if let Some(cols) = node.grid_columns {
        style.grid_template_columns =
            vec![repeat(GridTrackRepetition::Count(cols.max(1)), vec![auto()])];
    }

    if is_dynamic_text {
        taffy
            .new_leaf_with_context(style, Some(node))
            .expect("taffy leaf node allocation")
    } else {
        taffy
            .new_with_children(style, &child_ids)
            .expect("taffy node allocation")
    }
}

fn measure_text_node(
    node: &UiNode,
    known: Size<Option<f32>>,
    available: Size<AvailableSpace>,
    fonts: &FontAtlas,
) -> Size<f32> {
    let (text, font_size): (String, u16) = match &node.kind {
        UiWidgetKind::Label {
            text, font_size, ..
        } => (text.clone(), *font_size),
        UiWidgetKind::RichText {
            spans, font_size, ..
        } => (spans.iter().map(|s| s.text.as_str()).collect(), *font_size),
        _ => return Size::ZERO,
    };
    let line_h = fonts.line_height_px(font_size) as f32;
    let max_w = known.width.or(node.width_px).or(match available.width {
        AvailableSpace::Definite(w) => Some(w),
        _ => None,
    });
    if let Some(mw) = max_w {
        let wrap_limit = mw.max(font_size.max(8) as f32) as u32;
        let wrapped = fonts.wrap_text(&text, font_size, wrap_limit);
        let measured_w = wrapped
            .iter()
            .map(|l| fonts.measure_line_width(l, font_size) as f32)
            .fold(0.0f32, f32::max);
        let w = known.width.or(node.width_px).unwrap_or(measured_w.min(mw));
        let h = known
            .height
            .or(node.height_px)
            .unwrap_or((wrapped.len().max(1) as f32) * line_h);
        Size { width: w, height: h }
    } else {
        let w = text
            .split('\n')
            .map(|l| fonts.measure_line_width(l, font_size) as f32)
            .fold(0.0f32, f32::max);
        let lines = text.split('\n').count().max(1) as f32;
        let h = known.height.or(node.height_px).unwrap_or(lines * line_h);
        Size { width: w, height: h }
    }
}

fn measure_intrinsic(node: &UiNode, fonts: &FontAtlas) -> (Option<f32>, Option<f32>) {
    match &node.kind {
        UiWidgetKind::Button {
            label, font_size, ..
        } => {
            let w = fonts.measure_line_width(label, *font_size) as f32 + node.padding_px * 2.0 + 8.0;
            let h = fonts.line_height_px(*font_size) as f32 + node.padding_px * 2.0;
            (Some(w), Some(h))
        }
        _ => (None, None),
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_layout_rects(
    taffy: &TaffyTree<Option<&UiNode>>,
    node_id: NodeId,
    node: &UiNode,
    parent_x: i32,
    parent_y: i32,
    inherited_clip: Option<PhysicalRect>,
    scroll_offsets: &BTreeMap<String, i32>,
    out: &mut Vec<ComputedUiElement>,
) {
    let Ok(layout) = taffy.layout(node_id) else {
        return;
    };
    let x = parent_x + layout.location.x.round() as i32;
    let y = parent_y + layout.location.y.round() as i32;
    let width = layout.size.width.round().max(0.0) as u32;
    let height = layout.size.height.round().max(0.0) as u32;
    let rect = PhysicalRect {
        x,
        y,
        width,
        height,
    };
    let pad = node.padding_px.round() as i32;

    out.push(ComputedUiElement {
        id: node.id.clone(),
        rect,
        kind: node.kind.clone(),
        padding_px: pad,
        clip_rect: inherited_clip,
    });

    let (child_y_offset, child_clip) = if node.scrollable {
        let scroll_y = scroll_offsets.get(&node.id).copied().unwrap_or(0).max(0);
        let pad_u = pad.max(0) as u32;
        let inner_clip = PhysicalRect {
            x: rect.x + pad,
            y: rect.y + pad,
            width: rect.width.saturating_sub(pad_u * 2),
            height: rect.height.saturating_sub(pad_u * 2),
        };
        let merged_clip = match inherited_clip {
            Some(prev) => prev.intersect(inner_clip).unwrap_or(PhysicalRect {
                x: inner_clip.x,
                y: inner_clip.y,
                width: 0,
                height: 0,
            }),
            None => inner_clip,
        };
        (-scroll_y, Some(merged_clip))
    } else {
        (0, inherited_clip)
    };

    if let Ok(children) = taffy.children(node_id) {
        for (cid, cnode) in children.into_iter().zip(node.children.iter()) {
            collect_layout_rects(
                taffy,
                cid,
                cnode,
                x,
                y + child_y_offset,
                child_clip,
                scroll_offsets,
                out,
            );
        }
    }
}
