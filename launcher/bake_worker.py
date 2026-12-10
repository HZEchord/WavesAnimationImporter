"""平行預先計算動畫的蒙皮矩陣（含頭髮衣襬模擬），結果寫進動畫庫的快取。

頭髮模擬是逐格往下算的，單支動畫無法拆開平行，但不同動畫之間互不相干，
所以每支動畫各用一個 CPU 核心同時算。之後烘焙時直接讀快取。

也可以單獨執行： py -3.13 launcher/bake_worker.py [--data 資料目錄] 角色id [角色id …]
"""
from __future__ import annotations

import os
import sys
import time
from concurrent.futures import ProcessPoolExecutor, as_completed
from pathlib import Path
from typing import Callable, List, Optional, Tuple

sys.path.insert(0, str(Path(__file__).resolve().parent))


def compute(job: Tuple[str, str, str]) -> Tuple[str, str, float, bool]:
    """在子行程裡執行：算出一支動畫的蒙皮矩陣並存成快取。回傳（角色, 片段, 秒數, 是否原本就有快取）。"""
    data_dir, character_id, clip_id = job
    import library
    lib = library.Library(Path(data_dir))                  # 只讀設定，不存檔
    skeleton = lib.skeleton_of(character_id)
    clip = lib.clip_for_bake(clip_id, skeleton)
    cached = Path(clip["_skin_cache"]).is_file()
    started = time.time()
    if not cached:
        skeleton.skin_matrices(clip, spring=bool(lib.settings["hair_physics"]))
    return character_id, clip["name"], time.time() - started, cached


def prewarm(data_dir: Path, jobs: List[Tuple[str, str]], progress: Optional[Callable[[str], None]] = None,
            workers: int = 0) -> None:
    """jobs: [(角色id, 片段id)]。全部算完才返回；任何一支失敗會丟出例外。"""
    jobs = list(dict.fromkeys(jobs))
    if not jobs:
        return
    workers = workers or max(1, min(len(jobs), (os.cpu_count() or 4) - 2))
    if progress:
        progress(f"同時計算 {len(jobs)} 支動畫（使用 {workers} 個 CPU 核心）…")
    payload = [(str(data_dir), c, clip) for c, clip in jobs]
    if workers == 1:
        results = map(compute, payload)
        for character_id, name, seconds, cached in results:
            if progress and not cached:
                progress(f"　完成 {character_id}／{name}（{seconds:.0f} 秒）")
        return
    with ProcessPoolExecutor(max_workers=workers) as pool:
        done = 0
        for future in as_completed([pool.submit(compute, p) for p in payload]):
            character_id, name, seconds, cached = future.result()
            done += 1
            if progress:
                progress(f"　{done}/{len(jobs)} {character_id}／{name}" + ("（已有快取）" if cached else f"（{seconds:.0f} 秒）"))


if __name__ == "__main__":
    import argparse
    import library
    parser = argparse.ArgumentParser()
    parser.add_argument("--data", default="")
    parser.add_argument("characters", nargs="+")
    args = parser.parse_args()
    lib = library.Library(Path(args.data) if args.data else None)
    todo = [(c, clip_id) for c in args.characters for clip_id in lib.slots_of(c).values()]
    started = time.time()
    prewarm(lib.data_dir, todo, progress=lambda s: print(f"[{time.time() - started:5.0f}s] {s}", flush=True))
