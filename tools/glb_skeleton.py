"""讀取 FModel 匯出的 .glb，取出骨架（骨名、父骨、綁定矩陣）與各 primitive 的蒙皮資料。"""
from __future__ import annotations
import json, struct, sys
from pathlib import Path
import numpy as np

CTYPE = {5120: np.int8, 5121: np.uint8, 5122: np.int16, 5123: np.uint16, 5125: np.uint32, 5126: np.float32}
NCOMP = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT4": 16}

class Glb:
    def __init__(self, path: Path):
        data = Path(path).read_bytes()
        magic, version, length = struct.unpack_from("<4sII", data, 0)
        assert magic == b"glTF" and version == 2
        offset = 12
        self.bin = b""
        while offset < length:
            size, kind = struct.unpack_from("<I4s", data, offset)
            chunk = data[offset + 8: offset + 8 + size]
            if kind == b"JSON": self.json = json.loads(chunk)
            elif kind[:3] == b"BIN": self.bin = chunk
            offset += 8 + size

    def accessor(self, index: int) -> np.ndarray:
        acc = self.json["accessors"][index]
        view = self.json["bufferViews"][acc["bufferView"]]
        dtype = np.dtype(CTYPE[acc["componentType"]])
        n = NCOMP[acc["type"]]
        start = view.get("byteOffset", 0) + acc.get("byteOffset", 0)
        stride = view.get("byteStride", 0) or dtype.itemsize * n
        if stride == dtype.itemsize * n:
            arr = np.frombuffer(self.bin, dtype=dtype, count=acc["count"] * n, offset=start)
        else:
            raw = np.frombuffer(self.bin, dtype=np.uint8, count=stride * acc["count"], offset=start).reshape(acc["count"], stride)
            arr = raw[:, : dtype.itemsize * n].copy().view(dtype)
        return arr.reshape(acc["count"], n) if n > 1 else arr

    def skeleton(self, skin_index: int = 0) -> list[dict]:
        nodes = self.json["nodes"]
        skin = self.json["skins"][skin_index]
        joints = skin["joints"]
        parent_of = {child: i for i, node in enumerate(nodes) for child in node.get("children", [])}
        ibm = self.accessor(skin["inverseBindMatrices"]).reshape(-1, 4, 4).transpose(0, 2, 1)  # glTF 為 column-major
        slot = {node: i for i, node in enumerate(joints)}
        bones = []
        for i, node in enumerate(joints):
            bind = np.linalg.inv(ibm[i].astype(np.float64))
            bones.append({"index": i, "name": nodes[node].get("name", f"node{node}"),
                          "parent": slot.get(parent_of.get(node, -1), -1),
                          "bind_world": bind, "inverse_bind": ibm[i].astype(np.float64)})
        return bones

if __name__ == "__main__":
    glb = Glb(Path(sys.argv[1]))
    j = glb.json
    print("asset", j.get("asset"), "meshes", len(j["meshes"]), "skins", len(j.get("skins", [])), "nodes", len(j["nodes"]))
    for m in j["meshes"]:
        print("mesh", m.get("name"), "primitives", len(m["primitives"]))
        for p in m["primitives"]:
            pos = j["accessors"][p["attributes"]["POSITION"]]
            print("   attrs", sorted(p["attributes"]), "verts", pos["count"], "indices", j["accessors"][p["indices"]]["count"], "targets", len(p.get("targets", [])), "material", j["materials"][p["material"]]["name"] if "material" in p else None)
    bones = glb.skeleton()
    print("bones", len(bones))
    for b in bones:
        t = b["bind_world"][:3, 3]
        print(f'{b["index"]:4d} parent={b["parent"]:4d} {b["name"]:45s} pos=({t[0]:8.3f},{t[1]:8.3f},{t[2]:8.3f})')
