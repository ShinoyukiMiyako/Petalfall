// 挂载弹窗的勾选联动。未隔离的实例共用同一个游戏目录，后端按工作目录处理：其中有一个勾选就整组保留，因此勾选与锁定都以整组为单位。

import type { InstanceSummary } from "../../domain/adapt";
import type { GlobalPackMountDto } from "../../state/queries/resource-hub";

/** 列在弹窗里、可以勾选的实例。 */
export function mountableInstances(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances.filter((i) => i.status === "ready" && !i.placeholder);
}

/** 来源实例排第一，打开弹窗时已经勾选的其次，其余在后；同一档内保持原来的先后。initial 不随勾选变，行不会在指针下移位。 */
export function initialFirst(listed: readonly InstanceSummary[], initial: ReadonlySet<string>, source: string | null): InstanceSummary[] {
  const rank = (id: string) => (id === source ? 0 : initial.has(id) ? 1 : 2);
  return [...listed].sort((a, b) => rank(a.id) - rank(b.id));
}

/**
 * 共用游戏目录的实例 id。隔离状态读不出（isolated 为 null）的可勾选实例按独立处理；没有列在弹窗里的实例（例如未完成安装的）
 * 界面上无法单独取消，再按挂载记录里的 shared_workdir 认出，整组取消时才能一并去掉。
 */
export function sharedWorkdirIds(instances: readonly InstanceSummary[], mounts: readonly GlobalPackMountDto[]): Set<string> {
  const ids = new Set(instances.filter((i) => i.isolated === false).map((i) => i.id));
  const listed = new Set(mountableInstances(instances).map((i) => i.id));
  for (const mount of mounts) {
    if (mount.shared_workdir && !listed.has(mount.instance_id)) ids.add(mount.instance_id);
  }
  return ids;
}

/** 组里有一个实例锁定，整组都锁定。 */
export function lockWithGroup(locked: ReadonlySet<string>, shared: ReadonlySet<string>): Set<string> {
  const next = new Set(locked);
  if ([...shared].some((id) => locked.has(id))) for (const id of shared) next.add(id);
  return next;
}

/** 勾选或取消 targets，涉及共用目录时整组一起改。勾选只补上弹窗里列出的实例，取消则连同没有列出的一并去掉。 */
export function applySelection(
  selected: ReadonlySet<string>,
  targets: readonly string[],
  on: boolean,
  shared: ReadonlySet<string>,
  listed: readonly InstanceSummary[],
): Set<string> {
  const next = new Set(selected);
  const affected = new Set(targets);
  if (targets.some((id) => shared.has(id))) for (const id of shared) affected.add(id);
  if (on) {
    for (const inst of listed) if (affected.has(inst.id)) next.add(inst.id);
  } else {
    for (const id of affected) next.delete(id);
  }
  return next;
}
