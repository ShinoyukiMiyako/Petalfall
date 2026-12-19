/*
 * wasi-libc 底层调用的本地实现。
 *
 * wasi-libc 经 __imported_wasi_snapshot_preview1_* 这组带导入属性的未定义符号调用 WASI。这里给出同名的
 * 本地定义，链接器就用它们满足这些符号，模块里不再出现 wasi_snapshot_preview1 的导入，宿主只需提供
 * petalfall 的 4 个导入。插件运行时没有文件、环境变量与命令行参数：时钟转到宿主的 now_ms，随机数由
 * 启动配置里的种子派生，文件描述符一概不可用，退出即陷入。
 *
 * 函数签名必须与 wasi-libc 里的声明在 WASM 层面一致（指针都是 i32），不一致时 wasm-ld 报签名不匹配，
 * 构建脚本把链接警告当错误处理。没被引用的定义会被 --gc-sections 去掉。
 */

#include <stdint.h>
#include <wasi/api.h>

__attribute__((import_module("petalfall"), import_name("now_ms")))
extern double pf_import_now_ms(void);

static inline void *wasm_ptr(int32_t address)
{
    return (void *)(uintptr_t)(uint32_t)address;
}

/* 宿主墙钟（毫秒）换成纳秒。各种时钟都取它：沙箱里没有进程与线程的 CPU 时间可言。 */
static uint64_t now_ns(void)
{
    double ms = pf_import_now_ms();
    if (!(ms > 0)) {
        return 0;
    }
    return (uint64_t)(ms * 1000000.0);
}

int32_t __imported_wasi_snapshot_preview1_clock_time_get(int32_t clock_id, int64_t precision,
                                                         int32_t time_ptr)
{
    (void)clock_id;
    (void)precision;
    *(uint64_t *)wasm_ptr(time_ptr) = now_ns();
    return __WASI_ERRNO_SUCCESS;
}

int32_t __imported_wasi_snapshot_preview1_clock_res_get(int32_t clock_id, int32_t resolution_ptr)
{
    (void)clock_id;
    /* now_ms 给的是毫秒，再细的精度不存在。 */
    *(uint64_t *)wasm_ptr(resolution_ptr) = 1000000;
    return __WASI_ERRNO_SUCCESS;
}

/*
 * splitmix64：种子由 pf_stub_seed_random 在启动时设定。random_get 只为满足 libc，引擎的
 * Math.random 不经过这里。
 */
static uint64_t random_state;

void pf_stub_seed_random(uint32_t seed)
{
    random_state = seed;
}

static uint64_t next_random(void)
{
    uint64_t z = (random_state += 0x9e3779b97f4a7c15ull);
    z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ull;
    z = (z ^ (z >> 27)) * 0x94d049bb133111ebull;
    return z ^ (z >> 31);
}

int32_t __imported_wasi_snapshot_preview1_random_get(int32_t buf, int32_t buf_len)
{
    uint8_t *out = wasm_ptr(buf);
    uint32_t remaining = (uint32_t)buf_len;
    while (remaining > 0) {
        uint64_t word = next_random();
        for (int i = 0; i < 8 && remaining > 0; i++, remaining--) {
            *out++ = (uint8_t)word;
            word >>= 8;
        }
    }
    return __WASI_ERRNO_SUCCESS;
}

int32_t __imported_wasi_snapshot_preview1_environ_sizes_get(int32_t count_ptr, int32_t buf_size_ptr)
{
    *(uint32_t *)wasm_ptr(count_ptr) = 0;
    *(uint32_t *)wasm_ptr(buf_size_ptr) = 0;
    return __WASI_ERRNO_SUCCESS;
}

int32_t __imported_wasi_snapshot_preview1_environ_get(int32_t environ, int32_t environ_buf)
{
    (void)environ;
    (void)environ_buf;
    return __WASI_ERRNO_SUCCESS;
}

int32_t __imported_wasi_snapshot_preview1_args_sizes_get(int32_t count_ptr, int32_t buf_size_ptr)
{
    *(uint32_t *)wasm_ptr(count_ptr) = 0;
    *(uint32_t *)wasm_ptr(buf_size_ptr) = 0;
    return __WASI_ERRNO_SUCCESS;
}

int32_t __imported_wasi_snapshot_preview1_args_get(int32_t argv, int32_t argv_buf)
{
    (void)argv;
    (void)argv_buf;
    return __WASI_ERRNO_SUCCESS;
}

/* 写出一律丢弃。不报成功：libc 里依赖输出的路径（printf 之类）应当看到失败，而不是以为写进了文件。 */
int32_t __imported_wasi_snapshot_preview1_fd_write(int32_t fd, int32_t iovs, int32_t iovs_len,
                                                   int32_t nwritten_ptr)
{
    (void)fd;
    (void)iovs;
    (void)iovs_len;
    *(uint32_t *)wasm_ptr(nwritten_ptr) = 0;
    return __WASI_ERRNO_NOSYS;
}

/* 下面这些按「没有这个文件描述符」回答。预打开目录的枚举以 EBADF 结束，返回别的错误会让 libc 直接退出。 */
int32_t __imported_wasi_snapshot_preview1_fd_close(int32_t fd)
{
    (void)fd;
    return __WASI_ERRNO_BADF;
}

int32_t __imported_wasi_snapshot_preview1_fd_seek(int32_t fd, int64_t offset, int32_t whence,
                                                  int32_t newoffset_ptr)
{
    (void)fd;
    (void)offset;
    (void)whence;
    (void)newoffset_ptr;
    return __WASI_ERRNO_BADF;
}

int32_t __imported_wasi_snapshot_preview1_fd_fdstat_get(int32_t fd, int32_t stat_ptr)
{
    (void)fd;
    (void)stat_ptr;
    return __WASI_ERRNO_BADF;
}

int32_t __imported_wasi_snapshot_preview1_fd_prestat_get(int32_t fd, int32_t prestat_ptr)
{
    (void)fd;
    (void)prestat_ptr;
    return __WASI_ERRNO_BADF;
}

int32_t __imported_wasi_snapshot_preview1_fd_prestat_dir_name(int32_t fd, int32_t path, int32_t path_len)
{
    (void)fd;
    (void)path;
    (void)path_len;
    return __WASI_ERRNO_BADF;
}

int32_t __imported_wasi_snapshot_preview1_sched_yield(void)
{
    return __WASI_ERRNO_SUCCESS;
}

int32_t __imported_wasi_snapshot_preview1_poll_oneoff(int32_t in, int32_t out, int32_t nsubscriptions,
                                                      int32_t nevents_ptr)
{
    (void)in;
    (void)out;
    (void)nsubscriptions;
    (void)nevents_ptr;
    return __WASI_ERRNO_NOSYS;
}

/* 沙箱里没有进程可退出：libc 走到 exit 说明运行时已无法继续，陷入后由宿主作废实例。 */
_Noreturn void __imported_wasi_snapshot_preview1_proc_exit(int32_t code)
{
    (void)code;
    __builtin_trap();
}
