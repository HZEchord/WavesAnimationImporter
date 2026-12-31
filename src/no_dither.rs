//! Optional small WWMI mod that keeps characters solid when the camera is close to them.
//! The game cuts a dot pattern into characters near the camera; the rules in the INI switch
//! that off in the pixel shaders. It lives in its own folder, apart from the stage.

use crate::bake::write_atomic;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

const INI: &str = include_str!("../mod/WAI_NoCameraDither/NoCameraDither.ini");
const FOLDER: &str = "WAI_NoCameraDither";
const FILE: &str = "NoCameraDither.ini";

fn ini_path(mods_dir: &Path) -> PathBuf {
    mods_dir.join(FOLDER).join(FILE)
}

pub fn is_installed(mods_dir: &str) -> bool {
    !mods_dir.is_empty() && ini_path(Path::new(mods_dir)).is_file()
}

/// Adds or removes the mod. Only the file written by this program is ever deleted; the folder
/// goes too when nothing else is in it.
pub fn set_installed(mods_dir: &Path, on: bool) -> Result<()> {
    let ini = ini_path(mods_dir);
    if on {
        return write_atomic(&ini, INI.as_bytes())
            .with_context(|| format!("無法寫入 {}", ini.display()));
    }
    if ini.is_file() {
        fs::remove_file(&ini).with_context(|| format!("無法移除 {}", ini.display()))?;
        let _ = fs::remove_dir(mods_dir.join(FOLDER));
    }
    Ok(())
}

/// Replaces the rules of an older version, which stop working when the game changes its shaders.
pub fn refresh(mods_dir: &str) {
    if !is_installed(mods_dir) {
        return;
    }
    let dir = Path::new(mods_dir);
    if fs::read(ini_path(dir)).is_ok_and(|cur| cur == INI.as_bytes()) {
        return;
    }
    if let Err(e) = set_installed(dir, true) {
        crate::diag::warn("MODS", &format!("could not update {FILE}: {e:#}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_refreshes_and_removes_only_its_own_file() {
        let tmp = std::env::temp_dir().join(format!("wai_no_dither_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let dir = tmp.to_string_lossy().into_owned();

        assert!(!is_installed("") && !is_installed(&dir));
        refresh(&dir);
        assert!(!is_installed(&dir), "refresh must not install it");
        set_installed(&tmp, false).unwrap();

        set_installed(&tmp, true).unwrap();
        assert!(is_installed(&dir));
        fs::write(ini_path(&tmp), "old rules").unwrap();
        refresh(&dir);
        assert_eq!(fs::read_to_string(ini_path(&tmp)).unwrap(), INI);

        let other = tmp.join(FOLDER).join("mine.txt");
        fs::write(&other, "x").unwrap();
        set_installed(&tmp, false).unwrap();
        assert!(!is_installed(&dir) && other.is_file());

        fs::remove_file(&other).unwrap();
        set_installed(&tmp, true).unwrap();
        set_installed(&tmp, false).unwrap();
        assert!(!tmp.join(FOLDER).exists());
        fs::remove_dir_all(&tmp).unwrap();
    }
}
