// 日志与历史：左侧日志控制台（本实例有会话就看会话日志，否则看最近一次启动的留底，也可选保留着的以前几局），右侧 Mod 变更时间线。
// 时间线上可回滚的给回滚按钮，不可回滚的如实写原因；回滚不确认，它本身会再记一条可追溯的回滚记录。

import { motion } from "framer-motion";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon } from "../../art/Icon";
import { ACTION_ERROR, DIAG_BUNDLE_COPY, phaseLabel } from "../../copy/flows";
import { logLineFromDto, type InstanceSummary } from "../../domain/adapt";
import { clock, formatDate, formatRelativeLabel } from "../../domain/format";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import type { LogLine } from "../../domain/types";
import { useLoadingGate } from "../../lib/loading-gate";
import { insertItem } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useMounted } from "../../lib/useMounted";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useAppearance } from "../../state/appearance";
import { useLauncherActions, useLauncherSelector, useNow } from "../../state/launcher";
import {
  revealLaunchLog,
  useEarlierLaunchLog,
  useHistory,
  useLastLaunchLog,
  useLaunchSessions,
  useRollbackChecks,
  type HistoryEvent,
  type LaunchLogDto,
  type LaunchSessionDto,
  type RollbackCheck,
} from "../../state/queries/instance";
import { sessionOf } from "../../state/selectors";
import { isSessionActive, type SessionState } from "../../state/session";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { EmptyState } from "../../ui/EmptyState";
import { Loadable } from "../../ui/Loadable";
import { countLogLevels, LOG_LEVEL_FILTER_LABEL, LOG_SOURCE_FILTER_LABEL, LogConsole, type LogLevelFilter, type LogSourceFilter } from "../../ui/LogConsole";
import { SegmentedControl } from "../../ui/SegmentedControl";
import { Select, type SelectOption } from "../../ui/Select";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Tooltip } from "../../ui/Tooltip";
import { useExportDiagnosticBundle } from "../shared/useExportDiagnosticBundle";
import { earlierLaunchLabel, HISTORY_KIND_LABEL, lastLaunchLabel, launchSessionHint, LOGS_COPY } from "./copy";
import styles from "./instance.module.css";
import { HISTORY_PAGE, historyItems, type HistoryItem } from "./model";
import type { InstanceOps } from "./ops";
import { ModuleError, SlowHint } from "./parts";

export interface LogsTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
}

export function LogsTab({ inst, queryId, ops }: LogsTabProps) {
  return (
    <div className={styles.logsGrid}>
      <ConsoleCard inst={inst} queryId={queryId} ops={ops} />
      <HistoryCard queryId={queryId} ops={ops} />
    </div>
  );
}

const SKELETON_LINES = 8;
const NO_LINES: readonly LogLine[] = [];
/** 对局选择里默认那一项（当前会话，或最近一次启动）的值；其余各项的值是开始时刻。 */
const LATEST_SESSION = "latest";

/** 日志控制台卡画出来一样：同一局的同一份日志、同一个阶段与结束原因（两边都没有会话也算）。 */
function sameConsoleSession(a: SessionState | null, b: SessionState | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return a.taskId === b.taskId && a.startedAt === b.startedAt && a.logs === b.logs && a.phase === b.phase && a.stopReason === b.stopReason;
}

/** 创建日志之前就启动失败时，latest.log 仍是上一局的。只有会话收起后才按 latest 标记区分。 */
function listedAsEarlier(s: LaunchSessionDto, sessionStart: number | null): boolean {
  return sessionStart !== null ? s.started_at < sessionStart : !s.latest;
}

function ConsoleCard({ inst, queryId, ops }: LogsTabProps) {
  // 整页只有这张卡订阅会话日志：本实例的会话每来一批日志就换一份；别的实例的会话一律当作没有，它的日志不让这里重渲染。
  // 卡上只画日志行与阶段，启动下载的进度（同样约 100 ms 一次）不让它重渲染，拿到的会话里进度字段可能是旧的
  const session = useLauncherSelector((s) => sessionOf(s, inst.id), sameConsoleSession);
  const now = useNow(30_000);
  const { copyText, registerFind } = useShell();
  const run = useRunner();
  const bundle = useExportDiagnosticBundle();
  const [level, setLevel] = useState<LogLevelFilter>("all");
  const [source, setSource] = useState<LogSourceFilter>("all");
  const [query, setQuery] = useState("");
  // 换行开关是阅读习惯，不分实例：跟外观偏好一起存，换实例、重开后还是上次选的那样
  const { appearance, setAppearance } = useAppearance();
  const searchRef = useRef<HTMLInputElement>(null);
  // 控制台没画出来（加载中、空状态）时搜索框不在，Ctrl+F 什么也不做
  useEffect(
    () =>
      registerFind(() => {
        const input = searchRef.current;
        if (input === null) return;
        input.focus();
        input.select();
      }),
    [registerFind],
  );
  const live = session !== null && isSessionActive(session);
  // 会话一离开实时就去读留底（后端推送退出事件之前已经写好）：停留期满会话清空时留底多半已经在手，直接换数据
  const lastLog = useLastLaunchLog(live ? null : queryId);
  // 会话清空了、留底还没读回（读得慢，或在状态岛里提前收起了会话）：接着画刚结束的这一局，两者是同一份输出。
  // 不在中间换成骨架：那会让整卡闪一次、控制台重挂，滚动位置丢掉
  const [ended, setEnded] = useState<SessionState | null>(null);
  if (session !== null && !live && ended !== session) setEnded(session);
  else if (session === null && ended !== null && lastLog.status !== "loading") setEnded(null);
  const shown = session !== null ? session : lastLog.status === "loading" ? ended : null;
  // 留底最多 5000 行，而这张卡随会话日志重渲染（游戏日志每 100 ms 一批）：转换结果按查询结果缓存，
  // 行对象不变，控制台按行对象分配的键与测量缓存才不会每次整批作废
  const lastData = lastLog.status === "ready" ? lastLog.data : null;
  const lastLines = useMemo(() => (lastData === null ? NO_LINES : lastData.lines.map(logLineFromDto)), [lastData]);

  // 对局选择：null 是默认（当前会话，或最近一次启动），否则是选中的以前那一局的开始时刻
  const sessions = useLaunchSessions(queryId);
  // 重读失败时 data 仍是上一次读到的列表：接着用它，选着的以前那一局还在选项里（下拉框的当前值不在选项里会直接抛错）
  const listed = sessions.data === undefined ? null : sessions.data;
  const [picked, setPicked] = useState<number | null>(null);
  // 启动可能在界面画出进行中之前就失败，仍要回到新一局的输出
  const sessionTask = session !== null ? session.taskId : null;
  const sessionStart = session !== null ? session.startedAt : null;
  const [seenTask, setSeenTask] = useState(sessionTask);
  if (seenTask !== sessionTask) {
    setSeenTask(sessionTask);
    if (sessionTask !== null) setPicked(null);
  }
  const earlier = useEarlierLaunchLog(queryId, picked);
  // 选中的那一局不再列在以前各局里时回到默认：被较新的启动轮换淘汰了，或者会话收起时它仍标着 latest、成了默认项
  // （开局时它没能归档，或启动在建这一局的日志之前就失败了）。后者不回到默认的话，下拉框的当前值不在选项里，渲染时直接抛错
  if (
    picked !== null &&
    ((listed !== null && !listed.some((s) => s.started_at === picked && listedAsEarlier(s, sessionStart))) || (earlier.status === "ready" && earlier.data === null))
  )
    setPicked(null);
  // 换到另一局、新的还在读时接着画上一份（默认视图或上一局），不在中间闪一下空白；读不出时才换成报错
  const earlierPending = picked !== null && earlier.status === "loading";
  const [lastEarlier, setLastEarlier] = useState<LaunchLogDto | null>(null);
  const earlierShown = picked !== null && earlier.status === "ready" ? earlier.data : earlierPending ? lastEarlier : null;
  if (!earlierPending && lastEarlier !== earlierShown) setLastEarlier(earlierShown);
  const earlierError = picked !== null && earlier.status === "error" ? earlier : null;
  const earlierLines = useMemo(() => (earlierShown === null ? NO_LINES : earlierShown.lines.map(logLineFromDto)), [earlierShown]);

  const lines = earlierShown !== null ? earlierLines : shown !== null ? shown.logs : lastLines;
  const counts = useMemo(() => countLogLevels(lines, source), [lines, source]);
  // 只有要画默认视图、既没有会话可画、留底又在读的时候才算加载。留底读回来却不在（latest.log 没有）时，对局列表第一次还没读回来也算：
  // 空状态说「暂无启动记录」还是提示到下拉列表里选以前各局要看列表，先画前者、列表到了再换成后者会闪一下
  const latestMissing = lastLog.status === "ready" && lastLog.data === null;
  const gate = useLoadingGate(earlierShown === null && earlierError === null && shown === null && (lastLog.status === "loading" || (latestMissing && sessions.status === "loading")));

  // 界面在调启动之前取时刻，后端记下的开始时刻不早于它（接回的局两者相同）。
  // 会话还在时默认项始终写它的开始时刻。结束后优先用这局日志的时长与结局，没建出日志时只写会话自己的结局。
  const lastStart = lastData !== null ? lastData.started_at : null;
  const sessionHint = session === null ? undefined : session.stopReason !== null ? LOGS_COPY.sessionOutcome[session.stopReason] : phaseLabel(session.phase, session.stopReason);
  const sessionOptions = useMemo((): SelectOption<string>[] => {
    const option = (startedAt: number) => LOGS_COPY.sessionLabel(formatRelativeLabel(startedAt, now), clock(startedAt));
    const kept = listed === null ? [] : listed;
    const earlierOptions = kept
      .filter((s) => listedAsEarlier(s, sessionStart))
      .map((s): SelectOption<string> => ({ value: String(s.started_at), label: option(s.started_at), hint: launchSessionHint(s) }));
    if (sessionStart !== null) {
      const current = kept.find((s) => s.started_at >= sessionStart);
      const hint = live ? LOGS_COPY.sessionRunning : current !== undefined ? launchSessionHint(current) : sessionHint;
      return [{ value: LATEST_SESSION, label: option(sessionStart), hint }, ...earlierOptions];
    }
    // 没有会话时默认视图读 latest.log。它缺失或头部读不懂时，排第一的归档仍按开始时刻读。
    const latest = kept.find((s) => s.latest);
    if (latest !== undefined) return [{ value: LATEST_SESSION, label: option(latest.started_at), hint: launchSessionHint(latest) }, ...earlierOptions];
    return lastStart === null ? earlierOptions : [{ value: LATEST_SESSION, label: option(lastStart) }, ...earlierOptions];
  }, [listed, lastStart, sessionStart, sessionHint, live, now]);
  const hasDefault = sessionOptions.some((o) => o.value === LATEST_SESSION);
  const picker =
    sessionOptions.length === 0 ? undefined : (
      <Select
        size="sm"
        value={picked !== null ? String(picked) : hasDefault ? LATEST_SESSION : null}
        onChange={(value) => setPicked(value === LATEST_SESSION ? null : Number(value))}
        options={sessionOptions}
        placeholder={LOGS_COPY.sessionPicker}
        ariaLabel={LOGS_COPY.sessionPicker}
        className={styles.sessionPicker}
      />
    );
  const exportButton = (
    <Tooltip content={LOGS_COPY.exportHint} wrap>
      <Button variant="ghost" size="sm" icon="archive" loading={bundle.busy} onClick={() => void bundle.start(inst.id)}>
        {DIAG_BUNDLE_COPY.action}
      </Button>
    </Tooltip>
  );
  const headerActions = (
    <>
      {picker}
      {exportButton}
    </>
  );
  /** 在文件夹中定位正在画的这一份日志：startedAt 为 null 是最近一次启动的 latest.log。 */
  const revealLog = (startedAt: number | null) => (queryId === null ? undefined : () => void run(() => revealLaunchLog(queryId, startedAt), ACTION_ERROR.openFolder));

  const content = (): ReactNode => {
    let dropped = 0;
    let subtitle: string;
    let isLive = live;
    let viewKey = LATEST_SESSION;
    let logFile: number | null = null;
    if (earlierShown !== null) {
      isLive = false;
      viewKey = String(earlierShown.started_at);
      logFile = earlierShown.started_at;
      const relative = formatRelativeLabel(earlierShown.started_at, now);
      if (earlierShown.ended === null && earlierShown.lines.length === 0) {
        return (
          <div className={styles.consolePad}>
            <CardHeader icon="terminal" title={LOGS_COPY.consoleTitle} subtitle={earlierLaunchLabel(relative, false)} actions={headerActions} />
            <EmptyState compact scene="book-pen" title={LOGS_COPY.noOutputTitle} body={LOGS_COPY.noOutputBody} />
          </div>
        );
      }
      dropped = earlierShown.omitted;
      subtitle = earlierLaunchLabel(relative, earlierShown.ended !== null && earlierShown.ended.outcome === "crashed");
    } else if (earlierError !== null) {
      return (
        <div className={styles.consolePad}>
          <CardHeader icon="terminal" title={LOGS_COPY.consoleTitle} actions={headerActions} />
          <ModuleError title={LOGS_COPY.earlierError} error={earlierError.error} onRetry={earlierError.reload} />
        </div>
      );
    } else if (shown !== null) {
      subtitle = live && session !== null ? LOGS_COPY.live(phaseLabel(session.phase, session.stopReason)) : LOGS_COPY.sessionEnded;
    } else if (lastLog.status === "loading") {
      throw new Error("加载门放行时最近一次启动的日志不可能还在读取");
    } else if (lastLog.status === "error") {
      return (
        <div className={styles.consolePad}>
          <CardHeader icon="terminal" title={LOGS_COPY.consoleTitle} actions={headerActions} />
          <ModuleError title={LOGS_COPY.error} error={lastLog.error} onRetry={lastLog.reload} />
        </div>
      );
    } else if (lastData !== null && lastData.ended === null && lastData.lines.length === 0) {
      return (
        <div className={styles.consolePad}>
          <CardHeader icon="terminal" title={LOGS_COPY.consoleTitle} subtitle={lastLaunchLabel(formatRelativeLabel(lastData.started_at, now), false)} actions={headerActions} />
          <EmptyState compact scene="book-pen" title={LOGS_COPY.noOutputTitle} body={LOGS_COPY.noOutputBody} />
        </div>
      );
    } else if (lastData !== null) {
      dropped = lastData.omitted;
      const outcome = lastData.ended;
      subtitle = lastLaunchLabel(formatRelativeLabel(lastData.started_at, now), outcome !== null && outcome.outcome === "crashed");
    } else {
      // 最近一次启动的日志不在、卡头的下拉列表里却列着以前各局：不说没有启动记录，提示到下拉列表里选
      const earlierOnly = picker !== undefined;
      return (
        <div className={styles.consolePad}>
          <CardHeader icon="terminal" title={LOGS_COPY.consoleTitle} subtitle={earlierOnly ? LOGS_COPY.noLatestRecord : LOGS_COPY.noRecord} actions={headerActions} />
          <EmptyState
            compact
            scene="book-pen"
            title={earlierOnly ? LOGS_COPY.earlierOnlyTitle : LOGS_COPY.emptyTitle}
            body={earlierOnly ? LOGS_COPY.earlierOnlyBody : LOGS_COPY.emptyBody}
          />
        </div>
      );
    }
    return (
      <LogConsole
        title={LOGS_COPY.consoleTitle}
        subtitle={subtitle}
        lines={lines}
        dropped={dropped}
        live={isLive}
        viewKey={viewKey}
        wrap={appearance.logWrap}
        onWrapChange={(logWrap) => void run(() => setAppearance({ logWrap }), LOGS_COPY.wrapSaveFailed)}
        level={level}
        source={source}
        query={query}
        onQueryChange={setQuery}
        searchRef={searchRef}
        picker={picker}
        onCopy={copyText}
        copyFeedbackMs={COPY_FEEDBACK_MS}
        // logs 打不开（安装、补全、改名、删除进行中）时按钮置灰并写明原因，而不是点了才报错
        onOpenFolder={() => ops.openFolder("logs")}
        openFolderDisabledReason={ops.folderReason("logs")}
        onOpenLogFile={revealLog(logFile)}
        actions={exportButton}
        className={styles.consoleBody}
        filteredEmpty={LOGS_COPY.noLinesForFilter}
        filters={
          <>
            {/* 计数槽按四位定宽（会话与留底都至多 5000 行）：开局清零、计数进位时级别组不变宽，右边的来源组不被推动 */}
            <SegmentedControl
              size="sm"
              value={level}
              onChange={setLevel}
              ariaLabel={LOGS_COPY.levelFilter}
              countDigits={LEVEL_COUNT_DIGITS}
              options={[
                { value: "all", label: LOG_LEVEL_FILTER_LABEL.all, count: counts.all },
                { value: "warn", label: LOG_LEVEL_FILTER_LABEL.warn, count: counts.warn },
                { value: "error", label: LOG_LEVEL_FILTER_LABEL.error, count: counts.error },
              ]}
            />
            <SegmentedControl
              size="sm"
              value={source}
              onChange={setSource}
              ariaLabel={LOGS_COPY.sourceFilter}
              options={[
                { value: "all", label: LOG_SOURCE_FILTER_LABEL.all },
                { value: "launcher", label: LOG_SOURCE_FILTER_LABEL.launcher },
                { value: "game", label: LOG_SOURCE_FILTER_LABEL.game },
              ]}
            />
          </>
        }
      />
    );
  };

  // 卡片恒为无内边距：加载占位照控制台的框架画，换成控制台时只有日志区由骨架交叉淡化成日志，头部不变高、不换底色
  return (
    <Card padding="none" className={styles.console}>
      {/* 占位里的卡头整层对读屏隐藏：加载期间在占位外面另给读屏一个同名标题，内容到了由内容自己的卡头接替 */}
      {gate.view !== "content" && <h3 className="sk-sr-only">{LOGS_COPY.consoleTitle}</h3>}
      <Loadable view={gate.view} skeleton={<ConsoleSkeleton />} className={styles.consoleFill} contentClassName={styles.consoleFill}>
        {content}
      </Loadable>
      {/* 慢提示同理放在占位外面，贴在卡片底部 */}
      {gate.slow && (
        <div className={styles.consoleSlow}>
          <SlowHint slow />
        </div>
      )}
    </Card>
  );
}

/** 级别计数槽的定宽位数：会话日志与留底都至多 5000 行。 */
const LEVEL_COUNT_DIGITS = 4;

/** 控制台的加载占位：与控制台同一套框架（头部的图标、标题、副标题一行与最右的导出按钮，查找一组与两组筛选，下面是日志区的行）。 */
function ConsoleSkeleton() {
  return (
    <>
      <div className={styles.consoleSkeletonHead}>
        <CardHeader
          className={styles.consoleSkeletonHeader}
          icon={<Skeleton shape="square" size={30} />}
          title={LOGS_COPY.consoleTitle}
          subtitle={null}
          actions={<Skeleton shape="block" width={108} height={30} radius="sm" />}
        />
        <div className={styles.consoleSkeletonFilters}>
          <div className={styles.consoleSkeletonFind}>
            <Skeleton shape="block" width="var(--log-picker-width)" height={30} radius="sm" className={styles.sessionPicker} />
            <Skeleton shape="block" width="auto" height={30} radius="sm" className={styles.consoleSkeletonSearch} />
          </div>
          <div className={styles.consoleSkeletonFilters}>
            <Skeleton shape="block" width={248} height={30} radius="sm" />
            <Skeleton shape="block" width={176} height={30} radius="sm" />
          </div>
        </div>
      </div>
      <div className={styles.consoleSkeletonLines}>
        <Skeleton shape="text" lines={SKELETON_LINES} />
      </div>
    </>
  );
}

// ---------------------------------------------------------------- 变更历史

const KIND_ICON = { install: "download", update: "refresh", remove: "trash", rollback: "rollback" } as const;
const KIND_TONE = { install: "ok", update: "info", remove: "danger", rollback: "accent" } as const;
const FILE_CHIPS = 2;

/** 变更历史骨架画几条：一屏里常见的条数，多的位置留空。 */
const HISTORY_SKELETON_ITEMS = 3;

type HistoryPair = { events: HistoryEvent[]; checks: RollbackCheck[] };

function HistoryCard({ queryId, ops }: { queryId: string | null; ops: InstanceOps }) {
  const history = useHistory(queryId);
  const checks = useRollbackChecks(queryId);
  const [limit, setLimit] = useState(HISTORY_PAGE);

  // 回滚、装卸 Mod 之后两份查询一起失效重取、先后到达：先到的历史里新事件还对不上可回滚检查，按不可回滚画，
  // 后到的再改一次，时间线连跳两下。重取期间接着画上一份对得上的，两份都落定后一起换
  const [held, setHeld] = useState<HistoryPair | null>(null);
  const loaded = history.status === "ready" && checks.status === "ready";
  const settled = loaded && !history.refreshing && !checks.refreshing ? { events: history.data, checks: checks.data } : null;
  if (settled !== null && (held === null || held.events !== settled.events || held.checks !== settled.checks)) setHeld(settled);
  const pair = settled !== null ? settled : loaded ? held : null;

  const error = history.status === "error" ? history : checks.status === "error" ? checks : null;
  const gate = useLoadingGate(pair === null && error === null);
  const items = useMemo(() => (pair === null ? null : historyItems(pair.events, pair.checks, LOGS_COPY)), [pair?.events, pair?.checks]);
  const shownItems = gate.view === "content" ? items : null;
  const rollbackable = shownItems === null ? 0 : shownItems.filter((i) => i.canRollback).length;
  // 副标题那一行一直占着：加载中先空着，文案到了淡入；读不出时也空着（重试读到后文案照样回来），
  // 卡头不在报错的那一刻从两行缩成一行，下面的错误块不上移
  const subtitle = shownItems === null ? null : shownItems.length > 0 ? LOGS_COPY.historySubtitle(shownItems.length, rollbackable) : LOGS_COPY.historyEmptySubtitle;

  return (
    <Card className={styles.historyCard}>
      <CardHeader icon="history" title={LOGS_COPY.historyTitle} subtitle={subtitle} />
      <Loadable view={gate.view} skeleton={<HistorySkeleton />} className={styles.historyBody} contentClassName={styles.historyBody}>
        {() => {
          if (shownItems === null) {
            if (error === null || error.status !== "error") throw new Error("加载门放行时变更历史不可能还在读取");
            return <ModuleError title={LOGS_COPY.historyError} error={error.error} onRetry={error.reload} />;
          }
          if (shownItems.length === 0) return <EmptyState compact scene="clock" title={LOGS_COPY.historyEmptyTitle} body={LOGS_COPY.historyEmptyBody} />;
          return <Timeline items={shownItems} limit={limit} onMore={() => setLimit((n) => n + HISTORY_PAGE)} queryId={queryId} ops={ops} />;
        }}
      </Loadable>
      {/* 占位整层对读屏隐藏，慢提示放在它外面，位置仍在骨架条目下方 */}
      <SlowHint slow={gate.slow} />
    </Card>
  );
}

/** 变更历史的加载占位：与时间线同一套条目框架（节点圆点、连线、标题与元信息两行）。 */
function HistorySkeleton() {
  return (
    <div className={styles.timeline}>
      {Array.from({ length: HISTORY_SKELETON_ITEMS }, (_, i) => (
        <div key={i} className={styles.tlItem}>
          <Skeleton shape="block" width={28} height={28} radius="pill" />
          <div className={styles.tlBody}>
            <span className={styles.tlTitle}>
              <Skeleton shape="text" width={168} />
            </span>
            <span className={styles.tlMeta}>
              <Skeleton shape="text" width={112} />
            </span>
          </div>
        </div>
      ))}
    </div>
  );
}

function Timeline({ items, limit, onMore, queryId, ops }: { items: readonly HistoryItem[]; limit: number; onMore(): void; queryId: string | null; ops: InstanceOps }) {
  // 时间线挂上之后才出现的条目（回滚、装卸 Mod 记下的新事件，「显示更早」展开的一批）淡入并从略小处落到位；
  // 挂载时就在的跟着卡片内容一起淡入，不再单独入场
  const mounted = useMounted();
  // 新事件插到最上面、被撤销的那条掉了按钮变矮时，其余条目从原位置滑过去；滚动区里的锚定由让位自己按滚动量扣除
  const reflow = useReflow<HTMLOListElement>();
  // 「显示更早」在列表外面、是滚动区的直接子项：列表变高变矮时它跟着条目一起滑，不一帧跳过去
  const scroll = useReflow<HTMLDivElement>();
  return (
    <div ref={scroll} className={styles.timelineScroll}>
      <ol ref={reflow} className={styles.timeline}>
        {items.slice(0, limit).map((item) => (
          <TimelineItem key={item.event.id} item={item} entering={mounted.current} queryId={queryId} ops={ops} />
        ))}
      </ol>
      {items.length > limit && (
        <Button variant="ghost" size="sm" onClick={onMore}>
          {LOGS_COPY.showEarlier(Math.min(HISTORY_PAGE, items.length - limit))}
        </Button>
      )}
    </div>
  );
}

function TimelineItem({ item, entering, queryId, ops }: { item: HistoryItem; entering: boolean; queryId: string | null; ops: InstanceOps }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const now = useNow(30_000);
  const [busy, setBusy] = useState(false);
  const kind = item.event.kind;
  const files = item.files.slice(0, FILE_CHIPS);
  const lock = ops.modsReason;

  const rollback = () => {
    if (queryId === null) return;
    setBusy(true);
    void run(() => actions.rollback(queryId, item.event.id), ACTION_ERROR.rollback).then(() => setBusy(false));
  };

  return (
    <motion.li className={styles.tlItem} initial={entering ? insertItem.initial : false} animate={insertItem.animate}>
      <span className={styles.tlNode} data-tone={KIND_TONE[kind]} aria-hidden="true">
        <Icon name={KIND_ICON[kind]} size={14} />
      </span>
      <div className={styles.tlBody}>
        <div className={styles.tlTop}>
          <span className={styles.tlTitle} data-reverted={item.reverted || undefined}>
            {item.title}
          </span>
          {item.reverted && (
            <Tag size="sm" tone="outline">
              {LOGS_COPY.reverted}
            </Tag>
          )}
        </div>
        <span className={styles.tlMeta}>
          {HISTORY_KIND_LABEL[kind]}
          {" · "}
          <Tooltip content={`${formatDate(item.atMs)} ${clock(item.atMs)}`}>
            <time tabIndex={0} dateTime={new Date(item.atMs).toISOString()} className={styles.tlTime}>
              {formatRelativeLabel(item.atMs, now)}
            </time>
          </Tooltip>
          {item.from !== null && item.to !== null && (
            <span className={styles.tlVersion}>
              {item.from}
              <Icon name="arrow-right" size={12} />
              {item.to}
            </span>
          )}
        </span>
        {files.length > 0 && (
          <div className={styles.tlFiles}>
            {files.map((f) => (
              <code key={f} className={styles.fileChip}>
                {f}
              </code>
            ))}
            {item.files.length > files.length && <span className={styles.soft}>{LOGS_COPY.moreFiles(item.files.length - files.length)}</span>}
          </div>
        )}
        {item.canRollback ? (
          <div>
            <Button size="sm" icon="rollback" disabledReason={lock} loading={busy} onClick={rollback}>
              {item.from === null ? LOGS_COPY.rollback : LOGS_COPY.rollbackTo(item.from)}
            </Button>
          </div>
        ) : (
          item.blockedReason !== null && (
            <span className={styles.tlBlocked}>
              <Icon name="lock" size={12} />
              {item.blockedReason}
            </span>
          )
        )}
      </div>
    </motion.li>
  );
}
