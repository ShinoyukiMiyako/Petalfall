// 整合包就地更新里状态层也要写的几句：按界面语言选表。
// 状态层不能引入页面目录，这几句放在公共文案里；整合包卡与弹窗的文案表引用这里，不另写一份。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./modpack-sync.en-US";
import * as zhCN from "./modpack-sync.zh-CN";
import * as zhTW from "./modpack-sync.zh-TW";

export const { MODPACK_SYNC_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
