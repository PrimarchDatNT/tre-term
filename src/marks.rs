//! Dòng lệnh vừa chạy xong và mã thoát của nó, lấy từ dấu OSC 133 mà shell phát (fish 4 có sẵn; bash, zsh phải
//! tự cấu hình): `ESC ] 133 ; A` trước dấu nhắc, `133 ; C ; cmdline_url=…` khi bắt đầu chạy một dòng lệnh,
//! `133 ; D ; mã` khi dòng đó xong. Bộ đọc của alacritty bỏ qua các dấu này, nên `TapPty` bọc PTY lại để nhìn
//! byte đi qua, không giữ lại và không sửa byte nào.
//!
//! Mã là của cả dòng lệnh (`cargo test; echo xong` luôn ra 0), nên phải có dòng lệnh đi kèm mới dùng được.
//! Ai cũng in ra được các dấu này: shell trong shell, shell ở máy khác qua ssh, `cat` một file có chứa chúng. Vì
//! vậy `CommandLog` chỉ tin khi chắc là của shell trong cửa sổ này, còn lại coi như không biết mã.

use std::{
    fs::File,
    io::{self, Read},
    os::fd::AsRawFd as _,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use alacritty_terminal::{
    event::{OnResize, WindowSize},
    tty::{ChildEvent, EventedPty, EventedReadWrite, Pty},
};
use memchr::memmem;
use polling::{Event, PollMode, Poller};

use crate::term::percent_decode;

const INTRO: &[u8] = b"\x1b]133;";
const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
/// Hai byte huỷ một chuỗi điều khiển đang dở.
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
/// Phần sau `133;` chỉ giữ chừng này byte: đủ cho mã thoát và phần đầu dòng lệnh hiện trong thông báo.
const MAX_BODY: usize = 1024;

#[derive(Debug, PartialEq)]
enum Mark {
    /// `A`: shell sắp in dấu nhắc.
    Prompt,
    /// `C`: bắt đầu chạy dòng lệnh này (`None` khi shell không cho biết).
    Start(Option<String>),
    /// `D`: dòng lệnh xong, kèm mã thoát nếu shell cho biết.
    Done(Option<u32>),
}

impl Mark {
    /// `body` là phần giữa `133;` và chỗ kết thúc, như `D;1` hay `C;cmdline_url=ls%20-l`.
    fn parse(body: &[u8]) -> Option<Mark> {
        let body = String::from_utf8_lossy(body);
        let mut params = body.split(';');
        match params.next()? {
            "A" => Some(Mark::Prompt),
            "C" => {
                let line = params.find_map(|p| p.strip_prefix("cmdline_url="));
                Some(Mark::Start(line.map(percent_decode)))
            }
            "D" => Some(Mark::Done(params.next().and_then(|code| code.parse().ok()))),
            _ => None,
        }
    }
}

/// Đang ở đâu trong một dấu.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Text,
    /// Đã khớp chừng này byte đầu của `INTRO`.
    Intro(usize),
    Body,
    /// Vừa gặp ESC trong dấu: tiếp theo là `\` thì dấu kết thúc.
    Escape,
}

/// Tìm dấu trong dòng byte tới từng đoạn, dấu bị cắt ở đâu cũng được.
#[derive(Default)]
struct Scanner {
    state: State,
    body: Vec<u8>,
}

impl Scanner {
    /// Đọc thêm một đoạn, gọi `found` ở mỗi dấu đọc trọn.
    fn feed(&mut self, mut bytes: &[u8], mut found: impl FnMut(Mark)) {
        while let Some(&byte) = bytes.first() {
            if self.state == State::Text {
                // Gần như mọi lần đọc đều không có dấu nào: tìm cả đoạn một lượt cho nhanh, chỉ cuối đoạn mới
                // có thể có phần đầu của một dấu bị cắt.
                let Some(at) = memmem::find(bytes, INTRO) else {
                    let cut = (1..INTRO.len()).find(|&n| bytes.ends_with(&INTRO[..n]));
                    self.state = cut.map_or(State::Text, State::Intro);
                    return;
                };
                bytes = &bytes[at + INTRO.len()..];
                self.body.clear();
                self.state = State::Body;
                continue;
            }
            bytes = &bytes[1..];
            self.state = match (self.state, byte) {
                (State::Body, BEL) | (State::Escape, b'\\') => {
                    if let Some(mark) = Mark::parse(&self.body) {
                        found(mark);
                    }
                    State::Text
                }
                (State::Body, ESC) => State::Escape,
                (State::Body, CAN | SUB) => State::Text,
                (State::Body, _) => {
                    if self.body.len() < MAX_BODY {
                        self.body.push(byte);
                    }
                    State::Body
                }
                // ESC lúc nào cũng bắt đầu một chuỗi mới, kể cả khi dấu trước chưa kết thúc.
                (_, ESC) => State::Intro(1),
                (State::Escape, b']') => State::Intro(2),
                (State::Intro(n), _) if byte == INTRO[n] => {
                    if n + 1 < INTRO.len() {
                        State::Intro(n + 1)
                    } else {
                        self.body.clear();
                        State::Body
                    }
                }
                _ => State::Text,
            };
        }
    }
}

/// Dấu đọc được có phải của shell này không, hay của một chương trình khác in ra (`cat` một bản ghi, ssh…).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Trust {
    /// Chưa nhấn Enter lần nào nên chưa chương trình nào khác chạy được: thấy dấu là dấu của shell.
    #[default]
    Fresh,
    /// Đã nhấn Enter mà chưa thấy dấu nào của shell. Giữ `last_child` lúc nhấn: tới khi đọc được dấu mà nó
    /// chưa đổi thì shell chưa chạy gì, dấu đó là của shell.
    Unsure(Option<u64>),
    Sure,
}

/// Một dòng lệnh shell đã nhận.
#[derive(PartialEq, Debug)]
struct Entry {
    /// Chữ của nó; `None` khi không chắc dấu tìm được là của dòng nào.
    line: Option<String>,
    /// Đã xong chưa, và mã thoát nếu shell có cho.
    done: Option<Option<u32>>,
    /// Chưa xong mà shell ở tiền cảnh lại in dấu nhắc hay nhận Enter: nó đang `read` giữa dòng, dấu `D` đã bị bỏ qua
    /// (tới lúc chương trình khác ở tiền cảnh), hay nó đã `exec` thành một shell không phát dấu.
    doubted: bool,
}

/// Ghép dấu của shell thành "dòng lệnh nào, mã thoát nào". Shell in dấu theo đúng một thứ tự, `A` (dấu nhắc),
/// `C` (chạy một dòng), `D` (dòng đó xong), rồi lại `A`; `C` chỉ có sau một lần Enter. Dấu nào trái thứ tự
/// thì của chương trình khác hay đọc quá trễ, dòng dính tới nó coi như không biết mã.
#[derive(Default)]
pub struct CommandLog {
    trust: Trust,
    /// Số lần Enter chưa thấy `C`: gõ sẵn cho shell, hay trả lời chương trình đang chạy.
    enters: usize,
    /// Shell đang chờ ở dấu nhắc, nên `C` tới là của nó dù đọc trễ. Trong đó là số lần Enter nhấn trước dấu nhắc.
    prompt: Option<usize>,
    /// Shell có phát dấu `C`. Có shell chỉ phát `A` trong dấu nhắc.
    starts: bool,
    /// Dòng lệnh mới nhất.
    current: Option<Entry>,
    /// Dòng xong trước nó mà chưa ai lấy kết quả. Dấu `D` tới sau không đổi được nữa.
    finished: Option<Entry>,
}

impl CommandLog {
    /// Vừa đọc được dấu lúc shell ở tiền cảnh.
    fn believe(&mut self, last_child: impl FnOnce() -> Option<u64>) {
        let sure = match self.trust {
            Trust::Fresh | Trust::Sure => true,
            Trust::Unsure(before) => before.is_some() && before == last_child(),
        };
        if sure {
            self.trust = Trust::Sure;
        }
    }

    /// `shell_in_front`: lúc đọc dấu, shell của cửa sổ này đang ở tiền cảnh chứ không phải chương trình nó chạy.
    fn read(&mut self, mark: Mark, shell_in_front: bool) {
        match mark {
            Mark::Start(line) => {
                let expected = self.enters > 0;
                self.enters = self.enters.saturating_sub(1);
                let at_prompt = self.prompt.take().is_some();
                let shell = at_prompt || shell_in_front;
                self.starts |= expected && shell;
                let open = !at_prompt && self.current.as_ref().is_some_and(|e| e.done.is_none());
                let line = line.filter(|_| expected && shell && !open);
                let last = self.current.replace(Entry { line, done: None, doubted: false });
                // `C` không do Enter là của chương trình đang chạy, `D` ngay trước đó cũng vậy: bỏ cả hai.
                if expected && self.finished.is_none() {
                    self.finished = last;
                }
            }
            _ if !shell_in_front => {}
            Mark::Prompt => {
                self.prompt = Some(self.enters);
                if let Some(entry) = &mut self.current {
                    entry.doubted = true;
                }
            }
            // Chương trình vừa thoát có thể để lại dấu `D` của nó; dấu của shell luôn tới sau và đè lên.
            Mark::Done(code) => {
                if let Some(entry) = &mut self.current {
                    entry.done = Some(code);
                }
            }
        }
    }

    /// Người dùng vừa nhấn Enter `count` lần; gọi trước khi gửi cho shell.
    pub fn entered(
        &mut self,
        count: usize,
        shell_in_front: bool,
        last_child: impl FnOnce() -> Option<u64>,
    ) {
        if self.trust != Trust::Sure {
            self.trust = Trust::Unsure(last_child());
        }
        if !shell_in_front {
            self.prompt = None;
        } else if let Some(before) = &mut self.prompt {
            // Shell vẫn chờ ở dấu nhắc, nên các lần Enter trước đó đã có chương trình khác nhận.
            self.enters -= std::mem::take(before);
        } else if let Some(entry) = &mut self.current {
            entry.doubted = true;
        }
        self.enters += count;
    }

    /// Shell này tự phát dấu, nên dòng lệnh nào xong cũng có dấu `D`.
    pub fn trusted(&self) -> bool {
        self.trust == Trust::Sure
    }

    /// Dòng lệnh shell nhận còn đang chạy không, dù lúc này shell có đang ở tiền cảnh (vòng lặp, `while`, `read`…).
    /// `None` khi shell không cho biết.
    pub fn line_running(&self) -> Option<bool> {
        let running = self.current.as_ref().is_some_and(|entry| entry.done.is_none());
        (self.trusted() && self.starts).then_some(running)
    }

    /// Có thể sẽ không có dấu nào báo dòng lệnh này xong.
    pub fn end_unknown(&self) -> bool {
        let doubted = |entry: &Entry| entry.done.is_none() && entry.doubted;
        self.line_running().is_none() || self.current.as_ref().is_some_and(doubted)
    }

    /// Một lệnh vừa ra tiền cảnh: các dòng đã xong từ trước không phải của nó.
    pub fn started(&mut self) {
        self.finished = None;
        self.current.take_if(|entry| entry.done.is_some());
    }

    /// Dòng lệnh vừa xong và mã thoát; `None` khi không chắc.
    pub fn take(&mut self) -> Option<(String, u32)> {
        let entry = match self.finished.take() {
            Some(entry) => entry,
            None => self.current.take_if(|entry| entry.done.is_some())?,
        };
        let known = entry.line.zip(entry.done.flatten());
        known.filter(|_| self.trusted())
    }
}

/// Đổi mỗi khi shell chạy xong một tiến trình con; `None` khi nó đang có con, hay hệ thống không cho biết.
#[cfg(target_os = "linux")]
pub fn last_child(shell: i32) -> Option<u64> {
    // Hỏi con đang sống trước: con thoát giữa hai lần đọc thì số ở lần đọc sau đã đổi.
    let children = std::fs::read(format!("/proc/{shell}/task/{shell}/children")).ok()?;
    // cminflt: tổng lỗi trang của các con đã thu dọn, con nào chạy cũng có.
    stat_field(shell, 11).filter(|_| children.is_empty())
}

/// Đổi mỗi khi shell làm gì đó: chạy xong một tiến trình con, hay tự tính toán. `None` khi nó đang chờ tiến trình con:
/// `wait`, hay một tiến trình trong nhóm của chính nó như `$(lệnh)`. Việc chạy nền mà nó không chờ thì không tính.
#[cfg(target_os = "linux")]
pub fn activity(shell: i32) -> Option<u64> {
    let children = std::fs::read_to_string(format!("/proc/{shell}/task/{shell}/children")).ok()?;
    let own = |pid: &str| pid.parse().is_ok_and(|pid| stat_field(pid, 5) == Some(shell as u64));
    // Hàm của kernel mà shell đang ngủ trong đó: `wait` của bash là do_wait, của zsh và dash là sigsuspend; chờ gõ thì
    // là wait_woken hay do_select. Không đọc được thì coi như không chờ.
    let asleep_in = std::fs::read_to_string(format!("/proc/{shell}/wchan")).unwrap_or_default();
    let waits = ["do_wait", "sigsuspend"].iter().any(|name| asleep_in.contains(name));
    if waits || children.split_whitespace().any(own) {
        return None;
    }
    // cminflt, utime, stime: đều chỉ tăng, nên tổng đứng yên là cả ba đứng yên.
    Some(stat_field(shell, 11)? + stat_field(shell, 14)? + stat_field(shell, 15)?)
}

/// Không đo được: chỉ còn biết là lần nào xem cũng thấy shell ở tiền cảnh.
#[cfg(not(target_os = "linux"))]
pub fn activity(_shell: i32) -> Option<u64> {
    Some(0)
}

/// Trường thứ `field` (từ 4 trở đi, đánh số như `man proc_pid_stat`) của `/proc/PID/stat`.
#[cfg(target_os = "linux")]
pub fn stat_field(pid: i32, field: usize) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Tên (trường 2) nằm trong ngoặc và có thể chứa bất cứ gì, nên đếm từ dấu ngoặc đóng cuối cùng.
    stat.rsplit_once(')')?.1.split_whitespace().nth(field - 3)?.parse().ok()
}

#[cfg(not(target_os = "linux"))]
pub fn last_child(_shell: i32) -> Option<u64> {
    None
}

#[derive(Clone, Default)]
pub struct SharedLog(Arc<Mutex<CommandLog>>);

impl SharedLog {
    pub fn lock(&self) -> MutexGuard<'_, CommandLog> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Nhóm tiến trình đang ở tiền cảnh của PTY.
pub fn foreground(master: &File) -> Option<i32> {
    // SAFETY: tcgetpgrp chỉ đọc trạng thái của fd đang mở.
    let pgid = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    (pgid > 0).then_some(pgid)
}

/// PTY của alacritty, thêm việc tìm dấu OSC 133 trong những gì `EventLoop` đọc.
pub struct TapPty {
    pty: Pty,
    scanner: Scanner,
    log: SharedLog,
}

impl TapPty {
    pub fn new(pty: Pty, log: SharedLog) -> TapPty {
        TapPty {
            pty,
            scanner: Scanner::default(),
            log,
        }
    }
}

impl Read for TapPty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.pty.reader().read(buf)?;
        let mut marks = Vec::new();
        self.scanner.feed(&buf[..n], |mark| marks.push(mark));
        if !marks.is_empty() {
            let shell = self.pty.child().id() as i32;
            // Shell thoát rồi thì không còn ai ở tiền cảnh; đọc trễ tới lúc đó thì dấu cuối vẫn là của nó.
            let shell_in_front = foreground(self.pty.file()).is_none_or(|pgid| pgid == shell);
            let mut log = self.log.lock();
            if shell_in_front {
                log.believe(|| last_child(shell));
            }
            for mark in marks {
                log.read(mark, shell_in_front);
            }
        }
        Ok(n)
    }
}

impl EventedReadWrite for TapPty {
    type Reader = TapPty;
    type Writer = File;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        interest: Event,
        mode: PollMode,
    ) -> io::Result<()> {
        // SAFETY: cùng điều kiện với hàm này, người gọi đã bảo đảm.
        unsafe { self.pty.register(poll, interest, mode) }
    }

    fn reregister(
        &mut self,
        poll: &Arc<Poller>,
        interest: Event,
        mode: PollMode,
    ) -> io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut TapPty {
        self
    }

    fn writer(&mut self) -> &mut File {
        self.pty.writer()
    }
}

impl EventedPty for TapPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for TapPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::tty;
    use std::time::{Duration, Instant};

    /// Các dấu đọc được khi từng đoạn tới lần lượt.
    fn scan<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> Vec<Mark> {
        let mut scanner = Scanner::default();
        let mut marks = Vec::new();
        for chunk in chunks {
            scanner.feed(chunk, |mark| marks.push(mark));
        }
        marks
    }

    fn start(line: &str) -> Mark {
        Mark::Start(Some(line.into()))
    }

    #[test]
    fn marks_survive_any_cut_between_reads() {
        let stream = b"\x1b]0;ti\xe1\xba\xbfng\x07\x1b]133;C;cmdline_url=ls%20%C6%A1\x1b\\ok\x1b[0m\x1b]133;D;42\x07\x1b]133;A\x07";
        let expected = [start("ls ơ"), Mark::Done(Some(42)), Mark::Prompt];
        for cut in 0..=stream.len() {
            let (a, b) = stream.split_at(cut);
            assert_eq!(scan([a, b]), expected, "cắt ở {cut}");
        }
        assert_eq!(scan(stream.chunks(1)), expected, "từng byte một");
    }

    #[test]
    fn marks_parse_and_garbage_does_not() {
        let done = Mark::Done;
        for (bytes, expected) in [
            (&b"\x1b]133;D;0\x07"[..], vec![done(Some(0))]),
            (b"\x1b]133;D;130;aid=1\x1b\\", vec![done(Some(130))]),
            (b"\x1b]133;D\x07", vec![done(None)]),
            (b"\x1b]133;D;\x1b\\", vec![done(None)]),
            (b"\x1b]133;D;aid=1\x07", vec![done(None)]),
            (b"\x1b]133;D;-1\x07", vec![done(None)]),
            (b"\x1b]133;D;99999999999\x07", vec![done(None)]),
            (b"\x1b]133;A;click_events=1\x1b\\", vec![Mark::Prompt]),
            (b"\x1b]133;C\x07", vec![Mark::Start(None)]),
            (
                b"\x1b]133;C;aid=1;cmdline_url=a%3Bb%0a%2\x07",
                vec![start("a;b\n%2")],
            ),
            // Dấu đang dở thì chuỗi khác mở ra, hay bị huỷ: bỏ.
            (b"\x1b]133;D;1\x1b]133;D;2\x07", vec![done(Some(2))]),
            (b"\x1b]133;D;1\x1b\x1b]133;D;2\x07", vec![done(Some(2))]),
            (b"\x1b]133;D;1\x1b[0m\x07", vec![]),
            (b"\x1b]133;D;1\x18\x07", vec![]),
            (b"\x1b]133;D;1\x1b\x1b\\", vec![]),
            (b"\x1b\x1b]133;D;3\x07", vec![done(Some(3))]),
            // Không phải các dấu này.
            (b"\x1b]133;B\x07\x1b]133;Done\x07\x1b]133;\x07", vec![]),
            (b"\x1b]1337;D;1\x07\x1b]0;133;D;1\x07", vec![]),
            (b"]133;D;1\x07\\e]133;D;1\\a", vec![]),
        ] {
            assert_eq!(scan([bytes]), expected, "{}", bytes.escape_ascii());
        }
    }

    #[test]
    fn endless_marks_do_not_grow_memory() {
        let mut scanner = Scanner::default();
        scanner.feed(b"\x1b]133;D;7;", |_| panic!("chưa hết dấu"));
        for _ in 0..1000 {
            scanner.feed(&[b'a'; 10_000], |_| panic!("chưa hết dấu"));
        }
        assert!(scanner.body.capacity() <= 2 * MAX_BODY);
        let mut marks = Vec::new();
        scanner.feed(b"\x07", |mark| marks.push(mark));
        assert_eq!(marks, [Mark::Done(Some(7))]);
    }

    /// Diễn lại những gì xảy ra theo thứ tự, trả về kết quả lấy được sau cùng, dạng `dòng:mã`.
    /// - `A`, `C=dòng`, `D=mã`: đọc dấu lúc shell ở tiền cảnh; thêm `~` ở trước: lúc chương trình khác ở đó.
    /// - `⏎`: nhấn Enter ở shell (`⏎⏎`: dán hai dòng); `~⏎`: nhấn trong chương trình đang chạy.
    /// - `job`: giao diện thấy một lệnh ra tiền cảnh. `con`: shell vừa chạy xong một tiến trình con; `con+`: con
    ///   của nó đang chạy.
    fn replay(steps: &str) -> Option<String> {
        let mut log = CommandLog::default();
        let mut last_child = Some(0);
        for step in steps.split_whitespace() {
            let (in_front, what) = match step.strip_prefix('~') {
                Some(what) => (false, what),
                None => (true, step),
            };
            let mark = match what.split_at_checked(2) {
                _ if what == "A" => Mark::Prompt,
                Some(("C=", line)) => start(line),
                Some(("D=", code)) => Mark::Done(Some(code.parse().unwrap())),
                _ => {
                    match what {
                        "job" => log.started(),
                        "con" => last_child = Some(last_child.unwrap_or(0) + 1),
                        "con+" => last_child = None,
                        enters => {
                            assert!(enters.chars().all(|c| c == '⏎'), "{step}");
                            log.entered(enters.chars().count(), in_front, || last_child);
                        }
                    }
                    continue;
                }
            };
            if in_front {
                log.believe(|| last_child);
            }
            log.read(mark, in_front);
        }
        let result = log.take().map(|(line, code)| format!("{line}:{code}"));
        assert!(log.finished.is_none(), "mỗi kết quả lấy một lần");
        result
    }

    #[test]
    fn every_line_gets_its_own_code_or_none() {
        for (case, steps, expected) in [
            ("một lệnh", "A ⏎ C=make job D=2 A", Some("make:2")),
            ("shell không phát `A`", "⏎ C=make job D=2", Some("make:2")),
            ("shell không cho mã", "A ⏎ C=make job ~D=2 A", None),
            (
                "lệnh trước không ai lấy kết quả, lệnh này chưa xong",
                "A ⏎ C=ls D=1 A ⏎ C=sleep job",
                None,
            ),
            // Gõ sẵn, dán.
            (
                "gõ sẵn một dòng",
                "A ⏎ C=make job ~⏎ D=2 A C=echo D=0 A",
                Some("make:2"),
            ),
            (
                "gõ sẵn hai dòng",
                "A ⏎ C=make job ~⏎ ~⏎ D=0 A C=false D=1 A C=true D=0 A",
                Some("make:0"),
            ),
            (
                "dòng gõ sẵn cũng là lệnh dài",
                "A ⏎ C=make job ~⏎ D=2 A C=test job D=0 A",
                Some("test:0"),
            ),
            (
                "gõ sẵn, đọc tới thì dòng sau đã chạy",
                "A ⏎ C=make job ~⏎ ~D=2 ~A ~C=test job D=0 A",
                None,
            ),
            (
                "dòng không biết mã cũng không nhận mã của dòng gõ sẵn",
                "A ⏎ C=make job ~⏎ ~D=2 A C=echo D=0 A",
                None,
            ),
            (
                "dán hai dòng",
                "A ⏎⏎ C=make job D=2 A C=ls D=0 A",
                Some("make:2"),
            ),
            (
                "dán hai dòng, dòng sau là lệnh dài",
                "A ⏎⏎ C=ls D=2 A C=make job D=0 A",
                Some("make:0"),
            ),
            (
                "hai lần Enter trước khi shell kịp nhận",
                "A ⏎ ⏎ C=make job D=2 A C=ls D=0 A",
                Some("make:2"),
            ),
            // Chương trình khác in dấu.
            (
                "ssh, máy kia không có dấu",
                "A ⏎ C=ssh job ~⏎ D=255 A",
                Some("ssh:255"),
            ),
            (
                "ssh, máy kia có dấu",
                "A ⏎ C=ssh job ~A ~⏎ ~C=false ~D=1 ~A D=0 A",
                None,
            ),
            (
                "shell lồng, dấu cuối của nó đọc tới thì đã thoát",
                "A ⏎ C=fish job ~A ~⏎ ~C=exit D=9 D=0 A",
                None,
            ),
            (
                "shell lồng trong shell không phát `C`",
                "A ⏎ job ~A ~⏎ ~C=false ~D=1 D=0 A",
                None,
            ),
            (
                "cat file có một dấu",
                "A ⏎ C=cat job D=9 D=0 A",
                Some("cat:0"),
            ),
            (
                "cat cả một phiên",
                "A ⏎ C=cat job ~A ~C=rm ~D=9 ~A D=0 A",
                None,
            ),
            (
                "cat cả một phiên, đọc tới thì đã thoát",
                "A ⏎ C=cat job A C=rm D=9 A D=0 A",
                None,
            ),
            (
                "cat phần cuối một phiên, đọc tới thì đã thoát",
                "A ⏎ C=cat job D=9 A C=rm D=1 A D=0 A",
                None,
            ),
            (
                "như trên, sau một lệnh có hỏi y/n",
                "A ⏎ C=apt job ~⏎ D=0 A ⏎ C=cat job D=9 A C=rm D=1 A D=0 A",
                None,
            ),
            (
                "`cat phiên; sleep` trong lúc có dòng gõ sẵn",
                "A ⏎ C=cat job ~⏎ C=rm job D=0 A",
                None,
            ),
            (
                "lệnh kế tiếp lại như thường",
                "A ⏎ C=cat job A C=rm D=9 A D=0 A ⏎ C=make job D=2 A",
                Some("make:2"),
            ),
            // `D` của Ctrl+Z là mã của lệnh trước; `report_finished` bỏ nó vì `vim` còn đó.
            ("Ctrl+Z", "A ⏎ C=vim job D=7 A", Some("vim:7")),
            (
                "Ctrl+Z rồi fg",
                "A ⏎ C=vim job D=7 A ⏎ C=fg job D=3 A",
                Some("fg:3"),
            ),
            // Enter trước dấu nhắc đầu tiên.
            ("Enter sớm", "⏎ A C=make job con D=2 A", Some("make:2")),
            (
                "Enter sớm, file cấu hình của shell còn chạy lệnh khác",
                "⏎ con A C=make job con D=2 A",
                None,
            ),
            (
                "như trên, từ dòng thứ hai",
                "⏎ con A C=ls job con D=0 A con ⏎ C=make job con D=2 A",
                Some("make:2"),
            ),
            (
                "shell không phát dấu, cat cả một phiên",
                "⏎ con A C=rm D=9 A ⏎ con A C=rm D=9 A",
                None,
            ),
            (
                "shell không phát dấu, cat chạy nền",
                "⏎ con+ A ⏎ C=rm D=9 A",
                None,
            ),
            (
                "như trên, nó chạy từ trước lần Enter này",
                "⏎ con+ ⏎ A C=rm D=9 A",
                None,
            ),
            // Máy bận: đọc dấu `C` của shell thì lệnh đã ở tiền cảnh.
            ("`C` đọc trễ", "A ⏎ ~C=make job D=2 A", Some("make:2")),
            (
                "`C` đọc trễ hơn cả giao diện",
                "A ⏎ C=ls D=0 A ⏎ job ~C=make D=2 A",
                Some("make:2"),
            ),
            (
                "mất `D` của một dòng thì dòng sau vẫn đúng",
                "A ⏎ C=ls ~D=1 A ⏎ C=make job D=2 A",
                Some("make:2"),
            ),
        ] {
            assert_eq!(replay(steps).as_deref(), expected, "{case}: {steps}");
        }
    }

    /// PTY thật đã bọc, đang chạy `script`.
    fn open(program: &str, script: &str) -> (TapPty, SharedLog) {
        let options = tty::Options {
            shell: Some(tty::Shell::new(
                program.into(),
                vec!["-c".into(), script.into()],
            )),
            ..Default::default()
        };
        let size = WindowSize {
            num_lines: 24,
            num_cols: 80,
            cell_width: 8,
            cell_height: 16,
        };
        let log = SharedLog::default();
        let pty = TapPty::new(tty::new(&options, size, 0).unwrap(), log.clone());
        (pty, log)
    }

    /// Đọc hết những gì script in ra.
    fn read_all(pty: &mut TapPty) -> Vec<u8> {
        let (mut out, mut buf) = (Vec::new(), [0; 7]);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match pty.reader().read(&mut buf) {
                // Hết chữ: macOS trả 0, Linux trả EIO.
                Ok(0) => break,
                Ok(n) => out.extend(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => break,
            }
        }
        out
    }

    #[test]
    fn a_real_pty_passes_every_byte_and_its_shell_is_believed() {
        let script =
            r"printf 'a\033]133;C;cmdline_url=x\007b\033]133;D;42\033\\\303\251c'; sleep 0.2";
        let (mut pty, log) = open("/bin/sh", script);
        assert_eq!(
            read_all(&mut pty),
            b"a\x1b]133;C;cmdline_url=x\x07b\x1b]133;D;42\x1b\\\xc3\xa9c"
        );
        let log = log.lock();
        assert!(log.trusted());
        let done = log.current.as_ref().and_then(|entry| entry.done);
        assert_eq!(done, Some(Some(42)));
    }

    #[test]
    fn a_job_in_front_of_the_shell_is_not_believed() {
        // `set -m`: lệnh con có nhóm tiến trình riêng và giữ tiền cảnh, như trong shell tương tác.
        let script = r#"set -m; sh -c 'printf "\033]133;D;42\007"; sleep 0.3'; printf 'xong'"#;
        let (mut pty, log) = open("bash", script);
        assert_eq!(read_all(&mut pty), b"\x1b]133;D;42\x07xong");
        assert_eq!(log.lock().trust, Trust::Fresh);
    }

    /// Script không có `set -m` nên lệnh con ở cùng nhóm với shell: `foreground` không phân biệt được, y như khi
    /// đọc tới thì lệnh đã thoát. Chỉ còn cách nhìn các tiến trình con.
    #[test]
    #[cfg(target_os = "linux")]
    fn after_an_early_enter_only_marks_of_the_shell_itself_are_believed() {
        use std::io::Write as _;
        let believed = |script: &str| {
            let (mut pty, log) = open("bash", script);
            let shell = pty.pty.child().id() as i32;
            log.lock().entered(1, true, || last_child(shell));
            pty.writer().write_all(b"\n").unwrap();
            let out = read_all(&mut pty);
            assert!(out.ends_with(b"\x1b]133;A\x07"), "{}", out.escape_ascii());
            log.lock().trusted()
        };
        let mark = r"printf '\033]133;A\007'";
        // Lệnh cuối cho shell còn đó khi đọc tới dấu.
        let wait = "read -t 0.3 y";
        assert!(believed(&format!("read x; {mark}; {wait}")), "shell tự in");
        for script in [
            format!("read x; env {mark}; {wait}"),
            format!("read x; (env {mark}; sleep 0.3) & {wait}"),
        ] {
            assert!(!believed(&script), "{script}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_last_code_counts_even_if_read_after_the_shell_is_gone() {
        let script = r"printf '\033]133;C;cmdline_url=x\007\033]133;D;3\007'";
        let (mut pty, log) = open("bash", script);
        let shell = pty.pty.child().id() as i32;
        // `wait` của tiến trình này chưa gọi nên shell thành zombie, hết tiền cảnh.
        let deadline = Instant::now() + Duration::from_secs(10);
        while foreground(pty.pty.file()) == Some(shell) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        read_all(&mut pty);
        let done = log.lock().current.as_ref().and_then(|entry| entry.done);
        assert_eq!(done, Some(Some(3)));
    }

    #[test]
    fn a_line_runs_until_its_done_mark() {
        let mut log = CommandLog::default();
        log.believe(|| None);
        log.read(Mark::Prompt, true);
        log.entered(1, true, || None);
        assert_eq!(log.line_running(), None, "chưa có dấu C nào: có khi shell chỉ phát A");
        log.read(Mark::Start(Some("make".into())), true);
        log.entered(1, false, || None);
        assert_eq!((log.line_running(), log.end_unknown()), (Some(true), false), "Enter lúc `make` ở tiền cảnh");
        log.read(Mark::Done(Some(0)), true);
        assert_eq!((log.line_running(), log.end_unknown()), (Some(false), false));
        log.read(Mark::Prompt, true);
        log.read(Mark::Start(Some("exec bash".into())), true);
        assert!(!log.end_unknown());
        log.entered(1, true, || None);
        assert_eq!((log.line_running(), log.end_unknown()), (Some(true), true), "`read`, hay đã thành shell khác");
    }

    #[test]
    fn marks_of_a_shell_behind_ssh_say_nothing_about_this_one() {
        // Bash này chỉ in `A` trong dấu nhắc; `ls` gõ cho fish ở máy kia.
        let mut log = CommandLog::default();
        log.believe(|| None);
        log.read(Mark::Prompt, true);
        log.entered(1, true, || None);
        log.entered(1, false, || None);
        log.read(Mark::Start(Some("ls".into())), false);
        assert_eq!(log.line_running(), None);
    }

    #[test]
    fn a_read_in_the_middle_of_a_line_does_not_end_it() {
        // Fish in `A` cả cho dấu nhắc của `read`.
        let mut log = CommandLog::default();
        log.believe(|| None);
        log.read(Mark::Prompt, true);
        log.entered(1, true, || None);
        log.read(Mark::Start(Some("read x; make".into())), true);
        log.read(Mark::Prompt, true);
        assert_eq!((log.line_running(), log.end_unknown()), (Some(true), true));
        log.entered(1, true, || None);
        log.started();
        log.read(Mark::Done(Some(2)), true);
        assert_eq!((log.line_running(), log.end_unknown()), (Some(false), false));
        assert_eq!(log.take(), Some(("read x; make".into(), 2)));
    }
}
