//! PCL 为单个版本保存的设置：`versions/<id>/PCL/Setup.ini`。
//!
//! 文件每行 `键:值`，按第一个冒号切开，没有段，同一个键出现多次时以后出现的为准。只读其中与落樱实例设置对应的
//! 几项；文件里写的是来源的默认值（内存跟随全局、Java 自动等）时一律视为没有单独设置。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::error::{CoreError, Result};

use super::{ForeignInvalidReason, ForeignLaunchSettings, IgnoredReason, IgnoredSetting};

/// `VersionRamCustom` 没写进文件时来源用的默认刻度（3 GB）。
const RAM_CUSTOM_DEFAULT: i64 = 15;

/// 读 `version_dir/PCL/Setup.ini`；没有这个文件为 Ok(None)。返回设置与文件修改时间。
pub(super) fn read_version_settings(
    version_dir: &Path,
) -> Result<Option<(ForeignLaunchSettings, SystemTime)>> {
    let path = version_dir.join("PCL").join("Setup.ini");
    let io_error = |source| petalfall_base::Error::Io {
        path: path.clone(),
        source,
    };
    let mut file = match File::open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(source).into()),
    };
    let modified = file
        .metadata()
        .and_then(|meta| meta.modified())
        .map_err(io_error)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(io_error)?;
    let text =
        String::from_utf8(bytes).map_err(|_| invalid(&path, ForeignInvalidReason::NotUtf8))?;
    let settings = Setup::parse(&path, &text).settings()?;
    Ok(Some((settings, modified)))
}

/// 一份解析好的 Setup.ini。
struct Setup<'a> {
    path: &'a Path,
    entries: HashMap<&'a str, &'a str>,
}

impl<'a> Setup<'a> {
    /// 逐行按第一个冒号切成键与值（值里可以再有冒号，如 `-XX:+UseG1GC`）；没有冒号或键为空的行跳过。
    fn parse(path: &'a Path, text: &'a str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let entries = text
            .split(['\r', '\n'])
            .filter_map(|line| line.split_once(':'))
            .filter(|(key, _)| !key.is_empty())
            .collect();
        Self { path, entries }
    }

    fn settings(&self) -> Result<ForeignLaunchSettings> {
        let mut ignored = Vec::new();
        let max_memory_mb = self.memory_mb()?;
        let isolation = self.isolation()?;
        let java = self.java(&mut ignored)?;
        let jvm_args = self.text("VersionAdvanceJvm").map(str::to_owned);
        // 游戏参数落樱没有对应的设置项；启动前命令有，但只由玩家本人填写。
        for (key, reason) in [
            ("VersionAdvanceGame", IgnoredReason::NoCounterpart),
            ("VersionAdvanceRun", IgnoredReason::EnterManually),
        ] {
            if self.text(key).is_some() {
                ignored.push(IgnoredSetting {
                    key: key.to_owned(),
                    reason,
                });
            }
        }
        Ok(ForeignLaunchSettings {
            isolation,
            max_memory_mb,
            java,
            jvm_args,
            ignored,
            ..Default::default()
        })
    }

    /// `VersionRamType` 为 1（自定义）时按滑杆刻度换算；0（自动分配）与 2（跟随全局，默认值）都不迁移。
    fn memory_mb(&self) -> Result<Option<u32>> {
        if self.integer("VersionRamType")? != Some(1) {
            return Ok(None);
        }
        const TICK: &str = "VersionRamCustom";
        let tick = self.integer(TICK)?.unwrap_or(RAM_CUSTOM_DEFAULT);
        ram_tick_to_mb(tick).map(Some).ok_or_else(|| {
            invalid(
                self.path,
                ForeignInvalidReason::OutOfRange {
                    key: TICK.to_owned(),
                },
            )
        })
    }

    /// 先看 `VersionArgumentIndieV2`；来源首次用到这个版本时才把它写进文件，没有时看旧键：1 开启、2 关闭，
    /// -1（未决定）与 0（跟随全局）不迁移。
    fn isolation(&self) -> Result<Option<bool>> {
        if let Some(isolated) = self.boolean("VersionArgumentIndieV2")? {
            return Ok(Some(isolated));
        }
        Ok(match self.integer("VersionArgumentIndie")? {
            Some(1) => Some(true),
            Some(2) => Some(false),
            _ => None,
        })
    }

    /// `VersionArgumentJavaV2` 在时以它为准：3（强制指定）的 Java 记在别的文件里，读不到；0、1、2 都是按规则自动挑，
    /// 落樱同样自动选。没有它时看旧键 `VersionArgumentJavaSelect`：以 `{` 开头的是 Java 的 JSON，取 `Path`；
    /// 其余（「使用全局设置」）为没有指定。
    fn java(&self, ignored: &mut Vec<IgnoredSetting>) -> Result<Option<PathBuf>> {
        const V2: &str = "VersionArgumentJavaV2";
        const LEGACY: &str = "VersionArgumentJavaSelect";
        match self.integer(V2)? {
            Some(3) => {
                ignored.push(IgnoredSetting {
                    key: V2.to_owned(),
                    reason: IgnoredReason::PclJavaElsewhere,
                });
                return Ok(None);
            }
            Some(_) => return Ok(None),
            None => {}
        }
        let Some(select) = self.entries.get(LEGACY).copied().map(str::trim) else {
            return Ok(None);
        };
        if !select.starts_with('{') {
            return Ok(None);
        }
        let entry: serde_json::Value = serde_json::from_str(select).map_err(|err| {
            invalid(
                self.path,
                ForeignInvalidReason::ValueNotJson {
                    key: LEGACY.to_owned(),
                    error: err.to_string(),
                },
            )
        })?;
        let folder = entry
            .get("Path")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|folder| !folder.is_empty())
            .ok_or_else(|| {
                invalid(
                    self.path,
                    ForeignInvalidReason::NoJavaPath {
                        key: LEGACY.to_owned(),
                    },
                )
            })?;
        Ok(Some(java_executable(PathBuf::from(folder))))
    }

    /// 去掉首尾空白后的值；没有这个键或值为空白时为 None。
    fn text(&self, key: &str) -> Option<&'a str> {
        self.entries
            .get(key)
            .copied()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    fn integer(&self, key: &str) -> Result<Option<i64>> {
        self.entries
            .get(key)
            .map(|value| {
                value.trim().parse().map_err(|_| {
                    invalid(
                        self.path,
                        ForeignInvalidReason::NotInteger {
                            key: key.to_owned(),
                        },
                    )
                })
            })
            .transpose()
    }

    /// 布尔值按 .NET 的写法存：`True`、`False`。
    fn boolean(&self, key: &str) -> Result<Option<bool>> {
        self.entries
            .get(key)
            .map(|value| {
                let value = value.trim();
                if value.eq_ignore_ascii_case("true") {
                    Ok(true)
                } else if value.eq_ignore_ascii_case("false") {
                    Ok(false)
                } else {
                    Err(invalid(
                        self.path,
                        ForeignInvalidReason::NotTrueFalse {
                            key: key.to_owned(),
                        },
                    ))
                }
            })
            .transpose()
    }
}

/// 内存滑杆的刻度换成 MB（GB × 1024，四舍五入）。刻度到 GB 照来源的换算分四段：≤ 12 为 `刻度 × 0.1 + 0.3`，
/// ≤ 25 为 `(刻度 − 12) × 0.5 + 1.5`，≤ 33 为 `(刻度 − 25) + 8`，其余 `(刻度 − 33) × 2 + 16`。以 0.1 GB 为单位
/// 做整数运算，免得浮点误差把正好的整数算偏。负数与溢出为 None。
fn ram_tick_to_mb(tick: i64) -> Option<u32> {
    let tick = u64::try_from(tick).ok()?;
    let tenths_gb = match tick {
        0..=12 => tick + 3,
        13..=25 => (tick - 12) * 5 + 15,
        26..=33 => (tick - 25) * 10 + 80,
        _ => (tick - 33).checked_mul(20)?.checked_add(160)?,
    };
    let mb = tenths_gb.checked_mul(1024)?.checked_add(5)? / 10;
    u32::try_from(mb).ok()
}

/// 文件里记的是 Java 所在的文件夹（选 java.exe 后去掉文件名），落樱要可执行文件：依次找 javaw.exe、java.exe。
/// 本身已是文件的原样用；文件夹不在或里面都没有时交回 javaw.exe 的路径，由映射一步报「未找到」。
fn java_executable(folder: PathBuf) -> PathBuf {
    if folder.is_file() {
        return folder;
    }
    for name in ["javaw.exe", "java.exe"] {
        let candidate = folder.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    folder.join("javaw.exe")
}

fn invalid(path: &Path, reason: ForeignInvalidReason) -> CoreError {
    CoreError::ForeignInstanceInvalid {
        path: path.to_owned(),
        reason,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// 在临时版本目录里写 `PCL/Setup.ini`（原样字节）后读出来。
    fn read_bytes(bytes: &[u8]) -> Result<Option<(ForeignLaunchSettings, SystemTime)>> {
        let temp = tempfile::tempdir().unwrap();
        let pcl = temp.path().join("PCL");
        fs::create_dir(&pcl).unwrap();
        fs::write(pcl.join("Setup.ini"), bytes).unwrap();
        read_version_settings(temp.path())
    }

    /// 按 CRLF 换行写，与来源写入时一致。
    fn read(lines: &[&str]) -> ForeignLaunchSettings {
        read_bytes(lines.join("\r\n").as_bytes())
            .unwrap()
            .expect("有 Setup.ini")
            .0
    }

    fn ignored(key: &str, reason: IgnoredReason) -> IgnoredSetting {
        IgnoredSetting {
            key: key.to_owned(),
            reason,
        }
    }

    fn invalid_reason(result: Result<Option<(ForeignLaunchSettings, SystemTime)>>) -> String {
        match result {
            Err(CoreError::ForeignInstanceInvalid { path, reason }) => {
                assert!(path.ends_with("PCL/Setup.ini"), "{}", path.display());
                reason.to_string()
            }
            other => panic!("期望 ForeignInstanceInvalid，得到 {other:?}"),
        }
    }

    #[test]
    fn missing_file_is_none() {
        let temp = tempfile::tempdir().unwrap();
        assert!(read_version_settings(temp.path()).unwrap().is_none());
        // 有 `PCL` 文件夹但没有 Setup.ini。
        fs::create_dir(temp.path().join("PCL")).unwrap();
        assert!(read_version_settings(temp.path()).unwrap().is_none());
        // 版本目录本身都不在。
        assert!(
            read_version_settings(&temp.path().join("gone"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn returns_the_file_modified_time() {
        let temp = tempfile::tempdir().unwrap();
        let ini = temp.path().join("PCL").join("Setup.ini");
        fs::create_dir(ini.parent().unwrap()).unwrap();
        fs::write(&ini, "VersionRamType:2\r\n").unwrap();
        let (_, modified) = read_version_settings(temp.path()).unwrap().unwrap();
        assert_eq!(modified, fs::metadata(&ini).unwrap().modified().unwrap());
    }

    #[test]
    fn ram_ticks_convert_at_every_band_edge() {
        for (tick, mb) in [
            // 0.3 GB
            (0, 307),
            // 1.5 GB
            (12, 1536),
            // 2 GB
            (13, 2048),
            // 8 GB
            (25, 8192),
            // 9 GB
            (26, 9216),
            // 16 GB
            (33, 16384),
            // 18 GB
            (34, 18432),
            // 0.8 GB = 819.2 MB
            (5, 819),
            // 2.5 GB
            (14, 2560),
        ] {
            let tick_line = format!("VersionRamCustom:{tick}");
            let settings = read(&["VersionRamType:1", &tick_line]);
            assert_eq!(settings.max_memory_mb, Some(mb), "刻度 {tick}");
        }
    }

    #[test]
    fn memory_is_migrated_only_when_custom() {
        // 自动分配与跟随全局都不迁移，哪怕文件里留着刻度。
        for kind in ["0", "2"] {
            let kind_line = format!("VersionRamType:{kind}");
            let settings = read(&[&kind_line, "VersionRamCustom:20"]);
            assert_eq!(settings.max_memory_mb, None, "VersionRamType {kind}");
        }
        assert_eq!(read(&["VersionRamCustom:20"]).max_memory_mb, None);
        // 选了自定义但没动过滑杆：默认刻度 15，即 3 GB。
        assert_eq!(read(&["VersionRamType:1"]).max_memory_mb, Some(3072));
    }

    #[test]
    fn out_of_range_or_malformed_memory_is_invalid() {
        let reason = invalid_reason(read_bytes(b"VersionRamType:1\r\nVersionRamCustom:-1\r\n"));
        assert_eq!(reason, "VersionRamCustom 的值超出范围");
        let reason = invalid_reason(read_bytes(
            b"VersionRamType:1\r\nVersionRamCustom:999999999999\r\n",
        ));
        assert_eq!(reason, "VersionRamCustom 的值超出范围");
        let reason = invalid_reason(read_bytes(b"VersionRamType:custom\r\n"));
        assert_eq!(reason, "VersionRamType 的值不是整数");
    }

    #[test]
    fn isolation_prefers_v2_over_the_legacy_key() {
        assert_eq!(read(&["VersionArgumentIndieV2:True"]).isolation, Some(true));
        assert_eq!(
            read(&["VersionArgumentIndieV2:False"]).isolation,
            Some(false)
        );
        // 两个键并存且说法相反：以 V2 为准。
        assert_eq!(
            read(&["VersionArgumentIndie:1", "VersionArgumentIndieV2:False"]).isolation,
            Some(false)
        );
        assert_eq!(
            read(&["VersionArgumentIndieV2:True", "VersionArgumentIndie:2"]).isolation,
            Some(true)
        );
        assert_eq!(read(&["VersionRamType:2"]).isolation, None);
    }

    #[test]
    fn legacy_isolation_key_maps_each_value() {
        for (value, isolation) in [
            ("-1", None),
            ("0", None),
            ("1", Some(true)),
            ("2", Some(false)),
        ] {
            let line = format!("VersionArgumentIndie:{value}");
            assert_eq!(read(&[&line]).isolation, isolation, "旧键 {value}");
        }
        let reason = invalid_reason(read_bytes(b"VersionArgumentIndieV2:yes\r\n"));
        assert_eq!(reason, "VersionArgumentIndieV2 的值不是 True 或 False");
    }

    /// 旧键里存的 Java：`Path` 是 java.exe 所在的文件夹，以 `\` 结尾。
    fn java_select(folder: &Path) -> String {
        let entry = serde_json::json!({
            "Path": format!("{}\\", folder.display()),
            "VersionString": "17.0.8",
            "IsJre": false,
            "Is64Bit": true,
            "IsUserImport": true,
        });
        format!("VersionArgumentJavaSelect:{entry}")
    }

    #[test]
    fn legacy_java_json_resolves_to_the_executable_in_its_folder() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("jdk-17").join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("java.exe"), b"").unwrap();
        // 只有 java.exe 时用它。
        assert_eq!(read(&[&java_select(&bin)]).java, Some(bin.join("java.exe")));
        // 两个都有时用 javaw.exe。
        fs::write(bin.join("javaw.exe"), b"").unwrap();
        assert_eq!(
            read(&[&java_select(&bin)]).java,
            Some(bin.join("javaw.exe"))
        );
        // 文件夹已不在：交回 javaw.exe 的路径，由映射报未找到。
        let gone = temp.path().join("jdk-8").join("bin");
        let settings = read(&[&java_select(&gone)]);
        assert_eq!(settings.java, Some(gone.join("javaw.exe")));
        assert!(settings.ignored.is_empty());
    }

    #[test]
    fn java_v2_wins_over_the_legacy_key() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("javaw.exe"), b"").unwrap();
        let legacy = java_select(temp.path());

        // 强制指定：记在别的文件里，列为不迁移。
        let settings = read(&["VersionArgumentJavaV2:3", &legacy]);
        assert_eq!(settings.java, None);
        assert_eq!(
            settings.ignored,
            vec![ignored(
                "VersionArgumentJavaV2",
                IgnoredReason::PclJavaElsewhere
            )]
        );

        // 自动、按版本范围、版本文件夹里的 Java：不迁移，也不算丢下的设置。
        for mode in ["0", "1", "2"] {
            let mode_line = format!("VersionArgumentJavaV2:{mode}");
            let settings = read(&[&mode_line, &legacy]);
            assert_eq!(settings.java, None, "模式 {mode}");
            assert!(settings.ignored.is_empty(), "模式 {mode}");
        }
    }

    #[test]
    fn legacy_java_without_a_choice_or_with_bad_json() {
        let settings = read(&["VersionArgumentJavaSelect:使用全局设置"]);
        assert_eq!(settings.java, None);
        assert!(settings.ignored.is_empty());

        let reason = invalid_reason(read_bytes(
            "VersionArgumentJavaSelect:{\"Path\":\r\n".as_bytes(),
        ));
        assert!(
            reason.starts_with("VersionArgumentJavaSelect 不是有效的 JSON："),
            "{reason}"
        );
        let reason = invalid_reason(read_bytes(
            b"VersionArgumentJavaSelect:{\"VersionString\":\"17\"}\r\n",
        ));
        assert_eq!(reason, "VersionArgumentJavaSelect 中没有 Java 路径");
    }

    #[test]
    fn jvm_args_are_kept_and_game_args_and_commands_are_listed() {
        let settings = read(&[
            "VersionAdvanceJvm:-XX:+UseG1GC -Dfile.encoding=UTF-8",
            "VersionAdvanceGame:--server mc.example.org",
            "VersionAdvanceRun:\"D:\\tools\\sync.bat\"",
        ]);
        // 值里的冒号原样保留：只按第一个冒号切。
        assert_eq!(
            settings.jvm_args.as_deref(),
            Some("-XX:+UseG1GC -Dfile.encoding=UTF-8")
        );
        assert_eq!(
            settings.ignored,
            vec![
                ignored("VersionAdvanceGame", IgnoredReason::NoCounterpart),
                ignored("VersionAdvanceRun", IgnoredReason::EnterManually),
            ]
        );

        // 空的参数与命令（默认值）什么都不算。
        let settings = read(&[
            "VersionAdvanceJvm:",
            "VersionAdvanceGame: ",
            "VersionAdvanceRun:",
        ]);
        assert_eq!(settings, ForeignLaunchSettings::default());
    }

    #[test]
    fn bom_crlf_lone_cr_and_repeated_keys() {
        let settings = read_bytes(
            "\u{feff}VersionRamType:1\r\nVersionRamCustom:12\r\n\r\nno colon here\r\n:orphan\rVersionRamCustom:13\n"
                .as_bytes(),
        )
        .unwrap()
        .unwrap()
        .0;
        // BOM 不粘在第一个键上；后出现的刻度生效。
        assert_eq!(settings.max_memory_mb, Some(2048));
    }

    #[test]
    fn non_utf8_file_is_invalid() {
        // 「内存」的 GBK 编码。
        let reason = invalid_reason(read_bytes(b"VersionArgumentTitle:\xc4\xda\xb4\xe6\r\n"));
        assert_eq!(reason, "文件不是 UTF-8 编码的文本");
    }

    #[test]
    fn a_typical_file_reads_every_mapped_setting() {
        let settings = read(&[
            "VersionArgumentIndieV2:False",
            "VersionRamType:1",
            "VersionRamCustom:21",
            "VersionArgumentJavaV2:0",
            "VersionArgumentJavaSelect:使用全局设置",
            "VersionAdvanceJvm:-Xss4M",
            "VersionArgumentTitle:樱花生存",
            "VersionServerEnter:",
            "",
        ]);
        assert_eq!(
            settings,
            ForeignLaunchSettings {
                isolation: Some(false),
                // (21 − 12) × 0.5 + 1.5 = 6 GB
                max_memory_mb: Some(6144),
                jvm_args: Some("-Xss4M".to_owned()),
                ..Default::default()
            }
        );
    }
}
