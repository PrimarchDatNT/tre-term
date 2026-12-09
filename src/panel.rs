//! Bảng Settings (Ctrl+, hay mục Settings… trong menu chuột phải): tấm nổi bên phải cửa sổ, terminal
//! bên trái vẫn thấy để xem ngay kết quả. Mỗi lần bấm là đổi `Settings`, ghi file và áp cho mọi cửa sổ
//! (`Shared::change`); chưa đổi gì thì vẫn theo Konsole / Zed.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, Hsla, ScrollHandle, SharedString, Stateful,
    Window, div, prelude::*, px, relative,
};

use crate::{
    config::{Blink, Config, CursorShape, Palette},
    settings::{SCROLLBACK_MAX, Settings, Shared},
    view::{MENU_FONT, TerminalView, mix},
};

const WIDTH: f32 = 440.;
const LIST_HEIGHT: f32 = 190.;
const ROW_HEIGHT: f32 = 28.;

/// Cỡ chữ trong bảng là điểm (pt) như Konsole.
const PT_PER_PX: f32 = 72. / 96.;
const WEIGHTS: [(f32, &str); 9] = [
    (100., "Thin"),
    (200., "ExtraLight"),
    (300., "Light"),
    (400., "Regular"),
    (500., "Medium"),
    (600., "SemiBold"),
    (700., "Bold"),
    (800., "ExtraBold"),
    (900., "Black"),
];
const SCROLLBACKS: [(usize, &str); 4] = [(1_000, "1,000"), (10_000, "10,000"), (50_000, "50,000"), (SCROLLBACK_MAX, "100,000")];
const NOTIFY_AFTER: [(u32, &str); 4] = [(5, "5 s"), (10, "10 s"), (30, "30 s"), (60, "1 min")];

/// Màu của bảng, pha từ màu terminal như menu chuột phải.
#[derive(Clone, Copy)]
struct Colors {
    fg: Hsla,
    muted: Hsla,
    panel: Hsla,
    field: Hsla,
    border: Hsla,
    hover: Hsla,
    selected: Hsla,
    accent: Hsla,
}

impl Colors {
    fn new(p: &Palette) -> Colors {
        let (bg, fg) = (p.background, p.foreground);
        Colors {
            fg,
            muted: mix(fg, bg, 0.45),
            panel: mix(bg, fg, 0.05),
            field: bg,
            border: mix(bg, fg, 0.16),
            hover: mix(bg, fg, 0.12),
            selected: mix(bg, fg, 0.2),
            accent: p.ansi[12],
        }
    }
}

/// Vị trí font và bảng màu đang dùng trong hai danh sách (để cuộn tới khi mở bảng). Dòng 0 là "Default".
pub fn selected_rows(cx: &App) -> (usize, usize) {
    let shared = cx.global::<Shared>();
    let choices = shared.choices();
    let font = shared
        .settings
        .font_family
        .as_ref()
        .and_then(|f| choices.fonts.iter().position(|x| x == f))
        .map_or(0, |i| i + 1);
    let scheme = shared
        .settings
        .colors
        .as_ref()
        .and_then(|c| choices.schemes.iter().position(|x| &x.id == c))
        .map_or(0, |i| i + 1);
    (font, scheme)
}

fn change(cx: &mut App, f: impl FnOnce(&mut Settings)) {
    cx.update_global::<Shared, _>(|shared, _| shared.change(f));
}

pub fn render(
    palette: &Palette,
    focus: &FocusHandle,
    scrolls: &(ScrollHandle, ScrollHandle),
    _window: &mut Window,
    cx: &mut Context<TerminalView>,
) -> AnyElement {
    let c = Colors::new(palette);
    let shared = cx.global::<Shared>();
    let settings = shared.settings.clone();
    let config = shared.config.clone();
    let base: Config = shared.base().clone();
    let choices = shared.choices();

    // Font: danh sách họ font đơn cách.
    let default_font = format!("Default ({})", base.font_family);
    let mut font_rows = vec![list_row(
        "font-default",
        c,
        settings.font_family.is_none(),
        div().child(default_font),
        cx.listener(|_, _, _, cx| change(cx, |s| s.font_family = None)),
    )];
    for (i, family) in choices.fonts.iter().enumerate() {
        let selected = settings.font_family.as_deref() == Some(family.as_str());
        let name = family.clone();
        font_rows.push(list_row(
            ("font", i),
            c,
            selected,
            div().child(family.clone()),
            cx.listener(move |_, _, _, cx| {
                let name = name.clone();
                change(cx, move |s| s.font_family = Some(name))
            }),
        ));
    }

    let pt = (config.font_size * PT_PER_PX * 2.).round() / 2.;
    let size = stepper(
        "size",
        c,
        format_pt(pt),
        cx.listener(move |_, _, _, cx| change(cx, |s| s.font_size = Some((pt - 0.5).max(6.)))),
        cx.listener(move |_, _, _, cx| change(cx, |s| s.font_size = Some((pt + 0.5).min(48.)))),
    );
    let weight = ((config.font_weight / 100.).round() * 100.).clamp(100., 900.);
    let weight_name = WEIGHTS.iter().find(|w| w.0 == weight).map_or("", |w| w.1);
    let weight = stepper(
        "weight",
        c,
        format!("{weight_name} ({weight})"),
        cx.listener(move |_, _, _, cx| change(cx, |s| s.font_weight = Some((weight - 100.).max(100.)))),
        cx.listener(move |_, _, _, cx| change(cx, |s| s.font_weight = Some((weight + 100.).min(900.)))),
    );
    let spacing = config.font_line_spacing;
    let spacing_label = match spacing {
        Some(px) => format!("+{px} px"),
        None => format!("×{}", config.line_height),
    };
    let spacing = stepper(
        "spacing",
        c,
        spacing_label,
        cx.listener(move |_, _, _, cx| change(cx, |s| s.line_spacing = Some((spacing.unwrap_or(1.) - 1.).max(0.)))),
        cx.listener(move |_, _, _, cx| change(cx, |s| s.line_spacing = Some((spacing.unwrap_or(-1.) + 1.).min(20.)))),
    );

    // Màu: bảng màu Konsole và theme Zed.
    let base_palette = if base.dark_mode.unwrap_or(true) { &base.dark } else { &base.light };
    let mut scheme_rows = vec![list_row(
        "scheme-default",
        c,
        settings.colors.is_none(),
        scheme_label(c, base_palette, "Default".into(), ""),
        cx.listener(|_, _, _, cx| change(cx, |s| s.colors = None)),
    )];
    for (i, scheme) in choices.schemes.iter().enumerate() {
        let selected = settings.colors.as_deref() == Some(scheme.id.as_str());
        let id = scheme.id.clone();
        scheme_rows.push(list_row(
            ("scheme", i),
            c,
            selected,
            scheme_label(c, &scheme.palette, scheme.name.clone().into(), scheme.source),
            cx.listener(move |_, _, _, cx| {
                let id = id.clone();
                change(cx, move |s| s.colors = Some(id))
            }),
        ));
    }

    let shapes = segmented(
        "shape",
        c,
        [
            ("Block", CursorShape::Block),
            ("Bar", CursorShape::Bar),
            ("Underline", CursorShape::Underline),
            ("Hollow", CursorShape::Hollow),
        ]
        .map(|(label, shape)| {
            (label, config.cursor_shape == shape, cx.listener(move |_, _, _, cx| change(cx, |s| s.cursor_shape = Some(shape))))
        }),
    );
    let blinks = segmented(
        "blink",
        c,
        [("Off", Blink::Off), ("On", Blink::On), ("App decides", Blink::TerminalControlled)].map(|(label, blink)| {
            (label, config.blinking == blink, cx.listener(move |_, _, _, cx| change(cx, |s| s.cursor_blink = Some(blink))))
        }),
    );
    let scrollback = segmented(
        "scrollback",
        c,
        SCROLLBACKS.map(|(lines, label)| {
            (label, config.scroll_history == lines, cx.listener(move |_, _, _, cx| change(cx, |s| s.scrollback = Some(lines))))
        }),
    );
    let notify_after = segmented(
        "notify-after",
        c,
        NOTIFY_AFTER.map(|(secs, label)| {
            (label, config.notify_after == secs, cx.listener(move |_, _, _, cx| change(cx, |s| s.notify_after = Some(secs))))
        }),
    );

    let copy_on_select = config.copy_on_select;
    let option_as_meta = config.option_as_meta;
    let visual_bell = config.visual_bell;
    let bell_notify = config.bell_notify;
    let notify_done = config.notify_done;

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .px(px(16.))
        .pt(px(12.))
        .pb(px(8.))
        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Settings"))
        .child(
            div()
                .id("settings-close")
                .w(px(26.))
                .h(px(24.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(c.hover))
                .child("✕")
                .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx))),
        );

    let body = div()
        .id("settings-scroll")
        .flex_1()
        .overflow_y_scroll()
        .px(px(16.))
        .pb(px(16.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(note(c, "Changes apply to every tre-term window right away."))
        .child(section(c, "Font"))
        .child(list_box("fonts", c, &scrolls.0, font_rows))
        .child(row(c, "Size", size))
        .child(row(c, "Weight", weight))
        .child(row(c, "Line spacing", spacing))
        .child(section(c, "Colors"))
        .child(list_box("schemes", c, &scrolls.1, scheme_rows))
        .child(section(c, "Cursor"))
        .child(row(c, "Shape", shapes))
        .child(row(c, "Blink", blinks))
        .child(section(c, "Scrolling"))
        .child(row(c, "Lines kept", scrollback))
        .child(section(c, "Selection"))
        .child(toggle_row(
            "copy-on-select",
            c,
            "Copy selected text to the clipboard",
            copy_on_select,
            cx.listener(move |_, _, _, cx| change(cx, |s| s.copy_on_select = Some(!copy_on_select))),
        ))
        // macOS: Option như Alt (Linux thì Alt luôn là Alt, không cần dòng này).
        .when(cfg!(target_os = "macos"), |body| {
            body.child(section(c, "Keyboard")).child(toggle_row(
                "option-as-meta",
                c,
                "Use Option as Alt (Option+C sends Alt+C, not \"ç\")",
                option_as_meta,
                cx.listener(move |_, _, _, cx| change(cx, |s| s.option_as_meta = Some(!option_as_meta))),
            ))
        })
        .child(section(c, "Bell & notifications"))
        .child(toggle_row(
            "visual-bell",
            c,
            "Flash the window on bell",
            visual_bell,
            cx.listener(move |_, _, _, cx| change(cx, |s| s.visual_bell = Some(!visual_bell))),
        ))
        .child(toggle_row(
            "bell-notify",
            c,
            "Notify on bell in a background window",
            bell_notify,
            cx.listener(move |_, _, _, cx| change(cx, |s| s.bell_notify = Some(!bell_notify))),
        ))
        .child(toggle_row(
            "notify-done",
            c,
            "Notify when a command finishes in a background window",
            notify_done,
            cx.listener(move |_, _, _, cx| change(cx, |s| s.notify_done = Some(!notify_done))),
        ))
        .child(div().when(!notify_done, |d| d.opacity(0.45)).child(row(c, "…if it ran at least", notify_after)));

    let path = crate::settings::path().map(|p| {
        let home = std::env::var("HOME").unwrap_or_default();
        let p = p.to_string_lossy().into_owned();
        match p.strip_prefix(&home) {
            Some(rest) if !home.is_empty() => format!("~{rest}"),
            _ => p,
        }
    });
    let footer = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .px(px(16.))
        .py(px(10.))
        .border_t_1()
        .border_color(c.border)
        .child(div().text_size(px(12.)).text_color(c.muted).overflow_hidden().children(path))
        .child(
            div()
                .id("settings-reset")
                .flex_none()
                .px(px(10.))
                .h(px(26.))
                .rounded(px(6.))
                .border_1()
                .border_color(c.border)
                .flex()
                .items_center()
                .hover(|s| s.bg(c.hover))
                .child("Reset all")
                .on_click(cx.listener(|_, _, _, cx| change(cx, |s| *s = Settings::default()))),
        );

    div()
        .id("settings-panel")
        .absolute()
        .top_0()
        .right_0()
        .h_full()
        .w(px(WIDTH))
        .max_w(relative(1.))
        .flex()
        .flex_col()
        .bg(c.panel)
        .border_l_1()
        .border_color(c.border)
        .shadow_lg()
        .occlude()
        .cursor_default()
        .track_focus(focus)
        .key_context("Settings")
        .font_family(MENU_FONT)
        .text_size(px(13.5))
        .line_height(px(18.))
        .text_color(c.fg)
        .child(header)
        .child(body)
        .child(footer)
        .into_any_element()
}

fn format_pt(pt: f32) -> String {
    if pt.fract() == 0. { format!("{pt:.0} pt") } else { format!("{pt:.1} pt") }
}

type Click = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>;

fn note(c: Colors, text: &'static str) -> Div {
    div().pt(px(2.)).text_size(px(12.5)).text_color(c.muted).child(text)
}

fn section(c: Colors, title: &'static str) -> Div {
    div().pt(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.fg).child(title)
}

fn row(c: Colors, label: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .min_h(px(32.))
        .child(div().text_color(c.muted).child(label))
        .child(control)
}

fn list_box(id: &'static str, c: Colors, scroll: &ScrollHandle, rows: Vec<Stateful<Div>>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(LIST_HEIGHT))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p(px(3.))
        .bg(c.field)
        .border_1()
        .border_color(c.border)
        .rounded(px(6.))
        .children(rows)
}

fn list_row(
    id: impl Into<gpui::ElementId>,
    c: Colors,
    selected: bool,
    content: Div,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(ROW_HEIGHT))
        .px(px(8.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .overflow_hidden()
        .when(selected, |d| d.bg(c.selected).font_weight(FontWeight::SEMIBOLD))
        .when(!selected, |d| d.hover(|s| s.bg(c.hover)))
        .child(content.flex_1().overflow_hidden())
        .on_click(on_click)
}

/// Ô mẫu màu (nền + 6 màu chữ) cạnh tên bảng màu.
fn scheme_label(c: Colors, p: &Palette, name: SharedString, source: &'static str) -> Div {
    let swatch = div()
        .flex_none()
        .w(px(58.))
        .h(px(18.))
        .rounded(px(4.))
        .bg(p.background)
        .border_1()
        .border_color(c.border)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(2.))
        .children((1..7).map(|i| div().w(px(5.)).h(px(10.)).rounded(px(1.)).bg(p.ansi[i])));
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(swatch)
        .child(div().flex_1().overflow_hidden().child(name))
        .child(div().flex_none().text_size(px(12.)).text_color(c.muted).font_weight(FontWeight::NORMAL).child(source))
}

fn stepper(
    id: &'static str,
    c: Colors,
    value: String,
    minus: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    plus: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let button = |key: &'static str, label: &'static str, f: Click| {
        div()
            .id((id, if key == "-" { 0usize } else { 1 }))
            .w(px(28.))
            .h(px(26.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(c.hover))
            .child(label)
            .on_click(f)
    };
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .bg(c.field)
        .border_1()
        .border_color(c.border)
        .rounded(px(6.))
        .child(button("-", "−", Box::new(minus)))
        .child(div().min_w(px(118.)).flex().justify_center().child(value))
        .child(button("+", "+", Box::new(plus)))
}

fn segmented<const N: usize>(
    id: &'static str,
    c: Colors,
    options: [(&'static str, bool, impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static); N],
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(2.))
        .bg(c.field)
        .border_1()
        .border_color(c.border)
        .rounded(px(6.))
        .children(options.into_iter().enumerate().map(|(i, (label, on, f))| {
            div()
                .id((id, i))
                .px(px(9.))
                .h(px(24.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .when(on, |d| d.bg(c.selected).font_weight(FontWeight::SEMIBOLD))
                .when(!on, |d| d.text_color(c.muted).hover(|s| s.bg(c.hover)))
                .child(label)
                .on_click(f)
        }))
}

fn toggle_row(
    id: &'static str,
    c: Colors,
    label: &'static str,
    on: bool,
    f: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let switch = div()
        .flex_none()
        .w(px(34.))
        .h(px(20.))
        .rounded(px(10.))
        .p(px(2.))
        .flex()
        .when(on, |d| d.bg(c.accent).justify_end())
        .when(!on, |d| d.bg(c.selected).justify_start())
        .child(div().w(px(16.)).h(px(16.)).rounded(px(8.)).bg(if on { c.field } else { c.muted }));
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .min_h(px(32.))
        .rounded(px(5.))
        .child(div().flex_1().min_w(px(0.)).child(label))
        .child(switch)
        .on_click(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_sizes_print_without_needless_decimals() {
        assert_eq!(format_pt(12.), "12 pt");
        assert_eq!(format_pt(11.5), "11.5 pt");
    }
}
