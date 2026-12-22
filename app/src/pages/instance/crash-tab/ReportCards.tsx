import { useState } from "react";
import { Icon } from "../../../art/Icon";
import { EmptyArt } from "../../../art/illustrations/EmptyArt";
import {
  CRASH_CATEGORY,
  CRASH_COPY,
  CRASH_SOURCE_LABEL,
  crashCategoryLabel,
  DIAG_BUNDLE_COPY,
  EXIT_CODE_COPY,
  isJvmWarning,
  jvmWarningCopy,
  launchWarningCopy,
  lockReason,
  type CrashCategoryName,
  type LaunchWarningAction,
  type LaunchWarningActionKind,
} from "../../../copy/flows";
import { PACK_CHECK_COPY } from "../../../copy/pack-follow";
import type { InstanceSummary } from "../../../domain/adapt";
import { clock, formatDate, formatRelative } from "../../../domain/format";
import { COPY_FEEDBACK_MS } from "../../../domain/limits";
import { hasGraphicsApi, javaMajorFromDetail } from "../../../domain/rules";
import type { LaunchView } from "../../../launch/launchView";
import { useReflow } from "../../../lib/reflow";
import { useNav, useShell } from "../../../shell/shell";
import { useLauncherSelector, useNow } from "../../../state/launcher";
import { useInstanceSettings, type CrashClueDto, type CrashReportDto } from "../../../state/queries/instance";
import type { InstanceTab } from "../../../state/route";
import { Appear } from "../../../ui/Appear";
import { Button, type ButtonVariant, type ControlSize } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CopyButton } from "../../../ui/KV";
import { Tag } from "../../../ui/Tag";
import { Tooltip } from "../../../ui/Tooltip";
import { useExportDiagnosticBundle } from "../../shared/useExportDiagnosticBundle";
import { CRASH_PAGE_COPY, matchedLineLabel, SETTINGS_COPY } from "../copy";
import styles from "../instance.module.css";
import { jvmWarningPlace } from "../jvm-args-place";
import { jvmTokens } from "../model";
import type { InstanceOps } from "../ops";
import { FolderButton } from "../parts";

export function isManualCrash(report: CrashReportDto): boolean {
  return report.diagnoses.some((d) => d.category === "manual_debug_crash");
}

// ---------------------------------------------------------------- 摘要

export function SummaryCard({ inst, queryId, ops, view, report, crashActive, onTab, onRename }: { inst: InstanceSummary; queryId: string | null; ops: InstanceOps; view: LaunchView; report: CrashReportDto; crashActive: boolean; onTab(tab: InstanceTab): void; onRename(): void }) {
  const now = useNow(30_000);
  const { tier } = useShell();
  const reflow = useReflow<HTMLDivElement>();
  const textReflow = useReflow<HTMLDivElement>();
  const [ranAfter, setRanAfter] = useState<number | null>(null);
  if (report.at === null) throw new Error(`实例 ${inst.id} 的崩溃报告缺少崩溃时刻`);
  const labels = report.diagnoses.map((d) => crashCategoryLabel(d.category));
  const unique = labels.filter((l, i) => labels.indexOf(l) === i);
  const relative = formatRelative(report.at, now);
  const checking = view.kind === "checking";
  const rerunning = view.kind === "loading" || view.kind === "running";
  const manual = isManualCrash(report);
  // 停在本页时游戏又跑起来过：这份报告之后已经正常启动过一次。正常退出后要等实例列表重读才知道上次游玩，
  // 那段空档里 crashActive 还是旧值，提示会先撤走、再以过期态出现，来回跳两次。又崩了一次不算：新报告随后就到
  if (view.kind === "running" && ranAfter !== report.at) setRanAfter(report.at);
  else if (view.kind === "crashed" && ranAfter !== null) setRanAfter(null);
  const stale = !crashActive || ranAfter === report.at;

  return (
    <Card padding="lg">
      <div ref={reflow} className={styles.summaryBody}>
        {/* 三种说明各自一个键：换说明时旧的原位淡出、新的淡入；出现或撤走时下面的摘要滑过去 */}
        <Appear>
          {checking ? (
            <Callout key="checking" tone="info">
              {PACK_CHECK_COPY.checking}
            </Callout>
          ) : rerunning ? (
            <Callout key="running" tone="info">
              {CRASH_PAGE_COPY.runningAgain}
            </Callout>
          ) : (
            stale && (
              <Callout key="stale" tone="info">
                {CRASH_PAGE_COPY.stale(relative)}
              </Callout>
            )
          )}
        </Appear>
        <div className={styles.crashHead}>
          <EmptyArt scene={manual ? "charm" : "error"} size={tier === "compact" ? 72 : 88} />
          {/* 扫描文件展开收起时，下面的启动提醒滑过去 */}
          <div ref={textReflow} className={styles.crashText}>
            <span className={styles.crashEyebrow}>
              <span className={styles.dangerDot} aria-hidden="true" />
              <Tooltip content={`${formatDate(report.at)} ${clock(report.at)}`} sub={report.exit_code_note === null ? undefined : EXIT_CODE_COPY[report.exit_code_note.kind].explain} wrap>
                <span tabIndex={0}>{CRASH_COPY.exitLine(relative, report.exit_code, report.exit_code_note)}</span>
              </Tooltip>
            </span>
            {manual ? (
              <h2 className={styles.crashTitle}>
                {CRASH_CATEGORY.manual_debug_crash.title}
                <span className={styles.soft}>{` ${CRASH_COPY.manualNote}`}</span>
              </h2>
            ) : (
              <h2 className={styles.crashTitle}>
                {unique.length > 0 ? CRASH_PAGE_COPY.clueCount(report.diagnoses.length) : CRASH_COPY.noClueTitle}
                <span className={styles.soft}>{unique.length > 0 ? CRASH_PAGE_COPY.clueTail(unique) : CRASH_PAGE_COPY.noClueTail(CRASH_COPY.noClueExplain)}</span>
              </h2>
            )}
            <ScannedFiles files={report.scanned_files} logPath={report.log_path} ops={ops} />
            {report.warnings.length > 0 && <LaunchWarnings warnings={report.warnings} queryId={queryId} ops={ops} onTab={onTab} onRename={onRename} />}
          </div>
          <div className={styles.crashActions}>
            <Button variant="ghost" size="sm" icon="terminal" onClick={() => onTab("logs")}>
              {CRASH_PAGE_COPY.fullLog}
            </Button>
            <ExportBundleButton instanceId={inst.id} variant="ghost" size="sm" />
          </div>
        </div>
      </div>
    </Card>
  );
}

/**
 * 导出诊断包：收此实例与落樱自身的日志和环境，脱敏后写成一个 zip。实例尚未装好（queryId 为 null）时崩溃报告不读，
 * 摘要卡与空状态都不出现，按钮随之不画，所以这里不另判。
 */
export function ExportBundleButton({ instanceId, variant, size }: { instanceId: string; variant?: ButtonVariant; size?: ControlSize }) {
  const bundle = useExportDiagnosticBundle();
  return (
    <Tooltip content={DIAG_BUNDLE_COPY.instanceHint} wrap>
      <Button variant={variant} size={size} icon="archive" loading={bundle.busy} onClick={() => void bundle.start(instanceId)}>
        {DIAG_BUNDLE_COPY.action}
      </Button>
    </Tooltip>
  );
}

type ScannedFile = CrashReportDto["scanned_files"][number];

/** 路径过长时从中间省略：目录部分可以缩，文件名留全。 */
function splitPath(path: string): { dir: string; file: string } {
  const cut = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return { dir: path.slice(0, cut + 1), file: path.slice(cut + 1) };
}

function ScannedPath({ path }: { path: string }) {
  const { dir, file } = splitPath(path);
  return (
    <Tooltip content={<span className={styles.tipPath}>{path}</span>} wrap>
      <code tabIndex={0} className={styles.scanPath}>
        <span className={styles.scanDir}>{dir}</span>
        <span className={styles.scanFile}>{file}</span>
      </code>
    </Tooltip>
  );
}

/** 只扫了会话日志时直接写它的路径；还扫了别的文件时收成一行，一键尝试不会被一串路径挤出首屏。 */
function ScannedFiles({ files, logPath, ops }: { files: readonly ScannedFile[]; logPath: string | null; ops: InstanceOps }) {
  const { copyText } = useShell();
  const [open, setOpen] = useState(false);
  const openLogs = <FolderButton ops={ops} target="session_logs" label={SETTINGS_COPY.open} size="sm" />;
  if (files.every((file) => file.path === logPath)) {
    if (logPath === null) return null;
    return (
      <span className={styles.crashPath}>
        <Icon name="file" size={14} />
        <ScannedPath path={logPath} />
        <CopyButton text={logPath} label={CRASH_PAGE_COPY.copyPath} onCopy={copyText} feedbackMs={COPY_FEEDBACK_MS} />
        {openLogs}
      </span>
    );
  }
  return (
    <section className={styles.scanBlock} aria-label={CRASH_PAGE_COPY.scannedTitle}>
      <Button variant="ghost" size="sm" className={styles.scanToggle} iconRight="chevron-down" iconRightFlipped={open} aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        {CRASH_PAGE_COPY.scannedToggle(files.length)}
      </Button>
      <Appear>
        {open && (
          <ul key="files" className={styles.scanList}>
            {files.map((file) => (
              <li key={`${file.kind}:${file.path}`} className={styles.scanRow}>
                <span className={styles.scanKind}>{CRASH_SOURCE_LABEL[file.kind]}</span>
                <ScannedPath path={file.path} />
                <CopyButton text={file.path} label={CRASH_PAGE_COPY.copyScannedPath} onCopy={copyText} feedbackMs={COPY_FEEDBACK_MS} />
                {file.path === logPath && openLogs}
              </li>
            ))}
          </ul>
        )}
      </Appear>
    </section>
  );
}

/**
 * JVM 参数的提醒按参数写在哪补上位置与按钮。两处的参数还没读到时出处未知：先只说问题，不给一个随后会换地方的按钮；
 * 实例设置读不出来就分不清，两处都说。
 */
function useWarningCopy(warnings: CrashReportDto["warnings"], queryId: string | null) {
  const settings = useInstanceSettings(warnings.some(isJvmWarning) ? queryId : null);
  const globalArgs = useLauncherSelector((s) => (s.settings === null ? null : s.settings.globalJvmArgs));
  return (code: CrashReportDto["warnings"][number]): { title: string; body: string; actions: readonly LaunchWarningAction[] } => {
    const { title, body, action } = launchWarningCopy(code);
    if (!isJvmWarning(code)) return { title, body, actions: [action] };
    if (settings.status === "error") return { title, ...jvmWarningCopy(code, "both") };
    if (settings.status === "loading" || globalArgs === null) return { title, body, actions: [] };
    return { title, ...jvmWarningCopy(code, jvmWarningPlace(code, { instance: jvmTokens(settings.data.jvmArgs), global: globalArgs })) };
  };
}

function LaunchWarnings({ warnings, queryId, ops, onTab, onRename }: { warnings: CrashReportDto["warnings"]; queryId: string | null; ops: InstanceOps; onTab(tab: InstanceTab): void; onRename(): void }) {
  const { go } = useNav();
  const copyOf = useWarningCopy(warnings, queryId);
  const renameLock = lockReason(ops.locks.rename, "rename");
  const act = (kind: LaunchWarningActionKind) => {
    switch (kind) {
      case "change_game_dir":
        go({ page: "settings", section: "storage" });
        return;
      case "rename_instance":
        onRename();
        return;
      case "manage_accounts":
        go({ page: "accounts" });
        return;
      case "instance_settings":
        onTab("settings");
        return;
      case "global_settings":
        go({ page: "settings", section: "game" });
        return;
      case "open_mods":
        onTab("mods");
        return;
      case "repair_instance":
        ops.repair();
        return;
    }
  };
  const blocked: Partial<Record<LaunchWarningActionKind, string>> = { rename_instance: renameLock, repair_instance: ops.repairReason };
  // 后端每种提醒至多记一次，按启动阶段的先后排；这里只防重复的键
  const unique = warnings.filter((w, i) => warnings.indexOf(w) === i);
  return (
    <section className={styles.crashBlock} aria-label={CRASH_PAGE_COPY.warningsTitle}>
      <span className={styles.crashBlockTitle}>{CRASH_PAGE_COPY.warningsTitle}</span>
      {/* 一张卡片至多一条局部提示，那一条留给过期与再次运行的说明；提醒可能有多条，逐行列出 */}
      <ul className={styles.warnList}>
        {unique.map((code) => {
          const copy = copyOf(code);
          return (
            <li key={code} className={styles.warnRow}>
              <Icon name="alert" size={16} className={styles.warnIcon} />
              <span className={styles.warnText}>
                <span className={styles.warningTitle}>{copy.title}</span>
                {copy.body}
              </span>
              {copy.actions.map((action) => (
                <Button key={action.kind} size="sm" disabledReason={blocked[action.kind]} onClick={() => act(action.kind)}>
                  {action.label}
                </Button>
              ))}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

// ---------------------------------------------------------------- 线索

export function ClueCard({
  index,
  clue,
  report,
  required,
  mcVersion,
}: {
  index: number;
  clue: CrashClueDto;
  report: CrashReportDto;
  required: number | null;
  mcVersion: string | null;
}) {
  const label = crashCategoryLabel(clue.category);
  const copy = CRASH_CATEGORY[clue.category as CrashCategoryName];
  const fromDetail = javaMajorFromDetail(clue.detail);
  const explain = copy.explain({
    detail: clue.detail,
    currentJava: report.java === null ? null : report.java.major,
    requiredJava: fromDetail === null ? required : fromDetail,
    maxMemoryMb: report.max_memory_mb,
    exitCode: report.exit_code,
    exitNote: report.exit_code_note,
    graphicsApi: hasGraphicsApi(mcVersion),
  });
  return (
    <Card padding="lg">
      <div className={styles.clueHead}>
        <span className={styles.clueIndex}>{CRASH_COPY.clueIndex(index + 1)}</span>
        <Tag tone="danger" size="sm">
          {label}
        </Tag>
        {clue.detail !== null && (
          <Tag tone="outline" size="sm">
            {clue.detail}
          </Tag>
        )}
      </div>
      <h3 className={styles.clueTitle}>{copy.title}</h3>
      <p className={styles.clueExplain}>
        <Icon name="sparkle" size={16} />
        <span>{explain}</span>
      </p>
      {clue.source === "exit_code" ? <ExitCodeLine report={report} /> : <MatchedLines clue={clue} source={clue.source} />}
    </Card>
  );
}

function MatchedLines({ clue, source }: { clue: CrashClueDto; source: Exclude<CrashClueDto["source"], "exit_code"> }) {
  return (
    <div className={styles.matched}>
      <span className={styles.soft}>{matchedLineLabel(clue.line, source)}</span>
      <div className={styles.matchedBox}>
        {clue.context.map((line, i) => (
          <div key={i} className={styles.matchedLine}>
            {line}
          </div>
        ))}
        <div className={styles.matchedLine} data-hit="">
          {clue.matched}
        </div>
      </div>
    </div>
  );
}

/** 只有退出码的线索没有可画的日志行，改写一行退出码。后端只对认得的退出码给这种线索，说明必然在。 */
function ExitCodeLine({ report }: { report: CrashReportDto }) {
  const note = report.exit_code_note;
  if (note === null) throw new Error(`退出码 ${String(report.exit_code)} 给出了退出码线索，却没有退出码说明`);
  return <code className={styles.exitCodeLine}>{CRASH_PAGE_COPY.exitCodeLine(note.code, note.hex)}</code>;
}
