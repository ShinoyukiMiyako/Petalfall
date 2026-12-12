// 升级游戏版本弹窗的文案，按界面语言选表。跨页面共用的说法（拦截项原因、加载器名、版本写法、动作失败标题）取自 copy/，这里只放弹窗私有的部分。

import { LOADER_NAME } from "../../copy/common";
import { versionWithLoader } from "../../copy/tasks";
import type { LoaderKind } from "../../domain/types";
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./upgrade-copy.en-US";
import * as zhCN from "./upgrade-copy.zh-CN";
import * as zhTW from "./upgrade-copy.zh-TW";

export const { UPGRADE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/** 实例当前的游戏版本与加载器；读不出游戏版本为 null。探测到加载器却读不出版本号时只写加载器名。 */
export function currentVersionLabel(mcVersion: string | null, loader: LoaderKind, loaderVersion: string | null): string | null {
  if (mcVersion === null) return null;
  if (loader !== "vanilla" && loaderVersion === null) return `${mcVersion} · ${LOADER_NAME[loader]}`;
  return versionWithLoader(mcVersion, loader, loaderVersion, " · ");
}
