//! 隔离实例在启动前切换截图目录。目录联接属于本机布局，不能跟进旧联接搬动其他目录里的文件。

use std::fs;
use std::io;
use std::os::windows::fs::FileTypeExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use petalfall_instance::SCREENSHOTS_DIR;

use crate::error::CoreError;
use crate::move_copy::rename_no_replace;

pub(super) async fn prepare(game_dir: &Path, working_dir: &Path, enabled: bool) {
    let shared = game_dir.join(SCREENSHOTS_DIR);
    let local = working_dir.join(SCREENSHOTS_DIR);
    match tokio::task::spawn_blocking(move || switch(&local, &shared, enabled)).await {
        Ok(Ok(())) => {}
        Ok(Err(err)) => {
            tracing::warn!(path = %working_dir.display(), error = %err, "切换截图目录失败，继续启动")
        }
        Err(err) => {
            tracing::warn!(path = %working_dir.display(), error = %err, "切换截图目录的任务失败，继续启动")
        }
    }
}

fn switch(local: &Path, shared: &Path, enabled: bool) -> io::Result<()> {
    let kind = match fs::symlink_metadata(local) {
        Ok(meta) => Some(meta.file_type()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    let linked = kind.is_some_and(|kind| kind.is_symlink_dir());
    if !enabled && !linked {
        return Ok(());
    }
    if enabled {
        fs::create_dir_all(shared)?;
    }
    if !fs::symlink_metadata(shared)?.is_dir() {
        return Err(io::Error::other("共用截图目录必须是普通目录"));
    }
    if linked {
        let same = match fs::canonicalize(local) {
            Ok(target) => target == fs::canonicalize(shared)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(err),
        };
        if !enabled {
            // 只解除指向本游戏目录的联接，共用目录中已有的截图原地保留。
            if same {
                fs::remove_dir(local)?;
            }
            return Ok(());
        }
        if same {
            return Ok(());
        }
    } else if let Some(kind) = kind
        && (!kind.is_dir() || fs::canonicalize(local)? == fs::canonicalize(shared)?)
    {
        return Err(io::Error::other("实例截图路径不是独立的普通目录"));
    }

    // 先确认卷上能建联接，再搬截图；最后一步也不覆盖并发新建的同名目录。
    let staged = local.with_file_name(format!(".screenshots-{:016x}", fastrand::u64(..)));
    junction(&staged, shared)?;
    let result = (|| {
        if kind.is_some() {
            if !linked {
                for entry in fs::read_dir(local)? {
                    let entry = entry?;
                    if entry.file_type()?.is_symlink() {
                        return Err(io::Error::other("截图目录中含有链接，停止归并"));
                    }
                    move_unique(&entry.path(), &shared.join(entry.file_name()))?;
                }
            }
            fs::remove_dir(local)?;
        }
        rename_no_replace(&staged, local).map_err(io::Error::other)
    })();
    if result.is_err()
        && let Err(err) = fs::remove_dir(&staged)
    {
        tracing::warn!(path = %staged.display(), error = %err, "清理临时截图联接失败");
    }
    result
}

/// 两局可以同时往共用目录写，直接以不覆盖的改名结果决定是否换名。
fn move_unique(source: &Path, target: &Path) -> io::Result<()> {
    let mut candidate = target.to_owned();
    let mut suffix = 1;
    loop {
        match rename_no_replace(source, &candidate) {
            Ok(()) => return Ok(()),
            Err(CoreError::Base(petalfall_base::Error::Io { source, .. }))
                if source.kind() == io::ErrorKind::AlreadyExists =>
            {
                let mut name = target.file_stem().expect("来自目录项").to_owned();
                name.push(format!(" ({suffix})"));
                if let Some(ext) = target.extension() {
                    name.push(".");
                    name.push(ext);
                }
                candidate = target.with_file_name(name);
                suffix += 1;
            }
            Err(err) => return Err(io::Error::other(err)),
        }
    }
}

fn junction(link: &Path, target: &Path) -> io::Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("缺少 SystemRoot"))?;
    // 命令文本固定，路径只展开一遍，避免文件夹名里的 %变量%、& 与 ! 被当成命令解释。
    let output = Command::new(Path::new(&root).join("System32").join("cmd.exe"))
        .raw_arg(r#"/d /v:off /c mklink /J "%PF_SHOT_LINK%" "%PF_SHOT_TARGET%""#)
        .env("PF_SHOT_LINK", std::path::absolute(link)?)
        .env("PF_SHOT_TARGET", std::path::absolute(target)?)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "创建截图目录联接失败：{output:?}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenshots::is_shared_screenshots_link;

    #[test]
    fn merges_without_overwriting_and_can_stop_sharing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("游戏 & %TEMP% !");
        let shared = root.join(SCREENSHOTS_DIR);
        let local = root.join("实例").join(SCREENSHOTS_DIR);
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("shot.png"), b"first").unwrap();
        fs::write(shared.join("shot (1).png"), b"second").unwrap();
        fs::write(local.join("shot.png"), b"third").unwrap();
        switch(&local, &shared, true).unwrap();
        switch(&local, &shared, true).unwrap();
        assert!(
            fs::symlink_metadata(&local)
                .unwrap()
                .file_type()
                .is_symlink_dir()
        );
        // 复制与移动实例靠它认出启动前建的联接；换一个游戏目录就不是它的。
        let instance = local.parent().unwrap();
        assert!(is_shared_screenshots_link(&root, instance).unwrap());
        assert!(!is_shared_screenshots_link(tmp.path(), instance).unwrap());
        assert_eq!(fs::read(local.join("shot.png")).unwrap(), b"first");
        assert_eq!(fs::read(local.join("shot (1).png")).unwrap(), b"second");
        assert_eq!(fs::read(shared.join("shot (2).png")).unwrap(), b"third");
        fs::write(local.join("new.png"), b"new").unwrap();
        switch(&local, &shared, false).unwrap();
        assert!(!local.exists());
        assert_eq!(fs::read(shared.join("new.png")).unwrap(), b"new");
    }

    #[test]
    fn missing_and_empty_folders_link_without_following_a_previous_junction() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("local");
        let shared = tmp.path().join("shared");
        let other = tmp.path().join("other");
        switch(&local, &shared, false).unwrap();
        assert!(!shared.exists());
        switch(&local, &other, true).unwrap();
        fs::write(other.join("untouched.png"), b"other").unwrap();
        switch(&local, &shared, true).unwrap();
        assert!(!local.join("untouched.png").exists());
        assert_eq!(fs::read(other.join("untouched.png")).unwrap(), b"other");
        switch(&local, &shared, false).unwrap();
        fs::create_dir(&local).unwrap();
        switch(&local, &shared, true).unwrap();
        assert_eq!(
            fs::canonicalize(&local).unwrap(),
            fs::canonicalize(&shared).unwrap()
        );
    }

    #[tokio::test]
    async fn failure_preserves_the_instance_file_and_does_not_abort_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let instance = tmp.path().join("instance");
        fs::create_dir(&instance).unwrap();
        let file = instance.join(SCREENSHOTS_DIR);
        fs::write(&file, b"file").unwrap();
        prepare(tmp.path(), &instance, true).await;
        assert_eq!(fs::read(file).unwrap(), b"file");
    }
}
