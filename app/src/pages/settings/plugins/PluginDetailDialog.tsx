// 已安装插件的详情：宿主停用的原因、发布者换钥、待确认的更新与新版本、启用开关、逐项权限、清单声明的设置项、插件信息，
// 底栏是移除与回滚。权限与设置即时写入；恶意插件不给开关，只列出它被停用前获得过的权限。
// 只在插件系统运行时打开：其余时候后端拒绝这里的每一条命令。

import { useState } from "react";
import { COPY_FEEDBACK_MS } from "../../../domain/limits";
import { useRunner } from "../../../shell/useRunner";
import { useShell } from "../../../shell/shell";
import { useLauncherActions } from "../../../state/launcher";
import { acceptUpdate, rollback, setEnabled, uninstall, type PluginOverviewDto, type PluginSummaryDto } from "../../../state/plugins";
import { usePluginIndex } from "../../../state/queries/plugins";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { KV, type KVRow } from "../../../ui/KV";
import { Modal } from "../../../ui/Modal";
import { SectionTitle } from "../../../ui/SectionTitle";
import { SettingRow } from "../../../ui/SettingRow";
import { Toggle } from "../../../ui/Toggle";
import { PluginIcon } from "../../shared/PluginIcon";
import { useSettingWrite } from "../write";
import { PLUGIN_DETAIL_COPY as c, SOURCE_LABEL } from "./copy";
import { enableBlockedReason, grantedReadsAndSends, pastPermissions, pendingReadsAndSends, permissionTitle, publisherChanged, statusNote } from "./model";
import { PermissionList, PermissionToggleRow, ReadsAndSendsNote } from "./PermissionViews";
import { PluginSettingsForm } from "./PluginSettingsForm";
import styles from "./plugins.module.css";

export interface PluginDetailDialogProps {
  plugin: PluginSummaryDto;
  overview: PluginOverviewDto;
  /** 正在为「更新」读取安装预览。 */
  previewing: boolean;
  onUpdate: (version: string) => void;
  /** 移除前先关详情：确认之后插件就不在概览里了。 */
  onRemoved: () => void;
  onClose: () => void;
}

function StatusNote({ plugin }: { plugin: PluginSummaryDto }) {
  const note = statusNote(plugin.status);
  if (note === null) return null;
  if (plugin.status !== "revoked_malicious") {
    return (
      <Callout tone={note.tone} fullText>
        {note.text}
      </Callout>
    );
  }
  const past = pastPermissions(plugin);
  return (
    <Callout tone="danger" fullText>
      <span className={styles.calloutTitle}>{note.text}</span>
      <span className={styles.calloutBody}>{past.length === 0 ? c.pastNone : c.pastPermissions}</span>
      {past.length > 0 && (
        <ul className={styles.bulletList} aria-label={c.pastPermissions}>
          {past.map((permission) => (
            <li key={permission.key}>{permissionTitle(permission)}</li>
          ))}
        </ul>
      )}
    </Callout>
  );
}

function PendingUpdate({ plugin }: { plugin: PluginSummaryDto }) {
  const run = useRunner();
  const actions = useLauncherActions();
  const [accepting, setAccepting] = useState(false);
  const pending = plugin.pending_update;
  if (pending === null || plugin.status === "revoked_malicious") return null;
  const accept = async () => {
    setAccepting(true);
    const outcome = await run(() => acceptUpdate(plugin.id), c.acceptFailed);
    setAccepting(false);
    if (outcome.ok) actions.toast("success", c.updated(outcome.value.name, outcome.value.version));
  };
  return (
    <section className={styles.block}>
      <SectionTitle level={3}>{c.pendingTitle(pending.version)}</SectionTitle>
      <p className={styles.text}>{c.pendingBody}</p>
      <PermissionList permissions={pending.added_permissions} label={c.pendingTitle(pending.version)} />
      {pendingReadsAndSends(plugin.permissions, pending.added_permissions) && <ReadsAndSendsNote />}
      <div className={styles.controls}>
        <Button size="sm" variant="primary" loading={accepting} onClick={() => void accept()}>
          {c.acceptUpdate}
        </Button>
      </div>
    </section>
  );
}

function EnableRow({ plugin, overview }: { plugin: PluginSummaryDto; overview: PluginOverviewDto }) {
  const { confirm } = useShell();
  const write = useSettingWrite(plugin.status === "ok", c.enable, (next: boolean) => setEnabled(plugin.id, next));
  const onChange = (next: boolean) => {
    if (next && plugin.status === "revoked_defect") {
      void confirm({
        title: c.reEnableDefectConfirm.title(plugin.name),
        body: c.reEnableDefectConfirm.body,
        confirmLabel: c.reEnableDefectConfirm.confirm,
        tone: "danger",
      }).then((ok) => {
        if (ok) write.set(true);
      });
      return;
    }
    write.set(next);
  };
  return (
    <SettingRow title={c.enable} description={c.enableDesc}>
      <Toggle checked={write.value} onChange={onChange} ariaLabel={c.enable} disabledReason={enableBlockedReason(plugin, overview)} />
    </SettingRow>
  );
}

function Permissions({ plugin }: { plugin: PluginSummaryDto }) {
  // 恶意插件的权限已在顶部的说明里列出：它不能再运行，开关没有意义
  if (plugin.status === "revoked_malicious") return null;
  return (
    <section className={styles.block}>
      <SectionTitle level={3}>{c.permissionsTitle}</SectionTitle>
      {plugin.permissions.length === 0 ? (
        <p className={styles.text}>{c.noPermissions}</p>
      ) : (
        <div>
          {plugin.permissions.map((permission) => (
            <PermissionToggleRow key={permission.key} pluginId={plugin.id} permission={permission} />
          ))}
        </div>
      )}
      {grantedReadsAndSends(plugin.permissions) && <ReadsAndSendsNote />}
    </section>
  );
}

function infoRows(plugin: PluginSummaryDto): KVRow[] {
  const rows: KVRow[] = [
    { label: c.id, value: plugin.id, copy: plugin.id },
    { label: c.source, value: SOURCE_LABEL[plugin.source] },
    plugin.publisher_fingerprint === null
      ? { label: c.publisher, value: c.unsigned }
      : { label: c.publisher, value: plugin.publisher_fingerprint, copy: plugin.publisher_fingerprint },
    { label: c.license, value: plugin.license },
  ];
  if (plugin.repository !== null) rows.push({ label: c.repository, value: plugin.repository, copy: plugin.repository });
  return rows;
}

export function PluginDetailDialog({ plugin, overview, previewing, onUpdate, onRemoved, onClose }: PluginDetailDialogProps) {
  const run = useRunner();
  const actions = useLauncherActions();
  const { confirm, copyText } = useShell();
  const index = usePluginIndex(true);
  const entry = index.data === undefined ? undefined : index.data.entries.find((candidate) => candidate.id === plugin.id);
  const keyChanged = publisherChanged(plugin, entry);
  const [rollingBack, setRollingBack] = useState(false);

  const remove = async () => {
    const ok = await confirm({ title: c.removeConfirm.title(plugin.name), body: c.removeConfirm.body, confirmLabel: c.removeConfirm.confirm, tone: "danger" });
    if (!ok) return;
    onRemoved();
    const outcome = await run(() => uninstall(plugin.id), c.removeFailed);
    if (outcome.ok) actions.toast("success", c.removed(plugin.name));
  };

  const previous = plugin.previous_version;
  const back = async () => {
    if (previous === null) throw new Error(`插件 ${plugin.id} 没有上一版本，不该给出回滚`);
    const ok = await confirm({ title: c.rollbackConfirm.title(plugin.name), body: c.rollbackConfirm.body(previous), confirmLabel: c.rollbackConfirm.confirm });
    if (!ok) return;
    setRollingBack(true);
    const outcome = await run(() => rollback(plugin.id), c.rollbackFailed);
    setRollingBack(false);
    if (outcome.ok) actions.toast("success", c.rolledBack(outcome.value.name, outcome.value.version));
  };

  const malicious = plugin.status === "revoked_malicious";
  const footer =
    malicious || previous === null ? undefined : (
      <Button variant="secondary" icon="rollback" loading={rollingBack} onClick={() => void back()}>
        {c.rollback(previous)}
      </Button>
    );

  const update = plugin.update_available;
  return (
    <Modal
      open
      onClose={onClose}
      size="md"
      icon={
        <span className={styles.iconBox}>
          <PluginIcon id={plugin.id} version={plugin.version} hasIcon={plugin.has_icon} size={24} />
        </span>
      }
      title={plugin.name}
      subtitle={c.subtitle(plugin.version, SOURCE_LABEL[plugin.source])}
      footerStart={
        <Button variant="danger" icon="trash" onClick={() => void remove()}>
          {c.remove}
        </Button>
      }
      footer={footer}
    >
      <div className={styles.stack}>
        {plugin.description !== "" && <p className={styles.text}>{plugin.description}</p>}
        <StatusNote plugin={plugin} />
        {!malicious && keyChanged && (
          <Callout tone="warn" fullText>
            {c.publisherChanged}
          </Callout>
        )}
        {!malicious && <PendingUpdate plugin={plugin} />}
        {!malicious && plugin.pending_update === null && update !== null && !keyChanged && (
          <Callout
            tone="info"
            action={
              <Button size="sm" variant="ghost" loading={previewing} onClick={() => onUpdate(update)}>
                {c.update}
              </Button>
            }
          >
            {c.updateTitle(update)}
          </Callout>
        )}
        <div>
          <EnableRow plugin={plugin} overview={overview} />
        </div>
        <Permissions plugin={plugin} />
        {!malicious && plugin.settings.length > 0 && (
          <section className={styles.block}>
            <SectionTitle level={3}>{c.settingsTitle}</SectionTitle>
            <PluginSettingsForm plugin={plugin} />
          </section>
        )}
        <section className={styles.block}>
          <SectionTitle level={3}>{c.infoTitle}</SectionTitle>
          <KV rows={infoRows(plugin)} onCopy={copyText} copyFeedbackMs={COPY_FEEDBACK_MS} />
        </section>
      </div>
    </Modal>
  );
}
