import { ACTION_ERROR, LAUNCH_COPY, TASK_TEXT, TOAST_COPY, failureCopy, failureToastLabel, type FailureFixKind } from "../../copy/flows";
import { launchCauseText } from "../../copy/backend-errors";
import { PACK_GATE_COPY } from "../../copy/pack-follow";
import { SHORTCUT_COPY } from "../../copy/shortcut";
import { SIGNED_NOTICE_COPY } from "../../copy/signed-notices";
import { STATE_ERROR_COPY } from "../../copy/state-errors";
import { formatDate } from "../../domain/format";
import { JAVA_AUTO, type Account, type InstanceSummary } from "../../domain/adapt";
import { sameGameDir } from "../../domain/paths";
import { repairRefusal } from "../../domain/rules";
import { thirdPartyPlain } from "../../domain/third-party-text";
import type { FailureCode, Platform } from "../../domain/types";
import type { LaunchCauseDto } from "../../ipc/backend-reasons";
import { isCancelled, isIpcError } from "../../ipc/errors";
import * as launchIpc from "../../ipc/launch";
import * as modpackSyncIpc from "../../ipc/modpack-sync";
import { ROLLBACK_MODPACK_COMMAND, UPDATE_MODPACK_COMMAND } from "../../ipc/modpack-sync";
import * as packGateIpc from "../../ipc/pack-gate";
import type { GateMode, PackGateNoticeDto, PackGateVerdictDto, SignedNotice } from "../../ipc/pack-gate";
import * as packSignedIpc from "../../ipc/pack-signed";
import * as shortcutsIpc from "../../ipc/shortcuts";
import * as tasksIpc from "../../ipc/tasks";
import { allowedPackGateChoices, askPackGate, packGateConfirmedKeys, type PackGateChoice } from "../pack-gate";
import { MODPACK_HISTORY_RESOURCE, MODPACK_VERSIONS_RESOURCE } from "../queries/modpack";
import { MODPACK_UPDATE_RESOURCE, modpackSyncStatusKey } from "../queries/modpack-follow";
import { requestModpackVersion } from "../queries/pack-link";
import { signedStatusKey } from "../queries/pack-signed-card";
import { invalidate as invalidateResources } from "../resource";
import { activeSession, gameDirInUse, launchAdmission, sessionById, sessionOf } from "../selectors";
import {
  isFailureCode,
  isLoadingPhase,
  isSessionActive,
  sessionCancelled,
  sessionFailed,
  sessionLaunched,
  startSession,
  type SessionState,
} from "../session";
import { instanceAction } from "../toasts";
import type { RawState, FailureFixTarget, LauncherActions } from "./types";
import { packVersion } from "./task-spec";
import { GAME_DIRS_RESOURCE, omitRecordKey } from "./instance-state";
import { freshId, withSession } from "./events";
import type { StoreRuntime } from "./runtime";

/**
 * 用 account 启动时正用着同一账户的那一局（有几局时取最早开的）；没有为 null。离线账户不算：它不经验证服务器，
 * 两局同名也不会互相顶下线。
 */
function sameAccountSession(state: Pick<RawState, "sessions">, account: Account): SessionState | null {
  if (account.kind === "offline") return null;
  const found = state.sessions.find((s) => isSessionActive(s) && s.accountUuid === account.uuid);
  return found === undefined ? null : found;
}

/** 门禁结论落定之后接着做什么：启动前检查放行就启动、更新完接着启动；整合包卡上的「立即更新」只更新。 */
type GateFollowUp =
  | { kind: "launch"; accountUuid: string; quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean }
  | { kind: "update" };

/** 启动类的选择只出现在启动前检查的门禁卡上（allowedPackGateChoices 按来源去掉了它们），立即更新的卡交回它就是违约。 */
function launchFollowUp(follow: GateFollowUp, choice: PackGateChoice): Extract<GateFollowUp, { kind: "launch" }> {
  if (follow.kind !== "launch") throw new Error(`立即更新的门禁卡不提供 ${choice}`);
  return follow;
}

export function createLaunch(store: StoreRuntime) {
  /** 每次启动前整合包检查的自增令牌，用于丢弃已被取消或跳过的过时结果。 */
  let packCheckSeq = 0;
  /** 平台连不上的放行通知，每个平台一次运行只提示一次。 */
  const notifiedUnreachablePlatforms = new Set<Platform>();

  // ---------------------------------------------------------------- 启动内部

  /**
   * 普通启动与直达共用的拦截链：同一实例已在加载或运行时直接返回；安装中抛错；损坏的：补全修不好的报出原因，
   * 直达抛错；被准入规则挡住（另一局在加载、与在跑的局共用工作目录）时抛错；修得好的损坏实例的普通启动转成
   * 「修复并启动」；没有账户先登录，登录后带着同一个 quickPlay 继续；账户正被另一局用着时先弹同号确认。
   * sameAccountConfirmed：玩家已在同号确认里点了启动，这一遍只跳过同号这一步，其余照判。
   */
  /** 启动前通用前置拦截（同步执行，避免普通启动与门禁启动在切入加载/检查态前多出一拍微任务）：确认实例存在、无重入、非安装/损坏、准入通过、有活动账户且通过同号校验。 */
  function launchPreflight(
    id: string,
    quickPlay: launchIpc.QuickPlayArg | null,
    sameAccountConfirmed: boolean,
    confirmedAccountUuid: string | null,
    skipPreLaunch: boolean,
  ): { kind: "ready"; inst: InstanceSummary; account: Account } | { kind: "repair" } | { kind: "stop" } {
    const inst = store.instances.instance(id);
    // 同一实例在多个入口上点启动或正在做启动前检查/门禁确认，只有第一次生效
    if (activeSession(store.raw, id) !== null || store.raw.packChecks[id] !== undefined || store.packGatePending.has(id)) {
      return { kind: "stop" };
    }
    const refusal = launchRefusal(inst, quickPlay);
    if (refusal !== null) throw new Error(refusal);
    // 排在转修复之前：被挡时玩家点的是启动，报出挡路的原因，不改成悄悄排一个补全
    const admission = launchAdmission(store.getState(), inst);
    if (admission !== null) throw new Error(LAUNCH_COPY.admission(admission));
    if (inst.status === "broken") return { kind: "repair" };
    const account = store.account.currentAccount();
    if (account === null) {
      store.set({ login: { kind: "no_account", intent: { kind: "launch", instanceId: id, quickPlay } } });
      return { kind: "stop" };
    }
    const confirmedForCurrentAccount = sameAccountConfirmed && (confirmedAccountUuid === null || account.uuid === confirmedAccountUuid);
    if (!confirmedForCurrentAccount) {
      const shared = sameAccountSession(store.raw, account);
      if (shared !== null) {
        store.set({ launchPrompt: { instanceId: id, sharedWith: shared.instanceId, accountName: account.name, quickPlay, skipPreLaunch } });
        return { kind: "stop" };
      }
    }
    return { kind: "ready", inst, account };
  }

  async function requestLaunch(id: string, quickPlay: launchIpc.QuickPlayArg | null, sameAccountConfirmed = false, gateMode: GateMode = "full"): Promise<void> {
    const pre = launchPreflight(id, quickPlay, sameAccountConfirmed, null, false);
    if (pre.kind === "stop") return;
    if (pre.kind === "repair") {
      await store.actions.repairInstance(id, { launchAfter: true });
      return;
    }
    const { inst, account } = pre;
    if ((inst.modpack !== null && inst.modpack.platform !== null && inst.modpack.projectId !== null) || inst.signedPack === true) {
      await runPackGate(id, account.uuid, quickPlay, sameAccountConfirmed, gateMode);
      return;
    }
    await startLaunch(id, account, quickPlay, false, false);
  }

  /**
   * 失败卡上的「本次跳过」：与重试一样按此刻的当前账户、过同样的准入与同号确认，只是这一局不执行启动前命令。
   * 不再做整合包的启动前检查：失败的那一次已经过了检查，启动前命令是在那之后才执行的。
   */
  async function launchSkippingPreLaunch(id: string, quickPlay: launchIpc.QuickPlayArg | null, sameAccountConfirmed: boolean): Promise<void> {
    const pre = launchPreflight(id, quickPlay, sameAccountConfirmed, null, true);
    if (pre.kind === "stop") return;
    if (pre.kind === "repair") {
      await store.actions.repairInstance(id, { launchAfter: true });
      return;
    }
    await startLaunch(id, pre.account, quickPlay, false, true);
  }

  /** 门禁检查或门禁卡等待结束后放行启动：重走实例存在/状态/准入/账户与同号校验，绝不沿用等待前的旧实例名或旧账户。 */
  async function launchAfterPackGate(
    id: string,
    quickPlay: launchIpc.QuickPlayArg | null,
    sameAccountConfirmed: boolean,
    confirmedAccountUuid: string,
  ): Promise<void> {
    const pre = launchPreflight(id, quickPlay, sameAccountConfirmed, confirmedAccountUuid, false);
    if (pre.kind === "stop") return;
    if (pre.kind === "repair") {
      await store.actions.repairInstance(id, { launchAfter: true });
      return;
    }
    await startLaunch(pre.inst.id, pre.account, quickPlay, false, false);
  }

  /** 启动前整合包检查：以 token 隔离取消与跳过，以 renamedSince 追踪在途改名；结果落定后按结论放行、排更新或挂出门禁卡。 */
  async function runPackGate(
    id: string,
    accountUuid: string,
    quickPlay: launchIpc.QuickPlayArg | null,
    sameAccountConfirmed: boolean,
    mode: GateMode,
  ): Promise<void> {
    const renameMark = store.renames.length;
    const currentId = () => store.instances.renamedSince(id, renameMark);
    const token = ++packCheckSeq;
    const startedAt = Date.now();
    store.packCheckContext.set(id, { accountUuid, quickPlay, sameAccountConfirmed });
    store.set((raw) => ({ packChecks: { ...raw.packChecks, [id]: { quickPlay, startedAt, token } } }));
    let verdict: PackGateVerdictDto;
    try {
      verdict = await packGateIpc.packGateCheck(id, mode);
    } catch (error) {
      const curId = currentId();
      if (store.disposed || store.raw.packChecks[curId]?.token !== token) return;
      clearPackCheck(curId, token);
      throw error;
    }
    const curId = currentId();
    if (store.disposed || store.raw.packChecks[curId]?.token !== token) return;
    const needsPrompt = verdict.kind === "confirm" || verdict.kind === "takedown" || verdict.kind === "blocked";
    // 检查会记下核对时刻，也可能见到新清单；整合包卡开着时跟着刷新
    invalidateResources(signedStatusKey(curId));
    // 进入门禁卡等待前先占住 packGatePending，再清 packChecks，保证重入拦截无空窗
    if (needsPrompt) store.packGatePending.add(curId);
    clearPackCheck(curId, token);
    await applyPackGateVerdict(id, renameMark, { kind: "launch", accountUuid, quickPlay, sameAccountConfirmed }, verdict);
  }

  /**
   * 签名档整合包卡上的「立即更新」。从检查到确认卡作答一直占着 packGatePending：这期间点启动按重入挡掉，
   * 不会并行再跑一遍启动前检查、排出第二个更新任务。
   */
  async function runUpdateNow(id: string, known: PackGateVerdictDto | undefined): Promise<PackGateVerdictDto | null> {
    store.instances.instance(id);
    if (store.instances.sessionActiveFor(id)) throw new Error(STATE_ERROR_COPY.gameRunning(id));
    // 启动前检查或它的门禁卡正占着这个实例：同一个新版本由那边处理
    if (store.raw.packChecks[id] !== undefined || store.packGatePending.has(id)) return null;
    const renameMark = store.renames.length;
    const currentId = () => store.instances.renamedSince(id, renameMark);
    store.packGatePending.add(id);
    try {
      let verdict = known;
      if (verdict === undefined) {
        verdict = await packGateIpc.packGateCheck(id, "full");
        // 检查会记下核对时刻，也可能见到新清单
        invalidateResources(signedStatusKey(currentId()));
        invalidateResources(modpackSyncStatusKey(currentId()));
      }
      if (store.disposed) return null;
      return await applyPackGateVerdict(id, renameMark, { kind: "update" }, verdict);
    } finally {
      store.packGatePending.delete(currentId());
    }
  }

  function clearPackCheck(id: string, token?: number): void {
    const current = store.raw.packChecks[id];
    if (current === undefined) return;
    if (token !== undefined && current.token !== token) return;
    store.packCheckContext.delete(id);
    store.set((raw) => ({ packChecks: omitRecordKey(raw.packChecks, id) }));
  }

  function cancelPackCheck(id: string): void {
    clearPackCheck(id);
  }

  async function skipPackCheck(id: string): Promise<void> {
    const ctx = store.packCheckContext.get(id);
    if (store.raw.packChecks[id] === undefined || ctx === undefined) return;
    await runPackGate(id, ctx.accountUuid, ctx.quickPlay, ctx.sameAccountConfirmed, "local_only");
  }

  function handlePackGateNotice(id: string, notice: PackGateNoticeDto | null): void {
    if (notice === null) {
      if (store.raw.packEntryHints[id] !== undefined) store.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, id) }));
      return;
    }
    if (notice.kind !== "takedown_acknowledged" && store.raw.packEntryHints[id] !== undefined) {
      store.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, id) }));
    }
    switch (notice.kind) {
      case "unreachable": {
        if (notifiedUnreachablePlatforms.has(notice.platform)) return;
        notifiedUnreachablePlatforms.add(notice.platform);
        const version = thirdPartyPlain(notice.version_label, "version");
        store.pushToast(
          "warning",
          PACK_GATE_COPY.notice.unreachableTitle(notice.platform),
          PACK_GATE_COPY.notice.unreachableBody(notice.platform, notice.reason, version),
        );
        return;
      }
      case "not_verified": {
        const version = thirdPartyPlain(notice.version_label, "version");
        store.pushToast("warning", PACK_GATE_COPY.notice.notVerifiedTitle, PACK_GATE_COPY.notice.notVerifiedBody(version));
        return;
      }
      case "updates_paused":
        store.pushToast("info", PACK_GATE_COPY.notice.updatesPausedTitle, PACK_GATE_COPY.notice.updatesPausedBody[notice.scope]);
        return;
      case "deferred": {
        const version = thirdPartyPlain(notice.version_label, "version");
        store.pushToast("info", PACK_GATE_COPY.notice.deferredTitle, PACK_GATE_COPY.notice.deferredBody(version, formatDate(notice.apply_after_ms)));
        return;
      }
      case "content_changed": {
        const version = thirdPartyPlain(notice.version_label, "version");
        store.pushToast("warning", PACK_GATE_COPY.notice.contentChangedTitle, PACK_GATE_COPY.notice.contentChangedBody(version));
        return;
      }
      case "ownership_changed":
        invalidateResources(modpackSyncStatusKey(id));
        store.pushToast("warning", PACK_GATE_COPY.notice.ownershipChangedTitle, PACK_GATE_COPY.notice.ownershipChangedBody);
        return;
      case "takedown_acknowledged": {
        const hint = PACK_GATE_COPY.notice.takedownAcknowledgedHint(formatDate(notice.until_ms));
        store.set((raw) => ({ packEntryHints: { ...raw.packEntryHints, [id]: hint } }));
        return;
      }
    }
  }

  /** launchAfter：启动前检查排的更新，做完接着启动；「立即更新」排的不带。 */
  function enqueueGateUpdate(
    id: string,
    versionId: string,
    versionLabel: string,
    planDigest: string,
    confirmed: readonly string[],
    launchAfter: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean } | undefined,
  ): void {
    const inst = store.instances.instance(id);
    const packName = inst.modpack?.name ?? inst.name;
    const fromVersion = inst.modpack?.version ?? null;
    const pack = thirdPartyPlain(packName, "project_name");
    const title = TASK_TEXT.modpackUpdateTitle(pack);
    const detail = TASK_TEXT.modpackUpdateDetail(packVersion(fromVersion), packVersion(versionLabel), id);
    const args = {
      id,
      versionId,
      planDigest,
      confirmed: [...confirmed],
      choices: { restore_missing: [], keep_missing: [], adopt_pack: [] },
    };
    store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: id, spec: { command: UPDATE_MODPACK_COMMAND, args } }, "update", launchAfter);
  }

  async function enqueueGateRollback(
    id: string,
    renameMark: number,
    launchAfter: { quickPlay: launchIpc.QuickPlayArg | null; sameAccountConfirmed: boolean } | undefined,
  ): Promise<void> {
    const beforeId = store.instances.renamedSince(id, renameMark);
    store.instances.instance(beforeId);
    if (store.instances.sessionActiveFor(beforeId)) throw new Error(STATE_ERROR_COPY.gameRunning(beforeId));
    const syncStatus = await modpackSyncIpc.modpackSyncStatus(beforeId);
    if (store.disposed) return;
    const curId = store.instances.renamedSince(id, renameMark);
    const inst = store.instances.instance(curId);
    if (store.instances.sessionActiveFor(curId)) throw new Error(STATE_ERROR_COPY.gameRunning(curId));
    const target = syncStatus.rollback_target;
    if (target === null) throw new Error(STATE_ERROR_COPY.noModpackBackup(curId));
    const packName = inst.modpack?.name ?? inst.name;
    const title = TASK_TEXT.modpackRollbackTitle(thirdPartyPlain(packName, "project_name"));
    const detail = TASK_TEXT.modpackUpdateDetail(packVersion(inst.modpack?.version ?? null), packVersion(target.version.version_number), curId);
    const args = { id: curId, backupId: target.backup_id, allowUnlisted: true };
    store.queue.enqueueModpackSync({ kind: "modpack", title, detail, instanceId: curId, spec: { command: ROLLBACK_MODPACK_COMMAND, args } }, "rollback", launchAfter);
  }

  function handleSignedGateNotices(id: string, notices: readonly SignedNotice[] | undefined): void {
    if (notices === undefined || notices.length === 0) return;
    for (const notice of notices) {
      switch (notice.kind) {
        case "unreachable": {
          const copy = SIGNED_NOTICE_COPY.unreachable(notice.serial);
          store.pushToast("warning", copy.title, copy.body);
          break;
        }
        case "expired":
          store.pushToast("warning", SIGNED_NOTICE_COPY.expired.title, SIGNED_NOTICE_COPY.expired.body);
          break;
        case "retired":
          invalidateResources(signedStatusKey(id));
          store.pushToast("info", SIGNED_NOTICE_COPY.retired.title, SIGNED_NOTICE_COPY.retired.body);
          break;
        case "moved":
          invalidateResources(signedStatusKey(id));
          store.pushToast("info", SIGNED_NOTICE_COPY.moved.title, SIGNED_NOTICE_COPY.moved.body);
          break;
        case "signer_rotated": {
          invalidateResources(signedStatusKey(id));
          const copy = SIGNED_NOTICE_COPY.signerRotated(notice.signer.fingerprint);
          store.pushToast("info", copy.title, copy.body);
          break;
        }
        case "new_groups":
          invalidateResources(signedStatusKey(id));
          store.pushToast("info", SIGNED_NOTICE_COPY.newGroups.title, SIGNED_NOTICE_COPY.newGroups.body);
          break;
      }
    }
  }

  /**
   * 按门禁结论放行、排更新或挂出门禁卡。立即更新（follow 为 update）不启动游戏：放行的结论原样交回；门禁卡上除了取消
   * 没有别的可选时不挂卡，也把结论交回；在卡上点了取消同样交回。交回的结论由整合包卡显示，其余情形返回 null。
   */
  async function applyPackGateVerdict(initialId: string, renameMark: number, follow: GateFollowUp, verdict: PackGateVerdictDto): Promise<PackGateVerdictDto | null> {
    const currentId = () => store.instances.renamedSince(initialId, renameMark);
    const launchAfter = follow.kind === "launch" ? { quickPlay: follow.quickPlay, sameAccountConfirmed: follow.sameAccountConfirmed } : undefined;
    switch (verdict.kind) {
      case "proceed": {
        if (follow.kind === "update") return verdict;
        const curId = currentId();
        if (store.getState().instances.some((i) => i.id === curId)) {
          handlePackGateNotice(curId, verdict.notice);
          handleSignedGateNotices(curId, verdict.signed?.notices);
        }
        await launchAfterPackGate(curId, follow.quickPlay, follow.sameAccountConfirmed, follow.accountUuid);
        return null;
      }
      case "update": {
        const curId = currentId();
        if (store.instances.sessionActiveFor(curId)) return null;
        handleSignedGateNotices(curId, verdict.signed?.notices);
        enqueueGateUpdate(curId, verdict.version_id, verdict.version_label, verdict.plan_digest, [], launchAfter);
        return null;
      }
      case "confirm":
      case "takedown":
      case "blocked": {
        const purpose = follow.kind === "launch" ? "launch" : "update";
        if (follow.kind === "update" && allowedPackGateChoices(verdict, purpose).every((choice) => choice === "cancel")) return verdict;
        let holdingPending = true;
        const releasePending = () => {
          if (!holdingPending) return;
          holdingPending = false;
          store.packGatePending.delete(currentId());
        };
        try {
          const choice = await askPackGate({ instanceId: currentId(), verdict, purpose });
          const curId = currentId();
          if (store.disposed) return null;
          // 立即更新的卡上点了取消：这次检查的结论照样交回整合包卡显示，卡上还可以就地确认
          if (choice === "cancel") return follow.kind === "update" ? verdict : null;
          if (choice === "update_and_launch" && verdict.kind === "confirm") {
            if (store.instances.sessionActiveFor(curId)) return null;
            enqueueGateUpdate(curId, verdict.version_id, verdict.version_label, verdict.plan_digest, packGateConfirmedKeys(verdict), launchAfter);
            return null;
          }
          if (choice === "launch_current") {
            const launch = launchFollowUp(follow, choice);
            releasePending();
            await launchAfterPackGate(curId, launch.quickPlay, launch.sameAccountConfirmed, launch.accountUuid);
            return null;
          }
          if (choice === "enable_restricted") {
            await store.actions.updateSettings({ downloadRestrictedCurseforgeFiles: true });
            if (store.disposed) return null;
            // 重跑的放行要过启动拦截链，占着会被当成重入挡掉；重跑同步占上 packChecks，放开与占上之间没有空窗。
            // 立即更新的重跑同样先放开，它进门时自己再占上
            releasePending();
            if (follow.kind === "update") return await runUpdateNow(currentId(), undefined);
            await runPackGate(currentId(), follow.accountUuid, follow.quickPlay, follow.sameAccountConfirmed, "full");
            return null;
          }
          if (choice === "roll_back") {
            await enqueueGateRollback(initialId, renameMark, launchAfter);
            return null;
          }
          if (choice === "use_latest") {
            invalidateResources(`${MODPACK_UPDATE_RESOURCE}:${curId}`);
            invalidateResources(`${MODPACK_VERSIONS_RESOURCE}:${curId}`);
            if (verdict.kind === "takedown" && verdict.latest !== null) {
              requestModpackVersion(curId, {
                versionId: verdict.latest.version_id,
                versionLabel: verdict.latest.version_label,
                packHash: null,
              });
            }
            return null;
          }
          if (choice === "launch_anyway") {
            const launch = launchFollowUp(follow, choice);
            store.instances.instance(curId);
            const untilMs = await packGateIpc.packGateAcknowledgeTakedown(curId);
            if (store.disposed) return null;
            const afterAckId = currentId();
            if (store.getState().instances.some((i) => i.id === afterAckId)) {
              const hint = PACK_GATE_COPY.notice.takedownAcknowledgedHint(formatDate(untilMs));
              store.set((raw) => ({ packEntryHints: { ...raw.packEntryHints, [afterAckId]: hint } }));
            }
            releasePending();
            await launchAfterPackGate(afterAckId, launch.quickPlay, launch.sameAccountConfirmed, launch.accountUuid);
            return null;
          }
          if (choice === "detach") {
            const inst = store.instances.instance(curId);
            if (inst.signedPack === true || verdict.signed?.block?.kind === "signer_revoked") {
              await packSignedIpc.unsubscribeSigned(curId, true);
              if (store.disposed) return null;
              const afterDetachId = currentId();
              store.instances.modsChanged(afterDetachId);
              invalidateResources(signedStatusKey(afterDetachId));
              invalidateResources(modpackSyncStatusKey(afterDetachId));
              store.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, afterDetachId) }));
              await store.fetchInstances();
              store.pushToast("success", SIGNED_NOTICE_COPY.unsubscribed.title, SIGNED_NOTICE_COPY.unsubscribed.body);
              return null;
            }
            const outcome = await packGateIpc.detachModpack(curId);
            if (store.disposed) return null;
            const afterDetachId = currentId();
            store.instances.modsChanged(afterDetachId);
            for (const prefix of [MODPACK_VERSIONS_RESOURCE, MODPACK_HISTORY_RESOURCE, MODPACK_UPDATE_RESOURCE]) {
              invalidateResources(`${prefix}:${afterDetachId}`);
            }
            store.set((raw) => ({ packEntryHints: omitRecordKey(raw.packEntryHints, afterDetachId) }));
            await store.fetchInstances();
            store.pushToast("success", PACK_GATE_COPY.detached.title, PACK_GATE_COPY.detached.body(outcome.disabled));
            return null;
          }
          throw new Error(`门禁卡 ${verdict.kind} 交回了无法处理的选择 ${choice}`);
        } finally {
          releasePending();
        }
      }
    }
  }

  /**
   * 启动拦截里与别的局无关的拒绝，能往下走为 null。拦截链里判一次；失败通知上的重试、同号确认之后再走拦截链时都会
   * 重新判：通知留着或确认框开着的工夫实例可能开始重装，或被重扫成修不好。
   */
  function launchRefusal(inst: InstanceSummary, quickPlay: launchIpc.QuickPlayArg | null): string | null {
    if (inst.status === "installing") return LAUNCH_COPY.stillInstalling;
    if (inst.status !== "broken") return null;
    // 入口都按原因禁用了修复并启动，还走到这里的是边角路径：失败通知上的重试点下去时实例已重扫成修不好、补全完成后
    // 接着启动时仍修不好。排上补全也只会被后端拒，不排任务，与「修复实例」一样把原因交给调用方的错误处理。
    // 排在直达之前，直达的重试也走到这里
    const refusal = repairRefusal(inst);
    if (refusal !== null) return refusal;
    // 修复完成后的自动启动是普通启动，带不上直达目标：入口按损坏禁用直达。直达失败后点重试、实例已重扫成修得好的
    // 损坏时会走到这里，报给玩家的是先修复，标题沿用调用方的启动失败
    return quickPlay !== null ? LAUNCH_COPY.needsRepair : null;
  }

  /**
   * offlineFallback：失败卡上的「以离线方式进单人」，这一局不刷新登录；能否放行由后端凭它记下的上一次失败判定。
   * skipPreLaunch：失败卡上的「本次跳过」，这一局不执行实例的启动前命令。
   */
  async function startLaunch(
    instanceId: string,
    account: Account,
    quickPlay: launchIpc.QuickPlayArg | null,
    offlineFallback: boolean,
    skipPreLaunch: boolean,
  ): Promise<void> {
    const taskId = freshId("launch");
    // 会话在调 IPC 之前建好：launch_game 返回前推来的阶段、启动器提醒与游戏输出都按这个会话 id 落进这一局
    const session = startSession(instanceId, taskId, account, Date.now(), quickPlay);
    // 不动 launchPrompt：别处在后台接着开的另一局（登录后、补全后）不该收走此刻开着的同号确认
    store.set((raw) => ({ sessions: withSession(raw.sessions, session) }));
    if (store.raw.settings !== null && store.raw.settings.selectedVersion !== instanceId) {
      store.background(ACTION_ERROR.selectInstance, store.actions.selectInstance(instanceId));
    }
    // 启动的结局（失败码、取消）是会话状态的一部分，不是异常：在这里转成会话；其余错误拿掉这一局的乐观会话后原样抛出
    await launchIpc.launchGame({ taskId, versionId: instanceId, accountUuid: account.uuid, offlineName: null, offlineFallback, skipPreLaunch, quickPlay }).then(
      (launched) => {
        store.events.updateSession(taskId, (s) => sessionLaunched(s, taskId, Date.now()));
        // 启动途中自动下载的托管运行时不经过 Java 任务，本机 Java 列表要在这里失效
        invalidateResources("java");
        if (launched.offline) {
          const copy = TOAST_COPY.offlineLaunched(instanceId);
          store.pushToast("info", copy.title, copy.body);
        }
        // 缺的文件波及整局游戏时要说出来：满屏方块、没有声音看上去像游戏或整合包坏了，只写在启动日志里玩家找不到
        if (launched.asset_effects !== undefined) {
          const copy = TOAST_COPY.assetsMissingInGame(instanceId, launched.asset_effects);
          store.pushToast("warning", copy.title, copy.body);
        }
        // 开关仍显示已开启，不说的话玩家会一直在共用文件夹里找这一局的截图
        if (launched.screenshots_not_shared === true) {
          const copy = TOAST_COPY.screenshotsNotShared(instanceId);
          store.pushToast("warning", copy.title, copy.body);
        }
      },
      (error: unknown) => {
        store.net.reportFailure(error);
        store.results.rescanHeld(instanceId);
        // 失败与取消也写下了这一局的结局，日志页的对局列表与最近一次启动的日志都要重读
        invalidateResources(`log:${instanceId}`);
        const s = sessionById(store.raw, taskId);
        if (s === null) throw error;
        if (isCancelled(error)) {
          store.events.updateSession(taskId, (cur) => sessionCancelled(cur, taskId, Date.now()));
          return;
        }
        if (isIpcError(error) && isFailureCode(error.code)) {
          failLaunch(s, error.code, error.detail);
          return;
        }
        // 登录已失效而被拒绝降级：失败卡改给「重新登录」；其余拒绝原因（离线账户、启动器重开后不记得上次的失败）交给外层
        const refusal = offlineFallback ? launchIpc.offlineFallbackRefusal(error) : null;
        if (refusal !== null && refusal.reason === "relogin_required") {
          failLaunch(s, "account_relogin", { account: refusal.account });
          return;
        }
        store.events.removeSession(taskId);
        // 直达的存档已被移走：入口手里的存档列表过时了，重读一遍，免得那一行留着让人再点
        if (quickPlay !== null && quickPlay.kind === "singleplayer" && isIpcError(error) && error.code === launchIpc.WORLD_NOT_FOUND_CODE) {
          invalidateResources(`content:${instanceId}`);
        }
        // 版本文件是在启动器之外没的：列表还当它完好，重扫之后入口才换成「修复并启动」，不然玩家只能对着通知一遍遍点启动
        if (isIpcError(error) && error.code === launchIpc.VERSION_NOT_INSTALLED_CODE) {
          store.background(ACTION_ERROR.refreshInstances, store.fetchInstances());
        }
        throw error;
      },
    );
  }

  /** 失败横幅的主按钮正是刚做完的这件事（done），横幅再留着就是过时的话。这件事管不到的失败（账户、网络）下次启动还会撞上，留着。 */
  function dismissRepairedFailure(id: string, done: readonly FailureFixKind[]): void {
    const s = sessionOf(store.raw, id);
    if (s === null || s.phase !== "failed" || s.failure === null) return;
    const { fix } = failureCopy(s.failure.code, s.failure.params, { accountName: s.accountName, accountKind: s.accountKind, javaPinned: false });
    if (done.includes(fix.kind)) store.events.removeSession(s.taskId);
  }

  function failLaunch(s: SessionState, code: FailureCode, detail: unknown): void {
    const params: Record<string, string | number> = {};
    if (typeof detail === "object" && detail !== null) {
      for (const [key, value] of Object.entries(detail as Record<string, unknown>)) {
        if (typeof value === "string" || typeof value === "number") params[key] = value;
        // 文件没备齐、进程起不来的原因带着种类与参数，在这里按界面语言写成字符串
        else if (typeof value === "object" && value !== null && "kind" in value) params[key] = launchCauseText(value as LaunchCauseDto);
      }
    }
    const failed = sessionFailed(s, s.taskId, { code, params }, Date.now());
    store.events.updateSession(s.taskId, () => failed);
    // 通知的操作是修复动作的第一个按钮。javaPinned 只影响第二个按钮，这里不读实例设置
    const copy = failureCopy(code, params, { accountName: s.accountName, accountKind: s.accountKind, javaPinned: false });
    const action = instanceAction(failed.instanceId, (instanceId) => ({ label: failureToastLabel(copy.fix), ...fixTarget({ ...failed, instanceId }, copy.fix.kind) }));
    store.pushToast("error", TOAST_COPY.launchFailed(s.instanceId), copy.title, action);
  }

  /** 启动失败的修复动作落到哪里：导航类给路由，命令类给要执行的函数。失败通知与启动入口共用这一份映射。 */
  function fixTarget(s: SessionState, kind: FailureFixKind): FailureFixTarget {
    const instanceId = s.instanceId;
    switch (kind) {
      case "retry": {
        // 重试、改为自动选择 Java 后立即重启、重新登录后继续，都是同一次启动再来一遍，直达目标一起带上；
        // 下载 Java 后的自动启动挂在下载任务上，按普通启动继续
        const quickPlay = s.quickPlay;
        return { run: () => requestLaunch(instanceId, quickPlay), errorTitle: ACTION_ERROR.launch(instanceId) };
      }
      case "repair":
        return {
          run: async () => {
            // 启动失败后会重扫，实例此刻可能已是补全修不好的：排上也会被后端拒，不排任务，把原因报出来
            const refusal = repairRefusal(store.instances.instance(instanceId));
            if (refusal !== null) throw new Error(refusal);
            await store.actions.repairInstance(instanceId);
          },
          errorTitle: ACTION_ERROR.repair,
        };
      case "reinstall_loader":
        return { run: () => store.actions.repairInstance(instanceId, { reinstallLoader: true }), errorTitle: ACTION_ERROR.reinstallLoader };
      case "download_java": {
        const major = s.failure === null ? undefined : s.failure.params.major;
        if (typeof major !== "number") throw new Error("java_missing 缺少 major");
        return { run: () => store.actions.installJava(major, { launchAfter: instanceId }), errorTitle: ACTION_ERROR.installJava };
      }
      case "auto_java": {
        const quickPlay = s.quickPlay;
        return {
          run: async () => {
            await store.actions.updateInstanceSettings(instanceId, { java: JAVA_AUTO });
            await requestLaunch(instanceId, quickPlay);
          },
          errorTitle: ACTION_ERROR.launch(instanceId),
        };
      }
      case "auto_default_java": {
        const quickPlay = s.quickPlay;
        return {
          run: async () => {
            await store.actions.updateSettings({ defaultJava: JAVA_AUTO });
            await requestLaunch(instanceId, quickPlay);
          },
          errorTitle: ACTION_ERROR.launch(instanceId),
        };
      }
      case "relogin": {
        const accountUuid = s.accountUuid;
        const quickPlay = s.quickPlay;
        return { run: () => store.actions.relogin(accountUuid, { kind: "launch", instanceId, quickPlay }), errorTitle: ACTION_ERROR.relogin };
      }
      case "launch_offline_once": {
        const accountUuid = s.accountUuid;
        return {
          // 用失败的那一局的账户，不看此刻的当前账户：降级判据是这个账户上一次的失败
          run: async () => {
            if (activeSession(store.raw, instanceId) !== null) return;
            const inst = store.instances.instance(instanceId);
            if (inst.status === "installing") throw new Error(LAUNCH_COPY.stillInstalling);
            if (inst.status === "broken") {
              // 失败通知留着时实例可能已被重扫成损坏：以离线方式进单人带不上补全，修不好的说为什么修不好，修得好的叫玩家先修复
              const refusal = repairRefusal(inst);
              throw new Error(refusal === null ? LAUNCH_COPY.needsRepair : refusal);
            }
            // 失败通知会一直留着，点下去时别的局可能正在加载或占着同一个工作目录。不走拦截链，所以在这里按同一条准入规则判；
            // 也不弹同号确认：离线令牌只能进单人，不会与另一局在服务器上互相顶下线
            const admission = launchAdmission(store.getState(), inst);
            if (admission !== null) throw new Error(LAUNCH_COPY.admission(admission));
            const account = store.raw.accounts.find((a) => a.uuid === accountUuid);
            if (account === undefined) throw new Error(`账户 ${accountUuid} 不存在`);
            // 以离线方式进单人只能玩单人：失败的那一局是直达存档时照旧直达那个存档，直达服务器的目标丢掉，进标题画面
            const quickPlay = s.quickPlay !== null && s.quickPlay.kind === "singleplayer" ? s.quickPlay : null;
            await startLaunch(instanceId, account, quickPlay, true, false);
          },
          errorTitle: ACTION_ERROR.launch(instanceId),
        };
      }
      case "skip_pre_launch_once": {
        const quickPlay = s.quickPlay;
        return { run: () => launchSkippingPreLaunch(instanceId, quickPlay, false), errorTitle: ACTION_ERROR.launch(instanceId) };
      }
      case "open_game_dir":
        return { run: () => store.actions.openFolder("game_dir"), errorTitle: ACTION_ERROR.openFolder };
      case "open_logs":
        return { to: { page: "instance", id: instanceId, tab: "logs" } };
      case "pick_java":
        return { to: { page: "instance", id: instanceId, tab: "settings" } };
      case "open_client_id_settings":
        // client_id 在常规分区的高级卡片里
        return { to: { page: "settings", section: "general" } };
      case "rename_instance":
        return { to: { page: "instance", id: instanceId, tab: "overview", open: "rename" } };
      case "change_game_dir":
        return { to: { page: "settings", section: "storage" } };
    }
  }

  return {
    requestLaunch,
    launchSkippingPreLaunch,
    runUpdateNow,
    cancelPackCheck,
    skipPackCheck,
    dismissRepairedFailure,
    fixTarget,
  };
}

export function createLaunchActions(store: StoreRuntime) {
  return {
    // ---- 启动会话
    async launch(id) {
      await store.launch.requestLaunch(id, null);
    },
    async quickPlay(id, target) {
      await store.launch.requestLaunch(id, target);
    },
    async launchFromShortcut(request) {
      if (request.kind === "invalid") throw new Error(SHORTCUT_COPY.invalid);
      const current = store.queue.currentGameDir();
      if (current === null) throw new Error("还没读到当前的游戏目录，不能办快捷方式的启动请求");
      const gone = () => !store.getState().instances.some((i) => i.id === request.version_id);
      // 几个游戏目录里可以有同名实例：先回到快捷方式记下的那个目录再找实例
      if (!sameGameDir(current, request.game_dir)) {
        if (gameDirInUse(store.getState())) throw new Error(SHORTCUT_COPY.otherDirectoryBusy);
        await store.actions.setGameDirectory(request.game_dir);
        invalidateResources(GAME_DIRS_RESOURCE);
        // 实例已从那个目录删除、改名或移走时切回原来的目录：失效的快捷方式不该换掉玩家当前用的游戏目录
        if (gone()) {
          await store.actions.setGameDirectory(current);
          throw new Error(SHORTCUT_COPY.instanceGone(request.version_id));
        }
      }
      if (gone()) throw new Error(SHORTCUT_COPY.instanceGone(request.version_id));
      await store.launch.requestLaunch(request.version_id, request.quick_play);
    },
    async createDesktopShortcut(id, quickPlay, name) {
      await shortcutsIpc.createDesktopShortcut(id, quickPlay, name);
      store.pushToast("success", SHORTCUT_COPY.created(name));
    },
    async stop(sessionId) {
      const s = sessionById(store.raw, sessionId);
      if (s === null || !isSessionActive(s)) return;
      // 10 s 时限从发出请求起算，覆盖 IPC 本身与之后等待结局的整段
      const ended = store.events.waitSessionEnd(sessionId);
      const request = (async () => {
        if (!isLoadingPhase(s.phase)) return launchIpc.stopGame(sessionId);
        const wasRunning = await tasksIpc.cancelTask(sessionId);
        // 取消到达时启动刚好完成：此时游戏已在运行，改为结束游戏
        const cur = sessionById(store.raw, sessionId);
        if (!wasRunning && cur !== null && cur.phase === "running") await launchIpc.stopGame(sessionId);
      })();
      await Promise.all([request, ended]);
    },
    dismissSession(sessionId) {
      const s = sessionById(store.raw, sessionId);
      if (s === null || isSessionActive(s)) return;
      store.events.removeSession(sessionId);
    },
    async resolveLaunchPrompt(accept) {
      const prompt = store.raw.launchPrompt;
      if (prompt === null) return;
      store.set({ launchPrompt: null });
      if (!accept) return;
      // 确认框开着的工夫别的局可能开始加载、实例可能开始重装：整条拦截链再走一遍，只跳过已经答过的同号这一步
      if (prompt.skipPreLaunch) await store.launch.launchSkippingPreLaunch(prompt.instanceId, prompt.quickPlay, true);
      else await store.launch.requestLaunch(prompt.instanceId, prompt.quickPlay, true);
    },
    async skipPackCheck(id) {
      await store.launch.skipPackCheck(id);
    },
    cancelPackCheck(id) {
      store.launch.cancelPackCheck(id);
    },
    failureFix(sessionId, kind) {
      const s = sessionById(store.raw, sessionId);
      if (s === null || s.phase !== "failed") throw new Error(`会话 ${sessionId} 不是启动失败的会话`);
      return store.launch.fixTarget(s, kind);
    },
  } satisfies Partial<LauncherActions>;
}
