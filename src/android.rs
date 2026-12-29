use crate::ffmpeg::{DecodedVideoFrame, FfmpegLibs, VideoDecoder};
use crate::paths::RuntimePaths;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::io::{BufWriter, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct AndroidDeviceInfo {
    pub serial: String,
    pub model: String,
}

#[derive(Debug, Clone)]
pub enum AndroidEvent {
    Status(String),
    Size { width: u32, height: u32 },
    VideoFrame(DecodedVideoFrame),
    Disconnected(String),
}

enum AdbCmd {
    TouchDown(i32, i32),
    TouchMove(i32, i32),
    TouchUp(i32, i32),
    KeyEvent(i32),
    Shutdown,
}

pub fn list_android_devices(paths: &RuntimePaths) -> Vec<AndroidDeviceInfo> {
    if !paths.adb_exe.exists() {
        return Vec::new();
    }
    let mut cmd = Command::new(&paths.adb_exe);
    cmd.args(["devices", "-l"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut list = Vec::new();
    for line in txt.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state) = parts.next() else {
            continue;
        };
        if state != "device" {
            continue;
        }
        let mut model = serial.to_string();
        for tok in parts {
            if let Some(m) = tok.strip_prefix("model:") {
                model = m.replace('_', " ");
                break;
            }
        }
        list.push(AndroidDeviceInfo {
            serial: serial.to_string(),
            model,
        });
    }
    list
}

fn query_wm_size(adb: &std::path::Path, serial: &str) -> (u32, u32) {
    let mut cmd = Command::new(adb);
    cmd.args(["-s", serial, "shell", "wm", "size"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(out) = cmd.output() else {
        return (1080, 2400);
    };
    let txt = String::from_utf8_lossy(&out.stdout);
    for prefix in ["Override size:", "Physical size:"] {
        for line in txt.lines() {
            if let Some(rest) = line.trim().strip_prefix(prefix) {
                let mut xy = rest.trim().split('x');
                if let (Some(w), Some(h)) = (xy.next(), xy.next()) {
                    if let (Ok(wi), Ok(hi)) = (w.parse::<u32>(), h.parse::<u32>()) {
                        return (wi, hi);
                    }
                }
            }
        }
    }
    (1080, 2400)
}

pub struct AndroidSession {
    stop_flag: Arc<AtomicBool>,
    cmd_tx: Sender<AdbCmd>,
    pub event_rx: Receiver<AndroidEvent>,
    pub screen_w: u32,
    pub screen_h: u32,
    down_slot: bool,
    last_move_sent: Instant,
}

impl AndroidSession {
    pub fn start(
        paths: &RuntimePaths,
        libs: Arc<FfmpegLibs>,
        serial: String,
    ) -> Result<Self, String> {
        if !paths.adb_exe.exists() {
            return Err("Không tìm thấy adb.exe".to_string());
        }
        let adb = paths.adb_exe.clone();
        let (screen_w, screen_h) = query_wm_size(&adb, &serial);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let (event_tx, event_rx) = bounded::<AndroidEvent>(16);
        let (cmd_tx, cmd_rx) = bounded::<AdbCmd>(128);

        let _ = event_tx.try_send(AndroidEvent::Size {
            width: screen_w,
            height: screen_h,
        });

        // Persistent `adb shell` stdin pipe for fast touch & key injection
        let stop_in = Arc::clone(&stop_flag);
        let adb_in = adb.clone();
        let ser_in = serial.clone();
        thread::Builder::new()
            .name("adb-input".to_string())
            .spawn(move || {
                let mut cmd = Command::new(&adb_in);
                cmd.args(["-s", &ser_in, "shell"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                let Ok(mut child) = cmd.spawn() else {
                    return;
                };
                if let Some(stdin) = child.stdin.take() {
                    let mut w = BufWriter::new(stdin);
                    while !stop_in.load(Ordering::Relaxed) {
                        let c = match cmd_rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(m) => m,
                            Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                        };
                        let line = match c {
                            AdbCmd::TouchDown(x, y) => {
                                format!("input motionevent DOWN {x} {y}\n")
                            }
                            AdbCmd::TouchMove(x, y) => {
                                format!("input motionevent MOVE {x} {y}\n")
                            }
                            AdbCmd::TouchUp(x, y) => {
                                format!("input motionevent UP {x} {y}\n")
                            }
                            AdbCmd::KeyEvent(k) => format!("input keyevent {k}\n"),
                            AdbCmd::Shutdown => break,
                        };
                        if w.write_all(line.as_bytes()).is_err() || w.flush().is_err() {
                            break;
                        }
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            })
            .map_err(|e| format!("spawn adb-input failed: {e}"))?;

        // Video thread: `adb exec-out screenrecord --output-format=h264 --bit-rate 8000000 -`
        let stop_v = Arc::clone(&stop_flag);
        thread::Builder::new()
            .name("adb-video".to_string())
            .spawn(move || {
                let mut vdec = match VideoDecoder::new(Arc::clone(&libs), "h264") {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = event_tx.try_send(AndroidEvent::Disconnected(e));
                        return;
                    }
                };
                while !stop_v.load(Ordering::Relaxed) {
                    let _ = event_tx.try_send(AndroidEvent::Status(
                        "Đang mở luồng H.264 Android (ADB screenrecord)...".to_string(),
                    ));
                    let mut cmd = Command::new(&adb);
                    cmd.args([
                        "-s",
                        &serial,
                        "exec-out",
                        "screenrecord",
                        "--output-format=h264",
                        "--bit-rate",
                        "8000000",
                        "-",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    let Ok(mut child): Result<Child, _> = cmd.spawn() else {
                        let _ = event_tx.try_send(AndroidEvent::Disconnected(
                            "Không chạy được screenrecord trên thiết bị Android".to_string(),
                        ));
                        return;
                    };
                    if let Some(mut stdout) = child.stdout.take() {
                        let mut buf = [0u8; 32 * 1024];
                        let mut pending = Vec::with_capacity(128 * 1024);
                        let mut got_any = false;
                        while !stop_v.load(Ordering::Relaxed) {
                            match stdout.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => {
                                    got_any = true;
                                    pending.extend_from_slice(&buf[..n]);
                                    if pending.len() >= 1024 {
                                        if let Ok(frames) = vdec.decode_annexb(&pending) {
                                            for f in frames {
                                                let _ = event_tx.try_send(AndroidEvent::VideoFrame(f));
                                            }
                                        }
                                        pending.clear();
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                        if !got_any && !stop_v.load(Ordering::Relaxed) {
                            let _ = child.kill();
                            let _ = child.wait();
                            let _ = event_tx.try_send(AndroidEvent::Disconnected(
                                "Thiết bị Android không trả dữ liệu screenrecord".to_string(),
                            ));
                            return;
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    if stop_v.load(Ordering::Relaxed) {
                        break;
                    }
                }
                let _ = event_tx.try_send(AndroidEvent::Disconnected(
                    "Đã ngắt kết nối Android".to_string(),
                ));
            })
            .map_err(|e| format!("spawn adb-video failed: {e}"))?;

        Ok(Self {
            stop_flag,
            cmd_tx,
            event_rx,
            screen_w,
            screen_h,
            down_slot: false,
            last_move_sent: Instant::now(),
        })
    }

    pub fn update_size(&mut self, w: u32, h: u32) {
        if w > 0 && h > 0 {
            self.screen_w = w;
            self.screen_h = h;
        }
    }

    pub fn apply_normalized_pointer(&mut self, down: Option<(f64, f64)>) {
        match down {
            Some((u, v)) => {
                let x = (u.clamp(0.0, 1.0) * (self.screen_w as f64 - 1.0)).round() as i32;
                let y = (v.clamp(0.0, 1.0) * (self.screen_h as f64 - 1.0)).round() as i32;
                if !self.down_slot {
                    self.down_slot = true;
                    let _ = self.cmd_tx.try_send(AdbCmd::TouchDown(x, y));
                    self.last_move_sent = Instant::now();
                } else if self.last_move_sent.elapsed() >= Duration::from_millis(14) {
                    let _ = self.cmd_tx.try_send(AdbCmd::TouchMove(x, y));
                    self.last_move_sent = Instant::now();
                }
            }
            None => {
                if self.down_slot {
                    self.down_slot = false;
                    let _ = self.cmd_tx.try_send(AdbCmd::TouchUp(0, 0));
                }
            }
        }
    }

    pub fn send_keyevent(&self, keycode: i32) {
        let _ = self.cmd_tx.try_send(AdbCmd::KeyEvent(keycode));
    }
}

impl Drop for AndroidSession {
    fn drop(&mut self) {
        let _ = self.cmd_tx.try_send(AdbCmd::Shutdown);
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}
