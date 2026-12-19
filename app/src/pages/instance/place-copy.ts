// 拖进窗口、或在导入整合包时选到的资源包、光影与数据包：问放进哪个实例的弹窗文案，按界面语言选表。
// 存档走导入存档弹窗，文案在 WORLD_OPS_COPY。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./place-copy.en-US";
import * as zhCN from "./place-copy.zh-CN";
import * as zhTW from "./place-copy.zh-TW";

export const { PLACE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
