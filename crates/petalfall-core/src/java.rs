//! Java 探测、启动时取 Java 与运行时下载的门面接口。
//!
//! - [`Petalfall::detect_java`]：设置页与首次启动用的全量探测（托管目录 + 手动添加 + 注册表 + JAVA_HOME +
//!   常见目录 + PATH）。
//! - [`Petalfall::inspect_manual_java`]：设置页「添加 Java」识别用户选的 java 可执行文件；记下它由
//!   [`Petalfall::add_extra_java_path`] 写进配置，之后的全量探测把它算作手动添加的来源。
//! - [`Petalfall::resolve_java`]：安装 Forge / NeoForge 时给官方安装器取 Java。只校验最终选中的那一个，
//!   不先跑全量探测：设置里固定了默认 Java 就用它；否则先在上次探测的结果里按主版本挑、再看托管目录里有没有
//!   这个主版本，都没有才全量探测，仍没有且开着自动下载就下一个。启动游戏不走这里：启动的「检查 Java」
//!   阶段（`launch.rs` 的 `plan_java`）调带指纹缓存的 [`Petalfall::detect_java`]，Java 文件没变时每个候选
//!   只剩一次 stat，新装的 Java 也能在下一次启动时被挑中。
//! - [`Petalfall::install_java`]：把 Mojang 运行时下到托管目录 `<数据目录>/runtime/<主版本>`，
//!   文件交给下载池并发下载（换源、进度、取消、已就绪文件按 sha1 跳过）。
//!
//! 识别结果按文件指纹落盘在 `<数据目录>/java-probe-cache.json`：同一个 java 可执行文件没变就不再
//! 拉起 JVM 去问版本，第二次启动取 Java 只剩一次 stat。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use petalfall_base::PathLocks;
use petalfall_download::DownloadTask;
use petalfall_java::{
    DetectScope, DetectSource, InstalledRuntime, JAVA_EXE, JavaInstallation, JavaRunner,
    JavaVersion, ProbeCache, RuntimePlan, SystemSources, current_platform, detect_with,
    java_exe_in_home, managed_runtime_root, offered_version, probe_cached, rank_for_major,
    select_for_major,
};

use crate::error::{CoreError, JavaPathProblem, Result};
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;

/// 探测缓存文件名，位于数据目录下。
const PROBE_CACHE_FILE: &str = "java-probe-cache.json";

/// 托管运行时换新版本时的暂存目录名，位于数据目录下：新版本先整份下载到 `<主版本>/`，换下来的旧版本移到
/// `<主版本>.old-<Unix 毫秒>/` 再删除。不放在 `runtime/` 下：托管目录被当作运行时来源扫描，下载到一半或等着
/// 替换的新版本不能被启动挑中。
pub(crate) const RUNTIME_UPDATE_DIR: &str = "runtime-update";

/// 同一个托管运行时目录同一时刻只许一件事改它。启动时补齐与下载 Java 直接往 `runtime/<主版本>` 里写，「更新 Java」
/// 先下到暂存目录再整份换进来；两边交错时，换目录那一步要么改名失败，要么把补到一半的目录换走。前端的任务队列不会
/// 把 Java 任务与启动排开，只能在这里排队。键是运行时目录，不同数据目录互不相干。
static RUNTIME_TURNS: PathLocks = PathLocks::new();

/// 托管的一个运行时在 Mojang 清单上有新版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaUpdate {
    /// 主版本，也是托管目录名。
    pub major: u32,
    /// 托管目录里此刻那一份，取 `java -version` 给出的版本。
    pub installed: JavaVersion,
    /// 清单上的版本，更新时下载的那一份。
    pub latest: JavaVersion,
}

/// 一次更新托管运行时的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaUpdateOutcome {
    /// 已换上新版本；`from` 是换下来的那一份，原先没有托管运行时或识别不出时为 `None`。
    Updated {
        from: Option<JavaVersion>,
        to: JavaVersion,
    },
    /// 新版本已下载并验证过，旧版本正被进程使用，这次不替换。
    Deferred { to: JavaVersion },
    /// 托管运行时已是清单上的版本，没有改动。
    Current { version: JavaVersion },
}

/// 看某个运行时目录此刻有没有进程在用；生产为 [`runtime_in_use`]，测试注入固定的回答。
pub(crate) type InUseProbe = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// 不带控制台窗口的 Java 启动器文件名。用户在「添加 Java」里选它时按同目录的 java 记下：
/// 启动链路拉起的是 java，显卡偏好也要写给真正拉起的那个文件，同一个 Java 也不该记成两条。
#[cfg(windows)]
const JAVAW_EXE: &str = "javaw.exe";
#[cfg(not(windows))]
const JAVAW_EXE: &str = "javaw";

/// 从手动添加的 Java 列表里移除一项的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedJavaPath {
    /// 列表里有这一项，已移除。
    pub removed: bool,
    /// 全局默认 Java 正是它，已改回按版本自动选择。
    pub default_reset: bool,
}

/// 执行一次 `java -version` 的函数；在阻塞线程池里跨线程调用，故要 `Send + Sync + 'static`。
type SharedRunner = Arc<dyn Fn(&Path) -> petalfall_java::Result<String> + Send + Sync>;

/// 探测环境。生产用 [`Petalfall::java_env`]：真实子进程、扫系统位置、官方运行时清单；
/// 测试注入假运行器、关掉系统位置、把清单指向本地 mock，结果才不随测试机上装了什么 Java 而变。
#[derive(Clone)]
pub(crate) struct JavaEnv {
    runner: SharedRunner,
    system: bool,
    runtime_manifest: String,
}

#[cfg(test)]
impl JavaEnv {
    /// 测试用：识别交给 `runner`，不扫系统位置，运行时清单指向 `runtime_manifest`。
    pub(crate) fn for_test(
        runner: impl Fn(&Path) -> petalfall_java::Result<String> + Send + Sync + 'static,
        runtime_manifest: String,
    ) -> Self {
        Self {
            runner: Arc::new(runner),
            system: false,
            runtime_manifest,
        }
    }
}

impl Petalfall {
    pub(crate) fn java_env(&self) -> JavaEnv {
        JavaEnv {
            runner: Arc::new(petalfall_java::run_java_version),
            system: true,
            runtime_manifest: self.java_runtime_url().to_owned(),
        }
    }

    /// 全量探测本机可用 Java，结果按「托管 > 手动添加 > 注册表 > JAVA_HOME > 常见目录 > PATH」排列。
    ///
    /// 单个坏 Java 不会中断整体扫描（petalfall-java 内部按候选跳过），空列表即「本机没有 Java」。
    /// 缺运行时文件的 Java 照样列出（`missing_files` 非空），由挑选与界面跳过。
    pub async fn detect_java(&self) -> Result<Vec<JavaInstallation>> {
        self.detect_java_with(&self.java_env()).await
    }

    pub(crate) async fn detect_java_with(&self, env: &JavaEnv) -> Result<Vec<JavaInstallation>> {
        let cache = load_probe_cache(self.data_dir()).await;
        let scope = self.detect_scope(env);
        let runner = env.runner.clone();
        let (found, cache) = tokio::task::spawn_blocking(move || {
            let mut cache = cache;
            let found = detect_with(&scope, &mut cache, &*runner);
            (found, cache)
        })
        .await?;
        save_probe_cache(self.data_dir(), &cache).await;
        Ok(found)
    }

    /// 启动与安装器取 Java：返回 `(参与启动前检查的 Java 列表, 选中的 java 可执行文件)`。
    ///
    /// 列表里只有选中的那一个：启动前检查要核对的正是「这次真正要用的 Java」与版本要求是否匹配。
    pub async fn resolve_java(
        &self,
        required_major: u32,
        events: Option<&EventSink>,
    ) -> Result<(Vec<JavaInstallation>, PathBuf)> {
        self.resolve_java_with(required_major, events, &self.java_env())
            .await
    }

    pub(crate) async fn resolve_java_with(
        &self,
        required_major: u32,
        events: Option<&EventSink>,
        env: &JavaEnv,
    ) -> Result<(Vec<JavaInstallation>, PathBuf)> {
        let fixed = self.config().default_java.clone();
        if let Some(picked) = self
            .pick_local_java_with(&[required_major], fixed, env)
            .await?
        {
            emit(
                events,
                CoreEvent::stage(format!(
                    "使用{} Java {}：{}",
                    if picked.fixed {
                        "设置里指定的"
                    } else {
                        "本地"
                    },
                    picked.java.version.major,
                    picked.java.path.display()
                )),
            );
            let path = picked.java.path.clone();
            return Ok((vec![picked.java], path));
        }

        let java = self.download_java_with(required_major, events, env).await?;
        let path = java.path.clone();
        Ok((vec![java], path))
    }

    /// 给安装期的工具（Forge / NeoForge 的处理器）取 Java。工具不是游戏，不受「游戏用哪个 Java」这项设置约束，
    /// 所以不看设置里固定的 Java：本机（上次探测的结果、托管目录、全量探测）按 `local` 的先后找第一个有的，都没有
    /// 才按 `download` 这个主版本走自动下载（关着时报 [`CoreError::NoJava`]）。只校验最终挑中的那一个，不发「使用
    /// 本地 Java」的阶段文字：用它做什么由调用方去说。
    pub(crate) async fn resolve_tool_java_with(
        &self,
        local: &[u32],
        download: u32,
        events: Option<&EventSink>,
        env: &JavaEnv,
    ) -> Result<JavaInstallation> {
        if let Some(picked) = self.pick_local_java_with(local, None, env).await? {
            return Ok(picked.java);
        }
        self.download_java_with(download, events, env).await
    }

    /// 只在本机找、不下载：按 `majors` 的先后逐个交给 [`pick_local_java`]，交回第一个找得到的；`fixed` 是设置里
    /// 固定的 Java，给了就只认它。
    async fn pick_local_java_with(
        &self,
        majors: &[u32],
        fixed: Option<PathBuf>,
        env: &JavaEnv,
    ) -> Result<Option<Picked>> {
        let cache = load_probe_cache(self.data_dir()).await;
        let data_dir = self.data_dir().to_path_buf();
        let majors = majors.to_vec();
        let managed_root = managed_runtime_root(self.data_dir());
        let scope = self.detect_scope(env);
        let runner = env.runner.clone();
        let (found, cache) = tokio::task::spawn_blocking(move || {
            let mut cache = cache;
            let mut found = Ok(None);
            for major in majors {
                let managed_exe = java_exe_in_home(&runtime_install_dir(&data_dir, major));
                found = pick_local_java(
                    major,
                    fixed.as_deref(),
                    &managed_exe,
                    &managed_root,
                    &scope,
                    &mut cache,
                    &*runner,
                );
                // 排在前面的主版本找到了就用它，后面的只是退而求其次；出错也不再往下找。
                if !matches!(found, Ok(None)) {
                    break;
                }
            }
            (found, cache)
        })
        .await?;
        save_probe_cache(self.data_dir(), &cache).await;
        found
    }

    /// 本机没有 `required_major` 时的下一步：关着自动下载报 [`CoreError::NoJava`]，开着就下 Mojang 的运行时并识别它。
    async fn download_java_with(
        &self,
        required_major: u32,
        events: Option<&EventSink>,
        env: &JavaEnv,
    ) -> Result<JavaInstallation> {
        if !self.config().auto_download_java {
            return Err(CoreError::NoJava {
                major: required_major,
            });
        }
        emit(
            events,
            CoreEvent::stage(format!(
                "本地未找到 Java {required_major}，开始下载 Mojang 运行时"
            )),
        );
        let runtime = self
            .install_java_from(required_major, env.runtime_manifest.clone(), events)
            .await?;

        let mut cache = load_probe_cache(self.data_dir()).await;
        let runner = env.runner.clone();
        let exe = runtime.java_executable.clone();
        let (probed, cache) = tokio::task::spawn_blocking(move || {
            let probed = probe_cached(&exe, DetectSource::Managed, &mut cache, &*runner);
            (probed, cache)
        })
        .await?;
        save_probe_cache(self.data_dir(), &cache).await;
        Ok(probed?)
    }

    /// 下载并安装匹配 `required_major` 的 Mojang 运行时到托管目录，返回安装产物。
    ///
    /// 总会走一遍清单（这是「设置里手动补一个运行时」的显式意图），但已就绪的文件按 sha1 跳过，
    /// 重复点击不会整套重下。
    pub async fn install_java(
        &self,
        required_major: u32,
        events: Option<&EventSink>,
    ) -> Result<InstalledRuntime> {
        self.install_java_from(required_major, self.java_runtime_url().to_owned(), events)
            .await
    }

    /// [`install_java`](Self::install_java) 的清单地址可注入内核，供单测指向本地 mock。
    pub(crate) async fn install_java_from(
        &self,
        required_major: u32,
        manifest_url: String,
        events: Option<&EventSink>,
    ) -> Result<InstalledRuntime> {
        let _turn = self.runtime_turn(required_major).await?;
        let install_dir = runtime_install_dir(self.data_dir(), required_major);
        emit(
            events,
            CoreEvent::stage(format!(
                "开始下载 Java {required_major} 运行时到 {}",
                install_dir.display()
            )),
        );
        self.prepare_sources().await?;
        let plan = self
            .java_installer(&manifest_url)
            .plan(required_major, &install_dir)
            .await?;
        self.fetch_runtime(&plan, events).await?;
        emit(
            events,
            CoreEvent::stage(format!(
                "Java {required_major} 运行时安装完成：{}",
                plan.java_executable.display()
            )),
        );
        Ok(plan.installed())
    }

    /// 按计划把运行时的文件下载齐并收尾（建目录、可执行位、链接）。
    async fn fetch_runtime(&self, plan: &RuntimePlan, events: Option<&EventSink>) -> Result<()> {
        let tasks = runtime_download_tasks(plan);
        let report = self
            .download_pool_reporting(events)
            .download_all(tasks, None)
            .await?;
        if let Some(failure) = report.failures.into_iter().next() {
            return Err(failure.error.into());
        }
        plan.finalize().await?;
        Ok(())
    }

    /// 占住 `major` 的托管运行时目录，见 [`RUNTIME_TURNS`]。等的时候响应取消：占着的那一边可能正在下几百兆的运行时。
    pub(crate) async fn runtime_turn(
        &self,
        major: u32,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let slot = RUNTIME_TURNS.slot(&runtime_install_dir(self.data_dir(), major));
        match self.cancel_token() {
            Some(token) => token
                .run_until_cancelled(slot.lock_owned())
                .await
                .ok_or_else(|| petalfall_download::Error::Cancelled.into()),
            None => Ok(slot.lock_owned().await),
        }
    }

    /// 比较托管目录里的各个运行时与 Mojang 清单，列出有新版本的，按主版本排列。没有托管运行时时不联网。
    ///
    /// 取清单前与 [`update_java`](Self::update_java) 一样先确保有未过期的测速结论（有效期内不再测）：只读已有结论时，
    /// 结论一过期这里就按兜底顺序取清单，更新却现测一轮，两边可能落到不同的源；清单滞后的那个源会让更新答「已是
    /// 最新版本」，与这里报的新版本对不上。
    pub async fn check_java_updates(&self) -> Result<Vec<JavaUpdate>> {
        self.check_java_updates_with(&self.java_env()).await
    }

    pub(crate) async fn check_java_updates_with(&self, env: &JavaEnv) -> Result<Vec<JavaUpdate>> {
        let installed = self.managed_runtimes_with(env).await?;
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        self.prepare_sources().await?;
        let manifest = self
            .java_installer(&env.runtime_manifest)
            .fetch_manifest()
            .await?;
        let platform = current_platform();
        Ok(installed
            .into_iter()
            .filter_map(|java| {
                let major = java.version.major;
                let latest = offered_version(&manifest, platform, major)?;
                latest.is_newer_than(&java.version).then_some(JavaUpdate {
                    major,
                    installed: java.version,
                    latest,
                })
            })
            .collect())
    }

    /// 把 `required_major` 的托管运行时换成 Mojang 清单上的版本。
    ///
    /// 新版本先整份下载到 `runtime-update/<主版本>/`，能运行（`java -version` 答得出）且文件齐全后才替换。替换是把
    /// 旧目录移开、新目录移进 `runtime/<主版本>`：路径不变，固定了这个 Java 的实例与显卡偏好照常有效。下载或验证失败时
    /// 旧版本原样留着。旧版本正被进程使用时不替换，返回 [`JavaUpdateOutcome::Deferred`]，已下载的文件留给下一次，
    /// 那时按 sha1 跳过、不再下载。系统里别处装的 Java 不碰。与同一主版本的下载、启动时补齐排队进行（见
    /// [`RUNTIME_TURNS`]）。
    pub async fn update_java(
        &self,
        required_major: u32,
        events: Option<&EventSink>,
    ) -> Result<JavaUpdateOutcome> {
        self.update_java_with(
            required_major,
            events,
            &self.java_env(),
            Arc::new(runtime_in_use),
        )
        .await
    }

    pub(crate) async fn update_java_with(
        &self,
        required_major: u32,
        events: Option<&EventSink>,
        env: &JavaEnv,
        in_use: InUseProbe,
    ) -> Result<JavaUpdateOutcome> {
        let _turn = self.runtime_turn(required_major).await?;
        let home = runtime_install_dir(self.data_dir(), required_major);
        let staging = self.data_dir().join(RUNTIME_UPDATE_DIR);
        let staged = staging.join(required_major.to_string());
        remove_swapped_out(&staging, required_major).await?;
        let installed = self
            .managed_runtime_with(required_major, &home, env)
            .await?;
        self.prepare_sources().await?;
        let plan = self
            .java_installer(&env.runtime_manifest)
            .plan(required_major, &staged)
            .await?;
        if let Some(java) = &installed
            && java.is_complete()
            && !plan.version.is_newer_than(&java.version)
        {
            // 推迟替换之后托管目录已是这一版（启动时补齐过）：留着的那份用不上了
            remove_leftover(&staged).await;
            return Ok(JavaUpdateOutcome::Current {
                version: java.version.clone(),
            });
        }
        emit(
            events,
            CoreEvent::stage(format!(
                "开始下载 Java {required_major} 的新版本 {}",
                plan.version.short()
            )),
        );
        self.fetch_runtime(&plan, events).await?;
        verify_runtime(&plan.java_executable, env).await?;

        let old = staging.join(format!(
            "{required_major}.old-{}",
            crate::instance_install::now_millis()
        ));
        let swapped = {
            let (home, old) = (home.clone(), old.clone());
            tokio::task::spawn_blocking(move || swap_runtime(&home, &staged, &old, &*in_use))
                .await??
        };
        let to = plan.version.clone();
        if !swapped {
            emit(
                events,
                CoreEvent::stage(format!(
                    "Java {required_major} 正在使用中，新版本 {} 已下载，下次更新时替换",
                    to.short()
                )),
            );
            return Ok(JavaUpdateOutcome::Deferred { to });
        }
        remove_leftover(&old).await;
        emit(
            events,
            CoreEvent::stage(format!(
                "Java {required_major} 已更新到 {}：{}",
                to.short(),
                home.display()
            )),
        );
        Ok(JavaUpdateOutcome::Updated {
            from: installed.map(|java| java.version),
            to,
        })
    }

    /// 托管目录里以主版本命名、识别得出的各个运行时，按主版本排列。
    async fn managed_runtimes_with(&self, env: &JavaEnv) -> Result<Vec<JavaInstallation>> {
        let root = managed_runtime_root(self.data_dir());
        let cache = load_probe_cache(self.data_dir()).await;
        let runner = env.runner.clone();
        let (found, cache) = tokio::task::spawn_blocking(move || {
            let mut cache = cache;
            let found = managed_runtimes(&root, &mut cache, &*runner);
            (found, cache)
        })
        .await?;
        save_probe_cache(self.data_dir(), &cache).await;
        found
    }

    /// `home` 里的托管运行时；没有、识别不了或主版本与目录名不符时为 `None`，更新时整份换掉它。
    async fn managed_runtime_with(
        &self,
        required_major: u32,
        home: &Path,
        env: &JavaEnv,
    ) -> Result<Option<JavaInstallation>> {
        let exe = java_exe_in_home(home);
        if !exe.is_file() {
            return Ok(None);
        }
        let cache = load_probe_cache(self.data_dir()).await;
        let runner = env.runner.clone();
        let (probed, cache) = tokio::task::spawn_blocking(move || {
            let mut cache = cache;
            let probed = probe_cached(&exe, DetectSource::Managed, &mut cache, &*runner);
            (probed, cache)
        })
        .await?;
        save_probe_cache(self.data_dir(), &cache).await;
        Ok(match probed {
            Ok(java) if java.version.major == required_major => Some(java),
            Ok(java) => {
                tracing::warn!(path = %java.path.display(), found = java.version.major, required_major, "托管目录里的运行时主版本与目录名不符，更新时整份替换");
                None
            }
            Err(err) => {
                tracing::warn!(home = %home.display(), error = %err, "托管运行时识别失败，更新时整份替换");
                None
            }
        })
    }

    /// 识别用户在「添加 Java」里选的文件，通过后返回来源为手动添加的安装项。
    ///
    /// 依次检查：绝对路径；文件名是 java 或 javaw（不区分大小写，javaw 换成同目录的 java）；文件存在；
    /// 识别得出版本（`java -version` 最多等 [`petalfall_java::PROBE_TIMEOUT`]，文件没变过时用识别缓存）；
    /// 运行时文件齐全。只识别不记录：写进配置由调用方经 [`Petalfall::add_extra_java_path`] 落盘。
    pub async fn inspect_manual_java(&self, path: &Path) -> Result<JavaInstallation> {
        self.inspect_manual_java_with(path, &self.java_env()).await
    }

    pub(crate) async fn inspect_manual_java_with(
        &self,
        path: &Path,
        env: &JavaEnv,
    ) -> Result<JavaInstallation> {
        let invalid = |path: &Path, reason| CoreError::JavaPathInvalid {
            path: path.to_path_buf(),
            reason,
            source: None,
        };
        if !path.is_absolute() {
            return Err(invalid(path, JavaPathProblem::NotAbsolute));
        }
        let Some(exe) = manual_java_exe(path) else {
            return Err(invalid(path, JavaPathProblem::NotJavaExecutable));
        };
        match tokio::fs::metadata(&exe).await {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => return Err(invalid(&exe, JavaPathProblem::NotFound)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(invalid(&exe, JavaPathProblem::NotFound));
            }
            Err(source) => {
                return Err(petalfall_base::Error::Io { path: exe, source }.into());
            }
        }

        let cache = load_probe_cache(self.data_dir()).await;
        let runner = env.runner.clone();
        let probe_exe = exe.clone();
        let (probed, cache) = tokio::task::spawn_blocking(move || {
            let mut cache = cache;
            let probed = probe_cached(&probe_exe, DetectSource::Manual, &mut cache, &*runner);
            (probed, cache)
        })
        .await?;
        save_probe_cache(self.data_dir(), &cache).await;
        let java = probed.map_err(|err| CoreError::JavaPathInvalid {
            path: exe.clone(),
            reason: match err {
                petalfall_java::Error::JavaProbeTimeout { .. } => JavaPathProblem::ProbeTimeout,
                _ => JavaPathProblem::ProbeFailed,
            },
            source: Some(err),
        })?;
        if !java.is_complete() {
            return Err(CoreError::JavaRuntimeIncomplete {
                path: exe,
                missing: java.missing_files,
            });
        }
        Ok(java)
    }

    /// 把手动添加的 java 可执行文件记进配置；按路径不区分大小写去重，已在列表里时返回 `false`。
    /// 落盘仍需调用 [`Petalfall::save_config`]。
    pub fn add_extra_java_path(&mut self, exe: PathBuf) -> bool {
        let paths = &mut self.config_mut().extra_java_paths;
        if paths.iter().any(|known| same_path(known, &exe)) {
            return false;
        }
        paths.push(exe);
        true
    }

    /// 从手动添加的列表里移除这一项（只删记录，不动磁盘文件）。全局默认 Java 正是它时一并改回按版本
    /// 自动选择：留着一个用户刚移除的固定 Java，下次启动会被当成指定的 Java 去用。
    /// 落盘仍需调用 [`Petalfall::save_config`]。
    pub fn remove_extra_java_path(&mut self, exe: &Path) -> RemovedJavaPath {
        let config = self.config_mut();
        let before = config.extra_java_paths.len();
        config
            .extra_java_paths
            .retain(|known| !same_path(known, exe));
        let removed = config.extra_java_paths.len() != before;
        let default_reset = removed
            && config
                .default_java
                .as_deref()
                .is_some_and(|default| same_path(default, exe));
        if default_reset {
            config.default_java = None;
        }
        RemovedJavaPath {
            removed,
            default_reset,
        }
    }

    fn detect_scope(&self, env: &JavaEnv) -> DetectScope {
        DetectScope {
            managed_root: Some(managed_runtime_root(self.data_dir())),
            manual: self.config().extra_java_paths.clone(),
            system: env.system.then(SystemSources::from_env),
        }
    }
}

/// 用户选的文件规范成要记下的 java 可执行文件：java 原样，javaw 换成同目录的 java；别的文件为 `None`。
fn manual_java_exe(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if name.eq_ignore_ascii_case(JAVA_EXE) {
        Some(path.to_path_buf())
    } else if name.eq_ignore_ascii_case(JAVAW_EXE) {
        Some(path.with_file_name(JAVA_EXE))
    } else {
        None
    }
}

/// Windows 路径不区分大小写：同一个 Java 换了大小写也是同一条记录。
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// 本地挑到的 Java，`fixed` 表示来自设置里的固定默认 Java。
struct Picked {
    java: JavaInstallation,
    fixed: bool,
}

/// 按优先级在本地找 Java，全程同步（在阻塞线程池里跑）。
///
/// 固定默认 Java 识别失败直接报错：用户明确指定了它，静默换一个别的就是在违背设置。
/// 其余几步找不到都只是「本地没有」，返回 `Ok(None)` 交给自动下载。
fn pick_local_java(
    required_major: u32,
    fixed: Option<&Path>,
    managed_exe: &Path,
    managed_root: &Path,
    scope: &DetectScope,
    cache: &mut ProbeCache,
    runner: &petalfall_java::JavaRunner<'_>,
) -> Result<Option<Picked>> {
    if let Some(path) = fixed {
        let source = if path.starts_with(managed_root) {
            DetectSource::Managed
        } else {
            DetectSource::CommonDir
        };
        let java = probe_cached(path, source, cache, runner)?;
        // 不完整也照用：用户明确指定了它，缺的文件未必影响启动，真起不来时启动失败会说明。
        if !java.is_complete() {
            tracing::warn!(path = %path.display(), missing = ?java.missing_files, "设置里指定的 Java 缺少运行时文件，可能没装完整");
        }
        return Ok(Some(Picked { java, fixed: true }));
    }

    // 上次探测的结果里按主版本从好到差逐个校验：文件没变只是一次 stat，被删了就试下一个。
    // 完整性每次现查：缓存里的那个 Java 之后被删掉了运行时文件，也不该再被自动选中。
    let known = cache.installations();
    for candidate in rank_for_major(&known, required_major) {
        match probe_cached(&candidate.path, candidate.source, cache, runner) {
            Ok(java) if java.version.major == required_major && java.is_complete() => {
                return Ok(Some(Picked { java, fixed: false }));
            }
            Ok(_) => {}
            Err(err) => {
                tracing::debug!(path = %candidate.path.display(), error = %err, "缓存里的 Java 已不可用");
            }
        }
    }

    if managed_exe.is_file() {
        match probe_cached(managed_exe, DetectSource::Managed, cache, runner) {
            Ok(java) if java.version.major == required_major && java.is_complete() => {
                return Ok(Some(Picked { java, fixed: false }));
            }
            // 托管运行时缺文件时交给自动下载：已就绪的文件按 sha1 跳过，重下一遍就是补齐。
            Ok(java) if java.version.major == required_major => tracing::warn!(
                path = %managed_exe.display(),
                missing = ?java.missing_files,
                "托管运行时缺少运行时文件，交给自动下载补齐"
            ),
            Ok(java) => tracing::warn!(
                path = %managed_exe.display(),
                found = java.version.major,
                required_major,
                "托管目录里的运行时主版本与目录名不符"
            ),
            Err(err) => {
                tracing::warn!(path = %managed_exe.display(), error = %err, "托管运行时识别失败")
            }
        }
    }

    let all = detect_with(scope, cache, runner);
    Ok(select_for_major(&all, required_major).map(|java| Picked {
        java: java.clone(),
        fixed: false,
    }))
}

/// 托管 Java 运行时的安装目录：`<数据目录>/runtime/<主版本>`。
pub(crate) fn runtime_install_dir(data_dir: &Path, required_major: u32) -> PathBuf {
    managed_runtime_root(data_dir).join(required_major.to_string())
}

/// 托管目录下以主版本命名的子目录逐个识别，按主版本排列。识别不了或主版本与目录名不符的跳过、记一条告警：
/// 它们在启动时由自动下载补齐（见 [`pick_local_java`]），检查更新不替它们报错。
fn managed_runtimes(
    root: &Path,
    cache: &mut ProbeCache,
    runner: &JavaRunner<'_>,
) -> Result<Vec<JavaInstallation>> {
    let io = |source| petalfall_base::Error::Io {
        path: root.to_path_buf(),
        source,
    };
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(io(source).into()),
    };
    let mut majors = Vec::new();
    for entry in entries {
        let name = entry.map_err(io)?.file_name();
        if let Some(major) = name.to_str().and_then(|name| name.parse::<u32>().ok()) {
            majors.push(major);
        }
    }
    majors.sort_unstable();

    let mut found = Vec::new();
    for major in majors {
        let exe = java_exe_in_home(&root.join(major.to_string()));
        if !exe.is_file() {
            continue;
        }
        match probe_cached(&exe, DetectSource::Managed, cache, runner) {
            Ok(java) if java.version.major == major => found.push(java),
            Ok(java) => tracing::warn!(
                path = %exe.display(),
                found = java.version.major,
                major,
                "托管目录里的运行时主版本与目录名不符，不检查更新"
            ),
            Err(err) => {
                tracing::warn!(path = %exe.display(), error = %err, "托管运行时识别失败，不检查更新")
            }
        }
    }
    Ok(found)
}

/// 新下载的运行时能运行、文件齐全才算就位。识别不经识别缓存：暂存目录不是运行时来源，不能记进去被启动挑中。
async fn verify_runtime(exe: &Path, env: &JavaEnv) -> Result<JavaInstallation> {
    let runner = env.runner.clone();
    let probe_exe = exe.to_path_buf();
    let java = tokio::task::spawn_blocking(move || {
        probe_cached(
            &probe_exe,
            DetectSource::Managed,
            &mut ProbeCache::default(),
            &*runner,
        )
    })
    .await??;
    if !java.is_complete() {
        return Err(CoreError::JavaRuntimeIncomplete {
            path: java.path,
            missing: java.missing_files,
        });
    }
    Ok(java)
}

/// 用 `staged` 换下 `home`，旧的那份移到 `old`；`home` 正被进程使用时什么都不动，返回 `false`。
///
/// 查占用与两次改名在同一个阻塞任务里紧挨着做，留给新进程从旧目录启动的空当只有几毫秒。新目录移不进去时把旧目录
/// 移回原处，托管目录不会空着。
fn swap_runtime(
    home: &Path,
    staged: &Path,
    old: &Path,
    in_use: &(dyn Fn(&Path) -> bool + Send + Sync),
) -> Result<bool> {
    let io = |path: &Path, source| -> CoreError {
        petalfall_base::Error::Io {
            path: path.to_path_buf(),
            source,
        }
        .into()
    };
    let had_old = home.exists();
    if had_old {
        if in_use(home) {
            return Ok(false);
        }
        std::fs::rename(home, old).map_err(|source| io(home, source))?;
    } else if let Some(root) = home.parent() {
        std::fs::create_dir_all(root).map_err(|source| io(root, source))?;
    }
    if let Err(source) = std::fs::rename(staged, home) {
        if had_old && let Err(back) = std::fs::rename(old, home) {
            tracing::error!(old = %old.display(), home = %home.display(), error = %back, "新版本没能移入托管目录，旧版本也没能移回");
        }
        return Err(io(staged, source));
    }
    Ok(true)
}

/// 删掉此前换下来、当时没删成的 `<主版本>.old-*`：删到一半落樱被关掉或文件被占着时会留下来，暂存目录里的新版本
/// 下次照样续上，换下来的旧版本却没有别处会再去删，不清就一直占着一整份运行时的空间。
async fn remove_swapped_out(staging: &Path, required_major: u32) -> Result<()> {
    let io = |source| -> CoreError {
        petalfall_base::Error::Io {
            path: staging.to_path_buf(),
            source,
        }
        .into()
    };
    let mut entries = match tokio::fs::read_dir(staging).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(io(source)),
    };
    let prefix = format!("{required_major}.old-");
    while let Some(entry) = entries.next_entry().await.map_err(io)? {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&prefix))
        {
            remove_leftover(&entry.path()).await;
        }
    }
    Ok(())
}

/// 删掉用不上的运行时目录（换下来的旧版本、过时的暂存）。删不掉只记告警：它不在托管目录里，不会被当成运行时，
/// 下次更新同一个主版本时再删。
async fn remove_leftover(dir: &Path) {
    match tokio::fs::remove_dir_all(dir).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(dir = %dir.display(), error = %err, "无法删除用不上的 Java 运行时目录")
        }
    }
}

/// 是否有进程正从 `home` 下的可执行文件运行：落樱启动的游戏、安装加载器时跑的处理器，或落樱之外的程序。
/// 换掉正被使用的运行时，那个 JVM 之后按需加载的类库与 DLL 就找不到了。
fn runtime_in_use(home: &Path) -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let home = lowercase_path(home);
    system
        .processes()
        .values()
        .filter_map(|process| process.exe())
        .any(|exe| lowercase_path(exe).starts_with(&home))
}

/// Windows 路径不区分大小写：按小写后的各段比较，`runtime\21` 不会被当成 `runtime\210` 的前缀。
fn lowercase_path(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

/// 运行时计划里的文件换成下载池的任务（带 sha1 与已知大小）。设置里手动安装与启动时自动下载
/// 共用这一份：两条路径的并发、换源与进度应当完全一样。
pub(crate) fn runtime_download_tasks(plan: &RuntimePlan) -> Vec<DownloadTask> {
    plan.files
        .iter()
        .map(|file| {
            let task = DownloadTask::new(&file.url, &file.path).with_sha1(&file.sha1);
            match file.size {
                Some(size) => task.with_size(size),
                None => task,
            }
        })
        .collect()
}

/// 探测缓存是派生数据：缺失从空开始；损坏记一条告警后丢弃，下次探测会重建。
async fn load_probe_cache(data_dir: &Path) -> ProbeCache {
    let path = data_dir.join(PROBE_CACHE_FILE);
    match tokio::fs::read(&path).await {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(cache) => cache,
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "Java 探测缓存损坏，已丢弃重建");
                ProbeCache::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ProbeCache::default(),
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "读不了 Java 探测缓存，本次全部重新识别");
            ProbeCache::default()
        }
    }
}

/// 缓存写不进去只记告警：探测结果已经在手，丢了缓存只是下次多拉起几个 JVM。
async fn save_probe_cache(data_dir: &Path, cache: &ProbeCache) {
    let path = data_dir.join(PROBE_CACHE_FILE);
    match serde_json::to_vec(cache) {
        Ok(bytes) => {
            if let Err(err) = petalfall_base::fs::atomic_write(&path, &bytes).await {
                tracing::warn!(path = %path.display(), error = %err, "Java 探测缓存写盘失败");
            }
        }
        Err(err) => tracing::warn!(error = %err, "序列化 Java 探测缓存失败"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use sha1::{Digest, Sha1};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::mpsc;
    use wiremock::matchers::{method, path as match_path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const OPENJDK_17: &str = "openjdk version \"17.0.8\" 2023-07-18\n\
        OpenJDK 64-Bit Server VM Microsoft-8035246 (build 17.0.8+7-LTS, mixed mode)\n";
    const RELEASE_BODY: &[u8] = b"JAVA_VERSION=\"17.0.8\"\n";
    const MODULES_BODY: &[u8] = b"fake modules image";
    const JAVA_17_0_8: &[u8] = b"MZ-fake-managed-java";

    fn sha1_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha1::new();
        hasher.update(bytes);
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    async fn mount_get(server: &MockServer, p: &str, body: Vec<u8>) {
        Mock::given(method("GET"))
            .and(match_path(p))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(server)
            .await;
    }

    /// 在 mock 上挂好一个 17 运行时（java 可执行文件、release、lib/modules，与 Mojang 运行时的根目录一样
    /// 齐全），返回清单地址与 java 可执行文件的内容。
    pub(crate) async fn mount_runtime(server: &MockServer) -> (String, Vec<u8>) {
        mount_runtime_version(server, "17.0.8", RELEASE_BODY, JAVA_17_0_8).await
    }

    /// 同 [`mount_runtime`]，清单上的版本名、release 与 java 可执行文件的内容由调用方给。
    async fn mount_runtime_version(
        server: &MockServer,
        version: &str,
        release: &[u8],
        java: &[u8],
    ) -> (String, Vec<u8>) {
        let base = server.uri();
        let platform = petalfall_java::current_platform();
        let java_bytes = java.to_vec();
        let release_bytes = release.to_vec();
        let modules_bytes = MODULES_BODY.to_vec();
        let exe_rel = format!("bin/{}", petalfall_java::JAVA_EXE);
        let file = |sha: String, size: usize, object: &str, executable: bool| {
            format!(
                r#"{{"type":"file","executable":{executable},"downloads":{{"raw":{{"sha1":"{sha}","size":{size},"url":"{base}/objects/{object}"}}}}}}"#
            )
        };
        let component_manifest = format!(
            r#"{{"files":{{"bin":{{"type":"directory"}},"lib":{{"type":"directory"}},"{exe_rel}":{},"release":{},"lib/modules":{}}}}}"#,
            file(sha1_hex(&java_bytes), java_bytes.len(), "java", true),
            file(
                sha1_hex(&release_bytes),
                release_bytes.len(),
                "release",
                false
            ),
            file(
                sha1_hex(&modules_bytes),
                modules_bytes.len(),
                "modules",
                false
            ),
        );
        let all_json = format!(
            r#"{{"{platform}":{{"java-runtime-gamma":[{{"manifest":{{"sha1":"{}","url":"{}/gamma.json"}},"version":{{"name":"{version}"}}}}]}}}}"#,
            sha1_hex(component_manifest.as_bytes()),
            base,
        );
        mount_get(server, "/all.json", all_json.into_bytes()).await;
        mount_get(server, "/gamma.json", component_manifest.into_bytes()).await;
        mount_get(server, "/objects/java", java_bytes.clone()).await;
        mount_get(server, "/objects/release", release_bytes).await;
        mount_get(server, "/objects/modules", modules_bytes).await;
        (format!("{base}/all.json"), java_bytes)
    }

    async fn requests_to(server: &MockServer, p: &str) -> usize {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == p)
            .count()
    }

    fn counting_env(calls: Arc<AtomicUsize>, manifest: String) -> JavaEnv {
        JavaEnv {
            runner: Arc::new(move |_path: &Path| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(OPENJDK_17.to_owned())
            }),
            system: false,
            runtime_manifest: manifest,
        }
    }

    fn petalfall_with(config: PetalfallConfig, data_dir: &Path) -> Petalfall {
        Petalfall::for_test(config, data_dir.to_path_buf(), data_dir.join(".minecraft"))
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"stub").unwrap();
    }

    #[test]
    fn runtime_install_dir_is_under_managed_root() {
        assert_eq!(
            runtime_install_dir(Path::new("D:/data"), 17),
            Path::new("D:/data").join("runtime").join("17")
        );
        assert_eq!(
            runtime_install_dir(Path::new("/opt/x"), 8),
            Path::new("/opt/x").join("runtime").join("8")
        );
    }

    /// 托管目录里的运行时被探测到；第二次探测命中落盘的缓存，不再拉起 JVM。
    #[tokio::test]
    async fn detect_java_finds_managed_runtime_and_reuses_cache_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let exe = java_exe_in_home(&runtime_install_dir(dir.path(), 17));
        touch(&exe);
        let calls = Arc::new(AtomicUsize::new(0));
        let env = counting_env(calls.clone(), String::new());
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());

        let found = petalfall.detect_java_with(&env).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, exe);
        assert_eq!(found[0].source, DetectSource::Managed);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(dir.path().join(PROBE_CACHE_FILE).is_file());

        let again = petalfall.detect_java_with(&env).await.unwrap();
        assert_eq!(again, found);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "文件没变，第二次探测不应再跑 java -version"
        );
    }

    /// 第一次启动缺 Java 时下载；第二次启动不再下载、也不再拉起 JVM；缓存丢了也认得托管目录里的运行时。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_launch_reuses_downloaded_runtime_without_downloading() {
        let server = MockServer::start().await;
        let (manifest, java_bytes) = mount_runtime(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let env = counting_env(calls.clone(), manifest);
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        let expected = java_exe_in_home(&runtime_install_dir(dir.path(), 17));

        let (list, path) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(path, expected);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].source, DetectSource::Managed);
        assert_eq!(std::fs::read(&expected).unwrap(), java_bytes);
        assert_eq!(requests_to(&server, "/objects/java").await, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let (_, second) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(second, expected);
        assert_eq!(
            requests_to(&server, "/objects/java").await,
            1,
            "第二次启动不应再下载"
        );
        assert_eq!(
            requests_to(&server, "/all.json").await,
            1,
            "第二次启动连清单都不该拉"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1, "命中缓存不拉起 JVM");

        std::fs::remove_file(dir.path().join(PROBE_CACHE_FILE)).unwrap();
        let (_, third) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(third, expected);
        assert_eq!(requests_to(&server, "/objects/java").await, 1);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "缓存没了就识别托管目录里的那一个"
        );
    }

    #[tokio::test]
    async fn missing_java_without_auto_download_is_no_java() {
        let dir = tempfile::tempdir().unwrap();
        let config = PetalfallConfig {
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = petalfall_with(config, dir.path());
        let env = counting_env(Arc::new(AtomicUsize::new(0)), String::new());
        let err = petalfall
            .resolve_java_with(21, None, &env)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::NoJava { major: 21 }),
            "实际：{err:?}"
        );
    }

    /// 固定了默认 Java 就只用它（即便托管目录里有匹配的运行时）；它不见了就报错，不悄悄换一个。
    #[tokio::test]
    async fn fixed_default_java_wins_and_fails_loudly_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        touch(&java_exe_in_home(&runtime_install_dir(dir.path(), 17)));
        let fixed = dir
            .path()
            .join("jdk")
            .join("bin")
            .join(petalfall_java::JAVA_EXE);
        touch(&fixed);
        let config = PetalfallConfig {
            default_java: Some(fixed.clone()),
            ..PetalfallConfig::default()
        };
        let petalfall = petalfall_with(config, dir.path());
        let env = counting_env(Arc::new(AtomicUsize::new(0)), String::new());

        let (list, path) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(path, fixed);
        assert_eq!(
            list.iter().map(|j| &j.path).collect::<Vec<_>>(),
            vec![&fixed]
        );

        std::fs::remove_file(&fixed).unwrap();
        let err = petalfall
            .resolve_java_with(17, None, &env)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CoreError::Java(petalfall_java::Error::JavaExec { path, .. }) if path == &fixed),
            "实际：{err:?}"
        );
    }

    /// 旧配置里固定的 Java 写着混合分隔符：取 Java 交出去的（启动拉起、独显偏好的值名都用它）与
    /// 界面传回来的规整路径是同一条，移除时默认 Java 跟着改回自动。
    #[cfg(windows)]
    #[tokio::test]
    async fn mixed_separators_in_an_old_config_are_settled_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir
            .path()
            .join("中文 目录")
            .join("bin")
            .join(petalfall_java::JAVA_EXE);
        touch(&exe);
        let expected = exe.to_str().unwrap().replace('/', "\\");
        let mixed = format!(
            "{}/bin\\{}",
            dir.path()
                .join("中文 目录")
                .to_str()
                .unwrap()
                .replace('\\', "/"),
            petalfall_java::JAVA_EXE
        );
        let file = dir.path().join("config.json");
        tokio::fs::write(
            &file,
            serde_json::to_vec(&serde_json::json!({
                "default_java": mixed,
                "extra_java_paths": [mixed],
            }))
            .unwrap(),
        )
        .await
        .unwrap();
        let config = crate::config::ConfigStore::at(&file).load().await.unwrap();
        let mut petalfall = petalfall_with(config, dir.path());
        let env = counting_env(Arc::new(AtomicUsize::new(0)), String::new());

        let (_, path) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(path.to_str(), Some(expected.as_str()));

        assert_eq!(
            petalfall.remove_extra_java_path(Path::new(&expected)),
            RemovedJavaPath {
                removed: true,
                default_reset: true,
            }
        );
        assert_eq!(petalfall.config().default_java, None);
    }

    /// 安装走下载池：文件落到托管目录、发出带总数的下载进度与带产物路径的完成阶段。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn install_java_downloads_through_pool_and_reports_progress() {
        let server = MockServer::start().await;
        let (manifest, java_bytes) = mount_runtime(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());

        let (tx, mut rx) = mpsc::unbounded_channel();
        let installed = petalfall
            .install_java_from(17, manifest.clone(), Some(&tx))
            .await
            .expect("mock 安装应成功");
        assert_eq!(installed.component, "java-runtime-gamma");
        assert_eq!(installed.version.major, 17);
        let expected_exe = java_exe_in_home(&runtime_install_dir(dir.path(), 17));
        assert_eq!(installed.java_executable, expected_exe);
        assert_eq!(std::fs::read(&expected_exe).unwrap(), java_bytes);

        // 再装一次：清单照拉，文件已就绪不再下载。
        petalfall
            .install_java_from(17, manifest, None)
            .await
            .unwrap();
        assert_eq!(requests_to(&server, "/objects/java").await, 1);
        assert_eq!(requests_to(&server, "/all.json").await, 2);

        drop(tx);
        let mut stages = Vec::new();
        let mut last_download = None;
        while let Some(event) = rx.recv().await {
            match event {
                CoreEvent::Stage(message) => stages.push(message),
                CoreEvent::Download(progress) => last_download = Some(progress),
                CoreEvent::Warning(_)
                | CoreEvent::GroupDownload { .. }
                | CoreEvent::Phase { .. }
                | CoreEvent::Source { .. }
                | CoreEvent::Publish(_) => {}
            }
        }
        let progress = last_download.expect("应转发下载进度");
        assert_eq!(progress.total, 3);
        assert_eq!(progress.finished, 3);
        assert_eq!(
            progress.total_bytes,
            Some((java_bytes.len() + RELEASE_BODY.len() + MODULES_BODY.len()) as u64)
        );
        assert!(
            stages
                .iter()
                .any(|m| m.contains("安装完成") && m.contains(petalfall_java::JAVA_EXE)),
            "应发出带产物路径的安装完成阶段事件，实际: {stages:?}"
        );
    }

    /// 在 `dir/name` 下摆一个 Java 根目录：bin 里有 java 与 javaw；`complete` 时再放 release 与 lib/modules。
    fn jdk(dir: &Path, name: &str, complete: bool) -> PathBuf {
        let home = dir.join(name);
        let exe = java_exe_in_home(&home);
        touch(&exe);
        touch(&home.join("bin").join(JAVAW_EXE));
        if complete {
            touch(&home.join("release"));
            touch(&home.join("lib").join("modules"));
        }
        exe
    }

    /// 记下每次识别的路径，按给定的结果作答。
    fn recording_env(
        seen: Arc<std::sync::Mutex<Vec<PathBuf>>>,
        answer: fn(&Path) -> petalfall_java::Result<String>,
    ) -> JavaEnv {
        JavaEnv {
            runner: Arc::new(move |path: &Path| {
                seen.lock().unwrap().push(path.to_path_buf());
                answer(path)
            }),
            system: false,
            runtime_manifest: String::new(),
        }
    }

    fn answer_17(_path: &Path) -> petalfall_java::Result<String> {
        Ok(OPENJDK_17.to_owned())
    }

    fn reason_of(err: &CoreError) -> (JavaPathProblem, &Path, bool) {
        match err {
            CoreError::JavaPathInvalid {
                path,
                reason,
                source,
            } => (*reason, path.as_path(), source.is_some()),
            other => panic!("应是 JavaPathInvalid，实际：{other:?}"),
        }
    }

    /// 手动添加的路径写进配置后，全量探测把它列出来，来源为手动添加。
    #[tokio::test]
    async fn manual_java_in_config_is_detected_as_manual() {
        let dir = tempfile::tempdir().unwrap();
        let exe = jdk(&dir.path().join("elsewhere"), "jdk-17", true);
        let mut petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        assert!(petalfall.add_extra_java_path(exe.clone()));
        let env = counting_env(Arc::new(AtomicUsize::new(0)), String::new());

        let found = petalfall.detect_java_with(&env).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, exe);
        assert_eq!(found[0].source, DetectSource::Manual);
        assert_eq!(found[0].version.major, 17);
        assert!(found[0].is_complete(), "{:?}", found[0].missing_files);

        // 不在配置里就不会被探测到（系统位置关着）。
        let bare = petalfall_with(PetalfallConfig::default(), dir.path());
        assert!(bare.detect_java_with(&env).await.unwrap().is_empty());
    }

    /// 选 javaw 时按同目录的 java 识别与返回；文件名不区分大小写。
    #[tokio::test]
    async fn inspect_manual_java_records_java_for_javaw() {
        let dir = tempfile::tempdir().unwrap();
        let exe = jdk(dir.path(), "jdk-17.0.8", true);
        let javaw = exe.with_file_name(JAVAW_EXE.to_uppercase());
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let env = recording_env(seen.clone(), answer_17);

        let java = petalfall
            .inspect_manual_java_with(&javaw, &env)
            .await
            .unwrap();
        assert_eq!(java.path, exe);
        assert_eq!(java.source, DetectSource::Manual);
        assert_eq!(java.version.major, 17);
        assert!(java.missing_files.is_empty());
        assert_eq!(
            *seen.lock().unwrap(),
            vec![exe.clone()],
            "识别的是 java 不是 javaw"
        );
        assert!(
            petalfall.config().extra_java_paths.is_empty(),
            "识别不写配置，记下由调用方落盘"
        );
    }

    #[tokio::test]
    async fn inspect_manual_java_reports_each_problem() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let env = recording_env(seen.clone(), answer_17);

        let relative = Path::new("jdk").join("bin").join(JAVA_EXE);
        let err = petalfall
            .inspect_manual_java_with(&relative, &env)
            .await
            .unwrap_err();
        assert_eq!(
            reason_of(&err),
            (JavaPathProblem::NotAbsolute, relative.as_path(), false)
        );

        let notes = dir.path().join("notes.txt");
        touch(&notes);
        let err = petalfall
            .inspect_manual_java_with(&notes, &env)
            .await
            .unwrap_err();
        assert_eq!(
            reason_of(&err),
            (JavaPathProblem::NotJavaExecutable, notes.as_path(), false)
        );
        let shell = dir.path().join("bin").join("javac.exe");
        let err = petalfall
            .inspect_manual_java_with(&shell, &env)
            .await
            .unwrap_err();
        assert_eq!(reason_of(&err).0, JavaPathProblem::NotJavaExecutable);

        // 选了 javaw，但旁边没有 java：报的是找不到那个 java。
        let lone_javaw = dir.path().join("lone").join("bin").join(JAVAW_EXE);
        touch(&lone_javaw);
        let err = petalfall
            .inspect_manual_java_with(&lone_javaw, &env)
            .await
            .unwrap_err();
        let lone_java = lone_javaw.with_file_name(JAVA_EXE);
        assert_eq!(
            reason_of(&err),
            (JavaPathProblem::NotFound, lone_java.as_path(), false)
        );
        // 叫 java.exe 的目录也不是文件。
        let folder = dir.path().join("odd").join(JAVA_EXE);
        std::fs::create_dir_all(&folder).unwrap();
        let err = petalfall
            .inspect_manual_java_with(&folder, &env)
            .await
            .unwrap_err();
        assert_eq!(reason_of(&err).0, JavaPathProblem::NotFound);
        assert!(seen.lock().unwrap().is_empty(), "前几步不通过就不拉起 JVM");

        let garbage = jdk(dir.path(), "garbage", true);
        let env = recording_env(seen.clone(), |_| Ok("not a java at all".to_owned()));
        let err = petalfall
            .inspect_manual_java_with(&garbage, &env)
            .await
            .unwrap_err();
        assert_eq!(
            reason_of(&err),
            (JavaPathProblem::ProbeFailed, garbage.as_path(), true)
        );

        let stuck = jdk(dir.path(), "stuck", true);
        let env = recording_env(seen.clone(), |path| {
            Err(petalfall_java::Error::JavaProbeTimeout {
                path: path.to_path_buf(),
                timeout_secs: petalfall_java::PROBE_TIMEOUT.as_secs(),
            })
        });
        let err = petalfall
            .inspect_manual_java_with(&stuck, &env)
            .await
            .unwrap_err();
        assert_eq!(
            reason_of(&err),
            (JavaPathProblem::ProbeTimeout, stuck.as_path(), true)
        );
        assert!(
            matches!(
                std::error::Error::source(&err)
                    .and_then(|source| source.downcast_ref::<petalfall_java::Error>()),
                Some(petalfall_java::Error::JavaProbeTimeout { .. })
            ),
            "超时的原错误挂在 source 上"
        );

        let broken = jdk(dir.path(), "broken", false);
        let err = petalfall
            .inspect_manual_java_with(&broken, &recording_env(seen, answer_17))
            .await
            .unwrap_err();
        assert!(
            matches!(
                &err,
                CoreError::JavaRuntimeIncomplete { path, missing }
                    if path == &broken && missing == &["release".to_owned(), "lib/modules".to_owned()]
            ),
            "实际：{err:?}"
        );
    }

    #[test]
    fn add_extra_java_path_dedupes_ignoring_case() {
        let dir = tempfile::tempdir().unwrap();
        let mut petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        let exe = PathBuf::from(r"D:\Java\jdk-21\bin\java.exe");
        assert!(petalfall.add_extra_java_path(exe.clone()));
        assert!(!petalfall.add_extra_java_path(exe.clone()));
        assert!(!petalfall.add_extra_java_path(PathBuf::from(r"d:\JAVA\JDK-21\BIN\JAVA.EXE")));
        let other = PathBuf::from(r"E:\zulu8\bin\java.exe");
        assert!(petalfall.add_extra_java_path(other.clone()));
        assert_eq!(petalfall.config().extra_java_paths, vec![exe, other]);
    }

    #[test]
    fn removing_the_default_java_resets_it_to_auto() {
        let dir = tempfile::tempdir().unwrap();
        let exe = PathBuf::from(r"D:\Java\jdk-21\bin\java.exe");
        let other = PathBuf::from(r"E:\zulu8\bin\java.exe");
        let config = PetalfallConfig {
            extra_java_paths: vec![exe.clone(), other.clone()],
            default_java: Some(exe.clone()),
            ..PetalfallConfig::default()
        };
        let mut petalfall = petalfall_with(config, dir.path());

        // 移除的不是默认 Java：默认不动。
        assert_eq!(
            petalfall.remove_extra_java_path(&other),
            RemovedJavaPath {
                removed: true,
                default_reset: false
            }
        );
        assert_eq!(
            petalfall.config().default_java.as_deref(),
            Some(exe.as_path())
        );

        assert_eq!(
            petalfall.remove_extra_java_path(Path::new(r"d:\java\JDK-21\bin\java.exe")),
            RemovedJavaPath {
                removed: true,
                default_reset: true
            }
        );
        assert!(petalfall.config().default_java.is_none());
        assert!(petalfall.config().extra_java_paths.is_empty());

        // 不在列表里：什么都不动，默认 Java 即便同路径也不改。
        petalfall.set_default_java(Some(exe.clone()));
        assert_eq!(
            petalfall.remove_extra_java_path(&exe),
            RemovedJavaPath {
                removed: false,
                default_reset: false
            }
        );
        assert_eq!(
            petalfall.config().default_java.as_deref(),
            Some(exe.as_path())
        );
    }

    /// 托管运行时缺了文件就不再被自动选中，交给自动下载：已就绪的文件按 sha1 跳过，只补缺的那个。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn incomplete_managed_runtime_is_repaired_by_download() {
        let server = MockServer::start().await;
        let (manifest, _) = mount_runtime(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let env = counting_env(Arc::new(AtomicUsize::new(0)), manifest);
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        let home = runtime_install_dir(dir.path(), 17);

        let (list, _) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert!(list[0].is_complete(), "{:?}", list[0].missing_files);
        assert_eq!(requests_to(&server, "/objects/release").await, 1);

        std::fs::remove_file(home.join("release")).unwrap();
        let (list, path) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(path, java_exe_in_home(&home));
        assert!(list[0].is_complete());
        assert_eq!(std::fs::read(home.join("release")).unwrap(), RELEASE_BODY);
        assert_eq!(
            requests_to(&server, "/objects/release").await,
            2,
            "缺的那个重下"
        );
        assert_eq!(
            requests_to(&server, "/objects/java").await,
            1,
            "已就绪的不重下"
        );
        assert_eq!(requests_to(&server, "/objects/modules").await, 1);
    }

    /// 设置里固定的 Java 不完整也照用：用户明确指定了它。
    #[tokio::test]
    async fn incomplete_fixed_default_java_is_still_used() {
        let dir = tempfile::tempdir().unwrap();
        let fixed = jdk(dir.path(), "half-jdk", false);
        let config = PetalfallConfig {
            default_java: Some(fixed.clone()),
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = petalfall_with(config, dir.path());
        let env = counting_env(Arc::new(AtomicUsize::new(0)), String::new());

        let (list, path) = petalfall.resolve_java_with(17, None, &env).await.unwrap();
        assert_eq!(path, fixed);
        assert_eq!(list[0].missing_files, vec!["release", "lib/modules"]);
    }

    const OPENJDK_21: &str = "openjdk version \"21.0.3\" 2024-04-16\n\
        OpenJDK 64-Bit Server VM Microsoft-9388422 (build 21.0.3+9-LTS, mixed mode)\n";

    /// 按 Java 根目录的名字作答（以 17 或 21 结尾就答那个版本），记下每次识别的路径。
    fn by_home_env(seen: Arc<std::sync::Mutex<Vec<PathBuf>>>, manifest: String) -> JavaEnv {
        JavaEnv {
            runner: Arc::new(move |path: &Path| {
                seen.lock().unwrap().push(path.to_path_buf());
                let home = path
                    .parent()
                    .and_then(Path::parent)
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    .expect("测试里的 java 都在 <home>/bin 下");
                if home.ends_with("21") {
                    Ok(OPENJDK_21.to_owned())
                } else if home.ends_with("17") {
                    Ok(OPENJDK_17.to_owned())
                } else {
                    panic!("测试没准备 {home} 的版本输出")
                }
            }),
            system: false,
            runtime_manifest: manifest,
        }
    }

    fn stage_texts(mut rx: mpsc::UnboundedReceiver<CoreEvent>) -> Vec<String> {
        let mut stages = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let CoreEvent::Stage(text) = event {
                stages.push(text);
            }
        }
        stages
    }

    /// 给安装期工具取 Java 不看设置里固定的 Java：固定的是一个完整的 Java 17 也不用，取的是本机探测到的 21，
    /// 不识别固定的那个，也不发「使用设置里指定的 Java」。
    #[tokio::test]
    async fn tool_java_ignores_the_fixed_default_java() {
        let dir = tempfile::tempdir().unwrap();
        let fixed = jdk(dir.path(), "jdk-17", true);
        let managed_21 = jdk(&managed_runtime_root(dir.path()), "21", true);
        let config = PetalfallConfig {
            default_java: Some(fixed.clone()),
            auto_download_java: false,
            ..PetalfallConfig::default()
        };
        let petalfall = petalfall_with(config, dir.path());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let env = by_home_env(seen.clone(), String::new());
        let (tx, rx) = mpsc::unbounded_channel();

        let java = petalfall
            .resolve_tool_java_with(&[17, 21], 17, Some(&tx), &env)
            .await
            .unwrap();
        drop(tx);

        assert_eq!((java.path, java.version.major), (managed_21, 21));
        assert!(
            !seen.lock().unwrap().contains(&fixed),
            "固定的 Java 不该被识别"
        );
        assert_eq!(stage_texts(rx), Vec::<String>::new());
        // 游戏取 Java 照旧只认固定的那个。
        let (_, path) = petalfall.resolve_java_with(21, None, &env).await.unwrap();
        assert_eq!(path, fixed);
    }

    /// 本机有 17 就用 17，哪怕 21 是上次探测就记下的、17 只在托管目录里；没有 17 有 21 就用 21，不下载。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tool_java_prefers_a_local_17_then_a_local_21_without_downloading() {
        let server = MockServer::start().await;
        let (manifest, _) = mount_runtime(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let manual_21 = jdk(&dir.path().join("elsewhere"), "jdk-21", true);
        let mut petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        assert!(petalfall.add_extra_java_path(manual_21.clone()));
        let env = by_home_env(Arc::new(std::sync::Mutex::new(Vec::new())), manifest);
        // 先探测一遍：21 记进了识别缓存，托管目录里还没有 17。
        assert_eq!(
            petalfall
                .detect_java_with(&env)
                .await
                .unwrap()
                .iter()
                .map(|java| &java.path)
                .collect::<Vec<_>>(),
            vec![&manual_21]
        );

        let java = petalfall
            .resolve_tool_java_with(&[17, 21], 17, None, &env)
            .await
            .unwrap();
        assert_eq!((java.path, java.version.major), (manual_21.clone(), 21));

        let managed_17 = jdk(&managed_runtime_root(dir.path()), "17", true);
        let java = petalfall
            .resolve_tool_java_with(&[17, 21], 17, None, &env)
            .await
            .unwrap();
        assert_eq!((java.path, java.version.major), (managed_17, 17));
        assert_eq!(requests_to(&server, "/all.json").await, 0, "本机有就不下载");
    }

    /// 本机 17、21 都没有：关着自动下载报找不到 Java 17，开着就下 Java 17 的运行时。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tool_java_downloads_17_only_when_neither_is_local() {
        let server = MockServer::start().await;
        let (manifest, java_bytes) = mount_runtime(&server).await;
        let dir = tempfile::tempdir().unwrap();
        let env = by_home_env(Arc::new(std::sync::Mutex::new(Vec::new())), manifest);

        let mut petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        petalfall.set_auto_download_java(false);
        let err = petalfall
            .resolve_tool_java_with(&[17, 21], 17, None, &env)
            .await
            .unwrap_err();
        assert!(
            matches!(err, CoreError::NoJava { major: 17 }),
            "实际：{err:?}"
        );
        assert_eq!(requests_to(&server, "/all.json").await, 0);

        petalfall.set_auto_download_java(true);
        let (tx, rx) = mpsc::unbounded_channel();
        let java = petalfall
            .resolve_tool_java_with(&[17, 21], 17, Some(&tx), &env)
            .await
            .unwrap();
        drop(tx);
        let expected = java_exe_in_home(&runtime_install_dir(dir.path(), 17));
        assert_eq!(
            (java.path.clone(), java.version.major),
            (expected.clone(), 17)
        );
        assert_eq!(std::fs::read(&expected).unwrap(), java_bytes);
        assert_eq!(
            stage_texts(rx).first().map(String::as_str),
            Some("本地未找到 Java 17，开始下载 Mojang 运行时")
        );
    }

    const RELEASE_17_0_9: &[u8] = b"JAVA_VERSION=\"17.0.9\"\n";
    const JAVA_17_0_9: &[u8] = b"MZ-java-17.0.9";

    /// 照 Java 根目录里 release 写的版本作答，像真的 java 一样：放进来的是哪一版的文件就答哪一版。
    fn release_env(manifest: String) -> JavaEnv {
        JavaEnv {
            runner: Arc::new(|exe: &Path| {
                let home = exe
                    .parent()
                    .and_then(Path::parent)
                    .expect("测试里的 java 都在 <home>/bin 下");
                let release = std::fs::read_to_string(home.join("release"))
                    .expect("测试里的运行时都带 release");
                let version = release
                    .split('"')
                    .nth(1)
                    .expect("release 里写着 JAVA_VERSION");
                Ok(format!(
                    "openjdk version \"{version}\" 2026-11-30 LTS\n\
                     OpenJDK 64-Bit Server VM Microsoft (build {version}+7-LTS, mixed mode)\n"
                ))
            }),
            system: false,
            runtime_manifest: manifest,
        }
    }

    fn never_in_use() -> InUseProbe {
        Arc::new(|_| false)
    }

    /// 两台 mock：一台给 17.0.8（先装上它），一台给 17.0.9。
    async fn old_and_new_runtimes() -> (MockServer, String, MockServer, String) {
        let old = MockServer::start().await;
        let (old_manifest, _) = mount_runtime(&old).await;
        let new = MockServer::start().await;
        let (new_manifest, _) =
            mount_runtime_version(&new, "17.0.9", RELEASE_17_0_9, JAVA_17_0_9).await;
        (old, old_manifest, new, new_manifest)
    }

    /// 没有托管运行时时不联网；清单上的版本更新才列出，同一版不列。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn check_lists_managed_runtimes_with_a_newer_version() {
        let (_old, old_manifest, new, new_manifest) = old_and_new_runtimes().await;
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());

        let none = petalfall
            .check_java_updates_with(&release_env(new_manifest.clone()))
            .await
            .unwrap();
        assert_eq!(none, Vec::new());
        assert_eq!(
            requests_to(&new, "/all.json").await,
            0,
            "没有托管运行时不该联网"
        );

        petalfall
            .install_java_from(17, old_manifest.clone(), None)
            .await
            .unwrap();
        let updates = petalfall
            .check_java_updates_with(&release_env(new_manifest))
            .await
            .unwrap();
        assert_eq!(
            updates
                .iter()
                .map(|u| (u.major, u.installed.short(), u.latest.short()))
                .collect::<Vec<_>>(),
            vec![(17, "17.0.8".to_owned(), "17.0.9".to_owned())]
        );
        let same = petalfall
            .check_java_updates_with(&release_env(old_manifest))
            .await
            .unwrap();
        assert_eq!(same, Vec::new());
    }

    /// 检查更新先测一轮下载源，随后的更新沿用这份结论、不再测：两边按同一个先后取清单。官方答得上、镜像探不通，
    /// 测出来官方在前；只读已有结论的话，这里按兜底顺序（镜像在前）取清单，更新却现测出官方在前。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn checking_for_updates_measures_the_sources_the_update_then_reuses() {
        use crate::config::DownloadSourcePolicy;
        use crate::sources::tests::{Routes, probe_count};
        use petalfall_base::mirror::MirrorSource;

        let old = MockServer::start().await;
        let (old_manifest, _) = mount_runtime(&old).await;
        let dir = tempfile::tempdir().unwrap();
        // 先装上旧版本；测试门面默认的探针答不上，不留测速结论
        petalfall_with(PetalfallConfig::default(), dir.path())
            .install_java_from(17, old_manifest, None)
            .await
            .unwrap();
        // 下载池按源改写文件地址：新版本的文件就放在「官方」那台上
        let official = MockServer::start().await;
        let (new_manifest, _) =
            mount_runtime_version(&official, "17.0.9", RELEASE_17_0_9, JAVA_17_0_9).await;
        let mirror = MockServer::start().await;
        for (server, status) in [(&official, 206), (&mirror, 503)] {
            Mock::given(method("GET"))
                .and(match_path("/mc/game/version_manifest_v2.json"))
                .and(wiremock::matchers::header("range", "bytes=0-0"))
                .respond_with(
                    ResponseTemplate::new(status).insert_header("content-range", "bytes 0-0/100"),
                )
                .mount(server)
                .await;
        }
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path()).with_source_routes(
            Arc::new(Routes {
                official: official.uri(),
                mirror: mirror.uri(),
            }),
            std::time::Duration::from_secs(600),
            std::time::Duration::from_secs(30),
        );
        let env = release_env(new_manifest);

        let updates = petalfall.check_java_updates_with(&env).await.unwrap();
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert_eq!(
            (probe_count(&official).await, probe_count(&mirror).await),
            (1, 1)
        );
        assert_eq!(
            petalfall.preferred_source(DownloadSourcePolicy::Auto),
            MirrorSource::Official
        );
        let outcome = petalfall
            .update_java_with(17, None, &env, never_in_use())
            .await
            .unwrap();
        assert!(
            matches!(outcome, JavaUpdateOutcome::Updated { .. }),
            "实际：{outcome:?}"
        );
        assert_eq!(
            (probe_count(&official).await, probe_count(&mirror).await),
            (1, 1),
            "更新沿用检查时测出的结论"
        );
    }

    /// 新版本整份就位才替换，路径不变，暂存与换下来的旧版本都不留；再更新一次什么都不做。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn update_swaps_in_the_new_runtime_at_the_same_path() {
        let (_old, old_manifest, new, new_manifest) = old_and_new_runtimes().await;
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        petalfall
            .install_java_from(17, old_manifest, None)
            .await
            .unwrap();
        let home = runtime_install_dir(dir.path(), 17);
        let env = release_env(new_manifest);
        // 上一次换下来、没删成的旧版本，这一次一并删掉
        let stale = dir.path().join(RUNTIME_UPDATE_DIR).join("17.old-1");
        std::fs::create_dir_all(stale.join("bin")).unwrap();
        std::fs::write(java_exe_in_home(&stale), JAVA_17_0_8).unwrap();

        let outcome = petalfall
            .update_java_with(17, None, &env, never_in_use())
            .await
            .unwrap();
        let JavaUpdateOutcome::Updated {
            from: Some(from),
            to,
        } = outcome
        else {
            panic!("应换上新版本，实际：{outcome:?}");
        };
        assert_eq!(
            (from.short(), to.short()),
            ("17.0.8".into(), "17.0.9".into())
        );
        assert_eq!(std::fs::read(java_exe_in_home(&home)).unwrap(), JAVA_17_0_9);
        assert_eq!(std::fs::read(home.join("release")).unwrap(), RELEASE_17_0_9);
        assert_eq!(
            std::fs::read_dir(dir.path().join(RUNTIME_UPDATE_DIR))
                .unwrap()
                .count(),
            0,
            "暂存与换下来的旧版本都不该留下"
        );
        let found = petalfall.detect_java_with(&env).await.unwrap();
        assert_eq!(
            found
                .iter()
                .map(|java| (java.path.clone(), java.version.short()))
                .collect::<Vec<_>>(),
            vec![(java_exe_in_home(&home), "17.0.9".to_owned())]
        );

        let again = petalfall
            .update_java_with(17, None, &env, never_in_use())
            .await
            .unwrap();
        assert!(
            matches!(&again, JavaUpdateOutcome::Current { version } if version.short() == "17.0.9"),
            "实际：{again:?}"
        );
        assert_eq!(requests_to(&new, "/objects/java").await, 1);
    }

    /// 旧版本正被使用时不替换，启动照常挑中旧版本；下一次更新不再下载，直接换上。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_runtime_in_use_is_replaced_next_time() {
        let (_old, old_manifest, new, new_manifest) = old_and_new_runtimes().await;
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        petalfall
            .install_java_from(17, old_manifest, None)
            .await
            .unwrap();
        let home = runtime_install_dir(dir.path(), 17);
        let env = release_env(new_manifest);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let busy: InUseProbe = {
            let seen = seen.clone();
            Arc::new(move |dir: &Path| {
                seen.lock().unwrap().push(dir.to_path_buf());
                true
            })
        };

        let outcome = petalfall
            .update_java_with(17, None, &env, busy)
            .await
            .unwrap();
        assert!(
            matches!(&outcome, JavaUpdateOutcome::Deferred { to } if to.short() == "17.0.9"),
            "实际：{outcome:?}"
        );
        assert_eq!(*seen.lock().unwrap(), vec![home.clone()]);
        assert_eq!(std::fs::read(java_exe_in_home(&home)).unwrap(), JAVA_17_0_8);
        let found = petalfall.detect_java_with(&env).await.unwrap();
        assert_eq!(
            found
                .iter()
                .map(|java| java.version.short())
                .collect::<Vec<_>>(),
            vec!["17.0.8".to_owned()],
            "等着替换的新版本不能被当成运行时"
        );

        let outcome = petalfall
            .update_java_with(17, None, &env, never_in_use())
            .await
            .unwrap();
        assert!(
            matches!(outcome, JavaUpdateOutcome::Updated { .. }),
            "实际：{outcome:?}"
        );
        assert_eq!(std::fs::read(java_exe_in_home(&home)).unwrap(), JAVA_17_0_9);
        assert_eq!(
            requests_to(&new, "/objects/java").await,
            1,
            "已下载的文件不再下载"
        );
    }

    /// 同一主版本的运行时目录被占着时，下载与更新都不动手，等它放开才开始。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn downloads_and_updates_of_one_major_wait_their_turn() {
        let (old, old_manifest, new, new_manifest) = old_and_new_runtimes().await;
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        let home = runtime_install_dir(dir.path(), 17);
        let pause = std::time::Duration::from_millis(500);

        let held = petalfall.runtime_turn(17).await.unwrap();
        let install = tokio::spawn({
            let petalfall = petalfall.clone();
            async move { petalfall.install_java_from(17, old_manifest, None).await }
        });
        tokio::time::sleep(pause).await;
        assert!(!install.is_finished(), "目录被占着时下载不该开始");
        assert_eq!(requests_to(&old, "/all.json").await, 0);
        drop(held);
        install.await.unwrap().unwrap();
        assert_eq!(std::fs::read(java_exe_in_home(&home)).unwrap(), JAVA_17_0_8);

        let held = petalfall.runtime_turn(17).await.unwrap();
        let update = tokio::spawn({
            let petalfall = petalfall.clone();
            async move {
                let env = release_env(new_manifest);
                petalfall
                    .update_java_with(17, None, &env, never_in_use())
                    .await
            }
        });
        tokio::time::sleep(pause).await;
        assert!(!update.is_finished(), "目录被占着时更新不该开始");
        assert_eq!(requests_to(&new, "/all.json").await, 0);
        drop(held);
        let outcome = update.await.unwrap().unwrap();
        assert!(
            matches!(outcome, JavaUpdateOutcome::Updated { .. }),
            "实际：{outcome:?}"
        );
        assert_eq!(std::fs::read(java_exe_in_home(&home)).unwrap(), JAVA_17_0_9);
    }

    /// 下载失败、新版本跑不起来时旧版本原样留着。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_update_keeps_the_old_runtime() {
        let (_old, old_manifest, _new, new_manifest) = old_and_new_runtimes().await;
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(PetalfallConfig::default(), dir.path());
        petalfall
            .install_java_from(17, old_manifest, None)
            .await
            .unwrap();
        let home = runtime_install_dir(dir.path(), 17);
        let kept = || {
            assert_eq!(std::fs::read(java_exe_in_home(&home)).unwrap(), JAVA_17_0_8);
            assert_eq!(std::fs::read(home.join("release")).unwrap(), RELEASE_BODY);
            assert_eq!(
                std::fs::read(home.join("lib").join("modules")).unwrap(),
                MODULES_BODY
            );
        };

        let missing = MockServer::start().await;
        let (missing_manifest, _) =
            mount_runtime_version(&missing, "17.0.9", RELEASE_17_0_9, JAVA_17_0_9).await;
        Mock::given(method("GET"))
            .and(match_path("/objects/modules"))
            .respond_with(ResponseTemplate::new(404))
            .with_priority(1)
            .mount(&missing)
            .await;
        petalfall
            .update_java_with(17, None, &release_env(missing_manifest), never_in_use())
            .await
            .expect_err("缺文件的新版本不该换上");
        kept();

        // 文件都下好了，java -version 却答不出版本
        let mut broken = release_env(new_manifest);
        broken.runner = Arc::new(|_: &Path| Ok("Error: could not find java.dll".to_owned()));
        let err = petalfall
            .update_java_with(17, None, &broken, never_in_use())
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Java(petalfall_java::Error::JavaVersionParse { .. })
            ),
            "实际：{err:?}"
        );
        kept();
    }

    /// 从运行时目录里启动的进程算作在用，别的目录不算，进程结束后也不算。
    #[cfg(windows)]
    #[test]
    fn a_process_started_from_the_runtime_counts_as_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("runtime").join("17");
        let exe = home.join("bin").join("cmd.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let system_root = std::env::var_os("SystemRoot").expect("Windows 上总有 SystemRoot");
        std::fs::copy(
            Path::new(&system_root).join("System32").join("cmd.exe"),
            &exe,
        )
        .unwrap();
        let mut child = std::process::Command::new(&exe)
            .arg("/k")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let busy = runtime_in_use(&home);
        let sibling = runtime_in_use(&dir.path().join("runtime").join("1"));
        child.kill().unwrap();
        child.wait().unwrap();

        assert!(busy, "从 {} 启动的进程应算作在用", home.display());
        assert!(!sibling, "runtime\\1 不是 runtime\\17 的上级");
        assert!(!runtime_in_use(&home), "进程结束后不再算在用");
    }
}
