import { AnimatePresence, motion, useMotionValue, useReducedMotionConfig } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { Icon, type IconName } from "../../art/Icon";
import { PAGE_LABEL } from "../../copy/flows";
import { TOOLTIP_TIMING, fade, popMark } from "../../lib/motion";
import { Slide, playTween } from "../../lib/slide";
import { useMounted } from "../../lib/useMounted";
import { useLauncherSelector } from "../../state/launcher";
import { phaseUpdate, showsUpdateDot } from "../../state/updater/machine";
import { useUpdater } from "../../state/updater/useUpdater";
import { Tooltip } from "../../ui/Tooltip";
import { SHELL_ACTION_ERROR, SIDEBAR_COPY } from "../../copy/shell";
import type { ShortcutPage } from "../keys";
import styles from "../Sidebar.module.css";
import { useRunner } from "../useRunner";
import type { ItemBaseProps, SidebarKey } from "./PinActions";
import type { PinHandle } from "./PinnedItems";

export const NAV_ICON: Readonly<Record<ShortcutPage, IconName>> = {
  home: "home",
  library: "library",
  discover: "compass",
  resources: "image",
  tasks: "download",
};

/** 条目的键是不是固定实例。 */
const isPinKey = (key: SidebarKey): key is `pin:${string}` => key.startsWith("pin:");

/**
 * 元素自己的透明度过渡是不是还在播。滑块收起后调用，在播就是淡出还没播完。
 * 运行环境没有 Web Animations（组件测试的 jsdom）时没有过渡可播。
 */
function fadingOut(el: HTMLElement): boolean {
  if (typeof el.getAnimations !== "function") return false;
  return el.getAnimations().some((animation) => animation instanceof CSSTransition && animation.transitionProperty === "opacity");
}

/**
 * el 相对 ancestor 的纵向布局位置：沿定位祖先逐级累加 offsetTop，途中的滚动容器扣掉已滚过的距离。
 * 只看布局，不含任何位移（拖动、补间里的 transform 另算），所以不受位移写没写进 DOM 的时机影响。
 */
export function topWithin(el: HTMLElement, ancestor: HTMLElement): number {
  let top = 0;
  for (let node: Element | null = el; node instanceof HTMLElement && node !== ancestor; node = node.offsetParent) {
    top += node.offsetTop;
    const parent = node.offsetParent;
    if (parent instanceof HTMLElement && parent !== ancestor) top -= parent.scrollTop;
  }
  return top;
}

export function useSelectionSlider({ navRef, capsuleRef, selection, handles, orderKey, pinsReady, reduced }: {
  navRef: RefObject<HTMLElement | null>;
  capsuleRef: RefObject<HTMLDivElement | null>;
  selection: SidebarKey | null;
  handles: RefObject<ReadonlyMap<string, PinHandle>>;
  orderKey: string;
  pinsReady: boolean;
  reduced: boolean;
}) {
  const selectionEl = useRef<HTMLDivElement>(null);
  const slide = useRef<Slide | null>(null);
  /** 滑块此刻停在（或正滑向）哪一项；没显示时为 null。 */
  const shown = useRef<SidebarKey | null>(null);
  /** 滑块最后摆上的那一项，收起后也记着：淡出没播完就又显出时，据此分辨是不是换了一行。 */
  const lastShown = useRef<SidebarKey | null>(null);
  // 减少动画时换行的淡入挂在浅底与指示条上，不挂在滑块自己身上：滑块的显隐由样式表的透明度过渡管，过渡在层叠里压过动画，
  // 落在同一个属性上会互相顶掉（收起时淡入还没播完，过渡播完后它又冒出来）。分在两层上各管各的，透明度相乘
  const blockEl = useRef<HTMLSpanElement>(null);
  const barEl = useRef<HTMLSpanElement>(null);
  /** 浅底与指示条正在播（或播完了还没清掉）的那次淡入。 */
  const partFades = useRef<Animation[]>([]);
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  // 选中的固定项被拖动、或在重排补间途中时，滑块跟着它的位移走
  const followY = useMotionValue(0);
  // 侧栏挂上的那一次提交还没过去：这期间摆出来的滑块直接是成品（冷启动时侧栏直接出现，不做入场）
  const mounted = useMounted();

  const placeSelection = useCallback(
    (key: SidebarKey | null, how: "slide" | "jump") => {
      const el = selectionEl.current;
      const capsule = capsuleRef.current;
      const nav = navRef.current;
      if (el === null || capsule === null || nav === null) return;
      const item = key === null ? undefined : [...nav.querySelectorAll<HTMLElement>("[data-sidebar-item]")].find((candidate) => candidate.dataset.sidebarItem === key);
      // 没有选中项（账户页），或选中的固定项还没画出来（冷启动时固定区晚到）：滑块原地淡出，等它挂上再摆
      const row = item === undefined ? null : item.closest<HTMLElement>("[data-sidebar-row]");
      if (key === null || row === null) {
        el.removeAttribute("data-on");
        shown.current = null;
        return;
      }
      if (shown.current === key && how === "slide") return;
      if (slide.current === null) slide.current = new Slide(el, "settle");
      // 从收起到显出：关着过渡先把种类换好，显出来时浅底已经是该有的样子，不先显出再淡掉。
      // 侧栏挂上的那一次提交里连显出也关着过渡。下面读布局时浏览器按此刻的属性算一次样式，
      // 这一次关着过渡就不起过渡；之后再打开过渡、值没再变，也不会补播。
      // 上一次的淡出还没播完（进账户页后马上点回侧栏）时按「仍显示着」处理：不关过渡（关了会掐掉淡出、
      // 一帧跳到全透明再淡入），透明度从此刻的值反向淡回，位置也从停着的那一行沿弹簧滑过去，
      // 而不是半透明地瞬移到新的一行。查询会先把挂起的样式算一遍，所以排在下面改属性之前
      const resuming = shown.current === null && fadingOut(el);
      const appearing = shown.current === null && !resuming;
      // 减少动画时不滑：显示着（或淡出还没播完）的滑块换到另一行，一步到位并在新行上从透明淡入，旧行上的那一块不留退场，
      // 与分段控件的选中块一样。这一次也关着过渡显出：种类直接换好（浅底不在固定项上先显出再淡掉），样式表里还在播的
      // 显隐过渡就此停住，透明度全交给浅底与指示条自己的淡入
      const refade = reduced && !appearing && lastShown.current !== key;
      if (appearing || refade) {
        // 种类可能要换：上一次换行的淡入还没播完就停掉，否则落到固定项上时浅底被它显出来
        for (const animation of partFades.current) animation.cancel();
        partFades.current = [];
        el.setAttribute("data-instant", "");
      }
      el.dataset.kind = isPinKey(key) ? "pin" : "nav";
      if (!mounted.current || refade) el.setAttribute("data-on", "");
      const top = topWithin(row, capsule);
      el.removeAttribute("data-instant");
      // 从没显示到显示：直接出现在那一行上淡入，不从上一次停的地方飞过来
      if (how === "jump" || appearing || reduced) slide.current.jump(0, top);
      else slide.current.to(0, top);
      el.setAttribute("data-on", "");
      if (refade) {
        // 浅底在固定项上本来就是透明的，只淡指示条。运行环境没有 Web Animations（组件测试的 jsdom）时直接出现
        for (const part of isPinKey(key) ? [barEl.current] : [blockEl.current, barEl.current]) {
          if (part !== null && typeof part.animate === "function") partFades.current.push(playTween(part, [{ opacity: 0 }, { opacity: 1 }], fade.in));
        }
      }
      shown.current = key;
      lastShown.current = key;
    },
    [reduced],
  );

  // 选中项变了：滑过去。选中项没变、只是固定项增删换序或固定区刚挂上：行的位置变了，滑块直接跟到新位置
  // （固定项自己的补间由 followY 带着走）。两件事落在同一次提交里时按选中项变了处理：在实例页固定或取消固定当前实例，
  // 选中项在「实例库」与这个固定项之间换，固定顺序也同时变了。这时读到的已是新布局，滑动的终点就是新位置；
  // 分成两个 effect 各管一件的话，排在后面的直接到位会掐掉刚起步的滑动，滑块瞬移到新行
  const placedFor = useRef(selection);
  useLayoutEffect(() => {
    const how = placedFor.current === selection ? "jump" : "slide";
    placedFor.current = selection;
    placeSelection(selection, how);
  }, [placeSelection, selection, orderKey, pinsReady]);
  // 胶囊高度变了（窗口缩放）：设置那一行跟着底边走
  useLayoutEffect(() => {
    const capsule = capsuleRef.current;
    if (capsule === null) return;
    const observer = new ResizeObserver(() => placeSelection(selectionRef.current, "jump"));
    observer.observe(capsule);
    return () => observer.disconnect();
  }, [placeSelection]);
  useEffect(() => {
    const handle = selection !== null && isPinKey(selection) ? handles.current.get(selection.slice("pin:".length)) : undefined;
    if (handle === undefined) {
      followY.set(0);
      return;
    }
    followY.set(handle.y.get());
    return handle.y.on("change", (value) => followY.set(value));
  }, [followY, orderKey, pinsReady, selection]);

  // 指针按下主导航：滑块立刻出发，不等松手后的点击。松开时没有换页（移出去了再松手）就滑回当前选中项
  const previewSelection = useCallback(
    (key: SidebarKey) => {
      placeSelection(key, "slide");
      const settleBack = () => {
        window.removeEventListener("pointerup", settleBack);
        window.removeEventListener("pointercancel", settleBack);
        // 点击事件排在 pointerup 之后：等它处理完、选中项更新过，再看要不要滑回去
        window.setTimeout(() => {
          if (shown.current !== selectionRef.current) placeSelection(selectionRef.current, "slide");
        }, 0);
      };
      window.addEventListener("pointerup", settleBack);
      window.addEventListener("pointercancel", settleBack);
    },
    [placeSelection],
  );

  return { selectionEl, blockEl, barEl, followY, previewSelection, placeSelection, selectionRef };
}

export function NavItem({
  itemKey,
  icon,
  label,
  sub,
  shortcut,
  selected = false,
  tabStop,
  tooltipsOff,
  onActivate,
  onPress,
  badge,
  ariaLabel,
}: ItemBaseProps & {
  itemKey: SidebarKey;
  icon: IconName;
  label: string;
  sub: string;
  shortcut: string;
  onActivate: () => void;
  /** 主键按下的那一刻：选中滑块先行出发。 */
  onPress: (key: SidebarKey) => void;
  badge?: boolean;
  ariaLabel?: string;
}) {
  const reduced = useReducedMotionConfig() === true;
  return (
    <div className={styles.row} data-sidebar-row="">
      <Tooltip content={label} sub={sub} side="right" delay={TOOLTIP_TIMING.sidebarDelay} disabled={tooltipsOff}>
        <button
          type="button"
          className={styles.item}
          data-sidebar-item={itemKey}
          data-selected={selected || undefined}
          tabIndex={tabStop ? 0 : -1}
          aria-label={ariaLabel === undefined ? label : ariaLabel}
          aria-current={selected ? "page" : undefined}
          aria-keyshortcuts={shortcut}
          onClick={onActivate}
          onPointerDown={(event) => {
            if (event.button === 0) onPress(itemKey);
          }}
        >
          <Icon name={icon} size={20} />
          <AnimatePresence initial={false}>
            {badge === true && <motion.span className={styles.dot} aria-hidden="true" {...(reduced ? popMark.reduced : popMark.dot)} />}
          </AnimatePresence>
        </button>
      </Tooltip>
    </div>
  );
}

export function CreateItem({ tabStop, tooltipsOff, late, onActivate }: ItemBaseProps & { late: boolean; onActivate: () => void }) {
  return (
    <div className={styles.row} data-late={late || undefined}>
      <Tooltip content={SIDEBAR_COPY.create} sub={SIDEBAR_COPY.createShortcut} side="right" delay={TOOLTIP_TIMING.sidebarDelay} disabled={tooltipsOff}>
        <button
          type="button"
          className={styles.create}
          data-sidebar-item="create"
          tabIndex={tabStop ? 0 : -1}
          aria-label={SIDEBAR_COPY.create}
          aria-keyshortcuts="Control+N"
          onClick={onActivate}
        >
          <Icon name="plus" size={20} />
        </button>
      </Tooltip>
    </div>
  );
}

/**
 * 设置上的更新点与设置导航「关于」上的同一条规则：已下载待安装一直亮；只是检查到新版本时，跳过的版本不亮，
 * 打开过更新面板看过的也不再亮。设置还没读出来时不知道跳过了哪个版本，先不亮。
 * 亮着的是已下好的切换包时，读屏名不说「有可用更新」（它比当前旧），说等待切换到哪个通道。
 */
export function SettingsItem({ selected = false, tabStop, tooltipsOff, onActivate, onPress }: ItemBaseProps & { onActivate: () => void; onPress: (key: SidebarKey) => void }) {
  const updater = useUpdater();
  const skipped = useLauncherSelector((s) => (s.settings === null ? undefined : s.settings.skippedUpdateVersion));
  const run = useRunner();
  const error = updater.info.status === "error" ? updater.info.error : null;
  useEffect(() => {
    if (error !== null) void run(() => Promise.reject(error), SHELL_ACTION_ERROR.updater);
  }, [error, run]);
  const update = skipped !== undefined && showsUpdateDot(updater.state, skipped);
  // 切换目标只在下好之后亮点，点亮着又带切换目标就是已下好的切换包
  const pending = phaseUpdate(updater.state.phase);
  const switchTarget = update && pending !== null && pending.switch ? pending.channel : null;
  return (
    <NavItem
      itemKey="settings"
      icon="settings"
      label={PAGE_LABEL.settings}
      sub={SIDEBAR_COPY.settingsShortcut}
      shortcut="Control+Comma"
      selected={selected}
      tabStop={tabStop}
      tooltipsOff={tooltipsOff}
      onActivate={onActivate}
      onPress={onPress}
      badge={update}
      ariaLabel={switchTarget !== null ? SIDEBAR_COPY.settingsWithSwitch(switchTarget) : update ? SIDEBAR_COPY.settingsWithUpdate : PAGE_LABEL.settings}
    />
  );
}
