// 升级游戏版本：选目标 -> 预检（逐个 Mod 的结论）-> 选择每个 Mod 的去留与是否在副本上升级 -> 入队。头图菜单经
// AnimatePresence 只在打开时挂载它。
//
// 目标三项（游戏版本、加载器、加载器版本）定下来即预检，每换一次目标都重新预检、不用上次的结果；换目标期间上一份结果
// 原地摆着（加载态亮出后压暗），不先塌成加载态再撑开。加载器版本默认取推荐版，只有玩家明确选过才记住，且只对选它时的
// 加载器与游戏版本有效。所选游戏版本不支持当前加载器时加载器回到未选，要玩家重选，不悄悄换成原版。
//
// 逐个 Mod 的去留存在这一层，按文件名记；换了目标后选过的那一项不可选时回到默认（见 upgrade-model 的 effectiveChoice）。
// Mod 列表与每一行都包着 memo：输入副本名称时整个弹窗逐字重渲染，几百行的列表不跟着重画。
//
// 实例不隔离时（默认档位下的原版正式版）Mod 与存档和别的实例共用，不能就这样升级：与安装加载器一样列出共用的存档让玩家
// 勾选（见 CarryWorlds），升级任务先带着它们转成隔离再升级，两种升级方式都是；在副本上升级时转的是副本，原实例不动。
// 共用文件夹里的原件不动，就地升级时也不另做备份。

import { memo, useCallback, useMemo, useState } from "react";
import { Spinner } from "../../art/Spinner";
import { ACTION_ERROR, LOADER_NAME } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { gameVersionsFromManifest, recommendedLoaderVersion } from "../../domain/game-versions";
import { instanceNameError } from "../../domain/rules";
import type { LoaderKind } from "../../domain/types";
import { heldView, useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useLoaderVersions, useManifest, type LoaderVersionDto } from "../../state/queries/catalog";
import { useUpgradePreview, type ModMigrationItemDto, type UpgradePreviewDto } from "../../state/queries/clone-upgrade";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Checkbox } from "../../ui/Checkbox";
import { Field } from "../../ui/Field";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { SectionTitle } from "../../ui/SectionTitle";
import { SegmentedControl } from "../../ui/SegmentedControl";
import { Select, type SelectOption } from "../../ui/Select";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { TextInput } from "../../ui/TextInput";
import { WarnNote } from "../../ui/WarnNote";
import { ADD_LOADER_COPY } from "./add-loader-copy";
import { CarryWorldsPicker, useCarryWorlds } from "./CarryWorlds";
import { defaultCloneName } from "./CloneInstanceModal";
import { currentVersionLabel, UPGRADE_COPY } from "./upgrade-copy";
import {
  blockerReason,
  blockersFor,
  choiceOptions,
  effectiveChoice,
  effectiveLoader,
  effectiveLoaderVersion,
  groupMods,
  isDowngrade,
  listedVersions,
  planFromChoices,
  targetReason,
  upgradeSubmitReason,
  upgradeTarget,
  type LoaderVersionPick,
  type ModChoice,
  type ModGroup,
} from "./upgrade-model";
import styles from "./upgrade.module.css";

export interface UpgradeInstanceModalProps {
  inst: InstanceSummary;
  /** 实例此刻不能升级的原因（与菜单项同一条）；能升级为 undefined。 */
  lockReason: string | undefined;
  /** 从崩溃页来更新加载器：目标一开始就是当前游戏版本加推荐的加载器版本，并改为就地升级。三样都还能改。 */
  updateLoader?: boolean;
  /** 就地升级已入队，随后弹窗关上。改成在副本上升级时不调用：此实例没有变。 */
  onQueued?: () => void;
  onClose: () => void;
}

/** 加载器下拉的次序：原版在前，其后同清单里的加载器次序。 */
const LOADER_KINDS: readonly LoaderKind[] = ["vanilla", "fabric", "quilt", "forge", "neoforge"];

export function loaderVersionLabel(version: LoaderVersionDto, recommended: string | null): string {
  if (version.version === recommended) return UPGRADE_COPY.recommendedOption(version.version);
  return version.stable ? version.version : UPGRADE_COPY.betaOption(version.version);
}

/**
 * 「在副本上升级」与安装加载器的「在副本上安装」：点底栏的确认才生效，所以是复选框、不是开关。
 * 说明跟在标签下面，与标签同属一个复选框。
 */
export function CopyFirstCheckbox({ checked, onChange, label, hint }: { checked: boolean; onChange: (next: boolean) => void; label: string; hint: string }) {
  return (
    <Checkbox
      className={styles.copyFirst}
      checked={checked}
      onChange={onChange}
      label={
        <span className={styles.copyFirstText}>
          <span>{label}</span>
          <span className={styles.copyFirstHint}>{hint}</span>
        </span>
      }
    />
  );
}

export function UpgradeInstanceModal({ inst, lockReason, updateLoader = false, onQueued, onClose }: UpgradeInstanceModalProps) {
  const run = useRunner();
  const actions = useLauncherActions();
  // 副本名称的校验要全部实例名；只订阅名字，别的实例的进度与状态变化不让弹窗重渲染
  const ids = useLauncherSelector((s) => s.instances.map((i) => i.id), shallowArrayEqual);

  const manifest = useManifest();
  const versions = useMemo(() => (manifest.data === undefined ? [] : gameVersionsFromManifest(manifest.data)), [manifest.data]);
  // 拉不到又没有缓存时清单是空的，后端给出原因；没有版本却也没有原因属于契约被破坏
  let manifestProblem: string | null = null;
  if (manifest.status === "ready" && versions.length === 0) {
    if (manifest.data.fetch_error === null) throw new Error("版本清单是空的，后端也没有给出原因");
    manifestProblem = manifest.data.fetch_error;
  }

  const [mcVersion, setMcVersion] = useState<string | null>(updateLoader ? inst.mcVersion : null);
  const [loaderPick, setLoaderPick] = useState<LoaderKind | null>(inst.loader);
  const [versionPick, setVersionPick] = useState<LoaderVersionPick | null>(null);
  // 当前就是快照时一开始就列出快照：目标多半也在快照里
  const [showSnapshots, setShowSnapshots] = useState(inst.releaseType === "snapshot");
  const [cloneFirst, setCloneFirst] = useState(!updateLoader);
  const [cloneName, setCloneName] = useState(() => defaultCloneName(inst.name, ids));
  const [choices, setChoices] = useState<ReadonlyMap<string, ModChoice>>(() => new Map());
  const [submitting, setSubmitting] = useState(false);

  const selected = mcVersion === null ? undefined : versions.find((v) => v.id === mcVersion);
  const loader = effectiveLoader(selected, loaderPick);
  const loaderVersions = useLoaderVersions(loader === null || loader === "vanilla" ? null : loader, mcVersion);
  const available = loaderVersions.status === "ready" ? loaderVersions.data : undefined;
  const loaderVersion = effectiveLoaderVersion(loader, mcVersion, versionPick, available);
  const target = upgradeTarget(mcVersion, loader, loaderVersion);
  const targetProblem = targetReason(mcVersion, loader, loaderVersion, loaderVersions);

  const preview = useUpgradePreview(inst.id, target);
  // 加载器版本还在读时也算在检查：上一份结果接着摆着，不因目标短暂拼不出来就收起
  const checking = target === null ? mcVersion !== null && loader !== null && loader !== "vanilla" && loaderVersions.status === "loading" : preview.status === "loading";
  const checkGate = useLoadingGate(checking);
  const [held, setHeld] = useState<UpgradePreviewDto | null>(null);
  const check = heldView(checkGate.view, preview, held);
  if (checkGate.view === "content" && held !== check.shown) setHeld(check.shown);

  const carry = useCarryWorlds(inst);
  const bodyReflow = useReflow<HTMLDivElement>();

  const trimmedName = cloneName.trim();
  const nameError = cloneFirst ? instanceNameError(trimmedName, ids) : null;
  // 能确认的只有已经摆出来的、这一个目标的结果：加载门还亮着加载态时（含骨架至少停留的那段）不算回来
  const ready = checkGate.view === "content" && target !== null ? check.shown : null;
  const submitReason = upgradeSubmitReason({
    lockReason,
    targetReason: targetProblem,
    preview: checkGate.view === "content" ? preview : { status: "loading" },
    cloneFirst,
    nameError,
    carryWorlds: carry.status,
  });

  const choose = useCallback((fileName: string, choice: ModChoice) => {
    setChoices((prev) => new Map(prev).set(fileName, choice));
  }, []);

  const submit = async () => {
    if (ready === null) throw new Error("没有预检结果时不能升级");
    const plan = planFromChoices(ready, choices, cloneFirst ? trimmedName : null, carry.picked);
    setSubmitting(true);
    const outcome = await run(() => actions.upgradeInstance(plan), ACTION_ERROR.upgradeInstance);
    setSubmitting(false);
    if (!outcome.ok) return;
    if (plan.cloneAs === null) onQueued?.();
    onClose();
  };

  const listed = listedVersions(versions, showSnapshots, [inst.mcVersion, mcVersion]).map((v) => v.id);
  // 更新加载器时目标一开始就是当前版本，清单还没读到、读不出来或没收录它时也要列得出来
  if (mcVersion !== null && !listed.includes(mcVersion)) listed.unshift(mcVersion);
  const versionOptions: SelectOption<string>[] = listed.map((id) => ({ value: id, label: id === inst.mcVersion ? UPGRADE_COPY.currentOption(id) : id }));
  const loaderOptions: SelectOption<LoaderKind>[] = LOADER_KINDS.map((kind) => {
    const supported = kind === "vanilla" || selected === undefined || selected.loaders.includes(kind);
    return supported
      ? { value: kind, label: LOADER_NAME[kind], icon: `loader-${kind}` as const }
      : { value: kind, label: LOADER_NAME[kind], icon: `loader-${kind}` as const, disabled: true, hint: UPGRADE_COPY.loaderUnsupported };
  });
  const recommended = available === undefined ? null : recommendedLoaderVersion(available);
  const loaderVersionOptions: SelectOption<string>[] = available === undefined ? [] : available.map((v) => ({ value: v.version, label: loaderVersionLabel(v, recommended) }));
  const downgrade = mcVersion !== null && isDowngrade(versions, inst.mcVersion, mcVersion);
  const blockers = check.shown === null ? [] : blockersFor(check.shown, cloneFirst, carry.carrying);

  // 副本名称逐字输入时这一层每次都重渲染：面板只在会改变布局的状态变了时才量尺寸、形变（Mod 列表几百行时一次强制布局不便宜）
  const shownKey = check.shown === null ? "none" : `${check.shown.target.mc_version}:${check.shown.target.loader}:${check.shown.target.loader_version}:${check.shown.mods.length}`;
  const layoutKey = [manifest.status, manifestProblem !== null, loader, loaderVersions.status === "error", downgrade, cloneFirst, nameError === null, check.view, check.failed, blockers.length, shownKey, carry.layoutKey].join("|");

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {UPGRADE_COPY.cancel}
      </Button>
      <Button variant="primary" icon="arrow-up" disabledReason={submitReason} loading={submitting} onClick={() => void submit()}>
        {UPGRADE_COPY.confirm}
      </Button>
    </>
  );

  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={UPGRADE_COPY.title}
      icon="arrow-up"
      subtitle={UPGRADE_COPY.subtitle(inst.name, currentVersionLabel(inst.mcVersion, inst.loader, inst.loaderVersion))}
      size="lg"
      footer={footer}
      layoutKey={layoutKey}
    >
      <div ref={bodyReflow} className={styles.body}>
        <section className={styles.block}>
          <SectionTitle level={3}>{UPGRADE_COPY.targetLabel}</SectionTitle>
          <div className={styles.targets}>
            <Field label={UPGRADE_COPY.gameVersion}>
              <Select<string>
                block
                value={mcVersion}
                options={versionOptions}
                disabled={manifest.status === "loading" || versions.length === 0}
                placeholder={manifest.status === "loading" ? UPGRADE_COPY.reading : undefined}
                onChange={setMcVersion}
              />
            </Field>
            <Field label={UPGRADE_COPY.loader}>
              <Select<LoaderKind> block value={loader} options={loaderOptions} onChange={setLoaderPick} />
            </Field>
            {loader !== "vanilla" && (
              <Field label={UPGRADE_COPY.loaderVersion}>
                <Select<string>
                  block
                  value={loaderVersion}
                  options={loaderVersionOptions}
                  disabled={loader === null || mcVersion === null || available === undefined || available.length === 0}
                  placeholder={loader !== null && mcVersion !== null && loaderVersions.status === "loading" ? UPGRADE_COPY.reading : undefined}
                  onChange={(version) => {
                    if (loader === null || mcVersion === null) throw new Error("没选游戏版本与加载器时不能选加载器版本");
                    setVersionPick({ loader, mcVersion, version });
                  }}
                />
              </Field>
            )}
          </div>
          <Checkbox className={styles.snapshots} checked={showSnapshots} onChange={setShowSnapshots} label={UPGRADE_COPY.showSnapshots} />
          <Appear>
            {manifest.status === "error" && manifest.data === undefined && (
              <Callout
                key="manifest-error"
                tone="danger"
                announce
                action={
                  <Button variant="ghost" size="sm" onClick={manifest.reload}>
                    {UPGRADE_COPY.retry}
                  </Button>
                }
              >
                {UPGRADE_COPY.manifestError(errorText(manifest.error))}
              </Callout>
            )}
            {manifestProblem !== null && (
              <Callout key="manifest-empty" tone="danger" announce fullText>
                {UPGRADE_COPY.manifestError(manifestProblem)}
              </Callout>
            )}
            {loaderVersions.status === "error" && (
              <Callout
                key="loader-versions-error"
                tone="danger"
                announce
                action={
                  <Button variant="ghost" size="sm" onClick={loaderVersions.reload}>
                    {UPGRADE_COPY.retry}
                  </Button>
                }
              >
                {UPGRADE_COPY.loaderVersionsError(errorText(loaderVersions.error))}
              </Callout>
            )}
            {downgrade && <WarnNote key="downgrade">{UPGRADE_COPY.downgrade}</WarnNote>}
          </Appear>
        </section>

        <section className={styles.block}>
          <SectionTitle level={3}>{UPGRADE_COPY.modeLabel}</SectionTitle>
          <CopyFirstCheckbox checked={cloneFirst} onChange={setCloneFirst} label={UPGRADE_COPY.onCopy} hint={UPGRADE_COPY.onCopyHint} />
          <Appear>
            {cloneFirst ? (
              <Field key="copy-name" label={UPGRADE_COPY.copyName} error={nameError === null ? undefined : nameError}>
                <TextInput value={cloneName} onChange={setCloneName} />
              </Field>
            ) : (
              // 转隔离时不备份：共用文件夹里的原件就是升级前的那一份
              !carry.carrying && (
                <p key="backup" className={styles.hint}>
                  {check.shown === null ? UPGRADE_COPY.backupPending : UPGRADE_COPY.backup(check.shown.worlds.length, check.shown.saves_bytes)}
                </p>
              )
            )}
          </Appear>
          <p className={styles.hint}>{UPGRADE_COPY.extras}</p>
          <Appear>{inst.modpack !== null && <WarnNote key="modpack">{UPGRADE_COPY.modpack}</WarnNote>}</Appear>
        </section>

        {carry.carrying && (
          <section className={styles.block}>
            <SectionTitle level={3}>{UPGRADE_COPY.worldsLabel}</SectionTitle>
            <CarryWorldsPicker carry={carry} hint={cloneFirst ? ADD_LOADER_COPY.worldsHintCopy : UPGRADE_COPY.worldsHint} />
          </section>
        )}

        <Appear>
          {(target !== null || checking) && (
            <section key="check" className={styles.block}>
              <SectionTitle level={3}>{UPGRADE_COPY.modsLabel}</SectionTitle>
              <Loadable view={check.view} skeleton={<PreviewSkeleton />}>
                {() => {
                  if (check.failed && preview.status === "error") {
                    return (
                      <Callout
                        tone="danger"
                        announce
                        action={
                          <Button variant="ghost" size="sm" onClick={preview.reload}>
                            {UPGRADE_COPY.retry}
                          </Button>
                        }
                      >
                        {UPGRADE_COPY.previewError(errorText(preview.error))}
                      </Callout>
                    );
                  }
                  if (check.shown === null) throw new Error("预检区画内容时既没有结果也没有失败");
                  return (
                    <div className={styles.preview} data-stale={check.stale || undefined} aria-busy={check.busy || undefined}>
                      <Appear>
                        {blockers.length > 0 && (
                          <Callout key="blocked" tone="danger" announce>
                            {UPGRADE_COPY.blockedTitle}
                          </Callout>
                        )}
                        {blockers.length > 0 && (
                          <ul key="blockers" className={styles.blockers} aria-label={UPGRADE_COPY.blockedTitle}>
                            {blockers.map((item) => (
                              <li key={`${item.source}:${item.blocker.kind}`}>
                                <WarnNote>{blockerReason(item)}</WarnNote>
                              </li>
                            ))}
                          </ul>
                        )}
                        {/* 拦着的时候多半没查 Mod；不隔离而要转隔离时没查的是共用的，转过去之后实例自己的文件夹里没有 Mod */}
                        {check.shown.mods.length === 0 && blockers.length === 0 && (
                          <p key="no-mods" className={styles.hint}>
                            {UPGRADE_COPY.noMods}
                          </p>
                        )}
                      </Appear>
                      {check.shown.mods.length > 0 && <ModGroups mods={check.shown.mods} targetVersion={check.shown.target.mc_version} choices={choices} onChoose={choose} />}
                    </div>
                  );
                }}
              </Loadable>
              {/* 骨架里的「正在检查」对读屏隐藏：播报区随这一块预先挂好、先空着，加载态亮出（含摆着上一份结果时）才写字 */}
              <div role="status" className="sk-sr-only">
                {checkGate.view === "skeleton" ? UPGRADE_COPY.checking : ""}
              </div>
            </section>
          )}
        </Appear>
      </div>
    </Modal>
  );
}

/** 预检进行中：「正在检查」一行与三行 Mod 的占位，行高与真实的行一致。 */
function PreviewSkeleton() {
  return (
    <div className={styles.preview}>
      <div className={styles.checking}>
        <Spinner size={20} decorative />
        <span>{UPGRADE_COPY.checking}</span>
      </div>
      <List>
        {[0, 1, 2].map((i) => (
          <ListRow key={i} title={<Skeleton shape="text" width="40%" />} meta={<Skeleton shape="text" width="24%" />} />
        ))}
      </List>
    </div>
  );
}

interface ModGroupsProps {
  mods: readonly ModMigrationItemDto[];
  /** 预检的目标游戏版本。 */
  targetVersion: string;
  choices: ReadonlyMap<string, ModChoice>;
  onChoose(fileName: string, choice: ModChoice): void;
}

const ModGroups = memo(function ModGroups({ mods, targetVersion, choices, onChoose }: ModGroupsProps) {
  const groups = useMemo(() => groupMods(mods), [mods]);
  return (
    <div className={styles.groups}>
      {groups.map((group) => (
        <section key={group.kind} className={styles.group} aria-label={UPGRADE_COPY.group[group.kind]}>
          <h4 className={styles.groupTitle}>{UPGRADE_COPY.groupTitle(UPGRADE_COPY.group[group.kind], group.items.length)}</h4>
          <GroupHint group={group} />
          <List aria-label={UPGRADE_COPY.group[group.kind]}>
            {group.items.map((item) => (
              <ModRow key={item.file_name} item={item} targetVersion={targetVersion} choice={effectiveChoice(item, choices)} onChoose={onChoose} />
            ))}
          </List>
        </section>
      ))}
    </div>
  );
});

function GroupHint({ group }: { group: ModGroup }) {
  switch (group.kind) {
    case "migrate":
      return group.items.some((item) => item.migration.kind === "migrate" && item.migration.unverified) ? <p className={styles.hint}>{UPGRADE_COPY.unverifiedHint}</p> : null;
    case "keep":
    case "unadapted":
    case "unidentified":
      return <p className={styles.hint}>{UPGRADE_COPY.groupHint[group.kind]}</p>;
    case "lookup_failed":
      // 每一行各写各的原因
      return null;
  }
}

/**
 * 行的第二行：将更新的写从哪个版本到哪个版本，查询失败的写原因，换了游戏版本而未适配的 OptiFine 写要另装适用于目标版本的那一版，
 * 其余写已安装的版本号；没有版本号时写文件名，标题本身就是文件名（没有工程标题）时不重复写。
 */
function rowMeta(item: ModMigrationItemDto, targetVersion: string): string | undefined {
  const installed = item.source === null ? null : item.source.version_number;
  switch (item.migration.kind) {
    case "migrate":
      return UPGRADE_COPY.versionChange(installed, item.migration.to.version_number);
    case "lookup_failed":
      return item.migration.reason;
    case "keep":
    case "unadapted":
    case "unidentified":
      if (item.migration.kind === "unadapted" && item.optifine) return UPGRADE_COPY.optifineMeta(targetVersion);
      if (installed !== null) return installed;
      return item.title === null ? undefined : item.file_name;
  }
}

interface ModRowProps {
  item: ModMigrationItemDto;
  targetVersion: string;
  choice: ModChoice;
  onChoose(fileName: string, choice: ModChoice): void;
}

const ModRow = memo(function ModRow({ item, targetVersion, choice, onChoose }: ModRowProps) {
  const name = item.title === null ? item.file_name : item.title;
  const options = choiceOptions(item);
  const unverified = item.migration.kind === "migrate" && item.migration.unverified;
  return (
    <ListRow
      title={
        <span className={styles.rowTitle}>
          <span className={styles.ellipsis}>{name}</span>
          {!item.enabled && <Tag size="sm">{UPGRADE_COPY.disabledTag}</Tag>}
          {unverified && (
            <Tag size="sm" tone="warn">
              {UPGRADE_COPY.unverified}
            </Tag>
          )}
        </span>
      }
      meta={rowMeta(item, targetVersion)}
      inactive={!item.enabled || choice === "disable"}
      trailing={
        // 只剩「保留」一种（已停用、又没有可更新的版本）时不画控件：没有可选的
        options.length > 1 ? (
          <SegmentedControl<ModChoice>
            size="sm"
            ariaLabel={UPGRADE_COPY.choiceLabel(name)}
            value={choice}
            onChange={(next) => onChoose(item.file_name, next)}
            options={options.map((value) => ({ value, label: UPGRADE_COPY.choice[value] }))}
          />
        ) : undefined
      }
    />
  );
});
