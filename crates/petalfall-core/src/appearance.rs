//! 外观偏好：明暗（日樱 / 夜樱 / 跟随系统）、强调色、花瓣、樱花林全景背景、实例卡面的默认背景、
//! 减少动画、性能模式、界面缩放与启动日志的自动换行。
//!
//! 偏好跟随本机而非账户，写在全局配置 `appearance` 段里随数据目录走：重装 WebView2、清浏览器
//! 存储都不会丢。前端在首帧渲染前读它，把明暗与强调色写到根元素上，窗口显示时就是最终外观。
//!
//! 枚举一律 snake_case；未知取值反序列化失败而不是回落默认——前端传了拼错的值，应当在第一时间
//! 暴露出来，而不是悄悄变回日樱。config.json 里的未知取值由配置载入按字段退回默认，并经启动提示
//! 告诉用户（见 `config` 模块）。

use serde::{Deserialize, Serialize};

/// 明暗模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceMode {
    /// 日樱（浅色）。
    #[default]
    Day,
    /// 夜樱（深色）。
    Night,
    /// 跟随系统的浅色 / 深色：前端按系统此刻的明暗画日樱或夜樱，系统切换时跟着换。
    /// 不认识它的旧版本按字段退回默认的日樱，原值随整份配置写回（见 `config` 模块）。
    System,
}

/// 强调色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    /// 樱粉。
    #[default]
    Sakura,
    /// 紫水晶。
    Amethyst,
    /// 青苔。
    Moss,
}

/// 实例卡面的默认背景：实例自己设为「跟随」时用它。
///
/// 默认平铺方块材质；本机没有原版材质可读时，界面照样回落成渐变花瓣。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverStyle {
    /// 色相渐变加像素花瓣。
    Art,
    /// 封面方块的材质平铺。
    #[default]
    Texture,
}

/// 界面缩放：WebView 的页面缩放比例。窗口的最小客户区按同一倍率放大（见外壳的 ui_scale 模块）。
/// 序列化名是百分比的数字串，config.json 里也是这个写法；不认识的取值按字段退回默认（见 config 模块）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiScale {
    #[default]
    #[serde(rename = "100")]
    P100,
    #[serde(rename = "110")]
    P110,
    #[serde(rename = "125")]
    P125,
    #[serde(rename = "150")]
    P150,
}

impl UiScale {
    /// 全部档位，由小到大。
    pub const ALL: [UiScale; 4] = [UiScale::P100, UiScale::P110, UiScale::P125, UiScale::P150];

    /// 缩放倍率，100% 为 1.0。
    pub fn factor(self) -> f64 {
        match self {
            UiScale::P100 => 1.0,
            UiScale::P110 => 1.1,
            UiScale::P125 => 1.25,
            UiScale::P150 => 1.5,
        }
    }

    /// 百分数，给报错文案用。
    pub fn percent(self) -> u32 {
        match self {
            UiScale::P100 => 100,
            UiScale::P110 => 110,
            UiScale::P125 => 125,
            UiScale::P150 => 150,
        }
    }
}

/// 完整的外观偏好。配置里缺的字段取默认值，便于以后增项时旧配置照常载入。
///
/// 新字段只追加在末尾：段写成数组形式时，前面几项的位置不能变。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// 明暗模式。
    pub mode: AppearanceMode,
    /// 强调色。
    pub accent: AccentColor,
    /// 是否飘落花瓣。
    pub petals: bool,
    /// 是否显示樱花林全景背景（读本机原版材质，默认关）。
    pub panorama: bool,
    /// 是否减少动画（与系统的减少动态效果设置取或）。
    pub reduce_motion: bool,
    /// 实例卡面的默认背景。
    pub cover_background: CoverStyle,
    /// 性能模式：减少动画，并关闭卡片与浮层的阴影和半透明。与 reduce_motion 各自独立保存。
    pub performance_mode: bool,
    /// 界面缩放。
    pub ui_scale: UiScale,
    /// 启动日志是否自动换行。在日志控制台的头部开关，对所有实例生效。
    pub log_wrap: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            mode: AppearanceMode::Day,
            accent: AccentColor::Sakura,
            petals: true,
            panorama: false,
            reduce_motion: false,
            cover_background: CoverStyle::Texture,
            performance_mode: false,
            ui_scale: UiScale::P100,
            log_wrap: false,
        }
    }
}

/// 一次外观修改：只带要改的字段，`None` 表示不动。
///
/// 拒绝未知字段：前端把 `reduceMotion` 写成驼峰或拼错键名时应当报错，而不是被当成「什么都没改」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppearancePatch {
    pub mode: Option<AppearanceMode>,
    pub accent: Option<AccentColor>,
    pub petals: Option<bool>,
    pub panorama: Option<bool>,
    pub reduce_motion: Option<bool>,
    pub cover_background: Option<CoverStyle>,
    pub performance_mode: Option<bool>,
    pub ui_scale: Option<UiScale>,
    pub log_wrap: Option<bool>,
}

impl Appearance {
    /// 把修改合进当前偏好，未给出的字段保持原值。
    pub fn apply(&mut self, patch: AppearancePatch) {
        if let Some(mode) = patch.mode {
            self.mode = mode;
        }
        if let Some(accent) = patch.accent {
            self.accent = accent;
        }
        if let Some(petals) = patch.petals {
            self.petals = petals;
        }
        if let Some(panorama) = patch.panorama {
            self.panorama = panorama;
        }
        if let Some(cover_background) = patch.cover_background {
            self.cover_background = cover_background;
        }
        if let Some(reduce_motion) = patch.reduce_motion {
            self.reduce_motion = reduce_motion;
        }
        if let Some(performance_mode) = patch.performance_mode {
            self.performance_mode = performance_mode;
        }
        if let Some(ui_scale) = patch.ui_scale {
            self.ui_scale = ui_scale;
        }
        if let Some(log_wrap) = patch.log_wrap {
            self.log_wrap = log_wrap;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_day_sakura_with_petals_only() {
        let a = Appearance::default();
        assert_eq!(a.mode, AppearanceMode::Day);
        assert_eq!(a.accent, AccentColor::Sakura);
        assert!(a.petals);
        assert!(!a.panorama);
        assert_eq!(a.cover_background, CoverStyle::Texture);
        assert!(!a.reduce_motion);
        assert!(!a.performance_mode);
        assert_eq!(a.ui_scale, UiScale::P100);
        assert!(!a.log_wrap);
    }

    #[test]
    fn serializes_with_snake_case_fields_and_values() {
        let a = Appearance {
            mode: AppearanceMode::Night,
            accent: AccentColor::Amethyst,
            petals: false,
            panorama: true,
            reduce_motion: true,
            cover_background: CoverStyle::Art,
            performance_mode: true,
            ui_scale: UiScale::P125,
            log_wrap: true,
        };
        let json = serde_json::to_value(a).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "mode": "night",
                "accent": "amethyst",
                "petals": false,
                "panorama": true,
                "cover_background": "art",
                "reduce_motion": true,
                "performance_mode": true,
                "ui_scale": "125",
                "log_wrap": true
            })
        );
        let back: Appearance = serde_json::from_value(json).unwrap();
        assert_eq!(back, a);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let a: Appearance = serde_json::from_str(r#"{"accent":"moss"}"#).unwrap();
        assert_eq!(a.accent, AccentColor::Moss);
        assert_eq!(a.mode, AppearanceMode::Day);
        assert!(a.petals);
    }

    #[test]
    fn unknown_enum_values_fail_to_deserialize() {
        for bad in [
            r#"{"accent":"pink"}"#,
            r#"{"accent":"Sakura"}"#,
            r#"{"mode":"dark"}"#,
            r#"{"mode":""}"#,
            r#"{"cover_background":"tiles"}"#,
            r#"{"ui_scale":"175"}"#,
            r#"{"ui_scale":125}"#,
            r#"{"ui_scale":"P125"}"#,
        ] {
            assert!(
                serde_json::from_str::<Appearance>(bad).is_err(),
                "{bad} 应当反序列化失败"
            );
            assert!(
                serde_json::from_str::<AppearancePatch>(bad).is_err(),
                "补丁 {bad} 应当反序列化失败"
            );
        }
    }

    #[test]
    fn patch_rejects_unknown_fields() {
        for bad in [
            r#"{"reduceMotion":true}"#,
            r#"{"uiScale":"125"}"#,
            r#"{"performanceMode":true}"#,
        ] {
            let err = serde_json::from_str::<AppearancePatch>(bad);
            assert!(err.is_err(), "驼峰键名 {bad} 不应被静默忽略");
        }
    }

    #[test]
    fn apply_changes_only_given_fields() {
        let mut a = Appearance::default();
        let patch: AppearancePatch =
            serde_json::from_str(r#"{"mode":"night","reduce_motion":true}"#).unwrap();
        a.apply(patch);
        assert_eq!(a.mode, AppearanceMode::Night);
        assert!(a.reduce_motion);
        // 未给出的字段保持原值。
        assert_eq!(a.accent, AccentColor::Sakura);
        assert!(a.petals);
        assert!(!a.panorama);

        // 空补丁什么都不改。
        let before = a;
        a.apply(AppearancePatch::default());
        assert_eq!(a, before);

        a.apply(AppearancePatch {
            cover_background: Some(CoverStyle::Art),
            ..AppearancePatch::default()
        });
        assert_eq!(a.cover_background, CoverStyle::Art);
        assert_eq!(a.mode, AppearanceMode::Night);

        // 布尔字段能改回 false（区分「不改」与「改成 false」）。
        a.apply(AppearancePatch {
            petals: Some(false),
            ..AppearancePatch::default()
        });
        assert!(!a.petals);

        // 性能模式与界面缩放各自合并，不碰减少动画。
        let patch: AppearancePatch =
            serde_json::from_str(r#"{"ui_scale":"150","performance_mode":true}"#).unwrap();
        a.apply(patch);
        assert_eq!(a.ui_scale, UiScale::P150);
        assert!(a.performance_mode);
        assert!(a.reduce_motion);
        assert_eq!(a.mode, AppearanceMode::Night);
        assert_eq!(a.cover_background, CoverStyle::Art);
        a.apply(AppearancePatch {
            performance_mode: Some(false),
            ..AppearancePatch::default()
        });
        assert!(!a.performance_mode);
        assert_eq!(a.ui_scale, UiScale::P150);

        // 日志换行单独开关，不带动别的字段。
        let before = a;
        a.apply(serde_json::from_str(r#"{"log_wrap":true}"#).unwrap());
        assert_eq!(
            a,
            Appearance {
                log_wrap: true,
                ..before
            }
        );
        a.apply(AppearancePatch {
            log_wrap: Some(false),
            ..AppearancePatch::default()
        });
        assert_eq!(a, before);
    }

    /// 跟随系统写成 snake_case 的 `system`，读回不变；补丁里也认它，合进去只改明暗。
    #[test]
    fn system_mode_roundtrips_and_patches() {
        let a = Appearance {
            mode: AppearanceMode::System,
            ..Appearance::default()
        };
        let json = serde_json::to_value(a).unwrap();
        assert_eq!(json["mode"], "system");
        assert_eq!(serde_json::from_value::<Appearance>(json).unwrap(), a);

        let mut b = Appearance::default();
        b.apply(serde_json::from_str(r#"{"mode":"system"}"#).unwrap());
        assert_eq!(
            b,
            Appearance {
                mode: AppearanceMode::System,
                ..Appearance::default()
            }
        );
        assert!(serde_json::from_str::<Appearance>(r#"{"mode":"System"}"#).is_err());
    }
}
