import { describe, expect, it } from "vitest";
import { assemblerPlaceholder } from "./assemblerPlaceholder";

describe("assemblerPlaceholder", () => {
  it("shows 6502 syntax before a session loads and for a 6502", () => {
    expect(assemblerPlaceholder(undefined)).toContain(".org $0200");
    expect(assemblerPlaceholder("6502")).toBe(assemblerPlaceholder(undefined));
  });

  it("shows Motorola syntax for a 6809", () => {
    const text = assemblerPlaceholder("6809");
    expect(text).toContain("ORG $C000");
    expect(text).toContain("LDA ,X+");
  });
});
