import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { useEffect, useState, type KeyboardEvent } from "react";
import type { InstanceSettings, InstanceSummary, Settings } from "../../../domain/adapt";
import { isolationByPolicy } from "../../../domain/rules";
import type { LoadingView } from "../../../lib/loading-gate";
import { fade, popMark } from "../../../lib/motion";
import { useReflow } from "../../../lib/reflow";
import { useNav } from "../../../shell/shell";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { isolationMoveKey, readIsolationMove } from "../../../state/queries/instance";
import { invalidate } from "../../../state/resource";
import { isolationSwitching } from "../../../state/selectors";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { Loadable } from "../../../ui/Loadable";
import { SegmentedControl } from "../../../ui/SegmentedControl";
import { SettingRow } from "../../../ui/SettingRow";
import { Tag } from "../../../ui/Tag";
import { Textarea } from "../../../ui/Textarea";
import { TextInput } from "../../../ui/TextInput";
import { Toggle } from "../../../ui/Toggle";
import { isolationLabel } from "../../settings/copy";
import { NoteSlot } from "../../shared/NoteSlot";
import { JVM_PRESET_LABEL, SETTINGS_COPY } from "../copy";
import type { useJavaInfo } from "../hooks";
import styles from "../instance.module.css";
import { IsolationSwitchModal } from "../IsolationSwitchModal";
import {
  DEFAULT_RESOLUTION,
  effectiveJavaMajor,
  followsGlobalWindow,
  globalWindow,
  hasFlags,
  isolationSwitchStep,
  JVM_PRESET_KEYS,
  overridesHeap,
  parseDimension,
  presetFlags,
  RESOLUTION_LIMITS,
  RESOLUTION_PRESETS,
  toggleFlags,
  ZGC_MIN_JAVA,
} from "../model";
import type { InstanceOps } from "../ops";
import { SlowHint } from "../parts";
import { useWorldOps } from "../WorldBackupsModal";
import { JvmSkeleton, WindowSkeleton, type SettingsEditor } from "./SettingsLayout";

// ---------------------------------------------------------------- JVM 参数

export function JvmCard({
  editor,
  java,
  view,
  slow,
  onPress,
}: {
  editor: SettingsEditor | null;
  java: ReturnType<typeof useJavaInfo>;
  view: LoadingView;
  slow: boolean;
  /** 指针在参数框上按下（可能是在拖尺寸手柄）。 */
  onPress(): void;
}) {
  const actions = useLauncherActions();
  const reduced = useReducedMotionConfig() === true;
  // 堆参数警示出入时，下面的操作行从旧位置滑过去。只挂在警示与操作行这一段上：
  // 文本框被拖着改高时，下面的东西要跟手，不能走弹簧
  const tail = useReflow<HTMLDivElement>();
  // 卡头的「未保存」标签要读草稿，草稿放在卡片这一层，从加载中就挂着。
  // 草稿跟着磁盘上的值走（读到、保存回来都以它为准），在渲染期就换掉：读到设置的那一次渲染里草稿已经在，内容画出来时不会拿到空草稿
  const saved = editor === null ? null : editor.value.jvmArgs;
  const [draft, setDraft] = useState(saved);
  const [draftBase, setDraftBase] = useState(saved);
  if (saved !== draftBase) {
    setDraftBase(saved);
    setDraft(saved);
  }
  const [saving, setSaving] = useState(false);
  // 保存时去掉首尾空白，盘上的值却可能带着（手改过 settings.json）：两边都去掉再比，读进来原样不动不算未保存
  const dirty = draft !== null && saved !== null && draft.trim() !== saved.trim();
  const info = java.status === "ready" ? java.value : null;
  const major = info === null ? null : effectiveJavaMajor(info.choice, info.required);

  const save = () => {
    // Ctrl + Enter 也走这里：锁住时与保存按钮一样不动作
    if (editor === null || draft === null || !dirty || saving || editor.locked !== undefined) return;
    const next = draft.trim();
    setSaving(true);
    void editor.save({ jvmArgs: next }).then((ok) => {
      setSaving(false);
      if (ok) actions.toast("success", SETTINGS_COPY.jvmSaved, next === "" ? SETTINGS_COPY.jvmCleared : SETTINGS_COPY.jvmSavedBody);
    });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Enter" && event.ctrlKey) {
      event.preventDefault();
      save();
    }
  };

  return (
    <Card padding="lg">
      <CardHeader
        icon="terminal"
        title={SETTINGS_COPY.jvmTitle}
        subtitle={SETTINGS_COPY.jvmSubtitle}
        actions={
          // 改出未保存的内容时标签弹出，保存或恢复后淡出；标签比卡头矮，出入不改卡头的高
          <AnimatePresence>
            {dirty && (
              <motion.span key="unsaved" {...(reduced ? popMark.reduced : popMark.tag)}>
                <Tag tone="warn" size="sm">
                  {SETTINGS_COPY.unsaved}
                </Tag>
              </motion.span>
            )}
          </AnimatePresence>
        }
      />
      <Loadable view={view} skeleton={<JvmSkeleton />}>
        {() => {
          if (editor === null) throw new Error("JVM 参数卡：加载门放行时实例设置必定已读到");
          if (draft === null || saved === null) throw new Error("JVM 参数卡：实例设置读到的那一次渲染里草稿必定已就位");
          return (
            <div className={styles.cardBody}>
              <Textarea
                mono
                rows={3}
                value={draft}
                onChange={setDraft}
                placeholder={SETTINGS_COPY.jvmPlaceholder}
                aria-label={SETTINGS_COPY.jvmInput}
                className={styles.jvm}
                onKeyDown={onKeyDown}
                onPointerDown={onPress}
              />
              <div className={styles.chips}>
                {JVM_PRESET_KEYS.map((key) => {
                  const flags = major === null ? null : presetFlags(key, major);
                  const on = flags !== null && hasFlags(draft, flags);
                  // 版本读不出来时不知道该给哪组参数，全部不可用；读得出来时只有 ZGC 会因为 Java 太旧不可用
                  const unsupported = major !== null && flags === null;
                  return (
                    <Button
                      key={key}
                      size="sm"
                      variant={on ? "secondary" : "ghost"}
                      icon={on ? "check" : "plus"}
                      aria-pressed={on}
                      disabledReason={unsupported ? SETTINGS_COPY.needsJava(ZGC_MIN_JAVA) : undefined}
                      disabled={major === null}
                      onClick={() => {
                        if (flags !== null) setDraft(toggleFlags(draft, flags));
                      }}
                    >
                      {JVM_PRESET_LABEL[key]}
                    </Button>
                  );
                })}
              </div>
              <div ref={tail} className={styles.cardBody}>
                {/* 随输入出没：淡入落位、淡出并立即让出位置，操作行滑过去，正盯着的保存按钮不一帧跳走 */}
                <Appear>
                  {overridesHeap(draft) && (
                    <Callout key="heap" tone="warn">
                      {SETTINGS_COPY.heapOverride}
                    </Callout>
                  )}
                </Appear>
                <div className={styles.actionsRow}>
                  <span className={styles.hint}>{SETTINGS_COPY.saveHint}</span>
                  <Button variant="ghost" size="sm" disabled={!dirty} onClick={() => setDraft(saved)}>
                    {SETTINGS_COPY.restore}
                  </Button>
                  <Button size="sm" icon="check" disabled={!dirty} disabledReason={editor.locked} loading={saving} onClick={save}>
                    {SETTINGS_COPY.saveArgs}
                  </Button>
                </div>
              </div>
            </div>
          );
        }}
      </Loadable>
      {/* 「比平时慢一些」放在骨架层外：骨架层整层对读屏隐藏，放在里面读屏就读不到。出没时卡片变高变矮由网格的让位接住 */}
      <Appear itemClassName={styles.settingsSlow}>{slow && <SlowHint key="slow" slow />}</Appear>
    </Card>
  );
}

// ---------------------------------------------------------------- 版本隔离与窗口

export function WindowCard({ inst, editor, view, ops }: { inst: InstanceSummary; editor: SettingsEditor | null; view: LoadingView; ops: InstanceOps }) {
  return (
    <Card padding="lg">
      <CardHeader icon="monitor" title={SETTINGS_COPY.windowTitle} />
      <Loadable view={view} skeleton={<WindowSkeleton />}>
        {() => {
          if (editor === null) throw new Error("版本隔离与窗口卡：加载门放行时实例设置必定已读到");
          return <WindowRows inst={inst} editor={editor} ops={ops} />;
        }}
      </Loadable>
    </Card>
  );
}

function WindowRows({ inst, editor, ops }: { inst: InstanceSummary; editor: SettingsEditor; ops: InstanceOps }) {
  const policy = useLauncherSelector((state) => (state.settings === null ? null : state.settings.isolationPolicy));
  // 切换隔离的任务复制完才写设置：期间这一行不可改，原因在页顶横幅
  const switching = useLauncherSelector((state) => isolationSwitching(state, inst.id));
  const worldOps = useWorldOps(inst, ops);
  // 要从共用的 .minecraft 换到自己的文件夹、原位置有存档或游戏设置时，先弹窗说明去向；弹窗关上后为 null
  const [switchTo, setSwitchTo] = useState<InstanceSettings["isolation"] | null>(null);
  const s = editor.value;
  const changeIsolation = (isolation: InstanceSettings["isolation"]) => {
    const step = isolationSwitchStep(inst, policy, isolation);
    if (step === "save") {
      void editor.save({ isolation });
      return;
    }
    // 每次打开都重新读原位置，不拿上次打开时的
    invalidate(isolationMoveKey(inst.id));
    if (step === "dialog") {
      setSwitchTo(isolation);
      return;
    }
    // 共用处没有存档时，原位置什么都不用带才直接切换。读不出时照样弹窗：弹窗订阅同一份结果，错误与重试都在那里
    void readIsolationMove(inst.id, isolation).then(
      (moving) => {
        if (moving === null || (moving.worlds.length === 0 && moving.settings_files.length === 0)) void editor.save({ isolation });
        else setSwitchTo(isolation);
      },
      () => setSwitchTo(isolation),
    );
  };
  // 跟随全局时说此刻实际隔离与否：列表里后端给的生效值算上了「版本目录的 mods 或 saves 里有内容就强制隔离」，
  // 前端看不到目录、推断不出这一条；后端没给出（实例设置读不出）时才按全局策略推断
  const followIsolated = policy === null ? null : inst.isolated === null ? isolationByPolicy(policy, inst) : inst.isolated;
  // 关闭也压不过这条强制隔离：写共用的话，说明和游戏实际读写的目录对不上
  const offNote = inst.isolated === true ? SETTINGS_COPY.isolationOffForcedNote : SETTINGS_COPY.isolationOffNote;
  const followNote =
    policy === null || followIsolated === null
      ? null
      : // 生效值隔离而策略不隔离，只能是强制隔离：照策略写「独立存放」读起来和「不隔离」自相矛盾，要把原因说出来
        followIsolated && !isolationByPolicy(policy, inst)
        ? SETTINGS_COPY.isolationFollowForcedNote(isolationLabel(policy))
        : SETTINGS_COPY.isolationFollowNote(isolationLabel(policy), followIsolated);
  const isolationNote = s.isolation === "enabled" ? SETTINGS_COPY.isolationOnNote : s.isolation === "disabled" ? offNote : followNote;
  // 三种说明行数不同：说明槽按最长的那条占位，切换隔离时这一行不变高，分段控件不在指针下跳
  const isolationNotes = followNote === null ? [SETTINGS_COPY.isolationOnNote, offNote] : [SETTINGS_COPY.isolationOnNote, offNote, followNote];

  return (
    <div>
      <SettingRow title={SETTINGS_COPY.isolation} description={<NoteSlot current={isolationNote} options={isolationNotes} />}>
        <SegmentedControl
          size="sm"
          value={s.isolation}
          disabled={editor.locked !== undefined || switching}
          onChange={changeIsolation}
          ariaLabel={SETTINGS_COPY.isolation}
          options={[
            { value: "follow_global", label: SETTINGS_COPY.isolationFollow },
            { value: "enabled", label: SETTINGS_COPY.isolationOn },
            { value: "disabled", label: SETTINGS_COPY.isolationOff },
          ]}
        />
      </SettingRow>
      <AnimatePresence>
        {switchTo !== null && (
          <IsolationSwitchModal
            key="isolation"
            inst={inst}
            isolation={switchTo}
            settingsLock={editor.locked}
            copyLock={worldOps.manageReason}
            onSwitchOnly={() => void editor.save({ isolation: switchTo })}
            onClose={() => setSwitchTo(null)}
          />
        )}
      </AnimatePresence>
      <GameWindowRows editor={editor} />
    </div>
  );
}

function GameWindowRows({ editor }: { editor: SettingsEditor }) {
  const global = useLauncherSelector((state) => state.settings);
  const mode = followsGlobalWindow(editor.value) ? "follow" : "custom";
  // 与内存卡一样：挂载时的正文跟着卡片出现，之后每切一次模式，新正文只淡入、不位移
  const [firstMode] = useState(mode);
  const [switched, setSwitched] = useState(false);
  if (!switched && mode !== firstMode) setSwitched(true);
  if (global === null) throw new Error("版本隔离与窗口卡：加载门放行时全局设置必定已读到");

  const changeMode = (next: "follow" | "custom") => {
    // 切到单独设置以此刻生效的全局值为初值，窗口不因切换而变；切回跟随时自己的值回到默认，不留一份看不见、也不生效的尺寸
    if (next === "custom") void editor.save({ windowFollowsGlobal: false, ...globalWindow(global) });
    else void editor.save({ windowFollowsGlobal: true, resolution: DEFAULT_RESOLUTION, fullscreen: false });
  };

  return (
    <>
      <SettingRow title={SETTINGS_COPY.windowMode} description={SETTINGS_COPY.windowModeNote}>
        <SegmentedControl
          size="sm"
          value={mode}
          disabled={editor.locked !== undefined}
          onChange={changeMode}
          ariaLabel={SETTINGS_COPY.windowMode}
          options={[
            { value: "follow", label: SETTINGS_COPY.follow },
            { value: "custom", label: SETTINGS_COPY.windowCustom },
          ]}
        />
      </SettingRow>
      <motion.div key={mode} data-window-mode={mode} initial={switched ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
        {mode === "follow" ? (
          <GlobalWindowBox settings={global} />
        ) : (
          <>
            <ResolutionRow editor={editor} />
            <SettingRow title={SETTINGS_COPY.fullscreen} description={SETTINGS_COPY.fullscreenNote}>
              <Toggle
                checked={editor.value.fullscreen}
                onChange={(fullscreen) => void editor.save({ windowFollowsGlobal: false, fullscreen })}
                ariaLabel={SETTINGS_COPY.fullscreen}
                disabledReason={editor.locked}
              />
            </SettingRow>
          </>
        )}
      </motion.div>
    </>
  );
}

function GlobalWindowBox({ settings }: { settings: Settings }) {
  const { go } = useNav();
  const { resolution, fullscreen } = globalWindow(settings);
  return (
    <div className={styles.followBox}>
      <div className={styles.followText}>
        <span className={styles.followValue}>{fullscreen ? SETTINGS_COPY.windowFullscreen : `${resolution.width} × ${resolution.height}`}</span>
        <span className={styles.soft}>
          {fullscreen ? SETTINGS_COPY.windowFollowFullscreen : settings.defaultResolution === null ? SETTINGS_COPY.windowFollowUnspecified : SETTINGS_COPY.windowFollowSize}
        </span>
      </div>
      <Button variant="ghost" size="sm" iconRight="arrow-right" onClick={() => go({ page: "settings", section: "game" })}>
        {SETTINGS_COPY.globalSettings}
      </Button>
    </div>
  );
}

function ResolutionRow({ editor }: { editor: SettingsEditor }) {
  const { width, height } = editor.value.resolution;
  const fullscreen = editor.value.fullscreen;
  const locked = editor.locked;
  const [w, setW] = useState(String(width));
  const [h, setH] = useState(String(height));
  useEffect(() => setW(String(width)), [width]);
  useEffect(() => setH(String(height)), [height]);
  const wValue = parseDimension(w, RESOLUTION_LIMITS.width);
  const hValue = parseDimension(h, RESOLUTION_LIMITS.height);

  const commit = () => {
    if (wValue === null || hValue === null) {
      setW(String(width));
      setH(String(height));
      return;
    }
    if (wValue !== width || hValue !== height) void editor.save({ windowFollowsGlobal: false, resolution: { width: wValue, height: hValue } });
  };

  return (
    <SettingRow
      title={SETTINGS_COPY.resolution}
      description={
        <span className={styles.resolutionNote}>
          <span>{SETTINGS_COPY.resolutionNote}</span>
          <span className={styles.chips}>
            {RESOLUTION_PRESETS.map((p) => {
              const on = p.width === width && p.height === height;
              return (
                <Button
                  key={`${p.width}x${p.height}`}
                  size="sm"
                  variant={on ? "secondary" : "ghost"}
                  aria-pressed={on}
                  disabled={fullscreen}
                  disabledReason={locked}
                  onClick={() => void editor.save({ windowFollowsGlobal: false, resolution: { width: p.width, height: p.height } })}
                >
                  {`${p.width}×${p.height}`}
                </Button>
              );
            })}
          </span>
        </span>
      }
    >
      <div className={styles.resolutionInputs}>
        <TextInput
          value={w}
          onChange={setW}
          size="sm"
          inputMode="numeric"
          invalid={wValue === null}
          disabled={fullscreen || locked !== undefined}
          aria-label={SETTINGS_COPY.resolutionWidth}
          onBlur={commit}
          onEnter={commit}
          className={styles.resolutionWidth}
        />
        <span className={styles.soft}>×</span>
        <TextInput
          value={h}
          onChange={setH}
          size="sm"
          inputMode="numeric"
          invalid={hValue === null}
          disabled={fullscreen || locked !== undefined}
          aria-label={SETTINGS_COPY.resolutionHeight}
          onBlur={commit}
          onEnter={commit}
          suffix={SETTINGS_COPY.pixels}
          className={styles.resolutionHeight}
        />
      </div>
    </SettingRow>
  );
}
