use crate::embedded;
use crate::math::{
    mat3_mul, mat3_to_quat, mat3_transpose, mat4_from_rt, mat4_inv_affine, mat4_mul, mat4_rot,
    mat4_trans, quat_to_mat3, rotations_about, unwrap_angles, vec3_dot, vec3_normalize,
    vec3_sub, Mat4, MAT4_IDENTITY,
};
use crate::physics;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const FORMAT_NAME: &str = "wuwa-body-animation";
pub const MAX_FRAMES: usize = 18_000;
pub const DRIVEN_PREFIX: &str = "Bip001";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BoneJson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    pub name: String,
    pub parent: i32,
    pub bind_matrix_cm: [[f64; 4]; 3],
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SectionDef {
    pub section: usize,
    #[serde(default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_kind: Option<String>,
    pub material: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend_mode: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// True when `opacity` came from the mod's CustomShader blend state.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opacity_from_blend: bool,
    pub first_index: usize,
    pub index_count: usize,
    #[serde(default)]
    pub vertex_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ue4_base_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ue4_bone_map: Vec<usize>,
    pub local_to_skeleton: BTreeMap<String, usize>,
    #[serde(default)]
    pub textures: HashMap<String, String>,
    /// Runtime 3DMigoto condition that must be true before this piece is drawn.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub show_if: String,
    /// Texture swaps driven by wardrobe vars, applied after the default bind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dyes: Vec<SectionDye>,
    /// Original WWMI draw range, used to match wardrobe metadata after packing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wwmi_first_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wwmi_index_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wwmi_base_vertex: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct SectionDye {
    pub cond: String,
    pub role: String,
    pub file: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PropDef {
    pub name: String,
    pub vb0_hash: String,
    pub socket_bone: String,
    pub bone_count: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PropsFile {
    #[serde(default)]
    pub props: Vec<PropDef>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ColliderDef {
    pub bone: String,
    pub a: [f64; 3],
    pub b: [f64; 3],
    pub radius: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CollidersFile {
    #[serde(default)]
    pub colliders: Vec<ColliderDef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BoneMapJson {
    pub vb0_hash: String,
    pub bones: Vec<BoneJson>,
    pub sections: Vec<SectionDef>,
    #[serde(default)]
    pub custom_mesh: bool,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub mesh_dir: String,
    #[serde(default)]
    pub shared_skin_dds: String,
    #[serde(default)]
    pub props: Vec<PropDef>,
    #[serde(default)]
    pub colliders: Vec<ColliderDef>,
}

#[derive(Debug, Clone)]
pub struct PropBinding {
    pub name: String,
    pub vb0_hash: String,
    pub socket_bone: String,
    pub bone_count: usize,
    pub socket: usize,
    pub anchor: usize,
}

#[derive(Debug, Clone)]
pub struct Skeleton {
    pub names: Vec<String>,
    pub parents: Vec<i32>,
    pub index: HashMap<String, usize>,
    pub bind: Vec<Mat4>,
    pub inv_bind: Vec<Mat4>,
    pub local_bind: Vec<Mat4>,
    pub sections: Vec<SectionDef>,
    pub vb0_hash: String,
    pub custom_mesh: bool,
    pub host_id: String,
    pub shared_skin_dds: String,
    pub mesh_dir: Option<PathBuf>,
    pub props: Vec<PropBinding>,
    pub colliders: Vec<ColliderDef>,
    pub spring_exclude: HashSet<String>,
    pub anchor_slots: HashMap<usize, usize>,
    pub hair_strength: f64,
    pub cloth_strength: f64,
    pub keep_back_hair_behind: bool,
    pub extra_world_capsules: Vec<Vec<([f64; 3], [f64; 3], f64)>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Track {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<Vec<[f64; 4]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<Vec<[f64; 3]>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Clip {
    pub format: String,
    pub version: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_fps")]
    pub fps: f64,
    #[serde(rename = "loop", default = "default_true")]
    pub loop_anim: bool,
    pub frame_count: usize,
    #[serde(default)]
    pub tracks: HashMap<String, Track>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub morphs: HashMap<String, Vec<f32>>,
    #[serde(skip)]
    pub gaze_yaw: Option<Vec<f32>>,
    #[serde(skip)]
    pub gentle_smile: f32,
}

fn default_fps() -> f64 {
    30.0
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
struct RawClipJson {
    #[serde(default)]
    format: String,
    #[serde(default)]
    version: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_fps")]
    fps: f64,
    #[serde(rename = "loop", default = "default_true")]
    loop_anim: bool,
    frame_count: usize,
    #[serde(default)]
    tracks: HashMap<String, Track>,
    #[serde(default)]
    morphs: Option<HashMap<String, Vec<f64>>>,
}

impl Clip {
    pub fn load_file(path: &Path, skeleton: Option<&Skeleton>) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read clip {}", path.display()))?;
        let default_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip");
        Self::from_json_str(&raw, skeleton, default_name)
    }

    pub fn from_json_str(raw: &str, _skeleton: Option<&Skeleton>, default_name: &str) -> Result<Self> {
        let parsed: RawClipJson = serde_json::from_str(raw).context("failed to parse clip JSON")?;
        if parsed.format != FORMAT_NAME || parsed.version != 1 {
            bail!("不是 {} v1 檔案", FORMAT_NAME);
        }
        if !(1.0..=120.0).contains(&parsed.fps) || !parsed.fps.is_finite() {
            bail!("fps 必須在 1 到 120 之間");
        }
        if parsed.frame_count < 1 || parsed.frame_count > MAX_FRAMES {
            bail!("frame_count 必須在 1 到 {} 之間", MAX_FRAMES);
        }
        for (name, tr) in &parsed.tracks {
            if let Some(rot) = &tr.rotation {
                if rot.len() != parsed.frame_count {
                    bail!("{name}.rotation 幀數與 frame_count 不符");
                }
                for q in rot {
                    if !q.iter().all(|v| v.is_finite()) {
                        bail!("{name}.rotation 含非有限數值");
                    }
                    let n2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
                    if n2 < 1e-12 {
                        bail!("{name}.rotation 含零長度四元數");
                    }
                }
            }
            if let Some(trans) = &tr.translation {
                if trans.len() != parsed.frame_count {
                    bail!("{name}.translation 幀數與 frame_count 不符");
                }
                for t in trans {
                    if !t.iter().all(|v| v.is_finite()) {
                        bail!("{name}.translation 含非有限數值");
                    }
                }
            }
        }
        let mut morphs = HashMap::new();
        if let Some(raw_m) = parsed.morphs {
            for (ch, vals) in raw_m {
                if vals.len() == parsed.frame_count && vals.iter().all(|v| v.is_finite()) {
                    let clean: Vec<f32> = vals
                        .into_iter()
                        .map(|v| ((v.clamp(0.0, 1.0) * 10000.0).round() / 10000.0) as f32)
                        .collect();
                    morphs.insert(ch, clean);
                }
            }
        }
        Ok(Self {
            format: parsed.format,
            version: parsed.version,
            name: parsed.name.unwrap_or_else(|| default_name.to_string()),
            fps: parsed.fps,
            loop_anim: parsed.loop_anim,
            frame_count: parsed.frame_count,
            tracks: parsed.tracks,
            morphs,
            gaze_yaw: None,
            gentle_smile: 0.0,
        })
    }

    pub fn to_json_string(&self) -> Result<String> {
        serde_json::to_string(self).context("failed to serialize clip JSON")
    }
}

impl Skeleton {
    pub fn from_bone_map(mut bm: BoneMapJson, map_path: Option<&Path>) -> Result<Self> {
        let n = bm.bones.len();
        let mut names = Vec::with_capacity(n);
        let mut parents = Vec::with_capacity(n);
        let mut index = HashMap::with_capacity(n);
        let mut bind = vec![MAT4_IDENTITY; n];

        for (i, b) in bm.bones.iter().enumerate() {
            if b.parent >= i as i32 {
                bail!("骨架順序必須父骨在前");
            }
            names.push(b.name.clone());
            parents.push(b.parent);
            index.insert(b.name.clone(), i);
            for r in 0..3 {
                bind[i][r] = b.bind_matrix_cm[r];
            }
        }

        let inv_bind: Vec<Mat4> = bind.iter().map(mat4_inv_affine).collect();
        let mut local_bind = Vec::with_capacity(n);
        for i in 0..n {
            let p = parents[i];
            if p < 0 {
                local_bind.push(bind[i]);
            } else {
                local_bind.push(mat4_mul(&inv_bind[p as usize], &bind[i]));
            }
        }

        let mesh_dir = if bm.custom_mesh && !bm.mesh_dir.is_empty() {
            map_path.and_then(|mp| mp.parent().map(|par| par.join(&bm.mesh_dir)))
        } else {
            None
        };

        let mut sk = Self {
            names,
            parents,
            index,
            bind,
            inv_bind,
            local_bind,
            sections: std::mem::take(&mut bm.sections),
            vb0_hash: std::mem::take(&mut bm.vb0_hash),
            custom_mesh: bm.custom_mesh,
            host_id: std::mem::take(&mut bm.host),
            shared_skin_dds: std::mem::take(&mut bm.shared_skin_dds),
            mesh_dir,
            props: Vec::new(),
            colliders: Vec::new(),
            spring_exclude: HashSet::new(),
            anchor_slots: HashMap::new(),
            hair_strength: 1.0,
            cloth_strength: 1.0,
            keep_back_hair_behind: true,
            extra_world_capsules: Vec::new(),
        };

        if !sk.custom_mesh {
            for prop in bm.props {
                if let Some(&socket) = sk.index.get(&prop.socket_bone) {
                    let anchor = if sk.names[socket].starts_with(DRIVEN_PREFIX) {
                        socket as i32
                    } else {
                        sk.anchor_of(socket)
                    };
                    if anchor >= 0 {
                        let a_idx = anchor as usize;
                        let next_slot = sk.anchor_slots.len();
                        sk.anchor_slots.entry(a_idx).or_insert(next_slot);
                        sk.props.push(PropBinding {
                            name: prop.name,
                            vb0_hash: prop.vb0_hash,
                            socket_bone: prop.socket_bone,
                            bone_count: prop.bone_count,
                            socket,
                            anchor: a_idx,
                        });
                    }
                }
            }
        }

        sk.colliders = bm
            .colliders
            .into_iter()
            .filter(|c| sk.index.contains_key(&c.bone))
            .collect();

        if sk.custom_mesh {
            align_shifted_lower_leg_bind_bones(&mut sk);
            if let Some(dir) = sk.mesh_dir.as_deref() {
                crate::fmodel_char::neutralize_false_native_section_opacity(&mut sk.sections, dir);
            }
        }

        Ok(sk)
    }

    pub fn load_builtin(id: &str) -> Result<Self> {
        let Some((map_str, col_str, props_str)) = embedded::builtin_skeleton_jsons(id)? else {
            bail!("未知內建骨架：{id}");
        };
        let mut bm: BoneMapJson =
            serde_json::from_str(&map_str).with_context(|| format!("failed to parse {id} map"))?;
        if !props_str.is_empty() {
            let pf: PropsFile = serde_json::from_str(&props_str)?;
            bm.props = pf.props;
        }
        if !col_str.is_empty() {
            let cf: CollidersFile = serde_json::from_str(&col_str)?;
            bm.colliders = cf.colliders;
        }
        Self::from_bone_map(bm, None)
    }

    pub fn load_file(path: &Path) -> Result<Self> {
        let _ = crate::wwmi_mod_import::ensure_ryu_phallus_rig_at_map(path);
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read skeleton {}", path.display()))?;
        let mut bm: BoneMapJson = serde_json::from_str(&raw)?;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let props_path = path.with_file_name(format!("{stem}.props.json"));
        if props_path.is_file() {
            let pf: PropsFile = serde_json::from_str(&fs::read_to_string(&props_path)?)?;
            bm.props = pf.props;
        }
        let col_path = path.with_file_name(format!("{stem}.colliders.json"));
        if col_path.is_file() {
            let cf: CollidersFile = serde_json::from_str(&fs::read_to_string(&col_path)?)?;
            bm.colliders = cf.colliders;
        }
        Self::from_bone_map(bm, Some(path))
    }

    pub fn load_any(spec: &str) -> Result<Self> {
        if embedded::builtin_skeleton_jsons(spec)?.is_some() {
            return Self::load_builtin(spec);
        }
        Self::load_file(Path::new(spec))
    }

    pub fn anchor_of(&self, bone: usize) -> i32 {
        let mut p = self.parents[bone];
        while p >= 0 && !self.names[p as usize].starts_with(DRIVEN_PREFIX) {
            p = self.parents[p as usize];
        }
        p
    }

    pub fn fk(&self, local: &[Vec<Mat4>]) -> Vec<Vec<Mat4>> {
        let frames = local.len();
        let n = self.names.len();
        let mut world = vec![vec![MAT4_IDENTITY; n]; frames];
        for f in 0..frames {
            for i in 0..n {
                let p = self.parents[i];
                if p < 0 {
                    world[f][i] = local[f][i];
                } else {
                    world[f][i] = mat4_mul(&world[f][p as usize], &local[f][i]);
                }
            }
        }
        world
    }

    pub fn locals_from_clip(&self, clip: &Clip) -> Vec<Vec<Mat4>> {
        self.locals_from_clip_with_offsets(clip, None)
    }

    /// The character's own right / up / forward axes in model space, as matrix columns.
    pub fn body_axes(&self) -> crate::math::Mat3 {
        let need = ["Bip001Pelvis", "Bip001Head", "Bip001LThigh", "Bip001RThigh"];
        let pos: HashMap<String, crate::math::Vec3> = need
            .iter()
            .chain(&["Bip001LFoot", "Bip001LToe0"])
            .filter_map(|&n| Some((n.to_string(), mat4_trans(&self.bind[*self.index.get(n)?]))))
            .collect();
        if need.iter().all(|&n| pos.contains_key(n)) {
            crate::retarget::body_basis(&pos)
        } else {
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        }
    }

    /// Offsets are degrees of pitch (about the character's right axis), yaw (up) and roll
    /// (forward). Bones have arbitrary local axes, so the turn is carried over through the
    /// bind pose to make the same slider mean the same thing on every bone.
    pub fn apply_bone_rot_offsets(
        &self,
        local: &mut [Vec<Mat4>],
        offsets: &BTreeMap<String, [f64; 3]>,
    ) {
        if offsets.is_empty() || local.is_empty() {
            return;
        }
        let axes = self.body_axes();
        for (bname, &[rx_d, ry_d, rz_d]) in offsets {
            if rx_d.abs() + ry_d.abs() + rz_d.abs() < 1e-4 {
                continue;
            }
            let Some(&bi) = self.index.get(bname) else {
                continue;
            };
            let (sx, cx) = rx_d.to_radians().sin_cos();
            let (sy, cy) = ry_d.to_radians().sin_cos();
            let (sz, cz) = rz_d.to_radians().sin_cos();
            let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
            let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
            let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
            let r_body = mat3_mul(&rz, &mat3_mul(&ry, &rx));
            // body axes as seen from the bone in its bind pose
            let to_bone = mat3_mul(&mat3_transpose(&mat4_rot(&self.bind[bi])), &axes);
            let r_off = mat3_mul(&to_bone, &mat3_mul(&r_body, &mat3_transpose(&to_bone)));
            for frame in local.iter_mut() {
                let cur_r = mat4_rot(&frame[bi]);
                let new_r = mat3_mul(&cur_r, &r_off);
                let tr = mat4_trans(&frame[bi]);
                frame[bi] = mat4_from_rt(&new_r, tr);
            }
        }
    }

    pub fn locals_from_clip_with_offsets(
        &self,
        clip: &Clip,
        offsets: Option<&BTreeMap<String, [f64; 3]>>,
    ) -> Vec<Vec<Mat4>> {
        let frames = clip.frame_count;
        let mut local = vec![self.local_bind.clone(); frames];
        let mut keyed = HashSet::new();

        for (name, track) in &clip.tracks {
            let Some(&idx) = self.index.get(name) else {
                continue;
            };
            if let Some(rots) = &track.rotation {
                keyed.insert(name.as_str());
                for (f, q) in rots.iter().enumerate() {
                    let r = quat_to_mat3(*q);
                    for row in 0..3 {
                        for col in 0..3 {
                            local[f][idx][row][col] = r[row][col];
                        }
                    }
                }
            }
            if let Some(trans) = &track.translation {
                for (f, t) in trans.iter().enumerate() {
                    local[f][idx][0][3] = t[0];
                    local[f][idx][1][3] = t[1];
                    local[f][idx][2][3] = t[2];
                }
            }
        }

        if let Some(off) = offsets {
            self.apply_bone_rot_offsets(&mut local, off);
        }
        apply_twist_bones(self, &mut local, &keyed);
        apply_corrective_knee_bones(self, &mut local, &keyed);
        local
    }

    pub fn skin_matrices(&self, clip: &Clip, spring: bool) -> Vec<Vec<Mat4>> {
        self.skin_matrices_with_offsets(clip, spring, None)
    }

    pub fn skin_matrices_with_offsets(
        &self,
        clip: &Clip,
        spring: bool,
        offsets: Option<&BTreeMap<String, [f64; 3]>>,
    ) -> Vec<Vec<Mat4>> {
        let local = self.locals_from_clip_with_offsets(clip, offsets);
        let mut world = self.fk(&local);
        if spring && clip.frame_count > 1 {
            physics::simulate_springs(self, &mut world, clip.fps, clip.loop_anim, true);
        }
        let frames = world.len();
        let n = self.names.len();
        let mut skin = vec![vec![MAT4_IDENTITY; n]; frames];
        for f in 0..frames {
            for i in 0..n {
                skin[f][i] = mat4_mul(&world[f][i], &self.inv_bind[i]);
            }
        }
        skin
    }
}

enum TwistKind {
    Counter,
    Follow,
}

struct TwistRule {
    kind: TwistKind,
    driver: &'static str,
    other: &'static str,
    chain: &'static [(&'static str, f64)],
}

const TWIST_RULES: &[TwistRule] = &[
    TwistRule {
        kind: TwistKind::Counter,
        driver: "Bip001{s}UpperArm",
        other: "Bip001{s}Forearm",
        chain: &[
            ("Bip001{s}UpArmTwist", -0.85),
            ("Bip001{s}UpArmTwist1", -0.55),
            ("Bip001{s}UpArmTwist2", -0.30),
        ],
    },
    TwistRule {
        kind: TwistKind::Counter,
        driver: "Bip001{s}Thigh",
        other: "Bip001{s}Calf",
        chain: &[
            ("Bip001{s}ThighTwist", -0.85),
            ("Bip001{s}ThighTwist1", -0.45),
        ],
    },
    TwistRule {
        kind: TwistKind::Follow,
        driver: "Bip001{s}Hand",
        other: "Bip001{s}Forearm",
        chain: &[
            ("Bip001{s}ForeTwist", 0.50),
            ("Bip001{s}ForeTwist1", 0.85),
        ],
    },
    TwistRule {
        kind: TwistKind::Follow,
        driver: "Bip001{s}Foot",
        other: "Bip001{s}Calf",
        chain: &[("Bip001_{s}_CalfTwist", 0.50)],
    },
];

fn find_bone_flexible(skeleton: &Skeleton, name: &str) -> Option<usize> {
    if let Some(&idx) = skeleton.index.get(name) {
        return Some(idx);
    }
    let norm: String = name
        .chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect();
    skeleton.names.iter().position(|cand| {
        cand.chars()
            .filter(|c| *c != '_')
            .flat_map(char::to_lowercase)
            .eq(norm.chars())
    })
}

fn apply_twist_bones(skeleton: &Skeleton, local: &mut [Vec<Mat4>], keyed: &HashSet<&str>) {
    let frames = local.len();
    for rule in TWIST_RULES {
        for side in ["L", "R"] {
            let driver = rule.driver.replace("{s}", side);
            let other = rule.other.replace("{s}", side);
            let (Some(d), Some(o)) = (
                find_bone_flexible(skeleton, &driver),
                find_bone_flexible(skeleton, &other),
            ) else {
                continue;
            };
            let chain: Vec<(usize, f64)> = rule
                .chain
                .iter()
                .filter_map(|(tpl, frac)| {
                    let wanted = tpl.replace("{s}", side);
                    let idx = find_bone_flexible(skeleton, &wanted)?;
                    (!keyed.contains(skeleton.names[idx].as_str())).then_some((idx, *frac))
                })
                .collect();
            if chain.is_empty() {
                continue;
            }

            let l0 = mat4_rot(&skeleton.local_bind[d]);
            let l0_t = mat3_transpose(&l0);
            let (segment, axis_world) = match rule.kind {
                TwistKind::Counter => (
                    d,
                    vec3_sub(mat4_trans(&skeleton.bind[o]), mat4_trans(&skeleton.bind[d])),
                ),
                TwistKind::Follow => (
                    o,
                    vec3_sub(mat4_trans(&skeleton.bind[d]), mat4_trans(&skeleton.bind[o])),
                ),
            };
            let seg_bind_rot_t = mat3_transpose(&mat4_rot(&skeleton.bind[segment]));
            let axis = vec3_normalize(crate::math::mat3_mul_vec3(&seg_bind_rot_t, axis_world));

            let mut phi = Vec::with_capacity(frames);
            for f in 0..frames {
                let ld = mat4_rot(&local[f][d]);
                let rel = match rule.kind {
                    TwistKind::Counter => mat3_mul(&l0_t, &ld),
                    TwistKind::Follow => mat3_mul(&ld, &l0_t),
                };
                let mut q = mat3_to_quat(&rel);
                if q[3] < 0.0 {
                    q = [-q[0], -q[1], -q[2], -q[3]];
                }
                let proj = vec3_dot([q[0], q[1], q[2]], axis);
                phi.push(2.0 * proj.atan2(q[3]));
            }
            unwrap_angles(&mut phi);

            let mut applied: HashMap<usize, Vec<f64>> = HashMap::new();
            applied.insert(segment, vec![0.0; frames]);

            for (j, fraction) in chain {
                let parent = skeleton.parents[j];
                if parent < 0 {
                    continue;
                }
                let p_idx = parent as usize;
                let mut cur_p = p_idx;
                let parent_applied = loop {
                    if let Some(pa) = applied.get(&cur_p) {
                        break Some(pa.clone());
                    }
                    let gp = skeleton.parents[cur_p];
                    if gp < 0 {
                        break None;
                    }
                    // Walk through unkeyed zero-offset sub-pivots (e.g. Bip001_L_Calf -> Bip001LCalf)
                    if keyed.contains(skeleton.names[cur_p].as_str())
                        || crate::math::vec3_norm(mat4_trans(&skeleton.local_bind[cur_p])) > 0.5
                    {
                        break None;
                    }
                    cur_p = gp as usize;
                };
                let Some(parent_applied) = parent_applied else {
                    continue;
                };
                let p_bind_rot_t = mat3_transpose(&mat4_rot(&skeleton.bind[p_idx]));
                let axis_in_parent = crate::math::mat3_mul_vec3(&p_bind_rot_t, axis_world);
                let lb_rot = mat4_rot(&skeleton.local_bind[j]);
                let mut want = Vec::with_capacity(frames);

                for f in 0..frames {
                    let w = fraction * phi[f];
                    want.push(w);
                    let delta = w - parent_applied[f];
                    let r_delta = rotations_about(axis_in_parent, delta);
                    let final_r = mat3_mul(&r_delta, &lb_rot);
                    let trans = mat4_trans(&local[f][j]);
                    local[f][j] = mat4_from_rt(&final_r, trans);
                }
                applied.insert(j, want);
            }
        }
    }
}

/// Drive Wuthering Waves UE4 corrective knee helper bones (`Bip001_{L,R}_Knee_{F,B}`) at half
/// the calf flexion angle so deep 90°–130° knee bends preserve patella roundness and avoid
/// LBS inward collapse.
fn apply_corrective_knee_bones(
    skeleton: &Skeleton,
    local: &mut [Vec<Mat4>],
    keyed: &HashSet<&str>,
) {
    let frames = local.len();
    for side in ["L", "R"] {
        let Some(thigh_i) = find_bone_flexible(skeleton, &format!("Bip001{side}Thigh")) else {
            continue;
        };
        let Some(calf_i) = find_bone_flexible(skeleton, &format!("Bip001{side}Calf")) else {
            continue;
        };
        let helpers: Vec<usize> = [
            format!("Bip001_{side}_Knee_F"),
            format!("Bip001_{side}_Knee_B"),
        ]
        .into_iter()
        .filter_map(|n| find_bone_flexible(skeleton, &n))
        .filter(|&idx| !keyed.contains(skeleton.names[idx].as_str()))
        .collect();
        if helpers.is_empty() {
            continue;
        }

        let lc0 = mat4_rot(&skeleton.local_bind[calf_i]);
        let lc0_t = mat3_transpose(&lc0);

        for kj in helpers {
            let p = skeleton.parents[kj];
            if p < 0 {
                continue;
            }
            let p_idx = p as usize;
            let lb_k = mat4_rot(&skeleton.local_bind[kj]);
            // Walk through zero-offset intermediate parent if needed (e.g. Bip001_L_Calf -> Bip001LCalf)
            let is_calf_child = p_idx == calf_i
                || (skeleton.parents[p_idx] == calf_i as i32
                    && !keyed.contains(skeleton.names[p_idx].as_str()));
            let is_thigh_child = p_idx == thigh_i;
            if !is_calf_child && !is_thigh_child {
                continue;
            }

            for f in 0..frames {
                let lc = mat4_rot(&local[f][calf_i]);
                let r_rel = if is_calf_child {
                    // Counter-rotate halfway from current Calf back toward bind Calf (Thigh space)
                    mat3_mul(&mat3_transpose(&lc), &lc0)
                } else {
                    // Rotate halfway from bind Calf toward current Calf in Thigh space
                    let rel_c = mat3_mul(&lc0_t, &lc);
                    mat3_mul(&lc0, &mat3_mul(&rel_c, &lc0_t))
                };
                let mut q = mat3_to_quat(&r_rel);
                if q[3] < 0.0 {
                    q = [-q[0], -q[1], -q[2], -q[3]];
                }
                // Exact half-angle quaternion: normalize(q + identity)
                let qw = q[3] + 1.0;
                let qn = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + qw * qw).sqrt();
                let q_half = if qn > 1e-9 {
                    [q[0] / qn, q[1] / qn, q[2] / qn, qw / qn]
                } else {
                    [0.0, 0.0, 0.0, 1.0]
                };
                let r_half = quat_to_mat3(q_half);
                let final_r = mat3_mul(&r_half, &lb_k);
                let trans = mat4_trans(&local[f][kj]);
                local[f][kj] = mat4_from_rt(&final_r, trans);
            }
        }
    }
}

/// Auto-centers shifted lower-leg bind bones (`Bip001{L,R}Calf`, `Knee_{F,B}`, `CalfTwist`,
/// `Foot` and foot descendants) onto the actual sculpted mesh centerline when a custom WWMI mod
/// (such as shortened/resculpted body mods) sits `>= 1.5 cm` off the scaled base skeleton in Y.
/// Leaves properly centered models (`< 1.5 cm`) 100% untouched and keeps bind-pose skinning exact.
fn align_shifted_lower_leg_bind_bones(sk: &mut Skeleton) {
    let Some(ref mesh_dir) = sk.mesh_dir else {
        return;
    };
    let Ok(pos_raw) = fs::read(mesh_dir.join("Position.buf")) else {
        return;
    };
    let Ok(idx_raw) = fs::read(mesh_dir.join("Index.buf")) else {
        return;
    };
    let nv = pos_raw.len() / 12;
    if nv == 0 || idx_raw.len() < 12 {
        return;
    }

    // Gather vertices belonging to non-hair/non-face body/leg sections.
    let mut use_v = vec![false; nv];
    let total_idx = idx_raw.len() / 4;
    for sec in &sk.sections {
        if matches!(
            sec.kind.as_str(),
            "hair" | "bangs" | "face" | "eye" | "star" | "fur" | "hidden"
        ) {
            continue;
        }
        let end = (sec.first_index + sec.index_count).min(total_idx);
        for k in sec.first_index.min(end)..end {
            let vi = u32::from_le_bytes(idx_raw[k * 4..k * 4 + 4].try_into().unwrap()) as usize;
            if vi < nv {
                use_v[vi] = true;
            }
        }
    }

    let read_pt = |vi: usize| -> [f64; 3] {
        let o = vi * 12;
        [
            f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()) as f64,
            f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()) as f64,
            f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()) as f64,
        ]
    };

    let mut shifts: HashMap<usize, f64> = HashMap::new();

    for side in ["L", "R"] {
        let (Some(&calf_i), Some(&foot_i)) = (
            sk.index.get(&format!("Bip001{side}Calf")),
            sk.index.get(&format!("Bip001{side}Foot")),
        ) else {
            continue;
        };
        let kp = mat4_trans(&sk.bind[calf_i]);
        let fp = mat4_trans(&sk.bind[foot_i]);

        let sample_y_mid = |bx: f64, bz: f64| -> Option<f64> {
            let mut ymin = f64::INFINITY;
            let mut ymax = f64::NEG_INFINITY;
            let mut cnt = 0usize;
            for (vi, &ok) in use_v.iter().enumerate() {
                if !ok {
                    continue;
                }
                let p = read_pt(vi);
                if (p[2] - bz).abs() < 2.0 && (p[0] - bx).abs() < 6.0 {
                    ymin = ymin.min(p[1]);
                    ymax = ymax.max(p[1]);
                    cnt += 1;
                }
            }
            if cnt >= 6 {
                Some(0.5 * (ymin + ymax))
            } else {
                None
            }
        };

        let (Some(ky_mesh), Some(fy_mesh)) =
            (sample_y_mid(kp[0], kp[2]), sample_y_mid(fp[0], fp[2]))
        else {
            continue;
        };
        let dy_knee = (ky_mesh - kp[1]).clamp(-6.0, 6.0);
        let dy_foot = (fy_mesh - fp[1]).clamp(-6.0, 6.0);
        if dy_knee.abs() < 1.5 || dy_foot.abs() < 1.8 || (dy_knee * dy_foot) <= 0.0 {
            continue;
        }

        // Shift knee/calf pivot bones by `dy_knee`, mid-calf twist by average, foot & descendants by `dy_foot`.
        shifts.insert(calf_i, dy_knee);
        for nm in [
            format!("Bip001_{side}_Calf"),
            format!("Bip001_{side}_Knee_F"),
            format!("Bip001_{side}_Knee_B"),
        ] {
            if let Some(&bi) = sk.index.get(&nm) {
                shifts.insert(bi, dy_knee);
            }
        }
        if let Some(&tw_i) = sk.index.get(&format!("Bip001_{side}_CalfTwist")) {
            shifts.insert(tw_i, 0.5 * (dy_knee + dy_foot));
        }
        shifts.insert(foot_i, dy_foot);
        // Propagate `dy_foot` to every descendant of `Bip001{side}Foot` (toes, heels, etc.).
        for bi in 0..sk.names.len() {
            if bi == foot_i {
                continue;
            }
            let mut cur = sk.parents[bi];
            while cur >= 0 {
                if cur as usize == foot_i {
                    shifts.insert(bi, dy_foot);
                    break;
                }
                cur = sk.parents[cur as usize];
            }
        }
    }

    if shifts.is_empty() {
        return;
    }

    for (&bi, &dy) in &shifts {
        sk.bind[bi][1][3] += dy;
    }
    let n = sk.bind.len();
    for i in 0..n {
        sk.inv_bind[i] = mat4_inv_affine(&sk.bind[i]);
    }
    for i in 0..n {
        let p = sk.parents[i];
        sk.local_bind[i] = if p < 0 {
            sk.bind[i]
        } else {
            mat4_mul(&sk.inv_bind[p as usize], &sk.bind[i])
        };
    }
    crate::diag::info(
        "RIG",
        &format!("auto-centered {} shifted lower-leg bind bone(s) onto mesh centerline", shifts.len()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_rot_offset_rotates_target_bone() {
        let sk = Skeleton::load_builtin("rover_male").unwrap();
        let clip = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "test".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 1,
            tracks: HashMap::new(),
            morphs: HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let mut offsets = BTreeMap::new();
        offsets.insert("Bip001Head".to_string(), [0.0, 0.0, 30.0]);
        let local_base = sk.locals_from_clip_with_offsets(&clip, None);
        let local_rot = sk.locals_from_clip_with_offsets(&clip, Some(&offsets));
        let hi = sk.index["Bip001Head"];
        let diff = (local_base[0][hi][0][0] - local_rot[0][hi][0][0]).abs()
            + (local_base[0][hi][0][1] - local_rot[0][hi][0][1]).abs();
        assert!(diff > 0.1, "expected 30 deg rotation on Bip001Head");

        // Pitch turns about the character's right axis whatever the bone's own axes are.
        let axes = sk.body_axes();
        let right = [axes[0][0], axes[1][0], axes[2][0]];
        for bone in ["Bip001LFoot", "Bip001RUpperArm", "Bip001Head"] {
            let off = BTreeMap::from([(bone.to_string(), [30.0, 0.0, 0.0])]);
            let w = sk.fk(&sk.locals_from_clip_with_offsets(&clip, Some(&off)));
            let i = sk.index[bone];
            let turn = mat3_mul(&mat4_rot(&w[0][i]), &mat3_transpose(&mat4_rot(&sk.bind[i])));
            let kept = crate::math::mat3_mul_vec3(&turn, right);
            assert!(vec3_dot(kept, right) > 0.9999, "{bone} does not turn about the right axis");
            let angle = ((turn[0][0] + turn[1][1] + turn[2][2] - 1.0) / 2.0).acos().to_degrees();
            assert!((angle - 30.0).abs() < 0.1, "{bone} turned {angle}");
        }
    }

    #[test]
    fn shifted_lower_leg_mesh_auto_aligns_calf_and_foot_bind_bones() {
        let mut sk = Skeleton::load_builtin("yangyang").unwrap();
        sk.custom_mesh = true;
        let calf_i = sk.index["Bip001LCalf"];
        let foot_i = sk.index["Bip001LFoot"];
        let kp = mat4_trans(&sk.bind[calf_i]);
        let fp = mat4_trans(&sk.bind[foot_i]);

        // Build synthetic mesh rings at knee and ankle shifted -3.2 cm in Y (like short_aemeath)
        let shift_y = -3.2_f64;
        let mut positions: Vec<[f32; 3]> = Vec::new();
        for &(bx, by, bz) in &[(kp[0], kp[1] + shift_y, kp[2]), (fp[0], fp[1] + shift_y, fp[2])] {
            for k in 0..8 {
                let ang = (k as f64) * std::f64::consts::TAU / 8.0;
                positions.push([
                    (bx + 2.0 * ang.cos()) as f32,
                    (by + 2.0 * ang.sin()) as f32,
                    bz as f32,
                ]);
            }
        }
        let indices: Vec<u32> = (0..positions.len() as u32)
            .flat_map(|i| [i, (i + 1) % positions.len() as u32, (i + 2) % positions.len() as u32])
            .collect();
        sk.sections = vec![SectionDef {
            section: 0,
            kind: "down".to_string(),
            auto_kind: None,
            material: "nude".to_string(),
            blend_mode: None,
            opacity: None,
            opacity_from_blend: false,
            first_index: 0,
            index_count: indices.len(),
            vertex_count: positions.len(),
            ue4_base_index: None,
            ue4_bone_map: Vec::new(),
            local_to_skeleton: BTreeMap::new(),
            textures: HashMap::new(),
            show_if: String::new(),
            dyes: Vec::new(),
            wwmi_first_index: None,
            wwmi_index_count: None,
            wwmi_base_vertex: None,
        }];

        let tmp = std::env::temp_dir().join(format!("wai_calf_align_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let pos_bytes: Vec<u8> = positions
            .iter()
            .flat_map(|p| p.iter().flat_map(|c| c.to_le_bytes()))
            .collect();
        let idx_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        fs::write(tmp.join("Position.buf"), &pos_bytes).unwrap();
        fs::write(tmp.join("Index.buf"), &idx_bytes).unwrap();

        sk.mesh_dir = Some(tmp.clone());
        align_shifted_lower_leg_bind_bones(&mut sk);
        let _ = fs::remove_dir_all(&tmp);

        assert!(
            (sk.bind[calf_i][1][3] - (kp[1] + shift_y)).abs() < 0.05,
            "expected Bip001LCalf Y centered to {}, got {}",
            kp[1] + shift_y,
            sk.bind[calf_i][1][3]
        );
        assert!(
            (sk.bind[foot_i][1][3] - (fp[1] + shift_y)).abs() < 0.05,
            "expected Bip001LFoot Y centered to {}, got {}",
            fp[1] + shift_y,
            sk.bind[foot_i][1][3]
        );
        // Identity clip must still produce exact identity skin matrices!
        let clip = Clip {
            format: FORMAT_NAME.to_string(),
            version: 1,
            name: "bind".to_string(),
            fps: 30.0,
            loop_anim: false,
            frame_count: 1,
            tracks: HashMap::new(),
            morphs: HashMap::new(),
            gaze_yaw: None,
            gentle_smile: 0.0,
        };
        let skin = sk.skin_matrices(&clip, false);
        for &bi in &[calf_i, foot_i] {
            for r in 0..4 {
                for c in 0..4 {
                    let want = if r == c { 1.0 } else { 0.0 };
                    assert!((skin[0][bi][r][c] - want).abs() < 1e-9);
                }
            }
        }
    }
}
