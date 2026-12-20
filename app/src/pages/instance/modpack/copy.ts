// 整合包卡与就地更新的文案：按界面语言选表。别的模块也要写的两条取自公共文案，在这里并进来，不进三份表。

import { MODPACK_SYNC_COPY } from "../../../copy/modpack-sync";
import { PACK_SOURCE_COPY } from "../../../copy/pack-source";
import { selectCopy } from "../../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

const tables = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { MODPACK_ADOPT_COPY, MODPACK_CARD_COPY, MODPACK_HISTORY_COPY, MODPACK_ROLLBACK_COPY } = tables;

/** 连不上平台与卡上「更新」一行是同一句。 */
export const MODPACK_PLAN_COPY = { ...tables.MODPACK_PLAN_COPY, offline: PACK_SOURCE_COPY.checkFailed } as const;

/** 状态层也写「版本未知」（任务详情与完成通知）。 */
export const MODPACK_CHANGES_COPY = { ...tables.MODPACK_CHANGES_COPY, versionUnknown: MODPACK_SYNC_COPY.versionUnknown } as const;
