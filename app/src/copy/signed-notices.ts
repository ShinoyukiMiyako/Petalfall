// 签名整合包启动前通知的文案：按界面语言选表。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./signed-notices.en-US";
import * as zhCN from "./signed-notices.zh-CN";
import * as zhTW from "./signed-notices.zh-TW";

export const { SIGNED_NOTICE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
