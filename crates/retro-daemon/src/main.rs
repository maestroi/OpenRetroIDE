use retro_daemon::DaemonServer;
use std::path::PathBuf;

fn default_socket_path() -> PathBuf {
    if let Ok(path) = std::env::var("RETROIDE_SOCKET") {
        return PathBuf::from(path);
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(dir).join("openretroide.sock");
    }
    std::env::temp_dir().join(format!("openretroide-{}.sock", std::process::id()))
}

fn main() {
    let mut socket = default_socket_path();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--socket" => {
                i += 1;
                let Some(path) = args.get(i) else {
                    eprintln!("retro-daemon: --socket requires a path");
                    std::process::exit(2);
                };
                socket = PathBuf::from(path);
            }
            "--help" | "-h" => {
                println!("usage: retro-daemon [--socket PATH]");
                return;
            }
            other => {
                eprintln!("retro-daemon: unknown option '{other}'");
                std::process::exit(2);
            }
        }
        i += 1;
    }
    let server = match DaemonServer::bind(&socket) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("retro-daemon: {e}");
            std::process::exit(1);
        }
    };
    eprintln!("retro-daemon: listening on {}", socket.display());
    if let Err(e) = server.serve() {
        eprintln!("retro-daemon: {e}");
        std::process::exit(1);
    }
}
