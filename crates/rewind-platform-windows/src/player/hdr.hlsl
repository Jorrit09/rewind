Texture2D<float4> picture : register(t0);
Texture3D<float4> table : register(t1);
SamplerState smooth : register(s0);

static const float STEPS = 48.0;

float4 corners(uint corner : SV_VertexID) : SV_Position {
    return float4(corner == 1 ? 3.0 : -1.0, corner == 2 ? -3.0 : 1.0, 0.0, 1.0);
}

float4 colors(float4 place : SV_Position) : SV_Target {
    float3 stored = picture.Load(int3(place.xy, 0)).rgb;
    float3 at = (stored * (STEPS - 1.0) + 0.5) / STEPS;
    return float4(table.SampleLevel(smooth, at, 0).rgb, 1.0);
}
