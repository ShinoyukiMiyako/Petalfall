//! IPC 命令，按领域分文件；lib.rs 的 `generate_handler!` 按同样的领域分块注册。
//!
//! 共同约定：
//! - 命令一律 async，错误类型一律 [`CommandError`]（序列化为 `{ code, message, detail? }`）。
//! - 门面的取用规矩见 [`crate::facade`]：内存读用 `read`，改配置用 `write`，等网络或扫盘用 `snapshot`。
//! - 长命令带 `task_id` 参数，经 [`crate::tasks::TaskRegistry`] 登记以便取消，进度经
//!   [`crate::events::CoreEventForwarder`] 推送并带上 `task_id`。

pub mod accounts;
pub mod appearance;
pub mod art;
pub mod capes;
pub mod config;
pub mod crash_bisect;
pub mod data_packs;
pub mod diagnostics;
pub mod discover;
pub mod disk_usage;
pub mod error;
pub mod foreign;
pub mod game_settings;
pub mod hidden_versions;
pub mod history;
pub mod instance_clone;
pub mod instance_upgrade;
pub mod instances;
pub mod java;
pub mod launch;
pub mod local_files;
pub mod modpack;
pub mod modpack_sync;
pub mod mods;
pub mod news;
pub mod pack_follow;
pub mod pack_gate;
pub mod pack_publish;
pub mod pack_publish_keys;
pub mod pack_signed;
pub mod packs;
pub mod plugins;
pub mod resource_hub;
pub mod revocation;
pub mod screenshots;
pub mod servers;
pub mod shortcuts;
pub mod skins;
pub mod system;
pub mod tasks;
pub mod ui_shape;
pub(crate) mod update_channels;
pub(crate) mod update_head;
pub(crate) mod update_package;
pub(crate) mod update_slot;
pub(crate) mod update_sources;
pub(crate) mod update_stall;
pub(crate) mod update_switch;
pub mod updater;
pub mod window;
pub mod worlds;

pub use error::CommandError;
