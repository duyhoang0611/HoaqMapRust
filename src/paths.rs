use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub app_dir: PathBuf,
    pub ffmpeg_dir: PathBuf,
    pub ios_python_exe: PathBuf,
    pub ios_sp_dir: PathBuf,
    pub ios_worker_py: PathBuf,
    pub profiles_dir: PathBuf,
    pub assets_dir: PathBuf,
}

impl RuntimePaths {
    pub fn discover() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

        // Locate runtime binaries folder (FFmpeg DLLs, iOS Python HID worker, WinUSB helper)
        let app_candidates = [
            exe_dir.join("CastKey_extracted").join("{app}"),
            exe_dir.join("..").join("CastKey_extracted").join("{app}"),
            exe_dir
                .join("..")
                .join("..")
                .join("..")
                .join("CastKey_extracted")
                .join("{app}"),
            cwd.join("CastKey_extracted").join("{app}"),
            cwd.join("..").join("CastKey_extracted").join("{app}"),
            PathBuf::from(r"d:\crack\appp\CastKey_extracted\{app}"),
        ];
        let app_dir = app_candidates
            .iter()
            .find(|p| p.join("avcodec-62.dll").exists())
            .cloned()
            .unwrap_or_else(|| PathBuf::from(r"d:\crack\appp\CastKey_extracted\{app}"));

        // Locate hoaqmaprust root (for workers/ios_worker.py, profiles/, assets/)
        let worker_candidates = [
            exe_dir.join("workers").join("ios_worker.py"),
            exe_dir
                .join("..")
                .join("..")
                .join("workers")
                .join("ios_worker.py"),
            cwd.join("workers").join("ios_worker.py"),
            cwd.join("hoaqmaprust").join("workers").join("ios_worker.py"),
            PathBuf::from(r"d:\crack\appp\hoaqmaprust\workers\ios_worker.py"),
        ];
        let ios_worker_py = worker_candidates
            .iter()
            .find(|p| p.exists())
            .cloned()
            .unwrap_or_else(|| PathBuf::from(r"d:\crack\appp\hoaqmaprust\workers\ios_worker.py"));

        let project_root = ios_worker_py
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(r"d:\crack\appp\hoaqmaprust"));

        let profiles_dir = project_root.join("profiles");
        let _ = fs::create_dir_all(&profiles_dir);
        seed_default_profiles(&profiles_dir);

        let assets_dir = project_root.join("assets");
        let _ = fs::create_dir_all(assets_dir.join("icons"));
        let _ = fs::create_dir_all(assets_dir.join("tiles"));
        let _ = fs::create_dir_all(assets_dir.join("logo"));

        let ffmpeg_dir = app_dir.clone();
        let ios_python_exe = app_dir.join("ios").join("python").join("python.exe");
        let ios_sp_dir = app_dir.join("ios").join("python").join("sp");

        Self {
            app_dir,
            ffmpeg_dir,
            ios_python_exe,
            ios_sp_dir,
            ios_worker_py,
            profiles_dir,
            assets_dir,
        }
    }

    pub fn validate_summary(&self) -> Vec<(String, bool, String)> {
        vec![
            (
                "FFmpeg 8 (avcodec-62.dll)".to_string(),
                self.ffmpeg_dir.join("avcodec-62.dll").exists(),
                self.ffmpeg_dir.display().to_string(),
            ),
            (
                "iOS Python HID Runtime".to_string(),
                self.ios_python_exe.exists(),
                self.ios_python_exe.display().to_string(),
            ),
            (
                "iOS HID Worker (ios_worker.py)".to_string(),
                self.ios_worker_py.exists(),
                self.ios_worker_py.display().to_string(),
            ),
            (
                "Thư mục ảnh UX/UI (assets/)".to_string(),
                self.assets_dir.join("logo").join("logo.png").exists(),
                self.assets_dir.display().to_string(),
            ),
        ]
    }
}

fn seed_default_profiles(profiles_dir: &Path) {
    let ff_dst = profiles_dir.join("freefire.json");
    if ff_dst.exists() {
        return;
    }
    let _ = fs::write(&ff_dst, DEFAULT_FREEFIRE_JSON);
}

pub const DEFAULT_FREEFIRE_JSON: &str = r#"{
    "aspect": 2.165,
    "buttons": [
        { "key": "mouse_left", "name": "Bắn trái", "x": 0.14, "y": 0.58 },
        { "key": "mouse_right", "name": "Ngắm", "x": 0.9317, "y": 0.5321 },
        { "key": "space", "name": "Nhảy", "x": 0.927, "y": 0.692 },
        { "key": "c", "name": "Ngồi", "x": 0.904, "y": 0.889 },
        { "key": "z", "name": "Nằm", "x": 0.812, "y": 0.924 },
        { "key": "1", "name": "Súng 1", "x": 0.825, "y": 0.213 },
        { "key": "2", "name": "Súng 2", "x": 0.879, "y": 0.213 },
        { "key": "3", "name": "Súng 3", "x": 0.931, "y": 0.213 },
        { "key": "4", "name": "Hộp máu", "x": 0.0713, "y": 0.5887 },
        { "key": "e", "name": "Kỹ năng", "x": 0.7435, "y": 0.8201 },
        { "key": "r", "name": "Nạp đạn", "x": 0.8747, "y": 0.09 },
        { "key": "q", "name": "Bom keo", "x": 0.0665, "y": 0.7429 },
        { "key": "f", "name": "Tương tác", "x": 0.926, "y": 0.351 },
        { "key": "tab", "name": "Ba lô", "x": 0.1485, "y": 0.9152 },
        { "key": "lshift", "name": "Chạy nhanh", "x": 0.18, "y": 0.431 }
    ],
    "joystick": {
        "up": "w",
        "down": "s",
        "left": "a",
        "right": "d",
        "x": 0.1787,
        "y": 0.7558,
        "radius": 0.10,
        "forwardBoost": 1.0,
        "reverseBoost": 1.0,
        "smartReverse": false
    },
    "look": {
        "x": 0.65,
        "y": 0.50,
        "radius": 0.50,
        "sensX": 1.0,
        "sensY": 0.65,
        "smoothing": 0.0,
        "invertY": false,
        "suspendKey": "x",
        "tweak": 0,
        "mouseAccel": false,
        "fireEnabled": true,
        "zoneMinX": 0.50,
        "zoneMaxX": 0.95,
        "zoneMinY": 0.06,
        "zoneMaxY": 0.94
    },
    "orientation": "landscape-a",
    "toggleKey": "lctrl",
    "tools": []
}"#;
