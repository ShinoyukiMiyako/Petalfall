// 设置 → 插件：插件系统与开发者模式的开关、插件索引、已安装的插件（点开看详情），开发者模式下另有开发者工具。
//
// 不经配置的载入门（SettingsGate 放行这个分区）：插件状态全在插件自己的登记表里，经插件概览读取，与 config.json 无关。
// 系统关着或被远程停用时宿主不读插件文件、不为插件联网：列表照常列出（图标一律画通用图标，不去取），索引、详情与开发者工具都不出现，
// 后端此时也会拒绝它们的命令。
// 详情、安装预览、日志与界面校验都是弹窗，同一时刻只开一个：从详情点「更新」时，预览读到后原地换成预览弹窗。

import { AnimatePresence } from "framer-motion";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { PLUGIN_COPY } from "../../../copy/plugins";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useRunner } from "../../../shell/useRunner";
import { errorText } from "../../../state/errors";
import { previewInstall, setPluginSystem, type PluginInstallPreviewDto, type PluginInstallSource, type PluginOverviewDto, type PluginSummaryDto } from "../../../state/plugins";
import { usePluginOverview } from "../../../state/queries/plugins";
import { Banner } from "../../../ui/Banner";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { EmptyState } from "../../../ui/EmptyState";
import { List, ListRow } from "../../../ui/ListRow";
import { Loadable } from "../../../ui/Loadable";
import { SettingRow } from "../../../ui/SettingRow";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { Toggle } from "../../../ui/Toggle";
import { PluginIcon } from "../../shared/PluginIcon";
import { LOAD_COPY, PLUGINS_COPY as c } from "../copy";
import { PLUGIN_DETAIL_COPY, PLUGIN_LIST_COPY, PLUGIN_SECTION_COPY, SOURCE_LABEL } from "../plugins/copy";
import { DevToolsCard, PluginLogDialog, ViewValidatorDialog } from "../plugins/DevTools";
import { IndexCard } from "../plugins/IndexCard";
import { InstallPreviewDialog } from "../plugins/InstallPreviewDialog";
import { pluginSystemRunning, statusTag } from "../plugins/model";
import { PluginDetailDialog } from "../plugins/PluginDetailDialog";
import { useSettingWrite } from "../write";
import s from "../settings.module.css";

/** md 列表行的高度，占位按它画。 */
const ROW_SKELETON = 56;

/** 分区上同一时刻至多开着的一个弹窗。 */
type PluginDialog = { kind: "detail"; id: string } | { kind: "preview"; preview: PluginInstallPreviewDto } | { kind: "log"; id: string } | { kind: "validator" };

function SystemCard({ overview }: { overview: PluginOverviewDto }) {
  const enabled = useSettingWrite(overview.system_enabled, c.enable, (next: boolean) => setPluginSystem({ enabled: next }));
  const developer = useSettingWrite(overview.developer_mode, c.developerMode, (next: boolean) => setPluginSystem({ developerMode: next }));
  return (
    <Card>
      <CardHeader title={c.systemTitle} subtitle={PLUGIN_SECTION_COPY.availability} icon="box" />
      <SettingRow title={c.enable} description={c.enableDesc}>
        <Toggle checked={enabled.value} onChange={enabled.set} ariaLabel={c.enable} />
      </SettingRow>
      <SettingRow title={c.developerMode} description={c.developerModeDesc}>
        <Toggle checked={developer.value} onChange={developer.set} ariaLabel={c.developerMode} disabledReason={enabled.value ? undefined : c.developerModeNeedsSystem} />
      </SettingRow>
    </Card>
  );
}

/** 列表行的元信息：版本、来源、发布者指纹（文件夹与未签名包写「未签名」）。 */
function rowMeta(plugin: PluginSummaryDto): string {
  const publisher = plugin.publisher_fingerprint === null ? PLUGIN_LIST_COPY.unsigned : PLUGIN_LIST_COPY.publisher(plugin.publisher_fingerprint);
  return [c.version(plugin.version), SOURCE_LABEL[plugin.source], publisher].join(" · ");
}

/** 行尾的状态、待确认更新与新版本标签；都没有时为 undefined（行尾不占位）。 */
function rowTags(plugin: PluginSummaryDto): ReactNode {
  const status = statusTag(plugin.status);
  const malicious = plugin.status === "revoked_malicious";
  const pending = malicious ? null : plugin.pending_update;
  const update = malicious || pending !== null ? null : plugin.update_available;
  if (status === null && update === null && pending === null) return undefined;
  return (
    <span className={s.titleWithTag}>
      {status !== null && (
        <Tag size="sm" tone={status.tone}>
          {status.label}
        </Tag>
      )}
      {pending !== null && (
        <Tag size="sm" tone="info">
          {PLUGIN_LIST_COPY.pendingTag}
        </Tag>
      )}
      {update !== null && (
        <Tag size="sm" tone="accent">
          {PLUGIN_LIST_COPY.updateTag(update)}
        </Tag>
      )}
    </span>
  );
}

function PluginRow({ plugin, running, onOpen }: { plugin: PluginSummaryDto; running: boolean; onOpen: (id: string) => void }) {
  return (
    <ListRow
      title={plugin.name}
      meta={rowMeta(plugin)}
      leading={<PluginIcon id={plugin.id} version={plugin.version} hasIcon={plugin.has_icon && running} size={24} />}
      trailing={rowTags(plugin)}
      inactive={plugin.status !== "ok"}
      onClick={running ? () => onOpen(plugin.id) : undefined}
      ariaLabel={running ? PLUGIN_LIST_COPY.openDetail(plugin.name) : undefined}
    />
  );
}

function InstalledCard({ overview, onOpen }: { overview: PluginOverviewDto; onOpen: (id: string) => void }) {
  const running = pluginSystemRunning(overview);
  return (
    <Card>
      <CardHeader title={c.installedTitle} subtitle={overview.system_enabled ? undefined : PLUGIN_SECTION_COPY.systemOff} icon="layers" />
      <div className={s.cardBody}>
        {overview.registry_recovered && (
          <Callout tone="warn" fullText>
            <span className={s.calloutTitle}>{PLUGIN_SECTION_COPY.recoveredTitle}</span>
            <span>{PLUGIN_SECTION_COPY.recoveredBody}</span>
          </Callout>
        )}
        {overview.plugins.length === 0 ? (
          <EmptyState compact icon="layers" title={c.emptyTitle} />
        ) : (
          <List aria-label={c.installedTitle}>
            {overview.plugins.map((plugin) => (
              <PluginRow key={plugin.id} plugin={plugin} running={running} onOpen={onOpen} />
            ))}
          </List>
        )}
      </div>
    </Card>
  );
}

/** 已装、开着的弹窗与正在读的安装预览都挂在这一层：同一时刻只开一个弹窗。 */
function PluginsBody({ overview }: { overview: PluginOverviewDto }) {
  const run = useRunner();
  const [dialog, setDialog] = useState<PluginDialog | null>(null);
  const [previewing, setPreviewing] = useState<PluginInstallSource | null>(null);
  const running = pluginSystemRunning(overview);
  const runningRef = useRef(running);
  runningRef.current = running;
  const dialogRef = useRef(dialog);
  dialogRef.current = dialog;
  const previewInFlight = useRef(false);
  const previewSeq = useRef(0);
  const close = () => setDialog(null);

  // 插件系统关闭或被远程停用时立即清空弹窗与在途预览，避免重新开启后复活旧弹窗或晚到结果顶开预览
  useEffect(() => {
    if (!running) {
      previewSeq.current += 1;
      previewInFlight.current = false;
      setPreviewing(null);
      setDialog(null);
    }
  }, [running]);

  const isPreviewOpen = () => dialogRef.current?.kind === "preview";

  const preview = async (source: PluginInstallSource) => {
    if (!runningRef.current || previewInFlight.current || isPreviewOpen()) return;
    previewInFlight.current = true;
    const seq = ++previewSeq.current;
    setPreviewing(source);
    const outcome = await run(() => previewInstall(source), PLUGIN_DETAIL_COPY.previewFailed);
    if (previewSeq.current !== seq) return;
    previewInFlight.current = false;
    setPreviewing(null);
    if (outcome.ok && runningRef.current && !isPreviewOpen()) {
      setDialog({ kind: "preview", preview: outcome.value });
    }
  };

  const find = (id: string) => overview.plugins.find((plugin) => plugin.id === id);
  // 插件在弹窗开着时被移除（或系统被关掉），弹窗随之退场
  const detail = running && dialog !== null && dialog.kind === "detail" ? find(dialog.id) : undefined;
  const logged = running && dialog !== null && dialog.kind === "log" ? find(dialog.id) : undefined;
  const indexPreviewing = previewing !== null && previewing.kind === "index" ? previewing.id : null;
  const previewBusy = previewing !== null;

  return (
    <>
      {overview.runtime_off && (
        <Banner tone="warn" title={PLUGIN_COPY.disabled.runtime_off()}>
          {PLUGIN_SECTION_COPY.runtimeOffBody}
        </Banner>
      )}
      <SystemCard overview={overview} />
      <InstalledCard overview={overview} onOpen={(id) => setDialog({ kind: "detail", id })} />
      {running && <IndexCard installed={overview.plugins} previewing={indexPreviewing} previewBusy={previewBusy} onInstall={(entry, version) => void preview({ kind: "index", id: entry.id, version })} />}
      {running && overview.developer_mode && (
        <DevToolsCard
          plugins={overview.plugins}
          previewing={previewing === null || previewing.kind === "index" ? null : previewing.kind}
          previewBusy={previewBusy}
          onPreview={(source) => void preview(source)}
          onOpenLog={(id) => setDialog({ kind: "log", id })}
          onOpenValidator={() => setDialog({ kind: "validator" })}
        />
      )}
      <AnimatePresence>
        {detail !== undefined && (
          <PluginDetailDialog
            key={`detail:${detail.id}`}
            plugin={detail}
            overview={overview}
            previewing={indexPreviewing === detail.id}
            onUpdate={(version) => void preview({ kind: "index", id: detail.id, version })}
            onRemoved={close}
            onClose={close}
          />
        )}
        {running && dialog !== null && dialog.kind === "preview" && <InstallPreviewDialog key={`preview:${dialog.preview.token}`} preview={dialog.preview} onClose={close} />}
        {logged !== undefined && <PluginLogDialog key={`log:${logged.id}`} plugin={logged} onClose={close} />}
        {running && overview.developer_mode && dialog !== null && dialog.kind === "validator" && <ViewValidatorDialog key="validator" onClose={close} />}
      </AnimatePresence>
    </>
  );
}

/** 此构建的后端不含插件系统（前端判定与后端不一致时才会走到）：照实写明，不给任何开关。 */
function UnavailableCard() {
  return (
    <Card>
      <CardHeader title={c.systemTitle} icon="box" />
      <Callout tone="info" fullText>
        <span className={s.calloutTitle}>{PLUGIN_SECTION_COPY.unavailable}</span>
        <span>{PLUGIN_SECTION_COPY.unavailableBody}</span>
      </Callout>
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
            <span className={s.errorText}>{errorText(overview.error)}</span>
          </Callout>
        </Card>
      );
    }
    if (overview.status === "loading") throw new Error("插件概览还在读取，不能画分区");
    if (!overview.data.available) return <UnavailableCard />;
    return <PluginsBody overview={overview.data} />;
  };

  return (
    <Loadable view={gate.view} skeleton={<PluginsSkeleton />} contentClassName={s.sectionFlow}>
      {body}
    </Loadable>
  );
}
