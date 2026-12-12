// 还没装好的实例的说法，英文界面。
import { expect, it } from "vitest";
import { INSTALL_STAGE_COPY } from "./install-stage";

it("任务标题单独成句，失败原因按英文补句点", () => {
  expect(INSTALL_STAGE_COPY.running("Install 1.21.1 + Fabric 0.16.10")).toBe("In progress: Install 1.21.1 + Fabric 0.16.10. You can follow the progress in Downloads.");
  expect(INSTALL_STAGE_COPY.failedBody("The network connection failed")).toBe("The network connection failed.");
  expect(INSTALL_STAGE_COPY.failedBlockedBody("Not enough disk space.")).toBe("Not enough disk space.");
});
