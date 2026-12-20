// 构建前从私有 OSS 存储桶（petalfall-private）按内容寻址拉取模组中文名对照表，核对 SHA-256 与 TSV 格式后写入
// crates/petalfall-modplatform/data/mcmod-names.tsv。
//
// 公开仓库只存 64 位十六进制摘要文件 crates/petalfall-modplatform/data/mcmod-names.sha256；
// 数据文件存放在私有桶的 mcmod-names/<sha256>.tsv（桶开启阻止公共访问与前缀禁止覆盖写）。
// CI 构建作业通过只读 RAM 子用户凭据 PETALFALL_MOD_NAMES_KEY（格式 <AccessKeyId>:<AccessKeySecret>，
// 策略仅授予 oss:GetObject 于 acs:oss:*:*:petalfall-private/mcmod-names/*）用 OSS V4 签名拉取。
//
// 用法：
//   PETALFALL_MOD_NAMES_KEY=<id>:<secret> node .github/scripts/fetch-mod-names.mjs [--sha256 <路径>] [--out <路径>]

import { createHash, createHmac } from "node:crypto";
import { mkdirSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

import { validateTsv } from "./mod-names.mjs";

export const ENV_KEY = "PETALFALL_MOD_NAMES_KEY";
export const DEFAULT_BUCKET = "petalfall-private";
export const DEFAULT_REGION = "cn-hongkong";
export const OBJECT_PREFIX = "mcmod-names";
export const DEFAULT_SHA256_PATH = "crates/petalfall-modplatform/data/mcmod-names.sha256";
export const DEFAULT_OUT_PATH = "crates/petalfall-modplatform/data/mcmod-names.tsv";

const ALGORITHM = "OSS4-HMAC-SHA256";
const PRODUCT = "oss";
const REQUEST_TYPE = "aliyun_v4_request";
const UNSIGNED_PAYLOAD = "UNSIGNED-PAYLOAD";
const REQUEST_TIMEOUT_MS = 60_000;
const RETRY_BASE_DELAY_MS = 2_000;

/** 解析 <AccessKeyId>:<AccessKeySecret>；报错消息绝不包含原始值或密钥。 */
export function parseCredentials(raw, envName = ENV_KEY) {
  if (typeof raw !== "string" || raw === "") {
    throw new Error(`环境变量 ${envName} 未配置或为空`);
  }
  const colon = raw.indexOf(":");
  if (colon <= 0 || colon === raw.length - 1 || raw.indexOf(":", colon + 1) !== -1 || /\s/.test(raw)) {
    throw new Error(`环境变量 ${envName} 格式不合法，应为 <AccessKeyId>:<AccessKeySecret> 且不含空白`);
  }
  return {
    accessKeyId: raw.slice(0, colon),
    accessKeySecret: raw.slice(colon + 1),
  };
}

/** 读取并校验 64 位小写十六进制 SHA-256 摘要。 */
export function parseExpectedSha256(text, label = DEFAULT_SHA256_PATH) {
  const trimmed = text.trim();
  if (!/^[0-9a-f]{64}$/.test(trimmed)) {
    throw new Error(`${label} 不是 64 位小写十六进制 SHA-256 摘要：${JSON.stringify(trimmed)}`);
  }
  return trimmed;
}

/** RFC 3986 百分号编码：只保留 A-Z a-z 0-9 - _ . ~，keepSlash 为 true 时保留 /。 */
export function uriEncode(text, keepSlash = false) {
  const encoded = encodeURIComponent(text).replace(/[!'()*]/g, (ch) => `%${ch.charCodeAt(0).toString(16).toUpperCase()}`);
  return keepSlash ? encoded.replaceAll("%2F", "/") : encoded;
}

function hmacSha256(key, data) {
  return createHmac("sha256", key).update(data, "utf8").digest();
}

function sha256Hex(data) {
  return createHash("sha256").update(data).digest("hex");
}

function formatOssTimestamp(date) {
  if (!(date instanceof Date) || Number.isNaN(date.getTime())) {
    throw new TypeError("now 必须是有效的 Date");
  }
  return date.toISOString().replace(/[-:]/g, "").replace(/\.\d{3}Z$/, "Z");
}

/**
 * 生成阿里云 OSS V4（OSS4-HMAC-SHA256）虚拟主机风格 GET 请求的 URL、请求头与签名中间值。
 * 规则对齐官方 V4 签名文档与 Python SDK v2：CanonicalURI 固定带 /<bucket>/<key>，负载为 UNSIGNED-PAYLOAD。
 */
export function ossV4SignGet({ bucket = DEFAULT_BUCKET, key, region = DEFAULT_REGION, accessKeyId, accessKeySecret, now, endpoint }) {
  if (typeof bucket !== "string" || bucket === "" || bucket.includes("/")) {
    throw new Error("bucket 必须是非空且不含 / 的桶名");
  }
  if (typeof key !== "string" || key === "" || key.startsWith("/")) {
    throw new Error("key 必须是非空且不以 / 开头的对象键");
  }
  if (typeof region !== "string" || region === "" || region.includes("/") || region.startsWith("oss-")) {
    throw new Error("region 必须是地域 ID（例如 cn-hongkong），不能带 oss- 前缀");
  }
  if (typeof accessKeyId !== "string" || accessKeyId === "" || typeof accessKeySecret !== "string" || accessKeySecret === "") {
    throw new Error("AccessKeyId 或 AccessKeySecret 为空");
  }
  const hostSuffix = endpoint ?? `oss-${region}.aliyuncs.com`;
  if (hostSuffix.includes("/") || hostSuffix.includes("?")) {
    throw new Error("endpoint 只能写主机名");
  }

  const timestamp = formatOssTimestamp(now);
  const signDate = timestamp.slice(0, 8);
  const canonicalUri = uriEncode(`/${bucket}/${key}`, true);
  const canonicalHeaders = `x-oss-content-sha256:${UNSIGNED_PAYLOAD}\nx-oss-date:${timestamp}\n`;
  const canonicalRequest = ["GET", canonicalUri, "", canonicalHeaders, "", UNSIGNED_PAYLOAD].join("\n");

  const scope = `${signDate}/${region}/${PRODUCT}/${REQUEST_TYPE}`;
  const stringToSign = [ALGORITHM, timestamp, scope, sha256Hex(Buffer.from(canonicalRequest, "utf8"))].join("\n");

  let signingKey = Buffer.from(`aliyun_v4${accessKeySecret}`, "utf8");
  for (const part of [signDate, region, PRODUCT, REQUEST_TYPE]) {
    signingKey = hmacSha256(signingKey, part);
  }
  const signature = createHmac("sha256", signingKey).update(stringToSign, "utf8").digest("hex");
  const authorization = `${ALGORITHM} Credential=${accessKeyId}/${scope},Signature=${signature}`;

  const url = `https://${bucket}.${hostSuffix}/${uriEncode(key, true)}`;
  const headers = {
    "x-oss-content-sha256": UNSIGNED_PAYLOAD,
    "x-oss-date": timestamp,
    Authorization: authorization,
  };

  return { url, headers, canonicalRequest, stringToSign, signature };
}

function countDataRows(bytes) {
  let rows = 0;
  let start = 0;
  while (start < bytes.length) {
    const nl = bytes.indexOf(0x0a, start);
    const end = nl === -1 ? bytes.length : nl;
    // 跳过空行与 # 注释行
    if (end > start && bytes[start] !== 0x23) rows += 1;
    start = end + 1;
  }
  return rows;
}

/** 核对下载到的字节：先核对 SHA-256，再逐行校验 TSV 格式与非空数据行。 */
export function verifyTableBytes(bytes, expectedSha256) {
  const actualSha256 = sha256Hex(bytes);
  if (actualSha256 !== expectedSha256) {
    throw new Error(`中文名对照表 SHA-256 不符：期望 ${expectedSha256}，实际 ${actualSha256}`);
  }
  const errors = validateTsv(bytes);
  if (errors.length > 0) {
    const first = errors[0];
    throw new Error(`中文名对照表格式校验未通过（第 ${first.line} 行：${first.reason}，共 ${errors.length} 处）`);
  }
  const rows = countDataRows(bytes);
  if (rows === 0) {
    throw new Error("中文名对照表没有任何数据行");
  }
  return { sha256: actualSha256, rows };
}

function isTransientError(error) {
  return error instanceof TypeError || (error instanceof Error && (error.name === "TimeoutError" || error.name === "AbortError"));
}

function extractOssErrorSummary(xmlText) {
  const code = /<Code>([^<]{1,64})<\/Code>/.exec(xmlText)?.[1];
  const message = /<Message>([^<]{1,200})<\/Message>/.exec(xmlText)?.[1];
  if (code !== undefined && message !== undefined) return `${code}: ${message}`;
  if (code !== undefined) return code;
  return "";
}

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * 按 sha256Path 里钉住的摘要从私有 OSS 拉取对照表，校验通过后原子写入 outPath。
 */
export async function fetchModNames(
  {
    sha256Path = DEFAULT_SHA256_PATH,
    outPath = DEFAULT_OUT_PATH,
    credentialsRaw = process.env[ENV_KEY],
    bucket = DEFAULT_BUCKET,
    region = DEFAULT_REGION,
    endpoint,
    maxAttempts = 4,
  } = {},
  deps = {},
) {
  const io = {
    fetch: globalThis.fetch,
    now: () => new Date(),
    sleep: defaultSleep,
    log: (line) => process.stdout.write(`${line}\n`),
    ...deps,
  };

  const expectedSha256 = parseExpectedSha256(readFileSync(sha256Path, "utf8"), sha256Path);
  const { accessKeyId, accessKeySecret } = parseCredentials(credentialsRaw);
  const key = `${OBJECT_PREFIX}/${expectedSha256}.tsv`;

  let lastFailure = "";
  let bytes = null;
  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    const signed = ossV4SignGet({
      bucket,
      key,
      region,
      accessKeyId,
      accessKeySecret,
      now: io.now(),
      endpoint,
    });

    let response;
    try {
      response = await io.fetch(signed.url, {
        method: "GET",
        headers: signed.headers,
        // 签名绑定原主机与资源，不跟随重定向，避免把 Authorization 带向别处
        redirect: "manual",
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
    } catch (error) {
      if (!isTransientError(error)) throw error;
      lastFailure = error instanceof Error ? error.message : String(error);
      if (attempt < maxAttempts) {
        const delay = RETRY_BASE_DELAY_MS * 3 ** (attempt - 1);
        io.log(`拉取中文名对照表第 ${attempt} 次连接失败（${lastFailure}），${delay / 1000} 秒后重试`);
        await io.sleep(delay);
        continue;
      }
      throw new Error(`拉取中文名对照表连续 ${maxAttempts} 次失败：${lastFailure}`);
    }

    if (response.status === 200) {
      bytes = Buffer.from(await response.arrayBuffer());
      break;
    }

    let detail = "";
    try {
      detail = extractOssErrorSummary(await response.text());
    } catch {
      detail = "";
    }
    const statusText = detail === "" ? `HTTP ${response.status}` : `HTTP ${response.status}（${detail}）`;

    if (response.status === 429 || response.status >= 500) {
      lastFailure = statusText;
      if (attempt < maxAttempts) {
        const delay = RETRY_BASE_DELAY_MS * 3 ** (attempt - 1);
        io.log(`拉取中文名对照表第 ${attempt} 次返回 ${statusText}，${delay / 1000} 秒后重试`);
        await io.sleep(delay);
        continue;
      }
      throw new Error(`拉取中文名对照表连续 ${maxAttempts} 次失败：${lastFailure}`);
    }

    throw new Error(`拉取 ${bucket}/${key} 失败：${statusText}`);
  }

  const verified = verifyTableBytes(bytes, expectedSha256);
  mkdirSync(dirname(outPath), { recursive: true });
  const tempPath = `${outPath}.tmp-${process.pid}`;
  try {
    writeFileSync(tempPath, bytes);
    renameSync(tempPath, outPath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw error;
  }
  io.log(`已拉取中文名对照表 -> ${outPath}（${verified.rows} 条，SHA-256 ${verified.sha256}）`);
  return verified;
}

export async function main(argv = [], deps = {}) {
  const { values } = parseArgs({
    args: argv,
    options: {
      sha256: { type: "string" },
      out: { type: "string" },
    },
  });
  await fetchModNames(
    {
      sha256Path: values.sha256 ?? DEFAULT_SHA256_PATH,
      outPath: values.out ?? DEFAULT_OUT_PATH,
    },
    deps,
  );
  return 0;
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (error) => {
      process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
      process.exitCode = 1;
    },
  );
}
