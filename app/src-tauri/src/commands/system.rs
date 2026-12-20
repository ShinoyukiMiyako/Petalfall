//! 系统：内存建议、首次启动、使用须知的确认、启动提示与连通性探测。

use std::num::NonZeroU32;

use petalfall_base::fs::DataDirResolution;
use petalfall_core::data_format::GuardMode;
use petalfall_core::folders::{ensure_game_dir, probe_dir, validate_game_dir, FirstRunBaseline};
use petalfall_core::{
    ConfigRecovery, MemoryAdvice, MemoryLimit, NeedFactor, UsageNoticeAcceptance,
};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::commands::config::{parse_named_directory, NamedDirectoryDto};
use crate::commands::CommandError;
use crate::facade::Facade;

/// 内存卡要的事实：物理内存总量、此刻空闲，以及自动分配给多少、为什么是这个数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryAdviceDto {
    pub total_mb: u32,
    pub available_mb: u32,
    /// 按哪个实例估算；没有选中实例时为 null，按原版。
    pub version_id: Option<String>,
    /// 实例需要多少（MB），已向上对齐到 512。
    pub need_mb: u32,
    /// 本机上限与它的来由（physical / java_32bit）。
    pub limit: MemoryLimit,
    /// 自动分配此刻会给多少（MB）：需求与上限取小。
    pub recommended_mb: u32,
    /// 需求的组成项，按展示顺序。
    pub factors: Vec<NeedFactor>,
}

impl From<MemoryAdvice> for MemoryAdviceDto {
    fn from(advice: MemoryAdvice) -> Self {
        Self {
            total_mb: advice.total_mb,
            available_mb: advice.available_mb,
            version_id: advice.version_id,
            need_mb: advice.estimate.need_mb,
            limit: advice.estimate.limit,
            recommended_mb: advice.estimate.recommended_mb,
            factors: advice.estimate.factors,
        }
    }
}

/// 内存建议。给出 `versionId` 按该实例估算；不给按主页当前选中的实例，没有选中按原版。
/// 要扫版本目录与 mods 目录，在快照上进行。
#[tauri::command]
pub async fn memory_advice(
    version_id: Option<String>,
    facade: State<'_, Facade>,
) -> Result<MemoryAdviceDto, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.memory_advice(version_id.as_deref()).await?.into())
}

/// 首次启动向导是否还没走过第一步。
#[tauri::command]
pub async fn is_first_run(facade: State<'_, Facade>) -> Result<bool, CommandError> {
    Ok(facade.read().await.is_first_run())
}

/// 本次运行里首次启动向导第一步之前的目录记录（managed state）。第一次提交时取一次，之后的提交都从它出发。
#[derive(Default)]
pub struct FirstRunBaselineSlot(tokio::sync::Mutex<Option<FirstRunBaseline>>);

/// 首次启动第一步提交：校验并创建游戏目录、设为当前、收下勾选的其它启动器文件夹、标记向导完成，
/// 一次落盘。之后中途关掉窗口，下次打开也不再进向导。
///
/// 用户回到第一步改了再离开时会再提交一次：这一次替换上一次的选择，而不是叠加（见 [`FirstRunBaseline`]）。
#[tauri::command]
pub async fn complete_first_run(
    app: AppHandle,
    game_dir: String,
    extra_directories: Vec<NamedDirectoryDto>,
    facade: State<'_, Facade>,
    baseline: State<'_, FirstRunBaselineSlot>,
) -> Result<(), CommandError> {
    let outcome = complete_first_run_with(&facade, &baseline, &game_dir, extra_directories).await;
    crate::textures::refresh_on_success(&app, &outcome).await;
    outcome
}

pub(crate) async fn complete_first_run_with(
    facade: &Facade,
    baseline: &FirstRunBaselineSlot,
    game_dir: &str,
    extra_directories: Vec<NamedDirectoryDto>,
) -> Result<(), CommandError> {
    let game_dir = validate_game_dir(game_dir)?;
    let extras = extra_directories
        .into_iter()
        .map(parse_named_directory)
        .collect::<Result<Vec<_>, _>>()?;
    // 整个提交持有基线锁：两次提交不交错，基线也只在第一次提交建目录之前取一次。
    let mut slot = baseline.0.lock().await;
    let mut base = match slot.as_ref() {
        Some(base) => base.clone(),
        None => {
            let petalfall = facade.snapshot().await;
            let current_exists = probe_dir(petalfall.game_dir()).await;
            let base = petalfall.first_run_baseline(current_exists);
            *slot = Some(base.clone());
            base
        }
    };
    // 建目录在拿写锁之前：盘慢或挂起时不连累其它命令。
    ensure_game_dir(&game_dir).await?;
    // 选的目录可能被更新的落樱用过，或记号读不懂：核对不过就不收下它，配置与首次启动状态都不动，用户换一个
    // 文件夹再提交。关卡要读写记号，在写锁之外的快照上做。
    facade
        .snapshot()
        .await
        .guard_game_dir_at(&game_dir, GuardMode::Use)
        .await?;
    facade
        .update(|petalfall| {
            petalfall.complete_first_run(&mut base, game_dir, extras);
            Ok::<_, CommandError>(())
        })
        .await?;
    // 落盘成功、门面换进了这次的改动，基线才跟着记下这一次的结果。
    *slot = Some(base);
    Ok(())
}

// ---- 使用须知 ----

/// 本机确认过的使用须知。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct UsageNoticeAcceptanceDto {
    /// 确认的是第几版：须知文首「版本：N」的 N，从 1 起。
    pub version: u32,
    /// 确认的时刻，Unix 毫秒。
    pub accepted_at: u64,
}

impl From<UsageNoticeAcceptance> for UsageNoticeAcceptanceDto {
    fn from(acceptance: UsageNoticeAcceptance) -> Self {
        Self {
            version: acceptance.version.get(),
            accepted_at: acceptance.accepted_at,
        }
    }
}

/// 本机确认过的使用须知；没确认过（含旧配置没有这一项）为 null。须知的版本号只在前端产物里，
/// 要不要再展示由前端拿它来比。
#[tauri::command]
pub async fn usage_notice_acceptance(
    facade: State<'_, Facade>,
) -> Result<Option<UsageNoticeAcceptanceDto>, CommandError> {
    Ok(facade
        .read()
        .await
        .usage_notice_acceptance()
        .map(UsageNoticeAcceptanceDto::from))
}

/// 用户点了同意：记下第 `version` 版与此刻的时间并落盘。`version` 是 0 时报 invalid_argument，什么都不记。
#[tauri::command]
pub async fn accept_usage_notice(
    version: u32,
    facade: State<'_, Facade>,
) -> Result<(), CommandError> {
    accept_usage_notice_with(&facade, version).await
}

pub(crate) async fn accept_usage_notice_with(
    facade: &Facade,
    version: u32,
) -> Result<(), CommandError> {
    let version = NonZeroU32::new(version)
        .ok_or_else(|| CommandError::invalid_argument("使用须知的版本号从 1 起，收到 0"))?;
    facade
        .update(|petalfall| {
            petalfall.accept_usage_notice(version);
            Ok::<_, CommandError>(())
        })
        .await
}

// ---- 启动提示 ----

/// 启动时发生、要让用户知道的事。前端启动后查询一次，按 `kind` 展示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StartupNoticeDto {
    /// 可执行文件所在目录这次写不进去，但里面有 config.json：数据就在这里，所以没有换到系统目录，
    /// 账户和实例都在原处，只是这次的改动可能存不下来。
    DataDirUnwritable {
        /// 系统给的原因，不含路径。
        reason: String,
    },
    /// config.json 读不出来：坏文件已改名留存，本次按默认配置启动（首次启动向导会重新出现）。
    ConfigReset {
        /// 坏文件改名后的绝对路径，原样保留着用户的内容。
        preserved_path: String,
        /// 解析失败的原因（通常含行列）。
        error: String,
    },
    /// config.json 里有几项设置的取值这个版本不认识（多半是更新的版本写的）：只这几项按默认值启动，
    /// 其余设置照常读入；文件原样不动，用户改了任一设置后才按新值写回。
    ConfigFieldsReset {
        /// 按固定顺序（同核心的枚举字段登记表），至少一项。
        fields: Vec<ConfigFieldResetDto>,
    },
    /// credentials.bin 解不开（数据目录搬到了另一台机器或另一个 Windows 用户下）或解出来不是账户库：
    /// 原文件已改名留存，按空凭据库继续，微软与外置登录账户要重新登录；离线账户不受影响。
    CredentialsReset {
        /// 原文件改名后的绝对路径，内容原样：回到原来的机器与 Windows 用户下改回 credentials.bin 即可找回。
        preserved_path: String,
        /// 读不出来的原因，含原因链。
        error: String,
    },
}

/// 一项退回默认的设置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigFieldResetDto {
    /// 字段在 config.json 里的位置，嵌套用点号连接：download_source、version_list_source、
    /// isolation_policy、appearance.mode、appearance.accent、appearance.cover_background、
    /// appearance.ui_scale、after_launch、language。
    pub field: &'static str,
    /// 文件里写的原值。
    pub value: String,
}

/// 本次启动的提示（managed state）。头一次查询之后不再变化，查询多少次都返回同一份。
pub struct StartupNotices {
    /// 数据目录的处置，定位时就已知道。
    data_dir: Option<StartupNoticeDto>,
    /// 配置文件的处置，门面构造时就已知道。
    config: Vec<StartupNoticeDto>,
    /// 凭据库的处置要开库才知道，头一次查询时取。哪条命令先碰上坏凭据库都只处置一次、经过记在核心里，
    /// 所以晚于账户列表查询也拿得到。
    credentials: tokio::sync::OnceCell<Vec<StartupNoticeDto>>,
}

impl StartupNotices {
    pub fn from_recovery(recovery: Option<ConfigRecovery>) -> Self {
        let config = recovery
            .into_iter()
            .map(|recovery| match recovery {
                ConfigRecovery::Reset { preserved, error } => StartupNoticeDto::ConfigReset {
                    preserved_path: preserved.display().to_string(),
                    error,
                },
                ConfigRecovery::FieldsReset(resets) => StartupNoticeDto::ConfigFieldsReset {
                    fields: resets
                        .into_iter()
                        .map(|reset| ConfigFieldResetDto {
                            field: reset.field,
                            value: reset.value,
                        })
                        .collect(),
                },
            })
            .collect();
        Self {
            data_dir: None,
            config,
            credentials: tokio::sync::OnceCell::new(),
        }
    }

    /// 收下数据目录定位的结果：便携目录写不进去时记一条提示。
    pub fn with_data_dir(mut self, resolved: &DataDirResolution) -> Self {
        self.data_dir = resolved
            .write_failure
            .clone()
            .map(|reason| StartupNoticeDto::DataDirUnwritable { reason });
        self
    }

    /// 数据目录的提示最先：后面的问题多半与它同因。接着是配置的，最后是凭据库的。
    /// 开库本身失败（读文件失败）照实报错，下一次查询再试。
    pub(crate) async fn resolve(
        &self,
        facade: &Facade,
    ) -> Result<Vec<StartupNoticeDto>, CommandError> {
        let credentials = self
            .credentials
            .get_or_try_init(|| async {
                let recoveries = facade.snapshot().await.credential_recoveries().await?;
                Ok::<_, CommandError>(
                    recoveries
                        .into_iter()
                        .map(|recovery| StartupNoticeDto::CredentialsReset {
                            preserved_path: recovery.preserved.display().to_string(),
                            error: recovery.error,
                        })
                        .collect(),
                )
            })
            .await?;
        Ok(self
            .data_dir
            .iter()
            .chain(&self.config)
            .chain(credentials)
            .cloned()
            .collect())
    }
}

/// 本次启动的提示；没有时为空列表。
#[tauri::command]
pub async fn startup_notices(
    notices: State<'_, StartupNotices>,
    facade: State<'_, Facade>,
) -> Result<Vec<StartupNoticeDto>, CommandError> {
    notices.resolve(&facade).await
}

// ---- 连通性 ----

/// 下载用的源此刻连不连得上。前端在联网请求以连接类错误失败后、以及离线期间定时调用。
/// 要联网，在快照上进行，不占门面锁。
#[tauri::command]
pub async fn probe_network(facade: State<'_, Facade>) -> Result<bool, CommandError> {
    let petalfall = facade.snapshot().await;
    Ok(petalfall.probe_network().await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::error::code;
    use petalfall_core::{ConfigFieldReset, ConfigStore, Petalfall, PetalfallConfig};

    #[test]
    fn config_recovery_becomes_a_config_reset_notice() {
        assert!(StartupNotices::from_recovery(None).config.is_empty());
        let notices = StartupNotices::from_recovery(Some(ConfigRecovery::Reset {
            preserved: std::path::PathBuf::from(r"C:\Data\config.json.broken-20261031-143025"),
            error: "invalid type: string \"eight\", expected usize at line 1 column 57".into(),
        }));
        assert_eq!(
            serde_json::to_value(&notices.config).unwrap(),
            serde_json::json!([{
                "kind": "config_reset",
                "preserved_path": r"C:\Data\config.json.broken-20261031-143025",
                "error": "invalid type: string \"eight\", expected usize at line 1 column 57"
            }])
        );
    }

    /// 字段级退回是一条提示，逐项带字段位置与原值（含空串），顺序原样保留。
    #[test]
    fn field_resets_become_one_config_fields_reset_notice() {
        let notices = StartupNotices::from_recovery(Some(ConfigRecovery::FieldsReset(vec![
            ConfigFieldReset {
                field: "appearance.mode",
                value: "dusk".into(),
            },
            ConfigFieldReset {
                field: "after_launch",
                value: String::new(),
            },
            ConfigFieldReset {
                field: "language",
                value: "fr-FR".into(),
            },
        ])));
        assert_eq!(
            serde_json::to_value(&notices.config).unwrap(),
            serde_json::json!([{
                "kind": "config_fields_reset",
                "fields": [
                    { "field": "appearance.mode", "value": "dusk" },
                    { "field": "after_launch", "value": "" },
                    { "field": "language", "value": "fr-FR" }
                ]
            }])
        );
    }

    /// 从盘上的文件一路到提示：降级后读到新版本的语言，提示报出原值，文件不动。
    #[tokio::test]
    async fn unknown_enum_value_on_disk_reaches_startup_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let original = br#"{"language": "fr-FR", "first_run_completed": true}"#;
        std::fs::write(&path, original).unwrap();
        let (config, recovery) = ConfigStore::at(&path).load_or_preserve().await.unwrap();
        assert!(config.first_run_completed);
        let notices = StartupNotices::from_recovery(recovery);
        assert_eq!(
            serde_json::to_value(&notices.config).unwrap(),
            serde_json::json!([{
                "kind": "config_fields_reset",
                "fields": [{ "field": "language", "value": "fr-FR" }]
            }])
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    fn facade_in(dir: &std::path::Path) -> Facade {
        Facade::new(
            Petalfall::open(
                PetalfallConfig::default(),
                dir.to_path_buf(),
                dir.join("config.json"),
            )
            .unwrap(),
        )
    }

    /// 凭据库解不开：提示带着留存的完整路径与原因，排在配置的提示之后；查询多少次都是同一份，
    /// 坏文件只被挪一次、内容原样。账户列表先碰上坏文件也一样报得出来。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreadable_credentials_reach_startup_notice_with_the_preserved_path() {
        for accounts_listed_first in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let garbage = b"ciphertext from another Windows user".to_vec();
            std::fs::write(dir.path().join("credentials.bin"), &garbage).unwrap();
            let facade = facade_in(dir.path());
            if accounts_listed_first {
                let snapshot = facade.snapshot().await;
                let accounts = tokio::task::spawn_blocking(move || snapshot.accounts())
                    .await
                    .unwrap()
                    .unwrap();
                assert!(accounts.is_empty());
            }
            let notices = StartupNotices::from_recovery(Some(ConfigRecovery::Reset {
                preserved: dir.path().join("config.json.broken-20261031-143025"),
                error: "expected value at line 1 column 1".into(),
            }));

            let first = notices.resolve(&facade).await.unwrap();
            let preserved: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| {
                    p.file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .starts_with("credentials.bin.broken-")
                })
                .collect();
            assert_eq!(preserved.len(), 1, "{preserved:?}");
            assert_eq!(std::fs::read(&preserved[0]).unwrap(), garbage);
            assert!(!dir.path().join("credentials.bin").exists());

            let json = serde_json::to_value(&first).unwrap();
            assert_eq!(json.as_array().unwrap().len(), 2, "{json}");
            assert_eq!(json[0]["kind"], "config_reset");
            assert_eq!(json[1]["kind"], "credentials_reset");
            assert_eq!(
                json[1]["preserved_path"],
                preserved[0].display().to_string()
            );
            let error = json[1]["error"].as_str().unwrap();
            assert!(error.starts_with("Windows DPAPI 解密失败"), "{error}");

            assert_eq!(notices.resolve(&facade).await.unwrap(), first);
        }
    }

    fn resolution(write_failure: Option<&str>) -> DataDirResolution {
        DataDirResolution {
            path: std::path::PathBuf::from(r"E:\Petalfall"),
            portable: true,
            fallback_reason: None,
            write_failure: write_failure.map(str::to_owned),
            elapsed: std::time::Duration::ZERO,
        }
    }

    /// 便携目录写不进去：提示带着原因排在最前面，配置的提示照常跟在后面，查询多少次都是同一份。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unwritable_data_dir_becomes_the_first_startup_notice() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let reason = "拒绝访问。 (os error 5)";
        let notices = StartupNotices::from_recovery(Some(ConfigRecovery::Reset {
            preserved: std::path::PathBuf::from(r"E:\Petalfall\config.json.broken-20261031-143025"),
            error: "expected value at line 1 column 1".into(),
        }))
        .with_data_dir(&resolution(Some(reason)));

        let first = notices.resolve(&facade).await.unwrap();

        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::json!([
                { "kind": "data_dir_unwritable", "reason": reason },
                {
                    "kind": "config_reset",
                    "preserved_path": r"E:\Petalfall\config.json.broken-20261031-143025",
                    "error": "expected value at line 1 column 1"
                }
            ])
        );
        assert_eq!(notices.resolve(&facade).await.unwrap(), first);
    }

    /// 回落到系统目录或写得通的便携目录：数据目录没有要说的。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn usable_data_dir_adds_no_startup_notice() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let fallen_back = DataDirResolution {
            portable: false,
            fallback_reason: Some(r"C:\Program Files\Petalfall 不可写：拒绝访问。".into()),
            ..resolution(None)
        };
        for resolved in [resolution(None), fallen_back] {
            let notices = StartupNotices::from_recovery(None).with_data_dir(&resolved);
            assert_eq!(notices.resolve(&facade).await.unwrap(), Vec::new());
        }
    }

    /// 凭据库好好的：只有配置的提示。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn readable_credentials_add_no_startup_notice() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        assert!(StartupNotices::from_recovery(None)
            .resolve(&facade)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn complete_first_run_creates_dir_and_persists_once() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        assert!(facade.read().await.is_first_run());
        let game_dir = dir.path().join("Games").join(".minecraft");

        complete_first_run_with(
            &facade,
            &FirstRunBaselineSlot::default(),
            &game_dir.display().to_string(),
            vec![NamedDirectoryDto {
                name: "HMCL".into(),
                path: "D:\\HMCL\\.minecraft".into(),
            }],
        )
        .await
        .unwrap();

        assert!(game_dir.is_dir());
        assert!(!facade.read().await.is_first_run());
        let saved = ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert!(saved.first_run_completed);
        assert_eq!(saved.game_directory.as_deref(), Some(game_dir.as_path()));
        assert_eq!(saved.extra_game_directories.len(), 1);
        assert_eq!(saved.extra_game_directories[0].name, "HMCL");
    }

    /// 回到第一步改了目录、取消了勾选再离开：第二次提交替换第一次，目录列表只有这一次的当前目录与勾选项。
    /// 第一次提交建出来的默认目录不被记成「其他游戏目录」，取消勾选的文件夹也不留着。
    #[tokio::test]
    async fn recommitting_first_run_replaces_the_previous_choice() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let slot = FirstRunBaselineSlot::default();
        let default_dir = facade.read().await.game_dir().to_path_buf();
        assert!(!default_dir.exists());
        let official_path = r"C:\Users\p\AppData\Roaming\.minecraft";
        let hmcl = NamedDirectoryDto {
            name: "HMCL".into(),
            path: r"D:\HMCL\.minecraft".into(),
        };
        let official = NamedDirectoryDto {
            name: "官方启动器".into(),
            path: official_path.into(),
        };

        complete_first_run_with(
            &facade,
            &slot,
            &default_dir.display().to_string(),
            vec![hmcl, official.clone()],
        )
        .await
        .unwrap();
        assert!(default_dir.is_dir(), "第一次提交建出了默认目录");

        let petal = dir.path().join("Petal");
        complete_first_run_with(&facade, &slot, &petal.display().to_string(), vec![official])
            .await
            .unwrap();

        let listed: Vec<(String, std::path::PathBuf, bool)> = facade
            .snapshot()
            .await
            .game_directories()
            .await
            .into_iter()
            .map(|e| (e.name, e.path, e.is_current))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("Petal".to_owned(), petal.clone(), true),
                (
                    "官方启动器".to_owned(),
                    std::path::PathBuf::from(official_path),
                    false
                ),
            ]
        );
        let saved = ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert_eq!(saved.game_directory.as_deref(), Some(petal.as_path()));
        assert_eq!(saved.extra_game_directories.len(), 1);
        assert!(saved.first_run_completed);
    }

    /// 两次提交之间由向导之外记进来的目录（启动收尾补完中断移动时记下的目标）不被第二次提交抹掉，
    /// 第一次提交的勾选照样撤掉。
    #[tokio::test]
    async fn recommitting_first_run_keeps_a_directory_recorded_between_commits() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let slot = FirstRunBaselineSlot::default();
        let first = dir.path().join("A");
        complete_first_run_with(
            &facade,
            &slot,
            &first.display().to_string(),
            vec![NamedDirectoryDto {
                name: "HMCL".into(),
                path: r"D:\HMCL\.minecraft".into(),
            }],
        )
        .await
        .unwrap();

        let moved_to = std::path::PathBuf::from(r"F:\Moved\.minecraft");
        facade
            .update(|petalfall| {
                petalfall.add_game_directory("移动目标", &moved_to);
                Ok::<_, CommandError>(())
            })
            .await
            .unwrap();
        let second = dir.path().join("B");
        complete_first_run_with(&facade, &slot, &second.display().to_string(), Vec::new())
            .await
            .unwrap();

        let saved = ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap();
        assert_eq!(saved.game_directory.as_deref(), Some(second.as_path()));
        let extras: Vec<(&str, &std::path::Path)> = saved
            .extra_game_directories
            .iter()
            .map(|d| (d.name.as_str(), d.path.as_path()))
            .collect();
        assert_eq!(extras, [("移动目标", moved_to.as_path())]);
    }

    /// 校验不过时什么都不写：不建目录、不改配置、仍是首次启动。
    #[tokio::test]
    async fn invalid_first_run_input_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let slot = FirstRunBaselineSlot::default();
        let good = dir.path().join("ok");

        let err = complete_first_run_with(&facade, &slot, "", Vec::new())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::INVALID_GAME_DIRECTORY);
        assert_eq!(err.detail.unwrap()["problem"], "empty");

        let err = complete_first_run_with(
            &facade,
            &slot,
            &good.display().to_string(),
            vec![NamedDirectoryDto {
                name: "".into(),
                path: "D:\\x".into(),
            }],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert!(!good.exists(), "校验失败不应建目录");
        assert!(facade.read().await.is_first_run());
        assert!(!dir.path().join("config.json").exists());
    }

    /// 选的目录被更新的落樱用过、或记号读不懂：不收下它，不写配置、仍是首次启动、当前目录照旧，记号也不动；
    /// detail 的 path 是选的游戏目录。之后换一个记号等于这一版的文件夹再提交，照常完成。
    #[tokio::test]
    async fn first_run_refuses_a_game_dir_whose_data_format_it_cannot_use() {
        use petalfall_core::data_format::DATA_FORMAT;

        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let slot = FirstRunBaselineSlot::default();
        let config_path = dir.path().join("config.json");
        let default_dir = facade.read().await.game_dir().to_path_buf();
        let write_stamp = |game_dir: &std::path::Path, contents: &str| {
            let stamp = game_dir.join(".petalfall").join("data-format.json");
            std::fs::create_dir_all(stamp.parent().unwrap()).unwrap();
            std::fs::write(&stamp, contents).unwrap();
            stamp
        };

        let newer = dir.path().join("Newer").join(".minecraft");
        let newer_stamp = write_stamp(
            &newer,
            &format!(
                r#"{{"data_format":{},"written_by":"1.0.0-beta.5"}}"#,
                DATA_FORMAT + 1
            ),
        );
        let broken = dir.path().join("Broken").join(".minecraft");
        let broken_stamp = write_stamp(&broken, "[2]");

        for (target, stamp, expected_code, detail) in [
            (
                &newer,
                &newer_stamp,
                code::GAME_DIR_DATA_TOO_NEW,
                serde_json::json!({
                    "path": newer.display().to_string(),
                    "found": DATA_FORMAT + 1,
                    "supported": DATA_FORMAT,
                    "written_by": "1.0.0-beta.5",
                    "written_by_channel": "beta",
                }),
            ),
            (
                &broken,
                &broken_stamp,
                code::DATA_FORMAT_UNREADABLE,
                serde_json::json!({
                    "path": broken.display().to_string(),
                    "reason": { "kind": "not_object", "found": "array" },
                }),
            ),
        ] {
            let stamp_before = std::fs::read(stamp).unwrap();

            let err = complete_first_run_with(
                &facade,
                &slot,
                &target.display().to_string(),
                vec![NamedDirectoryDto {
                    name: "HMCL".into(),
                    path: r"D:\HMCL\.minecraft".into(),
                }],
            )
            .await
            .unwrap_err();

            assert_eq!(err.code, expected_code, "{}", target.display());
            assert_eq!(err.detail, Some(detail), "{}", target.display());
            assert!(facade.read().await.is_first_run());
            assert_eq!(facade.read().await.game_dir(), default_dir.as_path());
            assert!(!config_path.exists());
            assert_eq!(std::fs::read(stamp).unwrap(), stamp_before);
        }

        let chosen = dir.path().join("Chosen").join(".minecraft");
        let chosen_contents = format!(r#"{{"data_format":{DATA_FORMAT}}}"#);
        let chosen_stamp = write_stamp(&chosen, &chosen_contents);
        complete_first_run_with(&facade, &slot, &chosen.display().to_string(), Vec::new())
            .await
            .unwrap();
        assert!(!facade.read().await.is_first_run());
        let saved = ConfigStore::at(&config_path).load().await.unwrap();
        assert!(saved.first_run_completed);
        assert_eq!(saved.game_directory.as_deref(), Some(chosen.as_path()));
        assert!(saved.extra_game_directories.is_empty());
        assert_eq!(
            std::fs::read_to_string(chosen_stamp).unwrap(),
            chosen_contents
        );
    }

    #[tokio::test]
    async fn unknown_instance_in_memory_advice_is_version_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = facade_in(dir.path()).snapshot().await;
        let err: CommandError = petalfall
            .memory_advice(Some("ghost"))
            .await
            .unwrap_err()
            .into();
        assert_eq!(err.code, code::VERSION_NOT_INSTALLED);

        let advice: MemoryAdviceDto = petalfall.memory_advice(None).await.unwrap().into();
        let json = serde_json::to_value(advice).unwrap();
        assert_eq!(json["version_id"], serde_json::Value::Null);
        assert_eq!(json["need_mb"], 2560);
        assert_eq!(
            json["factors"],
            serde_json::json!([{"kind": "base", "loader": "vanilla", "mb": 2560}])
        );
        assert_eq!(json["limit"]["reason"], "physical");
        let limit = json["limit"]["mb"].as_u64().unwrap();
        assert_eq!(limit, json["total_mb"].as_u64().unwrap() / 512 * 512);
        assert_eq!(json["recommended_mb"].as_u64().unwrap(), limit.min(2560));
    }

    fn now_millis() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    /// 同意之后版本与时刻都落了盘，读回来的就是这一份；再同意更新的一版时整条换掉。
    #[tokio::test]
    async fn accepting_usage_notice_persists_version_and_time() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        assert_eq!(facade.read().await.usage_notice_acceptance(), None);
        let first = 1 + fastrand::u32(..500);

        let before = now_millis();
        accept_usage_notice_with(&facade, first).await.unwrap();
        let after = now_millis();

        let saved = ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap()
            .usage_notice
            .expect("同意之后 config.json 里应有记录");
        assert_eq!(saved.version.get(), first);
        assert!(
            (before..=after).contains(&saved.accepted_at),
            "确认时刻 {} 不在命令前后 {before}..={after} 之间",
            saved.accepted_at
        );
        let read = facade
            .read()
            .await
            .usage_notice_acceptance()
            .map(UsageNoticeAcceptanceDto::from);
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            serde_json::json!({ "version": first, "accepted_at": saved.accepted_at })
        );

        accept_usage_notice_with(&facade, first + 1).await.unwrap();
        let replaced = ConfigStore::at(dir.path().join("config.json"))
            .load()
            .await
            .unwrap()
            .usage_notice
            .unwrap();
        assert_eq!(replaced.version.get(), first + 1);
        assert!(replaced.accepted_at >= saved.accepted_at);
    }

    /// 版本号 0 不是任何一版须知：拒绝，内存与盘上都不记。
    #[tokio::test]
    async fn zero_usage_notice_version_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let err = accept_usage_notice_with(&facade, 0).await.unwrap_err();
        assert_eq!(err.code, code::INVALID_ARGUMENT);
        assert_eq!(facade.read().await.usage_notice_acceptance(), None);
        assert!(!dir.path().join("config.json").exists());
    }
}
