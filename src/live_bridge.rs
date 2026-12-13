use anyhow::{bail, Context, Result};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const LIVE_MAGIC: &[u8; 8] = b"EAILIVE2";
pub const LIVE_LIMIT_BYTES: usize = 256 * 1024 * 1024;

#[repr(C)]
#[derive(Default)]
struct FileTime {
    dw_low_date_time: u32,
    dw_high_date_time: u32,
}

#[repr(C)]
#[derive(Default)]
struct Win32FileAttributeData {
    dw_file_attributes: u32,
    ft_creation_time: FileTime,
    ft_last_access_time: FileTime,
    ft_last_write_time: FileTime,
    n_file_size_high: u32,
    n_file_size_low: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetFileAttributesExW(
        lp_file_name: *const u16,
        f_info_level_id: i32,
        lp_file_information: *mut Win32FileAttributeData,
    ) -> i32;
}

pub fn live_path_of(source_buf: &Path) -> PathBuf {
    let mut os = source_buf.as_os_str().to_os_string();
    os.push(".eai-live-buffer");
    PathBuf::from(os)
}

pub fn is_live_file(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8];
    f.read_exact(&mut head).is_ok() && &head == LIVE_MAGIC
}

fn win32_last_write_filetime(path: &Path) -> Result<[u8; 8]> {
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut data = Win32FileAttributeData::default();
    let ok = unsafe { GetFileAttributesExW(wide.as_ptr(), 0, &mut data) };
    if ok == 0 {
        bail!("無法讀取原始緩衝區時間戳：{}", path.display());
    }
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&data.ft_last_write_time.dw_low_date_time.to_le_bytes());
    out[4..8].copy_from_slice(&data.ft_last_write_time.dw_high_date_time.to_le_bytes());
    Ok(out)
}

pub fn publish_live_buffer(source_buf: &Path, payload: &[u8]) -> Result<PathBuf> {
    if !source_buf.is_file() {
        bail!("原始緩衝區不存在：{}", source_buf.display());
    }
    let expected_len = fs::metadata(source_buf)?.len() as usize;
    if payload.len() != expected_len {
        bail!(
            "即時緩衝區大小（{}）必須與已載入的原始緩衝區（{expected_len}）一致",
            payload.len()
        );
    }
    if payload.len() > LIVE_LIMIT_BYTES {
        bail!("即時緩衝區超過安全上限 256 MB");
    }
    let target = live_path_of(source_buf);
    if target.exists() && !is_live_file(&target) {
        bail!("目標即時緩衝區檔名已被非 EAILIVE2 檔案佔用：{}", target.display());
    }
    let ft_bytes = win32_last_write_filetime(source_buf)?;
    let tmp = PathBuf::from(format!("{}.{}.tmp", target.display(), std::process::id()));
    let mut out = Vec::with_capacity(16 + payload.len());
    out.extend_from_slice(LIVE_MAGIC);
    out.extend_from_slice(&ft_bytes);
    out.extend_from_slice(payload);
    fs::write(&tmp, &out)?;
    if target.exists() {
        let _ = fs::remove_file(&target);
    }
    fs::rename(&tmp, &target).with_context(|| format!("failed to write {}", target.display()))?;
    Ok(target)
}

pub fn clean_live_buffers(mod_dir: &Path) -> usize {
    if !mod_dir.is_dir() {
        return 0;
    }
    let mut removed = 0usize;
    let mut stack = vec![mod_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .and_then(|s| s.to_str())
                .map(|n| n.ends_with(".eai-live-buffer"))
                .unwrap_or(false)
                && is_live_file(&p)
                && fs::remove_file(&p).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}
