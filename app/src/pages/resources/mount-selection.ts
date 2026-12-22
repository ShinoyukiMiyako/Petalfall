// 挂载弹窗的勾选联动。几个实例可以共用同一个包文件夹（未隔离的共用游戏目录，或各自的文件夹联接到同一处），后端按文件夹处理：
// 其中有一个勾选就整组保留，因此勾选与锁定都以整组为单位。分组由后端给出，界面看不出文件夹是不是联接。

import type { InstanceSummary } from "../../domain/adapt";
import type { GlobalPackMountDto } from "../../state/queries/resource-hub";
import { activeSession } from "../../state/selectors";
import type { LauncherState } from "../../state/store";

/** 共用包文件夹的实例分组，每组至少两个；没有共用的实例不在其中。 */
export type FolderGroups = readonly (readonly string[])[];

/** 列在弹窗里、可以勾选的实例。 */
export function mountableInstances(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances.filter((i) => i.status === "ready" && !i.placeholder);
}

/** 有游戏在启动或运行的实例。 */
export function inGameInstances(state: Pick<LauncherState, "instances" | "sessions">): Set<string> {
  const set = new Set<string>();
  for (const inst of state.instances) {
    if (activeSession(state, inst.id) !== null || inst.activity === "running" || inst.activity === "launching") set.add(inst.id);
  }
  return set;
}

/** 与这个实例共用包文件夹的一组，含它自己；没有共用为 null。 */
export function folderGroupOf(id: string, groups: FolderGroups): readonly string[] | null {
  return groups.find((group) => group.includes(id)) ?? null;
}

/** 来源实例排第一，打开弹窗时已经勾选的其次，其余在后；同一档内保持原来的先后。initial 不随勾选变，行不会在指针下移位。 */
export function initialFirst(listed: readonly InstanceSummary[], initial: ReadonlySet<string>, source: string | null): InstanceSummary[] {
  const rank = (id: string) => (id === source ? 0 : initial.has(id) ? 1 : 2);
  return [...listed].sort((a, b) => rank(a.id) - rank(b.id));
}

/** 组里有一个实例锁定，整组都锁定。 */
export function lockWithGroup(locked: ReadonlySet<string>, groups: FolderGroups): Set<string> {
  const next = new Set(locked);
  for (const group of groups) {
    if (group.some((id) => locked.has(id))) for (const id of group) next.add(id);
  }
  return next;
}

/**
 * 加入共享池时从哪个实例取文件；没有实例持有这个包为 null。来源的包文件夹有游戏在用时后端整次拒绝，因此先取空闲的；
 * 全都在用时仍取第一个，由后端给出原因。
 */
export function promoteSource(
  mounts: readonly GlobalPackMountDto[],
  inGame: ReadonlySet<string>,
  groups: FolderGroups,
): GlobalPackMountDto | null {
  const busy = lockWithGroup(inGame, groups);
  return mounts.find((m) => !busy.has(m.instance_id)) ?? mounts[0] ?? null;
}

/**
 * 勾选或取消 targets，涉及共用文件夹时整组一起改。勾选只补上弹窗里列出的实例；没有列出的实例（例如未完成安装的）界面上无法
 * 单独取消，取消时一并去掉。
 */
export function applySelection(
  selected: ReadonlySet<string>,
  targets: readonly string[],
  on: boolean,
  groups: FolderGroups,
  listed: readonly InstanceSummary[],
): Set<string> {
  const next = new Set(selected);
  const affected = new Set(targets);
  for (const id of targets) for (const member of folderGroupOf(id, groups) ?? []) affected.add(member);
  if (on) {
    for (const inst of listed) if (affected.has(inst.id)) next.add(inst.id);
  } else {
    for (const id of affected) next.delete(id);
  }
  return next;
}
