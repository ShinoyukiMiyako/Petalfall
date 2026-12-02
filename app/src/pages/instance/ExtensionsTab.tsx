// 实例详情的「扩展」标签：每个可运行插件的每个面板一张插件卡。
// 标签只在插件系统开着、且至少一个状态正常的已启用插件声明了面板时出现（预览版与本机构建才有插件系统）；
// 不出现时路由指到它的，由实例页换成概览。

import { extensionsTabVisible, pluginsAvailable, runnablePlugins } from "../../domain/plugins";
import { buildInfo } from "../../lib/app-info";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import type { PluginOverviewDto } from "../../state/plugins";
import { usePluginOverview } from "../../state/queries/plugins";
import { Appear } from "../../ui/Appear";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { Loadable } from "../../ui/Loadable";
import { Skeleton } from "../../ui/Skeleton";
import { PluginCard } from "../shared/plugin-view/PluginCard";
import styles from "../shared/plugin-view/plugin-view.module.css";

export interface ExtensionsTabState {
  /** 标签条上有没有「扩展」。 */
  shown: boolean;
  /** 插件概览；还在读、读不到或本构建没有插件系统时为 null。 */
  overview: PluginOverviewDto | null;
}

/**
 * 实例页的「扩展」标签显不显示。概览还在读时不知道有没有面板：路由正指着扩展标签（从历史前进后退回来）就先留着它、
 * 画加载态，读到之后再定；没指着就先不显示，读到有面板时再接到标签条末尾。
 */
export function useExtensionsTab(requested: boolean): ExtensionsTabState {
  const available = pluginsAvailable(buildInfo());
  const result = usePluginOverview(available);
  if (!available) return { shown: false, overview: null };
  if (result.status === "loading") return { shown: requested, overview: null };
  // 重读失败时仍按上一次读到的概览判定，标签不因一次失败消失
  const overview = result.data === undefined ? null : result.data;
  return { shown: extensionsTabVisible(overview), overview };
}

/** 骨架：一张插件卡（卡头加三行）。 */
function ExtensionsSkeleton() {
  return (
    <Card>
      <CardHeader icon={<Skeleton shape="square" size={30} />} title={<Skeleton shape="text" width={120} />} />
      <Skeleton shape="text" lines={3} />
    </Card>
  );
}

export interface ExtensionsTabProps {
  /** null 时插件概览还在读。 */
  overview: PluginOverviewDto | null;
  instanceId: string | null;
}

export function ExtensionsTab({ overview, instanceId }: ExtensionsTabProps) {
  const gate = useLoadingGate(overview === null);
  const reflow = useReflow<HTMLDivElement>();
  return (
    <Loadable view={gate.view} skeleton={<ExtensionsSkeleton />}>
      {() => (
        // 插件停用、卸载时它的卡片淡出，下面的卡片滑上来
        <div ref={reflow} className={styles.cards}>
          <Appear>
            {runnablePlugins(overview).flatMap((plugin) =>
              plugin.panels.map((panel) => <PluginCard key={`${plugin.id}/${panel.id}`} plugin={plugin} panel={panel} instanceId={instanceId} />),
            )}
          </Appear>
        </div>
      )}
    </Loadable>
  );
}
