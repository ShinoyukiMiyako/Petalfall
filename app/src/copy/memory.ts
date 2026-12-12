// 自动分配内存的估算依据：全局设置页与实例设置页共用一份，两处对同一个实例说同一句话。按界面语言选表；
// 按组成项挑片段、拼成一句在 domain/memory。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./memory.en-US";
import * as zhCN from "./memory.zh-CN";
import * as zhTW from "./memory.zh-TW";

export const { MEMORY_BASIS_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
