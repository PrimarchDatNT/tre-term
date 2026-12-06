//! Nhớ máy này không dùng được Vulkan, để lần mở sau khỏi dò.
//!
//! GPUI luôn thử Vulkan trước rồi mới tới OpenGL. Trên GPU không có driver Vulkan (Intel HD 3000…),
//! Vulkan loader vẫn nạp mọi driver Vulkan trong máy (hai driver Intel ~45 MB) và driver nào cũng từ
//! chối: lúc đĩa còn nguội (ổ cứng quay, vừa bật máy) mất thêm ~1,3 giây mỗi lần mở. Lần trước GPUI
//! phải dùng OpenGL, GPU và các driver Vulkan vẫn như cũ, thì lần này bảo loader không nạp driver nào
//! (`VK_LOADER_DRIVERS_DISABLE=*`). Shell con nhận giá trị rỗng (loader hiểu là không tắt gì), nên
//! chương trình Vulkan chạy trong terminal không bị ảnh hưởng.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

pub const DISABLE_VAR: &str = "VK_LOADER_DRIVERS_DISABLE";
/// GPUI báo GPU nó chọn bằng dòng log này (`gpui_wgpu::WgpuContext`), kèm backend trong ngoặc.
const LOG_TARGET: &str = "gpui_wgpu::wgpu_context";
const LOG_PREFIX: &str = "Selected GPU adapter:";

static SKIPPED: AtomicBool = AtomicBool::new(false);
static OBSERVED: AtomicBool = AtomicBool::new(false);

/// Gọi đầu `main`, trước khi có luồng nào khác: tắt việc dò Vulkan nếu lần trước đã biết là vô ích.
pub fn apply() {
    if std::env::var_os(DISABLE_VAR).is_some() {
        return; // người dùng tự đặt, để nguyên
    }
    let Some(saved) = hint_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return };
    if skip_vulkan(&saved, &machine_key()) {
        // SAFETY: gọi ở đầu `main`, lúc chương trình mới có một luồng.
        unsafe { std::env::set_var(DISABLE_VAR, "*") };
        SKIPPED.store(true, Ordering::Relaxed);
    }
}

/// Đã tắt việc dò Vulkan cho chính tre-term (shell con cần được trả lại như cũ).
pub fn skipped() -> bool {
    SKIPPED.load(Ordering::Relaxed)
}

/// Xem một dòng log: nếu là dòng GPUI báo GPU đã chọn thì ghi lại backend. Trả về `true` khi đã thấy
/// dòng đó (không cần nghe log mức info nữa).
pub fn observe(record: &log::Record) -> bool {
    if record.target() != LOG_TARGET || OBSERVED.load(Ordering::Relaxed) {
        return false;
    }
    let text = record.args().to_string();
    let Some(backend) = backend_of(&text) else { return false };
    OBSERVED.store(true, Ordering::Relaxed);
    if let Some(path) = hint_path() {
        let content = format!("{backend}\n{}\n", machine_key());
        if std::fs::read_to_string(&path).ok().as_deref() != Some(content.as_str()) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, content);
        }
    }
    true
}

/// Backend trong dòng `Selected GPU adapter: "Tên" (Gl)`, viết thường.
fn backend_of(text: &str) -> Option<String> {
    let rest = text.strip_prefix(LOG_PREFIX)?.trim_end();
    let inner = rest.strip_suffix(')')?;
    let backend = &inner[inner.rfind('(')? + 1..];
    (!backend.is_empty()).then(|| backend.to_ascii_lowercase())
}

/// Nội dung đã lưu (`backend`, rồi khoá của máy) cho biết lần trước phải dùng OpenGL trên đúng máy này.
fn skip_vulkan(saved: &str, key: &str) -> bool {
    let mut lines = saved.lines();
    lines.next() == Some("gl") && lines.next() == Some(key)
}

fn hint_path() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(cache.join("tre-term").join("gpu"))
}

/// Những gì quyết định Vulkan có dùng được không: các GPU (mã hãng:mã thiết bị) và các file khai báo
/// driver Vulkan (đường dẫn@giờ sửa). Cài, gỡ hay nâng driver, đổi GPU thì khoá đổi, dò lại.
fn machine_key() -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/sys/class/drm") {
        let mut gpus: Vec<String> = dir
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("renderD"))
            .map(|e| {
                let dev = e.path().join("device");
                let read = |f: &str| std::fs::read_to_string(dev.join(f)).unwrap_or_default().trim().to_string();
                format!("{}:{}", read("vendor"), read("device"))
            })
            .collect();
        gpus.sort();
        parts.extend(gpus);
    }
    let mut dirs = vec![PathBuf::from("/usr/share/vulkan/icd.d"), PathBuf::from("/etc/vulkan/icd.d")];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(Path::new(&home).join(".local/share/vulkan/icd.d"));
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut icds: Vec<String> = entries
            .flatten()
            .map(|e| {
                let modified = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                format!("{}@{modified}", e.path().display())
            })
            .collect();
        icds.sort();
        parts.extend(icds);
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_backend_gpui_selected() {
        assert_eq!(backend_of("Selected GPU adapter: \"Mesa Intel(R) HD Graphics 3000 (SNB GT2)\" (Gl)").as_deref(), Some("gl"));
        assert_eq!(backend_of("Selected GPU adapter: \"Intel(R) Graphics (RPL-S)\" (Vulkan)").as_deref(), Some("vulkan"));
        assert_eq!(backend_of("Found 1 GPU adapter(s):"), None);
    }

    #[test]
    fn skips_vulkan_only_after_gl_on_the_same_machine() {
        let key = "0x8086:0x0116 /usr/share/vulkan/icd.d/intel_icd.json@1";
        assert!(skip_vulkan(&format!("gl\n{key}\n"), key));
        assert!(!skip_vulkan(&format!("vulkan\n{key}\n"), key));
        assert!(!skip_vulkan("gl\n0x8086:0x0116 /usr/share/vulkan/icd.d/intel_icd.json@2\n", key), "driver đổi: dò lại");
        assert!(!skip_vulkan("", key));
    }
}
