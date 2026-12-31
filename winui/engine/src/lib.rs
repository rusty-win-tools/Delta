#[path = r"..\..\..\src\documents.rs"]
pub mod documents;
pub mod images;
pub mod scan;
pub mod text;

#[cfg(test)]
fn fixture() -> anyhow::Result<tempfile::TempDir> {
    Ok(tempfile::tempdir_in(std::env::current_dir()?)?)
}
