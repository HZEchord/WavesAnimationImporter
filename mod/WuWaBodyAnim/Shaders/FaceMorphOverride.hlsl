// =============================================================================
// FaceMorphOverride.hlsl - 稀疏臉部表情／口型／眼神 MorphTarget Compute Shader (cs_5_0)
//   t101 = BasePositions (Buffer<float>, 原始靜態 Position.buf, 每頂點 3 個 float)
//   t102 = MorphVertIndices (Buffer<uint>, 受表情影響的 M 個臉部／眼球頂點編號)
//   t103 = MorphDeltas (Buffer<float4>, M * 16 筆位移差 [dx, dy, dz, 0])
//   t104 = MorphWeights (Buffer<float4>, 每幀 4 個 float4 = 16 個表情通道權重)
//   u0   = OutPositions (RWBuffer<float>, 覆寫後的 Position 工作緩衝區)
// =============================================================================

Texture1D<float4> IniParams : register(t120);

#define MorphVertCount  ((uint)(IniParams[0].z + 0.5f))
#define AnimFramePos    IniParams[1].y
#define AnimFrameCount  ((uint)(max(IniParams[1].z, 0.0f) + 0.5f))
#define AnimLoop        (IniParams[1].w > 0.5f)

Buffer<float>  BasePositions    : register(t101);
Buffer<uint>   MorphVertIndices : register(t102);
Buffer<float4> MorphDeltas      : register(t103);
Buffer<float4> MorphWeights     : register(t104);
RWBuffer<float> OutPositions    : register(u0);

[numthreads(64, 1, 1)]
void main(uint3 dtid : SV_DispatchThreadID)
{
    uint idx = dtid.x;
    if (idx >= MorphVertCount)
        return;

    uint frames = max(AnimFrameCount, 1u);
    float pos = max(AnimFramePos, 0.0f);
    pos = AnimLoop ? fmod(pos, (float)frames) : min(pos, (float)(frames - 1u));
    uint f0 = min((uint)pos, frames - 1u);
    uint f1 = AnimLoop ? ((f0 + 1u) % frames) : min(f0 + 1u, frames - 1u);
    float t = saturate(pos - (float)f0);

    float4 w0 = lerp(MorphWeights[f0 * 4u + 0u], MorphWeights[f1 * 4u + 0u], t);
    float4 w1 = lerp(MorphWeights[f0 * 4u + 1u], MorphWeights[f1 * 4u + 1u], t);
    float4 w2 = lerp(MorphWeights[f0 * 4u + 2u], MorphWeights[f1 * 4u + 2u], t);
    float4 w3 = lerp(MorphWeights[f0 * 4u + 3u], MorphWeights[f1 * 4u + 3u], t);

    float expr_blend = saturate(IniParams[2].x);
    if (expr_blend > 0.001f)
    {
        float esmile = saturate(IniParams[2].y);
        float eeye   = clamp(IniParams[2].z, -1.0f, 1.0f);
        float emouth = saturate(IniParams[2].w);
        float ebrow  = clamp(IniParams[3].x, -1.0f, 1.0f);
        float egaze  = clamp(IniParams[3].y, -1.0f, 1.0f);

        float4 ov0 = float4(emouth * 0.80f, 0.0f, 0.0f, 0.0f);
        float4 ov1 = float4(emouth * 0.30f, esmile, esmile, esmile * emouth * 0.50f);
        // Preserve natural auto-blink from w2.x when |eeye| < 0.05
        float eye_close = (abs(eeye) < 0.05f) ? w2.x : max(eeye, 0.0f);
        float eye_smile = max(-eeye, 0.0f);
        float4 ov2 = float4(eye_close, eye_smile, eye_smile, esmile * 0.60f);
        float brow_sad   = max(-ebrow, 0.0f);
        float brow_anger = max(ebrow, 0.0f);
        float4 ov3 = float4(
            brow_sad,
            brow_anger,
            clamp(w3.z + egaze, -1.0f, 1.0f),
            clamp(w3.w + egaze, -1.0f, 1.0f)
        );

        w0 = lerp(w0, ov0, expr_blend);
        w1 = lerp(w1, ov1, expr_blend);
        w2 = lerp(w2, ov2, expr_blend);
        w3 = lerp(w3, ov3, expr_blend);
    }

    uint base_d = idx * 16u;
    float3 delta = float3(0.0f, 0.0f, 0.0f);
    delta += MorphDeltas[base_d +  0u].xyz * w0.x;
    delta += MorphDeltas[base_d +  1u].xyz * w0.y;
    delta += MorphDeltas[base_d +  2u].xyz * w0.z;
    delta += MorphDeltas[base_d +  3u].xyz * w0.w;
    delta += MorphDeltas[base_d +  4u].xyz * w1.x;
    delta += MorphDeltas[base_d +  5u].xyz * w1.y;
    delta += MorphDeltas[base_d +  6u].xyz * w1.z;
    delta += MorphDeltas[base_d +  7u].xyz * w1.w;
    delta += MorphDeltas[base_d +  8u].xyz * w2.x;
    delta += MorphDeltas[base_d +  9u].xyz * w2.y;
    delta += MorphDeltas[base_d + 10u].xyz * w2.z;
    delta += MorphDeltas[base_d + 11u].xyz * w2.w;
    delta += MorphDeltas[base_d + 12u].xyz * w3.x;
    delta += MorphDeltas[base_d + 13u].xyz * w3.y;
    delta += MorphDeltas[base_d + 14u].xyz * w3.z;
    delta += MorphDeltas[base_d + 15u].xyz * w3.w;

    uint v = MorphVertIndices[idx] * 3u;
    OutPositions[v + 0u] = BasePositions[v + 0u] + delta.x;
    OutPositions[v + 1u] = BasePositions[v + 1u] + delta.y;
    OutPositions[v + 2u] = BasePositions[v + 2u] + delta.z;
}
