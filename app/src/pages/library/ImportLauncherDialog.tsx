// 从其他启动器导入实例：选实例 -> 确认两步。
// 选实例：列出默认位置扫到的各家实例，按来源分组，读不出的单列原因；也可以选一个文件夹现读，读到的来源排在最上面
// （与默认位置的某个来源是同一个文件夹时只列在最上面这一处）。点一个实例进入确认。
// 确认：后端按来源重读一遍，给出要复制的量、不复制的链接、迁移与不迁移的设置和组件；名称可改，提交后入队导入任务、
// 通知已开始并关闭。离线时与导入整合包一样在提交时拦下：导入要下载游戏本体与加载器。
// 读取数据的订阅都放在这一层：数据到了 Modal 跟着重渲染、按 layoutKey 量布局，弹窗随内容变高变矮时才接得住形变。

import { motion } from "framer-motion";
import { useEffect, useState, type ReactNode } from "react";
import { Icon } from "../../art/Icon";
import { defaultModpackCover, type InstanceCover } from "../../art/iso/covers";
import { InstanceAvatarBase } from "../../art/iso/InstanceAvatarBase";
import { Spinner } from "../../art/Spinner";
import { FOREIGN_ACTION_ERROR, FOREIGN_LAUNCHER_LABEL, FOREIGN_SETTING_FIELD_LABEL, LOADER_NAME } from "../../copy/flows";
import { instanceNameError } from "../../domain/rules";
import type { LoaderKind } from "../../domain/types";
import { useLoadingGate, type LoadingView } from "../../lib/loading-gate";
import { tabPanel } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useMounted } from "../../lib/useMounted";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useOnline } from "../../state/online";
import {
  foreignPreviewKey,
  useForeignFolder,
  useForeignPreview,
  useForeignScan,
  type ForeignImportPreviewDto,
  type ForeignInstanceDto,
  type ForeignInstanceRef,
  type ForeignLauncher,
  type ForeignSourceDto,
  type MappedSettingsDto,
} from "../../state/queries/foreign";
import { invalidate } from "../../state/resource";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { EmptyState } from "../../ui/EmptyState";
import { Field } from "../../ui/Field";
import { LabelSlot } from "../../ui/LabelSlot";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { LoaderTag } from "../../ui/LoaderTag";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { SectionTitle } from "../../ui/SectionTitle";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { TextInput } from "../../ui/TextInput";
import { uniqueName } from "../discover/names";
import { IMPORT_LAUNCHER_COPY as COPY } from "./import-launcher-copy";
import styles from "./import-launcher.module.css";

/** 扫描骨架的列表行数：按常见的一个来源、几个实例给。 */
const SKELETON_ROWS = 3;

function launcherOf(source: ForeignInstanceRef): ForeignLauncher {
  return source.kind === "folder" ? source.launcher : "modrinth_app";
}

function loaderKindOf(instance: ForeignInstanceDto): LoaderKind {
  return instance.loader === null ? "vanilla" : instance.loader.kind;
}

/** 来源里指认一个实例的那一项拼成的串：列表行的键，也是封面方块的种子。 */
function sourceKey(source: ForeignInstanceRef): string {
  return source.kind === "folder" ? `${source.launcher}:${source.dir}` : `modrinth_app:${source.data_dir}:${source.profile}`;
}

/** Windows 路径不分大小写，末尾的分隔符可有可无。 */
function sameDir(a: string, b: string): boolean {
  const normalize = (path: string) => path.replace(/[\\/]+$/, "").toLowerCase();
  return normalize(a) === normalize(b);
}

function folderName(dir: string): string {
  const last = dir
    .split(/[\\/]/)
    .filter((part) => part !== "")
    .pop();
  if (last === undefined) throw new Error(`路径 ${dir} 里没有文件夹名`);
  return last;
}

function hasRows(source: ForeignSourceDto): boolean {
  return source.instances.length > 0 || source.broken.length > 0;
}

/** 将写进新实例的设置，按设置页的顺序。版本隔离不列：导入的实例一律隔离。 */
function migratedSettings(mapped: MappedSettingsDto): { label: string; value: string }[] {
  const rows: { label: string; value: string }[] = [];
  const label = FOREIGN_SETTING_FIELD_LABEL;
  if (mapped.memory_mb !== null) rows.push({ label: label.memory_mb, value: COPY.memory(mapped.memory_mb) });
  if (mapped.java !== null) rows.push({ label: label.java, value: mapped.java });
  if (mapped.jvm_args !== null) rows.push({ label: label.jvm_args, value: mapped.jvm_args });
  if (mapped.resolution !== null) rows.push({ label: label.resolution, value: COPY.resolution(mapped.resolution.width, mapped.resolution.height) });
  if (mapped.fullscreen !== null) rows.push({ label: label.fullscreen, value: COPY.fullscreen(mapped.fullscreen) });
  if (mapped.description !== null) rows.push({ label: label.description, value: mapped.description });
  return rows;
}

/** 用户选的文件夹此刻的样子：读了一阵还没完、读不出、读到了；没选，或读得快还在等待期时为 null。 */
type FolderFace = { kind: "reading"; path: string } | { kind: "error"; path: string; error: Error } | { kind: "ready"; source: ForeignSourceDto };

export interface ImportLauncherDialogProps {
  open: boolean;
  onClose: () => void;
}

export function ImportLauncherDialog({ open, onClose }: ImportLauncherDialogProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const online = useOnline();
  const { pickFolder } = useShell();
  const instances = useLauncherSelector((s) => s.instances);
  // 只留最近选的一个文件夹：再选一个即换掉
  const [folder, setFolder] = useState<string | null>(null);
  const [chosen, setChosen] = useState<ForeignInstanceDto | null>(null);
  const [name, setName] = useState("");
  const [linksOpen, setLinksOpen] = useState(false);
  const [submitting, setSubmitting] = useState(false);

  const scan = useForeignScan(open);
  const picked = useForeignFolder(folder);
  const preview = useForeignPreview(chosen === null ? null : chosen.source);

  // 默认位置的扫描结果是缓存的，其他启动器里的实例却可能刚增删过：每次打开都在后台重扫一次，重扫期间先显示上次的结果
  const refreshScan = scan.refresh;
  useEffect(() => {
    if (open) refreshScan();
  }, [open, refreshScan]);

  const scanGate = useLoadingGate(open && scan.status === "loading");
  const folderGate = useLoadingGate(folder !== null && picked.status === "loading");
  const previewGate = useLoadingGate(chosen !== null && preview.status === "loading");

  const folderFace: FolderFace | null =
    folder === null
      ? null
      : picked.status === "error"
        ? { kind: "error", path: folder, error: picked.error }
        : picked.status === "ready"
          ? { kind: "ready", source: picked.data }
          : folderGate.view === "skeleton"
            ? { kind: "reading", path: folder }
            : null;
  const folderSource = folderFace !== null && folderFace.kind === "ready" ? folderFace.source : null;
  const scanned = scan.status === "ready" ? scan.data.filter((s) => hasRows(s) && (folderSource === null || !sameDir(s.root, folderSource.root))) : [];

  const ready = chosen !== null && preview.status === "ready" ? preview.data : null;
  const confirmed = chosen === null ? null : ready === null ? chosen : ready.instance;
  // 新实例的名字也不能与游戏版本同名（后端按重名拒绝）：其他启动器常以游戏版本给实例起名
  const taken = confirmed === null ? [] : [...instances.map((inst) => inst.id), confirmed.minecraft];
  const finalName = name.trim();
  const nameError = confirmed === null ? null : instanceNameError(finalName, taken);
  const cover = chosen === null ? null : defaultModpackCover(sourceKey(chosen.source));

  const close = () => {
    setFolder(null);
    setChosen(null);
    setName("");
    setLinksOpen(false);
    onClose();
  };

  const reloadFolder = picked.reload;
  const pick = () =>
    void run(async () => {
      const path = await pickFolder("foreignLauncher");
      if (path === null) return;
      // 再选同一个文件夹是要重读（例如关闭了占着库文件的启动器之后）：键没变，缓存不会自己重取
      if (path === folder) reloadFolder();
      else setFolder(path);
    }, COPY.pickFailed);

  const choose = (instance: ForeignInstanceDto) => {
    // 退订后已就绪的预览条目仍留在缓存里：再次选中同一实例前先令其失效丢弃，进入确认页按此刻盘面重读
    invalidate(foreignPreviewKey(instance.source));
    setName(uniqueName(instance.name, [...instances.map((inst) => inst.id), instance.minecraft]));
    setLinksOpen(false);
    setChosen(instance);
  };

  const submit = async (data: ForeignImportPreviewDto, coverBlock: string) => {
    if (!online) {
      actions.toast("warning", COPY.offline, COPY.offlineBody);
      return;
    }
    const { instance } = data;
    setSubmitting(true);
    const result = await run(
      () =>
        actions.importForeignInstance({
          source: instance.source,
          name: finalName,
          cover: coverBlock,
          launcherName: FOREIGN_LAUNCHER_LABEL[launcherOf(instance.source)],
          mcVersion: instance.minecraft,
          loader: loaderKindOf(instance),
          loaderVersion: instance.loader === null ? null : instance.loader.version,
        }),
      FOREIGN_ACTION_ERROR.importInstance,
    );
    setSubmitting(false);
    if (!result.ok) return;
    actions.toast("info", COPY.started(result.value), COPY.startedBody);
    close();
  };

  const step = chosen === null ? "choose" : "confirm";
  // 弹窗只在步骤、读取状态与各组行数变化时量布局：名称框逐字输入不触发
  const rowsOf = (s: ForeignSourceDto) => `${s.instances.length}/${s.broken.length}`;
  const folderShape = folderFace === null ? "none" : folderFace.kind === "ready" ? `ready:${rowsOf(folderFace.source)}` : folderFace.kind;
  const layoutKey =
    chosen === null
      ? `choose:${scanGate.view}:${scan.status}:${scanned.map(rowsOf).join(",")}:${folderShape}`
      : `confirm:${previewGate.view}:${preview.status}:${linksOpen}`;

  const footer =
    confirmed === null || cover === null ? (
      <div key="choose" className={styles.footer}>
        <Button icon="folder-open" onClick={pick}>
          {COPY.pickFolder}
        </Button>
      </div>
    ) : (
      <div key="confirm" className={styles.footer}>
        <span className={styles.footNote}>{COPY.footNote(FOREIGN_LAUNCHER_LABEL[launcherOf(confirmed.source)], confirmed.minecraft, LOADER_NAME[loaderKindOf(confirmed)])}</span>
        <Button variant="ghost" disabled={submitting} onClick={() => setChosen(null)}>
          {COPY.back}
        </Button>
        <Button
          variant="primary"
          icon="upload"
          disabled={ready === null || nameError !== null}
          loading={submitting}
          onClick={ready === null ? undefined : () => void submit(ready, cover.block)}
        >
          {COPY.submit}
        </Button>
      </div>
    );

  return (
    <Modal
      open={open}
      onClose={close}
      title={COPY.title}
      icon="upload"
      size="md"
      closeOnScrim={false}
      layoutKey={layoutKey}
      // 换步时旧的一步整个卸掉，焦点若在里面会掉回 body：每换一步按打开时的规则重做一次初始聚焦
      requestKey={step}
      footer={footer}
    >
      <Step step={step}>
        {confirmed === null || cover === null ? (
          <ChooseInstance
            view={scanGate.view}
            scanError={scan.status === "error" ? scan.error : null}
            scanned={scanned}
            folderFace={folderFace}
            onRetry={scan.reload}
            onChoose={choose}
          />
        ) : (
          <Confirm
            instance={confirmed}
            cover={cover}
            name={name}
            onName={setName}
            nameError={nameError}
            view={previewGate.view}
            preview={ready}
            previewError={preview.status === "error" ? preview.error : null}
            onRetry={preview.reload}
            linksOpen={linksOpen}
            onToggleLinks={() => setLinksOpen((v) => !v)}
          />
        )}
      </Step>
    </Modal>
  );
}

/**
 * 一步的内容。换步时新的一步淡入并从下方落到位（与标签面板同一套），旧的一步同一帧移走；弹窗随内容变高变矮由
 * Modal 的形变接住（layoutKey 随步骤变）。弹窗打开时就在的那一步跟着弹窗的入场走，不另播一次。
 */
function Step({ step, children }: { step: "choose" | "confirm"; children: ReactNode }) {
  const mounted = useMounted();
  return (
    <motion.div key={step} variants={tabPanel} initial={mounted.current ? "hidden" : false} animate="show">
      {children}
    </motion.div>
  );
}

function RetryButton({ onClick }: { onClick: () => void }) {
  return (
    <Button size="sm" variant="ghost" onClick={onClick}>
      {COPY.retry}
    </Button>
  );
}

function ErrorText({ title, error }: { title: string; error: Error }) {
  return (
    <>
      <span className={styles.errorTitle}>{title}</span>
      <span className={styles.errorBody}>{describeError(error)}</span>
    </>
  );
}

interface ChooseInstanceProps {
  view: LoadingView;
  scanError: Error | null;
  /** 默认位置扫到的、有内容可列的来源；与用户选的文件夹是同一处的已去掉。 */
  scanned: readonly ForeignSourceDto[];
  folderFace: FolderFace | null;
  onRetry: () => void;
  onChoose: (instance: ForeignInstanceDto) => void;
}

function ChooseInstance({ view, scanError, scanned, folderFace, onRetry, onChoose }: ChooseInstanceProps) {
  // 选的文件夹读到、读不出时在最上面插进来或换掉：下面的各组从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  const folderShown = folderFace !== null && folderFace.kind === "ready";
  return (
    <div ref={reflow} className={styles.choose}>
      <Appear>{folderFace !== null && <FolderBlock key={folderFaceKey(folderFace)} face={folderFace} onChoose={onChoose} />}</Appear>
      <Loadable view={view} skeleton={<ScanSkeleton />} busyLabel={COPY.scanningLabel}>
        {() => (
          // 扫描失败、默认位置什么都没有、列出各组三种内容互换（重试成功、选了文件夹）时交叉淡化
          <Appear>
            {scanError !== null ? (
              <Callout key="error" tone="danger" fullText announce action={<RetryButton onClick={onRetry} />}>
                <ErrorText title={FOREIGN_ACTION_ERROR.scan} error={scanError} />
              </Callout>
            ) : scanned.length === 0 ? (
              folderShown ? null : <EmptyState key="empty" icon="search" compact title={COPY.emptyTitle} body={COPY.emptyBody} />
            ) : (
              <div key="groups" className={styles.groups}>
                {scanned.map((source) => (
                  <SourceGroup key={`${source.launcher}:${source.root}`} source={source} onChoose={onChoose} />
                ))}
              </div>
            )}
          </Appear>
        )}
      </Loadable>
    </div>
  );
}

/** 换了文件夹、换了样子都换一个键：Appear 据此交叉淡化。 */
function folderFaceKey(face: FolderFace): string {
  return face.kind === "ready" ? `ready:${face.source.root}` : `${face.kind}:${face.path}`;
}

/** 用户选的文件夹：读了一阵还没完时一行进度，读不出时报原文，读到时是排在最上面的一组。 */
function FolderBlock({ face, onChoose }: { face: FolderFace; onChoose: (instance: ForeignInstanceDto) => void }) {
  switch (face.kind) {
    case "reading":
      return (
        <div className={styles.reading} aria-busy="true">
          <Spinner size={16} />
          <span>{COPY.readingFolder(face.path)}</span>
        </div>
      );
    case "error":
      return (
        <Callout tone="danger" fullText announce>
          <ErrorText title={FOREIGN_ACTION_ERROR.scan} error={face.error} />
        </Callout>
      );
    case "ready":
      return <SourceGroup source={face.source} onChoose={onChoose} />;
  }
}

function SourceGroup({ source, onChoose }: { source: ForeignSourceDto; onChoose: (instance: ForeignInstanceDto) => void }) {
  const label = FOREIGN_LAUNCHER_LABEL[source.launcher];
  return (
    <div className={styles.group}>
      <SectionTitle level={3} hint={source.root}>
        {label}
      </SectionTitle>
      {source.instances.length > 0 && (
        <List aria-label={COPY.instancesLabel(label)}>
          {source.instances.map((instance) => (
            <ListRow
              key={sourceKey(instance.source)}
              title={instance.name}
              meta={COPY.instanceMeta(instance.minecraft, LOADER_NAME[loaderKindOf(instance)])}
              trailing={
                instance.unsupported.length === 0 ? undefined : (
                  <Tag size="sm" tone="warn">
                    {COPY.partialTag}
                  </Tag>
                )
              }
              onClick={() => onChoose(instance)}
            />
          ))}
        </List>
      )}
      {source.broken.length > 0 && (
        <ul className={styles.brokenList}>
          {source.broken.map((broken) => (
            <li key={broken.dir}>
              <Icon name="alert" size={16} />
              <span className={styles.brokenText}>
                <span className={styles.brokenName}>{folderName(broken.dir)}</span>
                <span className={styles.brokenReason}>{COPY.broken(broken.reason)}</span>
              </span>
            </li>
          ))}
        </ul>
      )}
      {!hasRows(source) && <p className={styles.note}>{COPY.folderEmpty}</p>}
    </div>
  );
}

function ScanSkeleton() {
  return (
    <div className={styles.group}>
      <Skeleton shape="text" width={180} />
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <div key={i} className={styles.skeletonRow}>
          <Skeleton shape="text" width="40%" />
          <Skeleton shape="text" width="24%" />
        </div>
      ))}
    </div>
  );
}

interface ConfirmProps {
  /** 列表里点的那一行；重读结果回来后换用重读出的实例信息，与明细和提交保持一致。 */
  instance: ForeignInstanceDto;
  cover: InstanceCover;
  name: string;
  onName: (name: string) => void;
  nameError: string | null;
  view: LoadingView;
  /** 重读的结果；还没读到或读不出时为 null。 */
  preview: ForeignImportPreviewDto | null;
  previewError: Error | null;
  onRetry: () => void;
  linksOpen: boolean;
  onToggleLinks: () => void;
}

function Confirm({ instance, cover, name, onName, nameError, view, preview, previewError, onRetry, linksOpen, onToggleLinks }: ConfirmProps) {
  // 重读的结果到了、读不出时，下面那句说明从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  return (
    <div ref={reflow} className={styles.confirm}>
      <div className={styles.head}>
        <InstanceAvatarBase instanceId={sourceKey(instance.source)} cover={cover} size={56} />
        <div className={styles.fields}>
          {/* 每次按键都校验：错误行常驻占位，出现、消失时下面的内容不被推上推下 */}
          <Field label={COPY.name} error={nameError === null ? undefined : nameError} reserve>
            <TextInput size="sm" value={name} onChange={onName} invalid={nameError !== null} {...{ [AUTOFOCUS_ATTR]: "" }} />
          </Field>
          <div className={styles.tags}>
            <Tag size="sm">{instance.minecraft}</Tag>
            <LoaderTag loader={loaderKindOf(instance)} version={instance.loader === null ? null : instance.loader.version} size="sm" />
          </div>
        </div>
      </div>
      <Loadable view={view} skeleton={<FactsSkeleton />}>
        {() => {
          if (previewError !== null) {
            return (
              <Callout tone="danger" fullText announce action={<RetryButton onClick={onRetry} />}>
                <ErrorText title={COPY.previewFailed} error={previewError} />
              </Callout>
            );
          }
          if (preview === null) throw new Error("导入确认的读取已结束，却既没有结果也没有错误");
          return <Facts preview={preview} linksOpen={linksOpen} onToggleLinks={onToggleLinks} />;
        }}
      </Loadable>
      <p className={styles.note}>{COPY.keepSource}</p>
    </div>
  );
}

function FactsSkeleton() {
  return (
    <ul className={styles.factList}>
      <li>
        <Skeleton shape="text" width="60%" />
      </li>
      <li>
        <Skeleton shape="text" width="40%" />
      </li>
    </ul>
  );
}

function Facts({ preview, linksOpen, onToggleLinks }: { preview: ForeignImportPreviewDto; linksOpen: boolean; onToggleLinks: () => void }) {
  // 展开链接列表时下面的各段从原位置滑下去
  const reflow = useReflow<HTMLDivElement>();
  const { files, bytes, links, mapped, instance } = preview;
  const settings = migratedSettings(mapped);
  return (
    <div ref={reflow} className={styles.facts}>
      <ul className={styles.factList}>
        <li>
          <Icon name="file" size={16} />
          <span>{COPY.files(files, bytes)}</span>
        </li>
        {links.length > 0 && (
          <li>
            <Icon name="link" size={16} />
            <span>{COPY.links(links.length)}</span>
            <Button size="sm" variant="ghost" iconRight="chevron-down" iconRightFlipped={linksOpen} aria-expanded={linksOpen} onClick={onToggleLinks}>
              <LabelSlot current={linksOpen ? COPY.hideLinks : COPY.showLinks} options={[COPY.showLinks, COPY.hideLinks]} />
            </Button>
          </li>
        )}
        {settings.length === 0 && (
          <li>
            <Icon name="sliders" size={16} />
            <span>{COPY.noSettings}</span>
          </li>
        )}
      </ul>
      <Appear>
        {linksOpen && (
          <ul key="links" className={styles.linkList} aria-label={COPY.linksLabel}>
            {links.map((link) => (
              <li key={link}>{link}</li>
            ))}
          </ul>
        )}
      </Appear>
      {settings.length > 0 && (
        <section className={styles.section}>
          <SectionTitle level={3}>{COPY.migrated}</SectionTitle>
          <dl className={styles.settings}>
            {settings.map((row) => (
              <div key={row.label}>
                <dt>{row.label}</dt>
                <dd>{row.value}</dd>
              </div>
            ))}
          </dl>
        </section>
      )}
      {mapped.ignored.length > 0 && (
        <section className={styles.section}>
          <SectionTitle level={3}>{COPY.ignored}</SectionTitle>
          <ul className={styles.plainList}>
            {mapped.ignored.map((item) => (
              <li key={item.key}>{COPY.ignoredLine(item.key, item.reason)}</li>
            ))}
          </ul>
        </section>
      )}
      {instance.unsupported.length > 0 && (
        <section className={styles.section}>
          <SectionTitle level={3}>{COPY.unsupported}</SectionTitle>
          <p className={styles.note}>{COPY.unsupportedList(instance.unsupported)}</p>
        </section>
      )}
    </div>
  );
}
