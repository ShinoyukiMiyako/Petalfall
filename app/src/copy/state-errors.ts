// 状态容器报给玩家的错：按界面语言选表。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./state-errors.en-US";
import * as zhCN from "./state-errors.zh-CN";
import * as zhTW from "./state-errors.zh-TW";

export const { STATE_ERROR_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
