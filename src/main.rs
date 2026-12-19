#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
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
