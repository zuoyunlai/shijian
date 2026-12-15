// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import TagEditor from "./TagEditor.svelte";

describe("TagEditor", () => {
  afterEach(cleanup);

  it("commits a trimmed tag on Enter and clears the draft", async () => {
    const onchange = vi.fn();
    render(TagEditor, { props: { tags: ["已有"], onchange } });
    const input = screen.getByRole("textbox");

    await fireEvent.input(input, { target: { value: " 新标签 " } });
    await fireEvent.keyDown(input, { key: "Enter" });

    expect(onchange).toHaveBeenCalledWith(["已有", "新标签"]);
    expect((input as HTMLInputElement).value).toBe("");
  });

  it("ignores a duplicate tag regardless of case", async () => {
    const onchange = vi.fn();
    render(TagEditor, { props: { tags: ["Existing"], onchange } });
    const input = screen.getByRole("textbox");

    await fireEvent.input(input, { target: { value: "existing" } });
    await fireEvent.keyDown(input, { key: "Enter" });

    expect(onchange).not.toHaveBeenCalled();
  });

  it("commits on blur so clicking elsewhere does not lose the draft", async () => {
    const onchange = vi.fn();
    render(TagEditor, { props: { tags: [], onchange } });
    const input = screen.getByRole("textbox");

    await fireEvent.input(input, { target: { value: "随手记" } });
    await fireEvent.blur(input);

    expect(onchange).toHaveBeenCalledWith(["随手记"]);
  });

  it("removes a tag from its chip and via Backspace on an empty draft", async () => {
    const onchange = vi.fn();
    render(TagEditor, { props: { tags: ["一", "二"], onchange } });

    await fireEvent.click(screen.getByRole("button", { name: /一/ }));
    expect(onchange).toHaveBeenLastCalledWith(["二"]);

    const input = screen.getByRole("textbox");
    await fireEvent.keyDown(input, { key: "Backspace" });
    expect(onchange).toHaveBeenLastCalledWith(["一"]);
  });
});
