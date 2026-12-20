// 状态岛引擎接进 React：时钟与引擎随组件建一次，状态容器的会话与任务变了就送一份新快照，
// 视图只在结构变化时换成新对象、让组件重渲染；进度与计时由渲染器逐帧现读，不经 React。

import { useReducedMotionConfig } from "framer-motion";
import { useCallback, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { createClock } from "../../lib/island/clock";
import type { Clock, IslandView } from "../../lib/island/types";
import { useLauncherActions } from "../../state/launcher";
import type { IslandEngine } from "./activity";
import { createIslandEngine } from "./engine";
import { readActivities, type SourceInput } from "./sources";

export interface IslandEngineHandle {
  readonly clock: Clock;
  readonly engine: IslandEngine;
  readonly view: IslandView;
}

interface Held {
  readonly clock: Clock;
  readonly engine: IslandEngine;
  /** 卸载后等着释放；同一轮里又挂上（严格模式的二次执行）就撤销。 */
  releasing: boolean;
  disposed: boolean;
  /** 已排好送入、还没送出的最新输入；为 null 时没有排着的送入。 */
  pending: SourceInput | null;
}

/** input 的四项各自稳定时才不重送快照：instanceName 与 stopping 不要每次渲染都新建。 */
export function useIslandEngine(input: SourceInput): IslandEngineHandle {
  const actions = useLauncherActions();
  // 引擎每次送入进度时现读，存在 ref 里，开关变了不用重建引擎
  const reducedRef = useRef(false);
  reducedRef.current = useReducedMotionConfig() === true;
  const held = useRef<Held | null>(null);
  if (held.current === null) {
    const clock = createClock();
    // actions 引用稳定，建引擎时捕获一次即可；Date.now 每次现取，测试换了假时钟也跟着走
    const engine = createIslandEngine({
      clock,
      now: () => Date.now(),
      dismiss: (sessionId) => actions.dismissSession(sessionId),
      reduced: () => reducedRef.current,
    });
    held.current = { clock, engine, releasing: false, disposed: false, pending: null };
  }
  const current = held.current;
  const { clock, engine } = current;

  useLayoutEffect(() => {
    if (current.disposed) throw new Error("状态岛的时钟与引擎已经释放，不能再次挂上");
    current.releasing = false;
    return () => {
      // 释放推到本轮提交之后：卸载时父组件的清理先于子组件，子组件里的渲染器收尾还要用这台时钟；
      // 严格模式卸了马上重挂，重挂时撤销释放，接着用同一台时钟与引擎
      current.releasing = true;
      queueMicrotask(() => {
        if (!current.releasing) return;
        current.disposed = true;
        current.engine.dispose();
        current.clock.dispose();
      });
    };
  }, [current]);

  const { sessions, tasks, instanceName, stopping } = input;
  useLayoutEffect(() => {
    // ingest 会同步通知渲染器，渲染器再回调承载组件用 flushSync 更新方块槽位；提交阶段里调 flushSync
    // React 会警告，所以这里只记下最新输入，等本轮提交结束后的微任务再送（仍在这一帧绘制之前）。
    // 同一轮里变了几次都只排一次，送的是最后一次的输入
    const scheduled = current.pending !== null;
    current.pending = { sessions, tasks, instanceName, stopping };
    if (scheduled) return;
    queueMicrotask(() => {
      const next = current.pending;
      current.pending = null;
      if (next === null) throw new Error("状态岛排着的送入丢了输入");
      // 已经卸载（释放排在后面的微任务里、或已经释放）就不再送
      if (current.releasing || current.disposed) return;
      engine.ingest(readActivities(next));
    });
  }, [current, engine, sessions, tasks, instanceName, stopping]);

  const subscribe = useCallback((onChange: () => void) => engine.on(() => onChange()), [engine]);
  const readView = useCallback(() => engine.view, [engine]);
  const view = useSyncExternalStore(subscribe, readView);

  return { clock, engine, view };
}
