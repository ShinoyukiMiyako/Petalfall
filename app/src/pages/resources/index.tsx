// 全局「资源库」主页面：统一浏览全部实例的截图，并管理跨实例硬链接共享的资源包与光影。

import { useId, useState } from "react";
import { useNav } from "../../shell/shell";
import { useGlobalPacks, useGlobalScreenshots } from "../../state/queries/resource-hub";
import { RESOURCE_HUB_TABS, type PageProps, type ResourceHubTab } from "../../state/route";
import { Badge } from "../../ui/Badge";
import { EntranceBlock, NAV_ANCHOR_ATTR, Page } from "../../ui/Page";
import { PageHeader } from "../../ui/PageHeader";
import { TabPanel, Tabs, type TabItem } from "../../ui/Tabs";
import { RESOURCES_PAGE_COPY } from "./copy";
import { PacksTab } from "./PacksTab";
import styles from "./resources.module.css";
import { ScreenshotsTab } from "./ScreenshotsTab";

export default function ResourcesPage({ route }: PageProps<"resources">) {
  const { replace } = useNav();
  const tabsId = useId();
  const tab: ResourceHubTab = route.tab ?? "screenshots";

  const shots = useGlobalScreenshots();
  const resourcePacks = useGlobalPacks("resource_pack");
  const shaderPacks = useGlobalPacks("shader");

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
      badge: shots.status === "ready" && shots.data.items.length > 0 ? <Badge count={shots.data.items.length} /> : undefined,
    },
    {
      value: "resourcepacks",
      label: RESOURCES_PAGE_COPY.tabs.resourcepacks,
      icon: "resource-pack",
      badge:
        resourcePacks.status === "ready" && resourcePacks.data.total_items > 0 ? (
          <Badge count={resourcePacks.data.total_items} />
        ) : undefined,
    },
    {
      value: "shaders",
      label: RESOURCES_PAGE_COPY.tabs.shaders,
      icon: "shader",
      badge:
        shaderPacks.status === "ready" && shaderPacks.data.total_items > 0 ? (
          <Badge count={shaderPacks.data.total_items} />
        ) : undefined,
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
