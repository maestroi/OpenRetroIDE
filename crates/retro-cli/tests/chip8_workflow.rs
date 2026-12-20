use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("retro-cli-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn copy_dir_all(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "build" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(name);
        if from.is_dir() {
            copy_dir_all(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

fn copy_example(name: &str, label: &str) -> PathBuf {
    let src = repo_root().join("examples/chip8").join(name);
    let dst = temp_dir(label).join(name);
    copy_dir_all(&src, &dst);
    dst
}

fn retro(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_retro"))
        .args(args)
        .output()
        .expect("run retro binary")
}

#[test]
fn platform_list_shows_chip8_composition() {
    let out = retro(&["platform", "list"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("platform chip8"));
    assert!(text.contains("machine chip8-standard"));
    assert!(text.contains("backend openchip8"));
    assert!(text.contains("toolchain chip8-asm"));
}

#[test]
fn all_original_chip8_examples_build_deterministically_and_run() {
    for example in ["graphics", "keyboard", "timers", "game"] {
        let dir = copy_example(example, "examples");
        let dir_s = dir.to_str().unwrap();
        let build = retro(&["build", dir_s]);
        assert!(
            build.status.success(),
            "{example} build failed: {}",
            String::from_utf8_lossy(&build.stderr)
        );
        let artifact = dir.join("build").join(format!("{example}.ch8"));
        let first = std::fs::read(&artifact).unwrap();
        assert!(!first.is_empty(), "{example} produced empty artifact");
        std::fs::remove_file(&artifact).unwrap();
        let build2 = retro(&["build", dir_s]);
        assert!(build2.status.success());
        let second = std::fs::read(&artifact).unwrap();
        assert_eq!(first, second, "{example} output is not deterministic");
        let run = retro(&["run", dir_s, "--frames", "1"]);
        assert!(
            run.status.success(),
            "{example} run failed: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(stdout.contains("instructions=500"), "{stdout}");
        assert!(stdout.contains("frames=1"), "{stdout}");
    }
}

#[test]
fn debug_script_breaks_steps_inspects_snapshots_restores_and_reads_frame() {
    let dir = copy_example("graphics", "debug");
    let tmp = temp_dir("debug-out");
    let script = tmp.join("debug.script");
    let snap = tmp.join("state.json");
    std::fs::write(
        &script,
        format!(
            "break 0x20a\n\
             run\n\
             regs\n\
             mem 0x200 4\n\
             disasm 0x200 6\n\
             step 1\n\
             snapshot {}\n\
             step 2\n\
             restore {}\n\
             regs\n\
             frame-hash\n\
             halt\n",
            snap.display(),
            snap.display()
        ),
    )
    .unwrap();
    let out = retro(&[
        "debug",
        dir.to_str().unwrap(),
        "--script",
        script.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("stop reason=Breakpoint pc=0x20a"),
        "{stdout}"
    );
    assert!(stdout.contains("V0=0x10"), "{stdout}");
    assert!(stdout.contains("00 e0 60 10"), "{stdout}");
    assert!(
        stdout.contains("DRW V0, V1, 4 ; src/main.asm:9:5"),
        "{stdout}"
    );
    assert!(stdout.contains("snapshot saved"), "{stdout}");
    assert!(stdout.contains("snapshot restored"), "{stdout}");
    assert!(stdout.contains("frame=64x32 hash=0x"), "{stdout}");
    assert!(snap.exists());
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn keyboard_example_reacts_to_input_through_the_debug_interface() {
    let dir = copy_example("keyboard", "keyboard");
    let tmp = temp_dir("keyboard-out");
    let script = tmp.join("debug.script");
    std::fs::write(
        &script,
        "step 5\n\
         key 4 on\n\
         step 3\n\
         regs\n\
         key 4 off\n\
         key 6 on\n\
         step 6\n\
         regs\n\
         halt\n",
    )
    .unwrap();
    let out = retro(&[
        "debug",
        dir.to_str().unwrap(),
        "--script",
        script.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    let regs: Vec<&&str> = lines.iter().filter(|l| l.starts_with("V0=")).collect();
    assert!(regs.len() >= 2, "{stdout}");
    assert!(regs[0].contains("V0=0xf"), "{stdout}");
    assert!(regs[1].contains("V0=0x10"), "{stdout}");
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn build_error_reports_source_line_and_column_and_writes_no_artifact() {
    let tmp = temp_dir("bad-build");
    std::fs::write(
        tmp.join("retroide.toml"),
        "manifest_version = 1\n\
         [project]\n\
         name = \"bad\"\n\
         platform = \"chip8\"\n\
         machine = \"chip8-standard\"\n\
         architecture = \"chip8\"\n\
         backend = \"openchip8\"\n\
         toolchain = \"chip8-asm\"\n\
         [build]\n\
         sources = [\"src/main.asm\"]\n\
         output = \"build/bad.ch8\"\n\
         origin = 512\n",
    )
    .unwrap();
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(tmp.join("src/main.asm"), ".org 0x200\nLD V0, 999\n").unwrap();
    let out = retro(&["build", tmp.to_str().unwrap()]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("src/main.asm:2:8: error:"), "{stderr}");
    assert!(!tmp.join("build/bad.ch8").exists());
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn run_can_write_a_framebuffer_ppm() {
    let dir = copy_example("graphics", "ppm");
    let tmp = temp_dir("ppm-out");
    let ppm = tmp.join("frame.ppm");
    let out = retro(&[
        "run",
        dir.to_str().unwrap(),
        "--frames",
        "1",
        "--frame-out",
        ppm.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let data = std::fs::read(&ppm).unwrap();
    let header = b"P6\n64 32\n255\n";
    assert!(data.starts_with(header));
    assert_eq!(data.len(), header.len() + 64 * 32 * 3);
    assert!(data[header.len()..]
        .as_chunks::<3>()
        .0
        .contains(&[255, 255, 255]));
    let _ = std::fs::remove_dir_all(tmp);
}
