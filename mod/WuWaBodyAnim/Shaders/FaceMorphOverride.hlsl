// =============================================================================
// FaceMorphOverride.hlsl - 稀疏臉部表情／口型／眼神 MorphTarget Compute Shader (cs_5_0)
//   t101 = BasePositions (Buffer<float>, 原始靜態 Position.buf, 每頂點 3 個 float)
//   t102 = MorphVertIndices (Buffer<uint>, 受表情影響的 M 個臉部／眼球頂點編號)
//   t103 = MorphDeltas (Buffer<float4>, M * 16 筆位移差 [dx, dy, dz, body_delta_component])
//   t104 = MorphWeights (Buffer<float4>, 每幀 5 個 float4 = 16 個表情通道 + 4 個身體局部形變通道)
//   u0   = OutPositions (RWBuffer<float>, 覆寫後的 Position 工作緩衝區)
//   IniParams[2]: x=expr_blend, y=expr_smile, z=expr_eye, w=expr_mouth
//   IniParams[3]: x=expr_brow,  y=expr_gaze,  z=climax_set (0=off,1..3), w=climax_raw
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

    float4 w0 = lerp(MorphWeights[f0 * 5u + 0u], MorphWeights[f1 * 5u + 0u], t);
    float4 w1 = lerp(MorphWeights[f0 * 5u + 1u], MorphWeights[f1 * 5u + 1u], t);
    float4 w2 = lerp(MorphWeights[f0 * 5u + 2u], MorphWeights[f1 * 5u + 2u], t);
    float4 w3 = lerp(MorphWeights[f0 * 5u + 3u], MorphWeights[f1 * 5u + 3u], t);
    float4 w4 = lerp(MorphWeights[f0 * 5u + 4u], MorphWeights[f1 * 5u + 4u], t);

    // Priority: Mouth Attachment (w0.x='A', w1.x='O') > Climax/Preset > Game/Base
    float orig_a = w0.x;
    float orig_o = w1.x;

    float expr_blend = saturate(IniParams[2].x);
    float esmile = saturate(IniParams[2].y);
    float eeye   = clamp(IniParams[2].z, -1.0f, 1.0f);
    float emouth = saturate(IniParams[2].w);
    float ebrow  = clamp(IniParams[3].x, -1.0f, 1.0f);
    float egaze  = clamp(IniParams[3].y, -1.0f, 1.0f);

    float cset = IniParams[3].z;
    if (cset >= 0.5f && expr_blend < 0.05f)
    {
        float craw = max(IniParams[3].w, 0.0f);
        float p = saturate(fmod(craw, 1.18f));
        float3 s1a, s2a, s3a;
        float2 s1b, s2b, s3b;
        if (cset < 1.5f)
        {
            // Set 1: Reluctant Endurance (羞憤忍耐)
            s1a = float3(0.05f,  0.20f, 0.12f); s1b = float2(-0.55f, 0.25f);
            s2a = float3(0.12f,  0.42f, 0.28f); s2b = float2(-0.85f, 0.15f);
            s3a = float3(0.30f,  0.72f, 0.68f); s3b = float2(-0.95f, 0.00f);
        }
        else if (cset < 2.5f)
        {
            // Set 2: Playful Bliss (嬌羞愉悅)
            s1a = float3(0.45f, -0.25f, 0.15f); s1b = float2(-0.20f, 0.10f);
            s2a = float3(0.75f, -0.65f, 0.38f); s2b = float2(-0.40f, 0.00f);
            s3a = float3(0.88f, -0.88f, 0.72f); s3b = float2(-0.55f, 0.00f);
        }
        else
        {
            // Set 3: Dazed Ecstasy (迷離沉淪)
            s1a = float3(0.25f,  0.28f, 0.22f); s1b = float2(-0.45f, 0.00f);
            s2a = float3(0.42f,  0.52f, 0.48f); s2b = float2(-0.75f, 0.00f);
            s3a = float3(0.55f,  0.68f, 0.85f); s3b = float2(-0.95f, 0.00f);
        }
        float3 va = (p < 0.5f) ? lerp(s1a, s2a, p * 2.0f) : lerp(s2a, s3a, (p - 0.5f) * 2.0f);
        float2 vb = (p < 0.5f) ? lerp(s1b, s2b, p * 2.0f) : lerp(s2b, s3b, (p - 0.5f) * 2.0f);
        expr_blend = lerp(0.75f, 0.96f, p);
        esmile = va.x;
        eeye   = va.y;
        emouth = va.z;
        ebrow  = vb.x;
        egaze  = vb.y;
    }

    if (expr_blend > 0.001f)
    {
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

        if (orig_a > 0.02f || orig_o > 0.02f)
        {
            w0.x = max(w0.x, orig_a);
            w1.x = max(w1.x, orig_o);
        }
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

    float v_spread = clamp(w4.x, 0.0f, 1.15f);
    if (v_spread > 0.001f)
    {
        delta += float3(
            MorphDeltas[base_d + 0u].w,
            MorphDeltas[base_d + 1u].w,
            MorphDeltas[base_d + 2u].w
        ) * v_spread;
    }

    uint v = MorphVertIndices[idx] * 3u;
    OutPositions[v + 0u] = BasePositions[v + 0u] + delta.x;
    OutPositions[v + 1u] = BasePositions[v + 1u] + delta.y;
    OutPositions[v + 2u] = BasePositions[v + 2u] + delta.z;
}
