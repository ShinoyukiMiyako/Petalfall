// 复制实例的假后端：预检与复制（长任务）。预检算法与升级的 mock 共用（instances 的 mockClonePreview）。
//
// 与后端 clone_instance 同一个先后：核对发起时的游戏目录、占住源实例（复制）与新名字（安装）、登记任务，再校验新名字、
// 重新预检，然后按「复制实例文件」「创建新实例」两步走。复制途中随时可取消，换位提交开始后不再理会。

import { INSTANCE_CLONE_BLOCKED_ERROR_CODE, type CloneBlockerWire, type CloneOutcomeDto } from "../../clone-upgrade";
import { IpcError } from "../../errors";
import { checkInstanceName } from "../../instances";
import type { InstallPhase } from "../../../domain/types";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers } from "../types";
import { ensureMockGameDir } from "./config";
import { NAME_MESSAGES, acquireMockInstance, cloneMockInstance, mockClonePreview, mockInstanceIds, MOCK_INSTALL_STEPS, MOCK_STEP_MS, notReadyMessage, phase, type MockInstanceHold } from "./instances";
import { cloneMockMods } from "./mods";
import { beginMockTask, endMockTask, isMockTaskCancelled } from "./tasks";

// ipc/ 只能以类型方式引用别的模块，事件名按后端写一份。
const CORE_EVENT = "petalfall://core-event";

/** 与后端同一份步骤表。 */
const CLONE_PLAN: readonly InstallPhase[] = ["clone_copy", "clone_commit"];

function str(command: string, args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new Error(`mock：${command} 的 ${key} 应为字符串`);
  return value;
}

const SIZE_UNITS = ["KB", "MB", "GB"] as const;

/** 与后端 size_text 同一写法（即界面上的大小写法）：1024 进制，四舍五入到 1 位小数后 ≥ 100 取整，够 1024 时进到下一个单位。 */
function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const tenths = (value: number) => Math.round(value * 10) / 10;
  let value = bytes / 1024;
  let unit = 0;
  while (unit < SIZE_UNITS.length - 1 && tenths(value) >= 1024) {
    value /= 1024;
    unit++;
  }
  return `${tenths(value) >= 100 ? value.toFixed(0) : value.toFixed(1)} ${SIZE_UNITS[unit]}`;
}

/** 拦截项的一句话，与后端 CloneBlocker 的 Display 同一写法：任务中心的失败原因直接用错误消息。 */
function blockerText(blocker: CloneBlockerWire): string {
  switch (blocker.kind) {
    case "not_ready":
      return `实例需要先修复：${notReadyMessage(blocker.reason)}`;
    case "links":
      return `实例文件夹中有符号链接或目录联接：${blocker.paths.join("、")}`;
    case "insufficient_space":
      return `磁盘空间不足：需要 ${sizeText(blocker.needed)}，可用 ${sizeText(blocker.available)}`;
  }
}

/** 与后端 check_new_instance_name 一致：按实例名规则校验，不分大小写查重；detail 带 field、rule 与名字。 */
function checkNewName(name: string): void {
  const rule = checkInstanceName(name, mockInstanceIds());
  if (rule !== null) throw new IpcError("invalid_argument", `实例名称「${name}」不可用：${NAME_MESSAGES[rule]}`, { field: "name", rule, name });
}

function cancelled(): IpcError {
  return new IpcError("cancelled", "已取消");
}

/** 「复制实例文件」那一步的进度：按文件数与字节数逐步推，期间被取消即以 cancelled 拒绝。文件数为 0 时没有可报的进度。 */
async function fakeCopy(taskId: string, files: number, bytes: number): Promise<void> {
  if (files === 0) return;
  for (let step = 1; step <= MOCK_INSTALL_STEPS; step++) {
    await new Promise((resolve) => setTimeout(resolve, MOCK_STEP_MS));
    if (isMockTaskCancelled(taskId)) throw cancelled();
    const finished = Math.round((files * step) / MOCK_INSTALL_STEPS);
    const copied = Math.round((bytes * step) / MOCK_INSTALL_STEPS);
    emitMockEvent(CORE_EVENT, {
      kind: "download",
      task_id: taskId,
      total: files,
      finished,
      bytes: copied,
      total_bytes: bytes,
      transferred: copied,
      speed: Math.round(bytes / ((MOCK_INSTALL_STEPS * MOCK_STEP_MS) / 1000)),
    });
  }
}

async function cloneInstance(args: MockArgs): Promise<CloneOutcomeDto> {
  const command = "clone_instance";
  const taskId = str(command, args, "taskId");
  const id = str(command, args, "id");
  const newName = str(command, args, "newName");
  ensureMockGameDir(args, command);
  // 复制只读源实例；新名字以安装占住，这期间别的任务建不了、改不成同名实例。与源同键时由名字校验报重名，不另占
  const holds: MockInstanceHold[] = [acquireMockInstance(id, "cloning")];
  try {
    if (id.toLowerCase() !== newName.toLowerCase()) holds.push(acquireMockInstance(newName, "installing"));
    beginMockTask(taskId);
  } catch (error) {
    for (const h of holds) h.release();
    throw error;
  }
  try {
    checkNewName(newName);
    const preview = mockClonePreview(id);
    const blocker = preview.blockers[0];
    if (blocker !== undefined) throw new IpcError(INSTANCE_CLONE_BLOCKED_ERROR_CODE, `无法复制实例「${id}」：${blockerText(blocker)}`, { id, blocker });
    if (isMockTaskCancelled(taskId)) throw cancelled();
    phase(taskId, CLONE_PLAN, "clone_copy");
    await fakeCopy(taskId, preview.files, preview.bytes);
    // 暂存里改好版本 id 与 jar 名后看最后一次取消；换位提交开始后不再理会，这一步只等一拍
    if (isMockTaskCancelled(taskId)) throw cancelled();
    phase(taskId, CLONE_PLAN, "clone_commit");
    await new Promise((resolve) => setTimeout(resolve, MOCK_STEP_MS));
    cloneMockInstance(id, newName);
    cloneMockMods(id, newName);
    return { id, new_id: newName, bytes: preview.bytes, files: preview.files };
  } finally {
    endMockTask(taskId);
    for (const h of holds) h.release();
  }
}

export const handlers: MockHandlers = {
  // 只读：不占实例
  preview_instance_clone: (args) => mockClonePreview(str("preview_instance_clone", args, "id")),
  clone_instance: (args) => cloneInstance(args),
};
