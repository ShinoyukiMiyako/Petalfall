// 第三方文字过滤：整合包作者写的工程名、版本号、版本名、文件名、路径、Mod 标题与成员名，显示之前一律经过这里。
// 防的是借名称行骗：贴出微软登录地址或登录代码、冒充微软或本产品、教人运行系统命令。规则按顺序执行：
// 规整 → 登录地址整段隐藏 → 有上下文的登录代码整段隐藏 → 冒充性字样逐字隐去 → 提到系统命令只加标记 → 按码点限长。
// 规整先于判定：全角字母与句点按半角认（遮字用的全角「＊」除外），零宽与双向控制符先去掉，拆开关键字的写法逃不过判定，显示的也是规整后的文字。

import { THIRD_PARTY_COPY } from "../copy/third-party";
import { APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW } from "../lib/app-info";

/** notes 是服主写的更新说明：唯一保留换行的一种，规则与其余字段相同，判定按整段做。 */
export type ThirdPartyField = "project_name" | "version" | "version_name" | "file_name" | "path" | "mod_title" | "member" | "description" | "notes";

/** 各种字段显示的上限，按码点计。更新说明的上限与清单格式允许的长度相同，正常不会截。 */
export const THIRD_PARTY_LIMITS: Readonly<Record<ThirdPartyField, number>> = {
  project_name: 64,
  version: 48,
  version_name: 80,
  file_name: 96,
  path: 160,
  mod_title: 64,
  member: 40,
  description: 80,
  notes: 4000,
};

export type ThirdPartyText =
  | { kind: "text"; text: string; authored: boolean; commandHint: boolean; truncated: boolean }
  | { kind: "hidden" };

/**
 * 去掉的不可见字符：控制字符（制表与换行等空白不在内，交给合并空白）、零宽字符、双向控制符。
 * 软连字符与词连接符同样不占宽、能把关键字拆开，一并去掉。
 */
const INVISIBLE = /[\u0000-\u0008\u000E-\u001F\u007F-\u009F­​-‍⁠﻿‪-‮⁦-⁩]/g;

/** 微软登录与设备码页面的地址片段；判定时已转小写。 */
const LOGIN_ADDRESSES = ["microsoft.com/link", "microsoft.com/devicelogin", "aka.ms", "login.live.com", "login.microsoftonline.com"] as const;

/** 登录代码的两种形状：四位一组的两段，或 8 到 9 位的独立大写记号（另须含字母）。 */
const DASHED_CODE = /[A-Z0-9]{4}-[A-Z0-9]{4}/;
const CODE_TOKEN = /(?<![A-Za-z0-9])[A-Z0-9]{8,9}(?![A-Za-z0-9])/g;

/**
 * 同一段文字里出现这些词，登录代码形状的记号才算登录代码；只有记号的版本号、简称（ATM10、BETTERMC）不受影响。
 * 中文词简体、繁体各列一份，与后端 pack_signed/subscribe.rs 的词表一致。
 */
const CODE_CONTEXT = /微软|微軟|microsoft|登录|登入|登錄|login|link|代码|代碼|code|验证|驗證|输入|輸入|披风|披風|cape/i;

/** 冒充性字样：本产品与微软、Mojang 的名称，以及冒充官方渠道的说法。「官方」「系统」太常见，不在内。 */
const IMPERSONATION = /微软|微軟|Microsoft|Mojang|客服|安全中心/;
const IMPERSONATION_PATTERN = new RegExp([APP_NAME, APP_NAME_ZH_TW, APP_NAME_EN, IMPERSONATION.source].join("|"), "gi");

/**
 * 遮过字样的痕迹：连续两个以上的遮字，冒充性字样最短两个字。自托管整合包的文字由后端先遮好再送来，前端只能从遮字本身认出。
 * 单个全角星号多是作者自己写的装饰，不算。
 */
const MASKED_WORD = THIRD_PARTY_COPY.mask.repeat(2);

/** 「复制这段，按 Win+R 粘贴」一类骗局会提到的系统命令。 */
const SYSTEM_COMMAND = /powershell|pwsh|mshta|cmd\.exe|wscript|cscript|rundll32|regsvr32|certutil|win\s*\+\s*r/i;

/** 规整时照原样留着的字：后端遮字用的全角星号，加上常用的中文全角标点。 */
const KEPT: ReadonlySet<string> = new Set([THIRD_PARTY_COPY.mask, "，", "：", "；", "！", "？", "（", "）"]);
/** 文件名、路径与版本号多是英文与数字，全角标点照常折成半角，只留遮字。 */
const KEPT_IN_FILE_FIELDS: ReadonlySet<string> = new Set([THIRD_PARTY_COPY.mask]);
const FILE_FIELDS: ReadonlySet<ThirdPartyField> = new Set(["version", "file_name", "path"]);

/** 逐段做 NFKC，留着的字原样夹在中间。 */
function nfkcExcept(text: string, kept: ReadonlySet<string>): string {
  let out = "";
  let run = "";
  for (const ch of text) {
    if (kept.has(ch)) {
      out += run.normalize("NFKC") + ch;
      run = "";
    } else {
      run += ch;
    }
  }
  return out + run.normalize("NFKC");
}

// 后端已把冒充字样遮成全角「＊」，NFKC 会把它折成半角「*」，所以遮字不参与规整，照原样显示。
// 名称、简介与说明里常用的全角标点同样不折：判定用不到它们，折成半角中文就难读了。句点与斜杠照常折，拆开登录地址的写法逃不过判定。
// 多行的是成段的说明：只在行内合并空白，换行留着，连续的空行只留一行
function normalize(raw: string, field: ThirdPartyField): string {
  const cleaned = nfkcExcept(raw.replace(INVISIBLE, ""), FILE_FIELDS.has(field) ? KEPT_IN_FILE_FIELDS : KEPT);
  if (field !== "notes") return cleaned.replace(/\s+/g, " ").trim();
  return cleaned
    .split(/\r\n?|\n/)
    .map((line) => line.replace(/\s+/g, " ").trim())
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/** 判定用的写法：小写，表意句号按句点认（浏览器把它当作域名分隔符）。 */
function probeOf(text: string): string {
  return text.toLowerCase().replaceAll("。", ".");
}

function hasLoginCode(text: string, probe: string): boolean {
  if (!CODE_CONTEXT.test(probe)) return false;
  if (DASHED_CODE.test(text)) return true;
  return [...text.matchAll(CODE_TOKEN)].some((m) => /[A-Z]/.test(m[0]));
}

export function filterThirdParty(raw: string, field: ThirdPartyField): ThirdPartyText {
  // 后端提到系统命令也整段隐藏，不止登录代码，所以不归入 hidden：那一种的说明只讲登录代码
  const text = raw === THIRD_PARTY_COPY.hiddenByBackend ? THIRD_PARTY_COPY.hidden : normalize(raw, field);
  const probe = probeOf(text);
  if (LOGIN_ADDRESSES.some((address) => probe.includes(address))) return { kind: "hidden" };
  if (hasLoginCode(text, probe)) return { kind: "hidden" };

  const masked = text.replace(IMPERSONATION_PATTERN, (word) => THIRD_PARTY_COPY.mask.repeat(Array.from(word).length));
  const authored = masked.includes(MASKED_WORD);
  const commandHint = SYSTEM_COMMAND.test(probe);

  const points = Array.from(masked);
  const limit = THIRD_PARTY_LIMITS[field];
  if (points.length <= limit) return { kind: "text", text: masked, authored, commandHint, truncated: false };
  return { kind: "text", text: `${points.slice(0, limit - 1).join("")}…`, authored, commandHint, truncated: true };
}

/** 只要一段纯文字的地方（任务标题、通知正文、下拉选项、aria-label）：hidden 换成 THIRD_PARTY_COPY.hidden，authored 时在后面标明是作者写的名称。 */
export function thirdPartyPlain(raw: string, field: ThirdPartyField): string {
  const shown = filterThirdParty(raw, field);
  if (shown.kind === "hidden") return THIRD_PARTY_COPY.hidden;
  return shown.authored ? THIRD_PARTY_COPY.authoredText(shown.text) : shown.text;
}
