use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const LIVE_MAGIC: &[u8; 8] = b"EAILIVE2";

pub fn is_live_file(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8];
    f.read_exact(&mut head).is_ok() && &head == LIVE_MAGIC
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