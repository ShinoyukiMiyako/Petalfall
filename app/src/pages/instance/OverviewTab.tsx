// 概览：状态横幅（至多一条）→ 四格数据 →（整合包实例）整合包卡 → 存档与实例信息 → Mod 速览与资源包光影。
// 每个模块各自加载、各自出错，不互相等待。

import { AnimatePresence, motion, useIsPresent } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type Ref, type RefObject } from "react";
import { Icon } from "../../art/Icon";
import { KindTile, WorldModeTile, type WorldMode } from "../../art/illustrations/FeatureTile";
import { hueOf } from "../../art/illustrations/seed";
import {
  ACTION_ERROR,
  CRASH_COPY,
  crashCategoryLabel,
  EXTRA_LOADER_NAME,
  INSTANCE_IN_USE_COPY,
  LAUNCH_COPY,
  lockReason,
  MODPACK_REIMPORT_COPY,
  modpackLabel,
  REINSTALL_LOADER_LABEL,
  REPAIR_EXIT_COPY,
  sentence,
  TASK_STATUS_LABEL,
  taskPhaseText,
  unreadableHint,
} from "../../copy/flows";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes, formatDate, formatMemory, formatRelativeLabel, formatSpeed } from "../../domain/format";
import type { TaskPhase } from "../../domain/types";
import { canReinstallLoader, externalLoader, lostLoaderLibrary, repairExit, repairRefusal, type RepairExit } from "../../domain/rules";
import type { LaunchView } from "../../launch/launchView";
import { useLaunch } from "../../launch/useLaunch";
import { useMounted } from "../../lib/useMounted";
import { useInsertItem } from "../../lib/useInsertItem";
import { useLoadingGate } from "../../lib/loading-gate";
import { useCompletionHold, useDisplaySpeed, useFinishing } from "../../lib/progress-display";
import { fade } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { cx } from "../../lib/util";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector, useNow, useNowSince } from "../../state/launcher";
import {
  useInstanceContent,
  useInstanceMods,
  useInstanceSettings,
  type CrashReportDto,
  type InstalledMod,
  type InstanceContentDto,
  type ModUpdatesDto,
  type WorldDto,
} from "../../state/queries/instance";
import { useModpackSyncStatus } from "../../state/queries/modpack";
import { invalidate, type ResourceResult } from "../../state/resource";
import { reimportRoute, type InstanceTab } from "../../state/route";
import { activeInstallTask, launchAdmission, sameAdmission, sessionOf } from "../../state/selectors";
import { isLoadingPhase } from "../../state/session";
import { isActiveTask, isStartedTask, progressTrack } from "../../state/tasks";
import { Appear } from "../../ui/Appear";
import { Badge } from "../../ui/Badge";
import { Banner, BannerSlot } from "../../ui/Banner";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { KV } from "../../ui/KV";
import { Loadable } from "../../ui/Loadable";
import { LoaderTag } from "../../ui/LoaderTag";
import type { MenuEntry } from "../../ui/Menu";
import { MenuButton } from "../../ui/MenuButton";
import { MoreMenu } from "../../ui/MoreMenu";
import { ProgressBar } from "../../ui/ProgressBar";
import { Skeleton } from "../../ui/Skeleton";
import { SmoothPercent } from "../../ui/SmoothPercent";
import { StatGrid, StatTile } from "../../ui/StatTile";
import { Tag } from "../../ui/Tag";
import { Thumb } from "../../ui/Thumb";
import { Tooltip } from "../../ui/Tooltip";
import { AddLoaderModal, addLoaderReason } from "./AddLoaderModal";
import { ADD_LOADER_COPY } from "./add-loader-copy";
import { HERO_COPY, OVERVIEW_COPY, WORLD_BACKUP_COPY, WORLD_OPS_COPY } from "./copy";
import { DataPacksModal } from "./DataPacksModal";
import { useJavaInfo, useMemoryInfo } from "./hooks";
import styles from "./instance.module.css";
import {
  chosenRuntime,
  enterWorldBlock,
  isPendingModUpdate,
  markPackRows,
  modRows,
  modTotals,
  overviewBanner,
  packsPlaceholderRows,
  PEEK_TILE,
  peekLayout,
  peekPerRow,
  peekPlaceholder,
  playtimeNote,
  sortWorlds,
  worldName,
  worldsPlaceholder,
  WORLDS_PREVIEW,
  type EnterWorldBlock,
  type ModRow,
} from "./model";
import { ModpackSection } from "./modpack/ModpackSection";
import { brokenBlockReason, type InstanceOps } from "./ops";
import { FolderButton, loadableView, ModuleError, SlowHint, useModuleView } from "./parts";
import { RECOVER_WORLD_COPY } from "./recover-copy";
import { RecoverWorldsModal } from "./RecoverWorldsModal";
import { ShotsCard } from "./ShotsCard";
import { SIGNED_PACK_COPY } from "./signed-pack-copy";
import { useWorldOps, WorldBackupsModal, worldRef, type WorldRef } from "./WorldBackupsModal";
import { CopyWorldsModal, ImportWorldsModal, IMPORTABLE_WORLDS_RESOURCE, RenameWorldModal } from "./WorldOpsModals";
import { UpdatePreviewModal } from "./UpdatePreviewModal";

export interface OverviewTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  view: LaunchView;
  crash: ResourceResult<CrashReportDto | null>;
  /** 上次崩溃的时刻：实例列表与崩溃报告里较晚的那个，报告没到时取列表里的。 */
  crashAt: number | null;
  crashActive: boolean;
  updates: ResourceResult<ModUpdatesDto>;
  onTab(tab: InstanceTab): void;
  /** 路由要求打开整合包卡的更新记录（整合包更新、回滚完成通知的「查看」）。 */
  openModpackHistory: boolean;
  /** 已接手 openModpackHistory：页面把它从路由里去掉。 */
  onModpackHistoryOpened(): void;
}

export function OverviewTab({ inst, queryId, ops, view, crash, crashAt, crashActive, updates, onTab, openModpackHistory, onModpackHistoryOpened }: OverviewTabProps) {
  const modded = inst.loader !== "vanilla";
  const content = useInstanceContent(queryId);
  const mods = useInstanceMods(modded ? queryId : null);
  const banner = overviewBanner(view.kind, crashActive);
  const outdated = updates.status === "ready" ? updates.data.candidates.length : null;
  // 横幅出现、消失与各模块数据晚到撑高时，下面的卡片从原位置滑过去（标签面板里的栈不在页面一级，要自己挂）
  const stack = useReflow<HTMLDivElement>();
  const grid = useReflow<HTMLDivElement>();
  // 上次崩溃由列表时刻先判定：报告还在读就先画横幅（正文写正在读取），不等报告到了再插进来把下面整块推下去。
  // 报告读不到或读出来是空的时不画，与读到之前的口径一致
  const crashShown = banner === "crashed" && (crash.status === "loading" || (crash.status === "ready" && crash.data !== null));
  // 横幅画着的任务完成后先把进度推满、停一拍再走，这一拍从完成时刻算起。状态层在这次完成触发的重扫落定之前照旧按安装中派生
  // （见 RawState.landing），重扫比这一拍晚回来时横幅本来就还在；重扫在这一拍里就回来时实例已不按安装中画，横幅撑到这一拍结束。
  // 这时重扫的结论（没有横幅，或补全过仍然损坏）等这一拍走完再出；启动失败与上次崩溃照常优先
  const install = useInstallingBanner(inst.id, banner === "installing" && view.kind === "installing");
  const holdInstall = install.holding && (banner === null || banner === "broken");
  const installing = (banner === "installing" && view.kind === "installing") || holdInstall;
  // 修不好时剩下的出路：整合包没导入完的换一种横幅，其余由损坏横幅按出路给按钮
  const exit = repairExit(inst);
  // 打开更新记录只有可更新的平台整合包卡与签名档整合包卡接得住（见 ModpackSection）；其余实例直接去掉，不留在路由里
  const historyHost = (inst.modpack !== null && inst.modpack.platform !== null) || inst.signedPack === true;
  useEffect(() => {
    if (openModpackHistory && !historyHost) onModpackHistoryOpened();
    // 交回的回调每次渲染都是新的，只在要求出现或实例的整合包来源变了时判一次
  }, [openModpackHistory, historyHost]);

  return (
    <div ref={stack} className={styles.stack}>
      {/* 至多一条横幅：换成另一种时旧的淡出、新的淡入，每种各自一个 key */}
      <BannerSlot>
        {banner === "failed" && <FailedBanner key="failed" inst={inst} />}
        {crashShown && <CrashBanner key="crashed" at={crashAt} report={crash.status === "ready" ? crash.data : null} onTab={onTab} />}
        {banner === "broken" &&
          !holdInstall &&
          view.kind === "broken" &&
          (exit !== null && exit.kind === "reimport" ? (
            <ReimportBanner key="reimport" inst={inst} ops={ops} />
          ) : (
            <BrokenBanner key="broken" inst={inst} reason={view.reason} exit={exit} ops={ops} />
          ))}
        {installing && <InstallingBanner key="installing" instanceId={inst.id} held={install.held} />}
        {banner === "checking" && !holdInstall && <CheckingBanner key="checking" inst={inst} />}
      </BannerSlot>
      <StatsCard inst={inst} content={content} mods={mods} outdated={outdated} />
      {(inst.modpack !== null || inst.signedPack === true) && (
        <ModpackSection inst={inst} queryId={queryId} ops={ops} openHistory={openModpackHistory} onHistoryOpened={onModpackHistoryOpened} />
      )}
      <div ref={grid} className={styles.overviewGrid}>
        <WorldsCard inst={inst} view={view} content={content} ops={ops} />
        <InfoCard inst={inst} queryId={queryId} onTab={onTab} />
        <ModsPeekCard inst={inst} queryId={queryId} mods={mods} updates={updates} ops={ops} onTab={onTab} />
        <PacksCard inst={inst} content={content} onTab={onTab} />
      </div>
      <ShotsCard instanceId={inst.id} queryId={queryId} ops={ops} />
    </div>
  );
}

// ---------------------------------------------------------------- 横幅

function FailedBanner({ inst }: { inst: InstanceSummary }) {
  const entry = useLaunch(inst.id);
  // 横幅退场淡出的那一小段里它仍挂着、仍随启动状态重渲染，而会话可能已经不是失败态：留着最后一份失败文案画完退场。
  // 文案对象每次渲染都新建，记在 ref 里而不是 state（state 会因引用变化在渲染期反复重设）
  const last = useRef(entry.failure);
  if (entry.failure !== null) last.current = entry.failure;
  const failure = last.current;
  if (failure === null) throw new Error("启动失败横幅需要失败会话的文案");
  const secondary = failure.secondary;
  return (
    <Banner
      tone="danger"
      icon="alert"
      title={OVERVIEW_COPY.failedTitle(failure.title)}
      actions={
        <>
          <Button onClick={() => entry.fix(failure.fix.kind)}>{failure.fix.label}</Button>
          {secondary !== null && (
            <Button variant="ghost" onClick={() => entry.fix(secondary.kind)}>
              {secondary.label}
            </Button>
          )}
        </>
      }
    >
      {failure.body}
    </Banner>
  );
}

/** report 为 null：报告还在读，标题按列表里的崩溃时刻先写出来，正文先写正在读取，报告到了原位换成诊断。 */
function CrashBanner({ at, report, onTab }: { at: number | null; report: CrashReportDto | null; onTab(tab: InstanceTab): void }) {
  const now = useNow(30_000);
  // 等过报告的才让诊断正文淡入；挂载时报告就在的跟着横幅自己的入场
  const [waited, setWaited] = useState(report === null);
  if (report === null && !waited) setWaited(true);
  if (at === null) throw new Error("上次崩溃横幅需要崩溃时刻");
  const first = report === null ? undefined : report.diagnoses[0];
  const body =
    report === null
      ? OVERVIEW_COPY.crashBodyPending
      : first === undefined
        ? OVERVIEW_COPY.crashBodyNoClue
        : first.category === "manual_debug_crash"
          ? CRASH_COPY.manualNote
          : OVERVIEW_COPY.crashBody(crashCategoryLabel(first.category));
  return (
    <Banner
      tone="danger"
      icon="bug"
      title={OVERVIEW_COPY.crashTitle(formatRelativeLabel(at, now))}
      actions={<Button onClick={() => onTab("crash")}>{OVERVIEW_COPY.viewCrash}</Button>}
    >
      <motion.span key={report === null ? "pending" : "report"} initial={report !== null && waited ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
        {body}
      </motion.span>
    </Banner>
  );
}

/** exit：rules 的 repairExit，修得好为 null；整合包没导入完的由 ReimportBanner 画，不进这里。 */
function BrokenBanner({ inst, reason, exit, ops }: { inst: InstanceSummary; reason: string; exit: Exclude<RepairExit, { kind: "reimport" }> | null; ops: InstanceOps }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const [rescanning, setRescanning] = useState(false);
  const [renaming, setRenaming] = useState(false);
  // 补全修不好：不给修复按钮，正文写补全被拒的那一句，按钮照剩下的出路给。重装加载器走的也是补全，同样会被拒，所以排在它前面判
  if (exit !== null) {
    const refusal = repairRefusal(inst);
    if (refusal === null) throw new Error(`实例 ${inst.id} 补全修不好，却没有被拒的原因`);
    if (exit.kind === "rescan") {
      // 版本 JSON 读不出来时文件可能完好：放开占用或修好权限后重读列表就读得出来，不在这里引人删除（删除照旧在头图菜单与设置页）。
      // 还带着未完成标记的，重读不动标记，读得出来以后照样判成要修复，提示不能说扫描就恢复
      const rescan = () => {
        setRescanning(true);
        void run(() => actions.refreshInstances(), ACTION_ERROR.refreshInstances).then(() => setRescanning(false));
      };
      return (
        <Banner
          tone="warn"
          icon="alert"
          title={OVERVIEW_COPY.unreadableTitle}
          actions={
            <Button icon="refresh" loading={rescanning} onClick={rescan}>
              {REPAIR_EXIT_COPY.rescan}
            </Button>
          }
        >
          {OVERVIEW_COPY.unreadableBody(sentence(refusal), unreadableHint(inst.incomplete !== null))}
        </Banner>
      );
    }
    // 目录里有一份改个名就认得出的版本 JSON：改名不丢数据，排在前面；删除会把存档一起移进回收站，退到次一级的样式
    const to = exit.kind === "rename" ? exit.to : null;
    // 改名目标是后端按盘上的目录查重给的，排队中还没建出目录的新建、导入占位项它看不到：与设置页、头图的改名同一份校验，
    // 此刻改不成就带原因禁用，不让玩家点了才弹错误。名字校验的原因排在锁前面，与实例库横幅的改名一致：名字是状态容器发请求
    // 之前先拒的，锁放开了照样改不成，先说锁会让玩家白等
    const renameLock = lockReason(ops.locks.rename, "rename");
    const toError = to === null ? null : ops.nameError(to);
    const renameReason = toError !== null ? toError : renameLock;
    const rename = (name: string) => {
      setRenaming(true);
      void ops.rename(name).then(() => setRenaming(false));
    };
    return (
      <Banner
        tone="warn"
        icon="alert"
        title={OVERVIEW_COPY.unrepairableTitle}
        actions={
          <>
            {to !== null && (
              <Button icon="edit" loading={renaming} disabledReason={renameReason} onClick={() => rename(to)}>
                {REPAIR_EXIT_COPY.rename(to)}
              </Button>
            )}
            <Button variant={to === null ? "danger" : "ghost"} icon="trash" disabledReason={lockReason(ops.locks.delete, "delete")} onClick={ops.remove}>
              {HERO_COPY.delete}
            </Button>
          </>
        }
      >
        {OVERVIEW_COPY.unrepairableBody(refusal)}
      </Banner>
    );
  }
  // 原因写着要重新安装加载器时按钮照着说：普通的「修复实例」看上去又是刚失败过的那件事
  const reinstall = lostLoaderLibrary(inst) && canReinstallLoader(inst);
  return (
    <Banner
      tone="warn"
      icon="alert"
      title={OVERVIEW_COPY.brokenTitle}
      actions={
        reinstall ? (
          <Button icon="wrench" disabledReason={lockReason(ops.locks.repair, "reinstallLoader")} onClick={ops.reinstallLoader}>
            {REINSTALL_LOADER_LABEL}
          </Button>
        ) : (
          <Button icon="wrench" disabledReason={ops.repairReason} onClick={ops.repair}>
            {OVERVIEW_COPY.repair}
          </Button>
        )
      }
    >
      {reason}
    </Banner>
  );
}

/**
 * 整合包没导入完：补全补不回来，横幅改给重新导入与删除。正文是重新导入的说明，与 repairRefusal、导出移动的禁用原因同一句：
 * 损坏原因会随版本 JSON 在不在变成「缺少版本 JSON」之类，不提整合包，玩家看不出为什么叫他重新导入。
 */
function ReimportBanner({ inst, ops }: { inst: InstanceSummary; ops: InstanceOps }) {
  const { go } = useNav();
  return (
    <Banner
      tone="warn"
      icon="alert"
      title={OVERVIEW_COPY.brokenTitle}
      actions={
        <>
          <Button icon="modpack" onClick={() => go(reimportRoute(inst))}>
            {MODPACK_REIMPORT_COPY.reimport}
          </Button>
          <Button variant="danger" icon="trash" disabledReason={lockReason(ops.locks.delete, "delete")} onClick={ops.remove}>
            {MODPACK_REIMPORT_COPY.deleteInstance}
          </Button>
        </>
      }
    >
      {MODPACK_REIMPORT_COPY.note}
    </Banner>
  );
}

function CheckingBanner({ inst }: { inst: InstanceSummary }) {
  const entry = useLaunch(inst.id);
  return (
    <Banner
      tone="info"
      icon="refresh"
      title={PACK_CHECK_COPY.title}
      actions={
        <>
          <Button variant="ghost" onClick={entry.skipCheck}>
            {PACK_CHECK_COPY.skip}
          </Button>
          <Button variant="ghost" onClick={entry.cancelCheck}>
            {PACK_CHECK_COPY.cancel}
          </Button>
        </>
      }
    >
      {PACK_CHECK_COPY.checking}
    </Banner>
  );
}

/**
 * 安装横幅的收尾。横幅画着的任务完成时，进度条与百分数先推满、停一拍（lib/progress-display 的 useFinishing）再交给调用方退场，
 * 不在完成的那一刻连同进度一起撤走。完成之后调用方仍挂着横幅时（概览要等实例列表重读才知道装好了），接着画这个已完成的任务，
 * 不翻回「排队中」。横幅只认本实例写整个目录的任务（新建、导入、补全）：装 Mod、导出整合包排在补全前面时，取第一个活动任务
 * 会把它们的进度画成安装。
 * shown：调用方按自己的条件此刻要不要横幅。返回 holding（不论 shown，横幅画着的任务正在收尾）与 held（横幅没有进行中的任务时
 * 接着画的那个已完成任务）。只订阅任务的 id 与完成时刻，不随进度重渲染。
 */
export function useInstallingBanner(instanceId: string, shown: boolean): { holding: boolean; held: string | null } {
  const activeId = useLauncherSelector((s) => {
    const task = activeInstallTask(s, instanceId);
    return task === null ? null : task.id;
  });
  const [lastId, setLastId] = useState<string | null>(null);
  if (shown && activeId !== null && activeId !== lastId) setLastId(activeId);
  const finishedAt = useLauncherSelector((s) => {
    if (lastId === null) return null;
    const task = s.tasks.find((t) => t.id === lastId);
    if (task === undefined || task.status !== "done") return null;
    if (task.finishedAt === null) throw new Error(`已完成的任务 ${task.id} 没有完成时刻`);
    return task.finishedAt;
  });
  const finishing = useFinishing(lastId === null || finishedAt === null ? [] : [{ id: lastId, finishedAt }], useCompletionHold());
  const holding = lastId !== null && finishing.has(lastId);
  // 横幅撤下、收尾也过了就忘掉：之后后端单独报「安装中」（没有前端任务）时横幅照常写排队中，不拿很久以前的任务充数
  if (!shown && !holding && lastId !== null) setLastId(null);
  return { holding, held: finishedAt === null ? null : lastId };
}

/**
 * held：本实例没有进行中的写整个目录的任务时接着画的那个已完成任务（见 useInstallingBanner），按进行中、满格画。
 * 装 Mod、导出整合包不算：它们排在补全前面时，取第一个活动任务会把它们的标题与进度画成安装。
 */
export function InstallingBanner({ instanceId, held }: { instanceId: string; held: string | null }) {
  const { go } = useNav();
  // 退场中的这一条，props 停在撤下之前的那次渲染。减少动画时没有收尾那一拍，那次的 held 还是空的，任务一完成本实例又没有
  // 进行中的任务了，淡出的这一下会翻成排队中、进度回 0：所以记住自己画过的任务，退场时它完成了就接着按满格画它。
  // 在场时不用它：退场途中被叫回来（同一个 key 复用的是这一份）而没有任务时照常写排队中，不拿撤下之前的任务充数
  const present = useIsPresent();
  const [seen, setSeen] = useState<string | null>(null);
  // 进度每个任务约 100 ms 一次：横幅自己订阅本实例写整个目录的任务，页面拿到的启动视图里的任务进度可能是旧的
  const task = useLauncherSelector((s) => {
    const active = activeInstallTask(s, instanceId);
    if (active !== null) return active;
    const id = held !== null ? held : present ? null : seen;
    if (id === null) return null;
    const done = s.tasks.find((t) => t.id === id);
    return done === undefined || done.status !== "done" ? null : done;
  });
  if (task !== null && isActiveTask(task) && task.id !== seen) setSeen(task.id);
  const finished = task !== null && task.status === "done";
  const running = task !== null && (isStartedTask(task) || finished);
  const paused = task !== null && task.status === "paused";
  // 完成时后端把速度归零：收尾那一拍接着显示完成前的速度，进度推满的同时文字不跳成 0
  const lastSpeed = useRef(0);
  if (task !== null && task.status === "running") lastSpeed.current = task.speedBps;
  const title = task === null ? OVERVIEW_COPY.queuedTitle : task.title;
  const track = task === null ? undefined : progressTrack(task);
  const progress = finished ? 1 : running ? task.progress : 0;
  return (
    <Banner tone="info" icon="download" title={title} actions={<Button variant="ghost" onClick={() => go({ page: "tasks" })}>{OVERVIEW_COPY.viewTasks}</Button>}>
      <div className={styles.bannerProgress}>
        {/* 排队可能很久：静态空轨道，不放常驻的不定进度动画 */}
        <ProgressBar value={progress} tone={paused ? "warn" : "info"} size="sm" track={track} label={title} />
        <span className={styles.num}>
          {running && track !== undefined ? (
            <>
              {/* 百分数与进度条同一份平滑（同一个 track） */}
              <SmoothPercent value={progress} track={track} />
              <InstallTail speedBps={finished ? lastSpeed.current : task.speedBps} paused={paused} totalBytes={task.totalBytes} phase={task.phase} />
            </>
          ) : (
            OVERVIEW_COPY.queuedBody
          )}
        </span>
      </div>
    </Banner>
  );
}

/**
 * 安装横幅百分数后面的那段：速度与总量，分步的任务写当前步骤与速度。速度按固定间隔换字、带平滑，不随每 100 ms 的上报跳
 * （lib/progress-display 的 useDisplaySpeed）。节拍放在这一小段里：定时器到点补字时只重画这段文字，整条横幅不跟着重渲染。
 */
/** 暂停着时速度那一格写「已暂停」：没有速度可言。 */
function InstallTail({ speedBps, paused, totalBytes, phase }: { speedBps: number; paused: boolean; totalBytes: number | null; phase: TaskPhase | null }) {
  const shown = formatSpeed(useDisplaySpeed(speedBps));
  const speed = paused ? TASK_STATUS_LABEL.paused : shown;
  return phase === null
    ? OVERVIEW_COPY.installProgressTail(speed, totalBytes === null ? null : formatBytes(totalBytes))
    : OVERVIEW_COPY.installStepProgressTail(taskPhaseText(phase, "long"), speed);
}

// ---------------------------------------------------------------- 四格数据

function PlaytimeTile({ minutes, lastPlayedAt, createdAt, now }: { minutes: number; lastPlayedAt: number | null; createdAt: number | null; now: number }) {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  const note = playtimeNote({ playtimeMin: minutes, lastPlayedAt, createdAt }, now);
  return (
    <StatTile
      icon="clock"
      label={OVERVIEW_COPY.statPlaytime}
      value={String(hours > 0 ? hours : rest)}
      unit={hours > 0 ? OVERVIEW_COPY.hoursUnit(rest) : OVERVIEW_COPY.minutesUnit}
      delta={note === null ? undefined : { direction: "flat", text: note }}
    />
  );
}

function StatsCard({
  inst,
  content,
  mods,
  outdated,
}: {
  inst: InstanceSummary;
  content: ResourceResult<InstanceContentDto>;
  mods: ResourceResult<InstalledMod[]>;
  outdated: number | null;
}) {
  const now = useNowSince(inst.lastPlayedAt, 30_000);
  // 列表扫完就与 Mod 速览用同一个总数，不让两处一个写 12 个、一个写「尚未安装任何 Mod」
  const modTotal = mods.status === "ready" ? modTotals(inst, mods.data.length).total : inst.modCount;
  const modded = inst.loader !== "vanilla";
  const worlds = useModuleView(content);
  const worldsBytes = content.status === "ready" ? content.data.worlds.reduce((sum, w) => sum + w.size_bytes, 0) : 0;
  // 四格里只写得下「无法读取」，原因放在格子下面；一张卡片只留一条提示
  const notices = [
    ...(inst.playError === null ? [] : [OVERVIEW_COPY.playError(inst.playError)]),
    ...(inst.dirError === null ? [] : [OVERVIEW_COPY.dirError(inst.dirError)]),
  ];

  const modDelta = !modded
    ? { direction: "flat" as const, text: OVERVIEW_COPY.modsVanilla }
    : outdated === null
      ? undefined
      : outdated > 0
        ? { direction: "up" as const, tone: "positive" as const, text: OVERVIEW_COPY.modsOutdated(outdated) }
        : { direction: "flat" as const, text: OVERVIEW_COPY.modsLatest };

  return (
    <Card>
      <StatGrid columns={4}>
        {inst.playtimeMin === null ? (
          <StatTile icon="clock" label={OVERVIEW_COPY.statPlaytime} kind="text" value={OVERVIEW_COPY.playUnknown} />
        ) : (
          <PlaytimeTile minutes={inst.playtimeMin} lastPlayedAt={inst.lastPlayedAt} createdAt={inst.createdAt} now={now} />
        )}
        {inst.playError !== null ? (
          <StatTile icon="calendar" label={OVERVIEW_COPY.statLastPlayed} kind="text" value={OVERVIEW_COPY.playUnknown} />
        ) : (
          <StatTile
            icon="calendar"
            label={OVERVIEW_COPY.statLastPlayed}
            kind="text"
            value={inst.lastPlayedAt === null ? OVERVIEW_COPY.never : formatRelativeLabel(inst.lastPlayedAt, now)}
            delta={{ direction: "flat", text: inst.lastPlayedAt === null ? OVERVIEW_COPY.rememberOnLaunch : formatDate(inst.lastPlayedAt) }}
          />
        )}
        {modTotal === null ? (
          <StatTile icon="box" label={OVERVIEW_COPY.statMods} kind="text" value={OVERVIEW_COPY.modsUnknown} />
        ) : (
          <StatTile icon="box" label={OVERVIEW_COPY.statMods} value={String(modTotal)} unit={OVERVIEW_COPY.modsUnit} delta={modDelta} />
        )}
        {/* 存档格：读到之前骨架照常占着格子，读到后骨架淡出、数字淡入，叠在同一格里交接 */}
        <Loadable
          view={loadableView(worlds.view)}
          skeleton={
            <div className={styles.statSkeleton}>
              <Skeleton shape="text" lines={3} />
            </div>
          }
        >
          {() => {
            if (content.status === "loading") throw new Error("加载门已放行，存档查询却还在加载");
            if (content.status === "error") return <StatTile icon="globe" label={OVERVIEW_COPY.statWorlds} kind="text" value={OVERVIEW_COPY.worldsError} />;
            return (
              <StatTile
                icon="globe"
                label={OVERVIEW_COPY.statWorlds}
                value={String(content.data.worlds.length)}
                unit={OVERVIEW_COPY.worldsUnit}
                delta={{ direction: "flat", text: content.data.worlds.length > 0 ? OVERVIEW_COPY.worldsSize(worldsBytes) : OVERVIEW_COPY.worldsNone }}
              />
            );
          }}
        </Loadable>
      </StatGrid>
      {notices.length > 0 && (
        <Callout tone="warn" className={styles.statsNotice}>
          {notices.map((notice) => (
            <div key={notice}>{notice}</div>
          ))}
        </Callout>
      )}
    </Card>
  );
}

// ---------------------------------------------------------------- 存档

/**
 * 「进入」的禁用原因。仍在安装、要先修复，以及带对象的结论（被当作基底、依赖的实例正忙、准入规则）与启动入口说同一句。
 * 要先修复只给修得好的实例：整合包没导入完、补全修不好的经 brokenBlockReason 换成各自的说法。
 */
function enterWorldReason(inst: InstanceSummary, block: EnterWorldBlock): string {
  if (block === "checking") return PACK_CHECK_COPY.busyReason;
  if (block === "installing") return LAUNCH_COPY.stillInstalling;
  if (block === "broken") return brokenBlockReason(inst, LAUNCH_COPY.needsRepair);
  if (typeof block === "string") return OVERVIEW_COPY.enterWorldBlocked[block];
  if (block.kind === "inherited") return INSTANCE_IN_USE_COPY.launch(block.usedBy);
  if (block.kind === "base_busy") return LAUNCH_COPY.baseBusy(block.base, block.activity);
  return LAUNCH_COPY.admission(block);
}

const MODE_TILE: Readonly<Record<keyof typeof OVERVIEW_COPY.mode, WorldMode | null>> = {
  survival: "survival",
  creative: "creative",
  adventure: "adventure",
  hardcore: "hardcore",
  spectator: null,
};

function WorldsCard({ inst, view, content, ops }: { inst: InstanceSummary; view: LaunchView; content: ResourceResult<InstanceContentDto>; ops: InstanceOps }) {
  const now = useNow(30_000);
  // 不经 useLaunch：它按片订阅的启动视图随下载进度变，页面传进来的 view 只在阶段变化时变，存档行用它就够了
  const actions = useLauncherActions();
  const run = useRunner();
  // 直达按世界文件夹名：level.dat 里的世界名可以重名，也可以和文件夹名不同
  const enter = (dirName: string) => void run(() => actions.quickPlay(inst.id, { kind: "singleplayer", world_dir_name: dirName }), ACTION_ERROR.launch(inst.name));
  const [expanded, setExpanded] = useState(false);
  const worldOps = useWorldOps(inst, ops);
  const { pickFile, pickFolder } = useShell();
  // 页面的启动视图只在就绪时带着准入，失败、已结束的会话视图没有：单独订阅一份，别的局阶段推进时结果不变就不重渲染
  const admission = useLauncherSelector((s) => launchAdmission(s, inst), sameAdmission);
  // 已结束的会话仍可能占着页面视图，整合包预检、自动对齐和直达目标按当前状态订阅。
  const preflight = useLauncherSelector((s) => {
    if (s.packChecks[inst.id] !== undefined) return "checking";
    return s.packSyncLaunches.has(inst.id) ? "installing" : null;
  });
  const launchingWorld = useLauncherSelector((s) => {
    const session = sessionOf(s, inst.id);
    const check = s.packChecks[inst.id];
    const quickPlay = session !== null && isLoadingPhase(session.phase)
      ? session.quickPlay
      : (check === undefined ? s.packSyncLaunches.get(inst.id) : check.quickPlay);
    return quickPlay?.kind === "singleplayer" ? quickPlay.world_dir_name : null;
  });
  const block = enterWorldBlock(inst, preflight ?? view.kind, worldOps.worldTask, admission);
  const enterReason = block === null ? undefined : enterWorldReason(inst, block);
  // 弹窗关上后仍记着最近看的那个存档：退场动画期间标题与列表不变成空的
  const [backupsOf, setBackupsOf] = useState<WorldRef | null>(null);
  const [backupsOpen, setBackupsOpen] = useState(false);
  const [recovering, setRecovering] = useState(false);
  // 导入、复制、重命名的弹窗只在打开时挂载，同时只开一个
  const [dialog, setDialog] = useState<{ kind: "import"; source: string } | { kind: "copy"; world: string } | { kind: "rename"; world: WorldRef } | null>(null);
  const [packsOf, setPacksOf] = useState<WorldRef | null>(null);
  const [packsOpen, setPacksOpen] = useState(false);
  const load = useModuleView(content);
  const worlds = content.status === "ready" ? sortWorlds(content.data.worlds) : [];
  const total = worlds.reduce((sum, w) => sum + w.size_bytes, 0);
  const shown = expanded ? worlds : worlds.slice(0, WORLDS_PREVIEW);
  // 读到之后副标题必定会有：读到之前先占住一行（null），卡头不因文案晚到变高。读不出来时没有可写的，不留空行
  const subtitle =
    load.view === "error"
      ? undefined
      : load.view !== "ready"
        ? null
        : worlds.length > 0
          ? OVERVIEW_COPY.worldsSubtitle(worlds.length, total)
          : OVERVIEW_COPY.worldsEmptySubtitle;

  const pickSource = (pick: () => Promise<string | null>) => {
    void run(async () => {
      const source = await pick();
      if (source === null) return;
      // 同一个文件改过之后再选要重新读，不用上次的结果
      invalidate(IMPORTABLE_WORLDS_RESOURCE);
      setDialog({ kind: "import", source });
    }, ACTION_ERROR.findWorlds);
  };
  const importItems: MenuEntry[] = [
    { label: WORLD_OPS_COPY.importArchive, icon: "archive", disabled: worldOps.manageReason !== undefined, disabledReason: worldOps.manageReason, onSelect: () => pickSource(() => pickFile("world")) },
    { label: WORLD_OPS_COPY.importFolder, icon: "folder-open", disabled: worldOps.manageReason !== undefined, disabledReason: worldOps.manageReason, onSelect: () => pickSource(() => pickFolder("world")) },
  ];

  return (
    <Card>
      <CardHeader
        icon="world"
        title={OVERVIEW_COPY.worldsTitle}
        subtitle={subtitle}
        actions={
          <>
            <MenuButton items={importItems} placement="bottom-end" trigger={(props) => <IconButton {...props} icon="upload" size="sm" label={WORLD_OPS_COPY.importMenu} />} />
            <IconButton icon="history" label={RECOVER_WORLD_COPY.open} size="sm" disabledReason={worldOps.recoverReason} onClick={() => setRecovering(true)} />
            <FolderButton ops={ops} target="saves" label={OVERVIEW_COPY.openSaves} size="sm" />
          </>
        }
      />
      {/* 读到之前按实例列表里的存档数画同样多的占位行，读到后卡片高度不变，第二行的卡片不被推下去 */}
      <Loadable view={loadableView(load.view)} skeleton={<WorldsSkeleton count={inst.worldCount} />}>
        {() => {
          if (content.status === "loading") throw new Error("加载门已放行，存档查询却还在加载");
          if (content.status === "error") return <ModuleError title={OVERVIEW_COPY.worldsError} error={content.error} onRetry={content.reload} />;
          if (worlds.length === 0) return <EmptyState compact scene="map" title={OVERVIEW_COPY.worldsEmptyTitle} body={OVERVIEW_COPY.worldsEmptyBody} />;
          return (
            <>
              <WorldRows worlds={shown}>
                {(w, i) => {
                  const name = worldName(w);
                  const tile = w.mode === null ? null : MODE_TILE[w.mode];
                  return (
                    <>
                      {tile === null ? <KindTile kind="unknown" /> : <WorldModeTile mode={tile} />}
                      <div className={styles.rowMain}>
                        <span className={styles.rowTitle}>
                          <span className={styles.ellipsis}>{name}</span>
                          {i === 0 && w.last_played !== null && (
                            <Tag tone="accent" size="sm">
                              {OVERVIEW_COPY.recent}
                            </Tag>
                          )}
                        </span>
                        <span className={styles.rowSub}>
                          {w.level_status === "unreadable" ? (
                            OVERVIEW_COPY.worldUnreadable
                          ) : (
                            <>
                              <span data-mode={w.mode === null ? undefined : w.mode} className={styles.modeText}>
                                {w.mode === null ? OVERVIEW_COPY.modeUnknown : OVERVIEW_COPY.mode[w.mode]}
                              </span>
                              {` · ${w.last_played === null ? OVERVIEW_COPY.worldNeverPlayed : formatRelativeLabel(w.last_played, now)}`}
                            </>
                          )}
                        </span>
                      </div>
                      <span className={cx(styles.rowMeta, styles.worldSize)}>{formatBytes(w.size_bytes)}</span>
                      <IconButton
                        icon="play"
                        label={OVERVIEW_COPY.enterWorld(name)}
                        size="sm"
                        loading={launchingWorld === w.dir_name}
                        disabledReason={enterReason}
                        onClick={() => enter(w.dir_name)}
                      />
                      <IconButton icon="folder" label={OVERVIEW_COPY.openWorld(name)} size="sm" onClick={() => ops.openFolder("world", w.dir_name)} />
                      <MoreMenu
                        size="sm"
                        label={WORLD_BACKUP_COPY.rowMenu(name)}
                        items={worldOps.menu(worldRef(w), {
                          viewBackups: () => {
                            setBackupsOf(worldRef(w));
                            setBackupsOpen(true);
                          },
                          copy: () => setDialog({ kind: "copy", world: w.dir_name }),
                          rename: () => setDialog({ kind: "rename", world: worldRef(w) }),
                          dataPacks: () => {
                            setPacksOf(worldRef(w));
                            setPacksOpen(true);
                          },
                        })}
                      />
                    </>
                  );
                }}
              </WorldRows>
              {worlds.length > WORLDS_PREVIEW && (
                <div className={styles.cardFoot}>
                  <Button variant="ghost" size="sm" onClick={() => setExpanded((v) => !v)}>
                    {expanded ? OVERVIEW_COPY.collapse : OVERVIEW_COPY.expandWorlds(worlds.length - WORLDS_PREVIEW)}
                  </Button>
                </div>
              )}
            </>
          );
        }}
      </Loadable>
      <SlowHint slow={load.slow} />
      {backupsOf !== null && <WorldBackupsModal inst={inst} world={backupsOf} open={backupsOpen} onClose={() => setBackupsOpen(false)} worldOps={worldOps} />}
      <AnimatePresence>{recovering && <RecoverWorldsModal key="recover" inst={inst} worldOps={worldOps} onClose={() => setRecovering(false)} />}</AnimatePresence>
      <AnimatePresence>
        {dialog !== null && dialog.kind === "import" && (
          <ImportWorldsModal
            key="import"
            inst={inst}
            source={dialog.source}
            existing={worlds.map((w) => w.dir_name)}
            lockReason={worldOps.manageReason}
            onClose={() => setDialog(null)}
          />
        )}
        {dialog !== null && dialog.kind === "copy" && (
          <CopyWorldsModal key="copy" inst={inst} worlds={worlds} initial={dialog.world} lockReason={worldOps.manageReason} onClose={() => setDialog(null)} />
        )}
        {dialog !== null && dialog.kind === "rename" && <RenameWorldModal key="rename" inst={inst} world={dialog.world} lockReason={worldOps.replaceReason} onClose={() => setDialog(null)} />}
      </AnimatePresence>
      {/* 按存档重挂：上一个存档的检查结果不带到这一个 */}
      {packsOf !== null && <DataPacksModal key={packsOf.dir} inst={inst} world={packsOf} open={packsOpen} onClose={() => setPacksOpen(false)} ops={ops} worldOps={worldOps} />}
    </Card>
  );
}

/**
 * 存档行的列表：游戏退出后重读、最近玩过的排到第一，或新建了存档、展开收起时，行不在原地瞬移。
 * 新来的行淡入并从略小处落到位，走掉的行抽出布局原地淡出，其余行从旧位置滑到新位置（列表挂着让位）。
 * 列表挂载时就在的行不单独入场：它们跟着模块内容一起淡入。
 */
function WorldRows({ worlds, children }: { worlds: readonly WorldDto[]; children(world: WorldDto, index: number): ReactNode }) {
  const reflow = useReflow<HTMLUListElement>();
  const mounted = useMounted();
  return (
    <ul ref={reflow} className={styles.rows}>
      <AnimatePresence mode="popLayout">
        {worlds.map((w, i) => (
          <WorldRow key={w.dir_name} entering={mounted.current}>
            {children(w, i)}
          </WorldRow>
        ))}
      </AnimatePresence>
    </ul>
  );
}

/**
 * popLayout 量尺寸、把退场的行抽出布局要用 ref，由 AnimatePresence 递进来，落到 li 上。
 * 退场时已经不是列表的一行，不接受指针与焦点。减少动画时只留透明度（缩放在那里是一步到位的）。
 */
function WorldRow({ ref, entering, children }: { ref?: Ref<HTMLLIElement>; entering: boolean; children: ReactNode }) {
  const present = useIsPresent();
  const item = useInsertItem();
  return (
    <motion.li ref={ref} className={styles.row} inert={!present} initial={entering ? item.initial : false} animate={item.animate} exit={item.exit}>
      {children}
    </motion.li>
  );
}

/** 存档卡读到之前的占位：形状按实例列表里的存档数定（见 worldsPlaceholder），没有文字，退场叠在内容上淡出时也不留字。 */
function WorldsSkeleton({ count }: { count: number | null }) {
  const shape = worldsPlaceholder(count);
  if (shape.kind === "empty") return <EmptySkeleton />;
  return (
    <>
      <RowSkeletons rows={shape.rows} />
      {shape.foot && (
        <div className={styles.cardFoot}>
          <Skeleton shape="block" width={112} height={30} radius="sm" />
        </div>
      )}
    </>
  );
}

/** 紧凑空状态的轮廓：插画 64、标题一行、正文一行，与 EmptyState compact 的几何一致。 */
function EmptySkeleton() {
  return (
    <div className={styles.emptySkeleton}>
      <Skeleton shape="square" size={64} />
      <span className={styles.emptySkeletonTitle}>
        <Skeleton shape="text" width={96} />
      </span>
      <span className={styles.emptySkeletonBody}>
        <Skeleton shape="text" width={220} />
      </span>
    </div>
  );
}

// ---------------------------------------------------------------- 实例信息

function InfoCard({ inst, queryId, onTab }: { inst: InstanceSummary; queryId: string | null; onTab(tab: InstanceTab): void }) {
  const settings = useInstanceSettings(queryId);
  const java = useJavaInfo(inst, settings);
  const memory = useMemoryInfo(inst, settings, queryId);
  const autoDownload = useLauncherSelector((s) => (s.settings === null ? null : s.settings.autoDownloadJava));
  const description = settings.status === "ready" ? settings.data.description : inst.description;
  // 这两格要等实例设置、本机 Java 与内存建议：300 ms 内读到不出骨架（只占位），骨架按常见文案的宽度给，
  // 读到后骨架淡出、值淡入叠在同一格里交接，右对齐的值不从骨架的左缘跳到自己的左缘
  const javaGate = useLoadingGate(java.status === "loading");
  const memoryGate = useLoadingGate(memory.status === "loading");

  const javaValue = () => {
    if (java.status === "loading") throw new Error("加载门已放行，Java 信息却还在加载");
    if (java.status === "error") return <span className={styles.dangerText}>{errorText(java.error)}</span>;
    // useJavaInfo 等全局设置读到才放行，这里读到 null 是装配错了
    if (autoDownload === null) throw new Error("Java 信息已读到，全局设置却还没读到");
    const info = java.value;
    if (info === null) return HERO_COPY.versionUnknown;
    const runtime = chosenRuntime(info.choice);
    // 实例跟随全局、全局固定了默认 Java：用的是那个固定的 Java，找不到时启动会失败，不会去下载
    const globalPin = info.choice.auto && info.choice.pick.kind === "global";
    const text = globalPin
      ? runtime === null
        ? OVERVIEW_COPY.javaGlobalMissing
        : OVERVIEW_COPY.javaGlobalPinned(runtime.version.major)
      : info.choice.auto
        ? runtime === null
          ? autoDownload
            ? OVERVIEW_COPY.javaAutoDownload
            : OVERVIEW_COPY.javaAutoNoDownload
          : OVERVIEW_COPY.javaAutoFound(runtime.version.major)
        : runtime === null
          ? OVERVIEW_COPY.javaPinnedMissing
          : OVERVIEW_COPY.javaPinned(runtime.version.major);
    return (
      <span>
        {text}
        <span className={styles.soft}>{OVERVIEW_COPY.javaRequired(info.required)}</span>
      </span>
    );
  };

  // 整合包记录读不出来时如实写原因，不当成「自行组装」
  const modpackValue =
    inst.modpack !== null ? (
      modpackLabel(inst.modpack)
    ) : inst.signedPack === true ? (
      SIGNED_PACK_COPY.infoLabel
    ) : inst.modpackError !== null ? (
      <span className={styles.dangerText}>{inst.modpackError}</span>
    ) : (
      OVERVIEW_COPY.modpackNone
    );

  const memoryValue = () => {
    if (memory.status === "loading") throw new Error("加载门已放行，内存信息却还在加载");
    if (memory.status === "error") return <span className={styles.dangerText}>{errorText(memory.error)}</span>;
    return (
      <span className={styles.num}>
        {formatMemory(memory.value.effectiveMb)}
        {memory.value.followsGlobal && <span className={styles.soft}>{OVERVIEW_COPY.memoryFollow}</span>}
      </span>
    );
  };

  return (
    <Card>
      <CardHeader
        icon="info"
        title={OVERVIEW_COPY.infoTitle}
        actions={
          <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => onTab("settings")}>
            {OVERVIEW_COPY.settings}
          </Button>
        }
      />
      {description !== null && description.trim() !== "" && <p className={styles.description}>{description}</p>}
      <KV
        rows={[
          { label: OVERVIEW_COPY.kvVersion, value: <span className={styles.num}>{inst.mcVersion === null ? HERO_COPY.versionUnknown : inst.mcVersion}</span> },
          { label: OVERVIEW_COPY.kvLoader, value: <LoaderTag loader={inst.loader} version={inst.loaderVersion} size="sm" /> },
          { label: OVERVIEW_COPY.kvModpack, value: modpackValue },
          {
            label: OVERVIEW_COPY.kvJava,
            value: (
              <Loadable view={javaGate.view} skeleton={<Skeleton shape="text" width={130} />} contentClassName={styles.kvLoaded}>
                {javaValue}
              </Loadable>
            ),
          },
          {
            label: OVERVIEW_COPY.kvMemory,
            value: (
              <Loadable view={memoryGate.view} skeleton={<Skeleton shape="text" width={100} />} contentClassName={styles.kvLoaded}>
                {memoryValue}
              </Loadable>
            ),
          },
          { label: OVERVIEW_COPY.kvCreated, value: inst.createdAt === null ? OVERVIEW_COPY.createdUnknown : formatDate(inst.createdAt) },
        ]}
      />
    </Card>
  );
}

// ---------------------------------------------------------------- Mod 速览

function ModsPeekCard({
  inst,
  queryId,
  mods,
  updates,
  ops,
  onTab,
}: {
  inst: InstanceSummary;
  queryId: string | null;
  mods: ResourceResult<InstalledMod[]>;
  updates: ResourceResult<ModUpdatesDto>;
  ops: InstanceOps;
  onTab(tab: InstanceTab): void;
}) {
  const { openCreateInstance } = useShell();
  const { go } = useNav();
  const actions = useLauncherActions();
  const run = useRunner();
  const vanilla = inst.loader === "vanilla";
  const updating = useLauncherSelector((s) => s.tasks.some((t) => isPendingModUpdate(t, inst.id)));
  const load = useModuleView(mods);
  // 与 Mod 页同一份整合包记录（与整合包卡同一个 key）：「全部更新」的预览据此说明其中几个来自整合包；读不出时不标
  const packStatus = useModpackSyncStatus(
    (inst.modpack !== null && inst.modpack.platform !== null) || inst.signedPack === true ? queryId : null,
  );
  const listed: ModRow[] = mods.status === "ready" ? modRows(mods.data, updates.status === "ready" ? updates.data.candidates : null) : [];
  const rows = packStatus.data === undefined ? listed : markPackRows(listed, packStatus.data.managed_mods);
  const { total, partial } = modTotals(inst, rows.length);
  const outdated = rows.filter((r) => r.update !== null);
  // 「全部更新」先打开更新预览，与 Mod 标签同一个弹窗；key 每次打开递增，勾选从默认全选重新开始
  const [preview, setPreview] = useState<{ key: number; open: boolean } | null>(null);
  const [addingLoader, setAddingLoader] = useState(false);
  const addLoaderLock = addLoaderReason(inst, ops.addLoaderLockReason);
  // 只装着 OptiFine 或 LiteLoader 的实例同样算原版（主加载器为原版），但装不了别的加载器，说明换一句
  const external = externalLoader(inst);

  const loading = load.view === "pending" || load.view === "skeleton";
  // 读到之前先占住副标题那一行（null），卡头不因数量晚到变高；实例列表已说没有 Mod 时读到后也没有这一行，不占
  const subtitle =
    vanilla || (loading && inst.modCount === 0) || (!loading && (load.view !== "ready" || rows.length === 0))
      ? undefined
      : loading
        ? null
        : partial
          ? OVERVIEW_COPY.modsPartial(total, rows.length)
          : OVERVIEW_COPY.modsCount(total);

  return (
    <Card>
      <CardHeader
        icon="mod"
        title={OVERVIEW_COPY.modsTitle}
        subtitle={subtitle}
        actions={
          !vanilla && (
            <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => onTab("mods")}>
              {OVERVIEW_COPY.manage}
            </Button>
          )
        }
      />
      {vanilla ? (
        <Callout
          tone="info"
          action={
            <>
              <Button size="sm" icon="layers" disabledReason={addLoaderLock} onClick={() => setAddingLoader(true)}>
                {ADD_LOADER_COPY.action}
              </Button>
              <Button variant="ghost" size="sm" icon="plus" onClick={() => openCreateInstance({ mcVersion: inst.mcVersion ?? undefined, loaders: "any" })}>
                {OVERVIEW_COPY.newInstance}
              </Button>
            </>
          }
        >
          {external === null ? OVERVIEW_COPY.vanillaPeek : OVERVIEW_COPY.externalPeek(EXTRA_LOADER_NAME[external])}
        </Callout>
      ) : (
        <>
          {/* 读到之前按实例列表里的 Mod 数画占位格（按卡片内宽排成同样的行数），读到后叠放交叉淡入 */}
          <Loadable view={loadableView(load.view)} skeleton={<PeekSkeleton modCount={inst.modCount} />}>
            {() => {
              if (mods.status === "loading") throw new Error("加载门已放行，Mod 列表却还在加载");
              if (mods.status === "error") return <ModuleError title={OVERVIEW_COPY.modsError} error={mods.error} onRetry={mods.reload} />;
              if (rows.length === 0)
                return (
                  <Callout
                    tone="info"
                    action={
                      <Button size="sm" icon="compass" onClick={() => go({ page: "discover", kind: "mod", forInstance: inst.id })}>
                        {OVERVIEW_COPY.findMods}
                      </Button>
                    }
                  >
                    {OVERVIEW_COPY.noModsPeek}
                  </Callout>
                );
              return (
                <>
                  <PeekTiles rows={rows} total={total} onOpen={() => onTab("mods")} />
                  {/* 联网的更新检查晚到秒级：提示条淡入并从略小处落到位，全部更新完消失时淡出 */}
                  <Appear>
                    {outdated.length > 0 && (
                      <Callout
                        key="outdated"
                        tone="info"
                        icon="sparkle"
                        action={
                          <Button
                            size="sm"
                            icon="download"
                            disabledReason={ops.modsReason}
                            loading={updating}
                            onClick={() => setPreview((p) => ({ key: p === null ? 0 : p.key + 1, open: true }))}
                          >
                            {OVERVIEW_COPY.updateAll}
                          </Button>
                        }
                      >
                        {OVERVIEW_COPY.outdatedHint(
                          outdated.slice(0, 3).map((r) => r.name),
                          outdated.length,
                        )}
                      </Callout>
                    )}
                  </Appear>
                </>
              );
            }}
          </Loadable>
          <SlowHint slow={load.slow} />
        </>
      )}
      {preview !== null && (
        <UpdatePreviewModal
          key={preview.key}
          open={preview.open}
          queryId={queryId}
          rows={outdated}
          lock={ops.modsReason}
          onClose={() => setPreview((p) => (p === null ? p : { ...p, open: false }))}
          onConfirm={(picked) => {
            setPreview((p) => (p === null ? p : { ...p, open: false }));
            void run(() => actions.updateAllMods(inst.id, picked), ACTION_ERROR.updateMods);
          }}
        />
      )}
      {/* 装上加载器之后去 Mod 页：入队即转过去，装好时那里就是 Mod 列表，直接去发现页挑 Mod */}
      <AnimatePresence>
        {addingLoader && <AddLoaderModal key="add-loader" inst={inst} lockReason={addLoaderLock} onQueued={() => onTab("mods")} onClose={() => setAddingLoader(false)} />}
      </AnimatePresence>
    </Card>
  );
}

/**
 * 速览容器每行放几格。挂载时在布局效应里先同步量一次：那里的更新在绘制之前提交，首帧就是终值，
 * 不会先按 1 格加「+N」画一帧、下一帧才铺成两行；之后随卡片宽度变化。
 */
function usePeekPerRow(): [RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement>(null);
  const [perRow, setPerRow] = useState(1);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === null) throw new Error("Mod 速览容器尚未挂载");
    setPerRow(peekPerRow(el.clientWidth));
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) setPerRow(peekPerRow(entry.contentRect.width));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return [ref, perRow];
}

/** 速览读到之前的占位格：格数见 peekPlaceholder，与真实图块同尺寸、同排布。 */
function PeekSkeleton({ modCount }: { modCount: number | null }) {
  const [ref, perRow] = usePeekPerRow();
  return (
    <div ref={ref} className={styles.peek}>
      {Array.from({ length: peekPlaceholder(modCount, perRow) }, (_, i) => (
        <Skeleton key={i} shape="square" size={PEEK_TILE} />
      ))}
    </div>
  );
}

function PeekTiles({ rows, total, onOpen }: { rows: readonly ModRow[]; total: number; onOpen(): void }) {
  const [ref, perRow] = usePeekPerRow();
  const { shown, more } = peekLayout(rows.length, total, perRow);
  return (
    <div ref={ref} className={styles.peek}>
      {rows.slice(0, shown).map((r) => (
        <Tooltip key={r.fileName} content={r.name} sub={`${r.version === null ? "" : r.version}${r.enabled ? "" : OVERVIEW_COPY.modDisabledSuffix}`}>
          <button type="button" className={styles.peekTile} aria-label={r.name} onClick={onOpen}>
            <Thumb url={r.iconUrl} kind="mod" hue={hueOf(r.seed)} size={44} inactive={!r.enabled} />
            {/* 更新检查晚到时提醒点弹出来，更新装完时缩小淡出；图块挂载时就有的不单独弹 */}
            <AnimatePresence initial={false}>{r.update !== null && <Badge key="update" tone="accent" ring className={styles.peekDot} />}</AnimatePresence>
          </button>
        </Tooltip>
      ))}
      {more > 0 && (
        <button type="button" className={styles.peekMore} onClick={onOpen}>
          +{more}
        </button>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- 资源包与光影

type ContentPack = InstanceContentDto["resource_packs"][number];

/**
 * 与「资源」标签同一个次序：启用的在前，越靠上越优先，即加载顺序大的（后加载、优先生效）在前，与游戏的资源包界面一致；
 * 未启用的在后，照列表原序。
 */
function packsByPriority(packs: readonly ContentPack[]): ContentPack[] {
  const enabled = packs.filter((p): p is ContentPack & { load_order: number } => p.load_order !== null).sort((a, b) => b.load_order - a.load_order);
  return [...enabled, ...packs.filter((p) => p.load_order === null)];
}

function PacksCard({ inst, content, onTab }: { inst: InstanceSummary; content: ResourceResult<InstanceContentDto>; onTab(tab: InstanceTab): void }) {
  const { go } = useNav();
  const vanilla = inst.loader === "vanilla";
  const discover = () => go({ page: "discover", kind: "resourcepack", forInstance: inst.id });
  const load = useModuleView(content);
  // 读到之前按实例列表里的资源包数占位（见 packsPlaceholderRows），读到之后行数一样、卡片不长高；
  // 列表是早先扫的，期间在游戏外增删过包时行数会差几行，那时底部说明从原位置滑过去
  const body = useReflow<HTMLDivElement>();

  return (
    <Card>
      <CardHeader
        icon="image"
        title={OVERVIEW_COPY.packsTitle}
        actions={
          <>
            <IconButton icon="compass" label={OVERVIEW_COPY.findPacks} size="sm" onClick={discover} />
            <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => onTab("resources")}>
              {OVERVIEW_COPY.manage}
            </Button>
          </>
        }
      />
      <div ref={body} className={styles.packsBody}>
        <Loadable view={loadableView(load.view)} skeleton={<RowSkeletons rows={packsPlaceholderRows(inst.resourcePackCount)} />}>
          {() => {
            if (content.status === "loading") throw new Error("加载门已放行，资源包查询却还在加载");
            if (content.status === "error") return <ModuleError title={OVERVIEW_COPY.packsError} error={content.error} onRetry={content.reload} />;
            const active = content.data.shader_packs.find((s) => s.active);
            return (
              <ul className={styles.rows}>
                <li className={styles.row}>
                  <KindTile kind="shader" />
                  <div className={styles.rowMain}>
                    <span className={styles.rowTitle} data-muted={active === undefined || undefined}>
                      <span className={styles.ellipsis}>{active === undefined ? OVERVIEW_COPY.noShader : active.file_name}</span>
                    </span>
                    <span className={styles.rowSub}>
                      {active !== undefined
                        ? OVERVIEW_COPY.shaderSub
                        : vanilla
                          ? OVERVIEW_COPY.shaderVanilla
                          : content.data.shader_packs.length > 0
                            ? OVERVIEW_COPY.shaderInstalled(content.data.shader_packs.length)
                            : OVERVIEW_COPY.shaderHint}
                    </span>
                  </div>
                  {active !== undefined && (
                    <Tag tone="accent" size="sm">
                      {OVERVIEW_COPY.shaderActive}
                    </Tag>
                  )}
                </li>
                {content.data.resource_packs.length === 0 ? (
                  <li className={styles.row}>
                    <KindTile kind="resource-pack" />
                    <div className={styles.rowMain}>
                      <span className={styles.rowTitle} data-muted="">
                        {OVERVIEW_COPY.noResourcePack}
                      </span>
                      <span className={styles.rowSub}>{OVERVIEW_COPY.vanillaTextures}</span>
                    </div>
                  </li>
                ) : (
                  packsByPriority(content.data.resource_packs).map((p) => (
                    <li key={p.file_name} className={styles.row}>
                      <KindTile kind="resource-pack" />
                      <div className={styles.rowMain}>
                        <span className={styles.rowTitle}>
                          <span className={styles.ellipsis}>{p.file_name}</span>
                        </span>
                        <span className={styles.rowSub}>{p.load_order === null ? OVERVIEW_COPY.packInactive : OVERVIEW_COPY.packEnabled}</span>
                      </div>
                    </li>
                  ))
                )}
              </ul>
            );
          }}
        </Loadable>
        <SlowHint slow={load.slow} />
        {inst.mcVersion !== null && (
          <p className={styles.footNote}>
            <Icon name="info" size={14} />
            {OVERVIEW_COPY.packsFoot(inst.loader, inst.mcVersion)}
          </p>
        )}
      </div>
    </Card>
  );
}

/** 行的占位：与真实的行同高（52）、同间距，没有文字。 */
function RowSkeletons({ rows }: { rows: number }) {
  return (
    <div className={styles.rows}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className={styles.row}>
          <Skeleton shape="square" size={44} />
          <div className={styles.rowMain}>
            <Skeleton shape="text" lines={2} />
          </div>
        </div>
      ))}
    </div>
  );
}

