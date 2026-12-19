// 还没装好的实例的说法的英文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./install-stage.zh-CN";

const PROGRESS_WHERE = "You can follow the progress in Downloads.";

export const INSTALL_STAGE_COPY = {
  title: "Available once installed",
  running: (taskTitle: string) => `In progress: ${taskTitle}. ${PROGRESS_WHERE}`,
  queued: `The installation is queued and will start automatically when the tasks ahead of it finish. ${PROGRESS_WHERE}`,
  overviewAfter: "Worlds, mods, and instance details will appear here once the installation finishes.",
  landing: "The installation task has ended. Refreshing the instance list…",
  failedTitle: { create: "Installation failed", modpack: "Import failed" },
  retry: "Retry",
  viewBlocked: "View these files",
  viewTasks: "View Downloads",
} satisfies Copy<typeof zh.INSTALL_STAGE_COPY>;
