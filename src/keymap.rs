use crate::aim::{
    AimEngine, AimParams, DEFAULT_ZONE_MAX_X, DEFAULT_ZONE_MAX_Y, DEFAULT_ZONE_MIN_X,
    DEFAULT_ZONE_MIN_Y,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyButton {
    pub key: String,
    pub name: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JoystickConfig {
    pub up: String,
    pub down: String,
    pub left: String,
    pub right: String,
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    #[serde(default = "default_one")]
    pub forward_boost: f64,
    #[serde(default = "default_one")]
    pub reverse_boost: f64,
    #[serde(default)]
    pub smart_reverse: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrosshairConfig {
    #[serde(default)]
    pub enabled: bool,
    /// `"cross"` | `"dot"` | `"cross_dot"`
    #[serde(default = "default_crosshair_style")]
    pub style: String,
    #[serde(default = "default_crosshair_size")]
    pub size: f32,
    #[serde(default = "default_crosshair_opacity")]
    pub opacity: f32,
    #[serde(default = "default_crosshair_color")]
    pub color: String,
}

impl Default for CrosshairConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: default_crosshair_style(),
            size: default_crosshair_size(),
            opacity: default_crosshair_opacity(),
            color: default_crosshair_color(),
        }
    }
}

fn default_crosshair_style() -> String {
    "cross".to_string()
}
fn default_crosshair_size() -> f32 {
    12.0
}
fn default_crosshair_opacity() -> f32 {
    100.0
}
fn default_crosshair_color() -> String {
    "#FFFFFF".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookConfig {
    pub x: f64,
    pub y: f64,
    #[serde(default = "default_half")]
    pub radius: f64,
    /// Horizontal mouse sensitivity (`1.0` = `0.0005` screen width per raw count).
    #[serde(default = "default_sens_x", alias = "sensX")]
    pub sens_x: f64,
    /// Vertical mouse sensitivity (`0.65` default for controlled vertical recoil/headshots).
    #[serde(default = "default_sens_y", alias = "sensY")]
    pub sens_y: f64,
    /// Optional delta smoothing `0.0..=1.0` (`0.0` = pure zero-lag raw 1:1).
    #[serde(default)]
    pub smoothing: f64,
    #[serde(default)]
    pub invert_y: bool,
    /// Hold-to-suspend/peek key (MSI "Đình chỉ", e.g. `"x"` or `"lalt"`).
    #[serde(default = "default_suspend_key")]
    pub suspend_key: String,
    /// Optional numeric tweak/profile identifier (`0` = linear 1:1).
    #[serde(default)]
    pub tweak: u32,
    /// Optional smooth mouse acceleration (`false` = pure 1:1 linear).
    #[serde(default)]
    pub mouse_accel: bool,
    /// Whether `mouse_left` fires automatically in locked mode ("Kích hoạt bằng cách nhấp chuột trái").
    #[serde(default = "default_true")]
    pub fire_enabled: bool,
    /// Free-look (eye icon) configuration ("Chế độ nhìn xung quanh").
    #[serde(default)]
    pub free_look_enabled: bool,
    #[serde(default = "default_neg_one")]
    pub free_look_x: f64,
    #[serde(default = "default_neg_one")]
    pub free_look_y: f64,
    #[serde(default)]
    pub free_look_key: String,
    /// User-configurable right-side camera-rotation limit rectangle (0..=1 normalized).
    #[serde(default = "default_zone_min_x")]
    pub zone_min_x: f64,
    #[serde(default = "default_zone_max_x")]
    pub zone_max_x: f64,
    #[serde(default = "default_zone_min_y")]
    pub zone_min_y: f64,
    #[serde(default = "default_zone_max_y")]
    pub zone_max_y: f64,
    #[serde(default)]
    pub crosshair: CrosshairConfig,
}

fn default_half() -> f64 {
    0.5
}
fn default_sens_x() -> f64 {
    1.0
}
fn default_sens_y() -> f64 {
    0.65
}
fn default_true() -> bool {
    true
}
fn default_neg_one() -> f64 {
    -1.0
}
fn default_suspend_key() -> String {
    "x".to_string()
}
fn default_zone_min_x() -> f64 {
    DEFAULT_ZONE_MIN_X
}
fn default_zone_max_x() -> f64 {
    DEFAULT_ZONE_MAX_X
}
fn default_zone_min_y() -> f64 {
    DEFAULT_ZONE_MIN_Y
}
fn default_zone_max_y() -> f64 {
    DEFAULT_ZONE_MAX_Y
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TouchProfile {
    #[serde(default = "default_aspect")]
    pub aspect: f64,
    #[serde(default)]
    pub buttons: Vec<KeyButton>,
    pub joystick: JoystickConfig,
    pub look: LookConfig,
    #[serde(default = "default_orientation")]
    pub orientation: String,
    #[serde(default = "default_toggle_key")]
    pub toggle_key: String,
    #[serde(default)]
    pub tools: Vec<serde_json::Value>,
}

fn default_one() -> f64 {
    1.0
}
fn default_aspect() -> f64 {
    2.165
}
fn default_orientation() -> String {
    "landscape-a".to_string()
}
fn default_toggle_key() -> String {
    "lctrl".to_string()
}

impl TouchProfile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let txt = fs::read_to_string(path).map_err(|e| format!("read profile: {e}"))?;
        serde_json::from_str(&txt).map_err(|e| format!("parse profile: {e}"))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| format!("serialize: {e}"))?;
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        fs::write(path, json).map_err(|e| format!("write profile: {e}"))
    }
}

/// Single source of truth constructing `AimParams` (including right-side camera limit box
/// and 2D fire-button exclusion zone) from a `TouchProfile`.
pub fn aim_params_for_profile(profile: &TouchProfile, block_idle_recenter: bool) -> AimParams {
    let fire_pos = if profile.look.fire_enabled {
        profile
            .buttons
            .iter()
            .find(|b| b.key.eq_ignore_ascii_case("mouse_left"))
            .map(|b| (b.x.clamp(0.0, 1.0), b.y.clamp(0.0, 1.0)))
    } else {
        None
    };
    AimParams {
        anchor_x: profile.look.x,
        anchor_y: profile.look.y,
        sens_x: profile.look.sens_x,
        sens_y: profile.look.sens_y,
        invert_y: profile.look.invert_y,
        mouse_accel: profile.look.mouse_accel,
        aspect: profile.aspect,
        is_landscape: matches!(profile.orientation.as_str(), "landscape-a" | "landscape-b"),
        zone_min_x: profile.look.zone_min_x,
        zone_max_x: profile.look.zone_max_x,
        zone_min_y: profile.look.zone_min_y,
        zone_max_y: profile.look.zone_max_y,
        fire_pos,
        block_idle_recenter,
    }
}

/// Normalized UI coordinate -> iOS mainTouchscreen coordinate transform (0..=65535).
pub fn map_orientation(u: f64, v: f64, orientation: &str) -> (u16, u16) {
    let uc = u.clamp(0.0, 1.0);
    let vc = v.clamp(0.0, 1.0);
    let (nx, ny) = match orientation {
        "portrait" => (uc, vc),
        "portrait-u" => (1.0 - uc, 1.0 - vc),
        "landscape-b" => (vc, 1.0 - uc),
        _ => (1.0 - vc, uc), // "landscape-a"
    };
    let hx = (nx.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let hy = (ny.clamp(0.0, 1.0) * 65535.0).round() as u16;
    (hx, hy)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JoyPhase {
    Idle,
    /// BlueStacks 5 / MSI App Player dynamic-joystick anchor (ActivationTime = 50 ms in Free Fire.cfg).
    AnchorCenter,
    Dragging,
}

#[derive(Debug, Clone)]
pub struct InputMapper {
    pub locked: bool,
    pub peek: bool,
    /// Active normalized contacts per slot (0=joystick, 1&3=camera look, 2=fire LMB, 4=button/free ptr).
    pub slots: [Option<(f64, f64)>; 5],
    joy_phase: JoyPhase,
    joy_anchor_since: Option<std::time::Instant>,
    /// Native HoaqMapRust camera-aim engine (owns slots 1 & 3 in locked mode).
    aim: AimEngine,
    /// Active button index -> touch slot (indexed by position so duplicate keys work simultaneously).
    btn_slot_map: HashMap<usize, usize>,
    pressed_keys: HashSet<String>,
    unlocked_mouse_down: Option<(f64, f64)>,
}

impl InputMapper {
    pub fn new(profile: &TouchProfile) -> Self {
        Self {
            locked: false,
            peek: false,
            slots: [None; 5],
            joy_phase: JoyPhase::Idle,
            joy_anchor_since: None,
            aim: AimEngine::new(profile.look.x, profile.look.y),
            btn_slot_map: HashMap::new(),
            pressed_keys: HashSet::new(),
            unlocked_mouse_down: None,
        }
    }

    pub fn has_pending_aim(&self) -> bool {
        self.aim.has_pending_carry()
    }

    pub fn take_aim_swaps(&mut self) -> u32 {
        self.aim.take_swaps()
    }

    /// Returns the active camera contact slot (`1` or `3`).
    #[cfg(test)]
    pub fn active_look_slot(&self) -> usize {
        self.aim.active_slot()
    }

    /// Returns unbounded virtual camera displacement across atomic edge swaps.
    #[cfg(test)]
    pub fn look_virtual_pos(&self) -> (f64, f64) {
        self.aim.virtual_pos()
    }

    /// Cleanly transitions lock state.
    /// On Lock ON: immediately places look contact DOWN inside the fire-separated camera zone (`slot 1`).
    pub fn set_locked(&mut self, locked: bool, profile: &TouchProfile) {
        if self.locked == locked {
            return;
        }
        self.locked = locked;
        self.peek = false;
        self.release_all(profile);
        if locked {
            let zone = aim_params_for_profile(profile, false).camera_zone();
            let out = self.aim.activate_in_zone(profile.look.x, profile.look.y, &zone);
            self.slots[out.active_slot] = Some(out.pos);
            self.slots[out.inactive_slot] = None;
        }
    }

    pub fn set_peek(&mut self, peek: bool, profile: &TouchProfile) {
        if self.peek == peek {
            return;
        }
        self.peek = peek;
        let zone = aim_params_for_profile(profile, false).camera_zone();
        if peek {
            self.aim.reset_in_zone(profile.look.x, profile.look.y, &zone);
            self.slots[1] = None;
            self.slots[3] = None;
        } else if self.locked {
            let out = self.aim.activate_in_zone(profile.look.x, profile.look.y, &zone);
            self.slots[out.active_slot] = Some(out.pos);
            self.slots[out.inactive_slot] = None;
        }
    }

    pub fn release_all(&mut self, profile: &TouchProfile) {
        self.slots = [None; 5];
        self.joy_phase = JoyPhase::Idle;
        self.joy_anchor_since = None;
        self.btn_slot_map.clear();
        self.pressed_keys.clear();
        self.unlocked_mouse_down = None;
        let zone = aim_params_for_profile(profile, false).camera_zone();
        self.aim.reset_in_zone(profile.look.x, profile.look.y, &zone);
    }

    /// Updates unlocked cursor touch (slot 4 ONLY).
    pub fn update_unlocked_pointer(&mut self, down: Option<(f64, f64)>) {
        self.unlocked_mouse_down = down.map(|(u, v)| (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)));
        if !self.locked || self.peek {
            self.slots[4] = self.unlocked_mouse_down;
        }
    }

    /// Helper for button-only unit tests.
    #[cfg(test)]
    pub fn update_buttons_only(&mut self, profile: &TouchProfile, down_keys: &HashSet<String>) {
        self.update_inner(profile, down_keys, None);
    }

    /// Updates keyboard/mouse button state and steps the HoaqMapRust camera-aim engine.
    pub fn update_keys(
        &mut self,
        profile: &TouchProfile,
        down_keys: &HashSet<String>,
        mouse_delta: (f64, f64),
    ) {
        self.update_inner(profile, down_keys, Some(mouse_delta));
    }

    fn update_inner(
        &mut self,
        profile: &TouchProfile,
        down_keys: &HashSet<String>,
        mouse_delta: Option<(f64, f64)>,
    ) {
        self.pressed_keys = down_keys.clone();

        // Slot 0: 2-phase BlueStacks 5 dynamic WASD Joystick.
        // Phase 1 touches exact center (x, y) for ~18ms so Free Fire anchors the virtual stick origin.
        // Phase 2 drags smoothly out to (x + dir * radius * scale).
        let jx = (down_keys.contains(&profile.joystick.right.to_lowercase()) as i32
            - down_keys.contains(&profile.joystick.left.to_lowercase()) as i32) as f64;
        let jy = (down_keys.contains(&profile.joystick.down.to_lowercase()) as i32
            - down_keys.contains(&profile.joystick.up.to_lowercase()) as i32) as f64;
        if jx != 0.0 || jy != 0.0 {
            let len = (jx * jx + jy * jy).sqrt();
            let scale = if jy < 0.0 {
                profile.joystick.forward_boost
            } else if jy > 0.0 {
                profile.joystick.reverse_boost
            } else {
                1.0
            };
            let tx = (profile.joystick.x + (jx / len) * profile.joystick.radius * scale).clamp(0.0, 1.0);
            let ty = (profile.joystick.y + (jy / len) * profile.joystick.radius * scale).clamp(0.0, 1.0);
            match self.joy_phase {
                JoyPhase::Idle => {
                    self.joy_phase = JoyPhase::AnchorCenter;
                    self.joy_anchor_since = Some(std::time::Instant::now());
                    self.slots[0] = Some((
                        profile.joystick.x.clamp(0.0, 1.0),
                        profile.joystick.y.clamp(0.0, 1.0),
                    ));
                }
                JoyPhase::AnchorCenter => {
                    let elapsed = self
                        .joy_anchor_since
                        .map(|t| t.elapsed())
                        .unwrap_or_default();
                    // Matches BlueStacks/MSI Free Fire.cfg ActivationTime = 50 ms
                    if elapsed >= std::time::Duration::from_millis(50) {
                        self.joy_phase = JoyPhase::Dragging;
                        self.slots[0] = Some((tx, ty));
                    } else {
                        self.slots[0] = Some((
                            profile.joystick.x.clamp(0.0, 1.0),
                            profile.joystick.y.clamp(0.0, 1.0),
                        ));
                    }
                }
                JoyPhase::Dragging => {
                    self.slots[0] = Some((tx, ty));
                }
            }
        } else {
            self.joy_phase = JoyPhase::Idle;
            self.joy_anchor_since = None;
            self.slots[0] = None;
        }

        if !self.locked || self.peek {
            // BlueStacks 5 unlocked mode:
            // - Slot 0 (WASD) stays active above.
            // - Slot 1 (Camera Look) is ALWAYS lifted.
            // - Slot 4 is reserved exclusively for free cursor left-click/drag.
            // - Slots 2 & 3 execute ALL bound keymap buttons EXCEPT "mouse_left".
            self.slots[1] = None;
            if self.aim.is_active() {
                self.slots[self.aim.active_slot()] = None;
                let zone = aim_params_for_profile(profile, false).camera_zone();
                self.aim.reset_in_zone(profile.look.x, profile.look.y, &zone);
            }

            let active_indices: HashSet<usize> = profile
                .buttons
                .iter()
                .enumerate()
                .filter(|(_, b)| {
                    let kl = b.key.to_lowercase();
                    kl != "mouse_left" && down_keys.contains(&kl)
                })
                .map(|(i, _)| i)
                .collect();

            // Release any slot previously holding slot 4 or a released/removed button index
            let to_remove: Vec<usize> = self
                .btn_slot_map
                .iter()
                .filter(|(idx, &s)| s >= 4 || !active_indices.contains(*idx))
                .map(|(&idx, _)| idx)
                .collect();
            for idx in to_remove {
                if let Some(s) = self.btn_slot_map.remove(&idx) {
                    if s < 4 {
                        self.slots[s] = None;
                    }
                }
            }

            // Assign free slots 2..4 (slots 2 and 3 only) to pressed non-LMB buttons
            for (idx, btn) in profile.buttons.iter().enumerate() {
                if !active_indices.contains(&idx) {
                    continue;
                }
                if let Some(&s) = self.btn_slot_map.get(&idx) {
                    self.slots[s] = Some((btn.x.clamp(0.0, 1.0), btn.y.clamp(0.0, 1.0)));
                    continue;
                }
                if let Some(free_slot) = (2..4).find(|&s| self.slots[s].is_none()) {
                    self.btn_slot_map.insert(idx, free_slot);
                    self.slots[free_slot] = Some((btn.x.clamp(0.0, 1.0), btn.y.clamp(0.0, 1.0)));
                }
            }

            self.slots[4] = self.unlocked_mouse_down;
            return;
        }

        // Locked mode slot isolation:
        // - slot 0: WASD Joystick (exclusive)
        // - slots 1 <-> 3: HoaqMapRust AimEngine strictly inside fire-separated CameraZone (exclusive)
        // - slot 2: `mouse_left` fire button (100% exclusive — NEVER stolen or evicted by other keys!)
        // - slot 4: all other action buttons (RMB, Space, C, R, F, etc.)
        if let Some((dx, dy)) = mouse_delta {
            let block_recenter =
                down_keys.contains("mouse_left") || down_keys.contains("mouse_right");
            let params = aim_params_for_profile(profile, block_recenter);
            let out = self.aim.step(dx, dy, &params);
            self.slots[out.active_slot] = Some(out.pos);
            self.slots[out.inactive_slot] = None;
        }

        let active_indices: HashSet<usize> = profile
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                let is_fire = b.key.eq_ignore_ascii_case("mouse_left");
                if is_fire && !profile.look.fire_enabled {
                    return false;
                }
                down_keys.contains(&b.key.to_lowercase())
            })
            .map(|(i, _)| i)
            .collect();

        // Release slots that are no longer held or violate strict slot ownership
        // (only `mouse_left` may occupy slot 2; non-fire keys may only occupy slot 4).
        let to_remove: Vec<usize> = self
            .btn_slot_map
            .iter()
            .filter(|(&idx, &s)| {
                if !active_indices.contains(&idx) {
                    return true;
                }
                let is_fire = profile
                    .buttons
                    .get(idx)
                    .map(|b| b.key.eq_ignore_ascii_case("mouse_left"))
                    .unwrap_or(false);
                if is_fire {
                    s != 2
                } else {
                    s != 4
                }
            })
            .map(|(&idx, _)| idx)
            .collect();
        for idx in to_remove {
            if let Some(s) = self.btn_slot_map.remove(&idx) {
                if s == 2 || s == 4 {
                    self.slots[s] = None;
                }
            }
        }

        let mut pending_indices: Vec<usize> = Vec::new();
        for (idx, btn) in profile.buttons.iter().enumerate() {
            if !active_indices.contains(&idx) {
                continue;
            }
            if let Some(&s) = self.btn_slot_map.get(&idx) {
                self.slots[s] = Some((btn.x.clamp(0.0, 1.0), btn.y.clamp(0.0, 1.0)));
            } else {
                pending_indices.push(idx);
            }
        }
        let btn_priority = |key: &str| -> u8 {
            if key.eq_ignore_ascii_case("mouse_left") {
                0
            } else if key.eq_ignore_ascii_case("mouse_right") {
                1
            } else {
                2
            }
        };
        pending_indices.sort_by_key(|&idx| (btn_priority(&profile.buttons[idx].key), idx));

        for idx in pending_indices {
            let btn = &profile.buttons[idx];
            if btn.key.eq_ignore_ascii_case("mouse_left") {
                if self.slots[2].is_none() {
                    self.btn_slot_map.insert(idx, 2);
                    self.slots[2] = Some((btn.x.clamp(0.0, 1.0), btn.y.clamp(0.0, 1.0)));
                }
            } else if self.slots[4].is_none() {
                self.btn_slot_map.insert(idx, 4);
                self.slots[4] = Some((btn.x.clamp(0.0, 1.0), btn.y.clamp(0.0, 1.0)));
            }
        }
    }

    pub fn to_ios_contacts(&self, orientation: &str) -> Vec<(u8, bool, u16, u16)> {
        let mut out = Vec::with_capacity(5);
        for (cid, slot) in self.slots.iter().enumerate() {
            if let Some((u, v)) = *slot {
                let (hx, hy) = map_orientation(u, v, orientation);
                out.push((cid as u8, true, hx, hy));
            }
        }
        out
    }

    #[allow(dead_code)]
    pub fn primary_normalized(&self) -> Option<(f64, f64)> {
        if !self.locked || self.peek {
            for idx in [4, 2, 3, 0] {
                if self.slots[idx].is_some() {
                    return self.slots[idx];
                }
            }
            return None;
        }
        for idx in [4, 2, self.aim.active_slot(), 0] {
            if self.slots[idx].is_some() {
                return self.slots[idx];
            }
        }
        None
    }
}

pub fn egui_key_to_profile_name(k: egui::Key) -> Option<&'static str> {
    use egui::Key::*;
    Some(match k {
        A => "a",
        B => "b",
        C => "c",
        D => "d",
        E => "e",
        F => "f",
        G => "g",
        H => "h",
        I => "i",
        J => "j",
        K => "k",
        L => "l",
        M => "m",
        N => "n",
        O => "o",
        P => "p",
        Q => "q",
        R => "r",
        S => "s",
        T => "t",
        U => "u",
        V => "v",
        W => "w",
        X => "x",
        Y => "y",
        Z => "z",
        Num0 => "0",
        Num1 => "1",
        Num2 => "2",
        Num3 => "3",
        Num4 => "4",
        Num5 => "5",
        Num6 => "6",
        Num7 => "7",
        Num8 => "8",
        Num9 => "9",
        Space => "space",
        Tab => "tab",
        Enter => "enter",
        Escape => "escape",
        Backtick => "backquote",
        F1 => "f1",
        F2 => "f2",
        F3 => "f3",
        F4 => "f4",
        F5 => "f5",
        F6 => "f6",
        F7 => "f7",
        F8 => "f8",
        F9 => "f9",
        F10 => "f10",
        F11 => "f11",
        F12 => "f12",
        _ => return None,
    })
}

pub fn collect_pressed_keys(ctx: &egui::Context) -> HashSet<String> {
    let mut set = HashSet::new();
    ctx.input(|i| {
        for &k in &i.keys_down {
            if let Some(nm) = egui_key_to_profile_name(k) {
                set.insert(nm.to_string());
            }
        }
        if i.modifiers.shift {
            set.insert("lshift".to_string());
        }
        if i.modifiers.ctrl {
            set.insert("lctrl".to_string());
        }
        if i.modifiers.alt {
            set.insert("lalt".to_string());
        }
        if i.pointer.button_down(egui::PointerButton::Primary) {
            set.insert("mouse_left".to_string());
        }
        if i.pointer.button_down(egui::PointerButton::Secondary) {
            set.insert("mouse_right".to_string());
        }
        if i.pointer.button_down(egui::PointerButton::Middle) {
            set.insert("mouse_middle".to_string());
        }
    });
    set
}

pub const WIN32_KEY_TABLE: &[(i32, &str)] = &[
    (0x41, "a"),
    (0x42, "b"),
    (0x43, "c"),
    (0x44, "d"),
    (0x45, "e"),
    (0x46, "f"),
    (0x47, "g"),
    (0x48, "h"),
    (0x49, "i"),
    (0x4A, "j"),
    (0x4B, "k"),
    (0x4C, "l"),
    (0x4D, "m"),
    (0x4E, "n"),
    (0x4F, "o"),
    (0x50, "p"),
    (0x51, "q"),
    (0x52, "r"),
    (0x53, "s"),
    (0x54, "t"),
    (0x55, "u"),
    (0x56, "v"),
    (0x57, "w"),
    (0x58, "x"),
    (0x59, "y"),
    (0x5A, "z"),
    (0x30, "0"),
    (0x31, "1"),
    (0x32, "2"),
    (0x33, "3"),
    (0x34, "4"),
    (0x35, "5"),
    (0x36, "6"),
    (0x37, "7"),
    (0x38, "8"),
    (0x39, "9"),
    (0x20, "space"),
    (0x09, "tab"),
    (0x0D, "enter"),
    (0xA0, "lshift"),
    (0xA2, "lctrl"),
    (0xA4, "lalt"),
    (0x70, "f1"),
    (0x71, "f2"),
    (0x72, "f3"),
    (0x73, "f4"),
    (0x74, "f5"),
    (0x75, "f6"),
    (0x76, "f7"),
    (0x77, "f8"),
    (0x78, "f9"),
    (0x79, "f10"),
    (0x7A, "f11"),
    (0x7B, "f12"),
    (0x01, "mouse_left"),
    (0x02, "mouse_right"),
    (0x04, "mouse_middle"),
    (0x05, "mouse_x1"),
    (0x06, "mouse_x2"),
    (0xC0, "backquote"),
];

pub const KEY_BIT_MOUSE_LEFT: u32 = 54;
#[cfg(test)]
pub const KEY_BIT_MOUSE_RIGHT: u32 = 55;
#[cfg(test)]
pub const KEY_BIT_MOUSE_MIDDLE: u32 = 56;
#[cfg(test)]
pub const KEY_BIT_MOUSE_X1: u32 = 57;
#[cfg(test)]
pub const KEY_BIT_MOUSE_X2: u32 = 58;
pub const KEY_MASK_MOUSE_BUTTONS: u64 = 0b1_1111u64 << KEY_BIT_MOUSE_LEFT;

/// Replaces the 5 mouse-button bits in `key_mask` with authoritative `WM_INPUT` button state.
pub fn merge_raw_mouse_buttons(key_mask: u64, raw_btns: u8) -> u64 {
    (key_mask & !KEY_MASK_MOUSE_BUTTONS) | (((raw_btns & 0b1_1111) as u64) << KEY_BIT_MOUSE_LEFT)
}

#[cfg(target_os = "windows")]
pub fn poll_win32_key_mask() -> u64 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let mut mask = 0u64;
    let down = |vk: i32| -> bool { unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 } };
    for (bit, &(vk, _)) in WIN32_KEY_TABLE.iter().enumerate() {
        if down(vk) || (vk == 0xA0 && down(0xA1)) {
            mask |= 1u64 << bit;
        }
    }
    mask
}

#[cfg(not(target_os = "windows"))]
pub fn poll_win32_key_mask() -> u64 {
    0
}

pub fn fill_keys_from_mask(mask: u64, out: &mut HashSet<String>) {
    out.clear();
    let mut bits = mask;
    while bits != 0 {
        let bit = bits.trailing_zeros() as usize;
        if let Some(&(_, name)) = WIN32_KEY_TABLE.get(bit) {
            out.insert(name.to_string());
        }
        bits &= bits - 1;
    }
}

pub fn poll_win32_pressed_keys() -> HashSet<String> {
    let mut set = HashSet::new();
    fill_keys_from_mask(poll_win32_key_mask(), &mut set);
    set
}
