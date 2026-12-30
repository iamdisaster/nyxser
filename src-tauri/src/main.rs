#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut destroy = false;
    let mut datadir: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--help" | "-h" => {
                print_help();
                return;
            }
            "--destroy" => destroy = true,
            "--datadir" => {
                index += 1;
                let Some(path) = args.get(index) else {
                    eprintln!("--datadir needs a path");
                    eprintln!("usage: nyxser [--datadir <path>] [--destroy]");
                    std::process::exit(2);
                };
                if path.is_empty() || path.starts_with('-') {
                    eprintln!("--datadir needs a path");
                    std::process::exit(2);
                }
                if datadir.is_some() {
                    eprintln!("--datadir can be given only once");
                    std::process::exit(2);
                }
                datadir = Some(path.clone());
            }
            other if other.starts_with("--datadir=") => {
                let path = &other["--datadir=".len()..];
                if path.is_empty() {
                    eprintln!("--datadir needs a path");
                    std::process::exit(2);
                }
                if datadir.is_some() {
                    eprintln!("--datadir can be given only once");
                    std::process::exit(2);
                }
                datadir = Some(path.to_string());
            }
            other => {
                eprintln!("unknown argument: {other}");
                eprintln!("usage: nyxser [--datadir <path>] [--destroy]");
                std::process::exit(2);
            }
        }
        index += 1;
    }

    if let Some(path) = datadir {
        if let Err(err) = nyxser_lib::set_datadir(path) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    }

    if destroy {
        if let Err(err) = nyxser_lib::destroy() {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return;
    }

    nyxser_lib::run();
}

fn print_help() {
    println!("Usage: nyxser [--datadir <path>] [--destroy]");
    println!();
    println!("  --datadir <path>  Store topologies, identities, contacts, and messages");
    println!("                    in this directory. If the path is missing or empty,");
    println!("                    Nyxser creates a new data directory there.");
    println!("  --destroy         Remove imported topologies, persistent identities,");
    println!("                    contacts, and stored messages from the data directory.");
    println!("                    Relay processes are left running.");
}
