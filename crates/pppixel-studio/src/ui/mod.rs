pub mod bottom_dock;
pub mod hierarchy;
pub mod inspector;
pub mod overlays;
pub mod state;
pub mod theme;
pub mod topbar;
pub mod viewport;
pub mod widgets;

use crate::session::StudioSession;

use self::bottom_dock::draw_bottom_dock;
use self::hierarchy::draw_hierarchy_panel;
use self::inspector::draw_inspector_panel;
use self::overlays::{draw_all_modals, draw_bottom_status_bar};
use self::state::UiState;
use self::topbar::draw_topbar;
use self::viewport::draw_viewport;

#[allow(clippy::too_many_arguments)]
pub fn draw_director_ui(
    ctx: &egui::Context,
    session: &mut StudioSession,
    ui_state: &mut UiState,
    desired_vp_size: &mut [u32; 2],
    vp_tex_id: egui::TextureId,
    vp_w: u32,
    vp_h: u32,
    backend_name: &str,
    fps: f32,
) {
    draw_topbar(ctx, session, ui_state);
    draw_bottom_status_bar(ctx, session, ui_state, backend_name, fps);
    draw_bottom_dock(ctx, session, ui_state);
    draw_hierarchy_panel(ctx, session, ui_state);
    draw_inspector_panel(ctx, session, ui_state);
    draw_viewport(
        ctx,
        session,
        ui_state,
        desired_vp_size,
        vp_tex_id,
        vp_w,
        vp_h,
    );
    draw_all_modals(ctx, session, ui_state);
}
