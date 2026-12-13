// 从桌面快捷方式来的启动请求。双击快捷方式打开落樱，或落樱已开着时由新进程交过来，请求都先放在后端等着取：
// 外壳挂在使用须知之后，等首次启动向导走完、设置、账户与实例首查都到了再取，之后每收到通知再取一次，
// 逐条交给状态层照界面上的启动流程走（没有账户、启动前整合包检查、同号确认都照常）。办不了的以通知说明原因。

import { useEffect, useState } from "react";
import { ACTION_ERROR } from "../copy/notices";
import { SHORTCUT_COPY } from "../copy/shortcut";
import { onExternalLaunch, takeExternalLaunches, type ExternalLaunchDto } from "../ipc/shortcuts";
import { useLauncherActions, useLauncherSelector } from "../state/launcher";
import type { LauncherState } from "../state/store";
import { useRunner } from "./useRunner";

/** 取请求的时机：向导走完（它负责选定游戏目录），启动要用的设置、账户与实例都已读到。 */
export function externalLaunchReady(state: LauncherState): boolean {
  const { status } = state;
  return state.firstRun === false && status.settings.kind === "ready" && status.accounts.kind === "ready" && status.instances.kind === "ready";
}

/** 失败通知的标题：认得出实例时照启动失败的说法，参数认不出时说是快捷方式本身的问题。 */
function failureTitle(request: ExternalLaunchDto): string {
  return request.kind === "instance" ? ACTION_ERROR.launch(request.version_id) : SHORTCUT_COPY.launchError;
}

export function useExternalLaunches(): void {
  const actions = useLauncherActions();
  const run = useRunner();
  const ready = useLauncherSelector(externalLaunchReady);
  // 每收到一次通知加一：请求放在后端，没到时机时通知来了也不丢，时机到了一并取走
  const [signals, setSignals] = useState(0);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void run(
      () =>
        onExternalLaunch(() => setSignals((n) => n + 1)).then((release) => {
          if (disposed) release();
          else unlisten = release;
        }),
      SHORTCUT_COPY.readError,
    );
    return () => {
      disposed = true;
      if (unlisten !== null) unlisten();
    };
  }, [run]);

  useEffect(() => {
    if (!ready) return;
    void run(async () => {
      for (const request of await takeExternalLaunches()) {
        await run(() => actions.launchFromShortcut(request), failureTitle(request));
      }
    }, SHORTCUT_COPY.readError);
  }, [ready, signals, actions, run]);
}
