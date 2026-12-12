// 随产物分发的文件读不出来时的说法。入口 main.tsx 定下界面语言之前就会经 lib/app-info 引到这里，
// 所以不像别的文案模块那样在求值时选表，造错误的那一刻才选。

import * as enUS from "./bundled-file-copy.en-US";
import * as zhCN from "./bundled-file-copy.zh-CN";
import * as zhTW from "./bundled-file-copy.zh-TW";
import { selectCopy } from "./i18n";

export function bundledFileCopy(): typeof zhCN.BUNDLED_FILE_COPY {
  return selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW }).BUNDLED_FILE_COPY;
}
