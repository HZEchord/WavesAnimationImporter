// Apply packed WWMI shapekey / slider deltas onto the custom mesh.
// t101 = base positions as float stream (3 floats per vertex)
// t102 = per-vertex xyz deltas for one slider, float stream
// u0   = output positions
// IniParams[0].x = vertex count
// IniParams[0].y = slider value

Texture1D<float4> IniParams : register(t120);

Buffer<float> BasePositions : register(t101);
Buffer<float> ShapeDeltas : register(t102);
RWBuffer<float> OutPositions : register(u0);

[numthreads(64, 1, 1)]
void main(uint3 dtid : SV_DispatchThreadID)
{
    uint v = dtid.x;
    uint count = (uint)(IniParams[0].x + 0.5f);
    if (v >= count)
        return;
    float value = IniParams[0].y;
    uint i = v * 3u;
    OutPositions[i] = BasePositions[i] + ShapeDeltas[i] * value;
    OutPositions[i + 1u] = BasePositions[i + 1u] + ShapeDeltas[i + 1u] * value;
    OutPositions[i + 2u] = BasePositions[i + 2u] + ShapeDeltas[i + 2u] * value;
}
