//! Phần tử GPUI vẽ lưới terminal. Chép theo crates/terminal_view/src/terminal_element.rs của
//! Zed 1.31 (GPL-3.0): gom các ô cùng kiểu chữ thành một đoạn rồi nhờ GPUI dàn chữ với bề rộng ô cố
//! định, gộp nền thành ít hình chữ nhật nhất, vẽ ký tự khối bằng hình chữ nhật cho liền mạch, vẽ vùng
//! chọn bo góc và con trỏ như editor của Zed, tô các chỗ khớp khi tìm kiếm. Bỏ các phần chỉ Zed cần
//! (tooltip link, khối dưới con trỏ, chỉnh tương phản).

use std::{cmp::Ordering, mem};

use alacritty_terminal::{
    index::Point,
    selection::SelectionRange,
    term::{TermMode, cell::{Cell, Flags}},
    vte::ansi::{Color, CursorShape, NamedColor},
};
use gpui::{
    AbsoluteLength, App, Bounds, BorderStyle, ContentMask, DispatchPhase, Element, ElementId,
    Entity, FocusHandle, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, GlobalElementId,
    Hitbox, Hsla, InputHandler, InteractiveElement, Interactivity, LayoutId,
    MouseButton, MouseMoveEvent, PathBuilder, Pixels, Point as GpuiPoint, ShapedLine,
    StatefulInteractiveElement, StrikethroughStyle, TextAlign, TextRun, TextStyle,
    UTF16Selection, UnderlineStyle, WhiteSpace, Window, fill, outline, point, px, relative, size,
};

use crate::{
    config::Palette,
    term::{IndexedCell, TermBounds, Terminal, color_at_index},
    view::TerminalView,
};

/// Những gì tính xong lúc dàn trang, dùng lại lúc vẽ.
pub struct LayoutState {
    hitbox: Hitbox,
    batched_text_runs: Vec<BatchedTextRun>,
    block_element_rects: Vec<BlockElementLayoutRect>,
    rects: Vec<LayoutRect>,
    selection: Option<(SelectionRange, Hsla)>,
    /// Chỗ khớp khi tìm kiếm (trừ chỗ đang đứng, là vùng chọn).
    search_matches: Vec<SelectionRange>,
    match_color: Hsla,
    cursor: Option<CursorLayout>,
    ime_cursor_bounds: Option<Bounds<Pixels>>,
    background_color: Hsla,
    dimensions: TermBounds,
    display_offset: usize,
    base_text_style: TextStyle,
    rounded_selection: bool,
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct LayoutPoint {
    line: i32,
    column: i32,
}

impl LayoutPoint {
    fn new(line: i32, column: i32) -> Self {
        Self { line, column }
    }
}

/// Một đoạn chữ gồm nhiều ô liền nhau cùng kiểu.
#[derive(Debug)]
pub struct BatchedTextRun {
    pub start_point: LayoutPoint,
    pub text: String,
    pub cell_count: usize,
    pub style: TextRun,
    pub font_size: AbsoluteLength,
}

impl BatchedTextRun {
    fn new_from_char(start_point: LayoutPoint, c: char, style: TextRun, font_size: AbsoluteLength) -> Self {
        let mut text = String::with_capacity(100);
        text.push(c);
        BatchedTextRun { start_point, text, cell_count: 1, style, font_size }
    }

    fn can_append(&self, other_style: &TextRun) -> bool {
        self.style.font == other_style.font
            && self.style.color == other_style.color
            && self.style.background_color == other_style.background_color
            && self.style.underline == other_style.underline
            && self.style.strikethrough == other_style.strikethrough
    }

    fn append_char(&mut self, c: char) {
        self.append_char_internal(c, true);
    }

    fn append_zero_width_chars(&mut self, chars: &[char]) {
        for &c in chars {
            self.append_char_internal(c, false);
        }
    }

    fn append_char_internal(&mut self, c: char, counts_cell: bool) {
        self.text.push(c);
        if counts_cell {
            self.cell_count += 1;
        }
        self.style.len += c.len_utf8();
    }

    pub fn paint(&self, origin: GpuiPoint<Pixels>, dimensions: &TermBounds, window: &mut Window, cx: &mut App) {
        let pos = GpuiPoint::new(
            origin.x + self.start_point.column as f32 * dimensions.cell_width,
            origin.y + self.start_point.line as f32 * dimensions.line_height,
        );
        let _ = window
            .text_system()
            .shape_line(
                self.text.clone().into(),
                self.font_size.to_pixels(window.rem_size()),
                std::slice::from_ref(&self.style),
                Some(dimensions.cell_width),
            )
            .paint(pos, dimensions.line_height, TextAlign::Left, None, window, cx);
    }
}

/// Ký tự khối được vẽ trên lưới con: mỗi ô chia 8 cột (khối 1/8) và 24 dòng (BCNN của khối 1/8
/// và sextant chia 3).
const BLOCK_SUBCELL_COLUMNS: i32 = 8;
const BLOCK_SUBCELL_LINES: i32 = 24;

#[derive(Clone, Debug)]
pub struct BlockElementLayoutRect {
    point: LayoutPoint,
    num_of_columns: usize,
    num_of_lines: usize,
    color: Hsla,
}

impl BlockElementLayoutRect {
    pub fn paint(&self, origin: GpuiPoint<Pixels>, dimensions: &TermBounds, window: &mut Window) {
        let subcell_width = dimensions.cell_width / BLOCK_SUBCELL_COLUMNS as f32;
        let subcell_height = dimensions.line_height / BLOCK_SUBCELL_LINES as f32;
        let position = point(
            origin.x + self.point.column as f32 * subcell_width,
            origin.y + self.point.line as f32 * subcell_height,
        );
        let size = size(
            subcell_width * self.num_of_columns as f32,
            subcell_height * self.num_of_lines as f32,
        );
        window.paint_quad(fill(Bounds::new(position, size), self.color));
    }
}

#[derive(Clone, Debug, Default)]
pub struct LayoutRect {
    point: LayoutPoint,
    num_of_cells: usize,
    color: Hsla,
}

impl LayoutRect {
    pub fn paint(&self, origin: GpuiPoint<Pixels>, dimensions: &TermBounds, window: &mut Window) {
        let position = point(
            (origin.x + self.point.column as f32 * dimensions.cell_width).floor(),
            origin.y + self.point.line as f32 * dimensions.line_height,
        );
        let size = size(
            (dimensions.cell_width * self.num_of_cells as f32).ceil(),
            dimensions.line_height,
        );
        window.paint_quad(fill(Bounds::new(position, size), self.color));
    }
}

/// Một vùng chữ nhật cùng màu trên lưới.
#[derive(Debug, Clone)]
struct BackgroundRegion {
    start_line: i32,
    start_col: i32,
    end_line: i32,
    end_col: i32,
    color: Hsla,
}

impl BackgroundRegion {
    fn new(line: i32, col: i32, color: Hsla) -> Self {
        BackgroundRegion { start_line: line, start_col: col, end_line: line, end_col: col, color }
    }

    fn can_merge_with(&self, other: &BackgroundRegion) -> bool {
        if self.color != other.color {
            return false;
        }
        if self.start_line == other.start_line && self.end_line == other.end_line {
            return self.end_col + 1 == other.start_col || other.end_col + 1 == self.start_col;
        }
        if self.start_col == other.start_col && self.end_col == other.end_col {
            return self.end_line + 1 == other.start_line || other.end_line + 1 == self.start_line;
        }
        false
    }

    fn merge_with(&mut self, other: &BackgroundRegion) {
        self.start_line = self.start_line.min(other.start_line);
        self.start_col = self.start_col.min(other.start_col);
        self.end_line = self.end_line.max(other.end_line);
        self.end_col = self.end_col.max(other.end_col);
    }
}

fn merge_background_regions(regions: Vec<BackgroundRegion>) -> Vec<BackgroundRegion> {
    let mut merged = regions;
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i < merged.len() {
            let mut j = i + 1;
            while j < merged.len() {
                if merged[i].can_merge_with(&merged[j]) {
                    let other = merged.remove(j);
                    merged[i].merge_with(&other);
                    changed = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
    }
    merged
}

/// Con trỏ, vẽ như CursorLayout trong editor của Zed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CursorKind {
    Block,
    Hollow,
    Underline,
    Bar,
}

struct CursorLayout {
    origin: GpuiPoint<Pixels>,
    block_width: Pixels,
    line_height: Pixels,
    color: Hsla,
    kind: CursorKind,
    block_text: Option<ShapedLine>,
}

impl CursorLayout {
    fn bounds(&self, origin: GpuiPoint<Pixels>) -> Bounds<Pixels> {
        match self.kind {
            CursorKind::Bar => Bounds { origin: self.origin + origin, size: size(px(2.0), self.line_height) },
            CursorKind::Block | CursorKind::Hollow => Bounds {
                origin: self.origin + origin,
                size: size(self.block_width, self.line_height),
            },
            CursorKind::Underline => Bounds {
                origin: self.origin + origin + GpuiPoint::new(Pixels::ZERO, self.line_height - px(2.0)),
                size: size(self.block_width, px(2.0)),
            },
        }
    }

    fn paint(&self, origin: GpuiPoint<Pixels>, window: &mut Window, cx: &mut App) {
        let bounds = window.pixel_snap_bounds(self.bounds(origin));
        let quad = if self.kind == CursorKind::Hollow {
            outline(bounds, self.color, BorderStyle::Solid)
        } else {
            fill(bounds, self.color)
        };
        window.paint_quad(quad);
        if let Some(text) = &self.block_text {
            let _ = text.paint(self.origin + origin, self.line_height, TextAlign::Left, None, window, cx);
        }
    }
}

/// Vùng chọn: mỗi dòng một đoạn, vẽ thành một hình bo góc như HighlightedRange của Zed.
struct HighlightedRangeLine {
    start_x: Pixels,
    end_x: Pixels,
}

struct HighlightedRange {
    start_y: Pixels,
    line_height: Pixels,
    lines: Vec<HighlightedRangeLine>,
    color: Hsla,
    corner_radius: Pixels,
}

impl HighlightedRange {
    fn paint(&self, window: &mut Window) {
        if self.lines.len() >= 2 && self.lines[0].start_x > self.lines[1].end_x {
            self.paint_lines(self.start_y, &self.lines[0..1], window);
            self.paint_lines(self.start_y + self.line_height, &self.lines[1..], window);
        } else {
            self.paint_lines(self.start_y, &self.lines, window);
        }
    }

    fn paint_lines(&self, start_y: Pixels, lines: &[HighlightedRangeLine], window: &mut Window) {
        let (Some(first_line), Some(last_line)) = (lines.first(), lines.last()) else { return };
        let first_top_left = point(first_line.start_x, start_y);
        let first_top_right = point(first_line.end_x, start_y);
        let curve_height = point(Pixels::ZERO, self.corner_radius);
        let curve_width = |start_x: Pixels, end_x: Pixels| {
            let max = (end_x - start_x) / 2.;
            point(if max < self.corner_radius { max } else { self.corner_radius }, Pixels::ZERO)
        };
        let rounded = self.corner_radius > Pixels::ZERO;
        let top_curve_width = curve_width(first_line.start_x, first_line.end_x);
        let mut builder = PathBuilder::fill();
        builder.move_to(first_top_right - top_curve_width);
        builder.curve_to(first_top_right + curve_height, first_top_right);

        let mut iter = lines.iter().enumerate().peekable();
        while let Some((ix, line)) = iter.next() {
            let bottom_right = point(line.end_x, start_y + (ix + 1) as f32 * self.line_height);
            if let Some((_, next_line)) = iter.peek() {
                let next_top_right = point(next_line.end_x, bottom_right.y);
                match next_top_right.x.partial_cmp(&bottom_right.x).unwrap_or(Ordering::Equal) {
                    Ordering::Equal => builder.line_to(bottom_right),
                    Ordering::Less => {
                        let curve_width = curve_width(next_top_right.x, bottom_right.x);
                        builder.line_to(bottom_right - curve_height);
                        if rounded {
                            builder.curve_to(bottom_right - curve_width, bottom_right);
                        }
                        builder.line_to(next_top_right + curve_width);
                        if rounded {
                            builder.curve_to(next_top_right + curve_height, next_top_right);
                        }
                    }
                    Ordering::Greater => {
                        let curve_width = curve_width(bottom_right.x, next_top_right.x);
                        builder.line_to(bottom_right - curve_height);
                        if rounded {
                            builder.curve_to(bottom_right + curve_width, bottom_right);
                        }
                        builder.line_to(next_top_right - curve_width);
                        if rounded {
                            builder.curve_to(next_top_right + curve_height, next_top_right);
                        }
                    }
                }
            } else {
                let curve_width = curve_width(line.start_x, line.end_x);
                builder.line_to(bottom_right - curve_height);
                if rounded {
                    builder.curve_to(bottom_right - curve_width, bottom_right);
                }
                let bottom_left = point(line.start_x, bottom_right.y);
                builder.line_to(bottom_left + curve_width);
                if rounded {
                    builder.curve_to(bottom_left - curve_height, bottom_left);
                }
            }
        }

        if first_line.start_x > last_line.start_x {
            let curve_width = curve_width(last_line.start_x, first_line.start_x);
            let second_top_left = point(last_line.start_x, start_y + self.line_height);
            builder.line_to(second_top_left + curve_height);
            if rounded {
                builder.curve_to(second_top_left + curve_width, second_top_left);
            }
            let first_bottom_left = point(first_line.start_x, second_top_left.y);
            builder.line_to(first_bottom_left - curve_width);
            if rounded {
                builder.curve_to(first_bottom_left - curve_height, first_bottom_left);
            }
        }
        builder.line_to(first_top_left + curve_height);
        if rounded {
            builder.curve_to(first_top_left + top_curve_width, first_top_left);
        }
        builder.line_to(first_top_right - top_curve_width);
        if let Ok(path) = builder.build() {
            window.paint_path(path, self.color);
        }
    }
}

pub struct TerminalElement {
    terminal: Entity<Terminal>,
    view: Entity<TerminalView>,
    focus: FocusHandle,
    focused: bool,
    cursor_visible: bool,
    interactivity: Interactivity,
}

impl InteractiveElement for TerminalElement {
    fn interactivity(&mut self) -> &mut Interactivity {
        &mut self.interactivity
    }
}

impl StatefulInteractiveElement for TerminalElement {}

impl TerminalElement {
    pub fn new(
        terminal: Entity<Terminal>,
        view: Entity<TerminalView>,
        focus: FocusHandle,
        focused: bool,
        cursor_visible: bool,
    ) -> TerminalElement {
        TerminalElement {
            terminal,
            view,
            focused,
            focus: focus.clone(),
            cursor_visible,
            interactivity: Default::default(),
        }
        .track_focus(&focus)
    }

    pub fn layout_grid<'a>(
        grid: impl Iterator<Item = &'a IndexedCell>,
        text_style: &TextStyle,
        palette: &Palette,
    ) -> (Vec<LayoutRect>, Vec<BatchedTextRun>, Vec<BlockElementLayoutRect>) {
        let estimated_cells = grid.size_hint().0;
        let mut batched_runs = Vec::with_capacity(estimated_cells / 10);
        let mut block_element_regions = Vec::new();
        let mut background_regions: Vec<BackgroundRegion> = Vec::with_capacity(estimated_cells / 20);
        let mut current_batch: Option<BatchedTextRun> = None;

        let mut display_line = -1;
        let mut last_line = None;
        let mut previous_cell_had_extras = false;
        for indexed in grid {
            // Sang dòng mới: đóng đoạn đang gom.
            if last_line != Some(indexed.point.line) {
                last_line = Some(indexed.point.line);
                display_line += 1;
                if let Some(batch) = current_batch.take() {
                    batched_runs.push(batch);
                }
                previous_cell_had_extras = false;
            }

            let point = indexed.point;
            let cell = &indexed.cell;
            let mut fg = cell.fg;
            let mut bg = cell.bg;
            if cell.flags.contains(Flags::INVERSE) {
                mem::swap(&mut fg, &mut bg);
            }

            if !is_default_background(bg) {
                let color = convert_color(&bg, palette);
                let col = point.column.0 as i32;
                if let Some(last) = background_regions.last_mut()
                    && last.color == color
                    && last.start_line == display_line
                    && last.end_line == display_line
                    && last.end_col + 1 == col
                {
                    last.end_col = col;
                } else {
                    background_regions.push(BackgroundRegion::new(display_line, col, color));
                }
            }

            // Ô thứ hai của ký tự rộng chỉ là chỗ giữ.
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            // Bỏ dấu cách theo sau ô có ký tự ghép (chuỗi biến thể emoji).
            if cell.c == ' ' && previous_cell_had_extras {
                previous_cell_had_extras = false;
                continue;
            }
            previous_cell_had_extras = matches!(cell.zerowidth(), Some(chars) if !chars.is_empty());

            if is_blank(cell) {
                continue;
            }
            let cell_style = cell_style(cell, fg, palette, text_style);
            let cell_point = LayoutPoint::new(display_line, point.column.0 as i32);
            if collect_block_element_regions(cell_point, cell.c, cell_style.color, &mut block_element_regions) {
                if let Some(batch) = current_batch.take() {
                    batched_runs.push(batch);
                }
                continue;
            }

            let zero_width_chars = cell.zerowidth();
            if let Some(batch) = current_batch.as_mut()
                && batch.can_append(&cell_style)
                && batch.start_point.line == cell_point.line
                && batch.start_point.column + batch.cell_count as i32 == cell_point.column
            {
                batch.append_char(cell.c);
                if let Some(chars) = zero_width_chars {
                    batch.append_zero_width_chars(chars);
                }
            } else {
                if let Some(batch) = current_batch.take() {
                    batched_runs.push(batch);
                }
                let mut batch =
                    BatchedTextRun::new_from_char(cell_point, cell.c, cell_style, text_style.font_size);
                if let Some(chars) = zero_width_chars {
                    batch.append_zero_width_chars(chars);
                }
                current_batch = Some(batch);
            }
        }
        if let Some(batch) = current_batch {
            batched_runs.push(batch);
        }

        let mut rects = Vec::new();
        for region in merge_background_regions(background_regions) {
            for line in region.start_line..=region.end_line {
                rects.push(LayoutRect {
                    point: LayoutPoint::new(line, region.start_col),
                    num_of_cells: (region.end_col - region.start_col + 1) as usize,
                    color: region.color,
                });
            }
        }
        let block_element_rects = merge_background_regions(block_element_regions)
            .into_iter()
            .map(|region| BlockElementLayoutRect {
                point: LayoutPoint::new(region.start_line, region.start_col),
                num_of_columns: (region.end_col - region.start_col + 1) as usize,
                num_of_lines: (region.end_line - region.start_line + 1) as usize,
                color: region.color,
            })
            .collect();
        (rects, batched_runs, block_element_rects)
    }

    fn register_mouse_listeners(&mut self, hitbox: &Hitbox, window: &mut Window) {
        let focus = self.focus.clone();
        let terminal = self.terminal.clone();

        self.interactivity.on_mouse_down(MouseButton::Left, {
            let terminal = terminal.clone();
            let focus = focus.clone();
            move |e, window, cx| {
                window.focus(&focus, cx);
                terminal.update(cx, |terminal, cx| {
                    terminal.mouse_down(e, cx);
                    cx.notify();
                })
            }
        });

        window.on_mouse_event({
            let terminal = self.terminal.clone();
            let hitbox = hitbox.clone();
            let focus = focus.clone();
            move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if e.pressed_button.is_some() && !cx.has_active_drag() && focus.is_focused(window) {
                    let hovered = hitbox.is_hovered(window);
                    terminal.update(cx, |terminal, cx| {
                        // Đang chọn chữ thì vẫn theo dù chuột đã ra ngoài cửa sổ.
                        if terminal.content.selection.is_some() || hovered {
                            terminal.mouse_drag(e, hitbox.bounds, cx);
                            cx.notify();
                        }
                    })
                }
                if hitbox.is_hovered(window) {
                    terminal.update(cx, |terminal, _| terminal.mouse_move(e));
                }
            }
        });

        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            self.interactivity.on_mouse_up(button, {
                let terminal = terminal.clone();
                let focus = focus.clone();
                move |event, window, cx| {
                    if !focus.is_focused(window) {
                        return;
                    }
                    if button != MouseButton::Left
                        && !terminal.read(cx).content.mode.intersects(TermMode::MOUSE_MODE)
                    {
                        return;
                    }
                    terminal.update(cx, |terminal, cx| {
                        terminal.mouse_up(event, cx);
                        cx.notify();
                    });
                }
            });
        }
        for button in [MouseButton::Middle, MouseButton::Right] {
            self.interactivity.on_mouse_down(button, {
                let terminal = terminal.clone();
                let focus = focus.clone();
                let view = self.view.downgrade();
                move |event, window, cx| {
                    // Chuột phải: menu, trừ khi app trong terminal nhận chuột (Shift+chuột phải
                    // thì vẫn ra menu), như Zed.
                    if button == MouseButton::Right
                        && !terminal.read(cx).mouse_mode(event.modifiers.shift)
                    {
                        window.focus(&focus, cx);
                        view.update(cx, |view, cx| view.deploy_menu(event.position, cx)).ok();
                        return;
                    }
                    window.focus(&focus, cx);
                    terminal.update(cx, |terminal, cx| {
                        terminal.mouse_down(event, cx);
                        cx.notify();
                    });
                }
            });
        }

        self.interactivity.on_scroll({
            let view = self.view.downgrade();
            move |e, _window, cx| {
                view.update(cx, |view, cx| {
                    view.scroll_wheel(e, cx);
                    cx.notify();
                })
                .ok();
            }
        });
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = LayoutState;

    fn id(&self) -> Option<ElementId> {
        self.interactivity.element_id.clone()
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let layout_id =
            self.interactivity.request_layout(global_id, inspector_id, window, cx, |mut style, window, cx| {
                style.size.width = relative(1.).into();
                style.size.height = relative(1.).into();
                window.request_layout(style, None, cx)
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.interactivity.prepaint(
            global_id,
            inspector_id,
            bounds,
            bounds.size,
            window,
            cx,
            |_, _, hitbox, window, cx| {
                let hitbox = hitbox.expect("phần tử terminal luôn có hitbox");
                let view = self.view.read(cx);
                let config = view.config.clone();
                let palette = view.palette().clone();
                let font_size = px(view.font_size());

                let text_style = TextStyle {
                    font_family: config.font_family.clone(),
                    font_features: FontFeatures::disable_ligatures(),
                    font_weight: FontWeight(config.font_weight),
                    font_fallbacks: (!config.font_fallbacks.is_empty()).then(|| {
                        FontFallbacks::from_fonts(
                            config.font_fallbacks.iter().map(|f| f.to_string()).collect(),
                        )
                    }),
                    font_size: font_size.into(),
                    font_style: FontStyle::Normal,
                    line_height: px(config.line_height).into(),
                    background_color: Some(palette.ansi_background),
                    white_space: WhiteSpace::Normal,
                    color: palette.foreground,
                    ..Default::default()
                };

                let text_system = cx.text_system();
                let font_id = text_system.resolve_font(&text_style.font());
                let line_height = match config.font_line_spacing {
                    // Như Konsole: cao bằng chính font (trên + dưới đường chân chữ), làm tròn.
                    Some(spacing) => {
                        let ascent = f32::from(text_system.ascent(font_id, font_size));
                        let descent = f32::from(text_system.descent(font_id, font_size)).abs();
                        (ascent + descent).round() + spacing
                    }
                    None => f32::from(font_size) * config.line_height,
                };
                let cell_width = text_system
                    .advance(font_id, font_size, 'm')
                    .map(|s| s.width)
                    .unwrap_or(font_size * 0.6);

                // Chừa một ô bên trái như Zed, hay lề của profile Konsole.
                let gutter = config.margin.map_or(cell_width, px);
                let mut area = bounds.size;
                area.width -= gutter;
                if area.width < cell_width * 2.0 {
                    area.width = cell_width * 2.0;
                }
                let mut origin = bounds.origin;
                origin.x += gutter;

                // Chiều cao làm tròn theo số dòng (tính bằng điểm ảnh thật); phần dư đẩy lên trên khi
                // chữ đang bám đáy (màn hình phụ, hoặc dòng cuối có chữ) để dòng đang gõ sát mép dưới.
                let content = &self.terminal.read(cx).content;
                let should_anchor_to_bottom = content.mode.contains(TermMode::ALT_SCREEN)
                    || (content.scrolled_to_bottom && content.bottom_row_occupied);
                let scale_factor = window.scale_factor();
                let line_height_device_px = (line_height * scale_factor).round().max(1.0) as i32;
                let available_height_device_px =
                    (f32::from(area.height) * scale_factor).floor().max(0.0) as i32;
                let rows = ((available_height_device_px / line_height_device_px) as usize).max(1);
                let snapped_height_device_px = rows as i32 * line_height_device_px;
                let padding_device_px = (available_height_device_px - snapped_height_device_px).max(0);
                area.height = px(snapped_height_device_px as f32 / scale_factor.max(1.0));
                if should_anchor_to_bottom {
                    origin.y += px(padding_device_px as f32 / scale_factor.max(1.0));
                }
                let snap_px =
                    |value: Pixels| Pixels::from((f32::from(value) * scale_factor).floor() / scale_factor);
                origin.x = snap_px(origin.x);
                origin.y = snap_px(origin.y);

                let dimensions = TermBounds {
                    cell_width,
                    line_height: px(line_height),
                    bounds: Bounds { origin, size: area },
                };

                self.terminal.update(cx, |terminal, cx| {
                    terminal.set_size(dimensions);
                    terminal.sync(cx);
                });

                let terminal = self.terminal.read(cx);
                let content = &terminal.content;
                let display_offset = content.display_offset;
                // Đang tìm kiếm: mọi chỗ khớp tô vàng nhạt, chỗ đang đứng (vùng chọn) vàng đậm hơn.
                let match_base = palette.ansi[11];
                let match_color = Hsla { a: 0.25, ..match_base };
                let selection_color = if content.search_active {
                    Hsla { a: 0.55, ..match_base }
                } else {
                    palette.selection
                };
                let selection = content.selection.map(|s| (s, selection_color));
                let search_matches = content
                    .search_matches
                    .iter()
                    .map(|m| SelectionRange::new(*m.start(), *m.end(), false))
                    .collect();
                let (rects, batched_text_runs, block_element_rects) =
                    TerminalElement::layout_grid(content.cells.iter(), &text_style, &palette);

                // Con trỏ. Khung con trỏ cũng dùng để đặt ô gõ IME nên tính cả khi không vẽ.
                let cursor_line = content.cursor_point.line.0 + display_offset as i32;
                let cursor_col = content.cursor_point.column.0;
                let cursor_char = content.cursor_char;
                let cursor_text = {
                    let text = cursor_char.to_string();
                    let len = text.len();
                    window.text_system().shape_line(
                        text.into(),
                        font_size,
                        &[TextRun {
                            len,
                            font: text_style.font(),
                            color: palette.ansi_background,
                            ..Default::default()
                        }],
                        None,
                    )
                };
                let cursor_width = if cursor_char.is_whitespace() {
                    dimensions.cell_width
                } else {
                    cursor_text.width.max(dimensions.cell_width)
                };
                let ime_cursor_bounds = (cursor_line >= 0 && cursor_line < dimensions.num_lines() as i32)
                    .then(|| Bounds {
                        origin: point(
                            (cursor_col as f32 * dimensions.cell_width).floor(),
                            (cursor_line as f32 * dimensions.line_height).floor(),
                        ),
                        size: size(cursor_width.ceil(), dimensions.line_height),
                    });
                let focused = self.focused;
                let cursor = if content.cursor_shape == CursorShape::Hidden {
                    None
                } else {
                    let shape = content.cursor_shape;
                    ime_cursor_bounds.map(move |bounds| {
                        let (kind, text) = match shape {
                            _ if !focused => (CursorKind::Hollow, None),
                            CursorShape::Block => (CursorKind::Block, Some(cursor_text)),
                            CursorShape::Underline => (CursorKind::Underline, None),
                            CursorShape::Beam => (CursorKind::Bar, None),
                            _ => (CursorKind::Hollow, None),
                        };
                        CursorLayout {
                            origin: bounds.origin,
                            block_width: bounds.size.width,
                            line_height: bounds.size.height,
                            color: palette.cursor,
                            kind,
                            block_text: text,
                        }
                    })
                };

                LayoutState {
                    hitbox,
                    batched_text_runs,
                    block_element_rects,
                    rects,
                    selection,
                    search_matches,
                    match_color,
                    cursor,
                    ime_cursor_bounds,
                    background_color: palette.background,
                    dimensions,
                    display_offset,
                    base_text_style: text_style,
                    rounded_selection: config.rounded_selection,
                }
            },
        )
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let origin = layout.dimensions.bounds.origin;
            let scale_factor = window.scale_factor();
            let snap_px = |value: Pixels| Pixels::from((f32::from(value) * scale_factor).floor() / scale_factor);
            let origin = point(snap_px(origin.x), snap_px(origin.y));

            // Ở ô mật khẩu, chữ đang gõ dở là một phần mật khẩu: không vẽ (gửi vào PTY thì vẫn như thường).
            let marked_text =
                self.view.read(cx).ime.clone().filter(|_| !self.terminal.read(cx).at_password_prompt());
            let input_handler = TerminalInputHandler {
                view: self.view.clone(),
                cursor_bounds: layout.ime_cursor_bounds.map(|bounds| bounds + origin),
            };

            self.register_mouse_listeners(&layout.hitbox, window);
            window.set_cursor_style(gpui::CursorStyle::IBeam, &layout.hitbox);

            let cursor = layout.cursor.take();
            self.interactivity.paint(global_id, inspector_id, bounds, Some(&layout.hitbox), window, cx, |_, window, cx| {
                window.handle_input(&self.focus, input_handler, cx);

                for rect in &layout.rects {
                    rect.paint(origin, &layout.dimensions, window);
                }

                let corner_radius = if layout.rounded_selection {
                    0.15 * layout.dimensions.line_height
                } else {
                    Pixels::ZERO
                };
                for range in &layout.search_matches {
                    if let Some((start_y, lines)) = to_highlighted_range_lines(range, layout, origin) {
                        HighlightedRange {
                            start_y,
                            line_height: layout.dimensions.line_height,
                            lines,
                            color: layout.match_color,
                            corner_radius,
                        }
                        .paint(window);
                    }
                }
                if let Some((range, color)) = layout.selection
                    && let Some((start_y, lines)) = to_highlighted_range_lines(&range, layout, origin)
                {
                    HighlightedRange {
                        start_y,
                        line_height: layout.dimensions.line_height,
                        lines,
                        color,
                        corner_radius,
                    }
                    .paint(window);
                }

                for batch in &layout.batched_text_runs {
                    batch.paint(origin, &layout.dimensions, window, cx);
                }
                for rect in &layout.block_element_rects {
                    rect.paint(origin, &layout.dimensions, window);
                }

                // Chữ đang gõ dở bằng bộ gõ (IME): vẽ đè lên chỗ con trỏ, gạch chân.
                if let Some(text) = &marked_text
                    && !text.is_empty()
                    && let Some(ime_bounds) = layout.ime_cursor_bounds
                {
                    let ime_position = (ime_bounds + origin).origin;
                    let style = &layout.base_text_style;
                    let shaped = window.text_system().shape_line(
                        text.clone().into(),
                        style.font_size.to_pixels(window.rem_size()),
                        &[TextRun {
                            len: text.len(),
                            font: style.font(),
                            color: style.color,
                            underline: Some(UnderlineStyle {
                                color: Some(style.color),
                                thickness: px(1.0),
                                wavy: false,
                            }),
                            ..Default::default()
                        }],
                        None,
                    );
                    window.paint_quad(fill(
                        Bounds::new(ime_position, size(shaped.width, layout.dimensions.line_height)),
                        layout.background_color,
                    ));
                    let _ = shaped.paint(ime_position, layout.dimensions.line_height, TextAlign::Left, None, window, cx);
                }

                if self.cursor_visible
                    && marked_text.is_none()
                    && let Some(cursor) = &cursor
                {
                    cursor.paint(origin, window, cx);
                }
            });
        });
    }
}

struct TerminalInputHandler {
    view: Entity<TerminalView>,
    cursor_bounds: Option<Bounds<Pixels>>,
}

impl InputHandler for TerminalInputHandler {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        // Luôn trả về một vùng chọn để bộ gõ biết chỗ đặt khung gợi ý, kể cả trong vim, htop...
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<std::ops::Range<usize>> {
        self.view.read(cx).marked_text_range()
    }

    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.view.update(cx, |view, cx| {
            view.clear_marked_text(cx);
            view.commit_text(text, cx);
        });
        window.invalidate_character_coordinates();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        new_text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.view.update(cx, |view, cx| view.set_marked_text(new_text.to_string(), cx));
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        self.view.update(cx, |view, cx| view.clear_marked_text(cx));
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let cell_width = self.view.read(cx).terminal.read(cx).content.bounds.cell_width;
        let mut bounds = self.cursor_bounds?;
        bounds.origin.x += cell_width * range_utf16.start as f32;
        Some(bounds)
    }

    fn character_index_for_point(&mut self, _: GpuiPoint<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }

    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}

fn is_default_background(color: Color) -> bool {
    matches!(color, Color::Named(NamedColor::Background))
}

fn is_blank(cell: &Cell) -> bool {
    cell.c == ' '
        && is_default_background(cell.bg)
        && cell.hyperlink().is_none()
        && !cell.flags.intersects(Flags::ALL_UNDERLINES | Flags::INVERSE | Flags::STRIKEOUT)
}

/// Màu 2, 8 hoặc 24 bit → màu GPUI theo theme (tên màu ANSI lấy từ theme như Zed).
pub fn convert_color(color: &Color, palette: &Palette) -> Hsla {
    match color {
        Color::Named(named) => color_at_index(*named as usize, palette),
        Color::Spec(rgb) => crate::term::rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => color_at_index(*i as usize, palette),
    }
}

/// Kiểu chữ của một ô (đậm, nghiêng, mờ, gạch chân, gạch ngang), như Zed.
fn cell_style(cell: &Cell, fg: Color, palette: &Palette, text_style: &TextStyle) -> TextRun {
    let faint = cell.flags.intersects(Flags::DIM);
    let fg = match (faint && palette.faint, fg) {
        // Như Konsole: chữ mờ dùng màu mờ của bảng màu (ColorNFaint, ForegroundFaint).
        (true, Color::Named(n)) if (n as usize) < 8 => palette.dim[n as usize],
        (true, Color::Indexed(i)) if i < 8 => palette.dim[i as usize],
        (true, Color::Named(NamedColor::Foreground)) => palette.dim_foreground,
        _ => {
            let mut c = convert_color(&fg, palette);
            if faint {
                c.a *= 0.7;
            }
            c
        }
    };
    let underline = (cell.flags.intersects(Flags::ALL_UNDERLINES) || cell.hyperlink().is_some())
        .then(|| UnderlineStyle {
            color: Some(fg),
            thickness: Pixels::from(1.0),
            wavy: cell.flags.contains(Flags::UNDERCURL),
        });
    let strikethrough = cell
        .flags
        .intersects(Flags::STRIKEOUT)
        .then(|| StrikethroughStyle { color: Some(fg), thickness: Pixels::from(1.0) });
    let weight = if cell.flags.intersects(Flags::BOLD) {
        FontWeight::BOLD
    } else {
        text_style.font_weight
    };
    let style = if cell.flags.intersects(Flags::ITALIC) {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    TextRun {
        len: cell.c.len_utf8(),
        color: fg,
        background_color: None,
        font: Font { weight, style, ..text_style.font() },
        underline,
        strikethrough,
    }
}

fn sextant_char_to_filled_bits(ch: char) -> Option<u8> {
    let offset = (ch as u32).checked_sub(0x1FB00)?;
    if offset > 0x3B {
        return None;
    }
    Some((offset + 1 + u32::from(offset >= 20) + u32::from(offset >= 40)) as u8)
}

fn quadrant_char_to_filled_bits(ch: char) -> Option<u8> {
    Some(match ch {
        '▘' => 0b0001,
        '▝' => 0b0010,
        '▖' => 0b0100,
        '▗' => 0b1000,
        '▚' => 0b1001,
        '▞' => 0b0110,
        '▛' => 0b0111,
        '▜' => 0b1011,
        '▙' => 0b1101,
        '▟' => 0b1110,
        _ => return None,
    })
}

/// (cột, dòng, số cột, số dòng) trên lưới con của các ký tự khối chỉ gồm một hình chữ nhật.
fn block_char_to_rect(ch: char) -> Option<(i32, i32, i32, i32)> {
    let codepoint = ch as u32;
    Some(match codepoint {
        0x2580 => (0, 0, 8, 12),
        0x2581..=0x2588 => {
            let eighths = (codepoint - 0x2580) as i32;
            (0, 24 - eighths * 3, 8, eighths * 3)
        }
        0x2589..=0x258F => (0, 0, (0x2590 - codepoint) as i32, 24),
        0x2590 => (4, 0, 4, 24),
        0x2594 => (0, 0, 8, 3),
        0x2595 => (7, 0, 1, 24),
        _ => return None,
    })
}

fn shade_char_to_opacity(ch: char) -> Option<f32> {
    match ch {
        '░' => Some(0.25),
        '▒' => Some(0.5),
        '▓' => Some(0.75),
        _ => None,
    }
}

fn collect_block_element_regions(
    point: LayoutPoint,
    ch: char,
    color: Hsla,
    regions: &mut Vec<BackgroundRegion>,
) -> bool {
    if let Some((column, line, columns, lines)) = block_char_to_rect(ch) {
        push_block_element_region(point, column, line, columns, lines, color, regions);
        return true;
    }
    if let Some(filled) = quadrant_char_to_filled_bits(ch) {
        for row in 0..2 {
            for column in 0..2 {
                if filled & (1 << (row * 2 + column)) != 0 {
                    push_block_element_region(point, column * 4, row * 12, 4, 12, color, regions);
                }
            }
        }
        return true;
    }
    if let Some(filled) = sextant_char_to_filled_bits(ch) {
        for row in 0..3 {
            for column in 0..2 {
                if filled & (1 << (row * 2 + column)) != 0 {
                    push_block_element_region(point, column * 4, row * 8, 4, 8, color, regions);
                }
            }
        }
        return true;
    }
    if let Some(opacity) = shade_char_to_opacity(ch) {
        push_block_element_region(point, 0, 0, 8, 24, color.opacity(opacity), regions);
        return true;
    }
    false
}

fn push_block_element_region(
    point: LayoutPoint,
    column: i32,
    line: i32,
    num_of_columns: i32,
    num_of_lines: i32,
    color: Hsla,
    regions: &mut Vec<BackgroundRegion>,
) {
    let start_line = point.line * BLOCK_SUBCELL_LINES + line;
    let start_col = point.column * BLOCK_SUBCELL_COLUMNS + column;
    let end_line = start_line + num_of_lines - 1;
    let end_col = start_col + num_of_columns - 1;
    if let Some(last) = regions.last_mut()
        && last.color == color
        && last.start_line == start_line
        && last.end_line == end_line
        && last.end_col + 1 == start_col
    {
        last.end_col = end_col;
        return;
    }
    regions.push(BackgroundRegion { start_line, start_col, end_line, end_col, color });
}

/// Vùng chọn (toạ độ lưới, có thể âm khi đang cuộn) → các đoạn ngang theo điểm ảnh trên màn hình.
fn to_highlighted_range_lines(
    range: &SelectionRange,
    layout: &LayoutState,
    origin: GpuiPoint<Pixels>,
) -> Option<(Pixels, Vec<HighlightedRangeLine>)> {
    let display_offset = i32::try_from(layout.display_offset).unwrap_or(i32::MAX);
    let start: Point = range.start;
    let end: Point = range.end;
    let unclamped_start_line = start.line.0.saturating_add(display_offset);
    let unclamped_end_line = end.line.0.saturating_add(display_offset);
    let num_lines = layout.dimensions.num_lines() as i32;
    if unclamped_end_line < 0 || unclamped_start_line > num_lines {
        return None;
    }
    let clamped_start_line = unclamped_start_line.max(0) as usize;
    let clamped_end_line = unclamped_end_line.min(num_lines) as usize;
    let start_y = origin.y + clamped_start_line as f32 * layout.dimensions.line_height;

    let mut lines = Vec::new();
    for line in clamped_start_line..=clamped_end_line {
        let mut line_start = 0;
        let mut line_end = layout.dimensions.num_columns();
        if line == clamped_start_line && unclamped_start_line >= 0 {
            line_start = start.column.0;
        }
        if line == clamped_end_line && unclamped_end_line <= num_lines {
            line_end = end.column.0 + 1;
        }
        lines.push(HighlightedRangeLine {
            start_x: origin.x + line_start as f32 * layout.dimensions.cell_width,
            end_x: origin.x + line_end as f32 * layout.dimensions.cell_width,
        });
    }
    Some((start_y, lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::index::{Column, Line};

    fn palette() -> Palette {
        crate::config::Config::load().dark
    }

    fn cells(rows: &[&str]) -> Vec<IndexedCell> {
        let mut out = Vec::new();
        for (line, text) in rows.iter().enumerate() {
            for (col, c) in text.chars().enumerate() {
                let mut cell = Cell::default();
                cell.c = c;
                out.push(IndexedCell { point: Point::new(Line(line as i32), Column(col)), cell });
            }
        }
        out
    }

    fn style() -> TextStyle {
        TextStyle { font_size: px(15.).into(), ..Default::default() }
    }

    #[test]
    fn same_style_cells_batch_into_one_run_per_word() {
        let grid = cells(&["ab  cd", "ef"]);
        let (rects, runs, blocks) = TerminalElement::layout_grid(grid.iter(), &style(), &palette());
        assert!(rects.is_empty() && blocks.is_empty());
        let texts: Vec<_> = runs.iter().map(|r| (r.start_point.line, r.start_point.column, r.text.as_str())).collect();
        assert_eq!(texts, vec![(0, 0, "ab"), (0, 4, "cd"), (1, 0, "ef")]);
    }

    #[test]
    fn backgrounds_merge_and_full_blocks_become_rects() {
        let mut grid = cells(&["████", "xy"]);
        for c in grid.iter_mut().filter(|c| c.point.line.0 == 1) {
            c.cell.bg = Color::Named(NamedColor::Red);
        }
        let (rects, runs, blocks) = TerminalElement::layout_grid(grid.iter(), &style(), &palette());
        // Bốn ô █ liền nhau gộp thành một hình chữ nhật trên lưới con.
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].num_of_columns, 32);
        assert_eq!(blocks[0].num_of_lines, 24);
        // Nền đỏ của hai ô gộp thành một.
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0].num_of_cells, 2);
        assert_eq!(runs.len(), 1);
    }

    #[test]
    fn wide_char_spacers_are_skipped() {
        let mut grid = cells(&["界 a"]);
        grid[1].cell.flags.insert(Flags::WIDE_CHAR_SPACER);
        let (_, runs, _) = TerminalElement::layout_grid(grid.iter(), &style(), &palette());
        let texts: Vec<_> = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["界", "a"]);
    }
}
