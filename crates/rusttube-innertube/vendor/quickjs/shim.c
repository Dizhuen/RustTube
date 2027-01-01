#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <time.h>
#include "quickjs.h"

typedef struct {
    JSRuntime *rt;
    JSContext *ctx;
    uint64_t deadline_ms;
} RtJsHandle;

static uint64_t now_monotonic_ms(void) {
    struct timespec ts;
#ifdef CLOCK_MONOTONIC
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0) {
        return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000ULL);
    }
#endif
    return (uint64_t)time(NULL) * 1000ULL;
}

static int rt_js_interrupt_handler(JSRuntime *rt, void *opaque) {
    (void)rt;
    RtJsHandle *h = (RtJsHandle *)opaque;
    if (!h || h->deadline_ms == 0) {
        return 0;
    }
    return now_monotonic_ms() >= h->deadline_ms ? 1 : 0;
}

void *rt_js_new(size_t mem_limit, size_t stack_limit) {
    RtJsHandle *h = (RtJsHandle *)calloc(1, sizeof(RtJsHandle));
    if (!h) return NULL;
    h->rt = JS_NewRuntime();
    if (!h->rt) {
        free(h);
        return NULL;
    }
    if (mem_limit > 0) {
        JS_SetMemoryLimit(h->rt, mem_limit);
    }
    if (stack_limit > 0) {
        JS_SetMaxStackSize(h->rt, stack_limit);
    }
    JS_SetInterruptHandler(h->rt, rt_js_interrupt_handler, h);
    h->ctx = JS_NewContext(h->rt);
    if (!h->ctx) {
        JS_FreeRuntime(h->rt);
        free(h);
        return NULL;
    }
    return (void *)h;
}

void rt_js_free(void *handle) {
    if (!handle) return;
    RtJsHandle *h = (RtJsHandle *)handle;
    if (h->rt) JS_UpdateStackTop(h->rt);
    if (h->ctx) JS_FreeContext(h->ctx);
    if (h->rt) JS_FreeRuntime(h->rt);
    free(h);
}

void rt_js_gc(void *handle) {
    if (!handle) return;
    RtJsHandle *h = (RtJsHandle *)handle;
    if (h->rt) {
        JS_UpdateStackTop(h->rt);
        JS_RunGC(h->rt);
    }
}

int rt_js_set_global_str(void *handle, const char *name, const char *val, size_t val_len) {
    if (!handle || !name || !val) return -1;
    RtJsHandle *h = (RtJsHandle *)handle;
    JS_UpdateStackTop(h->rt);
    JSValue global = JS_GetGlobalObject(h->ctx);
    JSValue jstr = JS_NewStringLen(h->ctx, val, val_len);
    int rc = JS_SetPropertyStr(h->ctx, global, name, jstr);
    JS_FreeValue(h->ctx, global);
    return rc < 0 ? -1 : 0;
}

void rt_js_clear_global(void *handle, const char *name) {
    if (!handle || !name) return;
    RtJsHandle *h = (RtJsHandle *)handle;
    JS_UpdateStackTop(h->rt);
    JSValue global = JS_GetGlobalObject(h->ctx);
    JS_SetPropertyStr(h->ctx, global, name, JS_UNDEFINED);
    JS_FreeValue(h->ctx, global);
    JS_RunGC(h->rt);
}

static char *dup_cstr(const char *s) {
    if (!s) return NULL;
    size_t n = strlen(s);
    char *out = (char *)malloc(n + 1);
    if (!out) return NULL;
    memcpy(out, s, n + 1);
    return out;
}

char *rt_js_eval_str(void *handle, const char *code, size_t code_len, unsigned int timeout_ms, int *is_err) {
    if (is_err) *is_err = 1;
    if (!handle || !code) return dup_cstr("invalid js handle");
    RtJsHandle *h = (RtJsHandle *)handle;
    JS_UpdateStackTop(h->rt);
    h->deadline_ms = timeout_ms > 0 ? (now_monotonic_ms() + (uint64_t)timeout_ms) : 0;

    if (code_len >= (size_t)-1 || code_len > 16u * 1024u * 1024u) {
        h->deadline_ms = 0;
        return dup_cstr("js code exceeds size limit");
    }
    /* Rust caller passes a NUL-terminated buffer; avoid duplicating multi-MB base.js buffers. */
    JSValue val = JS_Eval(h->ctx, code, code_len, "<ejs>", JS_EVAL_TYPE_GLOBAL);
    h->deadline_ms = 0;

    if (JS_IsException(val)) {
        JSValue exc = JS_GetException(h->ctx);
        const char *msg = JS_ToCString(h->ctx, exc);
        char *out = dup_cstr(msg ? msg : "JS exception");
        if (msg) JS_FreeCString(h->ctx, msg);
        JS_FreeValue(h->ctx, exc);
        if (is_err) *is_err = 1;
        return out;
    }

    if (is_err) *is_err = 0;
    if (JS_IsUndefined(val) || JS_IsNull(val)) {
        JS_FreeValue(h->ctx, val);
        return dup_cstr("");
    }
    const char *res = JS_ToCString(h->ctx, val);
    char *out = dup_cstr(res ? res : "");
    if (res) JS_FreeCString(h->ctx, res);
    JS_FreeValue(h->ctx, val);
    return out;
}

void rt_js_free_str(char *s) {
    if (s) free(s);
}
