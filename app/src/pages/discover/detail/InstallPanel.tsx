// 普通资源（Mod、资源包、光影、数据包）的安装面板：版本选择、目标实例矩阵、前置预览与确认。
// 判定由后端落位矩阵给出，本机才知道的条件（实例状态、存档、Iris / OptiFine）在 verdict.ts 里叠加。
// 底栏渲染进弹窗页脚（footerHost），面板与底栏共用同一份勾选状态。

import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ACTION_ERROR, LOADER_NAME } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { formatBytes } from "../../../domain/format";
import { gameVersionsFromManifest } from "../../../domain/game-versions";
import { locksOf } from "../../../domain/instance-locks";
import { InstanceAvatar } from "../../../launch/InstanceAvatar";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useReflow } from "../../../lib/reflow";
import { cx } from "../../../lib/util";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { errorText } from "../../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { useManifest } from "../../../state/queries/catalog";
import {
  useInstallPlan,
  useInstanceMatches,
  type InstallableResourceType,
  type InstallPlan,
  type InstanceMatch,
  type ModVersionInfo,
  type ModVersionList,
  type OptionalDependency,
  type PlannedItem,
  type ProjectDetail,
} from "../../../state/queries/discover";
import type { ResourceResult } from "../../../state/resource";
import type { InstallResourceSpec } from "../../../state/store";
import { activeSessions } from "../../../state/selectors";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Inset } from "../../../ui/Inset";
import { LabelSlot } from "../../../ui/LabelSlot";
import { List, ListRow } from "../../../ui/ListRow";
import { Loadable } from "../../../ui/Loadable";
import { SearchInput } from "../../../ui/SearchInput";
import { Select, type SelectOption } from "../../../ui/Select";
import { Tag } from "../../../ui/Tag";
import { Tooltip } from "../../../ui/Tooltip";
import { BLOCKED_COPY, DETAIL_COPY, INSTALL_COPY, noneSuitsText, SEARCH_COPY } from "../copy";
import { usePickFolder } from "../platform";
import { PROBE_CONCURRENCY, probeWindow, useCollected, WorldsProbe, worldsProgress } from "../probes";
import {
  dataPackLabel,
  defaultPick,
  defaultWorlds,
  effectiveSelection,
  primaryLabel,
  sortTargets,
  sumPlans,
  targetVerdict,
  VERDICT_TONE,
  worldLabel,
  worldSelectable,
  type PlanSummary,
  type ShaderLoaderState,
  type TargetRow,
  type WorldPlan,
  type WorldsState,
} from "../verdict";
import { homeForMod, suitsInstance } from "../versions";
import styles from "./detail.module.css";
import { useKept } from "./kept";
import { PanelNotices, type PanelNotice } from "./PanelNotices";

/** Iris Shaders 在 Modrinth 上的工程 id：Fabric / Quilt 实例加载光影要它。 */
export const IRIS_PROJECT_ID = "YL57xq9U";

/** 实例超过这么多个时目标列表上方出现筛选框。 */
const TARGET_FILTER_THRESHOLD = 8;

/** 详情页的资源类型到可装进实例的类型；整合包走另一个面板。 */
export function installableType(detail: ProjectDetail): InstallableResourceType {
  switch (detail.resource_type) {
    case "mod":
    case "resource_pack":
    case "shader":
    case "data_pack":
    case "world":
      return detail.resource_type;
    case "modpack":
    case "plugin":
      throw new Error(`${detail.resource_type} 不能作为单个资源安装到实例`);
  }
}

function channelTag(version: ModVersionInfo) {
  if (version.release_channel === "beta") return DETAIL_COPY.beta;
  if (version.release_channel === "alpha") return DETAIL_COPY.alpha;
  return null;
}

export function versionOptions(versions: readonly ModVersionInfo[]): SelectOption<string>[] {
  return versions.map((v) => {
    const channel = channelTag(v);
    return { value: v.version_id, label: channel === null ? v.version_number : `${v.version_number} · ${channel}`, hint: v.name };
  });
}

const AUTO = "auto";

/** 没有勾选可选前置时给出的同一份空集合。 */
const NO_OPTIONAL: readonly string[] = [];

/** 一个实例上勾选的可选前置，连同勾选时这个实例要装的版本：换了版本（含换来源）这份就不再作数。 */
interface OptionalPick {
  versionId: string;
  ids: readonly string[];
}

/**
 * 主按钮的文案：按最长的「安装到 n 个实例」（n 取实例总数）占宽，勾选数变化、换成「更新」时按钮不变宽，不挤动左边的「取消」。
 * 详情还没到时底栏的占位用同一份，到达时按钮宽度不变。勾选数与总数位数相同时（勾 10 个、共 11 个）同宽，靠文案槽的等宽数字。
 * 数据包按存档计数，worldCount 是可勾选的存档总数，按「安装到 n 个存档」占宽。
 */
export function InstallLabel({ current, instanceCount, worldCount }: { current: string; instanceCount: number; worldCount?: number }) {
  const widest =
    worldCount !== undefined ? (worldCount > 1 ? INSTALL_COPY.installManyWorlds(worldCount) : INSTALL_COPY.install) : instanceCount > 1 ? INSTALL_COPY.installMany(instanceCount) : INSTALL_COPY.install;
  return <LabelSlot current={current} options={[current, widest]} />;
}

interface IrisReport {
  status: "loading" | "ready" | "error";
  rows: readonly InstanceMatch[];
  error: Error | null;
  reload: () => void;
}

/** Iris 对全部实例的落位矩阵：判断光影目标有没有能加载光影的东西、能不能顺带装上 Iris。 */
function IrisProbe({ onReport }: { onReport: (report: IrisReport) => void }) {
  const iris = useInstanceMatches("modrinth", IRIS_PROJECT_ID, "mod", null);
  const { status, reload } = iris;
  const rows = iris.status === "ready" ? iris.data : null;
  const error = iris.status === "error" ? iris.error : null;
  useEffect(() => {
    onReport({ status, rows: rows === null ? [] : rows, error, reload });
  }, [status, rows, error, reload, onReport]);
  return null;
}

/** 按上一次显示的顺序排；上一次没有的行（新来的实例）按 sorted 里的先后接在后面。 */
function holdOrder(sorted: readonly TargetRow[], previous: readonly string[]): TargetRow[] {
  const rank = new Map(previous.map((id, i) => [id, i]));
  const rankOf = (row: TargetRow): number => {
    const at = rank.get(row.instance.id);
    if (at === undefined) throw new Error(`实例 ${row.instance.id} 不在上一次显示的顺序里`);
    return at;
  };
  const known = sorted.filter((row) => rank.has(row.instance.id)).sort((a, b) => rankOf(a) - rankOf(b));
  return [...known, ...sorted.filter((row) => !rank.has(row.instance.id))];
}

function instanceMeta(inst: InstanceSummary): string {
  const mc = inst.mcVersion === null ? "" : inst.mcVersion;
  return [mc, LOADER_NAME[inst.loader]].filter((s) => s !== "").join(" · ");
}

export interface InstallPanelProps {
  detail: ProjectDetail;
  versions: ResourceResult<ModVersionList>;
  /** 选定的版本；null 为「自动」。 */
  pinned: string | null;
  onPin: (versionId: string | null) => void;
  fitInstance: string | null;
  online: boolean;
  /** 合并卡切换来源、新平台的详情还没到或没取到：detail 是上一个平台的，不能安装。 */
  showingPrevious: boolean;
  footerHost: HTMLElement | null;
  onClose: () => void;
}

export function InstallPanel({ detail, versions, pinned, onPin, fitInstance, online, showingPrevious, footerHost, onClose }: InstallPanelProps) {
  const instances = useLauncherSelector((s) => s.instances);
  const instancesRead = useLauncherSelector((s) => s.status.instances.kind === "ready");
  const selectedInstanceId = useLauncherSelector((s) => s.selectedInstanceId);
  const playing = useLauncherSelector((s) => activeSessions(s).map((session) => session.instanceId), shallowArrayEqual);
  // 设置还没读到时按关着算：与没有这个设置时一样，作者不允许的就拦着
  const restrictedDownloads = useLauncherSelector((s) => s.settings !== null && s.settings.downloadRestrictedCurseforgeFiles);
  const actions = useLauncherActions();
  const run = useRunner();
  const shell = useShell();
  const pickFolder = usePickFolder();
  const type = installableType(detail);
  // 打开了自动下载受限的 CurseForge 文件时后端会按拼出的地址先试着下，下不到才以 distribution_blocked 失败并给出清单，前端不再先拦
  const blockedByAuthor = !detail.distribution_allowed && !restrictedDownloads;
  const matches = useInstanceMatches(detail.platform, detail.project_id, type, pinned);
  const manifest = useManifest();
  const [worlds, reportWorlds] = useCollected<WorldsState>();
  const [iris, setIris] = useState<IrisReport | null>(null);
  const [picked, setPicked] = useState<ReadonlySet<string> | null>(null);
  const [filter, setFilter] = useState("");
  // 玩家在各实例下改过的存档勾选（文件夹名）；没改过的实例按 defaultWorlds 勾
  const [worldChoice, setWorldChoice] = useState<ReadonlyMap<string, ReadonlySet<string>>>(() => new Map());
  const [optionalPicks, setOptionalPicks] = useState<ReadonlyMap<string, OptionalPick>>(() => new Map());
  const [withIris, setWithIris] = useState(true);
  const [withConnector, setWithConnector] = useState(false);
  const [plans, reportPlan] = useCollected<PlanSummary>();
  const [submitting, setSubmitting] = useState(false);
  const panelReflow = useReflow<HTMLDivElement>();
  const previewReflow = useReflow<HTMLDivElement>();

  const matchRows = matches.status === "ready" ? matches.data : null;
  // 换版本、换来源后新矩阵到达前，判定沿用上一份：目标行不全变回「正在判断」再重排，勾选与预览也不先塌再长。
  // 旧判定给的是上一个版本，这段时间不能安装；等得久了目标列表与预览淡下去。默认勾选与补取只认新到的矩阵
  const shownMatches = useKept(matches);
  const matchesStale = shownMatches.stale;
  const staleGate = useLoadingGate(matchesStale);
  const dim = matchesStale && staleGate.view === "skeleton";

  // 矩阵是打开详情时的实例快照：之后新装好的实例不在里面，按实例集合重取一次
  const readyIds = instances.filter((i) => i.status === "ready").map((i) => i.id);
  const missing = matchRows === null ? [] : readyIds.filter((id) => !matchRows.some((m) => m.version_id === id));
  const missingKey = missing.join("\u0000");
  const [reloadedFor, setReloadedFor] = useState("");
  useEffect(() => {
    if (missingKey === "" || reloadedFor === missingKey) return;
    setReloadedFor(missingKey);
    matches.reload();
  }, [missingKey, reloadedFor, matches]);
  // 重取过仍缺的实例矩阵不认它，不再等：否则默认勾选永远落不下来
  const covered = missingKey === "" || (reloadedFor === missingKey && !matches.refreshing);

  const irisRows = iris === null ? null : iris.status === "ready" ? iris.rows : null;
  // 光影自己的矩阵按 mod_id 认出实例能不能加载光影（Forge 上是 Oculus，不是 Iris 项目），矩阵还没覆盖到这个实例时未知
  const shaderLoaderOf = (inst: InstanceSummary): ShaderLoaderState => {
    const match = matchOf(inst.id);
    if (match === null) return null;
    if (match.shader_loader === null) throw new Error(`光影的落位矩阵没有给出实例 ${inst.id} 能否加载光影`);
    return match.shader_loader;
  };
  const irisInstallable = (inst: InstanceSummary): ModVersionInfo | null => {
    if (irisRows === null || (inst.loader !== "fabric" && inst.loader !== "quilt")) return null;
    const row = irisRows.find((r) => r.version_id === inst.id);
    if (row === undefined || row.state === "installed" || row.state === "incompatible") return null;
    return row.best_version;
  };

  const matchOf = (id: string): InstanceMatch | null => {
    if (shownMatches.data === null) return null;
    const found = shownMatches.data.find((m) => m.version_id === id);
    return found === undefined ? null : found;
  };
  // 探针还没回报的实例按「读取中」算
  const worldsOf = (id: string): WorldsState => {
    const found = worlds.get(id);
    return found === undefined ? { status: "loading" } : found;
  };

  const sorted = sortTargets(
    instances.map((instance) => ({
      instance,
      verdict: targetVerdict({
        instance,
        match: matchOf(instance.id),
        resourceType: type,
        worlds: type === "data_pack" ? worldsOf(instance.id) : undefined,
        shaderLoader: type === "shader" ? shaderLoaderOf(instance) : undefined,
        running: locksOf(instance, playing.includes(instance.id)).mods === "running",
        bridging: withConnector,
      }),
    })),
  );
  // 按不勾时的判定决定出不出现，勾上后它自己不跟着消失。实例里已经启用着 Connector 的行不勾也按桥接判，不算在内
  const connectorOffered =
    type === "mod" &&
    instances.some((instance) => {
      const match = matchOf(instance.id);
      if (match === null || match.bridge === null || match.bridge.connector_installed) return false;
      return targetVerdict({ instance, match, resourceType: type, bridging: false }).kind === "incompatible";
    });
  // 经桥接的行在预览里怎么说明要看实例里有没有 Connector，判定只带出了要装的版本
  const connectorInstalledOf = (row: TargetRow): boolean | null => {
    if (!row.verdict.bridged) return null;
    const match = matchOf(row.instance.id);
    if (match === null || match.bridge === null) throw new Error(`实例 ${row.instance.id} 判为经 Connector 安装，落位矩阵却没有可桥接的版本`);
    return match.bridge.connector_installed;
  };
  const worldsRead = type !== "data_pack" || instances.every((i) => i.status !== "ready" || worldsOf(i.id).status !== "loading");
  // 数据包的存档是两个两个陆续读回来的，每回来一个，那一行的判定就变一次：照判定排序的话行一轮轮换位，
  // 可见的那段跟着一轮轮滑，正要勾的那一行也会从指针下面挪走。全部读完之前按上一次显示的顺序排，判定与标签原地换，
  // 读完后按判定整批排一次
  const shownOrder = useRef<readonly string[]>([]);
  const rows: TargetRow[] = worldsRead ? sorted : holdOrder(sorted, shownOrder.current);
  useEffect(() => {
    shownOrder.current = rows.map((r) => r.instance.id);
  });

  // 默认勾选只做一次，且要等判定落定：实例列表读到、矩阵到了并覆盖全部就绪实例、数据包的存档读完、光影的 Iris 情况查完。
  // 看过的资源矩阵留在缓存里，新建实例后再打开时先拿到的是旧矩阵，这时落定新实例就永远勾不上了
  const settled = instancesRead && matchRows !== null && covered && worldsRead && (type !== "shader" || (iris !== null && iris.status !== "loading"));
  useEffect(() => {
    if (picked === null && settled) setPicked(new Set(defaultPick(rows, fitInstance, selectedInstanceId)));
  }, [picked, settled, rows, fitInstance, selectedInstanceId]);

  const selectedRows = effectiveSelection(rows, picked === null ? new Set() : picked);
  const installableCount = rows.filter((r) => r.verdict.selectable).length;
  // 从这里新建的实例：装好之前已经记在勾选里，矩阵覆盖到它、判定为可安装后自动勾上
  const awaited = rows.find((r) => picked !== null && picked.has(r.instance.id) && matchOf(r.instance.id) === null && r.instance.status !== "broken");

  // 装得了这个 Mod 的新实例该怎么选。换来源期间版本列表沿用上一份，提醒不先撤下再出现
  const keptVersions = useKept(versions).data;
  const candidates = keptVersions === null ? [] : keptVersions.versions.filter((v) => pinned === null || v.version_id === pinned);
  const current = instances.find((i) => i.id === (fitInstance !== null ? fitInstance : selectedInstanceId));
  const games = useMemo(() => (manifest.status === "ready" ? gameVersionsFromManifest(manifest.data) : []), [manifest]);
  const home = type === "mod" ? homeForMod(candidates, games, current === undefined ? null : current.mcVersion) : null;
  const createInstance = () =>
    shell.openCreateInstance(home === null ? undefined : { ...home, onCreated: (id) => setPicked((prev) => new Set([...(prev === null ? [] : prev), id])) });
  // 现有实例没有一个装得了它：不兼容或已损坏的算；安装、移动、复制中的只看游戏版本与加载器，忙完装得了的不算。已经装着它的不算
  const noneSuits =
    shownMatches.data !== null &&
    rows.length > 0 &&
    rows.every(
      ({ instance, verdict }) =>
        verdict.kind === "incompatible" || instance.status === "broken" || (verdict.kind === "unavailable" && !candidates.some((v) => suitsInstance(v, instance, type))),
    );
  const toggle = (id: string) =>
    setPicked((prev) => {
      const next = new Set(prev === null ? [] : prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const plansOf = (row: TargetRow): readonly WorldPlan[] => {
    if (row.verdict.worlds === null) throw new Error(`已勾选的实例 ${row.instance.id} 没有可装的存档`);
    return row.verdict.worlds;
  };
  const chosenWorlds = (row: TargetRow): ReadonlySet<string> => {
    const chosen = worldChoice.get(row.instance.id);
    return chosen !== undefined ? chosen : new Set(defaultWorlds(plansOf(row)));
  };
  // 勾着、此刻仍能装的存档；判定变化后不能再装的自动去掉，与实例的勾选同一口径
  const picksOf = (row: TargetRow): WorldPlan[] => {
    const chosen = chosenWorlds(row);
    return plansOf(row).filter((p) => worldSelectable(p) && chosen.has(p.world.dir_name));
  };
  const toggleWorld = (row: TargetRow, dir: string) => {
    const next = new Set(chosenWorlds(row));
    if (next.has(dir)) next.delete(dir);
    else next.add(dir);
    setWorldChoice((prev) => new Map(prev).set(row.instance.id, next));
  };
  // 数据包的实例勾着却一个存档都没勾时不装进去，预览与底栏都不算它
  const selected = type === "data_pack" ? selectedRows.filter((r) => picksOf(r).length > 0) : selectedRows;
  const worldPicks = type === "data_pack" ? selected.flatMap(picksOf) : [];

  // 勾选只对记下时这一行要装的那个版本作数：换版本、换来源后上一份自然作废，不必另行清理
  const pickedOptional = (row: TargetRow): readonly string[] => {
    const pick = optionalPicks.get(row.instance.id);
    const version = row.verdict.version;
    if (pick === undefined || version === null || pick.versionId !== version.version_id || pick.ids.length === 0) return NO_OPTIONAL;
    return pick.ids;
  };
  const toggleOptional = (row: TargetRow, projectId: string, next: boolean) => {
    const version = row.verdict.version;
    if (version === null) throw new Error(`实例 ${row.instance.id} 没有要装的版本，不能勾选可选前置`);
    setOptionalPicks((prev) => {
      const pick = prev.get(row.instance.id);
      const rest = pick === undefined || pick.versionId !== version.version_id ? [] : pick.ids.filter((id) => id !== projectId);
      return new Map(prev).set(row.instance.id, { versionId: version.version_id, ids: next ? [...rest, projectId] : rest });
    });
  };

  const irisTargets = type === "shader" && withIris ? selected.filter((r) => r.verdict.kind === "maybe" && shaderLoaderOf(r.instance) === false && irisInstallable(r.instance) !== null) : [];
  const irisOffered = type === "shader" && selected.some((r) => shaderLoaderOf(r.instance) === false && irisInstallable(r.instance) !== null);
  const coveredByIris = new Set(irisTargets.map((r) => r.instance.id));

  const visibleRows = rows.length > TARGET_FILTER_THRESHOLD && filter.trim() !== "" ? rows.filter((r) => r.instance.name.toLowerCase().includes(filter.trim().toLowerCase())) : rows;
  const total = sumPlans(
    selected.map((r) => {
      const plan = plans.get(r.instance.id);
      return plan === undefined ? null : plan;
    }),
  );

  const confirm = async () => {
    if (!online) {
      actions.toast("warning", SEARCH_COPY.offlineInstall, SEARCH_COPY.offlineInstallBody);
      return;
    }
    const targets = selected.flatMap((r): InstallResourceSpec["targets"] => {
      const version = r.verdict.version;
      if (version === null) throw new Error(`已勾选的实例 ${r.instance.id} 没有要装的版本`);
      // 数据包每个勾着的存档各装一份
      if (type === "data_pack") return picksOf(r).map((p) => ({ instanceId: r.instance.id, fileVersionId: version.version_id, world: p.world.dir_name, optional: NO_OPTIONAL }));
      return [{ instanceId: r.instance.id, fileVersionId: version.version_id, world: null, optional: type === "mod" ? pickedOptional(r) : NO_OPTIONAL }];
    });
    const irisSpec = irisTargets.map((r) => {
      const v = irisInstallable(r.instance);
      if (v === null) throw new Error(`实例 ${r.instance.id} 没有可装的 Iris 版本`);
      return { instanceId: r.instance.id, fileVersionId: v.version_id, world: null, optional: NO_OPTIONAL };
    });
    setSubmitting(true);
    const result = await run(async () => {
      await actions.installResource({ resourceType: type, platform: detail.platform, projectId: detail.project_id, name: detail.title, targets });
      if (irisSpec.length > 0) {
        await actions.installResource({ resourceType: "mod", platform: "modrinth", projectId: IRIS_PROJECT_ID, name: INSTALL_COPY.irisName, targets: irisSpec });
      }
    }, ACTION_ERROR.install);
    setSubmitting(false);
    if (result.ok) onClose();
  };

  // 另存只存选定的那一个版本；作者不允许启动器下载时与安装同样拦着，提醒里已经给出网页
  const saveReason = pinned === null ? INSTALL_COPY.saveAsNeedsVersion : blockedByAuthor ? INSTALL_COPY.blocked : null;
  const saveAs = (fileVersionId: string) => {
    if (!online) {
      actions.toast("warning", SEARCH_COPY.offlineInstall, INSTALL_COPY.saveAsOffline);
      return;
    }
    void run(async () => {
      const folder = await pickFolder(await actions.downloadsFolder(), INSTALL_COPY.saveAsTitle);
      if (folder === null) return;
      await actions.saveResourceFile({ resourceType: type, platform: detail.platform, projectId: detail.project_id, fileVersionId, name: detail.title, folder });
    }, ACTION_ERROR.install);
  };

  const versionSelect: SelectOption<string>[] = [
    { value: AUTO, label: INSTALL_COPY.versionAuto, hint: INSTALL_COPY.versionAutoHint },
    ...(versions.status === "ready" ? versionOptions(versions.data.versions) : []),
  ];

  const pageUrl = detail.page_url;
  const openWeb = pageUrl === null ? null : { label: INSTALL_COPY.openWeb, run: () => void run(() => actions.openExternal(pageUrl), BLOCKED_COPY.openFailed) };
  // 重的在前：判断失败时不知道能装进哪些实例，手动下载挡着安装，Iris 只影响光影的判断；
  // 会先试着直接下载的说明不挡安装，排在它们之后；没有实例时列表本来就是空的，没有合适的实例时每一行都写着原因
  const notices: PanelNotice[] = [];
  if (matches.status === "error") {
    notices.push({ key: "matches-failed", tone: "danger", text: INSTALL_COPY.matchesFailed, reason: errorText(matches.error), action: { label: SEARCH_COPY.retry, run: matches.reload } });
  }
  if (blockedByAuthor) {
    notices.push({ key: "blocked", tone: "warn", text: INSTALL_COPY.blocked, reason: null, action: openWeb });
  }
  if (type === "shader" && iris !== null && iris.status === "error" && iris.error !== null) {
    notices.push({ key: "iris-failed", tone: "warn", text: INSTALL_COPY.irisFailed, reason: errorText(iris.error), action: { label: SEARCH_COPY.retry, run: iris.reload } });
  }
  if (!detail.distribution_allowed && restrictedDownloads) {
    notices.push({ key: "restricted", tone: "info", text: INSTALL_COPY.blockedAutoTry, reason: null, action: openWeb });
  }
  if (instances.length === 0) {
    notices.push({ key: "no-instances", tone: "info", text: INSTALL_COPY.noInstances, reason: null, action: { label: INSTALL_COPY.createInstance, run: createInstance } });
  }
  if (noneSuits && home !== null && !blockedByAuthor) {
    notices.push({
      key: "none-suits",
      tone: "info",
      // 复选框勾上后仍没有一个装得了，说明经 Connector 也不行，回到「均不支持」
      text: noneSuitsText(pinned !== null, connectorOffered && !withConnector),
      reason: null,
      action: { label: INSTALL_COPY.createForMod, run: createInstance },
    });
  }
  const footer = (
    <>
      <span className={styles.footNote}>
        {selected.length === 0
          ? awaited !== undefined
            ? INSTALL_COPY.footAwaiting(awaited.instance.name)
            : INSTALL_COPY.footNone
          : total === null
            ? INSTALL_COPY.footCounting(selected.length)
            : INSTALL_COPY.footSelected(selected.length, total.files, total.bytes)}
      </span>
      <Button variant="ghost" onClick={onClose}>
        {INSTALL_COPY.cancel}
      </Button>
      <Button variant="primary" icon="download" disabled={selected.length === 0 || blockedByAuthor || matchesStale || showingPrevious} loading={submitting} onClick={() => void confirm()}>
        {type === "data_pack" ? (
          <InstallLabel current={dataPackLabel(worldPicks)} instanceCount={instances.length} worldCount={rows.reduce((n, r) => n + (r.verdict.worlds === null ? 0 : r.verdict.worlds.filter(worldSelectable).length), 0)} />
        ) : (
          <InstallLabel current={primaryLabel(selected)} instanceCount={instances.length} />
        )}
      </Button>
    </>
  );

  return (
    <Inset as="aside">
      {/* 截断说明、提醒、存档选择、预览这些晚到或随勾选出没的块撑开或收起时，排在后面的从原位置滑过去 */}
      <div ref={panelReflow} className={styles.panel}>
        <div className={styles.panelHead}>
          <h3 className={styles.panelTitle}>{INSTALL_COPY.title}</h3>
          <span className={styles.panelHint}>{installableCount > 0 ? INSTALL_COPY.installable(installableCount) : INSTALL_COPY.noneInstallable}</span>
        </div>

        <div className={styles.versionRow}>
          {/* 版本列表还在读时不能展开：读到时列表在展开着的下拉里从一项撑到满高 */}
          <Select<string>
            size="sm"
            block
            className={styles.versionSelect}
            ariaLabel={INSTALL_COPY.versionLabel}
            value={pinned === null ? AUTO : pinned}
            options={versionSelect}
            onChange={(v) => onPin(v === AUTO ? null : v)}
            disabled={versions.status === "loading"}
          />
          <Button
            size="sm"
            variant="secondary"
            icon="folder-open"
            disabled={versions.status !== "ready" || showingPrevious}
            disabledReason={saveReason === null ? undefined : saveReason}
            onClick={() => {
              if (pinned === null) throw new Error("没有选定版本，「另存为」不应可点");
              saveAs(pinned);
            }}
          >
            {INSTALL_COPY.saveAs}
          </Button>
        </div>
        <Appear>
          {versions.status === "ready" && versions.data.truncated && (
            <span key="truncated" className={styles.panelHint}>
              {DETAIL_COPY.versionsTruncated}
            </span>
          )}
        </Appear>

        {type === "data_pack" &&
          probeWindow(
            instances.filter((i) => i.status === "ready").map((i) => i.id),
            (id) => worldsProgress(worlds.get(id)),
            PROBE_CONCURRENCY,
          ).map((id) => <WorldsProbe key={id} instanceId={id} onReport={reportWorlds} />)}
        {type === "shader" && <IrisProbe onReport={setIris} />}

        <PanelNotices notices={notices} />

        <Appear>
          {connectorOffered && (
            <div key="connector" className={styles.optionBlock}>
              <Checkbox checked={withConnector} onChange={setWithConnector} label={INSTALL_COPY.withConnector} />
              <span className={styles.panelHint}>{INSTALL_COPY.withConnectorHint}</span>
            </div>
          )}
        </Appear>

        {instances.length > 0 && (
          <>
            {rows.length > TARGET_FILTER_THRESHOLD && <SearchInput size="sm" value={filter} onChange={setFilter} placeholder={INSTALL_COPY.filterInstances} aria-label={INSTALL_COPY.filterInstances} />}
            <div className={cx(styles.targets, styles.dimmable)} data-stale={dim || undefined} role="group" aria-label={INSTALL_COPY.targetsLabel} aria-busy={matches.status === "loading" || undefined}>
              {visibleRows.length === 0 ? (
                <span className={styles.panelHint}>{INSTALL_COPY.noMatchedTargets}</span>
              ) : (
                <List variant="inset">
                  {visibleRows.map((row) => (
                    <TargetItem key={row.instance.id} row={row} checked={selectedRows.some((s) => s.instance.id === row.instance.id)} onToggle={() => toggle(row.instance.id)} />
                  ))}
                </List>
              )}
            </div>
            <Appear>
              {type === "data_pack" &&
                selectedRows.map((row) => {
                  const chosen = chosenWorlds(row);
                  return (
                    <div key={row.instance.id} className={styles.worldRow} role="group" aria-label={INSTALL_COPY.worldSelect(row.instance.name)}>
                      <span className={styles.worldLabel}>{row.instance.name}</span>
                      {plansOf(row).map((plan) => (
                        <WorldChoice
                          key={plan.world.dir_name}
                          plan={plan}
                          version={row.verdict.version}
                          checked={worldSelectable(plan) && chosen.has(plan.world.dir_name)}
                          onToggle={() => toggleWorld(row, plan.world.dir_name)}
                        />
                      ))}
                    </div>
                  );
                })}
            </Appear>
          </>
        )}

        <Appear>
          {selected.length > 0 && (
            // 预览里各组的计划陆续到达、组的抬头随勾选数出没时，后面的组与 Iris 勾选从原位置滑过去
            <div key="preview" ref={previewReflow} className={cx(styles.preview, styles.dimmable)} data-stale={dim || undefined}>
              <span className={styles.previewTitle}>{INSTALL_COPY.previewTitle}</span>
              <Appear>
                {selected.map((row) =>
                  type === "mod" ? (
                    <ModPlanGroup
                      key={row.instance.id}
                      row={row}
                      detail={detail}
                      showHead={selected.length > 1}
                      coveredByIris={coveredByIris.has(row.instance.id)}
                      connectorInstalled={connectorInstalledOf(row)}
                      onReport={reportPlan}
                      verdictStale={matchesStale}
                      optional={pickedOptional(row)}
                      onToggleOptional={(projectId, next) => toggleOptional(row, projectId, next)}
                    />
                  ) : (
                    <FilePlanGroup
                      key={row.instance.id}
                      row={row}
                      detail={detail}
                      showHead={selected.length > 1}
                      coveredByIris={coveredByIris.has(row.instance.id)}
                      connectorInstalled={null}
                      onReport={reportPlan}
                      verdictStale={matchesStale}
                      copies={type === "data_pack" ? picksOf(row).length : 1}
                    />
                  ),
                )}
              </Appear>
              <Appear>{irisOffered && <Checkbox key="iris" checked={withIris} onChange={setWithIris} label={INSTALL_COPY.withIris} />}</Appear>
            </div>
          )}
        </Appear>

        {footerHost !== null && createPortal(footer, footerHost)}
      </div>
    </Inset>
  );
}

/** 一个目标实例：复选框是唯一的交互控件；不可选的行淡化，原因写在元信息位（过长时悬停看全文）。 */
function TargetItem({ row, checked, onToggle }: { row: TargetRow; checked: boolean; onToggle: () => void }) {
  const { instance, verdict } = row;
  const label = INSTALL_COPY.verdict[verdict.kind];
  return (
    <ListRow
      className={styles.target}
      title={instance.name}
      meta={
        verdict.reason === null ? (
          instanceMeta(instance)
        ) : (
          <span className={styles.targetReason} data-tone={verdict.kind === "maybe" ? "warn" : undefined} title={verdict.reason}>
            {verdict.reason}
          </span>
        )
      }
      leading={
        <span className={styles.targetLead}>
          <Checkbox
            checked={checked}
            onChange={onToggle}
            disabled={!verdict.selectable}
            ariaLabel={INSTALL_COPY.targetLabel(instance.name, label, verdict.reason)}
          />
          <InstanceAvatar instance={instance} size={32} />
        </span>
      }
      trailing={
        <Tag size="sm" tone={VERDICT_TONE[verdict.kind]}>
          {label}
        </Tag>
      }
      selected={checked}
      inactive={!verdict.selectable}
    />
  );
}

interface PlanGroupProps {
  row: TargetRow;
  detail: ProjectDetail;
  showHead: boolean;
  /** 光影的「一并安装 Iris」覆盖了这个实例的「可能可行」。 */
  coveredByIris: boolean;
  /** 经 Sinytra Connector 安装的行：实例里是否已启用着 Connector；不经桥接的行为 null。 */
  connectorInstalled: boolean | null;
  onReport: (id: string, summary: PlanSummary | null) => void;
  /** 判定沿用上一份矩阵（换版本、换来源后新矩阵还没到）：行上的版本是上一份给的，换来源时属于另一个平台的工程。 */
  verdictStale: boolean;
}

interface ModPlanGroupProps extends PlanGroupProps {
  /** 这个实例上勾选的可选前置（工程标识），随计划请求一起发出。 */
  optional: readonly string[];
  onToggleOptional: (projectId: string, next: boolean) => void;
}

/** 可能可行的实例要提醒的话；不用提醒（判定确定，或光影已一并装 Iris）为 null。 */
function maybeWarning(row: TargetRow, coveredByIris: boolean): string | null {
  if (row.verdict.kind !== "maybe" || coveredByIris || row.verdict.reason === null) return null;
  return INSTALL_COPY.maybeWarn(row.instance.name, row.verdict.reason);
}

/** 组名：勾了不止一个实例时才出现，出没时淡入淡出，组里下面的行从原位置滑过去。 */
function GroupHead({ row, showHead }: { row: TargetRow; showHead: boolean }) {
  return (
    <Appear>
      {showHead && (
        <span key="head" className={styles.previewFor}>
          {INSTALL_COPY.previewGroup(row.instance.name)}
        </span>
      )}
    </Appear>
  );
}

/**
 * 经 Sinytra Connector 安装的行的说明，取代通用的「可能可行」提醒：实例里还没有 Connector 时说清会一并装什么、出了问题找谁，
 * 已有时与「可能可行」同一句。
 */
function bridgeWarning(row: TargetRow, connectorInstalled: boolean): string {
  return connectorInstalled ? INSTALL_COPY.maybeWarn(row.instance.name, INSTALL_COPY.viaConnector) : INSTALL_COPY.connectorNote;
}

/** Forge 1.20.1 上的 Connector 不再更新，出了问题等不来修复。 */
function connectorEnded(inst: InstanceSummary): boolean {
  return inst.loader === "forge" && inst.mcVersion === "1.20.1";
}

/** 可能可行的提醒：勾上或去掉「一并安装 Iris」时出没，淡入淡出。经 Connector 安装的行换成桥接的说明。 */
function MaybeNote({ row, coveredByIris, connectorInstalled }: { row: TargetRow; coveredByIris: boolean; connectorInstalled: boolean | null }) {
  const warning = connectorInstalled === null ? maybeWarning(row, coveredByIris) : bridgeWarning(row, connectorInstalled);
  return (
    <Appear>
      {warning !== null && (
        <Callout key={connectorInstalled === null ? "maybe" : "bridge"} tone="warn" fullText>
          {warning}
          {connectorInstalled !== null && connectorEnded(row.instance) && <span className={styles.errorText}>{INSTALL_COPY.connectorEol}</span>}
        </Callout>
      )}
    </Appear>
  );
}

/** 计划行的名称：平台没给标题时用版本名。 */
function itemName(item: PlannedItem): string {
  return item.title === null ? item.version.name : item.title;
}

/** 计划行右端：待下载的给版本号；已满足的说明跳过，平台上已下架的那一版另行说明，版本号只是卷宗里记的。 */
function planItemNote(item: PlannedItem): string {
  if (item.delisted === true) return INSTALL_COPY.satisfiedDelisted;
  return item.already_satisfied ? INSTALL_COPY.satisfied : item.version.version_number;
}

/**
 * 一个实例的计划：很快算出来的直接出现；慢的先在一行里写「正在计算」，到达后这行淡出、计划各行淡入，
 * 组变高时后面的说明块与组从原位置滑下去。换了版本重算时接着显示上一份计划，不先缩回一行再撑开。
 */
function ModPlanGroup({ row, detail, showHead, coveredByIris, connectorInstalled, onReport, verdictStale, optional, onToggleOptional }: ModPlanGroupProps) {
  const version = row.verdict.version;
  if (version === null) throw new Error(`已勾选的实例 ${row.instance.id} 没有要装的版本`);
  // 判定沿用上一份矩阵时，行上的版本是上一份给的：换来源时它属于另一个平台的工程，和 detail 的平台、工程拼成的请求后端认不出，
  // 只会先闪一下失败。这段时间不发请求，接着显示上一份计划；新矩阵到了再按它给的版本算
  const plan = useInstallPlan(verdictStale ? null : row.instance.id, detail.platform, detail.project_id, version.version_id, optional);
  // 底栏的文件数与大小只认这一版的计划；显示可以先用上一份
  const data = plan.status === "ready" ? plan.data : null;
  const shown = useKept(plan);
  const gate = useLoadingGate(plan.status === "loading" && !shown.stale);
  const reflow = useReflow<HTMLDivElement>();
  const id = row.instance.id;
  useEffect(() => {
    if (data === null) {
      onReport(id, null);
      return;
    }
    const sizes = data.items.filter((item) => !item.already_satisfied).map((item) => item.version.file_size);
    const bytes = sizes.reduce<number | null>((sum, size) => (sum === null || size === null ? null : sum + size), 0);
    onReport(id, { files: sizes.length, bytes });
  }, [data, id, onReport]);
  useEffect(() => () => onReport(id, null), [id, onReport]);

  const items = (planned: InstallPlan) => {
    const titleOf = (projectId: string): string => {
      const owner = planned.items.find((item) => item.version.project_id === projectId);
      if (owner === undefined) return projectId;
      return itemName(owner);
    };
    const declaredOptional = new Map(planned.optional.map((dep) => [dep.project_id, dep]));
    const plannedIds = new Set(planned.items.map((item) => item.version.project_id));
    // 复选框取自勾选集合而不取自计划：新计划到达之前它就已经变了。在计划里时右端照常写版本，不在时留空
    const optionalRow = (dep: OptionalDependency, item: PlannedItem | null) => {
      const name = item === null ? (dep.title === null ? dep.project_id : dep.title) : itemName(item);
      return (
        <div key={dep.project_id} className={styles.previewRow} data-satisfied={(item !== null && item.already_satisfied) || undefined}>
          <span className={styles.previewLead}>
            <Checkbox
              checked={optional.includes(dep.project_id)}
              onChange={(next) => onToggleOptional(dep.project_id, next)}
              ariaLabel={INSTALL_COPY.optionalPick(row.instance.name, name)}
            />
          </span>
          <span className={styles.previewName}>{name}</span>
          <Tooltip content={INSTALL_COPY.optionalOf(titleOf(dep.declared_by))}>
            <Tag size="sm" tone="outline">
              {INSTALL_COPY.optionalTag}
            </Tag>
          </Tooltip>
          <span className={styles.previewVersion}>{item === null ? null : planItemNote(item)}</span>
        </div>
      );
    };
    // 整份列表按工程 id 作 key 放在同一个数组里：勾选前后同一条可选前置是同一个元素，从列表末尾进到计划里时不重挂，焦点不丢
    const rows = [
      ...planned.items.map((item) => {
        const dep = declaredOptional.get(item.version.project_id);
        if (dep !== undefined) return optionalRow(dep, item);
        return (
          <div key={item.version.project_id} className={styles.previewRow} data-satisfied={item.already_satisfied || undefined}>
            <span className={styles.previewLead} aria-hidden="true">
              <span className={styles.previewDot} />
            </span>
            <span className={styles.previewName}>{itemName(item)}</span>
            {item.required_by !== null && (
              <Tooltip content={INSTALL_COPY.requiredBy(titleOf(item.required_by))}>
                <Tag size="sm" tone="outline">
                  {INSTALL_COPY.requiredTag}
                </Tag>
              </Tooltip>
            )}
            <span className={styles.previewVersion}>{planItemNote(item)}</span>
          </div>
        );
      }),
      ...planned.optional.filter((dep) => !plannedIds.has(dep.project_id)).map((dep) => optionalRow(dep, null)),
    ];
    return (
      <>
        {rows}
        {planned.skipped.length > 0 && (
          <Callout tone="warn" fullText>
            <span className={styles.errorTitle}>{INSTALL_COPY.skipped}</span>
            {planned.skipped.map((line, i) => (
              <span key={i} className={styles.errorText}>
                {line}
              </span>
            ))}
          </Callout>
        )}
      </>
    );
  };

  return (
    <div ref={reflow} className={styles.previewGroup}>
      <GroupHead row={row} showHead={showHead} />
      <Loadable view={gate.view} skeleton={<span className={styles.panelHint}>{INSTALL_COPY.planLoading}</span>} contentClassName={styles.planRows}>
        {() => {
          if (shown.data !== null) return items(shown.data);
          if (plan.status !== "error") throw new Error("计划既没到也没报错，却不在加载态");
          return (
            <Callout tone="danger" fullText action={<Button size="sm" variant="ghost" onClick={plan.reload}>{SEARCH_COPY.retry}</Button>}>
              <span className={styles.errorTitle}>{INSTALL_COPY.planFailed}</span>
              <span className={styles.errorText}>{errorText(plan.error)}</span>
            </Callout>
          );
        }}
      </Loadable>
      <MaybeNote row={row} coveredByIris={coveredByIris} connectorInstalled={connectorInstalled} />
    </div>
  );
}

/**
 * 一个数据包目标存档里的一行：勾选框写存档名，装着的版本或挡住的原因写在后面。已是要装的版本、游戏运行中不能更新的存档不能勾。
 */
function WorldChoice({ plan, version, checked, onToggle }: { plan: WorldPlan; version: ModVersionInfo | null; checked: boolean; onToggle: () => void }) {
  const note =
    plan.kind === "update"
      ? updateNote(plan, version)
      : plan.kind === "current"
        ? INSTALL_COPY.verdict.installed
        : plan.kind === "held"
          ? INSTALL_COPY.updateRunning
          : null;
  return (
    <div className={styles.worldChoice}>
      <Checkbox checked={checked} onChange={onToggle} disabled={!worldSelectable(plan)} label={worldLabel(plan.world)} />
      {note !== null && (
        <span className={styles.worldNote} title={note}>
          {note}
        </span>
      )}
    </div>
  );
}

function updateNote(plan: WorldPlan, version: ModVersionInfo | null): string {
  if (plan.copy === null || version === null) throw new Error(`存档 ${plan.world.dir_name} 判为可更新，却没有已装文件或要装的版本`);
  const from = plan.copy.version_number === null ? plan.copy.version_id : plan.copy.version_number;
  return INSTALL_COPY.updateReason(from, version.version_number);
}

interface FilePlanGroupProps extends PlanGroupProps {
  /** 要装几份：数据包是勾着的存档数，其余为 1。 */
  copies: number;
}

/** 资源包、光影、数据包没有前置：要下载的就是所选版本这一个文件，数据包每个存档各下载一份。 */
function FilePlanGroup({ row, detail, showHead, coveredByIris, connectorInstalled, onReport, verdictStale, copies }: FilePlanGroupProps) {
  const version = row.verdict.version;
  if (version === null) throw new Error(`已勾选的实例 ${row.instance.id} 没有要装的版本`);
  const id = row.instance.id;
  const size = version.file_size;
  const reflow = useReflow<HTMLDivElement>();
  // 与 Mod 同一口径：判定沿用上一份时这个文件不是要装的那个，底栏写「正在计算」，不报另一个平台那个文件的大小
  useEffect(() => {
    onReport(id, verdictStale ? null : { files: copies, bytes: size === null ? null : size * copies });
  }, [id, size, copies, verdictStale, onReport]);
  useEffect(() => () => onReport(id, null), [id, onReport]);
  return (
    <div ref={reflow} className={styles.previewGroup}>
      <GroupHead row={row} showHead={showHead} />
      <div className={styles.previewRow}>
        <span className={styles.previewLead} aria-hidden="true">
          <span className={styles.previewDot} />
        </span>
        <span className={styles.previewName}>{detail.title}</span>
        <span className={styles.previewVersion}>{size === null ? version.version_number : `${version.version_number} · ${formatBytes(size)}`}</span>
      </div>
      <MaybeNote row={row} coveredByIris={coveredByIris} connectorInstalled={connectorInstalled} />
    </div>
  );
}
