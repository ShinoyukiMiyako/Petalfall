//! 自托管签名整合包的身份固定、纪元与序号单调性校验以及背书换钥判定。
//!
//! 规则：
//! - 候选公钥按「当前签名者 -> `next_key` -> `backup_keys`」顺序逐个完整验签，首个通过者即为签名者；
//!   密钥号仅用于在未知签名者错误中称呼对方，不参与密钥等价判定。
//! - 当前签名者命中吊销列表时直接报 [`SignedSyncError::SignerRevoked`]；
//!   背书钥（`next_key` / `backup_keys`）命中吊销列表时拒绝换到它，但保留当前签名者继续工作。
//! - 当前钥签发的清单纪元必须等于绑定纪元；背书钥签发的清单纪元必须严格大于绑定纪元。
//! - 同一纪元内序号必须严格大于已见最高值与已应用值，否则归为 [`IdentityVerdict::NotNewer`] 防回滚。
//! - 换钥后旧公钥不再被接受，即使其签发极大序号也会被拒收。

use petalfall_base::minisign::{SignatureError, SignerKey, signature_key_id, verify_detached};
use petalfall_modpack::sync_manifest::{
    ReleaseStamp, SignedManifest, SyncManifestError, open_signed_manifest,
};
use reqwest::Url;

use super::fetch::FetchedManifest;
use super::{SignedBinding, SignedSyncError};

/// 换钥所经由的背书渠道。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RotationVia {
    NextKey,
    BackupKey,
}

/// 核验拉回清单的身份与单调版本结论。
#[derive(Debug, Clone)]
pub(crate) enum IdentityVerdict {
    /// 当前钥签发、纪元等于绑定纪元、且序号严格大于已见最高值。
    Current(SignedManifest),
    /// 当前钥签发、纪元等于绑定纪元、但不比已见版本更新（重放或无更新）。
    NotNewer,
    /// 背书钥（`next_key` 或 `backup_keys`）签发、且纪元严格大于绑定纪元。
    Rotated {
        manifest: SignedManifest,
        via: RotationVia,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateRole {
    Current,
    Endorsed(RotationVia),
}

/// 按当前绑定、已见最高戳、期望 `pack.id` 与吊销回调，对拉回的清单与签名完成身份与防回滚判定。
pub(crate) fn evaluate(
    binding: &SignedBinding,
    seen: Option<&ReleaseStamp>,
    expected_pack_id: Option<&str>,
    fetched: &FetchedManifest,
    manifest_url: &Url,
    revoked: &dyn Fn(&SignerKey) -> bool,
) -> Result<IdentityVerdict, SignedSyncError> {
    let current_key = SignerKey::from_base64(&binding.signer)
        .map_err(|err| SignedSyncError::Manifest(SyncManifestError::Signature(err)))?;
    if revoked(&current_key) {
        return Err(SignedSyncError::SignerRevoked);
    }

    let mut candidates: Vec<(SignerKey, CandidateRole)> = Vec::new();
    candidates.push((current_key.clone(), CandidateRole::Current));

    if let Some(raw_next) = binding.next_key.as_deref() {
        match SignerKey::from_base64(raw_next) {
            Ok(key) if key != current_key => {
                if revoked(&key) {
                    tracing::warn!(
                        key_id = %key.key_id_hex(),
                        "绑定中的 next_key 已被吊销，拒绝向其换钥"
                    );
                } else {
                    candidates.push((key, CandidateRole::Endorsed(RotationVia::NextKey)));
                }
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(error = %err, "绑定中的 next_key 格式无效，已忽略");
            }
        }
    }

    for raw_backup in &binding.backup_keys {
        match SignerKey::from_base64(raw_backup) {
            Ok(key) if key != current_key => {
                if revoked(&key) {
                    tracing::warn!(
                        key_id = %key.key_id_hex(),
                        "绑定中的备用公钥已被吊销，拒绝向其换钥"
                    );
                } else if !candidates.iter().any(|(existing, _)| existing == &key) {
                    candidates.push((key, CandidateRole::Endorsed(RotationVia::BackupKey)));
                }
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(error = %err, "绑定中的备用公钥格式无效，已忽略");
            }
        }
    }

    let mut matched: Option<(SignerKey, CandidateRole)> = None;
    let mut saw_invalid = false;
    for (candidate, role) in candidates {
        match verify_detached(&fetched.bytes, &fetched.signature, &candidate) {
            Ok(_) => {
                matched = Some((candidate, role));
                break;
            }
            Err(SignatureError::KeyMismatch) => continue,
            Err(SignatureError::Invalid) => {
                saw_invalid = true;
                continue;
            }
            Err(
                err @ (SignatureError::TooLong { .. }
                | SignatureError::Malformed(_)
                | SignatureError::LegacyAlgorithm
                | SignatureError::TrustedComment(_)),
            ) => {
                return Err(SignedSyncError::Manifest(SyncManifestError::Signature(err)));
            }
        }
    }

    let Some((signer, role)) = matched else {
        if saw_invalid {
            return Err(SignedSyncError::Manifest(SyncManifestError::Signature(
                SignatureError::Invalid,
            )));
        }
        return Err(SignedSyncError::UnknownSigner {
            key_id: signature_key_id(&fetched.signature),
        });
    };

    let signed = open_signed_manifest(&fetched.bytes, &fetched.signature, &signer, manifest_url)
        .map_err(SignedSyncError::Manifest)?;
    if let Some(expected) = expected_pack_id
        && signed.manifest.pack.id != expected
    {
        return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
            format!(
                "清单的整合包标识为「{}」，与当前订阅的「{}」不符",
                signed.manifest.pack.id, expected
            ),
        )));
    }
    let stamp = &signed.manifest.release.stamp;
    let floor = match (seen, binding.applied.as_ref()) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };

    match role {
        CandidateRole::Current => {
            if stamp.epoch != binding.epoch {
                return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
                    format!(
                        "当前签名者签发的清单纪元为 {}，与绑定纪元 {} 不符",
                        stamp.epoch, binding.epoch
                    ),
                )));
            }
            if floor.is_some_and(|highest| stamp <= highest) {
                return Ok(IdentityVerdict::NotNewer);
            }
            Ok(IdentityVerdict::Current(signed))
        }
        CandidateRole::Endorsed(via) => {
            if stamp.epoch <= binding.epoch {
                return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
                    format!(
                        "背书换钥清单的纪元为 {}，必须大于当前纪元 {}",
                        stamp.epoch, binding.epoch
                    ),
                )));
            }
            if floor.is_some_and(|highest| stamp <= highest) {
                return Err(SignedSyncError::Manifest(SyncManifestError::Invalid(
                    format!(
                        "背书换钥清单的戳 ({}, {}) 未高于已见版本",
                        stamp.epoch, stamp.serial
                    ),
                )));
            }
            Ok(IdentityVerdict::Rotated {
                manifest: signed,
                via,
            })
        }
    }
}

/// 将核验通过的清单身份更新写回绑定内存副本，返回绑定是否发生变化。
///
/// - `Current`：把清单中的 `next_key` 与 `backup_keys` 写回绑定；
/// - `Rotated`：把 `signer` 与 `epoch` 换成新签名者与新纪元，`next_key` 清空，`backup_keys` 取新清单声明；
/// - `NotNewer`：不改绑定。
pub(crate) fn apply_verdict_to_binding(
    binding: &mut SignedBinding,
    verdict: &IdentityVerdict,
) -> bool {
    match verdict {
        IdentityVerdict::NotNewer => false,
        IdentityVerdict::Current(signed) => {
            let next_key = signed
                .manifest
                .next_key
                .as_ref()
                .map(|key| key.as_base64().to_owned());
            let backup_keys: Vec<String> = signed
                .manifest
                .backup_keys
                .iter()
                .map(|key| key.as_base64().to_owned())
                .collect();
            let changed = binding.next_key != next_key || binding.backup_keys != backup_keys;
            binding.next_key = next_key;
            binding.backup_keys = backup_keys;
            changed
        }
        IdentityVerdict::Rotated {
            manifest: signed, ..
        } => {
            let new_signer = signed.signer.as_base64().to_owned();
            let new_epoch = signed.manifest.release.stamp.epoch;
            let old_signer_key = SignerKey::from_base64(&binding.signer).ok();
            let backup_keys: Vec<String> = signed
                .manifest
                .backup_keys
                .iter()
                .filter(|key| old_signer_key.as_ref() != Some(*key))
                .map(|key| key.as_base64().to_owned())
                .collect();
            binding.signer = new_signer;
            binding.epoch = new_epoch;
            binding.next_key = None;
            binding.backup_keys = backup_keys;
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use petalfall_base::minisign::{GeneratedKey, generate_key, sign_detached};
    use petalfall_modpack::sync_manifest::{parse_sync_manifest, trusted_comment_for};
    use serde_json::json;

    use super::*;
    use crate::pack_signed::{BINDING_SCHEMA, SignedMode};

    const PASS: &str = "unit-test-pass";

    fn manifest_url() -> Url {
        Url::parse("https://pack.lotus.example.org/manifest.json").unwrap()
    }

    fn keypair() -> GeneratedKey {
        generate_key(PASS).unwrap()
    }

    fn binding_for(
        signer: &SignerKey,
        epoch: u64,
        next_key: Option<&SignerKey>,
        backup_keys: &[&SignerKey],
        applied: Option<ReleaseStamp>,
    ) -> SignedBinding {
        SignedBinding {
            schema: BINDING_SCHEMA,
            manifest_url: manifest_url().to_string(),
            signer: signer.as_base64().to_owned(),
            epoch,
            next_key: next_key.map(|k| k.as_base64().to_owned()),
            backup_keys: backup_keys
                .iter()
                .map(|k| k.as_base64().to_owned())
                .collect(),
            mode: SignedMode::Auto,
            groups: Vec::new(),
            known_groups: Vec::new(),
            confirmed_hosts: Vec::new(),
            allow_lan: false,
            paused: false,
            applied,
            recommended_memory_mb: None,
            java_major: None,
            subscribed_at: 1_767_225_600,
            checked_at_ms: None,
        }
    }

    fn sign_manifest(
        key: &GeneratedKey,
        epoch: u64,
        serial: u64,
        next_key: Option<&SignerKey>,
        backup_keys: &[&SignerKey],
    ) -> FetchedManifest {
        sign_manifest_with_pack_id(key, "lotus-pack", epoch, serial, next_key, backup_keys)
    }

    fn sign_manifest_with_pack_id(
        key: &GeneratedKey,
        pack_id: &str,
        epoch: u64,
        serial: u64,
        next_key: Option<&SignerKey>,
        backup_keys: &[&SignerKey],
    ) -> FetchedManifest {
        let mut obj = json!({
            "format": "petalfall-sync",
            "requires": ["sync@1"],
            "pack": { "id": pack_id, "name": "Lotus Pack" },
            "release": { "epoch": epoch, "serial": serial },
            "game": { "minecraft": "1.21.1" },
            "files": []
        });
        if let Some(nk) = next_key {
            obj["next_key"] = json!(nk.as_base64());
        }
        if !backup_keys.is_empty() {
            obj["backup_keys"] = json!(
                backup_keys
                    .iter()
                    .map(|k| k.as_base64())
                    .collect::<Vec<_>>()
            );
        }
        let bytes = serde_json::to_vec_pretty(&obj).unwrap();
        let parsed = parse_sync_manifest(&bytes, &manifest_url()).unwrap();
        let comment = trusted_comment_for(&parsed);
        let signature = sign_detached(&key.secret, PASS, &bytes, &comment).unwrap();
        FetchedManifest { bytes, signature }
    }

    #[test]
    fn current_signer_higher_serial_returns_current_and_same_or_lower_returns_not_newer() {
        let primary = keypair();
        let seen = ReleaseStamp {
            epoch: 1,
            serial: 5,
        };
        let binding = binding_for(&primary.public, 1, None, &[], Some(seen.clone()));

        let newer = sign_manifest(&primary, 1, 6, None, &[]);
        match evaluate(
            &binding,
            Some(&seen),
            Some("lotus-pack"),
            &newer,
            &manifest_url(),
            &|_| false,
        )
        .unwrap()
        {
            IdentityVerdict::Current(signed) => {
                assert_eq!(signed.manifest.release.stamp.serial, 6);
                assert_eq!(signed.signer, primary.public);
            }
            other => panic!("期望 Current，实际为 {other:?}"),
        }

        let same = sign_manifest(&primary, 1, 5, None, &[]);
        assert!(matches!(
            evaluate(
                &binding,
                Some(&seen),
                Some("lotus-pack"),
                &same,
                &manifest_url(),
                &|_| false
            )
            .unwrap(),
            IdentityVerdict::NotNewer
        ));

        let lower = sign_manifest(&primary, 1, 4, None, &[]);
        assert!(matches!(
            evaluate(
                &binding,
                Some(&seen),
                Some("lotus-pack"),
                &lower,
                &manifest_url(),
                &|_| false
            )
            .unwrap(),
            IdentityVerdict::NotNewer
        ));
    }

    #[test]
    fn rotation_via_next_key_and_backup_key_requires_higher_epoch_and_rejects_old_key_afterward() {
        let primary = keypair();
        let next = keypair();
        let backup = keypair();
        let fresh_backup = keypair();
        let seen = ReleaseStamp {
            epoch: 1,
            serial: 10,
        };
        let mut binding = binding_for(
            &primary.public,
            1,
            Some(&next.public),
            &[&backup.public],
            Some(seen.clone()),
        );

        // 纪元未递增的背书钥应被拒收。
        let same_epoch = sign_manifest(&next, 1, 11, None, &[&fresh_backup.public]);
        assert!(matches!(
            evaluate(
                &binding,
                Some(&seen),
                Some("lotus-pack"),
                &same_epoch,
                &manifest_url(),
                &|_| false
            ),
            Err(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
        ));

        // 经 backup_keys 换钥（纪元 +1）成功。
        let backup_rotated = sign_manifest(&backup, 2, 1, None, &[&fresh_backup.public]);
        assert!(matches!(
            evaluate(
                &binding,
                Some(&seen),
                Some("lotus-pack"),
                &backup_rotated,
                &manifest_url(),
                &|_| false
            )
            .unwrap(),
            IdentityVerdict::Rotated {
                via: RotationVia::BackupKey,
                ..
            }
        ));

        // 经 next_key 换钥（纪元 +1）成功并写回绑定。
        let next_rotated = sign_manifest(&next, 2, 1, None, &[&fresh_backup.public]);
        let verdict = evaluate(
            &binding,
            Some(&seen),
            Some("lotus-pack"),
            &next_rotated,
            &manifest_url(),
            &|_| false,
        )
        .unwrap();
        assert!(matches!(
            verdict,
            IdentityVerdict::Rotated {
                via: RotationVia::NextKey,
                ..
            }
        ));
        assert!(apply_verdict_to_binding(&mut binding, &verdict));
        assert_eq!(binding.signer, next.public.as_base64());
        assert_eq!(binding.epoch, 2);
        assert_eq!(binding.next_key, None);
        assert_eq!(
            binding.backup_keys,
            vec![fresh_backup.public.as_base64().to_owned()]
        );

        // 换钥之后旧钥即便签发极大序号也一律拒收（防锁死）。
        let old_huge = sign_manifest(&primary, 2, 999_999, None, &[]);
        let new_seen = ReleaseStamp {
            epoch: 2,
            serial: 1,
        };
        assert!(matches!(
            evaluate(
                &binding,
                Some(&new_seen),
                Some("lotus-pack"),
                &old_huge,
                &manifest_url(),
                &|_| false
            ),
            Err(SignedSyncError::UnknownSigner { .. })
        ));
    }

    #[test]
    fn unendorsed_signer_is_rejected_and_tampered_bytes_report_signature_invalid() {
        let primary = keypair();
        let stranger = keypair();
        let binding = binding_for(&primary.public, 1, None, &[], None);

        let foreign = sign_manifest(&stranger, 1, 2, None, &[]);
        match evaluate(
            &binding,
            None,
            Some("lotus-pack"),
            &foreign,
            &manifest_url(),
            &|_| false,
        )
        .unwrap_err()
        {
            SignedSyncError::UnknownSigner { key_id } => {
                assert_eq!(key_id, Some(stranger.public.key_id_hex()));
            }
            other => panic!("期望 UnknownSigner，实际为 {other:?}"),
        }

        let mut tampered = sign_manifest(&primary, 1, 2, None, &[]);
        tampered.bytes.push(b' ');
        assert!(matches!(
            evaluate(
                &binding,
                None,
                Some("lotus-pack"),
                &tampered,
                &manifest_url(),
                &|_| false
            ),
            Err(SignedSyncError::Manifest(SyncManifestError::Signature(
                SignatureError::Invalid
            )))
        ));
    }

    #[test]
    fn revoked_current_signer_blocks_and_revoked_endorsed_key_is_not_rotated_to() {
        let primary = keypair();
        let backup = keypair();
        let binding = binding_for(&primary.public, 1, None, &[&backup.public], None);

        // 当前签名者被吊销 -> 直接 SignerRevoked。
        let current_manifest = sign_manifest(&primary, 1, 2, None, &[]);
        assert!(matches!(
            evaluate(
                &binding,
                None,
                Some("lotus-pack"),
                &current_manifest,
                &manifest_url(),
                &|k| k == &primary.public
            ),
            Err(SignedSyncError::SignerRevoked)
        ));

        // 仅备用钥被吊销 -> 拒绝换到备用钥（返回 UnknownSigner），当前签名者仍正常工作。
        let rotated_by_revoked_backup = sign_manifest(&backup, 2, 1, None, &[]);
        assert!(matches!(
            evaluate(
                &binding,
                None,
                Some("lotus-pack"),
                &rotated_by_revoked_backup,
                &manifest_url(),
                &|k| k == &backup.public
            ),
            Err(SignedSyncError::UnknownSigner { .. })
        ));
        assert!(matches!(
            evaluate(
                &binding,
                None,
                Some("lotus-pack"),
                &current_manifest,
                &manifest_url(),
                &|k| k == &backup.public
            )
            .unwrap(),
            IdentityVerdict::Current(_)
        ));
    }

    #[test]
    fn current_verdict_updates_endorsement_keys_on_binding() {
        let primary = keypair();
        let next = keypair();
        let backup = keypair();
        let mut binding = binding_for(&primary.public, 1, None, &[], None);

        let fetched = sign_manifest(&primary, 1, 2, Some(&next.public), &[&backup.public]);
        let verdict = evaluate(
            &binding,
            None,
            Some("lotus-pack"),
            &fetched,
            &manifest_url(),
            &|_| false,
        )
        .unwrap();
        assert!(apply_verdict_to_binding(&mut binding, &verdict));
        assert_eq!(binding.next_key.as_deref(), Some(next.public.as_base64()));
        assert_eq!(
            binding.backup_keys,
            vec![backup.public.as_base64().to_owned()]
        );
    }

    #[test]
    fn mismatched_pack_id_is_rejected_for_both_current_and_rotated_signers() {
        let primary = keypair();
        let next = keypair();
        let seen = ReleaseStamp {
            epoch: 1,
            serial: 3,
        };
        let binding = binding_for(
            &primary.public,
            1,
            Some(&next.public),
            &[],
            Some(seen.clone()),
        );

        let wrong_current = sign_manifest_with_pack_id(&primary, "other-pack", 1, 4, None, &[]);
        assert!(matches!(
            evaluate(
                &binding,
                Some(&seen),
                Some("lotus-pack"),
                &wrong_current,
                &manifest_url(),
                &|_| false,
            ),
            Err(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
        ));

        let wrong_rotated = sign_manifest_with_pack_id(&next, "other-pack", 2, 1, None, &[]);
        assert!(matches!(
            evaluate(
                &binding,
                Some(&seen),
                Some("lotus-pack"),
                &wrong_rotated,
                &manifest_url(),
                &|_| false,
            ),
            Err(SignedSyncError::Manifest(SyncManifestError::Invalid(_)))
        ));
    }
}
