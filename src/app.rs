use crate::assets::UiAssets;
use crate::audio::AudioEngine;
use crate::ffmpeg::{DecodedVideoFrame, FfmpegLibs};
use crate::ios::{list_ios_devices, IosDeviceInfo, IosEvent, IosSession};
use crate::keymap::{collect_pressed_keys, poll_win32_pressed_keys, InputMapper, TouchProfile};
use crate::paths::{RuntimePaths, DEFAULT_FREEFIRE_JSON};
use crate::qt_usb::{
    launch_winusb_driver_installer, probe_mi00_status, Mi00DriverStatus, QtDisplayMode,
};
use crate::raw_input::{HighFreqInputLoop, RawInputListener};
use crate::theme::{apply_windows_dark_titlebar, msi_toggle, RustifyTheme, ThemeId};
use crate::ui_editor::{self, EditorState, SelectedNode};
use egui::{
    Align, Align2, Color32, ColorImage, Context, FontId, Layout, Pos2, Rect, RichText, Rounding,
    Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Performance,
    Display,
    Devices,
    Controls,
    Audio,
    About,
}

pub struct HoaqMapRustApp {
    egui_ctx: Context,
    paths: RuntimePaths,
    assets: UiAssets,
    ffmpeg: Option<Arc<FfmpegLibs>>,
    ffmpeg_err: Option<String>,
    audio: AudioEngine,
    raw_input: RawInputListener,
    hf_input: HighFreqInputLoop,
    theme: RustifyTheme,
    dark_titlebar_done: bool,

    // MSI App Player chrome / overlay state
    rail_open: bool,
    menu_open: bool,
    help_open: bool,
    controls_popover_open: bool,
    settings_modal_open: bool,
    settings_tab: SettingsTab,
    compact_mode: bool,
    always_on_top: bool,
    show_fps_overlay: bool,
    fullscreen: bool,
    search_query: String,
    available_profiles: Vec<PathBuf>,
    active_profile_name: String,

    ios_devices: Vec<IosDeviceInfo>,
    output_devices: Vec<String>,
    selected_output_device: Option<String>,
    status_text: String,
    active_device_label: String,

    session: Option<IosSession>,
    video_tex: Option<TextureHandle>,
    video_size: (u32, u32),
    ios_native_screen: Option<(u32, u32)>,
    live_aspect: Option<f64>,
    qt_retina_mode: bool,
    mi00_status: Mi00DriverStatus,
    last_ios_udid: Option<String>,
    video_mbps: f32,
    decode_ms: f32,
    fps_counter: u32,
    fps_display: f32,
    fps_timer: Instant,
    ui_diag_t0: Instant,
    ui_diag_frames: u32,
    ui_upload_ms_sum: f32,

    profile_path: PathBuf,
    profile: TouchProfile,
    profile_dirty: bool,
    profile_rev: u64,
    synced_profile_rev: u64,
    synced_aspect: Option<f64>,
    synced_orientation: String,
    mapper: InputMapper,
    editor: EditorState,
    prev_lock_toggle: bool,
    prev_alt: bool,
    last_video_rect: Option<Rect>,
    clip_cached_screen: Option<(i32, i32, i32, i32)>,
}

impl HoaqMapRustApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::theme::configure_vietnamese_fonts(&cc.egui_ctx);
        let paths = RuntimePaths::discover();
        let assets = UiAssets::load(&cc.egui_ctx, &paths.assets_dir);
        let theme = RustifyTheme::from_id(ThemeId::MsiDark);
        theme.apply_to_egui(&cc.egui_ctx);

        let (ffmpeg, ffmpeg_err) = match FfmpegLibs::load(&paths.ffmpeg_dir) {
            Ok(libs) => (Some(libs), None),
            Err(e) => (None, Some(e)),
        };

        let available_profiles = scan_profiles(&paths.profiles_dir);
        let profile_path = paths.profiles_dir.join("freefire.json");
        let active_profile_name = profile_display_name(&profile_path);
        let profile = TouchProfile::load(&profile_path)
            .unwrap_or_else(|_| serde_json::from_str(DEFAULT_FREEFIRE_JSON).unwrap());
        let mapper = InputMapper::new(&profile);

        let raw_input = RawInputListener::start();
        let hf_input = HighFreqInputLoop::start(raw_input.accumulator(), profile.clone());

        let ios_devices = list_ios_devices(&paths);
        let output_devices = AudioEngine::list_output_devices();
        let mi00_status = probe_mi00_status();
        let initial_status = match &mi00_status {
            Mi00DriverStatus::NeedsWinUsb(svc) => format!(
                "MI_00 iPhone đang dùng '{svc}' — mở Driver WinUSB để chiếu QuickTime USB gốc."
            ),
            _ => "Sẵn sàng — cắm iPhone qua USB để chiếu QuickTime 60fps.".to_string(),
        };
        let auto_ios_udid = if !std::env::args().any(|a| a == "--no-autoconnect")
            && ios_devices.len() == 1
        {
            Some(ios_devices[0].serial.clone())
        } else {
            None
        };

        let mut app = Self {
            egui_ctx: cc.egui_ctx.clone(),
            paths,
            assets,
            ffmpeg,
            ffmpeg_err,
            audio: AudioEngine::new(),
            raw_input,
            hf_input,
            theme,
            dark_titlebar_done: false,
            rail_open: true,
            menu_open: false,
            help_open: false,
            controls_popover_open: false,
            settings_modal_open: false,
            settings_tab: SettingsTab::Performance,
            compact_mode: false,
            always_on_top: false,
            show_fps_overlay: true,
            fullscreen: false,
            search_query: String::new(),
            available_profiles,
            active_profile_name,
            ios_devices,
            output_devices,
            selected_output_device: None,
            status_text: initial_status,
            active_device_label: "Chưa kết nối".to_string(),
            session: None,
            video_tex: None,
            video_size: (0, 0),
            ios_native_screen: None,
            live_aspect: None,
            qt_retina_mode: false,
            mi00_status,
            last_ios_udid: None,
            video_mbps: 0.0,
            decode_ms: 0.0,
            fps_counter: 0,
            fps_display: 0.0,
            fps_timer: Instant::now(),
            ui_diag_t0: Instant::now(),
            ui_diag_frames: 0,
            ui_upload_ms_sum: 0.0,
            profile_path,
            profile,
            profile_dirty: false,
            profile_rev: 0,
            synced_profile_rev: u64::MAX,
            synced_aspect: None,
            synced_orientation: String::new(),
            mapper,
            editor: EditorState::default(),
            prev_lock_toggle: false,
            prev_alt: false,
            last_video_rect: None,
            clip_cached_screen: None,
        };
        if let Some(udid) = auto_ios_udid {
            if app.mi00_status == Mi00DriverStatus::Ready {
                app.connect_ios(Some(udid));
            }
        }
        app
    }

    fn effective_profile_for_input(&self) -> TouchProfile {
        let mut p = self.profile.clone();
        if let Some(a) = self.live_aspect {
            if a.is_finite() && (0.5..=4.0).contains(&a) {
                p.aspect = a;
            }
        }
        p
    }

    fn mark_profile_dirty(&mut self) {
        self.profile_dirty = true;
        self.profile_rev = self.profile_rev.wrapping_add(1);
    }

    fn sync_hf_input(&mut self) {
        let active = self.session.is_some()
            && !self.editor.active
            && !self.settings_modal_open
            && !self.controls_popover_open
            && !self.menu_open
            && !self.help_open;
        let controls_enabled = self.editor.controls_enabled;
        let need_profile = self.synced_profile_rev != self.profile_rev
            || self.synced_aspect != self.live_aspect
            || self.synced_orientation != self.profile.orientation;
        let new_profile = if need_profile {
            Some(Arc::new(self.effective_profile_for_input()))
        } else {
            None
        };
        if let Ok(mut st) = self.hf_input.shared().try_lock() {
            if let Some(p) = new_profile {
                st.profile = p;
                self.synced_profile_rev = self.profile_rev;
                self.synced_aspect = self.live_aspect;
                self.synced_orientation = self.profile.orientation.clone();
            }
            st.controls_enabled = controls_enabled;
            st.active = active;
        }
    }

    fn apply_lock_state(&mut self, locked: bool, reset_center: bool, ppp: f32) {
        self.mapper.set_locked(locked, &self.profile);
        self.raw_input.accumulator().clear();
        if let Ok(mut st) = self.hf_input.shared().lock() {
            st.mapper.set_locked(locked, &self.profile);
            st.force_push();
        }
        if locked {
            if let Some(vr) = self.last_video_rect {
                if reset_center {
                    center_cursor_in_video(vr, ppp);
                }
                self.update_clip_cursor(Some((vr, ppp)));
            }
        } else {
            self.update_clip_cursor(None);
            if reset_center {
                if let Some(vr) = self.last_video_rect {
                    center_cursor_in_video(vr, ppp);
                }
            }
        }
    }

    fn update_clip_cursor(&mut self, target: Option<(Rect, f32)>) {
        match target {
            Some((vr, ppp)) => {
                let want = compute_screen_clip_rect(vr, ppp);
                if let Some(rc) = want {
                    let applied = enforce_screen_clip_rect(rc, vr, ppp);
                    if applied {
                        self.clip_cached_screen = Some(rc);
                    }
                }
            }
            None => {
                if self.clip_cached_screen.is_some() {
                    release_cursor_clip();
                    self.clip_cached_screen = None;
                }
            }
        }
    }

    fn refresh_profiles(&mut self) {
        self.available_profiles = scan_profiles(&self.paths.profiles_dir);
    }

    fn load_profile(&mut self, path: PathBuf) {
        match TouchProfile::load(&path) {
            Ok(p) => {
                self.profile_path = path.clone();
                self.active_profile_name = profile_display_name(&path);
                self.profile = p;
                self.profile_dirty = false;
                self.profile_rev = self.profile_rev.wrapping_add(1);
                self.mapper.release_all(&self.profile);
                self.editor.selected = SelectedNode::None;
                release_cursor_clip();
                self.clip_cached_screen = None;
                let eff = Arc::new(self.effective_profile_for_input());
                if let Ok(mut st) = self.hf_input.shared().lock() {
                    st.mapper.release_all(&self.profile);
                    st.profile = eff;
                    self.synced_profile_rev = self.profile_rev;
                    self.synced_aspect = self.live_aspect;
                    self.synced_orientation = self.profile.orientation.clone();
                    st.force_push();
                }
                self.sync_hf_input();
                self.status_text = format!("Đã nạp cấu hình: {}", self.active_profile_name);
            }
            Err(e) => {
                self.status_text = format!("Lỗi nạp profile: {e}");
            }
        }
    }

    fn save_active_profile(&mut self) {
        match self.profile.save(&self.profile_path) {
            Ok(()) => {
                self.profile_dirty = false;
                self.sync_hf_input();
                self.status_text = format!("Đã lưu cấu hình: {}", self.active_profile_name);
            }
            Err(e) => {
                self.status_text = format!("Lỗi lưu profile: {e}");
            }
        }
    }

    fn refresh_devices(&mut self) {
        self.ios_devices = list_ios_devices(&self.paths);
        self.output_devices = AudioEngine::list_output_devices();
        self.mi00_status = probe_mi00_status();
        self.refresh_profiles();
        self.status_text = format!("Đã quét: {} iPhone USB", self.ios_devices.len());
    }

    fn install_winusb_driver(&mut self) {
        match launch_winusb_driver_installer(&self.paths.app_dir) {
            Ok(()) => {
                self.status_text =
                    "Đã mở trình cài WinUSB (admin) — hoàn tất rồi bấm Quét lại.".to_string();
            }
            Err(e) => self.status_text = e,
        }
    }

    fn connect_ios(&mut self, udid: Option<String>) {
        self.last_ios_udid = udid.clone();
        self.disconnect();
        let Some(ref libs) = self.ffmpeg else {
            self.status_text = format!(
                "Lỗi FFmpeg: {}",
                self.ffmpeg_err.as_deref().unwrap_or("Chưa nạp được DLL")
            );
            return;
        };
        let audio_push = self.audio.push_fn();
        let ctx_c = self.egui_ctx.clone();
        let repaint_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            ctx_c.request_repaint();
        });
        let qt_mode = if self.qt_retina_mode {
            QtDisplayMode::RETINA
        } else {
            QtDisplayMode::FULL_HD
        };
        match IosSession::start(
            &self.paths,
            Arc::clone(libs),
            udid.clone(),
            audio_push,
            repaint_cb,
            qt_mode,
        ) {
            Ok(sess) => {
                self.active_device_label = format!(
                    "iPhone {}",
                    udid.as_deref()
                        .unwrap_or("USB")
                        .chars()
                        .take(8)
                        .collect::<String>()
                );
                self.status_text = "Đang kết nối iPhone (QuickTime USB gốc)...".to_string();
                let sender = sess.touch_sender();
                if let Ok(mut st) = self.hf_input.shared().lock() {
                    st.touch_tx = Some(sender);
                }
                self.session = Some(sess);
                self.sync_hf_input();
            }
            Err(e) => self.status_text = format!("Lỗi iOS: {e}"),
        }
    }

    fn disconnect(&mut self) {
        release_cursor_clip();
        self.clip_cached_screen = None;
        self.mapper.release_all(&self.profile);
        if let Ok(mut st) = self.hf_input.shared().lock() {
            st.mapper.release_all(&self.profile);
            st.unlocked_pointer = None;
            st.last_sent.clear();
            st.active = false;
            st.touch_tx = None;
        }
        self.session = None;
        self.active_device_label = "Chưa kết nối".to_string();
        self.video_tex = None;
        self.video_size = (0, 0);
        self.ios_native_screen = None;
        self.live_aspect = None;
        self.video_mbps = 0.0;
        self.decode_ms = 0.0;
        self.fps_display = 0.0;
        self.ui_diag_t0 = Instant::now();
        self.ui_diag_frames = 0;
        self.ui_upload_ms_sum = 0.0;
        self.status_text = "Đã ngắt kết nối".to_string();
    }

    fn upload_frame(&mut self, ctx: &Context, frame: DecodedVideoFrame) {
        self.decode_ms = self.decode_ms * 0.75 + frame.decode_ms * 0.25;
        let img = ColorImage {
            size: [frame.width as usize, frame.height as usize],
            pixels: frame.pixels,
        };
        self.video_size = (frame.width, frame.height);
        if frame.width > 0 && frame.height > 0 {
            let max_d = frame.width.max(frame.height) as f64;
            let min_d = frame.width.min(frame.height).max(1) as f64;
            self.live_aspect = Some(max_d / min_d);
        }
        let t_up = Instant::now();
        if let Some(ref mut tex) = self.video_tex {
            tex.set(img, TextureOptions::LINEAR);
        } else {
            self.video_tex = Some(ctx.load_texture("phone_video", img, TextureOptions::LINEAR));
        }
        self.ui_upload_ms_sum += t_up.elapsed().as_secs_f32() * 1000.0;
        self.ui_diag_frames += 1;
        let diag_elapsed = self.ui_diag_t0.elapsed().as_secs_f32();
        if diag_elapsed >= 5.0 {
            let avg_up = self.ui_upload_ms_sum / self.ui_diag_frames.max(1) as f32;
            let ui_fps = self.ui_diag_frames as f32 / diag_elapsed;
            eprintln!(
                "[app] ui_fps={:.1} dec_ms={:.1} upload_ms={:.2} video={}x{}",
                ui_fps, self.decode_ms, avg_up, self.video_size.0, self.video_size.1
            );
            self.ui_diag_t0 = Instant::now();
            self.ui_diag_frames = 0;
            self.ui_upload_ms_sum = 0.0;
        }
        self.fps_counter += 1;
        let elapsed = self.fps_timer.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.fps_display = self.fps_counter as f32 / elapsed;
            self.fps_counter = 0;
            self.fps_timer = Instant::now();
        }
    }

    fn pump_events(&mut self, ctx: &Context) {
        let mut latest_frame: Option<DecodedVideoFrame> = None;
        let mut disconnected: Option<String> = None;

        if let Some(ref mut sess) = self.session {
            while let Ok(ev) = sess.event_rx.try_recv() {
                match ev {
                    IosEvent::Status {
                        state,
                        detail,
                        orientation,
                        screen_w,
                        screen_h,
                        mbps,
                        qt_usb: _,
                    } => {
                        if !detail.is_empty() {
                            self.status_text = detail;
                        }
                        if let Some(m) = mbps {
                            self.video_mbps = m;
                        }
                        if let (Some(w), Some(h)) = (screen_w, screen_h) {
                            if w > 0 && h > 0 {
                                self.ios_native_screen = Some((w, h));
                                let max_d = w.max(h) as f64;
                                let min_d = w.min(h).max(1) as f64;
                                self.live_aspect = Some(max_d / min_d);
                            }
                        }
                        if let Some(ori) = orientation {
                            if matches!(state.as_str(), "connecting" | "ok" | "orientation") {
                                self.profile.orientation = ori;
                            }
                        }
                    }
                    // Always keep only the newest frame (zero display queue lag!)
                    IosEvent::VideoFrame(f) => latest_frame = Some(f),
                    IosEvent::Disconnected(msg) => {
                        disconnected = Some(msg);
                        break;
                    }
                }
            }
            if let Some(f) = sess.latest_frame.take() {
                latest_frame = Some(f);
            }
        }

        if let Some(f) = latest_frame {
            self.upload_frame(ctx, f);
        }
        if let Some(reason) = disconnected {
            self.mi00_status = probe_mi00_status();
            self.disconnect();
            self.status_text = reason;
            ctx.request_repaint();
        }
    }

    fn toggle_editor(&mut self, ppp: f32) {
        self.editor.active = !self.editor.active;
        if self.editor.active {
            self.controls_popover_open = false;
            self.settings_modal_open = false;
            self.menu_open = false;
            self.apply_lock_state(false, true, ppp);
        } else {
            self.profile_rev = self.profile_rev.wrapping_add(1);
        }
        self.sync_hf_input();
    }

    fn toggle_mouse_lock(&mut self, ppp: f32) {
        if self.session.is_none() || self.editor.active {
            return;
        }
        let next = !self.mapper.locked;
        // Always center cursor on lock AND unlock like BlueStacks 5 to cleanly reset!
        self.apply_lock_state(next, true, ppp);
        self.sync_hf_input();
    }

    fn process_hotkeys_and_input(&mut self, ctx: &Context) {
        let ppp = ctx.pixels_per_point();
        let focused = ctx.input(|i| i.focused);
        if !focused && self.mapper.locked {
            self.apply_lock_state(false, false, ppp);
        }

        let typing = ctx.wants_keyboard_input();
        let (f12, f11, f4, f8, f1_egui, esc) = ctx.input(|i| {
            (
                i.key_pressed(egui::Key::F12),
                i.key_pressed(egui::Key::F11),
                i.key_pressed(egui::Key::F4),
                i.key_pressed(egui::Key::F8),
                i.key_pressed(egui::Key::F1),
                i.key_pressed(egui::Key::Escape),
            )
        });

        let keys = collect_pressed_keys(ctx);
        let scroll_y = if focused && !typing {
            ctx.input(|i| i.raw_scroll_delta.y)
        } else {
            0.0
        };
        let win32_keys = if focused && !typing {
            poll_win32_pressed_keys()
        } else {
            std::collections::HashSet::new()
        };
        let toggle_key_lc = self.profile.toggle_key.to_lowercase();
        let suspend_key_lc = self.profile.look.suspend_key.to_lowercase();
        let lock_toggle = f1_egui
            || keys.contains("f1")
            || win32_keys.contains("f1")
            || (!toggle_key_lc.is_empty()
                && (keys.contains(&toggle_key_lc) || win32_keys.contains(&toggle_key_lc)));
        let alt = keys.contains("lalt")
            || win32_keys.contains("lalt")
            || (!suspend_key_lc.is_empty()
                && (keys.contains(&suspend_key_lc) || win32_keys.contains(&suspend_key_lc)));

        if f12 {
            self.toggle_editor(ppp);
        }
        if f11 {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        if f4 {
            if let Some(ref s) = self.session {
                s.force_idr();
            }
        }
        if f8 {
            self.cycle_orientation();
        }
        if esc {
            if self.settings_modal_open {
                self.settings_modal_open = false;
            } else if self.controls_popover_open {
                self.controls_popover_open = false;
            } else if self.menu_open {
                self.menu_open = false;
            } else if self.help_open {
                self.help_open = false;
            } else if self.mapper.locked {
                self.apply_lock_state(false, true, ppp);
            }
        }

        let modal_blocking = self.settings_modal_open || self.editor.active;
        if focused
            && !typing
            && lock_toggle
            && !self.prev_lock_toggle
            && !modal_blocking
            && self.editor.controls_enabled
            && self.session.is_some()
        {
            self.toggle_mouse_lock(ppp);
        }
        self.prev_lock_toggle = lock_toggle;

        if self.mapper.locked && alt != self.prev_alt {
            self.mapper.set_peek(alt, &self.profile);
            self.raw_input.accumulator().clear();
            if let Ok(mut st) = self.hf_input.shared().lock() {
                st.mapper.set_peek(alt, &self.profile);
                st.force_push();
            }
            if alt {
                self.update_clip_cursor(None);
                if let Some(vr) = self.last_video_rect {
                    center_cursor_in_video(vr, ppp);
                }
            } else if let Some(vr) = self.last_video_rect {
                center_cursor_in_video(vr, ppp);
                self.clip_cached_screen = None;
                self.update_clip_cursor(Some((vr, ppp)));
            }
        }
        self.prev_alt = alt;

        let active_now = !modal_blocking
            && self.session.is_some()
            && focused
            && !typing
            && !self.controls_popover_open
            && !self.menu_open
            && !self.help_open;

        if !active_now {
            self.update_clip_cursor(None);
            ctx.set_cursor_icon(egui::CursorIcon::Default);
            if let Ok(mut st) = self.hf_input.shared().try_lock() {
                st.active = false;
                st.focused = focused;
                st.unlocked_pointer = None;
            }
            return;
        }

        // Cached ClipCursor trap: only invokes Win32 ClipCursor when state or video bounds change
        if self.mapper.locked && !self.mapper.peek && self.editor.controls_enabled {
            ctx.set_cursor_icon(egui::CursorIcon::None);
            if let Some(vr) = self.last_video_rect {
                self.update_clip_cursor(Some((vr, ppp)));
            }
        } else {
            self.update_clip_cursor(None);
            ctx.set_cursor_icon(egui::CursorIcon::Default);
        }

        // Feed unlocked pointer + scroll ticks to the SINGLE authoritative input thread
        let unlocked_down = if !self.mapper.locked || self.mapper.peek || !self.editor.controls_enabled {
            if let Some(vr) = self.last_video_rect {
                ctx.input(|i| {
                    if !i.pointer.button_down(egui::PointerButton::Primary) {
                        return None;
                    }
                    let pos = i.pointer.interact_pos()?;
                    if !vr.contains(pos) {
                        return None;
                    }
                    Some(ui_editor::pos_to_norm(vr, pos))
                })
            } else {
                None
            }
        } else {
            None
        };

        let need_profile = self.synced_profile_rev != self.profile_rev
            || self.synced_aspect != self.live_aspect
            || self.synced_orientation != self.profile.orientation;
        let new_profile = if need_profile {
            Some(Arc::new(self.effective_profile_for_input()))
        } else {
            None
        };
        if let Ok(mut st) = self.hf_input.shared().try_lock() {
            if let Some(p) = new_profile {
                st.profile = p;
                self.synced_profile_rev = self.profile_rev;
                self.synced_aspect = self.live_aspect;
                self.synced_orientation = self.profile.orientation.clone();
            }
            st.active = true;
            st.focused = focused;
            st.controls_enabled = self.editor.controls_enabled;
            st.unlocked_pointer = unlocked_down;
            if scroll_y > 0.5 {
                st.trigger_scroll_key("wheel_up");
            } else if scroll_y < -0.5 {
                st.trigger_scroll_key("wheel_down");
            }
        }
    }

    fn cycle_orientation(&mut self) {
        self.profile.orientation = match self.profile.orientation.as_str() {
            "portrait" => "landscape-a",
            "landscape-a" => "portrait-u",
            "portrait-u" => "landscape-b",
            _ => "portrait",
        }
        .to_string();
        self.profile_dirty = true;
        self.sync_hf_input();
    }

    fn mode_label(&self) -> &'static str {
        if self.session.is_some() {
            "QuickTime USB"
        } else if self.mi00_status == Mi00DriverStatus::Ready {
            "iOS Ready"
        } else {
            "WinUSB"
        }
    }

    // ─── TOP SLIM CHROME BAR (38 px) ───────────────────────────────────────────
    fn draw_header(&mut self, ctx: &Context) {
        let t = self.theme;
        let chrome_bg = if t.id == ThemeId::MsiDark {
            Color32::from_rgb(0x13, 0x16, 0x1e)
        } else {
            t.surface_bg
        };
        let border_col = Color32::from_rgb(0x2f, 0x34, 0x42);

        egui::TopBottomPanel::top("hmr_top_bar")
            .exact_height(38.0)
            .frame(
                egui::Frame::none()
                    .fill(chrome_bg)
                    .inner_margin(egui::Margin::symmetric(10.0, 0.0)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [rect.left_bottom(), rect.right_bottom()],
                    Stroke::new(1.0_f32, border_col),
                );

                ui.horizontal_centered(|ui| {
                    // Brand logo loaded from `assets/logo/logo.png`
                    let (logo_rect, _) =
                        ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::hover());
                    self.assets
                        .paint_icon(ui.painter(), "logo/logo", logo_rect, Color32::WHITE);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = -2.0;
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new("HoaqMapRust")
                                .size(12.5)
                                .strong()
                                .color(t.text),
                        );
                        ui.label(RichText::new(self.mode_label()).size(9.0).color(t.faint));
                    });

                    ui.add_space(14.0);
                    if icon_asset_btn(
                        ui,
                        &self.assets,
                        "icons/home",
                        "Trang chủ iOS",
                        self.session.is_none(),
                        &t,
                        Vec2::new(28.0, 26.0),
                        15.0,
                    )
                    .clicked()
                    {
                        if self.session.is_some() {
                            self.disconnect();
                        }
                        self.editor.active = false;
                        self.controls_popover_open = false;
                        self.settings_modal_open = false;
                    }
                    if icon_asset_btn(
                        ui,
                        &self.assets,
                        "icons/devices",
                        "Quét lại thiết bị iOS",
                        false,
                        &t,
                        Vec2::new(28.0, 26.0),
                        15.0,
                    )
                    .clicked()
                    {
                        self.refresh_devices();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let rail_icon = if self.rail_open {
                            "icons/chevron_right"
                        } else {
                            "icons/chevron_left"
                        };
                        if icon_asset_btn(
                            ui,
                            &self.assets,
                            rail_icon,
                            "Ẩn/hiện thanh công cụ",
                            false,
                            &t,
                            Vec2::new(28.0, 26.0),
                            14.0,
                        )
                        .clicked()
                        {
                            self.rail_open = !self.rail_open;
                        }
                        if icon_asset_btn(
                            ui,
                            &self.assets,
                            "icons/menu",
                            "Menu",
                            self.menu_open,
                            &t,
                            Vec2::new(28.0, 26.0),
                            15.0,
                        )
                        .clicked()
                        {
                            self.menu_open = !self.menu_open;
                            self.help_open = false;
                            self.controls_popover_open = false;
                        }
                        if icon_asset_btn(
                            ui,
                            &self.assets,
                            "icons/help",
                            "Phím tắt",
                            self.help_open,
                            &t,
                            Vec2::new(28.0, 26.0),
                            15.0,
                        )
                        .clicked()
                        {
                            self.help_open = !self.help_open;
                            self.menu_open = false;
                            self.controls_popover_open = false;
                        }

                        // Live center telemetry pill: resolution, FPS, Mbps, decode latency ms, input Hz
                        let avail_w = ui.available_width();
                        if avail_w > 240.0 {
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                let center_text = if self.editor.active {
                                    "Phím và chuột".to_string()
                                } else if self.video_size.0 > 0 {
                                    let hz = self.hf_input.measured_hz();
                                    format!(
                                        "{}  |  {}×{}  |  {:.0} fps  |  {:.1} Mbps  |  {:.1} ms  |  {} Hz",
                                        self.active_device_label,
                                        self.video_size.0,
                                        self.video_size.1,
                                        self.fps_display,
                                        self.video_mbps,
                                        self.decode_ms,
                                        hz
                                    )
                                } else {
                                    String::new()
                                };
                                if !center_text.is_empty() {
                                    let est_w = (center_text.len() as f32 * 6.0 + 28.0)
                                        .min(avail_w - 16.0);
                                    let pad = ((avail_w - est_w) * 0.5).max(0.0);
                                    ui.add_space(pad);
                                    let is_ed = self.editor.active;
                                    egui::Frame::none()
                                        .fill(if is_ed {
                                            Color32::from_rgb(0x28, 0x2c, 0x38)
                                        } else {
                                            Color32::from_rgb(0x1b, 0x1e, 0x27)
                                        })
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            if is_ed { t.accent } else { border_col },
                                        ))
                                        .rounding(Rounding::same(if is_ed { 4.0 } else { 12.0 }))
                                        .inner_margin(egui::Margin::symmetric(12.0, 3.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(center_text).size(11.0).color(
                                                    if is_ed { t.text } else { t.muted },
                                                ),
                                            );
                                        });
                                }
                            });
                        }
                    });
                });
            });
    }

    // ─── ULTRA-SLIM RIGHT ICON RAIL (40 px — 100% PNG icons from assets/) ───────
    fn draw_right_rail(&mut self, ctx: &Context) {
        if !self.rail_open {
            return;
        }
        let t = self.theme;
        let rail_bg = Color32::from_rgb(0x13, 0x16, 0x1e);
        let border_col = Color32::from_rgb(0x2f, 0x34, 0x42);

        egui::SidePanel::right("hmr_right_rail")
            .exact_width(40.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(rail_bg)
                    .inner_margin(egui::Margin::symmetric(4.0, 6.0)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [rect.left_top(), rect.left_bottom()],
                    Stroke::new(1.0_f32, border_col),
                );

                let muted_now = self.audio.is_muted();
                let top_icons: &[(&str, &str, u8, bool)] = &[
                    ("icons/fullscreen", "Toàn màn hình (F11)", 1, self.fullscreen),
                    (
                        if muted_now { "icons/mute" } else { "icons/volume" },
                        if muted_now { "Bật âm thanh" } else { "Tắt âm thanh" },
                        2,
                        muted_now,
                    ),
                    ("icons/aim_lock", "Khóa chuột bắn (F1 / LCtrl)", 3, self.mapper.locked),
                    ("icons/keyboard", "Kiểm soát trò chơi", 4, self.controls_popover_open),
                    ("icons/edit", "Trình chỉnh sửa điều khiển (F12)", 5, self.editor.active),
                    ("icons/refresh", "Làm mới khung hình (F4)", 6, false),
                    ("icons/rotate", "Xoay cảm ứng (F8)", 7, false),
                    ("icons/plus", "Tăng âm lượng", 8, false),
                    ("icons/minus", "Giảm âm lượng", 9, false),
                ];

                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for &(icon_key, tip, id, active) in top_icons {
                        if icon_asset_btn(
                            ui,
                            &self.assets,
                            icon_key,
                            tip,
                            active,
                            &t,
                            Vec2::new(30.0, 30.0),
                            17.0,
                        )
                        .clicked()
                        {
                            match id {
                                1 => {
                                    self.fullscreen = !self.fullscreen;
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                        self.fullscreen,
                                    ));
                                }
                                2 => self.audio.set_muted(!muted_now),
                                3 => self.toggle_mouse_lock(ctx.pixels_per_point()),
                                4 => {
                                    self.controls_popover_open = !self.controls_popover_open;
                                    self.menu_open = false;
                                    self.help_open = false;
                                }
                                5 => self.toggle_editor(ctx.pixels_per_point()),
                                6 => {
                                    if let Some(ref s) = self.session {
                                        s.force_idr();
                                    }
                                }
                                7 => {
                                    self.cycle_orientation();
                                    if let Some(ref s) = self.session {
                                        s.rotate("left");
                                    }
                                }
                                8 => {
                                    if let Some(ref s) = self.session {
                                        s.send_hw_button(0x0C, 0xE9);
                                    } else {
                                        let v = (self.audio.volume() + 0.1).min(1.5);
                                        self.audio.set_volume(v);
                                    }
                                }
                                9 => {
                                    if let Some(ref s) = self.session {
                                        s.send_hw_button(0x0C, 0xEA);
                                    } else {
                                        let v = (self.audio.volume() - 0.1).max(0.0);
                                        self.audio.set_volume(v);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }

                    let bottom_block_h = 2.0 * 34.0 + 8.0;
                    let remain = ui.available_height() - bottom_block_h;
                    if remain > 6.0 {
                        ui.add_space(remain);
                    }

                    if icon_asset_btn(
                        ui,
                        &self.assets,
                        "icons/settings",
                        "Cài đặt",
                        self.settings_modal_open,
                        &t,
                        Vec2::new(30.0, 30.0),
                        17.0,
                    )
                    .clicked()
                    {
                        self.settings_modal_open = !self.settings_modal_open;
                        if self.settings_modal_open && self.mapper.locked {
                            self.apply_lock_state(false, false, ctx.pixels_per_point());
                        }
                        self.controls_popover_open = false;
                        self.menu_open = false;
                        self.help_open = false;
                        self.sync_hf_input();
                    }
                    if icon_asset_btn(
                        ui,
                        &self.assets,
                        "icons/home",
                        "Nút Home iPhone",
                        false,
                        &t,
                        Vec2::new(30.0, 30.0),
                        17.0,
                    )
                    .clicked()
                    {
                        if let Some(ref s) = self.session {
                            s.send_hw_button(0x0C, 0x40);
                        }
                    }
                });
            });
    }

    // ─── F12 EDITOR RIGHT PANEL (262 px) ───────────────────────────────────────
    fn draw_editor_panel(&mut self, ctx: &Context) {
        if !self.editor.active {
            return;
        }
        let t = self.theme;
        let panel_bg = Color32::from_rgb(0x13, 0x16, 0x1e);
        let tile_bg = Color32::from_rgb(0x1c, 0x20, 0x2a);
        let border_col = Color32::from_rgb(0x2f, 0x34, 0x42);

        egui::SidePanel::right("hmr_editor_panel")
            .exact_width(262.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(panel_bg)
                    .inner_margin(egui::Margin::same(12.0)),
            )
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [rect.left_top(), rect.left_bottom()],
                    Stroke::new(1.0_f32, border_col),
                );

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Trình chỉnh sửa điều khiển")
                            .size(13.0)
                            .strong()
                            .color(t.text),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_asset_btn(
                            ui,
                            &self.assets,
                            "icons/close",
                            "Đóng",
                            false,
                            &t,
                            Vec2::new(24.0, 24.0),
                            13.0,
                        )
                        .clicked()
                        {
                            self.editor.active = false;
                            self.sync_hf_input();
                        }
                    });
                });
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Kế hoạch kiểm soát").size(11.0).color(t.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let save_lbl = if self.profile_dirty { "Lưu*" } else { "Lưu" };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(save_lbl).size(10.5).color(t.ink))
                                    .fill(t.accent)
                                    .rounding(Rounding::same(4.0)),
                            )
                            .clicked()
                        {
                            self.save_active_profile();
                        }
                        if icon_asset_btn(
                            ui,
                            &self.assets,
                            "icons/reset",
                            "Tải lại",
                            false,
                            &t,
                            Vec2::new(24.0, 22.0),
                            13.0,
                        )
                        .clicked()
                        {
                            let p = self.profile_path.clone();
                            self.load_profile(p);
                        }
                    });
                });
                ui.add_space(4.0);
                let mut pick_profile: Option<PathBuf> = None;
                egui::ComboBox::from_id_salt("editor_profile_combo")
                    .width(ui.available_width())
                    .selected_text(&self.active_profile_name)
                    .show_ui(ui, |ui| {
                        for p in &self.available_profiles {
                            let label = profile_display_name(p);
                            if ui.selectable_label(p == &self.profile_path, label).clicked() {
                                pick_profile = Some(p.clone());
                            }
                        }
                    });
                if let Some(p) = pick_profile {
                    self.load_profile(p);
                }

                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(Color32::from_rgb(0x18, 0x1b, 0x24))
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .rounding(Rounding::same(4.0))
                    .inner_margin(egui::Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(
                                "Kéo thả nút trên màn hình. Double-click đổi phím, chuột phải để xóa.",
                            )
                            .size(10.5)
                            .color(t.muted),
                        );
                    });

                ui.add_space(10.0);
                let tile_w = ((ui.available_width() - 12.0) / 3.0).max(66.0);
                let tile_h = 68.0;
                let mut action: Option<u8> = None;
                egui::Grid::new("editor_action_grid")
                    .spacing(Vec2::new(6.0, 6.0))
                    .show(ui, |ui| {
                        if editor_tile_png(ui, &self.assets, "icons/tap", "Nhấn vào\nchỗ", tile_w, tile_h, tile_bg, border_col, t.accent, t.text).clicked() {
                            action = Some(0);
                        }
                        if editor_tile_png(ui, &self.assets, "icons/dpad", "D-pad\nWASD", tile_w, tile_h, tile_bg, border_col, t.accent, t.text).clicked() {
                            action = Some(1);
                        }
                        if editor_tile_png(ui, &self.assets, "icons/aim_lock", "Nhắm, xoay\n& bắn", tile_w, tile_h, tile_bg, border_col, t.accent, t.text).clicked() {
                            action = Some(2);
                        }
                        ui.end_row();
                        if editor_tile_png(ui, &self.assets, "icons/rotate", "Xoay màn\nhình", tile_w, tile_h, tile_bg, border_col, t.accent, t.text).clicked() {
                            action = Some(3);
                        }
                        if editor_tile_png(ui, &self.assets, "icons/reset", "Đặt lại\ncấu hình", tile_w, tile_h, tile_bg, border_col, t.accent, t.text).clicked() {
                            action = Some(4);
                        }
                        if editor_tile_png(ui, &self.assets, "icons/save", "Lưu thay\nđổi", tile_w, tile_h, tile_bg, border_col, t.accent, t.text).clicked() {
                            action = Some(5);
                        }
                        ui.end_row();
                    });
                match action {
                    Some(0) => {
                        ui_editor::add_default_button(&mut self.profile);
                        self.editor.selected =
                            SelectedNode::Button(self.profile.buttons.len() - 1);
                        self.profile_dirty = true;
                    }
                    Some(1) => self.editor.selected = SelectedNode::Joystick,
                    Some(2) => self.editor.selected = SelectedNode::Look,
                    Some(3) => self.cycle_orientation(),
                    Some(4) => {
                        let p = self.profile_path.clone();
                        self.load_profile(p);
                    }
                    Some(5) => self.save_active_profile(),
                    _ => {}
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                egui::ScrollArea::vertical().show(ui, |ui| match self.editor.selected {
                    SelectedNode::Button(idx) if idx < self.profile.buttons.len() => {
                        let mut remove_it = false;
                        ui.label(RichText::new("Thuộc tính nút").size(11.5).strong().color(t.text));
                        ui.add_space(4.0);
                        let b = &mut self.profile.buttons[idx];
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Tên:").size(11.0).color(t.muted));
                            if ui.text_edit_singleline(&mut b.name).changed() {
                                self.profile_dirty = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Phím: {}", b.key.to_uppercase())).size(11.5).strong().color(t.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let rebind_txt = if self.editor.waiting_rebind {
                                    "Bấm phím..."
                                } else {
                                    "Đổi phím"
                                };
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(rebind_txt).size(10.5).color(t.text))
                                            .fill(if self.editor.waiting_rebind { t.accent } else { tile_bg })
                                            .rounding(Rounding::same(4.0)),
                                    )
                                    .clicked()
                                {
                                    self.editor.waiting_rebind = true;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("X:").size(11.0).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut b.x).speed(0.002).range(0.0..=1.0).fixed_decimals(3)).changed() {
                                self.profile_dirty = true;
                            }
                            ui.add_space(8.0);
                            ui.label(RichText::new("Y:").size(11.0).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut b.y).speed(0.002).range(0.0..=1.0).fixed_decimals(3)).changed() {
                                self.profile_dirty = true;
                            }
                        });
                        ui.add_space(8.0);
                        if ui
                            .add_sized(
                                Vec2::new(ui.available_width(), 28.0),
                                egui::Button::new(RichText::new("Xóa nút này").size(11.5).color(t.accent))
                                    .fill(Color32::from_rgb(0x28, 0x16, 0x1c))
                                    .stroke(Stroke::new(1.0_f32, t.accent))
                                    .rounding(Rounding::same(4.0)),
                            )
                            .clicked()
                        {
                            remove_it = true;
                        }
                        if remove_it {
                            self.profile.buttons.remove(idx);
                            self.editor.selected = SelectedNode::None;
                            self.profile_dirty = true;
                        }
                    }
                    SelectedNode::Joystick => {
                        ui.label(RichText::new("D-pad (WASD)").size(11.5).strong().color(t.text));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("X:").size(11.0).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut self.profile.joystick.x).speed(0.002).range(0.0..=1.0).fixed_decimals(3)).changed() {
                                self.profile_dirty = true;
                            }
                            ui.label(RichText::new("Y:").size(11.0).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut self.profile.joystick.y).speed(0.002).range(0.0..=1.0).fixed_decimals(3)).changed() {
                                self.profile_dirty = true;
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new("Bán kính joystick").size(11.0).color(t.muted));
                        if ui.add(egui::Slider::new(&mut self.profile.joystick.radius, 0.04..=0.22)).changed() {
                            self.profile_dirty = true;
                        }
                        ui.label(RichText::new("Tăng tốc chạy tiến").size(11.0).color(t.muted));
                        if ui.add(egui::Slider::new(&mut self.profile.joystick.forward_boost, 1.0..=1.6)).changed() {
                            self.profile_dirty = true;
                        }
                    }
                    SelectedNode::Look => {
                        let mut look_changed = false;
                        ui.label(RichText::new("Cài đặt nhắm, xoay và bắn").size(12.5).strong().color(t.text));
                        ui.add_space(6.0);

                        // Tổ hợp phím
                        ui.label(RichText::new("Tổ hợp phím").size(11.0).strong().color(t.muted));
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Bắt đầu dừng").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::TextEdit::singleline(&mut self.profile.toggle_key).desired_width(64.0)).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Đình chỉ").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::TextEdit::singleline(&mut self.profile.look.suspend_key).desired_width(64.0)).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Tính chất
                        ui.label(RichText::new("Tính chất").size(11.0).strong().color(t.muted));
                        let mut lx_pct = self.profile.look.x * 100.0;
                        let mut ly_pct = self.profile.look.y * 100.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("X (%)").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::DragValue::new(&mut lx_pct).speed(0.1).range(0.0..=100.0).fixed_decimals(2)).changed() {
                                    self.profile.look.x = (lx_pct / 100.0).clamp(0.0, 1.0);
                                    look_changed = true;
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Y (%)").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::DragValue::new(&mut ly_pct).speed(0.1).range(0.0..=100.0).fixed_decimals(2)).changed() {
                                    self.profile.look.y = (ly_pct / 100.0).clamp(0.0, 1.0);
                                    look_changed = true;
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Độ nhạy chuột X").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::DragValue::new(&mut self.profile.look.sens_x).speed(0.02).range(0.05..=10.0).fixed_decimals(2)).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Độ nhạy chuột Y").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::DragValue::new(&mut self.profile.look.sens_y).speed(0.02).range(0.05..=10.0).fixed_decimals(2)).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Tinh chỉnh").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(egui::DragValue::new(&mut self.profile.look.tweak).speed(1.0)).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Tăng tốc chuột").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let lbl = if self.profile.look.mouse_accel { "TRUE" } else { "FALSE" };
                                if ui.add(egui::Button::new(RichText::new(lbl).size(10.0).color(t.text)).min_size(Vec2::new(56.0, 20.0))).clicked() {
                                    self.profile.look.mouse_accel = !self.profile.look.mouse_accel;
                                    look_changed = true;
                                }
                            });
                        });
                        ui.label(RichText::new(format!("Làm mượt chuột: {:.0}%", self.profile.look.smoothing * 100.0)).size(10.5).color(t.muted));
                        if ui.add(egui::Slider::new(&mut self.profile.look.smoothing, 0.0..=1.0).show_value(false)).changed() {
                            look_changed = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Đảo trục Y").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if msi_toggle(ui, &mut self.profile.look.invert_y, t.accent).changed() {
                                    look_changed = true;
                                }
                            });
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Vùng giới hạn xoay cam ở bên phải màn hình
                        ui.label(RichText::new("Vùng giới hạn xoay cam").size(11.0).strong().color(Color32::from_rgb(125, 211, 252)));
                        let mut zminx = self.profile.look.zone_min_x * 100.0;
                        let mut zmaxx = self.profile.look.zone_max_x * 100.0;
                        let mut zminy = self.profile.look.zone_min_y * 100.0;
                        let mut zmaxy = self.profile.look.zone_max_y * 100.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("X:").size(10.5).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut zminx).speed(0.5).range(28.0..=82.0).suffix("%").fixed_decimals(0)).changed() {
                                self.profile.look.zone_min_x = (zminx / 100.0).min(self.profile.look.zone_max_x - 0.16);
                                look_changed = true;
                            }
                            ui.label(RichText::new("–").size(10.5).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut zmaxx).speed(0.5).range(44.0..=98.0).suffix("%").fixed_decimals(0)).changed() {
                                self.profile.look.zone_max_x = (zmaxx / 100.0).max(self.profile.look.zone_min_x + 0.16);
                                look_changed = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Y:").size(10.5).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut zminy).speed(0.5).range(2.0..=78.0).suffix("%").fixed_decimals(0)).changed() {
                                self.profile.look.zone_min_y = (zminy / 100.0).min(self.profile.look.zone_max_y - 0.20);
                                look_changed = true;
                            }
                            ui.label(RichText::new("–").size(10.5).color(t.muted));
                            if ui.add(egui::DragValue::new(&mut zmaxy).speed(0.5).range(22.0..=98.0).suffix("%").fixed_decimals(0)).changed() {
                                self.profile.look.zone_max_y = (zmaxy / 100.0).max(self.profile.look.zone_min_y + 0.20);
                                look_changed = true;
                            }
                        });
                        if ui.small_button("Đặt nửa phải (50%–95%)").clicked() {
                            self.profile.look.zone_min_x = crate::aim::DEFAULT_ZONE_MIN_X;
                            self.profile.look.zone_max_x = crate::aim::DEFAULT_ZONE_MAX_X;
                            self.profile.look.zone_min_y = crate::aim::DEFAULT_ZONE_MIN_Y;
                            self.profile.look.zone_max_y = crate::aim::DEFAULT_ZONE_MAX_Y;
                            look_changed = true;
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Chữ thập
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Chữ thập").size(11.0).strong().color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if msi_toggle(ui, &mut self.profile.look.crosshair.enabled, t.accent).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        if self.profile.look.crosshair.enabled {
                            let cur_style = match self.profile.look.crosshair.style.as_str() {
                                "dot" => "Chấm",
                                "cross_dot" => "Cộng + chấm",
                                _ => "Đi qua",
                            };
                            egui::ComboBox::from_id_salt("look_crosshair_style")
                                .width(ui.available_width())
                                .selected_text(cur_style)
                                .show_ui(ui, |ui| {
                                    for (val, lbl) in [("cross", "Đi qua"), ("dot", "Chấm"), ("cross_dot", "Cộng + chấm")] {
                                        if ui.selectable_label(self.profile.look.crosshair.style == val, lbl).clicked() {
                                            self.profile.look.crosshair.style = val.to_string();
                                            look_changed = true;
                                        }
                                    }
                                });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Kích thước").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::DragValue::new(&mut self.profile.look.crosshair.size).speed(0.5).range(3.0..=48.0).fixed_decimals(0)).changed() {
                                        look_changed = true;
                                    }
                                });
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Độ mờ (%)").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::DragValue::new(&mut self.profile.look.crosshair.opacity).speed(1.0).range(5.0..=100.0).fixed_decimals(0)).changed() {
                                        look_changed = true;
                                    }
                                });
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Màu sắc").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::TextEdit::singleline(&mut self.profile.look.crosshair.color).desired_width(68.0)).changed() {
                                        look_changed = true;
                                    }
                                });
                            });
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Kích hoạt bằng cách nhấp chuột trái
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Bắn bằng chuột trái").size(11.0).strong().color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if msi_toggle(ui, &mut self.profile.look.fire_enabled, t.accent).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        if let Some(fire_btn) = self.profile.buttons.iter_mut().find(|b| b.key.eq_ignore_ascii_case("mouse_left")) {
                            let mut fx_pct = fire_btn.x * 100.0;
                            let mut fy_pct = fire_btn.y * 100.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Vị trí bắn X (%)").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::DragValue::new(&mut fx_pct).speed(0.1).range(0.0..=100.0).fixed_decimals(2)).changed() {
                                        fire_btn.x = (fx_pct / 100.0).clamp(0.0, 1.0);
                                        look_changed = true;
                                    }
                                });
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Vị trí bắn Y (%)").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::DragValue::new(&mut fy_pct).speed(0.1).range(0.0..=100.0).fixed_decimals(2)).changed() {
                                        fire_btn.y = (fy_pct / 100.0).clamp(0.0, 1.0);
                                        look_changed = true;
                                    }
                                });
                            });
                            ui.label(RichText::new("Hoạt động: ẤN CHUỘT TRÁI").size(10.0).color(t.faint));
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Chế độ nhìn xung quanh
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Nhìn xung quanh").size(11.0).strong().color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if msi_toggle(ui, &mut self.profile.look.free_look_enabled, t.accent).changed() {
                                    look_changed = true;
                                }
                            });
                        });
                        if self.profile.look.free_look_enabled {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Vị trí X / Y").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::DragValue::new(&mut self.profile.look.free_look_y).speed(0.01).range(-1.0..=1.0).fixed_decimals(2)).changed() {
                                        look_changed = true;
                                    }
                                    if ui.add(egui::DragValue::new(&mut self.profile.look.free_look_x).speed(0.01).range(-1.0..=1.0).fixed_decimals(2)).changed() {
                                        look_changed = true;
                                    }
                                });
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Phím nhìn tự do").size(10.5).color(t.muted));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui.add(egui::TextEdit::singleline(&mut self.profile.look.free_look_key).desired_width(64.0)).changed() {
                                        look_changed = true;
                                    }
                                });
                            });
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Hiển thị phím trên màn hình").size(10.5).color(t.muted));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                msi_toggle(ui, &mut self.editor.show_hints_in_play, t.accent);
                            });
                        });

                        if look_changed {
                            self.mark_profile_dirty();
                            self.sync_hf_input();
                        }
                    }
                    _ => {
                        ui.label(
                            RichText::new("Chọn một nút trên màn hình để chỉnh phím, tọa độ hoặc xóa.")
                                .size(11.0)
                                .color(t.faint),
                        );
                    }
                });
            });
    }

    // ─── MAIN STAGE (HOME LAUNCHER OR LIVE VIDEO) ──────────────────────────────
    fn draw_stage(&mut self, ctx: &Context) {
        let stage_bg = Color32::from_rgb(0x1f, 0x22, 0x2c);
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(stage_bg).inner_margin(egui::Margin::same(0.0)))
            .show(ctx, |ui| {
                if self.video_tex.is_some() {
                    self.draw_video_stage(ui);
                } else {
                    self.last_video_rect = None;
                    self.draw_home_stage(ui);
                }
            });
    }

    fn draw_video_stage(&mut self, ui: &mut egui::Ui) {
        let t = self.theme;
        let avail = ui.available_size();
        let Some(ref tex) = self.video_tex else {
            return;
        };
        let (vw, vh) = (
            self.video_size.0.max(1) as f32,
            self.video_size.1.max(1) as f32,
        );
        let (eff_w, eff_h, u_max, v_max) = if let Some((sw, sh)) = self.ios_native_screen {
            if self.video_size.0 >= sw
                && self.video_size.0 - sw <= 16
                && self.video_size.1 >= sh
                && self.video_size.1 - sh <= 32
            {
                (sw as f32, sh as f32, sw as f32 / vw, sh as f32 / vh)
            } else {
                (vw, vh, 1.0_f32, 1.0_f32)
            }
        } else {
            (vw, vh, 1.0_f32, 1.0_f32)
        };
        let ori = self.profile.orientation.as_str();
        let rotate_ios = eff_w <= eff_h;
        let (disp_w, disp_h) =
            if rotate_ios && matches!(ori, "landscape-a" | "landscape-b") {
                (eff_h, eff_w)
            } else {
                (eff_w, eff_h)
            };

        let scale = (avail.x / disp_w).min(avail.y / disp_h);
        let draw_sz = Vec2::new(disp_w * scale, disp_h * scale);
        let (full_rect, _) = ui.allocate_exact_size(avail, Sense::hover());
        ui.painter()
            .rect_filled(full_rect, Rounding::same(0.0), Color32::from_rgb(0x0b, 0x0d, 0x12));
        let video_rect = Rect::from_center_size(full_rect.center(), draw_sz);
        self.last_video_rect = Some(video_rect);

        let map_uv = |cu: f32, cv: f32| -> Pos2 {
            if !rotate_ios {
                Pos2::new(cu * u_max, cv * v_max)
            } else {
                match ori {
                    "portrait-u" => Pos2::new((1.0 - cu) * u_max, (1.0 - cv) * v_max),
                    "landscape-a" => Pos2::new((1.0 - cv) * u_max, cu * v_max),
                    "landscape-b" => Pos2::new(cv * u_max, (1.0 - cu) * v_max),
                    _ => Pos2::new(cu * u_max, cv * v_max),
                }
            }
        };
        let mut mesh = egui::Mesh::with_texture(tex.id());
        let corners = [
            (video_rect.left_top(), 0.0_f32, 0.0_f32),
            (video_rect.right_top(), 1.0_f32, 0.0_f32),
            (video_rect.right_bottom(), 1.0_f32, 1.0_f32),
            (video_rect.left_bottom(), 0.0_f32, 1.0_f32),
        ];
        for (pos, cu, cv) in corners {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv: map_uv(cu, cv),
                color: Color32::WHITE,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));

        if ui_editor::draw_overlay(ui, video_rect, &mut self.profile, &mut self.editor, &t) {
            self.mark_profile_dirty();
        }

        if self.show_fps_overlay {
            let badge_pos = Pos2::new(full_rect.left() + 10.0, full_rect.bottom() - 28.0);
            let badge_rect = Rect::from_min_size(badge_pos, Vec2::new(146.0, 20.0));
            ui.painter().rect_filled(
                badge_rect,
                Rounding::same(3.0),
                Color32::from_rgba_unmultiplied(10, 12, 18, 195),
            );
            ui.painter().text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                format!("FPS {:>2.0}  ·  {:.1} ms", self.fps_display, self.decode_ms),
                FontId::monospace(10.5),
                Color32::from_rgb(0xf4, 0xf6, 0xfa),
            );
        }
    }

    fn draw_home_stage(&mut self, ui: &mut egui::Ui) {
        let t = self.theme;
        let avail = ui.available_size();
        let top_pad = (avail.y * 0.08).clamp(24.0, 64.0);

        ui.vertical_centered(|ui| {
            ui.add_space(top_pad);

            // White pill search bar with PNG search icon from `assets/icons/search.png`
            let search_w = (avail.x * 0.42).clamp(300.0, 460.0);
            let (pill_rect, _) = ui.allocate_exact_size(Vec2::new(search_w, 40.0), Sense::hover());
            ui.painter()
                .rect_filled(pill_rect, Rounding::same(20.0), Color32::WHITE);

            let logo_r = Rect::from_center_size(
                Pos2::new(pill_rect.left() + 20.0, pill_rect.center().y),
                Vec2::splat(18.0),
            );
            self.assets
                .paint_icon(ui.painter(), "logo/logo", logo_r, Color32::WHITE);

            let search_r = Rect::from_center_size(
                Pos2::new(pill_rect.right() - 22.0, pill_rect.center().y),
                Vec2::splat(17.0),
            );
            self.assets.paint_icon(
                ui.painter(),
                "icons/search",
                search_r,
                Color32::from_rgb(0x6b, 0x72, 0x80),
            );

            let edit_rect = Rect::from_min_max(
                Pos2::new(pill_rect.left() + 36.0, pill_rect.top() + 8.0),
                Pos2::new(pill_rect.right() - 38.0, pill_rect.bottom() - 8.0),
            );
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(edit_rect), |ui| {
                ui.visuals_mut().extreme_bg_color = Color32::WHITE;
                ui.visuals_mut().override_text_color = Some(Color32::from_rgb(0x1f, 0x22, 0x2c));
                ui.add(
                    egui::TextEdit::singleline(&mut self.search_query)
                        .frame(false)
                        .desired_width(edit_rect.width())
                        .hint_text(
                            RichText::new("Tìm iPhone hoặc cấu hình...")
                                .size(13.0)
                                .color(Color32::from_rgb(0x7c, 0x82, 0x90)),
                        ),
                );
            });

            ui.add_space(44.0);

            // Launcher tiles loaded straight from `assets/tiles/*.png` (iOS ONLY!)
            let q = self.search_query.trim().to_ascii_lowercase();
            let ios_ready = !self.ios_devices.is_empty();
            let winusb_needs = matches!(self.mi00_status, Mi00DriverStatus::NeedsWinUsb(_));

            let items: Vec<(u8, &str, &str, Option<Color32>)> = vec![
                (
                    0,
                    "iPhone USB",
                    "tiles/iphone",
                    if ios_ready {
                        Some(Color32::from_rgb(0x22, 0xc5, 0x5e))
                    } else {
                        None
                    },
                ),
                (1, "Free Fire", "tiles/freefire", Some(t.accent)),
                (
                    2,
                    "Driver WinUSB",
                    "tiles/driver",
                    Some(if winusb_needs {
                        Color32::from_rgb(0xf5, 0x9e, 0x0b)
                    } else {
                        Color32::from_rgb(0x22, 0xc5, 0x5e)
                    }),
                ),
                (3, "Cài đặt", "tiles/settings", None),
            ]
            .into_iter()
            .filter(|(_, name, _, _)| q.is_empty() || name.to_ascii_lowercase().contains(&q))
            .collect();

            let tile_w = 104.0;
            let gap = 24.0;
            let count = items.len();
            let total_w = count as f32 * tile_w + count.saturating_sub(1) as f32 * gap;
            let mut clicked_tile: Option<u8> = None;

            ui.horizontal(|ui| {
                ui.add_space(((avail.x - total_w) * 0.5).max(16.0));
                for (i, (id, label, tex_key, badge_col)) in items.into_iter().enumerate() {
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(tile_w, 96.0), Sense::click());
                    let icon_rect = Rect::from_center_size(
                        Pos2::new(rect.center().x, rect.top() + 34.0),
                        Vec2::splat(66.0),
                    );
                    self.assets
                        .paint_icon(ui.painter(), tex_key, icon_rect, Color32::WHITE);
                    if resp.hovered() {
                        ui.painter().rect_stroke(
                            icon_rect,
                            Rounding::same(15.0),
                            Stroke::new(2.0_f32, t.accent),
                        );
                    }
                    if let Some(dot) = badge_col {
                        ui.painter().circle_filled(
                            Pos2::new(icon_rect.right() - 8.0, icon_rect.top() + 8.0),
                            5.0,
                            dot,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(rect.center().x, rect.bottom() - 10.0),
                        Align2::CENTER_CENTER,
                        label,
                        FontId::proportional(12.0),
                        t.text,
                    );
                    if resp.clicked() {
                        clicked_tile = Some(id);
                    }
                    if i + 1 < count {
                        ui.add_space(gap);
                    }
                }
            });

            match clicked_tile {
                Some(0) => {
                    let u = self.ios_devices.first().map(|d| d.serial.clone());
                    self.connect_ios(u);
                }
                Some(1) => {
                    let ff = self.paths.profiles_dir.join("freefire.json");
                    if ff.exists() {
                        self.load_profile(ff);
                    }
                    let u = self.ios_devices.first().map(|d| d.serial.clone());
                    self.connect_ios(u);
                }
                Some(2) => {
                    if winusb_needs {
                        self.install_winusb_driver();
                    } else {
                        self.refresh_devices();
                    }
                }
                Some(3) => self.settings_modal_open = true,
                _ => {}
            }

            ui.add_space(26.0);
            ui.label(RichText::new(&self.status_text).size(12.0).color(t.muted));

            if winusb_needs {
                ui.add_space(10.0);
                if ui
                    .add_sized(
                        Vec2::new(210.0, 34.0),
                        egui::Button::new(
                            RichText::new("Cài driver WinUSB ngay")
                                .size(12.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(t.accent)
                        .rounding(Rounding::same(6.0)),
                    )
                    .clicked()
                {
                    self.install_winusb_driver();
                }
            }

            let shelf_h = 128.0;
            let remain = ui.available_height() - shelf_h - 16.0;
            if remain > 12.0 {
                ui.add_space(remain);
            }

            ui.label(
                RichText::new("CẤU HÌNH NHANH")
                    .size(10.5)
                    .strong()
                    .color(t.faint),
            );
            ui.add_space(10.0);

            let profiles_filtered: Vec<PathBuf> = self
                .available_profiles
                .iter()
                .filter(|p| {
                    q.is_empty() || profile_display_name(p).to_ascii_lowercase().contains(&q)
                })
                .cloned()
                .collect();

            let card_w = 138.0;
            let card_gap = 14.0;
            let p_count = profiles_filtered.len();
            let shelf_w = p_count as f32 * card_w + p_count.saturating_sub(1) as f32 * card_gap;
            let mut pick_p: Option<PathBuf> = None;

            ui.horizontal(|ui| {
                ui.add_space(((avail.x - shelf_w) * 0.5).max(16.0));
                for (i, p) in profiles_filtered.into_iter().enumerate() {
                    let is_active = p == self.profile_path;
                    let name = profile_display_name(&p);
                    let sub = profile_ratio_badge(&p);
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(card_w, 72.0), Sense::click());
                    let bg = if resp.hovered() {
                        Color32::from_rgb(0x28, 0x2c, 0x38)
                    } else {
                        Color32::from_rgb(0x16, 0x19, 0x22)
                    };
                    let stroke_col = if is_active {
                        t.accent
                    } else if resp.hovered() {
                        Color32::from_rgb(0x4b, 0x52, 0x66)
                    } else {
                        Color32::from_rgb(0x2f, 0x34, 0x42)
                    };
                    ui.painter().rect_filled(rect, Rounding::same(10.0), bg);
                    ui.painter().rect_stroke(
                        rect,
                        Rounding::same(10.0),
                        Stroke::new(if is_active { 1.6_f32 } else { 1.0_f32 }, stroke_col),
                    );
                    if is_active {
                        ui.painter().circle_filled(
                            Pos2::new(rect.right() - 11.0, rect.top() + 11.0),
                            4.0,
                            t.accent,
                        );
                    }
                    ui.painter().text(
                        Pos2::new(rect.left() + 12.0, rect.top() + 26.0),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(12.0),
                        t.text,
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + 12.0, rect.top() + 48.0),
                        Align2::LEFT_CENTER,
                        sub,
                        FontId::proportional(10.5),
                        t.muted,
                    );
                    if resp.clicked() {
                        pick_p = Some(p);
                    }
                    if i + 1 < p_count {
                        ui.add_space(card_gap);
                    }
                }
            });
            if let Some(p) = pick_p {
                self.load_profile(p);
            }
        });
    }

    // ─── FLOATING POPOVERS & MENUS ─────────────────────────────────────────────
    fn draw_popovers(&mut self, ctx: &Context) {
        let t = self.theme;
        let card_bg = Color32::from_rgb(0x13, 0x16, 0x1e);
        let border_col = Color32::from_rgb(0x2f, 0x34, 0x42);
        let screen = ctx.screen_rect();
        let right_anchor = if self.rail_open { 44.0 } else { 8.0 };

        if self.menu_open {
            let pos = Pos2::new(screen.right() - 240.0, 42.0);
            egui::Area::new(egui::Id::new("hmr_menu_dropdown"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(egui::Margin::symmetric(0.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width(226.0);
                            if menu_row_png(ui, &self.assets, "icons/settings", "Cài đặt", &t).clicked() {
                                self.settings_modal_open = true;
                                self.menu_open = false;
                            }
                            let small_lbl = if self.compact_mode {
                                "Cửa sổ chuẩn (1360×800)"
                            } else {
                                "Chế độ nhỏ (960×600)"
                            };
                            if menu_row_png(ui, &self.assets, "icons/devices", small_lbl, &t).clicked() {
                                self.compact_mode = !self.compact_mode;
                                let sz = if self.compact_mode {
                                    Vec2::new(960.0, 600.0)
                                } else {
                                    Vec2::new(1360.0, 800.0)
                                };
                                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(sz));
                                self.menu_open = false;
                            }
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                self.assets.paint_icon(ui.painter(), "icons/pin", r, t.muted);
                                ui.add_space(6.0);
                                ui.label(RichText::new("Ghim lên trên cùng").size(12.5).color(t.text));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_space(12.0);
                                    if msi_toggle(ui, &mut self.always_on_top, t.accent).changed() {
                                        set_always_on_top(self.always_on_top);
                                    }
                                });
                            });
                            ui.add_space(2.0);
                            if menu_row_png(ui, &self.assets, "icons/refresh", "Tải lại ảnh UX/UI", &t).clicked() {
                                self.assets.reload(ctx);
                                self.status_text = format!("Đã tải lại {} ảnh trong assets/", self.assets.icon_count());
                                self.menu_open = false;
                            }
                            if menu_row_png(ui, &self.assets, "icons/fullscreen", "Sửa kích thước cửa sổ", &t).clicked() {
                                self.compact_mode = false;
                                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(1360.0, 800.0)));
                                self.menu_open = false;
                            }
                        });
                });
        }

        if self.help_open {
            let pos = Pos2::new(screen.right() - 280.0, 42.0);
            egui::Area::new(egui::Id::new("hmr_help_popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(egui::Margin::same(14.0))
                        .show(ui, |ui| {
                            ui.set_width(248.0);
                            ui.label(RichText::new("Phím tắt nhanh").strong().size(13.0).color(t.text));
                            ui.add_space(6.0);
                            for (k, d) in [
                                ("F1 / LCtrl", "Khóa / Mở khóa chuột bắn"),
                                ("LAlt (giữ)", "Hiện chuột tạm thời (peek)"),
                                ("F12", "Trình chỉnh sửa điều khiển"),
                                ("F11", "Toàn màn hình"),
                                ("F4", "Làm mới khung hình IDR"),
                                ("F8", "Xoay cảm ứng ngang / dọc"),
                                ("Esc", "Đóng popup / Mở khóa chuột"),
                            ] {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(k).size(11.5).strong().color(t.accent));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(RichText::new(d).size(11.0).color(t.muted));
                                    });
                                });
                            }
                        });
                });
        }

        // Floating "Kiểm soát trò chơi" Popover
        if self.controls_popover_open && !self.settings_modal_open {
            let pos = Pos2::new(screen.right() - right_anchor - 274.0, 146.0);
            egui::Area::new(egui::Id::new("hmr_controls_popover"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0_f32, border_col))
                        .rounding(Rounding::same(6.0))
                        .inner_margin(egui::Margin::same(14.0))
                        .show(ui, |ui| {
                            ui.set_width(244.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Kiểm soát trò chơi").size(12.5).strong().color(t.text));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if msi_toggle(ui, &mut self.editor.controls_enabled, t.accent).changed() {
                                        if !self.editor.controls_enabled {
                                            self.apply_lock_state(false, false, ctx.pixels_per_point());
                                        }
                                        self.sync_hf_input();
                                    }
                                });
                            });
                            ui.add_space(10.0);

                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Điều khiển trên màn hình").size(12.0).color(t.text));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    msi_toggle(ui, &mut self.editor.show_hints_in_play, t.accent);
                                });
                            });
                            ui.add_space(8.0);

                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Độ mờ").size(12.0).color(t.muted));
                                ui.add_space(8.0);
                                ui.add(egui::Slider::new(&mut self.editor.overlay_opacity, 0.05..=1.0).show_value(false));
                            });
                            ui.add_space(8.0);

                            // Optional delta smoothing slider (0% = pure raw 1:1!)
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Làm mượt chuột: {:.0}%", self.profile.look.smoothing * 100.0)).size(11.5).color(t.muted));
                            });
                            if ui.add(egui::Slider::new(&mut self.profile.look.smoothing, 0.0..=1.0).show_value(false)).changed() {
                                self.mark_profile_dirty();
                                self.sync_hf_input();
                            }
                            ui.add_space(8.0);

                            ui.label(RichText::new("Kế hoạch").size(11.5).color(t.muted));
                            ui.add_space(3.0);
                            let mut pick_profile: Option<PathBuf> = None;
                            egui::ComboBox::from_id_salt("popover_profile_combo")
                                .width(ui.available_width())
                                .selected_text(&self.active_profile_name)
                                .show_ui(ui, |ui| {
                                    for p in &self.available_profiles {
                                        let label = profile_display_name(p);
                                        if ui.selectable_label(p == &self.profile_path, label).clicked() {
                                            pick_profile = Some(p.clone());
                                        }
                                    }
                                });
                            if let Some(p) = pick_profile {
                                self.load_profile(p);
                            }

                            ui.add_space(8.0);
                            egui::Frame::none()
                                .fill(Color32::from_rgb(0x18, 0x1b, 0x24))
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .rounding(Rounding::same(4.0))
                                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Raw Mouse: {} Hz · HID: {} Hz",
                                            self.hf_input.raw_mouse_hz(),
                                            self.hf_input.measured_hz()
                                        ))
                                        .size(10.5)
                                        .color(t.muted),
                                    );
                                });

                            ui.add_space(10.0);
                            ui.label(RichText::new("Độ nhạy chuột (HoaqMapRust Aim 1:1)").size(11.5).color(t.muted));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("X").size(12.0).color(t.muted));
                                if ui.add(egui::DragValue::new(&mut self.profile.look.sens_x).speed(0.02).range(0.05..=10.0).fixed_decimals(2)).changed() {
                                    self.mark_profile_dirty();
                                    self.sync_hf_input();
                                }
                                ui.add_space(18.0);
                                ui.label(RichText::new("Y").size(12.0).color(t.muted));
                                if ui.add(egui::DragValue::new(&mut self.profile.look.sens_y).speed(0.02).range(0.05..=10.0).fixed_decimals(2)).changed() {
                                    self.mark_profile_dirty();
                                    self.sync_hf_input();
                                }
                            });

                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(6.0);
                            if ui
                                .add_sized(
                                    Vec2::new(ui.available_width(), 28.0),
                                    egui::Button::new(RichText::new("Trình chỉnh sửa điều khiển").size(12.0).color(t.text))
                                        .fill(Color32::from_rgb(0x1f, 0x22, 0x2c))
                                        .stroke(Stroke::new(1.0_f32, border_col))
                                        .rounding(Rounding::same(4.0)),
                                )
                                .clicked()
                            {
                                self.toggle_editor(ctx.pixels_per_point());
                            }
                        });
                });
        }
    }

    // ─── FULL-SCREEN SETTINGS MODAL ────────────────────────────────────────────
    fn draw_settings_modal(&mut self, ctx: &Context) {
        if !self.settings_modal_open {
            return;
        }
        let t = self.theme;
        let screen = ctx.screen_rect();
        let modal_bg = Color32::from_rgb(0x16, 0x19, 0x22);
        let border_col = Color32::from_rgb(0x2f, 0x34, 0x42);

        egui::Area::new(egui::Id::new("hmr_settings_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    screen,
                    Rounding::same(0.0),
                    Color32::from_rgba_unmultiplied(10, 12, 18, 220),
                );
                let margin_x = (screen.width() * 0.08).clamp(24.0, 110.0);
                let margin_y = (screen.height() * 0.06).clamp(20.0, 56.0);
                let modal_rect = screen.shrink2(Vec2::new(margin_x, margin_y));
                ui.painter().rect_filled(modal_rect, Rounding::same(6.0), modal_bg);
                ui.painter().rect_stroke(modal_rect, Rounding::same(6.0), Stroke::new(1.0_f32, border_col));

                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(modal_rect.shrink(28.0)), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Cài đặt").size(22.0).strong().color(t.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_asset_btn(
                                ui,
                                &self.assets,
                                "icons/close",
                                "Đóng",
                                false,
                                &t,
                                Vec2::new(28.0, 28.0),
                                15.0,
                            )
                            .clicked()
                            {
                                self.settings_modal_open = false;
                            }
                        });
                    });
                    ui.add_space(18.0);

                    let body_h = (ui.available_height() - 56.0).max(200.0);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(178.0, body_h),
                            Layout::top_down(Align::Min),
                            |ui| {
                                for (tab, label) in [
                                    (SettingsTab::Performance, "Hiệu suất"),
                                    (SettingsTab::Display, "Hiển thị"),
                                    (SettingsTab::Devices, "Thiết bị"),
                                    (SettingsTab::Controls, "Điều khiển"),
                                    (SettingsTab::Audio, "Âm thanh"),
                                    (SettingsTab::About, "Thông tin"),
                                ] {
                                    let active = self.settings_tab == tab;
                                    let resp = ui.add(
                                        egui::Label::new(
                                            RichText::new(label)
                                                .size(13.5)
                                                .color(if active { t.accent } else { t.muted }),
                                        )
                                        .sense(Sense::click()),
                                    );
                                    if active {
                                        let r = resp.rect;
                                        ui.painter().line_segment(
                                            [Pos2::new(r.left(), r.bottom() + 2.0), Pos2::new(r.right() + 18.0, r.bottom() + 2.0)],
                                            Stroke::new(2.0_f32, t.accent),
                                        );
                                    }
                                    if resp.clicked() {
                                        self.settings_tab = tab;
                                    }
                                    ui.add_space(14.0);
                                }
                            },
                        );

                        let sep_x = ui.cursor().left();
                        ui.painter().line_segment(
                            [Pos2::new(sep_x, ui.cursor().top()), Pos2::new(sep_x, ui.cursor().top() + body_h)],
                            Stroke::new(1.0_f32, border_col),
                        );
                        ui.add_space(28.0);

                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), body_h),
                            Layout::top_down(Align::Min),
                            |ui| {
                                egui::ScrollArea::vertical().show(ui, |ui| match self.settings_tab {
                                    SettingsTab::Performance => self.draw_set_perf(ui),
                                    SettingsTab::Display => self.draw_set_display(ui, ctx),
                                    SettingsTab::Devices => self.draw_set_devices(ui),
                                    SettingsTab::Controls => self.draw_set_controls(ui),
                                    SettingsTab::Audio => self.draw_set_audio(ui),
                                    SettingsTab::About => self.draw_set_about(ui, ctx),
                                });
                            },
                        );
                    });

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Thay đổi độ phân giải áp dụng ở lần kết nối QuickTime tiếp theo.")
                                .size(11.5)
                                .color(t.muted),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_sized(
                                    Vec2::new(138.0, 36.0),
                                    egui::Button::new(RichText::new("Lưu thay đổi").size(13.0).color(t.text))
                                        .fill(Color32::from_rgb(0x1f, 0x22, 0x2c))
                                        .stroke(Stroke::new(1.2_f32, t.accent))
                                        .rounding(Rounding::same(4.0)),
                                )
                                .clicked()
                            {
                                if self.profile_dirty {
                                    self.save_active_profile();
                                }
                                self.settings_modal_open = false;
                            }
                        });
                    });
                });
            });
    }

    fn draw_set_perf(&mut self, ui: &mut egui::Ui) {
        let t = self.theme;
        ui.label(RichText::new("Độ phân giải QuickTime USB (Valeria)").size(13.0).color(t.text));
        ui.add_space(6.0);
        let mode_text = if self.qt_retina_mode {
            "Retina 2880×1620 (khuyến nghị · bitrate tối đa)"
        } else {
            "Full HD 1920×1080 (nhẹ hơn)"
        };
        egui::ComboBox::from_id_salt("set_qt_res")
            .width(320.0)
            .selected_text(mode_text)
            .show_ui(ui, |ui| {
                if ui.selectable_label(self.qt_retina_mode, "Retina 2880×1620 (khuyến nghị · bitrate tối đa)").clicked() {
                    self.qt_retina_mode = true;
                }
                if ui.selectable_label(!self.qt_retina_mode, "Full HD 1920×1080 (nhẹ hơn)").clicked() {
                    self.qt_retina_mode = false;
                }
            });
        ui.add_space(8.0);
        ui.label(
            RichText::new("Decode mode: FF_THREAD_SLICE + AV_CODEC_FLAG_LOW_DELAY + AV_CODEC_FLAG2_FAST + SWS_FAST_BILINEAR")
                .size(11.0)
                .color(t.faint),
        );
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(12.0);

        setting_toggle_row(ui, "Hiển thị FPS & độ trễ giải mã (ms)", &mut self.show_fps_overlay, &t);
        let mut pin = self.always_on_top;
        if setting_toggle_row_changed(ui, "Ghim cửa sổ lên trên cùng", &mut pin, &t) {
            self.always_on_top = pin;
            set_always_on_top(pin);
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(12.0);
        if ui.button("Gửi yêu cầu IDR ngay (F4)").clicked() {
            if let Some(ref s) = self.session {
                s.force_idr();
            }
        }
    }

    fn draw_set_display(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let t = self.theme;
        ui.label(RichText::new("Hướng xoay cảm ứng").size(13.0).color(t.text));
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            for (ori, lbl) in [
                ("portrait", "Dọc"),
                ("landscape-a", "Ngang A"),
                ("landscape-b", "Ngang B"),
                ("portrait-u", "Ngược"),
            ] {
                let active = self.profile.orientation == ori;
                if ui
                    .add(
                        egui::Button::new(RichText::new(lbl).size(12.0).color(if active { Color32::WHITE } else { t.text }))
                            .fill(if active { t.accent } else { Color32::from_rgb(0x1f, 0x22, 0x2c) })
                            .rounding(Rounding::same(4.0)),
                    )
                    .clicked()
                {
                    self.profile.orientation = ori.to_string();
                    self.profile_dirty = true;
                    self.sync_hf_input();
                }
            }
        });
        ui.add_space(14.0);
        ui.separator();
        ui.add_space(14.0);

        ui.label(RichText::new("Giao diện").size(13.0).color(t.text));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for &id in ThemeId::ALL {
                let active = self.theme.id == id;
                if ui
                    .add(
                        egui::Button::new(RichText::new(id.display_name()).size(11.5).color(if active { Color32::WHITE } else { t.text }))
                            .fill(if active { t.accent } else { Color32::from_rgb(0x1f, 0x22, 0x2c) })
                            .stroke(Stroke::new(1.0_f32, if active { t.accent } else { Color32::from_rgb(0x2f, 0x34, 0x42) }))
                            .rounding(Rounding::same(4.0)),
                    )
                    .clicked()
                {
                    self.theme = RustifyTheme::from_id(id);
                    self.theme.apply_to_egui(ctx);
                }
            }
        });
    }

    fn draw_set_devices(&mut self, ui: &mut egui::Ui) {
        let t = self.theme;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Thiết bị iOS USB").size(13.5).strong().color(t.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Quét lại").clicked() {
                    self.refresh_devices();
                }
            });
        });
        ui.add_space(8.0);
        let mut install_drv = false;
        match &self.mi00_status {
            Mi00DriverStatus::Ready => {
                ui.label(RichText::new("Driver WinUSB QuickTime: Sẵn sàng").size(12.0).color(Color32::from_rgb(0x22, 0xc5, 0x5e)));
            }
            Mi00DriverStatus::NeedsWinUsb(svc) => {
                let svc_txt = svc.clone();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("MI_00 đang dùng '{svc_txt}' — cần WinUSB")).size(12.0).color(Color32::from_rgb(0xf5, 0x9e, 0x0b)));
                    if ui.add(egui::Button::new(RichText::new("Cài WinUSB").color(Color32::WHITE)).fill(t.accent).rounding(Rounding::same(4.0))).clicked() {
                        install_drv = true;
                    }
                });
            }
            Mi00DriverStatus::NotConnected => {
                ui.label(RichText::new("Chưa cắm iPhone qua USB").size(12.0).color(t.muted));
            }
        }
        if install_drv {
            self.install_winusb_driver();
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(10.0);

        let ios_list = self.ios_devices.clone();
        if ios_list.is_empty() {
            ui.label(RichText::new("Chưa phát hiện iPhone.").size(12.0).color(t.muted));
        } else {
            for d in ios_list {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("iPhone {} ({})", d.connection, &d.serial[..d.serial.len().min(18)])).size(12.5).color(t.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Chiếu QuickTime").color(Color32::WHITE)).fill(t.accent).rounding(Rounding::same(4.0))).clicked() {
                            self.connect_ios(Some(d.serial.clone()));
                            self.settings_modal_open = false;
                        }
                    });
                });
                ui.add_space(4.0);
            }
        }
        if self.session.is_some() {
            ui.add_space(14.0);
            if ui.button("Ngắt kết nối iPhone").clicked() {
                self.disconnect();
            }
        }
    }

    fn draw_set_controls(&mut self, ui: &mut egui::Ui) {
        let t = self.theme;
        if setting_toggle_row_changed(ui, "Bật kiểm soát trò chơi (Keymap)", &mut self.editor.controls_enabled, &t) {
            if !self.editor.controls_enabled {
                self.apply_lock_state(false, false, ui.ctx().pixels_per_point());
            }
            self.sync_hf_input();
        }
        setting_toggle_row(ui, "Hiện ký hiệu phím trên màn hình", &mut self.editor.show_hints_in_play, &t);
        ui.add_space(8.0);
        ui.label(RichText::new("Độ mờ ký hiệu").size(12.0).color(t.muted));
        ui.add(egui::Slider::new(&mut self.editor.overlay_opacity, 0.05..=1.0));
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(10.0);

        ui.label(RichText::new("Độ nhạy chuột X / Y (HoaqMapRust Aim · 1.00 = nửa màn / 1000 count)").size(12.5).color(t.text));
        let mut look_changed = false;
        ui.horizontal(|ui| {
            ui.label("X:");
            if ui.add(egui::DragValue::new(&mut self.profile.look.sens_x).speed(0.02).range(0.05..=10.0).fixed_decimals(2)).changed() {
                look_changed = true;
            }
            ui.add_space(16.0);
            ui.label("Y:");
            if ui.add(egui::DragValue::new(&mut self.profile.look.sens_y).speed(0.02).range(0.05..=10.0).fixed_decimals(2)).changed() {
                look_changed = true;
            }
        });
        ui.add_space(8.0);
        ui.label(RichText::new(format!("Làm mượt chuột: {:.0}% (0% = raw 1:1)", self.profile.look.smoothing * 100.0)).size(12.0).color(t.muted));
        if ui.add(egui::Slider::new(&mut self.profile.look.smoothing, 0.0..=1.0)).changed() {
            look_changed = true;
        }
        ui.add_space(8.0);
        if setting_toggle_row_changed(ui, "Đảo trục Y camera", &mut self.profile.look.invert_y, &t) {
            look_changed = true;
        }
        if look_changed {
            self.mark_profile_dirty();
            self.sync_hf_input();
        }
        ui.label(
            RichText::new(format!(
                "Raw Mouse: {} Hz · HID: {} Hz",
                self.hf_input.raw_mouse_hz(),
                self.hf_input.measured_hz()
            ))
            .size(11.5)
            .color(t.faint),
        );
    }

    fn draw_set_audio(&mut self, ui: &mut egui::Ui) {
        let t = self.theme;
        ui.label(RichText::new("Loa đầu ra trên máy tính (QuickTime USB eat! LPCM)").size(13.0).color(t.text));
        ui.add_space(6.0);
        let cur_label = self
            .selected_output_device
            .clone()
            .unwrap_or_else(|| format!("Mặc định ({})", self.audio.output_device_name));
        let mut new_pick: Option<Option<String>> = None;
        egui::ComboBox::from_id_salt("set_audio_out_combo")
            .width(340.0)
            .selected_text(cur_label)
            .show_ui(ui, |ui| {
                if ui.selectable_label(self.selected_output_device.is_none(), "Mặc định Windows").clicked() {
                    new_pick = Some(None);
                }
                for name in &self.output_devices {
                    let sel = self.selected_output_device.as_deref() == Some(name.as_str());
                    if ui.selectable_label(sel, name).clicked() {
                        new_pick = Some(Some(name.clone()));
                    }
                }
            });
        if let Some(pick) = new_pick {
            self.selected_output_device = pick.clone();
            self.audio.select_output_device(pick.as_deref());
        }
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Độ đệm đầu ra mục tiêu: ~{} ms (tối ưu độ trễ thấp)", self.audio.output_buffer_ms)).size(11.5).color(t.faint));
        if let Some(ref e) = self.audio.last_error {
            ui.label(RichText::new(e).size(11.5).color(Color32::from_rgb(255, 110, 110)));
        }
        ui.add_space(10.0);
        let mut muted = self.audio.is_muted();
        if setting_toggle_row_changed(ui, "Tắt tiếng (Mute)", &mut muted, &t) {
            self.audio.set_muted(muted);
        }
        let mut vol = self.audio.volume();
        ui.label(RichText::new(format!("Âm lượng: {:.0}%", vol * 100.0)).size(12.0).color(t.muted));
        if ui.add(egui::Slider::new(&mut vol, 0.0..=1.5)).changed() {
            self.audio.set_volume(vol);
        }
    }

    fn draw_set_about(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        let t = self.theme;
        ui.label(RichText::new("HoaqMapRust").size(16.0).strong().color(t.text));
        ui.label(
            RichText::new("iOS QuickTime USB (Valeria 60fps + LPCM Audio) · Win32 WM_INPUT >1000Hz · HoaqMapRust Native Aim 1:1")
                .size(12.0)
                .color(t.muted),
        );
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(10.0);
        for (label, ok, _) in self.paths.validate_summary() {
            let col = if ok { Color32::from_rgb(0x22, 0xc5, 0x5e) } else { t.accent };
            let prefix = if ok { "[OK]" } else { "[THIẾU]" };
            ui.label(RichText::new(format!("{prefix}  {label}")).size(12.0).color(col));
        }
        ui.add_space(10.0);
        if ui.button("Tải lại ảnh UX/UI trong assets/").clicked() {
            self.assets.reload(ctx);
            self.status_text = format!("Đã nạp {} ảnh từ assets/", self.assets.icon_count());
        }
        ui.label(RichText::new(format!("Thư mục ảnh: {}", self.paths.assets_dir.display())).size(11.0).color(t.faint));
    }
}

impl eframe::App for HoaqMapRustApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if !self.dark_titlebar_done {
            apply_windows_dark_titlebar();
            self.dark_titlebar_done = true;
        }
        let screen = ctx.screen_rect();
        self.theme
            .paint_backdrop(&ctx.layer_painter(egui::LayerId::background()), screen);

        self.pump_events(ctx);
        self.process_hotkeys_and_input(ctx);

        self.draw_header(ctx);
        self.draw_right_rail(ctx);
        self.draw_editor_panel(ctx);
        self.draw_stage(ctx);
        self.draw_popovers(ctx);
        self.draw_settings_modal(ctx);

        if self.session.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

// ─── HELPERS ───────────────────────────────────────────────────────────────────

fn scan_profiles(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                out.push(p);
            }
        }
    }
    out.sort_by_key(|p| {
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        match name {
            "freefire" => (0, name.to_string()),
            "freefire_16x9_fullhd" => (1, name.to_string()),
            "freefire_20x9_android" => (2, name.to_string()),
            "freefire_ipad_4x3" => (3, name.to_string()),
            _ => (9, name.to_string()),
        }
    });
    out
}

fn profile_display_name(path: &Path) -> String {
    match path.file_stem().and_then(|s| s.to_str()).unwrap_or("") {
        "freefire" => "iPhone 11 · Free Fire".to_string(),
        "freefire_16x9_fullhd" => "FullHD · 16:9".to_string(),
        "freefire_20x9_android" => "Android · 20:9".to_string(),
        "freefire_ipad_4x3" => "iPad · 4:3".to_string(),
        other => other.to_string(),
    }
}

fn profile_ratio_badge(path: &Path) -> &'static str {
    match path.file_stem().and_then(|s| s.to_str()).unwrap_or("") {
        "freefire" => "2.165 · iPhone",
        "freefire_16x9_fullhd" => "1.778 · 16:9",
        "freefire_20x9_android" => "2.222 · 20:9",
        "freefire_ipad_4x3" => "1.333 · iPad",
        _ => "Tùy chỉnh",
    }
}

fn icon_asset_btn(
    ui: &mut egui::Ui,
    assets: &UiAssets,
    key: &str,
    tip: &str,
    active: bool,
    t: &RustifyTheme,
    btn_size: Vec2,
    icon_sz: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(btn_size, Sense::click());
    let bg = if active {
        t.accent
    } else if resp.hovered() {
        Color32::from_rgb(0x28, 0x2c, 0x38)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, Rounding::same(5.0), bg);
    }
    let tint = if active {
        Color32::WHITE
    } else if resp.hovered() {
        t.text
    } else {
        t.muted
    };
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_sz));
    assets.paint_icon(ui.painter(), key, icon_rect, tint);
    resp.on_hover_text(tip)
}

fn menu_row_png(
    ui: &mut egui::Ui,
    assets: &UiAssets,
    key: &str,
    label: &str,
    t: &RustifyTheme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, Rounding::same(0.0), Color32::from_rgb(0x22, 0x26, 0x32));
    }
    let icon_rect = Rect::from_center_size(Pos2::new(rect.left() + 20.0, rect.center().y), Vec2::splat(14.0));
    assets.paint_icon(ui.painter(), key, icon_rect, t.muted);
    ui.painter().text(
        Pos2::new(rect.left() + 36.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        t.text,
    );
    resp
}

fn editor_tile_png(
    ui: &mut egui::Ui,
    assets: &UiAssets,
    key: &str,
    label: &str,
    w: f32,
    h: f32,
    bg: Color32,
    border: Color32,
    accent: Color32,
    text_col: Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hov = resp.hovered();
    let p = ui.painter();
    p.rect_filled(
        rect,
        Rounding::same(5.0),
        if hov { Color32::from_rgb(0x25, 0x2a, 0x38) } else { bg },
    );
    p.rect_stroke(rect, Rounding::same(5.0), Stroke::new(1.0_f32, if hov { accent } else { border }));
    let icon_rect = Rect::from_center_size(Pos2::new(rect.center().x, rect.top() + 22.0), Vec2::splat(20.0));
    assets.paint_icon(p, key, icon_rect, if hov { accent } else { text_col });
    p.text(
        Pos2::new(rect.center().x, rect.bottom() - 18.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.0),
        text_col,
    );
    resp
}

fn setting_toggle_row(ui: &mut egui::Ui, label: &str, on: &mut bool, t: &RustifyTheme) {
    let _ = setting_toggle_row_changed(ui, label, on, t);
}

fn setting_toggle_row_changed(
    ui: &mut egui::Ui,
    label: &str,
    on: &mut bool,
    t: &RustifyTheme,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.5).color(t.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if msi_toggle(ui, on, t.accent).changed() {
                changed = true;
            }
        });
    });
    ui.add_space(10.0);
    changed
}

fn set_always_on_top(enabled: bool) {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        let hwnd = own_foreground_hwnd();
        if !hwnd.is_null() {
            let z = if enabled { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let _ = SetWindowPos(hwnd, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = enabled;
}

/// Resolve our own top-level HWND reliably (works across focus transitions).
#[cfg(target_os = "windows")]
unsafe fn own_foreground_hwnd() -> *mut std::ffi::c_void {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let my_pid = GetCurrentProcessId();
    for hwnd in [GetActiveWindow(), GetForegroundWindow()] {
        if hwnd.is_null() {
            continue;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == my_pid {
            return hwnd;
        }
    }
    std::ptr::null_mut()
}

/// Compute a 2x2 pixel center-pin screen-space clip rect for locked PC-FPS aiming.
/// Eliminates 1000 Hz WM_MOUSEMOVE hover/repaint storms in egui/winit while WM_INPUT stays uncapped
/// and ensures the cursor starts dead-center on Unlock / Alt-peek.
fn compute_screen_clip_rect(video_rect: Rect, scale: f32) -> Option<(i32, i32, i32, i32)> {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
        let hwnd = own_foreground_hwnd();
        if hwnd.is_null() {
            return None;
        }
        let mut cr = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetClientRect(hwnd, &mut cr) == 0 {
            return None;
        }
        let s = scale.max(1.0);
        let l = (video_rect.left() * s).round().clamp(0.0, cr.right as f32) as i32;
        let t = (video_rect.top() * s).round().clamp(0.0, cr.bottom as f32) as i32;
        let r = (video_rect.right() * s).round().clamp(0.0, cr.right as f32) as i32;
        let b = (video_rect.bottom() * s).round().clamp(0.0, cr.bottom as f32) as i32;
        let mut tl = POINT { x: l, y: t };
        let mut br = POINT { x: r, y: b };
        let _ = ClientToScreen(hwnd, &mut tl);
        let _ = ClientToScreen(hwnd, &mut br);
        let cx = (tl.x + br.x) / 2;
        let cy = (tl.y + br.y) / 2;
        Some((cx - 1, cy - 1, cx + 1, cy + 1))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (video_rect, scale);
        None
    }
}

/// Strictly confine the Windows OS cursor inside `want` and verify via `GetClipCursor` + `GetCursorPos`
/// every time so Windows/winit can never silently release the trap behind our back.
fn enforce_screen_clip_rect(want: (i32, i32, i32, i32), video_rect: Rect, scale: f32) -> bool {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Foundation::{POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            ClipCursor, GetClipCursor, GetCursorPos, SetCursorPos,
        };
        let (wl, wt, wr, wb) = want;
        let mut cur_clip = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let needs_clip = GetClipCursor(&mut cur_clip) == 0
            || cur_clip.left != wl
            || cur_clip.top != wt
            || cur_clip.right != wr
            || cur_clip.bottom != wb;

        let mut pt = POINT { x: 0, y: 0 };
        let outside = GetCursorPos(&mut pt) != 0
            && (pt.x < wl || pt.x >= wr || pt.y < wt || pt.y >= wb);
        if outside {
            let cx = (wl + wr) / 2;
            let cy = (wt + wb) / 2;
            let _ = SetCursorPos(cx, cy);
        }

        if needs_clip || outside {
            let rc = RECT {
                left: wl,
                top: wt,
                right: wr,
                bottom: wb,
            };
            let ok = ClipCursor(&rc) != 0;
            if !ok {
                center_cursor_in_video(video_rect, scale);
            }
            return ok;
        }
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (want, video_rect, scale);
        false
    }
}

/// Release any active `ClipCursor` trap cleanly.
fn release_cursor_clip() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor;
        let _ = ClipCursor(std::ptr::null());
    }
}

/// Reset the Windows OS cursor to the exact center of the phone video rect (BlueStacks 5 reset).
fn center_cursor_in_video(video_rect: Rect, scale: f32) {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
        use windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos;
        let hwnd = own_foreground_hwnd();
        if hwnd.is_null() {
            return;
        }
        let s = scale.max(1.0);
        let c = video_rect.center();
        let mut pt = POINT {
            x: (c.x * s).round() as i32,
            y: (c.y * s).round() as i32,
        };
        let _ = ClientToScreen(hwnd, &mut pt);
        let _ = SetCursorPos(pt.x, pt.y);
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (video_rect, scale);
}

impl Drop for HoaqMapRustApp {
    fn drop(&mut self) {
        release_cursor_clip();
    }
}
