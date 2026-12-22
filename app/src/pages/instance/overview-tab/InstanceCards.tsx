import { modpackLabel } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { formatDate, formatMemory, formatRelativeLabel } from "../../../domain/format";
import { recognizedLoader } from "../../../domain/rules";
import { useLoadingGate } from "../../../lib/loading-gate";
import { errorText } from "../../../state/errors";
import { useLauncherSelector, useNowSince } from "../../../state/launcher";
import { useInstanceSettings, type InstalledMod, type InstanceContentDto } from "../../../state/queries/instance";
import type { ResourceResult } from "../../../state/resource";
import type { InstanceTab } from "../../../state/route";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { KV } from "../../../ui/KV";
import { Loadable } from "../../../ui/Loadable";
import { LoaderTag } from "../../../ui/LoaderTag";
import { Skeleton } from "../../../ui/Skeleton";
import { StatGrid, StatTile } from "../../../ui/StatTile";
import { HERO_COPY, OVERVIEW_COPY } from "../copy";
import { useJavaInfo, useMemoryInfo } from "../hooks";
import styles from "../instance.module.css";
import { chosenRuntime, modTotals, playtimeNote } from "../model";
import { loadableView, useModuleView } from "../parts";
import { SIGNED_PACK_COPY } from "../signed-pack-copy";

// ---------------------------------------------------------------- 四格数据

function PlaytimeTile({ minutes, lastPlayedAt, createdAt, now }: { minutes: number; lastPlayedAt: number | null; createdAt: number | null; now: number }) {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  const note = playtimeNote({ playtimeMin: minutes, lastPlayedAt, createdAt }, now);
  return (
    <StatTile
      icon="clock"
      label={OVERVIEW_COPY.statPlaytime}
      value={String(hours > 0 ? hours : rest)}
      unit={hours > 0 ? OVERVIEW_COPY.hoursUnit(rest) : OVERVIEW_COPY.minutesUnit}
      delta={note === null ? undefined : { direction: "flat", text: note }}
    />
  );
}

export function StatsCard({
  inst,
  content,
  mods,
  outdated,
}: {
  inst: InstanceSummary;
  content: ResourceResult<InstanceContentDto>;
  mods: ResourceResult<InstalledMod[]>;
  outdated: number | null;
}) {
  const now = useNowSince(inst.lastPlayedAt, 30_000);
  // 列表扫完就与 Mod 速览用同一个总数，不让两处一个写 12 个、一个写「尚未安装任何 Mod」
  const modTotal = mods.status === "ready" ? modTotals(inst, mods.data.length).total : inst.modCount;
  const modded = inst.loader !== "vanilla";
  const worlds = useModuleView(content);
  const worldsBytes = content.status === "ready" ? content.data.worlds.reduce((sum, w) => sum + w.size_bytes, 0) : 0;
  // 四格里只写得下「无法读取」，原因放在格子下面；一张卡片只留一条提示
  const notices = [
    ...(inst.playError === null ? [] : [OVERVIEW_COPY.playError(inst.playError)]),
    ...(inst.dirError === null ? [] : [OVERVIEW_COPY.dirError(inst.dirError)]),
  ];

  const modDelta = !modded
    ? { direction: "flat" as const, text: recognizedLoader(inst) === null ? OVERVIEW_COPY.modsUnrecognized : OVERVIEW_COPY.modsVanilla }
    : outdated === null
      ? undefined
      : outdated > 0
        ? { direction: "up" as const, tone: "positive" as const, text: OVERVIEW_COPY.modsOutdated(outdated) }
        : { direction: "flat" as const, text: OVERVIEW_COPY.modsLatest };

  return (
    <Card>
      <StatGrid columns={4}>
        {inst.playtimeMin === null ? (
          <StatTile icon="clock" label={OVERVIEW_COPY.statPlaytime} kind="text" value={OVERVIEW_COPY.playUnknown} />
        ) : (
          <PlaytimeTile minutes={inst.playtimeMin} lastPlayedAt={inst.lastPlayedAt} createdAt={inst.createdAt} now={now} />
        )}
        {inst.playError !== null ? (
          <StatTile icon="calendar" label={OVERVIEW_COPY.statLastPlayed} kind="text" value={OVERVIEW_COPY.playUnknown} />
        ) : (
          <StatTile
            icon="calendar"
            label={OVERVIEW_COPY.statLastPlayed}
            kind="text"
            value={inst.lastPlayedAt === null ? OVERVIEW_COPY.never : formatRelativeLabel(inst.lastPlayedAt, now)}
            delta={{ direction: "flat", text: inst.lastPlayedAt === null ? OVERVIEW_COPY.rememberOnLaunch : formatDate(inst.lastPlayedAt) }}
          />
        )}
        {modTotal === null ? (
          <StatTile icon="box" label={OVERVIEW_COPY.statMods} kind="text" value={OVERVIEW_COPY.modsUnknown} />
        ) : (
          <StatTile icon="box" label={OVERVIEW_COPY.statMods} value={String(modTotal)} unit={OVERVIEW_COPY.modsUnit} delta={modDelta} />
        )}
        {/* 存档格：读到之前骨架照常占着格子，读到后骨架淡出、数字淡入，叠在同一格里交接 */}
        <Loadable
          view={loadableView(worlds.view)}
          skeleton={
            <div className={styles.statSkeleton}>
              <Skeleton shape="text" lines={3} />
            </div>
          }
        >
          {() => {
            if (content.status === "loading") throw new Error("加载门已放行，存档查询却还在加载");
            if (content.status === "error") return <StatTile icon="globe" label={OVERVIEW_COPY.statWorlds} kind="text" value={OVERVIEW_COPY.worldsError} />;
            return (
              <StatTile
                icon="globe"
                label={OVERVIEW_COPY.statWorlds}
                value={String(content.data.worlds.length)}
                unit={OVERVIEW_COPY.worldsUnit}
                delta={{ direction: "flat", text: content.data.worlds.length > 0 ? OVERVIEW_COPY.worldsSize(worldsBytes) : OVERVIEW_COPY.worldsNone }}
              />
            );
          }}
        </Loadable>
      </StatGrid>
      {notices.length > 0 && (
        <Callout tone="warn" className={styles.statsNotice}>
          {notices.map((notice) => (
            <div key={notice}>{notice}</div>
          ))}
        </Callout>
      )}
    </Card>
  );
}

// ---------------------------------------------------------------- 实例信息

export function InfoCard({ inst, queryId, onTab }: { inst: InstanceSummary; queryId: string | null; onTab(tab: InstanceTab): void }) {
  const settings = useInstanceSettings(queryId);
  const java = useJavaInfo(inst, settings);
  const memory = useMemoryInfo(inst, settings, queryId);
  const autoDownload = useLauncherSelector((s) => (s.settings === null ? null : s.settings.autoDownloadJava));
  const description = settings.status === "ready" ? settings.data.description : inst.description;
  // 这两格要等实例设置、本机 Java 与内存建议：300 ms 内读到不出骨架（只占位），骨架按常见文案的宽度给，
  // 读到后骨架淡出、值淡入叠在同一格里交接，右对齐的值不从骨架的左缘跳到自己的左缘
  const javaGate = useLoadingGate(java.status === "loading");
  const memoryGate = useLoadingGate(memory.status === "loading");

  const javaValue = () => {
    if (java.status === "loading") throw new Error("加载门已放行，Java 信息却还在加载");
    if (java.status === "error") return <span className={styles.dangerText}>{errorText(java.error)}</span>;
    // useJavaInfo 等全局设置读到才放行，这里读到 null 是装配错了
    if (autoDownload === null) throw new Error("Java 信息已读到，全局设置却还没读到");
    const info = java.value;
    if (info === null) return HERO_COPY.versionUnknown;
    const runtime = chosenRuntime(info.choice);
    // 实例跟随全局、全局固定了默认 Java：用的是那个固定的 Java，找不到时启动会失败，不会去下载
    const globalPin = info.choice.auto && info.choice.pick.kind === "global";
    const text = globalPin
      ? runtime === null
        ? OVERVIEW_COPY.javaGlobalMissing
        : OVERVIEW_COPY.javaGlobalPinned(runtime.version.major)
      : info.choice.auto
        ? runtime === null
          ? autoDownload
            ? OVERVIEW_COPY.javaAutoDownload
            : OVERVIEW_COPY.javaAutoNoDownload
          : OVERVIEW_COPY.javaAutoFound(runtime.version.major)
        : runtime === null
          ? OVERVIEW_COPY.javaPinnedMissing
          : OVERVIEW_COPY.javaPinned(runtime.version.major);
    return (
      <span>
        {text}
        <span className={styles.soft}>{OVERVIEW_COPY.javaRequired(info.required)}</span>
      </span>
    );
  };

  // 整合包记录读不出来时如实写原因，不当成「自行组装」
  const modpackValue =
    inst.modpack !== null ? (
      modpackLabel(inst.modpack)
    ) : inst.signedPack === true ? (
      SIGNED_PACK_COPY.infoLabel
    ) : inst.modpackError !== null ? (
      <span className={styles.dangerText}>{inst.modpackError}</span>
    ) : (
      OVERVIEW_COPY.modpackNone
    );

  const memoryValue = () => {
    if (memory.status === "loading") throw new Error("加载门已放行，内存信息却还在加载");
    if (memory.status === "error") return <span className={styles.dangerText}>{errorText(memory.error)}</span>;
    return (
      <span className={styles.num}>
        {formatMemory(memory.value.effectiveMb)}
        {memory.value.followsGlobal && <span className={styles.soft}>{OVERVIEW_COPY.memoryFollow}</span>}
      </span>
    );
  };

  return (
    <Card>
      <CardHeader
        icon="info"
        title={OVERVIEW_COPY.infoTitle}
        actions={
          <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => onTab("settings")}>
            {OVERVIEW_COPY.settings}
          </Button>
        }
      />
      {description !== null && description.trim() !== "" && <p className={styles.description}>{description}</p>}
      <KV
        rows={[
          { label: OVERVIEW_COPY.kvVersion, value: <span className={styles.num}>{inst.mcVersion === null ? HERO_COPY.versionUnknown : inst.mcVersion}</span> },
          { label: OVERVIEW_COPY.kvLoader, value: <LoaderTag loader={recognizedLoader(inst)} version={inst.loaderVersion} size="sm" /> },
          { label: OVERVIEW_COPY.kvModpack, value: modpackValue },
          {
            label: OVERVIEW_COPY.kvJava,
            value: (
              <Loadable view={javaGate.view} skeleton={<Skeleton shape="text" width={130} />} contentClassName={styles.kvLoaded}>
                {javaValue}
              </Loadable>
            ),
          },
          {
            label: OVERVIEW_COPY.kvMemory,
            value: (
              <Loadable view={memoryGate.view} skeleton={<Skeleton shape="text" width={100} />} contentClassName={styles.kvLoaded}>
                {memoryValue}
              </Loadable>
            ),
          },
          { label: OVERVIEW_COPY.kvCreated, value: inst.createdAt === null ? OVERVIEW_COPY.createdUnknown : formatDate(inst.createdAt) },
        ]}
      />
    </Card>
  );
}

/** 行的占位：与真实的行同高（52）、同间距，没有文字。 */
export function RowSkeletons({ rows }: { rows: number }) {
  return (
    <div className={styles.rows}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className={styles.row}>
          <Skeleton shape="square" size={44} />
          <div className={styles.rowMain}>
            <Skeleton shape="text" lines={2} />
          </div>
        </div>
      ))}
    </div>
  );
}
