use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    process::ExitCode,
    thread::sleep,
    time::Duration,
};

use roka_hack as _;

const MOST_EATEN: usize = 200;

fn answer(mut to: UnixStream) -> std::io::Result<()> {
    let mut from = BufReader::new(to.try_clone()?);
    loop {
        let mut first = String::new();
        if from.read_line(&mut first)? == 0 {
            return Ok(());
        }
        let mut long = 0;
        loop {
            let mut line = String::new();
            from.read_line(&mut line)?;
            let line = line.trim().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("content-length:") {
                long = n.trim().parse().unwrap_or(0);
            }
        }
        let mut body = vec![0; long];
        from.read_exact(&mut body)?;
        let said = String::from_utf8_lossy(&body).into_owned();
        let path = first.split_whitespace().nth(1).unwrap_or_default();
        let (status, answer) = match path {
            "/healthz" => ("200 OK", "\"well\"".to_owned()),
            "/job" => {
                sleep(Duration::from_millis(said.trim().parse().unwrap_or(0)));
                let secrets = std::env::vars().filter(|(name, _)| name.starts_with("APP_"));
                let names: Vec<String> = secrets.map(|(name, _)| format!("\"{name}\"")).collect();
                let process = std::process::id();
                let known = names.join(",");
                (
                    "200 OK",
                    format!("{{\"process\":{process},\"known\":[{known}]}}"),
                )
            }
            "/eat" => {
                let mut eaten = Vec::new();
                for _ in 0..MOST_EATEN {
                    eaten.push(vec![1_u8; 1 << 20]);
                    sleep(Duration::from_millis(20));
                }
                sleep(Duration::from_secs(60));
                ("200 OK", eaten.len().to_string())
            }
            "/die" => std::process::exit(3),
            _ => ("422 Unprocessable Entity", "\"no such thing\"".to_owned()),
        };
        write!(
            to,
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}",
            answer.len()
        )?;
        to.flush()?;
    }
}

fn main() -> ExitCode {
    if std::env::args().any(|word| word == "--broken") {
        eprintln!("the model is not there");
        return ExitCode::from(7);
    }
    let Some(at) = std::env::args().nth(1) else {
        return ExitCode::FAILURE;
    };
    println!("reads its model");
    sleep(Duration::from_millis(300));
    let listener = match UnixListener::bind(at) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    println!("listens");
    for one in listener.incoming().flatten() {
        std::thread::spawn(move || answer(one));
    }
    ExitCode::SUCCESS
}
