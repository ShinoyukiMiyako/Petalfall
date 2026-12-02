// 设置 → 插件：插件系统与开发者模式的开关，下面列出已安装的插件（名称与版本）。
//
// 不经配置的载入门（SettingsGate 放行这个分区）：插件状态全在插件自己的登记表里，经插件概览读取，与 config.json 无关。
// 系统关着时宿主不读插件文件：列表照常列出，图标一律画通用图标，不去取。

import { useLoadingGate } from "../../../lib/loading-gate";
import { setPluginSystem, type PluginOverviewDto, type PluginSummaryDto } from "../../../state/plugins";
import { usePluginOverview } from "../../../state/queries/plugins";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { EmptyState } from "../../../ui/EmptyState";
import { List, ListRow } from "../../../ui/ListRow";
import { Loadable } from "../../../ui/Loadable";
import { SettingRow } from "../../../ui/SettingRow";
import { Skeleton } from "../../../ui/Skeleton";
import { Toggle } from "../../../ui/Toggle";
import { PluginIcon } from "../../shared/PluginIcon";
import { LOAD_COPY, PLUGINS_COPY as c } from "../copy";
import { useSettingWrite } from "../write";
import s from "../settings.module.css";

/** md 列表行的高度，占位按它画。 */
const ROW_SKELETON = 56;

function SystemCard({ overview }: { overview: PluginOverviewDto }) {
  const enabled = useSettingWrite(overview.system_enabled, c.enable, (next: boolean) => setPluginSystem({ enabled: next }));
  const developer = useSettingWrite(overview.developer_mode, c.developerMode, (next: boolean) => setPluginSystem({ developerMode: next }));
  return (
    <Card>
      <CardHeader title={c.systemTitle} icon="box" />
      <SettingRow title={c.enable} description={c.enableDesc}>
        <Toggle checked={enabled.value} onChange={enabled.set} ariaLabel={c.enable} />
      </SettingRow>
      <SettingRow title={c.developerMode} description={c.developerModeDesc}>
        <Toggle checked={developer.value} onChange={developer.set} ariaLabel={c.developerMode} disabledReason={enabled.value ? undefined : c.developerModeNeedsSystem} />
      </SettingRow>
    </Card>
  );
}

function PluginRow({ plugin, systemEnabled }: { plugin: PluginSummaryDto; systemEnabled: boolean }) {
  return (
    <ListRow
      title={plugin.name}
      meta={c.version(plugin.version)}
      leading={<PluginIcon id={plugin.id} version={plugin.version} hasIcon={plugin.has_icon && systemEnabled} size={24} />}
      inactive={plugin.status !== "ok"}
    />
  );
}

function InstalledCard({ overview }: { overview: PluginOverviewDto }) {
  return (
    <Card>
      <CardHeader title={c.installedTitle} icon="layers" />
      <div className={s.cardBody}>
        {overview.plugins.length === 0 ? (
          <EmptyState compact icon="layers" title={c.emptyTitle} />
        ) : (
          <List aria-label={c.installedTitle}>
            {overview.plugins.map((plugin) => (
              <PluginRow key={plugin.id} plugin={plugin} systemEnabled={overview.system_enabled} />
            ))}
          </List>
        )}
      </div>
    </Card>
  );
}

/** 骨架照真实的两张卡排：开关卡（两行设置）、已安装卡（一行列表）。 */
function PluginsSkeleton() {
  return (
    <div className={s.sectionFlow}>
      <Card>
        <CardHeader icon={<Skeleton shape="square" size={30} />} title={<Skeleton shape="text" width={120} />} />
        <Skeleton shape="block" width="100%" height={ROW_SKELETON * 2} radius="md" />
      </Card>
      <Card>
        <CardHeader icon={<Skeleton shape="square" size={30} />} title={<Skeleton shape="text" width={120} />} />
        <Skeleton shape="block" width="100%" height={ROW_SKELETON} radius="sm" />
      </Card>
    </div>
  );
}

export function PluginsSection() {
  const overview = usePluginOverview(true);
  const gate = useLoadingGate(overview.status === "loading");

  const body = () => {
    if (overview.status === "error") {
      return (
        <Card>
          <Callout
            tone="danger"
            announce
            action={
              <Button size="sm" variant="ghost" onClick={() => overview.reload()}>
                {LOAD_COPY.retry}
              </Button>
            }
          >
            <span className={s.calloutTitle}>{c.readFailed}</span>
            <span className={s.errorText}>{overview.error.message}</span>
          </Callout>
        </Card>
      );
    }
    if (overview.status === "loading") throw new Error("插件概览还在读取，不能画分区");
    return (
      <>
        <SystemCard overview={overview.data} />
        <InstalledCard overview={overview.data} />
      </>
    );
  };

  return (
    <Loadable view={gate.view} skeleton={<PluginsSkeleton />} contentClassName={s.sectionFlow}>
      {body}
    </Loadable>
  );
}
