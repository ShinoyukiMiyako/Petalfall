// 明暗单选卡：迷你预览 + 图标 + 名称 + 说明 + 单选圆，有几个选项就一行几等分。设置的外观分区与首次启动向导的外观步骤共用。
//
// 迷你预览画这套外观自己的一小幅：底色、右上角伸进来的花枝、左下两条文字线与一枚强调色胶囊，不画缩小的应用界面：
// 卡片只有一百来像素宽，缩小的界面只剩一堆细碎色块；认出是哪一套靠的是底色与强调色，预览只留这两样加一点插画。
// 颜色取外观预览令牌（--sk-preview-*，与当前主题无关的静态色值），不在子树上重设 data-sk-mode / data-sk-accent
// （主题令牌只在 <html> 上切换，子树重设会让派生令牌失效）。花枝用插画自己的固定调色板，各幅共用同一尺寸、同一张位图。
// 预览里的强调色跟着当前选中的强调色走：同一强调色在日樱、夜樱下取值不同，各张卡各画各的。
// 跟随系统没有自己的一套颜色：日樱、夜樱两幅左右并排，每半各带花枝与胶囊，单看一半也认得出是哪一套。
// 卡片本身的边框、选中描边与焦点环属于控件，跟随当前主题。

import { Icon, type IconName } from "../art/Icon";
import { BlossomBranch } from "../art/illustrations/BlossomBranch";
import styles from "./ModeCards.module.css";
import { useRovingGroup } from "./roving";

/** 与领域模型的明暗、强调色取值同形（测试钉住）；组件库不依赖领域类型，所以在这里声明一份。 */
export type PreviewMode = "day" | "night" | "system";
export type PreviewAccent = "sakura" | "amethyst" | "moss";

export const MODE_ICON: Readonly<Record<PreviewMode, IconName>> = { day: "sun", night: "moon", system: "monitor" };

export interface ModeOption {
  value: PreviewMode;
  label: string;
  desc: string;
}

export interface ModeCardsProps {
  value: PreviewMode;
  /** 预览里画的强调色：当前选中的强调色。 */
  accent: PreviewAccent;
  options: readonly ModeOption[];
  onChange: (mode: PreviewMode) => void;
  /** 单选组的名称，即所在卡片的标题（「明暗」）。 */
  ariaLabel: string;
  /** 紧凑档：预览矮一档，不带说明。给首次启动向导这类高度有限、还要在同一屏放下别的选项的地方用。 */
  compact?: boolean;
}

/** 预览里花枝插画框的尺寸（CSS px）。只有这一档：跟随系统的两半与整幅共用，位图只画一次。 */
const PREVIEW_BRANCH = { width: 108, height: 72 } as const;

function MiniPreview({ mode, accent }: { mode: Exclude<PreviewMode, "system">; accent: PreviewAccent }) {
  return (
    <span className={styles.mini} data-mode={mode} data-tint={accent} aria-hidden="true">
      {/* 镜像后主枝从右缘伸进来 */}
      <BlossomBranch width={PREVIEW_BRANCH.width} height={PREVIEW_BRANCH.height} mirror className={styles.branch} />
      <span className={styles.copy}>
        <i />
        <i />
        <b data-accent="" />
      </span>
    </span>
  );
}

export function ModeCards({ value, accent, options, onChange, ariaLabel, compact = false }: ModeCardsProps) {
  if (new Set(options.map((o) => o.value)).size !== options.length) throw new Error("ModeCards 的选项里有重复的明暗");
  const roving = useRovingGroup(options, value, onChange, false);
  return (
    <div role="radiogroup" aria-label={ariaLabel} className={styles.modes} data-compact={compact || undefined} onKeyDown={roving.onKeyDown}>
      {options.map((option, i) => {
        const checked = option.value === value;
        return (
          <button
            key={option.value}
            ref={roving.register(i)}
            type="button"
            role="radio"
            aria-checked={checked}
            tabIndex={roving.tabIndexOf(i)}
            className={styles.card}
            onClick={() => {
              if (!checked) onChange(option.value);
            }}
          >
            {option.value === "system" ? (
              <span className={styles.split} aria-hidden="true">
                <MiniPreview mode="day" accent={accent} />
                <MiniPreview mode="night" accent={accent} />
              </span>
            ) : (
              <MiniPreview mode={option.value} accent={accent} />
            )}
            <span className={styles.label}>
              <Icon name={MODE_ICON[option.value]} size={16} />
              <span className={styles.text}>
                <span className={styles.name}>{option.label}</span>
                {!compact && <span className={styles.desc}>{option.desc}</span>}
              </span>
              <span className={styles.radio} />
            </span>
          </button>
        );
      })}
    </div>
  );
}
