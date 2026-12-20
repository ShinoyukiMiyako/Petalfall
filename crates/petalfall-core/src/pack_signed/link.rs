//! 自托管签名整合包订阅链接解析、生成与签名地址推导。
//!
//! 链接格式：`<清单地址>#petalfall-key=<公钥>`。
//! - 清单地址必须是 `http` 或 `https`、不带用户信息、路径不以 `/` 结尾。
//! - 片段按 `&` 分成 `键=值`，`petalfall-key` 必须恰好出现一次，值先做百分号解码再按
//!   minisign 42 字节标准 base64 公钥解析；其余不认识的片段键忽略。
//! - 签名地址为清单地址的路径末尾加 `.minisig`，查询串原样保留。

use petalfall_base::minisign::SignerKey;
use reqwest::Url;

use crate::pack_link::SIGNED_FRAGMENT_KEY;
use crate::pack_signed::SignedSyncError;

/// 解析后的自托管签名整合包订阅链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionLink {
    pub manifest_url: Url,
    pub signature_url: Url,
    pub signer: SignerKey,
}

/// 解析 `<清单地址>#petalfall-key=<公钥>` 形式的订阅链接。
pub fn parse_subscription_link(
    text: &str,
) -> std::result::Result<SubscriptionLink, SignedSyncError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(SignedSyncError::LinkInvalid("订阅链接为空".into()));
    }

    let mut url = Url::parse(trimmed)
        .map_err(|err| SignedSyncError::LinkInvalid(format!("不是合法的网址：{err}")))?;

    if !matches!(url.scheme(), "http" | "https") {
        return Err(SignedSyncError::LinkInvalid(
            "订阅链接仅支持 http 或 https 协议".into(),
        ));
    }

    if url.host_str().is_none() {
        return Err(SignedSyncError::LinkInvalid("订阅链接缺少主机名".into()));
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(SignedSyncError::LinkInvalid(
            "订阅链接不能包含用户名或密码".into(),
        ));
    }

    if url.path().ends_with('/') {
        return Err(SignedSyncError::LinkInvalid(
            "清单地址路径不能以 / 结尾".into(),
        ));
    }

    let fragment = url
        .fragment()
        .ok_or_else(|| SignedSyncError::LinkInvalid("订阅链接缺少包含签名公钥的片段".into()))?;

    let encoded_key = extract_signer_key(fragment)?;
    let decoded_key = percent_decode_utf8(encoded_key)
        .ok_or_else(|| SignedSyncError::LinkInvalid("签名公钥的百分号编码不合法".into()))?;
    let signer = SignerKey::from_base64(&decoded_key)
        .map_err(|err| SignedSyncError::LinkInvalid(format!("签名公钥格式不对：{err}")))?;

    url.set_fragment(None);
    let signature_url = signature_url_of(&url);

    Ok(SubscriptionLink {
        manifest_url: url,
        signature_url,
        signer,
    })
}

/// 发布工具用：由清单地址与公钥拼出订阅链接（去掉原地址中可能残留的片段）。
pub fn subscription_link(manifest_url: &Url, signer: &SignerKey) -> String {
    let mut base = manifest_url.clone();
    base.set_fragment(None);
    format!("{base}#{SIGNED_FRAGMENT_KEY}={}", signer.as_base64())
}

/// 由清单地址推导签名地址：路径末尾追加 `.minisig`，查询串照抄，片段清空。
pub fn signature_url_of(manifest_url: &Url) -> Url {
    let mut sig = manifest_url.clone();
    sig.set_fragment(None);
    let new_path = format!("{}.minisig", sig.path());
    sig.set_path(&new_path);
    sig
}

fn extract_signer_key(fragment: &str) -> std::result::Result<&str, SignedSyncError> {
    let mut found: Option<&str> = None;
    for part in fragment.split('&') {
        if part.is_empty() {
            continue;
        }
        let Some((key, value)) = part.split_once('=') else {
            if part == SIGNED_FRAGMENT_KEY {
                return Err(SignedSyncError::LinkInvalid(
                    "片段中的 petalfall-key 缺少公钥值".into(),
                ));
            }
            continue;
        };
        if key == SIGNED_FRAGMENT_KEY {
            if found.is_some() {
                return Err(SignedSyncError::LinkInvalid(
                    "片段中 petalfall-key 只能出现一次".into(),
                ));
            }
            found = Some(value);
        }
    }
    found
        .ok_or_else(|| SignedSyncError::LinkInvalid("订阅链接片段中缺少 petalfall-key 公钥".into()))
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;

    const DOC_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

    fn pubkey_with_plus_and_slash() -> SignerKey {
        // 构造含 `+` 与 `/` 的 42 字节 Ed 公钥，专门验证标准 base64 与百分号解码不把 `+` 误转空格。
        let mut raw = Vec::with_capacity(42);
        raw.extend_from_slice(b"Ed");
        raw.extend_from_slice(&[0xfb, 0xff, 0xfe, 0x3e, 0x3f, 0xfb, 0xff, 0xfe]);
        raw.extend_from_slice(&[0xff; 32]);
        let encoded = STANDARD.encode(&raw);
        assert!(encoded.contains('+'));
        assert!(encoded.contains('/'));
        SignerKey::from_base64(&encoded).unwrap()
    }

    #[test]
    fn parses_standard_https_and_http_links_and_round_trips() {
        let signer = SignerKey::from_base64(DOC_PUBKEY).unwrap();
        let text =
            format!("  https://pack.lotus.example.org/manifest.json#petalfall-key={DOC_PUBKEY}  ");
        let parsed = parse_subscription_link(&text).unwrap();
        assert_eq!(
            parsed.manifest_url.as_str(),
            "https://pack.lotus.example.org/manifest.json"
        );
        assert_eq!(
            parsed.signature_url.as_str(),
            "https://pack.lotus.example.org/manifest.json.minisig"
        );
        assert_eq!(parsed.signer, signer);
        assert_eq!(
            subscription_link(&parsed.manifest_url, &parsed.signer),
            format!("https://pack.lotus.example.org/manifest.json#petalfall-key={DOC_PUBKEY}")
        );

        let http_text =
            format!("http://192.168.1.5:8080/packs/manifest.json#petalfall-key={DOC_PUBKEY}");
        let http_parsed = parse_subscription_link(&http_text).unwrap();
        assert_eq!(
            http_parsed.manifest_url.as_str(),
            "http://192.168.1.5:8080/packs/manifest.json"
        );
        assert_eq!(
            http_parsed.signature_url.as_str(),
            "http://192.168.1.5:8080/packs/manifest.json.minisig"
        );
        assert_eq!(http_parsed.signer, signer);
    }

    #[test]
    fn rejects_missing_fragment_or_missing_key() {
        assert!(matches!(
            parse_subscription_link("https://pack.lotus.example.org/manifest.json"),
            Err(SignedSyncError::LinkInvalid(_))
        ));
        assert!(matches!(
            parse_subscription_link("https://pack.lotus.example.org/manifest.json#"),
            Err(SignedSyncError::LinkInvalid(_))
        ));
        assert!(matches!(
            parse_subscription_link("https://pack.lotus.example.org/manifest.json#other=1&foo=bar"),
            Err(SignedSyncError::LinkInvalid(_))
        ));
        assert!(matches!(
            parse_subscription_link("https://pack.lotus.example.org/manifest.json#petalfall-key"),
            Err(SignedSyncError::LinkInvalid(_))
        ));
    }

    #[test]
    fn accepts_percent_encoded_key_and_preserves_plus_and_slash() {
        let key = pubkey_with_plus_and_slash();
        let raw_text = key.as_base64();
        let encoded = raw_text.replace('+', "%2B").replace('/', "%2F");
        assert_ne!(encoded, raw_text);

        let raw_link =
            format!("https://pack.lotus.example.org/manifest.json#petalfall-key={raw_text}");
        let encoded_link =
            format!("https://pack.lotus.example.org/manifest.json#petalfall-key={encoded}");

        assert_eq!(parse_subscription_link(&raw_link).unwrap().signer, key);
        assert_eq!(parse_subscription_link(&encoded_link).unwrap().signer, key);
    }

    #[test]
    fn ignores_unknown_fragment_keys_and_rejects_duplicate_key() {
        let text = format!(
            "https://pack.lotus.example.org/manifest.json#v=2&flag&petalfall-key={DOC_PUBKEY}&future=abc"
        );
        let parsed = parse_subscription_link(&text).unwrap();
        assert_eq!(parsed.signer.as_base64(), DOC_PUBKEY);

        let duplicate = format!(
            "https://pack.lotus.example.org/manifest.json#petalfall-key={DOC_PUBKEY}&petalfall-key={DOC_PUBKEY}"
        );
        assert!(matches!(
            parse_subscription_link(&duplicate),
            Err(SignedSyncError::LinkInvalid(_))
        ));
    }

    #[test]
    fn rejects_trailing_slash_userinfo_and_unsupported_scheme() {
        for bad in [
            format!("https://pack.lotus.example.org/#petalfall-key={DOC_PUBKEY}"),
            format!("https://pack.lotus.example.org/packs/#petalfall-key={DOC_PUBKEY}"),
            format!("https://pack.lotus.example.org#petalfall-key={DOC_PUBKEY}"),
            format!(
                "https://user:pass@pack.lotus.example.org/manifest.json#petalfall-key={DOC_PUBKEY}"
            ),
            format!("https://user@pack.lotus.example.org/manifest.json#petalfall-key={DOC_PUBKEY}"),
            format!("ftp://pack.lotus.example.org/manifest.json#petalfall-key={DOC_PUBKEY}"),
            "https://pack.lotus.example.org/manifest.json#petalfall-key=%ZZ".to_owned(),
            "https://pack.lotus.example.org/manifest.json#petalfall-key=not-base64!".to_owned(),
        ] {
            assert!(
                matches!(
                    parse_subscription_link(&bad),
                    Err(SignedSyncError::LinkInvalid(_))
                ),
                "应拒收非法链接：{bad}"
            );
        }
    }

    #[test]
    fn signature_url_preserves_query_string_and_strips_fragment() {
        let url = Url::parse(
            "https://pack.lotus.example.org/packs/v1/manifest.json?token=abc&rev=2#frag",
        )
        .unwrap();
        assert_eq!(
            signature_url_of(&url).as_str(),
            "https://pack.lotus.example.org/packs/v1/manifest.json.minisig?token=abc&rev=2"
        );

        let text = format!(
            "https://pack.lotus.example.org/manifest.json?token=abc#petalfall-key={DOC_PUBKEY}"
        );
        let parsed = parse_subscription_link(&text).unwrap();
        assert_eq!(
            parsed.manifest_url.as_str(),
            "https://pack.lotus.example.org/manifest.json?token=abc"
        );
        assert_eq!(
            parsed.signature_url.as_str(),
            "https://pack.lotus.example.org/manifest.json.minisig?token=abc"
        );
    }
}
