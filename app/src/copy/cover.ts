// 实例卡面自定义的文案：封面方块选择框与「下载原版材质」部件。预设方块的名称在 common 的 coverLabel。
// 文字在 cover.<语言>.ts，这里按界面语言选表。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./cover.en-US";
import * as zhCN from "./cover.zh-CN";
import * as zhTW from "./cover.zh-TW";

export const { BLOCK_PICKER_COPY, ART_DOWNLOAD_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
