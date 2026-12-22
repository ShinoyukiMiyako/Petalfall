import { AnimatePresence } from "framer-motion";
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { InstanceSummary, Settings } from "../../../domain/adapt";
import { formatMemory } from "../../../domain/format";
import { memoryBasis } from "../../../domain/memory";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useReflow } from "../../../lib/reflow";
import { cx } from "../../../lib/util";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { ACTION_ERROR } from "../../../copy/flows";
import { MEMORY_BASIS_COPY } from "../../../copy/memory";
import { errorText } from "../../../state/errors";
import { useLauncherActions, useLauncherSelector, useNow } from "../../../state/launcher";
import { useMemoryAdvice } from "../../../state/queries/catalog";
import { useGameSettingsBackup } from "../../../state/queries/game-settings";
import { sharedWorkingDirGame } from "../../../state/selectors";
import { useTemplateInfo } from "../../../state/queries/starter";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { Loadable } from "../../../ui/Loadable";
import { MemorySlider } from "../../../ui/MemorySlider";
import { Select } from "../../../ui/Select";
import { SettingRow } from "../../../ui/SettingRow";
import { Skeleton } from "../../../ui/Skeleton";
import { Textarea } from "../../../ui/Textarea";
import { TextInput } from "../../../ui/TextInput";
import { Toggle } from "../../../ui/Toggle";
import { Tooltip } from "../../../ui/Tooltip";
import { UnsavedMark } from "../../../ui/UnsavedMark";
import { jvmTokens, parseDimension, RESOLUTION_LIMITS, RESOLUTION_PRESETS, setsMaxHeap } from "../../instance/model";
import { brokenBlockReason, useInstanceOps } from "../../instance/ops";
import { RestoreSettingsDialog } from "../../instance/RestoreSettingsDialog";
import { SHARE_SETTINGS_COPY } from "../../instance/share-settings-copy";
import { ShareSettingsModal } from "../../instance/ShareSettingsModal";
import { LAUNCH_DEFAULTS_COPY as c, saveFailed, ISOLATION_COPY, ISOLATION_OPTIONS, isolationConfirmBody, LOAD_COPY, MEMORY_COPY, NEW_INSTANCE_COPY, RECOMMENDED_ISOLATION, UNSAVED_LABEL } from "../copy";
import { isolationLeavers, isolationMovers, overAvailable, sharedSavesPath } from "../game-model";
import { InstanceStack } from "../InstanceStack";
import { dropSavedDraft, useLaunchDraft } from "../launch-drafts";
import { useLoadedSettings } from "../SettingsGate";
import { useSettingWrite, type SettingWrite } from "../write";
import s from "../settings.module.css";

type Isolation = Settings["isolationPolicy"];

// ---------------------------------------------------------------- 内存

/** 实例列表里带着各实例设置的最大内存：非 null 即自定义了内存；设置读不出、安装中的占位项都为 null，不计入。 */
function CustomMemoryLine({ instances }: { instances: readonly InstanceSummary[] }) {
  const users = instances.filter((i) => i.memoryMb !== null);
  if (users.length === 0) return null;
  return (
    <p className={s.usersLine}>
      <InstanceStack instances={users} />
      {MEMORY_COPY.custom(users.length)}
    </p>
  );
}

/** 内存滑杆的占位：与没有警示条时的滑杆等高（命中区一行、刻度行、占用说明一行），轨道与读数各在各的位置。 */
function MemorySliderSkeleton() {
  return (
    <div className={s.memorySkeleton}>
      <span className={s.memorySkeletonTrack}>
        <Skeleton shape="block" width="100%" height={6} radius="pill" />
        <Skeleton shape="block" width={40} height={12} radius="xs" />
      </span>
      <span className={s.memorySkeletonUsage}>
        <Skeleton shape="text" width="45%" />
      </span>
    </div>
  );
}

function MemoryCard() {
  const settings = useLoadedSettings();
  const instances = useLauncherSelector((s) => s.instances);
  const selectedInstanceId = useLauncherSelector((s) => s.selectedInstanceId);
  const actions = useLauncherActions();
  const run = useRunner();
  // 按当前实例的 id 取，不让后端自己去读主页选中了谁：缓存 key 带上实例 id，换当前实例、改名、删除与 Mod 变化
  // 才会随实例作用域的失效一起重取，不会留着上一个实例的估算。
  // 当前实例还在安装（含补全、升级）时不按它估算：版本 JSON 还没写好或正在换，按 id 读只会报错。不带 id 时后端按原版估算，
  // 装好后 key 换回带 id 的这一份重取
  const current = instances.find((i) => i.id === selectedInstanceId);
  const advice = useMemoryAdvice(current === undefined || current.status === "installing" ? null : current.id);
  // 估算没到时卡片照真实结构排：卡头副标题、开关行常驻，只有说明与滑杆先放等高的占位。读得快时占位不露面，
  // 读得慢时占位与内容叠放交叉；说明折行数与占位不同、提示条出没时，下面的部分滑过去
  const gate = useLoadingGate(advice.status === "loading");
  const stack = useReflow<HTMLDivElement>();
  const body = useReflow<HTMLDivElement>();
  const memory = settings.memory;
  // 两项写的是同一组内存设置：一项还在写入时改另一项，要带上前一项正在写的值；按读到的旧配置拼整组，
  // 后到的这次就把前一项改回去了（刚关掉的自动分配又被打开，或刚调的最大内存退回原值）
  const auto: SettingWrite<boolean> = useSettingWrite(memory.auto, MEMORY_COPY.auto, (value: boolean) =>
    actions.updateSettings({ memory: { ...memory, maxMb: max.value, auto: value } }),
  );
  const max: SettingWrite<number> = useSettingWrite(memory.maxMb, MEMORY_COPY.max, (maxMb: number) => actions.updateSettings({ memory: { ...memory, auto: auto.value, maxMb } }));
  const [dragging, setDragging] = useState<number | null>(null);

  // 加载门放行之前（含骨架的最短停留）一律按「还没到」画，卡头、说明与滑杆同一刻换成内容
  const shown = gate.view === "content";
  const failed = shown && advice.status === "error" ? advice.error : null;
  const data = shown && advice.status === "ready" ? advice.data : null;
  // 实例列表里还找不到当前实例时（重扫还没回来），加载器与版本只写组成项看得出来的部分
  const basis = data === null ? null : memoryBasis(data, data.version_id === null ? null : (instances.find((i) => i.id === data.version_id) ?? null));
  const manual = dragging === null ? max.value : dragging;

  const description = () => {
    if (data === null || basis === null) throw new Error("内存建议还没到，写不出自动分配的依据");
    const current = data.version_id === null ? MEMORY_COPY.noInstance(formatMemory(data.recommended_mb)) : MEMORY_COPY.currentInstance(data.version_id, basis.summary);
    return MEMORY_COPY.autoDesc(current);
  };

  const slider = () => {
    if (failed !== null) {
      return (
        <Callout
          tone="danger"
          announce
          action={
            <Button size="sm" variant="ghost" onClick={() => void run(() => advice.reload(), MEMORY_COPY.readFailed)}>
              {LOAD_COPY.retry}
            </Button>
          }
        >
          <span className={s.calloutTitle}>{MEMORY_COPY.readFailed}</span>
          <span className={s.errorText}>{errorText(failed)}</span>
        </Callout>
      );
    }
    if (data === null || basis === null) throw new Error("内存建议还没到，不能画内存滑杆");
    return (
      <MemorySlider
        ariaLabel={MEMORY_COPY.max}
        totalMb={data.total_mb}
        value={auto.value ? data.recommended_mb : manual}
        disabled={auto.value}
        recommended={{ mb: data.recommended_mb, tip: basis.sentence }}
        notes={[MEMORY_COPY.available(formatMemory(data.available_mb))]}
        onChange={setDragging}
        onCommit={(mb) => {
          setDragging(null);
          if (mb !== max.value) max.set(mb);
        }}
      />
    );
  };

  return (
    <Card>
      <div ref={stack} className={s.slideStack}>
        <CardHeader title={MEMORY_COPY.title} subtitle={data !== null ? MEMORY_COPY.subtitle(formatMemory(data.total_mb)) : failed !== null ? undefined : null} icon="memory" />
        <SettingRow
          title={MEMORY_COPY.auto}
          description={
            failed !== null ? undefined : (
              <Loadable view={gate.view} skeleton={<Skeleton shape="text" lines={2} />}>
                {description}
              </Loadable>
            )
          }
        >
          {/* 开关写的是配置里的值，不等估算：读取期间照常可用；读不到估算时说不清自动分配会给多少，才禁用 */}
          <Toggle checked={auto.value} onChange={auto.set} ariaLabel={MEMORY_COPY.auto} disabled={failed !== null} />
        </SettingRow>
        <div ref={body} className={s.cardBody}>
          <Loadable view={gate.view} skeleton={<MemorySliderSkeleton />}>
            {slider}
          </Loadable>
          <CustomMemoryLine instances={instances} />
          {/* 两条提醒同一时刻至多一条；拖动越线、切换自动分配时淡入淡出，卡片里下面没有别的，卡片下沿由分区的让位接住 */}
          <Appear>
            {data !== null && basis !== null && auto.value && basis.cap !== null && (
              <Callout key="cap" tone="warn" icon="alert" announce>
                {MEMORY_BASIS_COPY.capNotice(basis.cap)}
              </Callout>
            )}
            {data !== null && !auto.value && overAvailable(manual, data.available_mb, data.total_mb) && (
              <Callout key="over" tone="warn" icon="alert" announce>
                {MEMORY_COPY.overAvailable(formatMemory(manual), formatMemory(data.available_mb))}
              </Callout>
            )}
          </Appear>
        </div>
      </div>
    </Card>
  );
}

// ---------------------------------------------------------------- 版本隔离

function isolationOption(value: Isolation) {
  const option = ISOLATION_OPTIONS.find((o) => o.value === value);
  if (option === undefined) throw new Error(`未知的隔离档位：${value}`);
  return option;
}

function IsolationCard() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const instances = useLauncherSelector((s) => s.instances);
  const { confirm } = useShell();
  const write = useSettingWrite(settings.isolationPolicy, ISOLATION_COPY.setting, (isolationPolicy: Isolation) => actions.updateSettings({ isolationPolicy }));
  // 一次影响一批实例，不替它们搬存档：有实例会因此看不到共用的存档，或换回共用目录、自己文件夹里的设置不再生效时先说清，确认了才改
  const change = (next: Isolation) => {
    const isolated = isolationMovers(instances, next).length;
    const shared = isolationLeavers(instances, write.value, next).length;
    if (isolated === 0 && shared === 0) {
      write.set(next);
      return;
    }
    void confirm({ title: ISOLATION_COPY.confirmTitle, body: isolationConfirmBody(isolated, shared, sharedSavesPath(settings.gameDir)), confirmLabel: ISOLATION_COPY.confirmLabel }).then((ok) => {
      if (ok) write.set(next);
    });
  };
  return (
    <Card>
      <CardHeader title={ISOLATION_COPY.title} subtitle={isolationOption(write.value).desc} icon="layers" />
      <SettingRow title={ISOLATION_COPY.setting} description={ISOLATION_COPY.note}>
        <Select<Isolation>
          className={s.selectWide}
          size="sm"
          ariaLabel={ISOLATION_COPY.setting}
          value={write.value}
          onChange={change}
          options={ISOLATION_OPTIONS.map((o) => ({
            value: o.value,
            label: o.label,
            ...(o.value === RECOMMENDED_ISOLATION ? { hint: ISOLATION_COPY.recommended } : {}),
          }))}
        />
      </SettingRow>
    </Card>
  );
}

// ---------------------------------------------------------------- 新实例

/** 可从中提取默认设置的实例：还在安装或排队的占位项尚未落盘，排除在外；文件不完整的实例仍可能留着 options.txt 与服务器列表，照列。 */
function extractableInstances(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances.filter((i) => i.status !== "installing" && !i.placeholder);
}

/** 默认选中的实例：用户选过的仍在列表里就留着；否则依次取当前默认设置的来源实例、主页当前实例、第一个可用实例。 */
function pickTemplateTarget(
  available: readonly InstanceSummary[],
  pickedId: string | null,
  sourceInstance: string | null,
  selectedInstanceId: string | null,
): string | null {
  const has = (id: string | null): id is string => id !== null && available.some((i) => i.id === id);
  if (has(pickedId)) return pickedId;
  if (has(sourceInstance)) return sourceInstance;
  if (has(selectedInstanceId)) return selectedInstanceId;
  return available[0]?.id ?? null;
}

/** 目标实例此刻不能提取保存的原因：与后端 save_instance_as_template 的 Modifying 占用一致，游戏运行中照常可保存。 */
function templateBusyReason(inst: Pick<InstanceSummary, "status" | "activity">): string | undefined {
  if (inst.status === "installing" || inst.activity === "installing" || inst.activity === "repairing" || inst.activity === "upgrading") {
    return NEW_INSTANCE_COPY.busy.installing;
  }
  if (inst.activity === "renaming" || inst.activity === "deleting" || inst.activity === "moving" || inst.activity === "cloning") {
    return NEW_INSTANCE_COPY.busy[inst.activity];
  }
  return undefined;
}

function TemplateSourceLine({ source, savedAt, now }: { source: string; savedAt: number | null; now: number }) {
  const { before, after } = NEW_INSTANCE_COPY.source(savedAt, now);
  return (
    <span className={s.templateSource}>
      <span>{before}</span>
      <span className={s.templateSourceName} title={source}>
        {source}
      </span>
      <span>{after}</span>
    </span>
  );
}

function NewInstanceCard() {
  const settings = useLoadedSettings();
  const instances = useLauncherSelector((st) => st.instances);
  const selectedInstanceId = useLauncherSelector((st) => st.selectedInstanceId);
  const actions = useLauncherActions();
  const run = useRunner();
  const now = useNow(60_000);
  const template = useTemplateInfo();
  const gate = useLoadingGate(template.status === "loading");
  const stack = useReflow<HTMLDivElement>();
  const write = useSettingWrite(settings.newInstanceTemplate, NEW_INSTANCE_COPY.template, (newInstanceTemplate: boolean) => actions.updateSettings({ newInstanceTemplate }));

  const [pickedId, setPickedId] = useState<string | null>(null);
  const [busy, setBusy] = useState<"save" | "clear" | null>(null);

  const shown = gate.view === "content";
  const info = shown && template.status === "ready" ? template.data : null;
  const present = info !== null && info.present;

  const available = extractableInstances(instances);
  if (pickedId !== null && !available.some((i) => i.id === pickedId)) setPickedId(null);
  const targetId = pickTemplateTarget(available, pickedId, info === null ? null : info.source_instance, selectedInstanceId);
  const target = targetId === null ? undefined : available.find((i) => i.id === targetId);
  const noInstanceReason = available.length > 0 ? undefined : instances.length === 0 ? NEW_INSTANCE_COPY.noInstancesReason : NEW_INSTANCE_COPY.noReadyInstancesReason;
  const saveLocked = target === undefined ? noInstanceReason : templateBusyReason(target);

  // 清除后「清除」进入不可交互的透明占位层：焦点还在它身上或已落回 body 时，交给下一行的「保存为默认」
  const saveRef = useRef<HTMLButtonElement>(null);
  const clearSlot = useRef<HTMLSpanElement>(null);
  const hadClear = useRef(present);
  useLayoutEffect(() => {
    const removed = hadClear.current && !present;
    hadClear.current = present;
    if (!removed) return;
    if (clearSlot.current === null || saveRef.current === null) throw new Error("默认设置操作按钮尚未挂载");
    const active = document.activeElement;
    if (active !== document.body && !clearSlot.current.contains(active)) return;
    saveRef.current.focus();
  }, [present]);

  const save = () => {
    if (targetId === null) return;
    setBusy("save");
    void run(() => actions.saveInstanceAsTemplate(targetId), ACTION_ERROR.saveTemplate).then(() => setBusy(null));
  };
  const clear = () => {
    setBusy("clear");
    void run(() => actions.clearTemplate(), ACTION_ERROR.clearTemplate).then(() => setBusy(null));
  };

  return (
    <Card>
      <CardHeader title={NEW_INSTANCE_COPY.title} icon="plus" />
      <div ref={stack} className={s.slideStack}>
        <SettingRow title={NEW_INSTANCE_COPY.template} description={NEW_INSTANCE_COPY.templateDesc}>
          <Toggle checked={write.value} onChange={write.set} ariaLabel={NEW_INSTANCE_COPY.template} />
        </SettingRow>
        <SettingRow
          title={NEW_INSTANCE_COPY.manageTitle}
          description={
            <Loadable as="span" view={gate.view} skeleton={<Skeleton shape="text" lines={2} />} className={s.templateStatus} contentClassName={s.templateStatusBody}>
              {() => {
                if (template.status === "error") {
                  return (
                    <span className={s.templateError}>
                      <span className={s.templateErrorHead}>
                        <span className={s.calloutTitle}>{NEW_INSTANCE_COPY.readFailed}</span>
                        <Button size="sm" variant="ghost" onClick={() => template.reload()}>
                          {LOAD_COPY.retry}
                        </Button>
                      </span>
                      <span className={s.errorText}>{errorText(template.error)}</span>
                    </span>
                  );
                }
                if (info === null) throw new Error("加载门放行且未报错时默认设置必定已读到");
                if (!info.present) return <span>{NEW_INSTANCE_COPY.absent}</span>;
                return (
                  <>
                    {info.source_instance === null ? (
                      <span>{NEW_INSTANCE_COPY.unknownSource}</span>
                    ) : (
                      <TemplateSourceLine source={info.source_instance} savedAt={info.saved_at} now={now} />
                    )}
                    <span>{NEW_INSTANCE_COPY.files(info.files.map((f) => f.name))}</span>
                  </>
                );
              }}
            </Loadable>
          }
        >
          <span ref={clearSlot} className={s.templateClearSlot} data-hidden={!present || undefined} inert={!present}>
            <Button size="sm" variant="ghost" loading={busy === "clear"} disabled={busy !== null} focusableWhenDisabled onClick={clear}>
              {NEW_INSTANCE_COPY.clear}
            </Button>
          </span>
        </SettingRow>
        <SettingRow
          stackOnCompact
          title={NEW_INSTANCE_COPY.sourceTitle}
          description={available.length > 0 ? NEW_INSTANCE_COPY.sourceDesc : instances.length === 0 ? NEW_INSTANCE_COPY.noInstancesHint : NEW_INSTANCE_COPY.noReadyInstancesHint}
        >
          <div className={cx(s.templateControls, s.sourceControls)}>
            <ReasonHost reason={noInstanceReason} className={s.templateSelectHost}>
              <Select<string>
                className={s.templateSelect}
                size="sm"
                listMaxWidth="window"
                ariaLabel={NEW_INSTANCE_COPY.sourceTitle}
                placeholder={NEW_INSTANCE_COPY.noInstancesPlaceholder}
                value={targetId}
                disabled={available.length === 0}
                onChange={setPickedId}
                options={available.map((i) => ({ value: i.id, label: i.name }))}
              />
            </ReasonHost>
            <Button
              ref={saveRef}
              size="sm"
              loading={busy === "save"}
              disabled={busy !== null && saveLocked === undefined}
              focusableWhenDisabled
              disabledReason={saveLocked}
              onClick={save}
            >
              {NEW_INSTANCE_COPY.save}
            </Button>
            {target === undefined
              ? <Button size="sm" disabledReason={noInstanceReason}>{c.share}</Button>
              : <SyncSettings key={target.id} inst={target} />}
          </div>
        </SettingRow>
      </div>
    </Card>
  );
}

/** 禁用的下拉没有 disabledReason：外面包一层可聚焦的宿主，悬停与聚焦时说明原因。宿主常驻，开关切换时下拉不重挂。 */
export function ReasonHost({ reason, className, children }: { reason: string | undefined; className?: string; children: ReactNode }) {
  return (
    <Tooltip content={reason} disabled={reason === undefined}>
      <span className={cx(s.tagHost, className)} tabIndex={reason === undefined ? undefined : 0}>
        {children}
      </span>
    </Tooltip>
  );
}

/** 「应用到其他实例…」与「恢复上次覆盖前的设置…」：不另包一层，和来源实例的下拉、「保存为默认」排在同一组里一起折行。 */
function SyncSettings({ inst }: { inst: InstanceSummary }) {
  const ops = useInstanceOps(inst);
  const query = useGameSettingsBackup(inst.status === "broken" ? null : inst.id);
  const backup = query.status === "ready" ? query.data : null;
  const sharedGame = useLauncherSelector((st) => sharedWorkingDirGame(st, inst));
  const shareReason = inst.status === "broken" ? brokenBlockReason(inst, SHARE_SETTINGS_COPY.broken) : ops.settingsReason;
  const restoreReason = shareReason ?? (ops.busy ? SHARE_SETTINGS_COPY.restoreRunning : sharedGame !== null ? SHARE_SETTINGS_COPY.restoreSharedRunning(sharedGame) : undefined);
  const [dialog, setDialog] = useState<"share" | "restore" | null>(null);
  const close = () => setDialog(null);

  return (
    <>
      <Button size="sm" disabledReason={shareReason} onClick={() => setDialog("share")}>{c.share}</Button>
      <Appear>
        {(backup !== null || query.status === "error") && (
          <Button key="restore" size="sm" disabledReason={query.status === "error" ? errorText(query.error) : restoreReason} onClick={() => setDialog("restore")}>
            {c.restore}
          </Button>
        )}
      </Appear>
      <AnimatePresence>
        {dialog === "share" && <ShareSettingsModal key="share" inst={inst} lockReason={shareReason} onClose={close} />}
        {dialog === "restore" && backup !== null && (
          <RestoreSettingsDialog key="restore" inst={inst} backup={backup} lockReason={restoreReason} onClose={close} />
        )}
      </AnimatePresence>
    </>
  );
}

const presets = RESOLUTION_PRESETS.map(({ width, height }) => ({ value: `${width}x${height}`, label: `${width} × ${height}`, width, height }));

function DefaultWindowCard() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const fullscreen = useSettingWrite(settings.defaultFullscreen, c.fullscreen, (defaultFullscreen) => actions.updateSettings({ defaultFullscreen }));
  const [draft, setDraft] = useLaunchDraft("windowSize");
  const resolution = useSettingWrite(settings.defaultResolution, c.size, async (defaultResolution) => {
    await actions.updateSettings(defaultResolution === null ? { clearDefaultResolution: true } : { defaultResolution });
    // 写入失败时上一行抛出，草稿留着
    dropSavedDraft("windowSize", draft);
  });
  const current = resolution.value;
  const preset = presets.find((p) => p.width === current?.width && p.height === current.height);
  const width = draft?.width ?? String(current?.width ?? 1280);
  const height = draft?.height ?? String(current?.height ?? 720);
  const w = parseDimension(width, RESOLUTION_LIMITS.width);
  const h = parseDimension(height, RESOLUTION_LIMITS.height);
  const choice = draft !== null ? "custom" : current === null ? "default" : preset?.value ?? "custom";
  const custom = choice === "custom";
  // 手填的尺寸存下后正好是某个预设时，输入一行会带着焦点收起：把焦点交给下拉，不落回 body
  const control = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (custom || !control.current?.contains(document.activeElement)) return;
    control.current.querySelector<HTMLElement>("button")?.focus();
  }, [custom]);
  // 和已保存的比，不和 resolution 正在写入的比：写完之前仍算未保存
  const saved = settings.defaultResolution;
  const dirty = draft !== null && (saved === null || w !== saved.width || h !== saved.height);
  const save = () => {
    // 输入框里按 Enter 也走这里：没有改动时与保存按钮一样不动作
    if (w === null || h === null || !dirty || resolution.pending) return;
    resolution.set({ width: w, height: h });
  };
  const change = (key: string) => {
    if (key === "custom") {
      setDraft({ width, height });
      return;
    }
    setDraft(null);
    if (key === "default") {
      if (current !== null) resolution.set(null);
      return;
    }
    const selected = presets.find((p) => p.value === key);
    if (selected === undefined) throw new Error("未知的窗口尺寸");
    resolution.set({ width: selected.width, height: selected.height });
  };

  return (
    <Card>
      <CardHeader title={c.window} subtitle={c.priority} icon="monitor" actions={<UnsavedMark dirty={dirty} label={UNSAVED_LABEL} />} />
      <SettingRow title={c.fullscreen}>
        <Toggle ariaLabel={c.fullscreen} checked={fullscreen.value} onChange={fullscreen.set} />
      </SettingRow>
      <SettingRow stackOnCompact reflow title={c.size}>
        {/* 这一列定宽：输入一行进出时下拉不跟着变宽变窄，左缘不动 */}
        <div ref={control} className={cx(s.cardBody, s.selectWide)}>
          <Select
            ariaLabel={c.size}
            size="sm"
            value={choice}
            options={[{ value: "default", label: c.unspecified }, ...presets, { value: "custom", label: c.custom }]}
            onChange={change}
          />
          <Appear>
            {custom && (
              <div key="custom" className={s.inlineActions}>
                <TextInput className={s.dimension} size="sm" inputMode="numeric" aria-label={c.width} value={width} invalid={w === null} onChange={(width) => setDraft({ width, height })} onEnter={save} />
                <span aria-hidden>×</span>
                <TextInput className={s.dimension} size="sm" inputMode="numeric" aria-label={c.height} value={height} invalid={h === null} onChange={(height) => setDraft({ width, height })} onEnter={save} />
                <Button size="sm" disabled={!dirty} focusableWhenDisabled disabledReason={w === null || h === null ? c.invalidSize : undefined} loading={resolution.pending} onClick={save}>
                  {c.saveSize}
                </Button>
              </div>
            )}
          </Appear>
        </div>
      </SettingRow>
    </Card>
  );
}

// 用成对双引号表示参数里的字面引号，反斜杠原样保留，避免改写 Windows 路径。
function argumentText(arg: string) {
  return /[\s"]/.test(arg) ? `"${arg.replaceAll('"', '""')}"` : arg;
}

function parseArguments(text: string): string[] | null {
  const args: string[] = [];
  let quoted = false;
  let arg = "";
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (ch === "\0" || (quoted && /[\r\n]/.test(ch))) return null;
    if (ch === '"') {
      if (quoted && text[i + 1] === '"') {
        arg += '"';
        i++;
      } else quoted = !quoted;
    } else if (!quoted && /\s/.test(ch)) {
      if (arg.trim()) args.push(arg.trim());
      arg = "";
    } else arg += ch;
  }
  if (quoted) return null;
  if (arg.trim()) args.push(arg.trim());
  return args;
}

const RESERVED_ENV = new Set(["PATH", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"]);

function GlobalLaunchArgsCard() {
  const { globalJvmArgs, globalEnvVars } = useLoadedSettings();
  const actions = useLauncherActions();
  const run = useRunner();
  const stack = useReflow<HTMLDivElement>();
  // 警示出入时，下面的按钮与环境变量滑过去。不含文本框：它被拖着改高时，下面的东西要跟手
  const tail = useReflow<HTMLDivElement>();
  const [draft, setDraft] = useLaunchDraft("jvmArgs");
  const [saving, setSaving] = useState(false);
  const savedText = globalJvmArgs.map(argumentText).join("\n");
  const text = draft ?? savedText;
  const parsed = parseArguments(text);
  // 两边都按解析后的参数比：只差空白、换行不算改动
  const dirty = draft !== null && (parsed === null || JSON.stringify(parsed) !== JSON.stringify(parseArguments(savedText)));
  // 后面的引号还没配对时按空白切：接着输入别的参数途中，警示不闪一下
  const overridesMemory = setsMaxHeap(parsed ?? jvmTokens(text));
  const save = async () => {
    if (parsed === null || !dirty) return;
    setSaving(true);
    const result = await run(() => actions.updateSettings({ globalJvmArgs: parsed }), saveFailed(c.jvm));
    if (result.ok) dropSavedDraft("jvmArgs", draft);
    setSaving(false);
  };

  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [writing, setWriting] = useState(false);
  const key = name.trim().toUpperCase();
  const invalid = !key || /[=\0]/.test(key) ? c.invalidName
    : RESERVED_ENV.has(key) ? c.reserved
    : globalEnvVars.some((v) => v.name.toUpperCase() === key) ? c.duplicate
    : undefined;
  const writeEnv = async (next: Settings["globalEnvVars"], adding: boolean) => {
    setWriting(true);
    const result = await run(() => actions.updateSettings({ globalEnvVars: next }), saveFailed(c.env));
    if (result.ok && adding) {
      setName("");
      setValue("");
    }
    setWriting(false);
  };
  const add = () => {
    if (!writing && invalid === undefined) void writeEnv([...globalEnvVars, { name: name.trim(), value }], true);
  };

  return (
    <Card>
      <CardHeader title={c.launch} icon="terminal" actions={<UnsavedMark dirty={dirty} label={UNSAVED_LABEL} />} />
      <div className={s.cardBody}>
        <span className={s.subheading}>{c.jvm}</span>
        <span className={s.mutedText}>{c.argsDesc}</span>
        <Textarea mono rows={3} aria-label={c.jvm} value={text} invalid={parsed === null} disabled={saving} onChange={setDraft} />
        <div ref={tail} className={s.flow}>
          <Appear itemClassName={s.argsNotice}>
            {overridesMemory && (
              <Callout key="heap" tone="warn">
                {c.heapOverride}
              </Callout>
            )}
          </Appear>
          <div className={s.inlineActions}>
            <Button size="sm" loading={saving} disabled={!dirty} focusableWhenDisabled disabledReason={parsed === null ? c.invalidArgs : undefined} onClick={() => void save()}>{c.saveArgs}</Button>
            <Button size="sm" variant="ghost" disabled={saving || draft === null} onClick={() => setDraft(null)}>{c.reset}</Button>
          </div>
          <div ref={stack} className={s.subsection}>
            <span className={s.subheading}>{c.env}</span>
            <span className={s.mutedText}>{c.envDesc}</span>
            {globalEnvVars.map((v) => (
              <div className={s.backupLine} key={v.name}>
                <code>{v.name}={v.value}</code>
                <Button size="sm" variant="ghost" disabled={writing} onClick={() => void writeEnv(globalEnvVars.filter((item) => item.name !== v.name), false)}>
                  {c.remove}
                </Button>
              </div>
            ))}
            <div className={s.inlineActions}>
              <TextInput className={s.envField} size="sm" aria-label={c.name} placeholder={c.name} value={name} disabled={writing} invalid={name !== "" && invalid !== undefined} onChange={setName} />
              <TextInput className={s.envField} size="sm" aria-label={c.value} placeholder={c.value} value={value} disabled={writing} onChange={setValue} onEnter={add} />
              <Button size="sm" disabled={writing} disabledReason={invalid} onClick={add}>{c.add}</Button>
            </div>
          </div>
        </div>
      </div>
    </Card>
  );
}

export function GameSection() {
  return (
    <>
      <MemoryCard />
      <IsolationCard />
      <NewInstanceCard />
      <DefaultWindowCard />
      <GlobalLaunchArgsCard />
    </>
  );
}
