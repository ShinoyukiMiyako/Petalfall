// 账户页自己的文案：按界面语言选表。皮肤站名、披风名与账户名是数据，不翻译。
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { ACCOUNTS_COPY, SKIN_COPY, CAPE_COPY, KIND_SHORT, DELETE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
