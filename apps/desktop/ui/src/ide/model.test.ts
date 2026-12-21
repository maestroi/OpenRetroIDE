import assert from "node:assert/strict";
import test from "node:test";
import {
  addressForLine,
  buildSummary,
  changedRegisterIds,
  commandState,
  countDiagnostics,
  explainError,
  explainStop,
  filterCommands,
  filterProblems,
  isStale,
  parseLayout,
  planAction,
  normalizeProjectPath,
  rememberRecent,
  sessionHeadline,
  sessionMatchesBuild,
  COMMANDS,
  type RunContext,
} from "./model.ts";

const fresh: RunContext = {
  hasProject: true,
  hasActiveFile: true,
  dirtyCount: 0,
  session: null,
  buildOk: true,
  sourceRevision: 2,
  builtRevision: 2,
  sessionRevision: 0,
  busy: false,
  stepUnits: ["Instruction", "Frames"],
  canBreak: true,
};

test("run rebuilds when the session does not match the latest successful build", () => {
  assert.equal(planAction("run", fresh).kind, "rebuild-and-start");
});

test("run starts the current session only when it matches the build", () => {
  const ctx = { ...fresh, session: "Paused" as const, sessionRevision: 2 };
  assert.equal(sessionMatchesBuild(ctx), true);
  assert.equal(planAction("run", ctx).kind, "start-current");
});

test("a failed build never continues the previous program", () => {
  const ctx = {
    ...fresh,
    session: "Paused" as const,
    sessionRevision: 2,
    buildOk: false,
    builtRevision: 1,
  };
  assert.equal(isStale(ctx), true);
  const plan = planAction("continue", ctx);
  assert.equal(plan.kind, "blocked");
  if (plan.kind === "blocked") assert.match(plan.reason, /not continued/i);
  assert.equal(planAction("run", ctx).kind, "rebuild-and-start");
});

test("continue is blocked after the source changes", () => {
  const ctx = { ...fresh, session: "Paused" as const, sessionRevision: 2, dirtyCount: 1 };
  const plan = planAction("continue", ctx);
  assert.equal(plan.kind, "blocked");
});

test("step pauses first and unsupported frame steps stay unavailable", () => {
  const running = { ...fresh, session: "Running" as const, sessionRevision: 2 };
  assert.equal(planAction("step", running).kind, "blocked");
  const cpm = { ...fresh, session: "Paused" as const, sessionRevision: 2, stepUnits: ["Instruction", "VirtualCycles"] as RunContext["stepUnits"] };
  const plan = planAction("stepFrames", cpm);
  assert.equal(plan.kind, "blocked");
});

test("disabled commands explain why", () => {
  const state = commandState("run.run", { ...fresh, hasProject: false });
  assert.equal(state.enabled, false);
  assert.match(state.reason ?? "", /project/i);
  const pause = commandState("run.pause", fresh);
  assert.equal(pause.enabled, false);
  assert.match(pause.reason ?? "", /running/i);
});

test("errors keep the raw detail and name a recovery", () => {
  const explained = explainError("build failed", "chip8-asm");
  assert.equal(explained.category, "Assembler");
  assert.match(explained.recovery, /not started/i);
  assert.equal(explained.detail, "build failed");
  const runtime = explainError("unsupported capability: Framebuffer");
  assert.equal(runtime.category, "Runtime");
  assert.match(runtime.title, /does not support/i);
});

test("stop reasons are readable", () => {
  assert.equal(explainStop("Breakpoint", "0x020A"), "Stopped at a breakpoint at 0x020A.");
  assert.equal(explainStop("Halted", "0x0200"), "The CPU halted at 0x0200.");
});

test("diagnostics, output helpers and layout persistence", () => {
  assert.deepEqual(
    countDiagnostics([
      { severity: "Error", message: "bad", span: null },
      { severity: "Warning", message: "warn", span: null },
    ]),
    { errors: 1, warnings: 1 },
  );
  assert.equal(filterProblems([{ severity: "Error" }, { severity: "Warning" }], "warnings").length, 1);
  assert.deepEqual(
    changedRegisterIds(
      [{ id: "v0", value: "1" }, { id: "v1", value: "0" }],
      [{ id: "v0", value: "2" }, { id: "v1", value: "0" }],
    ),
    ["v0"],
  );
  assert.equal(addressForLine([{ address: 0x20a, length: 2, file: "src/main.asm", start_line: 4 }], "src/main.asm", 4), 0x20a);
  assert.equal(addressForLine([{ address: 0x20a, length: 2, file: "/tmp/demo/src/main.asm", start_line: 4 }], "src/main.asm", 4), 0x20a);
  assert.equal(sessionHeadline("Running", null), "Running.");
  assert.equal(sessionHeadline("Paused", "Stopped at a breakpoint at 0x020A."), "Stopped at a breakpoint at 0x020A.");
  assert.deepEqual(rememberRecent(["/a", "/b"], "/b"), ["/b", "/a"]);
  assert.equal(normalizeProjectPath("/home/maestro/Documents/projects/OpenRetroIDE/apps/desktop/src-tauri/../../../examples/chip8/graphics"), "/home/maestro/Documents/projects/OpenRetroIDE/examples/chip8/graphics");
  assert.deepEqual(
    rememberRecent(["/home/maestro/Documents/projects/OpenRetroIDE/apps/desktop/src-tauri/../../../examples/chip8/graphics"], "/home/maestro/Documents/projects/OpenRetroIDE/examples/chip8/graphics"),
    ["/home/maestro/Documents/projects/OpenRetroIDE/examples/chip8/graphics"],
  );
  assert.match(buildSummary({ ok: true, artifact: "build/hello.ch8", bytes: 12, durationMs: 40, errors: 0, warnings: 0 }), /succeeded/);
  assert.equal(parseLayout("not-json").sidebarWidth, 248);
  assert.ok(filterCommands(COMMANDS, "breakpoint").some((command) => command.id === "debug.breakpoint"));
  const shortcuts = COMMANDS.map((command) => command.shortcut).filter(Boolean);
  assert.equal(new Set(shortcuts).size, shortcuts.length);
});
