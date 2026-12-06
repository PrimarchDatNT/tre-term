//! Chuột → chuỗi báo cho ứng dụng trong terminal (vim, htop, mc...), và đổi toạ độ điểm ảnh ra ô.
//! Chép theo crates/terminal/src/mappings/mouse.rs của Zed 1.31 (GPL-3.0; phần lớn gốc từ
//! Alacritty), đổi sang kiểu Point/TermMode của alacritty_terminal.

use std::iter::repeat;

use alacritty_terminal::{
    index::{Column, Line, Point, Side},
    term::TermMode,
};
use gpui::{Modifiers, MouseButton, Pixels, Point as GpuiPoint, ScrollDelta, ScrollEvent, px};

use crate::term::TermBounds;

enum MouseFormat {
    Sgr,
    Normal(bool),
}

impl MouseFormat {
    fn from_mode(mode: TermMode) -> Self {
        if mode.contains(TermMode::SGR_MOUSE) {
            MouseFormat::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseFormat::Normal(true)
        } else {
            MouseFormat::Normal(false)
        }
    }
}

#[derive(Debug)]
enum MouseButtonCode {
    LeftButton = 0,
    MiddleButton = 1,
    RightButton = 2,
    LeftMove = 32,
    MiddleMove = 33,
    RightMove = 34,
    NoneMove = 35,
    ScrollUp = 64,
    ScrollDown = 65,
    Other = 99,
}

impl MouseButtonCode {
    fn from_move_button(e: Option<MouseButton>) -> Self {
        match e {
            Some(MouseButton::Left) => MouseButtonCode::LeftMove,
            Some(MouseButton::Middle) => MouseButtonCode::MiddleMove,
            Some(MouseButton::Right) => MouseButtonCode::RightMove,
            Some(MouseButton::Navigate(_)) => MouseButtonCode::Other,
            None => MouseButtonCode::NoneMove,
        }
    }

    fn from_button(e: MouseButton) -> Self {
        match e {
            MouseButton::Left => MouseButtonCode::LeftButton,
            MouseButton::Middle => MouseButtonCode::MiddleButton,
            MouseButton::Right => MouseButtonCode::RightButton,
            MouseButton::Navigate(_) => MouseButtonCode::Other,
        }
    }

    fn from_scroll(e: &ScrollEvent) -> Self {
        let is_positive = match e.delta {
            ScrollDelta::Pixels(pixels) => pixels.y > px(0.),
            ScrollDelta::Lines(lines) => lines.y > 0.,
        };
        if is_positive {
            MouseButtonCode::ScrollUp
        } else {
            MouseButtonCode::ScrollDown
        }
    }

    fn is_other(&self) -> bool {
        matches!(self, MouseButtonCode::Other)
    }
}

pub fn scroll_report(
    point: Point,
    scroll_lines: i32,
    e: &ScrollEvent,
    mode: TermMode,
) -> Option<impl Iterator<Item = Vec<u8>>> {
    if mode.intersects(TermMode::MOUSE_MODE) {
        mouse_report(
            point,
            MouseButtonCode::from_scroll(e),
            true,
            e.modifiers,
            MouseFormat::from_mode(mode),
        )
        .map(|report| repeat(report).take(scroll_lines.unsigned_abs() as usize))
    } else {
        None
    }
}

pub fn alt_scroll(scroll_lines: i32) -> Vec<u8> {
    let cmd = if scroll_lines > 0 { b'A' } else { b'B' };
    let mut content = Vec::with_capacity(scroll_lines.unsigned_abs() as usize * 3);
    for _ in 0..scroll_lines.abs() {
        content.push(0x1b);
        content.push(b'O');
        content.push(cmd);
    }
    content
}

pub fn mouse_button_report(
    point: Point,
    button: MouseButton,
    modifiers: Modifiers,
    pressed: bool,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let button = MouseButtonCode::from_button(button);
    if !button.is_other() && mode.intersects(TermMode::MOUSE_MODE) {
        mouse_report(point, button, pressed, modifiers, MouseFormat::from_mode(mode))
    } else {
        None
    }
}

pub fn mouse_moved_report(
    point: Point,
    button: Option<MouseButton>,
    modifiers: Modifiers,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let button = MouseButtonCode::from_move_button(button);
    if !button.is_other() && mode.intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG) {
        // Chế độ kéo chỉ báo khi đang giữ nút.
        if mode.contains(TermMode::MOUSE_DRAG) && matches!(button, MouseButtonCode::NoneMove) {
            None
        } else {
            mouse_report(point, button, true, modifiers, MouseFormat::from_mode(mode))
        }
    } else {
        None
    }
}

pub fn grid_point(pos: GpuiPoint<Pixels>, size: TermBounds, display_offset: usize) -> Point {
    grid_point_and_side(pos, size, display_offset).0
}

/// Ô dưới con trỏ chuột (toạ độ tính từ góc lưới) và nửa ô bên nào, cho việc chọn chữ.
pub fn grid_point_and_side(
    pos: GpuiPoint<Pixels>,
    size: TermBounds,
    display_offset: usize,
) -> (Point, Side) {
    let mut column = (pos.x / size.cell_width).max(0.) as usize;
    let cell_x = pos.x.max(px(0.)) % size.cell_width;
    let half_cell_width = size.cell_width / 2.0;
    let mut side = if cell_x > half_cell_width {
        Side::Right
    } else {
        Side::Left
    };

    let last_column = size.num_columns().saturating_sub(1);
    if column > last_column {
        column = last_column;
        side = Side::Right;
    }
    let mut line = (pos.y / size.line_height).floor() as i32;
    let bottommost_line = i32::try_from(size.num_lines().saturating_sub(1)).unwrap_or(i32::MAX);
    if line > bottommost_line {
        line = bottommost_line;
        side = Side::Right;
    } else if line < 0 {
        side = Side::Left;
    }

    let display_offset = i32::try_from(display_offset).unwrap_or(i32::MAX);
    (
        Point::new(Line(line.saturating_sub(display_offset)), Column(column)),
        side,
    )
}

fn mouse_report(
    point: Point,
    button: MouseButtonCode,
    pressed: bool,
    modifiers: Modifiers,
    format: MouseFormat,
) -> Option<Vec<u8>> {
    if point.line < 0 {
        return None;
    }

    let mut mods = 0;
    if modifiers.shift {
        mods += 4;
    }
    if modifiers.alt {
        mods += 8;
    }
    if modifiers.control {
        mods += 16;
    }

    match format {
        MouseFormat::Sgr => Some(sgr_mouse_report(point, button as u8 + mods, pressed).into_bytes()),
        MouseFormat::Normal(utf8) => {
            if pressed {
                normal_mouse_report(point, button as u8 + mods, utf8)
            } else {
                normal_mouse_report(point, 3 + mods, utf8)
            }
        }
    }
}

fn normal_mouse_report(point: Point, button: u8, utf8: bool) -> Option<Vec<u8>> {
    let Point { line, column } = point;
    let max_point = if utf8 { 2015 } else { 223 };

    if line >= max_point || column >= max_point as usize {
        return None;
    }

    let mut msg = vec![b'\x1b', b'[', b'M', 32 + button];

    let mouse_pos_encode = |pos: usize| -> Vec<u8> {
        let pos = 32 + 1 + pos;
        let first = 0xC0 + pos / 64;
        let second = 0x80 + (pos & 63);
        vec![first as u8, second as u8]
    };

    if utf8 && column >= Column(95) {
        msg.append(&mut mouse_pos_encode(column.0));
    } else {
        msg.push(32 + 1 + column.0 as u8);
    }

    if utf8 && line >= 95 {
        msg.append(&mut mouse_pos_encode(line.0 as usize));
    } else {
        msg.push(32 + 1 + line.0 as u8);
    }

    Some(msg)
}

fn sgr_mouse_report(point: Point, button: u8, pressed: bool) -> String {
    let c = if pressed { 'M' } else { 'm' };
    format!("\x1b[<{};{};{}{}", button, point.column + 1, point.line + 1, c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, TouchPhase, point, size};

    fn bounds() -> TermBounds {
        TermBounds {
            cell_width: px(10.),
            line_height: px(20.),
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(800.), px(480.))),
        }
    }

    #[test]
    fn pixels_map_to_cells_and_sides() {
        let b = bounds();
        assert_eq!(
            grid_point_and_side(point(px(14.), px(5.)), b, 0),
            (Point::new(Line(0), Column(1)), Side::Left)
        );
        assert_eq!(
            grid_point_and_side(point(px(17.), px(45.)), b, 0),
            (Point::new(Line(2), Column(1)), Side::Right)
        );
        // Kéo ra ngoài bên phải: dính vào cột cuối, nửa phải.
        assert_eq!(
            grid_point_and_side(point(px(5000.), px(5.)), b, 0),
            (Point::new(Line(0), Column(79)), Side::Right)
        );
        // Đang cuộn lên 3 dòng: dòng trên màn hình là dòng -3 trong lưới.
        assert_eq!(grid_point(point(px(0.), px(0.)), b, 3), Point::new(Line(-3), Column(0)));
    }

    #[test]
    fn sgr_reports_are_one_based() {
        let p = Point::new(Line(4), Column(9));
        let bytes = mouse_button_report(
            p,
            MouseButton::Left,
            Modifiers::default(),
            true,
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
        )
        .unwrap();
        assert_eq!(bytes, b"\x1b[<0;10;5M");
        let up = mouse_button_report(
            p,
            MouseButton::Left,
            Modifiers::default(),
            false,
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
        )
        .unwrap();
        assert_eq!(up, b"\x1b[<0;10;5m");
    }

    #[test]
    fn scroll_repeats_one_report_per_line() {
        let e = ScrollEvent {
            delta: ScrollDelta::Lines(point(0., -1.)),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        };
        let reports: Vec<_> = scroll_report(Point::new(Line(0), Column(0)), -3, &e, TermMode::MOUSE_MODE)
            .unwrap()
            .collect();
        assert_eq!(reports.len(), 3);
        assert_eq!(alt_scroll(2), b"\x1bOA\x1bOA");
    }
}
