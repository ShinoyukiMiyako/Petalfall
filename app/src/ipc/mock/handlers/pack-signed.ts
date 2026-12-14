// 自托管签名整合包订阅与重新订阅的假后端：覆盖 https、http 不加密、局域网、未核对 Modrinth、清单过期、
// 预览过期、签名吊销与带受限的 CurseForge 文件等场景，便于浏览器预览与单元测试验证确认页。订阅成功的实例另带两条
// 早先的更新记录与就地更新的状态（账本、上一版的备份），见 seededSignedReleases。

import { IpcError } from "../../errors";
import { checkInstanceName } from "../../instances";
import type { ModpackHistoryEntryDto, PackVersionRefDto } from "../../modpack-sync";
import type { MockSyncFile } from "../modpack-sync-fixtures";
import {
  PACK_SIGNED_ERROR,
  SUBSCRIBE_SIGNED_COMMAND,
  type SignedHostDto,
  type SignedMode,
  type SignedPreviewDto,
  type SignedResubscribePreviewDto,
  type SignedStatusDto,
  type SignerDto,
  type SubscribeSignedOutcomeDto,
} from "../../pack-signed";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameDir, mockDownloadRestrictedCurseforgeFiles } from "./config";
import { addMockInstance, mockInstanceIds, mockNameProblem, requireMockInstanceId, setMockInstanceSignedPack } from "./instances";
import { seedMockModpackHistory, seedMockSignedSync, type MockSignedRelease } from "./modpack-sync";
import { mockSignedVersionId, setMockSignedStatus } from "./pack-signed-card";
import { beginMockTask, endMockTask, isMockTaskCancelled } from "./tasks";

const DEFAULT_SIGNER: SignerDto = {
  key: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
  key_id: "fb62912b2048b9c3",
  fingerprint: "7a1f 92c4 0e5d 3b81",
};

const NEW_SIGNER: SignerDto = {
  key: "RWQ8m1vT6fK2dP9zL4xR7sN0jB5cH8wY3qA1eF6gM2kU9pV4tC7dX0nS",
  key_id: "90a4c71e55b2018d",
  fingerprint: "3c8e 19b0 d4a2 6f57",
};

interface ParsedLink {
  manifestUrl: string;
  host: string;
  encrypted: boolean;
  lan: boolean;
  key: string;
}

function isLanHost(host: string): boolean {
  const lower = host.toLowerCase();
  if (lower === "localhost" || lower === "::1" || lower.endsWith(".local")) return true;
  if (/^127\./.test(lower) || /^10\./.test(lower) || /^192\.168\./.test(lower)) return true;
  const m172 = /^172\.(\d+)\./.exec(lower);
  if (m172 !== null) {
    const second = Number(m172[1]);
    if (second >= 16 && second <= 31) return true;
  }
  return false;
}

function parseLink(raw: string): ParsedLink {
  const trimmed = raw.trim();
  const hashIndex = trimmed.indexOf("#");
  if (hashIndex < 0) {
    throw new IpcError(PACK_SIGNED_ERROR.linkInvalid, "订阅链接缺少签名公钥片段");
  }
  const base = trimmed.slice(0, hashIndex);
  const fragment = trimmed.slice(hashIndex + 1);
  const keys = fragment
    .split("&")
    .map((part) => {
      const eq = part.indexOf("=");
      return eq > 0 ? [part.slice(0, eq), part.slice(eq + 1)] : null;
    })
    .filter((entry): entry is [string, string] => entry !== null && entry[0] === "petalfall-key");
  if (keys.length !== 1 || keys[0][1].trim() === "") {
    throw new IpcError(PACK_SIGNED_ERROR.linkInvalid, "订阅链接必须包含唯一的 petalfall-key 公钥");
  }
  let parsed: URL;
  try {
    parsed = new URL(base);
  } catch {
    throw new IpcError(PACK_SIGNED_ERROR.linkInvalid, "清单地址不是有效的网址");
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new IpcError(PACK_SIGNED_ERROR.linkInvalid, "清单地址只支持 http 或 https");
  }
  if (parsed.username !== "" || parsed.password !== "" || parsed.pathname.endsWith("/")) {
    throw new IpcError(PACK_SIGNED_ERROR.linkInvalid, "清单地址格式无效");
  }
  const key = decodeURIComponent(keys[0][1]);
  return {
    manifestUrl: parsed.toString(),
    host: parsed.hostname.toLowerCase(),
    encrypted: parsed.protocol === "https:",
    lan: isLanHost(parsed.hostname),
    key,
  };
}

function digestFor(manifestUrl: string, key: string): string {
  let hash = 0x811c9dc5;
  for (const ch of `${manifestUrl}|${key}`) {
    hash ^= ch.codePointAt(0) as number;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0").repeat(8);
}

function buildPreview(rawLink: string, overrideSigner?: SignerDto): SignedPreviewDto {
  const link = parseLink(rawLink);
  const lower = link.manifestUrl.toLowerCase();
  if (lower.includes("unreachable")) {
    throw new IpcError(PACK_SIGNED_ERROR.manifestUnreachable, "无法连接到整合包清单服务器");
  }
  if (lower.includes("bad-sig")) {
    throw new IpcError(PACK_SIGNED_ERROR.signatureInvalid, "清单签名校验未通过");
  }
  if (lower.includes("revoked")) {
    throw new IpcError(PACK_SIGNED_ERROR.signerRevoked, "此签名密钥已被吊销");
  }

  const unchecked = lower.includes("unchecked");
  const expired = lower.includes("expired");
  // 链接含 restricted 时：组外 2 个、可选组「推荐光影」里 1 个受限的 CurseForge 文件
  const restricted = lower.includes("restricted");
  const signer = overrideSigner ?? (link.key === NEW_SIGNER.key ? NEW_SIGNER : { ...DEFAULT_SIGNER, key: link.key });

  const hosts: SignedHostDto[] = [{ host: link.host, encrypted: link.encrypted, lan: link.lan, role: "manifest" }];
  if (lower.includes("cdn") || !link.encrypted) {
    hosts.push({
      host: link.lan ? link.host : `files.${link.host}`,
      encrypted: link.encrypted,
      lan: link.lan,
      role: "files",
    });
  }

  const ownerJars = unchecked
    ? [
        { path: "mods/sodium-fabric-0.6.5.jar", size: 1_120_000, group: null },
        { path: "mods/lotus-tweaks-1.2.0.jar", size: 2_840_000, group: null },
        { path: "mods/lotus-cosmetics-0.4.jar", size: 1_260_000, group: "cosmetics" },
      ]
    : [
        { path: "mods/lotus-tweaks-1.2.0.jar", size: 2_840_000, group: null },
        { path: "mods/lotus-cosmetics-0.4.jar", size: 1_260_000, group: "cosmetics" },
      ];

  return {
    digest: digestFor(link.manifestUrl, signer.key),
    manifest_url: link.manifestUrl,
    signer,
    pack: {
      id: "lotus-survival",
      name: "莲花生存整合包",
      summary: "面向朋友联机的轻量生存与建筑整合包。",
      homepage: "https://lotus.example.org",
    },
    release: {
      epoch: 1,
      serial: 12,
      version: "1.4.2",
      published_at: "2026-12-01T12:00:00Z",
      // 写成多行：确认页上的更新说明保留换行、超过四行先收起
      notes: "更新性能优化 Mod，新增冬季装饰可选组。\n\n- 修复进服时偶发的区块加载停顿\n- 调整刷怪笼的掉落与经验\n- 任务书补全说明文字\n\n更新后首次进服会重新生成部分配置文件。",
      valid_until: expired ? "2026-01-01T00:00:00Z" : null,
      expired,
    },
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.10" },
    hosts,
    platform_files: unchecked ? { count: 0, bytes: 0 } : { count: 38, bytes: 74_500_000 },
    owner_files: unchecked
      ? { count: 41, bytes: 79_720_000, jars: ownerJars }
      : { count: 4, bytes: 5_220_000, jars: ownerJars },
    platform_checked: !unchecked,
    restricted_files: restricted ? 2 : 0,
    groups: [
      { id: "cosmetics", name: "外观装饰", summary: "自定义装饰与语音提示", default: true, files: 3, bytes: 4_800_000, restricted_files: 0 },
      { id: "shaders", name: "推荐光影", summary: "配置较高时可勾选", default: false, files: 1, bytes: 3_400_000, restricted_files: restricted ? 1 : 0 },
    ],
    servers: [
      { name: "莲花生存主服", address: "play.lotus.example.org" },
      { name: "莲花建筑服", address: "build.lotus.example.org:25566" },
    ],
    recommended: { memory_mb: 6144, java_major: 21 },
    suggested_name: "莲花生存",
  };
}

const DAY_MS = 24 * 60 * 60 * 1000;

const LOTUS_TWEAKS: MockSyncFile = { path: "mods/lotus-tweaks-1.2.0.jar", size: 2_840_000, hash: "lotus-tweaks-1.2.0", provenance: "bundled", project_id: null, title: null };
const LOTUS_COSMETICS: MockSyncFile = { path: "mods/lotus-cosmetics-0.4.jar", size: 1_260_000, hash: "lotus-cosmetics-0.4", provenance: "bundled", project_id: null, title: null };

function sodiumFile(version: string, size: number): MockSyncFile {
  return { path: `mods/sodium-fabric-${version}.jar`, size, hash: `sodium-fabric-${version}`, provenance: "platform", project_id: "AANobbMI", title: "Sodium" };
}

/** 订阅前那次更新换下的文件所在的备份；较新的那条更新记录也指向它。 */
function seededBackupId(serial: number): string {
  return `signed-seed-${serial}-pack`;
}

/**
 * 订阅的这一版、上一版与再早一版，与种下的更新记录讲的是同一段经过：上一版到这一版加了外观装饰、换了 Sodium 与加载器的
 * 小版本，再早一版到上一版只换了自带的调整 Mod。前两版带着落樱照它写下的文件，就地更新的状态按它们种。
 */
function seededSignedReleases(preview: SignedPreviewDto): { current: MockSignedRelease; previous: MockSignedRelease; older: PackVersionRefDto } {
  const { epoch, serial } = preview.release;
  const ref = (stampSerial: number, version: string | null, publishedAt: string | null): PackVersionRefDto => ({
    version_id: mockSignedVersionId(epoch, stampSerial),
    version_number: version,
    name: preview.pack.name,
    published_at: publishedAt,
  });
  const loader = preview.loader;
  return {
    current: {
      version: ref(serial, preview.release.version, preview.release.published_at),
      minecraft: preview.minecraft,
      loader,
      files: [LOTUS_COSMETICS, LOTUS_TWEAKS, sodiumFile("0.6.5", 1_120_000)],
      notes: preview.release.notes,
    },
    previous: {
      version: ref(serial - 1, "1.4.1", "2026-11-20T12:00:00Z"),
      minecraft: preview.minecraft,
      loader: loader === null ? null : { kind: loader.kind, version: "0.16.9" },
      files: [LOTUS_TWEAKS, sodiumFile("0.6.4", 1_090_000)],
      notes: "修复联机时刷怪笼不刷怪的问题\n\n新手礼包增加一组火把",
    },
    older: ref(serial - 2, "1.4.0", "2026-11-08T12:00:00Z"),
  };
}

/**
 * 订阅后实例的更新记录：先种两条早先的更新，都带服主为那一版写的更新说明，浏览器预览里才看得到记录里的这一块。较新的一条
 * 更新到订阅的这一版。
 */
function seededSignedHistory(preview: SignedPreviewDto, releases: ReturnType<typeof seededSignedReleases>, now: number): ModpackHistoryEntryDto[] {
  const { serial } = preview.release;
  const current = releases.current.version;
  const previous = releases.previous.version;
  const older = releases.older;
  // 订阅的这一版换了加载器的小版本，再早一次更新没换
  const loader = preview.loader;
  const earlierLoader = releases.previous.loader;
  const entry = (
    over: Pick<ModpackHistoryEntryDto, "id" | "at" | "from" | "to" | "loader_from" | "loader_to" | "added" | "updated" | "bundled_changed" | "update_notes"> &
      Partial<Pick<ModpackHistoryEntryDto, "backup_ids">>,
  ): ModpackHistoryEntryDto => ({
    kind: "update",
    minecraft_from: preview.minecraft,
    minecraft_to: preview.minecraft,
    removed: [],
    scripts_changed: 0,
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: [],
    ...over,
  });
  return [
    entry({
      id: `signed-seed-${serial}`,
      at: now - 2 * DAY_MS,
      from: previous,
      to: current,
      loader_from: earlierLoader,
      loader_to: loader,
      added: [{ path: "mods/lotus-cosmetics-0.4.jar", project_id: null, title: null, provenance: "bundled" }],
      updated: [{ path: "mods/sodium-fabric-0.6.5.jar", project_id: "AANobbMI", title: "Sodium", provenance: "platform" }],
      bundled_changed: ["mods/lotus-cosmetics-0.4.jar"],
      backup_ids: [seededBackupId(serial)],
      update_notes: releases.current.notes,
    }),
    entry({
      id: `signed-seed-${serial - 1}`,
      at: now - 9 * DAY_MS,
      from: older,
      to: previous,
      loader_from: earlierLoader,
      loader_to: earlierLoader,
      added: [],
      updated: [{ path: "mods/lotus-tweaks-1.2.0.jar", project_id: null, title: null, provenance: "bundled" }],
      bundled_changed: ["mods/lotus-tweaks-1.2.0.jar"],
      update_notes: releases.previous.notes,
    }),
  ];
}

function str(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串`);
  return value;
}

function optStr(args: MockArgs, key: string): string | null {
  const value = args[key];
  if (value === null || value === undefined) return null;
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串或 null`);
  return value;
}

function strList(args: MockArgs, key: string): string[] {
  const value = args[key];
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string")) throw new Error(`mock：${key} 应为字符串数组`);
  return value as string[];
}

function modeArg(args: MockArgs, key: string): SignedMode {
  const value = args[key];
  if (value !== "auto" && value !== "ask") throw new IpcError("invalid_argument", `未知的更新模式：${String(value)}`);
  return value;
}

export const handlers: MockHandlers = {
  preview_signed_subscription: (args): SignedPreviewDto => buildPreview(str(args, "link")),

  [SUBSCRIBE_SIGNED_COMMAND]: async (args): Promise<SubscribeSignedOutcomeDto> => {
    const taskId = str(args, "taskId");
    const link = str(args, "link");
    const digest = str(args, "digest");
    const name = optStr(args, "name");
    const selectedGroups = strList(args, "groups");
    const mode = modeArg(args, "mode");
    ensureMockGameDir(args, SUBSCRIBE_SIGNED_COMMAND);
    beginMockTask(taskId);
    try {
      if (isMockTaskCancelled(taskId)) throw new IpcError("cancelled", "已取消");
      const preview = buildPreview(link);
      if (digest !== preview.digest) {
        throw new IpcError(PACK_SIGNED_ERROR.previewStale, "整合包清单在确认后已变化，请重新核对预览");
      }
      const targetName = (name ?? preview.suggested_name).trim();
      const rule = checkInstanceName(targetName, mockInstanceIds());
      if (rule !== null) {
        throw new IpcError("instance_name_invalid", `实例名称不可用：${targetName}`, mockNameProblem(targetName, rule).detail);
      }
      const restrictedCount = preview.groups.reduce(
        (sum, group) => (selectedGroups.includes(group.id) ? sum + group.restricted_files : sum),
        preview.restricted_files,
      );
      if (restrictedCount > 0 && !mockDownloadRestrictedCurseforgeFiles()) {
        throw new IpcError(
          PACK_SIGNED_ERROR.restrictedFilesDisabled,
          `此整合包有 ${restrictedCount} 个文件的作者不允许启动器直接下载，同步依赖「自动下载受限的 CurseForge 文件」。请在「设置 · 下载」中开启后重试。`,
          { count: restrictedCount },
        );
      }
      addMockInstance(targetName, preview.minecraft, preview.loader, null, true);
      setMockSignedStatus(targetName, {
        manifest_url: preview.manifest_url,
        signer: preview.signer,
        epoch: preview.release.epoch,
        mode,
        paused: false,
        applied_serial: preview.release.serial,
        seen_serial: preview.release.serial,
        seen_version: preview.release.version,
        groups: preview.groups,
        selected_groups: selectedGroups,
        state: preview.release.expired ? "expired" : "ok",
        checked_at: Date.now(),
        update_notes: null,
      });
      const now = Date.now();
      const releases = seededSignedReleases(preview);
      seedMockSignedSync(targetName, { current: releases.current, previous: releases.previous, backupId: seededBackupId(preview.release.serial), backedUpAt: now - 2 * DAY_MS });
      seedMockModpackHistory(targetName, seededSignedHistory(preview, releases, now));
      return { instance_id: targetName };
    } finally {
      endMockTask(taskId);
    }
  },

  preview_signed_resubscribe: (args): SignedResubscribePreviewDto => {
    requireMockInstanceId(str(args, "id"));
    const next = buildPreview(str(args, "link"), NEW_SIGNER);
    return {
      old_signer: DEFAULT_SIGNER,
      old_manifest_url: "https://old.lotus.example.org/manifest.json",
      next,
    };
  },

  resubscribe_signed: (args): SignedStatusDto => {
    const id = str(args, "id");
    requireMockInstanceId(id);
    const link = str(args, "link");
    const digest = str(args, "digest");
    const next = buildPreview(link, NEW_SIGNER);
    if (digest !== next.digest) {
      throw new IpcError(PACK_SIGNED_ERROR.previewStale, "整合包清单在确认后已变化，请重新核对预览");
    }
    setMockInstanceSignedPack(id, true);
    const status: SignedStatusDto = {
      manifest_url: next.manifest_url,
      signer: next.signer,
      epoch: next.release.epoch,
      mode: "auto",
      paused: false,
      applied_serial: next.release.serial,
      seen_serial: next.release.serial,
      seen_version: next.release.version,
      groups: next.groups,
      selected_groups: next.groups.filter((g) => g.default).map((g) => g.id),
      state: next.release.expired ? "expired" : "ok",
      checked_at: Date.now(),
      update_notes: null,
    };
    setMockSignedStatus(id, status);
    return status;
  },
};

export function reset(): void {}
