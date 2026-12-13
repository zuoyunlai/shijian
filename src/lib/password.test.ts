import { describe, expect, it } from "vitest";
import { assessPassword, isAcceptablePassword } from "./password";

describe("assessPassword", () => {
  it("reports an empty password as empty", () => {
    expect(assessPassword("").strength).toBe("empty");
    expect(assessPassword("   ").strength).toBe("empty");
  });

  it("rejects the most common passwords even when they are long enough", () => {
    for (const weak of ["12345678", "password", "1234567890", "qwertyui"]) {
      const assessment = assessPassword(weak);
      expect(assessment.strength).toBe("weak");
      expect(isAcceptablePassword(weak)).toBe(false);
    }
  });

  it("rejects short, repeated and sequential passwords", () => {
    expect(assessPassword("abc1").strength).toBe("weak");
    expect(assessPassword("aaaaaaaaaaaa").strength).toBe("weak");
    expect(assessPassword("abcdefghijkl").strength).toBe("weak");
    expect(assessPassword("1234567890").strength).toBe("weak");
  });

  it("rejects a single character class", () => {
    expect(assessPassword("lowercaseletters").strength).toBe("weak");
  });

  it("accepts a long mixed password and says why", () => {
    const assessment = assessPassword("Maple-River-Kettle-92");
    expect(assessment.strength).toBe("strong");
    expect(isAcceptablePassword("Maple-River-Kettle-92")).toBe(true);
  });

  it("marks a merely fair password as acceptable but not strong", () => {
    const assessment = assessPassword("Maple-River");
    expect(assessment.strength).toBe("fair");
    expect(isAcceptablePassword("Maple-River")).toBe(true);
  });
});
