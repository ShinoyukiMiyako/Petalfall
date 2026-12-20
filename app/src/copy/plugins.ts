// 插件系统多处共用的文案：第三方卡片抬头、通知标题、链接确认、文字过滤的警告、安装警示与停用通知。按界面语言选表。
// 各页面自己的文案放各自的 copy.ts。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./plugins.en-US";
import * as zhCN from "./plugins.zh-CN";
import * as zhTW from "./plugins.zh-TW";

export const { PLUGIN_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
