//! Khung cửa sổ tự vẽ, chỉ khi compositor không vẽ (GNOME/mutter không có giao thức xdg-decoration nên
//! cửa sổ Wayland không có thanh tiêu đề nào): thanh tiêu đề có tên cửa sổ và các nút theo
//! `button-layout` của máy (GNOME mặc định chỉ có nút đóng), kéo để di chuyển, nhấp đúp để phóng to,
//! chuột phải mở menu cửa sổ của compositor, mép cửa sổ để đổi cỡ. Compositor tự vẽ khung (TRE, KWin,
//! sway, X11) hay cửa sổ đang toàn màn hình thì `frame` trả lại nguyên nội dung, cửa sổ như trước.

use gpui::{
    AnyElement, App, CursorStyle, Decorations, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels, ResizeEdge,
    SharedString, Tiling, Window, WindowButton, WindowButtonLayout, div, prelude::*, px,
};

use crate::{config::Palette, view::mix};

/// Cao bằng thanh tiêu đề gọn của GNOME (libadwaita).
const HEIGHT: Pixels = px(36.);
/// Vùng đổi cỡ dọc mép cửa sổ (nằm đè lên nội dung, cửa sổ đục nên không có bóng trong suốt để làm chỗ
/// này như GTK).
const EDGE: Pixels = px(5.);
/// Ở góc, vùng đổi cỡ theo hai chiều dài hơn để dễ trúng.
const CORNER: Pixels = px(14.);
/// Biểu tượng nút của bộ Codicons trong RobotoMono Nerd Font (font của gói): đóng, phóng to, thu nhỏ,
/// trả về cỡ cũ.
const ICON_FONT: &str = "RobotoMono Nerd Font";
const ICON_CLOSE: &str = "\u{eab8}";
const ICON_MAXIMIZE: &str = "\u{eab9}";
const ICON_MINIMIZE: &str = "\u{eaba}";
const ICON_RESTORE: &str = "\u{eabb}";

thread_local! {
    /// Đang giữ chuột trái trên thanh tiêu đề (chưa kéo).
    static PRESSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Bọc nội dung cửa sổ trong khung tự vẽ nếu compositor cần. `on_press`: có nút chuột nào bấm xuống thanh
/// tiêu đề (menu chuột phải của terminal chỉ phủ nội dung, nên phải được báo để đóng).
pub fn frame(
    content: AnyElement,
    title: SharedString,
    palette: &Palette,
    on_press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return content;
    };
    // Toàn màn hình: không thanh tiêu đề, không mép đổi cỡ.
    if window.is_fullscreen() {
        return content;
    }
    // Không có bóng trong suốt quanh cửa sổ: hình học cửa sổ là cả bề mặt.
    window.set_client_inset(px(0.));
    let bar = mix(palette.background, palette.foreground, 0.07);
    let line = mix(palette.background, palette.foreground, 0.16);
    let active = window.is_window_active();
    let layout = cx.button_layout().unwrap_or_else(WindowButtonLayout::linux_default);
    let maximized = window.is_maximized();
    let fg = if active { palette.foreground } else { mix(palette.background, palette.foreground, 0.55) };
    let buttons = |side: [Option<WindowButton>; 3]| {
        div().flex().flex_row().items_center().gap(px(6.)).px(px(8.)).children(
            side.into_iter().flatten().map(|button| control(button, maximized, fg, palette.foreground)),
        )
    };
    div()
        .id("window-frame")
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .bg(palette.background)
        .when(!tiling.is_tiled(), |d| d.border_1().border_color(line))
        .child(
            div()
                .id("titlebar")
                .flex_none()
                .h(HEIGHT)
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .bg(bar)
                .border_b_1()
                .border_color(line)
                // Capture: nút cửa sổ chặn cú bấm không cho lan lên, vẫn phải báo. Phần thanh bị menu che
                // thì không tính (menu chặn chuột).
                .capture_any_mouse_down(on_press)
                // Như thanh tiêu đề của Zed: bấm rồi kéo mới giao việc di chuyển cho compositor (giao ngay lúc bấm
                // thì compositor giữ chuột, không còn nhận ra nhấp đúp).
                .on_mouse_down(MouseButton::Left, |_, _, _| PRESSED.set(true))
                .on_mouse_up(MouseButton::Left, |_, _, _| PRESSED.set(false))
                .on_mouse_down_out(|_, _, _| PRESSED.set(false))
                .on_mouse_move(|_, window, _| {
                    if PRESSED.replace(false) {
                        window.start_window_move();
                    }
                })
                .on_click(|event, window, _| {
                    if event.click_count() == 2 {
                        window.zoom_window();
                    }
                })
                .on_mouse_down(MouseButton::Right, |event, window, _| window.show_window_menu(event.position))
                .child(buttons(layout.left))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_center()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(crate::view::MENU_FONT)
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(title),
                )
                .child(buttons(layout.right)),
        )
        .child(div().relative().flex_1().min_h_0().w_full().child(content))
        .children(resize_handles(tiling))
        .into_any_element()
}

/// Nút đóng / phóng to / thu nhỏ: vòng tròn nhạt như nút của GNOME, đậm hơn khi trỏ chuột vào.
fn control(button: WindowButton, maximized: bool, fg: Hsla, hover: Hsla) -> impl IntoElement {
    let icon = match button {
        WindowButton::Close => ICON_CLOSE,
        WindowButton::Maximize if maximized => ICON_RESTORE,
        WindowButton::Maximize => ICON_MAXIMIZE,
        WindowButton::Minimize => ICON_MINIMIZE,
    };
    div()
        .id(button.id())
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(Hsla { a: 0.08, ..hover })
        .hover(|s| s.bg(Hsla { a: 0.18, ..hover }))
        .active(|s| s.bg(Hsla { a: 0.28, ..hover }))
        .font_family(ICON_FONT)
        .text_size(px(12.))
        .text_color(fg)
        .child(icon)
        // Không để thanh tiêu đề nhận cú bấm này (kéo cửa sổ).
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            match button {
                WindowButton::Close => window.remove_window(),
                WindowButton::Maximize => window.zoom_window(),
                WindowButton::Minimize => window.minimize_window(),
            }
        })
}

/// Các dải đổi cỡ dọc mép và ở góc, trừ những mép đang áp vào mép màn hình (phóng to, xếp cạnh nhau).
fn resize_handles(tiling: Tiling) -> Vec<AnyElement> {
    let mut handles = Vec::new();
    for (edge, open) in edges(tiling) {
        if !open {
            continue;
        }
        let d = div().absolute();
        let d = match edge {
            ResizeEdge::Top => d.occlude().top_0().left(CORNER).right(CORNER).h(EDGE),
            ResizeEdge::Bottom => d.occlude().bottom_0().left(CORNER).right(CORNER).h(EDGE),
            ResizeEdge::Left => d.occlude().left_0().top(CORNER).bottom(CORNER).w(EDGE),
            ResizeEdge::Right => d.occlude().right_0().top(CORNER).bottom(CORNER).w(EDGE),
            ResizeEdge::TopLeft => d.top_0().left_0().size(CORNER),
            ResizeEdge::TopRight => d.top_0().right_0().size(CORNER),
            ResizeEdge::BottomLeft => d.bottom_0().left_0().size(CORNER),
            ResizeEdge::BottomRight => d.bottom_0().right_0().size(CORNER),
        };
        // Góc chỉ là phần sát mép của ô vuông CORNER: phần trong vẫn là nội dung, nên ô vuông không chặn chuột,
        // chỉ hai dải trong `corner` chặn.
        let d = match edge {
            ResizeEdge::TopLeft | ResizeEdge::TopRight | ResizeEdge::BottomLeft | ResizeEdge::BottomRight => {
                d.child(corner(edge))
            }
            _ => d.cursor(cursor(edge)).on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            }),
        };
        handles.push(d.into_any_element());
    }
    handles
}

/// Hình chữ L ở góc: hai dải dày EDGE dọc hai mép của ô góc.
fn corner(edge: ResizeEdge) -> impl IntoElement {
    let strip = |horizontal: bool| {
        let d = div().absolute().occlude().cursor(cursor(edge)).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        });
        let d = if horizontal { d.left_0().right_0().h(EDGE) } else { d.top_0().bottom_0().w(EDGE) };
        match (edge, horizontal) {
            (ResizeEdge::TopLeft | ResizeEdge::TopRight, true) => d.top_0(),
            (ResizeEdge::BottomLeft | ResizeEdge::BottomRight, true) => d.bottom_0(),
            (ResizeEdge::TopLeft | ResizeEdge::BottomLeft, false) => d.left_0(),
            _ => d.right_0(),
        }
    };
    div().relative().size_full().child(strip(true)).child(strip(false))
}

/// Mép nào được đổi cỡ: mép đang áp vào mép màn hình thì không.
fn edges(t: Tiling) -> [(ResizeEdge, bool); 8] {
    [
        (ResizeEdge::Top, !t.top),
        (ResizeEdge::Bottom, !t.bottom),
        (ResizeEdge::Left, !t.left),
        (ResizeEdge::Right, !t.right),
        (ResizeEdge::TopLeft, !(t.top || t.left)),
        (ResizeEdge::TopRight, !(t.top || t.right)),
        (ResizeEdge::BottomLeft, !(t.bottom || t.left)),
        (ResizeEdge::BottomRight, !(t.bottom || t.right)),
    ]
}

fn cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext, point};

    use super::*;

    /// Khung quanh một nội dung đếm số cú bấm tới được nó.
    struct Framed {
        presses: Rc<Cell<usize>>,
        palette: Palette,
    }

    impl Render for Framed {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let presses = self.presses.clone();
            let content = div()
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, _| presses.set(presses.get() + 1))
                .into_any_element();
            frame(content, "t".into(), &self.palette, |_, _, _| {}, window, cx)
        }
    }

    fn framed(cx: &mut TestAppContext) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
        let presses = Rc::new(Cell::new(0));
        let view = Framed { presses: presses.clone(), palette: crate::config::Config::load().dark };
        let (view, cx) = cx.add_window_view(|_, _| view);
        let window = cx.update(|window, _| window.window_handle());
        cx.simulate_window_decorations_change(window, Decorations::Client { tiling: Tiling::default() });
        // Cửa sổ test không tự vẽ lại khi đổi kiểu khung.
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        (presses, cx)
    }

    fn press(cx: &mut VisualTestContext, x: Pixels, y: Pixels) {
        cx.simulate_mouse_down(point(x, y), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point(x, y), MouseButton::Left, Modifiers::default());
    }

    #[gpui::test]
    fn corners_block_only_their_two_strips(cx: &mut TestAppContext) {
        let (presses, cx) = framed(cx);
        let size = cx.update(|window, _| window.viewport_size());
        // Trong ô góc 14x14 nhưng ngoài hai dải 5px: vẫn là nội dung (cả hai góc dưới).
        press(cx, px(9.), size.height - px(9.));
        press(cx, size.width - px(9.), size.height - px(9.));
        assert_eq!(presses.get(), 2);
        // Trên dải đổi cỡ: nội dung không nhận.
        press(cx, px(3.), size.height - px(9.));
        press(cx, px(9.), size.height - px(3.));
        assert_eq!(presses.get(), 2);
    }

    #[gpui::test]
    fn fullscreen_is_content_alone(cx: &mut TestAppContext) {
        let (presses, cx) = framed(cx);
        press(cx, px(200.), px(18.));
        assert_eq!(presses.get(), 0, "cửa sổ thường: chỗ đó là thanh tiêu đề");
        cx.update(|window, _| window.toggle_fullscreen());
        cx.run_until_parked();
        press(cx, px(200.), px(18.));
        press(cx, px(2.), px(2.));
        assert_eq!(presses.get(), 2, "không thanh, không mép đổi cỡ");
    }

    #[test]
    fn tiled_edges_are_not_resizable() {
        let open = |t: Tiling| edges(t).into_iter().filter(|(_, open)| *open).count();
        assert_eq!(open(Tiling::default()), 8, "cửa sổ thường: bốn mép, bốn góc");
        assert_eq!(open(Tiling { top: true, left: true, right: true, bottom: true }), 0, "phóng to");
        // Xếp sang nửa trái màn hình: chỉ còn mép phải.
        let left_half = Tiling { top: true, left: true, right: false, bottom: true };
        let open_edges: Vec<ResizeEdge> = edges(left_half).into_iter().filter(|(_, o)| *o).map(|(e, _)| e).collect();
        assert_eq!(open_edges, [ResizeEdge::Right]);
    }
}
