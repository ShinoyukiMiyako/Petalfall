//! 账本与应用日志用的校验值。

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChecksumAlgo {
    Sha1,
    Sha256,
    Sha512,
    Crc32,
}

impl ChecksumAlgo {
    /// 落盘写法里冒号前的那一段。
    fn prefix(self) -> &'static str {
        match self {
            ChecksumAlgo::Sha1 => "sha1",
            ChecksumAlgo::Sha256 => "sha256",
            ChecksumAlgo::Sha512 => "sha512",
            ChecksumAlgo::Crc32 => "crc32",
        }
    }
}

/// 落盘写成 "sha1:<40 位>"、"sha256:<64 位>"、"sha512:<128 位>"、"crc32:<8 位>"，十六进制小写。按整串比相等；
/// 前缀认不出（更新的版本写的）时 `algo()` 为 None，整串照样原样写回。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Checksum(String);

impl Checksum {
    /// 平台给的十六进制可能是大写，转小写后再拼，按整串比相等才不受写法影响。
    pub fn sha1(hex: &str) -> Self {
        Self::tagged(ChecksumAlgo::Sha1, hex)
    }

    pub fn sha256(hex: &str) -> Self {
        Self::tagged(ChecksumAlgo::Sha256, hex)
    }

    pub fn sha512(hex: &str) -> Self {
        Self::tagged(ChecksumAlgo::Sha512, hex)
    }

    pub fn crc32(value: u32) -> Self {
        Self(format!("crc32:{value:08x}"))
    }

    pub fn algo(&self) -> Option<ChecksumAlgo> {
        let (prefix, _) = self.0.split_once(':')?;
        [
            ChecksumAlgo::Sha1,
            ChecksumAlgo::Sha256,
            ChecksumAlgo::Sha512,
            ChecksumAlgo::Crc32,
        ]
        .into_iter()
        .find(|algo| algo.prefix() == prefix)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn tagged(algo: ChecksumAlgo, hex: &str) -> Self {
        Self(format!("{}:{}", algo.prefix(), hex.to_ascii_lowercase()))
    }
}

impl Serialize for Checksum {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Checksum {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self)
    }
}

/// 应用日志里一个文件的样子：sha1 与大小。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMark {
    pub sha1: String,
    pub size: u64,
}

/// 读文件算校验值（放到阻塞线程上算）。
pub async fn checksum_file(path: &Path, algo: ChecksumAlgo) -> Result<Checksum> {
    match algo {
        ChecksumAlgo::Sha1 => Ok(Checksum::sha1(&petalfall_base::fs::sha1_hex(path).await?)),
        ChecksumAlgo::Sha256 => Ok(Checksum::sha256(
            &petalfall_base::fs::sha256_hex(path).await?,
        )),
        ChecksumAlgo::Sha512 => Ok(Checksum::sha512(
            &petalfall_base::fs::sha512_hex(path).await?,
        )),
        ChecksumAlgo::Crc32 => {
            let path = path.to_owned();
            let value = tokio::task::spawn_blocking(move || crc32_file(&path)).await??;
            Ok(Checksum::crc32(value))
        }
    }
}

pub fn checksum_bytes(bytes: &[u8], algo: ChecksumAlgo) -> Checksum {
    match algo {
        ChecksumAlgo::Sha1 => Checksum::sha1(&lower_hex(&Sha1::digest(bytes))),
        ChecksumAlgo::Sha256 => Checksum::sha256(&lower_hex(&Sha256::digest(bytes))),
        ChecksumAlgo::Sha512 => Checksum::sha512(&lower_hex(&Sha512::digest(bytes))),
        ChecksumAlgo::Crc32 => Checksum::crc32(crc32fast::hash(bytes)),
    }
}

/// 不存在为 None；位置上是目录或链接报 io 错误。
pub async fn mark_file(path: &Path) -> Result<Option<FileMark>> {
    // 不跟随链接：日志记的是这个位置上的文件本身，链接指向哪里与它无关。
    let meta = match tokio::fs::symlink_metadata(path).await {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(io_error(path, source)),
    };
    let kind = meta.file_type();
    if kind.is_symlink() {
        return Err(io_error(
            path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "此处是符号链接或目录联接，不是文件",
            ),
        ));
    }
    if kind.is_dir() {
        return Err(io_error(
            path,
            std::io::Error::new(std::io::ErrorKind::IsADirectory, "此处是目录，不是文件"),
        ));
    }
    let sha1 = petalfall_base::fs::sha1_hex(path).await?;
    Ok(Some(FileMark {
        sha1,
        size: meta.len(),
    }))
}

pub fn mark_bytes(bytes: &[u8]) -> FileMark {
    FileMark {
        sha1: lower_hex(&Sha1::digest(bytes)),
        size: bytes.len() as u64,
    }
}

fn lower_hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn io_error(path: &Path, source: std::io::Error) -> crate::error::CoreError {
    petalfall_base::Error::Io {
        path: PathBuf::from(path),
        source,
    }
    .into()
}

/// 分块读，不把整个文件读进内存：覆盖文件里有几百 MB 的资源包与存档。
fn crc32_file(path: &Path) -> Result<u32> {
    let mut file = std::fs::File::open(path).map_err(|source| io_error(path, source))?;
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|source| io_error(path, source))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_are_tagged_lowercase_strings() {
        assert_eq!(
            Checksum::sha1("A9993E364706816ABA3E25717850C26C9CD0D89D").as_str(),
            "sha1:a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            Checksum::sha256("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD")
                .as_str(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(Checksum::crc32(0x0012_abcd).as_str(), "crc32:0012abcd");
        assert_eq!(Checksum::sha1("ab").algo(), Some(ChecksumAlgo::Sha1));
        assert_eq!(Checksum::sha256("ab").algo(), Some(ChecksumAlgo::Sha256));
        assert_eq!(Checksum::sha512("ab").algo(), Some(ChecksumAlgo::Sha512));
        assert_eq!(Checksum::crc32(1).algo(), Some(ChecksumAlgo::Crc32));
    }

    #[test]
    fn unknown_prefixes_round_trip_unchanged() {
        let read: Checksum = serde_json::from_str("\"blake3:00ff\"").unwrap();
        assert_eq!(read.algo(), None);
        assert_eq!(serde_json::to_string(&read).unwrap(), "\"blake3:00ff\"");
        let bare: Checksum = serde_json::from_str("\"00ff\"").unwrap();
        assert_eq!(bare.algo(), None);
    }

    #[test]
    fn byte_checksums_match_known_vectors() {
        assert_eq!(
            checksum_bytes(b"abc", ChecksumAlgo::Sha1).as_str(),
            "sha1:a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            checksum_bytes(b"abc", ChecksumAlgo::Sha256).as_str(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            checksum_bytes(b"abc", ChecksumAlgo::Sha512).as_str(),
            "sha512:ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        // CRC-32/ISO-HDLC("123456789") = cbf43926，zip 用的就是这一种。
        assert_eq!(
            checksum_bytes(b"123456789", ChecksumAlgo::Crc32).as_str(),
            "crc32:cbf43926"
        );
        assert_eq!(
            mark_bytes(b"abc"),
            FileMark {
                sha1: "a9993e364706816aba3e25717850c26c9cd0d89d".into(),
                size: 3,
            }
        );
    }

    #[tokio::test]
    async fn file_checksums_agree_with_byte_checksums() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bin");
        // 超过一个读块，分块累计要与一次算出的相同。
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        for algo in [
            ChecksumAlgo::Sha1,
            ChecksumAlgo::Sha256,
            ChecksumAlgo::Sha512,
            ChecksumAlgo::Crc32,
        ] {
            assert_eq!(
                checksum_file(&path, algo).await.unwrap(),
                checksum_bytes(&bytes, algo)
            );
        }
        assert_eq!(mark_file(&path).await.unwrap(), Some(mark_bytes(&bytes)));
    }

    #[tokio::test]
    async fn marking_a_missing_file_is_none_and_a_directory_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(mark_file(&dir.path().join("missing")).await.unwrap(), None);
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        assert!(matches!(
            mark_file(&sub).await,
            Err(crate::error::CoreError::Base(petalfall_base::Error::Io { path, .. })) if path == sub
        ));
    }
}
