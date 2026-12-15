use anyhow::{Context, Result};
use flate2::read::GzDecoder;
use std::io::Read;

const BODY_POSE_HLSL_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/BodyPoseOverride.hlsl.gz"));
const FACE_MORPH_HLSL_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/FaceMorphOverride.hlsl.gz"));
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

pub fn liquid_hlsl() -> Result<String> {
    decompress_utf8(LIQUID_HLSL_GZ)
}

pub fn hosts_json() -> Result<String> {
    decompress_utf8(HOSTS_JSON_GZ)
}

pub fn wuwa_keys_json() -> Result<String> {
    decompress_utf8(WUWA_KEYS_JSON_GZ)
}

pub fn ui_index_html() -> Result<String> {
    decompress_utf8(UI_INDEX_HTML_GZ)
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
