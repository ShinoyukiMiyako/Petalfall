// 回滚升级确认框的文案，按界面语言选表。跨页共用的说法（版本连同加载器的写法、失败标题、完成通知）取自 copy/，这里只放确认框私有的句子。

import { LOADER_NAME } from "../../copy/common";
import { versionWithLoader } from "../../copy/tasks";
import { selectCopy } from "../../lib/i18n";
import type { UpgradeRecordDto } from "../../state/queries/clone-upgrade";
import * as enUS from "./revert-copy.en-US";
import * as zhCN from "./revert-copy.zh-CN";
import * as zhTW from "./revert-copy.zh-TW";

type RecordedSpec = UpgradeRecordDto["from"];

export const { REVERT_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/**
 * 记录里一端的版本：游戏版本连同加载器与它的版本号。Fabric、Quilt 的升级目标可以不指定加载器版本（后端取推荐版），
 * 升级没做完时记录里的目标仍是请求原样，这时只写加载器名。
 */
export function recordedVersion(spec: RecordedSpec): string {
  if (spec.loader !== null && spec.loader_version === null) return `${spec.mc_version} · ${LOADER_NAME[spec.loader]}`;
  return versionWithLoader(spec.mc_version, spec.loader === null ? "vanilla" : spec.loader, spec.loader_version, " · ");
}
