//! Khung nhìn terminal: nhận phím (phím tắt như Zed trên Linux), bộ gõ (IME), nháy con trỏ, cuộn,
//! phóng to chữ, menu chuột phải, tìm kiếm, bảng Settings, chuông và thông báo, thả file vào, tiêu đề
//! cửa sổ, đổi màu theo chế độ sáng/tối của hệ thống.
//! Theo crates/terminal_view/src/terminal_view.rs của Zed 1.31 (GPL-3.0).

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use alacritty_terminal::{grid::Scroll, index::Direction};
use gpui::{
    AnyElement, App, ClipboardEntry, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle,
    Focusable, Hsla, KeyBinding, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, Pixels, Point,
    Render, Rgba, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Subscription, SystemNotification, TouchPhase,
    Window, WindowAppearance, actions, anchored, deferred, div, prelude::*, px, relative,
};

use crate::{
    config::{Blink, Config, Palette},
    element::TerminalElement,
    input::{InputEvent, InputStyle, TextInput},
    menu::{Command, ContextMenu, Row},
    settings::Shared,
    term::{SEARCH_COUNT_LIMIT, TermEvent, Terminal},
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
        Find,
        OpenSettings,
        SearchUp,
        SearchDown,
        CloseSearch,
        CloseSettings,
    ]
);

const CONTEXT: &str = "Terminal";
const SEARCH_CONTEXT: &str = "SearchBar";
const SETTINGS_CONTEXT: &str = "Settings";
/// Màn hình nháy khi có chuông lâu chừng này.
const BELL_FLASH: Duration = Duration::from_millis(120);
/// Chuông ở cửa sổ đang ẩn: mỗi cửa sổ báo nhiều nhất một lần trong chừng này.
const BELL_NOTIFY_GAP: Duration = Duration::from_secs(5);
/// Chu kỳ nháy con trỏ của Zed.
const BLINK_INTERVAL: Duration = Duration::from_millis(500);
/// Ctrl+lăn chuột: GPUI báo 3 dòng mỗi nấc bánh xe, mỗi nấc đổi cỡ chữ 1 px.
const ZOOM_LINES_PER_STEP: f32 = 3.;
/// Ctrl+vuốt bàn di: chừng này px thì cỡ chữ đổi 1 px.
const ZOOM_PX_PER_STEP: f32 = 24.;
const MIN_FONT_SIZE: f32 = 6.;
const MAX_FONT_SIZE: f32 = 100.;
/// Font của menu: font giao diện của TRE; máy không có thì GPUI tự dùng Noto Sans, DejaVu Sans…
pub const MENU_FONT: &str = "Google Sans";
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
        KeyBinding::new("ctrl-shift-f", Find, c),
        KeyBinding::new("ctrl-,", OpenSettings, c),
        // Trong thanh tìm kiếm: Enter / ↑ / F3 lên chỗ cũ hơn, Shift+Enter / ↓ / Shift+F3 xuống.
        KeyBinding::new("enter", SearchUp, Some(SEARCH_CONTEXT)),
        KeyBinding::new("up", SearchUp, Some(SEARCH_CONTEXT)),
        KeyBinding::new("f3", SearchUp, Some(SEARCH_CONTEXT)),
        KeyBinding::new("shift-enter", SearchDown, Some(SEARCH_CONTEXT)),
        KeyBinding::new("down", SearchDown, Some(SEARCH_CONTEXT)),
        KeyBinding::new("shift-f3", SearchDown, Some(SEARCH_CONTEXT)),
        KeyBinding::new("escape", CloseSearch, Some(SEARCH_CONTEXT)),
        KeyBinding::new("escape", CloseSettings, Some(SETTINGS_CONTEXT)),
    ]);
    // macOS: phím Cmd như Terminal.app (Ctrl để dành cho chương trình chạy trong terminal).
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, c),
        KeyBinding::new("cmd-v", Paste, c),
        KeyBinding::new("cmd-a", SelectAll, c),
        KeyBinding::new("cmd-k", Clear, c),
        KeyBinding::new("cmd-=", IncreaseFontSize, c),
        KeyBinding::new("cmd-+", IncreaseFontSize, c),
        KeyBinding::new("cmd--", DecreaseFontSize, c),
        KeyBinding::new("cmd-0", ResetFontSize, c),
        KeyBinding::new("cmd-n", NewWindow, c),
        KeyBinding::new("cmd-w", CloseWindow, c),
        KeyBinding::new("cmd-f", Find, c),
        KeyBinding::new("cmd-,", OpenSettings, c),
        KeyBinding::new("cmd-g", SearchUp, Some(SEARCH_CONTEXT)),
        KeyBinding::new("cmd-shift-g", SearchDown, Some(SEARCH_CONTEXT)),
    ]);
}

/// Thanh tìm kiếm đang mở.
struct SearchBar {
    input: Entity<TextInput>,
    /// Coi chữ gõ vào là biểu thức chính quy.
    regex: bool,
    _subscription: Subscription,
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
    search: Option<SearchBar>,
    settings_open: bool,
    settings_focus: FocusHandle,
    /// Cuộn hai danh sách font / bảng màu trong bảng Settings.
    settings_scrolls: (ScrollHandle, ScrollHandle),
    /// Đang nháy màn hình vì chuông.
    bell_flash: bool,
    bell_epoch: usize,
    last_bell_notice: Option<Instant>,
    /// Đã gửi thông báo cho cửa sổ này (để bỏ đi khi người dùng quay lại).
    notified: bool,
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
            // Thiết lập đổi (bảng Settings của cửa sổ này hay cửa sổ khác): áp ngay.
            cx.observe_global_in::<Shared>(window, |this, window, cx| this.config_changed(window, cx)),
            // Thanh tiêu đề tự vẽ: `button-layout` đổi (hay portal trả về muộn) thì vẽ lại.
            cx.observe_button_layout_changed(window, |_, _, cx| cx.notify()),
            // Sang cửa sổ khác thì menu đóng; quay lại thì bỏ các thông báo của cửa sổ này.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && this.notified {
                    this.notified = false;
                    let id = window.window_handle().window_id().as_u64();
                    for kind in ["bell", "done"] {
                        cx.dismiss_system_notification(&notification_tag(id, kind)).detach();
                    }
                }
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
            search: None,
            settings_open: false,
            settings_focus: cx.focus_handle(),
            settings_scrolls: (ScrollHandle::new(), ScrollHandle::new()),
            bell_flash: false,
            bell_epoch: 0,
            last_bell_notice: None,
            notified: false,
            _subscriptions: subscriptions,
        }
    }

    /// Thiết lập chung vừa đổi: màu, cỡ chữ, con trỏ, cuộn… áp cho cửa sổ này.
    fn config_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let config = cx.global::<Shared>().config.clone();
        if Rc::ptr_eq(&config, &self.config) {
            return;
        }
        if config.font_size != self.config.font_size {
            self.font_size = config.font_size;
        }
        self.config = config.clone();
        self.dark = config.dark_mode.unwrap_or_else(|| is_dark(window.appearance()));
        let palette = self.palette().clone();
        self.terminal.update(cx, |t, _| {
            t.palette = palette;
            t.apply_config(&config);
        });
        if let Some(search) = &self.search {
            let style = self.input_style();
            search.input.update(cx, |input, cx| {
                input.style = style;
                cx.notify();
            });
        }
        self.restart_blink(window, cx);
        cx.notify();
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
                window.set_window_title(title.as_deref().filter(|t| !t.is_empty()).unwrap_or(crate::DISPLAY_NAME));
                // Thanh tiêu đề tự vẽ (titlebar.rs) hiện tên mới.
                if matches!(window.window_decorations(), gpui::Decorations::Client { .. }) {
                    cx.notify();
                }
            }
            TermEvent::BlinkChanged(blinking) => {
                self.terminal_blinking = *blinking;
                self.restart_blink(window, cx);
            }
            TermEvent::Bell => self.bell(window, cx),
            TermEvent::CommandDone { command, elapsed, exit } => {
                let config = &self.config;
                if config.notify_done
                    && !window.is_window_active()
                    && elapsed.as_secs() >= u64::from(config.notify_after)
                {
                    let body = format!("{} · {}", done_text(*exit, *elapsed), self.title(cx));
                    self.notify_system(window, "done", command.clone(), body, cx);
                }
            }
            TermEvent::SearchUpdated => cx.notify(),
            TermEvent::Exited => window.remove_window(),
        }
    }

    fn title(&self, cx: &App) -> String {
        self.terminal.read(cx).title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| crate::DISPLAY_NAME.into())
    }

    /// Chuông: cửa sổ đang xem thì nháy màn hình, đang ẩn thì gửi thông báo.
    fn bell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            if !self.config.visual_bell {
                return;
            }
            self.bell_epoch += 1;
            self.bell_flash = true;
            cx.notify();
            let epoch = self.bell_epoch;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BELL_FLASH).await;
                this.update(cx, |this, cx| {
                    if this.bell_epoch == epoch {
                        this.bell_flash = false;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        } else if self.config.bell_notify && self.last_bell_notice.is_none_or(|t| t.elapsed() > BELL_NOTIFY_GAP) {
            self.last_bell_notice = Some(Instant::now());
            let title = self.title(cx);
            self.notify_system(window, "bell", title, "Bell".into(), cx);
        }
    }

    /// Thông báo của hệ thống; bấm vào thì cửa sổ này được đưa ra trước (xem `main`).
    fn notify_system(&mut self, window: &Window, kind: &str, title: String, body: String, cx: &mut Context<Self>) {
        let id = window.window_handle().window_id().as_u64();
        cx.show_system_notification(SystemNotification {
            tag: notification_tag(id, kind).into(),
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
        });
        self.notified = true;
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
        // Phím gõ trong thanh tìm kiếm hay bảng Settings cũng đi qua đây: không gửi vào terminal.
        if !self.focus_handle.is_focused(window) {
            return;
        }
        self.restart_blink(window, cx);
        if self.menu_key(&event.keystroke, window, cx) {
            return cx.stop_propagation();
        }
        // Phím ra chữ (kể cả qua bộ gõ) để InputHandler nhận, như Zed.
        if event.prefer_character_input && event.keystroke.key_char.is_some() {
            return;
        }
        let enter = event.keystroke.key == "enter";
        let sent = self.terminal.update(cx, |t, cx| {
            let sent = t.try_keystroke(&event.keystroke);
            if sent && enter {
                t.entered(cx);
            }
            sent
        });
        if sent {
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
            let enter = text.contains(['\r', '\n']);
            self.terminal.update(cx, |t, cx| {
                t.input(text.to_string().into_bytes());
                if enter {
                    t.entered(cx);
                }
            });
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
            Command::OpenLink(link) => link.open(cx),
            Command::CopyLink(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Command::Clear => self.terminal.update(cx, |t, _| t.clear()),
            Command::OpenFolder(path) => cx.open_with_system(&path),
            Command::NewWindow => self.new_window(cx),
            Command::CloseWindow => window.remove_window(),
            Command::Find => self.open_search(window, cx),
            Command::Settings => self.open_settings(window, cx),
        }
        cx.notify();
    }

    fn input_style(&self) -> InputStyle {
        let p = self.palette();
        InputStyle {
            text: p.foreground,
            placeholder: mix(p.foreground, p.background, 0.5),
            selection: Hsla { a: 0.3, ..p.ansi[12] },
            cursor: p.foreground,
        }
    }

    /// Ctrl+Shift+F: mở thanh tìm kiếm (chữ đang chọn trên một dòng thành chữ cần tìm), hay đưa con
    /// trỏ về ô tìm kiếm và chọn hết chữ trong đó nếu thanh đã mở.
    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        // Chữ đang chọn chỉ lấy khi mới mở; thanh đang mở thì vùng chọn là chỗ khớp, giữ chữ đã gõ.
        let selected = self.search.is_none().then(|| self.terminal.read(cx).selected_text()).flatten().filter(|t| {
            !t.contains('\n') && !t.trim().is_empty() && t.chars().count() <= 200
        });
        if self.search.is_none() {
            let style = self.input_style();
            let input = cx.new(|cx| TextInput::new("Find", style, cx));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Changed => this.search_changed(cx),
            });
            self.search = Some(SearchBar { input, regex: false, _subscription: subscription });
        }
        let Some(search) = &self.search else { return };
        let input = search.input.clone();
        input.update(cx, |input, cx| match selected {
            Some(text) => input.set_text(&text, cx),
            None => input.select_all_text(cx),
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &self.search else { return };
        let query = search.input.read(cx).text().to_string();
        let regex = search.regex;
        self.terminal.update(cx, |t, cx| t.set_search(&query, regex, cx));
    }

    fn toggle_search_regex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.search.as_mut() else { return };
        search.regex = !search.regex;
        let focus = search.input.focus_handle(cx);
        self.search_changed(cx);
        window.focus(&focus, cx);
    }

    fn search_step(&mut self, direction: Direction, cx: &mut Context<Self>) {
        self.terminal.update(cx, |t, _| t.search_step(direction));
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.terminal.update(cx, |t, _| t.end_search());
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if !self.settings_open {
            let (font, scheme) = crate::panel::selected_rows(cx);
            self.settings_scrolls.0.scroll_to_item(font);
            self.settings_scrolls.1.scroll_to_item(scheme);
        }
        self.settings_open = true;
        window.focus(&self.settings_focus, cx);
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            self.settings_open = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    /// Thanh tìm kiếm nổi ở góc trên bên phải.
    fn render_search(&self, search: &SearchBar, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette();
        let (bg, fg) = (p.background, p.foreground);
        let panel_bg = mix(bg, fg, 0.06);
        let border = mix(bg, fg, 0.16);
        let button_hover = mix(bg, fg, 0.2);
        let muted = mix(fg, bg, 0.45);
        let status = self.terminal.read(cx).search_status;
        let empty = search.input.read(cx).text().is_empty();
        let (label, bad) = search_label(status, empty);
        let button = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .h(px(24.))
                .min_w(px(26.))
                .px(px(5.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .when(on, |d| d.bg(mix(bg, fg, 0.26)))
                .hover(|s| s.bg(button_hover))
                .child(label)
        };
        div()
            .id("search-bar")
            .absolute()
            .top(px(8.))
            .right(px(14.))
            .w(px(420.))
            .max_w(relative(0.94))
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(10.))
            .pr(px(4.))
            .bg(panel_bg)
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .shadow_lg()
            .occlude()
            .cursor_default()
            .key_context(SEARCH_CONTEXT)
            .on_action(cx.listener(|this, _: &SearchUp, _, cx| this.search_step(Direction::Left, cx)))
            .on_action(cx.listener(|this, _: &SearchDown, _, cx| this.search_step(Direction::Right, cx)))
            .on_action(cx.listener(|this, _: &CloseSearch, window, cx| this.close_search(window, cx)))
            .font_family(MENU_FONT)
            .text_size(px(13.5))
            .line_height(px(18.))
            .text_color(fg)
            .child(div().flex_1().min_w(px(60.)).overflow_hidden().child(search.input.clone()))
            .child(div().flex_none().px(px(6.)).text_color(if bad { p.ansi[9] } else { muted }).child(label))
            .child(
                button("search-regex", ".*", search.regex)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_search_regex(window, cx))),
            )
            .child(
                button("search-up", "↑", false)
                    .on_click(cx.listener(|this, _, _, cx| this.search_step(Direction::Left, cx))),
            )
            .child(
                button("search-down", "↓", false)
                    .on_click(cx.listener(|this, _, _, cx| this.search_step(Direction::Right, cx))),
            )
            .child(
                button("search-close", "✕", false)
                    .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
            )
            .into_any_element()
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
        // File đã chép trong trình quản lý file: dán đường dẫn của chúng.
        let paths = item.entries().iter().find_map(|e| match e {
            ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => Some(paths.paths().to_vec()),
            _ => None,
        });
        if let Some(paths) = paths {
            self.terminal.update(cx, |t, _| t.paste_paths(&paths));
            return;
        }
        if let Some(text) = item.text() {
            self.terminal.update(cx, |t, _| t.paste_clipboard(&text));
        }
    }
}

/// Tag của thông báo: id cửa sổ + loại, để bấm vào thì biết đưa cửa sổ nào ra trước.
pub fn notification_tag(window_id: u64, kind: &str) -> String {
    format!("{window_id}:{kind}")
}

/// Id cửa sổ trong tag của thông báo.
pub fn window_of_tag(tag: &str) -> Option<u64> {
    tag.split_once(':')?.0.parse().ok()
}

/// Thông báo lệnh chạy xong: thành công hay lỗi khi biết mã thoát, không thì chỉ nói là xong.
fn done_text(exit: Option<u32>, elapsed: Duration) -> String {
    let time = format_duration(elapsed);
    match exit {
        Some(0) => format!("Succeeded after {time}"),
        Some(code) => format!("Failed (exit code {code}) after {time}"),
        None => format!("Finished after {time}"),
    }
}

/// "42 s", "2 min 05 s", "1 h 03 min".
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {:02} s", s / 60, s % 60),
        _ => format!("{} h {:02} min", s / 3600, s % 3600 / 60),
    }
}

/// Chữ bên phải ô tìm kiếm: "3/27", "No results"…; `true` khi là lỗi (tô đỏ).
fn search_label(status: crate::term::SearchStatus, empty: bool) -> (SharedString, bool) {
    if status.invalid {
        return ("Invalid regex".into(), true);
    }
    if empty {
        return ("".into(), false);
    }
    if status.count == 0 {
        return ("No results".into(), true);
    }
    let total = if status.capped { format!("{SEARCH_COUNT_LIMIT}+") } else { status.count.to_string() };
    let label = match status.index {
        Some(i) => format!("{}/{total}", i + 1),
        None => format!("?/{total}"),
    };
    (label.into(), false)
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
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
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
        let palette = self.palette().clone();
        let background = palette.background;
        let menu = self.menu.as_ref().map(|menu| self.render_menu(menu, cx));
        let search = self.search.as_ref().map(|search| self.render_search(search, cx));
        let settings = self
            .settings_open
            .then(|| crate::panel::render(&palette, &self.settings_focus, &self.settings_scrolls, window, cx));
        let flash = Hsla { a: 0.12, ..palette.foreground };
        let drop_tint = Hsla { a: 0.10, ..palette.ansi[12] };
        let title = SharedString::from(self.title(cx));
        let body = div()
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
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_search(window, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &CloseSettings, window, cx| this.close_settings(window, cx)))
            .on_key_down(cx.listener(Self::key_down))
            // Thả file (từ trình quản lý file…) vào cửa sổ: gõ đường dẫn của chúng như khi dán.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                window.focus(&this.focus_handle, cx);
                this.terminal.update(cx, |t, _| t.paste_paths(paths.paths()));
            }))
            .child(TerminalElement::new(
                self.terminal.clone(),
                cx.entity(),
                self.focus_handle.clone(),
                focused,
                self.should_show_cursor(focused),
            ))
            // Lớp trong suốt phủ terminal: tô màu nhạt khi đang kéo file qua, và khi nháy vì chuông.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .when(self.bell_flash, |d| d.bg(flash))
                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_tint)),
            )
            .children(search)
            .children(settings)
            .children(menu);
        // Compositor không vẽ khung cửa sổ (GNOME): tự vẽ thanh tiêu đề (titlebar.rs).
        let close_menu = cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_menu(cx));
        crate::titlebar::frame(body.into_any_element(), title, &palette, close_menu, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::SearchStatus;

    /// Cửa sổ terminal thật (chạy `cat`) với thanh tiêu đề tự vẽ, menu chuột phải mở ở `menu`.
    #[cfg(target_os = "linux")]
    fn window_with_menu(menu: Point<Pixels>, cx: &mut gpui::TestAppContext) -> (Entity<TerminalView>, &mut gpui::VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(|cx| cx.set_global(Shared::load()));
        let config = Rc::new(Config::load());
        let launch = crate::term::Launch { command: Some(("cat".into(), vec![])), ..Default::default() };
        let spawned = crate::term::Spawned::new(&config, &launch).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let terminal = cx.new(|cx| Terminal::new(spawned, &config, config.dark.clone(), cx));
            TerminalView::new(terminal, config.clone(), window, cx)
        });
        let window = cx.update(|window, _| window.window_handle());
        let decorations = gpui::Decorations::Client { tiling: Default::default() };
        cx.simulate_window_decorations_change(window, decorations);
        cx.run_until_parked();
        view.update(cx, |view, cx| view.deploy_menu(menu, cx));
        cx.run_until_parked();
        (view, cx)
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn pressing_the_title_bar_closes_the_menu(cx: &mut gpui::TestAppContext) {
        let (view, cx) = window_with_menu(gpui::point(px(300.), px(200.)), cx);
        cx.simulate_mouse_down(gpui::point(px(200.), px(18.)), MouseButton::Left, Default::default());
        assert!(view.update(cx, |view, _| view.menu.is_none()));
    }

    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn pressing_the_menu_over_the_title_bar_keeps_it(cx: &mut gpui::TestAppContext) {
        let (view, cx) = window_with_menu(gpui::point(px(100.), px(5.)), cx);
        cx.simulate_mouse_down(gpui::point(px(150.), px(18.)), MouseButton::Left, Default::default());
        assert!(view.update(cx, |view, _| view.menu.is_some()));
    }

    /// Cửa sổ test không làm được `start_window_move`: tới được đó là thanh tiêu đề vẫn giao việc di chuyển.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    #[should_panic(expected = "not implemented")]
    fn dragging_the_title_bar_with_a_menu_open_still_moves_the_window(cx: &mut gpui::TestAppContext) {
        let (_view, cx) = window_with_menu(gpui::point(px(300.), px(200.)), cx);
        cx.simulate_mouse_down(gpui::point(px(200.), px(18.)), MouseButton::Left, Default::default());
        cx.simulate_mouse_move(gpui::point(px(220.), px(18.)), MouseButton::Left, Default::default());
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(format_duration(Duration::from_secs(42)), "42 s");
        assert_eq!(format_duration(Duration::from_secs(125)), "2 min 05 s");
        assert_eq!(format_duration(Duration::from_secs(3780)), "1 h 03 min");
    }

    #[test]
    fn done_notice_tells_success_from_failure() {
        let elapsed = Duration::from_secs(12);
        assert_eq!(done_text(Some(0), elapsed), "Succeeded after 12 s");
        assert_eq!(done_text(Some(101), elapsed), "Failed (exit code 101) after 12 s");
        assert_eq!(done_text(None, elapsed), "Finished after 12 s", "không biết mã thì như trước");
    }

    #[test]
    fn notification_tags_carry_the_window() {
        assert_eq!(window_of_tag(&notification_tag(17, "done")), Some(17));
        assert_eq!(window_of_tag("bogus"), None);
    }

    #[test]
    fn search_label_counts_from_the_top() {
        let status = SearchStatus { count: 27, index: Some(2), ..Default::default() };
        assert_eq!(search_label(status, false), ("3/27".into(), false));
        let capped = SearchStatus { count: SEARCH_COUNT_LIMIT, capped: true, ..Default::default() };
        assert_eq!(search_label(capped, false).0, SharedString::from("?/1000+"));
        assert_eq!(search_label(SearchStatus::default(), false), ("No results".into(), true));
        assert_eq!(search_label(SearchStatus::default(), true), ("".into(), false));
        assert_eq!(search_label(SearchStatus { invalid: true, ..Default::default() }, false).1, true);
    }
}
