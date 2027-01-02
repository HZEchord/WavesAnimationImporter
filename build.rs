use flate2::write::GzEncoder;
use flate2::Compression;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn find_windows_rc_exe() -> Option<PathBuf> {
    if let Ok(status) = Command::new("rc.exe").arg("/?").output() {
        if status.status.success() || !status.stdout.is_empty() || !status.stderr.is_empty() {
            return Some(PathBuf::from("rc.exe"));
        }
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = fs::read_dir(kits_bin) {
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("x64").join("rc.exe"))
            .filter(|p| p.is_file())
            .collect();
        candidates.sort();
        if let Some(best) = candidates.pop() {
            return Some(best);
        }
    }
    None
}

fn embed_windows_icon(out_dir: &Path) {
    println!("cargo:rerun-if-changed=ui/app.ico");
    println!("cargo:rerun-if-changed=ui/icon_64.png");
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set");
    let ico_path = Path::new(&manifest_dir).join("ui").join("app.ico");
    let ico_escaped = ico_path.to_string_lossy().replace('\\', "/");
    let rc_path = out_dir.join("app.rc");
    let res_path = out_dir.join("app.res");
    fs::write(&rc_path, format!("1 ICON \"{ico_escaped}\"\n"))
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", rc_path.display()));

    let Some(rc_exe) = find_windows_rc_exe() else {
        println!("cargo:warning=Windows SDK rc.exe not found; skipping icon embed");
        return;
    };
    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|e| panic!("failed to invoke {}: {e}", rc_exe.display()));
    assert!(status.success(), "rc.exe failed with status {status}");
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn main() {
    let out_dir = env::var_os("OUT_DIR").expect("OUT_DIR not set");
    let out_path = Path::new(&out_dir);

    let assets = [
        ("mod/WuWaBodyAnim/Shaders/BodyPoseOverride.hlsl", "BodyPoseOverride.hlsl.gz"),
        ("mod/WuWaBodyAnim/Shaders/FaceMorphOverride.hlsl", "FaceMorphOverride.hlsl.gz"),
        ("mod/WuWaBodyAnim/Shaders/WardrobeShapeOverride.hlsl", "WardrobeShapeOverride.hlsl.gz"),
        ("mod/WuWaBodyAnim/Shaders/LiquidOverride.hlsl", "LiquidOverride.hlsl.gz"),
        ("skeletons/hosts.json", "hosts.json.gz"),
        ("skeletons/wuwa_keys.json", "wuwa_keys.json.gz"),
        ("skeletons/rover_male_bone_map.json", "rover_male_bone_map.json.gz"),
        ("skeletons/rover_male_bone_map.colliders.json", "rover_male_bone_map.colliders.json.gz"),
        ("skeletons/rover_male_bone_map.props.json", "rover_male_bone_map.props.json.gz"),
        ("skeletons/yangyang_bone_map.json", "yangyang_bone_map.json.gz"),
        ("skeletons/yangyang_bone_map.colliders.json", "yangyang_bone_map.colliders.json.gz"),
        ("skeletons/yangyang_bone_map.props.json", "yangyang_bone_map.props.json.gz"),
        ("ui/index.html", "index.html.gz"),
        ("ui/i18n.js", "i18n.js.gz"),
        ("ui/i18n_messages.js", "i18n_messages.js.gz"),
    ];

    for (src, dst) in assets {
        compress_asset(src, dst, out_path);
    }

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon(out_path);
    }
}
