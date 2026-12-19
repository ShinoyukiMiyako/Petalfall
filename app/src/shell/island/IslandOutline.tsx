// 状态岛的 React 外壳：承载逐帧绘制的轮廓渲染器，把引擎、档位、标题栏宽度与减少动画的开关接给它；
// 方块槽位与面板正文用 portal 画进渲染器建好的容器，面板的关闭途径与焦点也在这里接。
// 渲染器本身是纯 DOM 的，这一层不随进度、时长这类连续量重渲染。

import { motion, useReducedMotionConfig } from "framer-motion";
import { useLayoutEffect, useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal, flushSync } from "react-dom";
import { ISLAND_GEO } from "../../lib/island/constants";
import { createOutlineIsland } from "../../lib/island/renderer";
import type { Clock, FaceTone, IslandContext, IslandGeo, IslandRenderer, LeadSlot, OutlineMaterial, ToneTable } from "../../lib/island/types";
import { springs } from "../../lib/motion";
import { useEscapeLayer, useOverlayRoot } from "../overlay";
import type { Tier } from "../tier";
import type { IslandEngine } from "./activity";
import styles from "./IslandOutline.module.css";

/** 收起态的高度，与标题栏里其它胶囊同高。 */
const ISLAND_HEIGHT = 34;

const TONES: readonly FaceTone[] = ["danger", "loading", "accent", "running", "neutral"];

function toneTable(layer: "fill" | "stroke"): ToneTable {
  return Object.fromEntries(TONES.map((tone) => [tone, `var(--island-${layer}-${tone})`])) as Record<FaceTone, string>;
}

/** 材质：颜色全部走样式表里的变量，换主题、换明暗时不用重建渲染器。 */
const MATERIAL: OutlineMaterial = {
  id: "petalfall",
  fill: toneTable("fill"),
  stroke: toneTable("stroke"),
  panelFill: "var(--island-panel-fill)",
  panelStroke: "var(--island-panel-stroke)",
  shadow: "var(--island-shadow)",
};

/** 未声明（含不加载样式表的测试环境）与 normal 都按 0 算；别的写法读不出数就是样式表写错了。 */
function px(value: string): number {
  if (value === "" || value === "normal") return 0;
  const n = parseFloat(value);
  if (!Number.isFinite(n)) throw new Error(`状态岛读不出长度：${value}`);
  return n;
}

/** 一行 flex 子项排开要的宽度。用布局宽而不是包围盒：胶囊推动兄弟时的布局动画只改 transform，不该算进去。 */
function contentWidth(row: Element): number {
  const items = [...row.children].filter((c): c is HTMLElement => c instanceof HTMLElement);
  const gaps = items.length > 1 ? px(getComputedStyle(row).columnGap) * (items.length - 1) : 0;
  // scrollWidth：被截短的标题按完整文字算，左列的下限另由 --start-min 封顶
  return items.reduce((sum, el) => sum + Math.max(el.offsetWidth, el.scrollWidth), gaps);
}

/**
 * 标题栏此刻能给中列的最大宽度：栏的内宽减去两道列间距、左列的下限与右列的内容宽。
 * 左列放得下时只占实际要的宽度，放不下时截到 --start-min；右列不让位（max-content）。中列自己的宽度不参与，不会自激。
 */
function titleBarRoom(center: HTMLElement): number {
  const bar = center.parentElement;
  const start = center.previousElementSibling;
  const end = center.nextElementSibling;
  // 不在标题栏的三列里（单独挂载）：没有别的列来挤，只受档位上限约束
  if (bar === null || start === null || end === null) return Infinity;
  const barStyle = getComputedStyle(bar);
  const inner = bar.clientWidth - px(barStyle.paddingLeft) - px(barStyle.paddingRight);
  const startMin = getComputedStyle(start).getPropertyValue("--start-min").trim();
  const startFloor = startMin === "" ? contentWidth(start) : Math.min(contentWidth(start), px(startMin));
  return inner - 2 * px(barStyle.columnGap) - startFloor - contentWidth(end);
}

/** 宽度预算会因哪些元素变尺寸而变：整条标题栏，以及左右两列里的各项（账户胶囊随名字变宽、标题换页）。 */
function roomTargets(center: HTMLElement): Element[] {
  const bar = center.parentElement;
  const start = center.previousElementSibling;
  const end = center.nextElementSibling;
  if (bar === null || start === null || end === null) return [];
  return [bar, ...start.children, ...end.children];
}

export interface IslandOutlineProps {
  clock: Clock;
  engine: IslandEngine;
  /** 按哪一档的尺寸画。由调用方给，组件不依赖外壳上下文，单独挂载（陈列页）时也能用。 */
  tier: Tier;
  /** 点击区的读屏名称。 */
  label: string;
  panelLabel: string;
  open: boolean;
  onOpenChange(open: boolean): void;
  /** 头上一个方块槽位里画什么。 */
  renderLead(slot: LeadSlot): ReactNode;
  /** 面板正文。 */
  children: ReactNode;
}

export function IslandOutline({ clock, engine, tier, label, panelLabel, open, onOpenChange, renderLead, children }: IslandOutlineProps) {
  const overlayRoot = useOverlayRoot();
  // 渲染器每次起过渡时现读，存在 ref 里，开关变了不用重建渲染器
  const reducedRef = useRef(false);
  reducedRef.current = useReducedMotionConfig() === true;
  const openRef = useRef(open);
  openRef.current = open;
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;
  const boxRef = useRef<HTMLDivElement>(null);
  const hostRef = useRef<HTMLDivElement>(null);
  // 渲染器每次布局现读的活对象：档位变了原地改值，不换对象
  const [geo] = useState<IslandGeo>(() => ({ ...ISLAND_GEO[tier] }));
  const geoTier = useRef(tier);
  const room = useRef(Infinity);
  const [renderer, setRenderer] = useState<IslandRenderer | null>(null);
  const [width, setWidth] = useState(0);
  const [slots, setSlots] = useState<readonly LeadSlot[]>([]);
  const [panelEl] = useState(() => {
    const el = document.createElement("div");
    // 标题栏整条是拖动区，面板垂在它的子树里：不标出来的话面板空白处按下会拖动窗口
    el.setAttribute("data-tauri-drag-region", "false");
    // 面板里没有能聚焦的元素时焦点落在容器自己身上
    el.tabIndex = -1;
    return el;
  });
  // 正文挂在 DOM 里的时段：打开那次提交挂上，收起停稳才卸掉
  const [bodyShown, setBodyShown] = useState(open);
  if (open && !bodyShown) setBodyShown(true);
  // 收起途中正文停在关上那一刻的样子，不跟着状态变化重排，免得外壳在收的同时内容还在跳
  const frozenBody = useRef<ReactNode>(children);
  if (open) frozenBody.current = children;
  const body = open ? children : frozenBody.current;

  useLayoutEffect(() => {
    const host = hostRef.current;
    const box = boxRef.current;
    if (host === null || box === null) throw new Error("状态岛的容器没有挂上");
    const center = box.parentElement;
    room.current = center === null ? Infinity : titleBarRoom(center);
    // 还没写进状态的最新槽位；为 null 时没有排着的写入
    let pendingSlots: LeadSlot[] | null = null;
    let disposed = false;
    const ctx: IslandContext = {
      clock,
      engine,
      geo,
      material: MATERIAL,
      classes: styles,
      reduced: () => reducedRef.current,
      room: () => room.current,
      panel: {
        el: panelEl,
        // 正文由 React 按状态容器渲染，不跟引擎的视图走；外壳的高度靠下面的 ResizeObserver 跟上
        sync: () => undefined,
        // 正文里没有逐帧要写的东西：进度与计时各自订阅状态容器
        frame: () => undefined,
        // scrollHeight：外壳收着时正文被裁，量的仍是自然高度
        height: () => panelEl.scrollHeight,
      },
      leadsChanged: (next) => {
        // 槽位是渲染器在这一帧里建的，里面的内容要在这一帧绘制前画上，不能等 React 下一次调度。
        // 渲染器可能在任何一次 React 提交里被回调（本组件的、标题栏别处的），提交里不能调 flushSync，
        // 所以挪到微任务：当前脚本跑完、绘制之前写入；同一段脚本里的多次变化只写最后一次
        const queued = pendingSlots !== null;
        pendingSlots = [...next];
        if (queued) return;
        queueMicrotask(() => {
          const latest = pendingSlots;
          pendingSlots = null;
          if (disposed || latest === null) return;
          flushSync(() => setSlots(latest));
        });
      },
      openSettled: (settled) => {
        if (!settled) setBodyShown(false);
      },
    };
    const next = createOutlineIsland(host, ctx);
    next.update(engine.view, null, { type: "mount" });
    setRenderer(next);
    setWidth(next.width());
    const off = engine.on((view, prev, cause) => {
      next.update(view, prev, cause);
      setWidth(next.width());
    });
    return () => {
      disposed = true;
      off();
      next.destroy();
    };
  }, [clock, engine, geo, panelEl]);

  // 档位变了：尺寸参数原地换成新档的，按新尺寸重摆
  useLayoutEffect(() => {
    if (renderer === null || geoTier.current === tier) return;
    geoTier.current = tier;
    Object.assign(geo, ISLAND_GEO[tier]);
    renderer.update(engine.view, engine.view, { type: "geo" });
    setWidth(renderer.width());
  }, [tier, renderer, engine, geo]);

  // 标题栏宽度、左右两列的内容变了：可用宽度变了才重摆
  useEffect(() => {
    if (renderer === null) return;
    const box = boxRef.current;
    if (box === null) throw new Error("状态岛的容器没有挂上");
    const center = box.parentElement;
    if (center === null) return;
    const observer = new ResizeObserver(() => {
      const next = titleBarRoom(center);
      if (next === room.current) return;
      room.current = next;
      renderer.update(engine.view, engine.view, { type: "geo" });
      setWidth(renderer.width());
    });
    for (const target of roomTargets(center)) observer.observe(target);
    return () => observer.disconnect();
  }, [renderer, engine]);

  // 点击区：渲染器只建按钮，开合由外层的状态决定
  useLayoutEffect(() => {
    if (renderer === null) return;
    const hit = renderer.hit;
    const onClick = () => onOpenChangeRef.current(!openRef.current);
    hit.addEventListener("click", onClick);
    return () => hit.removeEventListener("click", onClick);
  }, [renderer]);

  useLayoutEffect(() => {
    if (renderer === null) return;
    renderer.hit.setAttribute("aria-haspopup", "dialog");
    renderer.hit.setAttribute("aria-expanded", String(open));
    renderer.hit.setAttribute("aria-label", label);
  }, [renderer, label, open]);

  // 容器常驻在渲染器的外壳里，对话框的身份只在正文挂着的时段给：收起后页面上不留一个空的 dialog
  useLayoutEffect(() => {
    if (!bodyShown) {
      panelEl.removeAttribute("role");
      panelEl.removeAttribute("aria-label");
      return;
    }
    panelEl.setAttribute("role", "dialog");
    panelEl.setAttribute("aria-label", panelLabel);
  }, [panelEl, panelLabel, bodyShown]);

  // 开合：打开时正文已在这次提交里画进容器，渲染器量得到高度；关上时焦点若在面板里，先还给点击区再收
  useLayoutEffect(() => {
    if (renderer === null) return;
    if (open) {
      if (renderer.isOpen()) return;
      renderer.setOpen(true);
      // 焦点落在容器上，不落在第一个控件上：第一行的行尾是取消、结束这类动作，键盘点开后顺手一个回车不该触发它。
      // 正文自己定了落点（子级的布局副作用先于这里执行）就不动
      if (!panelEl.contains(document.activeElement)) panelEl.focus({ preventScroll: true });
      return;
    }
    if (!renderer.isOpen()) return;
    if (panelEl.contains(document.activeElement)) renderer.hit.focus({ preventScroll: true });
    renderer.setOpen(false);
  }, [open, renderer, panelEl]);

  // 正文高度变了（清单出没、换一套按钮），外壳跟上
  useEffect(() => {
    if (renderer === null || !bodyShown) return;
    const observer = new ResizeObserver(() => {
      if (renderer.isOpen()) renderer.panelResized();
    });
    observer.observe(panelEl);
    return () => observer.disconnect();
  }, [renderer, bodyShown, panelEl]);

  useEscapeLayer(open, () => onOpenChangeRef.current(false), { kind: "popover" });

  // 在岛与面板之外按下、焦点移出面板时关上。浮层根里的东西（面板里点出的确认框、下拉、气泡）不算外部：
  // 面板不在浮层根里，那里此刻开着的浮层都是面板开着时叠上来的
  useEffect(() => {
    if (!open) return;
    const host = hostRef.current;
    if (host === null) throw new Error("状态岛的容器没有挂上");
    const outside = (node: Node) => !host.contains(node) && !panelEl.contains(node) && !(overlayRoot !== null && overlayRoot.contains(node));
    const onPointerDown = (event: PointerEvent) => {
      if (event.target instanceof Node && outside(event.target)) onOpenChangeRef.current(false);
    };
    const onFocusOut = (event: FocusEvent) => {
      const next = event.relatedTarget;
      // relatedTarget 为空：窗口失焦或焦点落回 body，不当作「移出面板」
      if (next instanceof Node && outside(next)) onOpenChangeRef.current(false);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    panelEl.addEventListener("focusout", onFocusOut);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      panelEl.removeEventListener("focusout", onFocusOut);
    };
  }, [open, overlayRoot, panelEl]);

  return (
    // 外层盒子按收起态的目标宽度占位，标题栏中列据此参与宽度预算；面板垂到页面区，层级要压过页面滚动区
    <div ref={boxRef} style={{ position: "relative", zIndex: "var(--sk-z-main)", flex: "none", width, height: ISLAND_HEIGHT }}>
      {/* 渲染器的宿主是盒子正中的一个点：轮廓以它为原点，左右展开、上下各半个岛高。它是布局动画节点：账户胶囊变宽把中列推动时，
          和标题栏里其它节点同组取快照、沿 morph 滑过去。只动位置不动尺寸，缩放会把轮廓压扁；
          自己的宽度变了也取快照，中列不对称居中时中心点的移动同样是滑过去 */}
      <motion.div
        ref={hostRef}
        layout="position"
        layoutDependency={width}
        transition={{ layout: springs.morph }}
        style={{ position: "absolute", left: "50%", top: "50%", width: 0, height: 0 }}
      />
      {slots.map((slot) => createPortal(renderLead(slot), slot.el, String(slot.id)))}
      {bodyShown && createPortal(body, panelEl)}
    </div>
  );
}
