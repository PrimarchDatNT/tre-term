//! Link dưới con trỏ chuột trong chữ của terminal: URL, và đường dẫn tới một file có thật, kèm dòng và cột
//! nếu có (`src/a.rs:12:5`, `File "a.py", line 12`). Hàng bị xuống dòng tự động được nối lại trước khi tìm.
//!
//! Cách nối hàng (cờ WRAPLINE, bỏ ô đệm của chữ rộng) và các dạng đường dẫn theo
//! crates/terminal/src/alacritty/hyperlinks.rs và `path_hyperlink_regexes` mặc định của Zed 1.31 (GPL-3.0),
//! viết lại không dùng biểu thức chính quy.

use std::{
    ffi::OsString,
    fmt,
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use alacritty_terminal::{
    Term,
    grid::Dimensions,
    index::{Column, Line, Point},
    term::cell::{Cell, Flags},
};
use gpui::App;

use crate::term::{Content, IndexedCell};

/// Nối nhiều nhất chừng này hàng ở mỗi phía ngoài màn hình (một file rút gọn in ra có thể là một dòng dài vô tận).
const MAX_ROWS: usize = 200;
/// Đường dẫn dài hơn chừng này byte thì hệ thống cũng không mở được (PATH_MAX).
const MAX_PATH: usize = 4096;
/// Thử nhiều nhất chừng này dấu `:` làm chỗ hết đường dẫn, mỗi lần thử là một lần hỏi hệ thống file.
const MAX_COLONS: usize = 8;
/// Lệnh mở Zed, thử lần lượt. `zeditor` là tên trong gói của Arch và NixOS, đứng trước vì ở đó `zed` có thể là
/// trình theo dõi sự kiện của ZFS. App trên macOS mở từ Dock không có /usr/local/bin trong PATH.
const EDITORS: [&str; 3] = ["zeditor", "zed", "/usr/local/bin/zed"];

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Url(String),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
}

/// Chữ để chép: URL, hay đường dẫn tuyệt đối kèm dòng và cột.
impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Link::Url(url) => f.write_str(url),
            Link::File { .. } => f.write_str(&self.target().to_string_lossy()),
        }
    }
}

impl Link {
    /// `đường/dẫn:dòng:cột`, dạng CLI của Zed nhận.
    fn target(&self) -> OsString {
        match self {
            Link::Url(url) => url.into(),
            Link::File { path, line, column } => {
                let mut target = path.clone().into_os_string();
                for number in [line, column].into_iter().flatten() {
                    target.push(format!(":{number}"));
                }
                target
            }
        }
    }

    /// Mở URL như trước nay; mở file bằng Zed ở đúng dòng và cột, máy không có Zed thì bằng app mặc định.
    pub fn open(&self, cx: &mut App) {
        let path = match self {
            Link::Url(url) => return cx.open_url(url),
            Link::File { path, .. } => path.clone(),
        };
        let target = self.target();
        let in_editor = cx.background_executor().spawn(async move {
            EDITORS.iter().any(|editor| {
                let mut command = Command::new(editor);
                command
                    .arg(&target)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                command.status().is_ok_and(|status| status.success())
            })
        });
        cx.spawn(async move |cx| {
            if !in_editor.await {
                cx.update(|cx| cx.open_with_system(&path));
            }
        })
        .detach();
    }
}

/// Dòng chữ chứa ô `point`, nối các hàng bị xuống dòng tự động kể cả phần ngoài màn hình, và vị trí của ô đó
/// trong dòng. Đọc từ ảnh chụp `content`: người dùng bấm vào thứ họ thấy, còn lưới của terminal có thể đã trôi.
pub fn line_at(content: &Content, point: Point) -> Option<(Vec<char>, usize)> {
    let cells = &content.cells;
    let clicked = cells.iter().position(|c| c.point == point)?;
    let columns = cells.last()?.point.column.0 + 1;
    let rows: Vec<&[IndexedCell]> = cells.chunks(columns).collect();
    let row = clicked / columns;
    let joined = |row: &&&[IndexedCell]| row.last().is_some_and(|c| wraps(&c.cell));
    let first = row - rows[..row].iter().rev().take_while(joined).count();
    let last = row + rows[row..].iter().take_while(joined).count();

    let mut text = Vec::new();
    if first == 0 {
        text.extend(&content.above);
    }
    let mut at = 0;
    let seen = cells.iter().enumerate().take((last + 1) * columns);
    for (index, cell) in seen.skip(first * columns) {
        push(&mut text, &cell.cell);
        if index == clicked {
            let marks = cell.cell.zerowidth().map_or(0, <[char]>::len);
            at = text.len().saturating_sub(1 + marks);
        }
    }
    if last == rows.len() {
        text.extend(&content.below);
    }
    Some((text, at))
}

/// Phần nằm ngoài màn hình của dòng chữ ở hàng đầu và ở hàng cuối, khi chúng bị xuống dòng tự động.
pub fn off_screen<T>(term: &Term<T>) -> (Vec<char>, Vec<char>) {
    let grid = term.grid();
    let last_column = grid.last_column();
    let joined = |line: &Line| wraps(&grid[*line][last_column]);
    let text = |lines: Range<i32>| {
        let mut text = Vec::new();
        for line in lines.map(Line) {
            for column in (0..=last_column.0).map(Column) {
                push(&mut text, &grid[line][column]);
            }
        }
        text
    };
    let top = -(grid.display_offset() as i32);
    let end = top + grid.screen_lines() as i32;
    let before = (grid.topmost_line().0..top).rev().take(MAX_ROWS);
    let above = before.map(Line).take_while(joined).count() as i32;
    let after = (end..=grid.bottommost_line().0).take(MAX_ROWS);
    let below = after.map(|line| Line(line - 1)).take_while(joined).count() as i32;
    (text(top - above..top), text(end..end + below))
}

/// Hàng có ô cuối này còn nối sang hàng sau.
fn wraps(last: &Cell) -> bool {
    last.flags.contains(Flags::WRAPLINE)
}

fn push(text: &mut Vec<char>, cell: &Cell) {
    // Ô đệm của chữ rộng: không có chữ riêng, bấm vào nó là bấm vào chữ đứng trước.
    let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    if !cell.flags.intersects(spacer) {
        text.push(cell.c);
    }
    text.extend(cell.zerowidth().into_iter().flatten());
}

/// Link chứa chữ thứ `at` của `text`. `file` trả lời một chuỗi có là đường dẫn tới file có thật không.
pub fn link_in(text: &[char], at: usize, file: impl Fn(&str) -> Option<PathBuf>) -> Option<Link> {
    url_in(text, at)
        .map(Link::Url)
        .or_else(|| file_in(text, at, file))
}

/// Đường dẫn trong chữ thành file có thật: tuyệt đối, `~/…`, hay tính từ `cwd`.
pub fn existing_file(text: &str, cwd: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let path = match text.strip_prefix("~/") {
        Some(rest) => home?.join(rest),
        None => cwd.unwrap_or_else(|| Path::new("")).join(text),
    };
    // `components` bỏ các `./` ở giữa.
    (path.is_absolute() && path.is_file()).then(|| path.components().collect())
}

/// Khoảng chữ quanh `at` không dính ký tự nào trong `stop`.
fn word_around(text: &[char], at: usize, stop: impl Fn(char) -> bool) -> Option<Range<usize>> {
    if stop(*text.get(at)?) {
        return None;
    }
    let start = text[..at]
        .iter()
        .rposition(|&c| stop(c))
        .map_or(0, |i| i + 1);
    let end = text[at..]
        .iter()
        .position(|&c| stop(c))
        .map_or(text.len(), |i| at + i);
    Some(start..end)
}

/// Chữ trông như URL (tách theo khoảng trắng và dấu ngoặc).
fn url_in(text: &[char], at: usize) -> Option<String> {
    let word = word_around(text, at, |c| {
        c.is_whitespace() || "<>\"'`|(){}[]".contains(c)
    })?;
    let word: String = text[word].iter().collect();
    let word = word.trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let (scheme, rest) = word.split_once("://")?;
    let known = ["http", "https", "file", "ftp", "ssh", "git"];
    (known.contains(&scheme) && !rest.is_empty()).then(|| word.to_string())
}

/// File có thật ở chỗ bấm: thử phần trong nháy (đường dẫn có dấu cách), rồi cả từ, rồi phần hẹp hơn giữa các
/// dấu ngoặc, `=` và `,`.
fn file_in(text: &[char], at: usize, file: impl Fn(&str) -> Option<PathBuf>) -> Option<Link> {
    let quoted = ['"', '\'', '`'].into_iter().filter_map(|quote| {
        let inside = word_around(text, at, |c| c == quote)?;
        (inside.start > 0 && inside.end < text.len()).then_some(inside)
    });
    let word = word_around(text, at, char::is_whitespace);
    let narrow = word_around(text, at, |c| {
        c.is_whitespace() || "<>\"'`|(){}[]=,".contains(c)
    });
    let words = [word, narrow].into_iter().flatten().map(|word| {
        let inside = &text[word.clone()];
        let opening = inside
            .iter()
            .take_while(|c| "([{<\"'`".contains(**c))
            .count();
        let closing = inside
            .iter()
            .rev()
            .take_while(|c| ")]}>\"'`.,;:!?".contains(**c))
            .count();
        word.start + opening..word.end.saturating_sub(closing)
    });
    quoted
        .chain(words)
        .filter(|range| range.contains(&at))
        .find_map(|range| file_at(text, range, at, &file))
}

/// `range` mở đầu bằng đường dẫn tới một file có thật, và chữ thứ `at` nằm trong đường dẫn hay số dòng của nó.
fn file_at(
    text: &[char],
    range: Range<usize>,
    at: usize,
    file: impl Fn(&str) -> Option<PathBuf>,
) -> Option<Link> {
    let word: String = text[range.clone()].iter().collect();
    if word.len() > MAX_PATH {
        return None;
    }
    // Tên file có thể chứa `:`, nên thử cả từ trước rồi mới tới phần trước từng dấu `:`.
    let colons = word.match_indices(':').map(|(i, _)| i).take(MAX_COLONS);
    let (cut, path) = std::iter::once(word.len())
        .chain(colons)
        .find_map(|cut| Some((cut, file(&word[..cut])?)))?;
    let (mut line, column, len) = position(&word[cut..]);
    // Phần sau số dòng (`a.rs:12:fn main` của grep) là chữ thường.
    if at >= range.start + word[..cut + len].chars().count() {
        return None;
    }
    if line.is_none() {
        // Python: `File "a.py", line 12`. 24 chữ đủ cho phần nối và mọi số dòng.
        let after: String = text[range.end..].iter().take(24).collect();
        line = after
            .strip_prefix("\", line ")
            .and_then(number)
            .map(|(n, _)| n);
    }
    Some(Link::File { path, line, column })
}

/// `:12:5` ở đầu chuỗi: dòng, cột, và số byte đã dùng.
fn position(text: &str) -> (Option<u32>, Option<u32>, usize) {
    let after_colon = |text: &str| number(text.strip_prefix(':')?);
    let Some((line, len)) = after_colon(text) else {
        return (None, None, 0);
    };
    match after_colon(&text[len + 1..]) {
        Some((column, more)) => (Some(line), Some(column), len + more + 2),
        None => (Some(line), None, len + 1),
    }
}

/// Số ở đầu chuỗi và độ dài của nó. `12abc` không phải số.
fn number(text: &str) -> Option<(u32, usize)> {
    let len = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let glued = text[len..].starts_with(|c: char| c.is_alphanumeric() || c == '_');
    (!glued)
        .then(|| text[..len].parse().ok())?
        .map(|n| (n, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::{TermBounds, make_content};
    use alacritty_terminal::{
        event::VoidListener,
        grid::Scroll,
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };

    /// Các file "có thật" trong test; thư mục đang đứng là /w.
    fn file(text: &str) -> Option<PathBuf> {
        let path = Path::new("/w").join(text);
        let files = [
            "/w/src/a.rs",
            "/w/a.py",
            "/w/Makefile",
            "/w/Tải về/ảnh 1.txt",
            "/w/copy(1).txt",
            "/w/10:30.log",
        ];
        files.contains(&path.to_str()?).then_some(path)
    }

    /// Link khi bấm vào chữ đầu tiên của `on` trong `text`, viết như `Copy Link` chép ra.
    fn click(text: &str, on: &str) -> Option<String> {
        let at = text[..text.find(on).unwrap()].chars().count();
        let text: Vec<char> = text.chars().collect();
        link_in(&text, at, file).map(|link| link.to_string())
    }

    #[test]
    fn urls_are_found_under_the_click() {
        let text = "xem (https://zed.dev/docs). nhé";
        assert_eq!(click(text, "zed").as_deref(), Some("https://zed.dev/docs"));
        assert_eq!(click(text, "xem"), None);
        assert_eq!(click(text, "("), None);
    }

    #[test]
    fn paths_are_found_with_their_line_and_column() {
        for (text, on, expected) in [
            ("src/a.rs:12:5", "a.rs", "/w/src/a.rs:12:5"),
            ("src/a.rs:12:5", "12", "/w/src/a.rs:12:5"),
            ("  --> src/a.rs:12:5", "src", "/w/src/a.rs:12:5"),
            ("src/a.rs", "src", "/w/src/a.rs"),
            ("/w/src/a.rs:7", "w/", "/w/src/a.rs:7"),
            ("xem src/a.rs:12, rồi", "src", "/w/src/a.rs:12"),
            ("xem src/a.rs.", "src", "/w/src/a.rs"),
            ("panicked at src/a.rs:12:5:", "src", "/w/src/a.rs:12:5"),
            ("(src/a.rs:12)", "src", "/w/src/a.rs:12"),
            ("Update(src/a.rs:12-15)", "src", "/w/src/a.rs:12"),
            ("[a](src/a.rs:12)", "src", "/w/src/a.rs:12"),
            ("[src/a.rs:12](x)", "src", "/w/src/a.rs:12"),
            ("--file=src/a.rs,b", "src", "/w/src/a.rs"),
            ("'src/a.rs:12:5'", "src", "/w/src/a.rs:12:5"),
            ("`src/a.rs`", "src", "/w/src/a.rs"),
            ("File \"a.py\", line 12, in f", "a.py", "/w/a.py:12"),
            ("File \"a.py\", in f", "a.py", "/w/a.py"),
            ("ls 'Tải về/ảnh 1.txt' x", "1.txt", "/w/Tải về/ảnh 1.txt"),
            ("ls 'Tải về/ảnh 1.txt' x", " 1.", "/w/Tải về/ảnh 1.txt"),
            ("copy(1).txt:3", "copy", "/w/copy(1).txt:3"),
            ("10:30.log:4", "30", "/w/10:30.log:4"),
            // grep: số dòng rồi tới chữ của dòng đó.
            ("src/a.rs:12:fn main", "12", "/w/src/a.rs:12"),
            ("src/a.rs:fn main", "src", "/w/src/a.rs"),
            ("src/a.rs:12abc", "src", "/w/src/a.rs"),
            ("src/a.rs:99999999999", "src", "/w/src/a.rs"),
        ] {
            assert_eq!(
                click(text, on).as_deref(),
                Some(expected),
                "{text:?} ở {on:?}"
            );
        }
    }

    #[test]
    fn plain_text_is_not_a_link() {
        for (text, on) in [
            ("src/b.rs:12:5", "src"),
            ("chữ thường", "chữ"),
            ("src/a.rs:12:fn main", "fn"),
            ("src/a.rs  x", "  x"),
            ("...", "."),
            ("\"\"", "\""),
            ("it's Makefile's", "s Make"),
        ] {
            assert_eq!(click(text, on), None, "{text:?} ở {on:?}");
        }
        let long: Vec<char> = "a:".repeat(100_000).chars().collect();
        let asked = std::cell::Cell::new(0);
        let count = |_: &str| {
            asked.set(asked.get() + 1);
            None
        };
        assert_eq!(link_in(&long, 5, count), None);
        assert_eq!(asked.get(), 0, "từ dài vô lý thì khỏi hỏi hệ thống file");
        let colons: Vec<char> = "a:".repeat(1000).chars().collect();
        assert_eq!(link_in(&colons, 5, |s| count(s)), None);
        assert!(asked.get() <= 2 * (MAX_COLONS + 1));
    }

    #[test]
    fn only_real_files_count() {
        let dir = std::env::temp_dir().join(format!("tre-term-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "").unwrap();
        let find = |text: &str| existing_file(text, Some(&dir), Some(&dir));
        let path = dir.join("src/a.rs");
        assert_eq!(find("src/a.rs"), Some(path.clone()));
        assert_eq!(find("./src/a.rs"), Some(path.clone()));
        assert_eq!(find("~/src/a.rs"), Some(path.clone()));
        assert_eq!(find(path.to_str().unwrap()), Some(path.clone()));
        assert_eq!(find("src"), None, "thư mục");
        assert_eq!(find("src/b.rs"), None);
        assert_eq!(find(""), None);
        assert_eq!(existing_file("src/a.rs", None, None), None);
        assert_eq!(existing_file("~/src/a.rs", Some(&dir), None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Màn hình 10 cột × 4 hàng, giữ 100 hàng đã cuộn qua.
    fn screen(output: &str) -> Term<VoidListener> {
        let config = Config {
            scrolling_history: 100,
            ..Default::default()
        };
        let mut term = Term::new(config, &TermSize::new(10, 4), VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new()
            .advance(&mut term, output.as_bytes());
        term
    }

    fn line_on(term: &Term<VoidListener>, line: i32, column: usize) -> Option<(Vec<char>, usize)> {
        let content = make_content(term, TermBounds::default());
        line_at(&content, Point::new(Line(line), Column(column)))
    }

    fn link_on(term: &Term<VoidListener>, line: i32, column: usize) -> Option<String> {
        let (text, at) = line_on(term, line, column)?;
        link_in(&text, at, file).map(|link| link.to_string())
    }

    #[test]
    fn wrapped_links_are_joined_even_off_screen() {
        // URL 30 chữ trên 3 hàng, rồi 3 hàng nữa: hai hàng đầu của nó đã cuộn khỏi màn hình 4 hàng.
        let url = "https://zed.dev/docs/abcdefghi";
        let mut term = screen(&format!("a\r\nb\r\nc\r\nd\r\n{url}\r\n1\r\n2\r\n3"));
        assert_eq!(link_on(&term, 0, 3).as_deref(), Some(url), "hàng cuối");
        assert_eq!(link_on(&term, 1, 0), None);
        // Cuộn lên tới khi mỗi hàng của nó lần lượt nằm ở mép dưới.
        for (offset, line) in [(3, 0), (4, -1), (5, -2)] {
            term.scroll_display(Scroll::Bottom);
            term.scroll_display(Scroll::Delta(offset));
            assert_eq!(link_on(&term, line, 0).as_deref(), Some(url), "{offset}");
            assert_eq!(link_on(&term, -3, 0), None);
        }

        let term = screen("--> src/a.rs:12:5 x");
        assert_eq!(link_on(&term, 0, 5).as_deref(), Some("/w/src/a.rs:12:5"));
        assert_eq!(link_on(&term, 1, 4).as_deref(), Some("/w/src/a.rs:12:5"));

        // Hai hàng đầy chữ nhưng xuống dòng thật: không nối.
        let term = screen("https://a.\r\nsrc/a.rs");
        assert_eq!(link_on(&term, 0, 0).as_deref(), Some("https://a"));
        assert_eq!(link_on(&term, 1, 0).as_deref(), Some("/w/src/a.rs"));
    }

    #[test]
    fn wide_and_combining_characters_keep_the_click_in_place() {
        // Mỗi chữ Hán chiếm hai ô; chữ thứ năm không vừa cột cuối nên cả nó xuống hàng.
        let term = screen("a日本語中文 src/a.rs");
        let (text, at) = line_on(&term, 0, 4).unwrap();
        assert_eq!(text[at], '本', "nửa sau của chữ rộng là chính chữ đó");
        assert!(
            text.iter()
                .collect::<String>()
                .starts_with("a日本語中文 src/a.rs")
        );
        assert_eq!(link_on(&term, 1, 5).as_deref(), Some("/w/src/a.rs"));

        // Tên file viết với dấu tách rời (NFD, như trên macOS) giữ đủ dấu.
        let term = screen("Ta\u{309}i x");
        let (text, at) = line_on(&term, 0, 2).unwrap();
        assert_eq!(text[at], 'i');
        assert!(text.starts_with(&['T', 'a', '\u{309}', 'i', ' ']));
    }

    #[test]
    fn clicks_outside_the_grid_are_ignored() {
        let term = screen("x");
        assert!(line_on(&term, 4, 0).is_none());
        assert!(line_on(&term, -1, 0).is_none());
        assert!(line_on(&term, 0, 10).is_none());
        let empty = Content::default();
        assert!(line_at(&empty, Point::new(Line(0), Column(0))).is_none());
    }
}
