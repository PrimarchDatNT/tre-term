//! Khung nhìn terminal: nhận phím (phím tắt như Zed trên Linux), bộ gõ (IME), nháy con trỏ, cuộn,
//! phóng to chữ, menu chuột phải, tiêu đề cửa sổ, đổi màu theo chế độ sáng/tối của hệ thống.
//! Theo crates/terminal_view/src/terminal_view.rs của Zed 1.31 (GPL-3.0).

use std::{rc::Rc, time::Duration};

use alacritty_terminal::grid::Scroll;
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, Entity, FocusHandle, Focusable, Hsla,
    KeyBinding, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, Pixels, Point, Render, Rgba,
    ScrollDelta, ScrollEvent, Subscription, TouchPhase, Window, WindowAppearance, actions, anchored,
    deferred, div, prelude::*, px,
};

use crate::{
    config::{Blink, Config, Palette},
    element::TerminalElement,
    menu::{Command, ContextMenu, Row},
    term::{TermEvent, Terminal},
};

actions!(
    terminal,
    [
        Copy,
        Paste,
        Clear,
        SelectAll,
        ScrollLineUp,
        ScrollLineDown,
        ScrollPageUp,
        ScrollPageDown,
        ScrollToTop,
        ScrollToBottom,
        IncreaseFontSize,
        DecreaseFontSize,
        ResetFontSize,
        SendCtrlDelete,
        NewWindow,
        CloseWindow,
    ]
);

const CONTEXT: &str = "Terminal";
/// Chu kỳ nháy con trỏ của Zed.
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
/// Ctrl+lăn chuột: GPUI báo 3 dòng mỗi nấc bánh xe, mỗi nấc đổi cỡ chữ 1 px.
const ZOOM_LINES_PER_STEP: f32 = 3.;
/// Ctrl+vuốt bàn di: chừng này px thì cỡ chữ đổi 1 px.
const ZOOM_PX_PER_STEP: f32 = 24.;
const MIN_FONT_SIZE: f32 = 6.;
const MAX_FONT_SIZE: f32 = 100.;
/// Font của menu: font giao diện của TRE; máy không có thì GPUI tự dùng Noto Sans, DejaVu Sans…
const MENU_FONT: &str = "Google Sans";
/// Cửa sổ mất focus quá chừng này mới đóng menu: sway gửi mất focus rồi nhận lại ngay mỗi khi có
/// bàn phím mới (bàn phím ảo của bộ gõ, wtype…), không nên vì thế mà đóng menu.
const MENU_BLUR_GRACE: Duration = Duration::from_millis(150);

/// Phím tắt: lấy từ khối "Terminal" trong keymap Linux của Zed, cộng phím phóng to chữ của Zed và
/// Ctrl+Shift+N / Ctrl+Shift+W cho cửa sổ.
pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", Copy, c),
        KeyBinding::new("ctrl-insert", Copy, c),
        KeyBinding::new("copy", Copy, c),
        KeyBinding::new("ctrl-shift-v", Paste, c),
        KeyBinding::new("shift-insert", Paste, c),
        KeyBinding::new("paste", Paste, c),
        KeyBinding::new("ctrl-shift-a", SelectAll, c),
        KeyBinding::new("ctrl-shift-l", Clear, c),
        KeyBinding::new("shift-pageup", ScrollPageUp, c),
        KeyBinding::new("shift-pagedown", ScrollPageDown, c),
        KeyBinding::new("shift-up", ScrollLineUp, c),
        KeyBinding::new("shift-down", ScrollLineDown, c),
        KeyBinding::new("shift-home", ScrollToTop, c),
        KeyBinding::new("shift-end", ScrollToBottom, c),
        KeyBinding::new("ctrl-delete", SendCtrlDelete, c),
        KeyBinding::new("ctrl-=", IncreaseFontSize, c),
        KeyBinding::new("ctrl-+", IncreaseFontSize, c),
        KeyBinding::new("ctrl--", DecreaseFontSize, c),
        KeyBinding::new("ctrl-0", ResetFontSize, c),
        KeyBinding::new("ctrl-shift-n", NewWindow, c),
        KeyBinding::new("ctrl-shift-w", CloseWindow, c),
    ]);
}

pub struct TerminalView {
    pub terminal: Entity<Terminal>,
    pub config: Rc<Config>,
    focus_handle: FocusHandle,
    /// Chữ đang gõ dở trong bộ gõ (chưa chốt).
    pub ime: Option<String>,
    font_size: f32,
    dark: bool,
    blink_visible: bool,
    blink_epoch: usize,
    /// Ứng dụng trong terminal xin con trỏ nháy (DECSCUSR).
    terminal_blinking: bool,
    /// Menu chuột phải đang mở.
    menu: Option<ContextMenu>,
    /// Phần lăn chuột (giữ Ctrl) chưa đủ một bậc cỡ chữ.
    zoom_scroll: f32,
    _subscriptions: Vec<Subscription>,
}

impl TerminalView {
    pub fn new(
        terminal: Entity<Terminal>,
        config: Rc<Config>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let dark = config.dark_mode.unwrap_or_else(|| is_dark(window.appearance()));
        terminal.update(cx, |t, _| {
            t.palette = if dark { config.dark.clone() } else { config.light.clone() }
        });
        let subscriptions = vec![
            cx.observe(&terminal, |_, _, cx| cx.notify()),
            cx.subscribe_in(&terminal, window, Self::on_terminal_event),
            cx.on_focus_in(&focus_handle, window, Self::focus_in),
            cx.on_focus_out(&focus_handle, window, |this, _, window, cx| this.focus_out(window, cx)),
            cx.observe_window_appearance(window, |this, window, cx| {
                if this.config.dark_mode.is_none() {
                    this.set_dark(is_dark(window.appearance()), cx);
                }
            }),
            // Gõ phím khác phím điều khiển menu (gõ chữ, phím tắt) thì menu đóng; chỉ nhấn rồi thả
            // Shift, Ctrl… thì không.
            cx.observe_keystrokes(|this, event, _, cx| {
                let key = &event.keystroke;
                if this.menu.is_some() && !is_menu_key(key) && !is_modifier_tap(key) {
                    this.close_menu(cx);
                }
            }),
            // Sang cửa sổ khác thì menu đóng.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() || this.menu.is_none() {
                    return;
                }
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(MENU_BLUR_GRACE).await;
                    this.update_in(cx, |this, window, cx| {
                        if !window.is_window_active() {
                            this.close_menu(cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }),
        ];
        TerminalView {
            terminal,
            font_size: config.font_size,
            config,
            focus_handle,
            ime: None,
            dark,
            blink_visible: true,
            blink_epoch: 0,
            terminal_blinking: false,
            menu: None,
            zoom_scroll: 0.,
            _subscriptions: subscriptions,
        }
    }

    pub fn palette(&self) -> &Palette {
        if self.dark { &self.config.dark } else { &self.config.light }
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        if self.dark != dark {
            self.dark = dark;
            let palette = self.palette().clone();
            self.terminal.update(cx, |t, _| t.palette = palette);
            cx.notify();
        }
    }

    fn on_terminal_event(
        &mut self,
        terminal: &Entity<Terminal>,
        event: &TermEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TermEvent::TitleChanged => {
                let title = terminal.read(cx).title.clone();
                window.set_window_title(title.as_deref().filter(|t| !t.is_empty()).unwrap_or("Terminal"));
            }
            TermEvent::BlinkChanged(blinking) => {
                self.terminal_blinking = *blinking;
                self.restart_blink(window, cx);
            }
            TermEvent::Bell => {}
            TermEvent::Exited => window.remove_window(),
        }
    }

    fn blink_enabled(&self) -> bool {
        match self.config.blinking {
            Blink::Off => false,
            Blink::On => true,
            Blink::TerminalControlled => self.terminal_blinking,
        }
    }

    /// Hiện con trỏ ngay (vừa gõ phím, vừa nhận focus) rồi mới nháy tiếp, như BlinkManager của Zed.
    fn restart_blink(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.blink_epoch += 1;
        self.blink_visible = true;
        cx.notify();
        if !self.blink_enabled() || !self.focus_handle.is_focused(window) {
            return;
        }
        let epoch = self.blink_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let keep = this.update(cx, |this, cx| {
                    if this.blink_epoch != epoch {
                        return false;
                    }
                    this.blink_visible = !this.blink_visible;
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn should_show_cursor(&self, focused: bool) -> bool {
        !focused || !self.blink_enabled() || self.blink_visible
    }

    fn focus_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal.read(cx).focus_in();
        self.restart_blink(window, cx);
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn focus_out(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.blink_epoch += 1;
        self.blink_visible = true;
        self.terminal.read(cx).focus_out();
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.restart_blink(window, cx);
        if self.menu_key(&event.keystroke, window, cx) {
            return cx.stop_propagation();
        }
        // Phím ra chữ (kể cả qua bộ gõ) để InputHandler nhận, như Zed.
        if event.prefer_character_input && event.keystroke.key_char.is_some() {
            return;
        }
        if self.terminal.update(cx, |t, _| t.try_keystroke(&event.keystroke)) {
            cx.stop_propagation();
        }
    }

    pub fn set_marked_text(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return self.clear_marked_text(cx);
        }
        self.ime = Some(text);
        cx.notify();
    }

    pub fn marked_text_range(&self) -> Option<std::ops::Range<usize>> {
        self.ime.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    pub fn clear_marked_text(&mut self, cx: &mut Context<Self>) {
        if self.ime.take().is_some() {
            cx.notify();
        }
    }

    pub fn commit_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !text.is_empty() {
            self.terminal.update(cx, |t, _| t.input(text.to_string().into_bytes()));
        }
    }

    pub fn scroll_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        // Ctrl+lăn chuột: lăn lên chữ to ra, lăn xuống chữ nhỏ lại, như trình duyệt.
        if event.modifiers.control {
            if matches!(event.touch_phase, TouchPhase::Started) {
                self.zoom_scroll = 0.;
            }
            self.zoom_scroll += match event.delta {
                ScrollDelta::Lines(l) => l.y / ZOOM_LINES_PER_STEP,
                ScrollDelta::Pixels(p) => f32::from(p.y) / ZOOM_PX_PER_STEP,
            };
            let steps = self.zoom_scroll.trunc();
            if steps != 0. {
                self.zoom_scroll -= steps;
                self.zoom(steps, cx);
            }
            return cx.stop_propagation();
        }
        self.terminal.update(cx, |t, _| t.scroll_wheel(event));
    }

    fn zoom(&mut self, steps: f32, cx: &mut Context<Self>) {
        self.font_size = (self.font_size + steps).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        cx.notify();
    }

    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.font_size = self.config.font_size;
        cx.notify();
    }

    /// Cỡ chữ so với cỡ trong thiết lập, theo phần trăm (hiện trong menu).
    fn zoom_percent(&self) -> u32 {
        (self.font_size / self.config.font_size * 100.).round() as u32
    }

    /// Ctrl+Shift+N hay mục New Window: cửa sổ mới trong cùng tiến trình, mở ở thư mục shell đang
    /// đứng (như terminal mới trong Zed); không biết thì ở thư mục nhà.
    fn new_window(&mut self, cx: &mut Context<Self>) {
        let mut launch = crate::parse_args(std::iter::empty::<String>()).ok().flatten().unwrap_or_default();
        if let Some(dir) = self.terminal.read(cx).cwd() {
            launch.working_directory = Some(dir);
        }
        let config = self.config.clone();
        cx.defer(move |cx| crate::open_window(config, &launch, cx));
    }

    /// Chuột phải: mở menu ở chỗ bấm. Chưa chọn gì thì chọn từ dưới con trỏ như Zed.
    pub fn deploy_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (has_selection, link, folder) = self.terminal.update(cx, |t, _| {
            let has_selection = t.content.selection.is_some() || t.select_word_at(position);
            (has_selection, t.link_at(position, true), t.cwd())
        });
        self.menu = Some(ContextMenu::new(position, has_selection, link, folder));
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn hover_row(&mut self, index: usize, hovered: bool, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.as_mut() else { return };
        if hovered && menu.is_selectable(index) {
            menu.selected = Some(index);
        } else if !hovered && menu.selected == Some(index) {
            menu.selected = None;
        }
        cx.notify();
    }

    /// Phím khi menu đang mở: ↑/↓ chọn dòng, Enter làm, ←/→ đổi cỡ chữ ở dòng Zoom, Esc đóng.
    fn menu_key(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        if !is_menu_key(keystroke) {
            return false;
        }
        let on_zoom = menu.selected_row() == Some(&Row::Zoom);
        match keystroke.key.as_str() {
            "escape" => self.close_menu(cx),
            "up" => menu.move_selection(-1),
            "down" => menu.move_selection(1),
            "left" if on_zoom => self.zoom(-1., cx),
            "right" if on_zoom => self.zoom(1., cx),
            "enter" => match menu.selected_row().cloned() {
                Some(Row::Item { command, enabled: true, .. }) => self.run_command(command, window, cx),
                Some(Row::Zoom) => self.reset_zoom(cx),
                _ => {}
            },
            _ => {}
        }
        cx.notify();
        true
    }

    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match command {
            Command::Copy => self.terminal.update(cx, |t, _| t.copy(None)),
            Command::Paste => self.paste(&Paste, window, cx),
            Command::SelectAll => self.terminal.update(cx, |t, _| t.select_all()),
            Command::OpenLink(url) => cx.open_url(&url),
            Command::CopyLink(url) => cx.write_to_clipboard(ClipboardItem::new_string(url)),
            Command::Clear => self.terminal.update(cx, |t, _| t.clear()),
            Command::OpenFolder(path) => cx.open_with_system(&path),
            Command::NewWindow => self.new_window(cx),
            Command::CloseWindow => window.remove_window(),
        }
        cx.notify();
    }

    /// Menu nổi trên terminal. Lớp trong suốt phủ cả cửa sổ để bấm ra ngoài thì chỉ đóng menu (chuột
    /// phải chỗ khác thì mở lại menu ở đó), không chọn chữ hay gửi chuột vào terminal.
    fn render_menu(&self, menu: &ContextMenu, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette();
        let (bg, fg) = (p.background, p.foreground);
        let panel_bg = mix(bg, fg, 0.06);
        let border = mix(bg, fg, 0.16);
        let row_hover = mix(bg, fg, 0.13);
        let button_hover = mix(bg, fg, 0.24);
        let muted = mix(fg, bg, 0.45);
        let disabled = mix(fg, bg, 0.62);

        let rows = menu.rows.iter().enumerate().map(|(i, row)| {
            let selected = menu.selected == Some(i);
            let line = || {
                div()
                    .id(i)
                    .mx(px(4.))
                    .h(px(28.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(32.))
                    .when(selected, |d| d.bg(row_hover))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_row(i, *hovered, cx)))
            };
            match row {
                Row::Separator => div().h(px(1.)).mx(px(8.)).my(px(4.)).bg(border).into_any_element(),
                Row::Item { label, hint, command, enabled } => {
                    let command = command.clone();
                    line()
                        .px(px(10.))
                        .text_color(if *enabled { fg } else { disabled })
                        .when(*enabled, |d| {
                            d.on_click(cx.listener(move |this, _, window, cx| {
                                this.run_command(command.clone(), window, cx)
                            }))
                        })
                        .child(*label)
                        .children(
                            hint.clone()
                                .map(|h| div().text_color(if *enabled { muted } else { disabled }).child(h)),
                        )
                        .into_any_element()
                }
                Row::Zoom => {
                    let button = |id: &'static str| {
                        div()
                            .id(id)
                            .h(px(22.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(button_hover))
                    };
                    line()
                        .pl(px(10.))
                        .pr(px(4.))
                        .child("Zoom")
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .child(
                                    button("zoom-out")
                                        .w(px(26.))
                                        .on_click(cx.listener(|this, _, _, cx| this.zoom(-1., cx)))
                                        .child("−"),
                                )
                                .child(
                                    button("zoom-reset")
                                        .w(px(52.))
                                        .text_color(muted)
                                        .on_click(cx.listener(|this, _, _, cx| this.reset_zoom(cx)))
                                        .child(format!("{}%", self.zoom_percent())),
                                )
                                .child(
                                    button("zoom-in")
                                        .w(px(26.))
                                        .on_click(cx.listener(|this, _, _, cx| this.zoom(1., cx)))
                                        .child("+"),
                                ),
                        )
                        .into_any_element()
                }
            }
        });

        let panel = div()
            .id("terminal-menu")
            .occlude()
            .min_w(px(250.))
            .py(px(4.))
            .bg(panel_bg)
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .shadow_lg()
            .font_family(MENU_FONT)
            .text_size(px(13.5))
            .line_height(px(18.))
            .text_color(fg)
            .children(rows);

        deferred(
            div()
                .id("terminal-menu-overlay")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .cursor_default()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close_menu(cx)))
                .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, _, cx| this.close_menu(cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, e: &MouseDownEvent, _, cx| {
                        if this.terminal.read(cx).mouse_mode(e.modifiers.shift) {
                            this.close_menu(cx);
                        } else {
                            this.deploy_menu(e.position, cx);
                        }
                    }),
                )
                .on_scroll(cx.listener(|this, _, _, cx| this.close_menu(cx)))
                // Gần mép cửa sổ thì menu tự lật lên trên / sang trái.
                .child(anchored().position(menu.position).child(panel)),
        )
        .with_priority(1)
        .into_any_element()
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        self.terminal.update(cx, |t, _| t.scroll(scroll));
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.terminal.update(cx, |t, _| t.copy(None));
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        // Ảnh trong clipboard: chuyển Ctrl+V cho ứng dụng (Claude Code, v.v. tự đọc ảnh), như Zed.
        if matches!(item.entries().first(), Some(ClipboardEntry::Image(image)) if !image.bytes.is_empty()) {
            self.terminal.update(cx, |t, _| t.input(&b"\x16"[..]));
            return;
        }
        if let Some(text) = item.text() {
            self.terminal.update(cx, |t, _| t.paste(&text));
        }
    }
}

/// Phím điều khiển menu (không kèm phím bổ trợ).
fn is_menu_key(keystroke: &Keystroke) -> bool {
    !keystroke.modifiers.modified()
        && matches!(keystroke.key.as_str(), "up" | "down" | "left" | "right" | "enter" | "escape")
}

/// Nhấn rồi thả riêng một phím bổ trợ: GPUI báo thành phím "shift", "control"…
fn is_modifier_tap(keystroke: &Keystroke) -> bool {
    matches!(keystroke.key.as_str(), "shift" | "control" | "alt" | "platform" | "function")
}

/// Pha màu `a` với `b` theo tỉ lệ `t` (0: `a`, 1: `b`), để menu ăn theo màu của theme.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Rgba { r: lerp(a.r, b.r), g: lerp(a.g, b.g), b: lerp(a.b, b.b), a: 1. }.into()
}

fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let background = self.palette().background;
        let menu = self.menu.as_ref().map(|menu| self.render_menu(menu, cx));
        div()
            .id("terminal-view")
            .relative()
            .size_full()
            .bg(background)
            .track_focus(&self.focus_handle)
            .key_context(CONTEXT)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &Clear, _, cx| {
                this.terminal.update(cx, |t, _| t.clear());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.terminal.update(cx, |t, _| t.select_all());
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ScrollLineUp, _, cx| this.scroll(Scroll::Delta(1), cx)))
            .on_action(cx.listener(|this, _: &ScrollLineDown, _, cx| this.scroll(Scroll::Delta(-1), cx)))
            .on_action(cx.listener(|this, _: &ScrollPageUp, _, cx| this.scroll(Scroll::PageUp, cx)))
            .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| this.scroll(Scroll::PageDown, cx)))
            .on_action(cx.listener(|this, _: &ScrollToTop, _, cx| this.scroll(Scroll::Top, cx)))
            .on_action(cx.listener(|this, _: &ScrollToBottom, _, cx| this.scroll(Scroll::Bottom, cx)))
            .on_action(cx.listener(|this, _: &IncreaseFontSize, _, cx| this.zoom(1., cx)))
            .on_action(cx.listener(|this, _: &DecreaseFontSize, _, cx| this.zoom(-1., cx)))
            .on_action(cx.listener(|this, _: &ResetFontSize, _, cx| this.reset_zoom(cx)))
            .on_action(cx.listener(|this, _: &NewWindow, _, cx| this.new_window(cx)))
            .on_action(cx.listener(|this, _: &SendCtrlDelete, _, cx| {
                this.terminal.update(cx, |t, _| t.input(&b"\x1b[3;5~"[..]));
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .on_key_down(cx.listener(Self::key_down))
            .child(TerminalElement::new(
                self.terminal.clone(),
                cx.entity(),
                self.focus_handle.clone(),
                focused,
                self.should_show_cursor(focused),
            ))
            .children(menu)
    }
}
