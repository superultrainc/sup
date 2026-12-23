// Native Windows desktop shell for Blood UI (pkg/ui/win/shell_win.c):
// Implements all 59 blood_ui_* host functions from pkg/ui/ui_host_abi.h backed by:
// - pkg/ui/ui_host_table.h (Win32 SRWLOCK + CONDITION_VARIABLE 16-slot ABA-safe handle table)
// - pkg/ui/ui_ime.h (RFC-3629 UTF-8 clamping + UiImeCommitQueue FIFO)
// - pkg/ui/win/d3d12_win.c (owned D3D12 renderer + offline signed DXIL)
// - pkg/ui/win/text_win.c (DirectWrite R8 2048x2048 subpixel glyph atlas)
// - pkg/ui/win/uia_win.c (C23 UI Automation COM provider)
// - DirectComposition (tear-free SwapChainForComposition + DWM Mica/Acrylic & immersive dark mode)
// - Per-Monitor V2 DPI, IMM32 IME, Win32 keyboard/mouse/scroll/cursor/clipboard/hotkeys,
//   and zero-polling MsgWaitForMultipleObjectsEx + PostMessageW(WM_APP + 1) wake.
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
#include <dwmapi.h>
#include <imm.h>
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../ui_host_abi.h"
#include "../ui_host_table.h"
#include "../ui_shell_core.h"
#include "../ui_ime.h"
#include "../ui_inbox.h"
#include "../ui_clips.h"
#include "ui_win.h"

// -----------------------------------------------------------------------------
// Constants & fallback SDK definitions
// -----------------------------------------------------------------------------
#define EV_TICK           1u
#define EV_RESIZE         2u
#define EV_MOVE           3u
#define EV_DOWN           4u
#define EV_UP             5u
#define EV_SCROLL         6u
#define EV_KEY            7u
#define EV_TEXT           8u
#define EV_MENU           9u
#define EV_QUIT           10u

_Static_assert(EV_TICK == UI_INBOX_EV_TICK, "EV_TICK must match UI_INBOX_EV_TICK");
_Static_assert(EV_RESIZE == UI_INBOX_EV_RESIZE, "EV_RESIZE must match UI_INBOX_EV_RESIZE");
_Static_assert(EV_MOVE == UI_INBOX_EV_MOVE, "EV_MOVE must match UI_INBOX_EV_MOVE");
_Static_assert(EV_DOWN == UI_INBOX_EV_DOWN, "EV_DOWN must match UI_INBOX_EV_DOWN");
_Static_assert(EV_UP == UI_INBOX_EV_UP, "EV_UP must match UI_INBOX_EV_UP");
_Static_assert(EV_SCROLL == UI_INBOX_EV_SCROLL, "EV_SCROLL must match UI_INBOX_EV_SCROLL");
_Static_assert(EV_KEY == UI_INBOX_EV_KEY, "EV_KEY must match UI_INBOX_EV_KEY");
_Static_assert(EV_TEXT == UI_INBOX_EV_TEXT, "EV_TEXT must match UI_INBOX_EV_TEXT");
_Static_assert(EV_QUIT == UI_INBOX_EV_QUIT, "EV_QUIT must match UI_INBOX_EV_QUIT");

#define INBOX_CAP         256u
#define MAX_HOTKEYS       16u
#define BENCH_MAX         4096u
#define TICK_NS           8333333uLL // ~120 Hz pacing while animating
#define WM_APP_WAKE       (WM_APP + 1u)

#ifndef DWMWA_USE_IMMERSIVE_DARK_MODE
#define DWMWA_USE_IMMERSIVE_DARK_MODE 20
#endif
#ifndef DWMWA_SYSTEMBACKDROP_TYPE
#define DWMWA_SYSTEMBACKDROP_TYPE     38
#endif
#ifndef DWMSBT_NONE
#define DWMSBT_NONE                   1
#define DWMSBT_MAINWINDOW             2
#endif
#ifndef WDA_NONE
#define WDA_NONE                      0x00000000u
#endif
#ifndef WDA_EXCLUDEFROMCAPTURE
#define WDA_EXCLUDEFROMCAPTURE        0x00000011u
#endif
#ifndef MOD_NOREPEAT
#define MOD_NOREPEAT                  0x4000u
#endif
#ifndef UNICODE_NOCHAR
#define UNICODE_NOCHAR                0xFFFFu
#endif
#ifndef IS_HIGH_SURROGATE
#define IS_HIGH_SURROGATE(wch)        (((wch) >= 0xD800u) && ((wch) <= 0xDBFFu))
#endif
#ifndef IS_LOW_SURROGATE
#define IS_LOW_SURROGATE(wch)         (((wch) >= 0xDC00u) && ((wch) <= 0xDFFFu))
#endif

static inline int win_lparam_x(LPARAM lp) { return (int)(short)(uint16_t)(lp & 0xFFFFu); }
static inline int win_lparam_y(LPARAM lp) { return (int)(short)(uint16_t)((lp >> 16) & 0xFFFFu); }

// -----------------------------------------------------------------------------
// Pure C23 DirectComposition COM vtables (exact x86_64-pc-windows-msvc layout)
// -----------------------------------------------------------------------------
typedef struct BloodDCompDevice BloodDCompDevice;
typedef struct BloodDCompTarget BloodDCompTarget;
typedef struct BloodDCompVisual BloodDCompVisual;

typedef struct BloodDCompDeviceVtbl {
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(BloodDCompDevice *, REFIID, void **);
    ULONG   (STDMETHODCALLTYPE *AddRef)(BloodDCompDevice *);
    ULONG   (STDMETHODCALLTYPE *Release)(BloodDCompDevice *);
    HRESULT (STDMETHODCALLTYPE *Commit)(BloodDCompDevice *);
    HRESULT (STDMETHODCALLTYPE *WaitForCommitCompletion)(BloodDCompDevice *);
    HRESULT (STDMETHODCALLTYPE *GetFrameStatistics)(BloodDCompDevice *, void *);
    HRESULT (STDMETHODCALLTYPE *CreateTargetForHwnd)(BloodDCompDevice *, HWND, BOOL, BloodDCompTarget **);
    HRESULT (STDMETHODCALLTYPE *CreateVisual)(BloodDCompDevice *, BloodDCompVisual **);
} BloodDCompDeviceVtbl;

struct BloodDCompDevice {
    const BloodDCompDeviceVtbl *lpVtbl;
};

typedef struct BloodDCompTargetVtbl {
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(BloodDCompTarget *, REFIID, void **);
    ULONG   (STDMETHODCALLTYPE *AddRef)(BloodDCompTarget *);
    ULONG   (STDMETHODCALLTYPE *Release)(BloodDCompTarget *);
    HRESULT (STDMETHODCALLTYPE *SetRoot)(BloodDCompTarget *, BloodDCompVisual *);
} BloodDCompTargetVtbl;

struct BloodDCompTarget {
    const BloodDCompTargetVtbl *lpVtbl;
};

typedef struct BloodDCompVisualVtbl {
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(BloodDCompVisual *, REFIID, void **);
    ULONG   (STDMETHODCALLTYPE *AddRef)(BloodDCompVisual *);
    ULONG   (STDMETHODCALLTYPE *Release)(BloodDCompVisual *);
    void   *slot3_set_offset_x_0;
    void   *slot4_set_offset_x_1;
    void   *slot5_set_offset_y_0;
    void   *slot6_set_offset_y_1;
    void   *slot7_set_transform_0;
    void   *slot8_set_transform_1;
    void   *slot9_set_transform_parent;
    void   *slot10_set_effect;
    void   *slot11_set_interp_mode;
    void   *slot12_set_border_mode;
    void   *slot13_set_clip_0;
    void   *slot14_set_clip_1;
    HRESULT (STDMETHODCALLTYPE *SetContent)(BloodDCompVisual *, IUnknown *);
} BloodDCompVisualVtbl;

struct BloodDCompVisual {
    const BloodDCompVisualVtbl *lpVtbl;
};

_Static_assert(offsetof(BloodDCompDeviceVtbl, Commit) == 3u * sizeof(void *), "IDCompositionDevice::Commit slot");
_Static_assert(offsetof(BloodDCompDeviceVtbl, CreateTargetForHwnd) == 6u * sizeof(void *), "IDCompositionDevice::CreateTargetForHwnd slot");
_Static_assert(offsetof(BloodDCompDeviceVtbl, CreateVisual) == 7u * sizeof(void *), "IDCompositionDevice::CreateVisual slot");
_Static_assert(offsetof(BloodDCompTargetVtbl, SetRoot) == 3u * sizeof(void *), "IDCompositionTarget::SetRoot slot");
_Static_assert(offsetof(BloodDCompVisualVtbl, SetContent) == 15u * sizeof(void *), "IDCompositionVisual::SetContent slot");

static const GUID DCOMP_IID_Device =
    { 0xC37EA93Au, 0xE7AAu, 0x450Du, { 0xB1u, 0x6Fu, 0x97u, 0x46u, 0xCBu, 0x04u, 0x07u, 0xF3u } };

STDAPI DCompositionCreateDevice(IUnknown *dxgiDevice, REFIID iid, void **dcompositionDevice);

// -----------------------------------------------------------------------------
// Optional dynamic DPI & Shcore helpers (graceful on older Windows builds)
// -----------------------------------------------------------------------------
typedef HRESULT (WINAPI *PFN_GetDpiForMonitor)(HMONITOR, int, UINT *, UINT *);

static INIT_ONCE            g_win_init_once = INIT_ONCE_STATIC_INIT;
static INIT_ONCE            g_qpc_once = INIT_ONCE_STATIC_INIT;
static PFN_GetDpiForMonitor g_get_dpi_for_monitor = NULL;
static LARGE_INTEGER        g_qpc_freq = { 0 };
static bool                 g_wndclass_ready = false;

static LRESULT CALLBACK blood_win_wndproc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp);

static BOOL CALLBACK win_global_init_cb(PINIT_ONCE once, PVOID param, PVOID *ctx) {
    (void)once; (void)param; (void)ctx;
    (void)SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    HMODULE shcore = LoadLibraryW(L"shcore.dll");
    if (shcore) {
        g_get_dpi_for_monitor = (PFN_GetDpiForMonitor)(void *)GetProcAddress(shcore, "GetDpiForMonitor");
    }
    WNDCLASSEXW wc;
    memset(&wc, 0, sizeof(wc));
    wc.cbSize = sizeof(wc);
    // Deliver repeated client clicks as WM_*BUTTONDOWN (EV_DOWN) rather than WM_*BUTTONDBLCLK.
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = blood_win_wndproc;
    wc.hInstance = GetModuleHandleW(NULL);
    wc.hCursor = NULL; // Managed per-window in WM_SETCURSOR
    wc.hbrBackground = NULL; // Avoid white GDI flash before first D3D12 frame
    wc.lpszClassName = L"BloodUiWindowClass";
    ATOM a = RegisterClassExW(&wc);
    g_wndclass_ready = (a != 0) || (GetLastError() == ERROR_CLASS_ALREADY_EXISTS);
    return TRUE;
}

static void ensure_win_init(void) {
    InitOnceExecuteOnce(&g_win_init_once, win_global_init_cb, NULL, NULL);
}

static BOOL CALLBACK win_qpc_init_cb(PINIT_ONCE once, PVOID param, PVOID *ctx) {
    (void)once; (void)param; (void)ctx;
    (void)QueryPerformanceFrequency(&g_qpc_freq);
    return TRUE;
}

static void ensure_qpc_init(void) {
    InitOnceExecuteOnce(&g_qpc_once, win_qpc_init_cb, NULL, NULL);
}

static uint64_t mono_ns(void) {
    ensure_qpc_init();
    LARGE_INTEGER now = { 0 };
    if (!QueryPerformanceCounter(&now) || g_qpc_freq.QuadPart <= 0) return 0uLL;
    uint64_t ticks = (uint64_t)now.QuadPart;
    uint64_t freq = (uint64_t)g_qpc_freq.QuadPart;
    uint64_t sec = ticks / freq;
    uint64_t rem = ticks % freq;
    return sec * 1000000000uLL + (rem * 1000000000uLL) / freq;
}

static float monitor_dpi_scale(HMONITOR mon, HWND fallback_hwnd) {
    if (mon && g_get_dpi_for_monitor) {
        UINT dx = 96u, dy = 96u;
        // MDT_EFFECTIVE_DPI == 0
        if (SUCCEEDED(g_get_dpi_for_monitor(mon, 0, &dx, &dy)) && dx >= 48u) {
            return (float)dx / 96.0f;
        }
    }
    if (fallback_hwnd) {
        UINT dpi = GetDpiForWindow(fallback_hwnd);
        if (dpi >= 48u) return (float)dpi / 96.0f;
    }
    return 1.0f;
}

// -----------------------------------------------------------------------------
// Shell state & 16-slot ABA-safe handle table
// -----------------------------------------------------------------------------
typedef struct WinHotkeySlot {
    bool     used;
    uint32_t id;
} WinHotkeySlot;

typedef struct WinShell {
    SRWLOCK           mu;
    // Serializes a11y readers/update/announce against adopt; lock order is always a11y_mu -> mu.
    SRWLOCK           a11y_mu;
    uint64_t          self_handle;
    DWORD             owner_tid;
    HWND              hwnd;
    HANDLE            wake_event;
    bool              wake_signaled;
    UiShellCore       core;

    // Surface & GPU
    bool              headless;
    bool              headless_daemon;
    bool              custom_headless;
    bool              prefer_warp;
    bool              hidden;
    bool              is_panel;
    bool              is_overlay;
    bool              no_key;
    bool              ignores_mouse;
    bool              uses_dcomp;
    uint32_t          resizing_programmatic_depth;
    bool              fullscreen;
    bool              in_fullscreen_toggle;
    bool              screen_share_private;
    bool              mouse_tracked;
    bool              focused;
    bool              has_origin;
    bool              theme_light;

    uint32_t          w_pt;
    uint32_t          h_pt;
    float             min_w_pt;
    float             min_h_pt;
    float             scale;    // Monitor DPI scale (dpi / 96.0f)
    float             ui_scale; // User logical UI scale (0.75..1.60)
    float             win_x;
    float             win_y;
    WINDOWPLACEMENT   saved_placement;
    DWORD             saved_style;
    HCURSOR           hcursor;
    uint32_t          last_mods;
    uint16_t          pending_high_surrogate;
    char              title[256];

    // DirectComposition & D3D12
    BloodDCompDevice *dcomp_dev;
    BloodDCompTarget *dcomp_target;
    BloodDCompVisual *dcomp_visual;
    void             *bound_swapchain;
    uint64_t          bound_swapchain_gen;
    UiGpu            *gpu;
    UiWinA11y        *a11y;
    bool              com_init;

    // Animation, live --frames limit & headless script
    bool              animating;
    uint64_t          next_tick_ns;
    int               script_step;
    int               script_len;
    int               live_frame_limit;
    uint32_t          live_frames_presented;
    bool              live_quit_sent;
    char              png_buf[4096];
    const char       *png_path;
    uint32_t          last_quads;
    uint32_t          last_runs;
    uint32_t          last_strokes;
    uint32_t          last_images;
    uint32_t          paint_n;
    uint32_t          relayout_n;
    uint32_t          rebuild_n;
    uint64_t          gpu_us[BENCH_MAX];
    uint32_t          gpu_n;

    // Hotkeys
    WinHotkeySlot     hotkeys[MAX_HOTKEYS];

    // Event inbox (coalescing ring)
    HostEvent         inbox[INBOX_CAP];
    uint32_t          head;
    uint32_t          tail;
    bool              quit_pending;
    uint32_t          quit_pending_mods;
    uint64_t          quit_pending_ns;
    bool              queued_resize_synthetic;

    // IMM32 IME staging
    UiImeCursor       ime_cursor;
    char              ime_preedit[UI_IME_BUF_CAP];
    uint32_t          ime_preedit_len;
    UiImeCommitQueue  ime_commits;

    // Reusable scratch buffers for lowering IconRun entries into TextRuns.
    TextRun          *icon_runs;
    size_t            icon_runs_cap;
    uint8_t          *icon_text;
    size_t            icon_text_cap;
    ClipRect         *icon_clips;
    size_t            icon_clips_cap;
} WinShell;

static UiHostTable g_shells = UI_HOST_TABLE_INIT;

#define BORROW_SHELL(var, host) UI_HOST_BORROW(WinShell, var, &g_shells, (host))

// Per-thread creation context: during CreateWindowExW the shell is not yet published in
// g_shells, so blood_win_wndproc resolves it from this thread-local pair until alloc succeeds.
static _Thread_local WinShell *tl_win_creating_shell = NULL;
static _Thread_local HWND      tl_win_creating_hwnd = NULL;

static bool match_shell_hwnd(void *ptr, void *ctx) {
    WinShell *cand = (WinShell *)ptr;
    return !cand->headless && cand->hwnd == (HWND)ctx;
}

// Acquires an active borrow on the live shell owning hwnd and outputs its generation handle.
static WinShell *borrow_shell_for_hwnd(HWND hwnd, uint64_t *handle_out) {
    if (handle_out) *handle_out = 0uLL;
    if (!hwnd) return NULL;
    return (WinShell *)ui_host_table_borrow_matching(
        &g_shells, match_shell_hwnd, (void *)hwnd, handle_out
    );
}

static bool win_live_enter(uint64_t host) {
    BORROW_SHELL(s, host);
    return s && ui_shell_core_live_enter(&s->core);
}

static void win_live_leave(uint64_t host) {
    BORROW_SHELL(s, host);
    if (s) (void)ui_shell_core_live_leave(&s->core);
}

static _Thread_local bool          tl_win_in_live_cb = false;
static _Thread_local UiLiveEventFn tl_win_live_fn = NULL;
static _Thread_local uint64_t      tl_win_live_ctx = 0uLL;

// -----------------------------------------------------------------------------
// Inbox, wake & geometry helpers
// -----------------------------------------------------------------------------
static float ui_scale_of(const WinShell *s) {
    return (s && s->ui_scale > 0.0f) ? s->ui_scale : 1.0f;
}

static float effective_scale(const WinShell *s) {
    float bs = (s && s->scale > 0.0f) ? s->scale : 1.0f;
    float es = bs * ui_scale_of(s);
    return es < 0.5f ? 0.5f : es;
}

static int32_t clamp_fp16(double v) {
    if (!isfinite(v)) return 0;
    double scaled = v * 16.0;
    if (scaled < -160000000.0) return -160000000;
    if (scaled > 160000000.0) return 160000000;
    return (int32_t)llround(scaled);
}

static float clamp_min_dim_pt(float v) {
    if (!(v > 0.0f)) return 0.0f;
    return v > 16384.0f ? 16384.0f : v;
}

static bool push_core_locked(WinShell *s, HostEvent ev) {
    if (s->head != s->tail) {
        uint32_t last = (s->tail + INBOX_CAP - 1u) % INBOX_CAP;
        HostEvent *prev = &s->inbox[last];
        if (ev.kind == EV_RESIZE && prev->kind == EV_RESIZE && prev->mods == ev.mods) {
            prev->a = ev.a;
            prev->b = ev.b;
            prev->t_ns = ev.t_ns;
            if (ev.mods == 0u) s->queued_resize_synthetic = false;
            return true;
        }
        if (ev.kind == EV_MOVE && prev->kind == EV_MOVE && prev->mods == ev.mods) {
            prev->a = ev.a;
            prev->b = ev.b;
            prev->t_ns = ev.t_ns;
            return true;
        }
        if (ev.kind == EV_TICK
            && prev->kind == EV_TICK && prev->mods == ev.mods && prev->a == ev.a && prev->b == ev.b) {
            prev->t_ns = ev.t_ns;
            return true;
        }
    }
    uint32_t next = (s->tail + 1u) % INBOX_CAP;
    if (next == s->head) {
        if (ev.kind == EV_QUIT) return false;
        if (!ui_inbox_is_never_drop(ev.kind)) return false;
        if (!ui_inbox_evict_one(s->inbox, INBOX_CAP, s->head, &s->tail)) return false;
        next = (s->tail + 1u) % INBOX_CAP;
    }
    s->inbox[s->tail] = ev;
    s->tail = next;
    if (ev.kind == EV_RESIZE && ev.mods == 0u) s->queued_resize_synthetic = false;
    return true;
}

static bool push_locked(WinShell *s, HostEvent ev) {
    if (ev.kind == EV_QUIT) {
        if (!s->quit_pending && push_core_locked(s, ev)) return true;
        ui_inbox_latch_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, ev.mods, ev.t_ns);
        return true;
    }
    return push_core_locked(s, ev);
}

static bool flush_quit_locked(WinShell *s) {
    if (!s->quit_pending) return false;
    if (push_core_locked(s, (HostEvent){ .kind = EV_QUIT, .mods = s->quit_pending_mods, .t_ns = s->quit_pending_ns })) {
        s->quit_pending = false;
        s->quit_pending_mods = 0u;
        s->quit_pending_ns = 0uLL;
        return true;
    }
    return false;
}

static void win_patch_synthetic_resize_locked(WinShell *s) {
    if (!s || !s->queued_resize_synthetic) return;
    for (uint32_t idx = s->head; idx != s->tail; idx = (idx + 1u) % INBOX_CAP) {
        if (s->inbox[idx].kind == EV_RESIZE && s->inbox[idx].mods == 0u) {
            s->inbox[idx].a = (int32_t)(s->w_pt * 16u);
            s->inbox[idx].b = (int32_t)(s->h_pt * 16u);
            break;
        }
    }
}

static void inbox_drop_resize_locked(WinShell *s) {
    uint32_t dst = s->head;
    for (uint32_t src = s->head; src != s->tail; src = (src + 1u) % INBOX_CAP) {
        if (s->inbox[src].kind == EV_RESIZE) {
            if (s->inbox[src].mods == 0u) s->queued_resize_synthetic = false;
            continue;
        }
        if (dst != src) s->inbox[dst] = s->inbox[src];
        dst = (dst + 1u) % INBOX_CAP;
    }
    s->tail = dst;
}

static bool push_event_shell(WinShell *s, HostEvent ev) {
    AcquireSRWLockExclusive(&s->mu);
    bool ok = push_locked(s, ev);
    ReleaseSRWLockExclusive(&s->mu);
    return ok;
}

static void signal_wake_post_hwnd(WinShell *s) {
    if (!s || !s->hwnd) return;
    if (ui_shell_wake_claim(&s->core.wake)) {
        if (!PostMessageW(s->hwnd, WM_APP_WAKE, 0u, 0)) {
            ui_shell_wake_cancel(&s->core.wake);
        }
    }
}

static void signal_wake(WinShell *s) {
    if (!s) return;
    AcquireSRWLockExclusive(&s->mu);
    s->wake_signaled = true;
    if (s->wake_event) (void)SetEvent(s->wake_event);
    ReleaseSRWLockExclusive(&s->mu);
    signal_wake_post_hwnd(s);
}

static void wake_shell_for_close(void *ptr) {
    WinShell *s = (WinShell *)ptr;
    if (!s) return;
    (void)ui_shell_core_begin_close(&s->core);
    if (s->wake_event) (void)SetEvent(s->wake_event);
    if (s->hwnd) (void)PostMessageW(s->hwnd, WM_APP_WAKE, 0u, 0);
}

static void on_a11y_action(void *ctx, uint32_t action, uint64_t node_id) {
    WinShell *s = (WinShell *)ctx;
    if (!s) return;
    HostEvent ev = {
        .kind = UI_EV_A11Y_ACTION,
        .mods = action,
        .a = (int32_t)(uint32_t)(node_id & 0xFFFFFFFFuLL),
        .b = (int32_t)(uint32_t)(node_id >> 32),
        .t_ns = mono_ns(),
    };
    AcquireSRWLockExclusive(&s->mu);
    bool ok = push_locked(s, ev);
    if (ok && s->wake_event) (void)SetEvent(s->wake_event);
    ReleaseSRWLockExclusive(&s->mu);
    if (ok) signal_wake_post_hwnd(s);
}

// -----------------------------------------------------------------------------
// Keyboard, Modifier & Surrogate-Pair Decoding
// -----------------------------------------------------------------------------
static bool win_is_altgr(void) {
    return ((GetKeyState(VK_CONTROL) & 0x8000) != 0) && ((GetKeyState(VK_RMENU) & 0x8000) != 0);
}

static uint32_t win_current_mods(void) {
    uint32_t m = 0u;
    if ((GetKeyState(VK_CONTROL) & 0x8000) != 0) m |= UI_MOD_CMD;
    if ((GetKeyState(VK_SHIFT) & 0x8000) != 0)   m |= UI_MOD_SHIFT;
    if ((GetKeyState(VK_MENU) & 0x8000) != 0)    m |= UI_MOD_OPT;
    if (((GetKeyState(VK_LWIN) | GetKeyState(VK_RWIN)) & 0x8000) != 0) m |= UI_MOD_CTRL;
    return m;
}

// Win32 WM_KEYDOWN/WM_SYSKEYDOWN/WM_CHAR/WM_UNICHAR set bit 30 (previous key state down) and
// bit 31 (KF_UP transition to released; e.g. Alt+Numpad WM_CHAR from WM_SYSKEYUP). Require
// bit 30 set and bit 31 clear so only held-down repeats carry UI_MOD_REPEAT.
uint32_t ui_win_repeat_mod(uint64_t lparam_bits) {
    return ((lparam_bits & ((1uLL << 30) | (1uLL << 31))) == (1uLL << 30)) ? UI_MOD_REPEAT : 0u;
}

static inline uint32_t win_repeat_mod(LPARAM lp) {
    return ui_win_repeat_mod((uint64_t)(uintptr_t)lp);
}

bool ui_win_should_accept_char(uint32_t mods, bool is_altgr) {
    if (is_altgr) return true;
    return (mods & (UI_MOD_CMD | UI_MOD_CTRL)) == 0u;
}

int32_t ui_win_vk_to_key(uint32_t vk) {
    switch (vk) {
        case VK_TAB:    return UI_KEY_TAB;
        case VK_RETURN: return UI_KEY_ENTER;
        case VK_ESCAPE: return UI_KEY_ESCAPE;
        case VK_SPACE:  return UI_KEY_SPACE;
        case VK_BACK:   return UI_KEY_BACKSPACE;
        case VK_UP:     return UI_KEY_UP;
        case VK_DOWN:   return UI_KEY_DOWN;
        case VK_LEFT:   return UI_KEY_LEFT;
        case VK_RIGHT:  return UI_KEY_RIGHT;
        case VK_F1:     return UI_KEY_F1;
        case VK_F2:     return UI_KEY_F2;
        case VK_F3:     return UI_KEY_F3;
        case VK_F4:     return UI_KEY_F4;
        case VK_F5:     return UI_KEY_F5;
        case VK_F6:     return UI_KEY_F6;
        case VK_F7:     return UI_KEY_F7;
        case VK_F8:     return UI_KEY_F8;
        case VK_F9:     return UI_KEY_F9;
        case VK_F10:    return UI_KEY_F10;
        case VK_F11:    return UI_KEY_F11;
        case VK_F12:    return UI_KEY_F12;
        case VK_DELETE: return UI_KEY_DELETE;
        case VK_HOME:   return UI_KEY_HOME;
        case VK_END:    return UI_KEY_END;
        case VK_PRIOR:  return UI_KEY_PAGE_UP;
        case VK_NEXT:   return UI_KEY_PAGE_DOWN;
        default:        return 0;
    }
}

uint32_t ui_win_decode_wm_char(uint16_t *pending_high, uint32_t wparam) {
    if (!pending_high) return 0u;
    if (wparam <= 0xFFFFu) {
        uint16_t u = (uint16_t)wparam;
        if (IS_HIGH_SURROGATE(u)) {
            *pending_high = u;
            return 0u;
        }
        if (IS_LOW_SURROGATE(u)) {
            uint16_t hi = *pending_high;
            *pending_high = 0u;
            if (hi == 0u) return 0u;
            return 0x10000u + (((uint32_t)(hi - 0xD800u) << 10) | (uint32_t)(u - 0xDC00u));
        }
        *pending_high = 0u;
        if (u >= 0x20u && u != 0x7Fu && (u < 0xF700u || u > 0xF8FFu)) return (uint32_t)u;
        return 0u;
    }
    *pending_high = 0u;
    if (wparam >= 0x20u && wparam <= 0x10FFFFu && !(wparam >= 0xD800u && wparam <= 0xDFFFu)
        && wparam != 0x7Fu && (wparam < 0xF700u || wparam > 0xF8FFu)) {
        return wparam;
    }
    return 0u;
}

static void maybe_push_mods(WinShell *s, uint32_t cur_mods, uint64_t ts) {
    if (s->last_mods != cur_mods) {
        s->last_mods = cur_mods;
        (void)push_event_shell(s, (HostEvent){ .kind = UI_EV_MODS, .mods = cur_mods, .t_ns = ts });
    }
}

// -----------------------------------------------------------------------------
// Win32 Clipboard UTF-8 <-> UTF-16 (CF_UNICODETEXT)
// -----------------------------------------------------------------------------
bool ui_win_clipboard_set_utf8(uint64_t host, const uint8_t *utf8, uint64_t len) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->hwnd) return false;
    if (!utf8 && len > 0uLL) return false;
    if (len > (uint64_t)INT32_MAX) return false;
    size_t valid = len > 0uLL ? ui_utf8_clamp(utf8, (size_t)len, (size_t)len) : 0u;
    int wlen = valid > 0u ? MultiByteToWideChar(CP_UTF8, 0u, (const char *)utf8, (int)valid, NULL, 0) : 0;
    if (valid > 0u && wlen <= 0) return false;

    HGLOBAL hmem = GlobalAlloc(GMEM_MOVEABLE, ((size_t)wlen + 1u) * sizeof(wchar_t));
    if (!hmem) return false;
    wchar_t *dst = (wchar_t *)GlobalLock(hmem);
    if (!dst) {
        GlobalFree(hmem);
        return false;
    }
    if (wlen > 0) {
        int written = MultiByteToWideChar(CP_UTF8, 0u, (const char *)utf8, (int)valid, dst, wlen);
        if (written <= 0) {
            GlobalUnlock(hmem);
            GlobalFree(hmem);
            return false;
        }
        dst[written] = L'\0';
    } else {
        dst[0] = L'\0';
    }
    GlobalUnlock(hmem);

    if (!OpenClipboard(s->hwnd)) {
        GlobalFree(hmem);
        return false;
    }
    bool ok = false;
    if (EmptyClipboard() && SetClipboardData(CF_UNICODETEXT, hmem) != NULL) {
        ok = true; // OS owns hmem now
    } else {
        GlobalFree(hmem);
    }
    CloseClipboard();
    return ok;
}

uint64_t ui_win_clipboard_get_utf8(uint64_t host, uint8_t *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->hwnd) return 0uLL;
    if (!OpenClipboard(s->hwnd)) return 0uLL;
    uint64_t result = 0uLL;
    HANDLE hdata = GetClipboardData(CF_UNICODETEXT);
    if (hdata) {
        SIZE_T gbytes = GlobalSize(hdata);
        size_t max_wchars = (size_t)(gbytes / sizeof(wchar_t));
        const wchar_t *src = max_wchars > 0u ? (const wchar_t *)GlobalLock(hdata) : NULL;
        if (src) {
            size_t wlen = wcsnlen(src, max_wchars);
            if (wlen > 0u && wlen <= (size_t)INT32_MAX) {
                int need = WideCharToMultiByte(CP_UTF8, 0u, src, (int)wlen, NULL, 0, NULL, NULL);
                if (need > 0) {
                    if (!out || out_cap == 0uLL) {
                        result = (uint64_t)need;
                    } else if ((uint64_t)need <= out_cap) {
                        int got = WideCharToMultiByte(CP_UTF8, 0u, src, (int)wlen, (char *)out, need, NULL, NULL);
                        if (got > 0) {
                            result = (uint64_t)got;
                            if (result < out_cap) out[result] = 0u;
                        }
                    } else {
                        // Truncate cleanly on a UTF-8 scalar boundary.
                        char *tmp = malloc((size_t)need);
                        if (tmp) {
                            int got = WideCharToMultiByte(CP_UTF8, 0u, src, (int)wlen, tmp, need, NULL, NULL);
                            if (got > 0) {
                                size_t clamped = ui_utf8_clamp((const uint8_t *)tmp, (size_t)got, (size_t)out_cap);
                                if (clamped > 0u) memcpy(out, tmp, clamped);
                                if (clamped < (size_t)out_cap) out[clamped] = 0u;
                                result = (uint64_t)clamped;
                            }
                            free(tmp);
                        }
                    }
                }
            }
            GlobalUnlock(hdata);
        }
    }
    CloseClipboard();
    return result;
}

// -----------------------------------------------------------------------------
// DWM, DirectComposition & IMM32 helpers
// -----------------------------------------------------------------------------
static void apply_dwm_attributes(WinShell *s) {
    if (!s || s->headless || !s->hwnd) return;
    BOOL dark = s->theme_light ? FALSE : TRUE;
    (void)DwmSetWindowAttribute(s->hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));

    int backdrop = s->is_overlay ? DWMSBT_NONE : DWMSBT_MAINWINDOW;
    (void)DwmSetWindowAttribute(s->hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop, sizeof(backdrop));
}

static bool sync_dcomp_swapchain(WinShell *s) {
    if (!s || !s->uses_dcomp || !s->dcomp_dev || !s->dcomp_visual || !s->gpu) return false;
    void *sc = ui_gpu_swapchain(s->gpu);
    uint64_t gen = ui_gpu_swapchain_gen(s->gpu);
    if (!sc || gen == 0uLL) return false;
    if (sc == s->bound_swapchain && gen == s->bound_swapchain_gen) return true;
    HRESULT hr = s->dcomp_visual->lpVtbl->SetContent(s->dcomp_visual, (IUnknown *)sc);
    if (FAILED(hr)) return false;
    hr = s->dcomp_dev->lpVtbl->Commit(s->dcomp_dev);
    if (FAILED(hr)) return false;
    s->bound_swapchain = sc;
    s->bound_swapchain_gen = gen;
    return true;
}

static void sync_ime_windows(WinShell *s) {
    if (!s || s->headless || !s->hwnd) return;
    UiImeCursor cur;
    AcquireSRWLockShared(&s->mu);
    cur = s->ime_cursor;
    ReleaseSRWLockShared(&s->mu);
    if (cur.active == 0u) return;

    HIMC himc = ImmGetContext(s->hwnd);
    if (!himc) return;
    float es = effective_scale(s);
    LONG px = (LONG)llround((double)cur.x * (double)es);
    LONG py = (LONG)llround((double)cur.y * (double)es);
    LONG pw = (LONG)llround((double)(cur.w > 1.0f ? cur.w : 1.0f) * (double)es);
    LONG ph = (LONG)llround((double)(cur.h > 1.0f ? cur.h : 16.0f) * (double)es);

    COMPOSITIONFORM cf;
    memset(&cf, 0, sizeof(cf));
    cf.dwStyle = CFS_POINT;
    cf.ptCurrentPos.x = px;
    cf.ptCurrentPos.y = py;
    (void)ImmSetCompositionWindow(himc, &cf);

    CANDIDATEFORM cand;
    memset(&cand, 0, sizeof(cand));
    cand.dwIndex = 0u;
    cand.dwStyle = CFS_EXCLUDE;
    cand.ptCurrentPos.x = px;
    cand.ptCurrentPos.y = py + ph;
    cand.rcArea.left = px;
    cand.rcArea.top = py;
    cand.rcArea.right = px + pw;
    cand.rcArea.bottom = py + ph;
    (void)ImmSetCandidateWindow(himc, &cand);

    ImmReleaseContext(s->hwnd, himc);
}

static void handle_ime_composition(WinShell *s, LPARAM lp) {
    if (!s || !s->hwnd) return;
    HIMC himc = ImmGetContext(s->hwnd);
    if (!himc) return;
    uint64_t ts = mono_ns();

    if ((lp & GCS_RESULTSTR) != 0) {
        LONG bytes = ImmGetCompositionStringW(himc, GCS_RESULTSTR, NULL, 0u);
        if (bytes > 0) {
            size_t wcount = (size_t)bytes / sizeof(wchar_t);
            wchar_t *wbuf = calloc(wcount + 1u, sizeof(wchar_t));
            if (wbuf) {
                LONG got_b = ImmGetCompositionStringW(himc, GCS_RESULTSTR, wbuf, (DWORD)bytes);
                if (got_b > 0) {
                    int wc = (int)((size_t)got_b / sizeof(wchar_t));
                    int need = WideCharToMultiByte(CP_UTF8, 0u, wbuf, wc, NULL, 0, NULL, NULL);
                    if (need > 0) {
                        uint8_t *u8 = malloc((size_t)need);
                        if (u8) {
                            int n8 = WideCharToMultiByte(CP_UTF8, 0u, wbuf, wc, (char *)u8, need, NULL, NULL);
                            if (n8 > 0) {
                                AcquireSRWLockExclusive(&s->mu);
                                bool composed = s->ime_preedit_len > 0u;
                                uint32_t queued = ui_ime_commit_queue_push(&s->ime_commits, u8, (size_t)n8);
                                if (queued > 0u) {
                                    int32_t first = (int32_t)ui_utf8_first_scalar(u8, queued);
                                    if (!push_locked(s, (HostEvent){
                                        .kind = UI_EV_COMMIT,
                                        .mods = composed ? UI_COMMIT_COMPOSED : 0u,
                                        .a = (int32_t)queued,
                                        .b = first,
                                        .t_ns = ts,
                                    })) {
                                        ui_ime_commit_queue_unpush(&s->ime_commits);
                                    }
                                }
                                s->ime_preedit_len = 0u;
                                s->ime_preedit[0] = '\0';
                                ReleaseSRWLockExclusive(&s->mu);
                            }
                            free(u8);
                        }
                    }
                }
                free(wbuf);
            }
        }
    }

    if ((lp & GCS_COMPSTR) != 0) {
        LONG bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, NULL, 0u);
        uint32_t pre_len = 0u;
        uint32_t byte_cur = 0u;
        if (bytes > 0) {
            size_t wcount = (size_t)bytes / sizeof(wchar_t);
            wchar_t *wbuf = calloc(wcount + 1u, sizeof(wchar_t));
            if (wbuf) {
                LONG got_b = ImmGetCompositionStringW(himc, GCS_COMPSTR, wbuf, (DWORD)bytes);
                if (got_b > 0) {
                    int wc = (int)((size_t)got_b / sizeof(wchar_t));
                    int need = WideCharToMultiByte(CP_UTF8, 0u, wbuf, wc, NULL, 0, NULL, NULL);
                    if (need > 0) {
                        uint8_t *u8 = malloc((size_t)need);
                        if (u8) {
                            int n8 = WideCharToMultiByte(CP_UTF8, 0u, wbuf, wc, (char *)u8, need, NULL, NULL);
                            if (n8 > 0) {
                                size_t clamped = ui_utf8_clamp(u8, (size_t)n8, UI_IME_BUF_CAP - 1u);
                                AcquireSRWLockExclusive(&s->mu);
                                if (clamped > 0u) memcpy(s->ime_preedit, u8, clamped);
                                s->ime_preedit[clamped] = '\0';
                                s->ime_preedit_len = (uint32_t)clamped;
                                pre_len = s->ime_preedit_len;
                                ReleaseSRWLockExclusive(&s->mu);

                                if ((lp & GCS_CURSORPOS) != 0) {
                                    LONG wcur = ImmGetCompositionStringW(himc, GCS_CURSORPOS, NULL, 0u);
                                    if (wcur > 0) {
                                        int cwc = (int)(wcur > (LONG)wc ? wc : (int)wcur);
                                        int cb = WideCharToMultiByte(CP_UTF8, 0u, wbuf, cwc, NULL, 0, NULL, NULL);
                                        if (cb > 0) {
                                            byte_cur = (uint32_t)cb > pre_len ? pre_len : (uint32_t)cb;
                                        }
                                    }
                                } else {
                                    byte_cur = pre_len;
                                }
                            }
                            free(u8);
                        }
                    }
                }
                free(wbuf);
            }
        } else {
            AcquireSRWLockExclusive(&s->mu);
            s->ime_preedit_len = 0u;
            s->ime_preedit[0] = '\0';
            ReleaseSRWLockExclusive(&s->mu);
        }
        (void)push_event_shell(s, (HostEvent){
            .kind = UI_EV_PREEDIT,
            .mods = pre_len,
            .a = (int32_t)byte_cur,
            .b = (int32_t)byte_cur,
            .t_ns = ts,
        });
    }

    ImmReleaseContext(s->hwnd, himc);
}

static inline bool win_shell_alive(WinShell *s) {
    return s && !ui_shell_core_is_closing(&s->core)
        && (s->headless || s->hwnd != NULL);
}

static void win_fullscreen_toggle_cleanup(WinShell **sp) {
    if (!sp || !*sp) return;
    WinShell *s = *sp;
    s->in_fullscreen_toggle = false;
}

static uint64_t toggle_fullscreen_shell(WinShell *s) {
    if (!s || s->headless || s->is_panel || !s->hwnd || s->in_fullscreen_toggle ||
        ui_shell_core_is_closing(&s->core)) return 0uLL;
    s->in_fullscreen_toggle = true;
    WinShell *fs_guard __attribute__((cleanup(win_fullscreen_toggle_cleanup))) = s;
    (void)fs_guard;
    if (!s->fullscreen) {
        s->saved_style = (DWORD)GetWindowLongPtrW(s->hwnd, GWL_STYLE);
        s->saved_placement.length = sizeof(WINDOWPLACEMENT);
        (void)GetWindowPlacement(s->hwnd, &s->saved_placement);
        HMONITOR mon = MonitorFromWindow(s->hwnd, MONITOR_DEFAULTTONEAREST);
        MONITORINFO mi;
        memset(&mi, 0, sizeof(mi));
        mi.cbSize = sizeof(mi);
        if (!GetMonitorInfoW(mon, &mi)) return 0uLL;
        SetWindowLongPtrW(s->hwnd, GWL_STYLE, (LONG_PTR)(s->saved_style & ~(DWORD)WS_OVERLAPPEDWINDOW));
        if (ui_shell_core_is_closing(&s->core) || !s->hwnd) return 0uLL;
        SetWindowPos(
            s->hwnd, HWND_TOP,
            mi.rcMonitor.left, mi.rcMonitor.top,
            mi.rcMonitor.right - mi.rcMonitor.left,
            mi.rcMonitor.bottom - mi.rcMonitor.top,
            SWP_NOOWNERZORDER | SWP_FRAMECHANGED
        );
        if (ui_shell_core_is_closing(&s->core) || !s->hwnd) return 0uLL;
        s->fullscreen = true;
    } else {
        SetWindowLongPtrW(s->hwnd, GWL_STYLE, (LONG_PTR)s->saved_style);
        if (ui_shell_core_is_closing(&s->core) || !s->hwnd) return 0uLL;
        (void)SetWindowPlacement(s->hwnd, &s->saved_placement);
        if (ui_shell_core_is_closing(&s->core) || !s->hwnd) return 0uLL;
        SetWindowPos(
            s->hwnd, NULL, 0, 0, 0, 0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED
        );
        if (ui_shell_core_is_closing(&s->core) || !s->hwnd) return 0uLL;
        s->fullscreen = false;
    }
    return 1uLL;
}

static void resize_gpu_for_shell(WinShell *s) {
    if (!s || !s->gpu) return;
    (void)ui_gpu_resize(s->gpu, s->w_pt, s->h_pt, effective_scale(s));
    (void)sync_dcomp_swapchain(s);
}

static void resize_hwnd_for_shell(WinShell *s) {
    if (!win_shell_alive(s) || s->headless) return;
    float es = effective_scale(s);
    RECT rc = {
        0, 0,
        (LONG)llround((double)s->w_pt * (double)es),
        (LONG)llround((double)s->h_pt * (double)es),
    };
    DWORD style = (DWORD)GetWindowLongPtrW(s->hwnd, GWL_STYLE);
    DWORD ex_style = (DWORD)GetWindowLongPtrW(s->hwnd, GWL_EXSTYLE);
    UINT dpi = GetDpiForWindow(s->hwnd);
    if (dpi < 48u) dpi = 96u;
    (void)AdjustWindowRectExForDpi(&rc, style, FALSE, ex_style, dpi);
    s->resizing_programmatic_depth++;
    SetWindowPos(s->hwnd, NULL, 0, 0, rc.right - rc.left, rc.bottom - rc.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    if (s->resizing_programmatic_depth > 0u) s->resizing_programmatic_depth--;
}

// -----------------------------------------------------------------------------
// Win32 Window Procedure
// -----------------------------------------------------------------------------
static inline LRESULT def_window_proc_unborrowed(
    UiHostBorrow *wb, HWND hwnd, UINT msg, WPARAM wp, LPARAM lp
) {
    ui_host_borrow_end(wb);
    return DefWindowProcW(hwnd, msg, wp, lp);
}

static LRESULT CALLBACK blood_win_wndproc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    UiHostBorrow wb __attribute__((cleanup(ui_host_borrow_end))) = { &g_shells, 0uLL, NULL };
    if (msg == WM_NCCREATE) {
        const CREATESTRUCTW *cs = (const CREATESTRUCTW *)lp;
        if (cs && cs->lpCreateParams && cs->lpCreateParams == (void *)tl_win_creating_shell &&
            tl_win_creating_hwnd == NULL) {
            tl_win_creating_hwnd = hwnd;
        }
        return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);
    }
    // min_w_pt/min_h_pt stay zero until blood_ui_set_min_size, so pre-WM_NCCREATE
    // messages during CreateWindowExW cleanly defer to DefWindowProcW.
    WinShell *s = borrow_shell_for_hwnd(hwnd, &wb.handle);
    wb.ptr = s;
    if (!s && tl_win_creating_shell != NULL && tl_win_creating_hwnd == hwnd) {
        s = tl_win_creating_shell;
    }
    if (!s || ui_shell_core_is_closing(&s->core)) {
        // Default WM_CLOSE handling calls DestroyWindow; never destroy early while deferred close drains.
        if (msg == WM_CLOSE) return 0;
        return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);
    }

    switch (msg) {
        case WM_APP_WAKE:
            ui_shell_wake_clear(&s->core.wake);
            return 0;

        case WM_CLOSE:
            (void)push_event_shell(s, (HostEvent){ .kind = EV_QUIT, .t_ns = mono_ns() });
            return 0;

        case WM_NCHITTEST:
            if (s->ignores_mouse) return HTTRANSPARENT;
            return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);

        case WM_SYSCOMMAND:
            // Suppress menu-less Alt modal freeze while preserving Alt+Space (system menu) and Alt+F4.
            if ((wp & 0xFFF0u) == SC_KEYMENU && lp != (LPARAM)L' ') {
                return 0;
            }
            return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);

        case WM_MENUCHAR:
            // Suppress default Windows warning beep for menu-less Alt+key combinations.
            return MAKELRESULT(0, MNC_CLOSE);

        case WM_GETOBJECT: {
            if ((long)lp == -25L) {
                LRESULT lr = 0;
                bool handled = false;
                AcquireSRWLockShared(&s->a11y_mu);
                if (s->a11y) {
                    lr = (LRESULT)ui_win_a11y_handle_get_object(s->a11y, hwnd, (uintptr_t)wp, (intptr_t)lp);
                    handled = true;
                }
                ReleaseSRWLockShared(&s->a11y_mu);
                if (handled) return lr;
            }
            return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);
        }

        case WM_SETCURSOR:
            if (LOWORD(lp) == HTCLIENT) {
                SetCursor(s->hcursor ? s->hcursor : LoadCursorW(NULL, IDC_ARROW));
                return TRUE;
            }
            return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);

        case WM_GETMINMAXINFO: {
            if (s->min_w_pt > 0.0f || s->min_h_pt > 0.0f) {
                MINMAXINFO *mmi = (MINMAXINFO *)lp;
                float es = effective_scale(s);
                RECT rc = {
                    0, 0,
                    (LONG)llround((double)s->min_w_pt * (double)es),
                    (LONG)llround((double)s->min_h_pt * (double)es),
                };
                DWORD style = (DWORD)GetWindowLongPtrW(hwnd, GWL_STYLE);
                DWORD ex_style = (DWORD)GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                UINT dpi = GetDpiForWindow(hwnd);
                if (dpi < 48u) dpi = 96u;
                (void)AdjustWindowRectExForDpi(&rc, style, FALSE, ex_style, dpi);
                if (s->min_w_pt > 0.0f) mmi->ptMinTrackSize.x = rc.right - rc.left;
                if (s->min_h_pt > 0.0f) mmi->ptMinTrackSize.y = rc.bottom - rc.top;
                return 0;
            }
            return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);
        }

        case WM_DPICHANGED: {
            UINT new_dpi = HIWORD(wp);
            if (new_dpi >= 48u) s->scale = (float)new_dpi / 96.0f;
            AcquireSRWLockShared(&s->a11y_mu);
            if (s->a11y) ui_win_a11y_set_scale(s->a11y, s->scale, ui_scale_of(s));
            ReleaseSRWLockShared(&s->a11y_mu);
            const RECT *suggested = (const RECT *)lp;
            if (suggested) {
                s->resizing_programmatic_depth++;
                SetWindowPos(
                    hwnd, NULL,
                    suggested->left, suggested->top,
                    suggested->right - suggested->left,
                    suggested->bottom - suggested->top,
                    SWP_NOZORDER | SWP_NOACTIVATE
                );
                if (s->resizing_programmatic_depth > 0u) s->resizing_programmatic_depth--;
                if (!win_shell_alive(s)) return 0;
            }
            RECT cr = { 0 };
            if (GetClientRect(hwnd, &cr) && cr.right > cr.left && cr.bottom > cr.top) {
                float es = effective_scale(s);
                uint32_t nw = (uint32_t)lroundf((float)(cr.right - cr.left) / es);
                uint32_t nh = (uint32_t)lroundf((float)(cr.bottom - cr.top) / es);
                if (nw < 1u) nw = 1u;
                if (nh < 1u) nh = 1u;
                s->w_pt = nw;
                s->h_pt = nh;
                resize_gpu_for_shell(s);
                (void)push_event_shell(s, (HostEvent){
                    .kind = EV_RESIZE,
                    .a = (int32_t)(nw * 16u),
                    .b = (int32_t)(nh * 16u),
                    .t_ns = mono_ns(),
                });
            }
            return 0;
        }

        case WM_SIZE: {
            if (wp == SIZE_MINIMIZED) return 0;
            uint32_t px_w = (uint32_t)LOWORD(lp);
            uint32_t px_h = (uint32_t)HIWORD(lp);
            if (px_w == 0u || px_h == 0u) return 0;
            float es = effective_scale(s);
            uint32_t nw = (uint32_t)lroundf((float)px_w / es);
            uint32_t nh = (uint32_t)lroundf((float)px_h / es);
            if (nw < 1u) nw = 1u;
            if (nh < 1u) nh = 1u;
            if (nw > 16384u) nw = 16384u;
            if (nh > 16384u) nh = 16384u;
            s->w_pt = nw;
            s->h_pt = nh;
            resize_gpu_for_shell(s);
            if (s->resizing_programmatic_depth == 0u) {
                HostEvent ev = {
                    .kind = EV_RESIZE,
                    .a = (int32_t)(nw * 16u),
                    .b = (int32_t)(nh * 16u),
                    .t_ns = mono_ns(),
                };
                uint64_t target = s->self_handle;
                if (tl_win_live_fn && !tl_win_in_live_cb && target != 0uLL &&
                    !ui_shell_core_is_closing(&s->core)) {
                    // Pin sibling handles across the live callback (poll_internal only borrows the
                    // polled host; blood_win_wndproc already holds its outer wb borrow across WM_SIZE,
                    // and this inner BORROW_SHELL pins target as well), so re-entrant
                    // blood_ui_close(target) sets closing and defers teardown until the outermost
                    // borrow on this thread exits (this scope, wndproc's wb, and any outer
                    // blood_ui_open / poll_internal borrow), avoiding use-after-free on enqueue.
                    BORROW_SHELL(live_s, target);
                    if (!live_s || ui_shell_core_is_closing(&live_s->core)) return 0;
                    AcquireSRWLockExclusive(&live_s->mu);
                    inbox_drop_resize_locked(live_s);
                    ReleaseSRWLockExclusive(&live_s->mu);
                    bool entered_live = ui_shell_core_live_enter(&live_s->core);
                    tl_win_in_live_cb = true;
                    uint64_t handled = tl_win_live_fn(target, &ev, tl_win_live_ctx);
                    tl_win_in_live_cb = false;
                    if (entered_live) (void)ui_shell_core_live_leave(&live_s->core);
                    if (handled != 0uLL || ui_shell_core_is_closing(&live_s->core)) return 0;
                    (void)push_event_shell(live_s, ev);
                    return 0;
                }
                (void)push_event_shell(s, ev);
            }
            return 0;
        }

        case WM_SETTINGCHANGE:
            if (lp != 0 && wcscmp((const wchar_t *)lp, L"ImmersiveColorSet") == 0) {
                apply_dwm_attributes(s);
            }
            return 0;

        case WM_SETFOCUS:
            if (!s->focused) {
                s->focused = true;
                (void)push_event_shell(s, (HostEvent){ .kind = UI_EV_FOCUS, .t_ns = mono_ns() });
            }
            return 0;

        case WM_KILLFOCUS:
            s->pending_high_surrogate = 0u;
            if (s->focused) {
                s->focused = false;
                (void)push_event_shell(s, (HostEvent){ .kind = UI_EV_BLUR, .t_ns = mono_ns() });
            }
            return 0;

        case WM_MOUSEMOVE: {
            if (!s->mouse_tracked) {
                TRACKMOUSEEVENT tme = {
                    .cbSize = sizeof(TRACKMOUSEEVENT),
                    .dwFlags = TME_LEAVE,
                    .hwndTrack = hwnd,
                    .dwHoverTime = HOVER_DEFAULT,
                };
                if (TrackMouseEvent(&tme)) s->mouse_tracked = true;
            }
            float es = effective_scale(s);
            double x_pt = (double)win_lparam_x(lp) / (double)es;
            double y_pt = (double)win_lparam_y(lp) / (double)es;
            (void)push_event_shell(s, (HostEvent){
                .kind = EV_MOVE,
                .mods = win_current_mods(),
                .a = clamp_fp16(x_pt),
                .b = clamp_fp16(y_pt),
                .t_ns = mono_ns(),
            });
            return 0;
        }

        case WM_MOUSELEAVE:
            s->mouse_tracked = false;
            return 0;

        // Primary button only until the host event wire carries button identity (matches macOS/X11/Wayland).
        case WM_LBUTTONDOWN: {
            SetCapture(hwnd);
            float es = effective_scale(s);
            double x_pt = (double)win_lparam_x(lp) / (double)es;
            double y_pt = (double)win_lparam_y(lp) / (double)es;
            (void)push_event_shell(s, (HostEvent){
                .kind = EV_DOWN,
                .mods = win_current_mods(),
                .a = clamp_fp16(x_pt),
                .b = clamp_fp16(y_pt),
                .t_ns = mono_ns(),
            });
            return 0;
        }

        case WM_LBUTTONUP: {
            if (GetCapture() == hwnd) ReleaseCapture();
            float es = effective_scale(s);
            double x_pt = (double)win_lparam_x(lp) / (double)es;
            double y_pt = (double)win_lparam_y(lp) / (double)es;
            (void)push_event_shell(s, (HostEvent){
                .kind = EV_UP,
                .mods = win_current_mods(),
                .a = clamp_fp16(x_pt),
                .b = clamp_fp16(y_pt),
                .t_ns = mono_ns(),
            });
            return 0;
        }

        case WM_MOUSEWHEEL: {
            short delta = (short)HIWORD(wp);
            double dy = ((double)delta / (double)WHEEL_DELTA) * 24.0;
            (void)push_event_shell(s, (HostEvent){
                .kind = EV_SCROLL,
                .mods = win_current_mods(),
                .a = 0,
                .b = clamp_fp16(dy),
                .t_ns = mono_ns(),
            });
            return 0;
        }

        case WM_MOUSEHWHEEL: {
            short delta = (short)HIWORD(wp);
            double dx = -((double)delta / (double)WHEEL_DELTA) * 24.0;
            (void)push_event_shell(s, (HostEvent){
                .kind = EV_SCROLL,
                .mods = win_current_mods(),
                .a = clamp_fp16(dx),
                .b = 0,
                .t_ns = mono_ns(),
            });
            return 0;
        }

        case WM_KEYDOWN:
        case WM_SYSKEYDOWN: {
            uint64_t ts = mono_ns();
            uint32_t vk = (uint32_t)wp;
            uint32_t mods = win_current_mods();
            maybe_push_mods(s, mods, ts);
            if (vk == VK_F4 && (mods & UI_MOD_OPT) != 0u) {
                return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp); // Let Alt+F4 trigger WM_CLOSE
            }
            if (vk == VK_F11 && mods == 0u) {
                uint64_t self = s->self_handle;
                if (self != 0uLL) (void)blood_ui_toggle_fullscreen(self);
                return 0;
            }
            int32_t named = ui_win_vk_to_key(vk);
            if (named != 0) {
                (void)push_event_shell(s, (HostEvent){
                    .kind = EV_KEY,
                    .mods = mods | win_repeat_mod(lp),
                    .a = named,
                    .t_ns = ts,
                });
                return 0;
            }
            // Skip shortcut chord emission when European AltGr (Ctrl + Right Alt) is typing text.
            if (!win_is_altgr() && (mods & (UI_MOD_CMD | UI_MOD_CTRL)) != 0u) {
                uint32_t ch = 0u;
                if (vk >= 'A' && vk <= 'Z') {
                    ch = vk + 32u;
                } else if (vk >= '0' && vk <= '9') {
                    ch = vk;
                } else {
                    UINT mapped = MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) & 0xFFFFu;
                    if (mapped >= 'A' && mapped <= 'Z') mapped += 32u;
                    if (mapped >= 32u && mapped < 0xF700u) ch = mapped;
                }
                if (ch != 0u) {
                    (void)push_event_shell(s, (HostEvent){
                        .kind = EV_KEY,
                        .mods = mods | win_repeat_mod(lp),
                        .a = (int32_t)ch,
                        .t_ns = ts,
                    });
                    return 0;
                }
            }
            return msg == WM_SYSKEYDOWN ? def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp) : 0;
        }

        case WM_KEYUP:
        case WM_SYSKEYUP:
            maybe_push_mods(s, win_current_mods(), mono_ns());
            return msg == WM_SYSKEYUP ? def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp) : 0;

        case WM_CHAR: {
            uint32_t mods = win_current_mods();
            bool altgr = win_is_altgr();
            if (!ui_win_should_accept_char(mods, altgr)) return 0;
            if (altgr) mods &= ~(UI_MOD_CMD | UI_MOD_OPT);
            uint32_t scalar = ui_win_decode_wm_char(&s->pending_high_surrogate, (uint32_t)wp);
            if (scalar != 0u) {
                (void)push_event_shell(s, (HostEvent){
                    .kind = EV_TEXT,
                    .mods = mods | win_repeat_mod(lp),
                    .b = (int32_t)scalar,
                    .t_ns = mono_ns(),
                });
            }
            return 0;
        }

        case WM_UNICHAR: {
            if (wp == UNICODE_NOCHAR) return TRUE;
            uint32_t mods = win_current_mods();
            bool altgr = win_is_altgr();
            if (!ui_win_should_accept_char(mods, altgr)) return 0;
            if (altgr) mods &= ~(UI_MOD_CMD | UI_MOD_OPT);
            uint32_t scalar = ui_win_decode_wm_char(&s->pending_high_surrogate, (uint32_t)wp);
            if (scalar != 0u) {
                (void)push_event_shell(s, (HostEvent){
                    .kind = EV_TEXT,
                    .mods = mods | win_repeat_mod(lp),
                    .b = (int32_t)scalar,
                    .t_ns = mono_ns(),
                });
            }
            return 0;
        }

        case WM_HOTKEY:
            (void)push_event_shell(s, (HostEvent){
                .kind = UI_EV_HOTKEY,
                .a = (int32_t)wp,
                .t_ns = mono_ns(),
            });
            return 0;

        case WM_IME_STARTCOMPOSITION:
            sync_ime_windows(s);
            return 0;

        case WM_IME_COMPOSITION:
            sync_ime_windows(s);
            handle_ime_composition(s, lp);
            return 0;

        case WM_IME_ENDCOMPOSITION: {
            bool had_preedit = false;
            AcquireSRWLockExclusive(&s->mu);
            if (s->ime_preedit_len > 0u) {
                s->ime_preedit_len = 0u;
                s->ime_preedit[0] = '\0';
                had_preedit = true;
            }
            ReleaseSRWLockExclusive(&s->mu);
            if (had_preedit) {
                (void)push_event_shell(s, (HostEvent){
                    .kind = UI_EV_PREEDIT,
                    .mods = 0u,
                    .a = 0,
                    .b = 0,
                    .t_ns = mono_ns(),
                });
            }
            return 0;
        }

        default:
            return def_window_proc_unborrowed(&wb, hwnd, msg, wp, lp);
    }
}

// -----------------------------------------------------------------------------
// Display Metrics & Window Construction / Teardown
// -----------------------------------------------------------------------------
static bool fill_win_display_metrics(HMONITOR mon, HWND fallback_hwnd, UiDisplayMetrics *out) {
    if (!mon || !out) return false;
    MONITORINFO mi;
    memset(&mi, 0, sizeof(mi));
    mi.cbSize = sizeof(mi);
    if (!GetMonitorInfoW(mon, &mi)) return false;

    float scale = monitor_dpi_scale(mon, fallback_hwnd);
    if (!(scale > 0.0f)) scale = 1.0f;

    memset(out, 0, sizeof(*out));
    out->frame = (blood_f32x4){
        (float)mi.rcMonitor.left / scale,
        (float)mi.rcMonitor.top / scale,
        (float)(mi.rcMonitor.right - mi.rcMonitor.left) / scale,
        (float)(mi.rcMonitor.bottom - mi.rcMonitor.top) / scale,
    };
    out->visible = (blood_f32x4){
        (float)mi.rcWork.left / scale,
        (float)mi.rcWork.top / scale,
        (float)(mi.rcWork.right - mi.rcWork.left) / scale,
        (float)(mi.rcWork.bottom - mi.rcWork.top) / scale,
    };
    out->scale = scale;
    out->flags = UI_DISPLAY_TOP_LEFT_ORIGIN
               | ((mi.dwFlags & MONITORINFOF_PRIMARY) != 0u ? UI_DISPLAY_IS_PRIMARY : 0u);
    return true;
}

static bool env_flag_set(const wchar_t *name) {
    wchar_t buf[16];
    DWORD n = GetEnvironmentVariableW(name, buf, 16u);
    return n > 0u && n < 16u && buf[0] != L'0' && buf[0] != L'\0';
}

static void parse_win_cmdline(WinShell *s) {
    const wchar_t *cmd = GetCommandLineW();
    if (!cmd) return;
    // Lightweight token scan without shell32.lib (CommandLineToArgvW) so zero extra DLL imports.
    const wchar_t *p = cmd;
    bool first = true;
    while (*p) {
        while (*p == L' ' || *p == L'\t') p++;
        if (!*p) break;
        wchar_t tok[512];
        size_t tn = 0u;
        bool in_q = false;
        while (*p && (in_q || (*p != L' ' && *p != L'\t'))) {
            if (*p == L'"') {
                in_q = !in_q;
                p++;
                continue;
            }
            if (tn + 1u < 512u) tok[tn++] = *p;
            p++;
        }
        tok[tn] = L'\0';
        if (first) { first = false; continue; }
        if (wcscmp(tok, L"--headless-daemon") == 0) {
            s->headless_daemon = true;
            s->custom_headless = true;
        } else if (wcscmp(tok, L"--headless-render") == 0) {
            while (*p == L' ' || *p == L'\t') p++;
            if (*p) {
                wchar_t arg[1024];
                size_t an = 0u;
                bool aq = false;
                while (*p && (aq || (*p != L' ' && *p != L'\t'))) {
                    if (*p == L'"') { aq = !aq; p++; continue; }
                    if (an + 1u < 1024u) arg[an++] = *p;
                    p++;
                }
                arg[an] = L'\0';
                int n8 = WideCharToMultiByte(CP_UTF8, 0u, arg, (int)an, s->png_buf, (int)sizeof(s->png_buf) - 1, NULL, NULL);
                if (n8 > 0) {
                    s->png_buf[n8] = '\0';
                    s->png_path = s->png_buf;
                }
            }
        } else if (wcscmp(tok, L"--frames") == 0) {
            while (*p == L' ' || *p == L'\t') p++;
            if (*p) {
                wchar_t *endp = NULL;
                long v = wcstol(p, &endp, 10);
                if (endp && endp != p) {
                    s->script_len = v < 16 ? 16 : (v > 100000 ? 100000 : (int)v);
                    s->live_frame_limit = v < 1 ? 1 : (v > 100000 ? 100000 : (int)v);
                    p = endp;
                }
            }
        }
    }
}

static void release_dcomp(WinShell *s) {
    if (!s) return;
    if (s->dcomp_target) {
        (void)s->dcomp_target->lpVtbl->SetRoot(s->dcomp_target, NULL);
    }
    if (s->dcomp_dev) {
        (void)s->dcomp_dev->lpVtbl->Commit(s->dcomp_dev);
    }
    if (s->dcomp_visual) {
        (void)s->dcomp_visual->lpVtbl->Release(s->dcomp_visual);
        s->dcomp_visual = NULL;
    }
    if (s->dcomp_target) {
        (void)s->dcomp_target->lpVtbl->Release(s->dcomp_target);
        s->dcomp_target = NULL;
    }
    if (s->dcomp_dev) {
        (void)s->dcomp_dev->lpVtbl->Release(s->dcomp_dev);
        s->dcomp_dev = NULL;
    }
    s->bound_swapchain = NULL;
    s->bound_swapchain_gen = 0uLL;
    s->uses_dcomp = false;
}

bool ui_win_clamp_rect_to_work(
    int32_t *x, int32_t *y, int32_t *w, int32_t *h,
    int32_t work_l, int32_t work_t, int32_t work_r, int32_t work_b
) {
    if (!x || !y || !w || !h) return false;
    int64_t wl = work_l, wt = work_t, wr = work_r, wb = work_b;
    int64_t ww = wr - wl, wh = wb - wt;
    if (ww <= 0 || wh <= 0 || *w <= 0 || *h <= 0) return false;
    int64_t nx = *x, ny = *y, nw = *w, nh = *h;
    if (nw > ww) nw = ww;
    if (nh > wh) nh = wh;
    if (nx + nw > wr) nx = wr - nw;
    if (ny + nh > wb) ny = wb - nh;
    if (nx < wl) nx = wl;
    if (ny < wt) ny = wt;
    *x = (int32_t)nx;
    *y = (int32_t)ny;
    *w = (int32_t)nw;
    *h = (int32_t)nh;
    return true;
}

static void clamp_initial_window_to_work(WinShell *s, HWND hwnd) {
    if (!s || !hwnd || s->is_panel || s->is_overlay || s->has_origin) return;
    uint32_t prev_w = s->w_pt;
    uint32_t prev_h = s->h_pt;
    bool clamped_size = false;
    for (int pass = 0; pass < 2; pass++) {
        RECT cur = { 0 };
        if (!GetWindowRect(hwnd, &cur)) break;
        int64_t cw = (int64_t)cur.right - (int64_t)cur.left;
        int64_t ch = (int64_t)cur.bottom - (int64_t)cur.top;
        if (cw <= 0 || ch <= 0 || cw > INT32_MAX || ch > INT32_MAX) break;
        HMONITOR mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        MONITORINFO mi;
        memset(&mi, 0, sizeof(mi));
        mi.cbSize = sizeof(mi);
        if (!mon || !GetMonitorInfoW(mon, &mi)) break;
        int32_t x = (int32_t)cur.left, y = (int32_t)cur.top;
        int32_t w = (int32_t)cw, h = (int32_t)ch;
        if (!ui_win_clamp_rect_to_work(&x, &y, &w, &h,
                (int32_t)mi.rcWork.left, (int32_t)mi.rcWork.top,
                (int32_t)mi.rcWork.right, (int32_t)mi.rcWork.bottom)) break;
        if (x == (int32_t)cur.left && y == (int32_t)cur.top &&
            w == (int32_t)cw && h == (int32_t)ch) break;
        UINT flags = SWP_NOZORDER | SWP_NOACTIVATE;
        if (x == (int32_t)cur.left && y == (int32_t)cur.top) flags |= SWP_NOMOVE;
        if (w == (int32_t)cw && h == (int32_t)ch) flags |= SWP_NOSIZE;
        UINT dpi_before = GetDpiForWindow(hwnd);
        s->resizing_programmatic_depth++;
        BOOL moved = SetWindowPos(hwnd, NULL, x, y, w, h, flags);
        if (s->resizing_programmatic_depth > 0u) s->resizing_programmatic_depth--;
        if (!win_shell_alive(s)) return;
        if (moved && (flags & SWP_NOSIZE) == 0u) {
            clamped_size = true;
            RECT cr = { 0 };
            if (GetClientRect(hwnd, &cr) && cr.right > cr.left && cr.bottom > cr.top) {
                float es = effective_scale(s);
                long nw = lroundf((float)(cr.right - cr.left) / es);
                long nh = lroundf((float)(cr.bottom - cr.top) / es);
                if (nw < 1L) nw = 1L;
                if (nh < 1L) nh = 1L;
                if (nw > 16384L) nw = 16384L;
                if (nh > 16384L) nh = 16384L;
                s->w_pt = (uint32_t)nw;
                s->h_pt = (uint32_t)nh;
            }
        }
        if (!moved || GetDpiForWindow(hwnd) == dpi_before) break;
    }
    if (win_shell_alive(s) && clamped_size) {
        // Notify callers when clamping altered the size, without flipping a genuine
        // WM_DPICHANGED EV_RESIZE to synthetic or leaving a stale WM_DPICHANGED size queued.
        AcquireSRWLockExclusive(&s->mu);
        bool was_synthetic = s->queued_resize_synthetic;
        int32_t want_a = (int32_t)(s->w_pt * 16u);
        int32_t want_b = (int32_t)(s->h_pt * 16u);
        bool had_resize = false;
        bool last_matches = false;
        for (uint32_t idx = s->head; idx != s->tail; idx = (idx + 1u) % INBOX_CAP) {
            if (s->inbox[idx].kind == EV_RESIZE && s->inbox[idx].mods == 0u) {
                had_resize = true;
                last_matches = (s->inbox[idx].a == want_a && s->inbox[idx].b == want_b);
            }
        }
        if ((had_resize && !last_matches) || (!had_resize && (s->w_pt != prev_w || s->h_pt != prev_h))) {
            if (had_resize) inbox_drop_resize_locked(s);
            bool resize_queued = push_locked(s, (HostEvent){
                .kind = EV_RESIZE,
                .mods = 0u,
                .a = want_a,
                .b = want_b,
                .t_ns = mono_ns(),
            });
            s->queued_resize_synthetic = resize_queued && (!had_resize || was_synthetic);
        }
        ReleaseSRWLockExclusive(&s->mu);
    }
}

static bool init_windowed_surface(WinShell *s) {
    if (!g_wndclass_ready) return false;

    wchar_t wtitle[256];
    int tn = MultiByteToWideChar(CP_UTF8, 0u, s->title, -1, wtitle, 255);
    if (tn <= 0) wcscpy_s(wtitle, 256u, L"Blood UI");

    DWORD style = s->is_panel ? (DWORD)WS_POPUP : (DWORD)WS_OVERLAPPEDWINDOW;
    DWORD ex_base = 0u;
    if (s->no_key) ex_base |= WS_EX_NOACTIVATE;
    if (s->ignores_mouse) ex_base |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
    if (s->is_panel || s->is_overlay) ex_base |= WS_EX_TOPMOST | WS_EX_TOOLWINDOW;

    // Try DirectComposition first for tear-free SwapChainForComposition + vibrancy.
    BloodDCompDevice *dcomp_dev = NULL;
    bool try_dcomp = SUCCEEDED(DCompositionCreateDevice(NULL, &DCOMP_IID_Device, (void **)&dcomp_dev)) && dcomp_dev != NULL;

    for (int attempt = 0; attempt < 2; attempt++) {
        bool use_dcomp = (attempt == 0) && try_dcomp;
        DWORD ex_style = ex_base | (use_dcomp ? (DWORD)WS_EX_NOREDIRECTIONBITMAP : 0u);

        RECT wr = { 0, 0, (LONG)s->w_pt, (LONG)s->h_pt };
        (void)AdjustWindowRectExForDpi(&wr, style, FALSE, ex_style, 96u);
        tl_win_creating_hwnd = NULL;
        HWND hwnd = CreateWindowExW(
            ex_style,
            L"BloodUiWindowClass",
            wtitle,
            style,
            CW_USEDEFAULT, CW_USEDEFAULT,
            wr.right - wr.left,
            wr.bottom - wr.top,
            NULL, NULL, GetModuleHandleW(NULL), s
        );
        if (!hwnd) {
            tl_win_creating_hwnd = NULL;
            if (use_dcomp) continue;
            break;
        }
        if (!use_dcomp && s->ignores_mouse) {
            (void)SetLayeredWindowAttributes(hwnd, 0u, 255u, LWA_ALPHA);
        }
        s->hwnd = hwnd;
        tl_win_creating_hwnd = hwnd;

        UINT dpi = GetDpiForWindow(hwnd);
        s->scale = dpi >= 48u ? (float)dpi / 96.0f : 1.0f;
        if (dpi != 96u) {
            RECT dr = {
                0, 0,
                (LONG)llround((double)s->w_pt * (double)s->scale),
                (LONG)llround((double)s->h_pt * (double)s->scale),
            };
            (void)AdjustWindowRectExForDpi(&dr, style, FALSE, ex_style, dpi);
            s->resizing_programmatic_depth++;
            SetWindowPos(hwnd, NULL, 0, 0, dr.right - dr.left, dr.bottom - dr.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            if (s->resizing_programmatic_depth > 0u) s->resizing_programmatic_depth--;
        }
        clamp_initial_window_to_work(s, hwnd);
        if (!win_shell_alive(s)) {
            tl_win_creating_hwnd = NULL;
            break;
        }

        apply_dwm_attributes(s);

        if (use_dcomp) {
            BloodDCompTarget *target = NULL;
            BloodDCompVisual *visual = NULL;
            bool dc_ok = SUCCEEDED(dcomp_dev->lpVtbl->CreateTargetForHwnd(dcomp_dev, hwnd, TRUE, &target))
                      && target != NULL
                      && SUCCEEDED(dcomp_dev->lpVtbl->CreateVisual(dcomp_dev, &visual))
                      && visual != NULL
                      && SUCCEEDED(target->lpVtbl->SetRoot(target, visual));
            if (dc_ok) {
                UiWinSurface surf = {
                    .kind = UI_WIN_SURFACE_DCOMP,
                    .hwnd = hwnd,
                    .prefer_warp = s->prefer_warp,
                };
                UiGpu *gpu = ui_gpu_create(&surf, s->w_pt, s->h_pt, effective_scale(s));
                if (gpu) {
                    s->gpu = gpu;
                    s->dcomp_dev = dcomp_dev;
                    s->dcomp_target = target;
                    s->dcomp_visual = visual;
                    s->uses_dcomp = true;
                    dcomp_dev = NULL;
                    if (sync_dcomp_swapchain(s)) {
                        return true;
                    }
                    ui_gpu_destroy(s->gpu);
                    s->gpu = NULL;
                    release_dcomp(s);
                } else {
                    (void)visual->lpVtbl->Release(visual);
                    (void)target->lpVtbl->Release(target);
                }
            } else {
                if (visual) (void)visual->lpVtbl->Release(visual);
                if (target) (void)target->lpVtbl->Release(target);
            }
            // DComp bind failed: destroy NOREDIRECTIONBITMAP window and fall back to HWND swapchain.
            tl_win_creating_hwnd = NULL;
            DestroyWindow(hwnd);
            s->hwnd = NULL;
            continue;
        } else {
            UiWinSurface surf = {
                .kind = UI_WIN_SURFACE_HWND,
                .hwnd = hwnd,
                .prefer_warp = s->prefer_warp,
            };
            UiGpu *gpu = ui_gpu_create(&surf, s->w_pt, s->h_pt, effective_scale(s));
            if (gpu) {
                s->gpu = gpu;
                if (dcomp_dev) (void)dcomp_dev->lpVtbl->Release(dcomp_dev);
                return true;
            }
            tl_win_creating_hwnd = NULL;
            DestroyWindow(hwnd);
            s->hwnd = NULL;
        }
    }

    if (dcomp_dev) (void)dcomp_dev->lpVtbl->Release(dcomp_dev);
    return false;
}

static int cmp_u64(const void *a, const void *b) {
    uint64_t x = *(const uint64_t *)a;
    uint64_t y = *(const uint64_t *)b;
    return (x > y) - (x < y);
}

static void destroy_shell(WinShell *s, bool save_png) {
    if (!s) return;
    if (save_png && s->headless && s->gpu && !s->headless_daemon && s->png_path) {
        bool ok = ui_gpu_save_png(s->gpu, s->png_path);
        printf("saved PNG: %s (%s)\n", s->png_path, ok ? "ok" : "FAILED");
        printf("ui headless run (Blood + owned D3D12 + DirectWrite R8 atlas):\n");
        printf("  last frame: %u quads, %u text runs, %u strokes, %u images, viewport %ux%u@%.0fx\n",
               s->last_quads, s->last_runs, s->last_strokes, s->last_images, s->w_pt, s->h_pt, (double)s->scale);
        printf("  frames: %u paint, %u relayout, %u rebuild\n", s->paint_n, s->relayout_n, s->rebuild_n);
        if (s->gpu_n > 0u) {
            qsort(s->gpu_us, s->gpu_n, sizeof(uint64_t), cmp_u64);
            printf("  GPU submit: n=%u min=%llu us p50=%llu us p99=%llu us max=%llu us\n",
                   s->gpu_n,
                   (unsigned long long)s->gpu_us[0],
                   (unsigned long long)s->gpu_us[(s->gpu_n * 50u) / 100u],
                   (unsigned long long)s->gpu_us[(s->gpu_n * 99u) / 100u],
                   (unsigned long long)s->gpu_us[s->gpu_n - 1u]);
        }
    }

    if (s->hwnd) {
        for (uint32_t i = 0u; i < MAX_HOTKEYS; i++) {
            if (s->hotkeys[i].used) {
                (void)UnregisterHotKey(s->hwnd, (int)s->hotkeys[i].id);
                s->hotkeys[i].used = false;
            }
        }
    }

    AcquireSRWLockExclusive(&s->a11y_mu);
    UiWinA11y *old_a11y = s->a11y;
    s->a11y = NULL;
    ReleaseSRWLockExclusive(&s->a11y_mu);
    if (old_a11y) ui_win_a11y_destroy(old_a11y);

    release_dcomp(s);

    if (s->gpu) {
        ui_gpu_destroy(s->gpu);
        s->gpu = NULL;
    }

    if (s->hwnd) {
        DestroyWindow(s->hwnd);
        s->hwnd = NULL;
    }

    if (s->wake_event) {
        CloseHandle(s->wake_event);
        s->wake_event = NULL;
    }

    if (s->com_init) {
        CoUninitialize();
        s->com_init = false;
    }

    free(s->icon_runs);
    free(s->icon_text);
    free(s->icon_clips);
    free(s);
}

// -----------------------------------------------------------------------------
// Headless scripted event generator & poll helpers
// -----------------------------------------------------------------------------
static uint64_t headless_next_event(WinShell *s, HostEvent *ev_buf) {
    HostEvent ev;
    memset(&ev, 0, sizeof(ev));
    ev.t_ns = 1000000000uLL + (uint64_t)s->script_step * TICK_NS;
    int step = s->script_step++;
    switch (step) {
        case 0: ev.kind = EV_MOVE; ev.a = (int32_t)(s->w_pt * 8u); ev.b = (int32_t)(s->h_pt * 8u); break;
        case 1: ev.kind = EV_KEY;  ev.a = UI_KEY_TAB; break;
        case 2: ev.kind = EV_KEY;  ev.a = UI_KEY_SPACE; break;
        case 3: ev.kind = EV_KEY;  ev.a = UI_KEY_RIGHT; break;
        case 4: ev.kind = EV_KEY;  ev.a = UI_KEY_DOWN; break;
        case 5: ev.kind = EV_TEXT; ev.b = 'a'; break;
        case 6: ev.kind = EV_KEY;  ev.mods = UI_MOD_CMD | UI_MOD_CTRL; ev.a = 'f'; break;
        default: ev.kind = step < s->script_len ? EV_TICK : EV_QUIT; break;
    }
    ev_buf[0] = ev;
    return 1uLL;
}

static DWORD ms_until(uint64_t when, uint64_t now) {
    if (when <= now) return 0u;
    uint64_t ms = (when - now + 999999uLL) / 1000000uLL;
    return ms > 2000uLL ? 2000u : (DWORD)ms;
}

static uint64_t drain_inbox(WinShell *s, HostEvent *ev_buf, uint64_t ev_cap) {
    uint64_t written = 0uLL;
    AcquireSRWLockExclusive(&s->mu);
    (void)flush_quit_locked(s);
    while (s->head != s->tail && written < ev_cap) {
        HostEvent popped = s->inbox[s->head];
        if (popped.kind == EV_RESIZE && popped.mods == 0u) s->queued_resize_synthetic = false;
        ev_buf[written++] = popped;
        s->head = (s->head + 1u) % INBOX_CAP;
    }
    written = ui_inbox_finish_drain_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, s->head, s->tail, ev_buf, written, ev_cap);
    if (s->quit_pending) (void)flush_quit_locked(s);
    ReleaseSRWLockExclusive(&s->mu);
    return written;
}

UiWinSpaceAction ui_win_classify_space_key(uint32_t mods, bool altgr, bool kbd_ok, int rc, const uint16_t *wbuf, int wbuf_len) {
    if (!ui_win_should_accept_char(mods, altgr)) return UI_WIN_SPACE_PASS;
    if (!kbd_ok) return UI_WIN_SPACE_SKIP_TRANSLATE; // Fail closed to single EV_KEY output.
    if (!altgr && rc == 1 && wbuf && wbuf_len >= 1 && wbuf[0] == 0x20u) {
        return UI_WIN_SPACE_SKIP_TRANSLATE;
    }
    if (rc < 0) return UI_WIN_SPACE_SKIP_DISPATCH; // VK_SPACE itself is a dead key.
    if (rc > 0 && wbuf && wbuf_len >= 1) {
        uint16_t tmp_hi = 0u;
        int lim = rc < wbuf_len ? rc : wbuf_len;
        for (int k = 0; k < lim; k++) {
            if (ui_win_decode_wm_char(&tmp_hi, (uint32_t)wbuf[k]) != 0u) {
                return UI_WIN_SPACE_SKIP_DISPATCH;
            }
        }
    }
    return UI_WIN_SPACE_PASS;
}

static void pump_win_messages(void) {
    MSG msg;
    while (PeekMessageW(&msg, NULL, 0u, 0u, PM_REMOVE)) {
        if (msg.message == WM_QUIT) break;
        bool skip_translate = false;
        bool skip_dispatch = false;
        if (msg.message == WM_KEYDOWN && msg.wParam == VK_SPACE && msg.hwnd) {
            UiHostBorrow wb = { &g_shells, 0uLL, NULL };
            WinShell *sw = borrow_shell_for_hwnd(msg.hwnd, &wb.handle);
            wb.ptr = sw;
            if (sw && !ui_shell_core_is_closing(&sw->core)) {
                bool altgr = win_is_altgr();
                uint32_t mods = win_current_mods();
                if (ui_win_should_accept_char(mods, altgr)) {
                BYTE kbd[256];
                bool kbd_ok = GetKeyboardState(kbd) != 0;
                uint16_t wbuf[4] = { 0u, 0u, 0u, 0u };
                int rc = 0;
                if (kbd_ok) {
                    UINT scan = (UINT)(((uintptr_t)msg.lParam >> 16) & 0xFFu);
                    // Flag 0x4 (Win10 1607+) peeks translation without mutating dead-key state.
                    rc = ToUnicodeEx(VK_SPACE, scan, kbd, (LPWSTR)wbuf, 4, 0x4u, GetKeyboardLayout(0));
                }
                UiWinSpaceAction act = ui_win_classify_space_key(mods, altgr, kbd_ok, rc, wbuf, 4);
                if (act == UI_WIN_SPACE_SKIP_TRANSLATE) {
                    skip_translate = true;
                    sw->pending_high_surrogate = 0u;
                } else if (act == UI_WIN_SPACE_SKIP_DISPATCH) {
                    skip_dispatch = true;
                    maybe_push_mods(sw, mods, mono_ns());
                }
                }
            }
            ui_host_borrow_end(&wb);
        }
        if (!skip_translate) TranslateMessage(&msg);
        if (!skip_dispatch) DispatchMessageW(&msg);
    }
}

// -----------------------------------------------------------------------------
// Windows internal helper exports (declared in ui_win.h)
// -----------------------------------------------------------------------------
uint64_t ui_win_post_wake(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s) return 0uLL;
    signal_wake(s);
    return 1uLL;
}

uint64_t ui_win_set_cursor(uint64_t host, uint32_t cursor) {
    BORROW_SHELL(s, host);
    if (!s) return 0uLL;
    LPCWSTR idc = IDC_ARROW;
    switch (cursor) {
        case UI_WIN_CURSOR_IBEAM:       idc = IDC_IBEAM; break;
        case UI_WIN_CURSOR_HAND:        idc = IDC_HAND; break;
        case UI_WIN_CURSOR_SIZE_WE:     idc = IDC_SIZEWE; break;
        case UI_WIN_CURSOR_SIZE_NS:     idc = IDC_SIZENS; break;
        case UI_WIN_CURSOR_WAIT:        idc = IDC_WAIT; break;
        case UI_WIN_CURSOR_CROSS:       idc = IDC_CROSS; break;
        case UI_WIN_CURSOR_NOT_ALLOWED: idc = IDC_NO; break;
        default:                        idc = IDC_ARROW; break;
    }
    HCURSOR prev = s->hcursor;
    s->hcursor = LoadCursorW(NULL, idc);
    if (!s->headless && s->hwnd && s->hcursor != prev) {
        SetCursor(s->hcursor);
    }
    return 1uLL;
}

uint64_t ui_win_debug_error_count(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu) return 0uLL;
    return ui_gpu_debug_error_count(s->gpu);
}

void *ui_win_a11y_root_for_host(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s) return NULL;
    void *provider = NULL;
    AcquireSRWLockShared(&s->a11y_mu);
    if (s->a11y) provider = ui_win_a11y_create_root_provider(s->a11y);
    ReleaseSRWLockShared(&s->a11y_mu);
    return provider;
}

void *ui_win_hwnd_for_host(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s || s->headless) return NULL;
    return (void *)s->hwnd;
}

// -----------------------------------------------------------------------------
// ALL 58 Unified WindowHost ABI Exports (pkg/ui/ui_host_abi.h)
// -----------------------------------------------------------------------------

// 1. blood_ui_capabilities
uint64_t blood_ui_capabilities(void) {
    return UI_CAP_WIN_ALL;
}

static bool match_scripted_headless(void *ptr, void *ctx) {
    (void)ctx;
    WinShell *cand = (WinShell *)ptr;
    if (!cand->headless) return false;
    AcquireSRWLockShared(&cand->mu);
    bool scripted = !cand->custom_headless;
    ReleaseSRWLockShared(&cand->mu);
    return scripted;
}

uint64_t blood_ui_now_ns(void) {
    return ui_host_table_for_each(&g_shells, match_scripted_headless, NULL) ? 0uLL : mono_ns();
}

static void close_shell_discard(void *ptr) { destroy_shell((WinShell *)ptr, false); }

// 2. blood_ui_open
uint64_t blood_ui_open(uint64_t w, uint64_t h, const uint8_t *title, uint64_t title_len, uint64_t kind) {
    ensure_win_init();
    WinShell *s = calloc(1u, sizeof(WinShell));
    if (!s) return 0uLL;
    s->owner_tid = GetCurrentThreadId();

    InitializeSRWLock(&s->mu);
    InitializeSRWLock(&s->a11y_mu);
    ui_shell_core_init(&s->core, false);

    uint64_t base_kind = kind & UI_WINDOW_KIND_MASK;
    s->hidden = (kind & UI_WINDOW_START_HIDDEN) != 0uLL;
    s->is_overlay = (base_kind == UI_WINDOW_OVERLAY_HUD);
    s->is_panel = (base_kind == UI_WINDOW_FLOATING_PANEL) || s->is_overlay;
    s->no_key = ((kind & UI_WINDOW_NO_KEY) != 0uLL) || s->is_overlay;
    s->ignores_mouse = (kind & UI_WINDOW_IGNORES_MOUSE) != 0uLL;
    if ((kind & UI_WINDOW_HEADLESS_DAEMON) != 0uLL) {
        s->headless_daemon = true;
        s->custom_headless = true;
    }
    s->theme_light = (kind & UI_WINDOW_LIGHT) != 0uLL;

    s->w_pt = (w == 0uLL) ? 800u : (w > 16384uLL ? 16384u : (uint32_t)w);
    s->h_pt = (h == 0uLL) ? 600u : (h > 16384uLL ? 16384u : (uint32_t)h);
    s->ui_scale = 1.0f;
    s->scale = 1.0f;
    s->script_len = 240;
    s->hcursor = LoadCursorW(NULL, IDC_ARROW);
    s->prefer_warp = env_flag_set(L"BLOOD_UI_PREFER_WARP");

    size_t tl = 0u;
    if (title && title_len > 0uLL) {
        size_t max_t = title_len < (uint64_t)(sizeof(s->title) - 1u) ? (size_t)title_len : (sizeof(s->title) - 1u);
        const uint8_t *nul = memchr(title, 0, max_t);
        if (nul) max_t = (size_t)(nul - title);
        tl = ui_utf8_clamp(title, max_t, max_t);
        if (tl > 0u) memcpy(s->title, title, tl);
    }
    if (tl == 0u) {
        snprintf(s->title, sizeof(s->title), "Blood UI");
    }

    parse_win_cmdline(s);
    s->wake_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (!s->wake_event) {
        destroy_shell(s, false);
        return 0uLL;
    }

    s->a11y = ui_win_a11y_create(s->title, on_a11y_action, s);

    WinShell *prev_creating_shell = tl_win_creating_shell;
    HWND prev_creating_hwnd = tl_win_creating_hwnd;
    bool ok = false;
    if (s->png_path || s->headless_daemon) {
        s->headless = true;
        s->scale = (kind & UI_WINDOW_SCALE_1X) != 0uLL ? 1.0f : 2.0f;
        UiWinSurface surf = {
            .kind = UI_WIN_SURFACE_HEADLESS,
            .hwnd = NULL,
            .prefer_warp = s->prefer_warp,
        };
        s->gpu = ui_gpu_create(&surf, s->w_pt, s->h_pt, effective_scale(s));
        ok = (s->gpu != NULL);
    } else {
        s->headless = false;
        // Keep headless shells thread-agile (no STA COM, HWND, DComp, or HWND-bound UIA).
        HRESULT com_hr = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        s->com_init = (com_hr == S_OK || com_hr == S_FALSE);
        tl_win_creating_shell = s;
        tl_win_creating_hwnd = NULL;
        ok = init_windowed_surface(s);
        if (ok && s->a11y) {
            ui_win_a11y_set_hwnd(s->a11y, s->hwnd);
            ui_win_a11y_set_scale(s->a11y, s->scale, ui_scale_of(s));
        }
    }

    if (!ok) {
        tl_win_creating_shell = prev_creating_shell;
        tl_win_creating_hwnd = prev_creating_hwnd;
        destroy_shell(s, false);
        return 0uLL;
    }

    uint64_t handle = ui_host_table_alloc(&g_shells, s);
    if (handle == 0uLL) {
        tl_win_creating_shell = prev_creating_shell;
        tl_win_creating_hwnd = prev_creating_hwnd;
        destroy_shell(s, false);
        return 0uLL;
    }
    BORROW_SHELL(pub_s, handle);
    tl_win_creating_shell = prev_creating_shell;
    tl_win_creating_hwnd = prev_creating_hwnd;
    if (!pub_s) {
        (void)ui_host_table_close(&g_shells, handle, wake_shell_for_close, close_shell_discard);
        return 0uLL;
    }
    pub_s->self_handle = handle;

    if (!pub_s->headless && !pub_s->hidden && win_shell_alive(pub_s)) {
        HWND show_hwnd = pub_s->hwnd;
        ShowWindow(show_hwnd, pub_s->no_key ? SW_SHOWNOACTIVATE : SW_SHOW);
        if (!win_shell_alive(pub_s)) return 0uLL;
        UpdateWindow(pub_s->hwnd);
        if (!win_shell_alive(pub_s)) return 0uLL;
    }

    return handle;
}

static void close_shell_deferred(void *ptr) {
    destroy_shell((WinShell *)ptr, true);
}

static inline bool ui_win_wrong_owner_thread(bool headless, uint32_t owner_tid, uint32_t cur_tid) {
    return !headless && owner_tid != cur_tid;
}

// 3. blood_ui_close
uint64_t blood_ui_close(uint64_t host) {
    bool wrong_thread = false;
    {
        BORROW_SHELL(s, host);
        if (!s) return 0uLL;
        wrong_thread = ui_win_wrong_owner_thread(s->headless, (uint32_t)s->owner_tid, (uint32_t)GetCurrentThreadId());
    }
    if (wrong_thread) {
        // Windowed shells stay owner-thread affine: DestroyWindow, UnregisterHotKey, and STA
        // CoUninitialize are thread-affine, so refuse off-thread close (returning
        // UI_CLOSE_WRONG_THREAD) instead of freeing WinShell under a live HWND or unbalancing
        // another thread's COM apartment. Headless shells skip STA COM / HWND and may be closed
        // from any thread when externally serialized.
        SetLastError(ERROR_ACCESS_DENIED);
        return UI_CLOSE_WRONG_THREAD;
    }
    // Re-entrant close while this thread holds BORROW_SHELL (e.g. inside WM_SIZE -> tl_win_live_fn)
    // defers teardown until the outermost borrow ends instead of self-deadlocking.
    (void)ui_host_table_close(&g_shells, host, wake_shell_for_close, close_shell_deferred);
    return 0uLL;
}

// 3b. blood_ui_adopt
uint64_t blood_ui_adopt(uint64_t host) {
    if (host == 0uLL || tl_win_live_fn != NULL || tl_win_in_live_cb) return 0uLL;
    BORROW_SHELL(s, host);
    if (!s || ui_shell_core_is_closing(&s->core)) return 0uLL;
    if (ui_win_wrong_owner_thread(s->headless, (uint32_t)s->owner_tid, (uint32_t)GetCurrentThreadId())) {
        UI_HOST_END_BORROW(s);
        SetLastError(ERROR_ACCESS_DENIED);
        return 0uLL;
    }
    if (ui_shell_core_live_active(&s->core)) return 0uLL;
    for (uint32_t i = 0u; i < MAX_HOTKEYS; i++) {
        if (s->hotkeys[i].used) {
            if (!s->headless && s->hwnd) (void)UnregisterHotKey(s->hwnd, (int)s->hotkeys[i].id);
            s->hotkeys[i].used = false;
            s->hotkeys[i].id = 0u;
        }
    }
    if (!s->headless && s->hwnd) {
        MSG hm;
        while (PeekMessageW(&hm, s->hwnd, WM_HOTKEY, WM_HOTKEY, PM_REMOVE)) {}
    }
    if (!s->headless && s->hwnd) {
        HIMC himc = ImmGetContext(s->hwnd);
        if (himc) {
            (void)ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0u);
            ImmReleaseContext(s->hwnd, himc);
        }
    }
    HCURSOR arrow = LoadCursorW(NULL, IDC_ARROW);
    HCURSOR prev_cursor = s->hcursor;
    s->hcursor = arrow;
    if (!s->headless && s->hwnd && s->hcursor != prev_cursor) SetCursor(arrow);
    UiWinA11y *fresh_a11y = ui_win_a11y_create(s->title, on_a11y_action, s);
    AcquireSRWLockExclusive(&s->a11y_mu);
    AcquireSRWLockExclusive(&s->mu);
    if (ui_shell_core_is_closing(&s->core) ||
        ui_shell_core_live_active(&s->core)) {
        ReleaseSRWLockExclusive(&s->mu);
        ReleaseSRWLockExclusive(&s->a11y_mu);
        if (fresh_a11y) ui_win_a11y_destroy(fresh_a11y);
        return 0uLL;
    }
    UiWinA11y *old_a11y = s->a11y;
    s->a11y = NULL;
    ReleaseSRWLockExclusive(&s->mu);
    ReleaseSRWLockExclusive(&s->a11y_mu);
    if (old_a11y) ui_win_a11y_destroy(old_a11y);
    if (fresh_a11y) {
        if (!s->headless && s->hwnd) ui_win_a11y_set_hwnd(fresh_a11y, s->hwnd);
        ui_win_a11y_set_scale(fresh_a11y, s->scale, ui_scale_of(s));
    }
    AcquireSRWLockExclusive(&s->a11y_mu);
    AcquireSRWLockExclusive(&s->mu);
    if (ui_shell_core_is_closing(&s->core)) {
        ReleaseSRWLockExclusive(&s->mu);
        ReleaseSRWLockExclusive(&s->a11y_mu);
        if (fresh_a11y) ui_win_a11y_destroy(fresh_a11y);
        return 0uLL;
    }
    UiWinA11y *discard_a11y = NULL;
    if (s->a11y == NULL) {
        s->a11y = fresh_a11y;
    } else {
        discard_a11y = fresh_a11y;
    }
    if (ui_shell_core_live_active(&s->core)) {
        ReleaseSRWLockExclusive(&s->mu);
        ReleaseSRWLockExclusive(&s->a11y_mu);
        if (discard_a11y) ui_win_a11y_destroy(discard_a11y);
        return 0uLL;
    }
    if (s->headless) s->custom_headless = true;
    s->pending_high_surrogate = 0u;
    s->last_mods = 0u;
    s->ime_cursor = (UiImeCursor){ 0 };
    s->ime_preedit_len = 0u;
    s->ime_preedit[0] = '\0';
    s->ime_commits = (UiImeCommitQueue){ 0 };
    bool had_pending = s->quit_pending;
    uint32_t saved_mods = s->quit_pending_mods;
    uint64_t saved_ns = s->quit_pending_ns;
    s->quit_pending = false;
    s->quit_pending_mods = 0u;
    s->quit_pending_ns = 0uLL;
    for (uint32_t src = s->head; src != s->tail; src = (src + 1u) % INBOX_CAP) {
        if (s->inbox[src].kind == EV_QUIT) {
            ui_inbox_latch_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, s->inbox[src].mods, s->inbox[src].t_ns);
        }
    }
    if (had_pending) {
        ui_inbox_latch_quit(&s->quit_pending, &s->quit_pending_mods, &s->quit_pending_ns, saved_mods, saved_ns);
    }
    s->tail = s->head;
    s->queued_resize_synthetic = false;
    (void)flush_quit_locked(s);
    uint64_t ts = mono_ns();
    bool resize_queued = push_locked(s, (HostEvent){
        .kind = EV_RESIZE,
        .mods = 0u,
        .a = (int32_t)(s->w_pt * 16u),
        .b = (int32_t)(s->h_pt * 16u),
        .t_ns = ts,
    });
    s->queued_resize_synthetic = resize_queued;
    bool focused = s->headless ? true : s->focused;
    (void)push_locked(s, (HostEvent){
        .kind = focused ? UI_EV_FOCUS : UI_EV_BLUR,
        .mods = 0u,
        .a = 0,
        .b = 0,
        .t_ns = ts,
    });
    if (s->wake_event) (void)SetEvent(s->wake_event);
    ReleaseSRWLockExclusive(&s->mu);
    ReleaseSRWLockExclusive(&s->a11y_mu);
    if (discard_a11y) ui_win_a11y_destroy(discard_a11y);
    signal_wake_post_hwnd(s);
    return host;
}

// 4. blood_ui_set_visible
uint64_t blood_ui_set_visible(uint64_t host, uint64_t visible) {
    BORROW_SHELL(s, host);
    if (!s || s->headless || !s->hwnd) return 0uLL;
    bool want_hidden = (visible == 0uLL);
    if (s->hidden == want_hidden) return 0uLL;
    s->hidden = want_hidden;
    if (want_hidden) {
        ShowWindow(s->hwnd, SW_HIDE);
    } else {
        ShowWindow(s->hwnd, s->no_key ? SW_SHOWNOACTIVATE : SW_SHOW);
        UpdateWindow(s->hwnd);
    }
    return 1uLL;
}

// 4b. blood_ui_set_title
uint64_t blood_ui_set_title(uint64_t host, const uint8_t *title, uint64_t title_len) {
    BORROW_SHELL(s, host);
    if (!s || (title_len > 0uLL && !title)) return 0uLL;
    size_t tl = 0u;
    if (title && title_len > 0uLL) {
        size_t max_t = title_len < (uint64_t)(sizeof(s->title) - 1u) ? (size_t)title_len : (sizeof(s->title) - 1u);
        const uint8_t *nul = memchr(title, 0, max_t);
        if (nul) max_t = (size_t)(nul - title);
        tl = ui_utf8_clamp(title, max_t, max_t);
        if (tl > 0u) memcpy(s->title, title, tl);
    }
    s->title[tl] = '\0';
    if (s->headless) return 1uLL;
    if (!s->hwnd) return 0uLL;
    wchar_t wtitle[256];
    int wn = tl > 0u ? MultiByteToWideChar(CP_UTF8, 0u, s->title, (int)tl, wtitle, 255) : 0;
    wtitle[wn > 0 ? wn : 0] = L'\0';
    return SetWindowTextW(s->hwnd, wtitle) ? 1uLL : 0uLL;
}

// 4c. blood_ui_set_theme
uint64_t blood_ui_set_theme(uint64_t host, uint64_t light) {
    BORROW_SHELL(s, host);
    if (!s || light > 1uLL) return 0uLL;
    s->theme_light = (light != 0uLL);
    if (s->headless) return 1uLL;
    if (!s->hwnd) return 0uLL;
    BOOL dark = s->theme_light ? FALSE : TRUE;
    HRESULT hr = DwmSetWindowAttribute(s->hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
    return SUCCEEDED(hr) ? 1uLL : 0uLL;
}

// 5. blood_ui_set_window_level
uint64_t blood_ui_set_window_level(uint64_t host, uint64_t level) {
    BORROW_SHELL(s, host);
    if (!s || level > UI_WINDOW_LEVEL_SCREEN_SAVER) return 0uLL;
    if (s->headless || !s->hwnd) return 1uLL;
    HWND z = (level == UI_WINDOW_LEVEL_NORMAL) ? HWND_NOTOPMOST : HWND_TOPMOST;
    SetWindowPos(s->hwnd, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    return 1uLL;
}

// 6. blood_ui_set_logical_size
void blood_ui_set_logical_size(uint64_t host, uint32_t w_pt, uint32_t h_pt) {
    BORROW_SHELL(s, host);
    if (!s || w_pt < 10u || h_pt < 10u) return;
    if (w_pt > 16384u) w_pt = 16384u;
    if (h_pt > 16384u) h_pt = 16384u;
    uint32_t min_w_u = s->min_w_pt > 0.0f ? (uint32_t)ceilf(s->min_w_pt) : 0u;
    uint32_t min_h_u = s->min_h_pt > 0.0f ? (uint32_t)ceilf(s->min_h_pt) : 0u;
    if (w_pt < min_w_u) w_pt = min_w_u;
    if (h_pt < min_h_u) h_pt = min_h_u;
    if (w_pt > 16384u) w_pt = 16384u;
    if (h_pt > 16384u) h_pt = 16384u;

    s->w_pt = w_pt;
    s->h_pt = h_pt;

    resize_hwnd_for_shell(s);
    if (!win_shell_alive(s)) return;
    resize_gpu_for_shell(s);
    AcquireSRWLockExclusive(&s->mu);
    win_patch_synthetic_resize_locked(s);
    ReleaseSRWLockExclusive(&s->mu);
}

// 7. blood_ui_set_min_size
uint64_t blood_ui_set_min_size(uint64_t host, float min_w_pt, float min_h_pt) {
    BORROW_SHELL(s, host);
    if (!s || !isfinite(min_w_pt) || !isfinite(min_h_pt)) return 0uLL;
    s->min_w_pt = clamp_min_dim_pt(min_w_pt);
    s->min_h_pt = clamp_min_dim_pt(min_h_pt);
    uint32_t min_w_u = s->min_w_pt > 0.0f ? (uint32_t)ceilf(s->min_w_pt) : 0u;
    uint32_t min_h_u = s->min_h_pt > 0.0f ? (uint32_t)ceilf(s->min_h_pt) : 0u;
    if (min_w_u > s->w_pt || min_h_u > s->h_pt) {
        uint32_t nw = min_w_u > s->w_pt ? min_w_u : s->w_pt;
        uint32_t nh = min_h_u > s->h_pt ? min_h_u : s->h_pt;
        s->w_pt = nw;
        s->h_pt = nh;
        resize_hwnd_for_shell(s);
        if (!win_shell_alive(s)) return 0uLL;
        resize_gpu_for_shell(s);
        AcquireSRWLockExclusive(&s->mu);
        win_patch_synthetic_resize_locked(s);
        ReleaseSRWLockExclusive(&s->mu);
    }
    return 1uLL;
}

uint64_t blood_ui_set_cursor(uint64_t host, uint32_t kind) {
    uint32_t win_kind = UI_WIN_CURSOR_ARROW;
    switch (kind) {
        case UI_CURSOR_DEFAULT:   win_kind = UI_WIN_CURSOR_ARROW; break;
        case UI_CURSOR_POINTER:   win_kind = UI_WIN_CURSOR_HAND; break;
        case UI_CURSOR_TEXT:      win_kind = UI_WIN_CURSOR_IBEAM; break;
        case UI_CURSOR_RESIZE_EW: win_kind = UI_WIN_CURSOR_SIZE_WE; break;
        case UI_CURSOR_RESIZE_NS: win_kind = UI_WIN_CURSOR_SIZE_NS; break;
        default:                  return 0uLL;
    }
    return ui_win_set_cursor(host, win_kind);
}

uint64_t blood_ui_set_overlay_hits(uint64_t host, const ClipRect *rects, uint64_t rects_len, uint64_t blocking_len) {
    if (blocking_len > rects_len) return 0uLL;
    if (rects_len > (uint64_t)UI_OVERLAY_HIT_CAP || (rects_len > 0uLL && !rects)) return 0uLL;
    BORROW_SHELL(s, host);
    return s ? 1uLL : 0uLL;
}

// 8. blood_ui_toggle_fullscreen
uint64_t blood_ui_toggle_fullscreen(uint64_t host) {
    if (tl_win_in_live_cb) return 0uLL;
    BORROW_SHELL(s, host);
    return s ? toggle_fullscreen_shell(s) : 0uLL;
}

// 9. blood_ui_post_event
uint64_t blood_ui_post_event(uint64_t host, uint64_t kind, uint64_t mods, int64_t a, int64_t b) {
    BORROW_SHELL(s, host);
    if (!s) return 0uLL;
    HostEvent ev = {
        .kind = (uint32_t)kind,
        .mods = (uint32_t)mods,
        .a = (int32_t)a,
        .b = (int32_t)b,
        .t_ns = mono_ns(),
    };
    AcquireSRWLockExclusive(&s->mu);
    s->custom_headless = true;
    bool ok = push_locked(s, ev);
    if (ok && s->wake_event) (void)SetEvent(s->wake_event);
    ReleaseSRWLockExclusive(&s->mu);
    if (ok) signal_wake_post_hwnd(s);
    return ok ? 1uLL : 0uLL;
}

// 10. blood_ui_poll
static uint64_t poll_internal(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap) {
    BORROW_SHELL(s, host);
    if (!s || !ev_buf || ev_cap == 0uLL) return 0uLL;

    if (s->headless) {
        AcquireSRWLockExclusive(&s->mu);
        bool custom = s->custom_headless;
        bool empty = (s->head == s->tail) && !s->quit_pending;
        bool explicit_wake = s->wake_signaled;
        s->wake_signaled = false;
        if (empty && !explicit_wake && s->wake_event) (void)ResetEvent(s->wake_event);
        ReleaseSRWLockExclusive(&s->mu);
        if (!custom) return headless_next_event(s, ev_buf);
        if (ui_shell_core_is_closing(&s->core)) return 0uLL;
        if (empty && !explicit_wake && wait_ms > 0uLL && s->wake_event) {
            DWORD timeout = wait_ms > 2000uLL ? 2000u : (DWORD)wait_ms;
            (void)WaitForSingleObject(s->wake_event, timeout);
        }
        return drain_inbox(s, ev_buf, ev_cap);
    }

    if (ui_shell_core_is_closing(&s->core)) return 0uLL;
    pump_win_messages();
    if (ui_shell_core_is_closing(&s->core)) return 0uLL;

    uint64_t now = mono_ns();
    AcquireSRWLockExclusive(&s->mu);
    bool empty = (s->head == s->tail) && !s->quit_pending;
    bool explicit_wake = s->wake_signaled;
    s->wake_signaled = false;
    if (empty && !explicit_wake && s->wake_event) (void)ResetEvent(s->wake_event);
    ReleaseSRWLockExclusive(&s->mu);

    bool drive_ticks = s->animating || (s->live_frame_limit > 0 && !s->live_quit_sent);
    if (drive_ticks && s->next_tick_ns == 0uLL) {
        s->next_tick_ns = now;
    }
    if (empty && !explicit_wake && !ui_shell_core_is_closing(&s->core)) {
        DWORD timeout = wait_ms > 2000uLL ? 2000u : (DWORD)wait_ms;
        if (drive_ticks) {
            DWORD t = ms_until(s->next_tick_ns, now);
            if (t < timeout) timeout = t;
        }
        if (timeout > 0u) {
            HANDLE handles[1] = { s->wake_event };
            DWORD n_handles = s->wake_event ? 1u : 0u;
            (void)MsgWaitForMultipleObjectsEx(n_handles, handles, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        pump_win_messages();
        if (ui_shell_core_is_closing(&s->core)) return 0uLL;
    }

    now = mono_ns();
    if (drive_ticks && now >= s->next_tick_ns) {
        (void)push_event_shell(s, (HostEvent){ .kind = EV_TICK, .t_ns = now });
        s->next_tick_ns = now + TICK_NS;
    }
    return drain_inbox(s, ev_buf, ev_cap);
}

uint64_t blood_ui_poll(uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap) {
    if (tl_win_in_live_cb) return 0uLL;
    return poll_internal(host, wait_ms, ev_buf, ev_cap);
}

// 11. blood_ui_poll_live
uint64_t blood_ui_poll_live(
    uint64_t host, uint64_t wait_ms, HostEvent *ev_buf, uint64_t ev_cap,
    UiLiveEventFn on_live, uint64_t ctx
) {
    if (!ev_buf || ev_cap == 0uLL || tl_win_in_live_cb) return 0uLL;
    bool entered = on_live && win_live_enter(host);

    UiLiveEventFn prev_fn = tl_win_live_fn;
    uint64_t prev_ctx = tl_win_live_ctx;
    tl_win_live_fn = on_live;
    tl_win_live_ctx = ctx;
    uint64_t n = poll_internal(host, wait_ms, ev_buf, ev_cap);
    tl_win_live_fn = prev_fn;
    tl_win_live_ctx = prev_ctx;

    if (!on_live || n == 0uLL) {
        if (entered) (void)win_live_leave(host);
        return n;
    }
    uint64_t dst = 0uLL;
    for (uint64_t i = 0uLL; i < n; i++) {
        HostEvent ev = ev_buf[i];
        if (ev.kind == EV_RESIZE) {
            bool live = false;
            {
                BORROW_SHELL(s, host);
                if (s) {
                    live = true;
                    float rw = (float)ev.a / 16.0f;
                    float rh = (float)ev.b / 16.0f;
                    if (rw < 10.0f) rw = 10.0f;
                    if (rh < 10.0f) rh = 10.0f;
                    if (s->min_w_pt > rw) rw = s->min_w_pt;
                    if (s->min_h_pt > rh) rh = s->min_h_pt;
                    if (rw > 16384.0f) rw = 16384.0f;
                    if (rh > 16384.0f) rh = 16384.0f;
                    uint32_t nw = (uint32_t)lroundf(rw);
                    uint32_t nh = (uint32_t)lroundf(rh);
                    if (nw != s->w_pt || nh != s->h_pt) {
                        s->w_pt = nw;
                        s->h_pt = nh;
                        resize_gpu_for_shell(s);
                    }
                    ev.a = (int32_t)lroundf(rw * 16.0f);
                    ev.b = (int32_t)lroundf(rh * 16.0f);
                }
            }
            if (!live) {
                if (entered) (void)win_live_leave(host);
                return dst;
            }
            bool entered_here = win_live_enter(host);
            tl_win_in_live_cb = true;
            uint64_t handled = on_live(host, &ev, ctx);
            tl_win_in_live_cb = false;
            if (entered_here) (void)win_live_leave(host);
            if (handled != 0uLL) continue;
        }
        ev_buf[dst++] = ev;
    }
    if (entered) (void)win_live_leave(host);
    return dst;
}

uint64_t blood_ui_gpu_fence(uint64_t host, uint64_t token) {
    BORROW_SHELL(s, host);
    return s ? ui_gpu_pending_fence(s->gpu, token) : 0;
}

// Lower `IconRun` entries into centered DirectWrite `TextRun`s reusing per-shell scratch buffers.
// `UI_CAP_ICONS` stays unset because full-color BGRA8 icon atlasing and `blood_ui_evict_icon` are
// not implemented yet; this keeps SF Symbols, file icons, and emoji visible on Windows.
typedef struct WinIconMap {
    const char *name;
    const char *fluent; // Segoe Fluent Icons / Segoe MDL2 Assets UTF-8 (or emoji UTF-8 when !is_pua)
    const char *ascii;  // Standard Unicode fallback when icon font is absent
    bool        is_pua; // True when `fluent` lives in the icon font's PUA (U+E000..U+F8FF)
} WinIconMap;

static const WinIconMap k_win_icon_map[] = {
    { "star",                       "\xEE\x9C\xB4", "\xE2\x98\x86", true },  // E734 FavoriteStar / ☆
    { "star.fill",                  "\xEE\x9C\xB5", "\xE2\x98\x85", true },  // E735 FavoriteStarFill / ★
    { "folder",                     "\xEE\xA2\xB7", "\xE2\x96\xA1", true },  // E8B7 Folder / □
    { "folder.fill",                "\xEE\xA2\xB7", "\xE2\x96\xA0", true },  // E8B7 Folder / ■
    { "doc",                        "\xEE\xA2\xA5", "\xE2\x96\xA1", true },  // E8A5 Document / □
    { "doc.fill",                   "\xEE\xA2\xA5", "\xE2\x96\xA0", true },  // E8A5 Document / ■
    { "doc.text",                   "\xEE\xA2\xA5", "\xE2\x96\xA1", true },  // E8A5 Document / □
    { "doc.on.doc",                 "\xEE\xA3\x88", "\xE2\x96\xA1", true },  // E8C8 Copy / □
    { "arrow.up",                   "\xEE\x9D\x8A", "\xE2\x86\x91", true },  // E74A Up / ↑
    { "arrow.down",                 "\xEE\x9D\x8B", "\xE2\x86\x93", true },  // E74B Down / ↓
    { "arrow.left",                 "\xEE\x9C\xAB", "\xE2\x86\x90", true },  // E72B Back / ←
    { "arrow.right",                "\xEE\x9C\xAA", "\xE2\x86\x92", true },  // E72A Forward / →
    { "arrow.clockwise",            "\xEE\x9C\xAC", "\xE2\x86\xBB", true },  // E72C Refresh / ↻
    { "arrow.counterclockwise",     "\xEE\x9E\xA7", "\xE2\x86\xBA", true },  // E7A7 Undo / ↺
    { "arrow.up.message.fill",      "\xEE\xA2\xBD", "\xE2\x86\x91", true },  // E8BD Message / ↑
    { "arrow.down.circle",          "\xEE\xA2\x96", "\xE2\x86\x93", true },  // E896 Download / ↓
    { "chevron.up",                 "\xEE\x9C\x8E", "\xE2\x96\xB4", true },  // E70E ChevronUp / ▴
    { "chevron.down",               "\xEE\x9C\x8D", "\xE2\x96\xBE", true },  // E70D ChevronDown / ▾
    { "chevron.left",               "\xEE\x9D\xAB", "\xE2\x97\x82", true },  // E76B ChevronLeft / ◂
    { "chevron.right",              "\xEE\x9D\xAC", "\xE2\x96\xB8", true },  // E76C ChevronRight / ▸
    { "chevron.down.square.fill",   "\xEE\x9C\x8D", "\xE2\x96\xBE", true },  // E70D ChevronDown / ▾
    { "chevron.right.square.fill",  "\xEE\x9D\xAC", "\xE2\x96\xB8", true },  // E76C ChevronRight / ▸
    { "plus",                       "\xEE\x9C\x90", "+", true },               // E710 Add / +
    { "plus.circle",                "\xEE\x9C\x90", "+", true },               // E710 Add / +
    { "plus.circle.fill",           "\xEE\x9C\x90", "+", true },               // E710 Add / +
    { "minus",                      "\xEE\x9C\xB8", "-", true },               // E738 Remove / -
    { "minus.circle",               "\xEE\x9C\xB8", "-", true },               // E738 Remove / -
    { "xmark",                      "\xEE\x9C\x91", "\xC3\x97", true },      // E711 Cancel / ×
    { "xmark.circle",               "\xEE\x9C\x91", "\xC3\x97", true },      // E711 Cancel / ×
    { "xmark.circle.fill",          "\xEE\x9C\x91", "\xC3\x97", true },      // E711 Cancel / ×
    { "checkmark",                  "\xEE\x9C\xBE", "\xE2\x9C\x93", true }, // E73E CheckMark / ✓
    { "checkmark.circle",           "\xEE\x9C\xBE", "\xE2\x9C\x93", true }, // E73E CheckMark / ✓
    { "checkmark.circle.fill",      "\xEE\x9C\xBE", "\xE2\x9C\x93", true }, // E73E CheckMark / ✓
    { "magnifyingglass",            "\xEE\x9C\xA1", "?", true },               // E721 Search / ?
    { "gear",                       "\xEE\x9C\x93", "*", true },               // E713 Settings / *
    { "gearshape",                  "\xEE\x9C\x93", "*", true },               // E713 Settings / *
    { "gearshape.fill",             "\xEE\x9C\x93", "*", true },               // E713 Settings / *
    { "trash",                      "\xEE\x9D\x8D", "\xC3\x97", true },      // E74D Delete / ×
    { "trash.fill",                 "\xEE\x9D\x8D", "\xC3\x97", true },      // E74D Delete / ×
    { "pencil",                     "\xEE\x9C\x8F", "/", true },               // E70F Edit / /
    { "square.and.pencil",          "\xEE\x9C\x8F", "/", true },               // E70F Edit / /
    { "paperplane",                 "\xEE\x9C\xA4", "\xE2\x96\xB8", true }, // E724 Send / ▸
    { "paperplane.fill",            "\xEE\x9C\xA4", "\xE2\x96\xB8", true }, // E724 Send / ▸
    { "bell",                       "\xEE\xAA\x8F", "!", true },               // EA8F Ringer / !
    { "bell.fill",                  "\xEE\xAA\x8F", "!", true },               // EA8F Ringer / !
    { "sparkles",                   "\xEE\x9C\xB4", "*", true },               // E734 FavoriteStar / *
    { "bolt",                       "\xEE\xA5\x85", "!", true },               // E945 LightningBolt / !
    { "bolt.fill",                  "\xEE\xA5\x85", "!", true },               // E945 LightningBolt / !
    { "flame",                      "\xF0\x9F\x94\xA5", "*", false },         // emoji fallback / *
    { "flame.fill",                 "\xF0\x9F\x94\xA5", "*", false },         // emoji fallback / *
    { "pin",                        "\xEE\x9C\x98", "\xE2\x80\xA2", true }, // E718 Pin / •
    { "pin.fill",                   "\xEE\xA1\x80", "\xE2\x80\xA2", true }, // E840 Pinned / •
    { "slider.horizontal.3",        "\xEE\x9C\x9C", "=", true },               // E71C Filter / =
    { "rectangle.split.2x1.fill",   "\xEE\xA2\xA9", "=", true },               // E8A9 ViewAll / =
    { "text.alignleft",             "\xEE\xA3\xA4", "=", true },               // E8E4 AlignLeft / =
    { "message",                    "\xEE\xA2\xBD", "\xE2\x80\xA2", true }, // E8BD Message / •
    { "message.fill",               "\xEE\xA2\xBD", "\xE2\x80\xA2", true }, // E8BD Message / •
    { "bubble.left",                "\xEE\xA2\xBD", "\xE2\x80\xA2", true }, // E8BD Message / •
    { "bubble.left.fill",           "\xEE\xA2\xBD", "\xE2\x80\xA2", true }, // E8BD Message / •
    { "info.circle",                "\xEE\xA5\x86", "i", true },               // E946 Info / i
    { "exclamationmark.triangle",   "\xEE\x9E\xBA", "!", true },               // E7BA Warning / !
    { "play.fill",                  "\xEE\x9D\xA8", "\xE2\x96\xB8", true }, // E768 Play / ▸
    { "pause.fill",                 "\xEE\x9D\xA9", "=", true },               // E769 Pause / =
    { "stop.fill",                  "\xEE\x9C\x9A", "\xE2\x96\xA0", true }, // E71A Stop / ■
    { "ellipsis",                   "\xEE\x9C\x92", "\xE2\x80\xA6", true }, // E712 More / …
    { "line.3.horizontal",          "\xEE\x9C\x80", "=", true },               // E700 GlobalNavButton / =
    { "sidebar.left",               "\xEE\xA2\xA9", "=", true },               // E8A9 ViewAll / =
    { "terminal",                   "\xEE\x9D\x96", ">", true },               // E756 CommandPrompt / >
    { "terminal.fill",              "\xEE\x9D\x96", ">", true },               // E756 CommandPrompt / >
    { "lock",                       "\xEE\x9C\xAE", "\xE2\x80\xA2", true }, // E72E Lock / •
    { "lock.fill",                  "\xEE\x9C\xAE", "\xE2\x80\xA2", true }, // E72E Lock / •
    { "eye",                        "\xEE\x9E\xB3", "o", true },               // E7B3 View / o
    { "eye.slash",                  "\xEE\xA3\xB4", "-", true },               // E8F4 RedEye (MDL2+Fluent) / -
    { "link",                       "\xEE\x9C\x9B", "#", true },               // E71B Link / #
    { "globe",                      "\xEE\x9D\xB4", "o", true },               // E774 Globe / o
    { "clock",                      "\xEE\xA0\xA3", "o", true },               // E823 Recent / o
    { "calendar",                   "\xEE\x9E\x87", "#", true },               // E787 Calendar / #
    { "person",                     "\xEE\x9D\xBB", "o", true },               // E77B Contact / o
    { "person.fill",                "\xEE\x9D\xBB", "o", true },               // E77B Contact / o
    { "house",                      "\xEE\xA0\x8F", "^", true },               // E80F Home / ^
    { "house.fill",                 "\xEE\xA0\x8F", "^", true },               // E80F Home / ^
    { "square.and.arrow.up",        "\xEE\x9C\xAD", "^", true },               // E72D Share / ^
    { "tray",                       "\xEE\xA3\xB1", "=", true },               // E8F1 Library / =
};

static void *win_ensure_buf(void *ptr, size_t *cap, size_t need, size_t elem_size) {
    if (need <= *cap) return ptr;
    if (need > SIZE_MAX / elem_size) return NULL;
    size_t next = *cap ? *cap : 16u;
    while (next < need) {
        if (next > SIZE_MAX / 2u) { next = need; break; }
        next *= 2u;
    }
    if (next > SIZE_MAX / elem_size) next = need;
    void *grown = realloc(ptr, next * elem_size);
    if (!grown) return NULL;
    *cap = next;
    return grown;
}

static bool win_icon_is_folder(const uint8_t *name, uint32_t len) {
    if (len == 6u && memcmp(name, "folder", 6u) == 0) return true;
    return len > 0u && (name[len - 1u] == '/' || name[len - 1u] == '\\');
}

static bool win_utf8_valid(const uint8_t *s, size_t len) {
    return ui_utf8_clamp(s, len, len) == len;
}

static bool win_is_ascii_keycap(const uint8_t *s, size_t len) {
    if (!s || len < 4u) return false;
    bool base = (s[0] == '#' || s[0] == '*' || (s[0] >= '0' && s[0] <= '9'));
    if (!base) return false;
    if (len == 4u) return s[1] == 0xE2u && s[2] == 0x83u && s[3] == 0xA3u; // [0-9#*] + U+20E3
    if (len == 7u) return s[1] == 0xEFu && s[2] == 0xB8u && s[3] == 0x8Fu
                       && s[4] == 0xE2u && s[5] == 0x83u && s[6] == 0xA3u; // [0-9#*] + VS16 + U+20E3
    return false;
}

static bool win_caller_run_valid(const TextRun *tr, const uint8_t *text_bytes, uint64_t text_len, uint32_t orig_cn) {
    if (tr->size_milli == 0u || tr->rgba[3] == 0u) return false;
    if (!isfinite(tr->rect[0]) || !isfinite(tr->rect[1]) || !isfinite(tr->rect[2]) || !isfinite(tr->rect[3])) return false;
    if (!(tr->rect[2] > 1.0f) || !(tr->rect[3] > 1.0f)) return false;
    if (tr->byte_len == 0u || !text_bytes || (uint64_t)tr->byte_off + (uint64_t)tr->byte_len > text_len) return false;
    if ((tr->align & UI_RUN_CLIP_INDEX) != 0u) {
        uint32_t ref_ix = 0u;
        memcpy(&ref_ix, &tr->clip, sizeof(ref_ix));
        bool banded = (tr->align & UI_RUN_BANDED) != 0u;
        if (!(banded && ref_ix == UI_NO_CLIP) && ref_ix >= orig_cn) return false;
    }
    return true;
}

static const char *win_lookup_symbol(const uint8_t *name, uint32_t len, bool has_icon_face, uint8_t *out_face) {
    size_t n = sizeof(k_win_icon_map) / sizeof(k_win_icon_map[0]);
    for (size_t i = 0u; i < n; i++) {
        size_t kl = strlen(k_win_icon_map[i].name);
        if (kl == (size_t)len && memcmp(k_win_icon_map[i].name, name, kl) == 0) {
            if (has_icon_face && k_win_icon_map[i].is_pua) {
                *out_face = (uint8_t)UI_FACE_ICON;
                return k_win_icon_map[i].fluent;
            }
            *out_face = 0u;
            return (!k_win_icon_map[i].is_pua) ? k_win_icon_map[i].fluent : k_win_icon_map[i].ascii;
        }
    }
    *out_face = 0u;
    return "\xE2\x80\xA2"; // • neutral fallback for unmapped SF Symbols
}

static uint16_t win_pack_size_milli(float pt) {
    if (!(pt >= 1.0f)) pt = 1.0f;
    if (pt > 4095.9375f) pt = 4095.9375f;
    long sm = lroundf(pt * 16.0f);
    if (sm < 1L) sm = 1L;
    if (sm > (long)UINT16_MAX) sm = (long)UINT16_MAX;
    return (uint16_t)sm;
}

typedef struct WinOobFilter {
    QuadInst   *quads;
    TriInst    *tris;
    ImageInst  *images;
    StrokeInst *strokes;
} WinOobFilter;

static void win_oob_filter_free(WinOobFilter *f) {
    free(f->quads);
    free(f->tris);
    free(f->images);
    free(f->strokes);
}

// Only called when synthesized banded-icon clips expanded `eff_cn` past `orig_cn`.
// Zero copies on valid frames; on malformed frames with OOB clip indices in [orig_cn, eff_cn),
// drops the OOB entries into temporary buffers (or returns false on OOM to drop synthesized clips).
static bool win_filter_oob_caller_clips(
    uint32_t orig_cn,
    const QuadInst **quads, uint32_t *qn,
    const TriInst **tris, uint32_t *tn,
    const ImageInst **images, uint32_t *in_n,
    const StrokeInst **strokes, uint32_t *sn,
    WinOobFilter *owned
) {
    if (*quads && *qn > 0u) {
        uint32_t keep = 0u;
        for (uint32_t i = 0u; i < *qn; i++) if (inst_clip_ok((*quads)[i].flags, orig_cn)) keep++;
        if (keep < *qn) {
            if (keep > 0u) {
                owned->quads = (QuadInst *)malloc((size_t)keep * sizeof(QuadInst));
                if (!owned->quads) return false;
                uint32_t w = 0u;
                for (uint32_t i = 0u; i < *qn; i++) if (inst_clip_ok((*quads)[i].flags, orig_cn)) owned->quads[w++] = (*quads)[i];
                *quads = owned->quads;
            }
            *qn = keep;
        }
    }
    if (*tris && *tn > 0u) {
        uint32_t keep = 0u;
        for (uint32_t i = 0u; i < *tn; i++) if (clip_ok((*tris)[i].meta[0], orig_cn)) keep++;
        if (keep < *tn) {
            if (keep > 0u) {
                owned->tris = (TriInst *)malloc((size_t)keep * sizeof(TriInst));
                if (!owned->tris) return false;
                uint32_t w = 0u;
                for (uint32_t i = 0u; i < *tn; i++) if (clip_ok((*tris)[i].meta[0], orig_cn)) owned->tris[w++] = (*tris)[i];
                *tris = owned->tris;
            }
            *tn = keep;
        }
    }
    if (*images && *in_n > 0u) {
        uint32_t keep = 0u;
        for (uint32_t i = 0u; i < *in_n; i++) if (inst_clip_ok((*images)[i].flags, orig_cn)) keep++;
        if (keep < *in_n) {
            if (keep > 0u) {
                owned->images = (ImageInst *)malloc((size_t)keep * sizeof(ImageInst));
                if (!owned->images) return false;
                uint32_t w = 0u;
                for (uint32_t i = 0u; i < *in_n; i++) if (inst_clip_ok((*images)[i].flags, orig_cn)) owned->images[w++] = (*images)[i];
                *images = owned->images;
            }
            *in_n = keep;
        }
    }
    if (*strokes && *sn > 0u) {
        uint32_t keep = 0u;
        for (uint32_t i = 0u; i < *sn; i++) if (clip_ok((*strokes)[i].meta[0], orig_cn)) keep++;
        if (keep < *sn) {
            if (keep > 0u) {
                owned->strokes = (StrokeInst *)malloc((size_t)keep * sizeof(StrokeInst));
                if (!owned->strokes) return false;
                uint32_t w = 0u;
                for (uint32_t i = 0u; i < *sn; i++) if (clip_ok((*strokes)[i].meta[0], orig_cn)) owned->strokes[w++] = (*strokes)[i];
                *strokes = owned->strokes;
            }
            *sn = keep;
        }
    }
    return true;
}

static void win_lower_icons(
    WinShell *s,
    const IconRun *icons, uint64_t icon_count,
    const TextRun *runs, uint32_t rn,
    const uint8_t *text_bytes, uint64_t text_len,
    const ClipRect *clips, uint32_t cn,
    const QuadInst **eff_quads, uint32_t *eff_qn,
    const TriInst **eff_tris, uint32_t *eff_tn,
    const ImageInst **eff_images, uint32_t *eff_in,
    const StrokeInst **eff_strokes, uint32_t *eff_sn,
    const TextRun **eff_runs, uint32_t *eff_rn,
    const uint8_t **eff_text, uint64_t *eff_tlen,
    const ClipRect **eff_clips, uint32_t *eff_cn,
    uint32_t *out_ic_prefix,
    WinOobFilter *oob_owned
) {
    if (!s || !icons || icon_count == 0uLL) return;
    if (!text_bytes && text_len > 0uLL) text_len = 0uLL;
    if (text_len > (uint64_t)SIZE_MAX) return;
    uint32_t in_n = (uint32_t)(icon_count < (uint64_t)UINT32_MAX ? icon_count : (uint64_t)UINT32_MAX);
    bool has_icon_face = ui_text_has_icon_face(ui_gpu_text(s->gpu));
    bool copied_text = false;
    bool copied_clips = false;
    uint32_t ic_out = 0u;
    size_t out_tlen = (size_t)text_len;
    uint32_t orig_cn = (clips && cn > 0u) ? (cn < UI_CLIP_CAP ? cn : UI_CLIP_CAP) : 0u;
    uint32_t out_cn = orig_cn;
    uint32_t caller_rn = (runs && rn > 0u) ? rn : 0u;
    uint32_t caller_res = 0u;
    for (uint32_t i = 0u; i < caller_rn && caller_res < UI_CLIP_CAP; i++) {
        if (win_caller_run_valid(&runs[i], text_bytes, text_len, orig_cn)) caller_res++;
    }

    for (uint32_t i = 0u; i < in_n; i++) {
        // Stop once even a single 0-clip lowered icon would displace a valid caller TextRun.
        if ((uint64_t)out_cn + (uint64_t)ic_out + (uint64_t)caller_res + 1uLL > (uint64_t)UI_CLIP_CAP) break;
        const IconRun *ic = &icons[i];
        uint8_t base_kind = ic->kind & UI_ICON_KIND_MASK;
        if (base_kind == UI_ICON_PREWARM || ic->rgba[3] == 0u) continue;
        if (ic->byte_len == 0u || !text_bytes || (uint64_t)ic->byte_off + (uint64_t)ic->byte_len > text_len) continue;
        if (!isfinite(ic->rect[0]) || !isfinite(ic->rect[1]) ||
            !isfinite(ic->rect[2]) || !isfinite(ic->rect[3])) continue;
        if (!(ic->rect[2] > 1.0f) || !(ic->rect[3] > 1.0f)) continue;

        TextRun tr;
        memset(&tr, 0, sizeof(tr));
        tr.rect = ic->rect;
        tr.align = 1u | UI_RUN_TRIM_CAP | (((ic->kind & UI_ICON_OVERLAY) != 0u) ? UI_RUN_OVERLAY : 0u);

        // Validate clip and draw band without committing out_cn until all allocations succeed.
        bool clip_indexed = (ic->kind & UI_ICON_CLIP_INDEX) != 0u;
        uint32_t band = ui_icon_band(ic);
        bool need_synth_clip = false;
        uint32_t reuse_synth_slot = UI_NO_CLIP;
        if (clip_indexed) {
            uint32_t ref_ix = 0u;
            memcpy(&ref_ix, &ic->clip, sizeof(ref_ix));
            // Reject every indexed icon with ref_ix >= orig_cn (including UI_NO_CLIP).
            if (ref_ix >= orig_cn) continue;
            tr.align |= (uint8_t)(UI_RUN_CLIP_INDEX | (band != 0u ? UI_RUN_BANDED : 0u));
            memcpy(&tr.clip, &ref_ix, sizeof(ref_ix));
            memcpy((uint8_t *)&tr.clip + sizeof(uint32_t), &band, sizeof(band));
        } else {
            bool has_clip = (ic->clip[0] != 0.0f || ic->clip[1] != 0.0f ||
                             ic->clip[2] != 0.0f || ic->clip[3] != 0.0f);
            if (has_clip) {
                if (!isfinite(ic->clip[0]) || !isfinite(ic->clip[1]) ||
                    !isfinite(ic->clip[2]) || !isfinite(ic->clip[3]) ||
                    !(ic->clip[2] > 0.0f) || !(ic->clip[3] > 0.0f)) continue;
            }
            if (band != 0u) {
                if (has_clip) {
                    if (copied_clips && out_cn > orig_cn) {
                        uint32_t scan_lo = (out_cn - orig_cn > 64u) ? (out_cn - 64u) : orig_cn;
                        for (uint32_t k = out_cn; k > scan_lo; k--) {
                            uint32_t idx = k - 1u;
                            if (s->icon_clips[idx].rect[0] == ic->clip[0] && s->icon_clips[idx].rect[1] == ic->clip[1] &&
                                s->icon_clips[idx].rect[2] == ic->clip[2] && s->icon_clips[idx].rect[3] == ic->clip[3]) {
                                reuse_synth_slot = idx;
                                break;
                            }
                        }
                    }
                    if (reuse_synth_slot != UI_NO_CLIP) {
                        tr.align |= (uint8_t)(UI_RUN_CLIP_INDEX | UI_RUN_BANDED);
                        memcpy(&tr.clip, &reuse_synth_slot, sizeof(reuse_synth_slot));
                        memcpy((uint8_t *)&tr.clip + sizeof(uint32_t), &band, sizeof(band));
                    } else {
                        need_synth_clip = true;
                    }
                } else {
                    uint32_t none = UI_NO_CLIP;
                    tr.align |= (uint8_t)(UI_RUN_CLIP_INDEX | UI_RUN_BANDED);
                    memcpy(&tr.clip, &none, sizeof(none));
                    memcpy((uint8_t *)&tr.clip + sizeof(uint32_t), &band, sizeof(band));
                }
            } else {
                tr.clip = ic->clip;
            }
        }

        if ((uint64_t)out_cn + (uint64_t)ic_out + (uint64_t)caller_res + (need_synth_clip ? 2uLL : 1uLL) > (uint64_t)UI_CLIP_CAP) {
            continue;
        }

        // Native-tinted file/emoji/multicolor icons encode rgb=(0,0,0) with alpha; use theme ink.
        memcpy(tr.rgba, ic->rgba, 4u);
        bool native_tint = (base_kind == UI_ICON_FILE || base_kind == UI_ICON_EMOJI ||
                            (ic->weight & UI_ICON_MULTICOLOR) != 0u);
        if (native_tint && tr.rgba[0] == 0u && tr.rgba[1] == 0u && tr.rgba[2] == 0u) {
            uint8_t ink = s->theme_light ? 28u : 235u;
            tr.rgba[0] = ink; tr.rgba[1] = ink; tr.rgba[2] = ink;
        }

        const uint8_t *name = text_bytes + ic->byte_off;
        const char *glyph = NULL;
        uint8_t face = 0u;
        bool passthrough = (base_kind == UI_ICON_EMOJI)
                        || (base_kind == UI_ICON_SYMBOL && ((name[0] & 0x80u) != 0u || win_is_ascii_keycap(name, ic->byte_len)));
        if (passthrough) {
            if (!win_utf8_valid(name, ic->byte_len)) continue;
            tr.byte_off = ic->byte_off;
            tr.byte_len = ic->byte_len;
        } else if (base_kind == UI_ICON_FILE) {
            bool is_dir = win_icon_is_folder(name, ic->byte_len);
            if (has_icon_face) {
                face = (uint8_t)UI_FACE_ICON;
                glyph = is_dir ? "\xEE\xA2\xB7" : "\xEE\xA2\xA5";
            } else {
                glyph = is_dir ? "\xE2\x96\xA0" : "\xE2\x96\xA1";
            }
        } else {
            glyph = win_lookup_symbol(name, ic->byte_len, has_icon_face, &face);
        }
        tr.face = face;

        // File and emoji icons ignore size_milli (matching macOS). Symbol icons clamp explicit
        // size_milli to 0.95*side, and face==0 glyphs are fitted against actual shaped advance
        // (scale=0.0f reuses t->scale's cache) so wide emoji/VS16/ZWJ never ellipsize while
        // narrow text/VS15 symbols keep their full size.
        float side = fminf(ic->rect[2], ic->rect[3]);
        float pt;
        if (base_kind == UI_ICON_SYMBOL && ic->size_milli != 0u) {
            float cap_pt = fmaxf(side * 0.95f, 1.0f);
            float req_pt = (float)ic->size_milli / 16.0f;
            pt = req_pt < cap_pt ? req_pt : cap_pt;
        } else {
            pt = side * ((base_kind == UI_ICON_EMOJI) ? 0.65f : 0.8f);
        }
        if (face == 0u && side > 1.0f) {
            const uint8_t *gb = glyph ? (const uint8_t *)glyph : name;
            uint64_t gl_m = glyph ? (uint64_t)strlen(glyph) : (uint64_t)ic->byte_len;
            float fit_pt = pt < 1.0f ? 1.0f : (pt > 4095.9375f ? 4095.9375f : pt);
            float adv = ui_text_measure(ui_gpu_text(s->gpu), 0.0f, gb, gl_m, fit_pt, 0u, NULL, 0u);
            if (isfinite(adv) && adv > side) pt = fit_pt * (side * 0.96f) / adv;
        }
        tr.size_milli = win_pack_size_milli(pt);

        size_t gl = glyph ? strlen(glyph) : 0u;
        if (ic_out == UINT32_MAX || (gl > 0u && out_tlen > (size_t)UINT32_MAX - gl)) break;

        TextRun *nr = (TextRun *)win_ensure_buf(s->icon_runs, &s->icon_runs_cap, (size_t)ic_out + 1u, sizeof(TextRun));
        if (!nr) break;
        s->icon_runs = nr;

        if (gl > 0u) {
            uint8_t *nt = (uint8_t *)win_ensure_buf(s->icon_text, &s->icon_text_cap, out_tlen + gl, 1u);
            if (!nt) break;
            s->icon_text = nt;
        }

        if (need_synth_clip) {
            ClipRect *nc = (ClipRect *)win_ensure_buf(s->icon_clips, &s->icon_clips_cap, (size_t)out_cn + 1u, sizeof(ClipRect));
            if (!nc) break;
            s->icon_clips = nc;
            if (!copied_clips) {
                if (clips && orig_cn > 0u) memcpy(s->icon_clips, clips, (size_t)orig_cn * sizeof(ClipRect));
                copied_clips = true;
            }
            uint32_t slot = out_cn++;
            s->icon_clips[slot] = (ClipRect){ .rect = ic->clip, .radii = { 0.0f, 0.0f, 0.0f, 0.0f } };
            tr.align |= (uint8_t)(UI_RUN_CLIP_INDEX | UI_RUN_BANDED);
            memcpy(&tr.clip, &slot, sizeof(slot));
            memcpy((uint8_t *)&tr.clip + sizeof(uint32_t), &band, sizeof(band));
        }

        if (gl > 0u) {
            if (!copied_text) {
                if (text_bytes && text_len > 0uLL) memcpy(s->icon_text, text_bytes, (size_t)text_len);
                copied_text = true;
            }
            memcpy(s->icon_text + out_tlen, glyph, gl);
            tr.byte_off = (uint32_t)out_tlen;
            tr.byte_len = (uint32_t)gl;
            out_tlen += gl;
        }
        s->icon_runs[ic_out++] = tr;
    }

    if (ic_out == 0u) return;
    uint32_t lowered_count = ic_out;

    // Place lowered icon runs ahead of caller TextRuns (RANK_ICON < RANK_GLYPH) while validating
    // caller runs against the original text_len and orig_cn so OOB runs cannot alias appended data.
    if (caller_rn > UINT32_MAX - ic_out) return;
    if (caller_rn > 0u) {
        TextRun *nr = (TextRun *)win_ensure_buf(s->icon_runs, &s->icon_runs_cap, (size_t)ic_out + (size_t)caller_rn, sizeof(TextRun));
        if (!nr) return;
        s->icon_runs = nr;
        for (uint32_t i = 0u; i < caller_rn; i++) {
            if (!win_caller_run_valid(&runs[i], text_bytes, text_len, orig_cn)) continue;
            TextRun tr = runs[i];
            tr.face = (uint8_t)ui_win_sanitize_caller_face(tr.face);
            s->icon_runs[ic_out++] = tr;
        }
    }

    *eff_runs = s->icon_runs;
    *eff_rn = ic_out;
    if (out_ic_prefix) *out_ic_prefix = lowered_count;
    if (copied_text) {
        *eff_text = s->icon_text;
        *eff_tlen = (uint64_t)out_tlen;
    }
    if (copied_clips && out_cn > orig_cn) {
        const QuadInst *fq = *eff_quads; uint32_t fqn = *eff_qn;
        const TriInst *ft = *eff_tris; uint32_t ftn = *eff_tn;
        const ImageInst *fi = *eff_images; uint32_t fin = *eff_in;
        const StrokeInst *fs = *eff_strokes; uint32_t fsn = *eff_sn;
        if (win_filter_oob_caller_clips(orig_cn, &fq, &fqn, &ft, &ftn, &fi, &fin, &fs, &fsn, oob_owned)) {
            *eff_quads = fq; *eff_qn = fqn;
            *eff_tris = ft; *eff_tn = ftn;
            *eff_images = fi; *eff_in = fin;
            *eff_strokes = fs; *eff_sn = fsn;
            *eff_clips = s->icon_clips;
            *eff_cn = out_cn;
        } else {
            win_oob_filter_free(oob_owned);
            memset(oob_owned, 0, sizeof(*oob_owned));
        }
    }
}

// 12. blood_ui_present_frame
uint64_t blood_ui_present_frame(
    uint64_t host, const QuadInst *quads, uint64_t quad_count, const TriInst *tris, uint64_t tri_count,
    const IconRun *icons, uint64_t icon_count, const TextRun *runs, uint64_t run_count,
    const uint8_t *text_bytes, uint64_t text_len, const StrokeInst *strokes, uint64_t stroke_count,
    const ImageInst *images, uint64_t image_count, const ClipRect *clips, uint64_t clip_count,
    uint64_t flags, uint64_t sidebar_w_milli
) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu) return 0uLL;
    bool offscreen_only = (flags & UI_PRESENT_OFFSCREEN) != 0uLL;
    if (s->hidden && !s->headless && !offscreen_only) {
        if ((flags & 1uLL) == 0uLL) s->animating = false;
        return 0uLL;
    }
    if (!offscreen_only) {
        bool active = (flags & 1uLL) != 0uLL;
        if (active && !s->animating) s->next_tick_ns = mono_ns() + TICK_NS;
        s->animating = active;
    }
    uint32_t qn = (uint32_t)(quad_count < UINT32_MAX ? quad_count : UINT32_MAX);
    uint32_t tn = (uint32_t)(tri_count < UINT32_MAX ? tri_count : UINT32_MAX);
    uint32_t rn = (uint32_t)(run_count < UINT32_MAX ? run_count : UINT32_MAX);
    uint32_t sn = (uint32_t)(stroke_count < UINT32_MAX ? stroke_count : UINT32_MAX);
    uint32_t in = (uint32_t)(image_count < UINT32_MAX ? image_count : UINT32_MAX);
    uint32_t cn = (uint32_t)(clip_count < UINT32_MAX ? clip_count : UINT32_MAX);
    const QuadInst *eff_quads = quads;
    uint32_t eff_qn = qn;
    const TriInst *eff_tris = tris;
    uint32_t eff_tn = tn;
    const ImageInst *eff_images = images;
    uint32_t eff_in = in;
    const StrokeInst *eff_strokes = strokes;
    uint32_t eff_sn = sn;
    const TextRun *eff_runs = runs;
    uint32_t eff_rn = rn;
    const uint8_t *eff_text = text_bytes;
    uint64_t eff_tlen = text_len;
    const ClipRect *eff_clips = clips;
    uint32_t eff_cn = cn;
    uint32_t ic_prefix = 0u;
    WinOobFilter oob_owned;
    memset(&oob_owned, 0, sizeof(oob_owned));
    if (icons && icon_count > 0uLL) {
        win_lower_icons(
            s, icons, icon_count,
            runs, rn, text_bytes, text_len, clips, cn,
            &eff_quads, &eff_qn, &eff_tris, &eff_tn,
            &eff_images, &eff_in, &eff_strokes, &eff_sn,
            &eff_runs, &eff_rn, &eff_text, &eff_tlen,
            &eff_clips, &eff_cn, &ic_prefix, &oob_owned
        );
    }
    ui_gpu_set_icon_run_prefix(s->gpu, ic_prefix);
    if (eff_runs == runs && runs && eff_rn > 0u) {
        bool dirty_face = false;
        for (uint32_t i = 0u; i < eff_rn; i++) {
            if (runs[i].face > UI_FACE_TABULAR_MONO && runs[i].face < UI_FACE_USER) { dirty_face = true; break; }
        }
        if (dirty_face) {
            TextRun *nr = (TextRun *)win_ensure_buf(s->icon_runs, &s->icon_runs_cap, (size_t)eff_rn, sizeof(TextRun));
            if (nr) {
                s->icon_runs = nr;
                for (uint32_t i = 0u; i < eff_rn; i++) {
                    TextRun tr = runs[i];
                    tr.face = (uint8_t)ui_win_sanitize_caller_face(tr.face);
                    s->icon_runs[i] = tr;
                }
                eff_runs = s->icon_runs;
            } else {
                eff_rn = 0u;
            }
        }
    }
    uint64_t us = ui_gpu_render(
        s->gpu,
        eff_quads, eff_qn,
        eff_tris, eff_tn,
        eff_runs, eff_rn, eff_text, eff_tlen,
        eff_strokes, eff_sn,
        eff_images, eff_in,
        eff_clips, eff_cn,
        (float)sidebar_w_milli / 256.0f,
        flags
    );
    win_oob_filter_free(&oob_owned);
    if (!offscreen_only && s->uses_dcomp) {
        (void)sync_dcomp_swapchain(s);
    }
    if (!offscreen_only && !s->headless && s->live_frame_limit > 0) {
        s->live_frames_presented++;
        if (s->live_frames_presented >= (uint32_t)s->live_frame_limit && !s->live_quit_sent) {
            s->live_quit_sent = true;
            (void)push_event_shell(s, (HostEvent){ .kind = EV_QUIT, .t_ns = mono_ns() });
            signal_wake(s);
        }
    }
    if (s->headless) {
        uint64_t kind_bits = flags & 6uLL;
        s->last_quads = qn;
        s->last_runs = rn;
        s->last_strokes = sn;
        s->last_images = in;
        if (kind_bits == 2uLL) s->paint_n++;
        if (kind_bits == 4uLL) s->relayout_n++;
        if (kind_bits == 6uLL) s->rebuild_n++;
        if (s->gpu_n < BENCH_MAX) s->gpu_us[s->gpu_n++] = us;
    }
    return us;
}

// 13. blood_ui_font
uint64_t blood_ui_font(uint64_t host, uint64_t face, const uint8_t *spec, uint64_t spec_len, uint64_t weight) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || face > 255uLL) return 0uLL;
    return ui_gpu_register_face(s->gpu, (uint32_t)face, spec, spec_len, (uint32_t)(weight > 4uLL ? 4u : weight)) ? 1uLL : 0uLL;
}

// 14. blood_ui_measure_text
float blood_ui_measure_text(
    uint64_t host, const uint8_t *text, uint64_t text_len, float size_pt, uint64_t weight,
    const uint8_t *family, uint64_t family_len
) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu) return 0.0f;
    return ui_text_measure(
        ui_gpu_text(s->gpu), effective_scale(s), text, text_len, size_pt,
        (uint32_t)(weight < UI_FACE_SLOTS ? weight : 0u), family, family_len
    );
}

// 14b. blood_ui_font_metrics
uint64_t blood_ui_font_metrics(uint64_t host, float size_pt, uint64_t face, float *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || !out || out_cap < 4uLL || face > (uint64_t)UINT32_MAX) return 0uLL;
    UiText *t = ui_gpu_text(s->gpu);
    if (!t) return 0uLL;
    float m[4] = { 0 };
    if (!ui_text_font_metrics(t, size_pt, (uint32_t)face, m)) return 0uLL;
    memcpy(out, m, sizeof m);
    return 4uLL;
}

// 15. blood_ui_image
uint64_t blood_ui_image(uint64_t host, uint64_t image, const uint8_t *rgba, uint64_t rgba_len, uint64_t w, uint64_t h) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || image > UINT32_MAX || w > UINT32_MAX || h > UINT32_MAX) return 0uLL;
    return (uint64_t)ui_gpu_upload_image(s->gpu, (uint32_t)image, rgba, rgba_len, (uint32_t)w, (uint32_t)h);
}

// 16. blood_ui_image_release
uint64_t blood_ui_image_release(uint64_t host, uint64_t image) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || image == 0uLL || image > UINT32_MAX) return 0uLL;
    ui_gpu_release_image(s->gpu, (uint32_t)image);
    return 1uLL;
}

// 17. blood_ui_screenshot
uint64_t blood_ui_screenshot(uint64_t host, const uint8_t *path, uint64_t path_len) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || !path || path_len == 0uLL || path_len >= 4096uLL) return 0uLL;
    if (memchr(path, 0, (size_t)path_len) != NULL) return 0uLL;
    char cpath[4096];
    memcpy(cpath, path, (size_t)path_len);
    cpath[path_len] = '\0';
    return ui_gpu_save_png(s->gpu, cpath) ? 1uLL : 0uLL;
}

// 18. blood_ui_read_pixels
uint64_t blood_ui_read_pixels(uint64_t host, uint8_t *dst, uint64_t dst_cap) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu) return 0uLL;
    return ui_gpu_read_pixels(s->gpu, dst, dst_cap);
}

// 19. blood_ui_display_at_pointer
uint64_t blood_ui_display_at_pointer(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !out || out_cap < 1uLL || s->headless) return 0uLL;
    POINT pt = { 0, 0 };
    HMONITOR mon = NULL;
    if (GetCursorPos(&pt)) {
        mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    }
    if (!mon && s->hwnd) {
        mon = MonitorFromWindow(s->hwnd, MONITOR_DEFAULTTONEAREST);
    }
    return fill_win_display_metrics(mon, s->hwnd, out) ? 1uLL : 0uLL;
}

// 20. blood_ui_window_display
uint64_t blood_ui_window_display(uint64_t host, UiDisplayMetrics *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !out || out_cap < 1uLL || s->headless || !s->hwnd) return 0uLL;
    HMONITOR mon = MonitorFromWindow(s->hwnd, MONITOR_DEFAULTTONEAREST);
    return fill_win_display_metrics(mon, s->hwnd, out) ? 1uLL : 0uLL;
}

// 21. blood_ui_set_ui_scale
uint64_t blood_ui_set_ui_scale(uint64_t host, uint64_t scale_milli) {
    BORROW_SHELL(s, host);
    if (!s || scale_milli == 0uLL) return 0uLL;
    if (scale_milli < 750uLL) scale_milli = 750uLL;
    if (scale_milli > 1600uLL) scale_milli = 1600uLL;
    float next_ui = (float)scale_milli / 1000.0f;
    if (fabsf(next_ui - ui_scale_of(s)) < 0.0005f) return 1uLL;
    s->ui_scale = next_ui;
    AcquireSRWLockShared(&s->a11y_mu);
    if (s->a11y) ui_win_a11y_set_scale(s->a11y, s->scale, next_ui);
    ReleaseSRWLockShared(&s->a11y_mu);
    resize_hwnd_for_shell(s);
    if (!win_shell_alive(s)) return 0uLL;
    resize_gpu_for_shell(s);
    return 1uLL;
}

// 22. blood_ui_ui_scale
float blood_ui_ui_scale(uint64_t host) {
    BORROW_SHELL(s, host);
    return ui_scale_of(s);
}

// 23. blood_ui_register_hotkey
static uint64_t unregister_hotkey_locked_slot(WinShell *s, uint32_t id) {
    for (uint32_t i = 0u; i < MAX_HOTKEYS; i++) {
        if (s->hotkeys[i].used && s->hotkeys[i].id == id) {
            if (!s->headless && s->hwnd) (void)UnregisterHotKey(s->hwnd, (int)id);
            s->hotkeys[i].used = false;
            s->hotkeys[i].id = 0u;
            return 1uLL;
        }
    }
    return 0uLL;
}

uint64_t blood_ui_register_hotkey(uint64_t host, uint64_t id, uint64_t key_code, uint64_t mods) {
    BORROW_SHELL(s, host);
    if (!s || id == 0uLL || id > 0xBFFFuLL || key_code > UINT32_MAX) return 0uLL;
    (void)unregister_hotkey_locked_slot(s, (uint32_t)id);
    int free_i = -1;
    for (int i = 0; i < (int)MAX_HOTKEYS && free_i < 0; i++) {
        if (!s->hotkeys[i].used) free_i = i;
    }
    if (free_i < 0) return 0uLL;
    if (!s->headless && s->hwnd) {
        UINT fs = MOD_NOREPEAT;
        if ((mods & UI_MOD_CMD) != 0uLL)   fs |= MOD_CONTROL;
        if ((mods & UI_MOD_SHIFT) != 0uLL) fs |= MOD_SHIFT;
        if ((mods & UI_MOD_OPT) != 0uLL)   fs |= MOD_ALT;
        if ((mods & UI_MOD_CTRL) != 0uLL)  fs |= MOD_WIN;
        if (!RegisterHotKey(s->hwnd, (int)id, fs, (UINT)key_code)) return 0uLL;
    }
    s->hotkeys[free_i].used = true;
    s->hotkeys[free_i].id = (uint32_t)id;
    return 1uLL;
}

// 24. blood_ui_unregister_hotkey
uint64_t blood_ui_unregister_hotkey(uint64_t host, uint64_t id) {
    BORROW_SHELL(s, host);
    if (!s || id > UINT32_MAX) return 0uLL;
    return unregister_hotkey_locked_slot(s, (uint32_t)id);
}

// 25. blood_ui_set_glass (UI_CAP_GLASS unset until D3D12 implements per-quad QUAD_FROST)
uint64_t blood_ui_set_glass(uint64_t host, const GlassKnobs *knobs, uint64_t count) {
    (void)host; (void)knobs; (void)count;
    return 0uLL;
}

// 26. blood_ui_upload_external_pixels
uint64_t blood_ui_upload_external_pixels(
    uint64_t host, uint64_t slot, const uint8_t *pixels, uint64_t pixels_len,
    uint64_t w, uint64_t h, uint64_t row_bytes, uint64_t order
) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || slot == 0uLL || slot > UI_MAX_EXTERNAL
        || w > UINT32_MAX || h > UINT32_MAX || row_bytes > UINT32_MAX || order > UINT32_MAX) {
        return 0uLL;
    }
    return ui_gpu_upload_external_pixels(
        s->gpu, (uint32_t)slot, pixels, pixels_len,
        (uint32_t)w, (uint32_t)h, (uint32_t)row_bytes, (uint32_t)order
    ) ? 1uLL : 0uLL;
}

// 27. blood_ui_clear_external_texture
uint64_t blood_ui_clear_external_texture(uint64_t host, uint64_t slot) {
    BORROW_SHELL(s, host);
    if (!s || !s->gpu || slot == 0uLL || slot > UI_MAX_EXTERNAL) return 0uLL;
    return ui_gpu_clear_external_texture(s->gpu, (uint32_t)slot) ? 1uLL : 0uLL;
}

// 28. blood_ui_evict_icon (UI_CAP_ICONS unset)
uint64_t blood_ui_evict_icon(uint64_t host, const uint8_t *key, uint64_t key_len) {
    (void)host; (void)key; (void)key_len;
    return 0uLL;
}

// 29. blood_ui_haptic (UI_CAP_HAPTICS unset)
uint64_t blood_ui_haptic(uint64_t host, uint64_t kind) {
    (void)host; (void)kind;
    return 0uLL;
}

// 30. blood_ui_set_screen_share_private
uint64_t blood_ui_set_screen_share_private(uint64_t host, uint64_t hidden) {
    BORROW_SHELL(s, host);
    if (!s || hidden > 1uLL) return 0uLL;
    s->screen_share_private = (hidden != 0uLL);
    if (s->headless || !s->hwnd) return 1uLL;
    return SetWindowDisplayAffinity(s->hwnd, s->screen_share_private ? WDA_EXCLUDEFROMCAPTURE : WDA_NONE) ? 1uLL : 0uLL;
}

// 31. blood_ui_set_dock_icon_visible (UI_CAP_DOCK_ICON unset)
uint64_t blood_ui_set_dock_icon_visible(uint64_t host, uint64_t visible) {
    (void)host; (void)visible;
    return 0uLL;
}

// 32. blood_ui_panel_has_key_focus
uint64_t blood_ui_panel_has_key_focus(uint64_t host) {
    BORROW_SHELL(s, host);
    if (!s) return 0uLL;
    if (s->headless || !s->is_panel || s->hidden || !s->hwnd) return 1uLL;
    return (GetForegroundWindow() == s->hwnd) ? 1uLL : 0uLL;
}

// 33. blood_ui_panel_origin
uint64_t blood_ui_panel_origin(uint64_t host, float *xy_out, uint64_t xy_cap) {
    BORROW_SHELL(s, host);
    if (!s || !xy_out || xy_cap < 2uLL) return 0uLL;
    if (!s->headless && s->hwnd) {
        RECT r = { 0 };
        if (GetWindowRect(s->hwnd, &r)) {
            float sc = s->scale > 0.0f ? s->scale : 1.0f;
            xy_out[0] = (float)r.left / sc;
            xy_out[1] = (float)r.top / sc;
            return 1uLL;
        }
    }
    if (s->has_origin) {
        xy_out[0] = s->win_x;
        xy_out[1] = s->win_y;
        return 1uLL;
    }
    return 0uLL;
}

// 34. blood_ui_set_panel_origin
uint64_t blood_ui_set_panel_origin(uint64_t host, float x, float y) {
    BORROW_SHELL(s, host);
    if (!s || !isfinite(x) || !isfinite(y)) return 0uLL;
    s->has_origin = true;
    s->win_x = x;
    s->win_y = y;
    if (s->headless || !s->hwnd) return 1uLL;
    float sc = s->scale > 0.0f ? s->scale : 1.0f;
    int px = (int)llround((double)x * (double)sc);
    int py = (int)llround((double)y * (double)sc);
    RECT cur = { 0 };
    if (GetWindowRect(s->hwnd, &cur)) {
        RECT want = { px, py, px + (cur.right - cur.left), py + (cur.bottom - cur.top) };
        HMONITOR mon = MonitorFromRect(&want, MONITOR_DEFAULTTONULL);
        if (mon != NULL) {
            SetWindowPos(s->hwnd, NULL, px, py, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    return 1uLL;
}

// 35. blood_ui_hide_to_app (UI_CAP_HIDE_TO_APP unset)
uint64_t blood_ui_hide_to_app(uint64_t host, int32_t target_pid) {
    (void)host; (void)target_pid;
    return 0uLL;
}

// 36. blood_ui_launch_prev_pid (UI_CAP_HIDE_TO_APP unset)
int32_t blood_ui_launch_prev_pid(uint64_t host) {
    (void)host;
    return 0;
}

// 37. blood_ui_reload_shaders (UI_CAP_SHADER_RELOAD unset)
uint64_t blood_ui_reload_shaders(uint64_t host, const uint8_t *msl_src, uint64_t msl_len) {
    (void)host; (void)msl_src; (void)msl_len;
    return 0uLL;
}

// 38. blood_ui_shader_reload_status (UI_CAP_SHADER_RELOAD unset)
uint64_t blood_ui_shader_reload_status(uint64_t host, uint8_t *msg_out, uint64_t msg_cap) {
    (void)host; (void)msg_out; (void)msg_cap;
    return 0uLL;
}

// 39. blood_ui_a11y_update
uint64_t blood_ui_a11y_update(
    uint64_t host,
    const UiA11yNode *nodes, uint64_t node_count,
    const uint64_t *removed, uint64_t removed_count,
    const uint8_t *text_bytes, uint64_t text_len,
    uint64_t focus_id, uint64_t focus_changed
) {
    BORROW_SHELL(s, host);
    if (!s) return 0uLL;
    AcquireSRWLockShared(&s->a11y_mu);
    UiWinA11y *a = s->a11y;
    uint64_t ok = 0uLL;
    if (a) {
        ok = ui_win_a11y_update(
            a, nodes, node_count, removed, removed_count,
            text_bytes, text_len, focus_id, focus_changed != 0uLL
        ) ? 1uLL : 0uLL;
    }
    ReleaseSRWLockShared(&s->a11y_mu);
    return ok;
}

// 40. blood_ui_a11y_announce
uint64_t blood_ui_a11y_announce(uint64_t host, const uint8_t *text, uint64_t text_len, uint64_t polite) {
    BORROW_SHELL(s, host);
    if (!s || !text || text_len == 0uLL) return 0uLL;
    AcquireSRWLockShared(&s->a11y_mu);
    UiWinA11y *a = s->a11y;
    uint64_t ok = (a && ui_win_a11y_announce(a, text, text_len, polite != 0uLL)) ? 1uLL : 0uLL;
    ReleaseSRWLockShared(&s->a11y_mu);
    return ok;
}

// 41. blood_ui_set_ime_cursor
uint64_t blood_ui_set_ime_cursor(uint64_t host, const UiImeCursor *cursor, uint64_t count) {
    BORROW_SHELL(s, host);
    if (!s || !cursor || count == 0uLL) return 0uLL;
    UiImeCursor next = cursor[0];
    bool deactivated = false;
    AcquireSRWLockExclusive(&s->mu);
    deactivated = (s->ime_cursor.active != 0u && next.active == 0u);
    s->ime_cursor = next;
    if (next.active == 0u) {
        s->ime_preedit_len = 0u;
        s->ime_preedit[0] = '\0';
    }
    ReleaseSRWLockExclusive(&s->mu);

    if (!s->headless && s->hwnd) {
        if (deactivated) {
            HIMC himc = ImmGetContext(s->hwnd);
            if (himc) {
                (void)ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0u);
                ImmReleaseContext(s->hwnd, himc);
            }
        } else if (next.active != 0u) {
            sync_ime_windows(s);
        }
    }
    return 1uLL;
}

// 42. blood_ui_ime_preedit
uint64_t blood_ui_ime_preedit(uint64_t host, uint8_t *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !out || out_cap == 0uLL) return 0uLL;
    size_t cap = out_cap > (uint64_t)UI_IME_BUF_CAP ? (size_t)UI_IME_BUF_CAP : (size_t)out_cap;
    uint64_t n = 0uLL;
    AcquireSRWLockShared(&s->mu);
    if (s->ime_preedit_len > 0u) {
        n = (uint64_t)ui_utf8_clamp((const uint8_t *)s->ime_preedit, s->ime_preedit_len, cap);
        if (n > 0uLL) memcpy(out, s->ime_preedit, (size_t)n);
        if (n < (uint64_t)cap) out[n] = 0u;
    }
    ReleaseSRWLockShared(&s->mu);
    return n;
}

// 43. blood_ui_ime_commit
uint64_t blood_ui_ime_commit(uint64_t host, uint8_t *out, uint64_t out_cap) {
    BORROW_SHELL(s, host);
    if (!s || !out || out_cap == 0uLL) return 0uLL;
    size_t cap = out_cap > (uint64_t)UI_IME_BUF_CAP ? (size_t)UI_IME_BUF_CAP : (size_t)out_cap;
    uint64_t n = 0uLL;
    AcquireSRWLockExclusive(&s->mu);
    n = (uint64_t)ui_ime_commit_queue_pop(&s->ime_commits, out, cap);
    ReleaseSRWLockExclusive(&s->mu);
    return n;
}

// 44. blood_ui_watch_fd (unsupported on Windows; returns 0 cleanly)
uint64_t blood_ui_watch_fd(uint64_t host, int32_t fd, uint32_t event_kind) {
    (void)host; (void)fd; (void)event_kind;
    return 0uLL;
}

// 45. blood_ui_rearm_fd (unsupported on Windows; returns 0 cleanly)
uint64_t blood_ui_rearm_fd(uint64_t watch) {
    (void)watch;
    return 0uLL;
}

// 46. blood_ui_unwatch_fd (unsupported on Windows; returns 0 cleanly)
uint64_t blood_ui_unwatch_fd(uint64_t watch) {
    (void)watch;
    return 0uLL;
}

// 47. blood_ui_font_features (unsupported on Windows; returns 0 cleanly)
uint64_t blood_ui_font_features(uint64_t host, uint64_t face, const uint8_t *features, uint64_t features_len) {
    (void)host; (void)face; (void)features; (void)features_len;
    return 0uLL;
}

// 48. blood_ui_wait
void blood_ui_wait(uint64_t wait_ms) {
    if (wait_ms == 0uLL || tl_win_in_live_cb) return;
    DWORD timeout = wait_ms > 2000uLL ? 2000u : (DWORD)wait_ms;
    (void)MsgWaitForMultipleObjectsEx(0u, NULL, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    pump_win_messages();
}

// Windows has no native caret map: pkg/ui/field_offsets.blood lays the line out in Blood
// over blood_ui_measure_text when this returns 0.
uint64_t blood_ui_field_offsets(uint64_t host, const uint8_t *text, uint64_t len, float size,
                                uint64_t face, const uint64_t *bytes, uint64_t count,
                                float *out, uint64_t cap) {
    (void)host; (void)text; (void)len; (void)size; (void)face; (void)bytes; (void)count; (void)out; (void)cap;
    return 0uLL;
}

uint64_t blood_ui_clipboard_read(uint64_t host, uint8_t *out, uint64_t cap) {
    return ui_win_clipboard_get_utf8(host, out, cap);
}
uint64_t blood_ui_clipboard_write(uint64_t host, const uint8_t *text, uint64_t len) {
    return ui_win_clipboard_set_utf8(host, text, len) ? 1 : 0;
}
