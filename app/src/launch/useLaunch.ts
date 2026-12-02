// 一个实例的启动入口：视图 + 入口上的全部动作。胶囊、卡片底栏、侧栏右键菜单、命令面板都经它，
// 动作一律经外层统一错误处理执行，入口本身不写 try/catch。
//
// 「正在结束」是纯界面态：确认结束游戏或点了取消启动、IPC 还没返回的这段时间，由发起操作的入口持有，不进状态容器。
// 超时（10 s）由动作本身以错误结束，经统一错误处理弹「无法结束游戏进程」，入口回到原状态。

import { useCallback, useEffect, useState } from "react";
import { ACTION_ERROR, CONFIRM_COPY, INSTANCE_IN_USE_COPY, LAUNCH_COPY, lockReason, type FailureCopy, type FailureFixKind } from "../copy/flows";
import { javaPinned, type InstanceSummary } from "../domain/adapt";
import { locksOf, type InstanceLocks } from "../domain/instance-locks";
import { repairRefusal } from "../domain/rules";
import { useLauncherActions, useLauncherSelector } from "../state/launcher";
import { useInstanceSettings } from "../state/queries/instance";
import { reimportRoute } from "../state/route";
import { getInstance, launchAdmission, sameAdmission, savesBusy } from "../state/selectors";
import { useLaunchHost } from "./host";
import { launchFailure, launchView, launchViewEqual, type LaunchView } from "./launchView";

export interface LaunchEntry {
  instance: InstanceSummary;
  view: LaunchView;
  /** 正在结束（界面态）：只在 loading / running 视图下有意义。 */
  stopping: boolean;
  /** failed 视图的文案与修复动作；其余视图为 null。 */
  failure: FailureCopy | null;
  /**
   * 此刻不能启动的原因，依次：存档正在备份、恢复或导出，正在移到其他游戏目录，别的实例正以它为基底，继承链上的基底正忙
   * （这几样后端会以 instance_busy 拒绝）；最后是准入规则：另一局正在加载，或另一局占着同一个工作目录（后端报 busy）。
   * 失败、已结束的会话视图下按实例此刻的状态算：还在安装是 LAUNCH_COPY.stillInstalling；已被重扫成损坏时点下去排的是补全，
   * 与 repairBlocked 同一份原因（修不好的那一句、挡住补全的锁，或者准入）；其余与就绪时同一份，「重新启动」同样受准入挡。
   * 入口据此带原因禁用启动与重新启动，取消、结束、查看诊断不受影响；能启动为 null。
   */
  blocked: string | null;
  /**
   * 损坏实例此刻不能修复的原因：补全修不好时是后端给的原因（补全会以同一句话拒绝）；否则是后端占着它或别的实例正以它为基底，
   * 补全排上也会被 instance_busy 拒绝；最后是准入规则，启动拦截在转修复之前判它，被挡时排不上补全。入口据此带原因禁用
   * 「修复并启动」；重新导入建的是新实例，不受影响。
   * 能修复或不是损坏视图为 null。
   */
  repairBlocked: string | null;
  /** 实例入口下方的一行提示（例如下架确认后七天内的提醒）；没有为 null。 */
  hint: string | null;
  /** 启动（就绪、已结束、失败、崩溃后再启动）；损坏时由状态容器转成「修复并启动」，整合包没导入完的去重新导入。 */
  launch(): void;
  /** 取消启动：加载阶段，不确认。 */
  cancel(): void;
  /** 结束游戏：运行中，先确认。 */
  stop(): void;
  /** 收起失败或崩溃的会话。 */
  dismiss(): void;
  openCrash(): void;
  openLogs(): void;
  /** 执行失败会话的修复动作。 */
  fix(kind: FailureFixKind): void;
  /** 跳过启动前整合包检查，直接按本地规则核对后启动。 */
  skipCheck(): void;
  /** 取消正在进行的启动前整合包检查。 */
  cancelCheck(): void;
}

export function useLaunch(instanceId: string): LaunchEntry {
  // 按片订阅：别的实例的下载进度、这一局的游戏日志都不让入口重渲染
  const actions = useLauncherActions();
  const host = useLaunchHost();
  const inst = useLauncherSelector((s) => getInstance(s, instanceId));
  const view = useLauncherSelector((s) => launchView(s, getInstance(s, instanceId)), launchViewEqual);
  const busySaves = useLauncherSelector((s) => savesBusy(s, getInstance(s, instanceId)));
  // 就绪视图里已带着准入，损坏视图与失败、已结束的会话视图没有：单独订阅一份，别的局阶段推进时结果不变就不重渲染
  const admission = useLauncherSelector((s) => launchAdmission(s, getInstance(s, instanceId)), sameAdmission);
  const hint = useLauncherSelector((s) => s.packEntryHints[instanceId] ?? null);
  const [stopping, setStopping] = useState(false);

  // spawn_failed 的第二个按钮只在实例固定了 Java 时出现，要读实例设置；其余视图不发这个请求
  const needsSettings = view.kind === "failed" && view.code === "spawn_failed";
  const settings = useInstanceSettings(needsSettings ? instanceId : null);
  const settingsError = settings.status === "error" ? settings.error : null;
  useEffect(() => {
    if (settingsError === null) return;
    // 读不出设置时不提供第二个按钮；错误照常交给外层报告，不悄悄吞掉
    void host.run(() => Promise.reject(settingsError), ACTION_ERROR.readInstanceSettings);
  }, [host, settingsError]);
  const failure = view.kind === "failed" ? launchFailure(view, settings.status === "ready" && javaPinned(settings.data)) : null;

  const name = inst.name;
  const isBroken = view.kind === "broken";
  const reimport = view.kind === "broken" && view.reimport;
  // 结束、取消、收起与修复作用于入口此刻画的那一局，按它的会话 id 发出：确认框开着时那一局结束、同一实例又开了新的一局，
  // 确认后结束的仍是确认时那一局（已结束的为空操作），不会落到新的那一局上
  const sessionId = "session" in view ? view.session.taskId : null;

  const launch = useCallback(() => {
    if (reimport) {
      host.go(reimportRoute(inst));
      return;
    }
    void host.run(() => actions.launch(instanceId), isBroken ? ACTION_ERROR.repair : ACTION_ERROR.launch(name));
  }, [actions, host, inst, instanceId, isBroken, name, reimport]);

  const endSession = useCallback(async () => {
    setStopping(true);
    await host.run(() => actions.stop(requireSessionId(sessionId, instanceId)), ACTION_ERROR.stop);
    setStopping(false);
  }, [actions, host, instanceId, sessionId]);

  const cancel = useCallback(() => {
    void endSession();
  }, [endSession]);

  const stop = useCallback(() => {
    void (async () => {
      const ok = await host.confirm({ ...CONFIRM_COPY.stopGame(name), tone: "danger" });
      if (ok) await endSession();
    })();
  }, [endSession, host, name]);

  const dismiss = useCallback(() => actions.dismissSession(requireSessionId(sessionId, instanceId)), [actions, instanceId, sessionId]);
  const openCrash = useCallback(() => host.go({ page: "instance", id: instanceId, tab: "crash" }), [host, instanceId]);
  const openLogs = useCallback(() => host.go({ page: "instance", id: instanceId, tab: "logs" }), [host, instanceId]);
  const skipCheck = useCallback(() => {
    void host.run(() => actions.skipPackCheck(instanceId), ACTION_ERROR.launch(name));
  }, [actions, host, instanceId, name]);
  const cancelCheck = useCallback(() => actions.cancelPackCheck(instanceId), [actions, instanceId]);

  const fix = useCallback(
    (kind: FailureFixKind) => {
      void host.run(async () => {
        const target = actions.failureFix(requireSessionId(sessionId, instanceId), kind);
        if ("to" in target) {
          host.go(target.to);
          return;
        }
        await host.run(target.run, target.errorTitle);
      }, ACTION_ERROR.launch(name));
    },
    [actions, host, instanceId, name, sessionId],
  );

  // 启动入口只在这个实例没有活动会话时才问这几项，损坏视图同样，会话这一项恒为 false
  const locks = locksOf(inst, false);
  const admissionBlocked = admission !== null ? LAUNCH_COPY.admission(admission) : null;
  // 实例锁排在准入之前：锁是这个实例与它的基底自己的事，别的局放开了照样起不来
  const lockBlocked = busySaves ? LAUNCH_COPY.savesBusy : locks.launch !== null ? launchLockReason(locks.launch) : admissionBlocked;
  // 损坏实例上点启动，启动拦截排的是补全：损坏视图的「修复并启动」与会话视图下的「启动」「重新启动」都按这一份禁用。
  // 修不好的说后端给的原因，排在锁之前：锁放开了照样修不好，「完成后才能补全」是兑现不了的话。准入排最后，与就绪时同理；
  // 拦截链先判准入再转修复，被挡时点下去只会报准入那句、排不上补全，入口不能留着可点
  const unrepairable = inst.status === "broken" ? repairRefusal(inst) : null;
  const repairLock = inst.status === "broken" ? lockReason(locks.repair, "repair") : undefined;
  const repairGate = unrepairable !== null ? unrepairable : repairLock !== undefined ? repairLock : admissionBlocked;
  // 失败、已结束的会话视图排在实例自身的状态之前（见 launchView），入口照样给「启动」「重新启动」，点下去却由启动拦截按实例此刻的
  // 状态分路：还在安装的以同一句拒绝，损坏的转成修复并启动。所以按实际要走的那条路禁用，这两种都不再看启动的锁：
  // 前者锁放开了照样起不来，后者排的是补全，挡它的是补全的锁（含改动 Mod 与继承链上的基底正忙），连同准入
  const sessionView = view.kind === "failed" || view.kind === "stopped";
  const blocked = sessionView && inst.status === "installing" ? LAUNCH_COPY.stillInstalling : sessionView && inst.status === "broken" ? repairGate : lockBlocked;
  const repairBlocked = isBroken && !reimport ? repairGate : null;
  return { instance: inst, view, stopping, failure, blocked, repairBlocked, hint, launch, cancel, stop, dismiss, openCrash, openLogs, fix, skipCheck, cancelCheck };
}

/** 启动锁的禁用原因。 */
function launchLockReason(lock: NonNullable<InstanceLocks["launch"]>): string {
  if (lock === "moving") return LAUNCH_COPY.moving;
  if (lock === "cloning") return LAUNCH_COPY.cloning;
  if (lock.kind === "inherited") return INSTANCE_IN_USE_COPY.launch(lock.usedBy);
  return LAUNCH_COPY.baseBusy(lock.base, lock.activity);
}

/** 入口只在带会话的视图上给结束、取消、收起与修复；别的视图上被调到是入口画错了动作。 */
function requireSessionId(sessionId: string | null, instanceId: string): string {
  if (sessionId === null) throw new Error(`实例 ${instanceId} 的启动入口此刻没有会话`);
  return sessionId;
}
