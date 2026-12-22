// 全局「资源库」主页面：统一浏览全部实例的截图，并管理跨实例硬链接共享的资源包与光影。

import { useId, useState } from "react";
import { useNav } from "../../shell/shell";
import { useKnownGlobalPacks, useKnownGlobalScreenshots } from "../../state/queries/resource-hub";
import { RESOURCE_HUB_TABS, type PageProps, type ResourceHubTab } from "../../state/route";
import { Badge } from "../../ui/Badge";
import { EntranceBlock, NAV_ANCHOR_ATTR, Page } from "../../ui/Page";
import { PageHeader } from "../../ui/PageHeader";
import { TabPanel, Tabs, type TabItem } from "../../ui/Tabs";
import { RESOURCES_PAGE_COPY } from "./copy";
import { PacksTab } from "./PacksTab";
import styles from "./resources.module.css";
import { ScreenshotsTab } from "./ScreenshotsTab";

/** 还没取到数据、或一项都没有时不显示角标。 */
function countBadge(count: number | undefined) {
  return count === undefined || count === 0 ? undefined : <Badge count={count} />;
}

export default function ResourcesPage({ route }: PageProps<"resources">) {
  const { replace } = useNav();
  const tabsId = useId();
  const tab: ResourceHubTab = route.tab ?? "screenshots";

  // 数据由打开的页签自己请求，没打开过的不请求
  const shots = useKnownGlobalScreenshots();
  const resourcePacks = useKnownGlobalPacks("resource_pack");
  const shaderPacks = useKnownGlobalPacks("shader");

  const [shownTab, setShownTab] = useState<ResourceHubTab>(tab);
  const [panelDir, setPanelDir] = useState<1 | -1>(1);
  if (tab !== shownTab) {
    const fromIdx = RESOURCE_HUB_TABS.indexOf(shownTab);
    const toIdx = RESOURCE_HUB_TABS.indexOf(tab);
    setShownTab(tab);
    setPanelDir(toIdx >= fromIdx ? 1 : -1);
  }

  const items: TabItem<ResourceHubTab>[] = [
    {
      value: "screenshots",
      label: RESOURCES_PAGE_COPY.tabs.screenshots,
      icon: "camera",
      badge: countBadge(shots?.items.length),
    },
    {
      value: "resourcepacks",
      label: RESOURCES_PAGE_COPY.tabs.resourcepacks,
      icon: "resource-pack",
      badge: countBadge(resourcePacks?.total_items),
    },
    {
      value: "shaders",
      label: RESOURCES_PAGE_COPY.tabs.shaders,
      icon: "shader",
      badge: countBadge(shaderPacks?.total_items),
    },
  ];

  const onTab = (next: ResourceHubTab) => replace({ page: "resources", tab: next });

  return (
    <Page aria-labelledby="resources-title">
      <PageHeader title={RESOURCES_PAGE_COPY.title} titleId="resources-title" subtitle={RESOURCES_PAGE_COPY.subtitle} />
      <EntranceBlock className={styles.tabBar} {...{ [NAV_ANCHOR_ATTR]: "" }}>
        <Tabs id={tabsId} value={tab} onChange={onTab} items={items} ariaLabel={RESOURCES_PAGE_COPY.tabsLabel} />
      </EntranceBlock>
      <TabPanel tabsId={tabsId} value={tab} from={{ axis: "x", dir: panelDir }} className={styles.panel}>
        {tab === "screenshots" && <ScreenshotsTab />}
        {tab === "resourcepacks" && <PacksTab key="resource_pack" kind="resource_pack" />}
        {tab === "shaders" && <PacksTab key="shader" kind="shader" />}
      </TabPanel>
    </Page>
  );
}
