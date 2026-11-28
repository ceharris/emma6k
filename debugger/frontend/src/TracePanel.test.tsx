import { render, screen, waitFor } from "@testing-library/react";
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { CpuDescriptionProvider } from "./CpuDescriptionContext";
import type { CpuDescription } from "./cpuDescription";
import TracePanel from "./TracePanel";
import { DESCRIPTION_6502, DESCRIPTION_6809 } from "./test/cpuFixtures";
import { emitMockEvent, invoke, resetTauriMocks } from "./test/tauriMock";

vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn() }));

/** A recorded 6502 row: LDA #$42 at $8000. */
const ROW_6502 = {
  seq: 1,
  addr: 0x8000,
  bytes: ["A9", "42"],
  labels: ["reset"],
  mnemonic: "LDA",
  operand: "#$42",
  comment: "",
  is_valid: true,
  cycles: 2,
  registers: { A: 0x00, X: 0x01, Y: 0xff, S: 0xfd, P: 0xa1, PC: 0x8000 },
  bus_ops: [],
};

/** A recorded 6809 row: LDY #$1234 at $E000, a four-byte instruction. */
const ROW_6809 = {
  seq: 1,
  addr: 0xe000,
  bytes: ["10", "8E", "12", "34"],
  labels: [],
  mnemonic: "LDY",
  operand: "#$1234",
  comment: "",
  is_valid: true,
  cycles: 4,
  registers: {
    A: 0x12,
    B: 0x34,
    D: 0x1234,
    DP: 0x00,
    X: 0xc000,
    Y: 0x0102,
    U: 0x7e00,
    S: 0x7fe1,
    PC: 0xe000,
    CC: 0x54,
  },
  bus_ops: [],
};

let session: { description: CpuDescription; rows: object[] };

beforeEach(() => {
  resetTauriMocks();
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "get_cpu_description") return session.description;
    if (cmd === "get_trace_status") return { recording: true, path: "/home/u/run.trace" };
    if (cmd === "get_trace_window") {
      return { rows: session.rows, total_rows: session.rows.length };
    }
    return undefined;
  });
});

function renderPanel() {
  render(
    <CpuDescriptionProvider>
      <TracePanel />
    </CpuDescriptionProvider>,
  );
}

/** The log's column headings, in order. */
function headings(): string[] {
  return Array.from(document.querySelectorAll(".trace-log-header th")).map(
    (th) => th.textContent ?? "",
  );
}

/** The register cells of the log's first instruction row, in column order. */
function registerCells(): string[] {
  const row = document.querySelector("tr.trace-row:not(.trace-label-row)")!;
  return Array.from(row.querySelectorAll(".trace-reg")).map((td) => td.textContent ?? "");
}

describe("TracePanel", () => {
  it("has a column per 6502 register but PC, and the 6502's flags", async () => {
    session = { description: DESCRIPTION_6502, rows: [ROW_6502] };
    renderPanel();

    await screen.findByText("LDA");
    expect(headings()).toEqual([
      "Seq#",
      "Cyc",
      "A",
      "X",
      "Y",
      "S",
      "P",
      "Flags",
      "Addr",
      "Code",
      "Instruction",
    ]);
    expect(registerCells()).toEqual(["00", "01", "FF", "FD", "A1"]);
    // P = $A1: N, the unused bit (always blank) and C.
    expect(document.querySelector(".trace-flags")!.textContent).toBe("N      C");
    expect(document.querySelector(".trace-bytes")!.textContent).toBe("A9 42   ");
    expect(screen.getByText("reset:")).toBeInTheDocument();
  });

  it("has a column per 6809 register but PC, each at its own width", async () => {
    session = { description: DESCRIPTION_6809, rows: [ROW_6809] };
    renderPanel();

    await screen.findByText("LDY");
    expect(headings()).toEqual([
      "Seq#",
      "Cyc",
      "A",
      "B",
      "D",
      "DP",
      "X",
      "Y",
      "U",
      "S",
      "CC",
      "Flags",
      "Addr",
      "Code",
      "Instruction",
    ]);
    expect(registerCells()).toEqual([
      "12",
      "34",
      "1234",
      "00",
      "C000",
      "0102",
      "7E00",
      "7FE1",
      "54",
    ]);
    // CC = $54: F, I and Z, by their 6809 labels.
    expect(document.querySelector(".trace-flags")!.textContent).toBe(" F I Z  ");
    expect(document.querySelector(".trace-addr")!.textContent).toBe("E000");
    // The bytes column fits the 6809's five-byte instructions.
    expect(document.querySelector(".trace-bytes")!.textContent).toBe("10 8E 12 34   ");
    const bytesCol = document.querySelector(".trace-log-header col.col-bytes") as HTMLElement;
    expect(bytesCol.style.width).toBe("17ch");
  });

  it("drops the previous session's trace and switches columns when another CPU's profile loads", async () => {
    session = { description: DESCRIPTION_6502, rows: [ROW_6502] };
    renderPanel();
    await screen.findByText("LDA");
    expect(screen.getByText("run.trace")).toBeInTheDocument();

    // The backend finishes the recording and forgets the file on a profile load.
    session = { description: DESCRIPTION_6809, rows: [] };
    act(() => emitMockEvent("session-loaded", DESCRIPTION_6809));

    await waitFor(() => expect(screen.queryByText("LDA")).not.toBeInTheDocument());
    expect(screen.getByText("No trace recorded")).toBeInTheDocument();
    expect(screen.getByText("Not recording")).toBeInTheDocument();
    expect(screen.getByText("0 rows")).toBeInTheDocument();
    expect(headings()).toContain("CC");
    expect(headings()).not.toContain("P");
    // Recording can start again; Stop and Pause wait for it.
    expect(screen.getByTitle("Record trace to a new file")).toBeEnabled();
    expect(screen.getByTitle("Stop recording")).toBeDisabled();
  });
});
