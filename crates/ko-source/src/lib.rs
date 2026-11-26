//! KO Lang Source Manager
//!
//! Manages all source files with FileId tracking.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct FileId(u32);

impl FileId {
    pub fn new(idx: u32) -> Self {
        FileId(idx)
    }
    pub fn index(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug)]
pub struct SourceFile {
    pub id: FileId,
    pub path: PathBuf,
    pub source: Arc<str>,
    pub line_offsets: Arc<Vec<u32>>,
}

impl SourceFile {
    pub fn new(id: FileId, path: PathBuf, source: String) -> Self {
        let line_offsets = Self::compute_line_offsets(&source);
        Self {
            id,
            path,
            source: Arc::from(source),
            line_offsets: Arc::new(line_offsets),
        }
    }

    pub fn line_col(&self, offset: u32) -> (u32, u32) {
        let line = match self.line_offsets.binary_search(&offset) {
            Ok(i) => i as u32 + 1,
            Err(i) => i as u32,
        };
        let line_start = self
            .line_offsets
            .get((line as usize).saturating_sub(1))
            .copied()
            .unwrap_or(0);
        (line, offset - line_start + 1)
    }

    pub fn line(&self, line: u32) -> &str {
        let start = self
            .line_offsets
            .get((line as usize).saturating_sub(1))
            .copied()
            .unwrap_or(0) as usize;
        let raw_end = self
            .line_offsets
            .get(line as usize)
            .copied()
            .unwrap_or(self.source.len() as u32) as usize;
        // Exclude trailing newline
        let end = if raw_end > start && self.source.as_bytes().get(raw_end - 1) == Some(&b'\n') {
            raw_end - 1
        } else {
            raw_end
        };
        &self.source[start..end]
    }

    fn compute_line_offsets(source: &str) -> Vec<u32> {
        let mut offsets = vec![0u32];
        for (i, ch) in source.char_indices() {
            if ch == '\n' {
                offsets.push((i + 1) as u32);
            }
        }
        offsets
    }
}

#[derive(Default, Debug)]
pub struct SourceManager {
    files: Vec<SourceFile>,
    by_path: HashMap<PathBuf, FileId>,
}

impl SourceManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_file(&mut self, path: PathBuf, source: String) -> FileId {
        if let Some(&id) = self.by_path.get(&path) {
            return id;
        }
        let id = FileId(self.files.len() as u32);
        let file = SourceFile::new(id, path.clone(), source);
        self.files.push(file);
        self.by_path.insert(path, id);
        id
    }

    pub fn get(&self, id: FileId) -> &SourceFile {
        &self.files[id.0 as usize]
    }

    pub fn get_by_path(&self, path: &PathBuf) -> Option<&SourceFile> {
        self.by_path.get(path).map(|id| self.get(*id))
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }
}

pub mod span {
    use super::FileId;
    use std::fmt;

    #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
    pub struct Span {
        pub file_id: FileId,
        pub start: u32,
        pub end: u32,
    }

    impl Span {
        pub fn new(file_id: FileId, start: u32, end: u32) -> Self {
            Self {
                file_id,
                start,
                end,
            }
        }

        pub fn point(file_id: FileId, offset: u32) -> Self {
            Self {
                file_id,
                start: offset,
                end: offset,
            }
        }

        pub fn len(&self) -> u32 {
            self.end - self.start
        }

        pub fn is_empty(&self) -> bool {
            self.start == self.end
        }

        pub fn contains(&self, offset: u32) -> bool {
            self.start <= offset && offset < self.end
        }
    }

    impl fmt::Display for Span {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{}..{}", self.start, self.end)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn test_span_new() {
            let span = Span::new(FileId::new(0), 10, 20);
            assert_eq!(span.start, 10);
            assert_eq!(span.end, 20);
            assert_eq!(span.len(), 10);
        }

        #[test]
        fn test_span_point() {
            let span = Span::point(FileId::new(0), 5);
            assert_eq!(span.start, 5);
            assert_eq!(span.end, 5);
            assert!(span.is_empty());
        }

        #[test]
        fn test_span_contains() {
            let span = Span::new(FileId::new(0), 0, 10);
            assert!(span.contains(0));
            assert!(span.contains(5));
            assert!(!span.contains(10));
            assert!(!span.contains(15));
        }

        #[test]
        fn test_span_display() {
            let span = Span::new(FileId::new(0), 5, 15);
            assert_eq!(format!("{}", span), "5..15");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_id() {
        let id = FileId::new(42);
        assert_eq!(id.index(), 42);
    }

    #[test]
    fn test_source_file_new() {
        let id = FileId::new(0);
        let source = "fn main() {\n    println!(\"hello\");\n}".to_string();
        let file = SourceFile::new(id, PathBuf::from("test.rs"), source);

        assert_eq!(file.id, id);
        assert_eq!(file.line_offsets.len(), 3);
        assert_eq!(file.line(1), "fn main() {");
        assert_eq!(file.line(2), "    println!(\"hello\");");
        assert_eq!(file.line(3), "}");
    }

    #[test]
    fn test_source_file_line_col() {
        let source = "line1\nline2\nline3".to_string();
        let file = SourceFile::new(FileId::new(0), PathBuf::from("test.rs"), source);

        assert_eq!(file.line_col(0), (1, 1));
        assert_eq!(file.line_col(5), (1, 6));
        assert_eq!(file.line_col(6), (2, 1));
        assert_eq!(file.line_col(11), (2, 6));
        assert_eq!(file.line_col(12), (3, 1));
    }

    #[test]
    fn test_source_manager_new() {
        let manager = SourceManager::new();
        assert_eq!(manager.file_count(), 0);
    }

    #[test]
    fn test_source_manager_add_file() {
        let mut manager = SourceManager::new();
        let path = PathBuf::from("test.rs");
        let source = "fn test() {}".to_string();

        let id = manager.add_file(path.clone(), source.clone());
        assert_eq!(id.index(), 0);
        assert_eq!(manager.file_count(), 1);

        let file = manager.get(id);
        assert_eq!(file.source.as_ref(), source.as_str());
        assert_eq!(file.path, path);
    }

    #[test]
    fn test_source_manager_deduplication() {
        let mut manager = SourceManager::new();
        let path = PathBuf::from("test.rs");
        let source = "fn test() {}".to_string();

        let id1 = manager.add_file(path.clone(), source.clone());
        let id2 = manager.add_file(path.clone(), "different source".to_string());

        assert_eq!(id1, id2);
        assert_eq!(manager.file_count(), 1);
    }

    #[test]
    fn test_source_manager_get_by_path() {
        let mut manager = SourceManager::new();
        let path = PathBuf::from("test.rs");

        manager.add_file(path.clone(), "fn test() {}".to_string());

        let file = manager.get_by_path(&path).unwrap();
        assert_eq!(file.source.as_ref(), "fn test() {}");

        let non_existent = manager.get_by_path(&PathBuf::from("non_existent.rs"));
        assert!(non_existent.is_none());
    }

    #[test]
    fn test_compute_line_offsets_empty() {
        let offsets = SourceFile::compute_line_offsets("");
        assert_eq!(offsets, vec![0]);
    }

    #[test]
    fn test_compute_line_offsets_single_line() {
        let offsets = SourceFile::compute_line_offsets("hello world");
        assert_eq!(offsets, vec![0]);
    }

    #[test]
    fn test_compute_line_offsets_multiple_lines() {
        let offsets = SourceFile::compute_line_offsets("a\nb\nc");
        assert_eq!(offsets, vec![0, 2, 4]);
    }

    #[test]
    fn test_line_with_unicode() {
        let source = "日本語\nコード\n".to_string();
        let file = SourceFile::new(FileId::new(0), PathBuf::from("test.rs"), source);
        assert_eq!(file.line(1), "日本語");
        assert_eq!(file.line(2), "コード");
    }
}
