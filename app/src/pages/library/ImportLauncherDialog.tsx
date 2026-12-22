// 从其他启动器导入实例：选实例 -> 确认两步。
// 选实例：列出默认位置扫到的各家实例，按来源分组，读不出的单列原因；也可以选一个文件夹现读，读到的来源排在最上面
// （与默认位置的某个来源是同一个文件夹时只列在最上面这一处）；选的是其他启动器的游戏目录时提示到「游戏目录」中打开，已是落樱的
// 游戏目录时说明其中的版本已在实例库里或切换过去即可。点一个实例进入确认。
// 官方启动器的安装配置不点开，而是勾选：勾好按「下一步」进入批量确认，每个安装配置各导入成一个实例。几个安装配置共用
// 同一个游戏文件夹时，存档只随其中最近游玩的那个导入，其余的不复制存档，免得同一份存档复制好几遍；Mod、资源包与设置照常各复制一份。
// 确认：后端按来源重读一遍，给出要复制的量、不复制的链接、迁移与不迁移的设置和组件；名称可改，提交后入队导入任务、
// 通知已开始并关闭。离线时与导入整合包一样在提交时拦下：导入要下载游戏本体与加载器。
// 读取数据的订阅都放在这一层：数据到了 Modal 跟着重渲染、按 layoutKey 量布局，弹窗随内容变高变矮时才接得住形变。

import { motion } from "framer-motion";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon, type IconName } from "../../art/Icon";
import { defaultModpackCover, type InstanceCover } from "../../art/iso/covers";
import { InstanceAvatarBase } from "../../art/iso/InstanceAvatarBase";
import { Spinner } from "../../art/Spinner";
import { FOREIGN_ACTION_ERROR, FOREIGN_LAUNCHER_LABEL, FOREIGN_SETTING_FIELD_LABEL, LOADER_NAME } from "../../copy/flows";
import { instanceNameError } from "../../domain/rules";
import type { LoaderKind } from "../../domain/types";
import { useLoadingGate, type LoadingView } from "../../lib/loading-gate";
import { tabPanel } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useMounted } from "../../lib/useMounted";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useOnline } from "../../state/online";
import {
  foreignBatchKey,
  foreignFolderKey,
  foreignPreviewKey,
  gameDirectoryRefusalOf,
  useForeignBatchPreview,
  useForeignFolder,
  useForeignPreview,
  useForeignScan,
  type ForeignBatchItem,
  type ForeignBrokenDto,
  type ForeignImportPreviewDto,
  type ForeignInstanceDto,
  type ForeignInstanceRef,
  type ForeignLauncher,
  type ForeignSourceDto,
  type MappedSettingsDto,
} from "../../state/queries/foreign";
import { invalidate } from "../../state/resource";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Checkbox } from "../../ui/Checkbox";
import { EmptyState } from "../../ui/EmptyState";
import { Field } from "../../ui/Field";
import { LabelSlot } from "../../ui/LabelSlot";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { LoaderTag } from "../../ui/LoaderTag";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { SectionTitle } from "../../ui/SectionTitle";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { TextInput } from "../../ui/TextInput";
import { uniqueName } from "../discover/names";
import { IMPORT_LAUNCHER_COPY as COPY } from "./import-launcher-copy";
import styles from "./import-launcher.module.css";

/** 扫描骨架的列表行数：按常见的一个来源、几个实例给。 */
const SKELETON_ROWS = 3;

function launcherOf(source: ForeignInstanceRef): ForeignLauncher {
  switch (source.kind) {
    case "folder":
      return source.launcher;
    case "modrinth_app":
      return "modrinth_app";
    case "official":
      return "official";
  }
}

function loaderKindOf(instance: ForeignInstanceDto): LoaderKind {
  return instance.loader === null ? "vanilla" : instance.loader.kind;
}

/** 来源里指认一个实例的那一项拼成的串：列表行的键，也是封面方块的种子。 */
function sourceKey(source: ForeignInstanceRef): string {
  switch (source.kind) {
    case "folder":
      return `${source.launcher}:${source.dir}`;
    case "modrinth_app":
      return `modrinth_app:${source.data_dir}:${source.profile}`;
    case "official":
      return `official:${source.data_dir}:${source.file}:${source.profile}`;
  }
}

/** Windows 路径不分大小写，末尾的分隔符可有可无。 */
function normalizeDir(path: string): string {
  return path.replace(/[\\/]+$/, "").toLowerCase();
}

function sameDir(a: string, b: string): boolean {
  return normalizeDir(a) === normalizeDir(b);
}

function folderName(dir: string): string {
  const last = dir
    .split(/[\\/]/)
    .filter((part) => part !== "")
    .pop();
  if (last === undefined) throw new Error(`路径 ${dir} 里没有文件夹名`);
  return last;
}

/** 称呼一个来源实例：官方启动器的安装配置可以没有名字（默认的两个就没有），按所选的版本称呼。 */
function titleOf(instance: ForeignInstanceDto): string {
  return instance.name === "" && instance.profile !== null ? COPY.profileTitle[instance.profile.kind] : instance.name;
}

/** 读不出的一条：官方启动器的按安装配置称呼（几个安装配置可以共用一个游戏文件夹），别的按实例文件夹名。 */
function brokenTitle(broken: ForeignBrokenDto): string {
  if (broken.profile === null) return folderName(broken.dir);
  return broken.profile.name === "" ? COPY.profileTitle[broken.profile.kind] : broken.profile.name;
}

function brokenKey(broken: ForeignBrokenDto): string {
  return broken.profile === null ? broken.dir : `${broken.dir}:${broken.profile.id}`;
}

/** 安装配置的游戏文件夹：没另设的就是 .minecraft 本身，写「默认游戏文件夹」；另设的写文件夹名。 */
function profileFolder(instance: ForeignInstanceDto): string {
  if (instance.source.kind !== "official") throw new Error("只有官方启动器的安装配置按游戏文件夹列出");
  return sameDir(instance.game_dir, instance.source.data_dir) ? COPY.defaultFolder : folderName(instance.game_dir);
}

function hasRows(source: ForeignSourceDto): boolean {
  return source.instances.length > 0 || source.broken.length > 0;
}

/** 将写进新实例的设置，按设置页的顺序。版本隔离不列：导入的实例一律隔离。 */
function migratedSettings(mapped: MappedSettingsDto): { label: string; value: string }[] {
  const rows: { label: string; value: string }[] = [];
  const label = FOREIGN_SETTING_FIELD_LABEL;
  if (mapped.memory_mb !== null) rows.push({ label: label.memory_mb, value: COPY.memory(mapped.memory_mb) });
  if (mapped.java !== null) rows.push({ label: label.java, value: mapped.java });
  if (mapped.jvm_args !== null) rows.push({ label: label.jvm_args, value: mapped.jvm_args });
  if (mapped.resolution !== null) rows.push({ label: label.resolution, value: COPY.resolution(mapped.resolution.width, mapped.resolution.height) });
  if (mapped.fullscreen !== null) rows.push({ label: label.fullscreen, value: COPY.fullscreen(mapped.fullscreen) });
  if (mapped.description !== null) rows.push({ label: label.description, value: mapped.description });
  return rows;
}

/** 最近游玩的时间；没玩过、或时间读不懂的排在最后。 */
function lastPlayed(instance: ForeignInstanceDto): number {
  const raw = instance.profile === null ? null : instance.profile.last_used;
  const at = raw === null ? Number.NaN : Date.parse(raw);
  return Number.isNaN(at) ? Number.NEGATIVE_INFINITY : at;
}

/** 批量确认里的一个安装配置，及它的存档随谁导入。 */
interface BatchEntry {
  instance: ForeignInstanceDto;
  /** 同一游戏文件夹里另勾了别的安装配置时：存档随此实例导入（others 是其余几个），或随别的导入、此实例不复制存档。 */
  shared: { kind: "here"; others: string[] } | { kind: "elsewhere"; owner: string } | null;
}

/** 勾选的安装配置按游戏文件夹分组：同一个文件夹里存档只随最近游玩的那个导入，一样近时取列表里靠前的。 */
function planBatch(selected: readonly ForeignInstanceDto[]): BatchEntry[] {
  const groups = new Map<string, ForeignInstanceDto[]>();
  for (const instance of selected) {
    const key = normalizeDir(instance.game_dir);
    const group = groups.get(key);
    if (group === undefined) groups.set(key, [instance]);
    else group.push(instance);
  }
  return selected.map((instance) => {
    const group = groups.get(normalizeDir(instance.game_dir));
    if (group === undefined) throw new Error(`安装配置 ${instance.name} 没有分到组`);
    if (group.length === 1) return { instance, shared: null };
    const owner = group.reduce((best, next) => (lastPlayed(next) > lastPlayed(best) ? next : best));
    return owner === instance
      ? { instance, shared: { kind: "here", others: group.filter((other) => other !== instance).map(titleOf) } }
      : { instance, shared: { kind: "elsewhere", owner: titleOf(owner) } };
  });
}

function batchItems(batch: readonly BatchEntry[]): ForeignBatchItem[] {
  return batch.map(({ instance, shared }) => ({ source: instance.source, skipSaves: shared !== null && shared.kind === "elsewhere" }));
}

/** 用户选的文件夹此刻的样子：读了一阵还没完、读不出、读到了；没选，或读得快还在等待期时为 null。 */
type FolderFace = { kind: "reading"; path: string } | { kind: "error"; path: string; error: Error } | { kind: "ready"; source: ForeignSourceDto };

/** 选实例这一步里官方启动器各组的勾选：勾着的安装配置（按 sourceKey）与切换的办法。 */
interface ProfilePicks {
  checked: ReadonlySet<string>;
  onToggle: (instance: ForeignInstanceDto) => void;
}

export interface ImportLauncherDialogProps {
  open: boolean;
  onClose: () => void;
  onReadSettings: () => void;
}

export function ImportLauncherDialog({ open, onClose, onReadSettings }: ImportLauncherDialogProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const online = useOnline();
  const { pickFolder } = useShell();
  const { go } = useNav();
  const instances = useLauncherSelector((s) => s.instances);
  // 只留最近选的一个文件夹：再选一个即换掉
  const [folder, setFolder] = useState<string | null>(null);
  const [chosen, setChosen] = useState<ForeignInstanceDto | null>(null);
  const [name, setName] = useState("");
  const [linksOpen, setLinksOpen] = useState(false);
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set());
  const [batch, setBatch] = useState<BatchEntry[] | null>(null);
  const [batchNames, setBatchNames] = useState<string[]>([]);
  // 批量确认里各块展开了链接列表的（按 sourceKey）
  const [openLinks, setOpenLinks] = useState<ReadonlySet<string>>(new Set());
  const [submitting, setSubmitting] = useState(false);

  const scan = useForeignScan(open);
  const picked = useForeignFolder(folder);
  const preview = useForeignPreview(chosen === null ? null : chosen.source);
  const items = useMemo(() => (batch === null ? null : batchItems(batch)), [batch]);
  const batchPreview = useForeignBatchPreview(items);

  // 默认位置的扫描结果是缓存的，其他启动器里的实例却可能刚增删过：每次打开都在后台重扫一次，重扫期间先显示上次的结果
  const refreshScan = scan.refresh;
  useEffect(() => {
    if (open) refreshScan();
  }, [open, refreshScan]);

  const scanGate = useLoadingGate(open && scan.status === "loading");
  const folderGate = useLoadingGate(folder !== null && picked.status === "loading");
  const previewGate = useLoadingGate(chosen !== null && preview.status === "loading");
  const batchGate = useLoadingGate(batch !== null && batchPreview.status === "loading");

  const folderFace: FolderFace | null =
    folder === null
      ? null
      : picked.status === "error"
        ? { kind: "error", path: folder, error: picked.error }
        : picked.status === "ready"
          ? { kind: "ready", source: picked.data }
          : folderGate.view === "skeleton"
            ? { kind: "reading", path: folder }
            : null;
  const folderSource = folderFace !== null && folderFace.kind === "ready" ? folderFace.source : null;
  const scanned = scan.status === "ready" ? scan.data.filter((s) => hasRows(s) && (folderSource === null || !sameDir(s.root, folderSource.root))) : [];
  // 勾选只算此刻列着的安装配置：换了文件夹、重扫后不在了的不带进批量确认
  const listedProfiles = [...(folderSource === null ? [] : [folderSource]), ...scanned].filter((s) => s.launcher === "official").flatMap((s) => s.instances);
  const selected = listedProfiles.filter((instance) => checked.has(sourceKey(instance.source)));

  const ready = chosen !== null && preview.status === "ready" ? preview.data : null;
  const confirmed = chosen === null ? null : ready === null ? chosen : ready.instance;
  const instanceIds = instances.map((inst) => inst.id);
  // 新实例的名字也不能与游戏版本同名（后端按重名拒绝）：其他启动器常以游戏版本给实例起名
  const taken = confirmed === null ? [] : [...instanceIds, confirmed.minecraft];
  const finalName = name.trim();
  const nameError = confirmed === null ? null : instanceNameError(finalName, taken);
  const cover = chosen === null ? null : defaultModpackCover(sourceKey(chosen.source));

  // 批量确认：各项重读的结果，还没读到或读不出时为 null；展示用重读出的实例信息，与明细和提交保持一致
  const batchResults = batch !== null && batchPreview.status === "ready" ? batchPreview.data : null;
  const batchReady = batchResults === null ? null : batchResults.map((result) => (result.status === "fulfilled" ? result.value : null));
  const batchShown =
    batch === null
      ? []
      : batch.map((entry, i) => {
          const read = batchReady === null ? null : batchReady[i];
          return read === null ? entry.instance : read.instance;
        });
  // 几个新实例之间也不能重名，也不能与其中任何一个要装的游戏版本同名（先装的原版会占住那个版本目录）
  const batchErrors = batchShown.map((_, i) => {
    const others = batchNames.filter((_, j) => j !== i).map((n) => n.trim());
    return instanceNameError(batchNames[i].trim(), [...instanceIds, ...batchShown.map((inst) => inst.minecraft), ...others.filter((n) => n !== "")]);
  });
  const batchFulfilled = batchReady === null ? [] : batchReady.filter((read): read is ForeignImportPreviewDto => read !== null);
  // 整批都读到了才能提交：读不出的那一项要么重试，要么返回去掉勾选
  const batchPreviews = batchReady !== null && batchFulfilled.length === batchReady.length ? batchFulfilled : null;

  const close = () => {
    setFolder(null);
    setChosen(null);
    setName("");
    setLinksOpen(false);
    setChecked(new Set());
    setBatch(null);
    setBatchNames([]);
    setOpenLinks(new Set());
    onClose();
  };

  // 选的是其他启动器的游戏目录：关掉弹窗，到设置页的游戏目录里切换到或添加它
  const toGameDir = () => {
    close();
    go({ page: "settings", section: "storage" });
  };

  const toSettings = () => {
    close();
    onReadSettings();
  };

  const pick = () =>
    void run(async () => {
      const path = await pickFolder("foreignLauncher");
      if (path === null) return;
      // 无论此刻正显示着它，还是关闭弹窗、改选别的文件夹后缓存里留着旧条目，再选同一个文件夹都要按此刻盘面重读
      invalidate(foreignFolderKey(path));
      setFolder(path);
    }, COPY.pickFailed);

  const choose = (instance: ForeignInstanceDto) => {
    // 退订后已就绪的预览条目仍留在缓存里：再次选中同一实例前先令其失效丢弃，进入确认页按此刻盘面重读
    invalidate(foreignPreviewKey(instance.source));
    setName(uniqueName(instance.name, [...instanceIds, instance.minecraft]));
    setLinksOpen(false);
    setChosen(instance);
  };

  const toggleProfile = (instance: ForeignInstanceDto) => {
    const key = sourceKey(instance.source);
    setChecked((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  };

  const enterBatch = (profiles: readonly ForeignInstanceDto[]) => {
    const plan = planBatch(profiles);
    // 同 choose：按此刻盘面重读
    invalidate(foreignBatchKey(batchItems(plan)));
    const versions = plan.map(({ instance }) => instance.minecraft);
    const names: string[] = [];
    for (const { instance } of plan) names.push(uniqueName(titleOf(instance), [...instanceIds, ...versions, ...names]));
    setBatchNames(names);
    setOpenLinks(new Set());
    setBatch(plan);
  };

  const submit = async (data: ForeignImportPreviewDto, coverBlock: string) => {
    if (!online) {
      actions.toast("warning", COPY.offline, COPY.offlineBody);
      return;
    }
    const { instance } = data;
    setSubmitting(true);
    const result = await run(
      () =>
        actions.importForeignInstance({
          source: instance.source,
          name: finalName,
          cover: coverBlock,
          launcherName: FOREIGN_LAUNCHER_LABEL[launcherOf(instance.source)],
          mcVersion: instance.minecraft,
          loader: loaderKindOf(instance),
          loaderVersion: instance.loader === null ? null : instance.loader.version,
        }),
      FOREIGN_ACTION_ERROR.importInstance,
    );
    setSubmitting(false);
    if (!result.ok) return;
    actions.toast("info", COPY.started(result.value), COPY.startedBody);
    close();
  };

  const submitBatch = async (entries: readonly BatchEntry[], previews: readonly ForeignImportPreviewDto[], names: readonly string[]) => {
    if (!online) {
      actions.toast("warning", COPY.offline, COPY.offlineBody);
      return;
    }
    setSubmitting(true);
    const plan = batchItems(entries);
    let queued = 0;
    const result = await run(async () => {
      for (const [i, { instance }] of previews.entries()) {
        await actions.importForeignInstance({
          source: instance.source,
          name: names[i].trim(),
          cover: defaultModpackCover(sourceKey(instance.source)).block,
          launcherName: FOREIGN_LAUNCHER_LABEL[launcherOf(instance.source)],
          mcVersion: instance.minecraft,
          loader: loaderKindOf(instance),
          loaderVersion: instance.loader === null ? null : instance.loader.version,
          skipSaves: plan[i].skipSaves,
        });
        queued += 1;
      }
    }, FOREIGN_ACTION_ERROR.importInstance);
    setSubmitting(false);
    if (!result.ok) {
      // 前面几个已经入队：从这一批里拿掉，留下的改好再提交时不再重复导入；存档随谁导入保持原样，随已入队的那个导入的照旧不复制
      if (queued > 0) {
        setBatch(entries.slice(queued));
        setBatchNames(names.slice(queued));
      }
      return;
    }
    if (names.length === 1) actions.toast("info", COPY.started(names[0].trim()), COPY.startedBody);
    else actions.toast("info", COPY.startedMany(names.length), COPY.startedBody);
    close();
  };

  const step = batch !== null ? "batch" : chosen === null ? "choose" : "confirm";
  // 弹窗只在步骤、读取状态与各组行数变化时量布局：名称框逐字输入不触发
  const rowsOf = (s: ForeignSourceDto) => `${s.instances.length}/${s.broken.length}`;
  const folderShape = folderFace === null ? "none" : folderFace.kind === "ready" ? `ready:${rowsOf(folderFace.source)}` : folderFace.kind;
  const layoutKey =
    batch !== null
      ? `batch:${batch.length}:${batchGate.view}:${batchPreview.status}:${[...openLinks].join("|")}`
      : chosen === null
        ? `choose:${scanGate.view}:${scan.status}:${scanned.map(rowsOf).join(",")}:${folderShape}`
        : `confirm:${previewGate.view}:${preview.status}:${linksOpen}`;

  const officialLabel = FOREIGN_LAUNCHER_LABEL.official;
  const footer =
    batch !== null ? (
      <div key="batch" className={styles.footer}>
        <span className={styles.footNote}>{COPY.batchFootNote(officialLabel, batch.length)}</span>
        <Button variant="ghost" disabled={submitting} onClick={() => setBatch(null)}>
          {COPY.back}
        </Button>
        <Button
          variant="primary"
          icon="upload"
          disabled={batchPreviews === null || batchErrors.some((e) => e !== null)}
          loading={submitting}
          onClick={batchPreviews === null ? undefined : () => void submitBatch(batch, batchPreviews, batchNames)}
        >
          {batch.length === 1 ? COPY.submit : COPY.submitMany(batch.length)}
        </Button>
      </div>
    ) : confirmed === null || cover === null ? (
      <div key="choose" className={styles.footer}>
        <Button icon="folder-open" onClick={pick}>
          {COPY.pickFolder}
        </Button>
        {listedProfiles.length > 0 && (
          <Button variant="primary" disabled={selected.length === 0} onClick={() => enterBatch(selected)}>
            {COPY.next}
          </Button>
        )}
      </div>
    ) : (
      <div key="confirm" className={styles.footer}>
        <span className={styles.footNote}>{COPY.footNote(FOREIGN_LAUNCHER_LABEL[launcherOf(confirmed.source)], confirmed.minecraft, LOADER_NAME[loaderKindOf(confirmed)])}</span>
        <Button variant="ghost" disabled={submitting} onClick={() => setChosen(null)}>
          {COPY.back}
        </Button>
        <Button
          variant="primary"
          icon="upload"
          disabled={ready === null || nameError !== null}
          loading={submitting}
          onClick={ready === null ? undefined : () => void submit(ready, cover.block)}
        >
          {COPY.submit}
        </Button>
      </div>
    );

  return (
    <Modal
      open={open}
      onClose={close}
      title={COPY.title}
      icon="upload"
      size="md"
      closeOnScrim={false}
      layoutKey={layoutKey}
      // 换步时旧的一步整个卸掉，焦点若在里面会掉回 body：每换一步按打开时的规则重做一次初始聚焦
      requestKey={step}
      footer={footer}
    >
      <Step step={step}>
        {batch !== null ? (
          <BatchConfirm
            entries={batch}
            shown={batchShown}
            names={batchNames}
            onName={(i, value) => setBatchNames((prev) => prev.map((n, j) => (j === i ? value : n)))}
            nameErrors={batchErrors}
            view={batchGate.view}
            results={batchResults}
            error={batchPreview.status === "error" ? batchPreview.error : null}
            onRetry={batchPreview.reload}
            openLinks={openLinks}
            onToggleLinks={(key) =>
              setOpenLinks((prev) => {
                const next = new Set(prev);
                if (!next.delete(key)) next.add(key);
                return next;
              })
            }
          />
        ) : confirmed === null || cover === null ? (
          <ChooseInstance
            view={scanGate.view}
            scanError={scan.status === "error" ? scan.error : null}
            scanned={scanned}
            folderFace={folderFace}
            onRetry={scan.reload}
            onChoose={choose}
            onGameDir={toGameDir}
            onReadSettings={toSettings}
            picks={{ checked, onToggle: toggleProfile }}
          />
        ) : (
          <Confirm
            instance={confirmed}
            cover={cover}
            name={name}
            onName={setName}
            nameError={nameError}
            view={previewGate.view}
            preview={ready}
            previewError={preview.status === "error" ? preview.error : null}
            onRetry={preview.reload}
            linksOpen={linksOpen}
            onToggleLinks={() => setLinksOpen((v) => !v)}
          />
        )}
      </Step>
    </Modal>
  );
}

/**
 * 一步的内容。换步时新的一步淡入并从下方落到位（与标签面板同一套），旧的一步同一帧移走；弹窗随内容变高变矮由
 * Modal 的形变接住（layoutKey 随步骤变）。弹窗打开时就在的那一步跟着弹窗的入场走，不另播一次。
 */
function Step({ step, children }: { step: "choose" | "confirm" | "batch"; children: ReactNode }) {
  const mounted = useMounted();
  const ref = useRef<HTMLDivElement>(null);
  // 换步时从头看起：选实例的列表常是滚到下面才勾选、点开的，下一步顶上的说明不该停在视野之外。
  // 子组件的布局副作用先于 Modal 的，回顶在前，Modal 随后聚焦名称框时只需就近滚动
  useLayoutEffect(() => {
    const body = ref.current === null ? null : ref.current.parentElement;
    if (body === null) throw new Error("导入弹窗的步骤没有挂在弹窗主体里");
    body.scrollTop = 0;
  }, [step]);
  return (
    <motion.div ref={ref} key={step} variants={tabPanel} initial={mounted.current ? "hidden" : false} animate="show">
      {children}
    </motion.div>
  );
}

function RetryButton({ onClick }: { onClick: () => void }) {
  return (
    <Button size="sm" variant="ghost" onClick={onClick}>
      {COPY.retry}
    </Button>
  );
}

function ErrorText({ title, error }: { title: string; error: Error }) {
  return (
    <>
      <span className={styles.errorTitle}>{title}</span>
      <span className={styles.errorBody}>{describeError(error)}</span>
    </>
  );
}

interface ChooseInstanceProps {
  view: LoadingView;
  scanError: Error | null;
  /** 默认位置扫到的、有内容可列的来源；与用户选的文件夹是同一处的已去掉。 */
  scanned: readonly ForeignSourceDto[];
  folderFace: FolderFace | null;
  onRetry: () => void;
  onChoose: (instance: ForeignInstanceDto) => void;
  /** 选的文件夹是其他启动器的、或设置里已添加的游戏目录时，提示里的按钮：去设置页的游戏目录。 */
  onGameDir: () => void;
  onReadSettings: () => void;
  picks: ProfilePicks;
}

function ChooseInstance({ view, scanError, scanned, folderFace, onRetry, onChoose, onGameDir, onReadSettings, picks }: ChooseInstanceProps) {
  // 选的文件夹读到、读不出时在最上面插进来或换掉：下面的各组从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  const folderShown = folderFace !== null && folderFace.kind === "ready";
  return (
    <div ref={reflow} className={styles.choose}>
      <Appear>{folderFace !== null && <FolderBlock key={folderFaceKey(folderFace)} face={folderFace} onChoose={onChoose} onGameDir={onGameDir} picks={picks} />}</Appear>
      <Loadable view={view} skeleton={<ScanSkeleton />} busyLabel={COPY.scanningLabel}>
        {() => (
          // 扫描失败、默认位置什么都没有、列出各组三种内容互换（重试成功、选了文件夹）时交叉淡化
          <Appear>
            {scanError !== null ? (
              <Callout key="error" tone="danger" fullText announce action={<RetryButton onClick={onRetry} />}>
                <ErrorText title={FOREIGN_ACTION_ERROR.scan} error={scanError} />
              </Callout>
            ) : scanned.length === 0 ? (
              folderShown ? null : <EmptyState key="empty" icon="search" compact title={COPY.emptyTitle} body={COPY.emptyBody} />
            ) : (
              <div key="groups" className={styles.groups}>
                {scanned.map((source) => (
                  <SourceGroup key={`${source.launcher}:${source.root}`} source={source} onChoose={onChoose} picks={picks} />
                ))}
              </div>
            )}
          </Appear>
        )}
      </Loadable>
      <div className={styles.readSettings}>
        <p className={styles.note}>{COPY.readSettingsHint}</p>
        <Button size="sm" variant="ghost" icon="sliders" onClick={onReadSettings}>
          {COPY.readSettings}
        </Button>
      </div>
    </div>
  );
}

/** 换了文件夹、换了样子都换一个键：Appear 据此交叉淡化。 */
function folderFaceKey(face: FolderFace): string {
  return face.kind === "ready" ? `ready:${face.source.root}` : `${face.kind}:${face.path}`;
}

interface FolderBlockProps {
  face: FolderFace;
  onChoose: (instance: ForeignInstanceDto) => void;
  onGameDir: () => void;
  picks: ProfilePicks;
}

/**
 * 用户选的文件夹：读了一阵还没完时一行进度，读不出时报原文，读到时是排在最上面的一组。选的是游戏目录时不算读不出，用提示说明：
 * 其他启动器的与设置里已添加的带去游戏目录的按钮；落樱当前的游戏目录只说明其中的版本已在实例库里。
 */
function FolderBlock({ face, onChoose, onGameDir, picks }: FolderBlockProps) {
  switch (face.kind) {
    case "reading":
      return (
        <div className={styles.reading} aria-busy="true">
          <Spinner size={16} />
          <span>{COPY.readingFolder(face.path)}</span>
        </div>
      );
    case "error": {
      const refusal = gameDirectoryRefusalOf(face.error);
      if (refusal !== null) {
        const [title, body] =
          refusal === "current_game_directory"
            ? [COPY.currentGameDirTitle, COPY.currentGameDirBody]
            : refusal === "added_game_directory"
              ? [COPY.addedGameDirTitle, COPY.addedGameDirBody(face.path)]
              : [COPY.gameDirTitle, COPY.gameDirBody(face.path)];
        return (
          <Callout
            tone="info"
            fullText
            announce
            action={
              refusal === "current_game_directory" ? undefined : (
                <Button size="sm" variant="ghost" onClick={onGameDir}>
                  {COPY.goGameDir}
                </Button>
              )
            }
          >
            <span className={styles.errorTitle}>{title}</span>
            <span className={styles.errorBody}>{body}</span>
          </Callout>
        );
      }
      return (
        <Callout tone="danger" fullText announce>
          <ErrorText title={FOREIGN_ACTION_ERROR.scan} error={face.error} />
        </Callout>
      );
    }
    case "ready":
      return <SourceGroup source={face.source} onChoose={onChoose} picks={picks} />;
  }
}

function partialTag(instance: ForeignInstanceDto): ReactNode {
  return instance.unsupported.length === 0 ? undefined : (
    <Tag size="sm" tone="warn">
      {COPY.partialTag}
    </Tag>
  );
}

function SourceGroup({ source, onChoose, picks }: { source: ForeignSourceDto; onChoose: (instance: ForeignInstanceDto) => void; picks: ProfilePicks }) {
  const label = FOREIGN_LAUNCHER_LABEL[source.launcher];
  const official = source.launcher === "official";
  return (
    <div className={styles.group}>
      <SectionTitle level={3} hint={source.root}>
        {label}
      </SectionTitle>
      {official && source.instances.length > 0 && <p className={styles.note}>{COPY.profilesHint}</p>}
      {source.instances.length > 0 && (
        <List aria-label={COPY.instancesLabel(label)}>
          {source.instances.map((instance) => {
            if (!official) {
              return (
                <ListRow
                  key={sourceKey(instance.source)}
                  title={instance.name}
                  meta={COPY.instanceMeta(instance.minecraft, LOADER_NAME[loaderKindOf(instance)])}
                  trailing={partialTag(instance)}
                  onClick={() => onChoose(instance)}
                />
              );
            }
            const key = sourceKey(instance.source);
            const isChecked = picks.checked.has(key);
            const title = titleOf(instance);
            return (
              <ListRow
                key={key}
                title={title}
                meta={COPY.profileMeta(instance.minecraft, LOADER_NAME[loaderKindOf(instance)], profileFolder(instance))}
                leading={<Checkbox checked={isChecked} onChange={() => picks.onToggle(instance)} ariaLabel={title} />}
                trailing={partialTag(instance)}
                selected={isChecked}
              />
            );
          })}
        </List>
      )}
      {source.broken.length > 0 && (
        <ul className={styles.brokenList}>
          {source.broken.map((broken) => (
            <li key={brokenKey(broken)}>
              <Icon name="alert" size={16} />
              <span className={styles.brokenText}>
                <span className={styles.brokenName}>{brokenTitle(broken)}</span>
                <span className={styles.brokenReason}>{COPY.broken(broken.reason)}</span>
              </span>
            </li>
          ))}
        </ul>
      )}
      {!hasRows(source) && <p className={styles.note}>{COPY.folderEmpty}</p>}
    </div>
  );
}

function ScanSkeleton() {
  return (
    <div className={styles.group}>
      <Skeleton shape="text" width={180} />
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <div key={i} className={styles.skeletonRow}>
          <Skeleton shape="text" width="40%" />
          <Skeleton shape="text" width="24%" />
        </div>
      ))}
    </div>
  );
}

interface HeadProps {
  instance: ForeignInstanceDto;
  cover: InstanceCover;
  name: string;
  onName: (name: string) => void;
  nameError: string | null;
  /** 打开这一步时聚焦它的名称框：单个确认与批量确认的第一块。 */
  autoFocus: boolean;
}

/** 确认里一个新实例的抬头：封面、名称框，游戏版本与加载器。 */
function Head({ instance, cover, name, onName, nameError, autoFocus }: HeadProps) {
  return (
    <div className={styles.head}>
      <InstanceAvatarBase instanceId={sourceKey(instance.source)} cover={cover} size={56} />
      <div className={styles.fields}>
        {/* 每次按键都校验：错误行常驻占位，出现、消失时下面的内容不被推上推下 */}
        <Field label={COPY.name} error={nameError === null ? undefined : nameError} reserve>
          <TextInput size="sm" value={name} onChange={onName} invalid={nameError !== null} {...(autoFocus ? { [AUTOFOCUS_ATTR]: "" } : {})} />
        </Field>
        <div className={styles.tags}>
          <Tag size="sm">{instance.minecraft}</Tag>
          <LoaderTag loader={loaderKindOf(instance)} version={instance.loader === null ? null : instance.loader.version} size="sm" />
        </div>
      </div>
    </div>
  );
}

interface ConfirmProps {
  /** 列表里点的那一行；重读结果回来后换用重读出的实例信息，与明细和提交保持一致。 */
  instance: ForeignInstanceDto;
  cover: InstanceCover;
  name: string;
  onName: (name: string) => void;
  nameError: string | null;
  view: LoadingView;
  /** 重读的结果；还没读到或读不出时为 null。 */
  preview: ForeignImportPreviewDto | null;
  previewError: Error | null;
  onRetry: () => void;
  linksOpen: boolean;
  onToggleLinks: () => void;
}

function Confirm({ instance, cover, name, onName, nameError, view, preview, previewError, onRetry, linksOpen, onToggleLinks }: ConfirmProps) {
  // 重读的结果到了、读不出时，下面那句说明从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  return (
    <div ref={reflow} className={styles.confirm}>
      <Head instance={instance} cover={cover} name={name} onName={onName} nameError={nameError} autoFocus />
      <Loadable view={view} skeleton={<FactsSkeleton />}>
        {() => {
          if (previewError !== null) {
            return (
              <Callout tone="danger" fullText announce action={<RetryButton onClick={onRetry} />}>
                <ErrorText title={COPY.previewFailed} error={previewError} />
              </Callout>
            );
          }
          if (preview === null) throw new Error("导入确认的读取已结束，却既没有结果也没有错误");
          return <Facts preview={preview} linksOpen={linksOpen} onToggleLinks={onToggleLinks} />;
        }}
      </Loadable>
      <p className={styles.note}>{COPY.keepSource}</p>
    </div>
  );
}

interface BatchConfirmProps {
  entries: readonly BatchEntry[];
  /** 与 entries 一一对应：重读到了的用重读出的实例信息，还没读到、读不出的用列表里的。 */
  shown: readonly ForeignInstanceDto[];
  names: readonly string[];
  onName: (index: number, name: string) => void;
  nameErrors: readonly (string | null)[];
  view: LoadingView;
  /** 各项重读的结果；整批还没读完时为 null。 */
  results: readonly PromiseSettledResult<ForeignImportPreviewDto>[] | null;
  /** 整批的读取本身出错（不是某一项读不出）。 */
  error: Error | null;
  onRetry: () => void;
  openLinks: ReadonlySet<string>;
  onToggleLinks: (key: string) => void;
}

/** 批量确认：每个勾选的安装配置一块，各自的名称、游戏文件夹、存档随谁导入与复制量；共用游戏文件夹时先说一句规则。 */
function BatchConfirm({ entries, shown, names, onName, nameErrors, view, results, error, onRetry, openLinks, onToggleLinks }: BatchConfirmProps) {
  // 各块的明细陆续到达、展开链接时，下面的块从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  return (
    <div ref={reflow} className={styles.batch}>
      {entries.some((entry) => entry.shared !== null) && <p className={styles.note}>{COPY.sharedNote}</p>}
      {entries.map((entry, i) => {
        const instance = shown[i];
        const key = sourceKey(instance.source);
        const result = results === null ? null : results[i];
        return (
          <section key={key} className={styles.profileBlock} aria-label={titleOf(entry.instance)}>
            <Head instance={instance} cover={defaultModpackCover(key)} name={names[i]} onName={(value) => onName(i, value)} nameError={nameErrors[i]} autoFocus={i === 0} />
            <ul className={styles.factList}>
              {leadFacts(entry, instance).map((fact) => (
                <li key={fact.icon} className={styles.wrap}>
                  <Icon name={fact.icon} size={16} />
                  <span>{fact.text}</span>
                </li>
              ))}
            </ul>
            <Loadable view={view} skeleton={<FactsSkeleton />}>
              {() => {
                const failure = error !== null ? error : result !== null && result.status === "rejected" ? toError(result.reason) : null;
                if (failure !== null) {
                  return (
                    <Callout tone="danger" fullText announce action={<RetryButton onClick={onRetry} />}>
                      <ErrorText title={COPY.previewFailed} error={failure} />
                    </Callout>
                  );
                }
                if (result === null || result.status !== "fulfilled") throw new Error("批量确认的读取已结束，却既没有结果也没有错误");
                return <Facts preview={result.value} linksOpen={openLinks.has(key)} onToggleLinks={() => onToggleLinks(key)} />;
              }}
            </Loadable>
          </section>
        );
      })}
      <p className={styles.note}>{COPY.keepProfiles}</p>
    </div>
  );
}

/** 预览读不出时 allSettled 给的原因：后端与前端抛的都是 Error，别的说明有地方抛了非 Error 的值。 */
function toError(reason: unknown): Error {
  if (reason instanceof Error) return reason;
  throw new Error(`导入确认的读取以非 Error 的值失败：${String(reason)}`);
}

/** 一块里排在复制量前面的几条：游戏文件夹全路径，选「最新」的按哪个版本导入，存档随谁导入。 */
function leadFacts(entry: BatchEntry, instance: ForeignInstanceDto): { icon: IconName; text: string }[] {
  const facts: { icon: IconName; text: string }[] = [{ icon: "folder", text: COPY.gameFolder(instance.game_dir) }];
  if (instance.profile !== null && instance.profile.kind !== "custom") {
    facts.push({ icon: "refresh", text: COPY.latest(instance.profile.kind === "latest_snapshot", instance.minecraft) });
  }
  if (entry.shared !== null) {
    facts.push({ icon: "world", text: entry.shared.kind === "here" ? COPY.savesHere(entry.shared.others) : COPY.savesElsewhere(entry.shared.owner) });
  }
  return facts;
}

function FactsSkeleton() {
  return (
    <ul className={styles.factList}>
      <li>
        <Skeleton shape="text" width="60%" />
      </li>
      <li>
        <Skeleton shape="text" width="40%" />
      </li>
    </ul>
  );
}

function Facts({ preview, linksOpen, onToggleLinks }: { preview: ForeignImportPreviewDto; linksOpen: boolean; onToggleLinks: () => void }) {
  // 展开链接列表时下面的各段从原位置滑下去
  const reflow = useReflow<HTMLDivElement>();
  const { files, bytes, links, mapped, instance } = preview;
  const settings = migratedSettings(mapped);
  return (
    <div ref={reflow} className={styles.facts}>
      <ul className={styles.factList}>
        <li>
          <Icon name="file" size={16} />
          <span>{COPY.files(files, bytes)}</span>
        </li>
        {links.length > 0 && (
          <li>
            <Icon name="link" size={16} />
            <span>{COPY.links(links.length)}</span>
            <Button size="sm" variant="ghost" iconRight="chevron-down" iconRightFlipped={linksOpen} aria-expanded={linksOpen} onClick={onToggleLinks}>
              <LabelSlot current={linksOpen ? COPY.hideLinks : COPY.showLinks} options={[COPY.showLinks, COPY.hideLinks]} />
            </Button>
          </li>
        )}
        {settings.length === 0 && (
          <li>
            <Icon name="sliders" size={16} />
            <span>{COPY.noSettings}</span>
          </li>
        )}
      </ul>
      <Appear>
        {linksOpen && (
          <ul key="links" className={styles.linkList} aria-label={COPY.linksLabel}>
            {links.map((link) => (
              <li key={link}>{link}</li>
            ))}
          </ul>
        )}
      </Appear>
      {settings.length > 0 && (
        <section className={styles.section}>
          <SectionTitle level={3}>{COPY.migrated}</SectionTitle>
          <dl className={styles.settings}>
            {settings.map((row) => (
              <div key={row.label}>
                <dt>{row.label}</dt>
                <dd>{row.value}</dd>
              </div>
            ))}
          </dl>
        </section>
      )}
      {mapped.ignored.length > 0 && (
        <section className={styles.section}>
          <SectionTitle level={3}>{COPY.ignored}</SectionTitle>
          <ul className={styles.plainList}>
            {mapped.ignored.map((item) => (
              <li key={item.key}>{COPY.ignoredLine(item.key, item.reason)}</li>
            ))}
          </ul>
        </section>
      )}
      {instance.unsupported.length > 0 && (
        <section className={styles.section}>
          <SectionTitle level={3}>{COPY.unsupported}</SectionTitle>
          <p className={styles.note}>{COPY.unsupportedList(instance.unsupported)}</p>
        </section>
      )}
    </div>
  );
}
