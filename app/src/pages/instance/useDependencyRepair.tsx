// 「安装缺少的前置」的完整流程：Mod 页的依赖检查卡与崩溃页的一键尝试共用。

import { useEffect, useRef } from "react";
import type { ConfirmHandle } from "../../launch/host";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions } from "../../state/launcher";
import { planDependencyRepair } from "../../state/queries/instance";
import { DEPS_COPY } from "./copy";
import { repairSummary } from "./deps-model";
import { RepairConfirmBody, type RepairConfirmState } from "./ModDepsPanel";

/** 算不出能装什么时，确认框的确认键改成的另一条出路。 */
export interface RepairFallback {
  label: string;
  onPick(): void;
}

/**
 * 返回的函数走完一次补装，入了队为 true：点击即开确认框，再联网算出每个要求方要补的前置，结果到了原地换内容并放开确认键。
 * 全部装不了或计划失败时在框内写明原因、取消键改叫「关闭」；给了 fallback 时确认键换成它，没给时保持不可按。
 * 确认框先开挡住页面其他控件，离开本页或被别的确认顶掉时晚到的计划不再动当前确认框、也不入队。
 */
export function useDependencyRepair(instanceId: string): (fallback?: RepairFallback) => Promise<boolean> {
  const { openConfirm } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  // 确认框在计划联网前即打开；离开本实例的这一页时立即按取消结算，防止不带实例名的框留在别的页面上
  const dialogRef = useRef<ConfirmHandle | null>(null);
  useEffect(
    () => () => {
      dialogRef.current?.dismiss();
      dialogRef.current = null;
    },
    [instanceId],
  );

  return async (fallback) => {
    const body = (state: RepairConfirmState, onSettled?: () => void) => <RepairConfirmBody state={state} onSettled={onSettled} />;
    const dialog = openConfirm({
      title: DEPS_COPY.repairTitle,
      confirmLabel: DEPS_COPY.repairConfirm,
      confirmDisabled: true,
      body: body({ kind: "loading" }),
    });
    dialogRef.current = dialog;
    let active = true;
    void dialog.result.finally(() => {
      active = false;
      if (dialogRef.current === dialog) dialogRef.current = null;
    });
    const giveUp = async (state: RepairConfirmState): Promise<false> => {
      const patch = fallback === undefined ? {} : { confirmLabel: fallback.label, confirmDisabled: false };
      dialog.update({ body: body(state, () => dialog.update({ cancelLabel: DEPS_COPY.repairClose, ...patch })) });
      if (fallback !== undefined && (await dialog.result)) fallback.onPick();
      return false;
    };

    const planned = await run(() => planDependencyRepair(instanceId), DEPS_COPY.repairFailed);
    if (!active) return false;
    if (!planned.ok) return giveUp({ kind: "failed", reason: describeError(planned.error) });
    const plan = planned.value;
    const summary = repairSummary(plan);
    if (summary.targets === 0) return giveUp({ kind: "empty", unresolved: summary.unresolved });
    dialog.update({ body: body({ kind: "ready", summary }, () => dialog.update({ confirmDisabled: false })) });
    if (!(await dialog.result)) return false;
    return (await run(() => actions.repairModDependencies(instanceId, plan), DEPS_COPY.repairFailed)).ok;
  };
}
