//! Local file adapter for the accuracy fragment hook.
use super::{recipe, render};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

struct Args<'a> {
    recipe: &'a Path,
    result: &'a Path,
    out: Option<&'a Path>,
}

fn parse(args: &[String]) -> Option<Args<'_>> {
    let mut it = args.iter();
    if it.next()? != "fragment" {
        return None;
    }
    let (mut recipe, mut result, mut out) = (None, None, None);
    while let Some(flag) = it.next() {
        let slot = match flag.as_str() {
            "--recipe" => &mut recipe,
            "--result" => &mut result,
            "--out" => &mut out,
            _ => return None,
        };
        let value = it.next()?;
        if value.is_empty() || value.starts_with("--") || slot.replace(Path::new(value)).is_some() {
            return None;
        }
    }
    Some(Args { recipe: recipe?, result: result?, out })
}

fn read(path: &Path) -> Result<String, String> {
    let name = path.display().to_string();
    if !fs::symlink_metadata(path).map_err(|e| format!("{name}: {e}"))?.is_file() {
        return Err(format!("{name}: expected a regular file"));
    }
    recipe::read_text(path, &name).map_err(|e| e.to_string())
}

fn write(args: &Args<'_>, bytes: &[u8]) -> io::Result<()> {
    let Some(path) = args.out else {
        return io::stdout().lock().write_all(bytes);
    };
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Err(io::Error::other("expected a regular output file")),
        Ok(_) => {
            let target = path.canonicalize()?;
            if target == args.recipe.canonicalize()? || target == args.result.canonicalize()? {
                return Err(io::Error::other("refusing to replace an input"));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // Replace the directory entry instead of truncating an existing file (possibly a hard link).
    let tmp = path.with_file_name(format!(".bench-acc-{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn execute(args: &Args<'_>) -> Result<(), (u8, String)> {
    let input_error = |e| (2, e);
    let recipe_text = read(args.recipe).map_err(input_error)?;
    let recipe = recipe::parse_table(&recipe_text, &args.recipe.display().to_string())
        .map_err(|e| input_error(e.to_string()))?;
    let result_text = read(args.result).map_err(input_error)?;
    let result =
        fid_canon::parse(result_text.as_bytes()).map_err(|e| input_error(format!("{}: {e}", args.result.display())))?;
    let markdown = render(&recipe, &result, Some(recipe_text.as_bytes())).map_err(|e| (1, e))?;
    write(args, markdown.as_bytes()).map_err(|e| (2, format!("write failed: {e}")))
}

/// Run `bench-acc fragment`. Exit 1 for invalid accuracy data, 2 for usage, parsing or I/O.
pub fn run(args: &[String]) -> ExitCode {
    let Some(args) = parse(args) else {
        eprintln!("usage: fid-outreach bench-acc fragment --recipe <file> --result <file> [--out <file>]");
        return ExitCode::from(2);
    };
    match execute(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("bench-acc fragment: {message}");
            ExitCode::from(code)
        }
    }
}
