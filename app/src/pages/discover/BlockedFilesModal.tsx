// 需要手动下载的文件清单：作者不允许启动器直接下载的 CurseForge 文件，逐个给出它在网页上的文件页；用户下载好后
// 选文件所在的文件夹，后端按文件名或大小挑出候选、再按 sha1 或指纹校验，认领进暂存位（被浏览器改过名、大小对得上的也认得出）。
// 「自动识别下载文件夹中的 CurseForge 文件」开着时，清单打开期间定期让后端查一次系统的下载文件夹（只认清单上的文件名与哈希），
// 找到的行直接变成「已找到」：用定时调用而不是文件系统事件，生命周期跟着清单的开关走，关掉即停。全部找到后仍由用户点主按钮，
// 不自动继续；出错一次后本次打开期间不再自动查，免得每 2 秒弹一条同样的错误，手动检查照常可用。
// 从导入确认步或发现页面板的安装前说明打开时，全部找到后「继续导入」回到原处；
// 从安装失败态打开时「重新安装」重排这个任务；「自动下载受限的 CurseForge 文件」开着时没找齐也给，重跑会先试直接下载。
// 检查进行中可以关掉清单：后台检查不打断，结果丢弃。

import { AnimatePresence, motion, useIsPresent } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import { PACK_UPDATE_BLOCKED_COPY } from "../../copy/pack-source";
import { fade } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { cx } from "../../lib/util";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import type { BlockedFileDto, ClaimReportDto } from "../../state/store";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { LabelSlot } from "../../ui/LabelSlot";
import { List, ListRow } from "../../ui/ListRow";
import { Modal } from "../../ui/Modal";
import { Tag } from "../../ui/Tag";
import { BLOCKED_COPY } from "./copy";
import styles from "./pack.module.css";
import { usePickFolder } from "./platform";

/**
 * 打开清单的入口：导入预览，或失败的安装、整合包更新、另存任务。决定全部找到之后主按钮做什么（失败任务按做的事说「重新安装」
 * 「重新更新」「重新下载」），以及开关开着时没找齐能不能先重排一次。
 */
export type BlockedOrigin = "import" | "failed" | "update_failed" | "save_failed";

type FileStatus = "found" | "missing";

/** 自动识别开着、清单开着时多久查一次系统的下载文件夹。 */
export const DOWNLOADS_POLL_MS = 2000;

export interface BlockedFilesModalProps {
  open: boolean;
  files: readonly BlockedFileDto[];
  origin: BlockedOrigin;
  onClose: () => void;
  /**
   * 全部找到后点主按钮：import 回到打开清单的地方，失败任务重排一次。清单由调用方关掉。
   * 失败任务且开关开着时没找齐也会经底栏的「重新安装」（或重新更新、重新下载）走到这里：调用方不能假定文件都已认领。
   */
  onAllFound: () => void;
}

/**
 * 落点所在的目录：「装到 mods/」。整合包里的文件总是落进实例下的某个子目录；落点只有文件名的是整合包本体
 * （作者不允许启动器直接下载整个包）或另存到文件夹的文件，它们不装进实例的哪个目录，返回 null。以斜杠开头的落点违反契约。
 */
export function destinationDir(destination: string): string | null {
  const slash = destination.lastIndexOf("/");
  if (slash === -1) return null;
  if (slash === 0) throw new Error(`需要手动下载的文件落点 ${destination} 不是相对路径`);
  return destination.slice(0, slash);
}

/** 按认领结果给每个文件定状态；结果没覆盖到某个文件说明后端违反了契约。 */
export function claimStatuses(files: readonly BlockedFileDto[], report: ClaimReportDto): ReadonlyMap<number, FileStatus> {
  const found = new Set(report.claimed.map((c) => c.file_id));
  const missing = new Set(report.missing);
  return new Map(
    files.map((f): [number, FileStatus] => {
      if (found.has(f.file_id)) return [f.file_id, "found"];
      if (missing.has(f.file_id)) return [f.file_id, "missing"];
      throw new Error(`认领结果里没有文件 ${f.file_name}（${f.file_id}）`);
    }),
  );
}

/**
 * 把一次自动识别的结果并进已有状态：只添「已找到」，不把没找到的标成「尚未找到」（没人点过检查，不该出警告标签）。
 * 没有新找到的返回 prev 本身，不触发重绘；claimed 里有清单外的文件说明后端违反了契约，抛错。
 */
export function mergeFound(
  files: readonly BlockedFileDto[],
  prev: ReadonlyMap<number, FileStatus> | null,
  report: ClaimReportDto,
): ReadonlyMap<number, FileStatus> | null {
  const listed = new Set(files.map((f) => f.file_id));
  let next: Map<number, FileStatus> | null = null;
  for (const { file_id } of report.claimed) {
    if (!listed.has(file_id)) throw new Error(`自动识别的结果里有清单外的文件 ${file_id}`);
    if (prev !== null && prev.get(file_id) === "found") continue;
    if (next === null) next = prev === null ? new Map() : new Map(prev);
    next.set(file_id, "found");
  }
  return next === null ? prev : next;
}

interface FadeBoxProps {
  /**
   * popLayout 递进来的 ref：它要量这一层、把退场的旧内容抽出布局，新内容才能同一帧占到原位、两者叠着交叉。
   * 接不住时旧的一直占位，新的排在它后面，淡完那一帧再跳上来。
   */
  ref?: Ref<HTMLDivElement & HTMLSpanElement>;
  block: boolean;
  children: ReactNode;
}

/** 正在淡出的旧标签与旧说明：不可交互、不再读给读屏（inert），并标上 data-exiting。 */
function FadeBox({ ref, block, children }: FadeBoxProps) {
  const present = useIsPresent();
  const motionProps = {
    "data-exiting": present ? undefined : "",
    inert: !present,
    initial: { opacity: 0 },
    animate: { opacity: 1, transition: fade.in },
    exit: { opacity: 0, transition: fade.out },
  };
  return block ? (
    <motion.div ref={ref} {...motionProps}>
      {children}
    </motion.div>
  ) : (
    <motion.span ref={ref} className={styles.fadeInline} {...motionProps}>
      {children}
    </motion.span>
  );
}

/**
 * 状态标签与说明块的出现与切换：只做透明度过渡、不位移。减少动效时也照样淡入淡出：只去掉位移类动效，
 * 不超过 200 ms 的透明度过渡保留，否则标签与说明块会无过渡地跳变。
 * 旧的抽出布局、叠在原处淡出，所以外面要有定位容器（列表行本身就是；说明块所在的栈另设 position: relative）。
 * 导入确认步的清单行也用它：同一种状态变化在两处的过渡一致。
 */
export function Fade({ id, block = false, children }: { id: string | null; block?: boolean; children: ReactNode }) {
  return (
    <AnimatePresence mode="popLayout" initial={false}>
      {id !== null && (
        <FadeBox key={id} block={block}>
          {children}
        </FadeBox>
      )}
    </AnimatePresence>
  );
}

export function BlockedFilesModal({ open, files, origin, onClose, onAllFound }: BlockedFilesModalProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const pickFolder = usePickFolder();
  const reflow = useReflow<HTMLDivElement>();
  const [saving, setSaving] = useState<"download" | "watch" | null>(null);
  const pending = useRef<object | null>(null);
  // 设置还没读到时拿不准开关开没开，两种说法都可能是错的，这条提示就不出
  const restricted = useLauncherSelector((s) => (s.settings === null ? null : s.settings.downloadRestrictedCurseforgeFiles));
  // 设置还没读到时不自动查：读的是用户的下载文件夹，拿不准开没开就按关着算
  const watch = useLauncherSelector((s) => s.settings !== null && s.settings.watchDownloadsForCurseforgeFiles);
  const [statuses, setStatuses] = useState<ReadonlyMap<number, FileStatus> | null>(null);
  const [checking, setChecking] = useState(false);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [watchFailed, setWatchFailed] = useState(false);
  // 正在进行的那次检查，从点下按钮算起（系统对话框弹出之前连点不弹第二个）；关掉清单时清空，晚到的结果对不上就丢弃
  const live = useRef<object | null>(null);
  // 还没回来的那次自动识别。跨定时器的重建保留：清单换了或重新打开时旧的一次还在复制文件，同一个暂存位不并发写
  const polling = useRef<object | null>(null);
  // 定时器里读最新的清单与状态：它们一变就重建定时器的话，每找到一个文件计时都会从头算
  const latest = useRef({ files, statuses });
  latest.current = { files, statuses };

  // 每次打开都从「还没检查过」开始：清单可能已经换了（导入确认步重新读过、失败的任务重试过）
  const [shown, setShown] = useState(open);
  if (open !== shown) {
    setShown(open);
    if (open) {
      setStatuses(null);
      setChecking(false);
      setFolderError(null);
      setWatchFailed(false);
      setSaving(null);
    }
  }
  useEffect(() => {
    return () => {
      live.current = null;
      pending.current = null;
    };
  }, [open]);

  // 找到的文件那一行，「打开网页」随旧标签一起淡出、不可交互（inert），淡完才移除；全部找到时底栏的次要「重新安装」
  // 当场拿掉。它们聚焦着时焦点会落空，交给主按钮，接着检查或继续
  const primaryRef = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (statuses === null) return;
    const active = document.activeElement;
    if (active !== null && active !== document.body && active.closest("[inert]") === null) return;
    if (primaryRef.current === null) throw new Error("清单的主按钮尚未挂载");
    primaryRef.current.focus();
  }, [statuses]);

  const found = statuses === null ? 0 : files.filter((f) => statuses.get(f.file_id) === "found").length;
  const allFound = statuses !== null && found === files.length;
  // 开关开着时失败任务重跑会先试直接下载，打开这一项之前留下的清单不必等文件找齐就能再试。全部找到后主按钮就是
  // 「重新安装」或「重新更新」，这一颗随即拿掉，不留两颗做同一件事的按钮。导入时的清单来自刚读的预览，开着时已经试过，不给
  const retryEarly = origin !== "import" && restricted === true && !allFound;

  // 调用方每次渲染都可能给一个新数组：按文件编号判断清单换没换，没换不重建定时器
  const fileIds = files.map((f) => f.file_id).join(",");
  useEffect(() => {
    if (!open || !watch || watchFailed || allFound) return;
    let disposed = false;
    const tick = () => {
      // 手动检查进行中由它给结果；上一次还没回来时不叠一次
      if (live.current !== null || polling.current !== null) return;
      const { files: listed, statuses: known } = latest.current;
      // 只交还没找到的：回来的 claimed 就都是新找到的，摘要缓存不会每一拍都失效
      const pending = listed.filter((f) => known === null || known.get(f.file_id) !== "found");
      if (pending.length === 0) return;
      const token = {};
      polling.current = token;
      void run(() => actions.claimFromDownloads(pending), BLOCKED_COPY.watchFailed).then((result) => {
        if (polling.current === token) polling.current = null;
        if (disposed) return;
        if (result.ok) {
          const report = result.value;
          setStatuses((prev) => mergeFound(listed, prev, report));
        } else {
          setWatchFailed(true);
        }
      });
    };
    tick();
    const timer = window.setInterval(tick, DOWNLOADS_POLL_MS);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [open, watch, watchFailed, allFound, fileIds, run, actions]);

  const check = () => {
    if (live.current !== null) return;
    const token = {};
    live.current = token;
    const attempt = async () => {
      const folder = await pickFolder(await actions.downloadsFolder(), BLOCKED_COPY.pickTitle);
      if (folder === null || live.current !== token) return;
      setChecking(true);
      const outcome = await actions.claimBlockedFiles(folder, files);
      if (live.current !== token) return;
      if (outcome.kind === "folder_error") {
        setFolderError(outcome.message);
        return;
      }
      setFolderError(null);
      setStatuses(claimStatuses(files, outcome.report));
    };
    void run(
      () =>
        attempt().finally(() => {
          if (live.current !== token) return;
          live.current = null;
          setChecking(false);
        }),
      BLOCKED_COPY.checkFailed,
    );
  };

  const enable = async (kind: "download" | "watch") => {
    if (pending.current !== null || live.current !== null) return;
    const token = {};
    pending.current = token;
    setSaving(kind);
    const patch = kind === "download" ? { downloadRestrictedCurseforgeFiles: true } : { watchDownloadsForCurseforgeFiles: true };
    const result = await run(() => actions.updateSettings(patch), ACTION_ERROR.settings);
    if (pending.current !== token) return;
    pending.current = null;
    setSaving(null);
    if (!result.ok || kind === "watch") return;
    // 预览只会重读清单或返回安装面板，仍由用户确认安装，不能把这次操作说成已提交。
    if (origin === "import") actions.toast("success", BLOCKED_COPY.autoEnabled, BLOCKED_COPY.retryHint);
    onAllFound();
  };

  const openDownloads = () => void run(async () => {
    const path = await actions.downloadsFolder();
    await pickFolder(path, BLOCKED_COPY.openDownloads);
  }, ACTION_ERROR.openFolder);

  const close = () => {
    pending.current = null;
    live.current = null;
    onClose();
  };

  const finalLabel =
    origin === "import"
      ? BLOCKED_COPY.continueImport
      : origin === "update_failed"
        ? PACK_UPDATE_BLOCKED_COPY.reupdate
        : origin === "save_failed"
          ? BLOCKED_COPY.redownload
          : BLOCKED_COPY.reinstall;
  // 同一颗按钮换文案、换图标（图标位自己交叉淡化），不重挂：聚焦着它时检查完焦点还在。
  // 三条文案叠在同一格按最宽的留宽：检查开始、结束与全部找到时按钮不变宽变窄，同一排的「关闭」不被挤动
  const primary = (
    <Button
      ref={primaryRef}
      variant="primary"
      icon={allFound ? (origin === "import" ? "arrow-right" : "refresh") : "folder-open"}
      disabled={saving !== null}
      loading={!allFound && checking}
      onClick={allFound ? onAllFound : check}
    >
      <LabelSlot current={allFound ? finalLabel : checking ? BLOCKED_COPY.checking : BLOCKED_COPY.check} options={[BLOCKED_COPY.check, BLOCKED_COPY.checking, finalLabel]} />
    </Button>
  );
  // 说明块只有一个槽：文件夹读不了的错误顶替检查结果，而不是插在列表与结果之间把结果推下去
  const notice = folderError !== null ? `folder:${folderError}` : statuses === null ? null : allFound ? "all" : `partial:${found}`;

  return (
    <Modal
      open={open}
      onClose={close}
      title={BLOCKED_COPY.title}
      icon="download"
      size="md"
      footer={
        <>
          <span className={cx(styles.footNote, styles.blockedFootNote)}>{watch ? BLOCKED_COPY.footNoteWatching : BLOCKED_COPY.footNote}</span>
          {/* 排在「关闭」前面：全部找到时它让给主按钮、当场拿掉，「关闭」与主按钮都不挪位置，只有左边的说明多出一截。
              检查进行中与「打开网页」一样不可用、保持可聚焦：认领还没把文件放进暂存位，这时重排的任务用不上它们 */}
          {retryEarly && (
            <Button disabled={checking || saving !== null} focusableWhenDisabled onClick={onAllFound}>
              {finalLabel}
            </Button>
          )}
          <Button variant="ghost" onClick={close}>
            {BLOCKED_COPY.close}
          </Button>
          {primary}
        </>
      }
    >
      <div ref={reflow} className={styles.blocked}>
        <p className={styles.blockedIntro}>{watch ? BLOCKED_COPY.introWatching(files.length) : BLOCKED_COPY.intro(files.length)}</p>
        {restricted !== null && (
          <p className={styles.blockedIntro}>
            {origin === "update_failed"
              ? restricted
                ? PACK_UPDATE_BLOCKED_COPY.restrictedOn
                : PACK_UPDATE_BLOCKED_COPY.restrictedOff
              : restricted
                ? BLOCKED_COPY.restrictedSetting.on[origin]
                : origin === "save_failed"
                  ? BLOCKED_COPY.restrictedSetting.offSave
                  : BLOCKED_COPY.restrictedSetting.off}
          </p>
        )}
        <div className={styles.packTags}>
          {restricted === false && (
            <Button size="sm" disabled={checking || saving !== null} loading={saving === "download"} onClick={() => void enable("download")}>
              {BLOCKED_COPY.enableRetry}
            </Button>
          )}
          {restricted !== null && !watch && (
            <Button size="sm" disabled={checking || saving !== null} loading={saving === "watch"} onClick={() => void enable("watch")}>
              {BLOCKED_COPY.enableWatch}
            </Button>
          )}
          <Button size="sm" variant="ghost" icon="folder-open" onClick={openDownloads}>
            {BLOCKED_COPY.openDownloads}
          </Button>
        </div>
        <div className={styles.blockedList}>
          <List aria-label={BLOCKED_COPY.title}>
            {files.map((file) => {
              const status = statuses === null ? undefined : statuses.get(file.file_id);
              const dir = destinationDir(file.destination);
              return (
                <ListRow
                  key={file.file_id}
                  title={<span className={styles.blockedName}>{file.file_name}</span>}
                  meta={dir === null ? undefined : <span className={styles.blockedDest}>{BLOCKED_COPY.destination(dir)}</span>}
                  trailing={
                    // 找到之后「还没找到」与「打开网页」作为一组原地淡出，「已找到」在行尾淡入：按钮不在一帧里消失、把标签甩到行尾
                    <Fade id={status === "found" ? "found" : "open"}>
                      {status === "found" ? (
                        <Tag tone="ok">{BLOCKED_COPY.found}</Tag>
                      ) : (
                        <>
                          <Fade id={status === "missing" ? "missing" : null}>
                            <Tag tone="warn">{BLOCKED_COPY.missing}</Tag>
                          </Fade>
                          <Button
                            size="sm"
                            variant="ghost"
                            icon="external"
                            disabled={checking}
                            focusableWhenDisabled
                            aria-label={BLOCKED_COPY.openWebLabel(file.file_name)}
                            onClick={() => void run(() => actions.openExternal(file.web_url), BLOCKED_COPY.openFailed)}
                          >
                            {BLOCKED_COPY.openWeb}
                          </Button>
                        </>
                      )}
                    </Fade>
                  }
                />
              );
            })}
          </List>
        </div>
        <Fade id={notice} block>
          {folderError !== null ? (
            <Callout tone="danger" announce>
              <span className={styles.selectable}>{folderError}</span>
            </Callout>
          ) : allFound ? (
            <Callout tone="ok" announce>
              {BLOCKED_COPY.allFound(files.length)}
            </Callout>
          ) : (
            <Callout tone="warn" announce>
              {BLOCKED_COPY.partial(found, files.length - found)}
            </Callout>
          )}
        </Fade>
      </div>
    </Modal>
  );
}
