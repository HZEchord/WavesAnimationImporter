use crate::group_bake::{placement_matrix, PartnerMode};
use crate::interaction::attachment_marker_for_preview;
use crate::library::{Library, PartnerConfigEntry};
use crate::math::{mat4_trans, Mat4};
use crate::paired::{find_preset, generate_host_interaction_clip, Placement};
use crate::physics::{self, spring_kind};
use crate::skeleton::{Clip, Skeleton, DRIVEN_PREFIX};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

const MAX_PREVIEW_FRAMES: usize = 360;
const MAX_SILHOUETTE_POINTS: usize = 900;

fn mat4_transform_point(m: &Mat4, p: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn bone_groups(sk: &Skeleton) -> Vec<(usize, usize, &'static str)> {
    let mut lines = Vec::new();
    for (i, &parent) in sk.parents.iter().enumerate() {
        if parent < 0 {
            continue;
        }
        let p = parent as usize;
        if sk.parents[p] < 0 {
            continue;
        }
        let name = &sk.names[i];
        if name.starts_with(DRIVEN_PREFIX) {
            if name.contains("Twist") || name.contains("Footsteps") || name.contains("Prop") {
                continue;
            }
            lines.push((p, i, "body"));
        } else if let Some(kind) = spring_kind(name) {
            lines.push((p, i, kind));
        }
    }
    lines
}

pub fn sample_mesh_silhouette(
    sk: &Skeleton,
    max_points: usize,
) -> Option<(Vec<[f32; 3]>, Vec<u16>)> {
    if !sk.custom_mesh {
        return None;
    }
    let mesh_dir = sk.mesh_dir.as_ref()?;
    let pos_path = mesh_dir.join("Position.buf");
    let b8_path = mesh_dir.join("Blend8.buf");
    let idx_path = mesh_dir.join("Index.buf");
    if !(pos_path.is_file() && b8_path.is_file() && idx_path.is_file()) {
        return None;
    }
    let pos_raw = fs::read(&pos_path).ok()?;
    let b8_raw = fs::read(&b8_path).ok()?;
    let idx_raw = fs::read(&idx_path).ok()?;
    let total_v = pos_raw.len() / 12;
    if total_v == 0 || b8_raw.len() != total_v * 8 {
        return None;
    }

    let mut vert_bone = vec![-1i32; total_v];
    for sec in &sk.sections {
        let fi = sec.first_index;
        let ic = sec.index_count;
        if ic == 0 || (fi + ic) * 4 > idx_raw.len() {
            continue;
        }
        for k in 0..ic {
            let off = (fi + k) * 4;
            let v = u32::from_le_bytes(idx_raw[off..off + 4].try_into().unwrap()) as usize;
            if v >= total_v || vert_bone[v] >= 0 {
                continue;
            }
            let boff = v * 8;
            let mut best_slot = 0usize;
            let mut best_w = b8_raw[boff + 4];
            for s in 1..4 {
                if b8_raw[boff + 4 + s] > best_w {
                    best_w = b8_raw[boff + 4 + s];
                    best_slot = s;
                }
            }
            let loc_j = b8_raw[boff + best_slot] as usize;
            if let Some(&sk_idx) = sec.local_to_skeleton.get(&loc_j.to_string()) {
                if sk_idx < sk.names.len() {
                    vert_bone[v] = sk_idx as i32;
                }
            }
        }
    }

    let valid: Vec<usize> = vert_bone
        .iter()
        .enumerate()
        .filter_map(|(v, &b)| (b >= 0).then_some(v))
        .collect();
    if valid.is_empty() {
        return None;
    }
    let stride = (valid.len() / max_points.max(1)).max(1);
    let mut pts = Vec::with_capacity(max_points.min(valid.len()));
    let mut bones = Vec::with_capacity(max_points.min(valid.len()));
    for &v in valid.iter().step_by(stride).take(max_points) {
        let po = v * 12;
        pts.push([
            f32::from_le_bytes(pos_raw[po..po + 4].try_into().unwrap()),
            f32::from_le_bytes(pos_raw[po + 4..po + 8].try_into().unwrap()),
            f32::from_le_bytes(pos_raw[po + 8..po + 12].try_into().unwrap()),
        ]);
        bones.push(vert_bone[v] as u16);
    }
    Some((pts, bones))
}

#[derive(Debug, Clone, Deserialize)]
pub struct DraftPartnerReq {
    pub character: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub right: f64,
    #[serde(default)]
    pub forward: f64,
    #[serde(default)]
    pub up: f64,
    #[serde(default)]
    pub yaw: f64,
    #[serde(default)]
    pub alternate: bool,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub motion_token: String,
    #[serde(default)]
    pub in_place: Option<bool>,
    #[serde(default)]
    pub r#loop: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewRequest {
    #[serde(default)]
    pub stage: bool,
    #[serde(default)]
    pub char_id: String,
    #[serde(default)]
    pub clip_id: String,
    #[serde(default)]
    pub motion_token: String,
    #[serde(default)]
    pub hide_host: bool,
    #[serde(default)]
    pub partners: Vec<DraftPartnerReq>,
    #[serde(default)]
    pub attach_mode: String,
    #[serde(default)]
    pub attach_offset: [f64; 3],
    #[serde(default)]
    pub bone_offsets: BTreeMap<String, BTreeMap<String, [f64; 3]>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewActorPayload {
    pub char_id: String,
    pub is_partner: bool,
    pub name: String,
    pub palette_index: usize,
    pub ghost: bool,
    pub bone_count: usize,
    pub bone_names: Vec<String>,
    pub adjustable_bones: Vec<String>,
    /// Pitch, yaw and roll axes in the preview's space.
    pub axes: [[f64; 3]; 3],
    pub frames: usize,
    pub orig_frames: usize,
    pub fps: f64,
    pub loop_anim: bool,
    pub pelvis: usize,
    pub head: usize,
    pub hands: Vec<usize>,
    pub key_joints: Vec<usize>,
    pub lines: Vec<(usize, usize, &'static str)>,
    pub joints_b64: String,
    pub silhouette_count: usize,
    pub silhouette_b64: String,
    pub placement: [f64; 4],
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewPayload {
    pub title: String,
    pub actors: Vec<PreviewActorPayload>,
    pub attach_markers: Vec<[f32; 3]>,
}

fn downsample_step(frame_count: usize) -> usize {
    if frame_count <= MAX_PREVIEW_FRAMES {
        1
    } else {
        (frame_count + MAX_PREVIEW_FRAMES - 1) / MAX_PREVIEW_FRAMES
    }
}

fn resolve_token_to_clip(
    lib: &mut Library,
    char_id: &str,
    sk: &Skeleton,
    token: &str,
    in_place: bool,
    loop_anim: bool,
    paired_1to1: bool,
    scale_ref: &str,
) -> Result<Clip> {
    if token.is_empty() || token == "native" || token == "builtin:idle" || token == "__builtin_idle__"
    {
        return lib.ensure_builtin_idle_clip(char_id, sk);
    }
    if let Some(cid) = token.strip_prefix("clip:") {
        return lib.clip_for_bake(cid, sk);
    }
    if let Some(src_cid) = token.strip_prefix("reuse:") {
        let reused = lib.reuse_clip_for_character(src_cid, char_id, Some(in_place))?;
        return lib.clip_for_bake(&reused.id, sk);
    }
    if let Some(path_str) = token.strip_prefix("file:") {
        let path = PathBuf::from(path_str);
        if !path.is_file() {
            bail!("找不到動作檔：{path_str}");
        }
        let entries = lib.import_motion_multi(
            &path,
            &[char_id.to_string()],
            None,
            loop_anim,
            in_place,
            None,
            None,
            paired_1to1,
            paired_1to1.then_some(scale_ref),
            0,
        )?;
        let e = entries.into_iter().next().unwrap();
        return lib.clip_for_bake(&e.id, sk);
    }
    if lib.get_entry(token).is_ok() {
        return lib.clip_for_bake(token, sk);
    }
    lib.ensure_builtin_idle_clip(char_id, sk)
}

fn build_actor(
    char_id: &str,
    is_partner: bool,
    name: &str,
    sk: &Skeleton,
    clip: &Clip,
    bone_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    spring: bool,
    place: [f64; 4],
    palette_index: usize,
    ghost: bool,
) -> PreviewActorPayload {
    let orig_frames = clip.frame_count.max(1);
    let step = downsample_step(orig_frames);
    let local = sk.locals_from_clip_with_offsets(clip, bone_offsets);
    let mut world_frames = sk.fk(&local);
    if spring {
        physics::simulate_springs(sk, &mut world_frames, clip.fps, clip.loop_anim, true);
    }

    let pmat = placement_matrix(place[0], place[1], place[2], place[3]);
    let bone_count = sk.names.len();
    let sample_indices: Vec<usize> = (0..orig_frames).step_by(step).collect();
    let p_frames = sample_indices.len();

    let mut joints_raw = Vec::with_capacity(p_frames * bone_count * 3 * 4);
    for &f in &sample_indices {
        for b in 0..bone_count {
            let pt_local = mat4_trans(&world_frames[f][b]);
            let pt_w = mat4_transform_point(&pmat, pt_local);
            joints_raw.extend_from_slice(&(pt_w[0] as f32).to_le_bytes());
            joints_raw.extend_from_slice(&(pt_w[1] as f32).to_le_bytes());
            joints_raw.extend_from_slice(&(pt_w[2] as f32).to_le_bytes());
        }
    }

    let sil = sample_mesh_silhouette(sk, MAX_SILHOUETTE_POINTS);
    let (silhouette_count, silhouette_b64) = if let Some((ref pts, ref pbones)) = sil {
        let k_cnt = pts.len();
        let mut sraw = Vec::with_capacity(p_frames * k_cnt * 3 * 4);
        for &f in &sample_indices {
            for idx in 0..k_cnt {
                let bi = pbones[idx] as usize;
                let bp = [pts[idx][0] as f64, pts[idx][1] as f64, pts[idx][2] as f64];
                let skin_m = crate::math::mat4_mul(&world_frames[f][bi], &sk.inv_bind[bi]);
                let local_p = mat4_transform_point(&skin_m, bp);
                let wp = mat4_transform_point(&pmat, local_p);
                sraw.extend_from_slice(&(wp[0] as f32).to_le_bytes());
                sraw.extend_from_slice(&(wp[1] as f32).to_le_bytes());
                sraw.extend_from_slice(&(wp[2] as f32).to_le_bytes());
            }
        }
        (k_cnt, encode_base64(&sraw))
    } else {
        (0, String::new())
    };

    let pelvis = sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let head = sk.index.get("Bip001Head").copied().unwrap_or(pelvis);
    let hands: Vec<usize> = ["Bip001LHand", "Bip001RHand"]
        .iter()
        .filter_map(|n| sk.index.get(*n).copied())
        .collect();
    let key_joints: Vec<usize> = [
        "Bip001Head",
        "Bip001LHand",
        "Bip001RHand",
        "Bip001LFoot",
        "Bip001RFoot",
    ]
    .iter()
    .filter_map(|n| sk.index.get(*n).copied())
    .collect();

    let adjustable_bones: Vec<String> = sk
        .names
        .iter()
        .filter(|n| {
            n.starts_with(DRIVEN_PREFIX)
                && !n.contains("Twist")
                && !n.contains("Footsteps")
                && !n.contains("Prop")
        })
        .cloned()
        .collect();
    let placed = crate::math::mat3_mul(&crate::math::mat4_rot(&pmat), &sk.body_axes());
    let axes = [0, 1, 2].map(|c| crate::retarget::mat3_col(&placed, c));

    PreviewActorPayload {
        char_id: char_id.to_string(),
        is_partner,
        name: name.to_string(),
        palette_index,
        ghost,
        bone_count,
        bone_names: sk.names.clone(),
        adjustable_bones,
        axes,
        frames: p_frames,
        orig_frames,
        fps: clip.fps / (step as f64),
        loop_anim: clip.loop_anim,
        pelvis,
        head,
        hands,
        key_joints,
        lines: bone_groups(sk),
        joints_b64: encode_base64(&joints_raw),
        silhouette_count,
        silhouette_b64,
        placement: place,
    }
}

fn resolved_offsets_for(
    lib: &Library,
    req: &PreviewRequest,
    cid: &str,
) -> Option<BTreeMap<String, [f64; 3]>> {
    if let Some(m) = req.bone_offsets.get(cid) {
        if !m.is_empty() {
            return Some(m.clone());
        }
    }
    lib.settings
        .bone_rot_offsets
        .get(cid)
        .filter(|m| !m.is_empty())
        .cloned()
}

pub fn build_preview_payload(lib: &mut Library, req: &PreviewRequest) -> Result<PreviewPayload> {
    let spring = lib.springs_enabled();
    if !req.stage {
        let cid = if !req.clip_id.is_empty() {
            lib.get_entry(&req.clip_id)?.character.clone()
        } else if !req.char_id.is_empty() {
            req.char_id.clone()
        } else {
            lib.settings.character.clone()
        };
        let sk = lib.skeleton_of(&cid)?;
        let clip = if !req.clip_id.is_empty() {
            lib.clip_for_bake(&req.clip_id, &sk)?
        } else {
            resolve_token_to_clip(lib, &cid, &sk, &req.motion_token, true, true, false, "")?
        };
        let cname = lib
            .character_by_id(&cid)
            .map(|c| c.name.as_str())
            .unwrap_or(&cid);
        let title = format!("動作預覽 — {cname}：{}", clip.name);
        let offs = resolved_offsets_for(lib, req, &cid);
        let actor = build_actor(
            &cid,
            false,
            cname,
            &sk,
            &clip,
            offs.as_ref(),
            spring,
            [0.0, 0.0, 0.0, 0.0],
            0,
            false,
        );
        return Ok(PreviewPayload {
            title,
            actors: vec![actor],
            attach_markers: Vec::new(),
        });
    }

    let host_id = if req.char_id.is_empty() {
        lib.settings.character.clone()
    } else {
        req.char_id.clone()
    };
    let host_sk = lib.skeleton_of(&host_id)?;
    let host_name = lib
        .character_by_id(&host_id)
        .map(|c| c.name.clone())
        .unwrap_or_else(|| host_id.clone());

    let partners_src: Vec<DraftPartnerReq> = if !req.partners.is_empty() {
        req.partners.clone()
    } else {
        lib.partners_of(&host_id)
            .into_iter()
            .map(|p| {
                let tok = lib
                    .slots_of(&p.character)
                    .get(&1)
                    .map(|id| format!("clip:{id}"))
                    .unwrap_or_else(|| "builtin:idle".to_string());
                DraftPartnerReq {
                    character: p.character,
                    name: String::new(),
                    right: p.right,
                    forward: p.forward,
                    up: p.up,
                    yaw: p.yaw,
                    alternate: p.alternate,
                    mode: p.mode,
                    motion_token: tok,
                    in_place: None,
                    r#loop: None,
                }
            })
            .collect()
    };

    let paired_1to1 = lib.settings.paired_1to1;
    let mut actors_data: Vec<(String, bool, String, Skeleton, Clip, [f64; 4], usize, bool)> = Vec::new();
    let mut partner_clips: Vec<(Skeleton, Clip, Placement, String, PartnerConfigEntry)> = Vec::new();

    for (idx, p) in partners_src.iter().enumerate() {
        if p.character.is_empty() {
            continue;
        }
        let psk = lib.skeleton_of(&p.character)?;
        let pname = if !p.name.is_empty() {
            p.name.clone()
        } else {
            lib.character_by_id(&p.character)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| p.character.clone())
        };
        let pclip = resolve_token_to_clip(
            lib,
            &p.character,
            &psk,
            &p.motion_token,
            p.in_place.unwrap_or(!paired_1to1),
            p.r#loop.unwrap_or(true),
            paired_1to1,
            &host_id,
        )?;
        let mode = PartnerMode::from_opts(Some(p.mode.as_str()), p.alternate);
        let place = if mode == PartnerMode::Alternate {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [p.right, p.forward, p.up, p.yaw]
        };
        partner_clips.push((
            psk.clone(),
            pclip.clone(),
            Placement {
                right: place[0],
                forward: place[1],
                up: place[2],
                yaw: place[3],
            },
            pname.clone(),
            PartnerConfigEntry {
                character: p.character.clone(),
                right: place[0],
                forward: place[1],
                up: place[2],
                yaw: place[3],
                alternate: p.alternate,
                mode: p.mode.clone(),
                ..Default::default()
            },
        ));
        let _ = idx;
    }

    // Build host clip (either pose:<action> IK, native idle, or selected clip)
    let h_tok = if req.motion_token.is_empty() {
        lib.settings
            .applied
            .get(&host_id)
            .cloned()
            .unwrap_or_else(|| "native".to_string())
    } else {
        req.motion_token.clone()
    };

    let mut host_clip = if let Some(act) = h_tok.strip_prefix("pose:") {
        if let Some((_, first_pclip, first_place, _, _)) = partner_clips.first() {
            if let Some(preset) = find_preset(act) {
                let (first_psk, _, _, _, _) = &partner_clips[0];
                let mut ic = generate_host_interaction_clip(
                    &host_sk,
                    first_psk,
                    first_pclip,
                    preset.key,
                    first_place,
                    lib.settings.contact_offset,
                )?;
                ic.name = preset.label.to_string();
                ic
            } else {
                lib.ensure_builtin_idle_clip(&host_id, &host_sk)?
            }
        } else {
            lib.ensure_builtin_idle_clip(&host_id, &host_sk)?
        }
    } else if h_tok == "native" {
        let mut c = lib.ensure_builtin_idle_clip(&host_id, &host_sk)?;
        c.name = "遊戲原動作（站姿參考）".to_string();
        c
    } else {
        resolve_token_to_clip(
            lib,
            &host_id,
            &host_sk,
            &h_tok,
            !paired_1to1,
            true,
            paired_1to1,
            &host_id,
        )?
    };

    let mut attach_markers = Vec::new();
    let amode = if req.attach_mode.is_empty() {
        lib.settings.attach_mode.as_str()
    } else {
        req.attach_mode.as_str()
    };
    if !amode.eq_ignore_ascii_case("off") && !partner_clips.is_empty() {
        let h_offs = resolved_offsets_for(lib, req, &host_id);
        let eff_offset = if req.attach_offset != [0.0, 0.0, 0.0] {
            req.attach_offset
        } else {
            lib.settings.attach_offset
        };
        let mut best_score = (0usize, -1i64, i64::MIN);
        let mut best_hclip: Option<Clip> = None;
        let mut best_idx = 0usize;
        let attach_ext = lib.attach_extra_params();
        for (idx, (ref p_sk, ref mut p_clip, ref p_place, _, ref p_cfg)) in
            partner_clips.iter_mut().enumerate()
        {
            let mut cand_h = host_clip.clone();
            let p_offs = resolved_offsets_for(lib, req, &p_cfg.character);
            let p_placement = [p_place.right, p_place.forward, p_place.up, p_place.yaw];
            let res = crate::interaction::analyze_pair_contact_and_apply_mouth_ext(
                &host_sk,
                &mut cand_h,
                h_offs.as_ref(),
                p_sk,
                p_clip,
                p_offs.as_ref(),
                p_placement,
                amode,
                eff_offset,
                &attach_ext,
            );
            let dist_sq_mm = ((p_place.right * p_place.right
                + p_place.forward * p_place.forward
                + p_place.up * p_place.up)
                * 100.0) as i64;
            let score = (
                res.engaged_frames,
                (res.avg_contact_rate * 1_000_000.0) as i64,
                -dist_sq_mm,
            );
            if best_hclip.is_none() || score > best_score {
                best_score = score;
                best_hclip = Some(cand_h);
                best_idx = idx;
            }
        }
        if let Some(chosen_h) = best_hclip {
            host_clip = chosen_h;
        }
        let (ref pb_sk, ref pb_clip, ref pb_place, _, ref pb_cfg) = partner_clips[best_idx];
        let pb_offs = resolved_offsets_for(lib, req, &pb_cfg.character);
        let pb_placement = [pb_place.right, pb_place.forward, pb_place.up, pb_place.yaw];
        let all_m = attachment_marker_for_preview(
            pb_sk,
            pb_clip,
            pb_offs.as_ref(),
            pb_placement,
            amode,
            eff_offset,
        );
        let step = downsample_step(pb_clip.frame_count.max(1));
        attach_markers = all_m.into_iter().step_by(step).collect();
    }

    actors_data.push((
        host_id.clone(),
        false,
        format!("主控：{host_name}"),
        host_sk,
        host_clip,
        [0.0, 0.0, 0.0, 0.0],
        0,
        req.hide_host,
    ));

    for (idx, (psk, pclip, place, pname, pcfg)) in partner_clips.into_iter().enumerate() {
        actors_data.push((
            pcfg.character,
            true,
            format!("#{} {pname}", idx + 1),
            psk,
            pclip,
            [place.right, place.forward, place.up, place.yaw],
            idx + 1,
            false,
        ));
    }

    let spring = lib.springs_enabled();
    let actors: Vec<PreviewActorPayload> = actors_data
        .into_iter()
        .map(|(cid, is_p, aname, ask, aclip, aplace, apal, aghost)| {
            let offs = resolved_offsets_for(lib, req, &cid);
            build_actor(&cid, is_p, &aname, &ask, &aclip, offs.as_ref(), spring, aplace, apal, aghost)
        })
        .collect();

    Ok(PreviewPayload {
        title: format!("3D 雙人／多人舞台預覽 — {host_name}"),
        actors,
        attach_markers,
    })
}
