// 诊断的假后端：崩溃报告与启动日志取自启动 mock 的会话记录，定位启动日志只记下路径；前端诊断日志记在内存里供测试检查；
// 导出诊断包只校验参数、记下导出的路径（「打开所在文件夹」据此放行），不写文件。

import type { DiagnosticBundleDto, DiagnosticLevel } from "../../diagnostics";
import { IpcError } from "../../errors";
import type { MockArgs, MockHandlers } from "../types";
import { recordMockExport, requireMockInstanceId } from "./instances";
import { mockCrashReport, mockLaunchLog, mockLaunchSessions, mockSessionLog } from "./launch";

/** 假诊断包的大小。 */
const MOCK_BUNDLE_BYTES = 2_516_582;

const LEVELS: readonly DiagnosticLevel[] = ["debug", "info", "warn", "error"];

export interface MockDiagnosticEntry {
  level: DiagnosticLevel;
  message: string;
  fields: Record<string, unknown>;
}

let diagnosticLog: MockDiagnosticEntry[] = [];
/** 在资源管理器里定位过的启动日志路径，按先后。 */
let revealedLogs: string[] = [];

/** 测试检查用：已写下的前端诊断。 */
export function mockDiagnosticLog(): MockDiagnosticEntry[] {
  return diagnosticLog.map((entry) => ({ ...entry, fields: { ...entry.fields } }));
}

/** 测试检查用：定位过的启动日志路径。 */
export function mockRevealedLaunchLogs(): string[] {
  return [...revealedLogs];
}

function argError(command: string, key: string): IpcError {
  return new IpcError("unknown", `invalid args \`${key}\` for command \`${command}\``);
}

function stringArg(command: string, args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw argError(command, key);
  return value;
}

/** 后端形参是 u64：不是非负整数时 Tauri 自己就拒绝了。 */
function startedAtArg(command: string, args: MockArgs): number {
  const value = args.startedAt;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) throw argError(command, "startedAt");
  return value;
}

export const handlers: MockHandlers = {
  last_crash: (args) => mockCrashReport(stringArg("last_crash", args, "versionId")),
  last_launch_log: (args) => mockLaunchLog(stringArg("last_launch_log", args, "versionId")),
  list_launch_logs: (args) => mockLaunchSessions(stringArg("list_launch_logs", args, "versionId")),
  launch_log: (args) => mockSessionLog(stringArg("launch_log", args, "versionId"), startedAtArg("launch_log", args)),
  reveal_launch_log: (args) => {
    const versionId = stringArg("reveal_launch_log", args, "versionId");
    const startedAt = args.startedAt === null ? null : startedAtArg("reveal_launch_log", args);
    requireMockInstanceId(versionId);
    const log = startedAt === null ? mockLaunchLog(versionId) : mockSessionLog(versionId, startedAt);
    if (log === null) throw new IpcError("invalid_argument", "该次启动的日志已不再保留", { field: "started_at", reason: "launch_log_missing" });
    revealedLogs.push(log.path);
  },
  log_diagnostic: (args) => {
    const level = stringArg("log_diagnostic", args, "level");
    const message = stringArg("log_diagnostic", args, "message");
    const fields = args.fields;
    if (typeof fields !== "object" || fields === null || Array.isArray(fields)) throw argError("log_diagnostic", "fields");
    if (!LEVELS.includes(level as DiagnosticLevel)) {
      throw new IpcError("invalid_argument", `诊断日志级别 ${level} 无效，只支持 debug / info / warn / error`, { level });
    }
    diagnosticLog.push({ level: level as DiagnosticLevel, message, fields: { ...(fields as Record<string, unknown>) } });
  },
  export_diagnostic_bundle: (args): DiagnosticBundleDto => {
    const versionId = args.versionId;
    if (versionId !== null && typeof versionId !== "string") throw argError("export_diagnostic_bundle", "versionId");
    const dest = stringArg("export_diagnostic_bundle", args, "dest");
    if (!/^([A-Za-z]:[\\/]|\\\\)/.test(dest)) {
      throw new IpcError("invalid_argument", `导出位置须是绝对路径：${dest}`, { field: "dest", reason: "not_absolute" });
    }
    if (!dest.toLowerCase().endsWith(".zip")) {
      throw new IpcError("invalid_argument", `导出文件须是 .zip：${dest}`, { field: "dest", reason: "not_zip" });
    }
    if (versionId !== null) requireMockInstanceId(versionId);
    recordMockExport(dest);
    return { path: dest, size_bytes: MOCK_BUNDLE_BYTES, skipped: [] };
  },
};

export function reset(): void {
  diagnosticLog = [];
  revealedLogs = [];
}
