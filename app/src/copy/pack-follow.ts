// 启动前整合包检查、门禁拦截、自动跟随确认、平台链接订阅与安全列表的文案：按界面语言选表；按原因挑句子的逻辑只写这一份。

import type { Platform } from "../domain/types";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./pack-follow.en-US";
import * as zhCN from "./pack-follow.zh-CN";
import * as zhTW from "./pack-follow.zh-TW";

export type { PackLinkErrorReason, PackPauseScope } from "./pack-follow.zh-CN";

/** 启动前检查无法连接平台的原因。 */
export type PackUnreachableReason = "network" | "rate_limited" | "server_error" | "key_missing" | "key_rejected" | "incomplete";

/** 微软账户安全设置页的固定地址，下架与吊销提示统一指向此页。 */
export const MICROSOFT_ACCOUNT_SECURITY_URL = "https://account.microsoft.com/security";

const COPY = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { PACK_CHECK_COPY, AUTO_FOLLOW_COPY, PACK_LINK_COPY, REVOCATION_COPY } = COPY;

/** 启动前整合包拦截的文案：确认理由（来源信号）、确认卡、放行通知、更新失败、下架卡与吊销拦截卡。 */
export const PACK_GATE_COPY = {
  ...COPY.PACK_GATE_COPY,
  notice: {
    ...COPY.PACK_GATE_COPY.notice,
    /** 密钥缺失与被拒是同一句：换一版产品才可能恢复。 */
    unreachableBody: (platform: Platform, reason: PackUnreachableReason, version: string): string => {
      const body = COPY.PACK_GATE_COPY.notice.unreachableBody;
      switch (reason) {
        case "key_missing":
        case "key_rejected":
          return body.key_unusable(platform, version);
        case "network":
          return body.network(version);
        default:
          return body[reason](platform, version);
      }
    },
  },
} as const;
