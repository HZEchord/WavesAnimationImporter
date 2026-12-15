use crate::fmodel_char::GlbReader;
use crate::math::{mat4_from_rt, mat4_mul, quat_to_mat3, Mat4, MAT4_IDENTITY};
use crate::retarget::MotionSource;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const MAX_FRAMES: usize = 18_000;

fn decode_base64_str(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in s.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => bail!("invalid base64 byte"),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn load_gltf_reader(path: &Path) -> Result<GlbReader> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "glb" {
        return GlbReader::load(path);
    }
    let raw = fs::read_to_string(path).with_context(|| format!("failed to read glTF {}", path.display()))?;
    let json: serde_json::Value = serde_json::from_str(&raw)?;
    let mut bin = Vec::new();
    if let Some(bufs) = json.get("buffers").and_then(|v| v.as_array()) {
        if let Some(uri) = bufs.first().and_then(|b| b.get("uri")).and_then(|u| u.as_str()) {
            if let Some(rest) = uri.strip_prefix("data:") {
                if let Some((_, b64)) = rest.split_once(";base64,") {
                    bin = decode_base64_str(b64)?;
                }
            } else {
                let rel = path.parent().unwrap_or_else(|| Path::new(".")).join(uri);
                bin = fs::read(&rel).with_context(|| format!("failed to read glTF buffer {}", rel.display()))?;
            }
        }
    }
    Ok(GlbReader { json, bin })
}

fn nlerp_quat(a: [f64; 4], mut b: [f64; 4], u: f64) -> [f64; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    let q = [
        a[0] + (b[0] - a[0]) * u,
        a[1] + (b[1] - a[1]) * u,
        a[2] + (b[2] - a[2]) * u,
        a[3] + (b[3] - a[3]) * u,
    ];
    let norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if norm > 1e-12 {
        [q[0] / norm, q[1] / norm, q[2] / norm, q[3] / norm]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

enum TrackKind {
    Translation,
    Rotation,
}

struct SamplerData {
    node: usize,
    kind: TrackKind,
    interpolation: String,
    times: Vec<f32>,
    values: Vec<f32>,
    stride: usize,
}

fn sample_vec(s: &SamplerData, t: f32) -> Vec<f64> {
    let n = s.times.len();
    if n == 0 {
        return Vec::new();
    }
    let is_cubic = s.interpolation == "CUBICSPLINE";
    let elem_stride = if is_cubic { s.stride * 3 } else { s.stride };
    let val_off = if is_cubic { s.stride } else { 0 };
    if t <= s.times[0] || n == 1 {
        return (0..s.stride)
            .map(|k| s.values.get(val_off + k).copied().unwrap_or(0.0) as f64)
            .collect();
    }
    if t >= s.times[n - 1] {
        let base = (n - 1) * elem_stride + val_off;
        return (0..s.stride)
            .map(|k| s.values.get(base + k).copied().unwrap_or(0.0) as f64)
            .collect();
    }
    let hi = s.times.partition_point(|&tv| tv < t).min(n - 1).max(1);
    let lo = hi - 1;
    if s.interpolation == "STEP" {
        let base = lo * elem_stride + val_off;
        return (0..s.stride)
            .map(|k| s.values.get(base + k).copied().unwrap_or(0.0) as f64)
            .collect();
    }
    let t0 = s.times[lo];
    let t1 = s.times[hi];
    let u = if (t1 - t0).abs() > 1e-6 {
        ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) as f64
    } else {
        0.0
    };
    let b0 = lo * elem_stride + val_off;
    let b1 = hi * elem_stride + val_off;
    if s.stride == 4 {
        let qa = [
            s.values[b0] as f64,
            s.values[b0 + 1] as f64,
            s.values[b0 + 2] as f64,
            s.values[b0 + 3] as f64,
        ];
        let qb = [
            s.values[b1] as f64,
            s.values[b1 + 1] as f64,
            s.values[b1 + 2] as f64,
            s.values[b1 + 3] as f64,
        ];
        nlerp_quat(qa, qb, u).to_vec()
    } else {
        (0..s.stride)
            .map(|k| {
                let a = s.values[b0 + k] as f64;
                let b = s.values[b1 + k] as f64;
                a + (b - a) * u
            })
            .collect()
    }
}

pub fn load_gltf_motions(path: &Path) -> Result<Vec<(Option<String>, MotionSource)>> {
    let reader = load_gltf_reader(path)?;
    let j = &reader.json;
    let nodes = j["nodes"]
        .as_array()
        .context("glTF / GLB 缺少 nodes 資料")?;
    let anims = j
        .get("animations")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .context("此 .glb / .gltf 檔案內沒有骨骼動畫（animations 為空）；匯入角色外觀請用「匯入 .glb…」按鈕")?;

    let n_nodes = nodes.len();
    let mut names = Vec::with_capacity(n_nodes);
    let mut parents = vec![-1i32; n_nodes];
    let mut rest_t = vec![[0.0_f64; 3]; n_nodes];
    let mut rest_q = vec![[0.0_f64, 0.0, 0.0, 1.0]; n_nodes];

    for (i, node) in nodes.iter().enumerate() {
        let nm = node
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Node_{i}"));
        names.push(nm);
        if let Some(ch) = node.get("children").and_then(|v| v.as_array()) {
            for c in ch {
                if let Some(ci) = c.as_u64().map(|v| v as usize).filter(|&v| v < n_nodes) {
                    parents[ci] = i as i32;
                }
            }
        }
        if let Some(tr) = node.get("translation").and_then(|v| v.as_array()) {
            if tr.len() == 3 {
                rest_t[i] = [
                    tr[0].as_f64().unwrap_or(0.0),
                    tr[1].as_f64().unwrap_or(0.0),
                    tr[2].as_f64().unwrap_or(0.0),
                ];
            }
        }
        if let Some(rt) = node.get("rotation").and_then(|v| v.as_array()) {
            if rt.len() == 4 {
                rest_q[i] = [
                    rt[0].as_f64().unwrap_or(0.0),
                    rt[1].as_f64().unwrap_or(0.0),
                    rt[2].as_f64().unwrap_or(0.0),
                    rt[3].as_f64().unwrap_or(1.0),
                ];
            }
        }
    }

    // Topological order so FK works regardless of glTF node index ordering
    let mut order = Vec::with_capacity(n_nodes);
    let mut placed = vec![false; n_nodes];
    while order.len() < n_nodes {
        let mut progressed = false;
        for i in 0..n_nodes {
            if placed[i] {
                continue;
            }
            let p = parents[i];
            if p < 0 || placed[p as usize] {
                placed[i] = true;
                order.push(i);
                progressed = true;
            }
        }
        if !progressed {
            for i in 0..n_nodes {
                if !placed[i] {
                    parents[i] = -1;
                    placed[i] = true;
                    order.push(i);
                }
            }
        }
    }

    let fk_pose = |trans: &[[f64; 3]], rots: &[[f64; 4]], scale: f64| -> Vec<Mat4> {
        let mut world = vec![MAT4_IDENTITY; n_nodes];
        for &i in &order {
            let local = mat4_from_rt(
                &quat_to_mat3(rots[i]),
                [trans[i][0] * scale, trans[i][1] * scale, trans[i][2] * scale],
            );
            let p = parents[i];
            world[i] = if p < 0 {
                local
            } else {
                mat4_mul(&world[p as usize], &local)
            };
        }
        world
    };

    let raw_rest = fk_pose(&rest_t, &rest_q, 1.0);
    let max_coord = raw_rest
        .iter()
        .map(|m| m[0][3].abs().max(m[1][3].abs()).max(m[2][3].abs()))
        .fold(0.0_f64, f64::max);
    let unit_scale: f64 = if max_coord > 0.0 && max_coord < 10.0 {
        100.0
    } else {
        1.0
    };
    let rest_world = if (unit_scale - 1.0_f64).abs() > 1e-6 {
        fk_pose(&rest_t, &rest_q, unit_scale)
    } else {
        raw_rest
    };

    let multi = anims.len() > 1;
    let fps = 30.0_f64;
    let mut out = Vec::new();

    for (aidx, anim) in anims.iter().enumerate() {
        let samplers = anim["samplers"].as_array().cloned().unwrap_or_default();
        let channels = anim["channels"].as_array().cloned().unwrap_or_default();
        let mut tracks = Vec::new();
        let mut max_time = 0.0_f32;

        for ch in channels {
            let Some(sidx) = ch.get("sampler").and_then(|v| v.as_u64()).map(|v| v as usize) else {
                continue;
            };
            let target = &ch["target"];
            let Some(node) = target.get("node").and_then(|v| v.as_u64()).map(|v| v as usize) else {
                continue;
            };
            if node >= n_nodes {
                continue;
            }
            let kind = match target.get("path").and_then(|v| v.as_str()).unwrap_or("") {
                "translation" => TrackKind::Translation,
                "rotation" => TrackKind::Rotation,
                _ => continue,
            };
            let Some(samp) = samplers.get(sidx) else {
                continue;
            };
            let Some(in_acc) = samp.get("input").and_then(|v| v.as_u64()).map(|v| v as usize) else {
                continue;
            };
            let Some(out_acc) = samp.get("output").and_then(|v| v.as_u64()).map(|v| v as usize) else {
                continue;
            };
            let (times, _, _) = reader.accessor_f32(in_acc)?;
            let (values, _, stride) = reader.accessor_f32(out_acc)?;
            if times.is_empty() {
                continue;
            }
            if let Some(&last_t) = times.last() {
                max_time = max_time.max(last_t);
            }
            let interp = samp
                .get("interpolation")
                .and_then(|v| v.as_str())
                .unwrap_or("LINEAR")
                .to_string();
            tracks.push(SamplerData {
                node,
                kind,
                interpolation: interp,
                times,
                values,
                stride,
            });
        }
        if tracks.is_empty() {
            continue;
        }
        let n_frames = ((max_time as f64 * fps).round() as usize + 1).clamp(1, MAX_FRAMES);
        let mut frames = Vec::with_capacity(n_frames);
        for f in 0..n_frames {
            let t = (f as f64 / fps) as f32;
            let mut ft = rest_t.clone();
            let mut fq = rest_q.clone();
            for tr in &tracks {
                let v = sample_vec(tr, t);
                match tr.kind {
                    TrackKind::Translation if v.len() >= 3 => ft[tr.node] = [v[0], v[1], v[2]],
                    TrackKind::Rotation if v.len() >= 4 => fq[tr.node] = [v[0], v[1], v[2], v[3]],
                    _ => {}
                }
            }
            frames.push(fk_pose(&ft, &fq, unit_scale));
        }
        let tag = if multi {
            let nm = anim
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Take{}", aidx + 1));
            Some(nm)
        } else {
            None
        };
        out.push((
            tag,
            MotionSource {
                names: names.clone(),
                parents: parents.clone(),
                rest: rest_world.clone(),
                frames,
                fps,
                morphs: HashMap::new(),
            },
        ));
    }

    if out.is_empty() {
        bail!("glTF / GLB 內找不到有效的位移或旋轉動畫軌道");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_glb_animation_loads_multi_clip() {
        let mut bin = Vec::<u8>::new();
        // times: [0.0, 0.5]
        let times_off = 0usize;
        for v in [0.0_f32, 0.5] {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        // rots clip 0: identity -> 15 deg Z
        let r0_off = bin.len();
        let a = (15.0_f32.to_radians() * 0.5).sin();
        let w = (15.0_f32.to_radians() * 0.5).cos();
        for q in [[0.0_f32, 0.0, 0.0, 1.0], [0.0, 0.0, a, w]] {
            for f in q {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        // rots clip 1: identity -> -20 deg X
        let r1_off = bin.len();
        let b = (-20.0_f32.to_radians() * 0.5).sin();
        let w1 = (-20.0_f32.to_radians() * 0.5).cos();
        for q in [[0.0_f32, 0.0, 0.0, 1.0], [b, 0.0, 0.0, w1]] {
            for f in q {
                bin.extend_from_slice(&f.to_le_bytes());
            }
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }

        let gltf = serde_json::json!({
            "asset": { "version": "2.0" },
            "nodes": [
                { "name": "Bip001Pelvis", "translation": [0.0, 0.9, 0.0], "children": [1] },
                { "name": "Bip001Spine", "translation": [0.0, 0.3, 0.0] }
            ],
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": times_off, "byteLength": 8 },
                { "buffer": 0, "byteOffset": r0_off, "byteLength": 32 },
                { "buffer": 0, "byteOffset": r1_off, "byteLength": 32 }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR" },
                { "bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4" },
                { "bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC4" }
            ],
            "animations": [
                {
                    "name": "DanceA",
                    "samplers": [{ "input": 0, "interpolation": "LINEAR", "output": 1 }],
                    "channels": [{ "sampler": 0, "target": { "node": 1, "path": "rotation" } }]
                },
                {
                    "name": "DanceB",
                    "samplers": [{ "input": 0, "interpolation": "LINEAR", "output": 2 }],
                    "channels": [{ "sampler": 0, "target": { "node": 1, "path": "rotation" } }]
                }
            ]
        });
        let mut jb = serde_json::to_vec(&gltf).unwrap();
        while jb.len() % 4 != 0 {
            jb.push(b' ');
        }
        let total_len = 12 + 8 + jb.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total_len);
        glb.extend_from_slice(&0x46546C67u32.to_le_bytes());
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total_len as u32).to_le_bytes());
        glb.extend_from_slice(&(jb.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&jb);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);

        let p = std::env::temp_dir().join(format!("wai_gltf_anim_test_{}.glb", std::process::id()));
        fs::write(&p, glb).unwrap();
        let takes = load_gltf_motions(&p).unwrap();
        let _ = fs::remove_file(&p);

        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0].0.as_deref(), Some("DanceA"));
        assert_eq!(takes[1].0.as_deref(), Some("DanceB"));
        assert_eq!(takes[0].1.names, vec!["Bip001Pelvis", "Bip001Spine"]);
        assert!(takes[0].1.frames.len() >= 15);
    }
}
