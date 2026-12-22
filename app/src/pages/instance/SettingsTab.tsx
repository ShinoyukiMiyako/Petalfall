// 实例设置：外观、内存、Java、JVM 参数、版本隔离与窗口、启动前后命令与环境变量、实例管理。
// 实例名称、介绍与 JVM 参数等自由文本显式保存，免得输入到一半就写回。
// 保存是乐观的：控件先显示新值，失败时统一错误处理报错、控件回到磁盘上的值。

import { Banner, BannerSlot } from "../../ui/Banner";
import { Card } from "../../ui/Card";
import { AppearanceCard } from "./AppearanceCard";
import { LAUNCH_HOOKS_COPY, SETTINGS_COPY } from "./copy";
import styles from "./instance.module.css";
import { ISOLATION_SWITCH_COPY } from "./isolation-copy";
import { CommandsCard, EnvCard } from "./LaunchHooksCards";
import { ModuleError } from "./parts";
import { ManageCard } from "./settings-tab/ManageCard";
import { JavaCard, MemoryCard } from "./settings-tab/RuntimeCards";
import { useSettingsLayout, type SettingsTabProps } from "./settings-tab/SettingsLayout";
import { JvmCard, WindowCard } from "./settings-tab/StartupCards";

export type { SettingsEditor, SettingsTabProps } from "./settings-tab/SettingsLayout";

export function SettingsTab({ inst, queryId, ops }: SettingsTabProps) {
  const { settings, editor, switching, java, memory, hooks, gate, stack, grid, left, right, press } = useSettingsLayout(inst, queryId, ops);

  if (settings.status === "error") {
    return (
      <Card padding="lg">
        <ModuleError title={SETTINGS_COPY.settingsError} error={settings.error} onRetry={settings.reload} />
      </Card>
    );
  }

  const savedHooks = hooks.status === "ready" ? hooks.data : null;
  return (
    <div ref={stack} className={styles.stack}>
      <BannerSlot>
        {ops.busy && <Banner key="running" tone="info" title={SETTINGS_COPY.runningNote} />}
        {ops.settingsReason !== undefined && <Banner key="locked" tone="info" title={ops.settingsReason} />}
        {switching && <Banner key="isolating" tone="info" title={ISOLATION_SWITCH_COPY.switching} />}
      </BannerSlot>
      <div ref={grid} className={styles.settingsGrid}>
        <AppearanceCard inst={inst} editor={editor} view={gate.view} slow={gate.slow} />
        {/* 两列各自往下排，不按行对齐：各卡高度相差很大，同排对齐会在矮的那张下面留出大块空白 */}
        <div ref={left} className={styles.stack}>
          <MemoryCard inst={inst} editor={editor} memory={memory} view={gate.view} />
          <JvmCard editor={editor} java={java} view={gate.view} slow={gate.slow} onPress={press} />
          {hooks.status !== "error" && <CommandsCard id={inst.id} saved={savedHooks} locked={ops.settingsReason} view={gate.view} />}
        </div>
        <div ref={right} className={styles.stack}>
          <JavaCard inst={inst} editor={editor} java={java} view={gate.view} />
          <WindowCard inst={inst} editor={editor} view={gate.view} ops={ops} />
          {hooks.status !== "error" && <EnvCard id={inst.id} saved={savedHooks} locked={ops.settingsReason} view={gate.view} />}
        </div>
        {/* 命令与环境变量存在同一份文件里，读不出来时两张卡都不画，通栏报一次 */}
        {hooks.status === "error" && (
          <Card padding="lg" className={styles.settingsWide}>
            <ModuleError title={LAUNCH_HOOKS_COPY.loadError} error={hooks.error} onRetry={hooks.reload} />
          </Card>
        )}
        <ManageCard inst={inst} ops={ops} editor={editor} view={gate.view} />
      </div>
    </div>
  );
}
