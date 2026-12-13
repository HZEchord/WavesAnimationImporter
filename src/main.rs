mod bake;
mod embedded;
mod face_morph;
mod fbx;
mod group_bake;
mod math;
mod paired;
mod physics;
mod retarget;
mod skeleton;
mod vmd;

use anyhow::{anyhow, bail, Context, Result};
use group_bake::{PartnerMode, PartnerSpec};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fs;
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
    println!(
        "embedded rover_male: {} bones, {} sections, {} colliders",
        rm.names.len(),
        rm.sections.len(),
        rm.colliders.len()
    );
    println!(
        "embedded yangyang:   {} bones, {} sections, {} colliders",
        yy.names.len(),
        yy.sections.len(),
        yy.colliders.len()
    );
    println!("embedded hosts:      {}", hosts.hosts.len());
    println!("embedded wuwa_keys:  {} dynamic keys", keys.dynamic_keys.len());
    println!(
        "embedded shaders:    BodyPoseOverride={} B, FaceMorphOverride={} B",
        bp.len(),
        fm.len()
    );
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

fn cmd_import_motion(args: &[String]) -> Result<()> {
    let mut input: Option<String> = None;
    let mut skel_spec: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut clip_name: Option<String> = None;
    let mut in_place = false;
    let mut loop_anim = true;
    let mut foot_ik = false;
    let mut fixed_scale: Option<f64> = None;
    let mut preserve_origin = false;
    let mut fps: Option<f64> = None;
    let mut frames: Option<usize> = None;
    let mut overrides: HashMap<String, String> = HashMap::new();
    let mut print_scale_only = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" => {
                i += 1;
                input = Some(args.get(i).context("--input requires a value")?.clone());
            }
            "--skeleton" => {
                i += 1;
                skel_spec = Some(args.get(i).context("--skeleton requires a value")?.clone());
            }
            "--out" => {
                i += 1;
                out_path = Some(PathBuf::from(args.get(i).context("--out requires a path")?));
            }
            "--name" => {
                i += 1;
                clip_name = Some(args.get(i).context("--name requires a value")?.clone());
            }
            "--in-place" => in_place = true,
            "--no-loop" => loop_anim = false,
            "--foot-ik" => foot_ik = true,
            "--fixed-scale" => {
                i += 1;
                fixed_scale = Some(
                    args.get(i)
                        .context("--fixed-scale requires a float")?
                        .parse()
                        .context("invalid --fixed-scale")?,
                );
            }
            "--preserve-origin" => preserve_origin = true,
            "--fps" => {
                i += 1;
                fps = Some(
                    args.get(i)
                        .context("--fps requires a float")?
                        .parse()
                        .context("invalid --fps")?,
                );
            }
            "--frames" => {
                i += 1;
                frames = Some(
                    args.get(i)
                        .context("--frames requires an integer")?
                        .parse()
                        .context("invalid --frames")?,
                );
            }
            "--override" => {
                i += 1;
                let spec = args.get(i).context("--override requires TARGET=SOURCE")?;
                let (t, s) = spec
                    .split_once('=')
                    .context("invalid --override format (expected TARGET=SOURCE)")?;
                overrides.insert(t.to_string(), s.to_string());
            }
            "--print-scale-only" => print_scale_only = true,
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let input = input.context("--input is required")?;
    let skel_spec = skel_spec.context("--skeleton is required")?;
    let sk = skeleton::Skeleton::load_any(&skel_spec)?;

    if input == "__builtin_idle__" {
        let out_path = out_path.context("--out is required")?;
        let mut clip =
            paired::generate_natural_idle_clip(&sk, frames.unwrap_or(120), fps.unwrap_or(30.0))?;
        if let Some(n) = clip_name {
            clip.name = n;
        }
        bake::write_atomic(&out_path, clip.to_json_string()?.as_bytes())?;
        println!("generated natural idle ({} frames)", clip.frame_count);
        return Ok(());
    }

    let in_path = PathBuf::from(&input);
    let ext = in_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let src = match ext.as_str() {
        "vmd" => vmd::VmdMotion::load(&in_path)?.sample()?,
        "fbx" => fbx::load_fbx_motion(&in_path)?,
        _ => bail!("不支援的動作檔格式：{input}"),
    };

    let ov_opt = if overrides.is_empty() {
        None
    } else {
        Some(&overrides)
    };
    if print_scale_only {
        let s = retarget::leg_height_scale(&src, &sk, ov_opt)?;
        println!("{{\"leg_height_scale\": {s:.9}}}");
        return Ok(());
    }

    let out_path = out_path.context("--out is required")?;
    let default_name = in_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let opts = retarget::RetargetOptions {
        name: clip_name.as_deref().unwrap_or(default_name),
        loop_anim,
        in_place,
        align_directions: true,
        overrides: ov_opt,
        fixed_scale,
        preserve_origin,
        foot_ik,
    };
    let (clip, info) = retarget::retarget(&src, &sk, &opts).map_err(|e| anyhow!(e.message))?;
    bake::write_atomic(&out_path, clip.to_json_string()?.as_bytes())?;
    println!(
        "imported '{}' ({} frames @ {} fps, mapped {} bones, scale={:.4})",
        clip.name,
        clip.frame_count,
        clip.fps,
        info.mapped.len(),
        info.height_scale
    );
    Ok(())
}

fn cmd_host_interaction(args: &[String]) -> Result<()> {
    let mut host_spec: Option<String> = None;
    let mut partner_spec: Option<String> = None;
    let mut partner_clip_path: Option<PathBuf> = None;
    let mut action: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut gaze_out: Option<PathBuf> = None;
    let mut place = paired::Placement::default();
    let mut has_place_arg = false;
    let mut contact_offset = [0.0_f64; 3];

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--host" => {
                i += 1;
                host_spec = Some(args.get(i).context("--host requires a value")?.clone());
            }
            "--partner" => {
                i += 1;
                partner_spec = Some(args.get(i).context("--partner requires a value")?.clone());
            }
            "--partner-clip" => {
                i += 1;
                partner_clip_path = Some(PathBuf::from(
                    args.get(i).context("--partner-clip requires a path")?,
                ));
            }
            "--action" => {
                i += 1;
                action = Some(args.get(i).context("--action requires a value")?.clone());
            }
            "--out" => {
                i += 1;
                out_path = Some(PathBuf::from(args.get(i).context("--out requires a path")?));
            }
            "--gaze-out" => {
                i += 1;
                gaze_out = Some(PathBuf::from(
                    args.get(i).context("--gaze-out requires a path")?,
                ));
            }
            "--right" => {
                i += 1;
                place.right = args.get(i).context("--right")?.parse()?;
                has_place_arg = true;
            }
            "--forward" => {
                i += 1;
                place.forward = args.get(i).context("--forward")?.parse()?;
                has_place_arg = true;
            }
            "--up" => {
                i += 1;
                place.up = args.get(i).context("--up")?.parse()?;
                has_place_arg = true;
            }
            "--yaw" => {
                i += 1;
                place.yaw = args.get(i).context("--yaw")?.parse()?;
                has_place_arg = true;
            }
            "--offset" => {
                i += 1;
                let parts: Vec<f64> = args
                    .get(i)
                    .context("--offset requires R,F,U")?
                    .split(',')
                    .map(|s| s.trim().parse::<f64>())
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                if parts.len() != 3 {
                    bail!("--offset expects 3 comma-separated floats");
                }
                contact_offset = [parts[0], parts[1], parts[2]];
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let raw_action = action.context("--action is required")?;
    let action_key = raw_action.strip_prefix("pose:").unwrap_or(&raw_action);
    if !has_place_arg {
        if let Some(p) = paired::find_preset(action_key) {
            place = p.placement;
        }
    }
    let host_sk = skeleton::Skeleton::load_any(&host_spec.context("--host is required")?)?;
    let partner_sk =
        skeleton::Skeleton::load_any(&partner_spec.context("--partner is required")?)?;
    let partner_clip = skeleton::Clip::load_file(
        &partner_clip_path.context("--partner-clip is required")?,
        Some(&partner_sk),
    )?;
    let out_path = out_path.context("--out is required")?;

    let clip = paired::generate_host_interaction_clip(
        &host_sk,
        &partner_sk,
        &partner_clip,
        action_key,
        &place,
        contact_offset,
    )?;
    bake::write_atomic(&out_path, clip.to_json_string()?.as_bytes())?;

    if let Some(gp) = gaze_out {
        let gaze = paired::compute_partner_gaze_yaw(&host_sk, &partner_sk, &partner_clip, &place);
        let json = serde_json::to_string(&gaze)?;
        bake::write_atomic(&gp, json.as_bytes())?;
    }
    println!(
        "generated host interaction '{}' ({} frames)",
        action_key, clip.frame_count
    );
    Ok(())
}

#[derive(Deserialize)]
struct PartnerJobConfig {
    skeleton: String,
    name: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    alternate: bool,
    #[serde(default)]
    right: Option<f64>,
    #[serde(default)]
    forward: Option<f64>,
    #[serde(default)]
    up: Option<f64>,
    #[serde(default)]
    yaw: Option<f64>,
    #[serde(default)]
    clips: BTreeMap<usize, PathBuf>,
    #[serde(default)]
    gaze_yaw_map: HashMap<usize, Vec<f32>>,
    #[serde(default)]
    gentle_smile: f32,
}

#[derive(Deserialize)]
struct StageJobConfig {
    host_skeleton: String,
    #[serde(default)]
    host_id: Option<String>,
    #[serde(default)]
    skeletons_dir: Option<PathBuf>,
    #[serde(default)]
    host_clips: BTreeMap<usize, PathBuf>,
    #[serde(default = "default_true_flag")]
    host_anim_enabled: bool,
    out_dir: PathBuf,
    #[serde(default = "default_cb_hash")]
    cb_hash: String,
    #[serde(default = "default_mod_name")]
    mod_name: String,
    #[serde(default = "default_true_flag")]
    spring: bool,
    #[serde(default)]
    compact: bool,
    #[serde(default = "default_true_flag")]
    spawn_enabled: bool,
    #[serde(default)]
    hide_host: bool,
    #[serde(default = "default_neg_one")]
    default_spawn_sel: i32,
    #[serde(default)]
    partners: Vec<PartnerJobConfig>,
}

fn default_true_flag() -> bool {
    true
}
fn default_cb_hash() -> String {
    "f02baf77".to_string()
}
fn default_mod_name() -> String {
    bake::MOD_NAME.to_string()
}
fn default_neg_one() -> i32 {
    -1
}

fn build_partner_specs(
    jobs: &[PartnerJobConfig],
    load_clips: bool,
) -> Result<Vec<PartnerSpec>> {
    let mut specs = Vec::with_capacity(jobs.len());
    for job in jobs {
        let mode = PartnerMode::from_opts(job.mode.as_deref(), job.alternate);
        let default_f = if mode == PartnerMode::Spawn { 120.0 } else { 0.0 };
        let default_y = if mode == PartnerMode::Spawn { 180.0 } else { 0.0 };
        let sk = skeleton::Skeleton::load_any(&job.skeleton)?;
        let mut clips = BTreeMap::new();
        if load_clips {
            for (&slot, path) in &job.clips {
                let mut clip = skeleton::Clip::load_file(path, Some(&sk))?;
                if let Some(gy) = job.gaze_yaw_map.get(&slot) {
                    clip.gaze_yaw = Some(gy.clone());
                }
                clip.gentle_smile = job.gentle_smile;
                clips.insert(slot, clip);
            }
        }
        specs.push(PartnerSpec {
            skeleton: sk,
            name: job.name.clone(),
            clips,
            right: job.right.unwrap_or(0.0),
            forward: job.forward.unwrap_or(default_f),
            up: job.up.unwrap_or(0.0),
            yaw: job.yaw.unwrap_or(default_y),
            mode,
        });
    }
    Ok(specs)
}

fn parse_config_arg(args: &[String]) -> Result<PathBuf> {
    let mut cfg: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                i += 1;
                cfg = Some(PathBuf::from(
                    args.get(i).context("--config requires a path")?,
                ));
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }
    cfg.context("--config is required")
}

fn cmd_bake_stage(args: &[String]) -> Result<()> {
    let cfg_path = parse_config_arg(args)?;
    let raw = fs::read_to_string(&cfg_path)
        .with_context(|| format!("failed to read config {}", cfg_path.display()))?;
    let job: StageJobConfig = serde_json::from_str(&raw)?;

    let host_sk = skeleton::Skeleton::load_any(&job.host_skeleton)?;
    let mut host_clips = BTreeMap::new();
    for (&slot, path) in &job.host_clips {
        host_clips.insert(slot, skeleton::Clip::load_file(path, Some(&host_sk))?);
    }
    if host_clips.is_empty() {
        if job.host_anim_enabled {
            bail!("host_clips 不可為空");
        }
        host_clips.insert(
            1,
            skeleton::Clip {
                format: skeleton::FORMAT_NAME.to_string(),
                version: 1,
                name: "原動作".to_string(),
                fps: 30.0,
                loop_anim: true,
                frame_count: 2,
                tracks: HashMap::new(),
                morphs: HashMap::new(),
                gaze_yaw: None,
                gentle_smile: 0.0,
            },
        );
    }

    let t0 = Instant::now();
    let baked_meta = bake::bake_slots_to_mod(
        &host_sk,
        &host_clips,
        &job.out_dir,
        &job.cb_hash,
        job.spring,
        &job.mod_name,
        job.compact,
        job.host_anim_enabled,
    )?;

    if !job.partners.is_empty() {
        let inferred_host_id = job
            .host_id
            .clone()
            .or_else(|| {
                if !host_sk.custom_mesh {
                    Some(job.host_skeleton.clone())
                } else {
                    Some(host_sk.host_id.clone())
                }
            })
            .unwrap_or_else(|| "yangyang".to_string());
        let skel_dir = job.skeletons_dir.as_deref().or_else(|| {
            host_sk
                .mesh_dir
                .as_ref()
                .and_then(|md| md.parent().and_then(|p| p.parent()))
        });
        let host_profile = bake::load_host_by_id(&inferred_host_id, skel_dir)?;
        let partner_specs = build_partner_specs(&job.partners, true)?;
        let primary_slots: Vec<usize> = baked_meta.keys().copied().collect();
        group_bake::add_partners(
            &job.out_dir,
            &host_profile,
            &primary_slots,
            &partner_specs,
            job.spring,
            job.compact,
            &job.mod_name,
            job.spawn_enabled,
            job.hide_host,
        )?;
    } else if job.hide_host {
        let ini_path = job.out_dir.join("mod.ini");
        let ini = fs::read_to_string(&ini_path)?;
        bake::write_atomic(
            &ini_path,
            ini.replace("global $hide_host = 0", "global $hide_host = 1")
                .as_bytes(),
        )?;
    }

    println!(
        "baked stage ({} primary slot(s), {} partner(s)) to {} in {:.1} ms",
        baked_meta.len(),
        job.partners.len(),
        job.out_dir.display(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn cmd_write_spawn_config(args: &[String]) -> Result<()> {
    let cfg_path = parse_config_arg(args)?;
    let raw = fs::read_to_string(&cfg_path)?;
    let job: StageJobConfig = serde_json::from_str(&raw)?;
    let partner_specs = build_partner_specs(&job.partners, false)?;
    let out = group_bake::write_spawn_config(
        &job.out_dir,
        &job.mod_name,
        &partner_specs,
        job.spawn_enabled,
        job.default_spawn_sel,
        job.hide_host,
    )?;
    println!("wrote {}", out.display());
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        None | Some("--version") | Some("-V") | Some("info") => cmd_info(),
        Some("bake") => cmd_bake(&args[1..]),
        Some("import-motion") => cmd_import_motion(&args[1..]),
        Some("host-interaction") => cmd_host_interaction(&args[1..]),
        Some("bake-stage") => cmd_bake_stage(&args[1..]),
        Some("write-spawn-config") => cmd_write_spawn_config(&args[1..]),
        Some(other) => bail!(
            "unknown command '{other}'. Expected: info | bake | import-motion | host-interaction | bake-stage | write-spawn-config"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::vec3_norm;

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

    #[test]
    fn normalize_and_shortest_arc_180_flip() {
        assert_eq!(retarget::normalize_name("mixamorig:LeftForeArm"), "leftforearm");
        let a = [0.0, 0.0, 1.0];
        let b = [0.0, 0.0, -1.0];
        let r = retarget::shortest_arc_one(a, b);
        let mapped = math::mat3_mul_vec3(&r, a);
        assert!(vec3_norm(math::vec3_sub(mapped, b)) < 1e-9);
    }

    #[test]
    fn vmd_bezier_monotonic() {
        for i in 0..=10 {
            let u = i as f64 / 10.0;
            let lin = vmd::bezier(u, 20.0 / 127.0, 20.0 / 127.0, 107.0 / 127.0, 107.0 / 127.0);
            assert!((lin - u).abs() < 1e-4);
        }
        let ease_mid = vmd::bezier(0.5, 64.0 / 127.0, 0.0, 64.0 / 127.0, 1.0);
        assert!((ease_mid - 0.5).abs() < 0.01);
    }
}
