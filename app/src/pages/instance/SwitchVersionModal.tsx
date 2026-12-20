// 行更多菜单「更换版本…」的弹窗：列出这个 Mod 在平台上与本实例匹配的版本，当前版本标出来，带发布日期与版本类型；
// 选定一个由页面换上（与更新同一条命令）。版本列表按实例的游戏版本与能跑的加载器下推过滤：CurseForge 不带游戏版本时
// 只翻得到最新的几百个文件，文件多的大 Mod 在较早的游戏版本上会列不出版本；后端缓存里有这个工程完整的列表时直接在它上面筛，
// 打开过发现页详情的不再多发请求。列表晚到时弹窗随外形形变，layoutKey 只取外形，点选不量布局。

import { useState } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes, formatIsoDate } from "../../domain/format";
import { runnableLoaders } from "../../domain/runnable-loaders";
import { useModVersions, type ModVersionInfo } from "../../state/queries/discover";
import { Button } from "../../ui/Button";
import { EmptyState } from "../../ui/EmptyState";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { fitsInstance } from "../discover/versions";
import { MOD_CHANNEL_LABEL, SWITCH_VERSION_COPY } from "./copy";
import type { ModRow } from "./model";
import { loadableView, ModuleError, useModuleView } from "./parts";
import styles from "./SwitchVersionModal.module.css";

/** 骨架的行数：匹配的版本通常更多，多出的在列表到达后接在下面。 */
const SKELETON_ROWS = 5;

export interface SwitchVersionModalProps {
  open: boolean;
  inst: InstanceSummary;
  /** 有平台来源的一行：platform、projectId 与 versionId 都不为 null。 */
  row: ModRow;
  /** 此刻不能改 Mod 文件的原因（游戏运行、安装中等）；确认键随之带原因禁用。 */
  lock: string | undefined;
  onClose(): void;
  /** 选定的版本，连同列出的全部版本（发布时间倒序）：页面据此判断换上后检查更新会不会又报出较新的版本。 */
  onConfirm(version: ModVersionInfo, listed: readonly ModVersionInfo[]): void;
}

export function SwitchVersionModal({ open, inst, row, lock, onClose, onConfirm }: SwitchVersionModalProps) {
  const { platform, projectId, versionId } = row;
  if (platform === null || projectId === null || versionId === null) throw new Error(`${row.fileName} 没有平台来源，不能更换版本`);
  const mc = inst.mcVersion;
  const versions = useModVersions(platform, projectId, mc === null ? [] : [mc], runnableLoaders(inst.loader, mc), null);
  const load = useModuleView(versions);
  // 只列装得进实例的：页面拿这份判断换上后检查更新还会不会报出较新的版本，混进不匹配的当前版本就会误报
  const listed = versions.status === "ready" ? versions.data.versions.filter((v) => fitsInstance(v, inst, "mod")) : null;
  // 先选中当前版本：列表一打开就看得出现在装的是哪一个，键盘焦点也落在它上面
  const [picked, setPicked] = useState<string>(versionId);
  const chosen = listed === null ? undefined : listed.find((v) => v.version_id === picked);
  const confirmReason = lock !== undefined ? lock : chosen === undefined ? SWITCH_VERSION_COPY.nonePicked : chosen.version_id === versionId ? SWITCH_VERSION_COPY.alreadyCurrent : undefined;
  const truncated = versions.status === "ready" && versions.data.truncated;
  const layoutKey = load.view !== "ready" ? load.view : listed === null || listed.length === 0 ? "empty" : `${listed.length}${truncated ? "+" : ""}`;

  const confirm = () => {
    if (chosen === undefined || listed === null) throw new Error("没有选定的版本时确认键不可用");
    onConfirm(chosen, listed);
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      title={SWITCH_VERSION_COPY.title(row.name)}
      subtitle={SWITCH_VERSION_COPY.subtitle}
      layoutKey={layoutKey}
      footer={
        <>
          <Button onClick={onClose}>{SWITCH_VERSION_COPY.cancel}</Button>
          <Button variant="primary" disabledReason={confirmReason} onClick={confirm}>
            {SWITCH_VERSION_COPY.confirm}
          </Button>
        </>
      }
    >
      <Loadable view={loadableView(load.view)} skeleton={<VersionsSkeleton />}>
        {() => {
          if (versions.status === "error") return <ModuleError title={SWITCH_VERSION_COPY.loadFailed} error={versions.error} onRetry={versions.reload} />;
          if (listed === null) throw new Error("版本列表既没读到也没出错，却不在加载态");
          if (listed.length === 0) return <EmptyState compact icon="search" title={SWITCH_VERSION_COPY.empty} />;
          return (
            <div className={styles.body}>
              <List variant="inset" aria-label={SWITCH_VERSION_COPY.listLabel} select={{ selected: picked, onSelect: setPicked }}>
                {listed.map((v) => (
                  <ListRow key={v.version_id} value={v.version_id} title={<VersionTitle version={v} current={v.version_id === versionId} />} meta={versionMeta(v)} />
                ))}
              </List>
              {truncated && <p className={styles.hint}>{SWITCH_VERSION_COPY.truncated}</p>}
              {row.pack !== null && <p className={styles.hint}>{SWITCH_VERSION_COPY.packNote}</p>}
            </div>
          );
        }}
      </Loadable>
    </Modal>
  );
}

/** 版本号后面跟版本类型（正式版不标）与「当前版本」。 */
function VersionTitle({ version, current }: { version: ModVersionInfo; current: boolean }) {
  const channel = version.release_channel;
  return (
    <span className={styles.title}>
      <span className={styles.number}>{version.version_number}</span>
      {channel === "beta" && (
        <Tag size="sm" tone="warn">
          {MOD_CHANNEL_LABEL.beta}
        </Tag>
      )}
      {channel === "alpha" && (
        <Tag size="sm" tone="danger">
          {MOD_CHANNEL_LABEL.alpha}
        </Tag>
      )}
      {current && (
        <Tag size="sm" tone="accent">
          {SWITCH_VERSION_COPY.current}
        </Tag>
      )}
    </span>
  );
}

/** 发布日期与文件大小；平台没给的那一项不写。 */
function versionMeta(version: ModVersionInfo): string {
  const date = formatIsoDate(version.date_published);
  return [date, version.file_size === null ? null : formatBytes(version.file_size)].filter((part): part is string => part !== null).join(" · ");
}

function VersionsSkeleton() {
  return (
    <div className={styles.skeletons}>
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <span key={i} className={styles.rowSkeleton}>
          <Skeleton shape="block" width="35%" height={12} radius="xs" />
          <Skeleton shape="block" width="55%" height={10} radius="xs" />
        </span>
      ))}
    </div>
  );
}
