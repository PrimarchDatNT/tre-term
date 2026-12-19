//! GPUI trên Linux tô glyph bằng swash; bản vendor (vendor/swash/src/scale/hinting_cache.rs) nắn nét theo
//! chiều dọc cho mọi font. Font không có lệnh nắn nét, chỉ có bảng `prep` 7 byte của
//! `gftools fix-unhinted` (RobotoMono Nerd Font, Google Sans), với swash gốc ra y như không nắn nét.
//! Máy không có hai font này thì test bỏ qua (in ra lý do).

use std::process::Command;

use swash::FontRef;
use swash::scale::image::Image;
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;

/// File font của đúng họ `family` theo fontconfig, hay `None` nếu máy không có.
fn font_file(family: &str) -> Option<Vec<u8>> {
    let out = Command::new("fc-match").args(["-f", "%{family}\n%{file}", family]).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let mut lines = text.lines();
    let found = lines.next()?;
    let file = lines.next()?;
    if !found.split(',').any(|f| f == family) {
        return None;
    }
    std::fs::read(file).ok()
}

/// Hoành độ các điểm của đường nét glyph (đã đổi cỡ, có hay không nắn nét).
fn outline_xs(ctx: &mut ScaleContext, font: FontRef, px: f32, hint: bool, glyph: u16) -> Vec<f32> {
    let mut scaler = ctx.builder(font).size(px).hint(hint).build();
    scaler.scale_outline(glyph).expect("glyph có nét").points().iter().map(|p| p.x).collect()
}

fn render(ctx: &mut ScaleContext, font: FontRef, px: f32, hint: bool, glyph: u16) -> Image {
    let mut scaler = ctx.builder(font).size(px).hint(hint).build();
    Render::new(&[Source::Outline]).format(Format::Alpha).render(&mut scaler, glyph).expect("glyph có nét")
}

/// Số mép (trên cùng, dưới cùng) của glyph bị "mềm": hàng mép có ít hơn 60% lượng mực của hàng nhiều
/// mực nhất trong ba hàng sát nó. Chữ có mép ngang phẳng (H, T, d, n, x…) chưa nắn nét thì mép trên (đỉnh
/// chữ hoa, đầu nét lên, chiều cao chữ x) và chân chữ rơi lưng chừng một điểm ảnh, thành một hàng nhạt; nắn
/// nét dọc đưa chúng về đúng ranh giới điểm ảnh.
/// Chỉ đo theo hàng: nắn nét dọc không dời nét đứng nên từng điểm của nét đứng vẫn có thể nhạt.
fn soft_edges(img: &Image) -> usize {
    let w = (img.placement.width as usize).max(1);
    let ink: Vec<u32> = img.data.chunks(w).map(|row| row.iter().map(|&v| v as u32).sum()).collect();
    let soft = |edge: usize, inner: &[u32]| ink[edge] * 10 < inner.iter().copied().max().unwrap_or(0) * 6;
    let n = ink.len();
    if n < 4 {
        return 0;
    }
    usize::from(soft(0, &ink[1..4])) + usize::from(soft(n - 1, &ink[n - 4..n - 1]))
}

#[test]
fn fonts_without_instructions_are_hinted_vertically() {
    let mut ctx = ScaleContext::new();
    let mut tested = 0;
    for family in ["RobotoMono Nerd Font", "Google Sans"] {
        let Some(data) = font_file(family) else {
            eprintln!("không có font {family}: bỏ qua");
            continue;
        };
        let font = FontRef::from_index(&data, 0).expect("đọc được font");
        for px in [13.0, 15.33, 18.0] {
            let (mut hinted_soft, mut plain_soft, mut changed) = (0, 0, 0);
            for ch in "HTEFLIdhlnixz".chars() {
                let glyph = font.charmap().map(ch);
                let hinted = render(&mut ctx, font, px, true, glyph);
                let plain = render(&mut ctx, font, px, false, glyph);
                // Chỉ nắn theo chiều dọc: mọi điểm của nét giữ hoành độ (sai số làm tròn 1/64 điểm ảnh của
                // bộ nắn nét), nên chiều ngang của glyph cũng giữ nguyên.
                let (hx, px_) = (outline_xs(&mut ctx, font, px, true, glyph), outline_xs(&mut ctx, font, px, false, glyph));
                assert_eq!(hx.len(), px_.len());
                let dx = hx.iter().zip(&px_).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(dx <= 1.0 / 64.0 + 1e-4, "{family} {px}px '{ch}': nét bị dời ngang {dx:.3} điểm ảnh");
                assert_eq!(
                    (hinted.placement.left, hinted.placement.width),
                    (plain.placement.left, plain.placement.width),
                    "{family} {px}px '{ch}'"
                );
                changed += usize::from(hinted.data != plain.data || hinted.placement.top != plain.placement.top);
                hinted_soft += soft_edges(&hinted);
                plain_soft += soft_edges(&plain);
            }
            eprintln!("{family} {px}px: {changed} glyph đổi, mép mềm {plain_soft} → {hinted_soft}");
            assert!(changed > 0, "{family} {px}px: nắn nét mà không glyph nào đổi (swash gốc?)");
            assert!(
                hinted_soft * 2 <= plain_soft,
                "{family} {px}px: mép ngang không sắc hơn (mép mềm {plain_soft} → {hinted_soft})"
            );
        }
        tested += 1;
    }
    eprintln!("đã thử {tested} font");
}
