//! 版本安装编排：原版补全 + 可选 Mod 加载器（Fabric / Quilt / Forge / NeoForge）。
//!
//! 门面先取下原版版本 JSON，再让原版文件与加载器的下载同时跑、合用一份文件名额，都下完才落加载器的版本
//! JSON：一路失败时另一路随即停下，加载器不会挂在没装上的原版上出现。Fabric / Quilt 的 meta 服务直接合成版本
//! JSON，无需本地安装器；Forge / NeoForge 要下官方 installer 并在下完之后排队执行它的处理器，处理器要用 Java，
//! 运行时按原版版本 JSON 要求的主版本与 installer 同时备妥。

use std::path::{Path, PathBuf};

use petalfall_download::{CancellationToken, join_or_stop};
use petalfall_install::error::JavaExecutable;
use petalfall_install::fabric::LoaderDownloads;
use petalfall_install::forge::{FallbackJava, FallbackJavaError, ForgeTurn};
use petalfall_install::{
    ForgeDownloads, ForgeInstaller, InstallContext, LoaderInstaller, LoaderSummary,
    VanillaInstaller, VanillaSummary, download_forge, forge_installer_url, neoforge_installer_url,
};
use petalfall_java::JavaInstallation;
use petalfall_version::LoaderKind;

use crate::download_stage::{DownloadStage, StageHold};
use crate::error::{CoreError, Result};
use crate::event::{CoreEvent, EventSink, InstallPhase, emit};
use crate::facade::{Petalfall, make_context};
use crate::java::JavaEnv;

/// Forge / NeoForge 处理器产物校验不过时换用的 Java 主版本；游戏要求的 Java 低于它时才换，本机没有可用的备用
/// Java 时下载的也是它。
///
/// 依据是实测：Forge 1.13.2（25.0.223）的 jarsplitter 1.1.0 在 Mojang 运行时自带的 Windows 版 1.8.0_51 上拆出的
/// slim、extra 两个 jar 与安装器声明的 sha1 都对不上（同样的输入，与时区无关），换 Java 16、17、21 就完全一致；
/// 整条处理器链（jarsplitter 1.1.0、SpecialSource 1.8.3、binarypatcher 1.1.1）在这几个版本上都跑得完，产物全部
/// 对得上。取 17 是因为它是 Mojang 运行时里最通用的一档，本机常有，没有时也能下载。
pub(crate) const PROCESSOR_FALLBACK_JAVA_MAJOR: u32 = 17;

/// 本机已有时可以拿来当备用 Java 的主版本，按先后取：有 17 用 17，没有 17 有 21 用 21，都没有才下载
/// [`PROCESSOR_FALLBACK_JAVA_MAJOR`]。依据同样是上面的实测，21 跑完整条处理器链、产物全部对得上，本机有它就不必在
/// 持有 Forge 安装锁时再下一整套运行时。16 也实测可行但不列进来：它只是 1.17 那一代的过渡版本，本机有它的玩家
/// 几乎也有 17 或 21。
pub(crate) const PROCESSOR_FALLBACK_LOCAL_MAJORS: [u32; 2] = [PROCESSOR_FALLBACK_JAVA_MAJOR, 21];

/// 可安装的 Mod 加载器选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoaderChoice {
    /// Fabric。
    Fabric,
    /// Quilt。
    Quilt,
    /// Forge。
    Forge,
    /// NeoForge。
    NeoForge,
}

impl LoaderChoice {
    /// 加载器显示名（专有名词保留原文）。
    pub fn display_name(self) -> &'static str {
        match self {
            LoaderChoice::Fabric => "Fabric",
            LoaderChoice::Quilt => "Quilt",
            LoaderChoice::Forge => "Forge",
            LoaderChoice::NeoForge => "NeoForge",
        }
    }

    /// IPC 参数与未完成标记里用的小写键。
    pub fn key(self) -> &'static str {
        match self {
            LoaderChoice::Fabric => "fabric",
            LoaderChoice::Quilt => "quilt",
            LoaderChoice::Forge => "forge",
            LoaderChoice::NeoForge => "neoforge",
        }
    }

    /// 由 [`LoaderChoice::key`] 的取值还原；不认识的键返回 `None`。
    pub fn from_key(key: &str) -> Option<Self> {
        LoaderChoice::ALL
            .into_iter()
            .find(|choice| choice.key() == key)
    }

    /// 装好后从版本 JSON 里探出的加载器种类。
    pub fn kind(self) -> LoaderKind {
        match self {
            LoaderChoice::Fabric => LoaderKind::Fabric,
            LoaderChoice::Quilt => LoaderKind::Quilt,
            LoaderChoice::Forge => LoaderKind::Forge,
            LoaderChoice::NeoForge => LoaderKind::NeoForge,
        }
    }

    /// 全部可安装的加载器。
    pub const ALL: [LoaderChoice; 4] = [
        LoaderChoice::Fabric,
        LoaderChoice::Quilt,
        LoaderChoice::Forge,
        LoaderChoice::NeoForge,
    ];

    /// [`Petalfall::install`] 装这个加载器版本时在 `versions/` 下用的版本 id。
    ///
    /// 真正的 id 写在加载器的 profile 或安装器里，要装到那一步才读得到；要在安装开始前占住目录的调用方只能按
    /// 各加载器的写法算。早期 Forge 的 legacy 安装器不一定是这个形状，那时算出的名字不对应任何目录，占了也不碍事。
    pub fn natural_version_id(self, game_version: &str, loader_version: &str) -> String {
        match self {
            LoaderChoice::Fabric => format!("fabric-loader-{loader_version}-{game_version}"),
            LoaderChoice::Quilt => format!("quilt-loader-{loader_version}-{game_version}"),
            // 1.20.1 的 NeoForge 沿用 Forge 的坐标，版本 id 也同形。
            LoaderChoice::NeoForge if game_version != "1.20.1" => {
                format!("neoforge-{loader_version}")
            }
            LoaderChoice::Forge | LoaderChoice::NeoForge => {
                format!("{game_version}-forge-{loader_version}")
            }
        }
    }
}

/// 一次安装的结果：原版摘要 + 可选加载器摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    /// 原版安装摘要。
    pub vanilla: VanillaSummary,
    /// 加载器安装摘要（未装加载器时为 `None`）。
    pub loader: Option<LoaderSummary>,
}

impl Petalfall {
    /// 安装指定原版版本，并可选叠加一个 Mod 加载器。
    ///
    /// `loader_version` 仅在指定了 `loader` 时有意义，缺省取该加载器对该游戏版本的推荐版。不报步骤，只发阶段文字与
    /// 下载进度。
    pub async fn install(
        &self,
        id: &str,
        loader: Option<LoaderChoice>,
        loader_version: Option<&str>,
        events: Option<&EventSink>,
    ) -> Result<InstallOutcome> {
        let grouped = self.group_downloads(events);
        let stage = grouped.stage(None);
        grouped
            .petalfall()
            .install_base(id, loader, loader_version, events, &stage, None)
            .await
    }

    /// 装原版与加载器，步骤经 `stage` 报：元数据（`stage` 还没有哪一路开工时才报）、下载，Forge / NeoForge 另有排队与
    /// 执行安装器。`self` 要是 [`Petalfall::group_downloads`] 派生的那份，`stage` 由同一组交出。
    ///
    /// 与别的下载同时跑的调用方（导入整合包的 Mod）先把 `hold` 拿好交进来，这一路的下载都完了就放下；传 `None` 时
    /// 自己拿。
    pub(crate) async fn install_base(
        &self,
        id: &str,
        loader: Option<LoaderChoice>,
        loader_version: Option<&str>,
        events: Option<&EventSink>,
        stage: &DownloadStage<'_>,
        hold: Option<StageHold<'_>>,
    ) -> Result<InstallOutcome> {
        // 测速选源可能要等几秒，算在读元数据这一步里，不让上一步的进度停在那里。
        if stage.idle() {
            stage.enter(InstallPhase::Metadata);
        }
        let plan = LoaderPlan::new(id, loader, loader_version)?;
        self.prepare_sources().await?;

        // 原版与加载器两路的子令牌：一路失败只停这两路，不碰调用方的任务（导入整合包时 Mod 那一路归调用方停）。
        // 原版补全用的上下文在取版本 JSON 时就定了，所以从这里起就挂上它。
        let stop = match self.cancel_token() {
            Some(token) => token.child_token(),
            None => CancellationToken::new(),
        };
        let branch = self.clone().with_cancel(stop.clone());
        let layout = branch.layout();
        let pool = branch.download_pool_reporting(events);
        let policy = branch.retry_policy();
        let http = branch.http();
        let cx = make_context(
            &http,
            &pool,
            &layout,
            branch.runtime(),
            &policy,
            Some(&stop),
        );

        emit(events, CoreEvent::stage(format!("开始安装原版 {id}")));
        let installer = VanillaInstaller::new(cx)
            .with_manifest_url(self.manifest_url())
            .with_sources(self.source_plan(self.config().version_list_source));
        let entry = installer.find_entry(id).await?;
        let vanilla = installer.begin(&entry).await?;
        // 缺省回落 8，与启动时取 Java 的口径一致。
        let required_major = vanilla
            .version()
            .java_version
            .as_ref()
            .map_or(8, |java| java.major_version);

        let hold = hold.unwrap_or_else(|| stage.hold());
        // 下完之后还有处理器要跑，别让整合包的文件把名额占满。
        let reserve = hold.reserve();
        let base = async {
            let summary = vanilla.finish().await?;
            emit(
                events,
                CoreEvent::stage(format!(
                    "原版 {} 安装完成：库 {} / 资源 {} / natives {}",
                    summary.id, summary.libraries, summary.assets, summary.natives
                )),
            );
            Ok::<_, CoreError>(summary)
        };
        let loader_part = async {
            match &plan {
                Some(plan) => branch
                    .download_loader(id, plan, required_major, cx, events, &stop)
                    .await
                    .map(Some),
                None => Ok(None),
            }
        };
        // 两路的状态机都很大，装箱放到堆上：基底安装还要嵌进导入、订阅与更新这些更长的流程里，留在栈上会把线程栈撑爆。
        let (vanilla, fetched) = join_or_stop(
            &stop,
            CoreError::is_cancelled,
            Box::pin(base),
            Box::pin(loader_part),
        )
        .await?;
        drop(reserve);
        drop(hold);

        let (Some(plan), Some(fetched)) = (plan, fetched) else {
            return Ok(InstallOutcome {
                vanilla,
                loader: None,
            });
        };
        let choice = plan.choice();
        let summary = match fetched {
            // 原版已经装好，加载器的版本 JSON 这时才落盘，它才出现在版本列表里。
            LoaderFetched::Profile(downloads) => downloads.commit(&layout).await?,
            LoaderFetched::Installer {
                version,
                downloads,
                java,
                java_major,
            } => {
                // 排队与执行安装器在下载之后报；调用方还有下载在跑时由 `stage` 先记着。
                let to_stage = |phase: InstallPhase| stage.enter(phase);
                let cx = cx.with_phases(Some(&to_stage));
                let turn = ForgeTurn::acquire(&cx).await?;
                let summary = self
                    .forge_installer(cx, required_major, java, java_major, events)
                    .with_turn(turn)
                    .finish(*downloads)
                    .await?;
                emit(
                    events,
                    CoreEvent::stage(format!(
                        "{} 安装器执行完成：库 {} / 处理器 {}",
                        choice.display_name(),
                        summary.libraries,
                        summary.processors
                    )),
                );
                LoaderSummary {
                    id: summary.id,
                    loader_version: version.to_owned(),
                    libraries: summary.libraries,
                }
            }
        };
        emit(
            events,
            CoreEvent::stage(format!(
                "{} 加载器安装完成：{}（loader {}）",
                choice.display_name(),
                summary.id,
                summary.loader_version
            )),
        );
        Ok(InstallOutcome {
            vanilla,
            loader: Some(summary),
        })
    }

    /// 加载器这一路的下载，与原版文件同时跑，版本 JSON 都不落盘。Fabric / Quilt 取 profile、下它的库；Forge /
    /// NeoForge 下 installer 与它的库，同时按原版要求的 `required_major` 备妥 Java，一边失败经 `stop` 叫停所有路。
    async fn download_loader<'v>(
        &self,
        id: &str,
        plan: &LoaderPlan<'v>,
        required_major: u32,
        cx: InstallContext<'_>,
        events: Option<&EventSink>,
        stop: &CancellationToken,
    ) -> Result<LoaderFetched<'v>> {
        let choice = plan.choice();
        emit(
            events,
            CoreEvent::stage(format!("开始安装 {} 加载器", choice.display_name())),
        );
        let (version, url) = match plan {
            LoaderPlan::Fabric(version) => {
                let downloads = LoaderInstaller::fabric(cx)
                    .with_base_url(self.fabric_base())
                    .download(id, *version)
                    .await?;
                return Ok(LoaderFetched::Profile(downloads));
            }
            LoaderPlan::Quilt(version) => {
                let downloads = LoaderInstaller::quilt(cx)
                    .with_base_url(self.quilt_base())
                    .download(id, *version)
                    .await?;
                return Ok(LoaderFetched::Profile(downloads));
            }
            LoaderPlan::Installer { version, url, .. } => (*version, url.as_str()),
        };
        emit(
            events,
            CoreEvent::stage(format!(
                "{} 安装器需要 Java {required_major}，开始解析运行时",
                choice.display_name()
            )),
        );
        emit(
            events,
            CoreEvent::stage(format!(
                "下载并执行 {} 安装器：{url}",
                choice.display_name()
            )),
        );
        let sources = self.source_plan(self.config().download_source);
        let installer = async {
            download_forge(cx, Some(&sources), url)
                .await
                .map_err(CoreError::from)
        };
        let (downloads, (found, java)) = join_or_stop(
            stop,
            CoreError::is_cancelled,
            installer,
            self.resolve_java(required_major, events),
        )
        .await?;
        Ok(LoaderFetched::Installer {
            version,
            downloads: Box::new(downloads),
            java,
            java_major: found.first().map(|picked| picked.version.major),
        })
    }

    /// Forge / NeoForge 安装器：处理器先用 `java`（按游戏要求的主版本 `required_major` 取的那个，`java_major` 是它
    /// 实际的主版本，只用来写报错正文）跑，installer 的 `.sha1` 按下载源方案取；游戏要求的 Java 低于
    /// [`PROCESSOR_FALLBACK_JAVA_MAJOR`] 时带上备用 Java。传统布局安装与新建、重装实例共用这一份。
    pub(crate) fn forge_installer<'a>(
        &'a self,
        cx: InstallContext<'a>,
        required_major: u32,
        java: PathBuf,
        java_major: Option<u32>,
        events: Option<&'a EventSink>,
    ) -> ForgeInstaller<'a> {
        let fallback = self.processor_fallback_java(required_major, &java, events, self.java_env());
        ForgeInstaller::new(cx, java)
            .with_java_major(java_major)
            .with_sources(self.source_plan(self.config().download_source))
            .with_fallback_java(fallback)
    }

    /// 处理器产物校验不过时去取的备用 Java；游戏要求的 Java 已经不低于 [`PROCESSOR_FALLBACK_JAVA_MAJOR`] 时不提供。
    /// `primary` 是处理器先用的那个 Java，`env` 是取 Java 时的探测环境。
    fn processor_fallback_java<'a>(
        &'a self,
        required_major: u32,
        primary: &Path,
        events: Option<&'a EventSink>,
        env: JavaEnv,
    ) -> Option<FallbackJava<'a>> {
        if required_major >= PROCESSOR_FALLBACK_JAVA_MAJOR {
            return None;
        }
        let primary = primary.to_path_buf();
        Some(Box::new(move || {
            Box::pin(self.fetch_processor_fallback_java(primary.clone(), events, env.clone()))
        }))
    }

    /// 经 [`Petalfall::resolve_tool_java_with`] 取备用 Java：不看设置里固定的 Java（处理器只是安装期的工具），本机按
    /// [`PROCESSOR_FALLBACK_LOCAL_MAJORS`] 的先后找，都没有且开着自动下载才下 Mojang 的 Java
    /// [`PROCESSOR_FALLBACK_JAVA_MAJOR`]。不报步骤：这时已经在处理器那一步，Java 那一步早报过了，再报会让步骤倒退；
    /// 下载运行时的进度算进处理器这一步，与校验一步里补下载的做法一样。取回的就是 `primary` 时交回
    /// [`FallbackJavaError::SameJava`]。
    async fn fetch_processor_fallback_java(
        &self,
        primary: PathBuf,
        events: Option<&EventSink>,
        env: JavaEnv,
    ) -> std::result::Result<JavaExecutable, FallbackJavaError> {
        // 先说为什么：取 Java 可能要下载几分钟，玩家不该先看到无缘无故地找 Java、下 Java。
        emit(
            events,
            CoreEvent::stage("安装器生成的文件与声明的不一致，将更换 Java 重试"),
        );
        let resolved = self
            .resolve_tool_java_with(
                &PROCESSOR_FALLBACK_LOCAL_MAJORS,
                PROCESSOR_FALLBACK_JAVA_MAJOR,
                events,
                &env,
            )
            .await;
        let fallback = fallback_outcome(resolved)?;
        // 同一个 java 可执行文件会以两种写法到这里：先用的是设置里固定的 Java 时是用户写的那种，取回的是识别缓存记下的
        // 那种，大小写可以不同，一边也可以是符号链接。按识别缓存认 Java 的口径比，认出是同一个就交给安装器照没换报，
        // 也不说改用它。规范化要读盘，放进阻塞线程池。
        let candidate = fallback.path.clone();
        let same = tokio::task::spawn_blocking(move || {
            petalfall_java::canonical_key(&candidate) == petalfall_java::canonical_key(&primary)
        })
        .await
        .map_err(|join| FallbackJavaError::Unavailable(Box::new(CoreError::from(join))))?;
        if same {
            return Err(FallbackJavaError::SameJava);
        }
        // 取回的总带主版本，写出来是以全角括号收尾的「Java 17（路径）」，后面直接接中文。
        emit(events, CoreEvent::stage(format!("改用 {fallback}重试")));
        Ok(fallback)
    }
}

/// 取备用 Java 的结果交给安装器：取消照常以取消结束；别的失败记一条 warn，原因原样交给安装器写进报错。
fn fallback_outcome(
    resolved: Result<JavaInstallation>,
) -> std::result::Result<JavaExecutable, FallbackJavaError> {
    match resolved {
        Ok(java) => Ok(JavaExecutable {
            major: Some(java.version.major),
            path: java.path,
        }),
        Err(err) if err.is_cancelled() => Err(FallbackJavaError::Cancelled),
        Err(err) => {
            tracing::warn!(
                major = PROCESSOR_FALLBACK_JAVA_MAJOR,
                error = %err,
                "没能取到备用 Java，处理器产物对不上时没法换 Java 重跑"
            );
            Err(FallbackJavaError::Unavailable(Box::new(err)))
        }
    }
}

/// 加载器这一路怎么装，在任何下载之前定好：Forge / NeoForge 缺版本号时这里就报错，不白下原版。
enum LoaderPlan<'v> {
    /// Fabric，版本缺省取推荐版。
    Fabric(Option<&'v str>),
    /// Quilt，版本缺省取推荐版。
    Quilt(Option<&'v str>),
    /// Forge / NeoForge：官方 installer 的地址按风味拼好（Forge 需 mc+loader 两段，NeoForge 只需 loader 一段）。
    Installer {
        choice: LoaderChoice,
        version: &'v str,
        url: String,
    },
}

impl<'v> LoaderPlan<'v> {
    fn new(
        game_version: &str,
        loader: Option<LoaderChoice>,
        loader_version: Option<&'v str>,
    ) -> Result<Option<Self>> {
        let plan = match loader {
            None => return Ok(None),
            Some(LoaderChoice::Fabric) => Self::Fabric(loader_version),
            Some(LoaderChoice::Quilt) => Self::Quilt(loader_version),
            Some(choice @ LoaderChoice::Forge) => {
                let version = require_loader_version(choice, game_version, loader_version)?;
                Self::Installer {
                    choice,
                    version,
                    url: forge_installer_url(game_version, version),
                }
            }
            Some(choice @ LoaderChoice::NeoForge) => {
                let version = require_loader_version(choice, game_version, loader_version)?;
                Self::Installer {
                    choice,
                    version,
                    url: neoforge_installer_url(version),
                }
            }
        };
        Ok(Some(plan))
    }

    fn choice(&self) -> LoaderChoice {
        match self {
            Self::Fabric(_) => LoaderChoice::Fabric,
            Self::Quilt(_) => LoaderChoice::Quilt,
            Self::Installer { choice, .. } => *choice,
        }
    }
}

/// 加载器这一路下好的东西，等原版也装好才落定。
enum LoaderFetched<'v> {
    /// Fabric / Quilt：库已下好，只差写版本 JSON。
    Profile(LoaderDownloads),
    /// Forge / NeoForge：installer 与库已下好、Java 已备妥，只差排队跑处理器。`java_major` 是这个 Java 实际的主版本，
    /// 只用来写报错正文。
    Installer {
        version: &'v str,
        downloads: Box<ForgeDownloads>,
        java: PathBuf,
        java_major: Option<u32>,
    },
}

/// 取出 Forge/NeoForge 的显式 loader 版本；缺省即报错，绝不静默兜底一个版本。
///
/// Forge/NeoForge 的官方 maven 无 Fabric/Quilt 那样的「列出可用 loader」接口，无从推断推荐版，故要求
/// 调用方显式传入。复用 [`petalfall_install::Error::LoaderVersionNotFound`] 表达「没有可用 loader 版本」。
fn require_loader_version<'a>(
    choice: LoaderChoice,
    game_version: &str,
    loader_version: Option<&'a str>,
) -> Result<&'a str> {
    loader_version.ok_or_else(|| {
        petalfall_install::Error::LoaderVersionNotFound {
            loader: choice.display_name(),
            game_version: game_version.to_owned(),
        }
        .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 算出的 id 要与加载器自己写在版本 JSON 里的一致，否则导入前占的不是它真正写的目录。
    #[test]
    fn natural_version_ids_match_what_each_loader_writes() {
        for (choice, game, loader, id) in [
            (
                LoaderChoice::Fabric,
                "1.21",
                "0.15.11",
                "fabric-loader-0.15.11-1.21",
            ),
            (
                LoaderChoice::Quilt,
                "1.21",
                "0.26.0",
                "quilt-loader-0.26.0-1.21",
            ),
            (
                LoaderChoice::Forge,
                "1.20.1",
                "47.2.0",
                "1.20.1-forge-47.2.0",
            ),
            (
                LoaderChoice::NeoForge,
                "1.21",
                "21.0.167",
                "neoforge-21.0.167",
            ),
            (
                LoaderChoice::NeoForge,
                "1.20.1",
                "47.1.106",
                "1.20.1-forge-47.1.106",
            ),
        ] {
            assert_eq!(choice.natural_version_id(game, loader), id);
        }
    }

    /// 安装一个「空壳」原版：清单指向 mock，版本 JSON 无下载/资源/库，install 只落版本 JSON。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_vanilla_downloads_version_json_and_reports_zero_counts() {
        let server = MockServer::start().await;
        let base = server.uri();

        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
            ))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{base}/manifest.json"));

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let outcome = petalfall
            .install("test", None, None, Some(&tx))
            .await
            .unwrap();

        assert_eq!(outcome.vanilla.id, "test");
        assert_eq!(outcome.vanilla.libraries, 0);
        assert_eq!(outcome.vanilla.assets, 0);
        assert_eq!(outcome.vanilla.natives, 0);
        assert!(outcome.loader.is_none());

        // 版本 JSON 已落盘到 versions/test/test.json。
        let json_path = mc.join("versions").join("test").join("test.json");
        let on_disk = tokio::fs::read_to_string(&json_path).await.unwrap();
        assert!(on_disk.contains("net.minecraft.client.main.Main"));

        // 至少发出「开始」与「完成」两条阶段事件。
        drop(tx);
        let mut stages = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let CoreEvent::Stage(s) = ev {
                stages.push(s);
            }
        }
        assert!(stages.iter().any(|s| s.contains("开始安装原版 test")));
        assert!(stages.iter().any(|s| s.contains("原版 test 安装完成")));
    }

    /// 自动档装版本：入口先测一轮速，版本清单与版本 JSON 都从实测排在前面的源取（镜像探不通，这里是官方，
    /// 与测不出时的镜像优先相反，证明顺序来自实测）；有效期内再装一次不再探测。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn auto_install_measures_once_and_fetches_metadata_from_the_measured_source() {
        use std::sync::Arc;
        use std::time::Duration;
        use wiremock::matchers::header;

        // 清单与版本 JSON 的官方地址用解析不了的域名，只经源计划落到两台 mock：接线断了也连不到真实网络。
        let manifest_path = "/mc/game/version_manifest_v2.json";
        let version_path = "/v1/packages/0123/test.json";
        let official = MockServer::start().await;
        let mirror = MockServer::start().await;
        for (server, probe_status) in [(&official, 206), (&mirror, 503)] {
            Mock::given(method("GET"))
                .and(path(manifest_path))
                .and(header("range", "bytes=0-0"))
                .respond_with(
                    ResponseTemplate::new(probe_status)
                        .insert_header("content-range", "bytes 0-0/100"),
                )
                .with_priority(1)
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(manifest_path))
                .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                    r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"https://meta.invalid{version_path}",
                    "time":"t","releaseTime":"t"}}]}}"#
                )))
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(version_path))
                .respond_with(ResponseTemplate::new(200).set_body_string(
                    r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
                ))
                .mount(server)
                .await;
        }

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("https://meta.invalid{manifest_path}"))
            .with_source_routes(
                Arc::new(crate::sources::tests::Routes {
                    official: official.uri(),
                    mirror: mirror.uri(),
                }),
                Duration::from_secs(600),
                Duration::from_secs(30),
            );

        petalfall.install("test", None, None, None).await.unwrap();
        petalfall.install("test", None, None, None).await.unwrap();

        // (探针, 清单, 版本 JSON) 各收到几次。
        let tally = |requests: Vec<wiremock::Request>| {
            let probes = requests
                .iter()
                .filter(|r| r.headers.contains_key("range"))
                .count();
            let plain = |p: &str| {
                requests
                    .iter()
                    .filter(|r| r.url.path() == p && !r.headers.contains_key("range"))
                    .count()
            };
            (probes, plain(manifest_path), plain(version_path))
        };
        assert_eq!(
            tally(official.received_requests().await.unwrap()),
            (1, 2, 2)
        );
        assert_eq!(tally(mirror.received_requests().await.unwrap()), (1, 0, 0));
        let json_path = mc.join("versions").join("test").join("test.json");
        assert!(
            tokio::fs::read_to_string(&json_path)
                .await
                .unwrap()
                .contains("net.minecraft.client.main.Main")
        );
    }

    /// 原版 + Fabric 加载器：门面先装空壳原版，再叠加 Fabric（profile JSON 落盘 + 下加载器库）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_with_fabric_loader_wires_both_stages() {
        let server = MockServer::start().await;
        let base = server.uri();

        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
            ))
            .mount(&server)
            .await;
        // Fabric meta profile JSON：inheritsFrom test，含一个走 mock 仓库的加载器库。
        Mock::given(method("GET"))
            .and(path("/v2/versions/loader/test/0.15.0/profile/json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"fabric-loader-0.15.0-test","inheritsFrom":"test",
                    "mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries":[{{"name":"net.example:loader:0.15.0","url":"{base}/"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/net/example/loader/0.15.0/loader-0.15.0.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"loader-jar".to_vec()))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{base}/manifest.json"))
            .with_fabric_base(&base);

        let outcome = petalfall
            .install("test", Some(LoaderChoice::Fabric), Some("0.15.0"), None)
            .await
            .unwrap();

        assert_eq!(outcome.vanilla.id, "test");
        let loader = outcome.loader.expect("应装上 Fabric 加载器");
        assert_eq!(loader.id, "fabric-loader-0.15.0-test");
        assert_eq!(loader.loader_version, "0.15.0");
        assert_eq!(loader.libraries, 1);

        // 加载器 profile JSON 落盘、加载器库落到 libraries 下。
        let profile = mc
            .join("versions")
            .join("fabric-loader-0.15.0-test")
            .join("fabric-loader-0.15.0-test.json");
        assert!(profile.is_file());
        let lib = mc
            .join("libraries")
            .join("net")
            .join("example")
            .join("loader")
            .join("0.15.0")
            .join("loader-0.15.0.jar");
        assert_eq!(tokio::fs::read(&lib).await.unwrap(), b"loader-jar");
    }

    /// 版本 test：清单、声明了客户端 jar 的版本 JSON，客户端 jar 的响应由用例定。
    async fn mount_vanilla_with_client(server: &MockServer, client_jar: ResponseTemplate) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main",
                    "downloads":{{"client":{{"sha1":"0000000000000000000000000000000000000000",
                    "size":6,"url":"{base}/client.jar"}}}}}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/client.jar"))
            .respond_with(client_jar)
            .mount(server)
            .await;
    }

    /// 客户端 jar 下不下来：原版没装上，版本列表里看不到它，也不多出一行损坏项。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_install_is_not_listed_as_a_version() {
        let server = MockServer::start().await;
        mount_vanilla_with_client(&server, ResponseTemplate::new(404)).await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{}/manifest.json", server.uri()));

        petalfall
            .install("test", None, None, None)
            .await
            .expect_err("客户端 jar 下不下来");

        let scan = petalfall_instance::discover_versions(&mc).await.unwrap();
        assert_eq!(scan, petalfall_instance::VersionScan::default());
    }

    /// 取消发生在下客户端 jar 的途中：同样不留版本，门面按已取消返回。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_install_is_not_listed_as_a_version() {
        let server = MockServer::start().await;
        let stalled = ResponseTemplate::new(200)
            .set_body_bytes(b"client".to_vec())
            .set_delay(std::time::Duration::from_secs(30));
        mount_vanilla_with_client(&server, stalled).await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let token = petalfall_download::CancellationToken::new();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_cancel(token.clone());
        let attempt = petalfall.install("test", None, None, None);
        tokio::pin!(attempt);

        let client_jar_requested = async {
            loop {
                let requests = server.received_requests().await.unwrap();
                if requests.iter().any(|r| r.url.path() == "/client.jar") {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            outcome = &mut attempt => panic!("客户端 jar 还没回来，安装不该结束：{outcome:?}"),
            () = client_jar_requested => {}
        }
        token.cancel();
        let err = attempt.await.unwrap_err();

        assert!(
            matches!(
                err,
                crate::error::CoreError::Install(petalfall_install::Error::Download(
                    petalfall_download::Error::Cancelled
                ))
            ),
            "实际：{err:?}"
        );
        let scan = petalfall_instance::discover_versions(&mc).await.unwrap();
        assert_eq!(scan, petalfall_instance::VersionScan::default());
    }

    /// 原版装好了、加载器库下不下来：原版是真的装好了，留着；加载器版本不出现。库的失败拖后一点，确保原版那一路
    /// 先装完，不在它途中把它叫停。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_loader_leaves_only_the_finished_vanilla() {
        let server = MockServer::start().await;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/versions/loader/test/0.15.0/profile/json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"fabric-loader-0.15.0-test","inheritsFrom":"test","mainClass":"Knot",
                    "libraries":[{{"name":"net.example:loader:0.15.0","url":"{base}/"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/net/example/loader/0.15.0/loader-0.15.0.jar"))
            .respond_with(
                ResponseTemplate::new(404).set_delay(std::time::Duration::from_millis(500)),
            )
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{base}/manifest.json"))
            .with_fabric_base(&base);

        petalfall
            .install("test", Some(LoaderChoice::Fabric), Some("0.15.0"), None)
            .await
            .expect_err("加载器库下不下来");

        let scan = petalfall_instance::discover_versions(&mc).await.unwrap();
        let ids: Vec<&str> = scan.versions.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, vec!["test"]);
        assert_eq!(scan.broken, Vec::new());
    }

    /// 传统布局的 Forge 与实例路径一样按下载源方案取 installer 的 `.sha1`：官方 maven 不通时才有镜像兜底，
    /// 否则缓存里的 installer 无法复用，下载时也没有校验值。冒充的 installer 不是 zip，流程停在读安装配置。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn legacy_forge_install_fetches_the_installer_sha1_through_the_source_plan() {
        const SHA1_PATH: &str =
            "/net/minecraftforge/forge/test-47.2.0/forge-test-47.2.0-installer.jar.sha1";
        let installer_path = SHA1_PATH.trim_end_matches(".sha1");
        let official = MockServer::start().await;
        let mirror = MockServer::start().await;
        let manifest_path = "/mc/game/version_manifest_v2.json";
        let base = "https://meta.invalid";
        for server in [&official, &mirror] {
            Mock::given(method("GET"))
                .and(path(manifest_path))
                .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                    r#"{{"latest":{{"release":"test","snapshot":"test"}},
                        "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                        "time":"t","releaseTime":"t"}}]}}"#
                )))
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path("/test.json"))
                .respond_with(ResponseTemplate::new(200).set_body_string(
                    r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main",
                        "javaVersion":{"component":"java-runtime-gamma","majorVersion":17}}"#,
                ))
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(installer_path))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(b"not a zip".to_vec()))
                .mount(server)
                .await;
        }
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let payload = root.join("payload");
        std::fs::write(&payload, b"not a zip").unwrap();
        let sha1 = petalfall_base::fs::sha1_hex(&payload).await.unwrap();
        Mock::given(method("GET"))
            .and(path(SHA1_PATH))
            .respond_with(ResponseTemplate::new(404))
            .mount(&official)
            .await;
        Mock::given(method("GET"))
            .and(path(SHA1_PATH))
            .respond_with(ResponseTemplate::new(200).set_body_string(sha1))
            .mount(&mirror)
            .await;

        let java = root.join("fake-java-17.cmd");
        std::fs::write(
            &java,
            "@echo off\r\n>&2 echo openjdk version \"17.0.8\" 2023-07-18\r\nexit /b 0\r\n",
        )
        .unwrap();
        let config = PetalfallConfig {
            default_java: Some(java),
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.clone())
            .with_manifest_url(format!("{base}{manifest_path}"))
            .with_source_routes(
                std::sync::Arc::new(crate::sources::tests::Routes {
                    official: official.uri(),
                    mirror: mirror.uri(),
                }),
                std::time::Duration::from_secs(600),
                std::time::Duration::from_secs(2),
            );

        petalfall
            .install("test", Some(LoaderChoice::Forge), Some("47.2.0"), None)
            .await
            .unwrap_err();

        let sha1_requests = mirror
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.url.path() == SHA1_PATH)
            .count();
        assert_eq!(sha1_requests, 1, "官方取不到时应换镜像取 .sha1");
    }

    /// Forge/NeoForge 无「最新版」查询，缺省 loader 版本必须显式报错，绝不静默兜底；在任何下载之前就报，连版本清单
    /// 都不取。删掉 require_loader_version 的缺省校验（放任继续），错误类型将变（下载失败），本断言即挂。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_forge_without_version_reports_loader_version_missing() {
        let server = MockServer::start().await;
        let base = server.uri();

        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
            ))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc)
            .with_manifest_url(format!("{base}/manifest.json"));

        // NeoForge 缺省版本 -> LoaderVersionNotFound（loader 名取自 display_name，game_version 为原版 id）。
        let err = petalfall
            .install("test", Some(LoaderChoice::NeoForge), None, None)
            .await
            .unwrap_err();
        match err {
            crate::error::CoreError::Install(petalfall_install::Error::LoaderVersionNotFound {
                loader,
                game_version,
            }) => {
                assert_eq!(loader, "NeoForge");
                assert_eq!(game_version, "test");
            }
            other => panic!("应报 LoaderVersionNotFound，实际：{other:?}"),
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_unknown_version_bubbles_installer_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"latest":{"release":"a","snapshot":"a"},"versions":[]}"#),
            )
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc)
            .with_manifest_url(format!("{}/manifest.json", server.uri()));

        let err = petalfall
            .install("nope", None, None, None)
            .await
            .unwrap_err();
        // 清单里没有该版本 -> 安装器报 InstallerEntryMissing，经门面冒泡为 Install 变体。
        assert!(matches!(err, crate::error::CoreError::Install(_)));
    }

    /// 空壳原版 test（不声明任何文件）与它上面的 Fabric 0.15.0（一个加载器库）。
    async fn mount_vanilla_and_fabric(server: &MockServer) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main"}"#,
            ))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/versions/loader/test/0.15.0/profile/json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"fabric-loader-0.15.0-test","inheritsFrom":"test","mainClass":"Knot",
                    "libraries":[{{"name":"net.example:loader:0.15.0","url":"{base}/"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/net/example/loader/0.15.0/loader-0.15.0.jar"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"loader-jar".to_vec()))
            .mount(server)
            .await;
    }

    fn phase_events(events: &[CoreEvent]) -> usize {
        events
            .iter()
            .filter(|event| matches!(event, CoreEvent::Phase { .. }))
            .count()
    }

    /// 经下载组装原版与 Fabric：只报读元数据与下载两步，步骤只经 `stage` 报，不自己发步骤事件（步骤表归调用方）。
    /// 已装过时再装一遍，步骤照旧。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_base_announces_metadata_then_downloads() {
        use InstallPhase::*;
        let server = MockServer::start().await;
        mount_vanilla_and_fabric(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_fabric_base(server.uri());

        for (loader, round) in [
            (None, "首次装原版"),
            (None, "原版已装过"),
            (Some(LoaderChoice::Fabric), "首次装 Fabric"),
            (Some(LoaderChoice::Fabric), "Fabric 已装过"),
        ] {
            let seen = std::sync::Mutex::new(Vec::new());
            let record = |phase: InstallPhase| seen.lock().unwrap().push(phase);
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let grouped = petalfall.group_downloads(Some(&tx));
            let stage = grouped.stage(Some(&record));
            let outcome = grouped
                .petalfall()
                .install_base("test", loader, Some("0.15.0"), Some(&tx), &stage, None)
                .await
                .unwrap();
            drop(grouped);
            drop(tx);

            assert_eq!(outcome.vanilla.id, "test", "{round}");
            assert_eq!(
                outcome.loader.map(|loader| loader.id),
                loader.map(|_| "fabric-loader-0.15.0-test".to_owned()),
                "{round}"
            );
            assert_eq!(*seen.lock().unwrap(), vec![Metadata, Downloads], "{round}");
            let events = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
            assert_eq!(phase_events(&events), 0, "{round}: {events:?}");
        }
        assert!(
            mc.join("versions")
                .join("fabric-loader-0.15.0-test")
                .join("fabric-loader-0.15.0-test.json")
                .is_file()
        );
    }

    /// 空壳原版 test 声明了资源索引、索引的响应由用例拖住，它上面的 Fabric 0.15.0 有一个加载器库，库的响应由用例定。
    async fn mount_stalled_vanilla_and_fabric(server: &MockServer, library: ResponseTemplate) {
        const INDEX: &str = r#"{"objects":{}}"#;
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main",
                    "assets":"test","assetIndex":{{"id":"test",
                    "sha1":"62ea787c1f800c091b98678b050453a5ae59d7bc","size":{size},
                    "url":"{base}/index.json"}}}}"#,
                size = INDEX.len()
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/index.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(INDEX)
                    .set_delay(std::time::Duration::from_secs(60)),
            )
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v2/versions/loader/test/0.15.0/profile/json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"id":"fabric-loader-0.15.0-test","inheritsFrom":"test","mainClass":"Knot",
                    "libraries":[{{"name":"net.example:loader:0.15.0","url":"{base}/"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/net/example/loader/0.15.0/loader-0.15.0.jar"))
            .respond_with(library)
            .mount(server)
            .await;
    }

    /// 原版与加载器的版本 JSON 都不在正式位置上。
    fn assert_no_version_json(mc: &Path) {
        for id in ["test", "fabric-loader-0.15.0-test"] {
            let json = mc.join("versions").join(id).join(format!("{id}.json"));
            assert!(!json.exists(), "{} 不该落位", json.display());
        }
    }

    /// 原版的资源索引迟迟不回时，Fabric 的库照样下完，不排在原版后面；这时取消，原版与加载器都没装上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn loader_libraries_finish_while_the_vanilla_assets_stall() {
        let server = MockServer::start().await;
        mount_stalled_vanilla_and_fabric(
            &server,
            ResponseTemplate::new(200).set_body_bytes(b"loader-jar".to_vec()),
        )
        .await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let token = petalfall_download::CancellationToken::new();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_fabric_base(server.uri())
            .with_cancel(token.clone());
        let attempt = petalfall.install("test", Some(LoaderChoice::Fabric), Some("0.15.0"), None);
        tokio::pin!(attempt);

        let library = mc.join(r"libraries/net/example/loader/0.15.0/loader-0.15.0.jar");
        let library_landed = async {
            while !library.is_file() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            outcome = &mut attempt => panic!("资源索引还没回来，安装不该结束：{outcome:?}"),
            () = library_landed => {}
        }
        assert_eq!(std::fs::read(&library).unwrap(), b"loader-jar");

        token.cancel();
        let err = attempt.await.unwrap_err();
        assert!(err.is_cancelled(), "实际：{err:?}");
        assert_no_version_json(&mc);
    }

    /// 加载器的库下不下来：原版那一路随即停下，不等拖住的资源索引；报的是库的错误而不是取消，原版的版本 JSON 不落位。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_loader_download_stops_the_vanilla_and_is_the_error_reported() {
        let server = MockServer::start().await;
        mount_stalled_vanilla_and_fabric(&server, ResponseTemplate::new(404)).await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_fabric_base(server.uri());

        let err = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            petalfall.install("test", Some(LoaderChoice::Fabric), Some("0.15.0"), None),
        )
        .await
        .expect("加载器失败后原版那一路应随即停下")
        .unwrap_err();

        assert!(
            matches!(
                err,
                crate::error::CoreError::Install(petalfall_install::Error::BatchIncomplete {
                    stage: "加载器库",
                    ..
                })
            ),
            "实际：{err:?}"
        );
        assert_no_version_json(&mc);
    }

    /// 原版要求 Java 999 的清单与版本 JSON：没有这个 Java、又关着自动下载，Forge 走到解析 Java 就以 NoJava 停下。
    async fn mount_vanilla_needing_java_999(server: &MockServer) {
        let base = server.uri();
        Mock::given(method("GET"))
            .and(path("/manifest.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(format!(
                r#"{{"latest":{{"release":"test","snapshot":"test"}},
                    "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                    "time":"t","releaseTime":"t"}}]}}"#
            )))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/test.json"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main",
                    "javaVersion":{"component":"jre-legacy","majorVersion":999}}"#,
            ))
            .mount(server)
            .await;
    }

    /// Java 按原版版本 JSON 要求的主版本（这里是 999，不是缺省的 8）在下载那一步备妥，不排在别的 Forge / NeoForge
    /// 安装后面：另一个安装占着队时照样当场找不到 Java 999、以 NoJava 结束，同时开工的 installer 那一路（被拖住）随之
    /// 停下；步骤只走到下载，没进排队。installer 与 `.sha1` 的官方地址经源计划落到 mock，不触网。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn forge_resolves_java_alongside_the_downloads_without_waiting_for_the_turn() {
        use InstallPhase::*;
        let server = MockServer::start().await;
        mount_vanilla_needing_java_999(&server).await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404).set_delay(std::time::Duration::from_secs(60)))
            .with_priority(10)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let mut petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc)
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_source_routes(
                std::sync::Arc::new(crate::sources::tests::Routes {
                    official: server.uri(),
                    mirror: server.uri(),
                }),
                std::time::Duration::from_secs(600),
                std::time::Duration::from_secs(2),
            );
        petalfall.set_auto_download_java(false);
        let (http, pool, layout, policy) = (
            petalfall.http(),
            petalfall.download_pool(),
            petalfall.layout(),
            petalfall.retry_policy(),
        );
        let held = ForgeTurn::acquire(&make_context(
            &http,
            &pool,
            &layout,
            petalfall.runtime(),
            &policy,
            None,
        ))
        .await
        .unwrap();

        let seen = std::sync::Mutex::new(Vec::new());
        let record = |phase: InstallPhase| seen.lock().unwrap().push(phase);
        let grouped = petalfall.group_downloads(None);
        let stage = grouped.stage(Some(&record));
        let err = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            grouped.petalfall().install_base(
                "test",
                Some(LoaderChoice::NeoForge),
                Some("21.1.0"),
                None,
                &stage,
                None,
            ),
        )
        .await
        .expect("占着队时也不该等它")
        .unwrap_err();

        assert!(
            matches!(err, crate::error::CoreError::NoJava { major: 999 }),
            "实际：{err:?}"
        );
        assert_eq!(*seen.lock().unwrap(), vec![Metadata, Downloads]);
        drop(held);
    }

    /// 不带回调的 install 一条步骤事件都不发：装原版与装 Fabric 都只有阶段文字与下载快照。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_without_a_callback_announces_no_steps() {
        let server = MockServer::start().await;
        mount_vanilla_and_fabric(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let mc = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), mc.clone(), mc.clone())
            .with_manifest_url(format!("{}/manifest.json", server.uri()))
            .with_fabric_base(server.uri());

        for loader in [None, Some(LoaderChoice::Fabric)] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            petalfall
                .install("test", loader, Some("0.15.0"), Some(&tx))
                .await
                .unwrap();
            drop(tx);
            let events = std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
            assert_eq!(phase_events(&events), 0, "{loader:?}: {events:?}");
            // 事件确实收到了：阶段文字一条不少，证明上面的「零条」不是因为通道里什么都没有。
            let stages: Vec<&str> = events
                .iter()
                .filter_map(|event| match event {
                    CoreEvent::Stage(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(stages.contains(&"开始安装原版 test"), "{stages:?}");
            assert_eq!(
                stages
                    .contains(&"Fabric 加载器安装完成：fabric-loader-0.15.0-test（loader 0.15.0）"),
                loader.is_some(),
                "{stages:?}"
            );
        }
    }

    /// 只有游戏要求的 Java 低于 17 时才给安装器备用 Java：已经是 17 及以上，换了也是同一档。
    #[test]
    fn the_fallback_java_is_offered_only_below_java_17() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let petalfall = Petalfall::for_test(PetalfallConfig::default(), root.clone(), root.clone());
        let primary = root.join("java.exe");
        assert_eq!(PROCESSOR_FALLBACK_JAVA_MAJOR, 17);
        for (major, offered) in [(8, true), (16, true), (17, false), (21, false), (25, false)] {
            assert_eq!(
                petalfall
                    .processor_fallback_java(major, &primary, None, petalfall.java_env())
                    .is_some(),
                offered,
                "游戏要求 Java {major}"
            );
        }
    }

    /// 取备用 Java 失败时原因原样交给安装器，取消仍是取消、不当成取不到。
    #[test]
    fn a_failed_fallback_keeps_its_reason_and_a_cancelled_one_stays_cancelled() {
        match fallback_outcome(Err(crate::error::CoreError::NoJava { major: 17 })) {
            Err(FallbackJavaError::Unavailable(reason)) => assert_eq!(
                reason.to_string(),
                "未找到匹配 Java 17 的运行时，且自动下载已关闭。请开启 auto_download_java 或手动安装对应 Java"
            ),
            other => panic!("应为取不到，实际：{other:?}"),
        }
        for cancelled in [
            crate::error::CoreError::Java(petalfall_java::Error::Cancelled),
            crate::error::CoreError::Install(petalfall_install::Error::Download(
                petalfall_download::Error::Cancelled,
            )),
        ] {
            assert!(
                matches!(
                    fallback_outcome(Err(cancelled)),
                    Err(FallbackJavaError::Cancelled)
                ),
                "取消应照常以取消结束"
            );
        }
        let picked = PathBuf::from(r"D:\data\runtime\21\bin\java.exe");
        let found = JavaInstallation {
            path: picked.clone(),
            version: petalfall_java::JavaVersion::parse("21.0.3").unwrap(),
            is_64bit: true,
            vendor: "Microsoft".to_owned(),
            source: petalfall_java::DetectSource::Managed,
            missing_files: Vec::new(),
        };
        assert_eq!(
            fallback_outcome(Ok(found)).unwrap(),
            JavaExecutable {
                path: picked,
                major: Some(21)
            }
        );
    }

    /// 在 `home` 下摆一个完整的 Java 根目录（bin 里的 java、release、lib/modules），返回 java 可执行文件。
    fn complete_java_home(home: &Path) -> PathBuf {
        let exe = petalfall_java::java_exe_in_home(home);
        for file in [
            exe.clone(),
            home.join("release"),
            home.join("lib").join("modules"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"stub").unwrap();
        }
        exe
    }

    /// 只认名为 `21` 的 Java 根目录（托管目录里的 Java 21）的探测环境；识别到别的 Java 就是取法错了。
    fn only_managed_21_env() -> JavaEnv {
        JavaEnv::for_test(
            |path: &Path| {
                let home = path.parent().and_then(Path::parent).map(Path::to_path_buf);
                assert_eq!(
                    home.as_deref().and_then(Path::file_name),
                    Some(std::ffi::OsStr::new("21")),
                    "不该识别 {}",
                    path.display()
                );
                Ok("openjdk version \"21.0.3\" 2024-04-16\nOpenJDK 64-Bit Server VM (build 21.0.3+9-LTS, mixed mode)\n".to_owned())
            },
            String::new(),
        )
    }

    fn stage_texts(rx: &mut tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) -> Vec<String> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|event| match event {
                CoreEvent::Stage(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// 本机没有 17 也没有 21、关着自动下载：交回取不到，原因是找不到 Java 17 的原文。设置里固定的是一个完整的
    /// Java 17 也不用它（处理器不受「游戏用哪个 Java」约束），也不去识别它；说明原因的那一句照样先发了。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fallback_java_that_cannot_be_found_is_unavailable_with_its_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let fixed = complete_java_home(&root.join("jdk-17"));
        let config = PetalfallConfig {
            default_java: Some(fixed.clone()),
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let fetch = petalfall
            .processor_fallback_java(8, &fixed, Some(&tx), only_managed_21_env())
            .expect("游戏要求 Java 8 时应带备用来源");

        let reason = match fetch().await {
            Err(FallbackJavaError::Unavailable(reason)) => reason,
            other => panic!("应为取不到，实际：{other:?}"),
        };

        assert_eq!(
            reason.to_string(),
            "未找到匹配 Java 17 的运行时，且自动下载已关闭。请开启 auto_download_java 或手动安装对应 Java"
        );
        assert_eq!(
            stage_texts(&mut rx),
            vec!["安装器生成的文件与声明的不一致，将更换 Java 重试"]
        );
    }

    /// 去取之前先说为什么要换，取到之后再说换成了哪个 Java（版本与路径都是实际取到的，这里本机只有 21）；设置里
    /// 固定的 Java 不看，不多出「使用设置里指定的 Java」那一句。取回的就是先用的那个时告诉安装器是同一个，不说改用它。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_reason_is_announced_before_fetching_and_the_java_after() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let managed_21 = complete_java_home(&root.join("runtime").join("21"));
        let fixed = complete_java_home(&root.join("jdk-8"));
        let config = PetalfallConfig {
            default_java: Some(fixed.clone()),
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let picked = JavaExecutable {
            path: managed_21.clone(),
            major: Some(21),
        };
        let reason = "安装器生成的文件与声明的不一致，将更换 Java 重试";

        let switched = petalfall
            .processor_fallback_java(8, &fixed, Some(&tx), only_managed_21_env())
            .unwrap();
        assert_eq!(switched().await.unwrap(), picked);
        assert_eq!(
            stage_texts(&mut rx),
            vec![
                reason.to_owned(),
                format!("改用 Java 21（{}）重试", managed_21.display())
            ]
        );

        let same = petalfall
            .processor_fallback_java(8, &managed_21, Some(&tx), only_managed_21_env())
            .unwrap();
        let outcome = same().await;
        assert!(
            matches!(outcome, Err(FallbackJavaError::SameJava)),
            "实际：{outcome:?}"
        );
        assert_eq!(stage_texts(&mut rx), vec![reason.to_owned()]);
    }

    /// 处理器产物对不上时换 Java 重跑的端到端夹具。游戏要求 Java 8，设置里固定的是一个 Java 8，处理器先用它跑；
    /// 本机另有一个完整的 Java 17。两个假 java 都只把各自的那份字节写到产物处：Java 8 写的与安装器声明的不符，
    /// Java 17 写的对得上。两个 Java 的识别结果预先记进识别缓存：取 Java 走的是生产的探测环境，命中缓存就不拉起
    /// 进程，也不去扫测试机上真装着的 Java。
    #[cfg(windows)]
    struct RerunFixture {
        _tmp: tempfile::TempDir,
        _server: MockServer,
        root: PathBuf,
        java17: PathBuf,
        output: PathBuf,
        good: Vec<u8>,
    }

    #[cfg(windows)]
    const RERUN_FORGE: &str = "1.0";

    #[cfg(windows)]
    async fn rerun_fixture() -> (RerunFixture, Petalfall) {
        use std::io::Write;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let game = root.join("game");
        let libraries = game.join("libraries");
        let output = libraries.join(r"test\out\1\out-1.jar");
        std::fs::create_dir_all(output.parent().unwrap()).unwrap();
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);

        // 处理器 jar 只要 MANIFEST.MF 里有 Main-Class，真正执行的是假 java。
        let processor = libraries.join(r"test\proc\1\proc-1.jar");
        std::fs::create_dir_all(processor.parent().unwrap()).unwrap();
        let mut jar = zip::ZipWriter::new(std::fs::File::create(&processor).unwrap());
        jar.start_file("META-INF/MANIFEST.MF", stored).unwrap();
        jar.write_all(b"Manifest-Version: 1.0\r\nMain-Class: test.Processor\r\n\r\n")
            .unwrap();
        jar.finish().unwrap();

        // cmd 按控制台代码页读批处理，临时目录在中文用户名下时绝对路径会读成乱码：脚本里一律写成相对脚本所在
        // 目录（<根>\jdk-*\bin）的 %~dp0 路径。
        let from_script = |path: &Path| {
            format!(
                r"%~dp0..\..\{}",
                path.strip_prefix(&root).unwrap().display()
            )
        };
        let log = root.join("java-runs.log");
        let fake_java = |name: &str, made: &[u8], core: &[&str]| {
            let home = root.join(format!("jdk-{name}"));
            for file in [
                home.join("release"),
                core.iter().fold(home.clone(), |p, s| p.join(s)),
            ] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, b"stub").unwrap();
            }
            let bin = home.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("made.bin"), made).unwrap();
            let exe = bin.join(format!("java-{name}.cmd"));
            std::fs::write(
                &exe,
                format!(
                    "@echo off\r\n>>\"{log}\" echo java-{name}\r\nif not exist \"{out}\" copy /y \"%~dp0made.bin\" \"{out}\" >nul\r\nexit /b 0\r\n",
                    log = from_script(&log),
                    out = from_script(&output)
                ),
            )
            .unwrap();
            exe
        };
        let good = b"out made by a newer java".to_vec();
        let java8 = fake_java("8", b"out made by java 8", &["lib", "rt.jar"]);
        let java17 = fake_java("17", &good, &["lib", "modules"]);

        let declared = petalfall_base::fs::sha1_hex(&root.join(r"jdk-17\bin\made.bin"))
            .await
            .unwrap();
        let sided = serde_json::json!({ "client": format!("'{declared}'"), "server": format!("'{declared}'") });
        let profile = serde_json::json!({
            "version": "test-forge-1.0",
            "minecraft": "test",
            "json": "/version.json",
            "data": { "OUT_SHA": sided },
            "processors": [{
                "jar": "test:proc:1",
                "classpath": [],
                "args": [],
                "outputs": { "[test:out:1]": "{OUT_SHA}" },
            }],
            "libraries": []
        });
        let version = serde_json::json!({
            "id": "test-forge-1.0", "inheritsFrom": "test", "libraries": []
        });
        let mut installer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in [("install_profile.json", profile), ("version.json", version)] {
            installer.start_file(name, stored).unwrap();
            installer.write_all(body.to_string().as_bytes()).unwrap();
        }
        let installer = installer.finish().unwrap().into_inner();

        // 官方地址用解析不了的域名，经源计划落到 mock：接线断了也连不到真实网络。
        let server = MockServer::start().await;
        let base = "https://meta.invalid";
        for (route, body) in [
            (
                "/manifest.json".to_owned(),
                format!(
                    r#"{{"latest":{{"release":"test","snapshot":"test"}},
                        "versions":[{{"id":"test","type":"release","url":"{base}/test.json",
                        "time":"t","releaseTime":"t"}}]}}"#
                )
                .into_bytes(),
            ),
            (
                "/test.json".to_owned(),
                br#"{"id":"test","type":"release","mainClass":"net.minecraft.client.main.Main",
                    "javaVersion":{"component":"jre-legacy","majorVersion":8}}"#
                    .to_vec(),
            ),
            (
                format!(
                    "/net/minecraftforge/forge/test-{RERUN_FORGE}/forge-test-{RERUN_FORGE}-installer.jar"
                ),
                installer,
            ),
        ] {
            Mock::given(method("GET"))
                .and(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(&server)
                .await;
        }

        let config = PetalfallConfig {
            default_java: Some(java8.clone()),
            extra_java_paths: vec![java8, java17.clone()],
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), game)
            .with_manifest_url(format!("{base}/manifest.json"))
            .with_source_routes(
                std::sync::Arc::new(crate::sources::tests::Routes {
                    official: server.uri(),
                    mirror: server.uri(),
                }),
                std::time::Duration::from_secs(600),
                std::time::Duration::from_secs(2),
            );
        let seeded = petalfall
            .detect_java_with(&JavaEnv::for_test(
                |exe: &Path| {
                    let home = exe.parent().and_then(Path::parent).and_then(Path::file_name);
                    if home == Some(std::ffi::OsStr::new("jdk-8")) {
                        Ok("java version \"1.8.0_51\"\nJava HotSpot(TM) 64-Bit Server VM (build 25.51-b03, mixed mode)\n".to_owned())
                    } else if home == Some(std::ffi::OsStr::new("jdk-17")) {
                        Ok("openjdk version \"17.0.8\" 2023-07-18\nOpenJDK 64-Bit Server VM (build 17.0.8+7-LTS, mixed mode)\n".to_owned())
                    } else {
                        panic!("夹具里没有 {}", exe.display())
                    }
                },
                String::new(),
            ))
            .await
            .unwrap();
        assert_eq!(
            seeded
                .iter()
                .map(|java| (java.version.major, java.is_complete()))
                .collect::<Vec<_>>(),
            vec![(8, true), (17, true)]
        );

        (
            RerunFixture {
                _tmp: tmp,
                _server: server,
                root,
                java17,
                output,
                good,
            },
            petalfall,
        )
    }

    #[cfg(windows)]
    impl RerunFixture {
        /// 先用 Java 8 跑、对不上，换本机的 Java 17 重跑后产物对得上；阶段文字先说原因、再说换成了哪个 Java，
        /// 「使用设置里指定的 Java」只在游戏取 Java 时出现那一次。
        fn assert_rerun_with_java_17(
            &self,
            rx: &mut tokio::sync::mpsc::UnboundedReceiver<CoreEvent>,
        ) {
            assert_eq!(std::fs::read(&self.output).unwrap(), self.good);
            let runs = std::fs::read_to_string(self.root.join("java-runs.log")).unwrap();
            assert_eq!(
                runs.lines().map(str::trim).collect::<Vec<_>>(),
                ["java-8", "java-17"]
            );
            let stages = stage_texts(rx);
            let reason = stages
                .iter()
                .position(|text| text == "安装器生成的文件与声明的不一致，将更换 Java 重试")
                .unwrap_or_else(|| panic!("应先说明为什么换 Java：{stages:?}"));
            assert_eq!(
                stages.get(reason + 1),
                Some(&format!("改用 Java 17（{}）重试", self.java17.display())),
                "{stages:?}"
            );
            assert_eq!(
                stages
                    .iter()
                    .filter(|text| text.contains("设置里指定的"))
                    .count(),
                1,
                "{stages:?}"
            );
        }
    }

    /// 传统布局装 Forge：游戏要求 Java 8 时安装器带上了备用 Java，产物对不上就换本机的 Java 17 重跑、装上。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_legacy_forge_install_reruns_a_mismatched_processor_with_java_17() {
        let (f, petalfall) = rerun_fixture().await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let outcome = petalfall
            .install(
                "test",
                Some(LoaderChoice::Forge),
                Some(RERUN_FORGE),
                Some(&tx),
            )
            .await
            .unwrap();
        drop(tx);

        assert_eq!(
            outcome.loader.map(|loader| loader.id),
            Some("test-forge-1.0".to_owned())
        );
        f.assert_rerun_with_java_17(&mut rx);
    }

    /// 新建 Forge 实例：同样带上备用 Java，产物对不上就换本机的 Java 17 重跑、装上。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_forge_instance_reruns_a_mismatched_processor_with_java_17() {
        let (f, petalfall) = rerun_fixture().await;
        let request = crate::instance_install::InstanceRequest {
            mc_version: "test".to_owned(),
            loader: Some(LoaderChoice::Forge),
            loader_version: Some(RERUN_FORGE.to_owned()),
            use_template: false,
            optifine: None,
        };
        petalfall
            .create_instance_dir("旧版铁砧", &request)
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let outcome = petalfall
            .install_instance("旧版铁砧", &request, Some(&tx))
            .await
            .unwrap();
        drop(tx);

        assert_eq!(
            outcome.loader,
            Some(crate::instance_install::InstalledLoader {
                choice: LoaderChoice::Forge,
                version: RERUN_FORGE.to_owned(),
            })
        );
        f.assert_rerun_with_java_17(&mut rx);
    }

    /// 先用的 Java 与取回的是同一个文件、只是大小写写法不同：照样认作同一个，告诉安装器不必重跑，也不说改用它。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_fallback_java_spelled_in_another_case_is_the_same_java() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let managed_21 = complete_java_home(&root.join("runtime").join("21"));
        let config = PetalfallConfig {
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.clone());
        let primary = root.join(r"RUNTIME\21\BIN\JAVA.EXE");
        assert_ne!(primary, managed_21, "按路径比是两个");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let fetch = petalfall
            .processor_fallback_java(8, &primary, Some(&tx), only_managed_21_env())
            .unwrap();
        let outcome = fetch().await;

        assert!(
            matches!(outcome, Err(FallbackJavaError::SameJava)),
            "实际：{outcome:?}"
        );
        assert_eq!(
            stage_texts(&mut rx),
            vec!["安装器生成的文件与声明的不一致，将更换 Java 重试"]
        );
    }

    /// 按 Java 根目录的名字作答：名为 `17` 的是 Java 17，名为 `21` 的是 Java 21；识别到别的 Java 就是取法错了。
    fn java_17_or_21_env(runtime_manifest: String) -> JavaEnv {
        JavaEnv::for_test(
            |path: &Path| {
                let home = path
                    .parent()
                    .and_then(Path::parent)
                    .and_then(Path::file_name)
                    .and_then(std::ffi::OsStr::to_str);
                match home {
                    Some("17") => Ok("openjdk version \"17.0.8\" 2023-07-18\nOpenJDK 64-Bit Server VM (build 17.0.8+7-LTS, mixed mode)\n".to_owned()),
                    Some("21") => Ok("openjdk version \"21.0.3\" 2024-04-16\nOpenJDK 64-Bit Server VM (build 21.0.3+9-LTS, mixed mode)\n".to_owned()),
                    _ => panic!("不该识别 {}", path.display()),
                }
            },
            runtime_manifest,
        )
    }

    /// 本机同时有 17 与 21：备用 Java 取 17，不取 21。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_fallback_java_prefers_a_local_17_over_a_local_21() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let managed_17 = complete_java_home(&root.join("runtime").join("17"));
        complete_java_home(&root.join("runtime").join("21"));
        let config = PetalfallConfig {
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let fetch = petalfall
            .processor_fallback_java(
                8,
                &root.join("jdk-8").join("bin").join("java.exe"),
                Some(&tx),
                java_17_or_21_env(String::new()),
            )
            .unwrap();

        assert_eq!(
            fetch().await.unwrap(),
            JavaExecutable {
                path: managed_17.clone(),
                major: Some(17)
            }
        );
        assert_eq!(
            stage_texts(&mut rx),
            vec![
                "安装器生成的文件与声明的不一致，将更换 Java 重试".to_owned(),
                format!("改用 Java 17（{}）重试", managed_17.display())
            ]
        );
    }

    /// 本机 17、21 都没有、开着自动下载：下载 Mojang 的 Java 17 当备用 Java，下好之后才说改用它。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_fallback_java_downloads_java_17_when_neither_is_local() {
        let server = MockServer::start().await;
        let (manifest, java_bytes) = crate::java::tests::mount_runtime(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let config = PetalfallConfig {
            auto_download_java: true,
            ..PetalfallConfig::default()
        };
        let petalfall = Petalfall::for_test(config, root.clone(), root.clone());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let fetch = petalfall
            .processor_fallback_java(
                8,
                &root.join("jdk-8").join("bin").join("java.exe"),
                Some(&tx),
                java_17_or_21_env(manifest),
            )
            .unwrap();

        let install_dir = crate::java::runtime_install_dir(&root, 17);
        let downloaded = petalfall_java::java_exe_in_home(&install_dir);
        assert_eq!(
            fetch().await.unwrap(),
            JavaExecutable {
                path: downloaded.clone(),
                major: Some(17)
            }
        );
        assert_eq!(std::fs::read(&downloaded).unwrap(), java_bytes);
        assert_eq!(
            stage_texts(&mut rx),
            vec![
                "安装器生成的文件与声明的不一致，将更换 Java 重试".to_owned(),
                "本地未找到 Java 17，开始下载 Mojang 运行时".to_owned(),
                format!("开始下载 Java 17 运行时到 {}", install_dir.display()),
                format!("Java 17 运行时安装完成：{}", downloaded.display()),
                format!("改用 Java 17（{}）重试", downloaded.display())
            ]
        );
    }

    /// 设置里固定的那个 Java 17 生成的产物。
    #[cfg(windows)]
    const PINNED_JAVA_17_OUTPUT: &[u8] = b"out made by the pinned java 17";

    /// 在 [`rerun_fixture`] 上改两处：设置里固定的换成那个 Java 17，路径的大小写与识别缓存里记的不同；它生成的产物也与
    /// 安装器声明的不符。游戏要求的仍是 Java 8：处理器先用固定的 Java 17 跑，对不上之后备用 Java 从识别缓存取回的是同一个
    /// 文件的另一种写法。交回夹具、门面与这时应报的正文：结论里是这个 Java 实际的主版本 17，不是游戏要求的 8，也没换 Java。
    #[cfg(windows)]
    async fn pinned_mismatching_java_17() -> (RerunFixture, Petalfall, String) {
        let (f, mut petalfall) = rerun_fixture().await;
        let made = f.root.join(r"jdk-17\bin\made.bin");
        let declared = petalfall_base::fs::sha1_hex(&made).await.unwrap();
        std::fs::write(&made, PINNED_JAVA_17_OUTPUT).unwrap();
        let actual = petalfall_base::fs::sha1_hex(&made).await.unwrap();
        let pinned = f.root.join(r"JDK-17\BIN\JAVA-17.CMD");
        assert_ne!(pinned, f.java17, "按路径比是两个");
        petalfall.set_default_java(Some(pinned.clone()));
        let message = format!(
            "处理器 test:proc:1 使用 Java 17 生成的 out-1.jar 与安装器声明的不符。文件 {}，期望 sha1 {declared}，实际 {actual}。Java 位于 {}",
            f.output.display(),
            pinned.display()
        );
        (f, petalfall, message)
    }

    #[cfg(windows)]
    impl RerunFixture {
        /// 处理器只用固定的 Java 17 跑了一次：备用 Java 取过，认作同一个，没删产物、没重跑，也没说改用它。
        fn assert_ran_only_the_pinned_java(
            &self,
            rx: &mut tokio::sync::mpsc::UnboundedReceiver<CoreEvent>,
        ) {
            assert_eq!(std::fs::read(&self.output).unwrap(), PINNED_JAVA_17_OUTPUT);
            let runs = std::fs::read_to_string(self.root.join("java-runs.log")).unwrap();
            assert_eq!(runs.lines().map(str::trim).collect::<Vec<_>>(), ["java-17"]);
            let stages = stage_texts(rx);
            assert!(
                stages
                    .iter()
                    .any(|text| text == "安装器生成的文件与声明的不一致，将更换 Java 重试"),
                "应去取过备用 Java：{stages:?}"
            );
            assert!(
                !stages.iter().any(|text| text.starts_with("改用")),
                "{stages:?}"
            );
        }
    }

    /// 传统布局装 Forge，设置里固定的是 Java 17、游戏要求的是 Java 8：产物对不上时报错写的是实际所用 Java 的主版本；
    /// 备用 Java 取回的是同一个文件的另一种写法，认作同一个、不重跑，按没换 Java 报。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_legacy_forge_install_names_the_pinned_java_by_its_own_major_and_does_not_rerun_it() {
        let (f, petalfall, message) = pinned_mismatching_java_17().await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let err = petalfall
            .install(
                "test",
                Some(LoaderChoice::Forge),
                Some(RERUN_FORGE),
                Some(&tx),
            )
            .await
            .unwrap_err();
        drop(tx);

        assert_eq!(err.to_string(), message);
        f.assert_ran_only_the_pinned_java(&mut rx);
    }

    /// 新建 Forge 实例：同样写实际所用 Java 的主版本，同一个文件的另一种写法不重跑。
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_forge_instance_names_the_pinned_java_by_its_own_major_and_does_not_rerun_it() {
        let (f, petalfall, message) = pinned_mismatching_java_17().await;
        let request = crate::instance_install::InstanceRequest {
            mc_version: "test".to_owned(),
            loader: Some(LoaderChoice::Forge),
            loader_version: Some(RERUN_FORGE.to_owned()),
            use_template: false,
            optifine: None,
        };
        petalfall
            .create_instance_dir("旧版铁砧", &request)
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let err = petalfall
            .install_instance("旧版铁砧", &request, Some(&tx))
            .await
            .unwrap_err();
        drop(tx);

        assert_eq!(err.to_string(), message);
        f.assert_ran_only_the_pinned_java(&mut rx);
    }
}
