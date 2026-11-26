//! Deterministic protocol fixture process. Built only with `test-process`.
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::path::Path::new("early-failure").is_file() {
        println!(
            "{}",
            serde_json::json!({"type":"turn.failed","error":{"message":"fixture refused before reading stdin","status":429}})
        );
        eprintln!("fixture stderr before exit");
        std::process::exit(23);
    }
    if std::env::args().any(|arg| arg == "--tick-child") {
        loop {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("ticks")?
                .write_all(b".")?;
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let mut prompt = String::new();
    io::stdin().read_to_string(&mut prompt)?;
    if prompt == "crash" {
        eprintln!("test process crashed");
        std::process::exit(23);
    }
    if prompt == "tree" {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--tick-child")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        while !std::path::Path::new("ticks").exists() {
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("{{\"type\":\"thread.started\",\"thread_id\":\"test\"}}");
        io::stdout().flush()?;
        child.wait()?;
        return Ok(());
    }
    let text = if prompt == "cwd" {
        std::env::current_dir()?
            .canonicalize()?
            .to_string_lossy()
            .into_owned()
    } else {
        prompt
    };
    println!("{{\"type\":\"thread.started\",\"thread_id\":\"test\"}}");
    println!(
        "{}",
        serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":text}})
    );
    println!(
        "{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":3,\"output_tokens\":2}}}}"
    );
    Ok(())
}
