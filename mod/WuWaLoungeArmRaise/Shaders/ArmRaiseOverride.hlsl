// =============================================================================
// ArmRaiseOverride.hlsl - 鳴潮休息室手臂骨骼局部覆寫 Compute Shader (cs_5_0)
// 100% 對齊 WWMI v1.2.2 (SkeletonMerger.hlsl) 原生緩衝區架構：
//   - 輸入原骨架：cbuffer OrigBoneCB : register(b8) (由 cs-cb8 = ref vs-cb4 / vs-cb3 綁定，相容 DX11.1 Ring-Buffer CB)
//   - 輸出新骨架：RWBuffer<float4> GameBoneBuffer : register(u0) (MiscFlags=0，可直接 copy 綁回 vs-cb4 / vs-cb3)
//   - 跨子網格手掌變換暫存：RWBuffer<float4> SavedHandDeltaRW : register(u1) (供手背聲痕等子網格同步跟隨)
// =============================================================================

Texture1D<float4> IniParams : register(t120);

#define GlobalBlendWeight   IniParams[0].x
#define OverrideCount       ((uint)(IniParams[0].y + 0.5f))
#define BoneStrideFloat4    ((uint)(IniParams[0].z + 0.5f))
#define BoneOffsetFloat4    ((uint)(IniParams[0].w + 0.5f))
#define TransposeLayout     ((uint)(IniParams[1].x + 0.5f))

cbuffer OrigBoneCB : register(b8)
{
    float4 OrigBones[1024];
}

struct PoseOverrideEntry
{
    float4 row0;        // 16B: 3x3 旋轉列0 + tx (或 P_bind.x)
    float4 row1;        // 16B: 3x3 旋轉列1 + ty (或 P_bind.y)
    float4 row2;        // 16B: 3x3 旋轉列2 + tz (或 P_bind.z)
    uint   bone_index;  // 4B:  目標骨骼索引
    float  weight;      // 4B:  單骨骼混合權重 [0..1]
    uint   mode_flags;  // 4B:  0=AffineDelta, 1=DirectReplace, 2=LiveChainPivot, 3=CopyParentDelta, 4=UseSavedHandDelta
    uint   parent_slot; // 4B:  父節點在 PoseOverrides 中的索引 (0xFFFFFFFF = 鏈條起點)
};

StructuredBuffer<PoseOverrideEntry> PoseOverrides : register(t100);
RWBuffer<float4> GameBoneBuffer : register(u0);
RWBuffer<float4> SavedHandDeltaRW : register(u1);

#define MAX_CHAIN_ENTRIES 64

// -----------------------------------------------------------------------------
// 連續動畫：PoseOverrides 內含 AnimFrameCount 幀，每幀 OverrideCount 筆，逐幀連續排列。
// AnimFramePos 為浮點幀位置（mod.ini 以 time 計算），相鄰兩幀內插後再正交化。
// AnimFrameCount <= 1 時行為與靜態姿勢完全相同。
// -----------------------------------------------------------------------------
#define AnimFramePos        IniParams[1].y
#define AnimFrameCount      ((uint)(max(IniParams[1].z, 0.0f) + 0.5f))
#define AnimLoop            (IniParams[1].w > 0.5f)

void OrthonormalizeRotationRows(inout float3 r0, inout float3 r1, inout float3 r2, float3 f0, float3 f1, float3 f2)
{
    float len0 = length(r0);
    if (len0 < 1e-5f) { r0 = f0; r1 = f1; r2 = f2; return; }
    r0 /= len0;
    r1 = r1 - r0 * dot(r1, r0);
    float len1 = length(r1);
    if (len1 < 1e-5f) { r0 = f0; r1 = f1; r2 = f2; return; }
    r1 /= len1;
    r2 = cross(r0, r1);
}

PoseOverrideEntry LoadEntry(uint i, uint count)
{
    uint frames = max(AnimFrameCount, 1u);
    if (frames <= 1u)
        return PoseOverrides[i];

    float pos = max(AnimFramePos, 0.0f);
    float last = (float)(frames - 1u);
    pos = AnimLoop ? fmod(pos, (float)frames) : min(pos, last);

    uint f0 = min((uint)pos, frames - 1u);
    uint f1 = AnimLoop ? ((f0 + 1u) % frames) : min(f0 + 1u, frames - 1u);
    float t = saturate(pos - (float)f0);

    PoseOverrideEntry a = PoseOverrides[f0 * count + i];
    PoseOverrideEntry b = PoseOverrides[f1 * count + i];
    PoseOverrideEntry e = a;
    e.weight = lerp(a.weight, b.weight, t);

    if (a.mode_flags == 2)
    {
        // .xyz 為局部旋轉，.w 為綁定空間樞紐（各幀相同，取 a）
        float3 r0 = lerp(a.row0.xyz, b.row0.xyz, t);
        float3 r1 = lerp(a.row1.xyz, b.row1.xyz, t);
        float3 r2 = lerp(a.row2.xyz, b.row2.xyz, t);
        OrthonormalizeRotationRows(r0, r1, r2, a.row0.xyz, a.row1.xyz, a.row2.xyz);
        e.row0 = float4(r0, a.row0.w);
        e.row1 = float4(r1, a.row1.w);
        e.row2 = float4(r2, a.row2.w);
    }
    else if (a.mode_flags <= 1)
    {
        e.row0 = lerp(a.row0, b.row0, t);
        e.row1 = lerp(a.row1, b.row1, t);
        e.row2 = lerp(a.row2, b.row2, t);
    }
    return e;
}

void ReadOrigBone3x4(uint boneIdx, out float4 r0, out float4 r1, out float4 r2)
{
    uint baseIdx = BoneOffsetFloat4 + boneIdx * BoneStrideFloat4;
    if (TransposeLayout == 0)
    {
        r0 = OrigBones[baseIdx + 0];
        r1 = OrigBones[baseIdx + 1];
        r2 = OrigBones[baseIdx + 2];
    }
    else
    {
        float4 c0 = OrigBones[baseIdx + 0];
        float4 c1 = OrigBones[baseIdx + 1];
        float4 c2 = OrigBones[baseIdx + 2];
        float4 c3 = (BoneStrideFloat4 >= 4) ? OrigBones[baseIdx + 3] : float4(0, 0, 0, 1);
        r0 = float4(c0.x, c1.x, c2.x, c3.x);
        r1 = float4(c0.y, c1.y, c2.y, c3.y);
        r2 = float4(c0.z, c1.z, c2.z, c3.z);
    }
}

void WriteBone3x4(uint boneIdx, float4 r0, float4 r1, float4 r2)
{
    uint baseIdx = BoneOffsetFloat4 + boneIdx * BoneStrideFloat4;
    if (TransposeLayout == 0)
    {
        GameBoneBuffer[baseIdx + 0] = r0;
        GameBoneBuffer[baseIdx + 1] = r1;
        GameBoneBuffer[baseIdx + 2] = r2;
        if (BoneStrideFloat4 >= 4)
        {
            GameBoneBuffer[baseIdx + 3] = float4(0.0f, 0.0f, 0.0f, 1.0f);
        }
    }
    else
    {
        GameBoneBuffer[baseIdx + 0] = float4(r0.x, r1.x, r2.x, 0.0f);
        GameBoneBuffer[baseIdx + 1] = float4(r0.y, r1.y, r2.y, 0.0f);
        GameBoneBuffer[baseIdx + 2] = float4(r0.z, r1.z, r2.z, 0.0f);
        if (BoneStrideFloat4 >= 4)
        {
            GameBoneBuffer[baseIdx + 3] = float4(r0.w, r1.w, r2.w, 1.0f);
        }
    }
}

float3 TransformPoint3x4(float4 r0, float4 r1, float4 r2, float3 p)
{
    float4 hp = float4(p, 1.0f);
    return float3(dot(r0, hp), dot(r1, hp), dot(r2, hp));
}

void MulAffine3x4(
    float4 a0, float4 a1, float4 a2,
    float4 b0, float4 b1, float4 b2,
    out float4 c0, out float4 c1, out float4 c2)
{
    float3 bCol0 = float3(b0.x, b1.x, b2.x);
    float3 bCol1 = float3(b0.y, b1.y, b2.y);
    float3 bCol2 = float3(b0.z, b1.z, b2.z);
    float3 bTrans = float3(b0.w, b1.w, b2.w);

    c0 = float4(dot(a0.xyz, bCol0), dot(a0.xyz, bCol1), dot(a0.xyz, bCol2), dot(a0.xyz, bTrans) + a0.w);
    c1 = float4(dot(a1.xyz, bCol0), dot(a1.xyz, bCol1), dot(a1.xyz, bCol2), dot(a1.xyz, bTrans) + a1.w);
    c2 = float4(dot(a2.xyz, bCol0), dot(a2.xyz, bCol1), dot(a2.xyz, bCol2), dot(a2.xyz, bTrans) + a2.w);
}

void BuildPivotRotation3x4(
    float3 rotRow0, float3 rotRow1, float3 rotRow2, float3 pivot,
    out float4 d0, out float4 d1, out float4 d2)
{
    d0 = float4(rotRow0, pivot.x - dot(rotRow0, pivot));
    d1 = float4(rotRow1, pivot.y - dot(rotRow1, pivot));
    d2 = float4(rotRow2, pivot.z - dot(rotRow2, pivot));
}

void BlendAndOrthonormalize3x4(
    float4 orig0, float4 orig1, float4 orig2,
    float4 targ0, float4 targ1, float4 targ2,
    float alpha,
    out float4 out0, out float4 out1, out float4 out2)
{
    if (alpha <= 0.0001f)
    {
        out0 = orig0;
        out1 = orig1;
        out2 = orig2;
        return;
    }
    if (alpha >= 0.9999f)
    {
        out0 = targ0;
        out1 = targ1;
        out2 = targ2;
        return;
    }

    float3 origCol0 = float3(orig0.x, orig1.x, orig2.x);
    float3 origCol1 = float3(orig0.y, orig1.y, orig2.y);
    float3 origCol2 = float3(orig0.z, orig1.z, orig2.z);

    float s0 = max(length(origCol0), 1e-6f);
    float s1 = max(length(origCol1), 1e-6f);
    float s2 = max(length(origCol2), 1e-6f);
    float detSign = (dot(cross(origCol0, origCol1), origCol2) < 0.0f) ? -1.0f : 1.0f;

    float4 m0 = lerp(orig0, targ0, alpha);
    float4 m1 = lerp(orig1, targ1, alpha);
    float4 m2 = lerp(orig2, targ2, alpha);

    float3 c0 = float3(m0.x, m1.x, m2.x);
    float3 c1 = float3(m0.y, m1.y, m2.y);

    float len0 = length(c0);
    c0 = (len0 > 1e-6f) ? (c0 / len0) : (origCol0 / s0);

    c1 = c1 - c0 * dot(c1, c0);
    float len1 = length(c1);
    c1 = (len1 > 1e-6f) ? (c1 / len1) : normalize(origCol1 - c0 * dot(origCol1, c0));

    float3 c2 = cross(c0, c1) * detSign;

    c0 *= s0;
    c1 *= s1;
    c2 *= s2;

    out0 = float4(c0.x, c1.x, c2.x, m0.w);
    out1 = float4(c0.y, c1.y, c2.y, m1.w);
    out2 = float4(c0.z, c1.z, c2.z, m2.w);
}

[numthreads(64, 1, 1)]
void main(uint3 groupThreadId : SV_GroupThreadID)
{
    uint tid = groupThreadId.x;

    // Step 1: 64 個執行緒平行將原 Constant Buffer 全部 1024 個 float4 (16384 bytes) 完整搬入 RWBuffer
    // 確保身體呼吸、頭部表情、頭髮與衣服物理等所有非右臂骨骼 100% 原樣保留！
    [unroll]
    for (uint k = 0; k < 16; ++k)
    {
        uint idx = tid + k * 64;
        GameBoneBuffer[idx] = OrigBones[idx];
    }

    GroupMemoryBarrierWithGroupSync();

    // Step 2: 由 Thread 0 依序計算右臂鏈條與手指附屬骨骼的呼吸同步旋轉覆寫
    if (tid != 0)
        return;

    uint count = min(OverrideCount, (uint)MAX_CHAIN_ENTRIES);
    if (count == 0 || GlobalBlendWeight <= 0.0001f)
        return;

    float4 cum0[MAX_CHAIN_ENTRIES];
    float4 cum1[MAX_CHAIN_ENTRIES];
    float4 cum2[MAX_CHAIN_ENTRIES];

    for (uint i = 0; i < count; ++i)
    {
        PoseOverrideEntry entry = LoadEntry(i, count);
        float alpha = saturate(GlobalBlendWeight * entry.weight);

        float4 orig0, orig1, orig2;
        ReadOrigBone3x4(entry.bone_index, orig0, orig1, orig2);

        float4 targ0 = orig0;
        float4 targ1 = orig1;
        float4 targ2 = orig2;

        if (entry.mode_flags == 1)
        {
            targ0 = entry.row0;
            targ1 = entry.row1;
            targ2 = entry.row2;
            cum0[i] = float4(1, 0, 0, 0);
            cum1[i] = float4(0, 1, 0, 0);
            cum2[i] = float4(0, 0, 1, 0);
        }
        else if (entry.mode_flags == 2)
        {
            float3 bindPivot = float3(entry.row0.w, entry.row1.w, entry.row2.w);
            float3 livePivot = TransformPoint3x4(orig0, orig1, orig2, bindPivot);

            float4 parentDelta0 = float4(1, 0, 0, 0);
            float4 parentDelta1 = float4(0, 1, 0, 0);
            float4 parentDelta2 = float4(0, 0, 1, 0);

            if (entry.parent_slot < i)
            {
                parentDelta0 = cum0[entry.parent_slot];
                parentDelta1 = cum1[entry.parent_slot];
                parentDelta2 = cum2[entry.parent_slot];
                livePivot = TransformPoint3x4(parentDelta0, parentDelta1, parentDelta2, livePivot);
            }

            float3 rL0 = entry.row0.xyz;
            float3 rL1 = entry.row1.xyz;
            float3 rL2 = entry.row2.xyz;

            float3 t0 = float3(
                parentDelta0.x * rL0.x + parentDelta0.y * rL1.x + parentDelta0.z * rL2.x,
                parentDelta0.x * rL0.y + parentDelta0.y * rL1.y + parentDelta0.z * rL2.y,
                parentDelta0.x * rL0.z + parentDelta0.y * rL1.z + parentDelta0.z * rL2.z);
            float3 t1 = float3(
                parentDelta1.x * rL0.x + parentDelta1.y * rL1.x + parentDelta1.z * rL2.x,
                parentDelta1.x * rL0.y + parentDelta1.y * rL1.y + parentDelta1.z * rL2.y,
                parentDelta1.x * rL0.z + parentDelta1.y * rL1.z + parentDelta1.z * rL2.z);
            float3 t2 = float3(
                parentDelta2.x * rL0.x + parentDelta2.y * rL1.x + parentDelta2.z * rL2.x,
                parentDelta2.x * rL0.y + parentDelta2.y * rL1.y + parentDelta2.z * rL2.y,
                parentDelta2.x * rL0.z + parentDelta2.y * rL1.z + parentDelta2.z * rL2.z);

            float3 wRow0 = float3(dot(t0, parentDelta0.xyz), dot(t0, parentDelta1.xyz), dot(t0, parentDelta2.xyz));
            float3 wRow1 = float3(dot(t1, parentDelta0.xyz), dot(t1, parentDelta1.xyz), dot(t1, parentDelta2.xyz));
            float3 wRow2 = float3(dot(t2, parentDelta0.xyz), dot(t2, parentDelta1.xyz), dot(t2, parentDelta2.xyz));

            float4 localPivot0, localPivot1, localPivot2;
            BuildPivotRotation3x4(wRow0, wRow1, wRow2, livePivot, localPivot0, localPivot1, localPivot2);

            float4 curCum0, curCum1, curCum2;
            MulAffine3x4(
                localPivot0, localPivot1, localPivot2,
                parentDelta0, parentDelta1, parentDelta2,
                curCum0, curCum1, curCum2);

            cum0[i] = curCum0;
            cum1[i] = curCum1;
            cum2[i] = curCum2;

            SavedHandDeltaRW[0] = curCum0;
            SavedHandDeltaRW[1] = curCum1;
            SavedHandDeltaRW[2] = curCum2;

            MulAffine3x4(curCum0, curCum1, curCum2, orig0, orig1, orig2, targ0, targ1, targ2);
        }
        else if (entry.mode_flags == 3)
        {
            float4 p0 = float4(1, 0, 0, 0);
            float4 p1 = float4(0, 1, 0, 0);
            float4 p2 = float4(0, 0, 1, 0);
            if (entry.parent_slot < i)
            {
                p0 = cum0[entry.parent_slot];
                p1 = cum1[entry.parent_slot];
                p2 = cum2[entry.parent_slot];
            }
            cum0[i] = p0;
            cum1[i] = p1;
            cum2[i] = p2;
            MulAffine3x4(p0, p1, p2, orig0, orig1, orig2, targ0, targ1, targ2);
        }
        else if (entry.mode_flags == 4)
        {
            float4 s0 = SavedHandDeltaRW[0];
            float4 s1 = SavedHandDeltaRW[1];
            float4 s2 = SavedHandDeltaRW[2];
            cum0[i] = s0;
            cum1[i] = s1;
            cum2[i] = s2;
            MulAffine3x4(s0, s1, s2, orig0, orig1, orig2, targ0, targ1, targ2);
        }
        else
        {
            cum0[i] = entry.row0;
            cum1[i] = entry.row1;
            cum2[i] = entry.row2;
            MulAffine3x4(entry.row0, entry.row1, entry.row2, orig0, orig1, orig2, targ0, targ1, targ2);
        }

        float4 out0, out1, out2;
        BlendAndOrthonormalize3x4(orig0, orig1, orig2, targ0, targ1, targ2, alpha, out0, out1, out2);
        WriteBone3x4(entry.bone_index, out0, out1, out2);
    }
}
