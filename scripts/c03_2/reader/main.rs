//! Check textual compatibility only. Never treat a host dump as target input.
use cranelift_codegen::{settings, verify_function};
use std::{env, fs};

fn inspect(text: &str) -> Result<usize, String> {
    // Exclude host flags and the target declaration. Preserve every instruction.
    let offset = if text.starts_with("function ") {
        0
    } else {
        text.find("\nfunction ").ok_or("no function")? + 1
    };
    let functions =
        cranelift_reader::parse_functions(&text[offset..]).map_err(|e| e.to_string())?;
    let [func] = functions.as_slice() else {
        return Err("expected one function".into());
    };
    let flags = settings::Flags::new(settings::builder());
    verify_function(func, &flags).map_err(|e| e.to_string())?;
    Ok(func.layout.blocks().count())
}

fn main() -> Result<(), String> {
    let mut inputs = env::args().skip(1);
    let mut total = 0;
    while let Some(label) = inputs.next() {
        let path = inputs.next().ok_or("missing path")?;
        let read = |suffix: &str| {
            fs::read_to_string(format!("{path}.{suffix}.clif")).map_err(|e| format!("{label}: {e}"))
        };
        let blocks = inspect(&read("opt")?).map_err(|e| format!("{label} optimized: {e}"))?;
        let unoptimized =
            inspect(&read("unopt")?).map_err(|e| format!("{label} unoptimized: {e}"))?;
        println!("| `{label}` | {blocks} | {unoptimized} |");
        total += 1;
    }
    if total == 0 {
        return Err("no inputs".into());
    }
    println!("\nVerified {total}/{total} optimized and {total}/{total} unoptimized bodies.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_one_verified_function() {
        let f = "function %f() -> i64 {\nblock0:\n v0 = iconst.i64 1\n return v0\n}\n";
        assert_eq!(inspect(&format!("set opt_level=none\n{f}")), Ok(1));
        assert!(inspect("").is_err());
        assert!(inspect(&f.repeat(2)).is_err());
        assert!(inspect(&f.replace("iconst.i64", "iconst.i32")).is_err());
        assert!(inspect(&f.replace("iconst", "unknown_op")).is_err());
    }
}
