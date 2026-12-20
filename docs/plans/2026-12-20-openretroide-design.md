# OpenRetroIDE Design

Date: 2026-12-20
Status: Approved

## Goal

Build a reusable, headless-capable retro development environment whose core is a
set of standalone Rust crates. The desktop GUI, command-line interface and MCP
server are thin clients of one engine. Qwen8080, OpenChip-8 and QwenGB remain
independent repositories consumed through pinned Git dependencies; OpenRetroIDE
owns adapters, unified platform interfaces and development tooling.

## Principles

- The embeddable Rust engine is the single source of truth for session state.
- `retro-api` contains transport-independent serializable contracts and no
  runtime, emulator, Tauri or frontend dependencies.
- `retro-engine` is a thin facade over project, build and session services.
- Concrete adapters are selected only in composition roots through
  feature-gated `retro-backends`.
- Frontends never access emulator internals or implement business logic.
- Unsupported capabilities are explicit; temporarily unavailable capabilities
  have a structured reason and are distinct from unsupported ones.
- No speculative audio, replay, profiling or daemon implementation until a
  concrete backend requires it.

## Workspace and dependency direction

- `retro-api` — serializable IDs, capability descriptors, diagnostics, build
  artifacts, session commands/responses/events, snapshot metadata and errors.
- `retro-platform` — small, composable adapter SPI traits for architecture,
  machine execution, CPU/memory inspection, breakpoints/watchpoints,
  disassembly, framebuffer, terminal/serial I/O, input, storage, snapshots and
  metrics. Audio, replay and profiling remain planned capability kinds without
  detailed interfaces until required.
- `retro-session` — session manager, lifecycle state machine, ownership/admin
  separation, worker threads, command serialization, subscriptions, breakpoint
  coordination, bounded observation queues, snapshot orchestration and shutdown.
- `retro-build` — build job orchestration, cancellation, diagnostics, artifacts
  and debug symbol storage.
- `retro-project` — versioned portable project manifests and file operations.
- `retro-engine` — public facade combining platform/toolchain registries,
  projects, builds and sessions.
- `retro-platform-chip8`, `retro-toolchain-chip8` — adapters for OpenChip-8 and
  upstream `chip8-asm`.
- `retro-platform-qwen8080`, `retro-toolchain-qwen8080` — adapters for Qwen8080
  cores and `i8080-asm`.
- `retro-backends` — feature-gated registration bundle (`chip8`, `qwen8080`,
  later `qwengb`).
- `retro-cli`, `retro-mcp` and `apps/desktop` — thin frontends.
- `retro-daemon` — reserved future milestone exposing the same serializable
  session API over a local socket.

Dependency direction: `frontends -> retro-engine -> services/SPI -> retro-api`.
Adapters depend on pinned emulator repositories and the SPI. No Tauri, UI or
emulator-specific type appears in the engine API.

## Identity and capabilities

- `PlatformId`: target machine or execution environment (`chip8`, `cpm`,
  `zx-spectrum`, `gameboy`).
- `ArchitectureId`: instruction set (`chip8`, `i8080`, `z80`, `lr35902`).
- `BackendId`: emulator implementation (`openchip8`, `qwen8080`, `qwengb`).
- Stable `MachineConfigId` and `ToolchainId` values identify configurations and
  toolchains within platforms.
- A backend may support multiple platforms and architectures. Registry keys are
  `(PlatformId, BackendId)` and reject duplicates.
- Capabilities are discovered per session from platform, machine config,
  architecture, backend and current state. Each capability has a structured
  descriptor. A backend implements only capabilities it genuinely supports.
- Platform-specific features use namespaced extension traits/descriptors without
  changing common interfaces.

## Session runtime

- `SessionManager` creates unique `SessionId` sessions.
- Lifecycle: create, start, pause, reset, terminate. Reset returns to paused
  initial state; terminate is final.
- Exactly one `ExecutionOwner` lease exists per session. Session administration
  is a separate `SessionAdmin` authority that can pause, reset, terminate,
  recover and reassign ownership even when the owner is abandoned or stale.
- Dropping an owner pauses by default. Sessions configured with
  `OwnerDisconnectPolicy::Continue` keep running.
- Commands are serializable and correlated by `command_id`. Responses are
  structured. Events carry monotonic per-session sequence numbers.
- One execution worker owns the backend. Commands enter one queue and are
  processed serially. Ownership checks reject stale or unauthorized commands.
- Observers subscribe read-only and never block execution. Registration and the
  initial state snapshot are serialized on the worker so events start at
  `seq + 1` with no gap.

## Execution, time and debugging

- A halted CPU is not a stopped machine. Halted CPUs may receive interrupts while
  peripherals and emulated timers continue advancing.
- Emulated time counters (instructions, virtual cycles, frames, timers) are
  independent of wall-clock time. `RealTime`, `Unrestricted` and `Deterministic`
  modes control pacing/advancement without changing machine outcomes.
- The worker executes bounded instruction/cycle batches and drains commands
  between batches. Breakpoints are checked before each instruction in a batch;
  watchpoints are checked after the committed write.
- Step units and quantization are advertised per session. `Instruction` executes
  one architectural instruction; `Cycles(n)` follows the adapter's documented
  boundary rule; `Frame(n)` advances the frame schedule and timers.
- Bounded headless operations include `run_for_cycles`,
  `run_until_breakpoint` and `run_until_condition`, with explicit budgets and
  cancellation.
- Breakpoint hits pause before executing the breakpointed instruction; stepping
  executes one instruction and reports a breakpoint at the new PC without
  executing it. Watchpoint hits pause after the triggering instruction.
- Memory inspection uses side-effect-free peek APIs, distinct from normal
  emulated bus access. Modification rejects read-only/unmapped ranges.
- Snapshots carry compatibility metadata: backend identity/version, platform,
  machine config, architecture, snapshot format version and program/firmware
  identity. Restore validates compatibility and leaves state unchanged on
  failure. Restore advances state revision, invalidates stale caches and emits
  resync state.
- Observation defaults to CPU/memory updates on stops only. Optional sampling
  uses instruction/cycle intervals; memory subscriptions target ranges and
  triggers. Framebuffer updates are coalesced; terminal and reliable debugger
  events are ordered. All observer queues are bounded. Slow observers receive
  explicit lag/overflow and resubscribe to a fresh snapshot.
- `Engine::shutdown()` and drop stop and join workers so frontend exit cannot
  leave orphaned execution threads.

## Projects, toolchains and frontends

- Each project has a versioned portable `retroide.toml` naming platform, machine
  config, architecture, backend, toolchain, sources and outputs. Personal IDE
  settings live in the OS user config directory and are never read by builds,
  tests or CI.
- `i8080-asm` upstream gains line/column diagnostics, symbols, source maps and
  artifact metadata while preserving its existing API/CLI.
- OpenChip-8 gains a standalone upstream `chip8-asm` crate and CLI with standard
  instructions, labels, constants, data/sprite declarations, comments,
  line/column diagnostics, deterministic output, source maps and tests.
- OpenRetroID adapter crates wrap upstream toolchains only.
- `retro-cli` provides headless project/build/run/test/debug commands.
- `retro-mcp` exposes the same engine operations over MCP stdio.
- The Tauri 2 host injects adapters and calls `retro-engine`; React/TypeScript
  uses Monaco for editing and xterm.js for terminal I/O. Framebuffer/audio use
  shared buffers in-process and raw binary paths over Tauri IPC, not JSON pixel
  arrays.
- TypeScript contract types are generated from Rust via an optional `ts` feature
  and checked in CI.

## Milestones

M0 contracts/conformance foundation; M1 CHIP-8 headless vertical slice; M2
Qwen8080 headless vertical slice; M3 session semantics/conformance hardening;
M4 desktop vertical slice; M5 MCP automation/headless tests; M6 reproducibility
and upgrade safety.
