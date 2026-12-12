// 第一步页头的界面语言下拉：各语言用自称列出，选了就写配置并重新加载界面，向导随之从头以新语言画出来。
// 有下载任务或游戏在进行时不能重新加载（见 state/ui-reload），选的语言只记下，页头下面出现说明与「重新加载」按钮。

import { useState } from "react";
import { Icon } from "../../art/Icon";
import { LANGUAGE_OPTIONS } from "../../copy/settings";
import type { Settings } from "../../domain/adapt";
import { textLanguage } from "../../domain/ui-language";
import { activeLanguage } from "../../lib/i18n";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { reloadUi, uiReloadBlocker } from "../../state/ui-reload";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Select } from "../../ui/Select";
import { LANGUAGE_COPY } from "./copy";
import s from "./onboarding.module.css";

type Language = Settings["language"];

function languageName(language: Language): string {
  const option = LANGUAGE_OPTIONS.find((o) => o.value === language);
  if (option === undefined) throw new Error(`界面语言 ${language} 没有配名称`);
  return option.label;
}

export interface LanguagePickerProps {
  /** 可选的语言，两种及以上。 */
  languages: readonly Language[];
  disabled: boolean;
  /** 自己淡入：配置晚到、页头已经画出来之后才挂上时用。 */
  enter: boolean;
}

export function LanguagePicker({ languages, disabled, enter }: LanguagePickerProps) {
  const settings = useLauncherSelector((state) => state.settings);
  const blocker = useLauncherSelector(uiReloadBlocker);
  const actions = useLauncherActions();
  const run = useRunner();
  const [draft, setDraft] = useState<Language | null>(null);
  // 选的时候不能重新加载：说明留到按下「重新加载」或改回现在的语言为止
  const [held, setHeld] = useState(false);
  if (settings === null) throw new Error("语言下拉要在配置读到之后渲染");
  const shown = textLanguage(draft === null ? settings.language : draft);

  const change = async (next: Language) => {
    setDraft(next);
    const saved = await run(() => actions.updateSettings({ language: next }), LANGUAGE_COPY.saveFailed);
    setDraft(null);
    if (!saved.ok || next === activeLanguage()) return;
    if (blocker === null) reloadUi();
    else setHeld(true);
  };

  return (
    <>
      <Appear initial={enter} itemClassName={s.language}>
        <span key="language" className={s.languageField}>
          <Icon name="globe" size={16} />
          <Select<Language>
            size="sm"
            reserveWidth
            ariaLabel={LANGUAGE_COPY.label}
            value={shown}
            disabled={disabled || draft !== null}
            onChange={(next) => void change(next)}
            options={languages.map((language) => ({ value: language, label: languageName(language) }))}
          />
        </span>
      </Appear>
      <Appear>
        {held && shown !== activeLanguage() && (
          <div key="pending" className={s.languagePending} role="status">
            <span>{LANGUAGE_COPY.pending}</span>
            <Button size="sm" variant="ghost" disabledReason={blocker === null ? undefined : LANGUAGE_COPY.blocked[blocker]} onClick={reloadUi}>
              {LANGUAGE_COPY.reload}
            </Button>
          </div>
        )}
      </Appear>
    </>
  );
}
