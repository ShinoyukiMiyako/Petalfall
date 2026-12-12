// 换界面语言要重新加载整个界面：文案表在模块求值时就按语言定下了，运行中换不了。
// 重新加载会丢掉前端内存里的状态，有些时候不能做：任务列表要从任务日志恢复，日志里还在进行的一律记成「关闭时中断」，
// 而后端其实还在跑；加载中与运行中的游戏会话在前端也只有内存里这一份。

import { anyGameActive } from "./selectors";
import type { LauncherState } from "./store";
import { isActiveTask } from "./tasks";

/** 此刻不能为换语言重新加载界面的原因：有下载任务进行中，或游戏在加载、运行。 */
export type UiReloadBlocker = "tasks" | "game";

/** 两样都有时报任务。可以重新加载时为 null。 */
export function uiReloadBlocker(state: Pick<LauncherState, "tasks" | "sessions">): UiReloadBlocker | null {
  if (state.tasks.some(isActiveTask)) return "tasks";
  return anyGameActive(state) ? "game" : null;
}

/** 重新加载界面（后端不受影响）。 */
export function reloadUi(): void {
  window.location.reload();
}
