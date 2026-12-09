//! Thiết lập riêng của tre-term, ở ~/.config/tre-term/settings.json, sửa bằng bảng Settings (`panel`).
//! File chỉ ghi những gì người dùng đã đổi; phần không ghi vẫn theo profile Konsole / Zed như trước
//! (`Config::base`). Đổi xong là áp ngay cho mọi cửa sổ qua `Shared` (global của GPUI).

use std::{cell::OnceCell, fs, path::PathBuf, rc::Rc};

use gpui::Global;
use serde_json_lenient::{Map, Value};

use crate::config::{Blink, Config, CursorShape, Palette};

/// Những gì người dùng đã chọn; `None` là theo Konsole / Zed / mặc định.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub font_family: Option<String>,
    /// Điểm (pt) như Konsole; vẽ ra điểm ảnh logic × 96/72.
    pub font_size: Option<f32>,
    pub font_weight: Option<f32>,
    /// Điểm ảnh thêm giữa hai dòng, chiều cao dòng theo chính font như Konsole.
    pub line_spacing: Option<f32>,
    /// "konsole:TÊN" (file TÊN.colorscheme) hay "zed:TÊN THEME".
    pub colors: Option<String>,
    pub cursor_shape: Option<CursorShape>,
    pub cursor_blink: Option<Blink>,
    pub scrollback: Option<usize>,
    pub copy_on_select: Option<bool>,
    pub option_as_meta: Option<bool>,
    pub visual_bell: Option<bool>,
    pub bell_notify: Option<bool>,
    pub notify_done: Option<bool>,
    /// Giây: lệnh chạy lâu hơn chừng này mới báo.
    pub notify_after: Option<u32>,
}

pub const SCROLLBACK_MAX: usize = 100_000;

pub fn path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("tre-term/settings.json"))
}

fn shape_name(shape: CursorShape) -> &'static str {
    match shape {
        CursorShape::Block => "block",
        CursorShape::Bar => "bar",
        CursorShape::Underline => "underline",
        CursorShape::Hollow => "hollow",
    }
}

fn blink_name(blink: Blink) -> &'static str {
    match blink {
        Blink::Off => "off",
        Blink::On => "on",
        Blink::TerminalControlled => "terminal_controlled",
    }
}

impl Settings {
    pub fn load() -> Settings {
        path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|text| serde_json_lenient::from_str::<Value>(&text).ok())
            .map(|v| Settings::from_json(&v))
            .unwrap_or_default()
    }

    pub fn from_json(v: &Value) -> Settings {
        let num = |key: &str| v[key].as_f64().map(|n| n as f32).filter(|n| n.is_finite());
        let flag = |key: &str| v[key].as_bool();
        Settings {
            font_family: v["font_family"].as_str().filter(|f| !f.is_empty()).map(str::to_string),
            font_size: num("font_size").map(|n| n.clamp(4., 72.)),
            font_weight: num("font_weight").map(|n| n.clamp(100., 900.)),
            line_spacing: num("line_spacing").map(|n| n.clamp(0., 20.)),
            colors: v["colors"].as_str().filter(|c| c.contains(':')).map(str::to_string),
            cursor_shape: match v["cursor_shape"].as_str() {
                Some("block") => Some(CursorShape::Block),
                Some("bar") => Some(CursorShape::Bar),
                Some("underline") => Some(CursorShape::Underline),
                Some("hollow") => Some(CursorShape::Hollow),
                _ => None,
            },
            cursor_blink: match v["cursor_blink"].as_str() {
                Some("off") => Some(Blink::Off),
                Some("on") => Some(Blink::On),
                Some("terminal_controlled") => Some(Blink::TerminalControlled),
                _ => None,
            },
            scrollback: v["scrollback"].as_u64().map(|n| (n as usize).clamp(100, SCROLLBACK_MAX)),
            copy_on_select: flag("copy_on_select"),
            option_as_meta: flag("option_as_meta"),
            visual_bell: flag("visual_bell"),
            bell_notify: flag("bell_notify"),
            notify_done: flag("notify_done"),
            notify_after: v["notify_after"].as_u64().map(|n| n.min(24 * 3600) as u32),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                m.insert(key.to_string(), value);
            }
        };
        put("font_family", self.font_family.clone().map(Value::from));
        put("font_size", self.font_size.map(|n| Value::from(n as f64)));
        put("font_weight", self.font_weight.map(|n| Value::from(n as f64)));
        put("line_spacing", self.line_spacing.map(|n| Value::from(n as f64)));
        put("colors", self.colors.clone().map(Value::from));
        put("cursor_shape", self.cursor_shape.map(|s| Value::from(shape_name(s))));
        put("cursor_blink", self.cursor_blink.map(|b| Value::from(blink_name(b))));
        put("scrollback", self.scrollback.map(|n| Value::from(n as u64)));
        put("copy_on_select", self.copy_on_select.map(Value::from));
        put("option_as_meta", self.option_as_meta.map(Value::from));
        put("visual_bell", self.visual_bell.map(Value::from));
        put("bell_notify", self.bell_notify.map(Value::from));
        put("notify_done", self.notify_done.map(Value::from));
        put("notify_after", self.notify_after.map(|n| Value::from(n as u64)));
        Value::Object(m)
    }

    /// Ghi file (qua file tạm rồi đổi tên). Không còn gì khác mặc định thì xoá file.
    pub fn save(&self) {
        let Some(path) = path() else { return };
        if *self == Settings::default() {
            fs::remove_file(&path).ok();
            return;
        }
        let Ok(text) = serde_json_lenient::to_string_pretty(&self.to_json()) else { return };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).ok();
        }
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, text + "\n").is_ok() && fs::rename(&tmp, &path).is_err() {
            fs::remove_file(&tmp).ok();
        }
    }

    /// Thiết lập Konsole / Zed (`base`) cộng những gì đã chọn ở đây.
    pub fn apply(&self, base: &Config, themes: &[Value]) -> Config {
        let mut c = base.clone();
        if let Some(family) = &self.font_family {
            c.font_family = family.clone().into();
        }
        if let Some(pt) = self.font_size {
            c.font_size = pt * 96. / 72.;
        }
        if let Some(weight) = self.font_weight {
            c.font_weight = weight;
        }
        if let Some(spacing) = self.line_spacing {
            c.font_line_spacing = Some(spacing);
        }
        if let Some((palette, dark)) = self.colors.as_deref().and_then(|id| scheme_palette(id, themes)) {
            c.light = palette.clone();
            c.dark = palette;
            c.dark_mode = Some(dark);
        }
        if let Some(shape) = self.cursor_shape {
            c.cursor_shape = shape;
        }
        if let Some(blink) = self.cursor_blink {
            c.blinking = blink;
        }
        if let Some(lines) = self.scrollback {
            c.scroll_history = lines;
        }
        if let Some(on) = self.copy_on_select {
            c.copy_on_select = on;
        }
        if let Some(on) = self.option_as_meta {
            c.option_as_meta = on;
        }
        if let Some(on) = self.visual_bell {
            c.visual_bell = on;
        }
        if let Some(on) = self.bell_notify {
            c.bell_notify = on;
        }
        if let Some(on) = self.notify_done {
            c.notify_done = on;
        }
        if let Some(secs) = self.notify_after {
            c.notify_after = secs;
        }
        c
    }
}

/// Bảng màu của lựa chọn `id` ("konsole:…" / "zed:…") và nó là nền tối hay không.
fn scheme_palette(id: &str, themes: &[Value]) -> Option<(Palette, bool)> {
    let (source, name) = id.split_once(':')?;
    match source {
        "konsole" => {
            let palette = crate::konsole::scheme(name)?;
            let dark = palette.background.l < 0.5;
            Some((palette, dark))
        }
        "zed" => crate::config::zed_theme(themes, name),
        _ => None,
    }
}

/// Một bảng màu chọn được trong bảng Settings.
pub struct Scheme {
    pub id: String,
    pub name: String,
    pub source: &'static str,
    pub palette: Palette,
}

/// Danh sách để chọn trong bảng Settings: font đơn cách (fontconfig) và bảng màu (Konsole, Zed).
pub struct Choices {
    pub fonts: Vec<String>,
    pub schemes: Vec<Scheme>,
}

impl Choices {
    fn load(themes: &[Value]) -> Choices {
        let mut schemes: Vec<Scheme> = crate::konsole::schemes()
            .into_iter()
            .map(|(stem, name, palette)| Scheme { id: format!("konsole:{stem}"), name, source: "Konsole", palette })
            .collect();
        let mut seen = std::collections::HashSet::new();
        for theme in themes {
            let Some(name) = theme["name"].as_str() else { continue };
            if !seen.insert(name.to_string()) {
                continue;
            }
            if let Some((palette, _)) = crate::config::zed_theme(themes, name) {
                schemes.push(Scheme { id: format!("zed:{name}"), name: name.to_string(), source: "Zed", palette });
            }
        }
        Choices { fonts: mono_fonts(), schemes }
    }
}

/// Họ font đơn cách theo fontconfig, bỏ font emoji / ký hiệu, xếp theo tên.
fn mono_fonts() -> Vec<String> {
    let out = std::process::Command::new("fc-list")
        .args([":spacing=mono", "family"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    parse_font_families(&out)
}

pub fn parse_font_families(fc_list: &str) -> Vec<String> {
    const SKIP: [&str; 6] = ["emoji", "symbols", "signwriting", "lucide", "powerline", "icons"];
    let mut fonts: Vec<String> = fc_list
        .lines()
        .filter_map(|line| line.split(',').next())
        .map(|f| f.trim().replace("\\-", "-"))
        .filter(|f| !f.is_empty() && !SKIP.iter().any(|s| f.to_lowercase().contains(s)))
        .collect();
    fonts.sort_by_key(|f| f.to_lowercase());
    fonts.dedup();
    fonts
}

/// Thiết lập dùng chung cho mọi cửa sổ trong tiến trình.
pub struct Shared {
    base: Config,
    themes: Vec<Value>,
    pub settings: Settings,
    pub config: Rc<Config>,
    choices: OnceCell<Rc<Choices>>,
}

impl Global for Shared {}

impl Shared {
    pub fn load() -> Shared {
        let (base, themes) = Config::base();
        let settings = Settings::load();
        let config = Rc::new(settings.apply(&base, &themes));
        Shared { base, themes, settings, config, choices: OnceCell::new() }
    }

    pub fn base(&self) -> &Config {
        &self.base
    }

    /// Danh sách font và bảng màu, đọc lần đầu mở bảng Settings.
    pub fn choices(&self) -> Rc<Choices> {
        self.choices.get_or_init(|| Rc::new(Choices::load(&self.themes))).clone()
    }

    pub fn change(&mut self, f: impl FnOnce(&mut Settings)) {
        let before = self.settings.clone();
        f(&mut self.settings);
        if self.settings != before {
            self.settings.save();
            self.config = Rc::new(self.settings.apply(&self.base, &self.themes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_skip_unset_keys() {
        let s = Settings {
            font_family: Some("JetBrains Mono".into()),
            font_size: Some(11.5),
            cursor_shape: Some(CursorShape::Bar),
            cursor_blink: Some(Blink::TerminalControlled),
            notify_after: Some(30),
            visual_bell: Some(false),
            ..Default::default()
        };
        let json = s.to_json();
        assert!(json.get("font_weight").is_none());
        assert_eq!(Settings::from_json(&json), s);
        assert_eq!(Settings::from_json(&Value::Null), Settings::default());
    }

    #[test]
    fn chosen_values_override_konsole_and_zed() {
        let (base, themes) = (Config::from_settings(&Value::Null), crate::config::all_themes());
        let s = Settings {
            font_size: Some(12.),
            line_spacing: Some(2.),
            colors: Some("zed:One Light".into()),
            scrollback: Some(50_000),
            notify_done: Some(false),
            ..Default::default()
        };
        let c = s.apply(&base, &themes);
        assert_eq!(c.font_size, 16.);
        assert_eq!(c.font_line_spacing, Some(2.));
        assert_eq!(c.dark_mode, Some(false));
        assert_eq!(c.dark.background, c.light.background);
        assert_eq!(c.scroll_history, 50_000);
        assert!(!c.notify_done);
        assert_eq!(c.font_family, base.font_family);
        // Chưa chọn gì thì giống hệt Konsole / Zed.
        let same = Settings::default().apply(&base, &themes);
        assert_eq!(same.font_size, base.font_size);
        assert!(same.notify_done && same.visual_bell && same.bell_notify);
    }

    #[test]
    fn font_list_drops_emoji_and_keeps_first_name() {
        let out = "Noto Color Emoji\nRobotoMono Nerd Font,RobotoMono Nerd Font Md\nhack\nHack\nRobotoMono Nerd Font\nSymbols Nerd Font\n";
        assert_eq!(parse_font_families(out), vec!["hack", "Hack", "RobotoMono Nerd Font"]);
    }
}
