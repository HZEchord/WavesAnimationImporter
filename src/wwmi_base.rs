//! Works out which game character a WWMI appearance mod was made for, and what each of its
//! textures is used for, by comparing the mod with the game's own files.
//!
//! A mod only says "replace the texture with hash X": which slot that is gets decided by the
//! game while it draws. Guessing it from the picture goes wrong easily (effect masks look like
//! type masks, several parts share one atlas), so the original materials are read instead.

use crate::fmodel_char::{classify_primitive, decode_dds_rgba8};
use crate::pak_reader::{
    discover_store_characters, export_texture_to_dds, material_texture_usage, parse_skeletal_mesh,
    AssetStore, KuroPakStore, PakCharacterCandidate, ParsedMaterial, CHARACTER_PREFIX,
};
use anyhow::Result;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Where and how to open the game's files.
pub struct PakSource {
    pub game_dir: PathBuf,
    pub tools_dir: Option<PathBuf>,
    pub user_keys: Option<PathBuf>,
}

impl PakSource {
    pub fn open(
        &self,
        skeleton_dir: &Path,
        with_textures: bool,
        progress: &dyn Fn(&str),
    ) -> Result<KuroPakStore> {
        KuroPakStore::new(
            &self.game_dir,
            skeleton_dir,
            self.tools_dir.as_deref(),
            self.user_keys.as_deref(),
            with_textures,
            CHARACTER_PREFIX,
            progress,
        )
    }
}

// ---------------------------------------------------------------------------
// Which character
// ---------------------------------------------------------------------------

/// One part of the original model as the mod's .ini describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModComponent {
    pub first_index: usize,
    pub index_count: usize,
    pub vg_count: Option<usize>,
}

/// Reads the parts from `[TextureOverride*]` sections, ordered as in the original model.
pub fn read_mod_components<'a>(ini_texts: impl IntoIterator<Item = &'a str>) -> Vec<ModComponent> {
    let mut out: Vec<ModComponent> = Vec::new();
    for c in ini_texts.into_iter().flat_map(read_all_components) {
        if !out.iter().any(|o| o.first_index == c.first_index) {
            out.push(c);
        }
    }
    out.sort_by_key(|c| c.first_index);
    out
}

/// Every part named in one .ini, in file order, including the ones listed several times.
pub fn read_all_components(text: &str) -> Vec<ModComponent> {
    let mut out: Vec<ModComponent> = Vec::new();
    let mut first: Option<usize> = None;
    let mut count: Option<usize> = None;
    let mut vg: Option<usize> = None;
    let mut in_override = false;
    let mut flush = |first: &mut Option<usize>, count: &mut Option<usize>, vg: &mut Option<usize>| {
        if let (Some(first_index), Some(index_count)) = (first.take(), count.take()) {
            out.push(ModComponent { first_index, index_count, vg_count: *vg });
        }
        *vg = None;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            flush(&mut first, &mut count, &mut vg);
            in_override = line.to_ascii_lowercase().starts_with("[textureoverride");
            continue;
        }
        if !in_override || line.starts_with(';') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let Ok(n) = v.trim().parse::<usize>() else { continue };
        let k = k.trim().to_ascii_lowercase();
        if k == "match_first_index" {
            first = Some(n);
        } else if k == "match_index_count" {
            count = Some(n);
        } else if k.ends_with("vg_count") && vg.is_none() {
            vg = Some(n);
        }
    }
    flush(&mut first, &mut count, &mut vg);
    out
}

/// (first index, index count, bone count) of every drawn part of a game model.
pub type MeshParts = Vec<(usize, usize, usize)>;

/// Which part of a game model each of the mod's parts stands for, and 0.0 to 1.0 for how well
/// they fit. A mod may leave parts out, and a game update can move parts or change them.
pub fn align_parts(mod_parts: &[ModComponent], mesh: &MeshParts) -> (Vec<Option<usize>>, f64) {
    let mut to: Vec<Option<usize>> = vec![None; mod_parts.len()];
    if mod_parts.is_empty() {
        return (to, 0.0);
    }
    let mut points = 0usize;
    let bones_fit = |c: &ModComponent, b: usize| c.vg_count.map(|v| v == b).unwrap_or(true);
    type Fits<'a> = &'a dyn Fn(usize, &ModComponent, usize, (usize, usize, usize)) -> bool;
    let steps: [(usize, Fits); 3] = [
        (3, &|_, c, _, (f, n, b)| f == c.first_index && n == c.index_count && bones_fit(c, b)),
        // the same triangles and bones, only moved by an update
        (3, &|_, c, _, (_, n, b)| n == c.index_count && c.vg_count == Some(b)),
        // other triangles, but the same place in the order and the same bones
        (2, &|i, c, k, (_, _, b)| i == k && c.vg_count == Some(b)),
    ];
    for (worth, fits) in steps {
        for (i, c) in mod_parts.iter().enumerate() {
            if to[i].is_some() {
                continue;
            }
            let free = |k: usize| !to.contains(&Some(k));
            if let Some(k) = mesh.iter().enumerate().find(|&(k, &m)| free(k) && fits(i, c, k, m)).map(|m| m.0) {
                to[i] = Some(k);
                points += worth;
            }
        }
    }
    (to, points as f64 / (mod_parts.len() * 3) as f64)
}

/// Index of the only model that clearly fits.
pub fn pick_best_match(mod_parts: &[ModComponent], meshes: &[MeshParts]) -> Option<usize> {
    let mut scored: Vec<(f64, usize)> = meshes
        .iter()
        .enumerate()
        .map(|(i, m)| (align_parts(mod_parts, m).1, i))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let &(best, idx) = scored.first()?;
    let second = scored.get(1).map(|s| s.0).unwrap_or(0.0);
    let needed = if mod_parts.len() >= 3 { 0.6 } else { 1.0 };
    (best >= needed && best - second >= 0.2).then_some(idx)
}

pub fn find_base_in_game(
    store: &mut KuroPakStore,
    mod_parts: &[ModComponent],
) -> Option<(PakCharacterCandidate, MeshParts)> {
    if mod_parts.is_empty() {
        return None;
    }
    let candidates = discover_store_characters(store, &[]);
    let mut found = Vec::new();
    let mut meshes: Vec<MeshParts> = Vec::new();
    for c in candidates {
        let quiet = |_: &str| {};
        let (Ok(ua), Ok(ue)) = (
            store.read_file(&format!("{}.uasset", c.vfs_path), 0, -1, &quiet),
            store.read_file(&format!("{}.uexp", c.vfs_path), 0, -1, &quiet),
        ) else {
            continue;
        };
        let Ok(mesh) = parse_skeletal_mesh(&ua, &ue) else { continue };
        meshes.push(
            mesh.sections
                .iter()
                .filter(|s| !s.disabled && s.num_vertices > 0 && s.index_count > 0)
                .map(|s| (s.base_index, s.index_count, s.bone_map.len()))
                .collect(),
        );
        found.push(c);
    }
    pick_best_match(mod_parts, &meshes).map(|i| (found.swap_remove(i), meshes.swap_remove(i)))
}

// ---------------------------------------------------------------------------
// Which texture is what
// ---------------------------------------------------------------------------

const THUMB: usize = 32;

/// A tiny averaged copy of a picture. The game's current files are compressed differently from
/// the ones mods were made with, so the bytes differ while the picture stays the same.
#[derive(Debug, Clone, PartialEq)]
pub struct Thumb(Vec<f32>);

impl Thumb {
    pub fn new(rgba: &[u8], width: usize, height: usize) -> Option<Self> {
        if width == 0 || height == 0 || rgba.len() < width * height * 4 {
            return None;
        }
        let mut out = Vec::with_capacity(THUMB * THUMB * 4);
        for ty in 0..THUMB {
            let y0 = ty * height / THUMB;
            let y1 = ((ty + 1) * height / THUMB).clamp(y0 + 1, height.max(y0 + 1));
            for tx in 0..THUMB {
                let x0 = tx * width / THUMB;
                let x1 = ((tx + 1) * width / THUMB).clamp(x0 + 1, width.max(x0 + 1));
                let mut sum = [0u64; 4];
                for y in y0..y1 {
                    for x in x0..x1 {
                        let o = (y * width + x) * 4;
                        for (s, &v) in sum.iter_mut().zip(&rgba[o..o + 4]) {
                            *s += v as u64;
                        }
                    }
                }
                let n = ((y1 - y0) * (x1 - x0)) as f32;
                out.extend(sum.iter().map(|&s| s as f32 / n));
            }
        }
        Some(Self(out))
    }

    /// Normal maps point mostly straight up, so red and green stay around the middle.
    fn could_be_normal_map(&self) -> bool {
        let mean = |c: usize| {
            self.0.iter().skip(c).step_by(4).sum::<f32>() / (THUMB * THUMB) as f32
        };
        (95.0..=160.0).contains(&mean(0)) && (95.0..=160.0).contains(&mean(1))
    }

    /// Average difference per channel, 0 to 255.
    pub fn distance(&self, other: &Self) -> f32 {
        let sum: f32 = self.0.iter().zip(&other.0).map(|(a, b)| (a - b).abs()).sum();
        sum / self.0.len() as f32
    }
}

#[derive(Debug, Clone)]
pub struct GameTexture {
    pub name: String,
    /// Parts whose material uses it, in any slot.
    pub parts: BTreeSet<usize>,
    pub thumb: Option<Thumb>,
}

/// The textures of a game character and the slot each has on each part.
#[derive(Debug, Clone, Default)]
pub struct GameTextures {
    pub textures: Vec<GameTexture>,
    pub roles: HashMap<(usize, String), usize>,
    /// Outline-only (`_LD`) textures that do not occupy a surface role; used to recognize near-copy
    /// `_LD` mod textures so they never masquerade as `diffuse` without competing for slots.
    pub outline_only: HashSet<usize>,
    /// Material kind (`face`, `eye`, `up`, `down`, `hair`, `bangs`, ...) of each game part.
    pub part_kinds: HashMap<usize, String>,
    /// Parts whose 3D triangle count was altered by the mod (requiring custom UV textures).
    pub modified_parts: BTreeSet<usize>,
}

impl GameTextures {
    pub fn load(
        store: &mut KuroPakStore,
        model_vfs: &str,
        progress: &dyn Fn(&str),
    ) -> Result<Self> {
        let model_dir = model_vfs.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
        let mesh = parse_skeletal_mesh(
            &store.read_file(&format!("{model_vfs}.uasset"), 0, -1, progress)?,
            &store.read_file(&format!("{model_vfs}.uexp"), 0, -1, progress)?,
        )?;
        let mut out = Self::default();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut paths: Vec<String> = Vec::new();
        let mut add = |out: &mut Self, vfs: &str| -> usize {
            *index.entry(vfs.to_ascii_lowercase()).or_insert_with(|| {
                paths.push(vfs.to_string());
                out.textures.push(GameTexture {
                    name: vfs.rsplit('/').next().unwrap_or(vfs).to_string(),
                    parts: BTreeSet::new(),
                    thumb: None,
                });
                out.textures.len() - 1
            })
        };
        let drawn = mesh
            .sections
            .iter()
            .filter(|s| !s.disabled && s.num_vertices > 0 && s.index_count > 0);
        for (part, sec) in drawn.enumerate() {
            let Some(mat) = mesh.materials.get(sec.mat_idx) else { continue };
            out.part_kinds
                .insert(part, classify_primitive(&mat.name, 0).to_string());
            let mat = ParsedMaterial { name: mat.name.clone(), package: mat.package.clone() };
            let (roles, all) = material_texture_usage(store, &model_dir, &mat, progress)?;
            for vfs in all {
                let t = add(&mut out, &vfs);
                out.textures[t].parts.insert(part);
            }
            let diff_vfs = roles.get("diffuse").cloned();
            for (role, vfs) in roles {
                let t = add(&mut out, &vfs);
                if role != "outline_diffuse" {
                    out.textures[t].parts.insert(part);
                    out.roles.insert((part, role), t);
                } else if diff_vfs.as_deref() != Some(vfs.as_str()) {
                    out.textures[t].parts.insert(part);
                    out.outline_only.insert(t);
                }
            }
            for &t in out.roles.values() {
                out.outline_only.remove(&t);
            }
        }
        // Other looks of the same model, so they are recognised instead of mistaken.
        let prefix = format!("{model_dir}/").to_ascii_lowercase();
        let mut siblings: Vec<String> = store
            .list_files()
            .into_iter()
            .filter(|f| f.to_ascii_lowercase().starts_with(&prefix) && f.ends_with(".uasset"))
            .map(|f| f[..f.len() - 7].to_string())
            .filter(|f| f.rsplit('/').next().unwrap_or("").starts_with("T_"))
            .collect();
        siblings.sort();
        for vfs in siblings {
            add(&mut out, &vfs);
        }

        let tmp = std::env::temp_dir().join(format!("wai_ref_tex_{}.dds", std::process::id()));
        for (t, vfs) in out.textures.iter_mut().zip(&paths) {
            let ok = export_texture_to_dds(store, vfs, &tmp, false, false, 256, &|_| {});
            if matches!(ok, Ok(true)) {
                t.thumb = decode_dds_rgba8(&tmp)
                    .and_then(|d| Thumb::new(&d.rgba, d.width as usize, d.height as usize));
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Ok(out)
    }

    fn role_on(&self, part: usize, textures: &[usize]) -> Option<&str> {
        self.roles
            .iter()
            .filter(|((p, _), t)| *p == part && textures.contains(t))
            .map(|((_, role), _)| role.as_str())
            .min()
    }
}

/// What is known about one texture of the mod. Files replacing the same game texture (same
/// hash) belong together even when the author changed the picture in some of them.
#[derive(Debug, Clone, Default)]
pub struct ModTexture {
    /// Parts listed in the file name; empty when unknown.
    pub parts: BTreeSet<usize>,
    pub thumbs: Vec<Thumb>,
    /// Slot guessed from the picture, per part kind it may be used on.
    pub looks_like: HashSet<String>,
    /// Explicit part-kind hints from unambiguous filenames (e.g. `eyes.dds` -> `eye`) when `parts` is empty.
    pub kind_hints: HashSet<String>,
    pub small: bool,
    /// Nothing in the mod tells which part this picture is for, so it must not fill a gap.
    pub unplaced: bool,
}

/// Result: which mod texture goes into each (part, slot).
#[derive(Debug, Default)]
pub struct TexturePlan {
    /// Mod texture index → game textures it is a copy of (several when they look the same).
    pub identity: HashMap<usize, Vec<usize>>,
    pub slots: HashMap<(usize, String), usize>,
}

const SAME_PICTURE: f32 = 0.7;

fn identify(game: &GameTextures, tex: &ModTexture) -> Vec<usize> {
    let mut near: Vec<(f32, usize)> = Vec::new();
    for (i, g) in game.textures.iter().enumerate() {
        let Some(ref gt) = g.thumb else { continue };
        if let Some(d) = tex.thumbs.iter().map(|t| t.distance(gt)).min_by(f32::total_cmp) {
            near.push((d, i));
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(&(best, _)) = near.first() else { return Vec::new() };
    if best > SAME_PICTURE {
        return Vec::new();
    }
    let limit = (best * 1.5).max(best + 0.1);
    near.into_iter().take_while(|n| n.0 <= limit).map(|n| n.1).collect()
}

fn looks_compatible(tex: &ModTexture, role: &str) -> bool {
    tex.looks_like.contains(role)
        || (role == "normal"
            && !tex.looks_like.contains("id_mask")
            && !tex.looks_like.contains("type_mask")
            && tex.thumbs.iter().any(Thumb::could_be_normal_map))
        || (role == "diffuse" && tex.looks_like.contains("shared"))
        // Masks are easily confused with one another, colour and normal maps are not.
        || (matches!(role, "type_mask" | "id_mask" | "region_id" | "hair_mask")
            && tex
                .looks_like
                .iter()
                .any(|r| matches!(r.as_str(), "type_mask" | "id_mask" | "region_id" | "hair_mask")))
}

/// `present` lists the parts the mod draws.
pub fn plan_textures(
    game: &GameTextures,
    textures: &[ModTexture],
    present: &BTreeSet<usize>,
) -> TexturePlan {
    let mut plan = TexturePlan::default();
    for (i, t) in textures.iter().enumerate() {
        let same = identify(game, t);
        if !same.is_empty() {
            plan.identity.insert(i, same);
        } else if !game.outline_only.is_empty() && !t.thumbs.is_empty() {
            // A lightly recompressed or barely touched `_LD` outline picture can sit just above
            // `SAME_PICTURE` (0.7) while still being ~70 units away from `_D`; exclude it from
            // surface slots without adding an `outline_diffuse` role that could steal `_D`.
            let best_ld = game
                .outline_only
                .iter()
                .filter_map(|&gi| {
                    let g = &game.textures[gi];
                    if !t.parts.is_empty() && !g.parts.is_empty() && t.parts.is_disjoint(&g.parts) {
                        return None;
                    }
                    let gt = g.thumb.as_ref()?;
                    let d = t.thumbs.iter().map(|x| x.distance(gt)).min_by(f32::total_cmp)?;
                    Some((d, gi))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((d_ld, gi_ld)) = best_ld {
                if d_ld <= 4.0 {
                    let best_non_ld = game
                        .textures
                        .iter()
                        .enumerate()
                        .filter(|(gi, _)| !game.outline_only.contains(gi))
                        .filter_map(|(_, g)| {
                            let gt = g.thumb.as_ref()?;
                            t.thumbs.iter().map(|x| x.distance(gt)).min_by(f32::total_cmp)
                        })
                        .min_by(f32::total_cmp)
                        .unwrap_or(255.0);
                    if d_ld + 10.0 < best_non_ld {
                        plan.identity.insert(i, vec![gi_ld]);
                    }
                }
            }
        }
    }
    let mut roles: Vec<(&(usize, String), &usize)> = game.roles.iter().collect();
    roles.sort();

    // 1. Pictures recognised as a copy of the original.
    for (key, gt) in &roles {
        let hit = plan
            .identity
            .iter()
            .filter(|(i, same)| {
                same.contains(gt)
                    && (textures[**i].parts.is_empty() || textures[**i].parts.contains(&key.0))
            })
            // the most specific one when flat pictures match several
            .min_by_key(|(i, same)| (same.len(), textures[**i].parts.len(), **i))
            .map(|(i, _)| *i);
        if let Some(i) = hit {
            plan.slots.insert((*key).clone(), i);
        }
    }

    // 2. Pictures the author changed: match what is left over on both sides.
    let taken: HashSet<usize> = plan.slots.values().copied().collect();
    let filled: HashSet<usize> = roles
        .iter()
        .filter(|(k, _)| plan.slots.contains_key(*k))
        .map(|(_, t)| **t)
        .collect();
    let mut options: Vec<(f32, usize, usize)> = Vec::new(); // cost, game texture, mod texture
    for (gi, g) in game.textures.iter().enumerate() {
        // All characters share the picture that shapes the shadow on the face. Mods leave it
        // alone, so anything put there by elimination only blotches the face.
        if filled.contains(&gi) || g.name.to_ascii_lowercase().contains("face_sdf") {
            continue;
        }
        let used: Vec<&(usize, String)> = roles
            .iter()
            .filter(|(k, t)| **t == gi && present.contains(&k.0) && k.1 != "skin")
            .map(|(k, _)| *k)
            .collect();
        let Some(role) = used.first().map(|k| k.1.as_str()) else { continue };
        let want: BTreeSet<usize> = used.iter().map(|k| k.0).collect();
        for (ti, t) in textures.iter().enumerate() {
            if t.unplaced || taken.contains(&ti) || plan.identity.contains_key(&ti) || !looks_compatible(t, role) {
                continue;
            }
            if !t.parts.is_empty() && t.parts.is_disjoint(&want) {
                continue;
            }
            if t.parts.is_empty() && !t.kind_hints.is_empty() && !game.part_kinds.is_empty() {
                let want_kinds: Vec<&String> =
                    want.iter().filter_map(|p| game.part_kinds.get(p)).collect();
                if !want_kinds.is_empty() && !want_kinds.iter().any(|k| t.kind_hints.contains(*k)) {
                    continue;
                }
            }
            let extra = if t.parts.is_empty() { 2 } else { t.parts.difference(&want).count() };
            let missing = if t.parts.is_empty() { 0 } else { want.difference(&t.parts).count() };
            let raw_picture = match &g.thumb {
                Some(gt) => t
                    .thumbs
                    .iter()
                    .map(|x| x.distance(gt))
                    .min_by(f32::total_cmp)
                    .unwrap_or(60.0),
                None => 60.0,
            };
            // Unplaced textures (no `Components-X` prefix) on custom-geometry replacement mods
            // often belong to a completely different outfit palette than the original character,
            // whereas unchanged-geometry parts keep their original UVs unless specifically hinted.
            let picture = if t.parts.is_empty()
                && t.kind_hints.is_empty()
                && !game.modified_parts.is_empty()
            {
                if want.iter().any(|p| game.modified_parts.contains(p)) {
                    raw_picture.min(30.0)
                } else {
                    raw_picture + 65.0
                }
            } else {
                raw_picture
            };
            let guess = if t.looks_like.contains(role) { 0.0 } else { 25.0 };
            let size = if t.small { 25.0 } else { 0.0 };
            let cost = picture + (extra * 8 + missing * 10) as f32 + guess + size;
            options.push((cost, gi, ti));
        }
    }
    options.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let (mut done_game, mut done_mod) = (HashSet::new(), HashSet::new());
    for (_, gi, ti) in options {
        if done_game.contains(&gi) || done_mod.contains(&ti) {
            continue;
        }
        done_game.insert(gi);
        done_mod.insert(ti);
        for (key, t) in &roles {
            if **t == gi && (textures[ti].parts.is_empty() || textures[ti].parts.contains(&key.0)) {
                plan.slots.insert((*key).clone(), ti);
            }
        }
    }
    plan
}

impl TexturePlan {
    /// Slot of a texture the mod binds itself. `Some(None)`: known, but not used by this importer.
    pub fn known_role<'a>(
        &self,
        game: &'a GameTextures,
        part: usize,
        texture: usize,
    ) -> Option<Option<&'a str>> {
        let same = self.identity.get(&texture)?;
        Some(game.role_on(part, same))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "[TextureOverrideComponent1]\nhash = 1\nmatch_first_index = 100\nmatch_index_count = 60\n$\\WWMIv1\\vg_count = 7\n\
        [TextureOverrideComponent0]\nmatch_first_index = 0\nmatch_index_count = 100\n  $\\WWMIv1\\vg_count = 5\n\
        [TextureOverrideComponent2]\nmatch_first_index = 160\nmatch_index_count = 9\n$\\WWMIv1\\vg_count = 2\n\
        [TextureOverrideTexture0]\nhash = 05fa5499\nthis = ResourceTexture0\n";

    #[test]
    fn character_is_recognised_by_its_parts() {
        let parts = read_mod_components([INI]);
        assert_eq!(parts.iter().map(|p| p.vg_count).collect::<Vec<_>>(), [Some(5), Some(7), Some(2)]);
        let right = vec![(0, 100, 5), (100, 60, 7), (160, 9, 2)];
        // a later game version with other triangle counts but the same bones
        let updated = vec![(0, 90, 5), (90, 60, 7), (150, 9, 2)];
        let other = vec![(0, 80, 5), (80, 60, 9), (140, 9, 3)];
        assert_eq!(pick_best_match(&parts, &[other.clone(), right]), Some(1));
        assert_eq!(pick_best_match(&parts, &[updated, other.clone()]), Some(0));
        assert_eq!(pick_best_match(&parts, &[other]), None, "must not guess");
    }

    #[test]
    fn parts_are_found_after_an_update_moved_them() {
        let parts = read_mod_components([INI]);
        // hair added in front; the mod knows nothing about it
        let moved = vec![(0, 70, 30), (70, 100, 5), (170, 60, 7), (230, 9, 2)];
        assert_eq!(align_parts(&parts, &moved), (vec![Some(1), Some(2), Some(3)], 1.0));
    }

    fn flat(v: u8) -> Thumb {
        Thumb::new(&[v; 64], 4, 4).unwrap()
    }

    #[test]
    fn effect_masks_and_foreign_textures_stay_out_of_the_slots() {
        // part 0 uses Cloth_D + Cloth_N, part 1 Up_D + Up_N; both also bind an effect texture
        let tex = |name: &str, parts: &[usize], v| GameTexture {
            name: name.into(),
            parts: parts.iter().copied().collect(),
            thumb: Some(flat(v)),
        };
        let game = GameTextures {
            textures: vec![
                tex("Cloth_D", &[0], 10),
                tex("Cloth_N", &[0], 50),
                tex("Up_D", &[1], 90),
                tex("Up_N", &[1], 130),
                tex("Fx", &[0, 1], 200),
            ],
            roles: [((0, "diffuse"), 0), ((0, "normal"), 1), ((1, "diffuse"), 2), ((1, "normal"), 3)]
                .into_iter()
                .map(|((p, r), t)| ((p, r.to_string()), t))
                .collect(),
            outline_only: HashSet::new(),
            ..Default::default()
        };
        let m = |parts: &[usize], v, looks: &str| ModTexture {
            parts: parts.iter().copied().collect(),
            thumbs: vec![flat(v)],
            looks_like: HashSet::from([looks.to_string()]),
            small: false,
            unplaced: false,
            ..Default::default()
        };
        let mods = [
            m(&[0, 1], 10, "diffuse"),  // Cloth_D, listed for both parts
            m(&[0, 1], 200, "normal"),  // the effect texture, looks like a normal map
            m(&[0, 1], 70, "diffuse"),  // repainted Up_D
            m(&[1], 131, "normal"),     // repainted Up_N
        ];
        let plan = plan_textures(&game, &mods, &BTreeSet::from([0, 1]));
        let slot = |p: usize, r: &str| plan.slots.get(&(p, r.to_string())).copied();
        assert_eq!(slot(0, "diffuse"), Some(0));
        assert_eq!(slot(1, "diffuse"), Some(2));
        assert_eq!(slot(1, "normal"), Some(3));
        assert_eq!(slot(0, "normal"), None, "the original is used instead of a wrong one");
        assert_eq!(plan.known_role(&game, 0, 1), Some(None));
        assert_eq!(plan.known_role(&game, 1, 2), None);
        // a picture nothing points to must not stand in for a missing one
        let mut stray = m(&[], 70, "diffuse");
        stray.unplaced = true;
        let plan = plan_textures(&game, &[stray], &BTreeSet::from([0, 1]));
        assert!(plan.slots.is_empty());

        // the shared face shadow is never guessed, not even when a leftover picture could fit
        let mask = |name: &str| GameTextures {
            textures: vec![tex(name, &[0], 90)],
            roles: HashMap::from([((0, "hair_mask".to_string()), 0)]),
            ..Default::default()
        };
        let leftover = [m(&[0], 70, "hair_mask")];
        let slots = |g: &GameTextures| plan_textures(g, &leftover, &BTreeSet::from([0])).slots.len();
        assert_eq!((slots(&mask("Hair_HM")), slots(&mask("T_FemaleMFace_SDF"))), (1, 0));

        // A lightly recompressed `_LD` outline picture (dist=2 to Up_LD, dist=82 to Up_D) must not
        // steal `diffuse` from a multi-part edited atlas, nor steal an edited diffuse into an `_LD` slot.
        let game_ld = GameTextures {
            textures: vec![tex("Up_D", &[1], 90), tex("Up_LD", &[1], 170)],
            roles: HashMap::from([((1, "diffuse".to_string()), 0)]),
            outline_only: HashSet::from([1]),
            ..Default::default()
        };
        let mods_ld = [
            m(&[1], 172, "diffuse"),        // near-copy of Up_LD
            m(&[0, 1, 2], 40, "diffuse"),   // heavily edited multi-part Up_D atlas
        ];
        let plan_ld = plan_textures(&game_ld, &mods_ld, &BTreeSet::from([1]));
        assert_eq!(plan_ld.slots.get(&(1, "diffuse".to_string())), Some(&1));

        // Custom-geometry replacement mod with unplaced filenames (`A.dds`, `eyes.dds`):
        // `A.dds` (bright white habit, closer in brightness to pale `Face_D` than dark `Up_D`)
        // must bind to the modified-geometry `Up` part (part 3) rather than unmodified `Face` (part 2).
        let game_custom = GameTextures {
            textures: vec![
                tex("Face_D", &[2], 210),
                tex("Up_D", &[3], 45),
                tex("Eye_D", &[5], 80),
            ],
            roles: HashMap::from([
                ((2, "diffuse".to_string()), 0),
                ((3, "diffuse".to_string()), 1),
                ((5, "diffuse".to_string()), 2),
            ]),
            part_kinds: HashMap::from([
                (2, "face".to_string()),
                (3, "up".to_string()),
                (5, "eye".to_string()),
            ]),
            modified_parts: BTreeSet::from([3]),
            ..Default::default()
        };
        let mut a_dds = m(&[], 195, "diffuse");
        let mut eyes_dds = m(&[], 75, "diffuse");
        eyes_dds.kind_hints.insert("eye".to_string());
        let plan_custom =
            plan_textures(&game_custom, &[a_dds.clone(), eyes_dds], &BTreeSet::from([2, 3, 5]));
        assert_eq!(plan_custom.slots.get(&(3, "diffuse".to_string())), Some(&0));
        assert_eq!(plan_custom.slots.get(&(5, "diffuse".to_string())), Some(&1));
        assert_eq!(plan_custom.slots.get(&(2, "diffuse".to_string())), None);
        let _ = &mut a_dds;
    }
}
