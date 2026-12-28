#define COBJMACROS
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <objbase.h>
#include <oleauto.h>
#include <uiautomation.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

static const GUID kClsidCuiAutomation = {
    0xff48dba4, 0x60ef, 0x4201, {0xaa, 0x87, 0x54, 0x10, 0x3e, 0xef, 0x59, 0x4e}
};
static const GUID kIidIuiAutomation = {
    0x30cbe57d, 0xd9d0, 0x452a, {0xab, 0x13, 0x7a, 0xc5, 0xac, 0x48, 0x25, 0xee}
};

#define UIA_MAX_QUEUE 512
#define UIA_MAX_VISITED 450
#define UIA_MAX_DEPTH 14
#define UIA_MAX_FINDALL 1024

typedef struct {
    int32_t control_type;
    int32_t left;
    int32_t top;
    int32_t right;
    int32_t bottom;
    int32_t is_enabled;
    char name[160];
} UiaNativeElem;

typedef struct {
    IUIAutomationElement* elem;
    int32_t depth;
} UiaQueueNode;

static bool is_interactive_control(CONTROLTYPEID ct) {
    return ct == UIA_ButtonControlTypeId
        || ct == UIA_CheckBoxControlTypeId
        || ct == UIA_ComboBoxControlTypeId
        || ct == UIA_EditControlTypeId
        || ct == UIA_HyperlinkControlTypeId
        || ct == UIA_ListItemControlTypeId
        || ct == UIA_MenuItemControlTypeId
        || ct == UIA_RadioButtonControlTypeId
        || ct == UIA_SliderControlTypeId
        || ct == UIA_TabItemControlTypeId
        || ct == UIA_TreeItemControlTypeId;
}

#ifdef _MSC_VER
static __declspec(thread) IUIAutomation* tls_uia = NULL;
#else
static __thread IUIAutomation* tls_uia = NULL;
#endif

static IUIAutomation* get_thread_uia(void) {
    if (tls_uia != NULL) {
        return tls_uia;
    }
    // Keep COM initialized on this thread so repeated 60ms UIA polls reuse IUIAutomation.
    HRESULT hr_co = CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (FAILED(hr_co) && hr_co != RPC_E_CHANGED_MODE) {
        return NULL;
    }
    HRESULT hr = CoCreateInstance(
        &kClsidCuiAutomation,
        NULL,
        CLSCTX_INPROC_SERVER,
        &kIidIuiAutomation,
        (void**)&tls_uia
    );
    if (FAILED(hr) || tls_uia == NULL) {
        tls_uia = NULL;
        return NULL;
    }
    return tls_uia;
}

static void copy_bstr_utf8(BSTR bstr, char* dst, int32_t dst_cap) {
    if (dst_cap <= 0) return;
    dst[0] = '\0';
    if (bstr == NULL) return;
    int wlen = (int)SysStringLen(bstr);
    if (wlen <= 0) return;
    int n = WideCharToMultiByte(CP_UTF8, 0, bstr, wlen, dst, dst_cap - 1, NULL, NULL);
    if (n > 0 && n < dst_cap) {
        dst[n] = '\0';
        return;
    }
    // Shrink UTF-16 length without splitting surrogate pairs so truncated UTF-8 stays valid.
    int max_w = wlen < (dst_cap - 1) ? wlen : (dst_cap - 1);
    while (max_w > 0) {
        if (max_w > 0 && max_w < wlen && bstr[max_w - 1] >= 0xD800 && bstr[max_w - 1] <= 0xDBFF) {
            max_w--;
            if (max_w <= 0) break;
        }
        n = WideCharToMultiByte(CP_UTF8, 0, bstr, max_w, dst, dst_cap - 1, NULL, NULL);
        if (n > 0 && n < dst_cap) {
            dst[n] = '\0';
            return;
        }
        max_w--;
    }
    dst[0] = '\0';
}

static IUIAutomationCondition* build_filtered_condition(IUIAutomation* uia, int32_t control_type, uint8_t only_enabled) {
    IUIAutomationCondition* type_cond = NULL;
    if (control_type > 0) {
        VARIANT v;
        VariantInit(&v);
        v.vt = VT_I4;
        v.lVal = control_type;
        if (FAILED(IUIAutomation_CreatePropertyCondition(uia, UIA_ControlTypePropertyId, v, &type_cond)) || type_cond == NULL) {
            return NULL;
        }
    } else {
        CONTROLTYPEID kTypes[11];
        kTypes[0] = UIA_ButtonControlTypeId;
        kTypes[1] = UIA_CheckBoxControlTypeId;
        kTypes[2] = UIA_ComboBoxControlTypeId;
        kTypes[3] = UIA_EditControlTypeId;
        kTypes[4] = UIA_HyperlinkControlTypeId;
        kTypes[5] = UIA_ListItemControlTypeId;
        kTypes[6] = UIA_MenuItemControlTypeId;
        kTypes[7] = UIA_RadioButtonControlTypeId;
        kTypes[8] = UIA_SliderControlTypeId;
        kTypes[9] = UIA_TabItemControlTypeId;
        kTypes[10] = UIA_TreeItemControlTypeId;
        int32_t num_types = (int32_t)(sizeof(kTypes) / sizeof(kTypes[0]));
        for (int32_t i = 0; i < num_types; i++) {
            VARIANT v;
            VariantInit(&v);
            v.vt = VT_I4;
            v.lVal = kTypes[i];
            IUIAutomationCondition* c = NULL;
            if (FAILED(IUIAutomation_CreatePropertyCondition(uia, UIA_ControlTypePropertyId, v, &c)) || c == NULL) {
                if (type_cond != NULL) IUIAutomationCondition_Release(type_cond);
                return NULL;
            }
            if (type_cond == NULL) {
                type_cond = c;
            } else {
                IUIAutomationCondition* merged = NULL;
                HRESULT hr = IUIAutomation_CreateOrCondition(uia, type_cond, c, &merged);
                IUIAutomationCondition_Release(type_cond);
                IUIAutomationCondition_Release(c);
                if (FAILED(hr) || merged == NULL) {
                    return NULL;
                }
                type_cond = merged;
            }
        }
    }

    VARIANT v_off;
    VariantInit(&v_off);
    v_off.vt = VT_BOOL;
    v_off.boolVal = VARIANT_FALSE;
    IUIAutomationCondition* on_screen = NULL;
    if (FAILED(IUIAutomation_CreatePropertyCondition(uia, UIA_IsOffscreenPropertyId, v_off, &on_screen)) || on_screen == NULL) {
        IUIAutomationCondition_Release(type_cond);
        return NULL;
    }

    IUIAutomationCondition* combined = NULL;
    HRESULT hr = IUIAutomation_CreateAndCondition(uia, on_screen, type_cond, &combined);
    IUIAutomationCondition_Release(on_screen);
    IUIAutomationCondition_Release(type_cond);
    if (FAILED(hr) || combined == NULL) {
        return NULL;
    }

    if (only_enabled != 0) {
        VARIANT v_en;
        VariantInit(&v_en);
        v_en.vt = VT_BOOL;
        v_en.boolVal = VARIANT_TRUE;
        IUIAutomationCondition* enabled_cond = NULL;
        if (FAILED(IUIAutomation_CreatePropertyCondition(uia, UIA_IsEnabledPropertyId, v_en, &enabled_cond)) || enabled_cond == NULL) {
            IUIAutomationCondition_Release(combined);
            return NULL;
        }
        IUIAutomationCondition* merged = NULL;
        hr = IUIAutomation_CreateAndCondition(uia, combined, enabled_cond, &merged);
        IUIAutomationCondition_Release(combined);
        IUIAutomationCondition_Release(enabled_cond);
        if (FAILED(hr) || merged == NULL) {
            return NULL;
        }
        combined = merged;
    }

    return combined;
}

static void fill_elem_from_cached(IUIAutomationElement* el, UiaNativeElem* dst, CONTROLTYPEID ct, RECT rc) {
    dst->control_type = (int32_t)ct;
    dst->left = (int32_t)rc.left;
    dst->top = (int32_t)rc.top;
    dst->right = (int32_t)rc.right;
    dst->bottom = (int32_t)rc.bottom;
    BOOL is_en = TRUE;
    if (FAILED(IUIAutomationElement_get_CachedIsEnabled(el, &is_en))) {
        is_en = TRUE;
    }
    dst->is_enabled = is_en ? 1 : 0;
    dst->name[0] = '\0';

    BSTR bname = NULL;
    if (SUCCEEDED(IUIAutomationElement_get_CachedName(el, &bname)) && bname != NULL) {
        copy_bstr_utf8(bname, dst->name, (int32_t)sizeof(dst->name));
        SysFreeString(bname);
    }
}

static IUIAutomationCacheRequest* create_elem_cache_request(IUIAutomation* uia) {
    IUIAutomationCacheRequest* cache = NULL;
    if (FAILED(IUIAutomation_CreateCacheRequest(uia, &cache)) || cache == NULL) {
        return NULL;
    }
    IUIAutomationCacheRequest_AddProperty(cache, UIA_ControlTypePropertyId);
    IUIAutomationCacheRequest_AddProperty(cache, UIA_NamePropertyId);
    IUIAutomationCacheRequest_AddProperty(cache, UIA_BoundingRectanglePropertyId);
    IUIAutomationCacheRequest_AddProperty(cache, UIA_IsOffscreenPropertyId);
    IUIAutomationCacheRequest_AddProperty(cache, UIA_IsEnabledPropertyId);
    return cache;
}

static int32_t uia_collect_findall(
    IUIAutomation* uia,
    IUIAutomationElement* root,
    int32_t control_type,
    uint8_t only_enabled,
    UiaNativeElem* out_buf,
    int32_t max_out
) {
    IUIAutomationCondition* cond = build_filtered_condition(uia, control_type, only_enabled);
    if (cond == NULL) {
        return -1;
    }
    IUIAutomationCacheRequest* cache = create_elem_cache_request(uia);
    if (cache == NULL) {
        IUIAutomationCondition_Release(cond);
        return -1;
    }

    IUIAutomationElementArray* arr = NULL;
    HRESULT hr = IUIAutomationElement_FindAllBuildCache(root, TreeScope_Descendants, cond, cache, &arr);
    IUIAutomationCacheRequest_Release(cache);
    IUIAutomationCondition_Release(cond);
    if (FAILED(hr) || arr == NULL) {
        return -1;
    }

    int len = 0;
    if (FAILED(IUIAutomationElementArray_get_Length(arr, &len)) || len <= 0) {
        IUIAutomationElementArray_Release(arr);
        return 0;
    }
    if (len > UIA_MAX_FINDALL) {
        len = UIA_MAX_FINDALL;
    }

    int32_t count = 0;
    for (int i = 0; i < len && count < max_out; i++) {
        IUIAutomationElement* el = NULL;
        if (FAILED(IUIAutomationElementArray_GetElement(arr, i, &el)) || el == NULL) {
            continue;
        }
        BOOL is_offscreen = FALSE;
        if (SUCCEEDED(IUIAutomationElement_get_CachedIsOffscreen(el, &is_offscreen)) && is_offscreen) {
            IUIAutomationElement_Release(el);
            continue;
        }
        CONTROLTYPEID ct = 0;
        if (SUCCEEDED(IUIAutomationElement_get_CachedControlType(el, &ct)) &&
            (control_type > 0 ? ct == (CONTROLTYPEID)control_type : is_interactive_control(ct))) {
            RECT rc = {0, 0, 0, 0};
            if (SUCCEEDED(IUIAutomationElement_get_CachedBoundingRectangle(el, &rc)) &&
                rc.right > rc.left && rc.bottom > rc.top) {
                fill_elem_from_cached(el, &out_buf[count], ct, rc);
                count++;
            }
        }
        IUIAutomationElement_Release(el);
    }

    IUIAutomationElementArray_Release(arr);
    return count;
}

static int32_t uia_collect_bfs(IUIAutomation* uia, IUIAutomationElement* root, UiaNativeElem* out_buf, int32_t max_out) {
    IUIAutomationTreeWalker* walker = NULL;
    HRESULT hr = IUIAutomation_get_ControlViewWalker(uia, &walker);
    if (FAILED(hr) || walker == NULL) {
        return 0;
    }

    UiaQueueNode* q = (UiaQueueNode*)HeapAlloc(GetProcessHeap(), 0, sizeof(UiaQueueNode) * UIA_MAX_QUEUE);
    if (q == NULL) {
        IUIAutomationTreeWalker_Release(walker);
        return 0;
    }

    IUIAutomationElement_AddRef(root);
    int32_t head = 0;
    int32_t tail = 0;
    int32_t visited = 0;
    int32_t count = 0;

    q[tail].elem = root;
    q[tail].depth = 0;
    tail++;

    while (head < tail && count < max_out && visited < UIA_MAX_VISITED) {
        UiaQueueNode cur = q[head++];
        IUIAutomationElement* el = cur.elem;
        int32_t depth = cur.depth;
        visited++;

        BOOL is_offscreen = FALSE;
        if (SUCCEEDED(IUIAutomationElement_get_CurrentIsOffscreen(el, &is_offscreen)) && is_offscreen) {
            IUIAutomationElement_Release(el);
            continue;
        }

        CONTROLTYPEID ct = 0;
        if (SUCCEEDED(IUIAutomationElement_get_CurrentControlType(el, &ct)) && is_interactive_control(ct)) {
            RECT rc = {0, 0, 0, 0};
            if (SUCCEEDED(IUIAutomationElement_get_CurrentBoundingRectangle(el, &rc)) &&
                rc.right > rc.left && rc.bottom > rc.top) {
                UiaNativeElem* dst = &out_buf[count];
                dst->control_type = (int32_t)ct;
                dst->left = (int32_t)rc.left;
                dst->top = (int32_t)rc.top;
                dst->right = (int32_t)rc.right;
                dst->bottom = (int32_t)rc.bottom;
                BOOL is_en = TRUE;
                if (FAILED(IUIAutomationElement_get_CurrentIsEnabled(el, &is_en))) {
                    is_en = TRUE;
                }
                dst->is_enabled = is_en ? 1 : 0;
                dst->name[0] = '\0';

                BSTR bname = NULL;
                if (SUCCEEDED(IUIAutomationElement_get_CurrentName(el, &bname)) && bname != NULL) {
                    copy_bstr_utf8(bname, dst->name, (int32_t)sizeof(dst->name));
                    SysFreeString(bname);
                }
                count++;
            }
        }

        if (depth < UIA_MAX_DEPTH && visited < UIA_MAX_VISITED && count < max_out && tail < UIA_MAX_QUEUE) {
            IUIAutomationElement* child = NULL;
            if (SUCCEEDED(IUIAutomationTreeWalker_GetFirstChildElement(walker, el, &child)) && child != NULL) {
                while (child != NULL) {
                    if (tail < UIA_MAX_QUEUE) {
                        q[tail].elem = child;
                        q[tail].depth = depth + 1;
                        tail++;
                    } else {
                        IUIAutomationElement_Release(child);
                        break;
                    }
                    IUIAutomationElement* next = NULL;
                    if (FAILED(IUIAutomationTreeWalker_GetNextSiblingElement(walker, child, &next))) {
                        next = NULL;
                    }
                    child = next;
                }
            }
        }

        IUIAutomationElement_Release(el);
    }

    while (head < tail) {
        IUIAutomationElement_Release(q[head++].elem);
    }

    HeapFree(GetProcessHeap(), 0, q);
    IUIAutomationTreeWalker_Release(walker);
    return count;
}

static int32_t uia_collect_once(
    IUIAutomation* uia,
    IUIAutomationElement* root,
    int32_t control_type,
    uint8_t only_enabled,
    UiaNativeElem* out_buf,
    int32_t max_out
) {
    int32_t count = uia_collect_findall(uia, root, control_type, only_enabled, out_buf, max_out);
    if (count < 0 && control_type == 0) {
        count = uia_collect_bfs(uia, root, out_buf, max_out);
    }
    return count < 0 ? 0 : count;
}

int32_t uia_inspect_window_typed_c(
    intptr_t hwnd_raw,
    int32_t control_type,
    uint8_t only_enabled,
    UiaNativeElem* out_buf,
    int32_t max_out,
    uint8_t retry_cold
) {
    if (hwnd_raw == 0 || out_buf == NULL || max_out <= 0) {
        return 0;
    }

    IUIAutomation* uia = get_thread_uia();
    if (uia == NULL) {
        return 0;
    }

    IUIAutomationElement* root = NULL;
    HRESULT hr = IUIAutomation_ElementFromHandle(uia, (HWND)hwnd_raw, &root);
    if (FAILED(hr) || root == NULL) {
        return 0;
    }

    int32_t count = uia_collect_once(uia, root, control_type, only_enabled, out_buf, max_out);
    // Cold Electron/Chromium AXTree wake-up: first UIA query triggers lazy tree build.
    if (retry_cold != 0 && count <= 4 && max_out > 4) {
        Sleep(180);
        int32_t retry_count = uia_collect_once(uia, root, control_type, only_enabled, out_buf, max_out);
        if (retry_count > count) {
            count = retry_count;
        }
    }

    IUIAutomationElement_Release(root);
    return count;
}

int32_t uia_inspect_window_c(intptr_t hwnd_raw, UiaNativeElem* out_buf, int32_t max_out) {
    return uia_inspect_window_typed_c(hwnd_raw, 0, 0, out_buf, max_out, 1);
}

int32_t uia_find_exact_c(
    intptr_t hwnd_raw,
    int32_t control_type,
    const char* name_utf8,
    uint8_t only_enabled,
    UiaNativeElem* out_elem
) {
    if (hwnd_raw == 0 || name_utf8 == NULL || name_utf8[0] == '\0' || out_elem == NULL) {
        return 0;
    }

    int wlen = MultiByteToWideChar(CP_UTF8, 0, name_utf8, -1, NULL, 0);
    if (wlen <= 1 || wlen > 512) {
        return 0;
    }
    wchar_t wbuf[512];
    if (MultiByteToWideChar(CP_UTF8, 0, name_utf8, -1, wbuf, wlen) <= 0) {
        return 0;
    }

    IUIAutomation* uia = get_thread_uia();
    IUIAutomationElement* root = NULL;
    IUIAutomationCondition* base_cond = NULL;
    IUIAutomationCondition* name_cond = NULL;
    IUIAutomationCondition* cond = NULL;
    IUIAutomationCacheRequest* cache = NULL;
    IUIAutomationElement* el = NULL;
    BSTR bname = NULL;
    int32_t found = 0;

    if (uia == NULL) {
        return 0;
    }

    HRESULT hr = IUIAutomation_ElementFromHandle(uia, (HWND)hwnd_raw, &root);
    if (FAILED(hr) || root == NULL) {
        goto cleanup;
    }

    base_cond = build_filtered_condition(uia, control_type, only_enabled);
    if (base_cond == NULL) {
        goto cleanup;
    }

    bname = SysAllocString(wbuf);
    if (bname == NULL) {
        goto cleanup;
    }
    VARIANT v_name;
    VariantInit(&v_name);
    v_name.vt = VT_BSTR;
    v_name.bstrVal = bname;

    hr = IUIAutomation_CreatePropertyCondition(uia, UIA_NamePropertyId, v_name, &name_cond);
    if (FAILED(hr) || name_cond == NULL) {
        goto cleanup;
    }

    hr = IUIAutomation_CreateAndCondition(uia, base_cond, name_cond, &cond);
    if (FAILED(hr) || cond == NULL) {
        goto cleanup;
    }

    cache = create_elem_cache_request(uia);
    if (cache == NULL) {
        goto cleanup;
    }

    hr = IUIAutomationElement_FindFirstBuildCache(root, TreeScope_Descendants, cond, cache, &el);
    if (SUCCEEDED(hr) && el != NULL) {
        BOOL is_offscreen = FALSE;
        if (!(SUCCEEDED(IUIAutomationElement_get_CachedIsOffscreen(el, &is_offscreen)) && is_offscreen)) {
            CONTROLTYPEID ct = 0;
            RECT rc = {0, 0, 0, 0};
            if (SUCCEEDED(IUIAutomationElement_get_CachedControlType(el, &ct)) &&
                (control_type > 0 ? ct == (CONTROLTYPEID)control_type : is_interactive_control(ct)) &&
                SUCCEEDED(IUIAutomationElement_get_CachedBoundingRectangle(el, &rc)) &&
                rc.right > rc.left && rc.bottom > rc.top) {
                fill_elem_from_cached(el, out_elem, ct, rc);
                found = 1;
            }
        }
    }

cleanup:
    if (el != NULL) IUIAutomationElement_Release(el);
    if (cache != NULL) IUIAutomationCacheRequest_Release(cache);
    if (cond != NULL) IUIAutomationCondition_Release(cond);
    if (name_cond != NULL) IUIAutomationCondition_Release(name_cond);
    if (bname != NULL) SysFreeString(bname);
    if (base_cond != NULL) IUIAutomationCondition_Release(base_cond);
    if (root != NULL) IUIAutomationElement_Release(root);
    return found;
}
