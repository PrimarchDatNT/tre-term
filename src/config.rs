//! Thiết lập của tre-term: đọc thẳng phần "terminal" và "theme" trong ~/.config/zed/settings.json,
//! để terminal này trông y như terminal trong Zed của người dùng. Không có file thì dùng mặc định
//! của TRE (RobotoMono Nerd Font Medium 15.33px, màu Frog Green).

use std::{collections::HashMap, fs, path::PathBuf};

use gpui::{Hsla, Rgba, SharedString};
use serde_json_lenient::Value;

/// Màu của terminal, lấy từ theme Zed (các khoá "terminal.*" và người chơi đầu tiên).
#[derive(Clone, Debug)]
pub struct Palette {
    pub background: Hsla,
    pub foreground: Hsla,
    pub bright_foreground: Hsla,
    pub dim_foreground: Hsla,
    pub ansi_background: Hsla,
    /// 0..8 thường, 8..16 sáng.
    pub ansi: [Hsla; 16],
    pub dim: [Hsla; 8],
    pub cursor: Hsla,
    pub selection: Hsla,
    /// Chữ mờ (SGR 2) dùng màu mờ `dim` như Konsole; không thì đục 70% như Zed.
    pub faint: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Blink {
    Off,
    On,
    TerminalControlled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CursorShape {
    Block,
    Underline,
    Bar,
    Hollow,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub font_family: SharedString,
    pub font_fallbacks: Vec<SharedString>,
    pub font_size: f32,
    pub font_weight: f32,
    /// Bội số chiều cao dòng so với cỡ chữ ("standard" = 1.3 như Zed).
    pub line_height: f32,
    /// Chiều cao dòng theo chính font (trên + dưới đường chân chữ, làm tròn) cộng thêm chừng này điểm
    /// ảnh, như Konsole (`LineSpacing`); `None` thì theo `line_height`.
    pub font_line_spacing: Option<f32>,
    /// Lề trái (điểm ảnh); `None` thì chừa một ô như Zed.
    pub margin: Option<f32>,
    pub blinking: Blink,
    pub cursor_shape: CursorShape,
    pub alternate_scroll: bool,
    pub copy_on_select: bool,
    pub keep_selection_on_copy: bool,
    /// macOS: Option là Alt (Meta) của terminal, Option+chữ gửi ESC + chữ như Alt trên Linux, thay vì
    /// ký tự Option gõ ra (Option+C = "ç"). Linux không dùng (Alt luôn là Alt).
    pub option_as_meta: bool,
    pub scroll_history: usize,
    pub scroll_multiplier: f32,
    pub rounded_selection: bool,
    pub shell: Option<(String, Vec<String>)>,
    pub env: HashMap<String, String>,
    pub light: Palette,
    pub dark: Palette,
    /// None = theo sáng/tối của hệ thống (như "mode": "system" của Zed).
    pub dark_mode: Option<bool>,
    /// Chuông (BEL) ở cửa sổ đang xem: nháy màn hình.
    pub visual_bell: bool,
    /// Chuông ở cửa sổ đang ẩn: thông báo của hệ thống.
    pub bell_notify: bool,
    /// Lệnh chạy lâu xong ở cửa sổ đang ẩn: thông báo của hệ thống.
    pub notify_done: bool,
    /// Giây: lệnh chạy lâu hơn chừng này mới báo.
    pub notify_after: u32,
}

const BUILTIN: &str = include_str!("../themes/builtin.json");

impl Config {
    /// Thiết lập đầy đủ: Konsole / Zed rồi tới thiết lập riêng của tre-term (`settings`).
    #[cfg(test)]
    pub fn load() -> Config {
        let (base, themes) = Self::base();
        crate::settings::Settings::load().apply(&base, &themes)
    }

    /// Thiết lập theo Zed rồi profile Konsole, chưa tính thiết lập riêng của tre-term; kèm mọi theme
    /// Zed tìm được (để chọn bảng màu).
    pub fn base() -> (Config, Vec<Value>) {
        let settings = zed_dir(Dir::Config)
            .map(|dir| dir.join("settings.json"))
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| serde_json_lenient::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        let themes = all_themes();
        let mut config = Self::from_settings_in(&settings, &themes);
        if let Some(look) = crate::konsole::Look::load() {
            config.apply_konsole(look);
        }
        (config, themes)
    }

    /// Font và màu của profile Konsole mặc định thay cho phần lấy từ Zed. Konsole chỉ có một bảng màu
    /// nên sáng hay tối theo nền của bảng đó, không theo hệ thống.
    fn apply_konsole(&mut self, look: crate::konsole::Look) {
        if let Some(family) = look.font_family {
            self.font_family = family.into();
        }
        if let Some(size) = look.font_size {
            self.font_size = size;
        }
        if let Some(weight) = look.font_weight {
            self.font_weight = weight;
        }
        self.font_line_spacing = Some(look.line_spacing);
        self.margin = Some(look.margin);
        if let Some(palette) = look.palette {
            self.dark_mode = Some(palette.background.l < 0.5);
            self.light = palette.clone();
            self.dark = palette;
        }
    }

    #[cfg(test)]
    pub fn from_settings(s: &Value) -> Config {
        Self::from_settings_in(s, &all_themes())
    }

    fn from_settings_in(s: &Value, themes: &[Value]) -> Config {
        let t = &s["terminal"];
        let num = |v: &Value| v.as_f64().map(|n| n as f32);
        let font_family: SharedString = t["font_family"]
            .as_str()
            .or(s["buffer_font_family"].as_str())
            .filter(|f| !f.starts_with(".Zed"))
            .unwrap_or("RobotoMono Nerd Font")
            .to_string()
            .into();
        let font_fallbacks = t["font_fallbacks"]
            .as_array()
            .or(s["buffer_font_fallbacks"].as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|f| f.as_str().map(|f| SharedString::from(f.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let line_height = match &t["line_height"] {
            Value::String(name) if name == "comfortable" => 1.618,
            Value::Object(o) => o.get("custom").and_then(Value::as_f64).map_or(1.3, |n| n as f32),
            _ => 1.3,
        };
        let blinking = match t["blinking"].as_str() {
            Some("on") => Blink::On,
            Some("terminal_controlled") => Blink::TerminalControlled,
            _ => Blink::Off,
        };
        let cursor_shape = match t["cursor_shape"].as_str() {
            Some("underline") => CursorShape::Underline,
            Some("bar") => CursorShape::Bar,
            Some("hollow") => CursorShape::Hollow,
            _ => CursorShape::Block,
        };
        let shell = match &t["shell"] {
            Value::Object(o) => o.get("program").and_then(Value::as_str).map(|p| (p.to_string(), vec![])).or_else(|| {
                let w = o.get("with_arguments")?;
                let program = w["program"].as_str()?.to_string();
                let args = w["args"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                Some((program, args))
            }),
            _ => None,
        };
        let env = t["env"]
            .as_object()
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
                    .collect()
            })
            .unwrap_or_default();

        let (dark_mode, light_name, dark_name) = match &s["theme"] {
            Value::String(name) => (None, name.clone(), name.clone()),
            Value::Object(o) => {
                let mode = match o.get("mode").and_then(Value::as_str) {
                    Some("light") => Some(false),
                    Some("dark") => Some(true),
                    _ => None,
                };
                let name = |key: &str, default: &str| {
                    o.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
                };
                (mode, name("light", "One Light"), name("dark", "Frog Green"))
            }
            _ => (None, "One Light".into(), "Frog Green".into()),
        };
        // Tên theme đơn ("theme": "X") dùng cho cả hai chế độ: chọn chế độ theo theme đó.
        let single = matches!(&s["theme"], Value::String(_));
        let light = palette(themes, &light_name, false);
        let dark = palette(themes, &dark_name, true);
        let dark_mode = if single {
            Some(theme_is_dark(themes, &dark_name))
        } else {
            dark_mode
        };

        Config {
            font_family,
            font_fallbacks,
            font_size: num(&t["font_size"]).or(num(&s["buffer_font_size"])).unwrap_or(15.33),
            font_weight: num(&t["font_weight"]).or(num(&s["buffer_font_weight"])).unwrap_or(500.),
            line_height,
            font_line_spacing: None,
            margin: None,
            blinking,
            cursor_shape,
            alternate_scroll: t["alternate_scroll"].as_str() != Some("off"),
            copy_on_select: t["copy_on_select"].as_bool().unwrap_or(false),
            keep_selection_on_copy: t["keep_selection_on_copy"].as_bool().unwrap_or(true),
            // Zed mặc định tắt; tre-term mặc định bật cho giống Alt trên desktop Linux.
            option_as_meta: t["option_as_meta"].as_bool().unwrap_or(true),
            scroll_history: t["max_scroll_history_lines"]
                .as_u64()
                .map_or(10_000, |n| (n as usize).min(100_000)),
            scroll_multiplier: num(&t["scroll_multiplier"]).unwrap_or(1.).max(0.01),
            rounded_selection: s["rounded_selection"].as_bool().unwrap_or(true),
            shell,
            env,
            light,
            dark,
            dark_mode,
            visual_bell: true,
            bell_notify: true,
            notify_done: true,
            notify_after: 10,
        }
    }
}

/// Bảng màu của theme Zed tên `name` (nếu có) và theme đó là nền tối hay không.
pub fn zed_theme(themes: &[Value], name: &str) -> Option<(Palette, bool)> {
    find(themes, name)?;
    let dark = theme_is_dark(themes, name);
    Some((palette(themes, name, dark), dark))
}

enum Dir {
    Config,
    Data,
}

fn zed_dir(which: Dir) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(match which {
        Dir::Config => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("zed"),
        Dir::Data => std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("zed"),
    })
}

/// Mọi theme biết được: theme người dùng (~/.config/zed/themes), theme từ extension,
/// rồi tới các theme dựng sẵn. Theme tìm thấy trước thắng.
pub fn all_themes() -> Vec<Value> {
    let mut files = Vec::new();
    if let Some(dir) = zed_dir(Dir::Config) {
        files.extend(json_files(&dir.join("themes")));
    }
    if let Some(dir) = zed_dir(Dir::Data) {
        if let Ok(exts) = fs::read_dir(dir.join("extensions/installed")) {
            for ext in exts.flatten() {
                files.extend(json_files(&ext.path().join("themes")));
            }
        }
    }
    let mut themes = Vec::new();
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let Ok(family) = serde_json_lenient::from_str::<Value>(&text) else { continue };
        if let Some(list) = family["themes"].as_array() {
            themes.extend(list.iter().cloned());
        }
    }
    if let Ok(builtin) = serde_json_lenient::from_str::<Value>(BUILTIN) {
        if let Some(list) = builtin["themes"].as_array() {
            themes.extend(list.iter().cloned());
        }
    }
    themes
}

fn json_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

fn find<'a>(themes: &'a [Value], name: &str) -> Option<&'a Value> {
    themes.iter().find(|t| t["name"].as_str() == Some(name))
}

fn theme_is_dark(themes: &[Value], name: &str) -> bool {
    find(themes, name).is_none_or(|t| t["appearance"].as_str() != Some("light"))
}

/// Màu của theme `name`; khoá nào thiếu thì lấy từ One Dark / One Light như Zed làm.
fn palette(themes: &[Value], name: &str, dark: bool) -> Palette {
    let base_name = if find(themes, name).is_some() {
        if theme_is_dark(themes, name) { "One Dark" } else { "One Light" }
    } else if dark {
        "One Dark"
    } else {
        "One Light"
    };
    let theme = find(themes, name).or_else(|| find(themes, if dark { "Frog Green" } else { "One Light" }));
    let base = find(themes, base_name);
    let color = |key: &str| -> Hsla {
        theme
            .and_then(|t| t["style"][key].as_str())
            .and_then(parse_color)
            .or_else(|| base.and_then(|t| t["style"][key].as_str()).and_then(parse_color))
            .unwrap_or_else(|| if dark { gpui::white() } else { gpui::black() })
    };
    let player = |key: &str| -> Hsla {
        theme
            .and_then(|t| t["style"]["players"][0][key].as_str())
            .and_then(parse_color)
            .or_else(|| base.and_then(|t| t["style"]["players"][0][key].as_str()).and_then(parse_color))
            .unwrap_or_else(|| gpui::blue())
    };
    const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
    let ansi = std::array::from_fn(|i| {
        if i < 8 {
            color(&format!("terminal.ansi.{}", NAMES[i]))
        } else {
            color(&format!("terminal.ansi.bright_{}", NAMES[i - 8]))
        }
    });
    let dim = std::array::from_fn(|i| color(&format!("terminal.ansi.dim_{}", NAMES[i])));
    let background = color("terminal.background");
    Palette {
        background,
        foreground: color("terminal.foreground"),
        bright_foreground: color("terminal.bright_foreground"),
        dim_foreground: color("terminal.dim_foreground"),
        ansi_background: theme
            .and_then(|t| t["style"]["terminal.ansi.background"].as_str())
            .and_then(parse_color)
            .unwrap_or(background),
        ansi,
        dim,
        cursor: player("cursor"),
        selection: player("selection"),
        faint: false,
    }
}

/// "#rgb", "#rrggbb" hoặc "#rrggbbaa".
pub fn parse_color(text: &str) -> Option<Hsla> {
    let hex = text.strip_prefix('#')?;
    let v = u32::from_str_radix(hex, 16).ok()?;
    let (r, g, b, a) = match hex.len() {
        3 => (((v >> 8) & 0xf) * 17, ((v >> 4) & 0xf) * 17, (v & 0xf) * 17, 255),
        6 => ((v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff, 255),
        8 => ((v >> 24) & 0xff, (v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff),
        _ => return None,
    };
    Some(
        Rgba {
            r: r as f32 / 255.,
            g: g as f32 / 255.,
            b: b as f32 / 255.,
            a: a as f32 / 255.,
        }
        .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_terminal_part_of_zed_settings() {
        let s: Value = serde_json_lenient::from_str(
            r#"{
              // chú thích kiểu JSONC
              "terminal": { "font_size": 15.33, "font_family": "RobotoMono Nerd Font",
                            "font_weight": 500, "line_height": "standard", },
              "theme": { "mode": "system", "light": "One Light", "dark": "Frog Green", },
            }"#,
        )
        .unwrap();
        let c = Config::from_settings(&s);
        assert_eq!(c.font_family.as_ref(), "RobotoMono Nerd Font");
        assert_eq!(c.font_size, 15.33);
        assert_eq!(c.font_weight, 500.);
        assert_eq!(c.line_height, 1.3);
        assert_eq!(c.dark_mode, None);
        assert_eq!(c.blinking, Blink::Off);
    }

    #[test]
    fn no_settings_means_the_tre_defaults() {
        let c = Config::from_settings(&Value::Null);
        assert_eq!(c.font_family.as_ref(), "RobotoMono Nerd Font");
        assert_eq!(c.font_size, 15.33);
        // Nền Frog Green #282828.
        assert_eq!(c.dark.background, parse_color("#282828").unwrap());
        assert_eq!(c.dark.cursor, parse_color("#7ed957").unwrap());
    }

    #[test]
    fn colors_parse_with_and_without_alpha() {
        let c: Rgba = parse_color("#7ed9573d").unwrap().into();
        assert!((c.a - 0x3d as f32 / 255.).abs() < 1e-3);
        assert!(parse_color("7ed957").is_none());
    }
}
