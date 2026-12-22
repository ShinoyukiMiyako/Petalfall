// 命令面板（Ctrl+K）：一个输入框搜实例、页面、操作、插件命令与账户；查询非空时末尾总有「在发现中搜索」。
// 条目按当前状态现算，匹配与排序见 palette.ts。插件概览只在面板开着时订阅，外壳根部不因插件状态重渲染。
//
// - 浮层层级在弹窗之上；遮罩不加模糊（背后主页的花瓣逐帧更新），点遮罩关闭。
// - 键盘：↑↓ 首尾循环移动高亮，Enter 执行，Tab 不做事（焦点留在输入框），输入法组字期间不响应；指针移动即高亮。
// - 执行：先同步关闭面板再执行动作，动作弹出的确认框、弹窗才在栈顶；导航类动作不把焦点还给打开前的元素，
//   而是交给内容区，读屏从新页面开头读起。
// - 结果列表：键入过滤时整批换上；面板开着时后台数据插进、拿掉条目（数据晚到、占位实例转正、当前实例的启动项换了），
//   插进来的淡入，被挤开的从旧位置滑到新位置。

import { AnimatePresence, motion, useIsPresent, useReducedMotionConfig } from "framer-motion";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { createPortal, flushSync } from "react-dom";
import { Icon, type IconName } from "../art/Icon";
import { ACTION_ERROR, LAUNCH_COPY, LOADER_NAME, MSA_CLIENT_ID_MISSING, PAGE_LABEL, SETTINGS_SECTION_LABEL, accountKindLabel } from "../copy/flows";
import { PACK_CHECK_COPY } from "../copy/pack-follow";
import { PLUGIN_COPY } from "../copy/plugins";
import type { InstanceSummary } from "../domain/adapt";
import { pluginsAvailable, runnablePlugins } from "../domain/plugins";
import { recognizedLoader } from "../domain/rules";
import { InstanceAvatar } from "../launch/InstanceAvatar";
import { brokenAction } from "../launch/launchView";
import { useLaunch, type LaunchEntry } from "../launch/useLaunch";
import { buildInfo } from "../lib/app-info";
import { fade, insertItemFade, springs } from "../lib/motion";
import { REFLOW_PAUSED_ATTR, useReflow } from "../lib/reflow";
import { playTween } from "../lib/slide";
import { isImeComposing } from "../lib/util";
import { isCancelled, isIpcError } from "../ipc/errors";
import { canChangeSkin, requestOpenSkinDialog } from "../state/account-intent";
import { useAppearance } from "../state/appearance";
import { describeError } from "../state/errors";
import { useLauncherActions, useLauncherSelector } from "../state/launcher";
import { useOnline } from "../state/online";
import { openUrl, runCommand, type PluginCommandDto, type PluginSummaryDto } from "../state/plugins";
import { usePluginOverview } from "../state/queries/plugins";
import type { LauncherState } from "../state/store";
import { RESOURCE_HUB_TABS, SETTINGS_SECTIONS, sameRoute, type PageId, type Route } from "../state/route";
import { activeAccount, findInstance, focusSession, microsoftLoginUnavailable } from "../state/selectors";
import { FocusReturnPoint, type FocusReturnHandle } from "../ui/focus-return";
import { KeyHint } from "../ui/KeyHint";
import { useOpenGeneration } from "../ui/Popover";
import { useSwitchAccount } from "./AccountCapsule";
import { useChrome } from "./chrome";
import styles from "./CommandPalette.module.css";
import { PALETTE_COPY, SHELL_ACTION_ERROR, paletteKeywords } from "../copy/shell";
import { useEscapeLayer, useFocusTrap, useOverlayRoot } from "./overlay";
import { moveHighlight, normalizeQuery, rankPalette, RECENT_INSTANCE_LIMIT, type PaletteCandidate, type PaletteGroup } from "./palette";
import { useNav, useShell } from "./shell";
import { useRunner } from "./useRunner";

export interface PaletteEntry extends PaletteCandidate {
  icon: IconName | null;
  /** 实例条目画实例头像，其余为 null。 */
  instance: InstanceSummary | null;
  hint: string | null;
  /** 执行后到了别的页面：焦点交给内容区。 */
  navigates: boolean;
  run(): void;
}

const TAB_KEYWORDS = {
  screenshots: [...paletteKeywords("screenshots"), "jietu", "jt"],
  resourcepacks: [...paletteKeywords("resourcepacks"), "ziyuanbao", "zyb", "caizhibao"],
  shaders: [...paletteKeywords("shaders"), "guangying", "gy"],
};
const ACTION_KEYWORDS = {
  importModpack: [...paletteKeywords("importModpack"), "daoru", "drzhb"],
  subscribeModpack: [...paletteKeywords("subscribeModpack"), "dingyue", "dyzhb"],
  changeSkin: [...paletteKeywords("changeSkin"), "pifu", "pifeng", "huanfu"],
};

/** 页面的英文名、拼音与拼音首字母：输入法没切过来时也能搜到。 */
const PAGE_KEYWORDS: Readonly<Record<Exclude<PageId, "instance">, readonly string[]>> = {
  home: ["home", "zhuye", "zy"],
  library: ["library", "instances", "shiliku", "slk"],
  discover: ["discover", "browse", "faxian", "fx"],
  resources: ["resources", "ziyuanku", "zyk", ...RESOURCE_HUB_TABS.flatMap((tab) => TAB_KEYWORDS[tab])],
  tasks: ["tasks", "downloads", "xiazairenwu", "xzrw"],
  accounts: ["accounts", "zhanghu", "zh"],
  settings: ["settings", "preferences", "shezhi", "sz"],
};

const SECTION_KEYWORDS: Readonly<Record<(typeof SETTINGS_SECTIONS)[number], readonly string[]>> = {
  general: [...paletteKeywords("general"), "changgui", "cg", "qidonghou", "yuyan", "wuzhangai"],
  download: [...paletteKeywords("download"), "xiazai", "xz", "daili", "jingxiang", "xiansu", "bingfa"],
  java: [...paletteKeywords("java"), "yunxingshi", "xianka", "duxian"],
  game: [...paletteKeywords("game"), "youxi", "yx", "neicun", "banbengeli", "jvmcanshu", "huanjingbianliang", "fenbianlv", "quanping"],
  storage: [...paletteKeywords("storage"), "cunchu", "ccyml", "youximulu", "cundangbeifen", "cipanzhanyong", "qinglihuancun", "yilaibanben"],
  appearance: [...paletteKeywords("appearance"), "waiguan", "wg", "zhuti", "qiangdiaose", "jiemiansuofang", "donghua", "huaban"],
  plugins: [...paletteKeywords("plugins"), "chajian", "cj", "kuozhan", "kaifazhe", "quanxian"],
  about: [...paletteKeywords("about"), "guanyu", "gy", "zhenduanbao", "gengxintongdao", "xukezheng", "yinsi"],
};

const JUMP_PAGES: readonly Exclude<PageId, "instance">[] = ["home", "library", "discover", "resources", "tasks", "accounts", "settings"];

/**
 * 面板的进出：从上方 8px、略小处落下淡入，退场原地略缩淡出。减少动画时换成 insertItemFade：根部 MotionConfig
 * 把位移与缩放改成一步到位，照用这一份的话关闭那一刻面板会先缩一下再淡出。
 */
const PANEL_MOTION = {
  initial: { opacity: 0, y: -8, scale: 0.98 },
  animate: { opacity: 1, y: 0, scale: 1, transition: { ...springs.soft, opacity: fade.in } },
  exit: { opacity: 0, scale: 0.98, transition: fade.out },
} as const;

export function CommandPalette() {
  const { palette, closePalette } = useShell();
  const root = useOverlayRoot();
  const focusReturn = useRef<FocusReturnHandle | null>(null);
  // 退场途中再按 Ctrl+K：同一个 key 会把正在退场的面板拉回来，连同上次的关键词与高亮；每次打开换 key，新面板从头挂载
  const generation = useOpenGeneration(palette.open);
  useEscapeLayer(palette.open, closePalette, { kind: "palette" });
  return (
    <>
      <FocusReturnPoint active={palette.open} handle={focusReturn} />
      {root !== null &&
        createPortal(<AnimatePresence>{palette.open && <PaletteLayer key={generation} initialQuery={palette.query} focusReturn={focusReturn} />}</AnimatePresence>, root)}
    </>
  );
}

/** 正在做启动前整合包检查的实例（多个并存时取最新开始的那个）；都不在实例列表里时为 null。 */
function checkingInstanceId(state: LauncherState): string | null {
  let picked: { id: string; startedAt: number } | null = null;
  for (const [id, check] of Object.entries(state.packChecks)) {
    if (findInstance(state, id) === undefined) continue;
    if (picked === null || check.startedAt > picked.startedAt) picked = { id, startedAt: check.startedAt };
  }
  return picked === null ? null : picked.id;
}

/**
 * 当前实例：有会话时是 focusSession 选出的那一局的实例（加载中的优先，结束、取消、诊断总能从这里做），
 * 其次是正在做启动前检查的实例（便于直接跳过或取消检查），否则是选中的实例；都不在实例列表里时为 null。
 */
export function currentInstanceId(state: LauncherState): string | null {
  const focused = focusSession(state);
  const sessionId = focused === null ? null : focused.instanceId;
  if (sessionId !== null && findInstance(state, sessionId) !== undefined) return sessionId;
  const checkingId = checkingInstanceId(state);
  if (checkingId !== null) return checkingId;
  const candidate = state.selectedInstanceId;
  return candidate !== null && findInstance(state, candidate) !== undefined ? candidate : null;
}

function PaletteLayer({ initialQuery, focusReturn }: { initialQuery: string; focusReturn: { current: FocusReturnHandle | null } }) {
  const { closePalette } = useShell();
  const chrome = useChrome();
  const present = useIsPresent();
  const panelMoves = useReducedMotionConfig() === true ? insertItemFade : PANEL_MOTION;
  // 退场的那一段沿用最后在场时的当前实例：刚执行的动作（结束游戏、取消启动）可能让它在 null 与某个实例之间换了，
  // 换了就会把淡出中的面板整块重挂，冻结的条目与列表滚动位置都丢掉。那个实例在退场途中没了（被删、改名）时只能跟着换
  const liveId = useLauncherSelector(currentInstanceId);
  const lastId = useRef(liveId);
  useLayoutEffect(() => {
    if (present) lastId.current = liveId;
  });
  const keptId = lastId.current;
  const keptAlive = useLauncherSelector((s) => keptId === null || findInstance(s, keptId) !== undefined);
  const currentId = !present && keptAlive ? keptId : liveId;
  const panelRef = useRef<HTMLDivElement>(null);
  const [query, setQuery] = useState(initialQuery);
  useFocusTrap(panelRef, present);

  const execute = (entry: PaletteEntry) => {
    if (entry.navigates && focusReturn.current !== null) focusReturn.current.skip();
    flushSync(() => closePalette());
    entry.run();
    if (entry.navigates) chrome.focusContent();
  };

  const body = (entry: LaunchEntry | null) => <PaletteBody query={query} onQuery={setQuery} current={entry} onExecute={execute} />;
  return (
    <div className={styles.layer} data-exiting={!present || undefined}>
      <motion.div className={styles.scrim} initial={{ opacity: 0 }} animate={{ opacity: 1, transition: fade.in }} exit={{ opacity: 0, transition: fade.out }} onClick={() => closePalette()} />
      <motion.div
        ref={panelRef}
        className={styles.panel}
        role="dialog"
        aria-modal="true"
        aria-label={PALETTE_COPY.label}
        {...panelMoves}
      >
        {currentId === null ? body(null) : <WithLaunch key={currentId} id={currentId}>{body}</WithLaunch>}
      </motion.div>
    </div>
  );
}

function WithLaunch({ id, children }: { id: string; children: (entry: LaunchEntry) => ReactNode }) {
  return children(useLaunch(id));
}

/** 当前实例的启动类操作；视图里没有可做的启动动作（安装中，或存档备份、恢复进行中不能启动）时为空数组。 */
export function currentInstanceEntries(entry: LaunchEntry): PaletteEntry[] {
  const name = entry.instance.name;
  const base = { group: "action" as const, instance: null, hint: name, keywords: [entry.instance.id, "launch", "qidong", "qd"], lastPlayedAt: null };
  switch (entry.view.kind) {
    case "ready":
    case "stopped":
    case "failed":
      if (entry.blocked !== null) return [];
      return [{ ...base, id: "current:launch", label: LAUNCH_COPY.group(name), hint: PALETTE_COPY.currentHint, icon: "play", navigates: false, run: entry.launch }];
    case "checking":
      return [
        {
          ...base,
          id: "current:skip-check",
          label: PACK_CHECK_COPY.skipInstance(name),
          hint: PACK_CHECK_COPY.shortStatus,
          icon: "play",
          keywords: [entry.instance.id, "skip", "tiaoguo", "tg", "launch", "qidong", "qd"],
          navigates: false,
          run: entry.skipCheck,
        },
        {
          ...base,
          id: "current:cancel-check",
          label: PACK_CHECK_COPY.cancelInstance(name),
          hint: PACK_CHECK_COPY.shortStatus,
          icon: "x",
          keywords: [entry.instance.id, "cancel", "quxiao", "qx", "check", "jiancha", "jc"],
          navigates: false,
          run: entry.cancelCheck,
        },
      ];
    case "broken": {
      if (entry.repairBlocked !== null) return [];
      const action = brokenAction(entry.view);
      return [{ ...base, id: "current:repair", label: action.label, icon: action.icon, navigates: entry.view.reimport, run: entry.launch }];
    }
    case "loading":
      return [{ ...base, id: "current:cancel", label: PALETTE_COPY.cancelLaunch, icon: "x", keywords: ["cancel", "quxiao"], navigates: false, run: entry.cancel }];
    case "running":
      return [{ ...base, id: "current:stop", label: PALETTE_COPY.stopGame, icon: "stop", keywords: ["stop", "kill", "jieshu"], navigates: false, run: entry.stop }];
    case "crashed":
      return [{ ...base, id: "current:crash", label: PALETTE_COPY.viewCrash, icon: "bug", keywords: ["crash", "bengkui"], navigates: true, run: entry.openCrash }];
    case "installing":
      return [];
  }
}

function instanceHint(inst: InstanceSummary): string | null {
  if (inst.mcVersion === null) return null;
  return inst.loader === "vanilla" ? inst.mcVersion : `${inst.mcVersion} · ${LOADER_NAME[inst.loader]}`;
}

/**
 * 能出现在命令面板里的插件：本构建没有插件系统时不请求概览。读取失败经外层统一错误处理报告，
 * 重读失败时沿用上一次读到的概览，从没读到过就不列插件命令。
 */
function useRunnablePlugins(): PluginSummaryDto[] {
  const overview = usePluginOverview(pluginsAvailable(buildInfo()));
  const run = useRunner();
  const error = overview.status === "error" ? overview.error : null;
  useEffect(() => {
    if (error !== null) void run(() => Promise.reject(error), PALETTE_COPY.pluginsUnreadable);
  }, [error, run]);
  return runnablePlugins(overview.data === undefined ? null : overview.data);
}

/** 由宿主生成的插件调用失败种类：这些失败的正文不含不受信任的插件脚本异常文本。 */
const HOST_CALL_FAILURES: ReadonlySet<string> = new Set(["timeout", "memory", "crashed", "cancelled"]);

/**
 * 插件命令执行失败的通知正文：脚本异常的正文来自不受信任的插件代码，不原样写进不自动消失的错误通知，
 * 避免无通知权限的插件借抛异常绕过文字过滤与权限限制；仅在后端明确标出由宿主生成的失败种类时沿用原文。
 */
function pluginCommandErrorBody(error: unknown): string {
  if (isIpcError(error) && error.code === "plugin_call_failed") {
    const detail = typeof error.detail === "object" && error.detail !== null ? (error.detail as Record<string, unknown>) : null;
    const failure = detail === null ? undefined : detail.failure;
    if (typeof failure !== "string" || !HOST_CALL_FAILURES.has(failure)) return PALETTE_COPY.pluginCrashed;
  }
  return describeError(error);
}

/** 确认框里的完整网址：单独成行、在任意位置折行，长网址不被截断。 */
function UrlConfirmBody({ url }: { url: string }) {
  return (
    <>
      {PLUGIN_COPY.urlConfirmBody}
      <span className={styles.confirmUrl}>{url}</span>
    </>
  );
}

function usePaletteEntries(query: string, current: LaunchEntry | null): PaletteEntry[] {
  const instances = useLauncherSelector((s) => s.instances);
  const accounts = useLauncherSelector((s) => s.accounts);
  const me = useLauncherSelector(activeAccount);
  const microsoftUnavailable = useLauncherSelector(microsoftLoginUnavailable);
  const actions = useLauncherActions();
  const { go, route: here } = useNav();
  const chrome = useChrome();
  const { openCreateInstance, pickFile, confirm } = useShell();
  const online = useOnline();
  const { resolvedMode, setAppearance } = useAppearance();
  const run = useRunner();
  const switchAccount = useSwitchAccount();
  const plugins = useRunnablePlugins();

  const entries: PaletteEntry[] = [];
  // 已经在那一页：不压历史，把内容区滚回顶部，与侧栏点当前项一致；否则面板收起后什么都不发生
  const goTo = (route: Route) => () => (sameRoute(here, route) ? chrome.scrollContentToTop() : go(route));
  // 带代码的命令交给插件运行时；纯声明的命令只打开清单写定的网址，先让用户确认完整网址，后端再核对 https 与授权
  const runPluginCommand = async (plugin: PluginSummaryDto, command: PluginCommandDto) => {
    const failed = PLUGIN_COPY.commandFailed(plugin.name);
    const url = command.open_url;
    if (url === null) {
      try {
        await runCommand(plugin.id, command.id);
      } catch (error) {
        if (isCancelled(error)) {
          console.info(`${failed}：已取消`);
          return;
        }
        console.error(failed, error);
        actions.toast("error", failed, pluginCommandErrorBody(error));
      }
      return;
    }
    const ok = await confirm({ title: PLUGIN_COPY.urlConfirmTitle(plugin.name), body: <UrlConfirmBody url={url} />, confirmLabel: PLUGIN_COPY.urlConfirmAction });
    if (ok) await run(() => openUrl(plugin.id, url), failed);
  };

  for (const inst of instances) {
    if (inst.placeholder) continue;
    const isCurrent = current !== null && current.instance.id === inst.id;
    const loader = recognizedLoader(inst);
    entries.push({
      id: `instance:${inst.id}`,
      group: "instance",
      label: inst.name,
      keywords: [inst.id, ...(inst.mcVersion === null ? [] : [inst.mcVersion]), ...(loader === null ? [] : [loader, LOADER_NAME[loader]])],
      lastPlayedAt: inst.lastPlayedAt,
      icon: null,
      instance: inst,
      hint: isCurrent ? PALETTE_COPY.currentHint : instanceHint(inst),
      navigates: true,
      run: goTo({ page: "instance", id: inst.id, tab: "overview" }),
    });
  }

  for (const page of JUMP_PAGES) {
    // 关键词匹配同分时按构造顺序排列，让具体页签排在资源库总入口前面。
    if (page === "resources") {
      for (const tab of RESOURCE_HUB_TABS) {
        entries.push({
          id: `jump:resources:${tab}`,
          group: "jump",
          label: PALETTE_COPY.resourceTabs[tab],
          keywords: TAB_KEYWORDS[tab],
          lastPlayedAt: null,
          icon: "image",
          instance: null,
          hint: PAGE_LABEL.resources,
          navigates: true,
          run: goTo({ page, tab }),
        });
      }
    }
    entries.push({ id: `jump:${page}`, group: "jump", label: PAGE_LABEL[page], keywords: PAGE_KEYWORDS[page], lastPlayedAt: null, icon: "arrow-right", instance: null, hint: null, navigates: true, run: goTo({ page }) });
  }
  for (const section of SETTINGS_SECTIONS) {
    // 不含插件系统的构建（测试版、正式版）没有「插件」分区
    if (section === "plugins" && !pluginsAvailable(buildInfo())) continue;
    entries.push({
      id: `jump:settings:${section}`,
      group: "jump",
      label: PALETTE_COPY.settingsSection(SETTINGS_SECTION_LABEL[section]),
      keywords: SECTION_KEYWORDS[section],
      lastPlayedAt: null,
      icon: "settings",
      instance: null,
      hint: null,
      navigates: true,
      run: goTo({ page: "settings", section }),
    });
  }

  entries.push({
    id: "action:create",
    group: "action",
    label: PALETTE_COPY.createInstance,
    keywords: ["new", "create", "instance", "xinjian", "xj"],
    lastPlayedAt: null,
    icon: "plus",
    instance: null,
    hint: "Ctrl+N",
    navigates: false,
    run: () => openCreateInstance(),
  });
  entries.push({
    id: "action:import-modpack",
    group: "action",
    label: PALETTE_COPY.importModpack,
    keywords: ACTION_KEYWORDS.importModpack,
    lastPlayedAt: null,
    icon: "folder-open",
    instance: null,
    hint: null,
    navigates: false,
    run: () => void run(async () => {
      const path = await pickFile("modpack");
      if (path === null) return;
      go({ page: "discover", kind: "modpack", importFile: path });
      chrome.focusContent();
    }, PALETTE_COPY.pickModpackFailed),
  });
  entries.push({
    id: "action:subscribe-modpack",
    group: "action",
    label: PALETTE_COPY.subscribeModpack,
    keywords: ACTION_KEYWORDS.subscribeModpack,
    lastPlayedAt: null,
    icon: "link",
    instance: null,
    hint: null,
    navigates: true,
    run: goTo({ page: "library", subscribe: "" }),
  });
  if (online && me !== null && canChangeSkin(me)) {
    entries.push({
      id: "action:change-skin",
      group: "action",
      label: PALETTE_COPY.changeSkin,
      keywords: ACTION_KEYWORDS.changeSkin,
      lastPlayedAt: null,
      icon: "image",
      instance: null,
      hint: me.name,
      navigates: true,
      run: () => {
        requestOpenSkinDialog(me.uuid);
        if (here.page !== "accounts") go({ page: "accounts" });
      },
    });
  }
  // 按画出来的明暗换到另一档：跟随系统时也是换成与眼前相反的那一档，此后不再跟随系统
  const night = resolvedMode === "night";
  entries.push({
    id: "action:mode",
    group: "action",
    label: night ? PALETTE_COPY.toDay : PALETTE_COPY.toNight,
    keywords: ["theme", "dark", "light", "night", "day", "yeying", "riying", "zhuti"],
    lastPlayedAt: null,
    icon: night ? "sun" : "moon",
    instance: null,
    hint: PALETTE_COPY.modeHint,
    navigates: false,
    run: () => void run(() => setAppearance({ mode: night ? "day" : "night" }), SHELL_ACTION_ERROR.appearance),
  });
  if (current !== null) entries.push(...currentInstanceEntries(current));
  entries.push({
    id: "action:game-dir",
    group: "action",
    label: PALETTE_COPY.openGameDir,
    keywords: ["folder", "directory", ".minecraft", "mulu"],
    lastPlayedAt: null,
    icon: "folder-open",
    instance: null,
    hint: null,
    navigates: false,
    run: () => void run(() => actions.openFolder("game_dir"), ACTION_ERROR.openFolder),
  });

  // 插件名同时作提示与关键词：搜插件名能找到它的全部命令
  for (const plugin of plugins) {
    for (const command of plugin.commands) {
      entries.push({
        id: `plugin:${plugin.id}:${command.id}`,
        group: "plugin",
        label: command.title,
        keywords: [...command.keywords, plugin.name],
        lastPlayedAt: null,
        icon: "layers",
        instance: null,
        hint: plugin.name,
        navigates: false,
        run: () => void runPluginCommand(plugin, command),
      });
    }
  }

  for (const account of accounts) {
    if (me !== null && account.uuid === me.uuid) continue;
    entries.push({
      id: `account:${account.uuid}`,
      group: "account",
      label: PALETTE_COPY.switchAccount(account.name),
      keywords: [account.name, "switch", "account", "qiehuan"],
      lastPlayedAt: null,
      icon: "user",
      instance: null,
      hint: accountKindLabel(account.kind, account.authServer),
      navigates: false,
      run: () => switchAccount(account),
    });
  }
  entries.push({
    id: "account:add-microsoft",
    group: "account",
    label: PALETTE_COPY.addMicrosoft,
    keywords: ["microsoft", "login", "weiruan", "wr"],
    lastPlayedAt: null,
    icon: "shield",
    instance: null,
    hint: microsoftUnavailable ? MSA_CLIENT_ID_MISSING.reason : null,
    navigates: true,
    // 没有 client_id 时登录必然失败，直接去填它的地方
    run: microsoftUnavailable
      ? goTo({ page: "settings", section: "general" })
      : () => {
          go({ page: "accounts" });
          void run(() => actions.openLogin("microsoft"), ACTION_ERROR.microsoftLogin);
        },
  });
  entries.push({
    id: "account:add-offline",
    group: "account",
    label: PALETTE_COPY.addOffline,
    keywords: ["offline", "lixian", "lx"],
    lastPlayedAt: null,
    icon: "user",
    instance: null,
    hint: null,
    navigates: true,
    run: () => {
      go({ page: "accounts" });
      void run(() => actions.openLogin("offline"), ACTION_ERROR.addOffline);
    },
  });

  const q = query.trim();
  if (normalizeQuery(q) !== "") {
    entries.push({
      id: "resource:discover",
      group: "resource",
      label: PALETTE_COPY.searchDiscover(q),
      keywords: [],
      lastPlayedAt: null,
      icon: "compass",
      instance: null,
      hint: null,
      navigates: true,
      run: goTo({ page: "discover", query: q }),
    });
  } else {
    const total = entries.filter((entry) => entry.group === "instance").length;
    if (total > RECENT_INSTANCE_LIMIT) {
      entries.push({
        id: "library:all",
        group: "instance",
        label: PALETTE_COPY.viewAllInstances(total),
        keywords: [],
        lastPlayedAt: null,
        viewAll: true,
        icon: "arrow-right",
        instance: null,
        hint: null,
        navigates: true,
        run: goTo({ page: "library" }),
      });
    }
  }
  return entries;
}

interface PaletteBodyProps {
  query: string;
  onQuery(query: string): void;
  current: LaunchEntry | null;
  onExecute(entry: PaletteEntry): void;
}

function PaletteBody({ query, onQuery, current, onExecute }: PaletteBodyProps) {
  const base = useId();
  const listId = `${base}-list`;
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  // 结果列表与每一组各自让位：组里插进、拿掉一行时同组下面的行滑开，组变高变矮时后面的组滑开
  const listFlow = useReflow<HTMLDivElement>();
  const groupFlow = useReflow<HTMLDivElement>();
  const attachList = useCallback(
    (el: HTMLDivElement | null) => {
      listRef.current = el;
      const stop = listFlow(el);
      return () => {
        listRef.current = null;
        if (typeof stop === "function") stop();
      };
    },
    [listFlow],
  );
  const present = useIsPresent();
  const live = rankPalette(query, usePaletteEntries(query, current));
  // 退场的那一段不再跟着状态重算：刚执行的动作（切换账户、启动）此刻已改了状态，淡出中的条目不该换字、换位。
  // 快照在提交之后才记：并发渲染里被丢弃的那次渲染不会成为冻结的样子
  const committed = useRef(live);
  useLayoutEffect(() => {
    if (present) committed.current = live;
  });
  const sections = present ? live : committed.current;
  const flat = sections.flatMap((s) => s.items);
  // 高亮记的是条目：面板开着时后台插进新条目（数据晚到、占位实例转正），高亮留在原来那一条上，不按下标落到别的条目。
  // 那一条不在了才按它最后所在的下标落位；id 为 null 表示「第一项」（刚打开、刚改了查询）
  const [highlight, setHighlight] = useState<{ id: string | null; index: number }>({ id: null, index: 0 });
  const kept = highlight.id === null ? -1 : flat.findIndex((entry) => entry.id === highlight.id);
  if (kept >= 0 && kept !== highlight.index) setHighlight({ id: highlight.id, index: kept });
  const active = flat.length === 0 ? -1 : kept >= 0 ? kept : Math.min(highlight.index, flat.length - 1);
  const highlightAt = (index: number) => {
    const entry = flat[index];
    setHighlight(entry === undefined ? { id: null, index: 0 } : { id: entry.id, index });
  };
  const optionId = (i: number) => `${base}-opt-${i}`;

  // 只在挂载时聚焦一次。退场中挂上的面板不拿焦点：执行导航时焦点已交给内容区，退场途中万一重挂也不能把它抢回来
  useLayoutEffect(() => {
    if (present) inputRef.current?.focus();
  }, []);

  // 高亮项滚进可见区：只在越出上下边缘时最小幅度滚动。只在高亮项或查询变了时量：
  // 后台数据更新这类重渲染不量布局，也不把用户正在滚轮翻看的列表拽回高亮项
  useLayoutEffect(() => {
    const list = listRef.current;
    if (list === null || active < 0) return;
    const option = list.querySelector<HTMLElement>(`[data-index="${active}"]`);
    if (option === null) return;
    if (option.offsetTop < list.scrollTop) list.scrollTop = option.offsetTop;
    else if (option.offsetTop + option.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = option.offsetTop + option.offsetHeight - list.clientHeight;
  }, [active, query]);

  // 上一次提交时的查询与条目：这一次的增删是键入过滤带来的，还是后台数据带来的，靠它分辨
  const shownRows = useRef<{ query: string; groups: ReadonlySet<PaletteGroup>; ids: ReadonlySet<string> } | null>(null);
  useLayoutEffect(() => {
    const last = shownRows.current;
    shownRows.current = { query, groups: new Set(sections.map((section) => section.group)), ids: new Set(flat.map((entry) => entry.id)) };
    const list = listRef.current;
    // 刚挂上：跟着面板一起入场
    if (last === null || list === null) return;
    if (last.query !== query) {
      // 键入过滤：结果整批换上，一行行滑过去结果就跟不上手。让位在这次提交之后才读位置，
      // 暂停开关在这里开了又关：开关的增删让列表与各组这一趟只记下新位置，之后后台数据带来的增删照常滑
      const flows = [list, ...list.children];
      for (const flow of flows) flow.setAttribute(REFLOW_PAUSED_ATTR, "");
      for (const flow of flows) flow.removeAttribute(REFLOW_PAUSED_ATTR);
      return;
    }
    // 后台数据插进来的条目淡入，整组后到的整组淡入；被挤开的由让位滑开
    let index = 0;
    sections.forEach((section, s) => {
      const freshGroup = !last.groups.has(section.group);
      const group = list.children[s];
      if (freshGroup && group instanceof HTMLElement) arrive(group);
      for (const entry of section.items) {
        const i = index++;
        if (freshGroup || last.ids.has(entry.id)) continue;
        const row = list.ownerDocument.getElementById(optionId(i));
        if (row !== null) arrive(row);
      }
    });
  });

  const onKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (isImeComposing(event)) return;
    switch (event.key) {
      case "ArrowDown":
      case "ArrowUp":
        event.preventDefault();
        highlightAt(moveHighlight(active, event.key === "ArrowDown" ? 1 : -1, flat.length));
        return;
      case "Enter": {
        event.preventDefault();
        const entry = flat[active];
        if (entry !== undefined) onExecute(entry);
        return;
      }
      case "Tab":
        event.preventDefault();
        return;
    }
  };

  let index = -1;
  return (
    <>
      <div className={styles.inputRow}>
        <Icon name="search" size={20} />
        <input
          ref={inputRef}
          className={styles.input}
          value={query}
          placeholder={PALETTE_COPY.placeholder}
          aria-label={PALETTE_COPY.inputLabel}
          role="combobox"
          aria-expanded="true"
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={active < 0 ? undefined : optionId(active)}
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => {
            onQuery(event.target.value);
            setHighlight({ id: null, index: 0 });
          }}
          onKeyDown={onKeyDown}
        />
        <KeyHint keys={["Esc"]} />
      </div>
      <div ref={attachList} id={listId} className={styles.list} role="listbox" aria-label={PALETTE_COPY.label}>
        {sections.map((section) => (
          <div key={section.group} ref={groupFlow} className={styles.group} role="group" aria-label={groupLabel(section.group, query)}>
            <div className={styles.groupLabel} aria-hidden="true">
              {groupLabel(section.group, query)}
            </div>
            {section.items.map((entry) => {
              index += 1;
              const i = index;
              return (
                <div
                  key={entry.id}
                  id={optionId(i)}
                  data-index={i}
                  className={styles.option}
                  role="option"
                  aria-selected={i === active}
                  data-active={i === active || undefined}
                  onMouseMove={() => {
                    if (i !== active) highlightAt(i);
                  }}
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => onExecute(entry)}
                >
                  <span className={styles.optionIcon} aria-hidden="true">
                    {entry.instance !== null ? <InstanceAvatar instance={entry.instance} size={24} /> : entry.icon !== null && <Icon name={entry.icon} size={18} />}
                  </span>
                  <span className={styles.optionLabel}>{entry.label}</span>
                  {entry.hint !== null && <span className={styles.optionHint}>{entry.hint}</span>}
                  <span className={styles.optionGo} aria-hidden="true">
                    <Icon name="arrow-right" size={16} />
                  </span>
                </div>
              );
            })}
          </div>
        ))}
      </div>
      <div className={styles.foot} aria-hidden="true">
        <span className={styles.footItem}>
          <KeyHint keys={["↑", "↓"]} />
          {PALETTE_COPY.footSelect}
        </span>
        <span className={styles.footItem}>
          <KeyHint keys={["Enter"]} />
          {PALETTE_COPY.footRun}
        </span>
        <span className={styles.footItem}>
          <KeyHint keys={["Ctrl", "K"]} />
          {PALETTE_COPY.footOpen}
        </span>
      </div>
    </>
  );
}

/** 组标题。查询为空时实例组只列最近游玩的几个，标题写明这一点，不让人以为其余实例不存在。 */
function groupLabel(group: PaletteGroup, query: string): string {
  return group === "instance" && normalizeQuery(query) === "" ? PALETTE_COPY.recentInstances : PALETTE_COPY.groups[group];
}

/** 面板开着时后到的一行或一组：原地淡入。运行环境没有 Web Animations（组件测试的 jsdom）时直接出现。 */
function arrive(el: HTMLElement): void {
  if (typeof el.animate !== "function") return;
  playTween(el, [{ opacity: 0 }, { opacity: 1 }], fade.in);
}
