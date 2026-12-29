import { describe, expect, it } from "vitest";
import { agentAliasSite } from "./agent-icon";

describe("agent alias site", () => {
  it("maps well-known service aliases to their website", () => {
    expect(agentAliasSite("npm")).toBe("https://npmjs.com");
    expect(agentAliasSite("GitHub")).toBe("https://github.com");
    expect(agentAliasSite("openai")).toBe("https://openai.com");
  });

  it("matches the service prefix before separators", () => {
    expect(agentAliasSite("github-prod")).toBe("https://github.com");
    expect(agentAliasSite("openai_team")).toBe("https://openai.com");
  });

  it("handles human alias names with suffixes", () => {
    expect(agentAliasSite("NPM Token")).toBe("https://npmjs.com");
    expect(agentAliasSite("Gitee私人令牌")).toBe("https://gitee.com");
    expect(agentAliasSite("github")).toBe("https://github.com");
  });

  it("uses a domain-shaped alias directly", () => {
    expect(agentAliasSite("api.openai.com")).toBe("https://api.openai.com");
    expect(agentAliasSite("intranet.example.cn")).toBe("https://intranet.example.cn");
  });

  it("returns null rather than guessing for unknown aliases", () => {
    expect(agentAliasSite("my-internal-token")).toBeNull();
    expect(agentAliasSite("")).toBeNull();
    expect(agentAliasSite("work")).toBeNull();
  });
});
