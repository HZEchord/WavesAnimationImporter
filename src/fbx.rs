use crate::math::Mat4;
use crate::retarget::MotionSource;
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const MAX_FRAMES: usize = 18_000;

#[inline]
fn ufbx_mat_to_mat4(m: &ufbx::Matrix) -> Mat4 {
    [
        [m.m00, m.m01, m.m02, m.m03],
        [m.m10, m.m11, m.m12, m.m13],
        [m.m20, m.m21, m.m22, m.m23],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn root_group_id(node: &ufbx::Node) -> u32 {
    let mut cur = node;
    while let Some(p) = cur.parent.as_deref() {
        if p.is_root {
            break;
        }
        cur = p;
    }
    cur.element.element_id
}

fn evaluate_stack(
    scene: &ufbx::Scene,
    stack: &ufbx::AnimStack,
    typed_ids: &[usize],
    names: &[String],
    parents: &[i32],
    rest: &[Mat4],
) -> Result<MotionSource> {
    let fps = if scene.settings.frames_per_second > 0.0 && scene.settings.frames_per_second.is_finite()
    {
        scene.settings.frames_per_second
    } else {
        30.0
    };
    let first = (stack.time_begin * fps).round() as i64;
    let last = (stack.time_end * fps).round() as i64;
    if last < first {
        bail!("FBX 動畫時間範圍無效");
    }
    let frame_count = (last - first + 1) as usize;
    if frame_count > MAX_FRAMES {
        bail!("動畫過長：{frame_count} 幀");
    }

    let n_bones = typed_ids.len();
    let mut frames = Vec::with_capacity(frame_count);
    for f in 0..frame_count {
        let t = (first + f as i64) as f64 / fps;
        let eval = ufbx::evaluate_scene(scene, &stack.anim, t, ufbx::EvaluateOpts::default())
            .map_err(|e| anyhow!("評估 FBX 動畫失敗：{}", e.description.as_ref()))?;
        let mut row = Vec::with_capacity(n_bones);
        for &tid in typed_ids {
            row.push(ufbx_mat_to_mat4(&eval.nodes[tid].node_to_world));
        }
        frames.push(row);
    }

    Ok(MotionSource {
        names: names.to_vec(),
        parents: parents.to_vec(),
        rest: rest.to_vec(),
        frames,
        fps,
        morphs: HashMap::new(),
    })
}

pub fn load_fbx_motions(path: &Path) -> Result<Vec<(Option<String>, MotionSource)>> {
    let bytes = fs::read(path).with_context(|| format!("failed to read FBX {}", path.display()))?;
    let opts = ufbx::LoadOpts {
        evaluate_skinning: false,
        evaluate_caches: false,
        ignore_geometry: true,
        ignore_embedded: true,
        ..Default::default()
    };
    let scene = ufbx::load_memory(&bytes, opts)
        .map_err(|e| anyhow!("讀取 FBX 失敗：{}", e.description.as_ref()))?;

    let mut bind_pose_map: HashMap<u32, Mat4> = HashMap::new();
    for pose in &scene.poses {
        if pose.is_bind_pose {
            for bp in &pose.bone_poses {
                bind_pose_map.insert(
                    bp.bone_node.element.element_id,
                    ufbx_mat_to_mat4(&bp.bone_to_world),
                );
            }
        }
    }

    let mut by_group: HashMap<u32, Vec<usize>> = HashMap::new();
    for (idx, node) in scene.nodes.iter().enumerate() {
        if node.is_root {
            continue;
        }
        if node.bone.is_some() || bind_pose_map.contains_key(&node.element.element_id) {
            by_group
                .entry(root_group_id(node))
                .or_default()
                .push(idx);
        }
    }

    let mut chosen_indices = by_group
        .into_values()
        .max_by_key(|v| v.len())
        .unwrap_or_default();

    if chosen_indices.is_empty() {
        for (idx, node) in scene.nodes.iter().enumerate() {
            if !node.is_root
                && node.mesh.is_none()
                && node.light.is_none()
                && node.camera.is_none()
            {
                chosen_indices.push(idx);
            }
        }
    }

    if chosen_indices.is_empty() {
        bail!("FBX 內沒有骨架");
    }

    let chosen_set: HashSet<u32> = chosen_indices
        .iter()
        .map(|&idx| scene.nodes[idx].element.element_id)
        .collect();

    let mut visited: HashSet<usize> = HashSet::new();
    let mut ordered_scene_indices: Vec<usize> = Vec::with_capacity(chosen_indices.len());
    let mut id_to_scene_idx: HashMap<u32, usize> = HashMap::new();
    for (i, node) in scene.nodes.iter().enumerate() {
        id_to_scene_idx.insert(node.element.element_id, i);
    }

    fn push_topo(
        idx: usize,
        nodes: &ufbx::RefList<ufbx::Node>,
        chosen_set: &HashSet<u32>,
        id_to_idx: &HashMap<u32, usize>,
        visited: &mut HashSet<usize>,
        out: &mut Vec<usize>,
    ) {
        if visited.contains(&idx) {
            return;
        }
        if let Some(p) = nodes[idx].parent.as_deref() {
            let pid = p.element.element_id;
            if chosen_set.contains(&pid) {
                if let Some(&pidx) = id_to_idx.get(&pid) {
                    push_topo(pidx, nodes, chosen_set, id_to_idx, visited, out);
                }
            }
        }
        visited.insert(idx);
        out.push(idx);
    }

    for &idx in &chosen_indices {
        push_topo(
            idx,
            &scene.nodes,
            &chosen_set,
            &id_to_scene_idx,
            &mut visited,
            &mut ordered_scene_indices,
        );
    }

    let mut id_to_out: HashMap<u32, i32> = HashMap::new();
    let n_bones = ordered_scene_indices.len();
    let mut names = Vec::with_capacity(n_bones);
    let mut parents = Vec::with_capacity(n_bones);
    let mut rest = Vec::with_capacity(n_bones);
    let mut typed_ids = Vec::with_capacity(n_bones);

    for (out_i, &scene_i) in ordered_scene_indices.iter().enumerate() {
        let node = &scene.nodes[scene_i];
        let eid = node.element.element_id;
        id_to_out.insert(eid, out_i as i32);
        names.push(node.element.name.as_ref().to_string());
        let parent_out = node
            .parent
            .as_deref()
            .and_then(|p| id_to_out.get(&p.element.element_id).copied())
            .unwrap_or(-1);
        parents.push(parent_out);
        let rmat = bind_pose_map
            .get(&eid)
            .copied()
            .unwrap_or_else(|| ufbx_mat_to_mat4(&node.node_to_world));
        rest.push(rmat);
        typed_ids.push(node.element.typed_id as usize);
    }

    if scene.anim_stacks.is_empty() {
        bail!("FBX 內沒有動畫");
    }

    let fps_est = if scene.settings.frames_per_second > 0.0 && scene.settings.frames_per_second.is_finite()
    {
        scene.settings.frames_per_second
    } else {
        30.0
    };
    let valid_stacks: Vec<&ufbx::AnimStack> = scene
        .anim_stacks
        .iter()
        .filter(|s| {
            !s.layers.is_empty()
                && (s.time_end * fps_est).round() >= (s.time_begin * fps_est).round()
        })
        .map(|s| &**s)
        .collect();

    let chosen_stacks: Vec<&ufbx::AnimStack> = if valid_stacks.is_empty() {
        vec![&scene.anim_stacks[0]]
    } else {
        valid_stacks
    };

    let multi = chosen_stacks.len() > 1;
    let mut out = Vec::with_capacity(chosen_stacks.len());
    for (idx, stack) in chosen_stacks.into_iter().enumerate() {
        let ms = evaluate_stack(&scene, stack, &typed_ids, &names, &parents, &rest)?;
        let tag = if multi {
            let sname = stack.element.name.as_ref().trim();
            if sname.is_empty() {
                Some(format!("Take {}", idx + 1))
            } else {
                Some(sname.to_string())
            }
        } else {
            None
        };
        out.push((tag, ms));
    }
    Ok(out)
}

pub fn load_fbx_motion(path: &Path) -> Result<MotionSource> {
    let stacks = load_fbx_motions(path)?;
    stacks
        .into_iter()
        .max_by_key(|(_, ms)| ms.frames.len())
        .map(|(_, ms)| ms)
        .context("FBX 內沒有動畫")
}
