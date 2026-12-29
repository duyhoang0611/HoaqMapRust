use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CString};
use std::path::Path;
use std::ptr;
use std::sync::Arc;

// Verified ABI offsets probed from CastKey_extracted\{app}\avcodec-62.dll (0x3e1c66)
// and avutil-60.dll (0x3c1a66).
const AVPACKET_DATA_OFF: usize = 24;
const AVPACKET_SIZE_OFF: usize = 32;

const AVFRAME_DATA_OFF: usize = 0;
const AVFRAME_LINESIZE_OFF: usize = 64;
#[allow(dead_code)]
const AVFRAME_EXT_DATA_OFF: usize = 96;
const AVFRAME_WIDTH_OFF: usize = 104;
const AVFRAME_HEIGHT_OFF: usize = 108;
#[allow(dead_code)]
const AVFRAME_NB_SAMPLES_OFF: usize = 112;
const AVFRAME_FORMAT_OFF: usize = 116;

const AVCTX_EXTRADATA_OFF: usize = 72;
const AVCTX_EXTRADATA_SIZE_OFF: usize = 80;
const AVCTX_HW_DEVICE_CTX_OFF: usize = 560; // verified in avcodec-62.dll (0x230)
#[allow(dead_code)]
const AVCTX_SAMPLE_RATE_OFF: usize = 344;
#[allow(dead_code)]
const AVCTX_NB_CHANNELS_OFF: usize = 356;

const AV_HWDEVICE_TYPE_D3D11VA: c_int = 7;
const AV_PIX_FMT_RGBA: c_int = 26;
const AV_PIX_FMT_DXVA2_VLD: c_int = 51;
const AV_PIX_FMT_D3D11: c_int = 171;
const SWS_FAST_BILINEAR: c_int = 1;
const AV_CODEC_FLAG_LOW_DELAY: i64 = 0x0008_0000;
const AV_CODEC_FLAG2_FAST: i64 = 0x0000_0001;
const FF_THREAD_SLICE: i64 = 2;
const AV_INPUT_BUFFER_PADDING_SIZE: usize = 64;

#[allow(dead_code)]
const AV_SAMPLE_FMT_S16: c_int = 1;
#[allow(dead_code)]
const AV_SAMPLE_FMT_FLT: c_int = 3;
#[allow(dead_code)]
const AV_SAMPLE_FMT_S16P: c_int = 6;
#[allow(dead_code)]
const AV_SAMPLE_FMT_FLTP: c_int = 8;

/// Standard AudioSpecificConfig for iOS DisplayService AAC-ELD @ 48 kHz stereo, 480 samples/frame.
#[allow(dead_code)]
pub const AAC_ELD_ASC_48K_STEREO_480: &[u8] = &[0xF8, 0xE6, 0x40, 0x00];

const _: () = assert!(std::mem::size_of::<egui::Color32>() == 4);

#[derive(Debug, Clone)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<egui::Color32>,
    pub decode_ms: f32,
}

pub struct FfmpegLibs {
    _avutil: Library,
    _avcodec: Library,
    _swscale: Library,

    av_frame_alloc: unsafe extern "C" fn() -> *mut c_void,
    av_frame_free: unsafe extern "C" fn(*mut *mut c_void),
    av_frame_unref: unsafe extern "C" fn(*mut c_void),
    av_mallocz: unsafe extern "C" fn(usize) -> *mut c_void,
    av_opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
    av_hwdevice_ctx_create: unsafe extern "C" fn(
        *mut *mut c_void,
        c_int,
        *const c_char,
        *mut c_void,
        c_int,
    ) -> c_int,
    av_hwframe_transfer_data: unsafe extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int,
    av_buffer_ref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    av_buffer_unref: unsafe extern "C" fn(*mut *mut c_void),

    avcodec_find_decoder_by_name: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    avcodec_alloc_context3: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    avcodec_free_context: unsafe extern "C" fn(*mut *mut c_void),
    avcodec_open2: unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
    avcodec_send_packet: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    avcodec_receive_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    avcodec_flush_buffers: unsafe extern "C" fn(*mut c_void),
    av_packet_alloc: unsafe extern "C" fn() -> *mut c_void,
    av_packet_free: unsafe extern "C" fn(*mut *mut c_void),
    av_new_packet: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    av_packet_unref: unsafe extern "C" fn(*mut c_void),

    sws_get_context: unsafe extern "C" fn(
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        *mut c_void,
        *mut c_void,
        *const f64,
    ) -> *mut c_void,
    sws_scale: unsafe extern "C" fn(
        *mut c_void,
        *const *const u8,
        *const c_int,
        c_int,
        c_int,
        *const *mut u8,
        *const c_int,
    ) -> c_int,
    sws_free_context: unsafe extern "C" fn(*mut c_void),
}

// FFmpeg library function pointers are immutable and thread-safe after load.
unsafe impl Send for FfmpegLibs {}
unsafe impl Sync for FfmpegLibs {}

impl FfmpegLibs {
    pub fn load(ffmpeg_dir: &Path) -> Result<Arc<Self>, String> {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = ffmpeg_dir
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW(wide.as_ptr());
            }
            if let Ok(cur_path) = std::env::var("PATH") {
                let dir_s = ffmpeg_dir.display().to_string();
                if !cur_path.to_lowercase().contains(&dir_s.to_lowercase()) {
                    std::env::set_var("PATH", format!("{dir_s};{cur_path}"));
                }
            }
        }

        unsafe {
            let avutil = Library::new(ffmpeg_dir.join("avutil-60.dll"))
                .map_err(|e| format!("Failed loading avutil-60.dll: {e}"))?;
            let avcodec = Library::new(ffmpeg_dir.join("avcodec-62.dll"))
                .map_err(|e| format!("Failed loading avcodec-62.dll: {e}"))?;
            let swscale = Library::new(ffmpeg_dir.join("swscale-9.dll"))
                .map_err(|e| format!("Failed loading swscale-9.dll: {e}"))?;

            let av_frame_alloc = *avutil
                .get(b"av_frame_alloc\0")
                .map_err(|e| format!("av_frame_alloc: {e}"))?;
            let av_frame_free = *avutil
                .get(b"av_frame_free\0")
                .map_err(|e| format!("av_frame_free: {e}"))?;
            let av_frame_unref = *avutil
                .get(b"av_frame_unref\0")
                .map_err(|e| format!("av_frame_unref: {e}"))?;
            let av_mallocz = *avutil
                .get(b"av_mallocz\0")
                .map_err(|e| format!("av_mallocz: {e}"))?;
            let av_opt_set_int = *avutil
                .get(b"av_opt_set_int\0")
                .map_err(|e| format!("av_opt_set_int: {e}"))?;
            let av_hwdevice_ctx_create = *avutil
                .get(b"av_hwdevice_ctx_create\0")
                .map_err(|e| format!("av_hwdevice_ctx_create: {e}"))?;
            let av_hwframe_transfer_data = *avutil
                .get(b"av_hwframe_transfer_data\0")
                .map_err(|e| format!("av_hwframe_transfer_data: {e}"))?;
            let av_buffer_ref = *avutil
                .get(b"av_buffer_ref\0")
                .map_err(|e| format!("av_buffer_ref: {e}"))?;
            let av_buffer_unref = *avutil
                .get(b"av_buffer_unref\0")
                .map_err(|e| format!("av_buffer_unref: {e}"))?;

            let avcodec_find_decoder_by_name = *avcodec
                .get(b"avcodec_find_decoder_by_name\0")
                .map_err(|e| format!("avcodec_find_decoder_by_name: {e}"))?;
            let avcodec_alloc_context3 = *avcodec
                .get(b"avcodec_alloc_context3\0")
                .map_err(|e| format!("avcodec_alloc_context3: {e}"))?;
            let avcodec_free_context = *avcodec
                .get(b"avcodec_free_context\0")
                .map_err(|e| format!("avcodec_free_context: {e}"))?;
            let avcodec_open2 = *avcodec
                .get(b"avcodec_open2\0")
                .map_err(|e| format!("avcodec_open2: {e}"))?;
            let avcodec_send_packet = *avcodec
                .get(b"avcodec_send_packet\0")
                .map_err(|e| format!("avcodec_send_packet: {e}"))?;
            let avcodec_receive_frame = *avcodec
                .get(b"avcodec_receive_frame\0")
                .map_err(|e| format!("avcodec_receive_frame: {e}"))?;
            let avcodec_flush_buffers = *avcodec
                .get(b"avcodec_flush_buffers\0")
                .map_err(|e| format!("avcodec_flush_buffers: {e}"))?;
            let av_packet_alloc = *avcodec
                .get(b"av_packet_alloc\0")
                .map_err(|e| format!("av_packet_alloc: {e}"))?;
            let av_packet_free = *avcodec
                .get(b"av_packet_free\0")
                .map_err(|e| format!("av_packet_free: {e}"))?;
            let av_new_packet = *avcodec
                .get(b"av_new_packet\0")
                .map_err(|e| format!("av_new_packet: {e}"))?;
            let av_packet_unref = *avcodec
                .get(b"av_packet_unref\0")
                .map_err(|e| format!("av_packet_unref: {e}"))?;

            let sws_get_context = *swscale
                .get(b"sws_getContext\0")
                .map_err(|e| format!("sws_getContext: {e}"))?;
            let sws_scale = *swscale
                .get(b"sws_scale\0")
                .map_err(|e| format!("sws_scale: {e}"))?;
            let sws_free_context = *swscale
                .get(b"sws_freeContext\0")
                .map_err(|e| format!("sws_freeContext: {e}"))?;

            Ok(Arc::new(Self {
                _avutil: avutil,
                _avcodec: avcodec,
                _swscale: swscale,
                av_frame_alloc,
                av_frame_free,
                av_frame_unref,
                av_mallocz,
                av_opt_set_int,
                av_hwdevice_ctx_create,
                av_hwframe_transfer_data,
                av_buffer_ref,
                av_buffer_unref,
                avcodec_find_decoder_by_name,
                avcodec_alloc_context3,
                avcodec_free_context,
                avcodec_open2,
                avcodec_send_packet,
                avcodec_receive_frame,
                avcodec_flush_buffers,
                av_packet_alloc,
                av_packet_free,
                av_new_packet,
                av_packet_unref,
                sws_get_context,
                sws_scale,
                sws_free_context,
            }))
        }
    }
}

pub struct VideoDecoder {
    libs: Arc<FfmpegLibs>,
    ctx: *mut c_void,
    pkt: *mut c_void,
    frame: *mut c_void,
    sw_frame: *mut c_void,
    hw_device_ctx: *mut c_void,
    hw_active: bool,
    sws: *mut c_void,
    sws_w: c_int,
    sws_h: c_int,
    sws_fmt: c_int,
    is_hevc: bool,
    needs_idr: bool,
}

fn annexb_contains_idr(data: &[u8], is_hevc: bool) -> bool {
    let mut i = 0usize;
    while i + 4 < data.len() {
        let sc_len = if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            3
        } else if i + 4 < data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            4
        } else {
            i += 1;
            continue;
        };
        let nal = data[i + sc_len];
        if is_hevc {
            let nt = (nal >> 1) & 0x3F;
            if (16..=21).contains(&nt) {
                return true;
            }
        } else if (nal & 0x1F) == 5 {
            return true;
        }
        i += sc_len + 1;
    }
    false
}

unsafe impl Send for VideoDecoder {}

impl VideoDecoder {
    pub fn new(libs: Arc<FfmpegLibs>, codec_name: &str) -> Result<Self, String> {
        let cname = CString::new(codec_name).map_err(|e| e.to_string())?;
        unsafe {
            let codec = (libs.avcodec_find_decoder_by_name)(cname.as_ptr());
            if codec.is_null() {
                return Err(format!("Decoder '{codec_name}' not found in avcodec-62.dll"));
            }
            let ctx = (libs.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".to_string());
            }
            // Ultra-low-latency hybrid decode: D3D11VA GPU + multi-core CPU slice threads
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().clamp(4, 12) as i64)
                .unwrap_or(8);
            let threads_k = CString::new("threads").unwrap();
            let _ = (libs.av_opt_set_int)(ctx, threads_k.as_ptr(), threads, 0);
            let ttype_k = CString::new("thread_type").unwrap();
            let _ = (libs.av_opt_set_int)(ctx, ttype_k.as_ptr(), FF_THREAD_SLICE, 0);
            let flags_k = CString::new("flags").unwrap();
            let _ = (libs.av_opt_set_int)(ctx, flags_k.as_ptr(), AV_CODEC_FLAG_LOW_DELAY, 0);
            let flags2_k = CString::new("flags2").unwrap();
            let _ = (libs.av_opt_set_int)(ctx, flags2_k.as_ptr(), AV_CODEC_FLAG2_FAST, 0);

            let mut hw_device_ctx: *mut c_void = ptr::null_mut();
            let mut hw_active = false;
            let hw_rc = (libs.av_hwdevice_ctx_create)(
                &mut hw_device_ctx,
                AV_HWDEVICE_TYPE_D3D11VA,
                ptr::null(),
                ptr::null_mut(),
                0,
            );
            if hw_rc == 0 && !hw_device_ctx.is_null() {
                let ctx_ref = (libs.av_buffer_ref)(hw_device_ctx);
                if !ctx_ref.is_null() {
                    *(ctx.cast::<u8>().add(AVCTX_HW_DEVICE_CTX_OFF) as *mut *mut c_void) = ctx_ref;
                    let extra_hw_k = CString::new("extra_hw_frames").unwrap();
                    let _ = (libs.av_opt_set_int)(ctx, extra_hw_k.as_ptr(), 2, 0);
                    hw_active = true;
                }
            }

            let rc = (libs.avcodec_open2)(ctx, codec, ptr::null_mut());
            if rc < 0 {
                let mut c = ctx;
                (libs.avcodec_free_context)(&mut c);
                if !hw_device_ctx.is_null() {
                    (libs.av_buffer_unref)(&mut hw_device_ctx);
                }
                return Err(format!("avcodec_open2('{codec_name}') failed: rc={rc}"));
            }
            let pkt = (libs.av_packet_alloc)();
            let frame = (libs.av_frame_alloc)();
            let sw_frame = (libs.av_frame_alloc)();
            if pkt.is_null() || frame.is_null() || sw_frame.is_null() {
                if !sw_frame.is_null() {
                    let mut sf = sw_frame;
                    (libs.av_frame_free)(&mut sf);
                }
                if !frame.is_null() {
                    let mut f = frame;
                    (libs.av_frame_free)(&mut f);
                }
                if !pkt.is_null() {
                    let mut p = pkt;
                    (libs.av_packet_free)(&mut p);
                }
                let mut c = ctx;
                (libs.avcodec_free_context)(&mut c);
                if !hw_device_ctx.is_null() {
                    (libs.av_buffer_unref)(&mut hw_device_ctx);
                }
                return Err("av_packet_alloc / av_frame_alloc failed".to_string());
            }
            eprintln!(
                "[ffmpeg] VideoDecoder('{codec_name}') hw={} threads={threads}",
                if hw_active { "d3d11va+cpu" } else { "cpu-slice" }
            );
            Ok(Self {
                libs,
                ctx,
                pkt,
                frame,
                sw_frame,
                hw_device_ctx,
                hw_active,
                sws: ptr::null_mut(),
                sws_w: 0,
                sws_h: 0,
                sws_fmt: -1,
                is_hevc: codec_name.eq_ignore_ascii_case("hevc"),
                needs_idr: false,
            })
        }
    }

    #[allow(dead_code)]
    pub fn is_hw_accelerated(&self) -> bool {
        self.hw_active
    }

    pub fn decode_annexb(
        &mut self,
        data: &[u8],
        skip_rgba: bool,
    ) -> Result<Vec<DecodedVideoFrame>, String> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        if self.needs_idr {
            if !annexb_contains_idr(data, self.is_hevc) {
                return Ok(Vec::new());
            }
            self.needs_idr = false;
        }
        let mut out = Vec::new();
        let dec_t0 = std::time::Instant::now();
        unsafe {
            let rc = (self.libs.av_new_packet)(self.pkt, data.len() as c_int);
            if rc < 0 {
                return Err(format!("av_new_packet failed: {rc}"));
            }
            let dst = *(self.pkt.cast::<u8>().add(AVPACKET_DATA_OFF) as *const *mut u8);
            let sz = *(self.pkt.cast::<u8>().add(AVPACKET_SIZE_OFF) as *const c_int);
            if dst.is_null() || (sz as usize) < data.len() {
                (self.libs.av_packet_unref)(self.pkt);
                return Err("AVPacket buffer mismatch".to_string());
            }
            ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());

            let send_rc = (self.libs.avcodec_send_packet)(self.ctx, self.pkt);
            (self.libs.av_packet_unref)(self.pkt);
            if send_rc < 0 {
                // Flush stale DPB references and hold deltas until next IDR
                (self.libs.avcodec_flush_buffers)(self.ctx);
                self.needs_idr = true;
                return Ok(out);
            }

            loop {
                let r = (self.libs.avcodec_receive_frame)(self.ctx, self.frame);
                if r < 0 {
                    break;
                }
                if skip_rgba {
                    // Keep H.264/HEVC DPB intact during catch-up without paying GPU readback / sws_scale
                    (self.libs.av_frame_unref)(self.frame);
                    continue;
                }
                let raw_fmt = *(self.frame.cast::<u8>().add(AVFRAME_FORMAT_OFF) as *const c_int);
                let used_sw_transfer =
                    (raw_fmt == AV_PIX_FMT_D3D11 || raw_fmt == AV_PIX_FMT_DXVA2_VLD)
                        && !self.sw_frame.is_null();
                let active_frame = if used_sw_transfer {
                    let trc = (self.libs.av_hwframe_transfer_data)(self.sw_frame, self.frame, 0);
                    if trc != 0 {
                        (self.libs.av_frame_unref)(self.sw_frame);
                        (self.libs.av_frame_unref)(self.frame);
                        continue;
                    }
                    self.sw_frame
                } else {
                    self.frame
                };
                let fbase = active_frame.cast::<u8>();
                let w = *(fbase.add(AVFRAME_WIDTH_OFF) as *const c_int);
                let h = *(fbase.add(AVFRAME_HEIGHT_OFF) as *const c_int);
                let fmt = *(fbase.add(AVFRAME_FORMAT_OFF) as *const c_int);

                if w > 0 && h > 0 && fmt >= 0 {
                    if self.sws.is_null() || self.sws_w != w || self.sws_h != h || self.sws_fmt != fmt {
                        if !self.sws.is_null() {
                            (self.libs.sws_free_context)(self.sws);
                        }
                        self.sws = (self.libs.sws_get_context)(
                            w,
                            h,
                            fmt,
                            w,
                            h,
                            AV_PIX_FMT_RGBA,
                            SWS_FAST_BILINEAR,
                            ptr::null_mut(),
                            ptr::null_mut(),
                            ptr::null(),
                        );
                        self.sws_w = w;
                        self.sws_h = h;
                        self.sws_fmt = fmt;
                    }
                    if !self.sws.is_null() {
                        let stride = w * 4;
                        let mut pixels = vec![egui::Color32::TRANSPARENT; (w as usize) * (h as usize)];
                        let src_data = fbase.add(AVFRAME_DATA_OFF) as *const *const u8;
                        let src_lines = fbase.add(AVFRAME_LINESIZE_OFF) as *const c_int;
                        let dst_data: [*mut u8; 4] = [
                            pixels.as_mut_ptr() as *mut u8,
                            ptr::null_mut(),
                            ptr::null_mut(),
                            ptr::null_mut(),
                        ];
                        let dst_lines: [c_int; 4] = [stride, 0, 0, 0];
                        (self.libs.sws_scale)(
                            self.sws,
                            src_data,
                            src_lines,
                            0,
                            h,
                            dst_data.as_ptr(),
                            dst_lines.as_ptr(),
                        );
                        out.push(DecodedVideoFrame {
                            width: w as u32,
                            height: h as u32,
                            pixels,
                            decode_ms: dec_t0.elapsed().as_secs_f32() * 1000.0,
                        });
                    }
                }
                if used_sw_transfer {
                    (self.libs.av_frame_unref)(self.sw_frame);
                }
                (self.libs.av_frame_unref)(self.frame);
            }
        }
        Ok(out)
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.sws.is_null() {
                (self.libs.sws_free_context)(self.sws);
            }
            if !self.sw_frame.is_null() {
                (self.libs.av_frame_free)(&mut self.sw_frame);
            }
            if !self.frame.is_null() {
                (self.libs.av_frame_free)(&mut self.frame);
            }
            if !self.pkt.is_null() {
                (self.libs.av_packet_free)(&mut self.pkt);
            }
            if !self.ctx.is_null() {
                (self.libs.avcodec_free_context)(&mut self.ctx);
            }
            if !self.hw_device_ctx.is_null() {
                (self.libs.av_buffer_unref)(&mut self.hw_device_ctx);
            }
        }
    }
}

pub struct AudioDecoder {
    libs: Arc<FfmpegLibs>,
    ctx: *mut c_void,
    pkt: *mut c_void,
    frame: *mut c_void,
    #[allow(dead_code)]
    default_sample_rate: u32,
}

unsafe impl Send for AudioDecoder {}

impl AudioDecoder {
    pub fn new(
        libs: Arc<FfmpegLibs>,
        codec_name: &str,
        extradata: Option<&[u8]>,
        #[allow(dead_code)]
    default_sample_rate: u32,
    ) -> Result<Self, String> {
        let cname = CString::new(codec_name).map_err(|e| e.to_string())?;
        unsafe {
            let codec = (libs.avcodec_find_decoder_by_name)(cname.as_ptr());
            if codec.is_null() {
                return Err(format!("Audio decoder '{codec_name}' not found"));
            }
            let ctx = (libs.avcodec_alloc_context3)(codec);
            if ctx.is_null() {
                return Err("avcodec_alloc_context3 failed".to_string());
            }
            if let Some(ed) = extradata {
                if !ed.is_empty() {
                    let buf = (libs.av_mallocz)(ed.len() + AV_INPUT_BUFFER_PADDING_SIZE);
                    if !buf.is_null() {
                        ptr::copy_nonoverlapping(ed.as_ptr(), buf.cast::<u8>(), ed.len());
                        let cbase = ctx.cast::<u8>();
                        *(cbase.add(AVCTX_EXTRADATA_OFF) as *mut *mut c_void) = buf;
                        *(cbase.add(AVCTX_EXTRADATA_SIZE_OFF) as *mut c_int) = ed.len() as c_int;
                    }
                }
            }
            let rc = (libs.avcodec_open2)(ctx, codec, ptr::null_mut());
            if rc < 0 {
                let mut c = ctx;
                (libs.avcodec_free_context)(&mut c);
                return Err(format!("avcodec_open2('{codec_name}') failed: rc={rc}"));
            }
            let pkt = (libs.av_packet_alloc)();
            let frame = (libs.av_frame_alloc)();
            Ok(Self {
                libs,
                ctx,
                pkt,
                frame,
                default_sample_rate,
            })
        }
    }

    #[allow(dead_code)]
    pub fn new_aac_eld(libs: Arc<FfmpegLibs>) -> Result<Self, String> {
        Self::new(libs, "aac", Some(AAC_ELD_ASC_48K_STEREO_480), 48_000)
    }

    #[allow(dead_code)]
    pub fn new_opus(libs: Arc<FfmpegLibs>) -> Result<Self, String> {
        Self::new(libs, "opus", None, 48_000)
    }

    /// Decodes an audio packet into interleaved stereo f32 PCM and returns `(sample_rate, pcm)`.
    #[allow(dead_code)]
    pub fn decode_stereo_f32(&mut self, data: &[u8]) -> (u32, Vec<f32>) {
        if data.is_empty() {
            return (self.default_sample_rate, Vec::new());
        }
        let mut pcm = Vec::new();
        let mut sr = self.default_sample_rate;
        unsafe {
            if (self.libs.av_new_packet)(self.pkt, data.len() as c_int) < 0 {
                return (sr, pcm);
            }
            let dst = *(self.pkt.cast::<u8>().add(AVPACKET_DATA_OFF) as *const *mut u8);
            ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len());
            let send_rc = (self.libs.avcodec_send_packet)(self.ctx, self.pkt);
            (self.libs.av_packet_unref)(self.pkt);
            if send_rc < 0 {
                return (sr, pcm);
            }

            let cbase = self.ctx.cast::<u8>();
            let ctx_sr = *(cbase.add(AVCTX_SAMPLE_RATE_OFF) as *const c_int);
            if ctx_sr > 0 {
                sr = ctx_sr as u32;
            }
            let nb_ch = (*(cbase.add(AVCTX_NB_CHANNELS_OFF) as *const c_int)).max(1) as usize;

            loop {
                if (self.libs.avcodec_receive_frame)(self.ctx, self.frame) < 0 {
                    break;
                }
                let fbase = self.frame.cast::<u8>();
                let n = *(fbase.add(AVFRAME_NB_SAMPLES_OFF) as *const c_int);
                let fmt = *(fbase.add(AVFRAME_FORMAT_OFF) as *const c_int);
                let ext = *(fbase.add(AVFRAME_EXT_DATA_OFF) as *const *const *const u8);
                if n > 0 && !ext.is_null() {
                    let ns = n as usize;
                    pcm.reserve(ns * 2);
                    match fmt {
                        AV_SAMPLE_FMT_FLTP => {
                            let l = *ext.add(0) as *const f32;
                            let r = if nb_ch >= 2 { *ext.add(1) as *const f32 } else { l };
                            if !l.is_null() && !r.is_null() {
                                for i in 0..ns {
                                    pcm.push((*l.add(i)).clamp(-1.0, 1.0));
                                    pcm.push((*r.add(i)).clamp(-1.0, 1.0));
                                }
                            }
                        }
                        AV_SAMPLE_FMT_FLT => {
                            let p = *ext.add(0) as *const f32;
                            if !p.is_null() {
                                for i in 0..ns {
                                    let l = *p.add(i * nb_ch);
                                    let r = if nb_ch >= 2 { *p.add(i * nb_ch + 1) } else { l };
                                    pcm.push(l.clamp(-1.0, 1.0));
                                    pcm.push(r.clamp(-1.0, 1.0));
                                }
                            }
                        }
                        AV_SAMPLE_FMT_S16P => {
                            let l = *ext.add(0) as *const i16;
                            let r = if nb_ch >= 2 { *ext.add(1) as *const i16 } else { l };
                            if !l.is_null() && !r.is_null() {
                                for i in 0..ns {
                                    pcm.push(*l.add(i) as f32 / 32768.0);
                                    pcm.push(*r.add(i) as f32 / 32768.0);
                                }
                            }
                        }
                        AV_SAMPLE_FMT_S16 => {
                            let p = *ext.add(0) as *const i16;
                            if !p.is_null() {
                                for i in 0..ns {
                                    let l = *p.add(i * nb_ch) as f32 / 32768.0;
                                    let r = if nb_ch >= 2 {
                                        *p.add(i * nb_ch + 1) as f32 / 32768.0
                                    } else {
                                        l
                                    };
                                    pcm.push(l);
                                    pcm.push(r);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                (self.libs.av_frame_unref)(self.frame);
            }
        }
        (sr, pcm)
    }
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        unsafe {
            if !self.frame.is_null() {
                (self.libs.av_frame_free)(&mut self.frame);
            }
            if !self.pkt.is_null() {
                (self.libs.av_packet_free)(&mut self.pkt);
            }
            if !self.ctx.is_null() {
                (self.libs.avcodec_free_context)(&mut self.ctx);
            }
        }
    }
}
