/*
 * spine38_native.c — Native Spine 3.8 Runtime + High-Speed Premultiplied RGBA Rasterizer
 * Built on official Esoteric Software spine-c (3.8) + stb_image.h.
 * Exposes a minimal C ABI for Python ctypes (PyQt6) and Rust FFI.
 */

#define _CRT_SECURE_NO_WARNINGS
#define STB_IMAGE_IMPLEMENTATION
#define STBI_ONLY_PNG

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#define EXPORT_API __declspec(dllexport)
#else
#define EXPORT_API __attribute__((visibility("default")))
#endif

#include <spine/spine.h>
#include <spine/extension.h>
#include "stb_image.h"

/* Thread-local error string */
#ifdef _MSC_VER
static __declspec(thread) char g_last_error[512] = {0};
#else
static _Thread_local char g_last_error[512] = {0};
#endif

static void set_error(const char* msg) {
    if (!msg) {
        g_last_error[0] = '\0';
        return;
    }
    strncpy(g_last_error, msg, sizeof(g_last_error) - 1);
    g_last_error[sizeof(g_last_error) - 1] = '\0';
}

/* UTF-8 safe file reader for Windows paths (handles Unicode, '#', spaces) */
static FILE* fopen_utf8(const char* path, const char* mode) {
#ifdef _WIN32
    int wlen = MultiByteToWideChar(CP_UTF8, 0, path, -1, NULL, 0);
    int mlen = MultiByteToWideChar(CP_UTF8, 0, mode, -1, NULL, 0);
    if (wlen <= 0 || mlen <= 0) return fopen(path, mode);
    wchar_t* wpath = (wchar_t*)malloc((size_t)wlen * sizeof(wchar_t));
    wchar_t* wmode = (wchar_t*)malloc((size_t)mlen * sizeof(wchar_t));
    if (!wpath || !wmode) {
        free(wpath);
        free(wmode);
        return NULL;
    }
    MultiByteToWideChar(CP_UTF8, 0, path, -1, wpath, wlen);
    MultiByteToWideChar(CP_UTF8, 0, mode, -1, wmode, mlen);
    FILE* f = _wfopen(wpath, wmode);
    free(wpath);
    free(wmode);
    return f;
#else
    return fopen(path, mode);
#endif
}

typedef struct TexPage {
    int w;
    int h;
    uint8_t* rgba; /* W * H * 4 */
} TexPage;

/* Required spine-c extension hooks */
char* _spUtil_readFile(const char* path, int* length) {
    FILE* f = fopen_utf8(path, "rb");
    if (!f) {
        if (length) *length = 0;
        return NULL;
    }
    fseek(f, 0, SEEK_END);
    long sz = ftell(f);
    fseek(f, 0, SEEK_SET);
    if (sz < 0) {
        fclose(f);
        if (length) *length = 0;
        return NULL;
    }
    char* buf = (char*)MALLOC(char, (size_t)sz + 1);
    if (!buf) {
        fclose(f);
        if (length) *length = 0;
        return NULL;
    }
    size_t rd = fread(buf, 1, (size_t)sz, f);
    fclose(f);
    buf[rd] = '\0';
    if (length) *length = (int)rd;
    return buf;
}

void _spAtlasPage_createTexture(spAtlasPage* self, const char* path) {
    int file_len = 0;
    char* raw = _spUtil_readFile(path, &file_len);
    if (!raw || file_len <= 0) {
        if (raw) FREE(raw);
        self->rendererObject = NULL;
        return;
    }
    int w = 0, h = 0, ch = 0;
    stbi_uc* pixels = stbi_load_from_memory((const stbi_uc*)raw, file_len, &w, &h, &ch, 4);
    FREE(raw);
    if (!pixels || w <= 0 || h <= 0) {
        if (pixels) stbi_image_free(pixels);
        self->rendererObject = NULL;
        return;
    }
    TexPage* page = (TexPage*)calloc(1, sizeof(TexPage));
    if (!page) {
        stbi_image_free(pixels);
        self->rendererObject = NULL;
        return;
    }
    page->w = w;
    page->h = h;
    page->rgba = (uint8_t*)pixels;
    self->rendererObject = page;
    self->width = w;
    self->height = h;
}

void _spAtlasPage_disposeTexture(spAtlasPage* self) {
    if (self && self->rendererObject) {
        TexPage* page = (TexPage*)self->rendererObject;
        if (page->rgba) stbi_image_free(page->rgba);
        free(page);
        self->rendererObject = NULL;
    }
}

/* Shared immutable asset (read-only after load; never shares spAnimationStateData) */
typedef struct Spine38Asset {
    spAtlas* atlas;
    spSkeletonData* skeletonData;
} Spine38Asset;

/* Instance state */
typedef struct Spine38Instance {
    spAtlas* atlas;
    spSkeletonData* skeletonData;
    spSkeleton* skeleton;
    spAnimationStateData* stateData;
    spAnimationState* state;
    spSkeletonClipping* clipper;
    float* worldVerts;
    int worldVertsCap;
    int premultiplied;
    int owns_asset;
    uint8_t* last_buf;
    int last_w;
    int last_h;
    int last_x0;
    int last_y0;
    int last_x1;
    int last_y1;
} Spine38Instance;

static int ensure_verts(Spine38Instance* inst, int count) {
    if (count <= inst->worldVertsCap) return 1;
    int next_cap = count < 1024 ? 1024 : count * 2;
    float* p = (float*)realloc(inst->worldVerts, (size_t)next_cap * sizeof(float));
    if (!p) return 0;
    inst->worldVerts = p;
    inst->worldVertsCap = next_cap;
    return 1;
}

static inline float clampf01(float v) {
    return v < 0.0f ? 0.0f : (v > 1.0f ? 1.0f : v);
}

static inline int clampi(int v, int lo, int hi) {
    return v < lo ? lo : (v > hi ? hi : v);
}

static inline int sample_bilinear_rgba(
    const uint8_t* trgb, int tw, int th,
    float tex_w_f, float tex_h_f, float inv255,
    float u, float v,
    float* out_r, float* out_g, float* out_b, float* out_a
) {
    const float fx = u * tex_w_f;
    const float fy = v * tex_h_f;
    const int ix0 = (int)fx;
    const int iy0 = (int)fy;
    const int ix1 = (ix0 + 1 < tw) ? (ix0 + 1) : ix0;
    const int iy1 = (iy0 + 1 < th) ? (iy0 + 1) : iy0;

    const uint8_t* c00 = trgb + ((size_t)iy0 * (size_t)tw + (size_t)ix0) * 4;
    const uint8_t* c10 = trgb + ((size_t)iy0 * (size_t)tw + (size_t)ix1) * 4;
    const uint8_t* c01 = trgb + ((size_t)iy1 * (size_t)tw + (size_t)ix0) * 4;
    const uint8_t* c11 = trgb + ((size_t)iy1 * (size_t)tw + (size_t)ix1) * 4;
    if ((c00[3] | c10[3] | c01[3] | c11[3]) == 0) {
        return 0;
    }

    const float sx = fx - (float)ix0;
    const float sy = fy - (float)iy0;
    const float w00 = (1.0f - sx) * (1.0f - sy);
    const float w10 = sx * (1.0f - sy);
    const float w01 = (1.0f - sx) * sy;
    const float w11 = sx * sy;

    *out_r = (c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11) * inv255;
    *out_g = (c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11) * inv255;
    *out_b = (c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11) * inv255;
    *out_a = (c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11) * inv255;
    return 1;
}

static inline uint32_t div255_u32(uint32_t x) {
    return (x + 1u + (x >> 8)) >> 8;
}

static inline void clip_edge_k(float w, float dy, int* k_lo, int* k_hi) {
    if (dy > 0.0f) {
        float t = -w / dy;
        if (t > (float)(*k_hi)) {
            *k_lo = 1;
            *k_hi = 0;
            return;
        }
        if (t > (float)(*k_lo)) {
            int lo = (int)ceilf(t);
            if (w + (float)lo * dy < 0.0f && lo <= *k_hi) lo++;
            if (lo > *k_lo) *k_lo = lo;
        }
    } else if (dy < 0.0f) {
        float t = -w / dy;
        if (t < (float)(*k_lo)) {
            *k_lo = 1;
            *k_hi = 0;
            return;
        }
        if (t < (float)(*k_hi)) {
            int hi = (int)floorf(t);
            if (w + (float)hi * dy < 0.0f && hi >= *k_lo) hi--;
            if (hi < *k_hi) *k_hi = hi;
        }
    } else if (w < 0.0f) {
        *k_lo = 1;
        *k_hi = 0;
    }
}

/* High-speed bilinear textured triangle rasterizer (premultiplied RGBA8888 output) */
static void rasterize_triangle(
    uint8_t* dst, int dst_w, int dst_h,
    const TexPage* tex,
    float x0, float y0, float u0, float v0,
    float x1, float y1, float u1, float v1,
    float x2, float y2, float u2, float v2,
    float lr, float lg, float lb, float la,
    int has_dark, float drk_r, float drk_g, float drk_b,
    spBlendMode blend, int pma,
    int* out_bbox
) {
    if (!tex || !tex->rgba || tex->w <= 0 || tex->h <= 0 || la <= 0.001f) return;

    float area = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
    if (fabsf(area) < 1e-4f) return;
    if (area < 0.0f) {
        /* Flip winding so edge functions are always >= 0 inside */
        float tx = x1, ty = y1, tu = u1, tv = v1;
        x1 = x2; y1 = y2; u1 = u2; v1 = v2;
        x2 = tx; y2 = ty; u2 = tu; v2 = tv;
        area = -area;
    }

    int min_x = clampi((int)floorf(fminf(x0, fminf(x1, x2))), 0, dst_w - 1);
    int max_x = clampi((int)ceilf(fmaxf(x0, fmaxf(x1, x2))), 0, dst_w - 1);
    int min_y = clampi((int)floorf(fminf(y0, fminf(y1, y2))), 0, dst_h - 1);
    int max_y = clampi((int)ceilf(fmaxf(y0, fmaxf(y1, y2))), 0, dst_h - 1);
    if (min_x > max_x || min_y > max_y) return;

    const float inv_area = 1.0f / area;
    const float dy12 = y1 - y2, dx21 = x2 - x1;
    const float dy20 = y2 - y0, dx02 = x0 - x2;
    const float dy01 = y0 - y1, dx10 = x1 - x0;

    const float px0 = (float)min_x + 0.5f;
    const float py0 = (float)min_y + 0.5f;

    float w0_row = (x2 - x1) * (py0 - y1) - (y2 - y1) * (px0 - x1);
    float w1_row = (x0 - x2) * (py0 - y2) - (y0 - y2) * (px0 - x2);
    float w2_row = (x1 - x0) * (py0 - y0) - (y1 - y0) * (px0 - x0);

    const float du_dx = (dy12 * u0 + dy20 * u1 + dy01 * u2) * inv_area;
    const float dv_dx = (dy12 * v0 + dy20 * v1 + dy01 * v2) * inv_area;

    const float tex_w_f = (float)(tex->w - 1);
    const float tex_h_f = (float)(tex->h - 1);
    const int tw = tex->w;
    const int th = tex->h;
    const uint8_t* trgb = tex->rgba;
    const float inv255 = 1.0f / 255.0f;
    const int max_k = max_x - min_x;

    if (blend == SP_BLEND_MODE_NORMAL && pma && !has_dark) {
        const uint32_t lra_q8 = (uint32_t)(clampf01(lr * la) * 256.0f + 0.5f);
        const uint32_t lga_q8 = (uint32_t)(clampf01(lg * la) * 256.0f + 0.5f);
        const uint32_t lba_q8 = (uint32_t)(clampf01(lb * la) * 256.0f + 0.5f);
        const uint32_t la_q8 = (uint32_t)(clampf01(la) * 256.0f + 0.5f);
        const int untinted = (lra_q8 == 256u && lga_q8 == 256u && lba_q8 == 256u && la_q8 == 256u);

        const int64_t u_max_q8 = ((int64_t)(tw - 1)) << 8;
        const int64_t v_max_q8 = ((int64_t)(th - 1)) << 8;
        const double u_scale_q8 = (double)u_max_q8;
        const double v_scale_q8 = (double)v_max_q8;
        const int64_t du_q8 = (int64_t)((double)du_dx * u_scale_q8);
        const int64_t dv_q8 = (int64_t)((double)dv_dx * v_scale_q8);

        for (int py = min_y; py <= max_y; py++) {
            int k_lo = 0;
            int k_hi = max_k;
            clip_edge_k(w0_row, dy12, &k_lo, &k_hi);
            clip_edge_k(w1_row, dy20, &k_lo, &k_hi);
            clip_edge_k(w2_row, dy01, &k_lo, &k_hi);

            if (k_lo <= k_hi) {
                if (out_bbox) {
                    const int rx0 = min_x + k_lo;
                    const int rx1 = min_x + k_hi;
                    if (rx0 < out_bbox[0]) out_bbox[0] = rx0;
                    if (py < out_bbox[1]) out_bbox[1] = py;
                    if (rx1 > out_bbox[2]) out_bbox[2] = rx1;
                    if (py > out_bbox[3]) out_bbox[3] = py;
                }

                const float kf = (float)k_lo;
                const float w0_s = w0_row + kf * dy12;
                const float w1_s = w1_row + kf * dy20;
                const float w2_s = w2_row + kf * dy01;
                const double u_start = (double)((w0_s * u0 + w1_s * u1 + w2_s * u2) * inv_area);
                const double v_start = (double)((w0_s * v0 + w1_s * v1 + w2_s * v2) * inv_area);
                int64_t u_q8 = (int64_t)(u_start * u_scale_q8);
                int64_t v_q8 = (int64_t)(v_start * v_scale_q8);

                uint8_t* row_ptr = dst + ((size_t)py * (size_t)dst_w + (size_t)(min_x + k_lo)) * 4;
                for (int k = k_lo; k <= k_hi; k++, row_ptr += 4, u_q8 += du_q8, v_q8 += dv_q8) {
                    const int uq = (int)(u_q8 < 0 ? 0 : (u_q8 > u_max_q8 ? u_max_q8 : u_q8));
                    const int vq = (int)(v_q8 < 0 ? 0 : (v_q8 > v_max_q8 ? v_max_q8 : v_q8));
                    const int ix0 = uq >> 8;
                    const int iy0 = vq >> 8;
                    const int ix1 = (ix0 + 1 < tw) ? (ix0 + 1) : ix0;
                    const int iy1 = (iy0 + 1 < th) ? (iy0 + 1) : iy0;

                    const uint8_t* c00 = trgb + ((size_t)iy0 * (size_t)tw + (size_t)ix0) * 4;
                    const uint8_t* c10 = trgb + ((size_t)iy0 * (size_t)tw + (size_t)ix1) * 4;
                    const uint8_t* c01 = trgb + ((size_t)iy1 * (size_t)tw + (size_t)ix0) * 4;
                    const uint8_t* c11 = trgb + ((size_t)iy1 * (size_t)tw + (size_t)ix1) * 4;
                    uint32_t p00, p10, p01, p11;
                    memcpy(&p00, c00, 4);
                    memcpy(&p10, c10, 4);
                    memcpy(&p01, c01, 4);
                    memcpy(&p11, c11, 4);
                    if (((p00 | p10 | p01 | p11) & 0xFF000000u) == 0u) continue;

                    const uint32_t sx = (uint32_t)(uq & 255);
                    const uint32_t sy = (uint32_t)(vq & 255);
                    const uint32_t isx = 256u - sx;
                    const uint32_t isy = 256u - sy;
                    const uint32_t w00 = (isx * isy) >> 8;
                    const uint32_t w10 = (sx * isy) >> 8;
                    const uint32_t w01 = (isx * sy) >> 8;
                    const uint32_t w11 = 256u - w00 - w10 - w01;

                    const uint32_t rb = (p00 & 0x00FF00FFu) * w00 + (p10 & 0x00FF00FFu) * w10
                        + (p01 & 0x00FF00FFu) * w01 + (p11 & 0x00FF00FFu) * w11 + 0x00800080u;
                    const uint32_t ga = ((p00 >> 8) & 0x00FF00FFu) * w00 + ((p10 >> 8) & 0x00FF00FFu) * w10
                        + ((p01 >> 8) & 0x00FF00FFu) * w01 + ((p11 >> 8) & 0x00FF00FFu) * w11 + 0x00800080u;
                    const uint32_t ta = (ga >> 24) & 0xFFu;
                    if (ta == 0u) continue;
                    const uint32_t tr = (rb >> 8) & 0xFFu;
                    const uint32_t tg = (ga >> 8) & 0xFFu;
                    const uint32_t tb = (rb >> 24) & 0xFFu;

                    uint32_t sr, sg, sb, sa;
                    if (untinted) {
                        sa = ta;
                        sr = tr;
                        sg = tg;
                        sb = tb;
                    } else {
                        sa = (ta * la_q8 + 128u) >> 8;
                        if (sa == 0u) continue;
                        sr = (tr * lra_q8 + 128u) >> 8;
                        sg = (tg * lga_q8 + 128u) >> 8;
                        sb = (tb * lba_q8 + 128u) >> 8;
                    }

                    if (sa >= 255u || row_ptr[3] == 0) {
                        const uint32_t out_a = sa > 255u ? 255u : sa;
                        const uint32_t out_r = sr > out_a ? out_a : sr;
                        const uint32_t out_g = sg > out_a ? out_a : sg;
                        const uint32_t out_b = sb > out_a ? out_a : sb;
                        const uint32_t out_px = out_r | (out_g << 8) | (out_b << 16) | (out_a << 24);
                        memcpy(row_ptr, &out_px, 4);
                    } else {
                        uint32_t dst_px;
                        memcpy(&dst_px, row_ptr, 4);
                        const uint32_t inv_sa = 255u - sa;
                        uint32_t drb = (dst_px & 0x00FF00FFu) * inv_sa + 0x00800080u;
                        drb = ((drb + ((drb >> 8) & 0x00FF00FFu)) >> 8) & 0x00FF00FFu;
                        uint32_t dga = ((dst_px >> 8) & 0x00FF00FFu) * inv_sa + 0x00800080u;
                        dga = ((dga + ((dga >> 8) & 0x00FF00FFu)) >> 8) & 0x00FF00FFu;
                        uint32_t out_a = sa + (dga >> 16);
                        if (out_a > 255u) out_a = 255u;
                        uint32_t out_r = sr + (drb & 0xFFu);
                        if (out_r > out_a) out_r = out_a;
                        uint32_t out_g = sg + (dga & 0xFFu);
                        if (out_g > out_a) out_g = out_a;
                        uint32_t out_b = sb + (drb >> 16);
                        if (out_b > out_a) out_b = out_a;
                        const uint32_t out_px = out_r | (out_g << 8) | (out_b << 16) | (out_a << 24);
                        memcpy(row_ptr, &out_px, 4);
                    }
                }
            }
            w0_row += dx21;
            w1_row += dx02;
            w2_row += dx10;
        }
        return;
    }

    for (int py = min_y; py <= max_y; py++) {
        int k_lo = 0;
        int k_hi = max_k;
        clip_edge_k(w0_row, dy12, &k_lo, &k_hi);
        clip_edge_k(w1_row, dy20, &k_lo, &k_hi);
        clip_edge_k(w2_row, dy01, &k_lo, &k_hi);

        if (k_lo <= k_hi) {
            if (out_bbox) {
                const int rx0 = min_x + k_lo;
                const int rx1 = min_x + k_hi;
                if (rx0 < out_bbox[0]) out_bbox[0] = rx0;
                if (py < out_bbox[1]) out_bbox[1] = py;
                if (rx1 > out_bbox[2]) out_bbox[2] = rx1;
                if (py > out_bbox[3]) out_bbox[3] = py;
            }

            const float kf = (float)k_lo;
            const float w0_s = w0_row + kf * dy12;
            const float w1_s = w1_row + kf * dy20;
            const float w2_s = w2_row + kf * dy01;
            float u_cur = (w0_s * u0 + w1_s * u1 + w2_s * u2) * inv_area;
            float v_cur = (w0_s * v0 + w1_s * v1 + w2_s * v2) * inv_area;
            uint8_t* row_ptr = dst + ((size_t)py * (size_t)dst_w + (size_t)(min_x + k_lo)) * 4;

            for (int k = k_lo; k <= k_hi; k++, row_ptr += 4, u_cur += du_dx, v_cur += dv_dx) {
                const float u = clampf01(u_cur);
                const float v = clampf01(v_cur);

                float tr, tg, tb, ta;
                if (sample_bilinear_rgba(trgb, tw, th, tex_w_f, tex_h_f, inv255, u, v, &tr, &tg, &tb, &ta)
                    && (ta > 0.002f || (blend == SP_BLEND_MODE_ADDITIVE && (tr + tg + tb) > 0.004f))) {
                    if (!pma) {
                        tr *= ta;
                        tg *= ta;
                        tb *= ta;
                    }
                    float sr, sg, sb, sa;
                    sa = ta * la;
                    if (has_dark) {
                        sr = (tr * lr + (ta - tr) * drk_r) * la;
                        sg = (tg * lg + (ta - tg) * drk_g) * la;
                        sb = (tb * lb + (ta - tb) * drk_b) * la;
                    } else {
                        sr = tr * lr * la;
                        sg = tg * lg * la;
                        sb = tb * lb * la;
                    }

                    const float dr = row_ptr[0] * inv255;
                    const float dg = row_ptr[1] * inv255;
                    const float db = row_ptr[2] * inv255;
                    const float da = row_ptr[3] * inv255;
                    float out_r, out_g, out_b, out_a;

                    if (blend == SP_BLEND_MODE_NORMAL) {
                        const float inv_sa = 1.0f - sa;
                        out_r = sr + dr * inv_sa;
                        out_g = sg + dg * inv_sa;
                        out_b = sb + db * inv_sa;
                        out_a = sa + da * inv_sa;
                    } else if (blend == SP_BLEND_MODE_ADDITIVE) {
                        out_r = sr + dr;
                        out_g = sg + dg;
                        out_b = sb + db;
                        /* Preserve luminous glow alpha on transparent desktop */
                        float glow_a = fmaxf(sa, fmaxf(sr, fmaxf(sg, sb)));
                        out_a = fmaxf(da, fminf(1.0f, da + glow_a));
                    } else if (blend == SP_BLEND_MODE_MULTIPLY) {
                        const float inv_sa = 1.0f - sa;
                        const float inv_da = 1.0f - da;
                        out_r = sr * dr + sr * inv_da + dr * inv_sa;
                        out_g = sg * dg + sg * inv_da + dg * inv_sa;
                        out_b = sb * db + sb * inv_da + db * inv_sa;
                        out_a = sa + da * inv_sa;
                    } else { /* SCREEN */
                        const float inv_sa = 1.0f - sa;
                        out_r = sr + dr * (1.0f - sr);
                        out_g = sg + dg * (1.0f - sg);
                        out_b = sb + db * (1.0f - sb);
                        out_a = sa + da * inv_sa;
                    }

                    out_a = clampf01(out_a);
                    /* Ensure valid premultiplied invariant (rgb <= a) for Qt/DWM compositing */
                    out_r = fminf(clampf01(out_r), out_a);
                    out_g = fminf(clampf01(out_g), out_a);
                    out_b = fminf(clampf01(out_b), out_a);

                    row_ptr[0] = (uint8_t)(out_r * 255.0f + 0.5f);
                    row_ptr[1] = (uint8_t)(out_g * 255.0f + 0.5f);
                    row_ptr[2] = (uint8_t)(out_b * 255.0f + 0.5f);
                    row_ptr[3] = (uint8_t)(out_a * 255.0f + 0.5f);
                }
            }
        }
        w0_row += dx21;
        w1_row += dx02;
        w2_row += dx10;
    }
}

/* ---------------- Public C ABI ---------------- */

EXPORT_API const char* sp38_last_error(void) {
    return g_last_error;
}

EXPORT_API void* sp38_asset_load(const char* atlas_path, const char* skel_path, float scale) {
    set_error(NULL);
    if (!atlas_path || !skel_path) {
        set_error("Null atlas_path or skel_path");
        return NULL;
    }
    spAtlas* atlas = spAtlas_createFromFile(atlas_path, NULL);
    if (!atlas) {
        set_error("Failed to load Spine atlas");
        return NULL;
    }

    spSkeletonData* sdata = NULL;
    size_t slen = strlen(skel_path);
    int is_json = (slen >= 5 && _stricmp(skel_path + slen - 5, ".json") == 0);
    if (!is_json) {
        FILE* f = fopen_utf8(skel_path, "rb");
        if (f) {
            unsigned char buf[16];
            size_t n = fread(buf, 1, sizeof(buf), f);
            fclose(f);
            size_t idx = (n >= 3 && buf[0] == 0xEF && buf[1] == 0xBB && buf[2] == 0xBF) ? 3 : 0;
            while (idx < n && (buf[idx] == ' ' || buf[idx] == '\t' || buf[idx] == '\r' || buf[idx] == '\n')) idx++;
            if (idx < n && buf[idx] == '{') is_json = 1;
        }
    }
    if (is_json) {
        spSkeletonJson* sj = spSkeletonJson_create(atlas);
        sj->scale = (scale > 0.0f) ? scale : 1.0f;
        sdata = spSkeletonJson_readSkeletonDataFile(sj, skel_path);
        if (!sdata) set_error(sj->error ? sj->error : "SkeletonJson parse failed");
        spSkeletonJson_dispose(sj);
    } else {
        spSkeletonBinary* sb = spSkeletonBinary_create(atlas);
        sb->scale = (scale > 0.0f) ? scale : 1.0f;
        sdata = spSkeletonBinary_readSkeletonDataFile(sb, skel_path);
        if (!sdata) set_error(sb->error ? sb->error : "SkeletonBinary parse failed");
        spSkeletonBinary_dispose(sb);
    }

    if (!sdata) {
        spAtlas_dispose(atlas);
        return NULL;
    }

    Spine38Asset* asset = (Spine38Asset*)calloc(1, sizeof(Spine38Asset));
    if (!asset) {
        spSkeletonData_dispose(sdata);
        spAtlas_dispose(atlas);
        set_error("Out of memory");
        return NULL;
    }
    asset->atlas = atlas;
    asset->skeletonData = sdata;
    return asset;
}

EXPORT_API void sp38_destroy(void* handle);

EXPORT_API void* sp38_create_from_asset(void* asset_handle, int premultiplied) {
    set_error(NULL);
    if (!asset_handle) {
        set_error("Null asset_handle");
        return NULL;
    }
    Spine38Asset* asset = (Spine38Asset*)asset_handle;
    if (!asset->atlas || !asset->skeletonData) {
        set_error("Invalid Spine38Asset");
        return NULL;
    }
    Spine38Instance* inst = (Spine38Instance*)calloc(1, sizeof(Spine38Instance));
    if (!inst) {
        set_error("Out of memory");
        return NULL;
    }

    inst->atlas = asset->atlas;
    inst->skeletonData = asset->skeletonData;
    inst->owns_asset = 0;
    inst->skeleton = spSkeleton_create(asset->skeletonData);
    if (!inst->skeleton) {
        sp38_destroy(inst);
        set_error("Failed to create skeleton");
        return NULL;
    }
    inst->stateData = spAnimationStateData_create(asset->skeletonData);
    if (!inst->stateData) {
        sp38_destroy(inst);
        set_error("Failed to create animation state data");
        return NULL;
    }
    inst->stateData->defaultMix = 0.18f;
    inst->state = spAnimationState_create(inst->stateData);
    if (!inst->state) {
        sp38_destroy(inst);
        set_error("Failed to create animation state");
        return NULL;
    }
    inst->clipper = spSkeletonClipping_create();
    if (!inst->clipper) {
        sp38_destroy(inst);
        set_error("Failed to create skeleton clipper");
        return NULL;
    }
    inst->premultiplied = premultiplied ? 1 : 0;
    inst->last_x1 = -1;

    spSkeleton_setToSetupPose(inst->skeleton);
    spSkeleton_updateWorldTransform(inst->skeleton);
    return inst;
}

EXPORT_API void sp38_asset_release(void* asset_handle) {
    if (!asset_handle) return;
    Spine38Asset* asset = (Spine38Asset*)asset_handle;
    if (asset->skeletonData) spSkeletonData_dispose(asset->skeletonData);
    if (asset->atlas) spAtlas_dispose(asset->atlas);
    free(asset);
}

EXPORT_API void* sp38_create(const char* atlas_path, const char* skel_path, float scale, int premultiplied) {
    Spine38Asset* asset = (Spine38Asset*)sp38_asset_load(atlas_path, skel_path, scale);
    if (!asset) return NULL;
    Spine38Instance* inst = (Spine38Instance*)sp38_create_from_asset(asset, premultiplied);
    if (!inst) {
        sp38_asset_release(asset);
        return NULL;
    }
    inst->owns_asset = 1;
    free(asset);
    return inst;
}

EXPORT_API void sp38_destroy(void* handle) {
    if (!handle) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    if (inst->worldVerts) free(inst->worldVerts);
    if (inst->clipper) spSkeletonClipping_dispose(inst->clipper);
    if (inst->state) spAnimationState_dispose(inst->state);
    if (inst->stateData) spAnimationStateData_dispose(inst->stateData);
    if (inst->skeleton) spSkeleton_dispose(inst->skeleton);
    if (inst->owns_asset) {
        if (inst->skeletonData) spSkeletonData_dispose(inst->skeletonData);
        if (inst->atlas) spAtlas_dispose(inst->atlas);
    }
    free(inst);
}

EXPORT_API int sp38_anim_count(void* handle) {
    if (!handle) return 0;
    Spine38Instance* inst = (Spine38Instance*)handle;
    return inst->skeletonData ? inst->skeletonData->animationsCount : 0;
}

EXPORT_API const char* sp38_anim_name(void* handle, int idx) {
    if (!handle) return "";
    Spine38Instance* inst = (Spine38Instance*)handle;
    if (!inst->skeletonData || idx < 0 || idx >= inst->skeletonData->animationsCount) return "";
    return inst->skeletonData->animations[idx]->name;
}

EXPORT_API float sp38_anim_duration(void* handle, const char* anim_name) {
    if (!handle || !anim_name) return 0.0f;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spAnimation* a = spSkeletonData_findAnimation(inst->skeletonData, anim_name);
    return a ? a->duration : 0.0f;
}

EXPORT_API void sp38_set_default_mix(void* handle, float mix_sec) {
    if (!handle) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    if (inst->stateData) inst->stateData->defaultMix = mix_sec >= 0.0f ? mix_sec : 0.0f;
}

EXPORT_API int sp38_set_anim(void* handle, int track, const char* anim_name, int loop) {
    if (!handle || !anim_name) return 0;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spAnimation* a = spSkeletonData_findAnimation(inst->skeletonData, anim_name);
    if (!a) return 0;
    spAnimationState_setAnimation(inst->state, track, a, loop ? 1 : 0);
    return 1;
}

EXPORT_API void sp38_clear_tracks(void* handle) {
    if (!handle) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spAnimationState_clearTracks(inst->state);
    spSkeleton_setToSetupPose(inst->skeleton);
}

EXPORT_API void sp38_update(void* handle, float dt) {
    if (!handle) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    if (dt < 0.0f) dt = 0.0f;
    spSkeleton_update(inst->skeleton, dt);
    spAnimationState_update(inst->state, dt);
    spAnimationState_apply(inst->state, inst->skeleton);
    spSkeleton_updateWorldTransform(inst->skeleton);
}

EXPORT_API int sp38_sample_pose(void* handle, const char* anim_name, float time_sec) {
    if (!handle || !anim_name) return 0;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spAnimation* a = spSkeletonData_findAnimation(inst->skeletonData, anim_name);
    if (!a) return 0;
    spSkeleton_setToSetupPose(inst->skeleton);
    spAnimationState_clearTracks(inst->state);
    spAnimationState_setAnimation(inst->state, 0, a, 1);
    spAnimationState_update(inst->state, time_sec > 0.0001f ? time_sec : 0.001f);
    spAnimationState_apply(inst->state, inst->skeleton);
    return 1;
}

EXPORT_API void sp38_set_ik_mix(void* handle, const char* name, float mix_val) {
    if (!handle || !name) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spIkConstraint* ik = spSkeleton_findIkConstraint(inst->skeleton, name);
    if (ik) ik->mix = mix_val;
}

EXPORT_API void sp38_set_transform_mix(void* handle, const char* name, float rot_mix, float tr_mix, int has_rot, int has_tr) {
    if (!handle || !name) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spTransformConstraint* tc = spSkeleton_findTransformConstraint(inst->skeleton, name);
    if (!tc) return;
    if (has_rot) tc->rotateMix = rot_mix;
    if (has_tr) tc->translateMix = tr_mix;
}

/* flags: bit0=x, bit1=y, bit2=rot, bit3=sx, bit4=sy, bit5=force_set_sx, bit6=force_set_sy */
EXPORT_API void sp38_mod_bone(
    void* handle, const char* name, int is_set,
    float x, float y, float rot, float sx, float sy,
    float osc_x, float osc_y, float osc_rot,
    int flags
) {
    if (!handle || !name) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spBone* b = spSkeleton_findBone(inst->skeleton, name);
    if (!b) return;
    if (is_set) {
        if (flags & 1) b->x = x;
        if (flags & 2) b->y = y;
        if (flags & 4) b->rotation = rot;
        if (flags & 8) b->scaleX = sx;
        if (flags & 16) b->scaleY = sy;
    } else {
        if (flags & 1) b->x += x;
        if (flags & 2) b->y += y;
        if (flags & 4) b->rotation += rot;
        if (flags & 8) b->scaleX += sx;
        if (flags & 16) b->scaleY += sy;
    }
    if (flags & 32) b->scaleX = sx;
    if (flags & 64) b->scaleY = sy;
    b->x += osc_x;
    b->y += osc_y;
    b->rotation += osc_rot;
}

EXPORT_API void sp38_update_world(void* handle) {
    if (!handle) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spSkeleton_updateWorldTransform(inst->skeleton);
}

EXPORT_API void sp38_get_bounds(void* handle, float* out_xywh) {
    if (!handle || !out_xywh) return;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spSkeleton* sk = inst->skeleton;
    float min_x = 1e9f, min_y = 1e9f, max_x = -1e9f, max_y = -1e9f;

    for (int i = 0; i < sk->slotsCount; i++) {
        spSlot* slot = sk->drawOrder[i];
        if (!slot->attachment) continue;
        if (slot->color.a <= 0.001f) continue;

        int vcount = 0;
        if (slot->attachment->type == SP_ATTACHMENT_REGION) {
            spRegionAttachment* reg = (spRegionAttachment*)slot->attachment;
            if (!ensure_verts(inst, 8)) continue;
            spRegionAttachment_computeWorldVertices(reg, slot->bone, inst->worldVerts, 0, 2);
            vcount = 8;
        } else if (slot->attachment->type == SP_ATTACHMENT_MESH) {
            spMeshAttachment* mesh = (spMeshAttachment*)slot->attachment;
            vcount = mesh->super.worldVerticesLength;
            if (vcount <= 0 || !ensure_verts(inst, vcount)) continue;
            spVertexAttachment_computeWorldVertices(SUPER(mesh), slot, 0, vcount, inst->worldVerts, 0, 2);
        }
        for (int j = 0; j < vcount; j += 2) {
            float vx = inst->worldVerts[j];
            float vy = inst->worldVerts[j + 1];
            if (vx < min_x) min_x = vx;
            if (vy < min_y) min_y = vy;
            if (vx > max_x) max_x = vx;
            if (vy > max_y) max_y = vy;
        }
    }

    if (max_x > min_x && max_y > min_y) {
        out_xywh[0] = min_x;
        out_xywh[1] = min_y;
        out_xywh[2] = max_x - min_x;
        out_xywh[3] = max_y - min_y;
    } else {
        out_xywh[0] = -110.0f;
        out_xywh[1] = 0.0f;
        out_xywh[2] = 220.0f;
        out_xywh[3] = 220.0f;
    }
}

static const unsigned short QUAD_TRIS[6] = { 0, 1, 2, 2, 3, 0 };

EXPORT_API int sp38_render_ex(
    void* handle,
    uint8_t* rgba_buf, int width, int height,
    float cx, float cy, float view_size, int flip_x,
    int* out_bbox
) {
    if (out_bbox) {
        out_bbox[0] = 0;
        out_bbox[1] = 0;
        out_bbox[2] = -1;
        out_bbox[3] = -1;
    }
    if (!handle || !rgba_buf || width <= 0 || height <= 0 || view_size <= 1.0f) return 0;
    Spine38Instance* inst = (Spine38Instance*)handle;
    spSkeleton* sk = inst->skeleton;

    if (rgba_buf == inst->last_buf && width == inst->last_w && height == inst->last_h) {
        if (inst->last_x1 >= inst->last_x0 && inst->last_y1 >= inst->last_y0) {
            const int x0 = clampi(inst->last_x0, 0, width - 1);
            const int y0 = clampi(inst->last_y0, 0, height - 1);
            const int x1 = clampi(inst->last_x1, 0, width - 1);
            const int y1 = clampi(inst->last_y1, 0, height - 1);
            const size_t span_bytes = (size_t)(x1 - x0 + 1) * 4;
            for (int py = y0; py <= y1; py++) {
                memset(rgba_buf + ((size_t)py * (size_t)width + (size_t)x0) * 4, 0, span_bytes);
            }
        }
    } else {
        memset(rgba_buf, 0, (size_t)width * (size_t)height * 4);
    }

    const float scale = (float)(width < height ? width : height) / view_size;
    const float sx = flip_x ? -scale : scale;
    const float half_w = (float)width * 0.5f;
    const float half_h = (float)height * 0.5f;
    int tris_drawn = 0;
    int bbox[4] = { width, height, -1, -1 };
    int* bbox_ptr = bbox;

    for (int i = 0; i < sk->slotsCount; i++) {
        spSlot* slot = sk->drawOrder[i];
        spAttachment* att = slot->attachment;
        if (!att) {
            spSkeletonClipping_clipEnd(inst->clipper, slot);
            continue;
        }

        if (att->type == SP_ATTACHMENT_CLIPPING) {
            spSkeletonClipping_clipStart(inst->clipper, slot, (spClippingAttachment*)att);
            continue;
        }

        const float* uvs = NULL;
        const unsigned short* indices = NULL;
        int indices_count = 0;
        int verts_len = 0;
        TexPage* tex = NULL;
        float att_r = 1.0f, att_g = 1.0f, att_b = 1.0f, att_a = 1.0f;

        if (att->type == SP_ATTACHMENT_REGION) {
            spRegionAttachment* reg = (spRegionAttachment*)att;
            spAtlasRegion* ar = (spAtlasRegion*)reg->rendererObject;
            if (!ar || !ar->page || !ar->page->rendererObject) {
                spSkeletonClipping_clipEnd(inst->clipper, slot);
                continue;
            }
            if (!ensure_verts(inst, 8)) continue;
            spRegionAttachment_computeWorldVertices(reg, slot->bone, inst->worldVerts, 0, 2);
            verts_len = 8;
            uvs = reg->uvs;
            indices = QUAD_TRIS;
            indices_count = 6;
            tex = (TexPage*)ar->page->rendererObject;
            att_r = reg->color.r; att_g = reg->color.g; att_b = reg->color.b; att_a = reg->color.a;
        } else if (att->type == SP_ATTACHMENT_MESH) {
            spMeshAttachment* mesh = (spMeshAttachment*)att;
            spAtlasRegion* ar = (spAtlasRegion*)mesh->rendererObject;
            if (!ar || !ar->page || !ar->page->rendererObject) {
                spSkeletonClipping_clipEnd(inst->clipper, slot);
                continue;
            }
            verts_len = mesh->super.worldVerticesLength;
            if (verts_len <= 0 || !ensure_verts(inst, verts_len)) continue;
            spVertexAttachment_computeWorldVertices(SUPER(mesh), slot, 0, verts_len, inst->worldVerts, 0, 2);
            uvs = mesh->uvs;
            indices = mesh->triangles;
            indices_count = mesh->trianglesCount;
            tex = (TexPage*)ar->page->rendererObject;
            att_r = mesh->color.r; att_g = mesh->color.g; att_b = mesh->color.b; att_a = mesh->color.a;
        } else {
            spSkeletonClipping_clipEnd(inst->clipper, slot);
            continue;
        }

        const float lr = sk->color.r * slot->color.r * att_r;
        const float lg = sk->color.g * slot->color.g * att_g;
        const float lb = sk->color.b * slot->color.b * att_b;
        const float la = sk->color.a * slot->color.a * att_a;
        if (la <= 0.002f) {
            spSkeletonClipping_clipEnd(inst->clipper, slot);
            continue;
        }

        const int has_dark = (slot->darkColor != NULL);
        const float drk_r = has_dark ? slot->darkColor->r : 0.0f;
        const float drk_g = has_dark ? slot->darkColor->g : 0.0f;
        const float drk_b = has_dark ? slot->darkColor->b : 0.0f;
        const spBlendMode blend = slot->data->blendMode;

        const float* draw_verts = inst->worldVerts;
        const float* draw_uvs = uvs;
        const unsigned short* draw_tris = indices;
        int draw_tris_count = indices_count;

        if (spSkeletonClipping_isClipping(inst->clipper)) {
            spSkeletonClipping_clipTriangles(
                inst->clipper,
                inst->worldVerts, verts_len,
                (unsigned short*)indices, indices_count,
                (float*)uvs, 2
            );
            draw_verts = inst->clipper->clippedVertices->items;
            draw_uvs = inst->clipper->clippedUVs->items;
            draw_tris = inst->clipper->clippedTriangles->items;
            draw_tris_count = inst->clipper->clippedTriangles->size;
        }

        for (int t = 0; t + 2 < draw_tris_count; t += 3) {
            const int i0 = (int)draw_tris[t] * 2;
            const int i1 = (int)draw_tris[t + 1] * 2;
            const int i2 = (int)draw_tris[t + 2] * 2;

            const float px0 = half_w + (draw_verts[i0] - cx) * sx;
            const float py0 = half_h - (draw_verts[i0 + 1] - cy) * scale;
            const float px1 = half_w + (draw_verts[i1] - cx) * sx;
            const float py1 = half_h - (draw_verts[i1 + 1] - cy) * scale;
            const float px2 = half_w + (draw_verts[i2] - cx) * sx;
            const float py2 = half_h - (draw_verts[i2 + 1] - cy) * scale;

            rasterize_triangle(
                rgba_buf, width, height, tex,
                px0, py0, draw_uvs[i0], draw_uvs[i0 + 1],
                px1, py1, draw_uvs[i1], draw_uvs[i1 + 1],
                px2, py2, draw_uvs[i2], draw_uvs[i2 + 1],
                lr, lg, lb, la,
                has_dark, drk_r, drk_g, drk_b,
                blend, inst->premultiplied,
                bbox_ptr
            );
            tris_drawn++;
        }

        spSkeletonClipping_clipEnd(inst->clipper, slot);
    }

    spSkeletonClipping_clipEnd2(inst->clipper);
    inst->last_buf = rgba_buf;
    inst->last_w = width;
    inst->last_h = height;
    if (bbox[2] >= bbox[0] && bbox[3] >= bbox[1]) {
        inst->last_x0 = bbox[0];
        inst->last_y0 = bbox[1];
        inst->last_x1 = bbox[2];
        inst->last_y1 = bbox[3];
        if (out_bbox) {
            out_bbox[0] = bbox[0];
            out_bbox[1] = bbox[1];
            out_bbox[2] = bbox[2];
            out_bbox[3] = bbox[3];
        }
    } else {
        inst->last_x0 = 0;
        inst->last_y0 = 0;
        inst->last_x1 = -1;
        inst->last_y1 = -1;
    }
    return tris_drawn;
}

EXPORT_API int sp38_render(
    void* handle,
    uint8_t* rgba_buf, int width, int height,
    float cx, float cy, float view_size, int flip_x
) {
    return sp38_render_ex(handle, rgba_buf, width, height, cx, cy, view_size, flip_x, NULL);
}
