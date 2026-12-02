// 导出诊断包的入口流程：保存对话框、导出、统一错误处理。崩溃诊断页与「设置 · 关于」共用，所以放在 pages/shared。

import { useCallback, useEffect, useRef, useState } from "react";
import { DIAG_BUNDLE_COPY } from "../../copy/flows";
import { APP_NAME_EN } from "../../lib/app-info";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";

const pad = (n: number): string => String(n).padStart(2, "0");

/** 默认文件名：<APP_NAME_EN>-diagnostics[-<实例 id>]-<YYYYMMDD-HHmmss>.zip，按 now 的本地时间。 */
export function diagnosticBundleFileName(instanceId: string | null, now: Date): string {
  const date = `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}`;
  const time = `${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`;
  const instance = instanceId === null ? "" : `-${instanceId}`;
  return `${APP_NAME_EN}-diagnostics${instance}-${date}-${time}.zip`;
}

/** busy：导出进行中（对话框打开期间不算）。start 不会 reject：取消对话框直接返回，失败经 useRunner 报「无法导出诊断包」。 */
export function useExportDiagnosticBundle(): { busy: boolean; start(instanceId: string | null): Promise<void> } {
  const actions = useLauncherActions();
  const { saveFile } = useShell();
  const run = useRunner();
  const [busy, setBusy] = useState(false);
  // 导出要几秒，期间离开页面时按钮已经卸载，结束后不再回写它的状态
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const start = useCallback(
    async (instanceId: string | null) => {
      const picked = await run(
        () =>
          saveFile(
            { title: DIAG_BUNDLE_COPY.dialogTitle, filter: { name: DIAG_BUNDLE_COPY.filter, extensions: ["zip"] } },
            diagnosticBundleFileName(instanceId, new Date()),
          ),
        DIAG_BUNDLE_COPY.failed,
      );
      if (!picked.ok || picked.value === null) return;
      const dest = picked.value;
      setBusy(true);
      await run(() => actions.exportDiagnosticBundle(instanceId, dest), DIAG_BUNDLE_COPY.failed);
      if (alive.current) setBusy(false);
    },
    [actions, run, saveFile],
  );

  return { busy, start };
}
