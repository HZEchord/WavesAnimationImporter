// Crystal/glass pass for imported translucent sections whose diffuse alpha is
// WuWa native shading (~102) or flattened 255, not real coverage.
// RGB stays the painted interior. Coverage is derived from colour so the
// glass body reads as glass while darker or saturated interior detail stays visible.

Texture2D<float4> DiffuseTex : register(t100);
SamplerState DiffuseSamp : register(s0);

struct PSIn
{
    float4 pos : SV_POSITION;
    float4 uv0 : TEXCOORD0;
};

float glass_coverage(float3 rgb)
{
    float lum = dot(rgb, float3(0.299f, 0.587f, 0.114f));
    float mx = max(rgb.r, max(rgb.g, rgb.b));
    float mn = min(rgb.r, min(rgb.g, rgb.b));
    float chroma = mx - mn;
    float interior = saturate((0.84f - lum) * 1.85f + chroma * 1.55f);
    float highlight = saturate((lum - 0.90f) * 7.0f);
    return saturate(0.20f + 0.72f * max(interior, highlight));
}

float4 main(PSIn input) : SV_TARGET0
{
    float4 c = DiffuseTex.Sample(DiffuseSamp, input.uv0.xy);
    if (c.a < 0.06f)
        discard;
    return float4(c.rgb, glass_coverage(c.rgb));
}
