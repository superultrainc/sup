// Minimal pure-C23 COM vtable declarations for DirectWrite (dwrite.lib), matching Windows SDK
// <dwrite.h> / <dwrite_1.h> / <dwrite_2.h> / <dwrite_3.h> on x86_64-pc-windows-msvc.
// Needed because Microsoft's DirectWrite headers are C++-only (no MIDL COBJMACROS C bindings).
#pragma once
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <unknwn.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum DWRITE_FACTORY_TYPE {
    DWRITE_FACTORY_TYPE_SHARED = 0,
    DWRITE_FACTORY_TYPE_ISOLATED = 1
} DWRITE_FACTORY_TYPE;

typedef enum DWRITE_FONT_WEIGHT {
    DWRITE_FONT_WEIGHT_THIN = 100,
    DWRITE_FONT_WEIGHT_EXTRA_LIGHT = 200,
    DWRITE_FONT_WEIGHT_LIGHT = 300,
    DWRITE_FONT_WEIGHT_SEMI_LIGHT = 350,
    DWRITE_FONT_WEIGHT_NORMAL = 400,
    DWRITE_FONT_WEIGHT_REGULAR = 400,
    DWRITE_FONT_WEIGHT_MEDIUM = 500,
    DWRITE_FONT_WEIGHT_SEMI_BOLD = 600,
    DWRITE_FONT_WEIGHT_BOLD = 700,
    DWRITE_FONT_WEIGHT_EXTRA_BOLD = 800,
    DWRITE_FONT_WEIGHT_BLACK = 900
} DWRITE_FONT_WEIGHT;

typedef enum DWRITE_FONT_STRETCH {
    DWRITE_FONT_STRETCH_UNDEFINED = 0,
    DWRITE_FONT_STRETCH_NORMAL = 5
} DWRITE_FONT_STRETCH;

typedef enum DWRITE_FONT_STYLE {
    DWRITE_FONT_STYLE_NORMAL = 0,
    DWRITE_FONT_STYLE_OBLIQUE = 1,
    DWRITE_FONT_STYLE_ITALIC = 2
} DWRITE_FONT_STYLE;

typedef enum DWRITE_MEASURING_MODE {
    DWRITE_MEASURING_MODE_NATURAL = 0,
    DWRITE_MEASURING_MODE_GDI_CLASSIC = 1,
    DWRITE_MEASURING_MODE_GDI_NATURAL = 2
} DWRITE_MEASURING_MODE;

typedef enum DWRITE_RENDERING_MODE1 {
    DWRITE_RENDERING_MODE1_DEFAULT = 0,
    DWRITE_RENDERING_MODE1_ALIASED = 1,
    DWRITE_RENDERING_MODE1_GDI_CLASSIC = 2,
    DWRITE_RENDERING_MODE1_GDI_NATURAL = 3,
    DWRITE_RENDERING_MODE1_NATURAL = 4,
    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC = 5,
    DWRITE_RENDERING_MODE1_OUTLINE = 6,
    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC_DOWNSAMPLED = 7
} DWRITE_RENDERING_MODE1;

typedef enum DWRITE_GRID_FIT_MODE {
    DWRITE_GRID_FIT_MODE_DEFAULT = 0,
    DWRITE_GRID_FIT_MODE_DISABLED = 1,
    DWRITE_GRID_FIT_MODE_ENABLED = 2
} DWRITE_GRID_FIT_MODE;

typedef enum DWRITE_TEXT_ANTIALIAS_MODE {
    DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE = 0,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE = 1
} DWRITE_TEXT_ANTIALIAS_MODE;

typedef enum DWRITE_TEXTURE_TYPE {
    DWRITE_TEXTURE_ALIASED_1x1 = 0,
    DWRITE_TEXTURE_CLEARTYPE_3x1 = 1
} DWRITE_TEXTURE_TYPE;

typedef enum DWRITE_READING_DIRECTION {
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT = 0,
    DWRITE_READING_DIRECTION_RIGHT_TO_LEFT = 1
} DWRITE_READING_DIRECTION;

typedef enum DWRITE_SCRIPT_SHAPES {
    DWRITE_SCRIPT_SHAPES_DEFAULT = 0,
    DWRITE_SCRIPT_SHAPES_NO_VISUAL = 1
} DWRITE_SCRIPT_SHAPES;

typedef struct DWRITE_FONT_METRICS {
    UINT16 designUnitsPerEm;
    UINT16 ascent;
    UINT16 descent;
    INT16  lineGap;
    UINT16 capHeight;
    UINT16 xHeight;
    INT16  underlinePosition;
    UINT16 underlineThickness;
    INT16  strikethroughPosition;
    UINT16 strikethroughThickness;
} DWRITE_FONT_METRICS;
_Static_assert(sizeof(DWRITE_FONT_METRICS) == 20, "DWRITE_FONT_METRICS size");

typedef struct DWRITE_GLYPH_OFFSET {
    FLOAT advanceOffset;
    FLOAT ascenderOffset;
} DWRITE_GLYPH_OFFSET;
_Static_assert(sizeof(DWRITE_GLYPH_OFFSET) == 8, "DWRITE_GLYPH_OFFSET size");

typedef struct DWRITE_MATRIX {
    FLOAT m11;
    FLOAT m12;
    FLOAT m21;
    FLOAT m22;
    FLOAT dx;
    FLOAT dy;
} DWRITE_MATRIX;
_Static_assert(sizeof(DWRITE_MATRIX) == 24, "DWRITE_MATRIX size");

typedef struct DWRITE_SCRIPT_ANALYSIS {
    UINT16               script;
    DWRITE_SCRIPT_SHAPES shapes;
} DWRITE_SCRIPT_ANALYSIS;
_Static_assert(sizeof(DWRITE_SCRIPT_ANALYSIS) == 8, "DWRITE_SCRIPT_ANALYSIS size");

typedef struct DWRITE_SHAPING_TEXT_PROPERTIES {
    UINT16 bits;
} DWRITE_SHAPING_TEXT_PROPERTIES;
_Static_assert(sizeof(DWRITE_SHAPING_TEXT_PROPERTIES) == 2, "DWRITE_SHAPING_TEXT_PROPERTIES size");

typedef struct DWRITE_SHAPING_GLYPH_PROPERTIES {
    UINT16 bits;
} DWRITE_SHAPING_GLYPH_PROPERTIES;
_Static_assert(sizeof(DWRITE_SHAPING_GLYPH_PROPERTIES) == 2, "DWRITE_SHAPING_GLYPH_PROPERTIES size");

typedef struct DWRITE_GLYPH_METRICS {
    INT32  leftSideBearing;
    UINT32 advanceWidth;
    INT32  rightSideBearing;
    INT32  topSideBearing;
    UINT32 advanceHeight;
    INT32  bottomSideBearing;
    INT32  verticalOriginY;
} DWRITE_GLYPH_METRICS;
_Static_assert(sizeof(DWRITE_GLYPH_METRICS) == 28, "DWRITE_GLYPH_METRICS size");

// Forward COM interface declarations.
typedef struct IDWriteLocalizedStrings  IDWriteLocalizedStrings;
typedef struct IDWriteFontFile          IDWriteFontFile;
typedef struct IDWriteFontFace          IDWriteFontFace;
typedef struct IDWriteFont              IDWriteFont;
typedef struct IDWriteFontFamily        IDWriteFontFamily;
typedef struct IDWriteFontCollection    IDWriteFontCollection;
typedef struct IDWriteFontCollection1   IDWriteFontCollection1;
typedef struct IDWriteFontSet           IDWriteFontSet;
typedef struct IDWriteFontSetBuilder    IDWriteFontSetBuilder;
typedef struct IDWriteFontSetBuilder1   IDWriteFontSetBuilder1;
typedef struct IDWriteFontFallback      IDWriteFontFallback;
typedef struct IDWriteGlyphRunAnalysis  IDWriteGlyphRunAnalysis;
typedef struct IDWriteTextAnalysisSource IDWriteTextAnalysisSource;
typedef struct IDWriteTextAnalysisSink  IDWriteTextAnalysisSink;
typedef struct IDWriteTextAnalyzer      IDWriteTextAnalyzer;
typedef struct IDWriteFactory3          IDWriteFactory3;

typedef struct DWRITE_GLYPH_RUN {
    IDWriteFontFace           *fontFace;
    FLOAT                      fontEmSize;
    UINT32                     glyphCount;
    const UINT16              *glyphIndices;
    const FLOAT               *glyphAdvances;
    const DWRITE_GLYPH_OFFSET *glyphOffsets;
    BOOL                       isSideways;
    UINT32                     bidiLevel;
} DWRITE_GLYPH_RUN;
_Static_assert(sizeof(DWRITE_GLYPH_RUN) == 48, "DWRITE_GLYPH_RUN size");
_Static_assert(offsetof(DWRITE_GLYPH_RUN, glyphIndices) == 16, "DWRITE_GLYPH_RUN.glyphIndices");
_Static_assert(offsetof(DWRITE_GLYPH_RUN, isSideways) == 40, "DWRITE_GLYPH_RUN.isSideways");

// IIDs (exact values from Windows SDK dwrite*.h).
static const GUID UI_IID_IDWriteFactory3 = {
    0x9A1B41C3, 0xD3BB, 0x466A, { 0x87, 0xFC, 0xFE, 0x67, 0x55, 0x6A, 0x3B, 0x65 }
};
static const GUID UI_IID_IDWriteFontSetBuilder1 = {
    0x3FF7715F, 0x3CDC, 0x4DC6, { 0x9B, 0x72, 0xEC, 0x56, 0x21, 0xDC, 0xCA, 0xFD }
};
static const GUID UI_IID_IDWriteTextAnalysisSource = {
    0x688E1A58, 0x5094, 0x47C8, { 0xAD, 0xC8, 0xFB, 0xCE, 0xA6, 0x0A, 0xE9, 0x2B }
};
static const GUID UI_IID_IDWriteTextAnalysisSink = {
    0x5810CD44, 0x0CA0, 0x4701, { 0xB3, 0xFA, 0xBE, 0xC5, 0x18, 0x2A, 0xE4, 0xF6 }
};

#define DW_IUNKNOWN_VTBL(T) \
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(T *This, REFIID riid, void **ppv); \
    ULONG   (STDMETHODCALLTYPE *AddRef)(T *This); \
    ULONG   (STDMETHODCALLTYPE *Release)(T *This)

// Opaque COM interfaces (only IUnknown methods invoked directly).
typedef struct IDWriteFontFileVtbl { DW_IUNKNOWN_VTBL(IDWriteFontFile); } IDWriteFontFileVtbl;
struct IDWriteFontFile { const IDWriteFontFileVtbl *lpVtbl; };

typedef struct IDWriteFontSetVtbl { DW_IUNKNOWN_VTBL(IDWriteFontSet); } IDWriteFontSetVtbl;
struct IDWriteFontSet { const IDWriteFontSetVtbl *lpVtbl; };

// IDWriteFontFace (slots verified against SDK 10.0.26100.0).
typedef struct IDWriteFontFaceVtbl {
    DW_IUNKNOWN_VTBL(IDWriteFontFace);
    UINT32  (STDMETHODCALLTYPE *GetType)(IDWriteFontFace *This);                                       // 3
    HRESULT (STDMETHODCALLTYPE *GetFiles)(IDWriteFontFace *This, UINT32 *n, IDWriteFontFile **f);      // 4
    UINT32  (STDMETHODCALLTYPE *GetIndex)(IDWriteFontFace *This);                                      // 5
    UINT32  (STDMETHODCALLTYPE *GetSimulations)(IDWriteFontFace *This);                                // 6
    BOOL    (STDMETHODCALLTYPE *IsSymbolFont)(IDWriteFontFace *This);                                  // 7
    void    (STDMETHODCALLTYPE *GetMetrics)(IDWriteFontFace *This, DWRITE_FONT_METRICS *m);            // 8
    UINT16  (STDMETHODCALLTYPE *GetGlyphCount)(IDWriteFontFace *This);                                 // 9
    HRESULT (STDMETHODCALLTYPE *GetDesignGlyphMetrics)(IDWriteFontFace *This, const UINT16 *g, UINT32 n, DWRITE_GLYPH_METRICS *m, BOOL sideways); // 10
    HRESULT (STDMETHODCALLTYPE *GetGlyphIndices)(IDWriteFontFace *This, const UINT32 *cps, UINT32 n, UINT16 *out); // 11
} IDWriteFontFaceVtbl;
struct IDWriteFontFace { const IDWriteFontFaceVtbl *lpVtbl; };

// IDWriteFont (CreateFontFace = slot 13).
typedef struct IDWriteFontVtbl {
    DW_IUNKNOWN_VTBL(IDWriteFont);
    HRESULT (STDMETHODCALLTYPE *GetFontFamily)(IDWriteFont *This, IDWriteFontFamily **out);            // 3
    DWRITE_FONT_WEIGHT (STDMETHODCALLTYPE *GetWeight)(IDWriteFont *This);                              // 4
    DWRITE_FONT_STRETCH (STDMETHODCALLTYPE *GetStretch)(IDWriteFont *This);                            // 5
    DWRITE_FONT_STYLE (STDMETHODCALLTYPE *GetStyle)(IDWriteFont *This);                                // 6
    BOOL    (STDMETHODCALLTYPE *IsSymbolFont)(IDWriteFont *This);                                      // 7
    void   *GetFaceNames_reserved;                                                                     // 8
    void   *GetInformationalStrings_reserved;                                                          // 9
    UINT32  (STDMETHODCALLTYPE *GetSimulations)(IDWriteFont *This);                                    // 10
    void    (STDMETHODCALLTYPE *GetMetrics)(IDWriteFont *This, DWRITE_FONT_METRICS *m);                // 11
    HRESULT (STDMETHODCALLTYPE *HasCharacter)(IDWriteFont *This, UINT32 cp, BOOL *exists);             // 12
    HRESULT (STDMETHODCALLTYPE *CreateFontFace)(IDWriteFont *This, IDWriteFontFace **out);             // 13
} IDWriteFontVtbl;
struct IDWriteFont { const IDWriteFontVtbl *lpVtbl; };

// IDWriteLocalizedStrings (GetCount=3, FindLocaleName=4, GetStringLength=7, GetString=8).
typedef struct IDWriteLocalizedStringsVtbl {
    DW_IUNKNOWN_VTBL(IDWriteLocalizedStrings);
    UINT32  (STDMETHODCALLTYPE *GetCount)(IDWriteLocalizedStrings *This);                              // 3
    HRESULT (STDMETHODCALLTYPE *FindLocaleName)(IDWriteLocalizedStrings *This, const WCHAR *locale, UINT32 *index, BOOL *exists); // 4
    HRESULT (STDMETHODCALLTYPE *GetLocaleNameLength)(IDWriteLocalizedStrings *This, UINT32 index, UINT32 *length); // 5
    HRESULT (STDMETHODCALLTYPE *GetLocaleName)(IDWriteLocalizedStrings *This, UINT32 index, WCHAR *buf, UINT32 size); // 6
    HRESULT (STDMETHODCALLTYPE *GetStringLength)(IDWriteLocalizedStrings *This, UINT32 index, UINT32 *length); // 7
    HRESULT (STDMETHODCALLTYPE *GetString)(IDWriteLocalizedStrings *This, UINT32 index, WCHAR *buf, UINT32 size); // 8
} IDWriteLocalizedStringsVtbl;
struct IDWriteLocalizedStrings { const IDWriteLocalizedStringsVtbl *lpVtbl; };

// IDWriteFontFamily : IDWriteFontList (GetFontCount=4, GetFont=5, GetFamilyNames=6, GetFirstMatchingFont=7).
typedef struct IDWriteFontFamilyVtbl {
    DW_IUNKNOWN_VTBL(IDWriteFontFamily);
    HRESULT (STDMETHODCALLTYPE *GetFontCollection)(IDWriteFontFamily *This, IDWriteFontCollection **out); // 3
    UINT32  (STDMETHODCALLTYPE *GetFontCount)(IDWriteFontFamily *This);                                // 4
    HRESULT (STDMETHODCALLTYPE *GetFont)(IDWriteFontFamily *This, UINT32 index, IDWriteFont **out);    // 5
    HRESULT (STDMETHODCALLTYPE *GetFamilyNames)(IDWriteFontFamily *This, IDWriteLocalizedStrings **names); // 6
    HRESULT (STDMETHODCALLTYPE *GetFirstMatchingFont)(
        IDWriteFontFamily *This, DWRITE_FONT_WEIGHT w, DWRITE_FONT_STRETCH s, DWRITE_FONT_STYLE st, IDWriteFont **out
    );                                                                                                 // 7
} IDWriteFontFamilyVtbl;
struct IDWriteFontFamily { const IDWriteFontFamilyVtbl *lpVtbl; };

// IDWriteFontCollection (GetFontFamilyCount=3, GetFontFamily=4, FindFamilyName=5).
typedef struct IDWriteFontCollectionVtbl {
    DW_IUNKNOWN_VTBL(IDWriteFontCollection);
    UINT32  (STDMETHODCALLTYPE *GetFontFamilyCount)(IDWriteFontCollection *This);                      // 3
    HRESULT (STDMETHODCALLTYPE *GetFontFamily)(IDWriteFontCollection *This, UINT32 index, IDWriteFontFamily **out); // 4
    HRESULT (STDMETHODCALLTYPE *FindFamilyName)(IDWriteFontCollection *This, const WCHAR *name, UINT32 *index, BOOL *exists); // 5
    HRESULT (STDMETHODCALLTYPE *GetFontFromFontFace)(IDWriteFontCollection *This, IDWriteFontFace *face, IDWriteFont **out); // 6
} IDWriteFontCollectionVtbl;
struct IDWriteFontCollection { const IDWriteFontCollectionVtbl *lpVtbl; };

// IDWriteFontCollection1 inherits IDWriteFontCollection (identical prefix slots 0..6).
struct IDWriteFontCollection1 { const IDWriteFontCollectionVtbl *lpVtbl; };

// IDWriteFontSetBuilder (CreateFontSet = slot 6) -> IDWriteFontSetBuilder1 (AddFontFile = slot 7).
typedef struct IDWriteFontSetBuilderVtbl {
    DW_IUNKNOWN_VTBL(IDWriteFontSetBuilder);
    void   *AddFontFaceReference_0;                                                                    // 3
    void   *AddFontFaceReference_1;                                                                    // 4
    void   *AddFontSet_reserved;                                                                       // 5
    HRESULT (STDMETHODCALLTYPE *CreateFontSet)(IDWriteFontSetBuilder *This, IDWriteFontSet **out);     // 6
} IDWriteFontSetBuilderVtbl;
struct IDWriteFontSetBuilder { const IDWriteFontSetBuilderVtbl *lpVtbl; };

typedef struct IDWriteFontSetBuilder1Vtbl {
    DW_IUNKNOWN_VTBL(IDWriteFontSetBuilder1);
    void   *AddFontFaceReference_0;                                                                    // 3
    void   *AddFontFaceReference_1;                                                                    // 4
    void   *AddFontSet_reserved;                                                                       // 5
    HRESULT (STDMETHODCALLTYPE *CreateFontSet)(IDWriteFontSetBuilder1 *This, IDWriteFontSet **out);    // 6
    HRESULT (STDMETHODCALLTYPE *AddFontFile)(IDWriteFontSetBuilder1 *This, IDWriteFontFile *file);     // 7
} IDWriteFontSetBuilder1Vtbl;
struct IDWriteFontSetBuilder1 { const IDWriteFontSetBuilder1Vtbl *lpVtbl; };

// IDWriteGlyphRunAnalysis (GetAlphaTextureBounds=3, CreateAlphaTexture=4).
typedef struct IDWriteGlyphRunAnalysisVtbl {
    DW_IUNKNOWN_VTBL(IDWriteGlyphRunAnalysis);
    HRESULT (STDMETHODCALLTYPE *GetAlphaTextureBounds)(IDWriteGlyphRunAnalysis *This, DWRITE_TEXTURE_TYPE tt, RECT *bounds); // 3
    HRESULT (STDMETHODCALLTYPE *CreateAlphaTexture)(IDWriteGlyphRunAnalysis *This, DWRITE_TEXTURE_TYPE tt, const RECT *bounds, BYTE *buf, UINT32 size); // 4
} IDWriteGlyphRunAnalysisVtbl;
struct IDWriteGlyphRunAnalysis { const IDWriteGlyphRunAnalysisVtbl *lpVtbl; };

// IDWriteTextAnalysisSource (implemented in C by text_win.c).
typedef struct IDWriteTextAnalysisSourceVtbl {
    DW_IUNKNOWN_VTBL(IDWriteTextAnalysisSource);
    HRESULT (STDMETHODCALLTYPE *GetTextAtPosition)(IDWriteTextAnalysisSource *This, UINT32 pos, const WCHAR **str, UINT32 *len); // 3
    HRESULT (STDMETHODCALLTYPE *GetTextBeforePosition)(IDWriteTextAnalysisSource *This, UINT32 pos, const WCHAR **str, UINT32 *len); // 4
    DWRITE_READING_DIRECTION (STDMETHODCALLTYPE *GetParagraphReadingDirection)(IDWriteTextAnalysisSource *This); // 5
    HRESULT (STDMETHODCALLTYPE *GetLocaleName)(IDWriteTextAnalysisSource *This, UINT32 pos, UINT32 *len, const WCHAR **locale); // 6
    HRESULT (STDMETHODCALLTYPE *GetNumberSubstitution)(IDWriteTextAnalysisSource *This, UINT32 pos, UINT32 *len, void **sub); // 7
} IDWriteTextAnalysisSourceVtbl;
struct IDWriteTextAnalysisSource { const IDWriteTextAnalysisSourceVtbl *lpVtbl; };

// IDWriteTextAnalysisSink (implemented in C by text_win.c).
typedef struct IDWriteTextAnalysisSinkVtbl {
    DW_IUNKNOWN_VTBL(IDWriteTextAnalysisSink);
    HRESULT (STDMETHODCALLTYPE *SetScriptAnalysis)(IDWriteTextAnalysisSink *This, UINT32 pos, UINT32 len, const DWRITE_SCRIPT_ANALYSIS *sa); // 3
    HRESULT (STDMETHODCALLTYPE *SetLineBreakpoints)(IDWriteTextAnalysisSink *This, UINT32 pos, UINT32 len, const void *bp); // 4
    HRESULT (STDMETHODCALLTYPE *SetBidiLevel)(IDWriteTextAnalysisSink *This, UINT32 pos, UINT32 len, UINT8 expl, UINT8 res); // 5
    HRESULT (STDMETHODCALLTYPE *SetNumberSubstitution)(IDWriteTextAnalysisSink *This, UINT32 pos, UINT32 len, void *sub); // 6
} IDWriteTextAnalysisSinkVtbl;
struct IDWriteTextAnalysisSink { const IDWriteTextAnalysisSinkVtbl *lpVtbl; };

// IDWriteTextAnalyzer (AnalyzeScript=3, GetGlyphs=7, GetGlyphPlacements=8).
typedef struct IDWriteTextAnalyzerVtbl {
    DW_IUNKNOWN_VTBL(IDWriteTextAnalyzer);
    HRESULT (STDMETHODCALLTYPE *AnalyzeScript)(IDWriteTextAnalyzer *This, IDWriteTextAnalysisSource *src, UINT32 pos, UINT32 len, IDWriteTextAnalysisSink *sink); // 3
    void   *AnalyzeBidi_reserved;                                                                      // 4
    void   *AnalyzeNumberSubstitution_reserved;                                                        // 5
    void   *AnalyzeLineBreakpoints_reserved;                                                           // 6
    HRESULT (STDMETHODCALLTYPE *GetGlyphs)(
        IDWriteTextAnalyzer *This, const WCHAR *text, UINT32 text_len, IDWriteFontFace *face,
        BOOL is_sideways, BOOL is_rtl, const DWRITE_SCRIPT_ANALYSIS *sa, const WCHAR *locale,
        void *num_sub, const void **features, const UINT32 *feat_lens, UINT32 feat_ranges,
        UINT32 max_glyphs, UINT16 *cluster_map, DWRITE_SHAPING_TEXT_PROPERTIES *text_props,
        UINT16 *glyph_indices, DWRITE_SHAPING_GLYPH_PROPERTIES *glyph_props, UINT32 *actual_glyphs
    );                                                                                                 // 7
    HRESULT (STDMETHODCALLTYPE *GetGlyphPlacements)(
        IDWriteTextAnalyzer *This, const WCHAR *text, const UINT16 *cluster_map,
        DWRITE_SHAPING_TEXT_PROPERTIES *text_props, UINT32 text_len, const UINT16 *glyph_indices,
        const DWRITE_SHAPING_GLYPH_PROPERTIES *glyph_props, UINT32 glyph_count, IDWriteFontFace *face,
        FLOAT font_em_size, BOOL is_sideways, BOOL is_rtl, const DWRITE_SCRIPT_ANALYSIS *sa,
        const WCHAR *locale, const void **features, const UINT32 *feat_lens, UINT32 feat_ranges,
        FLOAT *glyph_advances, DWRITE_GLYPH_OFFSET *glyph_offsets
    );                                                                                                 // 8
} IDWriteTextAnalyzerVtbl;
struct IDWriteTextAnalyzer { const IDWriteTextAnalyzerVtbl *lpVtbl; };

// IDWriteFontFallback (MapCharacters=3).
typedef struct IDWriteFontFallbackVtbl {
    DW_IUNKNOWN_VTBL(IDWriteFontFallback);
    HRESULT (STDMETHODCALLTYPE *MapCharacters)(
        IDWriteFontFallback *This, IDWriteTextAnalysisSource *src, UINT32 pos, UINT32 len,
        IDWriteFontCollection *base_col, const WCHAR *base_family, DWRITE_FONT_WEIGHT weight,
        DWRITE_FONT_STYLE style, DWRITE_FONT_STRETCH stretch, UINT32 *mapped_len,
        IDWriteFont **mapped_font, FLOAT *scale
    );                                                                                                 // 3
} IDWriteFontFallbackVtbl;
struct IDWriteFontFallback { const IDWriteFontFallbackVtbl *lpVtbl; };

// IDWriteFactory3 (all called slots empirically verified against Windows SDK 10.0.26100.0).
typedef struct IDWriteFactory3Vtbl {
    DW_IUNKNOWN_VTBL(IDWriteFactory3);
    HRESULT (STDMETHODCALLTYPE *GetSystemFontCollection)(IDWriteFactory3 *This, IDWriteFontCollection **col, BOOL check_updates); // 3
    void   *slot04_CreateCustomFontCollection;                                                         // 4
    void   *slot05_RegisterFontCollectionLoader;                                                       // 5
    void   *slot06_UnregisterFontCollectionLoader;                                                     // 6
    HRESULT (STDMETHODCALLTYPE *CreateFontFileReference)(IDWriteFactory3 *This, const WCHAR *path, const FILETIME *last_write, IDWriteFontFile **out); // 7
    void   *slot08_CreateCustomFontFileReference;                                                      // 8
    void   *slot09_CreateFontFace;                                                                     // 9
    void   *slot10_CreateRenderingParams;                                                              // 10
    void   *slot11_CreateMonitorRenderingParams;                                                       // 11
    void   *slot12_CreateCustomRenderingParams;                                                        // 12
    void   *slot13_RegisterFontFileLoader;                                                             // 13
    void   *slot14_UnregisterFontFileLoader;                                                           // 14
    void   *slot15_CreateTextFormat;                                                                   // 15
    void   *slot16_CreateTypography;                                                                   // 16
    void   *slot17_GetGdiInterop;                                                                      // 17
    void   *slot18_CreateTextLayout;                                                                   // 18
    void   *slot19_CreateGdiCompatibleTextLayout;                                                      // 19
    void   *slot20_CreateEllipsisTrimmingSign;                                                         // 20
    HRESULT (STDMETHODCALLTYPE *CreateTextAnalyzer)(IDWriteFactory3 *This, IDWriteTextAnalyzer **out); // 21
    void   *slot22_CreateNumberSubstitution;                                                           // 22
    void   *slot23_CreateGlyphRunAnalysis_F0;                                                          // 23
    void   *slot24_GetEudcFontCollection;                                                              // 24
    void   *slot25_CreateCustomRenderingParams_F1;                                                     // 25
    HRESULT (STDMETHODCALLTYPE *GetSystemFontFallback)(IDWriteFactory3 *This, IDWriteFontFallback **out); // 26
    void   *slot27_CreateFontFallbackBuilder;                                                          // 27
    void   *slot28_TranslateColorGlyphRun;                                                             // 28
    void   *slot29_CreateCustomRenderingParams_F2;                                                     // 29
    void   *slot30_CreateGlyphRunAnalysis_F2;                                                          // 30
    HRESULT (STDMETHODCALLTYPE *CreateGlyphRunAnalysis)(
        IDWriteFactory3 *This, const DWRITE_GLYPH_RUN *run, const DWRITE_MATRIX *transform,
        DWRITE_RENDERING_MODE1 rendering_mode, DWRITE_MEASURING_MODE measuring_mode,
        DWRITE_GRID_FIT_MODE grid_fit_mode, DWRITE_TEXT_ANTIALIAS_MODE antialias_mode,
        FLOAT baseline_x, FLOAT baseline_y, IDWriteGlyphRunAnalysis **out
    );                                                                                                 // 31
    void   *slot32_CreateCustomRenderingParams_F3;                                                     // 32
    void   *slot33_CreateFontFaceReference_0;                                                          // 33
    void   *slot34_CreateFontFaceReference_1;                                                          // 34
    void   *slot35_GetSystemFontSet;                                                                   // 35
    HRESULT (STDMETHODCALLTYPE *CreateFontSetBuilder)(IDWriteFactory3 *This, IDWriteFontSetBuilder **out); // 36
    HRESULT (STDMETHODCALLTYPE *CreateFontCollectionFromFontSet)(IDWriteFactory3 *This, IDWriteFontSet *set, IDWriteFontCollection1 **out); // 37
} IDWriteFactory3Vtbl;
struct IDWriteFactory3 { const IDWriteFactory3Vtbl *lpVtbl; };

// Exported by dwrite.lib.
HRESULT WINAPI DWriteCreateFactory(DWRITE_FACTORY_TYPE factoryType, REFIID iid, IUnknown **factory);

#ifdef __cplusplus
}
#endif