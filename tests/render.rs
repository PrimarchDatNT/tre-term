//! Chữ tre-term vẽ ra không tuỳ distro hay desktop: cùng tệp font, cùng cách nắn nét và tô glyph thì cùng
//! từng điểm ảnh. Test dựng lại đúng đường GPUI vẽ chữ trên Linux (bộ chữ cosmic-text của gpui_wgpu: chọn
//! font qua fontdb/fontconfig, tạo hình chữ, tô glyph bằng swash, đặt glyph theo `Window::paint_glyph`)
//! nhưng ghép glyph trên CPU, không cần GPU hay màn hình. Phần GPU sau đó chỉ trộn màu theo tham số cố
//! định của GPUI (gamma 1.8, tương phản 1.0 / 0.5, đổi được bằng biến ZED_FONTS_*), không đọc thiết
//! lập nào của máy.
//!
//! In ra mã băm của từng ảnh; `TRE_TERM_RENDER_OUT=THƯ_MỤC` ghi thêm ảnh (PGM xám, PPM cho kiểu tô
//! theo điểm ảnh con) để so giữa hai máy, và khi đó thiếu font hay thiếu kiểu là lỗi chứ không bỏ qua. Như tre-term,
//! các tệp font trong `TRE_TERM_FONT_PATHS` (đặt lúc dựng gói) đứng trước font cùng tên khác.

use gpui::{
    Font, FontRun, FontStyle, FontWeight, PlatformTextSystem, Point, RenderGlyphParams, SUBPIXEL_VARIANTS_X, font,
    px,
};
use gpui_wgpu::CosmicTextSystem;

/// Font mặc định của tre-term (config.rs) và cỡ chữ mặc định.
const FAMILY: &str = "RobotoMono Nerd Font";
const SIZE: f32 = 15.33;
/// Chữ Latin, tiếng Việt (dấu chồng), dấu câu hay nhầm, biểu tượng Nerd Font (thư mục, git, code), như
/// một dấu nhắc lệnh.
const TEXT: &str =
    "Xin chào! Tiếng Việt: ăâđêôơư ẮẰẲẴẶ ừứữựử — 0O 1lI {}[]() => != ~/src \u{f07c} \u{e702} \u{f121} $ ls -la";

struct Canvas {
    width: usize,
    height: usize,
    /// Kênh mỗi điểm ảnh: 1 (xám) hay 3 (điểm ảnh con, thứ tự B G R như swash trả về).
    channels: usize,
    data: Vec<u8>,
}

impl Canvas {
    fn hash(&self) -> u64 {
        // FNV-1a 64 bit: đủ để so hai ảnh, không cần thêm crate.
        let mut h: u64 = 0xcbf29ce484222325;
        for b in self.data.iter().chain(&(self.width as u64).to_le_bytes()) {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }

    fn write(&self, path: &std::path::Path) {
        let magic = if self.channels == 1 { "P5" } else { "P6" };
        let mut out = format!("{magic}\n{} {}\n255\n", self.width, self.height).into_bytes();
        if self.channels == 1 {
            out.extend_from_slice(&self.data);
        } else {
            // B G R -> R G B
            for px in self.data.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        std::fs::write(path, out).expect("ghi ảnh");
    }
}

/// Vẽ `TEXT` bằng `font` như `Window::paint_glyph` (tỉ lệ màn hình 1), ghép glyph lên nền 0.
fn render(system: &CosmicTextSystem, font: &Font, subpixel: bool) -> Canvas {
    let font_id = system.font_id(font).expect("có font");
    let size = px(SIZE);
    let layout = system.layout_line(TEXT, size, &[FontRun { len: TEXT.len(), font_id }]);
    let pad = 4usize;
    let width = f32::from(layout.width).ceil() as usize + 2 * pad;
    let height = f32::from(layout.ascent + layout.descent).ceil() as usize + 2 * pad;
    let channels = if subpixel { 3 } else { 1 };
    let mut canvas = Canvas { width, height, channels, data: vec![0; width * height * channels] };
    let baseline = pad as f32 + f32::from(layout.ascent).round();
    for run in &layout.runs {
        for glyph in &run.glyphs {
            let x = pad as f32 + f32::from(glyph.position.x);
            let y = baseline + f32::from(glyph.position.y);
            let qx = round_half_toward_zero(x * SUBPIXEL_VARIANTS_X as f32) / SUBPIXEL_VARIANTS_X as f32;
            let qy = round_half_toward_zero(y);
            let params = RenderGlyphParams {
                font_id: run.font_id,
                glyph_id: glyph.id,
                font_size: size,
                subpixel_variant: Point::new((qx.fract() * SUBPIXEL_VARIANTS_X as f32) as u8, 0),
                scale_factor: 1.,
                is_emoji: glyph.is_emoji,
                subpixel_rendering: subpixel,
                dilation: 0,
            };
            let bounds = system.glyph_raster_bounds(&params).expect("khung glyph");
            if bounds.size.width.0 == 0 || bounds.size.height.0 == 0 {
                continue;
            }
            let (tile, bytes) = system.rasterize_glyph(&params, bounds).expect("tô glyph");
            let (tw, th) = (tile.width.0 as usize, tile.height.0 as usize);
            let stride = bytes.len() / (tw * th).max(1);
            let ox = qx.trunc() as i64 + bounds.origin.x.0 as i64;
            let oy = qy as i64 + bounds.origin.y.0 as i64;
            for row in 0..th {
                for col in 0..tw {
                    let (cx, cy) = (ox + col as i64, oy + row as i64);
                    if cx < 0 || cy < 0 || cx as usize >= width || cy as usize >= height {
                        continue;
                    }
                    let src = &bytes[(row * tw + col) * stride..][..stride];
                    let dst = &mut canvas.data[(cy as usize * width + cx as usize) * channels..][..channels];
                    for (c, d) in dst.iter_mut().enumerate() {
                        *d = (*d).max(src[c.min(stride - 1)]);
                    }
                }
            }
        }
    }
    canvas
}

fn round_half_toward_zero(value: f32) -> f32 {
    (value.abs() - 0.5).ceil().copysign(value)
}

#[test]
fn text_pixels_do_not_depend_on_the_distro() {
    let out = std::env::var_os("TRE_TERM_RENDER_OUT").map(std::path::PathBuf::from);
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(list) = option_env!("TRE_TERM_FONT_PATHS") {
        fontdb::prefer_font_paths(list);
    }
    // Như gpui_linux (LinuxPlatform::new).
    let system = CosmicTextSystem::new("IBM Plex Sans");
    if !system.all_font_names().iter().any(|f| f == FAMILY) {
        assert!(out.is_none(), "không có font {FAMILY} (TRE_TERM_RENDER_OUT đòi vẽ)");
        eprintln!("không có font {FAMILY}: bỏ qua");
        return;
    }
    let faces = [
        ("medium", FontWeight::MEDIUM, FontStyle::Normal),
        ("bold", FontWeight::BOLD, FontStyle::Normal),
        ("medium-italic", FontWeight::MEDIUM, FontStyle::Italic),
        ("bold-italic", FontWeight::BOLD, FontStyle::Italic),
    ];
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).expect("tạo thư mục ảnh");
    }
    let mut summary = String::new();
    for (name, weight, style) in faces {
        let f = Font { weight, style, ..font(FAMILY) };
        let id = system.font_id(&f).expect("có font");
        let (got_weight, got_style) = system.font_weight_and_style(id).expect("face");
        // Có họ font mà thiếu kiểu này thì GPUI đưa face gần nhất: bỏ qua, trừ khi đòi vẽ.
        if out.is_none() && (got_weight, got_style) != (weight, style) {
            eprintln!("không có kiểu {name} của {FAMILY}: bỏ qua");
            continue;
        }
        assert_eq!((got_weight, got_style), (weight, style), "{name}: đúng face đã đóng gói, không phải face gần nhất");
        for subpixel in [false, true] {
            let canvas = render(&system, &f, subpixel);
            assert!(canvas.data.iter().any(|&v| v > 200), "{name}: có chữ");
            let kind = if subpixel { "subpixel" } else { "gray" };
            let line = format!("{name}-{kind} {}x{} {:016x}\n", canvas.width, canvas.height, canvas.hash());
            eprint!("render: {line}");
            summary.push_str(&line);
            if let Some(dir) = &out {
                let ext = if subpixel { "ppm" } else { "pgm" };
                canvas.write(&dir.join(format!("{name}-{kind}.{ext}")));
            }
        }
    }
    if let Some(dir) = &out {
        std::fs::write(dir.join("hashes.txt"), summary).expect("ghi mã băm");
    }
}
