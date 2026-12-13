// 勾选存档列表的文案：按界面语言选表。
import { selectCopy } from "../../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { WORLD_PICKER_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
