import { AnimatePresence } from "framer-motion";
import { useState, type ReactNode } from "react";
import { Icon } from "../../../art/Icon";
import { ACTION_ERROR, CRASH_CATEGORY, CRASH_COPY, lockReason, TOAST_COPY } from "../../../copy/flows";
import { JAVA_AUTO, type InstanceSettings, type InstanceSummary } from "../../../domain/adapt";
import { formatMemory } from "../../../domain/format";
import { COPY_FEEDBACK_MS } from "../../../domain/limits";
import { useNav, useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import type { InstanceTab } from "../../../state/route";
import { Appear } from "../../../ui/Appear";
import { Button, GlyphSlot } from "../../../ui/Button";
import { CopyButton } from "../../../ui/KV";
import { CRASH_PAGE_COPY, DEPS_COPY, MODS_COPY, SETTINGS_COPY } from "../copy";
import styles from "../instance.module.css";
import type { CrashFix } from "../model";
import { upgradeEntryReason, type InstanceOps } from "../ops";
import { UpgradeInstanceModal } from "../UpgradeInstanceModal";
import { useDependencyRepair } from "../useDependencyRepair";
import type { ModSwitches } from "./ActionCards";

export type Done = { note: string; undo: (() => void) | null };

const FIX_ICON: Readonly<Record<CrashFix["kind"], "memory" | "java" | "mod" | "download" | "arrow-up" | "compass" | "wrench" | "monitor" | "terminal" | "settings">> = {
  raise_memory: "memory",
  memory_at_cap: "memory",
  lower_memory: "memory",
  memory_in_jvm_args: "memory",
  memory_in_global_args: "memory",
  use_64bit_java: "java",
  jvm_args: "terminal",
  switch_java: "java",
  download_java: "java",
  enable_mod: "mod",
  install_dependency: "download",
  search_provider: "compass",
  update_loader: "arrow-up",
  find_mod_version: "compass",
  disable_mod: "mod",
  view_mod: "mod",
  keep_latest: "mod",
  repair: "wrench",
  use_opengl: "monitor",
  driver_steps: "monitor",
  compare_log: "terminal",
};

function fixTitle(fix: CrashFix): string {
  switch (fix.kind) {
    case "raise_memory":
    case "memory_at_cap":
    case "lower_memory":
    case "memory_in_jvm_args":
    case "memory_in_global_args":
    case "use_64bit_java":
      return CRASH_CATEGORY.out_of_memory.label;
    case "jvm_args":
      return CRASH_CATEGORY.jvm_args_invalid.label;
    case "switch_java":
    case "download_java":
      return CRASH_CATEGORY.java_version_mismatch.label;
    case "enable_mod":
    case "install_dependency":
      return CRASH_CATEGORY.missing_dependency.label;
    case "search_provider":
      return CRASH_CATEGORY.missing_language_provider.label;
    case "update_loader":
      return CRASH_CATEGORY.game_version_mismatch.label;
    case "find_mod_version":
    case "disable_mod":
    case "view_mod":
    case "repair":
    case "driver_steps":
      return CRASH_CATEGORY[fix.category].label;
    case "use_opengl":
      return CRASH_PAGE_COPY.graphicsApi;
    case "keep_latest":
      return CRASH_CATEGORY.duplicate_mod.label;
    case "compare_log":
      return CRASH_PAGE_COPY.compareLog;
  }
}

export function FixRow({
  fix,
  inst,
  ops,
  settings,
  switches,
  done,
  onDone,
  onUndone,
  onTab,
  onRename,
}: {
  fix: CrashFix;
  inst: InstanceSummary;
  ops: InstanceOps;
  settings: InstanceSettings;
  switches: ModSwitches;
  done: Done | null;
  onDone(done: Done): void;
  onUndone(): void;
  onTab(tab: InstanceTab): void;
  onRename(): void;
}) {
  const actions = useLauncherActions();
  const { go } = useNav();
  const run = useRunner();
  const { copyText } = useShell();
  const repairDeps = useDependencyRepair(inst.id);
  const [busy, setBusy] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [upgrading, setUpgrading] = useState(false);
  const modLock = ops.modsReason;
  const settingsLock = ops.settingsReason;
  // options.txt 是游戏自己的文件：开着的游戏退出时会按内存里的状态重写它，写进去的留不住
  const optionsLock = settingsLock !== undefined ? settingsLock : ops.busy ? CRASH_PAGE_COPY.graphicsApiRunning : undefined;

  /** 改实例设置的一键尝试：可撤销，成功后通知「某某已改为」。 */
  const changeSetting = (patch: Partial<InstanceSettings>, item: string, value: string, note: string) => {
    const before: Partial<InstanceSettings> = {};
    for (const key of Object.keys(patch) as (keyof InstanceSettings)[]) Object.assign(before, { [key]: settings[key] });
    setBusy(true);
    void run(() => actions.updateInstanceSettings(inst.id, patch), ACTION_ERROR.instanceSettings).then((outcome) => {
      setBusy(false);
      if (!outcome.ok) return;
      const toast = TOAST_COPY.settingChanged(inst.name, item, value);
      actions.toast("success", toast.title, toast.body);
      onDone({
        note,
        undo: () => {
          void run(() => actions.updateInstanceSettings(inst.id, before), ACTION_ERROR.instanceSettings).then((back) => {
            if (back.ok) onUndone();
          });
        },
      });
    });
  };

  /** 改用 OpenGL：撤销是写回原来的取值；本来就是 OpenGL 时什么都没改，也就没有可撤销的。 */
  const useOpengl = () => {
    setBusy(true);
    void run(() => actions.setGraphicsBackend(inst.id, "opengl"), ACTION_ERROR.graphicsApi).then((outcome) => {
      setBusy(false);
      if (!outcome.ok) return;
      const before = outcome.value;
      if (before === "opengl") {
        onDone({ note: CRASH_PAGE_COPY.openglAlready, undo: null });
        return;
      }
      const toast = TOAST_COPY.settingChanged(inst.name, CRASH_PAGE_COPY.graphicsApi, "OpenGL");
      actions.toast("success", toast.title, toast.body);
      onDone({
        note: CRASH_PAGE_COPY.openglDone,
        undo: () => {
          void run(() => actions.setGraphicsBackend(inst.id, before), ACTION_ERROR.graphicsApi).then((back) => {
            if (back.ok) onUndone();
          });
        },
      });
    });
  };

  /** 停用 / 启用 Mod 的一键尝试：不走「已改为」的通知，统一写「已停用」。 */
  const toggleMods = (files: readonly { fileName: string; name: string }[], enabled: boolean, note: string) => {
    setBusy(true);
    void switches.set(files.map((f) => f.fileName), enabled).then((ok) => {
      setBusy(false);
      if (!ok) return;
      const names = files.map((f) => f.name);
      if (enabled) actions.toast("info", CRASH_PAGE_COPY.enabledToast(names));
      else actions.toast("info", CRASH_PAGE_COPY.disabledToast(names), CRASH_PAGE_COPY.suspectDisabledBody);
      onDone({ note, undo: null });
    });
  };
  // 同一个文件在「日志指向的 Mod」上的启停还没回来时，盘上是哪个名字未知
  const modReason = (files: readonly { fileName: string }[]): string | undefined =>
    modLock !== undefined ? modLock : switches.pending(files.map((f) => f.fileName)) ? MODS_COPY.togglePending : undefined;

  /** 去发现页找 Mod，安装目标预选为此实例；日志没点名时不带关键词。 */
  const searchMods = (query: string | null) =>
    go(query === null ? { page: "discover", kind: "mod", forInstance: inst.id } : { page: "discover", query, kind: "mod", forInstance: inst.id });

  const button = (label: string, onClick: () => void, reason?: string) => (
    <Button size="sm" loading={busy} disabledReason={reason} onClick={onClick}>
      {label}
    </Button>
  );

  let note: string;
  let action: ReactNode = null;
  let extra: ReactNode = null;
  /** 完成前后都留着的按钮。 */
  let trailing: ReactNode = null;
  switch (fix.kind) {
    case "raise_memory":
      note = CRASH_COPY.memoryNote(fix.currentMb, fix.followsGlobal);
      action = button(
        CRASH_COPY.raiseMemory(fix.targetMb),
        () => changeSetting({ memoryMb: fix.targetMb }, CRASH_PAGE_COPY.memoryItem, formatMemory(fix.targetMb), CRASH_PAGE_COPY.memoryDone(fix.targetMb)),
        settingsLock,
      );
      break;
    case "memory_at_cap":
      note = CRASH_COPY.memoryAtCap(fix.totalMb);
      action = (
        <Button variant="ghost" size="sm" onClick={() => onTab("settings")}>
          {CRASH_COPY.openInstanceSettings}
        </Button>
      );
      break;
    case "lower_memory":
      note = CRASH_COPY.lowerMemoryNote(fix.currentMb);
      action = button(
        CRASH_COPY.lowerMemory(fix.targetMb),
        () => changeSetting({ memoryMb: fix.targetMb }, CRASH_PAGE_COPY.memoryItem, formatMemory(fix.targetMb), CRASH_PAGE_COPY.memoryDone(fix.targetMb)),
        settingsLock,
      );
      break;
    case "memory_in_jvm_args":
      note = CRASH_PAGE_COPY.memoryInJvmArgsNote;
      action = button(CRASH_COPY.openInstanceSettings, () => onTab("settings"));
      break;
    case "memory_in_global_args":
      note = CRASH_PAGE_COPY.memoryInGlobalArgsNote;
      action = button(SETTINGS_COPY.globalSettings, () => go({ page: "settings", section: "game" }));
      break;
    case "use_64bit_java":
      note = CRASH_PAGE_COPY.java64Note;
      action = button(CRASH_COPY.use64BitJava, () => changeSetting({ java: JAVA_AUTO }, CRASH_PAGE_COPY.javaItem, SETTINGS_COPY.javaAuto, CRASH_PAGE_COPY.java64Done), settingsLock);
      break;
    case "jvm_args":
      note = CRASH_PAGE_COPY.jvmArgsNote[fix.place];
      action = (
        <>
          {fix.place !== "global" && button(CRASH_COPY.openInstanceSettings, () => onTab("settings"))}
          {fix.place !== "instance" && button(SETTINGS_COPY.globalSettings, () => go({ page: "settings", section: "game" }))}
        </>
      );
      break;
    case "switch_java":
      note = CRASH_PAGE_COPY.javaNote(fix.major);
      action = button(
        CRASH_PAGE_COPY.switchJava(fix.major),
        () => changeSetting({ java: fix.path }, CRASH_PAGE_COPY.javaItem, CRASH_PAGE_COPY.javaValue(fix.major), CRASH_PAGE_COPY.javaDone(fix.major)),
        settingsLock,
      );
      break;
    case "download_java":
      note = CRASH_PAGE_COPY.javaDownloadNote(fix.major);
      action = button(CRASH_PAGE_COPY.downloadJava(fix.major), () => {
        setBusy(true);
        // 日志指明要这个主版本，自动选择未必挑得到它（游戏版本要求的可能更低），装好后固定给这个实例
        void run(() => actions.installJava(fix.major, { pinFor: inst.id }), ACTION_ERROR.installJava).then((outcome) => {
          setBusy(false);
          if (outcome.ok) onDone({ note: CRASH_PAGE_COPY.javaQueued, undo: null });
        });
      });
      break;
    case "enable_mod":
      note = CRASH_PAGE_COPY.enableModNote;
      action = button(CRASH_PAGE_COPY.enableMod(fix.name), () => toggleMods([fix], true, CRASH_PAGE_COPY.enabledDone(fix.name)), modReason([fix]));
      break;
    case "install_dependency": {
      const { detail } = fix;
      note = CRASH_PAGE_COPY.installDependencyNote;
      action = button(
        DEPS_COPY.repair,
        () => {
          const fallback = { label: detail === null ? CRASH_PAGE_COPY.findOnDiscover : CRASH_PAGE_COPY.searchMod(detail), onPick: () => searchMods(detail) };
          void repairDeps(fallback).then((queued) => {
            if (queued) onDone({ note: CRASH_PAGE_COPY.installDependencyQueued, undo: null });
          });
        },
        modLock,
      );
      break;
    }
    case "search_provider":
      note = CRASH_PAGE_COPY.searchProviderNote;
      action = button(CRASH_PAGE_COPY.searchMod(fix.detail), () => searchMods(fix.detail));
      break;
    case "update_loader":
      note = CRASH_PAGE_COPY.updateLoaderNote;
      // 与头图菜单的「升级游戏版本」同一个入口判断：装着 OptiFine 或 LiteLoader 的预检必定拦下，不等预检直接说
      action = button(CRASH_PAGE_COPY.updateLoader, () => setUpgrading(true), upgradeEntryReason(inst, ops.upgradeReason));
      break;
    case "find_mod_version":
      note = CRASH_PAGE_COPY.findModVersionNote;
      action = button(CRASH_PAGE_COPY.findOnDiscover, () => searchMods(fix.detail));
      break;
    case "disable_mod":
      note = CRASH_PAGE_COPY.disableModNote;
      action = button(
        fix.category === "optifine_incompatible" ? CRASH_PAGE_COPY.disableOptifine : CRASH_PAGE_COPY.disableMod(fix.name),
        () => toggleMods([fix], false, CRASH_PAGE_COPY.disabledDone(1)),
        modReason([fix]),
      );
      break;
    case "view_mod":
      note = CRASH_PAGE_COPY.viewModNote(fix.name);
      action = button(CRASH_PAGE_COPY.viewMods, () => onTab("mods"));
      break;
    case "keep_latest":
      note = CRASH_PAGE_COPY.keepLatestNote(fix.disable.length);
      action = button(CRASH_PAGE_COPY.keepLatest, () => toggleMods(fix.disable, false, CRASH_PAGE_COPY.disabledDone(fix.disable.length)), modReason(fix.disable));
      break;
    case "repair":
      note = inst.status === "installing" ? CRASH_PAGE_COPY.repairDone : CRASH_PAGE_COPY.repairNote;
      if (inst.status !== "installing") action = button(SETTINGS_COPY.repairTitle, ops.repair, ops.repairReason);
      extra = (
        <>
          {fix.changeGameDir && (
            <Button variant="ghost" size="sm" onClick={() => go({ page: "settings", section: "storage" })}>
              {CRASH_PAGE_COPY.changeGameDir}
            </Button>
          )}
          {fix.renameInstance && (
            <Button variant="ghost" size="sm" disabledReason={lockReason(ops.locks.rename, "rename")} onClick={onRename}>
              {CRASH_PAGE_COPY.renameInstance}
            </Button>
          )}
        </>
      );
      break;
    case "use_opengl":
      note = CRASH_PAGE_COPY.openglNote;
      action = button(CRASH_PAGE_COPY.useOpengl, useOpengl, optionsLock);
      break;
    case "driver_steps": {
      // 箭头始终是同一个朝下的图标，展开时翻转朝上（样式按 aria-expanded 转它），不换图标
      const toggle = (
        <Button variant="ghost" size="sm" iconRight="chevron-down" className={styles.stepsToggle} aria-expanded={expanded} onClick={() => setExpanded((v) => !v)}>
          {CRASH_PAGE_COPY.driverSteps}
        </Button>
      );
      const offer = fix.gpu;
      if (offer === null) {
        note = CRASH_PAGE_COPY.driverNote;
        action = toggle;
        break;
      }
      note = CRASH_PAGE_COPY.gpuNote;
      action = button(CRASH_PAGE_COPY.switchGpu, () => {
        setBusy(true);
        void run(() => actions.switchToDedicatedGpu(offer.javaPath), ACTION_ERROR.dedicatedGpu).then((outcome) => {
          setBusy(false);
          if (!outcome.ok) return;
          actions.toast("success", CRASH_PAGE_COPY.gpuToast, CRASH_PAGE_COPY.gpuToastBody(offer.highPerformance));
          onDone({ note: CRASH_PAGE_COPY.gpuDone, undo: null });
        });
      });
      // 改用独立显卡之后还崩溃，更新驱动就是下一步：处理办法在完成态里也留着
      trailing = toggle;
      break;
    }
    case "compare_log":
      note = CRASH_PAGE_COPY.compareLogNote;
      action = button(CRASH_PAGE_COPY.open, () => onTab("logs"));
      break;
  }

  const isDone = done !== null;
  return (
    <li className={styles.fixRow}>
      <div className={styles.row}>
        <span className={styles.fixIcon} data-done={isDone || undefined} aria-hidden="true">
          {/* 完成时对勾从 0.6 弹出、原图标原位淡出，底色上的字色同时过渡成成功色：看得出是刚刚做完的 */}
          <GlyphSlot glyph={isDone ? "check" : FIX_ICON[fix.kind]}>
            <Icon name={isDone ? "check" : FIX_ICON[fix.kind]} size={16} />
          </GlyphSlot>
        </span>
        <div className={styles.rowMain}>
          <span className={styles.rowTitle}>{fixTitle(fix)}</span>
          <span className={styles.rowSub}>{isDone ? done.note : note}</span>
        </div>
        <div className={styles.rowActions}>
          {isDone
            ? done.undo !== null && (
                // 能撤销的只有改实例设置的那几项与图形 API，撤销写的是同一处，挡着它们的也是同一个原因
                <Button variant="ghost" size="sm" disabledReason={fix.kind === "use_opengl" ? optionsLock : settingsLock} onClick={done.undo}>
                  {CRASH_PAGE_COPY.undo}
                </Button>
              )
            : action}
          {!isDone && extra}
          {trailing}
        </div>
      </div>
      {/* 展开时步骤淡入落位、收起时脱离布局原地淡出；后面的行与下面的卡由所在列表与列的让位滑过去，不动高度 */}
      <Appear>
        {fix.kind === "driver_steps" && expanded && (
          <ol className={styles.steps}>
            <li>{CRASH_PAGE_COPY.driverStep1}</li>
            {/* 有「改用独立显卡」时手动去 Windows 里设高性能就是同一件事，不再列 */}
            {fix.gpu === null && <li>{CRASH_PAGE_COPY.driverStep2}</li>}
            {fix.gpu === null && fix.javaPath !== null && (
              <li className={styles.stepCopy}>
                <code className={styles.path}>{fix.javaPath}</code>
                <CopyButton text={fix.javaPath} label={CRASH_PAGE_COPY.copyJava} onCopy={copyText} feedbackMs={COPY_FEEDBACK_MS} />
              </li>
            )}
          </ol>
        )}
      </Appear>
      <AnimatePresence>
        {upgrading && (
          <UpgradeInstanceModal
            key="upgrade"
            inst={inst}
            lockReason={ops.upgradeReason}
            updateLoader
            onQueued={() => onDone({ note: CRASH_PAGE_COPY.updateLoaderQueued, undo: null })}
            onClose={() => setUpgrading(false)}
          />
        )}
      </AnimatePresence>
    </li>
  );
}
