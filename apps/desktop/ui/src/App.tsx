import { useCallback, useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import Editor from "@monaco-editor/react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { API_VERSION, type Diagnostic, type SessionInfo, type SessionState } from "./generated/retro-api";
import { Icon } from "./ide/icons";
import {
  COMMANDS,
  DEFAULT_LAYOUT,
  addressForLine,
  buildSummary,
  changedRegisterIds,
  clampLayout,
  commandState,
  countDiagnostics,
  defaultCombo,
  eventShortcut,
  explainError,
  explainStop,
  fileKind,
  filterCommands,
  filterLines,
  filterProblems,
  formatHex,
  isTypingTarget,
  lineForAddress,
  parseLayout,
  planAction,
  rememberRecent,
  sessionHeadline,
  type BottomTab,
  type ExplainedError,
  type Layout,
  type MapEntry,
  type PlatformInfo,
  type ProblemFilter,
  type RunContext,
  type ScaleMode,
} from "./ide/model";

type ProjectFile = { path: string; content: string };
type Artifact = { path: string; bytes: number };
type ProjectPayload = {
  root: string;
  manifest: {
    project: { name: string; platform: string; architecture: string; machine: string; backend: string; toolchain: string };
    build: { sources: string[]; output: string; origin?: number | null };
  };
  files: ProjectFile[];
  artifacts: Artifact[];
  skipped: Array<{ path: string; reason: string }>;
};
type BuildResult = {
  ok: boolean;
  artifact: string;
  bytes: number;
  diagnostics: Diagnostic[];
  stdout: string;
  stderr: string;
  source_map: MapEntry[];
};
type SessionCreated = {
  session_id: string;
  info: SessionInfo;
  artifact?: string | null;
  bytes?: number;
  source_map?: MapEntry[];
};
type SessionSummary = { session_id: string; info: SessionInfo };
type ExampleProject = { name: string; platform: string; architecture: string; path: string };
type RegisterView = { id: string; name: string; value: number | bigint; bit_width: number };
type CpuView = { pc: number | bigint; halted: boolean; registers: RegisterView[] };
type Disasm = { instructions: Array<{ address: number | bigint; text: string; source: { file: string; start_line: number } | null }> };
type Breakpoint = { id: number | bigint; spec: { address: number | bigint; space: string } };
type BuildRecord = {
  ok: boolean;
  artifact: string;
  bytes: number;
  durationMs: number;
  stdout: string;
  stderr: string;
  errors: number;
  warnings: number;
};
type Settings = {
  theme: string;
  recent_projects: string[];
  default_clock_mode: string | null;
  layout: Record<string, string>;
};
type Dialog =
  | { kind: "unsaved"; resolve: (choice: "save" | "discard" | "cancel") => void }
  | { kind: "confirm"; title: string; message: string; confirmLabel: string; danger?: boolean; resolve: (ok: boolean) => void }
  | { kind: "prompt"; title: string; label: string; value: string; checkbox?: string; resolve: (value: string | null, checked: boolean) => void }
  | { kind: "shortcuts" }
  | { kind: "about" }
  | { kind: "sessions" }
  | { kind: "wizard" }
  | { kind: "palette"; mode: "commands" | "files" };

const basename = (path: string) => path.split("/").pop() ?? path;
const errorText = (error: unknown) => (typeof error === "string" ? error : error instanceof Error ? error.message : String(error));
const asNumber = (value: number | bigint) => Number(value);

function registerRetroAssembly(monaco: any) {
  if (monaco.languages.getLanguages().some((language: any) => language.id === "retro-asm")) return;
  monaco.languages.register({ id: "retro-asm" });
  monaco.languages.setMonarchTokensProvider("retro-asm", {
    ignoreCase: true,
    keywords: ["CLS", "RET", "JP", "CALL", "SE", "SNE", "LD", "ADD", "OR", "AND", "XOR", "SUB", "SUBN", "SHR", "SHL", "RND", "DRW", "SKP", "SKNP", "SYS", "ORG", "EQU", "DB", "DW", "DS", "END", "MVI", "LXI", "STAX", "LDAX", "INX", "DCX", "DAD", "INR", "DCR", "MOV", "RLC", "RRC", "RAL", "RAR", "DAA", "CMA", "STC", "CMC", "HLT", "NOP", "JMP", "PUSH", "POP", "XTHL", "PCHL", "XCHG", "OUT", "IN", "DI", "EI", "ADI", "ACI", "SUI", "SBI", "ANI", "XRI", "ORI", "CPI", "HALT", "JR"],
    tokenizer: {
      root: [
        [/;.*$/, "comment"],
        [/^[A-Za-z_.][A-Za-z0-9_.]*:/, "type.identifier"],
        [/\.(org|equ|db|dw|ds|sprite|end)\b/i, "keyword.directive"],
        [/\b0x[0-9a-fA-F]+\b|\b[0-9a-fA-F]+[hH]\b|\b[01]+[bB]\b|\b\d+\b/, "number"],
        [/[A-Za-z_.][A-Za-z0-9_.]*/, { cases: { "@keywords": "keyword", "@default": "identifier" } }],
        [/[,]/, "delimiter"],
      ],
    },
  });
  monaco.editor.defineTheme("retro-dark", {
    base: "vs-dark",
    inherit: true,
    rules: [
      { token: "comment", foreground: "8aa0b4" },
      { token: "keyword", foreground: "8fd0ff" },
      { token: "keyword.directive", foreground: "e2c27a" },
      { token: "number", foreground: "e2c27a" },
      { token: "type.identifier", foreground: "6dce9a" },
    ],
    colors: {
      "editor.background": "#0e141b",
      "editor.foreground": "#e7eef6",
      "editorLineNumber.foreground": "#6d8296",
      "editorLineNumber.activeForeground": "#d5e2ee",
      "editor.lineHighlightBackground": "#172230",
      "editorCursor.foreground": "#8fd0ff",
      "editor.selectionBackground": "#1d4d73",
      "editorGutter.background": "#0e141b",
      "editorWidget.background": "#151e28",
      "editorWidget.border": "#2a3b4c",
    },
  });
}

function hasCapability(info: SessionInfo | null, kind: string): boolean {
  return !!info?.capabilities.entries.some((entry) => entry.kind === kind && entry.availability.state === "available");
}

export default function App() {
  const [platforms, setPlatforms] = useState<PlatformInfo[]>([]);
  const [examples, setExamples] = useState<ExampleProject[]>([]);
  const [recent, setRecent] = useState<string[]>([]);
  const [defaultDir, setDefaultDir] = useState("");
  const [layout, setLayout] = useState<Layout>(DEFAULT_LAYOUT);
  const [projectPath, setProjectPath] = useState<string | null>(null);
  const [project, setProject] = useState<ProjectPayload | null>(null);
  const [fileContents, setFileContents] = useState<Record<string, string>>({});
  const [savedContents, setSavedContents] = useState<Record<string, string>>({});
  const [openFiles, setOpenFiles] = useState<string[]>([]);
  const [activeFile, setActiveFile] = useState<string | null>(null);
  const [inspecting, setInspecting] = useState<string | null>(null);
  const [dirty, setDirty] = useState<Set<string>>(new Set());
  const [expanded, setExpanded] = useState<Set<string>>(new Set(["/src"]));
  const [diagnostics, setDiagnostics] = useState<Diagnostic[]>([]);
  const [buildRecord, setBuildRecord] = useState<BuildRecord | null>(null);
  const [outputLines, setOutputLines] = useState<string[]>([]);
  const [debugLines, setDebugLines] = useState<string[]>([]);
  const [panelQuery, setPanelQuery] = useState("");
  const [problemFilter, setProblemFilter] = useState<ProblemFilter>("all");
  const [status, setStatus] = useState("Ready");
  const [failure, setFailure] = useState<ExplainedError | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [sessionInfo, setSessionInfo] = useState<SessionInfo | null>(null);
  const [sessionArtifact, setSessionArtifact] = useState<string | null>(null);
  const [registers, setRegisters] = useState<CpuView | null>(null);
  const [previousRegisters, setPreviousRegisters] = useState<Array<{ id: string; value: string }> | null>(null);
  const [memoryAddress, setMemoryAddress] = useState("0x200");
  const [memoryLength, setMemoryLength] = useState("64");
  const [memoryHex, setMemoryHex] = useState("");
  const [disassembly, setDisassembly] = useState<Disasm | null>(null);
  const [followPc, setFollowPc] = useState(true);
  const [breakpoints, setBreakpoints] = useState<Breakpoint[]>([]);
  const [sourceMap, setSourceMap] = useState<MapEntry[]>([]);
  const [stopText, setStopText] = useState<string | null>(null);
  const [sourceRevision, setSourceRevision] = useState(0);
  const [builtRevision, setBuiltRevision] = useState(0);
  const [sessionRevision, setSessionRevision] = useState(0);
  const [lastBuildOk, setLastBuildOk] = useState<boolean | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const [menu, setMenu] = useState<string | null>(null);
  const [paletteQuery, setPaletteQuery] = useState("");
  const [paletteIndex, setPaletteIndex] = useState(0);
  const [sections, setSections] = useState<Record<string, boolean>>({
    registers: true,
    memory: true,
    disassembly: true,
    breakpoints: true,
    input: true,
    details: false,
  });
  const [cursor, setCursor] = useState({ line: 1, column: 1 });
  const [fit, setFit] = useState(2);
  const [fileMenu, setFileMenu] = useState<{ x: number; y: number; path: string } | null>(null);
  const [wizard, setWizard] = useState({
    platform: "",
    machine: "",
    architecture: "",
    backend: "",
    toolchain: "",
    template: "hello",
    name: "",
    location: "",
    templates: [] as Array<{ id: string; label: string; description: string }>,
  });

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const machineRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<HTMLDivElement | null>(null);
  const outputLogRef = useRef<HTMLDivElement | null>(null);
  const debugLogRef = useRef<HTMLDivElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const editorRef = useRef<any>(null);
  const monacoRef = useRef<any>(null);
  const decoRef = useRef<string[]>([]);
  const sessionRef = useRef<string | null>(null);
  const projectPathRef = useRef<string | null>(null);
  const contentsRef = useRef(fileContents);
  const dirtyRef = useRef(dirty);
  const sourceRevisionRef = useRef(0);
  const builtRevisionRef = useRef(0);
  const sessionRevisionRef = useRef(0);
  const lastBuildOkRef = useRef<boolean | null>(null);
  const sessionInfoRef = useRef<SessionInfo | null>(null);
  const followPcRef = useRef(true);
  const memoryAddressRef = useRef(memoryAddress);
  const pollErrorRef = useRef(false);
  const pendingReveal = useRef<{ file: string; line: number } | null>(null);
  const sourceMapRef = useRef<MapEntry[]>([]);
  const activeFileRef = useRef<string | null>(null);
  const keptBreakpoints = useRef<number[]>([]);
  const toggleBreakpointRef = useRef<(address: number) => Promise<void>>(async () => {});
  const layoutReady = useRef(false);
  const reportErrorRef = useRef<(error: unknown, reveal?: BottomTab) => void>(() => {});
  const tickRef = useRef(0);

  contentsRef.current = fileContents;
  dirtyRef.current = dirty;
  projectPathRef.current = projectPath;
  sessionRef.current = sessionId;
  sessionInfoRef.current = sessionInfo;
  followPcRef.current = followPc;
  memoryAddressRef.current = memoryAddress;
  sourceRevisionRef.current = sourceRevision;
  builtRevisionRef.current = builtRevision;
  sessionRevisionRef.current = sessionRevision;
  lastBuildOkRef.current = lastBuildOk;
  sourceMapRef.current = sourceMap;
  activeFileRef.current = activeFile;

  const counts = countDiagnostics(diagnostics);
  const display = sessionInfo?.capabilities.display ?? null;
  const stepUnits = sessionInfo?.capabilities.execution?.step_units ?? [];
  const context: RunContext = {
    hasProject: !!project,
    hasActiveFile: !!activeFile,
    dirtyCount: dirty.size,
    session: sessionInfo?.state ?? null,
    buildOk: lastBuildOk,
    sourceRevision,
    builtRevision,
    sessionRevision,
    busy: !!busy,
    stepUnits,
    canBreak: !sessionInfo || hasCapability(sessionInfo, "Breakpoints"),
  };

  const appendOutput = useCallback((line: string) => {
    setOutputLines((prev) => [...prev.slice(-4000), line]);
  }, []);
  const appendDebug = useCallback((line: string) => {
    setDebugLines((prev) => [...prev.slice(-4000), line]);
  }, []);

  const reportError = useCallback((error: unknown, reveal: BottomTab = "output") => {
    const explained = explainError(errorText(error), project?.manifest.project.toolchain);
    setFailure(explained);
    setStatus(explained.title);
    appendOutput(`${explained.category}: ${explained.title}`);
    appendOutput(explained.detail);
    setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: reveal }));
  }, [appendOutput, project]);
  reportErrorRef.current = reportError;

  const persist = useCallback(async (nextRecent: string[], nextLayout: Layout) => {
    try {
      await invoke("save_settings", {
        settings: {
          theme: "dark",
          recent_projects: nextRecent,
          default_clock_mode: "unrestricted",
          layout: { workspace: JSON.stringify(nextLayout) },
        },
      });
    } catch (error) {
      reportError(error);
    }
  }, [reportError]);

  useEffect(() => {
    let alive = true;
    void (async () => {
      try {
        const settings = await invoke<Settings>("load_settings");
        if (!alive) return;
        const loadedRecent = settings.recent_projects ?? [];
        setRecent(loadedRecent[0] ? rememberRecent(loadedRecent.slice(1), loadedRecent[0]) : []);
        setLayout(clampLayout(parseLayout(settings.layout?.workspace), window.innerWidth, window.innerHeight));
      } catch (error) {
        if (alive) reportErrorRef.current(error);
      }
      if (!alive) return;
      layoutReady.current = true;
      try {
        const catalog = await invoke<{ platforms: PlatformInfo[]; error?: string }>("platforms");
        if (!alive) return;
        if (catalog.error) throw catalog.error;
        setPlatforms(catalog.platforms ?? []);
      } catch (error) {
        if (alive) reportErrorRef.current(error);
      }
      try {
        const listed = await invoke<{ examples: ExampleProject[] }>("list_examples");
        if (alive) setExamples(listed.examples ?? []);
      } catch (error) {
        if (alive) reportErrorRef.current(error);
      }
      try {
        const dir = await invoke<string>("default_projects_dir");
        if (alive) setDefaultDir(dir);
      } catch (error) {
        if (alive) reportErrorRef.current(error);
      }
    })();
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    if (!layoutReady.current) return;
    const timer = window.setTimeout(() => { void persist(recent, layout); }, 400);
    return () => window.clearTimeout(timer);
  }, [layout, persist, recent]);

  useEffect(() => {
    const onResize = () => setLayout((prev) => clampLayout(prev, window.innerWidth, window.innerHeight));
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    if (!termRef.current) return;
    if (!terminalRef.current) {
      const term = new Terminal({
        convertEol: true,
        cursorBlink: true,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
        fontSize: 13,
        lineHeight: 1.35,
        scrollback: 4000,
        theme: { background: "#0b1016", foreground: "#dbe6f0", cursor: "#8fd0ff", selectionBackground: "#24445c" },
      });
      const addon = new FitAddon();
      term.loadAddon(addon);
      term.open(termRef.current);
      term.onData((data) => {
        const sid = sessionRef.current;
        if (!sid) return;
        invoke("session_terminal_input", { sessionId: sid, text: data }).catch((error) => {
          appendDebug(`Terminal input failed: ${errorText(error)}`);
        });
      });
      terminalRef.current = term;
      fitRef.current = addon;
    } else if (terminalRef.current.element?.parentElement !== termRef.current) {
      termRef.current.replaceChildren();
      terminalRef.current.open(termRef.current);
    }
    const timer = window.setTimeout(() => fitRef.current?.fit(), 40);
    return () => window.clearTimeout(timer);
  }, [appendDebug, layout.bottomOpen, layout.bottomTab, layout.bottomHeight]);

  useEffect(() => {
    const onResize = () => fitRef.current?.fit();
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
    };
  }, []);

  useEffect(() => {
    return () => {
      terminalRef.current?.dispose();
      terminalRef.current = null;
      fitRef.current = null;
    };
  }, []);

  useEffect(() => {
    const element = machineRef.current;
    if (!element || !display) return;
    const update = () => setFit(fitScale(element, display.width, display.height));
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, [display, sessionId, layout.machineHeight, layout.scale]);

  const confirmUnsaved = useCallback(() => {
    if (dirtyRef.current.size === 0) return Promise.resolve(true);
    return new Promise<boolean>((resolve) => {
      setDialog({
        kind: "unsaved",
        resolve: (choice) => {
          setDialog(null);
          if (choice === "cancel") resolve(false);
          else if (choice === "discard") resolve(true);
          else void saveAll().then(resolve);
        },
      });
    });
  }, []);

  const askConfirm = useCallback((title: string, message: string, confirmLabel: string, danger = false) => {
    return new Promise<boolean>((resolve) => {
      setDialog({
        kind: "confirm",
        title,
        message,
        confirmLabel,
        danger,
        resolve: (ok) => {
          setDialog(null);
          resolve(ok);
        },
      });
    });
  }, []);

  const askPrompt = useCallback((title: string, label: string, value: string, checkbox?: string) => {
    return new Promise<{ value: string; checked: boolean } | null>((resolve) => {
      setDialog({
        kind: "prompt",
        title,
        label,
        value,
        checkbox,
        resolve: (next, checked) => {
          setDialog(null);
          resolve(next == null ? null : { value: next, checked });
        },
      });
    });
  }, []);

  const bumpSource = useCallback(() => {
    sourceRevisionRef.current += 1;
    setSourceRevision(sourceRevisionRef.current);
  }, []);

  const saveAll = useCallback(async (): Promise<boolean> => {
    const path = projectPathRef.current;
    if (!path) return false;
    const files = Array.from(dirtyRef.current);
    if (files.length === 0) return true;
    try {
      for (const file of files) {
        await invoke("save_file", { path, file, content: contentsRef.current[file] ?? "" });
      }
      setSavedContents({ ...contentsRef.current });
      const cleared = new Set<string>();
      dirtyRef.current = cleared;
      setDirty(cleared);
      bumpSource();
      setStatus(files.length === 1 ? `Saved ${files[0]}` : `Saved ${files.length} files`);
      appendOutput(files.length === 1 ? `Saved ${files[0]}` : `Saved ${files.length} files`);
      return true;
    } catch (error) {
      reportError(error);
      return false;
    }
  }, [appendOutput, bumpSource, reportError]);

  const applyProject = useCallback((payload: ProjectPayload, path: string) => {
    const contents: Record<string, string> = {};
    for (const file of payload.files) contents[file.path] = file.content;
    setProject(payload);
    setProjectPath(path);
    projectPathRef.current = path;
    setFileContents(contents);
    contentsRef.current = contents;
    setSavedContents(contents);
    const cleared = new Set<string>();
    dirtyRef.current = cleared;
    setDirty(cleared);
    setOpenFiles(payload.manifest.build.sources[0] ? [payload.manifest.build.sources[0]] : []);
    setActiveFile(payload.manifest.build.sources[0] ?? null);
    setInspecting(null);
    setDiagnostics([]);
    setBuildRecord(null);
    setSourceMap([]);
    setLastBuildOk(null);
    lastBuildOkRef.current = null;
    sourceRevisionRef.current = 1;
    builtRevisionRef.current = 0;
    sessionRevisionRef.current = 0;
    setSourceRevision(1);
    setBuiltRevision(0);
    setSessionRevision(0);
    setExpanded(new Set(["/src", "/build"]));
    setMemoryAddress(formatHex(payload.manifest.build.origin ?? 0, 4));
    setMemoryHex("");
    if (payload.skipped.length) {
      for (const item of payload.skipped) appendOutput(`Not opened: ${item.path} (${item.reason})`);
      setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "output" }));
    }
  }, [appendOutput]);

  const stopSession = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      await invoke("session_terminate", { sessionId: sid });
    } catch (error) {
      appendDebug(`Stop failed: ${errorText(error)}`);
    }
    sessionRef.current = null;
    setSessionId(null);
    setSessionInfo(null);
    setSessionArtifact(null);
    setRegisters(null);
    setDisassembly(null);
    setBreakpoints([]);
    setStopText(null);
    setMemoryHex("");
    setSessionRevision(0);
    sessionRevisionRef.current = 0;
    keptBreakpoints.current = [];
  }, [appendDebug]);

  const openProjectAt = useCallback(async (path: string, skipGuard = false) => {
    if (!skipGuard && !(await confirmUnsaved())) return;
    setBusy("Opening project…");
    setStatus("Opening project…");
    try {
      const payload = await invoke<ProjectPayload>("open_project", { path });
      await stopSession();
      applyProject(payload, payload.root || path);
      const nextRecent = rememberRecent(recent, payload.root || path);
      setRecent(nextRecent);
      setFailure(null);
      setStatus(`Opened ${payload.manifest.project.name}`);
      appendOutput(`Opened ${payload.manifest.project.name} (${payload.manifest.project.platform})`);
    } catch (error) {
      reportError(error);
    } finally {
      setBusy(null);
    }
  }, [appendOutput, applyProject, confirmUnsaved, recent, reportError, stopSession]);

  const refreshDebug = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    const info = sessionInfoRef.current;
    const space = info?.capabilities.memory_spaces[0]?.id ?? "ram";
    try {
      if (!info || hasCapability(info, "CpuInspection")) {
        const cpu = await invoke<CpuView>("session_registers", { sessionId: sid });
        setRegisters((prev) => {
          if (prev) {
            setPreviousRegisters(prev.registers.map((item) => ({ id: item.id, value: formatHex(item.value, 2) })));
          }
          return cpu;
        });
        const pc = asNumber(cpu.pc);
        const address = followPcRef.current ? pc : Number.parseInt(memoryAddressRef.current.replace(/^0x/i, ""), memoryAddressRef.current.toLowerCase().startsWith("0x") ? 16 : 10) || 0;
        if (followPcRef.current) setMemoryAddress(formatHex(pc, 4));
        if (!info || hasCapability(info, "MemoryInspection")) {
          const length = Math.max(1, Math.min(4096, Number.parseInt(memoryLength, 10) || 64));
          const memory = await invoke<{ bytes: number[] }>("session_memory_read", { sessionId: sid, space, address, length });
          setMemoryHex(memory.bytes.map((byte) => byte.toString(16).padStart(2, "0")).join(" "));
        }
        if (!info || hasCapability(info, "Disassembly")) {
          const dis = await invoke<Disasm>("session_disassemble", { sessionId: sid, space, address, count: 16 });
          setDisassembly(dis);
          const current = dis.instructions.find((item) => asNumber(item.address) === pc);
          if (current?.source && info?.state !== "Running") {
            pendingReveal.current = { file: current.source.file, line: current.source.start_line };
            setOpenFiles((prev) => (prev.includes(current.source!.file) ? prev : [...prev, current.source!.file]));
            setActiveFile(current.source.file);
            setInspecting(null);
          }
        }
      }
      if (!info || hasCapability(info, "Breakpoints")) {
        const listed = await invoke<Breakpoint[]>("session_breakpoints", { sessionId: sid });
        setBreakpoints(listed);
      }
    } catch (error) {
      if (!pollErrorRef.current) {
        pollErrorRef.current = true;
        reportError(error, "debug");
      }
    }
  }, [memoryLength, reportError]);

  const drawFrame = useCallback(async () => {
    const sid = sessionRef.current;
    const canvas = canvasRef.current;
    const info = sessionInfoRef.current;
    if (!sid || !canvas || !info?.capabilities.display) return;
    try {
      const raw = await invoke<ArrayBuffer | number[]>("session_frame", { sessionId: sid });
      const bytes = raw instanceof ArrayBuffer ? new Uint8Array(raw) : new Uint8Array(raw);
      const { width, height, format } = info.capabilities.display;
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      const image = ctx.createImageData(width, height);
      const out = image.data;
      for (let i = 0; i < width * height; i++) {
        const o = i * 4;
        if (format === "Mono1") {
          const lit = ((bytes[i >> 3] ?? 0) & (0x80 >> (i % 8))) !== 0;
          out[o] = lit ? 214 : 8;
          out[o + 1] = lit ? 232 : 14;
          out[o + 2] = lit ? 245 : 20;
        } else if (format === "Rgb8") {
          out[o] = bytes[i * 3] ?? 0;
          out[o + 1] = bytes[i * 3 + 1] ?? 0;
          out[o + 2] = bytes[i * 3 + 2] ?? 0;
        } else if (format === "Gray8") {
          const gray = bytes[i] ?? 0;
          out[o] = gray;
          out[o + 1] = gray;
          out[o + 2] = gray;
        } else {
          out[o] = bytes[i * 4] ?? 0;
          out[o + 1] = bytes[i * 4 + 1] ?? 0;
          out[o + 2] = bytes[i * 4 + 2] ?? 0;
        }
        out[o + 3] = 255;
      }
      ctx.putImageData(image, 0, 0);
    } catch (error) {
      if (!pollErrorRef.current) {
        pollErrorRef.current = true;
        appendDebug(`Display update failed: ${errorText(error)}`);
      }
    }
  }, [appendDebug]);

  const pollEvents = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      const payload = await invoke<{ messages: Array<{ kind: string; seq?: number; info?: SessionInfo; payload?: { kind?: string; bytes?: number[]; state?: SessionState; reason?: string; pc?: number } }> }>("session_events", { sessionId: sid, max: 200 });
      const lines: string[] = [];
      for (const message of payload.messages) {
        if (message.kind === "event" && message.payload?.kind === "terminal_output") {
          const bytes = new Uint8Array(message.payload.bytes ?? []);
          terminalRef.current?.write(new TextDecoder().decode(bytes));
        } else if (message.kind === "event" && message.payload?.kind === "state_changed" && message.payload.state) {
          const state = message.payload.state;
          setSessionInfo((prev) => (prev ? { ...prev, state } : prev));
        } else if (message.kind === "event" && message.payload?.kind === "stopped") {
          const reason = message.payload.reason ?? "Paused";
          const pc = message.payload.pc != null ? formatHex(message.payload.pc, 4) : undefined;
          const text = explainStop(reason, pc);
          setStopText(text);
          setStatus(text);
          if (reason !== "Breakpoint" && reason !== "Watchpoint" && lines[lines.length - 1] !== text) lines.push(text);
          void refreshDebug();
        } else if (message.kind === "event" && message.payload?.kind === "breakpoint_hit") {
          const text = explainStop("Breakpoint", message.payload.pc != null ? formatHex(message.payload.pc, 4) : undefined);
          setStopText(text);
          setStatus(text);
          if (lines[lines.length - 1] !== text) lines.push(text);
          setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "debug" }));
        } else if (message.kind === "event" && message.payload?.kind === "terminated") {
          setSessionInfo((prev) => (prev ? { ...prev, state: "Terminated" } : prev));
          lines.push("The session has ended.");
        } else if (message.kind === "lagged") {
          lines.push("The debugger fell behind and is catching up.");
        } else if (message.kind === "resync" && message.info) {
          setSessionInfo(message.info);
        } else if (message.kind === "closed") {
          lines.push("The session closed.");
        }
      }
      if (lines.length) appendDebugLines(lines);
      pollErrorRef.current = false;
    } catch (error) {
      if (!pollErrorRef.current) {
        pollErrorRef.current = true;
        reportError(error, "debug");
      }
    }
    await drawFrame();
    tickRef.current += 1;
    if (tickRef.current % 4 === 0) {
      try {
        const info = await invoke<SessionInfo>("session_info", { sessionId: sid });
        setSessionInfo(info);
        sessionInfoRef.current = info;
        if (info.state !== "Running") await refreshDebug();
        else if (tickRef.current % 8 === 0) await refreshDebug();
      } catch (error) {
        if (!pollErrorRef.current) {
          pollErrorRef.current = true;
          reportError(error, "debug");
        }
      }
    }
  }, [appendDebug, drawFrame, refreshDebug, reportError]);

  function appendDebugLines(lines: string[]) {
    setDebugLines((prev) => {
      const next = [...prev];
      for (const line of lines) {
        if (next[next.length - 1] !== line) next.push(line);
      }
      return next.slice(-4000);
    });
  }

  useEffect(() => {
    if (!sessionId) return;
    const timer = window.setInterval(() => { void pollEvents(); }, 120);
    return () => window.clearInterval(timer);
  }, [pollEvents, sessionId]);

  const buildProject = useCallback(async (): Promise<boolean> => {
    const path = projectPathRef.current;
    if (!path) {
      setStatus("Open or create a project first.");
      return false;
    }
    setBusy("Building…");
    setStatus("Building…");
    const started = performance.now();
    try {
      if (!(await saveAll())) return false;
      const revision = sourceRevisionRef.current;
      const result = await invoke<BuildResult>("build_project", { path });
      const durationMs = performance.now() - started;
      const counted = countDiagnostics(result.diagnostics);
      setDiagnostics(result.diagnostics);
      setSourceMap(result.source_map ?? []);
      const record: BuildRecord = {
        ok: result.ok,
        artifact: result.artifact,
        bytes: result.bytes,
        durationMs,
        stdout: result.stdout,
        stderr: result.stderr,
        errors: counted.errors,
        warnings: counted.warnings,
      };
      setBuildRecord(record);
      appendOutput(buildSummary(record));
      if (result.stdout.trim()) appendOutput(result.stdout.trim());
      if (result.stderr.trim()) appendOutput(result.stderr.trim());
      for (const diagnostic of result.diagnostics) {
        const where = diagnostic.span ? `${diagnostic.span.file}:${diagnostic.span.start_line}:${diagnostic.span.start_column}` : "project";
        appendOutput(`${where} ${diagnostic.severity}: ${diagnostic.message}`);
      }
      if (result.ok) {
        builtRevisionRef.current = revision;
        setBuiltRevision(revision);
        lastBuildOkRef.current = true;
        setLastBuildOk(true);
        setFailure(null);
        try {
          const listed = await invoke<{ artifacts: Artifact[] }>("list_artifacts", { path });
          setProject((prev) => (prev ? { ...prev, artifacts: listed.artifacts } : prev));
        } catch (error) {
          reportError(error);
        }
        setStatus(buildSummary(record));
        setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "output" }));
        return true;
      }
      lastBuildOkRef.current = false;
      setLastBuildOk(false);
      setStatus(`${buildSummary(record)} The previous program was not started.`);
      setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "problems" }));
      return false;
    } catch (error) {
      lastBuildOkRef.current = false;
      setLastBuildOk(false);
      reportError(error, "output");
      return false;
    } finally {
      setBusy(null);
    }
  }, [appendOutput, reportError, saveAll]);

  const adoptSession = useCallback(async (created: SessionCreated) => {
    sessionRef.current = created.session_id;
    setSessionId(created.session_id);
    setSessionInfo(created.info);
    sessionInfoRef.current = created.info;
    setSessionArtifact(created.artifact ?? project?.manifest.build.output ?? null);
    if (created.source_map?.length) setSourceMap(created.source_map);
    sessionRevisionRef.current = builtRevisionRef.current;
    setSessionRevision(builtRevisionRef.current);
    setDebugLines([]);
    setStopText(null);
    terminalRef.current?.clear();
    pollErrorRef.current = false;
    if (created.info.capabilities.display) setLayout((prev) => ({ ...prev, rightOpen: true }));
    if (hasCapability(created.info, "TerminalIo") && !created.info.capabilities.display) {
      setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "terminal" }));
    }
    const space = created.info.capabilities.memory_spaces[0]?.id ?? "ram";
    for (const address of keptBreakpoints.current) {
      try {
        await invoke("session_set_breakpoint", { sessionId: created.session_id, space, address });
      } catch (error) {
        appendDebug(`Breakpoint ${formatHex(address, 4)} could not be restored: ${errorText(error)}`);
      }
    }
    await refreshDebug();
    await drawFrame();
  }, [appendDebug, drawFrame, project, refreshDebug]);

  const replaceSession = useCallback(async (): Promise<string | null> => {
    const path = projectPathRef.current;
    if (!path) return null;
    const previous = sessionRef.current;
    if (previous && sessionInfoRef.current?.state === "Running") {
      try {
        await invoke("session_pause", { sessionId: previous });
      } catch (error) {
        reportError(error, "debug");
      }
    }
    try {
      const created = await invoke<SessionCreated>("create_session", { path, clockMode: "unrestricted" });
      if (previous && previous !== created.session_id) {
        try {
          await invoke("session_terminate", { sessionId: previous });
        } catch (error) {
          appendDebug(`The previous program could not be stopped: ${errorText(error)}`);
        }
      }
      await adoptSession(created);
      appendOutput(`Loaded ${created.artifact ?? "program"}`);
      return created.session_id;
    } catch (error) {
      reportError(error, "problems");
      return null;
    }
  }, [adoptSession, appendDebug, appendOutput, reportError]);

  const startSession = useCallback(async (sid: string) => {
    try {
      await invoke("session_start", { sessionId: sid });
      const info = await invoke<SessionInfo>("session_info", { sessionId: sid });
      setSessionInfo(info);
      sessionInfoRef.current = info;
      setStopText(null);
      setStatus(`Running ${basename(sessionArtifact ?? project?.manifest.build.output ?? "program")}`);
    } catch (error) {
      reportError(error, "debug");
    }
  }, [project, reportError, sessionArtifact]);

  const runProgram = useCallback(async () => {
    const plan = planAction("run", {
      hasProject: !!projectPathRef.current,
      hasActiveFile: !!activeFile,
      dirtyCount: dirtyRef.current.size,
      session: sessionInfoRef.current?.state ?? null,
      buildOk: lastBuildOkRef.current,
      sourceRevision: sourceRevisionRef.current,
      builtRevision: builtRevisionRef.current,
      sessionRevision: sessionRevisionRef.current,
      busy: !!busy,
      stepUnits,
      canBreak: true,
    });
    if (plan.kind === "blocked") {
      setStatus(plan.reason);
      return;
    }
    if (plan.kind === "start-current" && sessionRef.current) {
      await startSession(sessionRef.current);
      return;
    }
    const ok = await buildProject();
    if (!ok) {
      setStatus("Build failed. Nothing was started.");
      return;
    }
    const sid = await replaceSession();
    if (sid) await startSession(sid);
  }, [activeFile, buildProject, busy, replaceSession, startSession, stepUnits]);

  const continueProgram = useCallback(async () => {
    const plan = planAction("continue", context);
    if (plan.kind === "blocked") {
      setStatus(plan.reason);
      return;
    }
    if (sessionRef.current) await startSession(sessionRef.current);
  }, [context, startSession]);

  const pauseProgram = useCallback(async () => {
    const plan = planAction("pause", context);
    if (plan.kind === "blocked" || !sessionRef.current) {
      setStatus(plan.kind === "blocked" ? plan.reason : "Nothing is running.");
      return;
    }
    try {
      await invoke("session_pause", { sessionId: sessionRef.current });
      const info = await invoke<SessionInfo>("session_info", { sessionId: sessionRef.current });
      setSessionInfo(info);
      await refreshDebug();
      const pc = registers ? formatHex(registers.pc, 4) : undefined;
      const text = explainStop("Paused", pc);
      setStopText(text);
      setStatus(text);
    } catch (error) {
      reportError(error, "debug");
    }
  }, [context, refreshDebug, registers, reportError]);

  const restartProgram = useCallback(async () => {
    if (!projectPathRef.current) {
      setStatus("Open or create a project first.");
      return;
    }
    if (sessionRef.current && sessionInfoRef.current?.state === "Running") {
      try {
        await invoke("session_pause", { sessionId: sessionRef.current });
      } catch (error) {
        reportError(error, "debug");
      }
    }
    const ok = await buildProject();
    if (!ok) {
      setStatus("Build failed. Execution was not restarted.");
      return;
    }
    const sid = await replaceSession();
    if (sid) await startSession(sid);
  }, [buildProject, replaceSession, reportError, startSession]);

  const stepProgram = useCallback(async (intent: "step" | "stepCycles" | "stepFrames") => {
    const plan = planAction(intent, context);
    if (plan.kind === "blocked") {
      setStatus(plan.reason);
      return;
    }
    let sid = sessionRef.current;
    if (plan.kind === "rebuild-and-step") {
      const ok = await buildProject();
      if (!ok) {
        setStatus("Build failed. Nothing was stepped.");
        return;
      }
      sid = await replaceSession();
    }
    if (!sid || (plan.kind !== "step" && plan.kind !== "rebuild-and-step")) return;
    const unit = plan.unit;
    try {
      await invoke("session_step", { sessionId: sid, unit, count: 1 });
      const info = await invoke<SessionInfo>("session_info", { sessionId: sid });
      setSessionInfo(info);
      await refreshDebug();
      await drawFrame();
      setStatus(`Stepped ${unit === "instruction" ? "one instruction" : unit === "cycles" ? "cycles" : "one frame"}`);
    } catch (error) {
      reportError(error, "debug");
    }
  }, [buildProject, context, drawFrame, refreshDebug, replaceSession, reportError]);

  const toggleBreakpoint = useCallback(async (address: number) => {
    const sid = sessionRef.current;
    if (!sid) {
      setStatus("Run or step the program before setting a breakpoint.");
      return;
    }
    const existing = breakpoints.find((item) => asNumber(item.spec.address) === address);
    try {
      if (existing) {
        await invoke("session_remove_breakpoint", { sessionId: sid, id: asNumber(existing.id) });
        setStatus(`Removed breakpoint at ${formatHex(address, 4)}`);
      } else {
        const space = sessionInfoRef.current?.capabilities.memory_spaces[0]?.id ?? "ram";
        await invoke("session_set_breakpoint", { sessionId: sid, space, address });
        setStatus(`Breakpoint set at ${formatHex(address, 4)}`);
      }
      const listed = await invoke<Breakpoint[]>("session_breakpoints", { sessionId: sid });
      setBreakpoints(listed);
      keptBreakpoints.current = listed.map((item) => asNumber(item.spec.address));
    } catch (error) {
      reportError(error, "debug");
    }
  }, [breakpoints, reportError]);
  toggleBreakpointRef.current = toggleBreakpoint;

  const openFile = useCallback((path: string) => {
    setInspecting(null);
    setOpenFiles((prev) => (prev.includes(path) ? prev : [...prev, path]));
    setActiveFile(path);
  }, []);

  const reveal = useCallback((file: string, line: number) => {
    pendingReveal.current = { file, line };
    openFile(file);
  }, [openFile]);

  useEffect(() => {
    const pending = pendingReveal.current;
    const editor = editorRef.current;
    if (!pending || !editor || activeFile !== pending.file) return;
    editor.revealLineInCenter(pending.line);
    editor.setPosition({ lineNumber: pending.line, column: 1 });
    editor.focus();
    pendingReveal.current = null;
  }, [activeFile, fileContents]);

  useEffect(() => {
    const monaco = monacoRef.current;
    const editor = editorRef.current;
    if (!monaco || !editor || !activeFile) return;
    const model = editor.getModel();
    if (!model) return;
    const markers = diagnostics.filter((item) => item.span?.file === activeFile).map((item) => ({
      severity: item.severity === "Error" ? monaco.MarkerSeverity.Error : item.severity === "Warning" ? monaco.MarkerSeverity.Warning : monaco.MarkerSeverity.Info,
      message: item.message,
      startLineNumber: item.span!.start_line,
      startColumn: Math.max(1, item.span!.start_column),
      endLineNumber: item.span!.end_line || item.span!.start_line,
      endColumn: Math.max(item.span!.end_column, item.span!.start_column + 1),
    }));
    monaco.editor.setModelMarkers(model, "retro", markers);
  }, [activeFile, diagnostics]);

  useEffect(() => {
    const editor = editorRef.current;
    const monaco = monacoRef.current;
    if (!editor || !monaco || !activeFile) return;
    const decorations: any[] = [];
    const pc = registers ? asNumber(registers.pc) : null;
    const location = pc == null ? null : lineForAddress(sourceMap, pc);
    if (location && location.file === activeFile) {
      decorations.push({
        range: new monaco.Range(location.line, 1, location.line, 1),
        options: { isWholeLine: true, className: "exec-line" },
      });
    }
    for (const breakpoint of breakpoints) {
      const mapped = lineForAddress(sourceMap, asNumber(breakpoint.spec.address));
      if (mapped && mapped.file === activeFile) {
        decorations.push({
          range: new monaco.Range(mapped.line, 1, mapped.line, 1),
          options: { glyphMarginClassName: "bp-glyph" },
        });
      }
    }
    decoRef.current = editor.deltaDecorations(decoRef.current, decorations);
  }, [activeFile, breakpoints, registers, sourceMap]);

  const closeFile = useCallback(async (path: string) => {
    if (dirtyRef.current.has(path)) {
      const choice = await new Promise<"save" | "discard" | "cancel">((resolve) => {
        setDialog({ kind: "unsaved", resolve: (value) => { setDialog(null); resolve(value); } });
      });
      if (choice === "cancel") return;
      if (choice === "save" && !(await saveAll())) return;
      if (choice === "discard") {
        setFileContents((prev) => ({ ...prev, [path]: savedContents[path] ?? prev[path] ?? "" }));
        setDirty((prev) => {
          const next = new Set(prev);
          next.delete(path);
          return next;
        });
      }
    }
    setOpenFiles((prev) => {
      const next = prev.filter((item) => item !== path);
      if (activeFile === path) setActiveFile(next[next.length - 1] ?? null);
      return next;
    });
  }, [activeFile, saveAll, savedContents]);

  const reloadFiles = useCallback(async () => {
    const path = projectPathRef.current;
    if (!path) return;
    const payload = await invoke<ProjectPayload>("open_project", { path });
    setProject(payload);
    setFileContents((prev) => {
      const next: Record<string, string> = {};
      for (const file of payload.files) next[file.path] = dirtyRef.current.has(file.path) ? (prev[file.path] ?? file.content) : file.content;
      contentsRef.current = next;
      return next;
    });
    setSavedContents((prev) => {
      const next = { ...prev };
      for (const file of payload.files) if (!dirtyRef.current.has(file.path)) next[file.path] = file.content;
      return next;
    });
  }, []);

  const createFile = useCallback(async () => {
    if (!projectPathRef.current) {
      setStatus("Open or create a project first.");
      return;
    }
    const answer = await askPrompt("New file", "Path inside the project", "src/new.asm", "Include in the build");
    if (!answer) return;
    const file = answer.value.trim();
    if (!file) {
      setStatus("Enter a file path.");
      return;
    }
    try {
      await invoke("create_project_file", { path: projectPathRef.current, file, content: "", includeInBuild: answer.checked });
      await reloadFiles();
      openFile(file);
      bumpSource();
      setStatus(`Created ${file}`);
      appendOutput(`Created ${file}`);
    } catch (error) {
      reportError(error);
    }
  }, [appendOutput, askPrompt, bumpSource, openFile, reloadFiles, reportError]);

  const renameFile = useCallback(async (from = activeFile) => {
    if (!from || !projectPathRef.current) {
      setStatus("Open a source file first.");
      return;
    }
    const answer = await askPrompt("Rename file", "New path", from);
    if (!answer) return;
    const to = answer.value.trim();
    if (!to || to === from) return;
    try {
      await invoke("rename_project_file", { path: projectPathRef.current, from, to });
      await reloadFiles();
      setOpenFiles((prev) => prev.map((item) => (item === from ? to : item)));
      if (activeFile === from) setActiveFile(to);
      bumpSource();
      setStatus(`Renamed ${from} to ${to}`);
    } catch (error) {
      reportError(error);
    }
  }, [activeFile, askPrompt, bumpSource, reloadFiles, reportError]);

  const deleteFile = useCallback(async (target = activeFile) => {
    if (!target || !projectPathRef.current) {
      setStatus("Open a source file first.");
      return;
    }
    const ok = await askConfirm("Delete file", `Delete ${target}? This cannot be undone.`, "Delete", true);
    if (!ok) return;
    try {
      await invoke("delete_project_file", { path: projectPathRef.current, file: target });
      setDirty((prev) => {
        const next = new Set(prev);
        next.delete(target);
        return next;
      });
      setOpenFiles((prev) => prev.filter((item) => item !== target));
      if (activeFile === target) setActiveFile(null);
      await reloadFiles();
      bumpSource();
      setStatus(`Deleted ${target}`);
    } catch (error) {
      reportError(error);
    }
  }, [activeFile, askConfirm, bumpSource, reloadFiles, reportError]);

  const closeProject = useCallback(async () => {
    if (!(await confirmUnsaved())) return;
    await stopSession();
    setProject(null);
    setProjectPath(null);
    setOpenFiles([]);
    setActiveFile(null);
    setInspecting(null);
    setDiagnostics([]);
    setBuildRecord(null);
    setStatus("No project open");
  }, [confirmUnsaved, stopSession]);

  const openWizard = useCallback(() => {
    const combo = defaultCombo(platforms);
    setWizard({
      platform: combo?.platform.id ?? "",
      machine: combo?.machine.id ?? "",
      architecture: combo?.architecture ?? "",
      backend: combo?.backend ?? "",
      toolchain: combo?.toolchain ?? "",
      template: "hello",
      name: "",
      location: defaultDir,
      templates: [],
    });
    setDialog({ kind: "wizard" });
  }, [defaultDir, platforms]);

  useEffect(() => {
    if (dialog?.kind !== "wizard" || !wizard.platform || !wizard.toolchain) return;
    void invoke<{ templates: Array<{ id: string; label: string; description: string }> }>("project_templates", {
      platform: wizard.platform,
      toolchain: wizard.toolchain,
    }).then((payload) => {
      setWizard((prev) => ({ ...prev, templates: payload.templates, template: payload.templates.some((item) => item.id === prev.template) ? prev.template : payload.templates[0]?.id ?? "empty" }));
    }).catch((error) => reportError(error));
  }, [dialog, reportError, wizard.platform, wizard.toolchain]);

  const createProject = useCallback(async () => {
    if (!(await confirmUnsaved())) return;
    setBusy("Creating project…");
    try {
      const created = await invoke<{ path: string }>("create_project", {
        parent: wizard.location,
        name: wizard.name,
        platform: wizard.platform,
        machine: wizard.machine,
        architecture: wizard.architecture,
        backend: wizard.backend,
        toolchain: wizard.toolchain,
        template: wizard.template,
      });
      setDialog(null);
      await openProjectAt(created.path, true);
      setStatus(`Created ${wizard.name}`);
    } catch (error) {
      reportError(error);
    } finally {
      setBusy(null);
    }
  }, [confirmUnsaved, openProjectAt, reportError, wizard]);

  const browse = useCallback(async (title: string): Promise<string | null> => {
    try {
      return await invoke<string | null>("pick_directory", { title });
    } catch (error) {
      reportError(error);
      return null;
    }
  }, [reportError]);

  const runCommand = useCallback(async (id: string) => {
    setMenu(null);
    const state = commandState(id, context);
    if (!state.enabled) {
      setStatus(state.reason ?? "That action is not available right now.");
      return;
    }
    switch (id) {
      case "file.newProject":
        openWizard();
        break;
      case "file.newFile":
      case "project.newFile":
        await createFile();
        break;
      case "file.openProject": {
        const picked = await browse("Open project");
        if (picked) await openProjectAt(picked);
        else setStatus("Open cancelled. Choose a folder that contains retroide.toml.");
        break;
      }
      case "file.save":
        if (activeFile && dirty.has(activeFile)) await saveAll();
        else await saveAll();
        break;
      case "file.saveAll":
        await saveAll();
        break;
      case "file.closeProject":
        await closeProject();
        break;
      case "edit.undo":
        editorRef.current?.trigger("keyboard", "undo", null);
        break;
      case "edit.redo":
        editorRef.current?.trigger("keyboard", "redo", null);
        break;
      case "edit.find":
        editorRef.current?.trigger("keyboard", "actions.find", null);
        break;
      case "edit.palette":
        setPaletteQuery("");
        setPaletteIndex(0);
        setDialog({ kind: "palette", mode: "commands" });
        break;
      case "edit.quickOpen":
        setPaletteQuery("");
        setPaletteIndex(0);
        setDialog({ kind: "palette", mode: "files" });
        break;
      case "view.explorer":
        setLayout((prev) => ({ ...prev, sidebarOpen: !prev.sidebarOpen }));
        break;
      case "view.debug":
        setLayout((prev) => ({ ...prev, rightOpen: !prev.rightOpen }));
        break;
      case "view.problems":
        setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "problems" }));
        break;
      case "view.output":
        setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "output" }));
        break;
      case "view.terminal":
        setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "terminal" }));
        break;
      case "view.debugConsole":
        setLayout((prev) => ({ ...prev, bottomOpen: true, bottomTab: "debug" }));
        break;
      case "view.resetLayout":
        setLayout(DEFAULT_LAYOUT);
        setStatus("Layout reset");
        break;
      case "project.rename":
        await renameFile();
        break;
      case "project.delete":
        await deleteFile();
        break;
      case "build.build":
        await buildProject();
        break;
      case "run.run":
        await runProgram();
        break;
      case "run.continue":
        await continueProgram();
        break;
      case "run.pause":
        await pauseProgram();
        break;
      case "run.restart":
        await restartProgram();
        break;
      case "run.stop":
        await stopSession();
        setStatus("Stopped");
        appendOutput("Stopped");
        break;
      case "run.sessions":
        try {
          const listed = await invoke<{ sessions: SessionSummary[] }>("list_sessions");
          setSessions(listed.sessions);
        } catch (error) {
          reportError(error);
        }
        setDialog({ kind: "sessions" });
        break;
      case "debug.step":
        await stepProgram("step");
        break;
      case "debug.stepCycles":
        await stepProgram("stepCycles");
        break;
      case "debug.stepFrames":
        await stepProgram("stepFrames");
        break;
      case "debug.breakpoint": {
        const answer = await askPrompt("Add breakpoint", "Address", memoryAddress);
        if (!answer) return;
        const text = answer.value.trim();
        const address = text.toLowerCase().startsWith("0x") ? Number.parseInt(text.slice(2), 16) : Number.parseInt(text, 10);
        if (!Number.isFinite(address)) {
          setStatus("Enter an address such as 0x20A.");
          return;
        }
        await toggleBreakpoint(address);
        break;
      }
      case "help.shortcuts":
        setDialog({ kind: "shortcuts" });
        break;
      case "help.about":
        setDialog({ kind: "about" });
        break;
      default:
        setStatus(`Unknown command ${id}`);
    }
  }, [activeFile, appendOutput, askPrompt, browse, buildProject, closeProject, context, continueProgram, createFile, deleteFile, dirty, memoryAddress, openProjectAt, openWizard, pauseProgram, renameFile, reportError, restartProgram, runProgram, saveAll, stepProgram, stopSession, toggleBreakpoint]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setMenu(null);
        setFileMenu(null);
        if (dialog && dialog.kind !== "unsaved" && dialog.kind !== "confirm" && dialog.kind !== "prompt") setDialog(null);
        return;
      }
      const shortcut = eventShortcut(event);
      if (!shortcut) return;
      const command = COMMANDS.find((item) => item.shortcut === shortcut || (shortcut === "Ctrl+Y" && item.id === "edit.redo"));
      if (!command) return;
      if (isTypingTarget(event.target) && !command.whenTyping && !(event.target instanceof HTMLElement && event.target.closest(".monaco-editor") && command.whenTyping)) return;
      if (isTypingTarget(event.target) && !command.whenTyping) return;
      event.preventDefault();
      void runCommand(command.id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dialog, runCommand]);

  useEffect(() => {
    const close = () => { setMenu(null); setFileMenu(null); };
    window.addEventListener("click", close);
    return () => window.removeEventListener("click", close);
  }, []);

  const changed = useMemo(() => {
    if (!registers) return new Set<string>();
    return new Set(changedRegisterIds(previousRegisters, registers.registers.map((item) => ({ id: item.id, value: formatHex(item.value, 2) }))));
  }, [previousRegisters, registers]);

  const groupedFiles = useMemo(() => {
    if (!project) return { sources: [] as string[], files: [] as string[], binaries: [] as Artifact[] };
    const sources = project.manifest.build.sources.filter((path) => project.files.some((file) => file.path === path) || fileContents[path] != null);
    const files = project.files.map((file) => file.path).filter((path) => fileKind(path, project.manifest.build.sources, project.manifest.build.output) === "file" || path === "retroide.toml");
    return { sources, files, binaries: project.artifacts ?? [] };
  }, [fileContents, project]);

  const paletteItems = dialog?.kind === "palette" && dialog.mode === "files"
    ? (project?.files ?? []).filter((file) => file.path.toLowerCase().includes(paletteQuery.toLowerCase())).map((file) => ({ id: file.path, label: file.path, hint: "file" }))
    : filterCommands(COMMANDS, paletteQuery).map((command) => ({ id: command.id, label: command.label, hint: command.shortcut ?? command.menu ?? "" }));

  const visibleProblems = filterProblems(diagnostics, problemFilter).filter((item) => {
    const query = panelQuery.trim().toLowerCase();
    if (!query) return true;
    return `${item.message} ${item.span?.file ?? ""}`.toLowerCase().includes(query);
  });
  const visibleOutput = filterLines(outputLines, panelQuery);
  const visibleDebug = filterLines(debugLines, panelQuery);

  useEffect(() => {
    const pane = layout.bottomTab === "debug" ? debugLogRef.current : layout.bottomTab === "output" ? outputLogRef.current : null;
    if (pane) pane.scrollTop = pane.scrollHeight;
  }, [layout.bottomTab, layout.bottomOpen, visibleOutput, visibleDebug, buildRecord]);

  const copyPanel = async () => {
    const text = layout.bottomTab === "problems"
      ? visibleProblems.map((item) => `${item.severity} ${item.span ? `${item.span.file}:${item.span.start_line}` : ""} ${item.message}`).join("\n")
      : layout.bottomTab === "debug" ? visibleDebug.join("\n")
      : layout.bottomTab === "output" ? [buildRecord ? buildSummary(buildRecord) : "", ...visibleOutput].filter(Boolean).join("\n")
      : "";
    if (!text) {
      setStatus("There is nothing to copy in this panel.");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      setStatus("Copied");
    } catch (error) {
      reportError(error);
    }
  };

  const clearPanel = () => {
    if (layout.bottomTab === "problems") {
      setStatus("Problems come from the last build. Fix the source and build again.");
      return;
    }
    if (layout.bottomTab === "output") setOutputLines([]);
    if (layout.bottomTab === "debug") setDebugLines([]);
    if (layout.bottomTab === "terminal") terminalRef.current?.clear();
    setStatus("Cleared");
  };

  const scale = layout.scale === "fit" ? 2 : layout.scale;
  const artifactLabel = sessionArtifact
    ? `${sessionInfo?.state ?? "Loaded"} · ${basename(sessionArtifact)}`
    : lastBuildOk === false
      ? "Build failed"
      : buildRecord?.ok
        ? `Built ${basename(buildRecord.artifact)}`
        : project
          ? "Not built"
          : "No project";

  const menus = ["File", "Edit", "View", "Project", "Build", "Run", "Debug", "Help"] as const;

  return (
    <div className="ide" style={{ ["--sidebar-w" as string]: `${layout.sidebarOpen ? layout.sidebarWidth : 0}px`, ["--right-w" as string]: `${layout.rightOpen ? layout.rightWidth : 0}px`, ["--bottom-h" as string]: `${layout.bottomHeight}px`, ["--machine-h" as string]: `${layout.machineHeight}px` }}>
      <div className="menubar" role="menubar" aria-label="Application">
        <span className="brand-mini"><Icon name="chip" size={15} /> OpenRetroIDE</span>
        {menus.map((name) => (
          <div className="menu" key={name}>
            <button className={`menu-btn ${menu === name ? "open" : ""}`} aria-haspopup="menu" aria-expanded={menu === name} onClick={(event) => { event.stopPropagation(); setMenu(menu === name ? null : name); }}>
              {name}
            </button>
            {menu === name && (
              <div className="menu-pop" role="menu" onClick={(event) => event.stopPropagation()}>
                {COMMANDS.filter((command) => command.menu === name).map((command, index, list) => {
                  const state = commandState(command.id, context);
                  const separated = index > 0 && list[index - 1]?.section !== command.section;
                  return (
                    <div key={command.id}>
                      {separated && <div className="menu-sep" />}
                      <button className="menu-item" role="menuitem" aria-disabled={!state.enabled} onClick={() => void runCommand(command.id)}>
                        <span>{command.label}</span>
                        <span className="menu-hint">{state.enabled ? command.shortcut ?? "" : state.reason}</span>
                      </button>
                    </div>
                  );
                })}
                {name === "File" && recent.length > 0 && (
                  <>
                    <div className="menu-sep" />
                    <div className="menu-label">Open recent</div>
                    {recent.map((path) => (
                      <button key={path} className="menu-item" onClick={() => { setMenu(null); void openProjectAt(path); }}>
                        <span>{basename(path)}</span>
                        <span className="menu-hint">{path}</span>
                      </button>
                    ))}
                  </>
                )}
                {name === "File" && (
                  <>
                    <div className="menu-sep" />
                    <div className="menu-label">Examples</div>
                    {examples.length === 0 && <div className="menu-empty">No examples were found next to the application.</div>}
                    {examples.map((example) => (
                      <button key={example.path} className="menu-item" onClick={() => { setMenu(null); void openProjectAt(example.path); }}>
                        <span>{example.name}</span>
                        <span className="menu-hint">{example.platform}</span>
                      </button>
                    ))}
                  </>
                )}
              </div>
            )}
          </div>
        ))}
        <button className="menu-search" onClick={() => void runCommand("edit.palette")}>
          <Icon name="search" size={14} /> Commands
          <kbd>Ctrl+Shift+P</kbd>
        </button>
      </div>

      <div className="toolbar">
        <ToolButton id="run.run" label="Run" icon="play" primary context={context} onRun={runCommand} />
        <ToolButton id="run.continue" label="Continue" icon="continue" context={context} onRun={runCommand} />
        <ToolButton id="run.pause" label="Pause" icon="pause" context={context} onRun={runCommand} />
        <ToolButton id="debug.step" label="Step" icon="step" context={context} onRun={runCommand} />
        <ToolButton id="run.restart" label="Restart" icon="restart" context={context} onRun={runCommand} />
        <ToolButton id="run.stop" label="Stop" icon="stop" danger context={context} onRun={runCommand} />
        <span className="toolbar-sep" />
        <ToolButton id="build.build" label="Build" icon="build" context={context} onRun={runCommand} />
        <span className={`artifact-chip ${lastBuildOk === false ? "bad" : ""}`}>{artifactLabel}</span>
        {busy && <span className="busy-label">{busy}</span>}
      </div>

      {failure && (
        <div className="banner" role="alert">
          <div>
            <strong>{failure.title}</strong>
            <p>{failure.recovery}</p>
            <details>
              <summary>Technical details</summary>
              <pre>{failure.detail}</pre>
            </details>
          </div>
          <button className="btn ghost" onClick={() => { setFailure(null); setStatus(project ? `Opened ${project.manifest.project.name}` : "Ready"); }}>Dismiss</button>
        </div>
      )}

      <div className={`shell ${layout.sidebarOpen ? "" : "no-left"} ${layout.rightOpen ? "" : "no-right"}`}>
        <nav className="activity-bar" aria-label="Views">
          <button className={`activity ${layout.sidebarOpen ? "active" : ""}`} aria-label="Explorer" title="Explorer" onClick={() => void runCommand("view.explorer")}><Icon name="files" size={18} /></button>
          <button className={`activity ${layout.rightOpen ? "active" : ""}`} aria-label="Debugger" title="Debugger" onClick={() => void runCommand("view.debug")}><Icon name="debug" size={18} /></button>
          <button className={`activity ${layout.bottomOpen && layout.bottomTab === "terminal" ? "active" : ""}`} aria-label="Terminal" title="Terminal" onClick={() => void runCommand("view.terminal")}><Icon name="terminal" size={18} /></button>
        </nav>

        {layout.sidebarOpen && (
          <aside className="sidebar">
            <div className="sidebar-head">
              <span>{project ? project.manifest.project.name : "Project"}</span>
              {project && <span className="muted">{project.manifest.project.platform}</span>}
            </div>
            {!project ? (
              <div className="empty">
                <p>No project is open.</p>
                <p className="muted">Create a project, open a folder that contains retroide.toml, or start from an example.</p>
                <div className="empty-actions">
                  <button className="btn primary" onClick={() => void runCommand("file.newProject")}>New project</button>
                  <button className="btn" onClick={() => void runCommand("file.openProject")}>Open project</button>
                </div>
              </div>
            ) : (
              <div className="explorer" onContextMenu={(event) => { event.preventDefault(); setFileMenu({ x: event.clientX, y: event.clientY, path: "" }); }}>
                <Section title="Source" action={<button className="text-btn" onClick={() => void createFile()}>New file</button>}>
                  {groupedFiles.sources.map((path) => (
                    <FileRow key={path} path={path} active={activeFile === path} dirty={dirty.has(path)} kind="source" onOpen={() => openFile(path)} onMenu={(x, y) => setFileMenu({ x, y, path })} />
                  ))}
                </Section>
                <Section title="Project files">
                  {groupedFiles.files.map((path) => (
                    <FileRow key={path} path={path} active={activeFile === path} dirty={dirty.has(path)} kind={path === "retroide.toml" ? "project" : "file"} onOpen={() => openFile(path)} onMenu={(x, y) => setFileMenu({ x, y, path })} />
                  ))}
                </Section>
                <Section title="Output">
                  {groupedFiles.binaries.length === 0 ? (
                    <p className="empty-inline">No program has been built yet. Build the project to create {project.manifest.build.output}.</p>
                  ) : groupedFiles.binaries.map((artifact) => (
                    <button key={artifact.path} className={`tree-row ${inspecting === artifact.path ? "active" : ""}`} onClick={() => { setInspecting(artifact.path); setActiveFile(null); }}>
                      <Icon name="binary" size={14} />
                      <span className="tree-label">{artifact.path}</span>
                      <span className="tree-meta">{artifact.bytes} B</span>
                    </button>
                  ))}
                </Section>
              </div>
            )}
            <div
              className="resize-x"
              onPointerDown={(event) => startDrag(event, "x", (delta) => setLayout((prev) => clampLayout({ ...prev, sidebarWidth: prev.sidebarWidth + delta }, window.innerWidth, window.innerHeight)))}
            />
          </aside>
        )}

        <main className="main">
          <div className="tabbar">
            <div className="tabs" role="tablist" aria-label="Open files">
              {openFiles.length === 0 && !inspecting && <span className="tab-empty">{project ? "No file open" : "Welcome"}</span>}
              {openFiles.map((path) => (
                <div key={path} className={`tab ${activeFile === path ? "active" : ""}`} role="tab" aria-selected={activeFile === path}>
                  <button className="tab-main" onClick={() => openFile(path)} title={path}>
                    <span>{basename(path)}</span>
                    {dirty.has(path) && <span className="dirty-dot" aria-label="Unsaved" />}
                  </button>
                  <button className="tab-close" aria-label={`Close ${basename(path)}`} onClick={() => void closeFile(path)}><Icon name="close" size={12} /></button>
                </div>
              ))}
              {inspecting && <div className="tab active"><span className="tab-main">{basename(inspecting)}</span></div>}
            </div>
          </div>

          {display && sessionId && (
            <section className="machine" ref={machineRef} aria-label="Emulator display">
              <div className="machine-bar">
                <span>Display {display.width}×{display.height}</span>
                <div className="machine-actions">
                  {(["fit", 1, 2, 3, 4] as ScaleMode[]).map((mode) => (
                    <button key={String(mode)} className={`text-btn ${layout.scale === mode ? "on" : ""}`} onClick={() => setLayout((prev) => ({ ...prev, scale: mode }))}>{mode === "fit" ? "Fit" : `${mode}×`}</button>
                  ))}
                  <button className="text-btn" onClick={() => { void machineRef.current?.requestFullscreen?.(); }}>Fullscreen</button>
                </div>
              </div>
              <div className="machine-stage">
                <canvas
                  ref={canvasRef}
                  className="machine-canvas"
                  style={{ width: display.width * (layout.scale === "fit" ? fit : scale), height: display.height * (layout.scale === "fit" ? fit : scale) }}
                />
              </div>
              <div
                className="resize-y"
                onPointerDown={(event) => startDrag(event, "y", (delta) => setLayout((prev) => clampLayout({ ...prev, machineHeight: prev.machineHeight + delta }, window.innerWidth, window.innerHeight)))}
              />
            </section>
          )}

          <section className="editor-wrap">
            {!project ? (
              <Welcome
                recent={recent}
                examples={examples}
                onNew={() => void runCommand("file.newProject")}
                onOpen={() => void runCommand("file.openProject")}
                onOpenPath={(path) => void openProjectAt(path)}
              />
            ) : inspecting ? (
              <div className="artifact-view">
                <h2>{inspecting}</h2>
                <p>{project.artifacts.find((item) => item.path === inspecting)?.bytes ?? 0} bytes</p>
                <p className="muted">{project.root}/{inspecting}</p>
                {lastBuildOk === false ? (
                  <p>The last build failed. This file is from an earlier build and will not be started until a build succeeds.</p>
                ) : (
                  <p>Run builds the current source and starts the resulting program. This file is the last successful output.</p>
                )}
                <button className="btn primary" onClick={() => void runProgram()}>Run</button>
              </div>
            ) : activeFile ? (
              <Editor
                height="100%"
                theme="retro-dark"
                language="retro-asm"
                path={activeFile}
                value={fileContents[activeFile] ?? ""}
                onChange={(value) => {
                  if (!activeFile) return;
                  const next = value ?? "";
                  setFileContents((prev) => {
                    const updated = { ...prev, [activeFile]: next };
                    contentsRef.current = updated;
                    return updated;
                  });
                  setDirty((prev) => {
                    const nextDirty = new Set(prev);
                    if (next === (savedContents[activeFile] ?? "")) nextDirty.delete(activeFile);
                    else nextDirty.add(activeFile);
                    dirtyRef.current = nextDirty;
                    return nextDirty;
                  });
                }}
                beforeMount={registerRetroAssembly}
                onMount={(editor, monaco) => {
                  editorRef.current = editor;
                  monacoRef.current = monaco;
                  editor.onDidChangeCursorPosition((event: any) => setCursor({ line: event.position.lineNumber, column: event.position.column }));
                  editor.onMouseDown((event: any) => {
                    const type = event.target?.type;
                    if (type !== monaco.editor.MouseTargetType.GUTTER_GLYPH_MARGIN && type !== monaco.editor.MouseTargetType.GUTTER_LINE_NUMBERS) return;
                    const line = event.target.position?.lineNumber;
                    const file = activeFileRef.current;
                    if (!line || !file) return;
                    const address = addressForLine(sourceMapRef.current, file, line);
                    if (address == null) {
                      setStatus("Build the project to map this line to an address, then click the gutter to set a breakpoint.");
                      return;
                    }
                    void toggleBreakpointRef.current(address);
                  });
                }}
                options={{
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                  fontSize: 13,
                  lineHeight: 20,
                  minimap: { enabled: false },
                  scrollBeyondLastLine: false,
                  automaticLayout: true,
                  padding: { top: 8 },
                  renderLineHighlight: "line",
                  glyphMargin: true,
                  fixedOverflowWidgets: true,
                }}
              />
            ) : (
              <div className="empty editor-empty">
                <p>No file is open.</p>
                <p className="muted">Open a source file from the project explorer, or create a new file.</p>
                <div className="empty-actions">
                  {project.manifest.build.sources.map((path) => (
                    <button key={path} className="btn" onClick={() => openFile(path)}>{path}</button>
                  ))}
                  <button className="btn" onClick={() => void createFile()}>New file</button>
                </div>
              </div>
            )}
          </section>

          <section className={`bottom-panel ${layout.bottomOpen ? "" : "closed"}`} hidden={!layout.bottomOpen}>
              <div
                className="resize-y top"
                onPointerDown={(event) => startDrag(event, "y", (delta) => setLayout((prev) => clampLayout({ ...prev, bottomHeight: prev.bottomHeight - delta }, window.innerWidth, window.innerHeight)))}
              />
              <div className="panel-tabs" role="tablist" aria-label="Panel">
                <PanelTab id="problems" label="Problems" count={counts.errors + counts.warnings} active={layout.bottomTab === "problems"} onClick={() => setLayout((prev) => ({ ...prev, bottomTab: "problems" }))} />
                <PanelTab id="output" label="Build Output" active={layout.bottomTab === "output"} onClick={() => setLayout((prev) => ({ ...prev, bottomTab: "output" }))} />
                <PanelTab id="terminal" label="Terminal" active={layout.bottomTab === "terminal"} onClick={() => setLayout((prev) => ({ ...prev, bottomTab: "terminal" }))} />
                <PanelTab id="debug" label="Debug Console" active={layout.bottomTab === "debug"} onClick={() => setLayout((prev) => ({ ...prev, bottomTab: "debug" }))} />
                <div className="panel-spacer" />
                {layout.bottomTab === "problems" && (
                  <div className="filter-group">
                    {(["all", "errors", "warnings"] as ProblemFilter[]).map((filter) => (
                      <button key={filter} className={`text-btn ${problemFilter === filter ? "on" : ""}`} onClick={() => setProblemFilter(filter)}>{filter}</button>
                    ))}
                  </div>
                )}
                <input className="panel-search" value={panelQuery} onChange={(event) => setPanelQuery(event.target.value)} placeholder="Filter" aria-label="Filter panel" />
                <button className="text-btn" onClick={() => void copyPanel()}>Copy</button>
                <button className="text-btn" onClick={clearPanel}>Clear</button>
                <button className="icon-btn" aria-label="Close panel" onClick={() => setLayout((prev) => ({ ...prev, bottomOpen: false }))}><Icon name="close" size={14} /></button>
              </div>
              <div className="panel-body">
                <div className={`panel-view terminal-view ${layout.bottomTab === "terminal" ? "" : "hidden"}`} ref={termRef} />
                {layout.bottomTab === "output" && (
                  <div className="panel-view log-view" ref={outputLogRef}>
                    {buildRecord && <p className={`build-summary ${buildRecord.ok ? "ok" : "bad"}`}>{buildSummary(buildRecord)}</p>}
                    {buildRecord?.ok && <p className="muted">Artifact: {project ? `${project.root}/${buildRecord.artifact}` : buildRecord.artifact}</p>}
                    <pre>{visibleOutput.length ? visibleOutput.join("\n") : "Build results and raw assembler output appear here."}</pre>
                  </div>
                )}
                {layout.bottomTab === "problems" && (
                  <div className="panel-view problems-view">
                    {visibleProblems.length === 0 ? (
                      <p className="empty-inline">{diagnostics.length === 0 ? "No problems. Build the project to check the source." : "No problems match this filter."}</p>
                    ) : visibleProblems.map((diagnostic, index) => (
                      <button key={index} className={`problem-row ${diagnostic.severity.toLowerCase()}`} onClick={() => diagnostic.span && reveal(diagnostic.span.file, diagnostic.span.start_line)}>
                        <span className="problem-severity">{diagnostic.severity}</span>
                        <code>{diagnostic.span ? `${diagnostic.span.file}:${diagnostic.span.start_line}:${diagnostic.span.start_column}` : "project"}</code>
                        <span>{diagnostic.message}</span>
                      </button>
                    ))}
                  </div>
                )}
                {layout.bottomTab === "debug" && (
                  <div className="panel-view log-view" ref={debugLogRef}>
                    <pre>{visibleDebug.length ? visibleDebug.join("\n") : "Execution stops and debugger messages appear here."}</pre>
                  </div>
                )}
              </div>
            </section>
        </main>

        {layout.rightOpen && (
          <aside className="right-sidebar">
            <div className="sidebar-head">
              <span>Debugger</span>
              <span className={`state-pill ${(sessionInfo?.state ?? "idle").toLowerCase()}`}>{sessionInfo?.state ?? "No session"}</span>
            </div>
            <div className="debug-status">
              <div>{sessionHeadline(sessionInfo?.state, stopText)}</div>
              {registers && <div className="muted">PC {formatHex(registers.pc, 4)}{registers.halted ? " · halted" : ""}</div>}
              {sessionArtifact && <div className="muted">Program {sessionArtifact}</div>}
            </div>
            {!display && sessionInfo && <p className="empty-inline pad">This machine has no display. Use the terminal for console input and output.</p>}
            {!sessionInfo && <p className="empty-inline pad">The debugger fills in after you run or step. Unavailable actions stay disabled until then.</p>}

            {sessionInfo?.capabilities.input_devices?.length ? (
              <DebugSection title="Input" open={sections.input} onToggle={() => setSections((prev) => ({ ...prev, input: !prev.input }))}>
                {sessionInfo.capabilities.input_devices.map((device) => (
                  <div key={device.id} className="keypad">
                    {device.controls.map((control) => (
                      <button
                        key={control.id}
                        className="key-btn"
                        disabled={!sessionId}
                        onPointerDown={() => void sendInput(device.id, control.id, true)}
                        onPointerUp={() => void sendInput(device.id, control.id, false)}
                      >
                        {control.name}
                      </button>
                    ))}
                  </div>
                ))}
              </DebugSection>
            ) : null}

            <DebugSection title="Registers" open={sections.registers} onToggle={() => setSections((prev) => ({ ...prev, registers: !prev.registers }))}>
              {registers ? (
                <div className="reg-grid">
                  {registers.registers.map((register) => (
                    <div key={register.id} className={`reg ${register.id === "pc" ? "pc" : ""} ${changed.has(register.id) ? "changed" : ""}`}>
                      <span>{register.name}</span>
                      <code>{formatHex(register.value, Math.max(2, Math.ceil(register.bit_width / 4)))}</code>
                    </div>
                  ))}
                </div>
              ) : <p className="empty-inline">Registers appear when a session is paused or stepped.</p>}
            </DebugSection>

            <DebugSection title="Disassembly" open={sections.disassembly} onToggle={() => setSections((prev) => ({ ...prev, disassembly: !prev.disassembly }))}>
              <label className="check"><input type="checkbox" checked={followPc} onChange={(event) => setFollowPc(event.target.checked)} /> Follow execution</label>
              <div className="disassembly">
                {disassembly ? disassembly.instructions.map((instruction) => {
                  const address = asNumber(instruction.address);
                  const current = registers != null && asNumber(registers.pc) === address;
                  const armed = breakpoints.some((item) => asNumber(item.spec.address) === address);
                  return (
                    <button key={address} className={`ins ${current ? "current" : ""}`} onClick={() => instruction.source && reveal(instruction.source.file, instruction.source.start_line)}>
                      <span className={`bp-mark ${armed ? "on" : ""}`} />
                      <code>{formatHex(address, 4)}</code>
                      <span>{instruction.text}</span>
                      {instruction.source && <em>{instruction.source.file}:{instruction.source.start_line}</em>}
                    </button>
                  );
                }) : <p className="empty-inline">Disassembly appears after a session starts.</p>}
              </div>
            </DebugSection>

            <DebugSection title="Memory" open={sections.memory} onToggle={() => setSections((prev) => ({ ...prev, memory: !prev.memory }))}>
              <div className="input-row">
                <input className="text-input" value={memoryAddress} onChange={(event) => setMemoryAddress(event.target.value)} aria-label="Memory address" />
                <input className="text-input narrow" value={memoryLength} onChange={(event) => setMemoryLength(event.target.value)} aria-label="Byte count" />
                <button className="btn compact" disabled={!sessionId} onClick={() => { setFollowPc(false); void refreshDebug(); }}>Read</button>
              </div>
              <code className="memory">{memoryHex || "No memory read yet."}</code>
            </DebugSection>

            <DebugSection title="Breakpoints" open={sections.breakpoints} onToggle={() => setSections((prev) => ({ ...prev, breakpoints: !prev.breakpoints }))}>
              {breakpoints.length === 0 ? <p className="empty-inline">No breakpoints. Click a source line number after a successful build, or add an address.</p> : breakpoints.map((breakpoint) => (
                <div key={String(breakpoint.id)} className="bp-row">
                  <code>{formatHex(breakpoint.spec.address, 4)}</code>
                  <button className="text-btn" onClick={() => void toggleBreakpoint(asNumber(breakpoint.spec.address))}>Remove</button>
                </div>
              ))}
              <button className="btn compact" disabled={!sessionId} onClick={() => void runCommand("debug.breakpoint")}>Add address</button>
            </DebugSection>

            <DebugSection title="Session details" open={sections.details} onToggle={() => setSections((prev) => ({ ...prev, details: !prev.details }))}>
              {sessionInfo ? (
                <dl className="details">
                  <div><dt>Session</dt><dd>{sessionInfo.session_id}</dd></div>
                  <div><dt>Platform</dt><dd>{sessionInfo.platform}</dd></div>
                  <div><dt>Machine</dt><dd>{sessionInfo.machine_config}</dd></div>
                  <div><dt>Architecture</dt><dd>{sessionInfo.architecture}</dd></div>
                  <div><dt>Backend</dt><dd>{sessionInfo.backend} {sessionInfo.backend_version}</dd></div>
                  <div><dt>Program hash</dt><dd>{sessionInfo.program_sha256 ?? "—"}</dd></div>
                </dl>
              ) : <p className="empty-inline">No session.</p>}
            </DebugSection>
            <div
              className="resize-x left"
              onPointerDown={(event) => startDrag(event, "x", (delta) => setLayout((prev) => clampLayout({ ...prev, rightWidth: prev.rightWidth - delta }, window.innerWidth, window.innerHeight)))}
            />
          </aside>
        )}
      </div>

      <footer className="statusbar" role="status" aria-live="polite">
        <div className="status-left">
          <span className={`status-pulse ${(sessionInfo?.state ?? "idle").toLowerCase()}`} />
          <span>{busy ?? status}</span>
        </div>
        <div className="status-right">
          <button className="status-btn" onClick={() => void runCommand("view.problems")}>{counts.errors} errors, {counts.warnings} warnings</button>
          <span>{project?.manifest.project.platform ?? "no project"}</span>
          <span>{sessionInfo?.state ?? "no session"}</span>
          {activeFile && <span>Ln {cursor.line}, Col {cursor.column}</span>}
        </div>
      </footer>

      {fileMenu && (
        <div className="menu-pop context" style={{ left: fileMenu.x, top: fileMenu.y }} onClick={(event) => event.stopPropagation()}>
          <button className="menu-item" onClick={() => { setFileMenu(null); void createFile(); }}>New file</button>
          {fileMenu.path && <button className="menu-item" onClick={() => { setFileMenu(null); void renameFile(fileMenu.path); }}>Rename</button>}
          {fileMenu.path && fileMenu.path !== "retroide.toml" && <button className="menu-item" onClick={() => { setFileMenu(null); void deleteFile(fileMenu.path); }}>Delete</button>}
        </div>
      )}

      {dialog && (
        <DialogView
          dialog={dialog}
          wizard={wizard}
          platforms={platforms}
          paletteItems={paletteItems}
          paletteQuery={paletteQuery}
          paletteIndex={paletteIndex}
          sessions={sessions}
          onWizard={setWizard}
          onPaletteQuery={(value) => { setPaletteQuery(value); setPaletteIndex(0); }}
          onPaletteIndex={setPaletteIndex}
          onPalettePick={(id) => {
            setDialog(null);
            if (dialog.kind === "palette" && dialog.mode === "files") openFile(id);
            else void runCommand(id);
          }}
          onBrowse={async () => {
            const picked = await browse("Project location");
            if (picked) setWizard((prev) => ({ ...prev, location: picked }));
          }}
          onCreate={() => void createProject()}
          onClose={() => setDialog(null)}
          onAttach={async (sid) => {
            try {
              const attached = await invoke<SessionCreated>("attach_session", { sessionId: sid });
              await adoptSession(attached);
              setDialog(null);
              setStatus("Watching the selected session");
            } catch (error) {
              reportError(error);
            }
          }}
        />
      )}
    </div>
  );

  async function sendInput(deviceId: string, controlId: string, value: boolean) {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      await invoke("session_input_key", { sessionId: sid, deviceId, controlId, value });
      if (sessionInfoRef.current?.state !== "Running" && hasCapability(sessionInfoRef.current, "Framebuffer")) {
        await invoke("session_step", { sessionId: sid, unit: "frames", count: 1 });
        await drawFrame();
      }
    } catch (error) {
      reportError(error, "debug");
    }
  }
}

function fitScale(element: HTMLElement | null, width: number, height: number): number {
  if (!element) return 2;
  const sx = Math.floor((element.clientWidth - 24) / width);
  const sy = Math.floor((element.clientHeight - 48) / height);
  return Math.max(1, Math.min(sx || 1, sy || 1));
}

function startDrag(event: ReactPointerEvent, axis: "x" | "y", onDelta: (delta: number) => void) {
  event.preventDefault();
  let last = axis === "x" ? event.clientX : event.clientY;
  const move = (next: PointerEvent) => {
    const point = axis === "x" ? next.clientX : next.clientY;
    onDelta(point - last);
    last = point;
  };
  const up = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up);
}

function ToolButton({ id, label, icon, primary, danger, context, onRun }: { id: string; label: string; icon: string; primary?: boolean; danger?: boolean; context: RunContext; onRun: (id: string) => void }) {
  const state = commandState(id, context);
  return (
    <span title={state.enabled ? COMMANDS.find((command) => command.id === id)?.shortcut ?? label : state.reason}>
      <button className={`btn ${primary ? "primary" : ""} ${danger ? "danger" : ""}`} disabled={!state.enabled} onClick={() => onRun(id)}>
        <Icon name={icon} size={14} />
        <span>{label}</span>
      </button>
    </span>
  );
}

function Section({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="explorer-section">
      <div className="section-head"><span>{title}</span>{action}</div>
      {children}
    </section>
  );
}

function FileRow({ path, active, dirty, kind, onOpen, onMenu }: { path: string; active: boolean; dirty: boolean; kind: string; onOpen: () => void; onMenu: (x: number, y: number) => void }) {
  return (
    <button
      className={`tree-row ${active ? "active" : ""}`}
      onClick={onOpen}
      onContextMenu={(event) => { event.preventDefault(); event.stopPropagation(); onMenu(event.clientX, event.clientY); }}
      title={path}
    >
      <Icon name={kind === "project" ? "files" : "file"} size={14} />
      <span className="tree-label">{path}</span>
      {dirty && <span className="dirty-dot" aria-label="Unsaved" />}
    </button>
  );
}

function PanelTab({ label, count, active, onClick }: { id: string; label: string; count?: number; active: boolean; onClick: () => void }) {
  return (
    <button className={`panel-tab ${active ? "active" : ""}`} role="tab" aria-selected={active} onClick={onClick}>
      {label}{count ? <span className="tab-count">{count}</span> : null}
    </button>
  );
}

function DebugSection({ title, open, onToggle, children }: { title: string; open: boolean; onToggle: () => void; children: ReactNode }) {
  return (
    <section className="debug-section">
      <button className="section-toggle" aria-expanded={open} onClick={onToggle}>
        <span className={`chevron ${open ? "open" : ""}`}><Icon name="chevron" size={12} /></span>
        {title}
      </button>
      {open && <div className="section-body">{children}</div>}
    </section>
  );
}

function Welcome({ recent, examples, onNew, onOpen, onOpenPath }: { recent: string[]; examples: ExampleProject[]; onNew: () => void; onOpen: () => void; onOpenPath: (path: string) => void }) {
  return (
    <div className="welcome">
      <h1>OpenRetroIDE</h1>
      <p>Create a project, edit the source, then build, run and debug it.</p>
      <div className="welcome-actions">
        <button className="btn primary" onClick={onNew}>New project</button>
        <button className="btn" onClick={onOpen}>Open project</button>
      </div>
      <h2>Recent</h2>
      {recent.length === 0 ? <p className="muted">No recent projects. Create one or open an example.</p> : (
        <ul className="plain-list">
          {recent.map((path) => (
            <li key={path}>
              <button className="linkish recent" onClick={() => onOpenPath(path)} title={path}>
                <strong>{path.split("/").pop() || path}</strong>
                <span>{path}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <h2>Examples</h2>
      {examples.length === 0 ? <p className="muted">Examples were not found. Open a project folder instead.</p> : (
        <ul className="plain-list">
          {examples.map((example) => (
            <li key={example.path}>
              <button className="linkish" onClick={() => onOpenPath(example.path)}>
                <strong>{example.name}</strong>
                <span>{example.platform} · {example.architecture}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function DialogView(props: {
  dialog: Dialog;
  wizard: {
    platform: string; machine: string; architecture: string; backend: string; toolchain: string; template: string; name: string; location: string;
    templates: Array<{ id: string; label: string; description: string }>;
  };
  platforms: PlatformInfo[];
  paletteItems: Array<{ id: string; label: string; hint: string }>;
  paletteQuery: string;
  paletteIndex: number;
  sessions: SessionSummary[];
  onWizard: (value: any) => void;
  onPaletteQuery: (value: string) => void;
  onPaletteIndex: (value: number) => void;
  onPalettePick: (id: string) => void;
  onBrowse: () => void;
  onCreate: () => void;
  onClose: () => void;
  onAttach: (sid: string) => void;
}) {
  const { dialog } = props;
  const [promptValue, setPromptValue] = useState(dialog.kind === "prompt" ? dialog.value : "");
  const [checked, setChecked] = useState(true);
  const platform = props.platforms.find((item) => item.id === props.wizard.platform);
  const machine = platform?.machine_configs.find((item) => item.id === props.wizard.machine) ?? platform?.machine_configs[0];

  return (
    <div className="modal-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget && dialog.kind !== "unsaved") props.onClose(); }}>
      <div className="modal" role="dialog" aria-modal="true">
        {dialog.kind === "unsaved" && (
          <>
            <h2>Unsaved changes</h2>
            <p>Save changes before continuing?</p>
            <div className="modal-actions">
              <button className="btn" onClick={() => dialog.resolve("cancel")}>Cancel</button>
              <button className="btn" onClick={() => dialog.resolve("discard")}>Don't save</button>
              <button className="btn primary" onClick={() => dialog.resolve("save")}>Save</button>
            </div>
          </>
        )}
        {dialog.kind === "confirm" && (
          <>
            <h2>{dialog.title}</h2>
            <p>{dialog.message}</p>
            <div className="modal-actions">
              <button className="btn" onClick={() => dialog.resolve(false)}>Cancel</button>
              <button className={`btn ${dialog.danger ? "danger" : "primary"}`} onClick={() => dialog.resolve(true)}>{dialog.confirmLabel}</button>
            </div>
          </>
        )}
        {dialog.kind === "prompt" && (
          <>
            <h2>{dialog.title}</h2>
            <label className="field">{dialog.label}
              <input className="text-input" autoFocus value={promptValue} onChange={(event) => setPromptValue(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") dialog.resolve(promptValue, checked); }} />
            </label>
            {dialog.checkbox && <label className="check"><input type="checkbox" checked={checked} onChange={(event) => setChecked(event.target.checked)} /> {dialog.checkbox}</label>}
            <div className="modal-actions">
              <button className="btn" onClick={() => dialog.resolve(null, checked)}>Cancel</button>
              <button className="btn primary" onClick={() => dialog.resolve(promptValue, checked)}>OK</button>
            </div>
          </>
        )}
        {dialog.kind === "shortcuts" && (
          <>
            <h2>Keyboard shortcuts</h2>
            <ul className="shortcut-list">
              {COMMANDS.filter((command) => command.shortcut).map((command) => (
                <li key={command.id}><span>{command.label}</span><kbd>{command.shortcut}</kbd></li>
              ))}
            </ul>
            <div className="modal-actions"><button className="btn" onClick={props.onClose}>Close</button></div>
          </>
        )}
        {dialog.kind === "about" && (
          <>
            <h2>OpenRetroIDE</h2>
            <p>A desktop environment for building, running and debugging retro programs. API version {API_VERSION}.</p>
            <div className="modal-actions"><button className="btn" onClick={props.onClose}>Close</button></div>
          </>
        )}
        {dialog.kind === "sessions" && (
          <>
            <h2>Sessions</h2>
            <p className="muted">Sessions are the running programs. Attach to watch one. Run starts the current project.</p>
            {props.sessions.length === 0 ? <p>No live sessions.</p> : props.sessions.map((session) => (
              <button key={session.session_id} className="session-pick" onClick={() => props.onAttach(session.session_id)}>
                <span>{session.info.platform}</span>
                <span>{session.info.state}</span>
                <code>{session.session_id.slice(0, 8)}</code>
              </button>
            ))}
            <div className="modal-actions"><button className="btn" onClick={props.onClose}>Close</button></div>
          </>
        )}
        {dialog.kind === "palette" && (
          <>
            <h2>{dialog.mode === "files" ? "Go to file" : "Command palette"}</h2>
            <input
              className="text-input"
              autoFocus
              value={props.paletteQuery}
              onChange={(event) => props.onPaletteQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "ArrowDown") { event.preventDefault(); props.onPaletteIndex(Math.min(props.paletteItems.length - 1, props.paletteIndex + 1)); }
                if (event.key === "ArrowUp") { event.preventDefault(); props.onPaletteIndex(Math.max(0, props.paletteIndex - 1)); }
                if (event.key === "Enter" && props.paletteItems[props.paletteIndex]) props.onPalettePick(props.paletteItems[props.paletteIndex].id);
              }}
              placeholder={dialog.mode === "files" ? "File name" : "Command"}
              aria-label="Search"
            />
            <div className="palette-list">
              {props.paletteItems.length === 0 && <p className="muted">No matches.</p>}
              {props.paletteItems.map((item, index) => (
                <button key={item.id} className={`palette-item ${index === props.paletteIndex ? "active" : ""}`} onClick={() => props.onPalettePick(item.id)}>
                  <span>{item.label}</span>
                  <span className="muted">{item.hint}</span>
                </button>
              ))}
            </div>
          </>
        )}
        {dialog.kind === "wizard" && (
          <>
            <h2>New project</h2>
            {props.platforms.length === 0 ? <p>No platforms are available. The desktop host did not return a platform list.</p> : (
              <>
                <fieldset>
                  <legend>Platform</legend>
                  {props.platforms.map((item) => (
                    <label key={item.id} className="choice">
                      <input
                        type="radio"
                        name="platform"
                        checked={props.wizard.platform === item.id}
                        onChange={() => {
                          const nextMachine = item.machine_configs[0];
                          props.onWizard({
                            ...props.wizard,
                            platform: item.id,
                            machine: nextMachine?.id ?? "",
                            architecture: nextMachine?.architectures[0] ?? "",
                            backend: nextMachine?.backends[0] ?? "",
                            toolchain: nextMachine?.toolchains[0] ?? "",
                          });
                        }}
                      />
                      <span>{item.name}</span>
                    </label>
                  ))}
                </fieldset>
                {platform && platform.machine_configs.length > 1 && (
                  <label className="field">Machine
                    <select className="text-input" value={props.wizard.machine} onChange={(event) => {
                      const next = platform.machine_configs.find((item) => item.id === event.target.value);
                      props.onWizard({
                        ...props.wizard,
                        machine: event.target.value,
                        architecture: next?.architectures[0] ?? "",
                        backend: next?.backends[0] ?? "",
                        toolchain: next?.toolchains[0] ?? "",
                      });
                    }}>
                      {platform.machine_configs.map((item) => <option key={item.id} value={item.id}>{item.name}</option>)}
                    </select>
                  </label>
                )}
                {machine && machine.architectures.length > 1 && (
                  <label className="field">Architecture
                    <select className="text-input" value={props.wizard.architecture} onChange={(event) => {
                      const architecture = event.target.value;
                      const toolchain = machine.toolchains.find((item) => item.includes(architecture === "z80" ? "z80" : architecture === "i8080" ? "8080" : architecture)) ?? machine.toolchains[0];
                      props.onWizard({ ...props.wizard, architecture, toolchain });
                    }}>
                      {machine.architectures.map((item) => <option key={item} value={item}>{item}</option>)}
                    </select>
                  </label>
                )}
                {machine && machine.toolchains.length > 1 && (
                  <label className="field">Toolchain
                    <select className="text-input" value={props.wizard.toolchain} onChange={(event) => props.onWizard({ ...props.wizard, toolchain: event.target.value })}>
                      {machine.toolchains.map((item) => <option key={item} value={item}>{item}</option>)}
                    </select>
                  </label>
                )}
                <fieldset>
                  <legend>Template</legend>
                  {props.wizard.templates.map((item) => (
                    <label key={item.id} className="choice">
                      <input type="radio" name="template" checked={props.wizard.template === item.id} onChange={() => props.onWizard({ ...props.wizard, template: item.id })} />
                      <span><strong>{item.label}</strong> {item.description}</span>
                    </label>
                  ))}
                </fieldset>
                <label className="field">Project name
                  <input className="text-input" value={props.wizard.name} onChange={(event) => props.onWizard({ ...props.wizard, name: event.target.value })} />
                </label>
                <label className="field">Location
                  <span className="input-row">
                    <input className="text-input" value={props.wizard.location} onChange={(event) => props.onWizard({ ...props.wizard, location: event.target.value })} />
                    <button className="btn" type="button" onClick={props.onBrowse}>Browse</button>
                  </span>
                </label>
              </>
            )}
            <div className="modal-actions">
              <button className="btn" onClick={props.onClose}>Cancel</button>
              <button className="btn primary" disabled={!props.wizard.name.trim() || !props.wizard.location.trim() || !props.wizard.platform} onClick={props.onCreate}>Create project</button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
