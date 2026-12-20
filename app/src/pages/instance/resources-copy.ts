// 实例详情页「资源」标签（资源包、光影与存档数据包）的文案：按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./resources-copy.en-US";
import * as zhCN from "./resources-copy.zh-CN";
import * as zhTW from "./resources-copy.zh-TW";

export const { RESOURCES_COPY, RESOURCES_LOCK_REASON } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
