use crate::keymap::{egui_key_to_profile_name, KeyButton, TouchProfile};
use crate::theme::RustifyTheme;
use egui::{Align2, Color32, FontId, Pos2, Rect, Response, Rounding, Sense, Stroke, Ui};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedNode {
    None,
    Joystick,
    Look,
    Button(usize),
}

pub struct EditorState {
    pub active: bool,
    pub selected: SelectedNode,
    pub waiting_rebind: bool,
    pub show_hints_in_play: bool,
    pub controls_enabled: bool,
    pub overlay_opacity: f32,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            active: false,
            selected: SelectedNode::None,
            waiting_rebind: false,
            show_hints_in_play: true,
            controls_enabled: true,
            overlay_opacity: 0.72,
        }
    }
}

pub fn draw_overlay(
    ui: &mut Ui,
    video_rect: Rect,
    profile: &mut TouchProfile,
    editor: &mut EditorState,
    theme: &RustifyTheme,
) -> bool {
    let mut dirty = false;
    let painter = ui.painter_at(video_rect);

    if !editor.active {
        if !editor.show_hints_in_play || !editor.controls_enabled {
            draw_crosshair(&painter, video_rect, &profile.look.crosshair);
            return false;
        }
        let op = editor.overlay_opacity.clamp(0.05, 1.0);
        let a = |base: u8| -> u8 { (base as f32 * op).round().clamp(0.0, 255.0) as u8 };

        // BlueStacks 5 / MSI App Player translucent keycap hints during gameplay
        let joy_pos = norm_to_pos(video_rect, profile.joystick.x, profile.joystick.y);
        let joy_r = (profile.joystick.radius as f32 * video_rect.height()).max(26.0);
        painter.circle_stroke(
            joy_pos,
            joy_r,
            Stroke::new(1.3_f32, Color32::from_rgba_unmultiplied(230, 36, 62, a(165))),
        );
        for (lbl, ox, oy) in [
            ("W", 0.0, -joy_r + 12.0),
            ("S", 0.0, joy_r - 12.0),
            ("A", -joy_r + 12.0, 0.0),
            ("D", joy_r - 12.0, 0.0),
        ] {
            let cap = Rect::from_center_size(egui::pos2(joy_pos.x + ox, joy_pos.y + oy), egui::vec2(20.0, 20.0));
            painter.rect_filled(cap, Rounding::same(4.0), Color32::from_rgba_unmultiplied(245, 247, 250, a(215)));
            painter.text(
                cap.center(),
                Align2::CENTER_CENTER,
                lbl,
                FontId::proportional(10.0),
                Color32::from_rgba_unmultiplied(20, 22, 28, a(245)),
            );
        }

        let look_pos = norm_to_pos(video_rect, profile.look.x, profile.look.y);
        let look_col = Color32::from_rgba_unmultiplied(230, 36, 62, a(215));
        painter.circle_stroke(look_pos, 13.0, Stroke::new(1.4_f32, look_col));
        painter.line_segment(
            [egui::pos2(look_pos.x - 8.0, look_pos.y), egui::pos2(look_pos.x + 8.0, look_pos.y)],
            Stroke::new(1.0_f32, look_col),
        );
        painter.line_segment(
            [egui::pos2(look_pos.x, look_pos.y - 8.0), egui::pos2(look_pos.x, look_pos.y + 8.0)],
            Stroke::new(1.0_f32, look_col),
        );

        for btn in &profile.buttons {
            let p = norm_to_pos(video_rect, btn.x, btn.y);
            let lbl = short_key(&btn.key);
            let w = (lbl.len() as f32 * 6.5 + 11.0).max(21.0);
            let pill = Rect::from_center_size(p, egui::vec2(w, 19.0));
            painter.rect_filled(pill, Rounding::same(9.5), Color32::from_rgba_unmultiplied(242, 244, 248, a(215)));
            painter.rect_stroke(
                pill,
                Rounding::same(9.5),
                Stroke::new(0.8_f32, Color32::from_rgba_unmultiplied(20, 22, 28, a(90))),
            );
            painter.text(
                p,
                Align2::CENTER_CENTER,
                lbl,
                FontId::proportional(9.5),
                Color32::from_rgba_unmultiplied(18, 20, 26, a(245)),
            );
        }
        draw_crosshair(&painter, video_rect, &profile.look.crosshair);
        return false;
    }

    // Visual Keymap Editor Mode (MSI App Player / BlueStacks 5 style)
    painter.rect_filled(video_rect, Rounding::same(0.0), Color32::from_rgba_unmultiplied(10, 12, 18, 90));
    painter.rect_stroke(video_rect, Rounding::same(0.0), Stroke::new(1.5_f32, theme.accent));

    // Handle rebind key capture
    if editor.waiting_rebind {
        let mut bound: Option<String> = None;
        ui.ctx().input(|i| {
            for &k in &i.keys_down {
                if let Some(nm) = egui_key_to_profile_name(k) {
                    bound = Some(nm.to_string());
                    break;
                }
            }
            if bound.is_none() && i.pointer.button_clicked(egui::PointerButton::Secondary) {
                bound = Some("mouse_right".to_string());
            }
            if bound.is_none() && i.pointer.button_clicked(egui::PointerButton::Middle) {
                bound = Some("mouse_middle".to_string());
            }
        });
        if let Some(new_key) = bound {
            if let SelectedNode::Button(idx) = editor.selected {
                if let Some(btn) = profile.buttons.get_mut(idx) {
                    btn.key = new_key;
                    dirty = true;
                }
            }
            editor.waiting_rebind = false;
        }
    }

    // Joystick draggable node — exact MSI red circle ring + 4 white directional keycaps
    let joy_pos = norm_to_pos(video_rect, profile.joystick.x, profile.joystick.y);
    let joy_r = (profile.joystick.radius as f32 * video_rect.height()).max(34.0);
    let joy_resp = drag_handle(ui, "editor_joy", joy_pos, joy_r);
    if joy_resp.clicked() {
        editor.selected = SelectedNode::Joystick;
    }
    if joy_resp.dragged() {
        if let Some(pos) = joy_resp.interact_pointer_pos() {
            let (u, v) = pos_to_norm(video_rect, pos);
            profile.joystick.x = u;
            profile.joystick.y = v;
            editor.selected = SelectedNode::Joystick;
            dirty = true;
        }
    }
    let joy_sel = editor.selected == SelectedNode::Joystick;
    painter.circle_filled(joy_pos, joy_r, Color32::from_rgba_unmultiplied(0, 0, 0, 55));
    painter.circle_stroke(
        joy_pos,
        joy_r,
        Stroke::new(if joy_sel { 2.6_f32 } else { 1.8_f32 }, theme.accent),
    );
    let cap_d = (joy_r * 0.56).max(20.0);
    for (lbl, ox, oy) in [
        ("W", 0.0, -cap_d),
        ("S", 0.0, cap_d),
        ("A", -cap_d, 0.0),
        ("D", cap_d, 0.0),
    ] {
        let cap = Rect::from_center_size(egui::pos2(joy_pos.x + ox, joy_pos.y + oy), egui::vec2(26.0, 22.0));
        painter.rect_filled(cap, Rounding::same(4.0), Color32::from_rgb(0xf4, 0xf6, 0xfa));
        painter.text(cap.center(), Align2::CENTER_CENTER, lbl, FontId::proportional(11.0), Color32::from_rgb(0x16, 0x18, 0x20));
    }

    // Interactive draggable/resizable right-side camera-rotation limit box
    let zone = crate::keymap::aim_params_for_profile(profile, false).camera_zone();
    let z_tl = norm_to_pos(video_rect, zone.min_x, zone.min_y);
    let z_br = norm_to_pos(video_rect, zone.max_x, zone.max_y);
    let z_rect = Rect::from_min_max(z_tl, z_br);

    painter.rect_filled(
        z_rect,
        Rounding::same(6.0),
        Color32::from_rgba_unmultiplied(56, 189, 248, 18),
    );
    painter.rect_stroke(
        z_rect,
        Rounding::same(6.0),
        Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(56, 189, 248, 195)),
    );
    let hdr_rect = Rect::from_min_size(
        egui::pos2(z_rect.left() + 6.0, z_rect.top() + 6.0),
        egui::vec2((z_rect.width() - 12.0).clamp(110.0, 220.0), 18.0),
    );
    painter.rect_filled(
        hdr_rect,
        Rounding::same(4.0),
        Color32::from_rgba_unmultiplied(12, 24, 38, 210),
    );
    painter.text(
        egui::pos2(hdr_rect.left() + 6.0, hdr_rect.center().y),
        Align2::LEFT_CENTER,
        format!(
            "Vùng xoay cam ({:.0}%–{:.0}%)",
            zone.min_x * 100.0,
            zone.max_x * 100.0
        ),
        FontId::proportional(9.5),
        Color32::from_rgba_unmultiplied(125, 211, 252, 240),
    );

    // Drag corners to resize the right-side camera zone directly on screen
    let corner_defs = [
        ("zone_nw", egui::pos2(z_rect.left(), z_rect.top()), 0u8),
        ("zone_ne", egui::pos2(z_rect.right(), z_rect.top()), 1u8),
        ("zone_sw", egui::pos2(z_rect.left(), z_rect.bottom()), 2u8),
        ("zone_se", egui::pos2(z_rect.right(), z_rect.bottom()), 3u8),
    ];
    for (id, cpos, kind) in corner_defs {
        let resp = drag_handle(ui, id, cpos, 10.0);
        if resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let (u, v) = pos_to_norm(video_rect, p);
                match kind {
                    0 => {
                        profile.look.zone_min_x = u.clamp(0.28, profile.look.zone_max_x - 0.16);
                        profile.look.zone_min_y = v.clamp(0.02, profile.look.zone_max_y - 0.20);
                    }
                    1 => {
                        profile.look.zone_max_x = u.clamp(profile.look.zone_min_x + 0.16, 0.98);
                        profile.look.zone_min_y = v.clamp(0.02, profile.look.zone_max_y - 0.20);
                    }
                    2 => {
                        profile.look.zone_min_x = u.clamp(0.28, profile.look.zone_max_x - 0.16);
                        profile.look.zone_max_y = v.clamp(profile.look.zone_min_y + 0.20, 0.98);
                    }
                    _ => {
                        profile.look.zone_max_x = u.clamp(profile.look.zone_min_x + 0.16, 0.98);
                        profile.look.zone_max_y = v.clamp(profile.look.zone_min_y + 0.20, 0.98);
                    }
                }
                editor.selected = SelectedNode::Look;
                dirty = true;
            }
        }
        let handle_col = if resp.hovered() || resp.dragged() {
            Color32::WHITE
        } else {
            Color32::from_rgb(56, 189, 248)
        };
        painter.rect_filled(
            Rect::from_center_size(cpos, egui::vec2(9.0, 9.0)),
            Rounding::same(2.0),
            handle_col,
        );
    }

    draw_crosshair(&painter, video_rect, &profile.look.crosshair);

    // Camera Look draggable node — red ring + crisp white "Ctrl" pill + X/Y readout
    let look_pos = norm_to_pos(video_rect, profile.look.x, profile.look.y);
    let look_resp = drag_handle(ui, "editor_look", look_pos, 22.0);
    if look_resp.clicked() {
        editor.selected = SelectedNode::Look;
    }
    if look_resp.dragged() {
        if let Some(pos) = look_resp.interact_pointer_pos() {
            let (u, v) = pos_to_norm(video_rect, pos);
            profile.look.x = u;
            profile.look.y = v;
            editor.selected = SelectedNode::Look;
            dirty = true;
        }
    }
    let look_sel = editor.selected == SelectedNode::Look;
    let look_pill = Rect::from_center_size(look_pos, egui::vec2(38.0, 24.0));
    painter.circle_stroke(look_pos, 21.0, Stroke::new(if look_sel { 2.6_f32 } else { 1.8_f32 }, theme.accent));
    painter.rect_filled(look_pill, Rounding::same(12.0), Color32::from_rgb(0xf4, 0xf6, 0xfa));
    painter.rect_stroke(look_pill, Rounding::same(12.0), Stroke::new(1.5_f32, theme.accent));
    painter.text(look_pos, Align2::CENTER_CENTER, "Ctrl", FontId::proportional(10.5), Color32::from_rgb(0x16, 0x18, 0x20));
    for (txt, ox) in [
        (format!("X {:.2}", profile.look.sens_x), -48.0_f32),
        (format!("{:.2} Y", profile.look.sens_y), 48.0_f32),
    ] {
        let lbl_rect = Rect::from_center_size(egui::pos2(look_pos.x + ox, look_pos.y), egui::vec2(42.0, 16.0));
        painter.rect_filled(lbl_rect, Rounding::same(3.0), Color32::from_rgba_unmultiplied(12, 14, 20, 195));
        painter.text(lbl_rect.center(), Align2::CENTER_CENTER, txt, FontId::proportional(9.5), Color32::WHITE);
    }

    // Highlight 2D fire-button exclusion zone around `mouse_left` when fire_enabled is active
    if profile.look.fire_enabled {
        if let Some(fire_btn) = profile.buttons.iter().find(|b| b.key.eq_ignore_ascii_case("mouse_left")) {
            let fx_min = (fire_btn.x - crate::aim::FIRE_CLEAR_X).clamp(0.0, 1.0);
            let fx_max = (fire_btn.x + crate::aim::FIRE_CLEAR_X).clamp(0.0, 1.0);
            let fy_min = (fire_btn.y - crate::aim::FIRE_CLEAR_Y).clamp(0.0, 1.0);
            let fy_max = (fire_btn.y + crate::aim::FIRE_CLEAR_Y).clamp(0.0, 1.0);
            let frect = Rect::from_min_max(
                norm_to_pos(video_rect, fx_min, fy_min),
                norm_to_pos(video_rect, fx_max, fy_max),
            );
            painter.rect_filled(
                frect,
                Rounding::same(6.0),
                Color32::from_rgba_unmultiplied(249, 115, 22, 22),
            );
            painter.rect_stroke(
                frect,
                Rounding::same(6.0),
                Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(249, 115, 22, 210)),
            );
        }
    }

    // Action buttons draggable nodes — crisp solid white BlueStacks 5 pills/circles
    let mut del_idx: Option<usize> = None;
    for idx in 0..profile.buttons.len() {
        let bx = profile.buttons[idx].x;
        let by = profile.buttons[idx].y;
        let bkey = profile.buttons[idx].key.clone();
        let bpos = norm_to_pos(video_rect, bx, by);
        let lbl = short_key(&bkey);
        let w = (lbl.len() as f32 * 7.2 + 16.0).max(26.0);
        let pill = Rect::from_center_size(bpos, egui::vec2(w, 24.0));
        let resp = drag_handle(ui, &format!("editor_btn_{idx}"), bpos, (w * 0.5).max(16.0));
        if resp.clicked() {
            editor.selected = SelectedNode::Button(idx);
        }
        if resp.double_clicked() {
            editor.selected = SelectedNode::Button(idx);
            editor.waiting_rebind = true;
        }
        if resp.secondary_clicked() {
            del_idx = Some(idx);
        }
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let (u, v) = pos_to_norm(video_rect, pos);
                profile.buttons[idx].x = u;
                profile.buttons[idx].y = v;
                editor.selected = SelectedNode::Button(idx);
                dirty = true;
            }
        }
        let is_sel = editor.selected == SelectedNode::Button(idx);
        painter.rect_filled(
            pill,
            Rounding::same(12.0),
            if is_sel { theme.accent } else { Color32::from_rgb(0xf4, 0xf6, 0xfa) },
        );
        painter.rect_stroke(
            pill,
            Rounding::same(12.0),
            Stroke::new(
                if is_sel { 2.0_f32 } else { 1.0_f32 },
                if is_sel { Color32::WHITE } else { Color32::from_rgb(0x28, 0x2c, 0x38) },
            ),
        );
        painter.text(
            bpos,
            Align2::CENTER_CENTER,
            lbl,
            FontId::proportional(10.5),
            if is_sel { Color32::WHITE } else { Color32::from_rgb(0x16, 0x18, 0x20) },
        );
    }

    if let Some(i) = del_idx {
        profile.buttons.remove(i);
        editor.selected = SelectedNode::None;
        dirty = true;
    }

    dirty
}

pub fn add_default_button(profile: &mut TouchProfile) {
    profile.buttons.push(KeyButton {
        key: "g".to_string(),
        name: "Nút mới".to_string(),
        x: 0.5,
        y: 0.5,
    });
}

fn drag_handle(ui: &mut Ui, id_str: &str, center: Pos2, radius: f32) -> Response {
    let rect = Rect::from_center_size(center, egui::vec2(radius * 2.0, radius * 2.0));
    ui.interact(rect, ui.make_persistent_id(id_str), Sense::click_and_drag())
}

pub fn norm_to_pos(rect: Rect, u: f64, v: f64) -> Pos2 {
    Pos2::new(
        rect.left() + (u as f32) * rect.width(),
        rect.top() + (v as f32) * rect.height(),
    )
}

pub fn pos_to_norm(rect: Rect, pos: Pos2) -> (f64, f64) {
    let u = ((pos.x - rect.left()) / rect.width().max(1.0)) as f64;
    let v = ((pos.y - rect.top()) / rect.height().max(1.0)) as f64;
    (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

fn parse_hex_color(hex: &str, alpha: u8) -> Color32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return Color32::from_rgba_unmultiplied(r, g, b, alpha);
        }
    }
    Color32::from_rgba_unmultiplied(255, 255, 255, alpha)
}

fn draw_crosshair(
    painter: &egui::Painter,
    video_rect: Rect,
    cfg: &crate::keymap::CrosshairConfig,
) {
    if !cfg.enabled {
        return;
    }
    let alpha = ((cfg.opacity.clamp(5.0, 100.0) / 100.0) * 255.0).round() as u8;
    let col = parse_hex_color(&cfg.color, alpha);
    let c = video_rect.center();
    let arm = cfg.size.clamp(3.0, 48.0);
    let gap = (arm * 0.25).clamp(2.0, 8.0);
    let stroke = Stroke::new(1.6_f32, col);
    match cfg.style.as_str() {
        "dot" => {
            painter.circle_filled(c, (arm * 0.22).clamp(2.0, 8.0), col);
        }
        "cross_dot" => {
            painter.circle_filled(c, 2.0, col);
            painter.line_segment([egui::pos2(c.x - arm, c.y), egui::pos2(c.x - gap, c.y)], stroke);
            painter.line_segment([egui::pos2(c.x + gap, c.y), egui::pos2(c.x + arm, c.y)], stroke);
            painter.line_segment([egui::pos2(c.x, c.y - arm), egui::pos2(c.x, c.y - gap)], stroke);
            painter.line_segment([egui::pos2(c.x, c.y + gap), egui::pos2(c.x, c.y + arm)], stroke);
        }
        _ => {
            painter.line_segment([egui::pos2(c.x - arm, c.y), egui::pos2(c.x - gap, c.y)], stroke);
            painter.line_segment([egui::pos2(c.x + gap, c.y), egui::pos2(c.x + arm, c.y)], stroke);
            painter.line_segment([egui::pos2(c.x, c.y - arm), egui::pos2(c.x, c.y - gap)], stroke);
            painter.line_segment([egui::pos2(c.x, c.y + gap), egui::pos2(c.x, c.y + arm)], stroke);
        }
    }
}

fn short_key(k: &str) -> String {
    match k.to_ascii_lowercase().as_str() {
        "mouse_left" => "LMB".to_string(),
        "mouse_right" => "RMB".to_string(),
        "mouse_middle" => "MMB".to_string(),
        "mouse_x1" => "XB1".to_string(),
        "mouse_x2" => "XB2".to_string(),
        "wheel_up" => "WH↑".to_string(),
        "wheel_down" => "WH↓".to_string(),
        "backquote" => "~".to_string(),
        "enter" => "ENT".to_string(),
        "lshift" => "SHF".to_string(),
        "lctrl" => "CTL".to_string(),
        "lalt" => "ALT".to_string(),
        "space" => "SPC".to_string(),
        "tab" => "TAB".to_string(),
        "escape" => "ESC".to_string(),
        other => other.to_uppercase(),
    }
}
