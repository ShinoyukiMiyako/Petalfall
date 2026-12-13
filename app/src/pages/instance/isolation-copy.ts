// 切换版本隔离弹窗与设置页「切换中」横幅的文案，按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./isolation-copy.en-US";
import * as zhCN from "./isolation-copy.zh-CN";
import * as zhTW from "./isolation-copy.zh-TW";

export const { ISOLATION_SWITCH_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
