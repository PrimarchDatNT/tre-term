//! Menu chuột phải: các mục, mục nào bấm được, chọn bằng phím mũi tên. Phần vẽ ở `view`.

use std::path::{Path, PathBuf};

use gpui::{Pixels, Point};

use crate::links::Link;

/// Việc một mục trong menu làm.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Copy,
    Paste,
    SelectAll,
    OpenLink(Link),
    CopyLink(String),
    Clear,
    OpenFolder(PathBuf),
    NewWindow,
    CloseWindow,
    Find,
    Settings,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Item {
        label: &'static str,
        /// Chữ mờ bên phải: phím tắt, hay tên thư mục.
        hint: Option<String>,
        command: Command,
        enabled: bool,
    },
    /// Dòng cỡ chữ: nút −, phần trăm (bấm để về cỡ gốc), nút +. Bấm không đóng menu.
    Zoom,
    Separator,
}

pub struct ContextMenu {
    /// Chỗ bấm chuột phải (toạ độ trong cửa sổ): góc trên trái của menu.
    pub position: Point<Pixels>,
    pub rows: Vec<Row>,
    /// Dòng đang sáng (chuột trỏ vào hay chọn bằng mũi tên).
    pub selected: Option<usize>,
}

fn item(label: &'static str, hint: Option<&str>, command: Command, enabled: bool) -> Row {
    Row::Item { label, hint: hint.map(String::from), command, enabled }
}

impl ContextMenu {
    /// `link`: link dưới con trỏ chuột; `folder`: thư mục shell đang đứng.
    pub fn new(
        position: Point<Pixels>,
        has_selection: bool,
        link: Option<Link>,
        folder: Option<PathBuf>,
    ) -> Self {
        let mut rows = vec![
            item("Copy", Some("Ctrl+Shift+C"), Command::Copy, has_selection),
            item("Paste", Some("Ctrl+Shift+V"), Command::Paste, true),
            item("Select All", Some("Ctrl+Shift+A"), Command::SelectAll, true),
            item("Find…", Some("Ctrl+Shift+F"), Command::Find, true),
        ];
        if let Some(link) = link {
            rows.push(Row::Separator);
            let text = link.to_string();
            rows.push(item("Open Link", None, Command::OpenLink(link), true));
            rows.push(item("Copy Link", None, Command::CopyLink(text), true));
        }
        rows.push(Row::Separator);
        rows.push(item("Clear", Some("Ctrl+Shift+L"), Command::Clear, true));
        rows.push(Row::Zoom);
        rows.push(Row::Separator);
        if let Some(folder) = folder {
            let home = std::env::var_os("HOME").map(PathBuf::from);
            let hint = folder_hint(&folder, home.as_deref());
            rows.push(item("Open Folder", Some(&hint), Command::OpenFolder(folder), true));
        }
        rows.push(item("New Window", Some("Ctrl+Shift+N"), Command::NewWindow, true));
        rows.push(item("Close Window", Some("Ctrl+Shift+W"), Command::CloseWindow, true));
        rows.push(Row::Separator);
        rows.push(item("Settings…", Some("Ctrl+,"), Command::Settings, true));
        ContextMenu { position, rows, selected: None }
    }

    pub fn is_selectable(&self, index: usize) -> bool {
        match self.rows.get(index) {
            Some(Row::Item { enabled, .. }) => *enabled,
            Some(Row::Zoom) => true,
            _ => false,
        }
    }

    /// Mũi tên lên (`-1`) / xuống (`1`): sang dòng bấm được kế tiếp, hết thì vòng lại.
    pub fn move_selection(&mut self, delta: isize) {
        let n = self.rows.len() as isize;
        let mut i = match self.selected {
            Some(i) => i as isize,
            None if delta > 0 => -1,
            None => n,
        };
        for _ in 0..n {
            i = (i + delta).rem_euclid(n);
            if self.is_selectable(i as usize) {
                self.selected = Some(i as usize);
                return;
            }
        }
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.selected.and_then(|i| self.rows.get(i))
    }
}

/// Tên ngắn của thư mục để hiện mờ bên phải: `~` cho thư mục nhà, còn lại là tên thư mục cuối.
pub fn folder_hint(path: &Path, home: Option<&Path>) -> String {
    if home == Some(path) {
        return "~".into();
    }
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn labels(menu: &ContextMenu) -> Vec<&str> {
        menu.rows
            .iter()
            .map(|r| match r {
                Row::Item { label, .. } => *label,
                Row::Zoom => "zoom",
                Row::Separator => "-",
            })
            .collect()
    }

    #[test]
    fn rows_depend_on_link_and_folder() {
        let plain = ContextMenu::new(point(px(0.), px(0.)), true, None, None);
        assert_eq!(
            labels(&plain),
            [
                "Copy", "Paste", "Select All", "Find…", "-", "Clear", "zoom", "-", "New Window", "Close Window",
                "-", "Settings…"
            ]
        );
        let full = ContextMenu::new(
            point(px(0.), px(0.)),
            false,
            Some(Link::Url("https://zed.dev".into())),
            Some("/tmp".into()),
        );
        assert_eq!(
            labels(&full),
            [
                "Copy", "Paste", "Select All", "Find…", "-", "Open Link", "Copy Link", "-", "Clear", "zoom",
                "-", "Open Folder", "New Window", "Close Window", "-", "Settings…"
            ]
        );
        assert!(!full.is_selectable(0), "không có chữ đang chọn thì Copy mờ");
        let file = Link::File { path: "/src/a.rs".into(), line: Some(12), column: None };
        let on_file = ContextMenu::new(point(px(0.), px(0.)), true, Some(file.clone()), None);
        assert_eq!(on_file.rows[5], item("Open Link", None, Command::OpenLink(file), true));
        assert_eq!(on_file.rows[6], item("Copy Link", None, Command::CopyLink("/src/a.rs:12".into()), true));
        assert_eq!(
            full.rows[11],
            item("Open Folder", Some("tmp"), Command::OpenFolder("/tmp".into()), true)
        );
    }

    #[test]
    fn arrows_skip_separators_and_disabled_rows_and_wrap() {
        let mut menu = ContextMenu::new(point(px(0.), px(0.)), false, None, None);
        menu.move_selection(1);
        assert_eq!(menu.selected, Some(1), "Copy mờ nên bỏ qua");
        menu.move_selection(1);
        menu.move_selection(1);
        menu.move_selection(1);
        assert_eq!(menu.selected, Some(5), "bỏ qua dòng kẻ");
        menu.move_selection(1);
        assert_eq!(menu.selected_row(), Some(&Row::Zoom));
        menu.selected = Some(11);
        menu.move_selection(1);
        assert_eq!(menu.selected, Some(1), "hết thì vòng lên đầu");
        menu.selected = None;
        menu.move_selection(-1);
        assert_eq!(menu.selected, Some(11), "mũi tên lên lúc chưa chọn: dòng cuối");
    }

    #[test]
    fn folder_hint_is_short() {
        let home = Path::new("/home/me");
        assert_eq!(folder_hint(Path::new("/home/me"), Some(home)), "~");
        assert_eq!(folder_hint(Path::new("/home/me/src/tre-term"), Some(home)), "tre-term");
        assert_eq!(folder_hint(Path::new("/"), Some(home)), "/");
    }
}
