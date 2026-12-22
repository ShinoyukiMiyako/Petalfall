import { motion } from "framer-motion";
import { useState, type ReactNode } from "react";
import { MEMORY_BASIS_COPY } from "../../../copy/memory";
import { JAVA_SOURCE_LABEL } from "../../../copy/settings";
import { JAVA_AUTO, type InstanceSummary } from "../../../domain/adapt";
import { formatMemory, javaVersionText } from "../../../domain/format";
import { memoryBasis } from "../../../domain/memory";
import { runtimeComplete } from "../../../domain/rules";
import type { LoadingView } from "../../../lib/loading-gate";
import { fade } from "../../../lib/motion";
import { useNav } from "../../../shell/shell";
import { useLauncherSelector } from "../../../state/launcher";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import type { FeedbackTone } from "../../../ui/Banner";
import { Loadable } from "../../../ui/Loadable";
import { MemorySlider, MEMORY_MIN_MB, MEMORY_STEP_MB } from "../../../ui/MemorySlider";
import { SegmentedControl } from "../../../ui/SegmentedControl";
import { Select, type SelectOption } from "../../../ui/Select";
import { SETTINGS_COPY } from "../copy";
import type { useJavaInfo, useMemoryInfo, JavaInfo, JavaInfoSource, MemoryInfo } from "../hooks";
import styles from "../instance.module.css";
import { chosenRuntime, globalSetsMaxHeap, javaFit } from "../model";
import { ModuleError } from "../parts";
import { JavaSkeleton, MemorySkeleton, type SettingsEditor } from "./SettingsLayout";

// ---------------------------------------------------------------- 内存

/** 切到「单独设置」时以全局生效值为初值，对齐到滑杆的步长与下限。 */
function snapMemory(mb: number): number {
  return Math.max(MEMORY_MIN_MB, Math.round(mb / MEMORY_STEP_MB) * MEMORY_STEP_MB);
}

export function MemoryCard({ inst, editor, memory, view }: { inst: InstanceSummary; editor: SettingsEditor | null; memory: ReturnType<typeof useMemoryInfo>; view: LoadingView }) {
  return (
    <Card padding="lg">
      <CardHeader icon="memory" title={SETTINGS_COPY.memoryTitle} subtitle={SETTINGS_COPY.memorySubtitle} />
      {/* 分段也等数据到了才挂上：先挂着的话选中块停在「跟随全局」，数据一到再滑到「单独设置」，演一次没发生过的切换 */}
      <Loadable view={view} skeleton={<MemorySkeleton />}>
        {() => {
          if (editor === null) throw new Error("内存卡：加载门放行时实例设置必定已读到");
          return <MemoryBody inst={inst} editor={editor} memory={memory} />;
        }}
      </Loadable>
    </Card>
  );
}

function MemoryBody({ inst, editor, memory }: { inst: InstanceSummary; editor: SettingsEditor; memory: ReturnType<typeof useMemoryInfo> }) {
  const global = useLauncherSelector((s) => s.settings);
  const { go } = useNav();
  const saved = editor.value.memoryMb;
  const custom = saved !== null;
  // 草稿跟着磁盘上的值（加乐观补丁）走。在渲染期就换掉而不是等 effect：切到「单独设置」的那一次渲染里草稿已是新值，
  // 不会先按「跟随全局」画一帧、再换成滑杆
  const [draft, setDraft] = useState<number | null>(saved);
  const [draftBase, setDraftBase] = useState(saved);
  if (saved !== draftBase) {
    setDraftBase(saved);
    setDraft(saved);
  }
  // 挂载时的正文跟着卡片出现；之后每切一次模式，新正文只淡入、不位移（卡片变高变矮由网格的让位接住）
  const mode = custom ? "custom" : "follow";
  const [firstMode] = useState(mode);
  const [switched, setSwitched] = useState(false);
  if (!switched && mode !== firstMode) setSwitched(true);
  const globalHeap = global !== null && globalSetsMaxHeap(global.globalJvmArgs, editor.value.jvmArgs);

  const body = (() => {
    if (memory.status === "error") return <ModuleError title={SETTINGS_COPY.memoryError} error={memory.error} onRetry={memory.reload} />;
    if (memory.status !== "ready" || global === null) throw new Error("内存卡：加载门放行时本机内存与全局设置必定已读到");
    const info: MemoryInfo = memory.value;
    const { recommended_mb: recommended, need_mb: need } = info.advice;
    const basis = memoryBasis(info.advice, inst);
    if (!custom || draft === null) {
      const auto = global.memory.auto;
      return (
        <>
          <div className={styles.followBox}>
            <div className={styles.followText}>
              <span className={styles.followValue}>{formatMemory(info.effectiveMb)}</span>
              <span className={styles.soft}>{auto ? SETTINGS_COPY.followAuto(basis.summary) : SETTINGS_COPY.followFixed}</span>
            </div>
            <Button variant="ghost" size="sm" iconRight="arrow-right" onClick={() => go({ page: "settings", section: "game" })}>
              {SETTINGS_COPY.globalSettings}
            </Button>
          </div>
          <Appear>
            {/* 全局参数接管了最大内存时自动分配没有用上，封顶一事不必再提，只留下面那一条 */}
            {auto && basis.cap !== null && !globalHeap && (
              <Callout key="cap" tone="warn" icon="alert" announce>
                {MEMORY_BASIS_COPY.capNotice(basis.cap)}
              </Callout>
            )}
          </Appear>
        </>
      );
    }
    // 被封顶时建议值就是本机上限（滑杆的最大值）：设满了也还不到估算的需求，这时不能说「足够」
    const note = draft < recommended ? SETTINGS_COPY.belowRecommended(basis.summary) : draft < need ? SETTINGS_COPY.belowNeed(need) : SETTINGS_COPY.enough(basis.summary);
    return (
      <MemorySlider
        value={draft}
        onChange={setDraft}
        onCommit={(mb) => void editor.save({ memoryMb: mb })}
        disabled={editor.locked !== undefined}
        totalMb={info.advice.total_mb}
        recommended={{ mb: recommended, tip: basis.sentence }}
        notes={[note]}
        notesTone={draft < need ? "warn" : "default"}
        ariaLabel={SETTINGS_COPY.memorySlider}
      />
    );
  })();

  return (
    <div className={styles.cardBody}>
      <SegmentedControl
        block
        value={mode}
        disabled={memory.status !== "ready" || editor.locked !== undefined}
        onChange={(next) => {
          if (memory.status !== "ready") return;
          void editor.save({ memoryMb: next === "custom" ? snapMemory(memory.value.effectiveMb) : null });
        }}
        ariaLabel={SETTINGS_COPY.memoryMode}
        options={[
          { value: "follow", label: SETTINGS_COPY.follow },
          { value: "custom", label: SETTINGS_COPY.custom },
        ]}
      />
      <motion.div key={mode} className={styles.cardBody} data-memory-mode={mode} initial={switched ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
        {body}
      </motion.div>
      <Appear>
        {globalHeap && memory.status === "ready" && (
          <Callout
            key="global-heap"
            tone="warn"
            fullText
            action={
              // 跟随全局时上面已有同一个去处的按钮
              custom ? (
                <Button variant="ghost" size="sm" iconRight="arrow-right" onClick={() => go({ page: "settings", section: "game" })}>
                  {SETTINGS_COPY.globalSettings}
                </Button>
              ) : undefined
            }
          >
            {SETTINGS_COPY.globalHeapOverride}
          </Callout>
        )}
      </Appear>
    </div>
  );
}

// ---------------------------------------------------------------- Java

const FIT_ICON = { match: "check-circle", higher: "alert", lower: "x-circle" } as const;

const JAVA_ERROR_TITLE: Record<JavaInfoSource, string> = {
  settings: SETTINGS_COPY.settingsError,
  javaList: SETTINGS_COPY.javaError,
  javaRequired: SETTINGS_COPY.javaRequiredError,
};

export function JavaCard({ inst, editor, java, view }: { inst: InstanceSummary; editor: SettingsEditor | null; java: ReturnType<typeof useJavaInfo>; view: LoadingView }) {
  // 读取中先占住副标题这一行（null），版本要求读到后原位淡入，卡头不因它晚到而变高
  const subtitle =
    java.status === "loading"
      ? null
      : java.status === "ready" && java.value !== null && inst.mcVersion !== null
        ? SETTINGS_COPY.javaSubtitle(inst.mcVersion, java.value.required)
        : java.status === "ready" && java.value === null
          ? SETTINGS_COPY.javaSubtitleUnknown
          : undefined;

  return (
    <Card padding="lg">
      <CardHeader icon="java" title={SETTINGS_COPY.javaTitle} subtitle={subtitle} />
      <Loadable view={view} skeleton={<JavaSkeleton />}>
        {() => {
          if (editor === null) throw new Error("Java 卡：加载门放行时实例设置必定已读到");
          return <JavaBody editor={editor} java={java} />;
        }}
      </Loadable>
    </Card>
  );
}

function JavaBody({ editor, java }: { editor: SettingsEditor; java: ReturnType<typeof useJavaInfo> }) {
  const global = useLauncherSelector((s) => s.settings);

  const body = (() => {
    if (java.status === "error") return <ModuleError title={JAVA_ERROR_TITLE[java.source]} error={java.error} onRetry={java.reload} />;
    if (java.status !== "ready" || global === null) throw new Error("Java 卡：加载门放行时 Java 信息与全局设置必定已读到");
    if (java.value === null) return null;
    const info: JavaInfo = java.value;
    const value = editor.value.java;
    const options: SelectOption<string>[] = [
      { value: JAVA_AUTO, label: SETTINGS_COPY.javaAuto, icon: "sparkle", hint: autoHint(info, global.autoDownloadJava) },
      ...info.runtimes.map((r) => {
        const fit = javaFit(r.version.major, info.required);
        const label = SETTINGS_COPY.javaOption(r.version.major, r.vendor);
        // 缺运行时文件的不让选；已经固定成它的照常显示为当前值，让人看清现状
        if (!runtimeComplete(r)) {
          return { value: r.path, label, hint: SETTINGS_COPY.javaIncomplete(javaVersionText(r.version)), icon: FIT_ICON[fit], disabled: r.path !== value };
        }
        const suffix = fit === "match" ? SETTINGS_COPY.javaFitMatch : fit === "lower" ? SETTINGS_COPY.javaFitLower : "";
        return {
          value: r.path,
          label,
          hint: `${javaVersionText(r.version)} · ${JAVA_SOURCE_LABEL[r.source]}${suffix}`,
          icon: FIT_ICON[fit],
        };
      }),
    ];
    if (value !== JAVA_AUTO && !info.runtimes.some((r) => r.path === value)) {
      options.push({ value, label: SETTINGS_COPY.pinnedMissing, hint: value, icon: "x-circle", disabled: true });
    }
    return (
      <>
        <Select value={value} onChange={(next) => void editor.save({ java: next })} options={options} block disabled={editor.locked !== undefined} ariaLabel={SETTINGS_COPY.javaSelect} />
        <JavaState info={info} autoDownload={global.autoDownloadJava} locked={editor.locked} onUseAuto={() => void editor.save({ java: JAVA_AUTO })} />
      </>
    );
  })();

  return <div className={styles.cardBody}>{body}</div>;
}

/**
 * 「自动选择」项的提示：会用哪个、跟随全局指定的、或启动时下载。实例固定了 Java 时也照实写出自动会选谁。
 * 本机没有合适的 Java 时看全局的自动下载：关着就不会下载，与下面说明块的结论同一句。
 */
function autoHint(info: JavaInfo, autoDownload: boolean): string {
  const pick = info.autoPick;
  if (pick.kind === "global") return SETTINGS_COPY.javaAutoGlobal;
  if (pick.kind === "local") return SETTINGS_COPY.javaAutoPick(pick.runtime.version.major, pick.runtime.vendor);
  return autoDownload ? SETTINGS_COPY.javaAutoDownload(info.required) : SETTINGS_COPY.fitNoDownload(info.required);
}

function JavaState({ info, autoDownload, locked, onUseAuto }: { info: JavaInfo; autoDownload: boolean; locked: string | undefined; onUseAuto(): void }) {
  const { go } = useNav();
  const runtime = chosenRuntime(info.choice);
  // 实例跟随全局、全局固定了默认 Java：实例本来就是自动选择，「改用自动」改不了任何东西，出路在设置里的默认 Java
  const globalPin = info.choice.auto && info.choice.pick.kind === "global";
  const useAuto = info.choice.auto ? undefined : (
    <Button variant="ghost" size="sm" disabledReason={locked} onClick={onUseAuto}>
      {SETTINGS_COPY.useAuto}
    </Button>
  );
  const fix = globalPin ? (
    <Button variant="ghost" size="sm" iconRight="arrow-right" onClick={() => go({ page: "settings", section: "java" })}>
      {SETTINGS_COPY.openJavaSettings}
    </Button>
  ) : (
    useAuto
  );
  const state = ((): { tone: FeedbackTone; icon: "check-circle" | "alert" | "x-circle" | "download"; title: string; body: ReactNode; action?: ReactNode } => {
    if (runtime === null) {
      if (globalPin) return { tone: "danger", icon: "x-circle", title: SETTINGS_COPY.globalPinnedMissing, body: null, action: fix };
      if (!info.choice.auto) return { tone: "danger", icon: "x-circle", title: SETTINGS_COPY.pinnedMissing, body: null, action: useAuto };
      return autoDownload
        ? { tone: "info", icon: "download", title: SETTINGS_COPY.fitDownload(info.required), body: SETTINGS_COPY.fitDownloadBody }
        : { tone: "danger", icon: "x-circle", title: SETTINGS_COPY.fitNoDownload(info.required), body: SETTINGS_COPY.fitNoDownloadBody };
    }
    const fit = javaFit(runtime.version.major, info.required);
    // 版本过低是启动不了，比缺文件更要紧，先报它；缺文件只在固定成它时出现，自动挑选已经跳过不完整的
    if (fit !== "lower" && !runtimeComplete(runtime)) {
      return { tone: "warn", icon: "alert", title: SETTINGS_COPY.fitIncomplete(runtime.missing_files), body: SETTINGS_COPY.fitIncompleteBody, action: useAuto };
    }
    if (fit === "match") return { tone: "ok", icon: "check-circle", title: SETTINGS_COPY.fitMatch(info.required), body: <code className={styles.path}>{runtime.path}</code> };
    if (fit === "higher") return { tone: "warn", icon: "alert", title: SETTINGS_COPY.fitHigher(info.required), body: SETTINGS_COPY.fitHigherBody, action: fix };
    return { tone: "danger", icon: "x-circle", title: SETTINGS_COPY.fitLower(info.required), body: globalPin ? SETTINGS_COPY.fitLowerGlobalBody : SETTINGS_COPY.fitLowerBody, action: fix };
  })();
  // 换了 Java（或改用自动）后结论变了：旧说明原地淡出、新说明淡入落位，不同帧硬换色调与文字；同一结论只换文字时原位更新。
  // 说明是一句话时写全：标题占一行，截成两行的话正文只剩一行，英文与带按钮的几条放不下；正文是路径时照旧截断
  return (
    <Appear>
      <Callout key={`${state.tone}|${state.title}`} tone={state.tone} icon={state.icon} action={state.action} fullText={typeof state.body === "string"}>
        <strong className={styles.calloutTitle}>{state.title}</strong>
        {state.body !== null && <span className={styles.calloutBody}>{state.body}</span>}
      </Callout>
    </Appear>
  );
}
