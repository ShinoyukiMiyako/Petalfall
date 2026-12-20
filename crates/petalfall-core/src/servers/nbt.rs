//! 读游戏的多人游戏列表 `servers.dat`：未压缩 NBT，根复合标签里一个 `servers` 列表，
//! 每项是含 `name`、`ip`（及 `icon`、`acceptTextures` 等）的复合标签。
//!
//! 只实现读取这份文件需要的那部分 NBT：认得全部标签类型以便跳过不关心的字段，
//! 字符串按 Java 的「改良 UTF-8」解码（补充平面字符是两个代理项各编 3 字节）。

/// 列表里的一台服务器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedServer {
    pub name: String,
    pub address: String,
}

/// 解析失败的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NbtError {
    #[error("数据在第 {0} 字节处提前结束")]
    Truncated(usize),
    #[error("第 {offset} 字节处出现未知标签类型 {tag}")]
    UnknownTag { offset: usize, tag: u8 },
    #[error("根标签不是复合标签")]
    RootNotCompound,
    #[error("嵌套层数超过上限")]
    TooDeep,
    #[error("servers 列表的元素不是复合标签")]
    ServersNotCompounds,
}

const TAG_END: u8 = 0;
const TAG_BYTE: u8 = 1;
const TAG_LIST: u8 = 9;
const TAG_COMPOUND: u8 = 10;
const TAG_STRING: u8 = 8;
/// 嵌套上限：正常的 servers.dat 只有三层，异常数据不该把栈打穿。
const MAX_DEPTH: usize = 64;

/// 解析 `servers.dat` 的字节内容，返回列表顺序的服务器；缺 `ip` 的条目跳过。游戏把直连与快速加入过的地址也记在这个
/// 列表里，带 `hidden` 标记、名字是默认的「Minecraft Server」，多人游戏列表里不显示，这里同样跳过。
pub fn parse_servers_dat(bytes: &[u8]) -> Result<Vec<ListedServer>, NbtError> {
    let mut reader = Reader { bytes, pos: 0 };
    if reader.u8()? != TAG_COMPOUND {
        return Err(NbtError::RootNotCompound);
    }
    reader.string()?;
    let mut servers = Vec::new();
    loop {
        let tag = reader.u8()?;
        if tag == TAG_END {
            break;
        }
        let name = reader.string()?;
        if tag == TAG_LIST && name == "servers" {
            let element = reader.u8()?;
            let count = reader.i32()?.max(0);
            for _ in 0..count {
                if element == TAG_COMPOUND {
                    if let (Some(server), false) = read_entry(&mut reader)? {
                        servers.push(server);
                    }
                } else {
                    reader.skip(element, 1)?;
                }
            }
        } else {
            reader.skip(tag, 1)?;
        }
    }
    Ok(servers)
}

/// 一台服务器与它的 `hidden` 标记。
fn read_entry(reader: &mut Reader<'_>) -> Result<(Option<ListedServer>, bool), NbtError> {
    let mut name = None;
    let mut ip = None;
    let mut hidden = false;
    loop {
        let tag = reader.u8()?;
        if tag == TAG_END {
            break;
        }
        let key = reader.string()?;
        match (tag, key.as_str()) {
            (TAG_STRING, "name") => name = Some(reader.string()?),
            (TAG_STRING, "ip") => ip = Some(reader.string()?),
            (TAG_BYTE, "hidden") => hidden = reader.u8()? != 0,
            _ => reader.skip(tag, 2)?,
        }
    }
    let server = ip
        .map(|address| address.trim().to_owned())
        .filter(|address| !address.is_empty())
        .map(|address| ListedServer {
            name: name.unwrap_or_else(|| address.clone()),
            address,
        });
    Ok((server, hidden))
}

/// 列表里一台服务器在文件里的原样字节：复合标签的负载（各个具名标签与结尾的 TAG_END）。合并列表时按原字节搬，
/// 图标、资源包选项与这里不认识的字段都随行，不经解析再写回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawServer<'a> {
    /// 去掉首尾空白的 `ip`；没有或为空时为 `None`。
    pub(crate) address: Option<String>,
    /// 游戏记下的直连与快速加入过的服务器：同在这个列表里，带 `hidden` 标记，多人游戏列表里不显示。
    pub(crate) hidden: bool,
    pub(crate) bytes: &'a [u8],
}

/// 一份 `servers.dat` 与其中 `servers` 列表的位置，往列表末尾追加条目时只改元素数，其余字节原样保留。
pub(crate) struct RawServerList<'a> {
    bytes: &'a [u8],
    /// 第一个 `servers` 列表的位置；根标签里没有这个列表时为 `None`。
    list: Option<ListSpan>,
    /// 根复合标签结尾的 TAG_END 所在位置。
    root_end: usize,
    servers: Vec<RawServer<'a>>,
}

struct ListSpan {
    /// 元素类型那个字节的位置，后面紧跟 4 字节的元素数。
    element_at: usize,
    /// 最后一个元素之后的位置。
    end: usize,
}

impl<'a> RawServerList<'a> {
    /// 解析出列表里的每一台服务器（缺 `ip` 的也在，地址为 `None`）。列表的元素不是复合标签时报错：按原字节追加的
    /// 条目会与它们混在一个类型不同的列表里。
    pub(crate) fn parse(bytes: &'a [u8]) -> Result<Self, NbtError> {
        let mut reader = Reader { bytes, pos: 0 };
        if reader.u8()? != TAG_COMPOUND {
            return Err(NbtError::RootNotCompound);
        }
        reader.string()?;
        let mut list = None;
        let mut servers = Vec::new();
        loop {
            let at = reader.pos;
            let tag = reader.u8()?;
            if tag == TAG_END {
                return Ok(Self {
                    bytes,
                    list,
                    root_end: at,
                    servers,
                });
            }
            let name = reader.string()?;
            if tag != TAG_LIST || name != "servers" || list.is_some() {
                reader.skip(tag, 1)?;
                continue;
            }
            let element_at = reader.pos;
            let element = reader.u8()?;
            let count = reader.i32()?.max(0);
            if element != TAG_COMPOUND && count > 0 {
                return Err(NbtError::ServersNotCompounds);
            }
            for _ in 0..count {
                let start = reader.pos;
                let (server, hidden) = read_entry(&mut reader)?;
                servers.push(RawServer {
                    address: server.map(|server| server.address),
                    hidden,
                    bytes: &bytes[start..reader.pos],
                });
            }
            list = Some(ListSpan {
                element_at,
                end: reader.pos,
            });
        }
    }

    pub(crate) fn servers(&self) -> &[RawServer<'a>] {
        &self.servers
    }

    /// 在列表末尾追加这些条目（复合标签的负载）后的整份内容；根标签里没有列表时在根的末尾新建一个。
    pub(crate) fn with_appended(&self, extra: &[&[u8]]) -> Vec<u8> {
        let bytes = self.bytes;
        let mut out =
            Vec::with_capacity(bytes.len() + extra.iter().map(|e| e.len()).sum::<usize>() + 16);
        match &self.list {
            Some(list) => {
                out.extend_from_slice(&bytes[..list.element_at]);
                // 空列表可能记成元素类型 TAG_END，追加之后一律是复合标签。
                out.push(TAG_COMPOUND);
                out.extend_from_slice(&list_count(self.servers.len() + extra.len()).to_be_bytes());
                out.extend_from_slice(&bytes[list.element_at + 5..list.end]);
                for entry in extra {
                    out.extend_from_slice(entry);
                }
                out.extend_from_slice(&bytes[list.end..]);
            }
            None => {
                out.extend_from_slice(&bytes[..self.root_end]);
                push_servers_list(&mut out, extra);
                out.extend_from_slice(&bytes[self.root_end..]);
            }
        }
        out
    }
}

/// 只装着这些条目的一份新 `servers.dat`，与游戏写出的结构相同：根复合标签不具名，里面一个 `servers` 列表。
pub(crate) fn servers_dat_with(entries: &[&[u8]]) -> Vec<u8> {
    let mut out = vec![TAG_COMPOUND, 0, 0];
    push_servers_list(&mut out, entries);
    out.push(TAG_END);
    out
}

fn push_servers_list(out: &mut Vec<u8>, entries: &[&[u8]]) {
    const NAME: &[u8] = b"servers";
    out.push(TAG_LIST);
    out.extend_from_slice(&(NAME.len() as u16).to_be_bytes());
    out.extend_from_slice(NAME);
    out.push(TAG_COMPOUND);
    out.extend_from_slice(&list_count(entries.len()).to_be_bytes());
    for entry in entries {
        out.extend_from_slice(entry);
    }
}

fn list_count(count: usize) -> i32 {
    i32::try_from(count).expect("列表条目数来自内存里的文件，不会超过 i32")
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], NbtError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&end| end <= self.bytes.len())
            .ok_or(NbtError::Truncated(self.pos))?;
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, NbtError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, NbtError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn i32(&mut self) -> Result<i32, NbtError> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string(&mut self) -> Result<String, NbtError> {
        let len = usize::from(self.u16()?);
        Ok(decode_modified_utf8(self.take(len)?))
    }

    /// 跳过一个负载（不含标签类型与名字）。
    fn skip(&mut self, tag: u8, depth: usize) -> Result<(), NbtError> {
        if depth > MAX_DEPTH {
            return Err(NbtError::TooDeep);
        }
        let fixed = |width: usize, count: i32| width * usize::try_from(count.max(0)).unwrap_or(0);
        match tag {
            1 => self.take(1).map(drop),
            2 => self.take(2).map(drop),
            3 | 5 => self.take(4).map(drop),
            4 | 6 => self.take(8).map(drop),
            7 => {
                let count = self.i32()?;
                self.take(fixed(1, count)).map(drop)
            }
            TAG_STRING => self.string().map(drop),
            TAG_LIST => {
                let element = self.u8()?;
                let count = self.i32()?.max(0);
                for _ in 0..count {
                    self.skip(element, depth + 1)?;
                }
                Ok(())
            }
            TAG_COMPOUND => loop {
                let inner = self.u8()?;
                if inner == TAG_END {
                    return Ok(());
                }
                self.string()?;
                self.skip(inner, depth + 1)?;
            },
            11 => {
                let count = self.i32()?;
                self.take(fixed(4, count)).map(drop)
            }
            12 => {
                let count = self.i32()?;
                self.take(fixed(8, count)).map(drop)
            }
            other => Err(NbtError::UnknownTag {
                offset: self.pos,
                tag: other,
            }),
        }
    }
}

/// Java 改良 UTF-8 → String。先解出 UTF-16 码元再合并代理对；不合法的字节记为替换符，
/// 一个坏名字不该让整份服务器列表读不出来。
fn decode_modified_utf8(bytes: &[u8]) -> String {
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b0 = bytes[i];
        let cont = |k: usize| bytes.get(i + k).copied().filter(|b| b & 0xC0 == 0x80);
        if b0 & 0x80 == 0 {
            units.push(u16::from(b0));
            i += 1;
        } else if b0 & 0xE0 == 0xC0 {
            match cont(1) {
                Some(b1) => {
                    units.push((u16::from(b0 & 0x1F) << 6) | u16::from(b1 & 0x3F));
                    i += 2;
                }
                None => {
                    units.push(0xFFFD);
                    i += 1;
                }
            }
        } else if b0 & 0xF0 == 0xE0 {
            match (cont(1), cont(2)) {
                (Some(b1), Some(b2)) => {
                    units.push(
                        (u16::from(b0 & 0x0F) << 12)
                            | (u16::from(b1 & 0x3F) << 6)
                            | u16::from(b2 & 0x3F),
                    );
                    i += 3;
                }
                _ => {
                    units.push(0xFFFD);
                    i += 1;
                }
            }
        } else {
            units.push(0xFFFD);
            i += 1;
        }
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 测试用的最小 NBT 写入器：只写 servers.dat 用得到的标签。
    pub(crate) fn servers_dat(entries: &[(&str, &str)]) -> Vec<u8> {
        let entries: Vec<_> = entries.iter().map(|&(name, ip)| (name, ip, None)).collect();
        servers_dat_flagged(&entries)
    }

    /// 同 [`servers_dat`]，第三项为 `Some` 时在条目末尾写 `hidden` 标记。
    pub(crate) fn servers_dat_flagged(entries: &[(&str, &str, Option<bool>)]) -> Vec<u8> {
        let mut out = vec![TAG_COMPOUND];
        put_string(&mut out, "");
        out.push(TAG_LIST);
        put_string(&mut out, "servers");
        out.push(TAG_COMPOUND);
        out.extend_from_slice(&(entries.len() as i32).to_be_bytes());
        for (name, ip, hidden) in entries {
            // 前面放一个要跳过的字节标签与图标字符串，验证跳过逻辑。
            out.push(1);
            put_string(&mut out, "acceptTextures");
            out.push(1);
            out.push(TAG_STRING);
            put_string(&mut out, "icon");
            put_string(&mut out, "iVBORw0KGgo=");
            out.push(TAG_STRING);
            put_string(&mut out, "name");
            put_string(&mut out, name);
            out.push(TAG_STRING);
            put_string(&mut out, "ip");
            put_string(&mut out, ip);
            if let Some(hidden) = hidden {
                out.push(TAG_BYTE);
                put_string(&mut out, "hidden");
                out.push(u8::from(*hidden));
            }
            out.push(TAG_END);
        }
        out.push(TAG_END);
        out
    }

    fn put_string(out: &mut Vec<u8>, text: &str) {
        let encoded = encode_modified_utf8(text);
        out.extend_from_slice(&(encoded.len() as u16).to_be_bytes());
        out.extend_from_slice(&encoded);
    }

    fn encode_modified_utf8(text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in text.encode_utf16() {
            match unit {
                0x0001..=0x007F => out.push(unit as u8),
                0x0000 | 0x0080..=0x07FF => {
                    out.push(0xC0 | (unit >> 6) as u8);
                    out.push(0x80 | (unit & 0x3F) as u8);
                }
                _ => {
                    out.push(0xE0 | (unit >> 12) as u8);
                    out.push(0x80 | ((unit >> 6) & 0x3F) as u8);
                    out.push(0x80 | (unit & 0x3F) as u8);
                }
            }
        }
        out
    }

    #[test]
    fn parses_names_and_addresses_in_order() {
        let bytes = servers_dat(&[
            ("Hypixel", "mc.hypixel.net"),
            ("家里的服", "192.168.1.8:25566"),
        ]);
        assert_eq!(
            parse_servers_dat(&bytes).unwrap(),
            vec![
                ListedServer {
                    name: "Hypixel".to_owned(),
                    address: "mc.hypixel.net".to_owned()
                },
                ListedServer {
                    name: "家里的服".to_owned(),
                    address: "192.168.1.8:25566".to_owned()
                },
            ]
        );
    }

    #[test]
    fn decodes_supplementary_characters_from_surrogate_pairs() {
        // U+1F338 在改良 UTF-8 里是两个代理项各占 3 字节，共 6 字节。
        let name = "樱\u{1F338}";
        assert_eq!(encode_modified_utf8(name).len(), 3 + 6);
        let bytes = servers_dat(&[(name, "a.example")]);
        assert_eq!(parse_servers_dat(&bytes).unwrap()[0].name, name);
    }

    #[test]
    fn empty_address_entries_are_skipped_and_empty_list_is_fine() {
        let bytes = servers_dat(&[("空", "  "), ("ok", "b.example")]);
        let parsed = parse_servers_dat(&bytes).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].address, "b.example");
        assert!(parse_servers_dat(&servers_dat(&[])).unwrap().is_empty());
    }

    /// 直连与快速加入留下的隐藏条目不在多人游戏列表里显示，不读出来；标记为假的照常读出。
    #[test]
    fn hidden_entries_are_skipped() {
        let bytes = servers_dat_flagged(&[
            ("Minecraft Server", "direct.example", Some(true)),
            ("朋友", "friend.example", Some(false)),
            ("Hypixel", "mc.hypixel.net", None),
        ]);
        assert_eq!(
            parse_servers_dat(&bytes).unwrap(),
            vec![
                ListedServer {
                    name: "朋友".to_owned(),
                    address: "friend.example".to_owned()
                },
                ListedServer {
                    name: "Hypixel".to_owned(),
                    address: "mc.hypixel.net".to_owned()
                },
            ]
        );
    }

    /// 追加的条目按原字节接在列表末尾：原有条目连同跳过的字段一字不改，元素数跟着变，读回来顺序就是先旧后新。
    #[test]
    fn appended_entries_keep_their_bytes_and_the_count_follows() {
        let target = servers_dat(&[("家里的服", "192.168.1.8")]);
        let source = servers_dat(&[("Hypixel", "mc.hypixel.net"), ("空", " ")]);
        let source = RawServerList::parse(&source).unwrap();
        assert_eq!(
            source
                .servers()
                .iter()
                .map(|s| s.address.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("mc.hypixel.net"), None]
        );

        let merged = RawServerList::parse(&target)
            .unwrap()
            .with_appended(&[source.servers()[0].bytes]);

        assert_eq!(
            merged,
            servers_dat(&[("家里的服", "192.168.1.8"), ("Hypixel", "mc.hypixel.net")])
        );
    }

    /// 根标签里还没有列表、或列表是空的且元素类型记成 TAG_END 时，都写成一个复合标签的列表；新建的文件与游戏写出的结构相同。
    #[test]
    fn a_missing_or_untyped_empty_list_becomes_a_list_of_compounds() {
        let entry = servers_dat(&[("Hypixel", "mc.hypixel.net")]);
        let entry = RawServerList::parse(&entry).unwrap();
        let entry = entry.servers()[0].bytes;
        let expected = servers_dat(&[("Hypixel", "mc.hypixel.net")]);

        assert_eq!(servers_dat_with(&[entry]), expected);
        let no_list = [TAG_COMPOUND, 0, 0, TAG_END];
        assert_eq!(
            RawServerList::parse(&no_list)
                .unwrap()
                .with_appended(&[entry]),
            expected
        );
        let mut untyped = vec![TAG_COMPOUND, 0, 0, TAG_LIST];
        put_string(&mut untyped, "servers");
        untyped.extend_from_slice(&[TAG_END, 0, 0, 0, 0, TAG_END]);
        assert_eq!(
            RawServerList::parse(&untyped)
                .unwrap()
                .with_appended(&[entry]),
            expected
        );
    }

    #[test]
    fn a_servers_list_of_other_tags_cannot_take_entries() {
        let mut bytes = vec![TAG_COMPOUND, 0, 0, TAG_LIST];
        put_string(&mut bytes, "servers");
        bytes.extend_from_slice(&[TAG_STRING, 0, 0, 0, 1]);
        put_string(&mut bytes, "x");
        bytes.push(TAG_END);
        assert!(matches!(
            RawServerList::parse(&bytes),
            Err(NbtError::ServersNotCompounds)
        ));
    }

    #[test]
    fn truncated_or_foreign_data_is_an_error() {
        let bytes = servers_dat(&[("Hypixel", "mc.hypixel.net")]);
        assert!(matches!(
            parse_servers_dat(&bytes[..bytes.len() - 3]),
            Err(NbtError::Truncated(_))
        ));
        assert_eq!(
            parse_servers_dat(&[TAG_LIST, 0, 0]),
            Err(NbtError::RootNotCompound)
        );
        assert!(parse_servers_dat(&[]).is_err());
    }
}
