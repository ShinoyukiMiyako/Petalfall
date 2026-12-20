// 换界面语言要重新加载整个界面：文案表在模块求值时就按语言定下了，运行中换不了。
// 重新加载会丢掉前端内存里的状态，有些时候不能做：任务列表要从任务日志恢复，日志里还在进行的一律记成「关闭时中断」，
// 而后端其实还在跑；加载中与运行中的游戏会话在前端也只有内存里这一份；启动器更新的下载进度与取消按钮同样只在内存里，
// 重新加载后界面说「有新版本」，再点下载只会被后端以「正在下载」拒绝。

import { useLauncherSelector } from "./launcher";
import { anyGameActive } from "./selectors";
import type { LauncherState } from "./store";
import { isActiveTask } from "./tasks";
import type { UpdaterState } from "./updater/machine";
import { useUpdaterSelector } from "./updater/useUpdater";

/** 此刻不能为换语言重新加载界面的原因：有下载任务进行中，游戏在加载、运行，或启动器更新在下载、安装。 */
export type UiReloadBlocker = "tasks" | "game" | "update";

/** 同时有几样时按任务、游戏、更新的先后报一样。可以重新加载时为 null。 */
export function uiReloadBlocker(state: Pick<LauncherState, "tasks" | "sessions">, updating: boolean): UiReloadBlocker | null {
  if (state.tasks.some(isActiveTask)) return "tasks";
  if (anyGameActive(state)) return "game";
  return updating ? "update" : null;
}

const isUpdating = ({ phase }: UpdaterState): boolean => phase.kind === "downloading" || phase.kind === "installing";

export function useUiReloadBlocker(): UiReloadBlocker | null {
  const updating = useUpdaterSelector(isUpdating);
  return useLauncherSelector((state) => uiReloadBlocker(state, updating));
}

/** 重新加载界面（后端不受影响）。 */
export function reloadUi(): void {
  window.location.reload();
}
