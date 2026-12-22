// 侧栏：左侧 84px 槽位里浮着的一根竖胶囊。自上而下：四个主导航、分隔线、固定的实例（至多 5 个）、
// 新建实例、留白、设置。槽位本身的空白是窗口拖动区，胶囊不是。
//
// - 选中：整根胶囊只有一块选中滑块（强调浅底 + 左缘指示条），在条目之间沿弹簧滑动；落到固定实例上时浅底淡出、
//   只留指示条（头像自己有选中态）。在没固定的实例里时选中「实例库」；在账户页时没有选中项，滑块原地淡出。
//   滑块的位移走合成线程：换页时主线程正忙着渲染新页面，滑动不受它牵连。指针按下主导航的那一刻滑块就出发，不等松手。
//   减少动画时不滑：一步到位，在新的一行上淡入。
// - 键盘：整根侧栏只有一个 Tab 停靠点（选中项，没有选中项时是「主页」），↑↓ 逐项移动不循环，Home / End 到首尾。
// - 再点一次当前所在的条目：内容区滚回顶部。
// - 固定实例：右键或 Shift+F10 / 菜单键打开操作菜单；按住拖动超过 4px 进入排序，1:1 跟手，其余项让位；
//   松手提交（先乐观改顺序，写入失败由状态层恢复并报错），Esc、指针取消或在侧栏外松手放弃并弹回原位。
//   顺序与成员变化一律按「旧位置 -> 新位置」补间（FLIP），菜单里的上移下移、写入失败的恢复也是同一套。
// - 固定区之外的行（新建按钮）随固定区变高变矮让位，不瞬移。
// - 冷启动：实例与固定列表晚于窗口显示才读到，固定区与新建按钮等这两片数据到了再一起淡入，不先画空的再被顶开。

import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { ACTION_ERROR, PAGE_LABEL } from "../copy/flows";
import { REFLOW_SKIP_ATTR, observeReflow } from "../lib/reflow";
import { isImeComposing } from "../lib/util";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../state/launcher";
import { sameRoute, type Route } from "../state/route";
import { pinnedInstances } from "../state/selectors";
import { useChrome } from "./chrome";
import { SIDEBAR_COPY } from "../copy/shell";
import { SHORTCUT_PAGES } from "./keys";
import { useNav, useShell } from "./shell";
import styles from "./Sidebar.module.css";
import { useRunner } from "./useRunner";
import { CreateItem, NAV_ICON, NavItem, SettingsItem, useSelectionSlider } from "./sidebar/Navigation";
import { PinMenuSlot, pinKey, sidebarSelection, usePinMenus, type SidebarKey } from "./sidebar/PinActions";
import { PinItem, PinList, usePinDrag, usePinLayout } from "./sidebar/PinnedItems";

export { topWithin } from "./sidebar/Navigation";
export {
  DRAG_THRESHOLD,
  PIN_STEP,
  dragShift,
  dropIndex,
  moveItem,
  pinCheckItems,
  pinLaunchItem,
  pinLine,
  pinTarget,
  sidebarSelection,
  type SidebarKey,
} from "./sidebar/PinActions";

export function Sidebar() {
  // 只订阅固定实例这一片：下载进度、游戏日志不让侧栏重渲染（各固定项的启动入口另按自己的视图订阅）
  const pins = useLauncherSelector(pinnedInstances, shallowArrayEqual);
  const actions = useLauncherActions();
  const { route, go } = useNav();
  const { openCreateInstance } = useShell();
  const chrome = useChrome();
  const run = useRunner();
  const reduced = useReducedMotionConfig() === true;
  const navRef = useRef<HTMLElement>(null);
  const capsuleRef = useRef<HTMLDivElement | null>(null);
  // 胶囊的直接子项互相让位：固定区变高变矮时，新建按钮滑到新位置
  const bindCapsule = useCallback((el: HTMLDivElement | null) => {
    capsuleRef.current = el;
    if (el === null) return;
    const stop = observeReflow(el);
    return () => {
      stop();
      capsuleRef.current = null;
    };
  }, []);

  // 冷启动时实例与固定列表晚于窗口显示才读到：两片都离开过加载态之后才画固定区与新建按钮。
  // 之后重读（reload 会把切片打回加载态）不再收起，所以锁存。
  const slicesReady = useLauncherSelector((s) => s.status.instances.kind !== "loading" && s.status.pins.kind !== "loading");
  const [pinsReady, setPinsReady] = useState(slicesReady);
  if (slicesReady && !pinsReady) setPinsReady(true);
  // 挂载时数据还没到：到了以后淡入一次。数据随首帧就在时不播，窗口显示时就是成品
  const [late] = useState(!slicesReady);
  // 固定区画出来之后才加进来的项播入场；随固定区一起出现的那批不播（跟着整段淡入或直接就在）。
  // 不用 AnimatePresence 的 initial={false}：它会把这批项里之后才挂载的 motion 元素的入场也一并封住
  const pinsShown = useRef(false);
  useEffect(() => {
    if (pinsReady) pinsShown.current = true;
  }, [pinsReady]);

  const pinIds = pins.map((p) => p.id);
  const selection = sidebarSelection(route, pinIds);
  const tabStop: SidebarKey = selection === null ? "home" : selection;

  const layout = usePinLayout(pinIds, reduced);
  const { handles, orderKey, dragging, landing, onLanded, register } = layout;
  const { selectionEl, blockEl, barEl, followY, previewSelection, placeSelection, selectionRef } = useSelectionSlider({
    navRef, capsuleRef, selection, handles, orderKey, pinsReady, reduced,
  });

  const commitOrder = useCallback((ids: string[]) => void run(() => actions.setSidebarPins(ids), ACTION_ERROR.pin), [actions, run]);

  const { pinsRef, suppressClick, onPinPointerDown, onPinPointerMove, onPinPointerUp, cancelDrag } = usePinDrag({
    layout, pins, capsuleRef, actions, run,
  });
  const { menus, openMenu, closeMenu, dropMenu, menuOpen } = usePinMenus(capsuleRef);

  // ---- 移走的固定项交出焦点
  // 焦点停在一个固定项上时它被移走（取消固定；实例被删，开着它的菜单时菜单关上那一刻也把焦点还给了它）：
  // 退场中的行还在 DOM 里接着焦点，退场播完、行一移除焦点就掉回 body。交给原位置上现在的那一项（原来的下一项），
  // 移走的是末项就交给新的末项，一项不剩交给主页入口。焦点不在移走的那一项上（用户已经把它带去别处）时不动
  const focusOrder = useRef<readonly string[]>([]);
  useLayoutEffect(() => {
    const before = focusOrder.current;
    const after = pinsRef.current.map((p) => p.id);
    focusOrder.current = after;
    const nav = navRef.current;
    const active = document.activeElement;
    if (nav === null || !(active instanceof HTMLElement) || !nav.contains(active)) return;
    const holder = active.closest<HTMLElement>("[data-sidebar-item]");
    const key = holder === null ? undefined : holder.dataset.sidebarItem;
    if (key === undefined || !key.startsWith("pin:")) return;
    const removed = key.slice("pin:".length);
    const at = before.indexOf(removed);
    if (at < 0 || after.includes(removed)) return;
    const target: SidebarKey = after.length === 0 ? "home" : pinKey(after[Math.min(at, after.length - 1)]);
    const el = [...nav.querySelectorAll<HTMLElement>("[data-sidebar-item]")].find((candidate) => candidate.dataset.sidebarItem === target);
    if (el === undefined) throw new Error(`侧栏没有条目 ${target}`);
    el.focus();
  }, [orderKey]);

  // ---- 导航
  const activate = (target: Route) => {
    if (sameRoute(route, target)) chrome.scrollContentToTop();
    else go(target);
  };

  const onNavKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    // 菜单经 portal 渲染在浮层根，React 事件仍会冒泡到这里：只处理侧栏自身里的按键
    const nav = navRef.current;
    if (nav === null || !(event.target instanceof Node) || !nav.contains(event.target)) return;
    if (event.altKey || event.ctrlKey || event.metaKey || isImeComposing(event)) return;
    const items = [...nav.querySelectorAll<HTMLElement>("[data-sidebar-item]")];
    const from = items.findIndex((el) => el === document.activeElement);
    let next: number;
    switch (event.key) {
      case "ArrowDown":
        next = Math.min(items.length - 1, from + 1);
        break;
      case "ArrowUp":
        next = Math.max(0, from - 1);
        break;
      case "Home":
        next = 0;
        break;
      case "End":
        next = items.length - 1;
        break;
      default:
        return;
    }
    event.preventDefault();
    items[next].focus();
  };

  const tooltipsOff = dragging !== null || menuOpen;

  return (
    <nav ref={navRef} aria-label={SIDEBAR_COPY.nav} onKeyDown={onNavKeyDown}>
      <div ref={bindCapsule} className={styles.capsule} data-dragging={dragging !== null || undefined}>
        <motion.div ref={selectionEl} className={styles.selection} style={{ y: followY }} aria-hidden="true" data-sidebar-selection="" {...{ [REFLOW_SKIP_ATTR]: "" }}>
          <span ref={blockEl} className={styles.selBlock} />
          <span ref={barEl} className={styles.selBar} />
        </motion.div>
        {SHORTCUT_PAGES.map((page, i) => (
          <NavItem
            key={page}
            itemKey={page}
            icon={NAV_ICON[page]}
            label={PAGE_LABEL[page]}
            sub={SIDEBAR_COPY.pageShortcut(i + 1)}
            shortcut={`Control+${i + 1}`}
            selected={selection === page}
            tabStop={tabStop === page}
            tooltipsOff={tooltipsOff}
            onActivate={() => activate({ page })}
            onPress={previewSelection}
          />
        ))}
        <div className={styles.separator} role="separator" />
        {pinsReady && (
          <PinList count={pins.length} late={late} onScroll={() => placeSelection(selectionRef.current, "jump")}>
            <AnimatePresence mode="popLayout">
              {pins.map((inst, index) => (
                <PinItem
                  key={inst.id}
                  instance={inst}
                  index={index}
                  enter={pinsShown.current}
                  selected={selection === pinKey(inst.id)}
                  tabStop={tabStop === pinKey(inst.id)}
                  dragging={dragging === inst.id}
                  landing={landing === inst.id}
                  onLanded={onLanded}
                  tooltipsOff={tooltipsOff}
                  register={register}
                  onPointerDown={onPinPointerDown}
                  onPointerMove={onPinPointerMove}
                  onPointerUp={onPinPointerUp}
                  onPointerCancel={cancelDrag}
                  onActivate={(target) => {
                    if (suppressClick.current) {
                      suppressClick.current = false;
                      return;
                    }
                    activate(target);
                  }}
                  onMenu={(target, openedBy) => openMenu(inst.id, target, openedBy)}
                />
              ))}
            </AnimatePresence>
          </PinList>
        )}
        {pinsReady && <CreateItem tabStop={false} tooltipsOff={tooltipsOff} late={late} onActivate={() => openCreateInstance()} />}
        <div className={styles.spacer} />
        <SettingsItem
          selected={selection === "settings"}
          tabStop={tabStop === "settings"}
          tooltipsOff={tooltipsOff}
          onActivate={() => activate({ page: "settings" })}
          onPress={previewSelection}
        />
      </div>
      {menus.map((m) => (
        <PinMenuSlot key={m.id} menu={m} pinIds={pinIds} onClose={closeMenu} onReorder={commitOrder} onGone={dropMenu} />
      ))}
    </nav>
  );
}
