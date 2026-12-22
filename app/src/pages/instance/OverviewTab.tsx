// 概览：状态横幅（至多一条）→ 四格数据 →（整合包实例）整合包卡 → 两列（左：存档、Mod 速览；右：实例信息、资源包光影）→ 截图。
// 每个模块各自加载、各自出错，不互相等待。

import { useEffect } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { repairExit } from "../../domain/rules";
import type { LaunchView } from "../../launch/launchView";
import { useReflow } from "../../lib/reflow";
import { useInstanceContent, useInstanceMods, type CrashReportDto, type ModUpdatesDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import type { InstanceTab } from "../../state/route";
import { BannerSlot } from "../../ui/Banner";
import styles from "./instance.module.css";
import { overviewBanner } from "./model";
import { ModpackSection } from "./modpack/ModpackSection";
import type { InstanceOps } from "./ops";
import { ShotsCard } from "./ShotsCard";
import {
  FailedBanner,
  CrashBanner,
  BrokenBanner,
  ReimportBanner,
  CheckingBanner,
  useInstallingBanner,
  InstallingBanner,
} from "./overview-tab/StatusBanners";
import { StatsCard, InfoCard } from "./overview-tab/InstanceCards";
import { WorldsCard } from "./overview-tab/WorldsCard";
import { ModsPeekCard, PacksCard } from "./overview-tab/ContentCards";

export { InstallingBanner, useInstallingBanner };

export interface OverviewTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  view: LaunchView;
  crash: ResourceResult<CrashReportDto | null>;
  /** 上次崩溃的时刻：实例列表与崩溃报告里较晚的那个，报告没到时取列表里的。 */
  crashAt: number | null;
  crashActive: boolean;
  updates: ResourceResult<ModUpdatesDto>;
  onTab(tab: InstanceTab): void;
  /** 路由要求打开整合包卡的更新记录（整合包更新、回滚完成通知的「查看」）。 */
  openModpackHistory: boolean;
  /** 已接手 openModpackHistory：页面把它从路由里去掉。 */
  onModpackHistoryOpened(): void;
}

export function OverviewTab({ inst, queryId, ops, view, crash, crashAt, crashActive, updates, onTab, openModpackHistory, onModpackHistoryOpened }: OverviewTabProps) {
  const modded = inst.loader !== "vanilla";
  const content = useInstanceContent(queryId);
  const mods = useInstanceMods(modded ? queryId : null);
  const banner = overviewBanner(view.kind, crashActive);
  const outdated = updates.status === "ready" ? updates.data.candidates.length : null;
  // 横幅出现、消失与各模块数据晚到撑高时，下面的卡片从原位置滑过去（标签面板里的栈不在页面一级，要自己挂）
  const stack = useReflow<HTMLDivElement>();
  const left = useReflow<HTMLDivElement>();
  const right = useReflow<HTMLDivElement>();
  // 上次崩溃由列表时刻先判定：报告还在读就先画横幅（正文写正在读取），不等报告到了再插进来把下面整块推下去。
  // 报告读不到或读出来是空的时不画，与读到之前的口径一致
  const crashShown = banner === "crashed" && (crash.status === "loading" || (crash.status === "ready" && crash.data !== null));
  // 横幅画着的任务完成后先把进度推满、停一拍再走，这一拍从完成时刻算起。状态层在这次完成触发的重扫落定之前照旧按安装中派生
  // （见 RawState.landing），重扫比这一拍晚回来时横幅本来就还在；重扫在这一拍里就回来时实例已不按安装中画，横幅撑到这一拍结束。
  // 这时重扫的结论（没有横幅，或补全过仍然损坏）等这一拍走完再出；启动失败与上次崩溃照常优先
  const install = useInstallingBanner(inst.id, banner === "installing" && view.kind === "installing");
  const holdInstall = install.holding && (banner === null || banner === "broken");
  const installing = (banner === "installing" && view.kind === "installing") || holdInstall;
  // 修不好时剩下的出路：整合包没导入完的换一种横幅，其余由损坏横幅按出路给按钮
  const exit = repairExit(inst);
  // 打开更新记录只有可更新的平台整合包卡与签名档整合包卡接得住（见 ModpackSection）；其余实例直接去掉，不留在路由里
  const historyHost = (inst.modpack !== null && inst.modpack.platform !== null) || inst.signedPack === true;
  useEffect(() => {
    if (openModpackHistory && !historyHost) onModpackHistoryOpened();
    // 交回的回调每次渲染都是新的，只在要求出现或实例的整合包来源变了时判一次
  }, [openModpackHistory, historyHost]);

  return (
    <div ref={stack} className={styles.stack}>
      {/* 至多一条横幅：换成另一种时旧的淡出、新的淡入，每种各自一个 key */}
      <BannerSlot>
        {banner === "failed" && <FailedBanner key="failed" inst={inst} />}
        {crashShown && <CrashBanner key="crashed" at={crashAt} report={crash.status === "ready" ? crash.data : null} onTab={onTab} />}
        {banner === "broken" &&
          !holdInstall &&
          view.kind === "broken" &&
          (exit !== null && exit.kind === "reimport" ? (
            <ReimportBanner key="reimport" inst={inst} ops={ops} />
          ) : (
            <BrokenBanner key="broken" inst={inst} reason={view.reason} exit={exit} ops={ops} />
          ))}
        {installing && <InstallingBanner key="installing" instanceId={inst.id} held={install.held} />}
        {banner === "checking" && !holdInstall && <CheckingBanner key="checking" inst={inst} />}
      </BannerSlot>
      <StatsCard inst={inst} content={content} mods={mods} outdated={outdated} />
      {(inst.modpack !== null || inst.signedPack === true) && (
        <ModpackSection inst={inst} queryId={queryId} ops={ops} openHistory={openModpackHistory} onHistoryOpened={onModpackHistoryOpened} />
      )}
      <div className={styles.overviewGrid}>
        <div ref={left} className={styles.overviewColumn}>
          <WorldsCard inst={inst} view={view} content={content} ops={ops} />
          <ModsPeekCard inst={inst} queryId={queryId} mods={mods} updates={updates} ops={ops} onTab={onTab} />
        </div>
        <div ref={right} className={styles.overviewColumn}>
          <InfoCard inst={inst} queryId={queryId} onTab={onTab} />
          <PacksCard inst={inst} content={content} onTab={onTab} />
        </div>
      </div>
      <ShotsCard instanceId={inst.id} queryId={queryId} ops={ops} />
    </div>
  );
}
