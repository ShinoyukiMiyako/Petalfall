// 回滚升级确认框的文案。跨页共用的说法（版本连同加载器的写法、失败标题、完成通知）取自 copy/，这里只放确认框私有的句子。

import { LOADER_NAME } from "../../copy/common";
import { versionWithLoader } from "../../copy/tasks";
import type { UpgradeRecordDto } from "../../state/queries/clone-upgrade";

type RecordedSpec = UpgradeRecordDto["from"];

/**
 * 记录里一端的版本：游戏版本连同加载器与它的版本号。Fabric、Quilt 的升级目标可以不指定加载器版本（后端取推荐版），
 * 升级没做完时记录里的目标仍是请求原样，这时只写加载器名。
 */
export function recordedVersion(spec: RecordedSpec): string {
  if (spec.loader !== null && spec.loader_version === null) return `${spec.mc_version} · ${LOADER_NAME[spec.loader]}`;
  return versionWithLoader(spec.mc_version, spec.loader === null ? "vanilla" : spec.loader, spec.loader_version, " · ");
}

export const REVERT_COPY = {
  title: (name: string) => `回滚「${name}」的升级？`,
  confirm: "回滚",
  restore: (from: string, to: string) => `游戏版本与加载器将从 ${to} 恢复到 ${from}。`,
  unfinished: (from: string, to: string) => `上次升级到 ${to} 未完成。回滚将恢复到升级前的 ${from}。`,
  modsRolledBack: (count: number) => `将回滚 ${count} 个 Mod 的更新。`,
  modsReenabled: (count: number) => `将重新启用升级时停用的 ${count} 个 Mod。`,
  worldsKept: "存档不随之回滚。",
  backupsLead: "升级前已备份以下存档：",
  backupsHint: "如需恢复，请在存档备份中手动选择升级前的备份。",
} as const;
