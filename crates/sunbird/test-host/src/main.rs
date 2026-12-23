// ChatExporter for Sunbird, test host. Copyright (c) 2026 Adamko-10. SPDX-License-Identifier: GPL-3.0-or-later

//! test-host pack <module.wasm> <chat-exporter.wasm>   makes the file a user installs
//! test-host run <chat-exporter.wasm> <stand_in.dll> [scenario...]   runs it in Sunbird's runtime
//!
//! Each scenario gets a process of its own, as the runtime starts only once per process.

mod host;
mod scenarios;
#[path = "../../tests/world/mod.rs"]
mod world;

use scenarios::When;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

fn pack(module: &Path, out: &Path) {
    let module = std::fs::read(module).expect("the built module");
    let mut encoder = wit_component::ComponentEncoder::default();
    let component = encoder
        .module(&module)
        .and_then(|encoder| encoder.validate(true).encode())
        .expect("a module made with Sunbird's SDK");
    let manifest = b"\"author\":\"Adamko-10\"";
    assert!(component.windows(manifest.len()).any(|w| w == manifest), "Sunbird's information about the plugin is lost");
    for private in [&b"Users\\"[..], b"Users/", b"/home/"] {
        let found = component.windows(private.len()).any(|w| w == private);
        assert!(!found, "a folder's name from this PC is in the plugin: build it with build.sh");
    }
    std::fs::write(out, &component).expect("a place for the packed plugin");
    println!("{}: {} KB", out.display(), component.len() / 1024);
}

fn run_all(args: &[String]) -> ExitCode {
    let this = std::env::current_exe().unwrap();
    let mut failed = Vec::new();
    let wanted = &args[2..];
    let all = scenarios::ALL.iter().filter(|s| match wanted {
        [] => s.when == When::Always,
        [word] if word == "all" => s.when != When::ByName,
        names => names.iter().any(|n| n == s.name),
    });
    for scenario in all {
        let start = Instant::now();
        let home = std::env::temp_dir().join(format!("chat-exporter-test-{}-{}", std::process::id(), scenario.name));
        let log = home.with_extension("txt");
        let file = std::fs::File::create(&log).expect("a place for the log");
        let mut child = Command::new(&this)
            .args(["one", &args[0], &args[1], scenario.name])
            .arg(&home)
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .expect("the scenario starts");
        let limit = Duration::from_secs(if scenario.when == When::Always { 400 } else { 3000 });
        let ended = loop {
            match child.try_wait().unwrap() {
                None if start.elapsed() > limit => {
                    let _ = child.kill();
                    break child.wait().unwrap();
                }
                None => std::thread::sleep(Duration::from_millis(50)),
                Some(status) => break status,
            }
        };
        let said = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_file(&log);
        let ok = ended.success();
        println!("{} {} ({:.1} s)", if ok { "ok    " } else { "FAILED" }, scenario.name, start.elapsed().as_secs_f32());
        for line in said.lines().filter(|l| !ok || l.starts_with("  ")) {
            println!("    {line}");
        }
        if !ok {
            failed.push(scenario.name);
        }
    }
    println!("{}", if failed.is_empty() { "all fine".to_string() } else { format!("failed: {failed:?}") });
    if failed.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("pack") => pack(Path::new(&args[1]), Path::new(&args[2])),
        Some("run") => return run_all(&args[1..]),
        Some("one") => {
            let scenario = scenarios::ALL.iter().find(|s| s.name == args[3]).expect("a scenario of this name");
            let home = PathBuf::from(&args[4]);
            host::start(Path::new(&args[1]), Path::new(&args[2]), &home, &scenario.setup);
            (scenario.run)();
            // the runtime's threads go on forever
            std::process::exit(0);
        }
        _ => panic!("see the top of src/main.rs"),
    }
    ExitCode::SUCCESS
}
