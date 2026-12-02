// 中文查询的说明条：结果上方说明这次的中文关键词实际按什么搜的，可以改按其他候选或按原文重搜。

import type { ZhCandidate, ZhChoice, ZhQuery } from "../../state/queries/discover";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { ZH_COPY } from "./copy";
import { pickChoice } from "./model";
import styles from "./ZhQueryBar.module.css";

export interface ZhQueryBarProps {
  zh: ZhQuery;
  onChoose: (choice: ZhChoice) => void;
}

const nameOf = (c: ZhCandidate) => ZH_COPY.nameWithEn(c.zh, c.en);

/** 说明条的身份：处理方式或实际按的候选变了就是另一条，在 Appear 里新旧交叉淡化。 */
export function zhQueryKey(zh: ZhQuery): string {
  return JSON.stringify(["zh", zh.input, zh.outcome, zh.used === null ? null : [zh.used.kind, zh.used.mcmod_id]]);
}

export function ZhQueryBar({ zh, onChoose }: ZhQueryBarProps) {
  if (zh.outcome === "no_match") return <Callout tone="info">{ZH_COPY.noMatch}</Callout>;

  let headline: string;
  if (zh.outcome === "raw") {
    headline = ZH_COPY.searchedRaw;
  } else {
    if (zh.used === null) throw new Error(`中文查询按候选改写（${zh.outcome}），却没有给出按的是哪个候选`);
    headline = ZH_COPY.searchedAs(nameOf(zh.used));
  }

  return (
    <Callout
      tone="info"
      icon="search"
      fullText
      action={
        zh.outcome === "raw" ? undefined : (
          <Button size="sm" variant="ghost" onClick={() => onChoose("raw")}>
            {ZH_COPY.searchRaw}
          </Button>
        )
      }
    >
      <div className={styles.body}>
        <span>{headline}</span>
        {zh.others.length > 0 && (
          <div className={styles.others} role="group" aria-label={ZH_COPY.others}>
            <span className={styles.othersLabel}>{ZH_COPY.others}</span>
            {zh.others.map((c) => (
              // 按钮上只写名字，前面已有「其他候选」；读屏读完整的动作
              <Button key={`${c.kind}:${c.mcmod_id}`} size="sm" variant="ghost" aria-label={ZH_COPY.pick(nameOf(c))} onClick={() => onChoose(pickChoice(c))}>
                {nameOf(c)}
              </Button>
            ))}
          </div>
        )}
      </div>
    </Callout>
  );
}
