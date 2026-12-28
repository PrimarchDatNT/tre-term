#!/bin/bash
# Dựng gói .deb của tre-term cho Debian 13 (trixie) amd64, trong container podman (không cần root, không
# cài gì lên máy dựng).
#
#   packaging/debian/build-deb.sh [--check] [--out DIR] [--jobs N]
#
#   --check    chạy test như check() của PKGBUILD, cộng test vẽ chữ (tests/render.rs) với đúng các tệp
#              font đóng vào gói; ảnh, mã băm và bản chạy được của test ghi vào
#              ~/.cache/tre-debian/tre-term/build/render-debian/
#   --out DIR  nơi ghi gói (mặc định ~/inbox/tre-debian)
#   --jobs N   số job của cargo (mặc định: số CPU)
#
# Cách làm, giống PKGBUILD để hai gói không lệch nhau:
# - image: Containerfile cạnh script này (Debian trixie, thư viện -dev, Rust ghim bản bằng rustup);
# - phiên bản đọc từ packaging/arch/PKGBUILD; chép file bằng packaging/install-tree.sh (giấy phép gom
#   vào /usr/share/doc/tre-term/copyright);
# - font RobotoMono Nerd Font (Debian không có gói): bốn kiểu tre-term dùng, cùng bản phát hành với gói
#   ttf-roboto-mono-nerd của Arch (từng byte như nhau), ở /usr/share/fonts/truetype/tre-term; tre-term
#   dựng với TRE_TERM_FONT_PATHS trỏ tới đó nên chọn bản này trước mọi bản cùng tên khác;
# - Depends tính bằng dpkg-shlibdeps, thêm các thư viện GPUI nạp lúc chạy (dlopen); postinst đăng ký
#   x-terminal-emulator (ưu tiên 20, dưới GNOME Terminal / Console);
# - đóng gói bằng dpkg-deb --root-owner-group, rồi chạy lintian.
#
# Bộ đệm (registry của cargo, thư mục target, font tải về) ở ~/.cache/tre-debian/tre-term/: dựng lại nhanh.

set -euo pipefail

# Font RobotoMono Nerd Font: bản phát hành chính thức của nerd-fonts, cùng bản (và cùng sha256 tệp nén)
# với gói Debian của tre-desktop. Giấy phép Apache-2.0 (Roboto Mono), biểu tượng ghép vào theo giấy phép
# của từng bộ (README.md trong tệp nén). Họ font mặc định của tre-term là "RobotoMono Nerd Font" (bản
# không hậu tố Mono / Propo); bốn kiểu: chữ thường Medium (500), chữ đậm Bold, và hai bản nghiêng.
NERD_VERSION=3.5.1
NERD_URL="https://github.com/ryanoasis/nerd-fonts/releases/download/v$NERD_VERSION/RobotoMono.tar.xz"
NERD_SHA256=61f53438b240a00c87c92dc2c372db0bbb264473b36a8144ea62babf787f8383
NERD_FILES=(RobotoMonoNerdFont-Medium.ttf RobotoMonoNerdFont-MediumItalic.ttf RobotoMonoNerdFont-Bold.ttf
    RobotoMonoNerdFont-BoldItalic.ttf)

IMAGE=localhost/tre-term-debian-build:trixie
FONTDIR=usr/share/fonts/truetype/tre-term
DOCDIR=usr/share/doc/tre-term

host() {
    local here repo cache out check="" jobs
    here=$(cd "$(dirname "$0")" && pwd)
    repo=$(cd "$here/../.." && pwd)
    cache="${XDG_CACHE_HOME:-$HOME/.cache}/tre-debian/tre-term"
    out="$HOME/inbox/tre-debian"
    jobs=$(nproc)
    while [ $# -gt 0 ]; do
        case "$1" in
            --check) check=--check ;;
            --out) out=$2; shift ;;
            --jobs) jobs=$2; shift ;;
            -h | --help) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; return 0 ;;
            *) echo "build-deb.sh: không hiểu tham số: $1" >&2; return 2 ;;
        esac
        shift
    done
    mkdir -p "$cache/build" "$cache/cargo-registry" "$cache/cargo-git" "$out"
    out=$(cd "$out" && pwd)
    # Dựng image (podman nhớ từng lớp: Containerfile không đổi thì xong ngay).
    podman build -q -t "$IMAGE" -f "$here/Containerfile" "$here" >/dev/null
    # Trong container không có .git của worktree: tên người đóng gói, commit lấy ở đây.
    local maintainer commit name email
    # `git config` thoát 1 khi chưa đặt: không để `set -e` giết script mà không nói gì.
    name=$(git -C "$repo" config user.name) || name=TRE
    email=$(git -C "$repo" config user.email) || {
        email=tre@example.com
        echo "build-deb.sh: git chưa đặt user.email, người đóng gói ghi là <$email>" >&2
    }
    maintainer="$name <$email>"
    commit=$(git -C "$repo" rev-parse --short HEAD)
    if [ -n "$(git -C "$repo" status --porcelain --untracked-files=no)" ]; then
        commit="$commit (có thay đổi chưa commit)"
    fi
    exec podman run --rm --init \
        -v "$repo:/src:ro" \
        -v "$cache/build:/build" \
        -v "$cache/cargo-registry:/usr/local/cargo/registry" \
        -v "$cache/cargo-git:/usr/local/cargo/git" \
        -v "$out:/out" \
        -e CARGO_BUILD_JOBS="$jobs" \
        -e TRE_MAINTAINER="$maintainer" \
        -e TRE_COMMIT="$commit" \
        "$IMAGE" /src/packaging/debian/build-deb.sh --in-container $check
}

# Tải $1 về $2, kiểm sha256 $3; đã có đúng tệp thì thôi.
fetch() {
    local url=$1 file=$2 sum=$3
    if [ -f "$file" ] && echo "$sum  $file" | sha256sum -c --status -; then
        return 0
    fi
    curl -fsSL --retry 3 -o "$file.part" "$url"
    echo "$sum  $file.part" | sha256sum -c --quiet - || { echo "sai sha256: $url" >&2; return 1; }
    mv "$file.part" "$file"
}

# Viết một đoạn văn bản thành phần thân của trường control / copyright (mỗi dòng thụt một dấu cách,
# dòng trống thành " .").
indent() {
    sed -e 's/[[:space:]]*$//' -e 's/^$/./' -e 's/^/ /'
}

container() {
    local check=${1:-}
    local src=/build/src pkg=/build/pkgroot
    cd /src
    # Phiên bản: đọc từ PKGBUILD (bash thuần, chỉ có gán biến và hàm).
    local pkgver pkgrel
    eval "$(bash -c '. packaging/arch/PKGBUILD; declare -p pkgver pkgrel')"
    local cargo_version
    cargo_version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
    [ "$cargo_version" = "$pkgver" ] || { echo "PKGBUILD $pkgver khác Cargo.toml $cargo_version" >&2; return 1; }
    local version="$pkgver-$pkgrel" arch
    arch=$(dpkg --print-architecture)
    echo "== tre-term $version ($arch), rustc $(rustc --version | cut -d' ' -f2), commit ${TRE_COMMIT:-?}"

    # Font tải về, chỉ lấy các tệp gói dùng.
    mkdir -p "$src"
    fetch "$NERD_URL" "$src/RobotoMono-$NERD_VERSION.tar.xz" "$NERD_SHA256"
    rm -rf "$src/nerd"
    mkdir -p "$src/nerd"
    tar -xJf "$src/RobotoMono-$NERD_VERSION.tar.xz" -C "$src/nerd" LICENSE.txt README.md "${NERD_FILES[@]}"

    echo "== cargo build"
    export CARGO_TARGET_DIR="$src/target"
    # tre-term chọn font trong thư mục này trước mọi font cùng tên khác (main.rs: prefer_bundled_fonts).
    export TRE_TERM_FONT_PATHS="/$FONTDIR"
    cargo build --release --locked

    if [ "$check" = --check ]; then
        # fontconfig của container chỉ thấy các tệp font đóng vào gói (đặt ở đúng chỗ của gói), như máy
        # Debian sau khi cài: test font (tests/hinting.rs) và test vẽ chữ chạy với đúng các tệp đó.
        install -d "/$FONTDIR"
        cp "${NERD_FILES[@]/#/$src/nerd/}" "/$FONTDIR/"
        fc-cache -s >/dev/null
        echo "== cargo test (như check() của PKGBUILD)"
        cargo test --release --locked
        # fontdb sửa trong vendor/: test phần đọc kết quả fc-list.
        cargo test --release --locked -p fontdb@0.23.0 --lib
        # swash sửa trong vendor/: test chọn bộ nắn nét theo font và cache thông tin font.
        cargo test --release --locked -p swash@0.2.10 --lib
        local render=/build/render-debian
        echo "== vẽ chữ (tests/render.rs), ảnh ở ~/.cache/tre-debian/tre-term/build/render-debian"
        rm -rf "$render"
        # Giữ cả log: test hỏng thì in ra để thấy lý do.
        local log=/build/render-debian.log
        TRE_TERM_RENDER_OUT=$render cargo test --release --locked --test render -- --nocapture >"$log" 2>&1 || {
            local status=$?
            cat "$log" >&2
            return "$status"
        }
        grep -E '^render:|test result' "$log"
        # Bản chạy được của test vẽ chữ, để chạy lại trên máy Debian đã cài gói (test cài gói).
        local bin
        bin=$(cargo test --release --locked --no-run --test render 2>&1 | sed -n 's/.*Executable tests\/render.rs (\(.*\))$/\1/p')
        install -m755 "$bin" "$render/render-test"
        # `cargo test` dựng đè tre-term bằng bản có gpui/test-support (dev-dependencies): trả lại bản để đóng gói.
        cargo build --release --locked
    fi

    echo "== cây thư mục của gói"
    rm -rf "$pkg"
    mkdir -p "$pkg"
    SRCDIR="$src" LICENSEDIR="" packaging/install-tree.sh "$pkg"
    local f
    for f in "${NERD_FILES[@]}"; do
        install -Dm644 "$src/nerd/$f" "$pkg/$FONTDIR/$f"
    done
    # Trang man (Debian: x-terminal-emulator.1.gz trỏ tới đây; gói Arch không có).
    install -d "$pkg/usr/share/man/man1"
    gzip -9n <packaging/debian/tre-term.1 >"$pkg/usr/share/man/man1/tre-term.1.gz"
    chmod 644 "$pkg/usr/share/man/man1/tre-term.1.gz"
    # lintian: chỗ báo nhầm, giải thích trong tệp.
    install -Dm644 packaging/debian/lintian-overrides "$pkg/usr/share/lintian/overrides/tre-term"
    # Bỏ ký hiệu gỡ lỗi như dh_strip (Arch: options=(strip) của makepkg).
    strip --remove-section=.comment --remove-section=.note --strip-unneeded "$pkg/usr/bin/tre-term"
    write_doc "$pkg" "$version" "$src"

    # Depends: thư viện chung (dpkg-shlibdeps cần một debian/control giả để chạy ngoài gói nguồn).
    local shl=/build/shlibdeps shlibs
    rm -rf "$shl"
    mkdir -p "$shl/debian"
    printf 'Source: tre-term\n\nPackage: tre-term\nArchitecture: any\n' >"$shl/debian/control"
    shlibs=$(cd "$shl" && dpkg-shlibdeps -O "-e$pkg/usr/bin/tre-term" | sed -n 's/^shlibs:Depends=//p')
    [ -n "$shlibs" ] || { echo "dpkg-shlibdeps không ra gì" >&2; return 1; }

    write_control "$pkg" "$version" "$arch" "$shlibs"

    echo "== dpkg-deb"
    local deb="/out/tre-term_${version}_$arch.deb"
    dpkg-deb --root-owner-group -Zxz --build "$pkg" "$deb" >/dev/null
    ls -l "$deb"
    dpkg-deb --field "$deb" Depends Recommends Suggests Provides Installed-Size

    echo "== lintian"
    # lintian không chạy bằng root: dùng tài khoản nobody, đọc bản chép ra /tmp.
    cp "$deb" /tmp/
    local tags="/out/tre-term_${version}_$arch.lintian.txt"
    HOME=/tmp su nobody -s /bin/sh -c "lintian --info --display-info --tag-display-limit 0 /tmp/$(basename "$deb")" >"$tags" 2>&1 || true
    cat "$tags"
}

# /usr/share/doc/tre-term: copyright (mọi giấy phép, dạng máy đọc được), changelog.Debian.gz.
write_doc() {
    local pkg=$1 version=$2 src=$3
    local doc="$pkg/$DOCDIR"
    install -d "$doc"
    {
        cat <<EOF
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: tre-term
Source: https://github.com/PrimarchDatNT/tre-term

Files: *
Copyright: PrimarchDatNT
           Zed Industries, Inc. (terminal code adapted from Zed's terminal)
           2014 GitHub Inc. (One Dark / One Light terminal colors)
License: GPL-3+ and Expat
Comment: tre-term is GPL-3+. Its built-in themes take the One Dark and One
 Light terminal colors from Zed's assets/themes/one/one.json (Expat). The
 binary statically links Rust crates under their own licenses (mostly MIT
 and/or Apache-2.0): GPUI and its platform crates from Zed (Apache-2.0),
 alacritty_terminal (Apache-2.0), cosmic-text, fontdb and swash (MIT or
 Apache-2.0, patched copies in vendor/ of the source).

Files: $FONTDIR/*
Copyright: Google LLC (Roboto Mono)
           Ryan L McIntyre and Nerd Fonts contributors (patched glyphs)
License: Apache-2.0
Comment: Nerd Fonts release v$NERD_VERSION ($NERD_URL).
 The added icon glyphs keep the licenses of their icon sets, as listed in the README of the
 release, reproduced here:
 .
EOF
        indent <"$src/nerd/README.md"
        cat <<EOF

License: GPL-3+
 This program is free software: you can redistribute it and/or modify it under the terms of
 the GNU General Public License as published by the Free Software Foundation, either
 version 3 of the License, or (at your option) any later version.
 .
 On Debian systems, the complete text of the GNU General Public License version 3 can be
 found in "/usr/share/common-licenses/GPL-3".

License: Apache-2.0
 On Debian systems, the complete text of the Apache License version 2.0 can be found in
 "/usr/share/common-licenses/Apache-2.0".

License: Expat
 Copyright (c) 2014 GitHub Inc.
 .
EOF
        awk '/^Permission is hereby/ {p = 1} p {print} /^SOFTWARE\.$/ {if (p) exit}' themes/LICENSE-themes | indent
    } >"$doc/copyright"
    chmod 644 "$doc/copyright"
    {
        echo "tre-term ($version) unstable; urgency=medium"
        echo
        echo "  * Dựng từ tre-term, commit ${TRE_COMMIT:-?}."
        echo
        echo " -- ${TRE_MAINTAINER:-TRE}  $(date -R)"
    } | gzip -9n >"$doc/changelog.Debian.gz"
    chmod 644 "$doc/changelog.Debian.gz"
}

write_control() {
    local pkg=$1 version=$2 arch=$3 shlibs=$4
    local dir="$pkg/DEBIAN"
    install -d "$dir"
    # GPUI nạp lúc chạy (dlopen) nên dpkg-shlibdeps không thấy: Wayland (libwayland-client0, và
    # libwayland-egl1 cho đường OpenGL), EGL (libegl1, kéo theo driver Mesa); fontconfig cho fc-list
    # (danh sách font, vendor/fontdb) và danh sách font của bảng Settings.
    local depends="$shlibs, libwayland-client0, libwayland-egl1, libegl1, fontconfig"
    # Vulkan: GPUI thử trước OpenGL; không có thì vẽ bằng OpenGL (như optdepends của PKGBUILD). Máy cài
    # GNOME đã có cả hai gói.
    local recommends="libvulkan1, mesa-vulkan-drivers | vulkan-icd"
    local size
    size=$(du -sk --apparent-size --exclude=DEBIAN "$pkg" | cut -f1)
    cat >"$dir/control" <<EOF
Package: tre-term
Version: $version
Architecture: $arch
Maintainer: ${TRE_MAINTAINER:-TRE}
Installed-Size: $size
Depends: $depends
Recommends: $recommends
Provides: x-terminal-emulator
Section: x11
Priority: optional
Homepage: https://github.com/PrimarchDatNT/tre-term
Description: TRE terminal: alacritty_terminal core with Zed's GPUI renderer
 tre-term is the terminal of the TRE desktop. Its core is alacritty_terminal
 and its UI is GPUI, the UI framework of the Zed editor, with text drawn as
 in Zed's terminal (bundled RobotoMono Nerd Font, Frog Green colors). It
 follows the terminal font and colors of Zed or of the default Konsole
 profile when those exist, has a settings panel (Ctrl+,), search, clickable
 links and paths, and desktop notifications when a long command finishes.
EOF
    install -m755 packaging/debian/postinst packaging/debian/prerm "$dir/"
    (cd "$pkg" && find . -path ./DEBIAN -prune -o -type f -printf '%P\0' | LC_ALL=C sort -z | xargs -0 md5sum) >"$dir/md5sums"
    chmod 644 "$dir/control" "$dir/md5sums"
}

if [ "${1:-}" = --in-container ]; then
    shift
    container "$@"
else
    host "$@"
fi
