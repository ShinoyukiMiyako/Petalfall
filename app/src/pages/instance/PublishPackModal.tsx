// 发布为服务器整合包弹窗：
// 第一步配置纳入目录与顶层文件、逐项同步策略、文件清单与可选组分组、固定服务器、清单地址与发布选项；
// 第二步管理发布密钥（首次生成并强制导出 .petalfall-keys 备份、换机导入备份、使用备用密钥换钥），输入签名口令与输出文件夹；
// 发布期间展示分步进度并支持取消；完成后展示结果统计、订阅链接复制、打开输出文件夹与上传顺序说明。

import { useEffect, useId, useRef, useState } from "react";
import { Spinner } from "../../art/Spinner";
import { LOADER_NAME, taskFailureReason } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes } from "../../domain/format";
import { DOCS_PUBLISH_PACK_URL } from "../../lib/app-info";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { useShell } from "../../shell/shell";
import { errorRecord, errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import {
  PACK_SIGNED_ERROR,
  cancelTask,
  createPublisherKey,
  importPublisherBackup,
  isCancelled,
  onCoreEvent,
  pickBackupKeyFile,
  publishPack,
  rotatePublisherKey,
  usePackPublishPreview,
  type CoreEvent,
  type PublishFileDto,
  type PublishGroupArg,
  type PublishOptionsArg,
  type PublishOutcomeDto,
  type PublishPreviewDto,
  type PublisherDto,
  type SignedServerDto,
  type SyncPolicy,
} from "../../state/queries/pack-publish";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Checkbox } from "../../ui/Checkbox";
import { Field } from "../../ui/Field";
import { Inset } from "../../ui/Inset";
import { KV } from "../../ui/KV";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { ProgressBar } from "../../ui/ProgressBar";
import { SectionTitle } from "../../ui/SectionTitle";
import { SegmentedControl } from "../../ui/SegmentedControl";
import { Select, type SelectOption } from "../../ui/Select";
import { TabPanel, Tabs } from "../../ui/Tabs";
import { Tag } from "../../ui/Tag";
import { Textarea } from "../../ui/Textarea";
import { TextInput } from "../../ui/TextInput";
import { Toggle } from "../../ui/Toggle";
import { WarnNote } from "../../ui/WarnNote";
import { usePickFolder } from "../discover/platform";
import { PUBLISH_COPY } from "./publish-copy";
import styles from "./PublishPackModal.module.css";

const PACK_ID_RE = /^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/;
const GROUP_ID_RE = /^[a-z0-9-]{1,32}$/;
const UNGROUPED_VALUE = "__ungrouped__";
const MAX_GROUPS = 32;
const MAX_SERVERS = 16;

let publishTaskSeq = 0;

function nextPublishTaskId(): string {
  publishTaskSeq += 1;
  return `publish-pack-${Date.now().toString(36)}-${publishTaskSeq}`;
}

export interface PublishDraft {
  packId: string;
  name: string;
  summary: string;
  homepage: string;
  manifestUrl: string;
  filesBase: string;
  include: ReadonlySet<string>;
  policies: Readonly<Record<string, SyncPolicy>>;
  groups: readonly PublishGroupArg[];
  fileGroups: Readonly<Record<string, string>>;
  servers: readonly SignedServerDto[];
  version: string;
  notes: string;
  validDaysEnabled: boolean;
  validDays: string;
  retired: boolean;
  movedTo: string;
  memoryMb: string;
  javaMajor: string;
  selfHostAll: boolean;
}

/** 从实例名推导合法的默认 pack_id；含非 ASCII 字符导致为空时退回 server-pack。 */
export function suggestPackId(name: string): string {
  const slug = name
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return PACK_ID_RE.test(slug) ? slug : "server-pack";
}

export function validatePackId(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return PUBLISH_COPY.validation.needPackId;
  if (!PACK_ID_RE.test(trimmed)) return PUBLISH_COPY.validation.badPackId;
  return null;
}

function parseHttpUrl(raw: string): URL | null {
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    if (url.username !== "" || url.password !== "") return null;
    return url;
  } catch {
    return null;
  }
}

// 末尾只有一个「#」或「?」时 hash 与 search 都是空串，后端的 Url 却算作带有片段或查询参数，所以看序列化后的整个地址。
function hasFragment(url: URL): boolean {
  return url.href.includes("#");
}

function hasQueryOrFragment(url: URL): boolean {
  return /[?#]/.test(url.href);
}

export function validateManifestUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return PUBLISH_COPY.validation.needManifestUrl;
  const url = parseHttpUrl(trimmed);
  if (url !== null && hasFragment(url)) return PUBLISH_COPY.validation.manifestUrlFragment;
  if (url === null || url.pathname.endsWith("/")) return PUBLISH_COPY.validation.badManifestUrl;
  return null;
}

export function validateFilesBaseUrl(raw: string, manifestUrl: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const url = parseHttpUrl(trimmed);
  if (url !== null && hasQueryOrFragment(url)) return PUBLISH_COPY.validation.filesBaseQueryOrFragment;
  if (url === null || !url.pathname.endsWith("/")) return PUBLISH_COPY.validation.badFilesBase;
  // 订阅端只按清单的协议决定允不允许 http，HTTPS 清单配 http 基址时玩家下不了自托管文件。
  if (url.protocol === "http:" && parseHttpUrl(manifestUrl.trim())?.protocol === "https:") return PUBLISH_COPY.validation.filesBaseNeedsHttps;
  return null;
}

export function validateOptionalUrl(raw: string, kind: "homepage" | "movedTo"): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const url = parseHttpUrl(trimmed);
  if (url === null) return kind === "homepage" ? PUBLISH_COPY.validation.badHomepage : PUBLISH_COPY.validation.badMovedTo;
  if (kind === "movedTo" && hasFragment(url)) return PUBLISH_COPY.validation.movedToFragment;
  return null;
}

function parseOptionalInt(raw: string): number | null | "invalid" {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  if (!/^\d+$/.test(trimmed)) return "invalid";
  const value = Number.parseInt(trimmed, 10);
  return Number.isSafeInteger(value) ? value : "invalid";
}

function validateValidDays(raw: string): string | null {
  const days = parseOptionalInt(raw);
  if (days === "invalid" || days === null || days < 1 || days > 3650) return PUBLISH_COPY.validation.badValidDays;
  return null;
}

export function initialPublishDraft(preview: PublishPreviewDto, instName: string): PublishDraft {
  const saved = preview.saved;
  const include = new Set<string>(saved !== null ? saved.include : preview.entries.filter((e) => e.included).map((e) => e.entry));
  const policies: Record<string, SyncPolicy> = {};
  for (const entry of preview.entries) {
    const savedPolicy = saved?.policies[entry.entry];
    policies[entry.entry] = savedPolicy !== undefined && entry.allowed.includes(savedPolicy) ? savedPolicy : entry.policy;
  }
  const fileGroups: Record<string, string> = {};
  if (saved !== null) {
    Object.assign(fileGroups, saved.file_groups);
  } else {
    for (const file of preview.files) {
      if (file.group !== null) fileGroups[file.path] = file.group;
    }
  }
  return {
    packId: preview.publisher?.pack_id ?? saved?.pack_id ?? suggestPackId(instName),
    name: saved?.name ?? instName,
    summary: saved?.summary ?? "",
    homepage: saved?.homepage ?? "",
    manifestUrl: saved?.manifest_url ?? preview.publisher?.manifest_url ?? "",
    filesBase: saved?.files_base ?? preview.publisher?.files_base ?? "",
    include,
    policies,
    groups: saved?.groups ?? [],
    fileGroups,
    servers: saved?.servers ?? [],
    version: saved?.version ?? "",
    notes: saved?.notes ?? "",
    validDaysEnabled: saved !== null && saved.valid_days !== null,
    validDays: saved?.valid_days !== null && saved?.valid_days !== undefined ? String(saved.valid_days) : "30",
    retired: saved?.retired ?? false,
    movedTo: saved?.moved_to ?? "",
    memoryMb: saved?.memory_mb !== null && saved?.memory_mb !== undefined ? String(saved.memory_mb) : "",
    javaMajor: saved?.java_major !== null && saved?.java_major !== undefined ? String(saved.java_major) : "",
    selfHostAll: saved?.self_host_all ?? false,
  };
}

/** 属于当前勾选目录或顶层文件的文件清单。 */
export function includedFilesOf(files: readonly PublishFileDto[], include: ReadonlySet<string>): PublishFileDto[] {
  return files.filter((file) => {
    const first = file.path.split("/")[0];
    return include.has(first) || include.has(file.path);
  });
}

/** 纳入的文件里作者不允许第三方分发的 CurseForge 文件数。 */
export function restrictedFileCount(files: readonly PublishFileDto[], include: ReadonlySet<string>, selfHostAll: boolean): number {
  if (selfHostAll) return 0;
  return includedFilesOf(files, include).filter((file) => file.restricted).length;
}

/** 文件在清单里的实际来源：选了全部自己托管时平台文件也由服主托管。 */
export function effectiveSource(file: PublishFileDto, selfHostAll: boolean): PublishFileDto["source"] {
  return selfHostAll ? "owner" : file.source;
}

/** 第一步表单校验：返回首条阻止进入下一步的原因，通过返回 null。 */
export function configureValidationError(draft: PublishDraft): string | null {
  const packIdErr = validatePackId(draft.packId);
  if (packIdErr !== null) return packIdErr;
  if (draft.name.trim() === "") return PUBLISH_COPY.validation.needName;
  const manifestErr = validateManifestUrl(draft.manifestUrl);
  if (manifestErr !== null) return manifestErr;
  const filesBaseErr = validateFilesBaseUrl(draft.filesBase, draft.manifestUrl);
  if (filesBaseErr !== null) return filesBaseErr;
  const homepageErr = validateOptionalUrl(draft.homepage, "homepage");
  if (homepageErr !== null) return homepageErr;
  const movedErr = validateOptionalUrl(draft.movedTo, "movedTo");
  if (movedErr !== null) return movedErr;
  if (draft.validDaysEnabled) {
    const validDaysErr = validateValidDays(draft.validDays);
    if (validDaysErr !== null) return validDaysErr;
  }
  const mem = parseOptionalInt(draft.memoryMb);
  if (mem === "invalid" || (mem !== null && (mem < 1 || mem > 262144))) return PUBLISH_COPY.validation.badMemory;
  const java = parseOptionalInt(draft.javaMajor);
  if (java === "invalid" || (java !== null && (java < 8 || java > 64))) return PUBLISH_COPY.validation.badJava;
  return null;
}

/** 第二步主发布按钮的禁用原因：备份未导出前主按钮必须不可用。 */
export function publishSubmitReason(params: {
  publisher: PublisherDto | null;
  destination: string;
  passphrase: string;
  gameDir: string | null;
  lockReason: string | undefined;
  blocked: string | null;
}): string | undefined {
  if (params.blocked !== null) return params.blocked;
  if (params.publisher === null || !params.publisher.backup_exported) return PUBLISH_COPY.validation.needBackupExport;
  if (params.destination.trim() === "") return PUBLISH_COPY.validation.needDestination;
  if (params.passphrase === "") return PUBLISH_COPY.validation.needPassphrase;
  if (params.gameDir === null) return PUBLISH_COPY.validation.needGameDir;
  return params.lockReason;
}

export function buildPublishOptions(draft: PublishDraft, preview: PublishPreviewDto): PublishOptionsArg {
  const include = preview.entries.filter((e) => draft.include.has(e.entry)).map((e) => e.entry);
  const policies: Record<string, SyncPolicy> = {};
  for (const entry of include) {
    policies[entry] = draft.policies[entry] ?? "soft";
  }
  const groupIds = new Set(draft.groups.map((g) => g.id));
  const includedSet = new Set(include);
  const file_groups: Record<string, string> = {};
  for (const [path, gid] of Object.entries(draft.fileGroups)) {
    const first = path.split("/")[0];
    if (groupIds.has(gid) && (includedSet.has(first) || includedSet.has(path))) {
      file_groups[path] = gid;
    }
  }
  const trimOrNull = (v: string): string | null => {
    const trimmed = v.trim();
    return trimmed === "" ? null : trimmed;
  };
  const validDaysParsed = draft.validDaysEnabled ? parseOptionalInt(draft.validDays) : null;
  const memParsed = parseOptionalInt(draft.memoryMb);
  const javaParsed = parseOptionalInt(draft.javaMajor);

  return {
    pack_id: draft.packId.trim(),
    name: draft.name.trim(),
    summary: trimOrNull(draft.summary),
    homepage: trimOrNull(draft.homepage),
    manifest_url: draft.manifestUrl.trim(),
    files_base: trimOrNull(draft.filesBase),
    include,
    policies,
    groups: draft.groups.map((g) => ({
      id: g.id.trim(),
      name: g.name.trim(),
      summary: g.summary === null ? null : trimOrNull(g.summary),
      default: g.default,
    })),
    file_groups,
    servers: draft.servers.map((s) => ({ name: s.name.trim(), address: s.address.trim() })),
    version: trimOrNull(draft.version),
    notes: trimOrNull(draft.notes),
    valid_days: typeof validDaysParsed === "number" ? validDaysParsed : null,
    retired: draft.retired,
    moved_to: trimOrNull(draft.movedTo),
    memory_mb: typeof memParsed === "number" ? memParsed : null,
    java_major: typeof javaParsed === "number" ? javaParsed : null,
    self_host_all: draft.selfHostAll,
  };
}

function friendlyErrorMessage(error: unknown): string {
  const record = errorRecord(error);
  // 任务中心对这个码说的是「请联系服主」，给订阅的玩家看；在这里报出来的是服主自己填的、选的内容，要写明是哪一项
  return record.code === PACK_SIGNED_ERROR.manifestInvalid ? errorText(error) : taskFailureReason(record);
}

export interface PublishPackModalProps {
  inst: InstanceSummary;
  /** 实例此刻无法发布的原因（与头图菜单项同一条）；能发布为 undefined。 */
  lockReason: string | undefined;
  onClose(): void;
}

type ModalStep = "configure" | "publish" | "running" | "done";
type ConfigTab = "basics" | "content" | "groups" | "release";
type FirstKeyMode = "create" | "import";
type ManageKeyPanel = "none" | "import" | "rotate";

interface ProgressState {
  taskId: string;
  phaseKey: string | null;
  phaseIndex: number;
  phaseCount: number;
  fraction: number | null;
  stage: string;
}

export function PublishPackModal({ inst, lockReason, onClose }: PublishPackModalProps) {
  const { tier, saveFile, copyText } = useShell();
  const pickFolder = usePickFolder();
  const run = useRunner();
  const actions = useLauncherActions();
  const gameDir = useLauncherSelector((s) => s.settings?.gameDir ?? null);
  const compact = tier === "compact";

  const preview = usePackPublishPreview(inst.id);
  const gate = useLoadingGate(preview.status === "loading");
  const configTabsId = useId();

  const [step, setStep] = useState<ModalStep>("configure");
  const [configTab, setConfigTab] = useState<ConfigTab>("basics");
  const [filesOpen, setFilesOpen] = useState(false);
  const [draft, setDraft] = useState<PublishDraft | null>(null);
  const [publisher, setPublisher] = useState<PublisherDto | null>(null);
  const [publisherSynced, setPublisherSynced] = useState(false);

  // 密钥子流程状态：口令仅保存在组件内存，操作完成或关闭时清空
  const [firstKeyMode, setFirstKeyMode] = useState<FirstKeyMode>("create");
  const [managePanel, setManagePanel] = useState<ManageKeyPanel>("none");
  const [createPassphrase, setCreatePassphrase] = useState("");
  const [createPassphraseConfirm, setCreatePassphraseConfirm] = useState("");
  const [createBackupPath, setCreateBackupPath] = useState("");
  const [importPath, setImportPath] = useState("");
  const [importPassphrase, setImportPassphrase] = useState("");
  const [importLink, setImportLink] = useState("");
  const [rotateOldPath, setRotateOldPath] = useState("");
  const [rotatePassphrase, setRotatePassphrase] = useState("");
  const [rotateNewPath, setRotateNewPath] = useState("");
  const [keyBusy, setKeyBusy] = useState(false);
  const [keyNotice, setKeyNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  // 发布输出与签名口令
  const [destination, setDestination] = useState("");
  const [signPassphrase, setSignPassphrase] = useState("");
  const [progress, setProgress] = useState<ProgressState | null>(null);
  const [outcome, setOutcome] = useState<PublishOutcomeDto | null>(null);
  const [copiedLink, setCopiedLink] = useState(false);

  // 添加可选组与服务器的局部输入
  const [newGroupId, setNewGroupId] = useState("");
  const [newGroupName, setNewGroupName] = useState("");
  const [newGroupSummary, setNewGroupSummary] = useState("");
  const [newGroupDefault, setNewGroupDefault] = useState(false);
  const [groupError, setGroupError] = useState<string | null>(null);
  const [newServerName, setNewServerName] = useState("");
  const [newServerAddress, setNewServerAddress] = useState("");
  const [serverError, setServerError] = useState<string | null>(null);

  const unlistenRef = useRef<(() => void) | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      unlistenRef.current?.();
      unlistenRef.current = null;
    };
  }, []);

  if (draft === null && preview.status === "ready") {
    setDraft(initialPublishDraft(preview.data, inst.name));
  }
  if (!publisherSynced && preview.status === "ready") {
    setPublisher(preview.data.publisher);
    setPublisherSynced(true);
  }

  const handleClose = () => {
    if (step === "running") return;
    setCreatePassphrase("");
    setCreatePassphraseConfirm("");
    setImportPassphrase("");
    setRotatePassphrase("");
    setSignPassphrase("");
    onClose();
  };

  const loader =
    inst.loader === "vanilla"
      ? null
      : inst.loaderVersion === null
        ? LOADER_NAME[inst.loader]
        : `${LOADER_NAME[inst.loader]} ${inst.loaderVersion}`;

  const settled = gate.view === "content";
  const ready = settled && preview.status === "ready" && draft !== null;
  const blocked = ready ? preview.data.blocked : null;

  const configureReason = !ready
    ? settled && preview.status === "error"
      ? errorText(preview.error)
      : PUBLISH_COPY.readingReason
    : blocked !== null
      ? blocked
      : configureValidationError(draft) ?? lockReason;

  const submitPublishReason = !ready
    ? PUBLISH_COPY.readingReason
    : keyBusy
      ? PUBLISH_COPY.key.creatingAction
      : publishSubmitReason({
          publisher,
          destination,
          passphrase: signPassphrase,
          gameDir,
          lockReason,
          blocked,
        });

  const chooseSaveBackupPath = async (setter: (path: string) => void) => {
    const packSlug = draft !== null && draft.packId.trim() !== "" ? draft.packId.trim() : "server-pack";
    const picked = await run(
      () =>
        saveFile(
          {
            title: PUBLISH_COPY.key.saveDialogTitle,
            filter: { name: PUBLISH_COPY.key.saveDialogFilter, extensions: ["petalfall-keys"] },
          },
          `${packSlug}.petalfall-keys`,
        ),
      PUBLISH_COPY.errors.pickFileFailed,
    );
    if (picked.ok && picked.value !== null) setter(picked.value);
  };

  const chooseExistingBackupPath = async (setter: (path: string) => void) => {
    const picked = await run(
      () => pickBackupKeyFile(PUBLISH_COPY.key.pickDialogTitle, PUBLISH_COPY.key.pickDialogFilter),
      PUBLISH_COPY.errors.pickFileFailed,
    );
    if (picked.ok && picked.value !== null) setter(picked.value);
  };

  const chooseDestinationFolder = async () => {
    const picked = await run(() => pickFolder(gameDir ?? "", PUBLISH_COPY.output.pickFolderTitle), PUBLISH_COPY.errors.pickFolderFailed);
    if (picked.ok && picked.value !== null) setDestination(picked.value);
  };

  const createKeyReason =
    draft === null
      ? PUBLISH_COPY.readingReason
      : validatePackId(draft.packId) !== null
        ? (validatePackId(draft.packId) ?? undefined)
        : createPassphrase === ""
          ? PUBLISH_COPY.validation.needCreatePassphrase
          : createPassphrase !== createPassphraseConfirm
            ? PUBLISH_COPY.key.passphraseMismatch
            : createBackupPath.trim() === ""
              ? PUBLISH_COPY.validation.needBackupPath
              : undefined;

  const handleCreateKey = async () => {
    if (preview.status !== "ready" || draft === null || createKeyReason !== undefined || keyBusy) return;
    setKeyBusy(true);
    setActionError(null);
    setKeyNotice(null);
    try {
      const created = await createPublisherKey(inst.id, buildPublishOptions(draft, preview.data), createPassphrase, createBackupPath.trim());
      if (!mountedRef.current) return;
      setPublisher(created);
      setCreatePassphrase("");
      setCreatePassphraseConfirm("");
      setKeyNotice(PUBLISH_COPY.key.createdNotice);
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(PUBLISH_COPY.errors.createKeyFailed(friendlyErrorMessage(error)));
    } finally {
      if (mountedRef.current) setKeyBusy(false);
    }
  };

  const importKeyReason =
    importPath.trim() === ""
      ? PUBLISH_COPY.validation.needImportPath
      : importPassphrase === ""
        ? PUBLISH_COPY.validation.needPassphrase
        : importLink.trim() === ""
          ? PUBLISH_COPY.validation.needImportLink
          : undefined;

  const handleImportBackup = async () => {
    if (preview.status !== "ready" || draft === null || importKeyReason !== undefined || keyBusy) return;
    setKeyBusy(true);
    setActionError(null);
    setKeyNotice(null);
    try {
      const imported = await importPublisherBackup(
        inst.id,
        buildPublishOptions(draft, preview.data),
        importPath.trim(),
        importPassphrase,
        importLink.trim(),
      );
      if (!mountedRef.current) return;
      setPublisher(imported);
      setDraft({
        ...draft,
        packId: imported.pack_id,
        manifestUrl: draft.manifestUrl.trim() === "" && imported.manifest_url !== null ? imported.manifest_url : draft.manifestUrl,
      });
      setImportPassphrase("");
      setManagePanel("none");
      setKeyNotice(PUBLISH_COPY.key.importedNotice);
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(PUBLISH_COPY.errors.importBackupFailed(friendlyErrorMessage(error)));
    } finally {
      if (mountedRef.current) setKeyBusy(false);
    }
  };

  const rotateKeyReason =
    publisher === null
      ? PUBLISH_COPY.validation.needBackupExport
      : rotateOldPath.trim() === ""
        ? PUBLISH_COPY.validation.needRotateOldPath
        : rotatePassphrase === ""
          ? PUBLISH_COPY.validation.needPassphrase
          : rotateNewPath.trim() === ""
            ? PUBLISH_COPY.validation.needRotateNewPath
            : undefined;

  const handleRotateKey = async () => {
    if (publisher === null || rotateKeyReason !== undefined || keyBusy) return;
    setKeyBusy(true);
    setActionError(null);
    setKeyNotice(null);
    try {
      const rotated = await rotatePublisherKey(publisher.pack_id, rotateOldPath.trim(), rotatePassphrase, rotateNewPath.trim());
      if (!mountedRef.current) return;
      setPublisher(rotated);
      setRotatePassphrase("");
      setManagePanel("none");
      setKeyNotice(PUBLISH_COPY.key.rotatedNotice(rotated.epoch));
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(PUBLISH_COPY.errors.rotateKeyFailed(friendlyErrorMessage(error)));
    } finally {
      if (mountedRef.current) setKeyBusy(false);
    }
  };

  const handlePublish = async () => {
    if (!ready || preview.status !== "ready" || draft === null || gameDir === null || submitPublishReason !== undefined) return;
    const taskId = nextPublishTaskId();
    const options = buildPublishOptions(draft, preview.data);
    const dest = destination.trim();
    const pass = signPassphrase;

    setActionError(null);
    setStep("running");
    setProgress({
      taskId,
      phaseKey: null,
      phaseIndex: 0,
      phaseCount: 4,
      fraction: null,
      stage: PUBLISH_COPY.running.starting,
    });

    try {
      const unlisten = await onCoreEvent((event: CoreEvent) => {
        if (!mountedRef.current || event.task_id !== taskId) return;
        if (event.kind === "phase") {
          const key = event.plan[event.index] ?? null;
          setProgress((prev) => ({
            taskId,
            phaseKey: key,
            phaseIndex: event.index,
            phaseCount: Math.max(1, event.plan.length),
            fraction: event.plan.length > 0 ? event.index / event.plan.length : null,
            stage: prev?.stage ?? PUBLISH_COPY.running.starting,
          }));
        } else if (event.kind === "stage") {
          setProgress((prev) =>
            prev === null
              ? { taskId, phaseKey: null, phaseIndex: 0, phaseCount: 4, fraction: null, stage: event.message }
              : { ...prev, stage: event.message },
          );
        } else if (event.kind === "download") {
          const batchFraction =
            event.total_bytes !== null && event.total_bytes > 0
              ? Math.min(1, event.bytes / event.total_bytes)
              : event.total > 0
                ? Math.min(1, event.finished / event.total)
                : 0;
          setProgress((prev) => {
            if (prev === null) return prev;
            const stepFraction = (prev.phaseIndex + batchFraction) / Math.max(1, prev.phaseCount);
            return { ...prev, fraction: Math.min(1, stepFraction) };
          });
        }
      });
      unlistenRef.current = unlisten;

      const result = await publishPack({
        taskId,
        gameDir,
        id: inst.id,
        options,
        passphrase: pass,
        destination: dest,
      });
      if (!mountedRef.current) return;
      setSignPassphrase("");
      setOutcome(result);
      setCopiedLink(false);
      setStep("done");
    } catch (error) {
      if (!mountedRef.current) return;
      if (isCancelled(error)) {
        setActionError(null);
        setStep("publish");
        return;
      }
      setActionError(PUBLISH_COPY.errors.publishFailed(friendlyErrorMessage(error)));
      setStep("publish");
    } finally {
      unlistenRef.current?.();
      unlistenRef.current = null;
    }
  };

  const handleCancelPublish = () => {
    if (progress === null) return;
    void cancelTask(progress.taskId);
  };

  const handleCopyLink = async () => {
    if (outcome === null) return;
    const ok = await copyText(outcome.link);
    if (ok && mountedRef.current) setCopiedLink(true);
  };

  const handleOpenFolder = () => {
    if (outcome === null) return;
    void run(() => actions.revealPath(outcome.destination), PUBLISH_COPY.errors.openFolderFailed);
  };

  const addGroup = () => {
    if (draft === null) return;
    const id = newGroupId.trim();
    const name = newGroupName.trim();
    if (!GROUP_ID_RE.test(id)) {
      setGroupError(PUBLISH_COPY.validation.badGroupId);
      return;
    }
    if (draft.groups.some((g) => g.id === id)) {
      setGroupError(PUBLISH_COPY.validation.dupGroupId);
      return;
    }
    if (name === "") {
      setGroupError(PUBLISH_COPY.validation.needGroupName);
      return;
    }
    if (draft.groups.length >= MAX_GROUPS) return;
    const summary = newGroupSummary.trim();
    setDraft({
      ...draft,
      groups: [...draft.groups, { id, name, summary: summary === "" ? null : summary, default: newGroupDefault }],
    });
    setNewGroupId("");
    setNewGroupName("");
    setNewGroupSummary("");
    setNewGroupDefault(false);
    setGroupError(null);
  };

  const removeGroup = (groupId: string) => {
    if (draft === null) return;
    const nextFileGroups: Record<string, string> = {};
    for (const [path, gid] of Object.entries(draft.fileGroups)) {
      if (gid !== groupId) nextFileGroups[path] = gid;
    }
    setDraft({
      ...draft,
      groups: draft.groups.filter((g) => g.id !== groupId),
      fileGroups: nextFileGroups,
    });
  };

  const addServer = () => {
    if (draft === null) return;
    const name = newServerName.trim();
    const address = newServerAddress.trim();
    if (name === "") {
      setServerError(PUBLISH_COPY.validation.needServerName);
      return;
    }
    if (address === "") {
      setServerError(PUBLISH_COPY.validation.needServerAddress);
      return;
    }
    if (draft.servers.length >= MAX_SERVERS) return;
    setDraft({
      ...draft,
      servers: [...draft.servers, { name, address }],
    });
    setNewServerName("");
    setNewServerAddress("");
    setServerError(null);
  };

  const removeServer = (index: number) => {
    if (draft === null) return;
    setDraft({
      ...draft,
      servers: draft.servers.filter((_, i) => i !== index),
    });
  };

  // 文档讲的是发布前怎样填、发布后怎样上传与分享，所以开头与结束两步都给；发布一步左侧是「上一步」
  const footerStart =
    step === "publish" ? (
      <Button variant="ghost" onClick={() => setStep("configure")}>
        {PUBLISH_COPY.back}
      </Button>
    ) : step === "configure" || step === "done" ? (
      <Button variant="ghost" icon="external" onClick={() => void run(() => actions.openExternal(DOCS_PUBLISH_PACK_URL), PUBLISH_COPY.docsFailed)}>
        {PUBLISH_COPY.docs}
      </Button>
    ) : undefined;

  const footer =
    step === "configure" ? (
      <>
        <Button variant="ghost" onClick={handleClose}>
          {PUBLISH_COPY.cancel}
        </Button>
        <Button
          variant="primary"
          icon="arrow-right"
          disabledReason={configureReason}
          onClick={() => {
            setActionError(null);
            setStep("publish");
          }}
        >
          {PUBLISH_COPY.nextToPublish}
        </Button>
      </>
    ) : step === "publish" ? (
      <>
        <Button variant="ghost" onClick={handleClose}>
          {PUBLISH_COPY.cancel}
        </Button>
        <Button variant="primary" icon="upload" disabledReason={submitPublishReason} onClick={() => void handlePublish()}>
          {PUBLISH_COPY.startPublish}
        </Button>
      </>
    ) : step === "running" ? (
      <Button variant="secondary" onClick={handleCancelPublish}>
        {PUBLISH_COPY.cancelPublish}
      </Button>
    ) : (
      <>
        <Button variant="secondary" icon="folder-open" onClick={handleOpenFolder}>
          {PUBLISH_COPY.openFolder}
        </Button>
        <Button variant="primary" icon="check" onClick={handleClose}>
          {PUBLISH_COPY.doneAction}
        </Button>
      </>
    );

  const restrictedShown = ready && restrictedFileCount(preview.data.files, draft.include, draft.selfHostAll) > 0;
  const layoutKey = `${gate.view}:${preview.status}:${step}:${configTab}:${filesOpen ? "files" : ""}:${restrictedShown ? "restricted" : ""}:${publisher !== null && publisher.backup_exported ? "ready" : "nokey"}:${firstKeyMode}:${managePanel}`;

  return (
    <Modal
      open
      onClose={handleClose}
      closeOnScrim={false}
      dismissible={step !== "running"}
      title={PUBLISH_COPY.title}
      icon="upload"
      subtitle={[inst.name, inst.mcVersion, loader].filter((part) => part !== null && part !== "").join(" · ")}
      size="lg"
      footerStart={footerStart}
      footer={footer}
      layoutKey={layoutKey}
    >
      <Loadable
        view={gate.view}
        skeleton={
          <div className={styles.reading}>
            <Spinner size={24} decorative />
            <span>{PUBLISH_COPY.reading}</span>
          </div>
        }
        busyLabel={PUBLISH_COPY.reading}
      >
        {() => {
          if (preview.status === "error") {
            return (
              <Callout
                tone="danger"
                announce
                fullText
                action={
                  <Button variant="ghost" size="sm" onClick={preview.reload}>
                    {PUBLISH_COPY.retry}
                  </Button>
                }
              >
                {PUBLISH_COPY.previewError(errorText(preview.error))}
              </Callout>
            );
          }
          if (preview.status !== "ready" || draft === null) {
            throw new Error("发布预览已就绪，但草稿尚未初始化");
          }

          if (preview.data.blocked !== null) {
            return (
              <Callout tone="danger" announce fullText>
                {PUBLISH_COPY.blocked(preview.data.blocked)}
              </Callout>
            );
          }

          if (step === "running" && progress !== null) {
            const phaseText =
              progress.phaseKey !== null ? (PUBLISH_COPY.running.phaseLabel[progress.phaseKey] ?? progress.phaseKey) : PUBLISH_COPY.running.starting;
            return (
              <div className={styles.runningBox}>
                <div className={styles.runningHeader}>
                  <Spinner size={18} decorative />
                  <span>{PUBLISH_COPY.running.title}</span>
                </div>
                <ProgressBar value={progress.fraction} track={progress.taskId} label={PUBLISH_COPY.running.progressLabel} />
                <p className={styles.hint}>{phaseText}</p>
                <p className={styles.hint}>{progress.stage}</p>
              </div>
            );
          }

          if (step === "done" && outcome !== null) {
            return (
              <div className={styles.body}>
                <Callout tone="ok" announce fullText>
                  {PUBLISH_COPY.done.banner(outcome.epoch, outcome.serial)}
                </Callout>
                <Inset as="section">
                  <KV
                    rows={[
                      { label: PUBLISH_COPY.done.destinationLabel, value: outcome.destination },
                      { label: PUBLISH_COPY.done.newFilesLabel, value: PUBLISH_COPY.done.newFilesValue(outcome.new_files, outcome.new_bytes) },
                      { label: PUBLISH_COPY.done.platformFilesLabel, value: PUBLISH_COPY.done.fileCount(outcome.platform_files) },
                      { label: PUBLISH_COPY.done.ownerFilesLabel, value: PUBLISH_COPY.done.fileCount(outcome.owner_files) },
                    ]}
                  />
                </Inset>
                <section className={styles.block}>
                  <SectionTitle level={3}>{PUBLISH_COPY.done.linkTitle}</SectionTitle>
                  <div className={styles.linkBox}>
                    <span className={styles.mono}>{outcome.link}</span>
                    <Button variant="secondary" size="sm" icon={copiedLink ? "check" : "copy"} onClick={() => void handleCopyLink()}>
                      {copiedLink ? PUBLISH_COPY.copiedLink : PUBLISH_COPY.copyLink}
                    </Button>
                  </div>
                </section>
                <section className={styles.block}>
                  <SectionTitle level={3}>{PUBLISH_COPY.done.uploadOrderTitle}</SectionTitle>
                  <ol className={styles.uploadSteps}>
                    <li>{PUBLISH_COPY.done.uploadStep1}</li>
                    <li>{PUBLISH_COPY.done.uploadStep2}</li>
                    <li>{PUBLISH_COPY.done.uploadStep3}</li>
                  </ol>
                </section>
              </div>
            );
          }

          return (
            <div className={styles.body}>
              <div className={styles.stepBar}>
                <div className={styles.stepIndicator}>
                  <Tag tone={step === "configure" ? "accent" : "ok"}>{PUBLISH_COPY.steps.configure}</Tag>
                  <Tag tone={step === "publish" ? "accent" : "neutral"}>{PUBLISH_COPY.steps.publish}</Tag>
                </div>
              </div>

              {step === "configure" ? (
                <ConfigureStep
                  tabsId={configTabsId}
                  tab={configTab}
                  onTab={setConfigTab}
                  compact={compact}
                  preview={preview.data}
                  draft={draft}
                  onDraft={setDraft}
                  packIdLocked={publisher !== null && publisher.backup_exported}
                  filesOpen={filesOpen}
                  onFilesOpen={setFilesOpen}
                  groupForm={{
                    id: newGroupId,
                    name: newGroupName,
                    summary: newGroupSummary,
                    isDefault: newGroupDefault,
                    error: groupError,
                    onId: setNewGroupId,
                    onName: setNewGroupName,
                    onSummary: setNewGroupSummary,
                    onDefault: setNewGroupDefault,
                    onAdd: addGroup,
                    onRemove: removeGroup,
                  }}
                  serverForm={{
                    name: newServerName,
                    address: newServerAddress,
                    error: serverError,
                    onName: setNewServerName,
                    onAddress: setNewServerAddress,
                    onAdd: addServer,
                    onRemove: removeServer,
                  }}
                />
              ) : (
                <PublishKeyAndOutputStep
                  compact={compact}
                  publisher={publisher}
                  firstKeyMode={firstKeyMode}
                  onFirstKeyMode={setFirstKeyMode}
                  managePanel={managePanel}
                  onManagePanel={setManagePanel}
                  createPassphrase={createPassphrase}
                  onCreatePassphrase={setCreatePassphrase}
                  createPassphraseConfirm={createPassphraseConfirm}
                  onCreatePassphraseConfirm={setCreatePassphraseConfirm}
                  createBackupPath={createBackupPath}
                  onCreateBackupPath={setCreateBackupPath}
                  onPickCreateBackup={() => void chooseSaveBackupPath(setCreateBackupPath)}
                  createKeyReason={createKeyReason}
                  onCreateKey={() => void handleCreateKey()}
                  importPath={importPath}
                  onImportPath={setImportPath}
                  onPickImportPath={() => void chooseExistingBackupPath(setImportPath)}
                  importPassphrase={importPassphrase}
                  onImportPassphrase={setImportPassphrase}
                  importLink={importLink}
                  onImportLink={setImportLink}
                  importKeyReason={importKeyReason}
                  onImportBackup={() => void handleImportBackup()}
                  rotateOldPath={rotateOldPath}
                  onRotateOldPath={setRotateOldPath}
                  onPickRotateOldPath={() => void chooseExistingBackupPath(setRotateOldPath)}
                  rotatePassphrase={rotatePassphrase}
                  onRotatePassphrase={setRotatePassphrase}
                  rotateNewPath={rotateNewPath}
                  onRotateNewPath={setRotateNewPath}
                  onPickRotateNewPath={() => void chooseSaveBackupPath(setRotateNewPath)}
                  rotateKeyReason={rotateKeyReason}
                  onRotateKey={() => void handleRotateKey()}
                  keyBusy={keyBusy}
                  keyNotice={keyNotice}
                  actionError={actionError}
                  destination={destination}
                  onDestination={setDestination}
                  onPickDestination={() => void chooseDestinationFolder()}
                  signPassphrase={signPassphrase}
                  onSignPassphrase={setSignPassphrase}
                />
              )}
            </div>
          );
        }}
      </Loadable>
    </Modal>
  );
}

interface ConfigureStepProps {
  tabsId: string;
  tab: ConfigTab;
  onTab(tab: ConfigTab): void;
  compact: boolean;
  preview: PublishPreviewDto;
  draft: PublishDraft;
  onDraft(next: PublishDraft): void;
  packIdLocked: boolean;
  filesOpen: boolean;
  onFilesOpen(open: boolean): void;
  groupForm: {
    id: string;
    name: string;
    summary: string;
    isDefault: boolean;
    error: string | null;
    onId(v: string): void;
    onName(v: string): void;
    onSummary(v: string): void;
    onDefault(v: boolean): void;
    onAdd(): void;
    onRemove(id: string): void;
  };
  serverForm: {
    name: string;
    address: string;
    error: string | null;
    onName(v: string): void;
    onAddress(v: string): void;
    onAdd(): void;
    onRemove(index: number): void;
  };
}

function ConfigureStep({
  tabsId,
  tab,
  onTab,
  compact,
  preview,
  draft,
  onDraft,
  packIdLocked,
  filesOpen,
  onFilesOpen,
  groupForm,
  serverForm,
}: ConfigureStepProps) {
  const reflow = useReflow<HTMLDivElement>();
  const includedFiles = includedFilesOf(preview.files, draft.include);
  const platformCount = includedFiles.filter((f) => effectiveSource(f, draft.selfHostAll) === "platform").length;
  const ownerCount = includedFiles.length - platformCount;
  const restrictedCount = restrictedFileCount(preview.files, draft.include, draft.selfHostAll);

  const packIdError = draft.packId.trim() === "" ? undefined : (validatePackId(draft.packId) ?? undefined);
  const manifestError = draft.manifestUrl.trim() === "" ? undefined : (validateManifestUrl(draft.manifestUrl) ?? undefined);
  const filesBaseError = validateFilesBaseUrl(draft.filesBase, draft.manifestUrl) ?? undefined;
  const homepageError = validateOptionalUrl(draft.homepage, "homepage") ?? undefined;
  const movedToError = validateOptionalUrl(draft.movedTo, "movedTo") ?? undefined;
  const validDaysError = draft.validDays.trim() === "" ? undefined : (validateValidDays(draft.validDays) ?? undefined);

  const toggleInclude = (entry: string, on: boolean) => {
    const next = new Set(draft.include);
    if (on) next.add(entry);
    else next.delete(entry);
    onDraft({ ...draft, include: next });
  };

  const setPolicy = (entry: string, policy: SyncPolicy) => {
    onDraft({ ...draft, policies: { ...draft.policies, [entry]: policy } });
  };

  const setFileGroup = (path: string, groupId: string) => {
    const next = { ...draft.fileGroups };
    if (groupId === UNGROUPED_VALUE) delete next[path];
    else next[path] = groupId;
    onDraft({ ...draft, fileGroups: next });
  };

  const groupOptions: SelectOption<string>[] = [
    { value: UNGROUPED_VALUE, label: PUBLISH_COPY.content.ungrouped },
    ...draft.groups.map((g) => ({ value: g.id, label: PUBLISH_COPY.content.groupOption(g.name, g.id) })),
  ];

  return (
    <div ref={reflow} className={styles.body}>
      <Tabs<ConfigTab>
        id={tabsId}
        value={tab}
        onChange={onTab}
        variant="pill"
        size="sm"
        ariaLabel={PUBLISH_COPY.sectionTabs.ariaLabel}
        items={[
          { value: "basics", label: PUBLISH_COPY.sectionTabs.basics },
          { value: "content", label: PUBLISH_COPY.sectionTabs.content },
          { value: "groups", label: PUBLISH_COPY.sectionTabs.groups },
          { value: "release", label: PUBLISH_COPY.sectionTabs.release },
        ]}
      />

      <TabPanel tabsId={tabsId} value={tab} motion="card">
        {tab === "basics" && (
          <div className={styles.body}>
            <div className={styles.grid2} data-compact={compact ? "" : undefined}>
              <Field
                label={PUBLISH_COPY.basics.packIdLabel}
                hint={packIdLocked ? PUBLISH_COPY.basics.packIdLockedHint : PUBLISH_COPY.basics.packIdHint}
                error={packIdError}
              >
                <TextInput
                  value={draft.packId}
                  onChange={(packId) => onDraft({ ...draft, packId })}
                  placeholder={PUBLISH_COPY.basics.packIdPlaceholder}
                  disabled={packIdLocked}
                  maxLength={64}
                  data-autofocus=""
                />
              </Field>
              <Field label={PUBLISH_COPY.basics.nameLabel}>
                <TextInput
                  value={draft.name}
                  onChange={(name) => onDraft({ ...draft, name })}
                  placeholder={PUBLISH_COPY.basics.namePlaceholder}
                  maxLength={64}
                />
              </Field>
            </div>

            <Field label={PUBLISH_COPY.basics.manifestUrlLabel} hint={PUBLISH_COPY.basics.manifestUrlHint} error={manifestError}>
              <TextInput
                value={draft.manifestUrl}
                onChange={(manifestUrl) => onDraft({ ...draft, manifestUrl })}
                placeholder={PUBLISH_COPY.basics.manifestUrlPlaceholder}
                type="url"
              />
            </Field>

            <Field label={PUBLISH_COPY.basics.filesBaseLabel} optional hint={PUBLISH_COPY.basics.filesBaseHint} error={filesBaseError}>
              <TextInput
                value={draft.filesBase}
                onChange={(filesBase) => onDraft({ ...draft, filesBase })}
                placeholder={PUBLISH_COPY.basics.filesBasePlaceholder}
                type="url"
              />
            </Field>

            <Toggle
              checked={draft.selfHostAll}
              onChange={(selfHostAll) => onDraft({ ...draft, selfHostAll })}
              label={PUBLISH_COPY.basics.selfHostAllLabel}
              description={PUBLISH_COPY.basics.selfHostAllHint}
            />

            <div className={styles.grid2} data-compact={compact ? "" : undefined}>
              <Field label={PUBLISH_COPY.basics.versionLabel} optional>
                <TextInput
                  value={draft.version}
                  onChange={(version) => onDraft({ ...draft, version })}
                  placeholder={PUBLISH_COPY.basics.versionPlaceholder}
                  maxLength={64}
                />
              </Field>
              <Field label={PUBLISH_COPY.basics.homepageLabel} optional error={homepageError}>
                <TextInput
                  value={draft.homepage}
                  onChange={(homepage) => onDraft({ ...draft, homepage })}
                  placeholder={PUBLISH_COPY.basics.homepagePlaceholder}
                  type="url"
                />
              </Field>
            </div>

            <Field label={PUBLISH_COPY.basics.summaryLabel} optional>
              <Textarea
                value={draft.summary}
                onChange={(summary) => onDraft({ ...draft, summary })}
                placeholder={PUBLISH_COPY.basics.summaryPlaceholder}
                rows={2}
                maxLength={500}
              />
            </Field>

            <Field label={PUBLISH_COPY.basics.notesLabel} optional>
              <Textarea
                value={draft.notes}
                onChange={(notes) => onDraft({ ...draft, notes })}
                placeholder={PUBLISH_COPY.basics.notesPlaceholder}
                rows={3}
                maxLength={4000}
              />
            </Field>
          </div>
        )}

        {tab === "content" && (
          <div className={styles.body}>
            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.content.dirsTitle}</SectionTitle>
              <p className={styles.hint}>{PUBLISH_COPY.content.dirsHint}</p>
              <ul className={styles.entryList}>
                {preview.entries.map((entry) => {
                  const present = entry.files > 0;
                  const checked = draft.include.has(entry.entry);
                  const policy = draft.policies[entry.entry] ?? entry.policy;
                  const policyOptions: SelectOption<SyncPolicy>[] = entry.allowed.map((p) => ({
                    value: p,
                    label: PUBLISH_COPY.content.policyLabel[p],
                  }));
                  return (
                    <li key={entry.entry} className={styles.entryRow} data-compact={compact ? "" : undefined}>
                      <Checkbox
                        checked={checked}
                        onChange={(on) => toggleInclude(entry.entry, on)}
                        label={PUBLISH_COPY.content.entries[entry.entry] ?? entry.entry}
                      />
                      <span className={styles.entryStat} data-disabled={!present ? "" : undefined}>
                        {present ? PUBLISH_COPY.content.entryStat(entry.files, entry.bytes) : PUBLISH_COPY.content.emptyEntry}
                      </span>
                      <Select<SyncPolicy>
                        value={policy}
                        onChange={(next) => setPolicy(entry.entry, next)}
                        options={policyOptions}
                        size="sm"
                        disabled={!checked}
                        ariaLabel={PUBLISH_COPY.content.policyAria(entry.entry)}
                        className={styles.policySelect}
                      />
                    </li>
                  );
                })}
              </ul>
              <p className={styles.hint}>{PUBLISH_COPY.content.policyHint}</p>
            </section>

            <section className={styles.block}>
              <div className={styles.fileHeader}>
                <div>
                  <SectionTitle level={3}>{PUBLISH_COPY.content.filesTitle}</SectionTitle>
                  <p className={styles.hint}>{PUBLISH_COPY.content.filesSummary(includedFiles.length, platformCount, ownerCount)}</p>
                </div>
                <Button variant="ghost" size="sm" aria-expanded={filesOpen} onClick={() => onFilesOpen(!filesOpen)}>
                  {filesOpen ? PUBLISH_COPY.content.hideFiles : PUBLISH_COPY.content.showFiles}
                </Button>
              </div>
              <Appear>
                {restrictedCount > 0 && (
                  <Callout key="restricted" tone="info" fullText>
                    {PUBLISH_COPY.content.restrictedNote(restrictedCount)}
                  </Callout>
                )}
              </Appear>
              <Appear>
                {filesOpen && (
                  <div key="files-panel">
                    {includedFiles.length === 0 ? (
                      <p className={styles.hint}>{PUBLISH_COPY.content.noIncludedFiles}</p>
                    ) : (
                      <ul className={styles.fileList} aria-label={PUBLISH_COPY.content.filesTitle}>
                        {includedFiles.map((file) => {
                          const assigned = draft.fileGroups[file.path] ?? UNGROUPED_VALUE;
                          return (
                            <li key={file.path} className={styles.fileRow} data-compact={compact ? "" : undefined}>
                              <span className={styles.filePath} title={file.path}>
                                {file.path}
                              </span>
                              <span className={styles.fileSize}>{formatBytes(file.size)}</span>
                              <Tag size="sm" tone={effectiveSource(file, draft.selfHostAll) === "platform" ? "info" : "warn"}>
                                {PUBLISH_COPY.content.sourceLabel[effectiveSource(file, draft.selfHostAll)]}
                              </Tag>
                              {draft.groups.length > 0 && (
                                <Select<string>
                                  value={assigned}
                                  onChange={(gid) => setFileGroup(file.path, gid)}
                                  options={groupOptions}
                                  size="sm"
                                  ariaLabel={PUBLISH_COPY.content.fileGroupAria(file.path)}
                                  className={styles.fileGroupSelect}
                                />
                              )}
                            </li>
                          );
                        })}
                      </ul>
                    )}
                  </div>
                )}
              </Appear>
            </section>
          </div>
        )}

        {tab === "groups" && (
          <div className={styles.body}>
            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.groups.title}</SectionTitle>
              <p className={styles.hint}>{PUBLISH_COPY.groups.hint}</p>
              <div className={styles.subPanel}>
                <div className={styles.grid2} data-compact={compact ? "" : undefined}>
                  <Field label={PUBLISH_COPY.groups.idLabel}>
                    <TextInput value={groupForm.id} onChange={groupForm.onId} placeholder={PUBLISH_COPY.groups.idPlaceholder} maxLength={32} />
                  </Field>
                  <Field label={PUBLISH_COPY.groups.nameLabel}>
                    <TextInput value={groupForm.name} onChange={groupForm.onName} placeholder={PUBLISH_COPY.groups.namePlaceholder} maxLength={32} />
                  </Field>
                </div>
                <Field label={PUBLISH_COPY.groups.summaryLabel} optional>
                  <TextInput value={groupForm.summary} onChange={groupForm.onSummary} placeholder={PUBLISH_COPY.groups.summaryPlaceholder} maxLength={200} />
                </Field>
                <div className={styles.inlineActions}>
                  <Checkbox checked={groupForm.isDefault} onChange={groupForm.onDefault} label={PUBLISH_COPY.groups.defaultLabel} />
                  <Button variant="secondary" size="sm" icon="plus" onClick={groupForm.onAdd}>
                    {PUBLISH_COPY.groups.addGroup}
                  </Button>
                </div>
                {groupForm.error !== null && <WarnNote>{groupForm.error}</WarnNote>}
              </div>

              {draft.groups.length === 0 ? (
                <p className={styles.hint}>{PUBLISH_COPY.groups.emptyGroups}</p>
              ) : (
                <ul className={styles.itemList}>
                  {draft.groups.map((group) => (
                    <li key={group.id} className={styles.itemRow}>
                      <div className={styles.itemMeta}>
                        <div className={styles.itemTitleRow}>
                          <span className={styles.itemTitle}>{group.name}</span>
                          <span className={styles.mono}>{group.id}</span>
                          {group.default && (
                            <Tag size="sm" tone="accent">
                              {PUBLISH_COPY.groups.defaultTag}
                            </Tag>
                          )}
                        </div>
                        {group.summary !== null && <span className={styles.hint}>{group.summary}</span>}
                      </div>
                      <Button variant="ghost" size="sm" onClick={() => groupForm.onRemove(group.id)}>
                        {PUBLISH_COPY.groups.removeGroup}
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </section>

            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.groups.serversTitle}</SectionTitle>
              <p className={styles.hint}>{PUBLISH_COPY.groups.serversHint}</p>
              <div className={styles.subPanel}>
                <div className={styles.grid2} data-compact={compact ? "" : undefined}>
                  <Field label={PUBLISH_COPY.groups.serverNameLabel}>
                    <TextInput value={serverForm.name} onChange={serverForm.onName} placeholder={PUBLISH_COPY.groups.serverNamePlaceholder} maxLength={64} />
                  </Field>
                  <Field label={PUBLISH_COPY.groups.serverAddressLabel}>
                    <TextInput value={serverForm.address} onChange={serverForm.onAddress} placeholder={PUBLISH_COPY.groups.serverAddressPlaceholder} />
                  </Field>
                </div>
                <div className={styles.inlineActions}>
                  <Button variant="secondary" size="sm" icon="plus" onClick={serverForm.onAdd}>
                    {PUBLISH_COPY.groups.addServer}
                  </Button>
                </div>
                {serverForm.error !== null && <WarnNote>{serverForm.error}</WarnNote>}
              </div>

              {draft.servers.length === 0 ? (
                <p className={styles.hint}>{PUBLISH_COPY.groups.emptyServers}</p>
              ) : (
                <ul className={styles.itemList}>
                  {draft.servers.map((srv, idx) => (
                    <li key={`${srv.address}-${idx}`} className={styles.itemRow}>
                      <div className={styles.itemMeta}>
                        <span className={styles.itemTitle}>{srv.name}</span>
                        <span className={styles.mono}>{srv.address}</span>
                      </div>
                      <Button variant="ghost" size="sm" onClick={() => serverForm.onRemove(idx)}>
                        {PUBLISH_COPY.groups.removeGroup}
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </div>
        )}

        {tab === "release" && (
          <div className={styles.body}>
            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.release.validTitle}</SectionTitle>
              <Toggle
                checked={draft.validDaysEnabled}
                onChange={(validDaysEnabled) => onDraft({ ...draft, validDaysEnabled })}
                label={PUBLISH_COPY.release.validToggle}
                description={PUBLISH_COPY.release.validHint}
              />
              {draft.validDaysEnabled && (
                <Field label={PUBLISH_COPY.release.validDaysLabel} error={validDaysError}>
                  <TextInput
                    value={draft.validDays}
                    onChange={(validDays) => onDraft({ ...draft, validDays })}
                    placeholder={PUBLISH_COPY.release.validDaysPlaceholder}
                    suffix={PUBLISH_COPY.release.validDaysSuffix}
                  />
                </Field>
              )}
            </section>

            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.release.recommendedTitle}</SectionTitle>
              <div className={styles.grid2} data-compact={compact ? "" : undefined}>
                <Field label={PUBLISH_COPY.release.memoryLabel} optional>
                  <TextInput
                    value={draft.memoryMb}
                    onChange={(memoryMb) => onDraft({ ...draft, memoryMb })}
                    placeholder={PUBLISH_COPY.release.memoryPlaceholder}
                    suffix={PUBLISH_COPY.release.memorySuffix}
                  />
                </Field>
                <Field label={PUBLISH_COPY.release.javaLabel} optional>
                  <TextInput
                    value={draft.javaMajor}
                    onChange={(javaMajor) => onDraft({ ...draft, javaMajor })}
                    placeholder={PUBLISH_COPY.release.javaPlaceholder}
                  />
                </Field>
              </div>
            </section>

            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.release.lifecycleTitle}</SectionTitle>
              <Checkbox checked={draft.retired} onChange={(retired) => onDraft({ ...draft, retired })} label={PUBLISH_COPY.release.retiredLabel} />
              <p className={styles.hint}>{PUBLISH_COPY.release.retiredHint}</p>
              <Field label={PUBLISH_COPY.release.movedToLabel} optional hint={PUBLISH_COPY.release.movedToHint} error={movedToError}>
                <TextInput
                  value={draft.movedTo}
                  onChange={(movedTo) => onDraft({ ...draft, movedTo })}
                  placeholder={PUBLISH_COPY.release.movedToPlaceholder}
                  type="url"
                />
              </Field>
            </section>
          </div>
        )}
      </TabPanel>
    </div>
  );
}

interface PublishKeyAndOutputStepProps {
  compact: boolean;
  publisher: PublisherDto | null;
  firstKeyMode: FirstKeyMode;
  onFirstKeyMode(mode: FirstKeyMode): void;
  managePanel: ManageKeyPanel;
  onManagePanel(panel: ManageKeyPanel): void;
  createPassphrase: string;
  onCreatePassphrase(v: string): void;
  createPassphraseConfirm: string;
  onCreatePassphraseConfirm(v: string): void;
  createBackupPath: string;
  onCreateBackupPath(v: string): void;
  onPickCreateBackup(): void;
  createKeyReason: string | undefined;
  onCreateKey(): void;
  importPath: string;
  onImportPath(v: string): void;
  onPickImportPath(): void;
  importPassphrase: string;
  onImportPassphrase(v: string): void;
  importLink: string;
  onImportLink(v: string): void;
  importKeyReason: string | undefined;
  onImportBackup(): void;
  rotateOldPath: string;
  onRotateOldPath(v: string): void;
  onPickRotateOldPath(): void;
  rotatePassphrase: string;
  onRotatePassphrase(v: string): void;
  rotateNewPath: string;
  onRotateNewPath(v: string): void;
  onPickRotateNewPath(): void;
  rotateKeyReason: string | undefined;
  onRotateKey(): void;
  keyBusy: boolean;
  keyNotice: string | null;
  actionError: string | null;
  destination: string;
  onDestination(v: string): void;
  onPickDestination(): void;
  signPassphrase: string;
  onSignPassphrase(v: string): void;
}

function PublishKeyAndOutputStep(props: PublishKeyAndOutputStepProps) {
  const { publisher, compact } = props;
  const keyReady = publisher !== null && publisher.backup_exported;

  return (
    <div className={styles.body}>
      {props.actionError !== null && (
        <Callout tone="danger" announce fullText>
          {props.actionError}
        </Callout>
      )}
      {props.keyNotice !== null && (
        <Callout tone="ok" announce fullText>
          {props.keyNotice}
        </Callout>
      )}

      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.key.sectionTitle}</SectionTitle>

        {!keyReady ? (
          <>
            <Callout tone="warn" fullText>
              {PUBLISH_COPY.key.needBackupBanner}
            </Callout>

            <SegmentedControl<FirstKeyMode>
              value={props.firstKeyMode}
              onChange={props.onFirstKeyMode}
              size="md"
              ariaLabel={PUBLISH_COPY.key.sectionTitle}
              options={[
                { value: "create", label: PUBLISH_COPY.key.createTab, icon: "key" },
                { value: "import", label: PUBLISH_COPY.key.importTab, icon: "folder-open" },
              ]}
            />

            {props.firstKeyMode === "create" ? (
              <div className={styles.subPanel}>
                <div className={styles.grid2} data-compact={compact ? "" : undefined}>
                  <Field label={PUBLISH_COPY.key.passphraseLabel}>
                    <TextInput
                      type="password"
                      value={props.createPassphrase}
                      onChange={props.onCreatePassphrase}
                      placeholder={PUBLISH_COPY.key.passphrasePlaceholder}
                      autoComplete="new-password"
                      spellCheck={false}
                      data-autofocus=""
                    />
                  </Field>
                  <Field
                    label={PUBLISH_COPY.key.passphraseConfirmLabel}
                    error={
                      props.createPassphraseConfirm !== "" && props.createPassphrase !== props.createPassphraseConfirm
                        ? PUBLISH_COPY.key.passphraseMismatch
                        : undefined
                    }
                  >
                    <TextInput
                      type="password"
                      value={props.createPassphraseConfirm}
                      onChange={props.onCreatePassphraseConfirm}
                      placeholder={PUBLISH_COPY.key.passphraseConfirmPlaceholder}
                      autoComplete="new-password"
                      spellCheck={false}
                    />
                  </Field>
                </div>
                <p className={styles.hint}>{PUBLISH_COPY.key.passphraseSecurityNote}</p>

                <Field label={PUBLISH_COPY.key.backupSaveLabel}>
                  <div className={styles.pathRow}>
                    <TextInput
                      value={props.createBackupPath}
                      onChange={props.onCreateBackupPath}
                      placeholder={PUBLISH_COPY.key.backupSavePlaceholder}
                    />
                    <Button variant="secondary" size="md" icon="folder" onClick={props.onPickCreateBackup}>
                      {PUBLISH_COPY.key.chooseSavePath}
                    </Button>
                  </div>
                </Field>

                <div className={styles.inlineActions}>
                  <Button
                    variant="secondary"
                    icon="key"
                    loading={props.keyBusy}
                    disabledReason={props.createKeyReason}
                    onClick={props.onCreateKey}
                  >
                    {props.keyBusy ? PUBLISH_COPY.key.creatingAction : PUBLISH_COPY.key.createAction}
                  </Button>
                </div>
              </div>
            ) : (
              <ImportBackupPanel
                importPath={props.importPath}
                onImportPath={props.onImportPath}
                onPickImportPath={props.onPickImportPath}
                importPassphrase={props.importPassphrase}
                onImportPassphrase={props.onImportPassphrase}
                importLink={props.importLink}
                onImportLink={props.onImportLink}
                importKeyReason={props.importKeyReason}
                keyBusy={props.keyBusy}
                onImportBackup={props.onImportBackup}
              />
            )}
          </>
        ) : (
          <>
            <Inset as="section">
              <KV
                rows={[
                  { label: PUBLISH_COPY.key.readyFingerprint, value: <span className={styles.mono}>{publisher.signer.fingerprint}</span> },
                  { label: PUBLISH_COPY.key.readyEpochSerial, value: PUBLISH_COPY.key.readyEpochSerialValue(publisher.epoch, publisher.serial) },
                  { label: PUBLISH_COPY.key.readyBackupKeys, value: PUBLISH_COPY.key.readyBackupKeysValue(publisher.backup_keys.length) },
                  { label: PUBLISH_COPY.key.readyBackupStatus, value: PUBLISH_COPY.key.readyBackupExported },
                ]}
              />
            </Inset>
            <p className={styles.hint}>{PUBLISH_COPY.key.manageHint}</p>
            <div className={styles.inlineActions}>
              <Button
                variant="ghost"
                size="sm"
                icon="folder-open"
                onClick={() => props.onManagePanel(props.managePanel === "import" ? "none" : "import")}
              >
                {props.managePanel === "import" ? PUBLISH_COPY.key.closePanel : PUBLISH_COPY.key.openImport}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                icon="refresh"
                onClick={() => props.onManagePanel(props.managePanel === "rotate" ? "none" : "rotate")}
              >
                {props.managePanel === "rotate" ? PUBLISH_COPY.key.closePanel : PUBLISH_COPY.key.openRotate}
              </Button>
            </div>

            {props.managePanel === "import" && (
              <ImportBackupPanel
                importPath={props.importPath}
                onImportPath={props.onImportPath}
                onPickImportPath={props.onPickImportPath}
                importPassphrase={props.importPassphrase}
                onImportPassphrase={props.onImportPassphrase}
                importLink={props.importLink}
                onImportLink={props.onImportLink}
                importKeyReason={props.importKeyReason}
                keyBusy={props.keyBusy}
                onImportBackup={props.onImportBackup}
              />
            )}

            {props.managePanel === "rotate" && (
              <div className={styles.subPanel}>
                <SectionTitle level={3}>{PUBLISH_COPY.key.rotateTitle}</SectionTitle>
                <WarnNote>{PUBLISH_COPY.key.rotateWarning}</WarnNote>
                <Field label={PUBLISH_COPY.key.rotateOldBackupLabel}>
                  <div className={styles.pathRow}>
                    <TextInput
                      value={props.rotateOldPath}
                      onChange={props.onRotateOldPath}
                      placeholder={PUBLISH_COPY.key.importPathPlaceholder}
                    />
                    <Button variant="secondary" size="md" icon="folder-open" onClick={props.onPickRotateOldPath}>
                      {PUBLISH_COPY.key.chooseBackupFile}
                    </Button>
                  </div>
                </Field>
                <Field label={PUBLISH_COPY.key.passphraseLabel}>
                  <TextInput
                    type="password"
                    value={props.rotatePassphrase}
                    onChange={props.onRotatePassphrase}
                    placeholder={PUBLISH_COPY.key.passphrasePlaceholder}
                    autoComplete="current-password"
                    spellCheck={false}
                  />
                </Field>
                <Field label={PUBLISH_COPY.key.rotateNewBackupLabel}>
                  <div className={styles.pathRow}>
                    <TextInput
                      value={props.rotateNewPath}
                      onChange={props.onRotateNewPath}
                      placeholder={PUBLISH_COPY.key.backupSavePlaceholder}
                    />
                    <Button variant="secondary" size="md" icon="folder" onClick={props.onPickRotateNewPath}>
                      {PUBLISH_COPY.key.chooseSavePath}
                    </Button>
                  </div>
                </Field>
                <div className={styles.inlineActions}>
                  <Button
                    variant="secondary"
                    icon="refresh"
                    loading={props.keyBusy}
                    disabledReason={props.rotateKeyReason}
                    onClick={props.onRotateKey}
                  >
                    {props.keyBusy ? PUBLISH_COPY.key.rotatingAction : PUBLISH_COPY.key.rotateAction}
                  </Button>
                </div>
              </div>
            )}
          </>
        )}
      </section>

      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.output.sectionTitle}</SectionTitle>
        <Field label={PUBLISH_COPY.output.destinationLabel} hint={PUBLISH_COPY.output.destinationHint}>
          <div className={styles.pathRow}>
            <TextInput
              value={props.destination}
              onChange={props.onDestination}
              placeholder={PUBLISH_COPY.output.destinationPlaceholder}
            />
            <Button variant="secondary" size="md" icon="folder-open" onClick={props.onPickDestination}>
              {PUBLISH_COPY.output.chooseFolder}
            </Button>
          </div>
        </Field>
        <Field label={PUBLISH_COPY.output.signPassphraseLabel} hint={PUBLISH_COPY.output.signPassphraseHint}>
          <TextInput
            type="password"
            value={props.signPassphrase}
            onChange={props.onSignPassphrase}
            placeholder={PUBLISH_COPY.output.signPassphrasePlaceholder}
            autoComplete="current-password"
            spellCheck={false}
          />
        </Field>
      </section>
    </div>
  );
}

interface ImportBackupPanelProps {
  importPath: string;
  onImportPath(v: string): void;
  onPickImportPath(): void;
  importPassphrase: string;
  onImportPassphrase(v: string): void;
  importLink: string;
  onImportLink(v: string): void;
  importKeyReason: string | undefined;
  keyBusy: boolean;
  onImportBackup(): void;
}

function ImportBackupPanel(props: ImportBackupPanelProps) {
  return (
    <div className={styles.subPanel}>
      <SectionTitle level={3}>{PUBLISH_COPY.key.importTitle}</SectionTitle>
      <Field label={PUBLISH_COPY.key.importPathLabel}>
        <div className={styles.pathRow}>
          <TextInput value={props.importPath} onChange={props.onImportPath} placeholder={PUBLISH_COPY.key.importPathPlaceholder} />
          <Button variant="secondary" size="md" icon="folder-open" onClick={props.onPickImportPath}>
            {PUBLISH_COPY.key.chooseBackupFile}
          </Button>
        </div>
      </Field>
      <Field label={PUBLISH_COPY.key.passphraseLabel}>
        <TextInput
          type="password"
          value={props.importPassphrase}
          onChange={props.onImportPassphrase}
          placeholder={PUBLISH_COPY.key.passphrasePlaceholder}
          autoComplete="current-password"
          spellCheck={false}
        />
      </Field>
      <Field label={PUBLISH_COPY.key.importLinkLabel}>
        <TextInput value={props.importLink} onChange={props.onImportLink} placeholder={PUBLISH_COPY.key.importLinkPlaceholder} />
      </Field>
      <div className={styles.inlineActions}>
        <Button variant="secondary" icon="folder-open" loading={props.keyBusy} disabledReason={props.importKeyReason} onClick={props.onImportBackup}>
          {props.keyBusy ? PUBLISH_COPY.key.importingAction : PUBLISH_COPY.key.importAction}
        </Button>
      </div>
    </div>
  );
}
