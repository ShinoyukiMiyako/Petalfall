// 勾选要带走的存档：列出名称、最近游玩与大小，可全选。导入存档、把存档复制到别的实例都用它，
// 从共用的 .minecraft/saves 拆到实例自己的 saves 时也用它。
// 只管勾选：列哪些、默认勾哪些、勾好之后做什么都由调用方决定。key 是调用方认得的标识（存档文件夹名，或压缩包里的位置）。

import { formatBytes, formatRelativeLabel } from "../../../domain/format";
import { useNow } from "../../../state/launcher";
import { Checkbox, type CheckState } from "../../../ui/Checkbox";
import { WORLD_PICKER_COPY as COPY } from "./copy";
import styles from "./WorldPicker.module.css";

export interface WorldPickerItem {
  key: string;
  name: string;
  sizeBytes: number;
  /** 最近游玩时刻（毫秒时间戳）；没进过为 null。 */
  lastPlayed: number | null;
}

export interface WorldPickerProps {
  items: readonly WorldPickerItem[];
  picked: ReadonlySet<string>;
  onChange(next: ReadonlySet<string>): void;
}

export function WorldPicker({ items, picked, onChange }: WorldPickerProps) {
  const now = useNow(30_000);
  const count = items.filter((item) => picked.has(item.key)).length;
  const all: CheckState = count === 0 ? false : count === items.length ? true : "mixed";

  const toggle = (key: string) => {
    const next = new Set(picked);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    onChange(next);
  };

  return (
    <div className={styles.root}>
      <div className={styles.head}>
        <Checkbox checked={all} onChange={() => onChange(all === true ? new Set() : new Set(items.map((item) => item.key)))} label={COPY.selectAll} />
        <span className={styles.count}>{COPY.picked(count, items.length)}</span>
      </div>
      <ul className={styles.list} aria-label={COPY.listLabel}>
        {items.map((item) => (
          <li key={item.key} className={styles.row}>
            <Checkbox checked={picked.has(item.key)} onChange={() => toggle(item.key)} ariaLabel={COPY.pick(item.name)} />
            <span className={styles.main}>
              <span className={styles.name}>{item.name}</span>
              <span className={styles.sub}>{item.lastPlayed === null ? COPY.neverPlayed : COPY.lastPlayed(formatRelativeLabel(item.lastPlayed, now))}</span>
            </span>
            <span className={styles.size}>{formatBytes(item.sizeBytes)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
