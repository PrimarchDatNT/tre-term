"""Vẽ icon tre-term bằng code: ô xanh lá bóng như gạch men (có bề dày, cạnh vát, sáng từ trên xuống, bóng đổ
mềm), trên đó là cửa sổ terminal màu than có ba chấm và dấu nhắc ">_" xanh phát sáng. Cùng bộ với icon Claude
Sessions (ô gạch men xanh, lưới icon macOS: ô 824 px trong khung 1024).

    python3 tools/app-icon.py [THƯ_MỤC]      # cần opencv-python, numpy; mặc định packaging/icons

Ghi packaging/icons/hicolor/<cỡ>/apps/tre-term.png cho các cỡ PKGBUILD cài, và tre-term-1024.png (bản lớn).
Mọi hình là trường khoảng cách có dấu, vẽ ở 2x rồi thu nhỏ nên viền mịn.
"""
import os
import sys

import cv2
import numpy as np

S = 2  # vẽ ở 2x rồi thu nhỏ
SIZES = (16, 22, 24, 32, 48, 64, 128, 256, 512)
N = 1024 * S


def hexrgb(h):
    h = h.lstrip("#")
    return np.array([int(h[i:i + 2], 16) for i in (0, 2, 4)], np.float32) / 255


# lưới điểm ảnh, đơn vị là px của khung 1024
ys, xs = np.mgrid[0:N, 0:N].astype(np.float32) / S


def sd_round_rect(cx, cy, hw, hh, r):
    """khoảng cách có dấu tới hình chữ nhật bo góc (âm ở trong), đơn vị là px của khung 1024"""
    qx = np.abs(xs - cx) - (hw - r)
    qy = np.abs(ys - cy) - (hh - r)
    outside = np.hypot(np.maximum(qx, 0), np.maximum(qy, 0))
    inside = np.minimum(np.maximum(qx, qy), 0)
    return outside + inside - r


def sd_segment(ax, ay, bx, by):
    px, py = xs - ax, ys - ay
    dx, dy = bx - ax, by - ay
    t = np.clip((px * dx + py * dy) / (dx * dx + dy * dy), 0, 1)
    return np.hypot(px - t * dx, py - t * dy)


def cover(sd, aa=0.75):
    """độ phủ 0..1 từ khoảng cách có dấu (mịn qua chừng một px của ảnh cuối)"""
    return np.clip(0.5 - sd / aa, 0, 1)


def blur(a, sigma):
    s = sigma * S
    k = int(s * 3) | 1
    return cv2.GaussianBlur(a, (k, k), s)


def over(dst, color, alpha):
    a = alpha[..., None]
    return dst * (1 - a) + color * a


def shade(height, light=(-0.35, -0.75, 0.55), strength=1.0):
    """độ sáng Lambert của một trường độ cao (px của khung 1024), đèn chiếu theo `light` (x phải, y xuống, z ra ngoài)"""
    gy, gx = np.gradient(height * S)  # độ cao theo lưới đã nhân 2
    nz = np.ones_like(height)
    nx, ny = -gx * strength, -gy * strength
    norm = np.sqrt(nx * nx + ny * ny + nz * nz)
    lx, ly, lz = light
    ll = np.sqrt(lx * lx + ly * ly + lz * lz)
    return (nx * lx + ny * ly + nz * lz) / (norm * ll)


def smoothstep(e0, e1, x):
    t = np.clip((x - e0) / (e1 - e0), 0, 1)
    return t * t * (3 - 2 * t)


def render():
    img = np.zeros((N, N, 3), np.float32)
    alpha = np.zeros((N, N), np.float32)

    # ---- ô gạch: mặt trên đè lên dải cạnh đậm màu hơn (bề dày) --------------------------------------------------
    c, half, r, depth = 512.0, 404.0, 184.0, 18.0
    cy = c - depth / 2
    top_sd = sd_round_rect(c, cy, half, half, r)
    side_sd = sd_round_rect(c, cy + depth, half, half, r)
    tile_sd = np.minimum(top_sd, side_sd)
    tile_a = cover(tile_sd)

    # bóng dưới ô: một lớp rộng mềm và một lớp sát chân
    sh_far = blur(cover(sd_round_rect(c, cy + depth + 26, half - 16, half - 10, r)), 28) * 0.36
    sh_near = blur(cover(sd_round_rect(c, cy + depth + 4, half - 3, half - 3, r)), 6) * 0.32
    shadow = np.maximum(sh_far, sh_near)
    img = over(img, hexrgb("#0a2817"), shadow)
    alpha = np.maximum(alpha, shadow)

    # cạnh: xanh đậm hơn, tối dần xuống mép dưới
    ts = np.clip((ys - (cy + half - 40)) / (depth + 40), 0, 1)[..., None]
    side = hexrgb("#1fae5f") * (1 - ts) + hexrgb("#12773f") * ts
    img = over(img, side, tile_a)

    # mặt trên: xanh lá tươi, chuyển màu từ trên xuống
    face_a = cover(top_sd)
    t = np.clip((ys - (cy - half)) / (2 * half), 0, 1)[..., None]
    body = hexrgb("#55e894") * (1 - t) + hexrgb("#28c46f") * t

    # cạnh vát hẹp quanh mặt, sáng từ trên xuống
    d_in = -top_sd
    h = smoothstep(0, 22, d_in) * 14.0
    lit = np.clip(shade(h, light=(-0.12, -0.8, 0.6)) / shade(np.zeros_like(h) + 14.0, light=(-0.12, -0.8, 0.6)), 0.62, 1.35)[..., None]
    col = np.clip(body * lit, 0, 1)

    # viền sáng mảnh dọc mép trên
    edge = np.exp(-np.maximum(d_in, 0) / 2.5)
    up = np.clip(-(ys - cy) / half, 0, 1) ** 0.7
    col = over(col, hexrgb("#c6ffdf"), edge * up * 0.5)

    # độ bóng: vệt sáng rộng, mềm ở phần trên của mặt
    gloss = np.exp(-(((xs - c) / 420) ** 2 + ((ys - (cy - 320)) / 150) ** 2)) * smoothstep(0, 24, d_in)
    col = over(col, np.ones(3, np.float32), gloss * 0.16)

    img = over(img, col, face_a)
    alpha = np.maximum(alpha, tile_a)

    # ---- cửa sổ terminal ---------------------------------------------------------------------------------------
    wx, wy, ww, wh, wr = 512.0, 512.0, 316.0, 244.0, 58.0
    win_sd = sd_round_rect(wx, wy, ww, wh, wr)
    win_a = cover(win_sd)

    # bóng của nó trên ô, ngả xanh đậm
    wsh = blur(cover(sd_round_rect(wx, wy + 26, ww - 6, wh - 4, wr)), 22) * 0.55
    wsh = np.maximum(wsh, blur(cover(sd_round_rect(wx, wy + 8, ww - 2, wh - 2, wr)), 6) * 0.35)
    img = over(img, hexrgb("#0b4d2a"), wsh * face_a)

    # thân: màu than hơi ngả xanh, sáng hơn một chút ở trên
    tw = np.clip((ys - (wy - wh)) / (2 * wh), 0, 1)[..., None]
    wcol = hexrgb("#2a3832") * (1 - tw) + hexrgb("#141c18") * tw

    # mép nổi bo tròn, sáng từ trên xuống như ô
    wd = -win_sd
    wh_ = smoothstep(0, 16, wd) * 12.0
    wl = np.clip(shade(wh_) / shade(np.zeros_like(wh_) + 12.0), 0.5, 1.6)[..., None]
    wcol = np.clip(wcol * (0.1 + 0.9 * wl), 0, 1)

    # thanh tiêu đề: dải sáng hơn chút, có đường kẻ mảnh bên dưới
    bar_h = 74.0
    top_y = wy - wh
    in_bar = smoothstep(top_y + bar_h + 1.0, top_y + bar_h - 1.0, ys)
    wcol = over(wcol, hexrgb("#3a4a43"), in_bar * 0.55 * smoothstep(0, 3, wd))
    hair = np.exp(-((ys - (top_y + bar_h)) / 1.2) ** 2) * smoothstep(4, 10, wd)
    wcol = over(wcol, hexrgb("#0e1512"), hair * 0.8)

    # viền sáng quanh nửa trên cửa sổ
    wedge = np.exp(-np.maximum(wd, 0) / 2.2)
    wcol = over(wcol, hexrgb("#9be8c0"), wedge * np.clip(-(ys - wy) / wh, 0, 1) * 0.45)

    img = over(img, wcol, win_a)

    # ba chấm của cửa sổ: hạt tròn bóng
    for i, hx in enumerate(("#ff5f57", "#febc2e", "#2fd36b")):
        dx, dy, r = wx - ww + 62 + i * 52, top_y + bar_h / 2 + 1, 15.0
        d_sd = np.hypot(xs - dx, ys - dy) - r
        dot_a = cover(d_sd)
        base = hexrgb(hx)
        # tô khối cầu: tối dần xuống dưới, điểm sáng phía trên bên trái
        u, v = (xs - dx) / r, (ys - dy) / r
        dcol = base[None, None, :] * (0.78 + 0.22 * np.clip(1 - (v + 0.3), 0, 1))[..., None]
        spec = np.exp(-(((u + 0.35) / 0.35) ** 2 + ((v + 0.45) / 0.28) ** 2))
        dcol = over(dcol, np.ones(3, np.float32), spec * 0.65)
        img = over(img, dcol, dot_a * win_a)

    # ---- dấu nhắc >_ --------------------------------------------------------------------------------------------
    green = hexrgb("#4cf59a")
    th = 23.0  # nửa bề rộng nét
    screen_top, screen_bottom = (wy - wh) + 74.0, wy + wh
    gy0 = (screen_top + screen_bottom) / 2 - 6  # giữa dấu >
    left = wx - 148  # cả cụm (dấu > 102, khoảng 40, gạch dưới 154) nằm giữa
    tip = left + 102
    chev = np.minimum(sd_segment(left, gy0 - 80, tip, gy0), sd_segment(tip, gy0, left, gy0 + 80)) - th
    under = sd_round_rect(left + 219, gy0 + 80 - 2, 77, th, th)
    glyph_sd = np.minimum(chev, under)
    glyph_a = cover(glyph_sd) * win_a

    # quầng sáng trên màn hình, rồi nét chữ chuyển màu nhẹ theo chiều dọc
    glow = blur(cover(glyph_sd - 6), 18) * 0.55 * win_a
    img = over(img, hexrgb("#2ee086"), glow)
    tg = np.clip((ys - (gy0 - 88)) / 176, 0, 1)[..., None]
    gcol = hexrgb("#8dffc0") * (1 - tg) * 0.55 + green * (0.45 + 0.55 * tg)
    img = over(img, gcol, glyph_a)

    # ---- vệt bóng kính chéo qua cửa sổ -------------------------------------------------------------------------
    band = np.clip(1 - np.abs(((xs - wx) * 0.55 + (ys - (wy - wh)) - 40) / 120), 0, 1) ** 2
    sheen = band * smoothstep(0, 6, wd) * np.clip(1 - (ys - top_y) / (2 * wh), 0, 1) * 0.07
    img = over(img, np.ones(3, np.float32), sheen)

    # alpha thẳng: chia lại phần đã trộn trên nền đen
    a = np.clip(alpha, 1e-4, 1)[..., None]
    rgb = np.clip(img / a, 0, 1)
    return rgb, alpha


def write(path, rgb, a, size):
    """ảnh RGBA cỡ size: thu nhỏ trên alpha nhân sẵn (không lem viền tối), rồi trả về alpha thẳng"""
    pm = np.dstack([rgb * a[..., None], a])
    small = cv2.resize(pm, (size, size), interpolation=cv2.INTER_AREA)
    sa = small[..., 3:4]
    rgb_s = np.where(sa > 1e-3, small[..., :3] / np.maximum(sa, 1e-3), 0)
    bgra = (np.clip(np.dstack([rgb_s, sa])[..., [2, 1, 0, 3]], 0, 1) * 255 + 0.5).astype(np.uint8)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    cv2.imwrite(path, bgra)


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "packaging", "icons")
    rgb, a = render()
    for size in SIZES:
        write(os.path.join(out, "hicolor", f"{size}x{size}", "apps", "tre-term.png"), rgb, a, size)
    write(os.path.join(out, "tre-term-1024.png"), rgb, a, 1024)


if __name__ == "__main__":
    main()
