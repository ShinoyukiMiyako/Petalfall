// 时长、相对时间与计数单位的文字，按界面语言选表。只给 domain/format.ts 用：界面里的数字一律经那里的函数输出。

import type { UiLanguage } from "../ipc/config";
import { activeLanguage, selectCopy } from "../lib/i18n";
import * as enUS from "./format.en-US";
import * as zhCN from "./format.zh-CN";
import * as zhTW from "./format.zh-TW";

export const { DURATION_COPY, RELATIVE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/** 大数的一档单位：一个单位是多少，以及数字带上单位怎么写。 */
export interface CountScale {
  readonly size: number;
  readonly text: (value: string) => string;
}

/** 各语言的计数单位，从小到大。中文按万、亿进位，英文按千进位，档数都不一样，没法逐条对译，所以不进三份表。 */
const COUNT_SCALES: Readonly<Record<UiLanguage, readonly CountScale[]>> = {
  "zh-CN": [
    { size: 1e4, text: (value) => `${value} 万` },
    { size: 1e8, text: (value) => `${value} 亿` },
  ],
  "en-US": [
    { size: 1e3, text: (value) => `${value}K` },
    { size: 1e6, text: (value) => `${value}M` },
    { size: 1e9, text: (value) => `${value}B` },
  ],
  "zh-TW": [
    { size: 1e4, text: (value) => `${value} 萬` },
    { size: 1e8, text: (value) => `${value} 億` },
  ],
};

/** 本次运行的界面语言所用的计数单位，从小到大。 */
export const COUNT_SCALE: readonly CountScale[] = COUNT_SCALES[activeLanguage()];
