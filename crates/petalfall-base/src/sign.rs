//! minisign（Ed25519，预哈希的 ED 算法）分离签名的校验、可信注释的「键:值」解析与给人看的公钥指纹。
//! 插件包、插件索引与维护者吊销列表共用；自更新另有自己的一份（外壳的 update_head.rs），不动它。

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

/// minisign 公钥 base64 解出的字节：2 字节算法标记、8 字节密钥号、32 字节 Ed25519 公钥。
const PUBLIC_KEY_BYTES: usize = 42;
const KEY_OFFSET: usize = 10;
/// 给人看的指纹取 SHA-256 的前 128 位。
const FINGERPRINT_HEX_CHARS: usize = 32;
const FINGERPRINT_GROUP: usize = 4;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SignError {
    #[error("公钥无法解析：{0}")]
    PublicKey(String),
    #[error("签名无法解析：{0}")]
    Signature(String),
    #[error("签名与内容不匹配")]
    Mismatch,
    #[error("可信注释缺少字段 {0}")]
    MissingField(&'static str),
    #[error("可信注释的字段 {0} 重复出现")]
    DuplicateField(&'static str),
}

/// 用 `public_key`（minisign 公钥的 base64 那一行）校验 `signature`（.minisig 全文）是否覆盖 `bytes`。
/// 只认预哈希签名（allow_legacy = false）。返回已由全局签名保护的可信注释。
pub fn verify(public_key: &str, signature: &str, bytes: &[u8]) -> Result<String, SignError> {
    let key = minisign_verify::PublicKey::from_base64(public_key)
        .map_err(|err| SignError::PublicKey(err.to_string()))?;
    let signature = minisign_verify::Signature::decode(signature)
        .map_err(|err| SignError::Signature(err.to_string()))?;
    match key.verify(bytes, &signature, false) {
        Ok(()) => Ok(signature.trusted_comment().to_owned()),
        // 旧式（不预哈希）的签名：签名本身可能是对的，但这里只收预哈希的，说成「不匹配」会误导排查。
        Err(minisign_verify::Error::UnexpectedAlgorithm) => {
            Err(SignError::Signature("只接受预哈希（ED）签名".to_owned()))
        }
        // 密钥号不同与签名验不过都是「这把钥没签过这份内容」。
        Err(_) => Err(SignError::Mismatch),
    }
}

/// 可信注释按 ASCII 空白切成若干「键:值」，取 `required` 里每个键的值：缺一个或出现两次都报错，不认识的键忽略
/// （设计稿 6.5：以后往注释里加键，已发出的版本照样验得过）。签名时写成 `-t "id:x version:y api:z"`。
pub fn trusted_fields<'a>(
    comment: &'a str,
    required: &[&'static str],
) -> Result<BTreeMap<&'static str, &'a str>, SignError> {
    let mut fields = BTreeMap::new();
    for word in comment.split_ascii_whitespace() {
        let Some((key, value)) = word.split_once(':') else {
            continue;
        };
        let Some(&wanted) = required.iter().find(|wanted| **wanted == key) else {
            continue;
        };
        if fields.insert(wanted, value).is_some() {
            return Err(SignError::DuplicateField(wanted));
        }
    }
    if let Some(missing) = required.iter().find(|key| !fields.contains_key(*key)) {
        return Err(SignError::MissingField(missing));
    }
    Ok(fields)
}

/// 公钥 32 字节的 SHA-256，64 个十六进制小写字符。吊销匹配与比较用它，绝不用 8 字节的密钥号。
pub fn key_sha256(public_key: &str) -> Result<String, SignError> {
    let bytes = STANDARD
        .decode(public_key)
        .map_err(|err| SignError::PublicKey(err.to_string()))?;
    if bytes.len() != PUBLIC_KEY_BYTES {
        return Err(SignError::PublicKey(format!(
            "长度应为 {PUBLIC_KEY_BYTES} 字节，实际 {}",
            bytes.len()
        )));
    }
    if &bytes[..2] != b"Ed" {
        return Err(SignError::PublicKey("不是 Ed25519 公钥".to_owned()));
    }
    Ok(base16ct::lower::encode_string(&Sha256::digest(
        &bytes[KEY_OFFSET..],
    )))
}

/// 给人看的指纹：`key_sha256` 的前 32 个字符（128 位），每 4 个一组以空格隔开。
pub fn fingerprint(public_key: &str) -> Result<String, SignError> {
    let digest = key_sha256(public_key)?;
    let groups: Vec<&str> = digest.as_bytes()[..FINGERPRINT_HEX_CHARS]
        .chunks(FINGERPRINT_GROUP)
        .map(|group| std::str::from_utf8(group).expect("十六进制字符都是 ASCII"))
        .collect();
    Ok(groups.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    // 测试钥与签名由一次性脚本按 minisign 的格式生成（Ed25519 私钥种子分别是 0..32 与 32..64，
    // 密钥号 0102030405060708 与 1112131415161718），签的都是 PAYLOAD。
    const PAYLOAD: &[u8] = b"petalfall plugin package fixture\n";
    const KEY_A: &str = "RWQBAgMEBQYHCAOhB7/zzhC+HXDdGOdLwJln5NYwm6UNXx3chmQSVTG4";
    const KEY_B: &str = "RWQREhMUFRYXGCmsuuFBvMrwsi4alNNNC8c2HlJtC/4SyJeUvJMilm3X";
    const COMMENT: &str = "id:org.example.notice-board version:1.4.0 api:1";
    const SIG_A: &str = "untrusted comment: signature from minisign secret key
RUQBAgMEBQYHCKhWkz5Gt8I7vQ2vkM1OaX0IuSyOTTQBPwV7bR4bgPem2sEFK4xov9uiZQ+ccYpP3JjEWDC/TwAbDFUMSTmnPws=
trusted comment: id:org.example.notice-board version:1.4.0 api:1
Ugs2V+jSycOXFK47qwkY25h3A5cFMSJwnBsp6YrWL1W3+sewLVQ63B1q3YOI4MTTr7NGHK0BiXi/KNvThEX0Bw==
";
    const SIG_B: &str = "untrusted comment: signature from minisign secret key
RUQREhMUFRYXGErcA6JKLc4XW6YiWtSCCkMYFvD9wMkDNlMKgCsr7h48TwtpSFe4hqqvAnT/T7KC2ql4BoSbhOGJxhRI6mM9VAc=
trusted comment: id:org.example.notice-board version:1.4.0 api:1
kPsJV1lL2dYYiv0yzm+FwmVHwCYmIBe7+dcoWPGFMzErOOVO/hrJMauvnVAiNvSfegihxDuH/Krx09SQt2PnAA==
";
    /// 同一把钥 A 的旧式签名（算法标记 Ed，不预哈希）。
    const SIG_A_LEGACY: &str = "untrusted comment: signature from minisign secret key
RWQBAgMEBQYHCPGI4zdn/CfUAESg9iIPsQiHCdMQZBL12a2xjHqk604T0wE+OYDTIQcDUrEd5DhE5adsubwJFyNLTyV4C8+xNQI=
trusted comment: id:org.example.notice-board version:1.4.0 api:1
C20ORz24ee6F3yKHf2VDW+MPSqEaMJBKkwRO+DyHAiWHW4HknDHgiDQBrinsTxqq8GXE9M7nwW61JqGX/ClKDw==
";
    const SHA256_A: &str = "56475aa75463474c0285df5dbf2bcab73da651358839e9b77481b2eab107708c";
    const SHA256_B: &str = "24f6ed6acbfe1009c030d7ca567c33ca4830911498236b5561a6c82abec5de28";

    /// 钥 A 的密钥号拼上钥 B 的公钥：minisign-verify 只靠密钥号挑钥，指纹必须看公钥本身。
    fn key_a_id_with_key_b() -> String {
        let a = STANDARD.decode(KEY_A).unwrap();
        let b = STANDARD.decode(KEY_B).unwrap();
        let mut forged = a[..KEY_OFFSET].to_vec();
        forged.extend_from_slice(&b[KEY_OFFSET..]);
        STANDARD.encode(forged)
    }

    #[test]
    fn valid_signature_returns_its_trusted_comment() {
        assert_eq!(verify(KEY_A, SIG_A, PAYLOAD), Ok(COMMENT.to_owned()));
        assert_eq!(verify(KEY_B, SIG_B, PAYLOAD), Ok(COMMENT.to_owned()));
    }

    #[test]
    fn changed_content_fails() {
        let mut tampered = PAYLOAD.to_vec();
        tampered[0] ^= 1;
        assert_eq!(verify(KEY_A, SIG_A, &tampered), Err(SignError::Mismatch));
    }

    #[test]
    fn another_key_fails() {
        assert_eq!(verify(KEY_B, SIG_A, PAYLOAD), Err(SignError::Mismatch));
        // 密钥号对得上、公钥不是签名的那把：签名验不过。
        assert_eq!(
            verify(&key_a_id_with_key_b(), SIG_A, PAYLOAD),
            Err(SignError::Mismatch)
        );
    }

    #[test]
    fn edited_trusted_comment_fails() {
        let edited = SIG_A.replace("version:1.4.0", "version:9.9.9");
        assert_ne!(edited, SIG_A);
        assert_eq!(verify(KEY_A, &edited, PAYLOAD), Err(SignError::Mismatch));
    }

    #[test]
    fn legacy_signature_and_garbage_are_unparsable_not_mismatched() {
        assert!(matches!(
            verify(KEY_A, SIG_A_LEGACY, PAYLOAD),
            Err(SignError::Signature(_))
        ));
        assert!(matches!(
            verify(KEY_A, "不是签名", PAYLOAD),
            Err(SignError::Signature(_))
        ));
        assert!(matches!(
            verify("不是公钥", SIG_A, PAYLOAD),
            Err(SignError::PublicKey(_))
        ));
    }

    #[test]
    fn trusted_fields_take_required_keys_and_ignore_the_rest() {
        let fields = trusted_fields(
            "timestamp:1733000000 id:org.example.a  version:1.0.0\tapi:1 note",
            &["id", "version", "api"],
        )
        .unwrap();
        assert_eq!(
            fields,
            BTreeMap::from([("api", "1"), ("id", "org.example.a"), ("version", "1.0.0")])
        );
    }

    #[test]
    fn trusted_fields_reject_missing_and_duplicate_keys() {
        assert_eq!(
            trusted_fields("id:a version:1.0.0", &["id", "version", "api"]),
            Err(SignError::MissingField("api"))
        );
        assert_eq!(
            trusted_fields("serial:3 serial:4", &["serial"]),
            Err(SignError::DuplicateField("serial"))
        );
        // 同名但没有冒号的词不算出现过。
        assert_eq!(
            trusted_fields("serial", &["serial"]),
            Err(SignError::MissingField("serial"))
        );
    }

    #[test]
    fn key_sha256_hashes_the_public_key_not_the_key_id() {
        assert_eq!(key_sha256(KEY_A).unwrap(), SHA256_A);
        assert_eq!(key_sha256(KEY_B).unwrap(), SHA256_B);
        let forged = key_a_id_with_key_b();
        assert_eq!(key_sha256(&forged).unwrap(), SHA256_B);
        assert_ne!(key_sha256(&forged).unwrap(), key_sha256(KEY_A).unwrap());
    }

    #[test]
    fn fingerprint_is_the_first_128_bits_in_groups_of_four() {
        assert_eq!(
            fingerprint(KEY_A).unwrap(),
            "5647 5aa7 5463 474c 0285 df5d bf2b cab7"
        );
    }

    #[test]
    fn malformed_public_keys_have_no_fingerprint() {
        assert!(matches!(key_sha256("@@@"), Err(SignError::PublicKey(_))));
        assert!(matches!(
            key_sha256(&STANDARD.encode([0u8; 41])),
            Err(SignError::PublicKey(_))
        ));
        let mut not_ed = STANDARD.decode(KEY_A).unwrap();
        not_ed[..2].copy_from_slice(b"XX");
        assert!(matches!(
            fingerprint(&STANDARD.encode(not_ed)),
            Err(SignError::PublicKey(_))
        ));
    }
}
