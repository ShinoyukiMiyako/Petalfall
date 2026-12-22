import s from "./home.module.css";

/**
 * 问候卡统计区里随宽度换写法的一段文字：两种写法都在，样式表按这一块的宽度只显示其中一种，读屏也只读到显示的那一种。
 * 两种写法相同时只写一份。
 */
export function FitText({ full, short }: { full: string; short: string }) {
  if (full === short) return <>{full}</>;
  return (
    <>
      <span className={s.fitFull}>{full}</span>
      <span className={s.fitShort}>{short}</span>
    </>
  );
}
