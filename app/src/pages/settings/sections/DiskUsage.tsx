// 存储与目录：分别统计游戏文件与启动器文件，缓存和未使用的依赖独立清理。

import { useEffect, useState, type ReactNode } from "react";
import { formatBytes } from "../../../domain/format";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useReflow } from "../../../lib/reflow";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { cleanLauncherCache, cleanUnusedFiles, useDiskUsage, type DiskUsageDto, type SkippedCacheDto, type UnresolvedVersionDto } from "../../../state/disk-usage";
import { errorText } from "../../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { unusedCleanupBusy } from "../../../state/selectors";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { KV, type KVRow } from "../../../ui/KV";
import { LabelSlot } from "../../../ui/LabelSlot";
import { Loadable } from "../../../ui/Loadable";
import { Skeleton } from "../../../ui/Skeleton";
import { DISK_USAGE_COPY as c, LOAD_COPY } from "../copy";
import { useLoadedSettings } from "../SettingsGate";
import s from "../settings.module.css";
import styles from "./DiskUsage.module.css";

/** 推不出用到哪些文件的版本逐行列出的上限，再多的只计数。 */
const UNRESOLVED_SHOWN = 5;

/** 实例一组默认列出的行数。后端已按占用从大到小排好，其余收起，展开后再列。 */
const INSTANCES_SHOWN = 5;

type InstanceUsage = DiskUsageDto["instances"][number];

const sum = (values: readonly number[]) => values.reduce((total, value) => total + value, 0);

function Group({ title, total, rows, children }: { title: string; total?: number; rows: readonly KVRow[]; children?: ReactNode }) {
  return (
    <section className={styles.group} aria-label={title}>
      <div className={styles.groupHead}>
        <span className={s.subheading}>{title}</span>
        {total !== undefined && <span className={styles.groupTotal}>{c.total(total)}</span>}
      </div>
      <KV rows={rows} />
      {children}
    </section>
  );
}

function instanceRow(instance: InstanceUsage): KVRow {
  return {
    label: (
      <span className={styles.name} title={instance.id}>
        {instance.id}
      </span>
    ),
    value: formatBytes(instance.bytes),
  };
}

function InstancesGroup({ instances }: { instances: readonly InstanceUsage[] }) {
  const [expanded, setExpanded] = useState(false);
  const rest = instances.slice(INSTANCES_SHOWN);
  const showAll = c.instancesShowAll(instances.length);
  const label = expanded ? c.instancesShowLess : showAll;
  return (
    <Group title={c.instancesTitle} rows={instances.slice(0, INSTANCES_SHOWN).map(instanceRow)}>
      <Appear>{expanded && rest.length > 0 && <KV key="rest" rows={rest.map(instanceRow)} />}</Appear>
      {rest.length > 0 && (
        <span className={styles.foldToggle}>
          <Button variant="ghost" size="sm" aria-expanded={expanded} aria-label={label} iconRight="chevron-down" iconRightFlipped={expanded} onClick={() => setExpanded((v) => !v)}>
            <LabelSlot current={label} options={[showAll, c.instancesShowLess]} />
          </Button>
        </span>
      )}
    </Group>
  );
}

function UnresolvedCallout({ versions }: { versions: readonly UnresolvedVersionDto[] }) {
  const shown = versions.slice(0, UNRESOLVED_SHOWN);
  const more = versions.length - shown.length;
  return (
    <Callout tone="warn" fullText>
      <span className={s.calloutTitle}>{c.unresolvedTitle}</span>
      {shown.map((version) => (
        <span key={version.id} className={styles.line}>
          {c.unresolvedLine(version)}
        </span>
      ))}
      {more > 0 && <span className={styles.line}>{c.unresolvedMore(more)}</span>}
      <span className={styles.line}>{c.unresolvedTail}</span>
    </Callout>
  );
}

function SkippedCacheCallout({ skipped }: { skipped: readonly SkippedCacheDto[] }) {
  return (
    <Callout tone="warn" fullText>
      <span className={s.calloutTitle}>{c.cacheSkipped(skipped.length)}</span>
      {skipped.map((dir) => (
        <span key={dir.path} className={styles.line}>
          {c.cacheSkippedLine[dir.reason](dir.path)}
        </span>
      ))}
    </Callout>
  );
}

interface UsageBodyProps {
  usage: DiskUsageDto;
  cleanButton: ReactNode;
  cacheButton: ReactNode;
  skippedCache: readonly SkippedCacheDto[];
}

function UsageBody({ usage, cleanButton, cacheButton, skippedCache }: UsageBodyProps) {
  const instancesBytes = sum(usage.instances.map((instance) => instance.bytes));
  const gameDirRows: KVRow[] = [
    { label: c.instances(usage.instances.length), value: formatBytes(instancesBytes) },
    { label: c.baseVersions, value: formatBytes(usage.base_versions_bytes) },
    { label: c.libraries, value: formatBytes(usage.libraries_bytes) },
    { label: c.assets, value: formatBytes(usage.assets_bytes) },
    { label: c.worldBackups, value: formatBytes(usage.world_backups_bytes) },
    { label: c.other, value: formatBytes(usage.other_bytes) },
  ];
  const launcherRows: KVRow[] = [
    { label: c.java, value: formatBytes(usage.java_bytes) },
    { label: c.cache, value: formatBytes(usage.cache_bytes) },
  ];
  const gameDirBytes = instancesBytes + usage.base_versions_bytes + usage.libraries_bytes + usage.assets_bytes + usage.world_backups_bytes + usage.other_bytes;
  const unusedNote = usage.unused === null ? null : usage.unused.files > 0 ? c.unusedSome(usage.unused.files, usage.unused.bytes) : c.unusedNone;
  // 实例一组展开、收起时，下面的组滑过去
  const reflow = useReflow<HTMLDivElement>();
  return (
    <div ref={reflow} className={styles.body}>
      <div className={styles.group}>
        <Group title={c.gameDirTitle} total={gameDirBytes} rows={gameDirRows} />
        <p className={s.mutedText}>{c.otherNote}</p>
      </div>
      {usage.instances.length > 0 && <InstancesGroup instances={usage.instances} />}
      <Group title={c.launcherTitle} total={usage.java_bytes + usage.cache_bytes} rows={launcherRows}>
        <div className={s.subsectionHead}>
          <span className={s.subsectionText}>
            <span className={s.mutedText}>{c.cacheDesc}</span>
          </span>
          {cacheButton}
        </div>
        {skippedCache.length > 0 && <SkippedCacheCallout skipped={skippedCache} />}
      </Group>
      <div className={styles.group}>
        <div className={s.subsectionHead}>
          <span className={s.subsectionText}>
            <span className={s.subheading}>{c.unusedTitle}</span>
            <span className={s.mutedText}>{c.unusedDesc}</span>
            {unusedNote !== null && <span className={s.mutedText}>{unusedNote}</span>}
          </span>
          {cleanButton}
        </div>
        {usage.unresolved.length > 0 && <UnresolvedCallout versions={usage.unresolved} />}
      </div>
    </div>
  );
}

function DiskUsageSkeleton() {
  return (
    <div className={styles.skeleton}>
      <div className={styles.skeletonGroup}>
        <Skeleton shape="text" width="30%" />
        <Skeleton shape="text" lines={6} />
      </div>
      <div className={styles.skeletonGroup}>
        <Skeleton shape="text" width="30%" />
        <Skeleton shape="text" lines={2} />
      </div>
    </div>
  );
}

export function DiskUsageCard(): ReactNode {
  const settings = useLoadedSettings();
  const usage = useDiskUsage(settings.gameDir);
  const { refresh, reload } = usage;
  // 每次来到这一页都在后台重算一次：安装、删除实例都会改变占用。重算期间照旧显示上一次的结果
  useEffect(() => {
    refresh();
  }, [refresh]);
  const gate = useLoadingGate(usage.status === "loading");
  const busy = useLauncherSelector(unusedCleanupBusy);
  const run = useRunner();
  const actions = useLauncherActions();
  const { confirm } = useShell();
  const [cleaning, setCleaning] = useState<"cache" | "unused" | null>(null);
  /** 上一次清理缓存跳过的文件夹。路径常常很长，通知里放不下，留在卡片里列出。 */
  const [skippedCache, setSkippedCache] = useState<readonly SkippedCacheDto[]>([]);

  const cleanCache = async (bytes: number) => {
    const ok = await confirm({ title: c.cacheTitle, body: c.cacheBody(bytes), confirmLabel: c.cacheConfirm, tone: "danger" });
    if (!ok) return;
    setCleaning("cache");
    const result = await run(cleanLauncherCache, c.cacheFailed);
    reload();
    setCleaning(null);
    if (!result.ok) return;
    const { bytes: freed, skipped } = result.value;
    setSkippedCache(skipped);
    if (skipped.length > 0) actions.toast("warning", c.cacheSkipped(skipped.length), c.cleanedBody(freed));
    else actions.toast("success", c.cacheDone, c.cleanedBody(freed));
  };

  const clean = async (files: number, bytes: number) => {
    const ok = await confirm({ title: c.confirmTitle, tone: "danger", confirmLabel: c.confirmLabel(files), body: c.confirmBody(files, bytes) });
    if (!ok) return;
    setCleaning("unused");
    const result = await run(cleanUnusedFiles, c.cleanFailed);
    reload();
    setCleaning(null);
    if (!result.ok) return;
    const outcome = result.value;
    if (outcome.unresolved.length > 0) actions.toast("warning", c.notCleaned, c.notCleanedBody);
    else if (outcome.failed_files > 0) actions.toast("warning", c.cleaned(outcome.deleted_files), c.cleanedWithFailures(outcome.deleted_bytes, outcome.failed_files));
    else actions.toast("success", c.cleaned(outcome.deleted_files), c.cleanedBody(outcome.deleted_bytes));
  };

  const cleanButton = (data: DiskUsageDto) => {
    const unused = data.unused;
    const reason = unused === null ? c.unresolvedReason : unused.files === 0 ? c.nothingToClean : busy ? c.busyReason : undefined;
    return (
      <Button size="sm" icon="trash" loading={cleaning === "unused"} disabled={cleaning === "cache"} disabledReason={reason} onClick={() => unused !== null && void clean(unused.files, unused.bytes)}>
        {c.clean}
      </Button>
    );
  };

  const body = () => {
    if (usage.status === "error") {
      return (
        <Callout
          tone="danger"
          announce
          action={
            <Button size="sm" variant="ghost" onClick={() => reload()}>
              {LOAD_COPY.retry}
            </Button>
          }
        >
          <span className={s.calloutTitle}>{c.readFailed}</span>
          <span className={s.errorText}>{errorText(usage.error)}</span>
        </Callout>
      );
    }
    if (usage.status === "loading") throw new Error("磁盘占用仍在统计，不能画结果");
    const bytes = usage.data.cache_bytes;
    const cacheButton = (
      <Button
        size="sm"
        loading={cleaning === "cache"}
        disabled={cleaning === "unused"}
        disabledReason={bytes === 0 ? c.cacheEmpty : busy ? c.busyReason : undefined}
        onClick={() => void cleanCache(bytes)}
      >
        {c.cleanCache}
      </Button>
    );
    return <UsageBody usage={usage.data} cleanButton={cleanButton(usage.data)} cacheButton={cacheButton} skippedCache={skippedCache} />;
  };

  return (
    <Card>
      <CardHeader
        title={c.title}
        subtitle={c.subtitle}
        icon="drive"
        actions={
          <Button size="sm" icon="refresh" loading={usage.status === "loading" || usage.refreshing} onClick={() => reload()}>
            {c.recalc}
          </Button>
        }
      />
      <div className={s.cardBody}>
        <Loadable view={gate.view} skeleton={<DiskUsageSkeleton />}>
          {body}
        </Loadable>
      </div>
    </Card>
  );
}
