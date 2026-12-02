import { IpcError } from "../../errors";
import type { DeleteHiddenVersionOutcomeDto, HiddenVersionDto } from "../../hidden-versions";
import type { MockHandlers } from "../types";
import { mockVersionActivity, withMockInstance } from "./instances";

// activity 不记在名单里：与后端一样每次列出时从实例 mock 的占用表上取，导入整合包以 inherited 占着原版时卡上看得到。
type MockHiddenVersion = Omit<HiddenVersionDto, "activity">;

// 种子与实例种子对得上：RLCraft 是 1.12.2 的 Forge 整合包实例，靠原版 1.12.2 运行；它导入时落下的 Forge 目录没人继承。
function seedHiddenVersions(): MockHiddenVersion[] {
  return [
    {
      id: "1.12.2",
      mc_version: "1.12.2",
      loaders: [],
      broken: false,
      size_bytes: 9_336_012,
      recorded: true,
      used_by: ["RLCraft"],
      removable: false,
    },
    {
      id: "1.12.2-forge-14.23.5.2860",
      mc_version: "1.12.2",
      loaders: [{ kind: "forge", version: "14.23.5.2860" }],
      broken: false,
      size_bytes: 41_208,
      recorded: true,
      used_by: [],
      removable: true,
    },
    {
      id: "1.20.4",
      mc_version: null,
      loaders: [],
      broken: true,
      size_bytes: 12_582_912,
      recorded: true,
      used_by: [],
      removable: true,
    },
    {
      id: "neoforge-21.1.77",
      mc_version: "1.21.1",
      loaders: [{ kind: "neoforge", version: "21.1.77" }],
      broken: false,
      size_bytes: 27_644,
      recorded: true,
      used_by: [],
      removable: true,
    },
  ];
}

let hiddenVersions = seedHiddenVersions();

function str(value: unknown, key: string): string {
  if (typeof value !== "string") throw new Error(`mock：${key} 应为字符串`);
  return value;
}

export const handlers: MockHandlers = {
  list_hidden_versions: (): HiddenVersionDto[] =>
    hiddenVersions.map((version) => ({
      ...version,
      loaders: [...version.loaders],
      used_by: [...version.used_by],
      activity: mockVersionActivity(version.id),
    })),

  // 拒绝的先后与后端一致：先在实例共用的占用表上以 deleting 占住（被当作基底占着时报的 instance_busy 带 used_by，
  // 形状与后端一致），再重判记录与继承者。
  delete_hidden_version: (args): DeleteHiddenVersionOutcomeDto => {
    const id = str(args.id, "id");
    return withMockInstance(id, "deleting", (): DeleteHiddenVersionOutcomeDto => {
      const version = hiddenVersions.find((v) => v.id === id);
      if (version === undefined) return { existed: false };
      if (!version.removable) {
        if (version.used_by.length > 0) {
          throw new IpcError("instance_has_dependents", `实例 ${id} 被 ${version.used_by.join("、")} 依赖，无法重命名或删除`, {
            id,
            dependents: version.used_by,
          });
        }
        throw new IpcError("invalid_argument", `版本 ${id} 不是可清理的依赖版本`, { field: "id", reason: "not_hidden_version", id });
      }
      hiddenVersions = hiddenVersions.filter((v) => v.id !== id);
      return { existed: true };
    });
  },
};

export function reset(): void {
  hiddenVersions = seedHiddenVersions();
}
