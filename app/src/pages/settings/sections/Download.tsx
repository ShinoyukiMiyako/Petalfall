// 下载：文件下载源（三张单选卡）、版本列表源、同时下载的文件数、限速与下载队列入口、CurseForge 上作者不允许第三方分发的文件要不要自动下载、
// 手动下载清单打开期间要不要自动识别系统下载文件夹里的清单文件（要读用户的下载文件夹，所以默认关）、启动器自己联网走的代理。

import { useEffect, useState } from "react";
import type { Settings, SettingsPatch } from "../../../domain/adapt";
import { checkProxyServer, parseSpeedLimit, speedLimitField, type ProxyServerCheck } from "../../../domain/rules";
import { cx } from "../../../lib/util";
import { useNav } from "../../../shell/shell";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { activeTasks } from "../../../state/selectors";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { RadioTile } from "../../../ui/RadioTile";
import { Select } from "../../../ui/Select";
import { SettingRow } from "../../../ui/SettingRow";
import { Slider } from "../../../ui/Slider";
import { Tag } from "../../../ui/Tag";
import { TextInput } from "../../../ui/TextInput";
import { Toggle } from "../../../ui/Toggle";
import { NoteSlot } from "../../shared/NoteSlot";
import { CONCURRENCY, DOWNLOAD_COPY, PROXY_COPY, PROXY_HOST_ERROR, PROXY_MODE_OPTIONS, PROXY_PORT_ERROR, SOURCE_OPTIONS } from "../copy";
import { useLoadedSettings } from "../SettingsGate";
import { useSettingWrite } from "../write";
import s from "../settings.module.css";

type SourcePolicy = Settings["downloadSource"];
type ProxyMode = Settings["proxyMode"];
type ManualProxyMode = Extract<ProxyMode, "http" | "socks5">;
/** 一次代理写入：跟随系统、不使用代理只带模式；手动代理三项一起带，后端按补丁应用后的结果查主机与端口。 */
type ProxyWrite = Pick<SettingsPatch, "proxyHost" | "proxyPort"> & { proxyMode: ProxyMode };

const CONCURRENCY_MARKS = CONCURRENCY.marks.map((value) => ({ value, label: String(value) }));

function SourceCard() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const files = useSettingWrite(settings.downloadSource, DOWNLOAD_COPY.fileSource, (downloadSource: SourcePolicy) => actions.updateSettings({ downloadSource }));
  const list = useSettingWrite(settings.versionListSource, DOWNLOAD_COPY.versionListSource, (versionListSource: SourcePolicy) =>
    actions.updateSettings({ versionListSource }),
  );
  return (
    <Card>
      <CardHeader title={DOWNLOAD_COPY.sourceTitle} subtitle={DOWNLOAD_COPY.sourceSubtitle} icon="download" />
      <RadioTile<SourcePolicy>
        ariaLabel={DOWNLOAD_COPY.fileSource}
        columns={3}
        value={files.value}
        onChange={files.set}
        options={SOURCE_OPTIONS.map((o) => ({
          value: o.value,
          icon: o.icon,
          description: o.desc,
          title:
            o.value === "auto" ? (
              <span className={s.titleWithTag}>
                {o.label}
                <Tag size="sm" tone="accent">
                  {DOWNLOAD_COPY.recommended}
                </Tag>
              </span>
            ) : (
              o.label
            ),
        }))}
      />
      <SettingRow title={DOWNLOAD_COPY.versionListSource} description={DOWNLOAD_COPY.versionListDesc}>
        <Select<SourcePolicy>
          className={s.select}
          size="sm"
          ariaLabel={DOWNLOAD_COPY.versionListSource}
          value={list.value}
          onChange={list.set}
          options={SOURCE_OPTIONS.map((o) => ({ value: o.value, label: o.label }))}
        />
      </SettingRow>
    </Card>
  );
}

function ConcurrencyRow() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const write = useSettingWrite(settings.downloadConcurrency, DOWNLOAD_COPY.concurrency, (downloadConcurrency: number) => actions.updateSettings({ downloadConcurrency }));
  // 拖动期间读数实时跟随，松手才写入
  const [dragging, setDragging] = useState<number | null>(null);
  return (
    <SettingRow title={DOWNLOAD_COPY.concurrency} description={DOWNLOAD_COPY.concurrencyDesc} stackOnCompact>
      <Slider
        className={s.slider}
        ariaLabel={DOWNLOAD_COPY.concurrency}
        min={CONCURRENCY.min}
        max={CONCURRENCY.max}
        step={CONCURRENCY.step}
        marks={CONCURRENCY_MARKS}
        format={DOWNLOAD_COPY.concurrencyValue}
        value={dragging === null ? write.value : dragging}
        onChange={setDragging}
        onCommit={(value) => {
          setDragging(null);
          if (value !== write.value) write.set(value);
        }}
      />
    </SettingRow>
  );
}

/**
 * 开关即写；上限按 Enter 或离开输入框时写，填得不对就标红、不写，离开时退回存下的值。两项分开写，后端各改各的。
 * 关着限速时上限那一行收起，存下的值留着，再开时沿用。
 */
function SpeedLimitRows() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const enabled = useSettingWrite(settings.limitDownloadSpeed, DOWNLOAD_COPY.speedLimit, (limitDownloadSpeed: boolean) =>
    actions.updateSettings({ limitDownloadSpeed }),
  );
  const limit = useSettingWrite(settings.downloadSpeedLimit, DOWNLOAD_COPY.speedLimitValue, (downloadSpeedLimit: number) =>
    actions.updateSettings({ downloadSpeedLimit }),
  );
  const [text, setText] = useState(speedLimitField(limit.value));
  // 写入失败退回原值、别处改了配置，输入框都跟着存下的值走
  useEffect(() => setText(speedLimitField(limit.value)), [limit.value]);
  const parsed = parseSpeedLimit(text);
  const problem = parsed === null ? DOWNLOAD_COPY.speedLimitInvalid : null;

  const commit = () => {
    if (parsed === null) {
      setText(speedLimitField(limit.value));
      return;
    }
    if (parsed !== limit.value) limit.set(parsed);
    else setText(speedLimitField(parsed));
  };

  return (
    <>
      <SettingRow title={DOWNLOAD_COPY.speedLimit} description={DOWNLOAD_COPY.speedLimitDesc}>
        <Toggle checked={enabled.value} onChange={enabled.set} ariaLabel={DOWNLOAD_COPY.speedLimit} />
      </SettingRow>
      <Appear itemClassName={s.speedLimitItem}>
        {enabled.value && (
          <SettingRow
            key="limit"
            title={DOWNLOAD_COPY.speedLimitValue}
            description={
              <NoteSlot
                current={problem === null ? DOWNLOAD_COPY.speedLimitHint : problem}
                options={[DOWNLOAD_COPY.speedLimitHint, DOWNLOAD_COPY.speedLimitInvalid]}
                tone={problem === null ? undefined : "danger"}
              />
            }
          >
            {(ids) => (
              <TextInput
                className={s.speedLimitInput}
                size="sm"
                value={text}
                onChange={setText}
                onEnter={commit}
                onBlur={commit}
                invalid={problem !== null}
                inputMode="decimal"
                suffix={DOWNLOAD_COPY.speedLimitUnit}
                aria-label={DOWNLOAD_COPY.speedLimitValue}
                aria-describedby={ids.descriptionId}
                spellCheck={false}
                autoComplete="off"
              />
            )}
          </SettingRow>
        )}
      </Appear>
    </>
  );
}

function TasksRow() {
  const busy = useLauncherSelector((s) => activeTasks(s).length);
  const { go } = useNav();
  return (
    <SettingRow className={s.tasksRow} title={DOWNLOAD_COPY.tasks} description={busy > 0 ? DOWNLOAD_COPY.tasksBusy(busy) : DOWNLOAD_COPY.tasksIdle}>
      <Button size="sm" variant="ghost" iconRight="arrow-right" onClick={() => go({ page: "tasks" })}>
        {DOWNLOAD_COPY.viewTasks}
      </Button>
    </SettingRow>
  );
}

/**
 * 两项都缺省关着，由用户自己决定：自动下载等于绕开作者在 CurseForge 上关掉的第三方分发；自动识别要定期读用户的下载文件夹。
 * 两项相互独立，不做联动禁用：自动下载也下不到的文件，照样可以靠自动识别认领。
 */
function CurseForgeCard() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const write = useSettingWrite(settings.downloadRestrictedCurseforgeFiles, DOWNLOAD_COPY.restricted, (downloadRestrictedCurseforgeFiles: boolean) =>
    actions.updateSettings({ downloadRestrictedCurseforgeFiles }),
  );
  const watch = useSettingWrite(settings.watchDownloadsForCurseforgeFiles, DOWNLOAD_COPY.watchDownloads, (watchDownloadsForCurseforgeFiles: boolean) =>
    actions.updateSettings({ watchDownloadsForCurseforgeFiles }),
  );
  return (
    <Card>
      <CardHeader title={DOWNLOAD_COPY.curseforgeTitle} icon="lock" />
      <SettingRow title={DOWNLOAD_COPY.restricted} description={DOWNLOAD_COPY.restrictedDesc}>
        <Toggle checked={write.value} onChange={write.set} ariaLabel={DOWNLOAD_COPY.restricted} />
      </SettingRow>
      <SettingRow title={DOWNLOAD_COPY.watchDownloads} description={DOWNLOAD_COPY.watchDownloadsDesc}>
        <Toggle checked={watch.value} onChange={watch.set} ariaLabel={DOWNLOAD_COPY.watchDownloads} />
      </SettingRow>
    </Card>
  );
}

const isManualProxy = (mode: ProxyMode): mode is ManualProxyMode => mode === "http" || mode === "socks5";

/** 端口输入框里的字：没设过端口时空着。 */
const portField = (port: number | null): string => (port === null ? "" : String(port));

function proxyModeOption(value: ProxyMode) {
  const option = PROXY_MODE_OPTIONS.find((o) => o.value === value);
  if (option === undefined) throw new Error(`未知的代理方式：${value}`);
  return option;
}

/** 两格都有问题时先说主机的：它在左边，也是更常见的填法错误。 */
function serverProblem(check: ProxyServerCheck): string | null {
  if (check.hostProblem !== null) return PROXY_HOST_ERROR[check.hostProblem];
  if (check.portProblem !== null) return PROXY_PORT_ERROR[check.portProblem];
  return null;
}

/**
 * 跟随系统、不使用代理选了就写；手动代理要等主机与端口填好、校验通过才写，在那之前只在界面上换过去、显示两个输入框。
 * 后端保存时就换用新的网络设置，不用提示重启。
 */
function ProxyCard() {
  const settings = useLoadedSettings();
  const actions = useLauncherActions();
  const write = useSettingWrite<ProxyWrite>({ proxyMode: settings.proxyMode }, PROXY_COPY.title, (patch) => actions.updateSettings(patch));
  const [chosen, setChosen] = useState<ManualProxyMode | null>(null);
  const [host, setHost] = useState(settings.proxyHost);
  const [port, setPort] = useState(portField(settings.proxyPort));
  // 后端存的是规整过的主机（去掉空白与方括号）：写入成功后输入框换成存下的值
  useEffect(() => setHost(settings.proxyHost), [settings.proxyHost]);
  useEffect(() => setPort(portField(settings.proxyPort)), [settings.proxyPort]);

  const mode = chosen !== null ? chosen : write.value.proxyMode;
  const server = checkProxyServer(host, port);
  const problem = serverProblem(server);
  const changed = mode !== settings.proxyMode || server.host !== settings.proxyHost || server.port !== settings.proxyPort;

  /** 主机与端口没填好时不写，返回 false。 */
  const send = (target: ManualProxyMode): boolean => {
    if (server.host === null || server.port === null) return false;
    setChosen(null);
    write.set({ proxyMode: target, proxyHost: server.host, proxyPort: server.port });
    return true;
  };

  const pick = (next: ProxyMode) => {
    if (next === mode) return;
    if (isManualProxy(next)) {
      if (!send(next)) setChosen(next);
      return;
    }
    setChosen(null);
    // 后端只留着存下的主机与端口：没应用的改动随输入框一起收起，下次选手动代理时从存下的值开始
    setHost(settings.proxyHost);
    setPort(portField(settings.proxyPort));
    // 还有一次写入没回来时照样写：它回来会把配置改成上一个选择
    if (next !== settings.proxyMode || write.pending) write.set({ proxyMode: next });
  };

  // 输入框里的 Enter 不受按钮禁用与加载态的约束，写入回来之前、没改动时都要在这里挡住
  const apply = () => {
    if (!isManualProxy(mode) || write.pending || !changed) return;
    send(mode);
  };

  return (
    <Card>
      <CardHeader title={PROXY_COPY.title} subtitle={PROXY_COPY.subtitle} icon="globe" />
      {/* 换方式时说明换行、变高变矮，竖向居中的下拉会从指针下挪开：开让位。下拉定宽，满足让位的前提 */}
      <SettingRow reflow title={PROXY_COPY.mode} description={proxyModeOption(mode).desc}>
        <Select<ProxyMode>
          className={s.select}
          size="sm"
          ariaLabel={PROXY_COPY.mode}
          value={mode}
          onChange={pick}
          options={PROXY_MODE_OPTIONS.map((o) => ({ value: o.value, label: o.label }))}
        />
      </SettingRow>
      <Appear>
        {isManualProxy(mode) && (
          <SettingRow
            key="server"
            stackOnCompact
            title={PROXY_COPY.server}
            description={
              <NoteSlot
                current={problem === null ? PROXY_COPY.serverHint : problem}
                options={problem === null ? [PROXY_COPY.serverHint] : [PROXY_COPY.serverHint, problem]}
                tone={problem === null ? undefined : "danger"}
              />
            }
          >
            {(ids) => (
              <div className={s.proxyServer}>
                <TextInput
                  className={cx(s.monoInput, s.proxyHost)}
                  size="sm"
                  value={host}
                  onChange={setHost}
                  onEnter={apply}
                  invalid={server.hostProblem !== null}
                  aria-label={PROXY_COPY.host}
                  aria-describedby={ids.descriptionId}
                  placeholder={PROXY_COPY.hostPlaceholder}
                  spellCheck={false}
                  autoComplete="off"
                />
                <TextInput
                  className={cx(s.monoInput, s.proxyPort)}
                  size="sm"
                  value={port}
                  onChange={setPort}
                  onEnter={apply}
                  invalid={server.portProblem !== null}
                  inputMode="numeric"
                  aria-label={PROXY_COPY.port}
                  aria-describedby={ids.descriptionId}
                  placeholder={PROXY_COPY.portPlaceholder}
                  spellCheck={false}
                  autoComplete="off"
                />
                {/* 按下以后写入成功就没有改动可应用了：保持可聚焦，焦点不随原生禁用丢回 body */}
                <Button size="sm" disabled={server.host === null || server.port === null || !changed} focusableWhenDisabled loading={write.pending} onClick={apply}>
                  {PROXY_COPY.apply}
                </Button>
              </div>
            )}
          </SettingRow>
        )}
      </Appear>
    </Card>
  );
}

export function DownloadSection() {
  return (
    <>
      <SourceCard />
      <Card>
        <CardHeader title={DOWNLOAD_COPY.speedTitle} icon="activity" />
        <ConcurrencyRow />
        <SpeedLimitRows />
        <TasksRow />
      </Card>
      <CurseForgeCard />
      <ProxyCard />
    </>
  );
}
