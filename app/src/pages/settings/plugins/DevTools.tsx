// 开发者工具（只在开发者模式下出现）：旁加载 .pfplugin 包与未打包的文件夹、查看插件日志、校验界面描述。
// 旁加载与正式安装走同一个预览弹窗；日志与校验各开一个弹窗，同一时刻分区只开一个弹窗，由分区统一调度。

import { useState } from "react";
import { Spinner } from "../../../art/Spinner";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { errorText } from "../../../state/errors";
import { loadLog, validateView, type PluginInstallSource, type PluginSummaryDto, type PluginViewIssueDto } from "../../../state/plugins";
import { ResourceCache, useResource } from "../../../state/resource";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { Field } from "../../../ui/Field";
import { Modal } from "../../../ui/Modal";
import { Select } from "../../../ui/Select";
import { SettingRow } from "../../../ui/SettingRow";
import { Textarea } from "../../../ui/Textarea";
import { usePickFolder } from "../../discover/platform";
import { LOAD_COPY } from "../copy";
import s from "../settings.module.css";
import { DEV_TOOLS_COPY as c } from "./copy";
import styles from "./plugins.module.css";

export interface DevToolsCardProps {
  plugins: readonly PluginSummaryDto[];
  /** 正在读取安装预览的来源（"package"、"folder"）；没有为 null。 */
  previewing: string | null;
  /** 分区任意入口正在读取安装预览：旁加载入口禁用，避免并发触发预览。 */
  previewBusy?: boolean;
  onPreview: (source: PluginInstallSource) => void;
  onOpenLog: (pluginId: string) => void;
  onOpenValidator: () => void;
}

function LogRow({ plugins, onOpenLog }: Pick<DevToolsCardProps, "plugins" | "onOpenLog">) {
  const [picked, setPicked] = useState<string | null>(null);
  // 选过的插件被移除了就回到第一个
  const target = picked !== null && plugins.some((plugin) => plugin.id === picked) ? picked : plugins.length === 0 ? null : plugins[0].id;
  return (
    <SettingRow title={c.log} description={plugins.length === 0 ? c.noPlugins : c.logDesc}>
      <div className={styles.controls}>
        {target !== null && (
          <Select<string>
            className={styles.select}
            size="sm"
            ariaLabel={c.logPlugin}
            value={target}
            onChange={setPicked}
            options={plugins.map((plugin) => ({ value: plugin.id, label: plugin.name }))}
          />
        )}
        <Button size="sm" variant="ghost" icon="terminal" disabledReason={target === null ? c.noPlugins : undefined} onClick={() => target !== null && onOpenLog(target)}>
          {c.view}
        </Button>
      </div>
    </SettingRow>
  );
}

export function DevToolsCard({ plugins, previewing, previewBusy, onPreview, onOpenLog, onOpenValidator }: DevToolsCardProps) {
  const { pickFile } = useShell();
  const pickFolder = usePickFolder();
  const run = useRunner();

  const fromFile = async () => {
    if (previewBusy) return;
    const picked = await run(() => pickFile("plugin"), c.pickFailed);
    if (picked.ok && picked.value !== null) onPreview({ kind: "package", path: picked.value });
  };
  const fromFolder = async () => {
    if (previewBusy) return;
    const picked = await run(() => pickFolder("", c.pickFolderTitle), c.pickFailed);
    if (picked.ok && picked.value !== null) onPreview({ kind: "folder", path: picked.value });
  };

  return (
    <Card>
      <CardHeader title={c.title} subtitle={c.subtitle} icon="wrench" />
      <SettingRow title={c.fromFile} description={c.fromFileDesc}>
        <Button size="sm" variant="ghost" icon="file" loading={previewing === "package"} disabled={Boolean(previewBusy) && previewing !== "package"} onClick={() => void fromFile()}>
          {c.pickFile}
        </Button>
      </SettingRow>
      <SettingRow title={c.loadFolder} description={c.loadFolderDesc}>
        <Button size="sm" variant="ghost" icon="folder-open" loading={previewing === "folder"} disabled={Boolean(previewBusy) && previewing !== "folder"} onClick={() => void fromFolder()}>
          {c.pickFolder}
        </Button>
      </SettingRow>
      <LogRow plugins={plugins} onOpenLog={onOpenLog} />
      <SettingRow title={c.validator} description={c.validatorDesc}>
        <Button size="sm" variant="ghost" icon="check-circle" onClick={onOpenValidator}>
          {c.open}
        </Button>
      </SettingRow>
    </Card>
  );
}

/** 每次打开都重读：缓存只活在这一个弹窗里，「刷新」在原文上重取，取回之前原文照常摆着。 */
export function PluginLogDialog({ plugin, onClose }: { plugin: PluginSummaryDto; onClose: () => void }) {
  const [cache] = useState(() => new ResourceCache());
  const log = useResource(`plugin-log:${plugin.id}`, () => loadLog(plugin.id), cache);

  const body = () => {
    if (log.status === "error") {
      return (
        <Callout
          tone="danger"
          announce
          fullText
          action={
            <Button size="sm" variant="ghost" onClick={() => log.reload()}>
              {LOAD_COPY.retry}
            </Button>
          }
        >
          <span className={styles.calloutTitle}>{c.logFailed}</span>
          <span className={s.errorText}>{errorText(log.error)}</span>
        </Callout>
      );
    }
    if (log.status === "loading") {
      return (
        <div className={styles.loading} role="status">
          <Spinner size={20} />
          <span>{c.logLoading}</span>
        </div>
      );
    }
    return (
      <div className={styles.block}>
        {log.data.truncated && <p className={styles.text}>{c.logTruncated}</p>}
        {log.data.text === "" ? (
          <p className={styles.text}>{c.logEmpty}</p>
        ) : (
          <pre className={styles.mono} role="region" aria-label={c.log} tabIndex={0}>
            {log.data.text}
          </pre>
        )}
      </div>
    );
  };

  return (
    <Modal
      open
      onClose={onClose}
      size="lg"
      icon="terminal"
      title={c.log}
      subtitle={plugin.name}
      footer={
        <Button variant="secondary" icon="refresh" loading={log.refreshing} disabled={log.status === "loading"} onClick={() => log.refresh()}>
          {c.refresh}
        </Button>
      }
    >
      {body()}
    </Modal>
  );
}

/** 校验结果：没有问题时写「界面描述有效」，否则逐条列出节点路径与问题。 */
function ValidationResult({ issues }: { issues: readonly PluginViewIssueDto[] }) {
  if (issues.length === 0) {
    return (
      <Callout tone="ok" announce>
        {c.valid}
      </Callout>
    );
  }
  return (
    <Callout tone="danger" announce fullText>
      <span className={styles.calloutTitle}>{c.issues(issues.length)}</span>
      <ul className={styles.bulletList}>
        {issues.map((issue, i) => (
          <li key={i}>
            <span className={styles.issuePath}>{issue.path}</span> {issue.message}
          </li>
        ))}
      </ul>
    </Callout>
  );
}

export function ViewValidatorDialog({ onClose }: { onClose: () => void }) {
  const run = useRunner();
  const [json, setJson] = useState("");
  const [validating, setValidating] = useState(false);
  // 结果跟着校验时的原文：改了原文，旧结果就不再对应，收起
  const [result, setResult] = useState<{ json: string; issues: PluginViewIssueDto[] } | null>(null);

  const validate = async () => {
    const checked = json;
    setValidating(true);
    const outcome = await run(() => validateView(checked), c.validateFailed);
    setValidating(false);
    if (outcome.ok) setResult({ json: checked, issues: outcome.value });
  };

  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      size="lg"
      icon="check-circle"
      title={c.validator}
      subtitle={c.validatorDesc}
      footer={
        <Button variant="primary" loading={validating} disabled={json.trim() === ""} focusableWhenDisabled onClick={() => void validate()}>
          {c.validate}
        </Button>
      }
    >
      <div className={styles.stack}>
        <Field label={c.validatorInput}>
          <Textarea mono value={json} onChange={setJson} placeholder={c.validatorPlaceholder} rows={10} data-autofocus="" />
        </Field>
        {result !== null && result.json === json && <ValidationResult issues={result.issues} />}
      </div>
    </Modal>
  );
}
