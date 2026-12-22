import { AnimatePresence } from "framer-motion";
import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { Icon } from "../../../art/Icon";
import { KindTile } from "../../../art/illustrations/FeatureTile";
import { hueOf } from "../../../art/illustrations/seed";
import { ACTION_ERROR, EXTRA_LOADER_NAME } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { externalLoader, recognizedLoader } from "../../../domain/rules";
import { useReflow } from "../../../lib/reflow";
import { useNav, useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import type { InstalledMod, InstanceContentDto, ModUpdatesDto } from "../../../state/queries/instance";
import { useModpackSyncStatus } from "../../../state/queries/modpack";
import type { ResourceResult } from "../../../state/resource";
import type { InstanceTab } from "../../../state/route";
import { Appear } from "../../../ui/Appear";
import { Badge } from "../../../ui/Badge";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { IconButton } from "../../../ui/IconButton";
import { Loadable } from "../../../ui/Loadable";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { Thumb } from "../../../ui/Thumb";
import { Tooltip } from "../../../ui/Tooltip";
import { AddLoaderModal, addLoaderReason } from "../AddLoaderModal";
import { ADD_LOADER_COPY } from "../add-loader-copy";
import { OVERVIEW_COPY } from "../copy";
import styles from "../instance.module.css";
import {
  isPendingModUpdate,
  markPackRows,
  modRows,
  modTotals,
  packsPlaceholderRows,
  PEEK_TILE,
  peekLayout,
  peekPerRow,
  peekPlaceholder,
  type ModRow,
} from "../model";
import type { InstanceOps } from "../ops";
import { loadableView, ModuleError, SlowHint, useModuleView } from "../parts";
import { UpdatePreviewModal } from "../UpdatePreviewModal";
import { RowSkeletons } from "./InstanceCards";

// ---------------------------------------------------------------- Mod 速览

export function ModsPeekCard({
  inst,
  queryId,
  mods,
  updates,
  ops,
  onTab,
}: {
  inst: InstanceSummary;
  queryId: string | null;
  mods: ResourceResult<InstalledMod[]>;
  updates: ResourceResult<ModUpdatesDto>;
  ops: InstanceOps;
  onTab(tab: InstanceTab): void;
}) {
  const { openCreateInstance } = useShell();
  const { go } = useNav();
  const actions = useLauncherActions();
  const run = useRunner();
  const vanilla = inst.loader === "vanilla";
  const updating = useLauncherSelector((s) => s.tasks.some((t) => isPendingModUpdate(t, inst.id)));
  const load = useModuleView(mods);
  // 与 Mod 页同一份整合包记录（与整合包卡同一个 key）：「全部更新」的预览据此说明其中几个来自整合包；读不出时不标
  const packStatus = useModpackSyncStatus(
    (inst.modpack !== null && inst.modpack.platform !== null) || inst.signedPack === true ? queryId : null,
  );
  const listed: ModRow[] = mods.status === "ready" ? modRows(mods.data, updates.status === "ready" ? updates.data.candidates : null) : [];
  const rows = packStatus.data === undefined ? listed : markPackRows(listed, packStatus.data.managed_mods);
  const { total, partial } = modTotals(inst, rows.length);
  const outdated = rows.filter((r) => r.update !== null);
  // 「全部更新」先打开更新预览，与 Mod 标签同一个弹窗；key 每次打开递增，勾选从默认全选重新开始
  const [preview, setPreview] = useState<{ key: number; open: boolean } | null>(null);
  const [addingLoader, setAddingLoader] = useState(false);
  const addLoaderLock = addLoaderReason(inst, ops.addLoaderLockReason);
  // 只装着 OptiFine 或 LiteLoader 的实例同样算原版（主加载器为原版），但装不了别的加载器，说明换一句
  const external = externalLoader(inst);

  const loading = load.view === "pending" || load.view === "skeleton";
  // 读到之前先占住副标题那一行（null），卡头不因数量晚到变高；实例列表已说没有 Mod 时读到后也没有这一行，不占
  const subtitle =
    vanilla || (loading && inst.modCount === 0) || (!loading && (load.view !== "ready" || rows.length === 0))
      ? undefined
      : loading
        ? null
        : partial
          ? OVERVIEW_COPY.modsPartial(total, rows.length)
          : OVERVIEW_COPY.modsCount(total);

  return (
    <Card>
      <CardHeader
        icon="mod"
        title={OVERVIEW_COPY.modsTitle}
        subtitle={subtitle}
        actions={
          !vanilla && (
            <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => onTab("mods")}>
              {OVERVIEW_COPY.manage}
            </Button>
          )
        }
      />
      {recognizedLoader(inst) === null ? (
        <Callout tone="info">{OVERVIEW_COPY.unrecognizedPeek}</Callout>
      ) : vanilla ? (
        <Callout
          tone="info"
          action={
            <>
              <Button size="sm" icon="layers" disabledReason={addLoaderLock} onClick={() => setAddingLoader(true)}>
                {ADD_LOADER_COPY.action}
              </Button>
              <Button variant="ghost" size="sm" icon="plus" onClick={() => openCreateInstance({ mcVersion: inst.mcVersion ?? undefined, loaders: "any" })}>
                {OVERVIEW_COPY.newInstance}
              </Button>
            </>
          }
        >
          {external === null ? OVERVIEW_COPY.vanillaPeek : OVERVIEW_COPY.externalPeek(EXTRA_LOADER_NAME[external])}
        </Callout>
      ) : (
        <>
          {/* 读到之前按实例列表里的 Mod 数画占位格（按卡片内宽排成同样的行数），读到后叠放交叉淡入 */}
          <Loadable view={loadableView(load.view)} skeleton={<PeekSkeleton modCount={inst.modCount} />}>
            {() => {
              if (mods.status === "loading") throw new Error("加载门已放行，Mod 列表却还在加载");
              if (mods.status === "error") return <ModuleError title={OVERVIEW_COPY.modsError} error={mods.error} onRetry={mods.reload} />;
              if (rows.length === 0)
                return (
                  <Callout
                    tone="info"
                    action={
                      <Button size="sm" icon="compass" onClick={() => go({ page: "discover", kind: "mod", forInstance: inst.id })}>
                        {OVERVIEW_COPY.findMods}
                      </Button>
                    }
                  >
                    {OVERVIEW_COPY.noModsPeek}
                  </Callout>
                );
              return (
                <>
                  <PeekTiles rows={rows} total={total} onOpen={() => onTab("mods")} />
                  {/* 联网的更新检查晚到秒级：提示条淡入并从略小处落到位，全部更新完消失时淡出 */}
                  <Appear>
                    {outdated.length > 0 && (
                      <Callout
                        key="outdated"
                        tone="info"
                        icon="sparkle"
                        action={
                          <Button
                            size="sm"
                            icon="download"
                            disabledReason={ops.modsReason}
                            loading={updating}
                            onClick={() => setPreview((p) => ({ key: p === null ? 0 : p.key + 1, open: true }))}
                          >
                            {OVERVIEW_COPY.updateAll}
                          </Button>
                        }
                      >
                        {OVERVIEW_COPY.outdatedHint(
                          outdated.slice(0, 3).map((r) => r.name),
                          outdated.length,
                        )}
                      </Callout>
                    )}
                  </Appear>
                </>
              );
            }}
          </Loadable>
          <SlowHint slow={load.slow} />
        </>
      )}
      {preview !== null && (
        <UpdatePreviewModal
          key={preview.key}
          open={preview.open}
          queryId={queryId}
          rows={outdated}
          lock={ops.modsReason}
          onClose={() => setPreview((p) => (p === null ? p : { ...p, open: false }))}
          onConfirm={(picked) => {
            setPreview((p) => (p === null ? p : { ...p, open: false }));
            void run(() => actions.updateAllMods(inst.id, picked), ACTION_ERROR.updateMods);
          }}
        />
      )}
      {/* 装上加载器之后去 Mod 页：入队即转过去，装好时那里就是 Mod 列表，直接去发现页挑 Mod */}
      <AnimatePresence>
        {addingLoader && <AddLoaderModal key="add-loader" inst={inst} lockReason={addLoaderLock} onQueued={() => onTab("mods")} onClose={() => setAddingLoader(false)} />}
      </AnimatePresence>
    </Card>
  );
}

/**
 * 速览容器每行放几格。挂载时在布局效应里先同步量一次：那里的更新在绘制之前提交，首帧就是终值，
 * 不会先按 1 格加「+N」画一帧、下一帧才铺成两行；之后随卡片宽度变化。
 */
function usePeekPerRow(): [RefObject<HTMLDivElement | null>, number] {
  const ref = useRef<HTMLDivElement>(null);
  const [perRow, setPerRow] = useState(1);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === null) throw new Error("Mod 速览容器尚未挂载");
    setPerRow(peekPerRow(el.clientWidth));
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) setPerRow(peekPerRow(entry.contentRect.width));
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return [ref, perRow];
}

/** 速览读到之前的占位格：格数见 peekPlaceholder，与真实图块同尺寸、同排布。 */
function PeekSkeleton({ modCount }: { modCount: number | null }) {
  const [ref, perRow] = usePeekPerRow();
  return (
    <div ref={ref} className={styles.peek}>
      {Array.from({ length: peekPlaceholder(modCount, perRow) }, (_, i) => (
        <Skeleton key={i} shape="square" size={PEEK_TILE} />
      ))}
    </div>
  );
}

function PeekTiles({ rows, total, onOpen }: { rows: readonly ModRow[]; total: number; onOpen(): void }) {
  const [ref, perRow] = usePeekPerRow();
  const { shown, more } = peekLayout(rows.length, total, perRow);
  return (
    <div ref={ref} className={styles.peek}>
      {rows.slice(0, shown).map((r) => (
        <Tooltip key={r.fileName} content={r.name} sub={`${r.version === null ? "" : r.version}${r.enabled ? "" : OVERVIEW_COPY.modDisabledSuffix}`}>
          <button type="button" className={styles.peekTile} aria-label={r.name} onClick={onOpen}>
            <Thumb url={r.iconUrl} kind="mod" hue={hueOf(r.seed)} size={44} inactive={!r.enabled} />
            {/* 更新检查晚到时提醒点弹出来，更新装完时缩小淡出；图块挂载时就有的不单独弹 */}
            <AnimatePresence initial={false}>{r.update !== null && <Badge key="update" tone="accent" ring className={styles.peekDot} />}</AnimatePresence>
          </button>
        </Tooltip>
      ))}
      {more > 0 && (
        <button type="button" className={styles.peekMore} onClick={onOpen}>
          +{more}
        </button>
      )}
    </div>
  );
}

// ---------------------------------------------------------------- 资源包与光影

type ContentPack = InstanceContentDto["resource_packs"][number];

/**
 * 与「资源」标签同一个次序：启用的在前，越靠上越优先，即加载顺序大的（后加载、优先生效）在前，与游戏的资源包界面一致；
 * 未启用的在后，照列表原序。
 */
function packsByPriority(packs: readonly ContentPack[]): ContentPack[] {
  const enabled = packs.filter((p): p is ContentPack & { load_order: number } => p.load_order !== null).sort((a, b) => b.load_order - a.load_order);
  return [...enabled, ...packs.filter((p) => p.load_order === null)];
}

export function PacksCard({ inst, content, onTab }: { inst: InstanceSummary; content: ResourceResult<InstanceContentDto>; onTab(tab: InstanceTab): void }) {
  const { go } = useNav();
  const vanilla = recognizedLoader(inst) === "vanilla";
  const discover = () => go({ page: "discover", kind: "resourcepack", forInstance: inst.id });
  const load = useModuleView(content);
  // 读到之前按实例列表里的资源包数占位（见 packsPlaceholderRows），读到之后行数一样、卡片不长高；
  // 列表是早先扫的，期间在游戏外增删过包时行数会差几行，那时底部说明从原位置滑过去
  const body = useReflow<HTMLDivElement>();

  return (
    <Card>
      <CardHeader
        icon="image"
        title={OVERVIEW_COPY.packsTitle}
        actions={
          <>
            <IconButton icon="compass" label={OVERVIEW_COPY.findPacks} size="sm" onClick={discover} />
            <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => onTab("resources")}>
              {OVERVIEW_COPY.manage}
            </Button>
          </>
        }
      />
      <div ref={body} className={styles.packsBody}>
        <Loadable view={loadableView(load.view)} skeleton={<RowSkeletons rows={packsPlaceholderRows(inst.resourcePackCount)} />}>
          {() => {
            if (content.status === "loading") throw new Error("加载门已放行，资源包查询却还在加载");
            if (content.status === "error") return <ModuleError title={OVERVIEW_COPY.packsError} error={content.error} onRetry={content.reload} />;
            const active = content.data.shader_packs.find((s) => s.active);
            return (
              <ul className={styles.rows}>
                <li className={styles.row}>
                  <KindTile kind="shader" />
                  <div className={styles.rowMain}>
                    <span className={styles.rowTitle} data-muted={active === undefined || undefined}>
                      <span className={styles.ellipsis}>{active === undefined ? OVERVIEW_COPY.noShader : active.file_name}</span>
                    </span>
                    <span className={styles.rowSub}>
                      {active !== undefined
                        ? OVERVIEW_COPY.shaderSub
                        : vanilla
                          ? OVERVIEW_COPY.shaderVanilla
                          : content.data.shader_packs.length > 0
                            ? OVERVIEW_COPY.shaderInstalled(content.data.shader_packs.length)
                            : OVERVIEW_COPY.shaderHint}
                    </span>
                  </div>
                  {active !== undefined && (
                    <Tag tone="accent" size="sm">
                      {OVERVIEW_COPY.shaderActive}
                    </Tag>
                  )}
                </li>
                {content.data.resource_packs.length === 0 ? (
                  <li className={styles.row}>
                    <KindTile kind="resource-pack" />
                    <div className={styles.rowMain}>
                      <span className={styles.rowTitle} data-muted="">
                        {OVERVIEW_COPY.noResourcePack}
                      </span>
                      <span className={styles.rowSub}>{OVERVIEW_COPY.vanillaTextures}</span>
                    </div>
                  </li>
                ) : (
                  packsByPriority(content.data.resource_packs).map((p) => (
                    <li key={p.file_name} className={styles.row}>
                      <KindTile kind="resource-pack" />
                      <div className={styles.rowMain}>
                        <span className={styles.rowTitle}>
                          <span className={styles.ellipsis}>{p.file_name}</span>
                        </span>
                        <span className={styles.rowSub}>{p.load_order === null ? OVERVIEW_COPY.packInactive : OVERVIEW_COPY.packEnabled}</span>
                      </div>
                    </li>
                  ))
                )}
              </ul>
            );
          }}
        </Loadable>
        <SlowHint slow={load.slow} />
        {inst.mcVersion !== null && (
          <p className={styles.footNote}>
            <Icon name="info" size={14} />
            {OVERVIEW_COPY.packsFoot(inst.loader, inst.mcVersion)}
          </p>
        )}
      </div>
    </Card>
  );
}
