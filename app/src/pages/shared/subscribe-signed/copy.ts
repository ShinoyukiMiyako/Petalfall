// 自托管签名整合包订阅确认页与重新订阅页的文案：按界面语言选表。
import { selectCopy } from "../../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { SUBSCRIBE_SIGNED_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
