// 从 MC 百科（mcmod.cn）的模组与整合包条目页整理中文名对照表，启动器内嵌的
// crates/petalfall-modplatform/data/mcmod-names.tsv 由它生成。维护者在本机手动跑，CI 不跑；启动器运行时只读生成的表。
//
// 用法：
//   node .github/scripts/mod-names.mjs crawl --kind m|p [--from <条目号>] [--to <条目号>] --out <raw.jsonl>
//   node .github/scripts/mod-names.mjs build --raw <raw.jsonl>... --out <mcmod-names.tsv> [--report <文件>]
//   node .github/scripts/mod-names.mjs check --tsv <mcmod-names.tsv>
//
// raw 只存标题区的原文与指向两个平台的外链，清洗、取 slug、去重都在 build 里做：规则改了重新 build 即可，不用再抓 3 万多页。
import { closeSync, existsSync, openSync, readFileSync, realpathSync, truncateSync, writeFileSync, writeSync } from "node:fs";
import { constants as osConstants, setPriority } from "node:os";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

export const SCRIPT_VERSION = "1.0.0";
export const USER_AGENT = `PetalfallModNames/${SCRIPT_VERSION} (+https://petalfall.org)`;
// robots.txt 按产品记号找自己的组，记号不带版本号
const ROBOTS_TOKEN = "PetalfallModNames";
export const SITE = "https://www.mcmod.cn";

export const MIN_REQUEST_INTERVAL_MS = 1000;
const REQUEST_TIMEOUT_MS = 30_000;
export const MAX_ATTEMPTS = 5;
// 10、30、90、270 秒：站点短时抖动等得过去，真出了问题也不会在 7 分钟之后还在敲门
const RETRY_BASE_DELAY_MS = 10_000;
export const PROGRESS_INTERVAL_MS = 60_000;
// 全量要跑 9 小时左右，按每分钟一行约 540 行；封顶是因为曾有后台命令的输出失控写满磁盘
export const MAX_CONSOLE_LINES = 1000;
const MAX_CONSOLE_LINE_CHARS = 300;
// 条目号有删除留下的空洞，但不会连着上千个；不给 --to 时以此判断到头
export const END_AFTER_MISSES = 1000;
const MAX_FIELD_CHARS = 128;
const U32_MAX = 4_294_967_295;

export const COLUMNS = ["kind", "mcmod_id", "cf", "mr", "zh", "en", "abbr"];
const CF_SLUG = /^[a-z0-9][a-z0-9_-]{0,127}$/;
const MR_SLUG = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
const DECIMAL_ID = /^[1-9][0-9]*$/;
const CONTROL = /[\u0000-\u001F\u007F-\u009F]/;

// 启动器查模组与数据包时用模组表、查整合包时用整合包表；条目页挂着种类对不上的工程（作者的整合包、配套资源包）时不能收进来
const KINDS = {
  m: { label: "模组", path: "class", cfSections: ["mc-mods", "data-packs"], mrTypes: ["mod", "plugin", "datapack", "project"] },
  p: { label: "整合包", path: "modpack", cfSections: ["modpacks"], mrTypes: ["modpack", "project"] },
};
const KIND_ORDER = ["m", "p"];

const HAN_RANGES = [
  [0x3400, 0x4dbf],
  [0x4e00, 0x9fff],
  [0xf900, 0xfaff],
  [0x20000, 0x2a6df],
  [0x2a700, 0x2ebef],
  [0x2f800, 0x2fa1f],
  [0x30000, 0x3134f],
  [0x31350, 0x323af],
];

export function isHan(codePoint) {
  return HAN_RANGES.some(([low, high]) => codePoint >= low && codePoint <= high);
}

export function hasHan(text) {
  for (const char of text) if (isHan(char.codePointAt(0))) return true;
  return false;
}

const codePointLength = (text) => [...text].length;

export function entryPath(kind, id) {
  return `/${KINDS[kind].path}/${id}.html`;
}

// ---------- 条目页解析 ----------

const SITE_TITLE = /<title>[^<]*MC百科/;
const PLATFORM_URL = /curseforge\.com|modrinth\.com/i;
const UTF8_STRICT = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

// 返回第一个 class 列表里含 className 的 <tag> 开标签之后的位置，找不到为 -1
function findTag(html, tag, className, from = 0) {
  const pattern = new RegExp(`<${tag}\\b[^>]*>`, "gi");
  pattern.lastIndex = from;
  for (let match = pattern.exec(html); match !== null; match = pattern.exec(html)) {
    const classes = /\sclass\s*=\s*"([^"]*)"/i.exec(match[0]);
    if (classes !== null && classes[1].split(/\s+/).includes(className)) return match.index + match[0].length;
  }
  return -1;
}

// 标题区里套着别的 div（状态徽章），只能按同名标签的层数找配对的闭标签；没闭合时为 null
function elementInner(html, tag, start) {
  const pattern = new RegExp(`<(/?)${tag}\\b[^>]*>`, "gi");
  pattern.lastIndex = start;
  let depth = 1;
  for (let match = pattern.exec(html); match !== null; match = pattern.exec(html)) {
    depth += match[1] === "/" ? -1 : 1;
    if (depth === 0) return html.slice(start, match.index);
  }
  return null;
}

const stripTags = (fragment) => fragment.replace(/<[^>]*>/g, "");

function firstElementText(html, tag) {
  const match = new RegExp(`<${tag}\\b[^>]*>([\\s\\S]*?)</${tag}>`, "i").exec(html);
  return match === null ? "" : stripTags(match[1]);
}

/**
 * 外链 `/target/<...>` 里的那一段解成地址；不是合法的 base64 或解出来不是 UTF-8 时为 null。
 * 带查询串的地址写成 base64(地址)@base64(查询串)。
 */
export function decodeTarget(target) {
  const parts = [];
  for (const part of target.split("@")) {
    if (!/^[A-Za-z0-9+/]+={0,2}$/.test(part) || part.replace(/=+$/, "").length % 4 === 1) return null;
    try {
      parts.push(UTF8_STRICT.decode(Buffer.from(part, "base64")));
    } catch (error) {
      if (error.code === "ERR_ENCODING_INVALID_ENCODED_DATA") return null;
      throw error;
    }
  }
  return parts.join("?");
}

/**
 * 条目页 HTML 的解析结果。status：ok（标题区与外链）、empty（MC 百科的页面但没有条目内容）、
 * unrecognized（认不出，可能是挑战页或站点改版）。文字只去标签，不解实体也不清洗，留给 build。
 */
export function parseEntryPage(html) {
  const titleStart = findTag(html, "div", "class-title");
  if (titleStart === -1) return { status: SITE_TITLE.test(html) ? "empty" : "unrecognized" };
  const title = elementInner(html, "div", titleStart);
  if (title === null) return { status: "unrecognized" };
  const zh = firstElementText(title, "h3");
  const en = firstElementText(title, "h4");
  let abbr = "";
  const abbrStart = findTag(title, "span", "short-name");
  if (abbrStart !== -1) {
    const inner = elementInner(title, "span", abbrStart);
    if (inner === null) return { status: "unrecognized" };
    abbr = stripTags(inner);
  }
  if (zh.trim() === "" && en.trim() === "") return { status: "empty" };

  // 只看「相关链接」列表：正文与许可说明里也有站外链接，指向的常是依赖或别的工程
  const links = [];
  const undecodable = [];
  const frameStart = findTag(html, "ul", "common-link-icon-frame");
  if (frameStart !== -1) {
    const frame = elementInner(html, "ul", frameStart);
    if (frame === null) return { status: "unrecognized" };
    for (const match of frame.matchAll(/\shref\s*=\s*"[^"]*\/target\/([^"?#]*)[^"]*"/gi)) {
      const url = decodeTarget(match[1]);
      if (url === null) undecodable.push(match[1]);
      else if (PLATFORM_URL.test(url)) links.push(url);
    }
  }
  const page = { status: "ok", zh, en, abbr, links };
  if (undecodable.length > 0) page.undecodable = undecodable;
  return page;
}

// ---------- slug ----------

/**
 * 从平台地址取 slug。不是两个平台的地址时为 null；是平台地址但取不出合格的 slug 时带 error。
 * Modrinth 地址里的也可能是项目 id，同样收进 mr 列。
 */
export function extractSlug(raw, kind) {
  let url;
  try {
    url = new URL(raw);
  } catch {
    return PLATFORM_URL.test(raw) ? { platform: /modrinth\.com/i.test(raw) ? "mr" : "cf", error: "地址解析不了" } : null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  const host = url.hostname.toLowerCase();
  const parts = url.pathname.split("/").filter((part) => part !== "");
  const spec = KINDS[kind];
  if (host === "curseforge.com" || host.endsWith(".curseforge.com")) {
    let slug;
    if (parts[0] === "minecraft" && parts.length >= 3) {
      if (!spec.cfSections.includes(parts[1])) return { platform: "cf", error: `分区 ${parts[1]} 与${spec.label}对不上` };
      slug = parts[2];
    } else if (parts[0] === "projects" && parts.length >= 2) {
      // 旧站 minecraft.curseforge.com/projects/<slug>；纯数字的是项目号，不是 slug
      if (/^[0-9]+$/.test(parts[1])) return { platform: "cf", error: "是项目号，不是 slug" };
      slug = parts[1];
    } else {
      return { platform: "cf", error: "认不出的 CurseForge 地址" };
    }
    return CF_SLUG.test(slug) ? { platform: "cf", slug } : { platform: "cf", error: "slug 不合格式" };
  }
  if (host === "modrinth.com" || host.endsWith(".modrinth.com")) {
    if (parts.length < 2) return { platform: "mr", error: "认不出的 Modrinth 地址" };
    if (!spec.mrTypes.includes(parts[0])) return { platform: "mr", error: `类型 ${parts[0]} 与${spec.label}对不上` };
    return MR_SLUG.test(parts[1]) ? { platform: "mr", slug: parts[1] } : { platform: "mr", error: "slug 不合格式" };
  }
  return null;
}

// ---------- 清洗 ----------

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };

// 一趟替换，`&amp;lt;` 解成 `&lt;` 而不是 `<`。站点对引号输出 &quot; 与 &#039;，一并解开
function decodeEntities(text) {
  return text.replace(/&(#[xX][0-9a-fA-F]+|#[0-9]+|amp|lt|gt|quot|apos|nbsp);/g, (whole, name) => {
    if (name[0] !== "#") return ENTITIES[name];
    const codePoint = name[1] === "x" || name[1] === "X" ? Number.parseInt(name.slice(2), 16) : Number.parseInt(name.slice(1), 10);
    return codePoint <= 0x10ffff && !(codePoint >= 0xd800 && codePoint <= 0xdfff) ? String.fromCodePoint(codePoint) : whole;
  });
}

const ZERO_WIDTH = /[­᠎​-‏⁠-⁤﻿]/g;
// 变体选择符、组合键帽、肤色修饰与旗帜的标签字符单独留下来会是看不见的残渣，跟着 emoji 一起去掉
const EMOJI = /[\p{Extended_Pictographic}\p{Emoji_Modifier}\p{Regional_Indicator}\u{FE0E}\u{FE0F}\u{20E3}\u{E0020}-\u{E007F}]/gu;
const CONTROL_ALL = /[\u0000-\u001F\u007F-\u009F]/g;

/** 名字的清洗：解实体、去零宽字符与 emoji、全角括号改半角并在前面补空格、空白合一并去首尾。控制字符按空白处理。 */
export function cleanText(text) {
  return decodeEntities(text)
    .replace(ZERO_WIDTH, "")
    .replace(EMOJI, "")
    .replace(CONTROL_ALL, " ")
    .replace(/（/g, "(")
    .replace(/）/g, ")")
    .replace(/(\S)\(/g, "$1 (")
    .replace(/\s+/g, " ")
    .trim();
}

// ---------- raw ----------

const STATUSES = new Set(["ok", "missing", "empty", "redirect"]);

function checkRawRecord(value, where) {
  const fail = (what) => {
    throw new Error(`${where}：${what}`);
  };
  if (value === null || typeof value !== "object" || Array.isArray(value)) fail("不是对象");
  if (typeof value.kind !== "string" || !Object.hasOwn(KINDS, value.kind)) fail("kind 应为 m 或 p");
  if (!Number.isInteger(value.id) || value.id < 1 || value.id > U32_MAX) fail("id 应为 u32 范围内的正整数");
  if (!STATUSES.has(value.status)) fail(`status ${JSON.stringify(value.status)} 认不出`);
  if (value.status !== "ok") return value;
  for (const key of ["zh", "en", "abbr"]) if (typeof value[key] !== "string") fail(`${key} 应为字符串`);
  const isStrings = (list) => Array.isArray(list) && list.every((item) => typeof item === "string");
  if (!isStrings(value.links)) fail("links 应为字符串数组");
  if (value.undecodable !== undefined && !isStrings(value.undecodable)) fail("undecodable 应为字符串数组");
  return { ...value, undecodable: value.undecodable === undefined ? [] : value.undecodable };
}

/** raw 文件（每行一个 JSON）解析成记录；任何一行不合格就抛错，带文件与行号。 */
export function parseRaw(text, label) {
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines.map((line, index) => {
    const where = `${label} 第 ${index + 1} 行`;
    let value;
    try {
      value = JSON.parse(line);
    } catch (error) {
      throw new Error(`${where} 不是合法的 JSON`, { cause: error });
    }
    return checkRawRecord(value, where);
  });
}

function decodeFile(bytes, path) {
  try {
    return UTF8_STRICT.decode(bytes);
  } catch (error) {
    if (error.code === "ERR_ENCODING_INVALID_ENCODED_DATA") throw new Error(`${path} 不是合法的 UTF-8`, { cause: error });
    throw error;
  }
}

// 进程在写一行的中途被结束时，文件末尾留下半行：截掉它，这个条目重新抓
function loadRawForResume(path, log) {
  if (!existsSync(path)) return [];
  const bytes = readFileSync(path);
  const lastNewline = bytes.lastIndexOf(0x0a);
  if (lastNewline !== bytes.length - 1) {
    truncateSync(path, lastNewline + 1);
    log(`${path} 末尾有不完整的一行（${bytes.length - lastNewline - 1} 字节），已截掉`);
  }
  return parseRaw(decodeFile(bytes.subarray(0, lastNewline + 1), path), path);
}

// ---------- robots.txt ----------

/** 按 RFC 9309 取出适用于本脚本的规则：有点名本脚本的组就只用它们，否则用 `*` 组。 */
export function parseRobots(text) {
  const groups = [];
  let current = null;
  let inAgentLines = false;
  for (const rawLine of text.split(/\r\n|\r|\n/)) {
    const match = /^([A-Za-z-]+)\s*:\s*(.*)$/.exec(rawLine.replace(/#.*/, "").trim());
    if (match === null) continue;
    const key = match[1].toLowerCase();
    const value = match[2].trim();
    if (key === "user-agent") {
      if (!inAgentLines) {
        current = { agents: [], rules: [] };
        groups.push(current);
      }
      current.agents.push(value.toLowerCase());
      inAgentLines = true;
      continue;
    }
    inAgentLines = false;
    if ((key === "allow" || key === "disallow") && current !== null && value !== "") {
      current.rules.push({ allow: key === "allow", length: value.length, pattern: robotsPattern(value) });
    }
  }
  const own = groups.filter((group) => group.agents.includes(ROBOTS_TOKEN.toLowerCase()));
  const chosen = own.length > 0 ? own : groups.filter((group) => group.agents.includes("*"));
  return chosen.flatMap((group) => group.rules);
}

function robotsPattern(value) {
  const anchored = value.endsWith("$");
  const body = anchored ? value.slice(0, -1) : value;
  const source = body
    .split("*")
    .map((piece) => piece.replace(/[.+?^${}()|[\]\\]/g, "\\$&"))
    .join(".*");
  return new RegExp(`^${source}${anchored ? "$" : ""}`);
}

/** 最长匹配的规则说了算，一样长时 Allow 优先；没有规则匹配就是允许。 */
export function robotsAllows(rules, path) {
  let best = null;
  for (const rule of rules) {
    if (!rule.pattern.test(path)) continue;
    if (best === null || rule.length > best.length || (rule.length === best.length && rule.allow && !best.allow)) best = rule;
  }
  return best === null || best.allow;
}

// ---------- crawl ----------

/** 控制台输出的总行数封顶，每行截短；到顶时打一行说明，之后不再输出。 */
export function createLineBudget(write, limit = MAX_CONSOLE_LINES) {
  let used = 0;
  return (line) => {
    if (used >= limit) return;
    used += 1;
    if (used === limit) {
      write(`控制台输出已到 ${limit} 行上限，之后不再打印；结果照常写入文件\n`);
      return;
    }
    const chars = [...line];
    write(`${chars.length > MAX_CONSOLE_LINE_CHARS ? `${chars.slice(0, MAX_CONSOLE_LINE_CHARS).join("")}…` : line}\n`);
  };
}

const defaultSleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// 维护者跑全量时往往开着游戏：抓取只占网络，没必要和前台抢处理器
function lowerOwnPriority() {
  setPriority(osConstants.priority.PRIORITY_LOW);
}

function isNetworkFailure(error) {
  // undici 的连接错误是 TypeError（fetch failed），AbortSignal.timeout 到点是 TimeoutError
  return error instanceof TypeError || (error instanceof Error && (error.name === "TimeoutError" || error.name === "AbortError"));
}

function describeError(error) {
  const parts = [];
  for (let current = error; current !== undefined && current !== null; current = current.cause) {
    parts.push(current instanceof Error ? current.message : String(current));
  }
  return parts.join("：");
}

/**
 * 抓 kind 一类条目，每个条目往 out 追加一行 JSON。deps 可换掉 fetch、计时与输出，测试用。
 * 抓不下去时抛错（以非零退出），已写的行都留在 raw 里，续跑从断点接上。
 */
export async function runCrawl({ kind, from, to, out }, deps = {}) {
  const io = {
    fetch: globalThis.fetch,
    sleep: defaultSleep,
    now: Date.now,
    log: createLineBudget((text) => process.stdout.write(text)),
    setPriority: lowerOwnPriority,
    ...deps,
  };
  io.setPriority();
  const label = KINDS[kind].label;
  const seen = new Set(loadRawForResume(out, io.log).filter((record) => record.kind === kind).map((record) => record.id));
  let maxSeen = 0;
  for (const id of seen) if (id > maxSeen) maxSeen = id;
  const start = from === undefined ? maxSeen + 1 : from;

  let lastStart = -Infinity;
  const request = async (url) => {
    const wait = lastStart + MIN_REQUEST_INTERVAL_MS - io.now();
    if (wait > 0) await io.sleep(wait);
    lastStart = io.now();
    return io.fetch(url, {
      headers: { "User-Agent": USER_AGENT, Accept: "text/html,text/plain" },
      // 条目合并后的跳转若照着跟，会把另一个条目的内容记到这个条目号上
      redirect: "manual",
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
  };

  const rules = await readRobots(request);
  if (!robotsAllows(rules, entryPath(kind, start))) throw new Error(`robots.txt 不允许读 ${entryPath(kind, start)}，没有开始抓取`);
  io.log(`开始抓${label}：从条目 ${start} 起${to === undefined ? `，连续 ${END_AFTER_MISSES} 个条目不存在时停` : `到 ${to}`}，每秒最多 1 个请求，写入 ${out}`);

  const startedAt = io.now();
  let lastProgressAt = startedAt;
  const stats = { written: 0, ok: 0, skipped: 0 };
  let misses = 0;
  let lastId = start - 1;
  const fd = openSync(out, "a");
  try {
    for (let id = start; to === undefined || id <= to; id += 1) {
      if (seen.has(id)) continue;
      const path = entryPath(kind, id);
      if (!robotsAllows(rules, path)) throw new Error(`robots.txt 不允许读 ${path}，已停下`);
      const record = await fetchEntry(request, io, kind, id);
      writeSync(fd, `${JSON.stringify(record)}\n`);
      stats.written += 1;
      lastId = id;
      if (record.status === "ok") {
        stats.ok += 1;
        misses = 0;
      } else {
        stats.skipped += 1;
        misses += 1;
      }
      if (io.now() - lastProgressAt >= PROGRESS_INTERVAL_MS) {
        lastProgressAt = io.now();
        io.log(progressLine(label, id, to, stats, lastProgressAt - startedAt));
      }
      if (to === undefined && misses >= END_AFTER_MISSES) {
        io.log(`连续 ${END_AFTER_MISSES} 个条目不存在，到头了`);
        break;
      }
    }
  } finally {
    closeSync(fd);
  }
  io.log(`${progressLine(label, lastId, to, stats, io.now() - startedAt)}；抓取结束`);
  return stats;
}

function progressLine(label, id, to, stats, elapsedMs) {
  const remaining = to === undefined ? "" : `，到 ${to} 还剩 ${Math.max(0, to - id)} 个`;
  return `${label}条目 ${id}：本次写入 ${stats.written} 行（收录 ${stats.ok}，跳过 ${stats.skipped}）${remaining}，用时 ${Math.round(elapsedMs / 60_000)} 分钟`;
}

async function readRobots(request) {
  const url = `${SITE}/robots.txt`;
  let response;
  let text = "";
  try {
    response = await request(url);
    if (response.status === 200) text = await response.text();
    else if (response.body !== null) await response.body.cancel();
  } catch (error) {
    if (isNetworkFailure(error)) throw new Error(`读不到 ${url}，没法确认能否抓取`, { cause: error });
    throw error;
  }
  if (response.status === 200) return parseRobots(text);
  // RFC 9309：4xx 表示站点没有限制；5xx 与跳转说明站点状态不明，按全部不许处理
  if (response.status >= 400 && response.status < 500) return [];
  throw new Error(`${url} 返回 HTTP ${response.status}，没法确认能否抓取`);
}

async function fetchEntry(request, io, kind, id) {
  const url = SITE + entryPath(kind, id);
  let failure = "";
  for (let attempt = 1; attempt <= MAX_ATTEMPTS; attempt += 1) {
    const outcome = await tryFetchEntry(request, url, kind, id);
    if (outcome.record !== undefined) return outcome.record;
    failure = outcome.failure;
    if (attempt < MAX_ATTEMPTS) {
      const delay = RETRY_BASE_DELAY_MS * 3 ** (attempt - 1);
      io.log(`${url} 第 ${attempt} 次失败（${failure}），${delay / 1000} 秒后重试`);
      await io.sleep(delay);
    }
  }
  throw new Error(`${url} 连续 ${MAX_ATTEMPTS} 次失败，已停下：${failure}`);
}

async function tryFetchEntry(request, url, kind, id) {
  let response;
  let html = "";
  try {
    response = await request(url);
    if (response.status === 200) html = await response.text();
    else if (response.body !== null) await response.body.cancel();
  } catch (error) {
    if (isNetworkFailure(error)) return { failure: describeError(error) };
    throw error;
  }
  const status = response.status;
  if (status === 404 || status === 410) return { record: { kind, id, status: "missing", http: status } };
  if (status >= 300 && status < 400) return { record: { kind, id, status: "redirect", http: status, location: response.headers.get("location") } };
  if (status === 429 || status >= 500) return { failure: `HTTP ${status}` };
  if (status !== 200) throw new Error(`${url} 返回 HTTP ${status}，已停下`);
  const page = parseEntryPage(html);
  if (page.status === "unrecognized") return { failure: "页面认不出：既不是条目页，也不是 MC 百科的页面" };
  if (page.status === "empty") return { record: { kind, id, status: "empty" } };
  return { record: { kind, id, ...page } };
}

// ---------- build ----------

const stripBrackets = (text) => text.replace(/^\[(.*)\]$/, "$1").trim();

/**
 * raw 记录生成对照表。同一条目出现多次时以后读到的为准。返回 TSV 文本、各种类条数与报告。
 * 平台 slug 在同一种类里只归条目号最小的那个条目，后面的条目那一列留空。
 */
export function buildTable(records, { generatedAt }) {
  const latest = new Map();
  for (const record of records) latest.set(`${record.kind}:${record.id}`, record);
  const entries = [...latest.values()]
    .filter((record) => record.status === "ok")
    .sort((a, b) => KIND_ORDER.indexOf(a.kind) - KIND_ORDER.indexOf(b.kind) || a.id - b.id);

  const report = { droppedLinks: [], duplicates: [], noHan: [], noLinks: [], badFields: [], undecodable: [] };
  const claims = Object.fromEntries(KIND_ORDER.map((kind) => [kind, { cf: new Map(), mr: new Map() }]));
  const rows = [];
  for (const record of entries) {
    const { kind, id } = record;
    for (const target of record.undecodable) report.undecodable.push({ kind, id, target });
    const zh = cleanText(record.zh).replaceAll("/", "／");
    if (!hasHan(zh)) {
      report.noHan.push({ kind, id, zh });
      continue;
    }
    const picked = { cf: "", mr: "" };
    for (const url of record.links) {
      const found = extractSlug(url, kind);
      if (found === null) continue;
      if (found.error !== undefined) report.droppedLinks.push({ kind, id, platform: found.platform, url, reason: found.error });
      else if (picked[found.platform] === "") picked[found.platform] = found.slug;
    }
    for (const platform of ["cf", "mr"]) {
      const owner = claims[kind][platform].get(picked[platform]);
      if (owner === undefined) continue;
      report.duplicates.push({ kind, id, platform, slug: picked[platform], keptId: owner });
      picked[platform] = "";
    }
    if (picked.cf === "" && picked.mr === "") {
      report.noLinks.push({ kind, id, zh });
      continue;
    }
    const fields = [kind, String(id), picked.cf, picked.mr, zh, cleanText(record.en), stripBrackets(cleanText(record.abbr))];
    const problems = checkRow(fields);
    if (problems.length > 0) {
      report.badFields.push({ kind, id, reason: problems.join("；") });
      continue;
    }
    for (const platform of ["cf", "mr"]) if (picked[platform] !== "") claims[kind][platform].set(picked[platform], id);
    rows.push(fields);
  }

  const counts = { m: rows.filter((row) => row[0] === "m").length, p: rows.filter((row) => row[0] === "p").length };
  const header = [
    "# 中文名对照表，由 .github/scripts/mod-names.mjs 生成，不要手改。",
    `# 来源：MC 百科（${SITE}），模组条目 ${SITE}/class/<条目号>.html，整合包条目 ${SITE}/modpack/<条目号>.html`,
    "# 许可说明见数据目录的说明文件。",
    `# 生成时间：${generatedAt}`,
    `# 条数：模组 ${counts.m}，整合包 ${counts.p}`,
    `# 脚本版本：${SCRIPT_VERSION}`,
    `# 列：${COLUMNS.join("\t")}`,
  ];
  const text = `${[...header, ...rows.map((row) => row.join("\t"))].join("\n")}\n`;
  return { text, counts, report };
}

/** 报告的文本：开头是各类的条数，后面逐类列出条目。 */
export function formatReport({ counts, report }, generatedAt) {
  const sections = [
    ["丢弃的链接", report.droppedLinks, (item) => [item.platform, item.url, item.reason]],
    ["重复的 slug（保留条目号小的）", report.duplicates, (item) => [item.platform, item.slug, `已归条目 ${item.keptId}`]],
    ["不收：主名不含汉字", report.noHan, (item) => [item.zh]],
    ["不收：没有可用的平台链接", report.noLinks, (item) => [item.zh]],
    ["不收：字段不合格", report.badFields, (item) => [item.reason]],
    ["解不开的外链", report.undecodable, (item) => [item.target]],
  ];
  const lines = [`# 中文名对照表生成报告，生成时间 ${generatedAt}`, `收录：模组 ${counts.m}，整合包 ${counts.p}`];
  for (const [title, items] of sections) lines.push(`${title}：${items.length}`);
  for (const [title, items, columns] of sections) {
    if (items.length === 0) continue;
    lines.push("", `## ${title}`);
    for (const item of items) lines.push([item.kind, item.id, ...columns(item)].join("\t"));
  }
  return `${lines.join("\n")}\n`;
}

// ---------- 校验 ----------

/** 一行数据（已按制表符切开）不合格的原因，合格时为空数组。不含跨行的去重与排序。 */
export function checkRow(fields) {
  if (fields.length !== COLUMNS.length) return [`应有 ${COLUMNS.length} 列，实际 ${fields.length} 列`];
  const problems = [];
  const [kind, id, cf, mr, zh, en, abbr] = fields;
  if (!Object.hasOwn(KINDS, kind)) problems.push(`kind 应为 m 或 p，实际 ${JSON.stringify(kind)}`);
  if (!DECIMAL_ID.test(id) || Number(id) > U32_MAX) problems.push(`mcmod_id 应为无前导零、u32 范围内的正整数，实际 ${JSON.stringify(id)}`);
  if (cf !== "" && !CF_SLUG.test(cf)) problems.push(`cf 不合格式：${JSON.stringify(cf)}`);
  if (mr !== "" && !MR_SLUG.test(mr)) problems.push(`mr 不合格式：${JSON.stringify(mr)}`);
  if (cf === "" && mr === "") problems.push("cf 与 mr 不能都空");
  const aliases = zh.split("/");
  aliases.forEach((alias, index) => {
    if (alias === "") problems.push(`zh 的第 ${index + 1} 个名字是空的`);
    else if (codePointLength(alias) > MAX_FIELD_CHARS) problems.push(`zh 的第 ${index + 1} 个名字超过 ${MAX_FIELD_CHARS} 个字符`);
  });
  if (!hasHan(aliases[0])) problems.push("zh 的主名不含汉字");
  if (codePointLength(en) > MAX_FIELD_CHARS) problems.push(`en 超过 ${MAX_FIELD_CHARS} 个字符`);
  if (codePointLength(abbr) > MAX_FIELD_CHARS) problems.push(`abbr 超过 ${MAX_FIELD_CHARS} 个字符`);
  COLUMNS.forEach((name, index) => {
    if (CONTROL.test(fields[index])) problems.push(`${name} 含控制字符`);
  });
  return problems;
}

/** 按 TSV 格式逐行校验文件内容（字节），返回 [{ line, reason }]，行号从 1 起，合格时为空数组。 */
export function validateTsv(bytes) {
  const errors = [];
  const seen = Object.fromEntries(KIND_ORDER.map((kind) => [kind, { mcmod_id: new Map(), cf: new Map(), mr: new Map() }]));
  let previous = null;
  let start = 0;
  for (let lineNo = 1; start < bytes.length; lineNo += 1) {
    const newline = bytes.indexOf(0x0a, start);
    const end = newline === -1 ? bytes.length : newline;
    const raw = bytes.subarray(start, end);
    start = end + 1;
    const fail = (reason) => errors.push({ line: lineNo, reason });
    let line;
    try {
      line = UTF8_STRICT.decode(raw);
    } catch (error) {
      if (error.code !== "ERR_ENCODING_INVALID_ENCODED_DATA") throw error;
      fail("不是合法的 UTF-8");
      continue;
    }
    if (line.startsWith("﻿")) {
      fail("行首有 BOM");
      continue;
    }
    if (line.includes("\r")) {
      fail("含 CR，换行只能用 LF");
      continue;
    }
    if (line.startsWith("#")) continue;
    const fields = line.split("\t");
    const problems = checkRow(fields);
    if (problems.length === 0) {
      const [kind, id, cf, mr] = fields;
      for (const [column, value] of [["mcmod_id", id], ["cf", cf], ["mr", mr]]) {
        if (value === "") continue;
        const first = seen[kind][column].get(value);
        if (first === undefined) seen[kind][column].set(value, lineNo);
        else problems.push(`${column} ${value} 与第 ${first} 行重复`);
      }
      const rank = KIND_ORDER.indexOf(kind);
      const number = Number(id);
      if (previous !== null && (rank < previous.rank || (rank === previous.rank && number <= previous.id))) {
        problems.push(`没有按 kind（m 在前）再按条目号升序排列，上一条数据在第 ${previous.line} 行`);
      }
      previous = { rank, id: number, line: lineNo };
    }
    if (problems.length > 0) fail(problems.join("；"));
  }
  return errors;
}

const MAX_REPORTED_ERRORS = 50;

function reportInvalid(errors, path, warn) {
  for (const { line, reason } of errors.slice(0, MAX_REPORTED_ERRORS)) warn(`${path} 第 ${line} 行：${reason}`);
  if (errors.length > MAX_REPORTED_ERRORS) warn(`另有 ${errors.length - MAX_REPORTED_ERRORS} 行不合格`);
}

const isoSeconds = (date) => date.toISOString().replace(/\.[0-9]+Z$/, "Z");

/** build 命令：返回退出码，写出的表校验不过时为 1。 */
export function runBuild({ raw, out, report }, deps = {}) {
  const io = { now: () => new Date(), log: (line) => process.stdout.write(`${line}\n`), warn: (line) => process.stderr.write(`${line}\n`), ...deps };
  const records = raw.flatMap((path) => parseRaw(decodeFile(readFileSync(path), path), path));
  const generatedAt = isoSeconds(io.now());
  const table = buildTable(records, { generatedAt });
  writeFileSync(out, table.text);
  if (report !== undefined) writeFileSync(report, formatReport(table, generatedAt));
  const r = table.report;
  io.log(`已写入 ${out}：模组 ${table.counts.m} 条，整合包 ${table.counts.p} 条`);
  io.log(
    `丢弃的链接 ${r.droppedLinks.length}，重复的 slug ${r.duplicates.length}，主名不含汉字 ${r.noHan.length}，` +
      `没有可用的平台链接 ${r.noLinks.length}，字段不合格 ${r.badFields.length}，解不开的外链 ${r.undecodable.length}`,
  );
  if (report !== undefined) io.log(`报告已写入 ${report}`);
  const errors = validateTsv(readFileSync(out));
  if (errors.length === 0) return 0;
  reportInvalid(errors, out, io.warn);
  return 1;
}

/** check 命令：按 TSV 格式校验一个现成的表，返回退出码。 */
export function runCheck({ tsv }, deps = {}) {
  const io = { log: (line) => process.stdout.write(`${line}\n`), warn: (line) => process.stderr.write(`${line}\n`), ...deps };
  const errors = validateTsv(readFileSync(tsv));
  if (errors.length > 0) {
    reportInvalid(errors, tsv, io.warn);
    return 1;
  }
  io.log(`${tsv} 合格`);
  return 0;
}

// ---------- 命令行 ----------

const USAGE = [
  "用法：",
  "  mod-names.mjs crawl --kind m|p [--from <条目号>] [--to <条目号>] --out <raw.jsonl>",
  "  mod-names.mjs build --raw <raw.jsonl>... --out <mcmod-names.tsv> [--report <文件>]",
  "  mod-names.mjs check --tsv <mcmod-names.tsv>",
].join("\n");

function entryId(value, name) {
  if (!DECIMAL_ID.test(value) || Number(value) > U32_MAX) throw new Error(`${name} 应为 u32 范围内的正整数，实际 ${JSON.stringify(value)}\n${USAGE}`);
  return Number(value);
}

function required(values, name) {
  if (values[name] === undefined || values[name] === "") throw new Error(`缺少 --${name}\n${USAGE}`);
  return values[name];
}

/** 命令行入口，返回退出码；参数不对或抓取中途停下时抛错。 */
export async function main(argv, deps = {}) {
  const [command, ...args] = argv;
  if (command === "crawl") {
    const { values } = parseArgs({
      args,
      options: { kind: { type: "string" }, from: { type: "string" }, to: { type: "string" }, out: { type: "string" } },
    });
    const kind = required(values, "kind");
    if (!Object.hasOwn(KINDS, kind)) throw new Error(`--kind 应为 m 或 p\n${USAGE}`);
    const from = values.from === undefined ? undefined : entryId(values.from, "--from");
    const to = values.to === undefined ? undefined : entryId(values.to, "--to");
    if (from !== undefined && to !== undefined && from > to) throw new Error(`--from ${from} 大于 --to ${to}`);
    await runCrawl({ kind, from, to, out: required(values, "out") }, deps);
    return 0;
  }
  if (command === "build") {
    // --raw 后面可以跟多个文件，第二个起 parseArgs 当成位置参数
    const { values, positionals } = parseArgs({
      args,
      allowPositionals: true,
      options: { raw: { type: "string", multiple: true }, out: { type: "string" }, report: { type: "string" } },
    });
    const raw = [...(values.raw === undefined ? [] : values.raw), ...positionals];
    if (raw.length === 0) throw new Error(`缺少 --raw\n${USAGE}`);
    return runBuild({ raw, out: required(values, "out"), report: values.report }, deps);
  }
  if (command === "check") {
    const { values } = parseArgs({ args, options: { tsv: { type: "string" } } });
    return runCheck({ tsv: required(values, "tsv") }, deps);
  }
  throw new Error(USAGE);
}

// 按 node 定位入口的同一套解析（realpath 后转 URL）比较：判不出是入口时脚本什么都不做却退出 0
if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (error) => {
      process.stderr.write(`${describeError(error)}\n`);
      process.exitCode = 1;
    },
  );
}
