use crate::fmodel_char::write_dds_rgba8;
use crate::group_bake::placement_matrix;
use crate::math::{
    mat3_mul_vec3, mat3_transpose, mat4_mul, mat4_rot, mat4_trans, vec3_add, vec3_dot,
    vec3_normalize, vec3_scale, vec3_sub, Mat4, Vec3,
};
use crate::retarget::{body_basis, mat3_col};
use crate::skeleton::{Clip, Skeleton};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct ContactAnalysis {
    pub avg_contact_rate: f64,
    pub mouth_active: bool,
    pub liquid_mode: u8,
    pub liquid_anchor: [f32; 3],
    pub marker_world: [f32; 3],
}

fn mat4_transform_point(m: &Mat4, p: Vec3) -> Vec3 {
    [
        m[0][0] * p[0] + m[0][1] * p[1] + m[0][2] * p[2] + m[0][3],
        m[1][0] * p[0] + m[1][1] * p[1] + m[1][2] * p[2] + m[1][3],
        m[2][0] * p[0] + m[2][1] * p[1] + m[2][2] * p[2] + m[2][3],
    ]
}

fn skeleton_basis_vectors(sk: &Skeleton) -> (Vec3, Vec3) {
    let mut pts = std::collections::HashMap::new();
    for &bname in &[
        "Bip001Pelvis",
        "Bip001Head",
        "Bip001LThigh",
        "Bip001RThigh",
        "Bip001LFoot",
        "Bip001RFoot",
        "Bip001LUpperArm",
        "Bip001RUpperArm",
    ] {
        if let Some(&idx) = sk.index.get(bname) {
            pts.insert(bname.to_string(), mat4_trans(&sk.bind[idx]));
        }
    }
    if pts.len() >= 4 {
        let basis = body_basis(&pts);
        (
            vec3_normalize(mat3_col(&basis, 2)), // forward
            vec3_normalize(mat3_col(&basis, 1)), // up
        )
    } else {
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0])
    }
}

fn bone_frame_from_mats(
    bind_mat: &Mat4,
    world_mat: &Mat4,
    bind_fwd: Vec3,
    bind_up: Vec3,
) -> (Vec3, Vec3, Vec3) {
    let pos = mat4_trans(world_mat);
    let b_rot_t = mat3_transpose(&mat4_rot(bind_mat));
    let w_rot = mat4_rot(world_mat);
    let fwd = vec3_normalize(mat3_mul_vec3(&w_rot, mat3_mul_vec3(&b_rot_t, bind_fwd)));
    let up = vec3_normalize(mat3_mul_vec3(&w_rot, mat3_mul_vec3(&b_rot_t, bind_up)));
    (pos, fwd, up)
}

fn sample_track_value(seq: &[f32], frame: usize, total_frames: usize) -> f32 {
    if seq.is_empty() {
        return 0.0;
    }
    if seq.len() == total_frames {
        return seq[frame];
    }
    let idx = ((frame as f64) * ((seq.len() - 1) as f64) / ((total_frames.max(1) - 1).max(1) as f64))
        .round() as usize;
    seq[idx.min(seq.len() - 1)]
}

fn ema_smooth_bidirectional(src: &[f64], alpha: f64) -> Vec<f64> {
    if src.len() <= 1 {
        return src.to_vec();
    }
    let mut fwd = vec![0.0; src.len()];
    fwd[0] = src[0];
    for i in 1..src.len() {
        fwd[i] = alpha * src[i] + (1.0 - alpha) * fwd[i - 1];
    }
    let mut bwd = vec![0.0; src.len()];
    let last = src.len() - 1;
    bwd[last] = fwd[last];
    for i in (0..last).rev() {
        bwd[i] = alpha * fwd[i] + (1.0 - alpha) * bwd[i + 1];
    }
    bwd
}

pub fn analyze_pair_contact_and_apply_mouth(
    host_sk: &Skeleton,
    host_clip: &Clip,
    host_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    partner_sk: &Skeleton,
    partner_clip: &mut Clip,
    partner_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    placement: [f64; 4],
    attach_mode: &str,
    attach_offset: [f64; 3],
) -> ContactAnalysis {
    let f_cnt = host_clip.frame_count.max(partner_clip.frame_count).max(1);
    let (h_bfwd, h_bup) = skeleton_basis_vectors(host_sk);
    let (p_bfwd, p_bup) = skeleton_basis_vectors(partner_sk);

    let h_pelvis_i = host_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let p_pelvis_i = partner_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let p_head_i = partner_sk
        .index
        .get("Bip001Head")
        .copied()
        .unwrap_or(p_pelvis_i);

    let h_world = host_sk.fk(&host_sk.locals_from_clip_with_offsets(host_clip, host_offsets));
    let p_world =
        partner_sk.fk(&partner_sk.locals_from_clip_with_offsets(partner_clip, partner_offsets));
    let pmat = placement_matrix(placement[0], placement[1], placement[2], placement[3]);

    let mut oral_raw = Vec::with_capacity(f_cnt);
    let mut pelvis_raw = Vec::with_capacity(f_cnt);
    let mut first_marker = [0.0_f32; 3];

    for f in 0..f_cnt {
        let hf = f.min(h_world.len() - 1);
        let pf = f.min(p_world.len() - 1);

        let (hp_pos, hp_fwd, hp_up) = bone_frame_from_mats(
            &host_sk.bind[h_pelvis_i],
            &h_world[hf][h_pelvis_i],
            h_bfwd,
            h_bup,
        );
        let tip = vec3_add(
            vec3_add(hp_pos, vec3_scale(hp_fwd, 14.0)),
            vec3_add(
                vec3_scale(hp_up, 4.0),
                [attach_offset[0], attach_offset[1], attach_offset[2]],
            ),
        );
        if f == 0 {
            first_marker = [tip[0] as f32, tip[1] as f32, tip[2] as f32];
        }

        let pw_pelvis = mat4_mul(&pmat, &p_world[pf][p_pelvis_i]);
        let pp_pos = mat4_trans(&pw_pelvis);

        let pw_head = mat4_mul(&pmat, &p_world[pf][p_head_i]);
        let (ph_pos, ph_fwd, ph_up) =
            bone_frame_from_mats(&partner_sk.bind[p_head_i], &pw_head, p_bfwd, p_bup);
        let mouth_pos = vec3_add(ph_pos, vec3_sub(vec3_scale(ph_fwd, 9.0), vec3_scale(ph_up, 4.0)));

        let to_tip = vec3_sub(tip, mouth_pos);
        let d_oral = (to_tip[0] * to_tip[0] + to_tip[1] * to_tip[1] + to_tip[2] * to_tip[2]).sqrt();
        let dot_front = if d_oral > 1e-4 {
            vec3_dot(vec3_scale(to_tip, 1.0 / d_oral), ph_fwd)
        } else {
            1.0
        };
        let oral_s = if dot_front > 0.12 && d_oral < 24.0 {
            let d_fac = (1.0 - d_oral / 24.0).clamp(0.0, 1.0).powf(1.35);
            let f_fac = ((dot_front - 0.12) / 0.35).clamp(0.0, 1.0);
            d_fac * f_fac
        } else {
            0.0
        };

        let d_pelv_v = vec3_sub(tip, pp_pos);
        let d_pelv = (d_pelv_v[0] * d_pelv_v[0] + d_pelv_v[1] * d_pelv_v[1] + d_pelv_v[2] * d_pelv_v[2]).sqrt();
        let pelv_s = if d_pelv < 34.0 {
            (1.0 - d_pelv / 34.0).clamp(0.0, 1.0).powf(1.25)
        } else {
            0.0
        };

        oral_raw.push(oral_s);
        pelvis_raw.push(pelv_s);
    }

    let mode = attach_mode.trim().to_ascii_lowercase();
    if mode == "off" {
        return ContactAnalysis {
            avg_contact_rate: 0.0,
            mouth_active: false,
            liquid_mode: 0,
            liquid_anchor: [
                mat4_trans(&partner_sk.bind[p_pelvis_i])[0] as f32,
                mat4_trans(&partner_sk.bind[p_pelvis_i])[1] as f32,
                mat4_trans(&partner_sk.bind[p_pelvis_i])[2] as f32,
            ],
            marker_world: first_marker,
        };
    }

    let oral_sm = ema_smooth_bidirectional(&oral_raw, 0.32);
    let pelv_sm = ema_smooth_bidirectional(&pelvis_raw, 0.32);
    let peak_oral = oral_sm.iter().copied().fold(0.0_f64, f64::max);
    let peak_pelv = pelv_sm.iter().copied().fold(0.0_f64, f64::max);
    let avg_oral: f64 = oral_sm.iter().sum::<f64>() / f_cnt as f64;
    let avg_pelv: f64 = pelv_sm.iter().sum::<f64>() / f_cnt as f64;

    let use_mouth = match mode.as_str() {
        "mouth" => peak_oral > 0.05 || true,
        "pelvis" => false,
        _ => peak_oral > 0.14 && peak_oral >= peak_pelv * 0.85,
    };

    if use_mouth && (peak_oral > 0.05 || mode == "mouth") {
        let base_a = partner_clip.morphs.get("A").cloned().unwrap_or_default();
        let base_o = partner_clip.morphs.get("O").cloned().unwrap_or_default();
        let mut new_a = Vec::with_capacity(f_cnt);
        let mut new_o = Vec::with_capacity(f_cnt);
        let floor_val = if mode == "mouth" && peak_oral < 0.1 { 0.45 } else { 0.0 };
        for f in 0..f_cnt {
            let s = oral_sm[f].max(floor_val);
            let va = ((s * 0.88) as f32).clamp(0.0, 1.0);
            let vo = ((s * 0.42) as f32).clamp(0.0, 1.0);
            new_a.push(sample_track_value(&base_a, f, f_cnt).max(va));
            new_o.push(sample_track_value(&base_o, f, f_cnt).max(vo));
        }
        partner_clip.morphs.insert("A".to_string(), new_a);
        partner_clip.morphs.insert("O".to_string(), new_o);
        let h_bind = mat4_trans(&partner_sk.bind[p_head_i]);
        return ContactAnalysis {
            avg_contact_rate: (avg_oral.max(if mode == "mouth" { 0.65 } else { 0.0 })).clamp(0.0, 1.0),
            mouth_active: true,
            liquid_mode: 2,
            liquid_anchor: [h_bind[0] as f32, (h_bind[1] - 8.5) as f32, (h_bind[2] - 4.0) as f32],
            marker_world: first_marker,
        };
    }

    let p_bind = mat4_trans(&partner_sk.bind[p_pelvis_i]);
    let is_pelvis = mode == "pelvis" || peak_pelv > 0.15;
    ContactAnalysis {
        avg_contact_rate: avg_pelv.max(avg_oral).clamp(0.0, 1.0),
        mouth_active: false,
        liquid_mode: if is_pelvis { 1 } else { 0 },
        liquid_anchor: [p_bind[0] as f32, (p_bind[1] - 6.0) as f32, (p_bind[2] - 2.0) as f32],
        marker_world: first_marker,
    }
}

pub fn attachment_marker_for_preview(
    host_sk: &Skeleton,
    host_clip: &Clip,
    host_offsets: Option<&BTreeMap<String, [f64; 3]>>,
    attach_offset: [f64; 3],
) -> Vec<[f32; 3]> {
    let (h_bfwd, h_bup) = skeleton_basis_vectors(host_sk);
    let h_pelvis_i = host_sk.index.get("Bip001Pelvis").copied().unwrap_or(0);
    let h_world = host_sk.fk(&host_sk.locals_from_clip_with_offsets(host_clip, host_offsets));
    let mut out = Vec::with_capacity(h_world.len());
    for wf in &h_world {
        let (hp_pos, hp_fwd, hp_up) = bone_frame_from_mats(
            &host_sk.bind[h_pelvis_i],
            &wf[h_pelvis_i],
            h_bfwd,
            h_bup,
        );
        let tip = vec3_add(
            vec3_add(hp_pos, vec3_scale(hp_fwd, 14.0)),
            vec3_add(vec3_scale(hp_up, 4.0), attach_offset),
        );
        out.push([tip[0] as f32, tip[1] as f32, tip[2] as f32]);
    }
    out
}

pub struct LiquidMeshBuffers {
    pub index_buf: Vec<u8>,
    pub pos_buf: Vec<u8>,
    pub vec_buf: Vec<u8>,
    pub uv_buf: Vec<u8>,
    pub col_buf: Vec<u8>,
    pub blend_buf: Vec<u8>,
    pub index_count: usize,
    pub vertex_count: usize,
}

pub fn build_liquid_buffers(bone_local_idx: u8, blend_stride: usize) -> LiquidMeshBuffers {
    const DROPS: usize = 12;
    const VERTS_PER_DROP: usize = 6;
    const TRIS: [[u32; 3]; 8] = [
        [4, 0, 2],
        [4, 2, 1],
        [4, 1, 3],
        [4, 3, 0],
        [5, 2, 0],
        [5, 1, 2],
        [5, 3, 1],
        [5, 0, 3],
    ];
    let n_verts = DROPS * VERTS_PER_DROP;
    let mut index_buf = Vec::with_capacity(DROPS * 8 * 3 * 4);
    for d in 0..DROPS {
        let base = (d * VERTS_PER_DROP) as u32;
        for tri in TRIS {
            for k in tri {
                index_buf.extend_from_slice(&(base + k).to_le_bytes());
            }
        }
    }

    let pos_buf = vec![0u8; n_verts * 12];
    let mut vec_buf = Vec::with_capacity(n_verts * 8);
    let mut uv_buf = Vec::with_capacity(n_verts * 4);
    let mut col_buf = Vec::with_capacity(n_verts * 4);
    let mut blend_buf = Vec::with_capacity(n_verts * blend_stride);

    let normals: [[i8; 4]; 6] = [
        [127, 0, 0, 127],
        [-127, 0, 0, 127],
        [0, 127, 0, 127],
        [0, -127, 0, 127],
        [0, 0, 127, 127],
        [0, 0, -127, 127],
    ];
    let uv_half = 0x3C00_u16.to_le_bytes();

    for v in 0..n_verts {
        let n = normals[v % 6];
        vec_buf.extend_from_slice(&[n[0] as u8, n[1] as u8, n[2] as u8, n[3] as u8]);
        vec_buf.extend_from_slice(&[0u8, 0, 127, 127]);
        uv_buf.extend_from_slice(&uv_half);
        uv_buf.extend_from_slice(&uv_half);
        col_buf.extend_from_slice(&[245, 248, 255, 225]);
        if blend_stride == 8 {
            blend_buf.extend_from_slice(&[bone_local_idx, 0, 0, 0, 255, 0, 0, 0]);
        } else {
            blend_buf.extend_from_slice(&[bone_local_idx, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0]);
        }
    }

    LiquidMeshBuffers {
        index_buf,
        pos_buf,
        vec_buf,
        uv_buf,
        col_buf,
        blend_buf,
        index_count: DROPS * 8 * 3,
        vertex_count: n_verts,
    }
}

pub fn write_liquid_gloss_dds(path: &Path) -> Result<()> {
    let w = 16u32;
    let h = 16u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let dx = (x as f32 + 0.5) / w as f32 - 0.5;
            let dy = (y as f32 + 0.5) / h as f32 - 0.5;
            let spec = (1.0 - (dx * dx + dy * dy).sqrt() * 1.4).clamp(0.0, 1.0);
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = (232.0 + 23.0 * spec) as u8;
            rgba[i + 1] = (236.0 + 19.0 * spec) as u8;
            rgba[i + 2] = (244.0 + 11.0 * spec) as u8;
            rgba[i + 3] = (175.0 + 65.0 * spec) as u8;
        }
    }
    write_dds_rgba8(path, w, h, &rgba, true)
}

pub fn ensure_sounds_folders(data_dir: &Path) -> Result<PathBuf> {
    let root = data_dir.join("sounds");
    for sub in ["impact", "oral", "climax", "voice_light", "voice_deep"] {
        fs::create_dir_all(root.join(sub))?;
    }
    let readme = root.join("使用說明.txt");
    if !readme.is_file() {
        let txt = "WAI 自訂互動音效目錄說明\r\n\
            ===========================\r\n\
            可將自己的 .wav 或 .mp3 放入對應資料夾，系統會優先隨機挑選使用（未放入時自動使用內建柔和合成音效）：\r\n\
            - impact\\       節奏撞擊音效\r\n\
            - oral\\         口部／濕潤音效\r\n\
            - climax\\       高潮觸發音效\r\n\
            - voice_light\\  少女聲線\r\n\
            - voice_deep\\   御姐聲線\r\n";
        let _ = fs::write(&readme, txt.as_bytes());
    }
    Ok(root)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InteractionAudioConfig {
    pub climax_auto_link: bool,
    pub climax_without_contact: bool,
    pub climax_expr_set: usize,
    pub climax_threshold: f64,
    pub liquid_enabled: bool,
    pub audio_link_enabled: bool,
    pub sfx_impact_vol: i32,
    pub sfx_oral_vol: i32,
    pub sfx_climax_vol: i32,
    pub voice_mode: String,
    pub voice_vol: i32,
    pub mouth_active: bool,
    pub has_contact: bool,
    pub sounds_dir: String,
}

impl Default for InteractionAudioConfig {
    fn default() -> Self {
        Self {
            climax_auto_link: false,
            climax_without_contact: false,
            climax_expr_set: 1,
            climax_threshold: 1.0,
            liquid_enabled: false,
            audio_link_enabled: false,
            sfx_impact_vol: 70,
            sfx_oral_vol: 70,
            sfx_climax_vol: 80,
            voice_mode: "off".to_string(),
            voice_vol: 75,
            mouth_active: false,
            has_contact: true,
            sounds_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ClimaxStatus {
    pub active: bool,
    pub playing: bool,
    pub paused: bool,
    pub progress: f64,
    pub stage: usize,
    pub speed: f64,
    pub expr_set: usize,
    pub climax_count: u32,
}

#[cfg(target_os = "windows")]
mod audio_win {
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(psz_sound: *const u16, hmod: usize, fdw_sound: u32) -> i32;
        fn mciSendStringW(
            lpsz_command: *const u16,
            lpsz_return_string: *mut u16,
            cch_return: u32,
            hwnd_callback: usize,
        ) -> u32;
    }

    pub fn play_wav_memory(wav: &[u8]) {
        const SND_ASYNC: u32 = 0x0001;
        const SND_NODEFAULT: u32 = 0x0002;
        const SND_MEMORY: u32 = 0x0004;
        unsafe {
            PlaySoundW(
                wav.as_ptr() as *const u16,
                0,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }

    pub fn stop_memory_sound() {
        unsafe {
            PlaySoundW(std::ptr::null(), 0, 0);
        }
    }

    pub fn play_file_mci(alias: &str, path: &std::path::Path, vol_0_100: i32) {
        let pstr = path.to_string_lossy();
        let send = |cmd: &str| {
            let w: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let mut r = [0u16; 64];
            unsafe {
                mciSendStringW(w.as_ptr(), r.as_mut_ptr(), 63, 0);
            }
        };
        send(&format!("stop {alias}"));
        send(&format!("close {alias}"));
        let is_wav = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|e| e.eq_ignore_ascii_case("wav"))
            .unwrap_or(false);
        let ty = if is_wav { "waveaudio" } else { "mpegvideo" };
        send(&format!("open \"{pstr}\" type {ty} alias {alias}"));
        send(&format!("setaudio {alias} volume to {}", vol_0_100.clamp(0, 100) * 10));
        send(&format!("play {alias} from 0"));
    }
}

#[cfg(not(target_os = "windows"))]
mod audio_win {
    pub fn play_wav_memory(_wav: &[u8]) {}
    pub fn stop_memory_sound() {}
    pub fn play_file_mci(_alias: &str, _path: &std::path::Path, _vol_0_100: i32) {}
}

#[derive(Clone, Copy)]
enum CueKind {
    Impact,
    Oral,
    Climax,
    VoiceLight,
    VoiceDeep,
}

fn synth_pcm_wav(kind: CueKind, vol_pct: i32) -> Vec<u8> {
    let amp = (vol_pct.clamp(0, 100) as f64 / 100.0) * 0.45;
    let sr = 22050u32;
    let dur_s = match kind {
        CueKind::Impact => 0.14,
        CueKind::Oral => 0.19,
        CueKind::Climax => 0.75,
        CueKind::VoiceLight | CueKind::VoiceDeep => 0.42,
    };
    let n_samples = (sr as f64 * dur_s) as usize;
    let mut pcm = Vec::with_capacity(44 + n_samples * 2);
    let data_bytes = (n_samples * 2) as u32;
    pcm.extend_from_slice(b"RIFF");
    pcm.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    pcm.extend_from_slice(b"WAVEfmt ");
    pcm.extend_from_slice(&16u32.to_le_bytes());
    pcm.extend_from_slice(&1u16.to_le_bytes()); // PCM
    pcm.extend_from_slice(&1u16.to_le_bytes()); // Mono
    pcm.extend_from_slice(&sr.to_le_bytes());
    pcm.extend_from_slice(&(sr * 2).to_le_bytes());
    pcm.extend_from_slice(&2u16.to_le_bytes());
    pcm.extend_from_slice(&16u16.to_le_bytes());
    pcm.extend_from_slice(b"data");
    pcm.extend_from_slice(&data_bytes.to_le_bytes());

    let mut lfsr = 0xACE1_u32;
    for i in 0..n_samples {
        let t = i as f64 / sr as f64;
        lfsr ^= lfsr << 13;
        lfsr ^= lfsr >> 17;
        lfsr ^= lfsr << 5;
        let noise = ((lfsr & 0xFFFF) as f64 / 32768.0) - 1.0;

        let s = match kind {
            CueKind::Impact => {
                let env = (-t * 28.0).exp() * (t * 80.0).min(1.0);
                let thud = (2.0 * PI * (135.0 * (-t * 14.0).exp() + 48.0) * t).sin();
                (0.78 * thud + 0.22 * noise) * env
            }
            CueKind::Oral => {
                let env = (-t * 16.0).exp() * (t * 45.0).min(1.0);
                let bubble = (2.0 * PI * (480.0 + 360.0 * (-t * 18.0).exp()) * t).sin();
                (0.55 * bubble + 0.45 * noise) * env
            }
            CueKind::Climax => {
                let env = (-t * 3.4).exp() * (t * 22.0).min(1.0);
                let shimmer = (2.0 * PI * 320.0 * t).sin() * 0.5
                    + (2.0 * PI * 480.0 * t).sin() * 0.35
                    + (2.0 * PI * 640.0 * t).sin() * 0.20;
                shimmer * env
            }
            CueKind::VoiceLight => {
                let env = (-t * 5.2).exp() * (t * 24.0).min(1.0);
                let f0 = 490.0 - 95.0 * t + 14.0 * (2.0 * PI * 5.5 * t).sin();
                ((2.0 * PI * f0 * t).sin() * 0.72 + (2.0 * PI * f0 * 2.0 * t).sin() * 0.22) * env
            }
            CueKind::VoiceDeep => {
                let env = (-t * 5.0).exp() * (t * 20.0).min(1.0);
                let f0 = 265.0 - 55.0 * t + 10.0 * (2.0 * PI * 4.8 * t).sin();
                ((2.0 * PI * f0 * t).sin() * 0.76 + (2.0 * PI * f0 * 2.0 * t).sin() * 0.24) * env
            }
        };
        let q = (s * amp * 32767.0).round().clamp(-32767.0, 32767.0) as i16;
        pcm.extend_from_slice(&q.to_le_bytes());
    }
    pcm
}

struct EngineInner {
    cfg: InteractionAudioConfig,
    playing: bool,
    paused: bool,
    speed: f64,
    progress: f64,
    climax_count: u32,
    beat_acc: f64,
    voice_acc: f64,
    pick_seq: usize,
    stop_flag: bool,
}

pub struct InteractionAudioEngine {
    inner: Arc<Mutex<EngineInner>>,
    wav_slots: Arc<Mutex<(Vec<u8>, Vec<u8>)>>,
    worker: Option<JoinHandle<()>>,
}

impl InteractionAudioEngine {
    pub fn start(
        initial: InteractionAudioConfig,
        on_tick: impl Fn(ClimaxStatus) + Send + 'static,
    ) -> Self {
        let inner = Arc::new(Mutex::new(EngineInner {
            cfg: initial,
            playing: false,
            paused: false,
            speed: 1.0,
            progress: 0.0,
            climax_count: 0,
            beat_acc: 0.0,
            voice_acc: 0.0,
            pick_seq: 0,
            stop_flag: false,
        }));
        let wav_slots = Arc::new(Mutex::new((Vec::new(), Vec::new())));
        let in_t = Arc::clone(&inner);
        let ws_t = Arc::clone(&wav_slots);

        let worker = thread::spawn(move || {
            let mut last_t = Instant::now();
            let mut last_emit = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(80));
                let dt = last_t.elapsed().as_secs_f64().clamp(0.0, 0.25);
                last_t = Instant::now();

                let mut trigger_cues: Vec<(CueKind, i32, String)> = Vec::new();
                let mut status_out: Option<ClimaxStatus> = None;

                {
                    let Ok(mut st) = in_t.lock() else { break };
                    if st.stop_flag {
                        break;
                    }
                    let can_build = st.cfg.climax_auto_link
                        && st.playing
                        && !st.paused
                        && (st.cfg.climax_without_contact || st.cfg.has_contact);
                    if can_build {
                        let base_rate = 0.075 / st.cfg.climax_threshold.clamp(0.5, 2.0);
                        st.progress += dt * st.speed * base_rate;
                        st.beat_acc += dt * st.speed;
                        st.voice_acc += dt * st.speed;

                        if st.progress >= 1.0 {
                            st.progress = 0.0;
                            st.climax_count += 1;
                            if st.cfg.audio_link_enabled && st.cfg.sfx_climax_vol > 0 {
                                trigger_cues.push((
                                    CueKind::Climax,
                                    st.cfg.sfx_climax_vol,
                                    st.cfg.sounds_dir.clone(),
                                ));
                            }
                        } else if st.cfg.audio_link_enabled {
                            if st.beat_acc >= 0.42 {
                                st.beat_acc = 0.0;
                                if st.cfg.mouth_active && st.cfg.sfx_oral_vol > 0 {
                                    trigger_cues.push((
                                        CueKind::Oral,
                                        st.cfg.sfx_oral_vol,
                                        st.cfg.sounds_dir.clone(),
                                    ));
                                } else if st.cfg.sfx_impact_vol > 0 {
                                    trigger_cues.push((
                                        CueKind::Impact,
                                        st.cfg.sfx_impact_vol,
                                        st.cfg.sounds_dir.clone(),
                                    ));
                                }
                            }
                            if st.voice_acc >= 2.2 && st.cfg.voice_vol > 0 {
                                st.voice_acc = 0.0;
                                match st.cfg.voice_mode.as_str() {
                                    "light" => trigger_cues.push((
                                        CueKind::VoiceLight,
                                        st.cfg.voice_vol,
                                        st.cfg.sounds_dir.clone(),
                                    )),
                                    "deep" => trigger_cues.push((
                                        CueKind::VoiceDeep,
                                        st.cfg.voice_vol,
                                        st.cfg.sounds_dir.clone(),
                                    )),
                                    _ => {}
                                }
                            }
                        }
                    }

                    if last_emit.elapsed() >= Duration::from_millis(200) || !trigger_cues.is_empty()
                    {
                        last_emit = Instant::now();
                        let stage = if st.progress < 0.34 {
                            1
                        } else if st.progress < 0.72 {
                            2
                        } else {
                            3
                        };
                        status_out = Some(ClimaxStatus {
                            active: st.cfg.climax_auto_link,
                            playing: st.playing,
                            paused: st.paused,
                            progress: (st.progress * 1000.0).round() / 1000.0,
                            stage,
                            speed: st.speed,
                            expr_set: st.cfg.climax_expr_set,
                            climax_count: st.climax_count,
                        });
                    }
                }

                for (kind, vol, sdir) in trigger_cues {
                    Self::dispatch_cue(&in_t, &ws_t, kind, vol, &sdir);
                }
                if let Some(s) = status_out {
                    on_tick(s);
                }
            }
        });

        Self {
            inner,
            wav_slots,
            worker: Some(worker),
        }
    }

    fn dispatch_cue(
        inner: &Arc<Mutex<EngineInner>>,
        wav_slots: &Arc<Mutex<(Vec<u8>, Vec<u8>)>>,
        kind: CueKind,
        vol: i32,
        sounds_dir: &str,
    ) {
        if vol <= 0 {
            return;
        }
        let sub = match kind {
            CueKind::Impact => "impact",
            CueKind::Oral => "oral",
            CueKind::Climax => "climax",
            CueKind::VoiceLight => "voice_light",
            CueKind::VoiceDeep => "voice_deep",
        };
        if !sounds_dir.is_empty() {
            let folder = Path::new(sounds_dir).join(sub);
            if let Ok(rd) = fs::read_dir(&folder) {
                let mut files: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .and_then(|s| s.to_str())
                                .map(|e| {
                                    matches!(
                                        e.to_ascii_lowercase().as_str(),
                                        "wav" | "mp3" | "ogg" | "m4a" | "flac"
                                    )
                                })
                                .unwrap_or(false)
                    })
                    .collect();
                files.sort();
                if !files.is_empty() {
                    let seq = inner
                        .lock()
                        .map(|mut g| {
                            g.pick_seq = g.pick_seq.wrapping_add(1);
                            g.pick_seq
                        })
                        .unwrap_or(0);
                    let chosen = &files[seq % files.len()];
                    let alias = format!("wai_cue_{sub}");
                    audio_win::play_file_mci(&alias, chosen, vol);
                    return;
                }
            }
        }
        let wav = synth_pcm_wav(kind, vol);
        if let Ok(mut slots) = wav_slots.lock() {
            audio_win::stop_memory_sound();
            slots.1 = std::mem::take(&mut slots.0);
            slots.0 = wav;
            audio_win::play_wav_memory(&slots.0);
        }
    }

    pub fn update_config(&self, cfg: InteractionAudioConfig) {
        if let Ok(mut st) = self.inner.lock() {
            st.cfg = cfg;
        }
    }

    pub fn set_playback(&self, playing: bool, paused: bool, reset_progress: bool) {
        if let Ok(mut st) = self.inner.lock() {
            st.playing = playing;
            st.paused = paused;
            if reset_progress {
                st.progress = 0.0;
            }
        }
    }

    pub fn adjust_speed(&self, delta: f64) {
        if let Ok(mut st) = self.inner.lock() {
            st.speed = (st.speed + delta).clamp(0.5, 2.0);
        }
    }

    pub fn test_climax_now(&self) -> ClimaxStatus {
        let (vol, sdir, vmode, vvol, status) = {
            let Ok(mut st) = self.inner.lock() else {
                return ClimaxStatus::default();
            };
            st.progress = 1.0;
            st.climax_count += 1;
            let status = ClimaxStatus {
                active: st.cfg.climax_auto_link,
                playing: st.playing,
                paused: st.paused,
                progress: 1.0,
                stage: 3,
                speed: st.speed,
                expr_set: st.cfg.climax_expr_set,
                climax_count: st.climax_count,
            };
            (
                st.cfg.sfx_climax_vol.max(50),
                st.cfg.sounds_dir.clone(),
                st.cfg.voice_mode.clone(),
                st.cfg.voice_vol,
                status,
            )
        };
        Self::dispatch_cue(&self.inner, &self.wav_slots, CueKind::Climax, vol, &sdir);
        if vmode == "light" && vvol > 0 {
            Self::dispatch_cue(&self.inner, &self.wav_slots, CueKind::VoiceLight, vvol, &sdir);
        } else if vmode == "deep" && vvol > 0 {
            Self::dispatch_cue(&self.inner, &self.wav_slots, CueKind::VoiceDeep, vvol, &sdir);
        }
        status
    }

    pub fn status(&self) -> ClimaxStatus {
        self.inner
            .lock()
            .map(|st| {
                let stage = if st.progress < 0.34 {
                    1
                } else if st.progress < 0.72 {
                    2
                } else {
                    3
                };
                ClimaxStatus {
                    active: st.cfg.climax_auto_link,
                    playing: st.playing,
                    paused: st.paused,
                    progress: (st.progress * 1000.0).round() / 1000.0,
                    stage,
                    speed: st.speed,
                    expr_set: st.cfg.climax_expr_set,
                    climax_count: st.climax_count,
                }
            })
            .unwrap_or_default()
    }
}

impl Drop for InteractionAudioEngine {
    fn drop(&mut self) {
        if let Ok(mut st) = self.inner.lock() {
            st.stop_flag = true;
        }
        audio_win::stop_memory_sound();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skeleton::FORMAT_NAME;

    #[test]
    fn front_entry_mouth_opening_only_on_front_approach() {
        let host_sk = Skeleton::load_builtin("rover_male").unwrap();
        let part_sk = Skeleton::load_builtin("yangyang").unwrap();
        let host_clip = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "host".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 5,
            tracks: std::collections::HashMap::new(),
            morphs: std::collections::HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let mut front_partner = host_clip.clone();
        // Place partner directly in front at +22 cm facing host (yaw=180) and elevated -55 cm so tip meets mouth
        let res_front = analyze_pair_contact_and_apply_mouth(
            &host_sk,
            &host_clip,
            None,
            &part_sk,
            &mut front_partner,
            None,
            [0.0, 22.0, -55.0, 180.0],
            "auto",
            [0.0, 0.0, 0.0],
        );
        assert!(res_front.mouth_active, "front approach should activate mouth contact: {res_front:?}");
        assert!(front_partner.morphs.get("A").map(|v| v[0]).unwrap_or(0.0) > 0.15);

        let mut rear_partner = host_clip.clone();
        // Same offset, but facing AWAY (yaw=0 -> tip approaches back of head!)
        let res_rear = analyze_pair_contact_and_apply_mouth(
            &host_sk,
            &host_clip,
            None,
            &part_sk,
            &mut rear_partner,
            None,
            [0.0, 22.0, -55.0, 0.0],
            "auto",
            [0.0, 0.0, 0.0],
        );
        assert!(!res_rear.mouth_active, "rear approach must NOT open mouth: {res_rear:?}");
    }
}
