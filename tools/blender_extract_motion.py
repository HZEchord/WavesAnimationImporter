"""
在 Blender 內執行：匯入 FBX，把骨架的靜止姿勢與逐幀世界矩陣存成 .npz。
  blender --background --factory-startup --python tools/blender_extract_motion.py -- <in.fbx> <out.npz>
輸出：names, parents, rest (N,4,4), frames (F,N,4,4), fps。座標為 Blender 世界空間（Z 向上）。
"""
import sys
import bpy
import numpy as np

MAX_FRAMES = 18000


def main():
    args = sys.argv[sys.argv.index("--") + 1:]
    source, output = args[0], args[1]
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=source, automatic_bone_orientation=False)
    rigs = [o for o in bpy.data.objects if o.type == "ARMATURE"]
    if not rigs:
        raise SystemExit("FBX 內沒有骨架")
    rig = max(rigs, key=lambda o: len(o.data.bones))
    action = rig.animation_data.action if rig.animation_data else None
    if action is None:
        raise SystemExit("FBX 內沒有動畫")
    scene = bpy.context.scene
    fps = scene.render.fps / scene.render.fps_base
    first, last = (int(round(v)) for v in action.frame_range)
    if last - first + 1 > MAX_FRAMES:
        raise SystemExit(f"動畫過長：{last - first + 1} 幀")
    bones = list(rig.data.bones)
    names = [b.name for b in bones]
    index = {n: i for i, n in enumerate(names)}
    parents = [index[b.parent.name] if b.parent else -1 for b in bones]
    world = np.array(rig.matrix_world)
    rest = np.array([world @ np.array(b.matrix_local) for b in bones])
    frames = np.empty((last - first + 1, len(bones), 4, 4))
    for f in range(first, last + 1):
        scene.frame_set(f)
        world = np.array(rig.matrix_world)
        for i, name in enumerate(names):
            frames[f - first, i] = world @ np.array(rig.pose.bones[name].matrix)
    np.savez_compressed(output, names=np.array(names), parents=np.array(parents), rest=rest, frames=frames, fps=fps)
    print(f"EXTRACTED {len(names)} bones, {len(frames)} frames @ {fps:g} fps from action '{action.name}'")


main()
