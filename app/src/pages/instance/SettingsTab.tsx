// 实例设置：外观、内存、Java、JVM 参数、版本隔离与窗口、启动前后命令与环境变量、实例管理。
// 实例名称、介绍与 JVM 参数等自由文本显式保存，免得输入到一半就写回。
// 保存是乐观的：控件先显示新值，失败时统一错误处理报错、控件回到磁盘上的值。

import { Banner, BannerSlot } from "../../ui/Banner";
import { Card } from "../../ui/Card";
import { AppearanceCard } from "./AppearanceCard";
import { SETTINGS_COPY } from "./copy";
import styles from "./instance.module.css";
import { ISOLATION_SWITCH_COPY } from "./isolation-copy";
import { LaunchHooksCards } from "./LaunchHooksCards";
import { ModuleError } from "./parts";
import { ManageCard } from "./settings-tab/ManageCard";
import { JavaCard, MemoryCard } from "./settings-tab/RuntimeCards";
import { useSettingsLayout, type SettingsTabProps } from "./settings-tab/SettingsLayout";
import { JvmCard, WindowCard } from "./settings-tab/StartupCards";

export type { SettingsEditor, SettingsTabProps } from "./settings-tab/SettingsLayout";

export function SettingsTab({ inst, queryId, ops }: SettingsTabProps) {
  const { settings, editor, switching, java, memory, hooks, gate, stack, grid, press } = useSettingsLayout(inst, queryId, ops);

  if (settings.status === "error") {
    return (
      <Card padding="lg">
        <ModuleError title={SETTINGS_COPY.settingsError} error={settings.error} onRetry={settings.reload} />
      </Card>
    );
  }

  return (
    <div ref={stack} className={styles.stack}>
      <BannerSlot>
        {ops.busy && <Banner key="running" tone="info" title={SETTINGS_COPY.runningNote} />}
        {ops.settingsReason !== undefined && <Banner key="locked" tone="info" title={ops.settingsReason} />}
        {switching && <Banner key="isolating" tone="info" title={ISOLATION_SWITCH_COPY.switching} />}
      </BannerSlot>
      <div ref={grid} className={styles.settingsGrid}>
        <AppearanceCard inst={inst} editor={editor} view={gate.view} slow={gate.slow} />
        <MemoryCard inst={inst} editor={editor} memory={memory} view={gate.view} />
        <JavaCard inst={inst} editor={editor} java={java} view={gate.view} />
        <JvmCard editor={editor} java={java} view={gate.view} slow={gate.slow} onPress={press} />
        <WindowCard inst={inst} editor={editor} view={gate.view} ops={ops} />
        <LaunchHooksCards id={inst.id} hooks={hooks} locked={ops.settingsReason} view={gate.view} />
        <ManageCard inst={inst} ops={ops} editor={editor} view={gate.view} />
      </div>
    </div>
  );
}
