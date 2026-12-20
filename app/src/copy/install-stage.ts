// 新建、导入还没装好的实例：实例详情各标签在这段时间里的说法。按界面语言选表。
// 盘上还没有装好的实例目录，标签里该有的存档、Mod、设置、日志与诊断都还读不到，所以不画骨架，直接说明在装什么、进度去哪看。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./install-stage.en-US";
import * as zhCN from "./install-stage.zh-CN";
import * as zhTW from "./install-stage.zh-TW";
import { sentence } from "./session";

const COPY = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const INSTALL_STAGE_COPY = {
  ...COPY.INSTALL_STAGE_COPY,
  failedBody: (reason: string) => sentence(reason),
  /**
   * 有文件要手动下载：不给重试，下一步在「查看这些文件」的清单里。「自动下载受限的 CurseForge 文件」关着时原样重跑只会再失败，
   * 文件找齐后由清单重新安装；开着时清单里随时能点「重新安装」再试。
   */
  failedBlockedBody: (reason: string) => sentence(reason),
  /** 原样重试必然同样失败：重试置灰并说明，正文只写原因，不说「可以重试」。 */
  failedRepeatsBody: (reason: string) => sentence(reason),
} as const;
