//! 发布服务器整合包时写进输出文件夹的两份文本：订阅链接与上传说明。文件名与正文都按发布那一刻的界面语言写，
//! 换语言后再发布，新的输出文件夹里就是新语言的那两份。
//!
//! 两个文件名在发布弹窗的文案里也写着（`app/src/pages/instance/publish-copy*.ts`），改一处要一起改。

use petalfall_base::brand::{APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW};
use reqwest::Url;

use crate::config::UiLanguage;

/// 只写着订阅链接的那一份。
pub(super) fn link_file_name(lang: UiLanguage) -> &'static str {
    match lang {
        UiLanguage::ZhCn => "订阅链接.txt",
        UiLanguage::EnUs => "Subscription link.txt",
        UiLanguage::ZhTw => "訂閱連結.txt",
    }
}

/// 上传说明的那一份，正文见 [`upload_guide`]。
pub(super) fn guide_file_name(lang: UiLanguage) -> &'static str {
    match lang {
        UiLanguage::ZhCn => "上传说明.txt",
        UiLanguage::EnUs => "Upload instructions.txt",
        UiLanguage::ZhTw => "上傳說明.txt",
    }
}

/// 上传说明里要写出的这次发布的情况。
#[derive(Clone, Copy)]
pub(super) struct GuideFacts<'a> {
    pub name: &'a str,
    pub id: &'a str,
    pub epoch: u64,
    pub serial: u64,
    pub version: Option<&'a str>,
    pub link: &'a str,
    /// 这次写进 `files/` 的自托管文件数。
    pub new_files: u64,
    pub files_base: Option<&'a Url>,
}

pub(super) fn upload_guide(lang: UiLanguage, facts: GuideFacts<'_>) -> String {
    match lang {
        UiLanguage::ZhCn => simplified_chinese(facts),
        UiLanguage::EnUs => english(facts),
        UiLanguage::ZhTw => traditional_chinese(facts),
    }
}

fn simplified_chinese(facts: GuideFacts<'_>) -> String {
    let GuideFacts {
        name,
        id,
        epoch,
        serial,
        version,
        link,
        new_files,
        files_base,
    } = facts;
    let link_file = link_file_name(UiLanguage::ZhCn);
    let version_line = version
        .map(|version| format!("版本：{version}\n"))
        .unwrap_or_default();
    let files_step = if new_files > 0 {
        let base_hint = files_base
            .map(|url| format!("（对应地址：{url}）"))
            .unwrap_or_default();
        format!(
            "1. 先将本目录中的 files/ 文件夹完整上传至自托管文件空间{base_hint}。\n   \
             本次共有 {new_files} 个新增自托管文件；已存在的同名哈希文件可直接跳过，请保留旧版本文件以免影响尚未更新的玩家。\n"
        )
    } else {
        "1. 本次没有新增的自托管文件，无需上传 files/。\n".to_owned()
    };

    format!(
        "整合包：{name}（{id}）\n\
         纪元 / 序号：{epoch} / {serial}\n\
         {version_line}\
         \n\
         上传顺序（请严格按顺序操作）：\n\
         {files_step}\
         2. 确认所有文件均可正常访问后，最后上传 manifest.json 与 manifest.json.minisig，覆盖旧版清单与签名。\n\
         3. 将下方订阅链接（同时保存在「{link_file}」中）发给玩家。玩家在{APP_NAME}「实例库」页点击「订阅整合包」并粘贴链接，或将链接拖入{APP_NAME}窗口，即可订阅：\n\
         {link}\n\
         \n\
         密钥与备份提醒：\n\
         - 请妥善保管签名口令与 .petalfall-keys 备份文件；遗忘口令等同于丢失私钥。\n\
         - 若主私钥与备份文件同时丢失，只能重新生成密钥并请玩家用新链接重新订阅。\n"
    )
}

fn english(facts: GuideFacts<'_>) -> String {
    let GuideFacts {
        name,
        id,
        epoch,
        serial,
        version,
        link,
        new_files,
        files_base,
    } = facts;
    let link_file = link_file_name(UiLanguage::EnUs);
    let version_line = version
        .map(|version| format!("Version: {version}\n"))
        .unwrap_or_default();
    let files_step = if new_files > 0 {
        let base_hint = files_base
            .map(|url| format!(" ({url})"))
            .unwrap_or_default();
        let count = if new_files == 1 {
            "1 new self-hosted file".to_owned()
        } else {
            format!("{new_files} new self-hosted files")
        };
        format!(
            "1. First upload the whole files/ folder, found next to this file, to your self-hosted file storage{base_hint}.\n   \
             This release adds {count}. You can skip files that are already there under the same hash name. Keep the files from earlier versions, so that players who haven't updated yet aren't affected.\n"
        )
    } else {
        "1. This release has no new self-hosted files, so you don't need to upload files/.\n"
            .to_owned()
    };

    format!(
        "Modpack: {name} ({id})\n\
         Epoch / serial: {epoch} / {serial}\n\
         {version_line}\
         \n\
         Upload order (follow these steps in order):\n\
         {files_step}\
         2. Once you've confirmed that all the files can be accessed, upload manifest.json and manifest.json.minisig last, replacing the previous manifest and signature.\n\
         3. Send the subscription link below to your players. It's also saved in “{link_file}”. To subscribe, players open the Library in {APP_NAME_EN}, choose “Subscribe to modpack”, and paste the link, or drag the link into the {APP_NAME_EN} window:\n\
         {link}\n\
         \n\
         Keys and backups:\n\
         - Keep the signing passphrase and the .petalfall-keys backup file safe. Forgetting the passphrase is the same as losing the private key.\n\
         - If both the primary private key and the backup file are lost, the only option is to generate new keys and ask players to subscribe again with the new link.\n"
    )
}

fn traditional_chinese(facts: GuideFacts<'_>) -> String {
    let GuideFacts {
        name,
        id,
        epoch,
        serial,
        version,
        link,
        new_files,
        files_base,
    } = facts;
    let link_file = link_file_name(UiLanguage::ZhTw);
    let version_line = version
        .map(|version| format!("版本：{version}\n"))
        .unwrap_or_default();
    let files_step = if new_files > 0 {
        let base_hint = files_base
            .map(|url| format!("（對應網址：{url}）"))
            .unwrap_or_default();
        format!(
            "1. 先將此資料夾中的 files/ 資料夾完整上傳到自行託管的檔案空間{base_hint}。\n   \
             本次共有 {new_files} 個新增的自行託管檔案；已存在的同名雜湊檔案可直接略過，請保留舊版本的檔案，以免影響尚未更新的玩家。\n"
        )
    } else {
        "1. 本次沒有新增的自行託管檔案，不需要上傳 files/。\n".to_owned()
    };

    format!(
        "整合包：{name}（{id}）\n\
         紀元 / 序號：{epoch} / {serial}\n\
         {version_line}\
         \n\
         上傳順序（請務必依序操作）：\n\
         {files_step}\
         2. 確認所有檔案都能存取後，最後上傳 manifest.json 與 manifest.json.minisig，取代舊版的清單與簽章。\n\
         3. 將下方的訂閱連結（同時儲存在「{link_file}」中）傳送給玩家。玩家在{APP_NAME_ZH_TW}的「實例庫」頁面點選「訂閱整合包」並貼上連結，或將連結拖入{APP_NAME_ZH_TW}視窗，即可訂閱：\n\
         {link}\n\
         \n\
         金鑰與備份提醒：\n\
         - 請妥善保管簽署通行碼與 .petalfall-keys 備份檔案；忘記通行碼等同於遺失私密金鑰。\n\
         - 若主要私密金鑰與備份檔案同時遺失，只能重新產生金鑰，並請玩家使用新的連結重新訂閱。\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://pack.example.org/manifest.json#petalfall-key=RWabc";

    fn guide(lang: UiLanguage, new_files: u64, files_base: Option<&Url>) -> String {
        upload_guide(
            lang,
            GuideFacts {
                name: "Lotus",
                id: "lotus-pack",
                epoch: 1,
                serial: 2,
                version: Some("1.0.1"),
                link: LINK,
                new_files,
                files_base,
            },
        )
    }

    #[test]
    fn the_whole_guide_reads_in_each_language() {
        let base = Url::parse("https://files.example.org/").unwrap();

        assert_eq!(
            guide(UiLanguage::ZhCn, 3, Some(&base)),
            format!(
                "整合包：Lotus（lotus-pack）\n\
                 纪元 / 序号：1 / 2\n\
                 版本：1.0.1\n\
                 \n\
                 上传顺序（请严格按顺序操作）：\n\
                 1. 先将本目录中的 files/ 文件夹完整上传至自托管文件空间（对应地址：https://files.example.org/）。\n   本次共有 3 个新增自托管文件；已存在的同名哈希文件可直接跳过，请保留旧版本文件以免影响尚未更新的玩家。\n\
                 2. 确认所有文件均可正常访问后，最后上传 manifest.json 与 manifest.json.minisig，覆盖旧版清单与签名。\n\
                 3. 将下方订阅链接（同时保存在「订阅链接.txt」中）发给玩家。玩家在落樱「实例库」页点击「订阅整合包」并粘贴链接，或将链接拖入落樱窗口，即可订阅：\n\
                 {LINK}\n\
                 \n\
                 密钥与备份提醒：\n\
                 - 请妥善保管签名口令与 .petalfall-keys 备份文件；遗忘口令等同于丢失私钥。\n\
                 - 若主私钥与备份文件同时丢失，只能重新生成密钥并请玩家用新链接重新订阅。\n"
            )
        );
        assert_eq!(
            guide(UiLanguage::EnUs, 3, Some(&base)),
            format!(
                "Modpack: Lotus (lotus-pack)\n\
                 Epoch / serial: 1 / 2\n\
                 Version: 1.0.1\n\
                 \n\
                 Upload order (follow these steps in order):\n\
                 1. First upload the whole files/ folder, found next to this file, to your self-hosted file storage (https://files.example.org/).\n   This release adds 3 new self-hosted files. You can skip files that are already there under the same hash name. Keep the files from earlier versions, so that players who haven't updated yet aren't affected.\n\
                 2. Once you've confirmed that all the files can be accessed, upload manifest.json and manifest.json.minisig last, replacing the previous manifest and signature.\n\
                 3. Send the subscription link below to your players. It's also saved in “Subscription link.txt”. To subscribe, players open the Library in Petalfall, choose “Subscribe to modpack”, and paste the link, or drag the link into the Petalfall window:\n\
                 {LINK}\n\
                 \n\
                 Keys and backups:\n\
                 - Keep the signing passphrase and the .petalfall-keys backup file safe. Forgetting the passphrase is the same as losing the private key.\n\
                 - If both the primary private key and the backup file are lost, the only option is to generate new keys and ask players to subscribe again with the new link.\n"
            )
        );
        assert_eq!(
            guide(UiLanguage::ZhTw, 3, Some(&base)),
            format!(
                "整合包：Lotus（lotus-pack）\n\
                 紀元 / 序號：1 / 2\n\
                 版本：1.0.1\n\
                 \n\
                 上傳順序（請務必依序操作）：\n\
                 1. 先將此資料夾中的 files/ 資料夾完整上傳到自行託管的檔案空間（對應網址：https://files.example.org/）。\n   本次共有 3 個新增的自行託管檔案；已存在的同名雜湊檔案可直接略過，請保留舊版本的檔案，以免影響尚未更新的玩家。\n\
                 2. 確認所有檔案都能存取後，最後上傳 manifest.json 與 manifest.json.minisig，取代舊版的清單與簽章。\n\
                 3. 將下方的訂閱連結（同時儲存在「訂閱連結.txt」中）傳送給玩家。玩家在落櫻的「實例庫」頁面點選「訂閱整合包」並貼上連結，或將連結拖入落櫻視窗，即可訂閱：\n\
                 {LINK}\n\
                 \n\
                 金鑰與備份提醒：\n\
                 - 請妥善保管簽署通行碼與 .petalfall-keys 備份檔案；忘記通行碼等同於遺失私密金鑰。\n\
                 - 若主要私密金鑰與備份檔案同時遺失，只能重新產生金鑰，並請玩家使用新的連結重新訂閱。\n"
            )
        );
    }

    /// 没有新增文件时第一步改说不用上传；英文的 1 个用单数；没配自托管地址时不留空括号。
    #[test]
    fn the_first_step_follows_the_number_of_new_files() {
        let step = |lang, new_files| {
            let guide = guide(lang, new_files, None);
            let start = guide.find("1. ").unwrap();
            let end = guide.find("\n2. ").unwrap();
            guide[start..end].to_owned()
        };

        assert_eq!(
            step(UiLanguage::ZhCn, 0),
            "1. 本次没有新增的自托管文件，无需上传 files/。"
        );
        assert_eq!(
            step(UiLanguage::EnUs, 0),
            "1. This release has no new self-hosted files, so you don't need to upload files/."
        );
        assert_eq!(
            step(UiLanguage::ZhTw, 0),
            "1. 本次沒有新增的自行託管檔案，不需要上傳 files/。"
        );
        assert_eq!(
            step(UiLanguage::EnUs, 1),
            "1. First upload the whole files/ folder, found next to this file, to your self-hosted file storage.\n   This release adds 1 new self-hosted file. You can skip files that are already there under the same hash name. Keep the files from earlier versions, so that players who haven't updated yet aren't affected."
        );
    }
}
