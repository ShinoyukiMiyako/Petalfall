// 桌面快捷方式的文案：实例、存档、服务器三处菜单共用的入口与结果，以及从快捷方式启动时的说明。
// 文字在 shortcut.<语言>.ts，这里按界面语言选表。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./shortcut.en-US";
import * as zhCN from "./shortcut.zh-CN";
import * as zhTW from "./shortcut.zh-TW";

export const { SHORTCUT_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
