"""
動畫庫：匯入 FBX / VMD / 片段 JSON、改名、刪除、套用到遊戲（烘焙成 WWMI 模組並複製到 Mods）。

不碰遊戲行程、不送按鍵；套用後由使用者自己在遊戲內按 F10 重新載入。
"""
from __future__ import annotations
import hashlib, json, shutil, subprocess, sys, tempfile, time, uuid, zipfile
from pathlib import Path
from typing import Callable, Dict, List, Optional, Tuple
import numpy as np

import bgm_player, body_anim, deps, face_morph, fmodel_char, group_bake, pak_reader, paired_interaction, retarget, vmd_motion, wwmi_mod_import

FROZEN = getattr(sys, "frozen", False)
RESOURCE_ROOT = Path(getattr(sys, "_MEIPASS", Path(__file__).resolve().parent.parent))
APP_ROOT = Path(sys.executable).resolve().parent if FROZEN else Path(__file__).resolve().parent.parent

SKELETON_DIR = RESOURCE_ROOT / "skeletons"
CHARACTERS_FILE = SKELETON_DIR / "characters.json"
DEFAULT_CHARACTER = "rover_male"
SHADER_FILE = RESOURCE_ROOT / "mod" / body_anim.MOD_NAME / "Shaders" / "BodyPoseOverride.hlsl"
BLENDER_SCRIPT = RESOURCE_ROOT / "tools" / "blender_extract_motion.py"
CB_HASH = "f02baf77"


def load_characters(extra_dirs: Tuple[Path, ...] = ()) -> List[dict]:
    """讀取內建與使用者新增的角色清單：[{id, name, bone_map, mod_name, ...}]。"""
    seen = {}
    for sdir in (SKELETON_DIR,) + tuple(extra_dirs):
        cfile = sdir / "characters.json"
        if not cfile.is_file():
            continue
        for c in json.loads(cfile.read_text(encoding="utf-8")).get("characters", []):
            if (sdir / c["bone_map"]).is_file():
                seen[c["id"]] = {**c, "_skeleton_dir": str(sdir)}
    return list(seen.values())

Progress = Callable[[str], None]


def find_blender(configured: str = "") -> Optional[Path]:
    candidates = [Path(configured)] if configured else []
    candidates += [c / "blender.exe" for c in candidates if c.is_dir()]
    found = shutil.which("blender")
    if found:
        candidates.append(Path(found))
    for root in (APP_ROOT / "tools", Path(r"C:\Program Files\Blender Foundation"), Path(r"C:\Tools")):
        if root.is_dir():
            candidates += sorted(root.glob("*/blender.exe"), reverse=True)
    return next((c for c in candidates if c.is_file()), None)


class Library:
    def __init__(self, data_dir: Optional[Path] = None):
        self.data_dir = Path(data_dir) if data_dir else APP_ROOT / "userdata"
        self.clip_dir = self.data_dir / "clips"
        self.index_file = self.data_dir / "library.json"
        self.settings_file = self.data_dir / "settings.json"
        self.pairs_file = self.data_dir / "pairs.json"
        self.user_skeleton_dir = self.data_dir / "skeletons"
        self.clip_dir.mkdir(parents=True, exist_ok=True)
        self.characters = load_characters((self.user_skeleton_dir,))
        self._skeletons = {}
        self.settings = {"wwmi_mods_dir": "", "blender_path": "", "game_dir": "",
                         "fmodel_exports_dir": r"C:\Tools\FModel\Output\Exports",
                         "xxmi_root": "", "setup_done": False, "motion_dirs": [],
                         "hair_physics": True, "chest_physics": True, "foot_ik": True, "compact_buffers": True, "spawn_enabled": True,
                         "hide_host": False, "paired_1to1": False, "contact_offset": [0.0, 0.0, 0.0],
                         "bgm_map": {}, "bgm_volume": 75, "bgm_sync_keys": True,
                         "host_native_pose": {}, "host_pose_action": {},
                         "applied": {}, "slots": {}, "partners": {}, "character": DEFAULT_CHARACTER}
        had_slots = False
        if self.settings_file.is_file():
            stored = json.loads(self.settings_file.read_text(encoding="utf-8"))
            had_slots = "slots" in stored
            self.settings.update(stored)
        if not isinstance(self.settings["applied"], dict):                  # 0.1.0 的格式：單一字串
            self.settings["applied"] = {DEFAULT_CHARACTER: self.settings["applied"]} if self.settings["applied"] else {}
        if self.settings["character"] not in {c["id"] for c in self.characters}:
            self.settings["character"] = self.characters[0]["id"]
        self.entries: List[dict] = []
        if self.index_file.is_file():
            self.entries = json.loads(self.index_file.read_text(encoding="utf-8"))["clips"]
        self.entries = [e for e in self.entries if self.clip_path(e["id"]).is_file()]
        for entry in self.entries:
            entry.setdefault("character", DEFAULT_CHARACTER)
        self.pairs: List[dict] = []
        if self.pairs_file.is_file():
            try:
                self.pairs = list(json.loads(self.pairs_file.read_text(encoding="utf-8")).get("pairs", []))
            except Exception:
                self.pairs = []
        if not had_slots:                                                   # 0.3.0 以前：每個角色只有一支已套用的動畫
            self.settings["slots"] = {cid: {"1": clip_id} for cid, clip_id in self.settings["applied"].items()}

    # ---- 角色 -------------------------------------------------------------------------------
    def reload_characters(self) -> None:
        self.characters = load_characters((self.user_skeleton_dir,))
        self._skeletons.clear()

    def hosts(self) -> List[dict]:
        return list(fmodel_char.load_hosts(SKELETON_DIR)["hosts"].values())

    def target_host_of(self, character: dict) -> str:
        return character.get("host") or character["id"]

    def character(self, character_id: str) -> dict:
        return next(c for c in self.characters if c["id"] == character_id)

    def springs_enabled(self) -> bool:
        return bool(self.settings.get("hair_physics", True) or self.settings.get("chest_physics", True))

    def skeleton_of(self, character_id: str) -> body_anim.Skeleton:
        if character_id not in self._skeletons:
            c = self.character(character_id)
            sdir = Path(c.get("_skeleton_dir", SKELETON_DIR))
            self._skeletons[character_id] = body_anim.Skeleton.load(sdir / c["bone_map"])
        skeleton = self._skeletons[character_id]
        exclude = set()
        if not self.settings.get("hair_physics", True):
            exclude.update(("hair", "cloth"))
        if not self.chest_physics_for(character_id):
            exclude.add("chest")
        skeleton.spring_exclude = exclude
        return skeleton

    def chest_physics_for(self, character_id: str) -> bool:
        """是否對此角色套用胸部晃動（對所有角色開放，不再依體型資料夾排除）。"""
        return bool(self.settings.get("chest_physics", True))

    def _writable_skeleton_dir(self) -> Path:
        target_sdir = self.user_skeleton_dir if FROZEN else SKELETON_DIR
        if target_sdir != SKELETON_DIR:
            target_sdir.mkdir(parents=True, exist_ok=True)
            for fn in ("hosts.json", "wuwa_keys.json"):
                if (SKELETON_DIR / fn).is_file() and not (target_sdir / fn).is_file():
                    shutil.copyfile(SKELETON_DIR / fn, target_sdir / fn)
        return target_sdir

    def resolve_game_dir(self) -> Optional[Path]:
        """自動尋找或回傳設定中的《鳴潮》Wuthering Waves Game 目錄。"""
        configured = str(self.settings.get("game_dir", "")).strip().strip('"')
        extra = [Path(configured)] if configured else []
        hint_raw = self.settings.get("wwmi_mods_dir") or self.settings.get("xxmi_root") or ""
        found = deps.find_game(extra=extra, xxmi_hint=Path(hint_raw) if hint_raw else None)
        if found and str(found) != configured:
            self.settings["game_dir"] = str(found)
            self.save()
        return found

    def discover_pak_characters(self, game_dir: Optional[Path] = None) -> List[dict]:
        gdir = Path(game_dir) if game_dir else self.resolve_game_dir()
        if not gdir or not gdir.is_dir():
            raise FileNotFoundError("找不到《鳴潮》遊戲安裝目錄（Wuthering Waves Game）")
        return pak_reader.discover_pak_characters(
            gdir, SKELETON_DIR, existing_chars=self.characters, tools_dir=self.data_dir / "bin"
        )

    def import_pak_characters(self, items: List[dict], game_dir: Optional[Path] = None,
                              progress: Progress = print) -> Tuple[List[dict], List[Tuple[str, str]]]:
        """從《鳴潮》遊戲 .pak + HD.pak 一次直讀多位角色（免 FModel）。"""
        gdir = Path(game_dir) if game_dir else self.resolve_game_dir()
        if not gdir or not gdir.is_dir():
            raise FileNotFoundError("找不到《鳴潮》遊戲安裝目錄（Wuthering Waves Game）")
        target_sdir = self._writable_skeleton_dir()
        done, failed = [], []
        current = self.settings["character"]
        store = pak_reader.KuroPakStore(
            gdir, SKELETON_DIR, tools_dir=self.data_dir / "bin",
            include_hd=True, path_filter="Client/Content/Aki/", progress=progress,
        )
        try:
            for index, item in enumerate(items, 1):
                progress(f"直讀角色 {index}/{len(items)}：{item['name']}…")
                host_id = "rover_male" if item["char_id"] == "yangyang_fmodel" else "yangyang"
                try:
                    done.append(
                        pak_reader.import_character_from_store(
                            store=store,
                            vfs_model_no_ext=item["vfs_path"],
                            char_id=item["char_id"],
                            display_name=item["name"],
                            skeleton_dir=target_sdir,
                            host_id=host_id,
                            progress=progress,
                        )
                    )
                except Exception as error:
                    failed.append((item["name"], str(error) or type(error).__name__))
        finally:
            store.close()
        self.reload_characters()
        self.settings["character"] = done[-1]["character"]["id"] if len(done) == 1 else current
        self.save()
        return done, failed

    def import_wwmi_mod_character(
        self,
        mod_source: Path,
        base_char_id: str,
        display_name: str = "",
        char_id: str = "",
        host_id: str = "yangyang",
        progress: Progress = print,
    ) -> dict:
        """匯入社群下載之外部 WWMI 角色外觀 Mod（資料夾或 .zip），套用 base_char_id 的骨架並註冊進角色庫。"""
        target_sdir = self._writable_skeleton_dir()
        # 若為打包環境且基底角色位於內建 SKELETON_DIR，確保 target_sdir 有 characters.json 與基底骨架可供讀取
        if target_sdir != SKELETON_DIR and not (target_sdir / "characters.json").is_file():
            shutil.copyfile(SKELETON_DIR / "characters.json", target_sdir / "characters.json")
        base_c = self.character(base_char_id)
        base_sdir = Path(base_c.get("_skeleton_dir", SKELETON_DIR))
        if base_sdir != target_sdir:
            for p in base_sdir.glob(f"{Path(base_c['bone_map']).stem}*"):
                if p.is_file() and not (target_sdir / p.name).is_file():
                    shutil.copyfile(p, target_sdir / p.name)
        info = wwmi_mod_import.import_wwmi_mod(
            mod_source=mod_source,
            base_char_id=base_char_id,
            skeleton_dir=target_sdir,
            char_id=char_id,
            display_name=display_name,
            host_id=host_id,
            game_dir=self.resolve_game_dir(),
            progress=progress,
        )
        self.reload_characters()
        self.settings["character"] = info["character"]["id"]
        self.save()
        return info

    def import_fmodel_character(self, glb_path: Path, char_id: str, display_name: str, host_id: str = "yangyang",
                                progress: Progress = print) -> dict:
        target_sdir = self._writable_skeleton_dir()
        info = fmodel_char.import_fmodel_glb(
            glb_path=glb_path, char_id=char_id, display_name=display_name,
            skeleton_dir=target_sdir, host_id=host_id, progress=progress,
        )
        self.reload_characters()
        self.settings["character"] = char_id
        self.save()
        return info

    def set_character_host(self, character_id: str, host_id: str) -> dict:
        c = self.character(character_id)
        sdir = Path(c.get("_skeleton_dir", SKELETON_DIR))
        updated = fmodel_char.switch_character_host(character_id, host_id, sdir)
        self.reload_characters()
        return updated

    def import_fmodel_batch(self, items: List[dict], progress: Progress = print) -> Tuple[List[dict], List[Tuple[str, str]]]:
        """一次轉換多位 FModel 角色（items 來自 fmodel_char.discover_fmodel_exports）。
        單一角色失敗不影響其他人；回傳（成功的結果, [(名稱, 失敗原因)]）。"""
        done, failed = [], []
        current = self.settings["character"]
        for index, item in enumerate(items, 1):
            progress(f"轉換 {index}/{len(items)}：{item['name']}…")
            host_id = "rover_male" if item["char_id"] == "yangyang_fmodel" else "yangyang"
            try:
                done.append(self.import_fmodel_character(Path(item["glb_path"]), item["char_id"], item["name"],
                                                         host_id=host_id, progress=lambda _: None))
            except Exception as error:
                failed.append((item["name"], str(error) or type(error).__name__))
        self.settings["character"] = current            # 批次匯入不改變目前選的角色
        self.save()
        return done, failed

    # ---- 部位分配（自動判斷錯的時候讓使用者改）--------------------------------------------------
    def _bone_map_path(self, character_id: str) -> Path:
        c = self.character(character_id)
        return Path(c.get("_skeleton_dir", SKELETON_DIR)) / c["bone_map"]

    def parts_of(self, character_id: str) -> List[dict]:
        """由 FModel 匯入的角色的各塊模型：[{section, material, kind, auto_kind, vertex_count}]。"""
        data = json.loads(self._bone_map_path(character_id).read_text(encoding="utf-8"))
        return [{"section": s["section"], "material": s.get("material", f"區段 {s['section']}"), "kind": s["kind"],
                 "auto_kind": s.get("auto_kind", s["kind"]), "vertex_count": s.get("vertex_count", 0)}
                for s in data["sections"]] if data.get("custom_mesh") else []

    def set_part_kinds(self, character_id: str, kinds: Dict[int, str]) -> int:
        """改各塊模型的部位種類，回傳改了幾塊。只影響畫在宿主的哪個區段，不影響動作計算，
        所以保留檔案時間讓烘焙快取繼續有效。改完要重新「套用到遊戲」。"""
        valid = {k for k, _ in fmodel_char.PART_KINDS}
        path = self._bone_map_path(character_id)
        stat = path.stat()
        data = json.loads(path.read_text(encoding="utf-8"))
        changed = 0
        for s in data["sections"]:
            kind = kinds.get(s["section"])
            if kind is None or kind == s["kind"]:
                continue
            if kind not in valid:
                raise ValueError(f"不認得的部位種類：{kind}")
            s.setdefault("auto_kind", s["kind"])
            s["kind"] = kind
            changed += 1
        if changed:
            body_anim.write_atomic(path, json.dumps(data, ensure_ascii=False, indent=1).encode("utf-8"))
            import os
            os.utime(path, ns=(stat.st_atime_ns, stat.st_mtime_ns))
            self.reload_characters()
        return changed

    @property
    def skeleton(self) -> body_anim.Skeleton:
        return self.skeleton_of(self.settings["character"])

    def entries_of(self, character_id: str) -> List[dict]:
        return [e for e in self.entries if e["character"] == character_id]

    # ---- 動作槽位（遊戲內 Alt+數字鍵盤 1–9 切換）-----------------------------------------------------
    def slots_of(self, character_id: str) -> Dict[int, str]:
        """{槽位: clip_id}，已刪除的片段會被略過。"""
        raw = self.settings["slots"].get(character_id, {})
        known = {e["id"] for e in self.entries}
        return {int(k): v for k, v in sorted(raw.items(), key=lambda kv: int(kv[0])) if v in known}

    def slot_of(self, clip_id: str) -> int:
        entry = self.get(clip_id)
        return next((k for k, v in self.slots_of(entry["character"]).items() if v == clip_id), 0)

    def set_slot(self, clip_id: str, slot: int) -> None:
        """把片段放進槽位（0 = 取出）。一支片段只佔一個槽位，槽位原本的片段會被換掉。"""
        if not 0 <= slot <= body_anim.MAX_SLOTS:
            raise ValueError(f"槽位必須是 0–{body_anim.MAX_SLOTS}")
        entry = self.get(clip_id)
        slots = {k: v for k, v in self.slots_of(entry["character"]).items() if v != clip_id and k != slot}
        if slot:
            slots[slot] = clip_id
        self.settings["slots"][entry["character"]] = {str(k): v for k, v in sorted(slots.items())}
        self.save()

    # ---- 同框夥伴（在這個角色旁邊多畫出其他角色）---------------------------------------------
    def partner_candidates(self, character_id: str) -> List[dict]:
        """可以當夥伴的角色：由 FModel 匯入、且不是自己。"""
        return [c for c in self.characters if c.get("custom_mesh") and c["id"] != character_id]

    def partners_of(self, character_id: str) -> List[dict]:
        known = {c["id"] for c in self.partner_candidates(character_id)}
        return [p for p in self.settings["partners"].get(character_id, []) if p["character"] in known]

    def set_partners(self, character_id: str, partners: List[dict]) -> None:
        """partners: [{"character", "right", "forward", "up", "yaw", "mode"|"alternate"}]，單位公分與度。"""
        known = {c["id"] for c in self.partner_candidates(character_id)}
        cleaned = []
        for p in partners[:group_bake.MAX_PARTNERS]:
            if p["character"] not in known:
                raise ValueError(f"不能當同框夥伴：{p['character']}")
            mode = group_bake.partner_mode(p)
            default_fwd = 120.0 if mode == "spawn" else 0.0
            default_yaw = 180.0 if mode == "spawn" else 0.0
            cleaned.append({
                "character": p["character"],
                "right": float(p.get("right", 0.0)),
                "forward": float(p.get("forward", default_fwd)),
                "up": float(p.get("up", 0.0)),
                "yaw": float(p.get("yaw", default_yaw)),
                "alternate": (mode == "alternate"),
                "mode": mode,
            })
        self.settings["partners"][character_id] = cleaned
        self.save()

    def update_spawn_config_live(self, character_id: str = "", default_spawn_sel: int = -1) -> List[str]:
        """不重烘任何 .buf，0.01 秒直接更新已部署模組內的 SpawnConfig.ini（站位／開關／預設生成對象）。"""
        problem = self.mods_dir_problem()
        if problem:
            raise RuntimeError(problem)
        character = self.character(character_id or self.settings["character"])
        partners = self.partners_of(character["id"])
        mod_dir = Path(self.settings["wwmi_mods_dir"]) / character["mod_name"]
        if not mod_dir.is_dir() or not (mod_dir / "mod.ini").is_file():
            raise RuntimeError(f"尚未部署「{character['name']}」的模組；首次變更白名單角色清單請按「套用到遊戲」。")
        cfg = group_bake.write_spawn_config(
            mod_dir,
            character["mod_name"],
            partners,
            spawn_enabled=bool(self.settings.get("spawn_enabled", True)),
            default_spawn_sel=default_spawn_sel,
            hide_host=bool(self.settings.get("hide_host", False)),
        )
        return [f"已即時寫入站位設定：{cfg}（0.01 秒免重烘；在遊戲內按 F10 載入新預設站位，或直接用 Ctrl+Alt+方向鍵即時移動）。"]

    def is_applied(self, entry: dict) -> bool:
        return self.settings["applied"].get(entry["character"]) == entry["id"]

    # ---- 儲存 -------------------------------------------------------------------------------
    def clip_path(self, clip_id: str) -> Path:
        return self.clip_dir / f"{clip_id}.json"

    def save(self) -> None:
        body_anim.write_atomic(self.index_file, json.dumps({"version": 1, "clips": self.entries}, ensure_ascii=False, indent=1).encode("utf-8"))
        body_anim.write_atomic(self.settings_file, json.dumps(self.settings, ensure_ascii=False, indent=1).encode("utf-8"))
        body_anim.write_atomic(self.pairs_file, json.dumps({"version": 1, "pairs": self.pairs}, ensure_ascii=False, indent=1).encode("utf-8"))

    def get(self, clip_id: str) -> dict:
        return next(e for e in self.entries if e["id"] == clip_id)

    def _unique_name(self, name: str, skip: str = "", character: str = "") -> str:
        taken = {e["name"] for e in self.entries if e["id"] != skip and e["character"] == character}
        if name not in taken:
            return name
        n = 2
        while f"{name} ({n})" in taken:
            n += 1
        return f"{name} ({n})"

    def _add(self, clip: dict, name: str, source: Path, kind: str, in_place: bool, detail: str, character: str) -> dict:
        clip_id = uuid.uuid4().hex[:10]
        entry = {"id": clip_id, "name": self._unique_name(name, character=character), "character": character,
                 "kind": kind, "source": source.name,
                 "frames": clip["frame_count"], "fps": clip["fps"], "duration": clip["frame_count"] / clip["fps"],
                 "loop": bool(clip.get("loop", True)), "in_place": in_place, "detail": detail,
                 "imported": time.strftime("%Y-%m-%d %H:%M")}
        clip["name"] = entry["name"]
        body_anim.write_atomic(self.clip_path(clip_id), json.dumps(clip, separators=(",", ":")).encode("utf-8"))
        self.entries.append(entry)
        self.save()
        return entry

    # ---- 匯入 -------------------------------------------------------------------------------
    @staticmethod
    def source_signature(names: List[str]) -> str:
        """來源骨架的指紋：同一種骨架（骨名集合相同）共用使用者手動指定過的對應。"""
        return hashlib.sha1("|".join(sorted(str(n) for n in names)).encode("utf-8")).hexdigest()[:12]

    def bone_overrides_for(self, names: List[str]) -> Dict[str, str]:
        return dict(self.settings.get("bone_overrides", {}).get(self.source_signature(names), {}))

    def set_bone_overrides(self, names: List[str], overrides: Dict[str, str]) -> None:
        table = self.settings.setdefault("bone_overrides", {})
        clean = {t: s for t, s in overrides.items() if s}
        if clean:
            table[self.source_signature(names)] = clean
        else:
            table.pop(self.source_signature(names), None)
        self.save()

    def read_motion_source(self, path: Path, progress: Progress = print) -> Tuple[dict, str, str]:
        """把 VMD / FBX 讀成來源骨架動作（與目標角色無關，所以多位角色可以共用一次讀取）。回傳（來源, 種類, 說明）。"""
        path = Path(path)
        suffix = path.suffix.lower()
        if suffix == ".vmd":
            progress("讀取 VMD 並計算腳部 IK…")
            motion = vmd_motion.VmdMotion.load(path)
            return motion.sample(), "VMD", f"有動作的骨頭 {len(motion.tracks)} 根"
        if suffix == ".fbx":
            blender = find_blender(self.settings["blender_path"])
            if blender is None:
                raise RuntimeError("匯入 FBX 需要 Blender 4.2 以上。請在「設定」指定 blender.exe 的位置。")
            progress(f"用 Blender 讀取 FBX（{blender.parent.name}）…")
            with tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp) / "motion.npz"
                flags = subprocess.CREATE_NO_WINDOW if sys.platform == "win32" else 0
                result = subprocess.run([str(blender), "--background", "--factory-startup", "--python", str(BLENDER_SCRIPT),
                                         "--", str(path.resolve()), str(out)],
                                        capture_output=True, text=True, encoding="utf-8", errors="replace", creationflags=flags)
                if result.returncode != 0 or not out.is_file():
                    raise RuntimeError("Blender 讀取失敗：\n" + (result.stdout[-800:] + result.stderr[-800:]))
                with np.load(out, allow_pickle=False) as data:
                    return {k: data[k] for k in data.files}, "FBX", ""
        raise ValueError(f"不支援的檔案類型：{suffix}（可匯入 .vmd、.fbx、.json）")

    # ---- 動作資料夾：讓使用者從清單挑動作，不用自己找檔案 ------------------------------------------
    def motion_dirs(self) -> List[Path]:
        dirs = [APP_ROOT / "motions"] + [Path(d) for d in self.settings.get("motion_dirs", [])]
        return [d for d in dict.fromkeys(dirs) if d.is_dir()]

    def add_motion_dir(self, folder: Path) -> None:
        dirs = [str(Path(d)) for d in self.settings.get("motion_dirs", [])]
        if str(Path(folder)) not in dirs:
            self.settings["motion_dirs"] = dirs + [str(Path(folder))]
            self.save()

    def available_motions(self) -> List[dict]:
        """動作資料夾裡找得到的動作檔：[{path, name, folder, owners: 已經有這支動作的角色 id}]。"""
        owners: Dict[str, set] = {}
        for e in self.entries:
            owners.setdefault(str(e.get("source", "")).lower(), set()).add(e["character"])
        found = {}
        for root in self.motion_dirs():
            for path in sorted(root.rglob("*")):
                if path.suffix.lower() in (".vmd", ".fbx") and path.is_file():
                    found.setdefault(str(path.resolve()).lower(), {
                        "path": path, "name": path.stem, "folder": str(path.parent),
                        "owners": owners.get(path.name.lower(), set())})
        return list(found.values())

    def import_motion_multi(self, path: Path, characters: List[str], in_place: bool = False, loop: bool = True,
                            progress: Progress = print, slot: int = 0,
                            fixed_scale: Optional[float] = None, preserve_origin: bool = False,
                            scale_reference_character: str = "") -> List[dict]:
        """同一個動作檔一次匯入給多位角色：檔案只讀一次，再對每位角色各自重新對應骨架。
        slot > 0 時把每位角色的這支動作都放進同一個槽位（同框或替換時才會同步）。"""
        path = Path(path)
        characters = list(dict.fromkeys(characters)) or [self.settings["character"]]
        if path.suffix.lower() == ".json":
            entries = [self.import_motion(path, in_place, loop, progress, c) for c in characters]
        else:
            source, kind, note = self.read_motion_source(path, progress)
            names = [str(n) for n in source["names"]]
            overrides = self.bone_overrides_for(names)
            eff_scale = fixed_scale
            if eff_scale is None and scale_reference_character:
                eff_scale = retarget.leg_height_scale(source, self.skeleton_of(scale_reference_character), overrides=overrides)
            paired_tag = bool(eff_scale is not None or preserve_origin)
            eff_foot_ik = bool(self.settings.get("foot_ik", True))
            entries = []
            for c in characters:
                same = [e for e in self.entries if e["character"] == c and str(e.get("source", "")).lower() == path.name.lower()
                        and bool(e.get("in_place")) == bool(in_place)
                        and bool(e.get("paired_1to1", False)) == paired_tag]
                if same:                                 # 這位角色已經有這支相同模式的動作：不重複匯入，只照樣放進槽位
                    entries.append(same[-1])
                    continue
                progress(f"重新對應到 {self.character(c)['name']} 的骨架…")
                clip, info = retarget.retarget(
                    source, self.skeleton_of(c), name=path.stem, loop=loop, in_place=in_place,
                    overrides=overrides, fixed_scale=eff_scale, preserve_origin=preserve_origin,
                    foot_ik=eff_foot_ik,
                )
                scale_note = f"1:1鎖定 ×{info['height_scale']:.2f}" if paired_tag else f"尺寸換算 ×{info['height_scale']:.2f}"
                detail = "，".join(x for x in (note, f"對應 {len(info['mapped'])} 根骨頭", scale_note) if x)
                name_stem = f"{path.stem} [1:1]" if paired_tag else path.stem
                entry = self._add(clip, name_stem, path, kind, in_place, detail, c)
                if paired_tag:
                    entry["paired_1to1"] = True
                    self.save()
                entries.append(entry)
        if slot:
            for e in entries:
                self.set_slot(e["id"], slot)
        return entries

    def import_motion(self, path: Path, in_place: bool = False, loop: bool = True, progress: Progress = print,
                      character: str = "", fixed_scale: Optional[float] = None,
                      preserve_origin: bool = False, scale_reference_character: str = "") -> dict:
        path = Path(path)
        character = character or self.settings["character"]
        skeleton = self.skeleton_of(character)
        suffix = path.suffix.lower()
        if suffix in (".vmd", ".fbx"):
            return self.import_motion_multi(
                path, [character], in_place, loop, progress,
                fixed_scale=fixed_scale, preserve_origin=preserve_origin,
                scale_reference_character=scale_reference_character,
            )[0]
        if suffix == ".json":
            progress("讀取片段 JSON…")
            clip = body_anim.load_clip(path, skeleton)
            clean = {k: clip[k] for k in ("format", "version", "fps", "frame_count", "loop", "tracks", "morphs") if k in clip}
            return self._add(clean, clip.get("name") or path.stem, path, "JSON", False, f"{len(clip['tracks'])} 條軌道", character)
        raise ValueError(f"不支援的檔案類型：{suffix}（可匯入 .vmd、.fbx、.json）")

    # ---- 管理 -------------------------------------------------------------------------------
    def rename(self, clip_id: str, name: str) -> str:
        name = name.strip()
        if not name:
            raise ValueError("名稱不能是空的")
        entry = self.get(clip_id)
        entry["name"] = self._unique_name(name, skip=clip_id, character=entry["character"])
        self.save()
        return entry["name"]

    def set_loop(self, clip_id: str, loop: bool) -> None:
        self.get(clip_id)["loop"] = bool(loop)
        self.save()

    def delete(self, clip_id: str) -> None:
        entry = self.get(clip_id)
        if self.slot_of(clip_id):
            self.set_slot(clip_id, 0)
        for old in (self.data_dir / "cache").glob(f"{clip_id}_*.npy"):
            old.unlink(missing_ok=True)
        self.entries = [e for e in self.entries if e["id"] != clip_id]
        self.clip_path(clip_id).unlink(missing_ok=True)
        if self.is_applied(entry):
            del self.settings["applied"][entry["character"]]
        self.save()

    # ---- 裁切 ---------------------------------------------------------------------------------
    MIN_TRIM_SECONDS = 0.2

    def trim_of(self, clip_id: str) -> Tuple[float, float]:
        """（開始秒, 結束秒）；沒裁切時是整支動畫。"""
        entry = self.get(clip_id)
        start, end = entry.get("trim") or (0.0, entry["duration"])
        return float(start), float(end)

    def set_trim(self, clip_id: str, start: float, end: float) -> Tuple[float, float]:
        """只播放動畫的一段。原始片段不變，套用到遊戲時才裁。回傳實際採用的範圍。"""
        entry = self.get(clip_id)
        start = min(max(0.0, float(start)), entry["duration"])
        end = min(max(0.0, float(end)), entry["duration"])
        if end - start < self.MIN_TRIM_SECONDS:
            raise ValueError(f"片段至少要 {self.MIN_TRIM_SECONDS} 秒")
        if start <= 1e-6 and end >= entry["duration"] - 1e-6:
            entry.pop("trim", None)
        else:
            entry["trim"] = [round(start, 3), round(end, 3)]
        self.save()
        return self.trim_of(clip_id)

    def clip_for_bake(self, clip_id: str, skeleton: body_anim.Skeleton) -> dict:
        """讀出片段，套上動畫庫裡的名稱、循環設定與裁切範圍。"""
        entry = self.get(clip_id)
        clip = body_anim.load_clip(self.clip_path(clip_id), skeleton)
        clip["name"], clip["loop"] = entry["name"], entry["loop"]
        if entry.get("trim"):
            start, end = self.trim_of(clip_id)
            first = int(round(start * clip["fps"]))
            last = max(first + 1, min(clip["frame_count"], int(round(end * clip["fps"]))))
            for track in clip["tracks"].values():
                for key in ("rotation", "translation"):
                    if track.get(key) is not None:
                        track[key] = track[key][first:last]
            if isinstance(clip.get("morphs"), dict):
                clip["morphs"] = {ch: vals[first:last] for ch, vals in clip["morphs"].items()}
            clip["frame_count"] = last - first
        # 烘焙結果的快取：片段內容、裁切、循環、頭髮開關、骨架資料或計算程式有變就會換檔名
        sdir = Path(self.character(entry["character"]).get("_skeleton_dir", SKELETON_DIR))
        stamp = [self.clip_path(clip_id).stat().st_mtime_ns, entry.get("trim"), entry["loop"], self.springs_enabled(),
                 body_anim.SIM_VERSION, repr(body_anim.SPRING_PARAMS), sorted(skeleton.spring_exclude)]
        stamp += [f.stat().st_mtime_ns for f in sorted(sdir.glob(entry["character"] + "_bone_map*.json"))]
        key = hashlib.sha1(json.dumps(stamp).encode()).hexdigest()[:12]
        cache_dir = self.data_dir / "cache"
        for old in cache_dir.glob(f"{clip_id}_*.npy"):
            if key not in old.name:
                old.unlink(missing_ok=True)
        clip["_skin_cache"] = str(cache_dir / f"{clip_id}_{key}.npy")
        return clip

    def export_clip(self, clip_id: str, target: Path) -> None:
        clip = json.loads(self.clip_path(clip_id).read_text(encoding="utf-8"))
        entry = self.get(clip_id)
        clip["name"], clip["loop"] = entry["name"], entry["loop"]
        body_anim.write_atomic(Path(target), json.dumps(clip, separators=(",", ":")).encode("utf-8"))

    # ---- 套用到遊戲 -------------------------------------------------------------------------
    def mods_dir_problem(self) -> str:
        raw = self.settings["wwmi_mods_dir"]
        if not raw:
            return "還沒指定 WWMI 的 Mods 資料夾。"
        if not Path(raw).is_dir():
            return f"找不到資料夾：{raw}"
        return ""

    def apply(self, clip_id: str, progress: Progress = print) -> List[str]:
        problem = self.mods_dir_problem()
        if problem:
            raise RuntimeError(problem)
        entry = self.get(clip_id)
        if not self.slot_of(clip_id):                       # 還沒放進槽位的片段：放到槽位 1
            self.set_slot(clip_id, 1)
        return self.apply_character(entry["character"], progress)

    def host_keeps_native_pose(self, character_id: str) -> bool:
        return bool(self.settings.get("host_native_pose", {}).get(character_id, False))

    def set_host_native_pose(self, character_id: str, keep_native: bool) -> None:
        table = dict(self.settings.get("host_native_pose", {}))
        if keep_native:
            table[character_id] = True
            self.set_host_pose_action(character_id, "")
        else:
            table.pop(character_id, None)
        self.settings["host_native_pose"] = table
        self.save()

    def host_pose_action_of(self, character_id: str) -> str:
        action = str(self.settings.get("host_pose_action", {}).get(character_id, ""))
        return action if action in paired_interaction.INTERACTION_PRESETS else ""

    def set_host_pose_action(self, character_id: str, action: str) -> None:
        table = dict(self.settings.get("host_pose_action", {}))
        if action and action in paired_interaction.INTERACTION_PRESETS:
            table[character_id] = action
            nat = dict(self.settings.get("host_native_pose", {}))
            nat.pop(character_id, None)
            self.settings["host_native_pose"] = nat
        else:
            table.pop(character_id, None)
        self.settings["host_pose_action"] = table
        self.save()

    def contact_offset(self) -> Tuple[float, float, float]:
        raw = self.settings.get("contact_offset") or [0.0, 0.0, 0.0]
        if not isinstance(raw, (list, tuple)) or len(raw) < 3:
            return (0.0, 0.0, 0.0)
        return (float(raw[0]), float(raw[1]), float(raw[2]))

    def set_contact_offset(self, right_cm: float, forward_cm: float, up_cm: float) -> None:
        self.settings["contact_offset"] = [round(float(right_cm), 2), round(float(forward_cm), 2), round(float(up_cm), 2)]
        self.save()

    # ---- 舞蹈 BGM 音訊綁定與槽位音樂查詢 -----------------------------------------------------------
    def bgm_for_source(self, source_name_or_path: str) -> Optional[Path]:
        key = bgm_player.normalize_bgm_key(source_name_or_path)
        if not key:
            return None
        table = self.settings.get("bgm_map") or {}
        mapped = table.get(key)
        if mapped == "__none__":
            return None
        if mapped:
            mp = Path(mapped)
            if mp.is_file():
                return mp
        return bgm_player.find_matching_bgm(source_name_or_path, self.motion_dirs())

    def set_bgm_for_source(self, source_name_or_path: str, audio_path: Optional[Path]) -> None:
        key = bgm_player.normalize_bgm_key(source_name_or_path)
        if not key:
            return
        table = dict(self.settings.get("bgm_map") or {})
        if audio_path is None:
            table[key] = "__none__"
        else:
            table[key] = str(Path(audio_path).resolve())
        self.settings["bgm_map"] = table
        self.save()

    def bgm_for_slot(self, host_id: str, slot: int) -> Tuple[Optional[Path], bool]:
        """查詢指定槽位（1..9）對應的舞蹈 BGM 與循環設定。優先檢查面前生成角色，其次檢查主控角色。"""
        host_id = host_id or self.settings["character"]
        candidates_cid = [p["character"] for p in self.partners_of(host_id)] + [host_id]
        for cid in candidates_cid:
            slots = self.slots_of(cid)
            if not slots:
                continue
            target_slot = slot if slot in slots else min(slots)
            entry = self.get(slots[target_slot])
            bgm = self.bgm_for_source(entry.get("source") or entry["name"])
            if bgm is not None:
                return bgm, bool(entry.get("loop", True))
        return None, True

    # ---- 配對舞台預設集與 ZIP 匯出入（對標 EAI pair_zip）-------------------------------------------
    def save_stage_pair(self, name: str, host_id: str = "") -> dict:
        name = name.strip()
        if not name:
            raise ValueError("配對名稱不能是空的")
        host_id = host_id or self.settings["character"]
        partners_snap = []
        for p in self.partners_of(host_id):
            p_slots = {str(k): v for k, v in self.slots_of(p["character"]).items()}
            partners_snap.append({**p, "slots": p_slots})
        pair = {
            "id": uuid.uuid4().hex[:10],
            "name": name,
            "host_id": host_id,
            "host_keep_native": self.host_keeps_native_pose(host_id),
            "host_pose_action": self.host_pose_action_of(host_id),
            "hide_host": bool(self.settings.get("hide_host", False)),
            "spawn_enabled": bool(self.settings.get("spawn_enabled", True)),
            "paired_1to1": bool(self.settings.get("paired_1to1", False)),
            "contact_offset": list(self.contact_offset()),
            "host_slots": {str(k): v for k, v in self.slots_of(host_id).items()},
            "partners": partners_snap,
            "saved": time.strftime("%Y-%m-%d %H:%M"),
        }
        # 同名覆寫更新，否則新增
        existing = next((i for i, item in enumerate(self.pairs) if item.get("name") == name), -1)
        if existing >= 0:
            pair["id"] = self.pairs[existing]["id"]
            self.pairs[existing] = pair
        else:
            self.pairs.append(pair)
        self.save()
        return pair

    def delete_stage_pair(self, pair_id: str) -> None:
        self.pairs = [item for item in self.pairs if item.get("id") != pair_id]
        self.save()

    def apply_saved_pair_to_settings(self, pair_id: str) -> dict:
        pair = next((item for item in self.pairs if item.get("id") == pair_id), None)
        if pair is None:
            raise KeyError(f"找不到配對預設：{pair_id}")
        known_chars = {c["id"] for c in self.characters}
        host_id = pair.get("host_id") or DEFAULT_CHARACTER
        if host_id not in known_chars:
            host_id = DEFAULT_CHARACTER
        self.settings["character"] = host_id
        self.settings["hide_host"] = bool(pair.get("hide_host", False))
        self.settings["spawn_enabled"] = bool(pair.get("spawn_enabled", True))
        self.settings["paired_1to1"] = bool(pair.get("paired_1to1", False))
        off = pair.get("contact_offset") or [0.0, 0.0, 0.0]
        self.set_contact_offset(off[0], off[1], off[2])
        if pair.get("host_pose_action"):
            self.set_host_pose_action(host_id, str(pair["host_pose_action"]))
        else:
            self.set_host_pose_action(host_id, "")
            self.set_host_native_pose(host_id, bool(pair.get("host_keep_native", False)))

        known_clips = {e["id"] for e in self.entries}
        h_slots = {str(int(k)): v for k, v in (pair.get("host_slots") or {}).items() if v in known_clips}
        if h_slots:
            self.settings["slots"][host_id] = h_slots

        valid_partner_ids = {c["id"] for c in self.partner_candidates(host_id)}
        restored_partners = []
        for p in pair.get("partners", []):
            cid = p.get("character")
            if cid not in valid_partner_ids:
                continue
            restored_partners.append({k: p[k] for k in ("character", "right", "forward", "up", "yaw", "mode", "alternate") if k in p})
            p_slots = {str(int(k)): v for k, v in (p.get("slots") or {}).items() if v in known_clips}
            if p_slots:
                self.settings["slots"][cid] = p_slots
        self.set_partners(host_id, restored_partners)
        self.save()
        return pair

    MAX_PAIR_ZIP_MEMBER_BYTES = 128 * 1024 * 1024

    def export_pairs_zip(self, zip_path: Path, pair_ids: Optional[List[str]] = None) -> int:
        selected = [p for p in self.pairs if (pair_ids is None or p["id"] in set(pair_ids))]
        if not selected:
            raise ValueError("目前沒有可匯出的雙人配對舞台設定")
        referenced_ids = set()
        for p in selected:
            referenced_ids.update((p.get("host_slots") or {}).values())
            for actor in p.get("partners", []):
                referenced_ids.update((actor.get("slots") or {}).values())
        entry_by_id = {e["id"]: e for e in self.entries}
        clip_entries = [entry_by_id[cid] for cid in sorted(referenced_ids) if cid in entry_by_id and self.clip_path(cid).is_file()]

        manifest = {
            "format": "wwai-paired-stage",
            "version": 1,
            "exported": time.strftime("%Y-%m-%d %H:%M"),
            "pairs": selected,
            "clips": clip_entries,
        }
        zip_path = Path(zip_path)
        zip_path.parent.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("manifest.json", json.dumps(manifest, ensure_ascii=False, indent=1))
            for entry in clip_entries:
                cid = entry["id"]
                zf.write(self.clip_path(cid), arcname=f"clips/{cid}.json")
        return len(selected)

    def import_pairs_zip(self, zip_path: Path) -> Tuple[int, int]:
        """從 ZIP 匯入配對舞台與內含的動畫片段（防範路徑穿越與超量解壓）。回傳 (匯入配對數, 匯入新片段數)。"""
        zip_path = Path(zip_path)
        with zipfile.ZipFile(zip_path, "r") as zf:
            for info in zf.infolist():
                norm_parts = Path(info.filename).parts
                if Path(info.filename).is_absolute() or ".." in norm_parts or "\\" in info.filename:
                    raise ValueError(f"拒絕不安全的壓縮檔路徑：{info.filename}")
                if info.file_size > self.MAX_PAIR_ZIP_MEMBER_BYTES:
                    raise ValueError(f"壓縮檔成員過大：{info.filename}")
            if "manifest.json" not in zf.namelist():
                raise ValueError("這不是有效的雙人配對舞台壓縮包（缺少 manifest.json）")
            manifest = json.loads(zf.read("manifest.json").decode("utf-8"))
            if manifest.get("format") != "wwai-paired-stage":
                raise ValueError("不認得的配對壓縮包格式")

            known_chars = {c["id"] for c in self.characters}
            existing_clip_ids = {e["id"] for e in self.entries}
            imported_clips = 0
            for entry in manifest.get("clips", []):
                cid = str(entry.get("id", "")).strip()
                if not cid or not cid.isalnum() or cid in existing_clip_ids:
                    continue
                arc = f"clips/{cid}.json"
                if arc not in zf.namelist():
                    continue
                char_id = entry.get("character", DEFAULT_CHARACTER)
                if char_id not in known_chars:
                    continue
                raw_clip = json.loads(zf.read(arc).decode("utf-8"))
                body_anim.validate_clip(raw_clip, self.skeleton_of(char_id))
                body_anim.write_atomic(self.clip_path(cid), json.dumps(raw_clip, separators=(",", ":")).encode("utf-8"))
                self.entries.append(dict(entry))
                existing_clip_ids.add(cid)
                imported_clips += 1

            imported_pairs = 0
            for pair in manifest.get("pairs", []):
                if not isinstance(pair, dict) or not pair.get("name"):
                    continue
                new_pair = dict(pair)
                new_pair.setdefault("id", uuid.uuid4().hex[:10])
                existing_idx = next((i for i, p in enumerate(self.pairs) if p.get("id") == new_pair["id"] or p.get("name") == new_pair["name"]), -1)
                if existing_idx >= 0:
                    new_pair["id"] = self.pairs[existing_idx]["id"]
                    self.pairs[existing_idx] = new_pair
                else:
                    self.pairs.append(new_pair)
                imported_pairs += 1

        self.save()
        return imported_pairs, imported_clips

    def motion_choices_for(self, character_id: str) -> List[dict]:
        """取得某位角色在選單中可選的所有動作：
        包含該角色已匯入的動畫片段（kind='clip'），以及動作資料夾中尚未轉給該角色、可於套用時自動轉換的原始檔（kind='file'）。"""
        own_entries = self.entries_of(character_id)
        own_sources = {str(e.get("source", "")).lower() for e in own_entries}
        choices = [
            {
                "token": f"clip:{e['id']}",
                "kind": "clip",
                "clip_id": e["id"],
                "name": e["name"],
                "label": f"{e['name']}　({int(e['duration'] // 60)}:{e['duration'] % 60:04.1f} · {e['kind']})",
                "source": e.get("source", ""),
                "in_place": bool(e.get("in_place", False)),
                "loop": bool(e.get("loop", True)),
            }
            for e in own_entries
        ]
        seen_files = set()
        for m in self.available_motions():
            p = Path(m["path"])
            fname = p.name.lower()
            if fname in own_sources or fname in seen_files:
                continue
            seen_files.add(fname)
            choices.append({
                "token": f"file:{p}",
                "kind": "file",
                "path": str(p),
                "name": m["name"],
                "label": f"⚡ {m['name']}　[{p.suffix[1:].upper()} · 自動轉換骨架]",
                "source": p.name,
                "in_place": True,
                "loop": True,
            })
        # 內建測試／打招呼 JSON 片段（若尚未匯入也可直接選）
        anim_dir = APP_ROOT / "animations"
        if anim_dir.is_dir():
            for p in sorted(anim_dir.glob("*.json")):
                fname = p.name.lower()
                if fname in own_sources or fname in seen_files:
                    continue
                seen_files.add(fname)
                choices.append({
                    "token": f"file:{p}",
                    "kind": "file",
                    "path": str(p),
                    "name": p.stem,
                    "label": f"⚡ {p.stem}　[內建 JSON · 自動載入]",
                    "source": p.name,
                    "in_place": True,
                    "loop": True,
                })
        if "__builtin_idle__" not in own_sources:
            choices.insert(0, {
                "token": "builtin:idle",
                "kind": "builtin",
                "name": "自然呼吸待機",
                "label": "🌸 自然呼吸待機　[內建放鬆站姿 · 免動作檔適合雙人互動]",
                "source": "__builtin_idle__",
                "in_place": True,
                "loop": True,
            })
        return choices

    def ensure_builtin_idle(self, character_id: str) -> str:
        existing = next(
            (e["id"] for e in self.entries_of(character_id) if e.get("source") == "__builtin_idle__"),
            "",
        )
        if existing:
            return existing
        clip = paired_interaction.generate_natural_idle_clip(self.skeleton_of(character_id))
        entry = self._add(clip, "自然呼吸待機", Path("__builtin_idle__"), "內建", True, "內建放鬆呼吸站姿", character_id)
        return entry["id"]

    def resolve_motion_token(self, character_id: str, token: str, in_place: bool = True, loop: bool = True,
                             progress: Progress = print, paired_1to1: bool = False,
                             scale_reference_character: str = "") -> str:
        """將選單的動作 token（'clip:<id>'、'file:<path>'、'pose:<action>'）解析為該角色的 clip_id；
        若為原始動作檔則自動重定向匯入；若為內建互動姿勢或 native 則回傳空字串交由 apply_character 處理。"""
        if not token or token == "native" or paired_interaction.is_pose_token(token):
            return ""
        if token == "builtin:idle":
            return self.ensure_builtin_idle(character_id)
        if token.startswith("clip:"):
            cid = token[5:]
            entry = self.get(cid)
            if entry["character"] == character_id:
                return cid
        if token.startswith("file:"):
            path = Path(token[5:])
            if not path.is_file():
                raise FileNotFoundError(f"找不到動作檔：{path}")
            eff_in_place = False if paired_1to1 else in_place
            ref_char = (scale_reference_character or self.settings["character"]) if paired_1to1 else ""
            entry = self.import_motion(
                path, in_place=eff_in_place, loop=loop, progress=progress, character=character_id,
                preserve_origin=paired_1to1, scale_reference_character=ref_char,
            )
            self.set_loop(entry["id"], loop)
            return entry["id"]
        raise ValueError(f"不認得的動作選項：{token}")

    def prewarm(self, character_ids: List[str], progress: Progress = print) -> None:
        """還沒算過的長動畫有兩支以上時，各用一個 CPU 核心同時算好放進快取，烘焙時就不用一支一支等。"""
        pending, frames = [], 0
        for cid in character_ids:
            skeleton = self.skeleton_of(cid)
            for clip_id in self.slots_of(cid).values():
                clip = self.clip_for_bake(clip_id, skeleton)
                if not Path(clip["_skin_cache"]).is_file():
                    pending.append((cid, clip_id))
                    frames += clip["frame_count"]
        if len(pending) >= 2 and frames >= 1500 and self.springs_enabled():
            import bake_worker
            bake_worker.prewarm(self.data_dir, pending, progress)

    def apply_character(self, character_id: str, progress: Progress = print) -> List[str]:
        """把這個角色所有槽位的動畫烘焙成一個模組並部署。"""
        problem = self.mods_dir_problem()
        if problem:
            raise RuntimeError(problem)
        character = self.character(character_id)
        partners = self.partners_of(character_id)
        for p in partners:
            if not self.slots_of(p["character"]):
                avail = self.entries_of(p["character"])
                if avail:
                    self.set_slot(avail[0]["id"], 1)
                else:
                    self.set_slot(self.ensure_builtin_idle(p["character"]), 1)
        pose_action = self.host_pose_action_of(character_id) if (not character.get("custom_mesh") and bool(partners)) else ""
        keep_native = (not pose_action) and self.host_keeps_native_pose(character_id) and not character.get("custom_mesh") and bool(partners)
        slots = self.slots_of(character_id)
        if not slots and not keep_native and not pose_action:
            raise RuntimeError("這個角色還沒有任何動畫放進槽位。")
        prewarm_ids = ([] if (keep_native or pose_action) else [character_id]) + [p["character"] for p in partners]
        self.prewarm(prewarm_ids, progress)
        progress("載入動畫…")
        skeleton = self.skeleton_of(character["id"])
        game_dir = self.resolve_game_dir()
        if skeleton.custom_mesh:
            face_morph.ensure_character_morph_buffers(
                character["id"], skeleton.mesh_dir, SKELETON_DIR, game_dir=game_dir, tools_dir=self.data_dir / "bin"
            )
        stage = self.data_dir / "stage" / character["mod_name"]
        clips = {}
        if pose_action:
            p0 = partners[0]
            p0_sk = self.skeleton_of(p0["character"])
            p0_slots = self.slots_of(p0["character"])
            offset_xyz = self.contact_offset()
            label_pose = paired_interaction.INTERACTION_PRESETS[pose_action][0]
            progress(f"即時解算主控雙臂 IK 互動姿勢（{label_pose}）…")
            for s, p_cid in sorted(p0_slots.items()):
                p_clip = self.clip_for_bake(p_cid, p0_sk)
                clips[s] = paired_interaction.generate_host_interaction_clip(
                    host_sk=skeleton,
                    partner_sk=p0_sk,
                    partner_clip=p_clip,
                    action=pose_action,
                    placement=p0,
                    contact_offset_cm=offset_xyz,
                )
            clip_id = f"pose:{pose_action}"
        elif keep_native:
            # 主控保持遊戲原動作：依夥伴用到的槽位建立 1 幀輕量佔位緩衝區（0.01 秒完成、不覆寫主控動作）
            partner_slots = sorted({s for p in partners for s in self.slots_of(p["character"]).keys()}) or [1]
            placeholder = {
                "format": body_anim.FORMAT_NAME,
                "version": 1,
                "name": "主控保持遊戲原動作",
                "fps": 30.0,
                "loop": True,
                "frame_count": 1,
                "tracks": {},
            }
            for s in partner_slots:
                clips[s] = dict(placeholder)
            clip_id = next(iter(slots.values()), "native")
        else:
            for slot, cid in slots.items():
                clips[slot] = self.clip_for_bake(cid, skeleton)
            clip_id = slots[min(slots)]
        spring = self.springs_enabled()
        compact = bool(self.settings.get("compact_buffers", True))
        spawn_en = bool(self.settings.get("spawn_enabled", True))
        hide_host_en = bool(self.settings.get("hide_host", False))
        progress(f"計算 {len(clips)} 個槽位的骨架矩陣" + ("與物理擺動（每支長動畫約需一分鐘）…" if (spring and not keep_native) else "…"))
        (stage / "Shaders").mkdir(parents=True, exist_ok=True)
        shutil.copyfile(SHADER_FILE, stage / "Shaders" / SHADER_FILE.name)
        summary = body_anim.bake_slots_to_mod(skeleton, clips, stage, character.get("cb_hash", CB_HASH),
                                              spring=(spring and not keep_native),
                                              mod_name=character["mod_name"], progress=progress, compact=compact,
                                              host_anim_enabled=(not keep_native))
        group = None
        partners = self.partners_of(character_id)
        if partners:
            host = fmodel_char.load_hosts(SKELETON_DIR)["hosts"][self.target_host_of(character)]
            actors = []
            for p in partners:
                p_skeleton = self.skeleton_of(p["character"])
                if p_skeleton.custom_mesh:
                    face_morph.ensure_character_morph_buffers(
                        p["character"], p_skeleton.mesh_dir, SKELETON_DIR, game_dir=game_dir, tools_dir=self.data_dir / "bin"
                    )
                p_clips = {}
                for slot, cid in self.slots_of(p["character"]).items():
                    pc = self.clip_for_bake(cid, p_skeleton)
                    if pose_action:
                        pc["_gentle_smile"] = 0.22
                        pc["_gaze_yaw"] = paired_interaction.compute_partner_gaze_yaw(skeleton, p_skeleton, pc, p)
                    p_clips[slot] = pc
                actors.append({
                    "skeleton": p_skeleton,
                    "name": self.character(p["character"])["name"],
                    "clips": p_clips,
                    "right": p["right"],
                    "forward": p["forward"],
                    "up": p.get("up", 0.0),
                    "yaw": p["yaw"],
                    "alternate": p.get("alternate", False),
                    "mode": group_bake.partner_mode(p),
                })
            group = group_bake.add_partners(stage, host, sorted(clips), actors, spring=spring, progress=progress,
                                            compact=compact, mod_name=character["mod_name"], spawn_enabled=spawn_en,
                                            hide_host=hide_host_en)
            summary["extra_bytes"] += group["bytes"]
        progress("複製到 Mods 資料夾…")
        notes = body_anim.deploy(stage, Path(self.settings["wwmi_mods_dir"]), mod_name=character["mod_name"])
        target_host = self.target_host_of(character)
        for other_cid in list(self.settings["applied"].keys()):
            if other_cid != character["id"]:
                other_char = next((c for c in self.characters if c["id"] == other_cid), None)
                if other_char and self.target_host_of(other_char) == target_host:
                    self.settings["applied"].pop(other_cid, None)
        self.settings["applied"][character["id"]] = clip_id
        self.save()
        size = sum(s["bytes"] for s in summary["sections"]) + sum(p["bytes"] for p in summary["props"]) + summary["extra_bytes"]
        listing = "、".join(f"{k}＝{v}" for k, v in summary["slots"].items())
        if group:
            spawned = [g["name"] for g in group["partners"] if g.get("mode") == "spawn"]
            side = [g["name"] for g in group["partners"] if g.get("mode") == "companion"]
            swap = [g["name"] for g in group["partners"] if g["alternate"]]
            if spawned:
                notes.append("EAI 生成角色（Alt+Insert 開關、Alt+Home/End 或 Alt+←/→ 切換、Ctrl+Alt+方向鍵走位）：" + "、".join(spawned))
            if side:
                notes.append("同框夥伴：" + "、".join(side))
            if swap:
                notes.append("替換角色（遊戲內 Alt+→ / Alt+← 輪流顯示）：" + "、".join(swap))
        return notes + [f"{character['name']}：{len(summary['slots'])} 個槽位（{listing}），緩衝區共 {size / 1048576:.1f} MB。",
                        "請在遊戲內按 F10 重新載入模組；Alt+數字鍵盤（或 Alt+PgDn/PgUp）切換槽位，Alt+↑/↓ 調速。"]

    def remove_from_game(self, character_id: str = "") -> List[str]:
        problem = self.mods_dir_problem()
        if problem:
            raise RuntimeError(problem)
        character = self.character(character_id or self.settings["character"])
        target = Path(self.settings["wwmi_mods_dir"]) / character["mod_name"]
        if not target.is_dir():
            return ["Mods 資料夾裡沒有這個模組。"]
        if not (target / "mod.ini").is_file() or not (target / "Shaders" / SHADER_FILE.name).is_file():
            raise RuntimeError(f"{target} 看起來不是本工具產生的模組，未刪除。")
        shutil.rmtree(target)
        self.settings["applied"].pop(character["id"], None)
        self.save()
        return [f"已移除 {target}", "請在遊戲內按 F10 重新載入。"]
