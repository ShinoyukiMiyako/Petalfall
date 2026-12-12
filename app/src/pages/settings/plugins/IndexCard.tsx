// 插件索引：列出索引里的插件，本机够得着的最新版本可以安装或更新，一个版本都够不着的标「需要更新版本的落樱」。
// 打开分区时后端缓存超过 10 分钟就重取；「刷新」跳过缓存。这次没取到、用的是缓存时写明。

import { useEffect, useState } from "react";
import { formatRelative } from "../../../domain/format";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useRunner } from "../../../shell/useRunner";
import { errorText } from "../../../state/errors";
import { refreshIndex, type PluginIndexDto, type PluginIndexEntryDto, type PluginSummaryDto } from "../../../state/plugins";
import { usePluginIndex } from "../../../state/queries/plugins";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { EmptyState } from "../../../ui/EmptyState";
import { List, ListRow } from "../../../ui/ListRow";
import { Loadable } from "../../../ui/Loadable";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { LOAD_COPY } from "../copy";
import s from "../settings.module.css";
import { INDEX_COPY as c } from "./copy";
import { indexEntryAction } from "./model";

/** md 列表行的高度，占位按它画。 */
const ROW_SKELETON = 56;

export interface IndexCardProps {
  /** 已安装插件列表：用于对照发布者换钥与恶意状态，避免渲染必败的更新按钮。 */
  installed?: readonly PluginSummaryDto[];
  /** 正在读取安装预览的条目 id；没有为 null。 */
  previewing: string | null;
  /** 分区任意入口正在读取安装预览：其余安装或更新按钮禁用，避免并发触发预览。 */
  previewBusy?: boolean;
  onInstall: (entry: PluginIndexEntryDto, version: string) => void;
}

function EntryTrailing({ entry, installed, previewing, previewBusy, onInstall }: { entry: PluginIndexEntryDto } & IndexCardProps) {
  const current = installed?.find((plugin) => plugin.id === entry.id);
  const action = indexEntryAction(entry, current);
  switch (action.kind) {
    case "needs-newer":
      return (
        <Tag size="sm" tone="warn">
          {c.needsNewer}
        </Tag>
      );
    case "installed":
      return (
        <Tag size="sm" tone="ok">
          {c.installed}
        </Tag>
      );
    case "blocked":
      return (
        <Tag size="sm" tone={action.reason === "revoked-malicious" ? "danger" : "warn"}>
          {action.reason === "revoked-malicious" ? c.revokedMalicious : c.publisherChanged}
        </Tag>
      );
    case "install":
    case "update":
      return (
        <Button
          size="sm"
          variant={action.kind === "install" ? "secondary" : "primary"}
          icon="download"
          loading={previewing === entry.id}
          disabled={Boolean(previewBusy) && previewing !== entry.id}
          aria-label={action.kind === "install" ? c.installAria(entry.name) : c.updateAria(entry.name)}
          onClick={() => onInstall(entry, action.version)}
        >
          {action.kind === "install" ? c.install : c.update}
        </Button>
      );
  }
}

function EntryTitle({ entry }: { entry: PluginIndexEntryDto }) {
  return (
    <span className={s.titleWithTag}>
      {entry.name}
      {entry.latest !== null && (
        <Tag size="sm" tone="outline">
          {entry.latest.version}
        </Tag>
      )}
    </span>
  );
}

function IndexBody({ index, ...props }: { index: PluginIndexDto } & IndexCardProps) {
  return (
    <div className={s.cardBody}>
      {index.stale && (
        <Callout tone="warn" fullText>
          {c.stale}
        </Callout>
      )}
      {index.entries.length === 0 ? (
        <EmptyState compact icon="box" title={c.empty} />
      ) : (
        <List aria-label={c.title}>
          {index.entries.map((entry) => (
            <ListRow key={entry.id} title={<EntryTitle entry={entry} />} meta={entry.description} trailing={<EntryTrailing entry={entry} {...props} />} />
          ))}
        </List>
      )}
    </div>
  );
}

export function IndexCard(props: IndexCardProps) {
  const index = usePluginIndex(true);
  const { refresh: reread } = index;
  // 前端缓存会一直留着上次读到的索引：每次打开分区都问一次后端，由后端按自己的缓存时刻决定要不要重取。
  // 初次订阅的请求还在路上时这一下不再发
  useEffect(() => {
    reread();
  }, [reread]);
  const gate = useLoadingGate(index.status === "loading");
  const run = useRunner();
  const [refreshing, setRefreshing] = useState(false);

  const refresh = async () => {
    setRefreshing(true);
    await run(() => refreshIndex(), c.refreshFailed);
    setRefreshing(false);
  };

  const updatedAt = index.data === undefined ? undefined : index.data.updated_at === null ? c.never : c.updatedAt(formatRelative(index.data.updated_at));

  const body = () => {
    if (index.status === "error") {
      return (
        <Callout
          tone="danger"
          announce
          action={
            <Button size="sm" variant="ghost" onClick={() => index.reload()}>
              {LOAD_COPY.retry}
            </Button>
          }
        >
          <span className={s.calloutTitle}>{c.readFailed}</span>
          <span className={s.errorText}>{errorText(index.error)}</span>
        </Callout>
      );
    }
    if (index.status === "loading") throw new Error("插件索引还在读取，不能画列表");
    return <IndexBody index={index.data} {...props} />;
  };

  return (
    <Card>
      <CardHeader
        title={c.title}
        icon="globe"
        subtitle={updatedAt}
        actions={
          <Button size="sm" variant="ghost" icon="refresh" loading={refreshing} onClick={() => void refresh()}>
            {c.refresh}
          </Button>
        }
      />
      <Loadable view={gate.view} skeleton={<Skeleton shape="block" width="100%" height={ROW_SKELETON * 2} radius="sm" />}>
        {body}
      </Loadable>
    </Card>
  );
}
