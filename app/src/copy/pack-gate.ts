// 启动前整合包门禁弹窗正文的文案：按界面语言选表。标题、按钮与下架、吊销两种卡片的说明在 pack-follow 的 PACK_GATE_COPY。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./pack-gate.en-US";
import * as zhCN from "./pack-gate.zh-CN";
import * as zhTW from "./pack-gate.zh-TW";

export const { PACK_GATE_DETAIL_COPY, SIGNED_SYNC_NOTICE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
