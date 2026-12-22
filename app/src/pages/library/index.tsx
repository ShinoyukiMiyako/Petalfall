// 实例库：全部实例的卡片网格。页头说总数、固定数与累计时长；工具条按加载器筛选、按名称搜索、三种排序，
// 登记了不止一个游戏目录时还能切目录；有损坏实例时页头下出现修复横幅；网格末尾是新建卡（筛选或搜索时不出现）。
// 当前目录没有实例、别的目录里有版本时，空状态直接给切过去的入口。
// 卡片增删、换序、变高时其余卡片滑到新位置；一次进出或换位的卡片太多时整片淡入一次（判据见 model 的 crowdedChange），
// 减少动画时直接重排。

import { AnimatePresence, motion, useAnimate, useReducedMotionConfig, type Variants } from "framer-motion";
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../../art/Icon";
import { ACTION_ERROR, GAME_DIR_SWITCH_COPY, gameDirSwitchReason, LOADER_NAME, lockReason, REPAIR_EXIT_COPY, SLOW_LOADING_HINT } from "../../copy/flows";
import { PACK_LINK_COPY } from "../../copy/pack-follow";
import type { InstanceSummary } from "../../domain/adapt";
import { locksOf } from "../../domain/instance-locks";
import { gameDirKey, sameGameDir } from "../../domain/paths";
import { instanceNameError } from "../../domain/rules";
import { useMounted } from "../../lib/useMounted";
import { useLoadingGate, type LoadingView } from "../../lib/loading-gate";
import { fade, springs } from "../../lib/motion";
import { observeReflow, REFLOW_PAUSED_ATTR } from "../../lib/reflow";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError, gameDirDataRejectionOf } from "../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector, useNow } from "../../state/launcher";
import { useGameDirectories, type GameDirectoryDto } from "../../state/queries/catalog";
import { LAUNCHER_SETTINGS_RESOURCE, useLauncherSettingsPreview } from "../../state/queries/foreign";
import { invalidate } from "../../state/resource";
import type { PageProps } from "../../state/route";
import { activeSessions, gameDirInUse } from "../../state/selectors";
import { useUiShape } from "../../state/ui-shape";
import { Appear } from "../../ui/Appear";
import { Banner, BannerSlot } from "../../ui/Banner";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { EmptyState } from "../../ui/EmptyState";
import { LabelSlot } from "../../ui/LabelSlot";
import { Loadable } from "../../ui/Loadable";
import { EntranceBlock, Page } from "../../ui/Page";
import { PageHeader } from "../../ui/PageHeader";
import { SearchInput } from "../../ui/SearchInput";
import { SegmentedControl, type SegmentOption } from "../../ui/SegmentedControl";
import { Select } from "../../ui/Select";
import { Skeleton } from "../../ui/Skeleton";
import { IMPORT_COPY } from "../discover/copy";
import { HERO_COPY } from "../instance/copy";
import { useDeleteInstance } from "../instance/delete";
import { LauncherSettingsModal, pendingIds } from "../settings/LauncherSettingsModal";
import { switchSuggestion } from "../shared/switch-suggestion";
import { isSignedSubscriptionLink } from "../shared/subscribe-signed/model";
import { SubscribeSigned } from "../shared/subscribe-signed/SubscribeSigned";
import { useSwitchDirectory } from "../shared/useSwitchDirectory";
import { LIBRARY_COPY } from "./copy";
import { ImportLauncherDialog } from "./ImportLauncherDialog";
import { SubscribeDialog } from "./SubscribeDialog";
import { CARD_COVER_HEIGHT, InstanceCard } from "./InstanceCard";
import styles from "./library.module.css";
import {
  brokenInstances,
  CREATE_CELL_KEY,
  crowdedChange,
  directoryOptions,
  FILTER_LOADERS,
  hasRepairDetails,
  isFiltered,
  loaderCounts,
  normalizedQuery,
  repairBannerTitle,
  repairDetails,
  repairSummary,
  SORT_KEYS,
  totalPlaytime,
  visibleInstances,
  type GridShape,
  type LoaderFilter,
  type SortKey,
  type UnrepairableInstance,
} from "./model";
import { useLibraryView } from "./view-state";

/** 加载中的骨架卡数：按档位铺满首屏两行。 */
const SKELETON_CARDS = { compact: 6, regular: 8, wide: 10 } as const;

/** 修复横幅等数据时的骨架：标题与说明各一行文字，按钮位与 sm 按钮同高（30）、约「立即修复」的宽。 */
const REPAIR_SKELETON = { title: 132, body: "70%", actionWidth: 76, actionHeight: 30 } as const;

const SEARCH_SHORTCUT = ["Ctrl", "F"] as const;

const NO_DIRECTORIES: readonly GameDirectoryDto[] = [];

/** 格子的退场按 AnimatePresence 的 custom 取：一次涉及太多格子（crowded）时直接撤下，由整片淡入代替逐个淡出。 */
const cellMotion: Variants = {
  hidden: { opacity: 0, scale: 0.98 },
  show: { opacity: 1, scale: 1, transition: { ...springs.settle, opacity: fade.in } },
  leave: (crowded: boolean) => (crowded ? { opacity: 0, transition: fade.none } : { opacity: 0, scale: 0.98, transition: fade.out }),
};

const cellFade: Variants = {
  hidden: { opacity: 0 },
  show: { opacity: 1, transition: fade.in },
  leave: (crowded: boolean) => ({ opacity: 0, transition: crowded ? fade.none : fade.out }),
};

export default function LibraryPage({ route }: Partial<PageProps<"library">> = {}) {
  // 只订阅实例列表、它的读取状态与固定个数：下载进度与游戏日志不让整页与每张卡跟着重渲染
  const all = useLauncherSelector((s) => s.instances);
  const slice = useLauncherSelector((s) => s.status.instances);
  const pinCount = useLauncherSelector((s) => s.sidebarPins.length);
  // 加载或运行中的各局的实例 id：只随开局与结束变
  const activeIds = useLauncherSelector((s) => activeSessions(s).map((session) => session.instanceId), shallowArrayEqual);
  const directoryBusy = useLauncherSelector(gameDirInUse);
  const actions = useLauncherActions();
  const { route: navRoute, go, replace } = useNav();
  const activeRoute = route ?? (navRoute.page === "library" ? navRoute : undefined);
  const routeSubscribe = activeRoute?.subscribe;
  const { tier, createInstance, openCreateInstance, pickFile, registerFind } = useShell();
  const run = useRunner();
  const now = useNow(30_000);
  const titleId = useId();
  const searchRef = useRef<HTMLInputElement>(null);
  const [view, setView] = useLibraryView();
  const dirs = useGameDirectories();
  const switchTo = useSwitchDirectory();
  const mounted = useMounted();
  const { shape, report } = useUiShape();
  const [rescanning, setRescanning] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [importingLauncher, setImportingLauncher] = useState(false);
  const [readingSettings, setReadingSettings] = useState(false);
  const showSettings = () => {
    invalidate(LAUNCHER_SETTINGS_RESOURCE);
    setReadingSettings(true);
  };
  // 同页打开向导再返回时，路由本身不会变化。只在向导关掉后接手一次，避免前进、后退时重开。
  useEffect(() => {
    if (activeRoute === undefined || createInstance.open || sessionStorage.getItem("petalfall:import-launcher") !== "open") return;
    sessionStorage.removeItem("petalfall:import-launcher");
    setImportingLauncher(true);
  }, [activeRoute, createInstance.open]);
  const [subscribeDialog, setSubscribeDialog] = useState<{ open: boolean; initialUrl: string | null }>(() =>
    routeSubscribe === undefined || isSignedSubscriptionLink(routeSubscribe)
      ? { open: false, initialUrl: null }
      : { open: true, initialUrl: routeSubscribe },
  );
  const [signedSubscribe, setSignedSubscribe] = useState<{ open: boolean; link: string | null }>(() =>
    routeSubscribe !== undefined && isSignedSubscriptionLink(routeSubscribe)
      ? { open: true, link: routeSubscribe }
      : { open: false, link: null },
  );
  // 路由带入待订阅链接（如窗口拖入链接）：按链接种类分流至平台订阅弹窗或签名档确认页，再用 replace 去掉参数，避免后退重开
  useEffect(() => {
    if (routeSubscribe === undefined) return;
    if (isSignedSubscriptionLink(routeSubscribe)) {
      setSubscribeDialog((prev) => (prev.open ? { ...prev, open: false } : prev));
      setSignedSubscribe({ open: true, link: routeSubscribe });
    } else {
      setSignedSubscribe((prev) => (prev.open ? { ...prev, open: false } : prev));
      setSubscribeDialog({ open: true, initialUrl: routeSubscribe });
    }
    replace({ page: "library" });
  }, [routeSubscribe, replace]);
  // 横幅上的动作回来时页面可能已经离开：卸载之后不再写状态
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  // 目录列表是缓存的，盘上的版本却可能被别的启动器改过：回到这一页时后台重读一次
  const refreshDirs = dirs.refresh;
  useEffect(() => refreshDirs(), [refreshDirs]);

  useEffect(
    () =>
      registerFind(() => {
        const input = searchRef.current;
        if (input === null) throw new Error("实例库的搜索框尚未挂载");
        input.focus();
        input.select();
      }),
    [registerFind],
  );

  const ready = slice.kind === "ready";
  // 列实例时后端因游戏目录的数据格式拒绝读写（目录被更新的版本用过，或记数据格式的文件读不懂）：换目录之前重试也读不出来，
  // 所以错误场景换成「打不开」的说法并给出换目录的出路
  const blocked = slice.kind === "error" && gameDirDataRejectionOf(slice.error) !== null;
  // 目录列表读不出时这里只是少一个切换入口，错误由设置页的游戏目录卡片原位呈现
  const knownDirs = dirs.data === undefined ? NO_DIRECTORIES : dirs.data;
  const suggestion = switchSuggestion(knownDirs);
  // 空状态的说法取决于目录列表：等它回来再定，不先闪一下「实例库还是空的」
  const awaitingDirs = ready && all.length === 0 && dirs.status === "loading";
  // 300 ms 内读到就不出骨架；骨架一旦出现至少停留一段，数据早到也等满再换成卡片
  const gate = useLoadingGate(slice.kind === "loading" || awaitingDirs);
  // 正文给出「更换游戏目录」或「切换到<目录>」时，这一屏要做的是换目录：主按钮让给它，页头的新建实例降为次按钮。
  // 目录被拒时新建实例到提交那一步也会被同一道数据格式检查拒绝。跟着正文换：骨架还在时页头仍是主按钮
  const switchFirst = gate.view === "content" && (blocked || (ready && all.length === 0 && suggestion !== null));
  const counts = useMemo(() => loaderCounts(all), [all]);
  const shown = useMemo(() => visibleInstances(all, view), [all, view]);
  const broken = useMemo(() => brokenInstances(all), [all]);
  // 改名校验要全部实例名，与状态容器发请求前校验用的是同一张列表
  const ids = useMemo(() => all.map((inst) => inst.id), [all]);
  // 补全修不好的也进横幅：它们同样启动不了，横幅的明细写明修不好的原因
  const brokenCount = broken.repairable.length + broken.unrepairable.length;
  const detailed = hasRepairDetails(broken);
  const filtered = isFiltered(view);

  // 横幅在不在：读完以后看有没有损坏实例；还在读时按上次读完时记下的。占位与真实横幅同一个 key、同一个外框，
  // 数据到了只把里面的骨架换成文字与按钮；记下有、这次却没有时整条淡出，下面由页面的让位滑上来
  const repairShown = gate.view === "content" ? brokenCount > 0 : shape.repairBanner;
  // 读完、读成功才记：读取失败时的空列表不是「没有损坏实例」
  const repairSettled = gate.view === "content" && ready ? brokenCount > 0 : null;
  useEffect(() => {
    if (repairSettled !== null) report({ repairBanner: repairSettled });
  }, [repairSettled, report]);

  // 计数没到时先占住计数槽（null）：读完那一帧六项不会一起变宽，工具条也不会因此折行
  const filterOptions: SegmentOption<LoaderFilter>[] = [
    { value: "all", label: LIBRARY_COPY.filterAll, count: ready ? all.length : null },
    ...FILTER_LOADERS.map((loader) => ({ value: loader, label: LOADER_NAME[loader], dot: loader, count: ready ? counts[loader] : null })),
  ];
  const sortOptions = SORT_KEYS.map((key) => ({ value: key, label: LIBRARY_COPY.sort[key] }));

  // 只为补全修得好的排；被基底占用、备份或改动占着的这轮也不排：补全排上也只会被 instance_busy 拒绝，留下一个失败的任务
  const repairReason = (inst: InstanceSummary) => lockReason(locksOf(inst, activeIds.includes(inst.id)).repair, "repair");
  const queueable = broken.repairable.filter((inst) => repairReason(inst) === undefined);
  const repairAll = () => {
    for (const inst of queueable) void run(() => actions.repairInstance(inst.id), ACTION_ERROR.repair);
  };
  // 读不出来的文件可能完好，占用放开或权限修好后重读一次列表，版本 JSON 就读得出来。重新扫描重读的是整张列表，不是逐个实例的批量动作，
  // 横幅里有一个读不出来的就给，不论旁边还列着什么
  const unreadable = broken.unrepairable.some((u) => u.exit.kind === "rescan");
  // 后端每扫一次都要把每个实例的设置、未完成标记、崩溃记录、工作目录读一遍，版本目录在网络盘或机械盘上时要几秒：进行中转圈并挡住
  // 重复点击，扫完结果没变时玩家也看得出扫过了。状态记在页面上：扫描期间按钮在主次位之间换位置重挂，转圈不断
  const rescan = () => {
    setRescanning(true);
    void run(() => actions.refreshInstances(), ACTION_ERROR.refreshInstances).then(() => {
      if (alive.current) setRescanning(false);
    });
  };
  const rescanButton = (variant: "secondary" | "ghost") => (
    <Button key="rescan" size="sm" variant={variant} icon="refresh" loading={rescanning} onClick={rescan}>
      {REPAIR_EXIT_COPY.rescan}
    </Button>
  );
  // 与详情页横幅的改名同一个状态容器动作、同一个失败标题与成功通知。改好后状态容器重读列表，横幅随之更新
  const rename = (id: string, to: string) => {
    setRenaming(true);
    void run(() => actions.renameInstance(id, to), ACTION_ERROR.renameInstance).then((outcome) => {
      if (outcome.ok) actions.toast("success", HERO_COPY.renamed(outcome.value));
      if (alive.current) setRenaming(false);
    });
  };
  // 只列着一个修不好的实例时，横幅按它剩下的出路给一个按钮；列着多个时删除与改名留在各自卡片的菜单与详情页上，横幅不做批量操作
  const lone = broken.repairable.length === 0 && broken.unrepairable.length === 1 ? broken.unrepairable[0] : null;
  const deleteInstance = useDeleteInstance();
  // 每种按钮各带一个 key：点了修复、修得好的转入安装后按钮位换成另一个实例的出路时整个重挂，
  // 刚按过「立即修复」的指针与键盘焦点不会原地落到一个删除按钮上
  const loneAction = ({ inst, exit }: UnrepairableInstance) => {
    switch (exit.kind) {
      case "delete":
        return (
          <Button key="delete" size="sm" variant="danger" icon="trash" disabledReason={lockReason(locksOf(inst, activeIds.includes(inst.id)).delete, "delete")} onClick={() => void deleteInstance(inst)}>
            {LIBRARY_COPY.menu.remove}
          </Button>
        );
      case "rescan":
        return rescanButton("secondary");
      case "rename": {
        // 就地改名，不带去详情页：概览一次只画一条横幅，有启动失败或上次崩溃时画的是那一条，带改名按钮的横幅不在。
        // 改不成时带原因禁用：名字校验排在锁前面，它是状态容器发请求之前先拒的，锁放开了照样改不成
        const nameError = instanceNameError(exit.to, ids, inst.id, inst.nameOnJavaPath);
        const reason = nameError !== null ? nameError : lockReason(locksOf(inst, activeIds.includes(inst.id)).rename, "rename");
        return (
          <Button key="rename" size="sm" icon="edit" loading={renaming} disabledReason={reason} onClick={() => rename(inst.id, exit.to)}>
            {REPAIR_EXIT_COPY.rename(exit.to)}
          </Button>
        );
      }
    }
  };
  // 有修得好的给修复，掺着读不出来的时重新扫描作为次一级的按钮跟在旁边；一个都修不好时按出路给，修不好的不止一个时只在
  // 有读不出来的时给重新扫描。修复与旁边的重新扫描包在同一层里：重新扫描随列表变化出现、消失时，修复按钮不重挂
  const hasRepairActions = broken.repairable.length > 0 || lone !== null || unreadable;
  const repairActions = () => {
    if (broken.repairable.length > 0) {
      return (
        <div key="repair" className={styles.repairActions}>
          <Button key="repair" size="sm" disabledReason={queueable.length === 0 ? repairReason(broken.repairable[0]) : undefined} onClick={repairAll}>
            {broken.repairable.length > 1 ? LIBRARY_COPY.repairAll : LIBRARY_COPY.repairOne}
          </Button>
          {unreadable && rescanButton("ghost")}
        </div>
      );
    }
    if (lone !== null) return loneAction(lone);
    if (unreadable) return rescanButton("secondary");
    throw new Error("修复横幅没有按钮可给，却占着按钮位");
  };

  const importModpack = () =>
    void run(async () => {
      const path = await pickFile("modpack");
      if (path !== null) go({ page: "discover", kind: "modpack", importFile: path });
    }, IMPORT_COPY.pickFailed);

  const clearFilter = () => setView({ loader: "all", query: "" });
  const switchDirectory = (dir: GameDirectoryDto) => void switchTo(dir.path, dir.name);

  const pickDirectory = knownDirs.length > 1;
  const toolSlide = { layout: "position", layoutDependency: pickDirectory, transition: { layout: springs.settle } } as const;

  // 与网格同一个加载门：网格还在等的时候这里也不先给结论（目录列表没回来时不先说「还没有实例」）。读取失败时空着。
  // compact 档右侧四个按钮占去大半行，三段写全会折出一两个字到第二行，把下面整页推低一行：这一档不写固定数
  const subtitle = () =>
    !ready ? null : all.length === 0 ? LIBRARY_COPY.subtitleEmpty : LIBRARY_COPY.subtitle(all.length, tier === "compact" ? null : pinCount, totalPlaytime(all));

  return (
    <Page aria-labelledby={titleId}>
      <PageHeader
        titleId={titleId}
        title={LIBRARY_COPY.title}
        subtitle={<SubtitleSwap view={gate.view} text={subtitle} />}
        actions={
          <>
            <Button variant="ghost" icon="link" onClick={() => setSubscribeDialog({ open: true, initialUrl: null })}>
              {PACK_LINK_COPY.entryButton}
            </Button>
            <Button variant="ghost" icon="folder-open" onClick={importModpack}>
              {LIBRARY_COPY.importModpack}
            </Button>
            <Button variant="ghost" icon="upload" onClick={() => setImportingLauncher(true)}>
              {LIBRARY_COPY.importLauncher}
            </Button>
            <Button variant={switchFirst ? "secondary" : "primary"} icon="plus" onClick={() => openCreateInstance()}>
              {LIBRARY_COPY.create}
            </Button>
          </>
        }
      />

      <EntranceBlock className={styles.toolbar}>
        <SegmentedControl value={view.loader} onChange={(loader) => setView({ loader })} options={filterOptions} size="sm" ariaLabel={LIBRARY_COPY.filterLabel} />
        {/*
         * 目录列表由外壳预取，多数时候第一帧就在；预取还没回来就进了页面、或缓存被失效后重读时，目录选择晚一个往返才插进来。
         * 工具组按带目录选择的宽度占位（样式表的 .tools），插进来、撤掉都不改变工具条折不折行，下面的横幅与网格不动。
         * 三样都是布局动画节点，依赖取「有没有目录选择」：插进来、撤掉时搜索框在组内从原位置滑到新位置。
         * 窗口缩放引起的折行不改依赖，照常直接重排
         */}
        <div className={styles.tools}>
          <motion.div {...toolSlide}>
            <SearchInput
              ref={searchRef}
              value={view.query}
              onChange={(query) => setView({ query })}
              placeholder={LIBRARY_COPY.searchPlaceholder}
              aria-label={LIBRARY_COPY.searchPlaceholder}
              shortcut={SEARCH_SHORTCUT}
              size="sm"
              className={styles.search}
            />
          </motion.div>
          {/* 撤掉时按右缘定位：组内靠右排，与排布同一个基准，退场项留在原处淡出，不叠到排序上 */}
          <AnimatePresence mode="popLayout" anchorX="right">
            {pickDirectory && (
              <motion.div key="directory" {...toolSlide} initial={mounted.current ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }} exit={{ opacity: 0, transition: fade.out }}>
                <DirectorySelect dirs={knownDirs} busy={directoryBusy} instanceCount={ready ? all.length : null} onPick={switchDirectory} />
              </motion.div>
            )}
          </AnimatePresence>
          <motion.div {...toolSlide}>
            <Select<SortKey> value={view.sort} onChange={(sort) => setView({ sort })} options={sortOptions} size="sm" ariaLabel={LIBRARY_COPY.sortLabel} className={styles.sort} />
          </motion.div>
        </div>
      </EntranceBlock>

      {/*
       * 没记过横幅时，横幅跟着内容一起出现：骨架还在停留时就插进来，会先把骨架推下去、骨架再换成卡片，连跳两次。
       * 记下有横幅时首帧就在：外框与图标照真实横幅画，文字与按钮的位置由各自的加载层占着（与网格同一个加载门，
       * 隐身期里看不见、之后显出骨架、内容到了交叉淡化），外框不因数据到达重挂
       */}
      <BannerSlot>
        {repairShown && (
          <Banner
            key="repair"
            tone="warn"
            icon="wrench"
            title={
              <Loadable view={gate.view} skeleton={<Skeleton shape="text" width={REPAIR_SKELETON.title} />}>
                {() => repairBannerTitle(broken)}
              </Loadable>
            }
            actions={
              // 全都修不好时不给修复按钮：补全一律被拒；只剩一个修不好的换成它的出路，多个时只在有读不出来的时给重新扫描。
              // 还在读时不知道，按记下的形状先占着按钮位
              gate.view === "content" && !hasRepairActions ? undefined : (
                <Loadable view={gate.view} skeleton={<Skeleton shape="block" width={REPAIR_SKELETON.actionWidth} height={REPAIR_SKELETON.actionHeight} radius="sm" />}>
                  {repairActions}
                </Loadable>
              )
            }
            details={
              gate.view === "content" &&
              detailed &&
              detailsOpen && (
                <ul key="details" className={styles.repairDetails}>
                  {repairDetails(broken).map(({ id, name, text }) => (
                    <li key={id}>
                      <span className={styles.repairName}>{name}</span>
                      <span>{text}</span>
                    </li>
                  ))}
                </ul>
              )
            }
          >
            <Loadable view={gate.view} skeleton={<Skeleton shape="text" width={REPAIR_SKELETON.body} />}>
              {() => (
                <div className={styles.repairSummary}>
                  <span>{repairSummary(broken)}</span>
                  {detailed && (
                    <Button variant="ghost" size="sm" iconRight="chevron-down" iconRightFlipped={detailsOpen} aria-expanded={detailsOpen} onClick={() => setDetailsOpen((v) => !v)}>
                      <LabelSlot
                        current={detailsOpen ? LIBRARY_COPY.hideRepairDetails : LIBRARY_COPY.showRepairDetails}
                        options={[LIBRARY_COPY.showRepairDetails, LIBRARY_COPY.hideRepairDetails]}
                      />
                    </Button>
                  )}
                </div>
              )}
            </Loadable>
          </Banner>
        )}
      </BannerSlot>

      <SettingsHint enabled={ready && all.length > 0 && gate.view === "content"} onReview={showSettings} />

      {/* 骨架与内容共用这一个一级区块：页面入场只播一次，换成内容时在块里交叉淡化，不再整块重挂、重播入场 */}
      <EntranceBlock>
        <Loadable view={gate.view} skeleton={<SkeletonGrid count={SKELETON_CARDS[tier]} />} busyLabel={LIBRARY_COPY.loadingLabel}>
          {() => (
            // 读取失败、空库与有实例三种内容互换（重试成功、建好第一个实例、删掉最后一个）时交叉淡化，不硬切；
            // 目录打不开与别的读取失败也各占一个键，重试后换了一种失败时同样交叉淡化
            <Appear>
              {slice.kind === "error" ? (
                <EmptyState
                  key={blocked ? "blocked" : "error"}
                  scene="error"
                  titleAs="h2"
                  title={blocked ? LIBRARY_COPY.blockedTitle : LIBRARY_COPY.loadErrorTitle}
                  body={describeError(slice.error)}
                  action={
                    <>
                      {blocked && (
                        <Button variant="primary" icon="switch" onClick={() => go({ page: "settings", section: "storage" })}>
                          {LIBRARY_COPY.changeGameDir}
                        </Button>
                      )}
                      <Button onClick={() => void run(() => actions.reload("instances"), ACTION_ERROR.refreshInstances)}>{LIBRARY_COPY.retry}</Button>
                      <Button variant="ghost" icon="folder" onClick={() => void run(() => actions.openFolder("game_dir"), ACTION_ERROR.openFolder)}>
                        {LIBRARY_COPY.openGameDir}
                      </Button>
                    </>
                  }
                />
              ) : all.length === 0 ? (
                <EmptyState
                  key="empty"
                  scene="sapling"
                  titleAs="h2"
                  title={suggestion === null ? LIBRARY_COPY.emptyTitle : GAME_DIR_SWITCH_COPY.emptyTitle}
                  body={suggestion === null ? LIBRARY_COPY.emptyBody : GAME_DIR_SWITCH_COPY.emptyBody(suggestion.dir.name, suggestion.versions)}
                  action={
                    <>
                      {suggestion !== null && (
                        <Button variant="primary" icon="folder-open" disabledReason={gameDirSwitchReason(directoryBusy, suggestion.dir.available)} onClick={() => switchDirectory(suggestion.dir)}>
                          {GAME_DIR_SWITCH_COPY.emptyAction(suggestion.dir.name)}
                        </Button>
                      )}
                      <Button icon="compass" onClick={() => go({ page: "discover", kind: "modpack" })}>
                        {LIBRARY_COPY.emptyAction}
                      </Button>
                    </>
                  }
                />
              ) : (
                // 网格常驻：筛到没有结果时卡片照常播退场，无结果说明在原处淡入；清除筛选时反过来
                <div key="matches" className={styles.matches}>
                  <InstanceGrid shown={shown} now={now} showCreate={!filtered} onCreate={() => openCreateInstance()} />
                  <Appear>
                    {shown.length === 0 && (
                      <EmptyState
                        key="no-match"
                        scene="telescope"
                        titleAs="h2"
                        title={LIBRARY_COPY.noMatchTitle}
                        body={noMatchBody(view.query, view.loader)}
                        action={
                          <Button icon="x" onClick={clearFilter}>
                            {LIBRARY_COPY.clearFilter}
                          </Button>
                        }
                      />
                    )}
                  </Appear>
                </div>
              )}
            </Appear>
          )}
        </Loadable>
      </EntranceBlock>
      <Appear>
        {gate.slow && (
          <p key="slow" className={styles.slowHint}>
            {SLOW_LOADING_HINT}
          </p>
        )}
      </Appear>
      {/* 弹窗经浮层根画在页面之外，放在最后：不挤占前面各区块的入场序号 */}
      <ImportLauncherDialog open={importingLauncher} onClose={() => setImportingLauncher(false)} onReadSettings={showSettings} />
      <LauncherSettingsModal open={readingSettings} onClose={() => setReadingSettings(false)} />
      <SubscribeDialog
        open={subscribeDialog.open}
        initialUrl={subscribeDialog.initialUrl}
        onClose={() => setSubscribeDialog((prev) => ({ ...prev, open: false }))}
        onSignedLink={(link) => setSignedSubscribe({ open: true, link })}
      />
      <SubscribeSigned
        open={signedSubscribe.open}
        link={signedSubscribe.link}
        onClose={() => setSignedSubscribe((prev) => ({ ...prev, open: false }))}
      />
    </Page>
  );
}

/** 选中别的目录时走切换流程，确认并切换成功之前这里仍显示原目录。 */
function DirectorySelect({ dirs, busy, instanceCount, onPick }: { dirs: readonly GameDirectoryDto[]; busy: boolean; instanceCount: number | null; onPick: (dir: GameDirectoryDto) => void }) {
  const current = dirs.find((d) => d.is_current);
  if (current === undefined) throw new Error("游戏目录列表里没有当前目录");
  const pick = (path: string) => {
    const dir = dirs.find((d) => d.path === path);
    if (dir === undefined) throw new Error(`目录 ${path} 不在游戏目录列表里`);
    onPick(dir);
  };
  return (
    <Select<string>
      value={current.path}
      onChange={pick}
      options={directoryOptions(dirs, busy, instanceCount)}
      size="sm"
      ariaLabel={LIBRARY_COPY.directoryLabel}
      className={styles.directory}
    />
  );
}

/** 忽略只影响当前目录本次会话的提示，手动读取仍可用。 */
function SettingsHint({ enabled, onReview }: { enabled: boolean; onReview: () => void }) {
  const gameDir = useLauncherSelector((s) => s.settings?.gameDir);
  const key = gameDir === undefined ? null : `petalfall:launcher-settings:${gameDirKey(gameDir)}`;
  const [dismissed, setDismissed] = useState<string | null>(null);
  const ignored = useMemo(() => key === null || key === dismissed || sessionStorage.getItem(key) !== null, [key, dismissed]);
  const check = enabled && !ignored;
  const preview = useLauncherSettingsPreview(check);
  const refresh = preview.refresh;
  // 其他启动器可以在离开实例库期间修改设置，重新进页时刷新缓存，首次读取与在途请求共用。
  useEffect(() => {
    if (check) refresh();
  }, [check, key, refresh]);
  const count = preview.status === "ready" && gameDir !== undefined && sameGameDir(preview.data.game_dir, gameDir) ? pendingIds(preview.data).length : 0;
  const dismiss = () => {
    if (key === null) throw new Error("当前游戏目录尚未加载");
    sessionStorage.setItem(key, "dismissed");
    setDismissed(key);
  };

  return (
    <Appear>
      {count > 0 && (
        <Callout
          key={key}
          tone="info"
          icon="sliders"
          fullText
          action={
            <>
              <Button size="sm" variant="ghost" onClick={onReview}>
                {LIBRARY_COPY.reviewSettings}
              </Button>
              <Button size="sm" variant="ghost" onClick={dismiss}>
                {LIBRARY_COPY.dismissSettings}
              </Button>
            </>
          }
        >
          {LIBRARY_COPY.settingsAvailable(count)}
        </Callout>
      )}
    </Appear>
  );
}

function noMatchBody(query: string, loader: LoaderFilter): string {
  const q = query.trim();
  if (normalizedQuery(q) !== "") return LIBRARY_COPY.noMatchQuery(q, loader === "all" ? null : loader);
  if (loader === "all") throw new Error("没有筛选也没有搜索时不会出现「没有符合条件的实例」");
  return LIBRARY_COPY.noMatchLoader(loader);
}

/**
 * 卡片网格。卡片增删、换序（筛选、搜索、排序）时，其余卡片由兄弟让位从原位置滑过去。卡内各行都定了高
 * （统计行只占一行、损坏原因与它同高），转损坏、修好、统计换字都不改卡高；让位按 DOM 尺寸观察，哪张卡真变了高也照样接住。
 * 不用 framer-motion 的 layout：它只在格子自己重渲染时取快照，卡片内部变高时兄弟拿不到快照；
 * 它还会把格子的尺寸变化也补间成缩放，换到行高不同的行时卡片被纵向拉扁。
 * 一次进出或换位的格子太多（crowdedChange）时整片换上：新来的直接放上、走掉的直接撤下，网格整片淡入一次，
 * 这一次提交里让位暂停，免得整片淡入的同时可见的格子还在滑。
 */
function InstanceGrid({ shown, now, showCreate, onCreate }: { shown: readonly InstanceSummary[]; now: number; showCreate: boolean; onCreate: () => void }) {
  const reduced = useReducedMotionConfig() === true;
  const variants = reduced ? cellFade : cellMotion;
  // 挂载时就在的格子跟着所在区块出现，不逐个入场。不用 AnimatePresence 的 initial={false}：
  // 它会让这些格子里之后才挂载的元素（底栏换面、当前标签）也永远跳过入场
  const mounted = useMounted();
  const shape: GridShape = { ids: shown.map((inst) => inst.id), create: showCreate };
  const committed = useRef(shape);
  const crowded = mounted.current && crowdedChange(committed.current, shape);
  const gridRef = useRef<HTMLElement | null>(null);
  const [, animateGrid] = useAnimate();
  useLayoutEffect(() => {
    committed.current = shape;
    const grid = gridRef.current;
    if (!crowded || grid === null) return;
    // 让位暂停只开这一次提交：让位在提交之后的微任务里收下这批变化（位置照记、不起动画、正在滑的直接落位），
    // 紧接着的微任务里关掉，下一次变化照常滑；开关的增删本身不起动画。不交给 React 渲染这个属性：
    // 那样要等下一次渲染才去掉，下一次变化恰好和它同一次提交时也会被当成暂停
    grid.setAttribute(REFLOW_PAUSED_ATTR, "");
    queueMicrotask(() => grid.removeAttribute(REFLOW_PAUSED_ATTR));
    // 提交时先压到 0：首帧就看不到整批格子一闪
    grid.style.opacity = "0";
    void animateGrid(grid, { opacity: [0, 1] }, fade.in);
  });
  // 回调必须稳定：每次渲染换一个会拆掉重建观察，丢掉旧位置
  const attach = useCallback((el: HTMLElement | null) => {
    gridRef.current = el;
    if (el === null) return;
    const stop = observeReflow(el);
    return () => {
      gridRef.current = null;
      stop();
    };
  }, []);
  const enter = mounted.current && !crowded ? "hidden" : false;
  return (
    <section ref={attach} className={styles.grid} aria-label={LIBRARY_COPY.gridLabel}>
      <AnimatePresence mode="popLayout" custom={crowded}>
        {shown.map((inst) => (
          <motion.div key={inst.id} className={styles.cell} variants={variants} initial={enter} animate="show" exit="leave">
            <InstanceCard inst={inst} now={now} />
          </motion.div>
        ))}
        {showCreate && (
          <motion.div key={CREATE_CELL_KEY} className={styles.cell} variants={variants} initial={enter} animate="show" exit="leave">
            <button type="button" className={styles.createTile} onClick={onCreate}>
              <span className={styles.createIcon}>
                <Icon name="plus" size={24} />
              </span>
              <span className={styles.createTitle}>{LIBRARY_COPY.createTileTitle}</span>
              <span className={styles.createBody}>{LIBRARY_COPY.createTileBody}</span>
            </button>
          </motion.div>
        )}
      </AnimatePresence>
    </section>
  );
}

/**
 * 页头副标题：骨架条与文字叠在同一格里交叉淡化。副标题在 <p> 里，用 span 版的 Loadable，与下面网格同一个加载门、
 * 同一套交叉淡化：两层都等内容画出第一帧才起步，与网格的两层同一帧开始。等待期骨架条不可见地占着这一行，
 * 骨架显出来时淡入；读到时文字淡入，显出来过的骨架条叠在下面淡出。挂载时就有的文字跟着页面入场，不另外淡入。
 * 两层叠放与根排成块都靠 .subtitleSwap 的网格：span 的根留在行内的话，退场的那一层抽不出布局。
 */
function SubtitleSwap({ view, text }: { view: LoadingView; text: () => string | null }) {
  return (
    <Loadable as="span" view={view} skeleton={<Skeleton shape="text" width={260} />} className={styles.subtitleSwap}>
      {text}
    </Loadable>
  );
}

function SkeletonGrid({ count }: { count: number }) {
  return (
    <div className={styles.grid}>
      {Array.from({ length: count }, (_, i) => (
        <SkeletonCard key={i} />
      ))}
    </div>
  );
}

/**
 * 骨架卡照真实卡片的结构排：名称、介绍、统计三行各放进真实那一行的类里，取到同样的行高与间距，
 * 换成卡片时卡高一像素不差（三行都按正文行高画时每张矮 4px，第二行起逐行累积）。
 */
function SkeletonCard() {
  return (
    <Card padding="none" clip className={styles.card}>
      <Skeleton shape="block" width="100%" height={CARD_COVER_HEIGHT} radius="xs" />
      <div className={styles.body}>
        <Skeleton shape="square" size={44} className={styles.avatar} />
        <div className={styles.name}>
          <Skeleton shape="text" width="60%" />
        </div>
        <div className={styles.meta}>
          <Skeleton shape="text" width="80%" />
        </div>
        <div className={styles.stats}>
          <Skeleton shape="text" width="70%" />
        </div>
      </div>
      <div className={styles.foot} />
    </Card>
  );
}
