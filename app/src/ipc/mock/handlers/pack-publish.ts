// 自托管签名整合包发布钥匙与发布工具的假后端实现。
// 覆盖 6 条命令：get_publisher_for_instance、create_publisher_key、import_publisher_backup、
// rotate_publisher_key、preview_pack_publish、publish_pack，含首次建钥、换机恢复、备用钥换钥、
// 连续发布序号递增与已托管文件去重、口令校验、目录非空拒绝及取消支持。

import type { InstallPhase } from "../../../domain/types";
import { IpcError } from "../../errors";
import {
  PACK_SIGNED_ERROR,
  PUBLISH_PACK_COMMAND,
  type PublishDirDto,
  type PublishFileDto,
  type PublishOptionsArg,
  type PublishOutcomeDto,
  type PublishPreviewWire,
  type PublisherDto,
  type SignerDto,
  type SyncPolicy,
} from "../../pack-signed";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameDir, requireString } from "./config";
import { argReader, emitCoreEvent, runMockTask } from "./discover";
import { acquireMockInstance, mockInstanceFacts, MOCK_STEP_MS, phase, recordMockExport } from "./instances";
import { isMockTaskCancelled } from "./tasks";

const KB = 1024;
const MB = 1024 * 1024;
const PACK_ID_RE = /^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/;
const PUBLISH_PLAN: readonly InstallPhase[] = ["export_hash", "export_identify", "export_pack", "export_verify"];

interface MockPublisherRecord {
  dto: PublisherDto;
  passphrase: string;
  publishedFiles: Set<string>;
}

interface MockPublishState {
  publishers: Map<string, MockPublisherRecord>;
  instanceOptions: Map<string, PublishOptionsArg>;
  instancePackId: Map<string, string>;
  keySeq: number;
}

const state: MockPublishState = {
  publishers: new Map(),
  instanceOptions: new Map(),
  instancePackId: new Map(),
  keySeq: 0,
};

function makeSigner(seed: string): SignerDto {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < seed.length; i += 1) {
    const code = seed.charCodeAt(i);
    h1 = Math.imul(h1 ^ code, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ (code + i), 0x85ebca6b) >>> 0;
  }
  const hex1 = h1.toString(16).padStart(8, "0");
  const hex2 = h2.toString(16).padStart(8, "0");
  const hex3 = ((h1 ^ 0xa5a5a5a5) >>> 0).toString(16).padStart(8, "0");
  const hex4 = ((h2 ^ 0x5a5a5a5a) >>> 0).toString(16).padStart(8, "0");
  const keyId = `${hex1}${hex2}`;
  const fingerprint = `${hex1.slice(0, 4)} ${hex1.slice(4, 8)} ${hex2.slice(0, 4)} ${hex2.slice(4, 8)}`;
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let body = "";
  let acc = (h1 ^ h2) >>> 0;
  for (let i = 0; i < 54; i += 1) {
    acc = (Math.imul(acc, 1664525) + 1013904223 + i + seed.charCodeAt(i % seed.length)) >>> 0;
    body += alphabet[acc % alphabet.length];
  }
  return {
    key: `RW${body}`,
    key_id: keyId,
    fingerprint: `${fingerprint} ${hex3.slice(0, 4)} ${hex4.slice(0, 4)}`.slice(0, 19),
  };
}

function nextSigner(tag: string): SignerDto {
  state.keySeq += 1;
  return makeSigner(`${tag}:${state.keySeq}`);
}

function defaultEntries(): PublishDirDto[] {
  const dirAllowed: SyncPolicy[] = ["managed", "soft", "seed"];
  const rootAllowed: SyncPolicy[] = ["soft", "seed"];
  return [
    { entry: "mods", policy: "managed", allowed: dirAllowed, files: 4, bytes: 5 * MB + 128 * KB, included: true },
    { entry: "config", policy: "soft", allowed: dirAllowed, files: 2, bytes: 18 * KB, included: true },
    { entry: "defaultconfigs", policy: "soft", allowed: dirAllowed, files: 0, bytes: 0, included: false },
    { entry: "kubejs", policy: "managed", allowed: dirAllowed, files: 1, bytes: 6 * KB, included: true },
    { entry: "scripts", policy: "managed", allowed: dirAllowed, files: 0, bytes: 0, included: false },
    { entry: "resourcepacks", policy: "soft", allowed: dirAllowed, files: 1, bytes: 2 * MB, included: true },
    { entry: "shaderpacks", policy: "soft", allowed: dirAllowed, files: 1, bytes: 512 * KB, included: false },
    { entry: "tacz", policy: "managed", allowed: dirAllowed, files: 1, bytes: 120 * MB, included: true },
    { entry: "options.txt", policy: "seed", allowed: rootAllowed, files: 1, bytes: 4 * KB, included: true },
    { entry: "optionsof.txt", policy: "seed", allowed: rootAllowed, files: 0, bytes: 0, included: false },
    { entry: "optionsshaders.txt", policy: "seed", allowed: rootAllowed, files: 0, bytes: 0, included: false },
    { entry: "servers.dat", policy: "seed", allowed: rootAllowed, files: 1, bytes: 2 * KB, included: false },
  ];
}

function defaultFiles(): PublishFileDto[] {
  return [
    { path: "mods/sodium-fabric-0.6.0.jar", size: 2 * MB, source: "platform", group: null, restricted: false },
    { path: "mods/lithium-fabric-0.14.0.jar", size: 2 * MB, source: "platform", group: null, restricted: false },
    // 作者不允许第三方分发的 CurseForge 文件：仍算平台文件，预览里要能看到给服主的说明
    { path: "mods/sakura-decor-fabric-2.3.0.jar", size: 1 * MB, source: "platform", group: null, restricted: true },
    { path: "mods/lotus-tweaks-1.0.jar", size: 128 * KB, source: "owner", group: null, restricted: false },
    { path: "config/lotus-tweaks.toml", size: 10 * KB, source: "owner", group: null, restricted: false },
    { path: "config/sodium-options.json", size: 8 * KB, source: "owner", group: null, restricted: false },
    { path: "kubejs/server_scripts/recipes.js", size: 6 * KB, source: "owner", group: null, restricted: false },
    { path: "resourcepacks/lotus-ui.zip", size: 2 * MB, source: "owner", group: null, restricted: false },
    { path: "shaderpacks/complementary.zip", size: 512 * KB, source: "platform", group: null, restricted: false },
    { path: "tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip", size: 120 * MB, source: "owner", group: null, restricted: false },
    { path: "options.txt", size: 4 * KB, source: "owner", group: null, restricted: false },
    { path: "servers.dat", size: 2 * KB, source: "owner", group: null, restricted: false },
  ];
}

function clonePublisher(dto: PublisherDto): PublisherDto {
  return {
    ...dto,
    signer: { ...dto.signer },
    backup_keys: dto.backup_keys.map((k) => ({ ...k })),
  };
}

function sleepStep(taskId: string): Promise<void> {
  return new Promise((resolve, reject) => {
    setTimeout(() => {
      if (isMockTaskCancelled(taskId)) reject(new IpcError("cancelled", "已取消"));
      else resolve();
    }, MOCK_STEP_MS);
  });
}

function getPublisherForInstance(args: MockArgs): PublisherDto | null {
  const id = requireString(args, "id", "get_publisher_for_instance");
  const packId = state.instancePackId.get(id);
  if (packId === undefined) return null;
  const record = state.publishers.get(packId);
  return record === undefined ? null : clonePublisher(record.dto);
}

function createPublisherKey(args: MockArgs): PublisherDto {
  const id = requireString(args, "id", "create_publisher_key");
  const options = parsePublishOptions(args.options);
  const passphrase = requireString(args, "passphrase", "create_publisher_key");
  const backupDestination = requireString(args, "backupDestination", "create_publisher_key").trim();
  const packId = options.pack_id;

  if (passphrase === "") {
    throw new IpcError("invalid_argument", "口令不能为空", { field: "passphrase" });
  }
  if (backupDestination === "" || !backupDestination.toLowerCase().endsWith(".petalfall-keys")) {
    throw new IpcError(PACK_SIGNED_ERROR.backupInvalid, "备份文件须使用 .petalfall-keys 扩展名");
  }
  acquireMockInstance(id, "modifying").release();
  if (state.publishers.has(packId)) {
    throw new IpcError(PACK_SIGNED_ERROR.publisherExists, `本机已存在整合包标识为 ${packId} 的发布密钥`, { pack_id: packId });
  }

  const dto: PublisherDto = {
    pack_id: packId,
    signer: nextSigner(`${packId}:signer`),
    backup_keys: [nextSigner(`${packId}:backup`)],
    epoch: 1,
    serial: 0,
    manifest_url: null,
    files_base: null,
    backup_exported: true,
  };
  state.publishers.set(packId, { dto, passphrase, publishedFiles: new Set() });
  // 与后端一致：生成成功就记下实例与标识的关联和当时的配置，不等发布
  state.instanceOptions.set(id, options);
  state.instancePackId.set(id, packId);
  return clonePublisher(dto);
}

function importPublisherBackup(args: MockArgs): PublisherDto {
  const id = requireString(args, "id", "import_publisher_backup");
  const options = parsePublishOptions(args.options);
  const path = requireString(args, "path", "import_publisher_backup").trim();
  const passphrase = requireString(args, "passphrase", "import_publisher_backup");
  const link = requireString(args, "link", "import_publisher_backup").trim();

  if (path === "" || !path.toLowerCase().endsWith(".petalfall-keys")) {
    throw new IpcError(PACK_SIGNED_ERROR.backupInvalid, "无法解析备份文件：请选择 .petalfall-keys 文件");
  }
  if (passphrase === "" || passphrase === "wrong") {
    throw new IpcError(PACK_SIGNED_ERROR.passphraseWrong, "私钥口令不正确");
  }
  const hashAt = link.indexOf("#petalfall-key=");
  if (hashAt < 0 || (!link.startsWith("http://") && !link.startsWith("https://"))) {
    throw new IpcError(PACK_SIGNED_ERROR.linkInvalid, "订阅链接缺少有效的 #petalfall-key= 公钥");
  }
  if (path.toLowerCase().includes("mismatch")) {
    throw new IpcError(PACK_SIGNED_ERROR.keyMismatch, "备份文件中的私钥与当前清单的签名密钥不匹配");
  }
  acquireMockInstance(id, "modifying").release();

  const manifestUrl = link.slice(0, hashAt);
  const fileBase = path.split(/[\\/]/).pop() ?? "restored-pack.petalfall-keys";
  const rawPackId = fileBase.replace(/\.petalfall-keys$/i, "").toLowerCase().replace(/[^a-z0-9-]+/g, "-").replace(/^-+|-+$/g, "");
  const packId = PACK_ID_RE.test(rawPackId) ? rawPackId : "restored-pack";

  const existing = state.publishers.get(packId);
  const dto: PublisherDto = existing
    ? {
        ...clonePublisher(existing.dto),
        manifest_url: manifestUrl,
        backup_exported: true,
      }
    : {
        pack_id: packId,
        signer: nextSigner(`${packId}:imported`),
        backup_keys: [nextSigner(`${packId}:imported-backup`)],
        epoch: 1,
        serial: 3,
        manifest_url: manifestUrl,
        files_base: null,
        backup_exported: true,
      };
  state.publishers.set(packId, {
    dto,
    passphrase,
    publishedFiles: existing ? new Set(existing.publishedFiles) : new Set(),
  });
  // 与后端一致：恢复成功就记下实例与标识的关联和当时的配置，标识以备份为准
  state.instanceOptions.set(id, { ...options, pack_id: packId });
  state.instancePackId.set(id, packId);
  return clonePublisher(dto);
}

function rotatePublisherKey(args: MockArgs): PublisherDto {
  const packId = requireString(args, "packId", "rotate_publisher_key").trim();
  const backupPath = requireString(args, "backupPath", "rotate_publisher_key").trim();
  const passphrase = requireString(args, "passphrase", "rotate_publisher_key");
  const newBackupDestination = requireString(args, "newBackupDestination", "rotate_publisher_key").trim();

  const record = state.publishers.get(packId);
  if (record === undefined) {
    throw new IpcError(PACK_SIGNED_ERROR.backupRequired, `未找到 ${packId} 的发布者记录`);
  }
  if (backupPath === "" || !backupPath.toLowerCase().endsWith(".petalfall-keys")) {
    throw new IpcError(PACK_SIGNED_ERROR.backupInvalid, "无法解析备份文件：请选择 .petalfall-keys 文件");
  }
  if (newBackupDestination === "" || !newBackupDestination.toLowerCase().endsWith(".petalfall-keys")) {
    throw new IpcError(PACK_SIGNED_ERROR.backupInvalid, "新备份文件须使用 .petalfall-keys 扩展名");
  }
  if (passphrase !== record.passphrase) {
    throw new IpcError(PACK_SIGNED_ERROR.passphraseWrong, "私钥口令不正确");
  }

  const promoted = record.dto.backup_keys[0] ?? nextSigner(`${packId}:rotated`);
  const nextBackup = nextSigner(`${packId}:backup-next`);
  record.dto = {
    ...record.dto,
    signer: promoted,
    backup_keys: [nextBackup],
    epoch: record.dto.epoch + 1,
    serial: 0,
    backup_exported: true,
  };
  return clonePublisher(record.dto);
}

function previewPackPublish(args: MockArgs): PublishPreviewWire {
  const id = requireString(args, "id", "preview_pack_publish");
  const facts = mockInstanceFacts(id);
  const saved = state.instanceOptions.get(id) ?? null;
  const linkedPackId = saved?.pack_id ?? state.instancePackId.get(id) ?? null;
  const publisherRecord = linkedPackId === null ? undefined : state.publishers.get(linkedPackId);

  const mc = facts?.mc_version ?? "1.21.1";
  const firstLoader = facts?.loaders[0];
  const loader = firstLoader === undefined ? { kind: "fabric", version: "0.16.10" } : { kind: firstLoader, version: "0.16.10" };

  return {
    instance_id: id,
    minecraft: mc,
    loader,
    entries: defaultEntries(),
    files: defaultFiles(),
    saved: saved === null ? null : structuredClone(saved),
    publisher: publisherRecord === undefined ? null : clonePublisher(publisherRecord.dto),
    blocked: null,
  };
}

function parsePublishOptions(raw: unknown): PublishOptionsArg {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    throw new IpcError("invalid_argument", "发布参数格式无效", { field: "options" });
  }
  const obj = raw as PublishOptionsArg;
  if (typeof obj.pack_id !== "string" || !PACK_ID_RE.test(obj.pack_id)) {
    throw new IpcError("invalid_argument", "整合包标识不合法", { field: "pack_id" });
  }
  if (typeof obj.name !== "string" || obj.name.trim() === "") {
    throw new IpcError("invalid_argument", "整合包名称不能为空", { field: "name" });
  }
  if (typeof obj.manifest_url !== "string" || (!obj.manifest_url.startsWith("http://") && !obj.manifest_url.startsWith("https://"))) {
    throw new IpcError("invalid_argument", "清单地址须为 http 或 https 地址", { field: "manifest_url" });
  }
  return structuredClone(obj);
}

function publishPack(args: MockArgs): Promise<PublishOutcomeDto> {
  const read = argReader(PUBLISH_PACK_COMMAND, args);
  const taskId = read.string("taskId");
  const id = read.string("id");
  const passphrase = read.string("passphrase");
  const destination = read.string("destination").trim();
  const options = parsePublishOptions(args.options);

  ensureMockGameDir(args, PUBLISH_PACK_COMMAND);

  if (destination === "") {
    throw new IpcError("invalid_argument", "发布目标文件夹不能为空", { field: "destination" });
  }
  if (destination.toLowerCase().includes("non-empty") || destination.toLowerCase().includes("occupied")) {
    throw new IpcError(PACK_SIGNED_ERROR.destinationNotEmpty, "发布目标文件夹不为空");
  }

  const record = state.publishers.get(options.pack_id);
  if (record === undefined || !record.dto.backup_exported) {
    throw new IpcError(PACK_SIGNED_ERROR.backupRequired, "尚未导出发布密钥备份文件");
  }
  if (passphrase !== record.passphrase) {
    throw new IpcError(PACK_SIGNED_ERROR.passphraseWrong, "私钥口令不正确");
  }

  const hold = acquireMockInstance(id, "modifying");
  const includedSet = new Set(options.include);
  const selectedFiles = defaultFiles().filter((file) => {
    const first = file.path.split("/")[0];
    return includedSet.has(first) || includedSet.has(file.path);
  });

  return runMockTask(taskId, async () => {
    phase(taskId, PUBLISH_PLAN, "export_hash");
    emitCoreEvent({ task_id: taskId, kind: "publish", stage: { kind: "hash", count: selectedFiles.length } });
    await sleepStep(taskId);

    phase(taskId, PUBLISH_PLAN, "export_identify");
    emitCoreEvent({ task_id: taskId, kind: "publish", stage: { kind: "query_modrinth", count: selectedFiles.filter((f) => f.path.startsWith("mods/")).length } });
    await sleepStep(taskId);

    const platformFiles = options.self_host_all ? [] : selectedFiles.filter((f) => f.source === "platform");
    const ownerFiles = options.self_host_all ? selectedFiles : selectedFiles.filter((f) => f.source === "owner");
    const newOwnerFiles = ownerFiles.filter((f) => !record.publishedFiles.has(f.path));
    const newBytes = newOwnerFiles.reduce((sum, f) => sum + f.size, 0);

    phase(taskId, PUBLISH_PLAN, "export_pack");
    emitCoreEvent({ task_id: taskId, kind: "publish", stage: { kind: "write", count: newOwnerFiles.length } });
    const totalFiles = Math.max(1, newOwnerFiles.length);
    for (let step = 0; step <= 2; step += 1) {
      if (step > 0) await sleepStep(taskId);
      emitCoreEvent({
        task_id: taskId,
        kind: "download",
        total: totalFiles,
        finished: Math.round((totalFiles * step) / 2),
        bytes: Math.round((newBytes * step) / 2),
        total_bytes: newBytes,
        transferred: 0,
        speed: 0,
      });
    }

    phase(taskId, PUBLISH_PLAN, "export_verify");
    emitCoreEvent({ task_id: taskId, kind: "publish", stage: { kind: "verify" } });
    await sleepStep(taskId);

    record.dto.serial += 1;
    record.dto.manifest_url = options.manifest_url;
    record.dto.files_base = options.files_base;
    for (const file of newOwnerFiles) record.publishedFiles.add(file.path);
    state.instanceOptions.set(id, options);
    state.instancePackId.set(id, options.pack_id);
    recordMockExport(destination);

    return {
      destination,
      epoch: record.dto.epoch,
      serial: record.dto.serial,
      link: `${options.manifest_url}#petalfall-key=${record.dto.signer.key}`,
      new_files: newOwnerFiles.length,
      new_bytes: newBytes,
      platform_files: platformFiles.length,
      owner_files: ownerFiles.length,
    };
  }).finally(hold.release);
}

/** 测试辅助：预置一个已导出备份的发布者状态。 */
export function seedMockPublisher(
  instanceId: string,
  packId: string,
  passphrase: string,
  overrides: Partial<PublisherDto> = {},
): PublisherDto {
  const dto: PublisherDto = {
    pack_id: packId,
    signer: nextSigner(`${packId}:seed-signer`),
    backup_keys: [nextSigner(`${packId}:seed-backup`)],
    epoch: 1,
    serial: 1,
    manifest_url: `https://pack.example.org/${packId}/manifest.json`,
    files_base: `https://pack.example.org/${packId}/files/`,
    backup_exported: true,
    ...overrides,
  };
  state.publishers.set(packId, { dto, passphrase, publishedFiles: new Set() });
  state.instancePackId.set(instanceId, packId);
  return clonePublisher(dto);
}

export const handlers: MockHandlers = {
  get_publisher_for_instance: getPublisherForInstance,
  create_publisher_key: createPublisherKey,
  import_publisher_backup: importPublisherBackup,
  rotate_publisher_key: rotatePublisherKey,
  preview_pack_publish: previewPackPublish,
  [PUBLISH_PACK_COMMAND]: publishPack,
};

export function reset(): void {
  state.publishers.clear();
  state.instanceOptions.clear();
  state.instancePackId.clear();
  state.keySeq = 0;
}
