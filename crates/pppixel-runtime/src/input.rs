use std::collections::BTreeSet;

use glam::Vec2;
use pppixel_core::{ActionMap, InputFrame, UiIntent, ViewportTransform};

/// Unified desktop input collector combining keyboard, mouse (physical -> 2.5D ground world),
/// and `gilrs` dual-stick gamepad input into deterministic `InputFrame` snapshots.
pub struct InputCollector {
    pub action_map: ActionMap,
    keys_down: BTreeSet<String>,
    prev_keys_down: BTreeSet<String>,
    mouse_buttons_down: BTreeSet<String>,
    prev_mouse_buttons_down: BTreeSet<String>,
    mouse_phys: Option<[f32; 2]>,
    #[cfg(any(target_os = "macos", target_os = "windows", feature = "gamepad"))]
    gamepad: Option<gilrs::Gilrs>,
    gamepad_buttons_down: BTreeSet<String>,
    prev_gamepad_buttons_down: BTreeSet<String>,
    gamepad_left_stick: [f32; 2],
    gamepad_right_stick: [f32; 2],
    pending_ui_intents: Vec<UiIntent>,
}

impl Default for InputCollector {
    fn default() -> Self {
        Self::new(ActionMap::default(), true)
    }
}

impl InputCollector {
    pub fn new(action_map: ActionMap, enable_gamepad: bool) -> Self {
        #[cfg(any(target_os = "macos", target_os = "windows", feature = "gamepad"))]
        let gamepad = if enable_gamepad {
            match gilrs::Gilrs::new() {
                Ok(g) => Some(g),
                Err(err) => {
                    tracing::debug!(error = %err, "gilrs gamepad unavailable; continuing with keyboard+mouse");
                    None
                }
            }
        } else {
            None
        };
        #[cfg(not(any(target_os = "macos", target_os = "windows", feature = "gamepad")))]
        let _ = enable_gamepad;
        Self {
            action_map,
            keys_down: BTreeSet::new(),
            prev_keys_down: BTreeSet::new(),
            mouse_buttons_down: BTreeSet::new(),
            prev_mouse_buttons_down: BTreeSet::new(),
            mouse_phys: None,
            #[cfg(any(target_os = "macos", target_os = "windows", feature = "gamepad"))]
            gamepad,
            gamepad_buttons_down: BTreeSet::new(),
            prev_gamepad_buttons_down: BTreeSet::new(),
            gamepad_left_stick: [0.0, 0.0],
            gamepad_right_stick: [0.0, 0.0],
            pending_ui_intents: Vec::new(),
        }
    }

    pub fn set_key(&mut self, key_code: &str, pressed: bool) {
        if pressed {
            self.keys_down.insert(key_code.to_string());
        } else {
            self.keys_down.remove(key_code);
        }
    }

    pub fn set_mouse_button(&mut self, button_code: &str, pressed: bool) {
        if pressed {
            self.mouse_buttons_down.insert(button_code.to_string());
        } else {
            self.mouse_buttons_down.remove(button_code);
        }
    }

    pub fn set_mouse_phys(&mut self, x: f32, y: f32) {
        self.mouse_phys = Some([x, y]);
    }

    pub fn mouse_phys(&self) -> Option<[f32; 2]> {
        self.mouse_phys
    }

    pub fn push_ui_intent(&mut self, intent: UiIntent) {
        self.pending_ui_intents.push(intent);
    }

    pub fn set_gamepad_button(&mut self, button_name: &str, pressed: bool) {
        if pressed {
            self.gamepad_buttons_down.insert(button_name.to_string());
        } else {
            self.gamepad_buttons_down.remove(button_name);
        }
    }

    /// Returns true if `button_name` is newly pressed since the previous `build_frame` call.
    pub fn gamepad_just_pressed(&self, button_name: &str) -> bool {
        self.gamepad_buttons_down.contains(button_name)
            && !self.prev_gamepad_buttons_down.contains(button_name)
    }

    /// Marks a newly-pressed gamepad button as already consumed by UI focus activation so the
    /// same press does not also trigger a gameplay action (e.g. `South` -> `PrimaryAttack`).
    pub fn consume_gamepad_press(&mut self, button_name: &str) {
        if self.gamepad_buttons_down.contains(button_name) {
            self.prev_gamepad_buttons_down
                .insert(button_name.to_string());
        }
    }

    pub fn set_gamepad_left_stick(&mut self, x: f32, y: f32) {
        let deadzone = (self.action_map.stick_deadzone_milli as f32 / 1000.0).clamp(0.0, 0.95);
        self.gamepad_left_stick = [
            if x.abs() < deadzone { 0.0 } else { x.clamp(-1.0, 1.0) },
            if y.abs() < deadzone { 0.0 } else { y.clamp(-1.0, 1.0) },
        ];
    }

    pub fn set_gamepad_right_stick(&mut self, x: f32, y: f32) {
        let deadzone = (self.action_map.stick_deadzone_milli as f32 / 1000.0).clamp(0.0, 0.95);
        self.gamepad_right_stick = [
            if x.abs() < deadzone { 0.0 } else { x.clamp(-1.0, 1.0) },
            if y.abs() < deadzone { 0.0 } else { y.clamp(-1.0, 1.0) },
        ];
    }

    #[cfg(any(target_os = "macos", target_os = "windows", feature = "gamepad"))]
    pub fn poll_gamepad(&mut self) {
        let Some(gilrs) = self.gamepad.as_mut() else {
            return;
        };
        let deadzone = (self.action_map.stick_deadzone_milli as f32 / 1000.0).clamp(0.0, 0.95);
        while let Some(event) = gilrs.next_event() {
            match event.event {
                gilrs::EventType::ButtonPressed(btn, _) => {
                    if let Some(name) = gilrs_button_name(btn) {
                        self.gamepad_buttons_down.insert(name.to_string());
                    }
                }
                gilrs::EventType::ButtonReleased(btn, _) => {
                    if let Some(name) = gilrs_button_name(btn) {
                        self.gamepad_buttons_down.remove(name);
                    }
                }
                gilrs::EventType::AxisChanged(axis, val, _) => {
                    let filtered = if val.abs() < deadzone { 0.0 } else { val };
                    match axis {
                        gilrs::Axis::LeftStickX => self.gamepad_left_stick[0] = filtered,
                        gilrs::Axis::LeftStickY => self.gamepad_left_stick[1] = -filtered,
                        gilrs::Axis::RightStickX => self.gamepad_right_stick[0] = filtered,
                        gilrs::Axis::RightStickY => self.gamepad_right_stick[1] = -filtered,
                        _ => {}
                    }
                }
                gilrs::EventType::Disconnected => {
                    self.gamepad_buttons_down.clear();
                    self.gamepad_left_stick = [0.0, 0.0];
                    self.gamepad_right_stick = [0.0, 0.0];
                }
                _ => {}
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", feature = "gamepad")))]
    pub fn poll_gamepad(&mut self) {}

    /// Produces a deterministic `InputFrame` for one fixed simulation step and advances edge state.
    pub fn build_frame(&mut self, viewport: Option<&ViewportTransform>) -> InputFrame {
        self.poll_gamepad();

        let mut move_v = Vec2::ZERO;
        if self.keys_down.contains("KeyW") || self.keys_down.contains("ArrowUp") || self.gamepad_buttons_down.contains("DPadUp") {
            move_v.y -= 1.0;
        }
        if self.keys_down.contains("KeyS") || self.keys_down.contains("ArrowDown") || self.gamepad_buttons_down.contains("DPadDown") {
            move_v.y += 1.0;
        }
        if self.keys_down.contains("KeyA") || self.keys_down.contains("ArrowLeft") || self.gamepad_buttons_down.contains("DPadLeft") {
            move_v.x -= 1.0;
        }
        if self.keys_down.contains("KeyD") || self.keys_down.contains("ArrowRight") || self.gamepad_buttons_down.contains("DPadRight") {
            move_v.x += 1.0;
        }
        move_v.x += self.gamepad_left_stick[0];
        move_v.y += self.gamepad_left_stick[1];
        if move_v.length_squared() > 1.0 {
            move_v = move_v.normalize();
        }

        let mut pressed_set = BTreeSet::new();
        let mut held_set = BTreeSet::new();

        for (binding, &action) in &self.action_map.key_bindings {
            let down_now =
                self.keys_down.contains(binding) || self.mouse_buttons_down.contains(binding);
            let down_prev = self.prev_keys_down.contains(binding)
                || self.prev_mouse_buttons_down.contains(binding);
            if down_now {
                held_set.insert(action);
                if !down_prev {
                    pressed_set.insert(action);
                }
            }
        }
        for (binding, &action) in &self.action_map.gamepad_bindings {
            let down_now = self.gamepad_buttons_down.contains(binding);
            let down_prev = self.prev_gamepad_buttons_down.contains(binding);
            if down_now {
                held_set.insert(action);
                if !down_prev {
                    pressed_set.insert(action);
                }
            }
        }

        let aim_world = self.mouse_phys.and_then(|[mx, my]| {
            viewport
                .and_then(|vp| vp.phys_to_world_at_z(Vec2::new(mx, my), 0.0))
                .map(|w| [w.x, w.y])
        });
        let rstick = Vec2::new(self.gamepad_right_stick[0], self.gamepad_right_stick[1]);
        let aim_dir = if rstick.length_squared() > 1e-4 {
            let n = rstick.normalize();
            Some([n.x, n.y])
        } else {
            None
        };

        self.prev_keys_down = self.keys_down.clone();
        self.prev_mouse_buttons_down = self.mouse_buttons_down.clone();
        self.prev_gamepad_buttons_down = self.gamepad_buttons_down.clone();

        InputFrame {
            move_vec: [move_v.x, move_v.y],
            aim_dir,
            aim_world,
            mouse_phys: self.mouse_phys,
            pressed: pressed_set.into_iter().collect(),
            held: held_set.into_iter().collect(),
            ui_intents: std::mem::take(&mut self.pending_ui_intents),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", feature = "gamepad"))]
fn gilrs_button_name(btn: gilrs::Button) -> Option<&'static str> {
    match btn {
        gilrs::Button::South => Some("South"),
        gilrs::Button::East => Some("East"),
        gilrs::Button::West => Some("West"),
        gilrs::Button::North => Some("North"),
        gilrs::Button::Start => Some("Start"),
        gilrs::Button::Select => Some("Select"),
        gilrs::Button::LeftTrigger => Some("LeftBumper"),
        gilrs::Button::RightTrigger => Some("RightBumper"),
        gilrs::Button::DPadUp => Some("DPadUp"),
        gilrs::Button::DPadDown => Some("DPadDown"),
        gilrs::Button::DPadLeft => Some("DPadLeft"),
        gilrs::Button::DPadRight => Some("DPadRight"),
        _ => None,
    }
}
