// 滚动数字：数字变化时逐位上下滚动，供状态岛上的计时、百分比、速度使用。
//
// 结构：每个数字一个槽，连续的非数字字符合成一个槽（不滚，合在一起保住字距）。槽按从右往左对齐与上一个字符串对应。
// 槽是行内块，用 clip-path 裁到一行高；不用 overflow:hidden，是因为它会把行内块的基线挪到下边缘，与旁边文字错位。
import type { Bezier, Clock, RollingDigits, Value } from "./types";

/** 滚动数字用到的样式类名（CSS Modules 导出的实际类名）。 */
export interface DigitClasses {
  readonly digits: string;
  readonly dgSlot: string;
  readonly dgCell: string;
  readonly dgOld: string;
  readonly dgLeaving: string;
}

interface Pace {
  readonly ms: number;
  readonly ease: Bezier;
}

// 两档滚动。这串字隔了一阵才变（计时每秒一跳、速度隔一阵取一次样）用从容的一档，看得清旧字上去、新字上来；
// 变得密（进度一路涨）用短的一档，起步要快：低位已经直接换成新数，高位头几帧若还停在旧数，读起来就是倒退（29% 读成 20%）
const CALM: Pace = { ms: 280, ease: [0.45, 0, 0.55, 1] };
const QUICK: Pace = { ms: 200, ease: [0.16, 1, 0.3, 1] };
// 整串字距上次变化满这么久才算变得慢，用从容的一档
const CALM_GAP_MS = 400;
// 一位距上次变化不到这么久就直接换字：变得比滚动还快的位一直滚会常驻在两个数字各露一半的状态
const MIN_GAP_MS = 240;
const FADE_MS = 200;
const FADE_EASE: Bezier = [0.2, 0.8, 0.2, 1];

interface Token {
  readonly digit: boolean;
  text: string;
}

interface Roll {
  readonly value: Value;
  /** 正往上滚出的旧字。 */
  readonly old: HTMLSpanElement;
}

interface Slot {
  readonly el: HTMLSpanElement;
  readonly cell: HTMLSpanElement;
  roll: Roll | null;
  fade: Value | null;
  digit: boolean;
  text: string;
  changedAt: number;
}

interface Leaving {
  readonly el: HTMLSpanElement;
  readonly fade: Value;
}

const isDigit = (ch: string): boolean => ch >= "0" && ch <= "9";

// 拆成槽：数字各成一槽，连续非数字合成一槽
function tokenize(text: string): Token[] {
  const out: Token[] = [];
  for (const ch of text) {
    const last = out.length > 0 ? out[out.length - 1] : undefined;
    if (isDigit(ch)) out.push({ digit: true, text: ch });
    else if (last !== undefined && !last.digit) last.text += ch;
    else out.push({ digit: false, text: ch });
  }
  return out;
}

export function createDigits(clock: Clock, classes: DigitClasses, reduced: () => boolean): RollingDigits {
  const el = document.createElement("span");
  el.className = classes.digits;
  // 滚动中旧字与新字同时在节点里，读屏会念出两遍；读屏文字由外层另给
  el.setAttribute("aria-hidden", "true");
  let text = "";
  let textAt = clock.now(); // 整串字上次变化的时刻
  let slots: Slot[] = []; // 在文档流里的槽，从左到右
  let leaving: Leaving[] = []; // 淡出中的槽，已移出文档流

  function makeCell(cellText: string): HTMLSpanElement {
    const cell = document.createElement("span");
    cell.className = classes.dgCell;
    cell.textContent = cellText;
    return cell;
  }

  function newSlot(tok: Token, at: number): Slot {
    const slotEl = document.createElement("span");
    slotEl.className = classes.dgSlot;
    const cell = makeCell(tok.text);
    slotEl.appendChild(cell);
    return { el: slotEl, cell, roll: null, fade: null, digit: tok.digit, text: tok.text, changedAt: at };
  }

  // 旧字往上滚出、新字从下方滚进；oldText 为空串即新多出来的位
  function startRoll(slot: Slot, oldText: string, pace: Pace): void {
    const old = makeCell(oldText);
    old.classList.add(classes.dgOld);
    slot.el.appendChild(old);
    slot.roll = { value: clock.value(0).tween(1, pace.ms, pace.ease), old };
    old.style.transform = "translateY(0%)";
    slot.cell.style.transform = "translateY(100%)";
  }

  function stopRoll(slot: Slot): void {
    if (slot.roll === null) return;
    slot.roll.value.set(1);
    slot.roll.old.remove();
    slot.roll = null;
    slot.cell.style.transform = "";
  }

  function stopFade(slot: Slot): void {
    if (slot.fade === null) return;
    slot.fade.set(1);
    slot.fade = null;
    slot.el.style.opacity = "";
  }

  function render(): void {
    for (const slot of slots) {
      if (slot.roll !== null) {
        if (slot.roll.value.settled) stopRoll(slot);
        else {
          const p = slot.roll.value.get();
          slot.roll.old.style.transform = `translateY(${-p * 100}%)`;
          slot.cell.style.transform = `translateY(${(1 - p) * 100}%)`;
        }
      }
      if (slot.fade !== null) {
        if (slot.fade.settled) stopFade(slot);
        else slot.el.style.opacity = String(slot.fade.get());
      }
    }
    leaving = leaving.filter((item) => {
      if (item.fade.settled) {
        item.el.remove();
        return false;
      }
      item.el.style.opacity = String(item.fade.get());
      return true;
    });
  }

  const unsubscribe = clock.onFrame(render);

  return {
    el,
    set(next, opts) {
      if (typeof next !== "string") throw new TypeError(`滚动数字要的是字符串：${String(next)}`);
      const now = clock.now();
      const snap = opts?.snap === true || reduced() || text === "";
      // 已经到点、只是还没轮到 render 收掉的滚动先当作结束：否则这一位被当成还在滚，直接换字，旁边的位却从头滚
      for (const slot of slots) if (slot.roll !== null && slot.roll.value.settled) stopRoll(slot);
      // 字没变也要先收掉滚到一半的位：整行开始翻页时外面改传 snap，在滚的位得停在新字上跟着整行平移
      if (snap) {
        for (const item of leaving) item.el.remove();
        leaving = [];
        for (const slot of slots) {
          stopRoll(slot);
          stopFade(slot);
        }
      }
      if (next === text) return;
      const pace = now - textAt >= CALM_GAP_MS ? CALM : QUICK;
      text = next;
      textAt = now;
      const toks = tokenize(next);

      // 高位开滚时，这次变化里右边的低位也跟着滚（不管多久没变过）：低位直接换字、高位还没滚出来的帧
      // 会读成倒退的数（29% 进位读成 20%），两边同步滚则读到的只会在旧值与新值之间
      let carry = false;

      // 从右往左对齐：多出来的旧槽从左边退场，新多出来的槽从左边进场
      const extra = slots.length - toks.length;
      if (extra > 0) {
        for (const slot of slots.slice(0, extra)) {
          stopRoll(slot);
          if (snap) {
            slot.el.remove();
            continue;
          }
          slot.el.classList.add(classes.dgLeaving);
          const from = slot.fade !== null ? slot.fade.get() : 1;
          // 退场的高位与右边滚动的位同时长、同曲线到位，右边的位也一并滚：淡得慢或低位直接换字，10.0→9.9 会读成 10.9
          let fade: Value;
          if (slot.digit) {
            fade = clock.value(from).tween(0, pace.ms, pace.ease);
            carry = true;
          } else fade = clock.value(from).tween(0, FADE_MS, FADE_EASE);
          slot.fade = fade;
          leaving.push({ el: slot.el, fade });
        }
        slots = slots.slice(extra);
      } else if (extra < 0) {
        const added = toks.slice(0, -extra).map((tok) => newSlot(tok, now));
        const anchor = slots.length > 0 ? slots[0].el : null;
        for (const slot of added) {
          el.insertBefore(slot.el, anchor);
          if (snap) continue;
          if (slot.digit) {
            // 新多出的高位与别的位一样从下方滚进来，不淡入：淡入的头几帧几乎只剩低位，9% 之后读成 0%
            startRoll(slot, "", pace);
            carry = true;
          } else {
            slot.fade = clock.value(0).tween(1, FADE_MS, FADE_EASE);
            slot.el.style.opacity = "0";
          }
        }
        slots = added.concat(slots);
      }

      for (let i = 0; i < toks.length; i++) {
        const slot = slots[i];
        const tok = toks[i];
        if (slot.text === tok.text) continue;
        const canRoll = !snap && slot.digit && tok.digit && (carry || (slot.roll === null && now - slot.changedAt >= MIN_GAP_MS));
        stopRoll(slot);
        if (canRoll) {
          startRoll(slot, slot.text, pace);
          carry = true;
        }
        slot.cell.textContent = tok.text;
        slot.text = tok.text;
        slot.digit = tok.digit;
        slot.changedAt = now;
      }
    },
    width() {
      // 计算样式里的宽度是布局宽度，带小数且不受外层 transform 影响；offsetWidth 会取整
      return parseFloat(getComputedStyle(el).width);
    },
    destroy() {
      unsubscribe();
      for (const slot of slots) {
        if (slot.roll !== null) slot.roll.value.set(1);
        if (slot.fade !== null) slot.fade.set(1);
      }
      for (const item of leaving) item.fade.set(1);
      slots = [];
      leaving = [];
      el.remove();
    },
  };
}
