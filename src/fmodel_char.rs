use crate::bake::write_atomic;
use crate::math::{
    mat3_mul_vec3, mat4_rot, mat4_trans, vec3_add, vec3_dot, vec3_norm, vec3_scale, vec3_sub, Mat4,
    Vec3, MAT4_IDENTITY,
};
use crate::skeleton::{
    BoneJson, ColliderDef, CollidersFile, PropDef, PropsFile, SectionDef, Skeleton,
};
use anyhow::{bail, Context, Result};
use bcn_decode::{decode_rgba8_to_vec, Format as BcnFormat};
use half::f16;
use png::{ColorType, Decoder, Transformations};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const DXGI_R8G8B8A8_UNORM: u32 = 28;
pub const DXGI_R8G8B8A8_UNORM_SRGB: u32 = 29;
pub const DXGI_BC1_UNORM: u32 = 71;
pub const DXGI_BC1_UNORM_SRGB: u32 = 72;
pub const DXGI_BC3_UNORM: u32 = 77;
pub const DXGI_BC3_UNORM_SRGB: u32 = 78;
pub const DXGI_BC5_UNORM: u32 = 83;
pub const DXGI_BC7_UNORM: u32 = 98;
pub const DXGI_BC7_UNORM_SRGB: u32 = 99;
pub const MAX_TEXTURE_SIZE: u32 = 1024;

pub const PART_KINDS: &[(&str, &str)] = &[
    ("bangs", "瀏海"),
    ("hair", "頭髮"),
    ("face", "臉"),
    ("eye", "眼睛"),
    ("up", "上身"),
    ("down", "下身"),
    ("cloth", "衣物／配件"),
    ("alpha", "半透明（薄紗、羽毛）"),
    ("fur", "殼層毛片（不畫）"),
    ("star", "星徽（不畫）"),
    ("hidden", "隱藏（不畫）"),
];

pub const KNOWN_FMODEL_NAMES: &[(&str, (&str, &str))] = &[
    ("playermale", ("rover_male_fmodel", "漂泊者（男・生成用）")),
    ("playerfemale", ("rover_female", "漂泊者（女）")),
    ("yangyang", ("yangyang_fmodel", "秧秧（生成用）")),
    ("yangyangwumao", ("yangyangwumao", "秧秧（無帽）")),
    ("shouanren", ("shouanren", "守岸人")),
    ("changli", ("changli", "長離")),
    ("chun", ("chun", "椿")),
    ("katixiya", ("katixiya", "卡提希婭")),
    ("fuludelisi", ("fuludelisi", "芙露德莉斯")),
    ("lili", ("lili", "莉莉")),
    ("jinxi", ("jinxi", "今汐")),
    ("jinhsi", ("jinxi", "今汐")),
    ("aimisi", ("aimisi", "愛彌斯")),
    ("aimisigd", ("aimisigd", "愛彌斯（機兵）")),
    ("fuluoluo", ("fuluoluo", "弗洛洛")),
    ("jianxin", ("jianxin", "鑒心")),
    ("linnaea", ("linnai", "琳奈")),
    ("linnai", ("linnai", "琳奈")),
    ("lupa", ("lupa", "露帕")),
    ("qianxia", ("qianxia", "千咲")),
    ("xiakong", ("xiakong", "夏空")),
    ("younuo", ("younuo", "尤諾")),
    ("buling", ("buling", "卜靈")),
    ("dengdeng", ("dengdeng", "燈燈")),
    ("feibi", ("feibi", "菲比")),
    ("yinlin", ("yinlin", "吟霖")),
    ("zhezhi", ("zhezhi", "折枝")),
    ("anke", ("anke", "安可")),
    ("weina", ("weina", "維里奈")),
    ("verina", ("weina", "維里奈")),
    ("jueyuan", ("jueyuan", "維里奈")),
    ("baizhi", ("baizhi", "白芷")),
    ("bailian", ("bailian", "白芷")),
    ("chixia", ("chixia", "熾霞")),
    ("maxiaofang", ("maxiaofang", "熾霞")),
    ("sanua", ("sanhua", "散華")),
    ("sanhua", ("sanhua", "散華")),
    ("taowu", ("taoqi", "桃祈")),
    ("taoqi", ("taoqi", "桃祈")),
    ("taohua", ("taohua", "桃祈")),
    ("danjin", ("danjin", "丹瑾")),
    ("micai", ("micai", "丹瑾")),
    // Game mesh stem is Taidaonv; the playable character is Hiyuki, not Danjin.
    ("taidaonv", ("taidaonv", "緋雪")),
    ("feixue", ("taidaonv", "緋雪")),
    ("hiyuki", ("taidaonv", "緋雪")),
    ("carlotta", ("kelaita", "珂萊塔")),
    ("kelaita", ("kelaita", "珂萊塔")),
    ("kamola", ("kamola", "珂萊塔")),
    ("bulante", ("bulante", "布蘭特")),
    ("luokeke", ("luokeke", "洛可可")),
    ("zanni", ("zanni", "贊妮")),
    ("kanterelei", ("kanterelei", "坎特蕾拉")),
    ("cantarella", ("kanterelei", "坎特蕾拉")),
    ("kanteleila", ("kanteleila", "坎特蕾拉")),
    ("aogusita", ("aogusita", "奧古斯塔")),
    ("calbrena", ("calbrena", "嘉貝莉娜")),
    ("mone", ("mone", "莫寧")),
    ("xigelika", ("xigelika", "西格莉卡")),
    ("youhu", ("youhu", "釉瑚")),
    ("jiyan", ("jiyan", "忌炎")),
    ("xiangliyao", ("xiangliyao", "相里要")),
    ("qiuyuan", ("qiuyuan", "仇遠")),
    ("kakaluo", ("kakaluo", "卡卡羅")),
    ("motefei", ("motefei", "莫特斐")),
    ("baer", ("baer", "莫特斐")),
    ("qiushui", ("qiushui", "秋水")),
    ("yuanwu", ("yuanwu", "淵武")),
    ("lingyang", ("lingyang", "凌陽")),
    ("xuebao", ("xuebao", "凌陽")),
    ("daniya", ("daniya", "達妮婭")),
    ("rebecca", ("rebecca", "蕾貝卡")),
    ("lucy", ("lucy", "露西")),
    ("anna", ("anna", "安娜")),
    ("suisui", ("suisui", "穗穗")),
    ("luosela", ("luosela", "洛瑟菈")),
    ("qingxiao", ("qingxiao", "清宵")),
    ("jingran", ("jingran", "景燃")),
    ("luhesi", ("luhesi", "陸·赫斯")),
    ("luxier", ("luxier", "露希爾")),
    ("xuanling", ("xuanling", "秧秧·玄翎")),
    ("xin", ("xin", "心")),
    ("suoming", ("suoming", "鎖暝")),
    // Element-specific Rover skins. The client name does not include sex.
    ("darknanzhu", ("darknanzhu", "漂泊者·湮滅")),
    ("darknvzhu", ("darknvzhu", "漂泊者·湮滅")),
    ("windnanzhu", ("windnanzhu", "漂泊者·氣動")),
    ("windnvzhu", ("windnvzhu", "漂泊者·氣動")),
    ("thundernanzhu", ("thundernanzhu", "漂泊者·導電")),
    ("thundernvzhu", ("thundernvzhu", "漂泊者·導電")),
];

pub const FALLBACK_COLORS: &[(&str, [u8; 4], bool)] = &[
    ("diffuse", [255, 255, 255, 102], true),
    ("outline_diffuse", [255, 255, 255, 102], true),
    ("skin", [230, 195, 185, 255], true),
    ("normal", [128, 128, 255, 128], false),
    ("hair_mask", [0, 128, 128, 255], false),
    ("id_mask", [0, 102, 0, 255], false),
    ("type_mask", [255, 0, 102, 0], false),
    ("region_id", [0, 0, 0, 255], false),
];

pub fn resolve_role_codename(raw_key: &str, model_code: &str) -> (String, String) {
    let key = raw_key.to_ascii_lowercase();
    let (mut cid, mut dname) = if let Some(&(_, (c, d))) =
        KNOWN_FMODEL_NAMES.iter().find(|&&(k, _)| k == key)
    {
        (c.to_string(), d.to_string())
    } else {
        let slug: String = key
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let mut chars = raw_key.chars();
        let cap = match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        };
        (slug, cap)
    };
    if !model_code.is_empty() && model_code != "10011" {
        let skin = if !model_code.starts_with('1') {
            &model_code[..1]
        } else {
            model_code
        };
        cid = format!("{cid}_skin{skin}");
        dname = format!("{dname}（外觀 {skin}）");
    }
    (cid, dname)
}

/// Official display name for a character id produced by [`resolve_role_codename`].
/// Used to refresh names that were saved earlier under a mesh stem or a wrong label.
pub fn official_character_name(char_id: &str) -> Option<String> {
    let (base, skin) = match char_id.rsplit_once("_skin") {
        Some((base, skin)) if !base.is_empty() && skin.chars().all(|c| c.is_ascii_digit()) => {
            (base, Some(skin))
        }
        _ => (char_id, None),
    };
    let name = KNOWN_FMODEL_NAMES
        .iter()
        .find(|(_, (cid, _))| *cid == base)
        .map(|(_, (_, name))| *name)?;
    Some(match skin {
        Some(skin) => format!("{name}（外觀 {skin}）"),
        None => name.to_string(),
    })
}

/// Neutral non-emissive opaque diffuse alpha in Wuthering Waves character shaders (~0.40).
/// Alpha values near 255 (1.0) trigger self-illumination / emissive bloom in body/cloth shaders.
pub const WUWA_OPAQUE_ALPHA: u8 = 102;

/// Normalizes diffuse alpha for Wuthering Waves' opaque character pixel shaders (where alpha ~102
/// is neutral lit shading, 0 is matte, and 255 triggers fullbright self-illumination bloom):
/// - For `BLEND_Translucent` or Photoshop-flattened `alpha=255` exports, clamps texels `> 102`
///   down to `WUWA_OPAQUE_ALPHA` (102) while leaving native `0..=102` matte contrast untouched.
pub fn make_wuwa_opaque_alpha(rgba: &mut [u8]) {
    let mut nz = 0usize;
    let mut high = 0usize;
    let step = ((rgba.len() / 4) / 16_384).max(1);
    for px in rgba.chunks_exact(4).step_by(step) {
        if px[3] > 16 {
            nz += 1;
            if px[3] > 140 {
                high += 1;
            }
        }
    }
    let translucent_encoding = nz > 0 && high * 2 > nz;
    if translucent_encoding {
        for px in rgba.chunks_exact_mut(4) {
            if px[3] > WUWA_OPAQUE_ALPHA {
                px[3] = WUWA_OPAQUE_ALPHA;
            }
        }
    }
}

/// True when a diffuse texture stores opacity (`BLEND_Translucent`) or unnormalized `alpha=255`
/// across almost all visible texels (common when mod authors re-save RGB PNGs in image editors)
/// instead of Wuthering Waves' native `0..102` shading alpha, which would otherwise glow fullbright.
pub fn needs_wuwa_alpha_clamp(rgba: &[u8], blends: bool) -> bool {
    let mut nz = 0usize;
    let mut high140 = 0usize;
    let mut full245 = 0usize;
    let mut mid_native = 0usize;
    let step = ((rgba.len() / 4) / 16_384).max(1);
    for px in rgba.chunks_exact(4).step_by(step) {
        let a = px[3];
        if a > 16 {
            nz += 1;
            if a > 140 {
                high140 += 1;
            }
            if a >= 245 {
                full245 += 1;
            }
            if (70..=135).contains(&a) {
                mid_native += 1;
            }
        }
    }
    if nz == 0 {
        return false;
    }
    if blends && high140 * 2 > nz {
        return true;
    }
    // Unnormalized 255-alpha export on an opaque body/cloth/hair texture: >=75% at ~255 and <10% at ~102.
    full245 * 4 >= nz * 3 && mid_native * 10 < nz
}

/// WuWa body/cloth shaders treat alpha near 102 as neutral lit shading, not as coverage.
pub fn is_wuwa_native_shading_alpha(a: u8) -> bool {
    (70..=135).contains(&a)
}

/// True when a sampled median alpha is real coverage rather than native WuWa shading.
pub fn sampled_alpha_is_coverage(a: u8) -> bool {
    (12..235).contains(&a) && !is_wuwa_native_shading_alpha(a)
}

/// Stored opacity that matches native shading alpha (~102/255), the value older imports
/// wrote after mistaking shading for 40% translucency.
pub fn opacity_matches_native_wuwa_shading(op: f32) -> bool {
    let a = (op * 255.0).round() as i32;
    (96..=108).contains(&a)
}

/// True when visible texels mostly sit in WuWa's native shading band instead of using
/// alpha as coverage. Real veils usually have holes or a high coverage peak.
pub fn diffuse_uses_native_wuwa_shading_alpha(rgba: &[u8]) -> bool {
    let mut nz = 0usize;
    let mut native = 0usize;
    let mut coverage_low = 0usize;
    let mut high = 0usize;
    let step = ((rgba.len() / 4) / 16_384).max(1);
    for px in rgba.chunks_exact(4).step_by(step) {
        let a = px[3];
        if a <= 16 {
            continue;
        }
        nz += 1;
        if is_wuwa_native_shading_alpha(a) {
            native += 1;
        }
        if a < 40 {
            coverage_low += 1;
        }
        if a > 140 {
            high += 1;
        }
    }
    nz > 0 && native * 2 > nz && coverage_low * 5 < nz && high * 2 <= nz
}

/// Older imports stored ~102/255 as opacity when the diffuse was native shading.
/// Author `blend_factor` values stay marked with `opacity_from_blend`.
pub fn neutralize_false_native_section_opacity(sections: &mut [crate::skeleton::SectionDef], mesh_dir: &Path) {
    let tex_dir = mesh_dir.join("Textures");
    for sec in sections {
        if sec.opacity_from_blend {
            continue;
        }
        let Some(op) = sec.opacity else {
            continue;
        };
        if !opacity_matches_native_wuwa_shading(op) {
            continue;
        }
        let Some(diff) = sec.textures.get("diffuse") else {
            continue;
        };
        let Some(dec) = decode_dds_rgba8(&tex_dir.join(diff)) else {
            continue;
        };
        if !diffuse_uses_native_wuwa_shading_alpha(&dec.rgba) {
            continue;
        }
        sec.opacity = None;
        if sec.blend_mode == Some(2) {
            sec.blend_mode = Some(0);
        }
        if sec.kind == "alpha" {
            let kind = classify_primitive(&sec.material, 0);
            sec.kind = if kind == "alpha" {
                "cloth".to_string()
            } else {
                kind.to_string()
            };
        }
    }
}

/// True for dedicated UE4 shell/fin fur-card materials (e.g. `MI_R2T1DaniyaMd10011Fur`) that rely
/// on `M_CharacterFur` + `T_Fur*_M` strand cutout on UV2; opaque host shaders would draw every
/// rectangular fin card as a solid white block over the sculpted inner fur mesh.
pub fn is_fur_shell_material(mat_name: &str) -> bool {
    let low = mat_name.trim().to_ascii_lowercase();
    let stem = low.strip_prefix("mi_").unwrap_or(&low);
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    low.starts_with("mi_") && stem.ends_with("fur")
}

pub fn classify_primitive(mat_name: &str, blend_mode: i32) -> &'static str {
    let low = mat_name.to_ascii_lowercase();
    if low.contains("xingstar") || low.ends_with("star") {
        "star"
    } else if is_fur_shell_material(mat_name) {
        "fur"
    } else if low.contains("eye") {
        "eye"
    } else if low.contains("bang") {
        "bangs"
    } else if low.contains("hair") {
        "hair"
    } else if low.contains("face") {
        "face"
    } else if low.contains("alpha")
        || low.contains("translucent")
        || low.contains("transparent")
        || low.contains("fx0")
        || low.contains("透明")
        || blend_mode >= 2
    {
        "alpha"
    } else if low.contains("down") {
        "down"
    } else if low.contains("cloth")
        || low.contains("skirt")
        || low.contains("cape")
        || low.contains("item")
        || low.contains("body")
    {
        "cloth"
    } else if low.contains("up") {
        "up"
    } else {
        "cloth"
    }
}

fn build_dx10_dds_header(width: u32, height: u32, pitch_or_linear: u32, linear: bool, dxgi_format: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(148);
    let flags: u32 = 0x1 | 0x2 | 0x4 | 0x1000 | if linear { 0x80000 } else { 0x8 };
    out.extend_from_slice(b"DDS ");
    out.extend_from_slice(&124u32.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&pitch_or_linear.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // depth
    out.extend_from_slice(&1u32.to_le_bytes()); // mipMapCount
    out.extend_from_slice(&[0u8; 44]); // reserved1
    // DDS_PIXELFORMAT (32 bytes)
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&0x4u32.to_le_bytes()); // DDPF_FOURCC
    out.extend_from_slice(b"DX10");
    out.extend_from_slice(&[0u8; 20]);
    out.extend_from_slice(&0x1000u32.to_le_bytes()); // DDSCAPS_TEXTURE
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 12]);
    // DDS_HEADER_DXT10 (20 bytes)
    out.extend_from_slice(&dxgi_format.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes()); // TEXTURE2D
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes()); // arraySize
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

pub fn write_dds_rgba8(path: &Path, width: u32, height: u32, rgba: &[u8], srgb: bool) -> Result<()> {
    let fmt = if srgb {
        DXGI_R8G8B8A8_UNORM_SRGB
    } else {
        DXGI_R8G8B8A8_UNORM
    };
    let mut out = build_dx10_dds_header(width, height, width * 4, false, fmt);
    out.extend_from_slice(rgba);
    write_atomic(path, &out)
}

pub fn write_dds_block(path: &Path, width: u32, height: u32, dxgi_format: u32, payload: &[u8]) -> Result<()> {
    let mut out = build_dx10_dds_header(width, height, payload.len() as u32, true, dxgi_format);
    out.extend_from_slice(payload);
    write_atomic(path, &out)
}

#[inline]
fn pack565(r: u16, g: u16, b: u16) -> u16 {
    ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
}

#[inline]
fn unpack565(c: u16) -> [f32; 3] {
    [
        ((c >> 11) & 0x1F) as f32 * (255.0 / 31.0),
        ((c >> 5) & 0x3F) as f32 * (255.0 / 63.0),
        (c & 0x1F) as f32 * (255.0 / 31.0),
    ]
}

pub fn write_dds_bc3(path: &Path, width: u32, height: u32, rgba: &[u8], srgb: bool) -> Result<()> {
    if width < 4 || height < 4 || width % 4 != 0 || height % 4 != 0 {
        bail!("BC3 尺寸必須為 4 的倍數：{width}x{height}");
    }
    let bw = (width / 4) as usize;
    let bh = (height / 4) as usize;
    let n_blocks = bw * bh;
    let stride = (width as usize) * 4;
    let lut_a: [u64; 8] = [0, 2, 3, 4, 5, 6, 7, 1];
    let lut_c: [u32; 4] = [0, 2, 3, 1];

    let mut payload = vec![0u8; n_blocks * 16];
    payload.par_chunks_mut(16).enumerate().for_each(|(bidx, out)| {
        let by = bidx / bw;
        let bx = bidx % bw;
        let mut px = [[0u8; 4]; 16];
        let mut a0 = 0i32;
        let mut a1 = 255i32;
        let mut lo = [255.0_f32; 3];
        let mut hi = [0.0_f32; 3];

        for py in 0..4 {
            let row_off = (by * 4 + py) * stride + bx * 16;
            for pxx in 0..4 {
                let off = row_off + pxx * 4;
                let p = [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]];
                px[py * 4 + pxx] = p;
                let a = p[3] as i32;
                if a > a0 {
                    a0 = a;
                }
                if a < a1 {
                    a1 = a;
                }
                for c in 0..3 {
                    let v = p[c] as f32;
                    if v < lo[c] {
                        lo[c] = v;
                    }
                    if v > hi[c] {
                        hi[c] = v;
                    }
                }
            }
        }

        let span_a = (a0 - a1).max(1);
        let mut packed_a48 = 0u64;
        if a0 > a1 {
            for (k, p) in px.iter().enumerate() {
                let rank = (((a0 - p[3] as i32) * 7 + (span_a / 2)) / span_a).clamp(0, 7) as usize;
                packed_a48 |= lut_a[rank] << (k * 3);
            }
        }
        let alpha_u64 = (a0 as u64) | ((a1 as u64) << 8) | (packed_a48 << 16);

        let mut lo_i = [0u16; 3];
        let mut hi_i = [0u16; 3];
        for c in 0..3 {
            let inset = (hi[c] - lo[c]) * (1.0 / 16.0);
            lo_i[c] = (lo[c] + inset).round().clamp(0.0, 255.0) as u16;
            hi_i[c] = (hi[c] - inset).round().clamp(0.0, 255.0) as u16;
        }
        let c0_16 = pack565(hi_i[0], hi_i[1], hi_i[2]);
        let c1_16 = pack565(lo_i[0], lo_i[1], lo_i[2]);
        let (c0_final, c1_final) = if c0_16 < c1_16 {
            (c1_16, c0_16)
        } else {
            (c0_16, c1_16)
        };

        let mut idx_u32 = 0u32;
        if c0_final > c1_final {
            let p0 = unpack565(c0_final);
            let p1 = unpack565(c1_final);
            let ax = [p0[0] - p1[0], p0[1] - p1[1], p0[2] - p1[2]];
            let len_sq = ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2];
            for (k, p) in px.iter().enumerate() {
                let t = if len_sq > 1e-6 {
                    let dot = (p[0] as f32 - p1[0]) * ax[0]
                        + (p[1] as f32 - p1[1]) * ax[1]
                        + (p[2] as f32 - p1[2]) * ax[2];
                    dot / len_sq
                } else {
                    1.0
                };
                let rank = ((1.0 - t.clamp(0.0, 1.0)) * 3.0)
                    .round()
                    .clamp(0.0, 3.0) as usize;
                idx_u32 |= lut_c[rank] << (k * 2);
            }
        }
        let color_u64 = (c0_final as u64) | ((c1_final as u64) << 16) | ((idx_u32 as u64) << 32);

        out[..8].copy_from_slice(&alpha_u64.to_le_bytes());
        out[8..16].copy_from_slice(&color_u64.to_le_bytes());
    });

    let dxgi = if srgb {
        DXGI_BC3_UNORM_SRGB
    } else {
        DXGI_BC3_UNORM
    };
    write_dds_block(path, width, height, dxgi, &payload)
}

fn decode_png_rgba8(png_path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let f = std::fs::File::open(png_path)
        .with_context(|| format!("failed to open PNG {}", png_path.display()))?;
    let mut decoder = Decoder::new(std::io::BufReader::new(f));
    decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .with_context(|| format!("failed to decode PNG header {}", png_path.display()))?;
    let buf_len = reader
        .output_buffer_size()
        .context("PNG output buffer size overflow")?;
    let mut raw = vec![0u8; buf_len];
    let info = reader
        .next_frame(&mut raw)
        .with_context(|| format!("failed to decode PNG frame {}", png_path.display()))?;
    let bytes = &raw[..info.buffer_size()];
    let (w, h) = (info.width, info.height);
    let n_px = (w as usize) * (h as usize);
    let mut rgba = Vec::with_capacity(n_px * 4);
    match info.color_type {
        ColorType::Rgba => rgba.extend_from_slice(bytes),
        ColorType::Rgb => {
            for px in bytes.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        ColorType::GrayscaleAlpha => {
            for px in bytes.chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        ColorType::Grayscale => {
            for &g in bytes {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        other => bail!("不支援的 PNG 色彩格式：{other:?}"),
    }
    Ok((w, h, rgba))
}

fn resize_rgba8_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return out;
    }
    let sx_scale = sw as f32 / dw as f32;
    let sy_scale = sh as f32 / dh as f32;
    for dy in 0..dh {
        let sy_f = ((dy as f32 + 0.5) * sy_scale - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy_f.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy_f - y0 as f32;
        for dx in 0..dw {
            let sx_f = ((dx as f32 + 0.5) * sx_scale - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx_f.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx_f - x0 as f32;

            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let di = ((dy * dw + dx) * 4) as usize;
            for c in 0..4 {
                let top = src[i00 + c] as f32 * (1.0 - fx) + src[i10 + c] as f32 * fx;
                let bot = src[i01 + c] as f32 * (1.0 - fx) + src[i11 + c] as f32 * fx;
                out[di + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

pub fn png_to_dds(
    png_path: &Path,
    dds_path: &Path,
    srgb: bool,
    force_opaque: bool,
    is_normal: bool,
    max_size: u32,
) -> Result<()> {
    let (mut rw, mut rh, mut raw) = decode_png_rgba8(png_path)?;
    if max_size > 0 && rw.max(rh) > max_size {
        let scale = max_size as f64 / rw.max(rh) as f64;
        let nw = (((rw as f64 * scale) / 4.0).round() as u32 * 4).max(4);
        let nh = (((rh as f64 * scale) / 4.0).round() as u32 * 4).max(4);
        raw = resize_rgba8_bilinear(&raw, rw, rh, nw, nh);
        rw = nw;
        rh = nh;
    }
    if force_opaque {
        make_wuwa_opaque_alpha(&mut raw);
    }
    if !is_normal && rh >= 64 && rw >= 64 && rh % 4 == 0 && rw % 4 == 0 {
        write_dds_bc3(dds_path, rw, rh, &raw, srgb)
    } else {
        write_dds_rgba8(dds_path, rw, rh, &raw, srgb)
    }
}

pub fn write_fallback_dds(dds_path: &Path, role: &str) -> Result<()> {
    let (col, srgb) = FALLBACK_COLORS
        .iter()
        .find(|&&(r, _, _)| r == role)
        .map(|&(_, c, s)| (c, s))
        .unwrap_or(([255, 255, 255, 255], true));
    let mut rgba = [0u8; 64];
    for chunk in rgba.chunks_exact_mut(4) {
        chunk.copy_from_slice(&col);
    }
    write_dds_rgba8(dds_path, 4, 4, &rgba, srgb)
}

pub(crate) struct DecodedDds {
    pub width: u32,
    pub height: u32,
    pub dxgi: u32,
    pub is_srgb: bool,
    pub raw_bytes: Vec<u8>,
    pub header_len: usize,
    pub mip0_len: usize,
    pub rgba: Vec<u8>,
}

pub(crate) fn decode_dds_rgba8(path: &Path) -> Option<DecodedDds> {
    let raw = fs::read(path).ok()?;
    if raw.len() < 128 || &raw[0..4] != b"DDS " {
        return None;
    }
    let height = u32::from_le_bytes(raw[12..16].try_into().ok()?);
    let width = u32::from_le_bytes(raw[16..20].try_into().ok()?);
    if width == 0 || height == 0 {
        return None;
    }
    let pf_flags = u32::from_le_bytes(raw[80..84].try_into().ok()?);
    let fourcc: [u8; 4] = raw[84..88].try_into().ok()?;
    let mut hdr_len = 128usize;
    let dxgi = if (pf_flags & 0x4) != 0 && &fourcc == b"DX10" && raw.len() >= 148 {
        hdr_len = 148;
        u32::from_le_bytes(raw[128..132].try_into().ok()?)
    } else {
        match &fourcc {
            b"DXT1" => 71,
            b"DXT3" => 74,
            b"DXT5" => 77,
            b"ATI1" | b"BC4U" => 80,
            b"ATI2" | b"BC5U" => 83,
            // Legacy headers describe uncompressed pixels with a bit count and channel masks.
            [0, 0, 0, 0] => match u32::from_le_bytes(raw[88..92].try_into().ok()?) {
                8 => 61,
                32 if raw[92..96] == 0x00ff_0000u32.to_le_bytes() => 87,
                32 => 28,
                _ => return None,
            },
            _ => return None,
        }
    };
    let is_srgb = matches!(dxgi, 29 | 72 | 75 | 78 | 91 | 99);
    let w_us = width as usize;
    let h_us = height as usize;
    let bw = w_us.div_ceil(4).max(1);
    let bh = h_us.div_ceil(4).max(1);
    let (bcn_fmt, mip0_len) = match dxgi {
        70..=72 => (Some(BcnFormat::Bc1), bw * bh * 8),
        73..=75 => (Some(BcnFormat::Bc2), bw * bh * 16),
        76..=78 => (Some(BcnFormat::Bc3), bw * bh * 16),
        79..=81 => (Some(BcnFormat::Bc4), bw * bh * 8),
        82..=84 => (Some(BcnFormat::Bc5), bw * bh * 16),
        97..=99 => (Some(BcnFormat::Bc7), bw * bh * 16),
        60..=61 => (None, w_us * h_us),
        _ => (None, w_us * h_us * 4),
    };
    let payload = raw.get(hdr_len..)?;
    if payload.len() < mip0_len {
        return None;
    }
    let mip0 = &payload[..mip0_len];
    let rgba = if let Some(fmt) = bcn_fmt {
        decode_rgba8_to_vec(fmt, mip0, w_us.max(4), h_us.max(4)).ok()?
    } else if matches!(dxgi, 60..=61) {
        let mut out = Vec::with_capacity(w_us * h_us * 4);
        for &v in mip0 {
            out.extend_from_slice(&[v, v, v, 255]);
        }
        out
    } else if matches!(dxgi, 87 | 90 | 91) {
        let mut out = Vec::with_capacity(mip0.len());
        for px in mip0.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        out
    } else {
        mip0.to_vec()
    };
    Some(DecodedDds {
        width,
        height,
        dxgi,
        is_srgb,
        raw_bytes: raw,
        header_len: hdr_len,
        mip0_len,
        rgba,
    })
}

pub(crate) fn compute_rgba_dhash(rgba: &[u8], w: u32, h: u32) -> Option<u64> {
    let w = w as usize;
    let h = h as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let mut grid = [[0.0f64; 9]; 8];
    for gy in 0..8 {
        let y0 = (gy * h) / 8;
        let y1 = (((gy + 1) * h) / 8).max(y0 + 1).min(h);
        for gx in 0..9 {
            let x0 = (gx * w) / 9;
            let x1 = (((gx + 1) * w) / 9).max(x0 + 1).min(w);
            let mut sum = 0.0;
            let mut cnt = 0usize;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let o = (yy * w + xx) * 4;
                    sum += 0.299 * (rgba[o] as f64)
                        + 0.587 * (rgba[o + 1] as f64)
                        + 0.114 * (rgba[o + 2] as f64);
                    cnt += 1;
                }
            }
            grid[gy][gx] = sum / (cnt.max(1) as f64);
        }
    }
    let mut bits = 0u64;
    for row in &grid {
        for gx in 0..8 {
            bits = (bits << 1) | u64::from(row[gx] > row[gx + 1]);
        }
    }
    Some(bits)
}

pub fn quantize_weights_u8(weights4: &[[f32; 4]]) -> Vec<[u8; 4]> {
    let mut out = Vec::with_capacity(weights4.len());
    for row in weights4 {
        let mut w = [
            row[0].max(0.0) as f64,
            row[1].max(0.0) as f64,
            row[2].max(0.0) as f64,
            row[3].max(0.0) as f64,
        ];
        let mut s: f64 = w.iter().sum();
        if s <= 1e-8 {
            w = [1.0, 0.0, 0.0, 0.0];
            s = 1.0;
        }
        let mut u = [0i32; 4];
        let mut sum_u = 0i32;
        let mut top_idx = 0usize;
        for c in 0..4 {
            u[c] = (w[c] / s * 255.0 + 0.5).floor().clamp(0.0, 255.0) as i32;
            sum_u += u[c];
            if u[c] > u[top_idx] {
                top_idx = c;
            }
        }
        u[top_idx] = (u[top_idx] + (255 - sum_u)).clamp(0, 255);
        out.push([u[0] as u8, u[1] as u8, u[2] as u8, u[3] as u8]);
    }
    out
}

pub fn compact_primitive_bones(
    joints4: &[[i32; 4]],
    weights4: &[[f32; 4]],
    parents: &[i32],
) -> (Vec<[u8; 4]>, Vec<[u8; 4]>, BTreeMap<String, usize>) {
    let mut j_mut = joints4.to_vec();
    let collect_used = |j: &[[i32; 4]]| -> BTreeSet<i32> {
        let mut set = BTreeSet::new();
        for (jr, wr) in j.iter().zip(weights4.iter()) {
            for k in 0..4 {
                if wr[k] > 0.0 {
                    set.insert(jr[k]);
                }
            }
        }
        if set.is_empty() {
            set.insert(0);
        }
        set
    };

    let mut used = collect_used(&j_mut);
    while used.len() > 256 {
        let mut totals: HashMap<i32, f64> = used.iter().map(|&b| (b, 0.0)).collect();
        for (jr, wr) in j_mut.iter().zip(weights4.iter()) {
            for k in 0..4 {
                if wr[k] > 0.0 {
                    if let Some(t) = totals.get_mut(&jr[k]) {
                        *t += wr[k] as f64;
                    }
                }
            }
        }
        let victim = *used
            .iter()
            .min_by(|&&a, &&b| {
                totals[&a]
                    .partial_cmp(&totals[&b])
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| (-a).cmp(&(-b)))
            })
            .unwrap();
        let parent = parents.get(victim as usize).copied().unwrap_or(0).max(0);
        for jr in &mut j_mut {
            for k in 0..4 {
                if jr[k] == victim {
                    jr[k] = parent;
                }
            }
        }
        used = collect_used(&j_mut);
    }

    let mut skel_to_local: HashMap<i32, u8> = HashMap::with_capacity(used.len());
    let mut local_to_skeleton = BTreeMap::new();
    for (loc, skel_b) in used.into_iter().enumerate() {
        skel_to_local.insert(skel_b, loc as u8);
        local_to_skeleton.insert(loc.to_string(), skel_b.max(0) as usize);
    }

    let u8_w = quantize_weights_u8(weights4);
    let mut local_joints = vec![[0u8; 4]; j_mut.len()];
    for v in 0..j_mut.len() {
        for k in 0..4 {
            if weights4[v][k] > 0.0 && u8_w[v][k] > 0 {
                if let Some(&loc) = skel_to_local.get(&j_mut[v][k]) {
                    local_joints[v][k] = loc;
                }
            }
        }
    }
    (local_joints, u8_w, local_to_skeleton)
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let idx = (p / 100.0) * (sorted.len() - 1) as f64;
    let lo = idx.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    let frac = idx - lo as f64;
    sorted[lo] * (1.0 - frac) + sorted[hi] * frac
}

fn principal_axis_3x3(cloud: &[Vec3], center: Vec3) -> Vec3 {
    let mut cov = [[0.0_f64; 3]; 3];
    for p in cloud {
        let d = vec3_sub(*p, center);
        for r in 0..3 {
            for c in 0..3 {
                cov[r][c] += d[r] * d[c];
            }
        }
    }
    // Start vector from column of C with largest norm to avoid orthogonal traps
    let mut best_col = [0.0, 0.0, 1.0];
    let mut best_n = 0.0;
    for c in 0..3 {
        let col = [cov[0][c], cov[1][c], cov[2][c]];
        let n = vec3_norm(col);
        if n > best_n {
            best_n = n;
            best_col = col;
        }
    }
    if best_n < 1e-12 {
        return [0.0, 0.0, 1.0];
    }
    let mut v = vec3_scale(best_col, 1.0 / best_n);
    for _ in 0..40 {
        let mut next = [0.0; 3];
        for r in 0..3 {
            next[r] = cov[r][0] * v[0] + cov[r][1] * v[1] + cov[r][2] * v[2];
        }
        let n = vec3_norm(next);
        if n < 1e-12 {
            break;
        }
        v = vec3_scale(next, 1.0 / n);
    }
    v
}

#[inline]
fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub struct PrimCloud<'a> {
    pub kind: &'a str,
    pub pos_cm: &'a [[f32; 3]],
    pub joints4: &'a [[i32; 4]],
    pub weights4: &'a [[f32; 4]],
}

pub fn measure_colliders_from_primitives(
    bones: &[BoneJson],
    prim_clouds: &[PrimCloud<'_>],
) -> Result<Vec<ColliderDef>> {
    let sk = Skeleton::from_bone_map(
        crate::skeleton::BoneMapJson {
            vb0_hash: "00000000".to_string(),
            bones: bones.to_vec(),
            sections: Vec::new(),
            custom_mesh: false,
            host: String::new(),
            mesh_dir: String::new(),
            shared_skin_dds: String::new(),
            props: Vec::new(),
            colliders: Vec::new(),
        },
        None,
    )?;

    let mut vertices: Vec<Vec3> = Vec::new();
    let mut dominant: Vec<usize> = Vec::new();
    for pc in prim_clouds {
        if pc.kind == "bangs" || pc.kind == "hair" {
            continue;
        }
        for v in 0..pc.pos_cm.len() {
            let p = pc.pos_cm[v];
            let w = pc.weights4[v];
            let mut best = 0;
            for k in 1..4 {
                if w[k] > w[best] {
                    best = k;
                }
            }
            vertices.push([p[0] as f64, p[1] as f64, p[2] as f64]);
            dominant.push(pc.joints4[v][best].max(0) as usize);
        }
    }
    if vertices.is_empty() {
        return Ok(Vec::new());
    }

    let mut groups: Vec<(String, Vec<String>)> = vec![
        ("Bip001Head".into(), vec![]),
        ("Bip001Neck".into(), vec![]),
        ("Bip001Spine2".into(), vec![]),
        ("Bip001Spine1".into(), vec![]),
        ("Bip001Spine".into(), vec![]),
        ("Bip001Pelvis".into(), vec![]),
    ];
    for s in ["L", "R"] {
        groups.push((
            format!("Bip001{s}Clavicle"),
            vec![
                format!("Bip001_Shoulder_{s}_M"),
                format!("Bip001_Shoulder_{s}_F"),
                format!("Bip001_Shoulder_{s}_B"),
            ],
        ));
        groups.push((
            format!("Bip001{s}UpperArm"),
            vec![
                format!("Bip001{s}UpArmTwist"),
                format!("Bip001{s}UpArmTwist1"),
                format!("Bip001{s}UpArmTwist2"),
            ],
        ));
        groups.push((
            format!("Bip001{s}Forearm"),
            vec![
                format!("Bip001{s}ForeTwist"),
                format!("Bip001{s}ForeTwist1"),
                format!("Bip001{s}ForeTwist2"),
                format!("Bip001_{s}_Elbow_F"),
                format!("Bip001_{s}_Elbow_B"),
            ],
        ));
        let mut hand_extras = Vec::new();
        for i in 0..5 {
            for j in ["", "1", "2", "3"] {
                hand_extras.push(format!("Bip001{s}Finger{i}{j}"));
            }
        }
        groups.push((format!("Bip001{s}Hand"), hand_extras));
        groups.push((
            format!("Bip001{s}Thigh"),
            vec![
                format!("Bip001{s}ThighTwist"),
                format!("Bip001{s}ThighTwist1"),
                format!("Bip001{s}ThighTwist2"),
                format!("Bip001_Leg_{s}_M"),
                format!("Bip001_Leg_{s}_F"),
                format!("Bip001_Leg_{s}_B"),
            ],
        ));
        groups.push((
            format!("Bip001{s}Calf"),
            vec![
                format!("Bip001_{s}_CalfTwist"),
                format!("Bip001_{s}_Knee_F"),
                format!("Bip001_{s}_Knee_B"),
            ],
        ));
    }

    let mut colliders = Vec::new();
    for (bone_name, extras) in groups {
        let Some(&bidx) = sk.index.get(&bone_name) else {
            continue;
        };
        let mut members: HashSet<usize> = HashSet::new();
        members.insert(bidx);
        for ex in extras {
            if let Some(&ei) = sk.index.get(&ex) {
                members.insert(ei);
            }
        }
        let cloud: Vec<Vec3> = vertices
            .iter()
            .zip(dominant.iter())
            .filter_map(|(&p, &d)| if members.contains(&d) { Some(p) } else { None })
            .collect();
        if cloud.len() < 20 {
            continue;
        }
        let inv = &sk.inv_bind[bidx];
        let inv_r = mat4_rot(inv);
        let inv_t = mat4_trans(inv);

        if bone_name == "Bip001Head" {
            let mut xs: Vec<f64> = cloud.iter().map(|p| p[0]).collect();
            let mut ys: Vec<f64> = cloud.iter().map(|p| p[1]).collect();
            let mut zs: Vec<f64> = cloud.iter().map(|p| p[2]).collect();
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
            zs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let x_low = percentile_sorted(&xs, 2.0);
            let x_high = percentile_sorted(&xs, 98.0);
            let z_low = percentile_sorted(&zs, 2.0);
            let z_high = percentile_sorted(&zs, 98.0);
            let radius = (x_high - x_low).max(z_high - z_low) / 2.0;
            let middle = [
                (x_low + x_high) / 2.0,
                percentile_sorted(&ys, 98.0) - radius,
                (z_low + z_high) / 2.0,
            ];
            let a = vec3_add(mat3_mul_vec3(&inv_r, middle), inv_t);
            let ar = [round3(a[0]), round3(a[1]), round3(a[2])];
            colliders.push(ColliderDef {
                bone: bone_name,
                a: ar,
                b: ar,
                radius: round3(radius),
            });
            continue;
        }

        let mut center = [0.0; 3];
        for p in &cloud {
            center = vec3_add(center, *p);
        }
        center = vec3_scale(center, 1.0 / cloud.len() as f64);
        let axis = principal_axis_3x3(&cloud, center);
        let mut along = Vec::with_capacity(cloud.len());
        let mut radial = Vec::with_capacity(cloud.len());
        for &p in &cloud {
            let d = vec3_sub(p, center);
            let al = vec3_dot(d, axis);
            let rad_v = vec3_sub(d, vec3_scale(axis, al));
            along.push(al);
            radial.push(vec3_norm(rad_v));
        }
        along.sort_by(|a, b| a.partial_cmp(b).unwrap());
        radial.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let radius = percentile_sorted(&radial, 85.0);
        let low = percentile_sorted(&along, 3.0);
        let high = percentile_sorted(&along, 97.0);
        let half = ((high - low) / 2.0 - radius).max(0.0);
        let middle = vec3_add(center, vec3_scale(axis, (low + high) / 2.0));
        let a = vec3_add(mat3_mul_vec3(&inv_r, vec3_sub(middle, vec3_scale(axis, half))), inv_t);
        let b = vec3_add(mat3_mul_vec3(&inv_r, vec3_add(middle, vec3_scale(axis, half))), inv_t);
        colliders.push(ColliderDef {
            bone: bone_name,
            a: [round3(a[0]), round3(a[1]), round3(a[2])],
            b: [round3(b[0]), round3(b[1]), round3(b[2])],
            radius: round3(radius),
        });
    }
    Ok(colliders)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CharacterEntry {
    pub id: String,
    pub name: String,
    pub bone_map: String,
    pub mod_name: String,
    #[serde(default)]
    pub custom_mesh: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_character: Option<String>,
    #[serde(skip)]
    pub skeleton_dir: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CharactersFile {
    #[serde(default)]
    pub characters: Vec<CharacterEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BundleSummary {
    pub character: CharacterEntry,
    pub bones: usize,
    pub primitives: usize,
    pub vertices: usize,
    pub indices: usize,
    pub textures: usize,
    pub colliders: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub morph_vertices: Option<usize>,
    /// Materials without a colour texture; the game shows those parts plain white.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub untextured: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
/// Guards characters.json: importing from the game runs without holding the app state.
static CHARACTERS_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn lock_characters_file() -> std::sync::MutexGuard<'static, ()> {
    CHARACTERS_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn write_character_bundle(
    char_id: &str,
    display_name: &str,
    skeleton_dir: &Path,
    bones: &[BoneJson],
    sections_meta: &[SectionDef],
    prim_clouds: &[PrimCloud<'_>],
    pos_bytes: &[u8],
    vec_bytes: &[u8],
    uv_bytes: &[u8],
    col_bytes: &[u8],
    b8_bytes: &[u8],
    b16_bytes: &[u8],
    idx_bytes: &[u8],
    host_id: &str,
    shared_skin_dds: &str,
    extra_bone_map: BTreeMap<String, serde_json::Value>,
    source_kind: Option<&str>,
    base_character: Option<&str>,
    texture_count: usize,
) -> Result<BundleSummary> {
    if char_id.is_empty()
        || !char_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        bail!("角色代號只能使用小寫英文、數字與底線：{char_id}");
    }
    let host = crate::bake::load_host_by_id(host_id, Some(skeleton_dir))?;
    let bone_names: HashSet<&str> = bones.iter().map(|b| b.name.as_str()).collect();

    let mesh_dir = skeleton_dir.join("meshes").join(char_id);
    let tex_dir = mesh_dir.join("Textures");
    fs::create_dir_all(&mesh_dir)?;
    fs::create_dir_all(&tex_dir)?;

    for &(role, _, _) in FALLBACK_COLORS {
        let fb = tex_dir.join(format!("_fallback_{role}.dds"));
        if !fb.is_file() {
            write_fallback_dds(&fb, role)?;
        }
    }

    let vertex_total = pos_bytes.len() / 12;
    let index_total = idx_bytes.len() / 4;
    write_atomic(&mesh_dir.join("Position.buf"), pos_bytes)?;
    write_atomic(&mesh_dir.join("Vector.buf"), vec_bytes)?;
    write_atomic(&mesh_dir.join("Texcoord.buf"), uv_bytes)?;
    write_atomic(&mesh_dir.join("Color.buf"), col_bytes)?;
    write_atomic(&mesh_dir.join("Blend8.buf"), b8_bytes)?;
    write_atomic(&mesh_dir.join("Blend16.buf"), b16_bytes)?;
    write_atomic(&mesh_dir.join("Index.buf"), idx_bytes)?;

    let colliders = measure_colliders_from_primitives(bones, prim_clouds)?;
    let host_props: Vec<PropDef> = host
        .props
        .into_iter()
        .filter(|p| bone_names.contains(p.socket_bone.as_str()))
        .collect();

    let bone_map_name = format!("{char_id}_bone_map.json");
    let mut bmap_obj = serde_json::Map::new();
    bmap_obj.insert("character_id".into(), serde_json::json!(char_id));
    bmap_obj.insert("display_name".into(), serde_json::json!(display_name));
    bmap_obj.insert("custom_mesh".into(), serde_json::json!(true));
    bmap_obj.insert("mesh_dir".into(), serde_json::json!(format!("meshes/{char_id}")));
    bmap_obj.insert("host".into(), serde_json::json!(host_id));
    bmap_obj.insert("vb0_hash".into(), serde_json::json!(host.vb0_hash));
    bmap_obj.insert("cb_hash".into(), serde_json::json!(host.cb_hash));
    bmap_obj.insert("vertex_count".into(), serde_json::json!(vertex_total));
    bmap_obj.insert("index_count".into(), serde_json::json!(index_total));
    bmap_obj.insert("shared_skin_dds".into(), serde_json::json!(shared_skin_dds));
    for (k, v) in extra_bone_map {
        bmap_obj.insert(k, v);
    }
    bmap_obj.insert("bones".into(), serde_json::to_value(bones)?);
    bmap_obj.insert("sections".into(), serde_json::to_value(sections_meta)?);

    write_atomic(
        &skeleton_dir.join(&bone_map_name),
        serde_json::to_string_pretty(&serde_json::Value::Object(bmap_obj))?.as_bytes(),
    )?;
    write_atomic(
        &skeleton_dir.join(format!("{char_id}_bone_map.colliders.json")),
        serde_json::to_string_pretty(&CollidersFile {
            colliders: colliders.clone(),
        })?
        .as_bytes(),
    )?;
    write_atomic(
        &skeleton_dir.join(format!("{char_id}_bone_map.props.json")),
        serde_json::to_string_pretty(&PropsFile { props: host_props })?.as_bytes(),
    )?;

    let _guard = lock_characters_file();
    let chars_file = skeleton_dir.join("characters.json");
    let mut chars_data: CharactersFile = if chars_file.is_file() {
        serde_json::from_str(&fs::read_to_string(&chars_file)?)?
    } else {
        CharactersFile {
            characters: Vec::new(),
        }
    };
    let entry = CharacterEntry {
        id: char_id.to_string(),
        name: display_name.to_string(),
        bone_map: bone_map_name,
        mod_name: format!("WuWaBodyAnim_{char_id}"),
        custom_mesh: true,
        host: host_id.to_string(),
        source_kind: source_kind.map(|s| s.to_string()),
        base_character: base_character.map(|s| s.to_string()),
        skeleton_dir: skeleton_dir.to_string_lossy().into_owned(),
    };
    if let Some(pos) = chars_data
        .characters
        .iter()
        .position(|c| c.id == char_id)
    {
        chars_data.characters[pos] = entry.clone();
    } else {
        chars_data.characters.push(entry.clone());
    }
    write_atomic(
        &chars_file,
        serde_json::to_string_pretty(&chars_data)?.as_bytes(),
    )?;

    let untextured: Vec<String> = sections_meta
        .iter()
        .filter(|s| !matches!(s.kind.as_str(), "star" | "hidden"))
        .filter(|s| !s.textures.contains_key("diffuse"))
        .map(|s| s.material.clone())
        .collect();
    if !untextured.is_empty() {
        crate::diag::warn(
            "IMPORT",
            &format!("missing textures: {char_id}: {}", untextured.join(", ")),
        );
    }

    Ok(BundleSummary {
        character: entry,
        bones: bones.len(),
        primitives: sections_meta.len(),
        vertices: vertex_total,
        indices: index_total,
        textures: texture_count,
        colliders: colliders.len(),
        morph_vertices: None,
        untextured,
    })
}

pub fn switch_character_host(
    char_id: &str,
    new_host_id: &str,
    skeleton_dir: &Path,
) -> Result<CharacterEntry> {
    let host = crate::bake::load_host_by_id(new_host_id, Some(skeleton_dir))?;
    let _guard = lock_characters_file();
    let chars_file = skeleton_dir.join("characters.json");
    let mut chars_data: CharactersFile = serde_json::from_str(&fs::read_to_string(&chars_file)?)?;
    let pos = chars_data
        .characters
        .iter()
        .position(|c| c.id == char_id)
        .with_context(|| format!("找不到角色：{char_id}"))?;
    if !chars_data.characters[pos].custom_mesh {
        bail!("原生已持有角色不需要切換替換宿主");
    }
    let map_path = skeleton_dir.join(&chars_data.characters[pos].bone_map);
    let mut bmap: serde_json::Value = serde_json::from_str(&fs::read_to_string(&map_path)?)?;
    let bone_names: HashSet<String> = bmap
        .get("bones")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|b| b.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    if let Some(obj) = bmap.as_object_mut() {
        obj.insert("host".into(), serde_json::json!(new_host_id));
        obj.insert("vb0_hash".into(), serde_json::json!(host.vb0_hash));
        obj.insert("cb_hash".into(), serde_json::json!(host.cb_hash));
    }
    write_atomic(&map_path, serde_json::to_string_pretty(&bmap)?.as_bytes())?;

    let host_props: Vec<PropDef> = host
        .props
        .into_iter()
        .filter(|p| bone_names.contains(&p.socket_bone))
        .collect();
    write_atomic(
        &skeleton_dir.join(format!("{char_id}_bone_map.props.json")),
        serde_json::to_string_pretty(&PropsFile { props: host_props })?.as_bytes(),
    )?;

    chars_data.characters[pos].host = new_host_id.to_string();
    let updated = chars_data.characters[pos].clone();
    write_atomic(
        &chars_file,
        serde_json::to_string_pretty(&chars_data)?.as_bytes(),
    )?;
    Ok(updated)
}

// ---- GLB (glTF 2.0 binary) Importer ---------------------------------------------------------
pub struct GlbReader {
    pub json: serde_json::Value,
    pub bin: Vec<u8>,
}

impl GlbReader {
    pub fn load(path: &Path) -> Result<Self> {
        let data = fs::read(path).with_context(|| format!("failed to read GLB {}", path.display()))?;
        if data.len() < 12 || &data[0..4] != b"glTF" {
            bail!("{} 不是有效的 glTF 2.0 (.glb) 檔案", path.display());
        }
        let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let length = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        if version != 2 {
            bail!("{} 不是 glTF 2.0", path.display());
        }
        let mut offset = 12usize;
        let mut json_val = serde_json::Value::Null;
        let mut bin = Vec::new();
        while offset + 8 <= length.min(data.len()) {
            let size = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
            let kind = &data[offset + 4..offset + 8];
            let end = (offset + 8 + size).min(data.len());
            if kind == b"JSON" {
                json_val = serde_json::from_slice(&data[offset + 8..end])?;
            } else if &kind[..3] == b"BIN" {
                bin = data[offset + 8..end].to_vec();
            }
            offset += 8 + size;
        }
        Ok(Self {
            json: json_val,
            bin,
        })
    }

    pub fn accessor_f32(&self, index: usize) -> Result<(Vec<f32>, usize, usize)> {
        let acc = &self.json["accessors"][index];
        let bv_idx = acc["bufferView"].as_u64().context("missing bufferView")? as usize;
        let view = &self.json["bufferViews"][bv_idx];
        let ctype = acc["componentType"].as_u64().context("missing componentType")? as u32;
        let ncomp = match acc["type"].as_str().unwrap_or("SCALAR") {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            other => bail!("unsupported glTF accessor type {other}"),
        };
        let count = acc["count"].as_u64().unwrap_or(0) as usize;
        let normalized = acc["normalized"].as_bool().unwrap_or(false);
        let elem_sz = match ctype {
            5120 | 5121 => 1usize,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            other => bail!("unsupported glTF componentType {other}"),
        };
        let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
            + acc["byteOffset"].as_u64().unwrap_or(0) as usize;
        let stride = view["byteStride"]
            .as_u64()
            .map(|v| v as usize)
            .filter(|&v| v > 0)
            .unwrap_or(elem_sz * ncomp);

        let mut out = Vec::with_capacity(count * ncomp);
        for i in 0..count {
            let row = start + i * stride;
            for k in 0..ncomp {
                let p = row + k * elem_sz;
                let v = match ctype {
                    5120 => {
                        let raw = self.bin[p] as i8 as f32;
                        if normalized { (raw / 127.0).max(-1.0) } else { raw }
                    }
                    5121 => {
                        let raw = self.bin[p] as f32;
                        if normalized { raw / 255.0 } else { raw }
                    }
                    5122 => {
                        let raw = i16::from_le_bytes(self.bin[p..p + 2].try_into().unwrap()) as f32;
                        if normalized { (raw / 32767.0).max(-1.0) } else { raw }
                    }
                    5123 => {
                        let raw = u16::from_le_bytes(self.bin[p..p + 2].try_into().unwrap()) as f32;
                        if normalized { raw / 65535.0 } else { raw }
                    }
                    5125 => u32::from_le_bytes(self.bin[p..p + 4].try_into().unwrap()) as f32,
                    5126 => f32::from_le_bytes(self.bin[p..p + 4].try_into().unwrap()),
                    _ => unreachable!(),
                };
                out.push(v);
            }
        }
        Ok((out, count, ncomp))
    }

    pub fn skeleton_game_cm(&self, skin_index: usize) -> Result<(Vec<BoneJson>, Vec<usize>)> {
        let skins = self
            .json
            .get("skins")
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
            .context("此 .glb 不含骨架（skins）資料，請在 FModel 選擇角色主模型（R2T1...Md10011.glb）")?;
        let nodes = self.json["nodes"]
            .as_array()
            .context("GLB missing nodes")?;
        let skin = &skins[skin_index];
        let joints: Vec<usize> = skin["joints"]
            .as_array()
            .context("skin missing joints")?
            .iter()
            .map(|v| v.as_u64().unwrap_or(0) as usize)
            .collect();

        let mut parent_of: HashMap<usize, i32> = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                for ch in children {
                    parent_of.insert(ch.as_u64().unwrap_or(0) as usize, i as i32);
                }
            }
        }
        let slot: HashMap<usize, usize> = joints.iter().enumerate().map(|(i, &n)| (n, i)).collect();
        let (ibm_flat, ibm_cnt, _) = self.accessor_f32(
            skin["inverseBindMatrices"]
                .as_u64()
                .context("missing inverseBindMatrices")? as usize,
        )?;

        struct RawBone {
            old_index: usize,
            name: String,
            old_parent: i32,
            bind_cm: [[f64; 4]; 3],
        }
        let mut raw_bones = Vec::with_capacity(joints.len().min(ibm_cnt));
        for (i, &node_idx) in joints.iter().enumerate() {
            let base = i * 16;
            // glTF MAT4 is column-major -> row r col c = ibm_flat[base + c*4 + r]
            let mut ibm_m: Mat4 = MAT4_IDENTITY;
            for r in 0..4 {
                for c in 0..4 {
                    ibm_m[r][c] = ibm_flat[base + c * 4 + r] as f64;
                }
            }
            let bind_gltf = crate::math::mat4_inv_affine(&ibm_m);
            // PERM = [[1,0,0],[0,0,1],[0,1,0]] -> swap rows 1<->2 and cols 1<->2 of 3x3
            let perm = |idx: usize| -> usize {
                match idx {
                    1 => 2,
                    2 => 1,
                    _ => idx,
                }
            };
            let mut bind_cm = [[0.0_f64; 4]; 3];
            for r in 0..3 {
                for c in 0..3 {
                    bind_cm[r][c] =
                        ((bind_gltf[perm(r)][perm(c)] * 1e6).round()) / 1e6;
                }
                bind_cm[r][3] =
                    ((bind_gltf[perm(r)][3] * 100.0 * 1e6).round()) / 1e6;
            }
            let bname = nodes[node_idx]
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("node{node_idx}"));
            let op = parent_of
                .get(&node_idx)
                .and_then(|&pn| slot.get(&(pn as usize)).copied())
                .map(|v| v as i32)
                .unwrap_or(-1);
            raw_bones.push(RawBone {
                old_index: i,
                name: bname,
                old_parent: op,
                bind_cm,
            });
        }

        let mut ordered = Vec::with_capacity(raw_bones.len());
        let mut old_to_new: HashMap<usize, usize> = HashMap::new();
        let mut remaining: Vec<RawBone> = raw_bones;
        while !remaining.is_empty() {
            let mut progressed = false;
            let mut next_rem = Vec::new();
            for b in remaining {
                if b.old_parent < 0 || old_to_new.contains_key(&(b.old_parent as usize)) {
                    let new_idx = ordered.len();
                    old_to_new.insert(b.old_index, new_idx);
                    ordered.push(BoneJson {
                        index: Some(new_idx),
                        name: b.name,
                        parent: if b.old_parent < 0 {
                            -1
                        } else {
                            old_to_new[&(b.old_parent as usize)] as i32
                        },
                        bind_matrix_cm: b.bind_cm,
                    });
                    progressed = true;
                } else {
                    next_rem.push(b);
                }
            }
            if !progressed {
                bail!("骨架含有循環父子關係");
            }
            remaining = next_rem;
        }
        let remap: Vec<usize> = (0..ordered.len()).map(|i| old_to_new[&i]).collect();
        Ok((ordered, remap))
    }
}

fn parse_mi_json(mi_path: &Path) -> (i32, HashMap<String, String>) {
    let Ok(raw) = fs::read_to_string(mi_path) else {
        return (0, HashMap::new());
    };
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return (0, HashMap::new());
    };
    if let Some(arr) = val.as_array() {
        val = arr.first().cloned().unwrap_or(serde_json::Value::Null);
    }
    let parse_bm_str = |s: &str| -> i32 {
        let up = s.to_ascii_uppercase();
        if up.contains("TRANSLUCENT") || up.contains("ADDITIVE") || up.contains("ALPHACOMPOSITE") {
            2
        } else if up.contains("MASKED") || up.contains("ALPHA") {
            1
        } else {
            0
        }
    };
    let blend_mode = val
        .get("BlendMode")
        .and_then(|v| {
            v.as_i64()
                .map(|n| n as i32)
                .or_else(|| v.as_str().map(parse_bm_str))
        })
        .or_else(|| {
            val.pointer("/Properties/BasePropertyOverrides/BlendMode")
                .or_else(|| val.pointer("/Properties/BlendMode"))
                .and_then(|v| v.as_str().map(parse_bm_str))
        })
        .unwrap_or(0);
    let mut textures = HashMap::new();
    let extract_obj_name = |oname: &str| -> String {
        if let Some(rest) = oname.split('\'').nth(1) {
            rest.to_string()
        } else {
            oname.to_string()
        }
    };
    if let Some(map) = val.get("Textures").and_then(|v| v.as_object()) {
        for (k, v) in map {
            if let Some(oname) = v.get("ObjectName").and_then(|x| x.as_str()) {
                textures.insert(k.clone(), extract_obj_name(oname));
            } else if let Some(s) = v.as_str() {
                let tail = s.rsplit('/').next().unwrap_or(s);
                let stem = tail.split('.').next().unwrap_or(tail);
                textures.insert(k.clone(), stem.to_string());
            }
        }
    }
    if let Some(arr) = val.pointer("/Properties/TextureParameterValues").and_then(|v| v.as_array()) {
        for tp in arr {
            let pname = tp.pointer("/ParameterInfo/Name").and_then(|v| v.as_str()).unwrap_or("");
            let oname = tp.pointer("/ParameterValue/ObjectName").and_then(|v| v.as_str()).unwrap_or("");
            if !pname.is_empty() && !oname.is_empty() {
                textures.insert(pname.to_string(), extract_obj_name(oname));
            }
        }
    }
    (blend_mode, textures)
}

pub fn resolve_material_textures(model_dir: &Path, mat_name: &str) -> (i32, HashMap<String, PathBuf>) {
    let (blend_mode, tex) = parse_mi_json(&model_dir.join(format!("{mat_name}.json")));
    let (_, ol_tex) = parse_mi_json(&model_dir.join(format!("{mat_name}_OL.json")));

    let pick = |keys: &[&str], suffix_fallbacks: &[&str]| -> Option<PathBuf> {
        for &k in keys {
            if let Some(tname) = tex.get(k) {
                let cand = model_dir.join(format!("{tname}.png"));
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
        for &sfx in suffix_fallbacks {
            let sfx_low = sfx.to_ascii_lowercase();
            for tname in tex.values() {
                if tname.to_ascii_lowercase().ends_with(&sfx_low) {
                    let cand = model_dir.join(format!("{tname}.png"));
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
        let stem = mat_name.strip_prefix("MI_").unwrap_or(mat_name);
        for &sfx in suffix_fallbacks {
            let cand = model_dir.join(format!("T_{stem}{sfx}.png"));
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    };

    let mut found = HashMap::new();
    let d_png = pick(&["MainTex", "PM_Diffuse"], &["_D"]);
    if let Some(ref p) = d_png {
        found.insert("diffuse".into(), p.clone());
    }
    let ol_hit = ol_tex
        .get("MainTex")
        .or_else(|| ol_tex.get("PM_Diffuse"))
        .map(|n| model_dir.join(format!("{n}.png")))
        .filter(|p| p.is_file());
    if let Some(olp) = ol_hit {
        found.insert("outline_diffuse".into(), olp);
    } else if let Some(dp) = d_png {
        found.insert("outline_diffuse".into(), dp);
    }
    if let Some(p) = pick(&["Normal_Roughness_Metallic", "PM_Normals"], &["_N"]) {
        found.insert("normal".into(), p);
    }
    if let Some(p) = pick(&["MaskTex"], &["_HM"]) {
        found.insert("hair_mask".into(), p);
    }
    if let Some(p) = pick(&["TypeMask"], &["_ID"]) {
        if p.file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase().ends_with("_id"))
            .unwrap_or(false)
        {
            found.insert("id_mask".into(), p);
        }
    }
    if let Some(p) = pick(&["TypeMask"], &["_FTM"]) {
        if p.file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase().ends_with("_ftm"))
            .unwrap_or(false)
        {
            found.insert("type_mask".into(), p);
        }
    }
    if let Some(p) = pick(&["RegionIDTex"], &["_RGID"]) {
        found.insert("region_id".into(), p);
    }
    if let Some(p) = pick(&["Ramp"], &["_Skin"]) {
        found.insert("skin".into(), p);
    } else if let Ok(rd) = fs::read_dir(model_dir) {
        let mut skins: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .map(|n| n.starts_with("T_") && n.ends_with("_Skin.png"))
                        .unwrap_or(false)
            })
            .collect();
        skins.sort();
        if let Some(s0) = skins.into_iter().next() {
            found.insert("skin".into(), s0);
        }
    }
    (blend_mode, found)
}

pub fn import_fmodel_glb(
    glb_path: &Path,
    char_id: &str,
    display_name: &str,
    skeleton_dir: &Path,
    host_id: &str,
    progress: &dyn Fn(&str),
) -> Result<BundleSummary> {
    let glb_abs = glb_path.canonicalize().unwrap_or_else(|_| glb_path.to_path_buf());
    progress(&format!(
        "讀取 FModel 模型：{}…",
        glb_abs.file_name().and_then(|s| s.to_str()).unwrap_or("")
    ));
    let glb = GlbReader::load(&glb_abs)?;
    let (bones, joint_remap) = glb.skeleton_game_cm(0)?;
    let parents: Vec<i32> = bones.iter().map(|b| b.parent).collect();

    let tex_dir = skeleton_dir.join("meshes").join(char_id).join("Textures");
    fs::create_dir_all(&tex_dir)?;

    let j = &glb.json;
    let mesh = &j["meshes"][0];
    let prims = mesh["primitives"].as_array().context("mesh missing primitives")?;
    let model_dir = glb_abs.parent().unwrap_or_else(|| Path::new("."));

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
    let mut converted_textures: HashMap<(String, bool, bool, bool), String> = HashMap::new();
    let mut shared_skin_dds = String::new();
    let mut vertex_offset = 0u32;
    let mut index_offset = 0usize;

    for (pi, prim) in prims.iter().enumerate() {
        let attrs = &prim["attributes"];
        let mat_name = prim
            .get("material")
            .and_then(|v| v.as_u64())
            .and_then(|mi| j["materials"][mi as usize]["name"].as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Prim{pi}"));
        let (blend_mode, tex_paths) = resolve_material_textures(model_dir, &mat_name);
        let kind = if mat_name.to_ascii_lowercase().ends_with("_ol")
            && !tex_paths.contains_key("diffuse")
        {
            "hidden"
        } else {
            classify_primitive(&mat_name, blend_mode)
        };

        let (raw_pos, vcount, _) =
            glb.accessor_f32(attrs["POSITION"].as_u64().context("missing POSITION")? as usize)?;
        let mut pos_cm = Vec::with_capacity(vcount);
        for v in 0..vcount {
            let p = [
                raw_pos[v * 3] * 100.0,
                raw_pos[v * 3 + 2] * 100.0,
                raw_pos[v * 3 + 1] * 100.0,
            ];
            pos_cm.push(p);
            pos_bytes.extend_from_slice(&p[0].to_le_bytes());
            pos_bytes.extend_from_slice(&p[1].to_le_bytes());
            pos_bytes.extend_from_slice(&p[2].to_le_bytes());
        }

        let nrm_flat = attrs
            .get("NORMAL")
            .and_then(|v| v.as_u64())
            .map(|idx| glb.accessor_f32(idx as usize))
            .transpose()?
            .map(|(d, _, _)| d);
        let tan_flat = attrs
            .get("TANGENT")
            .and_then(|v| v.as_u64())
            .map(|idx| glb.accessor_f32(idx as usize))
            .transpose()?
            .map(|(d, _, _)| d);

        let to_snorm8 = |v: f32| -> u8 {
            ((v.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8
        };
        for v in 0..vcount {
            let (tx, ty, tz, tw) = match &tan_flat {
                Some(tf) => (tf[v * 4], tf[v * 4 + 2], tf[v * 4 + 1], -tf[v * 4 + 3]),
                None => (1.0, 0.0, 0.0, 1.0),
            };
            let (nx, ny, nz) = match &nrm_flat {
                Some(nf) => (nf[v * 3], nf[v * 3 + 2], nf[v * 3 + 1]),
                None => (0.0, 0.0, 1.0),
            };
            vec_bytes.extend_from_slice(&[
                to_snorm8(tx),
                to_snorm8(ty),
                to_snorm8(tz),
                to_snorm8(tw),
                to_snorm8(nx),
                to_snorm8(ny),
                to_snorm8(nz),
                to_snorm8(1.0),
            ]);
        }

        let uv0 = attrs
            .get("TEXCOORD_0")
            .and_then(|v| v.as_u64())
            .map(|idx| glb.accessor_f32(idx as usize))
            .transpose()?
            .map(|(d, _, _)| d);
        let mut uv_layers = Vec::with_capacity(4);
        for uvi in 0..4 {
            let key = format!("TEXCOORD_{uvi}");
            let layer = if let Some(idx) = attrs.get(&key).and_then(|v| v.as_u64()) {
                Some(glb.accessor_f32(idx as usize)?.0)
            } else {
                None
            };
            uv_layers.push(layer);
        }
        for v in 0..vcount {
            for uvi in 0..4 {
                let (u, vv) = if let Some(l) = &uv_layers[uvi] {
                    (l[v * 2], l[v * 2 + 1])
                } else if let Some(l0) = &uv0 {
                    (l0[v * 2], l0[v * 2 + 1])
                } else {
                    (0.0, 0.0)
                };
                uv_bytes.extend_from_slice(&f16::from_f32(u).to_le_bytes());
                uv_bytes.extend_from_slice(&f16::from_f32(vv).to_le_bytes());
            }
        }

        let col_acc = attrs
            .get("_UE_COLOR_0")
            .or_else(|| attrs.get("COLOR_0"))
            .and_then(|v| v.as_u64());
        if let Some(cidx) = col_acc {
            let (col_flat, _, ncomp) = glb.accessor_f32(cidx as usize)?;
            let is_norm = j["accessors"][cidx as usize]["normalized"]
                .as_bool()
                .unwrap_or(false)
                || j["accessors"][cidx as usize]["componentType"].as_u64() == Some(5126);
            let scale = if is_norm { 255.0 } else { 1.0 };
            for v in 0..vcount {
                for k in 0..4 {
                    let byte = if k < ncomp {
                        (col_flat[v * ncomp + k] * scale)
                            .clamp(0.0, 255.0)
                            .round() as u8
                    } else {
                        255
                    };
                    col_bytes.push(byte);
                }
            }
        } else {
            col_bytes.extend(std::iter::repeat_n(255u8, vcount * 4));
        }

        let (j0_flat, _, _) = glb.accessor_f32(
            attrs["JOINTS_0"]
                .as_u64()
                .context("missing JOINTS_0")? as usize,
        )?;
        let (w0_flat, _, _) = glb.accessor_f32(
            attrs["WEIGHTS_0"]
                .as_u64()
                .context("missing WEIGHTS_0")? as usize,
        )?;
        let extra_jw = match (
            attrs.get("JOINTS_1").and_then(|v| v.as_u64()),
            attrs.get("WEIGHTS_1").and_then(|v| v.as_u64()),
        ) {
            (Some(ji), Some(wi)) => Some((
                glb.accessor_f32(ji as usize)?.0,
                glb.accessor_f32(wi as usize)?.0,
            )),
            _ => None,
        };

        let mut joints4 = Vec::with_capacity(vcount);
        let mut weights4 = Vec::with_capacity(vcount);
        for v in 0..vcount {
            if let Some((ref j1f, ref w1f)) = extra_jw {
                let mut pairs = [(0i32, 0.0f32); 8];
                for k in 0..4 {
                    let raw0 = (j0_flat[v * 4 + k] as usize).min(joint_remap.len() - 1);
                    pairs[k] = (joint_remap[raw0] as i32, w0_flat[v * 4 + k]);
                    let raw1 = (j1f[v * 4 + k] as usize).min(joint_remap.len() - 1);
                    pairs[4 + k] = (joint_remap[raw1] as i32, w1f[v * 4 + k]);
                }
                pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                joints4.push([pairs[0].0, pairs[1].0, pairs[2].0, pairs[3].0]);
                weights4.push([pairs[0].1, pairs[1].1, pairs[2].1, pairs[3].1]);
            } else {
                let mut jr = [0i32; 4];
                let mut wr = [0.0f32; 4];
                for k in 0..4 {
                    let raw = (j0_flat[v * 4 + k] as usize).min(joint_remap.len() - 1);
                    jr[k] = joint_remap[raw] as i32;
                    wr[k] = w0_flat[v * 4 + k];
                }
                joints4.push(jr);
                weights4.push(wr);
            }
        }

        let (loc_j, u8_w, local_to_skel) = compact_primitive_bones(&joints4, &weights4, &parents);
        for v in 0..vcount {
            b8_bytes.extend_from_slice(&loc_j[v]);
            b8_bytes.extend_from_slice(&u8_w[v]);
            b16_bytes.extend_from_slice(&loc_j[v]);
            b16_bytes.extend_from_slice(&[0u8; 4]);
            b16_bytes.extend_from_slice(&u8_w[v]);
            b16_bytes.extend_from_slice(&[0u8; 4]);
        }

        let (idx_flat, icount, _) =
            glb.accessor_f32(prim["indices"].as_u64().context("missing indices")? as usize)?;
        for idxf in idx_flat {
            let val = (idxf as u32) + vertex_offset;
            idx_bytes.extend_from_slice(&val.to_le_bytes());
        }

        owned_clouds.push(OwnedCloud {
            kind,
            pos_cm,
            joints4,
            weights4,
        });

        progress(&format!(
            "轉換貼圖：{mat_name}（{vcount} 頂點，{} 根驅動骨）…",
            local_to_skel.len()
        ));
        let mut role_dds = HashMap::new();
        for (role, png_path) in tex_paths {
            let srgb = matches!(role.as_str(), "diffuse" | "outline_diffuse" | "skin");
            let is_normal = role == "normal";
            let force_opaque =
                blend_mode >= 1 && matches!(role.as_str(), "diffuse" | "outline_diffuse");
            let cache_key = (
                png_path.to_string_lossy().into_owned(),
                srgb,
                force_opaque,
                is_normal,
            );
            if !converted_textures.contains_key(&cache_key) {
                let stem = png_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("tex");
                let suffix_tag = if force_opaque { "_opaque" } else { "" };
                let dds_name = format!("{stem}{suffix_tag}.dds");
                png_to_dds(
                    &png_path,
                    &tex_dir.join(&dds_name),
                    srgb,
                    force_opaque,
                    is_normal,
                    MAX_TEXTURE_SIZE,
                )?;
                converted_textures.insert(cache_key.clone(), dds_name);
            }
            let dds = converted_textures[&cache_key].clone();
            if role == "skin" && shared_skin_dds.is_empty() {
                shared_skin_dds = dds.clone();
            }
            role_dds.insert(role, dds);
        }

        sections_meta.push(SectionDef {
            section: pi,
            kind: kind.to_string(),
            auto_kind: None,
            material: mat_name,
            blend_mode: Some(blend_mode),
            opacity: if kind == "alpha" { Some(0.42) } else { None },
            opacity_from_blend: false,
            first_index: index_offset,
            index_count: icount,
            vertex_count: vcount,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: local_to_skel,
            textures: role_dds,
        });
        vertex_offset += vcount as u32;
        index_offset += icount;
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
    extra.insert(
        "source_glb".into(),
        serde_json::json!(glb_abs.to_string_lossy()),
    );

    write_character_bundle(
        char_id,
        display_name,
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
        None,
        None,
        converted_textures.len(),
    )
}

#[cfg(test)]
mod role_codename_tests {
    use super::*;

    #[test]
    fn game_mesh_stems_use_official_character_names() {
        // Direct read names characters from the mesh stem, which often differs from the
        // playable name. These stems are the current official models.
        let cases = [
            ("Taidaonv", "10011", "taidaonv", "緋雪"),
            ("Taidaonv", "20011", "taidaonv_skin2", "緋雪（外觀 2）"),
            ("Micai", "10011", "micai", "丹瑾"),
            ("Baer", "10011", "baer", "莫特斐"),
            ("Maxiaofang", "10011", "maxiaofang", "熾霞"),
            ("Kamola", "10011", "kamola", "珂萊塔"),
            ("BaiLian", "10011", "bailian", "白芷"),
            ("Jueyuan", "10011", "jueyuan", "維里奈"),
            ("Taohua", "10011", "taohua", "桃祈"),
            ("Daniya", "10011", "daniya", "達妮婭"),
            ("QianXia", "10011", "qianxia", "千咲"),
            ("Luosela", "10011", "luosela", "洛瑟菈"),
            ("Qingxiao", "10011", "qingxiao", "清宵"),
            ("Jingran", "10011", "jingran", "景燃"),
            ("Luhesi", "10011", "luhesi", "陸·赫斯"),
            ("Luxier", "10011", "luxier", "露希爾"),
            ("Xuanling", "10011", "xuanling", "秧秧·玄翎"),
            ("Katixiya", "10011", "katixiya", "卡提希婭"),
            ("Xin", "10011", "xin", "心"),
            ("Suoming", "10011", "suoming", "鎖暝"),
            ("Lili", "10011", "lili", "莉莉"),
        ];
        for (stem, code, id, name) in cases {
            assert_eq!(
                resolve_role_codename(stem, code),
                (id.to_string(), name.to_string()),
                "{stem} Md{code}"
            );
        }
    }

    #[test]
    fn saved_ids_refresh_to_official_names() {
        assert_eq!(official_character_name("taidaonv").as_deref(), Some("緋雪"));
        assert_eq!(
            official_character_name("taidaonv_skin2").as_deref(),
            Some("緋雪（外觀 2）")
        );
        assert_eq!(official_character_name("micai").as_deref(), Some("丹瑾"));
        assert_eq!(official_character_name("baer").as_deref(), Some("莫特斐"));
        assert_eq!(official_character_name("rover_male"), None);
        assert_eq!(official_character_name("katixiya").as_deref(), Some("卡提希婭"));
        assert_eq!(official_character_name("xin").as_deref(), Some("心"));
    }
}

#[cfg(test)]
mod native_shading_alpha_tests {
    use super::*;

    fn solid(alpha: u8) -> Vec<u8> {
        [180, 140, 120, alpha].repeat(64)
    }

    #[test]
    fn native_wuwa_shading_alpha_is_not_coverage() {
        assert!(is_wuwa_native_shading_alpha(102));
        assert!(!sampled_alpha_is_coverage(102));
        assert!(sampled_alpha_is_coverage(40));
        assert!(opacity_matches_native_wuwa_shading(102.0 / 255.0));
        assert!(!opacity_matches_native_wuwa_shading(0.35));
        assert!(diffuse_uses_native_wuwa_shading_alpha(&solid(102)));
        assert!(!diffuse_uses_native_wuwa_shading_alpha(&solid(40)));
        assert!(!diffuse_uses_native_wuwa_shading_alpha(&solid(220)));
    }

    #[test]
    fn old_native_opacity_is_cleared_unless_author_blend() {
        let tmp = std::env::temp_dir().join(format!("wai_native_opacity_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("Textures")).unwrap();
        write_dds_rgba8(&tmp.join("Textures").join("body.dds"), 8, 8, &solid(102), true).unwrap();

        let mut inferred = crate::skeleton::SectionDef {
            section: 0,
            kind: "alpha".into(),
            auto_kind: None,
            material: "transparentbody".into(),
            blend_mode: Some(2),
            opacity: Some(102.0 / 255.0),
            opacity_from_blend: false,
            first_index: 0,
            index_count: 3,
            vertex_count: 3,
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: BTreeMap::new(),
            textures: HashMap::from([("diffuse".into(), "body.dds".into())]),
        };
        let mut authored = inferred.clone();
        authored.opacity_from_blend = true;
        authored.opacity = Some(0.4);

        neutralize_false_native_section_opacity(std::slice::from_mut(&mut inferred), &tmp);
        neutralize_false_native_section_opacity(std::slice::from_mut(&mut authored), &tmp);
        let _ = fs::remove_dir_all(&tmp);

        assert_eq!(inferred.opacity, None);
        assert_eq!(inferred.kind, "cloth");
        assert_eq!(authored.opacity, Some(0.4));
        assert_eq!(authored.kind, "alpha");
    }
}

