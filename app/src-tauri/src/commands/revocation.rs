//! 维护者吊销列表状态查询命令。

use tauri::State;

use crate::commands::CommandError;
use crate::facade::Facade;
use crate::revocation::{RevocationState, RevocationStatusDto};

/// 本机已验签的维护者吊销列表状态（编号、签发时间、最近拉取时刻）。
#[tauri::command]
pub async fn revocation_status(
    facade: State<'_, Facade>,
    revocations: State<'_, RevocationState>,
) -> Result<RevocationStatusDto, CommandError> {
    Ok(revocations.status(&facade).await)
}
