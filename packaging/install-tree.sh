#!/bin/sh
# Chép các file của tre-term vào cây thư mục của gói (DESTDIR), chung cho gói Arch (PKGBUILD) và gói
# Debian (debian/build-deb.sh), để hai gói không lệch nhau.
#
#   SRCDIR=… packaging/install-tree.sh DESTDIR
#
# Chạy từ gốc repo. Biến môi trường:
#   SRCDIR      thư mục dựng (bắt buộc), như $srcdir của makepkg: có target/release/tre-term
#   LICENSEDIR  nơi đặt giấy phép, mặc định usr/share/licenses/tre-term (Arch); rỗng thì không chép
#               (Debian gom giấy phép vào usr/share/doc/tre-term/copyright)

set -eu

[ $# -eq 1 ] || { echo "dùng: SRCDIR=… $0 DESTDIR" >&2; exit 2; }
pkgdir=$1
srcdir=${SRCDIR:?đặt SRCDIR là thư mục dựng}
licensedir=${LICENSEDIR-usr/share/licenses/tre-term}
[ -f packaging/install-tree.sh ] || { echo "$0: chạy từ gốc repo" >&2; exit 2; }

install -Dm755 "$srcdir/target/release/tre-term" "$pkgdir/usr/bin/tre-term"
install -Dm644 packaging/tre-term.desktop "$pkgdir/usr/share/applications/tre-term.desktop"
# icon (vẽ bằng tools/app-icon.py), mọi cỡ trong hicolor
for f in packaging/icons/hicolor/*/apps/tre-term.png; do
  install -Dm644 "$f" "$pkgdir/usr/share/icons/${f#packaging/icons/}"
done
install -Dm644 README.md "$pkgdir/usr/share/doc/tre-term/README.md"
if [ -n "$licensedir" ]; then
  install -Dm644 LICENSE "$pkgdir/$licensedir/LICENSE"
  install -Dm644 themes/LICENSE-themes "$pkgdir/$licensedir/LICENSE-themes"
fi
