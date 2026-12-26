# tre-term

Terminal của [TRE](https://github.com/PrimarchDatNT/tre-de) (`Super+Enter` mở nó), tên hiện trong menu
ứng dụng là **Tre Term** (chương trình, mã app, tệp .desktop và biểu tượng vẫn là `tre-term`): lõi
alacritty_terminal và bộ giao diện GPUI đúng bản Zed 1.31 dùng, phần vẽ chép theo terminal của Zed
(gom các ô cùng kiểu chữ rồi dàn chữ với bề rộng ô cố định, ký tự khối vẽ bằng hình chữ nhật cho
liền, vùng chọn bo góc, con trỏ như editor của Zed, chừa một ô bên trái), nên chữ ra giống terminal
trong Zed. Chạy được ở mọi phiên Wayland hay X11, không chỉ TRE; có gói cho Arch/CachyOS, Debian 13 (.deb)
và bản cài cho macOS.

Font, cỡ chữ, độ đậm, giãn dòng và màu đọc từ `~/.config/zed/settings.json`: phần `terminal`, và
`theme` theo sáng/tối của hệ thống như Zed (theme tìm trong `~/.config/zed/themes`, extension của Zed,
rồi One Dark / One Light / Frog Green dựng sẵn). Không có Zed thì RobotoMono Nerd Font Medium
15.33 px, màu Frog Green. Trên Linux, RobotoMono Nerd Font đi theo gói (Arch: `ttf-roboto-mono-nerd`,
Debian: đóng kèm) và đứng trước mọi bản cùng tên khác trong máy. Thiết lập chữ của distro hay desktop
(fontconfig, GNOME, XFCE) không đổi được cách vẽ chữ, nên chữ ra y như nhau từng điểm ảnh trên Arch và
Debian (`tests/render.rs`, xem dưới).

Có Konsole với profile mặc định (`DefaultProfile` trong `~/.config/konsolerc`) thì font, cỡ chữ (điểm ×
96/72), độ đậm, bảng màu (`ColorScheme`: 16 màu, màu mờ cho chữ mờ, màu chữ, màu nền), chiều cao dòng
(theo chính font, cộng `LineSpacing`) và lề trái (`TerminalMargin`) lấy từ profile đó, thay cho Zed, để
terminal trông như Konsole. Bảng màu Konsole chỉ có một nên không đổi theo sáng/tối của hệ thống; con
trỏ màu chữ, vùng chọn màu chữ đục 24%. Các thiết lập khác (cuộn, shell, nhấp nháy…) vẫn theo Zed.

Bảng Settings (`Ctrl+,` hay chuột phải → Settings…) đè lên các thứ trên: font (danh sách font đơn cách
của fontconfig), cỡ chữ (pt như Konsole), độ đậm, giãn dòng, bảng màu (file `.colorscheme` của Konsole
và theme Zed, có ô mẫu màu), kiểu và nhấp nháy con trỏ, số dòng giữ lại khi cuộn, tự chép khi chọn,
chuông và thông báo. Bảng nổi bên phải cửa sổ nên terminal vẫn thấy; bấm là áp ngay cho mọi cửa sổ và
ghi vào `~/.config/tre-term/settings.json`. File chỉ ghi những gì đã đổi (phần còn lại vẫn theo Konsole /
Zed), "Reset all" xoá file.

## Dùng

- Chép / dán: `Ctrl+Shift+C` / `Ctrl+Shift+V` (hay `Ctrl+Insert` / `Shift+Insert`). Kéo chuột để chọn
  (bấm đúp: một từ, bấm ba: cả dòng), chữ chọn vào clipboard chính, bấm nút giữa để dán. Ảnh trong
  clipboard: `Ctrl+Shift+V` chuyển `Ctrl+V` cho app (như Zed). File đã chép trong trình quản lý file
  (chữ chỉ gồm URI `file://`, hay từ hai đường dẫn có thật trở lên, hay một đường dẫn cần nháy) dán
  thành đường dẫn có nháy, cách nhau bởi dấu cách; trong vim, less… (màn hình phụ) thì dán nguyên chữ.
- Thả file vào cửa sổ (kéo từ trình quản lý file): gõ đường dẫn của chúng như khi dán, nháy đơn khi
  cần (`'Tải về/ảnh 1.png'`). Đang kéo qua thì terminal tô xanh nhạt.
- Tìm: `Ctrl+Shift+F` mở thanh tìm kiếm ở góc trên bên phải (chữ đang chọn trên một dòng thành chữ cần
  tìm). Tìm cả phần đã cuộn qua, từ dưới lên; chữ thường hết thì không phân biệt hoa thường. Mọi chỗ
  khớp trên màn hình tô vàng nhạt, chỗ đang đứng vàng đậm (nó cũng là vùng chọn nên `Ctrl+Shift+C` chép
  được). `Enter` / `↑` / `F3` lên chỗ cũ hơn, `Shift+Enter` / `↓` / `Shift+F3` xuống, `Esc` đóng. Nút
  `.*` coi chữ là biểu thức chính quy (của alacritty: ô trống cuối dòng là dấu cách, nên `$` cần ` *$`;
  không có `\b`). Bên phải ô là "3/27" (đếm từ trên xuống, tới 1000 thì thôi), "No results",
  "Invalid regex".
- Chuông (BEL): cửa sổ đang xem thì nháy sáng 120 ms; cửa sổ ở nền (tab khác, desktop khác) thì gửi
  thông báo của hệ thống (mỗi cửa sổ nhiều nhất một lần mỗi 5 giây).
- Lệnh chạy xong: lệnh chạy ở tiền cảnh từ 10 giây trở lên (đổi được: 5 s, 30 s, 1 phút) xong khi cửa
  sổ đang ở nền thì có thông báo tên lệnh và thời gian chạy. Biết lệnh đang chạy bằng nhóm tiến trình ở
  tiền cảnh của PTY (`tcgetpgrp`, như Konsole), nên không cần cài gì thêm vào shell. Cả dòng lệnh tính là một
  lần chạy, kể cả vòng lặp: xong là khi shell về dấu nhắc, không phải lúc nó lấy lại tiền cảnh giữa hai lệnh
  (bash, zsh: tắt ICANON để tự đọc phím; shell không làm vậy như dash, hay `make; read` đang chờ gõ: đứng yên
  2 giây, nên thông báo tới trễ chừng đó). Ở bash, zsh thì vòng lặp có `read -n1` chờ phím cũng tắt ICANON nên có
  thể bị coi là xong giữa chừng, và lệnh không in gì chạy sau khi shell đã đứng yên quá 2 giây (`read -t 5; sleep
  30`) thì có thể không được báo. Shell có phát dấu OSC 133 kèm dòng lệnh (`133;C;cmdline_url=…`) và mã thoát (`133;D;mã`), như fish từ bản 4, thì thông báo
  ghi cả dòng lệnh đã gõ và "Succeeded" hay "Failed (exit code 101)", mã là của cả dòng (`a; b` lấy mã của
  `b`). Shell khác, hay khi không chắc mã là của lệnh nào (vừa thoát một shell lồng bên trong hay ssh, lệnh
  mới dừng bằng `Ctrl+Z` hay còn để lại tiến trình chạy nền…), thì chỉ ghi "Finished" kèm tên tiến trình, hay
  "Command" khi không có tên riêng để ghi (`echo x | lệnh`, `(a; b)`; trên macOS thì `(a; b)` ghi tên shell). Bấm
  vào thông báo thì cửa sổ đó được đưa ra trước.
- `Ctrl+Shift+A` chọn hết, `Ctrl+Shift+L` xoá phần đã cuộn qua, `Shift+PgUp` / `PgDn` / `Home` /
  `End` / `↑` / `↓` cuộn, `Ctrl+Shift+N` cửa sổ mới (cùng tiến trình, mở ở thư mục shell đang đứng),
  `Ctrl+Shift+W` đóng.
- Cỡ chữ: `Ctrl`+lăn chuột (mỗi nấc 1 px; vuốt bàn di cũng được), `Ctrl+=` / `Ctrl+-`, `Ctrl+0` về cỡ
  trong thiết lập. Mỗi cửa sổ một cỡ, không lưu lại.
- Chuột phải: menu Copy / Paste / Select All / Find…, Open Link / Copy Link (khi bấm lên link), Clear,
  Zoom (`−` / `+`, bấm số phần trăm để về cỡ gốc; bấm không đóng menu), Open Folder (mở thư mục shell
  đang đứng bằng trình quản lý file), New Window, Close Window, Settings…. Chưa chọn gì thì chuột phải chọn luôn từ
  dưới con trỏ để Copy chép được nó (như Zed). Menu dùng được bằng phím: `↑` / `↓`, `Enter`, `←` / `→`
  ở dòng Zoom, `Esc` đóng. App nhận chuột (htop, vim `mouse=a`…) thì chuột phải vào app, `Shift`+chuột
  phải mới ra menu.
- Bấm vào link OSC 8 (như `ls --hyperlink`) hay `Ctrl`+bấm vào chữ trông như URL để mở. `Ctrl`+bấm vào đường
  dẫn tới một file có thật (tuyệt đối, `~/…`, hay tính từ thư mục shell đang đứng) thì mở nó bằng Zed
  (`zeditor` / `zed`) ở đúng dòng và cột: `src/a.rs:12:5`, `File "a.py", line 12`, trong ngoặc hay nháy đều
  được. Không có Zed thì mở bằng app mặc định. Link bị xuống hàng ở mép cửa sổ vẫn nhận đủ. Copy Link trong
  menu chép đường dẫn tuyệt đối kèm dòng và cột.
- Bộ gõ (IME): chữ đang gõ dở hiện ở chỗ con trỏ, trừ ô mật khẩu thì không vẽ ra. Nhận ra ô mật khẩu nhờ PTY
  tắt ECHO mà vẫn đọc theo dòng, như `sudo`, `ssh` lúc hỏi mật khẩu, `read -s` của bash. Chỉ biết được chương
  trình chạy ở máy này, nên chữ bộ gõ vẫn hiện khi gõ mật khẩu:
  - bên trong một phiên ssh (`sudo` ở máy kia): PTY ở đây không đổi gì;
  - cho `sudo` có `pwfeedback` hay `read -s` của fish: chúng tự đọc từng phím như một trình soạn thảo.
- `tre-term -e lệnh tham-số…` chạy lệnh thay cho shell, `-d thư-mục` chọn thư mục bắt đầu (mặc định
  thư mục hiện tại, hay thư mục nhà nếu đang ở `/`), `-T tên` đặt tên cửa sổ khi chương trình chưa đặt
  (như xterm; Debian đòi `-e` và `-T` ở mọi `x-terminal-emulator`). `RUST_LOG=info tre-term` in log của
  GPUI (GPU nào được chọn…).
- Compositor không vẽ khung cửa sổ (GNOME: mutter không có xdg-decoration) thì tre-term tự vẽ thanh tiêu
  đề: tên cửa sổ, các nút theo `button-layout` của GNOME (mặc định chỉ nút đóng), kéo để di chuyển,
  nhấp đúp để phóng to, chuột phải mở menu cửa sổ, đổi cỡ ở mép. TRE, KWin, sway tự vẽ khung như trước.
- Chưa có: tab, chia đôi, chế độ vi, ảnh trong terminal (sixel / kitty), chỉnh tương phản tự động
  (`minimum_contrast`).

Trên lapHP (HD 3000, không có Vulkan) GPUI vẽ bằng OpenGL qua GPU. Để yên không tốn CPU; bộ nhớ
khoảng 190 MB, phần lớn là thư viện Mesa dùng chung (alacritty cùng máy khoảng 160 MB).

## Cấu trúc

```
src/
  main.rs     Tham số dòng lệnh, mở cửa sổ (app_id tre-term), log theo RUST_LOG.
  config.rs   Đọc thiết lập và theme của Zed, bảng màu terminal; theme dựng sẵn ở themes/builtin.json.
  konsole.rs  Đọc profile mặc định của Konsole: font, bảng màu, chiều cao dòng, lề; liệt kê .colorscheme.
  settings.rs Thiết lập riêng (~/.config/tre-term/settings.json) đè lên Konsole / Zed, dùng chung mọi cửa sổ.
  term.rs     PTY, lưới chữ, chọn, cuộn, chuột, link, tìm kiếm, lệnh ở tiền cảnh, dán đường dẫn,
              thư mục shell đang đứng (alacritty_terminal).
  marks.rs    Dấu OSC 133 của shell: dòng lệnh vừa xong và mã thoát, đọc từ PTY được bọc lại.
  links.rs    Link dưới con trỏ: URL, đường dẫn file kèm dòng và cột, nối các hàng bị xuống dòng; mở bằng Zed.
  menu.rs     Menu chuột phải: các mục, mục nào bấm được, chọn bằng phím (phần vẽ ở view.rs).
  input.rs    Ô nhập một dòng (thanh tìm kiếm), theo examples/input.rs của GPUI.
  panel.rs    Bảng Settings.
  keys.rs     Mã phím gửi vào PTY (chép nguyên từ Zed).
  mouse.rs    Mã chuột gửi vào PTY (SGR / kiểu cũ), đổi toạ độ điểm ảnh ra ô.
  element.rs  Vẽ: dàn chữ theo lô, nền gộp vùng, ký tự khối, vùng chọn, con trỏ, IME.
  view.rs     Phím tắt, nhấp nháy con trỏ, cỡ chữ, menu chuột phải, thanh tìm kiếm, chuông, thông báo,
              thả file, sáng/tối, tiêu đề cửa sổ.
  gpu_hint.rs Nhớ máy không dùng được Vulkan (GPUI phải chạy OpenGL) để lần mở sau khỏi dò Vulkan.
  titlebar.rs Thanh tiêu đề và mép đổi cỡ tự vẽ khi compositor không vẽ khung (GNOME).
packaging/    File .desktop, PKGBUILD cho Arch/CachyOS, debian/ (gói .deb, trang man), macos/install.sh,
              install-tree.sh (danh sách file chung của gói Arch và Debian), icon (icons/: các cỡ trong
              hicolor và bản 1024 px).
vendor/fontdb fontdb 0.23 (cosmic-text dùng) sửa một chỗ, xem dưới.
vendor/cosmic-text cosmic-text 0.19 (GPUI dùng) sửa một chỗ, xem dưới.
vendor/swash  swash 0.2.10 (GPUI dùng để tô glyph) sửa một chỗ, xem dưới.
tools/        remote-build.sh: dựng gói trên máy khác trong mạng rồi cài lên máy thử. app-icon.py: vẽ
              icon (ô xanh lá, tấm card cửa sổ terminal, badge >_) bằng SVG + rsvg-convert, ghi vào packaging/icons.
```

GPUI, gpui_platform và alacritty_terminal ghim đúng commit Zed 1.31 dùng; `[patch.crates-io]` trong
`Cargo.toml` là các bản vá Zed áp cho async-process, async-task, calloop, khronos-egl. Đổi bản Zed thì
đổi cả hai `rev` và các patch theo `Cargo.toml` của Zed ở bản đó.

Patch thứ năm là `vendor/fontdb`: fontdb gốc lúc khởi động mở hết mọi file font trong máy để đọc tên,
độ đậm, kiểu chữ. Trên ổ cứng cơ với hơn nghìn font, lần mở đầu tiên sau khi bật máy mất cả nửa phút và
đọc gần 800 MB. Bản sửa (`src/fc_list.rs`) lấy danh sách đó từ cache của fontconfig qua `fc-list` (vài
chục ms, kể cả khi cache lạnh chỉ khoảng 2 giây); không có `fc-list` thì quét như cũ. File font chỉ được
mở khi thật sự vẽ chữ bằng nó. Khác fontdb ở vài chỗ nhỏ, ghi trong file đó. Gói dựng với
`TRE_TERM_FONT_PATHS` kê các tệp font của gói (Arch: các tệp của ttf-roboto-mono-nerd, lấy bằng
`pacman -Qlq` lúc dựng; Debian: thư mục RobotoMono Nerd Font đóng kèm): `prefer_font_paths` đưa các tệp đó
lên trước, nên bản cùng tên khác (người dùng tự cài, gói khác) không thay được chúng.
`tests/render.rs` vẽ chữ theo đúng đường của GPUI trên CPU và in mã băm từng ảnh, để so từng điểm ảnh giữa
hai máy (`TRE_TERM_RENDER_OUT=THƯ_MỤC` ghi thêm ảnh).

Patch thứ sáu là `vendor/cosmic-text` (chỉ giữ `src/` và giấy phép): mỗi lần chọn font cho một kiểu chữ
mới (`FontSystem::get_font_matches`), cosmic-text mở mọi face có độ đậm khác độ đậm cần, tức gần như mọi
file font trong máy, chỉ để xem font đó có trục độ đậm (`wght`) chứa độ đậm cần không. Lần mở đầu sau khi
bật máy, trên ổ cứng quay việc này đọc ~750 MB, mất ~33 giây trước khi cửa sổ hiện. fontdb vá ghi sẵn
khoảng độ đậm của trục đó từ `fc-list` (dòng font biến thiên của fontconfig), `FontMatchKey::new` dùng nó
(`Database::weight_axis`); face không lấy từ fontconfig thì vẫn đọc file như cũ.

Cũng trong `vendor/cosmic-text`, chỗ chọn font dự phòng (`src/font/fallback/`): cosmic-text gốc chỉ nhận
font dự phòng có đúng độ đậm đang dùng, mà DejaVu Sans Mono, Noto Sans Symbols… không có bản Medium (500),
nên ký tự font chính thiếu (✔ của prompt tide…) rơi xuống vòng cuối, nơi font emoji xếp đầu, và thành emoji
xám không theo màu chữ. Bản vá lấy bản gần độ đậm nhất của font dự phòng, và xếp font đơn cách lên đầu danh
sách (ký tự vừa một ô, như fontconfig chọn cho Konsole), rồi emoji màu, ký hiệu, font thường.

`vendor/swash` (`src/scale/hinting_cache.rs`): swash gốc chọn bộ chạy lệnh nắn nét TrueType cho mọi font có
bảng `prep`, kể cả font chỉ có `prep` 7 byte của `gftools fix-unhinted` (RobotoMono Nerd Font, Google Sans),
nên chữ ra như không nắn nét. Bản vá dùng bộ tự nắn nét của skrifa, chỉ theo chiều dọc như `hintslight`
(0.6.0). Font "tricky" cần chính lệnh của nó mới vẽ đúng (MingLiU, DFKai-SB…) giữ cách của swash gốc, và
mỗi font chỉ tính một lần (0.6.1).

## Dựng

Linux: rust, pkgconf, libxcb, libxkbcommon(-x11), wayland, fontconfig, freetype2.

```sh
cargo build --release          # lần đầu khoảng 3 phút
cargo test
cd packaging/arch && makepkg -si
tools/remote-build.sh MÁY_DỰNG [MÁY_CÀI]   # dựng trên MÁY_DỰNG, gói về dist/, cài lên MÁY_CÀI
packaging/debian/build-deb.sh [--check]    # gói .deb cho Debian 13, dựng trong podman
```

Gói Debian cài bằng `sudo apt install ./tre-term_0.7.6-1_amd64.deb`. Gói đăng ký tre-term làm
`x-terminal-emulator` với ưu tiên 20, dưới GNOME Terminal và Console (40), nên terminal mặc định của GNOME
không đổi; chọn tre-term bằng `sudo update-alternatives --config x-terminal-emulator`. Chi tiết:
[packaging/debian/README.md](packaging/debian/README.md). Cả hai gói chép file bằng `packaging/install-tree.sh`.

macOS: rust và Xcode (không cần bộ Metal của Xcode: GPUI biên dịch shader lúc chạy).
`packaging/macos/install.sh` dựng bản release và cài **Tre Term.app** vào /Applications (Spotlight,
Launchpad, Dock), cùng `~/.local/bin/tre-term`; thêm `--default` để làm terminal mặc định (file
`.command` / `.tool` và file chạy được mở bằng Tre Term, thay Terminal.app hay Ghostty). Trên macOS:

- Mở thư mục bằng Tre Term (Open With, kéo thả lên icon ở Dock, `open -a "Tre Term" THƯ_MỤC`): cửa sổ mới
  đứng ở đó. Mở script hay file chạy được: chạy trong shell đăng nhập ở thư mục của nó, xong để lại shell.

- Phím Cmd như Terminal.app: Cmd+C / V chép / dán, Cmd+A chọn hết, Cmd+K xoá màn hình, Cmd+F tìm
  (Cmd+G / Cmd+Shift+G chỗ tiếp), Cmd+= / − / 0 cỡ chữ, Cmd+N / W cửa sổ mới / đóng, Cmd+, thiết lập,
  Cmd+Q thoát. Ctrl+… vẫn đi vào chương trình trong terminal; các phím Ctrl+Shift+… của Linux vẫn dùng được.
- Option là Alt như trên Linux (Option+C gửi Alt+C cho fzf, Option+B/F nhảy từ…), không gõ ra "ç". Tắt ở
  Settings → Keyboard, hay `"option_as_meta": false` (cũng đọc `terminal.option_as_meta` của Zed).
- Shell là shell của người dùng chạy như shell đăng nhập (`zsh -l`, đọc .zprofile như Terminal.app), LANG
  đặt UTF-8 khi app mở từ Finder không có. Thư mục shell đang đứng và tên lệnh đang chạy đọc bằng libproc.
- Không có vùng chọn chính: bấm nút giữa không dán. Không có profile Konsole thì theo Zed
  (`~/.config/zed/settings.json`), danh sách font trong Settings cần `fc-list` (Homebrew fontconfig).

## Giấy phép

GPL-3.0-or-later (`LICENSE`), vì phần vẽ, phím, chuột và cách nhận link chép theo terminal của Zed. `src/input.rs` phỏng
theo `examples/input.rs` của GPUI (Apache-2.0, dùng được trong GPL-3.0). Màu theme One Dark /
One Light dựng sẵn theo giấy phép MIT (`themes/LICENSE-themes`). `vendor/fontdb` giữ giấy phép MIT của
fontdb (`vendor/fontdb/LICENSE`), `vendor/cosmic-text` giấy phép MIT hoặc Apache-2.0 của cosmic-text
(`vendor/cosmic-text/LICENSE-MIT`, `LICENSE-APACHE`), `vendor/swash` giấy phép MIT hoặc Apache-2.0 của
swash (`vendor/swash/LICENSE-MIT`, `LICENSE-APACHE`).
