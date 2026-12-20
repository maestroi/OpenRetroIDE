# OpenRetroIDE Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Deliver an in-process, headless-first retro development engine with
CHIP-8 and Qwen8080 vertical slices, explicit session/debugger semantics, and
thin CLI, MCP and Tauri frontends.

**Architecture:** Standalone Rust crates separate serializable contracts
(`retro-api`), capability SPI (`retro-platform`), session runtime
(`retro-session`), project/build services and a thin `retro-engine` facade.
Adapters wrap pinned downstream emulator repositories. Frontends use only the
engine API.

**Tech Stack:** Rust 1.100, serde, TOML, pinned Git dependencies with local path
patches, Tauri 2, React + TypeScript, Monaco Editor, xterm.js, MCP stdio,
`ts-rs` behind an optional feature for generated TypeScript contracts.

---

## M0 — Contracts and conformance foundation

### Task 0.1: Create workspace and core contract crate

**Files:**
- Create: `Cargo.toml`
- Create: `crates/retro-api/Cargo.toml`
- Create: `crates/retro-api/src/lib.rs`
- Test: inline unit tests in `retro-api`

- [ ] Add serializable IDs (`PlatformId`, `ArchitectureId`, `BackendId`,
  `MachineConfigId`, `ToolchainId`, `SessionId`), diagnostics/source spans,
  capability descriptors, execution types, session command/response/event
  types, snapshot metadata, artifacts, metrics and structured errors.
- [ ] Add an API/protocol version constant and round-trip serde tests.
- [ ] Keep default dependencies to serde/TOML/UUID; gate `ts-rs` behind an
  optional `ts` feature.
- [ ] Run `cargo test -p retro-api`; expect all tests pass.

### Task 0.2: Add SPI, conformance harness and fake backend

**Files:**
- Create: `crates/retro-platform/Cargo.toml`, `src/lib.rs`
- Create: `crates/retro-conformance/Cargo.toml`, `src/lib.rs`
- Test: conformance tests with an in-memory fake backend

- [ ] Define object-safe SPI traits for architecture, execution, CPU/memory
  inspection, display, terminal, input, snapshot, metrics, toolchain and
  platform adapters.
- [ ] Define structured capability catalogs and unsupported/unavailable errors.
- [ ] Add a reusable conformance suite testing descriptor consistency,
  side-effect-free memory reads, unsupported errors, register/memory contracts,
  deterministic toolchain output and source maps.
- [ ] Test duplicate backend registration rejection.
- [ ] Run `cargo test -p retro-conformance`; expect pass.

### Task 0.3: Project manifest and settings separation

**Files:**
- Create: `crates/retro-project/Cargo.toml`, `src/lib.rs`
- Test: manifest/settings isolation tests

- [ ] Implement versioned `retroide.toml` (manifest version 1), project
  loading/validation, path containment and file read/write helpers.
- [ ] Keep user settings outside projects; verify build/load never reads them.
- [ ] Test invalid versions, missing fields, path traversal rejection and
  round-trip serialization.
- [ ] Run `cargo test -p retro-project`.

### Task 0.4: TypeScript contract generation check

**Files:**
- Create: `crates/retro-tsgen/Cargo.toml`, `src/main.rs`
- Create: generated `apps/desktop/ui/src/generated/retro-api.ts`

- [ ] Generate TypeScript definitions from `retro-api` types using optional
  `ts` feature.
- [ ] Add a `--check` mode comparing in-memory output with committed file.
- [ ] Run `cargo run -p retro-tsgen -- --check`; expect success.

---

## M1 — CHIP-8 vertical slice through headless CLI

### Task 1.1: Upstream `chip8-asm` crate and CLI in CaveChip-8

**Files (CaveChip-8 repository):**
- Create: `chip8-asm/Cargo.toml`, `chip8-asm/src/lib.rs`
- Create: `chip8-asm/src/cli.rs`, `chip8-asm/src/bin/chip8-asm.rs`
- Modify: `Cargo.toml` workspace members
- Test: unit and integration tests in `chip8-asm`

- [ ] Write failing tests for every standard instruction encoding, labels,
  constants/literals, `.db`/`.dw`/`.ds`, comments, diagnostics with line/column,
  deterministic output and source maps.
- [ ] Implement two-pass assembler with clear diagnostics and optional JSON map.
- [ ] Implement standalone CLI; preserve existing CaveChip-8 CLI/verify.
- [ ] Run `cargo test -p chip8-asm` and CaveChip-8 `./verify.sh`.

### Task 1.2: CHIP-8 platform/toolchain adapters and session runtime

**Files:**
- Create: `crates/retro-session/...`
- Create: `crates/retro-platform-chip8/...`
- Create: `crates/retro-toolchain-chip8/...`
- Create: `crates/retro-build/...`
- Create: `crates/retro-engine/...`
- Create: `crates/retro-cli/...`
- Test: adapter conformance, session and CLI integration tests

- [ ] Implement minimal engine/session runtime with create/start/pause/reset/
  terminate, one owner + admin lease, bounded queues, breakpoints, snapshots,
  metrics, framebuffer/register/memory inspection and source-aware disassembly.
- [ ] Wrap CaveChip-8 core and upstream `chip8-asm`; fix upstream core bugs
  exposed by test ROMs/examples.
- [ ] Implement headless CLI commands `platform list`, `build`, `run` and
  `debug` script mode.
- [ ] Write original CHIP-8 example projects (graphics, keyboard, timers, playable
  game) and tests.
- [ ] Run CLI end-to-end: build source, run headlessly, hit breakpoint, step,
  inspect/modify state, restore snapshot and compare deterministic outputs.

---

## M2 — Qwen8080 vertical slice

### Task 2.1: Upstream Qwen8080 introspection and assembler metadata

**Files (Qwen8080 repository):**
- Modify: `i8080-core/src/lib.rs`
- Modify: `i8080-asm/src/lib.rs`
- Modify: `i8080-cli/src/boot.rs`
- Test: upstream tests/conformance

- [ ] Add side-effect-free memory peek/poke and console/disk accessor APIs to
  Qwen8080 machines without changing existing CLI behavior.
- [ ] Add line/column diagnostics, symbols and address/source maps to `i8080-asm`
  while preserving existing `assemble` output/API.
- [ ] Run Qwen8080 `./verify.sh`.

### Task 2.2: Qwen8080 adapters and CLI slice

**Files:**
- Create: `crates/retro-platform-qwen8080/...`
- Create: `crates/retro-toolchain-qwen8080/...`
- Create: `crates/retro-backends/...`
- Test: Qwen8080 adapter conformance and CLI end-to-end tests

- [ ] Add feature-gated backend registration and local Cargo path overrides.
- [ ] Wrap CP/M machine, 8080 assembler, terminal I/O, registers, safe memory,
  disassembly, breakpoints and metrics; advertise unsupported capabilities
  honestly.
- [ ] Add original 8080 CP/M example project.
- [ ] Verify headless build/run/debug: terminal output/input, breakpoint/step,
  register/memory inspect/modify and CPU test program verdict.

---

## M3 — Session semantics and conformance hardening

- [ ] Automate tests for ownership transfer, stale leases, abandoned-owner
  pause/continue policies, admin recovery/termination, event ordering, slow
  observers, bounded retention/resync, gap-free attach, snapshot compatibility
  and invalidation, shutdown worker joining and bounded headless runs.
- [ ] Verify pause/cancel/terminate during continuous execution is observed
  within one configured batch and stops further instructions.
- [ ] Verify deterministic traces match across pacing/observation settings.
- [ ] Characterization tests pin actual upstream halt/timer/step/breakpoint
  behavior; run reusable conformance suite on both adapters.
- [ ] Verify independently feature-gated backend builds and pinned dependency
  contract tests fail on incompatible updates.

---

## M4 — Desktop vertical slice

- [ ] Create Tauri 2 host with injected `retro-backends`; every command calls
  `retro-engine`; app exit calls `Engine::shutdown()`.
- [ ] Create React/TypeScript UI with Monaco, xterm.js, project explorer,
  diagnostics, build/run, CHIP-8 canvas, register/memory/disassembly/breakpoint
  panels.
- [ ] Transfer framebuffer/terminal data via raw binary IPC channels with
  serialized metadata; generate TS contracts from Rust.
- [ ] Acceptance: create/edit/build/run/debug both CHIP-8 and Qwen8080 projects
  from the app; results match CLI; personal settings never alter project files.

---

## M5 — MCP automation and headless tests

- [ ] Create `retro-mcp` stdio server over the same engine API with dynamic
  capability tool listing, cursor-based event polling/resync and cancellation.
- [ ] Add scripted headless test runner.
- [ ] Acceptance: MCP integration test without desktop creates both project
  types, writes source, builds, debugs, snapshots/restores, terminates and
  reports structured errors.

---

## M6 — Reproducibility and upgrade safety

- [ ] Pin upstream revisions/tags; document local path overrides.
- [ ] CI matrix builds/tests each backend independently and together.
- [ ] Build every example twice and require byte-identical output.
- [ ] Keep daemon/audio/replay/profiling as reserved future capabilities.
