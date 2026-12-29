use crate::ffmpeg::{DecodedVideoFrame, FfmpegLibs};
use crate::paths::RuntimePaths;
use crossbeam_channel::{bounded, Receiver};
use serde::Deserialize;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

const KIND_STATUS_JSON: u8 = 0x03;

const CMD_TOUCH_SNAPSHOT: u8 = 0x10;
const CMD_KEYBOARD: u8 = 0x11;
const CMD_HW_BUTTON: u8 = 0x12;
const CMD_FORCE_IDR: u8 = 0x13;
const CMD_ROTATE: u8 = 0x14;
const CMD_SHUTDOWN: u8 = 0x1F;

#[derive(Debug, Clone, Deserialize)]
pub struct IosDeviceInfo {
    pub serial: String,
    pub connection: String,
}

#[derive(Debug, Clone)]
pub enum IosEvent {
    Status {
        state: String,
        detail: String,
        orientation: Option<String>,
        screen_w: Option<u32>,
        screen_h: Option<u32>,
        mbps: Option<f32>,
        #[allow(dead_code)]
        qt_usb: Option<bool>,
    },
    #[allow(dead_code)]
    VideoFrame(DecodedVideoFrame),
    Disconnected(String),
}

#[derive(Debug, Clone)]
pub enum OutCmd {
    TouchSnapshot(Vec<(u8, bool, u16, u16)>),
    Keyboard(Vec<u8>),
    HwButton { page: u16, code: u16, down: bool },
    ForceIdr,
    Rotate(String),
    Shutdown,
}

const MAX_MAILBOX_EDGES: usize = 24;

#[derive(Default)]
struct TouchMailboxInner {
    other_cmds: VecDeque<OutCmd>,
    edges: VecDeque<Vec<(u8, bool, u16, u16)>>,
    latest_move: Option<Vec<(u8, bool, u16, u16)>>,
    last_enqueued_mask: u8,
    has_enqueued: bool,
    closed: bool,
}

/// Zero-queue 1-slot move mailbox with edge-preserving press/lift/ping-pong queue.
/// Consecutive moves sharing the same `touch_down_mask` ALWAYS overwrite `latest_move`
/// so stale pointer samples can never pile up behind USB/Python/HTTP2 latency.
#[derive(Clone, Default)]
pub struct TouchMailbox {
    inner: Arc<(Mutex<TouchMailboxInner>, Condvar)>,
}

impl TouchMailbox {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_touch(&self, contacts: Vec<(u8, bool, u16, u16)>) {
        let mask = touch_down_mask(&contacts);
        let (lock, cvar) = &*self.inner;
        let Ok(mut st) = lock.lock() else {
            return;
        };
        if st.closed {
            return;
        }
        if st.has_enqueued && mask == st.last_enqueued_mask {
            st.latest_move = Some(contacts);
        } else {
            if let Some(prev_move) = st.latest_move.take() {
                if st.edges.len() >= MAX_MAILBOX_EDGES {
                    st.edges.pop_front();
                }
                st.edges.push_back(prev_move);
            }
            if st.edges.len() >= MAX_MAILBOX_EDGES {
                st.edges.pop_front();
            }
            st.edges.push_back(contacts);
            st.last_enqueued_mask = mask;
            st.has_enqueued = true;
        }
        cvar.notify_one();
    }

    pub fn push_cmd(&self, cmd: OutCmd) {
        let (lock, cvar) = &*self.inner;
        let Ok(mut st) = lock.lock() else {
            return;
        };
        if matches!(cmd, OutCmd::Shutdown) {
            st.closed = true;
        }
        st.other_cmds.push_back(cmd);
        cvar.notify_one();
    }

    pub fn pop_next(&self, timeout: Duration) -> Option<OutCmd> {
        let (lock, cvar) = &*self.inner;
        let mut st = lock.lock().ok()?;
        let has_item = |s: &TouchMailboxInner| {
            !s.other_cmds.is_empty() || !s.edges.is_empty() || s.latest_move.is_some()
        };
        if !has_item(&st) && !st.closed {
            let (guard, _) = cvar.wait_timeout(st, timeout).ok()?;
            st = guard;
        }
        if let Some(cmd) = st.other_cmds.pop_front() {
            return Some(cmd);
        }
        if let Some(edge) = st.edges.pop_front() {
            return Some(OutCmd::TouchSnapshot(edge));
        }
        if let Some(mv) = st.latest_move.take() {
            return Some(OutCmd::TouchSnapshot(mv));
        }
        None
    }
}

pub fn list_ios_devices(paths: &RuntimePaths) -> Vec<IosDeviceInfo> {
    if !paths.ios_python_exe.exists() || !paths.ios_worker_py.exists() {
        return Vec::new();
    }
    let mut cmd = Command::new(&paths.ios_python_exe);
    cmd.arg("-B")
        .arg(&paths.ios_worker_py)
        .arg("--sp")
        .arg(&paths.ios_sp_dir)
        .arg("--list")
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    serde_json::from_slice(&out.stdout).unwrap_or_default()
}

/// Single-slot zero-lag video frame mailbox (decoder overwrites with freshest frame immediately).
#[derive(Clone, Default)]
pub struct LatestFrameSlot {
    inner: Arc<Mutex<Option<DecodedVideoFrame>>>,
}

impl LatestFrameSlot {
    pub fn store(&self, frame: DecodedVideoFrame) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(frame);
        }
    }

    pub fn take(&self) -> Option<DecodedVideoFrame> {
        self.inner.lock().ok().and_then(|mut g| g.take())
    }
}

pub struct IosSession {
    stop_flag: Arc<AtomicBool>,
    cmd_tx: TouchMailbox,
    pub event_rx: Receiver<IosEvent>,
    pub latest_frame: LatestFrameSlot,
    child_slot: Arc<Mutex<Option<Child>>>,
}

impl IosSession {
    /// Start pure QuickTime USB (`Valeria` MI_02 video + `eat!` LPCM audio) paired with
    /// the lightweight `--hid-only` USB touch/keyboard channel (no CoreDevice video).
    pub fn start(
        paths: &RuntimePaths,
        libs: Arc<FfmpegLibs>,
        udid: Option<String>,
        audio_push: Arc<dyn Fn(u32, &[f32]) + Send + Sync>,
        repaint_cb: Arc<dyn Fn() + Send + Sync>,
        qt_mode: crate::qt_usb::QtDisplayMode,
    ) -> Result<Self, String> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (event_tx, event_rx) = bounded::<IosEvent>(32);
        let cmd_tx = TouchMailbox::new();
        let cmd_rx = cmd_tx.clone();
        let latest_frame = LatestFrameSlot::default();

        let (hid_go_tx, hid_go_rx) = bounded::<bool>(1);
        let qt_stop = Arc::clone(&stop_flag);
        let qt_tx = event_tx.clone();
        let qt_libs = Arc::clone(&libs);
        let qt_audio = Arc::clone(&audio_push);
        let qt_frame = latest_frame.clone();
        let hid_go_tx_cwpa = hid_go_tx.clone();
        let hid_go_tx_end = hid_go_tx;

        thread::Builder::new()
            .name("ios-qt-usb-video".to_string())
            .spawn(move || {
                let res = crate::qt_usb::run_qt_usb_video(
                    qt_libs,
                    qt_stop.clone(),
                    qt_tx.clone(),
                    qt_frame,
                    qt_mode,
                    qt_audio,
                    repaint_cb,
                    move || {
                        let _ = hid_go_tx_cwpa.try_send(true);
                    },
                );
                let _ = hid_go_tx_end.try_send(false);
                if let Err(err) = res {
                    let _ = qt_tx.send_timeout(
                        IosEvent::Status {
                            state: "error".to_string(),
                            detail: err.clone(),
                            orientation: None,
                            screen_w: None,
                            screen_h: None,
                            mbps: None,
                            qt_usb: Some(true),
                        },
                        Duration::from_millis(200),
                    );
                    if !qt_stop.load(Ordering::Relaxed) {
                        qt_stop.store(true, Ordering::Relaxed);
                        let _ = qt_tx.send_timeout(
                            IosEvent::Disconnected(err),
                            Duration::from_millis(500),
                        );
                    }
                }
            })
            .map_err(|e| format!("spawn qt_usb thread failed: {e}"))?;

        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("TCP bind failed: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr failed: {e}"))?
            .port();
        let _ = listener.set_nonblocking(true);

        let py_exe = paths.ios_python_exe.clone();
        let worker_py = paths.ios_worker_py.clone();
        let sp_dir = paths.ios_sp_dir.clone();
        let udid_c = udid;
        let stop_c = Arc::clone(&stop_flag);
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let child_slot_t = Arc::clone(&child_slot);

        thread::Builder::new()
            .name("ios-hid-only-io".to_string())
            .spawn(move || {
                let go = loop {
                    if stop_c.load(Ordering::Relaxed) {
                        return;
                    }
                    match hid_go_rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(flag) => break flag,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break false,
                    }
                };
                if !go || stop_c.load(Ordering::Relaxed) {
                    return;
                }

                let mut cmd = Command::new(&py_exe);
                cmd.arg("-B")
                    .arg(&worker_py)
                    .arg("--sp")
                    .arg(&sp_dir)
                    .arg("--tcp-port")
                    .arg(port.to_string())
                    .arg("--audio")
                    .arg("0")
                    .arg("--hid-only")
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                if let Some(ref u) = udid_c {
                    cmd.arg("--udid").arg(u);
                }
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                }
                let Ok(mut child) = cmd.spawn() else {
                    let _ = event_tx.try_send(IosEvent::Status {
                        state: "info".to_string(),
                        detail: "Không khởi chạy được HID worker (vẫn đang chiếu QuickTime USB)"
                            .to_string(),
                        orientation: None,
                        screen_w: None,
                        screen_h: None,
                        mbps: None,
                        qt_usb: Some(true),
                    });
                    return;
                };

                let stderr_tail: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
                if let Some(err_pipe) = child.stderr.take() {
                    let tail_c = Arc::clone(&stderr_tail);
                    let _ = thread::Builder::new()
                        .name("ios-worker-stderr".to_string())
                        .spawn(move || {
                            let reader = BufReader::new(err_pipe);
                            for line in reader.lines().map_while(Result::ok) {
                                let trimmed = line.trim();
                                if !trimmed.is_empty() {
                                    eprintln!("[ios_worker] {trimmed}");
                                    if let Ok(mut buf) = tail_c.lock() {
                                        *buf = trimmed.to_string();
                                    }
                                }
                            }
                        });
                }
                if let Ok(mut slot) = child_slot_t.lock() {
                    *slot = Some(child);
                }

                let mut stream: Option<TcpStream> = None;
                for _ in 0..80 {
                    if stop_c.load(Ordering::Relaxed) {
                        return;
                    }
                    match listener.accept() {
                        Ok((s, _)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_nodelay(true);
                            let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
                            stream = Some(s);
                            break;
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(50));
                        }
                        Err(e) => {
                            eprintln!("[ios_hid] accept error: {e}");
                            return;
                        }
                    }
                }
                let Some(mut reader) = stream else {
                    eprintln!("[ios_hid] worker did not connect");
                    return;
                };
                let Ok(mut writer) = reader.try_clone() else {
                    return;
                };

                let stop_w = Arc::clone(&stop_c);
                let writer_handle = thread::Builder::new()
                    .name("ios-hid-tx".to_string())
                    .spawn(move || {
                        while !stop_w.load(Ordering::Relaxed) {
                            let Some(latest_msg) = cmd_rx.pop_next(Duration::from_millis(50)) else {
                                continue;
                            };
                            if matches!(latest_msg, OutCmd::Shutdown) {
                                let _ = write_cmd(&mut writer, latest_msg);
                                break;
                            }
                            if write_cmd(&mut writer, latest_msg).is_err() {
                                break;
                            }
                        }
                    });

                let mut hdr = [0u8; 5];
                while !stop_c.load(Ordering::Relaxed) {
                    match read_exact_timeout(&mut reader, &mut hdr, &stop_c) {
                        Ok(true) => {}
                        _ => break,
                    }
                    let kind = hdr[0];
                    let len = u32::from_le_bytes([hdr[1], hdr[2], hdr[3], hdr[4]]) as usize;
                    if len > 16 * 1024 * 1024 {
                        break;
                    }
                    let mut payload = vec![0u8; len];
                    if len > 0 {
                        match read_exact_timeout(&mut reader, &mut payload, &stop_c) {
                            Ok(true) => {}
                            _ => break,
                        }
                    }
                    if kind == KIND_STATUS_JSON {
                        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&payload) {
                            let state = v
                                .get("state")
                                .and_then(|x| x.as_str())
                                .unwrap_or("info")
                                .to_string();
                            let detail = v
                                .get("detail")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            let orientation = v
                                .get("orientation")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string());
                            let screen_w = v
                                .get("screen_w")
                                .and_then(|x| x.as_u64())
                                .map(|n| n as u32);
                            let screen_h = v
                                .get("screen_h")
                                .and_then(|x| x.as_u64())
                                .map(|n| n as u32);
                            let _ = event_tx.try_send(IosEvent::Status {
                                state,
                                detail,
                                orientation,
                                screen_w,
                                screen_h,
                                mbps: None,
                                qt_usb: Some(true),
                            });
                        }
                    }
                }

                if let Ok(buf) = stderr_tail.lock() {
                    if !buf.is_empty() && !stop_c.load(Ordering::Relaxed) {
                        eprintln!("[ios_hid] exited with stderr: {}", buf.as_str());
                    }
                }
                if let Ok(h) = writer_handle {
                    let _ = h.join();
                }
            })
            .map_err(|e| format!("spawn ios hid thread failed: {e}"))?;

        Ok(Self {
            stop_flag,
            cmd_tx,
            event_rx,
            latest_frame,
            child_slot,
        })
    }

    /// Returns a cloneable sender handle for the dedicated paced input thread.
    pub fn touch_sender(&self) -> TouchSender {
        TouchSender {
            tx: self.cmd_tx.clone(),
        }
    }

    #[allow(dead_code)]
    pub fn send_touch_snapshot(&self, contacts: Vec<(u8, bool, u16, u16)>) {
        self.cmd_tx.push_touch(contacts);
    }

    #[allow(dead_code)]
    pub fn send_keyboard(&self, usages: Vec<u8>) {
        self.cmd_tx.push_cmd(OutCmd::Keyboard(usages));
    }

    pub fn send_hw_button(&self, page: u16, code: u16) {
        self.cmd_tx.push_cmd(OutCmd::HwButton {
            page,
            code,
            down: true,
        });
        self.cmd_tx.push_cmd(OutCmd::HwButton {
            page,
            code,
            down: false,
        });
    }

    pub fn force_idr(&self) {
        self.cmd_tx.push_cmd(OutCmd::ForceIdr);
    }

    pub fn rotate(&self, direction: &str) {
        self.cmd_tx.push_cmd(OutCmd::Rotate(direction.to_string()));
    }
}

pub fn touch_down_mask(contacts: &[(u8, bool, u16, u16)]) -> u8 {
    let mut mask = 0u8;
    for &(cid, down, _, _) in contacts {
        if down && cid < 8 {
            mask |= 1u8 << cid;
        }
    }
    mask
}

/// Edge-preserving helper used by tests & writer loop: collapses consecutive move frames
/// sharing the same `touch_down_mask`, preserving every press/lift edge in order.
#[allow(dead_code)]
pub fn coalesce_touch_edges(batch: Vec<Vec<(u8, bool, u16, u16)>>) -> Vec<Vec<(u8, bool, u16, u16)>> {
    let mut out: Vec<Vec<(u8, bool, u16, u16)>> = Vec::new();
    for snap in batch {
        let mask = touch_down_mask(&snap);
        if let Some(prev) = out.last_mut() {
            if touch_down_mask(prev) == mask {
                *prev = snap;
                continue;
            }
        }
        out.push(snap);
    }
    out
}

#[derive(Clone)]
pub struct TouchSender {
    tx: TouchMailbox,
}

impl TouchSender {
    pub fn send_snapshot(&self, contacts: Vec<(u8, bool, u16, u16)>) {
        self.tx.push_touch(contacts);
    }
}

fn write_cmd(writer: &mut TcpStream, msg: OutCmd) -> std::io::Result<()> {
    let (op, body): (u8, Vec<u8>) = match msg {
        OutCmd::TouchSnapshot(contacts) => {
            let cnt = contacts.len().min(5);
            let mut b = Vec::with_capacity(1 + cnt * 6);
            b.push(cnt as u8);
            for (cid, down, x, y) in contacts.into_iter().take(5) {
                b.push(cid);
                b.push(if down { 1 } else { 0 });
                b.extend_from_slice(&x.to_le_bytes());
                b.extend_from_slice(&y.to_le_bytes());
            }
            (CMD_TOUCH_SNAPSHOT, b)
        }
        OutCmd::Keyboard(usages) => {
            let cnt = usages.len().min(32);
            let mut b = Vec::with_capacity(1 + cnt);
            b.push(cnt as u8);
            b.extend_from_slice(&usages[..cnt]);
            (CMD_KEYBOARD, b)
        }
        OutCmd::HwButton { page, code, down } => {
            let mut b = Vec::with_capacity(5);
            b.extend_from_slice(&page.to_le_bytes());
            b.extend_from_slice(&code.to_le_bytes());
            b.push(if down { 1 } else { 0 });
            (CMD_HW_BUTTON, b)
        }
        OutCmd::ForceIdr => (CMD_FORCE_IDR, Vec::new()),
        OutCmd::Rotate(dir) => (CMD_ROTATE, dir.into_bytes()),
        OutCmd::Shutdown => {
            let mut hdr = [0u8; 5];
            hdr[0] = CMD_SHUTDOWN;
            writer.write_all(&hdr)?;
            writer.flush()?;
            return Ok(());
        }
    };
    let mut pkt = Vec::with_capacity(5 + body.len());
    pkt.push(op);
    pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
    pkt.extend_from_slice(&body);
    writer.write_all(&pkt)?;
    writer.flush()
}

impl Drop for IosSession {
    fn drop(&mut self) {
        self.cmd_tx.push_cmd(OutCmd::Shutdown);
        self.stop_flag.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(80));
        if let Ok(mut slot) = self.child_slot.lock() {
            if let Some(mut c) = slot.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

fn read_exact_timeout(
    stream: &mut TcpStream,
    buf: &mut [u8],
    stop: &AtomicBool,
) -> Result<bool, String> {
    let mut filled = 0;
    while filled < buf.len() {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => return Err(format!("Mất kết nối iOS HID worker: {e}")),
        }
    }
    Ok(true)
}
