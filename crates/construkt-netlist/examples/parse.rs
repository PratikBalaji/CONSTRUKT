//! Parses netlist files and prints a one-line summary of each.
//!
//! `cargo run --release -p construkt-netlist --example parse -- FILE...`

fn main() {
    let mut failed = false;
    for path in std::env::args().skip(1) {
        match construkt_netlist::read_file(&path) {
            Ok(n) => {
                let instances: usize = n.modules.iter().map(|m| m.instances.len()).sum();
                println!(
                    "{path}\tmodules={}\tinstances={instances}\twarnings={}",
                    n.modules.len(),
                    n.warnings.len()
                );
                for w in n.warnings.iter().take(3) {
                    println!("  line {}: {}", w.line, w.message);
                }
            }
            Err(e) => {
                failed = true;
                println!("{path}\tERROR {e}");
            }
        }
    }
    std::process::exit(i32::from(failed));
}
