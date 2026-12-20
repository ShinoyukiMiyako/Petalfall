// 主页文案：按界面语言选表；挑句子的逻辑只写这一份。页面里不写散落的字符串。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export { mondayIndex } from "./weekday";

const tables = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { WEEKDAY_CHAR, HOME_COPY, NEWS_TAG_LABEL } = tables;

const { GREETING } = tables;

/** 问候卡下载行要数的四样：在跑的分下载类与本地任务（DOWNLOADS_WHEN_RUNNING），暂停着的与排队的各自另数。 */
export interface DownloadCounts {
  downloading: number;
  local: number;
  paused: number;
  queued: number;
}

/**
 * 问候卡的下载行，口径同下载任务页的副标题：「下载中」只数在跑的下载类任务，暂停着的与排队的各自单列，
 * 排队的都还没开始，不分类别。没有下载在跑时，在跑的本地任务（备份、导出等）说成进行中的任务，不说成下载。
 * 卡上地方小，数量为 0 的一段不写。
 */
export function downloadsLine(counts: DownloadCounts): string {
  const copy = HOME_COPY.downloads;
  const running = counts.downloading > 0 ? copy.downloading(counts.downloading) : counts.local > 0 ? copy.running(counts.local) : null;
  const parts: string[] = [];
  if (running !== null) parts.push(running);
  if (counts.paused > 0) parts.push(running === null ? copy.pausedOnly(counts.paused) : copy.paused(counts.paused));
  if (counts.queued > 0) parts.push(copy.queued(counts.queued));
  if (parts.length === 0) throw new Error("没有活动任务，却要写问候卡的下载行");
  return parts.join(copy.separator);
}

/** 问候按本地钟点分五段；凌晨 0-4 点说「夜深了」，不说「早上好」。 */
export function greeting(date: Date): string {
  const h = date.getHours();
  if (h < 5) return GREETING.lateNight;
  if (h < 11) return GREETING.morning;
  if (h < 14) return GREETING.noon;
  if (h < 18) return GREETING.afternoon;
  return GREETING.evening;
}
