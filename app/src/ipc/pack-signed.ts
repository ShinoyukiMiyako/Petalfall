// 自托管签名整合包订阅与发布：预览、订阅、重新订阅、状态管理、发布钥匙与发布工具的 IPC 契约。
// 第三方提供的文字（名称、说明、更新日志、组名、服务器名、路径）原样给出，界面显示前需经第三方文字过滤并标明来源。

import { invoke } from "./bridge";
import { MODPACK_SYNC_ERROR } from "./modpack-sync";

export const SIGNED_MODES = ["auto", "ask"] as const;
export type SignedMode = (typeof SIGNED_MODES)[number];

export const SYNC_POLICIES = ["managed", "soft", "seed"] as const;
export type SyncPolicy = (typeof SYNC_POLICIES)[number];

export const FILE_SOURCES = ["platform", "owner"] as const;
export type FileSource = (typeof FILE_SOURCES)[number];

export interface SignerDto {
  key: string;
  key_id: string;
  fingerprint: string;
}

export interface SignedHostDto {
  host: string;
  encrypted: boolean;
  lan: boolean;
  role: "manifest" | "files";
}

export interface SignedGroupDto {
  id: string;
  name: string;
  summary: string | null;
  default: boolean;
  files: number;
  bytes: number;
  /** 组内依赖「自动下载受限的 CurseForge 文件」的文件数。 */
  restricted_files: number;
}

export interface SignedServerDto {
  name: string;
  address: string;
}

export interface OwnerFileDto {
  path: string;
  size: number;
  group: string | null;
}

export interface SignedReleaseDto {
  epoch: number;
  serial: number;
  version: string | null;
  published_at: string | null;
  notes: string | null;
  valid_until: string | null;
  expired: boolean;
}

export interface SignedPreviewDto {
  digest: string;
  manifest_url: string;
  signer: SignerDto;
  /** 第三方文字，后端已过滤；界面需标明为服主提供的文字。 */
  pack: { id: string; name: string; summary: string | null; homepage: string | null };
  release: SignedReleaseDto;
  minecraft: string;
  loader: { kind: "fabric" | "quilt" | "forge" | "neoforge"; version: string } | null;
  /** 只列非平台主机。 */
  hosts: SignedHostDto[];
  platform_files: { count: number; bytes: number };
  owner_files: { count: number; bytes: number; jars: OwnerFileDto[] };
  platform_checked: boolean;
  /** 不属于任何可选组、依赖「自动下载受限的 CurseForge 文件」的文件数；可选组内的见各组的 restricted_files。 */
  restricted_files: number;
  groups: SignedGroupDto[];
  servers: SignedServerDto[];
  recommended: { memory_mb: number | null; java_major: number | null };
  suggested_name: string;
}

export interface SignedResubscribePreviewDto {
  old_signer: SignerDto;
  old_manifest_url: string;
  next: SignedPreviewDto;
}

/** 卡片状态只由本机绑定与已见清单算出；签名验不过、签名者未获背书、需要更新应用这几种失败只经下面的 SignedBlock 报出。 */
export const SIGNED_STATES = [
  "ok",
  "update_available",
  "groups_pending",
  "paused",
  "expired",
  "retired",
  "moved",
  "signer_revoked",
] as const;
export type SignedState = (typeof SIGNED_STATES)[number];

export interface SignedStatusDto {
  manifest_url: string;
  signer: SignerDto;
  epoch: number;
  mode: SignedMode;
  paused: boolean;
  applied_serial: number | null;
  seen_serial: number | null;
  seen_version: string | null;
  groups: SignedGroupDto[];
  selected_groups: string[];
  state: SignedState;
  /** 最近一次检查时整合包服务器有回应的时刻（Unix 毫秒），随订阅记录落盘；订阅后还没检查过为 null。 */
  checked_at: number | null;
  /** 有新版本可以应用时，服主为这一版写的更新说明（后端已过滤，保留换行）；没有新版本或服主没写时为 null。 */
  update_notes: string | null;
}

/** 启动前检查结果中附带的签名档信息（字段名 signed，非签名档实例为 null）。 */
export type SignedConfirmReason =
  | { kind: "new_hosts"; hosts: SignedHostDto[] }
  | { kind: "game_changed"; from: { minecraft: string; loader: string | null }; to: { minecraft: string; loader: string | null } }
  | { kind: "ask_mode"; serial: number; version: string | null }
  /** 整合包版本没变，只是改选了可选组；两项都是组名。 */
  | { kind: "groups_changed"; added: string[]; removed: string[] };

export type SignedBlock =
  | { kind: "signature_invalid" }
  | { kind: "unknown_signer"; key_id: string | null }
  | { kind: "signer_revoked" }
  | { kind: "needs_newer_launcher"; capabilities: string[] }
  | { kind: "restricted_files_disabled"; count: number }
  | { kind: "http_only_downloads"; path: string };

export type SignedNotice =
  | { kind: "unreachable"; serial: number | null; ask: boolean }
  | { kind: "expired"; valid_until: string }
  | { kind: "retired" }
  | { kind: "moved"; to: string }
  | { kind: "signer_rotated"; signer: SignerDto }
  | { kind: "new_groups"; groups: SignedGroupDto[] };

export interface SignedCheckDto {
  confirm: SignedConfirmReason[];
  block: SignedBlock | null;
  notices: SignedNotice[];
  /** 有新版本待应用时，服主为这一版写的更新说明（后端已过滤，保留换行）；只是重新对齐已应用的版本时为 null。 */
  update_notes: string | null;
}

export interface PublisherDto {
  pack_id: string;
  signer: SignerDto;
  backup_keys: SignerDto[];
  epoch: number;
  serial: number;
  manifest_url: string | null;
  files_base: string | null;
  backup_exported: boolean;
}

export interface PublishDirDto {
  entry: string;
  policy: SyncPolicy;
  allowed: SyncPolicy[];
  files: number;
  bytes: number;
  included: boolean;
}

export interface PublishFileDto {
  path: string;
  size: number;
  source: FileSource;
  group: string | null;
  /** 平台文件里作者不允许第三方分发的 CurseForge 文件：订阅者需开启「自动下载受限的 CurseForge 文件」才能下载。 */
  restricted: boolean;
}

export interface PublishGroupArg {
  id: string;
  name: string;
  summary: string | null;
  default: boolean;
}

export interface PublishOptionsArg {
  pack_id: string;
  name: string;
  summary: string | null;
  homepage: string | null;
  manifest_url: string;
  files_base: string | null;
  include: string[];
  policies: Record<string, SyncPolicy>;
  groups: PublishGroupArg[];
  file_groups: Record<string, string>;
  servers: SignedServerDto[];
  version: string | null;
  notes: string | null;
  valid_days: number | null;
  retired: boolean;
  moved_to: string | null;
  memory_mb: number | null;
  java_major: number | null;
  self_host_all: boolean;
}

export interface PublishPreviewDto {
  instance_id: string;
  minecraft: string;
  loader: { kind: string; version: string } | null;
  entries: PublishDirDto[];
  files: PublishFileDto[];
  saved: PublishOptionsArg | null;
  publisher: PublisherDto | null;
  /** 此刻无法发布的原因（实例不完整、无法识别版本等），已按界面语言写成一句；可发布为 null。 */
  blocked: string | null;
}

/** 后端给的发布预览：blocked 与命令错误同形状，错误码为 modpack_export_unsupported。 */
export type PublishPreviewWire = Omit<PublishPreviewDto, "blocked"> & { blocked: { code: string; message: string; detail?: unknown } | null };

export interface PublishOutcomeDto {
  destination: string;
  epoch: number;
  serial: number;
  link: string;
  new_files: number;
  new_bytes: number;
  platform_files: number;
  owner_files: number;
}

export interface SubscribeSignedOutcomeDto {
  instance_id: string;
  /** 没下完、先放过的资源文件数，启动前会再补；一个都没缺时没有这个键。 */
  missing_assets?: number;
}

export interface SubscribeSignedArgs {
  taskId: string;
  gameDir: string;
  link: string;
  digest: string;
  name: string | null;
  groups: string[];
  pinServers: number[];
  mode: SignedMode;
}

export interface PublishPackArgs {
  taskId: string;
  gameDir: string;
  id: string;
  options: PublishOptionsArg;
  passphrase: string;
  destination: string;
}

export const PACK_SIGNED_ERROR = {
  linkInvalid: "signed_link_invalid",
  manifestUnreachable: "signed_manifest_unreachable",
  manifestInvalid: "signed_manifest_invalid",
  needsNewerLauncher: "signed_needs_newer_launcher",
  signatureInvalid: "signed_signature_invalid",
  unknownSigner: "signed_unknown_signer",
  signerRevoked: "signed_signer_revoked",
  previewStale: "signed_preview_stale",
  hostRefused: "signed_host_refused",
  notSubscribed: "signed_not_subscribed",
  restrictedFilesDisabled: "signed_restricted_files_disabled",
  httpOnlyDownloads: "signed_http_only_downloads",
  /** 复用既有隔离关闭错误码，不另起重复码。 */
  isolationOff: MODPACK_SYNC_ERROR.isolationOff,
  passphraseWrong: "publisher_passphrase_wrong",
  backupRequired: "publisher_backup_required",
  backupInvalid: "publisher_backup_invalid",
  keyMismatch: "publisher_key_mismatch",
  publisherExists: "publisher_exists",
  epochExhausted: "publisher_epoch_exhausted",
  keyFailed: "publisher_key_failed",
  signerCorrupt: "publisher_signer_corrupt",
  destinationNotEmpty: "publish_destination_not_empty",
} as const;

export const SUBSCRIBE_SIGNED_COMMAND = "subscribe_signed";
export const PUBLISH_PACK_COMMAND = "publish_pack";

// ---------------------------------------------------------------- 订阅与状态

export const previewSignedSubscription = (link: string): Promise<SignedPreviewDto> =>
  invoke<SignedPreviewDto>("preview_signed_subscription", { link });

export const subscribeSigned = (args: SubscribeSignedArgs): Promise<SubscribeSignedOutcomeDto> =>
  invoke<SubscribeSignedOutcomeDto>(SUBSCRIBE_SIGNED_COMMAND, { ...args });

export const previewSignedResubscribe = (id: string, link: string): Promise<SignedResubscribePreviewDto> =>
  invoke<SignedResubscribePreviewDto>("preview_signed_resubscribe", { id, link });

export const resubscribeSigned = (id: string, link: string, digest: string): Promise<SignedStatusDto> =>
  invoke<SignedStatusDto>("resubscribe_signed", { id, link, digest });

export const getSignedStatus = (id: string): Promise<SignedStatusDto | null> =>
  invoke<SignedStatusDto | null>("get_signed_status", { id });

export const setSignedMode = (id: string, mode: SignedMode): Promise<SignedStatusDto> =>
  invoke<SignedStatusDto>("set_signed_mode", { id, mode });

/** 解除回到上一版留下的暂停，更新模式不变。 */
export const resumeSignedUpdates = (id: string): Promise<SignedStatusDto> => invoke<SignedStatusDto>("resume_signed_updates", { id });

export const setSignedGroups = (id: string, groups: string[]): Promise<SignedStatusDto> =>
  invoke<SignedStatusDto>("set_signed_groups", { id, groups });

export const unsubscribeSigned = (id: string, disablePackMods: boolean): Promise<null> =>
  invoke<null>("unsubscribe_signed", { id, disablePackMods });

// ---------------------------------------------------------------- 发布钥匙

export const getPublisherForInstance = (id: string): Promise<PublisherDto | null> =>
  invoke<PublisherDto | null>("get_publisher_for_instance", { id });

/** 为实例生成发布密钥，标识取 options.pack_id；成功后后端把 options 记进实例，再打开发布弹窗时预览能认出这把密钥。 */
export const createPublisherKey = (
  id: string,
  options: PublishOptionsArg,
  passphrase: string,
  backupDestination: string,
): Promise<PublisherDto> => invoke<PublisherDto>("create_publisher_key", { id, options, passphrase, backupDestination });

/** 为实例从备份文件恢复发布密钥；成功后后端把 options 记进实例、标识换成备份里的，再打开发布弹窗时预览能认出这把密钥。 */
export const importPublisherBackup = (
  id: string,
  options: PublishOptionsArg,
  path: string,
  passphrase: string,
  link: string,
): Promise<PublisherDto> => invoke<PublisherDto>("import_publisher_backup", { id, options, path, passphrase, link });

export const rotatePublisherKey = (
  packId: string,
  backupPath: string,
  passphrase: string,
  newBackupDestination: string,
): Promise<PublisherDto> =>
  invoke<PublisherDto>("rotate_publisher_key", { packId, backupPath, passphrase, newBackupDestination });

// ---------------------------------------------------------------- 发布工具

export const previewPackPublish = (id: string): Promise<PublishPreviewWire> =>
  invoke<PublishPreviewWire>("preview_pack_publish", { id });

export const publishPack = (args: PublishPackArgs): Promise<PublishOutcomeDto> =>
  invoke<PublishOutcomeDto>(PUBLISH_PACK_COMMAND, { ...args });
