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
    revocation_status_with(&facade, &revocations).await
}

pub(crate) async fn revocation_status_with(
    facade: &Facade,
    revocations: &RevocationState,
) -> Result<RevocationStatusDto, CommandError> {
    Ok(revocations.status(facade).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::revocation::tests::{facade_in, sample_list_bytes, TestSigner};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn revocation_status_reports_empty_then_loaded_cache() {
        let dir = tempfile::tempdir().unwrap();
        let facade = facade_in(dir.path());
        let signer = TestSigner::from_seed([33u8; 32], [33u8; 8]);
        let pubkey = signer.public_key_text();

        let empty_state = RevocationState::for_test(pubkey.clone(), vec![]);
        assert_eq!(
            revocation_status_with(&facade, &empty_state).await.unwrap(),
            RevocationStatusDto {
                serial: None,
                issued_at: None,
                fetched_at_ms: None,
            }
        );

        let body = sample_list_bytes(9);
        let sig = signer.sign_ed(&body, "timestamp:1700000009\tfile:revocations.json");
        facade
            .snapshot()
            .await
            .store_revocations(&body, &sig, 1_700_000_009_000)
            .await
            .unwrap();

        let loaded_state = RevocationState::for_test(pubkey, vec![]);
        assert_eq!(
            revocation_status_with(&facade, &loaded_state)
                .await
                .unwrap(),
            RevocationStatusDto {
                serial: Some(9),
                issued_at: Some("2026-12-20T08:00:09Z".into()),
                fetched_at_ms: Some(1_700_000_009_000),
            }
        );
    }
}
