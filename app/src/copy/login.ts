// 登录弹窗自己的文案，按界面语言选表；与账户页、启动拦截共用的词（按钮名、失败对照、外置登录说明）在 accounts.ts。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./login.en-US";
import * as zhCN from "./login.zh-CN";
import * as zhTW from "./login.zh-TW";

export const { DEVICE_DIALOG_COPY, OFFLINE_DIALOG_COPY, LOGIN_ERROR, AUTHLIB_DIALOG_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
