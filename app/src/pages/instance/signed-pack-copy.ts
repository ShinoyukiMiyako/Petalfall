// 实例页整合包卡（自托管签名清单档）的文案：按界面语言选表。
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./signed-pack-copy.en-US";
import * as zhCN from "./signed-pack-copy.zh-CN";
import * as zhTW from "./signed-pack-copy.zh-TW";

export const { SIGNED_PACK_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
