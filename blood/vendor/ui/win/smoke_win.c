// Live headless D3D12 + DirectWrite smoke judge for pkg/ui/win/ (smoke_win.c):
// Compiles cleanly with clang.exe -std=c23 -Wall -Wextra -Werror against Windows SDK libs ONLY
// (d3d12.lib, dxgi.lib, dwrite.lib, ole32.lib, dxguid.lib, user32.lib, gdi32.lib) — 0 external DLLs.
//
// Usage:
//   smoke_win.exe --headless-render [--warp | --hw | --both] [--png out.png] [--frames N]
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif
#ifndef COBJMACROS
#define COBJMACROS
#endif
#include <windows.h>
#include <objbase.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "ui_win.h"

static QuadInst make_quad(float x, float y, float w, float h, uint8_t r, uint8_t g, uint8_t b, float rad) {
    QuadInst q;
    memset(&q, 0, sizeof(q));
    q.rect = (blood_f32x4){ x, y, w, h };
    q.radii = ui_f16x4(rad, rad, rad, rad);
    q.fill = ui_f16x4(ui_win_srgb_to_lin(r), ui_win_srgb_to_lin(g), ui_win_srgb_to_lin(b), 1.0f);
    return q;
}

static TextRun make_run(float x, float y, float w, float h, uint32_t off, uint32_t len, uint16_t size_pt, uint8_t face) {
    TextRun t;
    memset(&t, 0, sizeof(t));
    t.rect = (blood_f32x4){ x, y, w, h };
    t.byte_off = off;
    t.byte_len = len;
    t.size_milli = (uint16_t)(size_pt * 16u);
    t.face = face;
    t.rgba[0] = 255u; t.rgba[1] = 255u; t.rgba[2] = 255u; t.rgba[3] = 255u;
    return t;
}

static const uint8_t *px_at(const uint8_t *bgra, uint32_t w, uint32_t x, uint32_t y) {
    return bgra + ((size_t)y * (size_t)w + (size_t)x) * 4u;
}

static size_t count_lit_bgra(const uint8_t *bgra, uint32_t w, uint32_t h, float x, float y, float rw, float rh, float scale) {
    size_t n = 0u;
    uint32_t x0 = (uint32_t)(x * scale), y0 = (uint32_t)(y * scale);
    uint32_t x1 = (uint32_t)((x + rw) * scale), y1 = (uint32_t)((y + rh) * scale);
    if (x1 > w) x1 = w;
    if (y1 > h) y1 = h;
    for (uint32_t py = y0; py < y1; py++) {
        for (uint32_t px = x0; px < x1; px++) {
            const uint8_t *c = px_at(bgra, w, px, py);
            if (c[0] > 45u || c[1] > 45u || c[2] > 45u) n++;
        }
    }
    return n;
}

static double undo_white_text_cov(double b) {
    if (b <= 0.002) return 0.0;
    const double bg_srgb = 0.06;
    const double bg_lin = 0.004776953480693729;
    double l = bg_lin + b * (1.0 - bg_lin);
    double s = (l <= 0.0031308) ? (12.92 * l) : (1.055 * pow(l, 1.0 / 2.4) - 0.055);
    double a = (s - bg_srgb) / (1.0 - bg_srgb);
    return a > 1.0 ? 1.0 : (a > 0.0 ? a : 0.0);
}

// Compute coverage-weighted ink centroid in pixel space from BGRA8 sRGB buffer (red channel c[2]).
static double ink_centre_bgra(const uint8_t *bgra, uint32_t w, uint32_t h, float x, float y, float rw, float rh, float scale, double *cx, double *cy) {
    uint32_t x0 = (uint32_t)(x * scale), y0 = (uint32_t)(y * scale);
    uint32_t x1 = (uint32_t)((x + rw) * scale), y1 = (uint32_t)((y + rh) * scale);
    if (x1 > w) x1 = w;
    if (y1 > h) y1 = h;
    double sum = 0.0, sx = 0.0, sy = 0.0, base = 0.0;
    for (uint32_t py = y0; py < y1; py++) {
        for (uint32_t px = x0; px < x1; px++) {
            double c = (double)px_at(bgra, w, px, py)[2] / 255.0; // R in BGRA
            double lin = c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
            if (py == y0 && px == x0) base = lin;
            double span = 1.0 - base;
            double cov = (span <= 1e-6 || lin <= base + 0.004) ? 0.0 : undo_white_text_cov((lin - base) / span);
            sum += cov;
            sx += cov * ((double)px + 0.5);
            sy += cov * ((double)py + 0.5);
        }
    }
    *cx = sum > 0.0 ? sx / sum : 0.0;
    *cy = sum > 0.0 ? sy / sum : 0.0;
    return sum;
}

static bool test_odd_width_257x193(bool prefer_warp) {
    const uint32_t W = 257u, H = 193u;
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_HEADLESS, .hwnd = NULL, .prefer_warp = prefer_warp };
    UiGpu *g = ui_gpu_create(&surf, W, H, 1.0f);
    if (!g) { fprintf(stderr, "smoke_win[257x193]: ui_gpu_create failed\n"); return false; }

    // Upload 32x32 RGBA checker image (blue & green) + external BGRA solid cyan texture.
    uint8_t checker[32 * 32 * 4];
    for (uint32_t y = 0u; y < 32u; y++) {
        for (uint32_t x = 0u; x < 32u; x++) {
            uint8_t *c = checker + (y * 32u + x) * 4u;
            bool on = (((x / 4u) + (y / 4u)) & 1u) == 0u;
            c[0] = on ? 30u : 20u; c[1] = on ? 90u : 210u; c[2] = on ? 235u : 60u; c[3] = 255u;
        }
    }
    uint32_t img_id = ui_gpu_upload_image(g, 0u, checker, sizeof(checker), 32u, 32u);
    uint32_t img_rep = ui_gpu_upload_image(g, img_id, checker, sizeof(checker), 32u, 32u);
    uint32_t img_spare = ui_gpu_upload_image(g, 0u, checker, sizeof(checker), 32u, 32u);
    ui_gpu_release_image(g, img_spare);
    uint32_t img_short = ui_gpu_upload_image(g, 0u, checker, 16u, 32u, 32u);

    uint8_t ext_bgra[16 * 16 * 4];
    for (uint32_t i = 0u; i < 16u * 16u; i++) {
        ext_bgra[i * 4u + 0u] = 220u; // B
        ext_bgra[i * 4u + 1u] = 210u; // G
        ext_bgra[i * 4u + 2u] = 20u;  // R
        ext_bgra[i * 4u + 3u] = 255u; // A
    }
    bool ext_ok = ui_gpu_upload_external_pixels(g, 1u, ext_bgra, sizeof(ext_bgra), 16u, 16u, 16u * 4u, PixelOrder_Bgra8);

    // Build quads:
    // 0: full-screen dark backdrop
    // 1: red quad at (10, 10, 50, 36)
    // 2: green quad at (70, 10, 50, 36)
    // 3: vibrancy hole punch (kind=1) inside green quad at (80, 16, 30, 24)
    // 4: clipped yellow quad at (130, 10, 50, 36), clip=(130, 10, 20, 36)
    // 5: blue quad right at the odd right edge (200, 10, 56, 36) -> covers x=200..255!
    // 6: overlay magenta quad (UI_FLAG_OVERLAY) over part of red quad at (40, 20, 16, 16)
    QuadInst quads[7];
    quads[0] = make_quad(0.0f, 0.0f, (float)W, (float)H, 20u, 22u, 26u, 0.0f);
    quads[1] = make_quad(10.0f, 10.0f, 50.0f, 36.0f, 230u, 40u, 30u, 0.0f);
    quads[2] = make_quad(70.0f, 10.0f, 50.0f, 36.0f, 30u, 220u, 50u, 0.0f);
    quads[3] = make_quad(80.0f, 16.0f, 30.0f, 24.0f, 0u, 0u, 0u, 0.0f);
    quads[3].kind = 1u; // Vibrancy hole-punch!
    quads[4] = make_quad(130.0f, 10.0f, 50.0f, 36.0f, 230u, 220u, 30u, 0.0f);
    quads[4].clip = (blood_f32x4){ 130.0f, 10.0f, 20.0f, 36.0f };
    quads[5] = make_quad(200.0f, 10.0f, 56.0f, 36.0f, 30u, 70u, 235u, 0.0f);
    quads[6] = make_quad(40.0f, 20.0f, 16.0f, 16.0f, 220u, 30u, 220u, 0.0f);
    quads[6].flags = UI_FLAG_OVERLAY;

    // Clipped Gouraud triangle (clip slot 0 = (10, 60, 35, 50)): right half is clipped out!
    ClipRect clips[1] = { { .rect = { 10.0f, 60.0f, 35.0f, 50.0f } } };
    TriInst tri;
    memset(&tri, 0, sizeof(tri));
    tri.a = (blood_f32x2){ 12.0f, 105.0f };
    tri.b = (blood_f32x2){ 78.0f, 105.0f };
    tri.c = (blood_f32x2){ 45.0f, 62.0f };
    tri.ink_a = ui_f16x4(ui_win_srgb_to_lin(240u), ui_win_srgb_to_lin(240u), ui_win_srgb_to_lin(40u), 1.0f);
    tri.ink_b = tri.ink_a;
    tri.ink_c = tri.ink_a;
    tri.meta = (blood_u32x4){ 0u, 0u, 0u, 0u }; // clip_ix = 0

    // Bezier stroke + circle arc stroke.
    StrokeInst strokes[2];
    memset(strokes, 0, sizeof(strokes));
    strokes[0].ctrl = (blood_f32x4){ 10.0f, 140.0f, 80.0f, 115.0f };
    strokes[0].end_w = (blood_f32x4){ 150.0f, 140.0f, 3.0f, 150.0f };
    strokes[0].arc = ui_f16x4(0.0f, 1.0f, 0.0f, 0.0f);
    strokes[0].ink = ui_f16x4(0.85f, 0.45f, 0.05f, 1.0f);
    strokes[0].meta = (blood_u32x4){ UI_NO_CLIP, 255u, 1u, 1u };

    strokes[1].ctrl = (blood_f32x4){ 210.0f, 130.0f, 0.0f, 3.14159f };
    strokes[1].end_w = (blood_f32x4){ 22.0f, 0.0f, 3.0f, 70.0f };
    strokes[1].arc = ui_f16x4(0.0f, 1.0f, 0.0f, 0.0f);
    strokes[1].ink = ui_f16x4(0.1f, 0.85f, 0.7f, 1.0f);
    strokes[1].meta = (blood_u32x4){ UI_NO_CLIP, 255u, 1u, 2u };

    // Two images: uploaded RGBA checker + external BGRA cyan texture.
    ImageInst imgs[2];
    memset(imgs, 0, sizeof(imgs));
    imgs[0].rect = (blood_f32x4){ 90.0f, 60.0f, 48.0f, 48.0f };
    imgs[0].uv = (blood_f32x4){ 0.0f, 0.0f, 1.0f, 1.0f };
    imgs[0].tint = ui_f16x4(1.0f, 1.0f, 1.0f, 1.0f);
    imgs[0].image = img_id;

    imgs[1].rect = (blood_f32x4){ 148.0f, 60.0f, 40.0f, 40.0f };
    imgs[1].uv = (blood_f32x4){ 0.0f, 0.0f, 1.0f, 1.0f };
    imgs[1].tint = ui_f16x4(1.0f, 1.0f, 1.0f, 1.0f);
    imgs[1].image = UI_IMAGE_EXTERNAL | 1u;

    // DirectWrite text run at bottom.
    static const char msg[] = "D3D12 Odd-257";
    TextRun tr = make_run(10.0f, 158.0f, 230.0f, 28.0f, 0u, (uint32_t)(sizeof(msg) - 1u), 16u, 0u);

    ui_gpu_render(g, quads, 7u, &tri, 1u, &tr, 1u, (const uint8_t *)msg, sizeof(msg) - 1u, strokes, 2u, imgs, 2u, clips, 1u, 0.0f, 0u);

    uint64_t dims = ui_gpu_read_pixels(g, NULL, 0uLL);
    size_t tight_total = (size_t)W * (size_t)H * 4u;
    uint8_t *bgra = calloc(1u, tight_total);
    uint64_t got = bgra ? ui_gpu_read_pixels(g, bgra, tight_total) : 0uLL;

    bool dims_ok = (dims == (((uint64_t)W << 32) | (uint64_t)H)) && (got == tight_total);
    bool red_ok = false, blue_edge_ok = false, vib_ok = false, clip_quad_ok = false, ov_ok = false;
    bool tri_ok = false, stroke_ok = false, img_ok = false, ext_px_ok = false, text_ok = false;

    if (dims_ok) {
        const uint8_t *p_red = px_at(bgra, W, 25u, 25u); // BGRA: B~30, G~40, R~230, A=255
        red_ok = (p_red[2] > 215u && p_red[1] < 60u && p_red[0] < 50u && p_red[3] == 255u);

        // Odd-width pitch check: sample x=250 on two consecutive rows (y=25 and y=26)!
        const uint8_t *p_b0 = px_at(bgra, W, 250u, 25u);
        const uint8_t *p_b1 = px_at(bgra, W, 250u, 26u);
        blue_edge_ok = (p_b0[0] > 215u && p_b0[2] < 50u && p_b1[0] > 215u && p_b1[2] < 50u);

        // Vibrancy hole-punch inside green quad: green border at (74, 25), hole at (95, 28).
        const uint8_t *p_grn = px_at(bgra, W, 74u, 25u);
        const uint8_t *p_hole = px_at(bgra, W, 95u, 28u);
        vib_ok = (p_grn[1] > 200u && p_grn[3] == 255u && p_hole[3] == 0u && p_hole[0] == 0u && p_hole[1] == 0u && p_hole[2] == 0u);

        // Clipped yellow quad: inside clip (138, 25) is yellow; outside clip (165, 25) is backdrop.
        const uint8_t *p_cin = px_at(bgra, W, 138u, 25u);
        const uint8_t *p_cout = px_at(bgra, W, 165u, 25u);
        clip_quad_ok = (p_cin[2] > 210u && p_cin[1] > 200u && p_cin[0] < 50u && p_cout[2] < 35u && p_cout[1] < 35u);

        // Overlay magenta quad over red quad at (48, 28): B>200, R>200, G<50.
        const uint8_t *p_ov = px_at(bgra, W, 48u, 28u);
        ov_ok = (p_ov[0] > 200u && p_ov[2] > 200u && p_ov[1] < 50u);

        // Clipped yellow triangle: inside clip (30, 95) is yellow; outside clip (58, 95) is backdrop.
        const uint8_t *p_tin = px_at(bgra, W, 30u, 95u);
        const uint8_t *p_tout = px_at(bgra, W, 58u, 95u);
        tri_ok = (p_tin[2] > 210u && p_tin[1] > 210u && p_tin[0] < 60u && p_tout[2] < 35u && p_tout[1] < 35u);

        // Strokes: Bezier + arc.
        size_t s_px = count_lit_bgra(bgra, W, H, 10.0f, 120.0f, 145.0f, 28.0f, 1.0f) +
                      count_lit_bgra(bgra, W, H, 185.0f, 125.0f, 55.0f, 35.0f, 1.0f);
        stroke_ok = (s_px > 200u);

        // Uploaded checker image: vivid blue/green pixels inside (92, 62, 44, 44).
        size_t vivid = 0u;
        for (uint32_t py = 62u; py < 106u; py++) {
            for (uint32_t px = 92u; px < 136u; px++) {
                const uint8_t *c = px_at(bgra, W, px, py);
                uint8_t hi = c[0] > c[1] ? (c[0] > c[2] ? c[0] : c[2]) : (c[1] > c[2] ? c[1] : c[2]);
                uint8_t lo = c[0] < c[1] ? (c[0] < c[2] ? c[0] : c[2]) : (c[1] < c[2] ? c[1] : c[2]);
                if (hi - lo > 60u) vivid++;
            }
        }
        img_ok = (img_id == 1u && img_rep == 1u && img_spare == 2u && img_short == 0u && vivid > 1500u);

        // External BGRA cyan texture at (168, 80): B>200, G>190, R<40.
        const uint8_t *p_ext = px_at(bgra, W, 168u, 80u);
        ext_px_ok = ext_ok && (p_ext[0] > 200u && p_ext[1] > 190u && p_ext[2] < 40u);

        // DirectWrite text at bottom.
        size_t t_px = count_lit_bgra(bgra, W, H, 10.0f, 156.0f, 220.0f, 30.0f, 1.0f);
        text_ok = (t_px > 120u);
    }

    bool clr_ext = ui_gpu_clear_external_texture(g, 1u);
    uint64_t dbg_errs = ui_gpu_debug_error_count(g);
    bool is_warp = ui_gpu_is_warp(g);
    free(bgra);
    ui_gpu_destroy(g);

    bool ok = dims_ok && red_ok && blue_edge_ok && vib_ok && clip_quad_ok && ov_ok &&
              tri_ok && stroke_ok && img_ok && ext_px_ok && text_ok && clr_ext && dbg_errs == 0uLL;
    printf("smoke_win[257x193,%s]: dims=%d red=%d odd_edge=%d vibrancy=%d clip_q=%d overlay=%d tri=%d stroke=%d img=%d ext=%d text=%d d3d12_errs=%llu -> %s\n",
           is_warp ? "WARP" : "HW",
           dims_ok, red_ok, blue_edge_ok, vib_ok, clip_quad_ok, ov_ok, tri_ok, stroke_ok, img_ok, ext_px_ok, text_ok,
           (unsigned long long)dbg_errs, ok ? "ok" : "FAILED");
    return ok;
}

static bool test_text_shift_and_multiframe(bool prefer_warp, const char *png_path, uint32_t num_frames) {
    const uint32_t W_PT = 480u, H_PT = 320u;
    const float SCALE = 2.0f;
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_HEADLESS, .hwnd = NULL, .prefer_warp = prefer_warp };
    UiGpu *g = ui_gpu_create(&surf, W_PT, H_PT, SCALE);
    if (!g) { fprintf(stderr, "smoke_win[text]: ui_gpu_create failed\n"); return false; }

    static const char fam_georgia[] = "Georgia";
    static const char font_file[] = "C:\\Windows\\Fonts\\consola.ttf";
    static const char fam_missing[] = "No Such Family Anywhere";
    bool fam_ok = ui_gpu_register_face(g, 16u, (const uint8_t *)fam_georgia, sizeof(fam_georgia) - 1u, 3u);
    bool file_ok = ui_gpu_register_face(g, 17u, (const uint8_t *)font_file, sizeof(font_file) - 1u, 0u);
    bool miss_ok = ui_gpu_register_face(g, 18u, (const uint8_t *)fam_missing, sizeof(fam_missing) - 1u, 0u);

    // Measure text checks (1:1 logical pixel sizing, monotonic width & size, FACE_MONO,
    // FACE_LIGHT, FACE_TABULAR_MONO, and UI_FACE_USER 16..255).
    static const char m1[] = "Hello";
    static const char m2[] = "Hello World";
    static const char mi[] = "iiii";
    static const char mw[] = "WWWW";
    float w1 = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)m1, sizeof(m1) - 1u, 14.0f, 0u, NULL, 0u);
    float w2 = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)m2, sizeof(m2) - 1u, 14.0f, 0u, NULL, 0u);
    float w3 = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)m1, sizeof(m1) - 1u, 28.0f, 0u, NULL, 0u);
    float w_mono_i = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mi, sizeof(mi) - 1u, 14.0f, UI_FACE_MONO, NULL, 0u);
    float w_mono_w = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mw, sizeof(mw) - 1u, 14.0f, UI_FACE_MONO, NULL, 0u);
    float w_light  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)m1, sizeof(m1) - 1u, 14.0f, UI_FACE_LIGHT, NULL, 0u);
    float w_tab_i  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mi, sizeof(mi) - 1u, 14.0f, UI_FACE_TABULAR_MONO, NULL, 0u);
    float w_tab_w  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mw, sizeof(mw) - 1u, 14.0f, UI_FACE_TABULAR_MONO, NULL, 0u);
    // Slot 17 is Consolas (.ttf monospace), slot 16 is Georgia (proportional): verify UI_FACE_USER lookup!
    float w_u17_i  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mi, sizeof(mi) - 1u, 14.0f, 17u, NULL, 0u);
    float w_u17_w  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mw, sizeof(mw) - 1u, 14.0f, 17u, NULL, 0u);
    float w_u16_i  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mi, sizeof(mi) - 1u, 14.0f, 16u, NULL, 0u);
    float w_u16_w  = ui_text_measure(ui_gpu_text(g), SCALE, (const uint8_t *)mw, sizeof(mw) - 1u, 14.0f, 16u, NULL, 0u);
    bool user_meas_ok = (w_light > 10.0f)
        && (w_tab_i > 10.0f && fabsf(w_tab_w - w_tab_i) < 0.5f)
        && (w_u17_i > 10.0f && fabsf(w_u17_w - w_u17_i) < 0.5f)
        && (w_u16_w > w_u16_i * 1.5f);
    bool meas_ok = (w1 > 10.0f && w2 > w1 * 1.6f && w3 > w1 * 1.7f && w3 < w1 * 2.3f) &&
                   (w_mono_i > 10.0f && fabsf(w_mono_w - w_mono_i) < 0.5f) && user_meas_ok;

    // UTF-8 text including non-ASCII fallback (café + em-dash + CJK) and CJK rendered via custom .ttf slot 17!
    static const char text[] = "Blood UI on Windows" "Georgia" "let x = 1" "caf\xC3\xA9 \xE2\x80\x94 \xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E";
    const uint32_t off_title = 0u, len_title = 19u;
    const uint32_t off_geo = 19u, len_geo = 7u;
    const uint32_t off_code = 26u, len_code = 9u;
    const uint32_t off_fb = 35u, len_fb = (uint32_t)(sizeof(text) - 1u - 35u);
    const uint32_t off_cjk = (uint32_t)(sizeof(text) - 1u - 9u), len_cjk = 9u; // "日本語"

    uint64_t total_us = 0uLL;
    uint64_t warm_hits_0 = 0uLL, warm_misses_0 = 0uLL;
    uint64_t warm_hits_1 = 0uLL, warm_misses_1 = 0uLL;
    for (uint32_t f = 0u; f < num_frames; f++) {
        float phase = (float)(f % 60u) / 60.0f;
        QuadInst quads[2] = {
            make_quad(0.0f, 0.0f, (float)W_PT, (float)H_PT, 18u, 18u, 22u, 0.0f),
            make_quad(24.0f, 100.0f, 320.0f, 60.0f, 36u, 36u, 44u, 8.0f),
        };
        // Runs 4..5: rest at (180, 172), and shifted smoothly across frames (final frame: +0.25, +0.125 pt).
        // Run 6: CJK rendered in custom .ttf slot 17 (consola.ttf has no CJK -> proves GetFamilyNames fallback!).
        TextRun runs[7] = {
            make_run(24.0f, 20.0f, 420.0f, 40.0f, off_title, len_title, 26u, 0u),
            make_run(24.0f, 64.0f, 240.0f, 30.0f, off_geo, len_geo, 20u, 16u),
            make_run(36.0f, 110.0f, 280.0f, 36.0f, off_code, len_code, 16u, 17u),
            make_run(24.0f, 250.0f, 360.0f, 32.0f, off_fb, len_fb, 18u, 0u),
            make_run(180.0f, 172.0f, 160.0f, 20.0f, off_title, 8u, 14u, 0u),
            make_run(180.0f, 196.0f, 160.0f, 20.0f, off_title, 8u, 14u, 0u),
            make_run(24.0f, 218.0f, 140.0f, 28.0f, off_cjk, len_cjk, 18u, 17u),
        };
        runs[5].shift = (f + 1u == num_frames)
            ? (blood_f32x2){ 0.25f, 0.125f }
            : (blood_f32x2){ phase * 1.5f, phase * 0.5f };

        StrokeInst s;
        memset(&s, 0, sizeof(s));
        s.ctrl = (blood_f32x4){ 400.0f, 180.0f, phase * 6.283185f, phase * 6.283185f + 2.2f };
        s.end_w = (blood_f32x4){ 32.0f, 0.0f, 3.0f, 70.0f };
        s.arc = ui_f16x4(0.0f, 1.0f, 0.0f, 0.0f);
        s.ink = ui_f16x4(0.8f, 0.5f, 0.05f, 1.0f);
        s.meta = (blood_u32x4){ UI_NO_CLIP, 255u, 1u, 2u };

        total_us += ui_gpu_render(g, quads, 2u, NULL, 0u, runs, 7u, (const uint8_t *)text, sizeof(text) - 1u, &s, 1u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        if (f == 0u) {
            ui_text_shape_stats(ui_gpu_text(g), &warm_hits_0, &warm_misses_0);
        }
    }
    ui_text_shape_stats(ui_gpu_text(g), &warm_hits_1, &warm_misses_1);
    uint64_t warm_reshapes = warm_misses_1 - warm_misses_0;
    uint64_t warm_hits = warm_hits_1 - warm_hits_0;
    bool cache_ok = (num_frames <= 1u) || (warm_reshapes == 0uLL && warm_hits >= (uint64_t)(num_frames - 1u) * 7uLL);

    uint32_t pw = (uint32_t)(W_PT * SCALE), ph = (uint32_t)(H_PT * SCALE);
    size_t nbytes = (size_t)pw * (size_t)ph * 4u;
    uint8_t *bgra = calloc(1u, nbytes);
    bool rd_ok = bgra && ui_gpu_read_pixels(g, bgra, nbytes) == nbytes;

    bool png_ok = true;
    if (png_path && png_path[0] != 0) {
        png_ok = ui_gpu_save_png(g, png_path);
    }

    size_t title_px   = rd_ok ? count_lit_bgra(bgra, pw, ph, 24.0f, 20.0f, 360.0f, 40.0f, SCALE) : 0u;
    size_t geo_px     = rd_ok ? count_lit_bgra(bgra, pw, ph, 24.0f, 64.0f, 180.0f, 30.0f, SCALE) : 0u;
    size_t file_px    = rd_ok ? count_lit_bgra(bgra, pw, ph, 36.0f, 110.0f, 220.0f, 36.0f, SCALE) : 0u;
    size_t fb_px      = rd_ok ? count_lit_bgra(bgra, pw, ph, 24.0f, 250.0f, 300.0f, 32.0f, SCALE) : 0u;
    size_t ttf_cjk_px = rd_ok ? count_lit_bgra(bgra, pw, ph, 24.0f, 218.0f, 140.0f, 28.0f, SCALE) : 0u;

    double rx = 0.0, ry = 0.0, sx = 0.0, sy = 0.0;
    double rest_ink  = rd_ok ? ink_centre_bgra(bgra, pw, ph, 176.0f, 170.0f, 168.0f, 24.0f, SCALE, &rx, &ry) : 0.0;
    double shift_ink = rd_ok ? ink_centre_bgra(bgra, pw, ph, 176.0f, 194.0f, 168.0f, 24.0f, SCALE, &sx, &sy) : 0.0;
    bool shift_ok = rest_ink > 80.0 && fabs(shift_ink - rest_ink) < 0.03 * rest_ink &&
                    fabs((sx - rx) - 0.5) < 0.08 && fabs((sy - ry) - 48.25) < 0.08;

    // Exercise DXGI_ERROR_DEVICE_REMOVED recovery hook live and verify rendering resumes cleanly!
    bool rec_ok = ui_gpu_recover_device_removed(g) && ui_gpu_device_removed_count(g) == 1uLL;
    if (rec_ok) {
        QuadInst rq = make_quad(0.0f, 0.0f, (float)W_PT, (float)H_PT, 20u, 200u, 40u, 0.0f);
        TextRun rtr = make_run(24.0f, 20.0f, 300.0f, 40.0f, off_title, len_title, 24u, 0u);
        ui_gpu_render(g, &rq, 1u, NULL, 0u, &rtr, 1u, (const uint8_t *)text, sizeof(text) - 1u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        if (ui_gpu_read_pixels(g, bgra, nbytes) == nbytes) {
            const uint8_t *p = px_at(bgra, pw, 400u, 400u);
            size_t post_txt = count_lit_bgra(bgra, pw, ph, 24.0f, 20.0f, 300.0f, 40.0f, SCALE);
            rec_ok = (p[1] > 180u && p[2] < 40u && post_txt > 200u);
        } else {
            rec_ok = false;
        }
    }

    uint64_t dbg_errs = ui_gpu_debug_error_count(g);
    bool is_warp = ui_gpu_is_warp(g);
    free(bgra);
    ui_gpu_destroy(g);

    bool ok = fam_ok && file_ok && !miss_ok && meas_ok && cache_ok && rd_ok && png_ok && dbg_errs == 0uLL &&
              title_px > 400u && geo_px > 150u && file_px > 150u && fb_px > 150u && ttf_cjk_px > 100u && shift_ok && rec_ok;
    printf("smoke_win[text,%s]: fam=%d file=%d miss=%d meas=%d(%.1f,%.1f,%.1f) user_meas=%d cache=%d(hits=%llu,reshapes=%llu) frames=%u avg_us=%llu title=%zu geo=%zu ttf=%zu ttf_cjk=%zu fb=%zu shift=%s(%.3f,%.3f) rec=%d d3d12_errs=%llu -> %s\n",
           is_warp ? "WARP" : "HW",
           fam_ok, file_ok, !miss_ok, meas_ok, w1, w2, w3, user_meas_ok, cache_ok,
           (unsigned long long)warm_hits, (unsigned long long)warm_reshapes, num_frames,
           (unsigned long long)(num_frames ? total_us / num_frames : 0uLL),
           title_px, geo_px, file_px, ttf_cjk_px, fb_px, shift_ok ? "ok" : "FAILED", sx - rx, sy - ry, rec_ok,
           (unsigned long long)dbg_errs, ok ? "ok" : "FAILED");
    return ok;
}

static bool test_zero_handle_leaks(bool prefer_warp) {
    // Warm up shared process-level COM/DXGI state on cycle 0, then verify 5 full cycles leak 0 handles.
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_HEADLESS, .hwnd = NULL, .prefer_warp = prefer_warp };
    for (int i = 0; i < 1; i++) {
        UiGpu *g = ui_gpu_create(&surf, 128u, 96u, 1.0f);
        if (!g) return false;
        QuadInst q = make_quad(0.0f, 0.0f, 128.0f, 96.0f, 40u, 80u, 120u, 0.0f);
        ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        ui_gpu_destroy(g);
    }

    DWORD h_before = 0u, h_after = 0u;
    GetProcessHandleCount(GetCurrentProcess(), &h_before);
    for (int cycle = 0; cycle < 5; cycle++) {
        UiGpu *g = ui_gpu_create(&surf, 257u, 193u, 1.0f);
        if (!g) return false;
        QuadInst q = make_quad(0.0f, 0.0f, 257.0f, 193.0f, 60u, 90u, 180u, 4.0f);
        static const char s[] = "leak check";
        TextRun tr = make_run(8.0f, 8.0f, 200.0f, 24.0f, 0u, (uint32_t)(sizeof(s) - 1u), 14u, 0u);
        ui_gpu_render(g, &q, 1u, NULL, 0u, &tr, 1u, (const uint8_t *)s, sizeof(s) - 1u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        uint8_t *buf = malloc(257u * 193u * 4u);
        if (buf) {
            (void)ui_gpu_read_pixels(g, buf, 257u * 193u * 4u);
            free(buf);
        }
        ui_gpu_destroy(g);
    }
    GetProcessHandleCount(GetCurrentProcess(), &h_after);
    int32_t delta = (int32_t)h_after - (int32_t)h_before;
    bool ok = (delta == 0);
    printf("smoke_win[leaks,%s]: handles_before=%lu handles_after=%lu delta=%d -> %s\n",
           prefer_warp ? "WARP" : "HW", (unsigned long)h_before, (unsigned long)h_after, delta, ok ? "ok" : "FAILED");
    return ok;
}

static bool test_dcomp_resize_zero_handle_leaks(bool prefer_warp) {
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_DCOMP, .hwnd = NULL, .prefer_warp = prefer_warp };
    UiGpu *g = ui_gpu_create(&surf, 320u, 200u, 1.0f);
    if (!g) {
        // Environments without a composition swapchain skip without failing headless rendering.
        printf("smoke_win[dcomp_resize,%s]: skipped (no composition swapchain)\n", prefer_warp ? "WARP" : "HW");
        return true;
    }
    bool is_warp = ui_gpu_is_warp(g);
    // Warm up 3 cycles (matching RING_COUNT) with render before resize so wait_gpu_idle drains
    // prior async DComp submissions and one-time swapchain/WARP handles settle before sampling.
    bool resize_ok = true;
    for (int i = 0; i < 3; i++) {
        uint32_t w = (i & 1) ? 320u : 400u;
        uint32_t h = (i & 1) ? 200u : 280u;
        (void)ui_gpu_render(g, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        resize_ok = ui_gpu_resize(g, w, h, 1.0f) && resize_ok;
        if (!resize_ok || ui_gpu_device_removed_count(g) != 0uLL) break;
    }
    DWORD h_before = 0u, h_after = 0u;
    if (!GetProcessHandleCount(GetCurrentProcess(), &h_before)) {
        fprintf(stderr, "smoke_win[dcomp_resize,%s]: GetProcessHandleCount(before) failed (err=%lu)\n",
                is_warp ? "WARP" : "HW", (unsigned long)GetLastError());
        ui_gpu_destroy(g);
        return false;
    }
    for (int i = 0; i < 6; i++) {
        uint32_t w = (i & 1) ? 400u : 320u;
        uint32_t h = (i & 1) ? 280u : 200u;
        (void)ui_gpu_render(g, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        resize_ok = ui_gpu_resize(g, w, h, 1.0f) && resize_ok;
        if (!resize_ok || ui_gpu_device_removed_count(g) != 0uLL) break;
    }
    if (!GetProcessHandleCount(GetCurrentProcess(), &h_after)) {
        fprintf(stderr, "smoke_win[dcomp_resize,%s]: GetProcessHandleCount(after) failed (err=%lu)\n",
                is_warp ? "WARP" : "HW", (unsigned long)GetLastError());
        ui_gpu_destroy(g);
        return false;
    }
    uint64_t dbg_errs = ui_gpu_debug_error_count(g);
    uint64_t dev_rem = ui_gpu_device_removed_count(g);
    int64_t delta = (int64_t)h_after - (int64_t)h_before;
    ui_gpu_destroy(g);
    bool ok = resize_ok && (delta <= 0) && (dbg_errs == 0uLL) && (dev_rem == 0uLL);
    printf("smoke_win[dcomp_resize,%s]: ok=%d handles_before=%lu handles_after=%lu delta=%lld d3d12_errs=%llu dev_rem=%llu -> %s\n",
           is_warp ? "WARP" : "HW", resize_ok, (unsigned long)h_before, (unsigned long)h_after,
           (long long)delta, (unsigned long long)dbg_errs, (unsigned long long)dev_rem, ok ? "ok" : "FAILED");
    return ok;
}

// 2-window shared-device + generation recovery test:
// 1) Open A and B concurrently on one shared UiWinShared; recover A -> verify A renders cleanly
//    on the new generation, then B automatically migrates to the new generation and renders cleanly.
// 2) Open C and D concurrently; recover C -> destroy D without rendering D again (verifying D's
//    old UiWinShared ref stays alive until D drops it, with zero UAF / zero cross-device fence
//    signaling), then render C and destroy C -> verify d3d12_errs == 0 and handles_delta == 0.
static bool test_two_window_shared_recovery(bool prefer_warp) {
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_HEADLESS, .hwnd = NULL, .prefer_warp = prefer_warp };
    const uint32_t W = 129u, H = 97u;
    const size_t nbytes = (size_t)W * (size_t)H * 4u;
    uint8_t *buf = calloc(1u, nbytes);
    if (!buf) return false;

    // Warm-up so initial DXGI/D3D12 thread-pool handles are stable before handle count measurement.
    UiGpu *warm = ui_gpu_create(&surf, 64u, 64u, 1.0f);
    if (!warm) { free(buf); return false; }
    ui_gpu_destroy(warm);

    DWORD h_before = 0u, h_after = 0u;
    GetProcessHandleCount(GetCurrentProcess(), &h_before);

    bool ok_a = false, ok_b = false, ok_cd = false;
    uint64_t dbg_errs = 0uLL;
    static const char lbl[] = "2-win";

    // Case 1: A recovers, then B renders and migrates.
    UiGpu *a = ui_gpu_create(&surf, W, H, 1.0f);
    UiGpu *b = ui_gpu_create(&surf, W, H, 1.0f);
    if (a && b) {
        QuadInst qa = make_quad(0.0f, 0.0f, (float)W, (float)H, 210u, 40u, 30u, 0.0f);
        QuadInst qb = make_quad(0.0f, 0.0f, (float)W, (float)H, 30u, 70u, 220u, 0.0f);
        TextRun tr = make_run(8.0f, 8.0f, 100.0f, 24.0f, 0u, (uint32_t)(sizeof(lbl) - 1u), 14u, 0u);
        ui_gpu_render(a, &qa, 1u, NULL, 0u, &tr, 1u, (const uint8_t *)lbl, sizeof(lbl) - 1u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        ui_gpu_render(b, &qb, 1u, NULL, 0u, &tr, 1u, (const uint8_t *)lbl, sizeof(lbl) - 1u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);

        // Recover A while B still holds the previous UiWinShared generation!
        if (ui_gpu_recover_device_removed(a)) {
            QuadInst qa2 = make_quad(0.0f, 0.0f, (float)W, (float)H, 30u, 210u, 60u, 0.0f);
            ui_gpu_render(a, &qa2, 1u, NULL, 0u, &tr, 1u, (const uint8_t *)lbl, sizeof(lbl) - 1u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
            if (ui_gpu_read_pixels(a, buf, nbytes) == nbytes) {
                const uint8_t *p = px_at(buf, W, 100u, 60u);
                ok_a = (p[1] > 190u && p[2] < 50u && count_lit_bgra(buf, W, H, 8.0f, 8.0f, 90.0f, 24.0f, 1.0f) > 20u);
            }
            // Now B renders: must detect the newer generation, migrate safely, and draw blue + text!
            ui_gpu_render(b, &qb, 1u, NULL, 0u, &tr, 1u, (const uint8_t *)lbl, sizeof(lbl) - 1u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
            if (ui_gpu_read_pixels(b, buf, nbytes) == nbytes) {
                const uint8_t *p = px_at(buf, W, 100u, 60u);
                ok_b = (p[0] > 190u && p[2] < 50u && ui_gpu_device_removed_count(b) == 1uLL);
            }
        }
        dbg_errs += ui_gpu_debug_error_count(a);
        dbg_errs += ui_gpu_debug_error_count(b);
    }
    ui_gpu_destroy(b);
    ui_gpu_destroy(a);

    // Case 2: C recovers, then D is destroyed directly without rendering again!
    UiGpu *c = ui_gpu_create(&surf, W, H, 1.0f);
    UiGpu *d = ui_gpu_create(&surf, W, H, 1.0f);
    if (c && d) {
        QuadInst qc = make_quad(0.0f, 0.0f, (float)W, (float)H, 220u, 180u, 30u, 0.0f);
        ui_gpu_render(c, &qc, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        ui_gpu_render(d, &qc, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
        bool c_rec = ui_gpu_recover_device_removed(c);
        dbg_errs += ui_gpu_debug_error_count(d);
        ui_gpu_destroy(d); // Drops last ref on old generation while C uses the new generation!
        d = NULL;
        if (c_rec) {
            ui_gpu_render(c, &qc, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
            if (ui_gpu_read_pixels(c, buf, nbytes) == nbytes) {
                const uint8_t *p = px_at(buf, W, 64u, 48u);
                ok_cd = (p[2] > 200u && p[1] > 160u && p[0] < 50u);
            }
        }
        dbg_errs += ui_gpu_debug_error_count(c);
    }
    ui_gpu_destroy(d);
    ui_gpu_destroy(c);

    GetProcessHandleCount(GetCurrentProcess(), &h_after);
    int32_t delta = (int32_t)h_after - (int32_t)h_before;
    free(buf);

    bool ok = ok_a && ok_b && ok_cd && dbg_errs == 0uLL && delta == 0;
    printf("smoke_win[2win_rec,%s]: a=%d b=%d cd=%d d3d12_errs=%llu handles_delta=%d -> %s\n",
           prefer_warp ? "WARP" : "HW", ok_a, ok_b, ok_cd, (unsigned long long)dbg_errs, delta,
           ok ? "ok" : "FAILED");
    return ok;
}

// -----------------------------------------------------------------------------
// Unicode UTF-8 PNG export test (verifies MultiByteToWideChar + _wfopen_s)
// -----------------------------------------------------------------------------
static bool test_unicode_png_path(bool prefer_warp) {
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_HEADLESS, .hwnd = NULL, .prefer_warp = prefer_warp };
    UiGpu *g = ui_gpu_create(&surf, 64u, 48u, 1.0f);
    if (!g) return false;
    QuadInst q = make_quad(0.0f, 0.0f, 64.0f, 48.0f, 40u, 150u, 220u, 4.0f);
    (void)ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);

    wchar_t wtmp[MAX_PATH] = { 0 };
    wchar_t wpath[MAX_PATH] = { 0 };
    char utf8_path[MAX_PATH * 4] = { 0 };
    bool save_ok = false;
    bool sig_ok = false;
    DWORD wtn = GetTempPathW(MAX_PATH, wtmp);
    if (wtn > 0u && wtn < MAX_PATH) {
        int wn = swprintf(wpath, MAX_PATH, L"%lsblood_smoke_caf\x00E9_shot_%lu_%d.png",
                          wtmp, (unsigned long)GetCurrentProcessId(), prefer_warp ? 1 : 0);
        if (wn > 0 && wn < MAX_PATH) {
            int u8n = WideCharToMultiByte(CP_UTF8, 0u, wpath, -1, utf8_path, (int)sizeof(utf8_path), NULL, NULL);
            if (u8n > 1) {
                save_ok = ui_gpu_save_png(g, utf8_path);
                if (save_ok) {
                    FILE *pf = NULL;
                    if (_wfopen_s(&pf, wpath, L"rb") == 0 && pf != NULL) {
                        uint8_t sig[8] = { 0 };
                        static const uint8_t want_sig[8] = { 0x89u, 'P', 'N', 'G', '\r', '\n', 0x1Au, '\n' };
                        sig_ok = (fread(sig, 1u, 8u, pf) == 8u) && (memcmp(sig, want_sig, 8u) == 0);
                        (void)fclose(pf);
                    }
                }
                (void)DeleteFileW(wpath);
            }
        }
    }
    // Invalid UTF-8 path must fail closed rather than silently writing replacement characters.
    bool bad_utf8_rejected = !ui_gpu_save_png(g, "\xFF\xFE_invalid.png");
    uint64_t errs = ui_gpu_debug_error_count(g);
    bool is_warp = ui_gpu_is_warp(g);
    ui_gpu_destroy(g);

    bool ok = save_ok && sig_ok && bad_utf8_rejected && (errs == 0uLL);
    printf("smoke_win[unicode_png,%s]: save=%d sig=%d bad_utf8=%d d3d12_errs=%llu -> %s\n",
           is_warp ? "WARP" : "HW", save_ok, sig_ok, bad_utf8_rejected,
           (unsigned long long)errs, ok ? "ok" : "FAILED");
    return ok;
}

#ifdef UI_WIN_TEST
void ui_gpu_test_force_recover_fail(bool enable);

static bool test_tdr_backoff(void) {
    UiWinSurface surf = { .kind = UI_WIN_SURFACE_HEADLESS, .hwnd = NULL, .prefer_warp = true };
    UiGpu *g = ui_gpu_create(&surf, 64u, 64u, 1.0f);
    if (!g) return false;
    QuadInst q = make_quad(0.0f, 0.0f, 64.0f, 64.0f, 30u, 210u, 60u, 0.0f);

    ui_gpu_test_force_recover_fail(true);
    bool f1 = !ui_gpu_recover_device_removed(g);
    uint64_t bo1 = ui_gpu_recover_backoff_us(g);
    uint64_t cnt1 = ui_gpu_device_removed_count(g);
    // Immediate retries during the 50 ms backoff window must not spin device recovery!
    for (int i = 0; i < 5; i++) {
        (void)ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
    }
    uint64_t cnt1_after = ui_gpu_device_removed_count(g);

    // Wait past 50 ms -> next render retries once and doubles backoff to 100 ms.
    Sleep(60u);
    (void)ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
    uint64_t bo2 = ui_gpu_recover_backoff_us(g);
    uint64_t cnt2 = ui_gpu_device_removed_count(g);
    for (int i = 0; i < 5; i++) {
        (void)ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
    }
    uint64_t cnt2_after = ui_gpu_device_removed_count(g);

    // Clear fault, wait past 100 ms -> recovery succeeds, backoff stays armed for <4 healthy
    // presents and resets to 0 once 4 consecutive healthy frames complete!
    ui_gpu_test_force_recover_fail(false);
    Sleep(115u);
    (void)ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
    uint64_t bo_after_1 = ui_gpu_recover_backoff_us(g);
    for (int i = 0; i < 3; i++) {
        (void)ui_gpu_render(g, &q, 1u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, NULL, 0u, 0.0f, 0u);
    }
    uint64_t bo_rec = ui_gpu_recover_backoff_us(g);
    uint8_t px[64u * 64u * 4u];
    bool rd = ui_gpu_read_pixels(g, px, sizeof(px)) == sizeof(px);
    const uint8_t *c = px_at(px, 64u, 32u, 32u);
    bool green = rd && c[1] > 190u && c[2] < 50u;
    uint64_t errs = ui_gpu_debug_error_count(g);
    ui_gpu_destroy(g);

    bool ok = f1 && bo1 == 50000uLL && cnt1 == 1uLL && cnt1_after == 1uLL
           && bo2 == 100000uLL && cnt2 == 2uLL && cnt2_after == 2uLL
           && bo_after_1 == 100000uLL && bo_rec == 0uLL && green && errs == 0uLL;
    printf("smoke_win[tdr_backoff]: bo1=%llu bo2=%llu bo_rec=%llu bo1st=%llu cnts=%llu/%llu/%llu green=%d d3d12_errs=%llu -> %s\n",
           (unsigned long long)bo1, (unsigned long long)bo2, (unsigned long long)bo_rec,
           (unsigned long long)bo_after_1,
           (unsigned long long)cnt1_after, (unsigned long long)cnt2_after, (unsigned long long)cnt2,
           green, (unsigned long long)errs, ok ? "ok" : "FAILED");
    return ok;
}
#endif

int main(int argc, char **argv) {
    bool headless_render = false;
    bool run_warp = true;
    bool run_hw = true;
    bool enable_debug = false;
    const char *png_path = NULL;
    uint32_t frames = 60u;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--headless-render") == 0) {
            headless_render = true;
            if (i + 1 < argc && argv[i + 1][0] != '-') {
                png_path = argv[++i];
            }
        } else if (strcmp(argv[i], "--warp") == 0) {
            run_warp = true; run_hw = false;
        } else if (strcmp(argv[i], "--hw") == 0) {
            run_hw = true; run_warp = false;
        } else if (strcmp(argv[i], "--both") == 0) {
            run_hw = true; run_warp = true;
        } else if (strcmp(argv[i], "--debug") == 0) {
            enable_debug = true;
        } else if (strcmp(argv[i], "--png") == 0 && i + 1 < argc) {
            png_path = argv[++i];
        } else if (strcmp(argv[i], "--frames") == 0 && i + 1 < argc) {
            frames = (uint32_t)strtoul(argv[++i], NULL, 10);
            if (frames == 0u) frames = 1u;
        }
    }
    if (!headless_render) {
        fprintf(stderr, "usage: smoke_win --headless-render [out.png] [--warp|--hw|--both] [--debug] [--frames N]\n");
        return 2;
    }
    if (enable_debug) {
        (void)SetEnvironmentVariableA("BLOOD_UI_D3D12_DEBUG", "1");
    }

    (void)CoInitializeEx(NULL, COINIT_MULTITHREADED);
    bool all_ok = true;
    if (run_warp) {
        all_ok = test_odd_width_257x193(true) && all_ok;
        all_ok = test_text_shift_and_multiframe(true, png_path, frames) && all_ok;
        all_ok = test_unicode_png_path(true) && all_ok;
        all_ok = test_two_window_shared_recovery(true) && all_ok;
#ifdef UI_WIN_TEST
        all_ok = test_tdr_backoff() && all_ok;
#endif
        all_ok = test_zero_handle_leaks(true) && all_ok;
        all_ok = test_dcomp_resize_zero_handle_leaks(true) && all_ok;
    }
    if (run_hw) {
        all_ok = test_odd_width_257x193(false) && all_ok;
        all_ok = test_text_shift_and_multiframe(false, run_warp ? NULL : png_path, frames) && all_ok;
        all_ok = test_unicode_png_path(false) && all_ok;
        all_ok = test_two_window_shared_recovery(false) && all_ok;
        all_ok = test_zero_handle_leaks(false) && all_ok;
        all_ok = test_dcomp_resize_zero_handle_leaks(false) && all_ok;
    }
    CoUninitialize();
    printf("smoke_win: overall -> %s\n", all_ok ? "ok" : "FAILED");
    return all_ok ? 0 : 1;
}