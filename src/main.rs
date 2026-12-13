mod bake;
mod embedded;
mod face_morph;
mod math;
mod physics;
mod skeleton;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Instant;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Deserialize)]
struct WuwaKeysPreview {
    #[serde(rename = "dynamicKeys", default)]
    dynamic_keys: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct HostsPreview {
    hosts: HashMap<String, serde_json::Value>,
}

fn cmd_info() -> Result<()> {
    let rm = skeleton::Skeleton::load_builtin("rover_male")?;
    let yy = skeleton::Skeleton::load_builtin("yangyang")?;
    let bp = embedded::body_pose_hlsl()?;
    let fm = embedded::face_morph_hlsl()?;
    let hosts: HostsPreview = serde_json::from_str(&embedded::hosts_json()?)?;
    let keys: WuwaKeysPreview = serde_json::from_str(&embedded::wuwa_keys_json()?)?;
    println!("WavesAnimationImporter {VERSION}");
    println!("embedded rover_male: {} bones, {} sections, {} colliders", rm.names.len(), rm.sections.len(), rm.colliders.len());
    println!("embedded yangyang:   {} bones, {} sections, {} colliders", yy.names.len(), yy.sections.len(), yy.colliders.len());
    println!("embedded hosts:      {}", hosts.hosts.len());
    println!("embedded wuwa_keys:  {} dynamic keys", keys.dynamic_keys.len());
    println!("embedded shaders:    BodyPoseOverride={} B, FaceMorphOverride={} B", bp.len(), fm.len());
    Ok(())
}

fn cmd_bake(args: &[String]) -> Result<()> {
    let mut skel_spec: Option<String> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut cb_hash = "f02baf77".to_string();
    let mut mod_name = bake::MOD_NAME.to_string();
    let mut spring = true;
    let mut compact = false;
    let mut exclude_chest = false;
    let mut exclude_hair = false;
    let mut host_anim_enabled = true;
    let mut slot_specs: Vec<(usize, PathBuf)> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--skeleton" => {
                i += 1;
                skel_spec = Some(args.get(i).context("--skeleton requires a value")?.clone());
            }
            "--slot" => {
                i += 1;
                let spec = args.get(i).context("--slot requires SLOT=PATH")?;
                let (s_str, p_str) = spec
                    .split_once('=')
                    .with_context(|| format!("invalid --slot format (expected SLOT=PATH): {spec}"))?;
                let slot: usize = s_str.parse().context("invalid slot number")?;
                slot_specs.push((slot, PathBuf::from(p_str)));
            }
            "--out" => {
                i += 1;
                out_dir = Some(PathBuf::from(args.get(i).context("--out requires a path")?));
            }
            "--cb-hash" => {
                i += 1;
                cb_hash = args.get(i).context("--cb-hash requires a value")?.clone();
            }
            "--mod-name" => {
                i += 1;
                mod_name = args.get(i).context("--mod-name requires a value")?.clone();
            }
            "--no-spring" => spring = false,
            "--compact" => compact = true,
            "--exclude-chest" => exclude_chest = true,
            "--exclude-hair" => exclude_hair = true,
            "--no-host-anim" => host_anim_enabled = false,
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let skel_spec = skel_spec.context("--skeleton is required")?;
    let out_dir = out_dir.context("--out is required")?;
    if slot_specs.is_empty() {
        bail!("at least one --slot SLOT=PATH is required");
    }

    let t0 = Instant::now();
    let mut sk = skeleton::Skeleton::load_any(&skel_spec)?;
    if exclude_chest {
        sk.spring_exclude.insert("chest".to_string());
    }
    if exclude_hair {
        sk.spring_exclude.insert("hair".to_string());
        sk.spring_exclude.insert("cloth".to_string());
    }

    let mut clips = BTreeMap::new();
    for (slot, cpath) in slot_specs {
        let clip = skeleton::Clip::load_file(&cpath, Some(&sk))?;
        clips.insert(slot, clip);
    }

    let summary = bake::bake_slots_to_mod(
        &sk,
        &clips,
        &out_dir,
        &cb_hash,
        spring,
        &mod_name,
        compact,
        host_anim_enabled,
    )?;
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "baked {} slot(s) to {} in {:.1} ms",
        summary.len(),
        out_dir.display(),
        elapsed_ms
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        None | Some("--version") | Some("-V") | Some("info") => cmd_info(),
        Some("bake") => cmd_bake(&args[1..]),
        Some(other) => bail!("unknown command '{other}'. Expected: info | bake"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_entry_is_80_bytes() {
        assert_eq!(std::mem::size_of::<bake::PoseEntry>(), 80);
    }

    #[test]
    fn embedded_assets_decompress_and_parse() {
        cmd_info().expect("embedded assets should load cleanly");
    }

    #[test]
    fn identity_clip_gives_identity_skin() {
        let sk = skeleton::Skeleton::load_builtin("rover_male").unwrap();
        let clip = skeleton::Clip {
            format: skeleton::FORMAT_NAME.to_string(),
            version: 1,
            name: "bind".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 2,
            tracks: HashMap::new(),
            morphs: HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let skin = sk.skin_matrices(&clip, false);
        assert_eq!(skin.len(), 2);
        for frame in &skin {
            for m in frame {
                for r in 0..4 {
                    for c in 0..4 {
                        let expect = if r == c { 1.0 } else { 0.0 };
                        assert!((m[r][c] - expect).abs() < 1e-10);
                    }
                }
            }
        }
    }
}
