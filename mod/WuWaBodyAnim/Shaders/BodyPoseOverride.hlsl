// =============================================================================
// BodyPoseOverride.hlsl - 全身骨架姿勢覆寫 Compute Shader (cs_5_0)
//   輸入：cs-cb8 = 遊戲原本的骨骼常數緩衝區（每骨 3 個 float4，列主序 3x4）
//   輸出：cs-u0  = RWBuffer<float4>，之後 copy 回 vs-cb4 / vs-cb3
//   資料：cs-t100 = 逐幀連續排列的 Entry，每幀 OverrideCount 筆
// 模式：
//   1 = 直接取代：row0..2 為該骨的最終蒙皮矩陣 (動畫世界矩陣 × 逆綁定矩陣)
//   5 = 跟隨錨點：row0..2 為「錨點骨」的最終蒙皮矩陣；本骨 = 錨點目標 × inverse(錨點原矩陣) × 本骨原矩陣
//       用於頭髮、衣襬等物理骨，保留遊戲算出的擺動，只把它們搬到新姿勢上。
//   6 = 掛件：獨立模型（如葫蘆）掛在角色骨架的掛點上，自己的骨骼矩陣在掛件空間。
//       row0..2 = 錨點目標蒙皮矩陣 × 掛點綁定矩陣 K；第 0 筆 entry（模式 7）存 inverse(K)。
//       本骨 = inverse(K) × inverse(錨點原矩陣) × row × 本骨原矩陣；
//       錨點原矩陣由角色區段的模式 1 entry 存進 cs-u1（anchor_index = 槽位），掛件晚一次繪製讀到。
//   7 = 常數資料，不寫入任何骨頭
// 各 entry 的 bone_index 互不相同，所以 64 個執行緒可以平行寫入。
// =============================================================================

Texture1D<float4> IniParams : register(t120);

#define GlobalBlendWeight   IniParams[0].x
#define OverrideCount       ((uint)(IniParams[0].y + 0.5f))
#define AnimFramePos        IniParams[1].y
#define AnimFrameCount      ((uint)(max(IniParams[1].z, 0.0f) + 0.5f))
#define AnimLoop            (IniParams[1].w > 0.5f)
#define PlaceOffsetX        IniParams[2].x
#define PlaceOffsetY        IniParams[2].y
#define PlaceOffsetZ        IniParams[2].z
#define PlaceYawDeg         IniParams[2].w
#define LiveAttachX         IniParams[3].x
#define LiveAttachY         IniParams[3].y
#define LiveAttachZ         IniParams[3].z
#define LiveAttachYawCode   IniParams[3].w

#define MAX_ENTRIES 341
#define MAX_BONES   341

cbuffer OrigBoneCB : register(b8)
{
    float4 OrigBones[1024];
}

struct PoseEntry
{
    float4 row0;
    float4 row1;
    float4 row2;
    uint   bone_index;
    float  weight;
    uint   mode;
    uint   anchor_index;
    float4 pivot;       // 此矩陣所屬骨頭在輸入空間的關節位置；幀間內插以它為軸心
};

StructuredBuffer<PoseEntry> PoseEntries : register(t100);
RWBuffer<float4> GameBoneBuffer : register(u0);
RWBuffer<float4> SavedAnchors : register(u1);
#define MAX_ANCHOR_SLOTS 16

void Orthonormalize(inout float3 r0, inout float3 r1, inout float3 r2, float3 f0, float3 f1, float3 f2)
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

PoseEntry LoadEntry(uint i, uint count)
{
    uint frames = max(AnimFrameCount, 1u);
    PoseEntry e = PoseEntries[i];
    if (frames > 1u)
    {
        float pos = max(AnimFramePos, 0.0f);
        pos = AnimLoop ? fmod(pos, (float)frames) : min(pos, (float)(frames - 1u));
        uint f0 = min((uint)pos, frames - 1u);
        uint f1 = AnimLoop ? ((f0 + 1u) % frames) : min(f0 + 1u, frames - 1u);
        float t = saturate(pos - (float)f0);

        PoseEntry a = PoseEntries[f0 * count + i];
        PoseEntry b = PoseEntries[f1 * count + i];
        float3 r0 = lerp(a.row0.xyz, b.row0.xyz, t);
        float3 r1 = lerp(a.row1.xyz, b.row1.xyz, t);
        float3 r2 = lerp(a.row2.xyz, b.row2.xyz, t);
        Orthonormalize(r0, r1, r2, a.row0.xyz, a.row1.xyz, a.row2.xyz);
        // 關節位置在兩幀之間走直線，旋轉另外內插後再反推平移。
        // 若直接內插平移，高速旋轉（例如握拳）時關節會偏離父骨，看起來像肢體被拉長。
        float4 hp = float4(a.pivot.xyz, 1.0f);
        float3 pa = float3(dot(a.row0, hp), dot(a.row1, hp), dot(a.row2, hp));
        float3 pb = float3(dot(b.row0, hp), dot(b.row1, hp), dot(b.row2, hp));
        float3 pm = lerp(pa, pb, t);
        e = a;
        e.row0 = float4(r0, pm.x - dot(r0, a.pivot.xyz));
        e.row1 = float4(r1, pm.y - dot(r1, a.pivot.xyz));
        e.row2 = float4(r2, pm.z - dot(r2, a.pivot.xyz));
        e.weight = lerp(a.weight, b.weight, t);
    }
    return e;
}

PoseEntry LoadRawConstEntry(uint i, uint count)
{
    uint frames = max(AnimFrameCount, 1u);
    PoseEntry e = PoseEntries[i];
    if (frames > 1u)
    {
        float pos = max(AnimFramePos, 0.0f);
        pos = AnimLoop ? fmod(pos, (float)frames) : min(pos, (float)(frames - 1u));
        uint f0 = min((uint)pos, frames - 1u);
        uint f1 = AnimLoop ? ((f0 + 1u) % frames) : min(f0 + 1u, frames - 1u);
        float t = saturate(pos - (float)f0);
        PoseEntry a = PoseEntries[f0 * count + i];
        PoseEntry b = PoseEntries[f1 * count + i];
        e = a;
        e.row0 = lerp(a.row0, b.row0, t);
        e.row1 = lerp(a.row1, b.row1, t);
        e.row2 = lerp(a.row2, b.row2, t);
    }
    return e;
}

void MulAffine(float4 a0, float4 a1, float4 a2, float4 b0, float4 b1, float4 b2,
               out float4 c0, out float4 c1, out float4 c2)
{
    float3 bc0 = float3(b0.x, b1.x, b2.x);
    float3 bc1 = float3(b0.y, b1.y, b2.y);
    float3 bc2 = float3(b0.z, b1.z, b2.z);
    float3 bt  = float3(b0.w, b1.w, b2.w);
    c0 = float4(dot(a0.xyz, bc0), dot(a0.xyz, bc1), dot(a0.xyz, bc2), dot(a0.xyz, bt) + a0.w);
    c1 = float4(dot(a1.xyz, bc0), dot(a1.xyz, bc1), dot(a1.xyz, bc2), dot(a1.xyz, bt) + a1.w);
    c2 = float4(dot(a2.xyz, bc0), dot(a2.xyz, bc1), dot(a2.xyz, bc2), dot(a2.xyz, bt) + a2.w);
}

// 一般 3x4 仿射矩陣的反矩陣；行列式過小時回傳 false
bool InvertAffine(float4 m0, float4 m1, float4 m2, out float4 i0, out float4 i1, out float4 i2)
{
    float3 a = m0.xyz, b = m1.xyz, c = m2.xyz;
    float3 bc = cross(b, c), ca = cross(c, a), ab = cross(a, b);
    float det = dot(a, bc);
    i0 = float4(1, 0, 0, 0); i1 = float4(0, 1, 0, 0); i2 = float4(0, 0, 1, 0);
    if (abs(det) < 1e-8f)
        return false;
    float inv = 1.0f / det;
    float3 r0 = float3(bc.x, ca.x, ab.x) * inv;
    float3 r1 = float3(bc.y, ca.y, ab.y) * inv;
    float3 r2 = float3(bc.z, ca.z, ab.z) * inv;
    float3 t = float3(m0.w, m1.w, m2.w);
    i0 = float4(r0, -dot(r0, t));
    i1 = float4(r1, -dot(r1, t));
    i2 = float4(r2, -dot(r2, t));
    return true;
}

void Blend(float4 o0, float4 o1, float4 o2, float4 t0, float4 t1, float4 t2, float alpha,
           out float4 r0, out float4 r1, out float4 r2)
{
    if (alpha >= 0.9999f) { r0 = t0; r1 = t1; r2 = t2; return; }
    float3 x = lerp(o0.xyz, t0.xyz, alpha);
    float3 y = lerp(o1.xyz, t1.xyz, alpha);
    float3 z = lerp(o2.xyz, t2.xyz, alpha);
    Orthonormalize(x, y, z, t0.xyz, t1.xyz, t2.xyz);
    r0 = float4(x, lerp(o0.w, t0.w, alpha));
    r1 = float4(y, lerp(o1.w, t1.w, alpha));
    r2 = float4(z, lerp(o2.w, t2.w, alpha));
}

// 元件空間即時生成位移與朝向（免重烘緩衝區即可在場上動態生成／移動／旋轉角色）
void ApplyPlacement(inout float4 m0, inout float4 m1, inout float4 m2)
{
    if (abs(PlaceOffsetX) + abs(PlaceOffsetY) + abs(PlaceOffsetZ) + abs(PlaceYawDeg) < 1e-5f)
        return;
    float rad = PlaceYawDeg * 0.01745329252f;
    float s = sin(rad);
    float c = cos(rad);
    float4 p0 = float4(c * m0.xyz - s * m1.xyz, c * m0.w - s * m1.w + PlaceOffsetX);
    float4 p1 = float4(s * m0.xyz + c * m1.xyz, s * m0.w + c * m1.w + PlaceOffsetY);
    float4 p2 = float4(m2.xyz, m2.w + PlaceOffsetZ);
    m0 = p0;
    m1 = p1;
    m2 = p2;
}

[numthreads(64, 1, 1)]
void main(uint3 groupThreadId : SV_GroupThreadID)
{
    uint tid = groupThreadId.x;

    // 先把整個原緩衝區搬過去，沒被覆寫的資料維持原樣
    [unroll]
    for (uint k = 0; k < 16; ++k)
    {
        uint idx = tid + k * 64;
        GameBoneBuffer[idx] = OrigBones[idx];
    }
    GroupMemoryBarrierWithGroupSync();

    uint count = min(OverrideCount, (uint)MAX_ENTRIES);
    float globalWeight = saturate(GlobalBlendWeight);

    [unroll]
    for (uint j = 0; j < (MAX_ENTRIES + 63) / 64; ++j)
    {
        uint i = tid + j * 64;
        if (i < count && globalWeight > 0.0001f && PoseEntries[i].mode != 7)
        {
            PoseEntry e = LoadEntry(i, count);
            uint bone = min(e.bone_index, (uint)(MAX_BONES - 1));
            float4 o0 = OrigBones[bone * 3 + 0];
            float4 o1 = OrigBones[bone * 3 + 1];
            float4 o2 = OrigBones[bone * 3 + 2];
            float4 t0 = e.row0, t1 = e.row1, t2 = e.row2;

            if (e.mode == 5)
            {
                uint anchor = min(e.anchor_index, (uint)(MAX_BONES - 1));
                float4 i0, i1, i2;
                if (InvertAffine(OrigBones[anchor * 3 + 0], OrigBones[anchor * 3 + 1], OrigBones[anchor * 3 + 2], i0, i1, i2))
                {
                    float4 d0, d1, d2;
                    MulAffine(e.row0, e.row1, e.row2, i0, i1, i2, d0, d1, d2);
                    MulAffine(d0, d1, d2, o0, o1, o2, t0, t1, t2);
                }
                else
                {
                    t0 = o0; t1 = o1; t2 = o2;
                }
            }

            else if (e.mode == 6)
            {
                uint slot = min(e.anchor_index, (uint)(MAX_ANCHOR_SLOTS - 1));
                PoseEntry k = PoseEntries[0];
                float4 i0, i1, i2;
                t0 = o0; t1 = o1; t2 = o2;
                if (InvertAffine(SavedAnchors[slot * 3 + 0], SavedAnchors[slot * 3 + 1], SavedAnchors[slot * 3 + 2], i0, i1, i2))
                {
                    float4 er0 = e.row0, er1 = e.row1, er2 = e.row2;
                    ApplyPlacement(er0, er1, er2);
                    float4 a0, a1, a2, b0, b1, b2;
                    MulAffine(i0, i1, i2, er0, er1, er2, a0, a1, a2);
                    MulAffine(k.row0, k.row1, k.row2, a0, a1, a2, b0, b1, b2);
                    MulAffine(b0, b1, b2, o0, o1, o2, t0, t1, t2);
                }
            }
            else if (e.mode == 8 && LiveAttachYawCode > 5000.0f && e.anchor_index < count)
            {
                PoseEntry ta = LoadRawConstEntry(e.anchor_index, count);
                float eFlag = ta.row0.w;
                float shaftLen = ta.row1.w;
                if (eFlag > 0.1f && shaftLen > 1.0f)
                {
                    float yawRad = (LiveAttachYawCode - 10000.0f) * 0.01745329252f;
                    float sy = sin(yawRad);
                    float cy = cos(yawRad);
                    float3 unp = ta.row2.xyz;
                    float3 liveTgt = float3(
                        cy * unp.x - sy * unp.y + LiveAttachX,
                        sy * unp.x + cy * unp.y + LiveAttachY,
                        unp.z + LiveAttachZ
                    );
                    float3 baseW = ta.row1.xyz;
                    float3 vOld = ta.row0.xyz - baseW;
                    float3 vNew = liveTgt - baseW;
                    float lenOld = length(vOld);
                    float lenNew = length(vNew);
                    float maxReach = max(shaftLen * 1.70f, 28.0f);
                    if (lenOld > 0.5f && lenNew > 0.5f && lenNew <= maxReach + 8.0f)
                    {
                        float reachFade = 1.0f - smoothstep(maxReach, maxReach + 8.0f, lenNew);
                        float3 u0 = vOld / lenOld;
                        float3 u1 = vNew / lenNew;
                        float3 cr = cross(u0, u1);
                        float sLen = length(cr);
                        float cDot = clamp(dot(u0, u1), -1.0f, 1.0f);
                        float ang = min(atan2(sLen, cDot), 1.134464f) * reachFade;
                        if (sLen > 1e-5f && ang > 1e-5f)
                        {
                            float3 ax = cr / sLen;
                            float sa = sin(ang);
                            float ca = cos(ang);
                            float omc = 1.0f - ca;
                            float3 dr0 = float3(ca + ax.x * ax.x * omc, ax.x * ax.y * omc - ax.z * sa, ax.x * ax.z * omc + ax.y * sa);
                            float3 dr1 = float3(ax.y * ax.x * omc + ax.z * sa, ca + ax.y * ax.y * omc, ax.y * ax.z * omc - ax.x * sa);
                            float3 dr2 = float3(ax.z * ax.x * omc - ax.y * sa, ax.z * ax.y * omc + ax.x * sa, ca + ax.z * ax.z * omc);
                            float4 dm0 = float4(dr0, baseW.x - dot(dr0, baseW));
                            float4 dm1 = float4(dr1, baseW.y - dot(dr1, baseW));
                            float4 dm2 = float4(dr2, baseW.z - dot(dr2, baseW));
                            float4 nt0, nt1, nt2;
                            MulAffine(dm0, dm1, dm2, t0, t1, t2, nt0, nt1, nt2);
                            t0 = nt0; t1 = nt1; t2 = nt2;
                        }
                    }
                }
            }
            else if (e.mode == 1 && e.anchor_index < MAX_ANCHOR_SLOTS)
            {
                SavedAnchors[e.anchor_index * 3 + 0] = o0;
                SavedAnchors[e.anchor_index * 3 + 1] = o1;
                SavedAnchors[e.anchor_index * 3 + 2] = o2;
            }

            if (e.mode != 6)
            {
                ApplyPlacement(t0, t1, t2);
            }

            float4 r0, r1, r2;
            Blend(o0, o1, o2, t0, t1, t2, saturate(globalWeight * e.weight), r0, r1, r2);
            GameBoneBuffer[bone * 3 + 0] = r0;
            GameBoneBuffer[bone * 3 + 1] = r1;
            GameBoneBuffer[bone * 3 + 2] = r2;
        }
    }
}
