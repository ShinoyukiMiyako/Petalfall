// 整合包启动前自动对齐、平台链接订阅、自动跟随与吊销列表的假后端。
// pack_gate_check 默认直接放行，可用 setMockGateVerdict 按实例名覆写结论以供陈列页与测试使用；
// resolve_pack_link 识别 Modrinth 与 CurseForge 的整合包工程页与版本页链接，其余抛 pack_link_invalid。

import { IpcError } from "../../errors";
import type { PackLoaderKind } from "../../modpack";
import {
  PACK_LINK_INVALID,
  type AutoFollowPreviewDto,
  type DetachOutcomeDto,
  type GateMode,
  type PackGateVerdictDto,
  type PackLinkPreviewDto,
  type PlanSummaryDto,
  type RevocationStatusDto,
  type VersionLinkDto,
} from "../../pack-gate";
import type { SignedBlock, SignedConfirmReason, SignedStatusDto } from "../../pack-signed";
import { mockProjects } from "../catalog";
import type { MockArgs, MockHandlers } from "../types";
import { mockDownloadRestrictedCurseforgeFiles, tauriArgError } from "./config";
import { argReader } from "./discover";
import { mockInstanceFacts, mockInstanceIds, mockInstanceModpack } from "./instances";
import { syncMockAutoFollowState } from "./modpack-sync";
import { mockPendingGroups, mockSignedStatus, recordMockSignedCheck } from "./pack-signed-card";

const TAKEDOWN_ACK_MS = 7 * 24 * 60 * 60 * 1000;
const PACK_HASH_RE = /^[0-9a-fA-F]{32}$/;
const PACK_LOADER_KINDS: readonly PackLoaderKind[] = ["fabric", "quilt", "forge", "neoforge"];
const MODRINTH_HOSTS = new Set(["modrinth.com", "www.modrinth.com"]);
const CURSEFORGE_HOSTS = new Set(["curseforge.com", "www.curseforge.com"]);
const MODRINTH_OTHER_TYPES = new Set(["mod", "resourcepack", "shader", "datapack", "plugin", "project"]);
const CURSEFORGE_OTHER_TYPES = new Set(["mc-mods", "texture-packs", "shaders", "customization", "worlds", "bukkit-plugins", "data-packs"]);

const DEFAULT_REVOCATION_STATUS: RevocationStatusDto = {
  serial: 1,
  issued_at: "2026-12-01T00:00:00Z",
  fetched_at_ms: Date.parse("2026-12-01T00:00:00Z"),
};

/** 按实例名（小写）覆写的启动前检查结论。 */
const verdicts = new Map<string, PackGateVerdictDto>();
/** 按实例名（小写）记录的 24 小时延迟开关。 */
const autoFollowDelays = new Map<string, boolean>();
let currentRevocationStatus: RevocationStatusDto = { ...DEFAULT_REVOCATION_STATUS };

/** 测试与陈列页钩子：按实例覆写 pack_gate_check 的返回；传 null 恢复默认放行。 */
export function setMockGateVerdict(id: string, verdict: PackGateVerdictDto | null): void {
  const key = id.toLowerCase();
  if (verdict === null) verdicts.delete(key);
  else verdicts.set(key, verdict);
}

/** 测试钩子：覆写 revocation_status 的返回。 */
export function setMockRevocationStatus(next: RevocationStatusDto): void {
  currentRevocationStatus = { ...next };
}

export function reset(): void {
  verdicts.clear();
  autoFollowDelays.clear();
  currentRevocationStatus = { ...DEFAULT_REVOCATION_STATUS };
}

function readBool(cmd: string, args: MockArgs, key: string): boolean {
  const value = args[key];
  if (typeof value !== "boolean") throw tauriArgError(cmd, key, "expected a boolean");
  return value;
}

function readGateMode(args: MockArgs): GateMode {
  const mode = argReader("pack_gate_check", args).string("mode");
  if (mode !== "full" && mode !== "local_only") {
    throw tauriArgError("pack_gate_check", "mode", `unknown variant \`${mode}\``);
  }
  return mode;
}

function linkError(url: string, reason: string, message: string): IpcError {
  return new IpcError(PACK_LINK_INVALID, message, { url, reason });
}

function parseFragment(url: string, hash: string): string | null {
  const raw = hash.startsWith("#") ? hash.slice(1) : hash;
  if (raw === "") return null;
  if (raw.startsWith("petalfall-key=")) {
    throw linkError(url, "signed_subscription", "此链接需要更新的版本才能识别");
  }
  if (raw.startsWith("petalfall-pack=")) {
    const prefix = raw.slice("petalfall-pack=".length);
    if (!PACK_HASH_RE.test(prefix)) {
      throw linkError(url, "bad_pack_hash", "链接里的校验信息格式不对");
    }
    return prefix.toLowerCase();
  }
  return null;
}

function findCatalogModpack(platform: "modrinth" | "curseforge", projectOrSlug: string) {
  const lower = projectOrSlug.toLowerCase();
  for (const project of mockProjects()) {
    if (project.resourceType !== "modpack") continue;
    for (const source of project.sources) {
      if (source.platform !== platform) continue;
      if (source.projectId.toLowerCase() === lower || source.slug.toLowerCase() === lower) {
        return { project, source };
      }
    }
  }
  return null;
}

const EMPTY_SIGNED_SUMMARY: PlanSummaryDto = {
  counts: { add: 0, update: 0, remove: 0, unlink: 0, adopt: 0, keep: 0, unchanged: 0 },
  added: [],
  updated: [],
  removed: [],
  older: [],
  bundled_changed: [],
  scripts_changed: 0,
  player_replaced: [],
  soft_kept: [],
  not_placed: [],
  disabled_kept: 0,
  disabled_maybe_reenabled: [],
  extra_mods: 0,
  recently_delisted: false,
};

/** 迁址状态的签名档里，服主写下的新清单地址。 */
const MOCK_MOVED_TO = "https://new.lotus.example.org/manifest.json";

/** 清单地址含 restricted 的签名档里，不属于任何可选组的受限的 CurseForge 文件数。 */
const MOCK_RESTRICTED_UNGROUPED_FILES = 2;

/**
 * 陈列用：清单地址含 restricted 的订阅在有新版本待同步时，视作这一版带受限的 CurseForge 文件，设置关着就拦下同步；
 * 计数是不属于可选组的加上选中组里的，与后端按所选内容计数一致。
 */
function restrictedFilesBlock(status: SignedStatusDto): SignedBlock | null {
  if (!status.manifest_url.toLowerCase().includes("restricted") || mockDownloadRestrictedCurseforgeFiles()) return null;
  const grouped = status.groups.filter((g) => status.selected_groups.includes(g.id)).reduce((sum, g) => sum + g.restricted_files, 0);
  return { kind: "restricted_files_disabled", count: MOCK_RESTRICTED_UNGROUPED_FILES + grouped };
}

/** 陈列用：清单地址含 http-only 的订阅在有新版本待同步时，视作这一版把一个文件的下载地址改成了 http。 */
function httpOnlyBlock(status: SignedStatusDto): SignedBlock | null {
  if (!status.manifest_url.toLowerCase().includes("http-only")) return null;
  return { kind: "http_only_downloads", path: "mods/lotus-tweaks-1.2.0.jar" };
}

function signedGateVerdictFor(id: string, mode: GateMode): PackGateVerdictDto | null {
  const status = mockSignedStatus(id);
  if (status === null) return null;
  const serial = status.seen_serial ?? status.applied_serial ?? 1;
  const versionId = `signed-${status.epoch}-${serial}`;
  const versionLabel = status.seen_version ?? `#${serial}`;
  // 与后端一致：只在确有内容要同步、且不是仅本地检查时才判这两项，只给了 http 地址的文件先于受限文件判。
  if (status.state === "update_available" && mode === "full") {
    const block = httpOnlyBlock(status) ?? restrictedFilesBlock(status);
    if (block !== null) {
      return {
        kind: "confirm",
        version_id: versionId,
        version_label: versionLabel,
        plan_digest: "",
        reasons: [],
        summary: EMPTY_SIGNED_SUMMARY,
        signed: { confirm: [], block, notices: [], update_notes: status.update_notes },
      };
    }
  }
  switch (status.state) {
    case "signer_revoked":
      return {
        kind: "blocked",
        cause: { kind: "revoked_project" },
        can_roll_back: false,
        signed: { confirm: [], block: { kind: "signer_revoked" }, notices: [], update_notes: null },
      };
    case "expired":
      return {
        kind: "proceed",
        notice: null,
        signed: { confirm: [], block: null, notices: [{ kind: "expired", valid_until: "2026-11-01T00:00:00Z" }], update_notes: null },
      };
    case "retired":
      return {
        kind: "proceed",
        notice: null,
        signed: { confirm: [], block: null, notices: [{ kind: "retired" }], update_notes: null },
      };
    case "moved": {
      // 与后端一致：仅本地检查不联网，照常放行；联网检查时迁址目标当作新主机先经确认，确认后才换用新地址。
      // 先问模式下确认理由里另有这一版本身
      if (mode === "local_only") return { kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } };
      const confirm: SignedConfirmReason[] = [{ kind: "new_hosts", hosts: [{ host: new URL(MOCK_MOVED_TO).hostname, encrypted: true, lan: false, role: "manifest" }] }];
      if (status.mode === "ask") confirm.push({ kind: "ask_mode", serial, version: status.seen_version });
      return {
        kind: "confirm",
        version_id: versionId,
        version_label: versionLabel,
        plan_digest: `signed-digest-${serial}`,
        reasons: [],
        summary: EMPTY_SIGNED_SUMMARY,
        signed: { confirm, block: null, notices: [{ kind: "moved", to: MOCK_MOVED_TO }], update_notes: status.update_notes },
      };
    }
    case "update_available":
      if (status.mode === "ask") {
        return {
          kind: "confirm",
          version_id: versionId,
          version_label: versionLabel,
          plan_digest: `signed-digest-${serial}`,
          reasons: [],
          summary: EMPTY_SIGNED_SUMMARY,
          signed: { confirm: [{ kind: "ask_mode", serial, version: status.seen_version }], block: null, notices: [], update_notes: status.update_notes },
        };
      }
      return {
        kind: "update",
        version_id: versionId,
        version_label: versionLabel,
        plan_digest: `signed-digest-${serial}`,
        signed: { confirm: [], block: null, notices: [], update_notes: status.update_notes },
      };
    case "groups_pending": {
      if (mode === "local_only") return { kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } };
      const target = { version_id: versionId, version_label: versionLabel, plan_digest: `signed-digest-${serial}` };
      if (status.mode === "auto") return { kind: "update", ...target, signed: { confirm: [], block: null, notices: [], update_notes: null } };
      return {
        kind: "confirm",
        ...target,
        reasons: [],
        summary: EMPTY_SIGNED_SUMMARY,
        signed: { confirm: [{ kind: "groups_changed", ...mockPendingGroups(status, id) }], block: null, notices: [], update_notes: null },
      };
    }
    case "ok":
    case "paused":
      return { kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } };
  }
}

function packGateCheck(args: MockArgs): PackGateVerdictDto {
  const id = argReader("pack_gate_check", args).string("id");
  const mode = readGateMode(args);
  const explicit = verdicts.get(id.toLowerCase());
  if (explicit !== undefined) return explicit;
  const signed = signedGateVerdictFor(id, mode);
  if (signed === null) return { kind: "proceed", notice: null };
  if (mode === "full") recordMockSignedCheck(id);
  return signed;
}

function packGatePrefetch(args: MockArgs): null {
  if (args.ids !== undefined && args.ids !== null) {
    argReader("pack_gate_prefetch", args).strings("ids");
  }
  return null;
}

function packGateForgetUnreachable(): null {
  return null;
}

function packGateAcknowledgeTakedown(args: MockArgs): number {
  argReader("pack_gate_acknowledge_takedown", args).string("id");
  return Date.now() + TAKEDOWN_ACK_MS;
}

function revocationStatus(): RevocationStatusDto {
  return { ...currentRevocationStatus };
}

function resolvePackLink(args: MockArgs): PackLinkPreviewDto {
  const input = argReader("resolve_pack_link", args).string("url");
  const trimmed = input.trim();
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw linkError(input, "not_url", "请输入完整的链接");
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw linkError(input, "not_https", "只支持 https 链接");
  }
  const host = parsed.hostname.toLowerCase();
  const isModrinth = MODRINTH_HOSTS.has(host);
  const isCurseForge = CURSEFORGE_HOSTS.has(host);
  // 与后端一致：其他主机不论协议都报 unknown_host，缺了 #petalfall-key= 的局域网 http 订阅链接也在这里
  if (!isModrinth && !isCurseForge) {
    throw linkError(input, "unknown_host", "只支持 Modrinth 与 CurseForge 链接");
  }
  if (parsed.protocol === "http:") throw linkError(input, "not_https", "只支持 https 链接");
  const packHashPrefix = parseFragment(input, parsed.hash);
  const segments = parsed.pathname.split("/").filter((s) => s !== "");

  if (isModrinth) {
    const head = segments[0]?.toLowerCase() ?? "";
    if (head !== "modpack") {
      if (MODRINTH_OTHER_TYPES.has(head)) {
        throw linkError(input, "not_modpack", "这不是整合包链接");
      }
      throw linkError(input, "unrecognized", "无法识别此链接");
    }
    const projectToken = segments[1];
    if (projectToken === undefined || projectToken === "") {
      throw linkError(input, "unrecognized", "链接里缺少整合包标识");
    }
    const versionToken = segments[2]?.toLowerCase() === "version" && segments[3] ? segments[3] : null;
    const hit = findCatalogModpack("modrinth", projectToken);
    const matchedVersion =
      hit === null || versionToken === null
        ? null
        : hit.source.versions.find((v) => v.info.version_id === versionToken || v.info.version_number === versionToken) ?? null;
    const projectId = hit?.source.projectId ?? projectToken;
    const slug = hit?.source.slug ?? projectToken;
    const versionId = matchedVersion?.info.version_id ?? versionToken;
    const versionLabel = matchedVersion?.info.version_number ?? versionToken;
    return {
      platform: "modrinth",
      project_id: projectId,
      slug,
      resolved_from_slug: hit !== null ? hit.source.projectId !== projectToken : false,
      version_id: versionId,
      version_label: versionLabel,
      pack_hash_prefix: packHashPrefix,
      pack_hash_matches: packHashPrefix !== null && versionId !== null ? true : null,
      title: hit?.project.title ?? projectToken,
      author: hit?.project.author ?? null,
      members: hit?.project.author ? [hit.project.author] : [],
      organization: null,
      created_at: "2025-01-01T00:00:00Z",
      downloads: hit?.source.downloads ?? 10_000,
      page_url: `https://modrinth.com/modpack/${slug}`,
      input_url: trimmed,
    };
  }

  const head = segments[0]?.toLowerCase() ?? "";
  const category = segments[1]?.toLowerCase() ?? "";
  if (head !== "minecraft" || category !== "modpacks") {
    if (head === "minecraft" && CURSEFORGE_OTHER_TYPES.has(category)) {
      throw linkError(input, "not_modpack", "这不是整合包链接");
    }
    throw linkError(input, "unrecognized", "无法识别此链接");
  }
  const slugToken = segments[2];
  if (slugToken === undefined || slugToken === "") {
    throw linkError(input, "unrecognized", "链接里缺少整合包标识");
  }
  const sub = segments[3]?.toLowerCase();
  const fileToken = (sub === "files" || sub === "download") && segments[4] ? segments[4] : null;
  const hit = findCatalogModpack("curseforge", slugToken);
  const matchedVersion =
    hit === null || fileToken === null ? null : hit.source.versions.find((v) => v.info.version_id === fileToken) ?? null;
  const projectId = hit?.source.projectId ?? slugToken;
  const slug = hit?.source.slug ?? slugToken;
  return {
    platform: "curseforge",
    project_id: projectId,
    slug,
    resolved_from_slug: true,
    version_id: matchedVersion?.info.version_id ?? fileToken,
    version_label: matchedVersion?.info.version_number ?? fileToken,
    pack_hash_prefix: packHashPrefix,
    pack_hash_matches: null,
    title: hit?.project.title ?? slugToken,
    author: hit?.project.author ?? null,
    members: hit?.project.author ? [hit.project.author] : [],
    organization: null,
    created_at: "2025-01-01T00:00:00Z",
    downloads: hit?.source.downloads ?? 10_000,
    page_url: `https://www.curseforge.com/minecraft/modpacks/${slug}`,
    input_url: trimmed,
  };
}

function existingInstanceId(id: string): string | null {
  const lower = id.toLowerCase();
  return mockInstanceIds().find((name) => name.toLowerCase() === lower) ?? null;
}

function packVersionLink(args: MockArgs): VersionLinkDto {
  const id = argReader("pack_version_link", args).string("id");
  const canonical = existingInstanceId(id);
  const modpack = canonical === null ? null : mockInstanceModpack(canonical);
  if (modpack !== null && modpack.platform === "modrinth" && modpack.project_id !== null && modpack.version_id !== null) {
    return { url: `https://modrinth.com/modpack/${modpack.project_id}/version/${modpack.version_id}`, hashed: false };
  }
  if (modpack !== null && modpack.platform === "curseforge" && modpack.project_id !== null && modpack.version_id !== null) {
    return { url: `https://www.curseforge.com/minecraft/modpacks/${modpack.project_id}/files/${modpack.version_id}`, hashed: false };
  }
  return { url: `https://modrinth.com/modpack/${encodeURIComponent(id)}`, hashed: false };
}

function autoFollowPreview(args: MockArgs): AutoFollowPreviewDto {
  const id = argReader("auto_follow_preview", args).string("id");
  const canonical = existingInstanceId(id);
  const modpack = canonical === null ? null : mockInstanceModpack(canonical);
  const facts = canonical === null ? null : mockInstanceFacts(canonical);
  const platform = modpack?.platform ?? "modrinth";
  const projectId = modpack?.project_id ?? "1KVo5zza";
  const loaderFound = facts?.loaders.find((kind): kind is PackLoaderKind => (PACK_LOADER_KINDS as readonly string[]).includes(kind)) ?? null;
  const versionLabel = modpack?.version ?? "1.0.0";
  return {
    platform,
    project_id: projectId,
    title: modpack?.name ?? id,
    author: "整合包作者",
    members: ["整合包作者"],
    organization: null,
    created_at: "2025-01-01T00:00:00Z",
    downloads: 100_000,
    page_url:
      platform === "curseforge"
        ? `https://www.curseforge.com/minecraft/modpacks/${projectId}`
        : `https://modrinth.com/modpack/${projectId}`,
    unlisted: platform === "curseforge" ? null : false,
    current_version_label: versionLabel,
    target_version_label: versionLabel,
    line: { minecraft: facts?.mc_version ?? "1.21.1", loader: loaderFound },
    platform_files: 40,
    bundled_files: 2,
    ask_first: [],
    digest: "mock-auto-follow-digest",
  };
}

function enableAutoFollow(args: MockArgs): null {
  const read = argReader("enable_auto_follow", args);
  const id = read.string("id");
  read.string("digest");
  const delay24h = readBool("enable_auto_follow", args, "delay24h");
  autoFollowDelays.set(id.toLowerCase(), delay24h);
  const canonical = existingInstanceId(id);
  if (canonical !== null) syncMockAutoFollowState(canonical, { level: "auto", delay24h, clearPause: true });
  return null;
}

function setAutoFollowDelay(args: MockArgs): null {
  const id = argReader("set_auto_follow_delay", args).string("id");
  const delay24h = readBool("set_auto_follow_delay", args, "delay24h");
  autoFollowDelays.set(id.toLowerCase(), delay24h);
  const canonical = existingInstanceId(id);
  if (canonical !== null) syncMockAutoFollowState(canonical, { delay24h });
  return null;
}

function detachModpack(args: MockArgs): DetachOutcomeDto {
  argReader("detach_modpack", args).string("id");
  return { disabled: 0, moved_to: "" };
}

export const handlers: MockHandlers = {
  pack_gate_check: packGateCheck,
  pack_gate_prefetch: packGatePrefetch,
  pack_gate_forget_unreachable: packGateForgetUnreachable,
  pack_gate_acknowledge_takedown: packGateAcknowledgeTakedown,
  revocation_status: revocationStatus,
  resolve_pack_link: resolvePackLink,
  pack_version_link: packVersionLink,
  auto_follow_preview: autoFollowPreview,
  enable_auto_follow: enableAutoFollow,
  set_auto_follow_delay: setAutoFollowDelay,
  detach_modpack: detachModpack,
};
