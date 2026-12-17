//! Places the two characters of a pair motion the way its author did.
//!
//! The two files of a pair are made in one shared scene, so each already contains where its
//! character is and which way it faces. Converting a motion moves its first frame onto the
//! character's own spot, which loses the distance between the two. It is worked out again here.

use crate::retarget::{body_basis, canonical_world_basis, leg_height_scale, map_bones, MotionSource};
use crate::math::{mat3_mul_vec3, mat3_transpose, mat4_trans, vec3_sub, Vec3};
use crate::skeleton::Skeleton;
use crate::vmd::VmdMotion;
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where the hips are, seen from where they rest, in the units of the motion file.
#[derive(Debug, Clone)]
pub struct MotionOrigin {
    pub path: PathBuf,
    pub first: Vec3,
    pub middle: Vec3,
    pub seconds: f64,
    scale: f64,
}

/// Which part of a motion the conversion moved onto the character's own spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Moved {
    FirstFrame,
    /// Converted to stay in place.
    EveryFrame,
    /// Converted with its position kept.
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairPlacement {
    pub right: f64,
    pub forward: f64,
}

impl MotionOrigin {
    pub fn load(path: &Path, skeleton: &Skeleton) -> Result<Self> {
        let src = VmdMotion::load(path)?.sample()?;
        Self::of(path, &src, skeleton)
    }

    fn of(path: &Path, src: &MotionSource, skeleton: &Skeleton) -> Result<Self> {
        let mapping = map_bones(&src.names, skeleton, None).map_err(|e| anyhow!(e.message))?;
        let rest: HashMap<String, Vec3> =
            mapping.iter().map(|(t, &s)| (t.clone(), mat4_trans(&src.rest[s]))).collect();
        let bind: HashMap<String, Vec3> = mapping
            .keys()
            .map(|t| (t.clone(), mat4_trans(&skeleton.bind[skeleton.index[t]])))
            .collect();
        let from_source = mat3_transpose(&body_basis(&rest));
        let to_world = canonical_world_basis(&body_basis(&bind));
        let hips = mapping["Bip001Pelvis"];
        let spots: Vec<Vec3> = src
            .frames
            .iter()
            .map(|f| {
                let d = vec3_sub(mat4_trans(&f[hips]), mat4_trans(&src.rest[hips]));
                mat3_mul_vec3(&to_world, mat3_mul_vec3(&from_source, d))
            })
            .collect();
        let first = *spots.first().ok_or_else(|| anyhow!("empty motion"))?;
        let middle = [0, 1, 2].map(|a| {
            let mut v: Vec<f64> = spots.iter().map(|p| p[a]).collect();
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        });
        Ok(Self {
            path: path.to_path_buf(),
            first,
            middle,
            seconds: spots.len() as f64 / src.fps.max(1.0),
            scale: leg_height_scale(src, skeleton, None)?,
        })
    }
}

fn stem(p: &Path) -> Vec<char> {
    p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase().chars().collect()
}

/// Two different files of the same length that are named alike or lie in the same folder.
pub fn is_pair(host: &MotionOrigin, partner: &MotionOrigin) -> bool {
    let (a, b) = (stem(&host.path), stem(&partner.path));
    if a == b || (host.seconds - partner.seconds).abs() > 0.02 * host.seconds.max(partner.seconds) {
        return false;
    }
    let alike = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    host.path.parent() == partner.path.parent() || alike >= 4 || alike + 1 >= a.len().max(b.len())
}

/// Where the partner stands as seen from the host, in cm. The partner's motion already turns it
/// the right way, so no turn may be added. The host's size counts, because contact has to fit
/// the host's body.
pub fn placement(host: (&MotionOrigin, Moved), partner: (&MotionOrigin, Moved)) -> PairPlacement {
    let lost = |(m, moved): (&MotionOrigin, Moved)| match moved {
        Moved::FirstFrame => m.first,
        Moved::EveryFrame => m.middle,
        Moved::Not => [0.0; 3],
    };
    let d = vec3_sub(lost(partner), lost(host));
    // Characters face +Y and have their left side at +X.
    PairPlacement { right: (-d[0] * host.0.scale).round() + 0.0, forward: (d[1] * host.0.scale).round() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(path: &str, first: Vec3, seconds: f64) -> MotionOrigin {
        MotionOrigin { path: path.into(), first, middle: [9.0, 9.0, 9.0], seconds, scale: 7.0 }
    }

    #[test]
    fn pairs_are_told_from_unrelated_motions() {
        let m = |p: &str, s: f64| origin(p, [0.0; 3], s);
        assert!(is_pair(&m("a/Couch - Maran.vmd", 85.0), &m("a/Couch - Izumi.vmd", 85.0)));
        assert!(is_pair(&m("a/guy.vmd", 85.0), &m("a/izumi.vmd", 85.1)));
        assert!(is_pair(&m("x/騎M.vmd", 10.0), &m("y/騎F.vmd", 10.0)));
        assert!(!is_pair(&m("a/Couch - Maran.vmd", 85.0), &m("a/Couch - Izumi.vmd", 60.0)));
        assert!(!is_pair(&m("a/dance.vmd", 85.0), &m("a/dance.vmd", 85.0)));
        assert!(!is_pair(&m("a/lamb.vmd", 85.0), &m("b/wave.vmd", 85.0)));
    }

    #[test]
    fn the_distance_comes_from_the_files() {
        let h = origin("h", [1.0, 2.0, 5.0], 1.0);
        let p = origin("p", [0.0, 6.0, 1.0], 1.0);
        use Moved::*;
        assert_eq!(placement((&h, FirstFrame), (&p, FirstFrame)), PairPlacement { right: 7.0, forward: 28.0 });
        assert_eq!(placement((&h, FirstFrame), (&p, EveryFrame)), PairPlacement { right: -56.0, forward: 49.0 });
        assert_eq!(placement((&h, Not), (&p, Not)), PairPlacement { right: 0.0, forward: 0.0 });
    }
}
