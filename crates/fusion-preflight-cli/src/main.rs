use std::io::Read;

fn read(path: &str) -> Result<String, String> {
    if path == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| format!("stdin: {e}"))?;
        Ok(s)
    } else {
        std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let code = match fusion_preflight_cli::parse_args(&argv) {
        Err(e) => {
            eprintln!("{e}\nusage: fusion-preflight --expected plan.json --observed <observed.txt | -> --external external.json [--json]");
            2
        }
        Ok(a) => match (read(&a.expected), read(&a.observed), read(&a.external)) {
            (Ok(e), Ok(o), Ok(x)) => {
                let (code, out) = fusion_preflight_cli::run_with(&e, &o, &x, a.json);
                print!("{out}");
                code
            }
            (e, o, x) => {
                for err in [e.err(), o.err(), x.err()].into_iter().flatten() {
                    eprintln!("BAD INPUT: {err}");
                }
                2
            }
        },
    };
    std::process::exit(code);
}
