//! macOS: Finder giao cho tre-term mở thư mục hay script (Open With, kéo thả lên icon ở Dock, hay khi
//! tre-term là app mặc định của file .command / .sh / file chạy được). GPUI đưa vào đây URL `file://`.

use std::path::{Path, PathBuf};

use crate::term::Launch;

/// Cửa sổ cần mở cho một URL Finder gửi: thư mục thì shell đứng ở đó; file thì chạy nó trong shell đăng
/// nhập rồi để lại shell (cửa sổ không đóng ngay khi script xong, như Terminal.app). URL khác: bỏ qua.
pub fn launch_for_url(url: &str) -> Option<Launch> {
    let path = PathBuf::from(percent_decode(url.strip_prefix("file://")?));
    if path.is_dir() {
        return Some(Launch { working_directory: Some(path), ..Launch::default() });
    }
    if !path.is_file() {
        return None;
    }
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into());
    let script = quote(&path.to_string_lossy());
    let run = if is_executable(&path) {
        script
    } else {
        // Script chưa có quyền chạy: gọi trình thông dịch theo đuôi file.
        let interpreter = match path.extension().and_then(|e| e.to_str()) {
            Some("zsh") => "zsh",
            Some("csh") => "csh",
            Some("pl") => "perl",
            _ => "sh",
        };
        format!("{interpreter} {script}")
    };
    Some(Launch {
        command: Some((shell.clone(), vec!["-lc".into(), format!("{run}; exec {} -l", quote(&shell))])),
        working_directory: path.parent().map(Path::to_path_buf),
        ..Launch::default()
    })
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// Đặt trong nháy đơn cho shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Giải mã %XX của URL (đường dẫn có dấu cách, chữ có dấu).
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = s.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_paths() {
        assert_eq!(percent_decode("/Users/a/My%20Dir/Ti%E1%BA%BFng"), "/Users/a/My Dir/Tiếng");
        assert_eq!(percent_decode("/a%2"), "/a%2");
    }

    #[test]
    fn folder_and_script() {
        let dir = std::env::temp_dir().join(format!("tre-term-open-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a b")).unwrap();
        let script = dir.join("it's.command");
        std::fs::write(&script, "echo hi\n").unwrap();

        let url = format!("file://{}/a%20b/", dir.display());
        let folder = launch_for_url(&url).unwrap();
        assert_eq!(folder.command, None);
        assert_eq!(folder.working_directory.as_deref(), Some(dir.join("a b").as_path()));

        let url = format!("file://{}/it's.command", dir.display());
        let run = launch_for_url(&url).unwrap();
        let (_, args) = run.command.unwrap();
        assert_eq!(args[0], "-lc");
        assert!(args[1].starts_with(&format!("sh '{}/it'\\''s.command'; exec ", dir.display())), "{}", args[1]);
        assert_eq!(run.working_directory.as_deref(), Some(dir.as_path()));

        assert!(launch_for_url("https://example.com").is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
