/*
 * 插件运行时模块的导出：把 QuickJS-NG 包成宿主（crates/petalfall-plugin 的 abi 模块）约定的二进制接口。
 *
 * 一个模块实例只跑一个插件。宿主先调 _initialize 与 pf_boot（建引擎、求值 prelude.js），再调 pf_load
 * （求值 main.js 并等 activate 落定），之后每次面板渲染、面板事件、命令都是一次 pf_dispatch。每次只有一个
 * 顶层调用；它在等宿主调用时返回 PENDING，宿主把结果逐个经 pf_resolve 交回，直到落定。
 *
 * 缓冲区的归属：
 * - 宿主写入的数据用 pf_alloc 申请。pf_alloc(len) 实际多给 1 字节，读取方在末尾补 NUL 后就地交给要求以 NUL
 *   结尾的 JS_Eval 与 JS_ParseJSON，省掉一次复制（main.js 至多 2 MiB，联网结果至多 16 MiB）。导出函数不接管
 *   这些缓冲区，宿主用完后自己 pf_free。
 * - 输出缓冲区归本模块，pf_output_ptr、pf_output_len 指向最近一次落定的输出，下一次导出调用前有效，宿主不得释放。
 *
 * 失败的归类：
 * - 中断回调要求停下时 QuickJS 抛出不可捕获的错误；这里另记一个标志，之后一律报 INTERRUPTED。
 * - 引擎内存不足（堆到 jsHeapLimit，或线性内存到上限）时 QuickJS-NG 抛出不可捕获的 InternalError，
 *   堆满到连这个错误对象都建不出来时抛出 null。落到顶层的报 OUT_OF_MEMORY；插件接住了 null 就按它的返回值算。
 * - 报过 INTERRUPTED 或 OUT_OF_MEMORY 之后，引擎状态不再可信，之后的导出调用都原样返回这个状态。
 * - 其余失败是脚本异常（SETTLED_ERR），实例照常可用。
 */

#include <malloc.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "quickjs.h"

#define PF_IMPORT(name) __attribute__((import_module("petalfall"), import_name(name)))
#define PF_EXPORT(name) __attribute__((export_name(name)))

PF_IMPORT("host_call") extern int32_t pf_import_host_call(int32_t call_id, int32_t req_ptr, int32_t req_len);
PF_IMPORT("interrupt") extern int32_t pf_import_interrupt(void);
PF_IMPORT("log") extern void pf_import_log(int32_t level, int32_t ptr, int32_t len);

/* wasi-stubs.c：random_get 的种子。 */
extern void pf_stub_seed_random(uint32_t seed);

/* 与 abi.rs 的常量一致。 */
enum {
    STATUS_SETTLED_OK = 0,
    STATUS_PENDING = 1,
    STATUS_SETTLED_ERR = 2,
    STATUS_INTERRUPTED = 3,
    STATUS_OUT_OF_MEMORY = 4,
    STATUS_PROTOCOL = 5,
};
enum { HOST_CALL_QUEUED = 0 };
enum { INTERRUPT_CONTINUE = 0 };
enum { RESOLVE_ERR = 0, RESOLVE_OK = 1 };
enum { LOG_ERROR = 3 };

/* 与 limits::HOST_CALL_MAX_BYTES 一致。超长的请求不交给宿主，JS 侧直接以 invalid_argument 拒绝。 */
#define HOST_CALL_MAX_BYTES ((size_t)(1u << 20) + (16u << 10))

/* native.hostCall 的特殊返回值，与 prelude.js 一致。 */
enum { NATIVE_QUEUE_FULL = -1, NATIVE_TOO_LARGE = -2 };

/*
 * QuickJS 递归深度的检查线。C 栈（链接时 -z stack-size=1 MiB）在线性内存里，越界没有保护页；
 * 给不检查栈深的 C 代码留出 256 KiB 余量，JS 递归过深先在 JS 里抛 RangeError。
 */
#define JS_STACK_LIMIT ((size_t)768 << 10)

static const char prelude_source[] = {
#embed "prelude.js"
    , 0
};

enum phase { PHASE_FRESH, PHASE_BOOTED, PHASE_LOADED };

static enum phase phase = PHASE_FRESH;
static JSRuntime *rt;
static JSContext *ctx;
static JSValue fn_dispatch;
static JSValue fn_load;
static JSValue fn_resolve;

/* 中断回调已要求停下。粘住：被打断的实例不再继续执行。 */
static bool interrupted;
/* 报过 INTERRUPTED 或 OUT_OF_MEMORY 后的状态；-1 表示没有。 */
static int32_t fatal_status = -1;

/* 当前顶层调用：pf_load 或一次 pf_dispatch。 */
static bool top_active;
static bool top_is_load;
static bool top_settled;
static int32_t top_status;
static JSValue top_promise;

/* 当前顶层调用里已交给宿主、还没落定的宿主调用数。 */
static int32_t outstanding;
static int32_t next_call_id = 1;

static char *output;
static size_t output_len;

/* ---------- JS 堆 ---------- */

/*
 * 堆上限（cfg.jsHeapLimit）在 QuickJS 的分配函数这一层执行，而不用 JS_SetMemoryLimit：QuickJS 按上限拒绝时
 * 不经过分配函数，堆满到连错误对象都建不出来时抛出的又是 null，这里看不到拒绝就分不清那是内存不足还是插件
 * 自己 throw null。在这一层计的是 malloc 实际交出的字节，正是占线性内存的量，比 QuickJS 按块记的账更贴近
 * 「先于线性内存撑满在 JS 里抛内存不足」的用意。
 */
static size_t heap_used;
/* 生效中的上限。启动配置读到之前、以及整理输出期间是 SIZE_MAX。 */
static size_t heap_cap = SIZE_MAX;
static size_t heap_limit = SIZE_MAX;
/* 当前顶层调用里有分配被拒（到了上限，或线性内存不足）。 */
static bool heap_refused;

static bool heap_admit(size_t growth)
{
    if (heap_used > heap_cap || growth > heap_cap - heap_used) {
        heap_refused = true;
        return false;
    }
    return true;
}

static void *heap_malloc(void *opaque, size_t size)
{
    (void)opaque;
    if (!heap_admit(size)) {
        return NULL;
    }
    void *ptr = malloc(size);
    if (ptr == NULL) {
        heap_refused = true;
        return NULL;
    }
    heap_used += malloc_usable_size(ptr);
    return ptr;
}

static void *heap_calloc(void *opaque, size_t count, size_t size)
{
    (void)opaque;
    if (size != 0 && count > SIZE_MAX / size) {
        heap_refused = true;
        return NULL;
    }
    if (!heap_admit(count * size)) {
        return NULL;
    }
    void *ptr = calloc(count, size);
    if (ptr == NULL) {
        heap_refused = true;
        return NULL;
    }
    heap_used += malloc_usable_size(ptr);
    return ptr;
}

static void heap_free(void *opaque, void *ptr)
{
    (void)opaque;
    if (ptr != NULL) {
        heap_used -= malloc_usable_size(ptr);
        free(ptr);
    }
}

static void *heap_realloc(void *opaque, void *ptr, size_t size)
{
    if (ptr == NULL) {
        return heap_malloc(opaque, size);
    }
    size_t old_size = malloc_usable_size(ptr);
    if (size > old_size && !heap_admit(size - old_size)) {
        return NULL;
    }
    void *moved = realloc(ptr, size);
    if (moved == NULL) {
        heap_refused = true;
        return NULL;
    }
    heap_used = heap_used - old_size + malloc_usable_size(moved);
    return moved;
}

static size_t heap_usable_size(const void *ptr)
{
    return malloc_usable_size((void *)ptr);
}

static const JSMallocFunctions heap_functions = {
    heap_calloc, heap_malloc, heap_free, heap_realloc, heap_usable_size,
};

/* ---------- 输出 ---------- */

static void clear_output(void)
{
    free(output);
    output = NULL;
    output_len = 0;
}

static bool set_output(const char *data, size_t len)
{
    char *copy = malloc(len + 1);
    if (copy == NULL) {
        return false;
    }
    memcpy(copy, data, len);
    copy[len] = '\0';
    free(output);
    output = copy;
    output_len = len;
    return true;
}

/* JSON 字符串字面量，用于 PROTOCOL 的说明文字：那时引擎可能还没建好，不能借 JSON.stringify。 */
static void append_json_string(char **cursor, const char *text)
{
    static const char hex[] = "0123456789abcdef";
    char *out = *cursor;
    *out++ = '"';
    for (const unsigned char *p = (const unsigned char *)text; *p != '\0'; p++) {
        unsigned char c = *p;
        if (c == '"' || c == '\\') {
            *out++ = '\\';
            *out++ = (char)c;
        } else if (c < 0x20) {
            *out++ = '\\';
            *out++ = 'u';
            *out++ = '0';
            *out++ = '0';
            *out++ = hex[c >> 4];
            *out++ = hex[c & 0xf];
        } else {
            *out++ = (char)c;
        }
    }
    *out++ = '"';
    *cursor = out;
}

/* PROTOCOL 的输出 {"reason": ...}。 */
static int32_t protocol(const char *reason)
{
    /* 最坏每个字节转义成 6 个字符。 */
    size_t capacity = strlen(reason) * 6 + 16;
    char *buffer = malloc(capacity);
    if (buffer == NULL) {
        return STATUS_OUT_OF_MEMORY;
    }
    char *cursor = buffer;
    memcpy(cursor, "{\"reason\":", 10);
    cursor += 10;
    append_json_string(&cursor, reason);
    *cursor++ = '}';
    bool stored = set_output(buffer, (size_t)(cursor - buffer));
    free(buffer);
    return stored ? STATUS_PROTOCOL : STATUS_OUT_OF_MEMORY;
}

/* 把 JS 字符串原样作为输出。 */
static bool set_output_js_string(JSValueConst value)
{
    size_t len;
    const char *text = JS_ToCStringLen(ctx, &len, value);
    if (text == NULL) {
        return false;
    }
    bool stored = set_output(text, len);
    JS_FreeCString(ctx, text);
    return stored;
}

/* ---------- 失败的归类 ---------- */

static void free_exception(void)
{
    JS_FreeValue(ctx, JS_GetException(ctx));
}

/*
 * 中断与内存不足之外返回 -1。
 *
 * 内存不足的认法：这次顶层调用里有分配被拒，失败的值又是 null 或不可捕获的错误。QuickJS-NG 把 InternalError
 * 一律设成不可捕获，内存不足时抛的就是它，插件接不住；堆满到建不出错误对象时抛 null（这个插件接得住）；
 * 堆刚满时错误对象可能连说明文字都没有，所以不看说明文字。分配被拒的标志由 heap_* 分配函数设置，引擎的
 * 每一次分配都经过它们。
 */
static int32_t abort_status(JSValueConst failure)
{
    if (interrupted) {
        return STATUS_INTERRUPTED;
    }
    if (heap_refused && (JS_IsNull(failure) || JS_IsUncatchableError(failure))) {
        return STATUS_OUT_OF_MEMORY;
    }
    return -1;
}

static int32_t become_fatal(int32_t status)
{
    fatal_status = status;
    clear_output();
    return status;
}

/*
 * 归类的同时放开 JS 堆上限：堆刚满时连拼一条错误说明都申请不到内存。线性内存另有上限兜底，
 * 放开的这段只用于整理输出，整理完恢复。
 */
static void lift_heap_limit(void)
{
    heap_cap = SIZE_MAX;
}

static void restore_heap_limit(void)
{
    heap_cap = heap_limit;
}

/* 取当前异常并归类；不属于中断与内存不足的，按 PROTOCOL 报告，说明文字是 what。 */
static int32_t pending_exception_as_protocol(const char *what)
{
    JSValue failure = JS_GetException(ctx);
    lift_heap_limit();
    int32_t status = abort_status(failure);
    JS_FreeValue(ctx, failure);
    restore_heap_limit();
    if (status >= 0) {
        return become_fatal(status);
    }
    return protocol(what);
}

/*
 * SETTLED_ERR 的输出 {"message","stack"}，接管两个值。用引擎自己的 JSON 序列化拼装，落单的代理项也能转成
 * 合法的 UTF-8。
 */
static int32_t settle_error_record(JSValue message, JSValue stack)
{
    if (JS_IsException(message)) {
        JS_FreeValue(ctx, stack);
        return pending_exception_as_protocol("无法整理脚本异常");
    }
    JSValue record = JS_NewObject(ctx);
    if (JS_IsException(record)) {
        JS_FreeValue(ctx, message);
        JS_FreeValue(ctx, stack);
        return pending_exception_as_protocol("无法整理脚本异常");
    }
    /* 定义自有属性，不经插件可能在 Object.prototype 上装的存值函数。 */
    JS_DefinePropertyValueStr(ctx, record, "message", message, JS_PROP_C_W_E);
    JS_DefinePropertyValueStr(ctx, record, "stack", stack, JS_PROP_C_W_E);
    JSValue json = JS_JSONStringify(ctx, record, JS_UNDEFINED, JS_UNDEFINED);
    JS_FreeValue(ctx, record);
    if (JS_IsException(json)) {
        return pending_exception_as_protocol("无法整理脚本异常");
    }
    bool stored = set_output_js_string(json);
    JS_FreeValue(ctx, json);
    if (!stored) {
        return become_fatal(STATUS_OUT_OF_MEMORY);
    }
    return STATUS_SETTLED_ERR;
}

/* 脚本异常：message 取 String(值)，Error 即「名称: 说明」；stack 取 Error 的 stack。 */
static int32_t settle_script_error(JSValueConst failure)
{
    JSValue message = JS_ToString(ctx, failure);
    if (JS_IsException(message)) {
        JSValue nested = JS_GetException(ctx);
        int32_t status = abort_status(nested);
        JS_FreeValue(ctx, nested);
        if (status >= 0) {
            return become_fatal(status);
        }
        /* 抛出的值连 String() 都会再抛异常（比如改坏了的 toString），只能如实说明。 */
        message = JS_NewString(ctx, "（抛出的值无法转换为文字）");
    }
    JSValue stack = JS_NULL;
    if (JS_IsError(failure)) {
        JSValue value = JS_GetPropertyStr(ctx, failure, "stack");
        if (JS_IsException(value)) {
            JSValue nested = JS_GetException(ctx);
            int32_t status = abort_status(nested);
            JS_FreeValue(ctx, nested);
            if (status >= 0) {
                JS_FreeValue(ctx, message);
                return become_fatal(status);
            }
        } else if (JS_IsString(value)) {
            stack = value;
        } else {
            JS_FreeValue(ctx, value);
        }
    }
    return settle_error_record(message, stack);
}

/* 一次失败（同步抛出或 Promise 拒绝）落成状态与输出。 */
static int32_t settle_failure(JSValueConst failure)
{
    lift_heap_limit();
    int32_t status = abort_status(failure);
    if (status >= 0) {
        restore_heap_limit();
        return become_fatal(status);
    }
    status = settle_script_error(failure);
    restore_heap_limit();
    return status;
}

/* ---------- 顶层调用 ---------- */

static void begin_top(bool is_load)
{
    if (top_active && !top_settled) {
        JS_FreeValue(ctx, top_promise);
    }
    top_active = true;
    top_is_load = is_load;
    top_settled = false;
    top_promise = JS_UNDEFINED;
    heap_refused = false;
}

static int32_t finish_top(int32_t status)
{
    JS_FreeValue(ctx, top_promise);
    top_promise = JS_UNDEFINED;
    top_settled = true;
    top_status = status;
    if (top_is_load && status == STATUS_SETTLED_OK) {
        phase = PHASE_LOADED;
    }
    return status;
}

/*
 * 顶层调用以同步抛出告终：main.js 语法错误，或者不可捕获的错误（中断、内存不足、插件自己 throw 的
 * InternalError）越过了异步函数，从 JS_Call 直接冒出来。
 */
static int32_t finish_top_with_exception(void)
{
    JSValue failure = JS_GetException(ctx);
    int32_t status = settle_failure(failure);
    JS_FreeValue(ctx, failure);
    return finish_top(status);
}

/*
 * 跑完已排队的 Promise 任务。任务失败说明有不可捕获的错误越过了异步函数；插件代码都在当前顶层调用里跑，
 * 这就是它的结果。顶层调用已经落定时，迟到的失败只能记进插件日志，中断与内存不足仍照常报告。
 * 返回 -1 表示任务都跑完了、没有失败。
 */
static int32_t drain_jobs(void)
{
    for (;;) {
        JSContext *job_ctx;
        int ran = JS_ExecutePendingJob(rt, &job_ctx);
        if (ran == 0) {
            return -1;
        }
        if (ran > 0) {
            continue;
        }
        if (top_active && !top_settled) {
            return finish_top_with_exception();
        }
        JSValue failure = JS_GetException(ctx);
        lift_heap_limit();
        int32_t status = abort_status(failure);
        if (status < 0) {
            const char *text = JS_ToCString(ctx, failure);
            if (text != NULL) {
                pf_import_log(LOG_ERROR, (int32_t)(uintptr_t)text, (int32_t)strlen(text));
                JS_FreeCString(ctx, text);
            } else {
                free_exception();
            }
        }
        restore_heap_limit();
        JS_FreeValue(ctx, failure);
        if (status >= 0) {
            return become_fatal(status);
        }
    }
}

/* 跑完排队的任务，再看顶层调用落没落定。 */
static int32_t advance(void)
{
    int32_t status = drain_jobs();
    if (status >= 0) {
        return status;
    }
    if (top_settled) {
        /* 顶层调用落定之后才到的宿主结果：Promise 照常落定，状态与输出仍是那次落定的。 */
        return top_status;
    }
    switch (JS_PromiseState(ctx, top_promise)) {
    case JS_PROMISE_PENDING:
        if (outstanding > 0) {
            clear_output();
            return STATUS_PENDING;
        }
        /* 没有等待中的宿主调用，也没有待执行的任务：这个 Promise 再也不会落定，按脚本错误报告。 */
        return finish_top(settle_error_record(
            JS_NewString(ctx, "处理函数返回的 Promise 无法落定：没有等待中的宿主调用"), JS_NULL));
    case JS_PROMISE_FULFILLED: {
        JSValue result = JS_PromiseResult(ctx, top_promise);
        if (!JS_IsString(result)) {
            JS_FreeValue(ctx, result);
            return finish_top(protocol("prelude 交回的结果不是字符串"));
        }
        bool stored = set_output_js_string(result);
        JS_FreeValue(ctx, result);
        if (!stored) {
            return finish_top(become_fatal(STATUS_OUT_OF_MEMORY));
        }
        return finish_top(STATUS_SETTLED_OK);
    }
    case JS_PROMISE_REJECTED: {
        JSValue reason = JS_PromiseResult(ctx, top_promise);
        status = settle_failure(reason);
        JS_FreeValue(ctx, reason);
        return finish_top(status);
    }
    default:
        return finish_top(protocol("prelude 交回的不是 Promise"));
    }
}

/* ---------- 宿主数据 ---------- */

/* 宿主经 pf_alloc 写入的 len 字节，补上结尾的 NUL。 */
static char *host_text(int32_t ptr, int32_t len)
{
    static char empty[1];
    if (len < 0) {
        return NULL;
    }
    if (ptr == 0) {
        return len == 0 ? empty : NULL;
    }
    char *text = (char *)(uintptr_t)(uint32_t)ptr;
    text[len] = '\0';
    return text;
}

/* 解析宿主交来的 JSON；失败时返回状态，成功返回 -1。 */
static int32_t parse_host_json(int32_t ptr, int32_t len, const char *what, JSValue *parsed)
{
    char *text = host_text(ptr, len);
    if (text == NULL) {
        return protocol(what);
    }
    JSValue value = JS_ParseJSON(ctx, text, (size_t)len, "<host>");
    if (JS_IsException(value)) {
        return pending_exception_as_protocol(what);
    }
    *parsed = value;
    return -1;
}

/* ---------- 交给 prelude 的本地函数 ---------- */

static JSValue native_host_call(JSContext *c, JSValueConst this_val, int argc, JSValueConst *argv)
{
    (void)this_val;
    (void)argc;
    size_t len;
    const char *request = JS_ToCStringLen(c, &len, argv[0]);
    if (request == NULL) {
        return JS_EXCEPTION;
    }
    if (len > HOST_CALL_MAX_BYTES) {
        JS_FreeCString(c, request);
        return JS_NewInt32(c, NATIVE_TOO_LARGE);
    }
    int32_t id = next_call_id;
    next_call_id = next_call_id == INT32_MAX ? 1 : next_call_id + 1;
    int32_t queued = pf_import_host_call(id, (int32_t)(uintptr_t)request, (int32_t)len);
    JS_FreeCString(c, request);
    if (queued != HOST_CALL_QUEUED) {
        return JS_NewInt32(c, NATIVE_QUEUE_FULL);
    }
    outstanding++;
    return JS_NewInt32(c, id);
}

static JSValue native_log(JSContext *c, JSValueConst this_val, int argc, JSValueConst *argv)
{
    (void)this_val;
    (void)argc;
    int32_t level;
    if (JS_ToInt32(c, &level, argv[0]) < 0) {
        return JS_EXCEPTION;
    }
    size_t len;
    const char *line = JS_ToCStringLen(c, &len, argv[1]);
    if (line == NULL) {
        return JS_EXCEPTION;
    }
    pf_import_log(level, (int32_t)(uintptr_t)line, (int32_t)len);
    JS_FreeCString(c, line);
    return JS_UNDEFINED;
}

/* ---------- 引擎设置 ---------- */

static int on_interrupt(JSContext *c, void *opaque)
{
    (void)c;
    (void)opaque;
    if (!interrupted && pf_import_interrupt() != INTERRUPT_CONTINUE) {
        interrupted = true;
    }
    return interrupted;
}

/* 插件只有 main.js 一个文件，任何 import（静态或动态）都拒绝。 */
static JSModuleDef *refuse_import(JSContext *c, const char *module_name, void *opaque, JSValueConst attributes)
{
    (void)opaque;
    (void)attributes;
    JS_ThrowTypeError(c, "插件不可导入模块：%s", module_name);
    return NULL;
}

/* 从启动配置取非负整数字段。 */
static bool config_index(JSValueConst config, const char *name, uint64_t max, uint64_t *out)
{
    JSValue value = JS_GetPropertyStr(ctx, config, name);
    bool ok = JS_IsNumber(value) && JS_ToIndex(ctx, out, value) == 0 && *out <= max;
    JS_FreeValue(ctx, value);
    if (!ok && JS_HasException(ctx)) {
        free_exception();
    }
    return ok;
}

static bool take_function(JSValueConst object, const char *name, JSValue *out)
{
    JSValue value = JS_GetPropertyStr(ctx, object, name);
    if (!JS_IsFunction(ctx, value)) {
        JS_FreeValue(ctx, value);
        return false;
    }
    *out = value;
    return true;
}

static JSValue make_native(void)
{
    JSValue native = JS_NewObject(ctx);
    if (JS_IsException(native)) {
        return native;
    }
    JSValue host_call = JS_NewCFunction(ctx, native_host_call, "hostCall", 1);
    JSValue log = JS_NewCFunction(ctx, native_log, "log", 2);
    if (JS_IsException(host_call) || JS_IsException(log) ||
        JS_DefinePropertyValueStr(ctx, native, "hostCall", host_call, JS_PROP_C_W_E) < 0 ||
        JS_DefinePropertyValueStr(ctx, native, "log", log, JS_PROP_C_W_E) < 0) {
        JS_FreeValue(ctx, native);
        return JS_EXCEPTION;
    }
    return native;
}

/* ---------- 导出 ---------- */

PF_EXPORT("pf_alloc")
int32_t pf_alloc(int32_t len)
{
    if (len < 0) {
        return 0;
    }
    return (int32_t)(uintptr_t)malloc((size_t)len + 1);
}

PF_EXPORT("pf_free")
void pf_free(int32_t ptr)
{
    free((void *)(uintptr_t)(uint32_t)ptr);
}

PF_EXPORT("pf_output_ptr")
int32_t pf_output_ptr(void)
{
    return (int32_t)(uintptr_t)output;
}

PF_EXPORT("pf_output_len")
int32_t pf_output_len(void)
{
    return (int32_t)output_len;
}

/*
 * cfg：{"pluginId","apiLevel","capabilities":[...],"experimental":bool,"randomSeed":u32,"jsHeapLimit":bytes}。
 * 建 JSRuntime 与 JSContext、设堆上限与中断回调、求值 prelude（它建好 petalfall 并关掉 eval）。
 */
PF_EXPORT("pf_boot")
int32_t pf_boot(int32_t cfg_ptr, int32_t cfg_len)
{
    if (fatal_status >= 0) {
        return fatal_status;
    }
    if (phase != PHASE_FRESH || rt != NULL) {
        return protocol("运行时已启动");
    }
    rt = JS_NewRuntime2(&heap_functions, NULL);
    if (rt == NULL) {
        return become_fatal(STATUS_OUT_OF_MEMORY);
    }
    JS_SetMaxStackSize(rt, JS_STACK_LIMIT);
    JS_SetInterruptHandler(rt, on_interrupt, NULL);
    JS_SetModuleLoaderFunc2(rt, NULL, refuse_import, NULL, NULL);
    ctx = JS_NewContext(rt);
    if (ctx == NULL) {
        return become_fatal(STATUS_OUT_OF_MEMORY);
    }

    JSValue config;
    int32_t status = parse_host_json(cfg_ptr, cfg_len, "启动配置无法解析", &config);
    if (status >= 0) {
        return status;
    }
    uint64_t limit;
    uint64_t seed;
    if (!JS_IsObject(config) || !config_index(config, "jsHeapLimit", SIZE_MAX, &limit) || limit == 0 ||
        !config_index(config, "randomSeed", UINT32_MAX, &seed)) {
        JS_FreeValue(ctx, config);
        return protocol("启动配置无效：jsHeapLimit 或 randomSeed 缺失或不合规");
    }
    heap_limit = (size_t)limit;
    heap_cap = heap_limit;
    pf_stub_seed_random((uint32_t)seed);

    JSValue prelude = JS_Eval(ctx, prelude_source, sizeof(prelude_source) - 1, "prelude.js",
                              JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_STRICT);
    if (JS_IsException(prelude)) {
        JS_FreeValue(ctx, config);
        return pending_exception_as_protocol("prelude 无法求值");
    }
    JSValue native = make_native();
    if (JS_IsException(native)) {
        JS_FreeValue(ctx, prelude);
        JS_FreeValue(ctx, config);
        return pending_exception_as_protocol("无法建立本地函数");
    }
    JSValue args[2] = { config, native };
    JSValue internal = JS_Call(ctx, prelude, JS_UNDEFINED, 2, args);
    JS_FreeValue(ctx, prelude);
    JS_FreeValue(ctx, native);
    JS_FreeValue(ctx, config);
    if (JS_IsException(internal)) {
        return pending_exception_as_protocol("prelude 初始化失败");
    }
    bool complete = take_function(internal, "dispatch", &fn_dispatch) && take_function(internal, "load", &fn_load) &&
                    take_function(internal, "resolve", &fn_resolve);
    JS_FreeValue(ctx, internal);
    if (!complete) {
        return protocol("prelude 缺少内部入口");
    }

    phase = PHASE_BOOTED;
    return set_output("null", 4) ? STATUS_SETTLED_OK : become_fatal(STATUS_OUT_OF_MEMORY);
}

/* 把 main.js 作为 ES 模块求值，取导出的 activate 以 ctx 调用，等它落定。 */
PF_EXPORT("pf_load")
int32_t pf_load(int32_t src_ptr, int32_t src_len)
{
    if (fatal_status >= 0) {
        return fatal_status;
    }
    if (phase == PHASE_FRESH) {
        return protocol("运行时尚未启动");
    }
    if (top_active) {
        return protocol("pf_load 只能调用一次");
    }
    char *source = host_text(src_ptr, src_len);
    if (source == NULL) {
        return protocol("main.js 的缓冲区无效");
    }
    begin_top(true);
    JSValue module = JS_Eval(ctx, source, (size_t)src_len, "main.js", JS_EVAL_TYPE_MODULE | JS_EVAL_FLAG_COMPILE_ONLY);
    if (JS_IsException(module)) {
        return finish_top_with_exception();
    }
    JSModuleDef *def = JS_VALUE_GET_PTR(module);
    JSValue evaluation = JS_EvalFunction(ctx, module);
    if (JS_IsException(evaluation)) {
        return finish_top_with_exception();
    }
    JSValue namespace = JS_GetModuleNamespace(ctx, def);
    if (JS_IsException(namespace)) {
        JS_FreeValue(ctx, evaluation);
        return finish_top_with_exception();
    }
    JSValue args[2] = { evaluation, namespace };
    JSValue promise = JS_Call(ctx, fn_load, JS_UNDEFINED, 2, args);
    JS_FreeValue(ctx, evaluation);
    JS_FreeValue(ctx, namespace);
    if (JS_IsException(promise)) {
        return finish_top_with_exception();
    }
    top_promise = promise;
    return advance();
}

/* req：{"kind":"render"|"event"|"command","target","instanceId":string|null,"event":{"action","payload"}|null}。 */
PF_EXPORT("pf_dispatch")
int32_t pf_dispatch(int32_t req_ptr, int32_t req_len)
{
    if (fatal_status >= 0) {
        return fatal_status;
    }
    if (phase != PHASE_LOADED) {
        return protocol("插件尚未加载");
    }
    if (top_active && !top_settled) {
        return protocol("上一次调用尚未落定");
    }
    begin_top(false);
    JSValue request;
    int32_t status = parse_host_json(req_ptr, req_len, "调用请求无法解析", &request);
    if (status >= 0) {
        return finish_top(status);
    }
    /* prelude 在 dispatch 开头丢掉上一次调用遗留的宿主调用，计数一起归零。 */
    outstanding = 0;
    JSValue result = JS_Call(ctx, fn_dispatch, JS_UNDEFINED, 1, &request);
    JS_FreeValue(ctx, request);
    if (JS_IsException(result)) {
        return finish_top_with_exception();
    }
    if (JS_IsString(result)) {
        /* 没有开始执行：处理函数缺失或请求不合规，prelude 已拼好 PROTOCOL 的输出。 */
        bool stored = set_output_js_string(result);
        JS_FreeValue(ctx, result);
        return finish_top(stored ? STATUS_PROTOCOL : become_fatal(STATUS_OUT_OF_MEMORY));
    }
    top_promise = result;
    return advance();
}

/* 落定一次宿主调用：ok 为 RESOLVE_OK 时 json 是结果，为 RESOLVE_ERR 时是 HostError。 */
PF_EXPORT("pf_resolve")
int32_t pf_resolve(int32_t call_id, int32_t ok, int32_t json_ptr, int32_t json_len)
{
    if (fatal_status >= 0) {
        return fatal_status;
    }
    if (phase == PHASE_FRESH) {
        return protocol("运行时尚未启动");
    }
    if (ok != RESOLVE_OK && ok != RESOLVE_ERR) {
        return protocol("pf_resolve 的 ok 参数无效");
    }
    JSValue value;
    int32_t status = parse_host_json(json_ptr, json_len, "宿主调用的结果无法解析", &value);
    if (status >= 0) {
        return status;
    }
    JSValue args[3] = { JS_NewInt32(ctx, call_id), JS_NewBool(ctx, ok == RESOLVE_OK), value };
    JSValue known = JS_Call(ctx, fn_resolve, JS_UNDEFINED, 3, args);
    JS_FreeValue(ctx, value);
    if (JS_IsException(known)) {
        return pending_exception_as_protocol("prelude 落定宿主调用失败");
    }
    bool matched = JS_ToBool(ctx, known) == 1;
    JS_FreeValue(ctx, known);
    if (!matched) {
        return protocol("没有等待中的这个宿主调用编号");
    }
    if (outstanding > 0) {
        outstanding--;
    }
    return advance();
}
