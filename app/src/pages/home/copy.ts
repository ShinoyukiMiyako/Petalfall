// 主页文案：按界面语言选表；挑句子的逻辑只写这一份。页面里不写散落的字符串。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export { mondayIndex } from "./weekday";

const tables = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { WEEKDAY_CHAR, HOME_COPY, NEWS_TAG_LABEL } = tables;

const { GREETING } = tables;

/** 问候按本地钟点分五段；凌晨 0-4 点说「夜深了」，不说「早上好」。 */
export function greeting(date: Date): string {
  const h = date.getHours();
  if (h < 5) return GREETING.lateNight;
  if (h < 11) return GREETING.morning;
  if (h < 14) return GREETING.noon;
  if (h < 18) return GREETING.afternoon;
  return GREETING.evening;
}
