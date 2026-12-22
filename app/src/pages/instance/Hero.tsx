// 实例头图：代码绘制的实例封面为底，左侧等距方块与名称，右侧图钉、更多菜单与启动胶囊（本页唯一的主按钮）。
// 名称就地改名：点改名或按 F2，回车保存、Esc 只取消改名；校验与新建、设置页共用一套规则。
// 更多菜单的「导出整合包」「移动到其他游戏目录」「复制实例」「将游戏设置应用到其他实例」「恢复应用前的游戏设置」「升级游戏版本」
// 「回滚升级」各打开一个弹窗，弹窗只在打开期间挂载。

import { AnimatePresence, motion, useIsPresent, useReducedMotionConfig } from "framer-motion";
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode, type Ref } from "react";
import { Icon } from "../../art/Icon";
import { InstanceBlock } from "../../art/iso/InstanceBlock";
import { EXTRA_LOADER_NAME, lockReason, MODPACK_REIMPORT_COPY, modpackLabel, TOAST_COPY } from "../../copy/flows";
import { PACK_CHECK_COPY } from "../../copy/pack-follow";
import { SHORTCUT_COPY } from "../../copy/shortcut";
import type { InstanceSummary } from "../../domain/adapt";
import { percent } from "../../domain/format";
import { needsReimport, recognizedLoader, repairExit } from "../../domain/rules";
import { fade, popMark } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { isImeComposing } from "../../lib/util";
import { useCoverBackdrop, useInstanceCover } from "../../launch/cover";
import { LaunchCapsule } from "../../launch/LaunchCapsule";
import type { LaunchView } from "../../launch/launchView";
import { useMounted } from "../../lib/useMounted";
import { useNav, useShell } from "../../shell/shell";
import { useLauncherSelector } from "../../state/launcher";
import { useKnownModpackUpdate, useModpackSyncStatus, useModpackUpdate } from "../../state/queries/modpack-follow";
import { reimportRoute } from "../../state/route";
import { canPinMore, installTask } from "../../state/selectors";
import { addsLoaderTask } from "../../state/store";
import { isStartedTask, MODPACK_SYNC_COMMANDS, modpackTaskOp, UPGRADE_TASK_COMMAND } from "../../state/tasks";
import { Card } from "../../ui/Card";
import { Cover } from "../../ui/Cover";
import { IconButton } from "../../ui/IconButton";
import { LabelSlot } from "../../ui/LabelSlot";
import { LoaderTag } from "../../ui/LoaderTag";
import type { MenuEntry } from "../../ui/Menu";
import { MoreMenu } from "../../ui/MoreMenu";
import { Tag } from "../../ui/Tag";
import { TextInput } from "../../ui/TextInput";
import { ADD_LOADER_COPY } from "./add-loader-copy";
import { CloneInstanceModal } from "./CloneInstanceModal";
import { HERO_COPY, SOURCE_LABEL } from "./copy";
import { ExportModpackModal } from "./ExportModpackModal";
import styles from "./instance.module.css";
import { CREATE_COMMANDS } from "./model";
import { packAlert } from "./modpack/card-model";
import { MODPACK_CARD_COPY } from "./modpack/copy";
import { MoveInstanceModal } from "./MoveInstanceModal";
import type { InstanceOps } from "./ops";
import { PUBLISH_MENU_COPY } from "./publish-copy";
import { PublishPackModal } from "./PublishPackModal";
import { useManageActions } from "./settings-tab/useManageActions";
import { SHARE_SETTINGS_COPY } from "./share-settings-copy";

/** 头图高度：wide 档多给 20，方块 compact 档缩到 64。 */
const HERO_HEIGHT = { compact: 164, regular: 164, wide: 184 } as const;
const HERO_BLOCK = { compact: 64, regular: 96, wide: 96 } as const;
/** 名称输入框的上限与实例名规则一致（按 UTF-16 码元计，与 maxLength 的计法相同）。 */
const NAME_MAX = 32;

export interface HeroProps {
  inst: InstanceSummary;
  /** 按需查询用的实例 id：新建或导入还没装好时为 null，不发查询。 */
  queryId: string | null;
  ops: InstanceOps;
  view: LaunchView;
  crashActive: boolean;
  renaming: boolean;
  onRenamingChange(renaming: boolean): void;
}

export function Hero({ inst, queryId, ops, view, crashActive, renaming, onRenamingChange }: HeroProps) {
  const { tier } = useShell();
  const { go } = useNav();
  const cover = useInstanceCover(inst);
  const backdrop = useCoverBackdrop(inst);
  const pinBlocked = useLauncherSelector((s) => !inst.pinned && !canPinMore(s));
  const renameReason = lockReason(ops.locks.rename, "rename");
  const repairReason = ops.repairReason;
  const deleteReason = lockReason(ops.locks.delete, "delete");
  const folderReason = ops.folderReason("instance");
  const exportReason = ops.exportReason;
  const publishReason = ops.publishReason;
  const moveReason = ops.moveReason;
  const cloneReason = ops.cloneReason;
  const { share, restore, upgrade, revert, dialogs } = useManageActions(inst, ops);
  const compact = tier === "compact";
  const [exporting, setExporting] = useState(false);
  const [publishing, setPublishing] = useState(false);
  const [moving, setMoving] = useState(false);
  const [cloning, setCloning] = useState(false);
  // 方块、文字列、图钉、更多钮与启动胶囊同在一行，整行挂让位，走胶囊同一条 morph 弹簧：胶囊换面变宽变窄（自己按布局动画形变）时，
  // 图钉与更多钮跟着它的左缘滑过去，不再一帧瞬移、也不被还没缩回的胶囊盖住；文字列变高变矮时滑到新的居中位置。
  // 行本身是定宽的：只挂在动作那一小段上不行，那一段随胶囊变宽，让位会把它当成容器尺寸变化而不动。
  // 两个图标钮外面的提示气泡宿主没有盒子（display: contents），让位会越过它直接挪里面的按钮，不用再垫一层。
  // 让位在胶囊的形变起步时当场补跑（onMorphStart）：等尺寸观察报上来要晚一帧以上，胶囊变宽一大截时左缘先盖到更多钮上
  const row = useReflow<HTMLDivElement>("morph");
  // 状态标签增减时同一行里后面的标签滑过去
  const chips = useReflow<HTMLDivElement>();
  // 挂载时就在的状态标签跟着页面入场，之后才出现的弹出来
  const mounted = useMounted();
  const editing = renaming && renameReason === undefined;
  // 改过一次名之后名称再回来时淡入，不和输入行在同一帧硬切；页面挂载时的名称跟着页面入场
  const [edited, setEdited] = useState(false);
  if (editing && !edited) setEdited(true);
  // 头图在实例页的每个标签下都在，整合包的新版本检查由它在打开页面时发起（与 Mod 更新检查同一时刻）；
  // 概览的整合包卡订阅同一个 key，不再另发。只认这一次查到的结果：重查失败时不拿上一次的结论接着亮
  const modpackUpdate = useModpackUpdate(inst);
  const modpackNewer = modpackUpdate.status === "ready" && modpackUpdate.data.kind === "checked" && modpackUpdate.data.newer !== null;
  // 撤下与恶意的警示相反：重查期间与重查失败时照留上一次的结论。取的是此刻已知的那份检查结果，
  // 「不跟随」的实例在整合包卡上点「检查更新」查到的也算
  const packStatus = useModpackSyncStatus(inst.modpack !== null && inst.modpack.platform !== null ? queryId : null);
  const knownCheck = useKnownModpackUpdate(inst.id);
  const packRisk = packStatus.data === undefined ? null : packAlert(packStatus.data, knownCheck);

  // 侧栏满了：点了由状态层弹上限提示，所以图钉只标 aria-disabled、名称换成上限那一句
  const pinLabel = pinBlocked ? TOAST_COPY.pinLimit : inst.pinned ? HERO_COPY.unpin : HERO_COPY.pin;
  const pinReason = pinBlocked ? TOAST_COPY.pinLimit : undefined;
  // 版本 JSON 读不出来时文件可能完好，放开占用或修好权限后重新扫描就读得出来：损坏标签照实说读不出来
  const exit = repairExit(inst);
  const brokenLabel = exit !== null && exit.kind === "rescan" ? HERO_COPY.brokenUnreadable : HERO_COPY.broken;
  // 禁用原因走菜单项的悬停提示气泡，不放右侧提示位：那一位与标签同一行、不折行，长原因会把标签挤成省略号
  const menu: MenuEntry[] = [
    { label: HERO_COPY.rename, icon: "edit", disabled: renameReason !== undefined, disabledReason: renameReason, onSelect: () => onRenamingChange(true) },
    ...(compact
      ? [{ label: inst.pinned ? HERO_COPY.unpin : HERO_COPY.pin, icon: inst.pinned ? ("pin-off" as const) : ("pin" as const), disabled: pinReason !== undefined, disabledReason: pinReason, onSelect: ops.togglePin }]
      : []),
    { label: HERO_COPY.openFolder, icon: "folder", disabled: folderReason !== undefined, disabledReason: folderReason, onSelect: () => ops.openFolder("instance") },
    { kind: "separator" },
    { label: HERO_COPY.exportModpack, icon: "modpack", disabled: exportReason !== undefined, disabledReason: exportReason, onSelect: () => setExporting(true) },
    { label: HERO_COPY.moveInstance, icon: "folder-open", disabled: moveReason !== undefined, disabledReason: moveReason, onSelect: () => setMoving(true) },
    { label: HERO_COPY.cloneInstance, icon: "copy", disabled: cloneReason !== undefined, disabledReason: cloneReason, onSelect: () => setCloning(true) },
    { label: SHARE_SETTINGS_COPY.menu, icon: "sliders", ...share },
    ...(restore === null ? [] : [{ label: SHARE_SETTINGS_COPY.restoreMenu, icon: "history" as const, ...restore }]),
    { label: HERO_COPY.upgradeInstance, icon: "arrow-up", ...upgrade },
    ...(revert === null ? [] : [{ label: HERO_COPY.revertUpgrade, icon: "rollback" as const, ...revert }]),
    { label: PUBLISH_MENU_COPY.menuLabel, icon: "upload", disabled: publishReason !== undefined, disabledReason: publishReason, onSelect: () => setPublishing(true) },
    { kind: "separator" },
    { label: SHORTCUT_COPY.create, icon: "monitor", disabled: ops.shortcutReason !== undefined, disabledReason: ops.shortcutReason, onSelect: ops.createShortcut },
    { kind: "separator" },
    needsReimport(inst)
      ? { label: MODPACK_REIMPORT_COPY.menuReimport, icon: "modpack", onSelect: () => go(reimportRoute(inst)) }
      : { label: HERO_COPY.repair, icon: "wrench", disabled: repairReason !== undefined, disabledReason: repairReason, onSelect: ops.repair },
    { kind: "separator" },
    { label: HERO_COPY.delete, icon: "trash", danger: true, disabled: deleteReason !== undefined, disabledReason: deleteReason, onSelect: ops.remove },
  ];

  const eyebrow =
    inst.modpack !== null
      ? HERO_COPY.eyebrowModpack(inst.modpack.platform === null ? HERO_COPY.modpackLocal : SOURCE_LABEL[inst.modpack.platform])
      : recognizedLoader(inst) === null
        ? HERO_COPY.eyebrowUnrecognized
        : inst.loader === "vanilla" && inst.extraLoaders.length === 0
          ? HERO_COPY.eyebrowVanilla
          : HERO_COPY.eyebrowModded;

  return (
    <Card padding="none" clip as="section" className={styles.hero}>
      <div className={styles.heroHost} data-sk-hover-host="">
        {/* 方块、名称与标签在左侧，右侧的图钉、菜单与启动胶囊有自己的底 */}
        <Cover hue={cover.hue} seed={inst.id} height={HERO_HEIGHT[tier]} {...backdrop} shade="left" petalsClearLeft className={styles.heroCover}>
          <div ref={row} className={styles.heroInner}>
            <span className={styles.heroBlock} data-sk-instance-block={inst.id}>
              <InstanceBlock instanceId={inst.id} cover={cover} width={HERO_BLOCK[tier]} lift />
            </span>
            <div className={styles.heroText}>
              <span className={styles.heroEyebrow}>
                {eyebrow}
                {inst.playtimeMin === null ? (
                  <span className={styles.soft}>{` · ${HERO_COPY.playedUnknown}`}</span>
                ) : (
                  inst.playtimeMin > 0 && <span className={styles.soft}>{` · ${HERO_COPY.played(inst.playtimeMin)}`}</span>
                )}
              </span>
              {editing ? (
                <RenameField inst={inst} ops={ops} onDone={() => onRenamingChange(false)} />
              ) : (
                <motion.h1 className={styles.heroName} initial={edited ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
                  <span className={styles.heroNameText}>{inst.name}</span>
                  {renameReason === undefined && (
                    <IconButton icon="edit" label={HERO_COPY.rename} size="sm" className={styles.heroEdit} onClick={() => onRenamingChange(true)} />
                  )}
                </motion.h1>
              )}
              <div ref={chips} className={styles.heroChips}>
                <Tag icon="box">{inst.mcVersion === null ? HERO_COPY.versionUnknown : inst.mcVersion}</Tag>
                {inst.loader !== "vanilla" && <LoaderTag loader={inst.loader} version={inst.loaderVersion} />}
                {inst.extraLoaders.map((extra) => (
                  <Tag key={extra.kind} icon="layers">
                    {extra.version === null ? EXTRA_LOADER_NAME[extra.kind] : `${EXTRA_LOADER_NAME[extra.kind]} ${extra.version}`}
                  </Tag>
                ))}
                {inst.modpack !== null && <Tag icon="layers">{modpackLabel(inst.modpack)}</Tag>}
                {/* 随状态出现、消失的标签：消失时立即让出位置、原地淡出，后面的标签与（折行变化时）整个文字列滑到新位置 */}
                <AnimatePresence mode="popLayout">
                  {packRisk !== null && (
                    <StatusChip key={`pack-${packRisk}`} appear={mounted.current}>
                      <Tag tone="danger" icon="alert">
                        {packRisk === "malware" ? HERO_COPY.packMalware : HERO_COPY.packTakenDown}
                      </Tag>
                    </StatusChip>
                  )}
                  {modpackNewer && (
                    <StatusChip key="modpack-newer" appear={mounted.current}>
                      <Tag tone="accent" icon="sparkle">
                        {MODPACK_CARD_COPY.newerTag}
                      </Tag>
                    </StatusChip>
                  )}
                  {view.kind === "broken" && (
                    <StatusChip key="broken" appear={mounted.current}>
                      <Tag tone="warn" icon="alert">
                        {brokenLabel}
                      </Tag>
                    </StatusChip>
                  )}
                  {view.kind === "installing" && (
                    <StatusChip key="installing" appear={mounted.current}>
                      <InstallingTag instanceId={inst.id} />
                    </StatusChip>
                  )}
                  {view.kind === "checking" && (
                    <StatusChip key="checking" appear={mounted.current}>
                      <Tag tone="info" icon="refresh">
                        {PACK_CHECK_COPY.shortStatus}
                      </Tag>
                    </StatusChip>
                  )}
                  {inst.activity === "backing_up" && (
                    <StatusChip key="backing-up" appear={mounted.current}>
                      <Tag tone="info" icon="clock">
                        {HERO_COPY.backingUp}
                      </Tag>
                    </StatusChip>
                  )}
                  {inst.activity === "moving" && (
                    <StatusChip key="moving" appear={mounted.current}>
                      <Tag tone="info" icon="folder">
                        {HERO_COPY.moving}
                      </Tag>
                    </StatusChip>
                  )}
                  {inst.activity === "cloning" && (
                    <StatusChip key="cloning" appear={mounted.current}>
                      <Tag tone="info" icon="copy">
                        {HERO_COPY.cloning}
                      </Tag>
                    </StatusChip>
                  )}
                  {crashActive && (
                    <StatusChip key="crash" appear={mounted.current}>
                      <Tag tone="danger" icon="x-circle">
                        {HERO_COPY.lastCrash}
                      </Tag>
                    </StatusChip>
                  )}
                </AnimatePresence>
              </div>
            </div>
            {!compact && (
              <IconButton
                icon="pin"
                label={pinLabel}
                size="lg"
                variant="secondary"
                pressed={inst.pinned}
                aria-disabled={pinBlocked || undefined}
                onClick={ops.togglePin}
              />
            )}
            <MoreMenu items={menu} size="lg" />
            <LaunchCapsule instanceId={inst.id} size="lg" className={styles.heroCapsule} onMorphStart={row.sync} />
          </div>
        </Cover>
      </div>
      <AnimatePresence>
        {exporting && <ExportModpackModal key="export" inst={inst} lockReason={exportReason} savesReason={ops.exportSavesReason} onClose={() => setExporting(false)} />}
        {publishing && <PublishPackModal key="publish" inst={inst} lockReason={publishReason} onClose={() => setPublishing(false)} />}
        {moving && (
          <MoveInstanceModal
            key="move"
            inst={inst}
            lockReason={moveReason}
            onRename={() => {
              setMoving(false);
              onRenamingChange(true);
            }}
            onClose={() => setMoving(false)}
          />
        )}
        {cloning && <CloneInstanceModal key="clone" inst={inst} lockReason={cloneReason} onClose={() => setCloning(false)} />}
      </AnimatePresence>
      {dialogs}
    </Card>
  );
}

/**
 * 一枚随状态出现、消失的标签的包裹层。popLayout 量尺寸、把退场项抽出布局要用 ref，由 AnimatePresence 递进来。
 * 退场时带 inert：它已经不是此刻的状态，读屏不再读它（与 Appear、列表行的退场同一约定）。
 */
function StatusChip({ ref, appear, children }: { ref?: Ref<HTMLSpanElement>; appear: boolean; children: ReactNode }) {
  const present = useIsPresent();
  // 换上来的标签：从 0.8 弹出、原地淡出；减少动画时只淡入淡出（缩放在那里是一步到位的）
  const mark = useReducedMotionConfig() === true ? popMark.reduced : popMark.glyph;
  return (
    <motion.span ref={ref} className={styles.heroChip} inert={!present} initial={appear ? mark.initial : false} animate={mark.animate} exit={mark.exit}>
      {children}
    </motion.span>
  );
}

/**
 * 安装标签的模板：整合包的就地更新与回滚（含中断后的收尾）以及升级游戏版本借安装中的占用，标签按任务换说法。
 * 给原版实例安装加载器也是升级任务，标签按安装加载器说。
 */
const INSTALLING_LABEL = {
  install: HERO_COPY.installing,
  update: HERO_COPY.updating,
  rollback: HERO_COPY.rollingBack,
  adopt_revert: HERO_COPY.restoringConfig,
  resolve: HERO_COPY.processing,
  upgrade: HERO_COPY.upgrading,
  addLoader: ADD_LOADER_COPY.installing,
} as const;

/**
 * 头图上的安装标签：自己订阅本实例任务的百分比文字，进度怎么走都只换这一枚标签，头图其余部分不重渲染。
 * 下载暂停着时与概览横幅、启动胶囊一样写已暂停、换成 warn 色调。
 */
function InstallingTag({ instanceId }: { instanceId: string }) {
  const mode = useLauncherSelector((s) => {
    const task = installTask(s, instanceId);
    if (task === null) return "install" as const;
    if (task.spec.command === UPGRADE_TASK_COMMAND) return addsLoaderTask(task) ? ("addLoader" as const) : ("upgrade" as const);
    return modpackTaskOp(task) ?? ("install" as const);
  });
  const paused = useLauncherSelector((s) => {
    const task = installTask(s, instanceId);
    return task !== null && task.status === "paused";
  });
  const pct = useLauncherSelector((s) => {
    const task = installTask(s, instanceId);
    if (task === null) return null;
    if (isStartedTask(task)) return percent(task.progress);
    // 新建、导入与升级做完之后到落地重扫回来之前，实例还是安装中：写满格，与概览推满的横幅、「正在刷新」的说明卡一致，
    // 不翻回「等待安装」（那会在同一格里换成另一宽度的字）。整合包的更新与回滚同样留到重扫回来，也写满格；补全不在其中
    return task.status === "done" && (CREATE_COMMANDS.has(task.spec.command) || MODPACK_SYNC_COMMANDS.has(task.spec.command) || task.spec.command === UPGRADE_TASK_COMMAND) ? percent(1) : null;
  });
  // 排队时就按「等待安装」本身的宽度，不为还没开始的百分比在胶囊里留白；开始之后等宽数字、按最宽的「100%」占住并居中，
  // 百分比逐次变化时标签不变宽，个位数时留白分在两侧。排队换成安装中是换了一件事，标签变宽由标签行的让位接住
  if (pct === null)
    return (
      <Tag tone="info" icon="download">
        {HERO_COPY.installingQueued}
      </Tag>
    );
  const label = INSTALLING_LABEL[mode];
  const text = (paused ? HERO_COPY.paused : label)(pct);
  // 暂停与继续之间来回换字时标签不变宽：两种说法的满格都占住
  return (
    <Tag tone={paused ? "warn" : "info"} icon="download" className={styles.num}>
      <LabelSlot current={text} options={[text, label(percent(1)), HERO_COPY.paused(percent(1))]} />
    </Tag>
  );
}

function RenameField({ inst, ops, onDone }: { inst: InstanceSummary; ops: InstanceOps; onDone(): void }) {
  const [draft, setDraft] = useState(inst.name);
  const [saving, setSaving] = useState(false);
  // 保存按钮聚焦着时变得不可用（改名进行中，或改名失败时名字已被改得不合法）都要留住焦点：原生禁用会把
  // 焦点丢回 body。没聚焦时名字不合法照旧原生禁用，离开 Tab 序列。
  const [saveFocused, setSaveFocused] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const error = ops.nameError(draft);
  const note = error !== null ? error : ops.nameNote(draft);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  const commit = () => {
    if (error !== null || saving) return;
    setSaving(true);
    void ops.rename(draft).then((ok) => {
      setSaving(false);
      if (ok) onDone();
    });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== "Escape" || isImeComposing(event)) return;
    // Esc 只取消改名，不让它继续冒泡去关别的层
    event.preventDefault();
    event.stopPropagation();
    onDone();
  };

  return (
    // 输入行换上来时淡入，不和名称在同一帧硬切。校验错误与提示不进这一行的流：叠在下面标签行的位置上（标签同时淡出），
    // 出现、消失时输入框不收窄、按钮不左跳，文字列也不变高
    <motion.div className={styles.renameRow} data-noted={note !== null || undefined} initial={{ opacity: 0 }} animate={{ opacity: 1, transition: fade.in }}>
      <TextInput
        ref={inputRef}
        value={draft}
        onChange={setDraft}
        size="sm"
        maxLength={NAME_MAX}
        invalid={error !== null}
        aria-label={HERO_COPY.renameInput}
        aria-invalid={error !== null}
        onEnter={commit}
        onKeyDown={onKeyDown}
        className={styles.renameInput}
      />
      <IconButton
        icon="check"
        label={HERO_COPY.saveName}
        size="sm"
        variant="secondary"
        disabled={error !== null || saving}
        focusableWhenDisabled={saving || saveFocused}
        onFocus={() => setSaveFocused(true)}
        onBlur={() => setSaveFocused(false)}
        onClick={commit}
      />
      <IconButton icon="x" label={HERO_COPY.cancelRename} size="sm" onClick={onDone} />
      <AnimatePresence>
        {note !== null && (
          <motion.span
            key={note}
            className={styles.renameNote}
            data-tone={error !== null ? "danger" : "warn"}
            role={error !== null ? "alert" : "status"}
            initial={{ opacity: 0 }}
            animate={{ opacity: 1, transition: fade.in }}
            exit={{ opacity: 0, transition: fade.out }}
          >
            <Icon name="alert" size={14} />
            {/* 单行截断：文字列窄时长的一句放不下，悬停看全文（读屏经 role 读到全文） */}
            <span className={styles.ellipsis} title={note}>
              {note}
            </span>
          </motion.span>
        )}
      </AnimatePresence>
    </motion.div>
  );
}
