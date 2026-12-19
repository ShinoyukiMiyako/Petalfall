// 「从备份恢复」弹窗的文案，按界面语言选表。动作失败的标题跨页共用，取自 copy/flows 的 ACTION_ERROR。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./recover-copy.en-US";
import * as zhCN from "./recover-copy.zh-CN";
import * as zhTW from "./recover-copy.zh-TW";

export const { RECOVER_WORLD_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
