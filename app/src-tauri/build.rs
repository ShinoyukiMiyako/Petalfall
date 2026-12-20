/// Windows 主线程的栈保留量（字节）。
///
/// Tauri 在主线程上分发前端发来的命令：异步命令的 future 先在主线程栈上构造，再搬几次交给 tokio。
/// 大的 future 有几十万字节，几份叠在一起，链接器默认给主线程保留的 1 MB 栈会被撑爆，整个进程以
/// STATUS_STACK_OVERFLOW 退出、不留日志。Tauri 2.13.1 起不再把各命令的包装内联进分发函数，分发函数的栈帧
/// 小了，future 仍在主线程栈上构造。保留只占地址空间，实际用到多少才提交多少，取 8 MB 与 Linux 主线程的
/// 默认值相同。
const MAIN_THREAD_STACK_RESERVE: u32 = 8 * 1024 * 1024;

fn main() {
    let target_os =
        std::env::var("CARGO_CFG_TARGET_OS").expect("cargo 给构建脚本设了 CARGO_CFG_TARGET_OS");
    let target_env =
        std::env::var("CARGO_CFG_TARGET_ENV").expect("cargo 给构建脚本设了 CARGO_CFG_TARGET_ENV");
    if target_os == "windows" && target_env == "msvc" {
        // 不限于 bin：测试程序也带上，lib.rs 的测试读自身的 PE 头核对它生效了。
        println!("cargo:rustc-link-arg=/STACK:{MAIN_THREAD_STACK_RESERVE}");
    }
    tauri_build::build()
}
