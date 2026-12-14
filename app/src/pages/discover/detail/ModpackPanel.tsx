// 整合包的右栏：整合包总是装成新实例。可改名、选包版本、换封面；点安装后面板原位切到进度，弹窗不关。
// 所选版本的清单摘要（只读远端包末尾的目录与清单，不下载整包）给出游戏版本、加载器、Mod 数与下载量；
// 摘要还没到或读不出来时，游戏版本与加载器退回平台版本信息，Mod 数与下载量不显示。
// 平台整合包不提供可选文件勾选，可选文件照装。导入因有文件需要到 CurseForge 网页手动下载而失败时，
// 主按钮改为「查看这些文件」打开清单，全部找到后在清单里「重新安装」重排这个任务；
// 「自动下载受限的 CurseForge 文件」开着时，没找齐也能在清单里「重新安装」。
// 摘要就报整合包文件本身要手动下载时，提前说明上也能打开清单；认领后摘要读得到了，面板回到正常的安装前状态。
// 原样重试必然同样失败的导入失败（如包里的文件落在实例自己的版本文件上），表单与取消后一样放开，改好再「重新安装」；
// 其余失败表单只读。
// 摘要列出覆盖层里随包自带的 jar 时，清单下多一行未经平台验证的提醒，「查看」打开与导入确认步同样的清单。
// 「启动前自动更新」默认不勾，从工程链接进来时沿用链接预选的跟随方式；勾着装完弹通知，经现有的确认页开启。

import { useState } from "react";
import { createPortal } from "react-dom";
import { defaultModpackCover, type InstanceCover } from "../../../art/iso/covers";
import { ACTION_ERROR, taskFailureReason } from "../../../copy/flows";
import { PACK_LINK_COPY } from "../../../copy/pack-follow";
import { percent } from "../../../domain/format";
import { instanceNameError } from "../../../domain/rules";
import type { LoaderKind, Task } from "../../../domain/types";
import { LaunchCapsule } from "../../../launch/LaunchCapsule";
import { useReflow } from "../../../lib/reflow";
import { useNav } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { errorRecord, errorText } from "../../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { useManifest } from "../../../state/queries/catalog";
import { blockedFilesOf, useModpackSummary, type ModpackSummaryDto, type ModVersionInfo, type ModVersionList, type ProjectDetail } from "../../../state/queries/discover";
import { PACK_HASH_MISMATCH, usePackLinkPreview } from "../../../state/queries/pack-link";
import type { ResourceResult } from "../../../state/resource";
import type { DiscoverSubscribe } from "../../../state/route";
import { findInstance } from "../../../state/selectors";
import type { BlockedFileDto } from "../../../state/store";
import { movingKeys, progressTrack, retryBlockedReason, retryRepeatsReason } from "../../../state/tasks";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Inset } from "../../../ui/Inset";
import { Modal } from "../../../ui/Modal";
import { ProgressBar } from "../../../ui/ProgressBar";
import { Select } from "../../../ui/Select";
import { SmoothPercent } from "../../../ui/SmoothPercent";
import { WarnNote } from "../../../ui/WarnNote";
import { BlockedFilesModal } from "../BlockedFilesModal";
import { DETAIL_COPY, IMPORT_COPY, MODPACK_COPY, modpackCancelledText, SEARCH_COPY } from "../copy";
import { BundledJarList, type BundledJar } from "../ImportModpackDialog";
import { instancesFromPack, type ProjectOrigin } from "../model";
import { uniqueName } from "../names";
import { PackForm, packFootNote, type PackFacts } from "../PackForm";
import { sortGameVersions } from "../versions";
import { versionOptions } from "./InstallPanel";
import styles from "./detail.module.css";
import { PanelNotices, type PanelNotice } from "./PanelNotices";

type PackLoaderKind = Exclude<LoaderKind, "vanilla">;
const PACK_LOADERS: ReadonlySet<string> = new Set<PackLoaderKind>(["fabric", "quilt", "forge", "neoforge"]);

function isPackLoader(loader: string): loader is PackLoaderKind {
  return PACK_LOADERS.has(loader);
}

/** 整合包版本声明的加载器；没声明加载器的包装出来就是原版实例（与导入时清单不带加载器的处理一致）。 */
export function packLoader(version: ModVersionInfo): LoaderKind {
  const found = version.loaders.find(isPackLoader);
  return found === undefined ? "vanilla" : found;
}

/** 默认装最新的正式版；一个正式版都没有时取最新的那个。版本列表已按发布时间倒序。 */
export function defaultPackVersion(versions: readonly ModVersionInfo[]): ModVersionInfo | null {
  if (versions.length === 0) return null;
  const release = versions.find((v) => v.release_channel === "release");
  return release === undefined ? versions[0] : release;
}

/**
 * 面板上的清单事实。摘要到了以清单为准：Mod 数取直接落进 mods/ 的远程文件与覆盖层 jar（CurseForge 由平台按大类认落点），
 * 下载量是整合包文件本身加上清单里另外要下载的文件；平台没给齐每个文件的大小时不显示，不拿缺项的部分和冒充总量。
 * 摘要没到（读取中、读不出来）时游戏版本与加载器取平台版本信息，其余不显示。
 */
export function packFacts(version: ModVersionInfo | null, summary: ModpackSummaryDto | null, releases: readonly string[] | null): PackFacts {
  if (summary !== null) {
    return {
      mcVersion: summary.minecraft,
      loader: summary.loader === null ? "vanilla" : summary.loader.kind,
      modCount: summary.mod_files,
      downloadBytes: summary.remote_bytes === null ? null : summary.pack_bytes + summary.remote_bytes,
    };
  }
  const mc = version === null ? undefined : sortGameVersions(version.game_versions, releases)[0];
  return {
    mcVersion: mc === undefined ? null : mc,
    loader: version === null ? "vanilla" : packLoader(version),
    modCount: null,
    downloadBytes: null,
  };
}

/** 摘要读不出来的原因：下面这几个码后端原文写给排查用，与任务失败同一说法才告诉玩家怎么办；其余按错误正文给。 */
function summaryErrorText(error: Error): string {
  const record = errorRecord(error);
  return record.code === "curseforge_key_missing" || record.code === "curseforge_key_rejected" || record.code === "modpack_unsupported_compression" ? taskFailureReason(record) : errorText(error);
}

/** 摘要因整合包文件本身不允许启动器下载而读不出来时的清单（只有这个包）：重试还是这个结果，手动下载走这份清单。 */
function summaryBlockedFiles(summary: ResourceResult<ModpackSummaryDto>): readonly BlockedFileDto[] | null {
  return summary.status === "error" ? blockedFilesOf(summary.error) : null;
}

/**
 * 要不要提前说明整合包文件得手动下载。工程标记只是工程级的默认说法：这个版本的摘要读到了就说明文件拿得到，
 * 摘要报受限时不管标记怎么写都算；摘要没到时先按标记说。这里不禁用安装：没先手动下载就点了，失败态同样给清单。
 * 打开了自动下载受限的 CurseForge 文件时标记不再作数：包本体多半能按拼出的地址直接下，只认摘要报出的清单。
 */
function packFileBlocked(detail: ProjectDetail, summary: ResourceResult<ModpackSummaryDto>, restrictedDownloads: boolean): boolean {
  if (summary.status === "ready") return false;
  if (summaryBlockedFiles(summary) !== null) return true;
  return !restrictedDownloads && !detail.distribution_allowed;
}

/**
 * 还没开始安装时的提醒，重的在前：这一步至多一条说明块，第一条用说明块，其余写成行。
 * 几条色调相同，按对安装的影响排：装不了、要走手动下载、只能装最新版本、事先看不到清单，重名只是提个醒。
 */
function packNotices(
  detail: ProjectDetail,
  versions: ResourceResult<ModVersionList>,
  summary: ResourceResult<ModpackSummaryDto>,
  restrictedDownloads: boolean,
  noGameVersion: boolean,
  subscribedState: "loading" | "missing" | null,
  fromPack: readonly { name: string }[],
  openBlocked: (files: readonly BlockedFileDto[]) => void,
): PanelNotice[] {
  const notices: PanelNotice[] = [];
  const warn = { tone: "warn", reason: null, action: null } as const;
  const blockedFiles = summaryBlockedFiles(summary);
  if (subscribedState === "missing") notices.push({ ...warn, key: "subscribed-version-missing", text: PACK_LINK_COPY.subscribedVersionMissing });
  if (subscribedState === "loading") notices.push({ tone: "info", reason: null, action: null, key: "subscribed-version-loading", text: PACK_LINK_COPY.subscribedVersionLoading });
  if (noGameVersion) notices.push({ ...warn, key: "no-game-version", text: MODPACK_COPY.noGameVersion });
  if (packFileBlocked(detail, summary, restrictedDownloads)) {
    notices.push(
      blockedFiles === null
        ? { ...warn, key: "pack-blocked", text: MODPACK_COPY.packBlocked }
        : { ...warn, key: "pack-blocked", text: MODPACK_COPY.packBlockedListed, action: { label: MODPACK_COPY.viewBlocked, run: () => openBlocked(blockedFiles) } },
    );
  }
  if (versions.status === "error") {
    notices.push({ ...warn, key: "versions-failed", text: MODPACK_COPY.versionsFailed, reason: errorText(versions.error), action: { label: SEARCH_COPY.retry, run: versions.reload } });
  }
  if (summary.status === "error" && blockedFiles === null) {
    notices.push({ ...warn, key: "summary-failed", text: MODPACK_COPY.summaryFailed, reason: summaryErrorText(summary.error), action: { label: SEARCH_COPY.retry, run: summary.reload } });
  }
  if (fromPack.length > 0) notices.push({ ...warn, key: "duplicate", text: MODPACK_COPY.duplicate(fromPack.length, fromPack[0].name) });
  return notices;
}

/** 这个实例最近一次导入任务。 */
function importTask(tasks: readonly Task[], instanceId: string): Task | null {
  let latest: Task | null = null;
  for (const t of tasks) {
    if (t.instanceId !== instanceId || t.spec.command !== "install_modpack") continue;
    if (latest === null || t.createdAt >= latest.createdAt) latest = t;
  }
  return latest;
}

type Progress =
  | { kind: "queued" }
  /** paused：在下载任务页或快览里暂停着，同一块里换成已暂停的说法与 warn 色调。 */
  | { kind: "downloading"; progress: number; paused: boolean }
  | { kind: "ready" }
  /** started：开始下载过（不是排队时就取消的），已下载的文件留着。 */
  | { kind: "cancelled"; started: boolean }
  /**
   * blocked：以需要手动下载的文件失败时的清单，其余失败为 null。repeats：原样重试必然同样失败（见 retryRepeatsReason，
   * 失败通知对这类失败不给重试），这时不给重试、放开表单。retryBlocked：重试此刻被挡住时置灰的原因（见 retryBlockedReason：
   * 游戏目录对不上），不挡为 null；「查看这些文件」同样按它置灰，清单里点重新安装走的也是重试。
   */
  | { kind: "failed"; reason: string; taskId: string; blocked: readonly BlockedFileDto[] | null; repeats: boolean; retryBlocked: string | null; hashMismatch: boolean };

export interface ModpackPanelProps {
  detail: ProjectDetail;
  /** 这个整合包在各平台上的身份（合并卡有两个），用来认出已经来自它的实例。 */
  origins: readonly ProjectOrigin[];
  versions: ResourceResult<ModVersionList>;
  /** 版本 Tab 里点选的版本；null 时用默认版本。 */
  pinned: string | null;
  onPin: (versionId: string | null) => void;
  online: boolean;
  /** 合并卡切换来源、新平台的详情还没到或没取到：detail 是上一个平台的，不能安装。 */
  showingPrevious: boolean;
  footerHost: HTMLElement | null;
  onClose: () => void;
  /** 从平台链接订阅进入详情时携带的上下文：预选版本、包哈希前缀与安装后跟随方式。 */
  subscribe?: DiscoverSubscribe | null;
}

/** 「正在下载」「已暂停」文案里百分数的占位：百分数是与进度条同步平滑的文字节点（ui/SmoothPercent），按模板摆到它的位置上。 */
const PERCENT_SLOT = "\u0000";

/**
 * 下载中的那一行字，暂停着时写已暂停。百分数与下面的进度条走同一条平滑（同一个 track），不随每条进度事件跳字，
 * 也不在条还没走到时先报出数来。任务已经结束、只等新实例落地的那一小段没有 track，这时进度恒为满格，直接写字。
 */
export function DownloadingLine({ progress, track, paused }: { progress: number; track: string | undefined; paused: boolean }) {
  const line = paused ? MODPACK_COPY.paused : MODPACK_COPY.downloading;
  if (track === undefined) return <>{line(percent(progress))}</>;
  const parts = line(PERCENT_SLOT).split(PERCENT_SLOT);
  if (parts.length !== 2) throw new Error(`整合包的下载文案里百分数应当恰好出现一次，实为 ${parts.length - 1} 次`);
  return (
    <>
      {parts[0]}
      <SmoothPercent value={progress} track={track} />
      {parts[1]}
    </>
  );
}

/**
 * 装好之后的启动胶囊。装好的那一块退场期间还挂着、照样订阅状态：新实例在这期间不在了（被删，或游戏目录因数据格式打不开、
 * 列表被清空）时不画胶囊，胶囊按 id 取实例，取不到就抛错。
 */
function CreatedLaunch({ instanceId }: { instanceId: string }) {
  const live = useLauncherSelector((s) => findInstance(s, instanceId) !== undefined);
  return live ? <LaunchCapsule instanceId={instanceId} block /> : null;
}

export function ModpackPanel({ detail, origins, versions, pinned, onPin, online, showingPrevious, footerHost, onClose, subscribe = null }: ModpackPanelProps) {
  const instances = useLauncherSelector((s) => s.instances);
  // 设置还没读到时按关着算，与没有这个设置时一样按工程标记提前说明
  const restrictedDownloads = useLauncherSelector((s) => s.settings !== null && s.settings.downloadRestrictedCurseforgeFiles);
  // 重试与任务行同一口径要比对当前游戏目录：状态层重试前按它拒绝，这里先置灰
  const gameDir = useLauncherSelector((s) => (s.settings === null ? null : s.settings.gameDir));
  const actions = useLauncherActions();
  const run = useRunner();
  const nav = useNav();
  const manifest = useManifest();
  const linkPreview = usePackLinkPreview(subscribe === null ? null : subscribe.url);
  const hashMismatchBlocked = linkPreview.status === "ready" && linkPreview.data.pack_hash_matches === false;
  const existing = instances.map((i) => i.id);
  const [name, setName] = useState(() => uniqueName(detail.title, existing));
  const [cover, setCover] = useState<InstanceCover>(() => defaultModpackCover(detail.project_id));
  const [createdId, setCreatedId] = useState<string | null>(null);
  const [autoUpdate, setAutoUpdate] = useState(() => subscribe !== null && subscribe.follow === "auto");
  const [submitting, setSubmitting] = useState(false);
  // 打开过的清单留着它的文件与任务：重新安装后面板离开失败态，清单仍要播完退场。安装前打开的没有任务
  const [blocked, setBlocked] = useState<{ open: boolean; files: readonly BlockedFileDto[]; taskId: string | null } | null>(null);
  // 打开过的自带 jar 清单留着打开时的那一份：开着时换了版本、摘要重读，清单不跟着变空，关上时照常播完退场
  const [jarList, setJarList] = useState<{ open: boolean; jars: readonly BundledJar[] } | null>(null);
  // 清单摘要晚到、提醒出没、点安装后表单收起与进度块出现时，排在后面的从原位置滑过去
  const panelReflow = useReflow<HTMLDivElement>();

  const list = versions.status === "ready" ? versions.data.versions : null;
  // 版本列表拉不到时还能装详情里给出的最新版本；但来自指定版本的订阅链接时，版本未就绪或不在列表中绝不静默回退到最新版
  const fallback = detail.latest_version === null ? [] : [detail.latest_version];
  const choices = list === null ? fallback : list;
  const effectivePin = pinned !== null ? pinned : subscribe === null ? null : subscribe.versionId;
  const pinnedVersion = effectivePin === null ? undefined : choices.find((v) => v.version_id === effectivePin);
  const waitingSubscribed = pinned === null && subscribe !== null && subscribe.versionId !== null;
  const subscribedVersionLoading = waitingSubscribed && pinnedVersion === undefined && versions.status === "loading";
  const subscribedVersionMissing = waitingSubscribed && pinnedVersion === undefined && versions.status !== "loading";
  const version = pinnedVersion !== undefined ? pinnedVersion : waitingSubscribed ? null : defaultPackVersion(choices);

  const summary = useModpackSummary(detail.platform, detail.project_id, version === null ? null : version.version_id);
  const releases = manifest.status === "ready" ? manifest.data.versions.map((v) => v.id) : null;
  const facts = packFacts(version, summary.status === "ready" ? summary.data : null, releases);
  // 清单在读：Mod 数与下载量各占一行骨架，读到后在同一行换上文字，下面的内存与固定行不被推下去
  const listedFacts: PackFacts = summary.status === "loading" && version !== null ? { ...facts, pending: true } : facts;
  const bundledJars = summary.status === "ready" ? summary.data.bundled_jars : [];
  // 提交的是去掉首尾空格的名字，校验也按它：否则前面多个空格就躲过重名检查，末尾多个空格又被当成 Windows 不允许的名字
  const nameError = instanceNameError(name.trim(), existing);
  const fromPack = instancesFromPack(origins, instances);

  // 装出新实例之后只订阅它的导入任务：进度随这个任务变，别的任务的进度不让面板重渲染
  const task = useLauncherSelector((s) => (createdId === null ? null : importTask(s.tasks, createdId)));
  // 侧栏有没有它看派生出的固定列表：占位项是否排进侧栏按入队那一刻有没有空位定，之后腾出空位也不补进来。
  // 不能按眼下的固定个数推：占位项自己就占着一格，入队时只剩一格的会被说成没排进去
  const inSidebar = useLauncherSelector((s) => createdId !== null && s.sidebarPins.includes(createdId));
  const created = createdId === null ? undefined : findInstance({ instances }, createdId);
  const progress: Progress | null = (() => {
    if (createdId === null) return null;
    if (task === null) return created !== undefined && created.status !== "installing" ? { kind: "ready" } : { kind: "queued" };
    switch (task.status) {
      case "queued":
        return { kind: "queued" };
      case "running":
        return { kind: "downloading", progress: task.progress, paused: false };
      // 暂停在下载任务页与快览里操作，这里与那几处说法、色调一致
      case "paused":
        return { kind: "downloading", progress: task.progress, paused: true };
      case "done":
        // 任务完成后还要写封面、固定、重扫实例，实例就绪才算装好
        return created !== undefined && created.status === "ready" ? { kind: "ready" } : { kind: "downloading", progress: 1, paused: false };
      case "cancelled":
        return { kind: "cancelled", started: task.startedAt !== null };
      case "failed":
        if (task.error === null) throw new Error(`导入任务 ${task.id} 失败却没有错误记录`);
        return {
          kind: "failed",
          reason: taskFailureReason(task.error),
          taskId: task.id,
          blocked: task.error.blocked_files === undefined ? null : task.error.blocked_files,
          repeats: retryRepeatsReason(task) !== null,
          retryBlocked: retryBlockedReason(task, gameDir, movingKeys(instances)),
          hashMismatch: task.error.code === PACK_HASH_MISMATCH,
        };
    }
  })();

  const install = async () => {
    if (!online) {
      actions.toast("warning", SEARCH_COPY.offlineInstall, SEARCH_COPY.offlineInstallBody);
      return;
    }
    if (version === null || facts.mcVersion === null) throw new Error("没有可装的整合包版本时安装按钮应当禁用");
    const mc = facts.mcVersion;
    const loaderVersion = summary.status === "ready" && summary.data.loader !== null ? summary.data.loader.version : null;
    const subscribeSpec =
      subscribe === null
        ? {}
        : {
            expectedPackHash:
              subscribe.packHash !== null && (subscribe.versionId === null || version.version_id === subscribe.versionId)
                ? subscribe.packHash
                : null,
          };
    setSubmitting(true);
    const result = await run(
      () =>
        actions.installModpack({
          source: { kind: "platform", platform: detail.platform, project_id: detail.project_id, version_id: version.version_id },
          name: name.trim(),
          cover: cover.block,
          packName: detail.title,
          packVersion: version.version_number,
          modCount: facts.modCount,
          mcVersion: mc,
          loader: facts.loader,
          loaderVersion,
          excludedOptional: [],
          followAfter: autoUpdate ? "auto" : null,
          ...subscribeSpec,
        }),
      ACTION_ERROR.importModpack,
    );
    setSubmitting(false);
    if (result.ok) setCreatedId(result.value);
  };

  // 与安装同一个口径：断网时重试必然又失败一次，白白多出一次尝试
  const retry = (taskId: string) => {
    if (!online) {
      actions.toast("warning", SEARCH_COPY.offlineInstall, SEARCH_COPY.offlineInstallBody);
      return;
    }
    void run(() => actions.retryTask(taskId), ACTION_ERROR.install);
  };

  const openInstance = () => {
    if (createdId === null) throw new Error("还没有新实例");
    onClose();
    nav.go({ page: "instance", id: createdId, tab: "overview" });
  };

  const installDisabled =
    version === null ||
    facts.mcVersion === null ||
    nameError !== null ||
    showingPrevious ||
    hashMismatchBlocked ||
    subscribedVersionLoading ||
    subscribedVersionMissing;
  const failedBlocked = progress !== null && progress.kind === "failed" ? progress.blocked : null;
  // 原样重试必然同样失败时出路只有改了再装（如换一个实例名）：表单与取消后一样放开，不让玩家关掉面板重开才改得了
  const editable = progress === null || progress.kind === "cancelled" || (progress.kind === "failed" && progress.repeats);
  // 开始安装后版本选择已经收起，这些提醒都管不到这次安装了；进度态自己的说明块是这一步唯一的一条
  const subscribedState = subscribedVersionMissing ? "missing" : subscribedVersionLoading ? "loading" : null;
  const notices =
    progress === null
      ? packNotices(detail, versions, summary, restrictedDownloads, version !== null && facts.mcVersion === null, subscribedState, fromPack, (files) => setBlocked({ open: true, files, taskId: null }))
      : [];
  const footer = (
    <>
      <span className={styles.footNote}>{packFootNote(facts)}</span>
      {editable ? (
        <>
          <Button variant="ghost" onClick={onClose}>
            {MODPACK_COPY.cancel}
          </Button>
          <Button variant="primary" icon="download" disabled={installDisabled} loading={submitting} onClick={() => void install()}>
            {progress === null ? MODPACK_COPY.install : MODPACK_COPY.reinstall}
          </Button>
        </>
      ) : progress.kind === "failed" ? (
        <>
          <Button variant="ghost" onClick={onClose}>
            {MODPACK_COPY.close}
          </Button>
          {failedBlocked === null ? (
            // 状态层会拒绝的重试置灰并说明，与任务行同一口径（见 retryBlockedReason）；有出路的写在上面的失败原因里
            <Button variant="primary" icon="refresh" disabledReason={progress.retryBlocked === null ? undefined : progress.retryBlocked} onClick={() => retry(progress.taskId)}>
              {MODPACK_COPY.retry}
            </Button>
          ) : (
            <Button
              variant="primary"
              icon="download"
              disabledReason={progress.retryBlocked === null ? undefined : progress.retryBlocked}
              onClick={() => setBlocked({ open: true, files: failedBlocked, taskId: progress.taskId })}
            >
              {MODPACK_COPY.viewBlocked}
            </Button>
          )}
        </>
      ) : (
        <>
          <Button variant="ghost" onClick={onClose}>
            {MODPACK_COPY.close}
          </Button>
          <Button variant="primary" iconRight="arrow-right" onClick={openInstance}>
            {MODPACK_COPY.viewInstance}
          </Button>
        </>
      )}
    </>
  );

  const versionRow =
    progress !== null ? null : (
      <Select<string>
        size="sm"
        block
        ariaLabel={MODPACK_COPY.version}
        value={version === null ? null : version.version_id}
        options={versionOptions(choices).map((o) => {
          const v = choices.find((c) => c.version_id === o.value);
          if (v === undefined) throw new Error(`版本 ${o.value} 不在列表里`);
          const mc = sortGameVersions(v.game_versions, releases)[0];
          return { ...o, hint: MODPACK_COPY.versionHint(mc === undefined ? null : mc) };
        })}
        onChange={(id) => onPin(id)}
        disabled={choices.length === 0 || subscribedVersionLoading}
      />
    );

  return (
    <Inset as="aside">
      <div ref={panelReflow} className={styles.panel}>
        <div className={styles.panelHead}>
          <h3 className={styles.panelTitle}>{createdId === null ? MODPACK_COPY.title : MODPACK_COPY.createdTitle}</h3>
          <span className={styles.panelHint}>{MODPACK_COPY.hint}</span>
        </div>
        <PackForm
          seed={detail.project_id}
          name={name}
          onName={setName}
          nameError={nameError}
          cover={cover}
          onCover={setCover}
          version={versionRow}
          facts={listedFacts}
          readOnly={!editable}
        />
        {/* 清单事实的一部分，摘要读到才有：不随开始安装收起，也不与安装前的提醒争第一条说明块 */}
        <Appear>
          {bundledJars.length > 0 && (
            <WarnNote
              key="bundled-jars"
              action={
                <Button size="sm" variant="ghost" onClick={() => setJarList({ open: true, jars: bundledJars })}>
                  {MODPACK_COPY.viewBundledJars}
                </Button>
              }
            >
              {MODPACK_COPY.bundledJars(bundledJars.length)}
            </WarnNote>
          )}
        </Appear>
        {jarList !== null && (
          <Modal
            open={jarList.open}
            onClose={() => setJarList({ ...jarList, open: false })}
            title={IMPORT_COPY.bundledJarsTitle(jarList.jars.length)}
            subtitle={IMPORT_COPY.bundledJarsNote}
            icon="archive"
            size="md"
            footer={
              <Button variant="secondary" onClick={() => setJarList({ ...jarList, open: false })}>
                {MODPACK_COPY.close}
              </Button>
            }
          >
            <BundledJarList jars={jarList.jars} />
          </Modal>
        )}
        {/* 提交时才生效的选项，与名称、封面同样随开始安装收起，取消后回来 */}
        <Appear>
          {editable && (
            <div key="auto-update" className={styles.optionBlock}>
              <Checkbox checked={autoUpdate} onChange={setAutoUpdate} label={MODPACK_COPY.autoUpdate} />
              <span className={styles.panelHint}>{MODPACK_COPY.autoUpdateHint}</span>
            </div>
          )}
        </Appear>
        <PanelNotices notices={notices} />
        <Appear>
          {progress === null && versions.status === "ready" && versions.data.truncated && (
            <span key="truncated" className={styles.panelHint}>
              {DETAIL_COPY.versionsTruncated}
            </span>
          )}
        </Appear>

        {/* 进度、装好、取消、失败各是一块，换态时旧块原地淡出、新块淡入；排队与下载是同一块，只换文字与进度 */}
        <Appear>
          {progress !== null && (progress.kind === "queued" || progress.kind === "downloading") && (
            <div key="progress" className={styles.progress}>
              <span className={styles.panelHint}>{progress.kind === "queued" ? MODPACK_COPY.queued : <DownloadingLine progress={progress.progress} track={task === null ? undefined : progressTrack(task)} paused={progress.paused} />}</span>
              {/* 排队是静态的空轨道，开跑后从 0 走起；同一个任务只增不减 */}
              <ProgressBar
                value={progress.kind === "queued" ? 0 : progress.progress}
                tone={progress.kind === "queued" ? "muted" : progress.paused ? "warn" : "info"}
                track={task === null ? undefined : progressTrack(task)}
                label={MODPACK_COPY.title}
              />
              <span className={styles.panelHint}>{inSidebar ? MODPACK_COPY.background : MODPACK_COPY.backgroundUnpinned}</span>
            </div>
          )}
          {progress !== null && progress.kind === "ready" && createdId !== null && created !== undefined && (
            <div key="ready" className={styles.result}>
              <Callout tone="ok">{MODPACK_COPY.ready(createdId)}</Callout>
              <CreatedLaunch instanceId={createdId} />
            </div>
          )}
          {progress !== null && progress.kind === "cancelled" && (
            <Callout key="cancelled" tone="info" fullText>
              {modpackCancelledText(progress.started)}
            </Callout>
          )}
          {progress !== null && progress.kind === "failed" && (
            <Callout key="failed" tone="danger" fullText>
              {progress.hashMismatch ? (
                <>
                  <span className={styles.errorTitle}>{PACK_LINK_COPY.hashMismatchTitle}</span>
                  <span className={styles.errorText}>{PACK_LINK_COPY.hashMismatchBody}</span>
                </>
              ) : (
                MODPACK_COPY.failed(progress.reason)
              )}
            </Callout>
          )}
        </Appear>
        {blocked !== null && (
          <BlockedFilesModal
            open={blocked.open}
            files={blocked.files}
            origin={blocked.taskId === null ? "import" : "failed"}
            onClose={() => setBlocked({ ...blocked, open: false })}
            onAllFound={() => {
              setBlocked({ ...blocked, open: false });
              if (blocked.taskId !== null) retry(blocked.taskId);
            }}
          />
        )}

        {footerHost !== null && createPortal(footer, footerHost)}
      </div>
    </Inset>
  );
}
