// 设置 → 存储与目录分区的依赖版本卡：列出实例库不显示的依赖版本目录（占用、使用者、能否清理），一键把没有实例使用的移至回收站。

import { useEffect, useState, type ReactNode } from "react";
import { EXTRA_LOADER_NAME } from "../../../copy/flows";
import { LOADER_PRIORITY } from "../../../domain/adapt";
import { formatBytes } from "../../../domain/format";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { errorText } from "../../../state/errors";
import { deleteHiddenVersion, useHiddenVersions, type HiddenVersionDto } from "../../../state/hidden-versions";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { EmptyState } from "../../../ui/EmptyState";
import { List, ListRow } from "../../../ui/ListRow";
import { Loadable } from "../../../ui/Loadable";
import { LoaderTag } from "../../../ui/LoaderTag";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { HIDDEN_VERSIONS_COPY as c, LOAD_COPY } from "../copy";
import { useLoadedSettings } from "../SettingsGate";
import s from "../settings.module.css";
import styles from "./HiddenVersions.module.css";

/** md 列表行的高度，占位按它画。 */
const ROW_SKELETON = 56;

const totalBytes = (versions: readonly HiddenVersionDto[]) => versions.reduce((sum, version) => sum + version.size_bytes, 0);

/** 清理名单：可清理、此刻又没被导入、启动、补全或移动占着的（占着的后端也会以 instance_busy 拒绝）。 */
function cleanTargets(versions: readonly HiddenVersionDto[]): HiddenVersionDto[] {
  return versions.filter((version) => version.removable && version.activity === null);
}

/** 状态文字，按顺序取第一条成立的。 */
function statusText(version: HiddenVersionDto): string {
  if (version.activity !== null) return c.busy;
  if (version.used_by.length > 0) return c.usedBy(version.used_by);
  if (version.removable) return c.unused;
  return c.inheritedOnly;
}

/** 主加载器的标签：没有加载器画「原版」，只有 OptiFine、LiteLoader 时只写名称，版本 JSON 用不了的不画。 */
function LoaderMark({ version }: { version: HiddenVersionDto }): ReactNode {
  if (version.broken) return null;
  for (const kind of LOADER_PRIORITY) {
    const found = version.loaders.find((loader) => loader.kind === kind);
    if (found !== undefined) return <LoaderTag loader={kind} version={found.version} size="sm" />;
  }
  if (version.loaders.length === 0) return <LoaderTag loader="vanilla" size="sm" />;
  return null;
}

function VersionMeta({ version }: { version: HiddenVersionDto }) {
  const extras = LOADER_PRIORITY.some((kind) => version.loaders.some((loader) => loader.kind === kind))
    ? []
    : version.loaders.flatMap((loader) => (loader.kind === "optifine" || loader.kind === "liteloader" ? [EXTRA_LOADER_NAME[loader.kind]] : []));
  const mc = version.mc_version !== null && version.mc_version !== version.id ? [version.mc_version] : [];
  const parts = [...extras, ...mc, formatBytes(version.size_bytes), statusText(version)];
  return (
    <span className={styles.meta}>
      <LoaderMark version={version} />
      <span className={styles.metaText}>{parts.join(" · ")}</span>
    </span>
  );
}

function HiddenVersionRow({ version }: { version: HiddenVersionDto }) {
  return (
    <ListRow
      title={
        <span className={s.titleWithTag}>
          {version.id}
          {version.broken && (
            <Tag size="sm" tone="warn">
              {c.broken}
            </Tag>
          )}
        </span>
      }
      meta={<VersionMeta version={version} />}
    />
  );
}

function HiddenVersionList({ versions, targets }: { versions: readonly HiddenVersionDto[]; targets: readonly HiddenVersionDto[] }) {
  const [count, bytes] = [versions.length, totalBytes(versions)];
  return (
    <div className={styles.body}>
      <div className={styles.summary}>
        <p className={s.mutedText}>{targets.length > 0 ? c.summaryWithUnused(count, bytes, targets.length, totalBytes(targets)) : c.summary(count, bytes)}</p>
        <p className={s.mutedText}>{c.sizeNote}</p>
      </div>
      <List aria-label={c.title}>
        {versions.map((version) => (
          <HiddenVersionRow key={version.id} version={version} />
        ))}
      </List>
    </div>
  );
}

function HiddenVersionsSkeleton() {
  return (
    <div className={styles.skeleton}>
      <Skeleton shape="text" lines={2} width="60%" />
      <div className={styles.skeletonRows}>
        <Skeleton shape="block" width="100%" height={ROW_SKELETON} radius="sm" />
        <Skeleton shape="block" width="100%" height={ROW_SKELETON} radius="sm" />
      </div>
    </div>
  );
}

function CleanConfirmBody({ targets }: { targets: readonly HiddenVersionDto[] }) {
  return (
    <div className={styles.confirmBody}>
      <p>{c.confirmLead(targets.length, totalBytes(targets))}</p>
      <ul className={styles.confirmList}>
        {targets.map((version) => (
          <li key={version.id}>{version.id}</li>
        ))}
      </ul>
      <p>{c.confirmTail}</p>
    </div>
  );
}

export function HiddenVersionsCard(): ReactNode {
  const settings = useLoadedSettings();
  const versions = useHiddenVersions(settings.gameDir);
  const { refresh, reload } = versions;
  // 删除、导入、改名实例会改变哪些依赖版本有人用，这时后台重读。导入结束时实例 id 不变，它落下的版本目录与放开的基底占用
  // 要等安装状态退出才看得到，所以安装中的实例也单独订阅。只订阅这两项：整份订阅时实例的占用与状态每变一次卡片都要重渲染
  const instanceIds = useLauncherSelector((state) => state.instances.map((instance) => instance.id), shallowArrayEqual);
  const installingIds = useLauncherSelector(
    (state) => state.instances.filter((instance) => instance.status === "installing").map((instance) => instance.id),
    shallowArrayEqual,
  );
  useEffect(() => {
    refresh();
  }, [instanceIds, installingIds, refresh]);
  const gate = useLoadingGate(versions.status === "loading");
  const run = useRunner();
  const actions = useLauncherActions();
  const { confirm } = useShell();
  const [cleaning, setCleaning] = useState(false);
  const targets = versions.status === "ready" ? cleanTargets(versions.data) : [];

  // 按名单顺序逐个清理，遇到第一个失败就停：失败多半是目录被占用或状态变了，后面的留给重读后的列表再判断
  const clean = async () => {
    const ok = await confirm({ title: c.confirmTitle, tone: "danger", confirmLabel: c.confirmLabel(targets.length), body: <CleanConfirmBody targets={targets} /> });
    if (!ok) return;
    setCleaning(true);
    let cleaned = 0;
    let moved = 0;
    for (const version of targets) {
      const result = await run(() => deleteHiddenVersion(version.id), c.cleanFailed(version.id));
      if (!result.ok) break;
      cleaned += 1;
      // 目录在列表读出之后已经没了的，后端只去掉记录里的名字，没有东西移至回收站
      if (result.value.existed) moved += version.size_bytes;
    }
    reload();
    setCleaning(false);
    if (cleaned > 0) actions.toast("success", c.cleaned(cleaned), c.cleanedBody(moved));
  };

  const body = () => {
    if (versions.status === "error") {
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
          <span className={s.errorText}>{errorText(versions.error)}</span>
        </Callout>
      );
    }
    if (versions.status === "loading") throw new Error("依赖版本还在读取，不能画列表");
    if (versions.data.length === 0) return <EmptyState compact icon="box" title={c.emptyTitle} body={c.emptyBody} />;
    return <HiddenVersionList versions={versions.data} targets={targets} />;
  };

  return (
    <Card>
      <CardHeader
        title={c.title}
        subtitle={c.subtitle}
        icon="box"
        actions={
          <Button size="sm" icon="trash" loading={cleaning} disabledReason={targets.length === 0 ? c.nothingToClean : undefined} onClick={() => void clean()}>
            {c.clean}
          </Button>
        }
      />
      <div className={s.cardBody}>
        <Loadable view={gate.view} skeleton={<HiddenVersionsSkeleton />}>
          {body}
        </Loadable>
      </div>
    </Card>
  );
}
