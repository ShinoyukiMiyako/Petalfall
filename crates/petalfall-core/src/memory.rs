//! 内存建议：设置页画内存滑杆要的本机内存事实，以及「自动分配」此刻会给多少、为什么是这个数。
//!
//! 推荐值与启动时的自动分配必须是同一个数，否则界面在说谎：两者都经 [`petalfall_launch::estimate_memory`]
//! 算出，估算用的实例事实都由 [`Petalfall::memory_profile`] 读出。允许的差异只有两处：取空闲内存的时刻
//! （设置页是打开那一刻，启动是按下开始那一刻），以及 32 位 Java 的封顶只在启动时才知道要不要加。

use std::path::Path;

use petalfall_instance::{DiscoveredVersion, discover_version};
use petalfall_launch::{
    DISTANT_HORIZONS_MOD_ID, LimitReason, LoaderClass, MemoryAdvice, MemoryEstimate, MemoryProfile,
    NeedFactor, SystemMemory, probe_system_memory,
};
use petalfall_modplatform::InstalledMod;

use crate::data_format::GuardMode;
use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::launch::OtherSessions;
use crate::modpack::read_instance_modpack;
use crate::mods::{InstanceDirs, scan_installed};
use crate::pack_signed::read_binding;

/// 在阻塞线程上读本机物理内存。
///
/// 总量读成 0 说明平台接口没给出数据，此时任何推荐值都是瞎猜，报错让界面显示「读不到」。
pub(crate) async fn read_system_memory() -> Result<SystemMemory> {
    let system = tokio::task::spawn_blocking(probe_system_memory).await?;
    if system.total_mb == 0 {
        return Err(CoreError::MemoryUnavailable);
    }
    Ok(SystemMemory {
        total_mb: system.total_mb,
        available_mb: system.available_mb.min(system.total_mb),
    })
}

/// 没有实例可依时按原版估算。
const VANILLA_PROFILE: MemoryProfile = MemoryProfile {
    loader: LoaderClass::Vanilla,
    enabled_mods: 0,
    modpack_recommended_mb: None,
    distant_horizons: false,
};

impl Petalfall {
    /// 内存建议。`version_id` 给出时按该实例估算；不给时按主页当前选中的实例；没有选中或选中的实例
    /// 已不在时按原版。
    ///
    /// 估算装了加载器的实例要扫 mods 目录，会把 jar 元数据缓存写进它的工作目录，所以要读实例时先以「使用」
    /// 方式核对游戏目录的数据格式记号。关卡放在这里而不在 [`Petalfall::memory_profile`]：启动链路也调它，
    /// 启动入口已经核对过。
    pub async fn memory_advice(&self, version_id: Option<&str>) -> Result<MemoryAdvice> {
        // 找主页选中的实例本身就要读游戏目录（哪怕它已经不在），所以选中了就得先核对。两样都没有时只按原版
        // 估算，只读配置与本机内存，游戏目录被拒也照常给出建议：此时报错，设置页会误说成内存读不到。
        if version_id.is_some() || self.config().selected_version.is_some() {
            self.guard_game_dir(GuardMode::Use).await?;
        }
        let version = match version_id {
            Some(id) => Some(self.instance_version(id).await?),
            // 主页选中的实例已不在只是一条过期的界面记忆，不该让设置页的内存卡报错。
            None => match &self.config().selected_version {
                Some(id) => discover_version(self.game_dir(), id).await?,
                None => None,
            },
        };
        let profile = match &version {
            Some(version) => {
                let dirs = self.instance_dirs(version).await?;
                let installed = scan_loaded_mods(version, &dirs.working_dir).await?;
                self.memory_profile(version, &installed).await?
            }
            None => VANILLA_PROFILE,
        };
        Ok(MemoryAdvice::new(
            read_system_memory().await?,
            version.map(|v| v.id),
            &profile,
        ))
    }

    /// 估算实例内存需求要的事实。`installed` 是 [`scan_loaded_mods`] 按这个实例的工作目录扫出的结果：
    /// 启动链路传依赖体检时扫过的那一份，不再扫第二次；内存建议按设置现算工作目录再扫。
    pub(crate) async fn memory_profile(
        &self,
        version: &DiscoveredVersion,
        installed: &[InstalledMod],
    ) -> Result<MemoryProfile> {
        let enabled: Vec<_> = installed.iter().filter(|m| m.enabled).collect();
        let distant_horizons = enabled.iter().any(|m| {
            m.metadata
                .as_ref()
                .is_some_and(|meta| meta.mod_id == DISTANT_HORIZONS_MOD_ID)
        });
        let modpack_recommended_mb = match read_instance_modpack(&version.dir)
            .await?
            .and_then(|pack| pack.recommended_ram_mb)
        {
            Some(mb) => Some(mb),
            None => read_binding(&version.dir)
                .await?
                .and_then(|binding| binding.recommended_memory_mb),
        };
        Ok(MemoryProfile {
            loader: LoaderClass::of(&version.loaders),
            enabled_mods: u32::try_from(enabled.len()).unwrap_or(u32::MAX),
            modpack_recommended_mb,
            distant_horizons,
        })
    }
}

/// 游戏这一局会加载的 mods 目录内容。只有装了 Mod 加载器才扫（走元数据缓存，稳态下不开 jar）：原版与
/// 只装 OptiFine 的实例游戏根本不读 mods 目录，返回空表，扫了只会让依赖体检误报、让内存估算多算。
pub(crate) async fn scan_loaded_mods(
    version: &DiscoveredVersion,
    working_dir: &Path,
) -> Result<Vec<InstalledMod>> {
    if LoaderClass::of(&version.loaders) != LoaderClass::Modded {
        return Ok(Vec::new());
    }
    scan_installed(&InstanceDirs::in_working_dir(
        version,
        working_dir.to_path_buf(),
    ))
    .await
}

/// 启动日志里这一局自动内存的来由。
pub(crate) fn auto_memory_log(estimate: &MemoryEstimate) -> String {
    let factors: Vec<String> = estimate.factors.iter().map(factor_text).collect();
    format!(
        "自动内存：需要 {} MB（{}），本机上限 {} MB（{}），分配 {} MB",
        estimate.need_mb,
        factors.join("、"),
        estimate.limit.mb,
        limit_text(estimate.limit.reason),
        estimate.recommended_mb
    )
}

/// 自动内存给不够、或此刻空闲不够时的启动提醒，一条一句。
pub(crate) fn auto_memory_warnings(estimate: &MemoryEstimate, system: SystemMemory) -> Vec<String> {
    let mut warnings = Vec::new();
    if estimate.need_mb > estimate.recommended_mb {
        warnings.push(match estimate.limit.reason {
            LimitReason::Physical => format!(
                "此实例估计需要 {} MB 内存，本机最多分配 {} MB（物理内存总量），内存紧张时可能卡顿或崩溃",
                estimate.need_mb, estimate.recommended_mb
            ),
            LimitReason::Java32Bit => format!(
                "32 位 Java 最多分配 {} MB，此实例估计需要 {} MB，改用 64 位 Java 才能满足",
                estimate.recommended_mb, estimate.need_mb
            ),
        });
    }
    if estimate.recommended_mb > system.available_mb {
        warnings.push(format!(
            "当前空闲内存只有 {} MB，少于本次分配的 {} MB。关闭部分程序可避免卡顿",
            system.available_mb, estimate.recommended_mb
        ));
    }
    warnings
}

/// 这一局与在跑的各局最大内存合计超过物理内存四分之三时的启动提醒。最大内存是上限不是实占，合计刚过一半也未必
/// 出事；留出四分之一给系统与别的程序，过了这条线几局同时吃满时才真会抢不到内存。没有别的局时不会走到这里。
pub(crate) fn combined_heap_warning(
    total_mb: u32,
    this_mb: u32,
    others: &OtherSessions,
) -> Option<String> {
    let sum = u64::from(this_mb) + others.heap_mb();
    let threshold = u64::from(total_mb) * 3 / 4;
    (sum > threshold).then(|| {
        format!(
            "同时运行的 {} 个游戏最大内存合计 {sum} MB，超过本机物理内存 {total_mb} MB 的四分之三，内存紧张时可能卡顿或崩溃。可结束部分游戏或调小内存",
            others.running.len() + 1
        )
    })
}

fn factor_text(factor: &NeedFactor) -> String {
    match *factor {
        NeedFactor::Base { loader, mb } => {
            let what = match loader {
                LoaderClass::Vanilla => "原版",
                LoaderClass::OptiFine => "OptiFine",
                LoaderClass::Modded => "加载器",
            };
            format!("{what}基数 {mb} MB")
        }
        NeedFactor::Mods { count, mb } => format!("{count} 个 Mod {mb} MB"),
        NeedFactor::Modpack { mb } => format!("整合包推荐 {mb} MB"),
        NeedFactor::DistantHorizons { floor_mb } => {
            format!("Distant Horizons 至少 {floor_mb} MB")
        }
    }
}

fn limit_text(reason: LimitReason) -> &'static str {
    match reason {
        LimitReason::Physical => "物理内存总量",
        LimitReason::Java32Bit => "32 位 Java",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PetalfallConfig;
    use crate::data_format::testing::with_fixture;
    use crate::instances::tests::{NEWER_STAMP, NEWER_WRITER, disk_state, own_format, write_stamp};
    use petalfall_launch::{MemoryLimit, estimate_memory, memory_limit};
    use petalfall_release::data_format::{StampFile, StampRead, parse_stamp};

    fn write_version(game_dir: &Path, id: &str, json: &str) {
        let dir = game_dir.join("versions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{id}.json")), json).unwrap();
    }

    /// 造一个只含 fabric.mod.json 的最小 jar。
    fn write_mod_jar(path: &Path, mod_id: &str) {
        use std::io::Write;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        write!(
            zip,
            r#"{{"schemaVersion":1,"id":"{mod_id}","version":"1.0.0"}}"#
        )
        .unwrap();
        zip.finish().unwrap();
    }

    const VANILLA: &str =
        r#"{"id":"1.20.1","type":"release","mainClass":"net.minecraft.client.main.Main"}"#;
    const FABRIC: &str = r#"{"id":"fabric-1.20.1","inheritsFrom":"1.20.1","type":"release","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[{"name":"net.fabricmc:fabric-loader:0.15.0"}]}"#;

    fn petalfall_with(dir: &Path, selected: Option<&str>) -> Petalfall {
        let game_dir = dir.join(".minecraft");
        write_version(&game_dir, "1.20.1", VANILLA);
        write_version(&game_dir, "fabric-1.20.1", FABRIC);
        let config = PetalfallConfig {
            selected_version: selected.map(str::to_owned),
            ..PetalfallConfig::default()
        };
        Petalfall::for_test(config, dir.to_path_buf(), game_dir)
    }

    async fn working_dir(petalfall: &Petalfall, id: &str) -> std::path::PathBuf {
        let version = petalfall.instance_version(id).await.unwrap();
        petalfall.instance_dirs(&version).await.unwrap().working_dir
    }

    #[tokio::test]
    async fn probe_reports_a_consistent_snapshot() {
        let probed = read_system_memory().await.unwrap();
        assert!(
            probed.total_mb >= 512,
            "总内存 {} MB 不像真机",
            probed.total_mb
        );
        assert!(probed.available_mb <= probed.total_mb);
    }

    #[tokio::test]
    async fn advice_reads_the_mods_of_the_selected_instance() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(dir.path(), Some("fabric-1.20.1"));
        let wd = working_dir(&petalfall, "fabric-1.20.1").await;
        write_mod_jar(&wd.join("mods").join("sodium.jar"), "sodium");
        write_mod_jar(&wd.join("mods").join("lithium.jar"), "lithium");
        write_mod_jar(&wd.join("mods").join("old.jar.disabled"), "old");

        let selected = petalfall.memory_advice(None).await.unwrap();
        assert_eq!(selected.version_id.as_deref(), Some("fabric-1.20.1"));
        // 2765 + 2 × 1024 / 50 = 2765 + 40 = 2805 -> 3072；停用的 Mod 不算。
        assert_eq!(
            selected.estimate.factors,
            vec![
                NeedFactor::Base {
                    loader: LoaderClass::Modded,
                    mb: 2765
                },
                NeedFactor::Mods { count: 2, mb: 40 },
            ]
        );
        assert_eq!(selected.estimate.need_mb, 3072);
        let system = SystemMemory {
            total_mb: selected.total_mb,
            available_mb: selected.available_mb,
        };
        let version = petalfall.instance_version("fabric-1.20.1").await.unwrap();
        let installed = scan_loaded_mods(&version, &wd).await.unwrap();
        assert_eq!(
            selected.estimate,
            estimate_memory(
                &petalfall
                    .memory_profile(&version, &installed)
                    .await
                    .unwrap(),
                system,
                true
            ),
            "设置页的推荐值与同一份内存快照下启动时的自动分配同源"
        );

        let explicit = petalfall.memory_advice(Some("1.20.1")).await.unwrap();
        assert_eq!(explicit.version_id.as_deref(), Some("1.20.1"));
        assert_eq!(explicit.estimate.need_mb, 2560);

        let err = petalfall
            .memory_advice(Some("not-installed"))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::VersionNotInstalled { ref id } if id == "not-installed"));
    }

    #[tokio::test]
    async fn enabled_distant_horizons_lifts_the_need() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(dir.path(), None);
        let wd = working_dir(&petalfall, "fabric-1.20.1").await;
        write_mod_jar(&wd.join("mods").join("dh.jar.disabled"), "distanthorizons");
        let off = petalfall
            .memory_advice(Some("fabric-1.20.1"))
            .await
            .unwrap();
        assert_eq!(off.estimate.need_mb, 3072, "停用的 Distant Horizons 不算");

        std::fs::rename(
            wd.join("mods").join("dh.jar.disabled"),
            wd.join("mods").join("dh.jar"),
        )
        .unwrap();
        let on = petalfall
            .memory_advice(Some("fabric-1.20.1"))
            .await
            .unwrap();
        assert_eq!(on.estimate.need_mb, 6144);
        assert_eq!(
            on.estimate.factors.last(),
            Some(&NeedFactor::DistantHorizons { floor_mb: 6144 })
        );
    }

    #[tokio::test]
    async fn modpack_recommendation_comes_from_the_instance_record() {
        let dir = tempfile::tempdir().unwrap();
        let game_dir = dir.path().join(".minecraft");
        write_version(&game_dir, "1.20.1", VANILLA);
        write_version(
            &game_dir,
            "整合包",
            FABRIC.replace("fabric-1.20.1", "整合包").as_str(),
        );
        let meta = game_dir
            .join("versions")
            .join("整合包")
            .join(petalfall_instance::PETALFALL_META_DIR);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("modpack.json"),
            r#"{"schema":1,"format":"curseforge","platform":null,"project_id":null,"version_id":null,"name":"测试包","version":null,"minecraft":"1.20.1","loader":null,"remote_files":300,"override_files":0,"installed_at":1,"recommended_ram_mb":10240}"#,
        )
        .unwrap();
        let petalfall = Petalfall::for_test(
            PetalfallConfig::default(),
            dir.path().to_path_buf(),
            game_dir,
        );
        let advice = petalfall.memory_advice(Some("整合包")).await.unwrap();
        assert_eq!(
            advice.estimate.factors,
            vec![NeedFactor::Modpack { mb: 10240 }]
        );
        assert_eq!(advice.estimate.need_mb, 10240);
    }

    #[tokio::test]
    async fn advice_without_selection_falls_back_to_vanilla() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(dir.path(), Some("deleted-instance"));
        let advice = petalfall.memory_advice(None).await.unwrap();
        assert_eq!(advice.version_id, None);
        assert_eq!(
            advice.estimate.factors,
            vec![NeedFactor::Base {
                loader: LoaderClass::Vanilla,
                mb: 2560
            }]
        );
    }

    #[test]
    fn launch_log_explains_the_number() {
        let system = SystemMemory {
            total_mb: 16384,
            available_mb: 12000,
        };
        let profile = MemoryProfile {
            loader: LoaderClass::Modded,
            enabled_mods: 120,
            modpack_recommended_mb: None,
            distant_horizons: true,
        };
        let estimate = estimate_memory(&profile, system, true);
        assert_eq!(
            auto_memory_log(&estimate),
            "自动内存：需要 6144 MB（加载器基数 2765 MB、120 个 Mod 2457 MB、\
             Distant Horizons 至少 6144 MB），本机上限 16384 MB（物理内存总量），分配 6144 MB"
        );
        assert_eq!(
            auto_memory_warnings(&estimate, system),
            Vec::<String>::new()
        );
    }

    #[test]
    fn launch_warnings_cover_capped_and_busy_machines() {
        // 8 GB 的机器跑 500 个 Mod：需要 9728，超过物理内存总量才封顶。
        let busy = SystemMemory {
            total_mb: 8192,
            available_mb: 5000,
        };
        let big = MemoryProfile {
            loader: LoaderClass::Modded,
            enabled_mods: 500,
            ..VANILLA_PROFILE
        };
        let estimate = estimate_memory(&big, busy, true);
        assert_eq!(
            auto_memory_warnings(&estimate, busy),
            vec![
                "此实例估计需要 9728 MB 内存，本机最多分配 8192 MB（物理内存总量），内存紧张时可能卡顿或崩溃",
                "当前空闲内存只有 5000 MB，少于本次分配的 8192 MB。关闭部分程序可避免卡顿",
            ]
        );
        // 同一个实例放到 16 GB 的机器上照需求给满，只剩空闲不足这一条提醒。
        let sixteen = SystemMemory {
            total_mb: 16384,
            available_mb: 5000,
        };
        let estimate = estimate_memory(&big, sixteen, true);
        assert_eq!(estimate.recommended_mb, 9728);
        assert_eq!(
            auto_memory_warnings(&estimate, sixteen),
            vec!["当前空闲内存只有 5000 MB，少于本次分配的 9728 MB。关闭部分程序可避免卡顿"]
        );

        let roomy = SystemMemory {
            total_mb: 16384,
            available_mb: 12000,
        };
        let estimate = estimate_memory(&VANILLA_PROFILE, roomy, false);
        assert_eq!(
            estimate.limit,
            MemoryLimit {
                mb: 1024,
                reason: LimitReason::Java32Bit
            }
        );
        assert_eq!(
            auto_memory_warnings(&estimate, roomy),
            vec!["32 位 Java 最多分配 1024 MB，此实例估计需要 2560 MB，改用 64 位 Java 才能满足"]
        );
        assert!(auto_memory_log(&estimate).ends_with("上限 1024 MB（32 位 Java），分配 1024 MB"));
        assert_eq!(memory_limit(roomy, true).mb, 16384);
    }

    fn running(heaps: &[u32]) -> OtherSessions {
        OtherSessions {
            running: heaps
                .iter()
                .enumerate()
                .map(|(i, &max_heap_mb)| crate::launch::OtherSession {
                    version_id: format!("实例{i}"),
                    max_heap_mb,
                    natives_dir: None,
                })
                .collect(),
        }
    }

    /// 16 GB 的四分之三是 12288 MB：合计正好等于它不提醒，多 1 MB 才提醒；局数把这一局也算上。
    #[test]
    fn combined_heap_warns_only_past_three_quarters_of_physical_memory() {
        assert_eq!(combined_heap_warning(16384, 6144, &running(&[6144])), None);
        assert_eq!(
            combined_heap_warning(16384, 6144, &running(&[6145])).as_deref(),
            Some(
                "同时运行的 2 个游戏最大内存合计 12289 MB，超过本机物理内存 16384 MB 的四分之三，\
                 内存紧张时可能卡顿或崩溃。可结束部分游戏或调小内存"
            )
        );
        assert_eq!(
            combined_heap_warning(16384, 4096, &running(&[4096, 4096])),
            None
        );
        assert_eq!(
            combined_heap_warning(16384, 4096, &running(&[4096, 4097])).as_deref(),
            Some(
                "同时运行的 3 个游戏最大内存合计 12289 MB，超过本机物理内存 16384 MB 的四分之三，\
                 内存紧张时可能卡顿或崩溃。可结束部分游戏或调小内存"
            )
        );
    }

    /// 估算装了加载器的实例要扫 mods 目录、写元数据缓存：记号比这一版新或读不懂时，指名实例与按主页选中的
    /// 实例两种问法都在解析实例之前被挡下，带出记号的结论与游戏目录，游戏目录里一个文件都没被改、被碰或多出来。
    #[tokio::test]
    async fn advice_refuses_a_rejected_game_dir_before_scanning_mods() {
        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(dir.path(), Some("fabric-1.20.1"));
        let game = petalfall.game_dir().to_path_buf();
        let dirs = petalfall.resolved_dirs("fabric-1.20.1").await.unwrap();
        write_mod_jar(&dirs.mods_dir.join("sodium.jar"), "sodium");
        // 关卡缺席时两种问法都会扫这个实例的 mods 目录，写出这份缓存。
        let cache = dirs.metadata_cache;
        assert!(!cache.exists(), "{}", cache.display());
        let asks = [Some("fabric-1.20.1"), None];

        write_stamp(&game, NEWER_STAMP);
        let before = disk_state(&game);
        for ask in asks {
            match with_fixture(own_format(2), petalfall.memory_advice(ask))
                .await
                .unwrap_err()
            {
                CoreError::GameDirDataTooNew {
                    path,
                    found,
                    supported,
                    written_by,
                } => {
                    assert_eq!(path, game, "{ask:?}");
                    assert_eq!((found, supported), (3, 2), "{ask:?}");
                    assert_eq!(written_by.as_deref(), Some(NEWER_WRITER), "{ask:?}");
                }
                other => panic!("{ask:?} 应报游戏目录太新，实际是 {other:?}"),
            }
            assert_eq!(disk_state(&game), before, "{ask:?}");
        }

        // 读不懂与号是多少无关：不换本版号，走生产的这条路。
        let unreadable = r#"{"data_format":"3"}"#;
        write_stamp(&game, unreadable);
        let expected = match parse_stamp(StampFile::Contents(unreadable.as_bytes())) {
            StampRead::Unreadable { reason } => reason,
            other => panic!("夹具应当读不懂，实际是 {other:?}"),
        };
        let before = disk_state(&game);
        for ask in asks {
            match petalfall.memory_advice(ask).await.unwrap_err() {
                CoreError::DataFormatUnreadable { path, reason } => {
                    assert_eq!(path, game, "{ask:?}");
                    assert_eq!(reason, expected, "{ask:?}");
                }
                other => panic!("{ask:?} 应报记号读不懂，实际是 {other:?}"),
            }
            assert_eq!(disk_state(&game), before, "{ask:?}");
        }
        assert!(!cache.exists(), "{}", cache.display());
    }

    /// 没指名、主页也没选中实例时只按原版估算，不读游戏目录：记号比这一版新或读不懂都照常给出建议，游戏目录
    /// 里什么都没变。主页选中的实例哪怕已经不在，找它也要读游戏目录，照样被挡。
    #[tokio::test]
    async fn vanilla_advice_with_no_instance_to_read_ignores_a_rejected_game_dir() {
        let dir = tempfile::tempdir().unwrap();
        let unselected = petalfall_with(dir.path(), None);
        let stale = petalfall_with(dir.path(), Some("deleted-instance"));
        let game = unselected.game_dir().to_path_buf();
        let vanilla = vec![NeedFactor::Base {
            loader: LoaderClass::Vanilla,
            mb: 2560,
        }];

        write_stamp(&game, NEWER_STAMP);
        let before = disk_state(&game);
        let advice = with_fixture(own_format(2), unselected.memory_advice(None))
            .await
            .unwrap();
        assert_eq!(advice.version_id, None);
        assert_eq!(advice.estimate.factors, vanilla);
        assert_eq!(disk_state(&game), before);
        match with_fixture(own_format(2), stale.memory_advice(None))
            .await
            .unwrap_err()
        {
            CoreError::GameDirDataTooNew {
                path,
                found,
                supported,
                ..
            } => {
                assert_eq!(path, game);
                assert_eq!((found, supported), (3, 2));
            }
            other => panic!("选中了实例就要读游戏目录，应报游戏目录太新，实际是 {other:?}"),
        }
        assert_eq!(disk_state(&game), before);

        write_stamp(&game, r#"{"data_format":"3"}"#);
        let before = disk_state(&game);
        let advice = unselected.memory_advice(None).await.unwrap();
        assert_eq!(advice.version_id, None);
        assert_eq!(advice.estimate.factors, vanilla);
        assert_eq!(disk_state(&game), before);
    }

    #[tokio::test]
    async fn advice_reads_signed_pack_recommended_memory_when_modpack_json_absent() {
        use crate::pack_signed::{BINDING_SCHEMA, SignedBinding, SignedMode, write_binding};

        let dir = tempfile::tempdir().unwrap();
        let petalfall = petalfall_with(dir.path(), Some("fabric-1.20.1"));
        let version = petalfall.instance_version("fabric-1.20.1").await.unwrap();
        let binding = SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: "https://pack.example.com/manifest.json".into(),
            signer: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".into(),
            epoch: 1,
            next_key: None,
            backup_keys: Vec::new(),
            mode: SignedMode::Auto,
            groups: Vec::new(),
            known_groups: Vec::new(),
            confirmed_hosts: vec!["pack.example.com".into()],
            allow_lan: false,
            paused: false,
            applied: None,
            recommended_memory_mb: Some(6144),
            java_major: Some(21),
            subscribed_at: 1_767_225_600,
            checked_at_ms: None,
        };
        write_binding(&version.dir, &binding).await.unwrap();

        let profile = petalfall.memory_profile(&version, &[]).await.unwrap();
        assert_eq!(profile.modpack_recommended_mb, Some(6144));

        let advice = petalfall
            .memory_advice(Some("fabric-1.20.1"))
            .await
            .unwrap();
        assert_eq!(advice.estimate.need_mb, 6144);
        assert!(
            advice
                .estimate
                .factors
                .contains(&NeedFactor::Modpack { mb: 6144 }),
            "{:?}",
            advice.estimate.factors
        );
    }
}
