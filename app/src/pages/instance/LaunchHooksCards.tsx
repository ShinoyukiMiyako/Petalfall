// 实例设置里的「启动前后执行的命令」与「环境变量」两张卡。两者都是自由文本，与 JVM 参数一样留显式的保存：
// 写到一半的命令不该被存下来，更不该在下一次启动时被执行。
// 两张卡读写同一份文件、各自只提交自己那几项；一张保存后整份重读，另一张没保存的草稿不能被冲掉，所以草稿只跟着自己那几项的值换。

import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { useState, type KeyboardEvent } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import { commandValue, envText, parseEnvText, type EnvProblem } from "../../domain/launch-hooks";
import type { LoadingView } from "../../lib/loading-gate";
import { popMark } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import type { LaunchHooksDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { Checkbox } from "../../ui/Checkbox";
import { Field } from "../../ui/Field";
import { Loadable } from "../../ui/Loadable";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Textarea } from "../../ui/Textarea";
import { TextInput } from "../../ui/TextInput";
import { LAUNCH_HOOKS_COPY, SETTINGS_COPY } from "./copy";
import shared from "./instance.module.css";
import styles from "./LaunchHooksCards.module.css";
import { ModuleError } from "./parts";

interface LaunchHooksCardsProps {
  id: string;
  hooks: ResourceResult<LaunchHooksDto>;
  /** 此刻写不了实例设置的原因，与其他设置卡同一把锁；能写为 undefined。 */
  locked: string | undefined;
  view: LoadingView;
}

export function LaunchHooksCards({ id, hooks, locked, view }: LaunchHooksCardsProps) {
  if (hooks.status === "error") {
    return (
      <Card padding="lg" className={shared.settingsWide}>
        <ModuleError title={LAUNCH_HOOKS_COPY.loadError} error={hooks.error} onRetry={hooks.reload} />
      </Card>
    );
  }
  const saved = hooks.status === "ready" ? hooks.data : null;
  return (
    <>
      <CommandsCard id={id} saved={saved} locked={locked} view={view} />
      <EnvCard id={id} saved={saved} locked={locked} view={view} />
    </>
  );
}

/** 卡头右侧的「未保存」标签：改出未保存的内容时弹出，保存或放弃后淡出。 */
function UnsavedMark({ dirty }: { dirty: boolean }) {
  const reduced = useReducedMotionConfig() === true;
  return (
    <AnimatePresence>
      {dirty && (
        <motion.span key="unsaved" {...(reduced ? popMark.reduced : popMark.tag)}>
          <Tag tone="warn" size="sm">
            {SETTINGS_COPY.unsaved}
          </Tag>
        </motion.span>
      )}
    </AnimatePresence>
  );
}

/** 草稿跟着磁盘上的值走：读到、保存回来时以磁盘为准。base 是按值比较的键，只含这张卡自己的几项。 */
function useDraft<T>(base: string | null, make: () => T | null): [T | null, (next: T) => void] {
  const [draft, setDraft] = useState(make);
  const [draftBase, setDraftBase] = useState(base);
  if (base !== draftBase) {
    setDraftBase(base);
    setDraft(make());
  }
  return [draft, setDraft];
}

interface CommandDraft {
  pre: string;
  wait: boolean;
  post: string;
}

function commandDraft(saved: LaunchHooksDto): CommandDraft {
  return { pre: saved.pre_launch === null ? "" : saved.pre_launch, wait: saved.wait_pre_launch, post: saved.post_exit === null ? "" : saved.post_exit };
}

function CommandsCard({ id, saved, locked, view }: { id: string; saved: LaunchHooksDto | null; locked: string | undefined; view: LoadingView }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const base = saved === null ? null : JSON.stringify([saved.pre_launch, saved.wait_pre_launch, saved.post_exit]);
  const [draft, setDraft] = useDraft(base, () => (saved === null ? null : commandDraft(saved)));
  const [saving, setSaving] = useState(false);
  const dirty =
    draft !== null &&
    saved !== null &&
    (commandValue(draft.pre) !== saved.pre_launch || draft.wait !== saved.wait_pre_launch || commandValue(draft.post) !== saved.post_exit);

  const save = () => {
    // 输入框里按 Enter 也走这里：锁住时与保存按钮一样不动作
    if (draft === null || !dirty || saving || locked !== undefined) return;
    setSaving(true);
    const patch = { pre_launch: commandValue(draft.pre), wait_pre_launch: draft.wait, post_exit: commandValue(draft.post) };
    void run(() => actions.updateLaunchHooks(id, patch), ACTION_ERROR.instanceSettings).then((result) => {
      setSaving(false);
      if (result.ok) actions.toast("success", LAUNCH_HOOKS_COPY.commandsSaved, LAUNCH_HOOKS_COPY.commandsSavedBody);
    });
  };

  return (
    <Card padding="lg">
      <CardHeader icon="zap" title={LAUNCH_HOOKS_COPY.commandsTitle} subtitle={LAUNCH_HOOKS_COPY.commandsSubtitle} actions={<UnsavedMark dirty={dirty} />} />
      <Loadable view={view} skeleton={<CommandsSkeleton />}>
        {() => {
          if (draft === null || saved === null) throw new Error("命令卡：读到启动前后命令的那一次渲染里草稿必定已就位");
          return (
            <div className={shared.cardBody}>
              {/* 常驻、不随内容出没：命令一旦粘进来就会在下次启动时执行，提醒要在粘之前看到 */}
              <Callout tone="warn" icon="shield">
                {LAUNCH_HOOKS_COPY.scamWarning}
              </Callout>
              <div className={styles.command}>
                <Field label={LAUNCH_HOOKS_COPY.preLaunch}>
                  <TextInput
                    value={draft.pre}
                    onChange={(pre) => setDraft({ ...draft, pre })}
                    onEnter={save}
                    placeholder={LAUNCH_HOOKS_COPY.preLaunchPlaceholder}
                    spellCheck={false}
                    className={styles.mono}
                  />
                </Field>
                <div className={styles.option}>
                  <Checkbox checked={draft.wait} onChange={(wait) => setDraft({ ...draft, wait })} label={LAUNCH_HOOKS_COPY.waitPreLaunch} />
                  <span className={shared.hint}>{LAUNCH_HOOKS_COPY.waitPreLaunchNote}</span>
                </div>
              </div>
              <Field label={LAUNCH_HOOKS_COPY.postExit} hint={LAUNCH_HOOKS_COPY.postExitHint}>
                <TextInput
                  value={draft.post}
                  onChange={(post) => setDraft({ ...draft, post })}
                  onEnter={save}
                  placeholder={LAUNCH_HOOKS_COPY.postExitPlaceholder}
                  spellCheck={false}
                  className={styles.mono}
                />
              </Field>
              <div className={styles.notes}>
                <p className={shared.hint}>{LAUNCH_HOOKS_COPY.variablesNote}</p>
                <p className={shared.hint}>{LAUNCH_HOOKS_COPY.notCarried}</p>
              </div>
              <div className={shared.actionsRow}>
                <span className={shared.hint}>{LAUNCH_HOOKS_COPY.enterHint}</span>
                <Button variant="ghost" size="sm" disabled={!dirty} onClick={() => setDraft(commandDraft(saved))}>
                  {SETTINGS_COPY.restore}
                </Button>
                <Button size="sm" icon="check" disabled={!dirty} disabledReason={locked} loading={saving} onClick={save}>
                  {LAUNCH_HOOKS_COPY.saveCommands}
                </Button>
              </div>
            </div>
          );
        }}
      </Loadable>
    </Card>
  );
}

function envProblemText(problem: EnvProblem): string {
  switch (problem.kind) {
    case "no_equals":
      return LAUNCH_HOOKS_COPY.envNoEquals(problem.line);
    case "bad_name":
      return LAUNCH_HOOKS_COPY.envBadName(problem.line, problem.name);
    case "reserved":
      return LAUNCH_HOOKS_COPY.envReserved(problem.line, problem.name);
    case "duplicate":
      return LAUNCH_HOOKS_COPY.envDuplicate(problem.line, problem.name);
  }
}

function EnvCard({ id, saved, locked, view }: { id: string; saved: LaunchHooksDto | null; locked: string | undefined; view: LoadingView }) {
  const actions = useLauncherActions();
  const run = useRunner();
  // 问题提示出入时，下面的说明与操作行从旧位置滑过去
  const tail = useReflow<HTMLDivElement>();
  const base = saved === null ? null : envText(saved.env);
  const [draft, setDraft] = useDraft(base, () => base);
  const [saving, setSaving] = useState(false);
  const parsed = draft === null ? null : parseEnvText(draft);
  // 有问题的草稿必定与盘上不同（盘上的总是合法的）；没问题时按条目比，只差空白、空行不算改动
  const dirty = parsed !== null && base !== null && (parsed.vars === null || envText(parsed.vars) !== base);

  const save = () => {
    // Ctrl + Enter 也走这里：锁住时、有问题时与保存按钮一样不动作
    if (parsed === null || parsed.vars === null || !dirty || saving || locked !== undefined) return;
    const env = parsed.vars;
    setSaving(true);
    void run(() => actions.updateLaunchHooks(id, { env }), ACTION_ERROR.instanceSettings).then((result) => {
      setSaving(false);
      if (result.ok) actions.toast("success", LAUNCH_HOOKS_COPY.envSaved, LAUNCH_HOOKS_COPY.envSavedBody);
    });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Enter" && event.ctrlKey) {
      event.preventDefault();
      save();
    }
  };

  return (
    <Card padding="lg">
      <CardHeader icon="sliders" title={LAUNCH_HOOKS_COPY.envTitle} subtitle={LAUNCH_HOOKS_COPY.envSubtitle} actions={<UnsavedMark dirty={dirty} />} />
      <Loadable view={view} skeleton={<EnvSkeleton />}>
        {() => {
          if (draft === null || parsed === null || base === null) throw new Error("环境变量卡：读到启动前后命令的那一次渲染里草稿必定已就位");
          const problem = parsed.problem;
          return (
            <div className={shared.cardBody}>
              <Textarea
                mono
                rows={4}
                value={draft}
                onChange={setDraft}
                placeholder={LAUNCH_HOOKS_COPY.envPlaceholder}
                aria-label={LAUNCH_HOOKS_COPY.envInput}
                invalid={problem !== null}
                onKeyDown={onKeyDown}
              />
              <div ref={tail} className={shared.cardBody}>
                {/* 随输入出没：淡入落位、淡出并立即让出位置，操作行滑过去，正盯着的保存按钮不一帧跳走 */}
                <Appear>
                  {problem !== null && (
                    <Callout key="problem" tone="danger">
                      {envProblemText(problem)}
                    </Callout>
                  )}
                </Appear>
                <div className={styles.notes}>
                  <p className={shared.hint}>{LAUNCH_HOOKS_COPY.envHint}</p>
                  <p className={shared.hint}>{LAUNCH_HOOKS_COPY.notCarried}</p>
                </div>
                <div className={shared.actionsRow}>
                  <span className={shared.hint}>{SETTINGS_COPY.saveHint}</span>
                  <Button variant="ghost" size="sm" disabled={!dirty} onClick={() => setDraft(base)}>
                    {SETTINGS_COPY.restore}
                  </Button>
                  <Button size="sm" icon="check" disabled={!dirty || problem !== null} disabledReason={locked} loading={saving} onClick={save}>
                    {LAUNCH_HOOKS_COPY.saveEnv}
                  </Button>
                </div>
              </div>
            </div>
          );
        }}
      </Loadable>
    </Card>
  );
}

// ---------------------------------------------------------------- 骨架
// 照真实内容的结构画：提醒块、两个带标签的输入框、说明与操作行；控件按真实控件的高占位。

/** 中号输入框与文本框单行的高。 */
const INPUT_HEIGHT = 36;
/** 小号按钮的高。 */
const BUTTON_HEIGHT = 30;
/** 常驻提醒块：上下内边距、描边加两行字。 */
const WARNING_HEIGHT = 62;
/** 环境变量框四行等宽字的高。 */
const ENV_TEXTAREA_HEIGHT = 102;

function ActionsSkeleton() {
  return (
    <div className={shared.actionsRow}>
      <span className={shared.hint}>
        <Skeleton shape="text" width={96} />
      </span>
      <Skeleton shape="block" width={56} height={BUTTON_HEIGHT} radius="sm" />
      <Skeleton shape="block" width={96} height={BUTTON_HEIGHT} radius="sm" />
    </div>
  );
}

function CommandsSkeleton() {
  return (
    <div className={shared.cardBody}>
      <Skeleton shape="block" width="100%" height={WARNING_HEIGHT} radius="sm" />
      <div className={styles.command}>
        <Skeleton shape="text" width={80} />
        <Skeleton shape="block" width="100%" height={INPUT_HEIGHT} radius="sm" />
        <Skeleton shape="text" lines={2} />
      </div>
      <div className={styles.command}>
        <Skeleton shape="text" width={80} />
        <Skeleton shape="block" width="100%" height={INPUT_HEIGHT} radius="sm" />
        <Skeleton shape="text" lines={2} />
      </div>
      <Skeleton shape="text" lines={2} />
      <ActionsSkeleton />
    </div>
  );
}

function EnvSkeleton() {
  return (
    <div className={shared.cardBody}>
      <Skeleton shape="block" width="100%" height={ENV_TEXTAREA_HEIGHT} radius="sm" />
      <Skeleton shape="text" lines={2} />
      <ActionsSkeleton />
    </div>
  );
}
