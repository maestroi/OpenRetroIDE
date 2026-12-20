import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import Editor from "@monaco-editor/react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import {
  API_VERSION,
  type CapabilityCatalog,
  type CpuStateView,
  type Diagnostic,
  type DisassemblyView,
  type SessionInfo,
} from "./generated/retro-api";

type ProjectFile = { path: string; content: string };
type ProjectPayload = {
  root: string;
  manifest: { project: { name: string; platform: string; architecture: string } };
  files: ProjectFile[];
};
type SessionCreated = { session_id: string; info: SessionInfo };
type BuildResult = {
  ok: boolean;
  artifact: string;
  bytes: number;
  diagnostics: Diagnostic[];
  stderr: string;
};

type EventMessage = {
  kind: string;
  seq?: number;
  payload?: { kind?: string; bytes?: number[]; metadata?: { width: number; height: number } };
};

type SessionSummary = { session_id: string; info: SessionInfo };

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

export default function App() {
  const [platforms, setPlatforms] = useState<any>(null);
  const [projectPath, setProjectPath] = useState("examples/chip8/graphics");
  const [project, setProject] = useState<ProjectPayload | null>(null);
  const [selectedFile, setSelectedFile] = useState("src/main.asm");
  const [source, setSource] = useState("");
  const [diagnostics, setDiagnostics] = useState<Diagnostic[]>([]);
  const [status, setStatus] = useState("Ready");
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [sessionInfo, setSessionInfo] = useState<SessionInfo | null>(null);
  const [registers, setRegisters] = useState<CpuStateView | null>(null);
  const [memoryAddress, setMemoryAddress] = useState("0x200");
  const [memoryLength, setMemoryLength] = useState("32");
  const [memoryHex, setMemoryHex] = useState("");
  const [disassembly, setDisassembly] = useState<DisassemblyView | null>(null);
  const [breakpointAddress, setBreakpointAddress] = useState("0x20a");
  const [events, setEvents] = useState<string[]>([]);
  const [sessions, setSessions] = useState<SessionSummary[]>([]);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const termRef = useRef<HTMLDivElement | null>(null);
  const terminalRef = useRef<Terminal | null>(null);
  const fitRef = useRef<FitAddon | null>(null);
  const sessionRef = useRef<string | null>(null);

  useEffect(() => {
    sessionRef.current = sessionId;
  }, [sessionId]);

  useEffect(() => {
    invoke<any>("platforms")
      .then((p) => setPlatforms(p))
      .catch((e) => setStatus(String(e)));
  }, []);

  useEffect(() => {
    if (!termRef.current || terminalRef.current) return;
    const term = new Terminal({
      convertEol: true,
      cursorBlink: true,
      fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
      fontSize: 13,
      theme: { background: "#0d1117", foreground: "#e6edf3", cursor: "#58a6ff" },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(termRef.current);
    fit.fit();
    term.onData((data) => {
      const sid = sessionRef.current;
      if (sid) {
        invoke("session_terminal_input", { sessionId: sid, text: data }).catch(() => {});
      }
    });
    terminalRef.current = term;
    fitRef.current = fit;
    return () => {
      term.dispose();
      terminalRef.current = null;
    };
  }, []);

  const parseNum = (text: string): number => {
    const t = text.trim();
    return t.toLowerCase().startsWith("0x") ? Number.parseInt(t.slice(2), 16) : Number.parseInt(t, 10);
  };

  const openProject = useCallback(async () => {
    try {
      const p = await invoke<ProjectPayload>("open_project", { path: projectPath });
      setProject(p);
      const first = p.files[0];
      if (first) {
        setSelectedFile(first.path);
        setSource(first.content);
      }
      setDiagnostics([]);
      setStatus(`Opened ${p.manifest.project.name}`);
    } catch (e) {
      setStatus(String(e));
    }
  }, [projectPath]);

  const selectFile = (file: ProjectFile) => {
    setSelectedFile(file.path);
    setSource(file.content);
  };

  const saveFile = useCallback(async () => {
    if (!project) return;
    try {
      await invoke("save_file", { path: projectPath, file: selectedFile, content: source });
      setStatus(`Saved ${selectedFile}`);
    } catch (e) {
      setStatus(String(e));
    }
  }, [project, projectPath, selectedFile, source]);

  const build = useCallback(async () => {
    try {
      const out = await invoke<BuildResult>("build_project", { path: projectPath });
      setDiagnostics(out.diagnostics);
      setStatus(out.ok ? `Built ${out.artifact} (${out.bytes} bytes)` : "Build failed");
      return out.ok;
    } catch (e) {
      setStatus(String(e));
      return false;
    }
  }, [projectPath]);

  const refreshDebug = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      const regs = await invoke<CpuStateView>("session_registers", { sessionId: sid });
      setRegisters(regs);
      const mem = await invoke<{ bytes: number[] }>("session_memory_read", {
        sessionId: sid,
        address: parseNum(memoryAddress),
        length: Math.max(1, parseNum(memoryLength)),
      });
      setMemoryHex(mem.bytes.map((b) => b.toString(16).padStart(2, "0")).join(" "));
      const dis = await invoke<DisassemblyView>("session_disassemble", {
        sessionId: sid,
        address: parseNum(memoryAddress),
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
      const ctx = canvas.getContext("2d");
      if (!ctx) return;
      const width = 64;
      const height = 32;
      const scale = 8;
      canvas.width = width * scale;
      canvas.height = height * scale;
      ctx.fillStyle = "#071018";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.fillStyle = "#8ff0ff";
      for (let i = 0; i < width * height; i++) {
        const bit = (bytes[i >> 3] ?? 0) & (0x80 >> (i % 8));
        if (bit) {
          ctx.fillRect((i % width) * scale, Math.floor(i / width) * scale, scale, scale);
        }
      }
      await refreshDebug();
    } catch {
      // A CP/M session has no framebuffer.
    }
  }, [refreshDebug]);

  const pollEvents = useCallback(async () => {
    const sid = sessionRef.current;
    if (!sid) return;
    try {
      const payload = await invoke<{ messages: EventMessage[] }>("session_events", {
        sessionId: sid,
        max: 200,
      });
      if (!payload.messages.length) return;
      const lines: string[] = [];
      for (const msg of payload.messages) {
        if (msg.kind === "event" && msg.payload?.kind === "terminal_output") {
          const bytes = new Uint8Array(msg.payload.bytes ?? []);
          terminalRef.current?.write(new TextDecoder().decode(bytes));
          lines.push(`terminal output (${bytes.length} bytes)`);
        } else if (msg.kind === "event") {
          lines.push(`${msg.seq ?? "?"} ${msg.payload?.kind ?? "event"}`);
        } else if (msg.kind === "lagged") {
          lines.push("observer lagged; resynchronising");
        } else if (msg.kind === "resync") {
          lines.push(`resync at seq ${msg.seq ?? 0}`);
        }
      }
      if (lines.length) setEvents((prev) => [...lines.slice(-40), ...prev].slice(0, 80));
      await drawFrame();
    } catch {
      // ignore poll errors while no session is active
    }
  }, [drawFrame]);

  useEffect(() => {
    if (!sessionId) return;
    const timer = window.setInterval(() => {
      pollEvents();
    }, 150);
    return () => window.clearInterval(timer);
  }, [sessionId, pollEvents]);

  const createSession = useCallback(async () => {
    const ok = await build();
    if (!ok) return;
    try {
      const created = await invoke<SessionCreated>("create_session", {
        path: projectPath,
        clockMode: "deterministic",
      });
      setSessionId(created.session_id);
      sessionRef.current = created.session_id;
      setSessionInfo(created.info);
      setEvents([]);
      terminalRef.current?.clear();
      setStatus(`Session ${created.session_id.slice(0, 8)} created`);
      await refreshDebug();
      await drawFrame();
    } catch (e) {
      setStatus(String(e));
    }
  }, [build, drawFrame, projectPath, refreshDebug]);

  const refreshSessions = useCallback(async () => {
    try {
      const payload = await invoke<{ sessions: SessionSummary[] }>("list_sessions");
      setSessions(payload.sessions);
      setStatus(`${payload.sessions.length} session(s)`);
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
        setSessionInfo(attached.info);
        setEvents([]);
        terminalRef.current?.clear();
        setStatus(`Attached to ${attached.session_id.slice(0, 8)} (observer)`);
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
      if (!sessionId) return;
      try {
        await invoke("session_step", { sessionId, unit, count });
        await refreshDebug();
        await drawFrame();
        await pollEvents();
      } catch (e) {
        setStatus(String(e));
      }
    },
    [sessionId, refreshDebug, drawFrame, pollEvents],
  );

  const run = useCallback(
    async (mode: "until_breakpoint" | "for_cycles", cycles = 1000) => {
      if (!sessionId) return;
      setStatus("Running…");
      try {
        const result = await invoke<any>("session_run", { sessionId, mode, cycles });
        setStatus(`Stopped: ${result.reason} at ${result.pc?.toString(16)}`);
        await refreshDebug();
        await drawFrame();
        await pollEvents();
      } catch (e) {
        setStatus(String(e));
      }
    },
    [sessionId, refreshDebug, drawFrame, pollEvents],
  );

  const setBreakpoint = useCallback(async () => {
    if (!sessionId) return;
    try {
      const id = await invoke<number>("session_set_breakpoint", {
        sessionId,
        address: parseNum(breakpointAddress),
      });
      setStatus(`Breakpoint ${id} at ${breakpointAddress}`);
    } catch (e) {
      setStatus(String(e));
    }
  }, [sessionId, breakpointAddress]);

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
      setStatus("Session terminated");
    } catch (e) {
      setStatus(String(e));
    }
  }, [sessionId]);

  const display = sessionInfo?.capabilities.display;
  const caps: CapabilityCatalog | null = sessionInfo?.capabilities ?? null;
  const platformText = platforms
    ? `${platforms.platforms?.length ?? 0} platforms · ${platforms.backends?.length ?? 0} backends`
    : "loading…";

  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">
          <span className="brand-mark">◈</span>
          <div>
            <strong>OpenRetroIDE</strong>
            <div className="muted">contracts v{API_VERSION} · {platformText}</div>
          </div>
        </div>
        <label className="field-label">Project directory</label>
        <input
          className="text-input"
          value={projectPath}
          onChange={(e) => setProjectPath(e.target.value)}
          spellCheck={false}
        />
        <div className="row">
          <button className="primary" onClick={openProject}>Open</button>
          <button onClick={build}>Build</button>
          <button onClick={createSession} disabled={!project}>New session</button>
        </div>
        <div className="section-title">Live sessions</div>
        <div className="row">
          <button onClick={refreshSessions}>Refresh</button>
        </div>
        <div className="file-list">
          {sessions.map((s) => (
            <button
              key={s.session_id}
              className={s.session_id === sessionId ? "file active" : "file"}
              onClick={() => attachSession(s.session_id)}
            >
              {s.session_id.slice(0, 8)} · {s.info.platform}/{s.info.state}
            </button>
          ))}
        </div>
        {project && (
          <>
            <div className="section-title">Files</div>
            <div className="file-list">
              {project.files.map((f) => (
                <button
                  key={f.path}
                  className={f.path === selectedFile ? "file active" : "file"}
                  onClick={() => selectFile(f)}
                >
                  {f.path}
                </button>
              ))}
            </div>
          </>
        )}
        {diagnostics.length > 0 && (
          <>
            <div className="section-title">Diagnostics</div>
            <div className="diagnostics">
              {diagnostics.map((d, i) => (
                <div key={i} className={`diag ${d.severity.toLowerCase()}`}>
                  {d.span ? `${d.span.file}:${d.span.start_line}:${d.span.start_column} ` : ""}
                  {d.message}
                </div>
              ))}
            </div>
          </>
        )}
        {caps && (
          <>
            <div className="section-title">Capabilities</div>
            <div className="cap-list">
              {caps.entries.map((c) => (
                <span key={c.kind} className={`chip ${c.availability.state}`}>{c.kind}</span>
              ))}
            </div>
          </>
        )}
      </aside>

      <main className="workspace">
        <section className="editor-pane">
          <div className="toolbar">
            <span className="file-name">{selectedFile}</span>
            {project && <span className="muted">{project.manifest.project.platform} · {project.manifest.project.architecture}</span>}
            <button onClick={saveFile} disabled={!project}>Save</button>
          </div>
          <Editor
            height="100%"
            theme="vs-dark"
            language="retro-asm"
            value={source}
            onChange={(v) => setSource(v ?? "")}
            beforeMount={registerRetroAssembly}
            options={{
              fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
              fontSize: 14,
              minimap: { enabled: false },
              scrollBeyondLastLine: false,
              automaticLayout: true,
            }}
          />
        </section>

        <section className="right-pane">
          <div className="toolbar">
            <span className="status">{status}</span>
            <div className="row">
              <button onClick={() => invoke("session_start", { sessionId }).catch((e) => setStatus(String(e)))} disabled={!sessionId}>Start</button>
              <button onClick={() => invoke("session_pause", { sessionId }).catch((e) => setStatus(String(e)))} disabled={!sessionId}>Pause</button>
              <button onClick={() => step("instruction", 1)} disabled={!sessionId}>Step</button>
              <button onClick={() => run("until_breakpoint")} disabled={!sessionId}>Run</button>
              <button onClick={() => run("for_cycles", 1000)} disabled={!sessionId}>Cycles</button>
              <button className="danger" onClick={terminate} disabled={!sessionId}>Terminate</button>
            </div>
          </div>

          <div className="panels">
            <section className="panel">
              <div className="panel-title">Display · framebuffer (raw binary IPC)</div>
              <div className="display-wrap">
                {display ? (
                  <canvas ref={canvasRef} className="canvas" />
                ) : (
                  <div className="empty">No framebuffer capability. Use the terminal for CP/M.</div>
                )}
              </div>
              {display && (
                <div className="keypad">
                  {Array.from({ length: 16 }).map((_, k) => (
                    <button
                      key={k}
                      onPointerDown={() => sendKey(k.toString(16), true)}
                      onPointerUp={() => sendKey(k.toString(16), false)}
                      disabled={!sessionId}
                    >
                      {k.toString(16).toUpperCase()}
                    </button>
                  ))}
                </div>
              )}
            </section>

            <section className="panel">
              <div className="panel-title">Terminal · xterm.js</div>
              <div className="terminal-wrap" ref={termRef} />
            </section>

            <section className="panel">
              <div className="panel-title">Registers</div>
              {registers ? (
                <div className="reg-grid">
                  {registers.registers.map((r) => (
                    <div className="reg" key={r.id}>
                      <span>{r.name}</span>
                      <code>0x{r.value.toString(16).padStart(2, "0")}</code>
                    </div>
                  ))}
                </div>
              ) : (
                <div className="empty">No session</div>
              )}
            </section>

            <section className="panel">
              <div className="panel-title">Memory & disassembly</div>
              <div className="row">
                <input className="text-input short" value={memoryAddress} onChange={(e) => setMemoryAddress(e.target.value)} />
                <input className="text-input short" value={memoryLength} onChange={(e) => setMemoryLength(e.target.value)} />
                <button onClick={refreshDebug} disabled={!sessionId}>Read</button>
                <input className="text-input short" value={breakpointAddress} onChange={(e) => setBreakpointAddress(e.target.value)} />
                <button onClick={setBreakpoint} disabled={!sessionId}>Break</button>
              </div>
              <code className="memory">{memoryHex || "—"}</code>
              <div className="disassembly">
                {disassembly?.instructions.map((ins) => (
                  <div key={ins.address} className="ins">
                    <code>{ins.address.toString(16).padStart(4, "0")}</code>
                    <span>{ins.text}</span>
                    {ins.source && <em>{ins.source.file}:{ins.source.start_line}</em>}
                  </div>
                ))}
              </div>
            </section>

            <section className="panel">
              <div className="panel-title">Events</div>
              <div className="event-log">
                {events.length === 0 ? <div className="empty">No events yet</div> : events.map((e, i) => <div key={i}>{e}</div>)}
              </div>
            </section>
          </div>
        </section>
      </main>
    </div>
  );
}
