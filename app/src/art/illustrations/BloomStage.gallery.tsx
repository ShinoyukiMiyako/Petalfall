import type { GalleryEntry } from "../../dev/gallery-types";
import { GalleryRow } from "../../dev/GalleryKit";
import { useAppearance } from "../../state/appearance";
import { BloomStage, type BloomLevel } from "./BloomStage";

const LEVELS: BloomLevel[] = [1, 2, 3, 4];

// 跟着陈列页当前的明暗画：夜樱的枝色只该落在夜樱的底上看
function Demo() {
  const { resolvedMode } = useAppearance();
  return (
    <>
      {[2, 3, 1].map((cell) => (
        <GalleryRow key={cell} label={`1 到 4 档 · 格宽 ${cell}`}>
          {LEVELS.map((level) => (
            <BloomStage key={level} level={level} mode={resolvedMode} cell={cell} />
          ))}
        </GalleryRow>
      ))}
    </>
  );
}

export const gallery: GalleryEntry = {
  title: "BloomStage",
  group: "美术件",
  order: 2,
  render: () => <Demo />,
};
