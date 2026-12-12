// 发布为服务器整合包弹窗、头图菜单入口与锁定原因的文案：按界面语言选表。
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./publish-copy.en-US";
import * as zhCN from "./publish-copy.zh-CN";
import * as zhTW from "./publish-copy.zh-TW";

export const { PUBLISH_MENU_COPY, PUBLISH_LOCK_REASON, PUBLISH_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
