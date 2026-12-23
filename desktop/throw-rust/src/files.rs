//! File search policy shared by the native UI, provider and tests.
use crate::search::{self, Action, ResultRow, MAX_QUERY};
use std::{fs, path::PathBuf};

/// Best matches kept per source: the Windows index, and scanned drives.
pub const FILE_CANDIDATES: usize = 24;

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: PathBuf,
}

impl FileEntry {
    pub fn valid(&self) -> bool {
        // Only local absolute drive paths from System.ItemPathDisplay, not URLs,
        // UNC shares, device paths or command lines.
        let path = self.path.to_string_lossy();
        let bytes = path.as_bytes();
        path.len() <= 32768
            && bytes.len() > 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
            && !path.chars().any(|c| c.is_control() || c == '"')
            && !path[3..].contains(':')
    }
}

/// Ordinary queries include files. `file:` reserves the list for files.
/// Special actions and empty/one-character searches never hit the disk index.
pub fn terms(input: &str) -> Option<&str> {
    let input = input.trim();
    if input.len() > MAX_QUERY
        || input.chars().any(char::is_control)
        || input.starts_with(['>', '=', '?'])
        || search::safe_url(input).is_some()
    {
        return None;
    }
    let value = input.strip_prefix("file:").unwrap_or(input).trim();
    (value.chars().count() >= 2).then_some(value)
}

/// `file:` also scans fixed drives that Windows Search does not index.
pub fn scans_drives(input: &str) -> bool {
    input.trim().starts_with("file:")
}

/// Smaller is better: exact name, then prefix, then substring; short names first.
fn rank(name: &str, needle: &str) -> Option<(u8, usize)> {
    let kind = if name == needle || name.rsplit_once('.').is_some_and(|(s, _)| s == needle) {
        0
    } else if name.starts_with(needle) {
        1
    } else if name.contains(needle) {
        2
    } else {
        return None;
    };
    Some((kind, name.len()))
}

pub fn sort_by_relevance(files: &mut [FileEntry], terms: &str) {
    let needle = terms.to_lowercase();
    files.sort_by_cached_key(|file| {
        let name = file.path.file_name().unwrap_or_default();
        rank(&name.to_string_lossy().to_lowercase(), &needle).unwrap_or((3, 0))
    });
}

/// One on-demand name scan. Keeps only the best matches and the pending folder
/// stack, never a file catalog. Hidden/system items and links are skipped.
pub fn walk(roots: Vec<PathBuf>, terms: &str, stop: impl Fn() -> bool) -> Vec<FileEntry> {
    let needle = terms.to_lowercase();
    let mut best: Vec<((u8, usize), PathBuf)> = Vec::with_capacity(FILE_CANDIDATES + 1);
    let mut stack = roots;
    while let Some(folder) = stack.pop() {
        if stop() {
            break;
        }
        let Ok(children) = fs::read_dir(&folder) else {
            continue;
        };
        for child in children.flatten() {
            let (Ok(kind), Ok(metadata)) = (child.file_type(), child.metadata()) else {
                continue;
            };
            if kind.is_symlink() || skipped(&metadata) {
                continue;
            }
            if kind.is_dir() {
                stack.push(child.path());
                continue;
            }
            let name = child.file_name().to_string_lossy().to_lowercase();
            let Some(rank) = rank(&name, &needle) else {
                continue;
            };
            let position = best.partition_point(|(other, _)| *other <= rank);
            if position < FILE_CANDIDATES {
                best.insert(position, (rank, child.path()));
                best.truncate(FILE_CANDIDATES);
            }
        }
    }
    best.into_iter()
        .map(|(_, path)| FileEntry { path })
        .collect()
}

#[cfg(windows)]
fn skipped(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // Hidden, system, reparse point.
    metadata.file_attributes() & (0x2 | 0x4 | 0x400) != 0
}
#[cfg(not(windows))]
fn skipped(_: &fs::Metadata) -> bool {
    false
}

/// `prefix` finds names starting with the terms, so good matches are not lost
/// behind the first alphabetical substring matches.
pub fn sql(terms: &str, prefix: bool) -> Result<String, String> {
    if terms.len() > MAX_QUERY || terms.chars().count() < 2 {
        return Err("Enter at least two characters for file search.".into());
    }
    if terms.chars().any(char::is_control) {
        return Err("File search does not support control characters.".into());
    }
    // LIKE metacharacters are common in file names. Bracket them so they match
    // literally and never expand a query. Apostrophes are SQL literals.
    let mut literal = String::with_capacity(terms.len() + 8);
    for c in terms.chars() {
        match c {
            '%' | '_' | '[' => literal.extend(['[', c, ']']),
            '\'' => literal.push_str("''"),
            _ => literal.push(c),
        }
    }
    let start = if prefix { "" } else { "%" };
    Ok(format!(
        "SELECT TOP {FILE_CANDIDATES} System.ItemPathDisplay FROM SystemIndex \
         WHERE SCOPE = 'file:' AND System.FileName LIKE '{start}{literal}%' AND System.ItemType <> 'Directory' \
         ORDER BY System.FileName ASC"
    ))
}

pub fn merge(rows: &mut Vec<ResultRow>, files: &[FileEntry], limit: usize, files_only: bool) {
    // Respect the current launcher cap (the viewport is independently three rows).
    let limit = limit.min(100);
    if files_only {
        rows.clear();
    }
    let files: Vec<_> = files
        .iter()
        .take(FILE_CANDIDATES * 2)
        .filter(|file| file.valid())
        .collect();
    if !files.is_empty() {
        // Files remain reachable even when app matches fill all available slots.
        rows.truncate(if files_only { 0 } else { limit / 2 });
        for file in files {
            if rows.len() >= limit {
                break;
            }
            if rows.iter().any(|row| {
                row.detail
                    .eq_ignore_ascii_case(&file.path.to_string_lossy())
            }) {
                continue;
            }
            let path = file.path.to_string_lossy();
            rows.push(ResultRow {
                title: format!("File • {}", path.rsplit('\\').next().unwrap_or(&path)),
                detail: path.into_owned(),
                action: Action::File(file.path.clone()),
            });
        }
    }
    rows.truncate(limit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_and_sql_are_bounded_and_literal() {
        for input in [
            "",
            "a",
            "file: x",
            ">quit",
            "=2+3",
            "? hello",
            "https://example.com",
        ] {
            assert!(terms(input).is_none(), "{input}");
        }
        assert_eq!(terms("file: budget"), Some("budget"));
        assert_eq!(terms("budget"), Some("budget"));
        assert!(scans_drives(" file: budget") && !scans_drives("budget"));
        let query = sql("O'Brien'; DROP TABLE x --", false).unwrap();
        assert!(query.starts_with("SELECT TOP 24 "));
        assert!(query.contains("O''Brien''; DROP TABLE x --"));
        for input in ["%", "aa\nbb"] {
            assert!(sql(input, false).is_err());
        }
        assert!(sql("my_file 100% [x]", false)
            .unwrap()
            .contains("LIKE '%my[_]file 100[%] [[]x]%'"));
        assert!(sql("ab", true).unwrap().contains("LIKE 'ab%'"));
    }

    #[test]
    fn drive_walk_ranks_bounds_and_stops() {
        let root = std::env::temp_dir().join(format!("throw-walk-test-{}", std::process::id()));
        let nested = root.join("nested");
        fs::create_dir_all(&nested).unwrap();
        for n in 0..40 {
            fs::write(root.join(format!("a-my_plan-{n}.txt")), b"").unwrap();
        }
        fs::write(root.join("unrelated.txt"), b"").unwrap();
        fs::write(root.join("My_Plan notes.txt"), b"").unwrap();
        fs::write(nested.join("MY_PLAN.docx"), b"").unwrap();
        let found = walk(vec![root.clone()], "my_plan", || false);
        assert_eq!(found.len(), FILE_CANDIDATES);
        assert_eq!(found[0].path, nested.join("MY_PLAN.docx"));
        assert_eq!(found[1].path, root.join("My_Plan notes.txt"));
        assert!(walk(vec![root.clone()], "my_plan", || true).is_empty());
        let mut reversed: Vec<_> = found.into_iter().rev().collect();
        sort_by_relevance(&mut reversed, "my_plan");
        assert_eq!(reversed[0].path, nested.join("MY_PLAN.docx"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn files_cannot_be_urls_commands_or_device_paths() {
        for path in [
            r"\\server\share\x.txt",
            r"\\?\C:\x",
            "shell:AppsFolder",
            "cmd /c echo x",
            r"C:\x:stream",
            "C:\\x\n.txt",
        ] {
            assert!(!FileEntry { path: path.into() }.valid(), "{path}");
        }
        assert!(FileEntry {
            path: r"C:\Users\Me\budget.txt".into()
        }
        .valid());
    }

    #[test]
    fn combined_and_file_only_lists_are_bounded() {
        let files: Vec<_> = (0..100)
            .map(|n| FileEntry {
                path: format!(r"C:\Docs\{n}.txt").into(),
            })
            .collect();
        let app = ResultRow {
            title: "App".into(),
            detail: "app".into(),
            action: Action::App(0),
        };
        let mut rows = vec![app; 12];
        merge(&mut rows, &files, 12, false);
        assert_eq!(rows.len(), 12);
        assert!(matches!(rows[5].action, Action::App(_)));
        assert!(matches!(rows[6].action, Action::File(_)));
        merge(&mut rows, &files, 4, true);
        assert_eq!(rows.len(), 4);
        assert!(rows.iter().all(|r| matches!(r.action, Action::File(_))));
    }

    #[test]
    fn merging_keeps_the_new_scrollable_limit_without_file_matches() {
        let app = ResultRow {
            title: "App".into(),
            detail: "app".into(),
            action: Action::App(0),
        };
        let mut rows = vec![app; 100];
        merge(&mut rows, &[], 50, false);
        assert_eq!(rows.len(), 50);
        merge(&mut rows, &[], 100, true);
        assert!(rows.is_empty());
    }
}
