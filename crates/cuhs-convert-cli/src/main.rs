use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

use cuhs_converter::{ConversionJob, ConversionPhase};

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 || args.len() > 3 {
        eprintln!("Usage: cuhs-convert <input.uhs> [output.cuhs]");
        process::exit(1);
    }

    let input_path = PathBuf::from(&args[1]);
    let output_path = if args.len() == 3 {
        PathBuf::from(&args[2])
    } else {
        input_path.with_extension("cuhs")
    };

    let raw_bytes = match fs::read(&input_path) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("Failed to read '{}': {}", input_path.display(), err);
            process::exit(1);
        }
    };

    let mut job = ConversionJob::from_vec(raw_bytes);
    loop {
        let progress = job.step(128);
        let label = match progress.phase {
            ConversionPhase::Decrypting => "Decrypting .uhs",
            ConversionPhase::IndexingToc => "Building 2-layer TOC",
            ConversionPhase::WritingCuhs => "Serializing .cuhs",
            ConversionPhase::Done => "Done",
        };
        print!("\r[{:>3}%] {:<22}", progress.percent, label);
        let _ = io::stdout().flush();

        if progress.phase == ConversionPhase::Done {
            println!();
            break;
        }
    }

    let (toc_count, node_count) = job.stats();
    let cuhs_bytes = job.take_output();
    if let Err(err) = fs::write(&output_path, &cuhs_bytes) {
        eprintln!("Failed to write '{}': {}", output_path.display(), err);
        process::exit(1);
    }

    println!(
        "Converted '{}' -> '{}' ({} bytes, {} TOC entries, {} nodes)",
        input_path.display(),
        output_path.display(),
        cuhs_bytes.len(),
        toc_count,
        node_count
    );
}
