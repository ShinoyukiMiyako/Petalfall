// 复制实例弹窗的文案，按界面语言选表。拦截项的原因与动作失败的标题跨页共用，取自 copy/flows 的 cloneBlockerReason 与 ACTION_ERROR。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./clone-copy.en-US";
import * as zhCN from "./clone-copy.zh-CN";
import * as zhTW from "./clone-copy.zh-TW";

export const { CLONE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
