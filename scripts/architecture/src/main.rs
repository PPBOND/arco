//! Read-only Rust size audit. Use the syntax tree so braces in SQL, macros and
//! string literals cannot silently move the reported end of a function.
use std::{env, fs, path::Path, process::ExitCode};
use syn::{
    Block, Signature,
    visit::{self, Visit},
};

const FILE_LIMIT: usize = 600;
const FUNCTION_LIMIT: usize = 60;

#[derive(Default)]
struct Counts {
    files: usize,
    functions: usize,
    long_files: usize,
    long_functions: usize,
}

struct Audit<'a> {
    path: &'a Path,
    counts: &'a mut Counts,
}

impl Audit<'_> {
    fn function(&mut self, signature: &Signature, body: &Block) {
        self.counts.functions += 1;
        let first = signature.fn_token.span.start().line;
        let last = body.brace_token.span.close().end().line;
        let lines = last - first + 1;
        if lines > FUNCTION_LIMIT {
            self.counts.long_functions += 1;
            println!(
                "function\t{lines}\t{}\t{first}\t{}",
                self.path.display(),
                signature.ident
            );
        }
    }
}

impl<'ast> Visit<'ast> for Audit<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.function(&item.sig, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.function(&item.sig, &item.block);
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(body) = &item.default {
            self.function(&item.sig, body);
            visit::visit_block(self, body);
        }
    }
}

fn scan(path: &Path, counts: &mut Counts) -> Result<(), String> {
    let error = |err| format!("{}: {err}", path.display());
    let metadata = path.symlink_metadata().map_err(error)?;
    if metadata.is_symlink() {
        return Ok(());
    }
    if metadata.is_dir() {
        let mut files = fs::read_dir(path)
            .map_err(error)?
            .map(|entry| entry.map(|item| item.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(error)?;
        files.sort();
        for file in files {
            if !matches!(
                file.file_name().and_then(|name| name.to_str()),
                Some("target" | "node_modules" | ".git" | ".orchestra" | "third_party")
            ) {
                scan(&file, counts)?;
            }
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let source = fs::read_to_string(path).map_err(error)?;
        let file = syn::parse_file(&source).map_err(|err| format!("{}: {err}", path.display()))?;
        counts.files += 1;
        let lines = source.lines().count();
        if lines > FILE_LIMIT {
            counts.long_files += 1;
            println!("file\t{lines}\t{}\t1\t-", path.display());
        }
        Audit { path, counts }.visit_file(&file);
    }
    Ok(())
}

fn main() -> Result<ExitCode, String> {
    let mut counts = Counts::default();
    let mut check = false;
    let mut paths = Vec::new();
    for arg in env::args_os().skip(1) {
        if arg == "--check" {
            check = true;
        } else {
            paths.push(arg);
        }
    }
    if paths.is_empty() {
        paths.extend(
            [
                "crates",
                "apps/windows-cpui/src",
                "apps/windows-cpui/tests",
                "apps/desktop/src-tauri/src",
                "apps/desktop/src-tauri/build.rs",
                "scripts/architecture/src",
            ]
            .map(Into::into),
        );
    }
    for path in paths {
        scan(Path::new(&path), &mut counts)?;
    }
    if counts.files == 0 {
        return Err("No Rust files found".into());
    }
    eprintln!(
        "{} files ({} over {FILE_LIMIT}), {} functions ({} over {FUNCTION_LIMIT})",
        counts.files, counts.long_files, counts.functions, counts.long_functions
    );
    Ok(if check && counts.long_files + counts.long_functions != 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

#[test]
fn counts_methods_and_nested_functions_without_macro_expansion() {
    let file = syn::parse_file(
        r#"
        impl A { fn render() { println!("}"); fn nested() {} } }
        trait B { fn missing(); fn defaulted() {} }
    "#,
    )
    .unwrap();
    let mut counts = Counts::default();
    Audit {
        path: Path::new("fixture.rs"),
        counts: &mut counts,
    }
    .visit_file(&file);
    assert_eq!(counts.functions, 3);
}
