// A display's picture at any size, its pointer over it. Each pixel drawn is
// the mean of the display's pixels it covers, weighed by how much of each it
// covers: small text stays readable where sampling would skip strokes.
// Enlarged, the same rule is plain bilinear; at 1 to 1 it copies. A display
// with HDR or wide colour on comes in scRGB and is tone-mapped to sRGB first.

cbuffer Mirror : register(b0) {
    float2 origin; // the picture's corner on the target, in the target's pixels
    float2 scale;  // the display's pixels across one of the target's
    int2 size;     // the display's size, upright
    int turn;      // the display's quarter turns
    int kind;      // the pointer: 0 none, 1 colour, 2 masked colour
    int2 corner;   // the pointer's corner on the display
    int2 extent;   // the pointer's size
    int light;     // the picture: 0 eight-bit sRGB, 1 scRGB to tone-map
    float white;   // in scRGB, the white of SDR content (1 is 80 nits)
    float peak;    // in scRGB, the brightest the display shows
};

Texture2D<float4> display : register(t0);
Texture2D<float4> pointer : register(t1);

// Up to this much of SDR white a colour stays as it is.
static const float KNEE = 0.8;

// A colour in scRGB, linear, as an SDR display shows it, in sRGB: SDR white at
// 1 and below the knee as it was, and what's brighter eased into what's left
// below 1 instead of cut, the display's peak landing on 1. By the brightest
// channel, so a colour keeps its hue; what's outside sRGB is clipped.
float3 tone(float3 scrgb) {
    float3 c = max(scrgb / white, 0.0);
    float top = max(c.r, max(c.g, c.b));
    if (top > KNEE) {
        float room = 1.0 - KNEE;
        float most = max(peak / white - KNEE, room);
        float over = top - KNEE;
        c *= (KNEE + over / (1.0 + over * (1.0 / room - 1.0 / most))) / top;
    }
    c = saturate(c);
    return lerp(c * 12.92, 1.055 * pow(c, 1.0 / 2.4) - 0.055, step(0.0031308, c));
}

// One triangle over the whole viewport.
float4 vs_mirror(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3.0 : -1.0, id == 2 ? -3.0 : 1.0, 0.0, 1.0);
}

// The display's pixel at `at`, upright, with the pointer over it. Windows
// hands a turned display's picture over as its panel has it.
float3 pixel(int2 at) {
    int2 panel = at;
    if (turn == 1) panel = int2(at.y, size.x - 1 - at.x);
    if (turn == 2) panel = size - 1 - at;
    if (turn == 3) panel = int2(size.y - 1 - at.y, at.x);
    float3 under = display.Load(int3(panel, 0)).rgb;
    if (light != 0) under = tone(under);

    int2 on = at - corner;
    if (kind == 0 || any(on < 0) || any(on >= extent)) return under;
    float4 over = pointer.Load(int3(on, 0));
    // Its colour comes multiplied by its alpha already.
    if (kind == 1) return over.rgb + under * (1.0 - over.a);
    // A masked colour takes the pixel's place, or inverts it where masked.
    if (over.a < 0.5) return over.rgb;
    return ((uint3)round(under * 255.0) ^ (uint3)round(over.rgb * 255.0)) / 255.0;
}

float4 ps_mirror(float4 at : SV_Position) : SV_Target {
    float2 middle = (at.xy - origin) * scale;
    float2 reach = max(scale, 1.0) * 0.5;
    float2 low = max(middle - reach, 0.0);
    float2 high = min(middle + reach, float2(size));
    int2 first = int2(floor(low));
    int2 last = min(int2(ceil(high)), size) - 1;
    float3 sum = 0.0;
    float total = 0.0;
    [loop] for (int y = first.y; y <= last.y; y++) {
        float tall = min(y + 1.0, high.y) - max(float(y), low.y);
        [loop] for (int x = first.x; x <= last.x; x++) {
            float part = tall * (min(x + 1.0, high.x) - max(float(x), low.x));
            sum += pixel(int2(x, y)) * part;
            total += part;
        }
    }
    return float4(sum / total, 1.0);
}
