// 为原版实例安装加载器：选 Fabric、Quilt、Forge 或 NeoForge 与它的版本（默认推荐版），装在这个实例上，游戏版本不变。
// 底下就是升级游戏版本（同一份预检与同一个升级任务，失败时照升级记录退回），这里只把目标限定成「当前游戏版本 + 一个加载器」。
// Mod 页与概览的 Mod 卡经 AnimatePresence 只在打开时挂载它。
//
// 实例不隔离时（默认档位下的原版正式版）存档与别的实例共用，装上加载器之后实例改用自己的文件夹，共用的存档就看不到了：
// 列出共用的存档让玩家勾选要带走的（默认全选），随升级任务复制过去，游戏设置文件一并带上；原件不动，所以不另做备份。
// 已经隔离的实例照就地升级先备份存档。

import { useState } from "react";
import { ACTION_ERROR, addLoaderBlockerReason, LOADER_NAME } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { gameVersionsFromManifest, recommendedLoaderVersion } from "../../domain/game-versions";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions } from "../../state/launcher";
import { useLoaderVersions, useManifest, type LoaderChoice } from "../../state/queries/catalog";
import { useUpgradePreview } from "../../state/queries/clone-upgrade";
import { useInstanceContent } from "../../state/queries/instance";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Field } from "../../ui/Field";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Select, type SelectOption } from "../../ui/Select";
import { Skeleton } from "../../ui/Skeleton";
import { WarnNote } from "../../ui/WarnNote";
import { WorldPicker, type WorldPickerItem } from "../shared/world-picker/WorldPicker";
import { ADD_LOADER_COPY as COPY } from "./add-loader-copy";
import { worldName } from "./model";
import { UPGRADE_COPY } from "./upgrade-copy";
import { effectiveLoaderVersion, upgradeTarget, type LoaderVersionPick } from "./upgrade-model";
import { loaderVersionLabel } from "./UpgradeInstanceModal";
import styles from "./upgrade.module.css";

/** 下拉里的次序，同升级弹窗。 */
const LOADERS: readonly LoaderChoice[] = ["fabric", "quilt", "forge", "neoforge"];

/** 入口按钮此刻为什么不能点：与升级同一条锁；读不出游戏版本时不知道该装哪一版加载器。 */
export function addLoaderReason(inst: Pick<InstanceSummary, "mcVersion">, upgradeReason: string | undefined): string | undefined {
  if (upgradeReason !== undefined) return upgradeReason;
  return inst.mcVersion === null ? COPY.versionUnknown : undefined;
}

export interface AddLoaderModalProps {
  inst: InstanceSummary;
  /** 实例此刻不能装加载器的原因（与入口按钮同一条，见 addLoaderReason）；能装为 undefined。 */
  lockReason: string | undefined;
  /** 已入队，随后弹窗关上。 */
  onQueued?: () => void;
  onClose: () => void;
}

export function AddLoaderModal({ inst, lockReason, onQueued, onClose }: AddLoaderModalProps) {
  const mcVersion = inst.mcVersion;
  if (mcVersion === null) throw new Error("读不出游戏版本的实例不能打开安装加载器");
  const run = useRunner();
  const actions = useLauncherActions();
  const manifest = useManifest();
  // 清单没读到或没收录这个版本时都列出来，装不了的由加载器版本列表为空说明
  const listed = manifest.data === undefined ? undefined : gameVersionsFromManifest(manifest.data).find((v) => v.id === mcVersion);

  const [loader, setLoader] = useState<LoaderChoice | null>(null);
  const [versionPick, setVersionPick] = useState<LoaderVersionPick | null>(null);
  const loaderVersions = useLoaderVersions(loader, mcVersion);
  const available = loaderVersions.status === "ready" ? loaderVersions.data : undefined;
  const loaderVersion = effectiveLoaderVersion(loader, mcVersion, versionPick, available);
  const target = upgradeTarget(mcVersion, loader, loaderVersion);
  const preview = useUpgradePreview(inst.id, target);
  const checkGate = useLoadingGate(loader !== null && (loaderVersions.status === "loading" || (target !== null && preview.status === "loading")));
  const checked = checkGate.view === "content" && target !== null ? preview : null;

  const carrying = inst.isolated === false;
  const content = useInstanceContent(carrying ? inst.id : null);
  const worldsGate = useLoadingGate(carrying && content.status === "loading");
  // 记没勾的：读到时默认全选
  const [excluded, setExcluded] = useState<ReadonlySet<string>>(new Set());
  const [submitting, setSubmitting] = useState(false);
  const reflow = useReflow<HTMLDivElement>();

  const worlds = worldsGate.view === "content" && content.status === "ready" ? content.data.worlds : null;
  const picked = worlds === null ? [] : worlds.filter((w) => !excluded.has(w.dir_name));
  const items: WorldPickerItem[] = worlds === null ? [] : worlds.map((w) => ({ key: w.dir_name, name: worldName(w), sizeBytes: w.size_bytes, lastPlayed: w.last_played }));
  // 带着存档转隔离时，不隔离就不再是拦着的问题
  const blockers = checked !== null && checked.status === "ready" ? checked.data.blockers.filter((b) => !(carrying && b.kind === "not_isolated")) : [];

  const submitReason = ((): string | undefined => {
    if (lockReason !== undefined) return lockReason;
    if (loader === null) return COPY.needLoader;
    if (loaderVersion === null) {
      if (loaderVersions.status === "loading") return COPY.loadingVersions;
      if (loaderVersions.status === "error") return COPY.versionsFailed;
      return UPGRADE_COPY.noLoaderVersions(LOADER_NAME[loader], mcVersion);
    }
    if (checked === null || checked.status === "loading") return COPY.checkingReason;
    if (checked.status === "error") return COPY.checkFailedReason;
    if (blockers.length > 0) return addLoaderBlockerReason(blockers[0]);
    if (carrying && content.status === "error") return COPY.worldsFailedReason;
    if (carrying && worlds === null) return COPY.worldsLoadingReason;
    return undefined;
  })();

  const submit = async () => {
    if (target === null) throw new Error("加载器与版本没选好时不能安装");
    const carryWorlds = carrying ? picked.map((w) => w.dir_name) : null;
    setSubmitting(true);
    const outcome = await run(() => actions.upgradeInstance({ id: inst.id, target, migrations: [], disable: [], cloneAs: null, carryWorlds }), ACTION_ERROR.addLoader);
    setSubmitting(false);
    if (!outcome.ok) return;
    onQueued?.();
    onClose();
  };

  const loaderOptions: SelectOption<LoaderChoice>[] = LOADERS.map((kind) => {
    const option = { value: kind, label: LOADER_NAME[kind], icon: `loader-${kind}` as const };
    return listed === undefined || listed.loaders.includes(kind) ? option : { ...option, disabled: true, hint: COPY.loaderUnsupported };
  });
  const recommended = available === undefined ? null : recommendedLoaderVersion(available);
  const versionOptions: SelectOption<string>[] = available === undefined ? [] : available.map((v) => ({ value: v.version, label: loaderVersionLabel(v, recommended) }));
  const backup = checked !== null && checked.status === "ready" ? COPY.backup(checked.data.worlds.length, checked.data.saves_bytes) : COPY.backupPending;

  const layoutKey = [loader, loaderVersions.status === "error", checked === null ? "none" : checked.status, blockers.length, worldsGate.view, content.status, items.length].join("|");

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {COPY.cancel}
      </Button>
      <Button variant="primary" icon="layers" disabledReason={submitReason} loading={submitting} onClick={() => void submit()}>
        {COPY.confirm}
      </Button>
    </>
  );

  return (
    <Modal open onClose={onClose} closeOnScrim={false} title={COPY.title} icon="layers" subtitle={COPY.subtitle(inst.name, mcVersion)} size="md" footer={footer} layoutKey={layoutKey}>
      <div ref={reflow} className={styles.body}>
        <div className={styles.block}>
          <div className={styles.targets}>
            <Field label={COPY.loader}>
              <Select<LoaderChoice> block value={loader} options={loaderOptions} onChange={setLoader} />
            </Field>
            <Field label={COPY.loaderVersion}>
              <Select<string>
                block
                value={loaderVersion}
                options={versionOptions}
                disabled={available === undefined || available.length === 0}
                placeholder={loader !== null && loaderVersions.status === "loading" ? UPGRADE_COPY.reading : undefined}
                onChange={(version) => {
                  if (loader === null) throw new Error("没选加载器时不能选加载器版本");
                  setVersionPick({ loader, mcVersion, version });
                }}
              />
            </Field>
          </div>
          <Appear>
            {loader !== null && available !== undefined && available.length === 0 && (
              <p key="no-versions" className={styles.hint}>
                {UPGRADE_COPY.noLoaderVersions(LOADER_NAME[loader], mcVersion)}
              </p>
            )}
            {loaderVersions.status === "error" && (
              <Callout
                key="versions-error"
                tone="danger"
                announce
                action={
                  <Button variant="ghost" size="sm" onClick={loaderVersions.reload}>
                    {COPY.retry}
                  </Button>
                }
              >
                {UPGRADE_COPY.loaderVersionsError(errorText(loaderVersions.error))}
              </Callout>
            )}
            {checked !== null && checked.status === "error" && (
              <Callout
                key="check-error"
                tone="danger"
                announce
                action={
                  <Button variant="ghost" size="sm" onClick={checked.reload}>
                    {COPY.retry}
                  </Button>
                }
              >
                {COPY.checkError(errorText(checked.error))}
              </Callout>
            )}
            {blockers.length > 0 && (
              <Callout key="blocked" tone="danger" announce>
                {COPY.blockedTitle}
              </Callout>
            )}
            {blockers.length > 0 && (
              <ul key="blockers" className={styles.blockers} aria-label={COPY.blockedTitle}>
                {blockers.map((blocker) => (
                  <li key={blocker.kind}>
                    <WarnNote>{addLoaderBlockerReason(blocker)}</WarnNote>
                  </li>
                ))}
              </ul>
            )}
          </Appear>
        </div>

        {carrying ? (
          <div className={styles.block}>
            <p className={styles.hint}>{COPY.worldsHint}</p>
            <Loadable view={worldsGate.view} skeleton={<Skeleton shape="text" lines={3} />} busyLabel={UPGRADE_COPY.reading}>
              {() => {
                if (content.status === "error") {
                  return (
                    <Callout
                      tone="danger"
                      announce
                      action={
                        <Button variant="ghost" size="sm" onClick={content.reload}>
                          {COPY.retry}
                        </Button>
                      }
                    >
                      {COPY.worldsError(errorText(content.error))}
                    </Callout>
                  );
                }
                if (worlds === null) throw new Error("加载门已放行，存档列表却还没有结果");
                if (worlds.length === 0) return <p className={styles.hint}>{COPY.noWorlds}</p>;
                return <WorldPicker items={items} picked={new Set(picked.map((w) => w.dir_name))} onChange={(next) => setExcluded(new Set(worlds.filter((w) => !next.has(w.dir_name)).map((w) => w.dir_name)))} />;
              }}
            </Loadable>
            <p className={styles.hint}>{COPY.carriedSettings}</p>
            <p className={styles.hint}>{COPY.notCarried}</p>
          </div>
        ) : (
          <p className={styles.hint}>{backup}</p>
        )}
        <Appear>{inst.modpack !== null && <WarnNote key="modpack">{COPY.modpack}</WarnNote>}</Appear>
        {/* 检查对读屏播报：播报区预先挂好、先空着，加载态亮出才写字 */}
        <div role="status" className="sk-sr-only">
          {checkGate.view === "skeleton" ? COPY.checking : ""}
        </div>
      </div>
    </Modal>
  );
}
