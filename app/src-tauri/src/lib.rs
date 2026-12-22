// Copyright (C) 2026 Shinoyuki_Miyako
// SPDX-License-Identifier: AGPL-3.0-only
// 本程序代码按 AGPL-3.0-only 授权，另附 AGPL 第 7 条的附加条款；两者见源代码根目录的 LICENSE 与 LICENSE-ADDITIONAL-TERMS.md。
// Licensed under AGPL-3.0-only with additional terms under section 7 of the AGPL; see LICENSE and LICENSE-ADDITIONAL-TERMS.md at the root of the source code.

//! Petalfall 的 Tauri 外壳。
//!
//! 本文件只做装配：日志、插件、managed state、主窗口兜底、命令注册与退出收尾（[`exit`]）。命令实现按领域分在
//! [`commands`] 下；各领域共用的设施——门面锁 [`facade`]、长任务登记与取消 [`tasks`]、
//! 事件转发 [`events`]、主窗口启动期处理 [`window`]、主窗口记住大小与位置 [`window_state`]、界面缩放 [`ui_scale`]、主窗口原生拖放 [`drop`]、渲染进程故障后的
//! 自动重载 [`renderer`]、最小化时的页面可见性 [`page_visibility`]、同一数据目录只跑一个启动器
//! [`single_instance`]、桌面快捷方式来的启动请求 [`external_launch`]、更新插件留下的安装包目录的清扫 [`update_leftovers`]、看上次拉起的安装程序有没有起来的
//! 更新记录 [`update_attempt`]——各自成模块。
//!
//! 新增命令时在 `generate_handler!` 里本领域的分块内追加，块之间以 `// -- 领域 --` 分隔；
//! 新增 managed state 同样写在 setup 里本领域的分块内。

mod channel_handoff;
#[cfg(windows)]
mod clipboard;
mod commands;
mod data_gate;
mod drop;
mod events;
mod exit;
mod external_launch;
mod facade;
mod gpu;
mod logging;
#[cfg(windows)]
mod page_visibility;
mod plugin_host;
mod renderer;
mod revocation;
#[cfg(windows)]
mod single_instance;
mod tasks;
mod textures;
mod ui_scale;
mod update_attempt;
#[cfg(windows)]
mod update_leftovers;
mod window;
#[cfg(windows)]
mod window_drag;
mod window_state;

use petalfall_core::{Petalfall, ServerMonitor};
use tauri::Manager;

use crate::commands::updater::{UpdaterState, UpdaterSupport};
use crate::facade::Facade;
use crate::tasks::{TaskJournal, TaskRegistry};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 从桌面快捷方式打开时带着启动参数。落樱已经开着的话先把请求交给它再唤醒，`launch` 随之变空。
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut launch = external_launch::ExternalLaunch::from_args(std::env::args_os().skip(1));

    // 排在日志之前：每次启动都开一份新日志、清掉最旧的，连点几下图标就把正在用的那份挤掉了。
    #[cfg(windows)]
    let claimed = match single_instance::claim(|| external_launch::hand_over(&mut launch)) {
        // 叫不到窗口又迟迟不退出的那个进程多半卡住了，这里也退出：不和它同时用一份数据。此时还没有日志，
        // 每次启动开一份新日志，为这次什么都没做的启动开一份会挤掉一份有用的。
        Ok(single_instance::Claim::Forwarded | single_instance::Claim::Unanswered) => return,
        Ok(single_instance::Claim::First(instance)) => Ok(instance),
        Err(err) => Err(err),
    };

    // 先装 subscriber 再做任何事：配置载入、数据目录探测这些最容易出问题的动作都在下面，
    // 晚一步初始化，恰恰是最想看的那几行日志就丢了。
    let log_path = logging::init();
    log_panics();
    // 版本号以 tauri.conf.json 为准：dev 包只改它，Cargo.toml 里的版本和实际发出去的包对不上。
    let context = tauri::generate_context!();
    tracing::info!(
        version = %context.package_info().version,
        log = ?log_path,
        "{} 启动",
        petalfall_base::brand::APP_NAME_EN
    );
    log_data_dir();

    // 占位失败不拦启动：拦下来就是双击后什么都没有，而这只是少了一层防重复打开，错误记进日志。
    #[cfg(windows)]
    let instance = claimed
        .inspect_err(|err| {
            tracing::error!(error = %err, "同一数据目录的占位失败，这次启动不防重复打开");
        })
        .ok();
    #[cfg(windows)]
    if let Some(waited) = instance
        .as_ref()
        .and_then(single_instance::Instance::waited_for_exit)
    {
        tracing::info!(
            waited_ms = waited.as_millis() as u64,
            "同一数据目录上的上一个落樱正在退出，等它退出后才接手"
        );
    }

    // 数据被更新的版本用过就不打开：排在读配置之前，读配置可能把坏配置改名，那已经是一次写入；排在等上一个实例
    // 退出之后，同一数据目录上就不会有两个进程同时抬号。
    if data_gate::check_on_startup(&context.package_info().version) == data_gate::Gate::Exit {
        return;
    }

    // 这次要办的启动请求：自己带来的，连同别的进程写下、还没人取的（等上一个落樱退出时一起在等的那几个，以及更新
    // 安装期间来的）。收取要删文件，排在数据目录的关卡之后。
    let launches = external_launch::ExternalLaunches::default();
    #[cfg(windows)]
    launches.push(external_launch::collect());
    launches.push(launch);

    let updater_support = commands::updater::detect_support(
        context.config().plugins.0.get("updater"),
        cfg!(debug_assertions),
        context.package_info().version.pre.as_str(),
    );
    tracing::info!(?updater_support, "自更新");

    let mut builder = tauri::Builder::default()
        .manage(external_launch::env_without_launch_args())
        .plugin(tauri_plugin_opener::init())
        // 更改游戏目录、导入本地整合包、选导出存档的位置要拿磁盘绝对路径，只能走系统对话框。
        .plugin(tauri_plugin_dialog::init())
        // -- art --
        .register_asynchronous_uri_scheme_protocol(textures::SCHEME, textures::handle);
    // 插件配置里 pubkey 是必填项，缺了插件初始化就失败、整个应用起不来，所以只在支持时注册。
    // 支持还要求打开 requireSignedVersion、不打开 allowDowngrades，否则防不住伪造清单诱导降级；
    // 版本号认不出通道时不知道去哪取清单，同样不注册。见 detect_support。
    if updater_support == UpdaterSupport::Supported {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder
        .setup(move |app| {
            // 载入是异步的，而 setup 是同步闭包；用 Tauri 运行时 block_on 构造后放进 state。
            // config.json 读不出来时不终止：此刻还没有窗口，终止就是双击后什么都看不到，而且以后每次都这样。
            // 坏文件改名留存、按默认配置启动，经过记成启动提示，由前端查询后告诉用户。数据目录定位不到、
            // 坏文件改不了名这类错误仍然冒泡终止，避免带着半初始化的门面继续跑。
            let (petalfall, recovery) =
                tauri::async_runtime::block_on(Petalfall::load_recovering())?;
            let petalfall = petalfall.with_app_version(&app.package_info().version.to_string())?;
            let server_monitor = ServerMonitor::new(petalfall.data_dir());
            let data_dir = petalfall.data_dir().to_path_buf();
            let ui_scale = petalfall.appearance().ui_scale;
            // 在任何后台续期之前订阅，开头那次提前续期改了的账户也通知得到前端。
            let account_changes = petalfall.subscribe_account_changes();
            app.manage(Facade::new(petalfall));
            // 用户在安装引导程序里换了通道，偏好要在任何一次更新检查之前跟上。
            tauri::async_runtime::block_on(channel_handoff::consume_on_startup(
                &app.state::<Facade>(),
                &app.package_info().version,
                updater_support == UpdaterSupport::Supported,
            ));
            app.manage(
                commands::system::StartupNotices::from_recovery(recovery)
                    .with_data_dir(&petalfall_base::fs::resolve_data_dir()?),
            );
            // -- tasks --
            app.manage(TaskRegistry::default());
            app.manage(TaskJournal::default());
            // -- instances --
            app.manage(commands::instances::InstanceLocks::default());
            app.manage(commands::art::ArtDownloadSlot::default());
            app.manage(commands::instances::ExportedFiles::default());
            // 上次在提交前后被打断的移动：回滚或补完，配置里的引用跟着改。
            commands::instances::recover_moves_in_background(app.handle());
            // -- launch --
            app.manage(commands::launch::RunningGame::default());
            app.manage(launches);
            // 门面与实例占用表都已就位；前端加载要几百毫秒，接回的各局赶在它之前进会话表，启动先等接回做完。
            commands::launch::reattach_in_background(app.handle());
            // -- crash_bisect --
            app.manage(commands::crash_bisect::CrashBisectSlot::default());
            commands::crash_bisect::sweep_in_background(app.handle());
            // -- modpack --
            commands::modpack::sweep_pack_caches_in_background(app.handle());
            // -- pack_gate --
            app.manage(revocation::RevocationState::default());
            app.manage(commands::pack_gate::PackGateCache::default());
            // -- accounts --
            app.manage(commands::accounts::MicrosoftLoginSlot::default());
            app.manage(commands::accounts::AuthlibPendingSlot::default());
            events::forward_account_changes_to_app(app.handle(), account_changes);
            commands::accounts::renew_ahead_in_background(app.handle());
            // -- art --
            textures::setup(app);
            // -- system --
            app.manage(commands::system::FirstRunBaselineSlot::default());
            app.manage(server_monitor);
            app.manage(UpdaterState::new(updater_support));
            // 上次拉起的安装程序有没有起来：更新卡要在本次会话里说
            app.manage(update_attempt::MissedInstall::consume_on_startup(
                &app.package_info().version,
                updater_support == UpdaterSupport::Supported,
            ));
            // 只有装了插件的构建才会留下这些目录；开发构建不碰，本机正式安装的更新包轮不到它来删
            #[cfg(windows)]
            if updater_support == UpdaterSupport::Supported {
                update_leftovers::sweep_in_background(app.package_info().name.clone());
            }
            // -- plugins --
            // 只读登记表；引擎、索引与吊销列表都不在这里碰（冷启动不跑插件代码）。登记表读不了（坏表改名留存
            // 之外的读盘失败）照样冒泡终止，与 config.json 一致。
            let plugins =
                tauri::async_runtime::block_on(petalfall_core::plugin::PluginSystem::open(
                    petalfall_core::plugin::PluginSystemConfig {
                        data_dir: data_dir.clone(),
                        app_version: app.package_info().version.clone(),
                        official_build: petalfall_core::plugins::OFFICIAL_BUILD,
                        host: std::sync::Arc::new(plugin_host::ShellPluginHost::new(
                            app.handle().clone(),
                        )),
                    },
                ))?;
            app.manage(plugins);
            // 只记下运行时模块的位置：第一次激活插件时才读盘、编译。
            let plugin_runtime = petalfall_core::plugin::runtime_manager::PluginRuntimeManager::new(
                app.state::<petalfall_core::plugin::PluginSystem>()
                    .inner()
                    .clone(),
                commands::plugins::runtime::runtime_module_path(app.handle())?,
            );
            tauri::async_runtime::spawn(plugin_runtime.housekeeping());
            app.manage(plugin_runtime);
            // 插件联网的出口：逐跳核对主机、解析后拒内网地址、直连钉住地址。拒绝原因与「经代理，未钉地址」交给
            // 日志闭包，写进插件自己的日志；会话日志只记激活、崩溃、停用与限额命中。
            {
                let plugins = app.state::<petalfall_core::plugin::PluginSystem>();
                let paths = plugins.paths().clone();
                let net = petalfall_core::plugin::net::NetGate::new(
                    plugins.host().clone(),
                    &app.package_info().version,
                    std::sync::Arc::new(
                        move |plugin: &petalfall_core::plugin::PluginId,
                              level: petalfall_core::plugin::LogLevel,
                              line: &str| {
                            // 写不进插件日志不影响这次联网，只能记进会话日志。
                            if let Err(err) = petalfall_core::plugin::api::append_plugin_log(
                                &paths, plugin, level, line,
                            ) {
                                tracing::warn!(plugin = plugin.as_str(), error = %err, "写插件日志失败");
                            }
                        },
                    ),
                );
                plugins.install_net(std::sync::Arc::new(net));
            }
            // 后台清掉过期的安装预览暂存，之后每次索引刷新跑一遍自动更新；不可用的构建立即返回。
            tauri::async_runtime::spawn(petalfall_core::plugin::install::run_auto_updates(
                app.state::<petalfall_core::plugin::PluginSystem>()
                    .inner()
                    .clone(),
            ));
            // 索引客户端构造时不读盘不联网；后台检查启动 60 秒后才第一次去取。
            commands::plugins::index::install(app.handle());
            // -- window --
            // 缩放排在摆位之前、前端加载之前：首帧就是最终缩放，摆位用的最小尺寸也已放大。当前屏放不下这档时照样
            // 应用，由摆位的「最小尺寸优先」处理。
            let main_window = app.get_webview_window(window::MAIN_WINDOW).ok_or_else(|| {
                format!(
                    "找不到主窗口 {}，tauri.conf.json 与代码不一致",
                    window::MAIN_WINDOW
                )
            })?;
            if let Err(err) = ui_scale::apply(&main_window, ui_scale) {
                // 与摆位一样只在窗口已销毁或事件循环已退出时发生，不拦启动
                tracing::error!(error = %err, ?ui_scale, "按界面缩放设置主窗口失败");
            }
            // 排在兜底显示之前：显示时要按这里记下的状态决定是否最大化
            app.manage(window_state::install(app, &data_dir, ui_scale)?);
            window::setup_main_window(app)?;
            #[cfg(windows)]
            if let Some(instance) = instance {
                // 要拉起安装程序的，先用它打发走在等的后来者（见更新插件的退出前钩子 `before_installer_launch`）。
                app.manage(instance.answer());
                window::front_on_second_launch(app, instance)?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // -- appearance --
            commands::appearance::get_appearance,
            commands::appearance::set_appearance,
            // -- ui_shape --
            commands::ui_shape::get_ui_shape,
            commands::ui_shape::set_ui_shape,
            // -- tasks --
            commands::tasks::cancel_task,
            commands::tasks::pause_task,
            commands::tasks::resume_task,
            commands::tasks::save_task_journal,
            commands::tasks::load_task_journal,
            commands::tasks::discard_export_leftovers,
            // -- config --
            commands::config::get_config,
            commands::config::get_ui_language,
            commands::config::update_config,
            commands::config::set_game_directory,
            commands::config::list_game_directories,
            commands::config::discover_game_directories,
            commands::config::add_game_directory,
            commands::config::remove_game_directory,
            commands::config::inspect_game_directory,
            // -- java --
            commands::java::detect_java,
            commands::java::install_java,
            commands::java::check_java_updates,
            commands::java::update_java,
            commands::java::add_java_path,
            commands::java::remove_java_path,
            commands::java::gpu_adapters,
            commands::java::switch_to_dedicated_gpu,
            // -- accounts --
            commands::accounts::current_account,
            commands::accounts::create_offline_account,
            commands::accounts::microsoft_login,
            commands::accounts::authlib_login,
            commands::accounts::list_accounts,
            commands::accounts::set_current_account,
            commands::accounts::remove_account,
            commands::accounts::cancel_microsoft_login,
            commands::accounts::probe_auth_server,
            commands::accounts::select_authlib_profile,
            commands::accounts::refresh_account,
            // -- art --
            commands::art::art_status,
            commands::art::art_blocks,
            commands::art::art_download,
            commands::art::skin_info,
            commands::art::thumb_register,
            commands::art::body_image_register,
            // -- skins --
            commands::skins::prepare_skin_file,
            commands::skins::skin_upload_options,
            commands::skins::upload_skin,
            commands::skins::reset_skin,
            // -- capes --
            commands::capes::list_owned_capes,
            commands::capes::set_cape,
            commands::capes::prepare_cape_file,
            commands::capes::upload_cape,
            commands::capes::reset_cape,
            // -- instances --
            commands::instances::get_name_charset,
            commands::instances::list_instances,
            commands::instances::get_instance_settings,
            commands::instances::set_instance_settings,
            commands::instances::get_launch_hooks,
            commands::instances::set_launch_hooks,
            commands::instances::import_cover_image,
            commands::instances::list_instance_content,
            commands::packs::list_packs,
            commands::packs::set_resource_packs,
            commands::packs::select_shader,
            commands::packs::remove_pack,
            commands::packs::add_local_packs,
            commands::packs::check_pack_updates,
            commands::instances::get_sidebar_pins,
            commands::instances::set_sidebar_pins,
            commands::instances::install_version,
            commands::instances::repair_instance,
            commands::instances::preview_instance_deletion,
            commands::instances::delete_instance,
            commands::instances::rename_instance,
            commands::instances::preview_instance_move,
            commands::instances::move_instance,
            commands::instances::list_manifest,
            commands::instances::list_loader_versions,
            commands::instances::list_optifine_builds,
            commands::instances::required_java,
            commands::instances::version_requirements,
            commands::instances::open_folder,
            commands::instances::reveal_in_folder,
            commands::instances::template_info,
            commands::instances::save_instance_as_template,
            commands::instances::clear_template,
            commands::game_settings::game_settings_plan,
            commands::game_settings::apply_game_settings,
            commands::game_settings::game_settings_backup,
            commands::game_settings::restore_game_settings,
            commands::game_settings::set_graphics_backend,
            commands::instances::backup_world,
            commands::instances::list_world_backups,
            commands::instances::list_all_world_backups,
            commands::instances::open_world_backups_dir,
            commands::instances::export_world_backup_archive,
            commands::instances::delete_source_world_backup,
            commands::instances::list_recoverable_worlds,
            commands::data_packs::list_data_packs,
            commands::data_packs::add_data_packs,
            commands::data_packs::trash_data_pack,
            commands::data_packs::set_data_pack_enabled,
            commands::data_packs::check_data_pack_updates,
            commands::instances::restore_world_backup,
            commands::instances::delete_world_backup,
            commands::instances::export_world,
            commands::worlds::find_importable_worlds,
            commands::worlds::import_worlds,
            commands::worlds::copy_worlds,
            commands::worlds::rename_world,
            commands::worlds::trash_world,
            commands::worlds::preview_isolation_switch,
            commands::worlds::switch_isolation,
            commands::local_files::identify_local_file,
            // -- shortcuts --
            commands::shortcuts::create_desktop_shortcut,
            commands::shortcuts::take_external_launches,
            commands::instance_clone::preview_instance_clone,
            commands::instance_clone::clone_instance,
            commands::instance_upgrade::preview_instance_upgrade,
            commands::instance_upgrade::upgrade_instance,
            commands::instance_upgrade::get_upgrade_record,
            commands::instance_upgrade::revert_instance_upgrade,
            // -- hidden_versions --
            commands::hidden_versions::list_hidden_versions,
            commands::hidden_versions::delete_hidden_version,
            // -- disk_usage --
            commands::disk_usage::disk_usage,
            commands::disk_usage::clean_unused_files,
            commands::disk_usage::clean_launcher_cache,
            // -- resource_hub --
            commands::resource_hub::list_all_screenshots,
            commands::resource_hub::reveal_global_screenshot,
            commands::resource_hub::copy_global_screenshot,
            commands::resource_hub::trash_global_screenshots,
            commands::resource_hub::list_global_packs,
            commands::resource_hub::import_shared_packs,
            commands::resource_hub::promote_pack_to_shared,
            commands::resource_hub::set_shared_pack_instances,
            commands::resource_hub::deduplicate_packs_to_shared,
            commands::resource_hub::remove_global_pack,
            // -- screenshots --
            commands::screenshots::list_screenshots,
            commands::screenshots::reveal_screenshot,
            commands::screenshots::copy_screenshot,
            commands::screenshots::set_screenshot_as_cover,
            commands::screenshots::trash_screenshots,
            // -- launch --
            commands::launch::launch_game,
            commands::launch::stop_game,
            commands::launch::running_game,
            commands::launch::play_stats,
            // -- diagnostics --
            commands::diagnostics::last_crash,
            commands::diagnostics::last_launch_log,
            commands::diagnostics::list_launch_logs,
            commands::diagnostics::launch_log,
            commands::diagnostics::reveal_launch_log,
            commands::diagnostics::log_diagnostic,
            commands::diagnostics::export_diagnostic_bundle,
            // -- crash_bisect --
            commands::crash_bisect::start_crash_bisect,
            commands::crash_bisect::crash_bisect_status,
            // -- mods --
            commands::mods::list_mods,
            commands::mods::mod_dependency_report,
            commands::mods::set_mod_enabled,
            commands::mods::set_mods_enabled,
            commands::mods::add_local_mods,
            commands::mods::remove_mod,
            commands::mods::set_mod_update_hold,
            commands::mods::check_updates,
            commands::mods::update_mod,
            commands::mods::mod_update_changelog,
            commands::mods::list_mod_versions,
            commands::mods::match_instances,
            commands::mods::installed_sources,
            commands::mods::plan_install,
            commands::mods::plan_dependency_repair,
            commands::mods::install_missing_dependencies,
            commands::mods::starter_mods,
            // -- history --
            commands::history::list_history,
            commands::history::rollback_checks,
            commands::history::rollback,
            // -- discover --
            commands::discover::search_resources,
            commands::discover::project_detail,
            commands::discover::install_mod,
            commands::discover::install_resource,
            commands::discover::save_resource_file,
            // -- modpack --
            commands::modpack::preview_modpack,
            commands::modpack::summarize_platform_modpack,
            commands::modpack::install_modpack,
            commands::modpack::claim_blocked_files,
            commands::modpack::downloads_folder,
            commands::modpack::claim_blocked_files_from_downloads,
            commands::modpack::preview_modpack_export,
            commands::modpack::export_modpack,
            commands::modpack::check_modpack_update,
            // -- 从其他启动器导入 --
            commands::foreign::scan_foreign_launchers,
            commands::foreign::scan_foreign_folder,
            commands::foreign::preview_foreign_import,
            commands::foreign::import_foreign_instance,
            commands::foreign::preview_launcher_settings,
            commands::foreign::apply_launcher_settings,
            // -- modpack sync --
            commands::modpack_sync::modpack_sync_status,
            commands::modpack_sync::list_modpack_versions,
            commands::modpack_sync::plan_modpack_update,
            commands::modpack_sync::update_modpack,
            commands::modpack_sync::rollback_modpack,
            commands::modpack_sync::finish_modpack_update,
            commands::modpack_sync::modpack_update_history,
            commands::modpack_sync::modpack_adoptable_files,
            commands::modpack_sync::adopt_modpack_files,
            commands::modpack_sync::clear_modpack_backups,
            commands::modpack_sync::set_modpack_follow_level,
            commands::modpack_sync::identify_modpack_origin,
            // -- pack_gate --
            commands::pack_gate::pack_gate_check,
            commands::pack_gate::pack_gate_prefetch,
            commands::pack_gate::pack_gate_forget_unreachable,
            commands::pack_gate::pack_gate_acknowledge_takedown,
            // -- pack_follow --
            commands::pack_follow::resolve_pack_link,
            commands::pack_follow::pack_version_link,
            commands::pack_follow::auto_follow_preview,
            commands::pack_follow::enable_auto_follow,
            commands::pack_follow::set_auto_follow_delay,
            commands::pack_follow::detach_modpack,
            // -- revocation --
            commands::revocation::revocation_status,
            // -- system --
            commands::system::memory_advice,
            commands::system::is_first_run,
            commands::system::complete_first_run,
            commands::system::usage_notice_acceptance,
            commands::system::accept_usage_notice,
            commands::system::startup_notices,
            commands::system::probe_network,
            commands::servers::list_pinned_servers,
            commands::servers::set_pinned_servers,
            commands::servers::set_pinned_server_instance,
            commands::servers::list_known_servers,
            commands::servers::ping_servers,
            commands::news::list_news,
            commands::updater::updater_info,
            commands::updater::update_installer_missed,
            commands::updater::check_update,
            commands::updater::download_update,
            commands::updater::install_update,
            commands::updater::set_install_on_exit,
            commands::updater::set_update_channel,
            commands::update_switch::prepare_channel_switch,
            commands::update_switch::download_channel_switch,
            commands::update_switch::cancel_channel_switch,
            // -- plugins --
            commands::plugins::plugin_overview,
            commands::plugins::set_plugin_system,
            commands::plugins::runtime::render_plugin_panel,
            commands::plugins::runtime::plugin_panel_event,
            commands::plugins::runtime::run_plugin_command,
            commands::plugins::runtime::validate_plugin_view,
            commands::plugins::runtime::plugin_log,
            commands::plugins::open_url::open_plugin_url,
            commands::plugins::install::preview_plugin_install,
            commands::plugins::install::install_plugin,
            commands::plugins::install::uninstall_plugin,
            commands::plugins::install::rollback_plugin,
            commands::plugins::install::accept_plugin_update,
            commands::plugins::install::set_plugin_enabled,
            commands::plugins::install::set_plugin_permission,
            commands::plugins::install::set_plugin_setting,
            commands::plugins::install::plugin_icon,
            commands::plugins::index::plugin_index,
            // -- window --
            commands::window::restore_window_without_focus,
            commands::window::reveal_main_window,
            // -- pack_signed --
            commands::pack_signed::preview_signed_subscription,
            commands::pack_signed::subscribe_signed,
            commands::pack_signed::preview_signed_resubscribe,
            commands::pack_signed::resubscribe_signed,
            commands::pack_signed::get_signed_status,
            commands::pack_signed::set_signed_mode,
            commands::pack_signed::resume_signed_updates,
            commands::pack_signed::set_signed_groups,
            commands::pack_signed::unsubscribe_signed,
            commands::pack_publish_keys::get_publisher_for_instance,
            commands::pack_publish_keys::create_publisher_key,
            commands::pack_publish_keys::import_publisher_backup,
            commands::pack_publish_keys::rotate_publisher_key,
            commands::pack_publish::preview_pack_publish,
            commands::pack_publish::publish_pack,
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                exit::on_exit(app);
            }
        });
}

/// 把 panic 的现场写进会话日志，再交给原来的钩子。
///
/// GUI 子系统没有控制台，默认钩子写的 stderr 谁也看不见。Tauri 把 setup 返回的错误（配置读不了、数据目录
/// 定位不到）转成 panic，那时窗口还没出来，双击之后什么都没有，日志里也没有一行原因；命令里的 panic 让那次
/// 调用永远等不到返回，同样无迹可查。
fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column()));
        // panic_any 抛出的非字符串负载读不出内容，如实写明是哪种情况。
        let payload = info.payload_as_str().unwrap_or("panic 负载不是字符串");
        tracing::error!(
            payload = %payload,
            location,
            thread = std::thread::current().name(),
            backtrace = %std::backtrace::Backtrace::force_capture(),
            "进程 panic"
        );
        previous(info);
    }));
}

/// 数据目录在日志装好之前就定位了（日志文件就落在里面），走了哪条路、为什么、花了多久在这里补记。
fn log_data_dir() {
    match petalfall_base::fs::resolve_data_dir() {
        Ok(resolved) => tracing::info!(
            path = ?resolved.path,
            portable = resolved.portable,
            fallback_reason = ?resolved.fallback_reason,
            write_failure = ?resolved.write_failure,
            elapsed_ms = resolved.elapsed.as_millis() as u64,
            "数据目录"
        ),
        // 这里只记录；随后的 Petalfall::load 会以同一个错误终止启动。
        Err(err) => tracing::error!(error = %err, "定位数据目录失败"),
    }
}

#[cfg(test)]
mod tests {
    use petalfall_base::brand::{APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW, APP_SLUG};

    pub(crate) use log_capture::Captured;

    // 单独一个模块：字段只在这里可见，tests 里别的测试（包括本文件的）也只能经 new 构造，绕不过闸门。
    mod log_capture {
        use std::sync::{Arc, Mutex, OnceLock};

        /// 收集日志输出的写入端。字段私有，构造只有 [`Captured::new`] 一条路，好让每个收日志的测试都先过闸门；
        /// 收到的内容经 [`Captured::text`] 读、经 [`Captured::clear`] 清。
        #[derive(Clone)]
        pub(crate) struct Captured(Arc<Mutex<Vec<u8>>>);

        impl Captured {
            /// tracing-core 0.1.36 只登记了一个调度器时，别的线程头一次走到某个日志点，按它自己线程上的默认调度器
            /// （什么都不收）算兴趣，再全局缓存成「不启用」，测试装的订阅者就收不到那条日志。并行的测试里别人先走到
            /// 同一个日志点，断言就时挂时不挂；只跑一个模块时更容易撞上。所以先常驻登记一个级别上限为 OFF 的调度器：
            /// 它和测试的订阅者之间全局级别一直是 OFF，别的线程走不到登记日志点；订阅者登记时调度器已有两个，
            /// 「只有一个」的标志先关掉、再抬级别，之后谁头一次走到日志点，都按所有存活的调度器算兴趣。
            /// 上限不能用 NoSubscriber：它不报上限，按 TRACE 算，登记那一刻起别的线程就能按自己线程的默认调度器登记日志点。
            pub(crate) fn new() -> Self {
                use tracing_subscriber::layer::SubscriberExt as _;
                static GATE: OnceLock<tracing::Dispatch> = OnceLock::new();
                GATE.get_or_init(|| {
                    tracing::Dispatch::new(
                        tracing_subscriber::registry()
                            .with(tracing_subscriber::filter::LevelFilter::OFF),
                    )
                });
                Self(Arc::default())
            }

            pub(crate) fn text(&self) -> String {
                String::from_utf8(self.0.lock().expect("收日志的锁已中毒").clone())
                    .expect("fmt 层写进来的是格式化好的整段文本，应是 UTF-8")
            }

            pub(crate) fn clear(&self) {
                self.0.lock().expect("收日志的锁已中毒").clear();
            }
        }

        impl std::io::Write for Captured {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
    }

    /// panic 的负载与位置进了日志，之后照常交给原来的钩子、照常展开。setup 失败就是这样一个 panic：
    /// 没有这一条，日志停在「数据目录」那行，看不出启动为什么失败。
    #[test]
    fn panics_are_written_to_the_session_log() {
        super::log_panics();
        let captured = Captured::new();
        let writer = captured.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let line = line!() + 3;
        let unwound = tracing::subscriber::with_default(subscriber, || {
            std::panic::catch_unwind(|| {
                panic!("Failed to setup app: 读取配置文件 C:\\Data\\config.json 失败")
            })
        });
        assert!(unwound.is_err(), "钩子不该吞掉 panic");
        let log = captured.text();
        assert!(log.contains("ERROR"), "{log}");
        assert!(log.contains("进程 panic"), "{log}");
        assert!(
            log.contains("Failed to setup app: 读取配置文件 C:\\Data\\config.json 失败"),
            "{log}"
        );
        assert!(log.contains(&format!("lib.rs:{line}:")), "{log}");
    }

    // 启动时消费换通道记录，传进去的「支不支持自更新」必须就是决定注册更新插件的那个判定：写死成 true 的话，开发构建
    // 也会去动这台机器上正式安装留下的记录。setup 闭包要 AppHandle，单测造不出来，钉住源码。
    #[test]
    fn the_channel_handoff_is_consumed_only_when_self_update_is_supported() {
        let (source, _) = include_str!("lib.rs").split_once("#[cfg(test)]").unwrap();
        let call = "channel_handoff::consume_on_startup(";
        assert_eq!(source.matches(call).count(), 1, "消费换通道记录只该有一处");
        let (_, after) = source.split_once(call).unwrap();
        let (args, _) = after.split_once("));").expect("找不到这次调用的结尾");
        let args = args.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            args,
            "&app.state::<Facade>(), &app.package_info().version, \
             updater_support == UpdaterSupport::Supported,"
        );
        assert_eq!(source.matches("let updater_support =").count(), 1);
        assert!(
            source.contains("let updater_support = commands::updater::detect_support("),
            "updater_support 应是 detect_support 的结果"
        );
    }

    // 更新记录同理：开发构建不该读掉、删掉这台机器上正式安装留下的那份。
    #[test]
    fn the_update_attempt_is_consumed_only_when_self_update_is_supported() {
        let (source, _) = include_str!("lib.rs").split_once("#[cfg(test)]").unwrap();
        let call = "update_attempt::MissedInstall::consume_on_startup(";
        assert_eq!(source.matches(call).count(), 1, "读更新记录只该有一处");
        let (_, after) = source.split_once(call).unwrap();
        let (args, _) = after.split_once("));").expect("找不到这次调用的结尾");
        let args = args.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            args,
            "&app.package_info().version, updater_support == UpdaterSupport::Supported,"
        );
    }

    // tauri.conf.json、index.html 与前端 TS 无法引用 Rust 常量，产品名只能各写一份，
    // 由这条测试钉住它们与 petalfall-base 的 brand 模块一致。identifier 和 publisher 发布后即成兼容契约，
    // 单独写死：publisher 还决定 NSIS 记安装目录的注册表键，引导程序按它去读。
    #[test]
    fn product_name_is_consistent_across_config_html_and_frontend() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("tauri.conf.json 应是合法 JSON");
        assert_eq!(conf["productName"], APP_NAME_EN);
        assert_eq!(conf["mainBinaryName"], APP_NAME_EN);
        assert_eq!(conf["app"]["windows"][0]["title"], APP_NAME_EN);
        assert_eq!(conf["identifier"], "org.petalfall.launcher");
        assert_eq!(conf["bundle"]["publisher"], "Shinoyuki_Miyako");

        let title = format!("<title>{APP_NAME_EN}</title>");
        assert!(
            include_str!("../../index.html").contains(&title),
            "index.html 缺少 {title}"
        );

        let app_info = include_str!("../../src/lib/app-info.ts");
        for (name, value) in [
            ("APP_NAME", APP_NAME),
            ("APP_NAME_EN", APP_NAME_EN),
            ("APP_NAME_ZH_TW", APP_NAME_ZH_TW),
            ("APP_SLUG", APP_SLUG),
        ] {
            let decl = format!("export const {name} = \"{value}\";");
            assert!(app_info.contains(&decl), "app-info.ts 缺少 {decl}");
        }
    }

    // 主线程的栈保留量由 build.rs 经 /STACK 交给链接器。少了它主线程只有 1 MB 栈，前端调一条 future 大的命令
    // （比如启动前的整合包检查）就栈溢出，整个进程退出。测试程序与 Petalfall.exe 带的是同一条链接参数。
    #[cfg(windows)]
    #[test]
    fn the_main_thread_reserves_8_mib_of_stack() {
        use std::io::Read as _;
        let mut head = [0u8; 4096];
        std::fs::File::open(std::env::current_exe().expect("取测试程序的路径"))
            .expect("打开测试程序")
            .read_exact(&mut head)
            .expect("读 PE 头");
        let pe = u32::from_le_bytes(head[0x3C..0x40].try_into().unwrap()) as usize;
        assert_eq!(&head[pe..pe + 4], b"PE\0\0");
        // 可选头紧跟 4 字节签名与 20 字节文件头；PE32+ 的 SizeOfStackReserve 在可选头偏移 72 处。
        let optional = pe + 24;
        assert_eq!(head[optional..optional + 2], [0x0B, 0x02], "应是 PE32+");
        let at = optional + 72;
        let reserve = u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
        assert_eq!(reserve, 8 * 1024 * 1024);
    }

    // 许可证只在根 Cargo.toml 的 [workspace.package] 写一次；关于页显示的 APP_LICENSE 引用不到
    // Cargo 元数据，由这条测试钉住两边相同，也拦住新加的 crate 忘了继承、各写各的。
    #[test]
    fn license_is_declared_once_for_the_workspace_and_matches_frontend() {
        let license = env!("CARGO_PKG_LICENSE");
        assert_eq!(license, "AGPL-3.0-only");
        let decl = format!("export const APP_LICENSE = \"{license}\";");
        assert!(
            include_str!("../../src/lib/app-info.ts").contains(&decl),
            "app-info.ts 缺少 {decl}"
        );

        let shell_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let crates_dir = shell_dir.join("../../crates");
        let mut manifests = vec![shell_dir.join("Cargo.toml")];
        for entry in std::fs::read_dir(&crates_dir).expect("读 crates 目录") {
            let manifest = entry.expect("读 crates 目录项").path().join("Cargo.toml");
            if manifest.is_file() {
                manifests.push(manifest);
            }
        }
        assert!(
            manifests.len() > 1,
            "{} 下没找到 crate",
            crates_dir.display()
        );
        for manifest in manifests {
            let text = std::fs::read_to_string(&manifest).expect("读 Cargo.toml");
            assert!(
                text.lines()
                    .any(|line| line.trim() == "license.workspace = true"),
                "{} 没有继承 workspace 的 license",
                manifest.display()
            );
        }
    }
}
