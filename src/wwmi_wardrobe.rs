//! In-game WWMI wardrobe switching for a baked stage.
//!
//! Import still writes the launcher's chosen outfit for preview. Beside it, a wardrobe
//! sidecar keeps every toggle branch, dye texture and shapekey slider so the stage mod
//! can switch them with the original hotkeys and without another bake.

use crate::fmodel_char::CharactersFile;
use crate::skeleton::{SectionDef, SectionDye, Skeleton};
use crate::wwmi_base::PakSource;
use crate::wwmi_mod_import::{
    import_wwmi_mod, open_mod, parse_wwmi_mod_folder_ex, with_wardrobe_collect_all,
};
use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WardrobeKey {
    pub section: String,
    pub key: String,
    #[serde(default)]
    pub back: String,
    #[serde(default)]
    pub typ: String,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WardrobeSlider {
    pub var: String,
    pub shapekey_id: u32,
    pub default: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WardrobeFile {
    pub char_id: String,
    pub prefix: String,
    pub vars: BTreeMap<String, f64>,
    pub keys: Vec<WardrobeKey>,
    pub sliders: Vec<WardrobeSlider>,
    pub sections: Vec<SectionDef>,
}

pub fn wardrobe_dir(skeleton_dir: &Path, char_id: &str) -> PathBuf {
    skeleton_dir.join("meshes").join(char_id).join("wardrobe")
}

pub fn wardrobe_meta_path(skeleton_dir: &Path, char_id: &str) -> PathBuf {
    skeleton_dir.join(format!("{char_id}.wwmi_wardrobe.json"))
}

pub fn load_wardrobe(skeleton_dir: &Path, char_id: &str) -> Option<WardrobeFile> {
    let raw = fs::read_to_string(wardrobe_meta_path(skeleton_dir, char_id)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn actor_prefix(slot: Option<usize>) -> String {
    match slot {
        None => "wai_h_".to_string(),
        Some(n) => format!("wai_p{n}_"),
    }
}

fn rewrite_var_token(text: &str, prefix: &str) -> String {
    let re = Regex::new(r"\$[A-Za-z0-9_]+").unwrap();
    re.replace_all(text, |caps: &regex::Captures| {
        let name = caps[0].trim_start_matches('$');
        format!("${prefix}{name}")
    })
    .into_owned()
}

fn namespaced_vars(vars: &BTreeMap<String, f64>, prefix: &str) -> BTreeMap<String, f64> {
    vars.iter()
        .map(|(k, v)| {
            let name = k.trim_start_matches('$');
            (format!("${prefix}{name}"), *v)
        })
        .collect()
}

/// Build the all-branch mesh and metadata used by the running stage.
pub fn write_wardrobe_sidecar(
    mod_source: &Path,
    base_character: Option<&str>,
    char_id: &str,
    host_id: Option<&str>,
    skeleton_dir: &Path,
    var_overrides: Option<&HashMap<String, f64>>,
    pak: Option<&PakSource>,
    progress: &dyn Fn(&str),
) -> Result<()> {
    progress("正在保存可在遊戲內切換的服裝、染色與滑桿…");
    let dummy = format!("{char_id}__wd");
    with_wardrobe_collect_all(|| {
        import_wwmi_mod(
            mod_source,
            base_character,
            skeleton_dir,
            Some(&dummy),
            Some("wardrobe"),
            host_id,
            pak,
            var_overrides,
            progress,
        )
    })?;

    let dummy_mesh = skeleton_dir.join("meshes").join(&dummy);
    let dest = wardrobe_dir(skeleton_dir, char_id);
    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    fs::create_dir_all(dest.parent().unwrap_or(skeleton_dir))?;
    copy_dir(&dummy_mesh, &dest)?;

    let dummy_map = skeleton_dir.join(format!("{dummy}_bone_map.json"));
    let mut bone: serde_json::Value = serde_json::from_str(&fs::read_to_string(&dummy_map)?)?;
    if let Some(obj) = bone.as_object_mut() {
        obj.insert(
            "mesh_dir".into(),
            serde_json::json!(format!("meshes/{char_id}/wardrobe")),
        );
    }
    let mut sections: Vec<SectionDef> = serde_json::from_value(
        bone.get("sections").cloned().unwrap_or(serde_json::json!([])),
    )?;
    annotate_sections(&dummy_mesh, &dest, &mut sections)?;
    if let Some(obj) = bone.as_object_mut() {
        obj.insert("sections".into(), serde_json::to_value(&sections)?);
    }
    crate::bake::write_atomic(
        &skeleton_dir.join(format!("{char_id}_wardrobe_bone_map.json")),
        serde_json::to_string_pretty(&bone)?.as_bytes(),
    )?;

    let (mod_root, _guard) = open_mod(mod_source)?;
    let spec = collect_runtime_spec(&mod_root, var_overrides)?;
    write_shapekey_deltas(&mod_root, &dummy_mesh, &dest, &spec.sliders)?;

    let file = WardrobeFile {
        char_id: char_id.to_string(),
        prefix: String::new(),
        vars: spec.vars,
        keys: spec.keys,
        sliders: spec.sliders,
        sections,
    };
    crate::bake::write_atomic(
        &wardrobe_meta_path(skeleton_dir, char_id),
        serde_json::to_string_pretty(&file)?.as_bytes(),
    )?;

    unregister_dummy(skeleton_dir, &dummy)?;
    let _ = fs::remove_dir_all(&dummy_mesh);
    let _ = fs::remove_file(dummy_map);
    let _ = fs::remove_file(skeleton_dir.join(format!("{dummy}.wwmi_import.json")));
    Ok(())
}

fn unregister_dummy(skeleton_dir: &Path, dummy: &str) -> Result<()> {
    let path = skeleton_dir.join("characters.json");
    let mut chars: CharactersFile = serde_json::from_str(&fs::read_to_string(&path)?)?;
    chars.characters.retain(|c| c.id != dummy);
    crate::bake::write_atomic(&path, serde_json::to_string_pretty(&chars)?.as_bytes())?;
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for ent in fs::read_dir(src)? {
        let ent = ent?;
        let to = dst.join(ent.file_name());
        if ent.path().is_dir() {
            copy_dir(&ent.path(), &to)?;
        } else {
            fs::copy(ent.path(), to)?;
        }
    }
    Ok(())
}

fn annotate_sections(dummy_mesh: &Path, dest: &Path, sections: &mut [SectionDef]) -> Result<()> {
    let draws: Vec<serde_json::Value> = fs::read_to_string(dummy_mesh.join("wwmi_wardrobe_draws.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let tex_dir = dest.join("Textures");
    fs::create_dir_all(&tex_dir)?;
    for sec in sections.iter_mut() {
        let Some(first) = sec.wwmi_first_index else { continue };
        let Some(count) = sec.wwmi_index_count else { continue };
        let base = sec.wwmi_base_vertex.unwrap_or(0);
        let matches: Vec<&serde_json::Value> = draws
            .iter()
            .filter(|d| {
                d.get("first_index").and_then(|v| v.as_u64()) == Some(first as u64)
                    && d.get("index_count").and_then(|v| v.as_u64()) == Some(count as u64)
                    && d.get("base_vertex").and_then(|v| v.as_u64()).unwrap_or(0) == base as u64
            })
            .collect();
        if matches.is_empty() {
            continue;
        }
        let conds: Vec<String> = matches
            .iter()
            .filter_map(|d| d.get("show_if").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        sec.show_if = if conds.iter().any(|c| c.is_empty()) {
            String::new()
        } else {
            conds
                .iter()
                .map(|c| format!("({c})"))
                .collect::<Vec<_>>()
                .join(" || ")
        };
        let default_diff = sec.textures.get("diffuse").cloned();
        for d in matches {
            let show = d.get("show_if").and_then(|v| v.as_str()).unwrap_or("");
            let Some(tex) = d.get("textures").and_then(|v| v.as_object()) else { continue };
            for path in tex.values().filter_map(|v| v.as_str()) {
                let src = PathBuf::from(path);
                if !src.is_file() {
                    continue;
                }
                let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("dye.dds");
                let staged = format!("wd_{name}");
                let _ = fs::copy(&src, tex_dir.join(&staged));
                if default_diff.as_deref() != Some(staged.as_str())
                    && default_diff.as_deref() != Some(name)
                    && !show.is_empty()
                {
                    sec.dyes.push(SectionDye {
                        cond: show.to_string(),
                        role: "diffuse".into(),
                        file: staged,
                    });
                }
            }
        }
        sec.dyes.sort_by(|a, b| a.file.cmp(&b.file));
        sec.dyes.dedup_by(|a, b| a.file == b.file && a.cond == b.cond);
    }
    Ok(())
}

struct RuntimeSpec {
    vars: BTreeMap<String, f64>,
    keys: Vec<WardrobeKey>,
    sliders: Vec<WardrobeSlider>,
}

fn collect_runtime_spec(
    mod_root: &Path,
    var_overrides: Option<&HashMap<String, f64>>,
) -> Result<RuntimeSpec> {
    let parsed = parse_wwmi_mod_folder_ex(mod_root, var_overrides, true)?;
    let _ = parsed;
    let mut vars = BTreeMap::new();
    let mut keys = Vec::new();
    let mut sliders = Vec::new();
    let mut seen_keys = HashSet::new();
    let re_const =
        Regex::new(r"(?i)^(?:global\s+)?(?:persist\s+)?(\$[A-Za-z0-9_]+)\s*=\s*([-+]?\d+(?:\.\d+)?)")?;
    let re_shape_id = Regex::new(r"(?i)shapekey_id\s*=\s*(\d+)")?;
    let re_shape_val = Regex::new(r"(?i)shapekey_value\s*=\s*(\$[A-Za-z0-9_]+)")?;

    let mut stack = vec![mod_root.to_path_buf()];
    let mut pending_shape: Option<u32> = None;
    while let Some(dir) = stack.pop() {
        for ent in fs::read_dir(&dir)? {
            let p = ent?.path();
            if p.is_dir() {
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if !name.to_ascii_uppercase().starts_with("DISABLED") {
                    stack.push(p);
                }
                continue;
            }
            if p.extension().and_then(|s| s.to_str()).map(|s| s.eq_ignore_ascii_case("ini")) != Some(true)
            {
                continue;
            }
            let text = String::from_utf8_lossy(&fs::read(&p)?).into_owned();
            let mut section = String::new();
            let mut key = WardrobeKey::default();
            let flush_key = |key: &mut WardrobeKey, keys: &mut Vec<WardrobeKey>, seen: &mut HashSet<String>| {
                if key.section.to_ascii_lowercase().starts_with("key") && !key.key.is_empty() {
                    let id = format!("{}|{}", key.key, key.lines.join(";"));
                    if seen.insert(id) {
                        keys.push(key.clone());
                    }
                }
                *key = WardrobeKey::default();
            };
            for raw in text.lines() {
                let line = raw.trim();
                if line.starts_with('[') && line.ends_with(']') {
                    flush_key(&mut key, &mut keys, &mut seen_keys);
                    section = line[1..line.len() - 1].trim().to_string();
                    if section.to_ascii_lowercase().starts_with("key") {
                        key.section = section.clone();
                    }
                    continue;
                }
                if line.is_empty() || line.starts_with(';') {
                    continue;
                }
                if section.eq_ignore_ascii_case("constants") {
                    if let Some(caps) = re_const.captures(line) {
                        if let Ok(v) = caps[2].parse::<f64>() {
                            vars.entry(caps[1].to_ascii_lowercase()).or_insert(v);
                        }
                    }
                }
                if section.to_ascii_lowercase().starts_with("key") {
                    if let Some((k, v)) = line.split_once('=') {
                        match k.trim().to_ascii_lowercase().as_str() {
                            "key" => key.key = v.trim().to_string(),
                            "back" => key.back = v.trim().to_string(),
                            "type" => key.typ = v.trim().to_string(),
                            _ => key.lines.push(line.to_string()),
                        }
                    } else {
                        key.lines.push(line.to_string());
                    }
                }
                if let Some(caps) = re_shape_id.captures(line) {
                    pending_shape = caps[1].parse().ok();
                }
                if let Some(caps) = re_shape_val.captures(line) {
                    if let Some(id) = pending_shape {
                        let var = caps[1].to_ascii_lowercase();
                        if !sliders.iter().any(|s: &WardrobeSlider| s.var == var) {
                            sliders.push(WardrobeSlider {
                                default: vars.get(&var).copied().unwrap_or(0.0),
                                var,
                                shapekey_id: id,
                            });
                        }
                    }
                }
            }
            flush_key(&mut key, &mut keys, &mut seen_keys);
        }
    }
    if let Some(ov) = var_overrides {
        for (k, v) in ov {
            let name = if k.starts_with('$') {
                k.to_ascii_lowercase()
            } else {
                format!("${}", k.to_ascii_lowercase())
            };
            vars.insert(name, *v);
        }
    }
    for s in &mut sliders {
        if let Some(v) = vars.get(&s.var) {
            s.default = *v;
        }
    }
    Ok(RuntimeSpec { vars, keys, sliders })
}

fn write_shapekey_deltas(
    mod_root: &Path,
    dummy_mesh: &Path,
    dest: &Path,
    sliders: &[WardrobeSlider],
) -> Result<()> {
    if sliders.is_empty() {
        return Ok(());
    }
    let Some((offsets, ids, deltas)) = read_shapekey_buffers(mod_root) else {
        return Ok(());
    };
    let vmap: Vec<(u32, u32)> = fs::read_to_string(dummy_mesh.join("wwmi_vmap.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if vmap.is_empty() {
        return Ok(());
    }
    let packed_count = vmap.iter().map(|(_, p)| *p).max().unwrap_or(0) as usize + 1;
    let mut orig_to_packed: HashMap<u32, Vec<u32>> = HashMap::new();
    for (orig, packed) in vmap {
        orig_to_packed.entry(orig).or_default().push(packed);
    }
    for slider in sliders {
        let mut buf = vec![0f32; packed_count * 3];
        if let Some(entries) = shapekey_entries(&offsets, slider.shapekey_id) {
            for entry in entries {
                let Some(&vid) = ids.get(entry) else { continue };
                let base = entry * 6;
                if base + 2 >= deltas.len() {
                    continue;
                }
                let dx = deltas[base];
                let dy = deltas[base + 1];
                let dz = deltas[base + 2];
                if let Some(packed) = orig_to_packed.get(&vid) {
                    for &p in packed {
                        let i = p as usize * 3;
                        if i + 2 < buf.len() {
                            buf[i] = dx;
                            buf[i + 1] = dy;
                            buf[i + 2] = dz;
                        }
                    }
                }
            }
        }
        let bytes: Vec<u8> = buf.iter().flat_map(|f| f.to_le_bytes()).collect();
        fs::write(dest.join(format!("Shape_{}.buf", slider.shapekey_id)), bytes)?;
    }
    Ok(())
}

fn read_shapekey_buffers(mod_root: &Path) -> Option<(Vec<u32>, Vec<u32>, Vec<f32>)> {
    let mut offset = None;
    let mut ids = None;
    let mut delta = None;
    let mut stack = vec![mod_root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            if name == "shapekeyoffset.buf" {
                offset = fs::read(&p).ok();
            } else if name == "shapekeyvertexid.buf" {
                ids = fs::read(&p).ok();
            } else if name == "shapekeyvertexoffset.buf" {
                delta = fs::read(&p).ok();
            }
        }
    }
    let offset = offset?;
    let ids = ids?;
    let delta = delta?;
    let offsets: Vec<u32> = offset.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let ids: Vec<u32> = ids.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let mut deltas = Vec::new();
    for chunk in delta.chunks_exact(2) {
        let bits = u16::from_le_bytes([chunk[0], chunk[1]]);
        deltas.push(half_to_f32(bits));
    }
    Some((offsets, ids, deltas))
}

fn shapekey_entries(offsets: &[u32], shapekey_id: u32) -> Option<std::ops::Range<usize>> {
    let batch = (shapekey_id / 127) as usize;
    let local = (shapekey_id % 127) as usize;
    let base = batch * 128;
    let start = *offsets.get(base + local)? as usize;
    let end = *offsets.get(base + local + 1)? as usize;
    (end >= start).then_some(start..end)
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let frac = (bits & 0x3ff) as u32;
    let f = if exp == 0 {
        if frac == 0 {
            sign << 31
        } else {
            let mut e = 127 - 15;
            let mut f = frac;
            while f & 0x400 == 0 {
                f <<= 1;
                e -= 1;
            }
            (sign << 31) | ((e as u32) << 23) | ((f & 0x3ff) << 13)
        }
    } else if exp == 31 {
        (sign << 31) | 0x7f80_0000 | (frac << 13)
    } else {
        (sign << 31) | ((exp + 127 - 15) << 23) | (frac << 13)
    };
    f32::from_bits(f)
}

/// Swap a library skeleton onto the wardrobe mesh used by the stage.
pub fn apply_wardrobe_skeleton(skeleton_dir: &Path, char_id: &str, sk: &mut Skeleton, slot: Option<usize>) -> bool {
    let Some(file) = load_wardrobe(skeleton_dir, char_id) else {
        return false;
    };
    let map = skeleton_dir.join(format!("{char_id}_wardrobe_bone_map.json"));
    if !map.is_file() {
        return false;
    }
    let Ok(loaded) = Skeleton::load_file(&map) else {
        return false;
    };
    sk.sections = loaded.sections;
    sk.mesh_dir = loaded.mesh_dir;
    let prefix = actor_prefix(slot);
    for sec in &mut sk.sections {
        if !sec.show_if.is_empty() {
            sec.show_if = rewrite_var_token(&sec.show_if, &prefix);
        }
        for dye in &mut sec.dyes {
            dye.cond = rewrite_var_token(&dye.cond, &prefix);
        }
    }
    let _ = file;
    true
}

pub fn ensure_wardrobe(
    skeleton_dir: &Path,
    char_id: &str,
    source: &Path,
    base: Option<&str>,
    host: Option<&str>,
    vars: Option<&HashMap<String, f64>>,
    pak: Option<&PakSource>,
) -> Result<()> {
    if load_wardrobe(skeleton_dir, char_id).is_some()
        && wardrobe_dir(skeleton_dir, char_id).join("Position.buf").is_file()
    {
        return Ok(());
    }
    write_wardrobe_sidecar(source, base, char_id, host, skeleton_dir, vars, pak, &|_| {})
}

/// After the stage ini is written, add original wardrobe keys and slider shaders.
pub fn inject_stage_wardrobe(
    mod_dir: &Path,
    actors: &[(String, PathBuf, Option<usize>)],
) -> Result<()> {
    if actors.is_empty() {
        return Ok(());
    }
    let ini_path = mod_dir.join("mod.ini");
    let mut ini = fs::read_to_string(&ini_path).with_context(|| format!("read {}", ini_path.display()))?;
    let mut extra = String::from("\n; ---- WWMI wardrobe hotkeys (live, no rebake) ----\n");
    let mut shape_tail = String::new();
    let mut any_shape = false;
    for (char_id, skel_dir, slot) in actors {
        let Some(file) = load_wardrobe(skel_dir, char_id) else { continue };
        let prefix = actor_prefix(*slot);
        extra.push_str(&format!("\n; wardrobe {char_id}\n"));
        for (k, v) in namespaced_vars(&file.vars, &prefix) {
            extra.push_str(&format!("global {k} = {v}\n"));
        }
        for (i, key) in file.keys.iter().enumerate() {
            if key.key.to_ascii_uppercase().contains("LBUTTON")
                || key.key.to_ascii_uppercase().contains("RBUTTON")
            {
                continue;
            }
            extra.push_str(&format!("\n[KeyW_{prefix}{i}]\n"));
            extra.push_str(&format!("key = {}\n", key.key));
            if !key.back.is_empty() {
                extra.push_str(&format!("back = {}\n", key.back));
            }
            if !key.typ.is_empty() {
                extra.push_str(&format!("type = {}\n", key.typ));
            }
            for line in &key.lines {
                extra.push_str(&rewrite_var_token(line, &prefix));
                extra.push('\n');
            }
        }
        if !file.sliders.is_empty() {
            any_shape = true;
            let mesh_tag = match slot {
                None => "Custom".to_string(),
                Some(n) => format!("P{n}"),
            };
            let vert_count = fs::metadata(
                wardrobe_dir(skel_dir, char_id).join("Position.buf"),
            )
            .map(|m| m.len() / 12)
            .unwrap_or(0);
            shape_tail.push_str(&format!(
                "\n[ResourceW{prefix}BasePos]\ntype = Buffer\nformat = DXGI_FORMAT_R32_FLOAT\nfilename = Meshes/{mesh_tag}WardrobeBase.buf\n\n"
            ));
            let base_name = match slot {
                None => "Meshes/Position.buf".to_string(),
                Some(n) => format!("Meshes/P{n}_Position.buf"),
            };
            let _ = fs::copy(mod_dir.join(&base_name), mod_dir.join("Meshes").join(format!("{mesh_tag}WardrobeBase.buf")));
            for slider in &file.sliders {
                let src = wardrobe_dir(skel_dir, char_id).join(format!("Shape_{}.buf", slider.shapekey_id));
                if !src.is_file() {
                    continue;
                }
                let dst_name = format!("{mesh_tag}Shape_{}.buf", slider.shapekey_id);
                fs::copy(&src, mod_dir.join("Meshes").join(&dst_name))?;
                shape_tail.push_str(&format!(
                    "[ResourceW{prefix}Shape{}]\ntype = Buffer\nformat = DXGI_FORMAT_R32_FLOAT\nfilename = Meshes/{dst_name}\n\n",
                    slider.shapekey_id
                ));
            }
            shape_tail.push_str(&format!(
                "[ResourceW{prefix}PosRW]\ntype = RWBuffer\nformat = R32_FLOAT\narray = {}\n\n",
                vert_count * 3
            ));
            shape_tail.push_str(&format!("[CommandList_W{prefix}Shape]\n"));
            shape_tail.push_str(&format!("cs-t101 = ref ResourceW{prefix}BasePos\n"));
            for slider in &file.sliders {
                let var = format!("${prefix}{}", slider.var.trim_start_matches('$'));
                shape_tail.push_str(&format!(
                    "cs-t102 = ref ResourceW{prefix}Shape{}\n\
x = {vert_count}\n\
y = {var}\n\
cs-u0 = ref ResourceW{prefix}PosRW\n\
run = CustomShaderWardrobeShape\n",
                    slider.shapekey_id
                ));
                shape_tail.push_str(&format!(
                    "ResourceW{prefix}BasePos = copy ResourceW{prefix}PosRW\n"
                ));
            }
            shape_tail.push_str("cs-t101 = null\ncs-t102 = null\ncs-u0 = null\n");
            match slot {
                None => {
                    shape_tail.push_str(&format!(
                        "ResourceCustomPositionBuffer = copy ResourceW{prefix}PosRW\n\n"
                    ));
                }
                Some(n) => {
                    shape_tail.push_str(&format!(
                        "ResourceP{n}Position = copy ResourceW{prefix}PosRW\n\n"
                    ));
                }
            }
        }
    }
    if any_shape {
        fs::create_dir_all(mod_dir.join("Shaders"))?;
        crate::bake::write_atomic(
            &mod_dir.join("Shaders").join("WardrobeShapeOverride.hlsl"),
            crate::embedded::wardrobe_shape_hlsl()?.as_bytes(),
        )?;
            shape_tail.push_str(
            "[CustomShaderWardrobeShape]\ncs = Shaders/WardrobeShapeOverride.hlsl\n\
vs = null\nps = null\nhs = null\nds = null\ngs = null\n\
dispatch = 1024, 1, 1\n",
        );
        for (char_id, _, slot) in actors {
            let Some(file) = load_wardrobe(&actors.iter().find(|a| a.0 == *char_id).map(|a| a.1.clone()).unwrap_or_default(), char_id) else { continue };
            if file.sliders.is_empty() {
                continue;
            }
            let prefix = actor_prefix(*slot);
            match slot {
                None => {
                    ini = ini.replace(
                        "[CommandList_OverrideCustomMesh]\n",
                        &format!("[CommandList_OverrideCustomMesh]\nrun = CommandList_W{prefix}Shape\n"),
                    );
                }
                Some(n) => {
                    ini = ini.replace(
                        &format!("[CommandList_P{n}_SetMesh]\n"),
                        &format!("[CommandList_P{n}_SetMesh]\nrun = CommandList_W{prefix}Shape\n"),
                    );
                }
            }
        }
    }
    let mut globals = String::new();
    let mut keys = String::from("\n; ---- WWMI wardrobe hotkeys (live, no rebake) ----\n");
    for line in extra.lines() {
        if line.starts_with("global ") {
            globals.push_str(line);
            globals.push('\n');
        } else {
            keys.push_str(line);
            keys.push('\n');
        }
    }
    if let Some(pos) = ini.find("[Constants]") {
        if let Some(nl) = ini[pos..].find('\n') {
            ini.insert_str(pos + nl + 1, &globals);
        }
    } else {
        ini.push_str("[Constants]\n");
        ini.push_str(&globals);
    }
    ini.push_str(&keys);
    ini.push_str(&shape_tail);
    crate::bake::write_atomic(&ini_path, ini.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_original_toggle_vars_into_actor_namespace() {
        assert_eq!(rewrite_var_token("$dress == 1", "wai_h_"), "$wai_h_dress == 1");
        assert_eq!(
            rewrite_var_token("$shoetoggle = 0,1,2", "wai_p1_"),
            "$wai_p1_shoetoggle = 0,1,2"
        );
    }

    #[test]
    fn shapekey_batch_range_uses_exported_offsets() {
        let mut offsets = vec![0u32; 128];
        offsets[1] = 2;
        offsets[2] = 2;
        assert_eq!(shapekey_entries(&offsets, 0), Some(0..2));
        assert_eq!(shapekey_entries(&offsets, 1), Some(2..2));
    }
}
