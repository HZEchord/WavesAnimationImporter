use flate2::write::GzEncoder;
use flate2::Compression;
use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;

fn compress_asset(rel_src: &str, out_name: &str, out_dir: &Path) {
    println!("cargo:rerun-if-changed={rel_src}");
    let raw = fs::read(rel_src).unwrap_or_else(|e| panic!("failed to read {rel_src}: {e}"));
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(&raw)
        .unwrap_or_else(|e| panic!("failed to gzip {rel_src}: {e}"));
    let gz = encoder
        .finish()
        .unwrap_or_else(|e| panic!("failed to finish gzip {rel_src}: {e}"));
    let out_path = out_dir.join(out_name);
    fs::write(&out_path, gz).unwrap_or_else(|e| panic!("failed to write {}: {e}", out_path.display()));
}

fn main() {
    let out_dir = env::var_os("OUT_DIR").expect("OUT_DIR not set");
    let out_path = Path::new(&out_dir);

    let assets = [
        ("mod/WuWaBodyAnim/Shaders/BodyPoseOverride.hlsl", "BodyPoseOverride.hlsl.gz"),
        ("mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl", "FaceMorphOverride.hlsl.gz"),
        ("skeletons/hosts.json", "hosts.json.gz"),
        ("skeletons/wuwa_keys.json", "wuwa_keys.json.gz"),
        ("skeletons/rover_male_bone_map.json", "rover_male_bone_map.json.gz"),
        ("skeletons/rover_male_bone_map.colliders.json", "rover_male_bone_map.colliders.json.gz"),
        ("skeletons/rover_male_bone_map.props.json", "rover_male_bone_map.props.json.gz"),
        ("skeletons/yangyang_bone_map.json", "yangyang_bone_map.json.gz"),
        ("skeletons/yangyang_bone_map.colliders.json", "yangyang_bone_map.colliders.json.gz"),
        ("skeletons/yangyang_bone_map.props.json", "yangyang_bone_map.props.json.gz"),
        ("ui/index.html", "index.html.gz"),
    ];

    for (src, dst) in assets {
        compress_asset(src, dst, out_path);
    }
}
