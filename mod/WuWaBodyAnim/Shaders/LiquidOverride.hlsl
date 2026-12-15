// =============================================================================
// LiquidOverride.hlsl - 3D Glossy Liquid Droplet & Gravity Slide Shader (cs_5_0)
//   72 vertices (12 droplets * 6 octahedron vertices) in RWBuffer<float> OutPositions
//   IniParams[0].z = manual test_elapsed (< 0 or > 7.5 inactive), .w = enabled (> 0.5)
//   IniParams[1].x = mode (0=shoot, 1=pelvic overflow, 2=oral dual-corner drip)
//   IniParams[1].yzw = (ax, ay, az) anchor offset in partner bone bind space (cm)
//   IniParams[2].x = climax_auto_link, .y = craw, .z = sec_per_unit_craw
// =============================================================================

Texture1D<float4> IniParams : register(t120);

RWBuffer<float> OutPositions : register(u0);

float3 OctOffset(uint corner)
{
    if (corner == 0u) return float3( 1.0f,  0.0f,  0.0f);
    if (corner == 1u) return float3(-1.0f,  0.0f,  0.0f);
    if (corner == 2u) return float3( 0.0f,  1.0f,  0.0f);
    if (corner == 3u) return float3( 0.0f, -1.0f,  0.0f);
    if (corner == 4u) return float3( 0.0f,  0.0f,  1.0f);
    return float3( 0.0f,  0.0f, -1.0f);
}

[numthreads(64, 1, 1)]
void main(uint3 dtid : SV_DispatchThreadID)
{
    uint vid = dtid.x;
    if (vid >= 72u)
        return;

    float enabled = IniParams[0].w;
    float elapsed = -1.0f;
    if (IniParams[0].z >= 0.0f && IniParams[0].z <= 7.5f)
    {
        elapsed = IniParams[0].z;
    }
    else if (IniParams[2].x > 0.5f)
    {
        float cyc = fmod(max(IniParams[2].y, 0.0f), 1.18f);
        if (cyc >= 0.96f)
        {
            elapsed = (cyc - 0.96f) * max(IniParams[2].z, 1.0f);
        }
    }
    if (enabled < 0.5f || elapsed < 0.0f || elapsed > 7.5f)
    {
        OutPositions[vid * 3u + 0u] = 0.0f;
        OutPositions[vid * 3u + 1u] = 0.0f;
        OutPositions[vid * 3u + 2u] = 0.0f;
        return;
    }

    uint drop_id = vid / 6u;
    uint corner = vid % 6u;
    float stagger = (float)drop_id * 0.065f;
    float t_d = elapsed - stagger;
    if (t_d < 0.0f || t_d > 7.0f)
    {
        OutPositions[vid * 3u + 0u] = 0.0f;
        OutPositions[vid * 3u + 1u] = 0.0f;
        OutPositions[vid * 3u + 2u] = 0.0f;
        return;
    }

    float mode = IniParams[1].x;
    float3 anchor = IniParams[1].yzw;
    float h1 = frac(sin((float)drop_id * 12.9898f + 1.23f) * 43758.5453f) * 2.0f - 1.0f;
    float h2 = frac(sin((float)drop_id * 78.2330f + 4.56f) * 24634.6345f) * 2.0f - 1.0f;
    float h3 = frac(sin((float)drop_id * 37.7190f + 7.89f) * 19384.2134f);

    float3 center = anchor;
    float3 stretch = float3(1.0f, 1.0f, 1.35f);

    if (mode > 1.5f)
    {
        // Mode 2: Oral drip from both mouth corners + slow slide down chin/chest
        float side = ((drop_id & 1u) != 0u) ? 2.15f : -2.15f;
        center += float3(side + h1 * 0.65f, -0.8f - h2 * 0.5f, -0.5f - t_d * (1.35f + 0.55f * h3));
        stretch = float3(0.85f, 0.85f, 1.75f + saturate(t_d * 0.4f) * 0.8f);
    }
    else if (mode > 0.5f)
    {
        // Mode 1: Pelvic overflow oozing radially from contact junction and sliding downward
        float ang = (float)drop_id * 0.523599f;
        float rad = 1.6f + saturate(t_d * 0.8f) * 2.2f;
        center += float3(cos(ang) * rad, -2.5f + sin(ang) * 1.1f, -t_d * (1.75f + 0.65f * h3));
        stretch = float3(1.1f, 0.95f, 1.80f);
    }
    else
    {
        // Mode 0: Exterior forward shoot arc + cling & 7s slow gravity slide
        float shoot_t = min(t_d, 0.45f);
        float cling_t = max(t_d - 0.45f, 0.0f);
        float vy = -(18.0f + 8.0f * h3);
        float vz = 9.0f * h2;
        center += float3(h1 * 3.8f, vy * shoot_t - 0.4f * cling_t, vz * shoot_t - 22.0f * shoot_t * shoot_t - cling_t * (1.4f + 0.5f * h3));
        stretch = float3(0.95f, 1.25f, 1.55f);
    }

    float base_r = 0.65f + 0.45f * h3;
    float fade_in = saturate(t_d * 9.0f);
    float fade_out = saturate((7.0f - t_d) / 1.6f);
    float r = base_r * fade_in * fade_out;

    float3 vpos = center + OctOffset(corner) * stretch * r;
    OutPositions[vid * 3u + 0u] = vpos.x;
    OutPositions[vid * 3u + 1u] = vpos.y;
    OutPositions[vid * 3u + 2u] = vpos.z;
}
