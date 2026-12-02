// 概览页的整合包卡：从整合包导入的实例记下的来源、名称与版本，以及平台上有没有新版本。
// 这一版只检查从 Modrinth 装来的实例：结果与头图订阅同一份资源，打开实例页时只发一次；卡上的「检查更新」总是现查。
// CurseForge 与本地文件导入的实例只写明不检查，不发请求。

import { EXTRA_LOADER_NAME, LOADER_NAME, modpackLabel } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatRelative } from "../../domain/format";
import type { Platform } from "../../domain/types";
import { useRunner } from "../../shell/useRunner";
import { describeError, networkFailureOf } from "../../state/errors";
import { useLauncherActions, useNowSince } from "../../state/launcher";
import { checksModpackUpdate, readProjectPageUrl, useModpackUpdate, type ModpackUpdateCheckDto, type ModpackVersionBriefDto } from "../../state/queries/modpack-follow";
import type { ResourceResult } from "../../state/resource";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { KV, type KVRow } from "../../ui/KV";
import { LabelSlot } from "../../ui/LabelSlot";
import { Loadable } from "../../ui/Loadable";
import { Skeleton } from "../../ui/Skeleton";
import { HERO_COPY, SOURCE_LABEL } from "./copy";
import { MODPACK_CARD_COPY } from "./modpack/copy";
import styles from "./ModpackCard.module.css";
import { loadableView, useModuleView } from "./parts";

const CHECK_LABELS = [MODPACK_CARD_COPY.checkUpdates, MODPACK_CARD_COPY.checking] as const;

/** 这一版只检查 Modrinth，状态文案里的平台名都是它。 */
const CHECKED_PLATFORM = SOURCE_LABEL.modrinth;

type PackLoader = ModpackVersionBriefDto["loaders"][number];

function loaderName(loader: PackLoader): string {
  return loader === "liteloader" ? EXTRA_LOADER_NAME.liteloader : LOADER_NAME[loader];
}

/** 另一条版本线的叫法：第一个游戏版本加第一个加载器名；平台只标了其中一样时只写那一样。 */
function lineLabel(version: ModpackVersionBriefDto): string {
  const parts = [...version.game_versions.slice(0, 1), ...version.loaders.slice(0, 1).map(loaderName)];
  if (parts.length === 0) throw new Error(`版本 ${version.version_id} 既没有游戏版本也没有加载器标签，不会落在另一条版本线上`);
  return parts.join(" ");
}

type StatusTone = "accent" | "warn" | "danger";

const TONE_CLASS: Readonly<Record<StatusTone, string>> = { accent: styles.accent, warn: styles.warn, danger: styles.danger };

/** 「更新」一行的状态；只在加载门放行之后求值。 */
function statusLine(update: ResourceResult<ModpackUpdateCheckDto>, instanceId: string): { text: string; tone: StatusTone | null } {
  if (update.status === "loading") throw new Error("加载门已放行，整合包的更新检查却还在加载");
  if (update.status === "error") {
    return networkFailureOf(update.error) !== null
      ? { text: MODPACK_CARD_COPY.offline(CHECKED_PLATFORM), tone: "warn" }
      : { text: describeError(update.error), tone: "danger" };
  }
  const result = update.data;
  switch (result.kind) {
    case "not_checked":
      throw new Error(`实例 ${instanceId} 的检查结果是不检查，CheckedBody 应已撤掉「更新」这一行`);
    case "current_missing":
      return { text: MODPACK_CARD_COPY.currentMissing(CHECKED_PLATFORM), tone: "warn" };
    case "checked":
      return result.newer === null ? { text: MODPACK_CARD_COPY.upToDate, tone: null } : { text: MODPACK_CARD_COPY.newer(result.newer.version_number), tone: "accent" };
  }
}

export function ModpackCard({ inst }: { inst: InstanceSummary }) {
  const pack = inst.modpack;
  if (pack === null) throw new Error(`实例 ${inst.id} 没有整合包记录，不画整合包卡`);
  // 不该查时 key 为空，不发请求；头图订阅同一个 key，打开实例页只查一次
  const update = useModpackUpdate(inst);
  const checks = checksModpackUpdate(inst);
  const actions = useLauncherActions();
  const run = useRunner();
  const { platform, projectId } = pack;
  const rows: KVRow[] = [
    { label: MODPACK_CARD_COPY.kvSource, value: platform === null ? HERO_COPY.modpackLocal : SOURCE_LABEL[platform] },
    { label: MODPACK_CARD_COPY.kvPack, value: modpackLabel(pack) },
  ];

  const openPage = (on: Platform, id: string) =>
    void run(async () => actions.openExternal(await readProjectPageUrl(on, id)), MODPACK_CARD_COPY.openFailed);

  return (
    <Card>
      <CardHeader
        icon="layers"
        title={MODPACK_CARD_COPY.title}
        actions={
          <>
            {checks && <CheckButton update={update} />}
            {platform !== null && projectId !== null && (
              <Button variant="ghost" size="sm" icon="external" onClick={() => openPage(platform, projectId)}>
                {MODPACK_CARD_COPY.openOnPlatform(SOURCE_LABEL[platform])}
              </Button>
            )}
          </>
        }
      />
      {checks ? <CheckedBody rows={rows} update={update} instanceId={inst.id} /> : <KV rows={[...rows, ...uncheckedRow(platform)]} />}
    </Card>
  );
}

/** 不发检查的实例在「更新」一行写什么。 */
function uncheckedRow(platform: Platform | null): KVRow[] {
  if (platform === null) return [{ label: MODPACK_CARD_COPY.kvUpdate, value: MODPACK_CARD_COPY.notCheckedLocal }];
  if (platform === "curseforge") return [{ label: MODPACK_CARD_COPY.kvUpdate, value: MODPACK_CARD_COPY.notCheckedPlatform(SOURCE_LABEL.curseforge) }];
  // Modrinth 实例此刻不查（记录缺工程或版本 id，或实例损坏、正在安装）：没有可写的状态，不留这一行
  return [];
}

/** 取数中（首次与「检查更新」现查）置灰；两条文案叠在同一格里，换字时按钮不变宽。 */
function CheckButton({ update }: { update: ResourceResult<ModpackUpdateCheckDto> }) {
  const checking = update.status === "loading" || update.refreshing;
  const label = checking ? MODPACK_CARD_COPY.checking : MODPACK_CARD_COPY.checkUpdates;
  // 点下之后它就变成不可用：保持可聚焦，焦点不随原生禁用丢回 body
  return (
    <Button variant="ghost" size="sm" icon="refresh" aria-label={label} disabled={checking} focusableWhenDisabled onClick={update.reload}>
      <LabelSlot current={label} options={CHECK_LABELS} />
    </Button>
  );
}

/**
 * 发检查的实例：「更新」一行的值与下面的上次检查时刻都是晚到的，读到之前各用一行骨架占住；
 * 另一条版本线上的版本是有时才有的一行，由 Appear 接住。两处都按同一道加载门放行，同时出现。
 */
function CheckedBody({ rows, update, instanceId }: { rows: readonly KVRow[]; update: ResourceResult<ModpackUpdateCheckDto>; instanceId: string }) {
  const load = useModuleView(update);
  const view = loadableView(load.view);
  const shown = load.view === "ready" && update.status === "ready" ? update.data : null;
  // 后端按盘上的整合包记录判定不检查（实例列表里的那份已经过时）：与前端不发检查时一样，没有可写的状态，不留「更新」这一行
  if (shown !== null && shown.kind === "not_checked") return <KV rows={rows} />;
  const other = shown !== null && shown.kind === "checked" ? shown.other_line : null;
  // 出错时不写上次检查的时刻：状态行已写明这次没查成，旁边再写某时查过会与它打架
  const checkedAt = shown === null ? null : shown.checked_at_ms;
  return (
    <>
      <KV
        rows={[
          ...rows,
          {
            label: MODPACK_CARD_COPY.kvUpdate,
            value: (
              <Loadable view={view} skeleton={<Skeleton shape="text" width={96} />} contentClassName={styles.kvLoaded}>
                {() => {
                  const line = statusLine(update, instanceId);
                  return <span className={line.tone === null ? undefined : TONE_CLASS[line.tone]}>{line.text}</span>;
                }}
              </Loadable>
            ),
          },
        ]}
      />
      <div className={styles.notes}>
        <Appear>
          {other !== null && (
            <p key="other-line" className={styles.note}>
              {MODPACK_CARD_COPY.otherLine(lineLabel(other))}
            </p>
          )}
        </Appear>
        <Loadable view={view} skeleton={<Skeleton shape="text" width={120} />}>
          {() => (checkedAt === null ? null : <LastChecked at={checkedAt} />)}
        </Loadable>
      </div>
    </>
  );
}

/** 检查时刻多半就在刚才：写秒数的这一分钟按秒走（useNowSince），只重画这一小段。 */
function LastChecked({ at }: { at: number }) {
  const now = useNowSince(at, 30_000);
  return <p className={styles.note}>{MODPACK_CARD_COPY.lastChecked(formatRelative(at, now))}</p>;
}
