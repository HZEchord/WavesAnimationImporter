"""
在 Blender 內執行：產生 Mixamo 命名、T 字站姿的合成測試動作並匯出 FBX。
  blender --background --factory-startup --python tools/blender_make_test_fbx.py -- <out.fbx>
動作（60 幀 @30fps）：左手由側平舉轉為向前平舉、右手肘彎 90 度、左腿抬膝、骨盆上下起伏並前移。
角色面向 Blender 的 -Y，左側為 +X。
"""
import math, sys
import bpy
from mathutils import Matrix, Vector

P = "mixamorig:"
# 名稱: (父, 頭, 尾)
B = {"Hips": (None, (0, 0, 1.0), (0, 0, 1.1)), "Spine": ("Hips", (0, 0, 1.1), (0, 0, 1.22)),
     "Spine1": ("Spine", (0, 0, 1.22), (0, 0, 1.34)), "Spine2": ("Spine1", (0, 0, 1.34), (0, 0, 1.48)),
     "Neck": ("Spine2", (0, 0, 1.48), (0, 0, 1.58)), "Head": ("Neck", (0, 0, 1.58), (0, 0, 1.78))}
for side, sx in (("Left", 1), ("Right", -1)):
    B[side + "Shoulder"] = ("Spine2", (0.03 * sx, 0, 1.45), (0.16 * sx, 0, 1.45))
    B[side + "Arm"] = (side + "Shoulder", (0.16 * sx, 0, 1.45), (0.44 * sx, 0, 1.45))
    B[side + "ForeArm"] = (side + "Arm", (0.44 * sx, 0, 1.45), (0.70 * sx, 0, 1.45))
    B[side + "Hand"] = (side + "ForeArm", (0.70 * sx, 0, 1.45), (0.78 * sx, 0, 1.45))
    for k, (finger, y) in enumerate((("Thumb", -0.03), ("Index", -0.02), ("Middle", 0.0), ("Ring", 0.015), ("Pinky", 0.03))):
        parent = side + "Hand"
        for j in range(3):
            x0, x1 = 0.78 + 0.03 * j, 0.81 + 0.03 * j
            B[f"{side}Hand{finger}{j + 1}"] = (parent, (x0 * sx, y, 1.45), (x1 * sx, y, 1.45))
            parent = f"{side}Hand{finger}{j + 1}"
    B[side + "UpLeg"] = ("Hips", (0.1 * sx, 0, 0.98), (0.1 * sx, 0, 0.52))
    B[side + "Leg"] = (side + "UpLeg", (0.1 * sx, 0, 0.52), (0.1 * sx, 0, 0.08))
    B[side + "Foot"] = (side + "Leg", (0.1 * sx, 0, 0.08), (0.1 * sx, -0.14, 0.01))
    B[side + "ToeBase"] = (side + "Foot", (0.1 * sx, -0.14, 0.01), (0.1 * sx, -0.22, 0.01))


def main():
    out = sys.argv[sys.argv.index("--") + 1]
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.fps = 30
    arm = bpy.data.armatures.new("Armature")
    rig = bpy.data.objects.new("Armature", arm)
    scene.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    bpy.ops.object.mode_set(mode="EDIT")
    for name, (parent, head, tail) in B.items():
        e = arm.edit_bones.new(P + name)
        e.head, e.tail = head, tail
        if parent:
            e.parent = arm.edit_bones[P + parent]
    bpy.ops.object.mode_set(mode="POSE")
    X, Y, Z = Vector((1, 0, 0)), Vector((0, 1, 0)), Vector((0, 0, 1))
    order = list(B)
    rest = {n: rig.data.bones[P + n].matrix_local.copy() for n in order}

    def pose(frame, deltas, hips_offset):
        """deltas: {骨名: 世界空間旋轉（疊在祖先已造成的旋轉之上）}"""
        scene.frame_set(frame)
        acc = {}
        for name in order:
            parent = B[name][0]
            parent_rot = acc.get(parent, Matrix.Identity(3))
            rot = parent_rot @ deltas.get(name, Matrix.Identity(3))
            acc[name] = rot
            pb = rig.pose.bones[P + name]
            pb.rotation_mode = "QUATERNION"
            m = (rot @ rest[name].to_3x3()).to_4x4()
            if parent:
                bpy.context.view_layer.update()
                head_parent = rig.pose.bones[P + parent].matrix @ (rest[parent].inverted() @ rest[name].translation.to_4d())
                m.translation = head_parent.to_3d()
            else:
                m.translation = rest[name].translation + hips_offset
            pb.matrix = m
            bpy.context.view_layer.update()
            pb.keyframe_insert("rotation_quaternion", frame=frame)
            if not parent:
                pb.keyframe_insert("location", frame=frame)

    for frame in range(1, 61):
        u = (frame - 1) / 59.0
        w = 0.5 - 0.5 * math.cos(2 * math.pi * u)
        deltas = {
            "LeftArm": Matrix.Rotation(math.radians(90 * w), 3, Z).inverted(),     # 左手由 +X 轉向 -Y（前方）
            "RightForeArm": Matrix.Rotation(math.radians(90 * w), 3, Y),          # 右前臂朝上彎
            "LeftUpLeg": Matrix.Rotation(math.radians(-70 * w), 3, X),            # 左大腿往前抬（角色面向 -Y）
            "LeftLeg": Matrix.Rotation(math.radians(80 * w), 3, X),               # 小腿往後折
            "Spine1": Matrix.Rotation(math.radians(20 * w), 3, Z),
        }
        pose(frame, deltas, Vector((0, -0.3 * u, -0.1 * w)))
    scene.frame_start, scene.frame_end = 1, 60
    bpy.ops.object.mode_set(mode="OBJECT")
    bpy.ops.export_scene.fbx(filepath=out, object_types={"ARMATURE"}, add_leaf_bones=False, bake_anim=True,
                             bake_anim_use_nla_strips=False, bake_anim_use_all_actions=False, bake_anim_simplify_factor=0.0)
    print("WROTE", out)


main()
