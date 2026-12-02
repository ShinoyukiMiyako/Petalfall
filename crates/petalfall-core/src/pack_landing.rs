//! 整合包的文件在实例目录里不许落的位置。导入与就地更新共用这一份判定。

use petalfall_install::GameLayout;
use petalfall_modpack::SafeRelativePath;

/// 一个落点撞上了哪一类受保护的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectedLanding {
    /// 启动器自己的文件：与实例同名的版本 JSON、主 jar、natives 目录。导入与就地更新都整包拒收。
    /// `.petalfall/` 已由 SafeRelativePath 的词法校验挡下，到不了这里。
    LauncherOwned,
    /// 玩家的数据：`saves/`、`screenshots/`、`logs/`、`crash-reports/`。就地更新不写；导入新建的实例里
    /// 还没有玩家的数据，地图类整合包自带存档，导入照旧放行。
    PlayerData,
}

/// `path` 落在实例 `instance` 的目录里撞上哪一类受保护的位置，不撞为 `None`。只看第一段，按 [`fold_case`] 比。
/// `instance` 由调用方每次取当前的实例名。
pub fn protected_landing(
    layout: &GameLayout,
    instance: &str,
    path: &SafeRelativePath,
) -> Option<ProtectedLanding> {
    let _ = (layout, instance, path);
    Some(ProtectedLanding::LauncherOwned)
}

/// 文件名的比较键：逐个字符先转大写再转小写。不用整串的 `to_lowercase`：它会把词尾的「Σ」写成「ς」，
/// 包里写成「σ」的同一个文件就比不上了。
pub fn fold_case(name: &str) -> String {
    let _ = name;
    String::new()
}
