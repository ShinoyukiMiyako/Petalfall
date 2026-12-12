// 崩溃页右栏「排查是哪个 Mod」：在实例的副本上分批停用 Mod、反复试跑，找出引起启动崩溃的最小一组 Mod。原实例不动；
// 找到且停用后复跑通过时，玩家确认后才经 toggleMods 停用原实例里的那些文件，并可撤销。
// 整台机器同一时间只有一次排查，进度与结局在 state/crash-bisect，离开本页、渲染进程重载后回来照样看得到。
// 卡片只在装了加载器、且不是手动触发的崩溃时出现（由崩溃页判断）。游戏占用与实例锁在这里按前端状态提前置灰，
// 后端照样会拒绝，拒绝原文记成失败结局。

import { useState, type ReactNode } from "react";
import { crashCategoryLabel } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { sameGameDir } from "../../domain/paths";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import {
  bisectOutcomeOf,
  dismissBisectOutcome,
  isBisecting,
  startBisect,
  stopBisect,
  useCrashBisect,
  type ActiveBisect,
  type BisectFailure,
  type CrashBisectReportDto,
} from "../../state/crash-bisect";
import { describeErrorRecord } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import type { CrashReportDto, InstalledMod } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import type { InstanceTab } from "../../state/route";
import { activeSession, activeSessions, loadingSession } from "../../state/selectors";
import { isLoadingPhase } from "../../state/session";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { CopyButton } from "../../ui/KV";
import { LabelSlot } from "../../ui/LabelSlot";
import { ProgressBar } from "../../ui/ProgressBar";
import { Skeleton } from "../../ui/Skeleton";
import { BISECT_COPY, TRIAL_KIND_LABEL, trialScopeLabel, VERDICT_LABEL } from "./copy";
import s from "./bisect.module.css";
import { disabledFileName, enabledFileName, modName } from "./model";
import type { InstanceOps } from "./ops";

/** 上次崩溃距会话开始超过这么久，多半是进了存档之后才崩，排查只能复现启动阶段的崩溃。 */
const LATE_CRASH_MS = 5 * 60_000;

const STOP_LABELS = [BISECT_COPY.stop, BISECT_COPY.stopping] as const;

export interface BisectCardProps {
  inst: InstanceSummary;
  ops: InstanceOps;
  report: CrashReportDto;
  mods: ResourceResult<InstalledMod[]>;
  onTab(tab: InstanceTab): void;
}

/** 预计轮数：基准、全部停用、复跑确认各一轮，二分每层至多两轮。 */
function estimateRounds(enabledMods: number): number {
  if (enabledMods < 1) throw new Error(`预计轮数要至少一个已启用的 Mod，实为 ${enabledMods}`);
  return 3 + 2 * Math.ceil(Math.log2(enabledMods));
}

/** 原实例里启用的 jar，与后端的候选同一口径。 */
function enabledJars(mods: readonly InstalledMod[]): number {
  return mods.filter((m) => m.enabled && m.file_name.toLowerCase().endsWith(".jar")).length;
}

/** 副本里的文件名对回原实例的 Mod 名称；此后在原实例里启停过的，按启用态文件名对上。列表还没读到或对不上时只写文件名。 */
function nameOf(fileName: string, mods: readonly InstalledMod[] | null): string {
  if (mods === null) return fileName;
  const key = enabledFileName(fileName);
  const mod = mods.find((m) => enabledFileName(m.file_name) === key);
  return mod === undefined ? fileName : modName(mod);
}

export function BisectCard({ inst, ops, report, mods, onTab }: BisectCardProps) {
  const bisect = useCrashBisect();
  const { confirm } = useShell();
  const run = useRunner();
  const own = useLauncherSelector((st) => {
    const session = activeSession(st, inst.id);
    if (session === null) return null;
    return isLoadingPhase(session.phase) ? "loading" : "running";
  });
  const otherLoading = useLauncherSelector((st) => {
    const session = loadingSession(st);
    return session === null || session.instanceId === inst.id ? null : session.instanceId;
  });
  // 与启动同一条规矩：同时只放一局，别的实例在运行时排查同样占不到会话表的名额
  const otherRunning = useLauncherSelector((st) => {
    const session = activeSessions(st)
      .filter((x) => x.instanceId !== inst.id && !isLoadingPhase(x.phase))
      .at(-1);
    return session === undefined ? null : session.instanceId;
  });
  // 排查与结论按游戏目录区分：别的游戏目录里的同名实例不是这一个
  const gameDir = useLauncherSelector((st) => (st.settings === null ? null : st.settings.gameDir));
  const modList = mods.status === "ready" ? mods.data : null;
  const enabled = modList === null ? null : enabledJars(modList);
  const rounds = enabled === null || enabled === 0 ? null : estimateRounds(enabled);

  const active = bisect.active;
  const mine = active !== null && gameDir !== null && isBisecting(active, gameDir, inst.id) ? active : null;
  const outcome = gameDir === null ? undefined : bisectOutcomeOf(bisect, gameDir, inst.id);

  // 与后端的占用顺序一致：排查独占、游戏占用、实例锁；没有启用的 Mod 由后端报 bisect_unsupported，读到列表时提前挡住
  let blocked: string | undefined;
  if (active !== null && mine === null)
    blocked = gameDir !== null && sameGameDir(active.gameDir, gameDir) ? BISECT_COPY.blocked.otherBisect(active.versionId) : BISECT_COPY.blocked.otherDirBisect(active.versionId);
  else if (own !== null) blocked = BISECT_COPY.blocked[own];
  else if (otherLoading !== null) blocked = BISECT_COPY.blocked.otherLoading(otherLoading);
  else if (otherRunning !== null) blocked = BISECT_COPY.blocked.otherRunning(otherRunning);
  else if (ops.work !== null) blocked = BISECT_COPY.blocked.work[ops.work];
  else if (enabled === 0) blocked = BISECT_COPY.blocked.noEnabledMods;

  const begin = () => {
    void (async () => {
      const ok = await confirm({
        title: BISECT_COPY.confirmTitle(inst.name),
        confirmLabel: BISECT_COPY.confirmLabel,
        body: (
          <div className={s.confirmBody}>
            <p>{BISECT_COPY.confirmCopy}</p>
            <p>{BISECT_COPY.confirmWindows}</p>
            <p>{BISECT_COPY.confirmOffline}</p>
            <p>{rounds === null ? BISECT_COPY.confirmDurationUnknown : BISECT_COPY.confirmDuration(rounds)}</p>
          </div>
        ),
      });
      if (!ok) return;
      await run(() => {
        if (gameDir === null) throw new Error("还没读到当前的游戏目录，不能开始排查");
        return startBisect(gameDir, inst.id);
      }, BISECT_COPY.startError);
    })();
  };

  // 查询进行中的排查之前不画正文：别处可能正在排查这个实例，先画「开始」再换成进度会闪一下。还没读到当前游戏目录时
  // 分不清进度与结论是不是这个目录里的，同样不画
  let body: ReactNode = null;
  if (!bisect.ready || gameDir === null) body = null;
  else if (mine !== null) body = <RunningBody key="running" active={mine} />;
  // 结论与失败属于这个实例最近一次排查，玩家关闭或重新开始之前一直在
  else if (outcome !== undefined && outcome.kind === "finished")
    body = <ConclusionBody key="finished" inst={inst} ops={ops} bisect={outcome.report} mods={modList} blocked={blocked} onRerun={begin} onTab={onTab} />;
  else if (outcome !== undefined && outcome.kind === "failed")
    body = <FailedBody key="failed" error={outcome.error} blocked={blocked} onRetry={begin} onDismiss={() => dismissBisectOutcome(gameDir, inst.id)} />;
  else body = <IdleBody key="idle" report={report} mods={mods} enabled={enabled} rounds={rounds} blocked={blocked} onStart={begin} />;

  return (
    <Card padding="lg">
      <CardHeader icon="filter" title={BISECT_COPY.title} subtitle={BISECT_COPY.subtitle} />
      {/* 换状态时旧的原位淡出、新的淡入 */}
      <Appear>{body}</Appear>
    </Card>
  );
}

// ---------------------------------------------------------------- 开始前

function IdleBody({
  report,
  mods,
  enabled,
  rounds,
  blocked,
  onStart,
}: {
  report: CrashReportDto;
  mods: ResourceResult<InstalledMod[]>;
  enabled: number | null;
  rounds: number | null;
  blocked: string | undefined;
  onStart(): void;
}) {
  const late = report.at !== null && report.session_started_at !== null && report.at - report.session_started_at > LATE_CRASH_MS;
  let estimate: ReactNode = null;
  // Mod 列表读不出来时「日志指向的 Mod」卡已经写明并给重试，这里只省掉预计轮数
  if (mods.status === "loading") estimate = <Skeleton shape="text" width="55%" />;
  else if (enabled !== null && rounds !== null) estimate = BISECT_COPY.estimate(enabled, rounds);
  return (
    <div className={s.section}>
      <p className={s.text}>{BISECT_COPY.intro}</p>
      {estimate !== null && <p className={s.meta}>{estimate}</p>}
      {late && <Callout tone="info" fullText>{BISECT_COPY.lateCrash}</Callout>}
      <div className={s.actions}>
        <Button variant="primary" icon="play" disabledReason={blocked} onClick={onStart}>
          {BISECT_COPY.start}
        </Button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 进行中

function RunningBody({ active }: { active: ActiveBisect }) {
  const run = useRunner();
  const reflow = useReflow<HTMLDivElement>();
  const snap = active.snapshot;
  const done = snap === null ? 0 : snap.trials.length;

  let heading: string;
  let detail: string | null = null;
  if (snap === null) heading = BISECT_COPY.preparing;
  else if (snap.phase === "copying") {
    heading = BISECT_COPY.copying;
    if (snap.copy !== null) detail = BISECT_COPY.copyProgress(snap.copy.copied_bytes, snap.copy.total_bytes);
  } else if (snap.phase === "cleaning") heading = BISECT_COPY.cleaning;
  else if (snap.current === null) heading = BISECT_COPY.between;
  else {
    heading = BISECT_COPY.trialTitle(snap.current.index, snap.current.kind);
    detail = trialScopeLabel(snap.current.enabled_count, snap.current.suspects, snap.current.running);
  }
  const copy = snap !== null && snap.phase === "copying" && snap.copy !== null ? snap.copy : null;

  return (
    <div ref={reflow} className={s.section}>
      <h4 className={s.heading}>{heading}</h4>
      {detail !== null && <p className={s.meta}>{detail}</p>}
      {/* 复制完进入试跑时进度条原位淡出，下面的内容由让位接住 */}
      <Appear>
        {copy !== null && (
          <ProgressBar key="copy" value={copy.total_bytes === 0 ? null : copy.copied_bytes / copy.total_bytes} size="sm" track={active.taskId} label={BISECT_COPY.copyLabel} />
        )}
      </Appear>
      {done > 0 && <p className={s.meta}>{BISECT_COPY.trialsDone(done)}</p>}
      <div className={s.actions}>
        <Button
          icon="stop"
          loading={active.stopping}
          disabledReason={snap === null ? BISECT_COPY.preparing : undefined}
          onClick={() => void run(() => stopBisect(), BISECT_COPY.stopError)}
        >
          <LabelSlot current={active.stopping ? BISECT_COPY.stopping : BISECT_COPY.stop} options={STOP_LABELS} />
        </Button>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 结论

function ModList({ files, mods, label }: { files: readonly string[]; mods: readonly InstalledMod[] | null; label: string }) {
  return (
    <section className={s.block} aria-label={label}>
      <span className={s.blockTitle}>{label}</span>
      <ul className={s.modList}>
        {files.map((file) => {
          const name = nameOf(file, mods);
          return (
            <li key={file} className={s.modItem}>
              <span className={s.modName}>{name}</span>
              {name !== file && <code className={s.modFile}>{file}</code>}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function ConclusionBody({
  inst,
  ops,
  bisect,
  mods,
  blocked,
  onRerun,
  onTab,
}: {
  inst: InstanceSummary;
  ops: InstanceOps;
  bisect: CrashBisectReportDto;
  mods: readonly InstalledMod[] | null;
  blocked: string | undefined;
  onRerun(): void;
  onTab(tab: InstanceTab): void;
}) {
  const { copyText } = useShell();
  const reflow = useReflow<HTMLDivElement>();
  const [open, setOpen] = useState(false);
  const c = bisect.conclusion;
  const outOfMemory = bisect.trials.some((t) => t.categories.includes("out_of_memory"));
  const goMods = (
    <Button icon="mod" onClick={() => onTab("mods")}>
      {BISECT_COPY.goMods}
    </Button>
  );

  let title: string;
  let explain: string;
  let lists: ReactNode = null;
  let action: ReactNode = null;
  switch (c.kind) {
    case "found": {
      title = BISECT_COPY.foundTitle(c.culprits.length);
      explain = c.verified ? BISECT_COPY.foundVerified : BISECT_COPY.foundUnverified;
      const dependents = c.disable.filter((f) => !c.culprits.includes(f));
      lists = (
        <>
          <ModList files={c.culprits} mods={mods} label={BISECT_COPY.culprits} />
          {dependents.length > 0 && <ModList files={dependents} mods={mods} label={BISECT_COPY.dependents} />}
        </>
      );
      // 只有停用后复跑通过的结论才给一键停用：没通过的可能是偶发或漏了依赖，交给玩家在 Mod 页自己判断
      action = c.verified ? <DisableAction inst={inst} ops={ops} files={c.disable} names={c.disable.map((f) => nameOf(f, mods))} /> : goMods;
      break;
    }
    case "narrowed":
      title = BISECT_COPY.narrowedTitle(c.suspects.length);
      explain = BISECT_COPY.narrowedBody;
      lists = <ModList files={c.suspects} mods={mods} label={BISECT_COPY.suspects} />;
      action = goMods;
      break;
    case "not_reproduced":
      title = BISECT_COPY.notReproducedTitle;
      explain = BISECT_COPY.notReproducedBody;
      break;
    case "not_mod_related":
      title = BISECT_COPY.notModRelatedTitle;
      explain = BISECT_COPY.notModRelatedBody;
      break;
    case "window_closed":
      title = BISECT_COPY.windowClosedTitle;
      explain = BISECT_COPY.windowClosedBody;
      break;
  }

  return (
    <div ref={reflow} className={s.section}>
      <h4 className={s.heading}>{title}</h4>
      <p className={s.text}>{explain}</p>
      {lists}
      {outOfMemory && <Callout tone="warn" fullText>{BISECT_COPY.memoryNote}</Callout>}
      <div className={s.actions}>
        {action}
        <Button variant="ghost" disabledReason={blocked} onClick={onRerun}>
          {BISECT_COPY.rerun}
        </Button>
      </div>
      <div className={s.trialsHead}>
        <Button variant="ghost" size="sm" iconRight="chevron-down" iconRightFlipped={open} aria-expanded={open} onClick={() => setOpen((v) => !v)}>
          {BISECT_COPY.trialsToggle(bisect.trials.length)}
        </Button>
      </div>
      {/* 展开时各轮淡入落位、收起时原地淡出；下面的日志目录由让位滑过去 */}
      <Appear>
        {open && (
          <ol key="trials" className={s.trials}>
            {bisect.trials.map((t) => (
              <li key={t.index} className={s.trial}>
                <span className={s.trialIndex}>{BISECT_COPY.trialIndex(t.index)}</span>
                <span>{TRIAL_KIND_LABEL[t.kind]}</span>
                <span>{BISECT_COPY.trialEnabled(t.enabled_count)}</span>
                <span className={s.verdict} data-verdict={t.verdict}>
                  {VERDICT_LABEL[t.verdict]}
                </span>
                <span className={s.num}>{BISECT_COPY.trialDuration(t.duration_ms)}</span>
                <span className={s.clues}>{t.categories.length === 0 ? BISECT_COPY.noClues : BISECT_COPY.trialClues(t.categories.map(crashCategoryLabel))}</span>
              </li>
            ))}
          </ol>
        )}
      </Appear>
      <section className={s.block} aria-label={BISECT_COPY.logsDir}>
        <span className={s.blockTitle}>{BISECT_COPY.logsDir}</span>
        <span className={s.logs}>
          <code className={s.path}>{bisect.logs_dir}</code>
          <CopyButton text={bisect.logs_dir} label={BISECT_COPY.copyLogsDir} onCopy={copyText} feedbackMs={COPY_FEEDBACK_MS} />
        </span>
        <span className={s.meta}>{BISECT_COPY.logsDirNote}</span>
      </section>
    </div>
  );
}

/** toggleMods 逐个文件的结果里改成了的那些（入参里的文件名）。 */
function toggled(results: readonly { status: "ok" | "error"; file_name: string }[]): string[] {
  return results.flatMap((r) => (r.status === "ok" ? [r.file_name] : []));
}

/**
 * 「停用这些 Mod」：确认后批量停用原实例里的文件，完成后在原位给撤销。完成态只在这次停留在本页时有效。
 * 逐个文件的失败（例如已在别处停用过）由 toggleMods 发 warning 通知；这里只记真正停用了的，撤销也只启用回这些，
 * 别处本来就停用着的不碰。
 */
function DisableAction({ inst, ops, files, names }: { inst: InstanceSummary; ops: InstanceOps; files: readonly string[]; names: readonly string[] }) {
  const actions = useLauncherActions();
  const { confirm } = useShell();
  const run = useRunner();
  const [busy, setBusy] = useState(false);
  /** 这次停用了的文件（停用前的文件名）；一个都没停用为 null。 */
  const [disabled, setDisabled] = useState<readonly string[] | null>(null);

  const disable = () => {
    void (async () => {
      const ok = await confirm({
        title: BISECT_COPY.disableTitle(files.length),
        confirmLabel: BISECT_COPY.disableConfirm,
        body: (
          <div className={s.confirmBody}>
            <p>{BISECT_COPY.disableList(names)}</p>
            <p>{BISECT_COPY.disableBody}</p>
          </div>
        ),
      });
      if (!ok) return;
      setBusy(true);
      const outcome = await run(() => actions.toggleMods(inst.id, files, false), BISECT_COPY.disableError);
      setBusy(false);
      if (!outcome.ok) return;
      const done = toggled(outcome.value);
      if (done.length > 0) setDisabled(done);
    })();
  };

  const undo = () => {
    if (disabled === null) throw new Error("没有停用过 Mod，不能撤销");
    const back = disabled;
    setBusy(true);
    // 停用是把文件改名为 <文件名>.disabled，启用要按改名后的名字找
    void run(() => actions.toggleMods(inst.id, back.map(disabledFileName), true), BISECT_COPY.enableError).then((outcome) => {
      setBusy(false);
      if (!outcome.ok) return;
      // 没能启用回来的留在完成态里，可以再撤销一次
      const restored = new Set(toggled(outcome.value));
      const left = back.filter((f) => !restored.has(disabledFileName(f)));
      setDisabled(left.length === 0 ? null : left);
    });
  };

  return (
    <Appear>
      {disabled !== null ? (
        <span key="done" className={s.done}>
          <span className={s.doneNote}>{BISECT_COPY.disabledNote(disabled.length)}</span>
          <Button variant="ghost" loading={busy} disabledReason={ops.modsReason} onClick={undo}>
            {BISECT_COPY.undo}
          </Button>
        </span>
      ) : (
        <Button key="disable" variant="primary" icon="mod" loading={busy} disabledReason={ops.modsReason} onClick={disable}>
          {BISECT_COPY.disable}
        </Button>
      )}
    </Appear>
  );
}

// ---------------------------------------------------------------- 失败

function FailedBody({ error, blocked, onRetry, onDismiss }: { error: BisectFailure; blocked: string | undefined; onRetry(): void; onDismiss(): void }) {
  return (
    <div className={s.section}>
      <h4 className={s.heading}>{BISECT_COPY.failedTitle}</h4>
      <Callout tone="danger" fullText>
        {describeErrorRecord(error)}
      </Callout>
      <div className={s.actions}>
        <Button variant="primary" icon="refresh" disabledReason={blocked} onClick={onRetry}>
          {BISECT_COPY.retry}
        </Button>
        <Button variant="ghost" onClick={onDismiss}>
          {BISECT_COPY.dismiss}
        </Button>
      </div>
    </div>
  );
}
