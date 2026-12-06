//! Mô hình terminal: PTY + lưới chữ của alacritty_terminal. Theo crates/terminal của Zed 1.31
//! (GPL-3.0): cùng cách gom sự kiện, chụp lại màn hình mỗi khung hình, chọn chữ, cuộn và báo chuột.

use std::{borrow::Cow, collections::VecDeque, io, path::PathBuf, sync::Arc};

use alacritty_terminal::{
    event::{Event as AlacEvent, EventListener, Notify, WindowSize},
    event_loop::{EventLoop, Msg, Notifier},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionRange, SelectionType},
    sync::FairMutex,
    term::{Config as TermConfig, SEMANTIC_ESCAPE_CHARS, Term, TermMode, cell::Cell},
    tty,
    vte::ansi::{
        ClearMode, CursorShape, CursorStyle, Handler, NamedPrivateMode, PrivateMode, Rgb,
    },
};
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use gpui::{
    Bounds, ClipboardItem, Context, EventEmitter, Hsla, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point as GpuiPoint, Rgba, ScrollEvent, TouchPhase, point,
    px, size,
};

use crate::{
    config::{Config, Palette},
    keys::to_esc_str,
    mouse::{
        alt_scroll, grid_point, grid_point_and_side, mouse_button_report, mouse_moved_report,
        scroll_report,
    },
};

/// Kéo chuột quá chừng này (px) mới tính là bắt đầu chọn chữ, như Zed.
const SELECTION_DRAG_THRESHOLD: f32 = 2.0;

#[derive(Clone)]
pub struct Listener(UnboundedSender<AlacEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: AlacEvent) {
        self.0.unbounded_send(event).ok();
    }
}

/// Kích thước ô chữ và vùng lưới trên cửa sổ.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TermBounds {
    pub cell_width: Pixels,
    pub line_height: Pixels,
    pub bounds: Bounds<Pixels>,
}

impl TermBounds {
    pub fn num_lines(&self) -> usize {
        ((self.bounds.size.height / self.line_height).floor() as usize).max(1)
    }

    pub fn num_columns(&self) -> usize {
        ((self.bounds.size.width / self.cell_width).floor() as usize).max(2)
    }

    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.num_lines() as u16,
            num_cols: self.num_columns() as u16,
            cell_width: f32::from(self.cell_width) as u16,
            cell_height: f32::from(self.line_height) as u16,
        }
    }
}

impl Default for TermBounds {
    fn default() -> Self {
        TermBounds {
            cell_width: px(5.),
            line_height: px(5.),
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(500.), px(30.))),
        }
    }
}

impl Dimensions for TermBounds {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.num_lines()
    }

    fn columns(&self) -> usize {
        self.num_columns()
    }
}

#[derive(Clone, Debug)]
pub struct IndexedCell {
    pub point: Point,
    pub cell: Cell,
}

/// Ảnh chụp những gì đang thấy trên màn hình, lấy một lần mỗi khung hình (như Content của Zed).
#[derive(Clone)]
pub struct Content {
    pub cells: Vec<IndexedCell>,
    pub mode: TermMode,
    pub display_offset: usize,
    pub selection: Option<SelectionRange>,
    pub cursor_shape: CursorShape,
    pub cursor_point: Point,
    pub cursor_char: char,
    pub bounds: TermBounds,
    pub scrolled_to_bottom: bool,
    pub bottom_row_occupied: bool,
}

impl Default for Content {
    fn default() -> Self {
        Content {
            cells: Vec::new(),
            mode: TermMode::empty(),
            display_offset: 0,
            selection: None,
            cursor_shape: CursorShape::Block,
            cursor_point: Point::new(Line(0), Column(0)),
            cursor_char: ' ',
            bounds: TermBounds::default(),
            scrolled_to_bottom: true,
            bottom_row_occupied: false,
        }
    }
}

pub enum TermEvent {
    TitleChanged,
    Bell,
    BlinkChanged(bool),
    Exited,
}

enum Internal {
    Resize(TermBounds),
    Clear,
    Scroll(Scroll),
    SetSelection(Option<Selection>),
    UpdateSelection(GpuiPoint<Pixels>),
    Copy(Option<bool>),
}

/// Lệnh chạy trong terminal (mặc định: shell của người dùng) và thư mục bắt đầu.
#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub command: Option<(String, Vec<String>)>,
    pub working_directory: Option<PathBuf>,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    events: VecDeque<Internal>,
    pub content: Content,
    pub title: Option<String>,
    pub palette: Palette,
    pub exited: bool,
    selecting: bool,
    mouse_down_position: Option<GpuiPoint<Pixels>>,
    last_mouse: Option<(Point, Side)>,
    scroll_px: Pixels,
    copy_on_select: bool,
    keep_selection_on_copy: bool,
    scroll_multiplier: f32,
    /// Tiến trình chạy trong PTY (shell, hay lệnh của -e).
    pid: u32,
}

impl EventEmitter<TermEvent> for Terminal {}

/// PTY đã mở và shell đã chạy, chưa gắn vào giao diện.
pub struct Spawned {
    term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    rx: futures::channel::mpsc::UnboundedReceiver<AlacEvent>,
    pid: u32,
}

impl Spawned {
    pub fn new(config: &Config, launch: &Launch) -> io::Result<Spawned> {
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let listener = Listener(tx);

        let mut env = config.env.clone();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERM_PROGRAM".into(), "tre-term".into());
        env.insert("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into());
        if crate::gpu_hint::skipped() {
            // tre-term tự tắt việc dò Vulkan cho nó (gpu_hint); shell con thì không.
            env.entry(crate::gpu_hint::DISABLE_VAR.into()).or_default();
        }
        let shell = launch
            .command
            .clone()
            .or_else(|| config.shell.clone())
            .map(|(program, args)| tty::Shell::new(program, args));
        let options = tty::Options {
            shell,
            working_directory: launch.working_directory.clone(),
            drain_on_exit: true,
            env,
            child_signal_mask: None,
        };

        let bounds = TermBounds::default();
        let term_config = TermConfig {
            scrolling_history: config.scroll_history,
            default_cursor_style: CursorStyle {
                shape: match config.cursor_shape {
                    crate::config::CursorShape::Block => CursorShape::Block,
                    crate::config::CursorShape::Underline => CursorShape::Underline,
                    crate::config::CursorShape::Bar => CursorShape::Beam,
                    crate::config::CursorShape::Hollow => CursorShape::HollowBlock,
                },
                blinking: config.blinking == crate::config::Blink::On,
            },
            semantic_escape_chars: format!("{SEMANTIC_ESCAPE_CHARS}─"),
            ..TermConfig::default()
        };
        let mut term = Term::new(term_config, &bounds, listener.clone());
        if !config.alternate_scroll {
            term.unset_private_mode(PrivateMode::Named(NamedPrivateMode::AlternateScroll));
        }
        let term = Arc::new(FairMutex::new(term));

        let pty = tty::new(&options, bounds.window_size(), 0)?;
        let pid = pty.child().id();
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();
        Ok(Spawned { term, notifier, rx, pid })
    }
}

impl Terminal {
    pub fn new(spawned: Spawned, config: &Config, palette: Palette, cx: &mut Context<Self>) -> Self {
        let Spawned { term, notifier, mut rx, pid } = spawned;
        // Gom các sự kiện tới cùng lúc (Zed cũng gom như vậy) rồi xử lý trên luồng giao diện.
        cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while batch.len() < 256 {
                    match rx.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                let alive = this
                    .update(cx, |this, cx| {
                        for event in batch {
                            this.process_event(event, cx);
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();

        Terminal {
            term,
            notifier,
            events: VecDeque::new(),
            content: Content::default(),
            title: None,
            palette,
            exited: false,
            selecting: false,
            mouse_down_position: None,
            last_mouse: None,
            scroll_px: px(0.),
            copy_on_select: config.copy_on_select,
            keep_selection_on_copy: config.keep_selection_on_copy,
            scroll_multiplier: config.scroll_multiplier,
            pid,
        }
    }

    /// Thư mục shell đang đứng (đọc /proc), để mở cửa sổ mới hay trình quản lý file ở đó.
    pub fn cwd(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok()
    }

    fn process_event(&mut self, event: AlacEvent, cx: &mut Context<Self>) {
        match event {
            AlacEvent::Title(title) => {
                self.title = Some(title);
                cx.emit(TermEvent::TitleChanged);
            }
            AlacEvent::ResetTitle => {
                self.title = None;
                cx.emit(TermEvent::TitleChanged);
            }
            AlacEvent::ClipboardStore(_, data) => {
                cx.write_to_clipboard(ClipboardItem::new_string(data))
            }
            AlacEvent::ClipboardLoad(_, format) => {
                let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
                self.write_to_pty(format(&text).into_bytes());
            }
            AlacEvent::PtyWrite(out) => self.write_to_pty(out.into_bytes()),
            AlacEvent::TextAreaSizeRequest(format) => {
                self.write_to_pty(format(self.content.bounds.window_size()).into_bytes())
            }
            AlacEvent::ColorRequest(index, format) => {
                // Trả lời ngay tại đây để giữ đúng thứ tự với các lần ghi PTY khác (như Zed).
                let color = self.term.lock().colors()[index]
                    .unwrap_or_else(|| to_rgb(color_at_index(index, &self.palette)));
                self.write_to_pty(format(color).into_bytes());
            }
            AlacEvent::CursorBlinkingChange => {
                let blinking = self.term.lock().cursor_style().blinking;
                cx.emit(TermEvent::BlinkChanged(blinking));
            }
            AlacEvent::Bell => cx.emit(TermEvent::Bell),
            AlacEvent::Exit | AlacEvent::ChildExit(_) => {
                if !self.exited {
                    self.exited = true;
                    cx.emit(TermEvent::Exited);
                }
            }
            AlacEvent::MouseCursorDirty => {}
            AlacEvent::Wakeup => cx.notify(),
        }
    }

    fn write_to_pty(&self, input: impl Into<Cow<'static, [u8]>>) {
        self.notifier.notify(input.into());
    }

    /// Chữ người dùng gõ: kéo về cuối và bỏ vùng chọn rồi mới gửi, như Zed.
    pub fn input(&mut self, input: impl Into<Cow<'static, [u8]>>) {
        self.events.push_back(Internal::Scroll(Scroll::Bottom));
        self.events.push_back(Internal::SetSelection(None));
        self.write_to_pty(input);
    }

    pub fn try_keystroke(&mut self, keystroke: &Keystroke) -> bool {
        match to_esc_str(keystroke, self.content.mode, false) {
            Some(Cow::Borrowed(s)) => {
                self.input(s.as_bytes());
                true
            }
            Some(Cow::Owned(s)) => {
                self.input(s.into_bytes());
                true
            }
            None => false,
        }
    }

    pub fn paste(&mut self, text: &str) {
        let text = if self.content.mode.contains(TermMode::BRACKETED_PASTE) {
            format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        };
        self.input(text.into_bytes());
    }

    pub fn focus_in(&self) {
        if self.content.mode.contains(TermMode::FOCUS_IN_OUT) {
            self.write_to_pty(&b"\x1b[I"[..]);
        }
    }

    pub fn focus_out(&self) {
        if self.content.mode.contains(TermMode::FOCUS_IN_OUT) {
            self.write_to_pty(&b"\x1b[O"[..]);
        }
    }

    pub fn set_size(&mut self, bounds: TermBounds) {
        if self.content.bounds != bounds {
            self.events.push_back(Internal::Resize(bounds));
        }
    }

    pub fn copy(&mut self, keep_selection: Option<bool>) {
        self.events.push_back(Internal::Copy(keep_selection));
    }

    pub fn clear(&mut self) {
        self.events.push_back(Internal::Clear);
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        self.events.push_back(Internal::Scroll(scroll));
    }

    /// Chuột phải khi chưa chọn gì: chọn từ dưới con trỏ (như Zed) để mục Copy chép được nó. Ô trống
    /// thì không chọn. Trả về `true` nếu đã chọn.
    pub fn select_word_at(&mut self, position: GpuiPoint<Pixels>) -> bool {
        let position = self.relative(position);
        let (point, side) =
            grid_point_and_side(position, self.content.bounds, self.content.display_offset);
        let blank = self
            .content
            .cells
            .iter()
            .find(|c| c.point == point)
            .is_none_or(|c| c.cell.c.is_whitespace());
        if blank {
            return false;
        }
        self.events
            .push_back(Internal::SetSelection(Some(Selection::new(SelectionType::Semantic, point, side))));
        true
    }

    /// Link dưới con trỏ: link OSC 8 của ô đó, hoặc (khi `any_url`) chữ trông như URL.
    pub fn link_at(&self, position: GpuiPoint<Pixels>, any_url: bool) -> Option<String> {
        let point = grid_point(self.relative(position), self.content.bounds, self.content.display_offset);
        self.content
            .cells
            .iter()
            .find(|c| c.point == point)
            .and_then(|c| c.cell.hyperlink())
            .map(|link| link.uri().to_string())
            .or_else(|| any_url.then(|| url_at(&self.content.cells, point)).flatten())
    }

    pub fn select_all(&mut self) {
        let term = self.term.lock();
        let start = Point::new(term.topmost_line(), Column(0));
        let end = Point::new(term.bottommost_line(), term.last_column());
        drop(term);
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        self.events.push_back(Internal::SetSelection(Some(selection)));
    }

    /// Xử lý các việc đang chờ rồi chụp lại màn hình. Gọi mỗi lần vẽ.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let term = self.term.clone();
        let mut term = term.lock_unfair();
        while let Some(event) = self.events.pop_front() {
            self.process_internal(event, &mut term, cx);
        }
        self.content = make_content(&term, self.content.bounds);
    }

    fn process_internal(&mut self, event: Internal, term: &mut Term<Listener>, cx: &mut Context<Self>) {
        match event {
            Internal::Resize(bounds) => {
                self.content.bounds = bounds;
                self.notifier.0.send(Msg::Resize(bounds.window_size())).ok();
                term.resize(bounds);
            }
            Internal::Clear => {
                clear_saved_screen(term);
                cx.notify();
            }
            Internal::Scroll(scroll) => term.scroll_display(scroll),
            Internal::SetSelection(selection) => {
                term.selection = selection;
                write_primary(term, cx);
            }
            Internal::UpdateSelection(position) => {
                let (point, side) =
                    grid_point_and_side(position, self.content.bounds, term.grid().display_offset());
                if let Some(selection) = term.selection.as_mut() {
                    selection.update(point, side);
                    write_primary(term, cx);
                }
            }
            Internal::Copy(keep) => {
                if let Some(text) = term.selection_to_string() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if !keep.unwrap_or(self.keep_selection_on_copy) {
                        self.events.push_back(Internal::SetSelection(None));
                    }
                }
            }
        }
    }

    pub fn mouse_mode(&self, shift: bool) -> bool {
        self.content.mode.intersects(TermMode::MOUSE_MODE) && !shift
    }

    fn mouse_changed(&mut self, point: Point, side: Side) -> bool {
        if self.last_mouse == Some((point, side)) {
            false
        } else {
            self.last_mouse = Some((point, side));
            true
        }
    }

    fn relative(&self, position: GpuiPoint<Pixels>) -> GpuiPoint<Pixels> {
        position - self.content.bounds.bounds.origin
    }

    pub fn mouse_move(&mut self, e: &MouseMoveEvent) {
        if !self.mouse_mode(e.modifiers.shift) {
            return;
        }
        let (point, side) = grid_point_and_side(
            self.relative(e.position),
            self.content.bounds,
            self.content.display_offset,
        );
        if self.mouse_changed(point, side)
            && let Some(bytes) =
                mouse_moved_report(point, e.pressed_button, e.modifiers, self.content.mode)
        {
            self.write_to_pty(bytes);
        }
    }

    pub fn mouse_drag(&mut self, e: &MouseMoveEvent, region: Bounds<Pixels>, cx: &mut Context<Self>) {
        if self.mouse_mode(e.modifiers.shift) {
            return;
        }
        if !self.selecting
            && let Some(down) = self.mouse_down_position
        {
            let d = e.position - down;
            let distance = (f32::from(d.x).powi(2) + f32::from(d.y).powi(2)).sqrt();
            if distance <= SELECTION_DRAG_THRESHOLD {
                return;
            }
        }
        self.selecting = true;
        self.events.push_back(Internal::UpdateSelection(self.relative(e.position)));

        // Kéo ra ngoài mép trên/dưới thì cuộn theo, càng xa càng nhanh.
        if !self.content.mode.contains(TermMode::ALT_SCREEN) {
            let line_height = self.content.bounds.line_height;
            let lines = if e.position.y < region.top() {
                Some(((region.top() - e.position.y).pow(1.1) / line_height).ceil() as i32)
            } else if e.position.y > region.bottom() {
                Some((-(e.position.y - region.bottom()).pow(1.1) / line_height).floor() as i32)
            } else {
                None
            };
            if let Some(lines) = lines {
                self.events.push_back(Internal::Scroll(Scroll::Delta(lines.clamp(-3, 3))));
            }
        }
        cx.notify();
    }

    pub fn mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let position = self.relative(e.position);
        let point = grid_point(position, self.content.bounds, self.content.display_offset);

        if self.mouse_mode(e.modifiers.shift) {
            if let Some(bytes) =
                mouse_button_report(point, e.button, e.modifiers, true, self.content.mode)
            {
                self.write_to_pty(bytes);
            }
            return;
        }
        match e.button {
            MouseButton::Left => {
                self.mouse_down_position = Some(e.position);
                let (point, side) =
                    grid_point_and_side(position, self.content.bounds, self.content.display_offset);
                let kind = match e.click_count {
                    0 => return,
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => return,
                };
                if kind == SelectionType::Simple && e.modifiers.shift {
                    if self.content.selection.is_some() {
                        self.events.push_back(Internal::UpdateSelection(position));
                    } else {
                        self.events.push_back(Internal::SetSelection(Some(Selection::new(
                            kind, point, side,
                        ))));
                    }
                    return;
                }
                self.events
                    .push_back(Internal::SetSelection(Some(Selection::new(kind, point, side))));
            }
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
                    self.paste(&text);
                }
            }
            _ => {}
        }
    }

    pub fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let position = self.relative(e.position);
        if self.mouse_mode(e.modifiers.shift) {
            let point = grid_point(position, self.content.bounds, self.content.display_offset);
            if let Some(bytes) =
                mouse_button_report(point, e.button, e.modifiers, false, self.content.mode)
            {
                self.write_to_pty(bytes);
            }
        } else {
            if e.button == MouseButton::Left && self.copy_on_select {
                self.copy(Some(true));
            }
            if e.button == MouseButton::Left && !self.selecting {
                // Bấm (không kéo) lên link OSC 8 thì mở như Zed; Ctrl+bấm lên chữ trông như URL cũng mở.
                if let Some(url) = self.link_at(e.position, e.modifiers.control) {
                    cx.open_url(&url);
                }
            }
        }
        self.selecting = false;
        self.last_mouse = None;
        self.mouse_down_position = None;
    }

    pub fn scroll_wheel(&mut self, e: &ScrollEvent) {
        let mouse_mode = self.mouse_mode(e.modifiers.shift);
        let multiplier = if mouse_mode { 1. } else { self.scroll_multiplier };
        let Some(lines) = self.scroll_lines(e, multiplier) else { return };
        if lines == 0 {
            return;
        }
        if mouse_mode {
            let point = grid_point(
                self.relative(e.position),
                self.content.bounds,
                self.content.display_offset,
            );
            if let Some(reports) = scroll_report(point, lines, e, self.content.mode) {
                for report in reports {
                    self.write_to_pty(report);
                }
            }
        } else if self
            .content
            .mode
            .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && !e.modifiers.shift
        {
            self.write_to_pty(alt_scroll(lines));
        } else {
            self.events.push_back(Internal::Scroll(Scroll::Delta(lines)));
        }
    }

    fn scroll_lines(&mut self, e: &ScrollEvent, multiplier: f32) -> Option<i32> {
        let line_height = self.content.bounds.line_height;
        match e.touch_phase {
            TouchPhase::Started => {
                self.scroll_px = px(0.);
                None
            }
            TouchPhase::Moved => {
                let old = (self.scroll_px / line_height) as i32;
                self.scroll_px += e.delta.pixel_delta(line_height).y * multiplier;
                let new = (self.scroll_px / line_height) as i32;
                self.scroll_px %= self.content.bounds.bounds.size.height;
                Some(new - old)
            }
            _ => None,
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.notifier.0.send(Msg::Shutdown).ok();
    }
}

fn write_primary(term: &Term<Listener>, cx: &mut Context<Terminal>) {
    if let Some(text) = term.selection_to_string() {
        cx.write_to_primary(ClipboardItem::new_string(text));
    }
}

fn make_content(term: &Term<Listener>, bounds: TermBounds) -> Content {
    let content = term.renderable_content();
    let cells: Vec<IndexedCell> = content
        .display_iter
        .map(|ic| IndexedCell { point: ic.point, cell: ic.cell.clone() })
        .collect();
    let bottom_line = term.screen_lines() as i32 - 1 - content.display_offset as i32;
    let bottom_row_occupied = content.cursor.point.line.0 >= bottom_line
        || cells
            .iter()
            .rev()
            .take_while(|c| c.point.line.0 >= bottom_line)
            .any(|c| c.cell.c != ' ');
    Content {
        cells,
        mode: content.mode,
        display_offset: content.display_offset,
        selection: content.selection,
        cursor_shape: content.cursor.shape,
        cursor_point: content.cursor.point,
        cursor_char: term.grid()[content.cursor.point].c,
        bounds,
        scrolled_to_bottom: content.display_offset == 0,
        bottom_row_occupied,
    }
}

/// Ctrl+Shift+L: xoá phần đã cuộn qua và đưa dòng đang gõ lên đầu (chép từ Zed).
fn clear_saved_screen(term: &mut Term<Listener>) {
    term.clear_screen(ClearMode::Saved);
    let cursor = term.grid().cursor.point;
    term.grid_mut().reset_region(..cursor.line);
    let line: Vec<(usize, Cell)> = term.grid()[cursor.line][..Column(term.grid().columns())]
        .iter()
        .cloned()
        .enumerate()
        .collect();
    for (index, cell) in line {
        term.grid_mut()[Line(0)][Column(index)] = cell;
    }
    term.grid_mut().cursor.point = Point::new(Line(0), term.grid_mut().cursor.point.column);
    let new_cursor = term.grid().cursor.point;
    if (new_cursor.line.0 as usize) < term.screen_lines() - 1 {
        term.grid_mut().reset_region((new_cursor.line + 1)..);
    }
}

/// Chữ trông như URL nằm dưới ô `point` (tách theo khoảng trắng và dấu ngoặc).
pub fn url_at(cells: &[IndexedCell], point: Point) -> Option<String> {
    let row: Vec<&IndexedCell> = cells.iter().filter(|c| c.point.line == point.line).collect();
    let at = row.iter().position(|c| c.point.column == point.column)?;
    let stop = |c: char| c.is_whitespace() || "<>\"'`|(){}[]".contains(c);
    if stop(row[at].cell.c) {
        return None;
    }
    let mut start = at;
    while start > 0 && !stop(row[start - 1].cell.c) {
        start -= 1;
    }
    let mut end = at;
    while end + 1 < row.len() && !stop(row[end + 1].cell.c) {
        end += 1;
    }
    let word: String = row[start..=end].iter().map(|c| c.cell.c).collect();
    let word = word.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let (scheme, rest) = word.split_once("://")?;
    let known = ["http", "https", "file", "ftp", "ssh", "git"];
    (known.contains(&scheme) && !rest.is_empty()).then(|| word.to_string())
}

/// Màu ứng với chỉ số bảng 256 màu (và các tên mở rộng 256..268 của alacritty), như Zed.
pub fn color_at_index(index: usize, p: &Palette) -> Hsla {
    match index {
        0..=15 => p.ansi[index],
        16..=231 => {
            let i = (index - 16) as u8;
            let (r, g, b) = (i / 36, (i % 36) / 6, i % 6);
            let step = |v: u8| if v == 0 { 0 } else { v * 40 + 55 };
            rgb(step(r), step(g), step(b))
        }
        232..=255 => {
            let v = (index - 232) as u8 * 10 + 8;
            rgb(v, v, v)
        }
        256 => p.foreground,
        257 => p.ansi_background,
        258 => p.cursor,
        259..=266 => p.dim[index - 259],
        267 => p.bright_foreground,
        268 => p.dim_foreground,
        _ => gpui::black(),
    }
}

pub fn rgb(r: u8, g: u8, b: u8) -> Hsla {
    Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a: 1. }.into()
}

fn to_rgb(color: Hsla) -> Rgb {
    let c: Rgba = color.into();
    Rgb { r: (c.r * c.a * 255.) as u8, g: (c.g * c.a * 255.) as u8, b: (c.b * c.a * 255.) as u8 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> Vec<IndexedCell> {
        text.chars()
            .enumerate()
            .map(|(i, c)| {
                let mut cell = Cell::default();
                cell.c = c;
                IndexedCell { point: Point::new(Line(0), Column(i)), cell }
            })
            .collect()
    }

    #[test]
    fn urls_are_found_under_the_click() {
        let cells = row("xem (https://zed.dev/docs). nhé");
        assert_eq!(
            url_at(&cells, Point::new(Line(0), Column(10))).as_deref(),
            Some("https://zed.dev/docs")
        );
        assert_eq!(url_at(&cells, Point::new(Line(0), Column(1))), None);
    }

    #[test]
    fn the_256_color_cube_matches_xterm() {
        let p = Config::load().dark;
        let c: Rgba = color_at_index(196, &p).into();
        assert_eq!(((c.r * 255.).round(), (c.g * 255.).round(), (c.b * 255.).round()), (255., 0., 0.));
        let g: Rgba = color_at_index(244, &p).into();
        assert_eq!((g.r * 255.).round(), 128.);
    }
}
