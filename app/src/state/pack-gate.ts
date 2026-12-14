// 启动前门禁卡片与自动跟随确认页的轻量外部容器。
// 同时只挂一张门禁卡；新的请求到来时旧的按 cancel 结算，确保等待中的启动流程不会永久挂起。

import { useSyncExternalStore } from "react";
import type { PackGateVerdictDto } from "../ipc/pack-gate";

export type {
  AutoFollowPreviewDto,
  BlockCauseDto,
  DetachOutcomeDto,
  GateMode,
  PackGateNoticeDto,
  PackGateVerdictDto,
  PackLinkPreviewDto,
  RevocationStatusDto,
  UnreachableReason,
  VersionChoiceDto,
  VersionLinkDto,
} from "../ipc/pack-gate";

/** update_and_launch 是确认卡上的「更新」：启动前检查时更新完接着启动，整合包卡上的「立即更新」只更新。 */
export type PackGateChoice = "update_and_launch" | "launch_current" | "roll_back" | "use_latest" | "launch_anyway" | "detach" | "enable_restricted" | "cancel";

/** 门禁卡从哪里来：启动前检查，或整合包卡上的「立即更新」（不启动游戏，卡上不给启动类的选择）。 */
export type PackGatePurpose = "launch" | "update";

export interface PackGatePrompt {
  instanceId: string;
  verdict: Extract<PackGateVerdictDto, { kind: "confirm" | "takedown" | "blocked" }>;
  purpose: PackGatePurpose;
}

type ConfirmVerdict = Extract<PackGatePrompt["verdict"], { kind: "confirm" }>;

/** update_modpack 的 confirmed 里表示签名档新增主机已经玩家确认的键，与后端的 SIGNED_NEW_HOSTS_CONFIRM_KEY 相同。 */
const SIGNED_NEW_HOSTS_CONFIRM_KEY = "signed_new_hosts";

/**
 * 确认卡上点了更新时交给更新任务的确认键：计划列出的各条原因，加上签名档卡上列出的新增主机。后端靠这次检查登记的
 * 主机确认在任务开工时就用掉了，下载中途失败后重试会报计划已变化；写进任务参数，重试时原样带着。
 */
export function packGateConfirmedKeys(verdict: ConfirmVerdict): string[] {
  const keys = verdict.reasons.map((r) => r.key);
  const signed = verdict.signed ?? null;
  // 迁址目标后端一律算作新增主机，列在同一条里，不用另看迁址提示
  if (signed !== null && signed.confirm.some((c) => c.kind === "new_hosts")) keys.push(SIGNED_NEW_HOSTS_CONFIRM_KEY);
  return keys;
}

/**
 * 签名档的确认卡上没有可应用的新版本、只能按上次的内容启动：被拦下（密钥吊销另走吊销卡），或连不上整合包服务器、
 * 服主又要求离线时先确认。
 */
export function signedLaunchPreviousOnly(verdict: ConfirmVerdict): boolean {
  const signed = verdict.signed ?? null;
  if (signed === null) return false;
  if (signed.block !== null) return signed.block.kind !== "signer_revoked";
  return verdict.reasons.length === 0 && signed.confirm.length === 0 && signed.notices.some((n) => n.kind === "unreachable" && n.ask);
}

/**
 * 各门禁卡允许的选择集合：吊销拦截卡不提供仍然启动，工程吊销与签名密钥吊销不提供回到上一版或启动当前版本；
 * 下载设置未开启的签名档不能直接更新，只能开启设置后重新检查。「立即更新」来的卡不给按当前版本启动与仍然启动，
 * 签名档没有可应用的新版本时只剩取消。
 */
export function allowedPackGateChoices(verdict: PackGatePrompt["verdict"], purpose: PackGatePurpose): readonly PackGateChoice[] {
  const signedBlockKind = verdict.signed?.block?.kind;
  const isSignerRevoked = signedBlockKind === "signer_revoked";
  const launching = purpose === "launch";
  switch (verdict.kind) {
    case "confirm":
      if (isSignerRevoked) return ["detach", "cancel"];
      if (signedBlockKind === "restricted_files_disabled") return launching ? ["enable_restricted", "launch_current", "cancel"] : ["enable_restricted", "cancel"];
      if (!launching) return signedLaunchPreviousOnly(verdict) ? ["cancel"] : ["update_and_launch", "cancel"];
      return ["update_and_launch", "launch_current", "cancel"];
    case "takedown": {
      if (isSignerRevoked) return ["detach", "cancel"];
      const choices: PackGateChoice[] = [];
      if (verdict.can_roll_back) choices.push("roll_back");
      if (verdict.latest !== null) choices.push("use_latest");
      if (launching) choices.push("launch_anyway");
      choices.push("cancel");
      return choices;
    }
    case "blocked": {
      const choices: PackGateChoice[] = [];
      if (verdict.can_roll_back && verdict.cause.kind !== "revoked_project" && !isSignerRevoked) choices.push("roll_back");
      choices.push("detach", "cancel");
      return choices;
    }
  }
}

interface PendingGate {
  prompt: PackGatePrompt;
  resolve: (choice: PackGateChoice) => void;
}

let pending: PendingGate | null = null;
const promptListeners = new Set<() => void>();

function notifyPrompt(): void {
  for (const listener of [...promptListeners]) listener();
}

function subscribePrompt(listener: () => void): () => void {
  promptListeners.add(listener);
  return () => {
    promptListeners.delete(listener);
  };
}

export function getPackGatePrompt(): PackGatePrompt | null {
  return pending === null ? null : pending.prompt;
}

/** 状态容器挂出一张卡并等回答；同时只挂一张，新的到来时旧的按 cancel 结算。 */
export function askPackGate(prompt: PackGatePrompt): Promise<PackGateChoice> {
  const previous = pending;
  pending = null;
  if (previous !== null) previous.resolve("cancel");
  return new Promise<PackGateChoice>((resolve) => {
    pending = { prompt, resolve };
    notifyPrompt();
  });
}

export function usePackGatePrompt(): PackGatePrompt | null {
  return useSyncExternalStore(subscribePrompt, getPackGatePrompt, getPackGatePrompt);
}

export function answerPackGate(choice: PackGateChoice): void {
  const current = pending;
  if (current === null) return;
  const allowed = allowedPackGateChoices(current.prompt.verdict, current.prompt.purpose);
  if (!allowed.includes(choice)) {
    throw new Error(`门禁卡 ${current.prompt.verdict.kind} 不允许选择 ${choice}`);
  }
  pending = null;
  notifyPrompt();
  current.resolve(choice);
}

/** 门禁卡挂起期间实例改名时，同步迁移卡片绑定的实例 id。 */
export function renamePackGatePrompt(from: string, to: string): void {
  if (pending === null || pending.prompt.instanceId !== from) return;
  pending = { ...pending, prompt: { ...pending.prompt, instanceId: to } };
  notifyPrompt();
}

/** 门禁卡挂起期间实例被删时，按取消结算并收起卡片。 */
export function cancelPackGateFor(instanceId: string): void {
  if (pending === null || pending.prompt.instanceId !== instanceId) return;
  const current = pending;
  pending = null;
  notifyPrompt();
  current.resolve("cancel");
}

// ---------------------------------------------------------------- 自动跟随确认页请求

const autoFollowRequests = new Set<string>();
const autoFollowListeners = new Set<() => void>();

function notifyAutoFollow(): void {
  for (const listener of [...autoFollowListeners]) listener();
}

function subscribeAutoFollow(listener: () => void): () => void {
  autoFollowListeners.add(listener);
  return () => {
    autoFollowListeners.delete(listener);
  };
}

/** 请实例页打开自动跟随确认页（导入后预选自动、或订阅入口选择让现有实例跟随）。 */
export function requestAutoFollow(instanceId: string): void {
  if (autoFollowRequests.has(instanceId)) return;
  autoFollowRequests.add(instanceId);
  notifyAutoFollow();
}

export function useAutoFollowRequest(instanceId: string): boolean {
  return useSyncExternalStore(
    subscribeAutoFollow,
    () => autoFollowRequests.has(instanceId),
    () => autoFollowRequests.has(instanceId),
  );
}

export function clearAutoFollowRequest(instanceId: string): void {
  if (!autoFollowRequests.delete(instanceId)) return;
  notifyAutoFollow();
}

/** 测试隔离用：取消挂起中的门禁卡并清空自动跟随请求。 */
export function resetPackGate(): void {
  const current = pending;
  pending = null;
  const hadAutoFollow = autoFollowRequests.size > 0;
  autoFollowRequests.clear();
  if (current !== null) {
    notifyPrompt();
    current.resolve("cancel");
  }
  if (hadAutoFollow) notifyAutoFollow();
}
