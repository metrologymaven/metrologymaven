//! How a path of a computer is written into a project (decision D-110).

/// Begins a path of which only the file name was kept.
pub const FILE_LABEL: &str = "file:";

/// What a project keeps of `path`, the value of a parameter that names a file or folder: a handle
/// (`root:...`) as it is, and of any other path the last name in it as `file:<name>`. The folders can tell
/// who somebody is and whom they work for, and a project goes to other people.
///
/// Both `/` and `\\` divide a path, whatever this computer uses, since a project can be read on another one.
/// The result of this function comes out of it unchanged.
pub fn kept_path(path: &str) -> String {
    let is_name = |name: &str| !name.contains(['/', '\\']);
    if path.starts_with("root:") || path.strip_prefix(FILE_LABEL).is_some_and(is_name) {
        return path.to_string();
    }
    let name = path.split(['/', '\\']).rfind(|part| !matches!(*part, "" | "." | "..")).unwrap_or_default();
    // A drive alone is no name.
    let name = if name.len() == 2 && name.ends_with(':') { "" } else { name };
    format!("{FILE_LABEL}{name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_name_is_kept() {
        for (path, kept) in [
            ("/home/jane.doe/acme/part7.csv", "file:part7.csv"),
            ("C:\\Users\\jane\\part 7.csv", "file:part 7.csv"),
            ("\\\\server\\share\\a/b.step", "file:b.step"),
            ("part.csv", "file:part.csv"),
            ("../x/../part.csv", "file:part.csv"),
            ("/home/jane/project/", "file:project"),
            ("/home/jane/project/.", "file:project"),
            ("file:part.csv", "file:part.csv"),
            ("file:///home/jane/part.csv", "file:part.csv"),
            ("/", "file:"),
            ("C:\\", "file:"),
            ("", "file:"),
            ("root:src/a/b.csv", "root:src/a/b.csv"),
            ("root://src/a/b.csv", "root://src/a/b.csv"),
        ] {
            assert_eq!(kept_path(path), kept, "{path}");
            assert_eq!(kept_path(kept), kept);
        }
    }
}
