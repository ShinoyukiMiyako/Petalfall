// 实例截图（概览的截图卡与截图窗口）的文案，按界面语言选表。

import { clock, formatDateShort } from "../../domain/format";
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./shots-copy.en-US";
import * as zhCN from "./shots-copy.zh-CN";
import * as zhTW from "./shots-copy.zh-TW";

export const { SHOTS_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/** 截图时刻：日期到分钟，「2026年12月14日 21:40」。 */
export function shotMoment(ts: number): string {
  return SHOTS_COPY.moment(formatDateShort(ts), clock(ts).slice(0, 5));
}
