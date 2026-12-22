import { animate, motion, useMotionValue, useReducedMotionConfig, type MotionValue } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode, type Ref, type RefObject } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { InstanceAvatar } from "../../launch/InstanceAvatar";
import { launchView, launchViewEqual, type LaunchView } from "../../launch/launchView";
import { TOOLTIP_TIMING, fade, insertItemFade, springs } from "../../lib/motion";
import { clamp } from "../../lib/util";
import { shallowArrayEqual, type useLauncherActions, useLauncherSelector, useRunningNow } from "../../state/launcher";
import type { Route } from "../../state/route";
import type { MenuOpenedBy } from "../../ui/Menu";
import { Tooltip } from "../../ui/Tooltip";
import { SIDEBAR_COPY } from "../../copy/shell";
import { PIN_SHORTCUT_COUNT } from "../keys";
import styles from "../Sidebar.module.css";
import type { useRunner } from "../useRunner";
import { DRAG_THRESHOLD, PIN_STEP, dragShift, dropIndex, moveItem, pinKey, pinLine, pinTarget, type ItemBaseProps } from "./PinActions";

export interface PinHandle {
  el: HTMLElement;
  y: MotionValue<number>;
}

interface DragState {
  id: string;
  pointerId: number;
  startY: number;
  from: number;
  over: number;
  active: boolean;
}

export function usePinLayout(pinIds: readonly string[], reduced: boolean) {
  // ---- 位置补间（FLIP）
  const handles = useRef(new Map<string, PinHandle>());
  const orderKey = pinIds.join("\n");
  const lastOrderKey = useRef(orderKey);
  const before = useRef<Map<string, number> | null>(null);
  /**
   * 刚拖动松手、提交了新顺序的那一项：新顺序落地后它用 pop 飞进空位，其余项照常 settle。
   * 每次松手一个新对象：提交落定时按身份认出还是不是自己这一次。
   */
  const dropped = useRef<{ id: string } | null>(null);
  /** 拿起的那一项：拖动中，以及松手之后到新顺序落地（或提交落定）之前。 */
  const [dragging, setDragging] = useState<string | null>(null);
  /** 刚放下的那一项：拿起时的放大按 pop 缩回，与位置飞回同一条弹簧。缩回播完或下一次按下固定项时清掉。 */
  const [landing, setLanding] = useState<string | null>(null);
  // 放下：此前这一项一直保持拿起的样子。新顺序落地时 React 可能把它的节点挪了位置，挪动会掐掉已经起步的
  // CSS 过渡（缩回与阴影淡出就一帧跳完），所以等落地、节点挪完再放下。期间又拿起了别的项时不动那一项
  const putDown = useCallback((id: string) => {
    setDragging((current) => (current === id ? null : current));
    setLanding(id);
  }, []);
  const onLanded = useCallback((id: string) => setLanding((current) => (current === id ? null : current)), []);
  // 顺序或成员一变，在这次提交改动 DOM 之前记下每一项此刻的视觉位置（布局位置 + 当前位移）
  if (orderKey !== lastOrderKey.current) {
    lastOrderKey.current = orderKey;
    const snapshot = new Map<string, number>();
    for (const [id, h] of handles.current) snapshot.set(id, h.el.offsetTop + h.y.get());
    before.current = snapshot;
  }
  const settle = useCallback(
    (y: MotionValue<number>, target: number, spring = springs.settle) => {
      if (reduced) y.jump(target);
      else animate(y, target, spring);
    },
    [reduced],
  );
  useLayoutEffect(() => {
    const snapshot = before.current;
    before.current = null;
    if (snapshot === null) return;
    const drop = dropped.current;
    dropped.current = null;
    for (const [id, h] of handles.current) {
      const was = snapshot.get(id);
      if (was === undefined) continue;
      h.y.jump(was - h.el.offsetTop);
      settle(h.y, 0, drop !== null && id === drop.id ? springs.pop : springs.settle);
    }
    // 上面读布局时节点已经挪好、样式按拿起的样子算过一次：这时放下，过渡从挪好的节点上起步
    if (drop !== null) putDown(drop.id);
  }, [orderKey, putDown, settle]);

  const register = useCallback((id: string, handle: PinHandle | null) => {
    if (handle === null) handles.current.delete(id);
    else handles.current.set(id, handle);
  }, []);

  return { handles, orderKey, dropped, dragging, landing, setDragging, setLanding, putDown, onLanded, settle, register };
}

export function usePinDrag({ layout, pins, capsuleRef, actions, run }: {
  layout: ReturnType<typeof usePinLayout>;
  pins: readonly InstanceSummary[];
  capsuleRef: RefObject<HTMLDivElement | null>;
  actions: ReturnType<typeof useLauncherActions>;
  run: ReturnType<typeof useRunner>;
}) {
  const { handles, dropped, dragging, setDragging, setLanding, putDown, settle } = layout;
  // ---- 拖动排序
  const drag = useRef<DragState | null>(null);
  const suppressClick = useRef(false);
  const pinsRef = useRef(pins);
  pinsRef.current = pins;
  const unsavedPins = useLauncherSelector((s) => s.unsavedPins);
  const unsavedRef = useRef(unsavedPins);
  unsavedRef.current = unsavedPins;

  const handleOf = (id: string): PinHandle => {
    const h = handles.current.get(id);
    if (h === undefined) throw new Error(`侧栏固定项 ${id} 没有登记`);
    return h;
  };

  /** 拖动没有换成顺序（放弃，或提交了却没换）：所有项按 pop 弹回原位。 */
  const springBack = useCallback(() => {
    for (const h of handles.current.values()) settle(h.y, 0, springs.pop);
  }, [settle]);

  const cancelDrag = useCallback(() => {
    const d = drag.current;
    drag.current = null;
    if (d === null || !d.active) return;
    putDown(d.id);
    springBack();
  }, [putDown, springBack]);

  // 拖动中 Esc 放弃
  useEffect(() => {
    if (dragging === null) return;
    const onKey = (event: KeyboardEvent) => {
      // 已经松手、只是等新顺序落地：没有可放弃的拖动，Esc 照常交给别处。这期间按下了另一项、还没拖起来，
      // 也还只是一次点击，与平时没在拖时一样放行，不吞 Esc、不屏蔽随后的点击
      if (event.key !== "Escape" || drag.current === null || !drag.current.active) return;
      event.preventDefault();
      event.stopPropagation();
      // 指针还按着：松手后浏览器照样补发一次 click，放弃了的拖动不能变成一次点击
      suppressClick.current = true;
      cancelDrag();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [cancelDrag, dragging]);

  const onPinPointerDown = (event: ReactPointerEvent<HTMLButtonElement>, id: string, index: number) => {
    if (event.button !== 0 || drag.current !== null) return;
    // 新的一次按下：上一次手势没等到补发的 click（松在了别处），留下的屏蔽不能吞掉这一次
    suppressClick.current = false;
    // 按下的缩小走平常的 tap，不沿用刚放下那一项的 pop
    setLanding(null);
    drag.current = { id, pointerId: event.pointerId, startY: event.clientY, from: index, over: index, active: false };
    event.currentTarget.setPointerCapture(event.pointerId);
  };

  const onPinPointerMove = (event: ReactPointerEvent<HTMLButtonElement>) => {
    const d = drag.current;
    if (d === null || d.pointerId !== event.pointerId) return;
    const dy = event.clientY - d.startY;
    if (!d.active) {
      if (Math.abs(dy) <= DRAG_THRESHOLD) return;
      d.active = true;
      setDragging(d.id);
    }
    const list = pinsRef.current;
    const offset = clamp(dy, -d.from * PIN_STEP, (list.length - 1 - d.from) * PIN_STEP);
    handleOf(d.id).y.jump(offset);
    const over = dropIndex(d.from, offset, list.length);
    if (over === d.over) return;
    d.over = over;
    list.forEach((p, i) => {
      if (p.id !== d.id) settle(handleOf(p.id).y, dragShift(i, d.from, over));
    });
  };

  const onPinPointerUp = (event: ReactPointerEvent<HTMLButtonElement>) => {
    const d = drag.current;
    if (d === null || d.pointerId !== event.pointerId) return;
    if (!d.active) {
      drag.current = null;
      return;
    }
    // 松手后浏览器还会补发一次 click：这次不算点击
    suppressClick.current = true;
    const capsule = capsuleRef.current;
    if (capsule === null) throw new Error("侧栏胶囊还没挂载");
    const r = capsule.getBoundingClientRect();
    const outside = event.clientX < r.left || event.clientX > r.right || event.clientY < r.top || event.clientY > r.bottom;
    const ids = pinsRef.current.map((p) => p.id);
    const next = moveItem(ids, d.from, d.over);
    // 安装中自动固定的项总排在末尾、写不进固定顺序：只越过了它们时写下去的与现状一样，显示顺序也不会变。
    // 这时不发写入，像放弃一样当场放下，不必拿着等一次什么都不改的写入往返
    const unsaved = unsavedRef.current;
    const saved = (list: readonly string[]) => list.filter((id) => !unsaved.includes(id));
    if (outside || d.over === d.from || shallowArrayEqual(saved(next), saved(ids))) {
      cancelDrag();
      return;
    }
    // 拿起的样子留着，等新顺序落地（FLIP 认领这次松手）再放下，见 putDown
    drag.current = null;
    const mark = { id: d.id };
    dropped.current = mark;
    void run(() => actions.setSidebarPins(next), ACTION_ERROR.pin).then(() => {
      // 新顺序落地时 FLIP 已经认领了这次松手。落定了还没认领，就是这次写入没让显示的顺序变（排在前面的写入
      // 或一次重读已经把顺序改成了这样）：FLIP 不会再来，在这里放下，被拖项与让位的项弹回原位；
      // 记号也在这里清掉，免得之后一次不相干的增删让这一项误用 pop
      if (dropped.current !== mark) return;
      dropped.current = null;
      putDown(mark.id);
      // 这期间又拖起了一项：位移归那次拖动管，它松手或放弃时自会归位
      if (drag.current !== null && drag.current.active) return;
      springBack();
    });
  };

  return { pinsRef, suppressClick, onPinPointerDown, onPinPointerMove, onPinPointerUp, cancelDrag };
}

/** 固定实例的滚动容器：放不下时可滚动，上下边缘淡出。late：数据晚于挂载才到，出现时淡入一次。 */
export function PinList({ count, late, onScroll, children }: { count: number; late: boolean; onScroll: () => void; children: ReactNode }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [overflow, setOverflow] = useState(false);
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el === null) return;
    const measure = () => setOverflow(el.scrollHeight > el.clientHeight + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [count]);
  return (
    <motion.div ref={scrollRef} className={styles.pinScroll} data-overflow={overflow || undefined} data-late={late || undefined} layoutScroll onScroll={onScroll}>
      <ul className={styles.pins} aria-label={SIDEBAR_COPY.pins}>
        {children}
      </ul>
    </motion.div>
  );
}

interface PinItemProps extends ItemBaseProps {
  /**
   * AnimatePresence 的 popLayout 经它拿到这一项的元素：退场时量出尺寸、把它抽出布局，其余项才能立刻让位。
   * 不接的话退场项一直占着位，淡出结束那一帧下面各项一起上跳。
   */
  ref?: Ref<HTMLLIElement>;
  instance: InstanceSummary;
  index: number;
  /** 挂载时播入场（新固定的项）；只在挂载那一刻读。 */
  enter: boolean;
  dragging: boolean;
  /** 刚放下：拿起时的放大按 pop 缩回。 */
  landing: boolean;
  /** 放下后的缩回播完了。 */
  onLanded(id: string): void;
  register(id: string, handle: PinHandle | null): void;
  onPointerDown(event: ReactPointerEvent<HTMLButtonElement>, id: string, index: number): void;
  onPointerMove(event: ReactPointerEvent<HTMLButtonElement>): void;
  onPointerUp(event: ReactPointerEvent<HTMLButtonElement>): void;
  onPointerCancel(): void;
  onActivate(target: Route): void;
  onMenu(target: HTMLElement, openedBy: MenuOpenedBy): void;
}

/**
 * 固定项的进出：新固定的从 0.6 沿 base 弹簧弹入，取消固定的淡出并缩到 0.8。
 * 减少动画时换成 insertItemFade 只动透明度：根部 MotionConfig 会把缩放改成一步到位，照用这一份的话
 * 取消固定的那一项会先跳到 0.8 再淡出。
 */
const PIN_PRESENCE = {
  initial: { opacity: 0, scale: 0.6 },
  animate: { opacity: 1, scale: 1, transition: { ...springs.base, opacity: fade.in } },
  exit: { opacity: 0, scale: 0.8, transition: fade.out },
} as const;

export function PinItem({ ref: presenceRef, instance, index, enter, selected = false, tabStop, tooltipsOff, dragging, landing, onLanded, register, onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onActivate, onMenu }: PinItemProps) {
  const y = useMotionValue(0);
  const presence = useReducedMotionConfig() === true ? insertItemFade : PIN_PRESENCE;
  // 每个固定项只随自己的启动视图变：别的实例的下载进度、这一局的游戏日志不让它重渲染
  const view = useLauncherSelector((s) => launchView(s, instance), launchViewEqual);
  const id = instance.id;
  const ref = useCallback(
    (el: HTMLLIElement | null) => {
      register(id, el === null ? null : { el, y });
      if (typeof presenceRef === "function") presenceRef(el);
      else if (presenceRef !== undefined && presenceRef !== null) presenceRef.current = el;
    },
    [id, presenceRef, register, y],
  );
  const onKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>) => {
    if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
      event.preventDefault();
      onMenu(event.currentTarget, "keyboard");
    }
  };
  // 缩回播完时指针还按着这个按钮（拖动途中按 Esc 放弃，指针还没松）：放下的记号留到指针松开再摘。
  // 早摘了，样式表里的按下缩小这时补上来，按钮停成一次不会生效的按压（这次松手的点击已被屏蔽）。
  // 指针被按钮捕获着，松开总是报到这里。「还按着」看主键按下的那个指针是否仍被按钮捕获，不看 :active：
  // 键盘按住空格也是 :active，可它松开不经过指针事件，记号会一直摘不掉；那一次按压松开照常触发点击，按下缩小本来就该显出来
  const pressedBy = useRef<number | null>(null);
  const landedWhilePressed = useRef(false);
  const release = () => {
    if (!landedWhilePressed.current) return;
    landedWhilePressed.current = false;
    onLanded(id);
  };
  return (
    <motion.li
      ref={ref}
      className={styles.row}
      data-sidebar-row=""
      data-dragging={dragging || undefined}
      data-landing={landing || undefined}
      style={{ y }}
      initial={enter ? presence.initial : false}
      animate={presence.animate}
      exit={presence.exit}
    >
      <Tooltip content={instance.name} sub={<PinLine view={view} instance={instance} />} side="right" delay={TOOLTIP_TIMING.sidebarDelay} disabled={tooltipsOff}>
        <button
          type="button"
          className={styles.pin}
          data-sidebar-item={pinKey(id)}
          data-selected={selected || undefined}
          tabIndex={tabStop ? 0 : -1}
          aria-label={instance.name}
          aria-current={selected ? "page" : undefined}
          aria-keyshortcuts={index < PIN_SHORTCUT_COUNT ? `Alt+${index + 1}` : undefined}
          onClick={() => onActivate(pinTarget(view, id))}
          onContextMenu={(event) => {
            event.preventDefault();
            onMenu(event.currentTarget, "pointer");
          }}
          onKeyDown={onKeyDown}
          onPointerDown={(event) => {
            if (event.button === 0) pressedBy.current = event.pointerId;
            onPointerDown(event, id, index);
          }}
          onPointerMove={onPointerMove}
          onPointerUp={(event) => {
            release();
            onPointerUp(event);
          }}
          onPointerCancel={() => {
            release();
            onPointerCancel();
          }}
          onLostPointerCapture={release}
          onTransitionEnd={(event) => {
            // 只认按钮自己的缩放：头像里的底色过渡会冒泡上来，抬起阴影叠层的透明度过渡也报在按钮上
            if (!landing || event.target !== event.currentTarget || event.propertyName !== "transform") return;
            const pointer = pressedBy.current;
            if (pointer !== null && event.currentTarget.hasPointerCapture(pointer)) landedWhilePressed.current = true;
            else onLanded(id);
          }}
        >
          {/* 拖动中方块照样浮着：拿起是往上提，摘掉上浮会让它先瞬间落下 2px */}
          <InstanceAvatar instance={instance} size={40} base="neutral" selected={selected} />
        </button>
      </Tooltip>
    </motion.li>
  );
}

/** 第二行写的时长从哪一刻算起：运行中是这一局进入运行，就绪时是上次游玩；其余说法与此刻无关，不走表。 */
function lineSince(view: LaunchView, instance: InstanceSummary): number | null {
  if (view.kind === "running") return view.session.runningSince;
  return view.kind === "ready" ? instance.lastPlayedAt : null;
}

/** 名称提示的第二行：只在提示气泡显示时挂计时器，按起点的整秒跳，与标题栏状态岛写的同一局时长一起换字。 */
function PinLine({ view, instance }: { view: LaunchView; instance: InstanceSummary }) {
  const now = useRunningNow(lineSince(view, instance));
  return <span className={styles.pinLine}>{pinLine(view, instance, now)}</span>;
}
