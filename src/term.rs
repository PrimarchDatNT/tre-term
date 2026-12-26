//! Mô hình terminal: PTY + lưới chữ của alacritty_terminal. Theo crates/terminal của Zed 1.31
//! (GPL-3.0): cùng cách gom sự kiện, chụp lại màn hình mỗi khung hình, chọn chữ, cuộn và báo chuột.

use std::{
    borrow::Cow,
    collections::VecDeque,
    fs::File,
    io,
    os::fd::AsRawFd,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event as AlacEvent, EventListener, Notify, WindowSize},
    event_loop::{EventLoop, Msg, Notifier},
    grid::{Dimensions, Scroll},
    index::{Boundary, Column, Direction, Line, Point, Side},
    selection::{Selection, SelectionRange, SelectionType},
    sync::FairMutex,
    term::{
        Config as TermConfig, SEMANTIC_ESCAPE_CHARS, Term, TermMode,
        cell::Cell,
        search::{Match, RegexIter, RegexSearch},
    },
    tty,
    vte::ansi::{
        ClearMode, CursorShape, CursorStyle, Handler, NamedPrivateMode, PrivateMode, Rgb,
    },
};
use futures::{StreamExt, channel::mpsc::UnboundedSender};
use gpui::{
    Bounds, ClipboardItem, Context, EventEmitter, Hsla, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point as GpuiPoint, Rgba, ScrollEvent, Task, TouchPhase,
    point, px, size,
};

use crate::{
    config::{Config, Palette},
    keys::to_esc_str,
    links::{self, Link},
    marks::{SharedLog, TapPty, activity, foreground, last_child},
    mouse::{
        alt_scroll, grid_point, grid_point_and_side, mouse_button_report, mouse_moved_report,
        scroll_report,
    },
};

/// Kéo chuột quá chừng này (px) mới tính là bắt đầu chọn chữ, như Zed.
const SELECTION_DRAG_THRESHOLD: f32 = 2.0;
/// Đếm kết quả tìm kiếm tới chừng này thì thôi (hiện "1000+").
pub const SEARCH_COUNT_LIMIT: usize = 1000;
/// Nhấn Enter rồi chừng này mới xem lệnh đã chạy chưa, và cứ chừng này lại xem nó còn chạy không (lệnh không in
/// gì thì không có dịp nào khác).
const CHECK_DELAY: Duration = Duration::from_millis(400);
/// Shell không cho biết dòng lệnh xong chưa mà đứng yên ở tiền cảnh chừng này thì coi như đã xong.
const IDLE_SHELL: Duration = Duration::from_secs(2);
/// Lệnh xong rồi chừng này mới lấy mã thoát: shell lấy lại terminal trước, in dấu xong lệnh sau (fish: vài ms).
const EXIT_CODE_DELAY: Duration = Duration::from_millis(300);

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
    /// Đang tìm kiếm: các chỗ khớp trên màn hình; chỗ đang đứng là vùng chọn.
    pub search_active: bool,
    pub search_matches: Vec<Match>,
    /// Phần ngoài màn hình của dòng chữ bị xuống dòng tự động ở mép trên và mép dưới, để tìm link.
    pub above: Vec<char>,
    pub below: Vec<char>,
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
            search_active: false,
            search_matches: Vec::new(),
            above: Vec::new(),
            below: Vec::new(),
        }
    }
}

pub enum TermEvent {
    TitleChanged,
    Bell,
    BlinkChanged(bool),
    /// Lệnh chạy ở tiền cảnh đã xong, shell lấy lại terminal. `exit` là mã thoát nếu biết chắc, khi đó
    /// `command` là cả dòng lệnh đã gõ.
    CommandDone { command: String, elapsed: Duration, exit: Option<u32> },
    /// Kết quả tìm kiếm đổi (số chỗ khớp, chỗ đang đứng).
    SearchUpdated,
    Exited,
}

/// Tìm kiếm đang mở.
struct Search {
    regex: RegexSearch,
    /// Chỗ bắt đầu tìm (đáy màn hình lúc gõ chữ đầu tiên): gõ thêm chữ thì tìm lại từ đây.
    origin: Option<Point>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SearchStatus {
    pub count: usize,
    /// Chỗ đang đứng, đếm từ trên xuống (0 là trên cùng).
    pub index: Option<usize>,
    /// Đếm tới SEARCH_COUNT_LIMIT thì thôi.
    pub capped: bool,
    /// Biểu thức chính quy sai.
    pub invalid: bool,
}

/// Lệnh đang chạy ở tiền cảnh (không phải shell).
struct Running {
    pgid: i32,
    command: String,
    /// `command` là tên của chính nhóm này, không phải của lệnh trước nó trong chuỗi.
    named: bool,
    since: Instant,
}

impl Running {
    fn new(pgid: i32, since: Instant) -> Running {
        let mut running = Running { pgid, command: "Command".to_string(), named: false, since };
        running.read_name();
        running
    }

    /// Không đọc được tên khi tiến trình đầu nhóm đã thoát (lệnh ngắn quá, hay `echo x` trong `echo x | lệnh`) hay
    /// chưa kịp `exec`: giữ tên đang có, vì vẫn phải báo lúc xong.
    fn read_name(&mut self) {
        let command = command_of(self.pgid);
        if !command.is_empty() {
            self.command = command;
            self.named = true;
        }
    }

    /// Nhóm này vừa ra tiền cảnh.
    fn switch_to(&mut self, pgid: i32) {
        self.pgid = pgid;
        self.named = false;
        self.read_name();
    }

    /// Một lần xem lại, `seen` là nhóm thấy ở lần trước. Nhóm đã chạy một lúc mà vẫn không có tên thì đừng để tên
    /// lệnh trước: `make; (cd dist && ./deploy)` mà báo "make" là chỉ nhầm lệnh.
    fn look_again(&mut self, seen: Option<i32>) {
        self.read_name();
        if seen == Some(self.pgid) && !self.named {
            self.command = "Command".to_string();
        }
    }
}

/// Ai đang ở tiền cảnh của PTY.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Front {
    /// Một lệnh, đây là nhóm tiến trình của nó.
    Command(i32),
    /// Shell, mà dòng lệnh chưa xong: giữa hai lệnh của một vòng lặp, hay nó đang tự làm (`while`, `read`…).
    Shell,
    /// Shell, đang chờ gõ ở dấu nhắc.
    Prompt,
}

/// Lệnh vừa xong, đang chờ dấu của shell để biết mã thoát.
struct Finished {
    pgid: i32,
    command: String,
    elapsed: Duration,
}

enum Internal {
    Resize(TermBounds),
    Clear,
    Scroll(Scroll),
    SetSelection(Option<Selection>),
    UpdateSelection(GpuiPoint<Pixels>),
    Copy(Option<bool>),
    /// Tìm chỗ khớp: `None` là tìm lại từ chỗ bắt đầu (vừa gõ chữ), hướng là sang chỗ kế tiếp.
    SearchJump(Option<Direction>),
    Options(Box<TermConfig>),
}

/// Lệnh chạy trong terminal (mặc định: shell của người dùng), thư mục bắt đầu và tên cửa sổ.
#[derive(Clone, Debug, Default)]
pub struct Launch {
    pub command: Option<(String, Vec<String>)>,
    pub working_directory: Option<PathBuf>,
    /// Tên cửa sổ khi chương trình trong terminal chưa đặt tên nào (`-T`), như xterm.
    pub title: Option<String>,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    events: VecDeque<Internal>,
    pub content: Content,
    pub title: Option<String>,
    /// Tên cửa sổ của `-T`: dùng khi chương trình chưa đặt tên, hay đặt lại tên mặc định.
    default_title: Option<String>,
    pub palette: Palette,
    pub exited: bool,
    selecting: bool,
    mouse_down_position: Option<GpuiPoint<Pixels>>,
    last_mouse: Option<(Point, Side)>,
    scroll_px: Pixels,
    copy_on_select: bool,
    keep_selection_on_copy: bool,
    option_as_meta: bool,
    scroll_multiplier: f32,
    /// Tiến trình chạy trong PTY (shell, hay lệnh của -e).
    pid: u32,
    /// Bản sao đầu PTY để hỏi nhóm tiến trình đang ở tiền cảnh (tcgetpgrp), như Konsole.
    master: Option<File>,
    running: Option<Running>,
    finished: Option<Finished>,
    command_log: SharedLog,
    last_enter: Option<Instant>,
    /// Vòng xem lại (`watch`), có khi một dòng lệnh đang chạy.
    watcher: Option<Task<()>>,
    search: Option<Search>,
    pub search_status: SearchStatus,
}

impl EventEmitter<TermEvent> for Terminal {}

/// PTY đã mở và shell đã chạy, chưa gắn vào giao diện.
pub struct Spawned {
    term: Arc<FairMutex<Term<Listener>>>,
    notifier: Notifier,
    rx: futures::channel::mpsc::UnboundedReceiver<AlacEvent>,
    pid: u32,
    master: Option<File>,
    command_log: SharedLog,
    title: Option<String>,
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
        #[cfg(target_os = "macos")]
        mac_env(&mut env);
        let shell = launch
            .command
            .clone()
            .or_else(|| config.shell.clone())
            .or_else(default_shell)
            .map(|(program, args)| tty::Shell::new(program, args));
        let options = tty::Options {
            shell,
            working_directory: launch.working_directory.clone(),
            drain_on_exit: true,
            env,
            child_signal_mask: None,
        };

        let bounds = TermBounds::default();
        let mut term = Term::new(term_config(config), &bounds, listener.clone());
        if !config.alternate_scroll {
            term.unset_private_mode(PrivateMode::Named(NamedPrivateMode::AlternateScroll));
        }
        let term = Arc::new(FairMutex::new(term));

        let pty = tty::new(&options, bounds.window_size(), 0)?;
        let pid = pty.child().id();
        let master = pty.file().try_clone().ok();
        let command_log = SharedLog::default();
        let pty = TapPty::new(pty, command_log.clone());
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let notifier = Notifier(event_loop.channel());
        event_loop.spawn();
        Ok(Spawned { term, notifier, rx, pid, master, command_log, title: launch.title.clone() })
    }
}

/// Phần thiết lập lõi terminal (cuộn, kiểu con trỏ) lấy từ `Config`.
fn term_config(config: &Config) -> TermConfig {
    TermConfig {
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
    }
}

impl Terminal {
    pub fn new(spawned: Spawned, config: &Config, palette: Palette, cx: &mut Context<Self>) -> Self {
        let Spawned { term, notifier, mut rx, pid, master, command_log, title } = spawned;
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
                        this.check_foreground(cx);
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
            title: title.clone(),
            default_title: title,
            palette,
            exited: false,
            selecting: false,
            mouse_down_position: None,
            last_mouse: None,
            scroll_px: px(0.),
            copy_on_select: config.copy_on_select,
            keep_selection_on_copy: config.keep_selection_on_copy,
            option_as_meta: config.option_as_meta,
            scroll_multiplier: config.scroll_multiplier,
            pid,
            master,
            running: None,
            finished: None,
            command_log,
            last_enter: None,
            watcher: None,
            search: None,
            search_status: SearchStatus::default(),
        }
    }

    /// Thiết lập vừa đổi (bảng Settings): áp cho terminal đang chạy.
    pub fn apply_config(&mut self, config: &Config) {
        self.copy_on_select = config.copy_on_select;
        self.keep_selection_on_copy = config.keep_selection_on_copy;
        self.option_as_meta = config.option_as_meta;
        self.scroll_multiplier = config.scroll_multiplier;
        self.events.push_back(Internal::Options(Box::new(term_config(config))));
    }

    /// Đang ở ô mật khẩu: chữ gõ vào không được hiện ra màn hình.
    pub fn at_password_prompt(&self) -> bool {
        self.master.as_ref().is_some_and(password_prompt)
    }

    fn front(&self) -> Front {
        let Some(master) = &self.master else { return Front::Prompt };
        if let Some(pgid) = foreground(master).filter(|&pgid| pgid != self.pid as i32) {
            return Front::Command(pgid);
        }
        // Shell có phát dấu thì tự nói dòng lệnh xong chưa. Shell khác (bash, zsh) chỉ ở dấu nhắc mới tắt ICANON để
        // tự đọc từng phím; fish thì tắt cả ở giữa hai lệnh, nên không dùng cách này cho nó được.
        let running = self.command_log.lock().line_running();
        let busy = running.unwrap_or_else(|| local_flags(master).is_some_and(|flags| flags & libc::ICANON != 0));
        if busy { Front::Shell } else { Front::Prompt }
    }

    /// Xem lệnh ở tiền cảnh vừa bắt đầu hay vừa xong. Gọi sau mỗi đợt chữ từ PTY (lệnh xong thì shell
    /// in lại dấu nhắc) và đều đều trong lúc dòng lệnh chạy (`watch`).
    fn check_foreground(&mut self, cx: &mut Context<Self>) -> Front {
        if self.exited {
            return Front::Prompt;
        }
        let front = self.front();
        match (self.running.as_mut(), front) {
            (Some(running), Front::Command(pgid)) => {
                // `lệnh1; lệnh2`: tính cả chuỗi là một lần chạy, tên theo lệnh sau cùng.
                if running.pgid != pgid {
                    running.switch_to(pgid);
                    self.command_log.lock().started();
                }
            }
            (None, Front::Command(pgid)) => {
                // Lệnh trước vừa xong thì lệnh này (gõ sẵn) đã chạy: báo lệnh trước đã, rồi mới quên mã thoát của nó.
                self.report_finished(cx);
                self.command_log.lock().started();
                let since = self.last_enter.filter(|t| t.elapsed() < Duration::from_secs(3)).unwrap_or_else(Instant::now);
                self.running = Some(Running::new(pgid, since));
                self.watch(cx);
            }
            (_, Front::Shell) => self.watch(cx),
            (Some(_), Front::Prompt) => self.line_over(Instant::now(), cx),
            (None, Front::Prompt) => {}
        }
        front
    }

    /// Dòng lệnh đã xong lúc `end`.
    fn line_over(&mut self, end: Instant, cx: &mut Context<Self>) {
        self.stop_running(end);
        // Không có gì để báo thì thôi, kẻo lần xem ở dưới lại bật vòng `watch` vừa dừng vì shell đứng yên.
        if self.finished.is_none() {
            return;
        }
        if !self.command_log.lock().trusted() {
            return self.report_finished(cx);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EXIT_CODE_DELAY).await;
            this.update(cx, |this, cx| {
                // Dòng gõ sẵn đã chạy mà chưa in gì thì chỉ lúc này mới thấy nó.
                this.check_foreground(cx);
                this.report_finished(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Lệnh ở tiền cảnh không còn ở đó nữa: chờ báo.
    fn stop_running(&mut self, end: Instant) {
        if let Some(Running { pgid, command, since, .. }) = self.running.take() {
            self.finished = Some(Finished { pgid, command, elapsed: end - since });
        }
    }

    fn report_finished(&mut self, cx: &mut Context<Self>) {
        let Some(Finished { pgid, command, elapsed }) = self.finished.take() else { return };
        let known = self.command_log.lock().take();
        // Còn tiến trình nào của nó thì lệnh mới dừng (Ctrl+Z) chứ chưa xong; mã fish báo lúc này là của lệnh
        // trước nó.
        let (command, exit) = match known.filter(|_| !group_exists(pgid)) {
            // Mã là của cả dòng lệnh đã gõ, nên tên cũng phải là cả dòng.
            Some((line, code)) => {
                (shorten(&line.split_whitespace().collect::<Vec<_>>().join(" "), 60), Some(code))
            }
            None => (command, None),
        };
        cx.emit(TermEvent::CommandDone { command, elapsed, exit });
    }

    /// Vừa nhấn Enter: lệnh không in gì lúc bắt đầu (sleep, cp lâu…) thì phải tự xem lại.
    pub fn entered(&mut self, cx: &mut Context<Self>) {
        self.last_enter = Some(Instant::now());
        self.watcher = None;
        self.watch(cx);
    }

    /// Xem lại đều đều tới khi dòng lệnh xong: trong `a; b`, `a` xong và `b` chạy mà không in gì thì không có dịp nào
    /// khác để thấy, và `b` vừa ra tiền cảnh có khi chưa `exec` nên chưa có tên.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.watcher.is_some() {
            return;
        }
        self.watcher = Some(cx.spawn(async move |this, cx| {
            let (mut seen, mut idle) = (None, None);
            loop {
                cx.background_executor().timer(CHECK_DELAY).await;
                let over = this.update(cx, |this, cx| {
                    let over = match this.check_foreground(cx) {
                        Front::Command(pgid) => {
                            if let Some(running) = &mut this.running {
                                running.look_again(seen);
                            }
                            (seen, idle) = (Some(pgid), None);
                            false
                        }
                        Front::Shell => {
                            idle = this.idle_shell(idle);
                            let over = idle.map(|(_, since)| since).filter(|since| since.elapsed() >= IDLE_SHELL);
                            if let Some(end) = over {
                                this.line_over(end, cx);
                            }
                            over.is_some()
                        }
                        Front::Prompt => true,
                    };
                    if over {
                        this.watcher = None;
                    }
                    over
                });
                if over.unwrap_or(true) {
                    break;
                }
            }
        }));
    }

    /// Shell ở tiền cảnh mà không làm gì từ lúc nào, kèm `activity` lúc đó. Để nhận ra dấu nhắc của shell không tự đọc
    /// từng phím (dash), và `make; read` đang chờ gõ. Shell sẽ phát dấu khi xong thì khỏi đoán.
    fn idle_shell(&self, before: Option<(u64, Instant)>) -> Option<(u64, Instant)> {
        if !self.command_log.lock().end_unknown() {
            return None;
        }
        let now = activity(self.pid as i32)?;
        before.filter(|&(activity, _)| activity == now).or_else(|| Some((now, Instant::now())))
    }

    /// Đặt chữ cần tìm; rỗng là thôi tìm. `regex`: coi chữ là biểu thức chính quy (không thì tìm
    /// đúng chữ đó). Chữ thường hết thì không phân biệt hoa thường (như alacritty).
    pub fn set_search(&mut self, query: &str, regex: bool, cx: &mut Context<Self>) {
        if query.is_empty() {
            if self.search.take().is_some() {
                self.events.push_back(Internal::SetSelection(None));
            }
            self.search_status = SearchStatus::default();
            cx.emit(TermEvent::SearchUpdated);
            cx.notify();
            return;
        }
        let pattern = if regex { query.to_string() } else { escape_regex(query) };
        match RegexSearch::new(&pattern) {
            Ok(compiled) => {
                let origin = self.search.as_ref().and_then(|s| s.origin);
                self.search = Some(Search { regex: compiled, origin });
                self.events.push_back(Internal::SearchJump(None));
            }
            Err(_) => {
                self.search = None;
                self.search_status = SearchStatus { invalid: true, ..SearchStatus::default() };
                cx.emit(TermEvent::SearchUpdated);
            }
        }
        cx.notify();
    }

    /// Sang chỗ khớp kế tiếp: `Direction::Left` là lên trên (cũ hơn), `Right` là xuống dưới.
    pub fn search_step(&mut self, direction: Direction) {
        if self.search.is_some() {
            self.events.push_back(Internal::SearchJump(Some(direction)));
        }
    }

    /// Đóng thanh tìm kiếm: bỏ tô các chỗ khớp, giữ vùng chọn ở chỗ đang đứng (để chép được).
    pub fn end_search(&mut self) {
        self.search = None;
        self.search_status = SearchStatus::default();
    }

    /// Chữ đang chọn (để làm chữ cần tìm).
    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    /// Thả file vào cửa sổ hay dán file đã chép: đường dẫn (có nháy khi cần), cách nhau bởi dấu cách.
    pub fn paste_paths(&mut self, paths: &[PathBuf]) {
        let text: Vec<String> = paths.iter().map(|p| shell_quote(&p.to_string_lossy())).collect();
        if !text.is_empty() {
            self.paste(&(text.join(" ") + " "));
        }
    }

    /// Thư mục shell đang đứng (đọc /proc), để mở cửa sổ mới hay trình quản lý file ở đó.
    #[cfg(not(target_os = "macos"))]
    pub fn cwd(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok()
    }

    /// Thư mục shell đang đứng (macOS: libproc, không có /proc).
    #[cfg(target_os = "macos")]
    pub fn cwd(&self) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt as _;
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        // SAFETY: `info` là vùng nhớ đủ `size` byte cho PROC_PIDVNODEPATHINFO.
        let n = unsafe {
            libc::proc_pidinfo(self.pid as libc::c_int, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size)
        };
        if n != size {
            return None;
        }
        let path: Vec<u8> = info.pvi_cdir.vip_path.iter().flatten().map(|&c| c as u8).take_while(|&b| b != 0).collect();
        (!path.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_vec(path)))
    }

    fn process_event(&mut self, event: AlacEvent, cx: &mut Context<Self>) {
        match event {
            AlacEvent::Title(title) => {
                self.title = Some(title);
                cx.emit(TermEvent::TitleChanged);
            }
            AlacEvent::ResetTitle => {
                self.title = self.default_title.clone();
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
            AlacEvent::Exit => {
                if !self.exited {
                    self.exited = true;
                    // `cargo build; exit`: cửa sổ sắp đóng nên báo ngay, không chờ được mã thoát nữa.
                    self.stop_running(Instant::now());
                    self.report_finished(cx);
                    cx.emit(TermEvent::Exited);
                }
            }
            // `Exit` tới ngay sau, khi đã đọc hết những gì shell in ra (kể cả dấu mã thoát cuối cùng).
            AlacEvent::ChildExit(_) | AlacEvent::MouseCursorDirty => {}
            AlacEvent::Wakeup => cx.notify(),
        }
    }

    fn write_to_pty(&self, input: impl Into<Cow<'static, [u8]>>) {
        self.notifier.notify(input.into());
    }

    /// Chữ người dùng gõ: kéo về cuối và bỏ vùng chọn rồi mới gửi, như Zed.
    pub fn input(&mut self, input: impl Into<Cow<'static, [u8]>>) {
        let input: Cow<'static, [u8]> = input.into();
        let enters = input.iter().filter(|b| matches!(b, b'\r' | b'\n')).count();
        if enters > 0 {
            let shell = self.pid as i32;
            let shell_in_front = self.master.as_ref().and_then(foreground) == Some(shell);
            self.command_log.lock().entered(enters, shell_in_front, || last_child(shell));
        }
        self.events.push_back(Internal::Scroll(Scroll::Bottom));
        self.events.push_back(Internal::SetSelection(None));
        self.write_to_pty(input);
    }

    pub fn try_keystroke(&mut self, keystroke: &Keystroke) -> bool {
        match to_esc_str(keystroke, self.content.mode, self.option_as_meta) {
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

    /// Dán chữ từ clipboard. Ở dấu nhắc shell (không phải màn hình phụ của vim, less…), chữ chỉ gồm
    /// đường dẫn file (file đã chép trong trình quản lý file) thì dán thành đường dẫn có nháy.
    pub fn paste_clipboard(&mut self, text: &str) {
        if !self.content.mode.contains(TermMode::ALT_SCREEN)
            && let Some(paths) = clipboard_paths(text, |p| p.exists())
        {
            return self.paste_paths(&paths);
        }
        self.paste(text);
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

    /// Link dưới con trỏ: link OSC 8 của ô đó, hoặc (khi `any`) chữ trông như URL hay đường dẫn tới một file
    /// có thật. Hỏi hệ thống file nên chỉ gọi khi bấm chuột, đừng gọi mỗi lần vẽ hay mỗi lần chuột nhích.
    pub fn link_at(&self, position: GpuiPoint<Pixels>, any: bool) -> Option<Link> {
        let point = grid_point(self.relative(position), self.content.bounds, self.content.display_offset);
        let osc8 = self.content.cells.iter().find(|c| c.point == point).and_then(|c| c.cell.hyperlink());
        if let Some(link) = osc8 {
            return Some(Link::Url(link.uri().to_string()));
        }
        if !any {
            return None;
        }
        let (text, at) = links::line_at(&self.content, point)?;
        let (cwd, home) = (self.cwd(), std::env::var_os("HOME").map(PathBuf::from));
        links::link_in(&text, at, |path| links::existing_file(path, cwd.as_deref(), home.as_deref()))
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
        if let Some(search) = self.search.as_mut() {
            self.content.search_active = true;
            self.content.search_matches = visible_matches(&term, &mut search.regex);
        }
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
            Internal::SearchJump(step) => {
                let Some(search) = self.search.as_mut() else { return };
                self.search_status = search_jump(term, search, step);
                cx.emit(TermEvent::SearchUpdated);
            }
            Internal::Options(options) => term.set_options(*options),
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

    // `cx` chỉ dùng cho vùng chọn chính (Linux).
    #[cfg_attr(not(any(target_os = "linux", target_os = "freebsd")), allow(unused_variables))]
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
            // Vùng chọn chính (bấm nút giữa để dán) chỉ có trên Linux.
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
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
                // Bấm (không kéo) lên link OSC 8 thì mở như Zed; Ctrl+bấm lên URL hay đường dẫn file cũng mở.
                if let Some(link) = self.link_at(e.position, e.modifiers.control) {
                    link.open(cx);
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

/// Tìm chỗ khớp kế tiếp (hay gần chỗ bắt đầu nhất khi `step` là `None`), chọn nó, cuộn tới nó và
/// đếm tổng số chỗ khớp.
fn search_jump(term: &mut Term<Listener>, search: &mut Search, step: Option<Direction>) -> SearchStatus {
    let bottom_line = term.screen_lines() as i32 - 1 - term.grid().display_offset() as i32;
    let bottom = Point::new(Line(bottom_line), term.last_column());
    let origin = *search.origin.get_or_insert(bottom);
    let focused = term.selection.as_ref().and_then(|s| s.to_range(term));
    let (direction, from) = match (step, focused) {
        (Some(Direction::Left), Some(range)) => (Direction::Left, range.start.sub(&*term, Boundary::None, 1)),
        (Some(Direction::Right), Some(range)) => (Direction::Right, range.end.add(&*term, Boundary::None, 1)),
        (Some(direction), None) => (direction, origin),
        (None, _) => (Direction::Left, origin),
    };
    let found = term.search_next(&mut search.regex, from, direction, Side::Left, None);
    match &found {
        Some(m) => {
            let mut selection = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
            selection.update(*m.end(), Side::Right);
            term.selection = Some(selection);
            term.scroll_to_point(*m.start());
        }
        None => term.selection = None,
    }
    let mut status = SearchStatus::default();
    let start = Point::new(term.topmost_line(), Column(0));
    let end = Point::new(term.bottommost_line(), term.last_column());
    for m in RegexIter::new(start, end, Direction::Right, term, &mut search.regex) {
        if status.count == SEARCH_COUNT_LIMIT {
            status.capped = true;
            break;
        }
        if found.as_ref().is_some_and(|f| f.start() == m.start()) {
            status.index = Some(status.count);
        }
        status.count += 1;
    }
    status
}

/// Các chỗ khớp nằm trong phần đang thấy trên màn hình.
fn visible_matches(term: &Term<Listener>, regex: &mut RegexSearch) -> Vec<Match> {
    let offset = term.grid().display_offset() as i32;
    let start = Point::new(Line(-offset), Column(0));
    let end = Point::new(Line(term.screen_lines() as i32 - 1 - offset), term.last_column());
    RegexIter::new(start, end, Direction::Right, term, regex).take(SEARCH_COUNT_LIMIT).collect()
}

/// Chữ cần tìm thành biểu thức chính quy tìm đúng chữ đó.
pub fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Đường dẫn để gõ vào shell: để nguyên nếu chỉ có chữ, số và . / _ - + , : @ % =; không thì bọc
/// trong nháy đơn (nháy đơn bên trong thành '\'').
pub fn shell_quote(text: &str) -> String {
    let plain = !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || "/._-+,:@%=".contains(c));
    if plain { text.to_string() } else { format!("'{}'", text.replace('\'', "'\\''")) }
}

/// Chữ trong clipboard là danh sách file? Có khi mọi dòng là URI `file://`, hay mọi dòng là đường dẫn
/// tuyệt đối có thật và (có từ hai dòng, hay đường dẫn cần nháy). Một đường dẫn trơn để nguyên là chữ.
pub fn clipboard_paths(text: &str, exists: impl Fn(&std::path::Path) -> bool) -> Option<Vec<PathBuf>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if lines.is_empty() {
        return None;
    }
    if lines.iter().all(|l| l.starts_with("file://")) {
        return lines.iter().map(|l| file_uri_path(l)).collect();
    }
    let paths: Vec<PathBuf> = lines.iter().map(PathBuf::from).collect();
    let all_files = paths.iter().all(|p| p.is_absolute() && exists(p));
    let needs_list = paths.len() >= 2 || shell_quote(lines[0]) != lines[0];
    (all_files && needs_list).then_some(paths)
}

/// `file:///a%20b` → `/a b` (máy này: host rỗng hay localhost).
fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(percent_decode(path)))
}

/// `a%20b` → `a b`; `%` không đi với hai chữ số hex thì để nguyên.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Shell khi thiết lập không chọn: Linux để alacritty tự chọn. macOS: shell của người dùng chạy thẳng như
/// shell đăng nhập (`-l`, đọc .zprofile như Terminal.app) chứ không qua `/usr/bin/login` như alacritty, để
/// tiến trình con chính là shell (thư mục đang đứng, lệnh nào đang chạy đọc đúng từ nó).
#[cfg(not(target_os = "macos"))]
fn default_shell() -> Option<(String, Vec<String>)> {
    None
}

#[cfg(target_os = "macos")]
fn default_shell() -> Option<(String, Vec<String>)> {
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).or_else(|| {
        // SAFETY: getpwuid trả về bản ghi tĩnh của hệ thống hay null; đọc xong ngay.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            (!pw.is_null() && !(*pw).pw_shell.is_null())
                .then(|| std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned())
        }
    });
    Some((shell.unwrap_or_else(|| "/bin/zsh".into()), vec!["-l".into()]))
}

/// macOS: app mở từ Finder / Dock không có biến ngôn ngữ, shell sẽ coi chữ là ASCII (tiếng Việt vỡ):
/// đặt LANG UTF-8 như Terminal.app khi chưa có biến nào.
#[cfg(target_os = "macos")]
fn mac_env(env: &mut std::collections::HashMap<String, String>) {
    if ["LANG", "LC_ALL", "LC_CTYPE"].iter().all(|v| std::env::var_os(v).is_none() && !env.contains_key(*v)) {
        env.insert("LANG".into(), "en_US.UTF-8".into());
    }
}

/// Tên lệnh của nhóm tiến trình `pgid` (macOS: libproc), để hiện trong thông báo.
#[cfg(target_os = "macos")]
fn command_of(pgid: i32) -> String {
    let mut buf = [0u8; 256];
    // SAFETY: proc_name ghi tối đa `buf.len()` byte vào `buf`.
    let n = unsafe { libc::proc_name(pgid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    shorten(&String::from_utf8_lossy(&buf[..n.max(0) as usize]), 60)
}

/// Lệnh của nhóm tiến trình `pgid` (đọc /proc), rút gọn để hiện trong thông báo.
#[cfg(not(target_os = "macos"))]
fn command_of(pgid: i32) -> String {
    // Vừa tách từ shell mà chưa `exec` thì mọi thứ của nó còn là của shell, kể cả tên.
    const PF_FORKNOEXEC: u64 = 0x40;
    if crate::marks::stat_field(pgid, 9).is_some_and(|flags| flags & PF_FORKNOEXEC != 0) {
        return String::new();
    }
    let cmdline = std::fs::read(format!("/proc/{pgid}/cmdline")).unwrap_or_default();
    let mut args = cmdline.split(|&b| b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned());
    let Some(program) = args.next() else {
        return std::fs::read_to_string(format!("/proc/{pgid}/comm")).map(|c| c.trim().to_string()).unwrap_or_default();
    };
    let program = program.rsplit('/').next().unwrap_or(&program).to_string();
    shorten(&std::iter::once(program).chain(args).collect::<Vec<_>>().join(" "), 60)
}

/// Các cờ `c_lflag` của PTY.
fn local_flags(master: &File) -> Option<libc::tcflag_t> {
    let mut termios = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: tcgetattr ghi đủ `termios` khi trả về 0, và chỉ khi đó mới đọc nó.
    unsafe { (libc::tcgetattr(master.as_raw_fd(), termios.as_mut_ptr()) == 0).then(|| termios.assume_init().c_lflag) }
}

/// Ô mật khẩu (sudo, ssh, `read -s`): PTY tắt ECHO mà vẫn đọc từng dòng (ICANON). Shell, vim, less… tự vẽ chữ
/// gõ vào nên tắt cả hai.
fn password_prompt(master: &File) -> bool {
    local_flags(master).is_some_and(|flags| flags & libc::ECHO == 0 && flags & libc::ICANON != 0)
}

/// Nhóm còn tiến trình nào không (kể cả của người dùng khác, như lệnh chạy bằng sudo). Phải hỏi cả nhóm: với
/// `cat file | less` thì tiến trình đầu nhóm là `cat`, xong từ lâu mà `less` vẫn còn.
fn group_exists(pgid: i32) -> bool {
    // SAFETY: tín hiệu 0 không gửi gì, chỉ hỏi nhóm có tồn tại không.
    let found = unsafe { libc::kill(-pgid, 0) } == 0;
    found || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn shorten(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars - 1).collect::<String>() + "…"
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn write_primary(term: &Term<Listener>, cx: &mut Context<Terminal>) {
    if let Some(text) = term.selection_to_string() {
        cx.write_to_primary(ClipboardItem::new_string(text));
    }
}

/// macOS không có vùng chọn chính.
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn write_primary(_term: &Term<Listener>, _cx: &mut Context<Terminal>) {}

pub(crate) fn make_content<T: EventListener>(term: &Term<T>, bounds: TermBounds) -> Content {
    let content = term.renderable_content();
    let (above, below) = links::off_screen(term);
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
        search_active: false,
        search_matches: Vec::new(),
        above,
        below,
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
    #[cfg(target_os = "linux")]
    use gpui::{App, AppContext as _, Entity};
    #[cfg(target_os = "linux")]
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn paths_are_quoted_only_when_the_shell_needs_it() {
        assert_eq!(shell_quote("/home/u/Tải về/ảnh-1.png"), "'/home/u/Tải về/ảnh-1.png'");
        assert_eq!(shell_quote("/home/u/Tải_về/ảnh-1.png"), "/home/u/Tải_về/ảnh-1.png");
        assert_eq!(shell_quote("/tmp/it's"), "'/tmp/it'\\''s'");
        assert_eq!(shell_quote("/a/$HOME"), "'/a/$HOME'");
    }

    #[test]
    fn copied_files_paste_as_paths_but_plain_text_stays_text() {
        let yes = |_: &std::path::Path| true;
        let no = |_: &std::path::Path| false;
        assert_eq!(
            clipboard_paths("file:///home/u/T%E1%BA%A3i%20v%E1%BB%81/a.png\r\nfile:///tmp/b\r\n", no),
            Some(vec![PathBuf::from("/home/u/Tải về/a.png"), PathBuf::from("/tmp/b")])
        );
        assert_eq!(clipboard_paths("/tmp/fm test/a.txt\n/tmp/b.txt", yes).map(|p| p.len()), Some(2));
        assert_eq!(clipboard_paths("/tmp/fm test/a.txt\n/tmp/b.txt", no), None, "không có thật thì là chữ");
        assert_eq!(clipboard_paths("/etc/hosts", yes), None, "một đường dẫn trơn: dán nguyên");
        assert_eq!(clipboard_paths("/tmp/a b", yes), Some(vec![PathBuf::from("/tmp/a b")]));
        assert_eq!(clipboard_paths("echo hi\nls", yes), None);
        assert_eq!(clipboard_paths("", yes), None);
    }

    #[test]
    fn literal_search_escapes_regex_syntax() {
        assert_eq!(escape_regex("a.b (c)"), "a\\.b \\(c\\)");
        assert!(RegexSearch::new(&escape_regex("[x]+?")).is_ok());
        assert_eq!(shorten("abcdef", 4), "abc…");
    }

    fn term_with(lines: &[&str]) -> Term<Listener> {
        let (tx, _rx) = futures::channel::mpsc::unbounded();
        let size = TermBounds {
            cell_width: px(10.),
            line_height: px(10.),
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(200.), px(40.))),
        };
        let mut term = Term::new(TermConfig::default(), &size, Listener(tx));
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                term.carriage_return();
                term.linefeed();
            }
            for c in line.chars() {
                term.input(c);
            }
        }
        term
    }

    #[test]
    fn search_walks_up_from_the_bottom_and_counts_every_match() {
        // 6 dòng trên màn hình 4 dòng: 2 dòng đầu đã cuộn lên.
        let mut term = term_with(&["error 1", "ok", "error 2", "ok", "Error 3", "ok"]);
        let mut search = Search { regex: RegexSearch::new("error").unwrap(), origin: None };
        let first = search_jump(&mut term, &mut search, None);
        assert_eq!((first.count, first.index), (3, Some(2)));
        let up = search_jump(&mut term, &mut search, Some(Direction::Left));
        assert_eq!(up.index, Some(1));
        let up = search_jump(&mut term, &mut search, Some(Direction::Left));
        assert_eq!(up.index, Some(0));
        assert_eq!(term.selection_to_string().as_deref(), Some("error"));
        // Lên nữa thì vòng xuống dưới cùng.
        assert_eq!(search_jump(&mut term, &mut search, Some(Direction::Left)).index, Some(2));
        assert_eq!(search_jump(&mut term, &mut search, Some(Direction::Right)).index, Some(0));
        let mut none = Search { regex: RegexSearch::new("nothing").unwrap(), origin: None };
        assert_eq!(search_jump(&mut term, &mut none, None), SearchStatus::default());
        assert!(term.selection.is_none());
    }

    #[test]
    fn password_prompts_are_seen_on_a_real_pty() {
        use std::{fs::File, os::fd::FromRawFd};
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty ghi hai fd mới; các tham số còn lại được phép là null.
        let opened = unsafe {
            libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        assert_eq!(opened, 0);
        // SAFETY: hai fd vừa mở, không ai khác giữ.
        let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        let set = |lflag: libc::tcflag_t| {
            // SAFETY: tcgetattr điền đủ `t` trước khi nó được dùng.
            unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                assert_eq!(libc::tcgetattr(slave.as_raw_fd(), &mut t), 0);
                t.c_lflag = t.c_lflag & !(libc::ECHO | libc::ICANON) | lflag;
                assert_eq!(libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &t), 0);
            }
        };
        set(libc::ECHO | libc::ICANON);
        assert!(!password_prompt(&master), "cat, python: gõ gì hiện nấy");
        set(libc::ICANON);
        assert!(password_prompt(&master), "sudo, read -s");
        set(0);
        assert!(!password_prompt(&master), "shell, vim: tự vẽ chữ");
        assert!(!password_prompt(&File::open("/dev/null").unwrap()), "không phải PTY");
    }

    /// Terminal thật chạy `script` bằng bash, dùng trong `gpui_platform::headless()` (không cửa sổ).
    #[cfg(target_os = "linux")]
    fn terminal(script: &str, cx: &mut App) -> Entity<Terminal> {
        let config = Config::load();
        let command = Some(("bash".into(), vec!["-c".into(), script.into()]));
        let spawned = Spawned::new(&config, &Launch { command, ..Launch::default() }).unwrap();
        cx.new(|cx| Terminal::new(spawned, &config, config.dark.clone(), cx))
    }

    /// Các lệnh terminal báo là xong khi chạy `script`, tới lúc shell thoát. Thấy dấu nhắc thì gõ `typed`.
    #[cfg(target_os = "linux")]
    fn reports(script: &str, typed: &'static str) -> Vec<(String, Option<u32>)> {
        let (seen, script) = (Rc::new(RefCell::new(Vec::new())), script.to_string());
        let reports = seen.clone();
        gpui_platform::headless().run(move |cx| {
            let terminal = terminal(&script, cx);
            cx.subscribe(&terminal, move |_, event, cx| match event {
                TermEvent::CommandDone { command, exit, .. } => reports.borrow_mut().push((command.clone(), *exit)),
                TermEvent::Exited => cx.quit(),
                _ => {}
            })
            .detach();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !terminal.read(cx).command_log.lock().trusted() {
                assert!(Instant::now() < deadline, "không thấy dấu nhắc");
                std::thread::sleep(Duration::from_millis(5));
            }
            terminal.update(cx, |terminal, cx| {
                terminal.input(typed.as_bytes());
                terminal.entered(cx);
            });
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(10)).await;
                drop(terminal);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        seen.take()
    }

    /// Người dùng bấm vào thứ họ thấy ở khung hình cuối, dù output vẫn chảy sau đó.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_click_opens_the_link_that_was_on_screen() {
        gpui_platform::headless().run(|cx| {
            let script = "seq -f https://a.vn/%g 50; read x; seq 60 70; read x; seq 80 99; read x";
            terminal(script, cx).update(cx, |t, cx| {
                let bounds = TermBounds {
                    cell_width: px(10.),
                    line_height: px(10.),
                    bounds: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(100.))),
                };
                t.events.push_back(Internal::Resize(bounds));
                let wait_for = |t: &Terminal, text: &str| {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    let mut found = RegexSearch::new(text).unwrap();
                    let whole = Point::new(Line(-1000), Column(0));
                    while Instant::now() < deadline {
                        let term = t.term.lock();
                        let start = whole.max(Point::new(term.topmost_line(), Column(0)));
                        let end = Point::new(term.bottommost_line(), term.last_column());
                        if RegexIter::new(start, end, Direction::Right, &term, &mut found).next().is_some() {
                            return;
                        }
                        drop(term);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    panic!("không thấy {text}");
                };
                let link = |t: &Terminal, row: f32| {
                    let link = t.link_at(point(px(95.), px(row * 10. + 5.)), true);
                    link.map(|link| link.to_string())
                };
                // Ở đáy: 10 hàng, hàng cuối trống nên hàng đầu là số 42.
                wait_for(t, "vn/50");
                t.sync(cx);
                assert_eq!(link(t, 0.).as_deref(), Some("https://a.vn/42"));
                t.write_to_pty(&b"\n"[..]);
                wait_for(t, "70");
                assert_eq!(link(t, 0.).as_deref(), Some("https://a.vn/42"), "ở đáy, có dòng mới");
                // Cuộn lên đầu.
                t.events.push_back(Internal::Scroll(Scroll::Top));
                t.sync(cx);
                assert_eq!(link(t, 3.).as_deref(), Some("https://a.vn/4"));
                t.write_to_pty(&b"\n"[..]);
                wait_for(t, "99");
                assert_eq!(link(t, 3.).as_deref(), Some("https://a.vn/4"), "đang cuộn lên, có dòng mới");
                t.sync(cx);
                assert_eq!(link(t, 3.).as_deref(), Some("https://a.vn/4"));
            });
            // Vòng lặp sự kiện chưa chạy: thoát ngay ở đây thì nó không nghe thấy.
            cx.spawn(async |cx| cx.update(|cx| cx.quit())).detach();
        });
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_command_is_reported_with_its_own_code_even_if_the_shell_exits_right_after() {
        let run = |line, job| format!(r"printf '\033]133;C;cmdline_url={line}\007'; {job}; ");
        let make = run("make", "sh -c 'printf x; sleep 0.3; exit 3'");
        let make = format!(r"set -m; printf '\033]133;A\007'; read x; {make}");
        let done = r"printf '\033]133;D;%s\007\033]133;A\007' $?; ";
        let expected = [("make".to_string(), Some(3))];
        assert_eq!(reports(&format!("{make}{done}"), "\n"), expected, "cửa sổ đóng ngay");
        // Dòng gõ sẵn chạy xong trong lúc còn chờ mã của `make`.
        let echo = run("echo", "echo hi");
        assert_eq!(reports(&format!("{make}{done}{echo}{done}read x; read -t 1 x"), "\n\n"), expected, "gõ sẵn");
        // Giữa dòng, shell tự làm một lúc và có in ra.
        let middle = run("make", "sh -c 'printf x; sleep 0.1'; echo y; read -t 1 x; sh -c 'exit 3'");
        let middle = format!(r"set -m; printf '\033]133;A\007'; read x; {middle}{done}");
        assert_eq!(reports(&middle, "\n"), expected, "shell ra tiền cảnh giữa dòng");
    }

    #[test]
    fn a_command_always_has_a_name_even_if_its_process_is_gone() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let gone = child.id() as i32;
        child.wait().unwrap();
        let mut running = Running::new(gone, Instant::now());
        assert_eq!(running.command, "Command", "`echo x | lệnh`");
        let this = std::process::id() as i32;
        running.switch_to(this);
        let name = command_of(this);
        assert!(!name.is_empty());
        assert_eq!(running.command, name, "lệnh sau có tên thì lấy tên nó");
        running.pgid = gone;
        running.look_again(Some(gone));
        assert_eq!(running.command, name, "tên đã đọc được thì giữ dù tiến trình đầu nhóm thoát");
        running.switch_to(gone);
        running.look_again(Some(this));
        assert_eq!(running.command, name, "vừa đổi lệnh: có khi xong ngay, tạm giữ tên lệnh trước");
        running.look_again(Some(gone));
        assert_eq!(running.command, "Command", "chạy một lúc mà vẫn không có tên");
    }

    /// Chạy `script`, gọi `before` trong lúc giữ luồng giao diện, rồi chờ lần xem lại đổi tên lệnh thành `name`.
    #[cfg(target_os = "linux")]
    fn is_renamed(script: &'static str, before: fn(&mut Terminal, &mut Context<Terminal>), name: &'static str) {
        gpui_platform::headless().run(move |cx| {
            let terminal = terminal(script, cx);
            terminal.update(cx, before);
            cx.spawn(async move |cx| {
                let deadline = Instant::now() + Duration::from_secs(10);
                while terminal.read_with(cx, |t, _| t.running.as_ref().unwrap().command != name) {
                    assert!(Instant::now() < deadline, "không đổi tên thành {name}");
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    #[cfg(target_os = "linux")]
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "chờ mãi: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Lệnh đầu tiên ra tiền cảnh.
    #[cfg(target_os = "linux")]
    fn first_command<'a>(t: &'a mut Terminal, cx: &mut Context<Terminal>) -> &'a mut Running {
        wait_until("lệnh ra tiền cảnh", || {
            t.check_foreground(cx);
            t.running.is_some()
        });
        t.running.as_mut().unwrap()
    }

    /// Tiến trình vừa tách ra còn mang dòng lệnh của bash tới khi nó `exec` chương trình thật.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_command_seen_before_it_execs_gets_its_own_name_later() {
        let before = |t: &mut Terminal, cx: &mut Context<Terminal>| {
            let running = first_command(t, cx);
            assert_eq!(running.command, "Command", "chưa exec: đừng lấy tên của bash");
            let pgid = running.pgid;
            t.write_to_pty(&b"\n"[..]);
            wait_until("exec", || command_of(pgid) == "sleep 5");
        };
        is_renamed("set -m; (read x; exec sleep 5)", before, "sleep 5");
    }

    /// `make; (cd dist && ./deploy)`: phần trong ngoặc không có tên riêng, chạy lâu thì đừng báo là "make".
    #[test]
    #[cfg(target_os = "linux")]
    fn a_command_without_a_name_does_not_keep_the_previous_one_for_long() {
        let before = |t: &mut Terminal, cx: &mut Context<Terminal>| {
            let pgid = first_command(t, cx).pgid;
            wait_until("exec", || command_of(pgid) == "sh -c read x");
            t.running.as_mut().unwrap().read_name();
            t.write_to_pty(&b"\n"[..]);
            wait_until("lệnh sau", || matches!(t.front(), Front::Command(now) if now != pgid));
        };
        // Tắt echo để không có gì in ra: chỉ còn vòng xem lại thấy được lệnh sau.
        is_renamed("stty -echo; set -m; sh -c 'read x'; (read x; :)", before, "Command");
    }

    /// Chạy `script`, gọi `before` trong lúc giữ luồng giao diện: lệnh chỉ được báo xong khi shell đã đứng yên đủ lâu,
    /// và lúc đứng yên không tính vào thời gian chạy. Rồi gọi `after`.
    #[cfg(target_os = "linux")]
    fn is_over_when_idle(
        script: &'static str,
        before: fn(&mut Terminal, &mut Context<Terminal>),
        after: fn(&mut Terminal, &mut Context<Terminal>),
    ) {
        gpui_platform::headless().run(move |cx| {
            let terminal = terminal(script, cx);
            let (start, took) = (Instant::now(), Rc::new(RefCell::new(None)));
            let report = took.clone();
            cx.subscribe(&terminal, move |_, event, _| {
                if let TermEvent::CommandDone { elapsed, .. } = event {
                    *report.borrow_mut() = Some(*elapsed);
                }
            })
            .detach();
            terminal.update(cx, before);
            cx.spawn(async move |cx| {
                while took.borrow().is_none() {
                    assert!(start.elapsed() < Duration::from_secs(12), "đứng yên mãi mà không coi là xong");
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                assert!(took.borrow().unwrap() + IDLE_SHELL <= start.elapsed(), "xong sớm quá, hay tính cả lúc đứng yên");
                // Shell cứ đứng yên thì cũng thôi xem lại.
                while terminal.read_with(cx, |t, _| t.watcher.is_some()) {
                    assert!(start.elapsed() < Duration::from_secs(20), "xem lại mãi");
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                cx.background_executor().timer(EXIT_CODE_DELAY * 3).await;
                assert!(terminal.read_with(cx, |t, _| t.watcher.is_none()), "dừng rồi lại tự bật");
                terminal.update(cx, after);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    /// Shell ở tiền cảnh chưa phải là dòng lệnh đã xong: giữa hai lệnh của một vòng lặp cũng vậy.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_line_is_over_when_the_shell_reads_keys_or_stays_idle() {
        let before = |t: &mut Terminal, cx: &mut Context<Terminal>| {
            let pgid = first_command(t, cx).pgid;
            wait_until("exec", || command_of(pgid) == "sh -c read x");
            t.write_to_pty(&b"\n"[..]);
            wait_until("shell ra tiền cảnh", || t.front() == Front::Shell);
            t.check_foreground(cx);
            assert!(t.running.is_some());
        };
        let after = |t: &mut Terminal, _: &mut Context<Terminal>| {
            t.write_to_pty(&b"\n"[..]);
            wait_until("dấu nhắc", || t.front() == Front::Prompt);
        };
        // Việc chạy nền còn đó thì shell vẫn là đứng yên. `tail --pid` tự thoát theo shell, không để sót lại.
        let script = "stty -echo; set -m; tail --pid=$$ -f /dev/null & sh -c 'read x'; read x; stty -icanon; read x";
        is_over_when_idle(script, before, after);
    }

    /// Enter lúc shell có phát dấu đang ở tiền cảnh giữa dòng: trả lời `read`, hay gõ sẵn đúng lúc giữa hai lệnh.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_marked_line_is_not_over_at_once_after_an_enter_in_the_middle() {
        let before = |t: &mut Terminal, cx: &mut Context<Terminal>| {
            wait_until("dấu nhắc", || t.command_log.lock().trusted());
            t.input(&b"\n"[..]);
            first_command(t, cx);
            t.input(&b"\n"[..]);
            wait_until("shell ra tiền cảnh", || t.front() == Front::Shell);
            t.input(&b"\n"[..]);
            assert!(t.command_log.lock().end_unknown());
            t.check_foreground(cx);
            assert!(t.running.is_some());
        };
        let script = r"stty -echo; printf '\033]133;A\007'; read x; printf '\033]133;C;cmdline_url=a\007'; set -m; sh -c 'read x'; read x; read x";
        is_over_when_idle(script, before, |_, _| {});
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_shell_is_active_while_it_computes_or_waits_for_its_own_group() {
        use std::{os::unix::process::CommandExt as _, process::Stdio};
        let check = |script: &str, what: &str, done: fn(i32) -> bool| {
            let mut bash = std::process::Command::new("bash");
            let mut bash = bash.args(["-c", script]).process_group(0).stdin(Stdio::piped()).spawn().unwrap();
            let pid = bash.id() as i32;
            wait_until(what, || done(pid));
            // SAFETY: nhóm do test này tạo ra.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            bash.wait().unwrap();
        };
        // Tự dừng: test hỏng hay bị giết giữa chừng thì không để lại một vòng lặp ăn CPU mãi.
        check("while ((SECONDS < 15)); do :; done", "tự tính toán", |pid| {
            let before = activity(pid);
            std::thread::sleep(Duration::from_millis(50));
            before.is_some() && activity(pid).is_some_and(|now| Some(now) != before)
        });
        check("x=$(sleep 5); :", "$(lệnh)", |pid| activity(pid).is_none());
        // Bash chờ `tail`, `tail` chờ bash: phải có hạn, kẻo test bị giết giữa chừng thì cả hai sống mãi.
        check("set -m; timeout 15 tail --pid=$$ -f /dev/null & wait", "wait", |pid| activity(pid).is_none());
        check("set -m; tail --pid=$$ -f /dev/null & read x", "read", |pid| activity(pid).is_some());
    }

    /// Nhấn Enter xong thì xem lại tới khi thấy lệnh: lần xem đầu có khi rơi đúng vào giữa hai lệnh của vòng lặp.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_silent_command_is_seen_however_late_it_starts() {
        gpui_platform::headless().run(|cx| {
            // Không `set -m` thì lệnh chạy trong nhóm của shell: lúc nào cũng thấy shell ở tiền cảnh. `; true` ở cuối:
            // bash 5.2 (Debian 13) `exec` thẳng lệnh cuối của `bash -c` thay cho chính nó, kể cả khi `set -m`, nên lệnh
            // không có nhóm riêng.
            let script = "stty -echo; while ! read -t 0.05 x; do /bin/true; done; set -m; sh -c 'read x'; true";
            let terminal = terminal(script, cx);
            terminal.update(cx, |t, cx| {
                let echo = |t: &Terminal| local_flags(t.master.as_ref().unwrap()).unwrap() & libc::ECHO != 0;
                wait_until("tắt echo", || !echo(t));
                t.check_foreground(cx);
                assert!(t.watcher.is_some(), "shell đang làm gì đó: phải xem tiếp");
                t.entered(cx);
            });
            cx.spawn(async move |cx| {
                // Lâu hơn `IDLE_SHELL`: shell vẫn chạy lệnh đều đều thì không phải đứng yên.
                cx.background_executor().timer(IDLE_SHELL + CHECK_DELAY * 2).await;
                terminal.update(cx, |t, _| t.write_to_pty(&b"\n"[..]));
                let deadline = Instant::now() + Duration::from_secs(10);
                while terminal.read_with(cx, |t, _| t.running.is_none()) {
                    assert!(Instant::now() < deadline, "không thấy lệnh");
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    #[test]
    fn a_stopped_pipeline_still_exists_after_its_first_process_is_gone() {
        use std::os::unix::process::CommandExt as _;
        // Như `cat file | less`: tiến trình đầu nhóm thoát và đã được thu dọn, tiến trình kia còn.
        let mut first = std::process::Command::new("sh");
        let mut first = first.args(["-c", "sleep 30 &"]).process_group(0).spawn().unwrap();
        let pgid = first.id() as i32;
        first.wait().unwrap();
        assert!(group_exists(pgid));
        // SAFETY: nhóm do test này tạo ra.
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
        // Tiến trình mồ côi do init thu dọn.
        let deadline = Instant::now() + Duration::from_secs(5);
        while group_exists(pgid) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_command_of_another_user_exists() {
        use std::os::unix::fs::MetadataExt as _;
        let of_root = std::fs::read_dir("/proc").unwrap().flatten().find_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            // SAFETY: getpgid chỉ hỏi nhóm của một tiến trình.
            let leads = unsafe { libc::getpgid(pid) } == pid;
            (pid > 1 && leads && entry.metadata().ok()?.uid() == 0).then_some(pid)
        });
        // Trong container có khi không có tiến trình nào như vậy.
        if let Some(pgid) = of_root {
            assert!(group_exists(pgid), "nhóm {pgid} của root: không gửi được tín hiệu nhưng vẫn có");
        }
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
