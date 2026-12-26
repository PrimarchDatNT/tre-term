//! tre-term: terminal của TRE. Lõi là alacritty_terminal (đúng bản Zed dùng), giao diện là GPUI của
//! Zed 1.31, phần vẽ chép theo terminal của Zed, nên chữ hiện ra giống hệt terminal trong Zed.
//! Thiết lập đọc từ ~/.config/zed/settings.json (phần "terminal" và "theme"), profile Konsole mặc định,
//! rồi ~/.config/tre-term/settings.json (bảng Settings).

mod config;
mod element;
mod gpu_hint;
mod input;
mod keys;
mod konsole;
mod links;
#[cfg(target_os = "macos")]
mod mac_open;
mod marks;
mod menu;
mod mouse;
mod panel;
mod settings;
mod term;
mod titlebar;
mod view;

use std::{path::PathBuf, process::ExitCode, rc::Rc, time::Duration};

use gpui::{
    App, AppContext, Bounds, Focusable, TitlebarOptions, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, px, size,
};

use crate::{
    config::Config,
    settings::Shared,
    term::{Launch, Spawned, Terminal},
    view::TerminalView,
};

/// Tên hiện ra (menu ứng dụng qua tre-term.desktop, tiêu đề cửa sổ khi chương trình chưa đặt tên, thông
/// báo). Mã app, lớp cửa sổ, tên chương trình, tên biểu tượng vẫn là `tre-term`.
pub const DISPLAY_NAME: &str = "Tre Term";

/// Đủ để một thông báo vừa gửi ra khỏi tiến trình (đo được 1–3 ms). GPUI chờ việc lúc thoát nhiều nhất 200 ms.
const NOTICE_TIME: Duration = Duration::from_millis(150);

const USAGE: &str = "Cách dùng: tre-term [-d|--working-directory THƯ_MỤC] [-T|--title TÊN] [-e|--command LỆNH [THAM_SỐ...]]

Mở terminal chạy shell của bạn (hoặc LỆNH). Font, cỡ chữ và màu lấy từ profile Konsole mặc định hay
~/.config/zed/settings.json, đổi được trong bảng Settings (Ctrl+,), lưu ở ~/.config/tre-term/settings.json.

Phím tắt: Ctrl+Shift+C/V chép/dán, Ctrl+Shift+A chọn hết, Ctrl+Shift+F tìm, Ctrl+Shift+L xoá màn hình,
Shift+PgUp/PgDn/Home/End cuộn, Ctrl+=/−/0 hay Ctrl+lăn chuột cỡ chữ, Ctrl+Shift+N cửa sổ mới,
Ctrl+Shift+W đóng, Ctrl+, thiết lập, chuột phải mở menu.";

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
            // Tên cửa sổ, như `xterm -T` (Debian đòi ở mọi x-terminal-emulator); chương trình chạy trong
            // terminal vẫn đổi được tên bằng mã điều khiển.
            "-T" | "--title" => {
                launch.title = Some(args.next().ok_or("thiếu tên cửa sổ sau -T")?);
            }
            other => {
                if let Some(dir) = other
                    .strip_prefix("--working-directory=")
                    .or_else(|| other.strip_prefix("--workdir="))
                {
                    launch.working_directory = Some(dir.into());
                } else if let Some(title) = other.strip_prefix("--title=") {
                    launch.title = Some(title.into());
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
    let title = launch.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| DISPLAY_NAME.into());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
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

#[cfg(target_os = "macos")]
gpui::actions!(tre_term, [Quit]);

/// macOS: thanh menu của app (Quit, Cmd+Q). Không có menu thì Cmd+Q không làm gì.
#[cfg(target_os = "macos")]
fn mac_menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([gpui::KeyBinding::new("cmd-q", Quit, None)]);
    cx.set_menus([gpui::Menu { name: "Tre Term".into(), items: vec![gpui::MenuItem::action("Quit Tre Term", Quit)], disabled: false }]);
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

/// Tệp font của gói, đặt lúc dựng bằng biến `TRE_TERM_FONT_PATHS` (đường dẫn cách nhau bằng `:`, mỗi cái
/// là một tệp hay một thư mục): gói Arch kê các tệp của gói ttf-roboto-mono-nerd, gói Debian thư mục
/// /usr/share/fonts/truetype/tre-term (RobotoMono Nerd Font đóng kèm). Các tệp đó đứng trước mọi font
/// khác khi chọn theo họ, nên bản cùng tên người dùng tự cài (~/.local/share/fonts) hay của gói khác
/// không thay được chúng: chữ vẽ ra như nhau trên mọi máy (cùng tệp font).
fn prefer_bundled_fonts() {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(list) = option_env!("TRE_TERM_FONT_PATHS") {
        fontdb::prefer_font_paths(list);
    }
}

fn main() -> ExitCode {
    gpu_hint::apply();
    prefer_bundled_fonts();
    init_log();
    let launch = match parse_args(std::env::args().skip(1)) {
        Ok(Some(launch)) => launch,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tre-term: {e}");
            return ExitCode::from(2);
        }
    };
    let shared = Shared::load();

    let app = gpui_platform::application();
    // macOS: thư mục / script Finder giao cho tre-term. Khi chính việc đó khởi động app, Cocoa gửi URL
    // trước khi app chạy xong khởi động (trước closure của `run`), nên cửa sổ đầu tiên là cửa sổ của URL.
    #[cfg(target_os = "macos")]
    let mut opened = {
        let (tx, rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
        app.on_open_urls(move |urls| {
            tx.unbounded_send(urls).ok();
        });
        rx
    };
    app.run(move |cx: &mut App| {
        view::bind_keys(cx);
        input::bind_keys(cx);
        // Tên hiện trên thông báo (chuông, lệnh chạy xong).
        cx.set_app_identity("tre-term", DISPLAY_NAME);
        // Bấm vào thông báo: đưa cửa sổ gửi nó ra trước.
        cx.on_system_notification_response(|response, cx| {
            let Some(id) = view::window_of_tag(&response.tag) else { return };
            if let Some(window) = cx.windows().into_iter().find(|w| w.window_id().as_u64() == id) {
                window.update(cx, |_, window, _| window.activate_window()).ok();
            }
        });
        #[cfg(target_os = "macos")]
        mac_menu(cx);
        let config = shared.config.clone();
        cx.set_global(shared);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        // GPUI gửi thông báo ở một luồng riêng. `cargo build; exit` vừa báo xong là thoát, nên chờ nó gửi đã.
        cx.on_app_quit(|cx| cx.background_executor().timer(NOTICE_TIME)).detach();
        #[cfg(target_os = "macos")]
        {
            let mut first = Vec::new();
            while let Ok(urls) = opened.try_recv() {
                first.extend(urls);
            }
            let launches: Vec<Launch> = first.iter().filter_map(|url| mac_open::launch_for_url(url)).collect();
            if launches.is_empty() {
                open_window(config, &launch, cx);
            }
            for launch in &launches {
                open_window(cx.global::<Shared>().config.clone(), launch, cx);
            }
            // Lúc app đang chạy: mỗi URL một cửa sổ mới, theo thiết lập hiện tại.
            cx.spawn(async move |cx| {
                use futures::StreamExt as _;
                while let Some(urls) = opened.next().await {
                    cx.update(|cx| {
                        for launch in urls.iter().filter_map(|url| mac_open::launch_for_url(url)) {
                            open_window(cx.global::<Shared>().config.clone(), &launch, cx);
                        }
                    });
                }
            })
            .detach();
        }
        #[cfg(not(target_os = "macos"))]
        open_window(config, &launch, cx);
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
    fn title_flag_like_xterm() {
        // Như Debian gọi x-terminal-emulator: -T trước -e; -T sau -e là tham số của lệnh.
        let launch = args(&["-T", "Cập nhật", "-e", "sh", "-c", "apt list -T"]).unwrap().unwrap();
        assert_eq!(launch.title.as_deref(), Some("Cập nhật"));
        assert_eq!(launch.command, Some(("sh".to_string(), vec!["-c".to_string(), "apt list -T".to_string()])));
        assert_eq!(args(&["--title=htop"]).unwrap().unwrap().title.as_deref(), Some("htop"));
        assert!(args(&["-T"]).is_err());
        assert_eq!(args(&[]).unwrap().unwrap().title, None);
    }

    #[test]
    fn unknown_flags_are_errors() {
        assert!(args(&["--bogus"]).is_err());
        assert!(args(&["-e"]).is_err());
        assert!(args(&["--workdir=/tmp"]).unwrap().unwrap().working_directory == Some("/tmp".into()));
    }
}
