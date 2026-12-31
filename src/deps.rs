use anyhow::{anyhow, bail, Context, Result};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use zip::ZipArchive;

pub const USER_AGENT: &str = "WavesAnimationImporter-Setup";
pub const XXMI_API: &str =
    "https://api.github.com/repos/SpectrumQT/XXMI-Launcher/releases/latest";
pub const XXMI_DOWNLOAD_PREFIX: &str =
    "https://github.com/SpectrumQT/XXMI-Launcher/releases/download/";
pub const XXMI_PAGE: &str = "https://github.com/SpectrumQT/XXMI-Launcher/releases/latest";
pub const FMODEL_PAGE: &str = "https://fmodel.app/";
pub const OODLE_DOWNLOAD_PREFIX: &str =
    "https://github.com/WorkingRobot/OodleUE/releases/download/";
pub const OODLE_WIN64_ZIP: &str =
    "https://github.com/WorkingRobot/OodleUE/releases/download/2026-06-04-1357/clang-cl-x64-release.zip";
pub const WUWA_KEYS_URL: &str = "https://yarik0chka.github.io/wuwa-keys/keys.json";
pub const WAI_RELEASE_API: &str =
    "https://api.github.com/repos/HZEchord/WavesAnimationImporter/releases/latest";
pub const WAI_RELEASES_PAGE: &str =
    "https://github.com/HZEchord/WavesAnimationImporter/releases/latest";
const WAI_DOWNLOAD_PREFIX: &str =
    "https://github.com/HZEchord/WavesAnimationImporter/releases/download/";
pub const ALLOWED_PREFIXES: &[&str] = &[
    "https://api.github.com/repos/SpectrumQT/",
    XXMI_DOWNLOAD_PREFIX,
    OODLE_DOWNLOAD_PREFIX,
    WUWA_KEYS_URL,
    "https://api.github.com/repos/HZEchord/WavesAnimationImporter/",
    WAI_DOWNLOAD_PREFIX,
];

pub const GAME_EXE_REL: &str = "Client/Binaries/Win64/Client-Win64-Shipping.exe";

const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        psz_agent_w: *const u16,
        dw_access_type: u32,
        psz_proxy_w: *const u16,
        psz_proxy_bypass_w: *const u16,
        dw_flags: u32,
    ) -> *mut c_void;
    fn WinHttpSetTimeouts(
        h_internet: *mut c_void,
        n_resolve_timeout: i32,
        n_connect_timeout: i32,
        n_send_timeout: i32,
        n_receive_timeout: i32,
    ) -> i32;
    fn WinHttpConnect(
        h_session: *mut c_void,
        pswz_server_name: *const u16,
        n_server_port: u16,
        dw_reserved: u32,
    ) -> *mut c_void;
    fn WinHttpOpenRequest(
        h_connect: *mut c_void,
        pwsz_verb: *const u16,
        pwsz_object_name: *const u16,
        pwsz_version: *const u16,
        pwsz_referrer: *const u16,
        ppwsz_accept_types: *const *const u16,
        dw_flags: u32,
    ) -> *mut c_void;
    fn WinHttpSendRequest(
        h_request: *mut c_void,
        lpsz_headers: *const u16,
        dw_headers_length: u32,
        lp_optional: *const c_void,
        dw_optional_length: u32,
        dw_total_length: u32,
        dw_context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(h_request: *mut c_void, lp_reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        h_request: *mut c_void,
        dw_info_level: u32,
        pwsz_name: *const u16,
        lp_buffer: *mut c_void,
        lpdw_buffer_length: *mut u32,
        lpdw_index: *mut u32,
    ) -> i32;
    fn WinHttpQueryDataAvailable(
        h_request: *mut c_void,
        lpdw_number_of_bytes_available: *mut u32,
    ) -> i32;
    fn WinHttpReadData(
        h_request: *mut c_void,
        lp_buffer: *mut c_void,
        dw_number_of_bytes_to_read: u32,
        lpdw_number_of_bytes_read: *mut u32,
    ) -> i32;
    fn WinHttpCloseHandle(h_internet: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetDiskFreeSpaceExW(
        lp_directory_name: *const u16,
        lp_free_bytes_available_to_caller: *mut u64,
        lp_total_number_of_bytes: *mut u64,
        lp_total_number_of_free_bytes: *mut u64,
    ) -> i32;
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct WinHttpHandle(*mut c_void);
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn check_allowed_url(url: &str) -> Result<(&str, &str)> {
    if !ALLOWED_PREFIXES.iter().any(|p| url.starts_with(p)) {
        bail!("不在允許清單裡的位址：{url}");
    }
    let rest = url
        .strip_prefix("https://")
        .context("只支援 HTTPS 安全連線")?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    Ok((host, path))
}

fn http_get_stream(
    url: &str,
    timeout_ms: i32,
    mut on_chunk: impl FnMut(&[u8], u64) -> Result<()>,
) -> Result<()> {
    let (host, path) = check_allowed_url(url)?;
    let agent_w = to_wide(USER_AGENT);
    let mut sess_ptr = unsafe {
        WinHttpOpen(
            agent_w.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if sess_ptr.is_null() {
        sess_ptr = unsafe {
            WinHttpOpen(
                agent_w.as_ptr(),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
    }
    if sess_ptr.is_null() {
        bail!("WinHttpOpen 失敗：{}", std::io::Error::last_os_error());
    }
    let session = WinHttpHandle(sess_ptr);
    unsafe {
        WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
    }

    let host_w = to_wide(host);
    let conn_ptr = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), 443, 0) };
    if conn_ptr.is_null() {
        bail!("連不上 {url}：{}", std::io::Error::last_os_error());
    }
    let conn = WinHttpHandle(conn_ptr);

    let verb_w = to_wide("GET");
    let path_w = to_wide(path);
    let req_ptr = unsafe {
        WinHttpOpenRequest(
            conn.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if req_ptr.is_null() {
        bail!("建立 HTTP 請求失敗：{url}");
    }
    let req = WinHttpHandle(req_ptr);

    let sent = unsafe {
        WinHttpSendRequest(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0)
    };
    if sent == 0 {
        bail!("傳送請求失敗 ({url})：{}", std::io::Error::last_os_error());
    }
    if unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0 {
        bail!("接收回應失敗 ({url})：{}", std::io::Error::last_os_error());
    }

    let mut status_code: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let ok_status = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status_code as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok_status != 0 && !(200..=299).contains(&status_code) {
        bail!("伺服器回傳 HTTP {status_code}：{url}");
    }

    let mut total_len: u32 = 0;
    let mut cl_len = std::mem::size_of::<u32>() as u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut total_len as *mut u32 as *mut c_void,
            &mut cl_len,
            std::ptr::null_mut(),
        )
    };

    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut avail: u32 = 0;
        if unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) } == 0 {
            bail!("檢查網路資料失敗：{}", std::io::Error::last_os_error());
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(buf.len()) as u32;
        let mut read_now: u32 = 0;
        if unsafe {
            WinHttpReadData(
                req.0,
                buf.as_mut_ptr() as *mut c_void,
                to_read,
                &mut read_now,
            )
        } == 0
        {
            bail!("讀取網路資料失敗：{}", std::io::Error::last_os_error());
        }
        if read_now == 0 {
            break;
        }
        on_chunk(&buf[..read_now as usize], total_len as u64)?;
    }
    Ok(())
}

pub fn fetch_text(url: &str) -> Result<String> {
    let mut out = Vec::new();
    http_get_stream(url, 30_000, |chunk, _| {
        out.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

pub fn download(
    url: &str,
    dest: &Path,
    sha256_expected: &str,
    mut fraction: Option<&mut dyn FnMut(f64)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    if let Some(par) = dest.parent() {
        fs::create_dir_all(par)?;
    }
    let tmp_name = format!(
        "{}.part",
        dest.file_name().and_then(|s| s.to_str()).unwrap_or("dl")
    );
    let tmp = dest.with_file_name(tmp_name);
    let res = (|| -> Result<PathBuf> {
        let mut file = File::create(&tmp)?;
        let mut hasher = Sha256::new();
        let mut done: u64 = 0;
        http_get_stream(url, 60_000, |chunk, total| {
            if cancelled() {
                bail!("已取消下載");
            }
            file.write_all(chunk)?;
            hasher.update(chunk);
            done += chunk.len() as u64;
            if let Some(cb) = fraction.as_deref_mut() {
                if total > 0 {
                    cb(done as f64 / total as f64);
                }
            }
            Ok(())
        })?;
        file.flush()?;
        drop(file);
        if !sha256_expected.is_empty() {
            let got = format!("{:x}", hasher.finalize());
            if got.to_lowercase() != sha256_expected.to_lowercase() {
                bail!(
                    "下載的檔案與官方公布的 SHA-256 不符，已捨棄：{}",
                    dest.file_name().and_then(|s| s.to_str()).unwrap_or("")
                );
            }
        }
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
        fs::rename(&tmp, dest)?;
        Ok(dest.to_path_buf())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

pub fn safe_extract(archive: &Path, target: &Path) -> Result<()> {
    let f = File::open(archive).with_context(|| format!("無法開啟壓縮檔 {}", archive.display()))?;
    let mut za = ZipArchive::new(f).context("無效的 ZIP 壓縮檔")?;
    for i in 0..za.len() {
        let entry = za.by_index(i)?;
        let raw_name = entry.name();
        if raw_name.contains('\\') || raw_name.starts_with('/') {
            bail!("壓縮檔裡有不安全的路徑，已拒絕解壓：{raw_name}");
        }
        let p = Path::new(raw_name);
        if p.is_absolute()
            || p.components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            bail!("壓縮檔裡有不安全的路徑，已拒絕解壓：{raw_name}");
        }
    }
    fs::create_dir_all(target)?;
    let canon_target = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());
    for i in 0..za.len() {
        let mut entry = za.by_index(i)?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            bail!("壓縮檔包含不安全路徑");
        };
        let out_path = target.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(par) = out_path.parent() {
                fs::create_dir_all(par)?;
            }
            if let Ok(canon_par) = out_path.parent().unwrap().canonicalize() {
                if !canon_par.starts_with(&canon_target) {
                    bail!("壓縮檔寫出路徑超出目標目錄");
                }
            }
            let mut out = File::create(&out_path)?;
            std::io::copy(&mut entry, &mut out)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct XxmiAsset {
    pub tag: String,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

pub fn pick_xxmi_asset(release: &serde_json::Value) -> Result<XxmiAsset> {
    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("GitHub release JSON 缺少 assets"))?;
    for asset in assets {
        let name = asset
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let url = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let n_low = name.to_ascii_lowercase();
        if n_low.contains("portable") && n_low.ends_with(".zip") {
            if !url.starts_with(XXMI_DOWNLOAD_PREFIX) {
                bail!("發布頁給的下載位址不是官方位置：{url}");
            }
            let digest = asset.get("digest").and_then(|v| v.as_str()).unwrap_or("");
            let sha256 = digest
                .strip_prefix("sha256:")
                .unwrap_or("")
                .to_string();
            return Ok(XxmiAsset {
                tag: release
                    .get("tag_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                name: name.to_string(),
                url: url.to_string(),
                size: asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                sha256,
            });
        }
    }
    bail!("在 XXMI Launcher 最新的發布裡找不到可攜版 ZIP。請到發布頁手動下載。")
}

pub fn xxmi_latest() -> Result<XxmiAsset> {
    let raw = fetch_text(XXMI_API)?;
    let val: serde_json::Value = serde_json::from_str(&raw)?;
    pick_xxmi_asset(&val)
}

pub fn is_xxmi_root(root: &Path) -> bool {
    root.join("Resources")
        .join("Bin")
        .join("XXMI Launcher.exe")
        .is_file()
}

pub fn install_xxmi(
    target: &Path,
    progress: &dyn Fn(&str),
    fraction: Option<&mut dyn FnMut(f64)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    if is_xxmi_root(target) {
        return Ok(target.to_path_buf());
    }
    if target.exists() && fs::read_dir(target)?.next().is_some() {
        bail!(
            "{} 不是空的，也不是 XXMI Launcher 的資料夾。請換一個位置。",
            target.display()
        );
    }
    let asset = xxmi_latest()?;
    progress(&format!(
        "下載 {}（{:.0} MB）…",
        asset.name,
        asset.size as f64 / 1_048_576.0
    ));
    let arc_parent = target.parent().unwrap_or_else(|| Path::new("."));
    let archive = download(
        &asset.url,
        &arc_parent.join(&asset.name),
        &asset.sha256,
        fraction,
        cancelled,
    )?;
    progress("解壓縮…");
    let ex_res = safe_extract(&archive, target);
    let _ = fs::remove_file(&archive);
    ex_res?;
    if is_xxmi_root(target) {
        return Ok(target.to_path_buf());
    }
    let inner: Vec<PathBuf> = fs::read_dir(target)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_dir() && is_xxmi_root(p))
        .collect();
    if inner.len() != 1 {
        bail!("解壓後找不到 XXMI Launcher.exe，壓縮檔的結構可能改了。請到發布頁手動下載。");
    }
    Ok(inner.into_iter().next().unwrap())
}

pub fn steam_libraries(vdf_text: &str) -> Vec<PathBuf> {
    let re = Regex::new(r#""path"\s+"([^"]+)""#).unwrap();
    re.captures_iter(vdf_text)
        .map(|c| PathBuf::from(c[1].replace("\\\\", "\\")))
        .collect()
}

/// Finds the "Wuthering Waves Game" folder from any nearby level the user may have picked:
/// the folder itself, the launcher folder around it, or a folder inside it.
pub fn game_root_of(picked: &Path) -> Option<PathBuf> {
    let is_root = |p: &Path| {
        p.join("Client").join("Content").join("Paks").is_dir() || p.join(GAME_EXE_REL).is_file()
    };
    if is_root(picked) {
        return Some(picked.to_path_buf());
    }
    let nested = picked.join("Wuthering Waves Game");
    if is_root(&nested) {
        return Some(nested);
    }
    picked
        .ancestors()
        .skip(1)
        .take(5)
        .find(|p| is_root(p))
        .map(Path::to_path_buf)
}

fn decode_b64_bytes(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Extracts custom installDirPath entries from Kuro Games Launcher 3.2+ `kr_game_cache/kr_game_temp.bin`.
fn kuro_launcher_cached_paths(launcher_dir: &Path) -> Vec<PathBuf> {
    let bin_path = launcher_dir.join("kr_game_cache").join("kr_game_temp.bin");
    let Ok(raw_b64) = fs::read_to_string(&bin_path) else {
        return Vec::new();
    };
    let Some(bytes) = decode_b64_bytes(raw_b64.trim()) else {
        return Vec::new();
    };
    let Some(&first) = bytes.first() else {
        return Vec::new();
    };
    let xor_key = first ^ b'{';
    let decoded: Vec<u8> = bytes.into_iter().map(|b| b ^ xor_key).collect();
    let Ok(outer) = serde_json::from_slice::<serde_json::Value>(&decoded) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(res_str) = outer.get("resources").and_then(|v| v.as_str()) {
        if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(res_str) {
            for item in arr {
                if let Some(p) = item.get("installDirPath").and_then(|v| v.as_str()) {
                    if !p.is_empty() {
                        out.push(PathBuf::from(p));
                    }
                }
            }
        }
    }
    out
}

pub fn find_game(extra: &[PathBuf], xxmi_hint: Option<&Path>) -> Option<PathBuf> {
    let resolve_exe_root = |c: &Path| -> Option<PathBuf> {
        if c.join(GAME_EXE_REL).is_file() {
            return Some(c.to_path_buf());
        }
        let nested = c.join("Wuthering Waves Game");
        if nested.join(GAME_EXE_REL).is_file() {
            return Some(nested);
        }
        None
    };

    // Respect explicit user-configured paths first.
    for c in extra {
        if let Some(hit) = resolve_exe_root(c) {
            return Some(hit);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(hint) = xxmi_hint {
        let mut cur_opt = Some(hint);
        while let Some(cur) = cur_opt {
            let cfg_file = cur.join("XXMI Launcher Config.json");
            if cfg_file.is_file() {
                if let Ok(raw) = fs::read_to_string(&cfg_file) {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if let Some(gf) = val
                            .pointer("/Importers/WWMI/Importer/game_folder")
                            .and_then(|v| v.as_str())
                        {
                            if !gf.is_empty() {
                                let p = PathBuf::from(gf);
                                candidates.push(p.join("Wuthering Waves Game"));
                                candidates.push(p);
                            }
                        }
                    }
                }
                break;
            }
            cur_opt = cur.parent();
        }
    }

    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(base) = std::env::var(env_key) {
            let vdf = Path::new(&base)
                .join("Steam")
                .join("steamapps")
                .join("libraryfolders.vdf");
            if vdf.is_file() {
                if let Ok(txt) = fs::read_to_string(&vdf) {
                    for lib in steam_libraries(&txt) {
                        let wuwa_outer = lib
                            .join("steamapps")
                            .join("common")
                            .join("Wuthering Waves");
                        candidates.extend(kuro_launcher_cached_paths(&wuwa_outer));
                        candidates.push(wuwa_outer.join("Wuthering Waves Game"));
                    }
                }
            }
        }
    }

    for letter in 'C'..='Z' {
        let drive = PathBuf::from(format!("{letter}:\\"));
        if !drive.is_dir() {
            continue;
        }
        candidates.push(
            drive
                .join("SteamLibrary")
                .join("steamapps")
                .join("common")
                .join("Wuthering Waves")
                .join("Wuthering Waves Game"),
        );
        candidates.push(drive.join("Wuthering Waves").join("Wuthering Waves Game"));
        candidates.push(
            drive
                .join("Games")
                .join("Wuthering Waves")
                .join("Wuthering Waves Game"),
        );
        candidates.push(
            drive
                .join("Program Files")
                .join("Wuthering Waves")
                .join("Wuthering Waves Game"),
        );
        candidates.push(
            drive
                .join("Program Files")
                .join("Epic Games")
                .join("WutheringWavesj3oFh")
                .join("Wuthering Waves Game"),
        );
    }

    // When multiple installations exist (e.g. an older leftover copy and a freshly updated 4.0 copy),
    // prefer the one with the newest Client-Win64-Shipping.exe binary timestamp.
    let mut best: Option<(std::time::SystemTime, usize, PathBuf)> = None;
    let mut seen = HashSet::new();
    for (idx, c) in candidates.into_iter().enumerate() {
        let Some(hit) = resolve_exe_root(&c) else {
            continue;
        };
        let key = hit.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let mtime = fs::metadata(hit.join(GAME_EXE_REL))
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        let replace = match &best {
            None => true,
            Some((best_t, best_idx, _)) => mtime > *best_t || (mtime == *best_t && idx < *best_idx),
        };
        if replace {
            best = Some((mtime, idx, hit));
        }
    }
    best.map(|(_, _, p)| p)
}

pub fn app_root_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

pub fn find_oodle_dll(extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = extra_dirs.to_vec();
    let exe_root = app_root_dir();
    search_dirs.push(exe_root.join("userdata").join("bin"));
    search_dirs.push(exe_root.join("tools"));
    if let Ok(cwd) = std::env::current_dir() {
        search_dirs.push(cwd.join("userdata").join("bin"));
        search_dirs.push(cwd.join("tools"));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        search_dirs.push(PathBuf::from(appdata).join("FModel"));
    }
    search_dirs.push(PathBuf::from(r"C:\Tools\FModel\Output\.data"));

    let mut seen = HashSet::new();
    for folder in search_dirs {
        let key = folder.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) || !folder.is_dir() {
            continue;
        }
        let direct = folder.join("oodle-data-shared.dll");
        if direct.is_file() {
            return Some(direct);
        }
        if let Ok(rd) = fs::read_dir(&folder) {
            let mut hits: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|s| s.to_str())
                            .map(|n| {
                                let low = n.to_ascii_lowercase();
                                low.starts_with("oo2core_") && low.ends_with("_win64.dll")
                            })
                            .unwrap_or(false)
                })
                .collect();
            hits.sort();
            hits.reverse();
            if let Some(first) = hits.into_iter().next() {
                return Some(first);
            }
        }
    }
    None
}

pub fn ensure_oodle_dll(
    target_dir: &Path,
    extra_dirs: &[PathBuf],
    progress: &dyn Fn(&str),
) -> Result<PathBuf> {
    let mut dirs = vec![target_dir.to_path_buf()];
    dirs.extend_from_slice(extra_dirs);
    if let Some(found) = find_oodle_dll(&dirs) {
        return Ok(found);
    }
    progress("首次直讀遊戲 Pak：正在下載 Oodle 解壓元件（oodle-data-shared.dll，約 0.5 MB）…");
    let archive = download(
        OODLE_WIN64_ZIP,
        &target_dir.join("oodle-win64.zip"),
        "",
        None,
        &|| false,
    )?;
    let res = (|| -> Result<PathBuf> {
        let f = File::open(&archive)?;
        let mut za = ZipArchive::new(f)?;
        for i in 0..za.len() {
            let mut entry = za.by_index(i)?;
            if entry.name().ends_with("oodle-data-shared.dll") {
                fs::create_dir_all(target_dir)?;
                let dest = target_dir.join("oodle-data-shared.dll");
                let mut out = File::create(&dest)?;
                std::io::copy(&mut entry, &mut out)?;
                return Ok(dest);
            }
        }
        bail!("Oodle 壓縮包內找不到 oodle-data-shared.dll")
    })();
    let _ = fs::remove_file(&archive);
    res
}

fn normalize_hex_key(raw: &str) -> Option<String> {
    let clean = raw
        .trim()
        .strip_prefix("0x")
        .or_else(|| raw.trim().strip_prefix("0X"))
        .unwrap_or(raw.trim());
    if clean.len() == 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(format!("0x{}", clean.to_ascii_uppercase()))
    } else {
        None
    }
}

fn normalize_guid(raw: &str) -> Option<String> {
    let clean = raw.trim().replace('-', "");
    if clean.len() == 32 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(clean.to_ascii_uppercase())
    } else {
        None
    }
}

fn merge_key_json_value(
    val: &serde_json::Value,
    main_key: &mut String,
    by_guid: &mut BTreeMap<String, String>,
    allow_overwrite_main: bool,
) {
    if let Some(mk) = val
        .get("mainKey")
        .or_else(|| val.get("MainKey"))
        .and_then(|v| v.as_str())
        .and_then(normalize_hex_key)
    {
        if allow_overwrite_main || main_key.is_empty() {
            *main_key = mk;
        }
    }
    if let Some(arr) = val
        .get("dynamicKeys")
        .or_else(|| val.get("DynamicKeys"))
        .and_then(|v| v.as_array())
    {
        for item in arr {
            let g = item
                .get("guid")
                .or_else(|| item.get("Guid"))
                .and_then(|v| v.as_str())
                .and_then(normalize_guid);
            let k = item
                .get("key")
                .or_else(|| item.get("Key"))
                .and_then(|v| v.as_str())
                .and_then(normalize_hex_key);
            if let (Some(g), Some(k)) = (g, k) {
                by_guid.insert(g, k);
            }
        }
    }
}

fn seed_merged_keys(dest_json: &Path) -> (String, BTreeMap<String, String>) {
    let mut main_key = String::new();
    let mut by_guid: BTreeMap<String, String> = BTreeMap::new();
    if let Ok(emb) = crate::embedded::wuwa_keys_json() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&emb) {
            merge_key_json_value(&val, &mut main_key, &mut by_guid, true);
        }
    }
    if dest_json.is_file() {
        if let Ok(raw) = fs::read_to_string(dest_json) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                merge_key_json_value(&val, &mut main_key, &mut by_guid, true);
            }
        }
    }
    (main_key, by_guid)
}

fn write_merged_keys_json(
    dest_json: &Path,
    main_key: &str,
    by_guid: &BTreeMap<String, String>,
) -> Result<serde_json::Value> {
    let dyn_list: Vec<serde_json::Value> = by_guid
        .iter()
        .map(|(g, k)| serde_json::json!({"guid": g, "key": k}))
        .collect();
    let out = serde_json::json!({"mainKey": main_key, "dynamicKeys": dyn_list});
    if let Some(par) = dest_json.parent() {
        fs::create_dir_all(par)?;
    }
    fs::write(dest_json, serde_json::to_string_pretty(&out)?)?;
    Ok(out)
}

pub fn refresh_wuwa_keys(dest_json: &Path) -> Result<serde_json::Value> {
    let raw_remote = fetch_text(WUWA_KEYS_URL)?;
    let remote: serde_json::Value = serde_json::from_str(&raw_remote)?;
    let (mut main_key, mut by_guid) = seed_merged_keys(dest_json);
    merge_key_json_value(&remote, &mut main_key, &mut by_guid, true);
    write_merged_keys_json(dest_json, &main_key, &by_guid)
}

pub fn import_custom_wuwa_keys(dest_json: &Path, raw_text: &str) -> Result<serde_json::Value> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        bail!("未輸入任何金鑰內容");
    }
    let mut parsed_main = String::new();
    let mut parsed_dyn: BTreeMap<String, String> = BTreeMap::new();

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        merge_key_json_value(&val, &mut parsed_main, &mut parsed_dyn, true);
        if let Some(per_dir) = val.get("PerDirectory").and_then(|v| v.as_object()) {
            for entry in per_dir.values() {
                if let Some(aes) = entry.get("AesKeys") {
                    merge_key_json_value(aes, &mut parsed_main, &mut parsed_dyn, true);
                }
            }
        }
        if let Some(arr) = val.as_array() {
            for item in arr {
                let g = item
                    .get("guid")
                    .or_else(|| item.get("Guid"))
                    .and_then(|v| v.as_str())
                    .and_then(normalize_guid);
                let k = item
                    .get("key")
                    .or_else(|| item.get("Key"))
                    .and_then(|v| v.as_str())
                    .and_then(normalize_hex_key);
                if let (Some(g), Some(k)) = (g, k) {
                    parsed_dyn.insert(g, k);
                }
            }
        }
        if let Some(obj) = val.as_object() {
            for (k_str, v_val) in obj {
                if let (Some(g), Some(k)) = (
                    normalize_guid(k_str),
                    v_val.as_str().and_then(normalize_hex_key),
                ) {
                    parsed_dyn.insert(g, k);
                }
            }
        }
    }

    if parsed_main.is_empty() && parsed_dyn.is_empty() {
        for raw_line in trimmed.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            let parts: Vec<&str> = line
                .split(|c: char| c == '=' || c == ':' || c == ',' || c.is_whitespace())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() >= 2 {
                if let (Some(g), Some(k)) = (normalize_guid(parts[0]), normalize_hex_key(parts[1])) {
                    parsed_dyn.insert(g, k);
                    continue;
                }
            }
            if parts.len() == 1 {
                if let Some(mk) = normalize_hex_key(parts[0]) {
                    parsed_main = mk;
                }
            }
        }
    }

    let imported_entries = usize::from(!parsed_main.is_empty()) + parsed_dyn.len();
    if imported_entries == 0 {
        bail!("未解析到有效的 256-bit AES 金鑰（支援 wuwa_keys.json、FModel AppSettings.json、64 碼 0x... 主金鑰，或 GUID=0xKEY 格式）");
    }

    let (mut main_key, mut by_guid) = seed_merged_keys(dest_json);
    if !parsed_main.is_empty() {
        main_key = parsed_main;
    }
    for (g, k) in parsed_dyn {
        by_guid.insert(g, k);
    }
    write_merged_keys_json(dest_json, &main_key, &by_guid)?;
    Ok(serde_json::json!({
        "main_key_set": !main_key.is_empty(),
        "dynamic_keys": by_guid.len(),
        "imported_entries": imported_entries,
        "path": dest_json.to_string_lossy(),
    }))
}

pub fn free_space_mb(folder: &Path) -> f64 {
    let mut probe = folder.to_path_buf();
    while !probe.exists() {
        let Some(p) = probe.parent() else {
            break;
        };
        probe = p.to_path_buf();
    }
    let w = to_wide(&probe.to_string_lossy());
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok != 0 {
        avail as f64 / 1_048_576.0
    } else {
        0.0
    }
}

/// 「開啟發布頁」只允許本工具自己的 GitHub 倉庫頁面，避免介面把任意字串交給 ShellExecute。
pub fn is_release_page_url(url: &str) -> bool {
    const PREFIX: &str = "https://github.com/HZEchord/WavesAnimationImporter/";
    url.starts_with(PREFIX)
        && url.len() <= 300
        && url
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/:.-_~%#?=&".contains(c))
        && !url.contains("..")
}

pub fn parse_semver(s: &str) -> (u32, u32, u32) {
    let clean = s.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next().unwrap_or("");
    let mut it = core.split('.');
    let major = it.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let minor = it.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let patch = it.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    (major, minor, patch)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub download_url: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub sha256: String,
    pub notes: String,
}

pub fn check_app_update_from_release(release: &serde_json::Value, current: &str) -> Result<AppUpdateInfo> {
    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if tag.is_empty() {
        bail!("GitHub release JSON 缺少 tag_name");
    }
    let latest_clean = tag.trim_start_matches(['v', 'V']).to_string();
    let release_url = release
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or(WAI_RELEASES_PAGE)
        .to_string();
    let notes = release
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut download_url = String::new();
    let mut asset_name = String::new();
    let mut asset_size = 0u64;
    let mut sha256 = String::new();
    if let Some(assets) = release.get("assets").and_then(|v| v.as_array()) {
        for asset in assets {
            let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let url = asset
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if name.to_ascii_lowercase().ends_with(".zip") && url.starts_with(WAI_DOWNLOAD_PREFIX) {
                download_url = url.to_string();
                asset_name = name.to_string();
                asset_size = asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                sha256 = asset
                    .get("digest")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .strip_prefix("sha256:")
                    .unwrap_or("")
                    .to_string();
                break;
            }
        }
    }

    Ok(AppUpdateInfo {
        current_version: current.to_string(),
        latest_version: latest_clean.clone(),
        has_update: parse_semver(&latest_clean) > parse_semver(current),
        release_url,
        download_url,
        asset_name,
        asset_size,
        sha256,
        notes,
    })
}

pub fn check_app_update() -> Result<AppUpdateInfo> {
    let raw = fetch_text(WAI_RELEASE_API)?;
    let val: serde_json::Value = serde_json::from_str(&raw)?;
    check_app_update_from_release(&val, env!("CARGO_PKG_VERSION"))
}

fn find_file_recursive(dir: &Path, filename: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if ent.file_name().to_string_lossy().eq_ignore_ascii_case(filename) {
                return Some(p);
            }
        }
    }
    None
}

pub fn apply_self_update(info: &AppUpdateInfo, progress: &dyn Fn(&str)) -> Result<PathBuf> {
    if !info.has_update {
        bail!("目前已經是最新版本（v{}）。", info.current_version);
    }
    if !info.download_url.starts_with(WAI_DOWNLOAD_PREFIX) {
        bail!("更新檔案位址不在官方發布頁內：{}", info.download_url);
    }
    let current_exe = std::env::current_exe().context("無法取得目前執行檔路徑")?;
    let exe_dir = current_exe
        .parent()
        .context("無法取得執行檔所在目錄")?
        .to_path_buf();
    let stage = std::env::temp_dir().join(format!("wai_self_update_{}", std::process::id()));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    fs::create_dir_all(&stage)?;

    let res = (|| -> Result<PathBuf> {
        let fname = if info.asset_name.is_empty() {
            "update.zip"
        } else {
            info.asset_name.as_str()
        };
        let zip_path = stage.join(fname);
        progress(&format!(
            "下載新版 v{}（{:.2} MB）…",
            info.latest_version,
            info.asset_size as f64 / 1_048_576.0
        ));
        download(&info.download_url, &zip_path, &info.sha256, None, &|| false)?;
        progress("解壓縮並驗證更新檔案…");
        let unpack = stage.join("unpack");
        safe_extract(&zip_path, &unpack)?;
        let new_exe = find_file_recursive(&unpack, "WavesAnimationImporter.exe")
            .context("更新壓縮包內找不到 WavesAnimationImporter.exe")?;

        let old_exe = current_exe.with_extension("exe.old");
        if old_exe.exists() {
            let _ = fs::remove_file(&old_exe);
        }
        fs::rename(&current_exe, &old_exe)
            .with_context(|| format!("無法備份舊版執行檔：{}", old_exe.display()))?;
        if let Err(err) = fs::copy(&new_exe, &current_exe) {
            let _ = fs::rename(&old_exe, &current_exe);
            return Err(err.into());
        }
        if let Some(readme) = find_file_recursive(&unpack, "使用說明.txt") {
            let _ = fs::copy(&readme, exe_dir.join("使用說明.txt"));
        }
        if let Some(ai_doc) = find_file_recursive(&unpack, "AI排錯與架構指南.md") {
            let _ = fs::copy(&ai_doc, exe_dir.join("AI排錯與架構指南.md"));
        }
        progress("更新完成，準備重新啟動新版啟動器…");
        Ok(current_exe.clone())
    })();

    let _ = fs::remove_dir_all(&stage);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_root_is_found_from_any_nearby_level() {
        let base = std::env::temp_dir().join(format!("wai_game_root_{}", std::process::id()));
        let game = base.join("Wuthering Waves").join("Wuthering Waves Game");
        let paks = game.join("Client").join("Content").join("Paks");
        fs::create_dir_all(&paks).unwrap();
        for picked in [game.clone(), base.join("Wuthering Waves"), game.join("Client"), paks] {
            assert_eq!(game_root_of(&picked), Some(game.clone()), "{}", picked.display());
        }
        assert_eq!(game_root_of(&base), None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn release_page_url_is_restricted_to_own_repo() {
        assert!(is_release_page_url(WAI_RELEASES_PAGE));
        assert!(is_release_page_url(
            "https://github.com/HZEchord/WavesAnimationImporter/releases/tag/v1.2.0"
        ));
        for bad in [
            "C:\\Windows\\System32\\calc.exe",
            "calc.exe",
            "\\\\host\\share\\x.exe",
            "file:///C:/Windows/System32/calc.exe",
            "https://github.com/Someone/Else/releases",
            "https://github.com/HZEchord/WavesAnimationImporter/../../evil",
            "https://github.com/HZEchord/WavesAnimationImporter/x y",
            "https://github.com/HZEchord/WavesAnimationImporter/\"&calc",
            "",
        ] {
            assert!(!is_release_page_url(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn semver_parsing_and_update_detection() {
        assert_eq!(parse_semver("v1.1.0"), (1, 1, 0));
        assert_eq!(parse_semver("1.2.10-beta1"), (1, 2, 10));
        assert!(parse_semver("v1.2.0") > parse_semver("1.1.0"));
        assert!(parse_semver("1.1.0") == parse_semver("v1.1.0"));

        let mock = serde_json::json!({
            "tag_name": "v1.2.0",
            "html_url": "https://github.com/HZEchord/WavesAnimationImporter/releases/tag/v1.2.0",
            "body": "Test notes",
            "assets": [{
                "name": "WavesAnimationImporter-1.2.0.zip",
                "size": 1950000,
                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "browser_download_url": "https://github.com/HZEchord/WavesAnimationImporter/releases/download/v1.2.0/WavesAnimationImporter-1.2.0.zip"
            }]
        });
        let info = check_app_update_from_release(&mock, "1.1.0").unwrap();
        assert!(info.has_update);
        assert_eq!(info.latest_version, "1.2.0");
        assert_eq!(info.asset_name, "WavesAnimationImporter-1.2.0.zip");
        let same = check_app_update_from_release(&mock, "1.2.0").unwrap();
        assert!(!same.has_update);
    }

    #[test]
    fn custom_wuwa_keys_import_json_and_plain_hex() {
        let dir = std::env::temp_dir().join(format!("wai_keys_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("wuwa_keys.json");

        let guid_a = "00112233445566778899AABBCCDDEEFF";
        let key_a = "0x0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let res1 = import_custom_wuwa_keys(&dest, &format!("{guid_a}={key_a}\n")).unwrap();
        assert_eq!(res1["imported_entries"].as_u64().unwrap(), 1);
        assert!(res1["dynamic_keys"].as_u64().unwrap() >= 524);

        let fmodel = serde_json::json!({
            "PerDirectory": {
                "Wuthering": {
                    "AesKeys": {
                        "mainKey": "0xAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                        "dynamicKeys": [
                            {"guid": "ffeeddcc-bbaa-9988-7766-554433221100", "key": key_a}
                        ]
                    }
                }
            }
        });
        let res2 = import_custom_wuwa_keys(&dest, &fmodel.to_string()).unwrap();
        assert_eq!(res2["imported_entries"].as_u64().unwrap(), 2);
        let saved = fs::read_to_string(&dest).unwrap();
        assert!(saved.contains("FFEEDDCCBBAA99887766554433221100"));

        let _ = fs::remove_dir_all(&dir);
    }
}
