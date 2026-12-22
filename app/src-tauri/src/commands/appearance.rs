//! 外观偏好：前端首帧渲染前读取，切换时写回配置。
//!
//! 出入参都是 `{ mode, accent, petals, panorama, cover_background, reduce_motion, performance_mode,
//! ui_scale, log_wrap }`（snake_case），取值见 petalfall-core 的 appearance 模块。

use petalfall_core::{Appearance, AppearancePatch, UiScale};
use serde::Deserialize;
use serde_json::Value;
use tauri::State;

use crate::commands::CommandError;
use crate::facade::Facade;
use crate::ui_scale;

/// 读取外观偏好。只读内存，首帧前调用也不会被任何长任务挡住。
#[tauri::command]
pub async fn get_appearance(facade: State<'_, Facade>) -> Result<Appearance, CommandError> {
    Ok(facade.read().await.appearance())
}

/// 合并一次外观修改、落盘，返回合并后的完整偏好。
///
/// `patch` 是只带要改的字段的对象；不是对象、带未知字段、字段给 `null` 或取值非法都报 `invalid_argument`，
/// 什么都不改。带 `ui_scale` 时先按窗口所在屏检查放不放得下，放不下同样报 `invalid_argument`、什么都不改；
/// 落盘之后再把缩放设到窗口上，这一步失败不改变返回结果。
#[tauri::command]
pub async fn set_appearance(
    patch: Value,
    facade: State<'_, Facade>,
    webview_window: tauri::WebviewWindow,
) -> Result<Appearance, CommandError> {
    let touches_scale = patch.get("ui_scale").is_some();
    let merged = set_appearance_with(&facade, patch, |scale| {
        ui_scale::check_fits(&webview_window, scale)
    })
    .await?;
    // 设到窗口上失败只会是窗口已销毁或事件循环已退出，那时档位已经落盘、下次启动照样生效。报错会让前端按保存失败
    // 回滚显示，与配置对不上，所以只记日志，照常返回合并后的偏好，与启动时设缩放失败的处理一致。
    if touches_scale {
        if let Err(err) = ui_scale::apply_latest(&facade, &webview_window).await {
            tracing::error!(code = err.code, message = %err.message, "界面缩放设到主窗口失败");
        }
    }
    Ok(merged)
}

/// `check_scale` 在补丁带 `ui_scale` 时、落盘之前调用，报错就原样返回、什么都不改。不在门面锁里调：
/// 检查要等 UI 线程回话。
pub(crate) async fn set_appearance_with(
    facade: &Facade,
    patch: Value,
    check_scale: impl FnOnce(UiScale) -> Result<(), CommandError>,
) -> Result<Appearance, CommandError> {
    // 自己反序列化而不交给 Tauri：非法取值也要走统一的 { code, message } 形状，前端才能按码处理。
    // 先挡住非对象：serde 的结构体也收数组形式，`["night", null, null, null, null, null]` 会被按字段顺序
    // 读成一次合法的写回。
    let Some(fields) = patch.as_object() else {
        return Err(CommandError::invalid_argument(format!(
            "外观设置不合法：patch 必须是对象，收到 {patch}"
        )));
    };
    let parsed = AppearancePatch::deserialize(&patch)
        .map_err(|err| CommandError::invalid_argument(format!("外观设置不合法：{err}")))?;
    // 补丁的 Option 字段把 null 读成「不动」：前端把要写的值算成 null 时，这次修改会被静默丢掉。键不出现才算不动。
    if let Some(key) = fields
        .iter()
        .find_map(|(key, value)| value.is_null().then_some(key))
    {
        return Err(CommandError::invalid_argument(format!(
            "外观设置不合法：{key} 不能为 null。不更改的字段请勿写出"
        )));
    }
    if let Some(scale) = parsed.ui_scale {
        check_scale(scale)?;
    }

    // 没存住时门面原样不动：否则之后读到的是一份重启即丢的外观，与前端回滚后的状态也对不上。
    facade
        .update(|petalfall| Ok::<_, CommandError>(petalfall.set_appearance(parsed)))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use petalfall_core::{AccentColor, AppearanceMode, ConfigStore, Petalfall, PetalfallConfig};
    use serde_json::json;
    use std::path::Path;

    use crate::commands::error::code;

    fn facade_at(config_path: &Path, data_dir: &Path) -> Facade {
        let petalfall = Petalfall::open(
            PetalfallConfig::default(),
            data_dir.to_path_buf(),
            config_path.to_path_buf(),
        )
        .unwrap();
        Facade::new(petalfall)
    }

    #[tokio::test]
    async fn defaults_then_patch_roundtrips_through_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let facade = facade_at(&config_path, dir.path());

        let initial = facade.read().await.appearance();
        assert_eq!(
            serde_json::to_value(initial).unwrap(),
            json!({
                "mode": "day",
                "accent": "sakura",
                "petals": true,
                "panorama": false,
                "cover_background": "texture",
                "reduce_motion": false,
                "performance_mode": false,
                "ui_scale": "100",
                "log_wrap": false
            })
        );

        let merged = set_appearance_with(
            &facade,
            json!({ "mode": "night", "accent": "moss" }),
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert_eq!(merged.mode, AppearanceMode::Night);
        assert_eq!(merged.accent, AccentColor::Moss);
        assert!(merged.petals, "未给出的字段保持原值");

        // 落盘内容与返回值一致；重新载入的配置读出同一份外观。
        let reloaded = ConfigStore::at(&config_path).load().await.unwrap();
        assert_eq!(reloaded.appearance, merged);
        assert_eq!(facade.read().await.appearance(), merged);
    }

    #[tokio::test]
    async fn invalid_patch_is_rejected_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let facade = facade_at(&config_path, dir.path());

        // 与模拟后端（app/src/ipc/appearance.test.ts）锁的是同一组非法输入。
        for (bad, mentions) in [
            (json!({ "accent": "pink" }), "pink"),
            (json!({ "mode": "Night" }), "Night"),
            (json!({ "reduceMotion": true }), "reduceMotion"),
            (json!({ "reduceMotion": null }), "reduceMotion"),
            (json!({ "petals": "yes" }), "boolean"),
            (json!({ "mode": null }), "mode"),
            (json!({ "accent": null }), "accent"),
            (json!({ "petals": null }), "petals"),
            (json!({ "panorama": null }), "panorama"),
            (json!({ "reduce_motion": null }), "reduce_motion"),
            (json!({ "cover_background": null }), "cover_background"),
            (json!({ "mode": "night", "petals": null }), "petals"),
            (json!({ "ui_scale": "175" }), "175"),
            (json!({ "ui_scale": 125 }), "125"),
            (json!({ "ui_scale": null }), "ui_scale"),
            (json!({ "performance_mode": null }), "performance_mode"),
            (json!({ "log_wrap": null }), "log_wrap"),
            (json!({ "log_wrap": "on" }), "boolean"),
            (json!({ "uiScale": "125" }), "uiScale"),
            (json!({ "performanceMode": true }), "performanceMode"),
            (json!(["night", null, null, null, null, null]), "必须是对象"),
            (json!(["night"]), "必须是对象"),
            (json!([true]), "必须是对象"),
            (json!(null), "必须是对象"),
            (json!("mode"), "必须是对象"),
            (json!(1), "必须是对象"),
        ] {
            let err = set_appearance_with(&facade, bad.clone(), |_| Ok(()))
                .await
                .unwrap_err();
            assert_eq!(err.code, code::INVALID_ARGUMENT, "{bad} 应被拒绝");
            assert!(
                err.message.starts_with("外观设置不合法：") && err.message.contains(mentions),
                "{bad}：{}",
                err.message
            );
        }
        assert_eq!(facade.read().await.appearance(), Appearance::default());
        assert!(!config_path.exists(), "被拒绝的修改不应落盘");
    }

    #[tokio::test]
    async fn failed_save_rolls_memory_back() {
        let dir = tempfile::tempdir().unwrap();
        // 让配置路径的「父目录」其实是个文件，原子写必然失败。
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let facade = facade_at(&blocker.join("config.json"), dir.path());

        let err = set_appearance_with(&facade, json!({ "panorama": true }), |_| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(err.code, code::IO);
        assert!(
            !facade.read().await.appearance().panorama,
            "没存住的修改不应留在内存里"
        );
    }

    /// 放得下的档位先过检查再落盘，检查拿到的就是补丁里的那档。
    #[tokio::test]
    async fn scale_that_fits_is_checked_then_saved() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let facade = facade_at(&config_path, dir.path());

        let mut checked = Vec::new();
        let merged = set_appearance_with(&facade, json!({ "ui_scale": "125" }), |scale| {
            checked.push(scale);
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(checked, [UiScale::P125]);
        assert_eq!(merged.ui_scale, UiScale::P125);
        let reloaded = ConfigStore::at(&config_path).load().await.unwrap();
        assert_eq!(reloaded.appearance.ui_scale, UiScale::P125);
    }

    /// 当前屏放不下：检查的错误原样返回，同一补丁里的其它字段也不生效，门面与配置文件都不变。
    #[tokio::test]
    async fn scale_that_does_not_fit_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let facade = facade_at(&config_path, dir.path());
        let before = set_appearance_with(&facade, json!({ "ui_scale": "110" }), |_| Ok(()))
            .await
            .unwrap();
        let file_before = std::fs::read(&config_path).unwrap();

        let err = set_appearance_with(
            &facade,
            json!({ "ui_scale": "150", "mode": "night" }),
            |scale| {
                assert_eq!(scale, UiScale::P150);
                Err(crate::ui_scale::too_large(scale))
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(
            err.message,
            "当前显示器的可用区域不足，无法按 150% 显示界面。请选择较小的缩放比例。"
        );
        assert_eq!(
            err.detail,
            Some(json!({ "field": "ui_scale", "reason": "scale_too_large", "percent": 150 }))
        );
        assert_eq!(facade.read().await.appearance(), before);
        assert_eq!(std::fs::read(&config_path).unwrap(), file_before);
    }

    /// 不带 ui_scale 的补丁不查屏：查屏要等 UI 线程，改明暗、花瓣时没必要。
    #[tokio::test]
    async fn patch_without_ui_scale_skips_the_check() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        let facade = facade_at(&config_path, dir.path());

        let merged = set_appearance_with(
            &facade,
            json!({ "performance_mode": true, "mode": "night" }),
            |scale| panic!("不带 ui_scale 的补丁不该检查缩放，收到 {scale:?}"),
        )
        .await
        .unwrap();
        assert!(merged.performance_mode);
        assert_eq!(merged.mode, AppearanceMode::Night);
        assert_eq!(merged.ui_scale, UiScale::P100);
    }
}
