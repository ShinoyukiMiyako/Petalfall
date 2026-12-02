//! 安装包体积估算的下界：与 `size_probe` 做同样的外围工作（解析同一份清单、算出授权、在同样的 tokio
//! 运行时里经阻塞线程池校验界面），但不碰引擎与调用循环。两者压缩后的体积之差就是引擎与运行时本身。
//!
//! 用法：`size_floor <探针目录> <界面文件>`，界面文件是一份界面描述的 JSON，校验后打到标准输出。

use std::error::Error;
use std::path::{Path, PathBuf};

use petalfall_plugin::manifest::MANIFEST_FILE;
use petalfall_plugin::{
    Grants, HostPattern, Manifest, PermissionKind, ViewContext, limits, parse_manifest,
    validate_view,
};

/// 清单里 open_url 权限声明的主机；没声明这项权限时为空，界面里就不能有打开网址的按钮。
fn open_url_hosts(manifest: &Manifest) -> &[HostPattern] {
    manifest
        .permissions
        .iter()
        .find(|decl| decl.kind == PermissionKind::OpenUrl)
        .map(|decl| decl.hosts.as_slice())
        .unwrap_or_default()
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let (Some(probe_dir), Some(view_path), None) = (args.next(), args.next(), args.next()) else {
        return Err("用法：size_floor <探针目录> <界面文件>".into());
    };
    let manifest = parse_manifest(&std::fs::read(Path::new(&probe_dir).join(MANIFEST_FILE))?)?;
    let grants = Grants::all_declared(&manifest.permissions);
    let view_bytes = std::fs::read(PathBuf::from(view_path))?;

    let tokio = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let outcome = tokio.block_on(async move {
        let validation = tokio::task::spawn_blocking(move || {
            let ctx = ViewContext {
                open_url_hosts: open_url_hosts(&manifest),
            };
            validate_view(&view_bytes, &ctx)
        });
        tokio::time::timeout(limits::CALL_WALL_LIMIT, validation).await
    });
    // 三层依次是墙钟超时、阻塞任务崩溃与界面无效。
    let view = outcome???;
    // 授权要真正用上：没人读的值连同算它的代码会被编译器删掉，下界就偏小了。
    eprintln!("{grants:?}");
    println!("{}", view.to_json());
    Ok(())
}
