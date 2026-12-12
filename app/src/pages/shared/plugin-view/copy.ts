// 插件卡与实例「扩展」标签的文案：按界面语言选表。
// 几个页面共用的插件文案（「第三方」、链接确认、文字过滤的警告、停用原因）在 copy/plugins.ts。

import { selectCopy } from "../../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { PLUGIN_VIEW_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
