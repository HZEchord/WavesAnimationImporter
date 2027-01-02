use crate::bake::{
    bake_slots_to_mod_ext, load_host_by_id, write_atomic, HostProfile, MAX_SLOTS, MOD_NAME,
};
use crate::deps::{app_root_dir, find_game, game_root_of};
use crate::face_morph::{inspect_character_active_morphs, shared_emotion_presets};
use crate::fbx::load_fbx_motions;
use crate::fmodel_char::{
    import_fmodel_glb, switch_character_host, BundleSummary, CharacterEntry, CharactersFile,
    PART_KINDS,
};
use crate::gltf_anim::load_gltf_motions;
use crate::group_bake::{
    add_partners_ext, stage_partners, write_spawn_config_ext, LiveStageOptions, PartnerMode,
    PartnerSpec, StagePlace, MAX_PARTNERS,
};
use crate::interaction::{
    ensure_sounds_folders, ContactAnalysis, InteractionAudioConfig,
};
use crate::live_bridge::clean_live_buffers;
use crate::pair_align::{is_pair, placement, MotionOrigin, Moved, PairPlacement};
use crate::paired::{
    compute_partner_gaze_yaw, find_preset, generate_host_interaction_clip,
    generate_natural_idle_clip, Placement,
};
use crate::pak_reader::{
    discover_pak_characters, ensure_character_morph_buffers, import_character_from_store,
    KuroPakStore, PakCharacterCandidate, CHARACTER_PREFIX,
};
use crate::retarget::{leg_height_scale, retarget, MotionSource, RetargetOptions};
use crate::skeleton::{Clip, SectionDef, Skeleton, FORMAT_NAME};
use crate::vmd::VmdMotion;
use crate::wwmi_base::PakSource;
use crate::wwmi_mod_import::{
    import_host_from_wwmi_mod, import_wwmi_mod, load_wwmi_import_meta, mod_options_from_source,
    require_wwmi_source, write_wwmi_import_meta, WwmiImportMeta,
};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use regex::Regex;
pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "m4a", "flac", "ogg"];
pub const MIN_TRIM_SECONDS: f64 = 0.2;
const MAX_PAIR_ZIP_BYTES: u64 = 128 * 1024 * 1024;
static CLIP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct PartnerConfigEntry {
    pub character: String,
    #[serde(default)]
    pub right: f64,
    #[serde(default = "default_forward")]
    pub forward: f64,
    #[serde(default)]
    pub up: f64,
    #[serde(default = "default_yaw")]
    pub yaw: f64,
    #[serde(default)]
    pub alternate: bool,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn default_forward() -> f64 {
    48.0
}
fn default_yaw() -> f64 {
    180.0
}
fn default_mode() -> String {
    "spawn".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PairCalibration {
    #[serde(default)]
    pub right: f64,
    #[serde(default = "default_forward")]
    pub forward: f64,
    #[serde(default)]
    pub up: f64,
    #[serde(default = "default_yaw")]
    pub yaw: f64,
    #[serde(default)]
    pub contact_offset: [f64; 3],
    #[serde(default)]
    pub attach_offset: [f64; 3],
    #[serde(default = "default_attach_mode")]
    pub attach_mode: String,
    #[serde(default)]
    pub breast_partner_hands: bool,
    #[serde(default)]
    pub breast_host_hands: bool,
    #[serde(default = "default_palm_anchor_pct")]
    pub palm_anchor_pct: f64,
    #[serde(default)]
    pub hand_breast_offset: [f64; 3],
    #[serde(default = "default_foot_mode")]
    pub foot_mode: String,
    #[serde(default)]
    pub foot_sole_rot: [f64; 3],
}

impl Default for PairCalibration {
    fn default() -> Self {
        Self {
            right: 0.0,
            forward: default_forward(),
            up: 0.0,
            yaw: default_yaw(),
            contact_offset: [0.0; 3],
            attach_offset: [0.0; 3],
            attach_mode: default_attach_mode(),
            breast_partner_hands: false,
            breast_host_hands: false,
            palm_anchor_pct: default_palm_anchor_pct(),
            hand_breast_offset: [0.0; 3],
            foot_mode: default_foot_mode(),
            foot_sole_rot: [0.0; 3],
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Settings {
    #[serde(default)]
    pub wwmi_mods_dir: String,
    #[serde(default)]
    pub blender_path: String,
    #[serde(default)]
    pub game_dir: String,
    #[serde(default)]
    pub fmodel_exports_dir: String,
    #[serde(default)]
    pub xxmi_root: String,
    #[serde(default)]
    pub setup_done: bool,
    #[serde(default)]
    pub motion_dirs: Vec<String>,
    /// Where the motion files of converted clips were, by clip id.
    #[serde(default)]
    pub motion_files: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub hair_physics: bool,
    #[serde(default = "default_true")]
    pub chest_physics: bool,
    #[serde(default = "default_true")]
    pub foot_ik: bool,
    #[serde(default = "default_true")]
    pub compact_buffers: bool,
    #[serde(default = "default_true")]
    pub spawn_enabled: bool,
    #[serde(default)]
    pub hide_host: bool,
    #[serde(default)]
    pub host_vis_mode: u8,
    #[serde(default)]
    pub paired_1to1: bool,
    #[serde(default)]
    pub contact_offset: [f64; 3],
    #[serde(default)]
    pub bgm_map: BTreeMap<String, String>,
    #[serde(default = "default_bgm_vol")]
    pub bgm_volume: i32,
    #[serde(default = "default_true")]
    pub bgm_sync_keys: bool,
    #[serde(default)]
    pub host_native_pose: BTreeMap<String, bool>,
    #[serde(default)]
    pub host_pose_action: BTreeMap<String, String>,
    #[serde(default)]
    pub applied: BTreeMap<String, String>,
    #[serde(default)]
    pub slots: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub partners: BTreeMap<String, Vec<PartnerConfigEntry>>,
    #[serde(default = "default_character")]
    pub character: String,
    #[serde(default)]
    pub bone_overrides: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    pub no_numpad_mode: bool,
    #[serde(default)]
    pub expr_preset: usize,
    #[serde(default)]
    pub expr_blend: f64,
    #[serde(default)]
    pub expr_smile: f64,
    #[serde(default)]
    pub expr_eye: f64,
    #[serde(default)]
    pub expr_mouth: f64,
    #[serde(default)]
    pub expr_brow: f64,
    #[serde(default)]
    pub expr_gaze: f64,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_attach_mode")]
    pub attach_mode: String,
    #[serde(default)]
    pub attach_offset: [f64; 3],
    #[serde(default)]
    pub pair_calibrations: BTreeMap<String, PairCalibration>,
    #[serde(default)]
    pub bone_rot_offsets: BTreeMap<String, BTreeMap<String, [f64; 3]>>,
    #[serde(default)]
    pub climax_auto_link: bool,
    #[serde(default)]
    pub climax_without_contact: bool,
    #[serde(default = "default_climax_set")]
    pub climax_expr_set: usize,
    #[serde(default = "default_climax_thresh")]
    pub climax_threshold: f64,
    #[serde(default = "default_true")]
    pub show_climax_bar: bool,
    #[serde(default)]
    pub liquid_enabled: bool,
    #[serde(default)]
    pub audio_link_enabled: bool,
    #[serde(default = "default_sfx_vol")]
    pub sfx_impact_vol: i32,
    #[serde(default = "default_sfx_vol")]
    pub sfx_oral_vol: i32,
    #[serde(default = "default_climax_vol")]
    pub sfx_climax_vol: i32,
    #[serde(default = "default_voice_mode")]
    pub voice_mode: String,
    #[serde(default = "default_voice_vol")]
    pub voice_vol: i32,
    #[serde(default = "default_oral_girth_pct")]
    pub oral_girth_pct: f64,
    #[serde(default)]
    pub oral_lip_margin_cm: f64,
    #[serde(default)]
    pub breast_partner_hands: bool,
    #[serde(default)]
    pub breast_host_hands: bool,
    #[serde(default = "default_palm_anchor_pct")]
    pub palm_anchor_pct: f64,
    #[serde(default)]
    pub hand_breast_offset: [f64; 3],
    #[serde(default = "default_foot_mode")]
    pub foot_mode: String,
    #[serde(default)]
    pub foot_sole_rot: [f64; 3],
    #[serde(default = "default_eye_follow_mode")]
    pub eye_follow_mode: String,
    #[serde(default = "default_pct_100")]
    pub hair_physics_strength: f64,
    #[serde(default = "default_pct_100")]
    pub cloth_physics_strength: f64,
    #[serde(default = "default_true")]
    pub keep_back_hair_behind: bool,
    #[serde(default = "default_climax_trigger_mode")]
    pub climax_trigger_mode: String,
    #[serde(default)]
    pub climax_cues: BTreeMap<String, Vec<f64>>,
    #[serde(default)]
    pub partner_voice_packs: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn default_true() -> bool {
    true
}
fn default_bgm_vol() -> i32 {
    70
}
fn default_character() -> String {
    "rover_male".to_string()
}
/// "auto": the UI follows the system language until the user picks one.
fn default_language() -> String {
    "auto".to_string()
}
fn default_attach_mode() -> String {
    "auto".to_string()
}
fn default_climax_set() -> usize {
    1
}
fn default_climax_thresh() -> f64 {
    1.0
}
fn default_sfx_vol() -> i32 {
    70
}
fn default_climax_vol() -> i32 {
    80
}
fn default_voice_mode() -> String {
    "off".to_string()
}
fn default_voice_vol() -> i32 {
    75
}
fn default_oral_girth_pct() -> f64 {
    72.0
}
fn default_palm_anchor_pct() -> f64 {
    55.0
}
fn default_foot_mode() -> String {
    "auto".to_string()
}
fn default_eye_follow_mode() -> String {
    "host_face".to_string()
}
fn default_pct_100() -> f64 {
    100.0
}
fn default_climax_trigger_mode() -> String {
    "auto".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wwmi_mods_dir: String::new(),
            blender_path: String::new(),
            game_dir: String::new(),
            fmodel_exports_dir: String::new(),
            xxmi_root: String::new(),
            setup_done: false,
            motion_dirs: Vec::new(),
            motion_files: BTreeMap::new(),
            hair_physics: true,
            chest_physics: true,
            foot_ik: true,
            compact_buffers: true,
            spawn_enabled: true,
            hide_host: false,
            host_vis_mode: 0,
            paired_1to1: false,
            contact_offset: [0.0, 0.0, 0.0],
            bgm_map: BTreeMap::new(),
            bgm_volume: 70,
            bgm_sync_keys: true,
            host_native_pose: BTreeMap::new(),
            host_pose_action: BTreeMap::new(),
            applied: BTreeMap::new(),
            slots: BTreeMap::new(),
            partners: BTreeMap::new(),
            character: "rover_male".to_string(),
            bone_overrides: BTreeMap::new(),
            no_numpad_mode: false,
            expr_preset: 0,
            expr_blend: 0.0,
            expr_smile: 0.0,
            expr_eye: 0.0,
            expr_mouth: 0.0,
            expr_brow: 0.0,
            expr_gaze: 0.0,
            language: default_language(),
            attach_mode: "auto".to_string(),
            attach_offset: [0.0, 0.0, 0.0],
            pair_calibrations: BTreeMap::new(),
            bone_rot_offsets: BTreeMap::new(),
            climax_auto_link: false,
            climax_without_contact: false,
            climax_expr_set: 1,
            climax_threshold: 1.0,
            show_climax_bar: true,
            liquid_enabled: false,
            audio_link_enabled: false,
            sfx_impact_vol: 70,
            sfx_oral_vol: 70,
            sfx_climax_vol: 80,
            voice_mode: "off".to_string(),
            voice_vol: 75,
            oral_girth_pct: 72.0,
            oral_lip_margin_cm: 0.0,
            breast_partner_hands: false,
            breast_host_hands: false,
            palm_anchor_pct: 55.0,
            hand_breast_offset: [0.0, 0.0, 0.0],
            foot_mode: "auto".to_string(),
            foot_sole_rot: [0.0, 0.0, 0.0],
            eye_follow_mode: "host_face".to_string(),
            hair_physics_strength: 100.0,
            cloth_physics_strength: 100.0,
            keep_back_hair_behind: true,
            climax_trigger_mode: "auto".to_string(),
            climax_cues: BTreeMap::new(),
            partner_voice_packs: BTreeMap::new(),
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClipEntry {
    pub id: String,
    pub name: String,
    pub character: String,
    pub kind: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub frames: usize,
    #[serde(default = "default_fps")]
    pub fps: f64,
    #[serde(default)]
    pub duration: f64,
    #[serde(rename = "loop", default = "default_true")]
    pub loop_anim: bool,
    #[serde(default)]
    pub in_place: bool,
    #[serde(default)]
    pub paired_1to1: bool,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub imported: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trim: Option<[f64; 2]>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn default_fps() -> f64 {
    30.0
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LibraryIndex {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub clips: Vec<ClipEntry>,
}

fn default_version() -> u32 {
    1
}

impl Default for LibraryIndex {
    fn default() -> Self {
        Self {
            version: 1,
            clips: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct StagePair {
    pub id: String,
    pub name: String,
    #[serde(alias = "character", default)]
    pub host_id: String,
    #[serde(alias = "host_native_pose", default)]
    pub host_keep_native: bool,
    #[serde(default)]
    pub host_pose_action: String,
    #[serde(default)]
    pub hide_host: bool,
    #[serde(default = "default_true")]
    pub spawn_enabled: bool,
    #[serde(default)]
    pub paired_1to1: bool,
    #[serde(default)]
    pub contact_offset: [f64; 3],
    #[serde(default)]
    pub host_slots: BTreeMap<String, String>,
    #[serde(default)]
    pub partners: Vec<PartnerConfigEntry>,
    #[serde(alias = "created", default)]
    pub saved: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PairsFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub pairs: Vec<StagePair>,
}

impl Default for PairsFile {
    fn default() -> Self {
        Self {
            version: 1,
            pairs: Vec::new(),
        }
    }
}

pub fn load_characters(
    app_skeleton_dir: &Path,
    data_skeleton_dir: Option<&Path>,
) -> Vec<CharacterEntry> {
    let mut order: Vec<String> = Vec::new();
    let mut by_id: HashMap<String, CharacterEntry> = HashMap::new();

    let builtin = [
        CharacterEntry {
            id: "rover_male".into(),
            name: "漂泊者（男）".into(),
            bone_map: "rover_male_bone_map.json".into(),
            mod_name: "WuWaBodyAnim".into(),
            custom_mesh: false,
            host: String::new(),
            source_kind: None,
            base_character: None,
            skeleton_dir: String::new(),
        },
        CharacterEntry {
            id: "yangyang".into(),
            name: "秧秧".into(),
            bone_map: "yangyang_bone_map.json".into(),
            mod_name: "WuWaBodyAnim_yangyang".into(),
            custom_mesh: false,
            host: String::new(),
            source_kind: None,
            base_character: None,
            skeleton_dir: String::new(),
        },
    ];
    for c in builtin {
        order.push(c.id.clone());
        by_id.insert(c.id.clone(), c);
    }

    let mut dirs = vec![app_skeleton_dir.to_path_buf()];
    if let Some(d) = data_skeleton_dir {
        if d != app_skeleton_dir {
            dirs.push(d.to_path_buf());
        }
    }
    let _guard = crate::fmodel_char::lock_characters_file();
    for sdir in dirs {
        let cf = sdir.join("characters.json");
        if !cf.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&cf) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<CharactersFile>(&raw) else {
            continue;
        };
        for mut c in parsed.characters {
            c.skeleton_dir = sdir.to_string_lossy().into_owned();
            if !by_id.contains_key(&c.id) {
                order.push(c.id.clone());
            }
            by_id.insert(c.id.clone(), c);
        }
    }

    order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect()
}

fn strip_motion_prefix(raw: &str) -> &str {
    let s = raw.trim();
    for pfx in ["clip:", "file:", "reuse:"] {
        if let Some(rest) = s.strip_prefix(pfx) {
            return rest.trim();
        }
    }
    s
}

fn strip_verbatim_prefix(raw: &str) -> String {
    // `\\?\UNC\server\share` is the long form of `\\server\share`. Versions 1.2.5 and 1.2.6
    // saved it without the prefix, so that form is repaired too.
    for unc in [r"\\?\UNC\", r"UNC\"] {
        if let Some(rest) = raw.strip_prefix(unc) {
            return format!(r"\\{rest}");
        }
    }
    raw.strip_prefix(r"\\?\").unwrap_or(raw).to_string()
}

pub fn normalize_bgm_key(name: &str) -> String {
    let cleaned = strip_motion_prefix(name);
    Path::new(cleaned)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cleaned)
        .to_ascii_lowercase()
}

pub fn find_matching_bgm(source_name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let raw = source_name.trim();
    if raw.is_empty() {
        return None;
    }
    let p = Path::new(raw);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").trim();
    if stem.is_empty() {
        return None;
    }
    let re_strip =
        Regex::new(r"(?i)(?:[_\-\s]*(?:motion|dance|anim|vmd|fbx|1p|2p|paired|loop))+$").unwrap();
    let alt_stem = re_strip.replace(stem, "").trim().to_string();
    let mut candidate_stems = vec![stem.to_ascii_lowercase()];
    let alt_low = alt_stem.to_ascii_lowercase();
    if !alt_low.is_empty() && !candidate_stems.contains(&alt_low) {
        candidate_stems.push(alt_low);
    }

    let mut search = Vec::new();
    if p.is_absolute() {
        if let Some(par) = p.parent().filter(|d| d.is_dir()) {
            search.push(par.to_path_buf());
        }
    }
    for dir in dirs {
        if dir.is_dir() && !search.iter().any(|d| d == dir) {
            search.push(dir.clone());
            if let Ok(rd) = fs::read_dir(dir) {
                let mut subdirs: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|d| d.is_dir())
                    .collect();
                subdirs.sort();
                for sub in subdirs {
                    if !search.iter().any(|d| d == &sub) {
                        search.push(sub);
                    }
                }
            }
        }
    }

    for folder in &search {
        for st in &candidate_stems {
            for ext in AUDIO_EXTENSIONS {
                let direct = folder.join(format!("{st}.{ext}"));
                if direct.is_file() {
                    return Some(fs::canonicalize(&direct).unwrap_or(direct));
                }
            }
        }
        if let Ok(rd) = fs::read_dir(folder) {
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for child in entries {
                if !child.is_file() {
                    continue;
                }
                let ext_ok = child
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| AUDIO_EXTENSIONS.iter().any(|&ae| ae.eq_ignore_ascii_case(e)))
                    .unwrap_or(false);
                let stem_ok = child
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| candidate_stems.contains(&s.to_ascii_lowercase()))
                    .unwrap_or(false);
                if ext_ok && stem_ok {
                    return Some(fs::canonicalize(&child).unwrap_or(child));
                }
            }
        }
    }
    None
}

fn short_id_hex(seed: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(seed.as_bytes());
    let digest = hasher.finalize();
    format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3], digest[4]
    )
}

fn unique_salt_u64() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let seq = CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
    nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn now_stamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    format!("{yr:04}-{m:02}-{d:02} {hour:02}:{min:02}")
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for ent in fs::read_dir(src)? {
        let ent = ent?;
        let p = ent.path();
        let target = dst.join(ent.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else {
            fs::copy(&p, &target)?;
        }
    }
    Ok(())
}

pub fn deploy(
    build_dir: &Path,
    mods_dir: &Path,
    active_mod_name: &str,
) -> Result<PathBuf> {
    if !mods_dir.is_dir() {
        fs::create_dir_all(mods_dir)?;
    }

    if let Ok(rd) = fs::read_dir(mods_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_dir() {
                continue;
            }
            let name = ent.file_name().to_string_lossy().into_owned();
            if name == active_mod_name {
                continue;
            }
            if name == format!("DISABLED_{active_mod_name}") {
                let _ = fs::remove_dir_all(&p);
                continue;
            }
            if name.starts_with("WuWaArmAnim") {
                let disabled = mods_dir.join(format!("DISABLED_{name}"));
                if disabled.exists() {
                    let _ = fs::remove_dir_all(&disabled);
                }
                let _ = fs::rename(&p, &disabled);
                continue;
            }
            if (name == "WuWaBodyAnim" || name.starts_with("WuWaBodyAnim_"))
                && !name.starts_with("DISABLED_")
            {
                let disabled = mods_dir.join(format!("DISABLED_{name}"));
                if disabled.exists() {
                    let _ = fs::remove_dir_all(&disabled);
                }
                let _ = fs::rename(&p, &disabled);
            }
        }
    }

    let _ = clean_live_buffers(mods_dir);
    let dst = mods_dir.join(active_mod_name);
    let staging = mods_dir.join(format!(".staging_{}_{}", active_mod_name, std::process::id()));
    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    copy_dir_recursive(build_dir, &staging)?;
    if dst.exists() {
        let _ = clean_live_buffers(&dst);
        fs::remove_dir_all(&dst)?;
    }
    fs::rename(&staging, &dst)?;
    Ok(dst)
}

pub fn resolve_default_app_root() -> PathBuf {
    let exe_root = app_root_dir();
    if exe_root.join("skeletons").is_dir() || exe_root.join("userdata").is_dir() {
        return exe_root;
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("skeletons").is_dir() || cwd.join("userdata").is_dir() {
            return cwd;
        }
    }
    exe_root
}

pub fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_dir() {
            total += dir_size_bytes(&p);
        } else if let Ok(m) = ent.metadata() {
            total += m.len();
        }
    }
    total
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplySummary {
    pub frames: usize,
    pub fps: f64,
    pub sections: usize,
    pub bytes: u64,
    /// Mods by others that change the same on-field character; they are only reported.
    pub conflicts: Vec<String>,
}

pub struct Library {
    pub app_root: PathBuf,
    pub data_dir: PathBuf,
    pub clips_dir: PathBuf,
    pub skeletons_write_dir: PathBuf,
    pub settings: Settings,
    pub index: LibraryIndex,
    pub pairs: PairsFile,
    pub characters: Vec<CharacterEntry>,
}

pub struct PakJob {
    game_dir: PathBuf,
    skeletons_dir: PathBuf,
    tools_dir: PathBuf,
    user_keys: PathBuf,
    custom_ids: Vec<String>,
}

impl PakJob {
    pub fn discover(&self, progress: &dyn Fn(&str)) -> Result<Vec<PakCharacterCandidate>> {
        discover_pak_characters(
            &self.game_dir,
            &self.skeletons_dir,
            &self.custom_ids,
            Some(&self.tools_dir),
            progress,
        )
    }

    /// Reload the library's characters afterwards, also when this fails part-way.
    pub fn import(
        &self,
        targets: &[(String, String, String)],
        host_id: &str,
        progress: &dyn Fn(&str),
    ) -> Result<Vec<BundleSummary>> {
        static RUNNING: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let Ok(_running) = RUNNING.try_lock() else {
            bail!("上一次的角色匯入還在進行，請等它完成後再試。");
        };
        let mut store = KuroPakStore::new(
            &self.game_dir,
            &self.skeletons_dir,
            Some(&self.tools_dir),
            Some(&self.user_keys),
            true,
            CHARACTER_PREFIX,
            progress,
        )?;
        store.require_characters()?;
        let mut out = Vec::new();
        for (vfs_path, cid, dname) in targets {
            out.push(import_character_from_store(
                &mut store,
                vfs_path,
                cid,
                dname,
                &self.skeletons_dir,
                host_id,
                progress,
            )?);
        }
        Ok(out)
    }
}

/// How a stage in the game compares with the characters chosen in the window.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct StageSync {
    /// Someone was chosen who is not part of the stage.
    pub missing: bool,
    /// Someone was removed, but this stage cannot hide single characters.
    pub cannot_hide: bool,
}

/// Placement for everyone baked into the stage. Who is no longer wanted gets hidden, and the
/// others keep their own place even when the list became shorter.
fn place_on_stage(wanted: &[PartnerConfigEntry], mod_ini: &str) -> (Vec<StagePlace>, StageSync) {
    let place = |p: &PartnerConfigEntry, shown| StagePlace {
        mode: PartnerMode::from_opts(Some(p.mode.as_str()), p.alternate),
        right: p.right,
        forward: p.forward,
        up: p.up,
        yaw: p.yaw,
        shown,
    };
    let stage = stage_partners(mod_ini);
    if stage.is_empty() {
        let baked = (1..=6).filter(|n| mod_ini.contains(&format!("global $p{n}_right = "))).count();
        let sync = StageSync { missing: wanted.len() > baked, cannot_hide: wanted.len() < baked };
        // With fewer characters there is no telling who is who: leave everyone in place.
        let known = if sync.cannot_hide { &[] } else { wanted };
        return (known.iter().take(baked).map(|p| place(p, None)).collect(), sync);
    }
    let mut left: Vec<&PartnerConfigEntry> = wanted.iter().collect();
    let mut sync = StageSync { missing: false, cannot_hide: false };
    let placed = stage
        .iter()
        .map(|(mode, id)| {
            let same = |p: &&PartnerConfigEntry| p.character == *id && place(p, None).mode == *mode;
            if let Some(k) = left.iter().position(same) {
                return place(left.remove(k), Some(true));
            }
            sync.cannot_hide |= *mode == PartnerMode::Alternate;
            StagePlace { mode: *mode, right: 0.0, forward: 0.0, up: 0.0, yaw: 0.0, shown: Some(false) }
        })
        .collect();
    sync.missing = !left.is_empty();
    (placed, sync)
}

impl Library {
    pub fn open(app_root: Option<&Path>, data_dir: Option<&Path>) -> Result<Self> {
        let app_root = app_root
            .map(|p| p.to_path_buf())
            .unwrap_or_else(resolve_default_app_root);
        let data_dir = data_dir
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| app_root.join("userdata"));
        let clips_dir = data_dir.join("clips");
        fs::create_dir_all(&data_dir)?;
        fs::create_dir_all(&clips_dir)?;
        crate::diag::set_data_dir(&data_dir);

        let app_skeletons = app_root.join("skeletons");
        let data_skeletons = data_dir.join("skeletons");
        let skeletons_write_dir = if data_skeletons.is_dir() || !app_skeletons.is_dir() {
            data_skeletons
        } else {
            app_skeletons.clone()
        };

        let settings_path = data_dir.join("settings.json");
        let mut settings: Settings = if settings_path.is_file() {
            serde_json::from_str(&fs::read_to_string(&settings_path)?)?
        } else {
            Settings::default()
        };
        if settings.host_vis_mode == 0 && settings.hide_host {
            settings.host_vis_mode = 3;
        } else {
            settings.hide_host = settings.host_vis_mode == 3;
        }
        // An old switch that only ever changed the preview; pairs are recognised by themselves now.
        settings.paired_1to1 = false;

        let lib_path = data_dir.join("library.json");
        let index: LibraryIndex = if lib_path.is_file() {
            serde_json::from_str(&fs::read_to_string(&lib_path)?)?
        } else {
            LibraryIndex::default()
        };

        let pairs_path = data_dir.join("pairs.json");
        let pairs: PairsFile = if pairs_path.is_file() {
            serde_json::from_str(&fs::read_to_string(&pairs_path)?)?
        } else {
            PairsFile::default()
        };

        let characters = load_characters(&app_root.join("skeletons"), Some(&skeletons_write_dir));

        let mut lib = Self {
            app_root,
            data_dir,
            clips_dir,
            skeletons_write_dir,
            settings,
            index,
            pairs,
            characters,
        };
        if lib.character_by_id(&lib.settings.character).is_none() {
            lib.settings.character = "rover_male".to_string();
        }
        Ok(lib)
    }

    pub fn user_keys_path(&self) -> PathBuf {
        self.data_dir.join("wuwa_keys.json")
    }

    pub fn keys_status(&self) -> serde_json::Value {
        let uk = self.user_keys_path();
        let (mk, dk) = crate::pak_reader::load_wuwa_aes_keys(&self.skeletons_write_dir, Some(&uk));
        serde_json::json!({
            "has_main_key": !mk.is_empty(),
            "dynamic_keys": dk.len(),
            "user_keys_exists": uk.is_file(),
            "user_keys_path": uk.to_string_lossy(),
        })
    }

    pub fn reload_characters(&mut self) {
        self.characters = load_characters(
            &self.app_root.join("skeletons"),
            Some(&self.skeletons_write_dir),
        );
    }

    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.data_dir)?;
        write_atomic(
            &self.data_dir.join("settings.json"),
            serde_json::to_string_pretty(&self.settings)?.as_bytes(),
        )?;
        write_atomic(
            &self.data_dir.join("library.json"),
            serde_json::to_string_pretty(&self.index)?.as_bytes(),
        )?;
        write_atomic(
            &self.data_dir.join("pairs.json"),
            serde_json::to_string_pretty(&self.pairs)?.as_bytes(),
        )?;
        Ok(())
    }

    pub fn character_by_id(&self, char_id: &str) -> Option<&CharacterEntry> {
        self.characters.iter().find(|c| c.id == char_id)
    }

    pub fn target_host_of(&self, char_id: &str) -> String {
        if let Some(c) = self.character_by_id(char_id) {
            if !c.host.is_empty() {
                return c.host.clone();
            }
        }
        char_id.to_string()
    }

    pub fn springs_enabled(&self) -> bool {
        self.settings.hair_physics || self.settings.chest_physics
    }

    pub fn live_stage_options_with_contact(
        &self,
        char_id: &str,
        contact: Option<ContactAnalysis>,
    ) -> LiveStageOptions {
        let is_male = char_id.starts_with("rover_male");
        let host_vis = if self.settings.hide_host {
            3
        } else {
            self.settings.host_vis_mode.min(3)
        };
        let liquid_mode = contact.map(|c| c.liquid_mode).unwrap_or_else(|| {
            match self.settings.attach_mode.as_str() {
                "mouth" | "chest_mouth" => 2,
                "pelvis" | "chest" | "foot" | "armpit" => 1,
                _ => 0,
            }
        });
        let liquid_anchor = contact.map(|c| c.liquid_anchor).unwrap_or([0.0, 0.0, 0.0]);
        let avg_rate = contact.map(|c| c.avg_contact_rate).unwrap_or(0.5);
        let rate = if self.settings.climax_without_contact {
            0.08
        } else {
            0.08 * (0.35 + avg_rate * 0.9).clamp(0.25, 1.25)
        };
        LiveStageOptions {
            no_numpad: self.settings.no_numpad_mode,
            expr_preset: self.settings.expr_preset,
            expr_blend: self.settings.expr_blend,
            expr_smile: self.settings.expr_smile,
            expr_eye: self.settings.expr_eye,
            expr_mouth: self.settings.expr_mouth,
            expr_brow: self.settings.expr_brow,
            expr_gaze: self.settings.expr_gaze,
            host_vis,
            climax_auto_link: self.settings.climax_auto_link,
            climax_expr_set: self.settings.climax_expr_set.clamp(1, 3),
            climax_rate: rate,
            climax_threshold: self.settings.climax_threshold.clamp(0.5, 2.0),
            liquid_enabled: self.settings.liquid_enabled && is_male,
            liquid_mode,
            liquid_anchor,
            enable_liquid_mesh: is_male,
        }
    }

    pub fn attach_extra_params(&self) -> crate::interaction::AttachExtraParams {
        crate::interaction::AttachExtraParams {
            oral_girth_pct: self.settings.oral_girth_pct.clamp(40.0, 120.0),
            oral_lip_margin_cm: self.settings.oral_lip_margin_cm.clamp(-3.0, 5.0),
            breast_partner_hands: self.settings.breast_partner_hands,
            breast_host_hands: self.settings.breast_host_hands,
            palm_anchor_pct: self.settings.palm_anchor_pct.clamp(0.0, 100.0),
            hand_breast_offset: self.settings.hand_breast_offset,
            foot_mode: self.settings.foot_mode.clone(),
            foot_sole_rot: self.settings.foot_sole_rot,
            eye_follow_mode: self.settings.eye_follow_mode.clone(),
        }
    }

    pub fn active_clip_cues_and_duration(&self) -> (f64, Vec<f64>) {
        let host_id = &self.settings.character;
        let first_partner_clip = self
            .partners_of(host_id)
            .first()
            .and_then(|p| self.slots_of(&p.character).get(&1).cloned());
        let host_clip = self.slots_of(host_id).get(&1).cloned();
        let active_cid = first_partner_clip.or(host_clip);
        let Some(cid) = active_cid else {
            return (0.0, Vec::new());
        };
        let Ok(entry) = self.get_entry(&cid) else {
            return (0.0, Vec::new());
        };
        let (t0, t1) = match entry.trim {
            Some([s, e]) => (s, e),
            None => (0.0, entry.duration),
        };
        let dur = (t1 - t0).max(0.0);
        let mut cues: Vec<f64> = self
            .settings
            .climax_cues
            .get(&cid)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|&t| t >= t0 - 1e-4 && t <= t1 + 1e-4)
            .map(|t| (t - t0).clamp(0.0, dur))
            .collect();
        cues.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        (dur, cues)
    }

    pub fn interaction_audio_config(&self, mouth_active: bool, has_contact: bool) -> InteractionAudioConfig {
        let sounds_dir = ensure_sounds_folders(&self.data_dir)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let active_partner_voice = self
            .partners_of(&self.settings.character)
            .first()
            .and_then(|p| self.settings.partner_voice_packs.get(&p.character))
            .filter(|v| !v.is_empty() && *v != "default")
            .cloned();
        let eff_voice_mode = active_partner_voice.unwrap_or_else(|| self.settings.voice_mode.clone());
        let (clip_duration_sec, climax_cues_sec) = self.active_clip_cues_and_duration();
        let trigger_mode = if self.settings.climax_trigger_mode == "cues" {
            "cues".to_string()
        } else if self.settings.climax_without_contact || self.settings.climax_trigger_mode == "no_contact" {
            "no_contact".to_string()
        } else {
            "auto".to_string()
        };
        InteractionAudioConfig {
            climax_auto_link: self.settings.climax_auto_link,
            climax_without_contact: self.settings.climax_without_contact || trigger_mode == "no_contact",
            climax_trigger_mode: trigger_mode,
            clip_duration_sec,
            climax_cues_sec,
            climax_expr_set: self.settings.climax_expr_set.clamp(1, 3),
            climax_threshold: self.settings.climax_threshold.clamp(0.5, 2.0),
            liquid_enabled: self.settings.liquid_enabled && self.settings.character.starts_with("rover_male"),
            audio_link_enabled: self.settings.audio_link_enabled,
            sfx_impact_vol: self.settings.sfx_impact_vol.clamp(0, 100),
            sfx_oral_vol: self.settings.sfx_oral_vol.clamp(0, 100),
            sfx_climax_vol: self.settings.sfx_climax_vol.clamp(0, 100),
            voice_mode: eff_voice_mode,
            voice_vol: self.settings.voice_vol.clamp(0, 100),
            mouth_active,
            has_contact,
            sounds_dir,
        }
    }

    pub fn set_bone_rot_offset(
        &mut self,
        char_id: &str,
        bone: &str,
        euler_deg: [f64; 3],
    ) -> Result<()> {
        let mag = euler_deg[0].abs() + euler_deg[1].abs() + euler_deg[2].abs();
        if mag < 1e-4 {
            if let Some(m) = self.settings.bone_rot_offsets.get_mut(char_id) {
                m.remove(bone);
                if m.is_empty() {
                    self.settings.bone_rot_offsets.remove(char_id);
                }
            }
        } else {
            let clamped = [
                euler_deg[0].clamp(-90.0, 90.0),
                euler_deg[1].clamp(-90.0, 90.0),
                euler_deg[2].clamp(-90.0, 90.0),
            ];
            self.settings
                .bone_rot_offsets
                .entry(char_id.to_string())
                .or_default()
                .insert(bone.to_string(), clamped);
        }
        self.save()
    }

    pub fn reset_bone_rot_offsets(&mut self, char_id: &str) -> Result<()> {
        if char_id.is_empty() {
            self.settings.bone_rot_offsets.clear();
        } else {
            self.settings.bone_rot_offsets.remove(char_id);
        }
        self.save()
    }

    pub fn scan_character_expressions(&mut self, char_id: &str) -> Result<serde_json::Value> {
        let sk = self.skeleton_of(char_id)?;
        let gdir = self.resolved_game_dir();
        if sk.custom_mesh {
            ensure_character_morph_buffers(
                char_id,
                sk.mesh_dir.as_deref(),
                &self.skeletons_write_dir,
                gdir.as_deref(),
                Some(&self.app_root.join("tools")),
            );
        }
        let native_channels = inspect_character_active_morphs(sk.mesh_dir.as_deref());
        Ok(serde_json::json!({
            "char_id": char_id,
            "shared_emotions": shared_emotion_presets(),
            "native_channels": native_channels,
        }))
    }

    pub fn import_wwmi_host(
        &mut self,
        source: &Path,
        host_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<serde_json::Value> {
        self.ensure_writable_skeleton_seed(None)?;
        let res = import_host_from_wwmi_mod(source, host_id, name, &self.skeletons_write_dir)?;
        self.reload_characters();
        Ok(res)
    }

    pub fn skeleton_of(&self, char_id: &str) -> Result<Skeleton> {
        let mut sk = if let Some(c) = self.character_by_id(char_id) {
            if !c.skeleton_dir.is_empty() {
                let p = Path::new(&c.skeleton_dir).join(&c.bone_map);
                if p.is_file() {
                    Skeleton::load_file(&p)?
                } else {
                    Skeleton::load_any(char_id)?
                }
            } else {
                let d1 = self.skeletons_write_dir.join(&c.bone_map);
                let d2 = self.app_root.join("skeletons").join(&c.bone_map);
                if d1.is_file() {
                    Skeleton::load_file(&d1)?
                } else if d2.is_file() {
                    Skeleton::load_file(&d2)?
                } else {
                    Skeleton::load_any(char_id)?
                }
            }
        } else {
            Skeleton::load_any(char_id)?
        };
        sk.spring_exclude.clear();
        if !self.settings.hair_physics {
            sk.spring_exclude.insert("hair".to_string());
            sk.spring_exclude.insert("cloth".to_string());
        }
        if !self.settings.chest_physics {
            sk.spring_exclude.insert("chest".to_string());
        }
        sk.hair_strength = (self.settings.hair_physics_strength / 100.0).clamp(0.0, 2.0);
        sk.cloth_strength = (self.settings.cloth_physics_strength / 100.0).clamp(0.0, 2.0);
        sk.keep_back_hair_behind = self.settings.keep_back_hair_behind;
        Ok(sk)
    }

    pub fn resolved_game_dir(&self) -> Option<PathBuf> {
        if !self.settings.game_dir.is_empty() {
            if let Some(root) = game_root_of(Path::new(&self.settings.game_dir)) {
                return Some(root);
            }
        }
        let hint = if self.settings.xxmi_root.is_empty() {
            None
        } else {
            Some(Path::new(self.settings.xxmi_root.as_str()))
        };
        // Keep a folder without game files as the last resort, so the error can name it.
        find_game(&[], hint).or_else(|| {
            Some(PathBuf::from(&self.settings.game_dir))
                .filter(|p| !self.settings.game_dir.is_empty() && p.is_dir())
        })
    }

    fn ensure_writable_skeleton_seed(&self, base_char_id: Option<&str>) -> Result<()> {
        let app_sdir = self.app_root.join("skeletons");
        fs::create_dir_all(&self.skeletons_write_dir)?;
        if self.skeletons_write_dir != app_sdir {
            for fn_name in ["characters.json", "hosts.json", "wuwa_keys.json"] {
                let src = app_sdir.join(fn_name);
                let dst = self.skeletons_write_dir.join(fn_name);
                if src.is_file() && !dst.is_file() {
                    fs::copy(&src, &dst)?;
                }
            }
            if let Some(bcid) = base_char_id {
                if let Some(bc) = self.character_by_id(bcid) {
                    let bdir = if !bc.skeleton_dir.is_empty() {
                        PathBuf::from(&bc.skeleton_dir)
                    } else {
                        app_sdir.clone()
                    };
                    if bdir != self.skeletons_write_dir {
                        let stem = Path::new(&bc.bone_map)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("");
                        if !stem.is_empty() {
                            if let Ok(rd) = fs::read_dir(&bdir) {
                                for ent in rd.flatten() {
                                    let p = ent.path();
                                    let fname = ent.file_name().to_string_lossy().into_owned();
                                    if p.is_file() && fname.starts_with(stem) {
                                        let dst = self.skeletons_write_dir.join(&fname);
                                        if !dst.is_file() {
                                            let _ = fs::copy(&p, &dst);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Embedded fallbacks & automatic refresh of built-in host definitions on app upgrades
        let disk_hosts_path = self.skeletons_write_dir.join("hosts.json");
        if !disk_hosts_path.is_file() {
            let hosts = crate::embedded::hosts_json()?;
            write_atomic(&disk_hosts_path, hosts.as_bytes())?;
        } else if let (Ok(emb_raw), Ok(disk_raw)) = (
            crate::embedded::hosts_json(),
            fs::read_to_string(&disk_hosts_path),
        ) {
            if let (Ok(emb_val), Ok(mut disk_val)) = (
                serde_json::from_str::<serde_json::Value>(&emb_raw),
                serde_json::from_str::<serde_json::Value>(&disk_raw),
            ) {
                let mut changed = false;
                if let (Some(emb_hosts), Some(disk_hosts)) = (
                    emb_val.get("hosts").and_then(|v| v.as_object()),
                    disk_val.get_mut("hosts").and_then(|v| v.as_object_mut()),
                ) {
                    for &bid in crate::bake::BUILTIN_HOST_IDS {
                        if let Some(bv) = emb_hosts.get(bid) {
                            if disk_hosts.get(bid) != Some(bv) {
                                disk_hosts.insert(bid.to_string(), bv.clone());
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    if let Ok(pretty) = serde_json::to_string_pretty(&disk_val) {
                        let _ = write_atomic(&disk_hosts_path, pretty.as_bytes());
                    }
                }
            }
        }
        if !self.skeletons_write_dir.join("wuwa_keys.json").is_file() {
            let keys = crate::embedded::wuwa_keys_json()?;
            write_atomic(&self.skeletons_write_dir.join("wuwa_keys.json"), keys.as_bytes())?;
        }
        for id in ["rover_male", "yangyang"] {
            let bmap_path = self.skeletons_write_dir.join(format!("{id}_bone_map.json"));
            let needs_refresh = if !bmap_path.is_file() {
                true
            } else if id == "rover_male" {
                fs::read_to_string(&bmap_path)
                    .map(|s| s.contains("\"3b64306a\""))
                    .unwrap_or(false)
            } else {
                false
            };
            if needs_refresh {
                if let Some((bmap, coll, props)) = crate::embedded::builtin_skeleton_jsons(id)? {
                    write_atomic(&bmap_path, bmap.as_bytes())?;
                    write_atomic(
                        &self.skeletons_write_dir.join(format!("{id}_bone_map.colliders.json")),
                        coll.as_bytes(),
                    )?;
                    write_atomic(
                        &self.skeletons_write_dir.join(format!("{id}_bone_map.props.json")),
                        props.as_bytes(),
                    )?;
                }
            }
        }
        if !self.skeletons_write_dir.join("characters.json").is_file() {
            let seeded = CharactersFile {
                characters: load_characters(&app_sdir, None),
            };
            write_atomic(
                &self.skeletons_write_dir.join("characters.json"),
                serde_json::to_string_pretty(&seeded)?.as_bytes(),
            )?;
        }
        Ok(())
    }

    /// Everything needed to read characters from the game, detached from the library so the
    /// scan does not block the rest of the app.
    pub fn pak_job(&self) -> Result<PakJob> {
        let game_dir = self
            .resolved_game_dir()
            .context("找不到《鳴潮》遊戲資料夾，請先在系統設定指定遊戲位置")?;
        crate::diag::info(
            "PAK",
            &format!(
                "game_dir setting='{}' resolved='{}'",
                self.settings.game_dir,
                game_dir.display()
            ),
        );
        self.ensure_writable_skeleton_seed(None)?;
        Ok(PakJob {
            game_dir,
            skeletons_dir: self.skeletons_write_dir.clone(),
            tools_dir: self.app_root.join("tools"),
            user_keys: self.user_keys_path(),
            custom_ids: self
                .characters
                .iter()
                .filter(|c| c.custom_mesh)
                .map(|c| c.id.clone())
                .collect(),
        })
    }

    /// The game's files, when the game can be found.
    pub fn pak_source(&self) -> Option<PakSource> {
        Some(PakSource {
            game_dir: self.resolved_game_dir()?,
            tools_dir: Some(self.app_root.join("tools")),
            user_keys: Some(self.user_keys_path()),
        })
    }

    pub fn import_wwmi_mod_character_with_vars(
        &mut self,
        source_path: &Path,
        base_character: Option<&str>,
        char_id: Option<&str>,
        display_name: Option<&str>,
        host_id: Option<&str>,
        var_overrides: Option<&HashMap<String, f64>>,
        progress: &dyn Fn(&str),
    ) -> Result<BundleSummary> {
        let base = base_character.map(str::trim).filter(|s| !s.is_empty());
        self.ensure_writable_skeleton_seed(base)?;
        let pak = self.pak_source();
        let s = import_wwmi_mod(
            source_path,
            base,
            &self.skeletons_write_dir,
            char_id,
            display_name,
            host_id,
            pak.as_ref(),
            var_overrides,
            progress,
        )?;
        self.reload_characters();
        Ok(s)
    }

    fn wwmi_character_dir(&self, char_id: &str) -> PathBuf {
        self.character_by_id(char_id)
            .filter(|c| !c.skeleton_dir.is_empty())
            .map(|c| PathBuf::from(&c.skeleton_dir))
            .unwrap_or_else(|| self.skeletons_write_dir.clone())
    }

    fn wwmi_import_meta_of(&self, char_id: &str) -> Result<(CharacterEntry, WwmiImportMeta, PathBuf)> {
        let entry = self
            .character_by_id(char_id)
            .cloned()
            .with_context(|| format!("找不到角色：{char_id}"))?;
        if !entry.custom_mesh || entry.source_kind.as_deref() == Some("pak_direct") {
            bail!("這位角色不是從 WWMI 外觀 Mod 匯入的。");
        }
        let sdir = self.wwmi_character_dir(char_id);
        let bone_map = sdir.join(&entry.bone_map);
        match load_wwmi_import_meta(&sdir, char_id, Some(&bone_map)) {
            Ok(meta) => Ok((entry, meta, sdir)),
            Err(e) => {
                if entry.source_kind.as_deref() == Some("wwmi_mod") {
                    Err(e)
                } else {
                    bail!("這位角色不是從 WWMI 外觀 Mod 匯入的。");
                }
            }
        }
    }

    /// Clothing toggles of an already imported WWMI appearance, using the saved source and vars.
    pub fn list_wwmi_char_toggles(&self, char_id: &str) -> Result<serde_json::Value> {
        let (entry, meta, _) = self.wwmi_import_meta_of(char_id)?;
        let source = require_wwmi_source(&meta.source)?;
        let found = mod_options_from_source(&source)?;
        Ok(serde_json::json!({
            "char_id": entry.id,
            "name": entry.name,
            "source": meta.source,
            "vars": meta.vars,
            "base_character": meta.base_character.or(entry.base_character),
            "host": meta.host.filter(|s| !s.is_empty()).unwrap_or(entry.host),
            "toggles": found.options,
            "unusable": found.unusable,
            "nude_preset": found.nude_preset,
        }))
    }

    /// Re-import the same WWMI character with a new clothing var set.
    pub fn apply_wwmi_char_toggles(
        &mut self,
        char_id: &str,
        var_overrides: Option<&HashMap<String, f64>>,
        progress: &dyn Fn(&str),
    ) -> Result<BundleSummary> {
        let (entry, meta, sdir) = self.wwmi_import_meta_of(char_id)?;
        let source = require_wwmi_source(&meta.source)?;
        let base = meta
            .base_character
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(entry.base_character.as_deref());
        let host = meta
            .host
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(entry.host.as_str());
        let name = meta
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(entry.name.as_str());
        progress(&format!("正在依新的服裝開關重新轉換「{}」…", entry.name));
        let mut merged = var_overrides.cloned().unwrap_or_default();
        if let Ok(found) = mod_options_from_source(&source) {
            let slider_names: HashSet<String> = found
                .options
                .iter()
                .filter(|o| o.slider)
                .map(|o| o.name.to_ascii_lowercase())
                .collect();
            for (k, &v) in &meta.vars {
                let low = k.to_ascii_lowercase();
                if slider_names.contains(&low)
                    && !merged.keys().any(|mk| mk.eq_ignore_ascii_case(k))
                {
                    merged.insert(k.clone(), v);
                }
            }
        }
        let merged_ref = if merged.is_empty() { None } else { Some(&merged) };
        let summary = self.import_wwmi_mod_character_with_vars(
            &source,
            base,
            Some(char_id),
            Some(name),
            Some(host).filter(|s| !s.is_empty()),
            merged_ref,
            progress,
        )?;
        let _ = write_wwmi_import_meta(
            &sdir,
            &WwmiImportMeta {
                char_id: char_id.to_string(),
                source: meta.source,
                vars: merged,
                base_character: base.map(|s| s.to_string()),
                host: Some(host.to_string()).filter(|s| !s.is_empty()),
                name: Some(name.to_string()),
            },
        );
        Ok(summary)
    }

    pub fn import_fmodel_character(
        &mut self,
        glb_path: &Path,
        char_id: &str,
        display_name: &str,
        host_id: &str,
        progress: &dyn Fn(&str),
    ) -> Result<BundleSummary> {
        self.ensure_writable_skeleton_seed(None)?;
        let s = import_fmodel_glb(
            glb_path,
            char_id,
            display_name,
            &self.skeletons_write_dir,
            host_id,
            progress,
        )?;
        self.reload_characters();
        Ok(s)
    }

    pub fn set_character_host(&mut self, char_id: &str, new_host_id: &str) -> Result<CharacterEntry> {
        let sdir = self
            .character_by_id(char_id)
            .filter(|c| !c.skeleton_dir.is_empty())
            .map(|c| PathBuf::from(&c.skeleton_dir))
            .unwrap_or_else(|| self.skeletons_write_dir.clone());
        let updated = switch_character_host(char_id, new_host_id, &sdir)?;
        self.reload_characters();
        Ok(updated)
    }

    pub fn parts_of(&self, char_id: &str) -> Result<Vec<SectionDef>> {
        let sk = self.skeleton_of(char_id)?;
        if !sk.custom_mesh {
            return Ok(Vec::new());
        }
        Ok(sk.sections)
    }

    pub fn set_part_kinds(&mut self, char_id: &str, kinds: &BTreeMap<usize, String>) -> Result<usize> {
        let valid: HashSet<&str> = PART_KINDS.iter().map(|&(k, _)| k).collect();
        for v in kinds.values() {
            if !valid.contains(v.as_str()) {
                bail!("不支援的部位分類：{v}");
            }
        }
        let c = self
            .character_by_id(char_id)
            .cloned()
            .with_context(|| format!("找不到角色：{char_id}"))?;
        let sk_dir = if !c.skeleton_dir.is_empty() {
            PathBuf::from(&c.skeleton_dir)
        } else {
            self.skeletons_write_dir.clone()
        };
        let bmap_path = sk_dir.join(&c.bone_map);
        let mut val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&bmap_path)?)?;
        let mut changed = 0usize;
        if let Some(secs) = val.get_mut("sections").and_then(|v| v.as_array_mut()) {
            for s in secs {
                let sec_idx = s.get("section").and_then(|v| v.as_u64()).map(|n| n as usize);
                if let Some(si) = sec_idx {
                    if let Some(new_kind) = kinds.get(&si) {
                        let cur_kind = s.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                        if cur_kind == new_kind.as_str() {
                            continue;
                        }
                        if let Some(obj) = s.as_object_mut() {
                            if !obj.contains_key("auto_kind") {
                                if let Some(old) = obj.get("kind").cloned() {
                                    obj.insert("auto_kind".into(), old);
                                }
                            }
                            obj.insert("kind".into(), serde_json::json!(new_kind));
                            changed += 1;
                        }
                    }
                }
            }
        }
        if changed > 0 {
            write_atomic(&bmap_path, serde_json::to_string_pretty(&val)?.as_bytes())?;
            self.reload_characters();
        }
        Ok(changed)
    }

    pub fn slots_of(&self, char_id: &str) -> BTreeMap<usize, String> {
        let mut out = BTreeMap::new();
        if let Some(m) = self.settings.slots.get(char_id) {
            for (k, v) in m {
                if let Ok(slot) = k.parse::<usize>() {
                    if (1..=MAX_SLOTS).contains(&slot) && !v.is_empty() {
                        out.insert(slot, v.clone());
                    }
                }
            }
        }
        out
    }

    pub fn slot_of(&self, clip_id: &str) -> usize {
        for slot_map in self.settings.slots.values() {
            for (k, v) in slot_map {
                if v == clip_id {
                    if let Ok(s) = k.parse::<usize>() {
                        return s;
                    }
                }
            }
        }
        0
    }

    pub fn set_slot(&mut self, char_id: &str, slot: usize, clip_id: Option<&str>) -> Result<()> {
        if slot > MAX_SLOTS {
            bail!("快捷槽位必須在 0..={MAX_SLOTS} 之間");
        }
        let m = self.settings.slots.entry(char_id.to_string()).or_default();
        if let Some(cid) = clip_id.filter(|s| !s.is_empty()) {
            m.retain(|_, v| v != cid);
            if slot >= 1 {
                m.insert(slot.to_string(), cid.to_string());
            }
        } else if slot >= 1 {
            m.remove(&slot.to_string());
        }
        self.save()
    }

    pub fn partner_candidates(&self, host_id: &str) -> Vec<CharacterEntry> {
        self.characters
            .iter()
            .filter(|c| c.custom_mesh && c.id != host_id)
            .cloned()
            .collect()
    }

    pub fn partners_of(&self, char_id: &str) -> Vec<PartnerConfigEntry> {
        self.settings
            .partners
            .get(char_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_partners(&mut self, char_id: &str, entries: Vec<PartnerConfigEntry>) -> Result<()> {
        if entries.len() > MAX_PARTNERS {
            bail!("同框／生成角色最多 {MAX_PARTNERS} 位");
        }
        if entries.is_empty() {
            self.settings.partners.remove(char_id);
        } else {
            self.settings.partners.insert(char_id.to_string(), entries);
        }
        self.save()
    }

    pub fn get_entry(&self, clip_id: &str) -> Result<&ClipEntry> {
        self.index
            .clips
            .iter()
            .find(|c| c.id == clip_id)
            .with_context(|| format!("找不到動作：{clip_id}"))
    }

    pub fn trim_of(&self, clip_id: &str) -> Result<(f64, f64)> {
        let e = self.get_entry(clip_id)?;
        Ok(match e.trim {
            Some([s, t]) => (s, t),
            None => (0.0, e.duration),
        })
    }

    pub fn set_trim(&mut self, clip_id: &str, start: f64, end: f64) -> Result<(f64, f64)> {
        let dur = self.get_entry(clip_id)?.duration;
        let s = start.max(0.0).min(dur);
        let e = end.max(0.0).min(dur);
        if e - s < MIN_TRIM_SECONDS {
            bail!("片段至少要 {MIN_TRIM_SECONDS} 秒");
        }
        let entry = self
            .index
            .clips
            .iter_mut()
            .find(|c| c.id == clip_id)
            .unwrap();
        if s <= 1e-6 && e >= dur - 1e-6 {
            entry.trim = None;
        } else {
            let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
            entry.trim = Some([r3(s), r3(e)]);
        }
        self.save()?;
        self.trim_of(clip_id)
    }

    pub fn motion_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut add = |p: PathBuf| {
            if p.is_dir() && !dirs.iter().any(|d| d == &p) {
                dirs.push(p);
            }
        };
        add(self.app_root.join("motions"));
        if let Ok(cwd) = std::env::current_dir() {
            add(cwd.join("motions"));
        }
        for raw in &self.settings.motion_dirs {
            add(PathBuf::from(raw));
        }
        dirs
    }

    /// The files a motion of the stage may come from, how its conversion moved it, and its
    /// length in seconds when known. `in_place` applies to files that are not converted yet.
    fn motion_files(&self, token: &str, in_place: bool, all: &[PathBuf]) -> (Vec<PathBuf>, Moved, Option<f64>) {
        let still = if in_place { Moved::EveryFrame } else { Moved::FirstFrame };
        let is_vmd = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vmd"));
        if let Some(p) = token.strip_prefix("file:").map(PathBuf::from) {
            return (if is_vmd(&p) && p.is_file() { vec![p] } else { Vec::new() }, still, None);
        }
        let reuse = token.strip_prefix("reuse:");
        let Some(entry) = token.strip_prefix("clip:").or(reuse).and_then(|id| self.get_entry(id).ok()) else {
            return (Vec::new(), still, None);
        };
        let known = self.settings.motion_files.get(&entry.id).map(PathBuf::from).filter(|p| p.is_file());
        let files = known
            .iter()
            .chain(all)
            .filter(|p| is_vmd(p) && p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&entry.source)))
            .cloned()
            .collect();
        let moved = if entry.paired_1to1 {
            Moved::Not
        } else if if reuse.is_some() { in_place } else { entry.in_place } {
            Moved::EveryFrame
        } else {
            Moved::FirstFrame
        };
        (files, moved, Some(entry.duration))
    }

    /// Where the partner has to stand if the two motions were made as a pair.
    pub fn pair_placement(
        &self,
        host_id: &str,
        host_motion: &str,
        partner_id: &str,
        partner_motion: &str,
        in_place: bool,
    ) -> Result<Option<PairPlacement>> {
        let all = self.available_motions();
        // The host's motions are always converted with their walking kept.
        let (h_files, h_moved, h_len) = self.motion_files(host_motion, false, &all);
        let (p_files, p_moved, p_len) = self.motion_files(partner_motion, in_place, &all);
        if h_files.is_empty() || p_files.is_empty() {
            return Ok(None);
        }
        let load = |files: &[PathBuf], id: &str, len: Option<f64>| -> Result<Vec<MotionOrigin>> {
            let sk = self.skeleton_of(id)?;
            Ok(files
                .iter()
                .filter_map(|p| MotionOrigin::load(p, &sk).ok())
                // Several motions may share a file name such as "guy.vmd".
                .filter(|m| !len.is_some_and(|l| (m.seconds - l).abs() > 0.1))
                .collect())
        };
        let hosts = load(&h_files, host_id, h_len)?;
        let partners = load(&p_files, partner_id, p_len)?;
        let pairs = || hosts.iter().flat_map(|h| partners.iter().map(move |p| (h, p))).filter(|(h, p)| is_pair(h, p));
        Ok(pairs()
            .find(|(h, p)| h.path.parent() == p.path.parent())
            .or_else(|| pairs().next())
            .map(|(h, p)| placement((h, h_moved), (p, p_moved))))
    }

    pub fn available_motions(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for root in self.motion_dirs() {
            let mut stack = vec![root];
            while let Some(d) = stack.pop() {
                if let Ok(rd) = fs::read_dir(&d) {
                    for ent in rd.flatten() {
                        let p = ent.path();
                        if p.is_dir() {
                            stack.push(p);
                        } else if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                            if matches!(
                                ext.to_ascii_lowercase().as_str(),
                                "vmd" | "fbx" | "glb" | "gltf" | "json"
                            ) {
                                if seen.insert(p.clone()) {
                                    out.push(p);
                                }
                            }
                        }
                    }
                }
            }
        }
        out.sort();
        out
    }

    fn unique_name(&self, desired: &str, skip_id: Option<&str>, char_id: &str) -> String {
        let existing: HashSet<&str> = self
            .index
            .clips
            .iter()
            .filter(|e| e.character == char_id && skip_id != Some(e.id.as_str()))
            .map(|e| e.name.as_str())
            .collect();
        if !existing.contains(desired) {
            return desired.to_string();
        }
        let mut n = 2usize;
        loop {
            let cand = format!("{desired} ({n})");
            if !existing.contains(cand.as_str()) {
                return cand;
            }
            n += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add_clip_entry(
        &mut self,
        clip: &Clip,
        desired_name: &str,
        src_fname: &str,
        kind: &str,
        in_place: bool,
        paired_1to1: bool,
        detail: String,
        char_id: &str,
    ) -> Result<ClipEntry> {
        let final_name = self.unique_name(desired_name, None, char_id);
        let salt = unique_salt_u64();
        let mut cid = short_id_hex(&format!(
            "{char_id}|{src_fname}|{final_name}|{}|{salt}",
            self.index.clips.len()
        ));
        while self.index.clips.iter().any(|c| c.id == cid) {
            cid = short_id_hex(&format!("{cid}|{}", unique_salt_u64()));
        }
        let clip_file = self.clips_dir.join(format!("{cid}.json"));
        write_atomic(&clip_file, clip.to_json_string()?.as_bytes())?;

        let dur = if clip.fps > 0.0 {
            clip.frame_count as f64 / clip.fps
        } else {
            0.0
        };
        let entry = ClipEntry {
            id: cid,
            name: final_name,
            character: char_id.to_string(),
            kind: kind.to_string(),
            source: src_fname.to_string(),
            frames: clip.frame_count,
            fps: clip.fps,
            duration: dur,
            loop_anim: clip.loop_anim,
            in_place,
            paired_1to1,
            detail,
            imported: now_stamp(),
            trim: None,
            extra: BTreeMap::new(),
        };
        self.index.clips.push(entry.clone());
        Ok(entry)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn import_motion_multi(
        &mut self,
        source_path: &Path,
        targets: &[String],
        name_in: Option<&str>,
        loop_anim: bool,
        in_place: bool,
        overrides: Option<&HashMap<String, String>>,
        fixed_scale: Option<f64>,
        preserve_origin: bool,
        scale_reference_character: Option<&str>,
        slot: usize,
    ) -> Result<Vec<ClipEntry>> {
        let ext = source_path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let stem = source_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip");
        let base_name = name_in.filter(|s| !s.trim().is_empty()).unwrap_or(stem);
        let src_fname = source_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(stem);

        let target_list: Vec<String> = if targets.is_empty() {
            vec![self.settings.character.clone()]
        } else {
            targets.to_vec()
        };

        let mut added = Vec::new();
        if ext == "json" {
            for char_id in &target_list {
                let sk = self.skeleton_of(char_id)?;
                let mut clip = Clip::load_file(source_path, Some(&sk))?;
                let eff_name = if let Some(n) = name_in.filter(|s| !s.trim().is_empty()) {
                    n.to_string()
                } else if !clip.name.is_empty() {
                    clip.name.clone()
                } else {
                    stem.to_string()
                };
                clip.loop_anim = loop_anim;
                let detail = format!("{} 條軌道", clip.tracks.len());
                let entry = self.add_clip_entry(
                    &clip, &eff_name, src_fname, "JSON", false, false, detail, char_id,
                )?;
                added.push(entry);
            }
        } else {
            let takes: Vec<(Option<String>, MotionSource)> = match ext.as_str() {
                "vmd" => vec![(None, VmdMotion::load(source_path)?.sample()?)],
                "fbx" => load_fbx_motions(source_path)?,
                "glb" | "gltf" => load_gltf_motions(source_path)?,
                _ => bail!("不支援的動作檔格式：{}", source_path.display()),
            };
            let kind_str = match ext.as_str() {
                "fbx" => "FBX",
                "glb" | "gltf" => "GLTF",
                _ => "VMD",
            };
            let preserve_toe_bind = ext == "vmd";
            let eff_scale = if fixed_scale.is_some() {
                fixed_scale
            } else if let Some(ref_cid) = scale_reference_character.filter(|s| !s.is_empty()) {
                let ref_sk = self.skeleton_of(ref_cid)?;
                let first_src = &takes
                    .first()
                    .context("動作檔內沒有可用軌道")?.1;
                Some(leg_height_scale(first_src, &ref_sk, overrides)?)
            } else {
                None
            };
            let paired_tag = eff_scale.is_some() || preserve_origin;

            for (take_idx, (take_tag, src)) in takes.iter().enumerate() {
                let take_base = if let Some(tn) = take_tag {
                    format!("{base_name} - {tn}")
                } else {
                    base_name.to_string()
                };
                let src_tag = if let Some(tn) = take_tag {
                    format!("{src_fname}#{tn}")
                } else {
                    src_fname.to_string()
                };

                for char_id in &target_list {
                    if let Some(existing) = self
                        .index
                        .clips
                        .iter()
                        .rev()
                        .find(|e| {
                            e.character == *char_id
                                && e.source.eq_ignore_ascii_case(&src_tag)
                                && e.in_place == in_place
                                && e.paired_1to1 == paired_tag
                                // Many packs name their files alike, such as "guy.vmd".
                                && self
                                    .settings
                                    .motion_files
                                    .get(&e.id)
                                    .map_or(true, |known| Path::new(known) == source_path)
                        })
                        .cloned()
                    {
                        if take_idx == 0 && slot >= 1 {
                            self.set_slot(char_id, slot, Some(&existing.id))?;
                        }
                        self.settings.motion_files.insert(existing.id.clone(), source_path.to_string_lossy().into_owned());
                        added.push(existing);
                        continue;
                    }

                    let sk = self.skeleton_of(char_id)?;
                    let desired = if paired_tag {
                        format!("{take_base} [1:1]")
                    } else {
                        take_base.clone()
                    };
                    let opts = RetargetOptions {
                        name: &desired,
                        loop_anim,
                        in_place,
                        align_directions: true,
                        overrides,
                        fixed_scale: eff_scale,
                        preserve_origin,
                        foot_ik: self.settings.foot_ik,
                        preserve_toe_bind,
                    };
                    let (clip, info) = retarget(src, &sk, &opts).map_err(|e| anyhow!(e.message))?;
                    let active_bones = clip
                        .tracks
                        .values()
                        .filter(|t| t.rotation.as_ref().map(|r| !r.is_empty()).unwrap_or(false))
                        .count();
                    let det = format!(
                        "有動作的骨頭 {active_bones} 根，對應 {} 根骨頭，尺寸換算 ×{:.2}",
                        info.mapped.len(),
                        info.height_scale
                    );
                    let entry = self.add_clip_entry(
                        &clip,
                        &desired,
                        &src_tag,
                        kind_str,
                        in_place,
                        paired_tag,
                        det,
                        char_id,
                    )?;
                    if take_idx == 0 && slot >= 1 {
                        self.set_slot(&entry.character, slot, Some(&entry.id))?;
                    }
                    self.settings.motion_files.insert(entry.id.clone(), source_path.to_string_lossy().into_owned());
                    added.push(entry);
                }
            }
        }

        if ext == "json" && slot >= 1 {
            for e in &added {
                self.set_slot(&e.character, slot, Some(&e.id))?;
            }
        }
        self.save()?;
        Ok(added)
    }

    pub fn reuse_clip_for_character(
        &mut self,
        source_clip_id: &str,
        target_char_id: &str,
        in_place_override: Option<bool>,
    ) -> Result<ClipEntry> {
        let src_entry = self.get_entry(source_clip_id)?.clone();
        if src_entry.character == target_char_id {
            return Ok(src_entry);
        }
        let in_place = in_place_override.unwrap_or(src_entry.in_place);
        if let Some(existing) = self.index.clips.iter().rev().find(|e| {
            e.character == target_char_id
                && !src_entry.source.is_empty()
                && e.source.eq_ignore_ascii_case(&src_entry.source)
                && e.in_place == in_place
                && e.paired_1to1 == src_entry.paired_1to1
        }) {
            return Ok(existing.clone());
        }

        let src_base = src_entry.source.split('#').next().unwrap_or(&src_entry.source);
        if !src_base.is_empty() && src_entry.kind != "Builtin" && src_entry.kind != "JSON" {
            let known = self.settings.motion_files.get(&src_entry.id).map(PathBuf::from);
            let p_direct = known.filter(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(src_base));
            let mut found_path = p_direct.is_file().then_some(p_direct);
            if found_path.is_none() {
                for dir in self.motion_dirs() {
                    let cand = dir.join(src_base);
                    if cand.is_file() {
                        found_path = Some(cand);
                        break;
                    }
                }
            }
            if let Some(src_path) = found_path {
                let imported = self.import_motion_multi(
                    &src_path,
                    &[target_char_id.to_string()],
                    Some(&src_entry.name),
                    src_entry.loop_anim,
                    in_place,
                    None,
                    None,
                    false,
                    None,
                    0,
                )?;
                if let Some(matched) = imported
                    .iter()
                    .find(|c| c.source.eq_ignore_ascii_case(&src_entry.source))
                    .cloned()
                    .or_else(|| imported.into_iter().next())
                {
                    return Ok(matched);
                }
            }
        }

        let src_sk = self.skeleton_of(&src_entry.character)?;
        let src_clip = self.load_clip_data(&src_entry, &src_sk)?;
        let local = src_sk.locals_from_clip(&src_clip);
        let frames = src_sk.fk(&local);
        let ms = MotionSource {
            names: src_sk.names.clone(),
            parents: src_sk.parents.clone(),
            rest: src_sk.bind.clone(),
            frames,
            fps: src_clip.fps,
            morphs: src_clip.morphs.clone(),
        };
        let target_sk = self.skeleton_of(target_char_id)?;
        let opts = RetargetOptions {
            name: &src_entry.name,
            loop_anim: src_entry.loop_anim,
            in_place,
            align_directions: true,
            overrides: None,
            fixed_scale: None,
            preserve_origin: false,
            foot_ik: self.settings.foot_ik,
            preserve_toe_bind: false,
        };
        let (clip, info) = retarget(&ms, &target_sk, &opts).map_err(|e| anyhow!(e.message))?;
        let active_bones = clip
            .tracks
            .values()
            .filter(|t| t.rotation.as_ref().map(|r| !r.is_empty()).unwrap_or(false))
            .count();
        let det = format!(
            "跨角色通用動作（源自 {}），有動作的骨頭 {active_bones} 根，尺寸換算 ×{:.2}",
            src_entry.character, info.height_scale
        );
        let src_tag = if src_entry.source.is_empty() {
            format!("reuse:{}", src_entry.id)
        } else {
            src_entry.source.clone()
        };
        let entry = self.add_clip_entry(
            &clip,
            &src_entry.name,
            &src_tag,
            &src_entry.kind,
            in_place,
            src_entry.paired_1to1,
            det,
            target_char_id,
        )?;
        if let Some(path) = self.settings.motion_files.get(&src_entry.id).cloned() {
            self.settings.motion_files.insert(entry.id.clone(), path);
        }
        self.save()?;
        Ok(entry)
    }

    pub fn rename_clip(&mut self, clip_id: &str, new_name: &str) -> Result<String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            bail!("名稱不能是空的");
        }
        let char_id = self.get_entry(clip_id)?.character.clone();
        let final_name = self.unique_name(trimmed, Some(clip_id), &char_id);
        let entry = self
            .index
            .clips
            .iter_mut()
            .find(|c| c.id == clip_id)
            .unwrap();
        entry.name = final_name.clone();
        let p = self.clips_dir.join(format!("{clip_id}.json"));
        if p.is_file() {
            let mut val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&p)?)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("name".into(), serde_json::json!(final_name));
            }
            write_atomic(&p, serde_json::to_string(&val)?.as_bytes())?;
        }
        self.save()?;
        Ok(final_name)
    }

    pub fn set_loop(&mut self, clip_id: &str, loop_anim: bool) -> Result<()> {
        let entry = self
            .index
            .clips
            .iter_mut()
            .find(|c| c.id == clip_id)
            .with_context(|| format!("找不到動作：{clip_id}"))?;
        entry.loop_anim = loop_anim;
        let p = self.clips_dir.join(format!("{clip_id}.json"));
        if p.is_file() {
            let mut val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&p)?)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("loop".into(), serde_json::json!(loop_anim));
            }
            write_atomic(&p, serde_json::to_string(&val)?.as_bytes())?;
        }
        self.save()
    }

    pub fn export_clip(&self, clip_id: &str, target: &Path) -> Result<()> {
        let entry = self.get_entry(clip_id)?;
        let p = self.clips_dir.join(format!("{clip_id}.json"));
        let mut val: serde_json::Value = serde_json::from_str(&fs::read_to_string(&p)?)?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("name".into(), serde_json::json!(entry.name));
            obj.insert("loop".into(), serde_json::json!(entry.loop_anim));
        }
        if let Some(par) = target.parent() {
            fs::create_dir_all(par)?;
        }
        write_atomic(target, serde_json::to_string(&val)?.as_bytes())
    }

    pub fn delete_clip(&mut self, clip_id: &str) -> Result<()> {
        self.index.clips.retain(|c| c.id != clip_id);
        let p = self.clips_dir.join(format!("{clip_id}.json"));
        if p.is_file() {
            let _ = fs::remove_file(&p);
        }
        for (_, cid) in self.settings.applied.iter_mut() {
            if cid.strip_prefix("clip:").unwrap_or(cid.as_str()) == clip_id {
                *cid = String::new();
            }
        }
        for (_, slot_map) in self.settings.slots.iter_mut() {
            slot_map.retain(|_, v| v != clip_id);
        }
        self.settings.motion_files.remove(clip_id);
        self.save()
    }

    /// The built-in idle is always generated anew, so saved libraries get its fixes too.
    fn load_clip_data(&self, entry: &ClipEntry, sk: &Skeleton) -> Result<Clip> {
        if entry.source == "__builtin_idle__" {
            return self.ensure_builtin_idle_clip(&entry.character, sk);
        }
        Clip::load_file(&self.clips_dir.join(format!("{}.json", entry.id)), Some(sk))
    }

    pub fn clip_for_bake(&self, clip_id: &str, sk: &Skeleton) -> Result<Clip> {
        let entry = self.get_entry(clip_id)?;
        let mut clip = self.load_clip_data(&entry, sk)?;
        clip.name = entry.name.clone();
        clip.loop_anim = entry.loop_anim;
        if let Some([start_s, end_s]) = entry.trim {
            let first = ((start_s * clip.fps).round() as usize).min(clip.frame_count.saturating_sub(1));
            let last = ((end_s * clip.fps).round() as usize)
                .min(clip.frame_count)
                .max(first + 1);
            if first > 0 || last < clip.frame_count {
                let len = last - first;
                for tr in clip.tracks.values_mut() {
                    if let Some(ref mut r) = tr.rotation {
                        if r.len() >= last {
                            *r = r[first..last].to_vec();
                        }
                    }
                    if let Some(ref mut t) = tr.translation {
                        if t.len() >= last {
                            *t = t[first..last].to_vec();
                        }
                    }
                }
                for m in clip.morphs.values_mut() {
                    if m.len() >= last {
                        *m = m[first..last].to_vec();
                    }
                }
                if let Some(ref mut g) = clip.gaze_yaw {
                    if g.len() >= last {
                        *g = g[first..last].to_vec();
                    }
                }
                clip.frame_count = len;
            }
        }
        Ok(clip)
    }

    pub fn ensure_builtin_idle_clip(&self, char_id: &str, sk: &Skeleton) -> Result<Clip> {
        generate_natural_idle_clip(sk, 120, 30.0)
            .with_context(|| format!("failed to generate builtin idle for {char_id}"))
    }

    pub fn ensure_builtin_idle_entry(&mut self, char_id: &str) -> Result<String> {
        if let Some(existing) = self
            .index
            .clips
            .iter()
            .find(|e| e.character == char_id && e.source == "__builtin_idle__")
        {
            return Ok(existing.id.clone());
        }
        let sk = self.skeleton_of(char_id)?;
        let clip = self.ensure_builtin_idle_clip(char_id, &sk)?;
        let entry = self.add_clip_entry(
            &clip,
            "自然呼吸待機",
            "__builtin_idle__",
            "內建",
            true,
            false,
            "內建放鬆呼吸站姿".to_string(),
            char_id,
        )?;
        self.save()?;
        Ok(entry.id)
    }

    pub fn host_keeps_native_pose(&self, char_id: &str) -> bool {
        self.settings
            .host_native_pose
            .get(char_id)
            .copied()
            .unwrap_or(false)
    }

    pub fn set_host_native_pose(&mut self, char_id: &str, val: bool) -> Result<()> {
        if val {
            self.settings.host_native_pose.insert(char_id.to_string(), true);
            self.settings.host_pose_action.remove(char_id);
        } else {
            self.settings.host_native_pose.remove(char_id);
        }
        self.save()
    }

    pub fn host_pose_action_of(&self, char_id: &str) -> String {
        let Some(raw) = self.settings.host_pose_action.get(char_id) else {
            return String::new();
        };
        if find_preset(raw).is_some() {
            raw.clone()
        } else {
            String::new()
        }
    }

    pub fn set_host_pose_action(&mut self, char_id: &str, action: &str) -> Result<()> {
        if !action.is_empty() && find_preset(action).is_some() {
            self.settings
                .host_pose_action
                .insert(char_id.to_string(), action.to_string());
            self.settings.host_native_pose.remove(char_id);
        } else {
            self.settings.host_pose_action.remove(char_id);
        }
        self.save()
    }

    pub fn bgm_for_source(&self, source: &str) -> Option<String> {
        let key = normalize_bgm_key(source);
        if key.is_empty() {
            return None;
        }
        if let Some(mapped) = self.settings.bgm_map.get(&key) {
            if mapped == "__none__" {
                return None;
            }
            if !mapped.is_empty() && Path::new(mapped).is_file() {
                return Some(strip_verbatim_prefix(mapped));
            }
        }
        find_matching_bgm(strip_motion_prefix(source), &self.motion_dirs())
            .map(|p| strip_verbatim_prefix(&p.to_string_lossy()))
    }

    pub fn bgm_for_clip_or_source(&self, clip_id: &str, source: &str) -> Option<String> {
        let clean_id = strip_motion_prefix(clip_id);
        let id_key = normalize_bgm_key(clean_id);
        if !id_key.is_empty() {
            if let Some(mapped) = self.settings.bgm_map.get(&id_key) {
                if mapped == "__none__" {
                    return None;
                }
                if !mapped.is_empty() && Path::new(mapped).is_file() {
                    return Some(strip_verbatim_prefix(mapped));
                }
            }
        }
        if !source.trim().is_empty() {
            if let Some(hit) = self.bgm_for_source(source) {
                return Some(hit);
            }
        }
        if !clean_id.is_empty() {
            if let Ok(entry) = self.get_entry(clean_id) {
                let src = if entry.source.is_empty() {
                    entry.name.as_str()
                } else {
                    entry.source.as_str()
                };
                if !src.is_empty() {
                    return self.bgm_for_source(src);
                }
            }
        }
        None
    }

    pub fn set_bgm_for_source(&mut self, source: &str, audio_path: Option<&str>) -> Result<()> {
        let clean_src = strip_motion_prefix(source);
        let key = normalize_bgm_key(clean_src);
        if key.is_empty() {
            return Ok(());
        }
        let val = match audio_path.filter(|s| !s.trim().is_empty()) {
            None => "__none__".to_string(),
            Some(p) => {
                let resolved = fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
                strip_verbatim_prefix(&resolved.to_string_lossy())
            }
        };
        self.settings.bgm_map.insert(key.clone(), val.clone());
        // 若前端傳入的是 clip_id（例如自動轉檔後選單值），同步綁定到 entry.source 與 entry.name 方便跨槽位共用
        let aliases: Vec<String> = self
            .get_entry(clean_src)
            .ok()
            .into_iter()
            .flat_map(|entry| [entry.id.clone(), entry.source.clone(), entry.name.clone()])
            .map(|a| normalize_bgm_key(&a))
            .filter(|ak| !ak.is_empty() && ak != &key)
            .collect();
        for ak in aliases {
            self.settings.bgm_map.insert(ak, val.clone());
        }
        self.save()
    }

    pub fn bgm_for_slot(&self, host_id: &str, slot: usize) -> (Option<String>, bool) {
        let eff_host = if host_id.is_empty() {
            self.settings.character.as_str()
        } else {
            host_id
        };
        let mut cands: Vec<String> = self
            .partners_of(eff_host)
            .into_iter()
            .map(|p| p.character)
            .collect();
        cands.push(eff_host.to_string());
        for cid in cands {
            let slots = self.slots_of(&cid);
            if slots.is_empty() {
                continue;
            }
            let target_slot = if slots.contains_key(&slot) {
                slot
            } else {
                *slots.keys().next().unwrap()
            };
            let clip_id = &slots[&target_slot];
            if let Ok(entry) = self.get_entry(clip_id) {
                let src = if entry.source.is_empty() {
                    entry.name.as_str()
                } else {
                    entry.source.as_str()
                };
                if let Some(bgm) = self.bgm_for_clip_or_source(clip_id, src) {
                    return (Some(bgm), entry.loop_anim);
                }
            }
        }
        (None, true)
    }

    pub fn save_stage_pair(&mut self, name: &str, host_id: &str) -> Result<StagePair> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            bail!("配對不能沒有名稱");
        }
        let eff_host = if host_id.is_empty() {
            self.settings.character.as_str()
        } else {
            host_id
        };
        let mut partners_snap = Vec::new();
        for mut p in self.partners_of(eff_host) {
            p.slots = self
                .slots_of(&p.character)
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
            partners_snap.push(p);
        }
        let host_slots: BTreeMap<String, String> = self
            .slots_of(eff_host)
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();

        let existing_idx = self.pairs.pairs.iter().position(|x| x.name == trimmed);
        let pid = existing_idx
            .map(|idx| self.pairs.pairs[idx].id.clone())
            .unwrap_or_else(|| {
                short_id_hex(&format!("pair|{trimmed}|{eff_host}|{}", unique_salt_u64()))
            });

        let pair = StagePair {
            id: pid,
            name: trimmed.to_string(),
            host_id: eff_host.to_string(),
            host_keep_native: self.host_keeps_native_pose(eff_host),
            host_pose_action: self.host_pose_action_of(eff_host),
            hide_host: self.settings.hide_host,
            spawn_enabled: self.settings.spawn_enabled,
            paired_1to1: self.settings.paired_1to1,
            contact_offset: self.settings.contact_offset,
            host_slots,
            partners: partners_snap,
            saved: now_stamp(),
            extra: BTreeMap::new(),
        };
        if let Some(idx) = existing_idx {
            self.pairs.pairs[idx] = pair.clone();
        } else {
            self.pairs.pairs.push(pair.clone());
        }
        self.save()?;
        Ok(pair)
    }

    pub fn delete_stage_pair(&mut self, pair_id: &str) -> Result<()> {
        self.pairs.pairs.retain(|p| p.id != pair_id);
        self.save()
    }

    pub fn apply_saved_pair_to_settings(&mut self, pair_id: &str) -> Result<StagePair> {
        let pair = self
            .pairs
            .pairs
            .iter()
            .find(|p| p.id == pair_id)
            .cloned()
            .with_context(|| format!("找不到配對預設：{pair_id}"))?;
        let known_chars: HashSet<String> =
            self.characters.iter().map(|c| c.id.clone()).collect();
        let host_id = if known_chars.contains(&pair.host_id) {
            pair.host_id.clone()
        } else {
            "rover_male".to_string()
        };
        self.settings.character = host_id.clone();
        self.settings.hide_host = pair.hide_host;
        self.settings.spawn_enabled = pair.spawn_enabled;
        self.settings.paired_1to1 = false;
        self.settings.contact_offset = pair.contact_offset;
        if !pair.host_pose_action.is_empty() {
            self.set_host_pose_action(&host_id, &pair.host_pose_action)?;
        } else {
            self.set_host_pose_action(&host_id, "")?;
            self.set_host_native_pose(&host_id, pair.host_keep_native)?;
        }

        let known_clips: HashSet<&str> = self.index.clips.iter().map(|c| c.id.as_str()).collect();
        let mut h_slots = BTreeMap::new();
        for (k, v) in &pair.host_slots {
            if let Ok(sk) = k.parse::<usize>() {
                if known_clips.contains(v.as_str()) {
                    h_slots.insert(sk.to_string(), v.clone());
                }
            }
        }
        if let Some(first) = h_slots.values().next() {
            self.settings.applied.insert(host_id.clone(), format!("clip:{first}"));
            self.settings.slots.insert(host_id.clone(), h_slots);
        }

        let valid_partners: HashSet<String> = self
            .partner_candidates(&host_id)
            .into_iter()
            .map(|c| c.id)
            .collect();
        let mut restored_partners = Vec::new();
        for mut p in pair.partners.clone() {
            if !valid_partners.contains(&p.character) {
                continue;
            }
            let mut p_slots = BTreeMap::new();
            for (k, v) in &p.slots {
                if let Ok(sk) = k.parse::<usize>() {
                    if known_clips.contains(v.as_str()) {
                        p_slots.insert(sk.to_string(), v.clone());
                    }
                }
            }
            if !p_slots.is_empty() {
                self.settings.slots.insert(p.character.clone(), p_slots);
            }
            p.slots.clear();
            restored_partners.push(p);
        }
        self.set_partners(&host_id, restored_partners)?;
        self.save()?;
        Ok(pair)
    }

    pub fn export_pairs_zip(&self, pair_ids: &[String], zip_path: &Path) -> Result<usize> {
        let selected: Vec<StagePair> = if pair_ids.is_empty() {
            self.pairs.pairs.clone()
        } else {
            self.pairs
                .pairs
                .iter()
                .filter(|p| pair_ids.contains(&p.id))
                .cloned()
                .collect()
        };
        if selected.is_empty() {
            bail!("目前沒有可匯出的雙人配對舞台設定");
        }
        if let Some(par) = zip_path.parent() {
            fs::create_dir_all(par)?;
        }
        let f = File::create(zip_path)?;
        let mut zw = ZipWriter::new(f);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        let mut needed_clips = HashSet::new();
        for p in &selected {
            for cid in p.host_slots.values() {
                if !cid.is_empty() {
                    needed_clips.insert(cid.clone());
                }
            }
            for actor in &p.partners {
                for cid in actor.slots.values() {
                    if !cid.is_empty() {
                        needed_clips.insert(cid.clone());
                    }
                }
            }
        }
        let mut sorted_ids: Vec<String> = needed_clips.into_iter().collect();
        sorted_ids.sort();
        let clip_entries: Vec<ClipEntry> = sorted_ids
            .iter()
            .filter_map(|cid| {
                let p = self.clips_dir.join(format!("{cid}.json"));
                if p.is_file() {
                    self.index.clips.iter().find(|c| &c.id == cid).cloned()
                } else {
                    None
                }
            })
            .collect();

        let manifest = serde_json::json!({
            "format": "wwai-paired-stage",
            "version": 1,
            "exported": now_stamp(),
            "pairs": selected,
            "clips": clip_entries,
        });
        zw.start_file("manifest.json", opts)?;
        zw.write_all(serde_json::to_string_pretty(&manifest)?.as_bytes())?;

        for entry in &clip_entries {
            let p = self.clips_dir.join(format!("{}.json", entry.id));
            zw.start_file(format!("clips/{}.json", entry.id), opts)?;
            zw.write_all(&fs::read(&p)?)?;
        }
        zw.finish()?;
        Ok(selected.len())
    }

    pub fn import_pairs_zip(&mut self, zip_path: &Path) -> Result<(usize, usize)> {
        let f = File::open(zip_path)?;
        let mut za = ZipArchive::new(f)?;
        let mut names = HashSet::new();
        for i in 0..za.len() {
            let entry = za.by_index(i)?;
            let raw_name = entry.name();
            if raw_name.is_empty() || raw_name.contains('\\') || raw_name.starts_with('/') {
                bail!("拒絕不安全的壓縮檔路徑：{raw_name}");
            }
            let p = Path::new(raw_name);
            if p.is_absolute() {
                bail!("拒絕不安全的壓縮檔路徑：{raw_name}");
            }
            for comp in p.components() {
                match comp {
                    Component::Normal(_) => {}
                    _ => bail!("拒絕不安全的壓縮檔路徑：{raw_name}"),
                }
            }
            if entry.size() > MAX_PAIR_ZIP_BYTES {
                bail!("壓縮檔成員過大：{raw_name}");
            }
            names.insert(raw_name.to_string());
        }

        if !names.contains("manifest.json") {
            bail!("這不是有效的雙人配對舞台壓縮包（缺少 manifest.json）");
        }
        let manifest_val: serde_json::Value = {
            let mut mf = za.by_name("manifest.json")?;
            let mut s = String::new();
            mf.read_to_string(&mut s)?;
            serde_json::from_str(&s)?
        };
        if manifest_val.get("format").and_then(|v| v.as_str()) != Some("wwai-paired-stage") {
            bail!("不認得的配對壓縮包格式");
        }

        let known_chars: HashSet<String> =
            self.characters.iter().map(|c| c.id.clone()).collect();
        let mut existing_clip_ids: HashSet<String> =
            self.index.clips.iter().map(|c| c.id.clone()).collect();

        let mut imported_clips = 0usize;
        let clips_arr: Vec<ClipEntry> = serde_json::from_value(
            manifest_val
                .get("clips")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([])),
        )
        .unwrap_or_default();

        for entry in clips_arr {
            let cid = entry.id.trim().to_string();
            if cid.is_empty()
                || !cid.chars().all(|c| c.is_ascii_alphanumeric())
                || existing_clip_ids.contains(&cid)
            {
                continue;
            }
            let arc = format!("clips/{cid}.json");
            if !names.contains(&arc) || !known_chars.contains(&entry.character) {
                continue;
            }
            let raw_bytes = {
                let mut cf = za.by_name(&arc)?;
                let mut buf = Vec::new();
                cf.read_to_end(&mut buf)?;
                buf
            };
            let sk = self.skeleton_of(&entry.character)?;
            let parsed_clip: Clip = serde_json::from_slice(&raw_bytes)?;
            // 骨架對不上的動畫（超過一半的軌道找不到對應骨頭）不匯入，避免播放錯亂。
            let total_tracks = parsed_clip.tracks.len();
            let matched_tracks = parsed_clip
                .tracks
                .keys()
                .filter(|k| sk.index.contains_key(*k))
                .count();
            if total_tracks > 0 && matched_tracks * 2 < total_tracks {
                continue;
            }
            // manifest 來自外部檔案：顯示用欄位一律清理，來源路徑只留檔名。
            let mut entry = entry;
            entry.id = cid.clone();
            entry.name = sanitize_display_text(&entry.name, 120);
            if entry.name.is_empty() {
                entry.name = cid.clone();
            }
            entry.kind = sanitize_kind(&entry.kind);
            entry.detail = sanitize_display_text(&entry.detail, 400);
            entry.imported = sanitize_display_text(&entry.imported, 40);
            entry.source = source_file_name_only(&entry.source);
            write_atomic(&self.clips_dir.join(format!("{cid}.json")), &raw_bytes)?;
            existing_clip_ids.insert(cid);
            self.index.clips.push(entry);
            imported_clips += 1;
        }

        let pairs_arr: Vec<StagePair> = serde_json::from_value(
            manifest_val
                .get("pairs")
                .cloned()
                .unwrap_or_else(|| serde_json::json!([])),
        )
        .unwrap_or_default();
        let mut imported_pairs = 0usize;
        for mut pair in pairs_arr {
            pair.name = sanitize_display_text(&pair.name, 120);
            pair.saved = sanitize_display_text(&pair.saved, 40);
            if pair.name.is_empty() {
                continue;
            }
            if !pair.id.chars().all(|c| c.is_ascii_alphanumeric()) || pair.id.len() > 64 {
                pair.id.clear();
            }
            if pair.id.is_empty() {
                pair.id = short_id_hex(&format!("pair|{}|{}", pair.name, unique_salt_u64()));
            }
            if let Some(pos) = self
                .pairs
                .pairs
                .iter()
                .position(|p| p.id == pair.id || p.name == pair.name)
            {
                pair.id = self.pairs.pairs[pos].id.clone();
                self.pairs.pairs[pos] = pair;
            } else {
                self.pairs.pairs.push(pair);
            }
            imported_pairs += 1;
        }

        self.save()?;
        Ok((imported_pairs, imported_clips))
    }

    /// Index ranges of the on-field model that the stage of `host_id` takes over.
    pub fn host_part_ranges(&self, host_id: &str) -> Vec<crate::mod_scan::PartRange> {
        load_host_by_id(host_id, Some(&self.skeletons_write_dir))
            .map(|h| h.sections.iter().map(|s| (s.first_index, s.index_count)).collect())
            .unwrap_or_default()
    }

    /// The stage in the game folder if an older version of this tool made it and it has to be
    /// applied again: its folder name and, when still known, its character.
    pub fn outdated_stage(&self) -> Option<(String, Option<&CharacterEntry>)> {
        let mods_dir = Path::new(&self.settings.wwmi_mods_dir);
        if self.settings.wwmi_mods_dir.is_empty() {
            return None;
        }
        let mut names: Vec<String> = fs::read_dir(mods_dir)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n == MOD_NAME || n.starts_with(&format!("{MOD_NAME}_")))
            .collect();
        names.sort();
        names.into_iter().find_map(|name| {
            let ini = fs::read(mods_dir.join(&name).join("mod.ini")).ok()?;
            if crate::bake::stage_format_of(&String::from_utf8_lossy(&ini)) >= crate::bake::STAGE_FORMAT {
                return None;
            }
            let who = self.characters.iter().find(|c| {
                (if c.mod_name.is_empty() { MOD_NAME } else { c.mod_name.as_str() }) == name
            });
            Some((name, who))
        })
    }

    /// Active mods made by others that change the same on-field character.
    pub fn conflicting_mods(&self, host_id: &str) -> Vec<String> {
        let mods_dir = Path::new(&self.settings.wwmi_mods_dir);
        crate::mod_scan::find_conflicts(mods_dir, &self.host_part_ranges(host_id))
    }

    /// Makes sure there is a usable Mods folder. The status bar shows the detected one, so
    /// when nothing is configured that same folder is adopted here; and WWMI creates `Mods`
    /// late, so it is created when only the folder itself is missing. A configured folder
    /// that points somewhere else is never replaced.
    pub fn ensure_mods_dir(&mut self) -> Result<()> {
        let cur = self.settings.wwmi_mods_dir.clone();
        if !cur.is_empty() && Path::new(&cur).is_dir() {
            return Ok(());
        }
        let st = crate::wwmi_loader::inspect_wwmi_status(&cur, &self.settings.xxmi_root);
        let same = Path::new(&st.mods_dir) == Path::new(&cur);
        if st.ready && !st.mods_dir.is_empty() && (cur.is_empty() || same) {
            fs::create_dir_all(&st.mods_dir)
                .with_context(|| format!("failed to create {}", st.mods_dir))?;
            self.settings.wwmi_mods_dir = st.mods_dir;
            return self.save();
        }
        bail!("還沒指定有效的 WWMI Mods 資料夾");
    }

    pub fn apply(&mut self, clip_id: &str) -> Result<(ApplySummary, PathBuf)> {
        self.ensure_mods_dir()?;
        let char_id = self.get_entry(clip_id)?.character.clone();
        if self.slot_of(clip_id) == 0 {
            self.set_slot(&char_id, 1, Some(clip_id))?;
        }
        self.apply_character(Some(&char_id))
    }

    pub fn apply_character(&mut self, char_id: Option<&str>) -> Result<(ApplySummary, PathBuf)> {
        let cid = char_id
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.settings.character)
            .to_string();
        self.ensure_mods_dir()?;
        let mods_dir = PathBuf::from(&self.settings.wwmi_mods_dir);
        let char_entry = self
            .character_by_id(&cid)
            .cloned()
            .with_context(|| format!("找不到角色：{cid}"))?;

        let partners_cfg = self.partners_of(&cid);
        // Versions up to 1.2.2 imported characters without any texture when only the UHD
        // files were installed; those show up plain white and have to be imported again.
        for id in std::iter::once(&cid).chain(partners_cfg.iter().map(|p| &p.character)) {
            let Some(c) = self.character_by_id(id) else { continue };
            if c.source_kind.as_deref() == Some("pak_direct")
                && self
                    .skeleton_of(id)?
                    .sections
                    .iter()
                    .all(|s| !s.textures.contains_key("diffuse"))
            {
                bail!(
                    "「{}」之前匯入時沒有讀到貼圖，在遊戲裡會全白。\n請按「從遊戲直讀角色」重新匯入這位角色，再套用一次。",
                    c.name
                );
            }
        }
        // Ensure every partner has at least slot 1 populated
        for p in &partners_cfg {
            if self.slots_of(&p.character).is_empty() {
                let first_id = self
                    .index
                    .clips
                    .iter()
                    .find(|c| c.character == p.character)
                    .map(|c| c.id.clone());
                let fill_id = match first_id {
                    Some(id) => id,
                    None => self.ensure_builtin_idle_entry(&p.character)?,
                };
                self.set_slot(&p.character, 1, Some(&fill_id))?;
            }
        }

        let pose_action = if !partners_cfg.is_empty() {
            self.host_pose_action_of(&cid)
        } else {
            String::new()
        };
        let keep_native = pose_action.is_empty()
            && self.host_keeps_native_pose(&cid)
            && !partners_cfg.is_empty();
        let saved_slots = self.slots_of(&cid);
        if saved_slots.is_empty() && !keep_native && pose_action.is_empty() {
            bail!("這個角色還沒有任何動畫放進槽位。");
        }

        let sk = self.skeleton_of(&cid)?;
        let gdir = self.resolved_game_dir();
        if sk.custom_mesh {
            ensure_character_morph_buffers(
                &cid,
                sk.mesh_dir.as_deref(),
                &self.skeletons_write_dir,
                gdir.as_deref(),
                Some(&self.app_root.join("tools")),
            );
        }

        let host_id = if !sk.host_id.is_empty() {
            sk.host_id.clone()
        } else if !char_entry.host.is_empty() {
            char_entry.host.clone()
        } else {
            cid.clone()
        };
        let host: HostProfile = load_host_by_id(&host_id, Some(&self.skeletons_write_dir))?;

        let mut primary_slots: BTreeMap<usize, Clip> = BTreeMap::new();
        let applied_token: String;
        if !pose_action.is_empty() {
            let p0 = &partners_cfg[0];
            let p0_sk = self.skeleton_of(&p0.character)?;
            let p0_slots = self.slots_of(&p0.character);
            let place = Placement {
                right: p0.right,
                forward: p0.forward,
                up: p0.up,
                yaw: p0.yaw,
            };
            for (s, p_cid) in p0_slots {
                let p_clip = self.clip_for_bake(&p_cid, &p0_sk)?;
                let ic = generate_host_interaction_clip(
                    &sk,
                    &p0_sk,
                    &p_clip,
                    &pose_action,
                    &place,
                    self.settings.contact_offset,
                )?;
                primary_slots.insert(s, ic);
            }
            applied_token = format!("pose:{pose_action}");
        } else if keep_native {
            let mut p_slot_nums: Vec<usize> = partners_cfg
                .iter()
                .flat_map(|p| self.slots_of(&p.character).into_keys())
                .collect();
            p_slot_nums.sort_unstable();
            p_slot_nums.dedup();
            if p_slot_nums.is_empty() {
                p_slot_nums.push(1);
            }
            // F7 shows an imported look, which then stands naturally instead of in its bind pose.
            let placeholder = if sk.custom_mesh {
                self.ensure_builtin_idle_clip(&cid, &sk)?
            } else {
                Clip {
                format: FORMAT_NAME.to_string(),
                version: 1,
                name: "主控保持遊戲原動作".to_string(),
                fps: 30.0,
                loop_anim: true,
                frame_count: 1,
                tracks: HashMap::new(),
                morphs: HashMap::new(),
                gaze_yaw: None,
                gentle_smile: 0.0,
                }
            };
            for s in p_slot_nums {
                primary_slots.insert(s, placeholder.clone());
            }
            applied_token = "native".to_string();
        } else {
            for (&slot, tok) in &saved_slots {
                primary_slots.insert(slot, self.clip_for_bake(tok, &sk)?);
            }
            // Same form as the motion menu uses, or the menu cannot show what was applied.
            applied_token = saved_slots
                .values()
                .next()
                .map(|id| format!("clip:{id}"))
                .unwrap_or_default();
        }

        let spring = self.springs_enabled();
        let mod_name = if char_entry.mod_name.is_empty() {
            MOD_NAME.to_string()
        } else {
            char_entry.mod_name.clone()
        };
        let build_dir = self.data_dir.join("stage").join(&mod_name);
        if build_dir.exists() {
            let _ = fs::remove_dir_all(&build_dir);
        }
        fs::create_dir_all(&build_dir)?;

        let mut partner_specs: Vec<PartnerSpec> = Vec::new();
        for pcfg in &partners_cfg {
            let psk = self.skeleton_of(&pcfg.character)?;
            if psk.custom_mesh {
                ensure_character_morph_buffers(
                    &pcfg.character,
                    psk.mesh_dir.as_deref(),
                    &self.skeletons_write_dir,
                    gdir.as_deref(),
                    Some(&self.app_root.join("tools")),
                );
            }
            let p_name = self
                .character_by_id(&pcfg.character)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| pcfg.character.clone());
            let mut p_clips: BTreeMap<usize, Clip> = BTreeMap::new();
            let place = Placement {
                right: pcfg.right,
                forward: pcfg.forward,
                up: pcfg.up,
                yaw: pcfg.yaw,
            };
            for (pslot, p_cid) in self.slots_of(&pcfg.character) {
                let mut pc = self.clip_for_bake(&p_cid, &psk)?;
                if !pose_action.is_empty() {
                    pc.gentle_smile = 0.22;
                    pc.gaze_yaw = Some(compute_partner_gaze_yaw(&sk, &psk, &pc, &place));
                }
                p_clips.insert(pslot, pc);
            }
            let mode = PartnerMode::from_opts(Some(pcfg.mode.as_str()), pcfg.alternate);
            partner_specs.push(PartnerSpec {
                skeleton: psk,
                id: pcfg.character.clone(),
                name: p_name,
                clips: p_clips,
                right: pcfg.right,
                forward: pcfg.forward,
                up: pcfg.up,
                yaw: pcfg.yaw,
                mode,
                bone_offsets: self.settings.bone_rot_offsets.get(&pcfg.character).cloned(),
            });
        }

        let mut attached_partner: Option<usize> = None;
        let attach_ext = self.attach_extra_params();
        let contact_res = if !partner_specs.is_empty() {
            let fallback_template = primary_slots.values().next().cloned().unwrap_or(Clip {
                format: FORMAT_NAME.to_string(),
                version: 1,
                name: "host".to_string(),
                fps: 30.0,
                loop_anim: true,
                frame_count: 1,
                tracks: HashMap::new(),
                morphs: HashMap::new(),
                gaze_yaw: None,
                gentle_smile: 0.0,
            });
            let first_hslot = primary_slots.keys().next().copied();
            let h_off = self.settings.bone_rot_offsets.get(&cid);

            let mut best_score = (0usize, -1i64, i64::MIN);
            let mut best_contact: Option<ContactAnalysis> = None;
            let mut best_host_slots: Option<BTreeMap<usize, Clip>> = None;

            for (p_idx, p_spec) in partner_specs.iter_mut().enumerate() {
                if p_spec.mode == PartnerMode::Alternate {
                    continue;
                }
                let mut cand_hslots = primary_slots.clone();
                let p_off = p_spec.bone_offsets.as_ref();
                let p_slots: Vec<usize> = p_spec.clips.keys().copied().collect();
                let mut applied_first_host = false;
                let mut p_first_res: Option<ContactAnalysis> = None;
                let mut p_total_engaged = 0usize;
                let mut p_max_rate = 0.0f64;

                for pslot in p_slots {
                    let Some(pclip) = p_spec.clips.get_mut(&pslot) else {
                        continue;
                    };
                    let c = if let Some(hclip) = cand_hslots.get_mut(&pslot) {
                        if Some(pslot) == first_hslot {
                            applied_first_host = true;
                        }
                        crate::interaction::analyze_pair_contact_and_apply_mouth_ext(
                            &sk,
                            hclip,
                            h_off,
                            &p_spec.skeleton,
                            pclip,
                            p_off,
                            [p_spec.right, p_spec.forward, p_spec.up, p_spec.yaw],
                            &self.settings.attach_mode,
                            self.settings.attach_offset,
                            &attach_ext,
                        )
                    } else if !applied_first_host && first_hslot.is_some() {
                        applied_first_host = true;
                        let hs = first_hslot.unwrap();
                        let hclip = cand_hslots.get_mut(&hs).unwrap();
                        crate::interaction::analyze_pair_contact_and_apply_mouth_ext(
                            &sk,
                            hclip,
                            h_off,
                            &p_spec.skeleton,
                            pclip,
                            p_off,
                            [p_spec.right, p_spec.forward, p_spec.up, p_spec.yaw],
                            &self.settings.attach_mode,
                            self.settings.attach_offset,
                            &attach_ext,
                        )
                    } else {
                        let mut tmp_h = fallback_template.clone();
                        crate::interaction::analyze_pair_contact_and_apply_mouth_ext(
                            &sk,
                            &mut tmp_h,
                            h_off,
                            &p_spec.skeleton,
                            pclip,
                            p_off,
                            [p_spec.right, p_spec.forward, p_spec.up, p_spec.yaw],
                            &self.settings.attach_mode,
                            self.settings.attach_offset,
                            &attach_ext,
                        )
                    };
                    p_total_engaged += c.engaged_frames;
                    if c.avg_contact_rate > p_max_rate {
                        p_max_rate = c.avg_contact_rate;
                    }
                    if p_first_res.is_none() || c.engaged_frames > p_first_res.as_ref().unwrap().engaged_frames {
                        p_first_res = Some(c);
                    }
                }

                let dist_sq_mm = ((p_spec.right * p_spec.right + p_spec.forward * p_spec.forward + p_spec.up * p_spec.up) * 100.0) as i64;
                let score = (p_total_engaged, (p_max_rate * 1_000_000.0) as i64, -dist_sq_mm);
                if best_contact.is_none() || score > best_score {
                    best_score = score;
                    best_contact = p_first_res;
                    best_host_slots = Some(cand_hslots);
                    if !self.settings.attach_mode.eq_ignore_ascii_case("off") {
                        attached_partner = Some(p_idx + 1);
                    }
                }
            }

            if let Some(chosen_slots) = best_host_slots {
                primary_slots = chosen_slots;
            }
            // Populate cross-character body colliders (EAI v5.8.0) on each spawned partner so hair/cloth avoids host body!
            if spring && !sk.colliders.is_empty() {
                if let Some(first_hclip) = primary_slots.values().next() {
                    let h_off_map = self.settings.bone_rot_offsets.get(&cid);
                    let h_loc = sk.locals_from_clip_with_offsets(first_hclip, h_off_map);
                    let h_world = sk.fk(&h_loc);
                    let xform = |m: &crate::math::Mat4, p: [f64; 3]| -> [f64; 3] {
                        [
                            m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
                            m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
                            m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
                        ]
                    };
                    let resolved_cols: Vec<(usize, [f64; 3], [f64; 3], f64)> = sk
                        .colliders
                        .iter()
                        .filter_map(|col| {
                            let bi = *sk.index.get(&col.bone)?;
                            Some((bi, col.a, col.b, col.radius))
                        })
                        .collect();
                    for p_spec in partner_specs.iter_mut() {
                        if p_spec.mode == PartnerMode::Alternate {
                            continue;
                        }
                        let pmat = crate::group_bake::placement_matrix(
                            p_spec.right,
                            p_spec.forward,
                            p_spec.up,
                            p_spec.yaw,
                        );
                        let inv_pmat = crate::math::mat4_inv_affine(&pmat);
                        let mut x_frames = Vec::with_capacity(h_world.len());
                        for wf in &h_world {
                            let mut caps = Vec::with_capacity(resolved_cols.len());
                            for &(bi, ca, cb, rad) in &resolved_cols {
                                let pa = xform(&inv_pmat, xform(&wf[bi], ca));
                                let pb = xform(&inv_pmat, xform(&wf[bi], cb));
                                caps.push((pa, pb, rad));
                            }
                            x_frames.push(caps);
                        }
                        p_spec.skeleton.extra_world_capsules = x_frames;
                    }
                }
            }
            best_contact
        } else {
            None
        };
        let live_opts = self.live_stage_options_with_contact(&cid, contact_res);

        let primary_keys: Vec<usize> = primary_slots.keys().copied().collect();
        let _baked_meta = bake_slots_to_mod_ext(
            &sk,
            &primary_slots,
            &build_dir,
            &host.cb_hash,
            spring && (!keep_native || sk.custom_mesh),
            &mod_name,
            self.settings.compact_buffers,
            !keep_native,
            self.settings.bone_rot_offsets.get(&cid),
        )?;

        if !partner_specs.is_empty() {
            add_partners_ext(
                &build_dir,
                &host,
                &primary_keys,
                &partner_specs,
                spring,
                self.settings.compact_buffers,
                &mod_name,
                self.settings.spawn_enabled,
                self.settings.hide_host,
                Some(&live_opts),
                attached_partner,
            )?;
        } else if live_opts.host_vis == 3 {
            let ini_path = build_dir.join("mod.ini");
            if ini_path.is_file() {
                let ini = fs::read_to_string(&ini_path)?;
                write_atomic(
                    &ini_path,
                    ini.replace("global $hide_host = 0", "global $hide_host = 1")
                        .as_bytes(),
                )?;
            }
        }
        write_spawn_config_ext(
            &build_dir,
            &mod_name,
            &partner_specs.iter().map(PartnerSpec::placement).collect::<Vec<_>>(),
            self.settings.spawn_enabled,
            -1,
            self.settings.hide_host,
            &live_opts,
        )?;

        let deployed = deploy(&build_dir, &mods_dir, &mod_name)?;
        let conflicts = self.conflicting_mods(&host_id);
        if !conflicts.is_empty() {
            crate::diag::warn(
                "CONFLICT",
                &format!("other active mods change the on-field character '{host_id}': {}", conflicts.join(" | ")),
            );
        }

        let target_host = self.target_host_of(&cid);
        let all_chars = self.characters.clone();
        self.settings.applied.retain(|other_cid, _| {
            if other_cid == &cid {
                return true;
            }
            all_chars
                .iter()
                .find(|c| &c.id == other_cid)
                .map(|c| {
                    let oh = if c.host.is_empty() { &c.id } else { &c.host };
                    oh != &target_host
                })
                .unwrap_or(true)
        });
        self.settings.applied.insert(cid.clone(), applied_token);
        self.save()?;

        let first_clip = primary_slots.values().next();
        let summary = ApplySummary {
            frames: first_clip.map(|c| c.frame_count).unwrap_or(0),
            fps: first_clip.map(|c| c.fps).unwrap_or(30.0),
            sections: sk.sections.len(),
            bytes: dir_size_bytes(&deployed),
            conflicts,
        };
        Ok((summary, deployed))
    }

    pub fn update_spawn_config_live(&self, char_id: Option<&str>) -> Result<(PathBuf, StageSync)> {
        let cid = char_id
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.settings.character);
        if self.settings.wwmi_mods_dir.is_empty() {
            bail!("尚未設定 WWMI Mods 資料夾");
        }
        let c = self
            .character_by_id(cid)
            .with_context(|| format!("找不到角色：{cid}"))?;
        let mod_name = if c.mod_name.is_empty() {
            MOD_NAME.to_string()
        } else {
            c.mod_name.clone()
        };
        let mod_dir = PathBuf::from(&self.settings.wwmi_mods_dir).join(&mod_name);
        if !mod_dir.is_dir() {
            bail!("這位主控還沒有套用過舞台。請先按「套用舞台到遊戲」。");
        }
        let wanted = self.partners_of(cid);
        let ini = fs::read(mod_dir.join("mod.ini")).unwrap_or_default();
        let (placed, sync) = place_on_stage(&wanted, &String::from_utf8_lossy(&ini));
        let contact_hint = if !self.settings.attach_mode.eq_ignore_ascii_case("off") {
            let lm = match self.settings.attach_mode.as_str() {
                "mouth" | "chest_mouth" => 2,
                "pelvis" | "chest" | "foot" | "armpit" => 1,
                _ => 0,
            };
            Some(ContactAnalysis {
                avg_contact_rate: 0.65,
                engaged_frames: 1,
                mouth_active: lm == 2,
                liquid_mode: lm,
                liquid_anchor: [0.0, 0.0, 0.0],
                marker_world: [0.0, 0.0, 0.0],
            })
        } else {
            None
        };
        let live = self.live_stage_options_with_contact(cid, contact_hint);
        let path = write_spawn_config_ext(
            &mod_dir,
            &mod_name,
            &placed,
            self.settings.spawn_enabled,
            -1,
            self.settings.hide_host,
            &live,
        )?;
        Ok((path, sync))
    }

    pub fn remove_from_game(&mut self, char_id: Option<&str>) -> Result<usize> {
        let cid = char_id
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.settings.character)
            .to_string();
        self.ensure_mods_dir()?;
        let mods_dir = PathBuf::from(&self.settings.wwmi_mods_dir);
        let mod_name = self
            .character_by_id(&cid)
            .map(|c| {
                if c.mod_name.is_empty() {
                    MOD_NAME.to_string()
                } else {
                    c.mod_name.clone()
                }
            })
            .unwrap_or_else(|| MOD_NAME.to_string());

        let target = mods_dir.join(&mod_name);
        if !target.is_dir() {
            return Ok(0);
        }
        if !target.join("mod.ini").is_file()
            || !target.join("Shaders").join("BodyPoseOverride.hlsl").is_file()
        {
            bail!("{} 看起來不是本工具產生的模組，未刪除。", target.display());
        }
        fs::remove_dir_all(&target)?;
        let disabled = mods_dir.join(format!("DISABLED_{mod_name}"));
        if disabled.is_dir() {
            let _ = fs::remove_dir_all(&disabled);
        }
        self.settings.applied.remove(&cid);
        self.save()?;
        Ok(1)
    }

    /// One-Click Pose Auto-Align (EAI v5.0 / v5.2.12):
    /// Preserves raw VMD/FBX pair XY offset when available, detects or aligns the requested anatomical
    /// target (`auto` / `pelvis` / `mouth` / `chest` / `chest_mouth` / `foot` / `armpit` / `left_hand` / `right_hand`)
    /// across the trimmed loop range, and adapts height/posture across different character builds.
    pub fn auto_align_pose_target(
        &mut self,
        host_id: &str,
        host_motion: &str,
        partner_id: &str,
        partner_motion: &str,
        target: &str,
        cur_yaw: f64,
        in_place: bool,
    ) -> Result<serde_json::Value> {
        let eff_host = if host_id.is_empty() {
            self.settings.character.clone()
        } else {
            host_id.to_string()
        };
        let host_sk = self.skeleton_of(&eff_host)?;
        let part_sk = self.skeleton_of(partner_id)?;

        let load_tok = |lib: &mut Self, cid: &str, sk: &Skeleton, tok: &str, ip: bool| -> Result<Clip> {
            if let Some(id) = tok.strip_prefix("clip:") {
                return lib.clip_for_bake(id, sk);
            }
            if let Some(src_id) = tok.strip_prefix("reuse:") {
                let r = lib.reuse_clip_for_character(src_id, cid, Some(ip))?;
                return lib.clip_for_bake(&r.id, sk);
            }
            if let Some(fp) = tok.strip_prefix("file:") {
                let added = lib.import_motion_multi(
                    Path::new(fp),
                    &[cid.to_string()],
                    None,
                    true,
                    ip,
                    None,
                    None,
                    false,
                    None,
                    0,
                )?;
                if let Some(first) = added.first() {
                    return lib.clip_for_bake(&first.id, sk);
                }
            }
            lib.ensure_builtin_idle_clip(cid, sk)
        };

        let mut h_clip = load_tok(self, &eff_host, &host_sk, host_motion, false)?;
        // Strip any previously baked phallus auto-aim tracks so alignment measures pure body pose.
        h_clip.tracks.remove("Bip001DihBase");
        h_clip.tracks.remove("Bip001DihShaft");
        h_clip.tracks.remove("__wai_dih_tgt");
        h_clip.tracks.remove("__wai_dih_base");
        let p_clip = load_tok(self, partner_id, &part_sk, partner_motion, in_place)?;

        let raw_pair = self
            .pair_placement(&eff_host, host_motion, partner_id, partner_motion, in_place)
            .ok()
            .flatten();

        let h_off = self.settings.bone_rot_offsets.get(&eff_host);
        let p_off = self.settings.bone_rot_offsets.get(partner_id);
        let h_loc = host_sk.locals_from_clip_with_offsets(&h_clip, h_off);
        let p_loc = part_sk.locals_from_clip_with_offsets(&p_clip, p_off);
        let h_world = host_sk.fk(&h_loc);
        let p_world = part_sk.fk(&p_loc);
        let total = h_world.len().max(p_world.len()).max(1);
        let sample_step = (total / 28).max(1);

        let yaw = if raw_pair.is_some() {
            0.0
        } else {
            cur_yaw
        };

        let align_ctx = crate::interaction::PoseAlignContext::new(&host_sk, &part_sk);
        let is_auto_req = target.is_empty() || target.eq_ignore_ascii_case("auto");

        // Determine anatomical alignment target using rotated 3D phallus & mesh-detected partner
        // anchors (while preserving `attach_mode = "auto"` whenever `target` is `"auto"`).
        let chosen_mode = if is_auto_req {
            let base_r = raw_pair.as_ref().map(|p| p.right).unwrap_or(0.0);
            let base_f = raw_pair.as_ref().map(|p| p.forward).unwrap_or(0.0);
            let probe_pmat = crate::group_bake::placement_matrix(base_r, base_f, 0.0, yaw);
            let dist_xy = |a: [f64; 3], b: [f64; 3]| -> f64 {
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + 0.35 * (a[2] - b[2]).powi(2)).sqrt()
            };
            let mut sum_d_pelvis = 0.0f64;
            let mut sum_d_mouth = 0.0f64;
            let mut sum_d_chest = 0.0f64;
            let mut sum_d_foot = 0.0f64;
            for f in (0..total).step_by(sample_step) {
                let hf = (f * (h_world.len() - 1)) / (total.max(2) - 1).max(1);
                let pf = (f * (p_world.len() - 1)) / (total.max(2) - 1).max(1);
                let (b_pt, _t_pt, entry_pt) =
                    align_ctx.host_phallus_points(&host_sk, &h_world[hf]);
                let pelv_pt = align_ctx.partner_anchor_point(
                    &part_sk,
                    &p_world[pf],
                    &probe_pmat,
                    "pelvis",
                    b_pt,
                );
                let mouth_pt = align_ctx.partner_anchor_point(
                    &part_sk,
                    &p_world[pf],
                    &probe_pmat,
                    "mouth",
                    b_pt,
                );
                let chest_pt = align_ctx.partner_anchor_point(
                    &part_sk,
                    &p_world[pf],
                    &probe_pmat,
                    "chest",
                    b_pt,
                );
                let foot_pt = align_ctx.partner_anchor_point(
                    &part_sk,
                    &p_world[pf],
                    &probe_pmat,
                    "foot",
                    b_pt,
                );
                sum_d_pelvis += dist_xy(entry_pt, pelv_pt);
                sum_d_mouth += dist_xy(entry_pt, mouth_pt);
                sum_d_chest += dist_xy(entry_pt, chest_pt);
                sum_d_foot += dist_xy(entry_pt, foot_pt);
            }
            let n_samp = ((total + sample_step - 1) / sample_step).max(1) as f64;
            let mut cands = [
                ("pelvis", sum_d_pelvis / n_samp),
                ("mouth", sum_d_mouth / n_samp + 4.5),
                ("chest", sum_d_chest / n_samp + 6.5),
                ("foot", sum_d_foot / n_samp + 14.0),
            ];
            cands.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            cands[0].0.to_string()
        } else {
            target.to_string()
        };

        // Compute median 3D anatomical delta across sampled frames using rotated bone transforms
        // so supine/cowgirl/doggy/standing vulva orifice aligns coaxially with the phallus shaft.
        // Note: `placement_matrix(right, forward, up, yaw)` translates world X by `-right`,
        // world Y by `+forward`, and world Z by `+up`, so `rot_a + [-right, +forward, +up] == host_goal`
        // gives `right = rot_a[0] - host_goal[0]`.
        let zero_yaw_pmat = crate::group_bake::placement_matrix(0.0, 0.0, 0.0, yaw);
        let mut right_list = Vec::new();
        let mut fwd_list = Vec::new();
        let mut up_list = Vec::new();
        for f in (0..total).step_by(sample_step) {
            let hf = (f * (h_world.len() - 1)) / (total.max(2) - 1).max(1);
            let pf = (f * (p_world.len() - 1)) / (total.max(2) - 1).max(1);
            let (b_pt, t_pt, entry_pt) = align_ctx.host_phallus_points(&host_sk, &h_world[hf]);
            let host_goal = match chosen_mode.as_str() {
                "mouth" => [
                    b_pt[0] + 0.55 * (t_pt[0] - b_pt[0]),
                    b_pt[1] + 0.55 * (t_pt[1] - b_pt[1]),
                    b_pt[2] + 0.55 * (t_pt[2] - b_pt[2]),
                ],
                "chest" | "chest_mouth" | "foot" | "armpit" | "left_hand" | "right_hand" => [
                    b_pt[0] + 0.45 * (t_pt[0] - b_pt[0]),
                    b_pt[1] + 0.45 * (t_pt[1] - b_pt[1]),
                    b_pt[2] + 0.45 * (t_pt[2] - b_pt[2]),
                ],
                _ => entry_pt,
            };
            let rot_a = align_ctx.partner_anchor_point(
                &part_sk,
                &p_world[pf],
                &zero_yaw_pmat,
                &chosen_mode,
                b_pt,
            );
            right_list.push(rot_a[0] - host_goal[0]);
            fwd_list.push(host_goal[1] - rot_a[1]);
            up_list.push(host_goal[2] - rot_a[2]);
        }
        let median = |mut v: Vec<f64>| -> f64 {
            if v.is_empty() {
                return 0.0;
            }
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            v[v.len() / 2]
        };
        let med_right = median(right_list);
        let med_fwd = median(fwd_list);
        let med_up = median(up_list);

        let (final_right, final_forward, final_up) = (
            (med_right.clamp(-200.0, 200.0) * 10.0).round() / 10.0,
            (med_fwd.clamp(-200.0, 200.0) * 10.0).round() / 10.0,
            (med_up.clamp(-120.0, 120.0) * 10.0).round() / 10.0,
        );

        let out_attach_mode = if is_auto_req {
            "auto".to_string()
        } else {
            chosen_mode.clone()
        };

        Ok(serde_json::json!({
            "right": final_right,
            "forward": final_forward,
            "up": final_up,
            "yaw": yaw,
            "attach_mode": out_attach_mode,
            "detected_target": chosen_mode,
            "from_raw_pair": raw_pair.is_some(),
        }))
    }
}

/// 清理來自外部檔案的顯示用文字：去掉控制字元與 HTML 特殊字元，並限制長度。
pub(crate) fn sanitize_display_text(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '"' | '\'' | '`' | '&'))
        .collect();
    cleaned.trim().chars().take(max_chars).collect::<String>().trim().to_string()
}

/// 動畫種類是簡短標籤（例如 VMD、FBX、內建）：清理後最多 16 個字，空的就給預設值。
pub(crate) fn sanitize_kind(raw: &str) -> String {
    let cleaned = sanitize_display_text(raw, 16);
    if cleaned.is_empty() {
        "clip".to_string()
    } else {
        cleaned
    }
}

/// 外部 manifest 的來源路徑只保留檔名，丟掉磁碟機、目錄與 UNC 主機前綴。
pub(crate) fn source_file_name_only(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let name = sanitize_display_text(last, 160);
    if name == "." || name == ".." {
        String::new()
    } else {
        name
    }
}

#[cfg(test)]
mod import_sanitize_tests {
    use super::*;

    #[test]
    fn display_text_drops_markup_and_control_chars() {
        let s = sanitize_display_text("  <img src=x onerror=\"alert(1)\">舞蹈\r\n&'`  ", 120);
        assert_eq!(s, "img src=x onerror=alert(1)舞蹈");
        assert_eq!(sanitize_display_text("正常名稱 Dance_01 (循環)", 120), "正常名稱 Dance_01 (循環)");
        assert_eq!(sanitize_display_text(&"長".repeat(500), 120).chars().count(), 120);
        assert_eq!(sanitize_display_text("\u{0}\u{7}\n", 120), "");
    }

    #[test]
    fn kind_is_cleaned_and_capped() {
        assert_eq!(sanitize_kind("VMD"), "VMD");
        assert_eq!(sanitize_kind("內建"), "內建");
        assert_eq!(sanitize_kind("<b>x</b>"), "bx/b");
        assert_eq!(sanitize_kind(""), "clip");
        assert_eq!(sanitize_kind("<>"), "clip");
        assert_eq!(sanitize_kind(&"a".repeat(40)).len(), 16);
    }

    #[test]
    fn source_keeps_only_the_file_name() {
        assert_eq!(source_file_name_only(r"\\evil-host\share\dance.vmd"), "dance.vmd");
        assert_eq!(source_file_name_only(r"C:\Users\someone\motions\dance.vmd"), "dance.vmd");
        assert_eq!(source_file_name_only("/home/a/b/dance.fbx"), "dance.fbx");
        assert_eq!(source_file_name_only("C:dance.vmd"), "dance.vmd");
        assert_eq!(source_file_name_only("dance.vmd"), "dance.vmd");
        assert_eq!(source_file_name_only(r"..\.."), "");
        assert_eq!(source_file_name_only(""), "");
    }

    #[test]
    fn bgm_binding_by_clip_id_resolves_for_slot_and_source() {
        let tmp = std::env::temp_dir().join(format!("wai_bgm_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("motions")).unwrap();
        let wav = tmp.join("motions").join("Welcome - Blowjob.wav");
        fs::write(&wav, b"RIFF....WAVEfmt ").unwrap();

        let mut lib = Library::open(Some(&tmp), Some(&tmp.join("userdata"))).unwrap();
        let clip_id = "ce81ca1427".to_string();
        let src_name = "Welcome - Blowjob V2 - Izumi.vmd".to_string();
        lib.index.clips.push(ClipEntry {
            id: clip_id.clone(),
            name: "Welcome - Blowjob V2 - Izumi".to_string(),
            character: "daniya".to_string(),
            kind: "VMD".to_string(),
            source: src_name.clone(),
            frames: 100,
            fps: 30.0,
            duration: 3.33,
            loop_anim: true,
            in_place: false,
            paired_1to1: false,
            detail: String::new(),
            imported: String::new(),
            trim: None,
            extra: BTreeMap::new(),
        });
        lib.settings.character = "rover_male".to_string();
        lib.settings.partners.insert(
            "rover_male".to_string(),
            vec![PartnerConfigEntry {
                character: "daniya".to_string(),
                ..PartnerConfigEntry::default()
            }],
        );
        lib.settings.slots.insert(
            "daniya".to_string(),
            BTreeMap::from([("1".to_string(), clip_id.clone())]),
        );
        lib.set_bgm_for_source(&format!("clip:{clip_id}"), Some(&wav.to_string_lossy()))
            .unwrap();

        let (found_slot, _) = lib.bgm_for_slot("rover_male", 1);
        assert!(found_slot.as_deref().unwrap_or("").ends_with("Welcome - Blowjob.wav"));
        assert!(!found_slot.as_deref().unwrap_or("").starts_with(r"\\?\"));
        assert_eq!(lib.bgm_for_source(&src_name), found_slot);
        assert_eq!(lib.bgm_for_clip_or_source(&clip_id, ""), found_slot);

        // network drives
        assert_eq!(strip_verbatim_prefix(r"\\?\UNC\nas\music\a.wav"), r"\\nas\music\a.wav");
        assert_eq!(strip_verbatim_prefix(r"UNC\nas\music\a.wav"), r"\\nas\music\a.wav");
        assert_eq!(strip_verbatim_prefix(r"\\?\D:\a.wav"), r"D:\a.wav");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn removed_characters_are_hidden_and_the_rest_stay_put() {
        let want = |id: &str, right: f64| PartnerConfigEntry {
            character: id.to_string(),
            mode: "spawn".to_string(),
            right,
            ..PartnerConfigEntry::default()
        };
        let ini = "; WAI PARTNER 1 = spawn a\n; WAI PARTNER 2 = spawn b\n; WAI PARTNER 3 = spawn c\n";
        let seen = |w: &[PartnerConfigEntry]| {
            let (p, sync) = place_on_stage(w, ini);
            (p.iter().map(|p| (p.shown, p.right)).collect::<Vec<_>>(), sync)
        };
        let fine = StageSync { missing: false, cannot_hide: false };
        // the first one removed: the others must not move up into its place
        let (p, sync) = seen(&[want("b", 80.0), want("c", -80.0)]);
        assert_eq!((p, sync), (vec![(Some(false), 0.0), (Some(true), 80.0), (Some(true), -80.0)], fine));
        let (p, sync) = seen(&[]);
        assert!(p.iter().all(|p| p.0 == Some(false)) && sync == fine);
        assert!(seen(&[want("a", 0.0), want("new", 0.0)]).1.missing);
        // a stage from an older version
        let old = "global $p1_right = 0\nglobal $p2_right = 0\n";
        let (p, sync) = place_on_stage(&[want("a", 5.0)], old);
        assert!(p.is_empty() && sync.cannot_hide);
        let (p, sync) = place_on_stage(&[want("a", 5.0), want("b", 6.0)], old);
        assert_eq!((p[0].shown, p[1].right, sync), (None, 6.0, fine));
    }
}

#[cfg(test)]
mod wwmi_toggle_adjust_tests {
    use super::*;
    use std::io::Write;

    fn copy_dir_files(src: &Path, dst: &Path) {
        fs::create_dir_all(dst).unwrap();
        for ent in fs::read_dir(src).unwrap().flatten() {
            let p = ent.path();
            if p.is_file() {
                fs::copy(&p, dst.join(ent.file_name())).unwrap();
            }
        }
    }

    fn write_toggle_mod(dir: &Path) {
        fs::create_dir_all(dir.join("Meshes")).unwrap();
        fs::create_dir_all(dir.join("Textures")).unwrap();
        let nv = 24usize;
        let mut pos = Vec::new();
        for i in 0..nv {
            let z = if i < 12 { 1.0f32 } else { 2.0f32 };
            pos.extend_from_slice(&0.0f32.to_le_bytes());
            pos.extend_from_slice(&0.0f32.to_le_bytes());
            pos.extend_from_slice(&z.to_le_bytes());
        }
        fs::write(dir.join("Meshes/Position.buf"), pos).unwrap();
        fs::write(dir.join("Meshes/Vector.buf"), vec![127u8, 0, 0, 127, 0, 0, 127, 127].repeat(nv)).unwrap();
        fs::write(dir.join("Meshes/Texcoord.buf"), vec![0u8; 8 * nv]).unwrap();
        fs::write(dir.join("Meshes/Color.buf"), vec![0xffu8; 4 * nv]).unwrap();
        fs::write(dir.join("Meshes/Blend.buf"), vec![0u8, 1, 0, 0, 200, 55, 0, 0].repeat(nv)).unwrap();
        let mut idx = Vec::new();
        for i in 0..nv as u32 {
            idx.extend_from_slice(&i.to_le_bytes());
        }
        fs::write(dir.join("Meshes/Index.buf"), idx).unwrap();
        let mut ini = File::create(dir.join("mod.ini")).unwrap();
        write!(
            ini,
            "; WWMI synthetic toggle mod\n\
             [Constants]\n\
             global persist $dress = 1\n\
             \n\
             [ResourcePos]\nfilename = Meshes/Position.buf\n\
             [ResourceVec]\nfilename = Meshes/Vector.buf\n\
             [ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n\
             [ResourceCol]\nfilename = Meshes/Color.buf\n\
             [ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n\
             [ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n\
             [KeyDress]\nkey = 5\ntype = cycle\n$dress = 0,1\n\
             [TextureOverrideComponent0]\nhash = deadbeef\n\
             if $dress == 1\n\
             ; [mesh:Component 0 Dress]\n\
             drawindexed = 12, 0, 0\n\
             else\n\
             ; [mesh:Component 0 Body]\n\
             drawindexed = 12, 12, 0\n\
             endif\n"
        )
        .unwrap();
    }

    #[test]
    fn wwmi_toggles_can_be_reopened_and_applied_without_repicking_source() {
        let tmp = std::env::temp_dir().join(format!("wai_wwmi_toggle_adj_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let app_root = tmp.join("app");
        copy_dir_files(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skeletons"),
            &app_root.join("skeletons"),
        );
        let mod_dir = tmp.join("ToggleMod");
        write_toggle_mod(&mod_dir);

        let mut lib = Library::open(Some(&app_root), Some(&tmp.join("userdata"))).unwrap();
        let imported = lib
            .import_wwmi_mod_character_with_vars(
                &mod_dir,
                Some("yangyang"),
                Some("syn_toggle"),
                Some("開關測試"),
                Some("yangyang"),
                None,
                &|_| {},
            )
            .unwrap();
        assert_eq!(imported.character.id, "syn_toggle");

        let sidecar = lib.skeletons_write_dir.join("syn_toggle.wwmi_import.json");
        assert!(sidecar.is_file(), "import should persist source and vars");
        let listed = lib.list_wwmi_char_toggles("syn_toggle").unwrap();
        let names: Vec<String> = listed["toggles"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(|s| s.to_string()))
            .collect();
        assert!(names.iter().any(|n| n == "$dress"), "{names:?}");
        assert_eq!(listed["source"].as_str().unwrap(), mod_dir.to_string_lossy());

        let mesh_before = fs::read(lib.skeletons_write_dir.join("meshes/syn_toggle/Position.buf")).unwrap();
        let vars = HashMap::from([("$dress".to_string(), 0.0)]);
        lib.apply_wwmi_char_toggles("syn_toggle", Some(&vars), &|_| {})
            .unwrap();
        let listed2 = lib.list_wwmi_char_toggles("syn_toggle").unwrap();
        assert_eq!(listed2["vars"]["$dress"].as_f64(), Some(0.0));
        let mesh_after = fs::read(lib.skeletons_write_dir.join("meshes/syn_toggle/Position.buf")).unwrap();
        assert_ne!(mesh_before, mesh_after, "changing $dress should rebake a different mesh");
        assert_eq!(
            lib.character_by_id("syn_toggle").map(|c| c.id.as_str()),
            Some("syn_toggle")
        );

        fs::rename(&mod_dir, tmp.join("ToggleMod_moved")).unwrap();
        let missing = lib.list_wwmi_char_toggles("syn_toggle").unwrap_err().to_string();
        assert!(missing.contains("找不到原本的外觀 Mod"), "{missing}");
        fs::rename(tmp.join("ToggleMod_moved"), &mod_dir).unwrap();

        let _ = fs::remove_file(&sidecar);
        let bmap = lib.skeletons_write_dir.join("syn_toggle_bone_map.json");
        let mut bone: serde_json::Value = serde_json::from_str(&fs::read_to_string(&bmap).unwrap()).unwrap();
        if let Some(obj) = bone.as_object_mut() {
            obj.remove("source_wwmi_mod");
            obj.remove("var_overrides");
        }
        fs::write(&bmap, serde_json::to_string_pretty(&bone).unwrap()).unwrap();
        let old = lib.list_wwmi_char_toggles("syn_toggle").unwrap_err().to_string();
        assert!(old.contains("請重新匯入一次"), "{old}");

        let pak = lib.list_wwmi_char_toggles("yangyang").unwrap_err().to_string();
        assert!(pak.contains("不是從 WWMI 外觀 Mod 匯入"), "{pak}");

        let _ = fs::remove_dir_all(&tmp);
    }

    fn write_alpha_mod(dir: &Path, label: &str, alpha: u8, blend: Option<f32>) {
        fs::create_dir_all(dir.join("Meshes")).unwrap();
        fs::create_dir_all(dir.join("Textures")).unwrap();
        let nv = 24usize;
        let mut pos = Vec::new();
        for i in 0..nv {
            pos.extend_from_slice(&0.0f32.to_le_bytes());
            pos.extend_from_slice(&0.0f32.to_le_bytes());
            pos.extend_from_slice(&(i as f32).to_le_bytes());
        }
        fs::write(dir.join("Meshes/Position.buf"), pos).unwrap();
        fs::write(dir.join("Meshes/Vector.buf"), vec![127u8, 0, 0, 127, 0, 0, 127, 127].repeat(nv)).unwrap();
        fs::write(dir.join("Meshes/Texcoord.buf"), vec![0u8; 8 * nv]).unwrap();
        fs::write(dir.join("Meshes/Color.buf"), vec![0xffu8; 4 * nv]).unwrap();
        fs::write(dir.join("Meshes/Blend.buf"), vec![0u8, 1, 0, 0, 200, 55, 0, 0].repeat(nv)).unwrap();
        let mut idx = Vec::new();
        for i in 0..nv as u32 {
            idx.extend_from_slice(&i.to_le_bytes());
        }
        fs::write(dir.join("Meshes/Index.buf"), idx).unwrap();
        let rgba = [190u8, 150, 130, alpha].repeat(64);
        crate::fmodel_char::write_dds_rgba8(&dir.join("Textures/diffuse.dds"), 8, 8, &rgba, true).unwrap();
        let shader = if let Some(op) = blend {
            format!(
                "[CustomShaderBlend]\n\
                 blend = ADD BLEND_FACTOR INV_BLEND_FACTOR\n\
                 blend_factor[0] = {op}\n\
                 blend_factor[1] = {op}\n\
                 blend_factor[2] = {op}\n\
                 blend_factor[3] = 1\n\
                 drawindexed = 24, 0, 0\n\
                 ps-t0 = ResourceDiff\n"
            )
        } else {
            String::new()
        };
        let draw = if blend.is_some() {
            "run = CustomShaderBlend\n".to_string()
        } else {
            "drawindexed = 24, 0, 0\nps-t0 = ResourceDiff\n".to_string()
        };
        let mut ini = File::create(dir.join("mod.ini")).unwrap();
        write!(
            ini,
            "[ResourcePos]\nfilename = Meshes/Position.buf\n\
             [ResourceVec]\nfilename = Meshes/Vector.buf\n\
             [ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n\
             [ResourceCol]\nfilename = Meshes/Color.buf\n\
             [ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n\
             [ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n\
             [ResourceDiff]\nfilename = Textures/diffuse.dds\n\
             {shader}\
             [TextureOverrideComponent0]\nhash = deadbeef\n\
             ; [mesh:Component 0 {label}]\n\
             {draw}"
        )
        .unwrap();
    }

    fn imported_section(lib: &Library, char_id: &str) -> serde_json::Value {
        let raw = fs::read_to_string(lib.skeletons_write_dir.join(format!("{char_id}_bone_map.json"))).unwrap();
        let bone: serde_json::Value = serde_json::from_str(&raw).unwrap();
        bone["sections"][0].clone()
    }

    #[test]
    fn native_shading_alpha_is_not_imported_as_forty_percent_opacity() {
        let tmp = std::env::temp_dir().join(format!("wai_native_alpha_import_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let app_root = tmp.join("app");
        copy_dir_files(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skeletons"),
            &app_root.join("skeletons"),
        );
        let mut lib = Library::open(Some(&app_root), Some(&tmp.join("userdata"))).unwrap();

        let native_dir = tmp.join("NativeShade");
        write_alpha_mod(&native_dir, "transparentbody", 102, None);
        lib.import_wwmi_mod_character_with_vars(
            &native_dir,
            Some("yangyang"),
            Some("syn_native"),
            Some("原生著色"),
            Some("yangyang"),
            None,
            &|_| {},
        )
        .unwrap();
        let native = imported_section(&lib, "syn_native");
        assert!(native.get("opacity").is_none(), "{native}");
        assert_ne!(native["kind"].as_str(), Some("alpha"), "{native}");

        let veil_dir = tmp.join("CoverageVeil");
        write_alpha_mod(&veil_dir, "transparentveil", 40, None);
        lib.import_wwmi_mod_character_with_vars(
            &veil_dir,
            Some("yangyang"),
            Some("syn_veil"),
            Some("薄紗"),
            Some("yangyang"),
            None,
            &|_| {},
        )
        .unwrap();
        let veil = imported_section(&lib, "syn_veil");
        let veil_op = veil["opacity"].as_f64().unwrap_or(0.0);
        assert!(veil_op > 0.12 && veil_op < 0.25, "{veil}");

        let blend_dir = tmp.join("AuthorBlend");
        write_alpha_mod(&blend_dir, "seethrough", 102, Some(0.4));
        lib.import_wwmi_mod_character_with_vars(
            &blend_dir,
            Some("yangyang"),
            Some("syn_blend"),
            Some("作者混合"),
            Some("yangyang"),
            None,
            &|_| {},
        )
        .unwrap();
        let blend = imported_section(&lib, "syn_blend");
        let blend_op = blend["opacity"].as_f64().unwrap_or(0.0);
        assert!((blend_op - 0.4).abs() < 1e-5, "{blend}");
        assert_eq!(blend["opacity_from_blend"].as_bool(), Some(true), "{blend}");

        let _ = fs::remove_dir_all(&tmp);
    }

    fn write_size_slider_mod(dir: &Path) {
        fs::create_dir_all(dir.join("Meshes")).unwrap();
        fs::create_dir_all(dir.join("Textures")).unwrap();
        let nv = 24usize;
        let mut pos = Vec::new();
        for i in 0..nv {
            let z = if i % 12 == 0 { 0.0f32 } else { 100.0f32 };
            pos.extend_from_slice(&0.0f32.to_le_bytes());
            pos.extend_from_slice(&0.0f32.to_le_bytes());
            pos.extend_from_slice(&z.to_le_bytes());
        }
        fs::write(dir.join("Meshes/Position.buf"), pos).unwrap();
        fs::write(dir.join("Meshes/Vector.buf"), vec![127u8, 0, 0, 127, 0, 0, 127, 127].repeat(nv)).unwrap();
        fs::write(dir.join("Meshes/Texcoord.buf"), vec![0u8; 8 * nv]).unwrap();
        fs::write(dir.join("Meshes/Color.buf"), vec![0xffu8; 4 * nv]).unwrap();
        fs::write(dir.join("Meshes/Blend.buf"), vec![0u8, 1, 0, 0, 200, 55, 0, 0].repeat(nv)).unwrap();
        let mut idx = Vec::new();
        for i in 0..nv as u32 {
            idx.extend_from_slice(&i.to_le_bytes());
        }
        fs::write(dir.join("Meshes/Index.buf"), idx).unwrap();
        let ini = "\
[Constants]\n\
global persist $size = 0\n\
global persist $dress = 1\n\
\n\
[ResourcePos]\nfilename = Meshes/Position.buf\n\
[ResourceVec]\nfilename = Meshes/Vector.buf\n\
[ResourceUV]\nstride = 8\nfilename = Meshes/Texcoord.buf\n\
[ResourceCol]\nfilename = Meshes/Color.buf\n\
[ResourceBlend]\nstride = 8\nfilename = Meshes/Blend.buf\n\
[ResourceIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = Meshes/Index.buf\n\
[KeyDress]\nkey = 5\ntype = cycle\n$dress = 0,1\n\
[TextureOverrideMarkBoneDataCB]\nhash = f02baf77\nfilter_index = 3381.7777\n\
[CommandListMergeSkeleton]\n\
if vs-cb4 == 3381.7777\n\
$\\WWMIv1\\custom_mesh_scale = 1.00 - 0.20 * $size\n\
run = CustomShader\\WWMIv1\\SkeletonMerger\n\
endif\n\
[TextureOverrideComponent0]\nhash = deadbeef\n\
run = CommandListMergeSkeleton\n\
if $dress == 1\n\
; [mesh:Component 0 Dress]\n\
drawindexed = 12, 0, 0\n\
else\n\
; [mesh:Component 0 Body]\n\
drawindexed = 12, 12, 0\n\
endif\n";
        fs::write(dir.join("mod.ini"), ini).unwrap();
    }

    fn mesh_z_span(path: &Path) -> f32 {
        let raw = fs::read(path).unwrap();
        let mut min_z = f32::MAX;
        let mut max_z = f32::MIN;
        for chunk in raw.chunks_exact(12) {
            let z = f32::from_le_bytes(chunk[8..12].try_into().unwrap());
            min_z = min_z.min(z);
            max_z = max_z.max(z);
        }
        max_z - min_z
    }

    #[test]
    fn size_slider_survives_import_and_rebake() {
        let tmp = std::env::temp_dir().join(format!("wai_size_slider_rebake_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let app_root = tmp.join("app");
        copy_dir_files(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skeletons"),
            &app_root.join("skeletons"),
        );
        let mod_dir = tmp.join("SizeSliderMod");
        write_size_slider_mod(&mod_dir);

        let mut lib = Library::open(Some(&app_root), Some(&tmp.join("userdata"))).unwrap();
        lib.import_wwmi_mod_character_with_vars(
            &mod_dir,
            Some("yangyang"),
            Some("syn_size"),
            Some("體型滑桿"),
            Some("yangyang"),
            None,
            &|_| {},
        )
        .unwrap();
        let mesh = lib.skeletons_write_dir.join("meshes/syn_size/Position.buf");
        let span0 = mesh_z_span(&mesh);
        assert!((span0 - 100.0).abs() < 0.05, "default size should keep height, got {span0}");

        let listed = lib.list_wwmi_char_toggles("syn_size").unwrap();
        let names: Vec<String> = listed["toggles"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(|s| s.to_string()))
            .collect();
        assert!(names.iter().any(|n| n.eq_ignore_ascii_case("$size")), "{names:?}");

        let vars = HashMap::from([("$size".to_string(), 1.0), ("$dress".to_string(), 1.0)]);
        lib.apply_wwmi_char_toggles("syn_size", Some(&vars), &|_| {})
            .unwrap();
        let span1 = mesh_z_span(&mesh);
        assert!((span1 - 80.0).abs() < 0.05, "size 1 should rebake to 80% height, got {span1}");

        let dress_only = HashMap::from([("$dress".to_string(), 0.0)]);
        lib.apply_wwmi_char_toggles("syn_size", Some(&dress_only), &|_| {})
            .unwrap();
        let listed2 = lib.list_wwmi_char_toggles("syn_size").unwrap();
        assert_eq!(listed2["vars"]["$size"].as_f64(), Some(1.0));
        let span2 = mesh_z_span(&mesh);
        assert!(
            (span2 - 80.0).abs() < 0.05,
            "rebake of clothing should keep the size slider, got {span2}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
