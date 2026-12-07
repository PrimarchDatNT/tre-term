//! tre-term: terminal của TRE. Lõi là alacritty_terminal (đúng bản Zed dùng), giao diện là GPUI của
//! Zed 1.31, phần vẽ chép theo terminal của Zed, nên chữ hiện ra giống hệt terminal trong Zed.
//! Thiết lập đọc từ ~/.config/zed/settings.json (phần "terminal" và "theme").

mod config;
mod element;
mod gpu_hint;
mod keys;
mod konsole;
mod menu;
mod mouse;
mod term;
mod view;

use std::{path::PathBuf, process::ExitCode, rc::Rc};

use gpui::{
    App, AppContext, Bounds, Focusable, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, px, size,
};

use crate::{
    config::Config,
    term::{Launch, Spawned, Terminal},
    view::TerminalView,
};

const USAGE: &str = "Cách dùng: tre-term [-d|--working-directory THƯ_MỤC] [-e|--command LỆNH [THAM_SỐ...]]

Mở terminal chạy shell của bạn (hoặc LỆNH). Font, cỡ chữ và màu lấy từ ~/.config/zed/settings.json
(phần \"terminal\" và \"theme\") để giống terminal trong Zed.

Phím tắt: Ctrl+Shift+C/V chép/dán, Ctrl+Shift+A chọn hết, Ctrl+Shift+L xoá màn hình,
Shift+PgUp/PgDn/Home/End cuộn, Ctrl+=/−/0 hay Ctrl+lăn chuột cỡ chữ, Ctrl+Shift+N cửa sổ mới,
Ctrl+Shift+W đóng, chuột phải mở menu.";

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<Launch>, String> {
    let mut args = args.into_iter();
    let mut launch = Launch::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("tre-term {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "-e" | "-x" | "--command" | "--" => {
                let program = args.next().ok_or("thiếu lệnh sau -e")?;
                launch.command = Some((program, args.collect()));
                break;
            }
            "-d" | "--working-directory" | "--workdir" => {
                launch.working_directory = Some(args.next().ok_or("thiếu thư mục")?.into());
            }
            other => {
                if let Some(dir) = other
                    .strip_prefix("--working-directory=")
                    .or_else(|| other.strip_prefix("--workdir="))
                {
                    launch.working_directory = Some(dir.into());
                } else {
                    return Err(format!("không hiểu tham số {other:?}\n\n{USAGE}"));
                }
            }
        }
    }
    if launch.working_directory.is_none() {
        // Mở từ thanh TRE thì thư mục hiện tại thường là "/": vào thư mục nhà như Konsole.
        let cwd = std::env::current_dir().ok().filter(|d| d.as_os_str() != "/");
        launch.working_directory = cwd.or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    }
    Ok(Some(launch))
}

fn open_window(config: Rc<Config>, launch: &Launch, cx: &mut App) {
    let spawned = match Spawned::new(&config, launch) {
        Ok(spawned) => spawned,
        Err(e) => {
            eprintln!("tre-term: không mở được PTY: {e}");
            if cx.windows().is_empty() {
                cx.quit();
            }
            return;
        }
    };
    let bounds = Bounds::centered(None, size(px(1000.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("Terminal".into()), ..Default::default() }),
        app_id: Some("tre-term".into()),
        window_decorations: Some(WindowDecorations::Server),
        window_background: WindowBackgroundAppearance::Opaque,
        window_min_size: Some(size(px(240.), px(120.))),
        ..Default::default()
    };
    let result = cx.open_window(options, |window, cx| {
        let terminal = cx.new(|cx| {
            let palette = config.dark.clone();
            Terminal::new(spawned, &config, palette, cx)
        });
        cx.new(|cx| TerminalView::new(terminal, config.clone(), window, cx))
    });
    match result {
        Ok(handle) => {
            handle
                .update(cx, |view, window, cx| {
                    let focus = view.focus_handle(cx);
                    window.focus(&focus, cx);
                    window.activate_window();
                })
                .ok();
        }
        Err(e) => eprintln!("tre-term: không mở được cửa sổ: {e:#}"),
    }
}

/// Ghi log của GPUI và tre-term ra stderr. Mặc định chỉ lỗi; `RUST_LOG=info` (hay warn, debug) để xem
/// thêm, ví dụ GPU nào được chọn.
struct StderrLog(log::LevelFilter);

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.0
    }

    fn log(&self, record: &log::Record) {
        // Dòng GPUI báo GPU đã chọn (mức info) dùng cho gpu_hint; thấy rồi thì thôi nghe mức info.
        if gpu_hint::observe(record) {
            log::set_max_level(self.0);
        }
        if self.enabled(record.metadata()) {
            eprintln!("tre-term [{}] {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

fn init_log() {
    let level = std::env::var("RUST_LOG")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(log::LevelFilter::Error);
    if log::set_boxed_logger(Box::new(StderrLog(level))).is_ok() {
        // Nghe cả mức info tới khi GPUI báo GPU đã chọn (gpu_hint), chỉ in theo `level`.
        log::set_max_level(level.max(log::LevelFilter::Info));
    }
}

fn main() -> ExitCode {
    gpu_hint::apply();
    init_log();
    let launch = match parse_args(std::env::args().skip(1)) {
        Ok(Some(launch)) => launch,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tre-term: {e}");
            return ExitCode::from(2);
        }
    };
    let config = Rc::new(Config::load());

    gpui_platform::application().run(move |cx: &mut App| {
        view::bind_keys(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        open_window(config.clone(), &launch, cx);
    });
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Option<Launch>, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn command_after_e_keeps_its_own_arguments() {
        let launch = args(&["-d", "/tmp", "-e", "htop", "-d", "5"]).unwrap().unwrap();
        assert_eq!(launch.working_directory, Some(PathBuf::from("/tmp")));
        assert_eq!(launch.command, Some(("htop".to_string(), vec!["-d".to_string(), "5".to_string()])));
    }

    #[test]
    fn unknown_flags_are_errors() {
        assert!(args(&["--bogus"]).is_err());
        assert!(args(&["-e"]).is_err());
        assert!(args(&["--workdir=/tmp"]).unwrap().unwrap().working_directory == Some("/tmp".into()));
    }
}
