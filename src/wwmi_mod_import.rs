use crate::deps::safe_extract;
use crate::fmodel_char::{
    classify_primitive, compact_primitive_bones, write_character_bundle, BundleSummary,
    CharacterEntry, CharactersFile, PrimCloud, KNOWN_FMODEL_NAMES,
};
use crate::pak_reader::{
    discover_pak_characters, parse_skeletal_mesh, AssetStore, KuroPakStore, CHARACTER_PREFIX,
};
use crate::skeleton::{BoneJson, SectionDef};
use anyhow::{bail, Context, Result};
use regex::Regex;
use std::collections::{BTreeMap, HashMap, HashSet};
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
    let hdr = inspect_dds_header(dds_path);

    if tag.contains("_skin") || tag.contains("skinramp") || tag.contains("ramp") {
        return "skin";
    }
    if tag.contains("_hm") || tag.contains("hairmask") || tag.contains("hair_mask") {
        return "hair_mask";
    }
    if tag.contains("_ftm") || tag.contains("typemask") || tag.contains("type_mask") {
        return "type_mask";
    }
    if tag.contains("_rgid") || tag.contains("regionid") {
        return "region_id";
    }
    if (tag.contains("_id")
        || tag.contains("idmap")
        || tag.contains("idmask")
        || tag.contains("id_mask"))
        && !tag.ends_with("guid")
    {
        return "id_mask";
    }
    let re_n = Regex::new(r"(?:^|[_\-\s])n$").unwrap();
    if tag.contains("normal")
        || tag.contains("lightmap")
        || tag.contains("_n")
        || tag.contains("-n")
        || re_n.is_match(&stem_low)
    {
        return "normal";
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
        || re_d.is_match(&stem_low)
    {
        return "diffuse";
    }

    if let Some(info) = hdr {
        if info.is_srgb {
            if info.height > 0 && info.height <= 64 && info.width >= 128 {
                return "skin";
            }
            return "diffuse";
        }
        if info.dxgi_format == 83 {
            return "normal";
        }
        if !slot_hint.eq_ignore_ascii_case("ps-t0") {
            return if matches!(comp_kind, "bangs" | "hair") {
                "hair_mask"
            } else {
                "type_mask"
            };
        }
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
            let three = &expr[i..i + 3];
            let matched3 = match three {
                "===" => Some(Tok::Eq),
                "!==" => Some(Tok::Ne),
                _ => None,
            };
            if let Some(t) = matched3 {
                toks.push(t);
                i += 3;
                continue;
            }
        }
        if i + 1 < bytes.len() {
            let two = &expr[i..i + 2];
            let matched = match two {
                "||" => Some(Tok::Or),
                "&&" => Some(Tok::And),
                "==" => Some(Tok::Eq),
                "!=" => Some(Tok::Ne),
                "<=" => Some(Tok::Le),
                ">=" => Some(Tok::Ge),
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
                i += 1;
                while i < bytes.len() {
                    let ch = bytes[i] as char;
                    if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '\\' | '$' | '.') {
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

pub fn guess_base_character(mod_source: &Path, existing_chars: &[CharacterEntry]) -> String {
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
    } else if mod_source.is_file()
        && mod_source
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false)
    {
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
            return c.id.clone();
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
            return target.to_string();
        }
    }
    if probe_text.contains("rover") && existing_ids.contains(rover_pick) {
        return rover_pick.to_string();
    }
    if probe_text.contains("yangyang") && existing_ids.contains("yangyang") {
        return "yangyang".to_string();
    }

    for &(raw_k, (cid, _)) in KNOWN_FMODEL_NAMES {
        if raw_k.len() >= 4 && probe_text.contains(raw_k) && existing_ids.contains(cid) {
            return cid.to_string();
        }
    }

    if existing_ids.contains("shouanren") {
        "shouanren".to_string()
    } else if let Some(first) = existing_chars.first() {
        first.id.clone()
    } else {
        "yangyang".to_string()
    }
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
    ) || name_low.starts_with("$shapekey")
        || name_low.starts_with("$merge_status")
        || name_low.starts_with("$blend_remap")
}

fn parse_toggles_from_ini_text(raw_text: &str, out: &mut Vec<(String, f64)>) {
    let re_const =
        Regex::new(r"(?i)^(?:global\s+)?(?:persist\s+)?(\$[A-Za-z0-9_]+)\s*=\s*([-+]?\d+(?:\.\d+)?)")
            .unwrap();
    let mut in_constants = false;
    for raw_line in raw_text.lines() {
        let stripped = raw_line.trim();
        if stripped.is_empty() || stripped.starts_with(';') {
            continue;
        }
        if stripped.starts_with('[') && stripped.ends_with(']') {
            in_constants = stripped[1..stripped.len() - 1]
                .trim()
                .eq_ignore_ascii_case("constants");
            continue;
        }
        if in_constants {
            if let Some(caps) = re_const.captures(stripped) {
                let name = caps[1].to_string();
                let low = name.to_ascii_lowercase();
                if !is_internal_wwmi_var(&low) && !out.iter().any(|(n, _)| n.eq_ignore_ascii_case(&low)) {
                    if let Ok(v) = caps[2].parse::<f64>() {
                        out.push((name, v));
                    }
                }
            }
        }
    }
}

pub fn inspect_wwmi_mod_toggles(mod_source: &Path) -> Vec<serde_json::Value> {
    let mut found: Vec<(String, f64)> = Vec::new();
    if mod_source.is_dir() {
        let (_, inis) = select_active_mod_root_and_inis(mod_source);
        for ini in inis {
            if let Ok(raw) = fs::read(&ini) {
                parse_toggles_from_ini_text(&String::from_utf8_lossy(&raw), &mut found);
            }
        }
    } else if mod_source.is_file()
        && mod_source
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false)
    {
        if let Ok(f) = File::open(mod_source) {
            if let Ok(mut za) = ZipArchive::new(f) {
                let mut candidates: Vec<(usize, String, u64, String)> = Vec::new();
                for i in 0..za.len() {
                    if let Ok(mut entry) = za.by_index(i) {
                        let ename = entry.name().replace('\\', "/");
                        let low = ename.to_ascii_lowercase();
                        let has_disabled = low.split('/').any(|seg| seg.starts_with("disabled"));
                        if !has_disabled && low.ends_with(".ini") {
                            let mut buf = Vec::new();
                            if entry.read_to_end(&mut buf).is_ok() {
                                let txt = String::from_utf8_lossy(&buf).into_owned();
                                let merger = usize::from(txt.to_ascii_lowercase().contains("skeletonmerger"));
                                candidates.push((merger, ename.clone(), txt.len() as u64, txt));
                            }
                        }
                    }
                }
                candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.2.cmp(&a.2)).then_with(|| a.1.cmp(&b.1)));
                if let Some((_, _, _, txt)) = candidates.first() {
                    parse_toggles_from_ini_text(txt, &mut found);
                }
            }
        }
    }
    found
        .into_iter()
        .map(|(name, default)| serde_json::json!({ "name": name, "default": default }))
        .collect()
}

fn select_active_mod_root_and_inis(mod_root: &Path) -> (PathBuf, Vec<PathBuf>) {
    let all_inis = find_mod_ini_files(mod_root);
    let mut by_dir: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for ini in &all_inis {
        let dir = ini.parent().unwrap_or(mod_root).to_path_buf();
        by_dir.entry(dir).or_default().push(ini.clone());
    }
    if by_dir.len() <= 1 {
        return (mod_root.to_path_buf(), all_inis);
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
        (best_dir, best_inis)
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

    // WWMI Mods start disabled at init until RegisterMod runs in-game; simulate active runtime state.
    constants.insert("$mod_enabled".to_string(), 1.0);
    constants.insert("$object_detected".to_string(), 1.0);
    constants.insert("$state_id".to_string(), 1.0);
    constants.insert("$enable_ib_callbacks".to_string(), 1.0);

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
    let re_mesh = Regex::new(r"(?i)\[mesh:([^\]]+)\]").unwrap();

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
        re_mesh: &Regex,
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
                if let Some(caps) = re_mesh.captures(ln) {
                    if is_active(&cond_stack) {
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
                if let Ok(val) = v.parse::<f64>() {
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
                if let Some(rinfo) = resources.get(&rref) {
                    if rinfo
                        .abs_path
                        .extension()
                        .and_then(|s| s.to_str())
                        .map(|e| e.eq_ignore_ascii_case("dds"))
                        .unwrap_or(false)
                    {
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
                    walk_lines(
                        sub_lines,
                        state,
                        section_map,
                        resources,
                        remap_buf_to_id,
                        vg_merges,
                        draws,
                        re_mesh,
                        re_ref_prefix,
                        depth + 1,
                    );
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
                &re_mesh,
                &re_ref_prefix,
                0,
            );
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
    })
}

fn build_vg_to_skeleton_map(
    base_char_id: &str,
    base_bone_map: &serde_json::Value,
    bones: &[BoneJson],
    vg_merges: &[VgMerge],
    skeleton_dir: &Path,
    game_dir: Option<&Path>,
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

    if (!has_ue4_bmap || (!vg_merges.is_empty() && base_merge_score < vg_merges.len()))
        && game_dir.map(|d| d.is_dir()).unwrap_or(false)
    {
        let gdir = game_dir.unwrap();
        let tools_dir = skeleton_dir
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("tools"))
            .filter(|d| d.is_dir());
        let base_root = base_char_id.strip_suffix("_fmodel").unwrap_or(base_char_id);
        let skin_pfx = format!("{base_root}_skin");
        let fmodel_skin_pfx = format!("{base_root}_fmodel_skin");
        if let Ok(cands) = discover_pak_characters(gdir, skeleton_dir, &[], tools_dir.as_deref(), &|_| {}) {
            let matching_cands: Vec<_> = cands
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
                if let Ok(mut store) = KuroPakStore::new(
                    gdir,
                    skeleton_dir,
                    tools_dir.as_deref(),
                    None,
                    false,
                    CHARACTER_PREFIX,
                    &|_| {},
                ) {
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
                                    cand_list.push(remapped);
                                    cand_secs.push(serde_json::json!({
                                        "section": idx,
                                        "ue4_base_index": sec.base_index as i64,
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

struct TempDirGuard(Option<PathBuf>);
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
    game_dir: Option<&Path>,
    var_overrides: Option<&HashMap<String, f64>>,
    progress: &dyn Fn(&str),
) -> Result<BundleSummary> {
    let chars_path = skeleton_dir.join("characters.json");
    let chars_data: CharactersFile = if chars_path.is_file() {
        serde_json::from_str(&fs::read_to_string(&chars_path)?)?
    } else {
        bail!("找不到 characters.json：{}", chars_path.display());
    };

    let base_char_id = match base_char_id_in.filter(|s| !s.trim().is_empty()) {
        Some(s) => s.to_string(),
        None => guess_base_character(mod_source, &chars_data.characters),
    };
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

    let mut _tmp_guard = TempDirGuard(None);
    let is_zip = mod_source.is_file()
        && mod_source
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false);
    let mod_root = if is_zip {
        let mname = mod_source
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("mod.zip");
        progress(&format!("解壓縮外部 WWMI 外觀壓縮包：{mname}…"));
        let tmp = std::env::temp_dir().join(format!(
            "wwai_wwmi_mod_{}_{}",
            std::process::id(),
            slugify(
                mod_source
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("mod")
            )
        ));
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }
        fs::create_dir_all(&tmp)?;
        safe_extract(mod_source, &tmp)?;
        _tmp_guard = TempDirGuard(Some(tmp.clone()));
        tmp
    } else if mod_source.is_dir() {
        mod_source.to_path_buf()
    } else {
        bail!("找不到外部 WWMI Mod：{}", mod_source.display());
    };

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
    let parsed = parse_wwmi_mod_folder(&mod_root, var_overrides)?;
    let bufs = &parsed.buffers;
    let (vg_to_skel, mut matched_pak_secs) = build_vg_to_skeleton_map(
        &base_char_id,
        &base_bone_map,
        &bones,
        &parsed.vg_merges,
        skeleton_dir,
        game_dir,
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

    for dds_cand in &parsed.all_dds {
        let stem = dds_cand.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if classify_dds_role(dds_cand, stem, "cloth", "") == "skin" {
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

    let re_comp = Regex::new(r"(?i)component[\s_\-]*(\d+)").unwrap();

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
                    let sk_j = vg_lut[vg.min(max_vg_id)] as i32;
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

        let label_comp = re_comp
            .captures(&d.mesh_label)
            .or_else(|| re_comp.captures(&d.section_name))
            .and_then(|caps| caps[1].parse::<i32>().ok());
        let mut base_sec = base_sec_by_mfi.get(&d.match_first_index).cloned();
        if base_sec.is_none() {
            if let Some(ci) = label_comp {
                base_sec = base_sec_by_comp.get(&ci).cloned();
            }
        }
        if base_sec.is_none() && d.match_first_index < 0 {
            base_sec = base_secs.get(di).cloned();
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
        let label_low = label.to_ascii_lowercase();
        let mut kind: &'static str = if !d.mesh_label.is_empty()
            && ["bang", "hair", "face", "eye", "alpha", "body", "cloth", "up", "down", "skirt"]
                .iter()
                .any(|k| label_low.contains(k))
        {
            classify_primitive(&label, 0)
        } else if let Some(ref bs) = base_sec {
            match bs.get("kind").and_then(|v| v.as_str()).unwrap_or("") {
                "bangs" => "bangs",
                "hair" => "hair",
                "face" => "face",
                "eye" => "eye",
                "up" => "up",
                "down" => "down",
                "cloth" => "cloth",
                "alpha" => "alpha",
                "star" => "star",
                "hidden" => "hidden",
                _ => {
                    let src_name = if !d.mesh_label.is_empty() {
                        label.as_str()
                    } else {
                        bs.get("material").and_then(|v| v.as_str()).unwrap_or(&label)
                    };
                    classify_primitive(src_name, 0)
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
        for (slot_k, rinfo) in &d.textures {
            let role = classify_dds_role(&rinfo.abs_path, &rinfo.name, kind, slot_k);
            if !role_dds.contains_key(role) {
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
        if comp_idx >= 0 {
            let mut comp_cands: Vec<(usize, u8, u8, u64, &PathBuf)> = Vec::new();
            for p_dds in &parsed.all_dds {
                let stem = p_dds.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if let Some(list) = dds_component_indices(stem) {
                    if list.contains(&comp_idx) {
                        let hdr = inspect_dds_header(p_dds);
                        let is_srgb = hdr.as_ref().map(|h| h.is_srgb).unwrap_or(false);
                        let is_small_lut = u8::from(
                            hdr.as_ref()
                                .map(|h| h.dxgi_format == 78 && h.width <= 512)
                                .unwrap_or(false),
                        );
                        let area = hdr
                            .as_ref()
                            .map(|h| (h.width as u64) * (h.height as u64))
                            .unwrap_or(0);
                        comp_cands.push((list.len(), is_small_lut, u8::from(!is_srgb), area, p_dds));
                    }
                }
            }
            comp_cands.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| b.3.cmp(&a.3))
                    .then_with(|| a.4.cmp(b.4))
            });
            for (_, _, _, _, p_dds) in comp_cands {
                let stem = p_dds.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let role = classify_dds_role(p_dds, stem, kind, "");
                if !role_dds.contains_key(role) {
                    role_dds.insert(role.to_string(), stage_dds(p_dds)?);
                }
            }
        }

        if !role_dds.contains_key("diffuse") {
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
                    let role = classify_dds_role(p_dds, stem, kind, "");
                    if !role_dds.contains_key(role) {
                        role_dds.insert(role.to_string(), stage_dds(p_dds)?);
                    }
                }
            }
        }

        if !role_dds.contains_key("diffuse") && parsed.draws.len() == 1 {
            for p_dds in &parsed.all_dds {
                let stem = p_dds.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let role = classify_dds_role(p_dds, stem, kind, "");
                if !role_dds.contains_key(role) {
                    role_dds.insert(role.to_string(), stage_dds(p_dds)?);
                }
            }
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

    write_character_bundle(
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
    )
}

pub fn import_host_from_wwmi_mod(
    mod_source: &Path,
    host_id_in: Option<&str>,
    display_name_in: Option<&str>,
    skeletons_write_dir: &Path,
) -> Result<serde_json::Value> {
    let mut _tmp_guard = TempDirGuard(None);
    let is_zip = mod_source.is_file()
        && mod_source
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false);
    let mod_root = if is_zip {
        let tmp = std::env::temp_dir().join(format!(
            "wwai_host_mod_{}_{}",
            std::process::id(),
            slugify(
                mod_source
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("host")
            )
        ));
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }
        fs::create_dir_all(&tmp)?;
        safe_extract(mod_source, &tmp)?;
        _tmp_guard = TempDirGuard(Some(tmp.clone()));
        tmp
    } else if mod_source.is_dir() {
        mod_source.to_path_buf()
    } else {
        bail!("找不到 WWMI 外觀資料夾或壓縮包：{}", mod_source.display());
    };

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
}
