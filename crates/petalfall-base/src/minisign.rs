//! minisign 公钥解析、完整验签、可信注释按键解析与口令加密私钥签名。
//!
//! 本模块同时服务于订阅端（验签）与发布端（生钥、加密私钥、产出预哈希签名）：
//! - 公钥采用 minisign `.pub` 第 2 行的 42 字节标准 base64（算法标记 `Ed`、8 字节密钥号、32 字节 Ed25519 公钥）。
//! - 验签经 `minisign-verify` 校验文件签名与全局签名，只接受预哈希模式（算法标记 `ED`），拒绝旧式 `Ed`。
//! - 密钥相等性与哈希只比较 32 字节公钥（密钥号可被照抄，不参与身份等价判断）。
//! - 签名生成与口令加密私钥采用 `minisign` crate 原生格式；KDF（scrypt）计算较重，异步调用方应放进 `spawn_blocking`。

use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::io::Cursor;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest as _, Sha256};

/// 签名文本允许的最大字节数（4 KiB），防止不受签名保护的不可信注释或尾随数据被恶意填充。
pub const MAX_SIGNATURE_TEXT: usize = 4096;

/// 公钥解码后的固定字节数：2 字节算法标记 `Ed` + 8 字节密钥号 + 32 字节 Ed25519 公钥。
const PUBLIC_KEY_LEN: usize = 42;
/// 签名第 2 行解码后的固定字节数：2 字节算法标记 + 8 字节密钥号 + 64 字节 Ed25519 签名。
const SIGNATURE_LINE_LEN: usize = 74;
/// 加密私钥第 2 行解码后的固定字节数：
/// 2 字节 `Ed` + 2 字节 `Sc` + 2 字节 `B2` + 32 字节 salt + 8 字节 ops + 8 字节 mem + 8 字节 keynum + 64 字节 sk + 32 字节 checksum。
const SECRET_KEY_BYTES_LEN: usize = 158;

const UNTRUSTED_COMMENT_PREFIX: &str = "untrusted comment: ";
const UNTRUSTED_SIGNATURE_COMMENT: &str = "petalfall-sync signature";
const UNTRUSTED_SECRET_KEY_COMMENT: &str = "petalfall-sync secret key";

/// minisign 公钥。相等与哈希只看 32 字节公钥，不看密钥号。
#[derive(Debug, Clone)]
pub struct SignerKey {
    id: [u8; 8],
    key: [u8; 32],
    text: String,
}

impl SignerKey {
    /// 从 minisign 公钥第 2 行的标准 base64（42 字节、56 个字符，算法标记 `Ed`）解析公钥。
    pub fn from_base64(text: &str) -> Result<Self, SignatureError> {
        let bytes = STANDARD
            .decode(text)
            .map_err(|err| SignatureError::Malformed(format!("公钥不是合法的 base64：{err}")))?;
        if bytes.len() != PUBLIC_KEY_LEN {
            return Err(SignatureError::Malformed(format!(
                "公钥解码后为 {} 字节，应为 {PUBLIC_KEY_LEN} 字节",
                bytes.len()
            )));
        }
        if &bytes[0..2] != b"Ed" {
            return Err(SignatureError::Malformed(format!(
                "公钥算法标记应为 Ed，实际为 {}",
                bytes[0..2].escape_ascii()
            )));
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&bytes[2..10]);
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes[10..42]);
        Ok(Self {
            id,
            key,
            text: text.to_owned(),
        })
    }

    /// 返回标准 base64 编码的公钥文本（56 个字符）。
    pub fn as_base64(&self) -> &str {
        &self.text
    }

    /// 返回 32 字节原始 Ed25519 公钥。
    pub fn public_key_bytes(&self) -> &[u8; 32] {
        &self.key
    }

    /// 密钥号，按字节顺序的小写十六进制（16 个字符），仅用于错误提示中称呼签名者。
    pub fn key_id_hex(&self) -> String {
        base16ct::lower::encode_string(&self.id)
    }

    /// 公钥指纹：对 32 字节公钥做 SHA-256 取前 8 字节，小写十六进制，每 4 位一组以空格分开。
    pub fn fingerprint(&self) -> String {
        let digest = Sha256::digest(self.key);
        let hex = base16ct::lower::encode_string(&digest[..8]);
        format!(
            "{} {} {} {}",
            &hex[0..4],
            &hex[4..8],
            &hex[8..12],
            &hex[12..16]
        )
    }
}

impl PartialEq for SignerKey {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for SignerKey {}

impl Hash for SignerKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

/// 通过完整验签后的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSignature {
    pub signer: SignerKey,
    /// 去掉 `trusted comment: ` 前缀之后的可信注释。
    pub trusted_comment: String,
}

/// 完整验签：文件签名（只收预哈希 `ED`）与全局签名都要过。
pub fn verify_detached(
    bytes: &[u8],
    signature_text: &str,
    signer: &SignerKey,
) -> Result<VerifiedSignature, SignatureError> {
    if signature_text.len() > MAX_SIGNATURE_TEXT {
        return Err(SignatureError::TooLong {
            found: signature_text.len(),
            limit: MAX_SIGNATURE_TEXT,
        });
    }

    let mut lines = signature_text.lines();
    let untrusted = lines
        .next()
        .ok_or_else(|| SignatureError::Malformed("缺少不可信注释行".into()))?;
    if !untrusted.starts_with(UNTRUSTED_COMMENT_PREFIX) {
        return Err(SignatureError::Malformed(format!(
            "第 1 行必须以「{UNTRUSTED_COMMENT_PREFIX}」开头"
        )));
    }
    let _sig_line = lines
        .next()
        .ok_or_else(|| SignatureError::Malformed("缺少签名数据行".into()))?;
    let _trusted_line = lines
        .next()
        .ok_or_else(|| SignatureError::Malformed("缺少可信注释行".into()))?;
    let _global_line = lines
        .next()
        .ok_or_else(|| SignatureError::Malformed("缺少全局签名行".into()))?;
    if lines.any(|extra| !extra.is_empty()) {
        return Err(SignatureError::Malformed("签名文本包含多余的非空行".into()));
    }

    let signature = minisign_verify::Signature::decode(signature_text)
        .map_err(|err| SignatureError::Malformed(err.to_string()))?;
    let public_key = minisign_verify::PublicKey::from_base64(signer.as_base64())
        .map_err(|err| SignatureError::Malformed(err.to_string()))?;

    public_key
        .verify(bytes, &signature, false)
        .map_err(|err| match err {
            minisign_verify::Error::UnexpectedKeyId => SignatureError::KeyMismatch,
            minisign_verify::Error::UnexpectedAlgorithm
            | minisign_verify::Error::UnsupportedLegacyMode => SignatureError::LegacyAlgorithm,
            minisign_verify::Error::InvalidSignature => SignatureError::Invalid,
            other => SignatureError::Malformed(other.to_string()),
        })?;

    Ok(VerifiedSignature {
        signer: signer.clone(),
        trusted_comment: signature.trusted_comment().to_owned(),
    })
}

/// 签名文本第 2 行里的密钥号（小写十六进制），只用于报错时称呼未知的签名者；解不开为 `None`。
pub fn signature_key_id(signature_text: &str) -> Option<String> {
    if signature_text.len() > MAX_SIGNATURE_TEXT {
        return None;
    }
    let line2 = signature_text.lines().nth(1)?;
    let bytes = STANDARD.decode(line2).ok()?;
    if bytes.len() != SIGNATURE_LINE_LEN {
        return None;
    }
    if !matches!(&bytes[0..2], b"Ed" | b"ED") {
        return None;
    }
    Some(base16ct::lower::encode_string(&bytes[2..10]))
}

/// 按 tab 分隔解析可信注释里的 `键:值` 字段：键重复、键为空或某段不含冒号即报错。
pub fn trusted_fields(comment: &str) -> Result<BTreeMap<String, String>, SignatureError> {
    if comment.is_empty() {
        return Err(SignatureError::TrustedComment("可信注释为空".into()));
    }
    if comment.contains(['\n', '\r']) {
        return Err(SignatureError::TrustedComment(
            "可信注释不能包含换行符".into(),
        ));
    }

    let mut fields = BTreeMap::new();
    for part in comment.split('\t') {
        let Some((key, value)) = part.split_once(':') else {
            return Err(SignatureError::TrustedComment(format!(
                "字段缺少冒号：{part}"
            )));
        };
        if key.is_empty() {
            return Err(SignatureError::TrustedComment(format!(
                "字段键名为空：{part}"
            )));
        }
        if fields.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(SignatureError::TrustedComment(format!("字段键重复：{key}")));
        }
    }
    Ok(fields)
}

/// 验签与公钥解析错误。
#[derive(Debug, thiserror::Error)]
pub enum SignatureError {
    #[error("签名文本有 {found} 字节，超过上限 {limit} 字节")]
    TooLong { found: usize, limit: usize },
    #[error("公钥或签名的格式不对：{0}")]
    Malformed(String),
    #[error("签名不是这把公钥签的")]
    KeyMismatch,
    #[error("签名用的是旧式算法，只收预哈希签名")]
    LegacyAlgorithm,
    #[error("签名验证失败")]
    Invalid,
    #[error("可信注释格式不对：{0}")]
    TrustedComment(String),
}

/// minisign 私钥文件全文（口令加密）。`Debug` 不打印内容。
#[derive(Clone)]
pub struct EncryptedSecretKey(pub String);

impl fmt::Debug for EncryptedSecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EncryptedSecretKey([REDACTED])")
    }
}

/// 生成的新密钥对：公钥与口令加密后的私钥全文。
#[derive(Debug, Clone)]
pub struct GeneratedKey {
    pub public: SignerKey,
    pub secret: EncryptedSecretKey,
}

/// 生成一对钥匙，私钥用口令加密。KDF 很重，调用方应放进 `spawn_blocking`。
pub fn generate_key(passphrase: &str) -> Result<GeneratedKey, SigningError> {
    let keypair = minisign::KeyPair::generate_encrypted_keypair(Some(passphrase.to_owned()))
        .map_err(|err| SigningError::Failed(err.to_string()))?;
    let public = SignerKey::from_base64(&keypair.pk.to_base64())
        .map_err(|err| SigningError::Failed(err.to_string()))?;
    let secret_box = keypair
        .sk
        .to_box(Some(UNTRUSTED_SECRET_KEY_COMMENT))
        .map_err(|err| SigningError::Failed(err.to_string()))?;
    Ok(GeneratedKey {
        public,
        secret: EncryptedSecretKey(secret_box.into_string()),
    })
}

/// 已经用口令解开的私钥。`Debug` 不打印内容。
#[derive(Clone)]
pub struct UnlockedSecretKey(minisign::SecretKey);

impl fmt::Debug for UnlockedSecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockedSecretKey([REDACTED])")
    }
}

impl UnlockedSecretKey {
    /// 私钥明文，不需要口令就能签名：只能交给另有加密的存储，不能直接写盘。
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.to_bytes()
    }

    /// 从 [`Self::to_bytes`] 的结果还原。
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SigningError> {
        if bytes.len() != SECRET_KEY_BYTES_LEN {
            return Err(SigningError::Malformed(format!(
                "私钥为 {} 字节，应为 {SECRET_KEY_BYTES_LEN} 字节",
                bytes.len()
            )));
        }
        let sk = minisign::SecretKey::from_bytes(bytes)
            .map_err(|err| SigningError::Malformed(err.to_string()))?;
        // 这里判的是校验和：对不上说明内容坏了，或者根本没解开过
        if sk.is_encrypted() {
            return Err(SigningError::Malformed("私钥的校验和不对".into()));
        }
        Ok(Self(sk))
    }

    pub fn public_key(&self) -> Result<SignerKey, SigningError> {
        let pk = minisign::PublicKey::from_secret_key(&self.0)
            .map_err(|err| SigningError::Malformed(err.to_string()))?;
        SignerKey::from_base64(&pk.to_base64())
            .map_err(|err| SigningError::Malformed(err.to_string()))
    }

    /// 产出预哈希签名的全文；可信注释不得含换行。
    pub fn sign(&self, bytes: &[u8], trusted_comment: &str) -> Result<String, SigningError> {
        if trusted_comment.contains(['\n', '\r']) {
            return Err(SigningError::Failed("可信注释不能包含换行符".into()));
        }
        let sig_box = minisign::sign(
            None,
            &self.0,
            Cursor::new(bytes),
            Some(trusted_comment),
            Some(UNTRUSTED_SIGNATURE_COMMENT),
        )
        .map_err(|err| SigningError::Failed(err.to_string()))?;
        let text = sig_box.into_string();
        if text.len() > MAX_SIGNATURE_TEXT {
            return Err(SigningError::Failed(format!(
                "生成的签名文本有 {} 字节，超过上限 {MAX_SIGNATURE_TEXT} 字节",
                text.len()
            )));
        }
        Ok(text)
    }
}

/// 用口令解开私钥。KDF 很重，异步调用方应放进 `spawn_blocking`。
pub fn unlock_secret_key(
    secret: &EncryptedSecretKey,
    passphrase: &str,
) -> Result<UnlockedSecretKey, SigningError> {
    decrypt_secret_key(secret, passphrase).map(UnlockedSecretKey)
}

/// 解开私钥签名，产出预哈希签名的全文；可信注释不得含换行。
pub fn sign_detached(
    secret: &EncryptedSecretKey,
    passphrase: &str,
    bytes: &[u8],
    trusted_comment: &str,
) -> Result<String, SigningError> {
    unlock_secret_key(secret, passphrase)?.sign(bytes, trusted_comment)
}

/// 解开私钥取出它的公钥：导入备份时核对口令与钥匙。
pub fn public_key_of(
    secret: &EncryptedSecretKey,
    passphrase: &str,
) -> Result<SignerKey, SigningError> {
    unlock_secret_key(secret, passphrase)?.public_key()
}

/// 校验加密私钥的外层文本结构并用口令解密。错误信息绝不包含口令本身。
fn decrypt_secret_key(
    secret: &EncryptedSecretKey,
    passphrase: &str,
) -> Result<minisign::SecretKey, SigningError> {
    let mut lines = secret.0.lines();
    let comment = lines
        .next()
        .ok_or_else(|| SigningError::Malformed("缺少私钥注释行".into()))?;
    if !comment.starts_with(UNTRUSTED_COMMENT_PREFIX) {
        return Err(SigningError::Malformed(format!(
            "第 1 行必须以「{UNTRUSTED_COMMENT_PREFIX}」开头"
        )));
    }
    let encoded = lines
        .next()
        .ok_or_else(|| SigningError::Malformed("缺少私钥数据行".into()))?;
    if lines.any(|extra| !extra.is_empty()) {
        return Err(SigningError::Malformed("私钥文本包含多余的非空行".into()));
    }
    let raw = STANDARD
        .decode(encoded.trim())
        .map_err(|err| SigningError::Malformed(format!("私钥数据不是合法的 base64：{err}")))?;
    if raw.len() != SECRET_KEY_BYTES_LEN {
        return Err(SigningError::Malformed(format!(
            "私钥解码后为 {} 字节，应为 {SECRET_KEY_BYTES_LEN} 字节",
            raw.len()
        )));
    }
    if &raw[0..2] != b"Ed" {
        return Err(SigningError::Malformed("不支持的私钥签名算法标记".into()));
    }
    if &raw[2..4] != b"Sc" {
        return Err(SigningError::Malformed("私钥未采用 scrypt 口令加密".into()));
    }
    if &raw[4..6] != b"B2" {
        return Err(SigningError::Malformed("不支持的私钥校验和算法".into()));
    }

    let sk_box = minisign::SecretKeyBox::from_string(&secret.0)
        .map_err(|err| SigningError::Malformed(err.to_string()))?;
    sk_box
        .into_secret_key(Some(passphrase.to_owned()))
        .map_err(|err| match err.kind() {
            minisign::ErrorKind::Verify => SigningError::WrongPassphrase,
            minisign::ErrorKind::Io | minisign::ErrorKind::Encoding | minisign::ErrorKind::KDF => {
                SigningError::Malformed(err.to_string())
            }
            _ => SigningError::Failed(err.to_string()),
        })
}

/// 私钥加解密与签名错误。
#[derive(Debug, thiserror::Error)]
pub enum SigningError {
    #[error("口令不对")]
    WrongPassphrase,
    #[error("私钥文件格式不对：{0}")]
    Malformed(String),
    #[error("签名失败：{0}")]
    Failed(String),
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    // minisign-verify 文档里的公开测试向量（公钥、内容 `test`、预哈希 `ED` 与旧式 `Ed` 签名）。
    const DOC_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const DOC_PREHASHED_SIG: &str = "\
untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1633700835\tfile:test\tprehashed
wLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";
    const DOC_LEGACY_SIG: &str = "\
untrusted comment: signature from minisign secret key
RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=
trusted comment: timestamp:1555779966\tfile:test
QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";

    fn make_key(id: [u8; 8], key: [u8; 32]) -> SignerKey {
        let mut raw = Vec::with_capacity(PUBLIC_KEY_LEN);
        raw.extend_from_slice(b"Ed");
        raw.extend_from_slice(&id);
        raw.extend_from_slice(&key);
        SignerKey::from_base64(&STANDARD.encode(raw)).unwrap()
    }

    #[test]
    fn doc_prehashed_vector_verifies_and_rejects_tampered_bytes() {
        let signer = SignerKey::from_base64(DOC_PUBKEY).unwrap();
        assert_eq!(signer.as_base64(), DOC_PUBKEY);
        assert_eq!(signer.key_id_hex(), "1fe8b442180f62e7");
        assert_eq!(
            signature_key_id(DOC_PREHASHED_SIG).as_deref(),
            Some("1fe8b442180f62e7")
        );

        let verified = verify_detached(b"test", DOC_PREHASHED_SIG, &signer).unwrap();
        assert_eq!(verified.signer, signer);
        assert_eq!(
            verified.trusted_comment,
            "timestamp:1633700835\tfile:test\tprehashed"
        );

        // 改一个字节必须验证失败。
        assert!(matches!(
            verify_detached(b"Test", DOC_PREHASHED_SIG, &signer),
            Err(SignatureError::Invalid)
        ));
    }

    #[test]
    fn verify_rejects_wrong_key_legacy_algorithm_and_oversized_text() {
        let signer = SignerKey::from_base64(DOC_PUBKEY).unwrap();

        // 换一把公钥（密钥号不同）报 KeyMismatch。
        let other = make_key([0x11; 8], [0x22; 32]);
        assert!(matches!(
            verify_detached(b"test", DOC_PREHASHED_SIG, &other),
            Err(SignatureError::KeyMismatch)
        ));

        // 密钥号相同但 32 字节公钥不同时，Ed25519 验签失败，报 Invalid。
        let same_id_other_key = make_key(signer.id, [0x33; 32]);
        assert!(matches!(
            verify_detached(b"test", DOC_PREHASHED_SIG, &same_id_other_key),
            Err(SignatureError::Invalid)
        ));

        // 旧式 Ed 签名一律拒收并报 LegacyAlgorithm。
        assert!(matches!(
            verify_detached(b"test", DOC_LEGACY_SIG, &signer),
            Err(SignatureError::LegacyAlgorithm)
        ));

        // 超过 MAX_SIGNATURE_TEXT 报 TooLong。
        let huge = format!(
            "untrusted comment: {}\n{}",
            "a".repeat(MAX_SIGNATURE_TEXT),
            DOC_PREHASHED_SIG
        );
        assert!(matches!(
            verify_detached(b"test", &huge, &signer),
            Err(SignatureError::TooLong {
                found,
                limit: MAX_SIGNATURE_TEXT
            }) if found > MAX_SIGNATURE_TEXT
        ));
        assert_eq!(signature_key_id(&huge), None);
    }

    #[test]
    fn signer_key_equality_hash_and_fingerprint_depend_only_on_32_byte_key() {
        let key_a = make_key([1; 8], [0xaa; 32]);
        let key_a_diff_id = make_key([2; 8], [0xaa; 32]);
        let key_b_same_id = make_key([1; 8], [0xbb; 32]);

        assert_eq!(key_a, key_a_diff_id);
        assert_ne!(key_a, key_b_same_id);
        assert_eq!(key_a.fingerprint(), key_a_diff_id.fingerprint());
        assert_ne!(key_a.fingerprint(), key_b_same_id.fingerprint());

        let mut set = HashSet::new();
        set.insert(key_a.clone());
        assert!(set.contains(&key_a_diff_id));
        assert!(!set.contains(&key_b_same_id));

        // 验证指纹精确值：SHA-256([0xaa; 32]) 前 8 字节，每 4 位一组小写十六进制。
        let digest = Sha256::digest([0xaa; 32]);
        let hex = base16ct::lower::encode_string(&digest[..8]);
        assert_eq!(
            key_a.fingerprint(),
            format!(
                "{} {} {} {}",
                &hex[0..4],
                &hex[4..8],
                &hex[8..12],
                &hex[12..16]
            )
        );
    }

    #[test]
    fn signer_key_from_base64_rejects_bad_inputs() {
        assert!(matches!(
            SignerKey::from_base64("not-valid-base64!!!"),
            Err(SignatureError::Malformed(_))
        ));
        // 长度不对。
        assert!(matches!(
            SignerKey::from_base64(&STANDARD.encode([0u8; 41])),
            Err(SignatureError::Malformed(_))
        ));
        // 算法标记不是 Ed。
        let mut wrong_alg = [0u8; PUBLIC_KEY_LEN];
        wrong_alg[0..2].copy_from_slice(b"ED");
        assert!(matches!(
            SignerKey::from_base64(&STANDARD.encode(wrong_alg)),
            Err(SignatureError::Malformed(_))
        ));
    }

    #[test]
    fn trusted_fields_parses_valid_and_rejects_duplicate_or_missing_colon() {
        let fields = trusted_fields(
            "format:petalfall-sync\tpack:lotus-survival\tepoch:1\tserial:42\textra:a:b",
        )
        .unwrap();
        assert_eq!(
            fields.get("format").map(String::as_str),
            Some("petalfall-sync")
        );
        assert_eq!(
            fields.get("pack").map(String::as_str),
            Some("lotus-survival")
        );
        assert_eq!(fields.get("epoch").map(String::as_str), Some("1"));
        assert_eq!(fields.get("serial").map(String::as_str), Some("42"));
        assert_eq!(fields.get("extra").map(String::as_str), Some("a:b"));

        // 键重复报错。
        assert!(matches!(
            trusted_fields("pack:a\tpack:b"),
            Err(SignatureError::TrustedComment(_))
        ));
        // 某段不含冒号报错。
        assert!(matches!(
            trusted_fields("format:petalfall-sync\tprehashed"),
            Err(SignatureError::TrustedComment(_))
        ));
        // 键为空或注释为空报错。
        assert!(matches!(
            trusted_fields(":value"),
            Err(SignatureError::TrustedComment(_))
        ));
        assert!(matches!(
            trusted_fields(""),
            Err(SignatureError::TrustedComment(_))
        ));
    }

    #[test]
    fn generate_sign_verify_roundtrip_and_passphrase_errors() {
        let pass = "lotus-passphrase-123";
        let generated = generate_key(pass).unwrap();

        // Debug 不泄露私钥全文或口令。
        let debug_text = format!("{:?}", generated.secret);
        assert!(!debug_text.contains(&generated.secret.0));
        assert!(!debug_text.contains(pass));
        assert!(
            generated
                .secret
                .0
                .starts_with("untrusted comment: petalfall-sync secret key\n")
        );

        // 正确口令取出公钥与生成时一致。
        let recovered = public_key_of(&generated.secret, pass).unwrap();
        assert_eq!(recovered, generated.public);
        assert_eq!(recovered.as_base64(), generated.public.as_base64());

        // 签名并验签往返。
        let payload = b"{\"format\":\"petalfall-sync\"}";
        let comment = "format:petalfall-sync\tpack:lotus\tepoch:1\tserial:1";
        let sig_text = sign_detached(&generated.secret, pass, payload, comment).unwrap();
        assert!(sig_text.starts_with("untrusted comment: petalfall-sync signature\n"));
        assert_eq!(
            signature_key_id(&sig_text).as_deref(),
            Some(generated.public.key_id_hex().as_str())
        );

        let verified = verify_detached(payload, &sig_text, &generated.public).unwrap();
        assert_eq!(verified.signer, generated.public);
        assert_eq!(verified.trusted_comment, comment);

        // 改一个字节验不过。
        assert!(matches!(
            verify_detached(
                b"{\"format\":\"petalfall-sync!\"}",
                &sig_text,
                &generated.public
            ),
            Err(SignatureError::Invalid)
        ));

        // 口令错报 WrongPassphrase，且错误信息不含口令。
        let wrong = "definitely-wrong-secret";
        let err = sign_detached(&generated.secret, wrong, payload, comment).unwrap_err();
        assert!(matches!(err, SigningError::WrongPassphrase));
        assert!(!err.to_string().contains(wrong));

        assert!(matches!(
            public_key_of(&generated.secret, wrong),
            Err(SigningError::WrongPassphrase)
        ));

        // 可信注释含换行拒绝签名。
        assert!(matches!(
            sign_detached(&generated.secret, pass, payload, "a:1\nb:2"),
            Err(SigningError::Failed(_))
        ));

        // 损坏私钥报 Malformed。
        assert!(matches!(
            public_key_of(&EncryptedSecretKey("garbage".into()), pass),
            Err(SigningError::Malformed(_))
        ));
    }

    /// 免密授权存的就是这份字节：还原后不要口令就能签，公钥不变；没解开过的私钥不能冒充解开过的。
    #[test]
    fn unlocked_key_round_trips_through_bytes_and_rejects_a_locked_one() {
        let generated = generate_key("unlock-pass").unwrap();
        let unlocked = unlock_secret_key(&generated.secret, "unlock-pass").unwrap();
        let restored = UnlockedSecretKey::from_bytes(&unlocked.to_bytes()).unwrap();

        assert_eq!(restored.public_key().unwrap(), generated.public);
        let signature = restored.sign(b"payload", "serial:1").unwrap();
        let verified = verify_detached(b"payload", &signature, &generated.public).unwrap();
        assert_eq!(verified.trusted_comment, "serial:1");

        let locked = STANDARD
            .decode(generated.secret.0.lines().nth(1).unwrap())
            .unwrap();
        assert!(matches!(
            UnlockedSecretKey::from_bytes(&locked),
            Err(SigningError::Malformed(_))
        ));
        assert!(matches!(
            UnlockedSecretKey::from_bytes(&locked[1..]),
            Err(SigningError::Malformed(_))
        ));
        assert_eq!(format!("{unlocked:?}"), "UnlockedSecretKey([REDACTED])");
    }
}
