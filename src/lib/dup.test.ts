import { expect, it } from "vitest";
import { groupKindLabel } from "./dup";

it("labels group kinds", () => {
  expect(groupKindLabel("content")).toBe("内容相同");
  expect(groupKindLabel("conflict")).toBe("同步冲突副本");
  expect(groupKindLabel("x")).toBe("重复");
});
