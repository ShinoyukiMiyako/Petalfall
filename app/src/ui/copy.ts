// 通用组件自带的文字，按界面语言选表。挑哪一句由各组件自己定，这里只换语言。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { CONTROL_COPY, SELECT_COPY, READOUT_COPY, MEMORY_COPY, CALENDAR_COPY, LOG_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
