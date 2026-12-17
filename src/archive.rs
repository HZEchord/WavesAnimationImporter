//! Unpacks downloaded mods: .zip by itself, .rar and .7z with the library that Windows brings
//! along for its own Explorer (libarchive, `archiveint.dll`). `tar.exe` uses the same library, but
//! cannot read names outside the system code page, which are common in mods.

use crate::deps::safe_extract;
use anyhow::{bail, Context, Result};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

/// A downloaded archive that can be imported directly.
pub fn is_archive(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["zip", "rar", "7z"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// By content: downloads sometimes carry the wrong extension.
pub fn is_zip(path: &Path) -> bool {
    let mut head = [0u8; 2];
    File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"PK"
}

pub fn extract(archive: &Path, target: &Path) -> Result<()> {
    if is_zip(archive) {
        return safe_extract(archive, target);
    }
    extract_with_windows(archive, target)
        .with_context(|| "無法解開這個壓縮檔。請先用 7-Zip 之類的工具解壓縮，再選擇解開後的資料夾。有設密碼的壓縮檔也要這樣做。")
}

/// Where an entry goes below the target; `None` for names that would leave it.
fn safe_relative(name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let path = Path::new(&name);
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(p) if !p.to_string_lossy().contains(':') => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(windows)]
fn extract_with_windows(archive: &Path, target: &Path) -> Result<()> {
    use std::ffi::{c_char, c_int, c_void, CStr};
    use std::os::windows::ffi::OsStrExt;

    type Handle = *mut c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
        fn GetProcAddress(module: Handle, name: *const u8) -> *const c_void;
    }
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;

    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let lib = unsafe {
        LoadLibraryExW(
            wide("archiveint.dll".as_ref()).as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if lib.is_null() {
        bail!("Windows archive library not available");
    }
    macro_rules! import {
        ($name:literal, $ty:ty) => {{
            let f = unsafe { GetProcAddress(lib, concat!($name, "\0").as_ptr()) };
            if f.is_null() {
                bail!("{} missing", $name);
            }
            // SAFETY: the signature is that of libarchive's stable C interface.
            unsafe { std::mem::transmute::<*const c_void, $ty>(f) }
        }};
    }
    type Simple = unsafe extern "C" fn(Handle) -> c_int;
    let read_new = import!("archive_read_new", unsafe extern "C" fn() -> Handle);
    let read_free = import!("archive_read_free", Simple);
    let filters = import!("archive_read_support_filter_all", Simple);
    let formats = import!("archive_read_support_format_all", Simple);
    let open = import!("archive_read_open_filename_w", unsafe extern "C" fn(Handle, *const u16, usize) -> c_int);
    let next = import!("archive_read_next_header", unsafe extern "C" fn(Handle, *mut Handle) -> c_int);
    let name_of = import!("archive_entry_pathname_w", unsafe extern "C" fn(Handle) -> *const u16);
    let type_of = import!("archive_entry_filetype", unsafe extern "C" fn(Handle) -> u16);
    // Block by block like tar.exe: `archive_read_data` fails on some .rar files that are fine.
    let read_block = import!(
        "archive_read_data_block",
        unsafe extern "C" fn(Handle, *mut *const u8, *mut usize, *mut i64) -> c_int
    );
    let error = import!("archive_error_string", unsafe extern "C" fn(Handle) -> *const c_char);

    struct Reader(Handle, Simple);
    impl Drop for Reader {
        fn drop(&mut self) {
            unsafe { (self.1)(self.0) };
        }
    }
    const END: c_int = 1;
    const WARN: c_int = -20;

    let a = unsafe { read_new() };
    if a.is_null() {
        bail!("archive_read_new failed");
    }
    let _reader = Reader(a, read_free);
    let why = || {
        let text = unsafe { error(a) };
        if text.is_null() {
            return "unknown error".to_string();
        }
        unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
    };
    unsafe {
        filters(a);
        formats(a);
    }
    if unsafe { open(a, wide(archive.as_os_str()).as_ptr(), 1 << 16) } < WARN {
        bail!("{}", why());
    }
    fs::create_dir_all(target)?;
    let mut files = 0usize;
    loop {
        let mut entry: Handle = std::ptr::null_mut();
        let state = unsafe { next(a, &mut entry) };
        if state == END {
            break;
        }
        if state < WARN {
            bail!("{}", why());
        }
        let name = unsafe { name_of(entry) };
        if name.is_null() {
            bail!("unreadable file name");
        }
        let name = unsafe {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(name, len))
        };
        let Some(rel) = safe_relative(&name) else {
            bail!("壓縮檔裡有不安全的路徑，已拒絕解壓：{name}");
        };
        let out_path = target.join(rel);
        match unsafe { type_of(entry) } {
            0o040000 => fs::create_dir_all(&out_path)?,
            0o100000 => {
                if let Some(dir) = out_path.parent() {
                    fs::create_dir_all(dir)?;
                }
                let mut out = File::create(&out_path)?;
                loop {
                    let (mut data, mut size, mut at) = (std::ptr::null(), 0usize, 0i64);
                    let state = unsafe { read_block(a, &mut data, &mut size, &mut at) };
                    if state == END {
                        break;
                    }
                    if state < WARN {
                        bail!("{name}: {}", why());
                    }
                    if size > 0 && !data.is_null() {
                        out.seek(SeekFrom::Start(at.max(0) as u64))?;
                        out.write_all(unsafe { std::slice::from_raw_parts(data, size) })?;
                    }
                }
                files += 1;
            }
            _ => {} // links have no place in a mod
        }
    }
    if files == 0 {
        bail!("empty archive");
    }
    Ok(())
}

#[cfg(not(windows))]
fn extract_with_windows(_: &Path, _: &Path) -> Result<()> {
    bail!("only on Windows")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_leave_the_folder() {
        assert_eq!(safe_relative("./a\\琳奈/b.ini"), Some(Path::new("a").join("琳奈").join("b.ini")));
        for bad in ["../x", "a/../../x", "/x", "C:/x", "C:x", "\\\\host\\x", "a/b:stream"] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn seven_zip_with_foreign_names() {
        // Made with 7-Zip, holds "外觀/测试ラ😀.ini" with the text "ok".
        const DATA: &[u8] = include_bytes!("../tests/data/names.7z");
        let dir = std::env::temp_dir().join(format!("wai_名前😀_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("简体😀.7z");
        fs::write(&file, DATA).unwrap();
        assert!(is_archive(&file) && !is_zip(&file));
        extract(&file, &dir.join("out")).unwrap();
        let text = fs::read_to_string(dir.join("out/外觀/测试ラ😀.ini")).unwrap();
        fs::write(&file, &DATA[..DATA.len() / 2]).unwrap();
        let broken = extract(&file, &dir.join("out2"));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(text.trim(), "ok");
        assert!(broken.is_err(), "a damaged download must not count as unpacked");
    }
}
