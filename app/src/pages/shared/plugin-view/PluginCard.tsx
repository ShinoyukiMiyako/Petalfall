// 插件卡：第三方插件的一个面板。内容永远画在这张带插件图标、插件名与固定「第三方」字样的卡片里，插件画不出卡片以外的东西。
//
// - 首帧按上次记下的形状（没记过按清单的估计值）占位，界面到了再换上。
// - 画不出界面时按原因写：调用失败按失败种类、界面无效、插件已停用；前两种可重试（重新渲染面板，插件按需重新激活）。
// - 按钮的面板事件交给插件：回来新界面就换上，回来 null 保持原样；失败时卡片换成失败说明。面板因 panel_changed 重读之后，
//   之前事件换来的界面作废，以重读的为准。
// - 插件给的链接（按钮的 openUrl、说明块里的链接）先弹确认框显示完整网址，确认后才交给后端；后端再核对 https 与 open_url 授权。

import { useCallback, useState } from "react";
import { PLUGIN_COPY } from "../../../copy/plugins";
import { panelPlaceholderRows } from "../../../domain/plugins";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { openUrl, panelEvent, type PluginJsonValue, type PluginPanelDto, type PluginSummaryDto, type PluginViewDto } from "../../../state/plugins";
import { usePluginPanel } from "../../../state/queries/plugins";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { EmptyState } from "../../../ui/EmptyState";
import { ExternalLinkProvider } from "../../../ui/external-link";
import { Loadable } from "../../../ui/Loadable";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { PluginIcon } from "../PluginIcon";
import { PLUGIN_VIEW_COPY } from "./copy";
import { panelFailureOf } from "./model";
import styles from "./plugin-view.module.css";
import { PluginView } from "./PluginView";

/** 占位每行的高度：md 控件高，插件界面里最常见的一行（按钮、键值、徽标行）就是这么高。 */
const PLACEHOLDER_ROW_PX = 36;
/** 占位至多这么多行：记下的行数与清单的估计值都由插件决定、没有上限，超过时按上限占位，余下的高度差由所在标签的让位接住。 */
const PLACEHOLDER_MAX_ROWS = 12;

const NO_BUSY: ReadonlySet<string> = new Set();

/** 面板事件的结果。base 是发出事件时显示的那份面板数据：面板重读之后它就不是当前的了，结果随之作废。 */
type EventOutcome = { base: PluginViewDto; view: PluginViewDto } | { base: PluginViewDto; error: unknown };

function Placeholder({ rows }: { rows: number }) {
  return (
    <div className={styles.placeholder}>
      {Array.from({ length: Math.min(rows, PLACEHOLDER_MAX_ROWS) }, (_, i) => (
        <Skeleton key={i} shape="block" width="100%" height={PLACEHOLDER_ROW_PX} radius="sm" />
      ))}
    </div>
  );
}

function UrlConfirmBody({ url }: { url: string }) {
  return (
    <div className={styles.urlConfirm}>
      <span>{PLUGIN_COPY.urlConfirmBody}</span>
      <span className={styles.url}>{url}</span>
    </div>
  );
}

function PanelFailureView({ plugin, error, onRetry }: { plugin: PluginSummaryDto; error: unknown; onRetry(): void }) {
  const failure = panelFailureOf(error);
  if (failure.kind === "disabled") {
    const body = failure.reason === null ? undefined : PLUGIN_COPY.disabled[failure.reason](plugin.name);
    return <EmptyState compact icon="layers" title={PLUGIN_VIEW_COPY.disabled} body={body} />;
  }
  const [title, body] =
    failure.kind === "call"
      ? [PLUGIN_VIEW_COPY.failure[failure.failure], failure.failure === "exception" ? PLUGIN_VIEW_COPY.exceptionBody : PLUGIN_VIEW_COPY.callFailedBody(failure.message)]
      : failure.kind === "invalid_view"
        ? [PLUGIN_VIEW_COPY.invalidView, PLUGIN_VIEW_COPY.invalidViewBody(failure.reason)]
        : [PLUGIN_VIEW_COPY.loadFailed, failure.message];
  return (
    <EmptyState
      compact
      scene="error"
      title={title}
      body={body}
      action={
        <Button variant="ghost" size="sm" onClick={onRetry}>
          {PLUGIN_VIEW_COPY.retry}
        </Button>
      }
    />
  );
}

export interface PluginCardProps {
  plugin: PluginSummaryDto;
  panel: PluginPanelDto;
  /** 面板所在的实例；为 null 时不请求（实例尚未装好）。 */
  instanceId: string | null;
}

export function PluginCard({ plugin, panel, instanceId }: PluginCardProps) {
  const rendered = usePluginPanel(plugin.id, panel.id, instanceId);
  const gate = useLoadingGate(rendered.status === "loading");
  const { confirm } = useShell();
  const run = useRunner();
  const [outcome, setOutcome] = useState<EventOutcome | null>(null);
  const [busy, setBusy] = useState(NO_BUSY);

  const base = rendered.status === "ready" ? rendered.data : null;
  const current = outcome !== null && outcome.base === base ? outcome : null;

  const openLink = useCallback(
    (url: string) => {
      void confirm({ title: PLUGIN_COPY.urlConfirmTitle(plugin.name), body: <UrlConfirmBody url={url} />, confirmLabel: PLUGIN_COPY.urlConfirmAction }).then((ok) => {
        if (ok) void run(() => openUrl(plugin.id, url), PLUGIN_VIEW_COPY.openUrlFailed);
      });
    },
    [confirm, run, plugin.id, plugin.name],
  );

  const onAction = (id: string, action: string, payload: PluginJsonValue | null) => {
    // 按钮只画在已到的界面里：没有实例或界面时点到按钮是渲染逻辑错了
    if (instanceId === null || base === null) throw new Error(`插件 ${plugin.id} 的面板 ${panel.id} 还没有界面就收到了 ${action}`);
    setBusy((was) => new Set(was).add(id));
    void panelEvent(plugin.id, panel.id, instanceId, action, payload)
      .then(
        (view) => {
          if (view !== null) setOutcome({ base, view });
        },
        (error: unknown) => {
          // 失败原位画在卡片里（与面板读取失败同一处），不另弹通知；原错误照样留在控制台
          console.error(`[plugin] 插件 ${plugin.id} 的面板 ${panel.id} 处理 ${action} 失败`, error);
          setOutcome({ base, error });
        },
      )
      .finally(() =>
        setBusy((was) => {
          const next = new Set(was);
          next.delete(id);
          return next;
        }),
      );
  };

  const retry = () => {
    setOutcome(null);
    rendered.reload();
  };

  const content = () => {
    const failed = current !== null && "error" in current ? current.error : rendered.status === "error" ? rendered.error : null;
    if (failed !== null) return <PanelFailureView key="failure" plugin={plugin} error={failed} onRetry={retry} />;
    const view = current !== null && "view" in current ? current.view : base;
    if (view === null) throw new Error(`插件 ${plugin.id} 的面板 ${panel.id} 还在读取，不能画内容`);
    return <PluginView key="view" root={view.root} busy={busy} onAction={onAction} />;
  };

  return (
    <Card>
      <CardHeader
        icon={<PluginIcon id={plugin.id} version={plugin.version} hasIcon={plugin.has_icon} size={24} />}
        title={panel.title}
        subtitle={PLUGIN_VIEW_COPY.source(plugin.name)}
        actions={
          <Tag tone="outline" size="sm">
            {PLUGIN_COPY.thirdParty}
          </Tag>
        }
      />
      <ExternalLinkProvider open={openLink}>
        <Loadable view={gate.view} skeleton={<Placeholder rows={panelPlaceholderRows(panel)} />}>
          {() => <Appear>{content()}</Appear>}
        </Loadable>
      </ExternalLinkProvider>
    </Card>
  );
}
