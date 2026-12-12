// 「从其他启动器导入」弹窗的文案：按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./import-launcher-copy.en-US";
import * as zhCN from "./import-launcher-copy.zh-CN";
import * as zhTW from "./import-launcher-copy.zh-TW";

export const { IMPORT_LAUNCHER_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
