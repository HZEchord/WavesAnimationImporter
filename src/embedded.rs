use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use std::io::Read;

const BODY_POSE_HLSL_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/BodyPoseOverride.hlsl.gz"));
const FACE_MORPH_HLSL_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/FaceMorphOverride.hlsl.gz"));
const WARDROBE_SHAPE_HLSL_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/WardrobeShapeOverride.hlsl.gz"));
const LIQUID_HLSL_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/LiquidOverride.hlsl.gz"));
const HOSTS_JSON_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hosts.json.gz"));
const WUWA_KEYS_JSON_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wuwa_keys.json.gz"));

const ROVER_MALE_MAP_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rover_male_bone_map.json.gz"));
const ROVER_MALE_COLLIDERS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rover_male_bone_map.colliders.json.gz"));
const ROVER_MALE_PROPS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rover_male_bone_map.props.json.gz"));

const YANGYANG_MAP_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/yangyang_bone_map.json.gz"));
const YANGYANG_COLLIDERS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/yangyang_bone_map.colliders.json.gz"));
const YANGYANG_PROPS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/yangyang_bone_map.props.json.gz"));
const UI_INDEX_HTML_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/index.html.gz"));
const UI_I18N_JS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/i18n.js.gz"));
const UI_I18N_MESSAGES_JS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/i18n_messages.js.gz"));

pub fn decompress_utf8(gz: &[u8]) -> Result<String> {
    let mut decoder = GzDecoder::new(gz);
    let mut out = String::new();
    decoder
        .read_to_string(&mut out)
        .context("failed to decompress embedded gzipped asset")?;
    Ok(out)
}

pub fn body_pose_hlsl() -> Result<String> {
    decompress_utf8(BODY_POSE_HLSL_GZ)
}

pub fn face_morph_hlsl() -> Result<String> {
    decompress_utf8(FACE_MORPH_HLSL_GZ)
}

pub fn wardrobe_shape_hlsl() -> Result<String> {
    decompress_utf8(WARDROBE_SHAPE_HLSL_GZ)
}

pub fn liquid_hlsl() -> Result<String> {
    decompress_utf8(LIQUID_HLSL_GZ)
}

pub fn hosts_json() -> Result<String> {
    decompress_utf8(HOSTS_JSON_GZ)
}

pub fn wuwa_keys_json() -> Result<String> {
    decompress_utf8(WUWA_KEYS_JSON_GZ)
}

/// In debug builds, prefer the on-disk UI file so interface tweaks only need
/// a restart (or a page reload), not a rebuild. Release builds always use
/// the embedded copy, so the shipped single-exe behaviour is unchanged.
/// `CARGO_MANIFEST_DIR` is the source tree this binary was built from; if
/// the file is missing or unreadable we silently fall back to embedded.
#[cfg(debug_assertions)]
fn debug_ui_file(rel: &str) -> Option<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(path).ok()
}

pub fn ui_index_html() -> Result<String> {
    #[cfg(debug_assertions)]
    if let Some(html) = debug_ui_file("ui/index.html") {
        return Ok(html);
    }
    decompress_utf8(UI_INDEX_HTML_GZ)
}

/// Scripts referenced by index.html, by request path.
pub fn ui_script(path: &str) -> Option<Result<String>> {
    #[cfg(debug_assertions)]
    {
        let rel = match path {
            "/i18n.js" => Some("ui/i18n.js"),
            "/i18n_messages.js" => Some("ui/i18n_messages.js"),
            _ => None,
        };
        if let Some(js) = rel.and_then(debug_ui_file) {
            return Some(Ok(js));
        }
    }
    match path {
        "/i18n.js" => Some(decompress_utf8(UI_I18N_JS_GZ)),
        "/i18n_messages.js" => Some(decompress_utf8(UI_I18N_MESSAGES_JS_GZ)),
        _ => None,
    }
}

pub fn builtin_skeleton_jsons(id: &str) -> Result<Option<(String, String, String)>> {
    match id {
        "rover_male" => Ok(Some((
            decompress_utf8(ROVER_MALE_MAP_GZ)?,
            decompress_utf8(ROVER_MALE_COLLIDERS_GZ)?,
            decompress_utf8(ROVER_MALE_PROPS_GZ)?,
        ))),
        "yangyang" => Ok(Some((
            decompress_utf8(YANGYANG_MAP_GZ)?,
            decompress_utf8(YANGYANG_COLLIDERS_GZ)?,
            decompress_utf8(YANGYANG_PROPS_GZ)?,
        ))),
        _ => Ok(None),
    }
}
