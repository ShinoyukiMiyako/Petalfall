// 插件界面的代绘：把宿主校验过的界面描述逐个节点映射到落樱现有的组件。插件只给语义，颜色、尺寸与动效全由这里决定。
//
// - 容器（column、row）的子节点由 Appear 接住增删，容器自己挂让位：插件换一份界面时，新出现的节点淡入、撤掉的淡出，
//   被挤开的兄弟滑过去。子节点按 key（没给 key 时按位置与类型）认身份。
// - 按钮与徽标的文案换过之后由 LabelSlot 按换过的几条里最宽的一条占位，来回切换时不变宽变窄。
// - 文字过滤：device_code 的节点文字已被宿主清空，整个节点换成警告；run_command 的原文照常显示，后面跟一条警告。
// - 链接：按钮的 openUrl 与说明块里的链接都交给所在卡片注入的打开方式（ExternalLinkProvider），由卡片先弹确认框。
// - 说明块里的图片换成替代文字，插件内容不触发远程取图。

import { useId, useMemo, useState } from "react";
import { PLUGIN_COPY } from "../../../copy/plugins";
import { useReflow } from "../../../lib/reflow";
import type { PluginJsonValue, PluginScreen, PluginViewBadge, PluginViewButton, PluginViewNode } from "../../../state/plugins";
import { Appear } from "../../../ui/Appear";
import { Button, type ControlSize } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Divider } from "../../../ui/Divider";
import { EmptyState } from "../../../ui/EmptyState";
import { useExternalLinkOpener } from "../../../ui/external-link";
import { KV } from "../../../ui/KV";
import { LabelSlot } from "../../../ui/LabelSlot";
import { List, ListRow } from "../../../ui/ListRow";
import { ProgressBar } from "../../../ui/ProgressBar";
import { RichText } from "../../../ui/RichText";
import { Tag, type TagSize } from "../../../ui/Tag";
import { WarnNote } from "../../../ui/WarnNote";
import { PLUGIN_VIEW_COPY } from "./copy";
import { BUTTON_VARIANT, childKey, FEEDBACK_TONE, noteBlocks, PROGRESS_TONE, rememberLabel, screenOf, TAG_TONE } from "./model";
import styles from "./plugin-view.module.css";

/** 按钮回传面板事件的入口。id 是按钮在这份界面里的位置，进行中的按钮按它画加载态。 */
export type PluginActionHandler = (id: string, action: string, payload: PluginJsonValue | null) => void;

interface ViewContext {
  /** 面板事件还在进行中的按钮。 */
  busy: ReadonlySet<string>;
  onAction: PluginActionHandler;
}

export interface PluginViewProps {
  root: PluginViewNode;
  busy: ReadonlySet<string>;
  onAction: PluginActionHandler;
}

export function PluginView({ root, busy, onAction }: PluginViewProps) {
  return <ViewNode node={root} id="root" ctx={{ busy, onAction }} />;
}

interface NodeProps<N extends PluginViewNode = PluginViewNode> {
  node: N;
  /** 节点在这份界面里的位置，由各级 childKey 连成；同一按钮在前后两份界面里位置不变就是同一个。 */
  id: string;
  ctx: ViewContext;
}

function ScreenNote({ screen }: { screen: PluginScreen }) {
  return <WarnNote>{screen === "device_code" ? PLUGIN_COPY.screenedDeviceCode : PLUGIN_COPY.screenedRunCommand}</WarnNote>;
}

function ViewNode({ node, id, ctx }: NodeProps) {
  const screen = screenOf(node);
  if (screen === "device_code") return <ScreenNote screen={screen} />;
  const body = <NodeBody node={node} id={id} ctx={ctx} />;
  if (screen === undefined) return body;
  return (
    <div className={styles.screened}>
      {body}
      <ScreenNote screen={screen} />
    </div>
  );
}

function NodeBody({ node, id, ctx }: NodeProps) {
  switch (node.type) {
    case "column":
    case "row":
      return <Container node={node} id={id} ctx={ctx} />;
    case "text": {
      const Text = node.role === "heading" ? "h4" : "p";
      return (
        <Text className={styles.text} data-role={node.role} data-tone={node.tone} data-emphasis={node.emphasis || undefined}>
          {node.text}
        </Text>
      );
    }
    case "kv":
      return <KV rows={node.items.map((item) => ({ label: item.label, value: item.value }))} />;
    case "button":
      return <ButtonNode node={node} id={id} ctx={ctx} size="md" />;
    case "badge":
      return <BadgeNode node={node} size="md" />;
    case "banner":
      return (
        <Callout tone={FEEDBACK_TONE[node.tone]} fullText>
          <span className={styles.calloutTitle}>{node.title}</span>
          {node.text !== undefined && <span className={styles.calloutText}>{node.text}</span>}
        </Callout>
      );
    case "progress":
      return <ProgressNode node={node} />;
    case "list":
      return <ListNode node={node} id={id} ctx={ctx} />;
    case "empty":
      return <EmptyState compact icon="layers" title={node.title} body={node.text} />;
    case "divider":
      return <Divider />;
    case "note":
      return <NoteNode markdown={node.markdown} />;
  }
}

function Container({ node, id, ctx }: NodeProps<Extract<PluginViewNode, { type: "column" | "row" }>>) {
  const reflow = useReflow<HTMLDivElement>();
  const row = node.type === "row" ? node : null;
  return (
    <div
      ref={reflow}
      className={styles.stack}
      data-direction={node.type}
      data-gap={node.gap}
      data-align={row === null ? undefined : row.align}
      data-wrap={row !== null && row.wrap ? "" : undefined}
    >
      <Appear itemClassName={styles.item}>
        {node.children.map((child, index) => {
          const key = childKey(child, index);
          return <ViewNode key={key} node={child} id={`${id}/${key}`} ctx={ctx} />;
        })}
      </Appear>
    </div>
  );
}

/** 这个部件先后显示过的文案（至多 LABEL_MEMORY 条），交给 LabelSlot 占位。 */
function useLabelOptions(current: string): readonly string[] {
  const [seen, setSeen] = useState<readonly string[]>(() => [current]);
  const next = rememberLabel(seen, current);
  if (next !== seen) setSeen(next);
  return next;
}

function ButtonNode({ node, id, ctx, size }: NodeProps<PluginViewButton> & { size: ControlSize }) {
  const open = useExternalLinkOpener();
  const options = useLabelOptions(node.label);
  const { action, openUrl } = node;
  if ((action === undefined) === (openUrl === undefined)) throw new Error(`插件按钮 ${id} 必须恰好有 action 与 openUrl 之一`);
  const onClick = () => {
    if (openUrl !== undefined) open(openUrl);
    else if (action !== undefined) ctx.onAction(id, action, node.payload === undefined ? null : node.payload);
  };
  return (
    <Button
      variant={BUTTON_VARIANT[node.variant]}
      size={size}
      iconRight={openUrl === undefined ? undefined : "external"}
      disabled={node.disabled}
      loading={ctx.busy.has(id)}
      onClick={onClick}
    >
      <LabelSlot current={node.label} options={options} />
    </Button>
  );
}

function BadgeNode({ node, size }: { node: PluginViewBadge; size: TagSize }) {
  const options = useLabelOptions(node.text);
  return (
    <Tag tone={TAG_TONE[node.tone]} size={size}>
      <LabelSlot current={node.text} options={options} align="start" />
    </Tag>
  );
}

function ProgressNode({ node }: { node: Extract<PluginViewNode, { type: "progress" }> }) {
  const labelId = useId();
  if (node.label === undefined) return <ProgressBar value={node.value} tone={PROGRESS_TONE[node.tone]} label={PLUGIN_VIEW_COPY.progressLabel} />;
  return (
    <div className={styles.progress}>
      <span id={labelId} className={styles.progressLabel}>
        {node.label}
      </span>
      <ProgressBar value={node.value} tone={PROGRESS_TONE[node.tone]} labelledBy={labelId} />
    </div>
  );
}

function ListNode({ node, id, ctx }: NodeProps<Extract<PluginViewNode, { type: "list" }>>) {
  // 列表项的文字由列表一级的标记管；尾部的按钮与徽标各自带标记，警告统一排在列表下面
  const screens = new Set<PluginScreen>();
  for (const item of node.items) {
    const screen = item.trailing === undefined ? undefined : item.trailing.screened;
    if (screen !== undefined) screens.add(screen);
  }
  return (
    <div className={styles.listBlock}>
      <List>
        {node.items.map((item) => {
          const { trailing } = item;
          const itemId = `${id}/item:${item.key}`;
          const shown = trailing === undefined || trailing.screened === "device_code" ? undefined : trailing;
          return (
            <ListRow
              key={item.key}
              title={item.title}
              meta={item.subtitle}
              trailing={shown === undefined ? undefined : shown.type === "button" ? <ButtonNode node={shown} id={`${itemId}/trailing`} ctx={ctx} size="sm" /> : <BadgeNode node={shown} size="sm" />}
            />
          );
        })}
      </List>
      {[...screens].map((screen) => (
        <ScreenNote key={screen} screen={screen} />
      ))}
    </div>
  );
}

function NoteNode({ markdown }: { markdown: string }) {
  const blocks = useMemo(() => noteBlocks(markdown), [markdown]);
  return <RichText blocks={blocks} />;
}
