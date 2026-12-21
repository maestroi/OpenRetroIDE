export type SessionState = "Created" | "Running" | "Paused" | "Terminated";
export type StepUnit = "Instruction" | "VirtualCycles" | "Frames";
export type BottomTab = "problems" | "output" | "terminal" | "debug";
export type ProblemFilter = "all" | "errors" | "warnings";
export type ScaleMode = "fit" | 1 | 2 | 3 | 4;

export type RunContext = {
  hasProject: boolean;
  hasActiveFile: boolean;
  dirtyCount: number;
  session: SessionState | null;
  buildOk: boolean | null;
  sourceRevision: number;
  builtRevision: number;
  sessionRevision: number;
  busy: boolean;
  stepUnits: StepUnit[];
  canBreak: boolean;
};

export type Command = {
  id: string;
  label: string;
  menu: "File" | "Edit" | "View" | "Project" | "Build" | "Run" | "Debug" | "Help" | null;
  shortcut?: string;
  section: number;
  whenTyping?: boolean;
};

export type Layout = {
  sidebarWidth: number;
  rightWidth: number;
  bottomHeight: number;
  machineHeight: number;
  sidebarOpen: boolean;
  rightOpen: boolean;
  bottomOpen: boolean;
  bottomTab: BottomTab;
  scale: ScaleMode;
};

export type ExplainedError = {
  title: string;
  recovery: string;
  detail: string;
  category: "Assembler" | "Compiler" | "Runtime" | "Infrastructure";
};

export type DiagnosticLike = {
  severity: string;
  message: string;
  span: { file: string; start_line: number; start_column: number } | null;
};

export type MapEntry = {
  address: number;
  length: number;
  file: string;
  start_line: number;
};

export type MachineConfig = {
  id: string;
  name: string;
  architectures: string[];
  backends: string[];
  toolchains: string[];
};

export type PlatformInfo = {
  id: string;
  name: string;
  machine_configs: MachineConfig[];
  toolchains: string[];
};

export const DEFAULT_LAYOUT: Layout = {
  sidebarWidth: 248,
  rightWidth: 300,
  bottomHeight: 188,
  machineHeight: 228,
  sidebarOpen: true,
  rightOpen: true,
  bottomOpen: false,
  bottomTab: "output",
  scale: "fit",
};

export const COMMANDS: Command[] = [
  { id: "file.newProject", label: "New Project…", menu: "File", shortcut: "Ctrl+Shift+N", section: 0 },
  { id: "file.newFile", label: "New File…", menu: "File", shortcut: "Ctrl+N", section: 0 },
  { id: "file.openProject", label: "Open Project…", menu: "File", shortcut: "Ctrl+O", section: 0 },
  { id: "file.save", label: "Save", menu: "File", shortcut: "Ctrl+S", section: 1, whenTyping: true },
  { id: "file.saveAll", label: "Save All", menu: "File", shortcut: "Ctrl+Shift+S", section: 1, whenTyping: true },
  { id: "file.closeProject", label: "Close Project", menu: "File", section: 2 },
  { id: "edit.undo", label: "Undo", menu: "Edit", shortcut: "Ctrl+Z", section: 0, whenTyping: true },
  { id: "edit.redo", label: "Redo", menu: "Edit", shortcut: "Ctrl+Shift+Z", section: 0, whenTyping: true },
  { id: "edit.find", label: "Find…", menu: "Edit", shortcut: "Ctrl+F", section: 1, whenTyping: true },
  { id: "edit.palette", label: "Command Palette…", menu: "Edit", shortcut: "Ctrl+Shift+P", section: 1, whenTyping: true },
  { id: "edit.quickOpen", label: "Go to File…", menu: "Edit", shortcut: "Ctrl+P", section: 1, whenTyping: true },
  { id: "view.explorer", label: "Toggle Explorer", menu: "View", shortcut: "Ctrl+B", section: 0 },
  { id: "view.debug", label: "Toggle Debugger", menu: "View", shortcut: "Ctrl+Shift+D", section: 0 },
  { id: "view.problems", label: "Problems", menu: "View", shortcut: "Ctrl+Shift+M", section: 1 },
  { id: "view.output", label: "Build Output", menu: "View", section: 1 },
  { id: "view.terminal", label: "Terminal", menu: "View", shortcut: "Ctrl+`", section: 1 },
  { id: "view.debugConsole", label: "Debug Console", menu: "View", section: 1 },
  { id: "view.resetLayout", label: "Reset Layout", menu: "View", section: 2 },
  { id: "project.newFile", label: "New File…", menu: "Project", section: 0 },
  { id: "project.rename", label: "Rename File…", menu: "Project", section: 0 },
  { id: "project.delete", label: "Delete File…", menu: "Project", section: 0 },
  { id: "build.build", label: "Build Project", menu: "Build", shortcut: "Ctrl+Shift+B", section: 0, whenTyping: true },
  { id: "run.run", label: "Run", menu: "Run", shortcut: "F5", section: 0, whenTyping: true },
  { id: "run.continue", label: "Continue", menu: "Run", shortcut: "F8", section: 0, whenTyping: true },
  { id: "run.pause", label: "Pause", menu: "Run", shortcut: "F6", section: 0, whenTyping: true },
  { id: "run.restart", label: "Restart", menu: "Run", shortcut: "Ctrl+Shift+F5", section: 0, whenTyping: true },
  { id: "run.stop", label: "Stop", menu: "Run", shortcut: "Shift+F5", section: 0, whenTyping: true },
  { id: "run.sessions", label: "Sessions…", menu: "Run", section: 1 },
  { id: "debug.step", label: "Step Instruction", menu: "Debug", shortcut: "F10", section: 0, whenTyping: true },
  { id: "debug.stepCycles", label: "Step Cycles", menu: "Debug", section: 0 },
  { id: "debug.stepFrames", label: "Step Frame", menu: "Debug", shortcut: "F11", section: 0, whenTyping: true },
  { id: "debug.breakpoint", label: "Add Breakpoint…", menu: "Debug", section: 1 },
  { id: "help.shortcuts", label: "Keyboard Shortcuts", menu: "Help", section: 0 },
  { id: "help.about", label: "About OpenRetroIDE", menu: "Help", section: 0 },
];

export function isStale(ctx: RunContext): boolean {
  return ctx.dirtyCount > 0 || ctx.sourceRevision !== ctx.builtRevision;
}

export function sessionMatchesBuild(ctx: RunContext): boolean {
  return (
    ctx.session !== null &&
    ctx.session !== "Terminated" &&
    ctx.buildOk === true &&
    !isStale(ctx) &&
    ctx.sessionRevision === ctx.builtRevision
  );
}

export type ActionPlan =
  | { kind: "blocked"; reason: string }
  | { kind: "start-current" }
  | { kind: "rebuild-and-start" }
  | { kind: "continue" }
  | { kind: "pause" }
  | { kind: "stop" }
  | { kind: "restart" }
  | { kind: "step"; unit: "instruction" | "cycles" | "frames" }
  | { kind: "rebuild-and-step"; unit: "instruction" | "cycles" | "frames" };

export function planAction(
  intent: "run" | "continue" | "pause" | "stop" | "restart" | "step" | "stepCycles" | "stepFrames",
  ctx: RunContext,
): ActionPlan {
  if (!ctx.hasProject) {
    return { kind: "blocked", reason: "Open or create a project first." };
  }
  if (ctx.busy) {
    return { kind: "blocked", reason: "Wait for the current operation to finish." };
  }
  if (intent === "run") {
    if (ctx.session === "Running") {
      return { kind: "blocked", reason: "The program is already running. Pause it or stop it first." };
    }
    if (sessionMatchesBuild(ctx)) return { kind: "start-current" };
    return { kind: "rebuild-and-start" };
  }
  if (intent === "continue") {
    if (ctx.session !== "Paused" && ctx.session !== "Created") {
      return { kind: "blocked", reason: "Continue is available when the program is paused." };
    }
    if (ctx.buildOk === false || isStale(ctx) || !sessionMatchesBuild(ctx)) {
      return {
        kind: "blocked",
        reason: "The loaded program is out of date or the last build failed. Use Run to build again. It was not continued.",
      };
    }
    return { kind: "continue" };
  }
  if (intent === "pause") {
    if (ctx.session !== "Running") {
      return { kind: "blocked", reason: "Pause is available while the program is running." };
    }
    return { kind: "pause" };
  }
  if (intent === "stop") {
    if (!ctx.session || ctx.session === "Terminated") {
      return { kind: "blocked", reason: "Nothing is running." };
    }
    return { kind: "stop" };
  }
  if (intent === "restart") {
    return { kind: "restart" };
  }
  const unit = intent === "stepCycles" ? "cycles" : intent === "stepFrames" ? "frames" : "instruction";
  const needed: StepUnit = unit === "cycles" ? "VirtualCycles" : unit === "frames" ? "Frames" : "Instruction";
  if (ctx.session && ctx.stepUnits.length > 0 && !ctx.stepUnits.includes(needed)) {
    return { kind: "blocked", reason: "This machine does not support that step." };
  }
  if (ctx.session === "Running") {
    return { kind: "blocked", reason: "Pause the program before stepping." };
  }
  if (sessionMatchesBuild(ctx)) return { kind: "step", unit };
  return { kind: "rebuild-and-step", unit };
}

export function commandState(id: string, ctx: RunContext): { enabled: boolean; reason?: string } {
  const blocked = (reason: string) => ({ enabled: false, reason });
  if (ctx.busy && !id.startsWith("view.") && !id.startsWith("help.") && id !== "edit.palette") {
    return blocked("Wait for the current operation to finish.");
  }
  switch (id) {
    case "file.newFile":
    case "project.newFile":
    case "file.save":
    case "file.saveAll":
    case "file.closeProject":
    case "project.rename":
    case "project.delete":
    case "build.build":
    case "edit.find":
    case "edit.undo":
    case "edit.redo":
    case "edit.quickOpen":
      if (!ctx.hasProject) return blocked("Open or create a project first.");
      break;
    default:
      break;
  }
  if ((id === "file.save" || id === "project.rename" || id === "project.delete" || id === "edit.find" || id === "edit.undo" || id === "edit.redo") && !ctx.hasActiveFile) {
    return blocked("Open a source file first.");
  }
  if (id === "file.save" && ctx.dirtyCount === 0) {
    return blocked("The open file has no unsaved changes.");
  }
  if (id === "file.saveAll" && ctx.dirtyCount === 0) {
    return blocked("There are no unsaved changes.");
  }
  const intent =
    id === "run.run" ? "run"
    : id === "run.continue" ? "continue"
    : id === "run.pause" ? "pause"
    : id === "run.stop" ? "stop"
    : id === "run.restart" ? "restart"
    : id === "debug.step" ? "step"
    : id === "debug.stepCycles" ? "stepCycles"
    : id === "debug.stepFrames" ? "stepFrames"
    : null;
  if (intent) {
    const plan = planAction(intent, ctx);
    if (plan.kind === "blocked") return blocked(plan.reason);
  }
  if (id === "debug.breakpoint") {
    if (!ctx.hasProject) return blocked("Open or create a project first.");
    if (!ctx.canBreak && ctx.session) return blocked("This machine does not support breakpoints.");
  }
  return { enabled: true };
}

export function explainStop(reason: string, pc?: string): string {
  const where = pc ? ` at ${pc}` : "";
  switch (reason) {
    case "Paused":
      return `Paused${where}.`;
    case "Breakpoint":
      return `Stopped at a breakpoint${where}.`;
    case "Watchpoint":
      return `Stopped because watched memory changed${where}.`;
    case "Halted":
      return `The CPU halted${where}.`;
    case "BudgetExhausted":
      return `Stopped because the run limit was reached${where}.`;
    case "Cancelled":
      return `The run was cancelled${where}.`;
    case "Condition":
      return `Stopped because a run condition was met${where}.`;
    case "Terminated":
      return "The session has ended.";
    default:
      return `Stopped (${reason})${where}.`;
  }
}

export function explainError(raw: string, toolchain?: string): ExplainedError {
  const detail = raw.replace(/^Error:\s*/, "").trim() || "Unknown error";
  const lower = detail.toLowerCase();
  const assembler = !toolchain || toolchain.includes("asm");
  const category: ExplainedError["category"] = lower.includes("manifest") || lower.includes("io error") || lower.includes("folder picker") || lower.includes("zenity") || lower.includes("not a function") || lower.includes("invoke")
    ? "Infrastructure"
    : lower.includes("build failed") || lower.includes("was not started") || lower.includes("asm")
      ? assembler ? "Assembler" : "Compiler"
      : lower.includes("session") || lower.includes("capability") || lower.includes("register") || lower.includes("memory") || lower.includes("backend") || lower.includes("invalid state") || lower.includes("breakpoint")
        ? "Runtime"
        : "Infrastructure";

  const rules: Array<[RegExp, string, string]> = [
    [/build failed|was not started/i, "The build failed", "Open Problems, fix the listed lines, and build again. The previous program was not started."],
    [/unknown session/i, "That session is no longer available", "Run the project again to start a new program."],
    [/not execution owner|already has an owner/i, "This window is only watching the session", "Run the project from this window to control execution."],
    [/unsupported capability/i, "This machine does not support that action", "Use the panels that match this machine. A text program uses the terminal; a graphics program uses the display."],
    [/invalid state/i, "That action does not apply to the current execution state", "Pause a running program before stepping, or use Run to start it again."],
    [/session .* terminated|session terminated/i, "The program has stopped", "Use Run to build and start it again."],
    [/unmapped memory/i, "That memory address is outside this machine", "Enter an address inside the machine's memory."],
    [/read-only memory/i, "That memory cannot be changed", "Choose a writable address."],
    [/unknown register/i, "That register does not exist on this machine", "Use a register shown in the debugger."],
    [/unknown platform|unknown backend|unknown toolchain/i, "This project uses a platform this build does not include", "Open a CHIP-8, CP/M or ZX Spectrum project, or create a new one."],
    [/manifest parse|invalid manifest|manifest version/i, "The project file could not be read", "Open retroide.toml and fix it, or create a new project."],
    [/escapes project|outside the project|path escapes/i, "That path is outside the project", "Choose a file inside the project folder."],
    [/already exists/i, "That name is already in use", "Choose a different name."],
    [/file not found|no such file/i, "The file could not be found", "Check the path and try again."],
    [/folder picker|zenity/i, "The folder picker could not open", "Type the folder path instead."],
    [/not a function|reading 'invoke'|__TAURI/i, "The desktop host is not available", "Start OpenRetroIDE from the application window."],
  ];
  for (const [pattern, title, recovery] of rules) {
    if (pattern.test(detail)) return { title, recovery, detail, category };
  }
  const first = detail.split("\n")[0] ?? detail;
  return {
    title: first.length > 90 ? `${first.slice(0, 87)}…` : first,
    recovery: "Read the technical details, correct the cause, and try the action again.",
    detail,
    category,
  };
}

export function countDiagnostics(diagnostics: DiagnosticLike[]): { errors: number; warnings: number } {
  let errors = 0;
  let warnings = 0;
  for (const diagnostic of diagnostics) {
    if (diagnostic.severity === "Error") errors += 1;
    else if (diagnostic.severity === "Warning") warnings += 1;
  }
  return { errors, warnings };
}

export function filterProblems<T extends { severity: string }>(items: T[], filter: ProblemFilter): T[] {
  if (filter === "errors") return items.filter((item) => item.severity === "Error");
  if (filter === "warnings") return items.filter((item) => item.severity === "Warning");
  return items;
}

export function filterLines(lines: string[], query: string): string[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return lines;
  return lines.filter((line) => line.toLowerCase().includes(needle));
}

export function filterCommands(commands: Command[], query: string): Command[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return commands;
  return commands.filter((command) => `${command.label} ${command.menu ?? ""} ${command.shortcut ?? ""}`.toLowerCase().includes(needle));
}

export function changedRegisterIds(
  previous: Array<{ id: string; value: string }> | null,
  next: Array<{ id: string; value: string }>,
): string[] {
  if (!previous) return [];
  const before = new Map(previous.map((item) => [item.id, item.value]));
  return next.filter((item) => before.get(item.id) !== item.value).map((item) => item.id);
}

function sameSource(left: string, right: string): boolean {
  const a = left.replace(/\\/g, "/");
  const b = right.replace(/\\/g, "/");
  return a === b || a.endsWith(`/${b}`) || b.endsWith(`/${a}`);
}

export function addressForLine(map: MapEntry[], file: string, line: number): number | null {
  const hit = map.find((entry) => sameSource(entry.file, file) && entry.start_line === line);
  return hit ? hit.address : null;
}

export function lineForAddress(map: MapEntry[], address: number): { file: string; line: number } | null {
  const hit = map.find((entry) => address >= entry.address && address < entry.address + Math.max(1, entry.length));
  return hit ? { file: hit.file, line: hit.start_line } : null;
}

export function sessionHeadline(state: string | null | undefined, stopText: string | null): string {
  if (!state) return "Run or step to start a session.";
  if (state === "Running") return "Running.";
  if (stopText) return stopText;
  if (state === "Paused") return "Paused.";
  if (state === "Terminated") return "The session has ended.";
  return "Ready to run.";
}

export function normalizeProjectPath(path: string): string {
  const absolute = path.startsWith("/");
  const parts: string[] = [];
  for (const part of path.replace(/\\/g, "/").split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") parts.pop();
    else parts.push(part);
  }
  const joined = parts.join("/");
  return absolute ? `/${joined}` : joined;
}

export function rememberRecent(recent: string[], path: string, limit = 8): string[] {
  const next = normalizeProjectPath(path);
  const seen = new Set<string>([next]);
  const rest: string[] = [];
  for (const item of recent) {
    const normalized = normalizeProjectPath(item);
    if (!normalized || seen.has(normalized)) continue;
    seen.add(normalized);
    rest.push(normalized);
  }
  return [next, ...rest].slice(0, limit);
}

export function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.max(0, Math.round(ms))} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

export function formatHex(value: number | bigint, width = 2): string {
  const text = BigInt(value).toString(16).toUpperCase();
  return `0x${text.padStart(width, "0")}`;
}

export function buildSummary(record: {
  ok: boolean;
  artifact: string;
  bytes: number;
  durationMs: number;
  errors: number;
  warnings: number;
}): string {
  const time = formatDuration(record.durationMs);
  if (!record.ok) {
    return `Build failed in ${time} with ${record.errors} error${record.errors === 1 ? "" : "s"} and ${record.warnings} warning${record.warnings === 1 ? "" : "s"}.`;
  }
  return `Build succeeded in ${time}. ${record.artifact} (${record.bytes} bytes).`;
}

export function fileKind(path: string, sources: string[], output: string): "project" | "source" | "binary" | "file" {
  if (path === "retroide.toml") return "project";
  if (sources.includes(path)) return "source";
  if (path === output || path.startsWith("build/")) return "binary";
  return "file";
}

export function clampLayout(layout: Layout, viewportWidth: number, viewportHeight: number): Layout {
  const maxSidebar = Math.max(180, Math.min(420, viewportWidth - 520));
  const maxRight = Math.max(220, Math.min(480, viewportWidth - 520));
  const maxBottom = Math.max(120, Math.floor(viewportHeight * 0.55));
  const maxMachine = Math.max(140, Math.floor(viewportHeight * 0.6));
  return {
    ...layout,
    sidebarWidth: Math.min(maxSidebar, Math.max(180, layout.sidebarWidth)),
    rightWidth: Math.min(maxRight, Math.max(220, layout.rightWidth)),
    bottomHeight: Math.min(maxBottom, Math.max(120, layout.bottomHeight)),
    machineHeight: Math.min(maxMachine, Math.max(140, layout.machineHeight)),
  };
}

export function parseLayout(raw: string | undefined): Layout {
  if (!raw) return { ...DEFAULT_LAYOUT };
  try {
    const parsed = JSON.parse(raw) as Partial<Layout>;
    return clampLayout({ ...DEFAULT_LAYOUT, ...parsed }, 1440, 900);
  } catch {
    return { ...DEFAULT_LAYOUT };
  }
}

export function eventShortcut(event: {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}): string | null {
  if (event.altKey) return null;
  const mod = event.ctrlKey || event.metaKey;
  let key = event.key;
  if (key === " ") return null;
  if (key.length === 1) key = key.toUpperCase();
  if (key === "Dead") return null;
  const parts: string[] = [];
  if (mod) parts.push("Ctrl");
  if (event.shiftKey) parts.push("Shift");
  if (!mod && !key.startsWith("F") && key !== "Escape") return null;
  if (mod && key === "SHIFT") return null;
  parts.push(key === "`" ? "`" : key);
  return parts.join("+");
}

export function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

export function defaultCombo(platforms: PlatformInfo[]): {
  platform: PlatformInfo;
  machine: MachineConfig;
  architecture: string;
  backend: string;
  toolchain: string;
} | null {
  const platform = platforms[0];
  const machine = platform?.machine_configs[0];
  if (!platform || !machine) return null;
  const architecture = machine.architectures[0];
  const backend = machine.backends[0];
  const toolchain = machine.toolchains[0];
  if (!architecture || !backend || !toolchain) return null;
  return { platform, machine, architecture, backend, toolchain };
}

export function architecturesFor(machine: MachineConfig | undefined): string[] {
  return machine?.architectures ?? [];
}
