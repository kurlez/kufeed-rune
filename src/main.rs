#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(idx) = args.iter().position(|a| a == "--cache-dir" || a.starts_with("--cache-dir=")) {
        let path = if let Some(rest) = args[idx].strip_prefix("--cache-dir=") {
            rest.to_string()
        } else {
            args.get(idx + 1).cloned().unwrap_or_default()
        };
        if path.trim().is_empty() {
            eprintln!("用法: daily-feed --cache-dir <PATH>");
            std::process::exit(2);
        }
        daily_feed::paths::set_cli_cache_dir(Some(std::path::PathBuf::from(path)));
    }
    if let Some(idx) = args.iter().position(|a| a == "--verify-corpus") {
        let Some(dir) = args.get(idx + 1) else {
            eprintln!("用法: daily-feed --verify-corpus <dir>");
            std::process::exit(2);
        };
        match daily_feed::verify::verify_corpus(std::path::Path::new(dir)) {
            Ok(report) => {
                print!("{}", report.render());
            }
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        return;
    }
    daily_feed::ui::run();
}
