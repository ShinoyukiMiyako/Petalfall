// 远程图片（资源平台图标与画廊图、资讯配图、服务器图标、资源介绍正文与 Mod 更新日志里的配图）的取用。组件只拿到平台给出的原始地址，
// 换成可取图地址的工作（经后端登记并缓存）由外壳在应用根注入的解析函数完成，组件库不接触 IPC。
// 取图一律解码成位图再画进 Canvas：动图只显示首帧（常驻动画只有主页花瓣），大图解码后缩到显示需要的尺寸。

import { createContext, useContext, useEffect, useState, type ReactNode, type RefObject } from "react";

/**
 * 图从哪来：thumb 是平台图标、画廊与资讯配图，后端只认几个图片域名；body 是资源介绍正文与 Mod 更新日志里作者贴的图，
 * 后端认任意 https 主机。
 */
export type RemoteImageScope = "thumb" | "body";

/** 原始地址 -> 可直接 fetch 的地址；失败时拒绝。 */
export type RemoteImageResolver = (url: string, scope: RemoteImageScope) => Promise<string>;

const RemoteImageContext = createContext<RemoteImageResolver | null>(null);

export function RemoteImageProvider({ resolve, children }: { resolve: RemoteImageResolver; children: ReactNode }) {
  return <RemoteImageContext.Provider value={resolve}>{children}</RemoteImageContext.Provider>;
}

export type RemoteImageState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "ready"; bitmap: ImageBitmap; naturalWidth: number; naturalHeight: number }
  /** waitedMs：从开始取（含排名额）到失败等了多久。失败得晚，占位多半已经在读者眼前摆了一阵。 */
  | { status: "failed"; waitedMs: number };

/** 进入视口前这么远就开始加载。 */
export const PRELOAD_MARGIN_PX = 200;

/**
 * 元素进入（视口外扩 200 px 的）范围后为 true，之后保持 true。dwellMs 大于 0 时要在范围里连续停够这么久才算，
 * 中途离开就重新计时：快速滚过的元素不算进入。
 */
export function useNearViewport(ref: RefObject<Element | null>, dwellMs = 0): boolean {
  const [near, setNear] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (near || !el) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const observer = new IntersectionObserver(
      (entries) => {
        if (dwellMs === 0) {
          if (entries.some((e) => e.isIntersecting)) setNear(true);
          return;
        }
        // 只观察这一个元素，同一批里先进后出时以最后一条为准
        if (entries[entries.length - 1].isIntersecting) timer ??= setTimeout(() => setNear(true), dwellMs);
        else {
          clearTimeout(timer);
          timer = undefined;
        }
      },
      { rootMargin: `${PRELOAD_MARGIN_PX}px` },
    );
    observer.observe(el);
    return () => {
      observer.disconnect();
      clearTimeout(timer);
    };
  }, [ref, near, dwellMs]);
  return near;
}

/**
 * 介绍正文里同时在登记的配图至多几张。一篇介绍几十张图、图床又慢时，一下子全发出去，进视口附近的那几张反而排在后面；
 * 名额排着队，先进视口附近的先取，组件卸载（换了工程、关了详情）时还在排队的直接撤掉，不留下一串没人要的下载。
 */
export const BODY_IMAGE_SLOTS = 4;

interface Slots {
  /** 等到名额后交回归还函数；signal 先中止时撤出队列并拒绝。 */
  acquire(signal: AbortSignal): Promise<() => void>;
}

function createSlots(limit: number): Slots {
  let free = limit;
  const waiting: (() => void)[] = [];
  const release = () => {
    const next = waiting.shift();
    if (next === undefined) free += 1;
    else next();
  };
  // 归还只算一次：同一个归还函数被调两次会多出一个名额
  const once = () => {
    let done = false;
    return () => {
      if (done) return;
      done = true;
      release();
    };
  };
  return {
    acquire(signal) {
      if (signal.aborted) return Promise.reject(signal.reason);
      if (free > 0) {
        free -= 1;
        return Promise.resolve(once());
      }
      return new Promise((resolve, reject) => {
        const grant = () => {
          signal.removeEventListener("abort", abort);
          resolve(once());
        };
        const abort = () => {
          waiting.splice(waiting.indexOf(grant), 1);
          reject(signal.reason);
        };
        signal.addEventListener("abort", abort, { once: true });
        waiting.push(grant);
      });
    },
  };
}

const bodySlots = createSlots(BODY_IMAGE_SLOTS);

/** 经外壳登记，拿到可直接 fetch 的地址。介绍与更新日志里的配图要先排到名额，登记完（不论成败）就归还：取协议地址与解码都在本机。 */
async function register(resolve: RemoteImageResolver, url: string, scope: RemoteImageScope, signal: AbortSignal): Promise<string> {
  if (scope === "thumb") return resolve(url, scope);
  const release = await bodySlots.acquire(signal);
  try {
    return await resolve(url, scope);
  } finally {
    release();
  }
}

async function decode(src: string, maxEdge: number, signal: AbortSignal) {
  // 带上中止信号：组件卸载或换了参数时还没取完的请求随之撤掉，不在后面占着连接、排着生成缩略图
  const response = await fetch(src, { mode: "cors", signal });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const full = await createImageBitmap(await response.blob());
  const naturalWidth = full.width;
  const naturalHeight = full.height;
  const longest = Math.max(naturalWidth, naturalHeight);
  if (longest <= maxEdge) return { bitmap: full, naturalWidth, naturalHeight };
  // 整页几十张 512 的图常驻内存吃不消：缩到显示需要的尺寸后丢掉原图
  const ratio = maxEdge / longest;
  const bitmap = await createImageBitmap(full, {
    resizeWidth: Math.max(1, Math.round(naturalWidth * ratio)),
    resizeHeight: Math.max(1, Math.round(naturalHeight * ratio)),
    resizeQuality: "high",
  });
  full.close();
  return { bitmap, naturalWidth, naturalHeight };
}

/**
 * 加载一张远程图。url 为 null 或 enabled 为 false 时不加载（idle）。maxEdge 为解码后保留的最长边（设备像素）。
 * scope 决定后端认哪些主机，介绍与更新日志里的配图（body）还要排名额，见 BODY_IMAGE_SLOTS。
 * 失败（解析、网络、解码任一步）记一条 warn 并返回 failed，调用方显示回落图形，不显示裂图。
 * 同一张图已经就绪后 maxEdge 变了（窗口缩放跨档、换到 dpr 不同的屏幕）：照旧给出旧位图，按新上限解好再换上，
 * 不回到 loading，卡面不闪回占位；这次重解失败也留着旧位图。
 * 有地址却不在 RemoteImageProvider 里是装配错误，直接抛。
 */
export function useRemoteImage(url: string | null, enabled: boolean, maxEdge: number, scope: RemoteImageScope = "thumb"): RemoteImageState {
  const resolve = useContext(RemoteImageContext);
  if (url !== null && resolve === null) throw new Error("远程图片需要在 RemoteImageProvider 内使用：应用根缺少地址解析函数");
  const [state, setState] = useState<{ url: string; value: RemoteImageState } | null>(null);

  useEffect(() => {
    if (url === null) {
      // 不再要图：放掉手上的位图
      setState(null);
      return;
    }
    if (!enabled || resolve === null) return;
    const controller = new AbortController();
    const started = performance.now();
    const keeps = (prev: typeof state) => prev !== null && prev.url === url && prev.value.status === "ready";
    setState((prev) => (keeps(prev) ? prev : { url, value: { status: "loading" } }));
    register(resolve, url, scope, controller.signal)
      .then((src) => decode(src, maxEdge, controller.signal))
      .then(
        (result) => {
          if (controller.signal.aborted) {
            result.bitmap.close();
            return;
          }
          setState({ url, value: { status: "ready", ...result } });
        },
        (error: unknown) => {
          // 卸载或换了参数：排队中撤下的、取到一半中止的、取完没人要的都不算失败
          if (controller.signal.aborted) return;
          console.warn(`[thumb] 远程图片加载失败，改用回落图形：${url}`, error);
          const waitedMs = performance.now() - started;
          setState((prev) => (keeps(prev) ? prev : { url, value: { status: "failed", waitedMs } }));
        },
      );
    return () => controller.abort();
  }, [url, enabled, resolve, maxEdge, scope]);

  // 位图的寿命跟着状态走：被新位图顶替、换了地址或卸载时才关。不能跟着取图的副作用关：
  // 那样一换解码上限旧位图就关了，新位图解好之前调用方还在拿它重画
  const bitmap = state !== null && state.value.status === "ready" ? state.value.bitmap : null;
  useEffect(() => {
    if (bitmap === null) return;
    return () => bitmap.close();
  }, [bitmap]);

  if (url === null || state === null || state.url !== url) return { status: "idle" };
  return state.value;
}
