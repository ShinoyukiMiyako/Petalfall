import { memo, useCallback, useEffect, useId, useLayoutEffect, useState, type RefObject } from "react";
import { ACTION_ERROR, AVATAR_LINE, LAUNCH_COPY, STOPPED_LABEL } from "../../copy/flows";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import type { InstanceSummary } from "../../domain/adapt";
import { percent } from "../../domain/format";
import { brokenAction, type LaunchView } from "../../launch/launchView";
import { useLaunch, type LaunchEntry } from "../../launch/useLaunch";
import { clamp } from "../../lib/util";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import type { Route } from "../../state/route";
import { findInstance } from "../../state/selectors";
import { modpackTaskOp, type ModpackTaskOp } from "../../state/tasks";
import { Menu, type MenuEntry, type MenuItem, type MenuOpenedBy } from "../../ui/Menu";
import { useOverlayRoot } from "../overlay";
import { SIDEBAR_COPY } from "../../copy/shell";
import type { ShortcutPage } from "../keys";
import { useNav } from "../shell";
import { useRunner } from "../useRunner";

// ---------------------------------------------------------------- 纯判定

export type SidebarKey = ShortcutPage | "settings" | `pin:${string}`;

export interface ItemBaseProps {
  selected?: boolean;
  tabStop: boolean;
  tooltipsOff: boolean;
}

export const pinKey = (id: string): SidebarKey => `pin:${id}`;

/** 当前路由在侧栏上的选中项；账户页没有对应条目。 */
export function sidebarSelection(route: Route, pinIds: readonly string[]): SidebarKey | null {
  switch (route.page) {
    case "home":
    case "library":
    case "discover":
    case "resources":
    case "tasks":
    case "settings":
      return route.page;
    case "instance":
      return pinIds.includes(route.id) ? pinKey(route.id) : "library";
    case "accounts":
      return null;
  }
}

/** 点固定实例去哪：崩溃了直接进崩溃诊断，其余进概览。 */
export function pinTarget(view: LaunchView, id: string): Route {
  return { page: "instance", id, tab: view.kind === "crashed" ? "crash" : "overview" };
}

const MODPACK_OP_LINE: Readonly<Record<ModpackTaskOp, (pct: string) => string>> = {
  update: AVATAR_LINE.updating,
  rollback: AVATAR_LINE.rollingBack,
  adopt_revert: AVATAR_LINE.restoringConfig,
  resolve: AVATAR_LINE.processing,
};

/** 固定实例名称提示的第二行（也并入按钮的可访问名称）。 */
export function pinLine(view: LaunchView, inst: InstanceSummary, now: number): string {
  switch (view.kind) {
    case "ready":
      return inst.playError === null ? AVATAR_LINE.ready(inst.lastPlayedAt, now) : AVATAR_LINE.playUnknown;
    case "checking":
      return PACK_CHECK_COPY.shortStatus;
    case "loading":
      return AVATAR_LINE.loading(view.phase, percent(view.session.progress, true));
    case "running": {
      const since = view.session.runningSince;
      if (since === null) throw new Error("running 会话缺少运行起点");
      return AVATAR_LINE.running(now - since);
    }
    case "stopped":
      return STOPPED_LABEL[view.reason];
    case "failed":
      return AVATAR_LINE.failed;
    case "crashed":
      return AVATAR_LINE.crashed;
    case "installing": {
      const task = view.task;
      if (task === null) return SIDEBAR_COPY.waitingInstall;
      if (task.status === "queued") {
        if (view.queuePosition === null) throw new Error(`排队中的任务 ${task.id} 没有名次`);
        return AVATAR_LINE.queued(view.queuePosition);
      }
      if (task.status === "paused") return AVATAR_LINE.paused(percent(task.progress));
      // 整合包的就地更新与回滚（含中断后的收尾）借安装中的占用，副行按任务换说法
      const op = modpackTaskOp(task);
      const line = op === null ? AVATAR_LINE.installing : MODPACK_OP_LINE[op];
      return line(percent(task.progress));
    }
    case "broken":
      // 整合包没导入完按启动视图的 reimport 判，与菜单第一项给重新导入一致；修不好的补全会被后端拒，不说需要修复
      if (view.reimport) return AVATAR_LINE.brokenReimport;
      if (inst.unrepairableReason === null) return AVATAR_LINE.broken;
      // 读不出来的文件可能完好，放开占用或修好权限后重新扫描就读得出来：照后端给的种类说，不解析原因文字
      return inst.unrepairableKind === "unreadable" ? AVATAR_LINE.brokenUnreadable : AVATAR_LINE.brokenUnrepairable;
  }
}

/** 一个固定实例占的纵向距离：按钮 42 + 间距 4（头像 40 居中在按钮里）。样式表里的行距由 sidebar-layout 测试钉在这个数上。 */
export const PIN_STEP = 46;
/** 按下后移动超过这么多才算拖动，免得手抖把点击变成排序。 */
export const DRAG_THRESHOLD = 4;

export function moveItem<T>(list: readonly T[], from: number, to: number): T[] {
  if (from < 0 || from >= list.length || to < 0 || to >= list.length) throw new Error(`移动下标越界：${from} -> ${to}（共 ${list.length} 项）`);
  const next = [...list];
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item);
  return next;
}

/** 拖动偏移 dy 对应的落点下标：越过半格就换位，夹在列表首尾之内。 */
export function dropIndex(from: number, dy: number, count: number): number {
  return clamp(from + Math.round(dy / PIN_STEP), 0, count - 1);
}

/** 拖动中其余项的让位偏移：被拖项越过的那几项朝反方向挪一格。 */
export function dragShift(index: number, from: number, over: number): number {
  if (from < over && index > from && index <= over) return -PIN_STEP;
  if (over < from && index >= over && index < from) return PIN_STEP;
  return 0;
}

// ---------------------------------------------------------------- 固定实例的操作菜单

/**
 * 菜单第一项：按启动视图给出启动、取消、结束、诊断或修复；安装中给一个禁用项说明原因。
 * 存档备份或恢复进行中，启动与重新启动是带原因的禁用项。
 */
export function pinLaunchItem(entry: Pick<LaunchEntry, "view" | "blocked" | "repairBlocked" | "launch" | "cancel" | "stop" | "openCrash">): MenuItem {
  const launchBlock = entry.blocked === null ? {} : { disabled: true, disabledReason: entry.blocked };
  switch (entry.view.kind) {
    case "ready":
    case "stopped":
      return { label: LAUNCH_COPY.launch, icon: "play", ...launchBlock, onSelect: entry.launch };
    case "checking":
      return {
        label: LAUNCH_COPY.launch,
        icon: "play",
        disabled: true,
        disabledReason: PACK_CHECK_COPY.busyReason,
        onSelect: () => {
          throw new Error("启动前检查中的实例不能重复启动");
        },
      };
    case "failed":
      return { label: LAUNCH_COPY.relaunch, icon: "play", ...launchBlock, onSelect: entry.launch };
    case "loading":
      return { label: LAUNCH_COPY.cancel, icon: "x", onSelect: entry.cancel };
    case "running":
      return { label: LAUNCH_COPY.stopGame, icon: "stop", onSelect: entry.stop };
    case "crashed":
      return { label: LAUNCH_COPY.viewCrash, icon: "bug", onSelect: entry.openCrash };
    case "broken": {
      const action = brokenAction(entry.view);
      const repairBlock = entry.repairBlocked === null ? {} : { disabled: true, disabledReason: entry.repairBlocked };
      return { label: action.label, icon: action.icon, ...repairBlock, onSelect: entry.launch };
    }
    case "installing":
      return {
        label: SIDEBAR_COPY.installing,
        icon: "download",
        disabled: true,
        onSelect: () => {
          throw new Error("安装中的实例没有启动动作");
        },
      };
  }
}

/** 启动前检查进行中，菜单在禁用的启动项之后附带跳过检查与取消。 */
export function pinCheckItems(entry: Pick<LaunchEntry, "view" | "skipCheck" | "cancelCheck">): readonly MenuItem[] {
  if (entry.view.kind !== "checking") return [];
  return [
    { label: PACK_CHECK_COPY.skipAndLaunch, icon: "play", onSelect: entry.skipCheck },
    { label: PACK_CHECK_COPY.cancel, icon: "x", onSelect: entry.cancelCheck },
  ];
}

interface MenuState {
  id: string;
  anchor: { clientX: number; clientY: number };
  openedBy: MenuOpenedBy;
  open: boolean;
}

export function usePinMenus(capsuleRef: RefObject<HTMLDivElement | null>) {
  // 每个固定项各有一个菜单槽：菜单开着时右键另一项，旧菜单在自己的槽里播完退场，新菜单另起，
  // 不会因为换了一项就被连根卸掉、一帧消失。关上的槽播完退场就卸掉，不常驻
  const [menus, setMenus] = useState<readonly MenuState[]>([]);
  const openMenu = (id: string, target: HTMLElement, openedBy: MenuOpenedBy) => {
    const capsule = capsuleRef.current;
    if (capsule === null) throw new Error("侧栏胶囊还没挂载");
    // 菜单贴着胶囊外缘、与该项顶边对齐
    const next: MenuState = { id, anchor: { clientX: capsule.getBoundingClientRect().right, clientY: target.getBoundingClientRect().top }, openedBy, open: true };
    // 关着的槽可能还在播退场（指针右键另一项时，旧菜单已被外部按下先关上了）：留着，等它自己报告播完
    setMenus((list) => [...list.filter((m) => m.id !== id).map((m) => (m.open ? { ...m, open: false } : m)), next]);
  };
  const closeMenu = useCallback(() => setMenus((list) => (list.some((m) => m.open) ? list.map((m) => (m.open ? { ...m, open: false } : m)) : list)), []);
  /** 关上的菜单播完了退场：卸掉它的槽。期间又打开了同一项的不动。 */
  const dropMenu = useCallback((id: string) => setMenus((list) => (list.some((m) => m.id === id && !m.open) ? list.filter((m) => m.id !== id || m.open) : list)), []);
  const menuOpen = menus.some((m) => m.open);
  return { menus, openMenu, closeMenu, dropMenu, menuOpen };
}

/** 菜单的条目与名称：实例还在时由 PinMenuItems 算好交给槽。 */
interface PinMenuContent {
  items: readonly MenuEntry[];
  label: string;
}

/**
 * 一个固定项的菜单槽。关上之后面板还要播一会儿退场，退场播完、面板从浮层根里拿掉时报告 onGone，由侧栏卸掉这个槽：
 * 关着的菜单不常驻，不再白白挂着启动入口的订阅（spawn_failed 时还会去读实例设置）。
 *
 * 菜单开着时实例被删掉：启动入口按 id 取实例，取不到会抛错，所以算条目的 PinMenuItems 当场卸掉；菜单外框不跟着卸
 * （卸了面板就没机会播退场，一帧消失），用删掉前交上来的最后一份条目以关上的状态播完退场。退场中的面板不接指针，
 * 焦点也已离开它，旧条目点不到。焦点去哪由侧栏按固定项被移走处理。
 */
export function PinMenuSlot({
  menu,
  pinIds,
  onClose,
  onReorder,
  onGone,
}: {
  menu: MenuState;
  pinIds: readonly string[];
  onClose: () => void;
  onReorder: (ids: string[]) => void;
  onGone: (id: string) => void;
}) {
  const instance = useLauncherSelector((s) => findInstance(s, menu.id));
  const root = useOverlayRoot();
  const menuId = useId();
  const [content, setContent] = useState<PinMenuContent | null>(null);
  const { open, id } = menu;
  const missing = instance === undefined;
  // 开着菜单的实例被删掉：面板在同一次提交里就按关上播退场，侧栏这边也要记成关上。否则一直当作有菜单开着，名称提示全关着
  useEffect(() => {
    if (missing && open) onClose();
  }, [missing, onClose, open]);
  useEffect(() => {
    if (open) return;
    // 菜单不对外报告退场播完，面板拿掉就是播完了。按 id 找而不是记住元素：同一项关上又打开再关上时，
    // 上一次的面板可能还在退场，两份都拿掉才算完
    const gone = () => document.getElementById(menuId) === null;
    if (root === null || gone()) {
      onGone(id);
      return;
    }
    const observer = new MutationObserver(() => {
      if (!gone()) return;
      observer.disconnect();
      onGone(id);
    });
    observer.observe(root, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [id, menuId, onGone, open, root]);
  // 条目还没交上来（打开后的第一次提交）时不画外框：条目在同一次提交的布局阶段就交上来，绘制前外框已经挂上
  return (
    <>
      {instance !== undefined && <PinMenuItems instance={instance} pinIds={pinIds} onReorder={onReorder} publish={setContent} />}
      {content !== null && (
        <Menu id={menuId} open={open && !missing} anchor={menu.anchor} onClose={onClose} items={content.items} openedBy={menu.openedBy} placement="right-start" aria-label={content.label} />
      )}
    </>
  );
}

/**
 * 按实例的启动视图算出菜单条目，每次重渲染后交给菜单槽。只在实例还在时挂着。
 * 用 memo 包住：槽收到条目后自己重渲染时不连带它重渲染，否则每交一次都会引出下一次。
 */
const PinMenuItems = memo(function PinMenuItems({
  instance,
  pinIds,
  onReorder,
  publish,
}: {
  instance: InstanceSummary;
  pinIds: readonly string[];
  onReorder: (ids: string[]) => void;
  publish: (content: PinMenuContent) => void;
}) {
  const entry = useLaunch(instance.id);
  const actions = useLauncherActions();
  const { go } = useNav();
  const run = useRunner();
  // 安装中自动固定的项排在末尾、写不进固定顺序：上移下移只在已落库的项之间算。它们自己不能移，紧挨在它们前面的那一项
  // 也不能往下移，否则写下去的与现状一样，白发一次写入
  const unsaved = useLauncherSelector((s) => s.unsavedPins);
  const saved = pinIds.filter((id) => !unsaved.includes(id));
  const index = saved.indexOf(instance.id);
  const items: MenuEntry[] = [
    pinLaunchItem(entry),
    ...pinCheckItems(entry),
    { label: SIDEBAR_COPY.openDetail, icon: "arrow-right", onSelect: () => go({ page: "instance", id: instance.id, tab: "overview" }) },
    ...(instance.loader !== "vanilla"
      ? [{ label: SIDEBAR_COPY.openMods, icon: "mod" as const, onSelect: () => go({ page: "instance", id: instance.id, tab: "mods" }) }]
      : []),
    { label: SIDEBAR_COPY.openSettings, icon: "sliders", onSelect: () => go({ page: "instance", id: instance.id, tab: "settings" }) },
    { label: SIDEBAR_COPY.openFolder, icon: "folder-open", onSelect: () => void run(() => actions.openFolder("instance", instance.id), ACTION_ERROR.openFolder) },
    { kind: "separator" },
    { label: SIDEBAR_COPY.moveUp, icon: "arrow-up", disabled: index <= 0, onSelect: () => onReorder(moveItem(saved, index, index - 1)) },
    { label: SIDEBAR_COPY.moveDown, icon: "arrow-down", disabled: index < 0 || index >= saved.length - 1, onSelect: () => onReorder(moveItem(saved, index, index + 1)) },
    { label: SIDEBAR_COPY.unpin, icon: "pin-off", onSelect: () => void run(() => actions.togglePin(instance.id), ACTION_ERROR.pin) },
  ];
  const label = SIDEBAR_COPY.menuLabel(instance.name);
  useLayoutEffect(() => publish({ items, label }));
  return null;
});
