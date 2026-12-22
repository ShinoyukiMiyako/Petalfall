// 卡头右侧的「未保存」标签：要点保存才写入的卡片改出未保存的内容时弹出，保存或放弃后淡出。
// 放在 CardHeader 的操作区；标签比卡头矮，出入不改卡头的高。

import { AnimatePresence, motion, useReducedMotionConfig } from "framer-motion";
import { popMark } from "../lib/motion";
import { Tag } from "./Tag";

export interface UnsavedMarkProps {
  /** 有没有未保存的内容。标签自己管出入，调用方常驻挂着它。 */
  dirty: boolean;
  label: string;
}

export function UnsavedMark({ dirty, label }: UnsavedMarkProps) {
  const reduced = useReducedMotionConfig() === true;
  return (
    <AnimatePresence>
      {dirty && (
        <motion.span key="unsaved" {...(reduced ? popMark.reduced : popMark.tag)}>
          <Tag tone="warn" size="sm">
            {label}
          </Tag>
        </motion.span>
      )}
    </AnimatePresence>
  );
}
