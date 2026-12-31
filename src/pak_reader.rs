use crate::bake::write_atomic;
use crate::deps;
use crate::embedded;
use crate::face_morph::{has_morph_buffers, morph_vertex_count, MORPH_CHANNELS, NUM_CHANNELS};
use crate::fmodel_char::{
    classify_primitive, compact_primitive_bones, resolve_role_codename, write_character_bundle,
    write_dds_bc3, write_dds_block, write_dds_rgba8, BundleSummary, PrimCloud, DXGI_BC1_UNORM,
    DXGI_BC1_UNORM_SRGB, DXGI_BC3_UNORM, DXGI_BC3_UNORM_SRGB, DXGI_BC5_UNORM, DXGI_BC7_UNORM,
    DXGI_BC7_UNORM_SRGB, MAX_TEXTURE_SIZE,
};
use crate::math::{mat4_mul, MAT4_IDENTITY};
use crate::skeleton::{BoneJson, SectionDef};
use anyhow::{anyhow, bail, Context, Result};
use bcn_decode::{decode_rgba8_to_vec, Format as BcnFormat};
use flate2::read::ZlibDecoder;
use half::f16;
use regex::Regex;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const PAK_MAGIC: u32 = 0x5A6F_12E1;
pub const UASSET_TAG: u32 = 0x9E2A_83C1;
pub const ROLE_PREFIX: &str = "Client/Content/Aki/Character/Role/";
pub const CHARACTER_PREFIX: &str = "Client/Content/Aki/Character/";
const BC7PREP_MODE_SIZES: [usize; 10] = [16, 16, 16, 16, 16, 16, 16, 16, 16, 4];
const BC7PREP_SPLIT_POINTS: [usize; 10] = [8, 8, 12, 12, 6, 8, 8, 12, 0, 0];

pub fn wuwa_target_candidates(ch: &str) -> &'static [&'static str] {
    match ch {
        "A" => &["A", "M_A", "Aa"],
        "I" => &["I", "M_I"],
        "U" => &["U", "M_U"],
        "E" => &["E", "M_E"],
        "O" => &["O", "M_O"],
        "M_Smile_L" => &["M_Smile_L"],
        "M_Smile_R" => &["M_Smile_R"],
        "M_Laugh" => &["M_Laugh", "M_OpenSmall"],
        "E_Close" => &["E_Close"],
        "E_Smile_L" => &["E_Smile_L"],
        "E_Smile_R" => &["E_Smile_R"],
        "B_Happy" => &["B_Happy", "B_Cheerful"],
        "B_Sad" => &["B_Sad"],
        "B_Anger" => &["B_Anger"],
        "Pupil_L" => &["Pupil_L"],
        "Pupil_R" => &["Pupil_R"],
        _ => &[],
    }
}

pub trait AssetStore {
    fn list_files(&self) -> Vec<String>;
    fn has_file(&self, vfs_path: &str) -> bool;
    fn read_file(
        &mut self,
        vfs_path: &str,
        byte_offset: usize,
        byte_length: isize,
        progress: &dyn Fn(&str),
    ) -> Result<Vec<u8>>;
}

// ==============================================================================
// 1. Windows bcrypt.dll AES-256-ECB + dynamic Oodle DLL
// ==============================================================================
#[link(name = "bcrypt")]
extern "system" {
    fn BCryptOpenAlgorithmProvider(
        ph_algorithm: *mut *mut c_void,
        psz_alg_id: *const u16,
        psz_implementation: *const u16,
        dw_flags: u32,
    ) -> i32;
    fn BCryptSetProperty(
        h_object: *mut c_void,
        psz_property: *const u16,
        pb_input: *const u8,
        cb_input: u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptGenerateSymmetricKey(
        h_algorithm: *mut c_void,
        ph_key: *mut *mut c_void,
        pb_key_object: *mut u8,
        cb_key_object: u32,
        pb_secret: *const u8,
        cb_secret: u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptDecrypt(
        h_key: *mut c_void,
        pb_input: *const u8,
        cb_input: u32,
        p_padding_info: *const c_void,
        pb_iv: *mut u8,
        cb_iv: u32,
        pb_output: *mut u8,
        cb_output: u32,
        pcb_result: *mut u32,
        dw_flags: u32,
    ) -> i32;
    fn BCryptDestroyKey(h_key: *mut c_void) -> i32;
    fn BCryptCloseAlgorithmProvider(h_algorithm: *mut c_void, dw_flags: u32) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *const c_void;
    fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct WinAesEcb {
    alg: *mut c_void,
    keys: HashMap<Vec<u8>, *mut c_void>,
}

impl WinAesEcb {
    pub fn new() -> Result<Self> {
        let mut alg: *mut c_void = std::ptr::null_mut();
        let aes_w = wide_z("AES");
        let st = unsafe {
            BCryptOpenAlgorithmProvider(&mut alg, aes_w.as_ptr(), std::ptr::null(), 0)
        };
        if st != 0 {
            bail!("BCryptOpenAlgorithmProvider 失敗：{st:#x}");
        }
        let prop_w = wide_z("ChainingMode");
        let val_w = wide_z("ChainingModeECB");
        let val_bytes =
            unsafe { std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2) };
        let st2 = unsafe {
            BCryptSetProperty(
                alg,
                prop_w.as_ptr(),
                val_bytes.as_ptr(),
                val_bytes.len() as u32,
                0,
            )
        };
        if st2 != 0 {
            unsafe {
                BCryptCloseAlgorithmProvider(alg, 0);
            }
            bail!("BCryptSetProperty 失敗：{st2:#x}");
        }
        Ok(Self {
            alg,
            keys: HashMap::new(),
        })
    }

    pub fn decrypt(&mut self, key32: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        let hkey = match self.keys.get(key32) {
            Some(&k) => k,
            None => {
                let mut k: *mut c_void = std::ptr::null_mut();
                let st = unsafe {
                    BCryptGenerateSymmetricKey(
                        self.alg,
                        &mut k,
                        std::ptr::null_mut(),
                        0,
                        key32.as_ptr(),
                        key32.len() as u32,
                        0,
                    )
                };
                if st != 0 {
                    bail!("BCryptGenerateSymmetricKey 失敗：{st:#x}");
                }
                self.keys.insert(key32.to_vec(), k);
                k
            }
        };
        let aligned = data.len() & !15;
        if aligned == 0 {
            return Ok(data.to_vec());
        }
        let mut out = vec![0u8; data.len()];
        let mut res_len: u32 = 0;
        let st = unsafe {
            BCryptDecrypt(
                hkey,
                data.as_ptr(),
                aligned as u32,
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                out.as_mut_ptr(),
                aligned as u32,
                &mut res_len,
                0,
            )
        };
        if st != 0 {
            bail!("BCryptDecrypt 失敗：{st:#x}");
        }
        if aligned < data.len() {
            out[aligned..].copy_from_slice(&data[aligned..]);
        }
        let valid_end = (res_len as usize) + (data.len() - aligned);
        out.truncate(valid_end);
        Ok(out)
    }
}

impl Drop for WinAesEcb {
    fn drop(&mut self) {
        for &h in self.keys.values() {
            if !h.is_null() {
                unsafe {
                    BCryptDestroyKey(h);
                }
            }
        }
        self.keys.clear();
        if !self.alg.is_null() {
            unsafe {
                BCryptCloseAlgorithmProvider(self.alg, 0);
            }
            self.alg = std::ptr::null_mut();
        }
    }
}

type OodleDecompressFn = unsafe extern "system" fn(
    *const u8,
    isize,
    *mut u8,
    isize,
    i32,
    i32,
    i32,
    *const c_void,
    isize,
    *const c_void,
    *const c_void,
    *const c_void,
    isize,
    i32,
) -> isize;

struct OodleLib {
    handle: *mut c_void,
    decompress: OodleDecompressFn,
}

impl OodleLib {
    fn load(dll_path: &Path) -> Result<Self> {
        let w = wide_z(&dll_path.to_string_lossy());
        let h = unsafe { LoadLibraryW(w.as_ptr()) };
        if h.is_null() {
            bail!(
                "載入 Oodle DLL 失敗（{}）：{}",
                dll_path.display(),
                std::io::Error::last_os_error()
            );
        }
        let proc = unsafe { GetProcAddress(h, b"OodleLZ_Decompress\0".as_ptr()) };
        if proc.is_null() {
            unsafe {
                FreeLibrary(h);
            }
            bail!("DLL 內找不到 OodleLZ_Decompress：{}", dll_path.display());
        }
        let decompress: OodleDecompressFn = unsafe { std::mem::transmute(proc) };
        Ok(Self {
            handle: h,
            decompress,
        })
    }

    fn decompress(&self, src: &[u8], uncomp_len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0u8; uncomp_len];
        let got = unsafe {
            (self.decompress)(
                src.as_ptr(),
                src.len() as isize,
                out.as_mut_ptr(),
                uncomp_len as isize,
                0,
                0,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                3,
            )
        };
        if got != uncomp_len as isize {
            bail!("Oodle 解壓失敗：預期 {uncomp_len}，實得 {got}");
        }
        Ok(out)
    }
}

impl Drop for OodleLib {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                FreeLibrary(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

fn parse_hex_key(raw: &str) -> Option<Vec<u8>> {
    let mut s = raw.trim();
    if let Some(r) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        s = r;
    }
    if s.len() != 64 {
        return None;
    }
    let mut out = Vec::with_capacity(32);
    for i in 0..32 {
        let byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
        out.push(byte);
    }
    Some(out)
}

fn merge_keys_json(
    json_str: &str,
    main_key: &mut Vec<u8>,
    dyn_keys: &mut HashMap<String, Vec<u8>>,
) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json_str) else {
        return;
    };
    if let Some(mk_str) = val.get("mainKey").and_then(|v| v.as_str()) {
        if let Some(mk) = parse_hex_key(mk_str) {
            *main_key = mk;
        }
    }
    if let Some(arr) = val.get("dynamicKeys").and_then(|v| v.as_array()) {
        for item in arr {
            let g = item
                .get("guid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_uppercase()
                .replace('-', "");
            if g.len() == 32 {
                if let Some(k) = item.get("key").and_then(|v| v.as_str()).and_then(parse_hex_key) {
                    dyn_keys.insert(g, k);
                }
            }
        }
    }
}

pub fn default_writable_keys_path(skeleton_dir: &Path) -> PathBuf {
    let is_skel_dir = skeleton_dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("skeletons"))
        .unwrap_or(false);
    if is_skel_dir {
        if let Some(par) = skeleton_dir.parent() {
            let par_is_userdata = par
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("userdata"))
                .unwrap_or(false);
            if par_is_userdata {
                return par.join("wuwa_keys.json");
            }
            return par.join("userdata").join("wuwa_keys.json");
        }
    }
    skeleton_dir.join("wuwa_keys.json")
}

pub fn load_wuwa_aes_keys(
    skeleton_dir: &Path,
    extra_json: Option<&Path>,
) -> (Vec<u8>, HashMap<String, Vec<u8>>) {
    let mut main_key = Vec::new();
    let mut dyn_keys = HashMap::new();
    if let Ok(emb) = embedded::wuwa_keys_json() {
        merge_keys_json(&emb, &mut main_key, &mut dyn_keys);
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let fcfg = Path::new(&appdata).join("FModel").join("AppSettings.json");
        if fcfg.is_file() {
            if let Ok(raw) = fs::read_to_string(&fcfg) {
                if let Ok(cfg) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(per_dir) = cfg.get("PerDirectory").and_then(|v| v.as_object()) {
                        for entry in per_dir.values() {
                            if let Some(aes) = entry.get("AesKeys") {
                                if main_key.is_empty() {
                                    if let Some(mk) = aes
                                        .get("mainKey")
                                        .and_then(|v| v.as_str())
                                        .and_then(parse_hex_key)
                                    {
                                        main_key = mk;
                                    }
                                }
                                if let Some(arr) = aes.get("dynamicKeys").and_then(|v| v.as_array())
                                {
                                    for item in arr {
                                        let g = item
                                            .get("guid")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_ascii_uppercase()
                                            .replace('-', "");
                                        if g.len() == 32 {
                                            if let Some(k) = item
                                                .get("key")
                                                .and_then(|v| v.as_str())
                                                .and_then(parse_hex_key)
                                            {
                                                dyn_keys.insert(g, k);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let mut candidates = vec![skeleton_dir.join("wuwa_keys.json")];
    if let Some(par) = skeleton_dir.parent() {
        candidates.push(par.join("tools").join("wuwa_keys.json"));
        candidates.push(par.join("userdata").join("wuwa_keys.json"));
        candidates.push(par.join("wuwa_keys.json"));
    }
    if let Some(extra) = extra_json {
        candidates.push(extra.to_path_buf());
    }
    let mut seen = HashSet::new();
    for src in candidates {
        let key = src.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if src.is_file() {
            if let Ok(raw) = fs::read_to_string(&src) {
                merge_keys_json(&raw, &mut main_key, &mut dyn_keys);
            }
        }
    }
    (main_key, dyn_keys)
}

// ==============================================================================
// 2. Kuro UE 4.26 Pak v12 Reader & DirectoryAssetStore
// ==============================================================================
/// Takes `n` bytes at `*pos`. A damaged pak (or a wrong key) yields arbitrary offsets, and the
/// release build aborts on panic, so index parsing must never slice unchecked.
fn take<'a>(buf: &'a [u8], pos: &mut usize, n: usize) -> Result<&'a [u8]> {
    let end = pos
        .checked_add(n)
        .filter(|&e| e <= buf.len())
        .context("unexpected end of pak index")?;
    let out = &buf[*pos..end];
    *pos = end;
    Ok(out)
}

fn take_i32(buf: &[u8], pos: &mut usize) -> Result<i32> {
    Ok(i32::from_le_bytes(take(buf, pos, 4)?.try_into().unwrap()))
}

fn take_i64(buf: &[u8], pos: &mut usize) -> Result<i64> {
    Ok(i64::from_le_bytes(take(buf, pos, 8)?.try_into().unwrap()))
}

fn take_len(buf: &[u8], pos: &mut usize) -> Result<usize> {
    usize::try_from(take_i32(buf, pos)?).context("negative length in pak index")
}

/// Reads `size` bytes at `off`, refusing ranges outside the file before allocating.
fn read_file_range(f: &mut File, fsize: u64, off: i64, size: i64) -> Result<Vec<u8>> {
    let (o, n) = (u64::try_from(off)?, u64::try_from(size)?);
    if o.checked_add(n).map_or(true, |end| end > fsize) {
        bail!("pak index range is outside the file");
    }
    f.seek(SeekFrom::Start(o))?;
    let mut out = vec![0u8; n as usize];
    f.read_exact(&mut out)?;
    Ok(out)
}

fn read_fstring_buf(buf: &[u8], mut pos: usize) -> Result<(String, usize)> {
    if pos + 4 > buf.len() {
        bail!("unexpected EOF reading FString length");
    }
    let length = i32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap());
    pos += 4;
    if length == 0 {
        return Ok((String::new(), pos));
    }
    if length < 0 {
        let byte_len = length.unsigned_abs() as usize * 2;
        if pos + byte_len > buf.len() {
            bail!("unexpected EOF reading UTF-16 FString");
        }
        let u16s: Vec<u16> = buf[pos..pos + byte_len]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let s = String::from_utf16_lossy(&u16s)
            .trim_end_matches('\0')
            .to_string();
        return Ok((s, pos + byte_len));
    }
    let byte_len = length as usize;
    if pos + byte_len > buf.len() {
        bail!("unexpected EOF reading UTF-8 FString");
    }
    let s = String::from_utf8_lossy(&buf[pos..pos + byte_len])
        .trim_end_matches('\0')
        .to_string();
    Ok((s, pos + byte_len))
}

#[derive(Debug, Clone)]
pub struct KuroPakEntry {
    pub offset: i64,
    pub comp_size: i64,
    pub uncomp_size: i64,
    pub comp_method_idx: usize,
    pub encrypted: bool,
    pub comp_block_size: i64,
    pub header_size: usize,
    pub extra_flag: u8,
    pub blocks: Vec<(usize, usize)>,
}

pub fn decode_kuro_v12_entry(buf: &[u8], mut pos: usize) -> Result<KuroPakEntry> {
    if pos + 5 > buf.len() {
        bail!("KuroPakEntry truncated");
    }
    let value = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap());
    pos += 4;
    let extra_flag = buf[pos];
    pos += 1;

    let comp_block_count = (value & 0xFFFF) as usize;
    let size_32 = ((value >> 16) & 0x3F) as usize;
    let encrypted = (value & (1 << 22)) != 0;
    let comp_method_idx = ((value >> 23) & 0x3F) as usize;
    let is_size_32 = (value & (1 << 29)) != 0;
    let is_uncomp_32 = (value & (1 << 30)) != 0;
    let is_offset_32 = (value & (1 << 31)) != 0;

    let uncomp_size = if is_uncomp_32 {
        let v = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as i64;
        pos += 4;
        v
    } else {
        let v = i64::from_le_bytes(buf[pos..pos + 8].try_into().unwrap());
        pos += 8;
        v
    };

    let offset = if is_offset_32 {
        let v = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as i64;
        pos += 4;
        v
    } else {
        let v = i64::from_le_bytes(buf[pos..pos + 8].try_into().unwrap());
        pos += 8;
        v
    };

    let comp_size = if comp_method_idx != 0 {
        if is_size_32 {
            let v = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as i64;
            pos += 4;
            v
        } else {
            let v = i64::from_le_bytes(buf[pos..pos + 8].try_into().unwrap());
            pos += 8;
            v
        }
    } else {
        uncomp_size
    };

    let header_size = 53 + if comp_method_idx != 0 {
        4 + comp_block_count * 16
    } else {
        0
    };
    let mut blocks = Vec::new();
    let comp_block_size = if comp_block_count > 0 {
        let cbs = if uncomp_size < 65536 && size_32 != 0x3F {
            if comp_block_count == 1 {
                uncomp_size
            } else {
                (size_32 << 11) as i64
            }
        } else if size_32 == 0x3F {
            let v = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as i64;
            pos += 4;
            v
        } else {
            (size_32 << 11) as i64
        };

        if comp_block_count == 1 && !encrypted {
            blocks.push((header_size, header_size + comp_size as usize));
        } else {
            let mut cur = header_size;
            for _ in 0..comp_block_count {
                let bsize = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4;
                let aligned = if encrypted { (bsize + 15) & !15 } else { bsize };
                blocks.push((cur, cur + bsize));
                cur += aligned;
            }
        }
        cbs
    } else {
        0
    };

    Ok(KuroPakEntry {
        offset,
        comp_size,
        uncomp_size,
        comp_method_idx,
        encrypted,
        comp_block_size,
        header_size,
        extra_flag,
        blocks,
    })
}

fn dir_has_pak(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            e.path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pak"))
        })
    })
}

fn pak_priority_key(pak_path: &Path) -> (u8, String) {
    let s = pak_path.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let is_saved = u8::from(s.contains("/saved/"));
    let is_p = u8::from(
        pak_path
            .file_stem()
            .and_then(|x| x.to_str())
            .map(|n| n.to_ascii_lowercase().ends_with("_p"))
            .unwrap_or(false),
    );
    let fname = pak_path
        .file_name()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    (is_saved * 2 + is_p, fname)
}

#[derive(Clone)]
struct PakIndexRecord {
    canonical_vfs: String,
    pak_path: PathBuf,
    key: Option<Vec<u8>>,
    comps: Vec<String>,
    encoded_entries: Arc<Vec<u8>>,
    eoff: usize,
}

/// What happened while opening the game's paks; explains an empty character list.
#[derive(Debug, Clone, Default)]
pub struct PakScan {
    pub total: usize,
    pub mounted: usize,
    pub missing_key: usize,
    pub failed: usize,
}

enum PakMount {
    Mounted,
    MissingKey,
}

pub struct KuroPakStore {
    pub scan: PakScan,
    pub game_dir: PathBuf,
    pub skeleton_dir: PathBuf,
    pub tools_dir: PathBuf,
    pub user_keys_json: Option<PathBuf>,
    path_filter: String,
    aes: WinAesEcb,
    oodle: Option<OodleLib>,
    main_key: Vec<u8>,
    dyn_keys: HashMap<String, Vec<u8>>,
    index: HashMap<String, PakIndexRecord>,
    mounted_paks: HashSet<PathBuf>,
    refreshed_keys_once: bool,
}

impl KuroPakStore {
    pub fn new(
        game_dir: &Path,
        skeleton_dir: &Path,
        tools_dir: Option<&Path>,
        user_keys_json: Option<&Path>,
        include_hd: bool,
        path_filter: &str,
        progress: &dyn Fn(&str),
    ) -> Result<Self> {
        let tdir = tools_dir
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| skeleton_dir.parent().unwrap_or(skeleton_dir).join("userdata").join("bin"));
        let (main_key, dyn_keys) = load_wuwa_aes_keys(skeleton_dir, user_keys_json);
        let mut store = Self {
            scan: PakScan::default(),
            game_dir: game_dir.to_path_buf(),
            skeleton_dir: skeleton_dir.to_path_buf(),
            tools_dir: tdir,
            user_keys_json: user_keys_json.map(|p| p.to_path_buf()),
            path_filter: path_filter.to_ascii_lowercase(),
            aes: WinAesEcb::new()?,
            oodle: None,
            main_key,
            dyn_keys,
            index: HashMap::new(),
            mounted_paks: HashSet::new(),
            refreshed_keys_once: false,
        };
        store.mount_paks(include_hd, progress)?;
        Ok(store)
    }

    fn collect_pak_files(&self, include_hd: bool) -> Vec<PathBuf> {
        let content = self.game_dir.join("Client").join("Content");
        let mut roots = vec![content.join("Paks")];
        if include_hd {
            // The textures live in a folder named after the quality the player downloaded
            // ("HD", "UHD"), and only that one may exist.
            if let Ok(rd) = fs::read_dir(&content) {
                let mut tiers: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| *p != roots[0] && dir_has_pak(p))
                    .collect();
                tiers.sort();
                roots.extend(tiers);
            }
        }
        let saved = self.game_dir.join("Client").join("Saved");
        if saved.is_dir() {
            roots.push(saved);
        }
        let mut paks = Vec::new();
        let mut seen = HashSet::new();
        for r in roots {
            if !r.is_dir() {
                continue;
            }
            let mut stack = vec![r];
            while let Some(d) = stack.pop() {
                if let Ok(rd) = fs::read_dir(&d) {
                    for ent in rd.flatten() {
                        let p = ent.path();
                        if p.is_dir() {
                            stack.push(p);
                        } else if p
                            .extension()
                            .and_then(|s| s.to_str())
                            .map(|e| e.eq_ignore_ascii_case("pak"))
                            .unwrap_or(false)
                        {
                            let low = p.to_string_lossy().to_ascii_lowercase();
                            if low.contains("krsdk") || low.contains("video") {
                                continue;
                            }
                            let fname_low = p
                                .file_name()
                                .and_then(|s| s.to_str())
                                .map(|s| s.to_ascii_lowercase())
                                .unwrap_or_default();
                            if !include_hd && (fname_low.contains("-hd-") || fname_low.contains("-uhd-")) {
                                continue;
                            }
                            if seen.insert(p.clone()) {
                                paks.push(p);
                            }
                        }
                    }
                }
            }
        }
        paks.sort_by_key(|p| pak_priority_key(p));
        paks
    }

    pub fn mount_paks(&mut self, include_hd: bool, progress: &dyn Fn(&str)) -> Result<()> {
        let paks: Vec<PathBuf> = self
            .collect_pak_files(include_hd)
            .into_iter()
            .filter(|p| !self.mounted_paks.contains(p))
            .collect();
        if paks.is_empty() {
            crate::diag::warn(
                "PAK",
                &format!("找不到任何 .pak 檔案：{}", self.game_dir.display()),
            );
            return Ok(());
        }
        let total = paks.len();
        let content = self.game_dir.join("Client").join("Content");
        let folders: std::collections::BTreeSet<String> = paks
            .iter()
            .filter_map(|p| p.parent()?.strip_prefix(&content).ok())
            .map(|p| p.display().to_string())
            .collect();
        progress(&format!("掃描鳴潮遊戲封包索引（共 {total} 個 .pak）…"));
        self.scan.total += total;
        let mut last_report = std::time::Instant::now();
        for (i, pak_path) in paks.into_iter().enumerate() {
            if last_report.elapsed().as_secs() >= 2 {
                progress(&format!("讀取遊戲封包索引 {i}/{total}…"));
                last_report = std::time::Instant::now();
            }
            match self.mount_single_pak(&pak_path, progress) {
                Ok(PakMount::Mounted) => self.scan.mounted += 1,
                Ok(PakMount::MissingKey) => self.scan.missing_key += 1,
                Err(e) => {
                    self.scan.failed += 1;
                    if self.scan.failed <= 20 {
                        crate::diag::warn(
                            "PAK",
                            &format!("讀取封包失敗：{}：{e:#}", pak_path.display()),
                        );
                    }
                }
            }
            self.mounted_paks.insert(pak_path);
        }
        crate::diag::info(
            "PAK",
            &format!(
                "封包掃描結果：game_dir={} folders={folders:?} total={} mounted={} missing_key={} failed={} files={}",
                self.game_dir.display(),
                self.scan.total,
                self.scan.mounted,
                self.scan.missing_key,
                self.scan.failed,
                self.index.len()
            ),
        );
        Ok(())
    }

    /// The reason why no character could be read, with the next step for the player.
    fn nothing_found_error(&self) -> anyhow::Error {
        if self.scan.total == 0 {
            return anyhow!(
                "在這個位置找不到遊戲封包（.pak）：{}\n請到「物理與系統設定」把遊戲位置指定為「Wuthering Waves Game」資料夾，並確認遊戲已下載完成。",
                self.game_dir.display()
            );
        }
        anyhow!(
            "遊戲封包裡沒有讀到任何角色（共 {} 個 .pak：成功 {}、缺少金鑰 {}、讀取失敗 {}）。\n請先到「物理與系統設定」同步最新金鑰；仍然不行時，用遊戲啟動器修復遊戲檔案。",
            self.scan.total,
            self.scan.mounted,
            self.scan.missing_key,
            self.scan.failed
        )
    }

    /// Fails with an explanation when none of the game's character files could be indexed.
    pub fn require_characters(&self) -> Result<()> {
        if self.index.is_empty() {
            return Err(self.nothing_found_error());
        }
        Ok(())
    }

    fn mount_single_pak(&mut self, pak_path: &Path, progress: &dyn Fn(&str)) -> Result<PakMount> {
        let mut f = File::open(pak_path)?;
        let fsize = f.seek(SeekFrom::End(0))?;
        if fsize < 256 {
            bail!("file is too small to be a pak ({fsize} bytes)");
        }
        let tail_len = fsize.min(512) as usize;
        f.seek(SeekFrom::End(-(tail_len as i64)))?;
        let mut tail = vec![0u8; tail_len];
        f.read_exact(&mut tail)?;

        let magic = PAK_MAGIC.to_le_bytes();
        let Some(idx) = tail.windows(4).rposition(|w| w == magic) else {
            bail!("pak footer not found (incomplete or damaged file)");
        };
        if idx < 17 || idx + 24 > tail.len() {
            bail!("pak footer is damaged");
        }

        let mut guid_hex = String::with_capacity(32);
        for g_off in (0..4).map(|k| idx - 17 + k * 4) {
            let v = u32::from_le_bytes(tail[g_off..g_off + 4].try_into().unwrap());
            guid_hex.push_str(&format!("{v:08X}"));
        }
        let enc_index = tail[idx - 1] != 0;
        let ver = u32::from_le_bytes(tail[idx + 4..idx + 8].try_into().unwrap());
        let index_off = i64::from_le_bytes(tail[idx + 8..idx + 16].try_into().unwrap());
        let index_size = i64::from_le_bytes(tail[idx + 16..idx + 24].try_into().unwrap());
        let comp_pos = idx + 4 + 4 + 8 + 8 + 20 + if ver == 9 { 1 } else { 0 };
        let mut comps = Vec::new();
        for ci in 0..5 {
            let start = comp_pos + ci * 32;
            let end = start + 32;
            if end > tail.len() {
                break;
            }
            let slice = &tail[start..end];
            let nul = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let name = String::from_utf8_lossy(&slice[..nul]).into_owned();
            if !name.is_empty() {
                comps.push(name);
            }
        }

        let mut key = if guid_hex == "0".repeat(32) {
            (!self.main_key.is_empty()).then(|| self.main_key.clone())
        } else {
            self.dyn_keys.get(&guid_hex).cloned()
        };
        if enc_index && key.is_none() && !self.refreshed_keys_once {
            self.refreshed_keys_once = true;
            let target_json = self
                .user_keys_json
                .clone()
                .unwrap_or_else(|| default_writable_keys_path(&self.skeleton_dir));
            crate::diag::info(
                "PAK",
                &format!(
                    "Pak 需要未知金鑰 GUID={guid_hex}，嘗試自動同步遠端金鑰到 {}",
                    target_json.display()
                ),
            );
            progress("遊戲有新的封包金鑰，正在連線同步…");
            match deps::refresh_wuwa_keys(&target_json) {
                Ok(_) => {
                    let (mk, dk) = load_wuwa_aes_keys(&self.skeleton_dir, Some(&target_json));
                    self.main_key = mk;
                    self.dyn_keys = dk;
                    key = if guid_hex == "0".repeat(32) {
                        (!self.main_key.is_empty()).then(|| self.main_key.clone())
                    } else {
                        self.dyn_keys.get(&guid_hex).cloned()
                    };
                }
                Err(e) => {
                    crate::diag::warn("PAK", &format!("自動同步遠端金鑰失敗：{e:#}"));
                }
            }
        }
        if enc_index && key.is_none() {
            crate::diag::warn(
                "PAK",
                &format!(
                    "略過加密 Pak（缺少 AES 金鑰 GUID={guid_hex}）：{}",
                    pak_path.display()
                ),
            );
            return Ok(PakMount::MissingKey);
        }

        let raw_idx_disk = read_file_range(&mut f, fsize, index_off, index_size)?;
        let raw_idx = if enc_index {
            self.aes.decrypt(key.as_deref().unwrap(), &raw_idx_disk)?
        } else {
            raw_idx_disk
        };

        let (mount, mut p) = read_fstring_buf(&raw_idx, 0)?;
        take(&raw_idx, &mut p, 12)?; // num_ent(4) + seed(8)
        if take_i32(&raw_idx, &mut p)? != 0 {
            take(&raw_idx, &mut p, 36)?;
        }
        if take_i32(&raw_idx, &mut p)? == 0 {
            return Ok(PakMount::Mounted);
        }
        let fd_off = take_i64(&raw_idx, &mut p)?;
        let fd_size = take_i64(&raw_idx, &mut p)?;
        take(&raw_idx, &mut p, 20)?; // hash
        let enc_sz = take_len(&raw_idx, &mut p)?;
        let encoded_entries = Arc::new(take(&raw_idx, &mut p, enc_sz)?.to_vec());

        let fd_disk = read_file_range(&mut f, fsize, fd_off, fd_size)?;
        let fd_raw = if enc_index {
            self.aes.decrypt(key.as_deref().unwrap(), &fd_disk)?
        } else {
            fd_disk
        };

        let mut dp = 0usize;
        let dcount = take_len(&fd_raw, &mut dp)?;
        let mclean = mount
            .replace('\\', "/")
            .trim_start_matches(['.', '/'])
            .to_string();
        let mclean_trim = mclean.trim_end_matches('/');
        let filter_trim = self.path_filter.trim_end_matches('/');

        for _ in 0..dcount {
            let (dname, next_dp) = read_fstring_buf(&fd_raw, dp)?;
            dp = next_dp;
            let fc = take_len(&fd_raw, &mut dp)?;
            let dclean = dname.replace('\\', "/");
            let dclean_trim = dclean.trim_start_matches('/');
            let fdir = format!("{mclean_trim}/{dclean_trim}")
                .trim_matches('/')
                .to_string();
            if !filter_trim.is_empty() && !fdir.to_ascii_lowercase().starts_with(filter_trim) {
                for _ in 0..fc {
                    let sl = take_i32(&fd_raw, &mut dp)?;
                    let chars = sl.unsigned_abs() as usize;
                    take(&fd_raw, &mut dp, if sl >= 0 { chars } else { chars * 2 })?;
                    take(&fd_raw, &mut dp, 4)?;
                }
                continue;
            }
            for _ in 0..fc {
                let (fn_str, next_dp2) = read_fstring_buf(&fd_raw, dp)?;
                dp = next_dp2;
                // Negative for entries that are not encoded; only read when the file is opened.
                let eoff = take_i32(&fd_raw, &mut dp)? as usize;
                let full_vfs = if fdir.is_empty() {
                    fn_str
                } else {
                    format!("{fdir}/{fn_str}")
                };
                self.index.insert(
                    full_vfs.to_ascii_lowercase(),
                    PakIndexRecord {
                        canonical_vfs: full_vfs,
                        pak_path: pak_path.to_path_buf(),
                        key: key.clone(),
                        comps: comps.clone(),
                        encoded_entries: Arc::clone(&encoded_entries),
                        eoff,
                    },
                );
            }
        }
        Ok(PakMount::Mounted)
    }

    fn ensure_oodle(&mut self, progress: &dyn Fn(&str)) -> Result<()> {
        if self.oodle.is_none() {
            let dll_path =
                deps::ensure_oodle_dll(&self.tools_dir, &[self.game_dir.clone()], progress)?;
            self.oodle = Some(OodleLib::load(&dll_path)?);
        }
        Ok(())
    }
}

impl AssetStore for KuroPakStore {
    fn list_files(&self) -> Vec<String> {
        self.index.values().map(|r| r.canonical_vfs.clone()).collect()
    }

    fn has_file(&self, vfs_path: &str) -> bool {
        let norm = vfs_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        self.index.contains_key(&norm)
    }

    fn read_file(
        &mut self,
        vfs_path: &str,
        byte_offset: usize,
        byte_length: isize,
        progress: &dyn Fn(&str),
    ) -> Result<Vec<u8>> {
        let norm = vfs_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        let rec = self
            .index
            .get(&norm)
            .with_context(|| format!("Pak 內找不到檔案：{vfs_path}"))?
            .clone();
        let ent = decode_kuro_v12_entry(&rec.encoded_entries, rec.eoff)?;
        let mut cm_idx = ent.comp_method_idx;
        if cm_idx > rec.comps.len() && rec.comps.len() == 1 {
            cm_idx = 1;
        }
        let uncomp_sz = ent.uncomp_size.max(0) as usize;
        let req_start = byte_offset;
        let req_end = if byte_length < 0 {
            uncomp_sz
        } else {
            uncomp_sz.min(req_start + byte_length as usize)
        };
        if req_start >= req_end {
            return Ok(Vec::new());
        }

        let mut f = File::open(&rec.pak_path)?;
        if cm_idx == 0 {
            if !ent.encrypted {
                f.seek(SeekFrom::Start(
                    (ent.offset + ent.header_size as i64 + req_start as i64) as u64,
                ))?;
                let mut buf = vec![0u8; req_end - req_start];
                f.read_exact(&mut buf)?;
                return Ok(buf);
            }
            let blk_start = (req_start / 16) * 16;
            let blk_end = ((req_end + 15) / 16) * 16;
            f.seek(SeekFrom::Start(
                (ent.offset + ent.header_size as i64 + blk_start as i64) as u64,
            ))?;
            let mut raw = vec![0u8; blk_end - blk_start];
            f.read_exact(&mut raw)?;
            let dec = self.aes.decrypt(rec.key.as_deref().unwrap_or(&[]), &raw)?;
            return Ok(dec[req_start - blk_start..req_end - blk_start].to_vec());
        }

        let cm_name = if 1 <= cm_idx && cm_idx <= rec.comps.len() {
            rec.comps[cm_idx - 1].to_ascii_lowercase()
        } else {
            "zlib".to_string()
        };
        let is_oodle = cm_name.contains("oodle");
        if is_oodle {
            self.ensure_oodle(progress)?;
        }
        let cblock_sz = if ent.comp_block_size > 0 {
            ent.comp_block_size as usize
        } else {
            uncomp_sz
        };
        let mut out = Vec::with_capacity(req_end - req_start);
        let mut cur_uncomp = 0usize;
        let mut cur_disk_aligned = 0usize;
        let lim = (ent.extra_flag as usize) * 1024;

        for (bs, be) in ent.blocks {
            let b_uncomp_len = cblock_sz.min(uncomp_sz.saturating_sub(cur_uncomp));
            let next_uncomp = cur_uncomp + b_uncomp_len;
            let b_len = be - bs;
            let read_len = if ent.encrypted { (b_len + 15) & !15 } else { b_len };
            if next_uncomp <= req_start {
                cur_uncomp = next_uncomp;
                cur_disk_aligned += read_len;
                continue;
            }
            if cur_uncomp >= req_end {
                break;
            }
            f.seek(SeekFrom::Start((ent.offset + bs as i64) as u64))?;
            let mut chunk = vec![0u8; read_len];
            f.read_exact(&mut chunk)?;
            if ent.encrypted {
                let key = rec.key.as_deref().unwrap_or(&[]);
                if lim > 0 {
                    let dec_len = lim.saturating_sub(cur_disk_aligned).min(chunk.len()) & !15;
                    if dec_len > 0 {
                        let d = self.aes.decrypt(key, &chunk[..dec_len])?;
                        chunk[..dec_len].copy_from_slice(&d);
                    }
                    chunk.truncate(b_len);
                } else {
                    let mut d = self.aes.decrypt(key, &chunk)?;
                    d.truncate(b_len);
                    chunk = d;
                }
            }
            cur_disk_aligned += read_len;

            let dec = if cm_name.contains("zlib") {
                let mut z = ZlibDecoder::new(&chunk[..]);
                let mut d = Vec::with_capacity(b_uncomp_len);
                z.read_to_end(&mut d)?;
                d
            } else if is_oodle {
                self.oodle
                    .as_ref()
                    .unwrap()
                    .decompress(&chunk, b_uncomp_len)?
            } else {
                bail!("不支援的 Pak 壓縮格式：{cm_name}");
            };

            let s0 = req_start.saturating_sub(cur_uncomp);
            let s1 = b_uncomp_len.min(req_end.saturating_sub(cur_uncomp));
            out.extend_from_slice(&dec[s0..s1]);
            cur_uncomp = next_uncomp;
        }
        Ok(out)
    }
}

pub struct DirectoryAssetStore {
    map: HashMap<String, (String, PathBuf)>,
}

impl DirectoryAssetStore {
    pub fn new(root: &Path, vfs_prefix: &str) -> Result<Self> {
        let prefix = vfs_prefix.trim_matches('/');
        let mut files = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(d) = stack.pop() {
            if let Ok(rd) = fs::read_dir(&d) {
                for ent in rd.flatten() {
                    let p = ent.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.is_file() {
                        files.push(p);
                    }
                }
            }
        }
        files.sort();
        let mut map = HashMap::new();
        for p in files {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            let vfs = if prefix.is_empty() {
                rel
            } else {
                format!("{prefix}/{rel}").trim_matches('/').to_string()
            };
            map.insert(vfs.to_ascii_lowercase(), (vfs, p));
        }
        Ok(Self { map })
    }
}

impl AssetStore for DirectoryAssetStore {
    fn list_files(&self) -> Vec<String> {
        self.map.values().map(|v| v.0.clone()).collect()
    }

    fn has_file(&self, vfs_path: &str) -> bool {
        let norm = vfs_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        self.map.contains_key(&norm)
    }

    fn read_file(
        &mut self,
        vfs_path: &str,
        byte_offset: usize,
        byte_length: isize,
        _progress: &dyn Fn(&str),
    ) -> Result<Vec<u8>> {
        let norm = vfs_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        let (_, path) = self
            .map
            .get(&norm)
            .with_context(|| format!("找不到檔案：{vfs_path}"))?;
        let mut f = File::open(path)?;
        if byte_offset > 0 {
            f.seek(SeekFrom::Start(byte_offset as u64))?;
        }
        if byte_length < 0 {
            let mut buf = Vec::new();
            f.read_to_end(&mut buf)?;
            Ok(buf)
        } else {
            let mut buf = vec![0u8; byte_length as usize];
            let n = f.read(&mut buf)?;
            buf.truncate(n);
            Ok(buf)
        }
    }
}

// ==============================================================================
// 3. BC7Prep Lossless Bitstream Decoder (All 10 Modes, Pure Rust)
// ==============================================================================
#[inline]
fn read_le_u64_n(buf: &[u8], off: usize, nbytes: usize) -> u64 {
    match nbytes {
        8 => u64::from_le_bytes(buf[off..off + 8].try_into().unwrap()),
        4 => u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as u64,
        2 => u16::from_le_bytes(buf[off..off + 2].try_into().unwrap()) as u64,
        _ => unreachable!(),
    }
}

#[inline]
fn bit_extract(x: u64, shift: u32, width: u32) -> u64 {
    if width == 0 {
        0
    } else if width >= 64 {
        x >> shift
    } else {
        (x >> shift) & ((1u64 << width) - 1)
    }
}

#[inline]
fn packed_add(a: u64, b: u64, hi_mask: u64, non_hi_mask: Option<u64>) -> u64 {
    let nhm = non_hi_mask.unwrap_or(!hi_mask);
    (a & nhm).wrapping_add(b & nhm) ^ ((a ^ b) & hi_mask)
}

#[inline]
fn decorr_rgb_packed(r: u64, g: u64, b: u64, hi_mask: u64, non_hi_mask: Option<u64>) -> (u64, u64, u64) {
    (
        packed_add(r, g, hi_mask, non_hi_mask),
        r,
        packed_add(r, b, hi_mask, non_hi_mask),
    )
}

#[inline]
fn compact_32_to_7_2x(x: u64) -> u64 {
    (x & 0x7F) | ((x >> 25) & 0x3F80)
}

#[inline]
fn compact_24_to_7_3x(x: u64) -> u64 {
    (x & 0x7F) | ((x >> 17) & 0x3F80) | ((x >> 34) & 0x1F_C000)
}

#[inline]
fn compact_24_to_7_2x(x: u64) -> u64 {
    (x & 0x7F) | ((x >> 17) & 0x3F80)
}

#[inline]
fn compact_16_to_1_4x(x: u64) -> u64 {
    (((x & 0x0001_0001_0001_0001).wrapping_mul(0x0001_0002_0004_0008)) >> 48) & 0xFFFF_FFFF
}

#[inline]
fn compact_16_to_1_2x(x: u64) -> u64 {
    (x & 1) | ((x >> 15) & 2)
}

#[inline]
fn compact_16_to_5_4x(mut x: u64) -> u64 {
    x &= 0x001F_001F_001F_001F;
    x = (x | (x >> 11)) & 0x0000_03FF_0000_03FF;
    (x | (x >> 22)) & 0xFFFFF
}

#[inline]
fn compact_16_to_5_2x(x: u64) -> u64 {
    (x & 0x1F) | ((x >> 11) & 0x3E0)
}

#[inline]
fn compact_16_to_6_4x(mut x: u64) -> u64 {
    x = (x | (x >> 10)) & 0x0000_0FFF_0000_0FFF;
    (x | (x >> 20)) & 0x00FF_FFFF
}

#[inline]
fn compact_8_to_7_8x(mut x: u64) -> u64 {
    x = ((x & 0x7F00_7F00_7F00_7F00) >> 1) | (x & 0x007F_007F_007F_007F);
    x = ((x & 0xFFFF_C000_FFFF_C000) >> 2) | (x & 0x0000_3FFF_0000_3FFF);
    ((x & 0xFFFF_FFFF_F000_0000) >> 4) | (x & 0x0FFF_FFFF)
}

#[inline]
fn compact_8_to_7_6x(mut x: u64) -> u64 {
    x = ((x & 0x0000_7F00_7F00_7F00) >> 1) | (x & 0x0000_007F_007F_007F);
    (x & 0xFFFF) | ((x >> 2) & 0x0FFF_C000) | ((x >> 4) & 0x0000_03FF_F000_0000)
}

#[inline]
fn compact_8_to_1_8x(x: u64) -> u64 {
    (((x & 0x0101_0101_0101_0101).wrapping_mul(0x0102_0408_1020_4080)) >> 56) & 0xFFFF_FFFF
}

#[inline]
fn expand_4_to_5_12x(mut x: u64) -> u64 {
    x = ((x & 0x0000_FFFF_0000_0000) << 8)
        | ((x & 0x0000_0000_FFFF_0000) << 4)
        | (x & 0xFFFF);
    x = ((x & 0xFFFF_00FF_F00F_FF00) << 2) | (x & 0x0000_FF00_0FF0_00FF);
    x.wrapping_add(x & 0x03C0_F03C_0F03_C0F0)
}

#[inline]
fn expand_4_to_5_4x(mut x: u64) -> u64 {
    x = ((x & 0xFF00) << 2) | (x & 0xFF);
    x.wrapping_add(x & 0x3C0F0)
}

#[inline]
fn expand_2_to_6_4x(mut x: u64) -> u64 {
    x = ((x << 8) | x) & 0xF00F;
    ((x << 4) | x) & 0xC30C3
}

#[inline]
fn expand_1_to_5_12x(mut x: u64) -> u64 {
    x = (x & 0xFFF).wrapping_mul(0x0000_0001_0001_0001) & 0x0000_0F00_00F0_000F;
    x.wrapping_mul(0x1111) & 0x0084_2108_4210_8421
}

#[inline]
fn expand_1_to_5_4x(x: u64) -> u64 {
    (x & 0xF).wrapping_mul(0x1111) & 0x8421
}

pub fn bc7prep_decode(modes: &[usize; 10], oodle_flags: u32, payload: &[u8]) -> Result<Vec<u8>> {
    let num_blocks: usize = modes.iter().sum();
    if num_blocks == 0 {
        return Ok(Vec::new());
    }
    let mut mode_offsets = [0usize; 11];
    for i in 0..10 {
        mode_offsets[i + 1] = mode_offsets[i] + modes[i] * BC7PREP_MODE_SIZES[i];
    }
    let nibble_off = mode_offsets[10];
    let req_sz = nibble_off + (num_blocks + 1) / 2;
    if payload.len() < req_sz {
        bail!("BC7Prep 資料長度不足：{} < {req_sz}", payload.len());
    }

    let nib_bytes = &payload[nibble_off..nibble_off + (num_blocks + 1) / 2];
    let mut targets_by_mode: [Vec<usize>; 10] = std::array::from_fn(|_| Vec::new());
    for i in 0..num_blocks {
        let b = nib_bytes[i / 2];
        let m = ((b >> ((i & 1) * 4)) & 0x0F) as usize;
        if m >= 10 {
            bail!("BC7Prep 無效的區塊模式：{m}");
        }
        targets_by_mode[m].push(i);
    }

    let mut out = vec![0u8; num_blocks * 16];
    let sw_cs = (oodle_flags & 0x1_0000) != 0;

    for m in 0..10 {
        let cnt = modes[m];
        if cnt == 0 {
            continue;
        }
        let targets = &targets_by_mode[m];
        if targets.len() != cnt {
            bail!(
                "BC7Prep Mode {m} 區塊數不符：標頭 {cnt} != 索引 {}",
                targets.len()
            );
        }
        let sp = BC7PREP_SPLIT_POINTS[m];
        let ms = BC7PREP_MODE_SIZES[m];
        let off0 = mode_offsets[m];
        let (s0, s1, off1) = if (oodle_flags & (1u32 << m)) != 0 {
            (sp, ms - sp, off0 + sp * cnt)
        } else {
            (ms, ms, off0 + sp)
        };

        for (k, &t_blk) in targets.iter().enumerate() {
            let dst = &mut out[t_blk * 16..t_blk * 16 + 16];
            if m == 8 {
                let p = off0 + k * 16;
                dst.copy_from_slice(&payload[p..p + 16]);
                continue;
            }
            if m == 9 {
                let p = off0 + k * 4;
                let mut r = payload[p] as u64;
                let mut g = payload[p + 1] as u64;
                let mut bl = payload[p + 2] as u64;
                let al = payload[p + 3] as u64;
                if sw_cs {
                    let r0 = r;
                    r = r0.wrapping_add(g) & 0xFF;
                    bl = r0.wrapping_add(bl) & 0xFF;
                    g = r0;
                }
                let mut c6 = (r << 8) | (g << 22) | (bl << 36);
                let c7 = c6 << 6;
                c6 = ((c6 >> 1) & 0x0000_07F0_1FC0_7F00)
                    .wrapping_sub(c6 & 0xFFFF_F80F_E03F_80FF);
                c6 = c6
                    .wrapping_add(c7)
                    .wrapping_add(c7 & 0x0000_0400_1000_4000);
                let lo = c6 | (al << 50) | 32;
                let hi = 0x0000_0000_AAAA_AAAC_u64;
                dst[..8].copy_from_slice(&lo.to_le_bytes());
                dst[8..16].copy_from_slice(&hi.to_le_bytes());
                continue;
            }

            let p0 = off0 + k * s0;
            let p1 = off1 + k * s1;
            let (lo, hi) = match m {
                0 => {
                    let a = read_le_u64_n(payload, p0, 8);
                    let b = read_le_u64_n(payload, p1, 8);
                    let mut r = bit_extract(a, 0, 24);
                    let mut g = bit_extract(a, 24, 24);
                    let mut bl = bit_extract(a, 48, 16) | (bit_extract(b, 0, 8) << 16);
                    let part = bit_extract(b, 8, 4);
                    if sw_cs {
                        (r, g, bl) = decorr_rgb_packed(r, g, bl, 0x888888, None);
                    }
                    let lo = 1 | (part << 1) | (r << 5) | (g << 29) | (bl << 53);
                    let hi = (bl >> 11) | (b & 0xFFFF_FFFF_FFFF_E000);
                    (lo, hi)
                }
                1 => {
                    let a = read_le_u64_n(payload, p0, 8);
                    let b = read_le_u64_n(payload, p1, 8);
                    let mut r = compact_16_to_6_4x(a & 0x003F_003F_003F_003F);
                    let mut g = compact_16_to_6_4x((a >> 5) & 0x003E_003E_003E_003E);
                    let mut bl = compact_16_to_6_4x((a >> 10) & 0x003E_003E_003E_003E);
                    let ex = expand_2_to_6_4x(b & 0xFF);
                    g |= ex & 0x41041;
                    bl |= (ex >> 1) & 0x41041;
                    if sw_cs {
                        (r, g, bl) = decorr_rgb_packed(r, g, bl, 0x820820, None);
                    }
                    let lo = 2 | ((b >> 6) & 0xFC) | (r << 8) | (g << 32) | (bl << 56);
                    let hi = (bl >> 8) | (b & 0xFFFF_FFFF_FFFF_0000);
                    (lo, hi)
                }
                2 => {
                    let a0 = read_le_u64_n(payload, p0, 8);
                    let a1 = read_le_u64_n(payload, p0 + 8, 4);
                    let b = read_le_u64_n(payload, p1, 4);
                    let mut r = compact_16_to_5_4x(a0 >> 1) | (compact_16_to_5_2x(a1 >> 1) << 20);
                    let mut g = compact_16_to_5_4x(a0 >> 6) | (compact_16_to_5_2x(a1 >> 6) << 20);
                    let mut bl =
                        compact_16_to_5_4x(a0 >> 11) | (compact_16_to_5_2x(a1 >> 11) << 20);
                    let part = compact_16_to_1_4x(a0) | (compact_16_to_1_2x(a1) << 4);
                    if sw_cs {
                        (r, g, bl) = decorr_rgb_packed(r, g, bl, 0x2108_4210, None);
                    }
                    let lo = 4 | (part << 3) | (r << 9) | (g << 39);
                    let hi = (g >> 25) | (bl << 5) | ((b & 0xFFFF_FFF8) << 32);
                    (lo, hi)
                }
                3 => {
                    let a0 = read_le_u64_n(payload, p0, 8);
                    let a1 = read_le_u64_n(payload, p0 + 8, 4);
                    let b = read_le_u64_n(payload, p1, 4);
                    let mut r = compact_24_to_7_3x(a0) | ((a1 & 0x7F00) << 13);
                    let mut g = compact_24_to_7_3x(a0 >> 8) | ((a1 & 0x7F_0000) << 5);
                    let mut bl = compact_24_to_7_2x(a0 >> 16) | (compact_24_to_7_2x(a1) << 14);
                    let pbits = compact_8_to_1_8x(a0 >> 7);
                    if sw_cs {
                        (r, g, bl) = decorr_rgb_packed(r, g, bl, 0x810_2040, None);
                    }
                    let lo = 8 | ((pbits & 0x3F) << 4) | (r << 10) | (g << 38);
                    let hi = (g >> 26) | (bl << 2) | ((pbits & 0xC0) << 24) | (b << 32);
                    (lo, hi)
                }
                4 => {
                    let a = read_le_u64_n(payload, p0, 4) | (read_le_u64_n(payload, p0 + 4, 2) << 32);
                    let b4 = read_le_u64_n(payload, p1, 2);
                    let hi = read_le_u64_n(payload, p1 + 2, 8);
                    let mut c5 = bit_extract(a, 2, 40);
                    if sw_cs {
                        let t = (c5 & 0x3FF).wrapping_mul(0x100401);
                        let u = ((c5 >> 10) & 0x3FF) | (c5 & 0x0000_00FF_FFF0_0000);
                        c5 = packed_add(t, u, 0x0000_0084_2108_4210, None);
                    }
                    let rot = bit_extract(b4, 0, 2);
                    let sh = ((0u64.wrapping_sub(rot) & 3).wrapping_mul(10) & 63) as u32;
                    let swp = (c5 ^ (c5 << sh)) & 0x0000_00FF_C000_0000;
                    c5 = c5 ^ swp ^ (swp >> sh);
                    c5 = c5.wrapping_add(c5 & 0x0000_00FF_C000_0000);
                    c5 = c5.wrapping_add(c5 & 0x0000_01F0_0000_0000);
                    c5 |= (((a & 3).wrapping_mul(33)) & 65) << 30;
                    let lo = 16
                        | (rot << 5)
                        | (bit_extract(a, 42, 1) << 7)
                        | (c5 << 8)
                        | (bit_extract(b4, 2, 14) << 50);
                    (lo, hi)
                }
                5 => {
                    let mut a = read_le_u64_n(payload, p0, 8);
                    let b = read_le_u64_n(payload, p1, 8);
                    let rot = b & 3;
                    let lo = if sw_cs {
                        let r0 = a & 0x0000_00FE_0000_00FE;
                        let g0 = (a >> 8) & 0x0000_00FE_0000_00FE;
                        let bl0 = (a >> 16) & 0x0000_00FE_0000_00FE;
                        let (r, g, bl) = decorr_rgb_packed(
                            r0,
                            g0,
                            bl0,
                            0x0000_0080_0000_0080,
                            Some(0x0000_007E_0000_007E),
                        );
                        a = r | (g << 8) | (bl << 16) | (a & 0xFF01_0101_FF01_0101);
                        let sh = ((0u64.wrapping_sub(rot) & 3) << 3) as u32 & 63;
                        let swp = (a ^ (a << sh)) & 0xFF00_0000_FF00_0000;
                        a = a ^ swp ^ (swp >> sh);
                        32 | (rot << 6)
                            | (compact_32_to_7_2x(a >> 1) << 8)
                            | (compact_32_to_7_2x(a >> 9) << 22)
                            | (compact_32_to_7_2x(a >> 17) << 36)
                            | (((a >> 24) & 0xFF) << 50)
                            | (((a >> 56) & 0x3F) << 58)
                    } else {
                        let sh = ((0u64.wrapping_sub(rot) & 3) << 4) as u32 & 63;
                        let swp = (a ^ (a << sh)) & 0xFFFF_0000_0000_0000;
                        a = a ^ swp ^ (swp >> sh);
                        32 | (rot << 6)
                            | (compact_8_to_7_6x(a >> 1) << 8)
                            | (((a >> 48) & 0xFF) << 50)
                            | (((a >> 56) & 0x3F) << 58)
                    };
                    let hi = ((a >> 62) & 3) | (b & 0xFFFF_FFFF_FFFF_FFFC);
                    (lo, hi)
                }
                6 => {
                    let a = read_le_u64_n(payload, p0, 8);
                    let hi = read_le_u64_n(payload, p1, 8);
                    let lo = if sw_cs {
                        let r0 = compact_32_to_7_2x(a);
                        let g0 = compact_32_to_7_2x(a >> 8);
                        let bl0 = compact_32_to_7_2x(a >> 16);
                        let al = compact_32_to_7_2x(a >> 24);
                        let (r, g, bl) = decorr_rgb_packed(r0, g0, bl0, 0x2040, None);
                        64 | (r << 7) | (g << 21) | (bl << 35) | (al << 49)
                    } else {
                        64 | (compact_8_to_7_8x(a) << 7)
                    } | (a & 0x8000_0000_0000_0000);
                    (lo, hi)
                }
                7 => {
                    let a = read_le_u64_n(payload, p0, 8);
                    let b = read_le_u64_n(payload, p0 + 8, 4) | (read_le_u64_n(payload, p1, 4) << 32);
                    let (lo, mut hi) = if sw_cs {
                        let r0 = compact_16_to_5_4x(a >> 1);
                        let g0 = compact_16_to_5_4x(a >> 6);
                        let bl0 = compact_16_to_5_4x(a >> 11);
                        let pbits = compact_16_to_1_4x(a);
                        let al = bit_extract(b, 8, 20);
                        let (r, g, bl) = decorr_rgb_packed(r0, g0, bl0, 0x84210, None);
                        let lo = 128
                            | (bit_extract(b, 28, 6) << 8)
                            | (r << 14)
                            | (g << 34)
                            | (bl << 54);
                        let hi = (bl >> 10) | (al << 10) | (pbits << 30);
                        (lo, hi)
                    } else {
                        let pbits = bit_extract(b, 8, 4);
                        let c12 = (expand_4_to_5_12x(a) << 1) | expand_1_to_5_12x(b >> 12);
                        let c4 = (expand_4_to_5_4x(a >> 48) << 1) | expand_1_to_5_4x(b >> 24);
                        let lo = 128 | (bit_extract(b, 28, 6) << 8) | (c12 << 14);
                        let hi = (c12 >> 50) | (c4 << 10) | (pbits << 30);
                        (lo, hi)
                    };
                    hi |= b & 0xFFFF_FFFC_0000_0000;
                    (lo, hi)
                }
                _ => unreachable!(),
            };
            dst[..8].copy_from_slice(&lo.to_le_bytes());
            dst[8..16].copy_from_slice(&hi.to_le_bytes());
        }
    }
    Ok(out)
}

// ==============================================================================
// 4. UE 4.26 UAsset / UExp Parsers (SkeletalMesh, MaterialInstance, Texture2D, MorphTarget)
// ==============================================================================
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }
    fn tell(&self) -> usize {
        self.pos
    }
    fn seek(&mut self, pos: usize) {
        self.pos = pos;
    }
    fn skip(&mut self, n: usize) {
        self.pos += n;
    }
    fn read(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).context("reader overflow")?;
        if end > self.data.len() {
            bail!("unexpected EOF reading {n} bytes at {}", self.pos);
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.read(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.read(2)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.read(4)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.read(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.read(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.read(4)?.try_into().unwrap()))
    }
    fn fstring(&mut self) -> Result<String> {
        let (s, p) = read_fstring_buf(self.data, self.pos)?;
        self.pos = p;
        Ok(s)
    }
}

#[derive(Debug, Clone)]
pub struct UImport {
    pub class_name: String,
    pub outer: i32,
    pub name: String,
    pub package: String,
}

#[derive(Debug, Clone)]
pub struct UExport {
    pub class_name: String,
    pub name: String,
    pub serial_size: usize,
    pub serial_offset: usize,
}

fn read_fname(r: &mut Reader<'_>, names: &[String]) -> Result<String> {
    let idx = r.i32()?;
    let num = r.i32()?;
    let base = if idx >= 0 && (idx as usize) < names.len() {
        names[idx as usize].clone()
    } else {
        format!("?{idx}")
    };
    if num > 0 {
        Ok(format!("{base}_{}", num - 1))
    } else {
        Ok(base)
    }
}

pub fn parse_uasset_package(
    uasset_bytes: &[u8],
    uexp_bytes: &[u8],
) -> Result<(Vec<String>, Vec<UImport>, Vec<UExport>, Vec<u8>)> {
    let mut r = Reader::new(uasset_bytes, 0);
    let tag = r.u32()?;
    if tag != UASSET_TAG {
        bail!("無效的 UAsset 標頭：{tag:#x}");
    }
    let legacy_ver = r.i32()?;
    if legacy_ver != -4 {
        let _ = r.i32()?;
    }
    let file_ver_ue4 = r.i32()?;
    let _file_ver_lic = r.i32()?;
    if legacy_ver <= -2 {
        let n_custom = r.i32()?.max(0) as usize;
        r.skip(n_custom * 20);
    }
    let _total_hdr = r.i32()?;
    let _folder = r.fstring()?;
    let pkg_flags = r.u32()?;
    let name_count = r.i32()?.max(0) as usize;
    let name_offset = r.i32()?.max(0) as usize;
    if file_ver_ue4 >= 516 && (pkg_flags & 0x8000_0000) == 0 {
        let _ = r.fstring()?;
    }
    let _g_cnt = r.i32()?;
    let _g_off = r.i32()?;
    let export_count = r.i32()?.max(0) as usize;
    let export_offset = r.i32()?.max(0) as usize;
    let import_count = r.i32()?.max(0) as usize;
    let import_offset = r.i32()?.max(0) as usize;
    let depends_offset = r.i32()?.max(0) as usize;

    r.seek(name_offset);
    let mut names = Vec::with_capacity(name_count);
    for _ in 0..name_count {
        let s = r.fstring()?;
        r.skip(4);
        names.push(s);
    }

    r.seek(import_offset);
    let mut imports = Vec::with_capacity(import_count);
    for _ in 0..import_count {
        let _cls_pkg = read_fname(&mut r, &names)?;
        let cls_name = read_fname(&mut r, &names)?;
        let outer = r.i32()?;
        let obj_name = read_fname(&mut r, &names)?;
        imports.push(UImport {
            class_name: cls_name,
            outer,
            name: obj_name,
            package: String::new(),
        });
    }

    for i in 0..imports.len() {
        let mut cur = imports[i].outer;
        let mut seen = HashSet::new();
        while cur < 0 && ((-cur - 1) as usize) < imports.len() && !seen.contains(&cur) {
            seen.insert(cur);
            let par = &imports[(-cur - 1) as usize];
            if par.class_name == "Package" {
                if let Some(rest) = par.name.strip_prefix("/Game/") {
                    imports[i].package = format!("Client/Content/{rest}");
                    break;
                }
            }
            cur = par.outer;
        }
    }

    let entry_sz = (depends_offset.saturating_sub(export_offset)) / export_count.max(1);
    let mut exports = Vec::with_capacity(export_count);
    for i in 0..export_count {
        r.seek(export_offset + i * entry_sz);
        let cls_idx = r.i32()?;
        r.skip(12);
        let obj_name = read_fname(&mut r, &names)?;
        r.skip(4);
        let serial_size = r.i64()?.max(0) as usize;
        let serial_offset = r.i64()?.max(0) as usize;
        let cls_name = if cls_idx < 0 && ((-cls_idx - 1) as usize) < imports.len() {
            imports[(-cls_idx - 1) as usize].name.clone()
        } else {
            "Object".to_string()
        };
        exports.push(UExport {
            class_name: cls_name,
            name: obj_name,
            serial_size,
            serial_offset,
        });
    }

    let mut full = Vec::with_capacity(uasset_bytes.len() + uexp_bytes.len());
    full.extend_from_slice(uasset_bytes);
    full.extend_from_slice(uexp_bytes);
    Ok((names, imports, exports, full))
}

#[derive(Debug, Clone)]
enum PropVal {
    Bool(bool),
    Int(i32),
    Float(f32),
    Str(String),
    Obj { name: String, package: String },
    Struct(HashMap<String, PropVal>),
    StructArr(Vec<HashMap<String, PropVal>>),
}

fn read_tagged_properties(
    r: &mut Reader<'_>,
    names: &[String],
    imports: &[UImport],
    exports: &[UExport],
) -> Result<HashMap<String, PropVal>> {
    let resolve_obj = |pkg_idx: i32| -> (String, String) {
        if pkg_idx < 0 && ((-pkg_idx - 1) as usize) < imports.len() {
            let im = &imports[(-pkg_idx - 1) as usize];
            (im.name.clone(), im.package.clone())
        } else if pkg_idx > 0 && ((pkg_idx - 1) as usize) < exports.len() {
            let ex = &exports[(pkg_idx - 1) as usize];
            (ex.name.clone(), String::new())
        } else {
            (String::new(), String::new())
        }
    };

    let mut props = HashMap::new();
    loop {
        let pname = read_fname(r, names)?;
        if pname == "None" {
            break;
        }
        let ptype = read_fname(r, names)?;
        let size = r.i32()?.max(0) as usize;
        let _aidx = r.i32()?;
        let mut inner_type = String::new();
        let mut struct_name = String::new();
        let mut bool_val = false;

        match ptype.as_str() {
            "StructProperty" => {
                struct_name = read_fname(r, names)?;
                r.skip(17);
            }
            "BoolProperty" => {
                bool_val = r.u8()? != 0;
                r.skip(1);
            }
            "ByteProperty" | "EnumProperty" => {
                let _ = read_fname(r, names)?;
                r.skip(1);
            }
            "ArrayProperty" | "SetProperty" => {
                inner_type = read_fname(r, names)?;
                r.skip(1);
            }
            "MapProperty" => {
                let _ = read_fname(r, names)?;
                let _ = read_fname(r, names)?;
                r.skip(1);
            }
            _ => r.skip(1),
        }

        let pstart = r.tell();
        match ptype.as_str() {
            "BoolProperty" => {
                props.insert(pname, PropVal::Bool(bool_val));
            }
            "IntProperty" if size == 4 => {
                props.insert(pname, PropVal::Int(r.i32()?));
            }
            "FloatProperty" if size == 4 => {
                props.insert(pname, PropVal::Float(r.f32()?));
            }
            "ObjectProperty" | "SoftObjectProperty" if size == 4 => {
                let (name, package) = resolve_obj(r.i32()?);
                props.insert(pname, PropVal::Obj { name, package });
            }
            "NameProperty" | "EnumProperty" if size == 8 => {
                props.insert(pname, PropVal::Str(read_fname(r, names)?));
            }
            "ByteProperty" => {
                if size == 1 {
                    props.insert(pname, PropVal::Int(r.u8()? as i32));
                } else {
                    props.insert(pname, PropVal::Str(read_fname(r, names)?));
                }
            }
            "StructProperty"
                if pname == "BasePropertyOverrides" || struct_name == "MaterialParameterInfo" =>
            {
                let sub = read_tagged_properties(r, names, imports, exports)?;
                props.insert(pname, PropVal::Struct(sub));
            }
            "ArrayProperty"
                if inner_type == "StructProperty"
                    && matches!(pname.as_str(), "TextureParameterValues" | "Materials") =>
            {
                let cnt = r.i32()?.max(0) as usize;
                let _ = read_fname(r, names)?;
                let _ = read_fname(r, names)?;
                r.skip(8);
                let _ = read_fname(r, names)?;
                r.skip(17);
                let mut vec = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    vec.push(read_tagged_properties(r, names, imports, exports)?);
                }
                props.insert(pname, PropVal::StructArr(vec));
            }
            _ => {}
        }
        r.seek(pstart + size);
    }
    Ok(props)
}

#[derive(Debug, Clone)]
pub struct MatTexEntry {
    pub name: String,
    pub package: String,
}

#[derive(Debug, Clone)]
struct ParsedMaterialInstance {
    blend_mode: Option<i32>,
    parent: Option<MatTexEntry>,
    tex_map: HashMap<String, MatTexEntry>,
}

fn parse_material_instance_details(
    uasset_bytes: &[u8],
    uexp_bytes: &[u8],
) -> Result<ParsedMaterialInstance> {
    let (names, imports, exports, full) = parse_uasset_package(uasset_bytes, uexp_bytes)?;
    let mi_exp = exports
        .iter()
        .find(|e| e.class_name.contains("MaterialInstance"))
        .unwrap_or(&exports[0]);
    let mut r = Reader::new(&full, mi_exp.serial_offset);
    let props = read_tagged_properties(&mut r, &names, &imports, &exports)?;
    let bm_str = match props.get("BasePropertyOverrides") {
        Some(PropVal::Struct(bpo)) => match bpo.get("BlendMode") {
            Some(PropVal::Str(s)) => s.to_ascii_uppercase(),
            _ => String::new(),
        },
        _ => match props.get("BlendMode") {
            Some(PropVal::Str(s)) => s.to_ascii_uppercase(),
            _ => String::new(),
        },
    };
    let blend_mode = if bm_str.is_empty() {
        None
    } else if bm_str.contains("TRANSLUCENT")
        || bm_str.contains("ADDITIVE")
        || bm_str.contains("ALPHACOMPOSITE")
    {
        Some(2)
    } else if bm_str.contains("MASKED") || bm_str.contains("ALPHA") {
        Some(1)
    } else {
        Some(0)
    };

    let parent = match props.get("Parent") {
        Some(PropVal::Obj { name, package }) if !name.is_empty() => Some(MatTexEntry {
            name: name.clone(),
            package: package.clone(),
        }),
        _ => None,
    };

    let mut tex_map = HashMap::new();
    if let Some(PropVal::StructArr(arr)) = props.get("TextureParameterValues") {
        for tp in arr {
            let pname = match tp.get("ParameterInfo") {
                Some(PropVal::Struct(pi)) => match pi.get("Name") {
                    Some(PropVal::Str(s)) => s.as_str(),
                    _ => "",
                },
                _ => "",
            };
            if let Some(PropVal::Obj { name, package }) = tp.get("ParameterValue") {
                if !pname.is_empty() && !name.is_empty() {
                    tex_map.insert(
                        pname.to_string(),
                        MatTexEntry {
                            name: name.clone(),
                            package: package.clone(),
                        },
                    );
                }
            }
        }
    }
    Ok(ParsedMaterialInstance {
        blend_mode,
        parent,
        tex_map,
    })
}

pub fn parse_material_instance(
    uasset_bytes: &[u8],
    uexp_bytes: &[u8],
) -> Result<(i32, HashMap<String, MatTexEntry>)> {
    let parsed = parse_material_instance_details(uasset_bytes, uexp_bytes)?;
    Ok((parsed.blend_mode.unwrap_or(0), parsed.tex_map))
}

pub struct ParsedMaterial {
    pub name: String,
    pub package: String,
}

pub struct ParsedSection {
    pub mat_idx: usize,
    pub base_index: usize,
    pub index_count: usize,
    pub base_vertex: usize,
    pub num_vertices: usize,
    pub bone_map: Vec<u16>,
    pub disabled: bool,
}

pub struct ParsedSkeletalMesh {
    pub bones: Vec<BoneJson>,
    pub materials: Vec<ParsedMaterial>,
    pub sections: Vec<ParsedSection>,
    pub indices: Vec<u32>,
    pub positions: Vec<[f32; 3]>,
    pub tangents: Vec<[i8; 8]>,
    pub texcoords: Vec<[u16; 8]>,
    pub colors: Vec<[u8; 4]>,
    pub raw_joints: Vec<[i32; 8]>,
    pub raw_weights: Vec<[u8; 8]>,
}

pub fn parse_skeletal_mesh(uasset_bytes: &[u8], uexp_bytes: &[u8]) -> Result<ParsedSkeletalMesh> {
    let (names, imports, exports, full) = parse_uasset_package(uasset_bytes, uexp_bytes)?;
    let sk_exp = exports
        .iter()
        .find(|e| e.class_name == "SkeletalMesh")
        .context("此 UAsset 不含 SkeletalMesh 骨架模型")?;
    let mut r = Reader::new(&full, sk_exp.serial_offset);
    let _ = read_tagged_properties(&mut r, &names, &imports, &exports)?;
    if r.i32()? == 1 {
        r.skip(16);
    }
    r.skip(2 + 28); // FStripDataFlags + Bounds

    let mat_cnt = r.i32()?.max(0) as usize;
    let mut materials = Vec::with_capacity(mat_cnt);
    for _ in 0..mat_cnt {
        let m_obj = r.i32()?;
        let (mname, mpkg) = if m_obj < 0 && ((-m_obj - 1) as usize) < imports.len() {
            let im = &imports[(-m_obj - 1) as usize];
            (im.name.clone(), im.package.clone())
        } else {
            (format!("Mat_{m_obj}"), String::new())
        };
        let _slot_name = read_fname(&mut r, &names)?;
        if r.i32()? != 0 {
            let _ = read_fname(&mut r, &names)?;
        }
        r.skip(24);
        materials.push(ParsedMaterial {
            name: mname,
            package: mpkg,
        });
    }

    let bone_cnt = r.i32()?.max(0) as usize;
    let mut bone_infos = Vec::with_capacity(bone_cnt);
    for _ in 0..bone_cnt {
        bone_infos.push((read_fname(&mut r, &names)?, r.i32()?));
    }
    let pose_cnt = r.i32()?.max(0) as usize;
    let mut poses = Vec::with_capacity(pose_cnt);
    for _ in 0..pose_cnt {
        let q = [r.f32()? as f64, r.f32()? as f64, r.f32()? as f64, r.f32()? as f64];
        let t = [r.f32()? as f64, r.f32()? as f64, r.f32()? as f64];
        let s = [r.f32()? as f64, r.f32()? as f64, r.f32()? as f64];
        poses.push((q, t, s));
    }
    let fn_cnt = r.i32()?.max(0) as usize;
    r.skip(fn_cnt * 12);
    let rbp_cnt = r.i32()?.max(0) as usize;
    r.skip(rbp_cnt * 40);
    r.skip(12);

    let mut world_mats = Vec::with_capacity(bone_cnt);
    let mut bones = Vec::with_capacity(bone_cnt);
    for i in 0..bone_cnt {
        let (bname, bparent) = bone_infos[i].clone();
        let (q, t, s) = poses[i];
        let (qx, qy, qz, qw) = (q[0], q[1], q[2], q[3]);
        let (x2, y2, z2) = (qx + qx, qy + qy, qz + qz);
        let (xx, xy, xz) = (qx * x2, qx * y2, qx * z2);
        let (yy, yz, zz) = (qy * y2, qy * z2, qz * z2);
        let (wx, wy, wz) = (qw * x2, qw * y2, qw * z2);
        let rot = [
            [(1.0 - (yy + zz)) * s[0], (xy - wz) * s[1], (xz + wy) * s[2]],
            [(xy + wz) * s[0], (1.0 - (xx + zz)) * s[1], (yz - wx) * s[2]],
            [(xz - wy) * s[0], (yz + wx) * s[1], (1.0 - (xx + yy)) * s[2]],
        ];
        let mut loc = MAT4_IDENTITY;
        for row in 0..3 {
            loc[row][0] = rot[row][0];
            loc[row][1] = rot[row][1];
            loc[row][2] = rot[row][2];
            loc[row][3] = t[row];
        }
        let wmat = if bparent < 0 {
            loc
        } else {
            mat4_mul(&world_mats[bparent as usize], &loc)
        };
        let mut bcm = [[0.0; 4]; 3];
        for row in 0..3 {
            for col in 0..4 {
                bcm[row][col] = (wmat[row][col] * 1e6).round() / 1e6;
            }
        }
        world_mats.push(wmat);
        bones.push(BoneJson {
            index: Some(i),
            name: bname,
            parent: bparent,
            bind_matrix_cm: bcm,
        });
    }

    // LODRenderData[0]
    r.skip(10);
    let act_b = r.i32()?.max(0) as usize;
    r.skip(act_b * 2);
    let sec_cnt = r.i32()?.max(0) as usize;
    let mut sections = Vec::with_capacity(sec_cnt);
    for _ in 0..sec_cnt {
        let _sf0 = r.u8()?;
        let sf1 = r.u8()?;
        let mat_idx = r.u16()? as usize;
        let base_index = r.u32()? as usize;
        let num_tris = r.u32()? as usize;
        r.skip(13);
        let base_vertex = r.u32()? as usize;
        let cloth_cnt = r.i32()?;
        if cloth_cnt > 0 {
            r.skip(cloth_cnt as usize * 48);
        }
        let bm_len = r.i32()?.max(0) as usize;
        let mut bone_map = Vec::with_capacity(bm_len);
        for _ in 0..bm_len {
            bone_map.push(r.u16()?);
        }
        let num_vertices = r.u32()? as usize;
        let _max_inf = r.u32()?;
        r.skip(22);
        if (sf1 & 1) == 0 {
            let n1 = r.i32()?.max(0) as usize;
            r.skip(n1 * 4);
            let n2 = r.i32()?.max(0) as usize;
            r.skip(n2 * 8);
        }
        let disabled = r.i32()? != 0;
        sections.push(ParsedSection {
            mat_idx,
            base_index,
            index_count: num_tris * 3,
            base_vertex,
            num_vertices,
            bone_map,
            disabled,
        });
    }
    let req_b = r.i32()?.max(0) as usize;
    r.skip(req_b * 2 + 4);

    // 1. IndexBuffer
    r.skip(3);
    let ib_esz = r.i32()?.max(0) as usize;
    let ib_cnt = r.i32()?.max(0) as usize;
    let ib_raw = r.read(ib_esz * ib_cnt)?;
    let indices: Vec<u32> = if ib_esz == 2 {
        ib_raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]) as u32)
            .collect()
    } else {
        ib_raw
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    };

    // 2. PositionVertexBuffer
    let _ = (r.u32()?, r.u32()?);
    let pos_esz = r.i32()?.max(0) as usize;
    let pos_cnt = r.i32()?.max(0) as usize;
    let pos_raw = r.read(pos_esz * pos_cnt)?;
    let total_verts = pos_raw.len() / 12;
    let positions: Vec<[f32; 3]> = pos_raw
        .chunks_exact(12)
        .map(|c| {
            [
                f32::from_le_bytes(c[0..4].try_into().unwrap()),
                f32::from_le_bytes(c[4..8].try_into().unwrap()),
                f32::from_le_bytes(c[8..12].try_into().unwrap()),
            ]
        })
        .collect();

    // 3. StaticMeshVertexBuffer
    r.skip(2);
    let num_uvs = r.u32()? as usize;
    let sm_nv = r.u32()? as usize;
    let full_prec_uv = r.i32()? != 0;
    let _hi_tan = r.i32()?;
    let tan_esz = r.i32()?.max(0) as usize;
    let tan_cnt = r.i32()?.max(0) as usize;
    let tan_raw = r.read(tan_esz * tan_cnt)?;
    let tangents: Vec<[i8; 8]> = tan_raw
        .chunks_exact(8)
        .map(|c| std::array::from_fn(|k| c[k] as i8))
        .collect();

    let uv_esz = r.i32()?.max(0) as usize;
    let uv_cnt = r.i32()?.max(0) as usize;
    let uv_raw = r.read(uv_esz * uv_cnt)?;
    let mut texcoords = vec![[0u16; 8]; sm_nv];
    for v in 0..sm_nv {
        let mut uv_pair = [(0u16, 0u16); 4];
        for uvi in 0..num_uvs.min(4) {
            if full_prec_uv {
                let off = (v * num_uvs + uvi) * 8;
                let u = f32::from_le_bytes(uv_raw[off..off + 4].try_into().unwrap());
                let vv = f32::from_le_bytes(uv_raw[off + 4..off + 8].try_into().unwrap());
                uv_pair[uvi] = (f16::from_f32(u).to_bits(), f16::from_f32(vv).to_bits());
            } else {
                let off = (v * num_uvs + uvi) * 4;
                let u = u16::from_le_bytes([uv_raw[off], uv_raw[off + 1]]);
                let vv = u16::from_le_bytes([uv_raw[off + 2], uv_raw[off + 3]]);
                uv_pair[uvi] = (u, vv);
            }
        }
        let uv0 = uv_pair[0];
        for uvi in 0..4 {
            let p = if uvi < num_uvs { uv_pair[uvi] } else { uv0 };
            texcoords[v][uvi * 2] = p.0;
            texcoords[v][uvi * 2 + 1] = p.1;
        }
    }

    // 4. SkinWeightVertexBuffer (+ LookupVertexBuffer)
    r.skip(2);
    let _b_extra = r.i32()?;
    let max_inf = r.u32()? as usize;
    let _num_sw_bones = r.u32()?;
    let sw_nv = r.u32()? as usize;
    let b_16bit = r.i32()? != 0;
    let sw_esz = r.i32()?.max(0) as usize;
    let sw_cnt = r.i32()?.max(0) as usize;
    let sw_bytes = r.read(sw_esz * sw_cnt)?;
    r.skip(2);
    let lookup_nv = r.u32()? as usize;
    let l_esz = r.i32()?.max(0) as usize;
    let l_cnt = r.i32()?.max(0) as usize;
    let lookup_bytes = if l_cnt > 0 { r.read(l_esz * l_cnt)? } else { &[] };

    let idx_width = if b_16bit { 2 } else { 1 };
    let mut raw_joints = vec![[0i32; 8]; sw_nv];
    let mut raw_weights = vec![[0u8; 8]; sw_nv];
    if lookup_nv > 0 && lookup_bytes.len() >= sw_nv * 4 {
        for vi in 0..sw_nv {
            let lv = u32::from_le_bytes(lookup_bytes[vi * 4..vi * 4 + 4].try_into().unwrap());
            let off = (lv >> 8) as usize;
            let ninf = ((lv & 0xFF) as usize).min(8);
            if ninf == 0 {
                raw_weights[vi][0] = 255;
                continue;
            }
            for k in 0..ninf {
                raw_joints[vi][k] = if b_16bit {
                    u16::from_le_bytes([sw_bytes[off + k * 2], sw_bytes[off + k * 2 + 1]]) as i32
                } else {
                    sw_bytes[off + k] as i32
                };
                raw_weights[vi][k] = sw_bytes[off + ninf * idx_width + k];
            }
        }
    } else {
        let v_stride = max_inf * (idx_width + 1);
        for vi in 0..sw_nv {
            let row = &sw_bytes[vi * v_stride..vi * v_stride + v_stride];
            for k in 0..max_inf.min(8) {
                raw_joints[vi][k] = if b_16bit {
                    u16::from_le_bytes([row[k * 2], row[k * 2 + 1]]) as i32
                } else {
                    row[k] as i32
                };
                raw_weights[vi][k] = row[max_inf * idx_width + k];
            }
        }
    }

    // 5. ColorVertexBuffer (BGRA bytes)
    let mut colors = vec![[255u8; 4]; total_verts];
    if r.tell() + 10 <= sk_exp.serial_offset + sk_exp.serial_size {
        r.skip(2);
        let c_stride = r.u32()? as usize;
        let c_nv = r.u32()? as usize;
        if c_stride == 4 && c_nv == total_verts {
            let c_esz = r.i32()?.max(0) as usize;
            let c_cnt = r.i32()?.max(0) as usize;
            if c_esz * c_cnt == total_verts * 4 {
                let col_raw = r.read(c_esz * c_cnt)?;
                for v in 0..total_verts {
                    colors[v].copy_from_slice(&col_raw[v * 4..v * 4 + 4]);
                }
            }
        }
    }

    Ok(ParsedSkeletalMesh {
        bones,
        materials,
        sections,
        indices,
        positions,
        tangents,
        texcoords,
        colors,
        raw_joints,
        raw_weights,
    })
}

fn try_load_mip_bytes(
    store: &mut dyn AssetStore,
    vfs_no_ext: &str,
    bulk_base: usize,
    bflags: u32,
    off_in_file: i64,
    elem_cnt: i64,
    inline_bytes: &[u8],
    progress: &dyn Fn(&str),
) -> Option<Vec<u8>> {
    if elem_cnt < 0 {
        return None;
    }
    let need = elem_cnt as usize;
    if (bflags & 0x0100) == 0 {
        return (inline_bytes.len() == need).then(|| inline_bytes.to_vec());
    }
    let ub_off = if (bflags & 0x10000) != 0 {
        off_in_file.max(0) as usize
    } else {
        (off_in_file + bulk_base as i64).max(0) as usize
    };
    let candidates = if (bflags & 0x8000) != 0 {
        [format!("{vfs_no_ext}.uptnl"), format!("{vfs_no_ext}.ubulk")]
    } else {
        [format!("{vfs_no_ext}.ubulk"), format!("{vfs_no_ext}.uptnl")]
    };
    for ext_vfs in &candidates {
        if !store.has_file(ext_vfs) {
            continue;
        }
        if let Ok(bytes) = store.read_file(ext_vfs, ub_off, elem_cnt as isize, progress) {
            if bytes.len() == need {
                return Some(bytes);
            }
        }
    }
    None
}

fn ordered_mip_candidates<T>(
    mips: &[T],
    max_size: u32,
    min_dim: i32,
    dims: impl Fn(&T) -> (i32, i32),
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..mips.len())
        .filter(|&i| {
            let (w, h) = dims(&mips[i]);
            w >= min_dim && h >= min_dim && w.max(h) <= max_size as i32
        })
        .collect();
    order.extend((0..mips.len()).rev().filter(|&i| {
        let (w, h) = dims(&mips[i]);
        w >= min_dim && h >= min_dim && w.max(h) > max_size as i32
    }));
    order
}

pub fn export_texture_to_dds(
    store: &mut dyn AssetStore,
    vfs_no_ext: &str,
    dds_path: &Path,
    srgb: bool,
    force_opaque: bool,
    max_size: u32,
    progress: &dyn Fn(&str),
) -> Result<bool> {
    let ua_path = format!("{vfs_no_ext}.uasset");
    let ue_path = format!("{vfs_no_ext}.uexp");
    if !store.has_file(&ua_path) || !store.has_file(&ue_path) {
        return Ok(false);
    }
    let ua = store.read_file(&ua_path, 0, -1, progress)?;
    let ue = store.read_file(&ue_path, 0, -1, progress)?;
    let bulk_base = ua.len() + ue.len() - 4;
    let (names, imports, exports, full) = parse_uasset_package(&ua, &ue)?;

    if let Some(ood_exp) = exports
        .iter()
        .find(|e| e.class_name == "OodleTextureStorageProviderFactory")
    {
        let mut r = Reader::new(&full, ood_exp.serial_offset);
        let _ = read_tagged_properties(&mut r, &names, &imports, &exports)?;
        if r.i32()? == 1 {
            r.skip(16);
        }
        let pf_idx = r.i32()?;
        let _pf_num = r.i32()?;
        let pf_name = names
            .get(pf_idx as usize)
            .map(|s| s.as_str())
            .unwrap_or("");
        if pf_name == "None" {
            return Ok(false);
        }
        let _skip_rel = r.i64()?;
        let mip_cnt = r.i32()?.max(0) as usize;
        struct OodMip {
            sx: i32,
            sy: i32,
            is_prep: bool,
            ood_flags: u32,
            modes: [usize; 10],
            bflags: u32,
            elem_cnt: i64,
            off_in_file: i64,
            inline_bytes: Vec<u8>,
        }
        let mut mips = Vec::with_capacity(mip_cnt);
        for _ in 0..mip_cnt {
            let (sx, sy, _sz) = (r.i32()?, r.i32()?, r.i32()?);
            let is_prep = r.i32()? != 0;
            let (ood_flags, modes) = if is_prep {
                let _ver = r.u32()?;
                let oflags = r.u32()?;
                let mut m = [0usize; 10];
                for item in &mut m {
                    *item = r.i32()?.max(0) as usize;
                }
                (oflags, m)
            } else {
                (0, [0; 10])
            };
            let bflags = r.u32()?;
            let (elem_cnt, _disk_sz) = if (bflags & 0x2000) != 0 {
                (r.i64()?, r.i64()?)
            } else {
                (r.i32()? as i64, r.i32()? as i64)
            };
            let off_in_file = r.i64()?;
            let inline_bytes = if (bflags & 0x0100) != 0 {
                Vec::new()
            } else {
                r.read(elem_cnt.max(0) as usize)?.to_vec()
            };
            mips.push(OodMip {
                sx,
                sy,
                is_prep,
                ood_flags,
                modes,
                bflags,
                elem_cnt,
                off_in_file,
                inline_bytes,
            });
        }
        if mips.is_empty() {
            return Ok(false);
        }
        let mut selected: Option<(&OodMip, Vec<u8>)> = None;
        for idx in ordered_mip_candidates(&mips, max_size, 4, |m| (m.sx, m.sy)) {
            let m = &mips[idx];
            if let Some(data) = try_load_mip_bytes(
                store,
                vfs_no_ext,
                bulk_base,
                m.bflags,
                m.off_in_file,
                m.elem_cnt,
                &m.inline_bytes,
                progress,
            ) {
                selected = Some((m, data));
                break;
            }
        }
        let Some((chosen, mdata)) = selected else {
            return Ok(false);
        };

        let raw_blocks = if chosen.is_prep {
            bc7prep_decode(&chosen.modes, chosen.ood_flags, &mdata)?
        } else {
            mdata
        };
        if pf_name.contains("BC7") {
            let sx = chosen.sx as u32;
            let sy = chosen.sy as u32;
            if force_opaque {
                let mut rgba =
                    decode_rgba8_to_vec(BcnFormat::Bc7, &raw_blocks, sx as usize, sy as usize)
                        .map_err(|e| anyhow!("BC7 解碼失敗：{e}"))?;
                crate::fmodel_char::make_wuwa_opaque_alpha(&mut rgba);
                if sx >= 4 && sy >= 4 && sx % 4 == 0 && sy % 4 == 0 {
                    write_dds_bc3(dds_path, sx, sy, &rgba, srgb)?;
                } else {
                    write_dds_rgba8(dds_path, sx, sy, &rgba, srgb)?;
                }
            } else {
                let dxgi = if srgb {
                    DXGI_BC7_UNORM_SRGB
                } else {
                    DXGI_BC7_UNORM
                };
                write_dds_block(dds_path, sx, sy, dxgi, &raw_blocks)?;
            }
            return Ok(true);
        }
    }

    let Some(tex_exp) = exports.iter().find(|e| e.class_name == "Texture2D") else {
        return Ok(false);
    };
    let mut r = Reader::new(&full, tex_exp.serial_offset);
    let _ = read_tagged_properties(&mut r, &names, &imports, &exports)?;
    if r.i32()? == 1 {
        r.skip(16);
    }
    r.skip(4);
    let b_cooked = r.i32()? != 0;
    let kuro_inline_flag = r.i32()? != 0;
    if !b_cooked || !kuro_inline_flag {
        return Ok(false);
    }
    let pf_idx = r.i32()?;
    let _ = r.i32()?;
    let pf_name = names.get(pf_idx as usize).map(|s| s.as_str()).unwrap_or("");
    if pf_name == "None" {
        return Ok(false);
    }
    let _skip_off = r.i64()?;
    let (_sx0, _sy0, _packed) = (r.i32()?, r.i32()?, r.u32()?);
    let pixel_fmt = r.fstring()?;
    let (_first_mip, mip_cnt) = (r.i32()?, r.i32()?.max(0) as usize);
    struct InlineMip {
        mx: i32,
        my: i32,
        bflags: u32,
        elem_cnt: i64,
        off_in_file: i64,
        mbytes: Vec<u8>,
    }
    let mut in_mips = Vec::with_capacity(mip_cnt);
    for _ in 0..mip_cnt {
        let _m_cooked = r.i32()?;
        let bflags = r.u32()?;
        let (elem_cnt, _disk_sz) = if (bflags & 0x2000) != 0 {
            (r.i64()?, r.i64()?)
        } else {
            (r.i32()? as i64, r.i32()? as i64)
        };
        let off_in_file = r.i64()?;
        let mbytes = if (bflags & 0x0100) != 0 {
            Vec::new()
        } else {
            r.read(elem_cnt.max(0) as usize)?.to_vec()
        };
        let (mx, my, _mz) = (r.i32()?, r.i32()?, r.i32()?);
        in_mips.push(InlineMip {
            mx,
            my,
            bflags,
            elem_cnt,
            off_in_file,
            mbytes,
        });
    }
    if in_mips.is_empty() {
        return Ok(false);
    }
    let min_dim = if pixel_fmt.starts_with("PF_BC") || pixel_fmt.starts_with("PF_DXT") {
        4
    } else {
        1
    };
    let mut selected_in: Option<(&InlineMip, Vec<u8>)> = None;
    for idx in ordered_mip_candidates(&in_mips, max_size, min_dim, |m| (m.mx, m.my)) {
        let m = &in_mips[idx];
        if let Some(data) = try_load_mip_bytes(
            store,
            vfs_no_ext,
            bulk_base,
            m.bflags,
            m.off_in_file,
            m.elem_cnt,
            &m.mbytes,
            progress,
        ) {
            selected_in = Some((m, data));
            break;
        }
    }
    let Some((chosen_in, mbytes)) = selected_in else {
        return Ok(false);
    };

    let (mx, my) = (chosen_in.mx as u32, chosen_in.my as u32);
    match pixel_fmt.as_str() {
        "PF_B8G8R8A8" => {
            let mut rgba = vec![0u8; mbytes.len()];
            for (dst, src) in rgba.chunks_exact_mut(4).zip(mbytes.chunks_exact(4)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
            if force_opaque {
                crate::fmodel_char::make_wuwa_opaque_alpha(&mut rgba);
            }
            write_dds_rgba8(dds_path, mx, my, &rgba, srgb)?;
            Ok(true)
        }
        "PF_G8" => {
            let mut rgba = Vec::with_capacity(mbytes.len() * 4);
            for &g in &mbytes {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
            write_dds_rgba8(dds_path, mx, my, &rgba, srgb)?;
            Ok(true)
        }
        "PF_BC7" => {
            write_dds_block(
                dds_path,
                mx,
                my,
                if srgb { DXGI_BC7_UNORM_SRGB } else { DXGI_BC7_UNORM },
                &mbytes,
            )?;
            Ok(true)
        }
        "PF_DXT5" => {
            write_dds_block(
                dds_path,
                mx,
                my,
                if srgb { DXGI_BC3_UNORM_SRGB } else { DXGI_BC3_UNORM },
                &mbytes,
            )?;
            Ok(true)
        }
        "PF_DXT1" => {
            write_dds_block(
                dds_path,
                mx,
                my,
                if srgb { DXGI_BC1_UNORM_SRGB } else { DXGI_BC1_UNORM },
                &mbytes,
            )?;
            Ok(true)
        }
        "PF_BC5" => {
            write_dds_block(dds_path, mx, my, DXGI_BC5_UNORM, &mbytes)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

// ==============================================================================
// 5. UMorphTarget Sparse 16-Channel Facial Buffer Extractor
// ==============================================================================
pub fn extract_uasset_morph_buffers(
    uasset_bytes: &[u8],
    uexp_bytes: &[u8],
    active_sections: &[&ParsedSection],
    total_out_verts: usize,
) -> Result<Option<(Vec<u8>, Vec<u8>, usize)>> {
    let (names, imports, exports, full) = parse_uasset_package(uasset_bytes, uexp_bytes)?;
    let mut export_by_upper: HashMap<String, &UExport> = HashMap::new();
    for exp in &exports {
        if exp.class_name == "MorphTarget" {
            export_by_upper.insert(exp.name.to_ascii_uppercase(), exp);
        }
    }
    if export_by_upper.is_empty() {
        return Ok(None);
    }

    let mut max_src = total_out_verts * 2;
    for sec in active_sections {
        max_src = max_src.max(sec.base_vertex + sec.num_vertices);
    }
    let mut src_to_out = vec![-1i32; max_src.max(131_072)];
    let mut out_cursor = 0i32;
    for sec in active_sections {
        for k in 0..sec.num_vertices {
            src_to_out[sec.base_vertex + k] = out_cursor + k as i32;
        }
        out_cursor += sec.num_vertices as i32;
    }

    let mut dense = vec![[[0.0f32; 3]; NUM_CHANNELS]; total_out_verts];
    let mut any_found = false;

    for (ch_idx, &ch_name) in MORPH_CHANNELS.iter().enumerate() {
        let mut exp_opt = None;
        for &cand in wuwa_target_candidates(ch_name) {
            if let Some(&e) = export_by_upper.get(&cand.to_ascii_uppercase()) {
                exp_opt = Some(e);
                break;
            }
        }
        let Some(exp) = exp_opt else {
            continue;
        };
        let mut r = Reader::new(&full, exp.serial_offset);
        let _ = read_tagged_properties(&mut r, &names, &imports, &exports)?;
        if r.i32()? == 1 {
            r.skip(16);
        }
        r.skip(2);
        let lod_cnt = r.i32()?;
        if lod_cnt <= 0 {
            continue;
        }
        let delta_cnt = r.i32()?;
        if delta_cnt <= 0
            || r.tell() + (delta_cnt as usize) * 28 > exp.serial_offset + exp.serial_size
        {
            continue;
        }
        let raw = r.read(delta_cnt as usize * 28)?;
        for rec in raw.chunks_exact(28) {
            let px = f32::from_le_bytes(rec[0..4].try_into().unwrap());
            let py = f32::from_le_bytes(rec[4..8].try_into().unwrap());
            let pz = f32::from_le_bytes(rec[8..12].try_into().unwrap());
            let s_idx = u32::from_le_bytes(rec[24..28].try_into().unwrap()) as usize;
            if s_idx >= src_to_out.len() {
                continue;
            }
            let out_v = src_to_out[s_idx];
            if out_v >= 0 && (out_v as usize) < total_out_verts {
                dense[out_v as usize][ch_idx] = [px, py, pz];
                any_found = true;
            }
        }
    }

    if !any_found {
        return Ok(None);
    }

    let mut active_verts: Vec<u32> = Vec::new();
    for (v_idx, chs) in dense.iter().enumerate() {
        let mut max_n = 0.0f32;
        for d in chs {
            let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            if n > max_n {
                max_n = n;
            }
        }
        if max_n > 1e-3 {
            active_verts.push(v_idx as u32);
        }
    }
    if active_verts.is_empty() {
        return Ok(None);
    }

    let mut idx_bytes = Vec::with_capacity(active_verts.len() * 4);
    let mut del_bytes = Vec::with_capacity(active_verts.len() * NUM_CHANNELS * 16);
    for &vi in &active_verts {
        idx_bytes.extend_from_slice(&vi.to_le_bytes());
        for ch in 0..NUM_CHANNELS {
            let d = dense[vi as usize][ch];
            del_bytes.extend_from_slice(&d[0].to_le_bytes());
            del_bytes.extend_from_slice(&d[1].to_le_bytes());
            del_bytes.extend_from_slice(&d[2].to_le_bytes());
            del_bytes.extend_from_slice(&0.0f32.to_le_bytes());
        }
    }
    Ok(Some((idx_bytes, del_bytes, active_verts.len())))
}

pub fn extract_uasset_raw_morph_points(
    uasset_bytes: &[u8],
    uexp_bytes: &[u8],
    src_positions: &[[f32; 3]],
) -> Result<Vec<([f32; 3], [[f32; 3]; NUM_CHANNELS])>> {
    let (names, imports, exports, full) = parse_uasset_package(uasset_bytes, uexp_bytes)?;
    let mut export_by_upper: HashMap<String, &UExport> = HashMap::new();
    for exp in &exports {
        if exp.class_name == "MorphTarget" {
            export_by_upper.insert(exp.name.to_ascii_uppercase(), exp);
        }
    }
    if export_by_upper.is_empty() || src_positions.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_src: HashMap<usize, [[f32; 3]; NUM_CHANNELS]> = HashMap::new();
    for (ch_idx, &ch_name) in MORPH_CHANNELS.iter().enumerate() {
        let mut exp_opt = None;
        for &cand in wuwa_target_candidates(ch_name) {
            if let Some(&e) = export_by_upper.get(&cand.to_ascii_uppercase()) {
                exp_opt = Some(e);
                break;
            }
        }
        let Some(exp) = exp_opt else {
            continue;
        };
        let mut r = Reader::new(&full, exp.serial_offset);
        let _ = read_tagged_properties(&mut r, &names, &imports, &exports)?;
        if r.i32()? == 1 {
            r.skip(16);
        }
        r.skip(2);
        let lod_cnt = r.i32()?;
        if lod_cnt <= 0 {
            continue;
        }
        let delta_cnt = r.i32()?;
        if delta_cnt <= 0
            || r.tell() + (delta_cnt as usize) * 28 > exp.serial_offset + exp.serial_size
        {
            continue;
        }
        let raw = r.read(delta_cnt as usize * 28)?;
        for rec in raw.chunks_exact(28) {
            let px = f32::from_le_bytes(rec[0..4].try_into().unwrap());
            let py = f32::from_le_bytes(rec[4..8].try_into().unwrap());
            let pz = f32::from_le_bytes(rec[8..12].try_into().unwrap());
            let s_idx = u32::from_le_bytes(rec[24..28].try_into().unwrap()) as usize;
            if s_idx < src_positions.len() && (px * px + py * py + pz * pz) > 1e-6 {
                by_src.entry(s_idx).or_insert([[0.0f32; 3]; NUM_CHANNELS])[ch_idx] = [px, py, pz];
            }
        }
    }

    let mut pts = Vec::with_capacity(by_src.len());
    for (s_idx, chs) in by_src {
        pts.push((src_positions[s_idx], chs));
    }
    Ok(pts)
}

pub fn ensure_character_morph_buffers(
    char_id: &str,
    mesh_dir: Option<&Path>,
    skeleton_dir: &Path,
    game_dir: Option<&Path>,
    tools_dir: Option<&Path>,
) -> usize {
    let Some(md) = mesh_dir.filter(|d| d.is_dir()) else {
        return 0;
    };
    if has_morph_buffers(Some(md)) {
        return morph_vertex_count(Some(md));
    }
    let Some(gdir) = game_dir.filter(|d| d.is_dir()) else {
        return 0;
    };
    let pos_file = md.join("Position.buf");
    let Ok(pos_meta) = fs::metadata(&pos_file) else {
        return 0;
    };
    let total_verts = (pos_meta.len() / 12) as usize;
    if total_verts == 0 {
        return 0;
    }

    let bmap_path = skeleton_dir.join(format!("{char_id}_bone_map.json"));
    let bmap_val = fs::read_to_string(&bmap_path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let base_from_json = bmap_val
        .as_ref()
        .and_then(|v| v.get("base_character"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let stripped_id = char_id
        .split("_mod_")
        .next()
        .and_then(|s| s.split("__skin_").next())
        .unwrap_or(char_id)
        .to_string();
    let primary_base = base_from_json.unwrap_or(stripped_id);

    let mut try_ids = vec![char_id.to_string(), primary_base.clone()];
    if primary_base == "rover_male" {
        try_ids.push("rover_male_fmodel".to_string());
    } else if primary_base == "yangyang" {
        try_ids.push("yangyang_fmodel".to_string());
    }
    if let Some(no_skin) = primary_base.strip_suffix("_skin2") {
        try_ids.push(no_skin.to_string());
        if no_skin == "rover_male_fmodel" || no_skin == "rover_male" {
            try_ids.push("rover_male_fmodel".to_string());
        }
    }

    let Ok(cands) = discover_pak_characters(gdir, skeleton_dir, &[], tools_dir, &|_| {}) else {
        return 0;
    };
    let hit = try_ids
        .iter()
        .find_map(|tid| cands.iter().find(|c| &c.char_id == tid));
    let Some(hit) = hit else {
        return 0;
    };

    let Ok(mut store) = KuroPakStore::new(
        gdir,
        skeleton_dir,
        tools_dir,
        None,
        false,
        ROLE_PREFIX,
        &|_| {},
    ) else {
        return 0;
    };
    let Ok(ua) = store.read_file(&format!("{}.uasset", hit.vfs_path), 0, -1, &|_| {}) else {
        return 0;
    };
    let Ok(ue) = store.read_file(&format!("{}.uexp", hit.vfs_path), 0, -1, &|_| {}) else {
        return 0;
    };
    let Ok(sk) = parse_skeletal_mesh(&ua, &ue) else {
        return 0;
    };
    let mesh_scale = bmap_val
        .as_ref()
        .and_then(|v| v.get("mesh_scale"))
        .and_then(|v| v.as_f64())
        .filter(|&s| (0.1..=5.0).contains(&s))
        .unwrap_or(1.0) as f32;
    let active_secs: Vec<&ParsedSection> = sk
        .sections
        .iter()
        .filter(|s| !s.disabled && s.num_vertices > 0 && s.index_count > 0)
        .collect();
    let sum_nv: usize = active_secs.iter().map(|s| s.num_vertices).sum();
    if sum_nv == total_verts && (mesh_scale - 1.0).abs() <= 1e-4 {
        if let Ok(Some((idx_b, del_b, m_cnt))) =
            extract_uasset_morph_buffers(&ua, &ue, &active_secs, total_verts)
        {
            let _ = write_atomic(&md.join("MorphIndices.buf"), &idx_b);
            let _ = write_atomic(&md.join("MorphDeltas.buf"), &del_b);
            return m_cnt;
        }
    }

    // Spatial 3D vertex transfer for WWMI appearance mods / FModel meshes whose clothing vertex
    // count differs from the base .pak SkeletalMesh while preserving face & eye geometry.
    let Ok(mut src_pts) = extract_uasset_raw_morph_points(&ua, &ue, &sk.positions) else {
        return 0;
    };
    if src_pts.is_empty() {
        return 0;
    }
    if (mesh_scale - 1.0).abs() > 1e-4 {
        for (sp, chs) in &mut src_pts {
            sp[0] *= mesh_scale;
            sp[1] *= mesh_scale;
            sp[2] *= mesh_scale;
            for d in chs {
                d[0] *= mesh_scale;
                d[1] *= mesh_scale;
                d[2] *= mesh_scale;
            }
        }
    }
    let Ok(pos_raw) = fs::read(&pos_file) else {
        return 0;
    };
    if pos_raw.len() < total_verts * 12 {
        return 0;
    }

    let mut eligible = vec![false; total_verts];
    let mut marked_any = false;
    if let (Some(secs), Ok(idx_raw)) = (
        bmap_val
            .as_ref()
            .and_then(|v| v.get("sections"))
            .and_then(|v| v.as_array()),
        fs::read(md.join("Index.buf")),
    ) {
        let total_idx = idx_raw.len() / 4;
        for sec in secs {
            let kind = sec.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            if !matches!(kind, "face" | "eye") {
                continue;
            }
            let fi = sec.get("first_index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let ic = sec.get("index_count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let hi = (fi + ic).min(total_idx);
            for k in fi..hi {
                let o = k * 4;
                let v = u32::from_le_bytes(idx_raw[o..o + 4].try_into().unwrap()) as usize;
                if v < total_verts {
                    eligible[v] = true;
                    marked_any = true;
                }
            }
        }
    }
    if !marked_any {
        return 0;
    }

    const INV_CELL: f32 = 2.0; // 0.5 cm voxel grid
    let max_dist = 0.35 * mesh_scale.max(0.5);
    let max_dist_sq: f32 = max_dist * max_dist;
    let cell_of = |p: [f32; 3]| -> (i32, i32, i32) {
        (
            (p[0] * INV_CELL).floor() as i32,
            (p[1] * INV_CELL).floor() as i32,
            (p[2] * INV_CELL).floor() as i32,
        )
    };
    let mut grid: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
    for (i, &(p, _)) in src_pts.iter().enumerate() {
        grid.entry(cell_of(p)).or_default().push(i);
    }

    let mut matched: Vec<(u32, usize)> = Vec::new();
    for (v, &ok) in eligible.iter().enumerate() {
        if !ok {
            continue;
        }
        let o = v * 12;
        let p = [
            f32::from_le_bytes(pos_raw[o..o + 4].try_into().unwrap()),
            f32::from_le_bytes(pos_raw[o + 4..o + 8].try_into().unwrap()),
            f32::from_le_bytes(pos_raw[o + 8..o + 12].try_into().unwrap()),
        ];
        let (cx, cy, cz) = cell_of(p);
        let mut best_i: Option<usize> = None;
        let mut best_d2 = max_dist_sq;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(bucket) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &si in bucket {
                            let sp = src_pts[si].0;
                            let d2 = (p[0] - sp[0]).powi(2)
                                + (p[1] - sp[1]).powi(2)
                                + (p[2] - sp[2]).powi(2);
                            if d2 <= best_d2 {
                                best_d2 = d2;
                                best_i = Some(si);
                            }
                        }
                    }
                }
            }
        }
        if let Some(si) = best_i {
            matched.push((v as u32, si));
        }
    }
    if matched.len() < 16 {
        return 0;
    }

    let mut idx_bytes = Vec::with_capacity(matched.len() * 4);
    let mut del_bytes = Vec::with_capacity(matched.len() * NUM_CHANNELS * 16);
    for (vi, si) in &matched {
        idx_bytes.extend_from_slice(&vi.to_le_bytes());
        let chs = &src_pts[*si].1;
        for d in chs {
            del_bytes.extend_from_slice(&d[0].to_le_bytes());
            del_bytes.extend_from_slice(&d[1].to_le_bytes());
            del_bytes.extend_from_slice(&d[2].to_le_bytes());
            del_bytes.extend_from_slice(&0.0f32.to_le_bytes());
        }
    }
    if write_atomic(&md.join("MorphIndices.buf"), &idx_bytes).is_ok()
        && write_atomic(&md.join("MorphDeltas.buf"), &del_bytes).is_ok()
    {
        matched.len()
    } else {
        0
    }
}

// ==============================================================================
// 6. Discovery & Direct Character Import from Pak / Directory Store
// ==============================================================================
#[derive(Debug, Clone, Serialize)]
pub struct PakCharacterCandidate {
    pub char_id: String,
    pub name: String,
    pub vfs_path: String,
    pub model_stem: String,
    pub imported: bool,
}

pub fn discover_store_characters(
    store: &dyn AssetStore,
    existing_custom_ids: &[String],
) -> Vec<PakCharacterCandidate> {
    let custom_set: HashSet<&str> = existing_custom_ids.iter().map(|s| s.as_str()).collect();
    let re = Regex::new(r"^R2T1([A-Za-z0-9]+?)Md(\d+)$").unwrap();
    let mut files = store.list_files();
    files.sort();
    let mut seen_ids = HashSet::new();
    let mut results = Vec::new();
    for vfs in files {
        let low = vfs.to_ascii_lowercase();
        if !low.ends_with(".uasset") || !low.contains("/model/") || low.contains("lod") {
            continue;
        }
        let stem = Path::new(&vfs)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let Some(caps) = re.captures(stem) else {
            continue;
        };
        let (char_id, display_name) = resolve_role_codename(&caps[1], &caps[2]);
        if !seen_ids.insert(char_id.clone()) {
            continue;
        }
        let imported = custom_set.contains(char_id.as_str());
        results.push(PakCharacterCandidate {
            char_id,
            name: display_name,
            vfs_path: vfs[..vfs.len() - 7].to_string(),
            model_stem: stem.to_string(),
            imported,
        });
    }
    results
}

pub fn discover_pak_characters(
    game_dir: &Path,
    skeleton_dir: &Path,
    existing_custom_ids: &[String],
    tools_dir: Option<&Path>,
    progress: &dyn Fn(&str),
) -> Result<Vec<PakCharacterCandidate>> {
    let store = KuroPakStore::new(
        game_dir,
        skeleton_dir,
        tools_dir,
        None,
        false,
        ROLE_PREFIX,
        progress,
    )?;
    let found = discover_store_characters(&store, existing_custom_ids);
    if found.is_empty() {
        return Err(store.nothing_found_error());
    }
    Ok(found)
}

fn texture_relevance(tex: &str, mat_name: &str, model_dir_vfs: &str) -> (u8, String) {
    let tex = tex.to_ascii_lowercase();
    let own = mat_name.strip_prefix("MI_").unwrap_or(mat_name).to_ascii_lowercase();
    // ".../R2T1ChunMd10011/Model" -> "r2t1chunmd10011"
    let model = model_dir_vfs.rsplit('/').nth(1).unwrap_or("").to_ascii_lowercase();
    let rank = if tex.starts_with(&format!("t_{own}")) {
        0
    } else if !model.is_empty() && tex.starts_with(&format!("t_{model}")) {
        1
    } else {
        2
    };
    (rank, tex)
}

fn is_empty_material_ref(entry: &MatTexEntry) -> bool {
    entry.name.eq_ignore_ascii_case("M_Empty")
        || entry.package.to_ascii_lowercase().ends_with("/m_empty")
}

fn load_material_chain(
    store: &mut dyn AssetStore,
    start_vfs: &str,
    model_dir_vfs: &str,
    progress: &dyn Fn(&str),
) -> Result<(Option<i32>, bool, HashMap<String, MatTexEntry>)> {
    let mut blend_mode: Option<i32> = None;
    let mut is_empty = false;
    let mut merged: HashMap<String, MatTexEntry> = HashMap::new();
    let mut visited: HashSet<String> = HashSet::new();
    let mut cur_vfs = start_vfs.to_string();

    for _ in 0..8 {
        if cur_vfs.is_empty() || !visited.insert(cur_vfs.to_ascii_lowercase()) {
            break;
        }
        if !store.has_file(&format!("{cur_vfs}.uasset")) || !store.has_file(&format!("{cur_vfs}.uexp"))
        {
            break;
        }
        let parsed = parse_material_instance_details(
            &store.read_file(&format!("{cur_vfs}.uasset"), 0, -1, progress)?,
            &store.read_file(&format!("{cur_vfs}.uexp"), 0, -1, progress)?,
        )?;
        if blend_mode.is_none() {
            blend_mode = parsed.blend_mode;
        }
        let cur_dir = cur_vfs
            .rsplit_once('/')
            .map(|(d, _)| d)
            .unwrap_or(model_dir_vfs);
        for (k, mut entry) in parsed.tex_map {
            if entry.package.is_empty() && !entry.name.is_empty() {
                let rel = format!("{cur_dir}/{}", entry.name);
                if store.has_file(&format!("{rel}.uasset")) {
                    entry.package = rel;
                }
            }
            merged.entry(k).or_insert(entry);
        }
        let Some(parent) = parsed.parent else {
            break;
        };
        if is_empty_material_ref(&parent) {
            is_empty = merged.is_empty();
            break;
        }
        if blend_mode.is_none() {
            let p_low = parent.name.to_ascii_lowercase();
            if p_low.contains("translucent") || p_low.contains("glass") {
                blend_mode = Some(2);
            }
        }
        let next = if !parent.package.is_empty()
            && store.has_file(&format!("{}.uasset", parent.package))
        {
            parent.package
        } else {
            let rel = format!("{cur_dir}/{}", parent.name);
            if store.has_file(&format!("{rel}.uasset")) {
                rel
            } else {
                format!("{model_dir_vfs}/{}", parent.name)
            }
        };
        cur_vfs = next;
    }

    Ok((blend_mode, is_empty, merged))
}

fn resolve_store_material_textures(
    store: &mut dyn AssetStore,
    model_dir_vfs: &str,
    mat_info: &ParsedMaterial,
    progress: &dyn Fn(&str),
) -> Result<(i32, bool, HashMap<String, String>)> {
    let mat_name = &mat_info.name;
    let mut mi_vfs = if mat_info.package.is_empty() {
        format!("{model_dir_vfs}/{mat_name}")
    } else {
        mat_info.package.clone()
    };
    if !store.has_file(&format!("{mi_vfs}.uasset"))
        && store.has_file(&format!("{model_dir_vfs}/{mat_name}.uasset"))
    {
        mi_vfs = format!("{model_dir_vfs}/{mat_name}");
    }

    let (blend_opt, is_empty_material, tex_params) =
        load_material_chain(store, &mi_vfs, model_dir_vfs, progress)?;
    let blend_mode = blend_opt.unwrap_or(0);

    let ol_vfs = format!("{mi_vfs}_OL");
    let (_, _, ol_params) = load_material_chain(store, &ol_vfs, model_dir_vfs, progress)?;

    let locate_tex = |store: &dyn AssetStore, tentry: Option<&MatTexEntry>| -> Option<String> {
        let entry = tentry?;
        if entry.name.is_empty() {
            return None;
        }
        let cands = [entry.package.clone(), format!("{model_dir_vfs}/{}", entry.name)];
        for cand in cands {
            if !cand.is_empty() && store.has_file(&format!("{cand}.uasset")) {
                return Some(cand);
            }
        }
        None
    };

    // A material can reference several textures with the same suffix (e.g. a shared star
    // pattern): prefer the one named after the material, then one of this model.
    let mut by_relevance: Vec<&MatTexEntry> = tex_params.values().collect();
    by_relevance.sort_by_cached_key(|t| {
        texture_relevance(&t.name, mat_name, model_dir_vfs)
    });

    let pick = |store: &dyn AssetStore,
                keys: &[&str],
                suffix_fallbacks: &[&str]|
     -> Option<String> {
        for &k in keys {
            if let Some(hit) = locate_tex(store, tex_params.get(k)) {
                return Some(hit);
            }
        }
        let stem = mat_name.strip_prefix("MI_").unwrap_or(mat_name);
        for &sfx in suffix_fallbacks {
            let sfx_low = sfx.to_ascii_lowercase();
            for &tentry in &by_relevance {
                if tentry.name.to_ascii_lowercase().ends_with(&sfx_low) {
                    if let Some(hit) = locate_tex(store, Some(tentry)) {
                        return Some(hit);
                    }
                }
            }
        }
        for &sfx in suffix_fallbacks {
            let cand = format!("{model_dir_vfs}/T_{stem}{sfx}");
            if store.has_file(&format!("{cand}.uasset")) {
                return Some(cand);
            }
        }
        None
    };

    let mut found = HashMap::new();
    let d_vfs = pick(store, &["MainTex", "PM_Diffuse"], &["_D"]);
    if let Some(ref dv) = d_vfs {
        found.insert("diffuse".into(), dv.clone());
    }
    let ol_hit = locate_tex(
        store,
        ol_params.get("MainTex").or_else(|| ol_params.get("PM_Diffuse")),
    );
    if let Some(ov) = ol_hit {
        found.insert("outline_diffuse".into(), ov);
    } else if let Some(dv) = d_vfs {
        found.insert("outline_diffuse".into(), dv);
    }
    if let Some(v) = pick(store, &["Normal_Roughness_Metallic", "PM_Normals"], &["_N"]) {
        found.insert("normal".into(), v);
    }
    if let Some(v) = pick(store, &["MaskTex"], &["_HM"]) {
        found.insert("hair_mask".into(), v);
    }
    if let Some(v) = pick(store, &["TypeMask"], &["_ID"]) {
        if v.to_ascii_lowercase().ends_with("_id") {
            found.insert("id_mask".into(), v);
        }
    }
    if let Some(v) = pick(store, &["TypeMask"], &["_FTM"]) {
        if v.to_ascii_lowercase().ends_with("_ftm") {
            found.insert("type_mask".into(), v);
        }
    }
    if let Some(v) = pick(store, &["RegionIDTex"], &["_RGID"]) {
        found.insert("region_id".into(), v);
    }
    if let Some(v) = pick(store, &["Ramp"], &["_Skin"]) {
        found.insert("skin".into(), v);
    } else {
        let prefix = format!("{model_dir_vfs}/").to_ascii_lowercase();
        let mut files = store.list_files();
        files.sort();
        for f in files {
            let fl = f.to_ascii_lowercase();
            if fl.starts_with(&prefix) && fl.ends_with("_skin.uasset") {
                found.insert("skin".into(), f[..f.len() - 7].to_string());
                break;
            }
        }
    }
    Ok((blend_mode, is_empty_material, found))
}

/// The slots a material fills (role to texture) and every texture it binds at all.
pub(crate) fn material_texture_usage(
    store: &mut dyn AssetStore,
    model_dir_vfs: &str,
    mat: &ParsedMaterial,
    progress: &dyn Fn(&str),
) -> Result<(HashMap<String, String>, Vec<String>)> {
    let (_, _, roles) = resolve_store_material_textures(store, model_dir_vfs, mat, progress)?;
    let mut start = if mat.package.is_empty() {
        format!("{model_dir_vfs}/{}", mat.name)
    } else {
        mat.package.clone()
    };
    if !store.has_file(&format!("{start}.uasset")) {
        start = format!("{model_dir_vfs}/{}", mat.name);
    }
    let mut all: Vec<String> = Vec::new();
    for vfs in [start.clone(), format!("{start}_OL")] {
        let (_, _, params) = load_material_chain(store, &vfs, model_dir_vfs, progress)?;
        for t in params.into_values().filter(|t| !t.name.is_empty()) {
            for cand in [t.package, format!("{model_dir_vfs}/{}", t.name)] {
                if !cand.is_empty() && store.has_file(&format!("{cand}.uasset")) {
                    all.push(cand);
                    break;
                }
            }
        }
    }
    all.sort();
    all.dedup();
    Ok((roles, all))
}

pub fn import_character_from_store(
    store: &mut dyn AssetStore,
    vfs_model_no_ext: &str,
    char_id: &str,
    display_name: &str,
    skeleton_dir: &Path,
    host_id: &str,
    progress: &dyn Fn(&str),
) -> Result<BundleSummary> {
    let mut vfs_no_ext = vfs_model_no_ext.replace('\\', "/").trim_start_matches('/').to_string();
    if vfs_no_ext.to_ascii_lowercase().ends_with(".uasset") {
        vfs_no_ext.truncate(vfs_no_ext.len() - 7);
    }
    let model_dir_vfs = vfs_no_ext
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();

    progress(&format!(
        "直讀角色骨架與網格：{}…",
        Path::new(&vfs_no_ext)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
    ));
    let ua_bytes = store.read_file(&format!("{vfs_no_ext}.uasset"), 0, -1, progress)?;
    let ue_bytes = store.read_file(&format!("{vfs_no_ext}.uexp"), 0, -1, progress)?;
    let sk = parse_skeletal_mesh(&ua_bytes, &ue_bytes)?;
    let parents: Vec<i32> = sk.bones.iter().map(|b| b.parent).collect();
    let tex_dir = skeleton_dir.join("meshes").join(char_id).join("Textures");
    fs::create_dir_all(&tex_dir)?;

    let mut pos_bytes = Vec::new();
    let mut vec_bytes = Vec::new();
    let mut uv_bytes = Vec::new();
    let mut col_bytes = Vec::new();
    let mut b8_bytes = Vec::new();
    let mut b16_bytes = Vec::new();
    let mut idx_bytes = Vec::new();

    struct OwnedCloud {
        kind: &'static str,
        pos_cm: Vec<[f32; 3]>,
        joints4: Vec<[i32; 4]>,
        weights4: Vec<[f32; 4]>,
    }
    let mut owned_clouds = Vec::new();
    let mut sections_meta = Vec::new();
    let mut converted_textures: HashMap<(String, bool, bool), String> = HashMap::new();
    let mut shared_skin_dds = String::new();
    let mut vertex_offset = 0i64;
    let mut index_offset = 0usize;

    for sec in &sk.sections {
        if sec.disabled || sec.num_vertices == 0 || sec.index_count == 0 {
            continue;
        }
        let mat_info = sk
            .materials
            .get(sec.mat_idx)
            .map(|m| ParsedMaterial {
                name: m.name.clone(),
                package: m.package.clone(),
            })
            .unwrap_or_else(|| ParsedMaterial {
                name: format!("Sec{}", sections_meta.len()),
                package: String::new(),
            });
        let (blend_mode, is_empty_material, tex_vfs_map) =
            resolve_store_material_textures(store, &model_dir_vfs, &mat_info, progress)?;
        let mat_low = mat_info.name.to_ascii_lowercase();
        let kind = if is_empty_material
            || (mat_low.ends_with("_ol") && !tex_vfs_map.contains_key("diffuse"))
        {
            "hidden"
        } else {
            classify_primitive(&mat_info.name, blend_mode)
        };

        let (bv, nv, bi, ic) = (
            sec.base_vertex,
            sec.num_vertices,
            sec.base_index,
            sec.index_count,
        );
        let mut pos_cm = Vec::with_capacity(nv);
        let mut joints4 = Vec::with_capacity(nv);
        let mut weights4 = Vec::with_capacity(nv);
        let bmap_max = sec.bone_map.len().saturating_sub(1);

        for v in bv..(bv + nv) {
            let p = sk.positions[v];
            pos_cm.push(p);
            pos_bytes.extend_from_slice(&p[0].to_le_bytes());
            pos_bytes.extend_from_slice(&p[1].to_le_bytes());
            pos_bytes.extend_from_slice(&p[2].to_le_bytes());
            for b in sk.tangents[v] {
                vec_bytes.push(b as u8);
            }
            for u in sk.texcoords[v] {
                uv_bytes.extend_from_slice(&u.to_le_bytes());
            }
            col_bytes.extend_from_slice(&sk.colors[v]);

            let rj = sk.raw_joints[v];
            let rw = sk.raw_weights[v];
            let mut pairs = [(0i32, 0.0f32); 8];
            for k in 0..8 {
                let loc_j = (rj[k].max(0) as usize).min(bmap_max);
                pairs[k] = (sec.bone_map[loc_j] as i32, rw[k] as f32);
            }
            pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            joints4.push([pairs[0].0, pairs[1].0, pairs[2].0, pairs[3].0]);
            weights4.push([pairs[0].1, pairs[1].1, pairs[2].1, pairs[3].1]);
        }

        let (loc_j, u8_w, local_to_skel) = compact_primitive_bones(&joints4, &weights4, &parents);
        for v in 0..nv {
            b8_bytes.extend_from_slice(&loc_j[v]);
            b8_bytes.extend_from_slice(&u8_w[v]);
            b16_bytes.extend_from_slice(&loc_j[v]);
            b16_bytes.extend_from_slice(&[0u8; 4]);
            b16_bytes.extend_from_slice(&u8_w[v]);
            b16_bytes.extend_from_slice(&[0u8; 4]);
        }

        for k in bi..(bi + ic) {
            let val = (sk.indices[k] as i64 - bv as i64 + vertex_offset) as u32;
            idx_bytes.extend_from_slice(&val.to_le_bytes());
        }
        owned_clouds.push(OwnedCloud {
            kind,
            pos_cm,
            joints4,
            weights4,
        });

        progress(&format!(
            "直讀貼圖：{}（{nv} 頂點，{} 根驅動骨）…",
            mat_info.name,
            local_to_skel.len()
        ));
        let mut role_dds = HashMap::new();
        for (role, tvfs) in tex_vfs_map {
            let srgb = matches!(role.as_str(), "diffuse" | "outline_diffuse" | "skin");
            let force_opaque =
                blend_mode >= 1 && matches!(role.as_str(), "diffuse" | "outline_diffuse");
            let cache_key = (tvfs.to_ascii_lowercase(), srgb, force_opaque);
            if !converted_textures.contains_key(&cache_key) {
                let tstem = Path::new(&tvfs)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("tex");
                let dds_name = format!(
                    "{tstem}{}.dds",
                    if force_opaque { "_opaque" } else { "" }
                );
                let ok = export_texture_to_dds(
                    store,
                    &tvfs,
                    &tex_dir.join(&dds_name),
                    srgb,
                    force_opaque,
                    MAX_TEXTURE_SIZE,
                    progress,
                )?;
                if !ok {
                    continue;
                }
                converted_textures.insert(cache_key.clone(), dds_name);
            }
            let dds = converted_textures[&cache_key].clone();
            if role == "skin" && shared_skin_dds.is_empty() {
                shared_skin_dds = dds.clone();
            }
            role_dds.insert(role, dds);
        }
        sections_meta.push(SectionDef {
            section: sections_meta.len(),
            kind: kind.to_string(),
            auto_kind: None,
            material: mat_info.name,
            blend_mode: Some(blend_mode),
            opacity: if kind == "alpha" { Some(0.42) } else { None },
            first_index: index_offset,
            index_count: ic,
            vertex_count: nv,
            ue4_base_index: Some(bi),
            ue4_bone_map: sec.bone_map.iter().map(|&x| x as usize).collect(),
            local_to_skeleton: local_to_skel,
            textures: role_dds,
        });
        vertex_offset += nv as i64;
        index_offset += ic;
    }

    // Missing textures are replaced by plain white ones, so a character without any would
    // show up in the game as a white figure.
    if !sections_meta
        .iter()
        .any(|s| !matches!(s.kind.as_str(), "star" | "hidden") && s.textures.contains_key("diffuse"))
    {
        bail!("找不到「{display_name}」的貼圖檔，所以沒有匯入。\n請先在遊戲裡把角色與畫質資源下載完成，再重新匯入。");
    }

    let clouds: Vec<PrimCloud<'_>> = owned_clouds
        .iter()
        .map(|c| PrimCloud {
            kind: c.kind,
            pos_cm: &c.pos_cm,
            joints4: &c.joints4,
            weights4: &c.weights4,
        })
        .collect();
    let mut extra = BTreeMap::new();
    extra.insert("source_pak_vfs".into(), serde_json::json!(vfs_no_ext));
    extra.insert("source_kind".into(), serde_json::json!("pak_direct"));

    let mut summary = write_character_bundle(
        char_id,
        display_name,
        skeleton_dir,
        &sk.bones,
        &sections_meta,
        &clouds,
        &pos_bytes,
        &vec_bytes,
        &uv_bytes,
        &col_bytes,
        &b8_bytes,
        &b16_bytes,
        &idx_bytes,
        host_id,
        &shared_skin_dds,
        extra,
        Some("pak_direct"),
        None,
        converted_textures.len(),
    )?;

    let active_secs: Vec<&ParsedSection> = sk
        .sections
        .iter()
        .filter(|s| !s.disabled && s.num_vertices > 0 && s.index_count > 0)
        .collect();
    if let Ok(Some((idx_b, del_b, m_cnt))) =
        extract_uasset_morph_buffers(&ua_bytes, &ue_bytes, &active_secs, vertex_offset as usize)
    {
        let mesh_out = skeleton_dir.join("meshes").join(char_id);
        write_atomic(&mesh_out.join("MorphIndices.buf"), &idx_b)?;
        write_atomic(&mesh_out.join("MorphDeltas.buf"), &del_b)?;
        summary.morph_vertices = Some(m_cnt);
        progress(&format!(
            "已擷取臉部表情／口型 MorphTarget（{m_cnt} 臉部頂點，16 通道）"
        ));
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_named_after_the_material_win() {
        let best = |mat: &str, names: &[&str]| {
            let dir = "Client/Content/Aki/Character/Role/FemaleM/Aimisi/R2T1AimisiMd10011/Model";
            let mut v = names.to_vec();
            v.sort_by_cached_key(|t| texture_relevance(t, mat, dir));
            v[0].to_string()
        };
        let names = ["T_6XingStar_D", "T_R2T1AimisiMd10011Up01_D", "T_R2T1AimisiMd10011Fx01_D"];
        assert_eq!(best("MI_R2T1AimisiMd10011Fx01", &names), "T_R2T1AimisiMd10011Fx01_D");
        assert_eq!(best("MI_6XingStar", &names), "T_6XingStar_D");
        assert_eq!(best("MI_R2T1AimisiMd10011Item", &names[..2]), "T_R2T1AimisiMd10011Up01_D");
    }

    /// Players download the textures as HD or UHD; either folder alone must be picked up.
    #[test]
    fn texture_paks_are_found_in_any_quality_folder() {
        let base = std::env::temp_dir().join(format!("wai_tiers_{}", std::process::id()));
        let content = base.join("Client").join("Content");
        for (dir, file) in [("Paks", "a.pak"), ("UHD", "a-UHD-W.pak"), ("Aki", "notes.txt")] {
            fs::create_dir_all(content.join(dir)).unwrap();
            fs::write(content.join(dir).join(file), b"x").unwrap();
        }
        let store = KuroPakStore::new(&base, &base.join("skeletons"), None, None, true, "", &|_| {}).unwrap();
        let names = |hd| -> Vec<String> {
            let paks = store.collect_pak_files(hd);
            paks.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect()
        };
        assert_eq!(names(true), ["a-UHD-W.pak", "a.pak"]);
        assert_eq!(names(false), ["a.pak"]);
        fs::remove_dir_all(&base).unwrap();
    }

    /// Damaged paks must be counted and reported, never crash or look like an empty game.
    #[test]
    fn damaged_or_missing_paks_are_explained() {
        let base = std::env::temp_dir().join(format!("wai_bad_paks_{}", std::process::id()));
        let paks = base.join("Client").join("Content").join("Paks");
        fs::create_dir_all(&paks).unwrap();
        let scan = || {
            KuroPakStore::new(&base, &base.join("skeletons"), None, None, false, ROLE_PREFIX, &|_| {})
                .unwrap()
        };
        let empty = scan();
        assert_eq!(empty.scan.total, 0);
        assert!(empty.require_characters().unwrap_err().to_string().contains("找不到遊戲封包"));

        let write = |name: &str, body: &[u8], off: i64, size: i64| {
            let mut b = body.to_vec();
            b.extend([0u8; 17]); // key guid + "index is not encrypted"
            b.extend(PAK_MAGIC.to_le_bytes());
            b.extend(12u32.to_le_bytes());
            b.extend(off.to_le_bytes());
            b.extend(size.to_le_bytes());
            b.extend([0u8; 180]);
            fs::write(paks.join(name), b).unwrap();
        };
        fs::write(paks.join("a_tiny.pak"), b"x").unwrap();
        fs::write(paks.join("b_nofooter.pak"), [7u8; 4096]).unwrap();
        write("c_huge.pak", &[0; 4096], 0, 1_000_000_000_000_000);
        write("d_negative.pak", &[0; 4096], -5, 16);
        write("e_truncated.pak", &[1; 64], 0, 10);
        // Valid start, then a file table whose length is negative.
        let mut idx = vec![0u8; 4 + 12 + 4];
        idx.extend(1i32.to_le_bytes());
        idx.extend([0u8; 36]);
        idx.extend((-1i32).to_le_bytes());
        let len = idx.len() as i64;
        write("f_badtable.pak", &idx, 0, len);

        let bad = scan();
        assert_eq!((bad.scan.total, bad.scan.failed, bad.scan.mounted), (6, 6, 0));
        assert!(bad.require_characters().unwrap_err().to_string().contains("讀取失敗 6"));
        fs::remove_dir_all(&base).unwrap();
    }

    struct FakeMip {
        sx: i32,
        sy: i32,
        bflags: u32,
        off: i64,
        len: i64,
        inline: Vec<u8>,
    }

    fn pick_tier_mip(store: &mut dyn AssetStore, vfs_no_ext: &str, mips: &[FakeMip]) -> (i32, Vec<u8>) {
        for idx in ordered_mip_candidates(mips, 1024, 4, |m| (m.sx, m.sy)) {
            let m = &mips[idx];
            if let Some(data) = try_load_mip_bytes(
                store,
                vfs_no_ext,
                100,
                m.bflags,
                m.off,
                m.len,
                &m.inline,
                &|_| {},
            ) {
                return (m.sx, data);
            }
        }
        panic!("expected at least one available mip tier");
    }

    #[test]
    fn texture_mip_fallback_across_three_download_tiers() {
        let base_tmp = std::env::temp_dir().join(format!("wai_pak_tiers_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base_tmp);
        let tex_vfs = "Client/Content/Test/T_Body_D";

        let mips = vec![
            FakeMip { sx: 2048, sy: 2048, bflags: 0x0100 | 0x8000 | 0x10000, off: 0, len: 64, inline: vec![] },
            FakeMip { sx: 1024, sy: 1024, bflags: 0x0100 | 0x8000 | 0x10000, off: 0, len: 16, inline: vec![] },
            FakeMip { sx: 512, sy: 512, bflags: 0x0100, off: -100, len: 12, inline: vec![] },
            FakeMip { sx: 256, sy: 256, bflags: 0, off: 0, len: 8, inline: vec![0xEE; 8] },
        ];

        // 1. Full HD tier (.uptnl present) -> picks 1024x1024 .uptnl
        let d1 = base_tmp.join("tier_full");
        fs::create_dir_all(d1.join("Client/Content/Test")).unwrap();
        fs::write(d1.join("Client/Content/Test/T_Body_D.uptnl"), vec![0xAA; 16]).unwrap();
        fs::write(d1.join("Client/Content/Test/T_Body_D.ubulk"), vec![0xBB; 12]).unwrap();
        let mut s1 = DirectoryAssetStore::new(&d1, "").unwrap();
        let (sz1, b1) = pick_tier_mip(&mut s1, tex_vfs, &mips);
        assert_eq!((sz1, b1), (1024, vec![0xAA; 16]));

        // 2. Medium tier (.uptnl absent, .ubulk present) -> falls back from 1024 to 512 .ubulk
        let d2 = base_tmp.join("tier_medium");
        fs::create_dir_all(d2.join("Client/Content/Test")).unwrap();
        fs::write(d2.join("Client/Content/Test/T_Body_D.ubulk"), vec![0xBB; 12]).unwrap();
        let mut s2 = DirectoryAssetStore::new(&d2, "").unwrap();
        let (sz2, b2) = pick_tier_mip(&mut s2, tex_vfs, &mips);
        assert_eq!((sz2, b2), (512, vec![0xBB; 12]));

        // 3. Lowest/Lite tier (neither .uptnl nor .ubulk) -> falls back to 256 inline .uexp
        let d3 = base_tmp.join("tier_lite");
        fs::create_dir_all(d3.join("Client/Content/Test")).unwrap();
        let mut s3 = DirectoryAssetStore::new(&d3, "").unwrap();
        let (sz3, b3) = pick_tier_mip(&mut s3, tex_vfs, &mips);
        assert_eq!((sz3, b3), (256, vec![0xEE; 8]));

        let _ = fs::remove_dir_all(&base_tmp);
    }

    fn build_test_mi_asset(
        mi_name: &str,
        parent: Option<(&str, &str, &str)>,
        tex_params: &[(&str, &str, &str)],
        blend_mode: Option<&str>,
    ) -> (Vec<u8>, Vec<u8>) {
        let mut names: Vec<String> = vec![
            "None".into(),
            "Class".into(),
            "Package".into(),
            "MaterialInstanceConstant".into(),
            "ObjectProperty".into(),
            "ArrayProperty".into(),
            "StructProperty".into(),
            "MaterialParameterInfo".into(),
            "NameProperty".into(),
            "ByteProperty".into(),
            "EnumProperty".into(),
            "Parent".into(),
            "TextureParameterValues".into(),
            "ParameterInfo".into(),
            "ParameterValue".into(),
            "Name".into(),
            "BasePropertyOverrides".into(),
            "BlendMode".into(),
            "EBlendMode".into(),
            mi_name.into(),
        ];
        let mut push_name = |s: &str| -> i32 {
            if let Some(pos) = names.iter().position(|x| x == s) {
                pos as i32
            } else {
                names.push(s.to_string());
                (names.len() - 1) as i32
            }
        };

        // Imports: each entry is (cls_pkg, cls_name, outer, obj_name)
        let mut imports: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mic_cls_idx = {
            let i = imports.len();
            imports.push((push_name("/Script/Engine"), push_name("Class"), 0, push_name("MaterialInstanceConstant")));
            -((i as i32) + 1)
        };
        let parent_imp_idx = parent.map(|(cls, obj, pkg_path)| {
            let pkg_idx = if pkg_path.is_empty() {
                0
            } else {
                let pi = imports.len();
                imports.push((push_name("/Script/CoreUObject"), push_name("Package"), 0, push_name(pkg_path)));
                -((pi as i32) + 1)
            };
            let i = imports.len();
            imports.push((push_name("/Script/Engine"), push_name(cls), pkg_idx, push_name(obj)));
            -((i as i32) + 1)
        });
        let tex_imp_indices: Vec<i32> = tex_params
            .iter()
            .map(|&(pname, tname, pkg_path)| {
                let _ = push_name(pname);
                let pkg_idx = if pkg_path.is_empty() {
                    0
                } else {
                    let pi = imports.len();
                    imports.push((push_name("/Script/CoreUObject"), push_name("Package"), 0, push_name(pkg_path)));
                    -((pi as i32) + 1)
                };
                let i = imports.len();
                imports.push((push_name("/Script/Engine"), push_name("Texture2D"), pkg_idx, push_name(tname)));
                -((i as i32) + 1)
            })
            .collect();
        if let Some(bm) = blend_mode {
            let _ = push_name(bm);
        }

        let write_fname = |out: &mut Vec<u8>, idx: i32| {
            out.extend_from_slice(&idx.to_le_bytes());
            out.extend_from_slice(&0i32.to_le_bytes());
        };
        let write_fstr = |out: &mut Vec<u8>, s: &str| {
            let len = (s.len() + 1) as i32;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(s.as_bytes());
            out.push(0);
        };

        // Serialize uexp properties first so we know serial_size, while building against placeholder offset
        let mut uexp = Vec::new();
        if let Some(pidx) = parent_imp_idx {
            write_fname(&mut uexp, push_name("Parent"));
            write_fname(&mut uexp, push_name("ObjectProperty"));
            uexp.extend_from_slice(&4i32.to_le_bytes());
            uexp.extend_from_slice(&0i32.to_le_bytes());
            uexp.push(0);
            uexp.extend_from_slice(&pidx.to_le_bytes());
        }
        if let Some(bm) = blend_mode {
            let mut bpo = Vec::new();
            write_fname(&mut bpo, push_name("BlendMode"));
            write_fname(&mut bpo, push_name("ByteProperty"));
            bpo.extend_from_slice(&8i32.to_le_bytes());
            bpo.extend_from_slice(&0i32.to_le_bytes());
            write_fname(&mut bpo, push_name("EBlendMode"));
            bpo.push(0);
            write_fname(&mut bpo, push_name(bm));
            write_fname(&mut bpo, push_name("None"));

            write_fname(&mut uexp, push_name("BasePropertyOverrides"));
            write_fname(&mut uexp, push_name("StructProperty"));
            uexp.extend_from_slice(&(bpo.len() as i32).to_le_bytes());
            uexp.extend_from_slice(&0i32.to_le_bytes());
            write_fname(&mut uexp, push_name("MaterialInstanceBasePropertyOverrides"));
            uexp.extend_from_slice(&[0u8; 17]);
            uexp.extend_from_slice(&bpo);
        }
        if !tex_params.is_empty() {
            let mut arr = Vec::new();
            arr.extend_from_slice(&(tex_params.len() as i32).to_le_bytes());
            write_fname(&mut arr, push_name("TextureParameterValues"));
            write_fname(&mut arr, push_name("StructProperty"));
            arr.extend_from_slice(&0u64.to_le_bytes());
            write_fname(&mut arr, push_name("TextureParameterValue"));
            arr.extend_from_slice(&[0u8; 17]);
            for (idx, &(pname, _, _)) in tex_params.iter().enumerate() {
                let mut pi = Vec::new();
                write_fname(&mut pi, push_name("Name"));
                write_fname(&mut pi, push_name("NameProperty"));
                pi.extend_from_slice(&8i32.to_le_bytes());
                pi.extend_from_slice(&0i32.to_le_bytes());
                pi.push(0);
                write_fname(&mut pi, push_name(pname));
                write_fname(&mut pi, push_name("None"));

                write_fname(&mut arr, push_name("ParameterInfo"));
                write_fname(&mut arr, push_name("StructProperty"));
                arr.extend_from_slice(&(pi.len() as i32).to_le_bytes());
                arr.extend_from_slice(&0i32.to_le_bytes());
                write_fname(&mut arr, push_name("MaterialParameterInfo"));
                arr.extend_from_slice(&[0u8; 17]);
                arr.extend_from_slice(&pi);

                write_fname(&mut arr, push_name("ParameterValue"));
                write_fname(&mut arr, push_name("ObjectProperty"));
                arr.extend_from_slice(&4i32.to_le_bytes());
                arr.extend_from_slice(&0i32.to_le_bytes());
                arr.push(0);
                arr.extend_from_slice(&tex_imp_indices[idx].to_le_bytes());
                write_fname(&mut arr, push_name("None"));
            }
            write_fname(&mut uexp, push_name("TextureParameterValues"));
            write_fname(&mut uexp, push_name("ArrayProperty"));
            uexp.extend_from_slice(&(arr.len() as i32).to_le_bytes());
            uexp.extend_from_slice(&0i32.to_le_bytes());
            write_fname(&mut uexp, push_name("StructProperty"));
            uexp.push(0);
            uexp.extend_from_slice(&arr);
        }
        let mi_name_idx = push_name(mi_name);
        write_fname(&mut uexp, push_name("None"));
        drop(push_name);

        let mut name_table = Vec::new();
        for n in &names {
            write_fstr(&mut name_table, n);
            name_table.extend_from_slice(&0u32.to_le_bytes());
        }
        let mut import_table = Vec::new();
        for &(cp, cn, outer, on) in &imports {
            write_fname(&mut import_table, cp);
            write_fname(&mut import_table, cn);
            import_table.extend_from_slice(&outer.to_le_bytes());
            write_fname(&mut import_table, on);
        }

        // Build uasset header + tables; export entry size = 36 bytes
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&UASSET_TAG.to_le_bytes());
        hdr.extend_from_slice(&(-7i32).to_le_bytes()); // legacy_ver
        hdr.extend_from_slice(&(-7i32).to_le_bytes()); // legacy_ue3
        hdr.extend_from_slice(&522i32.to_le_bytes()); // file_ver_ue4
        hdr.extend_from_slice(&0i32.to_le_bytes()); // file_ver_lic
        hdr.extend_from_slice(&0i32.to_le_bytes()); // n_custom
        hdr.extend_from_slice(&0i32.to_le_bytes()); // total_hdr placeholder
        write_fstr(&mut hdr, "None");
        hdr.extend_from_slice(&0u32.to_le_bytes()); // pkg_flags
        hdr.extend_from_slice(&(names.len() as i32).to_le_bytes());
        let name_off_pos = hdr.len();
        hdr.extend_from_slice(&0i32.to_le_bytes());
        write_fstr(&mut hdr, ""); // localization id
        hdr.extend_from_slice(&0i32.to_le_bytes()); // g_cnt
        hdr.extend_from_slice(&0i32.to_le_bytes()); // g_off
        hdr.extend_from_slice(&1i32.to_le_bytes()); // export_count
        let exp_off_pos = hdr.len();
        hdr.extend_from_slice(&0i32.to_le_bytes());
        hdr.extend_from_slice(&(imports.len() as i32).to_le_bytes());
        let imp_off_pos = hdr.len();
        hdr.extend_from_slice(&0i32.to_le_bytes());
        let dep_off_pos = hdr.len();
        hdr.extend_from_slice(&0i32.to_le_bytes());

        let name_off = hdr.len();
        hdr.extend_from_slice(&name_table);
        let imp_off = hdr.len();
        hdr.extend_from_slice(&import_table);
        let exp_off = hdr.len();
        let dep_off = exp_off + 44;
        let serial_off = dep_off;

        hdr.extend_from_slice(&mic_cls_idx.to_le_bytes());
        hdr.extend_from_slice(&[0u8; 12]);
        write_fname(&mut hdr, mi_name_idx);
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&(uexp.len() as i64).to_le_bytes());
        hdr.extend_from_slice(&(serial_off as i64).to_le_bytes());

        hdr[name_off_pos..name_off_pos + 4].copy_from_slice(&(name_off as i32).to_le_bytes());
        hdr[imp_off_pos..imp_off_pos + 4].copy_from_slice(&(imp_off as i32).to_le_bytes());
        hdr[exp_off_pos..exp_off_pos + 4].copy_from_slice(&(exp_off as i32).to_le_bytes());
        hdr[dep_off_pos..dep_off_pos + 4].copy_from_slice(&(dep_off as i32).to_le_bytes());
        (hdr, uexp)
    }

    #[test]
    fn material_instance_inherits_parent_textures_and_detects_empty_ol() {
        let base = std::env::temp_dir().join(format!("wai_mi_parent_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let write_mi = |vfs: &str, ua: Vec<u8>, ue: Vec<u8>| {
            let p = base.join(vfs.replace('/', std::path::MAIN_SEPARATOR_STR));
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p.with_extension("uasset"), ua).unwrap();
            fs::write(p.with_extension("uexp"), ue).unwrap();
        };
        let touch_tex = |vfs: &str| {
            let p = base.join(vfs.replace('/', std::path::MAIN_SEPARATOR_STR));
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p.with_extension("uasset"), b"tex").unwrap();
        };

        let parent_pkg = "/Game/Aki/Character/Role/Test/Md10011/Model/MI_ParentCloth";
        let tex_pkg = "/Game/Aki/Character/Role/Test/Md10011/Model/T_ParentCloth_D";
        let fur_tex_pkg = "/Game/Aki/Character/Role/CommonTexture/Fur/T_Fur02_M";
        touch_tex("Client/Content/Aki/Character/Role/Test/Md10011/Model/T_ParentCloth_D");
        touch_tex("Client/Content/Aki/Character/Role/CommonTexture/Fur/T_Fur02_M");

        let (p_ua, p_ue) = build_test_mi_asset(
            "MI_ParentCloth",
            None,
            &[("MainTex", "T_ParentCloth_D", tex_pkg)],
            Some("BLEND_Opaque"),
        );
        write_mi("Client/Content/Aki/Character/Role/Test/Md10011/Model/MI_ParentCloth", p_ua, p_ue);

        let (c_ua, c_ue) = build_test_mi_asset(
            "MI_ChildFur",
            Some(("MaterialInstanceConstant", "MI_ParentCloth", parent_pkg)),
            &[("Fur_Tex", "T_Fur02_M", fur_tex_pkg)],
            Some("BLEND_Masked"),
        );
        write_mi("Client/Content/Aki/Character/Role/Test/Md10011/Model/MI_ChildFur", c_ua, c_ue);

        let (e_ua, e_ue) = build_test_mi_asset(
            "MI_Eye_OL",
            Some(("Material", "M_Empty", "/Game/Aki/Render/Shaders/Character/M_Empty")),
            &[],
            None,
        );
        write_mi("Client/Content/Aki/Character/MaterialInstance/Outline/MI_Eye_OL", e_ua, e_ue);

        let mut store = DirectoryAssetStore::new(&base, "").unwrap();
        let (bm, is_empty, tex) = resolve_store_material_textures(
            &mut store,
            "Client/Content/Aki/Character/Role/Test/Md10011/Model",
            &ParsedMaterial {
                name: "MI_ChildFur".into(),
                package: "Client/Content/Aki/Character/Role/Test/Md10011/Model/MI_ChildFur".into(),
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(bm, 1);
        assert!(!is_empty);
        assert_eq!(
            tex.get("diffuse").map(|s| s.as_str()),
            Some("Client/Content/Aki/Character/Role/Test/Md10011/Model/T_ParentCloth_D")
        );

        let (_, ol_empty, ol_tex) = resolve_store_material_textures(
            &mut store,
            "Client/Content/Aki/Character/Role/Test/Md10011/Model",
            &ParsedMaterial {
                name: "MI_Eye_OL".into(),
                package: "Client/Content/Aki/Character/MaterialInstance/Outline/MI_Eye_OL".into(),
            },
            &|_| {},
        )
        .unwrap();
        assert!(ol_empty);
        assert!(!ol_tex.contains_key("diffuse"));

        let _ = fs::remove_dir_all(&base);
    }
}
