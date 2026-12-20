# OpenRetroIDE

An extensible retro development environment with a reusable Rust engine at its
core. The desktop app (Tauri 2 + React/TypeScript), headless CLI and MCP server
are thin clients of the same engine; none of them own emulator state.

## Workspace

- `crates/retro-api` — lightweight serializable contracts (IDs, capability
  descriptors, diagnostics, build artifacts, session commands/responses/events,
  snapshot metadata and structured errors). No runtime, emulator, Tauri or
  frontend dependencies.
- `crates/retro-platform` — small capability-driven adapter SPI: architecture,
  execution, CPU/memory inspection, display, terminal, input, snapshot,
  toolchain and platform registration.
- `crates/retro-session` — in-process session runtime: unique IDs, lifecycle,
  separate admin/owner authorities, one serialized command queue per session,
  bounded observer queues with lag/resync, breakpoints/watchpoints, bounded
  runs, cancellation, snapshots and shutdown joining.
- `crates/retro-build` / `crates/retro-project` — build orchestration and
  versioned portable `retroide.toml` manifests. Personal IDE settings live in
  the OS user config directory and are never read by builds, tests or CI.
- `crates/retro-engine` — thin injected facade used by every frontend.
- `crates/retro-conformance` — reusable adapter/toolchain conformance suite.
- `crates/retro-platform-chip8`, `crates/retro-toolchain-chip8` — OpenChip-8
  adapter and upstream `chip8-asm` adapter.
- `crates/retro-platform-qwen8080`, `crates/retro-toolchain-qwen8080`,
  `crates/retro-toolchain-z80` — Qwen8080 CP/M and ZX Spectrum adapter,
  upstream `i8080-asm` adapter and upstream `z80-asm` adapter.
- `crates/retro-backends` — feature-gated composition bundle (`chip8`,
  `qwen8080`).
- `crates/retro-cli` (`retro`) — headless build/run/debug CLI.
- `crates/retro-daemon` (`retro-daemon`) — local Unix-socket session daemon and
  `DaemonClient`/`RemoteSession` client transport.
- `crates/retro-mcp` (`retro-mcp`) — MCP stdio server over the same engine,
  locally or connected to a running daemon.
- `apps/desktop` — Tauri 2 host + React/TypeScript UI with Monaco and xterm.js;
  runs in-process or attaches to the same daemon session as MCP.
- `examples/chip8/*`, `examples/cpm/hello`, `examples/cpm/hello-z80`,
  `examples/zx-spectrum/border` — end-to-end projects.

## Quick start

```sh
# Build and run the four original CHIP-8 examples
cargo run -q -p retro-cli -- build examples/chip8/graphics
cargo run -q -p retro-cli -- run examples/chip8/graphics --frames 1

# Build and run the original CP/M 8080 example
cargo run -q -p retro-cli -- build examples/cpm/hello
cargo run -q -p retro-cli -- run examples/cpm/hello --instructions 2000

# Build and run a CP/M Z80 example and a ZX Spectrum 48K example
cargo run -q -p retro-cli -- build examples/cpm/hello-z80
cargo run -q -p retro-cli -- run examples/cpm/hello-z80 --instructions 2000
cargo run -q -p retro-cli -- build examples/zx-spectrum/border
cargo run -q -p retro-cli -- run examples/zx-spectrum/border --frames 1 --frame-out /tmp/border.ppm

# Scripted headless debug session
cargo run -q -p retro-cli -- debug examples/chip8/graphics --script /tmp/debug.script
```

Debug script commands include `step [N]`, `step-cycles N`, `step-frames N`,
`break ADDR`, `run`, `run-cycles N`, `regs`, `mem ADDR LEN`,
`disasm ADDR COUNT`, `write-reg ID VALUE`, `write-mem ADDR HEX`,
`key K on|off`, `type TEXT`, `enter`, `snapshot FILE`, `restore FILE`,
`metrics`, `frame-hash` and `halt`.

`retro platform list` shows the registered platforms, machine configurations,
backends, architectures and toolchains. CHIP-8 supports instruction/cycle/frame
stepping, 64×32 Mono1 framebuffer updates, 16-key input and JSON snapshots.
Qwen8080 supports CP/M 2.2 on Intel 8080 and Z80 (using `i8080-asm` and
`z80-asm` respectively) plus ZX Spectrum 48K on Z80. CP/M supports
instruction/cycle stepping, 64K side-effect-free memory inspection/modification,
CPU registers, BDOS terminal input/output and disassembly; ZX Spectrum adds
instruction/cycle/frame stepping, a 352×288 Rgb8 framebuffer, keyboard input
and Z80 disassembly. CP/M snapshot/storage/framebuffer and Spectrum
snapshot/storage capabilities are honestly absent.

## Shared live sessions (local daemon)

Start the daemon; sessions live in the daemon process and survive frontend
restarts or exits:

```sh
cargo run -q -p retro-daemon -- --socket /tmp/openretroide.sock
# or use RETROIDE_SOCKET / XDG_RUNTIME_DIR fallback
```

The control channel is newline-delimited JSON carrying the same serializable
`SessionCommand`/`SessionResponse` contracts. Subscription connections stream
framed messages with the JSON metadata header followed by raw framebuffer
pixels, so framebuffer/audio-sized payloads never go through JSON arrays.

Ownership and administration stay separate:

- Creating a session returns a remote owner token and an admin token.
- Only the current owner can issue execution/mutation commands.
- Read-only observers attach without ownership.
- Dropping the owner client pauses by default; sessions created with
  `OwnerDisconnectPolicy::Continue` keep running.
- An admin can pause/reset/terminate or transfer/recover ownership even when
  the previous owner is gone. Transferred leases make the old owner stale.
- `DaemonClient`, `RemoteSession` and `DaemonSubscription` are reusable Rust
  client APIs.

## MCP server

```sh
cargo run -q -p retro-mcp
# attach to a running daemon:
RETROIDE_SOCKET=/tmp/openretroide.sock cargo run -q -p retro-mcp
# or: cargo run -q -p retro-mcp -- --socket /tmp/openretroide.sock
```

`retro-mcp` speaks MCP JSON-RPC over stdio and exposes tools such as
`platform.list`, `project.build`, `session.create`, `session.list`,
`session.attach`, `session.step`, `session.run`, `session.events`,
`debugger.registers`, `debugger.memory.read`, `debugger.memory.write`,
`debugger.disassemble`, `debugger.breakpoint.set`, `debugger.snapshot`,
`input.key` and `terminal.input`. In daemon mode, an MCP agent creates and
drives a session while a human can attach as an observer from OpenRetroIDE.

## Desktop app

```sh
cd apps/desktop/ui && npm install && npm run build
cd apps/desktop/src-tauri && cargo run
# attach the desktop host to a running daemon:
RETROIDE_SOCKET=/tmp/openretroide.sock cargo run
```

The host injects `retro-backends` for in-process sessions or uses
`DaemonClient` when `RETROIDE_SOCKET` is set. The React UI has a **Live
sessions** panel to list and attach to daemon sessions, and returns framebuffer
pixels as raw binary IPC (`tauri::ipc::Response`), not JSON pixel arrays. The
React UI uses generated TypeScript contracts from `retro-api`:

```sh
cargo run -q -p retro-tsgen
cargo run -q -p retro-tsgen -- --check
```

## Reproducible dependencies

Emulator repositories remain independent and are consumed through pinned Git
revisions in each adapter's `Cargo.toml`:

- OpenChip-8 `0e73b7adbfc63cf6f48a05fcc604bbaa06cfa905`
- Qwen8080 `f01c738cd5d22db7bea5556f4a54e6c36c8572f8`

For simultaneous local development against sibling checkouts, copy
`.cargo/config.toml.example` to `.cargo/config.toml` (gitignored). This keeps
the committed manifests reproducible while allowing local Cargo path overrides,
including the `i8080-*` crates and `z80-asm` from the Qwen8080 checkout.

## Verification

```sh
./verify.sh
```

Runs formatting, clippy with `-D warnings`, the full test suite, generated
TypeScript drift check, independent backend feature builds, the desktop UI
production build and the Tauri host check.

## Intentional current limits

The daemon currently targets local Unix sockets only; remote/network transport
and crash-safe stale-lease timeouts are future work. Audio, deterministic replay
and profiling are reserved capability kinds with no premature interfaces. Qwen8080 storage/disk
tools, additional Qwen8080 machine configurations and the QwenGB adapter are
future platform work; the adapter/registration boundaries are already in place.
