import { useState } from "react";
import type { GalleryEntry } from "../dev/gallery-types";
import { GalleryRow } from "../dev/GalleryKit";
import { ModeCards, type ModeOption, type PreviewAccent, type PreviewMode } from "./ModeCards";

const OPTIONS: readonly ModeOption[] = [
  { value: "day", label: "日樱", desc: "浅粉白底，适合白天" },
  { value: "night", label: "夜樱", desc: "深紫灰底与紫水晶点缀" },
  { value: "system", label: "跟随系统", desc: "随 Windows 的浅色、深色模式切换" },
];

const ACCENTS: readonly PreviewAccent[] = ["sakura", "amethyst", "moss"];

/**
 * 陈列里只切这一组卡片的选中项，不改整页外观：各张预览始终画各自明暗的真实样子。
 * 花枝框尺寸固定，卡片宽窄不同时露出的部分不同，所以另摆一档宽的对照。
 */
function Demo({ accent, width = 460, compact }: { accent: PreviewAccent; width?: number; compact?: boolean }) {
  const [mode, setMode] = useState<PreviewMode>("day");
  return (
    <div style={{ width }}>
      <ModeCards compact={compact} value={mode} accent={accent} options={OPTIONS} onChange={setMode} ariaLabel="明暗" />
    </div>
  );
}

export const gallery: GalleryEntry = {
  title: "ModeCards",
  group: "表单",
  order: 30,
  render: () => (
    <>
      {ACCENTS.map((accent) => (
        <GalleryRow key={accent} label={`强调色 ${accent}`}>
          <Demo accent={accent} />
        </GalleryRow>
      ))}
      <GalleryRow label="强调色 sakura · 宽 680">
        <Demo accent="sakura" width={680} />
      </GalleryRow>
      <GalleryRow label="紧凑档 · 宽 526">
        <Demo accent="sakura" width={526} compact />
      </GalleryRow>
    </>
  ),
};
