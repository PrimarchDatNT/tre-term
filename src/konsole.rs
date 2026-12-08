//! Cách trông của Konsole: profile mặc định (`DefaultProfile` trong ~/.config/konsolerc, file profile ở
//! ~/.local/share/konsole) cho font, cỡ chữ, độ đậm và bảng màu (`ColorScheme`, file .colorscheme ở
//! ~/.local/share/konsole rồi /usr/share/konsole). Có profile đó thì tre-term trông như Konsole của
//! người dùng, thay cho phần font và màu lấy từ Zed (xem `Config::load`).

use std::{fs, path::PathBuf};

use gpui::{Hsla, Rgba};

use crate::config::{Palette, parse_color};

/// Những gì lấy được từ Konsole; thiếu phần nào thì phần đó giữ như thiết lập Zed.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub font_family: Option<String>,
    /// Điểm ảnh logic (điểm × 96/72, như Konsole vẽ).
    pub font_size: Option<f32>,
    /// 100..900 như CSS.
    pub font_weight: Option<f32>,
    pub palette: Option<Palette>,
    /// Điểm ảnh thêm giữa hai dòng (`LineSpacing`, mặc định 0).
    pub line_spacing: f32,
    /// Lề quanh chữ (`TerminalMargin`, mặc định 1).
    pub margin: f32,
}

impl Look {
    /// Profile mặc định của Konsole, hay `None` khi không có (chưa dùng Konsole, hay chưa đặt profile nào).
    pub fn load() -> Option<Look> {
        let (config, data) = dirs()?;
        let rc = fs::read_to_string(config.join("konsolerc")).ok()?;
        let name = ini_get(&rc, "Desktop Entry", "DefaultProfile").filter(|n| !n.is_empty())?;
        let profile = fs::read_to_string(data.join("konsole").join(name)).ok()?;
        // Profile không ghi bảng màu thì Konsole dùng Breeze.
        let scheme_name = ini_get(&profile, "Appearance", "ColorScheme").unwrap_or("Breeze");
        let scheme = scheme_dirs().iter().find_map(|dir| fs::read_to_string(dir.join(format!("{scheme_name}.colorscheme"))).ok());
        Some(Look::from_files(&profile, scheme.as_deref()))
    }

    fn from_files(profile: &str, scheme: Option<&str>) -> Look {
        let font = ini_get(profile, "Appearance", "Font").map(parse_font).unwrap_or_default();
        let num = |key: &str, default: f32| {
            ini_get(profile, "Appearance", key)
                .or_else(|| ini_get(profile, "General", key))
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|n| *n >= 0.)
                .unwrap_or(default)
        };
        Look {
            font_family: font.0,
            font_size: font.1,
            font_weight: font.2,
            palette: scheme.and_then(scheme_palette),
            line_spacing: num("LineSpacing", 0.),
            margin: num("TerminalMargin", 1.),
        }
    }
}

/// Thư mục cấu hình và dữ liệu của người dùng (XDG).
fn dirs() -> Option<(PathBuf, PathBuf)> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    Some((config, data))
}

/// Nơi Konsole để file .colorscheme: của người dùng trước, rồi của hệ thống.
fn scheme_dirs() -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = dirs().map(|(_, data)| data.join("konsole")).into_iter().collect();
    list.push(PathBuf::from("/usr/share/konsole"));
    list
}

/// Bảng màu Konsole tên `name` (file `name.colorscheme`).
pub fn scheme(name: &str) -> Option<Palette> {
    if name.contains('/') {
        return None;
    }
    scheme_dirs()
        .iter()
        .find_map(|dir| fs::read_to_string(dir.join(format!("{name}.colorscheme"))).ok())
        .and_then(|text| scheme_palette(&text))
}

/// Mọi bảng màu Konsole tìm được: (tên file, tên hiện ra (`Description`), bảng màu), xếp theo tên.
pub fn schemes() -> Vec<(String, String, Palette)> {
    let mut list: Vec<(String, String, Palette)> = Vec::new();
    for dir in scheme_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "colorscheme") {
                continue;
            }
            let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            if list.iter().any(|(s, ..)| *s == stem) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else { continue };
            let Some(palette) = scheme_palette(&text) else { continue };
            let name = ini_get(&text, "General", "Description").filter(|d| !d.is_empty()).unwrap_or(&stem).to_string();
            list.push((stem, name, palette));
        }
    }
    list.sort_by_key(|(_, name, _)| name.to_lowercase());
    list
}

/// Giá trị `key` trong mục `[section]` của file kiểu INI.
fn ini_get<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name == section;
        } else if inside {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == key {
                    return Some(v.trim());
                }
            }
        }
    }
    None
}

/// Font theo `QFont::toString()`: `họ [hãng],điểm,điểm-ảnh,gợi-ý,độ-đậm,…`. Qt 6 ghi độ đậm 100..900
/// và từ 16 trường trở lên; Qt 5 ghi 0..99 (50 thường, 57 vừa, 75 đậm) trong 10–11 trường.
fn parse_font(text: &str) -> (Option<String>, Option<f32>, Option<f32>) {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    // "RobotoMono Nerd Font [GOOG]": bỏ tên hãng trong ngoặc vuông.
    let family = parts
        .first()
        .map(|f| f.split(" [").next().unwrap_or(f).trim().to_string())
        .filter(|f| !f.is_empty());
    let num = |i: usize| parts.get(i).and_then(|p| p.parse::<f32>().ok()).filter(|n| *n > 0.);
    let size = num(2).or_else(|| num(1).map(|pt| pt * 96. / 72.));
    let weight = num(4).map(|w| if w <= 99. && parts.len() <= 11 { qt5_weight(w) } else { w });
    (family, size, weight)
}

/// Độ đậm Qt 5 (0..99) ra thang CSS, theo mốc gần nhất như Qt 6 đổi.
fn qt5_weight(w: f32) -> f32 {
    const STEPS: [(f32, f32); 9] =
        [(0., 100.), (12., 200.), (25., 300.), (50., 400.), (57., 500.), (63., 600.), (75., 700.), (81., 800.), (87., 900.)];
    STEPS
        .iter()
        .min_by(|a, b| (a.0 - w).abs().total_cmp(&(b.0 - w).abs()))
        .map_or(400., |s| s.1)
}

/// Màu `Color=r,g,b` (hay `#rrggbb`) trong mục `[section]` của file .colorscheme.
fn scheme_color(scheme: &str, section: &str) -> Option<Hsla> {
    let v = ini_get(scheme, section, "Color")?;
    if v.starts_with('#') {
        return parse_color(v);
    }
    let rgb: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse::<u8>().ok()).map(|x| x as f32 / 255.).collect();
    (rgb.len() >= 3).then(|| Rgba { r: rgb[0], g: rgb[1], b: rgb[2], a: 1. }.into())
}

/// Bảng màu từ file .colorscheme: ColorN thường, ColorNIntense sáng, ColorNFaint mờ. Con trỏ màu chữ
/// như Konsole mặc định; vùng chọn là màu con trỏ đục 24% như theme Zed làm.
fn scheme_palette(scheme: &str) -> Option<Palette> {
    let c = |section: &str| scheme_color(scheme, section);
    let background = c("Background")?;
    let foreground = c("Foreground")?;
    let ansi: [Hsla; 16] = std::array::from_fn(|i| {
        let base = c(&format!("Color{}", i % 8)).unwrap_or(foreground);
        if i < 8 { base } else { c(&format!("Color{}Intense", i - 8)).unwrap_or(base) }
    });
    let dim = std::array::from_fn(|i| c(&format!("Color{i}Faint")).unwrap_or(ansi[i]));
    Some(Palette {
        background,
        foreground,
        bright_foreground: c("ForegroundIntense").unwrap_or(foreground),
        dim_foreground: c("ForegroundFaint").unwrap_or(foreground),
        ansi_background: background,
        ansi,
        dim,
        cursor: foreground,
        selection: Hsla { a: 0x3d as f32 / 255., ..foreground },
        faint: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "[Appearance]\nColorScheme=Materia-Manjaro\n\
        Font=RobotoMono Nerd Font [GOOG],12,-1,5,500,0,0,0,0,0,0,0,0,0,0,1,Medium,0,0\n\n[General]\nName=datnt\n";
    const SCHEME: &str = "[Background]\nColor=40,40,40\n\n[Color1]\nColor=230,78,66\n\n[Color1Faint]\nColor=191,58,49\n\n\
        [Color1Intense]\nColor=231,86,75\n\n[Foreground]\nColor=237,240,245\n\n[ForegroundIntense]\nColor=#fbfcfc\n";

    #[test]
    fn reads_font_and_colors_of_the_konsole_profile() {
        let look = Look::from_files(PROFILE, Some(SCHEME));
        assert_eq!(look.font_family.as_deref(), Some("RobotoMono Nerd Font"));
        assert_eq!(look.font_size, Some(16.), "12 điểm = 16 điểm ảnh");
        assert_eq!(look.font_weight, Some(500.));
        let p = look.palette.unwrap();
        assert_eq!(p.background, parse_color("#282828").unwrap());
        assert_eq!(p.foreground, parse_color("#edf0f5").unwrap());
        assert_eq!(p.ansi[1], parse_color("#e64e42").unwrap());
        assert_eq!(p.ansi[9], parse_color("#e7564b").unwrap());
        assert_eq!(p.dim[1], parse_color("#bf3a31").unwrap());
        assert_eq!(p.bright_foreground, parse_color("#fbfcfc").unwrap());
        // Thiếu màu thì lấy màu thường / màu chữ.
        assert_eq!(p.ansi[2], p.foreground);
        assert_eq!(p.dim[0], p.ansi[0]);
        assert_eq!(p.cursor, p.foreground);
        assert!(p.faint);
        assert_eq!((look.line_spacing, look.margin), (0., 1.), "mặc định của Konsole");
        let spaced = Look::from_files("[Appearance]\nLineSpacing=2\n[General]\nTerminalMargin=6\n", None);
        assert_eq!((spaced.line_spacing, spaced.margin), (2., 6.));
    }

    #[test]
    fn qt5_fonts_and_missing_parts() {
        let (family, size, weight) = parse_font("Hack,10,-1,7,50,0,0,0,0,0");
        assert_eq!((family.as_deref(), size, weight), (Some("Hack"), Some(10. * 96. / 72.), Some(400.)));
        assert_eq!(parse_font("Hack,-1,14,7,57,0,0,0,0,0").1, Some(14.), "cỡ theo điểm ảnh");
        assert_eq!(parse_font("Hack,-1,14,7,57,0,0,0,0,0").2, Some(500.));
        let look = Look::from_files("[General]\nName=x\n", None);
        assert!(look.font_family.is_none() && look.font_size.is_none() && look.palette.is_none());
        assert!(scheme_palette("[Background]\nColor=1,2,3\n").is_none(), "không có màu chữ");
    }
}
