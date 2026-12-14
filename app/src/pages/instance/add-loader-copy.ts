// 为原版实例安装加载器弹窗的文案，按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./add-loader-copy.en-US";
import * as zhCN from "./add-loader-copy.zh-CN";
import * as zhTW from "./add-loader-copy.zh-TW";

export const { ADD_LOADER_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
