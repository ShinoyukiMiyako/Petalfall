import type { GalleryEntry } from "../../dev/gallery-types";
import { GalleryRow } from "../../dev/GalleryKit";
import { BloomStage, type BloomLevel } from "./BloomStage";

const LEVELS: BloomLevel[] = [1, 2, 3, 4];

export const gallery: GalleryEntry = {
  title: "BloomStage",
  group: "美术件",
  order: 2,
  render: () => (
    <>
      {[2, 3, 1].map((cell) => (
        <GalleryRow key={cell} label={`1 到 4 档 · 格宽 ${cell}`}>
          {LEVELS.map((level) => (
            <BloomStage key={level} level={level} cell={cell} />
          ))}
        </GalleryRow>
      ))}
    </>
  ),
};
