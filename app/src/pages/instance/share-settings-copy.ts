// 将游戏设置应用到其他实例的弹窗、完成通知与恢复确认框的文案，按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./share-settings-copy.en-US";
import * as zhCN from "./share-settings-copy.zh-CN";
import * as zhTW from "./share-settings-copy.zh-TW";

export const { SHARE_SETTINGS_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
