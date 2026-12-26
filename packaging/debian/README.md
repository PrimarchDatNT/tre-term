# Cài tre-term lên Debian 13 (trixie)

[← README](../../README.md)

Gói `.deb` cho Debian 13 amd64, dựng trong container podman từ cùng mã nguồn và cùng danh sách file với gói
Arch (`packaging/install-tree.sh`). Chạy được trong GNOME, trong phiên TRE (gói `tre-desktop`) và mọi phiên
Wayland hay X11 khác.

## Dựng gói

Trên một máy Linux có `podman` (không cần root, không cài gì lên máy):

```sh
git clone https://github.com/PrimarchDatNT/tre-term.git
cd tre-term
packaging/debian/build-deb.sh            # thêm --check để chạy cả test
```

Gói ra ở `~/inbox/tre-debian/tre-term_<phiên bản>-1_amd64.deb` (đổi bằng `--out DIR`), kèm kết quả
`lintian`. Lần đầu tải image Debian, Rust (ghim bản trong `packaging/debian/Containerfile`), font và các
crate; bộ đệm nằm ở `~/.cache/tre-debian/tre-term/`, lần sau nhanh hơn.

`--check` chạy test như `check()` của PKGBUILD, với fontconfig chỉ thấy đúng các tệp font đóng vào gói,
cộng test vẽ chữ (`tests/render.rs`): ảnh và mã băm ở `~/.cache/tre-debian/tre-term/build/render-debian/`,
so được với lần chạy trên Arch (`TRE_TERM_RENDER_OUT=THƯ_MỤC cargo test --test render`).

## Cài

```sh
sudo apt install ./tre-term_*_amd64.deb
```

Máy cài GNOME (task-gnome-desktop) đã có mọi gói tre-term cần, kể cả Vulkan (`libvulkan1`,
`mesa-vulkan-drivers`): apt chỉ cài chính tre-term (tải 8,7 MB, cài 38 MB, trong đó 10 MB là font). Không
kéo theo Qt hay KDE. Trên một Debian không có desktop, apt kéo thêm Mesa, Wayland, fontconfig (khoảng
67 MB tải về).

## Gỡ

```sh
sudo apt purge tre-term
```

## Khác với gói Arch

- **Font:** Debian không có gói RobotoMono Nerd Font, nên gói đóng kèm bốn kiểu tre-term dùng (Medium,
  Bold và hai bản nghiêng; bản phát hành nerd-fonts v3.5.1, từng byte như gói `ttf-roboto-mono-nerd` của
  Arch) ở `/usr/share/fonts/truetype/tre-term/`. Không trùng tệp nào với `tre-desktop` (gói đó đóng bản
  *Propo* ở `/usr/share/fonts/truetype/tre/`), cài chung được. tre-term dựng với `TRE_TERM_FONT_PATHS` trỏ
  tới thư mục này nên luôn chọn các tệp đó trước mọi font cùng tên khác (bản người dùng tự cài, bản của
  gói khác): chữ vẽ ra y như trên Arch, từng điểm ảnh (`tests/render.rs`).
- **Thiết lập chữ của máy không đổi được chữ:** GPUI không đọc thiết lập chữ của fontconfig (`/etc/fonts`:
  khử răng cưa, nắn nét, subpixel), của GNOME (gsettings) hay XFCE: luôn nắn nét dọc (`vendor/swash`),
  khử răng cưa theo điểm ảnh con khi GPU trộn được hai nguồn màu (Vulkan, phần lớn driver OpenGL), không
  thì xám; gamma 1.8 và độ tương phản cố định trong GPUI (chỉ đổi bằng biến `ZED_FONTS_*` nếu tự đặt).
  Thứ tự điểm ảnh con (RGB / BGR) theo màn hình (`wl_output` của Wayland, `Xft.rgba` trên X11).
- **Khung cửa sổ trên GNOME:** mutter không vẽ khung cho cửa sổ Wayland, nên tre-term tự vẽ thanh tiêu đề
  (`src/titlebar.rs`): tên cửa sổ, nút theo `button-layout` của GNOME (mặc định chỉ nút đóng), kéo để di
  chuyển, nhấp đúp để phóng to, đổi cỡ ở mép. Trong phiên TRE, KDE, sway thì như trên Arch.
- **x-terminal-emulator:** gói đăng ký `/usr/bin/tre-term` (ưu tiên 20, như Debian policy ghi), dưới
  GNOME Terminal và Console (40): cài tre-term không đổi terminal mặc định của GNOME. Chọn tre-term:
  `sudo update-alternatives --config x-terminal-emulator`. tre-term nhận `-e LỆNH THAM_SỐ…` (chạy thẳng,
  không qua shell) và `-T TÊN` như policy đòi. Phiên TRE mở tre-term trước mọi terminal khác (không cần
  đổi gì).
- **Vulkan / OpenGL:** GPUI thử Vulkan trước (`libvulkan1`, `mesa-vulkan-drivers` ở Recommends, máy GNOME
  có sẵn), không được thì vẽ bằng OpenGL (EGL, `libegl1` ở Depends). `RUST_LOG=info tre-term` in GPU và
  backend đã chọn.
- **Trang man:** `man tre-term` (gói Arch không có), cũng là `man x-terminal-emulator` khi tre-term được
  chọn.

## Đã thử (2026-12-26)

Máy ảo Debian 13 GNOME sạch (task-gnome-desktop, GPU ảo không có driver: Mesa vẽ bằng CPU), cài cùng
`tre-desktop`:

- GNOME: tre-term mở từ ô tìm kiếm hay `tre-term -T TÊN -e LỆNH`, có thanh tiêu đề tự vẽ (kéo, nhấp đúp
  phóng to / trả lại, kéo góc đổi cỡ, nút đóng); `x-terminal-emulator` vẫn là GNOME Terminal (ưu tiên 40,
  tre-term 20), `org.gnome.desktop.default-applications.terminal` trỏ tới nó. GNOME 48 không có phím
  Ctrl+Alt+T mở terminal. tre-term hiện tên **Tre Term** (trước 2026-12-26 là "Terminal", trùng tên
  GNOME Terminal trong ô tìm kiếm); gõ "terminal" vẫn ra (GenericName, Keywords).
- Phiên TRE: Super+Enter và Ctrl+Alt+T mở tre-term, khung do TRE vẽ như trên Arch.
- GPUI chọn Vulkan (lavapipe của `mesa-vulkan-drivers` trên máy ảo này; máy thật có GPU Intel / AMD thì
  driver Vulkan của GPU đó), trộn hai nguồn màu được nên chữ khử răng cưa theo điểm ảnh con. Chữ chỉ đọc
  bốn tệp trong `/usr/share/fonts/truetype/tre-term/` (`/proc/PID/maps`); emoji lấy từ Noto Color Emoji.
- Gõ chữ, chữ tiếng Việt có dấu, đậm / nghiêng, 16 màu hiện đúng.
