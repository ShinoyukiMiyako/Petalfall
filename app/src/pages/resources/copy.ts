// 全局「资源库」主页面的文案按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { RESOURCES_PAGE_COPY, GLOBAL_SHOTS_COPY, GLOBAL_PACKS_COPY } = copy;
