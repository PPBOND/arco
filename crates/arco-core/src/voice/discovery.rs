use super::*;

pub(super) fn executable(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

pub(super) fn find_runtime(root: &Path) -> Option<Runtime> {
    let files = files_in(&root.join("runtime"));
    let binary = find_named(&files, &executable("sherpa-onnx-offline"))?;
    let mut lib_dirs = Vec::new();
    if let Some(parent) = binary.parent() {
        lib_dirs.push(parent.to_path_buf());
        if let Some(grandparent) = parent.parent() {
            let lib = grandparent.join("lib");
            if lib.is_dir() {
                lib_dirs.push(lib);
            }
        }
    }
    Some(Runtime { binary, lib_dirs })
}

pub(super) fn find_model(dir: &Path, kind: ModelKind) -> Option<ModelFiles> {
    let mut files = files_in(dir);
    match kind {
        ModelKind::SenseVoice => {
            let punct = dir.join("punct");
            files.retain(|path| !path.starts_with(&punct));
            Some(ModelFiles::SenseVoice {
                model: find_named(&files, "model.int8.onnx")
                    .or_else(|| find_named(&files, "model.onnx"))?,
                tokens: find_named(&files, "tokens.txt")?,
            })
        }
        ModelKind::Qwen3Asr => Some(ModelFiles::Qwen3Asr {
            frontend: find_onnx(&files, "conv_frontend")?,
            encoder: find_onnx(&files, "encoder")?,
            decoder: find_onnx(&files, "decoder")?,
            tokenizer: find_tokenizer(&files)?,
        }),
        ModelKind::FunAsrNano => Some(ModelFiles::FunAsrNano {
            encoder_adaptor: find_onnx(&files, "encoder_adaptor")?,
            llm: find_onnx(&files, "llm")?,
            embedding: find_onnx(&files, "embedding")?,
            tokenizer: find_tokenizer(&files)?,
        }),
    }
}

pub(super) fn find_punctuation_model(dir: &Path) -> Option<PathBuf> {
    let files = files_in(&dir.join("punct"));
    find_onnx(&files, "model").or_else(|| find_onnx(&files, "ct-transformer"))
}

pub(super) fn find_named(files: &[PathBuf], target: &str) -> Option<PathBuf> {
    files
        .iter()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(target))
        })
        .cloned()
}

pub(super) fn find_onnx(files: &[PathBuf], prefix: &str) -> Option<PathBuf> {
    files
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?;
            (name.starts_with(prefix) && name.ends_with(".onnx"))
                .then_some((!name.contains("int8"), path))
        })
        .min()
        .map(|(_, path)| path.clone())
}

pub(super) fn find_tokenizer(files: &[PathBuf]) -> Option<PathBuf> {
    let path = find_named(files, "tokenizer.json").or_else(|| find_named(files, "vocab.json"))?;
    path.parent().map(Path::to_path_buf)
}

pub(super) fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(current).into_iter().flatten().flatten() {
            if let Ok(kind) = entry.file_type() {
                if kind.is_dir() {
                    stack.push(entry.path());
                } else if kind.is_file() {
                    files.push(entry.path());
                }
            }
        }
    }
    files.sort_unstable();
    files
}

pub(super) fn dir_size(dir: &Path) -> u64 {
    files_in(dir)
        .into_iter()
        .filter_map(|path| fs::metadata(path).ok())
        .map(|metadata| metadata.len())
        .sum()
}
