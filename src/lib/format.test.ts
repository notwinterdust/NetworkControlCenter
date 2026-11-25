import { describe, expect, it } from "vitest";

import { formatBytes, formatDeadline, formatRate } from "./format";

describe("formatBytes", () => {
  it("keeps whole bytes below 1 KiB", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1)).toBe("1 B");
    expect(formatBytes(1023)).toBe("1023 B");
  });

  it("scales through KB, MB and GB with one decimal", () => {
    expect(formatBytes(1024)).toBe("1.0 KB");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(1024 * 1024)).toBe("1.0 MB");
    expect(formatBytes(1024 * 1024 * 1024)).toBe("1.0 GB");
  });

  it("stops at GB", () => {
    expect(formatBytes(1024 * 1024 * 1024 * 1024)).toBe("1024.0 GB");
  });
});

describe("formatRate", () => {
  it("appends a per-second suffix", () => {
    expect(formatRate(0)).toBe("0 B/s");
    expect(formatRate(2048)).toBe("2.0 KB/s");
  });
});

describe("formatDeadline", () => {
  it("rounds up to whole seconds", () => {
    expect(formatDeadline(10_000, 0)).toBe("10 s");
    expect(formatDeadline(10_001, 0)).toBe("11 s");
    expect(formatDeadline(9_999, 0)).toBe("10 s");
  });

  it("clamps past deadlines to zero", () => {
    expect(formatDeadline(1_000, 5_000)).toBe("0 s");
  });
});
