// 实例详情页的文案：标签页、头图、锁定原因、移动、导出整合包、概览、存档备份与存档里的数据包。按界面语言选表。

import { selectCopy } from "../../lib/i18n";
import * as enUS from "./overview-copy.en-US";
import * as zhCN from "./overview-copy.zh-CN";
import * as zhTW from "./overview-copy.zh-TW";

export const { PAGE_COPY, HERO_COPY, LOCK_REASON, MOVE_COPY, EXPORT_COPY, OVERVIEW_COPY, WORLD_BLOCKER_LABEL, WORLD_BACKUP_COPY, WORLD_OPS_COPY, DATA_PACK_COPY } = selectCopy({
  "zh-CN": zhCN,
  "en-US": enUS,
  "zh-TW": zhTW,
});
