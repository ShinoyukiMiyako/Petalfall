import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { useRef, useState, type ReactNode } from "react";
import { KindTile } from "../../../art/illustrations/FeatureTile";
import { hueOf } from "../../../art/illustrations/seed";
import { ACTION_ERROR } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { useLoadingGate } from "../../../lib/loading-gate";
import { popMark } from "../../../lib/motion";
import { useReflow } from "../../../lib/reflow";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { useGpuAdapters, useJavaRuntimes } from "../../../state/queries/catalog";
import { useInstanceSettings, type CrashReportDto, type InstalledMod } from "../../../state/queries/instance";
import type { ResourceResult } from "../../../state/resource";
import type { InstanceTab } from "../../../state/route";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { Loadable } from "../../../ui/Loadable";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { Thumb } from "../../../ui/Thumb";
import { Toggle } from "../../../ui/Toggle";
import { CRASH_PAGE_COPY, CRASH_READ_ERROR, MODS_COPY, suspectToggleLabel } from "../copy";
import { useMemoryInfo, useRequiredMajor } from "../hooks";
import styles from "../instance.module.css";
import { crashFixes, crashFixKey, disabledFileName, enabledFileName, hasGraphicsClue, matchSuspect, modName, offersOpengl, type CrashFix } from "../model";
import type { InstanceOps } from "../ops";
import { ModuleError } from "../parts";
import { type Done, FixRow } from "./FixRow";

// ---------------------------------------------------------------- 一键尝试

export function FixesCard({
  inst,
  queryId,
  ops,
  report,
  mods,
  modsReady,
  modsError,
  switches,
  onTab,
  onRename,
}: {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  report: CrashReportDto;
  mods: readonly InstalledMod[];
  modsReady: boolean;
  /** Mod 列表读不出来（原版实例不读，为 null）：一键尝试要按已装 Mod 推，读不出就推不了。 */
  modsError: ResourceResult<InstalledMod[]> | null;
  switches: ModSwitches;
  onTab(tab: InstanceTab): void;
  onRename(): void;
}) {
  const settings = useInstanceSettings(queryId);
  const memory = useMemoryInfo(inst, settings, queryId);
  const runtimes = useJavaRuntimes();
  const required = useRequiredMajor(inst);
  // 改用独立显卡只跟显卡线索走：别的崩溃不去查显卡，查显卡失败也不该挡住它们的一键尝试
  const graphics = hasGraphicsClue(report);
  const gpu = useGpuAdapters(graphics);
  const preferDedicatedGpu = useLauncherSelector((s) => (s.settings === null ? null : s.settings.preferDedicatedGpu));
  const globalJvmArgs = useLauncherSelector((s) => (s.settings === null ? null : s.settings.globalJvmArgs));
  // 完成态只在这次停留在本页时有效：离开再回来，按当时的设置重新推一遍
  const [done, setDone] = useState<ReadonlyMap<string, Done>>(new Map());
  const [frozen, setFrozen] = useState<CrashFix[] | null>(null);

  const rows = useReflow<HTMLUListElement>();

  // 推一次就定住：点了「停用」之后 Mod 列表会变，再推会让刚完成的那一行消失；改用独立显卡之后独显偏好变了，同理。
  // 在渲染里推、不经 effect：输入到齐的这一次渲染就画出行，不先提交一帧骨架
  const derived =
    frozen === null &&
    settings.status === "ready" &&
    memory.status === "ready" &&
    runtimes.status === "ready" &&
    required.status === "ready" &&
    modsReady &&
    (!graphics || gpu.status === "ready") &&
    preferDedicatedGpu !== null &&
    globalJvmArgs !== null
      ? crashFixes(report, {
          mcVersion: inst.mcVersion,
          memoryMb: memory.value.effectiveMb,
          followsGlobal: memory.value.followsGlobal,
          physicalMb: memory.value.advice.total_mb,
          jvmArgs: settings.data.jvmArgs,
          globalJvmArgs,
          mods,
          runtimes: runtimes.data,
          requiredJava: required.value,
          gpu: gpu.status === "ready" ? gpu.data : null,
          preferDedicatedGpu,
        })
      : null;
  if (derived !== null) setFrozen(derived);
  const fixes = derived === null ? frozen : derived;

  // 推一键尝试要的每一样都可能读不出来；漏掉任何一样，ready 永远等不到，卡片就一直停在骨架上。
  // 实例设置读不出来时内存也跟着报同一个错，所以设置排在内存前面，标题才对得上真正没读出来的那一样
  const failure = firstFailure([
    [CRASH_READ_ERROR.settings, settings],
    [CRASH_READ_ERROR.memory, memory],
    [CRASH_READ_ERROR.javaList, runtimes],
    [CRASH_READ_ERROR.javaRequired, required],
    [CRASH_READ_ERROR.mods, modsError],
    [CRASH_READ_ERROR.gpu, graphics ? gpu : null],
  ]);
  // 与模块级加载同一口径：300 ms 内推出来就不出骨架（照样按行占位，只是看不见），骨架出现后至少停留 300 ms 再与行交叉淡化
  const gate = useLoadingGate(failure === null && (fixes === null || settings.status !== "ready"));

  return (
    <Card padding="lg">
      <CardHeader icon="zap" title={CRASH_PAGE_COPY.fixesTitle} subtitle={CRASH_PAGE_COPY.fixesSubtitle} />
      {failure !== null ? (
        <ModuleError title={failure.title} error={failure.error} onRetry={failure.reload} />
      ) : (
        <Loadable view={gate.view} skeleton={<RowSkeletons count={fixSkeletonRows(report, inst.mcVersion)} lead={FIX_LEAD_SKELETON} trail={FIX_TRAIL_SKELETON} />}>
          {() => {
            if (fixes === null || settings.status !== "ready") throw new Error("加载门放行时一键尝试不可能还没推出来");
            return (
              <ul ref={rows} className={styles.rows}>
                {fixes.map((fix) => {
                  const key = crashFixKey(fix);
                  const state = done.get(key);
                  return (
                    <FixRow
                      key={key}
                      fix={fix}
                      inst={inst}
                      ops={ops}
                      settings={settings.data}
                      switches={switches}
                      done={state === undefined ? null : state}
                      onDone={(d) => setDone((m) => new Map(m).set(key, d))}
                      onUndone={() =>
                        setDone((m) => {
                          const next = new Map(m);
                          next.delete(key);
                          return next;
                        })
                      }
                      onTab={onTab}
                      onRename={onRename}
                    />
                  );
                })}
              </ul>
            );
          }}
        </Loadable>
      )}
    </Card>
  );
}

/** 骨架最多画这么多行：多出的条数由让位接住。 */
const ROW_SKELETON_LIMIT = 6;

/**
 * 一键尝试的骨架画几行：按线索类别推，同类只出一行，显卡驱动与本地崩溃共用一行处理办法、能改用 OpenGL 时再多一行，
 * 手动崩溃与本机连接没有可做的，末尾恒有「对照完整日志」。个别类别要看已装 Mod 才知道出不出行，这里按出算，差的一两行由让位接住。
 */
export function fixSkeletonRows(report: CrashReportDto, mcVersion: string | null): number {
  const kinds = new Set<string>(offersOpengl(report, mcVersion) ? ["use_opengl"] : []);
  for (const clue of report.diagnoses) {
    if (clue.category === "manual_debug_crash" || clue.category === "loopback_unavailable") continue;
    kinds.add(clue.category === "graphics_driver" || clue.category === "intel_graphics_driver" || clue.category === "native_crash" ? "driver_steps" : clue.category);
  }
  return Math.min(kinds.size + 1, ROW_SKELETON_LIMIT);
}

const FIX_LEAD_SKELETON = <Skeleton shape="block" width={30} height={30} radius="sm" />;
const FIX_TRAIL_SKELETON = <Skeleton shape="block" width={72} height={30} radius="sm" />;
const SUSPECT_LEAD_SKELETON = <Skeleton shape="square" size={40} />;
const SUSPECT_TRAIL_SKELETON = <Skeleton shape="block" width={40} height={24} radius="pill" />;

/** 行骨架：与真实行同一套行类（行高 52、标题与说明各一行），前导与尾部照真实控件的尺寸给。 */
function RowSkeletons({ count, lead, trail, mono = false }: { count: number; lead: ReactNode; trail: ReactNode; mono?: boolean }) {
  return (
    <div className={styles.rows}>
      {Array.from({ length: count }, (_, i) => (
        <div key={i} className={styles.row}>
          {lead}
          <div className={styles.rowMain}>
            <span className={styles.rowTitle}>
              <Skeleton shape="text" width="45%" />
            </span>
            <span className={mono ? styles.modFile : styles.rowSub}>
              <Skeleton shape="text" width="70%" />
            </span>
          </div>
          {trail}
        </div>
      ))}
    </div>
  );
}

type Readable = { status: "loading" | "ready" } | { status: "error"; error: Error; reload(): void };

/** 按顺序取第一样读不出来的输入，带上说明它的标题；原版实例不读 Mod 列表，那一项传 null。 */
function firstFailure(inputs: readonly (readonly [string, Readable | null])[]): { title: string; error: Error; reload(): void } | null {
  for (const [title, input] of inputs) {
    if (input !== null && input.status === "error") return { title, error: input.error, reload: input.reload };
  }
  return null;
}

// ---------------------------------------------------------------- 日志指向的 Mod

export function SuspectsCard({ ops, report, mods, switches }: { ops: InstanceOps; report: CrashReportDto; mods: ResourceResult<InstalledMod[]>; switches: ModSwitches }) {
  const actions = useLauncherActions();
  const lock = ops.modsReason;
  // 行内状态标签从 0.6 弹出（pop），与开关拇指的滑动同一拍落定；减少动画时只淡入淡出
  const tagMark = useReducedMotionConfig() === true ? popMark.reduced : popMark.tag;

  const toggle = (mod: InstalledMod) => {
    const name = modName(mod);
    const next = !switches.of(mod).enabled;
    void switches.set([mod.file_name], next).then((ok) => {
      if (!ok) return;
      if (next) actions.toast("info", CRASH_PAGE_COPY.enabledToast([name]));
      else actions.toast("info", CRASH_PAGE_COPY.disabledToast([name]), CRASH_PAGE_COPY.suspectDisabledBody);
    });
  };

  // 与一键尝试同一口径的加载门；骨架按报告点名的条数画，扫盘回来时行数不变
  const gate = useLoadingGate(mods.status === "loading");
  const named = report.suspects.length;
  const skeleton =
    named === 0 ? (
      <p className={styles.soft}>
        <Skeleton shape="text" width="60%" />
      </p>
    ) : (
      <RowSkeletons count={Math.min(named, ROW_SKELETON_LIMIT)} lead={SUSPECT_LEAD_SKELETON} trail={SUSPECT_TRAIL_SKELETON} mono />
    );

  return (
    <Card padding="lg">
      <CardHeader icon="bug" title={CRASH_PAGE_COPY.suspectsTitle} subtitle={CRASH_PAGE_COPY.suspectsSubtitle} />
      <Loadable view={gate.view} skeleton={skeleton}>
        {() => {
          if (mods.status === "loading") throw new Error("加载门放行时 Mod 列表不可能还在读取");
          if (mods.status === "error") return <ModuleError title={CRASH_READ_ERROR.mods} error={mods.error} onRetry={mods.reload} />;
          if (named === 0) return <p className={styles.soft}>{CRASH_PAGE_COPY.suspectsNone}</p>;
          return (
            <ul className={styles.rows}>
              {report.suspects.map((s) => {
                const mod = matchSuspect(s, mods.data);
                const name = mod === null ? s.mod_id : modName(mod);
                const state = mod === null ? null : switches.of(mod);
                return (
                  <li key={`${s.mod_id}:${s.file_name === null ? "" : s.file_name}`} className={styles.row}>
                    {mod === null || state === null ? (
                      <KindTile kind="unknown" />
                    ) : (
                      <Thumb url={mod.icon_url} kind="mod" hue={hueOf(mod.metadata === null ? mod.file_name : mod.metadata.mod_id)} size={40} inactive={!state.enabled} />
                    )}
                    <div className={styles.rowMain}>
                      <span className={styles.rowTitle}>
                        <span className={styles.ellipsis}>{name}</span>
                        {/* 「已停用」随开关弹出、淡出；退场时立即让出位置，名称不等它淡完才伸回去。挂载时就在的不弹 */}
                        <AnimatePresence initial={false} mode="popLayout">
                          {state !== null && !state.enabled && (
                            <motion.span key="off" className={styles.tagMark} initial={tagMark.initial} animate={tagMark.animate} exit={tagMark.exit}>
                              <Tag size="sm">{CRASH_PAGE_COPY.disabledTag}</Tag>
                            </motion.span>
                          )}
                        </AnimatePresence>
                      </span>
                      <code className={styles.modFile}>{s.file_name === null ? CRASH_PAGE_COPY.noFileName : s.file_name}</code>
                    </div>
                    {mod === null || state === null ? (
                      <Tag size="sm" tone="outline">
                        {CRASH_PAGE_COPY.notInList}
                      </Tag>
                    ) : (
                      <Toggle
                        checked={state.enabled}
                        onChange={() => toggle(mod)}
                        ariaLabel={suspectToggleLabel(name, state.enabled)}
                        disabledReason={lock !== undefined ? lock : state.pending ? MODS_COPY.togglePending : undefined}
                      />
                    )}
                  </li>
                );
              })}
            </ul>
          );
        }}
      </Loadable>
    </Card>
  );
}

// ---------------------------------------------------------------- Mod 启停

export interface ModSwitches {
  /** 列表里这一项此刻的启停态：成功之后、重扫回来之前按改好的算；请求还没回来时 pending。 */
  of(mod: InstalledMod): { enabled: boolean; pending: boolean };
  /** 这几个文件里有没有启停还没回来的。 */
  pending(fileNames: readonly string[]): boolean;
  /** 依次启停，按盘上的名字调后端；某一项失败就停下，已成功的照样记下。返回是否全部成功。 */
  set(fileNames: readonly string[], enabled: boolean): Promise<boolean>;
}

/**
 * 启停以改名实现。成功之后、mods 目录重扫回来之前，列表还是按旧文件名与旧启停态画的：这期间再点，会拿旧名字和旧状态调后端，
 * 目标文件已经存在，后端报 mod_state_conflict。所以记下盘上的新名字，只对记下时的那份列表有效，重扫落定即作废；
 * 请求还没回来时盘上是哪个名字未知，那个文件不能再点。一键尝试与「日志指向的 Mod」两张卡会改到同一个文件，共用这一份记录。
 */
export function useModSwitches(instanceId: string, mods: readonly InstalledMod[] | null): ModSwitches {
  const actions = useLauncherActions();
  const run = useRunner();
  // 渲染用的是 state；同一帧里连点两下时 state 还没更新，挡第二下靠这份同步的集合
  const inFlight = useRef(new Set<string>());
  const [pending, setPending] = useState<ReadonlyMap<string, boolean>>(new Map());
  const [landed, setLanded] = useState<{ base: readonly InstalledMod[] | null; files: ReadonlyMap<string, { fileName: string; enabled: boolean }> }>({ base: null, files: new Map() });

  // 一键尝试推一次就定住，记的是推荐时的文件名；之后在开关上启停过、列表重扫回来，盘上已经换了名字，按启用态文件名对回列表里的那一项
  const listedName = (fileName: string): string => {
    if (mods === null || mods.some((m) => m.file_name === fileName)) return fileName;
    const key = enabledFileName(fileName);
    const same = mods.find((m) => enabledFileName(m.file_name) === key);
    return same === undefined ? fileName : same.file_name;
  };
  const landedOf = (listed: string) => (landed.base === mods ? landed.files.get(listed) : undefined);

  const clearPending = (names: readonly string[]) => {
    for (const n of names) inFlight.current.delete(n);
    setPending((m) => {
      const next = new Map(m);
      for (const n of names) next.delete(n);
      return next;
    });
  };

  return {
    of(mod) {
      const inFlightTo = pending.get(mod.file_name);
      if (inFlightTo !== undefined) return { enabled: inFlightTo, pending: true };
      const done = landedOf(mod.file_name);
      return { enabled: done === undefined ? mod.enabled : done.enabled, pending: false };
    },
    pending: (fileNames) => fileNames.some((f) => pending.has(listedName(f))),
    async set(fileNames, enabled) {
      const base = mods;
      const targets = fileNames.map((f) => {
        const listed = listedName(f);
        const done = landedOf(listed);
        return { listed, onDisk: done === undefined ? listed : done.fileName };
      });
      if (targets.some((t) => inFlight.current.has(t.listed))) return false;
      for (const t of targets) inFlight.current.add(t.listed);
      setPending((m) => {
        const next = new Map(m);
        for (const t of targets) next.set(t.listed, enabled);
        return next;
      });
      const outcome = await run(async () => {
        for (const t of targets) {
          await actions.toggleMod(instanceId, t.onDisk, enabled);
          const fileName = enabled ? enabledFileName(t.onDisk) : disabledFileName(t.onDisk);
          setLanded((prev) => ({ base, files: new Map(prev.base === base ? prev.files : []).set(t.listed, { fileName, enabled }) }));
          clearPending([t.listed]);
        }
      }, ACTION_ERROR.toggleMod);
      clearPending(targets.map((t) => t.listed));
      return outcome.ok;
    },
  };
}
