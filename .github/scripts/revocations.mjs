// 维护者吊销列表的校验、规范化构建、验签、打包与三源公网读回核对脚本。
// 吊销列表正文为 UTF-8 JSON（不超过 1 MiB），签名文件为两层 base64 包装的 minisign 签名（不超过 4 KiB），
// 与自更新安装包共用发布公钥（.github/release-updater.pub），但签名绝不带 --app-version：
// 可信注释里没有 version 字段、且 file 字段恰好出现一次并等于 revocations.json，与自更新清单签名相互隔离。
// 用法见 USAGE；只用 node 自带模块，没有第三方依赖。
import { createHash, createPublicKey, verify } from "node:crypto";
import { appendFileSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const USAGE = [
  "用法：",
  "  revocations.mjs validate [--offline] <列表文件> [公钥文件]",
  "  revocations.mjs build <输入列表文件> <输出列表文件>",
  "  revocations.mjs verify <公钥文件> <列表文件> <签名文件>",
  "  revocations.mjs bundle <列表文件> <签名文件> <输出文件>",
  "  revocations.mjs readback [--only <源名>[,<源名>...]] <公钥文件> <列表文件> <签名文件>",
  "  revocations.mjs cli-version <pnpm-lock.yaml>",
  "  revocations.mjs cn-target",
  "  revocations.mjs endpoints",
].join("\n");

const REPO_ROOT = fileURLToPath(new URL("../../", import.meta.url));

export const REVOCATION_FORMAT = "petalfall-revocations";
export const REVOCATION_FILE_NAME = "revocations.json";
export const REVOCATION_SIG_NAME = "revocations.json.sig";
export const REVOCATION_MAX_BYTES = 1024 * 1024;
export const REVOCATION_SIGNATURE_MAX_BYTES = 4096;
export const RELEASE_PUBKEY_FILE = ".github/release-updater.pub";
export const RELEASE_KEY_NUMBER = "aeeab33bdc36d624";
export const REVOCATION_RELEASE_TAG = "revocations";

// 与客户端 app/src-tauri/src/revocation.rs 里的 REVOCATION_ENDPOINTS 逐字相同，按顺序分发。
export const REVOCATION_ENDPOINTS = Object.freeze([
  "https://petalfall.org/updates/revocations/revocations.json",
  "https://petalfall-dl-cn.oss-cn-hangzhou.aliyuncs.com/revocations/revocations.json",
  "https://github.com/ShinoyukiMiyako/Petalfall/releases/download/revocations/revocations.json",
]);

export const REVOCATION_SOURCES = Object.freeze([
  Object.freeze({ name: "hk", url: REVOCATION_ENDPOINTS[0], sigUrl: `${REVOCATION_ENDPOINTS[0]}.sig`, expectJsonType: true }),
  Object.freeze({ name: "cn", url: REVOCATION_ENDPOINTS[1], sigUrl: `${REVOCATION_ENDPOINTS[1]}.sig`, expectJsonType: false }),
  Object.freeze({ name: "github", url: REVOCATION_ENDPOINTS[2], sigUrl: `${REVOCATION_ENDPOINTS[2]}.sig`, expectJsonType: false }),
]);
export const REVOCATION_SOURCE_NAMES = Object.freeze(REVOCATION_SOURCES.map((source) => source.name));

export const REVOCATION_CN_TARGET = Object.freeze({
  bucket: "petalfall-dl-cn",
  endpoint: "https://s3.oss-cn-hangzhou.aliyuncs.com",
  region: "cn-hangzhou",
  listKey: `revocations/${REVOCATION_FILE_NAME}`,
  sigKey: `revocations/${REVOCATION_SIG_NAME}`,
});

export const VALID_PLATFORMS = Object.freeze(["modrinth", "curseforge"]);
export const VALID_KINDS = Object.freeze(["project", "version", "file", "signer_key", "switch"]);
export const VALID_SWITCH_ACTIONS = Object.freeze(["stop_auto", "stop_apply", "stop_source"]);

export const FETCH_RETRIES = 3;
export const FETCH_TIMEOUT_MS = 30_000;
export const RETRY_DELAY_MS = 3_000;
export const READBACK_ATTEMPTS = 5;
export const READBACK_DELAY_MS = 5_000;

const TRUSTED_PREFIX = "trusted comment: ";
const SHA1_LOWER_HEX = /^[0-9a-f]{40}$/;
const SHA512_LOWER_HEX = /^[0-9a-f]{128}$/;
// 42 字节编码成标准 base64 恰好是 56 个字符、没有填充
const SIGNER_KEY_BASE64 = /^[A-Za-z0-9+/]{56}$/;
const RFC3339_UTC = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d{3}))?Z$/;
const JSON_CONTENT_TYPE = /^application\/json(?:\s*;.*)?$/i;

const NUM = "(?:0|[1-9][0-9]*)";
const IDENT = "[0-9A-Za-z-]+";
const SEMVER = new RegExp(`^(${NUM})\\.(${NUM})\\.(${NUM})(?:-(${IDENT}(?:\\.${IDENT})*))?(?:\\+${IDENT}(?:\\.${IDENT})*)?$`);
const NUMERIC_IDENT = /^[0-9]+$/;

class UsageError extends Error {}

const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const signOf = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

function parseSemver(version) {
  const match = typeof version === "string" ? SEMVER.exec(version) : null;
  if (match === null) throw new Error(`不是合法的 semver 版本号：${JSON.stringify(version)}`);
  const pre = match[4] === undefined ? [] : match[4].split(".");
  if (pre.some((ident) => NUMERIC_IDENT.test(ident) && ident.length > 1 && ident.startsWith("0"))) {
    throw new Error(`semver 预发布段不能带前导零：${JSON.stringify(version)}`);
  }
  return { core: match.slice(1, 4).map(BigInt), pre };
}

function compareIdent(a, b) {
  const numericA = NUMERIC_IDENT.test(a);
  const numericB = NUMERIC_IDENT.test(b);
  if (numericA && numericB) return signOf(BigInt(a), BigInt(b));
  if (numericA !== numericB) return numericA ? -1 : 1;
  return signOf(a, b);
}

/** 按 semver 2.0 优先级比较两个版本号，与客户端版本比较保持一致。 */
export function compareVersions(a, b) {
  const x = parseSemver(a);
  const y = parseSemver(b);
  for (let i = 0; i < 3; i++) {
    if (x.core[i] !== y.core[i]) return signOf(x.core[i], y.core[i]);
  }
  if (x.pre.length === 0 || y.pre.length === 0) return signOf(y.pre.length, x.pre.length);
  for (let i = 0; i < Math.min(x.pre.length, y.pre.length); i++) {
    const order = compareIdent(x.pre[i], y.pre[i]);
    if (order !== 0) return order;
  }
  return signOf(x.pre.length, y.pre.length);
}

function isValidRfc3339Utc(value) {
  if (typeof value !== "string") return false;
  const match = RFC3339_UTC.exec(value);
  if (match === null) return false;
  const parsed = new Date(value);
  if (Number.isNaN(parsed.getTime())) return false;
  const canonical = match[7] === undefined ? `${value.slice(0, -1)}.000Z` : value;
  return parsed.toISOString() === canonical;
}

function requireExactKeys(obj, keys, what) {
  const actual = Object.keys(obj).sort();
  const expected = [...keys].sort();
  if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    throw new Error(`${what}的键应为 ${expected.join("、")}，实际为 ${actual.join("、") || "空"}`);
  }
}

function requireAllowedKeys(obj, required, allowed, what) {
  const keys = Object.keys(obj);
  const missing = required.filter((key) => !Object.hasOwn(obj, key));
  if (missing.length > 0) throw new Error(`${what}缺少字段 ${missing.join("、")}`);
  const extra = keys.filter((key) => !allowed.includes(key));
  if (extra.length > 0) throw new Error(`${what}包含不认识的字段 ${extra.join("、")}`);
}

function requireNonEmptyString(value, what) {
  if (typeof value !== "string" || value.trim() === "" || value !== value.trim()) {
    throw new Error(`${what}应为不含首尾空白的非空字符串：${JSON.stringify(value)}`);
  }
  return value;
}

function requirePlatform(value, what) {
  if (typeof value !== "string" || !VALID_PLATFORMS.includes(value)) {
    throw new Error(`${what}的平台名应为 ${VALID_PLATFORMS.join(" 或 ")}，实际为 ${JSON.stringify(value)}`);
  }
  return value;
}

/**
 * 服主签名公钥，规则与客户端 petalfall-base 的 SignerKey::from_base64 相同：解不开的公钥客户端只记一条警告就跳过，
 * 列表照样生效却封不住任何整合包，所以要在签发之前拦下。Buffer.from 会悄悄忽略 base64 里的杂字符，先按字符集查一遍。
 */
function requireSignerKey(value, what) {
  if (typeof value !== "string" || !SIGNER_KEY_BASE64.test(value)) {
    throw new Error(`${what}应为 minisign 公钥那一行的 56 个标准 base64 字符（从订阅链接里取时先做百分号解码）：${JSON.stringify(value)}`);
  }
  const algorithm = Buffer.from(value, "base64").subarray(0, 2).toString("latin1");
  if (algorithm !== "Ed") {
    throw new Error(`${what}的算法标记应为 Ed，实际为 ${JSON.stringify(algorithm)}`);
  }
  return value;
}

function decodeUtf8Json(bytes, what) {
  if (!(bytes instanceof Uint8Array)) throw new Error(`${what}应为字节序列`);
  if (bytes.byteLength === 0) throw new Error(`${what}不能为空`);
  if (bytes.byteLength > REVOCATION_MAX_BYTES) {
    throw new Error(`${what}有 ${bytes.byteLength} 字节，超过上限 ${REVOCATION_MAX_BYTES} 字节`);
  }
  let text;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch (error) {
    throw new Error(`${what}不是合法的 UTF-8 文本：${error.message}`, { cause: error });
  }
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new Error(`${what}不是合法的 JSON：${error.message}`, { cause: error });
  }
}

/**
 * 按客户端兼容口径解析公网上已经发布的吊销列表顶层字段（忽略不认识的顶层键），
 * 用于读取现有公网最高编号。
 */
export function parsePublishedList(bytes) {
  const doc = decodeUtf8Json(bytes, "公网吊销列表");
  if (!isObject(doc)) throw new Error("公网吊销列表顶层应是 JSON 对象");
  if (doc.format !== REVOCATION_FORMAT) {
    throw new Error(`公网吊销列表的 format 是 ${JSON.stringify(doc.format)}，应为 ${REVOCATION_FORMAT}`);
  }
  if (!Number.isSafeInteger(doc.serial) || doc.serial < 1) {
    throw new Error(`公网吊销列表的 serial 应为正整数，实际为 ${JSON.stringify(doc.serial)}`);
  }
  if (typeof doc.issued_at !== "string" || doc.issued_at.trim() === "") {
    throw new Error("公网吊销列表缺少非空字符串 issued_at");
  }
  if (!Array.isArray(doc.entries)) {
    throw new Error("公网吊销列表的 entries 应为数组");
  }
  return {
    format: doc.format,
    serial: doc.serial,
    issued_at: doc.issued_at,
    entriesCount: doc.entries.length,
    sha256: createHash("sha256").update(bytes).digest("hex"),
  };
}

function validateEntry(entry, index) {
  const label = `第 ${index + 1} 条条目`;
  if (!isObject(entry)) throw new Error(`${label}应是对象`);
  const { kind } = entry;
  if (typeof kind !== "string" || !VALID_KINDS.includes(kind)) {
    throw new Error(`${label}的 kind 应为 ${VALID_KINDS.join("、")} 之一，实际为 ${JSON.stringify(kind)}`);
  }
  switch (kind) {
    case "project": {
      requireExactKeys(entry, ["kind", "action", "platform", "project_id"], label);
      if (entry.action !== "block") throw new Error(`${label}（project）的 action 应为 block，实际为 ${JSON.stringify(entry.action)}`);
      return {
        kind: "project",
        action: "block",
        platform: requirePlatform(entry.platform, label),
        project_id: requireNonEmptyString(entry.project_id, `${label}的 project_id`),
      };
    }
    case "version": {
      requireExactKeys(entry, ["kind", "action", "platform", "project_id", "version_id"], label);
      if (entry.action !== "block") throw new Error(`${label}（version）的 action 应为 block，实际为 ${JSON.stringify(entry.action)}`);
      return {
        kind: "version",
        action: "block",
        platform: requirePlatform(entry.platform, label),
        project_id: requireNonEmptyString(entry.project_id, `${label}的 project_id`),
        version_id: requireNonEmptyString(entry.version_id, `${label}的 version_id`),
      };
    }
    case "file": {
      requireAllowedKeys(entry, ["kind", "action"], ["kind", "action", "sha1", "sha512"], label);
      if (entry.action !== "block") throw new Error(`${label}（file）的 action 应为 block，实际为 ${JSON.stringify(entry.action)}`);
      const normalized = { kind: "file", action: "block" };
      if (entry.sha1 !== undefined) {
        if (typeof entry.sha1 !== "string" || !SHA1_LOWER_HEX.test(entry.sha1)) {
          throw new Error(`${label}的 sha1 应为 40 位小写十六进制：${JSON.stringify(entry.sha1)}`);
        }
        normalized.sha1 = entry.sha1;
      }
      if (entry.sha512 !== undefined) {
        if (typeof entry.sha512 !== "string" || !SHA512_LOWER_HEX.test(entry.sha512)) {
          throw new Error(`${label}的 sha512 应为 128 位小写十六进制：${JSON.stringify(entry.sha512)}`);
        }
        normalized.sha512 = entry.sha512;
      }
      if (normalized.sha1 === undefined && normalized.sha512 === undefined) {
        throw new Error(`${label}（file）必须至少提供 sha1 或 sha512 之一`);
      }
      return normalized;
    }
    case "signer_key": {
      requireExactKeys(entry, ["kind", "action", "public_key"], label);
      if (entry.action !== "block") throw new Error(`${label}（signer_key）的 action 应为 block，实际为 ${JSON.stringify(entry.action)}`);
      return {
        kind: "signer_key",
        action: "block",
        public_key: requireSignerKey(entry.public_key, `${label}的 public_key`),
      };
    }
    case "switch": {
      const { action } = entry;
      if (typeof action !== "string" || !VALID_SWITCH_ACTIONS.includes(action)) {
        throw new Error(`${label}（switch）的 action 应为 ${VALID_SWITCH_ACTIONS.join("、")} 之一，实际为 ${JSON.stringify(action)}`);
      }
      const allowed = action === "stop_source" ? ["kind", "action", "platform", "from", "to"] : ["kind", "action", "from", "to"];
      const required = action === "stop_source" ? ["kind", "action", "platform"] : ["kind", "action"];
      requireAllowedKeys(entry, required, allowed, label);
      const normalized = { kind: "switch", action };
      if (action === "stop_source") {
        normalized.platform = requirePlatform(entry.platform, label);
      }
      if (entry.from !== undefined) {
        parseSemver(entry.from);
        normalized.from = entry.from;
      }
      if (entry.to !== undefined) {
        parseSemver(entry.to);
        normalized.to = entry.to;
      }
      if (normalized.from !== undefined && normalized.to !== undefined && compareVersions(normalized.from, normalized.to) > 0) {
        throw new Error(`${label}（switch）的版本区间下界 ${normalized.from} 大于上界 ${normalized.to}`);
      }
      return normalized;
    }
    default:
      throw new Error(`${label}的 kind 不受支持：${JSON.stringify(kind)}`);
  }
}

/**
 * 严格校验待发布的吊销列表原始字节：杜绝拼错字段、无效哈希、非法时间或倒置区间被签发出去。
 */
export function validateRevocationBytes(bytes) {
  const doc = decodeUtf8Json(bytes, "吊销列表");
  if (!isObject(doc)) throw new Error("吊销列表顶层应是 JSON 对象");
  requireExactKeys(doc, ["format", "serial", "issued_at", "entries"], "吊销列表顶层");
  if (doc.format !== REVOCATION_FORMAT) {
    throw new Error(`吊销列表的 format 是 ${JSON.stringify(doc.format)}，应为 ${REVOCATION_FORMAT}`);
  }
  if (!Number.isSafeInteger(doc.serial) || doc.serial < 1) {
    throw new Error(`吊销列表的 serial 应为正整数，实际为 ${JSON.stringify(doc.serial)}`);
  }
  if (!isValidRfc3339Utc(doc.issued_at)) {
    throw new Error(`吊销列表的 issued_at 应为真实存在的 UTC 时刻（RFC 3339，如 2026-12-20T08:00:00Z）：${JSON.stringify(doc.issued_at)}`);
  }
  if (!Array.isArray(doc.entries)) {
    throw new Error("吊销列表的 entries 应为数组");
  }
  const entries = doc.entries.map((entry, index) => validateEntry(entry, index));
  const canonical = {
    format: REVOCATION_FORMAT,
    serial: doc.serial,
    issued_at: doc.issued_at,
    entries,
  };
  return {
    format: canonical.format,
    serial: canonical.serial,
    issued_at: canonical.issued_at,
    entriesCount: canonical.entries.length,
    canonical,
    sha256: createHash("sha256").update(bytes).digest("hex"),
  };
}

/** 校验并生成规范化后的 UTF-8 LF JSON 字节（末尾带单个换行），确保签发的字节跨平台一致。 */
export function buildCanonicalRevocations(bytes) {
  const info = validateRevocationBytes(bytes);
  const outBytes = Buffer.from(`${JSON.stringify(info.canonical, null, 2)}\n`, "utf8");
  if (outBytes.byteLength > REVOCATION_MAX_BYTES) {
    throw new Error(`构建后的吊销列表有 ${outBytes.byteLength} 字节，超过上限 ${REVOCATION_MAX_BYTES} 字节`);
  }
  return {
    bytes: outBytes,
    serial: info.serial,
    issued_at: info.issued_at,
    entriesCount: info.entriesCount,
    sha256: createHash("sha256").update(outBytes).digest("hex"),
  };
}

// 与客户端和自更新验签脚本共用同一套两层 base64 解包规则
const unwrapOuter = (text) => Buffer.from(text.trim(), "base64").toString("utf8").split(/\r?\n/);

function lineAt(lines, index, what) {
  const line = lines[index];
  if (line === undefined) throw new Error(`${what}缺第 ${index + 1} 行，只有 ${lines.length} 行`);
  return line;
}

export function decodePubkey(pubkeyText) {
  if (typeof pubkeyText !== "string" || pubkeyText.trim() === "") {
    throw new Error("公钥文本应为非空字符串");
  }
  const pubkey = Buffer.from(lineAt(unwrapOuter(pubkeyText), 1, "公钥").trim(), "base64");
  if (pubkey.length !== 42 || pubkey.subarray(0, 2).toString() !== "Ed") {
    throw new Error(`公钥格式不对：${pubkey.length} 字节`);
  }
  return {
    keyNumber: pubkey.subarray(2, 10),
    key: createPublicKey({
      key: { kty: "OKP", crv: "Ed25519", x: pubkey.subarray(10).toString("base64url") },
      format: "jwk",
    }),
  };
}

function trustedFields(trusted, key) {
  const prefix = `${key}:`;
  return trusted
    .split("\t")
    .filter((field) => field.startsWith(prefix))
    .map((field) => field.slice(prefix.length));
}

/**
 * 校验吊销列表的 minisign 签名（支持 Ed 与 ED 两种算法标记）。
 * 核对文件正文字节、全局签名与可信注释：
 * - file 字段必须恰好出现一次且等于 revocations.json；
 * - 严禁出现 version 字段，防止自更新安装包签名与吊销列表签名互相冒充；
 * - 其余未知可信注释键（如 timestamp）按规范忽略。
 */
export function verifyRevocationSignature(pubkeyText, listBytes, signatureText) {
  if (!(listBytes instanceof Uint8Array)) throw new Error("吊销列表正文应为字节序列");
  if (listBytes.byteLength === 0) throw new Error("吊销列表正文不能为空");
  if (listBytes.byteLength > REVOCATION_MAX_BYTES) {
    throw new Error(`吊销列表有 ${listBytes.byteLength} 字节，超过上限 ${REVOCATION_MAX_BYTES} 字节`);
  }
  if (typeof signatureText !== "string" || signatureText.trim() === "") {
    throw new Error("吊销列表签名应为非空字符串");
  }
  const sigBytes = Buffer.byteLength(signatureText, "utf8");
  if (sigBytes > REVOCATION_SIGNATURE_MAX_BYTES) {
    throw new Error(`吊销列表签名有 ${sigBytes} 字节，超过上限 ${REVOCATION_SIGNATURE_MAX_BYTES} 字节`);
  }

  const { key, keyNumber } = decodePubkey(pubkeyText);
  const lines = unwrapOuter(signatureText);
  const rawSig = Buffer.from(lineAt(lines, 1, "签名").trim(), "base64");
  const algorithm = rawSig.subarray(0, 2).toString();
  if (rawSig.length !== 74 || (algorithm !== "ED" && algorithm !== "Ed")) {
    throw new Error(`签名格式不对：${rawSig.length} 字节，算法 ${algorithm}`);
  }
  if (!rawSig.subarray(2, 10).equals(keyNumber)) {
    throw new Error(`签名用的密钥号 ${rawSig.subarray(2, 10).toString("hex")} 和公钥的 ${keyNumber.toString("hex")} 不是一对：私钥配错了`);
  }

  const fileSignature = rawSig.subarray(10);
  const message = algorithm === "ED" ? createHash("blake2b512").update(listBytes).digest() : listBytes;
  if (!verify(null, message, key, fileSignature)) {
    throw new Error("吊销列表正文签名验证失败");
  }

  const trustedLine = lineAt(lines, 2, "签名");
  if (!trustedLine.startsWith(TRUSTED_PREFIX)) {
    throw new Error(`签名第 3 行不是可信注释：${trustedLine}`);
  }
  const trusted = trustedLine.slice(TRUSTED_PREFIX.length);
  const globalSignature = Buffer.from(lineAt(lines, 3, "签名").trim(), "base64");
  if (!verify(null, Buffer.concat([fileSignature, Buffer.from(trusted, "utf8")]), key, globalSignature)) {
    throw new Error("吊销列表可信注释的签名验证失败");
  }

  const versions = trustedFields(trusted, "version");
  if (versions.length !== 0) {
    throw new Error(`吊销列表签名严禁携带 version 字段（签名时不能传 --app-version），实际发现 ${versions.length} 个：${trusted}`);
  }
  const files = trustedFields(trusted, "file");
  if (files.length !== 1) {
    throw new Error(`可信注释里应有恰好一个 file 字段，实际 ${files.length} 个：${trusted}`);
  }
  if (files[0] !== REVOCATION_FILE_NAME) {
    throw new Error(`签名里的 file 是 ${files[0]}，应为 ${REVOCATION_FILE_NAME}`);
  }

  return {
    keyNumber: keyNumber.toString("hex"),
    algorithm,
    file: files[0],
    trusted,
  };
}

/** 构造发往香港机强制命令的 JSON 载荷，确保正文与签名成对原子写入。 */
export function buildHkBundle(listBytes, signatureText) {
  if (!(listBytes instanceof Uint8Array) || listBytes.byteLength === 0 || listBytes.byteLength > REVOCATION_MAX_BYTES) {
    throw new Error("吊销列表字节为空或超过上限");
  }
  if (typeof signatureText !== "string" || signatureText.trim() === "") {
    throw new Error("吊销列表签名不能为空");
  }
  const sigBytes = Buffer.from(signatureText, "utf8");
  if (sigBytes.byteLength > REVOCATION_SIGNATURE_MAX_BYTES) {
    throw new Error("吊销列表签名超过上限");
  }
  return `${JSON.stringify({
    list_base64: Buffer.from(listBytes).toString("base64"),
    signature_base64: sigBytes.toString("base64"),
  })}\n`;
}

/** 从 app/pnpm-lock.yaml 读出锁定的 @tauri-apps/cli 版本号，免去在校验作业里跑包管理器。 */
export function lockedCliVersion(lockText) {
  const lines = lockText.split(/\r?\n/);
  const indexes = lines.flatMap((line, index) => (line === "      '@tauri-apps/cli':" ? [index] : []));
  if (indexes.length !== 1) {
    throw new Error(`锁文件里 @tauri-apps/cli 的依赖声明应有恰好一处，实际 ${indexes.length} 处`);
  }
  const spec = lines[indexes[0] + 1];
  const ver = lines[indexes[0] + 2];
  if (spec === undefined || !spec.startsWith("        specifier: ")) {
    throw new Error("锁文件里 @tauri-apps/cli 的依赖声明后面不是 specifier");
  }
  const match = ver === undefined ? null : /^        version: (\S+)$/.exec(ver);
  if (match === null) {
    throw new Error(`锁文件里 @tauri-apps/cli 的 version 行认不出：${JSON.stringify(ver)}`);
  }
  return match[1];
}

function annotate(kind, message) {
  return `::${kind}::${message.replaceAll("%", "%25").replaceAll("\r", "%0D").replaceAll("\n", "%0A")}`;
}

const describeError = (error) => (error.cause instanceof Error ? `${error.message}：${error.cause.message}` : error.message);

async function readCapped(response, maxBytes) {
  if (response.body === null) return { bytes: Buffer.alloc(0), tooLarge: false };
  const reader = response.body.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return { bytes: Buffer.concat(chunks), tooLarge: false };
    size += value.byteLength;
    if (size > maxBytes) {
      await reader.cancel();
      return { bytes: null, tooLarge: true };
    }
    chunks.push(value);
  }
}

async function fetchCapped(deps, url, maxBytes, { retries = FETCH_RETRIES, delayMs = RETRY_DELAY_MS } = {}) {
  let lastError;
  for (let attempt = 1; attempt <= 1 + retries; attempt++) {
    try {
      const response = await deps.fetch(url, { signal: AbortSignal.timeout(FETCH_TIMEOUT_MS), redirect: "follow" });
      const contentType = response.headers?.get?.("content-type") ?? "";
      if (!response.ok) {
        await response.body?.cancel?.();
        return { status: response.status, ok: false, contentType };
      }
      return { status: response.status, ok: true, contentType, ...(await readCapped(response, maxBytes)) };
    } catch (error) {
      lastError = error;
      if (attempt <= retries) {
        deps.err(annotate("warning", `第 ${attempt} 次取 ${url} 没连上（${describeError(error)}），${delayMs / 1000} 秒后重试`));
        await deps.sleep(delayMs);
      }
    }
  }
  throw new Error(`取 ${url} 重试 ${retries} 次仍连不上：${describeError(lastError)}`, { cause: lastError });
}

async function probeOnlineSource(deps, source, pubkeyText) {
  let listRes;
  let sigRes;
  try {
    listRes = await fetchCapped(deps, source.url, REVOCATION_MAX_BYTES);
  } catch (error) {
    return { name: source.name, url: source.url, kind: "unreachable", reason: error.message };
  }
  if (listRes.status === 404) {
    return { name: source.name, url: source.url, kind: "missing" };
  }
  if (!listRes.ok) {
    return { name: source.name, url: source.url, kind: "unreachable", reason: `HTTP ${listRes.status}` };
  }
  if (listRes.tooLarge) {
    return { name: source.name, url: source.url, kind: "rejected", reason: `正文超过 ${REVOCATION_MAX_BYTES} 字节` };
  }

  try {
    sigRes = await fetchCapped(deps, source.sigUrl, REVOCATION_SIGNATURE_MAX_BYTES);
  } catch (error) {
    return { name: source.name, url: source.sigUrl, kind: "unreachable", reason: error.message };
  }
  if (sigRes.status === 404) {
    return { name: source.name, url: source.sigUrl, kind: "missing" };
  }
  if (!sigRes.ok) {
    return { name: source.name, url: source.sigUrl, kind: "unreachable", reason: `签名返回 HTTP ${sigRes.status}` };
  }
  if (sigRes.tooLarge) {
    return { name: source.name, url: source.sigUrl, kind: "rejected", reason: `签名超过 ${REVOCATION_SIGNATURE_MAX_BYTES} 字节` };
  }

  let sigText;
  try {
    sigText = new TextDecoder("utf-8", { fatal: true }).decode(sigRes.bytes);
    verifyRevocationSignature(pubkeyText, listRes.bytes, sigText);
    const parsed = parsePublishedList(listRes.bytes);
    return { name: source.name, url: source.url, kind: "verified", serial: parsed.serial, issued_at: parsed.issued_at };
  } catch (error) {
    return { name: source.name, url: source.url, kind: "rejected", reason: error.message };
  }
}

/**
 * 读取公网三处分发地址当前已验签通过的吊销列表编号，取三处中可读到的最大编号，
 * 要求本次待发编号严格大于现有最大编号；三处全为 404 时视为首次发布（允许编号 >= 1）。
 */
export async function checkOnlineSerial(localSerial, pubkeyText, deps, sources = REVOCATION_SOURCES) {
  const results = [];
  for (const source of sources) {
    const result = await probeOnlineSource(deps, source, pubkeyText);
    results.push(result);
    switch (result.kind) {
      case "verified":
        deps.out(`公网来源 ${result.name}：已验签，当前编号 ${result.serial}（${result.issued_at}）`);
        break;
      case "missing":
        deps.out(`公网来源 ${result.name}：404，尚未发布`);
        break;
      case "unreachable":
      case "rejected":
        deps.err(annotate("warning", `公网来源 ${result.name} 未读出有效吊销列表（${result.reason}）`));
        break;
    }
  }

  const verified = results.filter((item) => item.kind === "verified");
  if (verified.length > 0) {
    const maxSerial = verified.reduce((max, item) => (item.serial > max ? item.serial : max), 0);
    if (localSerial <= maxSerial) {
      throw new Error(`待发布的编号是 ${localSerial}，不大于公网现有最大编号 ${maxSerial}：吊销列表编号必须严格递增`);
    }
    return { onlineMaxSerial: maxSerial, results };
  }

  const allMissing = results.every((item) => item.kind === "missing");
  if (allMissing) {
    deps.out("公网三处均尚未发布吊销列表，按首次发布放行");
    return { onlineMaxSerial: null, results };
  }

  throw new Error("公网来源均未读出有效的已签名吊销列表，且存在读取或验签失败，不能跳过编号递增检查");
}

function selectSources(onlyNames) {
  if (onlyNames === undefined) return REVOCATION_SOURCES;
  if (!Array.isArray(onlyNames) || onlyNames.length === 0) {
    throw new UsageError("--only 必须指定至少一个源名");
  }
  const seen = new Set();
  for (const name of onlyNames) {
    if (!REVOCATION_SOURCE_NAMES.includes(name)) {
      throw new UsageError(`源名 ${JSON.stringify(name)} 不在 ${REVOCATION_SOURCE_NAMES.join("、")} 之列`);
    }
    if (seen.has(name)) throw new UsageError(`源名 ${name} 重复`);
    seen.add(name);
  }
  return REVOCATION_SOURCES.filter((source) => seen.has(source.name));
}

/**
 * 匿名从公网地址读回吊销列表与签名，要求字节与本地逐字节一致、验签通过，
 * 且香港主源的 Content-Type 为 application/json。
 */
export async function verifyReadback(pubkeyText, listBytes, signatureText, deps, { only, attempts = READBACK_ATTEMPTS, delayMs = READBACK_DELAY_MS } = {}) {
  verifyRevocationSignature(pubkeyText, listBytes, signatureText);
  const expectedList = Buffer.from(listBytes);
  const expectedSig = Buffer.from(signatureText, "utf8");
  const expectedListSha = createHash("sha256").update(expectedList).digest("hex");
  const expectedSigSha = createHash("sha256").update(expectedSig).digest("hex");
  const sources = selectSources(only);

  const summary = [];
  for (const source of sources) {
    let lastReason = "";
    let passed = false;
    for (let attempt = 1; attempt <= attempts; attempt++) {
      try {
        const listRes = await fetchCapped(deps, source.url, REVOCATION_MAX_BYTES, { retries: 0 });
        if (!listRes.ok) {
          lastReason = `列表返回 HTTP ${listRes.status}`;
        } else if (listRes.tooLarge) {
          lastReason = `列表超过 ${REVOCATION_MAX_BYTES} 字节`;
        } else if (source.expectJsonType && !JSON_CONTENT_TYPE.test(listRes.contentType)) {
          lastReason = `列表 Content-Type 为 ${JSON.stringify(listRes.contentType)}，应为 application/json`;
        } else if (!listRes.bytes.equals(expectedList)) {
          const gotSha = createHash("sha256").update(listRes.bytes).digest("hex");
          lastReason = `列表 sha256 是 ${gotSha}，本地是 ${expectedListSha}`;
        } else {
          const sigRes = await fetchCapped(deps, source.sigUrl, REVOCATION_SIGNATURE_MAX_BYTES, { retries: 0 });
          if (!sigRes.ok) {
            lastReason = `签名返回 HTTP ${sigRes.status}`;
          } else if (sigRes.tooLarge) {
            lastReason = `签名超过 ${REVOCATION_SIGNATURE_MAX_BYTES} 字节`;
          } else if (!sigRes.bytes.equals(expectedSig)) {
            const gotSha = createHash("sha256").update(sigRes.bytes).digest("hex");
            lastReason = `签名 sha256 是 ${gotSha}，本地是 ${expectedSigSha}`;
          } else {
            verifyRevocationSignature(pubkeyText, listRes.bytes, new TextDecoder("utf-8", { fatal: true }).decode(sigRes.bytes));
            deps.out(`读回一致（${source.name}）：列表 ${expectedList.byteLength} 字节（sha256 ${expectedListSha}），签名 ${expectedSig.byteLength} 字节（sha256 ${expectedSigSha}）`);
            summary.push({ name: source.name, listSha256: expectedListSha, sigSha256: expectedSigSha });
            passed = true;
            break;
          }
        }
      } catch (error) {
        lastReason = describeError(error);
      }
      deps.out(`第 ${attempt} 次读回 ${source.name} 未通过：${lastReason}`);
      if (attempt < attempts) await deps.sleep(delayMs);
    }
    if (!passed) {
      throw new Error(`${source.name}（${source.url}）读回 ${attempts} 次仍与本地不一致：${lastReason}`);
    }
  }
  return summary;
}

function writeOutputs(deps, entries) {
  const path = deps.env.GITHUB_OUTPUT;
  if (typeof path !== "string" || path === "") return;
  appendFileSync(path, entries.map(([key, value]) => `${key}=${value}\n`).join(""));
}

function expectNonEmpty(args, count, names) {
  if (args.length !== count) {
    throw new UsageError(`参数应为 ${count} 个（${names.map((name) => `<${name}>`).join(" ")}），实际 ${args.length} 个`);
  }
  const empty = names.map((name, index) => (args[index] === "" ? `<${name}>` : null)).filter((item) => item !== null);
  if (empty.length > 0) throw new UsageError(`${empty.join("、")} 不能为空`);
}

async function dispatch([command, ...args], deps) {
  switch (command) {
    case "validate": {
      let offline = false;
      const rest = [...args];
      if (rest[0] === "--offline") {
        offline = true;
        rest.shift();
      }
      if (rest.length < 1 || rest.length > 2 || rest.some((arg) => arg === "")) {
        throw new UsageError("validate 需要 1 到 2 个非空参数：<列表文件> [公钥文件]");
      }
      const [listPath, pubkeyPath] = rest;
      const listBytes = readFileSync(listPath);
      const info = validateRevocationBytes(listBytes);
      let onlineMaxSerial = null;
      if (!offline) {
        const pubkeyText = pubkeyPath === undefined ? deps.pubkey() : readFileSync(pubkeyPath, "utf8");
        const online = await checkOnlineSerial(info.serial, pubkeyText, deps);
        onlineMaxSerial = online.onlineMaxSerial;
      }
      writeOutputs(deps, [
        ["serial", String(info.serial)],
        ["issued-at", info.issued_at],
        ["entries-count", String(info.entriesCount)],
        ["sha256", info.sha256],
        ["online-max-serial", onlineMaxSerial === null ? "none" : String(onlineMaxSerial)],
      ]);
      deps.out(
        `吊销列表校验通过：编号 ${info.serial}，签发时刻 ${info.issued_at}，条目 ${info.entriesCount} 条，sha256 ${info.sha256}${
          offline ? "（离线模式）" : `（公网最高编号 ${onlineMaxSerial === null ? "无" : onlineMaxSerial}）`
        }`,
      );
      return 0;
    }
    case "build": {
      expectNonEmpty(args, 2, ["输入列表文件", "输出列表文件"]);
      const [inPath, outPath] = args;
      const built = buildCanonicalRevocations(readFileSync(inPath));
      writeFileSync(outPath, built.bytes);
      writeOutputs(deps, [
        ["serial", String(built.serial)],
        ["issued-at", built.issued_at],
        ["entries-count", String(built.entriesCount)],
        ["list-sha256", built.sha256],
      ]);
      deps.out(`已生成规范化吊销列表：编号 ${built.serial}，${built.bytes.byteLength} 字节，sha256 ${built.sha256}`);
      return 0;
    }
    case "verify": {
      expectNonEmpty(args, 3, ["公钥文件", "列表文件", "签名文件"]);
      const [pubkeyPath, listPath, sigPath] = args;
      const listBytes = readFileSync(listPath);
      const info = validateRevocationBytes(listBytes);
      const result = verifyRevocationSignature(readFileSync(pubkeyPath, "utf8"), listBytes, readFileSync(sigPath, "utf8"));
      deps.out(`签名有效：密钥号 ${result.keyNumber}，编号 ${info.serial}，${result.trusted}`);
      return 0;
    }
    case "bundle": {
      expectNonEmpty(args, 3, ["列表文件", "签名文件", "输出文件"]);
      const [listPath, sigPath, outPath] = args;
      const listBytes = readFileSync(listPath);
      const sigText = readFileSync(sigPath, "utf8");
      validateRevocationBytes(listBytes);
      const bundle = buildHkBundle(listBytes, sigText);
      writeFileSync(outPath, bundle, "utf8");
      deps.out(`已打包香港推送载荷：${Buffer.byteLength(bundle, "utf8")} 字节`);
      return 0;
    }
    case "readback": {
      let only;
      const rest = [...args];
      if (rest[0] === "--only") {
        if (rest.length < 2 || rest[1] === "") throw new UsageError("--only 后面必须跟源名列表");
        only = rest[1].split(",");
        rest.splice(0, 2);
      }
      expectNonEmpty(rest, 3, ["公钥文件", "列表文件", "签名文件"]);
      const [pubkeyPath, listPath, sigPath] = rest;
      await verifyReadback(readFileSync(pubkeyPath, "utf8"), readFileSync(listPath), readFileSync(sigPath, "utf8"), deps, { only });
      return 0;
    }
    case "cli-version": {
      expectNonEmpty(args, 1, ["pnpm-lock.yaml"]);
      deps.out(lockedCliVersion(readFileSync(args[0], "utf8")));
      return 0;
    }
    case "cn-target": {
      if (args.length !== 0) throw new UsageError("cn-target 不接受参数");
      deps.out(
        [
          REVOCATION_CN_TARGET.bucket,
          REVOCATION_CN_TARGET.endpoint,
          REVOCATION_CN_TARGET.region,
          REVOCATION_CN_TARGET.listKey,
          REVOCATION_CN_TARGET.sigKey,
        ].join("\t"),
      );
      return 0;
    }
    case "endpoints": {
      if (args.length !== 0) throw new UsageError("endpoints 不接受参数");
      for (const source of REVOCATION_SOURCES) {
        deps.out(`${source.name}\t${source.url}\t${source.sigUrl}`);
      }
      return 0;
    }
    default:
      throw new UsageError(`不认识的子命令：${JSON.stringify(command)}`);
  }
}

export async function main(argv, deps) {
  try {
    return await dispatch(argv, deps);
  } catch (error) {
    deps.err(annotate("error", error.message));
    if (error instanceof UsageError) {
      deps.err(USAGE);
      return 2;
    }
    return 1;
  }
}

export function defaultDeps() {
  return {
    fetch: (url, init) => fetch(url, init),
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    pubkey: () => readFileSync(join(REPO_ROOT, RELEASE_PUBKEY_FILE), "utf8"),
    env: process.env,
    out: (line) => process.stdout.write(`${line}\n`),
    err: (line) => process.stderr.write(`${line}\n`),
  };
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  process.exitCode = await main(process.argv.slice(2), defaultDeps());
}
