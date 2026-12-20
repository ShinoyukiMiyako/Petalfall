//! 平台整合包的就地更新：把实例里属于整合包的文件对齐到平台上的另一个版本。
//!
//! 只动归属账本（`sync-state.json`）里记着的文件，账本外的文件一个字节不改。一次更新分四段：计划（期望状态、
//! 账本与盘上三方逐个落点合并，按目录的策略决定每个文件怎么处理）、暂存（下载与解出到实例的 `.petalfall/`
//! 下并校验）、应用（先写应用日志，再逐步同卷改名：旧文件改名进备份，新文件从暂存区改名进来）、收尾（补齐账本、
//! 改写 `modpack.json`、追加更新记录、删日志）。中途断掉时日志还在，由续做逐步核对后做完或移回。
//!
//! 落盘的五种文件都在实例的 `.petalfall/` 下（见 [`store`]），随实例移动；它们是新文件，旧版本不读，不加数据格式号。

pub mod admin;
pub mod adopt;
pub mod apply;
pub mod backfill;
pub mod backups;
pub mod delist;
pub mod disk;
pub mod error;
pub mod hash;
pub mod import_ledger;
pub mod loader;
pub mod model;
pub mod planner;
pub mod policy;
pub mod probe;
pub mod resume;
pub mod sniff;
pub mod source_modrinth;
pub mod staging;
pub mod steps;
pub mod store;
pub mod summary;
pub mod task;

pub use error::SyncError;
pub use model::{
    BackupClear, BackupUsage, FinishMode, ManagedMod, PendingApply, PlanChoices, PlannedUpdate,
    SyncOutcome, SyncStatus, UpdateRequest, UpdateTarget, VersionChoice,
};
pub use store::{FollowLevel, HistoryEntry};
