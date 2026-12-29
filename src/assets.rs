use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions, Vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Runtime PNG asset bank loaded from `hoaqmaprust/assets/{logo,icons,tiles}/`.
/// Replace any PNG file on disk and click "Tải lại ảnh UX/UI" (no recompile needed).
pub struct UiAssets {
    root: PathBuf,
    textures: HashMap<String, TextureHandle>,
}

impl UiAssets {
    pub fn load(ctx: &Context, assets_dir: &Path) -> Self {
        let mut this = Self {
            root: assets_dir.to_path_buf(),
            textures: HashMap::new(),
        };
        this.reload(ctx);
        this
    }

    pub fn reload(&mut self, ctx: &Context) {
        self.textures.clear();
        self.load_dir(ctx, "logo", &self.root.join("logo"));
        self.load_dir(ctx, "icons", &self.root.join("icons"));
        self.load_dir(ctx, "tiles", &self.root.join("tiles"));
    }

    fn load_dir(&mut self, ctx: &Context, prefix: &str, dir: &Path) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .map(|s| s.eq_ignore_ascii_case("png"))
                != Some(true)
            {
                continue;
            }
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let key = format!("{prefix}/{stem}");
            if let Ok(img) = image::open(&p) {
                let rgba = img.to_rgba8();
                let sz = [rgba.width() as usize, rgba.height() as usize];
                let ci = ColorImage::from_rgba_unmultiplied(sz, rgba.as_raw());
                let tex = ctx.load_texture(&key, ci, TextureOptions::LINEAR);
                self.textures.insert(key, tex);
            }
        }
    }

    #[allow(dead_code)]
    pub fn get(&self, key: &str) -> Option<&TextureHandle> {
        self.textures.get(key)
    }

    pub fn icon_count(&self) -> usize {
        self.textures.len()
    }

    pub fn paint_icon(
        &self,
        painter: &egui::Painter,
        key: &str,
        rect: egui::Rect,
        tint: Color32,
    ) -> bool {
        if let Some(tex) = self.textures.get(key) {
            painter.image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                tint,
            );
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub fn image_widget(&self, key: &str, size: Vec2, tint: Color32) -> Option<egui::Image<'_>> {
        self.textures.get(key).map(|tex| {
            egui::Image::new((tex.id(), size))
                .tint(tint)
                .fit_to_exact_size(size)
        })
    }

    #[allow(dead_code)]
    pub fn root(&self) -> &Path {
        &self.root
    }
}
