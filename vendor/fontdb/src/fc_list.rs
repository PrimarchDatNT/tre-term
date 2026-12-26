// Phần thêm của tre-term (không có trong fontdb gốc): lấy danh sách face từ cache của fontconfig
// bằng `fc-list`, thay cho việc mở từng file font để đọc tên.
//
// Vì sao: trên máy ổ HDD, lần mở đầu sau khi bật máy, fontdb đọc hơn 1100 file font mất ~34 giây
// (mỗi file một lần nhảy đầu đọc, cộng readahead của kernel kéo cả file về). fontconfig đã giữ sẵn
// những thông tin này trong cache (pacman cập nhật mỗi lần cài font): `fc-list` lúc nguội ~2 giây,
// lúc ấm ~40 ms. File font chỉ được mở khi thật sự dùng tới (fontdb mmap lúc đó).
//
// Kèm theo mỗi face: khoảng độ đậm của trục `wght` nếu là font biến thiên (fontconfig cũng có sẵn),
// để cosmic-text chọn font mà không phải mở từng file chỉ để xem trục đó (vendor/cosmic-text).

use std::collections::HashMap;
use std::path::PathBuf;
use std::string::{String, ToString};
use std::sync::OnceLock;
use std::vec::Vec;

use crate::{FaceInfo, Language, Source, Stretch, Style, Weight, ID};

/// Mỗi face một dòng, các trường cách nhau bằng tab.
pub(crate) const FORMAT: &str = "%{file}\t%{index}\t%{family}\t%{familylang}\t%{postscriptname}\t%{slant}\t%{weight}\t%{width}\t%{spacing}\t%{variable}\n";

/// Một face đọc từ fontconfig, kèm khoảng độ đậm (thang OpenType) của trục `wght` nếu có.
pub(crate) type FcFace = (FaceInfo, Option<(u16, u16)>);

/// Chạy `fc-list`; không có fontconfig hay lỗi thì `None` (fontdb quét file như cũ).
pub(crate) fn query() -> Option<Vec<FcFace>> {
    let output = std::process::Command::new("fc-list")
        .arg("--format")
        .arg(FORMAT)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let faces = parse(&String::from_utf8_lossy(&output.stdout));
    if faces.is_empty() {
        None
    } else {
        Some(faces)
    }
}

/// Font của chính chương trình (tệp hay thư mục), xem [`crate::prefer_font_paths`].
static PREFERRED: OnceLock<Vec<PathBuf>> = OnceLock::new();

pub(crate) fn set_preferred(paths: Vec<PathBuf>) {
    let _ = PREFERRED.set(paths);
}

/// `a:b:c` thành các đường dẫn, bỏ phần rỗng.
pub(crate) fn split_paths(list: &str) -> Vec<PathBuf> {
    list.split(':').map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect()
}

pub(crate) fn preferred() -> &'static [PathBuf] {
    PREFERRED.get().map_or(&[], Vec::as_slice)
}

/// Đưa face của các tệp trong `paths` (đúng tệp đó, hay nằm trong thư mục đó) lên trước, giữ nguyên thứ
/// tự còn lại. Chọn font theo họ, độ đậm, kiểu nghiêng thì face đứng trước thắng khi hai face giống nhau,
/// nên tệp font của gói thắng bản cùng tên người dùng tự cài (~/.local/share/fonts) hay của gói khác.
pub(crate) fn put_preferred_first(faces: &mut [FcFace], paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    // `Path::starts_with` so từng thành phần: đúng tệp đó, hay một tệp trong thư mục đó.
    let inside = |face: &FcFace| match &face.0.source {
        Source::File(path) => paths.iter().any(|p| path.starts_with(p)),
        _ => false,
    };
    faces.sort_by_key(|face| !inside(face));
}

/// Đọc kết quả của `fc-list --format FORMAT`. Như fontdb: chỉ file TrueType/OpenType, mỗi face
/// (cặp file + chỉ số trong file) một mục. Font biến thiên: fontconfig in thêm một dòng "khoảng"
/// (`variable` = True) và mỗi instance có tên một dòng (chỉ số ≥ 65536); chỉ giữ face gốc, lấy dòng
/// instance mặc định nếu có (có tên PostScript và độ đậm cụ thể), và khoảng độ đậm ở dòng "khoảng".
pub(crate) fn parse(text: &str) -> Vec<FcFace> {
    let mut faces: Vec<FcFace> = Vec::new();
    // (file, chỉ số) -> (vị trí trong `faces`, dòng đó là dòng "khoảng" của font biến thiên)
    let mut seen: HashMap<(String, u32), (usize, bool)> = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 10 || !is_font_file(f[0]) {
            continue;
        }
        let index: u32 = match f[1].trim().parse() {
            Ok(i) => i,
            Err(_) => continue,
        };
        if index >> 16 != 0 {
            continue;
        }
        let families = families(f[2], f[3]);
        if families.is_empty() {
            continue;
        }
        let variable = f[9].trim() == "True";
        let info = FaceInfo {
            id: ID::dummy(),
            source: Source::File(PathBuf::from(f[0])),
            index,
            families,
            post_script_name: f[4].to_string(),
            style: style(f[5]),
            weight: weight(f[6]),
            stretch: stretch(f[7]),
            // Fontconfig xét độ rộng các glyph, fontdb đọc cờ isFixedPitch: vài font đơn cách mà không bật cờ
            // (Hack/Meslo Nerd Font bản không "Mono", font icon) bên này là đơn cách, bên fontdb thì không.
            monospaced: matches!(f[8].trim(), "100" | "110"),
        };
        let axis = if variable { weight_range(f[6]) } else { None };
        let key = (f[0].to_string(), index);
        match seen.get(&key).copied() {
            Some((at, true)) if !variable => {
                faces[at].0 = info;
                seen.insert(key, (at, false));
            }
            Some((at, false)) if variable => faces[at].1 = axis,
            Some(_) => {}
            None => {
                seen.insert(key, (faces.len(), variable));
                faces.push((info, axis));
            }
        }
    }
    faces
}

fn is_font_file(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "ttf" | "ttc" | "otf" | "otc")
}

/// Tên họ font kèm ngôn ngữ, tên tiếng Anh đứng trước (như fontdb).
fn families(names: &str, langs: &str) -> Vec<(String, Language)> {
    let langs: Vec<&str> = langs.split(',').collect();
    let mut out: Vec<(String, Language)> = Vec::new();
    for (i, name) in split_list(names).into_iter().enumerate() {
        let name = name.trim();
        if name.is_empty() || out.iter().any(|(n, _)| n == name) {
            continue;
        }
        let lang = match langs.get(i).map(|l| l.trim()) {
            Some(l) if l == "en" || l.starts_with("en-") => Language::English_UnitedStates,
            _ => Language::Unknown,
        };
        out.push((name.to_string(), lang));
    }
    out.sort_by_key(|(_, lang)| *lang != Language::English_UnitedStates);
    out
}

/// Danh sách giá trị cách nhau bằng dấu phẩy; `\,` là dấu phẩy nằm trong tên.
fn split_list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            ',' => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Số đầu tiên của giá trị; giá trị dạng khoảng `[a b]` (font biến thiên) thì lấy `prefer` nếu nằm
/// trong khoảng, không thì đầu khoảng.
fn number(s: &str, prefer: f64) -> Option<f64> {
    let nums: Vec<f64> = s
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split_whitespace()
        .filter_map(|n| n.parse().ok())
        .collect();
    match nums.as_slice() {
        [] => None,
        [a] => Some(*a),
        [a, b, ..] if *a <= prefer && prefer <= *b => Some(prefer),
        [a, ..] => Some(*a),
    }
}

/// Khoảng độ đậm `[a b]` của dòng font biến thiên, đổi ra thang OpenType; `None` nếu font không có
/// trục `wght` (độ đậm là một số).
fn weight_range(s: &str) -> Option<(u16, u16)> {
    let s = s.trim();
    if !s.starts_with('[') {
        return None;
    }
    let nums: Vec<f64> = s.trim_matches(|c| c == '[' || c == ']').split_whitespace().filter_map(|n| n.parse().ok()).collect();
    match nums.as_slice() {
        [a, b] => Some((fc_weight(*a), fc_weight(*b))),
        _ => None,
    }
}

/// Độ đậm của fontconfig (0–215) đổi ra thang OpenType (100–1000), theo bảng FcWeightToOpenType.
fn weight(s: &str) -> Weight {
    match number(s, 80.0) {
        Some(fc) => Weight(fc_weight(fc)),
        None => Weight::NORMAL,
    }
}

/// Một độ đậm của fontconfig đổi ra thang OpenType.
fn fc_weight(fc: f64) -> u16 {
    const MAP: [(f64, f64); 12] = [
        (0.0, 100.0),
        (40.0, 200.0),
        (50.0, 300.0),
        (55.0, 350.0),
        (75.0, 380.0),
        (80.0, 400.0),
        (100.0, 500.0),
        (180.0, 600.0),
        (200.0, 700.0),
        (205.0, 800.0),
        (210.0, 900.0),
        (215.0, 1000.0),
    ];
    let fc = fc.clamp(0.0, 215.0);
    if fc <= 0.0 {
        return Weight::THIN.0;
    }
    for pair in MAP.windows(2) {
        let ((fc0, ot0), (fc1, ot1)) = (pair[0], pair[1]);
        if fc <= fc1 && fc1 > fc0 {
            return (ot0 + (fc - fc0) * (ot1 - ot0) / (fc1 - fc0)).round() as u16;
        }
    }
    1000
}

/// Độ nghiêng của fontconfig (0 thẳng, 100 italic, 110 oblique) đổi ra kiểu chữ.
///
/// Fontconfig gọi là oblique (110) mọi font có chữ "Oblique" trong tên kiểu (DejaVu, Vera…), còn fontdb chỉ
/// gọi Oblique khi bit oblique của OS/2 được bật, nên các font đó bên fontdb là Italic. Để như fontdb, cả
/// hai đều là Italic; lúc chọn font, Italic và Oblique vốn thay nhau được.
fn style(s: &str) -> Style {
    match number(s, 0.0) {
        Some(n) if n >= 50.0 => Style::Italic,
        _ => Style::Normal,
    }
}

/// Độ rộng của fontconfig (50–200) đổi ra mức gần nhất.
fn stretch(s: &str) -> Stretch {
    const MAP: [(f64, Stretch); 9] = [
        (50.0, Stretch::UltraCondensed),
        (63.0, Stretch::ExtraCondensed),
        (75.0, Stretch::Condensed),
        (87.0, Stretch::SemiCondensed),
        (100.0, Stretch::Normal),
        (113.0, Stretch::SemiExpanded),
        (125.0, Stretch::Expanded),
        (150.0, Stretch::ExtraExpanded),
        (200.0, Stretch::UltraExpanded),
    ];
    let w = match number(s, 100.0) {
        Some(w) => w,
        None => return Stretch::Normal,
    };
    let mut best = MAP[4];
    for item in MAP {
        if (item.0 - w).abs() < (best.0 - w).abs() {
            best = item;
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
/usr/share/fonts/TTF/RobotoMonoNerdFont-MediumItalic.ttf\t0\tRobotoMono Nerd Font,RobotoMono Nerd Font Md\ten,en\tRobotoMonoNF-MdIt\t100\t100\t100\t100\tFalse
/usr/share/fonts/TTF/RobotoMonoNerdFontMono-Thin.ttf\t0\tRobotoMono Nerd Font Mono,RobotoMono Nerd Font Mono Th\ten,en\tRobotoMonoNFM-Th\t0\t45\t100\t100\tFalse
/usr/share/fonts/TTF/GoogleSans[GRAD,opsz,wght].ttf\t0\tGoogle Sans\ten\t\t0\t[80 200]\t100\t\tTrue
/usr/share/fonts/TTF/GoogleSans[GRAD,opsz,wght].ttf\t0\tGoogle Sans\ten\tGoogleSans-Regular\t0\t80\t100\t\tFalse
/usr/share/fonts/TTF/GoogleSans[GRAD,opsz,wght].ttf\t131072\tGoogle Sans\ten\tGoogleSans-Medium\t0\t100\t100\t\tFalse
/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc\t5\tNoto Sans Mono CJK JP,Noto Sans Mono CJK JP Regular,源ノ角ゴシック Code JP\ten,en,ja\tNotoSansMonoCJKjp-Regular\t0\t80\t100\t90\tFalse
/usr/share/fonts/misc/6x13.pcf.gz\t0\tFixed\ten\t\t0\t80\t100\t110\tFalse
/usr/share/fonts/Adwaita/AdwaitaSans-Italic.ttf\t0\tAdwaita Sans\ten\t\t100\t[0 210]\t100\t\tTrue
";

    fn infos(text: &str) -> Vec<FaceInfo> {
        parse(text).into_iter().map(|(f, _)| f).collect()
    }

    #[test]
    fn bundled_fonts_come_before_copies_with_the_same_name() {
        let text = "\
/home/u/.local/share/fonts/RobotoMonoNerdFont-Medium.ttf\t0\tRobotoMono Nerd Font\ten\tRobotoMonoNF-Md\t0\t100\t100\t100\tFalse
/usr/share/fonts/TTF/Hack-Regular.ttf\t0\tHack\ten\tHack-Regular\t0\t80\t100\t100\tFalse
/usr/share/fonts/truetype/tre-term/RobotoMonoNerdFont-Medium.ttf\t0\tRobotoMono Nerd Font\ten\tRobotoMonoNF-Md\t0\t100\t100\t100\tFalse
/usr/share/fonts/truetype/tre-term/RobotoMonoNerdFont-Bold.ttf\t0\tRobotoMono Nerd Font\ten\tRobotoMonoNF-Bd\t0\t200\t100\t100\tFalse
";
        let path = |f: &FcFace| match &f.0.source {
            Source::File(p) => p.to_string_lossy().into_owned(),
            _ => String::new(),
        };
        let mut faces = parse(text);
        put_preferred_first(&mut faces, &[]);
        assert!(path(&faces[0]).starts_with("/home"), "không có thư mục ưu tiên: giữ thứ tự của fontconfig");
        put_preferred_first(&mut faces, &split_paths("/usr/share/fonts/truetype/tre-term"));
        let order: Vec<String> = faces.iter().map(path).collect();
        assert_eq!(
            order,
            [
                "/usr/share/fonts/truetype/tre-term/RobotoMonoNerdFont-Medium.ttf",
                "/usr/share/fonts/truetype/tre-term/RobotoMonoNerdFont-Bold.ttf",
                "/home/u/.local/share/fonts/RobotoMonoNerdFont-Medium.ttf",
                "/usr/share/fonts/TTF/Hack-Regular.ttf",
            ]
        );
        // Gói Arch: từng tệp của gói ttf-roboto-mono-nerd, không cả thư mục chung /usr/share/fonts/TTF.
        let mut faces = parse(text);
        let arch = "/usr/share/fonts/truetype/tre-term/RobotoMonoNerdFont-Bold.ttf::/usr/share/fonts/TTF/Hack";
        put_preferred_first(&mut faces, &split_paths(arch));
        let order: Vec<String> = faces.iter().map(path).collect();
        assert_eq!(order[0], "/usr/share/fonts/truetype/tre-term/RobotoMonoNerdFont-Bold.ttf");
        assert_eq!(order[1], "/home/u/.local/share/fonts/RobotoMonoNerdFont-Medium.ttf", "chỉ đúng tệp đã kê");
        assert!(order[2].ends_with("Hack-Regular.ttf"), "`Hack` không phải tiền tố của `Hack-Regular.ttf`");
    }

    #[test]
    fn parses_faces_like_fontdb() {
        let faces = infos(SAMPLE);
        let names: Vec<&str> = faces.iter().map(|f| f.families[0].0.as_str()).collect();
        assert_eq!(
            names,
            ["RobotoMono Nerd Font", "RobotoMono Nerd Font Mono", "Google Sans", "Noto Sans Mono CJK JP", "Adwaita Sans"],
            "bỏ file không phải TrueType/OpenType và instance có tên của font biến thiên"
        );
        let medium_italic = &faces[0];
        assert_eq!(medium_italic.weight, Weight(500));
        assert_eq!(medium_italic.style, Style::Italic);
        assert!(medium_italic.monospaced);
        assert_eq!(medium_italic.index, 0);
        assert_eq!(faces[1].weight, Weight(250));
    }

    #[test]
    fn variable_font_keeps_the_default_instance_line() {
        let faces = infos(SAMPLE);
        let google = &faces[2];
        assert_eq!(google.post_script_name, "GoogleSans-Regular");
        assert_eq!(google.weight, Weight::NORMAL);
        assert!(!google.monospaced);
        let adwaita = &faces[4];
        assert_eq!(adwaita.weight, Weight::NORMAL, "chỉ có dòng khoảng: lấy 400 nếu nằm trong khoảng");
        assert_eq!(adwaita.style, Style::Italic);
    }

    #[test]
    fn weight_axis_comes_from_the_range_line() {
        let axes: Vec<Option<(u16, u16)>> = parse(SAMPLE).into_iter().map(|(_, a)| a).collect();
        assert_eq!(axes, [None, None, Some((400, 700)), None, Some((100, 900))]);
        assert_eq!(weight_range("80"), None, "font biến thiên mà không có trục wght");
    }

    #[test]
    fn families_keep_english_first_and_unescape_commas() {
        let cjk = &infos(SAMPLE)[3];
        assert_eq!(cjk.index, 5);
        assert_eq!(cjk.families.len(), 3);
        assert_eq!(cjk.families[2], ("源ノ角ゴシック Code JP".to_string(), Language::Unknown));
        assert!(!cjk.monospaced, "dual (90) không tính là đơn cách, như isFixedPitch");
        assert_eq!(split_list("A\\, B,C"), ["A, B", "C"]);
        let fam = families("Tên Việt,Viet Name", "vi,en");
        assert_eq!(fam[0], ("Viet Name".to_string(), Language::English_UnitedStates));
    }

    /// So với fontdb tự quét file trên máy đang chạy. Chạy tay:
    /// `cargo test -p fontdb@0.23.0 --lib matches_fontdb_scan -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn matches_fontdb_scan_on_this_machine() {
        let key = |f: &FaceInfo| match &f.source {
            Source::File(p) => (std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()), f.index),
            _ => unreachable!(),
        };
        let t = std::time::Instant::now();
        let fast = query().expect("fc-list");
        let fast_time = t.elapsed();
        let mut db = crate::Database::new();
        let t = std::time::Instant::now();
        db.load_fontconfig();
        let scan_time = t.elapsed();
        // Trục wght lấy từ fontconfig phải khớp trục đọc từ file (ttf-parser).
        let mut axis_diff = 0;
        for (f, axis) in &fast {
            let Source::File(path) = &f.source else { continue };
            let Ok(data) = std::fs::read(path) else { continue };
            let Ok(face) = ttf_parser::Face::parse(&data, f.index) else { continue };
            let real = face
                .variation_axes()
                .into_iter()
                .find(|a| a.tag == ttf_parser::Tag::from_bytes(b"wght"))
                .map(|a| (a.min_value.round() as u16, a.max_value.round() as u16));
            if real != *axis {
                axis_diff += 1;
                std::eprintln!("trục wght khác: {:?} #{} file {:?} / fc {:?}", path, f.index, real, axis);
            }
        }
        let fast: HashMap<_, &FaceInfo> = fast.iter().map(|(f, _)| (key(f), f)).collect();
        let scan: HashMap<_, &FaceInfo> = db.faces().map(|f| (key(f), f)).collect();
        let only_fast = fast.keys().filter(|k| !scan.contains_key(*k)).count();
        let only_scan: Vec<_> = scan.keys().filter(|k| !fast.contains_key(*k)).collect();
        let (mut family, mut weight, mut style, mut mono) = (0, 0, 0, 0);
        for (k, s) in &scan {
            let Some(f) = fast.get(k) else { continue };
            if !f.families.iter().any(|(n, _)| *n == s.families[0].0) {
                family += 1;
                std::eprintln!("họ khác: {:?} {:?} / {:?}", k.0, s.families, f.families);
            }
            if (f.weight.0 as i32 - s.weight.0 as i32).abs() > 10 {
                weight += 1;
                std::eprintln!("độ đậm khác: {:?} quét {} / fc {}", k.0, s.weight.0, f.weight.0);
            }
            if f.style != s.style {
                style += 1;
                std::eprintln!("kiểu khác: {:?} quét {:?} / fc {:?}", k.0, s.style, f.style);
            }
            if f.monospaced != s.monospaced {
                mono += 1;
                std::eprintln!("đơn cách khác: {:?} quét {} / fc {}", k.0, s.monospaced, f.monospaced);
            }
        }
        std::eprintln!(
            "fc-list {} face ({:?}), quét {} face ({:?}); chỉ fc-list có {}, chỉ quét có {}: {:?}",
            fast.len(), fast_time, scan.len(), scan_time, only_fast, only_scan.len(), only_scan
        );
        std::eprintln!("khác họ {family}, khác độ đậm {weight}, khác kiểu {style}, khác đơn cách {mono}, khác trục wght {axis_diff}");
    }

    #[test]
    fn weight_and_stretch_mapping() {
        assert_eq!(weight("0"), Weight(100));
        assert_eq!(weight("200"), Weight(700));
        assert_eq!(weight("210"), Weight(900));
        assert_eq!(weight(""), Weight::NORMAL);
        assert_eq!(stretch("75"), Stretch::Condensed);
        assert_eq!(stretch("100"), Stretch::Normal);
        assert_eq!(stretch("[75 125]"), Stretch::Normal);
        assert_eq!(style("110"), Style::Italic);
    }
}
