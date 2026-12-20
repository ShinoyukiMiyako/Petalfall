// 实例设置里「启动前后执行的命令」「环境变量」两张卡的文案，按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./hooks-copy.en-US";
import * as zhCN from "./hooks-copy.zh-CN";
import * as zhTW from "./hooks-copy.zh-TW";

export const { LAUNCH_HOOKS_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
