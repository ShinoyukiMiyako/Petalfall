// 还没装好的实例的说法的简体中文源表。

const PROGRESS_WHERE = "进度可在下载任务中查看。";

export const INSTALL_STAGE_COPY = {
  title: "安装完成后可用",
  /** 安装任务在跑：任务标题本身就是「安装 1.21.1 + Fabric 0.16.10」「导入整合包 RLCraft」这样的动宾短语。 */
  running: (taskTitle: string) => `正在${taskTitle}。${PROGRESS_WHERE}`,
  queued: `安装任务排队中，前面的任务完成后将自动开始。${PROGRESS_WHERE}`,
  /** 概览顶部的安装横幅已经写了在装什么、给了进度与入口，下面这块只说装好后这里有什么。 */
  overviewAfter: "安装完成后，此处将显示存档、Mod 与实例信息。",
  /** 任务已经结束、实例列表还没重扫到结果：装好了还是没装成，扫完才知道。 */
  landing: "安装任务已结束，正在刷新实例列表…",
  failedTitle: { create: "安装失败", modpack: "导入失败" },
  retry: "重试",
  viewBlocked: "查看这些文件",
  viewTasks: "查看下载任务",
} as const;
