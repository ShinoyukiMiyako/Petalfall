// 「皮肤与披风」弹窗：左边是此账户当前的皮肤，右边是新皮肤（没选图片时是带「选择图片」的空状态），下面换图片、选体型，
// 再往下是上传须知、上传与恢复默认，底栏只有关闭。图片字节只在后端：选好的文件先做成草稿，预览按草稿键经材质协议取，上传也只交草稿键。
// 账户页在 act.skinDialog 指向的账户还在列表里时挂上它（AnimatePresence 包着），关闭即卸载。
//
// 开着时独占窗口拖放：拖进来的文件取第一张 PNG 做成草稿，与「选择图片」同一条路。账户页本身不收拖放。
// 换好之后的成功通知带「换回上一张」（之前是默认皮肤时为「恢复默认」）：那时弹窗已关，通知与分流不碰弹窗的状态。
// 服务器限流（RateLimited）时上传与恢复默认在冷却到期前不可用，原因里写剩余秒数；冷却按账户记在状态层，关掉再打开仍在。
//
// 换皮肤的进行中状态在状态层（useSkinChanging）：弹窗关掉再打开仍看得到，按钮照样忙。结果回来时弹窗已关：
// 成功照样弹通知，失败交给外层统一报错，不落空；不再替它关弹窗，那时开着的可能是别的账户的弹窗。
//
// 最下面是披风区（CapeSection）：披风与皮肤各自一次请求，结果不关弹窗。它点中就生效，所以皮肤的上传与恢复默认留在皮肤区里、
// 不进底栏，免得看着像披风也要等底栏那一下才提交。它的状态由这里调 useCapeSection 持有，
// 高度签名并进 layoutKey，披风区变高变矮时面板照样形变。账户类的三种结局与换皮肤同样关弹窗、分流。

import { useIsPresent } from "framer-motion";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Icon } from "../../art/Icon";
import { AccountFigure } from "../../art/skin/AccountFigure";
import { FIGURE_SIZE, type FigureScale, type SkinModel } from "../../art/skin/layout";
import { ACTION_ERROR, APP_NOT_APPROVED, MSA_CLIENT_ID_MISSING } from "../../copy/flows";
import type { Account } from "../../domain/adapt";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError, errorDetail } from "../../state/errors";
import { useLauncherActions } from "../../state/launcher";
import { skinSource, useSkinInfo } from "../../state/queries/home";
import type { Route } from "../../state/route";
import {
  changeSkin,
  loadSkinUploadOptions,
  prepareSkinDraft,
  skinFileRejectionOf,
  useSkinChanging,
  useSkinCooldownUntil,
  type AccountProblem,
  type PreviousSkinDto,
  type SkinChangeRequest,
  type SkinChangeResult,
  type SkinDraftDto,
} from "../../state/skin-change";
import type { LauncherActions } from "../../state/store";
import type { ToastAction } from "../../state/toasts";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Modal } from "../../ui/Modal";
import { SegmentedControl } from "../../ui/SegmentedControl";
import { CapeSection, useCapeSection } from "./CapeSection";
import { SKIN_COPY } from "./copy";
import styles from "./SkinDialog.module.css";

/** 微软应用未获批准、缺 client_id 两种结局的通知动作：client_id 在常规分区的高级卡片里。 */
const CLIENT_ID_SETTINGS: Route = { page: "settings", section: "general" };

/** 拖进来的文件按扩展名挑皮肤图，与选择对话框的过滤同一条；改了扩展名的 JPEG、WebP 由后端按文件头拦下。 */
const PNG_EXTENSION = /\.png$/i;

/** 这个账户能不能从本应用传皮肤与披风：打开时问一次后端（外置账户要读会话档案，失败可重试）。 */
type UploadOptions = { status: "loading" } | { status: "ready"; skin: boolean; cape: boolean } | { status: "error"; error: unknown };

/** 写在上传与恢复默认下方的失败：标题说明是哪个动作，正文是后端原文。 */
interface Failure {
  title: string;
  error: unknown;
}

/** 换完之后发通知、分流要用的几样东西。通知里的「换回上一张」也走这里，那时弹窗早已卸载，所以只放不随弹窗消失的。 */
interface ChangeContext {
  actions: LauncherActions;
  run: ReturnType<typeof useRunner>;
  account: Pick<Account, "uuid" | "name">;
}

export interface SkinDialogProps {
  account: Account;
  online: boolean;
  onClose(): void;
}

/** 图片本身不能用时写在选择区下方的原因；别的失败为 null，交给外层统一报错。 */
export function skinFileProblem(error: unknown): string | null {
  const rejection = skinFileRejectionOf(error);
  if (rejection === null) return null;
  switch (rejection.reason) {
    case "bad_size":
      return SKIN_COPY.fileError.bad_size(rejection.width, rejection.height);
    default:
      return SKIN_COPY.fileError[rejection.reason];
  }
}

/**
 * 弹窗的布局签名，交给 Modal 的 layoutKey：只放会改变弹窗高度的东西（两条提示框、选没选好图片、选择区下方那一行的文字、
 * 旧格式的说明、上传按钮下方的失败、披风区自己的签名）。冷却期间每秒重渲染一次，只换按钮的原因提示，不进签名，免得逐秒量布局。
 */
export function skinLayoutKey(parts: { blocked: boolean; optionsFailed: boolean; drafted: boolean; hint: string; legacy: boolean; failure: string | null; cape: string }): string {
  return [parts.blocked ? "blocked" : "", parts.optionsFailed ? "options" : "", parts.drafted ? "drafted" : "", parts.hint, parts.legacy ? "legacy" : "", parts.failure ?? "", parts.cape].join("\n");
}

/** 外置登录账户必有服务器名（适配层已校验），这里再取一次是为了让类型收窄。 */
function serverOf(account: Account): string {
  if (account.authServer === null) throw new Error(`外置登录账户 ${account.name} 缺少服务器名`);
  return account.authServer;
}

/** 几条禁用原因按先后取第一条。 */
function firstReason(...reasons: (string | undefined)[]): string | undefined {
  return reasons.find((reason) => reason !== undefined);
}

/** 打开时问一次能传什么；重试时重新问。弹窗卸载后回来的结果没有人看，丢掉。 */
function useUploadOptions(accountUuid: string): [UploadOptions, () => void] {
  const [options, setOptions] = useState<UploadOptions>({ status: "loading" });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let live = true;
    loadSkinUploadOptions(accountUuid).then(
      (dto) => {
        if (live) setOptions({ status: "ready", skin: dto.skin, cape: dto.cape });
      },
      (error: unknown) => {
        if (live) setOptions({ status: "error", error });
      },
    );
    return () => {
      live = false;
    };
  }, [accountUuid, attempt]);
  const retry = () => {
    setOptions({ status: "loading" });
    setAttempt((n) => n + 1);
  };
  return [options, retry];
}

/**
 * 冷却剩余的整秒数（向上取整）；没有冷却或已到期为 null。只在冷却期内走，每次排到显示的秒数变的那一刻，到期即停。
 */
function useCooldownSeconds(until: number | null): number | null {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (until === null) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = () => {
      const at = Date.now();
      setNow(at);
      const left = until - at;
      if (left > 0) timer = setTimeout(tick, left % 1000 || 1000);
    };
    tick();
    return () => clearTimeout(timer);
  }, [until]);
  if (until === null || until <= now) return null;
  return Math.ceil((until - now) / 1000);
}

/** 换回上一张：之前是一张皮肤就把它重新传上去（体型照旧），之前是默认皮肤就恢复默认；旧皮肤取不到时没有这个动作。 */
function revertAction(ctx: ChangeContext, previous: PreviousSkinDto): ToastAction | undefined {
  switch (previous.kind) {
    case "skin": {
      const back: SkinChangeRequest = { kind: "upload", draftKey: previous.key, model: previous.model };
      return { label: SKIN_COPY.revert, errorTitle: SKIN_COPY.revertFailed, run: () => revert(ctx, back) };
    }
    case "default":
      return { label: SKIN_COPY.revertToDefault, errorTitle: SKIN_COPY.resetFailed, run: () => revert(ctx, { kind: "reset" }) };
    case "unavailable":
      return undefined;
  }
}

async function revert(ctx: ChangeContext, request: SkinChangeRequest): Promise<void> {
  announce(ctx, request, await changeSkin(ctx.account.uuid, request));
}

/**
 * 换完之后的通知与分流。成功通知带「换回上一张」；换回去也走这里，于是又带上换回之前那张，来回都能换。
 * 账户在等回音期间被删时改弹说明，不带动作（账户没了，换不回去）；读回的档案还是旧皮肤时另弹一条说明。
 */
function announce(ctx: ChangeContext, request: SkinChangeRequest, result: SkinChangeResult): void {
  const { actions, account } = ctx;
  if (result.kind !== "changed") {
    routeProblem(ctx, result.kind);
    return;
  }
  const done = request.kind === "upload" ? SKIN_COPY.changed : SKIN_COPY.resetDone;
  const { notes, previous } = result.change;
  if (notes.includes("account_removed")) {
    actions.toast("info", done.title, SKIN_COPY.accountRemoved(account.name));
    return;
  }
  const action = revertAction(ctx, previous);
  actions.toast("success", done.title, done.body, action === undefined ? undefined : { action });
  if (notes.includes("stale")) actions.toast("info", SKIN_COPY.stale.title, SKIN_COPY.stale.body);
}

/** 换皮肤与换披风共用的账户类分流；关弹窗由调用方做。 */
function routeProblem(ctx: ChangeContext, problem: AccountProblem): void {
  const { actions, run } = ctx;
  switch (problem) {
    case "expired":
      // 闸内续期已把账户落成 expired：重读列表后聚光卡与账户卡原位给出重新登录，同刷新账户信息，不另弹通知
      void run(() => actions.reload("accounts"), ACTION_ERROR.refreshAccounts);
      return;
    case "not_approved":
      actions.toast("error", APP_NOT_APPROVED.title, APP_NOT_APPROVED.toastBody, { action: { label: APP_NOT_APPROVED.fixLabel, to: CLIENT_ID_SETTINGS } });
      return;
    case "no_client_id":
      actions.toast("error", MSA_CLIENT_ID_MISSING.title, MSA_CLIENT_ID_MISSING.toastBody, { action: { label: MSA_CLIENT_ID_MISSING.fixLabel, to: CLIENT_ID_SETTINGS } });
      return;
  }
}

export function SkinDialog({ account, online, onClose }: SkinDialogProps) {
  const { pickFile, confirm, copyText, registerFileDrop, tier } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const changing = useSkinChanging().has(account.uuid);
  const current = skinSource(useSkinInfo(account.uuid));
  const [options, retryOptions] = useUploadOptions(account.uuid);
  const [draft, setDraft] = useState<SkinDraftDto | null>(null);
  const [model, setModel] = useState<SkinModel>("wide");
  const [fileProblem, setFileProblem] = useState<string | null>(null);
  const [preparing, setPreparing] = useState(false);
  const [pending, setPending] = useState<SkinChangeRequest["kind"] | null>(null);
  const [failure, setFailure] = useState<Failure | null>(null);
  const cooldown = useCooldownSeconds(useSkinCooldownUntil(account.uuid));
  // 文件拖动经过窗口：新皮肤那一格高亮，提示松开后放在这里
  const [over, setOver] = useState(false);
  // 判忙不能只看 state：同一批事件里的第二次点击还读不到 setState 之后的值，写请求会发两次
  const picking = useRef(false);
  const submitting = useRef(false);
  // 结果回来时弹窗是否还开着：已在退场的不再往原位写，也不再关一次
  const present = useIsPresent();
  const presentNow = useRef(present);
  useLayoutEffect(() => {
    presentNow.current = present;
  }, [present]);
  const cape = useCapeSection({
    account,
    upload: options,
    online,
    cooldown,
    onAccountProblem: (problem) => {
      if (presentNow.current) onClose();
      routeProblem({ actions, run, account }, problem);
    },
  });

  const server = account.kind === "authlib" ? serverOf(account) : null;
  const blocked = options.status === "ready" && !options.skin;
  const busy = changing || pending !== null;
  const legacy = draft !== null && draft.format === "legacy";
  const currentModel: SkinModel = current === null || current === "loading" ? "wide" : current.model;
  const drafted = draft !== null;
  const hint = fileProblem === null ? SKIN_COPY.pickHint : fileProblem;
  // 窄档窗口矮：新皮肤的立绘降一档，「选择图片」与体型留在首屏里
  const nextScale: FigureScale = tier === "compact" ? 5 : 6;

  const offlineReason = online ? undefined : SKIN_COPY.needsNetwork;
  const blockedReason = blocked && server !== null ? SKIN_COPY.notAllowedReason(server) : undefined;
  const optionsReason = options.status === "loading" ? SKIN_COPY.checking : options.status === "error" ? SKIN_COPY.optionsFailed : undefined;
  const cooldownReason = cooldown === null ? undefined : SKIN_COPY.cooldown(cooldown);
  const pickReason = firstReason(blockedReason, busy ? SKIN_COPY.busy : undefined);
  const uploadReason = firstReason(
    offlineReason,
    blockedReason,
    optionsReason,
    cooldownReason,
    busy && pending !== "upload" ? SKIN_COPY.busy : undefined,
    draft === null ? SKIN_COPY.noDraft : undefined,
  );
  const resetReason = firstReason(offlineReason, cooldownReason, busy && pending !== "reset" ? SKIN_COPY.busy : undefined);

  /** 把一张本机图片做成草稿。图片本身不能用时原因写在选择区下方，别的失败交给外层统一报错。调用方已占住 picking。 */
  const prepare = (path: string) =>
    run(async () => {
      const outcome = await prepareSkinDraft(path).then(
        (prepared) => ({ ok: true as const, prepared }),
        (error: unknown) => {
          const problem = skinFileProblem(error);
          if (problem === null || !presentNow.current) throw error;
          return { ok: false as const, problem };
        },
      );
      // 新选的图片不能用时不留上一张：预览、体型与下方原因说的都是这一次选的
      if (!outcome.ok) {
        setDraft(null);
        setFileProblem(outcome.problem);
        return;
      }
      setFileProblem(null);
      setDraft(outcome.prepared);
      setModel(outcome.prepared.suggested_model);
    }, SKIN_COPY.prepareFailed);

  /** 占住选择区做一件事：选择对话框开着、或上一张还在做草稿时，再来的选择与拖放都不理。 */
  const choosing = async (work: () => Promise<unknown>) => {
    if (picking.current) return;
    picking.current = true;
    setPreparing(true);
    try {
      await work();
    } finally {
      picking.current = false;
      setPreparing(false);
    }
  };

  const pick = () =>
    choosing(async () => {
      const picked = await run(() => pickFile("skin"), SKIN_COPY.pickDialogFailed);
      if (picked.ok && picked.value !== null) await prepare(picked.value);
    });

  // 「选择图片」平时在新皮肤那一格的空状态里，选好后换到下面一行；新选的图片不能用时又换回来。
  // 焦点在换下的那枚上时交给换上的那枚：退场的一层不可交互，不交接的话焦点落回 body
  const emptyPick = useRef<HTMLButtonElement>(null);
  const rowPick = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const [from, to] = drafted ? [emptyPick, rowPick] : [rowPick, emptyPick];
    if (from.current === null || from.current !== document.activeElement) return;
    if (to.current === null) throw new Error("换上的「选择图片」没有挂上");
    to.current.focus();
  }, [drafted]);
  // 「选择图片」进出这一行时，旁边的格式说明滑过去让位
  const pickRow = useReflow<HTMLDivElement>();
  const pickButton = (ref: typeof emptyPick) => (
    <Button ref={ref} icon="image" loading={preparing} disabledReason={pickReason} onClick={() => void pick()}>
      {SKIN_COPY.pick}
    </Button>
  );

  /** 拖进来的文件：取第一张 PNG；一张都没有时同样不留上一张草稿，下方写明只收 PNG。选择区此刻不可用时整批不理。 */
  const drop = (paths: readonly string[]) => {
    if (pickReason !== undefined) return;
    const path = paths.find((p) => PNG_EXTENSION.test(p));
    if (path === undefined) {
      if (picking.current) return;
      setDraft(null);
      setFileProblem(SKIN_COPY.fileError.unsupported_format);
      return;
    }
    void choosing(() => prepare(path));
  };

  // 开着时独占窗口拖放，开始退场即交还；只在开关时登记一次，回调经 ref 取最新的，不随每次渲染注销重登
  const dropRef = useRef(drop);
  useLayoutEffect(() => {
    dropRef.current = drop;
  });
  useEffect(() => {
    if (!present) return;
    const release = registerFileDrop({
      onEnter: () => setOver(true),
      onLeave: () => setOver(false),
      onDrop: (paths) => {
        setOver(false);
        dropRef.current(paths);
      },
    });
    return () => {
      release();
      setOver(false);
    };
  }, [registerFileDrop, present]);

  const submit = (request: SkinChangeRequest) => {
    if (submitting.current) return;
    submitting.current = true;
    const title = request.kind === "upload" ? SKIN_COPY.uploadFailed : SKIN_COPY.resetFailed;
    setPending(request.kind);
    setFailure(null);
    void run(async () => {
      try {
        const outcome = await changeSkin(account.uuid, request).then(
          (result) => ({ ok: true as const, result }),
          (error: unknown) => {
            // 弹窗已关：原位没有地方写，交给外层统一报错
            if (!presentNow.current) throw error;
            return { ok: false as const, error };
          },
        );
        if (outcome.ok) {
          if (presentNow.current) onClose();
          announce({ actions, run, account }, request, outcome.result);
          return;
        }
        // 失败时弹窗留着、草稿与体型不动，改一改或稍后可以直接再传；限流时状态层已记下冷却，两个动作等到冷却结束
        setFailure({ title, error: outcome.error });
      } finally {
        submitting.current = false;
        setPending(null);
      }
    }, title);
  };

  const upload = () => {
    if (draft === null) throw new Error("没有草稿时不能上传");
    submit({ kind: "upload", draftKey: draft.key, model });
  };

  const reset = () =>
    void confirm({ title: SKIN_COPY.resetConfirm.title, body: SKIN_COPY.resetConfirm.body, confirmLabel: SKIN_COPY.resetConfirm.confirmLabel }).then((ok) => {
      if (ok) submit({ kind: "reset" });
    });

  return (
    <Modal
      open
      onClose={onClose}
      closeOnScrim={false}
      title={SKIN_COPY.title}
      subtitle={account.name}
      icon="image"
      size="md"
      layoutKey={skinLayoutKey({
        blocked: blocked && server !== null,
        optionsFailed: options.status === "error",
        drafted,
        hint,
        legacy,
        failure: failure === null ? null : `${failure.title}\n${describeError(failure.error)}`,
        cape: cape.layout,
      })}
      footer={
        <Button variant="secondary" onClick={onClose}>
          {SKIN_COPY.close}
        </Button>
      }
    >
      <div className={styles.body}>
        <Appear>
          {blocked && server !== null && (
            <Callout key="blocked" tone="warn">
              {SKIN_COPY.notAllowed(server)}
            </Callout>
          )}
          {options.status === "error" && (
            <Callout
              key="options"
              tone="danger"
              announce
              fullText
              action={
                <Button variant="ghost" size="sm" onClick={retryOptions}>
                  {SKIN_COPY.retry}
                </Button>
              }
            >
              <span className={styles.failureTitle}>{SKIN_COPY.optionsFailed}</span>
              <span className={styles.failureDetail}>{describeError(options.error)}</span>
            </Callout>
          )}
        </Appear>
        <div className={styles.stages}>
          <figure className={styles.stage} data-slot="current">
            <figcaption className={styles.caption}>{SKIN_COPY.current}</figcaption>
            <AccountFigure uuid={account.uuid} skin={current} scale={4} />
          </figure>
          <figure
            className={styles.stage}
            data-slot="next"
            data-empty={!drafted || undefined}
            data-blocked={blocked || undefined}
            data-over={(over && pickReason === undefined) || undefined}
          >
            <figcaption className={styles.caption}>{SKIN_COPY.next}</figcaption>
            <Appear itemClassName={styles.nextItem}>
              {draft === null ? (
                // 与立绘同高：选好图片换上立绘时，格子与下面的内容不动
                <div key="empty" className={styles.empty} style={{ minHeight: FIGURE_SIZE.height * nextScale }}>
                  <Icon name="image" size={24} className={styles.emptyIcon} />
                  <p className={styles.emptyText}>{SKIN_COPY.nextEmpty}</p>
                  {pickButton(emptyPick)}
                </div>
              ) : (
                <AccountFigure key="figure" uuid={account.uuid} skin={{ kind: "draft", key: draft.key, model, hat: draft.hat }} scale={nextScale} interactive />
              )}
            </Appear>
          </figure>
        </div>
        <div className={styles.controls} data-blocked={blocked || undefined}>
          <div ref={pickRow} className={styles.row}>
            <Appear>{drafted && pickButton(rowPick)}</Appear>
            <p className={styles.hint} data-tone={fileProblem === null ? undefined : "danger"} aria-live="polite">
              {hint}
            </p>
          </div>
          <div className={styles.row}>
            <span className={styles.label}>{SKIN_COPY.model}</span>
            <SegmentedControl
              size="sm"
              ariaLabel={SKIN_COPY.model}
              value={draft === null ? currentModel : model}
              onChange={setModel}
              disabled={draft === null || blocked || busy}
              options={[
                { value: "wide", label: SKIN_COPY.wide },
                { value: "slim", label: SKIN_COPY.slim, disabled: legacy },
              ]}
            />
            {legacy && <p className={styles.hint}>{SKIN_COPY.slimNeedsModern}</p>}
          </div>
        </div>
        <p className={styles.notice}>{server === null ? SKIN_COPY.noticeMicrosoft : SKIN_COPY.noticeAuthlib(server)}</p>
        <div className={styles.row}>
          <Button variant="primary" icon="upload" loading={pending === "upload"} disabledReason={uploadReason} onClick={upload}>
            {SKIN_COPY.upload}
          </Button>
          <Button variant="ghost" icon="rollback" loading={pending === "reset"} disabledReason={resetReason} onClick={reset}>
            {SKIN_COPY.reset}
          </Button>
        </div>
        <Appear>
          {failure !== null && (
            <Callout
              key="failure"
              tone="danger"
              announce
              fullText
              action={
                <Button variant="ghost" size="sm" icon="copy" onClick={() => void copyText(errorDetail(failure.error))}>
                  {SKIN_COPY.copyError}
                </Button>
              }
            >
              <span className={styles.failureTitle}>{failure.title}</span>
              <span className={styles.failureDetail}>{describeError(failure.error)}</span>
            </Callout>
          )}
        </Appear>
        <CapeSection state={cape} />
      </div>
    </Modal>
  );
}
