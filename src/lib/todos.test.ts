import { describe, expect, it } from "vitest";
import {
  collectDueTodos,
  collectOpenTodos,
  listTasks,
  resolveOpenTask,
  toggleTask,
  toggleTaskLines,
} from "./todos";
import type { NoteRecord } from "./ipc";
import { appendTodos } from "./ai";

function note(relPath: string, body: string): NoteRecord {
  return {
    relPath,
    body,
    category: "note",
    encrypted: false,
    locked: false,
    bodyHash: null,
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

  it("recognises tasks inside blockquotes and aligns indexes with marked", () => {
    // F8：marked 把 "> - [ ]" 渲染成复选框，scanTasks 也必须识别，否则
    // collectOpenTodos 漏掉、toggleTask 按 DOM 索引会翻错行。
    const body = "- [ ] normal\n> - [ ] quoted\n> > - [ ] nested";
    const todos = collectOpenTodos([note("bq.md", body)]);
    expect(todos.map((t) => ({ index: t.index, text: t.text }))).toEqual([
      { index: 0, text: "normal" },
      { index: 1, text: "quoted" },
      { index: 2, text: "nested" },
    ]);
    expect(toggleTask(body, 1)).toBe(
      "- [ ] normal\n> - [x] quoted\n> > - [ ] nested",
    );
    expect(toggleTask(body, 2)).toBe(
      "- [ ] normal\n> - [ ] quoted\n> > - [x] nested",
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

describe("due suffix", () => {
  it("reads @YYYY-MM-DD at the end of a task line", () => {
    const todos = collectOpenTodos([
      note("a.md", "- [ ] 交季度报表 @2026-12-20\n- [ ] 没有到期日"),
    ]);
    expect(todos.map((item) => item.due)).toEqual(["2026-12-20", null]);
    // The text stays as typed: the suffix lives in the body, not in a field.
    expect(todos[0].text).toBe("交季度报表 @2026-12-20");
  });

  it("only accepts a real date in suffix position", () => {
    const todos = collectOpenTodos([
      note(
        "a.md",
        [
          "- [ ] @2026-12-20 开会",
          "- [ ] 开会 @明天",
          "- [ ] 开会 @2026-13-01",
          "- [ ] @2026-12-20",
        ].join("\n"),
      ),
    ]);
    expect(todos.map((item) => item.due)).toEqual([
      null,
      null,
      null,
      "2026-12-20",
    ]);
  });
});

describe("collectDueTodos", () => {
  it("keeps tasks due today or earlier, earliest first", () => {
    const notes = [
      note(
        "a.md",
        [
          "- [ ] overdue @2026-12-01",
          "- [ ] today @2026-12-15",
          "- [ ] later @2026-12-31",
          "- [x] done @2026-12-01",
          "- [ ] undated",
        ].join("\n"),
      ),
    ];
    expect(collectDueTodos(notes, "2026-12-15").map((item) => item.text)).toEqual(
      ["overdue @2026-12-01", "today @2026-12-15"],
    );
  });

  it("uses the local day it is given, not the machine's UTC date", () => {
    const notes = [note("a.md", "- [ ] late shift @2026-12-15")];
    // 23:30 local on the 14th in UTC terms is still the 15th for the user.
    expect(collectDueTodos(notes, "2026-12-14")).toEqual([]);
    expect(collectDueTodos(notes, "2026-12-15")).toHaveLength(1);
  });

  it("picks up a todo the assistant appended once it carries a date", () => {
    // 抽出来的待办必须带 @date，否则它写进便签也不会进入到期提醒。
    const body = appendTodos("随手记：周五前把季度报表交了。", [
      { text: "把季度报表交了", due: "2026-12-20" },
    ]);
    const notes = [note("a.md", body)];
    expect(collectDueTodos(notes, "2026-12-19")).toEqual([]);
    expect(
      collectDueTodos(notes, "2026-12-20").map((item) => item.text),
    ).toEqual(["把季度报表交了 @2026-12-20"]);
  });
});

describe("resolveOpenTask", () => {
  it("keeps the aggregated index while it still points at the same task", () => {
    const body = "- [ ] first\n- [x] done\n- [ ] second";
    expect(resolveOpenTask(body, "second", 2)).toBe(2);
  });

  it("falls back to the task text when the body changed", () => {
    const body = "- [ ] new line first\n- [ ] second";
    expect(resolveOpenTask(body, "second", 2)).toBe(1);
  });

  it("returns null when the task is gone or already checked", () => {
    expect(resolveOpenTask("- [x] second", "second", 0)).toBeNull();
    expect(resolveOpenTask("no tasks", "second", 0)).toBeNull();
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

describe("listTasks", () => {
  it("lists every task with checked state, text without the due suffix and its date", () => {
    const body = "- [ ] 交季度报表 @2026-12-31\n- [x] 已完成的\n普通文字";
    expect(listTasks(body)).toEqual([
      { index: 0, checked: false, text: "交季度报表", due: "2026-12-31" },
      { index: 1, checked: true, text: "已完成的", due: null },
    ]);
  });
});
