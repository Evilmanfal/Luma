// Draws a caption (lightness, solidity) onto one plane of a video frame.
Texture2D<float2> caption : register(t0);

cbuffer Place : register(b0) { int2 at; int2 size; };

float4 vs(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

// Brightness: 16 to 235, as video stores it.
float4 bright(float4 pos : SV_Position) : SV_Target {
    float2 c = caption.Load(int3(int2(pos.xy) - at, 0));
    return float4((16 + 219 * c.x) / 255, 0, 0, c.y);
}

// Colour, for every 2x2 pixels: none.
float4 colour(float4 pos : SV_Position) : SV_Target {
    int2 p = (int2(pos.xy) - at / 2) * 2;
    float a = caption.Load(int3(p, 0)).y + caption.Load(int3(p + int2(1, 0), 0)).y
            + caption.Load(int3(p + int2(0, 1), 0)).y + caption.Load(int3(p + int2(1, 1), 0)).y;
    return float4(128.0 / 255, 128.0 / 255, 0, a / 4);
}
