// Escritorio BGRA a NV12 en BT.709 de rango limitado, con escala y giro.

Texture2D<float4> desktop : register(t0);
// Lo que dejó la pasada anterior.
Texture2D<float2> narrowed : register(t1);
SamplerState bilinear : register(s0);

cbuffer Geometry : register(b0) {
    // Tamaño del escritorio tal como se ve, ya girado.
    int2 seen_size;
    // Píxeles del escritorio por cada píxel transmitido.
    float2 scale;
    // Inversa del tamaño de la superficie, sin girar.
    float2 texel;
    // Giro de la pantalla, en cuartos de vuelta.
    uint turns;
    uint unused;
};

static const float3 WEIGHTS = float3(0.2126, 0.7152, 0.0722);

float to_luma(float3 rgb) {
    return (16.0 + 219.0 * dot(rgb, WEIGHTS)) / 255.0;
}

float2 to_chroma(float3 rgb) {
    float y = dot(rgb, WEIGHTS);
    return (128.0 + 224.0 * float2((rgb.b - y) / 1.8556, (rgb.r - y) / 1.5748)) / 255.0;
}

// Un solo triángulo que cubre toda la superficie.
float4 cover_vs(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3.0 : -1.0, id == 2 ? -3.0 : 1.0, 0.0, 1.0);
}

// --- Sin escala ni giro: lo habitual ---

float luma_exact_ps(float4 at : SV_Position) : SV_Target {
    return to_luma(desktop.Load(int3(at.xy, 0)).rgb);
}

// La muestra de color cae sobre la columna par y entre las dos filas. Dos
// lecturas a caballo entre columnas equivalen a los pesos 1-2-1.
float2 chroma_exact_ps(float4 at : SV_Position) : SV_Target {
    float2 corner = floor(at.xy) * 2.0 + float2(0.0, 1.0);
    float3 left = desktop.SampleLevel(bilinear, corner * texel, 0).rgb;
    float3 right = desktop.SampleLevel(bilinear, (corner + float2(1.0, 0.0)) * texel, 0).rgb;
    return to_chroma((left + right) * 0.5);
}

// --- Con escala o giro: una pasada a lo ancho y otra a lo alto ---

// Cada píxel transmitido promedia los del escritorio que cubre: leer solo unos pocos dejaría letras rotas y
// patrones falsos. En una sola pasada, desde una pantalla 4K serían 64 lecturas, y la tarjeta de un portátil
// modesto no da para tanto sesenta veces por segundo.

float3 read(int2 seen) {
    int2 last = seen_size - 1;
    seen = clamp(seen, 0, last);
    int2 at = seen;
    if (turns == 1) {
        at = int2(seen.y, last.x - seen.x);
    } else if (turns == 2) {
        at = last - seen;
    } else if (turns == 3) {
        at = int2(last.y - seen.y, seen.x);
    }
    return desktop.Load(int3(at, 0)).rgb;
}

// Catmull-Rom: conserva el filo de las letras al reducir.
float cubic(float x) {
    x = abs(x);
    if (x < 1.0) {
        return (1.5 * x - 2.5) * x * x + 1.0;
    }
    return x < 2.0 ? ((2.5 - 0.5 * x) * x - 4.0) * x + 2.0 : 0.0;
}

float tent(float x) {
    return max(0.0, 1.0 - abs(x));
}

// Los píxeles que cubre uno transmitido, y cuánto pesa cada uno.
struct Reach {
    float center;
    float stretch;
    int first;
    int last;
};

Reach around(float center, float stretch, float radius) {
    Reach reach;
    reach.center = center;
    reach.stretch = stretch;
    reach.first = int(ceil(center - stretch * radius - 0.5));
    reach.last = int(floor(center + stretch * radius - 0.5));
    return reach;
}

Reach luma_reach(float at, float scale) {
    return around(at * scale, scale, 2.0);
}

// `offset`: dónde cae la muestra de color entre los dos píxeles que describe.
Reach chroma_reach(float at, float scale, float offset) {
    return around((floor(at) * 2.0 + offset) * scale, 2.0 * scale, 1.0);
}

float away(Reach reach, int at) {
    return (at + 0.5 - reach.center) / reach.stretch;
}

float luma_narrow_ps(float4 at : SV_Position) : SV_Target {
    Reach reach = luma_reach(at.x, scale.x);
    float2 sum = 0.0;
    [loop] for (int x = reach.first; x <= reach.last; x++) {
        sum += cubic(away(reach, x)) * float2(dot(read(int2(x, at.y)), WEIGHTS), 1.0);
    }
    return sum.x / sum.y;
}

float luma_scaled_ps(float4 at : SV_Position) : SV_Target {
    Reach reach = luma_reach(at.y, scale.y);
    float2 sum = 0.0;
    [loop] for (int y = reach.first; y <= reach.last; y++) {
        int row = clamp(y, 0, seen_size.y - 1);
        sum += cubic(away(reach, y)) * float2(narrowed.Load(int3(at.x, row, 0)).x, 1.0);
    }
    return to_luma(saturate(sum.x / sum.y));
}

float2 chroma_narrow_ps(float4 at : SV_Position) : SV_Target {
    Reach reach = chroma_reach(at.x, scale.x, 0.5);
    float3 sum = 0.0;
    [loop] for (int x = reach.first; x <= reach.last; x++) {
        sum += tent(away(reach, x)) * float3(to_chroma(read(int2(x, at.y))), 1.0);
    }
    return sum.xy / sum.z;
}

float2 chroma_scaled_ps(float4 at : SV_Position) : SV_Target {
    Reach reach = chroma_reach(at.y, scale.y, 1.0);
    float3 sum = 0.0;
    [loop] for (int y = reach.first; y <= reach.last; y++) {
        int row = clamp(y, 0, seen_size.y - 1);
        sum += tent(away(reach, y)) * float3(narrowed.Load(int3(at.x, row, 0)), 1.0);
    }
    return sum.xy / sum.z;
}
