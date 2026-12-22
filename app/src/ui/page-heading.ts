// 页头大标题在不在视口里。页头挂上时报给外壳，标题栏据此决定要不要再写一遍页名：
// 大标题看得见时不写，滚出视口后才补上。不在外壳里的页头（组件陈列、单测）没有接收方，什么都不做。

import { createContext, createElement, useContext, useLayoutEffect, useSyncExternalStore, type ReactNode, type RefObject } from "react";

export interface PageHeading {
  /** 页面有页头，且它的大标题在视口里。 */
  inView(): boolean;
  subscribe(listener: () => void): () => void;
  /** 开始盯住一个页头的大标题；返回停止函数，停止后按没有页头算。 */
  track(title: Element): () => void;
}

export function createPageHeading(): PageHeading {
  let visible = false;
  const listeners = new Set<() => void>();
  const set = (next: boolean) => {
    if (next === visible) return;
    visible = next;
    for (const listener of listeners) listener();
  };
  return {
    inView: () => visible,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    track: (title) => {
      // 观察器的第一次回调要等到下一帧：先按看得见算，新页面的第一帧标题栏不闪出页名
      set(true);
      // 不指定 root：相交判定本来就会算上滚动容器的裁切
      const observer = new IntersectionObserver((entries) => set(entries[entries.length - 1].isIntersecting));
      observer.observe(title);
      return () => {
        observer.disconnect();
        set(false);
      };
    },
  };
}

const HeadingContext = createContext<PageHeading | null>(null);

export function PageHeadingProvider({ value, children }: { value: PageHeading; children: ReactNode }) {
  return createElement(HeadingContext.Provider, { value }, children);
}

/** 页头把自己的大标题报给外壳。 */
export function useTrackedHeading(title: RefObject<Element | null>): void {
  const heading = useContext(HeadingContext);
  useLayoutEffect(() => {
    if (heading === null) return;
    if (title.current === null) throw new Error("页头没有渲染大标题");
    return heading.track(title.current);
  }, [heading, title]);
}

const subscribeNone = () => () => {};
const notInView = () => false;

/** 当前页的大标题在不在视口里；页面没有页头时为 false。 */
export function useHeadingInView(): boolean {
  const heading = useContext(HeadingContext);
  return useSyncExternalStore(heading === null ? subscribeNone : heading.subscribe, heading === null ? notInView : heading.inView);
}
