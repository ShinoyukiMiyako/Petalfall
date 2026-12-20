// 实例的启动前后命令与环境变量：环境变量框里的文本与条目互转，以及与后端 LaunchHooks::validate 一致的校验。
// 后端照样会校验；这里先判，是为了在框下面就近指出第几行不对，而不是保存后才报一句原文。

import { RESERVED_ENV_NAMES, type EnvVarDto } from "../ipc/instances";

const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;

/** 环境变量框里第一处不对的地方。line 是框里的行号，从 1 起，空行也算。 */
export type EnvProblem =
  | { kind: "no_equals"; line: number }
  | { kind: "bad_name"; line: number; name: string }
  | { kind: "reserved"; line: number; name: string }
  | { kind: "duplicate"; line: number; name: string };

export function isReservedEnvName(name: string): boolean {
  const upper = name.toUpperCase();
  return RESERVED_ENV_NAMES.some((reserved) => reserved === upper);
}

/**
 * 每行一个「名称=值」，按第一个「=」切开，名称与值都去掉首尾空白，空行跳过。值可以为空，也可以含「=」。
 * 遇到第一处问题即停，vars 为 null。
 */
export function parseEnvText(text: string): { vars: EnvVarDto[]; problem: null } | { vars: null; problem: EnvProblem } {
  const vars: EnvVarDto[] = [];
  const lines = text.split("\n");
  for (let index = 0; index < lines.length; index++) {
    const raw = lines[index].replace(/\r$/, "");
    if (raw.trim() === "") continue;
    const line = index + 1;
    const at = raw.indexOf("=");
    if (at < 0) return { vars: null, problem: { kind: "no_equals", line } };
    const name = raw.slice(0, at).trim();
    if (!ENV_NAME.test(name)) return { vars: null, problem: { kind: "bad_name", line, name } };
    if (isReservedEnvName(name)) return { vars: null, problem: { kind: "reserved", line, name } };
    const folded = name.toUpperCase();
    if (vars.some((earlier) => earlier.name.toUpperCase() === folded)) return { vars: null, problem: { kind: "duplicate", line, name } };
    vars.push({ name, value: raw.slice(at + 1).trim() });
  }
  return { vars, problem: null };
}

/** 条目写回框里的文本：每行一个「名称=值」。 */
export function envText(vars: readonly EnvVarDto[]): string {
  return vars.map(({ name, value }) => `${name}=${value}`).join("\n");
}

/** 命令框里的文本写进设置：去掉首尾空白，空了即不执行（null）。命令只有一行，单行输入框本身收不进换行。 */
export function commandValue(text: string): string | null {
  const trimmed = text.trim();
  return trimmed === "" ? null : trimmed;
}
