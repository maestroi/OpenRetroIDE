use retro_api::*;
use retro_backends::engine;
use retro_engine::{
    Engine, EventFilter, SessionAdmin, SessionError, SessionObserver, SessionOwner,
};
use retro_project::Project;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type CliResult<T> = Result<T, String>;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("retro: {e}");
            ExitCode::FAILURE
        }
    }
}

fn usage() {
    println!(
        "usage: retro <command> [options]\n\
         \n\
         commands:\n\
           platform list                         show registered platforms/backends/toolchains\n\
           build <project-dir>                   assemble/compile a project\n\
           run <project-dir> [--frames N] [--cycles N] [--instructions N]\n\
               [--frame-out FILE]                build and run headlessly\n\
           debug <project-dir> --script FILE     build and run a debugger script\n\
         \n\
         debug script commands:\n\
           step [N] | step-cycles N | step-frames N\n\
           break ADDR | run | run-cycles N\n\
           regs | mem ADDR LEN | disasm ADDR COUNT\n\
           write-reg ID VALUE | write-mem ADDR HEXBYTES\n\
           key K on|off | snapshot FILE | restore FILE\n\
           metrics | frame-hash | halt\n"
    );
}

fn run() -> CliResult<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return Err("missing command".into());
    }
    match args[0].as_str() {
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        "-V" | "--version" => {
            println!("retro {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "platform" => cmd_platform(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "run" => cmd_run(&args[1..]),
        "debug" => cmd_debug(&args[1..]),
        other => Err(format!("unknown command '{other}'")),
    }
}

fn cmd_platform(args: &[String]) -> CliResult<()> {
    if !args.is_empty() && args[0] != "list" {
        return Err("usage: retro platform list".into());
    }
    let engine = engine().map_err(|e| e.to_string())?;
    for platform in engine.platform_descriptors() {
        println!("platform {} ({})", platform.id, platform.name);
        for config in &platform.machine_configs {
            println!(
                "  machine {} -> architectures [{}], backends [{}], toolchains [{}]",
                config.id,
                config
                    .architectures
                    .iter()
                    .map(|a| a.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                config
                    .backends
                    .iter()
                    .map(|b| b.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                config
                    .toolchains
                    .iter()
                    .map(|t| t.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
    }
    for backend in engine.backend_descriptors() {
        println!(
            "backend {} {} ({})",
            backend.id, backend.name, backend.version
        );
    }
    for arch in engine.architecture_descriptors() {
        println!("architecture {} ({})", arch.id, arch.name);
    }
    for toolchain in engine.toolchain_descriptors() {
        println!(
            "toolchain {} {} ({})",
            toolchain.id, toolchain.name, toolchain.version
        );
    }
    engine.shutdown();
    Ok(())
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn parse_num(s: &str) -> CliResult<u64> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|_| format!("invalid number '{s}'"))
    } else {
        s.parse::<u64>()
            .map_err(|_| format!("invalid number '{s}'"))
    }
}

fn parse_hex_bytes(s: &str) -> CliResult<Vec<u8>> {
    let s = s.trim().trim_start_matches("0x");
    if !s.len().is_multiple_of(2) {
        return Err(format!("odd number of hex digits in '{s}'"));
    }
    let mut out = Vec::new();
    for chunk in s.as_bytes().chunks(2) {
        let text = std::str::from_utf8(chunk).map_err(|_| "invalid hex".to_string())?;
        out.push(u8::from_str_radix(text, 16).map_err(|_| format!("invalid hex byte '{text}'"))?);
    }
    Ok(out)
}

fn check_build(output: &BuildOutput, project: &Project) -> CliResult<()> {
    let mut had_error = false;
    for d in &output.diagnostics {
        let location = match &d.span {
            Some(span) => format!("{}:{}:{}", span.file, span.start_line, span.start_column),
            None => project.manifest().project.name.clone(),
        };
        let severity = match d.severity {
            DiagnosticSeverity::Error => {
                had_error = true;
                "error"
            }
            DiagnosticSeverity::Warning => "warning",
            DiagnosticSeverity::Info => "info",
        };
        eprintln!("{location}: {severity}: {}", d.message);
    }
    if had_error {
        return Err("build failed".into());
    }
    Ok(())
}

fn open_and_build(engine: &Engine, dir: &str) -> CliResult<(Project, BuildOutput)> {
    let project = engine.open_project(dir).map_err(|e| e.to_string())?;
    let output = engine
        .build_project(&project, &|| false)
        .map_err(|e| e.to_string())?;
    check_build(&output, &project)?;
    Ok((project, output))
}

fn program_hash(bytes: &[u8]) -> String {
    format!("{:016x}", fnv1a(bytes))
}

fn create_session_for_project(
    engine: &Engine,
    project: &Project,
    output: &BuildOutput,
) -> CliResult<(CreatedSessionTypes, SessionOwner)> {
    let p = &project.manifest().project;
    let artifact = &output.artifact;
    let request = CreateSessionRequest {
        platform: PlatformId::new(p.platform.clone()),
        machine_config: MachineConfigId::new(p.machine.clone()),
        architecture: ArchitectureId::new(p.architecture.clone()),
        backend: BackendId::new(p.backend.clone()),
        program: ProgramImage {
            name: artifact.name.clone(),
            bytes: artifact.bytes.clone(),
            entry: artifact.origin,
            sha256: Some(program_hash(&artifact.bytes)),
        },
        settings: SessionSettings::default(),
        debug_symbols: artifact.debug_symbols.clone(),
    };
    let created = engine.create_session(request).map_err(|e| e.to_string())?;
    Ok((
        CreatedSessionTypes {
            _info: created.info,
            _admin: created.admin,
            _observer: created.observer,
        },
        created.owner,
    ))
}

struct CreatedSessionTypes {
    _info: SessionInfo,
    _admin: SessionAdmin,
    _observer: SessionObserver,
}

fn cmd_build(args: &[String]) -> CliResult<()> {
    let Some(dir) = args.first() else {
        return Err("usage: retro build <project-dir>".into());
    };
    let engine = engine().map_err(|e| e.to_string())?;
    let (project, output) = open_and_build(&engine, dir)?;
    println!(
        "built {} ({} bytes, origin {:#x})",
        output.artifact.name,
        output.artifact.bytes.len(),
        output.artifact.origin.unwrap_or(0)
    );
    if let Some(symbols) = &output.artifact.debug_symbols {
        println!(
            "symbols={} source_map={}",
            symbols.symbols.len(),
            symbols.source_map.len()
        );
    }
    let _ = project;
    engine.shutdown();
    Ok(())
}

fn write_ppm(path: &Path, frame: &FrameBuffer) -> CliResult<()> {
    let width = frame.metadata.width as usize;
    let height = frame.metadata.height as usize;
    let mut data = Vec::with_capacity(width * height * 3);
    match frame.metadata.format {
        PixelFormat::Mono1 => {
            for idx in 0..width * height {
                let byte = frame.pixels.get(idx / 8).copied().unwrap_or(0);
                let lit = byte & (0x80 >> (idx % 8)) != 0;
                let v = if lit { 255 } else { 0 };
                data.extend_from_slice(&[v, v, v]);
            }
        }
        PixelFormat::Gray8 => {
            for &p in frame.pixels.iter().take(width * height) {
                data.extend_from_slice(&[p, p, p]);
            }
        }
        PixelFormat::Rgb8 => {
            data.extend_from_slice(&frame.pixels[..(width * height * 3).min(frame.pixels.len())]);
        }
        PixelFormat::Rgba8 => {
            for px in frame.pixels.as_chunks::<4>().0.iter().take(width * height) {
                data.extend_from_slice(&px[..3]);
            }
        }
    }
    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
    ppm.extend_from_slice(&data);
    std::fs::write(path, ppm).map_err(|e| format!("{}: {e}", path.display()))
}

fn cmd_run(args: &[String]) -> CliResult<()> {
    if args.is_empty() {
        return Err(
            "usage: retro run <project-dir> [--frames N] [--cycles N] [--instructions N]".into(),
        );
    }
    let dir = &args[0];
    let mut frames: Option<u64> = None;
    let mut cycles: Option<u64> = None;
    let mut instructions: Option<u64> = None;
    let mut frame_out: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--frames" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--frames requires a number".into());
                };
                frames = Some(parse_num(v)?);
            }
            "--cycles" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--cycles requires a number".into());
                };
                cycles = Some(parse_num(v)?);
            }
            "--instructions" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--instructions requires a number".into());
                };
                instructions = Some(parse_num(v)?);
            }
            "--frame-out" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--frame-out requires a path".into());
                };
                frame_out = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }
    let engine = engine().map_err(|e| e.to_string())?;
    let (project, output) = open_and_build(&engine, dir)?;
    let (created, owner) = create_session_for_project(&engine, &project, &output)?;
    let sub = created
        ._observer
        .subscribe(EventFilter::default(), 4096)
        .map_err(|e| e.to_string())?;
    let metrics = if let Some(n) = instructions {
        owner.step_instruction(n).map_err(|e| e.to_string())?;
        owner.metrics().map_err(|e| e.to_string())?
    } else if let Some(c) = cycles {
        owner.step_cycles(c).map_err(|e| e.to_string())?;
        owner.metrics().map_err(|e| e.to_string())?
    } else {
        let n = frames.unwrap_or(1);
        owner.step_frames(n).map_err(|e| e.to_string())?;
        owner.metrics().map_err(|e| e.to_string())?
    };
    let cpu = owner.read_cpu().map_err(|e| e.to_string())?;
    drain_terminal(&sub);
    if let Some(path) = frame_out {
        let frame = get_frame(&created._observer)?;
        write_ppm(&path, &frame)?;
    }
    println!(
        "instructions={} cycles={} frames={} halted={} pc={:#x}",
        metrics.instructions, metrics.virtual_cycles, metrics.frames, metrics.halted, cpu.pc
    );
    drop(owner);
    drop(created);
    engine.shutdown();
    Ok(())
}

fn drain_terminal(sub: &retro_engine::Subscription) {
    while let Some(msg) = sub.try_recv() {
        if let SubscriptionMessage::Event(ev) = msg {
            if let SessionEventPayload::TerminalOutput { bytes } = ev.payload {
                let _ = std::io::stdout().write_all(&bytes);
                let _ = std::io::stdout().flush();
            }
        }
    }
}

fn get_frame(observer: &SessionObserver) -> CliResult<FrameBuffer> {
    let subscription = observer
        .subscribe(
            EventFilter {
                include_cpu: false,
                include_memory: false,
                include_framebuffer: true,
                include_terminal: false,
                include_debugger: false,
                include_metrics: false,
                include_lifecycle: false,
            },
            4,
        )
        .map_err(|e| e.to_string())?;
    let msg = subscription
        .recv_timeout(std::time::Duration::from_millis(200))
        .map_err(|_| "no frame received".to_string())?;
    match msg {
        SubscriptionMessage::Resync { frame, .. } => {
            frame.ok_or_else(|| "no framebuffer".to_string())
        }
        _ => Err("no framebuffer available".into()),
    }
}

fn cmd_debug(args: &[String]) -> CliResult<()> {
    if args.is_empty() {
        return Err("usage: retro debug <project-dir> --script FILE".into());
    }
    let dir = &args[0];
    let mut script_path: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--script" => {
                i += 1;
                let Some(v) = args.get(i) else {
                    return Err("--script requires a path".into());
                };
                script_path = Some(PathBuf::from(v));
            }
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }
    let Some(script_path) = script_path else {
        return Err("debug requires --script FILE".into());
    };
    let script = std::fs::read_to_string(&script_path)
        .map_err(|e| format!("{}: {e}", script_path.display()))?;
    let engine = engine().map_err(|e| e.to_string())?;
    let (project, output) = open_and_build(&engine, dir)?;
    let (created, owner) = create_session_for_project(&engine, &project, &output)?;
    let sub = created
        ._observer
        .subscribe(EventFilter::default(), 4096)
        .map_err(|e| e.to_string())?;
    let result = run_debug_script(&engine, &created, &owner, &script, &sub);
    drop(owner);
    drop(created);
    engine.shutdown();
    result
}

fn run_debug_script(
    engine: &Engine,
    created: &CreatedSessionTypes,
    owner: &SessionOwner,
    script: &str,
    sub: &retro_engine::Subscription,
) -> CliResult<()> {
    let _ = engine;
    for (line_no, raw) in script.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        let ctx = || format!("script line {}", line_no + 1);
        match parts[0] {
            "step" => {
                let n = if let Some(v) = parts.get(1) {
                    parse_num(v)?
                } else {
                    1
                };
                owner
                    .step_instruction(n)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "step-cycles" => {
                let n = parse_parts(&parts, 2, ctx)?[0];
                let n = parse_num(n)?;
                owner
                    .step_cycles(n)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "step-frames" => {
                let n = parse_parts(&parts, 2, ctx)?[0];
                let n = parse_num(n)?;
                owner
                    .step_frames(n)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "break" => {
                let addr = parse_num(parse_parts(&parts, 2, ctx)?[0])?;
                let id = owner
                    .set_breakpoint(BreakpointSpec {
                        space: "ram".into(),
                        address: addr,
                        source: None,
                        enabled: true,
                    })
                    .map_err(|e| format!("{}: {e}", ctx()))?;
                println!("breakpoint {id} at {addr:#x}");
            }
            "run" => {
                let result = owner
                    .run_until_breakpoint(ExecutionBudget::default())
                    .map_err(|e| format!("{}: {e}", ctx()))?;
                println!(
                    "stop reason={:?} pc={:#x} instructions={} cycles={} frames={}",
                    result.reason,
                    result.pc,
                    result.delta.position.instructions,
                    result.delta.position.virtual_cycles,
                    result.delta.position.frames
                );
            }
            "run-cycles" => {
                let n = parse_num(parse_parts(&parts, 2, ctx)?[0])?;
                let result = owner
                    .run_for_cycles(n, ExecutionBudget::default())
                    .map_err(|e| format!("{}: {e}", ctx()))?;
                println!(
                    "stop reason={:?} pc={:#x} instructions={} cycles={} frames={}",
                    result.reason,
                    result.pc,
                    result.delta.position.instructions,
                    result.delta.position.virtual_cycles,
                    result.delta.position.frames
                );
            }
            "regs" => {
                let cpu = owner.read_cpu().map_err(|e| format!("{}: {e}", ctx()))?;
                let regs: Vec<String> = cpu
                    .registers
                    .iter()
                    .map(|r| format!("{}={:#x}", r.name, r.value))
                    .collect();
                println!("{} halted={} pc={:#x}", regs.join(" "), cpu.halted, cpu.pc);
            }
            "mem" => {
                let p = parse_parts(&parts, 3, ctx)?;
                let addr = parse_num(p[0])?;
                let len = parse_num(p[1])? as usize;
                let view = owner
                    .read_memory("ram", addr, len)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
                let bytes: Vec<String> = view.bytes.iter().map(|b| format!("{b:02x}")).collect();
                println!("{}", bytes.join(" "));
            }
            "disasm" => {
                let p = parse_parts(&parts, 3, ctx)?;
                let addr = parse_num(p[0])?;
                let count = parse_num(p[1])? as usize;
                let view = owner
                    .disassemble("ram", addr, count)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
                for ins in view.instructions {
                    let source = ins
                        .source
                        .map(|s| format!(" ; {}:{}:{}", s.file, s.start_line, s.start_column))
                        .unwrap_or_default();
                    println!("{:#05x}: {}{}", ins.address, ins.text, source);
                }
            }
            "write-reg" => {
                let p = parse_parts(&parts, 3, ctx)?;
                let value = parse_num(p[1])?;
                owner
                    .write_register(p[0], value)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "write-mem" => {
                let p = parse_parts(&parts, 3, ctx)?;
                let addr = parse_num(p[0])?;
                let bytes = parse_hex_bytes(p[1])?;
                owner
                    .write_memory("ram", addr, bytes)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "key" => {
                let p = parse_parts(&parts, 3, ctx)?;
                let value = match p[1] {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    other => return Err(format!("{}: invalid key state '{other}'", ctx())),
                };
                owner
                    .input(InputEvent {
                        device_id: "keypad".into(),
                        control_id: format!("key-{}", p[0]),
                        value,
                    })
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "snapshot" => {
                let path = parse_parts(&parts, 2, ctx)?[0];
                let payload = owner.snapshot().map_err(|e| format!("{}: {e}", ctx()))?;
                let json = serde_json::to_vec_pretty(&payload).map_err(|e| e.to_string())?;
                std::fs::write(path, json).map_err(|e| format!("{}: {e}", path))?;
                println!("snapshot saved to {path}");
            }
            "restore" => {
                let path = parse_parts(&parts, 2, ctx)?[0];
                let json = std::fs::read(path).map_err(|e| format!("{}: {e}", path))?;
                let payload: SnapshotPayload =
                    serde_json::from_slice(&json).map_err(|e| format!("{}: {e}", ctx()))?;
                owner
                    .restore_snapshot(payload)
                    .map_err(|e| format!("{}: {e}", ctx()))?;
                println!("snapshot restored from {path}");
            }
            "metrics" => {
                let m = owner.metrics().map_err(|e| format!("{}: {e}", ctx()))?;
                println!(
                    "instructions={} cycles={} frames={} halted={}",
                    m.instructions, m.virtual_cycles, m.frames, m.halted
                );
            }
            "frame-hash" => {
                let frame = get_frame(&created._observer)?;
                println!(
                    "frame={}x{} hash=0x{:016x} rev={}",
                    frame.metadata.width,
                    frame.metadata.height,
                    fnv1a(&frame.pixels),
                    frame.metadata.revision
                );
            }
            "type" => {
                let text = line["type".len()..].trim_start().replace("\\n", "\n");
                owner
                    .terminal_input(text.into_bytes())
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "enter" => {
                owner
                    .terminal_input(vec![b'\r'])
                    .map_err(|e| format!("{}: {e}", ctx()))?;
            }
            "halt" => break,
            other => return Err(format!("{}: unknown debugger command '{other}'", ctx())),
        }
        drain_terminal(sub);
    }
    drain_terminal(sub);
    Ok(())
}

fn parse_parts<'a>(
    parts: &'a [&'a str],
    needed: usize,
    ctx: impl Fn() -> String,
) -> CliResult<&'a [&'a str]> {
    if parts.len() < needed {
        return Err(format!(
            "{}: expected at least {} arguments",
            ctx(),
            needed - 1
        ));
    }
    Ok(&parts[1..])
}

#[allow(dead_code)]
fn _error_type_hint(_: SessionError) {}
