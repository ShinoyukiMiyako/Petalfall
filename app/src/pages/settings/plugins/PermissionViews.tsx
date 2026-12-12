// 插件权限的两种摆法：安装预览与恶意插件说明里的只读列表；详情里逐项收回、重新授予的开关行。
// 每项写后果（可连接某主机、可查看实例……），下面是作者说明；通配主机单独标出范围；读类与联网同时授予时另起一行组合提示。

import { setPermission, type PluginPermissionDto } from "../../../state/plugins";
import { SettingRow } from "../../../ui/SettingRow";
import { Tag } from "../../../ui/Tag";
import { Toggle } from "../../../ui/Toggle";
import { useSettingWrite } from "../write";
import { PERMISSION_COPY as c } from "./copy";
import { permissionTitle, wideSuffix } from "./model";
import styles from "./plugins.module.css";

function PermissionTitle({ permission, added }: { permission: PluginPermissionDto; added: boolean }) {
  return (
    <span className={styles.permTitle}>
      {permissionTitle(permission)}
      {permission.wide && (
        <Tag size="sm" tone="warn">
          {c.wideTag}
        </Tag>
      )}
      {added && (
        <Tag size="sm" tone="accent">
          {c.newTag}
        </Tag>
      )}
    </span>
  );
}

/** 作者说明与范围提示；两样都没有时为 null。 */
function PermissionNotes({ permission }: { permission: PluginPermissionDto }) {
  const suffix = wideSuffix(permission);
  if (permission.reason === "" && suffix === null) return null;
  return (
    <>
      {permission.reason !== "" && <span className={styles.permNoteLine}>{c.reason(permission.reason)}</span>}
      {suffix !== null && <span className={styles.wideNote}>{c.wideNote(suffix)}</span>}
    </>
  );
}

/** 只读列表。added 里的权限键标「新增」（升级时相对已授予集合新增的那些）。 */
export function PermissionList({ permissions, added = [], label }: { permissions: readonly PluginPermissionDto[]; added?: readonly string[]; label: string }) {
  return (
    <ul className={styles.permList} aria-label={label}>
      {permissions.map((permission) => (
        <li key={permission.key} className={styles.perm} data-wide={permission.wide || undefined}>
          <PermissionTitle permission={permission} added={added.includes(permission.key)} />
          <span className={styles.permNote}>
            <PermissionNotes permission={permission} />
          </span>
        </li>
      ))}
    </ul>
  );
}

/** 读类与联网同时出现时的组合提示。 */
export function ReadsAndSendsNote() {
  return <p className={styles.combo}>{c.readsAndSends}</p>;
}

/** 详情里的一项权限：开关即时写入，收回后插件对应的调用返回权限被拒绝。 */
export function PermissionToggleRow({ pluginId, permission }: { pluginId: string; permission: PluginPermissionDto }) {
  const title = permissionTitle(permission);
  const write = useSettingWrite(permission.granted, title, (granted: boolean) => setPermission(pluginId, permission.key, granted));
  const notes = <PermissionNotes permission={permission} />;
  return (
    <SettingRow title={<PermissionTitle permission={permission} added={false} />} description={permission.reason === "" && !permission.wide ? undefined : notes}>
      <Toggle checked={write.value} onChange={write.set} ariaLabel={title} />
    </SettingRow>
  );
}
