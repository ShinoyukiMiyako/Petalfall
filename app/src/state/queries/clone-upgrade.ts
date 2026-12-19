// 复制实例与升级游戏版本的按需查询。预检每次打开弹窗都重新取（实例目录与平台上的版本随时会变），升级记录随实例的
// 升级、回滚、补全、删除、改名失效（见 store 的各动作）。

import { useRef } from "react";
import { clonePreviewFromWire, upgradePreviewFromWire } from "../../domain/blockers";
import { getUpgradeRecord, previewInstanceClone, previewInstanceUpgrade, type ClonePreviewDto, type UpgradePreviewDto, type UpgradeRecordDto, type UpgradeTargetArg } from "../../ipc/clone-upgrade";
import { invalidate, useResource, type ResourceResult } from "../resource";

export type {
  ClonePreviewDto,
  CloneBlockerDto,
  ModMigrationDto,
  ModMigrationItemDto,
  UpgradeBlockerDto,
  UpgradePreviewDto,
  UpgradeRecordDto,
  UpgradeTargetArg,
  MigrationChoiceArg,
  RecordedBackupDto,
  RevertOutcomeDto,
} from "../../ipc/clone-upgrade";
export type { UpgradePlan } from "../store";

/** 挂上后第一次见到这个 key 时先丢掉缓存里的旧结果，再订阅：预检要反映此刻的状态，不沿用上次打开弹窗时的。 */
function useFreshKey(k: string | null): void {
  const fresh = useRef<string | null>(null);
  if (k !== null && fresh.current !== k) {
    fresh.current = k;
    invalidate(k);
  }
}

/** clone-preview:<id> —— 复制弹窗每次挂上先丢旧结果再订阅（同 useInstanceMovePreview 的写法）。 */
export function useClonePreview(id: string): ResourceResult<ClonePreviewDto> {
  const k = `clone-preview:${id}`;
  useFreshKey(k);
  return useResource(k, async () => clonePreviewFromWire(await previewInstanceClone(id)));
}

/** upgrade-preview:<id>:<mc>|<loader>|<loaderVersion> —— target 为 null（还没选完）不请求；每换一次目标先丢旧结果。 */
export function useUpgradePreview(id: string, target: UpgradeTargetArg | null): ResourceResult<UpgradePreviewDto> {
  const k = target === null ? null : `upgrade-preview:${id}:${target.mc_version}|${target.loader === null ? "vanilla" : target.loader}|${target.loader_version === null ? "" : target.loader_version}`;
  useFreshKey(k);
  return useResource(k, async () => {
    if (target === null) throw new Error("未启用的查询不应发出请求");
    return upgradePreviewFromWire(await previewInstanceUpgrade(id, target));
  });
}

/** upgrade-record:<id> —— 升级、回滚、补全、删除、改名后失效。 */
export function useUpgradeRecord(id: string | null): ResourceResult<UpgradeRecordDto | null> {
  return useResource(id === null ? null : `upgrade-record:${id}`, () => {
    if (id === null) throw new Error("未启用的查询不应发出请求");
    return getUpgradeRecord(id);
  });
}
