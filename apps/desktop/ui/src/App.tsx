import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import Editor from "@monaco-editor/react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import {
  API_VERSION,
  type CpuStateView,
  type Diagnostic,
  type DisassemblyView,
  type SessionInfo,
  type SessionState,
} from "./generated/retro-api";

type ProjectFile = { path: string; content: string };
type ProjectPayload = {
  root: string;
  manifest: {
    project: { name: string; platform: string; architecture: string };
    build: { sources: string[]; output: string };
  };
  files: ProjectFile[];
};
type SessionCreated = { session_id: string; info: SessionInfo };
type BuildResult = {
  ok: boolean;
  artifact: string;
  bytes: number;
  diagnostics: Diagnostic[];
  stdout: string;
  stderr: string;
};
type SessionSummary = { session_id: string; info: SessionInfo };
type EventMessage = {
  kind: string;
  seq?: number;
  info?: SessionInfo;
  payload?: { kind?: string; bytes?: number[]; state?: SessionState };
};
type FileNode = { name: string; path?: string; children?: FileNode[] };
type BottomTab = "terminal" | "output" | "problems" | "debug";

function buildTree(files: ProjectFile[]): FileNode[] {
  const root: FileNode = { name: "", children: [] };
  for (const file of files) {
    const parts = file.path.split("/");
    let current = root.children!;
    parts.forEach((part, idx) => {
      const isFile = idx === parts.length - 1;
      let node = current.find((n) => n.name === part && (isFile ? !!n.path : !n.path));
      if (!node) {
        node = isFile ? { name: part, path: file.path } : { name: part, children: [] };
        current.push(node);
      }
      if (!isFile) current = node.children!;
    });
  }
  const sort = (nodes: FileNode[]) => {
    nodes.sort((a, b) => Number(!!a.path) - Number(!!b.path) || a.name.localeCompare(b.name));
    nodes.forEach((n) => n.children && sort(n.children));
  };
  sort(root.children!);
  return root.children!;
}

function collectFolderKeys(nodes: FileNode[], prefix = ""): string[] {
  const out: string[] = [];
  for (const node of nodes) {
    const key = `${prefix}/${node.name}`;
    if (!node.path) {
      out.push(key);
      if (node.children) out.push(...collectFolderKeys(node.children, key));
    }
  }
  return out;
}

function Icon({ name, size = 16 }: { name: string; size?: number }) {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.7,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  switch (name) {
    case "files":
      return <svg {...common}><path d="M4 5.5A1.5 1.5 0 0 1 5.5 4H10l2 2h6.5A1.5 1.5 0 0 1 20 7.5v10A1.5 1.5 0 0 1 18.5 19h-13A1.5 1.5 0 0 1 4 17.5z" /></svg>;
    case "debug":
      return <svg {...common}><path d="M8 4.5 10 3h4l2 1.5" /><rect x="7" y="7" width="10" height="11" rx="5" /><path d="M12 12v6M9 12h6M4.5 10.5 7 12M19.5 10.5 17 12M5 16l2.5-1.5M19 16l-2.5-1.5" /></svg>;
    case "terminal":
      return <svg {...common}><rect x="3" y="4" width="18" height="16" rx="2" /><path d="m7 9 3 3-3 3M12.5 15H17" /></svg>;
    case "folder":
      return <svg {...common}><path d="M3.5 6.5A1.5 1.5 0 0 1 5 5h4l2 2h8a1.5 1.5 0 0 1 1.5 1.5v9A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5z" /></svg>;
    case "file":
      return <svg {...common}><path d="M6 3.5h7l5 5V20a.5.5 0 0 1-.5.5h-11A.5.5 0 0 1 6 20z" /><path d="M13 3.5V9h5" /></svg>;
    case "chevron":
      return <svg {...common}><path d="m9 6 6 6-6 6" /></svg>;
    case "save":
      return <svg {...common}><path d="M5 4h11l3 3v12H5z" /><path d="M8 4v5h7V4M8 19v-5h8v5" /></svg>;
    case "build":
      return <svg {...common}><path d="m4 20 10-10M14 4l6 6M12 6l2-2 6 6-2 2M6 14l4 4-2 2-4-4z" /></svg>;
    case "play":
      return <svg {...common}><path d="M8 5.5v13l10-6.5z" /></svg>;
    case "pause":
      return <svg {...common}><path d="M8 5v14M16 5v14" /></svg>;
    case "step":
      return <svg {...common}><path d="M6 6v12M10 12h6M15 8l4 4-4 4" /></svg>;
    case "stop":
      return <svg {...common}><rect x="6" y="6" width="12" height="12" rx="1.5" /></svg>;
    case "refresh":
      return <svg {...common}><path d="M20 11a8 8 0 0 0-14-4L4 9M4 4v5h5M4 13a8 8 0 0 0 14 4l2-2M20 20v-5h-5" /></svg>;
    case "close":
      return <svg {...common}><path d="m7 7 10 10M17 7 7 17" /></svg>;
    case "plus":
      return <svg {...common}><path d="M12 5v14M5 12h14" /></svg>;
    case "chevron-down":
      return <svg {...common}><path d="m6 9 6 6 6-6" /></svg>;
    case "collapse":
      return <svg {...common}><path d="M4 12h16M9 7l-5 5 5 5" /></svg>;
    case "chip":
      return <svg {...common}><rect x="7" y="7" width="10" height="10" rx="2" /><path d="M9 3v4M12 3v4M15 3v4M9 17v4M12 17v4M15 17v4M3 9h4M3 12h4M3 15h4M17 9h4M17 12h4M17 15h4" /></svg>;
    default:
      return <svg {...common}><circle cx="12" cy="12" r="8" /></svg>;
  }
}

function registerRetroAssembly(monaco: any) {
  if (!monaco.languages.getLanguages().some((l: any) => l.id === "retro-asm")) {
    monaco.languages.register({ id: "retro-asm" });
    monaco.languages.setMonarchTokensProvider("retro-asm", {
      ignoreCase: true,
      keywords: [
        "CLS", "RET", "JP", "CALL", "SE", "SNE", "LD", "ADD", "OR", "AND",
        "XOR", "SUB", "SUBN", "SHR", "SHL", "RND", "DRW", "SKP", "SKNP",
        "SYS", "ORG", "EQU", "DB", "DW", "DS", "END", "MVI", "LXI", "STAX",
        "LDAX", "INX", "DCX", "DAD", "INR", "DCR", "MOV", "RLC", "RRC",
        "RAL", "RAR", "DAA", "CMA", "STC", "CMC", "HLT", "NOP", "JMP", "PUSH",
        "POP", "XTHL", "PCHL", "XCHG", "OUT", "IN", "DI", "EI", "ADI", "ACI",
        "SUI", "SBI", "ANI", "XRI", "ORI", "CPI",
      ],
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
  }
}

const EXAMPLES = [
  { label: "CHIP-8", path: "examples/chip8/graphics" },
  { label: "CP/M 8080", path: "examples/cpm/hello" },
  { label: "CP/M Z80", path: "examples/cpm/hello-z80" },
  { label: "ZX Spectrum", path: "examples/zx-spectrum/border" },
] as const;

const basename = (path: string) => path.split("/").pop() ?? path;
const parseNum = (text: string): number => {
  const t = text.trim();
  return t.toLowerCase().startsWith("0x") ? Number.parseInt(t.slice(2), 16) : Number.parseInt(t, 10);
};

export default function App() {
  const [platforms, setPlatforms] = useState<any>(null);
  const [projectPath, setProjectPath] = useState("examples/chip8/graphics");
  const [project, setProject] = useState<ProjectPayload | null>(null);
  const [fileContents, setFileContents] = useState<Record<string, string>>({});
  const [savedContents, setSavedContents] = useState<Record<string, string>>({});
  const [openFiles, setOpenFiles] = useState<string[]>([]);
  const [activeFile, setActiveFile] = useState<string | null>(null);
  const [expandedFolders, setExpandedFolders] = useState<Set<string>>(new Set());
  const [diagnostics, setDiagnostics] = useState<Diagnostic[]>([]);
  const [status, setStatus] = useState("Ready");
  const [bottomTab, setBottomTab] = useState<BottomTab>("terminal");
  const [bottomOpen, setBottomOpen] = useState(true);
  const [rightOpen, setRightOpen] = useState(true);
  const [outputLines, setOutputLines] = useState<string[]>([]);
  const [debugLines, setDebugLines] = useState<string[]>([]);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [sessionInfo, setSessionInfo] = useState<SessionInfo | null>(null);
  const [registers, setRegisters] = useState<CpuStateView | null>(null);
  const [memoryAddress, setMemoryAddress] = useState("0x200");
  const [memoryLength, setMemoryLength] = useState("32");
  const [memoryHex, setMemoryHex] = useState("");
  const [disassembly, setDisassembly] = useState<DisassemblyView | null>(null);
  const [breakpointAddress, setBreakpointAddress] = useState("0x20a");
  const [dirty, setDirty] = useState<Set<string>>(new Set());
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const termRef = useRef<HTMLDivElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionRef = useRef<string | null>(null);
  const sessionStaleRef = useRef(true);

  const tree = useMemo(() => (project ? buildTree(project.files) : []), [project]);

  useEffect(() => {
    sessionRef.current = sessionId;
  }, [sessionId]);

  useEffect(() => {
    invoke<any>("platforms")
      .then(setPlatforms)
      .catch((e) => setStatus(String(e)));
    invoke<{ sessions: SessionSummary[] }>("list_sessions")
      .then((p) => setSessions(p.sessions))
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (!termRef.current || terminalRef.current) return;
    const term = new Terminal({
      convertEol: true,
      cursorBlink: true,
      fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
      fontSize: 13,
      lineHeight: 1.35,
      scrollback: 2000,
      theme: {
        background: "#0b1016",
        foreground: "#dbe6f0",
        cursor: "#65d1ff",
        selectionBackground: "#24445c",
      },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(termRef.current);
    fit.fit();
    term.onData((data) => {
      const sid = sessionRef.current;
      if (sid) invoke("session_terminal_input", { sessionId: sid, text: data }).catch(() => {});
    });
    terminalRef.current = term;
    fitRef.current = fit;
    const onResize = () => fit.fit();
    window.addEventListener("resize", onResize);
    return () => {
      window.removeEventListener("resize", onResize);
      term.dispose();
      terminalRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!bottomOpen || bottomTab !== "terminal") return;
    const timer = window.setTimeout(() => fitRef.current?.fit(), 50);
    return () => window.clearTimeout(timer);
  }, [bottomOpen, bottomTab]);

  const appendOutput = useCallback((line: string) => {
    const stamp = new Date().toLocaleTimeString([], { hour12: false });
    setOutputLines((prev) => [...prev.slice(-200), `[${stamp}] ${line}`]);
  }, []);

  const appendDebug = useCallback((line: string) => {
    setDebugLines((prev) => [...prev.slice(-250), line]);
  }, []);

  const openProjectAt = useCallback(async (path: string) => {
    setProjectPath(path);
    try {
      const p = await invoke<ProjectPayload>("open_project", { path });
      setProject(p);
      const contents: Record<string, string> = {};
      for (const file of p.files) contents[file.path] = file.content;
      setFileContents(contents);
      setSavedContents(contents);
      setDirty(new Set());
      setExpandedFolders(new Set(collectFolderKeys(buildTree(p.files))));
      const first = p.manifest.build?.sources?.[0] ?? p.files[0]?.path ?? null;
      setOpenFiles(first ? [first] : []);
      setActiveFile(first);
      setDiagnostics([]);
      sessionStaleRef.current = true;
      setStatus(`Opened ${p.manifest.project.name}`);
      appendOutput(`Opened project ${p.root}`);
    } catch (e) {
      setStatus(String(e));
      appendOutput(`Open failed: ${e}`);
    }
  }, [appendOutput]);

  const openProject = useCallback(() => openProjectAt(projectPath), [openProjectAt, projectPath]);

  const openFile = useCallback((path: string) => {
    setOpenFiles((prev) => (prev.includes(path) ? prev : [...prev, path]));
    setActiveFile(path);
  }, []);

  const closeFile = useCallback(
    (path: string) => {
      setOpenFiles((prev) => {
        const next = prev.filter((p) => p !== path);
        if (activeFile === path) setActiveFile(next[next.length - 1] ?? null);
        return next;
      });
    },
    [activeFile],
  );

  const updateSource = useCallback(
    (value: string | undefined) => {
      if (!activeFile) return;
      const next = value ?? "";
      setFileContents((prev) => ({ ...prev, [activeFile]: next }));
      setDirty((prev) => {
        const nextDirty = new Set(prev);
        if (next === (savedContents[activeFile] ?? "")) nextDirty.delete(activeFile);
        else nextDirty.add(activeFile);
        return nextDirty;
      });
    },
    [activeFile, savedContents],
  );

  const saveActiveFile = useCallback(async () => {
    if (!project || !activeFile) return;
    try {
      await invoke("save_file", {
        path: projectPath,
        file: activeFile,
        content: fileContents[activeFile] ?? "",
      });
      setSavedContents((prev) => ({ ...prev, [activeFile]: fileContents[activeFile] ?? "" }));
      setDirty((prev) => {
        const next = new Set(prev);
        next.delete(activeFile);
        return next;
      });
      if (sessionRef.current) sessionStaleRef.current = true;
      setStatus(`Saved ${activeFile}`);
      appendOutput(`Saved ${activeFile}`);
    } catch (e) {
      setStatus(String(e));
      appendOutput(`Save failed: ${e}`);
    }
  }, [activeFile, appendOutput, fileContents, project, projectPath]);

  const saveDirtyFiles = useCallback(async (): Promise<boolean> => {
    if (!project) return false;
    const files = Array.from(dirty);
    if (files.length === 0) return true;
    try {
      for (const file of files) {
        const content = fileContents[file] ?? "";
        await invoke("save_file", { path: projectPath, file, content });
        setSavedContents((prev) => ({ ...prev, [file]: content }));
        appendOutput(`Saved ${file}`);
      }
      setDirty(new Set());
      if (sessionRef.current) sessionStaleRef.current = true;
      setStatus(`Saved ${files.length} file(s)`);
      return true;
    } catch (e) {
      setStatus(String(e));
      appendOutput(`Save failed: ${e}`);
      return false;
    }
  }, [appendOutput, dirty, fileContents, project, projectPath]);

  const build = useCallback(async () => {
    if (!(await saveDirtyFiles())) return false;
    appendOutput(`Build ${projectPath}`);
    try {
      const out = await invoke<BuildResult>("build_project", { path: projectPath });
      setDiagnostics(out.diagnostics);
      if (out.ok) {
        if (sessionRef.current) sessionStaleRef.current = true;
        setStatus(`Built ${out.artifact} (${out.bytes} bytes)`);
        appendOutput(`Built ${out.artifact} (${out.bytes} bytes)`);
        if (out.stdout.trim()) appendOutput(out.stdout.trim());
      } else {
        setStatus(`Build failed with ${out.diagnostics.length} diagnostic(s)`);
        setBottomOpen(true);
        setBottomTab("problems");
        for (const d of out.diagnostics) {
          const where = d.span ? `${d.span.file}:${d.span.start_line}:${d.span.start_column}` : "";
          appendOutput(`${where} ${d.severity}: ${d.message}`);
        }
      }
      return out.ok;
    } catch (e) {
      setStatus(String(e));
      appendOutput(`Build error: ${e}`);
      return false;
    }
  }, [appendOutput, projectPath, saveDirtyFiles]);

  const refreshDebug = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      const regs = await invoke<CpuStateView>("session_registers", { sessionId: sid });
      setRegisters(regs);
      const len = Math.max(1, Math.min(4096, parseNum(memoryLength) || 32));
      const mem = await invoke<{ bytes: number[] }>("session_memory_read", {
        sessionId: sid,
        address: parseNum(memoryAddress) || 0,
        length: len,
      });
      setMemoryHex(mem.bytes.map((b) => b.toString(16).padStart(2, "0")).join(" "));
      const dis = await invoke<DisassemblyView>("session_disassemble", {
        sessionId: sid,
        address: parseNum(memoryAddress) || 0,
        count: 8,
      });
      setDisassembly(dis);
    } catch (e) {
      setStatus(String(e));
    }
  }, [memoryAddress, memoryLength]);

  const drawFrame = useCallback(async () => {
    const sid = sessionRef.current;
    const canvas = canvasRef.current;
    if (!sid || !canvas) return;
    try {
      const raw = await invoke<ArrayBuffer | number[]>("session_frame", { sessionId: sid });
      const bytes = raw instanceof ArrayBuffer ? new Uint8Array(raw) : new Uint8Array(raw);
      const display = sessionInfo?.capabilities.display;
      const width = display?.width ?? 64;
      const height = display?.height ?? 32;
      const format = display?.format ?? "Mono1";
      if (canvas.width !== width) canvas.width = width;
      if (canvas.height !== height) canvas.height = height;
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      const image = ctx.createImageData(width, height);
      const out = image.data;
      const pixels = width * height;
      for (let i = 0; i < pixels; i++) {
        const o = i * 4;
        if (format === "Mono1") {
          const lit = ((bytes[i >> 3] ?? 0) & (0x80 >> (i % 8))) !== 0;
          if (lit) {
            out[o] = 127;
            out[o + 1] = 230;
            out[o + 2] = 255;
          } else {
            out[o] = 7;
            out[o + 1] = 16;
            out[o + 2] = 24;
          }
        } else if (format === "Rgb8") {
          out[o] = bytes[i * 3] ?? 0;
          out[o + 1] = bytes[i * 3 + 1] ?? 0;
          out[o + 2] = bytes[i * 3 + 2] ?? 0;
        } else if (format === "Gray8") {
          const g = bytes[i] ?? 0;
          out[o] = g;
          out[o + 1] = g;
          out[o + 2] = g;
        } else if (format === "Rgba8") {
          out[o] = bytes[i * 4] ?? 0;
          out[o + 1] = bytes[i * 4 + 1] ?? 0;
          out[o + 2] = bytes[i * 4 + 2] ?? 0;
        }
        out[o + 3] = 255;
      }
      ctx.putImageData(image, 0, 0);
    } catch {
      // No framebuffer (e.g. CP/M terminal session).
    }
  }, [sessionInfo]);

  const pollEvents = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      const payload = await invoke<{ messages: EventMessage[] }>("session_events", {
        sessionId: sid,
        max: 200,
      });
      const lines: string[] = [];
      for (const msg of payload.messages) {
        if (msg.kind === "event" && msg.payload?.kind === "terminal_output") {
          const bytes = new Uint8Array(msg.payload.bytes ?? []);
          terminalRef.current?.write(new TextDecoder().decode(bytes));
          lines.push(`terminal_output ${bytes.length} bytes`);
        } else if (msg.kind === "event") {
          const kind = msg.payload?.kind ?? "event";
          if (kind === "state_changed" && msg.payload?.state) {
            const state = msg.payload.state;
            setSessionInfo((prev) => (prev ? { ...prev, state } : prev));
          } else if (kind === "terminated") {
            setSessionInfo((prev) => (prev ? { ...prev, state: "Terminated" as SessionState } : prev));
          }
          lines.push(`#${msg.seq ?? "?"} ${kind}`);
        } else if (msg.kind === "lagged") {
          lines.push("observer lagged — resynchronising");
        } else if (msg.kind === "resync") {
          if (msg.info) setSessionInfo(msg.info);
          lines.push(`resync at seq ${msg.seq ?? 0}`);
        } else if (msg.kind === "closed") {
          lines.push("session closed");
        }
      }
      if (lines.length) {
        appendDebug(lines.join("\n"));
        setDebugLines((prev) => [...prev.slice(-250), ...lines]);
      }
    } catch {
      // no active session
    }
    await drawFrame();
  }, [appendDebug, drawFrame]);

  useEffect(() => {
    if (!sessionId) return;
    const timer = window.setInterval(pollEvents, 120);
    return () => window.clearInterval(timer);
  }, [sessionId, pollEvents]);

  useEffect(() => {
    if (!sessionId || !sessionInfo) return;
    const timer = window.setTimeout(() => {
      void drawFrame();
    }, 60);
    return () => window.clearTimeout(timer);
  }, [sessionId, sessionInfo, rightOpen, drawFrame]);

  const createSessionInternal = useCallback(
    async (forceNew: boolean): Promise<string | null> => {
      if (!forceNew && sessionRef.current && !sessionStaleRef.current) {
        return sessionRef.current;
      }
      const ok = await build();
      if (!ok) return null;
      const previous = sessionRef.current;
      if (previous) {
        try {
          await invoke("session_terminate", { sessionId: previous });
        } catch {
          // The previous session may already be gone; a fresh session is still created.
        }
        sessionRef.current = null;
        setSessionId(null);
        setSessionInfo(null);
        setRegisters(null);
        setDisassembly(null);
      }
      try {
        const created = await invoke<SessionCreated>("create_session", {
          path: projectPath,
          clockMode: "unrestricted",
        });
        sessionRef.current = created.session_id;
        sessionStaleRef.current = false;
        setSessionId(created.session_id);
        setSessionInfo(created.info);
        setDebugLines([]);
        terminalRef.current?.clear();
        setStatus(`Session ${created.session_id.slice(0, 8)} ready`);
        appendOutput(`Session ${created.session_id} created from current source`);
        await refreshDebug();
        await drawFrame();
        return created.session_id;
      } catch (e) {
        setStatus(String(e));
        appendOutput(`Session failed: ${e}`);
        return null;
      }
    },
    [appendOutput, build, drawFrame, projectPath, refreshDebug],
  );

  const createSession = useCallback(async () => {
    await createSessionInternal(true);
  }, [createSessionInternal]);

  const ensureSession = useCallback(async () => createSessionInternal(false), [createSessionInternal]);

  const refreshSessions = useCallback(async () => {
    try {
      const payload = await invoke<{ sessions: SessionSummary[] }>("list_sessions");
      setSessions(payload.sessions);
      setStatus(`${payload.sessions.length} live session(s)`);
    } catch (e) {
      setStatus(String(e));
    }
  }, []);

  const attachSession = useCallback(
    async (sid: string) => {
      try {
        const attached = await invoke<SessionCreated>("attach_session", { sessionId: sid });
        setSessionId(attached.session_id);
        sessionRef.current = attached.session_id;
        sessionStaleRef.current = false;
        setSessionInfo(attached.info);
        setDebugLines([`Attached to ${attached.session_id} as observer`]);
        terminalRef.current?.clear();
        setStatus(`Attached to ${attached.session_id.slice(0, 8)}`);
        await refreshDebug();
        await drawFrame();
        await pollEvents();
      } catch (e) {
        setStatus(String(e));
      }
    },
    [drawFrame, pollEvents, refreshDebug],
  );

  const step = useCallback(
    async (unit: "instruction" | "cycles" | "frames", count = 1) => {
      const sid = await ensureSession();
      if (!sid) return;
      try {
        await invoke("session_step", { sessionId: sid, unit, count });
        await refreshDebug();
        await drawFrame();
        await pollEvents();
      } catch (e) {
        setStatus(String(e));
      }
    },
    [drawFrame, ensureSession, pollEvents, refreshDebug],
  );

  const run = useCallback(
    async (mode: "until_breakpoint" | "for_cycles", cycles = 1000) => {
      const sid = await createSessionInternal(true);
      if (!sid) return;
      setStatus("Running current source…");
      try {
        const result = await invoke<any>("session_run", {
          sessionId: sid,
          mode,
          cycles,
          maxInstructions: 5000,
          maxCycles: 200000,
          maxFrames: 120,
        });
        const pc = typeof result.pc === "number" ? result.pc.toString(16) : String(result.pc);
        setStatus(`Stopped: ${result.reason} at 0x${pc}`);
        appendDebug(`run stopped: ${result.reason} pc=0x${pc}`);
        await refreshDebug();
        await drawFrame();
        await pollEvents();
      } catch (e) {
        setStatus(String(e));
      }
    },
    [appendDebug, createSessionInternal, drawFrame, pollEvents, refreshDebug],
  );

  const setBreakpoint = useCallback(async () => {
    if (!sessionId) return;
    try {
      const id = await invoke<number>("session_set_breakpoint", {
        sessionId,
        address: parseNum(breakpointAddress),
      });
      setStatus(`Breakpoint ${id} at ${breakpointAddress}`);
      appendDebug(`breakpoint ${id} at ${breakpointAddress}`);
    } catch (e) {
      setStatus(String(e));
    }
  }, [appendDebug, breakpointAddress, sessionId]);

  const sendKey = useCallback(
    async (key: string, down: boolean) => {
      if (!sessionId) return;
      try {
        await invoke("session_input_key", { sessionId, key, value: down });
        await step("frames", 1);
      } catch (e) {
        setStatus(String(e));
      }
    },
    [sessionId, step],
  );

  const terminate = useCallback(async () => {
    if (!sessionId) return;
    try {
      await invoke("session_terminate", { sessionId });
      setSessionId(null);
      sessionRef.current = null;
      setSessionInfo(null);
      setRegisters(null);
      setDisassembly(null);
      setStatus("Session terminated");
      appendOutput("Session terminated");
      await refreshSessions();
    } catch (e) {
      setStatus(String(e));
    }
  }, [appendOutput, refreshSessions, sessionId]);

  const start = useCallback(async () => {
    const sid = await ensureSession();
    if (!sid) return;
    try {
      await invoke("session_start", { sessionId: sid });
      setSessionInfo((prev) => (prev ? { ...prev, state: "Running" as SessionState } : prev));
      setStatus("Running");
    } catch (e) {
      setStatus(String(e));
    }
  }, [ensureSession]);

  const pause = useCallback(async () => {
    if (!sessionId) return;
    try {
      await invoke("session_pause", { sessionId });
      setSessionInfo((prev) => (prev ? { ...prev, state: "Paused" as SessionState } : prev));
      setStatus("Paused");
    } catch (e) {
      setStatus(String(e));
    }
  }, [sessionId]);

  const display = sessionInfo?.capabilities.display;
  const sessionState = sessionInfo?.state ?? "no session";
  const platformCount = platforms ? `${platforms.platforms?.length ?? 0} platforms` : "loading";

  const renderTree = (nodes: FileNode[], depth = 0, prefix = ""): JSX.Element[] =>
    nodes.map((node) => {
      const key = `${prefix}/${node.name}`;
      if (node.path) {
        const isActive = activeFile === node.path;
        const isDirty = dirty.has(node.path);
        return (
          <button
            key={key}
            className={`tree-row file-row ${isActive ? "active" : ""}`}
            style={{ paddingLeft: 10 + depth * 12 }}
            onClick={() => openFile(node.path!)}
          >
            <Icon name="file" size={14} />
            <span className="tree-label">{node.name}</span>
            {isDirty && <span className="dirty-dot" aria-label="Unsaved" />}
          </button>
        );
      }
      const open = expandedFolders.has(key);
      return (
        <div key={key}>
          <button
            className="tree-row folder-row"
            style={{ paddingLeft: 10 + depth * 12 }}
            onClick={() =>
              setExpandedFolders((prev) => {
                const next = new Set(prev);
                if (next.has(key)) next.delete(key);
                else next.add(key);
                return next;
              })
            }
            aria-expanded={open}
          >
            <span className={`chevron ${open ? "open" : ""}`}>
              <Icon name="chevron" size={12} />
            </span>
            <Icon name="folder" size={14} />
            <span className="tree-label">{node.name}</span>
          </button>
          {open && node.children && <div>{renderTree(node.children, depth + 1, key)}</div>}
        </div>
      );
    });

  return (
    <div className="ide">
      <header className="topbar">
        <div className="brand">
          <span className="brand-icon"><Icon name="chip" size={18} /></span>
          <span className="brand-name">OpenRetroIDE</span>
          <span className="brand-version">v{API_VERSION}</span>
        </div>
        <div className="project-chip">
          <span className="muted">{projectPath}</span>
          <button className="btn compact" onClick={openProject} title="Open or change project">
            {project ? "Change" : "Open"}
          </button>
        </div>
        <div className="topbar-actions">
          <button className="btn ghost" onClick={saveActiveFile} disabled={!project || !activeFile || !dirty.has(activeFile)} title="Save active file">
            <Icon name="save" size={15} /><span className="btn-label">Save</span>
          </button>
          <button className="btn ghost" onClick={build} disabled={!project} title="Build project">
            <Icon name="build" size={15} /><span className="btn-label">Build</span>
          </button>
          <button className="btn primary" onClick={createSession} disabled={!project} title="Build and create a session">
            <Icon name="plus" size={15} /><span className="btn-label">New session</span>
          </button>
          <span className="divider" />
          <button className="btn ghost icon-only" onClick={start} disabled={!project} title="Start"><Icon name="play" size={15} /></button>
          <button className="btn ghost icon-only" onClick={pause} disabled={!sessionId} title="Pause"><Icon name="pause" size={15} /></button>
          <button className="btn ghost" onClick={() => step("instruction", 1)} disabled={!project} title="Step one instruction">
            <Icon name="step" size={15} /><span className="btn-label">Step</span>
          </button>
          <button className="btn accent" onClick={() => run("until_breakpoint")} disabled={!project} title="Run (creates a session automatically)">
            <Icon name="play" size={15} /><span className="btn-label">Run</span>
          </button>
          <button className="btn ghost icon-only danger" onClick={terminate} disabled={!sessionId} title="Terminate session"><Icon name="stop" size={15} /></button>
        </div>
      </header>

      <div className={`shell ${rightOpen ? "" : "no-right"}`}>
        <nav className="activity-bar" aria-label="Activity">
          <button className="activity active" title="Explorer" aria-label="Explorer"><Icon name="files" size={20} /></button>
          <button className={`activity ${rightOpen ? "selected" : ""}`} title="Toggle debug side bar" aria-label="Toggle debug side bar" onClick={() => setRightOpen((v) => !v)}><Icon name="debug" size={20} /></button>
          <button
            className={`activity ${bottomOpen && bottomTab === "terminal" ? "selected" : ""}`}
            title="Terminal"
            aria-label="Terminal"
            onClick={() => { setBottomOpen(true); setBottomTab("terminal"); }}
          >
            <Icon name="terminal" size={20} />
          </button>
          <div className="activity-spacer" />
          <div className="activity-meta" title={`${platformCount} registered`}>
            <span className="status-dot" />
          </div>
        </nav>

        <aside className="sidebar">
          <div className="sidebar-section grow">
            <div className="sidebar-header">
              <span>Explorer</span>
              <button className="icon-btn" onClick={refreshSessions} title="Refresh sessions"><Icon name="refresh" size={14} /></button>
            </div>
            <div className="path-row">
              <input
                className="text-input"
                value={projectPath}
                onChange={(e) => setProjectPath(e.target.value)}
                onKeyDown={(e) => { if (e.key === "Enter") void openProject(); }}
                spellCheck={false}
                aria-label="Project directory"
              />
              <button className="btn compact" onClick={() => void openProject()} title="Open or change project">
                Open
              </button>
            </div>
            {project ? (
              <div className="tree" role="tree" aria-label="Project files">
                {renderTree(tree)}
              </div>
            ) : (
              <div className="empty small">
                <p>No folder open.</p>
                <p className="muted">Enter a project path and choose Open. Try <code>examples/cpm/hello-z80</code> or <code>examples/zx-spectrum/border</code>.</p>
              </div>
            )}
          </div>
          <div className="sidebar-section sessions-section">
            <div className="sidebar-header">
              <span>Live sessions</span>
              <span className="count-badge">{sessions.length}</span>
            </div>
            {sessions.length === 0 ? (
              <div className="empty small">
                <p>No live sessions.</p>
                <p className="muted">Create one here, or attach to a daemon session.</p>
              </div>
            ) : (
              <div className="session-list">
                {sessions.map((s) => (
                  <button
                    key={s.session_id}
                    className={`session-row ${s.session_id === sessionId ? "active" : ""}`}
                    onClick={() => attachSession(s.session_id)}
                    title={s.session_id}
                  >
                    <span className={`session-state-dot ${s.info.state.toLowerCase()}`} />
                    <span className="session-id">{s.session_id.slice(0, 8)}</span>
                    <span className="session-meta">{s.info.platform}</span>
                    <span className="session-meta">{s.info.state}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
          <div className="sidebar-section sidebar-footer">
            <span className="muted">{platforms?.platforms?.length ?? 0} platforms · {platforms?.backends?.length ?? 0} backends</span>
          </div>
        </aside>

        <main className="main">
          <div className="tabbar">
            <div className="tabs" role="tablist" aria-label="Open files">
              {openFiles.length === 0 && <span className="tab-empty">No open editors</span>}
              {openFiles.map((path) => {
                const isActive = activeFile === path;
                const isDirty = dirty.has(path);
                return (
                  <div key={path} className={`tab ${isActive ? "active" : ""}`} role="tab" aria-selected={isActive}>
                    <button className="tab-main" onClick={() => setActiveFile(path)} title={path}>
                      <Icon name="file" size={13} />
                      <span>{basename(path)}</span>
                      {isDirty && <span className="dirty-dot" aria-label="Unsaved" />}
                    </button>
                    <button className="tab-close" onClick={() => closeFile(path)} aria-label={`Close ${basename(path)}`}>
                      <Icon name="close" size={12} />
                    </button>
                  </div>
                );
              })}
            </div>
            <div className="tabbar-actions">
              <button className="icon-btn" onClick={() => setBottomOpen((v) => !v)} title="Toggle panel"><Icon name="collapse" size={15} /></button>
            </div>
          </div>

          <section className="editor-wrap">
            {project && activeFile ? (
              <Editor
                height="100%"
                theme="vs-dark"
                language="retro-asm"
                path={activeFile}
                value={fileContents[activeFile] ?? ""}
                onChange={updateSource}
                beforeMount={registerRetroAssembly}
                options={{
                  fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
                  fontSize: 14,
                  lineHeight: 1.5,
                  minimap: { enabled: false },
                  scrollBeyondLastLine: false,
                  automaticLayout: true,
                  padding: { top: 12 },
                  renderLineHighlight: "line",
                }}
              />
            ) : (
              <div className="welcome">
                <div className="welcome-mark"><Icon name="chip" size={34} /></div>
                <h1>Open a project to start building</h1>
                <p>Enter a project directory in the Explorer, or start from one of the examples below. Build, run and debug CHIP-8, CP/M 8080/Z80 and ZX Spectrum projects without leaving this window.</p>
                <div className="welcome-actions">
                  <button className="btn primary" onClick={openProject}><Icon name="files" size={15} /> Open project</button>
                  <span className="muted">Default: examples/chip8/graphics</span>
                </div>
                <div className="example-grid" aria-label="Example projects">
                  {EXAMPLES.map((example) => (
                    <button
                      key={example.path}
                      className="example-card"
                      onClick={() => void openProjectAt(example.path)}
                      title={`Open ${example.path}`}
                    >
                      <strong>{example.label}</strong>
                      <code>{example.path}</code>
                    </button>
                  ))}
                </div>
                <div className="shortcut-grid">
                  <div><kbd>Build</kbd><span>Assemble source and show diagnostics</span></div>
                  <div><kbd>New session</kbd><span>Build and start an emulator session</span></div>
                  <div><kbd>Terminal</kbd><span>Bottom panel, CP/M I/O via xterm.js</span></div>
                  <div><kbd>Debug</kbd><span>Right side bar: registers, memory, disassembly</span></div>
                </div>
              </div>
            )}
          </section>

          {bottomOpen && (
            <section className="bottom-panel">
              <div className="panel-tabs" role="tablist" aria-label="Panel">
                <button className={`panel-tab ${bottomTab === "terminal" ? "active" : ""}`} onClick={() => setBottomTab("terminal")}>Terminal</button>
                <button className={`panel-tab ${bottomTab === "output" ? "active" : ""}`} onClick={() => setBottomTab("output")}>Output</button>
                <button className={`panel-tab ${bottomTab === "problems" ? "active" : ""}`} onClick={() => setBottomTab("problems")}>
                  Problems {diagnostics.length > 0 && <span className="tab-count">{diagnostics.length}</span>}
                </button>
                <button className={`panel-tab ${bottomTab === "debug" ? "active" : ""}`} onClick={() => setBottomTab("debug")}>Debug Console</button>
                <div className="panel-spacer" />
                <button className="icon-btn" onClick={() => setBottomOpen(false)} title="Close panel"><Icon name="close" size={14} /></button>
              </div>
              <div className="panel-body">
                <div className={`panel-view terminal-view ${bottomTab === "terminal" ? "" : "hidden"}`} ref={termRef} />
                <div className={`panel-view log-view ${bottomTab === "output" ? "" : "hidden"}`}>
                  <pre>{outputLines.length ? outputLines.join("\n") : "Build and session output appears here."}</pre>
                </div>
                <div className={`panel-view problems-view ${bottomTab === "problems" ? "" : "hidden"}`}>
                  {diagnostics.length === 0 ? (
                    <div className="empty-panel">No problems. Run Build to check the active project.</div>
                  ) : (
                    diagnostics.map((d, i) => (
                      <div key={i} className={`problem-row ${d.severity.toLowerCase()}`}>
                        <span className="problem-severity">{d.severity}</span>
                        <code>{d.span ? `${d.span.file}:${d.span.start_line}:${d.span.start_column}` : "project"}</code>
                        <span>{d.message}</span>
                      </div>
                    ))
                  )}
                </div>
                <div className={`panel-view log-view ${bottomTab === "debug" ? "" : "hidden"}`}>
                  <pre>{debugLines.length ? debugLines.join("\n") : "Session events and debugger stops appear here."}</pre>
                </div>
              </div>
            </section>
          )}
        </main>

        {rightOpen && (
          <aside className="right-sidebar">
            <div className="sidebar-header">
              <span>Debug</span>
              <div className="row compact-row">
                <button className="btn ghost compact" onClick={refreshDebug} disabled={!sessionId}>Refresh</button>
                <button className="icon-btn" onClick={() => setRightOpen(false)} title="Close debug side bar"><Icon name="close" size={14} /></button>
              </div>
            </div>

            <div className="debug-section screen-section">
              <div className="section-label">Screen</div>
              {sessionInfo && display ? (
                <div className="screen-frame">
                  <canvas ref={canvasRef} className="canvas" />
                  <div className="keypad">
                    {Array.from({ length: 16 }).map((_, k) => (
                      <button
                        key={k}
                        className="key-btn"
                        onPointerDown={() => sendKey(k.toString(16), true)}
                        onPointerUp={() => sendKey(k.toString(16), false)}
                        disabled={!sessionId}
                      >
                        {k.toString(16).toUpperCase()}
                      </button>
                    ))}
                  </div>
                </div>
              ) : sessionInfo ? (
                <div className="empty-panel">This machine has no framebuffer. Use the terminal panel below for CP/M I/O.</div>
              ) : (
                <div className="empty-panel">Create or attach a session to inspect its machine.</div>
              )}
            </div>

            <div className="debug-section">
              <div className="section-label">Session</div>
              {sessionInfo ? (
                <dl className="meta-grid">
                  <div><dt>Id</dt><dd>{sessionInfo.session_id.slice(0, 8)}</dd></div>
                  <div><dt>Platform</dt><dd>{sessionInfo.platform}</dd></div>
                  <div><dt>State</dt><dd><span className={`state-pill ${sessionInfo.state.toLowerCase()}`}>{sessionInfo.state}</span></dd></div>
                  <div><dt>Backend</dt><dd>{sessionInfo.backend}</dd></div>
                  <div><dt>Machine</dt><dd>{sessionInfo.machine_config}</dd></div>
                  <div><dt>Arch</dt><dd>{sessionInfo.architecture}</dd></div>
                </dl>
              ) : (
                <div className="empty-panel">No active session.</div>
              )}
            </div>

            <div className="debug-section">
              <div className="section-label">Registers</div>
              {registers ? (
                <div className="reg-grid">
                  {registers.registers.map((r) => (
                    <div className={`reg ${r.id === "pc" ? "pc" : ""}`} key={r.id}>
                      <span>{r.name}</span>
                      <code>0x{r.value.toString(16).padStart(2, "0")}</code>
                    </div>
                  ))}
                </div>
              ) : (
                <div className="empty-panel">No register state yet.</div>
              )}
            </div>

            <div className="debug-section">
              <div className="section-label">Memory & disassembly</div>
              <div className="input-row">
                <input className="text-input" value={memoryAddress} onChange={(e) => setMemoryAddress(e.target.value)} aria-label="Memory address" />
                <input className="text-input narrow" value={memoryLength} onChange={(e) => setMemoryLength(e.target.value)} aria-label="Memory length" />
                <button className="btn ghost compact" onClick={refreshDebug} disabled={!sessionId}>Read</button>
              </div>
              <code className="memory">{memoryHex || "—"}</code>
              <div className="disassembly">
                {disassembly ? (
                  disassembly.instructions.map((ins) => (
                    <div key={ins.address} className="ins">
                      <code>{ins.address.toString(16).padStart(4, "0")}</code>
                      <span>{ins.text}</span>
                      {ins.source && <em>{ins.source.file}:{ins.source.start_line}</em>}
                    </div>
                  ))
                ) : (
                  <div className="empty-panel">No disassembly yet.</div>
                )}
              </div>
            </div>

            <div className="debug-section">
              <div className="section-label">Breakpoints</div>
              <div className="input-row">
                <input className="text-input" value={breakpointAddress} onChange={(e) => setBreakpointAddress(e.target.value)} aria-label="Breakpoint address" />
                <button className="btn ghost compact" onClick={setBreakpoint} disabled={!sessionId}>Add</button>
              </div>
            </div>
          </aside>
        )}
      </div>

      <footer className="statusbar">
        <div className="status-left">
          <span className={`status-pulse ${sessionState.toLowerCase().replace(" ", "-")}`} />
          <span>{status}</span>
        </div>
        <div className="status-right">
          <span>{project?.manifest.project.platform ?? "no project"}</span>
          <span>{sessionState}</span>
          <span>{platformCount}</span>
        </div>
      </footer>
    </div>
  );
}
