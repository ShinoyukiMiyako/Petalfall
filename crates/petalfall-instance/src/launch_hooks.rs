//! 实例的启动前命令、退出后命令与传给游戏进程的环境变量。
//!
//! 落在 `versions/<id>/.petalfall/launch-hooks.json`，与 `settings.json` 分开存：命令会在玩家的电脑上执行，
//! 只能由玩家本人在实例设置里填。整合包的覆盖文件写不进元数据目录，从其他启动器导入只搬游戏文件，导出整合包
//! 跳过整个元数据目录，复制实例时也不带这一份（见 core 的 `excluded_from_clone`）；它只随实例改名、移动。
//! 缺文件表示什么都没设；文件存在但损坏则冒泡为错误，不静默当作没设，免得玩家以为命令照常在跑。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::PETALFALL_META_DIR;
use crate::error::{Error, Result};
use crate::settings::SettingsViolation;

pub const LAUNCH_HOOKS_FILE: &str = "launch-hooks.json";

/// 落樱自己要给游戏设置的变量，玩家设了会盖掉：PATH 里要放 Java 与本地库的目录，少了它旧版游戏没有声音。
/// 另外三个是 JVM 启动时会读的参数变量：写在这里的 `-Xmx`、`-javaagent` 落樱看不到，内存提醒与崩溃诊断会说错，
/// 也是诱导玩家粘贴的常见写法，参数要写就写在 JVM 参数里。Windows 的变量名不分大小写，比较时也不分。
pub const RESERVED_ENV_NAMES: [&str; 4] = [
    "PATH",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
];

/// 一个传给游戏进程的环境变量。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

/// 值常是令牌、代理地址这类不该进日志的东西：调试输出只写名字。
impl std::fmt::Debug for EnvVar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnvVar")
            .field("name", &self.name)
            .field(
                "value",
                &format_args!("<{} 字节，已隐藏>", self.value.len()),
            )
            .finish()
    }
}

/// 一个实例的启动前后命令与环境变量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchHooks {
    /// 启动前执行的命令；`None` 为不执行。
    pub pre_launch: Option<String>,
    /// 是否等启动前命令执行完再继续启动。等的时候它以非 0 退出就中止这次启动；不等时它在后台运行、不挡启动，
    /// 输出与结局在游戏拉起之后记进会话日志。
    pub wait_pre_launch: bool,
    /// 游戏退出后执行的命令；`None` 为不执行。
    pub post_exit: Option<String>,
    /// 传给游戏进程的环境变量，按玩家填写的顺序。
    pub env: Vec<EnvVar>,
}

impl Default for LaunchHooks {
    /// 默认等启动前命令执行完：常见的用法（启动前同步整合包）要等它把文件写完才能开游戏。
    fn default() -> Self {
        Self {
            pre_launch: None,
            wait_pre_launch: true,
            post_exit: None,
            env: Vec::new(),
        }
    }
}

/// 环境变量名的写法：字母或下划线开头，其后是字母、数字与下划线。
pub fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 是不是落樱不让玩家设的变量（见 [`RESERVED_ENV_NAMES`]）。
pub fn is_reserved_env_name(name: &str) -> bool {
    RESERVED_ENV_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(name))
}

/// 命令与变量值都是单行文本：多出的行 cmd 不会执行，换行与 NUL 也进不了环境块。
fn single_line(text: &str) -> bool {
    !text.contains(['\r', '\n', '\0'])
}

impl LaunchHooks {
    /// 校验整份内容，写入前调用：非法值报错，不偷偷改掉。
    pub fn validate(&self) -> std::result::Result<(), SettingsViolation> {
        let violation =
            |field: &'static str, reason: String| Err(SettingsViolation { field, reason });
        for (field, command) in [
            ("pre_launch", &self.pre_launch),
            ("post_exit", &self.post_exit),
        ] {
            let Some(command) = command else { continue };
            if command.trim().is_empty() {
                return violation(field, "没有命令时应为 null，而不是空字符串".into());
            }
            if !single_line(command) {
                return violation(field, "命令只能有一行".into());
            }
        }
        for (index, var) in self.env.iter().enumerate() {
            let line = index + 1;
            if !is_valid_env_name(&var.name) {
                return violation(
                    "env",
                    format!(
                        "第 {line} 个变量名 {:?} 无效：只能由字母、数字与下划线组成，且不能以数字开头",
                        var.name
                    ),
                );
            }
            if is_reserved_env_name(&var.name) {
                return violation(
                    "env",
                    format!("第 {line} 个变量 {} 由落樱管理，不能自行设置", var.name),
                );
            }
            if self.env[..index]
                .iter()
                .any(|earlier| earlier.name.eq_ignore_ascii_case(&var.name))
            {
                return violation(
                    "env",
                    format!("第 {line} 个变量 {} 与前面的变量重名", var.name),
                );
            }
            if !single_line(&var.value) {
                return violation(
                    "env",
                    format!("第 {line} 个变量 {} 的值只能有一行", var.name),
                );
            }
        }
        Ok(())
    }

    /// 什么都没设，与缺文件时读到的一样。只关掉「等执行完」、还没填命令也算设过：删了文件它会变回默认的「等」。
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// 启动前后命令文件的读写句柄。
#[derive(Debug, Clone)]
pub struct LaunchHooksStore {
    path: PathBuf,
}

impl LaunchHooksStore {
    /// 默认路径：`version_dir/.petalfall/launch-hooks.json`。
    pub fn for_version_dir(version_dir: &Path) -> Self {
        Self {
            path: version_dir.join(PETALFALL_META_DIR).join(LAUNCH_HOOKS_FILE),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 读取；文件缺失返回默认值（什么都没设），存在但损坏则冒泡。
    pub async fn load(&self) -> Result<LaunchHooks> {
        let bytes = match tokio::fs::read(&self.path).await {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LaunchHooks::default());
            }
            Err(source) => {
                return Err(Error::Io {
                    path: self.path.clone(),
                    source,
                });
            }
        };
        serde_json::from_slice(&bytes).map_err(|source| Error::Json {
            context: "启动前后命令",
            path: self.path.clone(),
            source,
        })
    }

    /// 原子写入。什么都没设时删掉文件，不留一份空壳。
    pub async fn save(&self, hooks: &LaunchHooks) -> Result<()> {
        if hooks.is_empty() {
            return match tokio::fs::remove_file(&self.path).await {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(source) => Err(Error::Io {
                    path: self.path.clone(),
                    source,
                }),
            };
        }
        let bytes = serde_json::to_vec_pretty(hooks).map_err(|source| Error::Json {
            context: "启动前后命令",
            path: self.path.clone(),
            source,
        })?;
        petalfall_base::fs::atomic_write(&self.path, &bytes).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, value: &str) -> EnvVar {
        EnvVar {
            name: name.into(),
            value: value.into(),
        }
    }

    fn with_env(env: Vec<EnvVar>) -> LaunchHooks {
        LaunchHooks {
            env,
            ..LaunchHooks::default()
        }
    }

    #[test]
    fn default_waits_for_the_pre_launch_command_and_sets_nothing() {
        let hooks = LaunchHooks::default();
        assert!(hooks.wait_pre_launch);
        assert!(hooks.is_empty());
        assert_eq!(hooks.validate(), Ok(()));
    }

    #[test]
    fn debug_output_hides_values() {
        let shown = format!("{:?}", var("API_TOKEN", "secret-value"));
        assert!(shown.contains("API_TOKEN"), "{shown}");
        assert!(!shown.contains("secret-value"), "{shown}");
    }

    #[test]
    fn env_names_follow_the_identifier_rule() {
        for name in ["A", "_X", "MY_VAR_2", "lower_case"] {
            assert!(is_valid_env_name(name), "{name}");
        }
        for name in ["", "2X", "A-B", "A B", "A=B", "变量", "A.B"] {
            assert!(!is_valid_env_name(name), "{name}");
        }
    }

    #[test]
    fn validate_rejects_each_bad_entry_with_its_field() {
        let cases = [
            (
                LaunchHooks {
                    pre_launch: Some("  ".into()),
                    ..LaunchHooks::default()
                },
                "pre_launch",
                "空字符串",
            ),
            (
                LaunchHooks {
                    post_exit: Some("echo a\necho b".into()),
                    ..LaunchHooks::default()
                },
                "post_exit",
                "一行",
            ),
            (with_env(vec![var("1ST", "x")]), "env", "第 1 个变量名"),
            (with_env(vec![var("Path", "C:\\bin")]), "env", "由落樱管理"),
            (
                with_env(vec![var("java_tool_options", "-javaagent:x.jar")]),
                "env",
                "由落樱管理",
            ),
            (
                with_env(vec![var("A", "1"), var("B", "2"), var("a", "3")]),
                "env",
                "第 3 个变量 a 与前面的变量重名",
            ),
            (with_env(vec![var("A", "x\0y")]), "env", "值只能有一行"),
        ];
        for (hooks, field, reason) in cases {
            let err = hooks.validate().unwrap_err();
            assert_eq!(err.field, field, "{hooks:?}");
            assert!(err.reason.contains(reason), "{}", err.reason);
        }
    }

    #[test]
    fn validate_accepts_commands_and_variables() {
        let hooks = LaunchHooks {
            pre_launch: Some("\"$INST_JAVA\" -jar packwiz-installer-bootstrap.jar".into()),
            wait_pre_launch: false,
            post_exit: Some("robocopy saves D:\\backup /E".into()),
            env: vec![var("MESA_GL_VERSION_OVERRIDE", "4.5"), var("EMPTY", "")],
        };
        assert_eq!(hooks.validate(), Ok(()));
    }

    #[tokio::test]
    async fn missing_file_loads_default_and_round_trip_keeps_values() {
        let tmp = tempfile::tempdir().unwrap();
        let store = LaunchHooksStore::for_version_dir(tmp.path());
        assert_eq!(
            store.path(),
            tmp.path().join(PETALFALL_META_DIR).join(LAUNCH_HOOKS_FILE)
        );
        assert_eq!(store.load().await.unwrap(), LaunchHooks::default());

        let hooks = LaunchHooks {
            pre_launch: Some("sync.bat".into()),
            wait_pre_launch: false,
            post_exit: None,
            env: vec![var("A", "1")],
        };
        store.save(&hooks).await.unwrap();
        assert_eq!(store.load().await.unwrap(), hooks);

        // 全部清空时不留空文件
        store.save(&LaunchHooks::default()).await.unwrap();
        assert!(!store.path().exists());
        assert_eq!(store.load().await.unwrap(), LaunchHooks::default());

        // 只关掉「等执行完」也要留下来，不然读回来又是「等」
        let no_wait = LaunchHooks {
            wait_pre_launch: false,
            ..LaunchHooks::default()
        };
        store.save(&no_wait).await.unwrap();
        assert_eq!(store.load().await.unwrap(), no_wait);
    }

    #[tokio::test]
    async fn missing_fields_take_defaults_and_corrupt_file_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let store = LaunchHooksStore::for_version_dir(tmp.path());
        tokio::fs::create_dir_all(store.path().parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(store.path(), br#"{"post_exit":"backup.bat"}"#)
            .await
            .unwrap();
        let loaded = store.load().await.unwrap();
        assert_eq!(loaded.post_exit.as_deref(), Some("backup.bat"));
        assert!(loaded.wait_pre_launch);

        tokio::fs::write(store.path(), b"{ broken").await.unwrap();
        let err = store.load().await.unwrap_err();
        assert!(
            matches!(
                err,
                Error::Json {
                    context: "启动前后命令",
                    ..
                }
            ),
            "{err:?}"
        );
    }
}
