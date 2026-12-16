import { describe, expect, it } from "vitest";
import { planFlushPatch, resolveBodyAfterSave } from "./note-draft.svelte";

// U1: while the work window owns a note, the side panel holds a stale body.
// A tag/source-only save must not send that body, or it would overwrite the
// work window's edits. These rules are the guard against that data loss.
describe("planFlushPatch", () => {
  it("omits the body for a metadata-only save (stale buffer, tags changed)", () => {
    const { patch, includeBody } = planFlushPatch("旧正文", "旧正文", false, {
      tags: ["新标签"],
    });
    expect(includeBody).toBe(false);
    expect(patch).toEqual({ tags: ["新标签"] });
    expect("body" in patch).toBe(false);
  });

  it("includes the body when the buffer actually changed", () => {
    const { patch, includeBody } = planFlushPatch("新正文", "旧正文", false, {
      tags: ["新标签"],
    });
    expect(includeBody).toBe(true);
    expect(patch).toEqual({ body: "新正文", tags: ["新标签"] });
  });

  it("forces the body for a conflict resolution even when bodies match", () => {
    const { patch, includeBody } = planFlushPatch("旧正文", "旧正文", true, {});
    expect(includeBody).toBe(true);
    expect(patch).toEqual({ body: "旧正文" });
  });

  it("keeps an explicit empty body (clearing text is a real change)", () => {
    const { patch, includeBody } = planFlushPatch("", "旧正文", false, {});
    expect(includeBody).toBe(true);
    expect(patch).toEqual({ body: "" });
  });
});

describe("resolveBodyAfterSave", () => {
  it("adopts the newer disk body when this save carried no body", () => {
    // 侧栏旧正文未动，保存只带标签；磁盘上是大窗刚保存的新正文。
    expect(resolveBodyAfterSave("旧正文", "旧正文", false, "大窗新正文")).toBe("大窗新正文");
  });

  it("keeps a buffer the user edited while the save was in flight", () => {
    expect(resolveBodyAfterSave("又输入了", "旧正文", false, "大窗新正文")).toBe("又输入了");
  });

  it("leaves the buffer alone when the save carried the body", () => {
    expect(resolveBodyAfterSave("我的正文", "旧正文", true, "磁盘正文")).toBe("我的正文");
  });
});
