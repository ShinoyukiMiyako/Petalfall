// 插件界面渲染的纯逻辑：语义语气到落樱组件色调的映射、子节点的稳定键、说明块去图、面板失败的归类、按钮文案的候选。
// 插件只给语义（语气、层级、疏密），颜色与尺寸全由这里映射到现有组件，插件写不出任何样式参数。

import type { ButtonVariant } from "../../../ui/Button";
import type { FeedbackTone } from "../../../ui/Banner";
import type { ProgressTone } from "../../../ui/ProgressBar";
import { parseMarkdown, type Block, type Inline } from "../../../ui/richtext-parse";
import type { TagTone } from "../../../ui/Tag";
import { errorRecord, errorText } from "../../../state/errors";
import type { PluginDisabledReason, PluginScreen, PluginViewButton, PluginViewNode, PluginViewTone } from "../../../state/plugins";

export const TAG_TONE: Readonly<Record<PluginViewTone, TagTone>> = { neutral: "neutral", info: "info", positive: "ok", caution: "warn", critical: "danger" };
/** 说明块没有中性色调：中性的横幅按信息画。 */
export const FEEDBACK_TONE: Readonly<Record<PluginViewTone, FeedbackTone>> = { neutral: "info", info: "info", positive: "ok", caution: "warn", critical: "danger" };
/** 中性的进度与落樱自己的进度条同色（强调色）。 */
export const PROGRESS_TONE: Readonly<Record<PluginViewTone, ProgressTone>> = { neutral: "accent", info: "info", positive: "ok", caution: "warn", critical: "danger" };
export const BUTTON_VARIANT: Readonly<Record<PluginViewButton["variant"], ButtonVariant>> = { primary: "primary", secondary: "secondary", quiet: "ghost" };

/**
 * 子节点在父节点下的键：插件给了 key 用它，没给按位置与类型。前缀不同，插件写的 key 与按位置生成的不会撞上。
 * 同一父节点下的 key 已由宿主校验过不重复。
 */
export function childKey(node: PluginViewNode, index: number): string {
  return node.key === undefined ? `i:${index}:${node.type}` : `k:${node.key}`;
}

/** 宿主的文字过滤给这个节点的标记；容器与分隔线没有文字，不会被标。 */
export function screenOf(node: PluginViewNode): PluginScreen | undefined {
  return "screened" in node ? node.screened : undefined;
}

function textInlines(inlines: readonly Inline[]): Inline[] {
  return inlines.flatMap((node): Inline[] => {
    switch (node.t) {
      case "image":
        return node.alt === "" ? [] : [{ t: "text", v: node.alt }];
      case "strong":
      case "em":
        return [{ t: node.t, c: textInlines(node.c) }];
      case "link":
        return [{ t: "link", href: node.href, c: textInlines(node.c) }];
      case "text":
      case "code":
      case "br":
        return [node];
    }
  });
}

function textBlocks(blocks: readonly Block[]): Block[] {
  return blocks.map((block): Block => {
    switch (block.t) {
      case "heading":
      case "p":
        return { t: block.t, c: textInlines(block.c) };
      case "list":
        return { t: "list", ordered: block.ordered, items: block.items.map(textBlocks) };
      case "table":
        return { t: "table", rows: block.rows.map((row) => row.map((cell) => ({ ...cell, c: textBlocks(cell.c) }))) };
      case "code":
        return block;
    }
  });
}

/** 说明块：按受限 Markdown 解析，只允许 https 链接，图片换成替代文字。插件内容不能让界面去取远程图片。 */
export function noteBlocks(markdown: string): Block[] {
  return textBlocks(parseMarkdown(markdown, { httpsOnly: true }));
}

export type PluginCallFailure = "timeout" | "memory" | "exception" | "crashed" | "cancelled";

const CALL_FAILURES: ReadonlySet<string> = new Set<PluginCallFailure>(["timeout", "memory", "exception", "crashed", "cancelled"]);
const DISABLED_REASONS: ReadonlySet<string> = new Set<PluginDisabledReason>(["crashed", "revoked_malicious", "revoked_defect", "runtime_off"]);

/** 插件卡画不出界面的原因。 */
export type PanelFailure =
  /** 脚本异常不带正文：正文来自插件代码，不显示。 */
  | { kind: "call"; failure: "exception" }
  | { kind: "call"; failure: Exclude<PluginCallFailure, "exception">; message: string }
  | { kind: "invalid_view"; reason: string }
  /** reason 为 null：用户自己关掉的，或没有单独说明的停用原因（关掉开发者模式、本版本不认识的原因）。 */
  | { kind: "disabled"; reason: PluginDisabledReason | null }
  | { kind: "other"; message: string };

function detailOf(error: unknown): Record<string, unknown> {
  const detail = typeof error === "object" && error !== null && "detail" in error ? (error as { detail: unknown }).detail : undefined;
  if (typeof detail !== "object" || detail === null) throw new Error(`插件错误 ${errorRecord(error).code} 没有带 detail：${errorRecord(error).message}`);
  return detail as Record<string, unknown>;
}

/**
 * 按后端错误码归类。调用失败的 failure 由后端枚举序列化而来，不认识是违约，直接抛出；停用原因取自登记表，
 * 没有单独说明的原因（关掉开发者模式）与新版本写进去、旧版本不认识的原因，都按没有原因处理。
 */
export function panelFailureOf(error: unknown): PanelFailure {
  const { code } = errorRecord(error);
  switch (code) {
    case "plugin_call_failed": {
      const { failure } = detailOf(error);
      if (typeof failure !== "string" || !CALL_FAILURES.has(failure)) throw new Error(`plugin_call_failed 的 detail.failure 无法识别：${JSON.stringify(failure)}`);
      const kind = failure as PluginCallFailure;
      // 脚本异常正文来自不受信任的插件代码，不原样带入界面正文，避免绕过文字过滤与通知权限
      return kind === "exception" ? { kind: "call", failure: kind } : { kind: "call", failure: kind, message: errorText(error) };
    }
    case "plugin_invalid_view": {
      const { reason } = detailOf(error);
      if (typeof reason !== "string") throw new Error(`plugin_invalid_view 的 detail.reason 不是字符串：${JSON.stringify(reason)}`);
      return { kind: "invalid_view", reason };
    }
    case "plugin_disabled": {
      const { reason } = detailOf(error);
      return { kind: "disabled", reason: typeof reason === "string" && DISABLED_REASONS.has(reason) ? (reason as PluginDisabledReason) : null };
    }
    case "plugin_revoked": {
      const { malicious } = detailOf(error);
      if (typeof malicious !== "boolean") throw new Error(`plugin_revoked 的 detail.malicious 不是布尔值：${JSON.stringify(malicious)}`);
      return { kind: "disabled", reason: malicious ? "revoked_malicious" : "revoked_defect" };
    }
    case "plugin_runtime_off":
      return { kind: "disabled", reason: "runtime_off" };
    default:
      return { kind: "other", message: errorText(error) };
  }
}

/** 一个按钮至多记这么多条文案：插件来回切换的通常只有两三条，记得再多只会让按钮一直按最宽的那条占位。 */
export const LABEL_MEMORY = 4;

/**
 * 按钮换过的文案：LabelSlot 按其中最宽的一条占位，来回切换时按钮不变宽变窄。新文案排到末尾，超出上限时丢最早的。
 * 当前文案已在里面时原样返回同一个数组。
 */
export function rememberLabel(seen: readonly string[], current: string): readonly string[] {
  if (seen.includes(current)) return seen;
  const next = [...seen, current];
  return next.length > LABEL_MEMORY ? next.slice(next.length - LABEL_MEMORY) : next;
}
