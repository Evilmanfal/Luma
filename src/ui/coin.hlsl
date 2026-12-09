// The Medal coin, ray traced on the GPU: the same scene and shading as
// `trace` in coin.rs (keep the two in step), drawn by one full-screen
// triangle. Every pixel takes sixteen rays (a staggered 4 × 4 grid), so
// all edges, ridges and highlights come out smooth.

cbuffer Params : register(b0) {
    // sin and cos of the coin's turn, size of a pixel, reach either side.
    float4 c0;
    // reach up, tier index, rim facets, wings (1) or not (0).
    float4 c1;
    // the tier's tint (rgb).
    float4 c2;
};

Texture2D FrontTex : register(t0);
Texture2D BackTex : register(t1);
// Premultiplied: (height, slope across, slope down) × coverage, coverage.
Texture2D WingsTex : register(t2);
SamplerState Linear : register(s0);

static const float INNER = 0.86;
static const float HALF_THICK = 0.085;
static const float CAMERA = 6.0;
static const float TAU = 6.28318530718;
static const float WING_UNIT = 50.0;
static const float2 WING_CENTRE = float2(105.0, 60.0);
static const float WING_TOP = 40.0;

struct Hit {
    float3 c;
    float a;
    float t;
    bool ok;
};

Hit miss() {
    Hit h;
    h.c = float3(0, 0, 0);
    h.a = 0;
    h.t = 0;
    h.ok = false;
    return h;
}

Hit hit(float3 c, float a, float t) {
    Hit h;
    h.c = c;
    h.a = a;
    h.t = t;
    h.ok = true;
    return h;
}

float smooth_(float e0, float e1, float x) {
    float t = saturate((x - e0) / (e1 - e0));
    return t * t * (3.0 - 2.0 * t);
}

float3 key_light() {
    return normalize(float3(-0.45, 0.62, 0.64));
}

float studio(float3 r) {
    float sky = 0.16 + 0.34 * smooth_(-0.6, 0.9, r.y);
    float soft_box = pow(max(dot(r, key_light()), 0.0), 28.0) * 2.4;
    float q = (r.x - 0.62) / 0.11;
    float strip = exp(-q * q) * smooth_(-0.2, 0.4, r.z) * (1.0 - smooth_(0.4, 0.95, abs(r.y))) * 1.3;
    return sky + soft_box + strip;
}

float3 rainbow(float h) {
    return 0.5 + 0.5 * cos(TAU * float3(h, h - 1.0 / 3.0, h - 2.0 / 3.0));
}

// Which of n slices round the circle `ang` is in, and that slice's middle.
void facet(float ang, float n, out float i, out float mid) {
    float w = TAU / n;
    float a = ang - TAU * floor(ang / TAU);
    i = fmod(floor(a / w), n);
    mid = (i + 0.5) * w;
}

float powp(float x, float n) {
    return pow(max(x, 0.0), n);
}

float3 to_local(float3 v) {
    return float3(v.x * c0.y - v.z * c0.x, v.y, v.x * c0.x + v.z * c0.y);
}

float3 to_world(float3 v) {
    return float3(v.x * c0.y + v.z * c0.x, v.y, -v.x * c0.x + v.z * c0.y);
}

float4 crystal(float3 dir, float3 view, float3 n, float3 light, float region) {
    float3 tint = 0.35 + 0.65 * c2.rgb;
    float3 refl = reflect(dir, n);
    float facing = abs(dot(n, view));
    float fresnel = 0.1 + 0.9 * powp(1.0 - facing, 3.0);
    float through = studio(normalize(dir - n * 0.45)) * 0.55;
    float env = studio(refl);
    float rl = dot(refl, light);
    float spark = powp(rl, 70.0) * 2.2;
    float glow = powp(rl, 12.0);
    float3 fire = rainbow(refl.x * 2.6 + refl.y * 1.7 + refl.z * 0.9 + region * 0.17);
    float3 c = min(tint * (through * (1.0 - fresnel) + 0.12) + env * fresnel * (0.6 + 0.4 * tint) + fire * glow * 0.55 + spark, 1.0);
    float alpha = min(0.62 + 0.38 * fresnel + spark + glow * 0.3, 1.0);
    return float4(c, alpha);
}

Hit trace_coin(float wx, float wy) {
    float3 cam = float3(0, 0, CAMERA);
    float3 dir = normalize(float3(wx, wy, 0) - cam);
    float3 o = to_local(cam);
    float3 d = to_local(dir);
    if (abs(d.z) < 1e-6) return miss();
    float ta = (-HALF_THICK - o.z) / d.z;
    float tb = (HALF_THICK - o.z) / d.z;
    float slab_in = min(ta, tb);
    float slab_out = max(ta, tb);
    float a = d.x * d.x + d.y * d.y;
    float b = 2.0 * (o.x * d.x + o.y * d.y);
    float c = o.x * o.x + o.y * o.y - 1.0;
    float disc = b * b - 4.0 * a * c;
    if (disc < 0.0 || a < 1e-9) return miss();
    float sq = sqrt(disc);
    float cyl_in = (-b - sq) / (2.0 * a);
    float cyl_out = (-b + sq) / (2.0 * a);
    float t = max(slab_in, cyl_in);
    if (t >= min(slab_out, cyl_out) || t <= 0.0) return miss();
    float3 p = o + d * t;
    float3 view = -dir;
    float3 light = key_light();
    float cut, mid;

    if (slab_in >= cyl_in) {
        bool front = d.z < 0.0;
        float side = front ? 1.0 : -1.0;
        float r = length(p.xy);
        if (r < INNER) {
            float2 uv = float2(0.5 + side * p.x / (2.0 * INNER), 0.5 - p.y / (2.0 * INNER));
            float3 base = front ? FrontTex.SampleLevel(Linear, uv, 0).rgb : BackTex.SampleLevel(Linear, uv, 0).rgb;
            float lit = 0.62 + 0.38 * max(dot(to_world(float3(0, 0, side)), light), 0.0);
            facet(atan2(p.y, p.x), 8.0, cut, mid);
            float tilt = 0.16 * smooth_(0.12, 0.4, r);
            float3 n = to_world(normalize(float3(cos(mid) * tilt, sin(mid) * tilt, side)));
            float3 refl = reflect(dir, n);
            float fresnel = 0.05 + 0.95 * powp(1.0 - max(dot(n, view), 0.0), 5.0);
            float q = (p.x * 0.8 + p.y * 0.6 - c0.x * 1.9 * side) / 0.32;
            float band = exp(-q * q) * 0.16;
            float glint = powp(dot(refl, light), 40.0);
            float3 fire = rainbow(refl.x * 2.2 + refl.y * 1.4 + cut * 0.13) * glint * 0.5;
            float gloss = fresnel * studio(refl) + glint * 0.45 + band;
            float lip = 1.0 - 0.28 * smooth_(INNER - 0.06, INNER, r);
            return hit(min(base * lit * lip + gloss + fire, 1.0), 1.0, t);
        }
        float s = (r - INNER) / (1.0 - INNER);
        facet(atan2(p.y, p.x), c1.z, cut, mid);
        bool outer = s > 0.5;
        float lean = outer ? -0.55 : 0.55;
        float3 n = to_world(normalize(float3(cos(mid) * -lean, sin(mid) * -lean, side)));
        float4 cr = crystal(dir, view, n, light, 10.0 + cut * 2.0 + (outer ? 1.0 : 0.0));
        return hit(cr.rgb, cr.a, t);
    }
    facet(atan2(p.y, p.x), c1.z * 2.0, cut, mid);
    float3 n = to_world(float3(cos(mid), sin(mid), 0));
    float4 cr = crystal(dir, view, n, light, 100.0 + cut);
    return hit(cr.rgb * 0.9, cr.a, t);
}

Hit trace_wings(float wx, float wy) {
    if (c1.w < 0.5) return miss();
    float3 cam = float3(0, 0, CAMERA);
    float3 dir = normalize(float3(wx, wy, 0) - cam);
    float3 o = to_local(cam);
    float3 d = to_local(dir);
    if (abs(d.z) < 1e-6) return miss();
    float t = -o.z / d.z;
    if (t <= 0.0) return miss();
    float2 pp = o.xy + d.xy * t;
    float2 uv = float2((pp.x * WING_UNIT + WING_CENTRE.x) / 210.0, (WING_CENTRE.y + WING_TOP - pp.y * WING_UNIT) / (120.0 + WING_TOP));
    if (any(uv < 0.0) || any(uv > 1.0)) return miss();
    float4 s = WingsTex.SampleLevel(Linear, uv, 0);
    float a = s.a;
    if (a < 0.01) return miss();
    float3 v3 = s.rgb / a;
    float h = v3.x;
    float gx = (v3.y * 255.0 - 128.0) / 127.0;
    float gy = (v3.z * 255.0 - 128.0) / 127.0;
    const float BEVEL = 4.5;
    float side = d.z < 0.0 ? 1.0 : -1.0;
    float3 n = to_world(normalize(float3(-gx * BEVEL, gy * BEVEL, side)));
    float3 view = -dir;
    float3 light = key_light();
    float3 tint = 0.25 + 0.75 * c2.rgb;
    float3 refl = reflect(dir, n);
    float fresnel = 0.55 + 0.45 * powp(1.0 - abs(dot(n, view)), 5.0);
    float env = studio(refl);
    float diffuse = 0.08 + 0.2 * max(dot(n, light), 0.0);
    float rl = dot(refl, light);
    float spec = powp(rl, 80.0) * 1.8;
    float glow = powp(rl, 10.0) * 0.35;
    float3 fire = c1.y >= 4.0 ? rainbow(refl.x * 2.4 + refl.y * 1.6) * (spec * 0.4 + glow * 0.5) : float3(0, 0, 0);
    float groove = 0.5 + 0.5 * smooth_(0.0, 0.35, h);
    float back = side > 0.0 ? 1.0 : 0.85;
    float3 c = min((tint * (diffuse + env * fresnel * 1.1 + glow) + fire) * groove * back + spec, 1.0);
    return hit(c, a, t);
}

// `front` over `back`, straight alpha.
Hit over_(Hit f, Hit b) {
    float a = f.a + b.a * (1.0 - f.a);
    if (a <= 0.0) return f;
    return hit((f.c * f.a + b.c * b.a * (1.0 - f.a)) / a, a, f.t);
}

Hit trace(float wx, float wy) {
    Hit c = trace_coin(wx, wy);
    Hit w = trace_wings(wx, wy);
    Hit r = w;
    if (c.ok && w.ok) {
        if (w.t < c.t) {
            r = over_(w, c);
        } else {
            r = over_(c, w);
        }
    } else if (c.ok) {
        r = c;
    }
    return r;
}

float4 vs_main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}

// Rays a pixel, across and down: a 4 × 4 grid, each row shifted a quarter
// of a step so no two rays share a column (smoother near-upright edges).
static const int GRID = 4;

float4 ps_main(float4 pos : SV_Position) : SV_Target {
    float2 corner = floor(pos.xy);
    float3 sum = float3(0, 0, 0);
    float cover = 0.0;
    [loop]
    for (int j = 0; j < GRID; j++) {
        [loop]
        for (int i = 0; i < GRID; i++) {
            float2 off = float2((i + 0.5 + (j + 0.5) / GRID - 0.5) / GRID, (j + 0.5) / GRID);
            float2 pp = corner + frac(off);
            Hit h = trace(-c0.w + pp.x * c0.z, c1.x - pp.y * c0.z);
            if (h.ok) {
                sum += h.c * h.a;
                cover += h.a;
            }
        }
    }
    if (cover <= 0.0) return float4(0, 0, 0, 0);
    return float4(sum / cover, cover / (GRID * GRID));
}
