// 崩溃诊断：顶部是这次崩溃的摘要（参与扫描的文件、这次启动时的提醒）；左列逐条线索（类别、解释、命中的日志行与前两行，
// 只有退出码时改写退出码），右列是按线索推出的一键尝试与「日志指向」的 Mod。规则命中只是线索，文案一律写「日志指向」，不写「导致」；
// 线索全部只来自退出码时摘要写「退出码指向」。手动触发的崩溃不画线索和一键尝试，独立的 Mod 排查仍可用。
// 摘要卡与从没崩溃过的空状态都有「导出诊断包」：启动失败没留下崩溃报告时也要能导。
// 本页不放第二个启动胶囊：重新启动用头图的胶囊。

import { useEffect } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import type { LaunchView } from "../../launch/launchView";
import { useReflow } from "../../lib/reflow";
import { useLauncherActions } from "../../state/launcher";
import { useInstanceMods, type CrashReportDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import type { InstanceTab } from "../../state/route";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { EmptyState } from "../../ui/EmptyState";
import { Loadable } from "../../ui/Loadable";
import { Skeleton } from "../../ui/Skeleton";
import { BisectCard } from "./BisectCard";
import { CRASH_PAGE_COPY, MODS_COPY } from "./copy";
import { useRequiredMajor } from "./hooks";
import styles from "./instance.module.css";
import type { InstanceOps } from "./ops";
import { loadableView, ModuleError, SlowHint, useModuleView } from "./parts";
import { isManualCrash, SummaryCard, ExportBundleButton, ClueCard } from "./crash-tab/ReportCards";
import { FixesCard, SuspectsCard, useModSwitches } from "./crash-tab/ActionCards";
import { useHasBisectRecord } from "./crash-tab/useHasBisectRecord";

export interface CrashTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  view: LaunchView;
  crash: ResourceResult<CrashReportDto | null>;
  crashActive: boolean;
  onTab(tab: InstanceTab): void;
  /** 进入头图的就地改名。 */
  onRename(): void;
}

export function CrashTab({ inst, queryId, ops, view, crash, crashActive, onTab, onRename }: CrashTabProps) {
  const actions = useLauncherActions();
  // 从「查看诊断」进来时收起崩溃态：报告已经落盘，不会丢
  const crashedId = view.kind === "crashed" ? view.session.taskId : null;
  useEffect(() => {
    if (crashedId !== null) actions.dismissSession(crashedId);
  }, [actions, crashedId]);
  const load = useModuleView(crash);

  // 等待期里骨架卡照常占位、看不见，而不是先画一张空卡；读到后报告、空状态或错误在原位淡入，骨架叠在上面淡出。
  // 慢提示放在骨架层外面：骨架层对读屏隐藏
  return (
    <div className={styles.stack}>
      <Loadable
        view={loadableView(load.view)}
        skeleton={
          <Card padding="lg">
            <Skeleton shape="text" lines={4} />
          </Card>
        }
      >
        {() => {
          if (crash.status === "loading") throw new Error("加载门放行时崩溃报告不可能还在读取");
          if (crash.status === "error") {
            return (
              <Card padding="lg">
                <ModuleError title={CRASH_PAGE_COPY.error} error={crash.error} onRetry={crash.reload} />
              </Card>
            );
          }
          return <ReportView inst={inst} queryId={queryId} ops={ops} view={view} report={crash.data} crashActive={crashActive} onTab={onTab} onRename={onRename} />;
        }}
      </Loadable>
      <SlowHint slow={load.slow} />
    </div>
  );
}

function ReportView({
  inst,
  queryId,
  ops,
  view,
  report,
  crashActive,
  onTab,
  onRename,
}: Omit<CrashTabProps, "crash"> & { report: CrashReportDto | null }) {
  // 摘要卡顶部的提示条来去时，下面的线索与一键尝试整块滑过去
  const reflow = useReflow<HTMLDivElement>();
  return (
    <div ref={reflow} className={styles.stack}>
      {report === null ? (
        <Card padding="lg">
          <EmptyState
            scene="charm"
            titleAs="h2"
            title={CRASH_PAGE_COPY.emptyTitle}
            body={inst.loader === "vanilla" ? CRASH_PAGE_COPY.emptyBody : MODS_COPY.bisectWithoutReport}
            action={
              <>
                <Button icon="terminal" onClick={() => onTab("logs")}>
                  {CRASH_PAGE_COPY.viewLogs}
                </Button>
                <ExportBundleButton instanceId={inst.id} />
              </>
            }
          />
        </Card>
      ) : (
        <SummaryCard inst={inst} queryId={queryId} ops={ops} view={view} report={report} crashActive={crashActive} onTab={onTab} onRename={onRename} />
      )}
      {report === null || isManualCrash(report) ? (
        <StandaloneBisect inst={inst} queryId={queryId} ops={ops} onTab={onTab} />
      ) : (
        <ReportDetails inst={inst} queryId={queryId} ops={ops} report={report} onTab={onTab} onRename={onRename} />
      )}
    </div>
  );
}

// 排查卡只用报告的时间判断是否提醒崩溃发生得较晚。无报告和手动触发都没有可供判断的故障会话。
const NO_CRASH_SESSION: CrashReportDto = {
  at: null,
  session_started_at: null,
  exit_code: null,
  exit_code_note: null,
  log_path: null,
  diagnoses: [],
  suspects: [],
  java: null,
  max_memory_mb: null,
  warnings: [],
  scanned_files: [],
};

function StandaloneBisect({ inst, queryId, ops, onTab }: Pick<CrashTabProps, "inst" | "queryId" | "ops" | "onTab">) {
  const hasRecord = useHasBisectRecord(inst.id);
  const visible = inst.loader !== "vanilla" || hasRecord;
  const mods = useInstanceMods(visible ? queryId : null);
  return (
    <Appear>
      {visible && mods.status === "error" && (
        <Card key="mods-error" padding="lg">
          <ModuleError title={CRASH_PAGE_COPY.modsError} error={mods.error} onRetry={mods.reload} />
        </Card>
      )}
      {visible && <BisectCard key="bisect" inst={inst} ops={ops} report={NO_CRASH_SESSION} mods={mods} onTab={onTab} />}
    </Appear>
  );
}

function ReportDetails({ inst, queryId, ops, report, onTab, onRename }: Omit<CrashTabProps, "crash" | "view" | "crashActive"> & { report: CrashReportDto }) {
  const modded = inst.loader !== "vanilla";
  const mods = useInstanceMods(modded ? queryId : null);
  const required = useRequiredMajor(inst);
  const modList = mods.status === "ready" ? mods.data : [];
  const switches = useModSwitches(inst.id, mods.status === "ready" ? mods.data : null);
  // 两列各自让位：线索卡的解释等到游戏版本要求的 Java 才改写；一键尝试的骨架换成行、处理办法展开收起，
  // 「日志指向的 Mod」都从原位置滑过去
  const clues = useReflow<HTMLDivElement>();
  const side = useReflow<HTMLDivElement>();

  return (
    <div className={styles.crashGrid}>
      <div ref={clues} className={styles.stack}>
        {report.diagnoses.map((clue, i) => (
          <ClueCard
            key={`${clue.category}-${clue.line}-${i}`}
            index={i}
            clue={clue}
            report={report}
            required={required.status === "ready" ? required.value : null}
            mcVersion={inst.mcVersion}
          />
        ))}
      </div>
      <div ref={side} className={styles.stack}>
        {/* 推一次就定住的一键尝试只属于这一份报告：停在本页时又崩了一次，按新报告从头推，上一份的完成态与撤销不再适用 */}
        <FixesCard
          key={report.at}
          inst={inst}
          queryId={queryId}
          ops={ops}
          report={report}
          mods={modList}
          modsReady={!modded || mods.status === "ready"}
          modsError={modded && mods.status === "error" ? mods : null}
          switches={switches}
          onTab={onTab}
          onRename={onRename}
        />
        {modded && <SuspectsCard ops={ops} report={report} mods={mods} switches={switches} />}
        {modded ? (
          <BisectCard inst={inst} ops={ops} report={report} mods={mods} onTab={onTab} />
        ) : (
          <StandaloneBisect inst={inst} queryId={queryId} ops={ops} onTab={onTab} />
        )}
      </div>
    </div>
  );
}
