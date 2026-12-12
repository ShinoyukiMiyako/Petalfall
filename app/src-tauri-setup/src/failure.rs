//! 安装失败的原因：种类加参数。
//!
//! 同一份详情要写成两样：日志里始终是简体中文（`Display`），失败页与系统对话框按系统显示语言（[`Failure::text`]）。
//! 交给界面的形状是 [`contract::Failure`]，由命令在返回之前用 [`Failure::to_contract`] 写好。系统给的报错原文不翻译，
//! 它本来就随系统显示语言。

use std::error::Error;
use std::fmt;
use std::path::PathBuf;

use petalfall_release::ui_language::UiLanguage;

use crate::contract::{self, FailureCode, InstallMode};
use crate::inuse::Holder;
use crate::verify::Mismatch;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: FailureCode,
    pub detail: Detail,
}

impl Failure {
    /// 错误码加详情的一行，给没有失败页可去的地方用：系统对话框、致命错误页。
    pub fn text(&self, lang: UiLanguage) -> String {
        format!("{:?}: {}", self.code, self.detail.text(lang))
    }

    pub fn to_contract(&self, lang: UiLanguage) -> contract::Failure {
        contract::Failure {
            code: self.code,
            detail: self.detail.text(lang),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text(UiLanguage::ZhCn))
    }
}

impl Error for Failure {}

/// 读写载荷与各份记录时做到哪一步出的错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    CreateTempDir,
    ReadPayload,
    WritePayload,
    ReopenPayload,
    HashPayload,
    StartPayload,
    WaitPayload,
    WriteHandoff,
    WriteJournal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    /// `error` 是系统给的原文。
    Io { stage: Stage, error: String },
    /// 解压后的载荷与载荷头里的哈希对不上。
    PayloadHash { expected: String, actual: String },
    /// 安装计划里没有目录，也没有登记过的目录。
    NoTarget { mode: InstallMode },
    /// 主程序被占用。`holders` 是重启管理器查到的占用者，查不出时是查询出的错。
    InUse {
        exe: PathBuf,
        holders: Result<Vec<Holder>, String>,
    },
    /// 目标所在的盘放不下。
    LowSpace {
        volume: String,
        free: u64,
        need: u64,
    },
    /// 目标目录写不进。`error` 是系统给的原文。
    Unwritable { dir: PathBuf, error: String },
    /// 载荷以这个码退出，目标盘上查不出原因。各语言都只写这个数字，失败页把它拼进说明。
    Exit(i32),
    /// 载荷以这个码退出，原因是在目标盘上查出来的。
    ExitWithCause { code: i32, cause: Box<Detail> },
    /// 载荷报告成功，装完核验没过的各项。
    Mismatches(Vec<Mismatch>),
}

impl Detail {
    pub fn text(&self, lang: UiLanguage) -> String {
        match self {
            Detail::Io { stage, error } => stage_text(*stage, error, lang),
            Detail::PayloadHash { expected, actual } => match lang {
                UiLanguage::ZhCn => {
                    format!("解压后的载荷 SHA-256 为 {actual}，应为 {expected}")
                }
                UiLanguage::EnUs => format!(
                    "The unpacked installer's SHA-256 is {actual}, but {expected} was expected"
                ),
                UiLanguage::ZhTw => {
                    format!("解壓縮後的內嵌安裝程式 SHA-256 為 {actual}，應為 {expected}")
                }
            },
            Detail::NoTarget { mode } => match lang {
                UiLanguage::ZhCn => format!("{mode:?} 安装未指定目标目录"),
                UiLanguage::EnUs => format!("No target folder was given for the {mode:?} install"),
                UiLanguage::ZhTw => format!("{mode:?} 安裝未指定目標資料夾"),
            },
            Detail::InUse { exe, holders } => {
                let (exe, holders) = (exe.display(), holders_text(holders, lang));
                match lang {
                    UiLanguage::ZhCn | UiLanguage::ZhTw => format!("{exe}：{holders}"),
                    UiLanguage::EnUs => format!("{exe}: {holders}"),
                }
            }
            Detail::LowSpace { volume, free, need } => match lang {
                UiLanguage::ZhCn => format!("{volume} 剩余 {free} 字节，需要 {need} 字节"),
                UiLanguage::EnUs => {
                    format!("{volume} has {free} bytes free, but {need} bytes are needed")
                }
                UiLanguage::ZhTw => format!("{volume} 剩餘 {free} 位元組，需要 {need} 位元組"),
            },
            Detail::Unwritable { dir, error } => {
                let dir = dir.display();
                match lang {
                    UiLanguage::ZhCn => format!("无法写入 {dir}：{error}"),
                    UiLanguage::EnUs => format!("Couldn't write to {dir}: {error}"),
                    UiLanguage::ZhTw => format!("無法寫入 {dir}：{error}"),
                }
            }
            Detail::Exit(code) => code.to_string(),
            Detail::ExitWithCause { code, cause } => {
                let cause = cause.text(lang);
                match lang {
                    UiLanguage::ZhCn => format!("载荷返回码 {code}，{cause}"),
                    UiLanguage::EnUs => format!("Exit code {code}. {cause}"),
                    UiLanguage::ZhTw => format!("內嵌安裝程式結束代碼 {code}，{cause}"),
                }
            }
            Detail::Mismatches(mismatches) => mismatches
                .iter()
                .map(|mismatch| mismatch.text(lang))
                .collect::<Vec<_>>()
                .join(match lang {
                    UiLanguage::ZhCn | UiLanguage::ZhTw => "；",
                    UiLanguage::EnUs => "; ",
                }),
        }
    }
}

impl fmt::Display for Detail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text(UiLanguage::ZhCn))
    }
}

/// 载荷在英文与繁体里说成内嵌的安装程序：看失败页的人不知道「载荷」指什么。
fn stage_text(stage: Stage, error: &str, lang: UiLanguage) -> String {
    let done = match lang {
        UiLanguage::ZhCn => match stage {
            Stage::CreateTempDir => "创建临时目录",
            Stage::ReadPayload => "读取载荷",
            Stage::WritePayload => "写入载荷",
            Stage::ReopenPayload => "重新打开载荷",
            Stage::HashPayload => "校验载荷",
            Stage::StartPayload => "启动载荷",
            Stage::WaitPayload => "等待载荷",
            Stage::WriteHandoff => "写入交接记录",
            Stage::WriteJournal => "写入半装记录",
        },
        UiLanguage::EnUs => match stage {
            Stage::CreateTempDir => "Couldn't create a temporary folder",
            Stage::ReadPayload => "Couldn't read the embedded installer",
            Stage::WritePayload => "Couldn't unpack the embedded installer",
            Stage::ReopenPayload => "Couldn't reopen the unpacked installer",
            Stage::HashPayload => "Couldn't verify the unpacked installer",
            Stage::StartPayload => "Couldn't start the unpacked installer",
            Stage::WaitPayload => "Couldn't wait for the installer to finish",
            Stage::WriteHandoff => "Couldn't write the channel switch record",
            Stage::WriteJournal => "Couldn't write the install progress record",
        },
        UiLanguage::ZhTw => match stage {
            Stage::CreateTempDir => "無法建立暫存資料夾",
            Stage::ReadPayload => "無法讀取內嵌安裝程式",
            Stage::WritePayload => "無法寫入內嵌安裝程式",
            Stage::ReopenPayload => "無法重新開啟內嵌安裝程式",
            Stage::HashPayload => "無法驗證內嵌安裝程式",
            Stage::StartPayload => "無法啟動內嵌安裝程式",
            Stage::WaitPayload => "無法等候內嵌安裝程式結束",
            Stage::WriteHandoff => "無法寫入通道切換記錄",
            Stage::WriteJournal => "無法寫入安裝進度記錄",
        },
    };
    match lang {
        UiLanguage::ZhCn | UiLanguage::ZhTw => format!("{done}：{error}"),
        UiLanguage::EnUs => format!("{done}: {error}"),
    }
}

/// 占用者写成一行；查不出时照实写查不出的原因。
pub(crate) fn holders_text(holders: &Result<Vec<Holder>, String>, lang: UiLanguage) -> String {
    match holders {
        Ok(holders) if holders.is_empty() => match lang {
            UiLanguage::ZhCn => "重启管理器没有查到占用它的进程",
            UiLanguage::EnUs => "Restart Manager found no process using it",
            UiLanguage::ZhTw => "重新啟動管理員沒有查到使用它的處理程序",
        }
        .to_owned(),
        Ok(holders) => holders
            .iter()
            .map(|holder| holder.text(lang))
            .collect::<Vec<_>>()
            .join(match lang {
                UiLanguage::ZhCn | UiLanguage::ZhTw => "、",
                UiLanguage::EnUs => ", ",
            }),
        Err(error) => match lang {
            UiLanguage::ZhCn => format!("查占用者失败：{error}"),
            UiLanguage::EnUs => format!("couldn't find out which process is using it: {error}"),
            UiLanguage::ZhTw => format!("無法查出使用它的處理程序：{error}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DENIED: &str = "os error 5";

    fn io_at(stage: Stage) -> Detail {
        Detail::Io {
            stage,
            error: DENIED.to_owned(),
        }
    }

    fn holder(name: &str, pid: u32) -> Holder {
        Holder {
            pid,
            name: name.to_owned(),
        }
    }

    fn in_use(holders: Result<Vec<Holder>, String>) -> Detail {
        Detail::InUse {
            exe: PathBuf::from(r"D:\Petalfall\Petalfall.exe"),
            holders,
        }
    }

    /// 每一种详情在三种语言下的整句。
    #[test]
    fn every_detail_reads_as_a_whole_sentence_in_each_language() {
        let cases = [
            (
                io_at(Stage::CreateTempDir),
                "创建临时目录：os error 5",
                "Couldn't create a temporary folder: os error 5",
                "無法建立暫存資料夾：os error 5",
            ),
            (
                io_at(Stage::ReadPayload),
                "读取载荷：os error 5",
                "Couldn't read the embedded installer: os error 5",
                "無法讀取內嵌安裝程式：os error 5",
            ),
            (
                io_at(Stage::WritePayload),
                "写入载荷：os error 5",
                "Couldn't unpack the embedded installer: os error 5",
                "無法寫入內嵌安裝程式：os error 5",
            ),
            (
                io_at(Stage::ReopenPayload),
                "重新打开载荷：os error 5",
                "Couldn't reopen the unpacked installer: os error 5",
                "無法重新開啟內嵌安裝程式：os error 5",
            ),
            (
                io_at(Stage::HashPayload),
                "校验载荷：os error 5",
                "Couldn't verify the unpacked installer: os error 5",
                "無法驗證內嵌安裝程式：os error 5",
            ),
            (
                io_at(Stage::StartPayload),
                "启动载荷：os error 5",
                "Couldn't start the unpacked installer: os error 5",
                "無法啟動內嵌安裝程式：os error 5",
            ),
            (
                io_at(Stage::WaitPayload),
                "等待载荷：os error 5",
                "Couldn't wait for the installer to finish: os error 5",
                "無法等候內嵌安裝程式結束：os error 5",
            ),
            (
                io_at(Stage::WriteHandoff),
                "写入交接记录：os error 5",
                "Couldn't write the channel switch record: os error 5",
                "無法寫入通道切換記錄：os error 5",
            ),
            (
                io_at(Stage::WriteJournal),
                "写入半装记录：os error 5",
                "Couldn't write the install progress record: os error 5",
                "無法寫入安裝進度記錄：os error 5",
            ),
            (
                Detail::PayloadHash {
                    expected: "aa".to_owned(),
                    actual: "bb".to_owned(),
                },
                "解压后的载荷 SHA-256 为 bb，应为 aa",
                "The unpacked installer's SHA-256 is bb, but aa was expected",
                "解壓縮後的內嵌安裝程式 SHA-256 為 bb，應為 aa",
            ),
            (
                Detail::NoTarget {
                    mode: InstallMode::Upgrade,
                },
                "Upgrade 安装未指定目标目录",
                "No target folder was given for the Upgrade install",
                "Upgrade 安裝未指定目標資料夾",
            ),
            (
                in_use(Ok(vec![holder("explorer", 4242), holder("antivirus", 7)])),
                r"D:\Petalfall\Petalfall.exe：explorer（进程 4242）、antivirus（进程 7）",
                r"D:\Petalfall\Petalfall.exe: explorer (process 4242), antivirus (process 7)",
                r"D:\Petalfall\Petalfall.exe：explorer（處理程序 4242）、antivirus（處理程序 7）",
            ),
            (
                in_use(Ok(Vec::new())),
                r"D:\Petalfall\Petalfall.exe：重启管理器没有查到占用它的进程",
                r"D:\Petalfall\Petalfall.exe: Restart Manager found no process using it",
                r"D:\Petalfall\Petalfall.exe：重新啟動管理員沒有查到使用它的處理程序",
            ),
            (
                in_use(Err(DENIED.to_owned())),
                r"D:\Petalfall\Petalfall.exe：查占用者失败：os error 5",
                r"D:\Petalfall\Petalfall.exe: couldn't find out which process is using it: os error 5",
                r"D:\Petalfall\Petalfall.exe：無法查出使用它的處理程序：os error 5",
            ),
            (Detail::Exit(1603), "1603", "1603", "1603"),
            (
                Detail::ExitWithCause {
                    code: 2,
                    cause: Box::new(Detail::LowSpace {
                        volume: r"D:\".to_owned(),
                        free: 4096,
                        need: 8192,
                    }),
                },
                r"载荷返回码 2，D:\ 剩余 4096 字节，需要 8192 字节",
                r"Exit code 2. D:\ has 4096 bytes free, but 8192 bytes are needed",
                r"內嵌安裝程式結束代碼 2，D:\ 剩餘 4096 位元組，需要 8192 位元組",
            ),
            (
                Detail::Unwritable {
                    dir: PathBuf::from(r"D:\Petalfall"),
                    error: DENIED.to_owned(),
                },
                r"无法写入 D:\Petalfall：os error 5",
                r"Couldn't write to D:\Petalfall: os error 5",
                r"無法寫入 D:\Petalfall：os error 5",
            ),
            (
                Detail::Mismatches(vec![
                    Mismatch::ExeMissing,
                    Mismatch::UninstallerEmpty,
                    Mismatch::ExeLength {
                        expected: 20,
                        actual: 10,
                    },
                    Mismatch::ExeHash {
                        expected: "aa".to_owned(),
                        actual: "bb".to_owned(),
                    },
                    Mismatch::Unreadable {
                        item: "DisplayVersion",
                        reason: DENIED.to_owned(),
                    },
                    Mismatch::DisplayVersion {
                        expected: "0.2.0".to_owned(),
                        actual: Some("0.1.0".to_owned()),
                    },
                    Mismatch::InstallLocation {
                        expected: r"D:\Petalfall".to_owned(),
                        actual: None,
                    },
                ]),
                r"Petalfall.exe 不存在；uninstall.exe 是空文件；Petalfall.exe 长度 10，应为 20；Petalfall.exe 的 SHA-256 是 bb，应为 aa；无法读取 DisplayVersion：os error 5；DisplayVersion 是 0.1.0，应为 0.2.0；InstallLocation 未写入，应为 D:\Petalfall",
                r"Petalfall.exe is missing; uninstall.exe is empty; Petalfall.exe is 10 bytes, but 20 were expected; Petalfall.exe's SHA-256 is bb, but aa was expected; couldn't read DisplayVersion: os error 5; DisplayVersion is 0.1.0, but 0.2.0 was expected; InstallLocation wasn't written, but D:\Petalfall was expected",
                r"Petalfall.exe 不存在；uninstall.exe 是空檔案；Petalfall.exe 長度 10，應為 20；Petalfall.exe 的 SHA-256 是 bb，應為 aa；無法讀取 DisplayVersion：os error 5；DisplayVersion 是 0.1.0，應為 0.2.0；InstallLocation 未寫入，應為 D:\Petalfall",
            ),
        ];
        for (detail, simplified, english, traditional) in cases {
            assert_eq!(detail.text(UiLanguage::ZhCn), simplified);
            assert_eq!(detail.text(UiLanguage::EnUs), english);
            assert_eq!(detail.text(UiLanguage::ZhTw), traditional);
        }
    }

    /// 交给失败页的详情按语言写，错误码不变；日志用的 `Display` 始终是简体中文。
    #[test]
    fn the_page_gets_its_language_while_the_log_stays_chinese() {
        let failure = Failure {
            code: FailureCode::ExtractFailed,
            detail: io_at(Stage::WritePayload),
        };

        assert_eq!(
            failure.to_contract(UiLanguage::EnUs),
            contract::Failure {
                code: FailureCode::ExtractFailed,
                detail: "Couldn't unpack the embedded installer: os error 5".to_owned(),
            }
        );
        assert_eq!(
            failure.text(UiLanguage::ZhTw),
            "ExtractFailed: 無法寫入內嵌安裝程式：os error 5"
        );
        assert_eq!(failure.to_string(), "ExtractFailed: 写入载荷：os error 5");
    }
}
