import { describe, expect, it } from "vitest";
import { collectOpenTodos, toggleTask } from "./todos";
import type { NoteRecord } from "./ipc";

function note(relPath: string, body: string): NoteRecord {
  return {
    relPath,
    body,
    category: "note",
    encrypted: false,
    locked: false,
    note: {
      id: relPath,
      created: "2026-12-12T00:00:00+08:00",
      updated: "2026-12-12T00:00:00+08:00",
      pinned: false,
      secret: false,
    },
  };
}

describe("toggleTask", () => {
  it("flips the indexed checkbox", () => {
    const body = "- [ ] one\n- [x] two\n- [ ] three";
    expect(toggleTask(body, 0)).toBe("- [x] one\n- [x] two\n- [ ] three");
    expect(toggleTask(body, 1)).toBe("- [ ] one\n- [ ] two\n- [ ] three");
    expect(toggleTask(body, 2)).toBe("- [ ] one\n- [x] two\n- [x] three");
    expect(toggleTask(body, 9)).toBe(body);
  });

  it("supports indentation, asterisks and ordered lists", () => {
    const body = "  * [ ] a\n1. [ ] b";
    expect(toggleTask(body, 1)).toBe("  * [ ] a\n1. [x] b");
  });
});

describe("collectOpenTodos", () => {
  it("collects only unchecked tasks in note order", () => {
    const notes = [
      note("a.md", "- [ ] first\n- [x] done\n- [ ] second"),
      note("b.md", "no tasks"),
    ];
    const todos = collectOpenTodos(notes);
    expect(todos.map((item) => item.text)).toEqual(["first", "second"]);
    expect(todos[0].index).toBe(0);
    expect(todos[1].index).toBe(2);
    expect(todos[0].relPath).toBe("a.md");
  });
});
