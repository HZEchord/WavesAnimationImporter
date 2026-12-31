#![cfg_attr(not(test), windows_subsystem = "windows")]

mod archive;
mod bake;
mod bgm;
mod deps;
mod diag;
mod embedded;
mod face_morph;
mod fbx;
mod fmodel_char;
mod gltf_anim;
mod group_bake;
mod gui;
mod interaction;
mod library;
mod live_bridge;
mod math;
mod mod_scan;
mod no_dither;
mod pair_align;
mod paired;
mod pak_reader;
mod physics;
mod preview;
mod retarget;
mod skeleton;
mod vmd;
mod wwmi_base;
mod wwmi_loader;
mod wwmi_mod_import;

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
    let lq = embedded::liquid_hlsl()?;
    let ui = embedded::ui_index_html()?;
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
        "embedded shaders:    BodyPoseOverride={} B, FaceMorphOverride={} B, LiquidOverride={} B, UI={} B",
        bp.len(),
        fm.len(),
        lq.len(),
        ui.len()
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
        "glb" | "gltf" => gltf_anim::load_gltf_motions(&in_path)?
            .into_iter()
            .next()
            .context("glTF / GLB 內沒有可用動畫")?
            .1,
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
        preserve_toe_bind: ext == "vmd",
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
            id: job.name.clone(),
            name: job.name.clone(),
            clips,
            right: job.right.unwrap_or(0.0),
            forward: job.forward.unwrap_or(default_f),
            up: job.up.unwrap_or(0.0),
            yaw: job.yaw.unwrap_or(default_y),
            mode,
            bone_offsets: None,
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

fn cmd_bc7prep_decode(args: &[String]) -> Result<()> {
    let mut in_path: Option<PathBuf> = None;
    let mut out_dds: Option<PathBuf> = None;
    let mut out_raw: Option<PathBuf> = None;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut oodle_flags = 0u32;
    let mut modes_csv = String::new();
    let mut srgb = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--in" => {
                i += 1;
                in_path = Some(PathBuf::from(args.get(i).context("--in requires a path")?));
            }
            "--out-dds" => {
                i += 1;
                out_dds = Some(PathBuf::from(args.get(i).context("--out-dds requires a path")?));
            }
            "--out-raw" => {
                i += 1;
                out_raw = Some(PathBuf::from(args.get(i).context("--out-raw requires a path")?));
            }
            "--width" => {
                i += 1;
                width = args.get(i).context("--width")?.parse()?;
            }
            "--height" => {
                i += 1;
                height = args.get(i).context("--height")?.parse()?;
            }
            "--oodle-flags" => {
                i += 1;
                let s = args.get(i).context("--oodle-flags")?;
                oodle_flags = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    u32::from_str_radix(hex, 16)?
                } else {
                    s.parse()?
                };
            }
            "--modes" => {
                i += 1;
                modes_csv = args.get(i).context("--modes")?.clone();
            }
            "--srgb" => srgb = true,
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let payload = fs::read(in_path.context("--in is required")?)?;
    let mut modes = [0usize; 10];
    if !modes_csv.is_empty() {
        let parts: Vec<usize> = modes_csv
            .split(',')
            .map(|p| p.trim().parse::<usize>())
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if parts.len() != 10 {
            bail!("--modes requires 10 comma-separated counts");
        }
        modes.copy_from_slice(&parts);
    } else if payload.len() >= 44 {
        // Optional headered test input: 10 u32 mode counts + u32 oodle_flags
        for m in 0..10 {
            modes[m] = u32::from_le_bytes(payload[m * 4..m * 4 + 4].try_into().unwrap()) as usize;
        }
        oodle_flags = u32::from_le_bytes(payload[40..44].try_into().unwrap());
        let decoded = pak_reader::bc7prep_decode(&modes, oodle_flags, &payload[44..])?;
        if let Some(p) = out_raw {
            bake::write_atomic(&p, &decoded)?;
        }
        if let Some(p) = out_dds {
            let fmt = if srgb {
                fmodel_char::DXGI_BC7_UNORM_SRGB
            } else {
                fmodel_char::DXGI_BC7_UNORM
            };
            fmodel_char::write_dds_block(&p, width, height, fmt, &decoded)?;
        }
        println!("decoded {} bytes", decoded.len());
        return Ok(());
    }
    let decoded = pak_reader::bc7prep_decode(&modes, oodle_flags, &payload)?;
    if let Some(p) = out_raw {
        bake::write_atomic(&p, &decoded)?;
    }
    if let Some(p) = out_dds {
        let fmt = if srgb {
            fmodel_char::DXGI_BC7_UNORM_SRGB
        } else {
            fmodel_char::DXGI_BC7_UNORM
        };
        fmodel_char::write_dds_block(&p, width, height, fmt, &decoded)?;
    }
    println!("decoded {} bytes", decoded.len());
    Ok(())
}

fn cmd_pak_discover(args: &[String]) -> Result<()> {
    let mut game_dir: Option<PathBuf> = None;
    let mut skel_dir: Option<PathBuf> = None;
    let mut tools_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--game-dir" => {
                i += 1;
                game_dir = Some(PathBuf::from(args.get(i).context("--game-dir")?));
            }
            "--skeleton-dir" => {
                i += 1;
                skel_dir = Some(PathBuf::from(args.get(i).context("--skeleton-dir")?));
            }
            "--tools-dir" => {
                i += 1;
                tools_dir = Some(PathBuf::from(args.get(i).context("--tools-dir")?));
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }
    let gdir = game_dir
        .or_else(|| deps::find_game(&[], None))
        .context("找不到《鳴潮》遊戲資料夾")?;
    let app_root = library::resolve_default_app_root();
    let sdir = skel_dir.unwrap_or_else(|| app_root.join("skeletons"));
    let tdir = tools_dir.or_else(|| Some(app_root.join("tools")));
    let list = pak_reader::discover_pak_characters(&gdir, &sdir, &[], tdir.as_deref(), &|_| {})?;
    println!("{}", serde_json::to_string_pretty(&list)?);
    Ok(())
}

fn cmd_pak_import(args: &[String]) -> Result<()> {
    let mut game_dir: Option<PathBuf> = None;
    let mut vfs: Option<String> = None;
    let mut char_id: Option<String> = None;
    let mut display_name: Option<String> = None;
    let mut skel_dir: Option<PathBuf> = None;
    let mut host = "rover_male".to_string();
    let mut tools_dir: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--game-dir" => {
                i += 1;
                game_dir = Some(PathBuf::from(args.get(i).context("--game-dir")?));
            }
            "--vfs" => {
                i += 1;
                vfs = Some(args.get(i).context("--vfs")?.clone());
            }
            "--id" => {
                i += 1;
                char_id = Some(args.get(i).context("--id")?.clone());
            }
            "--name" => {
                i += 1;
                display_name = Some(args.get(i).context("--name")?.clone());
            }
            "--skeleton-dir" => {
                i += 1;
                skel_dir = Some(PathBuf::from(args.get(i).context("--skeleton-dir")?));
            }
            "--host" => {
                i += 1;
                host = args.get(i).context("--host")?.clone();
            }
            "--tools-dir" => {
                i += 1;
                tools_dir = Some(PathBuf::from(args.get(i).context("--tools-dir")?));
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }
    let gdir = game_dir
        .or_else(|| deps::find_game(&[], None))
        .context("找不到《鳴潮》遊戲資料夾")?;
    let app_root = library::resolve_default_app_root();
    let sdir = skel_dir.unwrap_or_else(|| app_root.join("skeletons"));
    let tdir = tools_dir.unwrap_or_else(|| app_root.join("tools"));
    let mut store = pak_reader::KuroPakStore::new(
        &gdir,
        &sdir,
        Some(&tdir),
        None,
        true,
        pak_reader::CHARACTER_PREFIX,
        &|m| eprintln!("{m}"),
    )?;
    let vfs_s = vfs.context("--vfs is required")?;
    let cid = char_id.context("--id is required")?;
    let dname = display_name.unwrap_or_else(|| cid.clone());
    let summary = pak_reader::import_character_from_store(
        &mut store,
        &vfs_s,
        &cid,
        &dname,
        &sdir,
        &host,
        &|m| eprintln!("{m}"),
    )?;
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

fn cmd_import_wwmi_mod(args: &[String]) -> Result<()> {
    let mut source: Option<PathBuf> = None;
    let mut char_id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut base: Option<String> = None;
    let mut host: Option<String> = None;
    let mut skel_dir: Option<PathBuf> = None;
    let mut game_dir: Option<PathBuf> = None;
    let mut var_overrides: Option<HashMap<String, f64>> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--source" => {
                i += 1;
                source = Some(PathBuf::from(args.get(i).context("--source")?));
            }
            "--id" => {
                i += 1;
                char_id = Some(args.get(i).context("--id")?.clone());
            }
            "--name" => {
                i += 1;
                name = Some(args.get(i).context("--name")?.clone());
            }
            "--base" => {
                i += 1;
                base = Some(args.get(i).context("--base")?.clone());
            }
            "--host" => {
                i += 1;
                host = Some(args.get(i).context("--host")?.clone());
            }
            "--skeleton-dir" => {
                i += 1;
                skel_dir = Some(PathBuf::from(args.get(i).context("--skeleton-dir")?));
            }
            "--game-dir" => {
                i += 1;
                game_dir = Some(PathBuf::from(args.get(i).context("--game-dir")?));
            }
            "--vars" => {
                i += 1;
                var_overrides = Some(serde_json::from_str(args.get(i).context("--vars")?)?);
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let app_root = library::resolve_default_app_root();
    let sdir = skel_dir.unwrap_or_else(|| app_root.join("skeletons"));
    let pak = game_dir.map(|game_dir| wwmi_base::PakSource {
        game_dir,
        tools_dir: Some(app_root.join("tools")).filter(|d| d.is_dir()),
        user_keys: None,
    });
    let summary = wwmi_mod_import::import_wwmi_mod(
        &source.context("--source is required")?,
        base.as_deref(),
        &sdir,
        char_id.as_deref(),
        name.as_deref(),
        host.as_deref(),
        pak.as_ref(),
        var_overrides.as_ref(),
        &|m| eprintln!("{m}"),
    )?;
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

fn cmd_import_glb(args: &[String]) -> Result<()> {
    let mut glb: Option<PathBuf> = None;
    let mut char_id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut host = "rover_male".to_string();
    let mut skel_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--glb" => {
                i += 1;
                glb = Some(PathBuf::from(args.get(i).context("--glb")?));
            }
            "--id" => {
                i += 1;
                char_id = Some(args.get(i).context("--id")?.clone());
            }
            "--name" => {
                i += 1;
                name = Some(args.get(i).context("--name")?.clone());
            }
            "--host" => {
                i += 1;
                host = args.get(i).context("--host")?.clone();
            }
            "--skeleton-dir" => {
                i += 1;
                skel_dir = Some(PathBuf::from(args.get(i).context("--skeleton-dir")?));
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let app_root = library::resolve_default_app_root();
    let sdir = skel_dir.unwrap_or_else(|| app_root.join("skeletons"));
    let glb_p = glb.context("--glb is required")?;
    let cid = char_id.context("--id is required")?;
    let dname = name.unwrap_or_else(|| cid.clone());
    let summary = fmodel_char::import_fmodel_glb(&glb_p, &cid, &dname, &sdir, &host, &|m| {
        eprintln!("{m}")
    })?;
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

fn cmd_library_cmd(args: &[String]) -> Result<()> {
    let mut app_root: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut op: Option<String> = None;
    let mut json_args = serde_json::json!({});

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--app-root" => {
                i += 1;
                app_root = Some(PathBuf::from(args.get(i).context("--app-root")?));
            }
            "--data-dir" => {
                i += 1;
                data_dir = Some(PathBuf::from(args.get(i).context("--data-dir")?));
            }
            "--op" => {
                i += 1;
                op = Some(args.get(i).context("--op")?.clone());
            }
            "--args" => {
                i += 1;
                json_args = serde_json::from_str(args.get(i).context("--args")?)?;
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    let mut lib = library::Library::open(app_root.as_deref(), data_dir.as_deref())?;
    let op_name = op.context("--op is required")?;
    let str_arg = |k: &str| json_args.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());

    let res: serde_json::Value = match op_name.as_str() {
        "state" => {
            let motions: Vec<String> = lib
                .available_motions()
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            serde_json::json!({
                "settings": lib.settings,
                "index": lib.index,
                "pairs": lib.pairs,
                "characters": lib.characters,
                "motions": motions,
            })
        }
        "characters" => serde_json::json!(lib.characters),
        "parts" => {
            let cid = str_arg("char_id").context("char_id required")?;
            serde_json::json!(lib.parts_of(&cid)?)
        }
        "set-part-kinds" => {
            let cid = str_arg("char_id").context("char_id required")?;
            let kinds: BTreeMap<usize, String> = serde_json::from_value(
                json_args.get("kinds").cloned().unwrap_or(serde_json::json!({})),
            )?;
            lib.set_part_kinds(&cid, &kinds)?;
            serde_json::json!({"ok": true})
        }
        "set-character-host" => {
            let cid = str_arg("char_id").context("char_id required")?;
            let hid = str_arg("host_id").context("host_id required")?;
            serde_json::json!(lib.set_character_host(&cid, &hid)?)
        }
        "import-motion" => {
            let src = PathBuf::from(str_arg("source").context("source required")?);
            let targets: Vec<String> = serde_json::from_value(
                json_args
                    .get("targets")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([lib.settings.character.clone()])),
            )?;
            let name = str_arg("name");
            let loop_anim = json_args.get("loop").and_then(|v| v.as_bool()).unwrap_or(true);
            let in_place = json_args
                .get("in_place")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let fixed_scale = json_args.get("fixed_scale").and_then(|v| v.as_f64());
            let preserve_origin = json_args
                .get("preserve_origin")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let scale_ref = str_arg("scale_reference_character");
            let slot = json_args.get("slot").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let overrides: Option<HashMap<String, String>> = json_args
                .get("overrides")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let added = lib.import_motion_multi(
                &src,
                &targets,
                name.as_deref(),
                loop_anim,
                in_place,
                overrides.as_ref(),
                fixed_scale,
                preserve_origin,
                scale_ref.as_deref(),
                slot,
            )?;
            serde_json::json!(added)
        }
        "import-wwmi-mod" => {
            let src = PathBuf::from(str_arg("source").context("source required")?);
            let vars: Option<HashMap<String, f64>> = json_args
                .get("vars")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .filter(|m: &HashMap<String, f64>| !m.is_empty());
            let s = lib.import_wwmi_mod_character_with_vars(
                &src,
                str_arg("base").as_deref(),
                str_arg("char_id").as_deref(),
                str_arg("name").as_deref(),
                str_arg("host").as_deref(),
                vars.as_ref(),
                &|m| eprintln!("{m}"),
            )?;
            serde_json::json!(s)
        }
        "wwmi-char-toggles" => {
            let cid = str_arg("char_id").context("char_id required")?;
            lib.list_wwmi_char_toggles(&cid)?
        }
        "apply-wwmi-char-toggles" => {
            let cid = str_arg("char_id").context("char_id required")?;
            let vars: Option<HashMap<String, f64>> = json_args
                .get("vars")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .filter(|m: &HashMap<String, f64>| !m.is_empty());
            let s = lib.apply_wwmi_char_toggles(&cid, vars.as_ref(), &|m| eprintln!("{m}"))?;
            serde_json::json!(s)
        }
        "guess-base-char" => {
            let mut src = PathBuf::from(str_arg("source").context("source required")?);
            let mut _unpacked = None;
            if archive::is_archive(&src) {
                let (root, guard) = wwmi_mod_import::open_mod(&src)?;
                src = root;
                _unpacked = Some(guard);
            }
            let guess = wwmi_mod_import::guess_base_character(&src, &lib.characters);
            let found = wwmi_mod_import::mod_options(&src).unwrap_or_default();
            serde_json::json!({
                "base_character": guess,
                "toggles": found.options,
                "unusable": found.unusable,
                "nude_preset": found.nude_preset,
            })
        }
        "import-glb" => {
            let glb = PathBuf::from(str_arg("glb").context("glb required")?);
            let cid = str_arg("char_id").context("char_id required")?;
            let name = str_arg("name").unwrap_or_else(|| cid.clone());
            let host = str_arg("host").unwrap_or_else(|| "rover_male".to_string());
            serde_json::json!(lib.import_fmodel_character(&glb, &cid, &name, &host, &|m| {
                eprintln!("{m}")
            })?)
        }
        "pak-discover" => serde_json::json!(lib.pak_job()?.discover(&|_| {})?),
        "rename-clip" => {
            let new_name = lib.rename_clip(
                &str_arg("clip_id").context("clip_id required")?,
                &str_arg("name").context("name required")?,
            )?;
            serde_json::json!({"name": new_name})
        }
        "set-loop" => {
            let l = json_args.get("loop").and_then(|v| v.as_bool()).unwrap_or(true);
            lib.set_loop(&str_arg("clip_id").context("clip_id required")?, l)?;
            serde_json::json!({"ok": true})
        }
        "export-clip" => {
            let cid = str_arg("clip_id").context("clip_id required")?;
            let path = PathBuf::from(str_arg("path").context("path required")?);
            lib.export_clip(&cid, &path)?;
            serde_json::json!({"ok": true})
        }
        "delete-clip" => {
            lib.delete_clip(&str_arg("clip_id").context("clip_id required")?)?;
            serde_json::json!({"ok": true})
        }
        "set-trim" => {
            let s = json_args.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let e = json_args.get("end").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let (rs, re) = lib.set_trim(&str_arg("clip_id").context("clip_id required")?, s, e)?;
            serde_json::json!({"start": rs, "end": re})
        }
        "set-slot" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let slot = json_args.get("slot").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            lib.set_slot(&cid, slot, str_arg("clip_id").as_deref())?;
            serde_json::json!({"ok": true})
        }
        "set-partners" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let entries: Vec<library::PartnerConfigEntry> = serde_json::from_value(
                json_args.get("partners").cloned().unwrap_or(serde_json::json!([])),
            )?;
            lib.set_partners(&cid, entries)?;
            serde_json::json!({"ok": true})
        }
        "set-host-native-pose" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let val = json_args.get("value").and_then(|v| v.as_bool()).unwrap_or(false);
            lib.set_host_native_pose(&cid, val)?;
            serde_json::json!({"ok": true})
        }
        "set-host-pose-action" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let act = str_arg("action").unwrap_or_default();
            lib.set_host_pose_action(&cid, &act)?;
            serde_json::json!({"ok": true})
        }
        "set-settings" => {
            let mut cur = serde_json::to_value(&lib.settings)?;
            if let (Some(dst), Some(src)) = (cur.as_object_mut(), json_args.as_object()) {
                for (k, v) in src {
                    dst.insert(k.clone(), v.clone());
                }
            }
            lib.settings = serde_json::from_value(cur)?;
            lib.save()?;
            serde_json::json!({"ok": true})
        }
        "set-bgm" => {
            lib.set_bgm_for_source(
                &str_arg("source").context("source required")?,
                str_arg("path").as_deref(),
            )?;
            serde_json::json!({"ok": true})
        }
        "bgm-for-slot" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let slot = json_args.get("slot").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let (p, lp) = lib.bgm_for_slot(&cid, slot);
            serde_json::json!({"path": p, "loop": lp})
        }
        "save-pair" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let name = str_arg("name").context("name required")?;
            serde_json::json!(lib.save_stage_pair(&name, &cid)?)
        }
        "delete-pair" => {
            lib.delete_stage_pair(&str_arg("pair_id").context("pair_id required")?)?;
            serde_json::json!({"ok": true})
        }
        "apply-pair" => {
            serde_json::json!(lib.apply_saved_pair_to_settings(
                &str_arg("pair_id").context("pair_id required")?
            )?)
        }
        "export-pairs-zip" => {
            let ids: Vec<String> = serde_json::from_value(
                json_args.get("pair_ids").cloned().unwrap_or(serde_json::json!([])),
            )?;
            let zp = PathBuf::from(str_arg("path").context("path required")?);
            let count = lib.export_pairs_zip(&ids, &zp)?;
            serde_json::json!({"exported": count})
        }
        "import-pairs-zip" => {
            let zp = PathBuf::from(str_arg("path").context("path required")?);
            let (pairs_n, clips_n) = lib.import_pairs_zip(&zp)?;
            serde_json::json!({"imported_pairs": pairs_n, "imported_clips": clips_n})
        }
        "apply-clip" => {
            let clip_id = str_arg("clip_id").context("clip_id required")?;
            let (sum, deployed) = lib.apply(&clip_id)?;
            serde_json::json!({
                "deployed": deployed.to_string_lossy(),
                "frames": sum.frames,
                "fps": sum.fps,
                "sections": sum.sections,
                "bytes": sum.bytes,
                "conflicts": sum.conflicts,
            })
        }
        "apply" => {
            let (sum, deployed) = if let Some(clip_id) = str_arg("clip_id") {
                lib.apply(&clip_id)?
            } else {
                let cid = str_arg("char_id");
                lib.apply_character(cid.as_deref())?
            };
            serde_json::json!({
                "deployed": deployed.to_string_lossy(),
                "frames": sum.frames,
                "fps": sum.fps,
                "sections": sum.sections,
                "bytes": sum.bytes,
                "conflicts": sum.conflicts,
            })
        }
        "pair-align" => serde_json::json!(lib
            .pair_placement(
                &str_arg("host_id").context("host_id required")?,
                &str_arg("host_motion").context("host_motion required")?,
                &str_arg("partner_id").context("partner_id required")?,
                &str_arg("partner_motion").context("partner_motion required")?,
                json_args.get("in_place").and_then(|v| v.as_bool()).unwrap_or(false),
            )?
            .map(|p| serde_json::json!({ "right": p.right, "forward": p.forward }))),
        "auto-align-pose" => {
            let in_place = json_args.get("in_place").and_then(|v| v.as_bool()).unwrap_or(false);
            let cur_yaw = json_args.get("yaw").and_then(|v| v.as_f64()).unwrap_or(180.0);
            let target = str_arg("target").unwrap_or_else(|| "auto".to_string());
            lib.auto_align_pose_target(
                &str_arg("host_id").context("host_id required")?,
                &str_arg("host_motion").context("host_motion required")?,
                &str_arg("partner_id").context("partner_id required")?,
                &str_arg("partner_motion").context("partner_motion required")?,
                &target,
                cur_yaw,
                in_place,
            )?
        }
        "update-spawn-config" => {
            let (p, _) = lib.update_spawn_config_live(str_arg("char_id").as_deref())?;
            serde_json::json!({"path": p.to_string_lossy()})
        }
        "remove-from-game" => {
            let n = lib.remove_from_game(str_arg("char_id").as_deref())?;
            serde_json::json!({"removed": n})
        }
        "wwmi-status" => {
            let mods = str_arg("mods_dir").unwrap_or_else(|| lib.settings.wwmi_mods_dir.clone());
            let root = str_arg("xxmi_root").unwrap_or_else(|| lib.settings.xxmi_root.clone());
            serde_json::json!(wwmi_loader::inspect_wwmi_status(&mods, &root))
        }
        "find-game" => {
            let p = lib.resolved_game_dir();
            serde_json::json!({"game_dir": p.map(|x| x.to_string_lossy().into_owned())})
        }
        "reuse-clip" => {
            let src_clip = str_arg("clip_id").context("clip_id required")?;
            let target_cid = str_arg("target_char_id").unwrap_or_else(|| lib.settings.character.clone());
            let in_place = json_args.get("in_place").and_then(|v| v.as_bool());
            serde_json::json!(lib.reuse_clip_for_character(&src_clip, &target_cid, in_place)?)
        }
        "keys-status" => lib.keys_status(),
        "import-keys" => {
            let raw = if let Some(p) = str_arg("path") {
                fs::read_to_string(&p).with_context(|| format!("無法讀取金鑰檔：{p}"))?
            } else {
                str_arg("text").context("path or text required")?
            };
            let dest = lib.user_keys_path();
            deps::import_custom_wuwa_keys(&dest, &raw)?
        }
        "export-diag" => {
            let p = str_arg("path").context("path required")?;
            let note = diag::ReportNote {
                symptoms: serde_json::from_value(
                    json_args.get("symptoms").cloned().unwrap_or(serde_json::json!([])),
                )?,
                text: str_arg("note").unwrap_or_default(),
            };
            let saved = diag::export_diagnostic_report(&lib, &PathBuf::from(&p), &note)?;
            serde_json::json!({"path": saved.to_string_lossy()})
        }
        "set-bone-rot-offset" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            let bone = str_arg("bone").context("bone required")?;
            let rot: [f64; 3] = [
                json_args.get("rx").and_then(|v| v.as_f64()).unwrap_or(0.0),
                json_args.get("ry").and_then(|v| v.as_f64()).unwrap_or(0.0),
                json_args.get("rz").and_then(|v| v.as_f64()).unwrap_or(0.0),
            ];
            lib.set_bone_rot_offset(&cid, &bone, rot)?;
            serde_json::json!({"ok": true})
        }
        "reset-bone-rot-offsets" => {
            let cid = str_arg("char_id").unwrap_or_default();
            lib.reset_bone_rot_offsets(&cid)?;
            serde_json::json!({"ok": true})
        }
        "scan-expressions" => {
            let cid = str_arg("char_id").unwrap_or_else(|| lib.settings.character.clone());
            lib.scan_character_expressions(&cid)?
        }
        "import-host-mod" => {
            let src = PathBuf::from(str_arg("source").context("source required")?);
            let hid = str_arg("host_id");
            let nm = str_arg("name");
            lib.import_wwmi_host(&src, hid.as_deref(), nm.as_deref())?
        }
        "open-sounds-dir" => {
            let dir = interaction::ensure_sounds_folders(&lib.data_dir)?;
            serde_json::json!({"sounds_dir": dir.to_string_lossy()})
        }
        other => bail!("unknown library-cmd op: {other}"),
    };
    println!("{}", serde_json::to_string_pretty(&res)?);
    Ok(())
}

#[cfg(target_os = "windows")]
fn attach_parent_console_if_cli() {
    extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let err = GetStdHandle(STD_ERROR_HANDLE);
        if (out == 0 || out == -1) && (err == 0 || err == -1) {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn attach_parent_console_if_cli() {}

fn cmd_preview_json(args: &[String]) -> Result<()> {
    let mut app_root: Option<PathBuf> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut req_json: Option<String> = None;
    let mut char_id: Option<String> = None;
    let mut motion_token = "builtin:idle".to_string();
    let mut stage = false;
    let mut hide_host = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--app-root" => {
                i += 1;
                app_root = Some(PathBuf::from(args.get(i).context("--app-root requires path")?));
            }
            "--data-dir" => {
                i += 1;
                data_dir = Some(PathBuf::from(args.get(i).context("--data-dir requires path")?));
            }
            "--json" | "--args" => {
                i += 1;
                req_json = Some(args.get(i).context("--json requires string")?.clone());
            }
            "--char" => {
                i += 1;
                char_id = Some(args.get(i).context("--char requires id")?.clone());
            }
            "--motion" => {
                i += 1;
                motion_token = args.get(i).context("--motion requires token")?.clone();
            }
            "--stage" => stage = true,
            "--hide-host" => hide_host = true,
            other => bail!("unknown flag for preview-json: {other}"),
        }
        i += 1;
    }

    let mut lib = library::Library::open(app_root.as_deref(), data_dir.as_deref())?;
    let req: preview::PreviewRequest = if let Some(raw) = req_json {
        serde_json::from_str(&raw)?
    } else {
        preview::PreviewRequest {
            stage,
            char_id: char_id.unwrap_or_else(|| lib.settings.character.clone()),
            clip_id: String::new(),
            motion_token,
            hide_host,
            partners: Vec::new(),
            bone_offsets: std::collections::BTreeMap::new(),
            attach_mode: String::new(),
            attach_offset: [0.0, 0.0, 0.0],
        }
    };
    let payload = preview::build_preview_payload(&mut lib, &req)?;
    println!("{}", serde_json::to_string(&payload)?);
    Ok(())
}

fn run_app(args: &[String]) -> Result<()> {
    match args.first().map(|s| s.as_str()) {
        None => gui::run_gui(&[]),
        Some("gui") | Some("--gui") => gui::run_gui(&args[1..]),
        Some("--version") | Some("-V") | Some("info") => cmd_info(),
        Some("bake") => cmd_bake(&args[1..]),
        Some("import-motion") => cmd_import_motion(&args[1..]),
        Some("host-interaction") => cmd_host_interaction(&args[1..]),
        Some("bake-stage") => cmd_bake_stage(&args[1..]),
        Some("write-spawn-config") => cmd_write_spawn_config(&args[1..]),
        Some("bc7prep-decode") => cmd_bc7prep_decode(&args[1..]),
        Some("pak-discover") => cmd_pak_discover(&args[1..]),
        Some("pak-import") => cmd_pak_import(&args[1..]),
        Some("import-wwmi-mod") => cmd_import_wwmi_mod(&args[1..]),
        Some("import-glb") => cmd_import_glb(&args[1..]),
        Some("library-cmd") => cmd_library_cmd(&args[1..]),
        Some("preview-json") => cmd_preview_json(&args[1..]),
        Some("gui-smoke") => {
            let with_win = args[1..].iter().any(|a| a == "--window");
            println!("{}", serde_json::to_string_pretty(&gui::run_gui_smoke(with_win)?)?);
            Ok(())
        }
        Some(other) => bail!(
            "unknown command '{other}'. Expected: gui | info | bake | import-motion | host-interaction | bake-stage | write-spawn-config | bc7prep-decode | pak-discover | pak-import | import-wwmi-mod | import-glb | library-cmd | preview-json | gui-smoke"
        ),
    }
}

#[cfg(target_os = "windows")]
fn wait_for_parent_exit_if_requested(args: &[String]) {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--wait-pid" {
            if let Ok(pid) = args[i + 1].parse::<u32>() {
                #[link(name = "kernel32")]
                extern "system" {
                    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
                    fn WaitForSingleObject(handle: *mut std::ffi::c_void, ms: u32) -> u32;
                    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
                }
                const SYNCHRONIZE: u32 = 0x0010_0000;
                unsafe {
                    let h = OpenProcess(SYNCHRONIZE, 0, pid);
                    if !h.is_null() {
                        let _ = WaitForSingleObject(h, 6000);
                        let _ = CloseHandle(h);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            break;
        }
        i += 1;
    }
}

#[cfg(not(target_os = "windows"))]
fn wait_for_parent_exit_if_requested(_args: &[String]) {}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    wait_for_parent_exit_if_requested(&args);
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("exe.old");
        if old.is_file() {
            let _ = fs::remove_file(old);
        }
    }
    let mode = args.first().map(|s| s.as_str()).unwrap_or("gui");
    let is_gui = args.is_empty() || matches!(mode, "gui" | "--gui");
    if !is_gui {
        attach_parent_console_if_cli();
    }
    diag::init_startup(mode);
    match run_app(&args) {
        Ok(()) => Ok(()),
        Err(e) => {
            let msg = format!("{e:#}");
            diag::error("MAIN", &msg);
            if is_gui {
                diag::show_fatal_gui_error(&msg);
                std::process::exit(1);
            }
            Err(e)
        }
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

    #[cfg(target_os = "windows")]
    #[test]
    fn all_embedded_hlsl_compile_with_d3dcompiler() {
        use std::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn LoadLibraryA(lp_lib: *const u8) -> *mut c_void;
            fn GetProcAddress(hmod: *mut c_void, name: *const u8) -> *const c_void;
        }
        type D3DCompileFn = unsafe extern "system" fn(
            *const u8,
            usize,
            *const u8,
            *const c_void,
            *const c_void,
            *const u8,
            *const u8,
            u32,
            u32,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> i32;
        let hmod = unsafe { LoadLibraryA(b"d3dcompiler_47.dll\0".as_ptr()) };
        if hmod.is_null() {
            return;
        }
        let fp = unsafe { GetProcAddress(hmod, b"D3DCompile\0".as_ptr()) };
        if fp.is_null() {
            return;
        }
        let d3d_compile: D3DCompileFn = unsafe { std::mem::transmute(fp) };
        for (name, src) in [
            ("BodyPoseOverride.hlsl\0", embedded::body_pose_hlsl().unwrap()),
            ("FaceMorphOverride.hlsl\0", embedded::face_morph_hlsl().unwrap()),
            ("LiquidOverride.hlsl\0", embedded::liquid_hlsl().unwrap()),
        ] {
            let mut code: *mut c_void = std::ptr::null_mut();
            let mut err: *mut c_void = std::ptr::null_mut();
            let hr = unsafe {
                d3d_compile(
                    src.as_ptr(),
                    src.len(),
                    name.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    b"main\0".as_ptr(),
                    b"cs_5_0\0".as_ptr(),
                    0,
                    0,
                    &mut code,
                    &mut err,
                )
            };
            assert_eq!(hr, 0, "HLSL {name} failed D3DCompile hr={hr:#x}");
        }
        let glass = embedded::wai_glass_hlsl().unwrap();
        let mut code: *mut c_void = std::ptr::null_mut();
        let mut err: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            d3d_compile(
                glass.as_ptr(),
                glass.len(),
                b"WaiGlass.hlsl\0".as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                b"main\0".as_ptr(),
                b"ps_5_0\0".as_ptr(),
                0,
                0,
                &mut code,
                &mut err,
            )
        };
        assert_eq!(hr, 0, "HLSL WaiGlass.hlsl failed D3DCompile hr={hr:#x}");
    }
}
