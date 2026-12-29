//! High-frequency (>1000 Hz) Win32 Raw Input (`WM_INPUT`) accumulator
//! and single-owner 120 Hz input thread driving the native `AimEngine` over iOS USB HID.

use crate::aim::RawDeltaFilter;
use crate::ios::TouchSender;
use crate::keymap::{
    fill_keys_from_mask, merge_raw_mouse_buttons, poll_win32_key_mask, InputMapper, TouchProfile,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Lock-free accumulated relative hardware deltas from Win32 `WM_INPUT` (zero Windows accel).
/// Move deltas accumulate silently without waking the paced 120 Hz loop; button and wheel edges
/// signal a lock-free Win32 auto-reset event for `<0.1 ms` dispatch.
#[derive(Default)]
pub struct RawMouseAccumulator {
    dx: AtomicI64,
    dy: AtomicI64,
    wheel_delta: AtomicI64,
    mouse_buttons: AtomicU8,
    mouse_buttons_seen: AtomicBool,
    raw_events: AtomicU32,
    #[cfg(target_os = "windows")]
    wake_event: AtomicUsize,
    #[cfg(not(target_os = "windows"))]
    wakeup_thread: Mutex<Option<thread::Thread>>,
}

impl RawMouseAccumulator {
    #[cfg(target_os = "windows")]
    pub fn set_wake_event(&self, handle: usize) {
        self.wake_event.store(handle, Ordering::Release);
    }

    #[cfg(not(target_os = "windows"))]
    pub fn set_wakeup_thread(&self, t: thread::Thread) {
        if let Ok(mut g) = self.wakeup_thread.lock() {
            *g = Some(t);
        }
    }

    pub fn add(&self, dx: i64, dy: i64) {
        if dx != 0 {
            self.dx.fetch_add(dx, Ordering::Relaxed);
        }
        if dy != 0 {
            self.dy.fetch_add(dy, Ordering::Relaxed);
        }
        self.raw_events.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_wheel(&self, delta: i64) {
        if delta != 0 {
            self.wheel_delta.fetch_add(delta, Ordering::Relaxed);
        }
    }

    pub fn take_wheel(&self) -> i64 {
        self.wheel_delta.swap(0, Ordering::AcqRel)
    }

    /// Applies Win32 `RI_MOUSE_*` button down/up flags atomically; returns `true` if bitmask changed.
    pub fn apply_button_flags(&self, flags: u16) -> bool {
        let mut set_mask = 0u8;
        let mut clr_mask = 0u8;
        if (flags & 0x0001) != 0 {
            set_mask |= 1 << 0;
        }
        if (flags & 0x0002) != 0 {
            clr_mask |= 1 << 0;
        }
        if (flags & 0x0004) != 0 {
            set_mask |= 1 << 1;
        }
        if (flags & 0x0008) != 0 {
            clr_mask |= 1 << 1;
        }
        if (flags & 0x0010) != 0 {
            set_mask |= 1 << 2;
        }
        if (flags & 0x0020) != 0 {
            clr_mask |= 1 << 2;
        }
        if (flags & 0x0040) != 0 {
            set_mask |= 1 << 3;
        }
        if (flags & 0x0080) != 0 {
            clr_mask |= 1 << 3;
        }
        if (flags & 0x0100) != 0 {
            set_mask |= 1 << 4;
        }
        if (flags & 0x0200) != 0 {
            clr_mask |= 1 << 4;
        }
        if set_mask == 0 && clr_mask == 0 {
            return false;
        }
        let mut cur = self.mouse_buttons.load(Ordering::Acquire);
        let changed = loop {
            let next = (cur | set_mask) & !clr_mask;
            if next == cur {
                break false;
            }
            match self.mouse_buttons.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break true,
                Err(actual) => cur = actual,
            }
        };
        self.mouse_buttons_seen.store(true, Ordering::Release);
        changed
    }

    pub fn mouse_buttons_if_seen(&self) -> Option<u8> {
        if self.mouse_buttons_seen.load(Ordering::Acquire) {
            Some(self.mouse_buttons.load(Ordering::Acquire))
        } else {
            None
        }
    }

    pub fn has_motion(&self) -> bool {
        self.dx.load(Ordering::Relaxed) != 0 || self.dy.load(Ordering::Relaxed) != 0
    }

    pub fn take_raw_events(&self) -> u32 {
        self.raw_events.swap(0, Ordering::Relaxed)
    }

    pub fn wake(&self) {
        #[cfg(target_os = "windows")]
        unsafe {
            let h = self.wake_event.load(Ordering::Acquire);
            if h != 0 {
                let _ = windows_sys::Win32::System::Threading::SetEvent(
                    h as windows_sys::Win32::Foundation::HANDLE,
                );
            }
        }
        #[cfg(not(target_os = "windows"))]
        if let Ok(g) = self.wakeup_thread.try_lock() {
            if let Some(ref t) = *g {
                t.unpark();
            }
        }
    }

    pub fn take(&self) -> (f64, f64) {
        let dx = self.dx.swap(0, Ordering::AcqRel);
        let dy = self.dy.swap(0, Ordering::AcqRel);
        (dx as f64, dy as f64)
    }

    pub fn clear(&self) {
        self.dx.store(0, Ordering::Release);
        self.dy.store(0, Ordering::Release);
        self.wheel_delta.store(0, Ordering::Release);
    }
}

/// Background thread hosting a hidden `HWND_MESSAGE` window receiving `WM_INPUT` at full hardware rate (1000-8000 Hz).
pub struct RawInputListener {
    accum: Arc<RawMouseAccumulator>,
    stop: Arc<AtomicBool>,
    hwnd_raw: Arc<AtomicUsize>,
    _handle: Option<JoinHandle<()>>,
}

impl RawInputListener {
    pub fn start() -> Self {
        let accum = Arc::new(RawMouseAccumulator::default());
        let stop = Arc::new(AtomicBool::new(false));
        let hwnd_raw = Arc::new(AtomicUsize::new(0));
        let accum_t = Arc::clone(&accum);
        let stop_t = Arc::clone(&stop);
        let hwnd_t = Arc::clone(&hwnd_raw);

        #[cfg(target_os = "windows")]
        let handle = thread::Builder::new()
            .name("wm-input-raw-mouse".to_string())
            .spawn(move || {
                win_raw::run_message_loop(accum_t, stop_t, hwnd_t);
            })
            .ok();

        #[cfg(not(target_os = "windows"))]
        let handle = {
            let _ = (accum_t, stop_t, hwnd_t);
            None
        };

        Self {
            accum,
            stop,
            hwnd_raw,
            _handle: handle,
        }
    }

    pub fn accumulator(&self) -> Arc<RawMouseAccumulator> {
        Arc::clone(&self.accum)
    }
}

impl Drop for RawInputListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(target_os = "windows")]
        unsafe {
            let raw = self.hwnd_raw.load(Ordering::Acquire);
            if raw != 0 {
                let _ = windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                    raw as windows_sys::Win32::Foundation::HWND,
                    windows_sys::Win32::UI::WindowsAndMessaging::WM_QUIT,
                    0,
                    0,
                );
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod win_raw {
    use super::*;
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEMOUSE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG, WM_INPUT, WNDCLASSW,
    };

    thread_local! {
        static TL_ACCUM: RefCell<Option<Arc<RawMouseAccumulator>>> = const { RefCell::new(None) };
    }

    const MOUSE_MOVE_ABSOLUTE: u16 = 0x01;
    const RI_MOUSE_WHEEL_FLAG: u16 = 0x0400;

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_INPUT {
            let mut size = 0u32;
            let hdr_sz = std::mem::size_of::<RAWINPUTHEADER>() as u32;
            let _ = GetRawInputData(
                lparam as HRAWINPUT,
                RID_INPUT,
                ptr::null_mut(),
                &mut size,
                hdr_sz,
            );
            if size > 0 && size <= 256 {
                let mut buf = [0u8; 256];
                let copied = GetRawInputData(
                    lparam as HRAWINPUT,
                    RID_INPUT,
                    buf.as_mut_ptr() as *mut c_void,
                    &mut size,
                    hdr_sz,
                );
                if copied != u32::MAX && copied >= hdr_sz {
                    let ri = &*(buf.as_ptr() as *const RAWINPUT);
                    if ri.header.dwType == RIM_TYPEMOUSE {
                        let m = ri.data.mouse;
                        let flags = m.Anonymous.Anonymous.usButtonFlags;
                        let bdata = m.Anonymous.Anonymous.usButtonData;
                        let rel = (m.usFlags & MOUSE_MOVE_ABSOLUTE) == 0;
                        let dx = if rel { m.lLastX as i64 } else { 0 };
                        let dy = if rel { m.lLastY as i64 } else { 0 };
                        TL_ACCUM.with(|cell| {
                            if let Some(ref acc) = *cell.borrow() {
                                if dx != 0 || dy != 0 {
                                    acc.add(dx, dy);
                                }
                                let btn_changed = acc.apply_button_flags(flags);
                                if (flags & RI_MOUSE_WHEEL_FLAG) != 0 {
                                    acc.add_wheel(bdata as i16 as i64);
                                    acc.wake();
                                } else if btn_changed {
                                    acc.wake();
                                }
                            }
                        });
                    }
                }
            }
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run_message_loop(
        accum: Arc<RawMouseAccumulator>,
        stop: Arc<AtomicBool>,
        hwnd_raw: Arc<AtomicUsize>,
    ) {
        TL_ACCUM.with(|cell| *cell.borrow_mut() = Some(accum));
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            let hinst = GetModuleHandleW(ptr::null());
            let class_name: Vec<u16> = "HoaqMapRustRawInput\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: ptr::null_mut(),
                hCursor: ptr::null_mut(),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                hinst,
                ptr::null(),
            );
            if hwnd.is_null() {
                return;
            }
            hwnd_raw.store(hwnd as usize, Ordering::Release);
            let rid = RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            };
            let _ = RegisterRawInputDevices(
                &rid,
                1,
                std::mem::size_of::<RAWINPUTDEVICE>() as u32,
            );

            let mut msg: MSG = std::mem::zeroed();
            while !stop.load(Ordering::Relaxed) && GetMessageW(&mut msg, hwnd, 0, 0) > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            hwnd_raw.store(0, Ordering::Release);
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub const SCROLL_HOLD_MS: u64 = 32;

/// Single authoritative owner of `InputMapper` shared safely with the UI thread.
pub struct SharedInputState {
    pub profile: Arc<TouchProfile>,
    pub mapper: InputMapper,
    pub active: bool,
    pub focused: bool,
    pub controls_enabled: bool,
    pub unlocked_pointer: Option<(f64, f64)>,
    pub scroll_holds: HashMap<String, Instant>,
    pub touch_tx: Option<TouchSender>,
    pub last_sent: Vec<(u8, bool, u16, u16)>,
}

impl SharedInputState {
    pub fn trigger_scroll_key(&mut self, key: &str) {
        self.scroll_holds.insert(
            key.to_string(),
            Instant::now() + Duration::from_millis(SCROLL_HOLD_MS),
        );
    }

    pub fn collect_active_scroll_keys(&mut self, now: Instant, out: &mut HashSet<String>) {
        self.scroll_holds.retain(|k, deadline| {
            if *deadline > now {
                out.insert(k.clone());
                true
            } else {
                false
            }
        });
    }

    pub fn force_push(&mut self) -> bool {
        let contacts = self.mapper.to_ios_contacts(&self.profile.orientation);
        if contacts != self.last_sent {
            if let Some(ref tx) = self.touch_tx {
                tx.send_snapshot(contacts.clone());
            }
            self.last_sent = contacts;
            true
        } else {
            false
        }
    }
}

/// Dedicated Win32 high-resolution waitable-timer 120 Hz HID dispatch thread consuming uncapped
/// `WM_INPUT` deltas. Press/lift/wheel edges wake immediately via lock-free Win32 event (`<0.1 ms`).
pub struct HighFreqInputLoop {
    shared: Arc<Mutex<SharedInputState>>,
    stop: Arc<AtomicBool>,
    actual_hz: Arc<AtomicU32>,
    raw_hz: Arc<AtomicU32>,
    wake_accum: Arc<RawMouseAccumulator>,
    _handle: Option<JoinHandle<()>>,
}

impl HighFreqInputLoop {
    pub fn start(
        raw_accum: Arc<RawMouseAccumulator>,
        initial_profile: TouchProfile,
    ) -> Self {
        let mapper = InputMapper::new(&initial_profile);
        let shared = Arc::new(Mutex::new(SharedInputState {
            profile: Arc::new(initial_profile),
            mapper,
            active: false,
            focused: true,
            controls_enabled: true,
            unlocked_pointer: None,
            scroll_holds: HashMap::new(),
            touch_tx: None,
            last_sent: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let actual_hz = Arc::new(AtomicU32::new(0));
        let raw_hz = Arc::new(AtomicU32::new(0));

        let sh_t = Arc::clone(&shared);
        let st_t = Arc::clone(&stop);
        let hz_t = Arc::clone(&actual_hz);
        let rhz_t = Arc::clone(&raw_hz);
        let wake_accum = Arc::clone(&raw_accum);

        let handle = thread::Builder::new()
            .name("input-120hz-hid".to_string())
            .spawn(move || {
                #[cfg(target_os = "windows")]
                let (h_timer, h_wake) = unsafe {
                    use std::ffi::c_void;
                    use std::ptr;
                    use windows_sys::Win32::Foundation::HANDLE;
                    use windows_sys::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
                    };
                    #[link(name = "kernel32")]
                    extern "system" {
                        fn CreateEventW(
                            lp_event_attributes: *const c_void,
                            b_manual_reset: i32,
                            b_initial_state: i32,
                            lp_name: *const u16,
                        ) -> HANDLE;
                        fn CreateWaitableTimerExW(
                            lp_timer_attributes: *const c_void,
                            lp_timer_name: *const u16,
                            dw_flags: u32,
                            dw_desired_access: u32,
                        ) -> HANDLE;
                    }
                    const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: u32 = 0x0000_0002;
                    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
                    windows_sys::Win32::Media::timeBeginPeriod(1);
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                    let ev = CreateEventW(ptr::null(), 0, 0, ptr::null());
                    if !ev.is_null() {
                        raw_accum.set_wake_event(ev as usize);
                    }
                    let mut tm = CreateWaitableTimerExW(
                        ptr::null(),
                        ptr::null(),
                        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                        TIMER_ALL_ACCESS,
                    );
                    if tm.is_null() {
                        tm = CreateWaitableTimerExW(ptr::null(), ptr::null(), 0, TIMER_ALL_ACCESS);
                    }
                    (tm, ev)
                };
                #[cfg(not(target_os = "windows"))]
                raw_accum.set_wakeup_thread(thread::current());

                const HID_MOVE_INTERVAL: Duration = Duration::from_micros(8333); // 120 Hz (2:1 harmonic of 60 Hz)
                const IDLE_HEARTBEAT_INTERVAL: Duration = Duration::from_millis(16);

                let mut aim_filter = RawDeltaFilter::new();
                let mut prev_key_mask = 0u64;
                let mut cached_keys = HashSet::<String>::with_capacity(16);
                let mut merged_keys = HashSet::<String>::with_capacity(16);
                let mut pending_aim = false;
                let mut next_tick_deadline = Instant::now() + HID_MOVE_INTERVAL;
                let mut last_move_t = Instant::now();
                let mut last_hb_t = Instant::now();
                let mut hz_t0 = Instant::now();
                let mut diag_t0 = Instant::now();
                let mut hid_sends = 0u32;
                let mut diag_swaps = 0u32;
                let mut diag_lmb_edges = 0u32;
                let mut diag_max_tick_ms = 0.0f32;
                let mut last_tick_wall = Instant::now();
                let mut was_locked_active = false;

                while !st_t.load(Ordering::Relaxed) {
                    let now = Instant::now();
                    let tick_wall_ms = last_tick_wall.elapsed().as_secs_f32() * 1000.0;
                    last_tick_wall = now;
                    if was_locked_active && tick_wall_ms > diag_max_tick_ms {
                        diag_max_tick_ms = tick_wall_ms;
                    }

                    if hz_t0.elapsed() >= Duration::from_millis(500) {
                        let secs = hz_t0.elapsed().as_secs_f64().max(0.001);
                        let raw_cnt = raw_accum.take_raw_events();
                        rhz_t.store((raw_cnt as f64 / secs).round() as u32, Ordering::Relaxed);
                        hz_t.store((hid_sends as f64 / secs).round() as u32, Ordering::Relaxed);
                        hid_sends = 0;
                        hz_t0 = now;
                    }

                    let mut key_mask = poll_win32_key_mask();
                    if let Some(raw_btns) = raw_accum.mouse_buttons_if_seen() {
                        key_mask = merge_raw_mouse_buttons(key_mask, raw_btns);
                    }
                    if key_mask != prev_key_mask {
                        fill_keys_from_mask(key_mask, &mut cached_keys);
                    }
                    let wheel = raw_accum.take_wheel();
                    let lmb_bit = 1u64 << crate::keymap::KEY_BIT_MOUSE_LEFT;
                    if (key_mask ^ prev_key_mask) & lmb_bit != 0 {
                        diag_lmb_edges = diag_lmb_edges.saturating_add(1);
                    }
                    let key_edge = key_mask != prev_key_mask || wheel != 0;
                    let move_due = now + Duration::from_micros(200) >= next_tick_deadline;
                    if move_due {
                        next_tick_deadline += HID_MOVE_INTERVAL;
                        if next_tick_deadline <= now {
                            next_tick_deadline = now + HID_MOVE_INTERVAL;
                        }
                    }
                    let heartbeat_due = last_hb_t.elapsed() >= IDLE_HEARTBEAT_INTERVAL;
                    let has_raw = raw_accum.has_motion();

                    if key_edge || (move_due && (has_raw || pending_aim)) || heartbeat_due {
                        let guard = if key_edge || (move_due && (has_raw || pending_aim)) {
                            let mut g = sh_t.try_lock();
                            if g.is_err() {
                                std::hint::spin_loop();
                                g = sh_t.try_lock();
                            }
                            g.ok()
                        } else {
                            sh_t.try_lock().ok()
                        };
                        if let Some(mut st) = guard {
                            if wheel > 0 {
                                st.trigger_scroll_key("wheel_up");
                            } else if wheel < 0 {
                                st.trigger_scroll_key("wheel_down");
                            }
                            if st.active && st.focused {
                                let profile = Arc::clone(&st.profile);
                                let keys_ref: &HashSet<String> = if st.scroll_holds.is_empty() {
                                    &cached_keys
                                } else {
                                    merged_keys.clear();
                                    merged_keys.extend(cached_keys.iter().cloned());
                                    st.collect_active_scroll_keys(now, &mut merged_keys);
                                    &merged_keys
                                };
                                let locked_active =
                                    st.controls_enabled && st.mapper.locked && !st.mapper.peek;
                                was_locked_active = locked_active;
                                if !st.controls_enabled {
                                    aim_filter.reset();
                                    let _ = raw_accum.take();
                                    pending_aim = false;
                                    let ptr = st.unlocked_pointer;
                                    st.mapper.update_unlocked_pointer(ptr);
                                    let empty = HashSet::new();
                                    st.mapper.update_keys(&profile, &empty, (0.0, 0.0));
                                    last_move_t = now;
                                    last_hb_t = now;
                                } else if locked_active {
                                    // Always drain accumulated raw deltas on key/LMB edges too, so a click
                                    // mid-flick never emits a stationary Look frame with a fresh timestamp.
                                    let dt =
                                        last_move_t.elapsed().as_secs_f64().clamp(0.001, 0.05);
                                    let (rdx, rdy) = raw_accum.take();
                                    let (sdx, sdy) = aim_filter.filter(
                                        rdx,
                                        rdy,
                                        profile.look.smoothing,
                                        dt,
                                    );
                                    st.mapper.update_keys(&profile, keys_ref, (sdx, sdy));
                                    pending_aim = st.mapper.has_pending_aim();
                                    diag_swaps = diag_swaps
                                        .saturating_add(st.mapper.take_aim_swaps());
                                    if move_due || heartbeat_due || rdx != 0.0 || rdy != 0.0 {
                                        last_move_t = now;
                                        last_hb_t = now;
                                    }
                                } else {
                                    aim_filter.reset();
                                    let _ = raw_accum.take();
                                    pending_aim = false;
                                    let ptr = st.unlocked_pointer;
                                    st.mapper.update_unlocked_pointer(ptr);
                                    st.mapper.update_keys(&profile, keys_ref, (0.0, 0.0));
                                    last_move_t = now;
                                    last_hb_t = now;
                                }
                                if st.force_push() {
                                    hid_sends += 1;
                                }
                                prev_key_mask = key_mask;
                            } else {
                                was_locked_active = false;
                                aim_filter.reset();
                                let _ = raw_accum.take();
                                pending_aim = false;
                                st.scroll_holds.clear();
                                prev_key_mask = key_mask;
                            }
                        }
                    }

                    if diag_t0.elapsed() >= Duration::from_secs(5) {
                        if was_locked_active {
                            let lmb_down = (prev_key_mask & (1u64 << crate::keymap::KEY_BIT_MOUSE_LEFT)) != 0;
                            eprintln!(
                                "[raw_input] locked raw_hz={} hid_hz={} swaps={} lmb_edges={} lmb_down={} max_tick_ms={:.2}",
                                rhz_t.load(Ordering::Relaxed),
                                hz_t.load(Ordering::Relaxed),
                                diag_swaps,
                                diag_lmb_edges,
                                lmb_down as u8,
                                diag_max_tick_ms
                            );
                        }
                        diag_swaps = 0;
                        diag_lmb_edges = 0;
                        diag_max_tick_ms = 0.0;
                        diag_t0 = now;
                    }

                    let rem = next_tick_deadline.saturating_duration_since(Instant::now());
                    #[cfg(target_os = "windows")]
                    unsafe {
                        use windows_sys::Win32::System::Threading::{
                            SetWaitableTimer, WaitForMultipleObjects,
                        };
                        if !h_timer.is_null() && !h_wake.is_null() {
                            let due_100ns = -((rem.as_nanos() / 100).max(1000) as i64);
                            let _ = SetWaitableTimer(
                                h_timer,
                                &due_100ns,
                                0,
                                None,
                                std::ptr::null(),
                                0,
                            );
                            let handles = [h_timer, h_wake];
                            let _ = WaitForMultipleObjects(2, handles.as_ptr(), 0, 10);
                        } else {
                            thread::park_timeout(rem.min(HID_MOVE_INTERVAL));
                        }
                    }
                    #[cfg(not(target_os = "windows"))]
                    thread::park_timeout(rem.min(HID_MOVE_INTERVAL));
                }

                #[cfg(target_os = "windows")]
                unsafe {
                    use windows_sys::Win32::Foundation::CloseHandle;
                    raw_accum.set_wake_event(0);
                    if !h_timer.is_null() {
                        let _ = CloseHandle(h_timer);
                    }
                    if !h_wake.is_null() {
                        let _ = CloseHandle(h_wake);
                    }
                    windows_sys::Win32::Media::timeEndPeriod(1);
                }
            })
            .ok();

        Self {
            shared,
            stop,
            actual_hz,
            raw_hz,
            wake_accum,
            _handle: handle,
        }
    }

    pub fn shared(&self) -> Arc<Mutex<SharedInputState>> {
        Arc::clone(&self.shared)
    }

    pub fn measured_hz(&self) -> u32 {
        self.actual_hz.load(Ordering::Relaxed)
    }

    pub fn raw_mouse_hz(&self) -> u32 {
        self.raw_hz.load(Ordering::Relaxed)
    }
}

impl Drop for HighFreqInputLoop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake_accum.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_raw_mouse_accumulator_atomic_drain() {
        let acc = RawMouseAccumulator::default();
        acc.add(5, -3);
        acc.add(2, 7);
        assert_eq!(acc.take(), (7.0, 4.0));
        assert_eq!(acc.take(), (0.0, 0.0));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_win64_rawinput_mouse_layout() {
        use std::mem::{offset_of, size_of};
        use windows_sys::Win32::UI::Input::{RAWINPUT, RAWINPUTHEADER, RAWMOUSE};
        assert_eq!(size_of::<RAWINPUTHEADER>(), 24);
        assert_eq!(size_of::<RAWMOUSE>(), 24);
        assert_eq!(offset_of!(RAWINPUT, data), 24);
        assert_eq!(offset_of!(RAWMOUSE, usFlags), 0);
        assert_eq!(offset_of!(RAWMOUSE, lLastX), 12);
        assert_eq!(offset_of!(RAWMOUSE, lLastY), 16);
    }
}
