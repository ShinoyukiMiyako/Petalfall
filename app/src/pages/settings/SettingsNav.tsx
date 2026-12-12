// 设置分区导航：图标底座 + 名称 + 一行说明；选中项背后一块胶囊在项间滑动。
// 「关于」的说明写当前版本，有没看过的新版本或已下好的更新时改写新版本号并挂提示点；已下好的是切换包时
// 不写「有新版本」（它比当前旧），改写等待切换到哪个通道。
//
// 胶囊只有一块，常驻在导航里，换分区时沿 settle 弹簧滑到新选中项，位移交给合成线程（lib/slide）。
// 不用 layoutId 在各项之间传递：旧项里那一块卸载时 framer-motion 当场量一次布局，而那一刻旧分区面板已经拿掉、
// 新面板还没插上，页面变矮，滚动位置被夹回顶部。

import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "../../art/Icon";
import { SETTINGS_SECTION_LABEL } from "../../copy/flows";
import { pluginsAvailable } from "../../domain/plugins";
import { buildInfo } from "../../lib/app-info";
import { fade } from "../../lib/motion";
import { playTween, Slide } from "../../lib/slide";
import { useLauncherSelector } from "../../state/launcher";
import { SETTINGS_SECTIONS, type SettingsSection } from "../../state/route";
import { Badge } from "../../ui/Badge";
import { Card } from "../../ui/Card";
import { aboutHint, aboutNavLabel, aboutSwitchHint, aboutUpdateHint, SECTION_META, SETTINGS_NAV_LABEL, UPDATE_DOT_LABEL } from "./copy";
import { phaseUpdate, showsUpdateDot, type UpdateInfo, type UpdaterState } from "../../state/updater/machine";
import { useUpdaterSelector } from "../../state/updater/useUpdater";
import s from "./settings.module.css";

/** 导航项上标着它是哪个分区，胶囊据此找到要滑去的那一项。 */
const SECTION_ATTR = "data-section";

/** 版本号读到之前占着说明行的不换行空格：行高照常撑开，读屏不念。 */
const HINT_PLACEHOLDER = " ";

/** 阶段里带着的版本号；没有版本的阶段为 null。 */
function phaseVersion(state: UpdaterState): string | null {
  const update = phaseUpdate(state.phase);
  return update === null ? null : update.version;
}

/** 阶段里带着的切换目标所属的通道；阶段里的版本不是切换目标时为 null。 */
function phaseSwitchTarget(state: UpdaterState): UpdateInfo["channel"] | null {
  const update = phaseUpdate(state.phase);
  return update !== null && update.switch ? update.channel : null;
}

const currentVersionOf = (state: UpdaterState): string | null => state.currentVersion;

/** dotLabel：提示点亮着时读屏在「关于」之后念的那半句。 */
function useAboutHint(): { text: string; accent: boolean; dot: boolean; dotLabel: string } {
  const loaded = useLauncherSelector((s) => s.settings !== null);
  const skipped = useLauncherSelector((s) => (s.settings === null ? null : s.settings.skippedUpdateVersion));
  // 只取说明行与提示点要的几样：下载更新时每条进度事件都换一次状态，这些都不变，这一项就不跟着重渲染
  const dot = useUpdaterSelector((state) => loaded && showsUpdateDot(state, skipped));
  const version = useUpdaterSelector(phaseVersion);
  const switchTarget = useUpdaterSelector(phaseSwitchTarget);
  const currentVersion = useUpdaterSelector(currentVersionOf);
  // 切换目标只在下好之后亮点，点亮着又带切换目标就是已下好的切换包
  if (dot && switchTarget !== null) {
    const hint = aboutSwitchHint(switchTarget);
    return { text: hint, accent: true, dot, dotLabel: hint };
  }
  if (dot && version !== null) return { text: aboutUpdateHint(version), accent: true, dot, dotLabel: UPDATE_DOT_LABEL };
  if (currentVersion === null) return { text: "", accent: false, dot, dotLabel: UPDATE_DOT_LABEL };
  return { text: aboutHint(currentVersion), accent: false, dot, dotLabel: UPDATE_DOT_LABEL };
}

/**
 * 「关于」的说明行。版本号还没读到时也占着这一行，读到后原位淡入：导航项与导航卡的高度不随之变化。
 * 挂载时就有版本号的跟着页面入场，不单独淡入。
 */
function AboutHint({ text, accent }: { text: string; accent: boolean }) {
  const [waited, setWaited] = useState(text === "");
  if (text === "" && !waited) setWaited(true);
  if (text === "") {
    return (
      <span className={s.navHint} aria-hidden="true">
        {HINT_PLACEHOLDER}
      </span>
    );
  }
  return (
    <motion.span className={s.navHint} data-tone={accent ? "accent" : undefined} initial={waited ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
      {text}
    </motion.span>
  );
}

interface NavButtonProps {
  id: SettingsSection;
  on: boolean;
  onSelect: (section: SettingsSection) => void;
  ariaLabel?: string;
  hint: ReactNode;
  trailing?: ReactNode;
}

function NavButton({ id, on, onSelect, ariaLabel, hint, trailing }: NavButtonProps) {
  return (
    <button
      type="button"
      className={s.navItem}
      {...{ [SECTION_ATTR]: id }}
      aria-current={on ? "page" : undefined}
      aria-label={ariaLabel}
      data-on={on || undefined}
      onClick={() => {
        if (!on) onSelect(id);
      }}
    >
      <span className={s.navIcon}>
        <Icon name={SECTION_META[id].icon} size={16} />
      </span>
      <span className={s.navText}>
        <span className={s.navLabel}>{SETTINGS_SECTION_LABEL[id]}</span>
        {hint}
      </span>
      {trailing}
    </button>
  );
}

/** 「关于」单独订阅更新状态，别的导航项不受它牵连；它自己也只在说明行或提示点变了时重渲染，不跟着下载进度。 */
function AboutButton({ on, onSelect }: { on: boolean; onSelect: (section: SettingsSection) => void }) {
  const about = useAboutHint();
  const label = SETTINGS_SECTION_LABEL.about;
  return (
    <NavButton
      id="about"
      on={on}
      onSelect={onSelect}
      ariaLabel={about.dot ? aboutNavLabel(label, about.dotLabel) : undefined}
      hint={<AboutHint text={about.text} accent={about.accent} />}
      trailing={
        // 提示点自己弹入；包一层才有退场。挂载时就在的点跟着页面入场，不单独弹
        <AnimatePresence initial={false} mode="popLayout">
          {about.dot && <Badge key="dot" tone="accent" className={s.navDot} />}
        </AnimatePresence>
      }
    />
  );
}

export function SettingsNav({ section, onSelect }: { section: SettingsSection; onSelect: (section: SettingsSection) => void }) {
  const navRef = useRef<HTMLElement>(null);
  const pillRef = useRef<HTMLSpanElement>(null);
  const slide = useRef<Slide | null>(null);
  // 胶囊上一次摆在哪个分区：停在同一分区上切换减少动画也会重跑摆放，那时胶囊没换位置
  const placedAt = useRef<SettingsSection | null>(null);
  const fadeIn = useRef<Animation | null>(null);
  const reduced = useReducedMotionConfig() === true;
  // 不含插件系统的构建（测试版、正式版）不列「插件」
  const sections = SETTINGS_SECTIONS.filter((id) => id !== "plugins" || pluginsAvailable(buildInfo()));

  useLayoutEffect(() => {
    const nav = navRef.current;
    const pill = pillRef.current;
    if (nav === null || pill === null) throw new Error("分区导航没有挂上");
    const item = nav.querySelector<HTMLElement>(`[${SECTION_ATTR}="${section}"]`);
    if (item === null) throw new Error(`分区导航里没有「${section}」这一项`);
    const top = item.offsetTop;
    const height = item.offsetHeight;
    pill.style.height = `${height}px`;
    // 第一次是摆放：直接出现在选中项上，跟着页面入场
    const placing = slide.current === null;
    const moved = placedAt.current !== section;
    placedAt.current = section;
    if (slide.current === null) slide.current = new Slide(pill, "settle");
    if (placing || reduced) slide.current.jump(0, top);
    else slide.current.to(0, top);
    // 减少动画时不滑：一步换到新选中项上，在那里从透明淡入，与分段控件、标签条、侧栏的减少动画一样。
    // 上一段淡入还没播完就换了分区时先停掉它，新的一段从透明起。运行环境没有 Web Animations（组件测试的 jsdom）时直接出现
    if (reduced && !placing && moved && typeof pill.animate === "function") {
      fadeIn.current?.cancel();
      fadeIn.current = playTween(pill, [{ opacity: 0 }, { opacity: 1 }], fade.in);
    }
  }, [section, reduced]);

  return (
    <Card padding="none" className={s.navCard}>
      <nav ref={navRef} className={s.nav} aria-label={SETTINGS_NAV_LABEL}>
        <span ref={pillRef} className={s.navPill} aria-hidden="true" />
        {sections.map((id) =>
          id === "about" ? (
            <AboutButton key={id} on={id === section} onSelect={onSelect} />
          ) : (
            <NavButton key={id} id={id} on={id === section} onSelect={onSelect} hint={<span className={s.navHint}>{SECTION_META[id].hint}</span>} />
          ),
        )}
      </nav>
    </Card>
  );
}
