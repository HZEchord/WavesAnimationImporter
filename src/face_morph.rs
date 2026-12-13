use crate::skeleton::Clip;
use std::f64::consts::PI;
use std::path::Path;

pub const MORPH_CHANNELS: [&str; 16] = [
    "A",
    "I",
    "U",
    "E",
    "O",
    "M_Smile_L",
    "M_Smile_R",
    "M_Laugh",
    "E_Close",
    "E_Smile_L",
    "E_Smile_R",
    "B_Happy",
    "B_Sad",
    "B_Anger",
    "Pupil_L",
    "Pupil_R",
];
pub const NUM_CHANNELS: usize = MORPH_CHANNELS.len();

pub fn channel_index(name: &str) -> Option<usize> {
    MORPH_CHANNELS.iter().position(|&c| c == name)
}

pub fn map_vmd_morph_name(raw_name: &str) -> &'static [(&'static str, f32)] {
    let key = raw_name.trim();
    match key {
        "あ" => &[("A", 1.0)],
        "あ２" | "あ2" => &[("A", 0.85)],
        "い" => &[("I", 1.0)],
        "う" => &[("U", 1.0)],
        "え" => &[("E", 1.0)],
        "お" => &[("O", 1.0)],
        "ワ" => &[("M_Laugh", 1.0)],
        "ω" => &[("M_Smile_L", 0.7), ("M_Smile_R", 0.7)],
        "にやり" => &[("M_Smile_L", 0.9), ("M_Smile_R", 0.9)],
        "にやり２" => &[("M_Smile_L", 1.0), ("M_Smile_R", 1.0)],
        "にっこり" => &[("M_Smile_L", 0.8), ("M_Smile_R", 0.8), ("B_Happy", 0.6)],
        "口角上げ" => &[("M_Smile_L", 0.9), ("M_Smile_R", 0.9)],
        "微笑" => &[("M_Smile_L", 0.65), ("M_Smile_R", 0.65)],
        "まばたき" => &[("E_Close", 1.0)],
        "笑い" => &[
            ("E_Smile_L", 1.0),
            ("E_Smile_R", 1.0),
            ("M_Smile_L", 0.35),
            ("M_Smile_R", 0.35),
        ],
        "なごみ" => &[("E_Smile_L", 0.8), ("E_Smile_R", 0.8)],
        "ウィンク" | "ウィンク２" => &[("E_Smile_L", 1.0)],
        "ウィンク右" | "ｳｨﾝｸ右" | "ウィンク２右" => &[("E_Smile_R", 1.0)],
        "にこり" => &[("B_Happy", 1.0)],
        "上" => &[("B_Happy", 0.6)],
        "困る" => &[("B_Sad", 1.0)],
        "真面目" => &[("B_Anger", 0.45)],
        "怒り" => &[("B_Anger", 1.0)],
        _ => match key.to_lowercase().as_str() {
            "blink" => &[("E_Close", 1.0)],
            "a" | "aa" => &[("A", 1.0)],
            "i" | "ih" => &[("I", 1.0)],
            "u" | "ou" => &[("U", 1.0)],
            "e" | "ee" => &[("E", 1.0)],
            "o" | "oh" => &[("O", 1.0)],
            "joy" => &[
                ("E_Smile_L", 0.9),
                ("E_Smile_R", 0.9),
                ("M_Smile_L", 0.7),
                ("M_Smile_R", 0.7),
            ],
            "happy" => &[
                ("E_Smile_L", 0.8),
                ("E_Smile_R", 0.8),
                ("M_Smile_L", 0.7),
                ("M_Smile_R", 0.7),
            ],
            "fun" => &[("M_Smile_L", 0.8), ("M_Smile_R", 0.8), ("B_Happy", 0.6)],
            "sorrow" => &[("B_Sad", 1.0)],
            "angry" => &[("B_Anger", 1.0)],
            _ => &[],
        },
    }
}

pub fn has_morph_buffers(mesh_dir: Option<&Path>) -> bool {
    let Some(dir) = mesh_dir else {
        return false;
    };
    dir.join("MorphIndices.buf").is_file() && dir.join("MorphDeltas.buf").is_file()
}

pub fn morph_vertex_count(mesh_dir: Option<&Path>) -> usize {
    if !has_morph_buffers(mesh_dir) {
        return 0;
    }
    let dir = mesh_dir.unwrap();
    let len = std::fs::metadata(dir.join("MorphIndices.buf"))
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    len / 4
}

pub fn build_morph_weights(
    clip: &Clip,
    frame_count: usize,
    fps: f64,
    auto_blink: bool,
    gaze_yaw_deg: Option<&[f32]>,
    gentle_smile: f32,
) -> Vec<[f32; NUM_CHANNELS]> {
    let f_cnt = frame_count.max(1);
    let mut weights = vec![[0.0_f32; NUM_CHANNELS]; f_cnt];

    for (ch_name, seq) in &clip.morphs {
        let Some(ci) = channel_index(ch_name) else {
            continue;
        };
        if seq.len() == f_cnt {
            for (f, &v) in seq.iter().enumerate() {
                weights[f][ci] = v.clamp(0.0, 1.0);
            }
        } else if !seq.is_empty() {
            let last = (seq.len() - 1) as f64;
            for f in 0..f_cnt {
                let x = if f_cnt > 1 {
                    (f as f64) * last / ((f_cnt - 1) as f64)
                } else {
                    0.0
                };
                let lo = (x.floor() as usize).min(seq.len() - 1);
                let hi = (lo + 1).min(seq.len() - 1);
                let frac = (x - lo as f64) as f32;
                let v = seq[lo] * (1.0 - frac) + seq[hi] * frac;
                weights[f][ci] = v.clamp(0.0, 1.0);
            }
        }
    }

    let c_e_close = 8;
    let c_e_smile_l = 9;
    let c_e_smile_r = 10;
    let c_m_smile_l = 5;
    let c_m_smile_r = 6;
    let c_pupil_l = 14;
    let c_pupil_r = 15;

    let mut max_eye_activity = 0.0_f32;
    for row in &weights {
        let act = row[c_e_close] + row[c_e_smile_l] + row[c_e_smile_r];
        if act > max_eye_activity {
            max_eye_activity = act;
        }
    }

    if auto_blink && max_eye_activity < 0.05 && f_cnt >= fps.max(10.0) as usize {
        let eff_fps = fps.max(1.0);
        let period = 3.8_f64;
        let dur = 0.16_f64;
        let t_end = (f_cnt as f64 - 2.0) / eff_fps;
        for f in 0..f_cnt {
            let t = f as f64 / eff_fps;
            let phase = (t + 1.4).rem_euclid(period);
            if phase < dur && t > 0.2 && t < t_end {
                let val = 0.5 * (1.0 - (2.0 * PI * phase / dur).cos());
                weights[f][c_e_close] = val as f32;
            }
        }
    }

    if gentle_smile > 0.0 {
        for row in &mut weights {
            row[c_m_smile_l] = row[c_m_smile_l].max(gentle_smile);
            row[c_m_smile_r] = row[c_m_smile_r].max(gentle_smile);
        }
    }

    if let Some(g) = gaze_yaw_deg {
        if g.len() == f_cnt {
            for (f, &yaw) in g.iter().enumerate() {
                let norm_g = (yaw / 18.0).clamp(-1.0, 1.0);
                weights[f][c_pupil_l] = weights[f][c_pupil_l].max(norm_g.clamp(0.0, 1.0));
                weights[f][c_pupil_r] = weights[f][c_pupil_r].max((-norm_g).clamp(0.0, 1.0));
            }
        }
    }

    for row in &mut weights {
        let eye_smile = 0.5 * (row[c_e_smile_l] + row[c_e_smile_r]);
        let factor = (1.0 - eye_smile * 1.2).clamp(0.0, 1.0);
        row[c_e_close] *= factor;
        for v in row.iter_mut() {
            *v = v.clamp(0.0, 1.0);
        }
    }

    weights
}
