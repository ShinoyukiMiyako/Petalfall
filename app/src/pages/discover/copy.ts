// 发现页、资源详情、安装面板与整合包导入的文案：按界面语言选表；按类型挑句子的逻辑只写这一份，页面组件只引用这里。

import { unsupportedComponentText } from "../../copy/backend-reasons";
import { RELEASE_CHANNEL_LABEL, SETTINGS_SECTION_LABEL } from "../../copy/common";
import type { Platform } from "../../domain/types";
import { selectCopy } from "../../lib/i18n";
import type { LeftOutDto } from "../../state/queries/discover";
import type { DiscoverKind } from "../../state/route";
import { DOWNLOAD_COPY } from "../settings/general-copy";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

const TEXT = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { KIND_LABEL, KIND_TAB_LABEL, CATEGORY_NAME, CATEGORY_GROUP_LABEL, SORT_LABEL, CARD_COPY, MODPACK_COPY, IMPORT_COPY } = TEXT;

export type CategoryKey = keyof typeof CATEGORY_NAME;
export type CategoryGroupId = keyof typeof CATEGORY_GROUP_LABEL;

/** 整合包里不导入的一项的写法；组件与对组件的自定义修改沿用从其他启动器导入的写法。 */
export function leftOutText(item: LeftOutDto): string {
  switch (item.kind) {
    case "component":
    case "customized":
      return unsupportedComponentText(item);
    default:
      return IMPORT_COPY.leftOut[item.kind];
  }
}

/** 平台是专名，各语言同一种写法。 */
export const PLATFORM_LABEL: Readonly<Record<Platform, string>> = {
  modrinth: "Modrinth",
  curseforge: "CurseForge",
};

export const SEARCH_COPY = {
  ...TEXT.SEARCH_COPY,
  emptyWithQuery: (query: string, kind: DiscoverKind) => TEXT.EMPTY_WITH_QUERY[kind](query),
  emptyNoQuery: (kind: DiscoverKind) => TEXT.EMPTY_NO_QUERY[kind],
} as const;

export const DETAIL_COPY = {
  ...TEXT.DETAIL_COPY,
  // Mod 版本的不稳定通道沿用启动器自己发布通道的叫法，与实例页的 MOD_CHANNEL_LABEL 同源
  beta: RELEASE_CHANNEL_LABEL.beta,
  alpha: RELEASE_CHANNEL_LABEL.preview,
} as const;

export const INSTALL_COPY = {
  ...TEXT.INSTALL_COPY,
  blockedAutoTry: TEXT.INSTALL_COPY.blockedAutoTry(DOWNLOAD_COPY.restricted),
} as const;

const { off, offSave, on } = TEXT.BLOCKED_COPY.restrictedSetting;

/** 说到设置项的几句，设置项与分区的名字取自设置页，两处改名时一起变。 */
export const BLOCKED_COPY = {
  ...TEXT.BLOCKED_COPY,
  restrictedSetting: {
    off: off(SETTINGS_SECTION_LABEL.download, DOWNLOAD_COPY.restricted),
    offSave: offSave(SETTINGS_SECTION_LABEL.download, DOWNLOAD_COPY.restricted),
    on: {
      failed: on.failed(DOWNLOAD_COPY.restricted),
      save_failed: on.save_failed(DOWNLOAD_COPY.restricted),
      import: on.import(DOWNLOAD_COPY.restricted),
    },
  },
} as const;
