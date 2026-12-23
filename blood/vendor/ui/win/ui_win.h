// Internal C interface for Blood's owned Windows D3D12 + DirectWrite renderer (pkg/ui/win/).
// Shared between d3d12_win.c, text_win.c, smoke_win.c, and the Win32/DComp shell (shell_win.c).
#pragma once
#include "../ui_host_abi.h"
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __cplusplus
extern "C" {
#endif

// TextRun.face slots 0..3 are system sans (regular/medium/semibold/bold), 4 mono, 5 light sans,
// 6 tabular-digits mono, 7 internal Windows icon font (lowered IconRuns); UI_FACE_USER..UI_FACE_SLOTS-1 are app-registered faces.
#define UI_FACE_MONO         4u
#define UI_FACE_LIGHT        5u
#define UI_FACE_TABULAR_MONO 6u
#define UI_FACE_ICON         7u
#define UI_FACE_USER         16u
#define UI_FACE_SLOTS        256u
static inline uint32_t ui_win_sanitize_caller_face(uint32_t face) {
    if (face > UI_FACE_TABULAR_MONO && face < UI_FACE_USER) return 0u;
    return face < UI_FACE_SLOTS ? face : 0u;
}
// TextRun.align: bits 0..1 horizontal align (0..2), bits 4..5 backdrop polarity, bit 7 overlay.
#ifndef UI_RUN_ON_LIGHT
#define UI_RUN_ON_LIGHT      0x10u
#endif
#ifndef UI_RUN_ON_DARK
#define UI_RUN_ON_DARK       0x20u
#endif
#define UI_RUN_OVERLAY       0x80u
// QuadInst.flags, ImageInst.flags, TriInst.meta[1], and StrokeInst.meta[2] overlay bit.
#define UI_FLAG_OVERLAY      4u
#define UI_ATLAS_DIM         2048u
#ifndef UI_NO_CLIP
#define UI_NO_CLIP           0xFFFFFFFFu
#endif

// Portable IEEE-754 binary16 packers avoiding compiler-rt __truncsfhf2 libcalls on Windows MSVC.
static inline uint16_t ui_f32_to_f16_bits(float f) {
    uint32_t u = 0u;
    memcpy(&u, &f, 4u);
    uint32_t sign = (u >> 16) & 0x8000u;
    uint32_t exp  = (u >> 23) & 0xFFu;
    uint32_t mant = u & 0x7FFFFFu;
    if (exp == 0xFFu) return (uint16_t)(sign | 0x7C00u | (mant ? 0x0200u : 0u));
    int32_t new_exp = (int32_t)exp - 127 + 15;
    if (new_exp >= 31) return (uint16_t)(sign | 0x7C00u);
    if (new_exp <= 0) {
        if (new_exp < -10) return (uint16_t)sign;
        mant |= 0x800000u;
        uint32_t shift = (uint32_t)(14 - new_exp);
        uint32_t round_bit = 1u << (shift - 1u);
        return (uint16_t)(sign | ((mant + round_bit) >> shift));
    }
    uint32_t h = sign | ((uint32_t)new_exp << 10) | (mant >> 13);
    if ((mant & 0x1000u) != 0u && ((mant & 0x0FFFu) != 0u || (h & 1u) != 0u)) h++;
    return (uint16_t)h;
}

static inline blood_f16x2 ui_f16x2(float a, float b) {
    uint16_t bits[2] = { ui_f32_to_f16_bits(a), ui_f32_to_f16_bits(b) };
    blood_f16x2 out;
    memcpy(&out, bits, sizeof(out));
    return out;
}

static inline blood_f16x4 ui_f16x4(float a, float b, float c, float d) {
    uint16_t bits[4] = {
        ui_f32_to_f16_bits(a), ui_f32_to_f16_bits(b),
        ui_f32_to_f16_bits(c), ui_f32_to_f16_bits(d)
    };
    blood_f16x4 out;
    memcpy(&out, bits, sizeof(out));
    return out;
}

static inline float ui_win_srgb_to_lin(uint8_t c) {
    float s = (float)c / 255.0f;
    return s <= 0.04045f ? s / 12.92f : powf((s + 0.055f) / 1.055f, 2.4f);
}

// -----------------------------------------------------------------------------
// DirectWrite R8 2048x2048 grayscale 1x1 subpixel glyph atlas (text_win.c)
// -----------------------------------------------------------------------------
typedef struct UiText UiText;

UiText        *ui_text_create(float scale);
void           ui_text_destroy(UiText *t);
void           ui_text_set_scale(UiText *t, float scale);
void           ui_text_begin_frame(UiText *t);
bool           ui_text_register_face(UiText *t, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight);
bool           ui_text_has_icon_face(const UiText *t);
uint32_t       ui_text_shape(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips
);
uint32_t       ui_text_shape_band(
    UiText *t,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    bool overlay, uint32_t want_band,
    GlyphInst *out, uint32_t start, uint32_t cap,
    ClipRect *clips, uint32_t *clip_count, uint32_t clip_cap, uint32_t frame_clips
);
bool           ui_text_take_dirty(UiText *t, uint32_t *y0, uint32_t *y1);
const uint8_t *ui_text_atlas(const UiText *t);
// Forces the entire atlas dirty (e.g., after D3D12 device-removed recovery rebuilds the GPU atlas).
void           ui_text_mark_all_dirty(UiText *t);
// Restores a dirty row span [y0, y1) when an atlas upload command list aborts before submission.
void           ui_text_mark_dirty_range(UiText *t, uint32_t y0, uint32_t y1);
float          ui_text_measure(
    UiText *t, float scale,
    const uint8_t *text, uint64_t text_len,
    float size_pt, uint32_t weight,
    const uint8_t *family, uint64_t family_len
);
// out[0..4] = ascent, descent (positive), leading, cap height in points.
bool           ui_text_font_metrics(UiText *t, float size_pt, uint32_t face, float out[4]);
// Returns cumulative shaped-glyph cache hits and misses (reshapes).
void           ui_text_shape_stats(const UiText *t, uint64_t *hits, uint64_t *misses);

// -----------------------------------------------------------------------------
// Owned D3D12 renderer (d3d12_win.c): headless offscreen RT + swapchain hooks
// -----------------------------------------------------------------------------
typedef enum UiWinSurfaceKind {
    UI_WIN_SURFACE_HEADLESS = 0, // Offscreen B8G8R8A8_UNORM_SRGB render target + readback
    UI_WIN_SURFACE_DCOMP    = 1, // SwapChainForComposition (premultiplied alpha, ready for DirectComposition)
    UI_WIN_SURFACE_HWND     = 2  // SwapChainForHwnd (flip-discard)
} UiWinSurfaceKind;

typedef struct UiWinSurface {
    UiWinSurfaceKind kind;
    void            *hwnd;        // HWND when kind == UI_WIN_SURFACE_HWND
    bool             prefer_warp; // Force WARP software rasterizer (deterministic headless CI)
} UiWinSurface;

typedef struct UiGpu UiGpu;

UiGpu   *ui_gpu_create(const UiWinSurface *surf, uint32_t width_pt, uint32_t height_pt, float scale);
void     ui_gpu_destroy(UiGpu *g);
bool     ui_gpu_resize(UiGpu *g, uint32_t width_pt, uint32_t height_pt, float scale);
uint64_t ui_gpu_pending_fence(UiGpu *g, uint64_t token);
// Renders one full frame (quads, vibrancy, tris, images, strokes, text) and returns encode+submit us.
// Marks the leading `count` TextRuns of the next ui_gpu_render call as lowered icon runs:
// caller runs [count..run_count) are shaped first (preserving MAX_GLYPHS priority), while
// lowered icon glyphs still draw before caller glyphs within each layer and draw band.
void     ui_gpu_set_icon_run_prefix(UiGpu *g, uint32_t count);
uint64_t ui_gpu_render(
    UiGpu *g,
    const QuadInst *quads, uint32_t quad_count,
    const TriInst *tris, uint32_t tri_count,
    const TextRun *runs, uint32_t run_count,
    const uint8_t *text_bytes, uint64_t text_len,
    const StrokeInst *strokes, uint32_t stroke_count,
    const ImageInst *images, uint32_t image_count,
    const ClipRect *clips, uint32_t clip_count,
    float sidebar_w_pt,
    uint64_t flags
);
bool     ui_gpu_register_face(UiGpu *g, uint32_t face, const uint8_t *spec, uint64_t spec_len, uint32_t weight);
uint32_t ui_gpu_upload_image(UiGpu *g, uint32_t image, const uint8_t *rgba, uint64_t len, uint32_t w, uint32_t h);
void     ui_gpu_release_image(UiGpu *g, uint32_t image);
bool     ui_gpu_upload_external_pixels(
    UiGpu *g, uint32_t slot,
    const uint8_t *pixels, uint64_t pixels_len,
    uint32_t w, uint32_t h, uint32_t row_bytes, uint32_t order
);
bool     ui_gpu_clear_external_texture(UiGpu *g, uint32_t slot);
UiText  *ui_gpu_text(UiGpu *g);
// Pixel size query & offscreen readback: dst == NULL || dst_cap == 0 returns ((px_w << 32) | px_h)
// (even on a live windowed surface before offscreen render); otherwise copies tight BGRA8 rows
// (px_w * 4 bytes/row) and returns bytes written.
uint64_t ui_gpu_read_pixels(UiGpu *g, uint8_t *dst, uint64_t dst_cap);
bool     ui_gpu_save_png(UiGpu *g, const char *path);
// DirectComposition hook: returns IDXGISwapChain3* (opaque void*) and monotonic generation.
void    *ui_gpu_swapchain(UiGpu *g);
uint64_t ui_gpu_swapchain_gen(const UiGpu *g);
// Diagnostics & DXGI_ERROR_DEVICE_REMOVED recovery hook.
bool     ui_gpu_is_warp(const UiGpu *g);
uint64_t ui_gpu_device_removed_count(const UiGpu *g);
uint64_t ui_gpu_recover_backoff_us(const UiGpu *g);
bool     ui_gpu_recover_device_removed(UiGpu *g);
// Drains ID3D12InfoQueue (when BLOOD_UI_D3D12_DEBUG=1 is active), logs any messages to stderr,
// and returns the number of Error/Corruption/Warning messages observed.
uint64_t ui_gpu_debug_error_count(const UiGpu *g);


// -----------------------------------------------------------------------------
// Windows capability mask & internal Win32 shell / UIA / IME / Clipboard hooks
// (UI_CAP_GLASS stays unset until D3D12 implements per-quad QUAD_FROST blur.)
// -----------------------------------------------------------------------------
#define UI_CAP_WIN_ALL (        \
    UI_CAP_TRIS               | \
    UI_CAP_HOTKEYS            | \
    UI_CAP_EXTERNAL_TEX       | \
    UI_CAP_UI_SCALE           | \
    UI_CAP_PANEL_ORIGIN       | \
    UI_CAP_LAYER_OVERLAY      | \
    UI_CAP_SCREEN_SHARE_PRIV  | \
    UI_CAP_A11Y               | \
    UI_CAP_IME                  \
)

typedef enum UiWinCursor {
    UI_WIN_CURSOR_ARROW       = 0,
    UI_WIN_CURSOR_IBEAM       = 1,
    UI_WIN_CURSOR_HAND        = 2,
    UI_WIN_CURSOR_SIZE_WE     = 3,
    UI_WIN_CURSOR_SIZE_NS     = 4,
    UI_WIN_CURSOR_WAIT        = 5,
    UI_WIN_CURSOR_CROSS       = 6,
    UI_WIN_CURSOR_NOT_ALLOWED = 7
} UiWinCursor;

// Posts a zero-polling wake signal (PostMessageW(hwnd, WM_APP + 1, 0, 0) + wake event)
// to wake a UI thread blocked in blood_ui_poll / MsgWaitForMultipleObjectsEx.
uint64_t ui_win_post_wake(uint64_t host);
// Sets the window's active Win32 cursor shape (applied on WM_SETCURSOR).
uint64_t ui_win_set_cursor(uint64_t host, uint32_t cursor);
// Clamps outer window rect (x, y, w, h) into [work_l, work_r) x [work_t, work_b) using int64
// arithmetic. Returns false on NULL outputs or non-positive/inverted dimensions.
bool     ui_win_clamp_rect_to_work(
    int32_t *x, int32_t *y, int32_t *w, int32_t *h,
    int32_t work_l, int32_t work_t, int32_t work_r, int32_t work_b
);
// Maps a Win32 VK_* virtual-key code to a UI_KEY_* wire code (else 0).
int32_t  ui_win_vk_to_key(uint32_t vk);
// Returns UI_MOD_REPEAT when WM_KEYDOWN/WM_CHAR lParam has bit 30 (previous state down) set
// and bit 31 (transition state / released) clear; 0 otherwise.
uint32_t ui_win_repeat_mod(uint64_t lparam_bits);
// Returns whether WM_CHAR / WM_UNICHAR should emit text for the current modifier/AltGr state.
bool     ui_win_should_accept_char(uint32_t mods, bool is_altgr);
// Decodes one WM_CHAR UTF-16 code unit with surrogate-pair assembly across calls.
// Returns the decoded Unicode scalar (>= 0x20, != 0x7F, outside private function-key range) or 0.
uint32_t ui_win_decode_wm_char(uint16_t *pending_high, uint32_t wparam);
// How pump_win_messages routes a WM_KEYDOWN(VK_SPACE) after peeking ToUnicodeEx(0x4u).
typedef enum UiWinSpaceAction {
    UI_WIN_SPACE_PASS           = 0,
    UI_WIN_SPACE_SKIP_TRANSLATE = 1,
    UI_WIN_SPACE_SKIP_DISPATCH  = 2,
} UiWinSpaceAction;
UiWinSpaceAction ui_win_classify_space_key(uint32_t mods, bool altgr, bool kbd_ok, int rc, const uint16_t *wbuf, int wbuf_len);
// Win32 UTF-8 <-> UTF-16 clipboard helpers (CF_UNICODETEXT), owned by host's HWND when windowed.
bool     ui_win_clipboard_set_utf8(uint64_t host, const uint8_t *utf8, uint64_t len);
uint64_t ui_win_clipboard_get_utf8(uint64_t host, uint8_t *out, uint64_t out_cap);
// Returns D3D12 debug info-queue error count for a live window host (0 when debug layer inactive).
uint64_t ui_win_debug_error_count(uint64_t host);
// Creates an AddRef'd IRawElementProviderSimple* for a live host's UIA root (caller must Release).
void    *ui_win_a11y_root_for_host(uint64_t host);
// Returns the live Win32 HWND (opaque void*) for internal shell tests, or NULL when headless.
void    *ui_win_hwnd_for_host(uint64_t host);

// -----------------------------------------------------------------------------
// C23 UI Automation provider (uia_win.c)
// -----------------------------------------------------------------------------
typedef struct UiWinA11y UiWinA11y;
// Invoked while holding UiWinA11y's shared SRWLock so ui_win_a11y_destroy drains in-flight
// callbacks before teardown frees ctx. Must be non-blocking and never re-enter ui_win_a11y_*.
typedef void (*UiWinA11yActionFn)(void *ctx, uint32_t action, uint64_t node_id);

UiWinA11y *ui_win_a11y_create(const char *title_utf8, UiWinA11yActionFn on_action, void *action_ctx);
void       ui_win_a11y_set_hwnd(UiWinA11y *a, void *hwnd);
void       ui_win_a11y_set_scale(UiWinA11y *a, float dpi_scale, float ui_scale);
// When focus_changed is true, updates focus to focus_id (or clears on 0 / unknown ID).
// When focus_changed is false, preserves existing focus unless the focused node was removed.
bool       ui_win_a11y_update(
    UiWinA11y *a,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, bool focus_changed
);
// Returns true only when UiaRaiseNotificationEvent actually succeeds (false when detached,
// headless/no HWND, empty, or no UIA client is listening).
bool       ui_win_a11y_announce(UiWinA11y *a, const uint8_t *text, uint64_t text_len, bool polite);
// Handles WM_GETOBJECT (lParam == UiaRootObjectId) via dynamically loaded UiaReturnRawElementProvider.
intptr_t   ui_win_a11y_handle_get_object(UiWinA11y *a, void *hwnd, uintptr_t wparam, intptr_t lparam);
// Creates an AddRef'd IRawElementProviderSimple* for the window root (caller must Release).
void      *ui_win_a11y_create_root_provider(UiWinA11y *a);
// Detaches the HWND + action callback and drops the shell's owning reference.
void       ui_win_a11y_destroy(UiWinA11y *a);

#ifdef __cplusplus
}
#endif
