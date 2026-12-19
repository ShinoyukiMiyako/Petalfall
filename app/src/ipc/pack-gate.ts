// 整合包启动前自动对齐、平台链接订阅、自动跟随设置与吊销列表状态。
// 第三方写的文字（版本号、标题、作者、成员名、文件路径）原样给出，界面显示前要过滤。

import type { Platform } from "../domain/types";
import { invoke } from "./bridge";
import type { ConfirmReasonDto, PackLineDto, PlanSummaryDto, UnreachableReason } from "./modpack-sync";
import type { SignedCheckDto } from "./pack-signed";

export { UNREACHABLE_REASONS, type ConfirmReasonDto, type PackLineDto, type PlanSummaryDto, type UnreachableReason } from "./modpack-sync";
export type {
  SignedBlock,
  SignedCheckDto,
  SignedConfirmReason,
  SignedGroupDto,
  SignedHostDto,
  SignedNotice,
  SignerDto,
} from "./pack-signed";

export type GateMode = "full" | "local_only";

export type PackGateNoticeDto =
  | { kind: "unreachable"; platform: Platform; reason: UnreachableReason; version_label: string }
  | { kind: "not_verified"; version_label: string }
  | { kind: "updates_paused"; scope: "auto" | "apply" | "source" }
  | { kind: "deferred"; version_label: string; apply_after_ms: number }
  | { kind: "content_changed"; version_label: string }
  | { kind: "ownership_changed" }
  | { kind: "takedown_acknowledged"; until_ms: number };

export type BlockCauseDto =
  | { kind: "revoked_project" }
  | { kind: "revoked_version" }
  | { kind: "revoked_file"; path: string }
  | { kind: "platform_malware" };

export interface VersionChoiceDto {
  version_id: string;
  version_label: string;
  older: boolean;
}

export type PackGateVerdictDto =
  | { kind: "proceed"; notice: PackGateNoticeDto | null; signed?: SignedCheckDto | null }
  | { kind: "update"; version_id: string; version_label: string; plan_digest: string; signed?: SignedCheckDto | null }
  | { kind: "confirm"; version_id: string; version_label: string; plan_digest: string; reasons: ConfirmReasonDto[]; summary: PlanSummaryDto; signed?: SignedCheckDto | null }
  | { kind: "takedown"; version_label: string; launched_with_it: boolean; can_roll_back: boolean; latest: VersionChoiceDto | null; signed?: SignedCheckDto | null }
  | { kind: "blocked"; cause: BlockCauseDto; can_roll_back: boolean; signed?: SignedCheckDto | null };

export interface RevocationStatusDto {
  serial: number | null;
  issued_at: string | null;
  fetched_at_ms: number | null;
}

export interface PackLinkPreviewDto {
  platform: Platform;
  project_id: string;
  slug: string | null;
  resolved_from_slug: boolean;
  version_id: string | null;
  version_label: string | null;
  pack_hash_prefix: string | null;
  /** 仅 Modrinth 在下载前可判断（版本文件带 sha512）；CurseForge 为 null，导入下载完后再核对。 */
  pack_hash_matches: boolean | null;
  title: string;
  author: string | null;
  members: string[];
  organization: string | null;
  created_at: string | null;
  downloads: number;
  page_url: string;
  input_url: string;
}

export interface VersionLinkDto {
  url: string;
  hashed: boolean;
}

export interface AutoFollowPreviewDto {
  platform: Platform;
  project_id: string;
  title: string;
  author: string | null;
  members: string[];
  organization: string | null;
  created_at: string | null;
  downloads: number;
  page_url: string;
  /** Modrinth 工程是否不公开列出；CurseForge 无法提供时为 null。 */
  unlisted: boolean | null;
  current_version_label: string;
  target_version_label: string;
  line: PackLineDto;
  platform_files: number;
  bundled_files: number;
  ask_first: ConfirmReasonDto[];
  /** 其余字段规范化 JSON 的 sha256（小写十六进制），开启自动跟随时回传核对。 */
  digest: string;
}

export interface DetachOutcomeDto {
  disabled: number;
  moved_to: string;
}

export const PACK_LINK_INVALID = "pack_link_invalid";
export const PACK_HASH_MISMATCH = "pack_hash_mismatch";
export const PACK_UPDATES_SUSPENDED = "pack_updates_suspended";
export const PACK_PREVIEW_STALE = "pack_preview_stale";
export const PACK_REVOKED = "pack_revoked";

export const packGateCheck = (id: string, mode: GateMode): Promise<PackGateVerdictDto> =>
  invoke<PackGateVerdictDto>("pack_gate_check", { id, mode });

export const packGatePrefetch = (ids: readonly string[] | null): Promise<void> =>
  invoke<void>("pack_gate_prefetch", { ids });

export const packGateForgetUnreachable = (): Promise<void> =>
  invoke<void>("pack_gate_forget_unreachable");

export const packGateAcknowledgeTakedown = (id: string): Promise<number> =>
  invoke<number>("pack_gate_acknowledge_takedown", { id });

export const revocationStatus = (): Promise<RevocationStatusDto> =>
  invoke<RevocationStatusDto>("revocation_status");

export const resolvePackLink = (url: string): Promise<PackLinkPreviewDto> =>
  invoke<PackLinkPreviewDto>("resolve_pack_link", { url });

export const packVersionLink = (id: string): Promise<VersionLinkDto> =>
  invoke<VersionLinkDto>("pack_version_link", { id });

export const autoFollowPreview = (id: string): Promise<AutoFollowPreviewDto> =>
  invoke<AutoFollowPreviewDto>("auto_follow_preview", { id });

export const enableAutoFollow = (id: string, digest: string, delay24h: boolean): Promise<void> =>
  invoke<void>("enable_auto_follow", { id, digest, delay24h });

export const setAutoFollowDelay = (id: string, delay24h: boolean): Promise<void> =>
  invoke<void>("set_auto_follow_delay", { id, delay24h });

export const detachModpack = (id: string): Promise<DetachOutcomeDto> =>
  invoke<DetachOutcomeDto>("detach_modpack", { id });
