// 托管 Java 的后台自动更新：「自动下载 Java」开着时，启动后等一会儿、之后每隔一段时间，以及每次游戏全部退出后，
// 比较一次托管运行时与 Mojang 清单，把有新版本的主版本排成更新任务。开关关着与首次启动向导期间不排期，也就不联网。
// 到点时断网或有游戏在跑就等到联网、游戏都退出之后再做：游戏占着的运行时后端不会替换，那时排上只会白下一遍等下次。
// 后台检查失败只写控制台：玩家没有发起它，设置的 Java 分区里会重查并原位说明原因。

import { useEffect, useRef, useState } from "react";
import { ACTION_ERROR } from "../copy/flows";
import { useLauncherActions, useLauncherSelector } from "../state/launcher";
import { useOnline } from "../state/online";
import { refreshJavaUpdates } from "../state/queries/catalog";
import { anyGameActive } from "../state/selectors";
import { useRunner } from "./useRunner";

/** 启动后等多久查第一次：让开启动时的实例扫描、账户续期与启动器自己的更新检查。 */
export const JAVA_UPDATE_DELAY_MS = 60_000;
/** Mojang 的运行时一个季度左右才出一版，长时间开着的启动器半天查一次足够。 */
export const JAVA_UPDATE_INTERVAL_MS = 12 * 60 * 60 * 1000;

export function useJavaAutoUpdate(): void {
  const firstRun = useLauncherSelector((s) => s.firstRun);
  const autoDownload = useLauncherSelector((s) => (s.settings === null ? null : s.settings.autoDownloadJava));
  const gameActive = useLauncherSelector(anyGameActive);
  const actions = useLauncherActions();
  const online = useOnline();
  const run = useRunner();
  const enabled = firstRun === false && autoDownload === true;

  const [due, setDue] = useState(false);
  useEffect(() => {
    if (!enabled) {
      setDue(false);
      return;
    }
    let interval: number | null = null;
    const first = window.setTimeout(() => {
      setDue(true);
      interval = window.setInterval(() => setDue(true), JAVA_UPDATE_INTERVAL_MS);
    }, JAVA_UPDATE_DELAY_MS);
    return () => {
      window.clearTimeout(first);
      if (interval !== null) window.clearInterval(interval);
    };
  }, [enabled]);

  // 游戏全部退出时它用的运行时才放开，上一次因被占用推迟的替换这时接着做
  const wasActive = useRef(gameActive);
  useEffect(() => {
    if (wasActive.current && !gameActive && enabled) setDue(true);
    wasActive.current = gameActive;
  }, [enabled, gameActive]);

  useEffect(() => {
    if (!due || !enabled || !online || gameActive) return;
    setDue(false);
    void refreshJavaUpdates().then(
      async (updates) => {
        if (updates.length > 0) console.info(`[java] 托管的 Java 有新版本，排入更新：${updates.map((u) => `${u.major}（${u.installed} → ${u.latest}）`).join("、")}`);
        for (const update of updates) await run(() => actions.updateJava(update.major, { auto: true }), ACTION_ERROR.updateJava);
      },
      (error: unknown) => console.warn("[java] 后台检查 Java 更新失败", error),
    );
  }, [actions, due, enabled, gameActive, online, run]);
}
