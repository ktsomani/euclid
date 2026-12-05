use crate::indexer::lock_index;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, Row};
use std::fs::File;
use std::path::Path;
use tantivy::collector::{Count, TopDocs};
use tantivy::query::{QueryParser, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Value};
use tantivy::tokenizer::{SimpleTokenizer, TokenStream, Tokenizer};
use tantivy::{Index, IndexReader, ReloadPolicy, TantivyDocument, Term};

pub const NOT_FOUND: &str = r#"<fact id="NONE">NOT_FOUND</fact>"#;
const COLUMNS: &str = "id, name, kind, signature, file, start_line, end_line, docstring";

#[derive(Debug, Eq, PartialEq)]
pub struct Symbol {
    pub(crate) key: u64,
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub docstring: String,
}

impl Symbol {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            key: row.get(0)?,
            name: row.get(1)?,
            kind: row.get(2)?,
            signature: row.get(3)?,
            file: row.get(4)?,
            start_line: row.get(5)?,
            end_line: row.get(6)?,
            docstring: row.get(7)?,
        })
    }

    pub fn id(&self) -> String {
        format!("sym_{:03}", self.key)
    }

    pub fn reference(&self) -> String {
        format!("{} ({}:{})", self.signature, self.file, self.start_line)
    }
}

pub struct Memory {
    conn: Connection,
    reader: IndexReader,
    query_parser: QueryParser,
    id_field: Field,
    _lock: File,
}

impl Memory {
    pub fn open(root: &Path) -> Result<Self> {
        let dir = root.join(".euclid");
        let lock = lock_index(&dir, false)?;
        let conn =
            Connection::open_with_flags(dir.join("memory.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.set_prepared_statement_cache_capacity(8);
        let index =
            Index::open_in_dir(dir.join("tantivy")).context("opening Tantivy search index")?;
        let schema = index.schema();
        let id_field = schema.get_field("id")?;
        let name = schema.get_field("name")?;
        let signature = schema.get_field("signature")?;
        let docstring = schema.get_field("docstring")?;
        let generation = schema.get_field("generation")?;
        let reader: IndexReader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()?;
        let marker: String = conn
            .query_row("SELECT generation FROM index_generation", [], |row| {
                row.get(0)
            })
            .context("incomplete index; rerun euclid index")?;
        let matches = reader.searcher().search(
            &TermQuery::new(
                Term::from_field_text(generation, &marker),
                IndexRecordOption::Basic,
            ),
            &Count,
        )?;
        ensure!(
            matches == 1,
            "SQLite and Tantivy generations disagree; rerun euclid index"
        );
        let mut query_parser = QueryParser::for_index(&index, vec![name, signature, docstring]);
        query_parser.set_field_boost(name, 4.0);
        query_parser.set_field_boost(signature, 2.0);
        Ok(Self {
            conn,
            reader,
            query_parser,
            id_field,
            _lock: lock,
        })
    }

    pub fn exact(&self, query: &str) -> Result<Vec<Symbol>> {
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM symbols WHERE name = ?1 ORDER BY id LIMIT 3",
        ))?;
        Ok(statement
            .query_map([query.trim()], Symbol::from_row)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn lookup(&self, query: &str) -> Result<Vec<Symbol>> {
        let exact = self.exact(query)?;
        if !exact.is_empty() {
            return Ok(exact);
        }

        // QueryParser supplies BM25 scoring. Strip its syntax so source/user punctuation is data.
        let mut tokenizer = SimpleTokenizer::default();
        let mut stream = tokenizer.token_stream(query);
        let mut terms = Vec::new();
        while stream.advance() {
            terms.push(format!("\"{}\"", stream.token().text));
            if terms.len() == 32 {
                break;
            }
        }
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let searcher = self.reader.searcher();
        let parsed = self.query_parser.parse_query(&terms.join(" "))?;
        let hits = searcher.search(&parsed, &TopDocs::with_limit(3))?;
        let mut statement = self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM symbols WHERE id = ?1"))?;
        hits.into_iter()
            .map(|(_, address)| {
                let document: TantivyDocument = searcher.doc(address)?;
                let id = document
                    .get_first(self.id_field)
                    .and_then(|value| value.as_u64())
                    .context("Tantivy search result missing symbol ID")?;
                statement
                    .query_row([id], Symbol::from_row)
                    .context("loading search result")
            })
            .collect()
    }
}

pub fn fact_blocks(symbols: &[Symbol]) -> String {
    if symbols.is_empty() {
        return NOT_FOUND.to_owned();
    }
    symbols
        .iter()
        .map(|symbol| {
            let text = symbol
                .reference()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            format!(r#"<fact id="{}">{text}</fact>"#, symbol.id())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexer::index_repo;
    use std::fs;
    use std::time::{Duration, Instant};

    #[test]
    fn exact_lookup_p95_below_five_milliseconds() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = (0..2_000)
            .map(|n| format!("pub fn symbol_{n}(arg: usize) -> usize {{ arg }}\n"))
            .collect::<String>();
        fs::write(root.path().join("test.rs"), source)?;
        assert_eq!(index_repo(root.path())?, 2_000);
        let memory = Memory::open(root.path())?;
        let first = memory.lookup("symbol_999")?;
        assert_eq!(first[0].id(), "sym_1000");
        assert_eq!(first[0].signature, "pub fn symbol_999(arg: usize) -> usize");
        let mut latencies = (0..200)
            .map(|i| {
                let name = format!("symbol_{}", i * 7);
                let start = Instant::now();
                let hits = memory.lookup(&name)?;
                let elapsed = start.elapsed();
                assert_eq!(hits[0].name, name);
                Ok(elapsed)
            })
            .collect::<Result<Vec<_>>>()?;
        latencies.sort_unstable();
        let p95 = latencies[189];
        println!(
            "Warm exact lookup p95: {:.3} ms",
            p95.as_secs_f64() * 1000.0
        );
        assert!(
            p95 < Duration::from_millis(5),
            "warm exact lookup p95: {p95:?}"
        );
        Ok(())
    }

    #[test]
    fn extracts_declarations_and_refreshes_both_indexes() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join(".gitignore"), "ignore.py\n")?;
        fs::write(root.path().join("ignore.py"), "def hidden(): pass\n")?;
        fs::write(
            root.path().join("code.rs"),
            "\
pub struct Pair<T>(T, T);
impl<T> Pair<T> {
    /// Retrieves a quaternion.
    pub fn first(&self) -> &T { &self.0 }
}
trait Example { fn required(&self); }
",
        )?;
        fs::write(
            root.path().join("code.py"),
            "\
class Stats:
    \"\"\"Computes statistics.\"\"\"
    @staticmethod
    async def scale(value: float = 1.0) -> float:
        \"\"\"Adjust the value.\"\"\"
        return value
",
        )?;
        assert_eq!(index_repo(root.path())?, 5);
        let memory = Memory::open(root.path())?;
        let scale = memory.exact("scale")?;
        assert_eq!(scale[0].kind, "method");
        assert_eq!(
            scale[0].signature,
            "async def scale(value: float = 1.0) -> float:"
        );
        assert_eq!(scale[0].docstring, "\"\"\"Adjust the value.\"\"\"");
        assert_eq!((scale[0].start_line, scale[0].end_line), (4, 6));
        assert_eq!(memory.exact("required")?[0].kind, "method");
        assert_eq!(
            memory.exact("Pair")?[0].signature,
            "pub struct Pair<T>(T, T);"
        );
        assert_eq!(memory.lookup("quaternion")?[0].name, "first");
        assert!(memory.lookup("hidden")?.is_empty());
        assert_eq!(fact_blocks(&[]), NOT_FOUND);
        assert!(fact_blocks(&scale).contains(" (code.py:4)</fact>"));
        drop(memory);
        fs::remove_file(root.path().join("code.rs"))?;
        assert_eq!(index_repo(root.path())?, 2);
        assert!(Memory::open(root.path())?.lookup("quaternion")?.is_empty());
        Ok(())
    }
}
