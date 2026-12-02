// 生成 package.rs 测试用的示例插件包与 minisign 签名。只用 Node 自带的模块：zip 按「只存储」手写，
// 签名照 minisign 的预哈希格式（Ed25519 签 BLAKE2b-512 摘要，全局签名盖住签名与可信注释）。
//
// 两把测试钥的私钥种子分别是 0..32 与 32..64，密钥号 0102030405060708 与 1112131415161718，
// 与 petalfall-base 的 sign 测试同一对钥；输出的公钥必须与那边的常量逐字相同。
//
// 用法：node crates/petalfall-plugin/tests/fixtures/make-fixtures.mjs
// 包的字节要固定（签名盖住全部字节），所以时间戳写死、条目顺序写死，重跑得到的文件逐字节不变。

import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url));

const ED25519_PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");

function keyFromSeed(seed, keyId) {
  const privateKey = createPrivateKey({ key: Buffer.concat([ED25519_PKCS8_PREFIX, seed]), format: "der", type: "pkcs8" });
  const raw = createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32);
  const publicLine = Buffer.concat([Buffer.from("Ed"), keyId, raw]).toString("base64");
  return { privateKey, keyId, publicLine };
}

function minisig(key, bytes, trustedComment) {
  const digest = createHash("blake2b512").update(bytes).digest();
  const signature = sign(null, digest, key.privateKey);
  const global = sign(null, Buffer.concat([signature, Buffer.from(trustedComment)]), key.privateKey);
  const line = Buffer.concat([Buffer.from("ED"), key.keyId, signature]).toString("base64");
  return `untrusted comment: signature from minisign secret key\n${line}\ntrusted comment: ${trustedComment}\n${global.toString("base64")}\n`;
}

function pngChunk(type, data) {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([Buffer.from(type, "ascii"), data])), 0);
  return Buffer.concat([head, data, crc]);
}

// 16x16 的 RGBA 图，带一个 tEXt 块：重编码后只剩像素，字节必然不同。
function iconPng() {
  const side = 16;
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(side, 0);
  ihdr.writeUInt32BE(side, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  const rows = [];
  for (let y = 0; y < side; y++) {
    const row = Buffer.alloc(1 + side * 4);
    for (let x = 0; x < side; x++) {
      row.set([0xcf, 0x30 + x * 8, 0x80, 0xff], 1 + x * 4);
    }
    rows.push(row);
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", ihdr),
    pngChunk("tEXt", Buffer.from("Comment\0fixture icon", "latin1")),
    pngChunk("IDAT", deflateSync(Buffer.concat(rows), { level: 9 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

// 2026-01-01 00:00 的 DOS 时间与日期。
const DOS_TIME = 0;
const DOS_DATE = ((2026 - 1980) << 9) | (1 << 5) | 1;

function zip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const { name, data } of entries) {
    const isDir = name.endsWith("/");
    const body = data ?? Buffer.alloc(0);
    const nameBytes = Buffer.from(name, "utf8");
    const crc = crc32(body);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt16LE(0, 8);
    local.writeUInt16LE(DOS_TIME, 10);
    local.writeUInt16LE(DOS_DATE, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(body.length, 22);
    local.writeUInt16LE(nameBytes.length, 26);
    local.writeUInt16LE(0, 28);
    locals.push(local, nameBytes, body);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    // 高字节 3 表示 Unix：外部属性的高 16 位是文件模式，读的一方据此认目录、普通文件与符号链接。
    central.writeUInt16LE(0x0314, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(0, 10);
    central.writeUInt16LE(DOS_TIME, 12);
    central.writeUInt16LE(DOS_DATE, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(body.length, 24);
    central.writeUInt16LE(nameBytes.length, 28);
    const mode = isDir ? 0o40755 : 0o100644;
    central.writeUInt32LE(((mode << 16) | (isDir ? 0x10 : 0)) >>> 0, 38);
    central.writeUInt32LE(offset, 42);
    centrals.push(central, nameBytes);

    offset += local.length + nameBytes.length + body.length;
  }
  const directory = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, directory, end]);
}

const manifest = {
  manifest_version: 1,
  id: "org.example.notice-board",
  name: "服务器公告板",
  description: "在实例页显示服务器公告。",
  version: "1.4.0",
  api: 1,
  main: "main.js",
  icon: "assets/icon.png",
  authors: [{ name: "Example 服务器组", url: "https://example.org" }],
  license: "MIT",
  repository: "https://example.org/notice-board",
  contributes: {
    commands: [{ id: "refresh", title: "刷新服务器公告", keywords: ["公告"] }],
    instance_panels: [{ id: "board", title: "服务器公告", estimated_rows: 3 }],
  },
  permissions: [
    { kind: "network", hosts: ["api.example.org"], reason: "读取服务器公告" },
    { kind: "notify", reason: "公告更新时发出通知" },
  ],
};

const mainJs = `export function activate(ctx) {
  ctx.panels.on("board", {
    render: async (view) => view.text("暂无公告"),
  });
  ctx.commands.on("refresh", async () => {
    await petalfall.notify("info", "公告已刷新");
  });
}
`;

const pkg = zip([
  { name: "petalfall-plugin.json", data: Buffer.from(JSON.stringify(manifest, null, 2) + "\n") },
  { name: "main.js", data: Buffer.from(mainJs) },
  { name: "assets/" },
  { name: "assets/icon.png", data: iconPng() },
  { name: "LICENSE", data: Buffer.from("MIT License\n\nCopyright (c) 2026 Example\n") },
  { name: "README.md", data: Buffer.from("# 服务器公告板\n\n在实例页显示服务器公告。\n") },
]);

const keyA = keyFromSeed(Buffer.from(Array.from({ length: 32 }, (_, i) => i)), Buffer.from("0102030405060708", "hex"));
const keyB = keyFromSeed(Buffer.from(Array.from({ length: 32 }, (_, i) => 32 + i)), Buffer.from("1112131415161718", "hex"));

const comment = "id:org.example.notice-board version:1.4.0 api:1";
const out = (name, data) => writeFileSync(join(here, name), data);
out("notice-board-1.4.0.pfplugin", pkg);
out("notice-board-1.4.0.pfplugin.minisig", minisig(keyA, pkg, comment));
out("notice-board-1.4.0.key-b.minisig", minisig(keyB, pkg, comment));
out("notice-board-1.4.0.wrong-version.minisig", minisig(keyA, pkg, "id:org.example.notice-board version:1.4.1 api:1"));

console.log(`publisher A: ${keyA.publicLine}`);
console.log(`publisher B: ${keyB.publicLine}`);
console.log(`package sha256: ${createHash("sha256").update(pkg).digest("hex")}`);
