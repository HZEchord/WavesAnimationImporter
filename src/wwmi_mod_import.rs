use crate::archive::{extract, is_archive, is_zip};
use crate::fmodel_char::{
    classify_primitive, compact_primitive_bones, compute_rgba_dhash, decode_dds_rgba8,
    write_character_bundle, write_dds_bc3, write_dds_rgba8, BundleSummary, CharacterEntry, CharactersFile, PrimCloud,
    KNOWN_FMODEL_NAMES,
};
use crate::pak_reader::{
    discover_store_characters, import_character_from_store, parse_skeletal_mesh, AssetStore,
    KuroPakStore,
};
use crate::skeleton::{BoneJson, SectionDef};
use crate::wwmi_base::{
    align_parts, find_base_in_game, plan_textures, ModComponent, read_mod_components, GameTextures, ModTexture, PakSource,
    TexturePlan, Thumb,
};
use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for ch in text.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_us = false;
        } else if !prev_us && !out.is_empty() {
            out.push('_');
            prev_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.len() > 28 {
        out.truncate(28);
        while out.ends_with('_') {
            out.pop();
        }
    }
    if out.is_empty() {
        "skin".to_string()
    } else {
        out
    }
}

fn is_srgb_dxgi(dxgi: u32) -> bool {
    matches!(dxgi, 29 | 72 | 75 | 78 | 91 | 99)
}

#[derive(Debug, Clone)]
pub struct DdsHeaderInfo {
    pub width: u32,
    pub height: u32,
    pub dxgi_format: u32,
    pub is_srgb: bool,
}

pub fn inspect_dds_header(path: &Path) -> Option<DdsHeaderInfo> {
    let mut f = File::open(path).ok()?;
    let mut buf = [0u8; 148];
    let n = f.read(&mut buf).ok()?;
    if n < 128 || &buf[0..4] != b"DDS " {
        return None;
    }
    let height = u32::from_le_bytes(buf[12..16].try_into().ok()?);
    let width = u32::from_le_bytes(buf[16..20].try_into().ok()?);
    let pf_flags = u32::from_le_bytes(buf[80..84].try_into().ok()?);
    let fourcc: [u8; 4] = buf[84..88].try_into().ok()?;
    if (pf_flags & 0x4) != 0 && &fourcc == b"DX10" && n >= 132 {
        let dxgi = u32::from_le_bytes(buf[128..132].try_into().ok()?);
        return Some(DdsHeaderInfo {
            width,
            height,
            dxgi_format: dxgi,
            is_srgb: is_srgb_dxgi(dxgi),
        });
    }
    let dxgi = match &fourcc {
        b"DXT1" => 71,
        b"DXT3" => 74,
        b"DXT5" => 77,
        b"ATI2" | b"BC5U" => 83,
        _ => 28,
    };
    Some(DdsHeaderInfo {
        width,
        height,
        dxgi_format: dxgi,
        is_srgb: false,
    })
}

const fn build_crc32c_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if (c & 1) != 0 { (c >> 1) ^ 0x82F6_3B78 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static CRC32C_TABLE: [u32; 256] = build_crc32c_table();

fn crc32c_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = crc ^ 0xFFFF_FFFF;
    for &b in data {
        c = CRC32C_TABLE[((c ^ (b as u32)) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn typeless_dxgi(dxgi: u32) -> u32 {
    match dxgi {
        98 | 99 => 97,
        77 | 78 => 76,
        71 | 72 => 70,
        83 | 84 => 82,
        28 | 29 => 27,
        87 | 91 => 90,
        61 => 60,
        other => other,
    }
}

fn extract_t_hash_from_name(name: &str) -> Option<u32> {
    let re = Regex::new(r"(?i)(?:^|[\s_\-])t=([0-9a-f]{8})(?:$|[^0-9a-f])").unwrap();
    let caps = re.captures(name)?;
    u32::from_str_radix(&caps[1], 16).ok()
}

fn is_mod_tex_file(path: &Path, from_ini_resource: bool) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "dds" {
        return true;
    }
    if !matches!(ext.as_str(), "jpg" | "jpeg" | "png") {
        return false;
    }
    let stem_low = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bad_ui = [
        "preview",
        "screenshot",
        "banner",
        "menu",
        "button",
        "logo",
        "icon",
        "guide",
        "help",
        "cover",
        "thumb",
    ];
    if bad_ui.iter().any(|kw| stem_low.contains(kw)) {
        return false;
    }
    let in_ui_dir = path.components().any(|c| {
        let seg = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(seg.as_str(), "ui" | "menu" | "menus" | "preview" | "previews" | "icons")
    });
    if in_ui_dir {
        return false;
    }
    if from_ini_resource {
        return true;
    }
    let in_tex_dir = path.components().any(|c| {
        let seg = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        seg == "textures" || seg == "texture"
    });
    in_tex_dir
        && (stem_low.contains("t=")
            || stem_low.contains("c=")
            || stem_low.contains("component")
            || stem_low.contains("unorm")
            || stem_low.contains("srgb")
            || stem_low.contains("bc7")
            || stem_low.contains("diffuse")
            || stem_low.contains("normal")
            || stem_low.contains("lightmap")
            || stem_low.len() >= 8 && stem_low.bytes().take(8).all(|b| b.is_ascii_hexdigit()))
}

fn inspect_jpeg_header(path: &Path) -> Option<(u32, u32, u8)> {
    let mut f = File::open(path).ok()?;
    let mut buf = vec![0u8; 65_536];
    let n = f.read(&mut buf).ok()?;
    let b = &buf[..n];
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 1 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < b.len() && b[i] == 0xFF {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let marker = b[i];
        i += 1;
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if i + 2 > b.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([b[i], b[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > b.len() {
            if matches!(
                marker,
                0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
            ) && i + 8 <= b.len()
            {
                let h = u16::from_be_bytes([b[i + 3], b[i + 4]]) as u32;
                let w = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                let comps = b[i + 7];
                if w > 0 && h > 0 {
                    return Some((w, h, comps));
                }
            }
            break;
        }
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) && seg_len >= 8
        {
            let h = u16::from_be_bytes([b[i + 3], b[i + 4]]) as u32;
            let w = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let comps = b[i + 7];
            if w > 0 && h > 0 {
                return Some((w, h, comps));
            }
        }
        i += seg_len;
    }
    None
}

#[derive(Debug, Clone)]
struct DdsProbe {
    width: u32,
    height: u32,
    dxgi: u32,
    is_srgb: bool,
    comp_indices: Option<Vec<i32>>,
    is_author_modified: bool,
    is_rg_normal: bool,
    is_flat_mask: bool,
    is_zero_alpha_gray_id: bool,
    is_zero_alpha_color_mask: bool,
    dhash: Option<u64>,
    thumb: Option<Thumb>,
}

fn probe_dds(path: &Path) -> Option<DdsProbe> {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let stem_low = stem.to_ascii_lowercase();
    let ext_low = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let comp_indices = dds_component_indices(stem);
    let thash = extract_t_hash_from_name(stem);

    if matches!(ext_low.as_str(), "jpg" | "jpeg") {
        let (w, h, comps) = inspect_jpeg_header(path).unwrap_or((1024, 1024, 3));
        let (dxgi, is_srgb) = if stem_low.contains("r8_unorm")
            || stem_low.ends_with("-r8")
            || stem_low.ends_with("_r8")
            || comps == 1
        {
            (61, false)
        } else if stem_low.contains("srgb") {
            (29, true)
        } else if stem_low.contains("unorm")
            || stem_low.contains("bc5")
            || stem_low.contains("normal")
            || stem_low.contains("_n")
            || stem_low.contains("_hm")
            || stem_low.contains("_ftm")
            || stem_low.contains("_id")
        {
            (28, false)
        } else {
            (29, true)
        };
        return Some(DdsProbe {
            width: w,
            height: h,
            dxgi,
            is_srgb,
            comp_indices,
            is_author_modified: true,
            is_rg_normal: false,
            is_flat_mask: false,
            is_zero_alpha_gray_id: false,
            is_zero_alpha_color_mask: false,
            dhash: None,
            thumb: None,
        });
    }
    if ext_low == "png" {
        let f = File::open(path).ok()?;
        let reader = png::Decoder::new(std::io::BufReader::new(f)).read_info().ok()?;
        let info = reader.info();
        let (dxgi, is_srgb) = if stem_low.contains("r8_unorm")
            || stem_low.ends_with("_r8")
            || matches!(info.color_type, png::ColorType::Grayscale)
        {
            (61, false)
        } else if (stem_low.contains("unorm") && !stem_low.contains("srgb"))
            || stem_low.contains("bc5")
            || stem_low.contains("normal")
            || stem_low.contains("_n")
            || stem_low.contains("_hm")
            || stem_low.contains("_ftm")
            || stem_low.contains("_id")
        {
            (28, false)
        } else {
            (29, true)
        };
        return Some(DdsProbe {
            width: info.width,
            height: info.height,
            dxgi,
            is_srgb,
            comp_indices,
            is_author_modified: true,
            is_rg_normal: false,
            is_flat_mask: false,
            is_zero_alpha_gray_id: false,
            is_zero_alpha_color_mask: false,
            dhash: None,
            thumb: None,
        });
    }

    if let Some(dec) = decode_dds_rgba8(path) {
        let mut is_author_modified = true;
        if let Some(expected) = thash {
            if let Some(mip0) = dec.raw_bytes.get(dec.header_len..dec.header_len + dec.mip0_len) {
                let c0 = crc32c_update(0, mip0);
                let max_dim = dec.width.max(dec.height).max(1);
                let mips_full = (max_dim as f64).log2().floor() as u32 + 1;
                let tless = typeless_dxgi(dec.dxgi);
                'hash_chk: for ml in [mips_full, 1, mips_full.saturating_sub(1)] {
                    for fm in [tless, dec.dxgi, 87, 90, 27, 28] {
                        let vals = [dec.width, dec.height, ml, 1, fm, 1, 0, 0, 8, 0, 0];
                        let mut desc = [0u8; 44];
                        for (idx, val) in vals.iter().enumerate() {
                            desc[idx * 4..idx * 4 + 4].copy_from_slice(&val.to_le_bytes());
                        }
                        if crc32c_update(c0, &desc) == expected {
                            is_author_modified = false;
                            break 'hash_chk;
                        }
                    }
                }
            }
        }

        let n_px = (dec.rgba.len() / 4).max(1);
        let step = (n_px / 16_384).max(1);
        let mut cnt = 0u64;
        let mut sum_r = 0u64;
        let mut sum_g = 0u64;
        let mut sum_b = 0u64;
        let mut sum_a = 0u64;
        let mut low_b = 0u64;
        let mut low_a = 0u64;
        let mut gray = 0u64;
        let mut mid_rg_packed = 0u64;
        let mut active_non_pad = 0u64;
        let mut active_extreme_r = 0u64;
        for px in dec.rgba.chunks_exact(4).step_by(step) {
            let (r, g, b, a) = (px[0], px[1], px[2], px[3]);
            sum_r += r as u64;
            sum_g += g as u64;
            sum_b += b as u64;
            sum_a += a as u64;
            if b <= 20 {
                low_b += 1;
            }
            if a <= 16 {
                low_a += 1;
            }
            if r.abs_diff(g).max(g.abs_diff(b)) <= 6 {
                gray += 1;
            }
            let is_pad = (a <= 8 && r >= 250 && g >= 250 && b >= 250)
                || (a <= 8 && r <= 5 && g <= 5 && b <= 5);
            if !is_pad {
                active_non_pad += 1;
                // WuWa `_N` maps store Normal.XY in RG (~128) and either 0 or Metallic (~0..75) in B.
                if (85..=175).contains(&r) && (85..=175).contains(&g) && b <= 95 {
                    mid_rg_packed += 1;
                }
                if r <= 16 || r >= 239 {
                    active_extreme_r += 1;
                }
            }
            cnt += 1;
        }
        let fc = cnt.max(1) as f64;
        let mean_r = sum_r as f64 / fc;
        let mean_g = sum_g as f64 / fc;
        let mean_a = sum_a as f64 / fc;
        let mean_b = sum_b as f64 / fc;
        let frac_low_b = low_b as f64 / fc;
        let frac_low_a = low_a as f64 / fc;
        let frac_gray = gray as f64 / fc;
        let (active_frac_mid_rg, active_frac_ext_r) = if active_non_pad >= 64 {
            (
                mid_rg_packed as f64 / (active_non_pad as f64),
                active_extreme_r as f64 / (active_non_pad as f64),
            )
        } else {
            (0.0, 0.0)
        };
        let large_tex = dec.width >= 256 && dec.height >= 256;

        let is_rg_normal = large_tex
            && active_frac_ext_r <= 0.20
            && ((frac_low_b >= 0.75
                && (85.0..=175.0).contains(&mean_r)
                && (85.0..=175.0).contains(&mean_g))
                || active_frac_mid_rg >= 0.60);
        // Linear (`!is_srgb`) colour ID / type masks use bimodal 0/255 R regions rather than ~128 RG normals.
        let is_flat_mask = !is_rg_normal
            && !dec.is_srgb
            && large_tex
            && frac_gray < 0.85
            && active_frac_mid_rg < 0.20
            && active_frac_ext_r >= 0.75;
        let is_zero_alpha_gray_id =
            large_tex && frac_low_a >= 0.90 && mean_a <= 16.0 && frac_gray >= 0.92;
        let is_zero_alpha_color_mask = large_tex
            && frac_low_a >= 0.80
            && mean_a <= 25.0
            && !is_zero_alpha_gray_id
            && (mean_r >= 110.0 || mean_g >= 110.0 || mean_b >= 110.0);

        let dhash = compute_rgba_dhash(&dec.rgba, dec.width, dec.height);
        return Some(DdsProbe {
            width: dec.width,
            height: dec.height,
            dxgi: dec.dxgi,
            is_srgb: dec.is_srgb,
            comp_indices,
            is_author_modified,
            is_rg_normal,
            is_flat_mask,
            is_zero_alpha_gray_id,
            is_zero_alpha_color_mask,
            dhash,
            thumb: Thumb::new(&dec.rgba, dec.width as usize, dec.height as usize),
        });
    }

    let info = inspect_dds_header(path)?;
    Some(DdsProbe {
        width: info.width,
        height: info.height,
        dxgi: info.dxgi_format,
        is_srgb: info.is_srgb,
        comp_indices,
        is_author_modified: true,
        is_rg_normal: false,
        is_flat_mask: false,
        is_zero_alpha_gray_id: false,
        is_zero_alpha_color_mask: false,
        dhash: None,
        thumb: None,
    })
}

fn classify_dds_probe(
    probe: Option<&DdsProbe>,
    stem_and_res: &str,
    comp_kind: &str,
    slot_hint: &str,
) -> &'static str {
    let slot_low = slot_hint.trim().to_ascii_lowercase();
    if slot_low.contains("rabbitfx\\diffuse") || slot_low.ends_with("\\diffuse") {
        return "diffuse";
    }
    if slot_low.contains("rabbitfx\\normalmap") || slot_low.ends_with("\\normalmap") {
        return if matches!(comp_kind, "hair" | "bangs") {
            "hair_mask"
        } else {
            "normal"
        };
    }
    if slot_low.contains("rabbitfx\\lightmap") || slot_low.ends_with("\\lightmap") {
        return if matches!(comp_kind, "hair" | "bangs") {
            "hair_mask"
        } else {
            "type_mask"
        };
    }
    let tag = stem_and_res.to_ascii_lowercase();
    if tag.contains("_skin") || tag.contains("skinramp") || tag.contains("ramp") {
        return "skin";
    }
    if tag.contains("_hm") || tag.contains("hairmask") || tag.contains("hair_mask") || tag.contains("_sdf") {
        return "hair_mask";
    }
    if tag.contains("_ftm") || tag.contains("typemask") || tag.contains("type_mask") {
        return "type_mask";
    }
    if tag.contains("_rgid")
        || tag.contains("regionid")
        || tag.contains("region_id")
        || (tag.contains("region") && !probe.is_some_and(|p| p.is_srgb))
    {
        return "region_id";
    }
    if (tag.contains("_id")
        || tag.contains("idmap")
        || tag.contains("idmask")
        || tag.contains("id_mask"))
        && !tag.ends_with("guid")
    {
        return if comp_kind == "face" { "type_mask" } else { "id_mask" };
    }
    let re_n = Regex::new(r"(?:^|[_\-\s])n$").unwrap();
    let stem_only = tag.split_whitespace().last().unwrap_or("");
    if tag.contains("normal")
        || tag.contains("lightmap")
        || tag.contains("_n")
        || tag.contains("-n")
        || re_n.is_match(stem_only)
    {
        return if matches!(comp_kind, "hair" | "bangs") {
            "hair_mask"
        } else {
            "normal"
        };
    }
    if tag.contains("mask") && matches!(comp_kind, "bangs" | "hair") {
        return "hair_mask";
    }
    let re_d = Regex::new(r"(?:^|[_\-\s])d$").unwrap();
    if tag.contains("diffuse")
        || tag.contains("albedo")
        || tag.contains("basecolor")
        || tag.contains("maintex")
        || tag.contains("color")
        || re_d.is_match(stem_only)
    {
        return "diffuse";
    }

    if let Some(p) = probe {
        if p.height > 0 && p.height <= 64 && p.width >= 128 {
            return "skin";
        }
        // A lighting texture shared by all characters.
        if p.width == 512 && p.height == 512 && p.dxgi == 78 {
            return "shared";
        }
        if p.dxgi == 61 || p.dxgi == 80 || p.is_zero_alpha_gray_id {
            return "region_id";
        }
        if matches!(p.dxgi, 28 | 87) && !p.is_srgb && p.width >= 1024 && p.height >= 1024 {
            return if matches!(comp_kind, "face" | "eye") {
                "hair_mask"
            } else {
                "region_id"
            };
        }
        if p.is_flat_mask {
            return match comp_kind {
                "hair" | "bangs" => "hair_mask",
                "face" => "type_mask",
                _ => "id_mask",
            };
        }
        if p.is_rg_normal {
            return if matches!(comp_kind, "hair" | "bangs") {
                "hair_mask"
            } else {
                "normal"
            };
        }
        if matches!(p.dxgi, 98 | 83 | 84) {
            return if matches!(comp_kind, "hair" | "bangs") {
                "hair_mask"
            } else {
                "normal"
            };
        }
        if matches!(p.dxgi, 71 | 77) || p.is_zero_alpha_color_mask {
            return "type_mask";
        }
        if slot_hint.eq_ignore_ascii_case("ps-t0") || p.is_srgb {
            return "diffuse";
        }
        // Tiny linear (`!is_srgb`, RGBA8_UNORM) dummy placeholder textures (`4x4`..`16x16`)
        // shipped in custom-mesh WWMI mods neutralize mask slots rather than supplying colour.
        if matches!(p.dxgi, 28 | 87) && p.width <= 16 && p.height <= 16 {
            return "type_mask";
        }
        if p.width < 256 && p.height < 256 {
            return "diffuse";
        }
        return "type_mask";
    }
    if slot_hint.eq_ignore_ascii_case("ps-t0") {
        return "diffuse";
    }
    if slot_hint.eq_ignore_ascii_case("ps-t1") {
        return if matches!(comp_kind, "bangs" | "hair") {
            "hair_mask"
        } else {
            "normal"
        };
    }
    "diffuse"
}

fn dds_component_indices(stem: &str) -> Option<Vec<i32>> {
    let re = Regex::new(r"(?i)(?:components?|part|(?:^|[\s_\-])c=)[\s_\-]*(\d+(?:[_\-]+\d+)*)").unwrap();
    let caps = re.captures(stem)?;
    let list: Vec<i32> = caps[1]
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<i32>().ok())
        .collect();
    if list.is_empty() {
        None
    } else {
        Some(list)
    }
}

// ---- Recursive-descent WWMI .ini condition evaluator ----

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Not,
    Or,
    And,
    Eq,
    Ne,
    Le,
    Ge,
    Lt,
    Gt,
    Plus,
    Minus,
    Mul,
    Div,
    FloorDiv,
    Mod,
    LParen,
    RParen,
}

fn tokenize_cond(expr: &str) -> Vec<Tok> {
    let bytes = expr.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if i + 2 < bytes.len() {
            let matched3 = match &bytes[i..i + 3] {
                b"===" => Some(Tok::Eq),
                b"!==" => Some(Tok::Ne),
                _ => None,
            };
            if let Some(t) = matched3 {
                toks.push(t);
                i += 3;
                continue;
            }
        }
        if i + 1 < bytes.len() {
            let matched = match &bytes[i..i + 2] {
                b"||" => Some(Tok::Or),
                b"&&" => Some(Tok::And),
                b"==" => Some(Tok::Eq),
                b"!=" => Some(Tok::Ne),
                b"<=" => Some(Tok::Le),
                b">=" => Some(Tok::Ge),
                b"//" => Some(Tok::FloorDiv),
                _ => None,
            };
            if let Some(t) = matched {
                toks.push(t);
                i += 2;
                continue;
            }
        }
        match c {
            '!' => {
                toks.push(Tok::Not);
                i += 1;
            }
            '<' => {
                toks.push(Tok::Lt);
                i += 1;
            }
            '>' => {
                toks.push(Tok::Gt);
                i += 1;
            }
            '+' => {
                toks.push(Tok::Plus);
                i += 1;
            }
            '-' => {
                toks.push(Tok::Minus);
                i += 1;
            }
            '*' => {
                toks.push(Tok::Mul);
                i += 1;
            }
            '/' => {
                toks.push(Tok::Div);
                i += 1;
            }
            '%' => {
                toks.push(Tok::Mod);
                i += 1;
            }
            '(' => {
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                toks.push(Tok::RParen);
                i += 1;
            }
            '0'..='9' | '.' => {
                let start = i;
                if expr[i..].starts_with("0x") || expr[i..].starts_with("0X") {
                    i += 2;
                    while i < bytes.len() && (bytes[i] as char).is_ascii_hexdigit() {
                        i += 1;
                    }
                    let v = u64::from_str_radix(&expr[start + 2..i], 16).unwrap_or(0) as f64;
                    toks.push(Tok::Num(v));
                } else {
                    while i < bytes.len() {
                        let ch = bytes[i] as char;
                        if ch.is_ascii_digit() || ch == '.' {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                    let v: f64 = expr[start..i].parse().unwrap_or(0.0);
                    toks.push(Tok::Num(v));
                }
            }
            '$' | '\\' | 'a'..='z' | 'A'..='Z' | '_' => {
                let start = i;
                let rest_low = expr[start..].get(..3).unwrap_or("").to_ascii_lowercase();
                let is_reg = matches!(
                    rest_low.as_str(),
                    "vs-" | "ps-" | "cs-" | "gs-" | "hs-" | "ds-"
                );
                i += 1;
                let mut seen_dash = false;
                while i < bytes.len() {
                    let ch = bytes[i] as char;
                    if !ch.is_ascii() || ch.is_ascii_alphanumeric() || matches!(ch, '_' | '\\' | '$' | '.') {
                        i += 1;
                    } else if is_reg && ch == '-' && !seen_dash {
                        seen_dash = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                toks.push(Tok::Ident(expr[start..i].to_ascii_lowercase()));
            }
            _ => {
                i += 1;
            }
        }
    }
    toks
}

struct CondParser<'a> {
    toks: Vec<Tok>,
    pos: usize,
    env: &'a HashMap<String, f64>,
}

impl<'a> CondParser<'a> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }
    fn parse_or(&mut self) -> f64 {
        let mut lhs = self.parse_and();
        while matches!(self.peek(), Some(Tok::Or)) {
            self.next();
            let rhs = self.parse_and();
            lhs = if lhs.abs() > 1e-6 || rhs.abs() > 1e-6 {
                1.0
            } else {
                0.0
            };
        }
        lhs
    }
    fn parse_and(&mut self) -> f64 {
        let mut lhs = self.parse_cmp();
        while matches!(self.peek(), Some(Tok::And)) {
            self.next();
            let rhs = self.parse_cmp();
            lhs = if lhs.abs() > 1e-6 && rhs.abs() > 1e-6 {
                1.0
            } else {
                0.0
            };
        }
        lhs
    }
    fn parse_cmp(&mut self) -> f64 {
        let mut lhs = self.parse_add();
        while let Some(op) = self.peek().cloned() {
            match op {
                Tok::Eq | Tok::Ne | Tok::Le | Tok::Ge | Tok::Lt | Tok::Gt => {
                    self.next();
                    let rhs = self.parse_add();
                    let ok = match op {
                        Tok::Eq => (lhs - rhs).abs() < 1e-5,
                        Tok::Ne => (lhs - rhs).abs() >= 1e-5,
                        Tok::Le => lhs <= rhs + 1e-5,
                        Tok::Ge => lhs >= rhs - 1e-5,
                        Tok::Lt => lhs < rhs - 1e-5,
                        Tok::Gt => lhs > rhs + 1e-5,
                        _ => false,
                    };
                    lhs = if ok { 1.0 } else { 0.0 };
                }
                _ => break,
            }
        }
        lhs
    }
    fn parse_add(&mut self) -> f64 {
        let mut lhs = self.parse_mul();
        while let Some(op) = self.peek().cloned() {
            match op {
                Tok::Plus | Tok::Minus => {
                    self.next();
                    let rhs = self.parse_mul();
                    lhs = if op == Tok::Plus {
                        lhs + rhs
                    } else {
                        lhs - rhs
                    };
                }
                _ => break,
            }
        }
        lhs
    }
    fn parse_mul(&mut self) -> f64 {
        let mut lhs = self.parse_unary();
        while let Some(op) = self.peek().cloned() {
            match op {
                Tok::Mul | Tok::Div | Tok::FloorDiv | Tok::Mod => {
                    self.next();
                    let rhs = self.parse_unary();
                    lhs = match op {
                        Tok::Mul => lhs * rhs,
                        Tok::Div => {
                            if rhs.abs() > 1e-9 {
                                lhs / rhs
                            } else {
                                0.0
                            }
                        }
                        Tok::FloorDiv => {
                            if rhs.abs() > 1e-9 {
                                (lhs / rhs).floor()
                            } else {
                                0.0
                            }
                        }
                        Tok::Mod => {
                            if rhs.abs() > 1e-9 {
                                lhs % rhs
                            } else {
                                0.0
                            }
                        }
                        _ => lhs,
                    };
                }
                _ => break,
            }
        }
        lhs
    }
    fn parse_unary(&mut self) -> f64 {
        match self.peek().cloned() {
            Some(Tok::Not) => {
                self.next();
                let v = self.parse_unary();
                if v.abs() <= 1e-6 {
                    1.0
                } else {
                    0.0
                }
            }
            Some(Tok::Minus) => {
                self.next();
                -self.parse_unary()
            }
            Some(Tok::Plus) => {
                self.next();
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }
    fn parse_primary(&mut self) -> f64 {
        match self.next() {
            Some(Tok::Num(v)) => v,
            Some(Tok::Ident(s)) => {
                if s == "null" {
                    return 0.0;
                }
                if let Some(&v) = self.env.get(&s) {
                    return v;
                }
                if let Some(tail) = s.rsplit('\\').next() {
                    let key = if tail.starts_with('$') {
                        tail.to_string()
                    } else {
                        format!("${tail}")
                    };
                    if let Some(&v) = self.env.get(&key) {
                        return v;
                    }
                }
                if s.starts_with("resource") {
                    return if s.contains("override") { 0.0 } else { 1.0 };
                }
                0.0
            }
            Some(Tok::LParen) => {
                let v = self.parse_or();
                if matches!(self.peek(), Some(Tok::RParen)) {
                    self.next();
                }
                v
            }
            _ => 0.0,
        }
    }
}

pub fn eval_ini_num(expr: &str, env: &HashMap<String, f64>) -> Option<f64> {
    let trimmed = expr.split(';').next().unwrap_or("").trim();
    if trimmed.is_empty() {
        return None;
    }
    let toks = tokenize_cond(trimmed);
    if toks.is_empty() {
        return None;
    }
    let mut parser = CondParser {
        toks,
        pos: 0,
        env,
    };
    Some(parser.parse_or())
}

pub fn eval_ini_cond(expr: &str, env: &HashMap<String, f64>) -> bool {
    let trimmed = expr.split(';').next().unwrap_or("").trim();
    if trimmed.is_empty() {
        return true;
    }
    let toks = tokenize_cond(trimmed);
    if toks.is_empty() {
        return true;
    }
    let mut parser = CondParser {
        toks,
        pos: 0,
        env,
    };
    parser.parse_or().abs() > 1e-6
}

fn find_mod_ini_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            let rel_has_disabled = p
                .strip_prefix(root)
                .ok()
                .map(|r| {
                    r.components().any(|c| {
                        c.as_os_str()
                            .to_string_lossy()
                            .to_ascii_uppercase()
                            .starts_with("DISABLED")
                    })
                })
                .unwrap_or(false);
            if rel_has_disabled {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .and_then(|s| s.to_str())
                .map(|e| e.eq_ignore_ascii_case("ini"))
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Base character by the names in the mod. `None` when nothing points to a character that is
/// available: using another skeleton would tear the model apart.
pub fn guess_base_character(mod_source: &Path, existing_chars: &[CharacterEntry]) -> Option<String> {
    let stem_text = mod_source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut ini_text = String::new();

    if mod_source.is_dir() {
        for ini in find_mod_ini_files(mod_source).into_iter().take(6) {
            if let Ok(raw) = fs::read(&ini) {
                let lim = raw.len().min(8000);
                ini_text.push('\n');
                ini_text.push_str(&String::from_utf8_lossy(&raw[..lim]).to_ascii_lowercase());
            }
        }
    } else if is_archive(mod_source) && is_zip(mod_source) {
        if let Ok(f) = File::open(mod_source) {
            if let Ok(mut za) = ZipArchive::new(f) {
                let mut count = 0usize;
                for i in 0..za.len() {
                    if count >= 6 {
                        break;
                    }
                    if let Ok(entry) = za.by_index(i) {
                        let ename = entry.name().to_string();
                        let low = ename.to_ascii_lowercase();
                        let has_disabled = low
                            .split(['/', '\\'])
                            .any(|seg| seg.starts_with("disabled"));
                        if !has_disabled && low.ends_with(".ini") {
                            let mut buf = Vec::new();
                            if entry.take(8000).read_to_end(&mut buf).is_ok() {
                                ini_text.push('\n');
                                ini_text
                                    .push_str(&String::from_utf8_lossy(&buf).to_ascii_lowercase());
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    let existing_ids: HashSet<&str> = existing_chars.iter().map(|c| c.id.as_str()).collect();
    let re_parens = Regex::new(r"（.*?）|\(.*?\)").unwrap();
    let pick_either = |a: &'static str, b: &'static str| -> &'static str {
        if existing_ids.contains(a) {
            a
        } else {
            b
        }
    };
    let aliases: [(&str, &str); 39] = [
        ("shorekeeper", "shouanren"),
        ("changli", "changli"),
        ("camellya", "chun"),
        ("cartethyia", "katixiya"),
        ("fleurdelys", "fuludelisi"),
        ("jinhsi", "jinxi"),
        ("yinlin", "yinlin"),
        ("carlotta", pick_either("kamola", "kelaita")),
        ("cantarella", pick_either("kanteleila", "kanterelei")),
        ("zhezhi", "zhezhi"),
        ("phoebe", "feibi"),
        ("zani", "zanni"),
        ("roccia", "luokeke"),
        ("brant", "bulante"),
        ("ciaccona", "xiakong"),
        ("lupa", "lupa"),
        ("phrolova", "fuluoluo"),
        ("augusta", "aogusita"),
        ("iuno", "younuo"),
        ("sanhua", "sanhua"),
        ("baizhi", pick_either("bailian", "baizhi")),
        ("verina", pick_either("jueyuan", "weina")),
        ("encore", "anke"),
        ("jianxin", "jianxin"),
        ("chixia", pick_either("maxiaofang", "chixia")),
        ("danjin", pick_either("taidaonv", "danjin")),
        ("taoqi", pick_either("taohua", "taoqi")),
        ("denia", "daniya"),
        ("mrover", "rover_male"),
        ("frover", "rover_female"),
        ("mornye", "mone"),
        ("moryne", "mone"),
        ("aemeath", "aimisi"),
        ("souming", "suoming"),
        ("lily", "lili"),
        ("hsin", "shenxin"),
        ("lynae", pick_either("linnai", "lynae")),
        ("hiyuki", pick_either("feixue", "hiyuki")),
        ("galbrena", pick_either("jiabeilina", "galbrena")),
    ];

    // Match the archive/folder stem first before falling back to `.ini` text so stray comments
    // inside `mod.ini` (such as mentioning "rover") do not override the archive's own character name.
    let re_rover = Regex::new(r"(?i)(?:^|[^a-z0-9])(?:m|f)?rover(?:$|[^a-z0-9])").unwrap();
    for (is_stem, probe_text) in [(true, &stem_text), (false, &ini_text)] {
        if probe_text.is_empty() {
            continue;
        }
        for c in existing_chars {
            let cid_low = c.id.to_ascii_lowercase();
            if cid_low == "rover_male_fmodel"
                || cid_low == "yangyang_fmodel"
                || cid_low.contains("_skin")
                || cid_low.contains("_mod_")
            {
                continue;
            }
            let cname = re_parens
                .replace_all(&c.name, "")
                .trim()
                .to_ascii_lowercase();
            if (cid_low.len() >= 4 && probe_text.contains(&cid_low))
                || (cname.chars().count() >= 2 && probe_text.contains(&cname))
            {
                return Some(c.id.clone());
            }
        }
        for (kw, target) in aliases {
            if probe_text.contains(kw) {
                if existing_ids.contains(target) {
                    return Some(target.to_string());
                } else if is_stem {
                    // Stem explicitly identifies an unimported character; let `.pak` auto-import handle it.
                    return None;
                }
            }
        }
        let rover_pick: &str = if probe_text.contains("female") || probe_text.contains("f_") || probe_text.contains("frover") {
            "rover_female"
        } else {
            "rover_male"
        };
        if re_rover.is_match(probe_text) && existing_ids.contains(rover_pick) {
            return Some(rover_pick.to_string());
        }
        if probe_text.contains("yangyang") && existing_ids.contains("yangyang") {
            return Some("yangyang".to_string());
        }
        for &(raw_k, (cid, _)) in KNOWN_FMODEL_NAMES {
            if raw_k.len() >= 4 && probe_text.contains(raw_k) {
                if existing_ids.contains(cid) {
                    return Some(cid.to_string());
                } else if is_stem {
                    return None;
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, Default)]
pub struct IniResource {
    pub name: String,
    pub abs_path: PathBuf,
    pub format: String,
    pub stride: usize,
}

#[derive(Debug, Clone)]
pub struct VgMerge {
    pub match_first_index: i64,
    pub vg_offset: usize,
    pub vg_count: usize,
}

fn is_internal_wwmi_var(name_low: &str) -> bool {
    matches!(
        name_low,
        "$required_wwmi_version"
            | "$object_guid"
            | "$mesh_vertex_count"
            | "$mod_id"
            | "$state_id"
            | "$mod_enabled"
            | "$object_detected"
            | "$enable_ib_callbacks"
            | "$has_blend_remap"
            | "$custom_mesh_scale"
            | "$vg_offset"
            | "$vg_count"
            | "$menu"
            | "$help"
            | "$show_menu"
            | "$show_help"
            | "$slots_saved"
            | "$credit"
            | "$credits"
            | "$notification"
    ) || name_low.starts_with("$shapekey")
        || name_low.starts_with("$merge_status")
        || name_low.starts_with("$blend_remap")
        || name_low.starts_with("$saved")
        || name_low.starts_with("$slot")
        || name_low.starts_with("$temp")
        || name_low.starts_with("$prev_")
        || name_low.starts_with("$last_")
        || name_low.starts_with("$target")
        || name_low == "$activecharacter"
}

/// True for RabbitFX / OrFix / custom effect shader slots (e.g. `ps-t18 = ResourceCutoutMask`)
/// that do not belong to Wuthering Waves' base material slots (`ps-t0..ps-t13`).
fn is_effect_tex_binding(slot: &str, res_name: &str) -> bool {
    let slot_low = slot.trim().to_ascii_lowercase();
    if let Some(n) = slot_low.strip_prefix("ps-t").and_then(|s| s.parse::<u32>().ok()) {
        if n >= 14 {
            return true;
        }
    }
    let res_low = res_name.to_ascii_lowercase();
    [slot_low.as_str(), res_low.as_str()].iter().any(|s| {
        s.contains("cutoutmask")
            || s.contains("fxmap")
            || s.contains("glowmap")
            || s.contains("texfx")
            || s.contains("brightness")
    })
}

struct ToggleEntry {
    name: String,
    default: f64,
    values: Vec<f64>,
}

fn parse_toggles_from_ini_text(raw_text: &str, out: &mut Vec<ToggleEntry>) {
    let re_const = Regex::new(
        r"(?i)^(?:global\s+)?(persist\s+)?(\$[A-Za-z0-9_]+)\s*=\s*([-+]?\d+(?:\.\d+)?)",
    )
    .unwrap();
    let re_key_var = Regex::new(r"(?i)^(\$[A-Za-z0-9_]+)\s*=\s*(.+)$").unwrap();
    let re_assign = Regex::new(r"(?i)^(?:post\s+)?(\$[A-Za-z0-9_]+)\s*=").unwrap();
    let re_shapekey_val = Regex::new(r"(?i)shapekey_value\s*=\s*(\$[A-Za-z0-9_]+)").unwrap();
    let re_eq_state = Regex::new(r"(?i)(\$[A-Za-z0-9_]+)\s*===?\s*(\d+)(?:\.0+)?\b").unwrap();

    let mut const_vars: Vec<(String, f64, bool)> = Vec::new();
    let mut key_cycles: HashMap<String, Vec<f64>> = HashMap::new();
    let mut present_derived: HashSet<String> = HashSet::new();
    let mut shapekey_vars: HashSet<String> = HashSet::new();
    let mut cond_states: HashMap<String, Vec<f64>> = HashMap::new();
    let mut section_kind = 0u8; // 1 = constants, 2 = key*, 3 = present

    for raw_line in raw_text.lines() {
        let stripped = raw_line.trim();
        if stripped.is_empty() || stripped.starts_with(';') {
            continue;
        }
        if stripped.starts_with('[') && stripped.ends_with(']') {
            let sname = stripped[1..stripped.len() - 1].trim().to_ascii_lowercase();
            section_kind = if sname == "constants" {
                1
            } else if sname.starts_with("key") {
                2
            } else if sname == "present" {
                3
            } else {
                0
            };
            continue;
        }
        if let Some(caps) = re_shapekey_val.captures(stripped) {
            shapekey_vars.insert(caps[1].to_ascii_lowercase());
        }
        if stripped.to_ascii_lowercase().starts_with("if ")
            || stripped.to_ascii_lowercase().starts_with("elif ")
        {
            for caps in re_eq_state.captures_iter(stripped) {
                if let Ok(v) = caps[2].parse::<f64>() {
                    if v <= 16.0 {
                        let list = cond_states.entry(caps[1].to_ascii_lowercase()).or_default();
                        if !list.contains(&v) {
                            list.push(v);
                        }
                    }
                }
            }
        }
        if section_kind == 1 {
            if let Some(caps) = re_const.captures(stripped) {
                let is_persist = caps.get(1).is_some();
                let name = caps[2].to_string();
                if let Ok(v) = caps[3].parse::<f64>() {
                    const_vars.push((name, v, is_persist));
                }
            }
        } else if section_kind == 2 {
            if let Some(caps) = re_key_var.captures(stripped) {
                let low = caps[1].to_ascii_lowercase();
                let vals: Vec<f64> = caps[2]
                    .split(',')
                    .filter_map(|p| p.trim().parse::<f64>().ok())
                    .collect();
                if vals.len() >= 2 {
                    key_cycles.insert(low, vals);
                }
            }
        } else if section_kind == 3 {
            if let Some(caps) = re_assign.captures(stripped) {
                present_derived.insert(caps[1].to_ascii_lowercase());
            }
        }
    }

    let filter_mode =
        const_vars.iter().any(|(_, _, p)| *p) || !key_cycles.is_empty();
    for (name, default_val, is_persist) in const_vars {
        let low = name.to_ascii_lowercase();
        if is_internal_wwmi_var(&low)
            || shapekey_vars.contains(&low)
            || (present_derived.contains(&low) && !key_cycles.contains_key(&low))
        {
            continue;
        }
        if filter_mode && !is_persist && !key_cycles.contains_key(&low) {
            continue;
        }
        if !out.iter().any(|t| t.name.eq_ignore_ascii_case(&low)) {
            let mut values: Vec<f64> = Vec::new();
            match key_cycles.get(&low) {
                // One key often steps several parts together, e.g. 0,1,1 and 0,0,1.
                Some(cycle) => {
                    for &v in std::iter::once(&default_val).chain(cycle) {
                        if !values.contains(&v) {
                            values.push(v);
                        }
                    }
                    values.sort_by(f64::total_cmp);
                }
                None => {
                    if let Some(states) = cond_states.get(&low) {
                        for &v in std::iter::once(&default_val).chain(states) {
                            if !values.contains(&v) {
                                values.push(v);
                            }
                        }
                        if values.len() == 1 && (default_val == 0.0 || default_val == 1.0) {
                            values = vec![0.0, 1.0];
                        }
                        values.sort_by(f64::total_cmp);
                        if values.first() == Some(&0.0) {
                            if let Some(& hi) = values.last() {
                                if hi >= 1.0 && hi <= 8.0 && hi.fract() == 0.0 {
                                    values = (0..=(hi as usize)).map(|k| k as f64).collect();
                                }
                            }
                        }
                    } else if default_val == 0.0 || default_val == 1.0 {
                        values = vec![0.0, 1.0];
                    } else {
                        // A size, strength or the like: there is no telling which values are valid.
                        continue;
                    }
                }
            }
            if values.len() < 2 {
                continue;
            }
            out.push(ToggleEntry {
                name,
                default: default_val,
                values,
            });
        }
    }
}

/// One choice of outfit the import can make, and what it needs to show.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ModOption {
    pub name: String,
    /// What the author wrote next to it, or empty.
    pub label: String,
    /// Original keyboard shortcut declared in `[Key*]`, e.g. `"5"`, `"Alt+1"`, `"Z"`, or empty.
    #[serde(default)]
    pub hotkey: String,
    pub default: f64,
    pub values: Vec<f64>,
    /// Short mesh-piece summary for each entry in `values` (parallel array) when multi-state.
    #[serde(default)]
    pub value_hints: Vec<String>,
    /// Pieces that come or go, to tell what an option without a name is for.
    pub parts: Vec<String>,
    /// Only has an effect together with this setting of another option.
    pub needs: Option<(String, f64)>,
    /// For a two-state switch, the value that keeps the named pieces on the mesh.
    /// `None` when both states keep pieces (a style swap) or the switch is not binary.
    /// The menu checks the box at this value so checked means the part is visible.
    #[serde(default)]
    pub shown_value: Option<f64>,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ModOptions {
    pub options: Vec<ModOption>,
    /// Switches of the mod that change nothing here, such as body sliders, dyes and tattoos that
    /// are worked out while the game runs.
    pub unusable: usize,
    /// Automatically solved toggle combination that exposes bare body / hands / feet while turning
    /// off clothes, footwear, accessories and special overlays (pregnancy, bondage, cum).
    #[serde(default)]
    pub nude_preset: BTreeMap<String, f64>,
}

/// Whole numbers that the .ini compares each variable with.
fn compared_values(text: &str, out: &mut HashMap<String, BTreeSet<i64>>) {
    let re_cmp =
        Regex::new(r"(\$[\w\\]+)\s*(===|==|!=|>=|<=|>|<)\s*(-?\d+)(?:\.0+)?(?:[^\d.]|$)").unwrap();
    let re_var = Regex::new(r"\$[\w\\]+").unwrap();
    let short = |v: &str| format!("${}", v.rsplit(['\\', '$']).next().unwrap_or("").to_lowercase());
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with(';')) {
        let low = line.to_ascii_lowercase();
        let condition = ["if ", "elif ", "else if "].iter().any(|k| low.starts_with(k));
        if !condition && !low.contains("==") {
            continue;
        }
        for v in re_var.find_iter(line) {
            out.entry(short(v.as_str())).or_default();
        }
        for c in re_cmp.captures_iter(line) {
            let Ok(n) = c[3].parse::<i64>() else { continue };
            let set = out.entry(short(&c[1])).or_default();
            set.insert(n);
            match &c[2] {
                ">" => drop(set.insert(n + 1)),
                "<" => drop(set.insert(n - 1)),
                _ => {}
            }
        }
    }
}

/// Text of the comment right above a variable, when the variable has that comment to itself.
fn comment_labels(text: &str) -> HashMap<String, String> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let var = |l: &str| {
        let l = l.to_lowercase();
        let l = l.strip_prefix("global ")?.trim_start();
        let l = l.strip_prefix("persist ").unwrap_or(l).trim_start();
        Some(l.split('=').next()?.trim().to_string()).filter(|n| n.starts_with('$'))
    };
    let mut out = HashMap::new();
    for (k, line) in lines.iter().enumerate().skip(1) {
        let Some(name) = var(line) else { continue };
        let Some(note) = lines[k - 1].strip_prefix(';') else { continue };
        let note = note.trim_matches(|c: char| ";-=".contains(c) || c.is_whitespace());
        let heading = (1..=2).all(|n| lines.get(k + n).is_some_and(|l| var(l).is_some()));
        if !heading && !note.is_empty() && note.chars().count() <= 40 && !note.contains(['$', '=', '[']) {
            out.insert(name, note.to_string());
        }
    }
    out
}

/// Formats a 3DMigoto `key = ...` specification into a concise badge like `"5"`, `"Alt+1"`, `"Z"`.
/// Returns `None` for mouse buttons or controller buttons (`VK_LBUTTON`, `XB_*`).
fn format_ini_hotkey(raw: &str) -> Option<String> {
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut main_key: Option<String> = None;

    for tok in raw.split_whitespace() {
        let up = tok.to_ascii_uppercase();
        if up.starts_with("NO_") {
            continue;
        }
        if matches!(up.as_str(), "CTRL" | "CONTROL" | "VK_CONTROL" | "VK_LCONTROL" | "VK_RCONTROL") {
            ctrl = true;
            continue;
        }
        if matches!(up.as_str(), "ALT" | "VK_MENU" | "VK_LMENU" | "VK_RMENU") {
            alt = true;
            continue;
        }
        if matches!(up.as_str(), "SHIFT" | "VK_SHIFT" | "VK_LSHIFT" | "VK_RSHIFT") {
            shift = true;
            continue;
        }
        if up.starts_with("XB_")
            || matches!(
                up.as_str(),
                "VK_LBUTTON" | "VK_RBUTTON" | "VK_MBUTTON" | "VK_XBUTTON1" | "VK_XBUTTON2"
            )
        {
            return None;
        }
        let clean = up.strip_prefix("VK_").unwrap_or(&up);
        let pretty = match clean {
            "OEM_MINUS" => "-".to_string(),
            "OEM_PLUS" => "=".to_string(),
            "OEM_4" => "[".to_string(),
            "OEM_6" => "]".to_string(),
            "OEM_5" => "\\".to_string(),
            "OEM_1" => ";".to_string(),
            "OEM_7" => "'".to_string(),
            "OEM_COMMA" => ",".to_string(),
            "OEM_PERIOD" => ".".to_string(),
            "OEM_2" => "/".to_string(),
            "OEM_3" => "`".to_string(),
            "BACK" | "BACKSPACE" => "Backspace".to_string(),
            "RETURN" | "ENTER" => "Enter".to_string(),
            "SPACE" => "Space".to_string(),
            "PRIOR" | "PAGEUP" => "PgUp".to_string(),
            "NEXT" | "PAGEDOWN" => "PgDn".to_string(),
            "INSERT" => "Ins".to_string(),
            "DELETE" => "Del".to_string(),
            "UP" => "↑".to_string(),
            "DOWN" => "↓".to_string(),
            "LEFT" => "←".to_string(),
            "RIGHT" => "→".to_string(),
            s if s.starts_with("NUMPAD") && s.len() == 7 => format!("Num{}", &s[6..]),
            _ => {
                if tok.len() == 1 {
                    tok.to_ascii_uppercase()
                } else {
                    clean.to_string()
                }
            }
        };
        main_key = Some(pretty);
    }

    let key = main_key?;
    let mut prefix = String::new();
    if ctrl {
        prefix.push_str("Ctrl+");
    }
    if alt {
        prefix.push_str("Alt+");
    }
    if shift {
        prefix.push_str("Shift+");
    }
    Some(format!("{prefix}{key}"))
}

/// Maps each `$variable` (lowercased) cycled in `[Key*]` sections to its primary keyboard badge.
fn key_bindings_by_var(text: &str, out: &mut HashMap<String, String>) {
    let re_var = Regex::new(r"(?i)^(\$[A-Za-z0-9_]+)\s*=\s*(.+)$").unwrap();
    let mut in_key = false;
    let mut cur_hotkey: Option<String> = None;
    let mut cur_vars: Vec<String> = Vec::new();

    let flush = |hk: &Option<String>, vars: &mut Vec<String>, map: &mut HashMap<String, String>| {
        if let Some(k) = hk {
            for v in vars.iter() {
                map.entry(v.clone()).or_insert_with(|| k.clone());
            }
        }
        vars.clear();
    };

    for raw_line in text.lines() {
        let stripped = raw_line.trim();
        if stripped.is_empty() || stripped.starts_with(';') {
            continue;
        }
        if stripped.starts_with('[') && stripped.ends_with(']') {
            if in_key {
                flush(&cur_hotkey, &mut cur_vars, out);
            }
            let sname = stripped[1..stripped.len() - 1].trim().to_ascii_lowercase();
            in_key = sname.starts_with("key");
            cur_hotkey = None;
            continue;
        }
        if !in_key {
            continue;
        }
        if let Some((k, v)) = stripped.split_once('=') {
            let kl = k.trim().to_ascii_lowercase();
            if kl == "key" || (kl == "back" && cur_hotkey.is_none()) {
                if cur_hotkey.is_none() {
                    cur_hotkey = format_ini_hotkey(v.trim());
                }
            } else if let Some(caps) = re_var.captures(stripped) {
                let vals_cnt = caps[2]
                    .split(',')
                    .filter(|p| p.trim().parse::<f64>().is_ok())
                    .count();
                if vals_cnt >= 2 {
                    cur_vars.push(caps[1].to_ascii_lowercase());
                }
            }
        }
    }
    if in_key {
        flush(&cur_hotkey, &mut cur_vars, out);
    }
}

fn clean_part_piece_label(raw: &str) -> Option<String> {
    let re_comp = Regex::new(r"(?i)^component\s*\d+\s*").unwrap();
    let trimmed = re_comp.replace(raw.trim(), "").trim().to_string();
    if trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("textureoverride") {
        None
    } else {
        Some(trimmed)
    }
}

fn look_piece_labels(
    look: &BTreeMap<(usize, usize), (String, i32)>,
) -> BTreeSet<String> {
    look.values()
        .filter_map(|(lbl, _)| {
            clean_part_piece_label(lbl).map(|s| s.to_ascii_lowercase())
        })
        .collect()
}

fn look_draw_keys(
    look: &BTreeMap<(usize, usize), (String, i32)>,
) -> BTreeSet<(usize, usize)> {
    look.keys().copied().collect()
}

fn piece_matches_toggle_name(piece: &str, var_name: &str) -> bool {
    let key = var_name
        .trim_start_matches('$')
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .to_ascii_lowercase();
    if key.is_empty() {
        return false;
    }
    let piece = piece.to_ascii_lowercase();
    piece.contains(&key) || key.contains(&piece)
}

/// Which of two values keeps the named clothing pieces drawn. Hide-on-1 and hide-on-0
/// mods both exist, so the menu cannot treat `1` as "on" for every switch.
fn binary_toggle_shown_value(
    var_name: &str,
    a_val: f64,
    a_look: &BTreeMap<(usize, usize), (String, i32)>,
    b_val: f64,
    b_look: &BTreeMap<(usize, usize), (String, i32)>,
) -> Option<f64> {
    let a_keys = look_draw_keys(a_look);
    let b_keys = look_draw_keys(b_look);
    let extra_a = a_keys.difference(&b_keys).next().is_some();
    let extra_b = b_keys.difference(&a_keys).next().is_some();
    match (extra_a, extra_b) {
        (false, false) => None,
        (true, false) => Some(a_val),
        (false, true) => Some(b_val),
        (true, true) => {
            let a_labels = look_piece_labels(a_look);
            let b_labels = look_piece_labels(b_look);
            let only_a: Vec<String> = a_labels.difference(&b_labels).cloned().collect();
            let only_b: Vec<String> = b_labels.difference(&a_labels).cloned().collect();
            let a_named = only_a.iter().any(|p| piece_matches_toggle_name(p, var_name));
            let b_named = only_b.iter().any(|p| piece_matches_toggle_name(p, var_name));
            if a_named && !b_named {
                Some(a_val)
            } else if b_named && !a_named {
                Some(b_val)
            } else {
                None
            }
        }
    }
}

fn shown_value_from_looks(
    var_name: &str,
    looks: &[(f64, BTreeMap<(usize, usize), (String, i32)>)],
) -> Option<f64> {
    if looks.len() != 2 {
        return None;
    }
    binary_toggle_shown_value(var_name, looks[0].0, &looks[0].1, looks[1].0, &looks[1].1)
}

fn is_runtime_mod_flag(name_low: &str) -> bool {
    is_internal_wwmi_var(name_low) || name_low == "$active"
}

fn toggle_name_key(name: &str) -> String {
    name.trim_start_matches('$')
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .to_ascii_lowercase()
}

/// Hair, face, and body stay as the author left them. Everything else the menu can
/// show or hide is clothing or an accessory, including labels the keyword scorer missed.
fn nude_preset_keeps_name(name: &str) -> bool {
    let n = toggle_name_key(name);
    if (n.starts_with("hair") || n.starts_with("bang"))
        && !n.contains("cloth")
        && !n.contains("nude")
    {
        return true;
    }
    matches!(
        n.as_str(),
        "face"
            | "head"
            | "makeup"
            | "eye"
            | "eyes"
            | "brow"
            | "brows"
            | "body"
            | "hand"
            | "hands"
            | "barehand"
            | "barehands"
            | "foot"
            | "feet"
            | "barefoot"
            | "barefeet"
            | "nude"
            | "naked"
    )
}

fn nude_preset_keeps_toggle(opt: &ModOption) -> bool {
    nude_preset_keeps_name(&opt.name)
}

fn nude_piece_key(raw: &str) -> String {
    let cleaned = clean_part_piece_label(raw).unwrap_or_else(|| raw.trim().to_string());
    cleaned
        .trim_start_matches(|c: char| !c.is_ascii_alphabetic())
        .to_ascii_lowercase()
}

/// Hair, face, and body draws stay. Everything else a clothing toggle can put on the
/// mesh counts as clothing, including unlabeled swaps such as lingerie.
fn nude_keeps_piece_label(raw: &str) -> bool {
    let p = nude_piece_key(raw);
    if p.is_empty() {
        return true;
    }
    if p.starts_with("hair") || p.starts_with("bang") {
        return true;
    }
    if p == "body"
        || p.starts_with("bodyf")
        || p.starts_with("bodyl")
        || p.starts_with("bodyr")
        || (p.starts_with("body") && p.chars().nth(4).is_some_and(|c| !c.is_ascii_alphabetic()))
    {
        return true;
    }
    matches!(
        p.as_str(),
        "face"
            | "head"
            | "makeup"
            | "eye"
            | "eyes"
            | "brow"
            | "brows"
            | "lash"
            | "lashes"
            | "teeth"
            | "tongue"
            | "ear"
            | "ears"
            | "hand"
            | "hands"
            | "foot"
            | "feet"
            | "nude"
            | "naked"
    ) || p.starts_with("bare")
}

fn varying_clothing_draw_keys(
    looks: &[(f64, BTreeMap<(usize, usize), (String, i32)>)],
) -> BTreeSet<(usize, usize)> {
    let mut all = BTreeSet::new();
    for (_, lk) in looks {
        all.extend(lk.keys().copied());
    }
    all.into_iter()
        .filter(|k| {
            if looks.iter().all(|(_, lk)| lk.contains_key(k)) {
                return false;
            }
            let label = looks
                .iter()
                .find_map(|(_, lk)| lk.get(k).map(|(lbl, _)| lbl.as_str()))
                .unwrap_or("");
            !nude_keeps_piece_label(label)
        })
        .collect()
}

fn clothing_remaining(
    look: &BTreeMap<(usize, usize), (String, i32)>,
    keys: &BTreeSet<(usize, usize)>,
) -> (usize, usize) {
    let mut count = 0usize;
    let mut indices = 0usize;
    for k in keys {
        if look.contains_key(k) {
            count += 1;
            indices += k.1;
        }
    }
    (count, indices)
}

fn unused_toggle_values(existing: &[f64]) -> Vec<f64> {
    let max_v = existing.iter().copied().fold(-1.0, f64::max);
    let mut out: Vec<f64> = Vec::new();
    for cand in [max_v + 1.0, 2.0, -1.0, 0.0, 1.0] {
        if cand.fract() != 0.0 || !(-1.0..=64.0).contains(&cand) {
            continue;
        }
        if existing.iter().any(|v| (*v - cand).abs() < 1e-6) {
            continue;
        }
        if out.iter().any(|v| (*v - cand).abs() < 1e-6) {
            continue;
        }
        out.push(cand);
    }
    out
}

fn look_keeps_body_pieces(
    base: &BTreeMap<(usize, usize), (String, i32)>,
    cand: &BTreeMap<(usize, usize), (String, i32)>,
) -> bool {
    base.iter().all(|(k, (lbl, _))| !nude_keeps_piece_label(lbl) || cand.contains_key(k))
}

fn toggle_hidden_value(opt: &ModOption) -> Option<f64> {
    let shown = opt.shown_value?;
    opt.values
        .iter()
        .copied()
        .find(|v| (*v - shown).abs() > 1e-6)
}

fn hotkey_sort_rank(hk: &str, orig_idx: usize) -> (u8, u8, String, usize) {
    if hk.is_empty() {
        return (4, 99, String::new(), orig_idx);
    }
    let has_mod = hk.contains('+');
    if !has_mod && hk.len() == 1 {
        let b = hk.as_bytes()[0];
        if b.is_ascii_digit() {
            // 1..9 then 0 (matches 5, 6, 7, 8, 9, 0 layout on top row)
            let d = if b == b'0' { 10 } else { b - b'0' };
            return (0, d, String::new(), orig_idx);
        }
        return (1, 0, hk.to_string(), orig_idx);
    }
    if !has_mod {
        return (2, 0, hk.to_string(), orig_idx);
    }
    (3, 0, hk.to_string(), orig_idx)
}

/// Variables that something in the mod sets, a key or a menu for example.
fn assigned_names(text: &str, out: &mut HashSet<String>) {
    let re = Regex::new(r"^(?:(?i:post)\s+)?\$([\w\\]+)\s*=[^=]").unwrap();
    let mut constants = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            constants = line.eq_ignore_ascii_case("[constants]");
        } else if let Some(c) = re.captures(line).filter(|_| !constants) {
            out.insert(format!("${}", c[1].rsplit('\\').next().unwrap_or("").to_lowercase()));
        }
    }
}

/// The options that make a difference, found by trying them: mods keep helper variables next to
/// the real ones, and many are switched by a menu instead of a key.
pub fn mod_options(mod_root: &Path) -> Result<ModOptions> {
    // Pieces (+ opacity %), pictures bound to them, and pictures that replace one of the game.
    type Look = (
        BTreeMap<(usize, usize), (String, i32)>,
        BTreeSet<String>,
        BTreeSet<String>,
    );
    // A binding that only goes away is one the mod would blend while the game runs; the import
    // keeps the plain picture then.
    let differs = |a: &Look, b: &Look| a.0 != b.0 || a.2 != b.2 || !b.1.is_subset(&a.1);
    let look = |set: &[(&str, f64)]| -> Result<Look> {
        let vars: HashMap<String, f64> = set.iter().map(|(n, v)| (n.to_string(), *v)).collect();
        let p = parse_wwmi_mod_folder(mod_root, Some(&vars))?;
        let parts = p
            .draws
            .iter()
            .map(|d| {
                let op_pct = (d.opacity.unwrap_or(1.0) * 100.0).round() as i32;
                ((d.first_index, d.index_count), (d.mesh_label.clone(), op_pct))
            })
            .collect();
        let mut pictures = BTreeSet::new();
        for d in &p.draws {
            for (slot, r) in d.textures.iter().filter(|(s, r)| !is_effect_tex_binding(s, &r.name)) {
                pictures.insert(format!("{} {slot} {}", d.first_index, r.abs_path.display()));
            }
        }
        let replaced = p.hash_files.iter().map(|(h, f)| format!("{h:08x} {}", f.display())).collect();
        Ok((parts, pictures, replaced))
    };

    let (_, inis) = select_active_mod_root_and_inis(mod_root);
    let re_const =
        Regex::new(r"(?i)^global\s+(?:persist\s+)?(\$\w+)\s*=\s*(-?\d+(?:\.\d+)?)\s*$").unwrap();
    let mut switches = Vec::new();
    let mut compared = HashMap::new();
    let mut labels = HashMap::new();
    let mut hotkeys = HashMap::new();
    let mut globals: Vec<(String, f64)> = Vec::new();
    for ini in &inis {
        let raw = fs::read(ini)?;
        let text = String::from_utf8_lossy(&raw);
        parse_toggles_from_ini_text(&text, &mut switches);
        compared_values(&text, &mut compared);
        labels.extend(comment_labels(&text));
        key_bindings_by_var(&text, &mut hotkeys);
        for c in text.lines().filter_map(|l| re_const.captures(l.trim())) {
            let name = c[1].to_string();
            if !globals.iter().any(|g| g.0.to_lowercase() == name.to_lowercase()) {
                globals.push((name, c[2].parse().unwrap_or(0.0)));
            }
        }
    }
    // 3DMigoto reads an undeclared `$var` as 0. Authors sometimes gate a draw with
    // `if $panty == 0` and never add `$panty` to `[Constants]`, so the piece stays on
    // and never appears in the toggle menu unless we treat that comparison as a switch.
    let declared: HashSet<String> = globals.iter().map(|g| g.0.to_lowercase()).collect();
    let mut undeclared: Vec<String> = compared
        .keys()
        .filter(|name| !declared.contains(*name) && !is_runtime_mod_flag(name))
        .cloned()
        .collect();
    undeclared.sort();
    for name in undeclared {
        globals.push((name, 0.0));
    }

    let mut assigned = HashSet::new();
    for ini in find_mod_ini_files(mod_root) {
        assigned_names(&String::from_utf8_lossy(&fs::read(ini)?), &mut assigned);
    }

    let base = look(&[])?;
    let started = std::time::Instant::now();
    let in_time = || started.elapsed() < std::time::Duration::from_secs(4);
    let mut out = ModOptions::default();
    let mut idle: Vec<(String, f64, Vec<f64>)> = Vec::new();
    let mut candidates: Vec<(String, f64, bool, Vec<f64>, Vec<f64>)> = Vec::new();
    for (name, default) in globals {
        let low = name.to_lowercase();
        if is_internal_wwmi_var(&low) || default.fract() != 0.0 {
            continue;
        }
        let switch = switches.iter().find(|t| t.name.to_lowercase() == low);
        let undeclared_gate = !declared.contains(&low) && compared.contains_key(&low);
        if switch.is_none() && !assigned.contains(&low) && !undeclared_gate {
            continue;
        }
        let Some(seen) = compared.get(&low).cloned().or(switch.map(|_| BTreeSet::new())) else {
            continue;
        };
        let cycle_vals: Vec<f64> = switch
            .iter()
            .flat_map(|t| t.values.iter().copied())
            .collect();
        let mut values: Vec<f64> =
            seen.iter().filter(|n| (-1..=64).contains(*n)).map(|&n| n as f64).collect();
        values.extend(cycle_vals.iter().copied());
        values.extend([0.0, 1.0]);
        values.sort_by(f64::total_cmp);
        values.dedup();
        values.retain(|v| *v != default);
        candidates.push((name, default, switch.is_some(), values, cycle_vals));
    }
    let tried: Vec<Vec<(f64, Look)>> = candidates
        .par_iter()
        .map(|(name, _, _, values, _)| {
            let values: Vec<f64> = values.iter().copied().filter(|_| in_time()).collect();
            values.into_par_iter().map(|v| Ok((v, look(&[(name, v)])?))).collect::<Result<_>>()
        })
        .collect::<Result<_>>()?;
    let mut pending_masked: Vec<(usize, Vec<f64>)> = Vec::new();
    for ((name, default, switch, values, cycle_vals), tried) in candidates.into_iter().zip(tried) {
        // Several values often look the same, for instance every one that hides a piece.
        let mut looks = vec![(default, base.clone())];
        let mut masked_cycle_vals: Vec<f64> = Vec::new();
        for (v, r) in tried {
            if r.0.is_empty() {
                continue;
            }
            if looks.iter().all(|l| differs(&l.1, &r)) {
                looks.push((v, r));
            } else if cycle_vals.len() <= 16 && cycle_vals.iter().any(|&cv| (cv - v).abs() < 1e-6) {
                masked_cycle_vals.push(v);
            }
        }
        if looks.len() < 2 {
            if switch {
                idle.push((name, default, values));
            }
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        for (_, r) in &looks[1..] {
            for (k, (lbl_b, op_b)) in &base.0 {
                let changed = match r.0.get(k) {
                    None => true,
                    Some((_, op_r)) => op_r != op_b,
                };
                if changed && !lbl_b.is_empty() && !parts.contains(lbl_b) {
                    parts.push(lbl_b.clone());
                }
            }
            for (k, (lbl_r, _)) in &r.0 {
                if !base.0.contains_key(k) && !lbl_r.is_empty() && !parts.contains(lbl_r) {
                    parts.push(lbl_r.clone());
                }
            }
        }
        looks.sort_by(|a, b| a.0.total_cmp(&b.0));
        // A swap such as top <-> lingerie still draws clothing at every authored value.
        // If an unused INI value hides every clothing mesh this toggle can draw, add it.
        if !nude_preset_keeps_name(&name) {
            let shown_now: Vec<(f64, BTreeMap<(usize, usize), (String, i32)>)> = looks
                .iter()
                .map(|(v, lk)| (*v, lk.0.clone()))
                .collect();
            let cloth_keys = varying_clothing_draw_keys(&shown_now);
            let already_hides = shown_now
                .iter()
                .any(|(_, lk)| clothing_remaining(lk, &cloth_keys).0 == 0);
            if !cloth_keys.is_empty() && !already_hides {
                let existing: Vec<f64> = looks.iter().map(|l| l.0).collect();
                for cand in unused_toggle_values(&existing) {
                    let Ok(r) = look(&[(&name, cand)]) else {
                        continue;
                    };
                    if r.0.is_empty() || !looks.iter().all(|l| differs(&l.1, &r)) {
                        continue;
                    }
                    if clothing_remaining(&r.0, &cloth_keys).0 != 0 {
                        continue;
                    }
                    if !look_keeps_body_pieces(&base.0, &r.0) {
                        continue;
                    }
                    looks.push((cand, r));
                    break;
                }
                looks.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
        }
        let shown_looks: Vec<(f64, BTreeMap<(usize, usize), (String, i32)>)> = looks
            .iter()
            .map(|(v, lk)| (*v, lk.0.clone()))
            .collect();
        let shown_value = shown_value_from_looks(&name, &shown_looks);
        let values: Vec<f64> = looks.iter().map(|l| l.0).collect();
        let value_hints = if values.len() > 2 {
            let all_keys: BTreeSet<(usize, usize)> =
                looks.iter().flat_map(|(_, lk)| lk.0.keys().copied()).collect();
            let varying_keys: BTreeSet<(usize, usize)> = all_keys
                .into_iter()
                .filter(|k| !looks.iter().all(|(_, lk)| lk.0.contains_key(k)))
                .collect();
            if varying_keys.is_empty() {
                Vec::new()
            } else {
                // Rank varying pieces by rarity across `looks` so unique state-defining pieces
                // (e.g. `pantsu`, `pantydown`, `pregnant`, `bondage`) appear before shared clothes.
                let mut piece_freq: HashMap<String, usize> = HashMap::new();
                for (_, lk) in &looks {
                    let mut seen_in_state = HashSet::new();
                    for (k, (raw_lbl, _)) in &lk.0 {
                        if varying_keys.contains(k) {
                            if let Some(clean) = clean_part_piece_label(raw_lbl) {
                                if seen_in_state.insert(clean.clone()) {
                                    *piece_freq.entry(clean).or_insert(0) += 1;
                                }
                            }
                        }
                    }
                }
                looks
                    .iter()
                    .map(|(_, lk)| {
                        let mut active_pieces: Vec<String> = Vec::new();
                        for (k, (raw_lbl, _)) in &lk.0 {
                            if varying_keys.contains(k) {
                                if let Some(clean) = clean_part_piece_label(raw_lbl) {
                                    if !active_pieces.contains(&clean) {
                                        active_pieces.push(clean);
                                    }
                                }
                            }
                        }
                        let mut ranked: Vec<(usize, usize, String)> = active_pieces
                            .into_iter()
                            .enumerate()
                            .map(|(ord, p)| {
                                let freq = piece_freq.get(&p).copied().unwrap_or(999);
                                (freq, ord, p)
                            })
                            .collect();
                        ranked.sort_by_key(|(freq, ord, _)| (*freq, *ord));
                        let ordered: Vec<String> = ranked.into_iter().map(|(_, _, p)| p).collect();
                        if ordered.is_empty() {
                            "off".to_string()
                        } else if ordered.len() <= 3 {
                            ordered.join("+")
                        } else {
                            format!("{}+…", ordered[..2].join("+"))
                        }
                    })
                    .collect()
            }
        } else {
            Vec::new()
        };
        let low_key = name.to_lowercase();
        let label = labels.get(&low_key).cloned().unwrap_or_default();
        let hotkey = hotkeys.get(&low_key).cloned().unwrap_or_default();
        let opt_idx = out.options.len();
        out.options.push(ModOption {
            name,
            label,
            hotkey,
            default,
            values,
            value_hints,
            parts,
            needs: None,
            shown_value,
        });
        if !masked_cycle_vals.is_empty() {
            pending_masked.push((opt_idx, masked_cycle_vals));
        }
    }

    // Some only show once another option is set, like the colour of a piece that is off, or an
    // "all off" cycle state (`$clothestoggle = 5`) whose last piece (`$bodysuit`) was hidden by
    // another toggle's default (`$pantsutoggle = 0`).
    let others: Vec<(String, f64)> = out
        .options
        .iter()
        .flat_map(|o| o.values.iter().filter(|v| **v != o.default).map(|v| (o.name.clone(), *v)))
        .collect();
    for (opt_idx, masked_vs) in pending_masked {
        let opt_name = out.options[opt_idx].name.clone();
        let existing_vals = out.options[opt_idx].values.clone();
        let mut added_pairs: Vec<(f64, String)> = Vec::new();
        for mv in masked_vs {
            let unmasked = others
                .par_iter()
                .filter(|(other, _)| other != &opt_name)
                .find_map_first(|(other, w)| {
                    if !in_time() {
                        return None;
                    }
                    let r_mv = look(&[(other, *w), (&opt_name, mv)]).ok()?;
                    if r_mv.0.is_empty() {
                        return None;
                    }
                    let all_differ = existing_vals.iter().all(|&ev| {
                        look(&[(other, *w), (&opt_name, ev)])
                            .is_ok_and(|r_ev| differs(&r_ev, &r_mv))
                    });
                    all_differ.then_some(())
                });
            if unmasked.is_some() {
                added_pairs.push((mv, "off".to_string()));
            }
        }
        if !added_pairs.is_empty() {
            let opt = &mut out.options[opt_idx];
            let has_hints = opt.value_hints.len() == opt.values.len() && !opt.value_hints.is_empty();
            let mut combined: Vec<(f64, String)> = opt
                .values
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    (
                        v,
                        if has_hints {
                            opt.value_hints[i].clone()
                        } else {
                            String::new()
                        },
                    )
                })
                .collect();
            combined.extend(added_pairs);
            combined.sort_by(|a, b| a.0.total_cmp(&b.0));
            opt.values = combined.iter().map(|x| x.0).collect();
            if has_hints {
                opt.value_hints = combined.into_iter().map(|x| x.1).collect();
            }
        }
    }
    let with: Vec<Look> = if idle.is_empty() {
        Vec::new()
    } else {
        others.par_iter().map(|(other, w)| look(&[(other, *w)])).collect::<Result<_>>()?
    };
    for (name, default, values) in idle {
        let found = others.par_iter().zip(&with).enumerate().find_map_first(|(k, ((other, w), plain))| {
            if !compared.contains_key(&name.to_lowercase()) {
                return None; // only a number for some calculation, like a slider
            }
            let useful: Vec<f64> = values
                .iter()
                .copied()
                .filter(|&v| in_time() && look(&[(other, *w), (&name, v)]).is_ok_and(|r| differs(plain, &r)))
                .collect();
            (!useful.is_empty()).then_some((k, useful))
        });
        let Some((k, mut values)) = found else {
            out.unusable += 1;
            continue;
        };
        values.push(default);
        values.sort_by(f64::total_cmp);
        let low_key = name.to_lowercase();
        let label = labels.get(&low_key).cloned().unwrap_or_default();
        let hotkey = hotkeys.get(&low_key).cloned().unwrap_or_default();
        let needs = Some(others[k].clone());
        let mut shown_value = if values.len() == 2 {
            let other_v = values.iter().copied().find(|v| (*v - default).abs() > 1e-6);
            other_v.and_then(|ov| {
                let (other_name, other_w) = &others[k];
                let plain = look(&[(other_name, *other_w)]).ok()?;
                let flipped = look(&[(other_name, *other_w), (&name, ov)]).ok()?;
                binary_toggle_shown_value(&name, default, &plain.0, ov, &flipped.0)
            })
        } else {
            None
        };
        if !nude_preset_keeps_name(&name) {
            let (other_name, other_w) = &others[k];
            let mut idle_looks: Vec<(f64, BTreeMap<(usize, usize), (String, i32)>)> = Vec::new();
            for &v in &values {
                if let Ok(lk) = look(&[(other_name, *other_w), (&name, v)]) {
                    idle_looks.push((v, lk.0));
                }
            }
            let cloth_keys = varying_clothing_draw_keys(&idle_looks);
            let already_hides = idle_looks
                .iter()
                .any(|(_, lk)| clothing_remaining(lk, &cloth_keys).0 == 0);
            if !cloth_keys.is_empty() && !already_hides {
                for cand in unused_toggle_values(&values) {
                    let Ok(r) = look(&[(other_name, *other_w), (&name, cand)]) else {
                        continue;
                    };
                    if r.0.is_empty() || idle_looks.iter().all(|(_, lk)| lk == &r.0) {
                        continue;
                    }
                    if clothing_remaining(&r.0, &cloth_keys).0 != 0 {
                        continue;
                    }
                    if idle_looks.first().is_some_and(|(_, base_lk)| !look_keeps_body_pieces(base_lk, &r.0))
                    {
                        continue;
                    }
                    values.push(cand);
                    values.sort_by(f64::total_cmp);
                    shown_value = None;
                    break;
                }
            }
        }
        out.options.push(ModOption {
            name,
            label,
            hotkey,
            default,
            values,
            value_hints: Vec::new(),
            parts: Vec::new(),
            needs,
            shown_value,
        });
    }
    let mut indexed: Vec<(usize, ModOption)> = out.options.into_iter().enumerate().collect();
    indexed.sort_by(|(ia, a), (ib, b)| {
        hotkey_sort_rank(&a.hotkey, *ia).cmp(&hotkey_sort_rank(&b.hotkey, *ib))
    });
    out.options = indexed.into_iter().map(|(_, o)| o).collect();

    if !out.options.is_empty() {
        let score_nude_look = |lk: &Look| -> i64 {
            let mut total = 0i64;
            for (raw_lbl, _op) in lk.0.values() {
                let p = clean_part_piece_label(raw_lbl)
                    .unwrap_or_else(|| raw_lbl.clone())
                    .to_ascii_lowercase();
                if p.is_empty() {
                    continue;
                }
                // Keep hair / head / face / eyes / ears / natural body marks neutral so author hairstyle stays intact
                if p.starts_with("hair")
                    || p.starts_with("bang")
                    || matches!(
                        p.as_str(),
                        "face" | "head" | "eye" | "eyes" | "brow" | "brows" | "lash" | "lashes"
                            | "teeth" | "tongue" | "ear" | "ears" | "mole" | "halo"
                    )
                {
                    continue;
                }
                if [
                    "preg", "cum", "bukkake", "semen", "creampie", "gag", "blindfold", "bondage",
                    "rope", "dildo", "vibrator",
                ]
                .iter()
                .any(|k| p.contains(k))
                {
                    total -= 900;
                } else if ["nude", "naked", "barebody"].iter().any(|k| p.contains(k)) {
                    total += 800;
                } else if ["barefeet", "barefoot", "feetl", "feetr"]
                    .iter()
                    .any(|k| p.contains(k))
                    || matches!(p.as_str(), "feet" | "foot")
                {
                    total += 180;
                } else if ["barehands", "barehand"].iter().any(|k| p.contains(k))
                    || matches!(p.as_str(), "hands" | "hand")
                {
                    total += 180;
                } else if ["pussy", "vagina", "nipple", "penis", "dick", "cock", "balls"]
                    .iter()
                    .any(|k| p.contains(k))
                {
                    total += 260;
                } else if [
                    "bodysuit", "swimsuit", "bikini", "dress", "clothes", "outfit", "uniform",
                    "coat", "jacket", "shirt", "blouse", "sweater", "hoodie", "vest", "top", "bra",
                    "corset", "armor", "robe", "cape", "cloak", "apron", "skirt", "pants",
                    "trouser", "jeans", "shorts", "bloomers", "underwear", "panty", "pantsu",
                    "panties", "loincloth", "leotard",
                ]
                .iter()
                .any(|k| p.contains(k))
                {
                    total -= 260;
                } else if [
                    "shoe", "boot", "heel", "sandal", "slipper", "sneaker", "stocking", "sock",
                    "thighhigh", "tights", "legging", "pantyhose", "bunnyfeet", "paw", "glove",
                    "sleeve", "cuff", "armlet", "gauntlet",
                ]
                .iter()
                .any(|k| p.contains(k))
                {
                    total -= 150;
                } else if [
                    "collar", "choker", "necklace", "ribbon", "tie", "scarf", "bag", "backpack",
                    "pouch", "belt", "harness", "strap", "garter", "bracelet", "ring", "crown",
                    "tiara", "hat", "cap", "helmet", "glasses", "sunglass", "visor", "mask",
                    "veil", "bunnyear", "catear", "cateart", "tail", "wing", "weapon", "sword",
                    "sheath", "scabbard", "flask", "heart",
                ]
                .iter()
                .any(|k| p.contains(k))
                {
                    total -= 60;
                }
            }
            for pic in lk.1.iter().chain(lk.2.iter()) {
                let low = pic.to_ascii_lowercase();
                if low.contains("cum") || low.contains("bukkake") {
                    total -= 350;
                } else if low.contains("nude") {
                    total += 90;
                }
            }
            total
        };

        let nude_started = std::time::Instant::now();
        let nude_in_time = || nude_started.elapsed() < std::time::Duration::from_millis(2000);
        let is_hair_only = |opt_low: &str| -> bool {
            (opt_low.starts_with("hair") || opt_low.starts_with("bang"))
                && !opt_low.contains("cloth")
                && !opt_low.contains("nude")
        };
        let is_special_off_var = |opt_low: &str| -> bool {
            [
                "preg", "cum", "bukkake", "gag", "bondage", "transparent", "transp",
            ]
            .iter()
            .any(|k| opt_low.contains(k))
        };

        let seed_a: Vec<f64> = out
            .options
            .iter()
            .map(|o| {
                let n = o.name.trim_start_matches('$').to_ascii_lowercase();
                if matches!(n.as_str(), "nude" | "naked" | "barefeet" | "barehands")
                    && o.values.contains(&1.0)
                {
                    1.0
                } else {
                    o.default
                }
            })
            .collect();

        // Second seed initializes multi-state outfit cycles (`0..N`, where `N` is typically "off / bare")
        // to their terminal state so coupled toggles (`$clothestoggle = 5` + `$pantsutoggle = 3`)
        // never get trapped in a single-variable saddle point.
        let seed_b: Vec<f64> = out
            .options
            .iter()
            .map(|o| {
                let n = o.name.trim_start_matches('$').to_ascii_lowercase();
                if is_hair_only(&n) {
                    o.default
                } else if is_special_off_var(&n) || n.ends_with("toggleb") {
                    if o.values.contains(&0.0) {
                        0.0
                    } else {
                        o.default
                    }
                } else if matches!(n.as_str(), "nude" | "naked" | "barefeet" | "barehands")
                    && o.values.contains(&1.0)
                {
                    1.0
                } else if o.values.len() > 2 {
                    o.values.last().copied().unwrap_or(o.default)
                } else if o.values.contains(&0.0) {
                    0.0
                } else {
                    o.default
                }
            })
            .collect();

        let eval_state_score = |vals: &[f64]| -> i64 {
            let pairs: Vec<(&str, f64)> = out
                .options
                .iter()
                .zip(vals)
                .map(|(o, &v)| (o.name.as_str(), v))
                .collect();
            let Ok(lk) = look(&pairs) else {
                return i64::MIN / 2;
            };
            let mut s = score_nude_look(&lk);
            for (o, &v) in out.options.iter().zip(vals) {
                let n = o.name.trim_start_matches('$').to_ascii_lowercase();
                if matches!(n.as_str(), "nude" | "naked" | "barefeet" | "barehands")
                    && (v - 1.0).abs() < 1e-6
                {
                    s += 25;
                } else if is_special_off_var(&n) && v.abs() < 1e-6 {
                    s += 25;
                }
            }
            s
        };

        let optimize_seed = |mut vals: Vec<f64>| -> (Vec<f64>, i64) {
            let mut cur_score = eval_state_score(&vals);
            for _pass in 0..3 {
                let mut changed_any = false;
                for idx in 0..out.options.len() {
                    if !nude_in_time() {
                        break;
                    }
                    let opt = &out.options[idx];
                    let opt_low = opt.name.trim_start_matches('$').to_ascii_lowercase();
                    if is_hair_only(&opt_low) {
                        vals[idx] = opt.default;
                        continue;
                    }
                    let cur_v = vals[idx];
                    let scored: Vec<(f64, i64)> = opt
                        .values
                        .par_iter()
                        .filter_map(|&cand_v| {
                            let trial: Vec<(&str, f64)> = out
                                .options
                                .iter()
                                .enumerate()
                                .map(|(j, o)| (o.name.as_str(), if j == idx { cand_v } else { vals[j] }))
                                .collect();
                            let lk = look(&trial).ok()?;
                            let mut s = score_nude_look(&lk);
                            if matches!(
                                opt_low.as_str(),
                                "nude" | "naked" | "barefeet" | "barehands"
                            ) && (cand_v - 1.0).abs() < 1e-6
                            {
                                s += 25;
                            }
                            if is_special_off_var(&opt_low) && cand_v.abs() < 1e-6 {
                                s += 25;
                            }
                            Some((cand_v, s))
                        })
                        .collect();
                    let mut best_v = cur_v;
                    let mut best_s = i64::MIN;
                    for (cand_v, s) in scored {
                        let prefer_tie = (cand_v - cur_v).abs() < 1e-6;
                        if s > best_s || (s == best_s && prefer_tie) {
                            best_s = s;
                            best_v = cand_v;
                        }
                    }
                    if best_s > i64::MIN && (best_v - vals[idx]).abs() > 1e-6 {
                        vals[idx] = best_v;
                        cur_score = best_s;
                        changed_any = true;
                    } else if best_s > cur_score {
                        cur_score = best_s;
                    }
                }
                if !changed_any {
                    break;
                }
            }
            (vals, cur_score)
        };

        let default_score = score_nude_look(&base);
        let (vals_b, score_b) = optimize_seed(seed_b);
        let (vals_a, score_a) = optimize_seed(seed_a);
        let (mut chosen_vals, best_global_score) = if score_b >= score_a {
            (vals_b, score_b)
        } else {
            (vals_a, score_a)
        };

        // Keyword scoring misses unlabeled pieces (`pijian`, `PanelBack`, `shoulder`).
        // Hide every clothing mesh a toggle can draw. A swap has no hidden authored
        // value when both states draw clothes; keep the value that leaves the least
        // clothing if nothing hides both meshes.
        for idx in 0..out.options.len() {
            let opt = &out.options[idx];
            if nude_preset_keeps_toggle(opt) {
                let n = toggle_name_key(&opt.name);
                if n.starts_with("hair")
                    || n.starts_with("bang")
                    || matches!(
                        n.as_str(),
                        "face" | "head" | "makeup" | "eye" | "eyes" | "brow" | "brows"
                    )
                {
                    chosen_vals[idx] = opt.default;
                } else if let Some(shown) = opt.shown_value {
                    chosen_vals[idx] = shown;
                }
                continue;
            }
            let mut trial_looks: Vec<(f64, BTreeMap<(usize, usize), (String, i32)>)> = Vec::new();
            for &cand in &opt.values {
                let pairs: Vec<(&str, f64)> = out
                    .options
                    .iter()
                    .enumerate()
                    .map(|(j, o)| {
                        (
                            o.name.as_str(),
                            if j == idx { cand } else { chosen_vals[j] },
                        )
                    })
                    .collect();
                if let Ok(lk) = look(&pairs) {
                    trial_looks.push((cand, lk.0));
                }
            }
            let cloth_keys = varying_clothing_draw_keys(&trial_looks);
            if cloth_keys.is_empty() {
                if let Some(hidden) = toggle_hidden_value(opt) {
                    chosen_vals[idx] = hidden;
                }
                continue;
            }
            let mut best_v = chosen_vals[idx];
            let mut best = (usize::MAX, usize::MAX);
            for (cand, lk) in &trial_looks {
                let rank = clothing_remaining(lk, &cloth_keys);
                let prefer_current = (*cand - chosen_vals[idx]).abs() < 1e-6;
                if rank < best || (rank == best && prefer_current) {
                    best = rank;
                    best_v = *cand;
                }
            }
            chosen_vals[idx] = best_v;
        }

        let any_non_default = out
            .options
            .iter()
            .zip(&chosen_vals)
            .any(|(o, &v)| (v - o.default).abs() > 1e-6);
        if best_global_score > default_score || any_non_default {
            for (o, &v) in out.options.iter().zip(&chosen_vals) {
                out.nude_preset.insert(o.name.clone(), v);
            }
        }
    }

    Ok(out)
}

/// The name that files of one mod share, from the lines before the first section.
fn ini_namespace(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("namespace"))
        .map(|(_, v)| v.trim().to_ascii_lowercase())
}

fn prune_lod_and_conflicting_mesh_inis(dir: &Path, inis: Vec<PathBuf>) -> Vec<PathBuf> {
    if inis.len() <= 1 {
        return inis;
    }
    struct IniMeshProbe {
        path: PathBuf,
        is_lod: bool,
        has_merger: bool,
        pos_buf: Option<(PathBuf, u64)>,
    }
    let mut probed = Vec::with_capacity(inis.len());
    for ini in inis {
        let stem_low = ini
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_lod = matches!(stem_low.as_str(), "lod" | "lod1" | "lod2")
            || ["-lod", "_lod", "-lod1", "_lod1", "-lod2", "_lod2"]
                .iter()
                .any(|sfx| stem_low.ends_with(sfx));
        let mut has_merger = false;
        let mut pos_buf: Option<(PathBuf, u64)> = None;
        if let Ok(raw) = fs::read(&ini) {
            let txt = String::from_utf8_lossy(&raw);
            if txt.to_ascii_lowercase().contains("skeletonmerger") {
                has_merger = true;
            }
            for ln in txt.lines() {
                let t = ln.trim();
                if t.starts_with(';') {
                    continue;
                }
                if let Some((k, v)) = t.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("filename") {
                        let rel = v.trim().replace('\\', "/");
                        let low = rel.to_ascii_lowercase();
                        if low.contains("position") && low.ends_with(".buf") {
                            let fpath = dir.join(&rel);
                            if fpath.is_file() {
                                let len = fs::metadata(&fpath).map(|m| m.len()).unwrap_or(0);
                                let canon = fs::canonicalize(&fpath).unwrap_or(fpath);
                                if pos_buf.as_ref().map(|(_, l)| len > *l).unwrap_or(true) {
                                    pos_buf = Some((canon, len));
                                }
                            }
                        }
                    }
                }
            }
        }
        probed.push(IniMeshProbe {
            path: ini,
            is_lod,
            has_merger,
            pos_buf,
        });
    }

    if let Some(best) = probed
        .iter()
        .filter(|p| p.pos_buf.is_some())
        .max_by_key(|p| {
            (
                u8::from(!p.is_lod),
                u8::from(p.has_merger),
                p.pos_buf.as_ref().map(|(_, l)| *l).unwrap_or(0),
            )
        })
    {
        let primary_pos = &best.pos_buf.as_ref().unwrap().0;
        return probed
            .iter()
            .filter(|p| match &p.pos_buf {
                Some((pb, _)) => pb == primary_pos && (!p.is_lod || best.is_lod),
                None => !p.is_lod,
            })
            .map(|p| p.path.clone())
            .collect();
    }

    if probed.iter().any(|p| !p.is_lod) {
        return probed.into_iter().filter(|p| !p.is_lod).map(|p| p.path).collect();
    }
    probed.into_iter().map(|p| p.path).collect()
}

fn select_active_mod_root_and_inis(mod_root: &Path) -> (PathBuf, Vec<PathBuf>) {
    let all_inis = find_mod_ini_files(mod_root);
    let mut by_dir: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for ini in &all_inis {
        let dir = ini.parent().unwrap_or(mod_root).to_path_buf();
        by_dir.entry(dir).or_default().push(ini.clone());
    }
    for (dir, list) in by_dir.iter_mut() {
        let taken = std::mem::take(list);
        *list = prune_lod_and_conflicting_mesh_inis(dir, taken);
    }
    if by_dir.len() <= 1 {
        let (dir, list) = by_dir
            .into_iter()
            .next()
            .unwrap_or_else(|| (mod_root.to_path_buf(), all_inis));
        return (dir, list);
    }

    let mut scored: Vec<(u8, u64, usize, PathBuf, Vec<PathBuf>)> = Vec::new();
    for (dir, inis) in by_dir {
        let mut has_pos = false;
        let mut has_idx = false;
        let mut has_blend = false;
        let mut has_merger = false;
        let mut pos_size = 0u64;
        for ini in &inis {
            let Ok(raw) = fs::read(ini) else { continue };
            let txt = String::from_utf8_lossy(&raw);
            if txt.to_ascii_lowercase().contains("skeletonmerger") {
                has_merger = true;
            }
            for ln in txt.lines() {
                let t = ln.trim();
                if t.starts_with(';') {
                    continue;
                }
                if let Some((k, v)) = t.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("filename") {
                        let rel = v.trim().replace('\\', "/");
                        let fpath = dir.join(&rel);
                        if fpath.is_file() {
                            let low = rel.to_ascii_lowercase();
                            if low.contains("position") && low.ends_with(".buf") {
                                has_pos = true;
                                pos_size = pos_size.max(fs::metadata(&fpath).map(|m| m.len()).unwrap_or(0));
                            } else if (low.contains("index") || low.ends_with(".ib")) && low.ends_with(".buf") {
                                has_idx = true;
                            } else if low.contains("blend") && !low.contains("remap") && low.ends_with(".buf") {
                                has_blend = true;
                            }
                        }
                    }
                }
            }
        }
        if has_pos && has_idx && has_blend {
            scored.push((u8::from(has_merger), pos_size, inis.len(), dir, inis));
        }
    }

    if let Some((_, _, _, best_dir, best_inis)) = scored
        .into_iter()
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)))
    {
        // One mod can be spread over several files, which then share a namespace.
        let space = |p: &PathBuf| fs::read(p).ok().and_then(|raw| ini_namespace(&String::from_utf8_lossy(&raw)));
        let spaces: HashSet<String> = best_inis.iter().filter_map(space).collect();
        let mut inis = best_inis;
        for ini in &all_inis {
            if !inis.contains(ini) && space(ini).is_some_and(|s| spaces.contains(&s)) {
                inis.push(ini.clone());
            }
        }
        (best_dir, inis)
    } else {
        (mod_root.to_path_buf(), all_inis)
    }
}

#[derive(Debug, Clone)]
pub struct WwmiDrawCall {
    pub index_count: usize,
    pub first_index: usize,
    pub base_vertex: usize,
    pub match_first_index: i64,
    pub mesh_label: String,
    pub section_name: String,
    pub blend_remap_id: Option<usize>,
    pub custom_mesh_scale: f64,
    pub opacity: Option<f32>,
    pub textures: BTreeMap<String, IniResource>,
}

#[derive(Debug, Clone)]
pub struct ParsedWwmiMod {
    pub buffers: HashMap<String, IniResource>,
    pub vg_merges: Vec<VgMerge>,
    pub draws: Vec<WwmiDrawCall>,
    pub all_dds: Vec<PathBuf>,
    pub active_dds: HashSet<PathBuf>,
    /// Texture hash of the game to the file that replaces it.
    pub hash_files: HashMap<u32, PathBuf>,
    /// Every file referenced by a `[TextureOverride*]` section (including unchosen toggle branches)
    /// mapped to that section's current `hash`, so unchosen variants stay grouped with the chosen one.
    pub variant_hashes: HashMap<PathBuf, u32>,
}

pub fn parse_wwmi_mod_folder(
    mod_root: &Path,
    var_overrides: Option<&HashMap<String, f64>>,
) -> Result<ParsedWwmiMod> {
    let (active_root, inis) = select_active_mod_root_and_inis(mod_root);
    if inis.is_empty() {
        bail!("在 {} 找不到任何有效的 .ini 設定檔", mod_root.display());
    }

    let mut sections_raw: Vec<(PathBuf, String, Vec<String>)> = Vec::new();
    for ini_path in &inis {
        let raw_bytes = fs::read(ini_path)?;
        let raw_text = String::from_utf8_lossy(&raw_bytes);
        if raw_text.starts_with("; WAI STAGE FORMAT ")
            || raw_text.contains("由 WuWaAnimationImporter 產生")
        {
            bail!("這是已烘焙好的 WAI 舞台模組，請直接放到 WWMI 的 Mods 資料夾使用，無須再當成外觀 Mod 匯入。");
        }
        let mut cur_name = String::new();
        let mut cur_lines: Vec<String> = Vec::new();
        for raw_line in raw_text.lines() {
            let stripped = raw_line.trim();
            if stripped.is_empty() {
                continue;
            }
            if stripped.starts_with('[') && stripped.ends_with(']') {
                if !cur_name.is_empty() {
                    sections_raw.push((ini_path.clone(), cur_name, cur_lines));
                }
                cur_name = stripped[1..stripped.len() - 1].trim().to_string();
                cur_lines = Vec::new();
            } else if !cur_name.is_empty() {
                cur_lines.push(stripped.to_string());
            }
        }
        if !cur_name.is_empty() {
            sections_raw.push((ini_path.clone(), cur_name, cur_lines));
        }
    }

    let mut constants: HashMap<String, f64> = HashMap::new();
    constants.insert("$custom_mesh_scale".to_string(), 1.0);
    let mut resources: HashMap<String, IniResource> = HashMap::new();
    let mut section_map: HashMap<String, Vec<String>> = HashMap::new();
    let mut remap_buf_to_id: HashMap<String, usize> = HashMap::new();

    let re_const =
        Regex::new(r"(?i)^(?:global\s+)?(?:persist\s+)?(\$[A-Za-z0-9_]+)\s*=\s*([-+]?\d+(?:\.\d+)?)")
            .unwrap();
    let re_ref_prefix = Regex::new(r"(?i)^(?:[a-z_][a-z0-9_]*\s*=\s*)?(?:r+ef|copy)\s+").unwrap();

    for (ini_path, sname, lines) in &sections_raw {
        let slow = sname.to_ascii_lowercase();
        section_map.insert(slow.clone(), lines.clone());
        let mut last_remap_id: Option<usize> = None;
        for ln in lines {
            if ln.starts_with(';') {
                continue;
            }
            if let Some((k, v)) = ln.split_once('=') {
                let kl = k.trim().to_ascii_lowercase();
                let tail = kl.rsplit('\\').next().unwrap_or(&kl);
                if tail == "$blend_remap_id" || tail == "blend_remap_id" {
                    if let Ok(rid) = v.trim().parse::<usize>() {
                        last_remap_id = Some(rid);
                    }
                } else if kl.starts_with("resourceremappedblendbuffer") && kl != "resourceremappedblendbufferrw" {
                    if let Some(rid) = last_remap_id {
                        remap_buf_to_id.insert(kl, rid);
                    }
                }
            }
        }
        if slow == "constants" {
            for ln in lines {
                if ln.starts_with(';') {
                    continue;
                }
                if let Some(caps) = re_const.captures(ln) {
                    if let Ok(v) = caps[2].parse::<f64>() {
                        constants.insert(caps[1].to_ascii_lowercase(), v);
                    }
                }
            }
        } else if slow.starts_with("resource") {
            let mut info = IniResource {
                name: sname.clone(),
                ..Default::default()
            };
            let mut rel_file = String::new();
            for ln in lines {
                if ln.starts_with(';') {
                    continue;
                }
                let Some((k, v)) = ln.split_once('=') else {
                    continue;
                };
                let kl = k.trim().to_ascii_lowercase();
                let val = v.trim();
                match kl.as_str() {
                    "filename" => rel_file = val.to_string(),
                    "format" => info.format = val.to_string(),
                    "stride" => info.stride = val.parse().unwrap_or(0),
                    _ => {}
                }
            }
            if !rel_file.is_empty() {
                let rel_clean = rel_file.replace('\\', "/");
                let fpath = ini_path
                    .parent()
                    .unwrap_or(&active_root)
                    .join(rel_clean);
                if fpath.is_file() {
                    info.abs_path = fs::canonicalize(&fpath).unwrap_or(fpath);
                    resources.insert(slow, info);
                }
            }
        }
    }

    // Pre-scan [TextureOverride*BoneDataCB*] filter_index so `if vs-cb4 == 3381.7777` activates SkeletonMerger,
    // and [TextureOverride*FormatBC7*] filter_index so RabbitFX-less `CommandListBindTextures*` activates ps-t0..ps-t3.
    let mut bone_cb_filter = 3381.7777f64;
    let mut bc7_tex_filter: Option<f64> = None;
    let mut bc7_tex_is_lod = true;
    for (_, sname, lines) in &sections_raw {
        let slow = sname.to_ascii_lowercase();
        if slow.starts_with("textureoverride") && slow.contains("bonedatacb") {
            for ln in lines {
                if ln.starts_with(';') {
                    continue;
                }
                if let Some((k, v)) = ln.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("filter_index") {
                        if let Ok(fi) = v.trim().parse::<f64>() {
                            bone_cb_filter = fi;
                        }
                    }
                }
            }
        } else if slow.starts_with("textureoverride") {
            let mut has_bc7 = false;
            let mut fi_val: Option<f64> = None;
            for ln in lines {
                if ln.starts_with(';') {
                    continue;
                }
                if let Some((k, v)) = ln.split_once('=') {
                    let kl = k.trim().to_ascii_lowercase();
                    if kl == "match_format" && v.to_ascii_lowercase().contains("bc7") {
                        has_bc7 = true;
                    } else if kl == "filter_index" {
                        fi_val = v.trim().parse::<f64>().ok();
                    }
                }
            }
            if has_bc7 {
                if let Some(fi) = fi_val {
                    let is_lod = slow.ends_with("lod");
                    if bc7_tex_filter.is_none() || (bc7_tex_is_lod && !is_lod) {
                        bc7_tex_filter = Some(fi);
                        bc7_tex_is_lod = is_lod;
                    }
                }
            }
        }
    }

    // WWMI Mods start disabled at init until RegisterMod runs in-game; simulate active runtime state.
    constants.insert("$mod_enabled".to_string(), 1.0);
    constants.insert("$object_detected".to_string(), 1.0);
    constants.insert("$state_id".to_string(), 1.0);
    constants.insert("$enable_ib_callbacks".to_string(), 1.0);
    constants.insert("vs-cb4".to_string(), bone_cb_filter);
    constants.insert("vs-cb3".to_string(), bone_cb_filter);
    if let Some(bf) = bc7_tex_filter {
        constants.insert("ps-t0".to_string(), bf);
        constants.insert("ps-t1".to_string(), 0.0);
        constants.insert("ps-t2".to_string(), 0.0);
        constants.insert("ps-t3".to_string(), bf);
    }

    if let Some(ov) = var_overrides {
        for (k, &v) in ov {
            let kl = k.to_ascii_lowercase();
            let key = if kl.starts_with('$') {
                kl
            } else {
                format!("${kl}")
            };
            constants.insert(key, v);
        }
    }

    // 2. Auto-discover mesh buffers by resource name + filename tag
    let mut buffers: HashMap<String, IniResource> = HashMap::new();
    let mut res_keys: Vec<String> = resources.keys().cloned().collect();
    res_keys.sort();
    for rkey in &res_keys {
        let rinfo = &resources[rkey];
        let ext = rinfo
            .abs_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "buf" | "ib" | "vb") {
            continue;
        }
        let fname_low = rinfo
            .abs_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let tag = format!("{rkey} {fname_low}");
        if tag.contains("position") && !buffers.contains_key("position") {
            buffers.insert("position".into(), rinfo.clone());
        } else if tag.contains("vector") && !buffers.contains_key("vector") {
            buffers.insert("vector".into(), rinfo.clone());
        } else if tag.contains("texcoord") && !buffers.contains_key("texcoord") {
            buffers.insert("texcoord".into(), rinfo.clone());
        } else if tag.contains("color") && !buffers.contains_key("color") {
            buffers.insert("color".into(), rinfo.clone());
        } else if (tag.contains("vertexvg") || tag.contains("fullrangevg"))
            && !buffers.contains_key("vertex_vg")
        {
            buffers.insert("vertex_vg".into(), rinfo.clone());
        } else if tag.contains("forward")
            && tag.contains("remap")
            && !buffers.contains_key("forward_map")
        {
            buffers.insert("forward_map".into(), rinfo.clone());
        } else if (tag.contains("reverse") && tag.contains("remap")) || tag.contains("shapekey") {
            continue;
        } else if tag.contains("blend")
            && !tag.contains("remap")
            && !buffers.contains_key("blend")
        {
            buffers.insert("blend".into(), rinfo.clone());
        } else if tag.contains("index") && !buffers.contains_key("index") {
            buffers.insert("index".into(), rinfo.clone());
        }
    }

    // Supplement from explicit vb0/ib/cs-t35 slot assignments
    for (_, _, lines) in &sections_raw {
        for ln in lines {
            if ln.starts_with(';') {
                continue;
            }
            let Some((k, v)) = ln.split_once('=') else {
                continue;
            };
            let kl = k.trim().to_ascii_lowercase();
            let vl = re_ref_prefix.replace(v.trim(), "").trim().to_ascii_lowercase();
            let buf_key = match kl.as_str() {
                "vb0" => Some("position"),
                "vb1" => Some("vector"),
                "vb2" => Some("texcoord"),
                "vb3" => Some("color"),
                "vb4" => Some("blend"),
                "ib" => Some("index"),
                "cs-t35" => Some("vertex_vg"),
                "cs-t37" => Some("forward_map"),
                _ => None,
            };
            if let Some(bk) = buf_key {
                if !buffers.contains_key(bk) {
                    if let Some(r) = resources.get(&vl) {
                        buffers.insert(bk.to_string(), r.clone());
                    }
                }
            }
        }
    }

    for req in ["position", "index", "blend"] {
        if !buffers.contains_key(req) {
            bail!("此 WWMI Mod 缺少必要的網格緩衝區：{req}");
        }
    }

    // 3. Walk [TextureOverride*] + CommandLists
    let mut vg_merges: Vec<VgMerge> = Vec::new();
    let mut draws: Vec<WwmiDrawCall> = Vec::new();
    let mut active_dds: HashSet<PathBuf> = HashSet::new();
    let mut hash_files: HashMap<u32, PathBuf> = HashMap::new();
    let mut variant_hashes: HashMap<PathBuf, u32> = HashMap::new();
    let re_mesh = Regex::new(r"(?i)\[mesh:([^\]]+)\]").unwrap();
    let re_draw_comment = Regex::new(r"(?i)^;\s*draw\s+(.+)$").unwrap();

    struct WalkState {
        section_name: String,
        mesh_label: String,
        match_first_index: i64,
        env: HashMap<String, f64>,
        textures: BTreeMap<String, IniResource>,
        blend_enabled: bool,
        draw_opacity: Option<f32>,
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_lines(
        lines: &[String],
        state: &mut WalkState,
        section_map: &HashMap<String, Vec<String>>,
        resources: &HashMap<String, IniResource>,
        remap_buf_to_id: &HashMap<String, usize>,
        vg_merges: &mut Vec<VgMerge>,
        draws: &mut Vec<WwmiDrawCall>,
        active_dds: &mut HashSet<PathBuf>,
        re_mesh: &Regex,
        re_draw_comment: &Regex,
        re_ref_prefix: &Regex,
        depth: usize,
    ) {
        if depth > 12 {
            return;
        }
        // (parent_active, cur_active, any_taken)
        let mut cond_stack: Vec<(bool, bool, bool)> = Vec::new();
        let is_active = |st: &[(bool, bool, bool)]| st.iter().all(|&(pa, cur, _)| pa && cur);

        for ln in lines {
            if ln.starts_with(';') {
                if is_active(&cond_stack) {
                    if let Some(caps) = re_mesh.captures(ln) {
                        state.mesh_label = caps[1].trim().to_string();
                    } else if let Some(caps) = re_draw_comment.captures(ln) {
                        state.mesh_label = caps[1].trim().to_string();
                    }
                }
                continue;
            }
            let low = ln.to_ascii_lowercase();
            if low.starts_with("if ") {
                let pa = is_active(&cond_stack);
                let res = if pa {
                    eval_ini_cond(&ln[3..], &state.env)
                } else {
                    false
                };
                cond_stack.push((pa, res, res));
                continue;
            }
            if low.starts_with("elif ") || low.starts_with("else if ") {
                if let Some(&(pa, _, taken)) = cond_stack.last() {
                    let expr = if low.starts_with("elif ") {
                        &ln[5..]
                    } else {
                        &ln[8..]
                    };
                    let res = (!taken) && (pa && eval_ini_cond(expr, &state.env));
                    let len = cond_stack.len();
                    cond_stack[len - 1] = (pa, res, taken || res);
                }
                continue;
            }
            if low == "else" {
                if let Some(&(pa, _, taken)) = cond_stack.last() {
                    let len = cond_stack.len();
                    cond_stack[len - 1] = (pa, pa && !taken, true);
                }
                continue;
            }
            if low == "endif" {
                cond_stack.pop();
                continue;
            }

            if !is_active(&cond_stack) {
                continue;
            }
            let Some((k_raw, v_raw)) = ln.split_once('=') else {
                continue;
            };
            let kl = k_raw.trim().to_ascii_lowercase();
            let v = v_raw.trim();
            let vl = v.to_ascii_lowercase();

            if kl == "match_first_index" {
                if let Ok(mfi) = v.parse::<i64>() {
                    state.match_first_index = mfi;
                }
            } else if kl.starts_with('$') {
                if let Some(val) = eval_ini_num(v, &state.env) {
                    if let Some(tail) = kl.rsplit('\\').next() {
                        let short_k = if tail.starts_with('$') {
                            tail.to_string()
                        } else {
                            format!("${tail}")
                        };
                        if short_k == "$blend_remap_id" {
                            state.env.insert("$has_blend_remap".into(), 1.0);
                        }
                        state.env.insert(short_k, val);
                    }
                    state.env.insert(kl, val);
                }
            } else if kl == "resourceblendbufferoverride" {
                let rref = re_ref_prefix.replace(&vl, "").trim().to_string();
                if rref == "null" {
                    state.env.insert(kl, 0.0);
                    state.env.insert("$has_blend_remap".into(), 0.0);
                } else {
                    state.env.insert(kl, 1.0);
                    if let Some(&rid) = remap_buf_to_id.get(&rref) {
                        state.env.insert("$blend_remap_id".into(), rid as f64);
                        state.env.insert("$has_blend_remap".into(), 1.0);
                    }
                }
            } else if kl == "blend" {
                if vl.contains("blend_factor")
                    || vl.contains("src_alpha")
                    || vl.contains("inv_src_alpha")
                {
                    state.blend_enabled = true;
                    if state.draw_opacity.is_none() {
                        state.draw_opacity = Some(0.45);
                    }
                } else if vl == "disable" {
                    state.blend_enabled = false;
                    state.draw_opacity = None;
                }
            } else if kl == "blend_factor[0]" {
                if let Some(bf) = eval_ini_num(v, &state.env) {
                    if (0.02..0.98).contains(&bf) {
                        state.draw_opacity = Some(bf as f32);
                    }
                }
            } else if kl.starts_with("ps-t") || kl.starts_with("resource") || kl == "this" {
                let rref = re_ref_prefix.replace(&vl, "").trim().to_string();
                if kl.starts_with("ps-t")
                    && (rref == "null" || rref.starts_with("resourcesaved"))
                {
                    state.textures.remove(&kl);
                } else if let Some(rinfo) = resources.get(&rref) {
                    if is_mod_tex_file(&rinfo.abs_path, true) {
                        active_dds.insert(
                            fs::canonicalize(&rinfo.abs_path)
                                .unwrap_or_else(|_| rinfo.abs_path.clone()),
                        );
                        state.textures.insert(kl, rinfo.clone());
                    }
                }
            } else if kl == "run" {
                if vl.contains("skeletonmerger") {
                    let vm = VgMerge {
                        match_first_index: state.match_first_index,
                        vg_offset: state.env.get("$vg_offset").copied().unwrap_or(0.0).round()
                            as usize,
                        vg_count: state.env.get("$vg_count").copied().unwrap_or(0.0).round()
                            as usize,
                    };
                    if !vg_merges.iter().any(|e| {
                        e.match_first_index == vm.match_first_index
                            && e.vg_offset == vm.vg_offset
                            && e.vg_count == vm.vg_count
                    }) {
                        vg_merges.push(vm);
                    }
                } else if let Some(sub_lines) = section_map.get(&vl) {
                    let prev_tex_cnt = state.textures.len();
                    let is_cshader = vl.starts_with("customshader");
                    let saved_blend = (state.blend_enabled, state.draw_opacity);
                    let set_temp_lbl = is_cshader && state.mesh_label.is_empty();
                    if set_temp_lbl {
                        state.mesh_label = v.to_string();
                    }
                    walk_lines(
                        sub_lines,
                        state,
                        section_map,
                        resources,
                        remap_buf_to_id,
                        vg_merges,
                        draws,
                        active_dds,
                        re_mesh,
                        re_draw_comment,
                        re_ref_prefix,
                        depth + 1,
                    );
                    if is_cshader {
                        state.blend_enabled = saved_blend.0;
                        state.draw_opacity = saved_blend.1;
                        if set_temp_lbl {
                            state.mesh_label.clear();
                        }
                    }
                    // Fallback pass for 2-slot components (e.g. Face): (ps-t0 != bf && ps-t1 == bf)
                    if state.textures.len() == prev_tex_cnt && vl.contains("bindtexture") {
                        if let Some(bf) = state.env.get("ps-t3").copied().filter(|&x| x > 0.0) {
                            let old_t0 = state.env.get("ps-t0").copied();
                            let old_t1 = state.env.get("ps-t1").copied();
                            state.env.insert("ps-t0".into(), 0.0);
                            state.env.insert("ps-t1".into(), bf);
                            state.env.insert("ps-t3".into(), 0.0);
                            walk_lines(
                                sub_lines,
                                state,
                                section_map,
                                resources,
                                remap_buf_to_id,
                                vg_merges,
                                draws,
                                active_dds,
                                re_mesh,
                                re_draw_comment,
                                re_ref_prefix,
                                depth + 1,
                            );
                            if let Some(v0) = old_t0 {
                                state.env.insert("ps-t0".into(), v0);
                            }
                            if let Some(v1) = old_t1 {
                                state.env.insert("ps-t1".into(), v1);
                            }
                            state.env.insert("ps-t3".into(), bf);
                        }
                    }
                }
            } else if kl == "drawindexed" {
                let parts: Vec<&str> = v.split(',').map(|p| p.trim()).collect();
                if parts.len() >= 3 {
                    if let (Ok(icnt), Ok(fidx), Ok(bvert)) = (
                        parts[0].parse::<usize>(),
                        parts[1].parse::<usize>(),
                        parts[2].parse::<usize>(),
                    ) {
                        if icnt > 0 {
                            let label = if !state.mesh_label.is_empty() {
                                state.mesh_label.clone()
                            } else {
                                state.section_name.clone()
                            };
                            let blend_remap_id = if state.env.get("$has_blend_remap").copied().unwrap_or(0.0) > 0.5 {
                                Some(
                                    state
                                        .env
                                        .get("$blend_remap_id")
                                        .copied()
                                        .unwrap_or(0.0)
                                        .round() as usize,
                                )
                            } else {
                                None
                            };
                            draws.push(WwmiDrawCall {
                                index_count: icnt,
                                first_index: fidx,
                                base_vertex: bvert,
                                match_first_index: state.match_first_index,
                                mesh_label: label,
                                section_name: state.section_name.clone(),
                                blend_remap_id,
                                custom_mesh_scale: state
                                    .env
                                    .get("$custom_mesh_scale")
                                    .copied()
                                    .unwrap_or(1.0),
                                opacity: if state.blend_enabled {
                                    state.draw_opacity
                                } else {
                                    None
                                },
                                textures: state.textures.clone(),
                            });
                            state.mesh_label.clear();
                        }
                    }
                }
            }
        }
    }

    // Many mods work out every frame which pieces their switches show. Do that once, or pieces
    // meant as alternatives would all be drawn on top of each other.
    let mut switches: Vec<ToggleEntry> = Vec::new();
    for ini_path in &inis {
        parse_toggles_from_ini_text(&String::from_utf8_lossy(&fs::read(ini_path)?), &mut switches);
    }
    let mut frame = WalkState {
        section_name: String::new(),
        mesh_label: String::new(),
        match_first_index: -1,
        env: constants.clone(),
        textures: BTreeMap::new(),
        blend_enabled: false,
        draw_opacity: None,
    };
    for (_, _, lines) in sections_raw.iter().filter(|(_, n, _)| n.eq_ignore_ascii_case("present")) {
        walk_lines(
            lines,
            &mut frame,
            &section_map,
            &resources,
            &remap_buf_to_id,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut HashSet::new(),
            &re_mesh,
            &re_draw_comment,
            &re_ref_prefix,
            0,
        );
    }
    for (name, value) in constants.iter_mut() {
        let chosen = switches.iter().any(|t| t.name.eq_ignore_ascii_case(name));
        if name.starts_with('$') && !chosen && !is_internal_wwmi_var(name) {
            if let Some(v) = frame.env.get(name) {
                *value = *v;
            }
        }
    }

    for (_, sname, lines) in &sections_raw {
        if sname.to_ascii_lowercase().starts_with("textureoverride") {
            let mut st = WalkState {
                section_name: sname.clone(),
                mesh_label: String::new(),
                match_first_index: -1,
                env: constants.clone(),
                textures: BTreeMap::new(),
                blend_enabled: false,
                draw_opacity: None,
            };
            walk_lines(
                lines,
                &mut st,
                &section_map,
                &resources,
                &remap_buf_to_id,
                &mut vg_merges,
                &mut draws,
                &mut active_dds,
                &re_mesh,
                &re_draw_comment,
                &re_ref_prefix,
                0,
            );
            // Carry user global `$` state updates (e.g. CommandListtedomtoggle run in Component0
            // updating `$barehands`, `$barefeet`, `$bunnyfeet`, `$nude` for Component3) across
            // subsequent components in the same frame, matching 3DMigoto global variable semantics.
            for (name, value) in constants.iter_mut() {
                if name.starts_with('$') && !is_internal_wwmi_var(name) {
                    if let Some(&v) = st.env.get(name) {
                        *value = v;
                    }
                }
            }
            let hash = lines
                .iter()
                .filter_map(|l| l.split_once('='))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case("hash"))
                .and_then(|(_, v)| u32::from_str_radix(v.trim(), 16).ok());
            if let Some(h) = hash {
                if let Some(tex) = st.textures.get("this") {
                    hash_files.insert(h, tex.abs_path.clone());
                }
                for l in lines {
                    if let Some((k, v)) = l.split_once('=') {
                        if k.trim().eq_ignore_ascii_case("this") {
                            let rname = re_ref_prefix.replace(v.trim(), "").trim().to_ascii_lowercase();
                            if let Some(res) = resources.get(&rname) {
                                variant_hashes.insert(res.abs_path.clone(), h);
                            }
                        }
                    }
                }
            }
        }
    }

    if draws.is_empty() {
        bail!("在此 WWMI Mod 的 .ini 內找不到任何有效的 drawindexed 繪製區段");
    }

    let mut unique_draws = Vec::new();
    let mut seen_ranges: HashSet<(usize, usize, usize)> = HashSet::new();
    for d in draws {
        if seen_ranges.insert((d.first_index, d.index_count, d.base_vertex)) {
            unique_draws.push(d);
        }
    }

    let mut all_dds = Vec::new();
    let mut stack = vec![active_root.clone()];
    while let Some(dir) = stack.pop() {
        if let Ok(rd) = fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                let rel_disabled = p
                    .strip_prefix(&active_root)
                    .ok()
                    .map(|r| {
                        r.components().any(|c| {
                            c.as_os_str()
                                .to_string_lossy()
                                .to_ascii_uppercase()
                                .starts_with("DISABLED")
                        })
                    })
                    .unwrap_or(false);
                if rel_disabled {
                    continue;
                }
                if p.is_dir() {
                    stack.push(p);
                } else if is_mod_tex_file(&p, false) {
                    all_dds.push(p);
                }
            }
        }
    }
    all_dds.sort();

    Ok(ParsedWwmiMod {
        buffers,
        vg_merges,
        draws: unique_draws,
        all_dds,
        active_dds,
        hash_files,
        variant_hashes,
    })
}

fn build_vg_to_skeleton_map(
    base_char_id: &str,
    base_bone_map: &serde_json::Value,
    bones: &[BoneJson],
    vg_merges: &[VgMerge],
    store: Option<&mut KuroPakStore>,
) -> (HashMap<usize, usize>, Vec<serde_json::Value>) {
    let num_bones = bones.len().max(1);
    let base_sections = base_bone_map
        .get("sections")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let has_ue4_bmap = base_sections
        .iter()
        .any(|s| s.get("ue4_bone_map").is_some());
    let mut ue4_sections_by_first_idx: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut ue4_sections_list: Vec<Vec<usize>> = Vec::new();
    let mut matched_pak_secs: Vec<serde_json::Value> = Vec::new();

    if has_ue4_bmap {
        for s in &base_sections {
            let bm: Vec<usize> = s
                .get("ue4_bone_map")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_u64().map(|n| n as usize))
                        .collect()
                })
                .unwrap_or_default();
            if !bm.is_empty() {
                let key = s
                    .get("ue4_base_index")
                    .or_else(|| s.get("first_index"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(-1);
                if key >= 0 {
                    ue4_sections_by_first_idx.insert(key, bm.clone());
                }
                ue4_sections_list.push(bm);
            }
        }
    }

    let base_merge_score = if !has_ue4_bmap || vg_merges.is_empty() {
        0usize
    } else {
        vg_merges
            .iter()
            .enumerate()
            .filter(|&(ci, vm)| {
                ue4_sections_by_first_idx
                    .get(&vm.match_first_index)
                    .map(|b| b.len() == vm.vg_count)
                    .unwrap_or(false)
                    || ue4_sections_list
                        .get(ci)
                        .map(|b| b.len() == vm.vg_count)
                        .unwrap_or(false)
            })
            .count()
    };

    if let Some(store) =
        store.filter(|_| !has_ue4_bmap || (!vg_merges.is_empty() && base_merge_score < vg_merges.len()))
    {
        let base_root = base_char_id.strip_suffix("_fmodel").unwrap_or(base_char_id);
        let skin_pfx = format!("{base_root}_skin");
        let fmodel_skin_pfx = format!("{base_root}_fmodel_skin");
        {
            let matching_cands: Vec<_> = discover_store_characters(store, &[])
                .into_iter()
                .filter(|c| {
                    c.char_id == base_char_id
                        || c.char_id == base_root
                        || c.char_id == format!("{base_root}_fmodel")
                        || c.char_id.starts_with(&skin_pfx)
                        || c.char_id.starts_with(&fmodel_skin_pfx)
                })
                .collect();
            if !matching_cands.is_empty() {
                {
                    let base_name_to_idx: HashMap<&str, usize> = bones
                        .iter()
                        .enumerate()
                        .map(|(i, b)| (b.name.as_str(), b.index.unwrap_or(i)))
                        .collect();
                    let mut best_score = base_merge_score;
                    let mut best_fi_bonus = 0usize;
                    let mut best_by_fi: HashMap<i64, Vec<usize>> = HashMap::new();
                    let mut best_list: Vec<Vec<usize>> = Vec::new();
                    let mut best_secs: Vec<serde_json::Value> = Vec::new();

                    for h in matching_cands {
                        if let (Ok(ua), Ok(ue)) = (
                            store.read_file(&format!("{}.uasset", h.vfs_path), 0, -1, &|_| {}),
                            store.read_file(&format!("{}.uexp", h.vfs_path), 0, -1, &|_| {}),
                        ) {
                            if let Ok(sk) = parse_skeletal_mesh(&ua, &ue) {
                                let mut cand_by_fi: HashMap<i64, Vec<usize>> = HashMap::new();
                                let mut cand_list: Vec<Vec<usize>> = Vec::new();
                                let mut cand_secs: Vec<serde_json::Value> = Vec::new();
                                for sec in &sk.sections {
                                    if sec.disabled {
                                        continue;
                                    }
                                    let remapped: Vec<usize> = sec
                                        .bone_map
                                        .iter()
                                        .map(|&bi| {
                                            sk.bones
                                                .get(bi as usize)
                                                .and_then(|b| base_name_to_idx.get(b.name.as_str()))
                                                .copied()
                                                .unwrap_or(0)
                                        })
                                        .collect();
                                    let idx = cand_secs.len();
                                    let mat_name = sk
                                        .materials
                                        .get(sec.mat_idx)
                                        .map(|m| m.name.as_str())
                                        .unwrap_or("");
                                    cand_by_fi.insert(sec.base_index as i64, remapped.clone());
                                    cand_list.push(remapped.clone());
                                    cand_secs.push(serde_json::json!({
                                        "section": idx,
                                        "ue4_base_index": sec.base_index as i64,
                                        "ue4_bone_map": remapped,
                                        "material": mat_name,
                                        "kind": classify_primitive(mat_name, 0),
                                    }));
                                }
                                let (score, fi_bonus) = if vg_merges.is_empty() {
                                    (usize::from(!has_ue4_bmap), 0)
                                } else {
                                    let mut sc = 0usize;
                                    let mut fb = 0usize;
                                    for (ci, vm) in vg_merges.iter().enumerate() {
                                        let exact_fi = cand_by_fi
                                            .get(&vm.match_first_index)
                                            .map(|b| b.len() == vm.vg_count)
                                            .unwrap_or(false);
                                        let exact_ci = cand_list
                                            .get(ci)
                                            .map(|b| b.len() == vm.vg_count)
                                            .unwrap_or(false);
                                        if exact_fi || exact_ci || cand_list.iter().any(|b| b.len() == vm.vg_count) {
                                            sc += 1;
                                        }
                                        if exact_fi {
                                            fb += 2;
                                        } else if exact_ci {
                                            fb += 1;
                                        }
                                    }
                                    (sc, fb)
                                };
                                if score > best_score || (score == best_score && fi_bonus > best_fi_bonus) {
                                    best_score = score;
                                    best_fi_bonus = fi_bonus;
                                    best_by_fi = cand_by_fi;
                                    best_list = cand_list;
                                    best_secs = cand_secs;
                                }
                            }
                        }
                    }
                    if !best_list.is_empty() {
                        ue4_sections_by_first_idx = best_by_fi;
                        ue4_sections_list = best_list;
                        matched_pak_secs = best_secs;
                    }
                }
            }
        }
    }

    if ue4_sections_list.is_empty() {
        for s in &base_sections {
            if let Some(l2s) = s.get("local_to_skeleton").and_then(|v| v.as_object()) {
                if !l2s.is_empty() {
                    let mx = l2s
                        .keys()
                        .filter_map(|k| k.parse::<usize>().ok())
                        .max()
                        .unwrap_or(0);
                    let bm: Vec<usize> = (0..=mx)
                        .map(|i| {
                            l2s.get(&i.to_string())
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0) as usize
                        })
                        .collect();
                    if let Some(fi) = s.get("first_index").and_then(|v| v.as_i64()) {
                        ue4_sections_by_first_idx.insert(fi, bm.clone());
                    }
                    ue4_sections_list.push(bm);
                }
            }
        }
    }

    let mut vg_map: HashMap<usize, usize> = HashMap::new();
    for (ci, vm) in vg_merges.iter().enumerate() {
        let bm = ue4_sections_by_first_idx
            .get(&vm.match_first_index)
            .filter(|c| c.len() == vm.vg_count)
            .or_else(|| ue4_sections_list.get(ci).filter(|c| c.len() == vm.vg_count))
            .or_else(|| ue4_sections_by_first_idx.get(&vm.match_first_index))
            .or_else(|| ue4_sections_list.iter().find(|c| c.len() == vm.vg_count))
            .or_else(|| ue4_sections_list.get(ci));
        if let Some(bm) = bm {
            for k in 0..vm.vg_count.min(bm.len()) {
                vg_map.insert(vm.vg_offset + k, bm[k].min(num_bones - 1));
            }
        }
    }

    for b in 0..num_bones {
        vg_map.entry(b).or_insert(b);
    }
    (vg_map, matched_pak_secs)
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1F) as i32;
    let mant = (bits & 0x3FF) as u32;
    let fbits = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            let mut m = mant;
            let mut e = -14i32;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3FF;
            (sign << 31) | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        (sign << 31) | (0xFF << 23) | (mant << 13)
    } else {
        (sign << 31) | (((exp - 15 + 127) as u32) << 23) | (mant << 13)
    };
    f32::from_bits(fbits)
}

fn kind_without_trans_label(label: &str) -> &'static str {
    let mut stripped = label.to_ascii_lowercase();
    for tok in ["transparent", "translucent", "透明", "alpha"] {
        stripped = stripped.replace(tok, "");
    }
    let kind = classify_primitive(&stripped, 0);
    if kind == "alpha" {
        "cloth"
    } else {
        kind
    }
}

fn compute_uv_median_alpha(dds_path: &Path, raw_slice: &[usize], texcoords: &[u8]) -> Option<u8> {
    let dec = decode_dds_rgba8(dds_path)?;
    if dec.width == 0 || dec.height == 0 || raw_slice.is_empty() {
        return None;
    }
    let w = dec.width as usize;
    let h = dec.height as usize;
    let step = (raw_slice.len() / 2048).max(1);
    let mut alphas = Vec::with_capacity(2048);
    for &rv in raw_slice.iter().step_by(step) {
        let off = rv.saturating_mul(16);
        if off + 4 > texcoords.len() {
            continue;
        }
        let u = f16_to_f32(u16::from_le_bytes([texcoords[off], texcoords[off + 1]]));
        let v = f16_to_f32(u16::from_le_bytes([texcoords[off + 2], texcoords[off + 3]]));
        if !u.is_finite() || !v.is_finite() {
            continue;
        }
        let uw = u.rem_euclid(1.0);
        let vw = v.rem_euclid(1.0);
        let px = ((uw * w as f32) as usize).min(w - 1);
        let py = ((vw * h as f32) as usize).min(h - 1);
        let a = dec.rgba[(py * w + px) * 4 + 3];
        if a > 4 {
            alphas.push(a);
        }
    }
    if alphas.len() < 8 {
        return None;
    }
    alphas.sort_unstable();
    Some(alphas[alphas.len() / 2])
}

/// Detects when a toggle-selected variant diffuse atlas (e.g. a `$bukkake` or `Damaged/` body
/// texture ported from an older character base) forgot to update a localized accessory UV island
/// (such as `pantydown` in the bottom-left corner of Encore's body atlas, where the canonical
/// `Components-3` texture is white lace while `Damaged/` still contains Verina's vivid green leaf).
fn is_uv_island_unported_in_variant(
    cur_rgba: &(u32, u32, Vec<u8>),
    canon_rgba: &(u32, u32, Vec<u8>),
    raw_slice: &[usize],
    texcoords: &[u8],
) -> bool {
    let (w1, h1, ref px1) = *cur_rgba;
    let (w0, h0, ref px0) = *canon_rgba;
    if w1 == 0 || h1 == 0 || w0 == 0 || h0 == 0 || raw_slice.is_empty() {
        return false;
    }
    let mut uniq = raw_slice.to_vec();
    uniq.sort_unstable();
    uniq.dedup();
    if uniq.len() < 32 {
        return false;
    }
    let step = (uniq.len() / 1024).max(1);
    let mut total = 0usize;
    let mut corrupted = 0usize;
    for &rv in uniq.iter().step_by(step) {
        let off = rv.saturating_mul(16);
        if off + 4 > texcoords.len() {
            continue;
        }
        let u = f16_to_f32(u16::from_le_bytes([texcoords[off], texcoords[off + 1]]));
        let v = f16_to_f32(u16::from_le_bytes([texcoords[off + 2], texcoords[off + 3]]));
        if !u.is_finite() || !v.is_finite() {
            continue;
        }
        let uw = u.rem_euclid(1.0);
        let vw = v.rem_euclid(1.0);
        let x0 = ((uw * w0 as f32) as usize).min(w0 as usize - 1);
        let y0 = ((vw * h0 as f32) as usize).min(h0 as usize - 1);
        let x1 = ((uw * w1 as f32) as usize).min(w1 as usize - 1);
        let y1 = ((vw * h1 as f32) as usize).min(h1 as usize - 1);
        let i0 = (y0 * w0 as usize + x0) * 4;
        let i1 = (y1 * w1 as usize + x1) * 4;
        let (r0, g0, b0) = (px0[i0] as i32, px0[i0 + 1] as i32, px0[i0 + 2] as i32);
        let (r1, g1, b1) = (px1[i1] as i32, px1[i1 + 1] as i32, px1[i1 + 2] as i32);
        total += 1;
        let chroma0 = r0.max(g0).max(b0) - r0.min(g0).min(b0);
        let chroma1 = r1.max(g1).max(b1) - r1.min(g1).min(b1);
        let l1_diff = (r1 - r0).abs() + (g1 - g0).abs() + (b1 - b0).abs();
        let is_red_blood = r1 > g1 + 45 && r1 > b1 + 45;
        if chroma0 <= 40 && chroma1 >= 85 && chroma1 > chroma0 + 60 && l1_diff >= 110 && !is_red_blood {
            corrupted += 1;
        }
    }
    total >= 32 && corrupted >= 16 && corrupted * 100 >= total * 15
}

fn rescale_existing_clips_for_character(
    skeleton_dir: &Path,
    char_id: &str,
    old_scale: f64,
    new_scale: f64,
) {
    if old_scale <= 0.05 || new_scale <= 0.05 {
        return;
    }
    let ratio = new_scale / old_scale;
    if (ratio - 1.0).abs() <= 1e-3 {
        return;
    }
    let Some(data_dir) = skeleton_dir.parent() else {
        return;
    };
    let lib_path = data_dir.join("library.json");
    let clips_dir = data_dir.join("clips");
    if !lib_path.is_file() || !clips_dir.is_dir() {
        return;
    }
    let Ok(lib_raw) = fs::read_to_string(&lib_path) else {
        return;
    };
    let Ok(lib_val) = serde_json::from_str::<serde_json::Value>(&lib_raw) else {
        return;
    };
    let Some(clips) = lib_val.get("clips").and_then(|v| v.as_array()) else {
        return;
    };
    for c in clips {
        if c.get("character").and_then(|v| v.as_str()) != Some(char_id) {
            continue;
        }
        if c.get("paired_1to1").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(cid) = c.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let cpath = clips_dir.join(format!("{cid}.json"));
        let Ok(craw) = fs::read_to_string(&cpath) else {
            continue;
        };
        let Ok(mut cval) = serde_json::from_str::<serde_json::Value>(&craw) else {
            continue;
        };
        let mut touched = false;
        if let Some(tracks) = cval.get_mut("tracks").and_then(|v| v.as_object_mut()) {
            for tr in tracks.values_mut() {
                if let Some(trans) = tr.get_mut("translation").and_then(|v| v.as_array_mut()) {
                    for pt in trans {
                        if let Some(arr) = pt.as_array_mut() {
                            for coord in arr.iter_mut().take(3) {
                                if let Some(x) = coord.as_f64() {
                                    let scaled = ((x * ratio) * 1e5).round() / 1e5;
                                    *coord = serde_json::json!(scaled);
                                    touched = true;
                                }
                            }
                        }
                    }
                }
            }
        }
        if touched {
            if let Ok(out_s) = serde_json::to_string(&cval) {
                let _ = crate::bake::write_atomic(&cpath, out_s.as_bytes());
            }
        }
    }
}

/// Every .dds (and valid Textures/*.jpg, *.png) of the mod, also in folders that are not imported:
/// unchanged copies there show what a texture was before the author edited it.
fn all_dds_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for p in fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() {
                stack.push(p);
            } else if is_mod_tex_file(&p, false) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Writes `<name>_opaque.dds` next to a texture and returns its name.
fn opaque_copy(tex_dir: &Path, name: &str) -> Result<String> {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let out = format!("{stem}_opaque.dds");
    let dst = tex_dir.join(&out);
    if dst.is_file() {
        return Ok(out);
    }
    let Some(mut d) = decode_dds_rgba8(&tex_dir.join(name)) else {
        return Ok(name.to_string());
    };
    crate::fmodel_char::make_wuwa_opaque_alpha(&mut d.rgba);
    if d.width % 4 == 0 && d.height % 4 == 0 {
        write_dds_bc3(&dst, d.width, d.height, &d.rgba, d.is_srgb)?;
    } else {
        write_dds_rgba8(&dst, d.width, d.height, &d.rgba, d.is_srgb)?;
    }
    Ok(out)
}

/// The mod's textures matched to the slots of the original materials.
struct TextureLookup {
    game: GameTextures,
    plan: TexturePlan,
    group_of: HashMap<PathBuf, usize>,
    /// Best file per (part, slot).
    files: BTreeMap<(usize, String), PathBuf>,
}

impl TextureLookup {
    fn new(
        mut game: GameTextures,
        probes: &HashMap<PathBuf, DdsProbe>,
        parsed: &ParsedWwmiMod,
        mod_parts: &[ModComponent],
        part_of_draw: &dyn Fn(&WwmiDrawCall) -> Option<usize>,
    ) -> Self {
        let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let present: BTreeSet<usize> = parsed.draws.iter().filter_map(part_of_draw).collect();
        for &part in &present {
            if let Some(orig_comp) = mod_parts.get(part) {
                let drawn_icnt: usize = parsed
                    .draws
                    .iter()
                    .filter(|d| part_of_draw(d) == Some(part))
                    .map(|d| d.index_count)
                    .sum();
                if orig_comp.index_count > 0 && drawn_icnt != orig_comp.index_count {
                    game.modified_parts.insert(part);
                }
            }
        }
        // Textures the .ini binds to a part itself: more certain than the list in a file name,
        // unless the file's own `Components-N` name explicitly says it belongs to a different part.
        let mut bound: HashMap<PathBuf, BTreeSet<usize>> = HashMap::new();
        for d in &parsed.draws {
            let Some(part) = part_of_draw(d) else { continue };
            for (slot, tex) in d.textures.iter().filter(|(slot, t)| {
                slot.as_str() != "this" && !is_effect_tex_binding(slot, &t.name)
            }) {
                let _ = slot;
                let cpath = canon(&tex.abs_path);
                let pr = probes.get(&tex.abs_path).or_else(|| probes.get(&cpath));
                let contradicts_filename = pr
                    .and_then(|p| p.comp_indices.as_ref())
                    .is_some_and(|list| !list.is_empty() && !list.contains(&(part as i32)));
                if !contradicts_filename {
                    bound.entry(cpath).or_default().insert(part);
                }
            }
        }
        let mut hash_of_file: HashMap<PathBuf, u32> =
            parsed.variant_hashes.iter().map(|(p, h)| (canon(p), *h)).collect();
        for (h, p) in &parsed.hash_files {
            hash_of_file.insert(canon(p), *h);
        }
        let active: HashSet<PathBuf> = parsed.active_dds.iter().map(|p| canon(p)).collect();
        let usable: HashSet<PathBuf> = parsed
            .all_dds
            .iter()
            .chain(parsed.hash_files.values())
            .chain(
                parsed
                    .draws
                    .iter()
                    .flat_map(|d| d.textures.iter())
                    .filter(|(slot, r)| !is_effect_tex_binding(slot, &r.name))
                    .map(|(_, r)| &r.abs_path),
            )
            .map(|p| canon(p))
            .collect();
        // The same file can be listed by two spellings of its path.
        let mut files_seen: BTreeMap<PathBuf, &DdsProbe> = BTreeMap::new();
        for (p, pr) in probes {
            files_seen.insert(canon(p), pr);
        }

        let mut groups: Vec<ModTexture> = Vec::new();
        let mut members: Vec<Vec<PathBuf>> = Vec::new();
        let mut by_hash: HashMap<u32, usize> = HashMap::new();
        let mut group_of = HashMap::new();
        for (path, pr) in &files_seen {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let hash = hash_of_file.get(path).copied().or_else(|| extract_t_hash_from_name(stem));
            let fresh = groups.len();
            let g = match hash {
                Some(h) => *by_hash.entry(h).or_insert(fresh),
                None => fresh,
            };
            if g == fresh {
                groups.push(ModTexture { small: true, unplaced: hash.is_none(), ..Default::default() });
                members.push(Vec::new());
            }
            group_of.insert(path.clone(), g);
            let tex = &mut groups[g];
            tex.thumbs.extend(pr.thumb.clone());
            if !usable.contains(path) {
                continue;
            }
            members[g].push(path.clone());
            tex.small &= pr.width.max(pr.height) <= 512;
            for kind in ["cloth", "hair", "face"] {
                tex.looks_like.insert(classify_dds_probe(Some(*pr), stem, kind, "").to_string());
            }
            for &c in pr.comp_indices.iter().flatten() {
                tex.parts.insert(c as usize);
            }
            if pr.comp_indices.is_none() {
                for tok in stem.split(|c: char| !c.is_ascii_alphanumeric()) {
                    match tok.to_ascii_lowercase().as_str() {
                        "eye" | "eyes" => {
                            tex.kind_hints.insert("eye".to_string());
                        }
                        "face" => {
                            tex.kind_hints.insert("face".to_string());
                        }
                        "bang" | "bangs" => {
                            tex.kind_hints.insert("bangs".to_string());
                        }
                        "hair" => {
                            tex.kind_hints.insert("hair".to_string());
                        }
                        _ => {}
                    }
                }
            }
        }
        for (g, files) in members.iter().enumerate() {
            if files.is_empty() {
                groups[g] = ModTexture::default(); // nothing here to fill a slot with
            }
        }
        for (g, files) in members.iter().enumerate() {
            let parts: BTreeSet<usize> =
                files.iter().filter_map(|f| bound.get(f)).flatten().copied().collect();
            if !parts.is_empty() {
                groups[g].parts = parts;
            }
            groups[g].unplaced &= groups[g].parts.is_empty();
        }
        let plan = plan_textures(&game, &groups, &present);
        let mut files = BTreeMap::new();
        for (key, g) in &plan.slots {
            let best = members[*g].iter().min_by_key(|p| {
                let pr = files_seen[*p];
                let lists_part =
                    pr.comp_indices.as_ref().map(|l| l.contains(&(key.0 as i32))).unwrap_or(true);
                (
                    !lists_part,
                    !active.contains(*p),
                    !pr.is_author_modified,
                    std::cmp::Reverse(pr.width as u64 * pr.height as u64),
                    (*p).clone(),
                )
            });
            let Some(file) = best else { continue };
            let how = match plan.identity.get(g) {
                Some(same) => format!("= {}", game.textures[same[0]].name),
                None => "edited, by elimination".to_string(),
            };
            crate::diag::info(
                "WWMI_MOD",
                &format!(
                    "part {} {}: {} ({how})",
                    key.0,
                    key.1,
                    file.file_name().and_then(|s| s.to_str()).unwrap_or("")
                ),
            );
            files.insert(key.clone(), file.clone());
        }
        Self { game, plan, group_of, files }
    }

    /// Slot of a texture on a part, see [`TexturePlan::known_role`].
    fn role_of(&self, file: &Path, part: usize) -> Option<Option<&str>> {
        let canon = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        let g = *self.group_of.get(&canon)?;
        let planned = self.plan.slots.iter().find(|((p, _), t)| *p == part && **t == g);
        if let Some(((_, role), _)) = planned {
            return Some(Some(role));
        }
        self.plan.known_role(&self.game, part, g)
    }

    fn files_for(&self, part: usize) -> impl Iterator<Item = (&str, &PathBuf)> {
        self.files
            .iter()
            .filter(move |((p, _), _)| *p == part)
            .map(|((_, role), f)| (role.as_str(), f))
    }
}

const PART_KIND_NAMES: [&str; 11] =
    ["bangs", "hair", "face", "eye", "up", "down", "cloth", "alpha", "fur", "star", "hidden"];

pub struct TempDirGuard(Option<PathBuf>);

/// Last import of a WWMI appearance: enough to reopen clothing toggles without picking the file again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WwmiImportMeta {
    pub char_id: String,
    pub source: String,
    #[serde(default)]
    pub vars: HashMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_character: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

pub fn wwmi_import_meta_path(skeleton_dir: &Path, char_id: &str) -> PathBuf {
    skeleton_dir.join(format!("{char_id}.wwmi_import.json"))
}

pub fn write_wwmi_import_meta(skeleton_dir: &Path, meta: &WwmiImportMeta) -> Result<()> {
    crate::bake::write_atomic(
        &wwmi_import_meta_path(skeleton_dir, &meta.char_id),
        serde_json::to_string_pretty(meta)?.as_bytes(),
    )
}

pub fn read_wwmi_import_meta(skeleton_dir: &Path, char_id: &str) -> Option<WwmiImportMeta> {
    let path = wwmi_import_meta_path(skeleton_dir, char_id);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Older imports stored the source on the bone map. Prefer the sidecar, then that leftover.
pub fn load_wwmi_import_meta(
    skeleton_dir: &Path,
    char_id: &str,
    bone_map: Option<&Path>,
) -> Result<WwmiImportMeta> {
    if let Some(meta) = read_wwmi_import_meta(skeleton_dir, char_id) {
        if !meta.source.trim().is_empty() {
            return Ok(meta);
        }
    }
    if let Some(map_path) = bone_map {
        if let Ok(raw) = fs::read_to_string(map_path) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                let source = val
                    .get("source_wwmi_mod")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !source.is_empty() {
                    let vars = val
                        .get("var_overrides")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    let meta = WwmiImportMeta {
                        char_id: char_id.to_string(),
                        source,
                        vars,
                        base_character: val
                            .get("base_character")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                        host: val.get("host").and_then(|v| v.as_str()).map(|s| s.to_string()),
                        name: val
                            .get("display_name")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    };
                    let _ = write_wwmi_import_meta(skeleton_dir, &meta);
                    return Ok(meta);
                }
            }
        }
    }
    bail!(
        "這位外觀角色沒有保存匯入來源，無法直接調整服裝開關。請重新匯入一次該 Mod。"
    );
}

pub fn require_wwmi_source(source: &str) -> Result<PathBuf> {
    let path = PathBuf::from(source);
    if path.is_file() || path.is_dir() {
        return Ok(path);
    }
    bail!(
        "找不到原本的外觀 Mod 檔案：{source}\n請把壓縮檔或資料夾放回原處，或重新匯入一次。"
    );
}

pub fn mod_options_from_source(mod_source: &Path) -> Result<ModOptions> {
    let (root, _guard) = open_mod(mod_source)?;
    mod_options(&root)
}

/// Folder with the files of a mod. Archives are unpacked to a temporary place, which disappears
/// with the guard; the folder there has the name of the archive.
pub fn open_mod(mod_source: &Path) -> Result<(PathBuf, TempDirGuard)> {
    if mod_source.is_dir() {
        return Ok((mod_source.to_path_buf(), TempDirGuard(None)));
    }
    if !is_archive(mod_source) {
        bail!("找不到 WWMI 外觀資料夾或壓縮包：{}", mod_source.display());
    }
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "wwai_mod_{}_{}",
        std::process::id(),
        COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    if tmp.exists() {
        let _ = fs::remove_dir_all(&tmp);
    }
    let guard = TempDirGuard(Some(tmp.clone()));
    let stem = mod_source.file_stem().and_then(|s| s.to_str()).unwrap_or("").trim_end_matches(['.', ' ']);
    let root = tmp.join(if stem.is_empty() { "mod" } else { stem });
    fs::create_dir_all(&root)?;
    extract(mod_source, &root)?;
    Ok((root, guard))
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.0 {
            let _ = fs::remove_dir_all(p);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn import_wwmi_mod(
    mod_source: &Path,
    base_char_id_in: Option<&str>,
    skeleton_dir: &Path,
    char_id_in: Option<&str>,
    display_name_in: Option<&str>,
    host_id_in: Option<&str>,
    pak: Option<&PakSource>,
    var_overrides: Option<&HashMap<String, f64>>,
    progress: &dyn Fn(&str),
) -> Result<BundleSummary> {
    let chars_path = skeleton_dir.join("characters.json");
    if !chars_path.is_file() {
        bail!("找不到 characters.json：{}", chars_path.display());
    }
    let read_chars = || -> Result<CharactersFile> {
        Ok(serde_json::from_str(&fs::read_to_string(&chars_path)?)?)
    };
    let mut chars_data = read_chars()?;

    if is_archive(mod_source) {
        let name = mod_source.file_name().and_then(|s| s.to_str()).unwrap_or("mod");
        progress(&format!("解壓縮外部 WWMI 外觀壓縮包：{name}…"));
    }
    let (mod_root, _tmp_guard) = open_mod(mod_source)?;

    // The .ini records where each part of the original model starts and how many bones it has,
    // which tells the characters apart reliably. Names in the mod are only the second choice.
    let (_, ini_files) = select_active_mod_root_and_inis(&mod_root);
    if ini_files.is_empty() {
        bail!("這個資料夾裡沒有 Mod 設定檔（.ini），可能只是替換貼圖用的附加包。請選擇主要的外觀 Mod；附加包要先照作者的說明放進主要 Mod 裡。");
    }
    let ini_texts: Vec<String> = ini_files
        .iter()
        .filter_map(|p| fs::read(p).ok())
        .map(|raw| String::from_utf8_lossy(&raw).into_owned())
        .collect();
    let mut mod_parts = read_mod_components(ini_texts.iter().map(String::as_str));
    let mut store = match pak.map(|src| src.open(skeleton_dir, true, progress)) {
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => {
            crate::diag::warn("WWMI_MOD", &format!("game files not available: {e:#}"));
            None
        }
        None => None,
    };
    let found = store.as_mut().and_then(|s| {
        progress("正在比對遊戲模型，辨認這個外觀屬於哪位角色…");
        find_base_in_game(s, &mod_parts)
    });
    // From here on parts are numbered and placed as in the current game model.
    let mut moved: HashMap<i64, i64> = HashMap::new();
    let mut left_out: Vec<usize> = Vec::new();
    let mut part_alignment: Option<Vec<Option<usize>>> = None;
    if let Some((_, mesh)) = &found {
        let (to, _) = align_parts(&mod_parts, mesh);
        for (c, k) in mod_parts.iter().zip(&to) {
            if let Some(k) = k {
                moved.insert(c.first_index as i64, mesh[*k].0 as i64);
            }
        }
        if to.iter().all(Option::is_some) {
            left_out = (0..mesh.len()).filter(|k| !to.contains(&Some(*k))).map(|k| mesh[k].0).collect();
        }
        part_alignment = Some(to);
        mod_parts = mesh
            .iter()
            .map(|&(first_index, index_count, bones)| ModComponent { first_index, index_count, vg_count: Some(bones) })
            .collect();
    }
    let original = found.map(|(cand, _)| cand);
    let chosen = base_char_id_in.map(str::trim).filter(|s| !s.is_empty());
    let base_char_id = if let (Some(cand), Some(store)) = (&original, store.as_mut()) {
        progress(&format!("辨認結果：這個外觀屬於「{}」", cand.name));
        let usable = chars_data.characters.iter().any(|c| {
            c.id == cand.char_id
                && fs::read_to_string(skeleton_dir.join(&c.bone_map))
                    .map(|t| t.contains("ue4_bone_map"))
                    .unwrap_or(false)
        });
        if !usable {
            progress(&format!("先從遊戲讀入「{}」作為基底…", cand.name));
            import_character_from_store(
                store,
                &cand.vfs_path,
                &cand.char_id,
                &cand.name,
                skeleton_dir,
                host_id_in.filter(|s| !s.trim().is_empty()).unwrap_or("yangyang"),
                progress,
            )?;
            chars_data = read_chars()?;
        }
        cand.char_id.clone()
    } else if let Some(s) = chosen {
        s.to_string()
    } else {
        guess_base_character(mod_source, &chars_data.characters).context(
            "無法辨認這個外觀 Mod 屬於哪位角色。\n請先用「從遊戲直讀角色」匯入那位角色，再於「基底骨架」選擇它。",
        )?
    };
    crate::diag::info(
        "WWMI_MOD",
        &format!(
            "base={base_char_id} chosen={} recognised={} parts={}",
            chosen.unwrap_or("auto"),
            original.is_some(),
            mod_parts.len()
        ),
    );
    let base_entry = chars_data
        .characters
        .iter()
        .find(|c| c.id == base_char_id)
        .with_context(|| format!("找不到基底角色：{base_char_id}"))?
        .clone();
    let base_bmap_path = skeleton_dir.join(&base_entry.bone_map);
    let base_bone_map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&base_bmap_path)?)?;
    let mut bones: Vec<BoneJson> = serde_json::from_value(
        base_bone_map
            .get("bones")
            .cloned()
            .context("基底角色 bone_map 缺少 bones")?,
    )?;
    let parents: Vec<i32> = bones.iter().map(|b| b.parent).collect();

    let mod_label = mod_source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("skin");
    let re_clean_name = Regex::new(r"（生成用）|（男・生成用）").unwrap();
    let base_clean_name = re_clean_name
        .replace_all(&base_entry.name, "")
        .trim()
        .to_string();
    let char_id = match char_id_in.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => {
            let base_slug = base_char_id
                .strip_suffix("_fmodel")
                .unwrap_or(&base_char_id);
            format!("{base_slug}_mod_{}", slugify(mod_label))
        }
    };
    let display_name = match display_name_in.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => format!("{base_clean_name} [外觀: {mod_label}]"),
    };
    let host_id = host_id_in
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("yangyang");

    progress(&format!("解析 WWMI 外觀設定與網格緩衝區：{mod_label}…"));
    let mut parsed = parse_wwmi_mod_folder(&mod_root, var_overrides)?;
    for first in parsed
        .draws
        .iter_mut()
        .map(|d| &mut d.match_first_index)
        .chain(parsed.vg_merges.iter_mut().map(|m| &mut m.match_first_index))
    {
        if let Some(now) = moved.get(first) {
            *first = *now;
        }
    }
    let parsed = parsed;
    let char_scale: f64 = parsed
        .draws
        .iter()
        .filter(|d| d.index_count > 0 && (0.1..=5.0).contains(&d.custom_mesh_scale))
        .max_by_key(|d| d.index_count)
        .map(|d| d.custom_mesh_scale)
        .unwrap_or(1.0);
    let prev_bmap_path = skeleton_dir.join(format!("{char_id}_bone_map.json"));
    let old_mesh_scale: f64 = fs::read_to_string(&prev_bmap_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("mesh_scale").and_then(|x| x.as_f64()))
        .filter(|&s| (0.1..=5.0).contains(&s))
        .unwrap_or(1.0);
    if (char_scale - 1.0).abs() > 1e-4 {
        for b in &mut bones {
            for row in &mut b.bind_matrix_cm {
                row[3] *= char_scale;
            }
        }
    }
    let bufs = &parsed.buffers;
    let (vg_to_skel, mut matched_pak_secs) = build_vg_to_skeleton_map(
        &base_char_id,
        &base_bone_map,
        &bones,
        &parsed.vg_merges,
        store.as_mut(),
    );

    // Position
    let pos_raw = fs::read(&bufs["position"].abs_path)?;
    let total_verts = pos_raw.len() / 12;
    let mut positions = Vec::with_capacity(total_verts);
    for v in 0..total_verts {
        let o = v * 12;
        positions.push([
            f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()),
            f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()),
            f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()),
        ]);
    }

    // Vector (8 bytes/vtx)
    let mut vectors = vec![[127u8, 0, 0, 0, 0, 0, 127, 127]; total_verts];
    if let Some(vinfo) = bufs.get("vector") {
        let vraw = fs::read(&vinfo.abs_path)?;
        let cnt = (vraw.len() / 8).min(total_verts);
        for v in 0..cnt {
            vectors[v].copy_from_slice(&vraw[v * 8..v * 8 + 8]);
        }
    }

    // Texcoord (padded to stride=16, 4x f16 pairs = 8 u16s per vertex)
    let mut texcoords = vec![0u8; total_verts * 16];
    if let Some(uv_info) = bufs.get("texcoord") {
        let uv_raw = fs::read(&uv_info.abs_path)?;
        let uv_stride = if uv_info.stride > 0 {
            uv_info.stride
        } else {
            uv_raw.len() / total_verts.max(1)
        };
        let n_uv = (uv_stride / 4).clamp(1, 4);
        for v in 0..total_verts {
            let v_off = v * uv_stride;
            if v_off + 4 > uv_raw.len() {
                break;
            }
            for uvi in 0..4 {
                let src_off = if uvi < n_uv && v_off + uvi * 4 + 4 <= uv_raw.len() {
                    v_off + uvi * 4
                } else {
                    v_off
                };
                texcoords[v * 16 + uvi * 4..v * 16 + uvi * 4 + 4]
                    .copy_from_slice(&uv_raw[src_off..src_off + 4]);
            }
        }
    }

    // Color (4 bytes/vtx)
    let mut colors = vec![255u8; total_verts * 4];
    if let Some(cinfo) = bufs.get("color") {
        let craw = fs::read(&cinfo.abs_path)?;
        let cnt = (craw.len() / 4).min(total_verts);
        colors[..cnt * 4].copy_from_slice(&craw[..cnt * 4]);
    }

    // Index
    let idx_info = &bufs["index"];
    let idx_raw = fs::read(&idx_info.abs_path)?;
    let idx_fmt = idx_info.format.to_ascii_uppercase();
    let is_u16_ib = idx_fmt.contains("R16_UINT") || matches!(idx_info.stride, 2 | 6);
    let indices_all: Vec<u32> = if is_u16_ib {
        idx_raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes(c.try_into().unwrap()) as u32)
            .collect()
    } else {
        idx_raw
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    };

    // Blend
    let blend_info = &bufs["blend"];
    let blend_raw = fs::read(&blend_info.abs_path)?;
    let blend_stride = if blend_info.stride > 0 {
        blend_info.stride
    } else {
        blend_raw.len() / total_verts.max(1)
    };
    let n_inf = if blend_stride >= 16 { 8usize } else { 4usize };
    let mut blend_j: Vec<Vec<usize>> = Vec::with_capacity(total_verts);
    let mut blend_w: Vec<Vec<f32>> = Vec::with_capacity(total_verts);
    for v in 0..total_verts {
        let o = v * blend_stride;
        if o + n_inf * 2 <= blend_raw.len() {
            let jv = (0..n_inf).map(|k| blend_raw[o + k] as usize).collect();
            let wv = (0..n_inf)
                .map(|k| blend_raw[o + n_inf + k] as f32)
                .collect();
            blend_j.push(jv);
            blend_w.push(wv);
        } else {
            blend_j.push(vec![0; n_inf]);
            blend_w.push(vec![0.0; n_inf]);
        }
    }

    let full_vg: Option<(Vec<usize>, usize)> = bufs.get("vertex_vg").map(|vg_info| {
        let raw = fs::read(&vg_info.abs_path).unwrap_or_default();
        let per_v = ((raw.len() / 2) / total_verts.max(1)).max(1);
        let vals: Vec<usize> = raw
            .chunks_exact(2)
            .take(total_verts * per_v)
            .map(|c| u16::from_le_bytes(c.try_into().unwrap()) as usize)
            .collect();
        (vals, per_v)
    });

    let fwd_map: Option<Vec<usize>> = bufs.get("forward_map").map(|finfo| {
        let raw = fs::read(&finfo.abs_path).unwrap_or_default();
        raw.chunks_exact(2)
            .map(|c| u16::from_le_bytes(c.try_into().unwrap()) as usize)
            .collect()
    });

    let mut max_vg_id = vg_to_skel.keys().copied().max().unwrap_or(0);
    if let Some((ref vals, _)) = full_vg {
        if let Some(&m) = vals.iter().max() {
            max_vg_id = max_vg_id.max(m);
        }
    }
    if let Some(ref fm) = fwd_map {
        if let Some(&m) = fm.iter().max() {
            max_vg_id = max_vg_id.max(m);
        }
    }
    for jrow in &blend_j {
        for &j in jrow {
            max_vg_id = max_vg_id.max(j);
        }
    }

    let mut vg_lut = vec![0usize; max_vg_id + 1];
    for (&k_vg, &v_sk) in &vg_to_skel {
        if k_vg <= max_vg_id {
            vg_lut[k_vg] = v_sk;
        }
    }

    // Prepare base sections lookup & textures dir
    let base_mesh_tex_dir = skeleton_dir
        .join("meshes")
        .join(&base_char_id)
        .join("Textures");
    let raw_base_secs = base_bone_map
        .get("sections")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let base_secs: Vec<serde_json::Value> = if !matched_pak_secs.is_empty() {
        for ps in &mut matched_pak_secs {
            let p_kind = ps.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(src) = raw_base_secs.iter().find(|bs| {
                let bk = bs.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let bm = bs.get("material").and_then(|v| v.as_str()).unwrap_or("");
                bk == p_kind || (!bk.is_empty() && bk == p_kind) || classify_primitive(bm, 0) == p_kind
            }) {
                if let Some(tex) = src.get("textures") {
                    ps["textures"] = tex.clone();
                }
            }
        }
        matched_pak_secs
    } else {
        raw_base_secs
    };
    let mut base_sec_by_mfi: HashMap<i64, serde_json::Value> = HashMap::new();
    let mut base_sec_by_comp: HashMap<i32, serde_json::Value> = HashMap::new();
    for (bi, bs) in base_secs.iter().enumerate() {
        let key = bs
            .get("ue4_base_index")
            .or_else(|| bs.get("first_index"))
            .and_then(|v| v.as_i64())
            .unwrap_or(-1);
        if key >= 0 {
            base_sec_by_mfi.insert(key, bs.clone());
        }
        let sec_num = bs
            .get("section")
            .and_then(|v| v.as_i64())
            .map(|v| v as i32)
            .unwrap_or(bi as i32);
        base_sec_by_comp.insert(sec_num, bs.clone());
    }

    let tex_dir = skeleton_dir.join("meshes").join(&char_id).join("Textures");
    fs::create_dir_all(&tex_dir)?;
    if char_id != base_char_id {
        if let Some(m_dir) = tex_dir.parent() {
            let _ = fs::remove_file(m_dir.join("MorphIndices.buf"));
            let _ = fs::remove_file(m_dir.join("MorphDeltas.buf"));
        }
        // Pictures of an earlier import under the same name must not mix with the new ones.
        for p in fs::read_dir(&tex_dir)?.flatten().map(|e| e.path()) {
            let is_tex = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    e.eq_ignore_ascii_case("dds")
                        || e.eq_ignore_ascii_case("jpg")
                        || e.eq_ignore_ascii_case("jpeg")
                        || e.eq_ignore_ascii_case("png")
                });
            if is_tex {
                let _ = fs::remove_file(p);
            }
        }
    }
    let copied_dds: std::cell::RefCell<HashMap<PathBuf, String>> =
        std::cell::RefCell::new(HashMap::new());
    let mut decoded_rgba_cache: HashMap<PathBuf, Option<(u32, u32, Vec<u8>)>> = HashMap::new();
    let mut shared_skin_dds = String::new();

    let stage_dds = |src_dds: &Path| -> Result<String> {
        let res = fs::canonicalize(src_dds).unwrap_or_else(|_| src_dds.to_path_buf());
        if let Some(existing) = copied_dds.borrow().get(&res) {
            return Ok(existing.clone());
        }
        let is_png = res
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let orig_name = if is_png {
            format!(
                "{}.dds",
                res.file_stem().and_then(|s| s.to_str()).unwrap_or("tex")
            )
        } else {
            res.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("tex.dds")
                .to_string()
        };
        let mut dst_name = orig_name.clone();
        let dst_cand = tex_dir.join(&dst_name);
        if dst_cand.exists() {
            let dst_res = fs::canonicalize(&dst_cand).unwrap_or(dst_cand);
            if dst_res != res {
                dst_name = format!("{}_{orig_name}", copied_dds.borrow().len());
            }
        }
        if is_png {
            let stem_low = res
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_normal = stem_low.contains("normal") || stem_low.contains("_n");
            let is_srgb = !is_normal
                && !(stem_low.contains("unorm") && !stem_low.contains("srgb"))
                && !stem_low.contains("_hm")
                && !stem_low.contains("_ftm")
                && !stem_low.contains("_id");
            crate::fmodel_char::png_to_dds(
                &res,
                &tex_dir.join(&dst_name),
                is_srgb,
                false,
                is_normal,
                0,
            )?;
        } else {
            fs::copy(&res, tex_dir.join(&dst_name))?;
        }
        copied_dds.borrow_mut().insert(res, dst_name.clone());
        Ok(dst_name)
    };

    progress("正在分析外觀 Mod 的貼圖…");
    let mut to_probe: BTreeSet<PathBuf> = all_dds_files(&mod_root).into_iter().collect();
    to_probe.extend(parsed.all_dds.iter().cloned());
    to_probe.extend(parsed.draws.iter().flat_map(|d| d.textures.values()).map(|r| r.abs_path.clone()));
    to_probe.extend(parsed.hash_files.values().cloned());
    let to_probe: Vec<PathBuf> = to_probe.into_iter().collect();
    // 4K textures need about 100 MB each while decoding, so only a few at a time.
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build()?;
    let mut probes: HashMap<PathBuf, DdsProbe> = pool.install(|| {
        to_probe
            .par_iter()
            .filter_map(|p| probe_dds(p).map(|pr| (p.clone(), pr)))
            .collect()
    });
    if let Some(ref to) = part_alignment {
        let shifted = to.iter().enumerate().any(|(i, m)| *m != Some(i));
        if shifted {
            for pr in probes.values_mut() {
                if let Some(ref list) = pr.comp_indices {
                    let mapped: Vec<i32> = list
                        .iter()
                        .filter_map(|&c| {
                            (c >= 0)
                                .then(|| to.get(c as usize).copied().flatten())
                                .flatten()
                                .map(|k| k as i32)
                        })
                        .collect();
                    pr.comp_indices = if mapped.is_empty() {
                        None
                    } else {
                        Some(mapped)
                    };
                }
            }
        }
    }

    // With the original model at hand, look the textures up instead of guessing.
    let re_comp = Regex::new(r"(?i)component[\s_\-]*(\d+)").unwrap();
    let part_of_draw = |d: &WwmiDrawCall| -> Option<usize> {
        mod_parts
            .iter()
            .position(|c| c.first_index as i64 == d.match_first_index)
            .or_else(|| {
                let caps = re_comp
                    .captures(&d.section_name)
                    .or_else(|| re_comp.captures(&d.mesh_label))?;
                let raw: usize = caps[1].parse().ok()?;
                match &part_alignment {
                    Some(to) => to.get(raw).copied().flatten(),
                    None => Some(raw),
                }
            })
    };
    let lookup: Option<TextureLookup> = match (&original, store.as_mut()) {
        (Some(cand), Some(store)) => match GameTextures::load(store, &cand.vfs_path, progress) {
            Ok(game) => Some(TextureLookup::new(game, &probes, &parsed, &mod_parts, &part_of_draw)),
            Err(e) => {
                crate::diag::warn("WWMI_MOD", &format!("original materials not readable: {e:#}"));
                None
            }
        },
        _ => None,
    };

    // Build reference dhash anchors from base character textures for exact unedited DDS matching
    let mut ref_dhashes: Vec<(i32, String, u64)> = Vec::new();
    let mut base_dhash_cache: HashMap<PathBuf, Option<u64>> = HashMap::new();
    if base_mesh_tex_dir.is_dir() {
        for (bi, bs) in base_secs.iter().enumerate() {
            let sec_num = bs
                .get("section")
                .and_then(|v| v.as_i64())
                .map(|v| v as i32)
                .unwrap_or(bi as i32);
            if let Some(tmap) = bs.get("textures").and_then(|v| v.as_object()) {
                for (b_role, b_val) in tmap {
                    if let Some(b_fname) = b_val.as_str() {
                        let cand = base_mesh_tex_dir.join(b_fname);
                        if cand.is_file() {
                            let dh = *base_dhash_cache.entry(cand.clone()).or_insert_with(|| {
                                decode_dds_rgba8(&cand)
                                    .and_then(|dec| compute_rgba_dhash(&dec.rgba, dec.width, dec.height))
                            });
                            if let Some(h) = dh {
                                ref_dhashes.push((sec_num, b_role.clone(), h));
                            }
                        }
                    }
                }
            }
        }
    }

    let is_standard_pst3_draw = |d: &WwmiDrawCall| -> bool {
        let Some(t3) = d.textures.get("ps-t3") else {
            return false;
        };
        let t2_is_srgb = d
            .textures
            .get("ps-t2")
            .and_then(|r| probes.get(&r.abs_path))
            .is_some_and(|p| p.is_srgb);
        let t3_is_noncolor = probes
            .get(&t3.abs_path)
            .is_some_and(|p| !p.is_srgb && (p.dxgi == 61 || p.dxgi == 80 || p.is_rg_normal));
        !t2_is_srgb && !t3_is_noncolor
    };

    let mut explicit_dds_role: HashMap<PathBuf, &'static str> = HashMap::new();
    for d in &parsed.draws {
        if is_standard_pst3_draw(d) {
            for (slot_k, rinfo) in &d.textures {
                let erole = match slot_k.to_ascii_lowercase().as_str() {
                    "ps-t0" => Some("normal"),
                    "ps-t1" => Some("type_mask"),
                    "ps-t2" => Some("region_id"),
                    "ps-t3" => Some("diffuse"),
                    _ => None,
                };
                if let Some(r) = erole {
                    explicit_dds_role.insert(
                        fs::canonicalize(&rinfo.abs_path).unwrap_or_else(|_| rinfo.abs_path.clone()),
                        r,
                    );
                }
            }
        }
    }

    let mut exact_ref_owner: HashMap<PathBuf, Vec<(i32, String)>> = HashMap::new();
    for (p_dds, pr) in &probes {
        if pr.is_author_modified {
            continue;
        }
        let Some(dh) = pr.dhash else { continue };
        let mut owners = Vec::new();
        for (r_sec, r_role, r_dh) in &ref_dhashes {
            if (dh ^ *r_dh).count_ones() <= 6 {
                owners.push((*r_sec, r_role.clone()));
            }
        }
        if !owners.is_empty() {
            exact_ref_owner.insert(p_dds.clone(), owners);
        }
    }

    for dds_cand in &parsed.all_dds {
        let stem = dds_cand.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if lookup.is_none() && classify_dds_probe(probes.get(dds_cand), stem, "cloth", "") == "skin" {
            shared_skin_dds = stage_dds(dds_cand)?;
            break;
        }
    }
    if shared_skin_dds.is_empty() {
        if let Some(base_skin_name) = base_bone_map
            .get("shared_skin_dds")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            let base_skin = base_mesh_tex_dir.join(base_skin_name);
            if base_skin.is_file() {
                shared_skin_dds = stage_dds(&base_skin)?;
            }
        }
    }

    let mut pos_bytes = Vec::new();
    let mut vec_bytes = Vec::new();
    let mut uv_bytes = Vec::new();
    let mut col_bytes = Vec::new();
    let mut b8_bytes = Vec::new();
    let mut b16_bytes = Vec::new();
    let mut idx_bytes = Vec::new();

    struct OwnedCloud {
        kind: &'static str,
        pos_cm: Vec<[f32; 3]>,
        joints4: Vec<[i32; 4]>,
        weights4: Vec<[f32; 4]>,
    }
    let mut owned_clouds = Vec::new();
    let mut sections_meta = Vec::new();
    let mut vertex_offset = 0u32;
    let mut index_offset = 0usize;


    for (di, d) in parsed.draws.iter().enumerate() {
        let (fidx, icnt, bvert) = (d.first_index, d.index_count, d.base_vertex);
        if fidx + icnt > indices_all.len() || icnt == 0 {
            continue;
        }
        let raw_slice: Vec<usize> = indices_all[fidx..fidx + icnt]
            .iter()
            .map(|&ix| (ix as usize) + bvert)
            .collect();
        if raw_slice.is_empty() {
            continue;
        }
        let v_min = *raw_slice.iter().min().unwrap();
        let v_max = *raw_slice.iter().max().unwrap();
        if v_max >= total_verts {
            continue;
        }
        let nv = v_max - v_min + 1;

        for &rv in &raw_slice {
            let local_i = ((rv - v_min) as u32) + vertex_offset;
            idx_bytes.extend_from_slice(&local_i.to_le_bytes());
        }

        let scale = if d.custom_mesh_scale.abs() > 1e-9 {
            d.custom_mesh_scale as f32
        } else {
            1.0
        };
        let mut pos_cm = Vec::with_capacity(nv);
        for v in v_min..=v_max {
            let p = [
                positions[v][0] * scale,
                positions[v][1] * scale,
                positions[v][2] * scale,
            ];
            pos_cm.push(p);
            pos_bytes.extend_from_slice(&p[0].to_le_bytes());
            pos_bytes.extend_from_slice(&p[1].to_le_bytes());
            pos_bytes.extend_from_slice(&p[2].to_le_bytes());
            vec_bytes.extend_from_slice(&vectors[v]);
            uv_bytes.extend_from_slice(&texcoords[v * 16..v * 16 + 16]);
            col_bytes.extend_from_slice(&colors[v * 4..v * 4 + 4]);
        }

        let label_comp = re_comp
            .captures(&d.mesh_label)
            .or_else(|| re_comp.captures(&d.section_name))
            .and_then(|caps| caps[1].parse::<i32>().ok());
        let mut base_sec = base_sec_by_mfi.get(&d.match_first_index).cloned();
        let part = part_of_draw(d);
        if original.is_some() {
            // The original model decides; labels such as "dress" or "hand" are the author's.
            base_sec = part.and_then(|p| base_secs.get(p)).cloned();
        }
        if base_sec.is_none() {
            if let Some(ci) = label_comp {
                base_sec = base_sec_by_comp.get(&ci).cloned();
            }
        }
        if base_sec.is_none() && d.match_first_index < 0 {
            base_sec = base_secs.get(di).cloned();
        }

        // WWMI mods exported without `SkeletonMerger` (`parsed.vg_merges.is_empty()`) index each
        // component's UE4 Section `BoneMap` (`0..ubm.len()-1`) directly in `Blend.buf` rather than
        // global skeleton indices `0..bones.len()-1`.
        let sec_local_bmap: Option<Vec<usize>> = if parsed.vg_merges.is_empty()
            && full_vg.is_none()
            && d.blend_remap_id.is_none()
        {
            base_sec.as_ref().and_then(|bs| {
                let max_bone = bones.len().saturating_sub(1);
                let ubm: Vec<usize> = bs
                    .get("ue4_bone_map")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_u64().map(|n| (n as usize).min(max_bone)))
                            .collect()
                    })
                    .unwrap_or_default();
                if !ubm.is_empty() {
                    return Some(ubm);
                }
                let l2s = bs.get("local_to_skeleton").and_then(|v| v.as_object())?;
                if l2s.is_empty() {
                    return None;
                }
                let mx = l2s.keys().filter_map(|k| k.parse::<usize>().ok()).max().unwrap_or(0);
                Some(
                    (0..=mx)
                        .map(|i| {
                            (l2s.get(&i.to_string()).and_then(|v| v.as_u64()).unwrap_or(0) as usize)
                                .min(max_bone)
                        })
                        .collect(),
                )
            })
        } else {
            None
        };
        let use_sec_bmap = sec_local_bmap.as_ref().is_some_and(|ubm| {
            (v_min..=v_max).all(|v| {
                blend_j[v]
                    .iter()
                    .zip(&blend_w[v])
                    .all(|(&j, &w)| w <= 0.0 || j < ubm.len())
            })
        });

        // Resolve VG -> skeleton joints + weights
        let mut joints4 = Vec::with_capacity(nv);
        let mut weights4 = Vec::with_capacity(nv);
        for v in v_min..=v_max {
            let w_row = &blend_w[v];
            let (vg_ids, w_use): (Vec<usize>, Vec<f32>) = if let Some((ref vg_vals, per_v)) = full_vg
            {
                let w_cnt = per_v.min(w_row.len());
                (
                    vg_vals[v * per_v..v * per_v + w_cnt].to_vec(),
                    w_row[..w_cnt].to_vec(),
                )
            } else if let Some(ref fm) = fwd_map {
                if let Some(rid) = d.blend_remap_id {
                    if fm.len() >= (rid + 1) * 512 {
                        let rid_off = rid * 512;
                        let ids = blend_j[v]
                            .iter()
                            .map(|&j| fm[rid_off + j.min(511)])
                            .collect();
                        (ids, w_row.clone())
                    } else {
                        (blend_j[v].clone(), w_row.clone())
                    }
                } else {
                    (blend_j[v].clone(), w_row.clone())
                }
            } else {
                (blend_j[v].clone(), w_row.clone())
            };

            let mut pairs: Vec<(i32, f32)> = vg_ids
                .iter()
                .enumerate()
                .map(|(k, &vg)| {
                    let sk_j = if use_sec_bmap {
                        let ubm = sec_local_bmap.as_ref().unwrap();
                        if w_use[k] > 0.0 && vg < ubm.len() {
                            ubm[vg] as i32
                        } else {
                            ubm.first().copied().unwrap_or(0) as i32
                        }
                    } else {
                        vg_lut[vg.min(max_vg_id)] as i32
                    };
                    (sk_j, w_use[k])
                })
                .collect();
            if pairs.len() > 4 {
                pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            }
            while pairs.len() < 4 {
                pairs.push((0, 0.0));
            }
            joints4.push([pairs[0].0, pairs[1].0, pairs[2].0, pairs[3].0]);
            weights4.push([pairs[0].1, pairs[1].1, pairs[2].1, pairs[3].1]);
        }

        repair_imported_rig_weights(&pos_cm, &mut joints4, &mut weights4, &bones);

        let (loc_j, u8_w, local_to_skel) = compact_primitive_bones(&joints4, &weights4, &parents);
        for v in 0..nv {
            b8_bytes.extend_from_slice(&loc_j[v]);
            b8_bytes.extend_from_slice(&u8_w[v]);
            b16_bytes.extend_from_slice(&loc_j[v]);
            b16_bytes.extend_from_slice(&[0u8; 4]);
            b16_bytes.extend_from_slice(&u8_w[v]);
            b16_bytes.extend_from_slice(&[0u8; 4]);
        }

        let label = if !d.mesh_label.is_empty() {
            d.mesh_label.clone()
        } else if let Some(ref bs) = base_sec {
            bs.get("material")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Part{di}"))
        } else {
            format!("Part{di}")
        };
        let base_kind = base_sec
            .as_ref()
            .and_then(|bs| bs.get("kind").and_then(|v| v.as_str()))
            .unwrap_or("");
        let label_low = label.to_ascii_lowercase();
        let mut kind: &'static str = if original.is_none()
            && !d.mesh_label.is_empty()
            && !matches!(base_kind, "up" | "down" | "cloth" | "alpha" | "fur")
            && ["bang", "hair", "face", "eye", "alpha", "body", "cloth", "up", "down", "skirt"]
                .iter()
                .any(|k| label_low.contains(k))
        {
            classify_primitive(&label, 0)
        } else if let Some(ref bs) = base_sec {
            let base_mat = bs.get("material").and_then(|v| v.as_str()).unwrap_or("");
            if crate::fmodel_char::is_fur_shell_material(base_mat) {
                "fur"
            } else {
                match bs.get("kind").and_then(|v| v.as_str()).unwrap_or("") {
                    "bangs" => "bangs",
                    "hair" => "hair",
                    "face" => "face",
                    "eye" => "eye",
                    "up" => "up",
                    "down" => "down",
                    "cloth" => "cloth",
                    "alpha" => {
                        let bm = bs
                            .get("blend_mode")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0) as i32;
                        if bm == 1 && !base_mat.is_empty() {
                            // Re-check legacy `blend_mode == 1` (`BLEND_Masked` cutout) sections so
                            // opaque cutout body/cloth parts are not forced into translucent `alpha`.
                            classify_primitive(base_mat, 1)
                        } else {
                            "alpha"
                        }
                    }
                    "fur" => "fur",
                    "star" => "star",
                    "hidden" => "hidden",
                    _ => {
                        let src_name = if !d.mesh_label.is_empty() {
                            label.as_str()
                        } else if !base_mat.is_empty() {
                            base_mat
                        } else {
                            label.as_str()
                        };
                        classify_primitive(src_name, 0)
                    }
                }
            }
        } else {
            classify_primitive(&label, 0)
        };

        owned_clouds.push(OwnedCloud {
            kind,
            pos_cm,
            joints4,
            weights4,
        });
        let cloud_idx = owned_clouds.len() - 1;

        let mut comp_idx: i32 = base_sec
            .as_ref()
            .and_then(|bs| bs.get("section").and_then(|v| v.as_i64()))
            .map(|v| v as i32)
            .unwrap_or(-1);
        if let Some(ci) = label_comp {
            comp_idx = ci;
        }
        let this_comp = part.map(|p| p as i32).or((comp_idx >= 0).then_some(comp_idx));
        let comp_has_own_tex = this_comp.is_some_and(|tc| {
            parsed.all_dds.iter().any(|cand| {
                probes
                    .get(cand)
                    .and_then(|cp| cp.comp_indices.as_ref())
                    .is_some_and(|cl| cl.contains(&tc))
            })
        });

        // 4-tier texture assignment
        let mut role_dds: HashMap<String, String> = HashMap::new();
        // Of several textures bound to this piece, the one recognised for a slot goes first.
        if let Some((l, p)) = lookup.as_ref().zip(part) {
            let same = |a: &Path, b: &Path| fs::canonicalize(a).ok() == fs::canonicalize(b).ok();
            for (role, file) in l.files_for(p) {
                if d.textures.values().any(|r| same(&r.abs_path, file)) {
                    role_dds.insert(role.to_string(), stage_dds(file)?);
                }
            }
        }
        let has_pst3 = is_standard_pst3_draw(d);
        for (slot_k, rinfo) in &d.textures {
            // Shader add-ons such as RabbitFX pass their effect pictures in high slots.
            if is_effect_tex_binding(slot_k, &rinfo.name) {
                continue;
            }
            let pr_cur = probes.get(&rinfo.abs_path);
            let stray_other_comp = comp_has_own_tex
                && this_comp.is_some_and(|tc| {
                    pr_cur
                        .and_then(|p| p.comp_indices.as_ref())
                        .is_some_and(|list| !list.is_empty() && !list.contains(&tc))
                });
            if stray_other_comp {
                continue;
            }
            let known = lookup
                .as_ref()
                .zip(part)
                .and_then(|(l, p)| l.role_of(&rinfo.abs_path, p));
            let role = if let Some(known) = known {
                match known {
                    Some(r) => r,
                    None => continue, // an effect texture without a slot here
                }
            } else if has_pst3 {
                match slot_k.to_ascii_lowercase().as_str() {
                    "ps-t0" => {
                        if matches!(kind, "hair" | "bangs") {
                            "hair_mask"
                        } else {
                            "normal"
                        }
                    }
                    "ps-t1" => "type_mask",
                    "ps-t2" => "region_id",
                    "ps-t3" => "diffuse",
                    _ => {
                        let stem = rinfo.abs_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        let tag = format!("{} {stem}", rinfo.name);
                        classify_dds_probe(pr_cur, &tag, kind, slot_k)
                    }
                }
            } else {
                let stem = rinfo.abs_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let tag = format!("{} {stem}", rinfo.name);
                classify_dds_probe(pr_cur, &tag, kind, slot_k)
            };
            // The shadow picture of the face comes from the game unless the mod's is a copy of it.
            if role == "hair_mask" && known.is_none() && lookup.is_some() && matches!(kind, "face" | "eye") {
                continue;
            }
            if role != "shared" && !role_dds.contains_key(role) {
                role_dds.insert(role.to_string(), stage_dds(&rinfo.abs_path)?);
            }
        }

        let looked_up = lookup.as_ref().zip(part);
        if let Some((l, p)) = looked_up {
            for (role, file) in l.files_for(p) {
                if !role_dds.contains_key(role) {
                    role_dds.insert(role.to_string(), stage_dds(file)?);
                }
            }
        }
        if looked_up.is_none() && comp_idx >= 0 {
            let mut matched: Vec<(&PathBuf, &DdsProbe, &'static str)> = Vec::new();
            for p_dds in &parsed.all_dds {
                let Some(pr) = probes.get(p_dds) else { continue };
                let Some(ref list) = pr.comp_indices else { continue };
                if list.contains(&comp_idx) {
                    let stem = p_dds.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    let canon = fs::canonicalize(p_dds).unwrap_or_else(|_| p_dds.to_path_buf());
                    let role = explicit_dds_role
                        .get(&canon)
                        .copied()
                        .unwrap_or_else(|| classify_dds_probe(Some(pr), stem, kind, ""));
                    matched.push((p_dds, pr, role));
                }
            }

            let has_ge_1024_diffuse = matched
                .iter()
                .any(|(_, pr, role)| *role == "diffuse" && pr.width.max(pr.height) >= 1024);
            let has_sq_ge_1024_diffuse = matched.iter().any(|(_, pr, role)| {
                *role == "diffuse" && pr.width == pr.height && pr.width >= 1024
            });
            let has_sq_exclusive = matched.iter().any(|(_, pr, _)| {
                pr.comp_indices.as_ref().map(|l| l.len()).unwrap_or(99) == 1
                    && pr.width == pr.height
                    && pr.width >= 1024
            });
            // Non-square atlas dims only apply to body/outfit parts without exclusive square textures
            let comp_nonsq_dims: Option<(u32, u32)> =
                if matches!(kind, "hair" | "bangs" | "face" | "eye") || has_sq_exclusive {
                    None
                } else {
                    matched
                        .iter()
                        .find(|(_, pr, role)| {
                            matches!(*role, "normal" | "type_mask" | "region_id")
                                && pr.width != pr.height
                                && pr.width >= 1024
                        })
                        .map(|(_, pr, _)| (pr.width, pr.height))
                };

            for target_role in ["diffuse", "normal", "hair_mask", "type_mask", "region_id", "id_mask", "skin"] {
                if role_dds.contains_key(target_role) {
                    continue;
                }
                let mut role_cands: Vec<(u8, u8, u8, u8, u8, u8, u8, usize, std::cmp::Reverse<u64>, &PathBuf)> =
                    Vec::new();
                for &(p_dds, pr, role) in &matched {
                    if role != target_role {
                        continue;
                    }
                    let comp_len = pr.comp_indices.as_ref().map(|l| l.len()).unwrap_or(99);
                    let excl_rank = u8::from(comp_len != 1);
                    let owners = exact_ref_owner.get(p_dds);
                    let ref_hit_here = owners
                        .map(|v| v.iter().any(|(s, r)| *s == comp_idx && r == target_role))
                        .unwrap_or(false);
                    let has_exclusive_mod = matched.iter().any(|(_, opr, orole)| {
                        *orole == target_role
                            && opr.is_author_modified
                            && opr.width.max(opr.height) >= 1024
                            && opr.comp_indices.as_ref().map(|l| l.len()).unwrap_or(99) <= comp_len
                    });
                    let ref_rank = if ref_hit_here && !has_exclusive_mod { 0 } else { 1 };
                    let small_lut_rank = if target_role == "diffuse"
                        && has_ge_1024_diffuse
                        && pr.width.max(pr.height) <= 512
                    {
                        1
                    } else {
                        0
                    };
                    let stolen_rank = if owners.is_some() && !ref_hit_here { 1 } else { 0 };
                    let aspect_mismatch_rank = if target_role == "diffuse" {
                        if let Some((nw, nh)) = comp_nonsq_dims {
                            u8::from((pr.width, pr.height) != (nw, nh))
                        } else if pr.width != pr.height && has_sq_ge_1024_diffuse {
                            1
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    let canon = fs::canonicalize(p_dds).unwrap_or_else(|_| p_dds.to_path_buf());
                    let inactive_rank =
                        u8::from(!parsed.active_dds.is_empty() && !parsed.active_dds.contains(&canon));
                    let mod_rank = u8::from(!pr.is_author_modified);
                    let area = (pr.width as u64) * (pr.height as u64);
                    role_cands.push((
                        excl_rank,
                        ref_rank,
                        small_lut_rank,
                        stolen_rank,
                        aspect_mismatch_rank,
                        inactive_rank,
                        mod_rank,
                        comp_len,
                        std::cmp::Reverse(area),
                        p_dds,
                    ));
                }
                role_cands.sort();
                if let Some(&(_, _, _, _, _, _, _, _, _, best_dds)) = role_cands.first() {
                    role_dds.insert(target_role.to_string(), stage_dds(best_dds)?);
                }
            }
        }

        if looked_up.is_none() && !role_dds.contains_key("diffuse") {
            let kws: &[&str] = match kind {
                "bangs" => &["bang"],
                "hair" => &["hair"],
                "face" => &["face"],
                "eye" => &["eye"],
                "up" => &["up", "top", "shirt", "coat"],
                "down" => &["down", "skirt", "pants", "leg", "shoe"],
                "cloth" => &["body", "cloth", "dress", "suit"],
                _ => &[],
            };
            for p_dds in &parsed.all_dds {
                let stem = p_dds.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let low_stem = stem.to_ascii_lowercase();
                if kws.iter().any(|kw| low_stem.contains(kw)) {
                    let role = classify_dds_probe(probes.get(p_dds), stem, kind, "");
                    if !role_dds.contains_key(role) {
                        role_dds.insert(role.to_string(), stage_dds(p_dds)?);
                    }
                }
            }
        }

        if looked_up.is_none() && !role_dds.contains_key("diffuse") && parsed.draws.len() == 1 {
            for p_dds in &parsed.all_dds {
                let stem = p_dds.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let role = classify_dds_probe(probes.get(p_dds), stem, kind, "");
                if !role_dds.contains_key(role) {
                    role_dds.insert(role.to_string(), stage_dds(p_dds)?);
                }
            }
        }

        // Guard against variant diffuse swaps (e.g. `$bukkake` -> `Textures/Damaged/*.dds`) where
        // an older character base atlas was used without porting a localized accessory UV island
        // (such as `pantydown` landing on an un-erased green leaf while `Components-N` has white lace).
        if let (Some(tc), Some(cur_diff_name)) = (this_comp, role_dds.get("diffuse").cloned()) {
            let cur_src = copied_dds
                .borrow()
                .iter()
                .find_map(|(src, dst)| (dst == &cur_diff_name).then(|| src.clone()))
                .unwrap_or_else(|| tex_dir.join(&cur_diff_name));
            let cur_lists_comp = probes
                .get(&cur_src)
                .and_then(|p| p.comp_indices.as_ref())
                .is_some_and(|cl| cl.contains(&tc));
            if !cur_lists_comp {
                let canon_cand: Option<PathBuf> = parsed
                    .all_dds
                    .iter()
                    .filter(|cand| {
                        let c_res = fs::canonicalize(cand).unwrap_or_else(|_| (*cand).clone());
                        if c_res == cur_src {
                            return false;
                        }
                        let Some(pr) = probes.get(*cand) else {
                            return false;
                        };
                        let lists_tc = pr
                            .comp_indices
                            .as_ref()
                            .is_some_and(|cl| cl.contains(&tc));
                        if !lists_tc || pr.width.max(pr.height) < 1024 {
                            return false;
                        }
                        let stem = cand.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        let role = explicit_dds_role
                            .get(&c_res)
                            .copied()
                            .unwrap_or_else(|| classify_dds_probe(Some(pr), stem, kind, ""));
                        role == "diffuse"
                    })
                    .max_by_key(|cand| {
                        let pr = &probes[*cand];
                        let excl = usize::from(
                            pr.comp_indices.as_ref().map(|l| l.len()).unwrap_or(99) == 1,
                        );
                        (excl, pr.width as u64 * pr.height as u64)
                    })
                    .cloned();
                if let Some(canon_path) = canon_cand {
                    let canon_res =
                        fs::canonicalize(&canon_path).unwrap_or_else(|_| canon_path.clone());
                    let cur_dec = decoded_rgba_cache
                        .entry(cur_src.clone())
                        .or_insert_with(|| {
                            decode_dds_rgba8(&cur_src).map(|d| (d.width, d.height, d.rgba))
                        })
                        .clone();
                    let canon_dec = decoded_rgba_cache
                        .entry(canon_res.clone())
                        .or_insert_with(|| {
                            decode_dds_rgba8(&canon_res).map(|d| (d.width, d.height, d.rgba))
                        })
                        .clone();
                    if let (Some(c1), Some(c0)) = (cur_dec, canon_dec) {
                        if is_uv_island_unported_in_variant(&c1, &c0, &raw_slice, &texcoords) {
                            let fixed_diff = stage_dds(&canon_path)?;
                            let sync_ol = role_dds
                                .get("outline_diffuse")
                                .is_none_or(|od| od == &cur_diff_name);
                            role_dds.insert("diffuse".to_string(), fixed_diff.clone());
                            if sync_ol {
                                role_dds.insert("outline_diffuse".to_string(), fixed_diff);
                            }
                        }
                    }
                }
            }
        }

        // The outline takes its colour from the mod's own diffuse before falling back to base textures.
        if let Some(d_tex) = role_dds.get("diffuse").cloned() {
            role_dds.entry("outline_diffuse".to_string()).or_insert(d_tex);
        }

        if let Some(ref bs) = base_sec {
            if base_mesh_tex_dir.is_dir() {
                if let Some(tmap) = bs.get("textures").and_then(|v| v.as_object()) {
                    for (b_role, b_val) in tmap {
                        if let Some(b_fname) = b_val.as_str() {
                            let cand = base_mesh_tex_dir.join(b_fname);
                            if !role_dds.contains_key(b_role) && cand.is_file() {
                                role_dds.insert(b_role.clone(), stage_dds(&cand)?);
                            }
                        }
                    }
                }
            }
        }

        // Determine genuine translucency (`opacity`) from `[CustomShader*]` blend state or
        // UV-sampled coverage alpha. Native WuWa shading alpha (~102) is not coverage.
        let base_mat_low = base_sec
            .as_ref()
            .and_then(|bs| bs.get("material").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_ascii_lowercase();
        let base_bm = base_sec
            .as_ref()
            .and_then(|bs| bs.get("blend_mode").and_then(|v| v.as_i64()))
            .unwrap_or(0);
        let explicit_trans_label = label_low.contains("transparent")
            || label_low.contains("translucent")
            || label_low.contains("透明");
        let uv_med_alpha = if d.opacity.is_none() && (kind == "alpha" || explicit_trans_label) {
            role_dds
                .get("diffuse")
                .and_then(|dn| compute_uv_median_alpha(&tex_dir.join(dn), &raw_slice, &texcoords))
        } else {
            None
        };
        let mut section_opacity: Option<f32> = None;
        let mut opacity_from_blend = false;
        if let Some(op) = d.opacity {
            kind = "alpha";
            section_opacity = Some(op.clamp(0.12, 0.90));
            opacity_from_blend = true;
        } else if explicit_trans_label || kind == "alpha" {
            match uv_med_alpha {
                Some(a) if a >= 235 && !base_mat_low.contains("fx0") => {
                    // Solid accessory placed inside a translucent component.
                    kind = kind_without_trans_label(&label);
                }
                Some(a) if crate::fmodel_char::sampled_alpha_is_coverage(a) => {
                    kind = "alpha";
                    section_opacity = Some((a as f32 / 255.0).clamp(0.18, 0.85));
                }
                Some(a) if crate::fmodel_char::is_wuwa_native_shading_alpha(a)
                    && !base_mat_low.contains("fx0") =>
                {
                    kind = kind_without_trans_label(&label);
                }
                Some(a) if (12..235).contains(&a) => {
                    kind = "alpha";
                    section_opacity = Some((a as f32 / 255.0).clamp(0.18, 0.85));
                }
                _ => {
                    kind = "alpha";
                    section_opacity = Some(if base_mat_low.contains("fx0") {
                        0.58
                    } else {
                        0.42
                    });
                }
            }
        }
        owned_clouds[cloud_idx].kind = kind;

        // Where the original blends (or a mod author exported unnormalized `alpha = 255` on an
        // opaque body/cloth/hair texture), clamp `> 102` down to `102` so Wuthering Waves' G-Buffer
        // shaders do not blow out into fullbright emissive bloom while keeping `0..102` matte shading.
        let blends = base_bm >= 1 || kind == "alpha";
        if !matches!(kind, "face" | "eye") {
            if let Some(diff_name) = role_dds.get("diffuse").cloned() {
                let should_clamp = decode_dds_rgba8(&tex_dir.join(&diff_name))
                    .is_some_and(|dec| crate::fmodel_char::needs_wuwa_alpha_clamp(&dec.rgba, blends));
                if should_clamp {
                    let clamped = opaque_copy(&tex_dir, &diff_name)?;
                    let sync_outline = role_dds
                        .get("outline_diffuse")
                        .is_none_or(|od| od == &diff_name);
                    role_dds.insert("diffuse".to_string(), clamped.clone());
                    if sync_outline {
                        role_dds.insert("outline_diffuse".to_string(), clamped);
                    }
                }
            }
        }

        // The outline takes its colour from the same picture as the surface.
        if let Some(d_tex) = role_dds.get("diffuse").cloned() {
            role_dds.entry("outline_diffuse".to_string()).or_insert(d_tex);
        }
        if !shared_skin_dds.is_empty() && !role_dds.contains_key("skin") {
            role_dds.insert("skin".to_string(), shared_skin_dds.clone());
        }

        // Faces have either an _ID or an _FTM texture, both for the same slot of the material.
        if kind == "face" && !role_dds.contains_key("type_mask") {
            if let Some(id) = role_dds.get("id_mask").cloned() {
                role_dds.insert("type_mask".to_string(), id);
            }
        }

        let blend_mode = if section_opacity.is_some() {
            2
        } else if base_bm == 1 {
            1
        } else {
            0
        };
        sections_meta.push(SectionDef {
            section: sections_meta.len(),
            kind: kind.to_string(),
            auto_kind: None,
            material: label,
            blend_mode: Some(blend_mode),
            opacity: section_opacity,
            opacity_from_blend,
            first_index: index_offset,
            index_count: icnt,
            vertex_count: nv,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: local_to_skel,
            textures: role_dds,
        });
        vertex_offset += nv as u32;
        index_offset += icnt;
    }

    if sections_meta.is_empty() {
        bail!("外部 WWMI Mod 的繪製區段索引超出緩衝區範圍，無法轉換");
    }

    // In the game, parts the mod does not mention keep their original look.
    let own_mesh = skeleton_dir.join("meshes").join(&base_char_id);
    let original_secs: Vec<SectionDef> = base_bone_map
        .get("sections")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let kept: Vec<&SectionDef> = original_secs
        .iter()
        .filter(|s| s.ue4_base_index.is_some_and(|b| left_out.contains(&b)) && s.index_count > 0)
        .collect();
    if !kept.is_empty() && own_mesh.join("Index.buf").is_file() {
        let read = |n: &str| fs::read(own_mesh.join(n));
        let (pos, vec8, uv, col) = (read("Position.buf")?, read("Vector.buf")?, read("Texcoord.buf")?, read("Color.buf")?);
        let (b8, b16) = (read("Blend8.buf")?, read("Blend16.buf")?);
        let index: Vec<u32> =
            read("Index.buf")?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        for s in kept {
            let Some(tri) = index.get(s.first_index..s.first_index + s.index_count) else { continue };
            let (lo, hi) = (*tri.iter().min().unwrap() as usize, *tri.iter().max().unwrap() as usize + 1);
            if hi * 12 > pos.len() || hi * 16 > uv.len() || hi * 16 > b16.len() {
                continue;
            }
            for &i in tri {
                idx_bytes.extend_from_slice(&(i - lo as u32 + vertex_offset).to_le_bytes());
            }
            let k_scale = char_scale as f32;
            let f = |o: usize| f32::from_le_bytes([pos[o], pos[o + 1], pos[o + 2], pos[o + 3]]) * k_scale;
            let k_pos_cm: Vec<[f32; 3]> = (lo..hi)
                .map(|v| [f(v * 12), f(v * 12 + 4), f(v * 12 + 8)])
                .collect();
            for p in &k_pos_cm {
                pos_bytes.extend_from_slice(&p[0].to_le_bytes());
                pos_bytes.extend_from_slice(&p[1].to_le_bytes());
                pos_bytes.extend_from_slice(&p[2].to_le_bytes());
            }
            vec_bytes.extend_from_slice(&vec8[lo * 8..hi * 8]);
            uv_bytes.extend_from_slice(&uv[lo * 16..hi * 16]);
            col_bytes.extend_from_slice(&col[lo * 4..hi * 4]);
            b8_bytes.extend_from_slice(&b8[lo * 8..hi * 8]);
            b16_bytes.extend_from_slice(&b16[lo * 16..hi * 16]);
            let bone = |i: u8| s.local_to_skeleton.get(&i.to_string()).copied().unwrap_or(0) as i32;
            owned_clouds.push(OwnedCloud {
                kind: PART_KIND_NAMES.iter().find(|k| **k == s.kind).copied().unwrap_or("cloth"),
                pos_cm: k_pos_cm,
                joints4: (lo..hi).map(|v| [0, 1, 2, 3].map(|k| bone(b8[v * 8 + k]))).collect(),
                weights4: (lo..hi).map(|v| [0, 1, 2, 3].map(|k| b8[v * 8 + 4 + k] as f32 / 255.0)).collect(),
            });
            let mut textures = HashMap::new();
            for (role, name) in &s.textures {
                let file = own_mesh.join("Textures").join(name);
                if file.is_file() {
                    textures.insert(role.clone(), stage_dds(&file)?);
                }
            }
            sections_meta.push(SectionDef {
                section: sections_meta.len(),
                first_index: index_offset,
                vertex_count: hi - lo,
                ue4_base_index: None,
                ue4_bone_map: Vec::new(),
                textures,
                ..s.clone()
            });
            vertex_offset += (hi - lo) as u32;
            index_offset += s.index_count;
        }
    }

    let clouds: Vec<PrimCloud<'_>> = owned_clouds
        .iter()
        .map(|c| PrimCloud {
            kind: c.kind,
            pos_cm: &c.pos_cm,
            joints4: &c.joints4,
            weights4: &c.weights4,
        })
        .collect();
    let mut extra = BTreeMap::new();
    extra.insert("source_kind".into(), serde_json::json!("wwmi_mod"));
    extra.insert("base_character".into(), serde_json::json!(base_char_id));
    extra.insert(
        "source_wwmi_mod".into(),
        serde_json::json!(mod_source.to_string_lossy()),
    );
    if let Some(ov) = var_overrides.filter(|m| !m.is_empty()) {
        extra.insert("var_overrides".into(), serde_json::json!(ov));
    }
    if (char_scale - 1.0).abs() > 1e-4 {
        extra.insert("mesh_scale".into(), serde_json::json!(char_scale));
    }

    let mut summary = write_character_bundle(
        &char_id,
        &display_name,
        skeleton_dir,
        &bones,
        &sections_meta,
        &clouds,
        &pos_bytes,
        &vec_bytes,
        &uv_bytes,
        &col_bytes,
        &b8_bytes,
        &b16_bytes,
        &idx_bytes,
        host_id,
        &shared_skin_dds,
        extra,
        Some("wwmi_mod"),
        Some(&base_char_id),
        copied_dds.borrow().len(),
    )?;

    let bmap_path = skeleton_dir.join(format!("{char_id}_bone_map.json"));
    let _ = ensure_ryu_phallus_rig_at_map(&bmap_path);
    rescale_existing_clips_for_character(skeleton_dir, &char_id, old_mesh_scale, char_scale);
    if let Some(pak_src) = pak {
        let m_dir = skeleton_dir.join("meshes").join(&char_id);
        let m_cnt = crate::pak_reader::ensure_character_morph_buffers(
            &char_id,
            Some(&m_dir),
            skeleton_dir,
            Some(&pak_src.game_dir),
            pak_src.tools_dir.as_deref(),
        );
        if m_cnt > 0 {
            summary.morph_vertices = Some(m_cnt);
            progress(&format!(
                "已擷取臉部表情／口型 MorphTarget（{m_cnt} 臉部頂點，16 通道）"
            ));
        }
    }

    let _ = write_wwmi_import_meta(
        skeleton_dir,
        &WwmiImportMeta {
            char_id: char_id.clone(),
            source: mod_source.to_string_lossy().into_owned(),
            vars: var_overrides.cloned().unwrap_or_default(),
            base_character: Some(base_char_id.clone()),
            host: Some(host_id.to_string()),
            name: Some(display_name.clone()),
        },
    );

    Ok(summary)
}

/// Automatically upgrades a Ryu Endmin character bundle (23,962 vertices, 111,060 indices,
/// Mat06+Mat07 shaft/glans at 58146..110292 and Mat08 scrotum hair at 110292..111060) with an
/// articulated 3-bone phallus chain (`Bip001DihBase` -> `Bip001DihShaft` -> `Bip001DihTip`)
/// parented to `Bip001Pelvis`, using EAI's smooth 5 mm fixed-seam `RootRotationWeight` curve.
pub fn ensure_ryu_phallus_rig_at_map(map_path: &Path) -> bool {
    const RYU_VERTS: usize = 23_962;
    const RYU_INDICES: usize = 111_060;
    const DIH_START: usize = 58_146;
    const DIH_MAIN_END: usize = 110_292;
    const DIH_ALL_END: usize = 111_060;

    let Some(skel_dir) = map_path.parent() else {
        return false;
    };
    let Some(stem) = map_path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(char_id) = stem.strip_suffix("_bone_map") else {
        return false;
    };
    let mesh_dir = skel_dir.join("meshes").join(char_id);
    let pos_path = mesh_dir.join("Position.buf");
    let idx_path = mesh_dir.join("Index.buf");
    let b8_path = mesh_dir.join("Blend8.buf");
    let b16_path = mesh_dir.join("Blend16.buf");

    let Ok(pos_meta) = fs::metadata(&pos_path) else {
        return false;
    };
    let Ok(idx_meta) = fs::metadata(&idx_path) else {
        return false;
    };
    if pos_meta.len() != (RYU_VERTS * 12) as u64 || idx_meta.len() != (RYU_INDICES * 4) as u64 {
        return false;
    }

    let Ok(raw_json) = fs::read_to_string(map_path) else {
        return false;
    };
    if raw_json.contains("\"Bip001DihBase\"") {
        return false;
    }
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(&raw_json) else {
        return false;
    };
    let Ok(mut bones) = serde_json::from_value::<Vec<BoneJson>>(
        root.get("bones").cloned().unwrap_or(serde_json::Value::Null),
    ) else {
        return false;
    };
    let Ok(mut sections) = serde_json::from_value::<Vec<SectionDef>>(
        root.get("sections")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    ) else {
        return false;
    };
    let Some(pelvis_idx) = bones.iter().position(|b| b.name == "Bip001Pelvis") else {
        return false;
    };

    let (Ok(pos_raw), Ok(idx_raw), Ok(mut b8_raw), Ok(mut b16_raw)) = (
        fs::read(&pos_path),
        fs::read(&idx_path),
        fs::read(&b8_path),
        fs::read(&b16_path),
    ) else {
        return false;
    };
    if b8_raw.len() != RYU_VERTS * 8 || b16_raw.len() != RYU_VERTS * 16 {
        return false;
    }

    let read_pos = |v: usize| -> [f64; 3] {
        let o = v * 12;
        [
            f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64,
            f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64,
            f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64,
        ]
    };
    let read_idx = |k: usize| -> usize {
        let o = k * 4;
        u32::from_le_bytes(idx_raw[o..o + 4].try_into().unwrap()) as usize
    };

    let mut main_verts = vec![false; RYU_VERTS];
    for k in DIH_START..DIH_MAIN_END {
        let v = read_idx(k);
        if v < RYU_VERTS {
            main_verts[v] = true;
        }
    }
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut main_list = Vec::new();
    for (v, &hit) in main_verts.iter().enumerate() {
        if hit {
            let p = read_pos(v);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            main_list.push((v, p));
        }
    }
    let span = max_y - min_y;
    if !span.is_finite() || !(4.0..=50.0).contains(&span) || main_list.is_empty() {
        return false;
    }

    let center_at = |target_y: f64, win: f64| -> [f64; 3] {
        let (mut sx, mut sz, mut cnt) = (0.0, 0.0, 0.0);
        for &(_, p) in &main_list {
            if (p[1] - target_y).abs() <= win {
                sx += p[0];
                sz += p[2];
                cnt += 1.0;
            }
        }
        if cnt > 0.0 {
            [sx / cnt, target_y, sz / cnt]
        } else {
            [0.0, target_y, 78.0]
        }
    };
    let base_pt = center_at(min_y, span * 0.06);
    let tip_pt = center_at(max_y, span * 0.06);
    let mid_pt = [
        0.5 * (base_pt[0] + tip_pt[0]),
        0.5 * (base_pt[1] + tip_pt[1]),
        0.5 * (base_pt[2] + tip_pt[2]),
    ];

    let idx_base = bones.len();
    let idx_shaft = idx_base + 1;
    let idx_tip = idx_base + 2;
    let mk_bind = |pt: [f64; 3]| -> [[f64; 4]; 3] {
        [
            [1.0, 0.0, 0.0, pt[0]],
            [0.0, 1.0, 0.0, pt[1]],
            [0.0, 0.0, 1.0, pt[2]],
        ]
    };
    bones.push(BoneJson {
        index: Some(idx_base),
        name: "Bip001DihBase".to_string(),
        parent: pelvis_idx as i32,
        bind_matrix_cm: mk_bind(base_pt),
    });
    bones.push(BoneJson {
        index: Some(idx_shaft),
        name: "Bip001DihShaft".to_string(),
        parent: idx_base as i32,
        bind_matrix_cm: mk_bind(mid_pt),
    });
    bones.push(BoneJson {
        index: Some(idx_tip),
        name: "Bip001DihTip".to_string(),
        parent: idx_shaft as i32,
        bind_matrix_cm: mk_bind(tip_pt),
    });

    let fixed_end = (0.5 / span).clamp(0.01, 0.15);
    let rigid_start = (fixed_end + 0.20).min(0.65);

    for sec in &mut sections {
        let s_lo = sec.first_index.max(DIH_START);
        let s_hi = (sec.first_index + sec.index_count).min(DIH_ALL_END);
        if s_lo >= s_hi {
            continue;
        }
        let ensure_local = |lmap: &mut BTreeMap<String, usize>, sk_idx: usize| -> Option<u8> {
            for (k, &v) in lmap.iter() {
                if v == sk_idx {
                    if let Ok(li) = k.parse::<usize>() {
                        if li <= 254 {
                            return Some(li as u8);
                        }
                    }
                }
            }
            let mut next = 0usize;
            while lmap.contains_key(&next.to_string()) {
                next += 1;
            }
            if next > 254 {
                return None;
            }
            lmap.insert(next.to_string(), sk_idx);
            Some(next as u8)
        };
        let (Some(loc_pelvis), Some(loc_base), Some(loc_shaft)) = (
            ensure_local(&mut sec.local_to_skeleton, pelvis_idx),
            ensure_local(&mut sec.local_to_skeleton, idx_base),
            ensure_local(&mut sec.local_to_skeleton, idx_shaft),
        ) else {
            continue;
        };

        let mut sec_verts = vec![false; RYU_VERTS];
        for k in s_lo..s_hi {
            let v = read_idx(k);
            if v < RYU_VERTS {
                sec_verts[v] = true;
            }
        }
        for (v, &hit) in sec_verts.iter().enumerate() {
            if !hit {
                continue;
            }
            let p = read_pos(v);
            let u = ((p[1] - min_y) / span).clamp(0.0, 1.0);
            let t0 = ((u - fixed_end) / (rigid_start - fixed_end)).clamp(0.0, 1.0);
            let w_rot = t0 * t0 * (3.0 - 2.0 * t0);
            let tm = ((u - 0.45) / 0.25).clamp(0.0, 1.0);
            let s_mid = tm * tm * (3.0 - 2.0 * tm);
            let wp = 1.0 - w_rot;
            let wb = w_rot * (1.0 - s_mid);
            let ws = w_rot * s_mid;

            let mut pairs = [
                (loc_pelvis, (wp * 255.0).round() as i32),
                (loc_base, (wb * 255.0).round() as i32),
                (loc_shaft, (ws * 255.0).round() as i32),
            ];
            pairs.sort_by(|a, b| b.1.cmp(&a.1));
            let sum = pairs[0].1 + pairs[1].1 + pairs[2].1;
            pairs[0].1 = (pairs[0].1 + (255 - sum)).clamp(0, 255);
            for slot in &mut pairs {
                if slot.1 <= 0 {
                    slot.0 = 0;
                    slot.1 = 0;
                }
            }

            let o8 = v * 8;
            b8_raw[o8..o8 + 8].copy_from_slice(&[
                pairs[0].0,
                pairs[1].0,
                pairs[2].0,
                0,
                pairs[0].1 as u8,
                pairs[1].1 as u8,
                pairs[2].1 as u8,
                0,
            ]);
            let o16 = v * 16;
            b16_raw[o16..o16 + 16].copy_from_slice(&[
                pairs[0].0,
                pairs[1].0,
                pairs[2].0,
                0,
                0,
                0,
                0,
                0,
                pairs[0].1 as u8,
                pairs[1].1 as u8,
                pairs[2].1 as u8,
                0,
                0,
                0,
                0,
                0,
            ]);
        }
    }

    if let Some(obj) = root.as_object_mut() {
        let Ok(bv) = serde_json::to_value(&bones) else {
            return false;
        };
        let Ok(sv) = serde_json::to_value(&sections) else {
            return false;
        };
        obj.insert("bones".to_string(), bv);
        obj.insert("sections".to_string(), sv);
    }
    let Ok(out_json) = serde_json::to_string_pretty(&root) else {
        return false;
    };
    if crate::bake::write_atomic(&b8_path, &b8_raw).is_err()
        || crate::bake::write_atomic(&b16_path, &b16_raw).is_err()
        || crate::bake::write_atomic(map_path, out_json.as_bytes()).is_err()
    {
        return false;
    }
    true
}

pub fn import_host_from_wwmi_mod(
    mod_source: &Path,
    host_id_in: Option<&str>,
    display_name_in: Option<&str>,
    skeletons_write_dir: &Path,
) -> Result<serde_json::Value> {
    let (mod_root, _tmp_guard) = open_mod(mod_source)?;

    let parsed = parse_wwmi_mod_folder(&mod_root, None)?;
    if parsed.draws.is_empty() {
        bail!("該 WWMI Mod 找不到繪製區段（TextureOverrideComponent / drawindexed）");
    }

    let mod_label = mod_source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("custom_host");
    let host_id = host_id_in
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(slugify)
        .unwrap_or_else(|| format!("host_{}", slugify(mod_label)));
    let display_name = display_name_in
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("{mod_label}（自訂場上宿主）"));

    let mut vb0_hash = String::new();
    let mut cb_hash = "f02baf77".to_string();
    let re_comp_sec = Regex::new(r"(?i)^\[TextureOverride(?:Component\d+|ShapeKey.*)\]").unwrap();
    let (_, primary_inis) = select_active_mod_root_and_inis(&mod_root);
    for ini_p in primary_inis {
        let txt = String::from_utf8_lossy(&fs::read(&ini_p)?).into_owned();
        let mut cur_sec = String::new();
        for line in txt.lines() {
            let t = line.trim();
            if t.starts_with('[') && t.ends_with(']') {
                cur_sec = t.to_string();
            } else if let Some((k, v)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case("hash") {
                    let hv = v.trim().to_string();
                    if cur_sec.to_ascii_lowercase().contains("component") && vb0_hash.is_empty() {
                        vb0_hash = hv;
                    } else if re_comp_sec.is_match(&cur_sec) && cur_sec.to_ascii_lowercase().contains("shapekey") {
                        cb_hash = hv;
                    }
                }
            }
        }
    }
    if vb0_hash.is_empty() {
        bail!("WWMI Mod 的 mod.ini 內找不到角色網格雜湊（[TextureOverrideComponent*] hash = ...）");
    }
    let all_vb0 = crate::bake::collect_vb0_hashes(&vb0_hash, &[]);
    let primary_vb0 = all_vb0
        .first()
        .cloned()
        .unwrap_or_else(|| vb0_hash.clone());
    let legacy_vb0: Vec<String> = all_vb0.into_iter().skip(1).collect();

    let blend_stride = parsed
        .buffers
        .get("blend")
        .map(|b| if b.stride >= 16 { 16 } else { 8 })
        .unwrap_or(8);

    let mut sections_json = Vec::new();
    for (idx, d) in parsed.draws.iter().enumerate() {
        let kind = classify_primitive(&d.mesh_label, 0);
        let fi = if d.match_first_index >= 0 {
            d.match_first_index as usize
        } else {
            d.first_index
        };
        sections_json.push(serde_json::json!({
            "section": idx,
            "kind": kind,
            "material": if d.mesh_label.is_empty() { format!("Component{idx}") } else { d.mesh_label.clone() },
            "first_index": fi,
            "index_count": d.index_count,
            "textures": []
        }));
    }

    fs::create_dir_all(skeletons_write_dir)?;
    let hosts_path = skeletons_write_dir.join("hosts.json");
    let mut hosts_doc: serde_json::Value = if hosts_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&hosts_path)?)?
    } else {
        serde_json::from_str(&crate::embedded::hosts_json()?)?
    };
    if hosts_doc.get("hosts").and_then(|v| v.as_object()).is_none() {
        hosts_doc = serde_json::json!({ "default_host": "yangyang", "hosts": {} });
    }
    let entry = serde_json::json!({
        "id": host_id,
        "name": display_name,
        "vb0_hash": primary_vb0,
        "legacy_vb0_hashes": legacy_vb0,
        "cb_hash": cb_hash,
        "blend_stride": blend_stride,
        "skip_vb0_hashes": [],
        "props": [],
        "shared_textures": {},
        "sections": sections_json,
    });
    hosts_doc["hosts"][&host_id] = entry.clone();
    crate::bake::write_atomic(&hosts_path, serde_json::to_string_pretty(&hosts_doc)?.as_bytes())?;
    Ok(entry)
}

fn find_bone_json_idx(bones: &[BoneJson], target: &str) -> Option<usize> {
    if let Some(i) = bones.iter().position(|b| b.name == target) {
        return Some(i);
    }
    let norm: String = target
        .chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect();
    bones.iter().position(|b| {
        b.name
            .chars()
            .filter(|c| *c != '_')
            .flat_map(char::to_lowercase)
            .eq(norm.chars())
    })
}

#[inline]
fn smoothstep_f32(edge0: f32, edge1: f32, x: f32) -> f32 {
    let span = edge1 - edge0;
    if span.abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / span).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn bone_pos_f32(b: &BoneJson) -> [f32; 3] {
    [
        b.bind_matrix_cm[0][3] as f32,
        b.bind_matrix_cm[1][3] as f32,
        b.bind_matrix_cm[2][3] as f32,
    ]
}

fn pack_top4_influences(entries: &[(i32, f32)], orig_sum: f32) -> ([i32; 4], [f32; 4]) {
    let mut merged: Vec<(i32, f32)> = Vec::with_capacity(entries.len());
    for &(j, w) in entries {
        if w <= 1e-5 || j < 0 {
            continue;
        }
        if let Some(slot) = merged.iter_mut().find(|(mj, _)| *mj == j) {
            slot.1 += w;
        } else {
            merged.push((j, w));
        }
    }
    merged.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    merged.truncate(4);
    let sum_top: f32 = merged.iter().map(|(_, w)| *w).sum();
    let scale = if sum_top > 1e-6 && orig_sum > 1e-6 {
        orig_sum / sum_top
    } else {
        1.0
    };
    let mut j_out = [0i32; 4];
    let mut w_out = [0.0f32; 4];
    for (k, (j, w)) in merged.into_iter().enumerate() {
        j_out[k] = j;
        w_out[k] = w * scale;
    }
    (j_out, w_out)
}

/// Universally repairs two common WWMI mod weight-painting shortcuts at import time:
/// 1. **Skipped-spine waist creases**: When a torso mesh blends directly across non-adjacent
///    spine bones (e.g. `Bip001Pelvis -> Bip001Spine1` skipping `Bip001Spine`, or
///    `Bip001Spine -> Bip001Spine2` skipping `Bip001Spine1`), redistributes the torso weight
///    budget smoothly across `Pelvis -> Spine -> Spine1 -> Spine2` so 50°+ supine lumbar bends
///    form a natural curve instead of a sharp Z-fold.
/// 2. **Lower-thigh counter-twist wringing & deep-flexion knee pinch**: When a custom leg mesh
///    paints `Bip001{L,R}ThighTwist` / `ThighTwist1` all the way down to the knee (causing -85%
///    counter-twist discontinuity against `Calf`) or omits `Bip001_{L,R}_Knee_{F,B}`, smoothly
///    graduates twist weights along the femur (`ThighTwist -> ThighTwist1 -> Thigh`) and assigns
///    half-angle corrective knee volume weights across the knee hinge.
fn repair_imported_rig_weights(
    pos_cm: &[[f32; 3]],
    joints4: &mut [[i32; 4]],
    weights4: &mut [[f32; 4]],
    bones: &[BoneJson],
) {
    let nv = pos_cm.len().min(joints4.len()).min(weights4.len());
    if nv == 0 || bones.is_empty() {
        return;
    }

    // --- 1. Skipped-Spine Torso Smoother ---
    if let (Some(pelv_u), Some(sp0_u), Some(sp1_u), Some(sp2_u)) = (
        find_bone_json_idx(bones, "Bip001Pelvis"),
        find_bone_json_idx(bones, "Bip001Spine"),
        find_bone_json_idx(bones, "Bip001Spine1"),
        find_bone_json_idx(bones, "Bip001Spine2"),
    ) {
        let (pelv, sp0, sp1, sp2) = (pelv_u as i32, sp0_u as i32, sp1_u as i32, sp2_u as i32);
        let z0 = bones[pelv_u].bind_matrix_cm[2][3] as f32;
        let z1 = bones[sp0_u].bind_matrix_cm[2][3] as f32;
        let z2 = bones[sp1_u].bind_matrix_cm[2][3] as f32;
        let z3 = bones[sp2_u].bind_matrix_cm[2][3] as f32;

        if z0 < z1 && z1 < z2 && z2 < z3 && (z3 - z0) > 6.0 {
            let mut skipped_pairs = 0usize;
            let mut tot_p = 0.0f32;
            let mut tot_0 = 0.0f32;
            let mut tot_1 = 0.0f32;
            let mut tot_2 = 0.0f32;
            for v in 0..nv {
                let mut wp = 0.0f32;
                let mut w0 = 0.0f32;
                let mut w1 = 0.0f32;
                let mut w2 = 0.0f32;
                let mut w_sum = 0.0f32;
                for k in 0..4 {
                    let w = weights4[v][k];
                    if w <= 0.0 {
                        continue;
                    }
                    w_sum += w;
                    let j = joints4[v][k];
                    if j == pelv {
                        wp += w;
                    } else if j == sp0 {
                        w0 += w;
                    } else if j == sp1 {
                        w1 += w;
                    } else if j == sp2 {
                        w2 += w;
                    }
                }
                if w_sum > 1e-4 {
                    tot_p += wp;
                    tot_0 += w0;
                    tot_1 += w1;
                    tot_2 += w2;
                    let eps = 0.02 * w_sum;
                    if (wp > eps && w1 > eps && w0 <= eps)
                        || (wp > eps && w2 > eps && (w0 <= eps || w1 <= eps))
                        || (w0 > eps && w2 > eps && w1 <= eps)
                    {
                        skipped_pairs += 1;
                    }
                }
            }

            let missing_sp0 = tot_p > 500.0 && tot_1 > 500.0 && tot_0 < 0.05 * (tot_p + tot_1);
            let missing_sp1 = tot_0 > 500.0 && tot_2 > 500.0 && tot_1 < 0.05 * (tot_0 + tot_2);
            if skipped_pairs >= 4 || missing_sp0 || missing_sp1 {
                let arm_half_x = find_bone_json_idx(bones, "Bip001LUpperArm")
                    .or_else(|| find_bone_json_idx(bones, "Bip001RUpperArm"))
                    .map(|i| (bones[i].bind_matrix_cm[0][3].abs() as f32 * 1.15).max(9.0))
                    .unwrap_or(18.0);
                // Block arm/hand/neck/head vertices so sleeves or hair ribbons never get pulled to waist
                let arm_head_mask: HashSet<i32> = bones
                    .iter()
                    .enumerate()
                    .filter_map(|(i, b)| {
                        let low = b.name.to_ascii_lowercase();
                        if low.contains("arm")
                            || low.contains("hand")
                            || low.contains("finger")
                            || low.contains("foretwist")
                            || low.contains("head")
                            || low.contains("neck")
                            || low.contains("hair")
                        {
                            Some(i as i32)
                        } else {
                            None
                        }
                    })
                    .collect();

                for v in 0..nv {
                    let p = pos_cm[v];
                    if p[0].abs() > arm_half_x {
                        continue;
                    }
                    let mut wp = 0.0f32;
                    let mut w0 = 0.0f32;
                    let mut w1 = 0.0f32;
                    let mut w2 = 0.0f32;
                    let mut w_sum = 0.0f32;
                    let mut has_arm_or_head = false;
                    let mut rest: Vec<(i32, f32)> = Vec::with_capacity(6);
                    for k in 0..4 {
                        let w = weights4[v][k];
                        if w <= 0.0 {
                            continue;
                        }
                        w_sum += w;
                        let j = joints4[v][k];
                        if j == pelv {
                            wp += w;
                        } else if j == sp0 {
                            w0 += w;
                        } else if j == sp1 {
                            w1 += w;
                        } else if j == sp2 {
                            w2 += w;
                        } else {
                            if arm_head_mask.contains(&j) {
                                has_arm_or_head = true;
                            }
                            rest.push((j, w));
                        }
                    }
                    let w_torso = wp + w0 + w1 + w2;
                    if has_arm_or_head || w_sum <= 1e-4 || w_torso < 0.35 * w_sum {
                        continue;
                    }
                    let z = p[2];
                    // Skip chest pendants / capes weighted 100% to Spine2 that hang down below Spine
                    if z < z1 && (wp + w0 + w1) <= 1e-4 {
                        continue;
                    }
                    // Smooth C1 partition-of-unity across Pelvis -> Spine -> Spine1 -> Spine2
                    let c1 = smoothstep_f32(z0 + 0.15 * (z1 - z0), z1 + 0.45 * (z2 - z1), z);
                    let c2 = smoothstep_f32(z1 - 0.20 * (z1 - z0), z2 + 0.40 * (z3 - z2), z).min(c1);
                    let c3 = smoothstep_f32(z2 - 0.15 * (z2 - z1), z3 + 0.25 * (z3 - z2), z).min(c2);
                    let s0 = 1.0 - c1;
                    let s1 = (c1 - c2).max(0.0);
                    let s2 = (c2 - c3).max(0.0);
                    let s3 = c3;
                    rest.push((pelv, w_torso * s0));
                    rest.push((sp0, w_torso * s1));
                    rest.push((sp1, w_torso * s2));
                    rest.push((sp2, w_torso * s3));
                    let (nj, nw) = pack_top4_influences(&rest, w_sum);
                    joints4[v] = nj;
                    weights4[v] = nw;
                }
            }
        }
    }

    // --- 2. ThighTwist Axial Graduation & Half-Angle Knee Hinge Volume Preservation ---
    for side in ["L", "R"] {
        let Some(thigh_u) = find_bone_json_idx(bones, &format!("Bip001{side}Thigh")) else {
            continue;
        };
        let Some(calf_u) = find_bone_json_idx(bones, &format!("Bip001{side}Calf")) else {
            continue;
        };
        let twist0_u = find_bone_json_idx(bones, &format!("Bip001{side}ThighTwist"));
        let twist1_u = find_bone_json_idx(bones, &format!("Bip001{side}ThighTwist1"));
        let twist2_u = find_bone_json_idx(bones, &format!("Bip001{side}ThighTwist2"));
        let calf_sub_u = find_bone_json_idx(bones, &format!("Bip001_{side}_Calf"))
            .filter(|&i| i != calf_u);
        let knee_f_u = find_bone_json_idx(bones, &format!("Bip001_{side}_Knee_F"));
        let knee_b_u = find_bone_json_idx(bones, &format!("Bip001_{side}_Knee_B"));

        let hip_p = bone_pos_f32(&bones[thigh_u]);
        let knee_p = bone_pos_f32(&bones[calf_u]);
        let seg = [
            knee_p[0] - hip_p[0],
            knee_p[1] - hip_p[1],
            knee_p[2] - hip_p[2],
        ];
        let seg_len2 = seg[0] * seg[0] + seg[1] * seg[1] + seg[2] * seg[2];
        if seg_len2 < 64.0 {
            continue;
        }

        // Determine anatomical forward vector of the leg from Foot -> Toe0 (fallback -Y in WuWa UE4)
        let leg_fwd = match (
            find_bone_json_idx(bones, &format!("Bip001{side}Foot")),
            find_bone_json_idx(bones, &format!("Bip001{side}Toe0")),
        ) {
            (Some(fi), Some(ti)) => {
                let fp = bone_pos_f32(&bones[fi]);
                let tp = bone_pos_f32(&bones[ti]);
                let dx = tp[0] - fp[0];
                let dy = tp[1] - fp[1];
                let len = (dx * dx + dy * dy).sqrt();
                if len > 0.5 {
                    [dx / len, dy / len, 0.0]
                } else {
                    [0.0, -1.0, 0.0]
                }
            }
            _ => [0.0, -1.0, 0.0],
        };

        let thigh_i = thigh_u as i32;
        let twist0_i = twist0_u.map(|i| i as i32);
        let twist1_i = twist1_u.map(|i| i as i32);
        let twist2_i = twist2_u.map(|i| i as i32);
        let calf_i = calf_u as i32;
        let calf_sub_i = calf_sub_u.map(|i| i as i32);
        let knee_f_i = knee_f_u.map(|i| i as i32);
        let knee_b_i = knee_b_u.map(|i| i as i32);

        let is_thigh_twist = |j: i32| -> bool {
            Some(j) == twist0_i || Some(j) == twist1_i || Some(j) == twist2_i
        };
        let is_thigh_grp = |j: i32| -> bool { j == thigh_i || is_thigh_twist(j) };
        let is_knee_hlp = |j: i32| -> bool { Some(j) == knee_f_i || Some(j) == knee_b_i };

        // Detect whether this section paints ThighTwist into the lower thigh / knee (t > 0.58)
        let mut lower_twist_verts = 0usize;
        for v in 0..nv {
            let p = pos_cm[v];
            let t = ((p[0] - hip_p[0]) * seg[0]
                + (p[1] - hip_p[1]) * seg[1]
                + (p[2] - hip_p[2]) * seg[2])
                / seg_len2;
            if !(0.58..=1.20).contains(&t) {
                continue;
            }
            let mut w_tw = 0.0f32;
            let mut w_sum = 0.0f32;
            for k in 0..4 {
                let w = weights4[v][k];
                if w > 0.0 {
                    w_sum += w;
                    if is_thigh_twist(joints4[v][k]) {
                        w_tw += w;
                    }
                }
            }
            if w_sum > 1e-4 && w_tw > 0.15 * w_sum {
                lower_twist_verts += 1;
            }
        }
        let fix_lower_twist = lower_twist_verts >= 4 && twist0_i.is_some();

        if !fix_lower_twist && knee_f_i.is_none() && knee_b_i.is_none() {
            continue;
        }

        for v in 0..nv {
            let mut w_th = 0.0f32;
            let mut w_ca_main = 0.0f32;
            let mut w_ca_sub = 0.0f32;
            let mut w_kh = 0.0f32;
            let mut w_sum = 0.0f32;
            let mut th_orig: Vec<(i32, f32)> = Vec::with_capacity(4);
            let mut rest: Vec<(i32, f32)> = Vec::with_capacity(8);
            for k in 0..4 {
                let w = weights4[v][k];
                if w <= 0.0 {
                    continue;
                }
                w_sum += w;
                let j = joints4[v][k];
                if is_thigh_grp(j) {
                    w_th += w;
                    th_orig.push((j, w));
                } else if j == calf_i {
                    w_ca_main += w;
                } else if Some(j) == calf_sub_i {
                    w_ca_sub += w;
                } else {
                    if is_knee_hlp(j) {
                        w_kh += w;
                    }
                    rest.push((j, w));
                }
            }
            let w_ca = w_ca_main + w_ca_sub;
            if w_sum <= 1e-4 || (w_th <= 1e-4 && w_ca <= 1e-4) {
                continue;
            }

            let p = pos_cm[v];
            let need_hinge = w_kh <= 1e-4
                && w_th > 0.015 * w_sum
                && w_ca > 0.015 * w_sum
                && (knee_f_i.is_some() || knee_b_i.is_some());
            if !fix_lower_twist && !need_hinge {
                continue;
            }

            let mut eff_th = w_th;
            let mut eff_ca = w_ca;
            if need_hinge {
                let frontness = (p[0] - knee_p[0]) * leg_fwd[0]
                    + (p[1] - knee_p[1]) * leg_fwd[1]
                    + (p[2] - knee_p[2]) * leg_fwd[2];
                let (hlp_opt, gain) = if frontness >= -0.3 {
                    (knee_f_i.or(knee_b_i), 0.82f32)
                } else {
                    (knee_b_i.or(knee_f_i), 0.45f32)
                };
                if let Some(hlp_i) = hlp_opt {
                    let hinge_w = 2.0 * w_th.min(w_ca) * gain;
                    eff_th = (w_th - 0.5 * hinge_w).max(0.0);
                    eff_ca = (w_ca - 0.5 * hinge_w).max(0.0);
                    rest.push((hlp_i, hinge_w));
                }
            }

            if eff_th > 1e-5 {
                if fix_lower_twist {
                    let t = (((p[0] - hip_p[0]) * seg[0]
                        + (p[1] - hip_p[1]) * seg[1]
                        + (p[2] - hip_p[2]) * seg[2])
                        / seg_len2)
                        .clamp(0.0, 1.0);
                    let tw0 = twist0_i.unwrap();
                    if let Some(tw1) = twist1_i {
                        if t < 0.36 {
                            let u = smoothstep_f32(0.0, 0.36, t);
                            rest.push((tw0, eff_th * (1.0 - u)));
                            rest.push((tw1, eff_th * u));
                        } else if t < 0.72 {
                            let u = smoothstep_f32(0.36, 0.72, t);
                            rest.push((tw1, eff_th * (1.0 - u)));
                            rest.push((thigh_i, eff_th * u));
                        } else {
                            rest.push((thigh_i, eff_th));
                        }
                    } else {
                        let u = smoothstep_f32(0.15, 0.70, t);
                        rest.push((tw0, eff_th * (1.0 - u)));
                        rest.push((thigh_i, eff_th * u));
                    }
                } else {
                    let scale_th = eff_th / w_th.max(1e-6);
                    for (tj, tw) in th_orig {
                        rest.push((tj, tw * scale_th));
                    }
                }
            }

            if eff_ca > 1e-5 {
                let scale_ca = eff_ca / w_ca.max(1e-6);
                if w_ca_main > 0.0 {
                    rest.push((calf_i, w_ca_main * scale_ca));
                }
                if let Some(cs_i) = calf_sub_i {
                    if w_ca_sub > 0.0 {
                        rest.push((cs_i, w_ca_sub * scale_ca));
                    }
                }
            }

            let (nj, nw) = pack_top4_influences(&rest, w_sum);
            joints4[v] = nj;
            weights4[v] = nw;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_wwmi_ini_conditions_and_dds_component_indices() {
        assert_eq!(dds_component_indices("Components-0-2-6 t=deadbeef.dds"), Some(vec![0, 2, 6]));
        assert_eq!(dds_component_indices("Component3Diffuse.dds"), Some(vec![3]));
        assert_eq!(dds_component_indices("c=0-1 t=4382efeb.dds"), Some(vec![0, 1]));
        assert_eq!(dds_component_indices("t=6e2a5042 c=4-7.jpg"), Some(vec![4, 7]));

        let env = HashMap::from([
            ("time".to_string(), 0.0),
            ("$fps".to_string(), 24.0),
            ("$framestart".to_string(), 1.0),
            ("$frameend".to_string(), 61.0),
        ]);
        assert_eq!(
            eval_ini_num("(time * $fps % ($frameEnd - $frameStart + 1) + $frameStart) // 1", &env),
            Some(1.0)
        );
        assert_eq!(eval_ini_num("7 // 2", &env), Some(3.0));

        let tmp = std::env::temp_dir().join(format!("wai_wwmi_ini_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let meshes = tmp.join("Meshes");
        let textures = tmp.join("Textures");
        fs::create_dir_all(&meshes).unwrap();
        fs::create_dir_all(&textures).unwrap();

        fs::write(meshes.join("Position.buf"), vec![0u8; 3 * 12]).unwrap();
        fs::write(meshes.join("Blend.buf"), vec![0u8; 3 * 8]).unwrap();
        fs::write(meshes.join("Vector.buf"), vec![0u8; 3 * 8]).unwrap();
        fs::write(meshes.join("TexCoord.buf"), vec![0u8; 3 * 8]).unwrap();
        fs::write(meshes.join("Index.buf"), vec![0u8; 3 * 2]).unwrap();

        let ini = r#"
[Constants]
global $mod_enabled = 0
global $state_id = 0
global $dress = 1
global $bra = 0

[ResourcePositionBuffer]
type = Buffer
stride = 12
filename = Meshes\Position.buf

[ResourceBlendBuffer]
type = Buffer
stride = 8
filename = Meshes\Blend.buf

[ResourceVectorBuffer]
type = Buffer
stride = 8
filename = Meshes\Vector.buf

[ResourceTexCoordBuffer]
type = Buffer
stride = 8
filename = Meshes\TexCoord.buf

[ResourceIndexBuffer]
type = Buffer
format = DXGI_FORMAT_R16_UINT
filename = Meshes\Index.buf

[ResourceShapeKeyCBRW]
type = RWBuffer

[ResourceBlendBufferOverride]
type = Buffer
stride = 8
filename = Meshes\Blend.buf

[TextureOverrideComponent0]
hash = deadbeef
match_first_index = 0
match_index_count = 3
ib = ResourceIndexBuffer
if $mod_enabled
  if ResourceBlendBuffer !== null && $\WWMIv1\enable_ib_callbacks == 1
    if $dress == 1
      drawindexed = 3, 0, 0
    endif
    if $bra == 1
      drawindexed = 3, 0, 0
    endif
  endif
endif

[CustomShaderSkeletonOverride0]
vb0 = ResourceBlendBufferOverride
"#;
        fs::write(tmp.join("mod.ini"), ini).unwrap();

        let parsed = parse_wwmi_mod_folder(&tmp, None).expect("modern WWMI ini should parse");
        assert_eq!(parsed.draws.len(), 1, "only $dress == 1 draw should be active");
        assert_eq!(parsed.draws[0].index_count, 3);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skeleton_merger_evaluates_vs_cb4_and_var_assignments() {
        let tmp = std::env::temp_dir().join(format!("wai_wwmi_merger_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let meshes = tmp.join("Meshes");
        fs::create_dir_all(&meshes).unwrap();

        fs::write(meshes.join("Position.buf"), vec![0u8; 6 * 12]).unwrap();
        fs::write(meshes.join("Blend.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(meshes.join("Vector.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(meshes.join("TexCoord.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(meshes.join("Index.buf"), vec![0u8; 6 * 2]).unwrap();

        let ini = r#"
[Constants]
global $mod_enabled = 0
global $merge_status_id = 0
global $merge_status_id_0 = 0
global $merge_status_id_1 = 0

[ResourcePositionBuffer]
type = Buffer
stride = 12
filename = Meshes\Position.buf

[ResourceBlendBuffer]
type = Buffer
stride = 8
filename = Meshes\Blend.buf

[ResourceVectorBuffer]
type = Buffer
stride = 8
filename = Meshes\Vector.buf

[ResourceTexCoordBuffer]
type = Buffer
stride = 8
filename = Meshes\TexCoord.buf

[ResourceIndexBuffer]
type = Buffer
format = DXGI_FORMAT_R16_UINT
filename = Meshes\Index.buf

[TextureOverrideMarkBoneDataCB]
hash = f02baf77
filter_index = 3381.7777

[CommandListMergeSkeleton]
if $merge_status_id == 0
    if vs-cb4 == 3381.7777
        $\WWMIv1\custom_mesh_scale = 1.00
        run = CustomShader\WWMIv1\SkeletonMerger
        $merge_status_id = 1
    endif
endif

[TextureOverrideComponent0]
hash = 8287b2f2
match_first_index = 0
match_index_count = 3
if $mod_enabled
    if $merge_status_id_0 != 2
        $\WWMIv1\vg_offset = 0
        $\WWMIv1\vg_count = 42
        $merge_status_id = $merge_status_id_0
        run = CommandListMergeSkeleton
        $merge_status_id_0 = $merge_status_id
    endif
    drawindexed = 3, 0, 0
endif

[TextureOverrideComponent1]
hash = 8287b2f2
match_first_index = 26196
match_index_count = 3
if $mod_enabled
    if $merge_status_id_1 != 2
        $\WWMIv1\vg_offset = 42
        $\WWMIv1\vg_count = 30
        $merge_status_id = $merge_status_id_1
        run = CommandListMergeSkeleton
        $merge_status_id_1 = $merge_status_id
    endif
    drawindexed = 3, 3, 0
endif
"#;
        fs::write(tmp.join("mod.ini"), ini).unwrap();

        let parsed = parse_wwmi_mod_folder(&tmp, None).expect("merger ini should parse");
        assert_eq!(parsed.vg_merges.len(), 2);
        assert_eq!(parsed.vg_merges[0].match_first_index, 0);
        assert_eq!(parsed.vg_merges[0].vg_offset, 0);
        assert_eq!(parsed.vg_merges[0].vg_count, 42);
        assert_eq!(parsed.vg_merges[1].match_first_index, 26196);
        assert_eq!(parsed.vg_merges[1].vg_offset, 42);
        assert_eq!(parsed.vg_merges[1].vg_count, 30);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pixel_probe_rejects_srgb_normal_and_zero_alpha_mask_from_diffuse() {
        let normal_probe = DdsProbe {
            width: 2048,
            height: 2048,
            dxgi: 99,
            is_srgb: true,
            comp_indices: Some(vec![0, 3]),
            is_author_modified: true,
            is_rg_normal: true,
            is_flat_mask: false,
            is_zero_alpha_gray_id: false,
            is_zero_alpha_color_mask: false,
            dhash: None,
            thumb: None,
        };
        assert_eq!(
            classify_dds_probe(Some(&normal_probe), "components-0-3 t=75173227", "down", ""),
            "normal"
        );
        assert_eq!(
            classify_dds_probe(Some(&normal_probe), "components-0 t=8f535dff", "bangs", ""),
            "hair_mask"
        );

        let mask_probe = DdsProbe {
            width: 2048,
            height: 2048,
            dxgi: 99,
            is_srgb: true,
            comp_indices: Some(vec![0, 3]),
            is_author_modified: true,
            is_rg_normal: false,
            is_flat_mask: false,
            is_zero_alpha_gray_id: false,
            is_zero_alpha_color_mask: true,
            dhash: None,
            thumb: None,
        };
        assert_eq!(
            classify_dds_probe(Some(&mask_probe), "components-0-3 t=dc98d804", "down", ""),
            "type_mask"
        );

        let flat_bc7_mask = DdsProbe {
            width: 4096,
            height: 4096,
            dxgi: 98,
            is_srgb: false,
            comp_indices: Some(vec![3]),
            is_author_modified: true,
            is_rg_normal: false,
            is_flat_mask: true,
            is_zero_alpha_gray_id: false,
            is_zero_alpha_color_mask: false,
            dhash: None,
            thumb: None,
        };
        assert_eq!(
            classify_dds_probe(Some(&flat_bc7_mask), "components-3 t=7ef7dba9", "up", ""),
            "id_mask"
        );
    }

    #[test]
    fn rabbitfx_less_bind_textures_and_key_cycle_toggles() {
        let tmp = std::env::temp_dir().join(format!("wai_wwmi_rfxless_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let meshes = tmp.join("Meshes");
        let textures = tmp.join("Textures");
        fs::create_dir_all(&meshes).unwrap();
        fs::create_dir_all(&textures).unwrap();

        fs::write(meshes.join("Position.buf"), vec![0u8; 6 * 12]).unwrap();
        fs::write(meshes.join("Blend.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(meshes.join("Index.buf"), vec![0u8; 6 * 2]).unwrap();
        for f in [
            "Components-2 t=f6057058.dds",
            "Components-2 t=f6057058 B.dds",
            "Components-4 t=4d049436.dds",
            "Components-4 t=6ea807cd.dds",
            "Components-4 t=6ea807cd B.dds",
            "Components-4 t=dcd47e39.dds",
            "Components-4 t=c7f6a9e9.dds",
            "Components-4 t=c7f6a9e9 B.dds",
        ] {
            fs::write(textures.join(f), b"DDS ").unwrap();
        }

        let ini = r#"
[Constants]
global $mod_enabled = 0
global $object_detected = 0
global $slots_saved = 0
global $menu = 0
global persist $skin = 0
global persist $heels = 0

[KeyHeels]
key = VK_DOWN
type = cycle
$heels = 0,1,2

[KeySkin]
key = 9
type = cycle
$skin = 0,1

[ResourcePositionBuffer]
type = Buffer
filename = Meshes\Position.buf

[ResourceBlendBuffer]
type = Buffer
filename = Meshes\Blend.buf

[ResourceIndexBuffer]
type = Buffer
format = DXGI_FORMAT_R16_UINT
filename = Meshes\Index.buf

[ResourceTexture8]
filename = Textures/Components-2 t=f6057058.dds
[ResourceTexture8B]
filename = Textures/Components-2 t=f6057058 B.dds
[ResourceTexture13]
filename = Textures/Components-4 t=4d049436.dds
[ResourceTexture14]
filename = Textures/Components-4 t=6ea807cd.dds
[ResourceTexture14B]
filename = Textures/Components-4 t=6ea807cd B.dds
[ResourceTexture16]
filename = Textures/Components-4 t=c7f6a9e9.dds
[ResourceTexture16B]
filename = Textures/Components-4 t=c7f6a9e9 B.dds
[ResourceTexture17]
filename = Textures/Components-4 t=dcd47e39.dds

[TextureOverrideFormatBC7Square]
match_format = BC7_TYPELESS
filter_index = 1718.3

[ResourceSavedT0]
[CommandListSaveSlots]
$slots_saved = 1
ResourceSavedT0 = ref ps-t0
[CommandListRestoreTextures]
if $slots_saved == 1
    ps-t0 = ref ResourceSavedT0
    $slots_saved = 0
endif

[CommandListBindTexturesComponent2]
run = CommandListSaveSlots
if (ps-t0 != 1718.3) && (ps-t1 == 1718.3)
    ps-t1 = ResourceTexture8
endif

[CommandListBindTexturesComponent4]
run = CommandListSaveSlots
if (ps-t0 == 1718.3) && (ps-t1 == 1718.3)
    ps-t0 = ResourceTexture16
elif (ps-t0 == 1718.3) && (ps-t3 == 1718.3)
    ps-t0 = ResourceTexture13
    if $skin == 0
        ps-t1 = ResourceTexture14
        ps-t2 = ResourceTexture17
        ps-t3 = ResourceTexture16
    else
        ps-t1 = ResourceTexture14B
        ps-t2 = ResourceTexture17
        ps-t3 = ResourceTexture16B
    endif
endif

[TextureOverrideComponent2]
hash = 49ea4558
match_first_index = 42036
if $mod_enabled
    run = CommandListBindTexturesComponent2
    drawindexed = 3, 0, 0
    run = CommandListRestoreTextures
endif

[TextureOverrideComponent4]
hash = 49ea4558
match_first_index = 110010
if $mod_enabled
    run = CommandListBindTexturesComponent4
    drawindexed = 3, 3, 0
    run = CommandListRestoreTextures
endif
"#;
        fs::write(tmp.join("mod.ini"), ini).unwrap();

        // $heels has a key but nothing in this mod reads it
        let found = mod_options(&tmp).unwrap();
        let names: Vec<&str> = found.options.iter().map(|o| o.name.as_str()).collect();
        assert_eq!((names, found.unusable), (vec!["$skin"], 1));
        assert_eq!(found.options[0].values, [0.0, 1.0]);

        // Switched by a menu: no key and not saved. $wet only shows on the second kind of shoes.
        let menu = ini
            .replacen("[Constants]", "[Constants]\n; 鞋子\nglobal $part_1 = 1\n\n; 打濕\nglobal persist $wet = 0\n", 1)
            .replace(
                "    drawindexed = 3, 3, 0\n",
                "    if $part_1 == 1\n        drawindexed = 3, 3, 0\n    elif $part_1 == 2\n        if $wet\n            \
                 ps-t3 = ResourceTexture8\n        endif\n        drawindexed = 3, 2, 0\n    endif\n",
            );
        assert!(menu.contains("$part_1 == 2"));
        // $inner is only a constant of the author, nothing ever sets it
        let menu = menu.replacen("[Constants]", "[Constants]\nglobal $inner = 1\n", 1)
            + "\n[CommandListMenu]\n$part_1 = $part_1 + 1\n[TextureOverrideExtra]\nmatch_first_index = 110010\nif $inner\n    drawindexed = 3, 1, 0\nendif\n";
        fs::write(tmp.join("mod.ini"), menu).unwrap();
        let found = mod_options(&tmp).unwrap();
        assert!(!found.options.iter().any(|o| o.name == "$inner"));
        let shoes = found.options.iter().find(|o| o.name == "$part_1").unwrap();
        assert_eq!((shoes.label.as_str(), shoes.default), ("鞋子", 1.0));
        assert_eq!(shoes.values, [0.0, 1.0, 2.0]);
        let wet = found.options.iter().find(|o| o.name == "$wet").unwrap();
        assert_eq!(wet.needs, Some(("$part_1".to_string(), 2.0)));
        fs::write(tmp.join("mod.ini"), ini).unwrap();

        let mut found = Vec::new();
        parse_toggles_from_ini_text(
            "[Constants]\nglobal persist $size = 3\nglobal persist $style = 2\nglobal persist $ring = 0\nglobal persist $coat = 1\n\
             [KeyStyle]\n$style = 1,2\n$ring = 0,1,1\n",
            &mut found,
        );
        let listed: Vec<(&str, &[f64])> =
            found.iter().map(|t| (t.name.as_str(), t.values.as_slice())).collect();
        assert_eq!(
            listed,
            [("$style", &[1.0, 2.0][..]), ("$ring", &[0.0, 1.0]), ("$coat", &[0.0, 1.0])]
        );

        let mut layered = Vec::new();
        parse_toggles_from_ini_text(
            "[Constants]\nglobal persist $siwa = 0\nglobal persist $xiezi = 1\nglobal persist $tui0 = 0\nglobal persist $xiezi0 = 0\nglobal persist $BoobsSize = 0\n\
             [CommandListSetBoobsSize]\n$\\WWMIv1\\shapekey_value = $BoobsSize\n\
             [Present]\nif $siwa == 0 && $xiezi == 1\n$tui0 = 1\n$xiezi0 = 1\nelif $siwa == 2 && $xiezi == 0\n$tui0 = 0\n$xiezi0 = 0\nendif\n",
            &mut layered,
        );
        let layered_names: Vec<&str> = layered.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(layered_names, ["$siwa", "$xiezi"]);
        assert_eq!(layered[0].values, vec![0.0, 1.0, 2.0]);
        assert!(is_effect_tex_binding("ps-t18", "ResourceTexture1"));
        assert!(is_effect_tex_binding("ps-t4", "ResourceCutoutMask"));
        assert!(!is_effect_tex_binding("ps-t3", "ResourceDiffuse"));

        // Names and comments in other languages must not stop the program.
        let env = HashMap::from([("$x".to_string(), 1.0), ("$裙子".to_string(), 2.0)]);
        assert!(eval_ini_cond("$x == 1 && $裙子 == 2", &env));
        assert!(eval_ini_cond("$x === 1 ; 裙子", &env));
        assert_eq!(eval_ini_num("$裙子", &env), Some(2.0));

        let parsed = parse_wwmi_mod_folder(&tmp, None).expect("rfx-less ini should parse");
        assert_eq!(parsed.draws.len(), 2);
        assert!(parsed.draws[0].textures["ps-t1"].abs_path.ends_with("Components-2 t=f6057058.dds"));
        assert!(parsed.draws[1].textures["ps-t0"].abs_path.ends_with("Components-4 t=4d049436.dds"));
        assert!(parsed.draws[1].textures["ps-t1"].abs_path.ends_with("Components-4 t=6ea807cd.dds"));
        assert!(parsed.draws[1].textures["ps-t2"].abs_path.ends_with("Components-4 t=dcd47e39.dds"));
        assert!(parsed.draws[1].textures["ps-t3"].abs_path.ends_with("Components-4 t=c7f6a9e9.dds"));

        let mut ov = HashMap::new();
        ov.insert("$skin".to_string(), 1.0);
        let parsed_b = parse_wwmi_mod_folder(&tmp, Some(&ov)).expect("skin=1 ini should parse");
        assert!(parsed_b.draws[1].textures["ps-t3"].abs_path.ends_with("Components-4 t=c7f6a9e9 B.dds"));

        // Companion `mod-LOD.ini` with its own `Position-LOD.buf` must never merge onto `mod.ini`,
        // while a non-LOD helper `.ini` (`keys.ini`) without a conflicting mesh buffer stays kept.
        fs::write(tmp.join("Meshes").join("Position-LOD.buf"), vec![0u8; 24]).unwrap();
        fs::write(
            tmp.join("mod-LOD.ini"),
            "[TextureOverrideLOD]\nmatch_first_index = 0\ndrawindexed = 3, 0, 0\n\
             [ResourcePositionBuffer]\nfilename = Meshes/Position-LOD.buf\n",
        )
        .unwrap();
        fs::write(tmp.join("keys.ini"), "[Constants]\nglobal persist $extra = 1\n").unwrap();
        let (_, chosen_inis) = select_active_mod_root_and_inis(&tmp);
        let chosen_names: Vec<String> = chosen_inis
            .iter()
            .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(str::to_string))
            .collect();
        assert!(chosen_names.contains(&"mod.ini".to_string()));
        assert!(chosen_names.contains(&"keys.ini".to_string()));
        assert!(!chosen_names.contains(&"mod-LOD.ini".to_string()));

        // `RyuNeutralRegion.dds` (`4x4` linear RGBA8_UNORM) must classify as `region_id` so the
        // base character's clothed `Down_RGID.dds` never bleeds metallic patches onto bare legs.
        let ryu_reg_probe = DdsProbe {
            width: 4,
            height: 4,
            dxgi: 28,
            is_srgb: false,
            comp_indices: None,
            is_author_modified: true,
            is_rg_normal: false,
            is_flat_mask: false,
            is_zero_alpha_gray_id: false,
            is_zero_alpha_color_mask: false,
            dhash: None,
            thumb: None,
        };
        assert_eq!(
            classify_dds_probe(Some(&ryu_reg_probe), "RyuNeutralRegion", "down", ""),
            "region_id"
        );
        assert_eq!(
            classify_dds_probe(Some(&ryu_reg_probe), "NeutralMask4x4", "down", ""),
            "type_mask"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tedom_commandlist_toggles_propagate_across_components_and_extract_hotkeys() {
        let tmp = std::env::temp_dir().join(format!("wai_tedom_toggle_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("Meshes")).unwrap();
        fs::write(tmp.join("Meshes/Position.buf"), vec![0u8; 12 * 12]).unwrap();
        fs::write(tmp.join("Meshes/Blend.buf"), vec![0u8; 12 * 8]).unwrap();
        fs::write(
            tmp.join("Meshes/Index.buf"),
            (0..12u32).flat_map(u32::to_le_bytes).collect::<Vec<u8>>(),
        )
        .unwrap();

        let ini = "\
[Constants]
global persist $shoetoggle = 0
global persist $nude = 0
global persist $shoesL = 0
global persist $barefeet = 0
global persist $bunnyears = 0
global persist $in_menu = 0

[KeyMenuClick]
key = VK_LBUTTON
$in_menu = 0,1

[KeyBunny]
key = alt 1
$bunnyears = 0,1

[KeyShoe]
key = no_modifiers 8
$shoetoggle = 0,1,2

[KeyNude]
key = no_modifiers 5
$nude = 0,1,2

[CommandListTedomToggle]
if $shoetoggle == 0
    $shoesL = 1
    $barefeet = 0
elif $shoetoggle == 1
    $shoesL = 0
    $barefeet = 1
elif $shoetoggle == 2
    $shoesL = 1
    $barefeet = 1
endif

[TextureOverrideComponent0]
hash = 592add5c
match_first_index = 0
run = CommandListTedomToggle
if $shoesL == 1
    ; Draw Component 0 shoes
    drawindexed = 3, 0, 0
endif
if $bunnyears == 1
    ; Draw Component 0 bunnyears
    drawindexed = 3, 3, 0
endif

[TextureOverrideComponent3]
hash = 592add5c
match_first_index = 100
if $barefeet == 1
    ; Draw Component 3 barefeet
    drawindexed = 3, 6, 0
endif
if $nude == 0
    ; Draw Component 3 pantsu
    drawindexed = 3, 9, 0
elif $nude == 1
    ; Draw Component 3 nude
    drawindexed = 6, 6, 0
elif $nude == 2
    ; Draw Component 3 nude
    drawindexed = 6, 6, 0
endif

[ResourcePos]
filename = Meshes/Position.buf
[ResourceBlend]
filename = Meshes/Blend.buf
[ResourceIdx]
filename = Meshes/Index.buf
";
        fs::write(tmp.join("mod.ini"), ini).unwrap();

        let opts = mod_options(&tmp).unwrap();
        let names: Vec<&str> = opts.options.iter().map(|o| o.name.as_str()).collect();
        // Derived child switches (`$shoesL`, `$barefeet`) and mouse-click menu (`$in_menu`) are hidden,
        // while real hotkeys sort in natural order: `5` ($nude), `8` ($shoetoggle), `Alt+1` ($bunnyears).
        assert_eq!(names, ["$nude", "$shoetoggle", "$bunnyears"]);
        assert_eq!(opts.options[0].hotkey, "5");
        assert_eq!(opts.options[0].values, [0.0, 1.0]);
        assert_eq!(opts.options[1].hotkey, "8");
        assert_eq!(opts.options[1].value_hints, ["shoes", "barefeet", "shoes+barefeet"]);
        assert_eq!(opts.options[2].hotkey, "Alt+1");

        // When importing with `$shoetoggle = 1`, Component3 must draw `barefeet`!
        let ov = HashMap::from([("$shoetoggle".to_string(), 1.0)]);
        let parsed = parse_wwmi_mod_folder(&tmp, Some(&ov)).unwrap();
        let drawn_labels: Vec<&str> = parsed.draws.iter().map(|d| d.mesh_label.as_str()).collect();
        assert!(drawn_labels.contains(&"Component 3 barefeet"), "{drawn_labels:?}");
        assert!(!drawn_labels.contains(&"Component 0 shoes"), "{drawn_labels:?}");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_ref_typos_jpg_textures_and_customshader_transparency() {
        let tmp = std::env::temp_dir().join(format!("wai_trans_typo_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("Meshes")).unwrap();
        fs::create_dir_all(tmp.join("Textures")).unwrap();
        fs::write(tmp.join("Meshes/Position.buf"), vec![0u8; 6 * 12]).unwrap();
        fs::write(tmp.join("Meshes/Blend.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(
            tmp.join("Meshes/Index.buf"),
            (0..6u32).flat_map(u32::to_le_bytes).collect::<Vec<u8>>(),
        )
        .unwrap();
        fs::write(tmp.join("Textures/c=0 t=11112222.dds"), b"DDS ").unwrap();
        // Minimal 1x1 grayscale SOF0 JPEG
        fs::write(
            tmp.join("Textures/faf5e483-R8_UNORM.jpg"),
            [0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x02, 0x00, 0x02, 0x00, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9],
        )
        .unwrap();

        let ini = "\
[Constants]
global persist $transparent = 0

[KeyTransparent]
key = 6
$transparent = 0,1

[ResourcePos]
filename = Meshes/Position.buf
[ResourceBlend]
filename = Meshes/Blend.buf
[ResourceIdx]
filename = Meshes/Index.buf
[ResourceTex0]
filename = Textures/c=0 t=11112222.dds
[ResourceTex2]
filename = Textures/faf5e483-R8_UNORM.jpg

[CustomShaderTransparencyClothes]
blend = ADD BLEND_FACTOR INV_BLEND_FACTOR
blend_factor[0] = 0.3
blend_factor[1] = 0.3
blend_factor[2] = 0.3
blend_factor[3] = 1
drawindexed = 3, 0, 0

[TextureOverrideComponent0]
hash = 592add5c
match_first_index = 0
ps-t1 = rref ResourceTex0
ps-t2 = s= ref ResourceTex2
if $transparent == 0
    ; Draw Component 0 clothes
    drawindexed = 3, 0, 0
elif $transparent == 1
    run = CustomShaderTransparencyClothes
endif
drawindexed = 3, 3, 0
";
        fs::write(tmp.join("mod.ini"), ini).unwrap();

        let opts = mod_options(&tmp).unwrap();
        assert_eq!(opts.options.len(), 1);
        assert_eq!(opts.options[0].name, "$transparent");
        assert_eq!(opts.options[0].hotkey, "6");

        let ov = HashMap::from([("$transparent".to_string(), 1.0)]);
        let parsed = parse_wwmi_mod_folder(&tmp, Some(&ov)).unwrap();
        assert_eq!(parsed.draws.len(), 2);
        assert_eq!(parsed.draws[0].opacity, Some(0.3));
        assert_eq!(parsed.draws[1].opacity, None);
        assert!(parsed.draws[0].textures.contains_key("ps-t1"));
        assert!(parsed.draws[0].textures.contains_key("ps-t2"));

        let pr_jpg = probe_dds(&tmp.join("Textures/faf5e483-R8_UNORM.jpg")).unwrap();
        assert_eq!((pr_jpg.width, pr_jpg.height, pr_jpg.dxgi, pr_jpg.is_srgb), (512, 512, 61, false));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn variant_uv_guard_catches_unported_foliage_without_flagging_bukkake_or_blood() {
        // 8x8 atlas; 64 vertices mapped at u=0.25, v=0.75 (half-float 0x3400 = 0.25, 0x3A00 = 0.75)
        let mut texcoords = Vec::with_capacity(64 * 16);
        let raw_slice: Vec<usize> = (0..64).collect();
        for _ in 0..64 {
            texcoords.extend_from_slice(&0x3400u16.to_le_bytes());
            texcoords.extend_from_slice(&0x3A00u16.to_le_bytes());
            texcoords.extend_from_slice(&[0u8; 12]);
        }
        let mk_tex = |rgba: [u8; 4]| -> (u32, u32, Vec<u8>) {
            let mut v = Vec::with_capacity(8 * 8 * 4);
            for _ in 0..64 {
                v.extend_from_slice(&rgba);
            }
            (8, 8, v)
        };
        let white_lace = mk_tex([252, 248, 253, 102]);
        let unported_green_leaf = mk_tex([167, 228, 47, 255]);
        let bukkake_skin = mk_tex([246, 224, 214, 255]);
        let blood_damage = mk_tex([190, 38, 42, 255]);

        assert!(is_uv_island_unported_in_variant(
            &unported_green_leaf,
            &white_lace,
            &raw_slice,
            &texcoords,
        ));
        assert!(!is_uv_island_unported_in_variant(
            &bukkake_skin,
            &white_lace,
            &raw_slice,
            &texcoords,
        ));
        assert!(!is_uv_island_unported_in_variant(
            &blood_damage,
            &white_lace,
            &raw_slice,
            &texcoords,
        ));
    }

    #[test]
    fn rescale_existing_clips_scales_non_1to1_translations_idempotently() {
        let tmp = std::env::temp_dir().join(format!("wai_clip_scale_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let skel_dir = tmp.join("skeletons");
        let clips_dir = tmp.join("clips");
        fs::create_dir_all(&skel_dir).unwrap();
        fs::create_dir_all(&clips_dir).unwrap();
        fs::write(
            tmp.join("library.json"),
            r#"{"clips":[{"id":"c1","character":"short_aem","paired_1to1":false},{"id":"c2","character":"short_aem","paired_1to1":true}]}"#,
        )
        .unwrap();
        fs::write(
            clips_dir.join("c1.json"),
            r#"{"tracks":{"Bip001Pelvis":{"translation":[[4.0,0.0,-12.0]]}}}"#,
        )
        .unwrap();
        fs::write(
            clips_dir.join("c2.json"),
            r#"{"tracks":{"Bip001Pelvis":{"translation":[[4.0,0.0,-12.0]]}}}"#,
        )
        .unwrap();

        rescale_existing_clips_for_character(&skel_dir, "short_aem", 1.0, 0.75);
        let c1: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(clips_dir.join("c1.json")).unwrap()).unwrap();
        let c2: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(clips_dir.join("c2.json")).unwrap()).unwrap();
        assert_eq!(
            c1["tracks"]["Bip001Pelvis"]["translation"][0],
            serde_json::json!([3.0, 0.0, -9.0])
        );
        assert_eq!(
            c2["tracks"]["Bip001Pelvis"]["translation"][0],
            serde_json::json!([4.0, 0.0, -12.0])
        );

        // Same scale on re-import is a no-op.
        rescale_existing_clips_for_character(&skel_dir, "short_aem", 0.75, 0.75);
        let c1_again: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(clips_dir.join("c1.json")).unwrap()).unwrap();
        assert_eq!(
            c1_again["tracks"]["Bip001Pelvis"]["translation"][0],
            serde_json::json!([3.0, 0.0, -9.0])
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn repair_imported_rig_weights_smooths_skipped_spine_and_knee_twist() {
        let mk_bone = |index: usize, name: &str, parent: i32, pos: [f64; 3]| BoneJson {
            index: Some(index),
            name: name.to_string(),
            parent,
            bind_matrix_cm: [
                [1.0, 0.0, 0.0, pos[0]],
                [0.0, 1.0, 0.0, pos[1]],
                [0.0, 0.0, 1.0, pos[2]],
            ],
        };
        let bones = vec![
            mk_bone(0, "Bip001Pelvis", -1, [0.0, 0.0, 63.0]),
            mk_bone(1, "Bip001Spine", 0, [0.0, 0.0, 69.0]),
            mk_bone(2, "Bip001Spine1", 1, [0.0, 0.0, 77.0]),
            mk_bone(3, "Bip001Spine2", 2, [0.0, 0.0, 86.0]),
            mk_bone(4, "Bip001LThigh", 0, [6.0, -1.0, 64.0]),
            mk_bone(5, "Bip001LCalf", 4, [6.0, -2.0, 36.0]),
            mk_bone(6, "Bip001LThighTwist", 4, [6.0, -1.0, 64.0]),
            mk_bone(7, "Bip001LThighTwist1", 6, [6.0, -1.5, 50.0]),
            mk_bone(8, "Bip001_L_Knee_F", 5, [6.0, -2.0, 36.0]),
            mk_bone(9, "Bip001_L_Knee_B", 5, [6.0, -2.0, 36.0]),
            mk_bone(10, "Bip001_L_Calf", 5, [6.0, -2.0, 36.0]),
        ];
        // 4 waist vertices skipping Bip001Spine (0 -> 2 directly) + 4 lower-thigh/knee vertices using ThighTwist (6)
        let pos_cm = vec![
            [0.0, -6.0, 72.0],
            [2.0, -6.0, 73.0],
            [-2.0, -6.0, 74.0],
            [0.0, -6.0, 75.0],
            [6.0, -7.5, 42.0],
            [6.0, -7.5, 40.0],
            [6.0, -8.0, 36.0], // anterior patella 50/50 knee blend
            [6.0, -7.5, 34.0],
        ];
        let mut joints4 = vec![
            [0, 2, 0, 0],
            [0, 2, 0, 0],
            [0, 2, 0, 0],
            [0, 2, 0, 0],
            [6, 0, 0, 0],
            [6, 0, 0, 0],
            [6, 10, 0, 0],
            [10, 6, 0, 0],
        ];
        let mut weights4 = vec![
            [180.0, 75.0, 0.0, 0.0],
            [140.0, 115.0, 0.0, 0.0],
            [100.0, 155.0, 0.0, 0.0],
            [60.0, 195.0, 0.0, 0.0],
            [255.0, 0.0, 0.0, 0.0],
            [255.0, 0.0, 0.0, 0.0],
            [128.0, 127.0, 0.0, 0.0],
            [180.0, 75.0, 0.0, 0.0],
        ];

        repair_imported_rig_weights(&pos_cm, &mut joints4, &mut weights4, &bones);

        // Waist vertex at Z=73 cm must now give significant weight to Bip001Spine (bone 1)
        let w_spine_73: f32 = joints4[1]
            .iter()
            .zip(&weights4[1])
            .filter(|(&j, _)| j == 1)
            .map(|(_, &w)| w)
            .sum();
        assert!(
            w_spine_73 > 100.0,
            "expected Bip001Spine to receive smoothed waist weight, got {w_spine_73}"
        );

        // Patella vertex (idx 6) must shed ThighTwist (bone 6) in favor of Bip001LThigh (bone 4) + Bip001_L_Knee_F (bone 8)
        let w_twist_knee: f32 = joints4[6]
            .iter()
            .zip(&weights4[6])
            .filter(|(&j, _)| j == 6)
            .map(|(_, &w)| w)
            .sum();
        let w_kneef: f32 = joints4[6]
            .iter()
            .zip(&weights4[6])
            .filter(|(&j, _)| j == 8)
            .map(|(_, &w)| w)
            .sum();
        assert!(w_twist_knee < 1.0, "expected ThighTwist removed from knee, got {w_twist_knee}");
        assert!(w_kneef > 150.0, "expected Knee_F volume weight on patella, got {w_kneef}");
    }

    fn write_min_wwmi_mesh(dir: &Path) {
        let meshes = dir.join("Meshes");
        fs::create_dir_all(&meshes).unwrap();
        fs::write(meshes.join("Position.buf"), vec![0u8; 6 * 12]).unwrap();
        fs::write(meshes.join("Blend.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(meshes.join("Vector.buf"), vec![0u8; 6 * 8]).unwrap();
        fs::write(meshes.join("TexCoord.buf"), vec![0u8; 6 * 16]).unwrap();
        fs::write(meshes.join("Index.buf"), vec![0u8; 6 * 4]).unwrap();
    }

    fn min_toggle_ini(constants: &str, draws: &str) -> String {
        format!(
            "[Constants]\n\
             global $mod_enabled = 0\n\
             {constants}\n\
             [ResourcePositionBuffer]\nfilename = Meshes/Position.buf\n\
             [ResourceBlendBuffer]\nstride = 8\nfilename = Meshes/Blend.buf\n\
             [ResourceVectorBuffer]\nfilename = Meshes/Vector.buf\n\
             [ResourceTexCoordBuffer]\nfilename = Meshes/TexCoord.buf\n\
             [ResourceIndexBuffer]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n\
             [TextureOverrideComponent0]\nhash = deadbeef\nmatch_first_index = 0\n\
             if $mod_enabled\n{draws}\nendif\n"
        )
    }

    #[test]
    fn clothing_checkbox_shown_value_follows_draw_polarity_not_raw_one() {
        let tmp = std::env::temp_dir().join(format!("wai_toggle_polarity_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        write_min_wwmi_mesh(&tmp);

        // Hide-on-1: default 1 keeps the dress. Checked must mean value 1.
        fs::write(
            tmp.join("mod.ini"),
            min_toggle_ini(
                "global persist $dress = 1\n",
                "    ; Draw Component 0 body\n\
                     drawindexed = 3, 0, 0\n\
                     if $dress == 1\n\
                     ; Draw Component 0 dress\n\
                     drawindexed = 3, 3, 0\n\
                     endif\n",
            ),
        )
        .unwrap();
        let hide_on_one = mod_options(&tmp).unwrap();
        let dress = hide_on_one.options.iter().find(|o| o.name == "$dress").unwrap();
        assert_eq!(dress.default, 1.0);
        assert_eq!(dress.shown_value, Some(1.0));
        assert_eq!(hide_on_one.nude_preset.get("$dress").copied(), Some(0.0));

        // Hide-on-0: default 0 keeps the dress. Checked must mean value 0, and nude writes 1.
        fs::write(
            tmp.join("mod.ini"),
            min_toggle_ini(
                "global persist $dress = 0\n\
                 global persist $top = 0\n",
                "    ; Draw Component 0 body\n\
                     drawindexed = 3, 0, 0\n\
                     if $dress == 0\n\
                     ; Draw Component 0 dress\n\
                     drawindexed = 3, 3, 0\n\
                     endif\n\
                     if $top == 0\n\
                     ; Draw Component 0 top\n\
                     drawindexed = 3, 6, 0\n\
                     endif\n\
                     if $panty == 0\n\
                     ; Draw Component 0 panties\n\
                     drawindexed = 3, 9, 0\n\
                     endif\n",
            ),
        )
        .unwrap();
        let hide_on_zero = mod_options(&tmp).unwrap();
        let dress = hide_on_zero.options.iter().find(|o| o.name == "$dress").unwrap();
        let top = hide_on_zero.options.iter().find(|o| o.name == "$top").unwrap();
        let panty = hide_on_zero
            .options
            .iter()
            .find(|o| o.name == "$panty")
            .expect("undeclared $panty == 0 draw should still be a toggle");
        assert_eq!((dress.default, dress.shown_value), (0.0, Some(0.0)));
        assert_eq!((top.default, top.shown_value), (0.0, Some(0.0)));
        assert_eq!((panty.default, panty.shown_value), (0.0, Some(0.0)));
        assert_eq!(hide_on_zero.nude_preset.get("$dress").copied(), Some(1.0));
        assert_eq!(hide_on_zero.nude_preset.get("$top").copied(), Some(1.0));
        assert_eq!(hide_on_zero.nude_preset.get("$panty").copied(), Some(1.0));

        // Menu mapping: checked iff current == shown_value. Nude therefore unchecks clothing,
        // and unchecking a shown-at-0 switch writes 1, which keeps the piece hidden.
        for opt in [&dress, &top, &panty] {
            let shown = opt.shown_value.unwrap();
            let default_checked = (opt.default - shown).abs() < 1e-6;
            assert!(default_checked, "{} should start checked while the piece is on", opt.name);
            let nude = hide_on_zero.nude_preset[&opt.name];
            let nude_checked = (nude - shown).abs() < 1e-6;
            assert!(!nude_checked, "{} should be unchecked in the nude preset", opt.name);
            let unchecked_writes = if shown == 0.0 { 1.0 } else { 0.0 };
            assert_eq!(unchecked_writes, 1.0);
        }

        let dressed = parse_wwmi_mod_folder(&tmp, None).unwrap();
        let nude_vars = HashMap::from([
            ("$dress".to_string(), 1.0),
            ("$top".to_string(), 1.0),
            ("$panty".to_string(), 1.0),
        ]);
        let nude = parse_wwmi_mod_folder(&tmp, Some(&nude_vars)).unwrap();
        assert!(dressed.draws.len() > nude.draws.len());
        let inverted = HashMap::from([
            ("$dress".to_string(), 0.0),
            ("$top".to_string(), 0.0),
            ("$panty".to_string(), 0.0),
        ]);
        let restored = parse_wwmi_mod_folder(&tmp, Some(&inverted)).unwrap();
        assert_eq!(restored.draws.len(), dressed.draws.len());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn swap_toggle_nude_hides_every_clothing_mesh_it_can_draw() {
        let tmp = std::env::temp_dir().join(format!("wai_toggle_swap_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        write_min_wwmi_mesh(&tmp);

        // Authored 0/1 both draw clothing. Value 2 matches neither `==` and hides both.
        fs::write(
            tmp.join("mod.ini"),
            min_toggle_ini(
                "global persist $top = 0\n",
                "    ; Draw Component 0 body\n\
                     drawindexed = 3, 0, 0\n\
                     if $top == 0\n\
                     ; Draw Component 0 top\n\
                     drawindexed = 3, 3, 0\n\
                     endif\n\
                     if $top == 1\n\
                     ; Draw Component 0 lingerie\n\
                     drawindexed = 6, 6, 0\n\
                     endif\n",
            ),
        )
        .unwrap();
        let swapped = mod_options(&tmp).unwrap();
        let top = swapped.options.iter().find(|o| o.name == "$top").unwrap();
        assert!(
            top.values.iter().any(|v| (*v - 2.0).abs() < 1e-6),
            "swap should expose the value that hides both meshes, values={:?}",
            top.values
        );
        assert_eq!(swapped.nude_preset.get("$top").copied(), Some(2.0));
        let nude_vars = HashMap::from([("$top".to_string(), 2.0)]);
        let nude = parse_wwmi_mod_folder(&tmp, Some(&nude_vars)).unwrap();
        let labels: Vec<String> = nude.draws.iter().map(|d| d.mesh_label.to_ascii_lowercase()).collect();
        assert!(labels.iter().any(|l| l.contains("body")));
        assert!(!labels.iter().any(|l| l.contains("top")));
        assert!(!labels.iter().any(|l| l.contains("lingerie")));

        // Else keeps a clothing mesh at every value, so nude keeps the smaller mesh.
        fs::write(
            tmp.join("mod.ini"),
            min_toggle_ini(
                "global persist $top = 0\n",
                "    ; Draw Component 0 body\n\
                     drawindexed = 3, 0, 0\n\
                     if $top == 0\n\
                     ; Draw Component 0 top\n\
                     drawindexed = 3, 3, 0\n\
                     else\n\
                     ; Draw Component 0 lingerie\n\
                     drawindexed = 6, 6, 0\n\
                     endif\n",
            ),
        )
        .unwrap();
        let stuck = mod_options(&tmp).unwrap();
        let nude_top = stuck.nude_preset.get("$top").copied().unwrap_or(0.0);
        assert_eq!(nude_top, 0.0, "no value hides both meshes, so keep the smaller top");
        let stuck_nude = parse_wwmi_mod_folder(
            &tmp,
            Some(&HashMap::from([("$top".to_string(), nude_top)])),
        )
        .unwrap();
        let stuck_labels: Vec<String> = stuck_nude
            .draws
            .iter()
            .map(|d| d.mesh_label.to_ascii_lowercase())
            .collect();
        assert!(stuck_labels.iter().any(|l| l.contains("top")));
        assert!(!stuck_labels.iter().any(|l| l.contains("lingerie")));

        let _ = fs::remove_dir_all(&tmp);
    }

    fn assert_toggle_mod_polarity(source: &Path, clothing: &[&str]) {
        let found = mod_options_from_source(source).unwrap();
        assert!(
            !found.options.is_empty(),
            "{} should expose clothing toggles",
            source.display()
        );
        for name in clothing {
            let opt = found
                .options
                .iter()
                .find(|o| o.name.eq_ignore_ascii_case(name))
                .unwrap_or_else(|| panic!("{} missing {name} in {:?}", source.display(), found.options.iter().map(|o| &o.name).collect::<Vec<_>>()));
            let nude = found.nude_preset.get(&opt.name).copied().unwrap_or(opt.default);
            if let Some(shown) = opt.shown_value {
                assert!(
                    (nude - shown).abs() > 1e-6,
                    "{name}: nude preset {nude} should hide the piece (shown_value {shown})"
                );
            } else {
                assert!(
                    opt.values.iter().any(|v| (*v - nude).abs() < 1e-6),
                    "{name}: swap nude value {nude} should be one of {:?}",
                    opt.values
                );
            }
        }
        let (root, _guard) = open_mod(source).unwrap();
        let defaults = parse_wwmi_mod_folder(&root, None).unwrap();
        let nude_vars: HashMap<String, f64> = found.nude_preset.clone().into_iter().collect();
        let nude = parse_wwmi_mod_folder(&root, Some(&nude_vars)).unwrap();
        assert!(
            nude.draws.len() < defaults.draws.len(),
            "{} nude preset should drop clothing draws ({} -> {})",
            source.display(),
            defaults.draws.len(),
            nude.draws.len()
        );
        // Putting a clothing switch back to its shown value restores that piece.
        // Skip swaps such as `$top` (outfit <-> lingerie), which change the mesh without
        // changing the draw count.
        for opt in found.options.iter().filter(|o| {
            clothing.iter().any(|n| o.name.eq_ignore_ascii_case(n))
        }) {
            let Some(shown) = opt.shown_value else { continue };
            let mut restored = nude_vars.clone();
            restored.insert(opt.name.clone(), shown);
            let back = parse_wwmi_mod_folder(&root, Some(&restored)).unwrap();
            if back.draws.len() > nude.draws.len() {
                return;
            }
        }
        panic!(
            "{} restoring a clothing toggle to its shown value should restore draws",
            source.display()
        );
    }

    #[test]
    fn cartethyia_and_denia_toggle_menus_match_visible_clothing() {
        let cart = PathBuf::from(r"X:\Downloads\models\daisymeow_cartethyia_nyx_-_simple_toggle.zip");
        if cart.is_file() {
            assert_toggle_mod_polarity(
                &cart,
                &[
                    "$dress",
                    "$top",
                    "$stockings",
                    "$cape",
                    "$shoulder",
                    "$anklet",
                    "$back",
                    "$front",
                    "$panty",
                    "$heels",
                    "$armor",
                    "$dressacc",
                ],
            );
            let found = mod_options_from_source(&cart).unwrap();
            for keep in ["$hair", "$makeup"] {
                let opt = found
                    .options
                    .iter()
                    .find(|o| o.name.eq_ignore_ascii_case(keep))
                    .unwrap_or_else(|| panic!("Cartethyia missing {keep}"));
                let nude = found.nude_preset.get(&opt.name).copied().unwrap_or(opt.default);
                assert_eq!(
                    nude, opt.default,
                    "{keep} should stay at the author default in the nude preset"
                );
            }
            assert!(
                found.options.iter().any(|o| o.name.eq_ignore_ascii_case("$panty")),
                "Cartethyia panty is gated by an undeclared var and should still appear"
            );
            assert!(
                found.options.iter().any(|o| o.name.eq_ignore_ascii_case("$heels")),
                "Cartethyia heels are gated by an undeclared var and should still appear"
            );
            let top = found
                .options
                .iter()
                .find(|o| o.name.eq_ignore_ascii_case("$top"))
                .expect("Cartethyia $top");
            let nude_top = found.nude_preset.get("$top").copied().unwrap_or(top.default);
            let (root, _guard) = open_mod(&cart).unwrap();
            let nude_vars: HashMap<String, f64> = found.nude_preset.clone().into_iter().collect();
            let nude = parse_wwmi_mod_folder(&root, Some(&nude_vars)).unwrap();
            let labels: Vec<String> = nude
                .draws
                .iter()
                .map(|d| d.mesh_label.to_ascii_lowercase())
                .collect();
            let top_on = labels.iter().any(|l| l.contains("top") && !l.contains("stocking"));
            let lingerie_on = labels.iter().any(|l| l.contains("lingerie"));
            assert_eq!(nude_top, 2.0, "Cartethyia $top==0 draws the top and $top==1 draws lingerie; nude uses 2 to hide both");
            assert!(
                !top_on && !lingerie_on,
                "Cartethyia nude $top={nude_top} left top={top_on} lingerie={lingerie_on}; labels={labels:?}"
            );
            assert!(
                labels.iter().any(|l| l.contains("hair")),
                "Cartethyia nude should keep hair"
            );
            assert!(
                labels.iter().any(|l| l.contains("body")),
                "Cartethyia nude should keep body"
            );
        }
        let denia = PathBuf::from(r"X:\Downloads\models\monsoon-deniamodtoggle.zip");
        if denia.is_file() {
            assert_toggle_mod_polarity(&denia, &["$dress", "$shoe", "$bra", "$pants", "$glove"]);
            let found = mod_options_from_source(&denia).unwrap();
            for keep in ["$hand", "$foot"] {
                if let Some(opt) = found.options.iter().find(|o| o.name.eq_ignore_ascii_case(keep)) {
                    let nude = found.nude_preset.get(&opt.name).copied().unwrap_or(opt.default);
                    if let Some(shown) = opt.shown_value {
                        assert_eq!(
                            nude, shown,
                            "{keep} is body and should stay visible in the nude preset"
                        );
                    }
                }
            }
        }
    }
}
