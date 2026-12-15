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

pub fn shared_emotion_presets() -> Vec<serde_json::Value> {
    serde_json::json!([
        { "id": "smile", "zh": "微笑", "en": "Smile", "ja": "笑顔", "blend": 0.85, "smile": 0.75, "eye": -0.35, "mouth": 0.05, "brow": 0.0, "gaze": 0.0 },
        { "id": "shy", "zh": "害羞", "en": "Shy", "ja": "照れ", "blend": 0.85, "smile": 0.45, "eye": 0.25, "mouth": 0.12, "brow": -0.55, "gaze": 0.35 },
        { "id": "angry", "zh": "生氣", "en": "Angry", "ja": "怒り", "blend": 0.90, "smile": 0.0, "eye": 0.05, "mouth": 0.15, "brow": 0.90, "gaze": 0.0 },
        { "id": "tsundere", "zh": "傲嬌", "en": "Tsundere", "ja": "ツンデレ", "blend": 0.90, "smile": 0.0, "eye": 0.15, "mouth": 0.12, "brow": 0.80, "gaze": 0.45 },
        { "id": "surprised", "zh": "驚訝", "en": "Surprised", "ja": "驚き", "blend": 0.88, "smile": 0.0, "eye": -0.05, "mouth": 0.70, "brow": -0.25, "gaze": 0.0 },
        { "id": "reluctant", "zh": "羞憤忍耐", "en": "Reluctant", "ja": "恥じらい我慢", "blend": 0.90, "smile": 0.10, "eye": 0.38, "mouth": 0.18, "brow": -0.85, "gaze": 0.0 },
        { "id": "bliss", "zh": "嬌羞愉悅", "en": "Bliss", "ja": "嬌羞・歓喜", "blend": 0.90, "smile": 0.80, "eye": -0.75, "mouth": 0.35, "brow": -0.35, "gaze": 0.0 },
        { "id": "dazed", "zh": "迷離沉淪", "en": "Dazed", "ja": "恍惚・没入", "blend": 0.95, "smile": 0.45, "eye": 0.58, "mouth": 0.75, "brow": -0.90, "gaze": 0.0 }
    ])
    .as_array()
    .cloned()
    .unwrap_or_default()
}

pub fn inspect_character_active_morphs(mesh_dir: Option<&Path>) -> Vec<serde_json::Value> {
    let m_cnt = morph_vertex_count(mesh_dir);
    if m_cnt == 0 {
        return Vec::new();
    }
    let deltas_path = mesh_dir.unwrap().join("MorphDeltas.buf");
    let Ok(raw) = std::fs::read(&deltas_path) else {
        return Vec::new();
    };
    let expected = m_cnt * NUM_CHANNELS * 16;
    if raw.len() < expected {
        return Vec::new();
    }
    let mut active_verts = [0usize; NUM_CHANNELS];
    let mut max_delta = [0.0_f32; NUM_CHANNELS];
    for v in 0..m_cnt {
        for ch in 0..NUM_CHANNELS {
            let off = (v * NUM_CHANNELS + ch) * 16;
            let dx = f32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
            let dy = f32::from_le_bytes(raw[off + 4..off + 8].try_into().unwrap());
            let dz = f32::from_le_bytes(raw[off + 8..off + 12].try_into().unwrap());
            let norm = (dx * dx + dy * dy + dz * dz).sqrt();
            if norm >= 0.01 {
                active_verts[ch] += 1;
                if norm > max_delta[ch] {
                    max_delta[ch] = norm;
                }
            }
        }
    }

    let mut out = Vec::new();
    for (ci, &cname) in MORPH_CHANNELS.iter().enumerate() {
        if active_verts[ci] == 0 {
            continue;
        }
        let (label, smile, eye, mouth, brow, gaze) = match cname {
            "A" | "I" | "U" | "E" | "O" => (format!("口型 {cname}"), 0.05, 0.0, 0.85, 0.0, 0.0),
            "M_Smile_L" | "M_Smile_R" => ("嘴角微笑".to_string(), 0.85, 0.0, 0.05, 0.0, 0.0),
            "M_Laugh" => ("開朗大笑".to_string(), 0.85, -0.5, 0.65, 0.0, 0.0),
            "E_Close" => ("閉眼 / 待機眨眼".to_string(), 0.0, 0.90, 0.0, 0.0, 0.0),
            "E_Smile_L" | "E_Smile_R" => ("眯眼笑眼".to_string(), 0.65, -0.90, 0.10, 0.0, 0.0),
            "B_Happy" => ("溫和喜悅眉".to_string(), 0.50, -0.20, 0.05, 0.0, 0.0),
            "B_Sad" => ("柔弱哀怨眉".to_string(), 0.0, 0.20, 0.10, -0.90, 0.0),
            "B_Anger" => ("慍怒傲嬌眉".to_string(), 0.0, 0.05, 0.05, 0.90, 0.0),
            "Pupil_L" => ("眼神向左凝視".to_string(), 0.0, 0.0, 0.0, 0.0, 0.85),
            "Pupil_R" => ("眼神向右凝視".to_string(), 0.0, 0.0, 0.0, 0.0, -0.85),
            _ => (cname.to_string(), 0.0, 0.0, 0.0, 0.0, 0.0),
        };
        out.push(serde_json::json!({
            "channel": cname,
            "label": label,
            "active_verts": active_verts[ci],
            "max_delta_cm": (max_delta[ci] * 100.0).round() / 100.0,
            "studio": {
                "blend": 0.90,
                "smile": smile,
                "eye": eye,
                "mouth": mouth,
                "brow": brow,
                "gaze": gaze
            }
        }));
    }
    out
}
