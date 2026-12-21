use alloc::vec::Vec;
use skrifa::{
    instance::{NormalizedCoord, Size},
    outline::{
        Engine, GlyphStyles, HintingInstance, HintingMode, HintingOptions, LcdLayout,
        OutlineGlyphCollection, OutlineGlyphFormat, SmoothMode, Target,
    },
};

/// We keep this small to enable a simple LRU cache with a linear
/// search. Regenerating hinting data is low to medium cost so it's fine
/// to redo it occasionally.
const MAX_CACHED_HINT_INSTANCES: usize = 8;

pub(crate) struct HintingKey<'a> {
    pub id: [u64; 2],
    pub outlines: &'a OutlineGlyphCollection<'a>,
    pub size: Size,
    pub coords: &'a [NormalizedCoord],
}

impl<'a> HintingKey<'a> {
    fn new_instance(&self, options: HintingOptions) -> Option<HintingInstance> {
        HintingInstance::new(self.outlines, self.size, self.coords, options).ok()
    }
}

/// tre-term: hinting dọc cho mọi font (bộ tự nắn nét của Skrifa, kiểu Light: chỉ nắn theo chiều dọc,
/// như `hintslight` của FreeType), thay cho `HintingMode::Smooth { lcd_subpixel: Horizontal }` của
/// swash gốc. Kiểu gốc chọn bộ chạy lệnh TrueType khi font có bảng `prep`, kể cả font không có lệnh
/// nắn nét nào mà chỉ có `prep` 7 byte của `gftools fix-unhinted` (RobotoMono Nerd Font, Google Sans):
/// bộ chạy lệnh không có gì để chạy nên chữ ra như không nắn nét, nét ngang mờ hai điểm ảnh. Bộ tự
/// nắn nét chỉ dời điểm theo chiều dọc nên khoảng cách chữ và vị trí lẻ của GPUI giữ nguyên.
const LIGHT_TARGET: Target = Target::Smooth {
    mode: SmoothMode::Light,
    symmetric_rendering: true,
    preserve_linear_metrics: true,
};

/// Số font tối đa giữ `FontInfo`. Tính lại một font là việc cỡ 0,1 đến 0,3 ms (đo trên RobotoMono
/// Nerd Font và Noto Sans/Serif CJK), nên giữ ít cũng đủ.
const MAX_CACHED_FONTS: usize = 16;

/// Thứ tính một lần cho mỗi font (không đổi theo cỡ chữ hay toạ độ biến thiên).
struct FontInfo {
    id: [u64; 2],
    /// Font "tricky" (MingLiU, PMingLiU, DFKai-SB…, FT_FACE_FLAG_TRICKY): nét vẽ chỉ đúng khi chạy lệnh
    /// TrueType. `require_interpreter()` chậm (đọc bảng name, có thể tính checksum) nên phải nhớ.
    tricky: bool,
    /// Kiểu nét của từng glyph cho bộ tự nắn nét (duyệt cmap và GSUB cả font); `None` với font tricky.
    styles: Option<GlyphStyles>,
    serial: u64,
}

/// Chọn bộ nắn nét. Font tricky giữ đúng kiểu của swash gốc (`HintingMode::Smooth` kiểu LCD ngang,
/// tức `Engine::AutoFallback`, chọn bộ chạy lệnh cho chúng) để glyph không vỡ; font khác dùng bộ tự
/// nắn nét kiểu Light với `styles` đã tính sẵn để skrifa khỏi dựng lại cho mỗi instance.
fn options_for(tricky: bool, styles: Option<GlyphStyles>) -> HintingOptions {
    if tricky {
        HintingMode::Smooth { lcd_subpixel: Some(LcdLayout::Horizontal), preserve_linear_metrics: true }
            .into()
    } else {
        HintingOptions { engine: Engine::Auto(styles), target: LIGHT_TARGET }
    }
}

/// Tìm `FontInfo` của font `id`; chưa có thì gọi `compute` (đúng một lần) rồi nhớ, đầy thì bỏ mục
/// dùng lâu nhất. Trả về chỉ số mục.
fn find_font_info(
    infos: &mut Vec<FontInfo>,
    serial: &mut u64,
    id: [u64; 2],
    compute: impl FnOnce() -> (bool, Option<GlyphStyles>),
) -> usize {
    *serial += 1;
    if let Some(ix) = infos.iter().position(|i| i.id == id) {
        infos[ix].serial = *serial;
        return ix;
    }
    let (tricky, styles) = compute();
    let info = FontInfo { id, tricky, styles, serial: *serial };
    if infos.len() < MAX_CACHED_FONTS {
        infos.push(info);
        infos.len() - 1
    } else {
        let ix = (0..infos.len()).min_by_key(|&i| infos[i].serial).unwrap_or(0);
        infos[ix] = info;
        ix
    }
}

#[derive(Default)]
pub(super) struct HintingCache {
    // Split caches because the instance type can reuse internal memory when
    // reconfigured for the same format.
    glyf_entries: Vec<HintingEntry>,
    cff_entries: Vec<HintingEntry>,
    other_entries: Vec<HintingEntry>,
    serial: u64,
    fonts: Vec<FontInfo>,
    font_serial: u64,
}

impl HintingCache {
    pub(super) fn get(&mut self, key: &HintingKey) -> Option<&HintingInstance> {
        let entries = match key.outlines.format()? {
            OutlineGlyphFormat::Glyf => &mut self.glyf_entries,
            OutlineGlyphFormat::Cff | OutlineGlyphFormat::Cff2 => &mut self.cff_entries,
            #[allow(unreachable_patterns)]
            _ => &mut self.other_entries,
        };
        let font_ix = find_font_info(&mut self.fonts, &mut self.font_serial, key.id, || {
            if key.outlines.require_interpreter() {
                (true, None)
            } else {
                (false, Some(GlyphStyles::new(key.outlines)))
            }
        });
        let font = &self.fonts[font_ix];
        let options = options_for(font.tricky, font.styles.clone());
        let (entry_ix, is_current) = find_hinting_entry(entries, key, &options)?;
        let entry = entries.get_mut(entry_ix)?;
        self.serial += 1;
        entry.serial = self.serial;
        if !is_current {
            entry.id = key.id;
            entry.size = key.size;
            entry.coords.clear();
            entry.coords.extend_from_slice(key.coords);
            entry
                .instance
                .reconfigure(key.outlines, key.size, key.coords, options)
                .ok()?;
        }
        Some(&entry.instance)
    }
}

struct HintingEntry {
    id: [u64; 2],
    size: Size,
    coords: Vec<NormalizedCoord>,
    instance: HintingInstance,
    serial: u64,
}

fn find_hinting_entry(
    entries: &mut Vec<HintingEntry>,
    key: &HintingKey,
    options: &HintingOptions,
) -> Option<(usize, bool)> {
    let mut found_serial = u64::MAX;
    let mut found_index = 0;
    for (ix, entry) in entries.iter().enumerate() {
        if entry.id == key.id && entry.size == key.size && entry.coords == key.coords {
            return Some((ix, true));
        }
        if entry.serial < found_serial {
            found_serial = entry.serial;
            found_index = ix;
        }
    }
    if entries.len() < MAX_CACHED_HINT_INSTANCES {
        let instance = key.new_instance(options.clone())?;
        let ix = entries.len();
        entries.push(HintingEntry {
            id: key.id,
            size: key.size,
            coords: key.coords.to_vec(),
            instance,
            serial: 0,
        });
        Some((ix, true))
    } else {
        Some((found_index, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tricky_font_keeps_original_swash_options() {
        let o = options_for(true, None);
        assert!(matches!(o.engine, Engine::AutoFallback));
        assert_eq!(
            o.target,
            Target::Smooth { mode: SmoothMode::Lcd, symmetric_rendering: true, preserve_linear_metrics: true }
        );
    }

    #[test]
    fn normal_font_uses_light_autohinter() {
        let o = options_for(false, None);
        assert!(matches!(o.engine, Engine::Auto(_)));
        assert_eq!(o.target, LIGHT_TARGET);
    }

    #[test]
    fn font_info_is_computed_once_per_font() {
        let (mut infos, mut serial, mut calls) = (Vec::new(), 0, 0);
        for _ in 0..3 {
            for id in [[1, 0], [2, 0]] {
                let ix = find_font_info(&mut infos, &mut serial, id, || {
                    calls += 1;
                    (id[0] == 2, None)
                });
                assert_eq!((infos[ix].id, infos[ix].tricky), (id, id[0] == 2));
            }
        }
        assert_eq!(calls, 2);
        // đầy thì bỏ mục dùng lâu nhất, không phình vô hạn.
        for n in 10..10 + MAX_CACHED_FONTS as u64 {
            find_font_info(&mut infos, &mut serial, [n, 0], || (false, None));
        }
        assert_eq!(infos.len(), MAX_CACHED_FONTS);
    }
}
