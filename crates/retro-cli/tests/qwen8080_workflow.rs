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
    let dir = std::env::temp_dir().join(format!("retro-qwen-{label}-{}-{id}", std::process::id()));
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

fn copy_example() -> PathBuf {
    copy_named_example("cpm", "hello")
}

fn copy_named_example(platform: &str, name: &str) -> PathBuf {
    let src = repo_root().join("examples").join(platform).join(name);
    let dst = temp_dir(name).join(name);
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
fn platform_list_shows_cpm_qwen8080_composition() {
    let out = retro(&["platform", "list"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("platform cpm"));
    assert!(text.contains("machine cpm-2.2"));
    assert!(text.contains("backend qwen8080"));
    assert!(text.contains("toolchain i8080-asm"));
    assert!(text.contains("architecture i8080"));
}

#[test]
fn cpm_example_builds_deterministically_and_runs_headlessly() {
    let dir = copy_example();
    let dir_s = dir.to_str().unwrap();
    let build = retro(&["build", dir_s]);
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let artifact = dir.join("build/hello.com");
    let first = std::fs::read(&artifact).unwrap();
    assert_eq!(first.len(), 31);
    std::fs::remove_file(&artifact).unwrap();
    let build2 = retro(&["build", dir_s]);
    assert!(build2.status.success());
    assert_eq!(std::fs::read(&artifact).unwrap(), first);

    let run = retro(&["run", dir_s, "--instructions", "2000"]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("HELLO FROM RETROIDE"), "{stdout}");
    assert!(stdout.contains("halted=true"), "{stdout}");
    assert!(stdout.contains("pc=0x109"), "{stdout}");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[test]
fn debug_script_breaks_steps_inspects_and_modifies_memory() {
    let dir = copy_example();
    let tmp = temp_dir("debug-out");
    let script = tmp.join("debug.script");
    std::fs::write(
        &script,
        "break 0x105\n\
         run\n\
         regs\n\
         disasm 0x100 4\n\
         step 1\n\
         run\n\
         write-mem 0x200 DEADBEEF\n\
         mem 0x200 4\n\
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
    assert!(
        stdout.contains("stop reason=Breakpoint pc=0x105"),
        "{stdout}"
    );
    assert!(stdout.contains("C=0x9"), "{stdout}");
    assert!(stdout.contains("D=0x1"), "{stdout}");
    assert!(
        stdout.contains("MVI C, 0x09 ; src/main.asm:4:9"),
        "{stdout}"
    );
    assert!(
        stdout.contains("LXI D, 0x0109 ; src/main.asm:5:9"),
        "{stdout}"
    );
    assert!(
        stdout.contains("CALL 0x0005 ; src/main.asm:6:9"),
        "{stdout}"
    );
    assert!(stdout.contains("HELLO FROM RETROIDE"), "{stdout}");
    assert!(stdout.contains("stop reason=Halted pc=0x109"), "{stdout}");
    assert!(stdout.contains("de ad be ef"), "{stdout}");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn cpm_build_errors_report_source_line_and_column() {
    let tmp = temp_dir("bad-cpm");
    std::fs::write(
        tmp.join("retroide.toml"),
        "manifest_version = 1\n\
         [project]\n\
         name = \"bad\"\n\
         platform = \"cpm\"\n\
         machine = \"cpm-2.2\"\n\
         architecture = \"i8080\"\n\
         backend = \"qwen8080\"\n\
         toolchain = \"i8080-asm\"\n\
         [build]\n\
         sources = [\"src/main.asm\"]\n\
         output = \"build/bad.com\"\n\
         origin = 256\n",
    )
    .unwrap();
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(tmp.join("src/main.asm"), "ORG 0100H\n\tMVI B, 12G\n").unwrap();
    let out = retro(&["build", tmp.to_str().unwrap()]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("src/main.asm:2:"), "{stderr}");
    assert!(stderr.contains("error:"), "{stderr}");
    assert!(!tmp.join("build/bad.com").exists());
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn platform_list_shows_z80_and_spectrum_composition() {
    let out = retro(&["platform", "list"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("platform zx-spectrum"));
    assert!(text.contains("machine zx-spectrum-48k"));
    assert!(text.contains("architecture z80"));
    assert!(text.contains("toolchain z80-asm"));
    assert!(text.contains("machine cpm-2.2 -> architectures [i8080, z80]"));
}

#[test]
fn cpm_z80_example_builds_runs_and_debugs() {
    let dir = copy_named_example("cpm", "hello-z80");
    let dir_s = dir.to_str().unwrap();
    let build = retro(&["build", dir_s]);
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let artifact = dir.join("build/hello.com");
    let first = std::fs::read(&artifact).unwrap();
    assert_eq!(first.len(), 33);
    std::fs::remove_file(&artifact).unwrap();
    let build2 = retro(&["build", dir_s]);
    assert!(
        build2.status.success(),
        "{}",
        String::from_utf8_lossy(&build2.stderr)
    );
    assert_eq!(std::fs::read(&artifact).unwrap(), first);

    let run = retro(&["run", dir_s, "--instructions", "2000"]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("Z80 FROM RETROIDE"), "{stdout}");
    assert!(stdout.contains("halted=true"), "{stdout}");

    let tmp = temp_dir("z80-debug");
    let script = tmp.join("debug.script");
    std::fs::write(&script, "break 0x109\nrun\ndisasm 0x100 4\nregs\nrun\n").unwrap();
    let out = retro(&["debug", dir_s, "--script", script.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("LD IX, 0x010d"), "{stdout}");
    assert!(stdout.contains("IX=0x10d"), "{stdout}");
    assert!(stdout.contains("LD DE, 0x010d"), "{stdout}");
    assert!(stdout.contains("CALL 0x0005"), "{stdout}");
    assert!(stdout.contains("Z80 FROM RETROIDE"), "{stdout}");
    assert!(stdout.contains("stop reason=Halted"), "{stdout}");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    let _ = std::fs::remove_dir_all(tmp);
}

#[test]
fn zx_spectrum_border_example_builds_runs_and_emits_ppm() {
    let dir = copy_named_example("zx-spectrum", "border");
    let out = retro(&["build", dir.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let artifact = dir.join("build/border.bin");
    assert_eq!(std::fs::read(&artifact).unwrap().len(), 17);

    let tmp = temp_dir("spectrum-frame");
    let ppm = tmp.join("border.ppm");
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
    let header = b"P6\n352 288\n255\n";
    assert!(
        data.starts_with(header),
        "{}",
        String::from_utf8_lossy(&data[..header.len().min(data.len())])
    );
    let body = &data[header.len()..];
    assert_eq!(body.len(), 352 * 288 * 3);
    let px = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 352 + x) * 3;
        [body[i], body[i + 1], body[i + 2]]
    };
    assert_eq!(px(0, 0), [215, 215, 215]);
    assert_eq!(px(48, 48), [255, 255, 255]);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    let _ = std::fs::remove_dir_all(tmp);
}
