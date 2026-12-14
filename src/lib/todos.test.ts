import { describe, expect, it } from "vitest";
import { collectOpenTodos, toggleTask, toggleTaskLines } from "./todos";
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

  it("ignores checkboxes inside fenced code blocks", () => {
    const body = [
      "```md",
      "- [ ] example inside fence",
      "```",
      "- [ ] real task",
    ].join("\n");
    const todos = collectOpenTodos([note("fence.md", body)]);
    expect(todos.map((t) => ({ index: t.index, text: t.text }))).toEqual([
      { index: 0, text: "real task" },
    ]);
    expect(toggleTask(body, 0)).toBe(
      ["```md", "- [ ] example inside fence", "```", "- [x] real task"].join("\n"),
    );
  });

  it("ignores checkboxes inside 4-space indented code blocks", () => {
    const body = [
      "intro",
      "",
      "    - [ ] example inside code",
      "",
      "- [ ] real task",
    ].join("\n");
    const todos = collectOpenTodos([note("indented.md", body)]);
    expect(todos.map((t) => ({ index: t.index, text: t.text }))).toEqual([
      { index: 0, text: "real task" },
    ]);
    expect(toggleTask(body, 0)).toBe(
      [
        "intro",
        "",
        "    - [ ] example inside code",
        "",
        "- [x] real task",
      ].join("\n"),
    );
  });

  it("keeps nested tasks even when a blank line separates them from the parent", () => {
    const body = ["- [ ] parent", "", "    - [ ] child"].join("\n");
    const todos = collectOpenTodos([note("nested.md", body)]);
    expect(todos.map((t) => t.text)).toEqual(["parent", "child"]);
    expect(toggleTask(body, 1)).toBe(
      ["- [ ] parent", "", "    - [x] child"].join("\n"),
    );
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

describe("toggleTaskLines", () => {
  it("converts the current line", () => {
    const result = toggleTaskLines("buy milk", 0, 0);
    expect(result.body).toBe("- [ ] buy milk");
    expect([result.start, result.end]).toEqual([0, "- [ ] buy milk".length]);
  });

  it("converts each selected line and keeps blank lines", () => {
    const body = "one\n\ntwo";
    const result = toggleTaskLines(body, 0, body.length);
    expect(result.body).toBe("- [ ] one\n\n- [ ] two");
  });

  it("turns existing bullets into tasks, then removes markers", () => {
    const body = "- one\n* two";
    const first = toggleTaskLines(body, 0, body.length);
    expect(first.body).toBe("- [ ] one\n* [ ] two");
    const second = toggleTaskLines(first.body, first.start, first.end);
    expect(second.body).toBe("one\ntwo");
  });

  it("strips markers without losing indentation", () => {
    const body = "  - [ ] nested";
    const result = toggleTaskLines(body, 2, 2);
    expect(result.body).toBe("  nested");
  });
});
