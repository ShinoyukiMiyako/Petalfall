// 自托管签名整合包卡片状态与操作的假后端。
// 覆盖 get_signed_status、set_signed_mode、resume_signed_updates、set_signed_groups、unsubscribe_signed 五条命令，
// 并提供测试与陈列页钩子（setMockSignedStatus、makeMockSignedStatus）构造全部八种卡片状态。
// 这里的状态就是后端的绑定：就地更新与回到上一版落地之后经 settleMockSignedApply 结算。

import { IpcError } from "../../errors";
import {
  PACK_SIGNED_ERROR,
  SIGNED_MODES,
  type SignedGroupDto,
  type SignedMode,
  type SignedState,
  type SignedStatusDto,
  type SignerDto,
} from "../../pack-signed";
import type { MockArgs, MockHandlers, MockPersist } from "../types";
import { tauriArgError } from "./config";
import { argReader } from "./discover";
import { mockInstanceIds, setMockInstanceSignedPack } from "./instances";

export const MOCK_SIGNED_SIGNER: SignerDto = {
  key: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
  key_id: "f9d20a18c4017b3e",
  fingerprint: "a1b2 c3d4 e5f6 0718",
};

export const MOCK_SIGNED_GROUPS: readonly SignedGroupDto[] = [
  { id: "shaders", name: "光影支持", summary: "包含光影加载组件与预设", default: true, files: 3, bytes: 4_800_000, restricted_files: 0 },
  { id: "voice", name: "语音聊天", summary: "服务器内置近距离语音", default: false, files: 1, bytes: 1_250_000, restricted_files: 0 },
];

/** 迁址状态的签名档里，服主写下的新清单地址。 */
export const MOCK_SIGNED_MOVED_TO = "https://new.lotus.example.org/manifest.json";

/** 签名档的版本 id，与后端 signed_version_id 同一写法。 */
export function mockSignedVersionId(epoch: number, serial: number): string {
  return `signed-${epoch}-${serial}`;
}

/** 从签名档的版本 id 读回期号与序号；不是这种写法的为 null。 */
export function parseMockSignedVersionId(versionId: string): { epoch: number; serial: number } | null {
  const matched = /^signed-(\d+)-(\d+)$/.exec(versionId);
  return matched === null ? null : { epoch: Number(matched[1]), serial: Number(matched[2]) };
}

/** 启动前检查交给更新任务的摘要哈希：假后端不算计划，按要更新到的那一版的序号写。 */
export function mockSignedPlanDigest(serial: number): string {
  return `signed-digest-${serial}`;
}

/** 按实例名（小写）存放的签名档状态。 */
let statuses = new Map<string, SignedStatusDto>();

/** 按实例名（小写）存放的已应用的可选组，从第一次改选起记；后端拿账本与清单比，这里没有账本。 */
let appliedGroups = new Map<string, readonly string[]>();

// 订阅时已经是最新版，卡片上不显示说明；回到上一版再恢复更新时仍要读到这份清单。
let seenNotes = new Map<string, string>();

/** 订阅时由就地同步账本传入最新清单的说明。 */
export function recordMockSignedNotes(id: string, notes: string | null): void {
  const key = id.toLowerCase();
  if (notes === null) seenNotes.delete(key);
  else seenNotes.set(key, notes);
}

function hasNewerRelease(status: SignedStatusDto): boolean {
  return status.seen_serial !== null && (status.applied_serial === null || status.seen_serial > status.applied_serial);
}

function storeStatus(key: string, status: SignedStatusDto): SignedStatusDto {
  const showNotes = !status.paused && (status.state === "update_available" || status.state === "moved") && hasNewerRelease(status);
  const updated = { ...status, update_notes: showNotes ? seenNotes.get(key) ?? null : null };
  statuses.set(key, updated);
  return updated;
}

/** 构造一份完整的默认签名档状态，供测试与陈列页按字段覆写。 */
export function makeMockSignedStatus(overrides: Partial<SignedStatusDto> = {}): SignedStatusDto {
  return {
    manifest_url: "https://pack.lotus.example.org/manifest.json",
    signer: { ...MOCK_SIGNED_SIGNER },
    epoch: 1,
    mode: "auto",
    paused: false,
    applied_serial: 12,
    seen_serial: 12,
    seen_version: "1.4.2",
    groups: MOCK_SIGNED_GROUPS.map((g) => ({ ...g })),
    selected_groups: ["shaders"],
    state: "ok",
    checked_at: null,
    update_notes: null,
    ...overrides,
  };
}

/** 测试与陈列页钩子：为实例设置签名档状态；传 null 清除。 */
export function setMockSignedStatus(id: string, status: SignedStatusDto | null): void {
  const key = id.toLowerCase();
  appliedGroups.delete(key);
  if (status === null) {
    statuses.delete(key);
    seenNotes.delete(key);
    return;
  }
  const previous = statuses.get(key);
  const sameRelease = previous !== undefined && previous.signer.key === status.signer.key && previous.epoch === status.epoch && previous.seen_serial === status.seen_serial;
  if (!sameRelease || status.update_notes !== null) recordMockSignedNotes(id, status.update_notes);
  storeStatus(key, structuredClone(status));
}

/** 供同层 mock handler（如 pack-gate）读取实例的签名档状态。 */
export function mockSignedStatus(id: string): SignedStatusDto | null {
  const hit = statuses.get(id.toLowerCase());
  return hit === undefined ? null : structuredClone(hit);
}

/** 供 pack-gate 假后端列出改选后还没应用的可选组，元素为组名。 */
export function mockPendingGroups(status: SignedStatusDto, id: string): { added: string[]; removed: string[] } {
  const applied = appliedGroups.get(id.toLowerCase()) ?? status.selected_groups;
  const selected = status.selected_groups;
  return {
    added: status.groups.filter((g) => selected.includes(g.id) && !applied.includes(g.id)).map((g) => g.name),
    removed: status.groups.filter((g) => !selected.includes(g.id) && applied.includes(g.id)).map((g) => g.name),
  };
}

/** 供 pack-gate 假后端在联网检查后记下时刻；暂停时不取清单，时刻不动。 */
export function recordMockSignedCheck(id: string): void {
  const key = id.toLowerCase();
  const current = statuses.get(key);
  if (current !== undefined && !current.paused) statuses.set(key, { ...current, checked_at: Date.now() });
}

/**
 * 供整合包就地更新的假后端在更新或回到上一版落地之后结算绑定，与后端同一口径：已应用的换成落地的这一版；更新解除暂停、
 * 落定改选的可选组，迁址的换用新的清单地址；回到上一版暂停自动更新。
 */
export function settleMockSignedApply(id: string, serial: number, kind: "update" | "rollback"): void {
  const key = id.toLowerCase();
  const current = statuses.get(key);
  if (current === undefined) throw new Error(`mock 实例 ${id} 没有签名整合包绑定`);
  const update = kind === "update";
  if (update) appliedGroups.delete(key);
  const next: SignedStatusDto = {
    ...current,
    manifest_url: update && current.state === "moved" ? MOCK_SIGNED_MOVED_TO : current.manifest_url,
    paused: !update,
    applied_serial: serial,
  };
  storeStatus(key, { ...next, state: settledState(current.state, next) });
}

/**
 * 落地之后卡上的状态，按后端 build_status 的先后：吊销、停服、过期看的是签名者与见过的清单，落地改不了；迁址只有更新换用了
 * 新地址才解除；再往后是暂停、有新版本、正常。可选组在更新时已落定，回到上一版时暂停排在它前面。
 */
function settledState(before: SignedState, next: SignedStatusDto): SignedState {
  if (before === "signer_revoked" || before === "retired" || before === "expired") return before;
  if (before === "moved" && next.paused) return before;
  if (next.paused) return "paused";
  if (hasNewerRelease(next)) return "update_available";
  return "ok";
}

export function reset(): void {
  statuses.clear();
  appliedGroups.clear();
  seenNotes.clear();
}

interface SignedCardSnapshot {
  statuses: [string, SignedStatusDto][];
  appliedGroups: [string, readonly string[]][];
  seenNotes: [string, string][];
}

export const persist: MockPersist = {
  version: 1,
  snapshot: (): SignedCardSnapshot => ({
    statuses: [...statuses],
    appliedGroups: [...appliedGroups],
    seenNotes: [...seenNotes],
  }),
  restore: (data) => {
    const saved = data as SignedCardSnapshot;
    statuses = new Map(saved.statuses);
    appliedGroups = new Map(saved.appliedGroups);
    seenNotes = new Map(saved.seenNotes);
  },
};

function readMode(args: MockArgs): SignedMode {
  const mode = argReader("set_signed_mode", args).string("mode");
  if (!(SIGNED_MODES as readonly string[]).includes(mode)) {
    throw tauriArgError("set_signed_mode", "mode", `unknown variant \`${mode}\``);
  }
  return mode as SignedMode;
}

function readBool(cmd: string, args: MockArgs, key: string): boolean {
  const value = args[key];
  if (typeof value !== "boolean") throw tauriArgError(cmd, key, "expected a boolean");
  return value;
}

function requireStatus(id: string): SignedStatusDto {
  const current = statuses.get(id.toLowerCase());
  if (current === undefined) {
    throw new IpcError(PACK_SIGNED_ERROR.notSubscribed, `实例「${id}」未订阅签名整合包`);
  }
  return current;
}

/** 解除暂停后的状态：卡上写着暂停的改成有无新版本，停服、过期这些优先级更高的状态不变。 */
function unpaused(current: SignedStatusDto): SignedStatusDto {
  if (!current.paused) return current;
  return { ...current, paused: false, state: current.state !== "paused" ? current.state : hasNewerRelease(current) ? "update_available" : "ok" };
}

function getSignedStatus(args: MockArgs): SignedStatusDto | null {
  const id = argReader("get_signed_status", args).string("id");
  return mockSignedStatus(id);
}

function setSignedMode(args: MockArgs): SignedStatusDto {
  const id = argReader("set_signed_mode", args).string("id");
  const mode = readMode(args);
  const current = requireStatus(id);
  const updated = storeStatus(id.toLowerCase(), { ...(mode === "auto" ? unpaused(current) : current), mode });
  return structuredClone(updated);
}

function resumeSignedUpdates(args: MockArgs): SignedStatusDto {
  const id = argReader("resume_signed_updates", args).string("id");
  const updated = storeStatus(id.toLowerCase(), unpaused(requireStatus(id)));
  return structuredClone(updated);
}

function setSignedGroups(args: MockArgs): SignedStatusDto {
  const read = argReader("set_signed_groups", args);
  const id = read.string("id");
  const groups = read.strings("groups");
  const current = requireStatus(id);
  const validIds = new Set(current.groups.map((g) => g.id));
  const selected = [...new Set(groups.filter((g) => validIds.has(g)))];
  const key = id.toLowerCase();
  const applied = appliedGroups.get(key) ?? current.selected_groups;
  appliedGroups.set(key, applied);
  let nextState = current.state;
  if (nextState === "ok" || nextState === "groups_pending") {
    const same = selected.length === applied.length && selected.every((g) => applied.includes(g));
    nextState = same ? "ok" : "groups_pending";
  }
  const updated: SignedStatusDto = {
    ...current,
    selected_groups: selected,
    state: nextState,
  };
  statuses.set(key, updated);
  return structuredClone(updated);
}

function unsubscribeSigned(args: MockArgs): null {
  const id = argReader("unsubscribe_signed", args).string("id");
  readBool("unsubscribe_signed", args, "disablePackMods");
  requireStatus(id);
  setMockSignedStatus(id, null);
  const existing = mockInstanceIds().find((name) => name.toLowerCase() === id.toLowerCase());
  if (existing !== undefined) {
    setMockInstanceSignedPack(existing, false);
  }
  return null;
}

export const handlers: MockHandlers = {
  get_signed_status: getSignedStatus,
  set_signed_mode: setSignedMode,
  resume_signed_updates: resumeSignedUpdates,
  set_signed_groups: setSignedGroups,
  unsubscribe_signed: unsubscribeSigned,
};
