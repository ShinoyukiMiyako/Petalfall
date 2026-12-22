// 「游戏」分区里要点保存才写入的两处输入（全局 JVM 参数、默认窗口尺寸）的草稿。
// 放在组件外面：换分区、离开设置页时卡片就卸载了，没保存的内容要在本次运行期间留着，回来接着改。

import { useSyncExternalStore } from "react";

export interface WindowSizeDraft {
  width: string;
  height: string;
}

/** null 为没有草稿，控件显示已保存的值。 */
interface LaunchDrafts {
  jvmArgs: string | null;
  windowSize: WindowSizeDraft | null;
}

const NONE: LaunchDrafts = { jvmArgs: null, windowSize: null };

let drafts = NONE;
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function update(next: LaunchDrafts) {
  drafts = next;
  for (const listener of listeners) listener();
}

export function useLaunchDraft<K extends keyof LaunchDrafts>(key: K): [LaunchDrafts[K], (next: LaunchDrafts[K]) => void] {
  const draft = useSyncExternalStore(subscribe, () => drafts[key]);
  return [draft, (next) => update({ ...drafts, [key]: next })];
}

/** 写入成功后丢掉写下去的那份草稿；写入期间又改过的是新内容，留着。 */
export function dropSavedDraft<K extends keyof LaunchDrafts>(key: K, saved: LaunchDrafts[K]) {
  if (drafts[key] === saved) update({ ...drafts, [key]: null });
}

/** 模块级的草稿跨用例留着：渲染「游戏」分区并改过这两处的测试在 beforeEach 里清掉。 */
export function resetLaunchDrafts() {
  update(NONE);
}
