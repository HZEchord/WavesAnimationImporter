//! Lists the other mods in `WWMI\Mods` and finds those that change the same on-field character
//! as the stage. Both would then draw that character, which shows up as broken textures or a
//! spawned character that never appears.
//!
//! The vertex buffer hash cannot be used for this: almost every character shares one value.
//! The index ranges of the model's parts are different for every character.

use crate::wwmi_base::read_all_components;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 8;
const MAX_INI_BYTES: u64 = 8 * 1024 * 1024;

/// (first index, index count) of one drawn part of a model.
pub type PartRange = (usize, usize);

#[derive(Debug, Clone, PartialEq)]
pub struct InstalledMod {
    /// Path below the Mods folder.
    pub name: String,
    pub enabled: bool,
    /// Parts of game models that the mod replaces.
    pub parts: Vec<PartRange>,
}

impl InstalledMod {
    pub fn touches(&self, model: &[PartRange]) -> bool {
        self.parts.iter().any(|p| model.contains(p))
    }
}

/// WWMI skips every file and folder whose name starts like this.
fn is_disabled_name(name: &str) -> bool {
    name.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("disabled"))
}

fn is_own_mod(name: &str) -> bool {
    let base = if is_disabled_name(name) { name[8..].trim_start_matches('_') } else { name };
    ["WuWaBodyAnim", "WuWaArmAnim", ".staging_"].iter().any(|p| base.starts_with(p))
}

fn sorted_entries(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn is_ini(name: &str, path: &Path) -> bool {
    name.to_ascii_lowercase().ends_with(".ini")
        && !name.eq_ignore_ascii_case("desktop.ini")
        && path.is_file()
}

fn ini_parts(path: &Path) -> Vec<PartRange> {
    if fs::metadata(path).map(|m| m.len() > MAX_INI_BYTES).unwrap_or(true) {
        return Vec::new();
    }
    let Ok(raw) = fs::read(path) else { return Vec::new() };
    read_all_components(&String::from_utf8_lossy(&raw))
        .iter()
        .map(|c| (c.first_index, c.index_count))
        .collect()
}

/// Adds the parts of every .ini in `dir`. Inside a switched-off mod everything is read;
/// inside an active one, switched-off pieces are skipped just like WWMI does.
fn collect_parts(dir: &Path, skip_disabled: bool, depth: usize, out: &mut Vec<PartRange>) {
    for (name, path) in sorted_entries(dir) {
        if skip_disabled && is_disabled_name(&name) {
            continue;
        }
        if is_ini(&name, &path) {
            out.extend(ini_parts(&path));
        } else if depth < MAX_DEPTH && path.is_dir() {
            collect_parts(&path, skip_disabled, depth + 1, out);
        }
    }
}

fn scan(dir: &Path, prefix: &str, enabled: bool, depth: usize, out: &mut Vec<InstalledMod>) {
    for (name, path) in sorted_entries(dir) {
        if depth == 0 && is_own_mod(&name) {
            continue;
        }
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}\\{name}") };
        let on = enabled && !is_disabled_name(&name);
        let mut parts = Vec::new();
        if path.is_dir() {
            // The first folder with an .ini is the mod; folders above it only sort mods.
            let is_mod = sorted_entries(&path)
                .iter()
                .any(|(n, p)| is_ini(n, p) && (!on || !is_disabled_name(n)));
            if !is_mod {
                if depth < MAX_DEPTH {
                    scan(&path, &rel, on, depth + 1, out);
                }
                continue;
            }
            collect_parts(&path, on, depth + 1, &mut parts);
        } else if depth == 0 && is_ini(&name, &path) {
            parts = ini_parts(&path);
        } else {
            continue;
        }
        parts.sort_unstable();
        parts.dedup();
        out.push(InstalledMod { name: rel, enabled: on, parts });
    }
}

/// Every mod in the folder except the ones made by this tool.
pub fn list_installed_mods(mods_dir: &Path) -> Vec<InstalledMod> {
    let mut out = Vec::new();
    scan(mods_dir, "", true, 0, &mut out);
    out
}

/// Names of the active mods that replace parts of the given model.
pub fn find_conflicts(mods_dir: &Path, model: &[PartRange]) -> Vec<String> {
    list_installed_mods(mods_dir)
        .into_iter()
        .filter(|m| m.enabled && m.touches(model))
        .map(|m| m.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_active_mods_of_the_same_character() {
        let root = std::env::temp_dir().join(format!("wai_mod_scan_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ini = |first: usize, count: usize| {
            format!(
                "[TextureOverrideComponent0]\r\nhash = 4684b2e8\r\nmatch_first_index = {first}\r\nmatch_index_count = {count}\r\nhandling = skip\r\n"
            )
        };
        let put = |rel: &str, text: String| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        put("Rover/Outfit/mod.ini", ini(20601, 14754));
        put("Rover/Outfit/variants/2/mod.ini", ini(0, 20601));
        put("DISABLED_Outfit2/mod.ini", ini(0, 20601));
        put("disabled old/sub/mod.ini", ini(0, 20601));
        put("Other/mod.ini", ini(0, 9546));
        put("HalfOff/mod.ini", ini(0, 9546));
        put("HalfOff/DISABLED_x/mod.ini", ini(0, 20601));
        put("TexturesOnly/mod.ini", "[TextureOverrideT]\nhash = 12345678\nthis = ResourceT\n".into());
        put("WuWaBodyAnim/mod.ini", ini(0, 20601));
        put("DISABLED_WuWaBodyAnim_x/mod.ini", ini(0, 20601));
        put("loose.ini", ini(0, 20601));
        put("衣装/mod.ini", ini(0, 9546));

        let model = [(0, 20601), (20601, 14754)];
        assert_eq!(find_conflicts(&root, &model), vec!["Rover\\Outfit", "loose.ini"]);
        let all = list_installed_mods(&root);
        assert!(all.iter().all(|m| !m.name.contains("WuWaBodyAnim")));
        assert_eq!(all.iter().filter(|m| !m.enabled).count(), 2);
        assert_eq!(all.len(), 8);
        assert!(find_conflicts(&root.join("missing"), &model).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
