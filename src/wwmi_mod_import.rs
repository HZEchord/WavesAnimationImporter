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
    let comp_indices = dds_component_indices(stem);
    let thash = extract_t_hash_from_name(stem);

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
            return "normal";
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

pub fn classify_dds_role(
    dds_path: &Path,
    res_name: &str,
    comp_kind: &str,
    slot_hint: &str,
) -> &'static str {
    let stem_low = dds_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tag = format!("{} {stem_low}", res_name.to_ascii_lowercase());
    let probe = probe_dds(dds_path);
    classify_dds_probe(probe.as_ref(), &tag, comp_kind, slot_hint)
}

fn dds_component_indices(stem: &str) -> Option<Vec<i32>> {
    let re = Regex::new(r"(?i)(?:components?|part)[\s_\-]*(\d+(?:[\s_\-]+\d+)*)").unwrap();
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
                Tok::Mul | Tok::Div | Tok::Mod => {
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
    let mut probe_text = mod_source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if mod_source.is_dir() {
        for ini in find_mod_ini_files(mod_source).into_iter().take(6) {
            if let Ok(raw) = fs::read(&ini) {
                let lim = raw.len().min(8000);
                probe_text.push('\n');
                probe_text.push_str(&String::from_utf8_lossy(&raw[..lim]).to_ascii_lowercase());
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
                                probe_text.push('\n');
                                probe_text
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

    let pick_either = |a: &'static str, b: &'static str| -> &'static str {
        if existing_ids.contains(a) {
            a
        } else {
            b
        }
    };
    let rover_pick: &str = if probe_text.contains("female") || probe_text.contains("f_") {
        "rover_female"
    } else {
        "rover_male"
    };
    let aliases: [(&str, &str); 31] = [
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
    ];
    for (kw, target) in aliases {
        if probe_text.contains(kw) && existing_ids.contains(target) {
            return Some(target.to_string());
        }
    }
    if probe_text.contains("rover") && existing_ids.contains(rover_pick) {
        return Some(rover_pick.to_string());
    }
    if probe_text.contains("yangyang") && existing_ids.contains("yangyang") {
        return Some("yangyang".to_string());
    }

    for &(raw_k, (cid, _)) in KNOWN_FMODEL_NAMES {
        if raw_k.len() >= 4 && probe_text.contains(raw_k) && existing_ids.contains(cid) {
            return Some(cid.to_string());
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
    res_low.contains("cutoutmask") || res_low.contains("fxmap") || res_low.contains("glowmap")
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
    pub default: f64,
    pub values: Vec<f64>,
    /// Pieces that come or go, to tell what an option without a name is for.
    pub parts: Vec<String>,
    /// Only has an effect together with this setting of another option.
    pub needs: Option<(String, f64)>,
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ModOptions {
    pub options: Vec<ModOption>,
    /// Switches of the mod that change nothing here, such as body sliders, dyes and tattoos that
    /// are worked out while the game runs.
    pub unusable: usize,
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
    // Pieces, pictures bound to them, and pictures that replace one of the game.
    type Look = (BTreeMap<(usize, usize), String>, BTreeSet<String>, BTreeSet<String>);
    // A binding that only goes away is one the mod would blend while the game runs; the import
    // keeps the plain picture then.
    let differs = |a: &Look, b: &Look| a.0 != b.0 || a.2 != b.2 || !b.1.is_subset(&a.1);
    let look = |set: &[(&str, f64)]| -> Result<Look> {
        let vars: HashMap<String, f64> = set.iter().map(|(n, v)| (n.to_string(), *v)).collect();
        let p = parse_wwmi_mod_folder(mod_root, Some(&vars))?;
        let parts =
            p.draws.iter().map(|d| ((d.first_index, d.index_count), d.mesh_label.clone())).collect();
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
    let mut globals: Vec<(String, f64)> = Vec::new();
    for ini in &inis {
        let raw = fs::read(ini)?;
        let text = String::from_utf8_lossy(&raw);
        parse_toggles_from_ini_text(&text, &mut switches);
        compared_values(&text, &mut compared);
        labels.extend(comment_labels(&text));
        for c in text.lines().filter_map(|l| re_const.captures(l.trim())) {
            let name = c[1].to_string();
            if !globals.iter().any(|g| g.0.to_lowercase() == name.to_lowercase()) {
                globals.push((name, c[2].parse().unwrap_or(0.0)));
            }
        }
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
    let mut candidates: Vec<(String, f64, bool, Vec<f64>)> = Vec::new();
    for (name, default) in globals {
        let low = name.to_lowercase();
        if is_internal_wwmi_var(&low) || default.fract() != 0.0 {
            continue;
        }
        let switch = switches.iter().find(|t| t.name.to_lowercase() == low);
        if switch.is_none() && !assigned.contains(&low) {
            continue;
        }
        let Some(seen) = compared.get(&low).cloned().or(switch.map(|_| BTreeSet::new())) else {
            continue;
        };
        let mut values: Vec<f64> =
            seen.iter().filter(|n| (-1..=64).contains(*n)).map(|&n| n as f64).collect();
        values.extend(switch.iter().flat_map(|t| t.values.iter().copied()));
        values.extend([0.0, 1.0]);
        values.sort_by(f64::total_cmp);
        values.dedup();
        values.retain(|v| *v != default);
        candidates.push((name, default, switch.is_some(), values));
    }
    let tried: Vec<Vec<(f64, Look)>> = candidates
        .par_iter()
        .map(|(name, _, _, values)| {
            let values: Vec<f64> = values.iter().copied().filter(|_| in_time()).collect();
            values.into_par_iter().map(|v| Ok((v, look(&[(name, v)])?))).collect::<Result<_>>()
        })
        .collect::<Result<_>>()?;
    for ((name, default, switch, values), tried) in candidates.into_iter().zip(tried) {
        // Several values often look the same, for instance every one that hides a piece.
        let mut looks = vec![(default, base.clone())];
        for (v, r) in tried {
            if !r.0.is_empty() && looks.iter().all(|l| differs(&l.1, &r)) {
                looks.push((v, r));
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
            let gone = base.0.iter().filter(|p| !r.0.contains_key(p.0));
            let added = r.0.iter().filter(|p| !base.0.contains_key(p.0));
            for (_, label) in gone.chain(added) {
                if !label.is_empty() && !parts.contains(label) {
                    parts.push(label.clone());
                }
            }
        }
        let mut values: Vec<f64> = looks.iter().map(|l| l.0).collect();
        values.sort_by(f64::total_cmp);
        let label = labels.get(&name.to_lowercase()).cloned().unwrap_or_default();
        out.options.push(ModOption { name, label, default, values, parts, needs: None });
    }

    // Some only show once another option is set, like the colour of a piece that is off.
    let others: Vec<(String, f64)> = out
        .options
        .iter()
        .flat_map(|o| o.values.iter().filter(|v| **v != o.default).map(|v| (o.name.clone(), *v)))
        .collect();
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
        let label = labels.get(&name.to_lowercase()).cloned().unwrap_or_default();
        let needs = Some(others[k].clone());
        out.options.push(ModOption { name, label, default, values, parts: Vec::new(), needs });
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
    let re_ref_prefix = Regex::new(r"(?i)^(?:ref|copy)\s+").unwrap();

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
            } else if kl.starts_with("ps-t") || kl.starts_with("resource") || kl == "this" {
                let rref = re_ref_prefix.replace(&vl, "").trim().to_string();
                if kl.starts_with("ps-t")
                    && (rref == "null" || rref.starts_with("resourcesaved"))
                {
                    state.textures.remove(&kl);
                } else if let Some(rinfo) = resources.get(&rref) {
                    if rinfo
                        .abs_path
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|e| e.eq_ignore_ascii_case("dds"))
                        .unwrap_or(false)
                    {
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
                                textures: state.textures.clone(),
                            });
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
                } else if p
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| e.eq_ignore_ascii_case("dds"))
                    .unwrap_or(false)
                {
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

/// Every .dds of the mod, also in folders that are not imported: unchanged copies there show
/// what a texture was before the author edited it.
fn all_dds_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for p in fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|e| e.eq_ignore_ascii_case("dds")).unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Writes `<name>_opaque.dds` next to a texture and returns its name.
fn opaque_copy(tex_dir: &Path, name: &str) -> Result<String> {
    let out = format!("{}_opaque.dds", name.trim_end_matches(".dds"));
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
        // Textures the .ini binds to a part itself: more certain than the list in a file name.
        let mut bound: HashMap<PathBuf, BTreeSet<usize>> = HashMap::new();
        for d in &parsed.draws {
            let Some(part) = part_of_draw(d) else { continue };
            for (slot, tex) in d.textures.iter().filter(|(slot, t)| {
                slot.as_str() != "this" && !is_effect_tex_binding(slot, &t.name)
            }) {
                let _ = slot;
                bound.entry(canon(&tex.abs_path)).or_default().insert(part);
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
    let bones: Vec<BoneJson> = serde_json::from_value(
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
        // Pictures of an earlier import under the same name must not mix with the new ones.
        for p in fs::read_dir(&tex_dir)?.flatten().map(|e| e.path()) {
            if p.extension().map(|e| e.eq_ignore_ascii_case("dds")).unwrap_or(false) {
                let _ = fs::remove_file(p);
            }
        }
    }
    let mut copied_dds: HashMap<PathBuf, String> = HashMap::new();
    let mut shared_skin_dds = String::new();

    let mut stage_dds = |src_dds: &Path| -> Result<String> {
        let res = fs::canonicalize(src_dds).unwrap_or_else(|_| src_dds.to_path_buf());
        if let Some(existing) = copied_dds.get(&res) {
            return Ok(existing.clone());
        }
        let orig_name = res
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("tex.dds")
            .to_string();
        let mut dst_name = orig_name.clone();
        let dst_cand = tex_dir.join(&dst_name);
        if dst_cand.exists() {
            let dst_res = fs::canonicalize(&dst_cand).unwrap_or(dst_cand);
            if dst_res != res {
                dst_name = format!("{}_{orig_name}", copied_dds.len());
            }
        }
        fs::copy(&res, tex_dir.join(&dst_name))?;
        copied_dds.insert(res, dst_name.clone());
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

    let mut explicit_dds_role: HashMap<PathBuf, &'static str> = HashMap::new();
    for d in &parsed.draws {
        if d.textures.contains_key("ps-t3") {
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
                    "alpha" => "alpha",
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
        let has_pst3 = d.textures.contains_key("ps-t3");
        for (slot_k, rinfo) in &d.textures {
            // Shader add-ons such as RabbitFX pass their effect pictures in high slots.
            if is_effect_tex_binding(slot_k, &rinfo.name) {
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
                        classify_dds_probe(probes.get(&rinfo.abs_path), &tag, kind, slot_k)
                    }
                }
            } else {
                let stem = rinfo.abs_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let tag = format!("{} {stem}", rinfo.name);
                classify_dds_probe(probes.get(&rinfo.abs_path), &tag, kind, slot_k)
            };
            // The shadow picture of the face comes from the game unless the mod's is a copy of it.
            if role == "hair_mask" && known.is_none() && lookup.is_some() && matches!(kind, "face" | "eye") {
                continue;
            }
            if role != "shared" && !role_dds.contains_key(role) {
                role_dds.insert(role.to_string(), stage_dds(&rinfo.abs_path)?);
            }
        }

        let mut comp_idx: i32 = base_sec
            .as_ref()
            .and_then(|bs| bs.get("section").and_then(|v| v.as_i64()))
            .map(|v| v as i32)
            .unwrap_or(-1);
        if let Some(ci) = label_comp {
            comp_idx = ci;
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

        // Where the original blends, the alpha channel of the colour texture holds shading data.
        // Other shaders would take it for transparency; imports from the game drop it as well.
        let blends = base_sec
            .as_ref()
            .and_then(|bs| bs.get("blend_mode").and_then(|v| v.as_i64()))
            == Some(1);
        if blends {
            for role in ["diffuse", "outline_diffuse"] {
                if let Some(name) = role_dds.get(role).cloned() {
                    role_dds.insert(role.to_string(), opaque_copy(&tex_dir, &name)?);
                }
            }
        }
        // The outline takes its colour from the same picture as the surface.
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

        if !role_dds.contains_key("outline_diffuse") {
            if let Some(d_tex) = role_dds.get("diffuse").cloned() {
                role_dds.insert("outline_diffuse".to_string(), d_tex);
            }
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

        // Prevent `kind` unused assignment warning when only alpha check differs
        if false {
            kind = "cloth";
        }
        let blend_mode = if kind == "alpha" { 1 } else { 0 };
        sections_meta.push(SectionDef {
            section: sections_meta.len(),
            kind: kind.to_string(),
            auto_kind: None,
            material: label,
            blend_mode: Some(blend_mode),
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
            pos_bytes.extend_from_slice(&pos[lo * 12..hi * 12]);
            vec_bytes.extend_from_slice(&vec8[lo * 8..hi * 8]);
            uv_bytes.extend_from_slice(&uv[lo * 16..hi * 16]);
            col_bytes.extend_from_slice(&col[lo * 4..hi * 4]);
            b8_bytes.extend_from_slice(&b8[lo * 8..hi * 8]);
            b16_bytes.extend_from_slice(&b16[lo * 16..hi * 16]);
            let bone = |i: u8| s.local_to_skeleton.get(&i.to_string()).copied().unwrap_or(0) as i32;
            let f = |o: usize| f32::from_le_bytes([pos[o], pos[o + 1], pos[o + 2], pos[o + 3]]);
            owned_clouds.push(OwnedCloud {
                kind: PART_KIND_NAMES.iter().find(|k| **k == s.kind).copied().unwrap_or("cloth"),
                pos_cm: (lo..hi).map(|v| [f(v * 12), f(v * 12 + 4), f(v * 12 + 8)]).collect(),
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
        copied_dds.len(),
    )?;

    let bmap_path = skeleton_dir.join(format!("{char_id}_bone_map.json"));
    let _ = ensure_ryu_phallus_rig_at_map(&bmap_path);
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
        "vb0_hash": vb0_hash,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_wwmi_ini_conditions_and_dds_component_indices() {
        assert_eq!(dds_component_indices("Components-0-2-6 t=deadbeef.dds"), Some(vec![0, 2, 6]));
        assert_eq!(dds_component_indices("Component3Diffuse.dds"), Some(vec![3]));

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
}
