// 新建、导入还没装好的实例：五个标签都换成同一块说明（在装什么、进度去哪看、去下载任务的入口），概览顶部另给安装进度。
// 盘上还没有装好的实例目录，正常内容要的存档、Mod、设置、日志与诊断都读不到；画骨架只会一直等下去，过 10 秒再报「比平时慢」。
// 装好、实例扫到之后 installStage 变成 none，页面换回正常的标签内容。

import { useState } from "react";
import { ACTION_ERROR, taskFailureReason } from "../../copy/flows";
import { INSTALL_STAGE_COPY } from "../../copy/install-stage";
import { useReflow } from "../../lib/reflow";
import { useNav } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useOnline } from "../../state/online";
import type { InstanceTab } from "../../state/route";
import type { BlockedFileDto } from "../../state/store";
import { movingKeys, retryBlockedReason, retryRepeatsReason } from "../../state/tasks";
import { BannerSlot } from "../../ui/Banner";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { EmptyState } from "../../ui/EmptyState";
import { BlockedFilesModal } from "../discover/BlockedFilesModal";
import { TASKS_COPY } from "../tasks/copy";
import styles from "./instance.module.css";
import type { InstallStage } from "./model";
import { InstallingBanner, useInstallingBanner } from "./OverviewTab";

export interface InstallStageTabProps {
  tab: InstanceTab;
  instanceId: string;
  stage: Exclude<InstallStage, { kind: "none" }>;
}

export function InstallStageTab({ tab, instanceId, stage }: InstallStageTabProps) {
  if (tab !== "overview") return <StagePanel stage={stage} banner={false} />;
  return <OverviewStage instanceId={instanceId} stage={stage} />;
}

/**
 * 概览在任务排队或在跑时顶上是安装横幅：标题、进度与「查看下载任务」都在横幅里，下面的说明不再重复。
 * 各阶段共用同一副结构（横幅槽 + 说明卡）：任务结束时横幅淡出、说明卡原位换字并滑上去，不整块换掉；
 * 被拦文件的清单里点「重新安装」后任务重新排队，说明卡也不卸载，清单的退场才放得完。
 */
function OverviewStage({ instanceId, stage }: { instanceId: string; stage: InstallStageTabProps["stage"] }) {
  const reflow = useReflow<HTMLDivElement>();
  // 任务刚完成的那一拍页面仍按在跑传进来（见 heldInstallStage），横幅接着画这个已完成的任务、进度推满
  const banner = stage.kind === "queued" || stage.kind === "running";
  const install = useInstallingBanner(instanceId, banner);
  return (
    <div ref={reflow} className={styles.stack}>
      <BannerSlot>{banner && <InstallingBanner key="installing" instanceId={instanceId} held={install.held} />}</BannerSlot>
      <StagePanel stage={stage} banner={banner} />
    </div>
  );
}

/** banner：概览顶上正挂着安装横幅，说明卡只说装好后有什么，不再给「查看下载任务」。 */
function StagePanel({ stage, banner }: { stage: InstallStageTabProps["stage"]; banner: boolean }) {
  const { go } = useNav();
  const actions = useLauncherActions();
  const run = useRunner();
  const online = useOnline();
  // 重试此刻被挡住的原因，与任务行、单条重试同一口径（见 retryBlockedReason）：游戏目录换过之后状态层拒绝重试，
  // 这里先置灰并说明，不让点了再弹错误。失败阶段只带着任务 id，按 id 取任务本身
  const retryBlocked = useLauncherSelector((s) => {
    if (stage.kind !== "failed") return null;
    const task = s.tasks.find((t) => t.id === stage.taskId);
    if (task === undefined) throw new Error(`失败的新建或导入任务 ${stage.taskId} 已不在任务表里`);
    return retryBlockedReason(task, s.settings === null ? null : s.settings.gameDir, movingKeys(s.instances));
  });
  // 清单关掉、重排之后任务就不是失败态了，它得留在这一层才放得完退场动画
  const [blocked, setBlocked] = useState<{ open: boolean; files: readonly BlockedFileDto[]; taskId: string } | null>(null);
  const blockedModal = blocked !== null && (
    <BlockedFilesModal
      open={blocked.open}
      files={blocked.files}
      origin="failed"
      onClose={() => setBlocked({ ...blocked, open: false })}
      onAllFound={() => {
        setBlocked({ ...blocked, open: false });
        // 与下面的「重试」同一口径：断网时重排必然又失败一次，白白多出一次尝试
        if (!online) {
          actions.toast("warning", TASKS_COPY.offline.title, TASKS_COPY.offline.retryReason);
          return;
        }
        void run(() => actions.retryTask(blocked.taskId), ACTION_ERROR.install);
      }}
    />
  );
  const viewTasks = (variant: "secondary" | "ghost") => (
    <Button variant={variant} onClick={() => go({ page: "tasks" })}>
      {INSTALL_STAGE_COPY.viewTasks}
    </Button>
  );

  if (stage.kind === "failed") {
    const taskId = stage.taskId;
    const files = stage.error.blocked_files;
    const reason = taskFailureReason(stage.error);
    const repeats = retryRepeatsReason(stage);
    const body = files !== undefined ? INSTALL_STAGE_COPY.failedBlockedBody(reason) : repeats !== null ? INSTALL_STAGE_COPY.failedRepeatsBody(reason) : INSTALL_STAGE_COPY.failedBody(reason);
    return (
      <>
        <Card padding="lg">
          <EmptyState
            scene="error"
            titleAs="h2"
            title={stage.modpack ? INSTALL_STAGE_COPY.failedTitle.modpack : INSTALL_STAGE_COPY.failedTitle.create}
            body={body}
            action={
              <>
                {files === undefined ? (
                  // 与下载任务页同一个口径：原样重试必然同样失败、游戏目录对不上、断网时重试必然又失败一次，都置灰并说明；
                  // 前两种联网也不会变，先说它们。带清单的入口同样按 retryBlocked 置灰，断网不算：清单里看文件、认领文件
                  // 不用联网，点重新安装时另有断网提示
                  <Button icon="refresh" disabledReason={retryBlocked !== null ? retryBlocked : online ? undefined : TASKS_COPY.offline.retryReason} onClick={() => void run(() => actions.retryTask(taskId), ACTION_ERROR.install)}>
                    {INSTALL_STAGE_COPY.retry}
                  </Button>
                ) : (
                  <Button icon="download" disabledReason={retryBlocked !== null ? retryBlocked : undefined} onClick={() => setBlocked({ open: true, files, taskId })}>
                    {INSTALL_STAGE_COPY.viewBlocked}
                  </Button>
                )}
                {viewTasks("ghost")}
              </>
            }
          />
        </Card>
        {blockedModal}
      </>
    );
  }

  const body = banner
    ? INSTALL_STAGE_COPY.overviewAfter
    : stage.kind === "landing"
      ? INSTALL_STAGE_COPY.landing
      : stage.kind === "queued"
        ? INSTALL_STAGE_COPY.queued
        : INSTALL_STAGE_COPY.running(stage.title);
  return (
    <>
      <Card padding="lg">
        <EmptyState scene="sapling" titleAs="h2" title={INSTALL_STAGE_COPY.title} body={body} action={banner ? undefined : viewTasks("secondary")} />
      </Card>
      {blockedModal}
    </>
  );
}
