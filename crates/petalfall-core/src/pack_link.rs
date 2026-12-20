//! 整合包平台链接的解析、版本校验片段生成与远端预览。

use petalfall_modplatform::curseforge::{CLASS_MODPACKS, file_page_url};
use petalfall_modplatform::{ModrinthTeamMember, Platform, ResourceType, primary_author};
use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::facade::Petalfall;
use crate::modpack::read_instance_modpack;
use crate::pack_sync::SyncError;
use crate::pack_sync::store::load_state;

/// 链接片段中携带包文件 SHA-512 前缀的键名。
pub const PACK_FRAGMENT_KEY: &str = "petalfall-pack";
/// 链接片段中用于签名订阅的键名（留给后续版本识别）。
pub const SIGNED_FRAGMENT_KEY: &str = "petalfall-key";
/// 链接片段携带包文件 SHA-512 的前缀字节数（16 字节即 32 位小写十六进制）。
pub const PACK_HASH_PREFIX_BYTES: usize = 16;

/// 链接片段中包哈希前缀的十六进制字符长度。
const PACK_HASH_PREFIX_HEX_LEN: usize = PACK_HASH_PREFIX_BYTES * 2;

/// 解析后的整合包链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackLink {
    Platform {
        platform: Platform,
        project: String,
        version: Option<String>,
        pack_hash_prefix: Option<String>,
    },
    /// 携带 `#petalfall-key=` 片段的签名订阅链接，当前版本不支持。
    SignedSubscription,
}

/// 整合包链接解析失败原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackLinkError {
    NotUrl,
    NotHttps,
    UnknownHost,
    NotModpack,
    Unrecognized,
    BadPackHash,
}

impl PackLinkError {
    /// 稳定的 `snake_case` 错误原因码，用于构造 `CoreError::PackLinkInvalid`。
    pub fn as_str(self) -> &'static str {
        match self {
            PackLinkError::NotUrl => "not_url",
            PackLinkError::NotHttps => "not_https",
            PackLinkError::UnknownHost => "unknown_host",
            PackLinkError::NotModpack => "not_modpack",
            PackLinkError::Unrecognized => "unrecognized",
            PackLinkError::BadPackHash => "bad_pack_hash",
        }
    }
}

/// 平台整合包链接解析并拉取元数据后的预览信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackLinkPreview {
    pub platform: Platform,
    pub project_id: String,
    pub slug: Option<String>,
    pub resolved_from_slug: bool,
    pub version_id: Option<String>,
    pub version_label: Option<String>,
    pub pack_hash_prefix: Option<String>,
    /// 仅 Modrinth 可在下载前比对主文件 SHA-512；CurseForge 为 `None`，导入下载完后核对。
    pub pack_hash_matches: Option<bool>,
    pub title: String,
    pub author: Option<String>,
    pub members: Vec<String>,
    pub organization: Option<String>,
    pub created_at: Option<String>,
    pub downloads: u64,
    pub page_url: String,
    pub input_url: String,
}

/// 实例当前版本生成的分享链接。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionLink {
    pub url: String,
    pub hashed: bool,
}

/// 解析平台整合包链接及片段参数。
///
/// 只认 http 与 https 协议。携带 `#petalfall-key=` 片段的 http 或 https 链接识别为
/// [`PackLink::SignedSubscription`]；平台链接只认 https，主机仅认 `modrinth.com`、
/// `www.modrinth.com`、`curseforge.com`、`www.curseforge.com`；其他主机的链接不论协议都报
/// [`PackLinkError::UnknownHost`]。
pub fn parse_pack_link(input: &str) -> std::result::Result<PackLink, PackLinkError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(PackLinkError::NotUrl);
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| PackLinkError::NotUrl)?;
    let is_http = match url.scheme() {
        "https" => false,
        "http" => true,
        _ => return Err(PackLinkError::NotHttps),
    };
    let host = url.host_str().ok_or(PackLinkError::NotUrl)?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(PackLinkError::Unrecognized);
    }

    if has_signed_fragment(url.fragment()) {
        return Ok(PackLink::SignedSubscription);
    }

    let platform = match host {
        "modrinth.com" | "www.modrinth.com" => Platform::Modrinth,
        "curseforge.com" | "www.curseforge.com" => Platform::CurseForge,
        // 缺了 #petalfall-key= 的服务器整合包订阅链接（包括局域网 http 地址）也落到这里，
        // 界面据此提示向服主索取完整链接，所以协议检查放在认出平台主机之后
        _ => return Err(PackLinkError::UnknownHost),
    };
    if is_http {
        return Err(PackLinkError::NotHttps);
    }
    if url.port().is_some() {
        return Err(PackLinkError::UnknownHost);
    }

    let raw_segments: Vec<&str> = url
        .path_segments()
        .ok_or(PackLinkError::Unrecognized)?
        .collect();
    let trimmed_segments = trim_trailing_empty(&raw_segments);
    if trimmed_segments.iter().any(|segment| segment.is_empty()) {
        return Err(PackLinkError::Unrecognized);
    }

    let (project, version) = match platform {
        Platform::Modrinth => parse_modrinth_path(trimmed_segments)?,
        Platform::CurseForge => parse_curseforge_path(trimmed_segments)?,
    };

    let pack_hash_prefix = parse_pack_hash_fragment(url.fragment())?;

    Ok(PackLink::Platform {
        platform,
        project,
        version,
        pack_hash_prefix,
    })
}

/// 取包文件 SHA-512 十六进制串用于片段校验的小写前缀。
pub fn pack_hash_prefix(sha512_hex: &str) -> String {
    sha512_hex
        .trim()
        .chars()
        .take(PACK_HASH_PREFIX_HEX_LEN)
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

impl Petalfall {
    /// 拉取已解析平台链接对应的工程与版本事实，生成订阅预览。
    pub async fn resolve_pack_link(
        &self,
        link: &PackLink,
        input_url: &str,
    ) -> Result<PackLinkPreview> {
        let normalized_input = input_url.trim().to_owned();
        let (platform, project, version, hash_prefix) = match link {
            PackLink::SignedSubscription => {
                return Err(CoreError::PackLinkInvalid {
                    url: normalized_input,
                    reason: "signed_subscription",
                });
            }
            PackLink::Platform {
                platform,
                project,
                version,
                pack_hash_prefix,
            } => (
                *platform,
                project.as_str(),
                version.as_deref(),
                pack_hash_prefix.as_deref(),
            ),
        };

        match platform {
            Platform::Modrinth => {
                self.resolve_modrinth_link(project, version, hash_prefix, normalized_input)
                    .await
            }
            Platform::CurseForge => {
                self.resolve_curseforge_link(project, version, hash_prefix, normalized_input)
                    .await
            }
        }
    }

    async fn resolve_modrinth_link(
        &self,
        project_ref: &str,
        version_ref: Option<&str>,
        hash_prefix: Option<&str>,
        input_url: String,
    ) -> Result<PackLinkPreview> {
        let client = self.modrinth_client();
        let project = client.project(project_ref).await?;
        if project.resource_type() != ResourceType::Modpack {
            return Err(CoreError::PackLinkInvalid {
                url: input_url,
                reason: "not_modpack",
            });
        }

        let org_ids: Vec<String> = project.organization.clone().into_iter().collect();
        let members_fut = client.project_members(&project.id);
        let orgs_fut = client.organizations(&org_ids);
        let version_fut = async {
            match version_ref {
                Some(ver_ref) => match client.project_version(&project.id, ver_ref).await? {
                    Some(ver) if ver.project_id == project.id => Ok(Some(ver)),
                    _ => Err(CoreError::ModVersionNotFound {
                        platform: Platform::Modrinth.display_name(),
                        project_id: project.id.clone(),
                        version_id: ver_ref.to_owned(),
                    }),
                },
                None => Ok(None),
            }
        };

        let (team_members, organizations, resolved_version) = tokio::try_join!(
            async { members_fut.await.map_err(CoreError::from) },
            async { orgs_fut.await.map_err(CoreError::from) },
            version_fut,
        )?;

        let organization = project.organization.as_deref().and_then(|org_id| {
            organizations
                .into_iter()
                .find(|org| org.id == org_id)
                .map(|org| org.name)
                .filter(|name| !name.trim().is_empty())
        });
        let author = if project.organization.is_some() {
            organization.clone()
        } else {
            primary_author(&team_members)
        };
        let members = ordered_modrinth_members(&team_members);

        let (version_id, version_label, pack_hash_matches) = match resolved_version {
            Some(ver) => {
                let label = if !ver.version_number.trim().is_empty() {
                    ver.version_number.clone()
                } else {
                    ver.name.clone()
                };
                let matches = match (
                    hash_prefix,
                    ver.primary_file()
                        .and_then(|file| file.hashes.sha512.as_deref())
                        .map(str::trim)
                        .filter(|sha512| is_valid_sha512_prefix_source(sha512)),
                ) {
                    (Some(expected), Some(actual_sha512)) => {
                        Some(pack_hash_prefix(actual_sha512) == expected.to_ascii_lowercase())
                    }
                    _ => None,
                };
                (Some(ver.id), Some(label), matches)
            }
            None => (None, None, None),
        };

        let slug_or_id = project
            .slug
            .as_deref()
            .filter(|slug| !slug.trim().is_empty())
            .unwrap_or(project.id.as_str());
        let page_url = match version_id.as_deref() {
            Some(vid) => format!("https://modrinth.com/modpack/{slug_or_id}/version/{vid}"),
            None => format!("https://modrinth.com/modpack/{slug_or_id}"),
        };

        let resolved_from_slug = project_ref != project.id;

        Ok(PackLinkPreview {
            platform: Platform::Modrinth,
            project_id: project.id,
            slug: project.slug,
            resolved_from_slug,
            version_id,
            version_label,
            pack_hash_prefix: hash_prefix.map(str::to_ascii_lowercase),
            pack_hash_matches,
            title: project.title,
            author,
            members,
            organization,
            created_at: project.published,
            downloads: project.downloads,
            page_url,
            input_url,
        })
    }

    async fn resolve_curseforge_link(
        &self,
        slug: &str,
        file_ref: Option<&str>,
        hash_prefix: Option<&str>,
        input_url: String,
    ) -> Result<PackLinkPreview> {
        let client = self.curseforge_client()?;
        let Some(project) = client.mod_by_slug(CLASS_MODPACKS, slug).await? else {
            return Err(CoreError::ModVersionNotFound {
                platform: Platform::CurseForge.display_name(),
                project_id: slug.to_owned(),
                version_id: file_ref.unwrap_or_default().to_owned(),
            });
        };
        if project
            .class_id
            .is_some_and(|class_id| class_id != CLASS_MODPACKS)
        {
            return Err(CoreError::PackLinkInvalid {
                url: input_url,
                reason: "not_modpack",
            });
        }

        let resolved_file = match file_ref {
            Some(raw_id) => {
                let file_id =
                    parse_positive_u32(raw_id).ok_or_else(|| CoreError::PackLinkInvalid {
                        url: input_url.clone(),
                        reason: "unrecognized",
                    })?;
                let file = client
                    .mod_file(project.id, file_id)
                    .await?
                    .filter(|file| file.mod_id == project.id)
                    .ok_or_else(|| CoreError::ModVersionNotFound {
                        platform: Platform::CurseForge.display_name(),
                        project_id: project.id.to_string(),
                        version_id: raw_id.to_owned(),
                    })?;
                Some(file)
            }
            None => None,
        };

        let (version_id, version_label, page_url) = match resolved_file {
            Some(file) => {
                let label = if !file.display_name.trim().is_empty() {
                    file.display_name.clone()
                } else {
                    file.file_name.clone()
                };
                let url = file_page_url(&project, file.id);
                (Some(file.id.to_string()), Some(label), url)
            }
            None => {
                let url = project
                    .links
                    .as_ref()
                    .and_then(|links| links.website_url.as_deref())
                    .map(str::trim)
                    .filter(|site| !site.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!(
                            "https://www.curseforge.com/minecraft/modpacks/{}",
                            project.slug
                        )
                    });
                (None, None, url)
            }
        };

        let members: Vec<String> = project
            .authors
            .iter()
            .map(|author| author.name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        let author = members.first().cloned();
        let project_id = project.id.to_string();
        let resolved_from_slug = slug != project_id;

        Ok(PackLinkPreview {
            platform: Platform::CurseForge,
            project_id,
            slug: (!project.slug.trim().is_empty()).then_some(project.slug),
            resolved_from_slug,
            version_id,
            version_label,
            pack_hash_prefix: hash_prefix.map(str::to_ascii_lowercase),
            // CurseForge 文件元数据不提供 SHA-512，留待导入下载完成后核对。
            pack_hash_matches: None,
            title: project.name,
            author,
            members,
            organization: None,
            created_at: project.date_created,
            downloads: project.download_count,
            page_url,
            input_url,
        })
    }

    /// 生成指定整合包实例当前版本的平台链接（账本有包 SHA-512 时附带校验片段）。
    pub async fn pack_version_link(&self, instance_id: &str) -> Result<VersionLink> {
        let instance = self.resolve_instance(instance_id).await?;
        let Some(modpack) = read_instance_modpack(&instance.dir).await? else {
            return Err(SyncError::NotPlatformPack { id: instance.id }.into());
        };
        let (Some(platform), Some(project_id), Some(version_id)) = (
            modpack.platform,
            modpack
                .project_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty()),
            modpack
                .version_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty()),
        ) else {
            return Err(SyncError::NotPlatformPack { id: instance.id }.into());
        };

        let base_url = match platform {
            Platform::Modrinth => {
                format!("https://modrinth.com/modpack/{project_id}/version/{version_id}")
            }
            Platform::CurseForge => {
                let invalid = || CoreError::InvalidProjectId {
                    platform: Platform::CurseForge.display_name(),
                    project_id: format!("{project_id}/{version_id}"),
                };
                let mod_id: u32 = project_id.parse().map_err(|_| invalid())?;
                let file_id: u32 = version_id.parse().map_err(|_| invalid())?;
                let client = self.curseforge_client()?;
                let project = client.get_mod(mod_id).await?;
                file_page_url(&project, file_id)
            }
        };

        let ledger = load_state(&instance.dir).await?;
        let sha512 = ledger
            .as_ref()
            .filter(|state| {
                state.pack.platform == Some(platform)
                    && state.pack.project_id.as_deref() == Some(project_id)
                    && state
                        .pack
                        .version
                        .as_ref()
                        .map(|ver| ver.version_id.as_str())
                        == Some(version_id)
            })
            .and_then(|state| state.pack.sha512.as_deref())
            .map(str::trim)
            .filter(|hash| is_valid_sha512_prefix_source(hash));

        match sha512 {
            Some(hash) => Ok(VersionLink {
                url: format!("{base_url}#{PACK_FRAGMENT_KEY}={}", pack_hash_prefix(hash)),
                hashed: true,
            }),
            None => Ok(VersionLink {
                url: base_url,
                hashed: false,
            }),
        }
    }
}

fn trim_trailing_empty<'a>(segments: &'a [&'a str]) -> &'a [&'a str] {
    let mut end = segments.len();
    while end > 0 && segments[end - 1].is_empty() {
        end -= 1;
    }
    &segments[..end]
}

fn parse_modrinth_path(
    segments: &[&str],
) -> std::result::Result<(String, Option<String>), PackLinkError> {
    let Some((&first, rest)) = segments.split_first() else {
        return Err(PackLinkError::Unrecognized);
    };
    let kind = first.to_ascii_lowercase();
    match kind.as_str() {
        "modpack" => {}
        "mod" | "resourcepack" | "shader" | "datapack" | "plugin" => {
            return Err(PackLinkError::NotModpack);
        }
        _ => return Err(PackLinkError::Unrecognized),
    }

    let Some((&raw_project, after_project)) = rest.split_first() else {
        return Err(PackLinkError::Unrecognized);
    };
    let project = decode_project_segment(raw_project)?;

    match after_project {
        [] => Ok((project, None)),
        [sub] if sub.eq_ignore_ascii_case("version") => Err(PackLinkError::Unrecognized),
        [sub, raw_version] if sub.eq_ignore_ascii_case("version") => {
            let version = decode_version_segment(raw_version)?;
            Ok((project, Some(version)))
        }
        [sub, ..] if sub.eq_ignore_ascii_case("version") => Err(PackLinkError::Unrecognized),
        // `/modpack/{p}/versions`、`/gallery`、`/changelog` 等页签一律按工程页处理。
        _ => Ok((project, None)),
    }
}

fn parse_curseforge_path(
    segments: &[&str],
) -> std::result::Result<(String, Option<String>), PackLinkError> {
    let Some((&game, rest)) = segments.split_first() else {
        return Err(PackLinkError::Unrecognized);
    };
    if !game.eq_ignore_ascii_case("minecraft") {
        return Err(PackLinkError::Unrecognized);
    }
    let Some((&category, after_category)) = rest.split_first() else {
        return Err(PackLinkError::Unrecognized);
    };
    if !category.eq_ignore_ascii_case("modpacks") {
        return Err(PackLinkError::NotModpack);
    }
    let Some((&raw_slug, after_slug)) = after_category.split_first() else {
        return Err(PackLinkError::Unrecognized);
    };
    let slug = decode_project_segment(raw_slug)?;

    match after_slug {
        [] => Ok((slug, None)),
        [sub] if sub.eq_ignore_ascii_case("files") => Ok((slug, None)),
        [sub, target] if sub.eq_ignore_ascii_case("files") => {
            if target.eq_ignore_ascii_case("all") {
                Ok((slug, None))
            } else if parse_positive_u32(target).is_some() {
                Ok((slug, Some((*target).to_owned())))
            } else {
                Err(PackLinkError::Unrecognized)
            }
        }
        [sub, ..] if sub.eq_ignore_ascii_case("files") => Err(PackLinkError::Unrecognized),
        [sub, target] if sub.eq_ignore_ascii_case("download") => {
            if parse_positive_u32(target).is_some() {
                Ok((slug, Some((*target).to_owned())))
            } else {
                Err(PackLinkError::Unrecognized)
            }
        }
        [sub, ..] if sub.eq_ignore_ascii_case("download") => Err(PackLinkError::Unrecognized),
        // `/minecraft/modpacks/{slug}/relations`、`/screenshots` 等页签一律按工程页处理。
        _ => Ok((slug, None)),
    }
}

fn has_signed_fragment(fragment: Option<&str>) -> bool {
    let Some(fragment) = fragment else {
        return false;
    };
    fragment.split('&').any(|part| {
        part.split_once('=')
            .is_some_and(|(key, _)| key == SIGNED_FRAGMENT_KEY)
    })
}

fn parse_pack_hash_fragment(
    fragment: Option<&str>,
) -> std::result::Result<Option<String>, PackLinkError> {
    let Some(fragment) = fragment else {
        return Ok(None);
    };
    let mut found: Option<String> = None;
    for part in fragment.split('&') {
        if part.is_empty() {
            continue;
        }
        if part == PACK_FRAGMENT_KEY {
            return Err(PackLinkError::BadPackHash);
        }
        if let Some((key, value)) = part.split_once('=')
            && key == PACK_FRAGMENT_KEY
        {
            if found.is_some() {
                return Err(PackLinkError::BadPackHash);
            }
            if value.len() != PACK_HASH_PREFIX_HEX_LEN
                || !value.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(PackLinkError::BadPackHash);
            }
            found = Some(value.to_ascii_lowercase());
        }
    }
    Ok(found)
}

fn decode_project_segment(raw: &str) -> std::result::Result<String, PackLinkError> {
    let decoded = percent_decode_utf8(raw).ok_or(PackLinkError::Unrecognized)?;
    if decoded.is_empty()
        || matches!(decoded.as_str(), "." | "..")
        || decoded
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '\\' | '?' | '#'))
    {
        return Err(PackLinkError::Unrecognized);
    }
    Ok(decoded)
}

fn decode_version_segment(raw: &str) -> std::result::Result<String, PackLinkError> {
    let decoded = percent_decode_utf8(raw).ok_or(PackLinkError::Unrecognized)?;
    if decoded.trim().is_empty()
        || matches!(decoded.as_str(), "." | "..")
        || decoded
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
    {
        return Err(PackLinkError::Unrecognized);
    }
    Ok(decoded)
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

fn parse_positive_u32(raw: &str) -> Option<u32> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok().filter(|&n| n > 0)
}

fn is_valid_sha512_prefix_source(hash: &str) -> bool {
    hash.len() >= PACK_HASH_PREFIX_HEX_LEN && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn ordered_modrinth_members(team: &[ModrinthTeamMember]) -> Vec<String> {
    let mut sorted: Vec<&ModrinthTeamMember> = team.iter().collect();
    sorted.sort_by(|a, b| {
        let a_not_owner = !a.role.eq_ignore_ascii_case("owner");
        let b_not_owner = !b.role.eq_ignore_ascii_case("owner");
        a_not_owner
            .cmp(&b_not_owner)
            .then_with(|| a.ordering.cmp(&b.ordering))
    });
    let mut members = Vec::new();
    for member in sorted {
        let name = member.user.username.trim();
        if !name.is_empty() && !members.iter().any(|existing| existing == name) {
            members.push(name.to_owned());
        }
    }
    members
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use petalfall_modpack::PackFormat;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::config::PetalfallConfig;
    use crate::modpack::{InstanceModpack, MODPACK_INFO_SCHEMA, write_instance_modpack};
    use crate::pack_sync::model::VersionRef;
    use crate::pack_sync::store::{
        Established, HashSource, Lenient, PackRecord, SYNC_STATE_FORMAT, SyncState, save_state,
    };

    const SAMPLE_SHA512: &str = "0123456789ABCDEF0123456789ABCDEFfedcba9876543210fedcba9876543210\
         aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SAMPLE_PREFIX: &str = "0123456789abcdef0123456789abcdef";
    const OTHER_PREFIX: &str = "ffffffffffffffffffffffffffffffff";

    fn test_petalfall(root: &Path, server: &MockServer) -> Petalfall {
        Petalfall::for_test(
            PetalfallConfig::default(),
            root.join("data"),
            root.join("mc"),
        )
        .with_modrinth_base(server.uri())
        .with_curseforge_base(server.uri())
        .with_curseforge_key("test-cf-key")
    }

    async fn create_pack_instance(
        petalfall: &Petalfall,
        id: &str,
        platform: Option<Platform>,
        project_id: Option<&str>,
        version_id: Option<&str>,
        pack_sha512: Option<&str>,
    ) {
        let dir = petalfall.game_dir().join("versions").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            format!(
                r#"{{"id":"{id}","type":"release","mainClass":"net.minecraft.client.main.Main"}}"#
            ),
        )
        .unwrap();
        let modpack = InstanceModpack {
            schema: MODPACK_INFO_SCHEMA,
            format: match platform {
                Some(Platform::CurseForge) => PackFormat::CurseForge,
                _ => PackFormat::Modrinth,
            },
            platform,
            project_id: project_id.map(str::to_owned),
            version_id: version_id.map(str::to_owned),
            name: "测试整合包".into(),
            version: Some("1.0.0".into()),
            minecraft: "1.21.1".into(),
            loader: None,
            remote_files: 0,
            override_files: 0,
            installed_at: 1_700_000_000,
            recommended_ram_mb: None,
            source_format: None,
        };
        write_instance_modpack(&dir, &modpack).await.unwrap();
        if let Some(sha512) = pack_sha512 {
            let state = SyncState {
                format: SYNC_STATE_FORMAT,
                established: Lenient::Known(Established::Import),
                established_at: 1_700_000_000_000,
                pack: PackRecord {
                    platform,
                    project_id: project_id.map(str::to_owned),
                    version: version_id.map(|vid| VersionRef {
                        version_id: vid.to_owned(),
                        version_number: Some("1.0.0".into()),
                        name: None,
                        published_at: None,
                    }),
                    sha512: Some(sha512.to_owned()),
                    size: Some(1234),
                    hash_source: Lenient::Known(HashSource::Computed),
                    minecraft: "1.21.1".into(),
                    loader: None,
                    extra: Default::default(),
                },
                files: Vec::new(),
                extra: Default::default(),
            };
            save_state(&dir, &state).await.unwrap();
        }
    }

    #[test]
    fn pack_hash_prefix_extracts_32_lowercase_hex_chars() {
        assert_eq!(pack_hash_prefix(SAMPLE_SHA512), SAMPLE_PREFIX);
        assert_eq!(
            pack_hash_prefix(&format!("  {SAMPLE_SHA512}\n")),
            SAMPLE_PREFIX
        );
        assert_eq!(pack_hash_prefix("AABB"), "aabb");
    }

    #[test]
    fn parse_pack_link_accepts_modrinth_and_curseforge_shapes() {
        assert_eq!(
            parse_pack_link("https://modrinth.com/modpack/fabulously-optimized"),
            Ok(PackLink::Platform {
                platform: Platform::Modrinth,
                project: "fabulously-optimized".into(),
                version: None,
                pack_hash_prefix: None,
            })
        );
        assert_eq!(
            parse_pack_link("  https://www.modrinth.com/modpack/1KVo5zza/versions?g=1.21.1#top "),
            Ok(PackLink::Platform {
                platform: Platform::Modrinth,
                project: "1KVo5zza".into(),
                version: None,
                pack_hash_prefix: None,
            })
        );
        assert_eq!(
            parse_pack_link("https://modrinth.com/modpack/1KVo5zza/version/6.2.0%2B1.21.1/"),
            Ok(PackLink::Platform {
                platform: Platform::Modrinth,
                project: "1KVo5zza".into(),
                version: Some("6.2.0+1.21.1".into()),
                pack_hash_prefix: None,
            })
        );
        assert_eq!(
            parse_pack_link(&format!(
                "https://modrinth.com/modpack/1KVo5zza/version/ver01#foo=1&{PACK_FRAGMENT_KEY}={}",
                SAMPLE_PREFIX.to_ascii_uppercase()
            )),
            Ok(PackLink::Platform {
                platform: Platform::Modrinth,
                project: "1KVo5zza".into(),
                version: Some("ver01".into()),
                pack_hash_prefix: Some(SAMPLE_PREFIX.into()),
            })
        );

        assert_eq!(
            parse_pack_link("https://www.curseforge.com/minecraft/modpacks/all-the-mods-10"),
            Ok(PackLink::Platform {
                platform: Platform::CurseForge,
                project: "all-the-mods-10".into(),
                version: None,
                pack_hash_prefix: None,
            })
        );
        assert_eq!(
            parse_pack_link("https://curseforge.com/minecraft/modpacks/rlcraft/files/all?page=2"),
            Ok(PackLink::Platform {
                platform: Platform::CurseForge,
                project: "rlcraft".into(),
                version: None,
                pack_hash_prefix: None,
            })
        );
        assert_eq!(
            parse_pack_link(
                "https://www.curseforge.com/minecraft/modpacks/rlcraft/relations/dependencies"
            ),
            Ok(PackLink::Platform {
                platform: Platform::CurseForge,
                project: "rlcraft".into(),
                version: None,
                pack_hash_prefix: None,
            })
        );
        assert_eq!(
            parse_pack_link(&format!(
                "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/5512345#{PACK_FRAGMENT_KEY}={SAMPLE_PREFIX}"
            )),
            Ok(PackLink::Platform {
                platform: Platform::CurseForge,
                project: "rlcraft".into(),
                version: Some("5512345".into()),
                pack_hash_prefix: Some(SAMPLE_PREFIX.into()),
            })
        );
        assert_eq!(
            parse_pack_link(
                "https://www.curseforge.com/minecraft/modpacks/rlcraft/download/5512345"
            ),
            Ok(PackLink::Platform {
                platform: Platform::CurseForge,
                project: "rlcraft".into(),
                version: Some("5512345".into()),
                pack_hash_prefix: None,
            })
        );
    }

    #[test]
    fn parse_pack_link_recognizes_signed_subscription_fragment() {
        assert_eq!(
            parse_pack_link("https://pack.example.org/manifest.json#petalfall-key=RWQ123"),
            Ok(PackLink::SignedSubscription)
        );
        assert_eq!(
            parse_pack_link("https://modrinth.com/modpack/demo#a=1&petalfall-key=abc"),
            Ok(PackLink::SignedSubscription)
        );
        assert_eq!(
            parse_pack_link("http://pack.example.org/manifest.json#petalfall-key=RWQ123"),
            Ok(PackLink::SignedSubscription)
        );
        assert_eq!(
            parse_pack_link("http://192.168.1.5:8080/packs/manifest.json#petalfall-key=RWQ123"),
            Ok(PackLink::SignedSubscription)
        );
    }

    #[test]
    fn parse_pack_link_rejects_invalid_urls_hosts_paths_and_hashes() {
        assert_eq!(parse_pack_link(""), Err(PackLinkError::NotUrl));
        assert_eq!(parse_pack_link("not a link"), Err(PackLinkError::NotUrl));
        assert_eq!(
            parse_pack_link("modrinth.com/modpack/demo"),
            Err(PackLinkError::NotUrl)
        );

        assert_eq!(
            parse_pack_link("http://modrinth.com/modpack/demo"),
            Err(PackLinkError::NotHttps)
        );
        assert_eq!(
            parse_pack_link("ftp://modrinth.com/modpack/demo"),
            Err(PackLinkError::NotHttps)
        );
        assert_eq!(
            parse_pack_link("http://www.curseforge.com/minecraft/modpacks/demo"),
            Err(PackLinkError::NotHttps)
        );

        for url in [
            "https://example.com/modpack/demo",
            "https://evil-modrinth.com/modpack/demo",
            "https://modrinth.com.evil.com/modpack/demo",
            "https://beta.curseforge.com/minecraft/modpacks/demo",
            "https://modrinth.com:8443/modpack/demo",
            // 缺了 #petalfall-key= 的订阅链接，http 也按未知主机报，界面据此提示索取完整链接
            "http://192.168.1.5:8080/packs/manifest.json",
            "http://pack.example.org/manifest.json",
        ] {
            assert_eq!(
                parse_pack_link(url),
                Err(PackLinkError::UnknownHost),
                "{url}"
            );
        }

        for url in [
            "https://modrinth.com/mod/sodium",
            "https://modrinth.com/resourcepack/vanilla",
            "https://modrinth.com/shader/bsl",
            "https://modrinth.com/datapack/terralith",
            "https://modrinth.com/plugin/core",
            "https://www.curseforge.com/minecraft/mc-mods/jei",
            "https://www.curseforge.com/minecraft/texture-packs/faithful",
            "https://www.curseforge.com/minecraft/shaders/bsl",
        ] {
            assert_eq!(
                parse_pack_link(url),
                Err(PackLinkError::NotModpack),
                "{url}"
            );
        }

        for url in [
            "https://modrinth.com/",
            "https://modrinth.com/modpack",
            "https://modrinth.com/modpack/demo/version",
            "https://modrinth.com/modpack/demo/version/v1/extra",
            "https://modrinth.com/modpack/%2e%2e",
            "https://modrinth.com/modpack/a%2fb",
            "https://user@modrinth.com/modpack/demo",
            "https://www.curseforge.com/",
            "https://www.curseforge.com/minecraft/modpacks",
            "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/abc",
            "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/0",
            "https://www.curseforge.com/minecraft/modpacks/rlcraft/download",
            "https://www.curseforge.com/minecraft/modpacks/rlcraft/download/xyz",
            "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/123/extra",
            "https://www.curseforge.com/wow/addons/dbm",
        ] {
            assert_eq!(
                parse_pack_link(url),
                Err(PackLinkError::Unrecognized),
                "{url}"
            );
        }

        for url in [
            "https://modrinth.com/modpack/demo#petalfall-pack=",
            "https://modrinth.com/modpack/demo#petalfall-pack",
            "https://modrinth.com/modpack/demo#petalfall-pack=01234567",
            "https://modrinth.com/modpack/demo#petalfall-pack=0123456789abcdef0123456789abcdef00",
            "https://modrinth.com/modpack/demo#petalfall-pack=zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "https://modrinth.com/modpack/demo#petalfall-pack=0123456789abcdef0123456789abcdef&petalfall-pack=0123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(
                parse_pack_link(url),
                Err(PackLinkError::BadPackHash),
                "{url}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolve_modrinth_link_by_slug_and_version_number_checks_hash() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/fabulously-optimized"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "1KVo5zza",
                "slug": "fabulously-optimized",
                "title": "Fabulously Optimized",
                "description": "高性能整合包",
                "project_type": "modpack",
                "downloads": 5000000,
                "published": "2021-01-01T00:00:00Z",
                "team": "team-fo",
                "organization": "org-fo"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/1KVo5zza/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"team_id": "team-fo", "user": {"username": "helper"}, "role": "Maintainer", "ordering": 2},
                {"team_id": "team-fo", "user": {"username": "robotkoer"}, "role": "Owner", "ordering": 1}
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v3/organizations"))
            .and(query_param("ids", r#"["org-fo"]"#))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"id": "org-fo", "name": "FO Team"}
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/1KVo5zza/version/6.2.0+1.21.1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "ver620",
                "project_id": "1KVo5zza",
                "name": "FO 6.2.0",
                "version_number": "6.2.0+1.21.1",
                "version_type": "release",
                "date_published": "2026-01-10T00:00:00Z",
                "files": [{
                    "hashes": { "sha1": "aa", "sha512": SAMPLE_SHA512 },
                    "url": "https://cdn.modrinth.com/data/1KVo5zza/versions/ver620/fo.mrpack",
                    "filename": "fo.mrpack",
                    "primary": true,
                    "size": 1024
                }]
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = test_petalfall(tmp.path(), &server);
        let matched_url = format!(
            "https://modrinth.com/modpack/fabulously-optimized/version/6.2.0%2B1.21.1#{PACK_FRAGMENT_KEY}={SAMPLE_PREFIX}"
        );
        let link = parse_pack_link(&matched_url).unwrap();
        let preview = petalfall
            .resolve_pack_link(&link, &matched_url)
            .await
            .unwrap();

        assert_eq!(preview.platform, Platform::Modrinth);
        assert_eq!(preview.project_id, "1KVo5zza");
        assert_eq!(preview.slug.as_deref(), Some("fabulously-optimized"));
        assert!(preview.resolved_from_slug);
        assert_eq!(preview.version_id.as_deref(), Some("ver620"));
        assert_eq!(preview.version_label.as_deref(), Some("6.2.0+1.21.1"));
        assert_eq!(preview.pack_hash_prefix.as_deref(), Some(SAMPLE_PREFIX));
        assert_eq!(preview.pack_hash_matches, Some(true));
        assert_eq!(preview.title, "Fabulously Optimized");
        assert_eq!(preview.author.as_deref(), Some("FO Team"));
        assert_eq!(preview.organization.as_deref(), Some("FO Team"));
        assert_eq!(preview.members, vec!["robotkoer", "helper"]);
        assert_eq!(preview.created_at.as_deref(), Some("2021-01-01T00:00:00Z"));
        assert_eq!(preview.downloads, 5_000_000);
        assert_eq!(
            preview.page_url,
            "https://modrinth.com/modpack/fabulously-optimized/version/ver620"
        );
        assert_eq!(preview.input_url, matched_url);

        // 片段哈希前缀对不上时返回 pack_hash_matches = Some(false)。
        let mismatched_url = format!(
            "https://modrinth.com/modpack/fabulously-optimized/version/6.2.0%2B1.21.1#{PACK_FRAGMENT_KEY}={OTHER_PREFIX}"
        );
        let mismatched_link = parse_pack_link(&mismatched_url).unwrap();
        let mismatched = petalfall
            .resolve_pack_link(&mismatched_link, &mismatched_url)
            .await
            .unwrap();
        assert_eq!(mismatched.pack_hash_matches, Some(false));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolve_modrinth_link_by_canonical_id_and_rejects_non_modpack() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/1KVo5zza"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "1KVo5zza",
                "slug": "fabulously-optimized",
                "title": "FO",
                "description": "d",
                "project_type": "modpack",
                "downloads": 10,
                "published": "2022-01-01T00:00:00Z"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/1KVo5zza/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                {"team_id": "t", "user": {"username": "owner1"}, "role": "Owner", "ordering": 0}
            ])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/sodium"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "AANobbMI",
                "slug": "sodium",
                "title": "Sodium",
                "description": "d",
                "project_type": "mod",
                "downloads": 100
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = test_petalfall(tmp.path(), &server);

        let id_url = "https://modrinth.com/modpack/1KVo5zza";
        let preview = petalfall
            .resolve_pack_link(&parse_pack_link(id_url).unwrap(), id_url)
            .await
            .unwrap();
        assert!(!preview.resolved_from_slug);
        assert_eq!(preview.author.as_deref(), Some("owner1"));
        assert_eq!(preview.organization, None);
        assert_eq!(preview.version_id, None);
        assert_eq!(preview.pack_hash_matches, None);

        // 路径写成 /modpack/sodium 但平台实际工程类型是 mod，必须按 not_modpack 拒收。
        let mod_url = "https://modrinth.com/modpack/sodium";
        let err = petalfall
            .resolve_pack_link(&parse_pack_link(mod_url).unwrap(), mod_url)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            CoreError::PackLinkInvalid {
                reason: "not_modpack",
                ..
            }
        ));

        let signed_url = "https://pack.example.org/p.json#petalfall-key=abc";
        let signed_err = petalfall
            .resolve_pack_link(&PackLink::SignedSubscription, signed_url)
            .await
            .unwrap_err();
        assert!(matches!(
            signed_err,
            CoreError::PackLinkInvalid {
                reason: "signed_subscription",
                ..
            }
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolve_curseforge_link_resolves_slug_and_file_without_pre_hash_check() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(query_param("gameId", "432"))
            .and(query_param("classId", "4471"))
            .and(query_param("slug", "all-the-mods-10"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "id": 925200,
                    "name": "All the Mods 10",
                    "slug": "all-the-mods-10",
                    "summary": "ATM10",
                    "downloadCount": 880000,
                    "classId": 4471,
                    "dateCreated": "2024-06-01T12:00:00Z",
                    "authors": [
                        {"id": 1, "name": "ATMTeam"},
                        {"id": 2, "name": "Helper"}
                    ],
                    "links": {
                        "websiteUrl": "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10"
                    }
                }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200/files/5512345"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "id": 5512345,
                    "modId": 925200,
                    "displayName": "ATM10-2.10",
                    "fileName": "ATM10-2.10.zip"
                }
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = test_petalfall(tmp.path(), &server);
        let url = format!(
            "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/files/5512345#{PACK_FRAGMENT_KEY}={SAMPLE_PREFIX}"
        );
        let link = parse_pack_link(&url).unwrap();
        let preview = petalfall.resolve_pack_link(&link, &url).await.unwrap();

        assert_eq!(preview.platform, Platform::CurseForge);
        assert_eq!(preview.project_id, "925200");
        assert_eq!(preview.slug.as_deref(), Some("all-the-mods-10"));
        assert!(preview.resolved_from_slug);
        assert_eq!(preview.version_id.as_deref(), Some("5512345"));
        assert_eq!(preview.version_label.as_deref(), Some("ATM10-2.10"));
        assert_eq!(preview.pack_hash_prefix.as_deref(), Some(SAMPLE_PREFIX));
        assert_eq!(preview.pack_hash_matches, None);
        assert_eq!(preview.title, "All the Mods 10");
        assert_eq!(preview.author.as_deref(), Some("ATMTeam"));
        assert_eq!(preview.members, vec!["ATMTeam", "Helper"]);
        assert_eq!(preview.organization, None);
        assert_eq!(preview.created_at.as_deref(), Some("2024-06-01T12:00:00Z"));
        assert_eq!(preview.downloads, 880_000);
        assert_eq!(
            preview.page_url,
            "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/files/5512345"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pack_version_link_generates_hashed_and_unhashed_links_that_round_trip() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/925200"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": {
                    "id": 925200,
                    "name": "All the Mods 10",
                    "slug": "all-the-mods-10",
                    "summary": "",
                    "classId": 4471,
                    "links": {
                        "websiteUrl": "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/"
                    }
                }
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = test_petalfall(tmp.path(), &server);

        create_pack_instance(
            &petalfall,
            "mr-hashed",
            Some(Platform::Modrinth),
            Some("1KVo5zza"),
            Some("ver620"),
            Some(SAMPLE_SHA512),
        )
        .await;
        create_pack_instance(
            &petalfall,
            "mr-no-ledger",
            Some(Platform::Modrinth),
            Some("1KVo5zza"),
            Some("ver620"),
            None,
        )
        .await;
        create_pack_instance(
            &petalfall,
            "cf-hashed",
            Some(Platform::CurseForge),
            Some("925200"),
            Some("5512345"),
            Some(SAMPLE_SHA512),
        )
        .await;
        create_pack_instance(&petalfall, "local-pack", None, None, None, None).await;

        let mr_hashed = petalfall.pack_version_link("mr-hashed").await.unwrap();
        assert!(mr_hashed.hashed);
        assert_eq!(
            mr_hashed.url,
            format!(
                "https://modrinth.com/modpack/1KVo5zza/version/ver620#{PACK_FRAGMENT_KEY}={SAMPLE_PREFIX}"
            )
        );
        assert_eq!(
            parse_pack_link(&mr_hashed.url),
            Ok(PackLink::Platform {
                platform: Platform::Modrinth,
                project: "1KVo5zza".into(),
                version: Some("ver620".into()),
                pack_hash_prefix: Some(SAMPLE_PREFIX.into()),
            })
        );

        let mr_plain = petalfall.pack_version_link("mr-no-ledger").await.unwrap();
        assert!(!mr_plain.hashed);
        assert_eq!(
            mr_plain.url,
            "https://modrinth.com/modpack/1KVo5zza/version/ver620"
        );

        let cf_hashed = petalfall.pack_version_link("cf-hashed").await.unwrap();
        assert!(cf_hashed.hashed);
        assert_eq!(
            cf_hashed.url,
            format!(
                "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/files/5512345#{PACK_FRAGMENT_KEY}={SAMPLE_PREFIX}"
            )
        );
        assert_eq!(
            parse_pack_link(&cf_hashed.url),
            Ok(PackLink::Platform {
                platform: Platform::CurseForge,
                project: "all-the-mods-10".into(),
                version: Some("5512345".into()),
                pack_hash_prefix: Some(SAMPLE_PREFIX.into()),
            })
        );

        let local_err = petalfall.pack_version_link("local-pack").await.unwrap_err();
        assert!(matches!(
            local_err,
            CoreError::PackSync(SyncError::NotPlatformPack { .. })
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resolve_pack_link_reports_missing_version_or_slug_and_ignores_stale_ledger_hash() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/project/demo"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "demoId01",
                "slug": "demo",
                "title": "Demo",
                "description": "d",
                "project_type": "modpack",
                "downloads": 1
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/demoId01/members"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/project/demoId01/version/nope"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/mods/search"))
            .and(query_param("slug", "ghost-pack"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": []
            })))
            .mount(&server)
            .await;

        let tmp = tempfile::tempdir().unwrap();
        let petalfall = test_petalfall(tmp.path(), &server);

        let mr_missing_url = "https://modrinth.com/modpack/demo/version/nope";
        let mr_err = petalfall
            .resolve_pack_link(&parse_pack_link(mr_missing_url).unwrap(), mr_missing_url)
            .await
            .unwrap_err();
        assert!(matches!(mr_err, CoreError::ModVersionNotFound { .. }));

        let cf_missing_url = "https://www.curseforge.com/minecraft/modpacks/ghost-pack";
        let cf_err = petalfall
            .resolve_pack_link(&parse_pack_link(cf_missing_url).unwrap(), cf_missing_url)
            .await
            .unwrap_err();
        assert!(matches!(cf_err, CoreError::ModVersionNotFound { .. }));

        // 账本里记的仍是旧版本时，不把旧版本的包哈希拼进新版本链接。
        create_pack_instance(
            &petalfall,
            "stale-ledger",
            Some(Platform::Modrinth),
            Some("demoId01"),
            Some("ver-new"),
            Some(SAMPLE_SHA512),
        )
        .await;
        let dir = petalfall.game_dir().join("versions").join("stale-ledger");
        let mut stale = load_state(&dir).await.unwrap().unwrap();
        stale.pack.version.as_mut().unwrap().version_id = "ver-old".into();
        save_state(&dir, &stale).await.unwrap();

        let link = petalfall.pack_version_link("stale-ledger").await.unwrap();
        assert!(!link.hashed);
        assert_eq!(
            link.url,
            "https://modrinth.com/modpack/demoId01/version/ver-new"
        );
    }
}
