import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ReactNode, useEffect } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ExecutionProvider, useExecutionContext } from "./ExecutionContext";
import { CpuDescriptionProvider } from "./CpuDescriptionContext";
import RegisterPanel from "./RegisterPanel";
import { act } from "react";
import type { CpuDescription } from "./cpuDescription";
import type { RegisterSnapshot } from "./RegisterPanel";
import {
  DESCRIPTION_6502,
  DESCRIPTION_6809,
  snapshot6502 as snapshot,
  snapshot6809,
} from "./test/cpuFixtures";
import { emitMockEvent, invoke, resetTauriMocks } from "./test/tauriMock";

/** Drives `execState` via the real `ExecutionContext` before rendering children, so tests can exercise `isEditable`. */
function ExecStateSetter({ execState }: { execState: "stopped" | "stepping" | "running" }) {
  const { onExecStateChange } = useExecutionContext();
  useEffect(() => {
    onExecStateChange(execState);
  }, [execState, onExecStateChange]);
  return null;
}

function Providers({
  children,
  execState = "stopped",
}: {
  children: ReactNode;
  execState?: "stopped" | "stepping" | "running";
}) {
  return (
    <CpuDescriptionProvider>
      <ExecutionProvider>
        <ExecStateSetter execState={execState} />
        {children}
      </ExecutionProvider>
    </CpuDescriptionProvider>
  );
}

function renderPanel(execState: "stopped" | "stepping" | "running" = "stopped") {
  return render(<RegisterPanel />, {
    wrapper: (props) => <Providers execState={execState}>{props.children}</Providers>,
  });
}

/** Mocks `invoke` with `handler`, answering `get_cpu_description` with the 6502's. */
function mockInvoke(handler: (cmd: string) => Promise<unknown>) {
  vi.mocked(invoke).mockImplementation(async (cmd) =>
    cmd === "get_cpu_description" ? DESCRIPTION_6502 : handler(cmd),
  );
}

beforeEach(() => {
  resetTauriMocks();
});

describe("RegisterPanel", () => {
  it("shows a waiting placeholder, then the fetched registers formatted in hex", async () => {
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot() : undefined));
    renderPanel();

    expect(screen.getByText("Waiting…")).toBeInTheDocument();

    const aRow = (await screen.findByText("A")).closest("tr")!;
    expect(within(aRow).getByText("42")).toBeInTheDocument();
    expect(within(aRow).getByText("'B'")).toBeInTheDocument();

    expect(within(screen.getByText("X").closest("tr")!).getByText("01")).toBeInTheDocument();
    expect(within(screen.getByText("Y").closest("tr")!).getByText("FF")).toBeInTheDocument();
    expect(within(screen.getByText("PC").closest("tr")!).getByText("8000")).toBeInTheDocument();
    expect(within(screen.getByText("S").closest("tr")!).getByText("FD")).toBeInTheDocument();
  });

  it("does not show an ASCII hint for a non-printable A value", async () => {
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot({ a: 0x00 }) : undefined));
    renderPanel();

    const aRow = (await screen.findByText("A")).closest("tr")!;
    expect(within(aRow).getByText("00")).toBeInTheDocument();
    expect(within(aRow).queryByText(/^'.*'$/)).not.toBeInTheDocument();
  });

  it("cycling the data radix reformats A/X/Y but not PC/S (a separate radix cycle)", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot({ a: 0x0a }) : undefined));
    renderPanel();
    const aRow = (await screen.findByText("A")).closest("tr")!;
    expect(within(aRow).getByText("0A")).toBeInTheDocument();

    const [dataRadixButton] = screen.getAllByTitle("Cycle radix");
    await user.click(dataRadixButton); // hex -> udec

    expect(within(aRow).getByText("10")).toBeInTheDocument();
    expect(within(screen.getByText("PC").closest("tr")!).getByText("8000")).toBeInTheDocument();
  });

  it("double-clicking a register value opens an editable input; Enter commits set_register", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => {
      if (cmd === "get_registers") return snapshot();
      if (cmd === "set_register") return snapshot({ a: 0xff });
      return undefined;
    });
    renderPanel();
    const aRow = (await screen.findByText("A")).closest("tr")!;

    await user.dblClick(within(aRow).getByText("42"));
    const input = within(aRow).getByRole("textbox");
    await user.clear(input);
    await user.type(input, "FF{Enter}");

    expect(invoke).toHaveBeenCalledWith("set_register", { name: "A", value: 0xff });
  });

  it("double-clicking a register value auto-selects the input text", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot() : undefined));
    renderPanel();
    const aRow = (await screen.findByText("A")).closest("tr")!;

    await user.dblClick(within(aRow).getByText("42"));
    const input = within(aRow).getByRole("textbox") as HTMLInputElement;

    expect(input.selectionStart).toBe(0);
    expect(input.selectionEnd).toBe(input.value.length);
  });

  it("Escape cancels an in-progress edit without committing", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot() : undefined));
    renderPanel();
    const aRow = (await screen.findByText("A")).closest("tr")!;

    await user.dblClick(within(aRow).getByText("42"));
    await user.type(within(aRow).getByRole("textbox"), "FF");
    await user.keyboard("{Escape}");

    expect(within(aRow).getByText("42")).toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalledWith("set_register", expect.anything());
  });

  it("an out-of-range value marks the input invalid and does not commit", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot() : undefined));
    renderPanel();
    const aRow = (await screen.findByText("A")).closest("tr")!;

    await user.dblClick(within(aRow).getByText("42"));
    const input = within(aRow).getByRole("textbox");
    await user.clear(input);
    await user.type(input, "256{Enter}"); // out of range for an 8-bit register

    expect(input).toHaveClass("invalid");
    expect(invoke).not.toHaveBeenCalledWith("set_register", expect.anything());
  });

  it("PC rejects a signed value since it has no signed display mode", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot() : undefined));
    renderPanel();
    const pcRow = (await screen.findByText("PC")).closest("tr")!;

    await user.dblClick(within(pcRow).getByText("8000"));
    const input = within(pcRow).getByRole("textbox");
    await user.clear(input);
    await user.type(input, "-1{Enter}");

    expect(input).toHaveClass("invalid");
    expect(invoke).not.toHaveBeenCalledWith("set_register", expect.anything());
  });

  it("editing is disabled while the CPU is not stopped", async () => {
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot() : undefined));
    const user = userEvent.setup();
    renderPanel("running");
    const aRow = (await screen.findByText("A")).closest("tr")!;

    await user.dblClick(within(aRow).getByText("42"));

    expect(within(aRow).queryByRole("textbox")).not.toBeInTheDocument();
  });

  it("double-clicking the flags cell opens a toggle editor; clicking a flag then Enter commits", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => {
      if (cmd === "get_registers") return snapshot({ p: 0x20 });
      if (cmd === "set_register") return snapshot({ p: 0x21 });
      return undefined;
    });
    renderPanel();
    await screen.findByText("A");

    const flagsCell = document.querySelector(".reg-flags")!;
    await user.dblClick(within(flagsCell as HTMLElement).getAllByText("-")[0]);

    // With p=0x20 (only the always-"-" unused bit set), all 8 flag positions
    // display "-" in edit mode; the description orders them N V - B D I Z C, so the
    // last of the 8 is C.
    const dashSpans = within(flagsCell as HTMLElement).getAllByText("-");
    const carryFlag = dashSpans[dashSpans.length - 1];
    await user.click(carryFlag);
    await user.keyboard("{Enter}");

    expect(invoke).toHaveBeenCalledWith("set_register", { name: "P", value: 0x21 });
  });

  it("Escape cancels a flags edit without committing", async () => {
    const user = userEvent.setup();
    mockInvoke(async (cmd) => (cmd === "get_registers" ? snapshot({ p: 0x20 }) : undefined));
    renderPanel();
    await screen.findByText("A");

    const flagsCell = document.querySelector(".reg-flags")!;
    await user.dblClick(within(flagsCell as HTMLElement).getAllByText("-")[0]);
    await user.keyboard("{Escape}");

    expect(invoke).not.toHaveBeenCalledWith("set_register", {
      name: "P",
      value: expect.anything(),
    });
  });

  it("renders whatever registers and flags the CPU description lists", async () => {
    const user = userEvent.setup();
    const description = {
      ...DESCRIPTION_6502,
      registers: [
        { name: "D", width_bits: 16, role: "data" as const },
        { name: "PC", width_bits: 16, role: "pc" as const },
        { name: "CC", width_bits: 8, role: "flags" as const },
      ],
      flags: [
        { label: "E", bit: 1, name: "Entire" },
        { label: "C", bit: 0, name: "Carry" },
      ],
      flags_register: "CC",
    };
    const snap = {
      ...snapshot(),
      values: { D: 0x1234, PC: 0x8000, CC: 0x02 },
    };
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === "get_cpu_description") return description;
      if (cmd === "get_registers") return snap;
      if (cmd === "set_register") return snap;
      return undefined;
    });
    renderPanel();

    const dRow = (await screen.findByText("D")).closest("tr")!;
    expect(within(dRow).getByText("1234")).toBeInTheDocument();
    expect(screen.queryByText("A")).not.toBeInTheDocument();
    const flagsCell = document.querySelector(".reg-flags") as HTMLElement;
    expect(flagsCell.textContent).toBe("E-");

    // A 16-bit data register takes a 16-bit value.
    await user.dblClick(within(dRow).getByText("1234"));
    const input = within(dRow).getByRole("textbox");
    await user.clear(input);
    await user.type(input, "BEEF{Enter}");
    expect(invoke).toHaveBeenCalledWith("set_register", { name: "D", value: 0xbeef });

    // The flags edit writes the description's flags register.
    await user.dblClick(within(flagsCell).getByText("E"));
    await user.click(within(flagsCell).getByText("-"));
    await user.keyboard("{Enter}");
    expect(invoke).toHaveBeenCalledWith("set_register", { name: "CC", value: 0x03 });
  });
});

/** The register names in each of the panel's two tables, in order. */
function tableRegisterNames(): string[][] {
  return Array.from(document.querySelectorAll(".reg-table")).map((table) =>
    Array.from(table.querySelectorAll(".reg-name")).map((cell) => cell.textContent ?? ""),
  );
}

/** Answers `get_cpu_description` and `get_registers` from whichever session is current. */
function mockSession(session: { description: CpuDescription; snapshot: RegisterSnapshot }) {
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "get_cpu_description") return session.description;
    if (cmd === "get_registers" || cmd === "set_register") return session.snapshot;
    return undefined;
  });
}

describe("RegisterPanel with the 6809 description", () => {
  it("groups A, B, D, DP, X and Y as data, and U, S, PC and CC as addresses", async () => {
    mockSession({ description: DESCRIPTION_6809, snapshot: snapshot6809() });
    renderPanel();

    await screen.findByText("DP");
    expect(tableRegisterNames()).toEqual([
      ["A", "B", "D", "DP", "X", "Y"],
      ["U", "S", "PC", "CC"],
    ]);
  });

  it("shows each register at its own width, and CC's flags by their 6809 labels", async () => {
    // CC = $54: F, I and Z set.
    mockSession({ description: DESCRIPTION_6809, snapshot: snapshot6809() });
    renderPanel();

    const row = async (name: string) => (await screen.findByText(name)).closest("tr")!;
    expect(within(await row("A")).getByText("12")).toBeInTheDocument();
    expect(within(await row("B")).getByText("34")).toBeInTheDocument();
    expect(within(await row("D")).getByText("1234")).toBeInTheDocument();
    expect(within(await row("DP")).getByText("00")).toBeInTheDocument();
    expect(within(await row("X")).getByText("C000")).toBeInTheDocument();
    expect(within(await row("U")).getByText("7E00")).toBeInTheDocument();
    expect(within(await row("S")).getByText("7FE1")).toBeInTheDocument();
    expect(within(await row("PC")).getByText("E000")).toBeInTheDocument();
    expect(within(await row("CC")).getByText("54")).toBeInTheDocument();
    // An 8-bit data register gets an ASCII hint; D, 16 bits wide, doesn't.
    expect(within(await row("B")).getByText("'4'")).toBeInTheDocument();
    expect(within(await row("D")).queryByText(/^'.*'$/)).not.toBeInTheDocument();
    expect(document.querySelector(".reg-flags")!.textContent).toBe("-F-I-Z--");
  });

  it("edits D and U as 16-bit registers and DP as an 8-bit one", async () => {
    const user = userEvent.setup();
    mockSession({ description: DESCRIPTION_6809, snapshot: snapshot6809() });
    renderPanel();

    const edit = async (name: string, current: string, typed: string) => {
      const row = (await screen.findByText(name)).closest("tr")!;
      await user.dblClick(within(row).getByText(current));
      const input = within(row).getByRole("textbox");
      await user.clear(input);
      await user.type(input, `${typed}{Enter}`);
      return input;
    };

    await edit("D", "1234", "BEEF");
    expect(invoke).toHaveBeenCalledWith("set_register", { name: "D", value: 0xbeef });
    await edit("U", "7E00", "-2");
    expect(invoke).toHaveBeenCalledWith("set_register", { name: "U", value: 0xfffe });

    const dp = await edit("DP", "00", "100");
    expect(dp).toHaveClass("invalid");
    expect(invoke).not.toHaveBeenCalledWith("set_register", { name: "DP", value: 0x100 });
  });

  it("toggles the 6809's E flag in a CC edit", async () => {
    const user = userEvent.setup();
    mockSession({ description: DESCRIPTION_6809, snapshot: snapshot6809({ cc: 0x00 }) });
    renderPanel();
    await screen.findByText("CC");

    const flagsCell = document.querySelector(".reg-flags") as HTMLElement;
    await user.dblClick(flagsCell.querySelector(".flag-char")!);
    // Every flag is clear, so each shows "-"; the first is E, bit 7.
    await user.click(within(flagsCell).getAllByText("-")[0]);
    await user.keyboard("{Enter}");
    expect(invoke).toHaveBeenCalledWith("set_register", { name: "CC", value: 0x80 });
  });

  it("switches from the 6502's registers to the 6809's when a 6809 profile loads", async () => {
    const session = { description: DESCRIPTION_6502, snapshot: snapshot() };
    mockSession(session);
    renderPanel();
    await screen.findByText("P");
    expect(tableRegisterNames()).toEqual([
      ["A", "X", "Y"],
      ["PC", "S", "P"],
    ]);

    session.description = DESCRIPTION_6809;
    session.snapshot = snapshot6809();
    act(() => emitMockEvent("session-loaded", DESCRIPTION_6809));

    await screen.findByText("CC");
    expect(tableRegisterNames()).toEqual([
      ["A", "B", "D", "DP", "X", "Y"],
      ["U", "S", "PC", "CC"],
    ]);
    // The 6809's own values, not the 6502 session's left under the new names.
    await waitFor(() =>
      expect(within(screen.getByText("D").closest("tr")!).getByText("1234")).toBeInTheDocument(),
    );
    expect(within(screen.getByText("S").closest("tr")!).getByText("7FE1")).toBeInTheDocument();
    expect(screen.queryByText("P")).not.toBeInTheDocument();

    // And back again.
    session.description = DESCRIPTION_6502;
    session.snapshot = snapshot();
    act(() => emitMockEvent("session-loaded", DESCRIPTION_6502));
    await screen.findByText("P");
    await waitFor(() =>
      expect(within(screen.getByText("S").closest("tr")!).getByText("FD")).toBeInTheDocument(),
    );
    expect(screen.queryByText("CC")).not.toBeInTheDocument();
  });
});
