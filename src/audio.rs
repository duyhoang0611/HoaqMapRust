use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, Stream, StreamConfig};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

// Max ring headroom scaled dynamically with output sample rate (e.g. 80 ms @ 96 kHz stereo = 15360 samples)
const MAX_RING_MS: usize = 80;
const TARGET_BUFFER_MS: u32 = 10;

pub struct AudioEngine {
    ring: Arc<Mutex<VecDeque<f32>>>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    output_sample_rate: Arc<AtomicU32>,
    _output_stream: Option<Stream>,
    #[allow(dead_code)]
    input_stream: Option<Stream>,
    #[allow(dead_code)]
    pub active_input_name: Option<String>,
    pub output_device_name: String,
    pub output_buffer_ms: u32,
    pub last_error: Option<String>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let mut engine = Self {
            ring: Arc::new(Mutex::new(VecDeque::with_capacity(96_000 * 2 * MAX_RING_MS / 1000))),
            volume_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            muted: Arc::new(AtomicBool::new(false)),
            output_sample_rate: Arc::new(AtomicU32::new(48_000)),
            _output_stream: None,
            input_stream: None,
            active_input_name: None,
            output_device_name: "Mặc định".to_string(),
            output_buffer_ms: TARGET_BUFFER_MS,
            last_error: None,
        };
        engine.select_output_device(None);
        engine
    }

    pub fn list_output_devices() -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devices) = host.output_devices() else {
            return Vec::new();
        };
        devices.filter_map(|d| d.name().ok()).collect()
    }

    pub fn select_output_device(&mut self, device_name: Option<&str>) {
        self._output_stream = None;
        self.last_error = None;
        if let Ok(mut q) = self.ring.lock() {
            q.clear();
        }

        let host = cpal::default_host();
        let device_opt = match device_name {
            Some(target) => host
                .output_devices()
                .ok()
                .and_then(|mut ds| ds.find(|d| d.name().ok().as_deref() == Some(target))),
            None => host.default_output_device(),
        };

        let Some(device) = device_opt else {
            self.last_error = Some("Không tìm thấy thiết bị xuất âm thanh".to_string());
            return;
        };
        if let Ok(name) = device.name() {
            self.output_device_name = name;
        }
        let config = match device.default_output_config() {
            Ok(c) => c,
            Err(e) => {
                self.last_error = Some(format!("Audio config error: {e}"));
                return;
            }
        };

        let sr = config.sample_rate().0;
        self.output_sample_rate.store(sr, Ordering::Relaxed);
        let channels = config.channels() as usize;
        let sample_format = config.sample_format();
        let mut fixed_cfg: StreamConfig = config.clone().into();
        let low_frames = ((sr * TARGET_BUFFER_MS) / 1000).clamp(128, 1024);
        fixed_cfg.buffer_size = BufferSize::Fixed(low_frames);
        let default_cfg: StreamConfig = config.into();

        let try_open = |cfg: &StreamConfig| -> Result<Stream, cpal::BuildStreamError> {
            let ring_c = Arc::clone(&self.ring);
            let vol_c = Arc::clone(&self.volume_bits);
            let mute_c = Arc::clone(&self.muted);
            let err_fn = |err| eprintln!("[AudioOut] error: {err}");
            match sample_format {
                SampleFormat::F32 => device.build_output_stream(
                    cfg,
                    move |data: &mut [f32], _| {
                        fill_output_f32(data, channels, &ring_c, &vol_c, &mute_c);
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::I16 => device.build_output_stream(
                    cfg,
                    move |data: &mut [i16], _| {
                        let mut tmp = vec![0.0f32; data.len()];
                        fill_output_f32(&mut tmp, channels, &ring_c, &vol_c, &mute_c);
                        for (d, s) in data.iter_mut().zip(tmp.iter()) {
                            *d = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                        }
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::U16 => device.build_output_stream(
                    cfg,
                    move |data: &mut [u16], _| {
                        let mut tmp = vec![0.0f32; data.len()];
                        fill_output_f32(&mut tmp, channels, &ring_c, &vol_c, &mute_c);
                        for (d, s) in data.iter_mut().zip(tmp.iter()) {
                            *d = ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16;
                        }
                    },
                    err_fn,
                    None,
                ),
                _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
            }
        };

        let built = match try_open(&fixed_cfg) {
            Ok(s) => {
                self.output_buffer_ms = TARGET_BUFFER_MS;
                Ok(s)
            }
            Err(_) => {
                self.output_buffer_ms = 20;
                try_open(&default_cfg)
            }
        };

        match built {
            Ok(s) => {
                if let Err(e) = s.play() {
                    let msg = format!("Audio play failed: {e}");
                    eprintln!("[AudioOut] {msg}");
                    self.last_error = Some(msg);
                } else {
                    eprintln!(
                        "[AudioOut] Opened '{}' {}Hz {}ch {:?} (~{}ms)",
                        self.output_device_name,
                        sr,
                        channels,
                        sample_format,
                        self.output_buffer_ms
                    );
                    self._output_stream = Some(s);
                }
            }
            Err(e) => {
                let msg = format!("Audio stream error: {e}");
                eprintln!("[AudioOut] {msg}");
                self.last_error = Some(msg);
            }
        }
    }

    pub fn push_fn(&self) -> Arc<dyn Fn(u32, &[f32]) + Send + Sync> {
        let ring = Arc::clone(&self.ring);
        let muted = Arc::clone(&self.muted);
        let out_rate_atom = Arc::clone(&self.output_sample_rate);
        Arc::new(move |src_rate: u32, pcm: &[f32]| {
            if pcm.is_empty() || muted.load(Ordering::Relaxed) {
                return;
            }
            let out_rate = out_rate_atom.load(Ordering::Relaxed).max(8_000);
            let resampled = resample_stereo_linear(pcm, src_rate, out_rate);
            if resampled.is_empty() {
                return;
            }
            let Ok(mut q) = ring.lock() else {
                return;
            };
            q.extend(resampled);
            // Keep ring strictly bounded to ~80 ms scaled to the ACTUAL output rate (fixes 96 kHz DAC chopping!)
            let max_ring_samples = (out_rate as usize) * 2 * MAX_RING_MS / 1000;
            while q.len() > max_ring_samples {
                q.pop_front();
                q.pop_front();
            }
        })
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, vol: f32) {
        self.volume_bits
            .store(vol.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, m: bool) {
        self.muted.store(m, Ordering::Relaxed);
        if m {
            if let Ok(mut q) = self.ring.lock() {
                q.clear();
            }
        }
    }

    #[allow(dead_code)]
    pub fn list_input_devices() -> Vec<String> {
        let host = cpal::default_host();
        let Ok(devices) = host.input_devices() else {
            return Vec::new();
        };
        devices.filter_map(|d| d.name().ok()).collect()
    }

    #[allow(dead_code)]
    pub fn stop_passthrough(&mut self) {
        self.input_stream = None;
        self.active_input_name = None;
    }

    #[allow(dead_code)]
    pub fn start_passthrough(&mut self, device_name: &str) -> Result<(), String> {
        self.stop_passthrough();
        let host = cpal::default_host();
        let device = host
            .input_devices()
            .map_err(|e| format!("list input devices: {e}"))?
            .find(|d| d.name().ok().as_deref() == Some(device_name))
            .ok_or_else(|| format!("Không tìm thấy cổng âm thanh: {device_name}"))?;

        let cfg = device
            .default_input_config()
            .map_err(|e| format!("input config error: {e}"))?;
        let in_ch = cfg.channels() as usize;
        let in_rate = cfg.sample_rate().0;
        let stream_cfg: StreamConfig = cfg.clone().into();
        let push = self.push_fn();
        let err_fn = |err| eprintln!("[AudioIn] passthrough error: {err}");

        let stream = match cfg.sample_format() {
            SampleFormat::F32 => device.build_input_stream(
                &stream_cfg,
                move |data: &[f32], _| {
                    let frames = data.len() / in_ch.max(1);
                    let mut stereo = Vec::with_capacity(frames * 2);
                    for i in 0..frames {
                        let l = data[i * in_ch];
                        let r = if in_ch >= 2 { data[i * in_ch + 1] } else { l };
                        stereo.push(l);
                        stereo.push(r);
                    }
                    push(in_rate, &stereo);
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_input_stream(
                &stream_cfg,
                move |data: &[i16], _| {
                    let frames = data.len() / in_ch.max(1);
                    let mut stereo = Vec::with_capacity(frames * 2);
                    for i in 0..frames {
                        let l = data[i * in_ch] as f32 / 32768.0;
                        let r = if in_ch >= 2 {
                            data[i * in_ch + 1] as f32 / 32768.0
                        } else {
                            l
                        };
                        stereo.push(l);
                        stereo.push(r);
                    }
                    push(in_rate, &stereo);
                },
                err_fn,
                None,
            ),
            _ => return Err("Định dạng âm thanh đầu vào chưa hỗ trợ".to_string()),
        }
        .map_err(|e| format!("build input stream: {e}"))?;

        stream.play().map_err(|e| format!("input play: {e}"))?;
        self.input_stream = Some(stream);
        self.active_input_name = Some(device_name.to_string());
        Ok(())
    }
}

/// Safely resample interleaved stereo `f32` PCM from `src_rate` to `out_rate` with linear interpolation.
/// Truncates any trailing odd sample so malformed buffers can never panic.
pub fn resample_stereo_linear(pcm: &[f32], src_rate: u32, out_rate: u32) -> Vec<f32> {
    if pcm.len() < 2 {
        return Vec::new();
    }
    let frames = pcm.len() / 2;
    if src_rate == 0 || out_rate == 0 || src_rate == out_rate {
        return pcm[..frames * 2].to_vec();
    }
    let ratio = src_rate as f64 / out_rate as f64;
    let out_frames = ((frames as f64) * (out_rate as f64) / (src_rate as f64))
        .round()
        .max(1.0) as usize;
    let last_frame = frames - 1;
    let mut out = Vec::with_capacity(out_frames * 2);
    for i in 0..out_frames {
        let pos = i as f64 * ratio;
        let idx = (pos as usize).min(last_frame);
        let idx2 = (idx + 1).min(last_frame);
        let frac = (pos - pos.floor()) as f32;
        out.push(pcm[idx * 2] * (1.0 - frac) + pcm[idx2 * 2] * frac);
        out.push(pcm[idx * 2 + 1] * (1.0 - frac) + pcm[idx2 * 2 + 1] * frac);
    }
    out
}

fn fill_output_f32(
    data: &mut [f32],
    channels: usize,
    ring: &Arc<Mutex<VecDeque<f32>>>,
    volume_bits: &Arc<AtomicU32>,
    muted: &Arc<AtomicBool>,
) {
    if muted.load(Ordering::Relaxed) {
        data.fill(0.0);
        return;
    }
    let vol = f32::from_bits(volume_bits.load(Ordering::Relaxed));
    let Ok(mut q) = ring.lock() else {
        data.fill(0.0);
        return;
    };
    let ch = channels.max(1);
    for frame in data.chunks_mut(ch) {
        let l = q.pop_front().unwrap_or(0.0) * vol;
        let r = q.pop_front().unwrap_or(l) * vol;
        if ch == 1 {
            frame[0] = ((l + r) * 0.5).clamp(-1.0, 1.0);
        } else {
            frame[0] = l.clamp(-1.0, 1.0);
            frame[1] = r.clamp(-1.0, 1.0);
            for extra in frame.iter_mut().skip(2) {
                *extra = 0.0;
            }
        }
    }
}
